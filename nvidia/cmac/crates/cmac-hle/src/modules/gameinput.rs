//! `gameinput.dll`: input devices from the host. Gamepads (host slots 0-3)
//! come from SDL3 when its DLL is there and starts (`sdl`: XInput's pads
//! and the DualShock 4 and DualSense too), else from XInput (`host`);
//! while none is connected, the keyboard drives one
//! stand-in gamepad (`FALLBACK_BUTTONS`). The keyboard is a device of its own
//! too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect. `CMAC_INPUT_SCRIPT`
//! plays a script of presses on host slot 0 (`script`).
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

pub mod mouse;
mod situations;

/// Whether the keys follow where the player is (`CMAC_KBM_SITUATIONS`).
pub fn situations_on() -> bool {
    situations::on()
}
mod haptics;
mod taps;
mod playstation;
mod ps5_trigger;
// The wheel as a scope's zoom (MiniXS c3edca5, LarpCity PR #3931; 2026-12-10).
mod scopezoom;
mod script;
// The stand-in pad's scripted presses, `CMAC_KEYS` (2026-12-22, from Mudskipper's `MUD_KEYS`).
mod keys;
mod sdl;
mod stats;
// The switches of the input fixes from vodka 0.9.0 (2026-12-22).
mod switches;
// 2026-12-18: physical stick controls are shared with the live F1 settings.
pub(crate) mod sticks;
#[cfg(any(windows, test))]
mod touchpad;
// First person from a controller: View and the right stick's click (2026-12-25).
mod viewchord;

/// Whether a PlayStation pad (DualSense, DualSense Edge, or DualShock 4) is connected over HID.
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Whether PlayStation capacitive touchpad world-map navigation should keep
/// the `mapmouse` camera hooks installed even under `CMAC_CONTROLS=pad`.
pub(crate) fn playstation_touchpad_map_enabled() -> bool {
    playstation::touchpad_map_enabled()
}

/// Stops rumble and releases DualSense adaptive trigger resistance on all open
/// PlayStation pads before process exit (#875).
pub fn stop_playstation_rumble() -> bool {
    #[cfg(windows)]
    {
        playstation::stop_rumble()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether an XInput pad (an Xbox pad, or one a remapper shows as one) is in
/// any of the four slots right now. Asked once at start for the prompt style:
/// an empty slot can take up to ~67 ms to answer.
#[cfg(windows)]
pub fn xinput_pad_present() -> bool {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    (0..4u32).any(|slot| {
        let mut state = XINPUT_STATE::default();
        // SAFETY: room for the state.
        unsafe { XInputGetState(slot, &mut state) == 0 }
    })
}

#[cfg(not(windows))]
pub fn xinput_pad_present() -> bool {
    false
}

/// Installs the DualSense adaptive-trigger, R2 vehicle notch, PS5 rumble curve,
/// dynamic lightbar, and USB PadHaptics audio hooks, and registers a console
/// control handler so Ctrl+C / console close releases active triggers cleanly.
pub fn install_dualsense_triggers() {
    #[cfg(windows)]
    {
        playstation::install_hook();
        haptics::install();
        install_console_ctrl_handler();
    }
}

/// Updates the DualSense LED light bar colour live from the F10 menu
/// (`None` or `"dynamic"` returns control to the title's live light bar).
pub fn set_dualsense_lightbar(spec: Option<&str>) {
    playstation::set_live_lightbar(spec);
}

/// Toggles USB PadHaptics live from the F10 menu when the mixer hook is active.
/// Returns `false` if haptics was disabled at startup and requires a restart.
pub fn set_dualsense_haptics(mode: &str) -> bool {
    #[cfg(windows)]
    {
        haptics::set_live_mode(mode)
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        false
    }
}

/// Whether the PadHaptics mixer hook is installed for live toggling.
pub fn dualsense_haptics_live() -> bool {
    #[cfg(windows)]
    {
        haptics::is_hooked()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Updates the USB PadHaptics actuator gain live in dB from the F10 menu.
pub fn set_dualsense_haptics_gain_db(db: f32) {
    haptics::set_gain_db(db);
}

/// The gain the actuators start with when nothing sets one, in dB: +8, or 0 with the PS5 feel's
/// gain in the title's code (`haptics/more.rs`, `CMAC_DS_PS5_FEEL`). F1's gain row shows it (2026-12-22).
pub fn dualsense_haptics_start_gain_db() -> f32 {
    haptics::more::start_gain_db()
}

/// Updates the DualSense adaptive trigger effect intensity live from the F10 menu
/// (`"strong"`, `"medium"`, `"weak"`, or `"off"`).
pub fn set_dualsense_trigger_intensity(spec: &str) {
    playstation::set_live_trigger_intensity(spec);
}

/// Releases DualSense adaptive triggers (`0x05`), stops rumble motors on all
/// connected PlayStation and XInput pads, and stops USB PadHaptics streaming.
/// Safe to call from any exit path (`lifecycle::end`, `kernel::exit`, crashes).
pub fn shutdown() {
    #[cfg(windows)]
    {
        haptics::stop();
        playstation::stop_rumble();
        host::stop_xinput_rumble();
    }
}

#[cfg(windows)]
fn install_console_ctrl_handler() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    unsafe extern "system" fn on_ctrl(ctrl_type: u32) -> i32 {
        // CTRL_C_EVENT (0), CTRL_BREAK_EVENT (1), CTRL_CLOSE_EVENT (2).
        if ctrl_type <= 2 {
            shutdown();
        }
        0 // FALSE: continue to default handler after pads are released.
    }
    INSTALLED.call_once(|| {
        // SAFETY: valid process-lifetime console control handler.
        unsafe {
            SetConsoleCtrlHandler(Some(on_ctrl), 1);
        }
    });
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;

/// Devices: host pad slots, the keyboard's stand-in pad, the keyboard.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const DEVICES: usize = PADS + 2;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 32;
const POLL: Duration = Duration::from_millis(8);

/// The keyboard's stand-in gamepad (virtual key, button); README lists it.
/// Sticks: W/A/S/D left, I/J/K/L right; triggers Z and C.
const FALLBACK_BUTTONS: [(u8, u32); 14] = [
    (0x1B, MENU), // Esc
    (0x09, VIEW), // Tab
    (0x0D, A),    // Enter
    (0x08, B),    // Backspace
    (b'X', X),
    (b'Y', Y),
    (0x26, UP), // arrows
    (0x28, DOWN),
    (0x25, LEFT),
    (0x27, RIGHT),
    (b'Q', LEFT_SHOULDER),
    (b'E', RIGHT_SHOULDER),
    (b'F', LEFT_STICK),
    (b'H', RIGHT_STICK),
];

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

impl PadState {
    /// Whether anything on the pad is pressed or held off its rest.
    fn pressed(&self) -> bool {
        self.buttons != 0
            || [self.left_trigger, self.right_trigger, self.left_x, self.left_y, self.right_x, self.right_y]
                .iter()
                .any(|v| v.abs() > 0.25)
    }
}

/// The kind of device the player used last, for prompts that follow it
/// (`CMAC_PROMPTS=auto`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastInput {
    /// A key, a mouse button or a mouse movement.
    KeyboardMouse,
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #5444 (abf69ac8, HolyRoses): Nintendo prompt labels and paired Joy-Con detection (2026-12-11, round 5 upstream sync).
    /// A host pad read through XInput or an unclassified SDL pad.
    Pad,
    /// A DualSense or DualShock 4 read over native HID.
    PlayStationPad,
    /// A Switch Pro or paired Joy-Con identified by SDL.
    NintendoPad,
}

/// [`LastInput`] as a number; 0 until anything is used.
static LAST_INPUT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

impl LastInput {
    const fn code(self) -> u8 {
        match self {
            Self::KeyboardMouse => 1,
            Self::Pad => 2,
            Self::PlayStationPad => 3,
            Self::NintendoPad => 4,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::KeyboardMouse),
            2 => Some(Self::Pad),
            3 => Some(Self::PlayStationPad),
            4 => Some(Self::NintendoPad),
            _ => None,
        }
    }
}

fn note_input(input: LastInput) {
    LAST_INPUT.store(input.code(), Ordering::Relaxed);
}

/// The kind of device the player used last; `None` until any is used.
pub fn last_input() -> Option<LastInput> {
    LastInput::from_code(LAST_INPUT.load(Ordering::Relaxed))
}

#[cfg(test)]
#[test]
fn each_last_device_kind_reads_back_and_nothing_used_reads_as_none() {
    for input in [LastInput::Pad, LastInput::KeyboardMouse, LastInput::PlayStationPad, LastInput::NintendoPad] {
        assert_eq!(LastInput::from_code(input.code()), Some(input));
    }
    assert_eq!(LastInput::from_code(0), None);
}

/// A pad of the host's (not the script, not the keyboard) has pressed
/// something since the start.
static HOST_PAD_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct PadActivity([AtomicU64; PADS]);

impl PadActivity {
    const fn new() -> Self { Self([const { AtomicU64::new(0) }; PADS]) }

    /// True at the start of a physical input burst, once per slot until its priority expires.
    fn observe(&self, slot: usize, pad: &PadState, now: u64) -> bool {
        if !pad.pressed() {
            return false;
        }
        // A late sample must not shorten the slot's active window.
        let previous = self.0[slot].fetch_max(now.saturating_add(300_000), Ordering::Relaxed);
        previous <= now
    }

    fn gone(&self, slot: usize) { self.0[slot].store(0, Ordering::Relaxed); }

    /// A pad pressed something within its 300 ms window.
    fn any_recent(&self, now: u64) -> bool {
        self.0.iter().any(|until| now < until.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    fn maps_keys(&self, mode: mouse::ControlsMode, ever_used: bool, now: u64) -> bool {
        mixed_maps_keys(mode, false, self.any_recent(now), ever_used)
    }
}

/// Whether the keyboard and mouse drive the pad: always with keyboard and mouse controls; in
/// pad controls only until a pad was used (the legacy keyboard stand-in); in auto while no pad
/// pressed anything for 300 ms, or always with mixed input (`CMAC_MIXED_INPUT`, no mode flip:
/// pad, keyboard and mouse at once, ported from larp-more-better v0.8.1 (GPL-3.0)
/// `mixed_maps_keys`; lane inputa, 2026-12-22).
fn mixed_maps_keys(mode: mouse::ControlsMode, mixed: bool, pad_recent: bool, ever_used: bool) -> bool {
    match mode {
        mouse::ControlsMode::Auto => mixed || !pad_recent,
        mouse::ControlsMode::Mnk => true,
        // Preserve the legacy keyboard stand-in in pad mode.
        mouse::ControlsMode::Pad => !ever_used,
    }
}

static ACTIVITY: PadActivity = PadActivity::new();

/// Both native HID and packet-based backends reach this before any keyboard mapping.
fn observe_host_pad(slot: usize, pad: &PadState) {
    if ACTIVITY.observe(slot, pad, now()) {
        #[cfg(windows)]
        mouse::on_controller_gesture();
    }
}

fn maps_keys() -> bool {
    mixed_maps_keys(mouse::controls_mode(), mixed_input_enabled(), ACTIVITY.any_recent(now()), HOST_PAD_USED.load(Ordering::Relaxed))
}

/// Mixed input (`CMAC_MIXED_INPUT=1`; off by default, this engine's mode flip kept until the
/// user's feel check): with `CMAC_CONTROLS=auto` a pad press no longer takes the keyboard's
/// mapping away for 300 ms, so a held pad stick, the keys and the mouse all count at once, and a
/// held key that is not a move key (push to talk) no longer flips the prompts back to the keyboard
/// while the pad is used. Ported from larp-more-better v0.8.1 (GPL-3.0) `LARP_MIXED_INPUT` (its
/// #66); lane inputa, 2026-12-22.
static MIXED_INPUT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether mixed input is on ([`MIXED_INPUT`]: 0 not read yet, 1 off, 2 on).
pub(crate) fn mixed_input_enabled() -> bool {
    match MIXED_INPUT.load(Ordering::Relaxed) {
        0 => {
            let on = cmac_core::switch::on("CMAC_MIXED_INPUT");
            MIXED_INPUT.store(1 + u8::from(on), Ordering::Relaxed);
            on
        }
        v => v == 2,
    }
}

/// Event 666 (`input_mix`) between polls: whether it was told, the device and mapping last told,
/// the changes and hand-offs so far, and the events of the current second (at most 10).
#[derive(Debug, Default)]
struct MixTrack {
    told: bool,
    source: u64,
    mapped: bool,
    changes: u64,
    handoffs: u64,
    second: u64,
    in_second: u32,
}

impl MixTrack {
    /// A poll's mixed-input switch, controls mode code, device used last and keyboard mapping at
    /// `now_us`: event 666's payload at the first poll and at each change (counts stay whole when
    /// the 10-a-second cap drops one).
    fn step(&mut self, mixed: bool, mode: u64, source: u64, mapped: bool, now_us: u64) -> Option<[u64; 4]> {
        use mudskipper_blackbox::payload::pack_u32x2;
        let first = !self.told;
        let source_changed = !first && source != self.source;
        let mapped_changed = !first && mapped != self.mapped;
        self.changes += u64::from(source_changed);
        self.handoffs += u64::from(mapped_changed);
        let before = std::mem::replace(&mut self.source, source);
        self.mapped = mapped;
        self.told = true;
        if !(first || source_changed || mapped_changed) {
            return None;
        }
        let second = now_us / 1_000_000;
        if second != self.second {
            self.second = second;
            self.in_second = 0;
        }
        self.in_second += 1;
        (self.in_second <= 10).then(|| {
            [pack_u32x2(u64::from(mixed), mode), pack_u32x2(source, before), self.changes, pack_u32x2(u64::from(mapped), self.handoffs)]
        })
    }
}

static MIX: Mutex<MixTrack> = Mutex::new(MixTrack { told: false, source: 0, mapped: false, changes: 0, handoffs: 0, second: 0, in_second: 0 });

/// From the poll: event 666 at the first poll the black box runs for and at each change.
fn tell_mix(mapped: bool) {
    if !mudskipper_blackbox::running() {
        return;
    }
    let mode = match mouse::controls_mode() {
        mouse::ControlsMode::Auto => 0,
        mouse::ControlsMode::Mnk => 1,
        mouse::ControlsMode::Pad => 2,
    };
    let source = u64::from(LAST_INPUT.load(Ordering::Relaxed));
    let told = lock(&MIX).step(mixed_input_enabled(), mode, source, mapped, now());
    if let Some(p) = told {
        mudskipper_blackbox::event(mudskipper_blackbox::EventKind::InputMix, p);
    }
}

#[cfg(test)]
#[test]
fn mixed_input_keeps_the_keyboard_mapped_in_auto_and_changes_nothing_else() {
    use mouse::ControlsMode::{Auto, Mnk, Pad};
    // From larp-more-better v0.8.1's `mixed_input_env_deadzone_and_auto_switching_contract`.
    assert!(mixed_maps_keys(Mnk, true, true, true));
    assert!(mixed_maps_keys(Auto, true, true, true));
    assert!(mixed_maps_keys(Auto, true, false, false));
    assert!(!mixed_maps_keys(Pad, true, false, true));
    assert!(mixed_maps_keys(Pad, true, false, false));
    // Off: this engine's own (the mode flip in auto).
    assert!(mixed_maps_keys(Mnk, false, true, true));
    assert!(!mixed_maps_keys(Pad, false, false, true));
    assert!(!mixed_maps_keys(Auto, false, true, true));
    assert!(mixed_maps_keys(Auto, false, false, true));
}

#[cfg(test)]
#[test]
fn the_input_mix_is_told_at_the_start_and_each_change_at_most_ten_a_second() {
    use mudskipper_blackbox::payload::pack_u32x2;
    let mut t = MixTrack::default();
    assert_eq!(t.step(true, 0, 0, true, 1_000), Some([pack_u32x2(1, 0), 0, 0, pack_u32x2(1, 0)]));
    assert_eq!(t.step(true, 0, 0, true, 2_000), None);
    assert_eq!(t.step(true, 0, 2, true, 3_000), Some([pack_u32x2(1, 0), pack_u32x2(2, 0), 1, pack_u32x2(1, 0)]));
    assert_eq!(t.step(false, 0, 2, false, 4_000), Some([pack_u32x2(0, 0), pack_u32x2(2, 2), 1, pack_u32x2(0, 1)]));
    // Flapping: the 11th event in a second is dropped, its count kept.
    for i in 0..20u64 {
        t.step(false, 0, 1 + (i % 2), false, 2_000_000 + i);
    }
    assert_eq!(t.changes, 21);
    assert_eq!(t.step(false, 0, 1, false, 3_000_000).map(|p| p[2]), Some(22));
}

#[cfg(test)]
#[test]
fn a_late_pad_sample_cannot_shorten_an_active_burst() {
    use mouse::ControlsMode::Auto;
    let activity = PadActivity::new();
    let pressed = PadState { buttons: A, ..Default::default() };

    assert!(activity.observe(0, &pressed, 200_000));
    assert!(!activity.observe(0, &pressed, 100_000));
    assert!(!activity.maps_keys(Auto, true, 499_999));
    assert!(activity.maps_keys(Auto, true, 500_000));
    assert!(activity.observe(0, &pressed, 500_000));
}

#[cfg(test)]
#[test]
fn idle_or_disconnected_pads_hand_mapped_input_back_without_stealing_it_from_another_pad() {
    use mouse::ControlsMode::{Auto, Mnk, Pad};
    let activity = PadActivity::new();
    let pressed = PadState { buttons: A, ..Default::default() };
    assert!(!activity.observe(0, &PadState { left_x: 0.1, ..Default::default() }, 10));
    assert!(activity.maps_keys(Auto, false, 10));
    assert!(activity.observe(0, &pressed, 100));
    assert!(!activity.maps_keys(Auto, true, 101));
    assert!(activity.maps_keys(Mnk, true, 101));
    // Polling a held, unchanged packet renews its priority.
    assert!(!activity.observe(0, &pressed, 290_100));
    activity.observe(1, &pressed, 300_000);
    activity.gone(0);
    assert!(!activity.maps_keys(Auto, true, 599_999));
    assert!(activity.maps_keys(Auto, true, 600_000));
    activity.observe(1, &pressed, 610_000);
    activity.gone(1);
    assert!(activity.maps_keys(Auto, true, 610_001));
    assert!(!activity.maps_keys(Pad, true, 610_001));
}
/// Per host slot: the times the host's state for it changed (its packet
/// number), since the last report.
static HOST_PACKETS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];
/// Per host slot: by how much its packet number rose, since the last
/// report (above [`HOST_PACKETS`]: the host's state changed more than once
/// between two polls).
static HOST_PACKET_STEPS: [AtomicU64; PADS] = [const { AtomicU64::new(0) }; PADS];

/// What a read of a host slot with a pad feeds besides its state, for
/// either host source: the counts of its packet number ([`HOST_PACKETS`],
/// [`HOST_PACKET_STEPS`]), a debug line per press and release, and
/// [`HOST_PAD_USED`].
#[derive(Default)]
struct Packets {
    /// The packet number last seen per slot.
    packet: [Option<u32>; PADS],
    /// Per slot, what was down when last read: XInput's button bits, and
    /// above them the two triggers past half way.
    down: [u32; PADS],
}

impl Packets {
    /// A read of `slot`: its packet number (a count of the host state's
    /// changes), what is down (in [`Packets::down`]'s layout), its state.
    fn read(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState) {
        self.read_as(slot, packet, down, pad, LastInput::Pad);
    }

    /// Keep SDL's controller family with the input snapshot that caused it.
    fn read_as(&mut self, slot: usize, packet: u32, down: u32, pad: &PadState, input: LastInput) {
        let steps = self.packet[slot].map_or(0, |before| packet.wrapping_sub(before));
        if self.packet[slot] != Some(packet) {
            self.packet[slot] = Some(packet);
            stats::host_packet(slot, steps);
        }
        // A line per press and release, with the log's own time: beside
        // the kernel's time for the same event (`evtest` on the pad) it
        // gives the delay below this read.
        if down != self.down[slot] {
            tracing::debug!(
                "input edge: host slot {slot} buttons {:#06x} -> {:#06x}, triggers down (left, right) {:?} -> {:?}, \
                 packet number up {steps}",
                self.down[slot] & 0xffff,
                down & 0xffff,
                (self.down[slot] >> 16 & 1, self.down[slot] >> 17 & 1),
                (down >> 16 & 1, down >> 17 & 1),
            );
            self.down[slot] = down;
        }
        observe_host_pad(slot, pad);
        if pad.pressed() {
            note_input(input);
            mouse::note_pad_activity();
        }
        if !HOST_PAD_USED.load(Ordering::Relaxed) && pad.pressed() {
            HOST_PAD_USED.store(true, Ordering::Relaxed);
            tracing::debug!(slot, "input: first activity on a host pad");
        }
    }

    /// `slot` was found empty: the next pad there starts a count of its own.
    fn gone(&mut self, slot: usize) {
        if self.packet[slot].take().is_some() { ACTIVITY.gone(slot); }
    }
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// The host's input.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// 2026-12-18: a script can own either stick of slot zero independently.
    /// Keep synthetic input exact even if its value happens to match the pad.
    fn scripted_sticks(&self) -> [bool; 2] {
        [false; 2]
    }
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// What sets a pad's motor speeds on the host (slot; low frequency,
    /// left; high frequency, right). Apart from the source: the host's call
    /// can block, and must not hold up the readings.
    fn rumbler(&self) -> Rumbler;
}

/// Sets the host's motor speeds for a slot: `(slot, low, high, left_trigger,
/// right_trigger)`. (The trigger motors' too since MiniXS, Androtim/MiniXS,
/// GPL-3.0-or-later, c3edca5, its #587, from CaullenOmdahl/Boxon #222; 2026-12-10.)
type Rumbler = Box<dyn FnMut(usize, u16, u16, u16, u16) + Send>;

fn fallback(keys: &[KeyState]) -> PadState {
    if mouse::mnk_enabled() {
        return mouse::mnk_pad(keys);
    }
    let on = |vk: u8| {
        if keys.iter().any(|k| k.virtual_key == vk) {
            1.0
        } else {
            0.0
        }
    };
    PadState {
        buttons: FALLBACK_BUTTONS
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: on(b'Z'),
        right_trigger: on(b'C'),
        left_x: on(b'D') - on(b'A'),
        left_y: on(b'W') - on(b'S'),
        right_x: on(b'L') - on(b'J'),
        right_y: on(b'I') - on(b'K'),
    }
}

/// A pad with the keyboard's stand-in state on top: its buttons added, and
/// a trigger or stick the keys drive taking the keys' value while held.
fn with_keys(pad: PadState, keys: &PadState) -> PadState {
    let or = |pad: f32, key: f32| if key != 0.0 { key } else { pad };
    PadState {
        buttons: pad.buttons | keys.buttons,
        left_trigger: or(pad.left_trigger, keys.left_trigger),
        right_trigger: or(pad.right_trigger, keys.right_trigger),
        left_x: or(pad.left_x, keys.left_x),
        left_y: or(pad.left_y, keys.left_y),
        right_x: or(pad.right_x, keys.right_x),
        right_y: or(pad.right_y, keys.right_y),
    }
}

/// The performance panel's keys, F9 and F3 (F3 as Mudskipper's own HUD,
/// `cmac_gpu::overlay::perf`): each press shows the next size or hides the
/// panel. The title is not given the keys.
fn perf_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const F9: u8 = 0x78;
    const F3: u8 = 0x72;
    // (The panel also reads F9 itself now and then, for when the title does
    // not poll; F3 is Mudskipper's own HUD key, R5-3 merge 2026-12-07.)
    cmac_gpu::overlay::perf::key(keys.iter().any(|k| k.virtual_key == F9 || k.virtual_key == F3));
    keys.retain(|k| k.virtual_key != F9 && k.virtual_key != F3);
    keys
}

/// F2 starts and stops a recording, F4 marks it (not with Alt: Alt+F4 stays
/// the window's), F5 shows or hides the system specs
/// (`cmac_gpu::overlay::record`, `cmac_gpu::overlay::specs`; Mudskipper's
/// keys). The title is not given the keys taken.
///
/// Since 2026-12-07 the keys are the shared hotkey table's
/// (`mudskipper_menu::keys`, plan UI-9): each acts with exactly its
/// modifiers, as in Mudskipper.
fn recording_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    use mudskipper_menu::keys::{self, Action, vk};
    const TAKEN: [(Action, u8); 3] = [(Action::Recording, vk::F2), (Action::Mark, vk::F4), (Action::Specs, vk::F5)];
    static HELD: [std::sync::atomic::AtomicBool; 3] = [const { std::sync::atomic::AtomicBool::new(false) }; 3];
    let held: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    for (i, (act, _)) in TAKEN.into_iter().enumerate() {
        let down = keys::pressed(act, &held);
        if HELD[i].swap(down, Ordering::Relaxed) != down && down {
            match act {
                Action::Recording => cmac_gpu::overlay::record::toggle(),
                Action::Mark => cmac_gpu::overlay::record::mark(),
                _ => cmac_gpu::overlay::specs::toggle(),
            }
        }
    }
    // The title is not given a key the table took (Alt+F4 stays the window's).
    keys.retain(|k| !TAKEN.iter().any(|&(act, key)| k.virtual_key == key && keys::pressed(act, &held)));
    keys
}

/// With `CMAC_TIMED_TEST=1`, `]` starts the timed test, or stops the one
/// going (`cmac_gpu::overlay::script`, Mudskipper's key); the title is not
/// given the key then. With the switch off the key is the title's.
fn timed_test_key(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    const RIGHT_BRACKET: u8 = 0xDD;
    if !cmac_gpu::overlay::script::enabled() {
        return keys;
    }
    static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // The shared hotkey table's timed-test key (2026-12-07, plan UI-9).
    let all: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let held = mudskipper_menu::keys::pressed(mudskipper_menu::keys::Action::TimedTest, &all);
    if HELD.swap(held, Ordering::Relaxed) != held && held {
        cmac_gpu::overlay::script::press();
    }
    keys.retain(|k| k.virtual_key != RIGHT_BRACKET);
    keys
}

/// Diagnostics: F7 captures the next frame with its targets
/// (`cmac_gpu::capture::key`); F8, while the pass recorder is on
/// (`cmac_gpu::passrec`), starts or stops its continuous recording. The
/// title is not given a key taken here.
///
/// Ctrl+F7 and Ctrl+F8 since 2026-12-07 (the shared hotkey table,
/// `mudskipper_menu::keys`, plan UI-9): F7 is first person and F8 the
/// crease shading in both engines. Taken before the menu reads F7, so
/// Ctrl+F7 does not also switch the view.
#[cfg(feature = "diagnostics")]
fn record_keys(mut keys: Vec<KeyState>) -> Vec<KeyState> {
    use mudskipper_menu::keys::{self, Action, vk};
    static HELD: [std::sync::atomic::AtomicBool; 2] = [const { std::sync::atomic::AtomicBool::new(false) }; 2];
    let held: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let taken = [(Action::Capture, vk::F7, true), (Action::PassRecording, vk::F8, cmac_gpu::passrec::on())];
    for (i, (act, _, on)) in taken.into_iter().enumerate() {
        if !on {
            continue;
        }
        let down = keys::pressed(act, &held);
        if HELD[i].swap(down, Ordering::Relaxed) != down && down {
            if i == 0 {
                cmac_gpu::capture::key();
            } else {
                cmac_gpu::passrec::key();
            }
        }
    }
    let ctrl = keys::mods(&held).ctrl;
    keys.retain(|k| !(ctrl && taken.iter().any(|&(_, key, on)| on && k.virtual_key == key)));
    keys
}

/// Extracts the settings-menu action bitmask, digital gamepad button bitmask
/// (excluding analog stick/trigger axes), and raw keyboard virtual keys for
/// a single poll.
fn menu_poll_state(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> (u32, u32, Vec<u8>) {
    use crate::settings as menu;
    // Virtual keys: F10 and F1, F7, the arrows, Enter, Escape, Tab, Page Up, Page Down,
    // Q and E (the tabs of the new look), Space and F (back to the default:
    // the row, the tab).
    const KEYS: [(u8, u32); 16] = [
        (0x79, menu::TOGGLE),
        // F1, as Mudskipper's menu.
        (0x70, menu::TOGGLE),
        (0x76, menu::FIRST_PERSON),
        (0x26, menu::UP),
        (0x28, menu::DOWN),
        (0x25, menu::LEFT),
        (0x27, menu::RIGHT),
        (0x0D, menu::CONFIRM),
        (0x1B, menu::BACK),
        (0x09, menu::NEXT_PAGE),
        (0x21, menu::PREV_PAGE),
        (0x22, menu::NEXT_PAGE),
        (0x51, menu::PREV_PAGE),
        (0x45, menu::NEXT_PAGE),
        (0x20, menu::RESET),
        (0x46, menu::RESET_ALL),
    ];
    const BUTTONS: [(u32, u32); 10] = [
        (UP, menu::UP),
        (DOWN, menu::DOWN),
        (LEFT, menu::LEFT),
        (RIGHT, menu::RIGHT),
        (A, menu::CONFIRM),
        (B, menu::BACK),
        (LEFT_SHOULDER, menu::PREV_PAGE),
        (RIGHT_SHOULDER, menu::NEXT_PAGE),
        (X, menu::RESET),
        (Y, menu::RESET_ALL),
    ];
    let mut held = KEYS
        .iter()
        .filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk))
        .fold(0, |all, (_, action)| all | action);
    for pad in pads.iter().flatten() {
        // Controller toggle for the F10 settings menu (Issue #32):
        // View + Menu (Back+Start / Create+Options) or LB + RB + View.
        const CHORD_VIEW_MENU: u32 = VIEW | MENU;
        const CHORD_BUMPERS_VIEW: u32 = LEFT_SHOULDER | RIGHT_SHOULDER | VIEW;
        if (pad.buttons & CHORD_VIEW_MENU) == CHORD_VIEW_MENU
            || (pad.buttons & CHORD_BUMPERS_VIEW) == CHORD_BUMPERS_VIEW
        {
            held |= menu::TOGGLE;
        }
        held |= BUTTONS.iter().filter(|(bit, _)| pad.buttons & bit != 0).fold(0, |all, (_, action)| all | action);
        // The left stick as a d-pad.
        for (on, action) in [(pad.left_y > 0.5, menu::UP), (pad.left_y < -0.5, menu::DOWN), (pad.left_x < -0.5, menu::LEFT), (pad.left_x > 0.5, menu::RIGHT)] {
            if on {
                held |= action;
            }
        }
    }
    let raw_vks: Vec<u8> = keys.iter().map(|k| k.virtual_key).collect();
    let pad_buttons = pads.iter().flatten().fold(0u32, |all, p| all | p.buttons);
    (held, pad_buttons, raw_vks)
}

/// Noclip's controls held in one poll (`crate::title_cheats`, 2026-12-09,
/// the user: "fix no clip"): W A S D or the left stick move along the
/// camera, Space or RB up, Ctrl or LB down, Shift or the left stick's click
/// faster. The title gets them too (the player only walks in the air).
/// The pads' A and X held at the last poll, for [`map_marks`].
static MAP_MARK_HELD: AtomicU32 = AtomicU32::new(0);

/// A or X newly pressed while the map is open: the waypoint is marked under
/// the map's cursor (`crate::mapmouse::mark_waypoint`, 2026-12-09).
fn map_marks(pads: &[Option<PadState>; PADS]) {
    let held = pads.iter().flatten().fold(0, |all, p| all | p.buttons) & (A | X);
    let was = MAP_MARK_HELD.swap(held, Ordering::Relaxed);
    if held & !was != 0 && crate::mapmouse::is_map_active() {
        crate::mapmouse::mark_waypoint();
    }
}

/// Start held at the last poll ([`start_presses`], 2026-12-13).
static START_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Start newly pressed while the pipelines hold the title's input (`held`):
/// the "compile all" notice shows (`cmac_gpu::pipeline::start_pressed_while_held`;
/// 2026-12-13, the user: "the complie all should not allow you to click x for
/// player on ps5 or a on xbox until they are all complied / if the user does
/// click it it will give a popup mudskipper style"). Followed every poll, so a
/// press held from before the hold counts once it is let go and pressed again.
fn start_presses(pads: &[Option<PadState>; PADS], keys: &[KeyState], held: bool) {
    let down = start_down(pads, keys);
    let was = START_HELD.swap(down, Ordering::Relaxed);
    if held && down && !was {
        cmac_gpu::pipeline::start_pressed_while_held();
    }
}

/// Whether start is held: A or Menu on a pad (Cross or Options on a
/// PlayStation one), Enter or Space on the keyboard (2026-12-13).
fn start_down(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> bool {
    keys.iter().any(|k| matches!(k.virtual_key, 0x0D | 0x20)) || pads.iter().flatten().any(|p| p.buttons & (A | MENU) != 0)
}

#[cfg(test)]
#[test]
fn start_is_a_or_menu_on_a_pad_enter_or_space_on_the_keyboard() {
    // (The "compile all" notice's press, 2026-12-13.)
    let pad = |buttons| {
        let mut pads: [Option<PadState>; PADS] = [None; PADS];
        pads[1] = Some(PadState { buttons, ..Default::default() });
        pads
    };
    let key = |vk| KeyState { virtual_key: vk, ..Default::default() };
    assert!(start_down(&pad(A), &[]));
    assert!(start_down(&pad(MENU), &[]));
    assert!(!start_down(&pad(B | X | Y | VIEW), &[]));
    assert!(start_down(&[None; PADS], &[key(0x0D)]));
    assert!(start_down(&[None; PADS], &[key(0x20)]));
    assert!(!start_down(&[None; PADS], &[key(0x1B), key(0x46)]));
}

/// Whether the button that gets the player out of a vehicle is held: Y on a
/// pad (Triangle on a PlayStation one), F or Enter on the keyboard (the seat
/// belt's, 2026-12-12 evening).
fn exit_held(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> bool {
    keys.iter().any(|k| matches!(k.virtual_key, 0x46 | 0x0D)) || pads.iter().flatten().any(|p| p.buttons & Y != 0)
}

fn fly_controls(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> u32 {
    use crate::title_cheats as fly;
    const KEYS: [(u8, u32); 11] = [
        (0x57, fly::FLY_FORWARD),
        (0x53, fly::FLY_BACK),
        (0x41, fly::FLY_LEFT),
        (0x44, fly::FLY_RIGHT),
        (0x20, fly::FLY_UP),
        (0x11, fly::FLY_DOWN),
        (0xA2, fly::FLY_DOWN),
        (0xA3, fly::FLY_DOWN),
        (0x10, fly::FLY_FAST),
        (0xA0, fly::FLY_FAST),
        (0xA1, fly::FLY_FAST),
    ];
    let mut held = KEYS.iter().filter(|(vk, _)| keys.iter().any(|k| k.virtual_key == *vk)).fold(0, |all, (_, bit)| all | bit);
    for pad in pads.iter().flatten() {
        for (on, bit) in [
            (pad.left_y > 0.3, fly::FLY_FORWARD),
            (pad.left_y < -0.3, fly::FLY_BACK),
            (pad.left_x < -0.3, fly::FLY_LEFT),
            (pad.left_x > 0.3, fly::FLY_RIGHT),
            (pad.buttons & RIGHT_SHOULDER != 0, fly::FLY_UP),
            (pad.buttons & LEFT_SHOULDER != 0, fly::FLY_DOWN),
            (pad.buttons & LEFT_STICK != 0, fly::FLY_FAST),
        ] {
            if on {
                held |= bit;
            }
        }
    }
    held
}

/// First person from a controller ([`viewchord`]).
static VIEW_CHORD: LazyLock<Mutex<viewchord::ViewChord>> = LazyLock::new(Default::default);

/// The settings menu's share of a poll (`crate::settings`): the actions
/// held on the host's pads and keyboard. While the menu takes the input
/// the title gets pads at rest and no keys.
fn menu_input(pads: &[Option<PadState>; PADS], keys: &[KeyState], first_person: bool) -> bool {
    use crate::settings as menu;
    let (held, pad_buttons, raw_vks) = menu_poll_state(pads, keys);
    let held = if first_person { held | menu::FIRST_PERSON } else { held };
    let pad_pressed = pads.iter().flatten().any(PadState::pressed);
    if pad_pressed || !keys.is_empty() {
        menu::from_pad(pad_pressed && keys.is_empty());
    }
    menu::input_with_state(held, pad_buttons, &raw_vks)
}

#[cfg(test)]
#[test]
fn menu_poll_state_boundary_between_analog_drift_and_digital_close_button() {
    use crate::settings as menu;
    use std::time::{Duration, Instant};

    let t0 = Instant::now();
    let t1 = t0 + Duration::from_millis(20);

    // Analog drift above the old 0.25 PadState::pressed() threshold (and up to
    // the 0.5 stick-to-direction boundary) must not hold title input after the
    // digital close button releases, while the held digital close button itself
    // remains swallowed until release (#1254).
    let drifting_close = PadState {
        buttons: B,
        left_x: 0.35,
        right_y: -0.35,
        left_trigger: 0.35,
        ..Default::default()
    };
    assert!(drifting_close.pressed());
    let pads_closing = [Some(drifting_close), None, None, None];
    let (held_close, btns_close, vks_close) = menu_poll_state(&pads_closing, &[]);
    assert_eq!(held_close, menu::BACK);
    assert_eq!(btns_close, B);
    let sw = menu::Swallow::start(held_close, btns_close, &vks_close, t0);
    // Digital close button still held: stays swallowed.
    assert!(sw.active(held_close, btns_close, &vks_close, t1));

    // Release B while keeping analog drift above 0.25: PadState::pressed() is
    // still true, but menu_poll_state emits no action or digital button, so
    // swallow ends immediately.
    let drifting_idle = PadState {
        buttons: 0,
        ..drifting_close
    };
    assert!(drifting_idle.pressed());
    let (held_drift, btns_drift, vks_drift) = menu_poll_state(&[Some(drifting_idle), None, None, None], &[]);
    assert_eq!((held_drift, btns_drift), (0, 0));
    assert!(!sw.active(held_drift, btns_drift, &vks_drift, t1));

    // Exact 0.5 boundary still emits no direction; above 0.5 maps to RIGHT
    // without setting pad_buttons, and does not keep a B-close swallow active.
    let at_half = PadState { left_x: 0.5, ..Default::default() };
    assert!(at_half.pressed());
    assert_eq!(menu_poll_state(&[Some(at_half), None, None, None], &[]).0, 0);

    let past_half = PadState { left_x: 0.55, ..Default::default() };
    let (held_past, btns_past, vks_past) = menu_poll_state(&[Some(past_half), None, None, None], &[]);
    assert_eq!((held_past, btns_past), (menu::RIGHT, 0));
    assert!(!sw.active(held_past, btns_past, &vks_past, t1));

    // The same stick direction on both sides of closing F10 must not extend
    // the block once the digital closer releases (#3646).
    let held_left = PadState { left_x: -0.55, ..Default::default() };
    let pads_left = [Some(held_left), None, None, None];
    let (left, buttons, keys) = menu_poll_state(&pads_left, &[]);
    assert_eq!((left, buttons), (menu::LEFT, 0));
    let closing = PadState { buttons: B, ..held_left };
    let (h, b, v) = menu_poll_state(&[Some(closing), None, None, None], &[]);
    let sw_deflected = menu::Swallow::start(h, b, &v, t0);
    assert!(sw_deflected.active(h, b, &v, t1));
    assert!(!sw_deflected.active(left, buttons, &keys, t1));

    // A real D-pad or keyboard Left still blocks until it releases, even
    // when the stick keeps producing that same menu action.
    let dpad = menu::Swallow::start(menu::LEFT, LEFT, &[], t0);
    assert!(dpad.active(left, LEFT, &[], t1));
    assert!(!dpad.active(left, 0, &[], t1));
    let arrow = menu::Swallow::start(menu::LEFT, 0, &[0x25], t0);
    assert!(arrow.active(left, 0, &[0x25], t1));
    assert!(!arrow.active(left, 0, &[], t1));

    // Controller close chord (View+Menu) with analog drift stays swallowed
    // across a slow (~1 s) hold while either chord button is held, then
    // releases despite ongoing drift (or at SWALLOW_MAX if held past the cap).
    let chord_close = PadState { buttons: VIEW | MENU, left_x: 0.35, ..Default::default() };
    let (ch, cb, cv) = menu_poll_state(&[Some(chord_close), None, None, None], &[]);
    assert_eq!((ch, cb), (menu::TOGGLE, VIEW | MENU));
    let sw_chord = menu::Swallow::start(ch, cb, &cv, t0);
    let at_1s = t0 + Duration::from_secs(1);
    assert!(sw_chord.active(ch, cb, &cv, at_1s));
    let view_only = PadState { buttons: VIEW, left_x: 0.35, ..Default::default() };
    let (vh, vb, vv) = menu_poll_state(&[Some(view_only), None, None, None], &[]);
    assert!(sw_chord.active(vh, vb, &vv, at_1s));
    let menu_only = PadState { buttons: MENU, left_x: 0.35, ..Default::default() };
    let (mh, mb, mv) = menu_poll_state(&[Some(menu_only), None, None, None], &[]);
    assert!(sw_chord.active(mh, mb, &mv, at_1s));
    assert!(!sw_chord.active(held_drift, btns_drift, &vks_drift, at_1s + Duration::from_millis(50)));
    assert!(!sw_chord.active(ch, cb, &cv, t0 + menu::SWALLOW_MAX));
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..4].copy_from_slice(b"cmac");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency, plus trigger motors when DualSense
            // adaptive triggers are not explicitly disabled (allows late-connected
            // PlayStation pads to receive trigger rumble fallback too).
            rumble_motors: if index < PADS {
                if playstation::hooks_enabled() { 0xF } else { 0x3 }
            } else {
                0
            },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    history: VecDeque<Ref>,
}

struct State {
    mapped: bool,
    taps: [taps::Taps; FALLBACK + 1],
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
    /// The keys held at the last poll, for mixed input's fresh presses (lane inputa, 2026-12-22).
    prev_vks: Vec<u8>,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// Sets motor speeds on the host; taken by the rumble thread alone.
    rumbler: Mutex<Rumbler>,
    /// The motor levels `(low, high, left_trigger, right_trigger)` the title
    /// asked for last on each pad and the rumble thread has not set yet, all
    /// four at once. (Four levels since MiniXS c3edca5, 2026-12-10; it was an
    /// atomic of the two with a set bit.)
    pending_rumble: Mutex<[Option<(u16, u16, u16, u16)>; PADS]>,
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

impl Hub {
    fn new(source: Box<dyn Source>) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            rumbler: Mutex::new(source.rumbler()),
            pending_rumble: Mutex::new([None; PADS]),
            source: Mutex::new(source),
            state: Mutex::new(State {
                mapped: true,
                taps: Default::default(),
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
                prev_vks: Vec::new(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source);
        cmac_gpu::on_every_report(stats::report);
        cmac_gpu::queue::on_present(stats::presented);
        hub.poll();
        std::thread::spawn(move || {
            cmac_tracy::thread_name("gameinput: poll");
            super::placement::title_thread();
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        std::thread::spawn(move || {
            cmac_tracy::thread_name("gameinput: rumble");
            loop {
                std::thread::sleep(POLL);
                hub.rumble();
            }
        });
        hub
    }

    /// Sets on the host the motor levels the title asked for since the last
    /// time, the newest per pad (all four motors at once: MiniXS c3edca5,
    /// 2026-12-10).
    fn rumble(&self) {
        let pending = std::mem::take(&mut *lock(&self.pending_rumble));
        for (slot, speeds) in pending.into_iter().enumerate() {
            if let Some((low, high, left_trigger, right_trigger)) = speeds {
                (lock(&self.rumbler))(slot, low, high, left_trigger, right_trigger);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        stats::poll_begins();
        // 2026-12-18: capture script ownership with the same sample as its axes.
        let (mut pads, keys, scripted) = {
            let asked = Instant::now();
            let mut source = lock(&self.source);
            let wait = asked.elapsed();
            let mut pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            // `CMAC_TRAINER=1`: publish host pad buttons to Z-ROX's shared page and hold menu buttons while open.
            let all_buttons = pads.iter().flatten().fold(0u32, |b, p| b | p.buttons);
            let held_by_trainer = menu_share::exchange(all_buttons);
            if held_by_trainer != 0 {
                for pad in pads.iter_mut().flatten() {
                    pad.buttons &= !held_by_trainer;
                }
            }
            let typed = Instant::now();
            let keys = source.keys();
            stats::poll_host(wait, typed.elapsed());
            (pads, keys, source.scripted_sticks())
        };
        #[cfg(feature = "diagnostics")]
        let keys = record_keys(keys);
        let keys = perf_key(keys);
        let keys = recording_keys(keys);
        let keys = timed_test_key(keys);
        // Neutralise mapped mouse buttons as well as host keys/pads while
        // the settings overlay or pipeline prewarm owns input.
        // (Both asked each poll since 2026-12-13: a press of start while only
        // the pipelines hold the input shows the "compile all" notice,
        // [`start_presses`].)
        // (The menu reads the pads as they are; the title's lose what `viewchord` keeps back.)
        let read = pads;
        let first_person = lock(&VIEW_CHORD).read(&mut pads, Instant::now(), crate::mapmouse::is_map_active());
        let menu = menu_input(&read, &keys, first_person);
        let pipelines = cmac_gpu::pipeline::holding_input();
        start_presses(&pads, &keys, pipelines && !menu);
        let blocked = menu || pipelines;
        // Noclip's controls, read while it is on (the mod menu, 2026-12-09).
        if crate::title_cheats::noclip() {
            crate::title_cheats::set_fly_controls(if blocked { 0 } else { fly_controls(&pads, &keys) });
        }
        // The exit button, read while the seat belt is on: a leave of the
        // player's soon after it is their own (2026-12-12 evening, the user:
        // "seatbelt and motorbike grip no fall off").
        if crate::title_cheats::seat_belt() && !blocked && exit_held(&pads, &keys) {
            crate::title_cheats::note_exit_held();
        }
        // A or X newly pressed on the map (Cross or Square on a PlayStation
        // pad) marks the waypoint under the map's cursor for the mod menu's
        // Teleport to waypoint (2026-12-09, the user: "it says no waypoint set").
        if !blocked {
            map_marks(&pads);
            // 2026-12-18: F1, host activity and map navigation use full travel.
            // Shape gameplay before the keyboard and mouse are merged.
            sticks::apply(&mut pads, scripted, crate::mousehook::pad_gameplay);
        }
        // Reflex 2 Frame Warp (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later;
        // 2026-12-19): no warp while the menu or the pipelines hold the input; the
        // seat and the shaped right stick, for its aim prediction.
        cmac_gpu::framewarp::set_menu_locked(blocked);
        if cmac_gpu::framewarp::active() {
            cmac_gpu::framewarp::set_vehicle(!matches!(crate::vehicle::seat(), crate::vehicle::Seat::None));
            if !blocked {
                let (rx, ry) = pads[0].map_or((0.0, 0.0), |p| (p.right_x, p.right_y));
                cmac_gpu::framewarp::record_stick(rx, ry);
            }
        }
        let events = self.state().poll(&self.devices, pads, keys, blocked);
        stats::polled();
        self.deliver(events);
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        mut pads: [Option<PadState>; PADS],
        mut keys: Vec<KeyState>,
        blocked: bool,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        if blocked {
            pads = pads.map(|p| p.map(|_| PadState::default()));
            keys.clear();
        }
        // With mixed input, the keys count as used only for a move key held or a bound key's fresh
        // press while no pad is pressed (larp-more-better v0.8.1's `triggers_kbm_switch`), so a held
        // push-to-talk key does not flip the prompts back while the pad is used.
        let keys_used = if mixed_input_enabled() && !keys.is_empty() {
            let pad_now = pads.iter().flatten().any(PadState::pressed);
            !pad_now && keys.iter().any(|k| mouse::triggers_kbm_switch(k.virtual_key, !self.prev_vks.contains(&k.virtual_key)))
        } else {
            !keys.is_empty()
        };
        self.prev_vks.clear();
        self.prev_vks.extend(keys.iter().map(|k| k.virtual_key));
        if keys_used {
            mouse::note_kbm_activity();
            note_input(LastInput::KeyboardMouse);
        }
        let any_pad = pads.iter().any(Option::is_some);
        let mapped = !blocked && maps_keys();
        if std::mem::replace(&mut self.mapped, mapped) != mapped {
            // Relative mouse packets received during the other device's turn
            // must not all become one turn of the camera on hand-off.
            mouse::discard_motion();
        }
        tell_mix(mapped);
        let typed = if mapped { fallback(&keys) } else { PadState::default() };
        let capture = mapped && mouse::mouse_captured();
        let fallback = (!any_pad).then(PadState::default);
        for (slot, pad) in pads.into_iter().chain([fallback]).enumerate() {
            // The keyboard also presses every connected pad: hosts list
            // pads that press nothing (a keyboard's analog-joystick
            // interface, a virtual copy of a pad), and with one listed the
            // stand-in is gone, so a title waiting on "its" pad (at its
            // start screen) never heard the keyboard.
            let keys = self.taps[slot].poll(typed, capture && pad.is_some(), now);
            let pad = pad.map(|p| with_keys(p, &keys));
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        // The keys as the title gets them (none while the menu is open), against those it was given
        // last: a new one takes the open map back from the mouse (vodka v0.9.0, a2442c8; 2026-12-22).
        if switches::map_key_takeback() {
            let previous = match self.slots[KEYBOARD].history.back().map(|r| &r.value) {
                Some(Value::Keys(keys)) => keys.as_slice(),
                _ => &[],
            };
            mouse::on_new_keys(&keys, previous, crate::mapmouse::is_map_active);
        }
        self.update(devices, KEYBOARD, Some(Value::Keys(keys)), now, &mut events);
        events
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went.
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            slot.sequence += 1;
            if let Value::Pad(pad) = &value {
                stats::changed(index, slot.sequence, now, pad);
            }
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::debug!(device = index, connected = !was, "input device: connection changed");
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

/// The host's input: pads from SDL when it starts, else from XInput and,
/// unless `CMAC_DUALSENSE=0`, PlayStation pads over HID; the keyboard either
/// way. (The first sentence as upstream #2228, Mike, 984f8ded, has it;
/// 2026-12-11, round 3 upstream sync.)
///
/// A PlayStation pad connected at the start is read by our own HID reader
/// (`playstation`, beside XInput) instead of SDL (2026-12-08, the user: "the
/// haptic feedback on the triggers isnt working"). Only that reader writes the
/// title's adaptive-trigger effects and light bar to the pad; the SDL source
/// sends rumble alone. The game's logs showed the effects arriving for L2 and
/// R2 while SDL held the pad. SDL3.dll now always comes with cmac (packed in
/// the launcher), so SDL always won. `CMAC_DS_TRIGGERS=0` (or
/// `CMAC_DUALSENSE=0`) keeps SDL for such a pad, as before.
fn host() -> Box<dyn Source> {
    // 2026-12-20: whether or not a PlayStation pad is connected yet. Chosen once,
    // at the start, SDL held a DualSense plugged in after it for the whole run,
    // and the triggers stayed dead (the owner: "TRIGGER HAPTICS ARE OFF AGAIN ...
    // they should alwasy be on"; the 18:07 run's pad came 70 s in). Our reader
    // scans for pads every `SCAN` and reads Xbox pads through XInput; a pad only
    // SDL knows (Switch, generic) wants `CMAC_DUALSENSE=0`, the launcher's
    // "PlayStation input: SDL".
    #[cfg(windows)]
    if playstation::hooks_enabled() {
        tracing::info!(
            connected = playstation::present(),
            "host pads: PlayStation pads are read from HID for their adaptive triggers and light bar, not SDL, also when plugged in later (CMAC_DS_TRIGGERS=0 uses SDL)"
        );
        return Box::new(host::Host::default());
    }
    match sdl::start() {
        Ok(sdl) => sdl,
        Err(why) => {
            let hid = playstation::mode() != playstation::Mode::Off;
            tracing::warn!("{}", no_sdl_note(hid, &why));
            Box::new(host::Host::default())
        }
    }
}

/// The log line when SDL does not start, saying which pads cmac's own backend
/// reads: XInput's, and DualShock 4 / DualSense over HID when `hid`.
fn no_sdl_note(hid: bool, why: &str) -> String {
    if hid {
        format!("host pads: from XInput, and DualShock 4 / DualSense over HID: {why}")
    } else {
        format!(
            "host pads: from XInput only (CMAC_DUALSENSE=0 turns off DualShock 4 / DualSense over HID): {why}"
        )
    }
}

#[cfg(test)]
#[test]
fn no_sdl_note_names_the_hid_pads_only_when_they_are_read() {
    let on = no_sdl_note(true, "SDL3.dll not loaded from X");
    assert_eq!(
        on,
        "host pads: from XInput, and DualShock 4 / DualSense over HID: SDL3.dll not loaded from X"
    );
    let off = no_sdl_note(false, "SDL3.dll not loaded from X");
    assert!(off.starts_with("host pads: from XInput only"));
    assert!(off.contains("CMAC_DUALSENSE=0"));
    assert!(off.ends_with(": SDL3.dll not loaded from X"));
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| {
    switches::log();
    Hub::start(script::wrap(host()))
});

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::debug!("GameInputCreate: called");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input: QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    stats::timestamp();
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Current, hub.index(device));
    let mut state = hub.state();
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(newest)
            .max_by_key(|r| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i),
        }
    };
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = found.map(|r| r.sequence),
        "input: current reading"
    );
    counted(&state, hub.index(device), found, true);
    let seen = found.and_then(|r| match r.value {
        Value::Pad(p) => Some((hub.index(r.device)?, p)),
        _ => None,
    });
    let result = hand(out, found);
    if result == S_OK && let Some((slot, pad)) = seen { state.taps[slot].read(pad); }
    result
}

/// Counts what a reading call on `device` answers (`stats`).
fn counted(state: &State, device: Option<usize>, found: Option<&Ref>, current: bool) {
    match found {
        Some(r) if matches!(r.value, Value::Pad(_)) => {
            // SAFETY: our readings name one of the hub's devices.
            let index = unsafe { (*r.device).index };
            let newest = state.slots[index].sequence;
            stats::pad_reading(index, r.sequence, r.timestamp, newest, current);
        }
        Some(_) => {}
        None => stats::failed(device, false),
    }
}

/// The reading after (`forward`) or before `reference` on its device.
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    let call = if forward {
        stats::Call::Next
    } else {
        stats::Call::Previous
    };
    stats::call(call, hub.index(reference.device));
    // shortcut: with no device given only the reference's device is walked,
    // not every device's readings in time order; the title walks
    // only keyboard readings (one device) and the current pad's previous one.
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    let history = &state.slots[index].history;
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        stats::failed(Some(index), true);
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    counted(&state, Some(index), found, false);
    hand(out, found)
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    stats::call(stats::Call::Temporal, hub.index(device));
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    let found = history.iter().rev().find(|r| r.timestamp <= time);
    counted(&state, Some(index), found, false);
    hand(out, found)
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input: reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::debug!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input: device callback registered"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub.returned.wait(state).unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input: dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("input: aggregate device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    match hub(this).devices.iter().find(|d| d.info.id == *id) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// The title sends trigger levels in slot 0x50. XInput has no trigger motors;
// SDL drives them (`SDL_RumbleGamepadTriggers`) on pads that have them, with
// `CMAC_IMPULSE_TRIGGERS` on (`sdl::impulse_triggers`; MiniXS c3edca5,
// 2026-12-10: they were dropped), and PlayStation pads take the levels as
// adaptive-trigger levels (`playstation::set_levels`).
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.index >= PADS {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    // The call returns at once, as the API's does: the levels are left for
    // the rumble thread, which sets the newest on the host. The title calls
    // this from its input update; the host's call can block, and under the
    // source's lock it held up the readings as well.
    let asked = Instant::now();
    // (With the trigger motors' levels: MiniXS c3edca5, 2026-12-10.)
    lock(&device.hub().pending_rumble)[device.index] =
        Some((speed(low), speed(high), speed(left_trigger), speed(right_trigger)));
    stats::rumble(asked.elapsed());
}

extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device: method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        Value::Pad(_) => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    match &reading(this).value {
        Value::Pad(state) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    nothing as *const (),           // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

/// Host input: XInput pads, the keyboard while our process has focus.
mod host {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow (up to 67 ms),
    /// so a thread of its own does it, this often
    /// ([`empty_slots`]); the poll thread asks only about slots with a pad.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);
    /// Per host slot: a pad was there when it was last asked about.
    static CONNECTED: [std::sync::atomic::AtomicBool; PADS] = [const { std::sync::atomic::AtomicBool::new(false) }; PADS];
    /// A trigger pressed past this counts as down in the edge lines.
    const TRIGGER_DOWN: u8 = 128;

    /// Asks XInput about every slot that had no pad when last asked.
    fn empty_slots() {
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.load(Ordering::Relaxed) {
                continue;
            }
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let found = unsafe { XInputGetState(slot as u32, &mut state) } == 0;
            stats::get_state(asked.elapsed(), false);
            connected.store(found, Ordering::Relaxed);
        }
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    /// Our button bits as XInput's.
    pub(super) fn xinput_buttons(buttons: u32) -> u16 {
        BUTTONS.iter().filter(|(_, bit)| buttons & bit != 0).fold(0, |all, (host, _)| all | host)
    }

    /// Native PlayStation HID pad IDs currently assigned to each slot.
    static PS_SLOT_IDS: [AtomicU64; PADS] = [const { AtomicU64::new(u64::MAX) }; PADS];

    fn ps_slot(slot: usize, id: u64) {
        if PS_SLOT_IDS[slot].load(Ordering::Relaxed) != id {
            ACTIVITY.gone(slot);
            PS_SLOT_IDS[slot].store(id, Ordering::Relaxed);
        }
    }

    fn xinput_state(slot: usize, packets: &mut Packets) -> Option<XINPUT_STATE> {
        if CONNECTED[slot].load(Ordering::Relaxed) {
            let mut state = XINPUT_STATE::default();
            let asked = Instant::now();
            // SAFETY: room for the state.
            let failed = unsafe { XInputGetState(slot as u32, &mut state) } != 0;
            stats::get_state(asked.elapsed(), !failed);
            if !failed {
                return Some(state);
            }
            CONNECTED[slot].store(false, Ordering::Relaxed);
            packets.gone(slot);
        }
        None
    }

    #[derive(Default)]
    pub(super) struct Host {
        xinput: [Option<XINPUT_STATE>; PADS],
        packets: Packets,
        ps_cache: Vec<(u64, PadState)>,
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            // The slots are asked about once here, so that the first poll
            // sees the pads there are, then by a thread of their own.
            static EMPTY: std::sync::Once = std::sync::Once::new();
            EMPTY.call_once(|| {
                empty_slots();
                std::thread::spawn(|| {
                    cmac_tracy::thread_name("gameinput: empty slots");
                    loop {
                        std::thread::sleep(EMPTY_SLOT_RECHECK);
                        empty_slots();
                    }
                });
            });
            if slot == 0 {
                if super::playstation::mode() == super::playstation::Mode::Off {
                    self.ps_cache.clear();
                } else {
                    super::playstation::pads_into(&mut self.ps_cache);
                }
                self.xinput = super::playstation::read_xinput_slots(
                    |i| xinput_state(i, &mut self.packets),
                    |i| ps_slot(i, u64::MAX),
                );
            }
            // Publish readings in slot order so automatic button prompts follow
            // the same input when both kinds of pad are active in one poll.
            if let Some(state) = &self.xinput[slot] {
                let down = u32::from(state.Gamepad.wButtons)
                    | (u32::from(state.Gamepad.bLeftTrigger >= TRIGGER_DOWN) << 16)
                    | (u32::from(state.Gamepad.bRightTrigger >= TRIGGER_DOWN) << 17);
                let pad = convert(&state.Gamepad);
                self.packets.read(slot, state.dwPacketNumber, down, &pad);
                return Some(pad);
            }
            if let Some((ps_id, ps_pad)) = super::playstation::hid_for_slot(slot, &self.ps_cache, |i| {
                PS_SLOT_IDS[i].load(Ordering::Relaxed)
            }) {
                ps_slot(slot, ps_id);
                observe_host_pad(slot, &ps_pad);
                if ps_pad.pressed() {
                    note_input(LastInput::PlayStationPad);
                    mouse::note_pad_activity();
                }
                return Some(ps_pad);
            }
            ps_slot(slot, u64::MAX);
            None
        }

        fn keys(&mut self) -> Vec<KeyState> {
            keys()
        }

        // (XInput has no trigger motors: their levels are dropped here.)
        fn rumbler(&self) -> Rumbler {
            Box::new(|slot, low, high, _left_trigger, _right_trigger| {
                let ps_id = PS_SLOT_IDS[slot].load(Ordering::Relaxed);
                if ps_id != u64::MAX {
                    super::playstation::rumble(ps_id, low, high);
                    return;
                }
                let speeds = XINPUT_VIBRATION {
                    wLeftMotorSpeed: low,
                    wRightMotorSpeed: high,
                };
                let asked = Instant::now();
                // SAFETY: a valid vibration; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &speeds) };
                stats::set_state(asked.elapsed());
            })
        }
    }

    /// Stops motors on any connected XInput pad on exit (idempotent; no-op when
    /// no XInput slot was marked connected).
    pub(super) fn stop_xinput_rumble() {
        let zero = XINPUT_VIBRATION {
            wLeftMotorSpeed: 0,
            wRightMotorSpeed: 0,
        };
        for (slot, connected) in CONNECTED.iter().enumerate() {
            if connected.swap(false, Ordering::AcqRel) {
                // SAFETY: plain struct; an empty slot just fails.
                unsafe { XInputSetState(slot as u32, &zero) };
            }
        }
    }

    /// Keys held down while our process has focus, none without it.
    pub(super) fn keys() -> Vec<KeyState> {
        if !focused() {
            return Vec::new();
        }
        // Left/right modifier keys only, as devices report them; no mouse buttons (below 0x08).
        let held = (0x08..=0xFE_u8)
            .filter(|vk| !(0x10..=0x12).contains(vk))
            // SAFETY: plain queries.
            .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0);
        key_states(held)
    }

    fn key_states(held: impl Iterator<Item = u8>) -> Vec<KeyState> {
        held.map(|vk| KeyState {
            // SAFETY: plain query.
            scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
            virtual_key: vk,
            // shortcut: no characters (code point 0);
            // the title reads scan codes and virtual keys only.
            ..Default::default()
        })
        .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    // 2026-12-15: also guard physical pad feedback while the title loses focus.
    pub(super) fn focused() -> bool {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            process == GetCurrentProcessId()
        }
    }

    // (Moved below the functions, as clippy's items_after_test_module asks;
    // the bytes from a byte string; the same test, 2026-12-08.)
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn key_states_preserve_order_and_virtual_keys() {
            let keys = key_states(b"ABZ".iter().copied());

            assert_eq!(
                keys.iter().map(|key| key.virtual_key).collect::<Vec<_>>(),
                [b'A', b'B', b'Z']
            );
            assert!(keys.iter().all(|key| key.code_point == 0 && !key.dead_key));
        }
    }
}

/// `CMAC_TRAINER=1` (off by default): a page shared with a mod menu running inside the title
/// (the Z-ROX trainer). We publish the host pads' buttons there, and while the menu says it is
/// open, the buttons that drive it (D-pad, A, B, LB, RB) are held back from the title, so they
/// move the menu and not the game. The menu writes a heartbeat; one that stops (the menu gone)
/// ends the hold within a second. Without the switch no page is mapped and nothing changes.
///
/// Ported from Darner / Zettrox's `cgbj-controller-hold.patch` (Z-ROX), GPL-3.0.
mod menu_share {
    use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, RIGHT, RIGHT_SHOULDER, UP};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{LazyLock, Mutex};
    use std::time::{Duration, Instant};

    /// "ZROX" in the address, 64 KiB aligned; the menu looks for the page here.
    pub const ADDRESS: usize = 0x5A52_4F58_0000;
    const MAGIC: u32 = 0x5A52_4F58;
    const MENU_BUTTONS: u32 = UP | DOWN | LEFT | RIGHT | A | B | LEFT_SHOULDER | RIGHT_SHOULDER;

    #[repr(C)]
    struct Page {
        magic: AtomicU32,
        version: AtomicU32,
        buttons: AtomicU32,
        menu_open: AtomicU32,
        heartbeat: AtomicU32,
    }

    static PAGE: LazyLock<Option<&'static Page>> =
        LazyLock::new(|| if super::super::trainer() { map() } else { None });
    static BEAT: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

    #[cfg(windows)]
    fn map() -> Option<&'static Page> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: a fresh committed page at a fixed address, or null if it is taken.
        let at = unsafe { VirtualAlloc(ADDRESS as *const _, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if at as usize != ADDRESS {
            tracing::info!("trainer menu page not mapped (address taken)");
            return None;
        }
        // SAFETY: committed, zeroed, ours for the process' life; only atomics live there.
        let page = unsafe { &*(at as *const Page) };
        page.version.store(1, Ordering::Relaxed);
        page.magic.store(MAGIC, Ordering::Release);
        tracing::info!("trainer menu page mapped (CMAC_TRAINER=1)");
        Some(page)
    }

    #[cfg(not(windows))]
    fn map() -> Option<&'static Page> {
        None
    }

    /// Publishes the host pads' `buttons`; returns the buttons to hold back from the title.
    pub fn exchange(buttons: u32) -> u32 {
        let Some(page) = *PAGE else { return 0 };
        page.buttons.store(buttons, Ordering::Release);
        if page.menu_open.load(Ordering::Acquire) != 1 {
            return 0;
        }
        let beat = page.heartbeat.load(Ordering::Acquire);
        let mut last = BEAT.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.0 != beat || last.1.is_none() {
            *last = (beat, Some(now));
        }
        if last.1.is_some_and(|t| now.duration_since(t) > Duration::from_secs(1)) {
            return 0;
        }
        MENU_BUTTONS
    }
}
