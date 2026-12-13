//! `gameinput.dll`: input devices from the host. Gamepads come from XInput
//! (host slots 0-3); while none is connected, the keyboard drives one
//! stand-in gamepad (`FALLBACK_BUTTONS`). The keyboard is a device of its own
//! too. A poll thread turns host state into readings (a new one per change)
//! and runs device callbacks on connect and disconnect. With
//! `MUD_KBM_PC=1` the keys and the mouse follow the player
//! ([`StandIn`]): one table on foot, another in a vehicle.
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

/// On foot or in a vehicle, from the game's own globals.
#[cfg(all(windows, target_arch = "x86_64"))]
mod player_state;

/// The PC-style keys as a file the player can change (`controls.ini`).
mod controls;
/// Short presses kept until the title reads them (`MUD_KBM_TAPS`).
mod taps;

/// PlayStation pads read from HID (DualSense, DualSense Edge, DualShock 4),
/// their rumble and adaptive triggers; ported from larp
/// (`playstation.rs` names its source). They take the slots XInput leaves
/// empty, and only while XInput lists no pad (`MUD_DUALSENSE`).
mod playstation;

/// Whether a PlayStation pad is connected.
#[cfg(windows)]
pub fn playstation_pad_present() -> bool {
    playstation::present()
}

/// Whether a PlayStation pad is connected and is read now: while no Xbox
/// pad (XInput) is connected, or beside one with `MUD_DUALSENSE=1` (see
/// `host::Host::playstation`). The button pictures follow it, so an Xbox
/// pad keeps the Xbox pictures even with a PlayStation pad connected too.
/// Asked once at the start: an empty XInput slot can take up to ~67 ms to
/// answer (larp's `xinput_pad_present`).
#[cfg(windows)]
pub fn playstation_pad_plays() -> bool {
    use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XInputGetState};
    let xinput_pad = || {
        (0..PADS as u32).any(|slot| {
            let mut state = XINPUT_STATE::default();
            // SAFETY: room for the state.
            unsafe { XInputGetState(slot, &mut state) == 0 }
        })
    };
    playstation::present() && (playstation::mode() == playstation::Mode::Both || !xinput_pad())
}

/// Forwards the title's adaptive-trigger effects to a DualSense, where
/// they are on ([`playstation::enabled`]). Before the title runs.
#[cfg(windows)]
pub fn install_dualsense_triggers() {
    playstation::install_hook();
}

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
/// The mouse ([`MOUSE`], with `MUD_MOUSE_DEVICE=1`; asked for, it is
/// said in the menu either way).
const MOUSE_KIND: u32 = 0x20;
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
/// The mouse, a device of its own with `MUD_MOUSE_DEVICE=1` ([`mouse_device`]).
const MOUSE: usize = PADS + 2;
const DEVICES: usize = PADS + 3;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 256;
const POLL: Duration = Duration::from_millis(8);

/// `MUD_INPUT_FRESH=1` (off by default; `MUD_AB` can pick it; the latency
/// review, 2026-12-12): the title's first input read of a frame waits, at
/// most [`fresh::MOST`], for a poll of the host made then on the poll
/// thread (device callbacks stay on that thread), of the pads already
/// connected, the keys and the mouse. Without it the read takes what the
/// poll thread found up to [`POLL`] before: 0 to 8 ms old, which
/// `MUD_LATENCY` does not see (it times from the read). With the switch, or
/// with `MUD_LATENCY`, a line every 5 s: how old the last poll was at those
/// reads, and the waits for one.
#[cfg(windows)]
mod fresh {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
    use std::time::{Duration, Instant};

    /// The longest the title's read waits for its poll.
    pub(super) const MOST: Duration = Duration::from_millis(2);

    /// On or off for the run, or `MUD_AB`'s word and the switch's bit.
    fn bit() -> &'static Result<bool, (usize, u32)> {
        static BIT: OnceLock<Result<bool, (usize, u32)>> = OnceLock::new();
        BIT.get_or_init(|| {
            let bit = match crate::ab_bit_word("MUD_INPUT_FRESH") {
                Some(word) => Err(word),
                None => Ok(std::env::var_os("MUD_INPUT_FRESH").is_some_and(|v| v != "0")),
            };
            if bit != Ok(false) {
                tracing::info!(
                    ab = bit.is_err(),
                    "input: the title's first read of a frame waits for a poll of the host made then (MUD_INPUT_FRESH)"
                );
            }
            bit
        })
    }

    /// Whether the title's reads may ask for polls: the switch is on, or
    /// `MUD_AB` may turn it on.
    fn armed() -> bool {
        !matches!(bit(), Ok(false))
    }

    /// Whether the title's reads ask for polls now.
    fn on() -> bool {
        match bit() {
            Ok(on) => *on,
            Err((word, bit)) => {
                // SAFETY: `MUD_AB`'s word of the switches on now
                // (`mudskipper_gpu::ab_bit_word`), a static of the process.
                let word = unsafe { &*(*word as *const AtomicU32) };
                word.load(Relaxed) >> bit & 1 != 0
            }
        }
    }

    /// Polls asked for by the title's reads and polls made for them.
    static ASKED: Mutex<(u64, u64)> = Mutex::new((0, 0));
    static ASK: Condvar = Condvar::new();
    static DONE: Condvar = Condvar::new();

    fn asked() -> MutexGuard<'static, (u64, u64)> {
        ASKED.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The poll thread between polls: `Some(asked)` as soon as a read asks
    /// for one, `None` after `every` (without the switch, a plain sleep as
    /// before).
    pub(super) fn wait(every: Duration) -> Option<u64> {
        if !armed() {
            std::thread::sleep(every);
            return None;
        }
        let until = Instant::now() + every;
        let mut a = asked();
        loop {
            if a.0 > a.1 {
                return Some(a.0);
            }
            let now = Instant::now();
            if now >= until {
                return None;
            }
            a = ASK.wait_timeout(a, until - now).unwrap_or_else(std::sync::PoisonError::into_inner).0;
        }
    }

    /// The polls asked for up to `asked` are made.
    pub(super) fn done(asked_up_to: u64) {
        let mut a = asked();
        a.1 = a.1.max(asked_up_to);
        drop(a);
        DONE.notify_all();
    }

    /// When the host was last read (`super::now`, microseconds).
    static POLLED_US: AtomicU64 = AtomicU64::new(0);

    /// The host was read just now.
    pub(super) fn polled() {
        POLLED_US.store(super::now(), Relaxed);
    }

    /// Since the last line: first reads of a frame, the last poll's age at
    /// them (sum, most; microseconds), polls waited for, their time (sum,
    /// most) and time-outs.
    static READS: AtomicU64 = AtomicU64::new(0);
    static AGE_US: AtomicU64 = AtomicU64::new(0);
    static AGE_MOST_US: AtomicU64 = AtomicU64::new(0);
    static WAITS: AtomicU64 = AtomicU64::new(0);
    static WAITED_US: AtomicU64 = AtomicU64::new(0);
    static WAITED_MOST_US: AtomicU64 = AtomicU64::new(0);
    static TIMED_OUT: AtomicU64 = AtomicU64::new(0);
    static SAID_US: AtomicU64 = AtomicU64::new(0);

    /// The title takes its input in frame `frame` (`crate::frames_begun`):
    /// at the frame's first read, the last poll's age is noted and, with the
    /// switch, a poll is asked for and waited for.
    pub(super) fn read(frame: u64) {
        if !armed() && !mudskipper_gpu::latency::wanted() {
            return;
        }
        static LAST_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
        if LAST_FRAME.swap(frame, Relaxed) == frame {
            return;
        }
        let now = super::now();
        let age = now.saturating_sub(POLLED_US.load(Relaxed));
        READS.fetch_add(1, Relaxed);
        AGE_US.fetch_add(age, Relaxed);
        AGE_MOST_US.fetch_max(age, Relaxed);
        if on() {
            let began = Instant::now();
            let mut a = asked();
            a.0 += 1;
            let mine = a.0;
            ASK.notify_one();
            let until = began + MOST;
            while a.1 < mine {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    TIMED_OUT.fetch_add(1, Relaxed);
                    break;
                }
                a = DONE.wait_timeout(a, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
            drop(a);
            let waited = began.elapsed().as_micros() as u64;
            WAITS.fetch_add(1, Relaxed);
            WAITED_US.fetch_add(waited, Relaxed);
            WAITED_MOST_US.fetch_max(waited, Relaxed);
        }
        let said = SAID_US.load(Relaxed);
        if now.saturating_sub(said) >= 5_000_000 && SAID_US.compare_exchange(said, now, Relaxed, Relaxed).is_ok() && said != 0 {
            say();
        }
    }

    /// The line every 5 s.
    fn say() {
        let reads = READS.swap(0, Relaxed).max(1);
        let waits = WAITS.swap(0, Relaxed);
        let ms = |us: u64| us as f64 / 1000.0;
        tracing::info!(
            "input (MUD_INPUT_FRESH {}): the title's first reads of a frame in the last 5 s: {reads}; the host last read by the poll thread {:.2} ms before on average, {:.2} at most; polls made for them {waits}, waited {:.2} ms on average, {:.2} at most, {} not made within {} ms",
            if on() { "on" } else { "off" },
            ms(AGE_US.swap(0, Relaxed)) / reads as f64,
            ms(AGE_MOST_US.swap(0, Relaxed)),
            ms(WAITED_US.swap(0, Relaxed)) / waits.max(1) as f64,
            ms(WAITED_MOST_US.swap(0, Relaxed)),
            TIMED_OUT.swap(0, Relaxed),
            MOST.as_millis(),
        );
    }
}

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

/// Opt-in PC-style keyboard bindings for the stand-in gamepad
/// (`MUD_KBM_PC=1`), as they were before the keys followed the player:
/// now only with `MUD_KBM_CONTEXT=0` (else [`FOOT`] and the vehicle
/// tables, after the game's own controls screen). Left stick stays W/A/S/D; right stick is driven by
/// mouse look (toggled with `` ` `` / `~`) plus I/J/K/L fallback;
/// triggers come from LMB (RT) and RMB (LT). `Host::keys()` reports specific
/// left/right modifiers (`0xA0..=0xA5`) rather than generic `0x10..=0x12`.
const PC_BUTTONS: [(u8, u32); 26] = [
    (0x1B, MENU),           // Esc (also unlocks mouse look)
    (b'P', MENU),           // Pause / Map
    (b'V', VIEW),           // Change camera perspective
    (0xA0, A),              // Left Shift: Sprint
    (0xA1, A),              // Right Shift: Sprint
    (0x0D, A),              // Enter: Confirm (menus)
    (0x20, X),              // Space: Jump / Climb / Vault
    (b'X', X),              // X fallback
    (b'R', B),              // Reload / Melee
    (0x08, B),              // Backspace: Back / Cancel (menus)
    (b'F', Y),              // Enter / Exit vehicle
    (0x09, LEFT_SHOULDER),  // Tab: Weapon wheel (LB)
    (b'Q', RIGHT_SHOULDER), // Q: Take cover / Handbrake (RB)
    (0xA2, LEFT_STICK),     // Left Ctrl: Crouch / Stealth / Horn (L3)
    (0xA3, LEFT_STICK),     // Right Ctrl: Crouch / Stealth / Horn (L3)
    (b'C', RIGHT_STICK),    // C: Look behind / Special (R3)
    (0x14, RIGHT_STICK),    // Caps Lock: Special (R3)
    (b'H', RIGHT_STICK),    // H fallback (R3)
    (b'E', RIGHT),          // E: Interact / Talk (D-pad Right)
    (0x27, RIGHT),          // Right arrow (D-pad Right)
    (0x26, UP),             // Up arrow: Phone (D-pad Up)
    (b'M', UP),             // M: Phone / Menu (D-pad Up)
    (0x28, DOWN),           // Down arrow: Character wheel / Minimap (D-pad Down)
    (b'Z', DOWN),           // Z: Expand minimap / Character wheel (D-pad Down)
    (0x25, LEFT),           // Left arrow (D-pad Left)
    (b'G', LEFT),           // G: Throw / Context left (D-pad Left)
];

/// What a key or a mouse button does on the stand-in pad ([`KeyTable`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Bind {
    Button(u32),
    /// A trigger pressed (from keys in a vehicle: ramped, [`Ramp`]).
    LeftTrigger,
    RightTrigger,
    /// The left stick pushed this way (from keys in a vehicle: ramped).
    Left(f32, f32),
    /// The right stick pushed this way.
    Right(f32, f32),
}

/// The PC-style keys and mouse buttons of one of the game's control
/// contexts ([`Context`]), after its own controls screen (control scheme
/// "Default"), with PC keys (`MUD_KBM_PC=1`, [`StandIn`]).
struct KeyTable {
    /// Lists of (virtual key, what it does); every list counts.
    keys: &'static [&'static [(u8, Bind)]],
    /// Left, right and middle mouse button.
    mouse: [Option<Bind>; 3],
    /// Keys move the triggers and the left stick gradually (vehicles).
    ramped: bool,
}

/// Keys every context shares: the menus, the D-pad (Up the phone, Down the
/// objective and minimap, Left and Right what the context has there), the
/// right stick's fallback, and LB, Y and R3, which mean the same
/// everywhere (holster or loadout, interact or exit, look behind).
const COMMON_KEYS: [(u8, Bind); 20] = [
    (0x1B, Bind::Button(MENU)),          // Esc: Pause (Menu; also frees the mouse)
    (b'P', Bind::Button(MENU)),          // P: Pause (Menu)
    (b'M', Bind::Button(VIEW)),          // M: Map (View)
    (0x0D, Bind::Button(A)),             // Enter: Confirm (menus)
    (0x08, Bind::Button(B)),             // Backspace: Back (menus)
    (0x09, Bind::Button(LEFT_SHOULDER)), // Tab: Holster / Loadout (LB)
    (b'F', Bind::Button(Y)),             // F: Interact / Enter, Exit vehicle / Dismount (Y)
    (b'C', Bind::Button(RIGHT_STICK)),   // C: Look behind (R3)
    (0x26, Bind::Button(UP)),            // Up arrow: Cellphone (D-pad Up)
    (0x28, Bind::Button(DOWN)),          // Down arrow: Objective / Minimap (D-pad Down)
    (b'Z', Bind::Button(DOWN)),          // Z: Objective / Minimap (D-pad Down)
    (0x25, Bind::Button(LEFT)),          // Left arrow: Radio / Indicate left (D-pad Left)
    (0xBC, Bind::Button(LEFT)),          // , : as the Left arrow
    (0x27, Bind::Button(RIGHT)),         // Right arrow: Detonate / Indicate right / Partner menu (D-pad Right)
    (0xBE, Bind::Button(RIGHT)),         // . : as the Right arrow
    (b'X', Bind::Button(X)),             // X: the X button (Melee; Yaw left in aircraft)
    (b'I', Bind::Right(0.0, 1.0)),       // I/J/K/L: right stick fallback
    (b'K', Bind::Right(0.0, -1.0)),
    (b'J', Bind::Right(-1.0, 0.0)),
    (b'L', Bind::Right(1.0, 0.0)),
];

/// On foot (also aiming, melee, swimming and parachute: the same buttons).
const FOOT_KEYS: [(u8, Bind); 14] = [
    (b'W', Bind::Left(0.0, 1.0)),           // Move
    (b'S', Bind::Left(0.0, -1.0)),
    (b'A', Bind::Left(-1.0, 0.0)),
    (b'D', Bind::Left(1.0, 0.0)),
    (0x20, Bind::Button(A)),                // Space: Jump / Climb (A); Surface, Open parachute
    (0xA0, Bind::Button(LEFT_STICK)),       // Left Shift: Run (L3); Swim faster
    (0xA1, Bind::Button(LEFT_STICK)),       // Right Shift: Run (L3)
    (0xA2, Bind::Button(B)),                // Left Ctrl: Crouch (B)
    (0xA3, Bind::Button(B)),                // Right Ctrl: Crouch (B)
    (b'R', Bind::Button(X)),                // R: Melee (X)
    (b'Q', Bind::Button(RIGHT_SHOULDER)),   // Q: Cover (RB); Dive
    (b'G', Bind::Button(RIGHT_SHOULDER)),   // G: Quick throw while aiming (RB)
    (b'E', Bind::Button(Y)),                // E: Interact (Y)
    (0x14, Bind::Button(RIGHT_STICK)),      // Caps Lock: Look behind (R3)
];

/// Land and water vehicles.
const LAND_KEYS: [(u8, Bind); 9] = [
    (b'W', Bind::RightTrigger),       // Accelerate (RT)
    (b'S', Bind::LeftTrigger),        // Brake / Reverse (LT)
    (b'A', Bind::Left(-1.0, 0.0)),    // Turn left
    (b'D', Bind::Left(1.0, 0.0)),     // Turn right
    (0xA0, Bind::Left(0.0, 1.0)),     // Left Shift: Lean forward (left stick up)
    (0xA2, Bind::Left(0.0, -1.0)),    // Left Ctrl: Lean back (left stick down)
    (0x20, Bind::Button(A)),          // Space: Handbrake (A)
    (b'E', Bind::Button(LEFT_STICK)), // E: Horn / Nitrous (L3)
    (b'H', Bind::Button(B)),          // H: Headlights (B)
];

/// Aircraft: the stick's pitch and roll on the number pad (or Shift/Ctrl).
const AIRCRAFT_KEYS: [(u8, Bind); 11] = [
    (b'W', Bind::RightTrigger),       // Throttle up (RT)
    (b'S', Bind::LeftTrigger),        // Throttle down (LT)
    (b'A', Bind::Button(X)),          // Yaw left (X)
    (b'D', Bind::Button(B)),          // Yaw right (B)
    (0x64, Bind::Left(-1.0, 0.0)),    // Numpad 4: Roll left
    (0x66, Bind::Left(1.0, 0.0)),     // Numpad 6: Roll right
    (0x68, Bind::Left(0.0, 1.0)),     // Numpad 8: Pitch down (left stick up)
    (0x65, Bind::Left(0.0, -1.0)),    // Numpad 5: Pitch up (left stick down)
    (0xA0, Bind::Left(0.0, 1.0)),     // Left Shift: Pitch down
    (0xA2, Bind::Left(0.0, -1.0)),    // Left Ctrl: Pitch up
    (b'G', Bind::Button(LEFT_STICK)), // G: Undercarriage (L3)
];

/// Bicycles.
const BICYCLE_KEYS: [(u8, Bind); 9] = [
    (b'W', Bind::RightTrigger),       // Pedal / Move forward (RT)
    (b'S', Bind::LeftTrigger),        // Brake / Reverse (LT)
    (b'A', Bind::Left(-1.0, 0.0)),    // Turn / Lean left
    (b'D', Bind::Left(1.0, 0.0)),     // Turn / Lean right
    (0xA0, Bind::Button(A)),          // Left Shift: Sprint (A)
    (0xA2, Bind::Left(0.0, -1.0)),    // Left Ctrl: Lean back (left stick down)
    (0x20, Bind::Button(B)),          // Space: Bunnyhop (B)
    (b'E', Bind::Button(LEFT_STICK)), // E: Bell (L3)
    (b'R', Bind::Button(X)),          // R: Melee (X)
];

/// In every vehicle the left button shoots (RB); the right one has nothing
/// to do (the game has no drive-by aim of its own); the middle looks behind.
const VEHICLE_MOUSE: [Option<Bind>; 3] = [Some(Bind::Button(RIGHT_SHOULDER)), None, Some(Bind::Button(RIGHT_STICK))];

const FOOT: KeyTable = KeyTable {
    keys: &[&FOOT_KEYS, &COMMON_KEYS],
    // Shoot (RT), Aim / Interact (LT), Look behind (R3).
    mouse: [Some(Bind::RightTrigger), Some(Bind::LeftTrigger), Some(Bind::Button(RIGHT_STICK))],
    ramped: false,
};
const LAND: KeyTable = KeyTable {
    keys: &[&LAND_KEYS, &COMMON_KEYS],
    mouse: VEHICLE_MOUSE,
    ramped: true,
};
const AIRCRAFT: KeyTable = KeyTable {
    keys: &[&AIRCRAFT_KEYS, &COMMON_KEYS],
    mouse: VEHICLE_MOUSE,
    ramped: true,
};
const BICYCLE: KeyTable = KeyTable {
    keys: &[&BICYCLE_KEYS, &COMMON_KEYS],
    mouse: VEHICLE_MOUSE,
    ramped: true,
};

/// Whether PC-style mouse-look lock (`~`) is currently active; read by
/// `lifecycle` on `WM_SETCURSOR` to auto-hide the Windows cursor inside the
/// game window's client area while locked.
#[cfg(windows)]
static CURSOR_LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Returns true while PC-style mouse-look lock (`~`) is active and the
/// cursor should be hidden inside the client area.
#[cfg(windows)]
pub(crate) fn cursor_locked() -> bool {
    CURSOR_LOCKED.load(Ordering::Relaxed)
}

/// Whether the overlay's menu has the keyboard and the mouse
/// (`mudskipper_gpu::overlay`): the title then reads nothing held.
fn overlay_captured() -> bool {
    #[cfg(windows)]
    {
        mudskipper_gpu::overlay::captured()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether the title's input waits for the pipelines of earlier runs
/// (`mudskipper_gpu::pipeline::holding_input`, `MUD_PRELOAD_ALL`).
fn pipelines_held() -> bool {
    #[cfg(windows)]
    {
        mudskipper_gpu::pipeline::holding_input()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Whether the overlay's menu is open (`crate::mapmouse`).
pub(crate) fn overlay_open() -> bool {
    overlay_captured()
}

/// The pads' A and X held at the last poll, for [`map_marks`].
#[cfg(all(windows, target_arch = "x86_64"))]
static MAP_MARK_HELD: AtomicU32 = AtomicU32::new(0);

/// A or X newly pressed while the map is open: the waypoint is marked under
/// the map's cursor (`crate::mapmouse::mark_waypoint`), for the F11 mod
/// menu's Teleport to waypoint. From larp's tree (`amd/larp` and
/// `nvidia/larp`, `crates/larp-hle/src/modules/gameinput.rs`), ported
/// 2026-12-11 with the mod menu at the user's request; `buttons` are every
/// pad's and the keys' stand-in's together.
#[cfg(all(windows, target_arch = "x86_64"))]
fn map_marks(buttons: u32) {
    let held = buttons & (A | X);
    let was = MAP_MARK_HELD.swap(held, Ordering::Relaxed);
    if held & !was != 0 && crate::mapmouse::map_open() {
        crate::mapmouse::mark_waypoint();
    }
}

/// Noclip's controls held in one poll (`crate::mod_cheats`, the F11 mod
/// menu): W A S D or the left stick move along the camera, Space or RB up,
/// Ctrl or LB down, Shift or the left stick's click faster. The title gets
/// them too (the player only walks in the air). From larp's tree
/// (`crates/larp-hle/src/modules/gameinput.rs`), ported 2026-12-11 with the
/// mod menu at the user's request.
#[cfg(all(windows, target_arch = "x86_64"))]
fn fly_controls(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> u32 {
    use crate::mod_cheats as fly;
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

/// Start held at the last poll ([`start_presses`], 2026-12-13).
#[cfg(windows)]
static START_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Start newly pressed while the pipelines hold the title's input (`held`):
/// the "compile all" notice shows
/// (`mudskipper_gpu::pipeline::start_pressed_while_held`; 2026-12-13, the
/// user: "the complie all should not allow you to click x for player on ps5
/// or a on xbox until they are all complied / if the user does click it it
/// will give a popup mudskipper style"; as the CMAC Engine's). `buttons`:
/// every pad's together. Followed every poll, so a press held from before the
/// hold counts once it is let go and pressed again.
#[cfg(windows)]
fn start_presses(buttons: u32, keys: &[KeyState], held: bool) {
    let down = start_down(buttons, keys);
    let was = START_HELD.swap(down, Ordering::Relaxed);
    if held && down && !was {
        mudskipper_gpu::pipeline::start_pressed_while_held();
    }
}

/// Whether start is held: A or Menu on a pad (Cross or Options on a
/// PlayStation one), Enter or Space on the keyboard (2026-12-13).
fn start_down(buttons: u32, keys: &[KeyState]) -> bool {
    buttons & (A | MENU) != 0 || keys.iter().any(|k| matches!(k.virtual_key, 0x0D | 0x20))
}

#[cfg(test)]
#[test]
fn start_is_a_or_menu_on_a_pad_enter_or_space_on_the_keyboard() {
    // (The "compile all" notice's press, 2026-12-13, as the CMAC Engine's.)
    let key = |vk| KeyState { virtual_key: vk, ..Default::default() };
    assert!(start_down(A, &[]));
    assert!(start_down(MENU, &[]));
    assert!(!start_down(X | 0x8 | 0x20 | 0x2, &[]), "B, X, Y and View are not start");
    assert!(start_down(0, &[key(0x0D)]));
    assert!(start_down(0, &[key(0x20)]));
    assert!(!start_down(0, &[key(0x1B), key(0x46)]));
}

/// Whether the button that gets the player out of a vehicle is held: Y on a
/// pad (Triangle on a PlayStation one), F or Enter on the keyboard (the seat
/// belt's, 2026-12-12 evening, as the CMAC Engine's).
#[cfg(all(windows, target_arch = "x86_64"))]
fn exit_held(pads: &[Option<PadState>; PADS], keys: &[KeyState]) -> bool {
    keys.iter().any(|k| matches!(k.virtual_key, 0x46 | 0x0D)) || pads.iter().flatten().any(|p| p.buttons & Y != 0)
}

/// Whether the PC-style keys and the mouse are on (`MUD_KBM_PC`), for
/// the map's mouse and the 1:1 camera (`crate::mapmouse`, `crate::mousehook`).
pub(crate) fn kbm_on() -> bool {
    pc_kbm()
}

/// The mouse-look sensitivity (`MUD_MOUSE_SENS`, 1 when unset), for the
/// 1:1 camera.
pub(crate) fn look_sensitivity() -> f32 {
    mouse_sens_set().unwrap_or(1.0)
}

/// Whether mouse look is turned upside down (`MUD_MOUSE_INVERT_Y`).
pub(crate) fn look_invert_y() -> bool {
    mouse_invert_y()
}

/// Whether the game says its player is in a vehicle (`player_state`), for
/// the vehicle camera (`crate::vehicle`).
pub(crate) fn player_in_vehicle() -> bool {
    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        matches!(player_state::read(), PlayerState::InVehicle { .. })
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        false
    }
}

/// The wheel's notches since the last poll (120 a notch), with the
/// PC-style keys while mouse look is locked, turned as `controls.ini` says.
static WHEEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The title's window messages, before the title's procedure (which still
/// gets each of them), on the window's thread: the map's mouse, the 1:1
/// camera's raw counts and the wheel.
#[cfg(windows)]
pub(crate) fn window_message(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, lparam: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;
    if !pc_kbm() {
        return;
    }
    crate::mousehook::on_message(hwnd, message, lparam);
    let lost = message == wm::WM_KILLFOCUS || (message == wm::WM_ACTIVATE && wparam & 0xFFFF == 0);
    if lost {
        crate::mapmouse::on_focus_lost();
        WHEEL.store(0, Ordering::Relaxed);
        return;
    }
    if crate::mapmouse::is_map_active() {
        if matches!(
            message,
            wm::WM_MOUSEMOVE
                | wm::WM_LBUTTONDOWN
                | wm::WM_LBUTTONUP
                | wm::WM_RBUTTONDOWN
                | wm::WM_RBUTTONUP
                | wm::WM_MBUTTONDOWN
                | wm::WM_MBUTTONUP
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        ) {
            crate::mapmouse::on_message(hwnd, message, wparam, lparam);
        }
        return;
    }
    if message == wm::WM_MOUSEWHEEL && cursor_locked() {
        let c = controls::controls();
        if c.wheel != [None, None] {
            let delta = i32::from((wparam >> 16) as u16 as i16);
            WHEEL.fetch_add(if c.wheel_invert { -delta } else { delta }, Ordering::Relaxed);
        }
    }
}

/// The keys' pad's extras for one poll: the map's clicks
/// (`crate::mapmouse`) and the wheel's turn (`controls.ini`).
fn pad_extras() -> PadState {
    let mut pad = PadState::default();
    #[cfg(windows)]
    {
        let map = crate::mapmouse::pad();
        for (pressed, bit) in [(map.a, A), (map.b, B), (map.x, X), (map.left_shoulder, LEFT_SHOULDER), (map.right_shoulder, RIGHT_SHOULDER)] {
            if pressed {
                pad.buttons |= bit;
            }
        }
        if map.left_trigger {
            pad.left_trigger = 1.0;
        }
        if map.right_trigger {
            pad.right_trigger = 1.0;
        }
    }
    let wheel = WHEEL.swap(0, Ordering::Relaxed);
    let turned = match wheel {
        0 => None,
        w if w > 0 => controls::controls().wheel[0],
        _ => controls::controls().wheel[1],
    };
    if let Some(b) = turned {
        bind(&mut pad, b);
    }
    pad
}

/// Parses an opt-in boolean environment variable (`1`, `true`, `yes`, `on`,
/// ignoring surrounding whitespace and ASCII case).
fn parse_env_flag(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// PC-style keyboard + mouse stand-in pad: on by default since
/// 2026-12-01 (`MUD_KBM_PC=0`: the plain `FALLBACK_BUTTONS` table and
/// no mouse, as before). A controller works alongside: with one pad
/// ([`one_pad`], the default) both feed the pad the title sees. A
/// diagnostics run with scripted keys (`MUD_KEYS`) keeps the plain
/// table unless `MUD_KBM_PC` is set, so its key names press what they
/// did. The tests build their tables themselves.
///
/// (2026-12-06: the switch, this function, its table and the mapping were
/// renamed to `PC` names, their old names having named the title; the
/// user's rule is that the repo names no game. Only the names changed: the
/// keys, the mouse and the default are as they were.)
fn pc_kbm() -> bool {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| {
        let scripted = cfg!(feature = "diagnostics") && std::env::var_os("MUD_KEYS").is_some();
        pc_kbm_from(std::env::var("MUD_KBM_PC").ok().as_deref(), scripted)
    });
    *ENABLED
}

/// [`pc_kbm`] for the switch's value and whether keys are scripted: on
/// unless `0`, `false`, `no` or `off` (unset or empty: on, unless scripted).
fn pc_kbm_from(value: Option<&str>, scripted: bool) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        Some(v) if !v.is_empty() => !matches!(v.as_str(), "0" | "false" | "no" | "off"),
        _ => !scripted,
    }
}

/// Which keys the stand-in pad takes ([`StandIn`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mapping {
    /// `FALLBACK_BUTTONS` (`MUD_KBM_PC` unset).
    Plain,
    /// `MUD_KBM_PC=1`: PC-style keys and the mouse, on foot or in a
    /// vehicle as the mode says.
    Pc(ContextMode),
}

impl Mapping {
    fn from_env() -> Mapping {
        if !pc_kbm() {
            return Mapping::Plain;
        }
        Mapping::Pc(parse_context_mode(std::env::var("MUD_KBM_CONTEXT").ok().as_deref()))
    }
}

/// `MUD_KBM_CONTEXT` (with `MUD_KBM_PC=1`): whether the keys follow
/// the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextMode {
    /// `0`: `PC_BUTTONS` and [`mouse_on_foot`] everywhere, the mapping as
    /// it was before 2026-11-30.
    Off,
    /// Unset or `1`: the table of where the game says the player is
    /// (`player_state`; a vehicle's table by its kind, [`VehicleKinds`]).
    Auto,
    /// `foot`, `vehicle`, `aircraft`, `bicycle`: that table everywhere (when
    /// the detection is wrong, or to try one).
    Always(Context),
}

fn parse_context_mode(value: Option<&str>) -> ContextMode {
    let Some(value) = value else {
        return ContextMode::Auto;
    };
    match value.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => ContextMode::Off,
        "foot" => ContextMode::Always(Context::OnFoot),
        "vehicle" | "car" | "land" => ContextMode::Always(Context::Land),
        "aircraft" | "plane" | "air" => ContextMode::Always(Context::Aircraft),
        "bicycle" | "bike" => ContextMode::Always(Context::Bicycle),
        _ => ContextMode::Auto,
    }
}

/// Which vehicle kinds (the game's byte, shown in the menu) take the
/// aircraft and the bicycle tables (`MUD_KBM_AIRCRAFT_KINDS`,
/// `MUD_KBM_BICYCLE_KINDS`: numbers, comma separated; none by default
/// until they are read in game). Every other vehicle: land and water.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct VehicleKinds {
    aircraft: Vec<u8>,
    bicycle: Vec<u8>,
}

impl VehicleKinds {
    fn from_env() -> VehicleKinds {
        let list = |name: &str| parse_kinds(std::env::var(name).ok().as_deref());
        VehicleKinds {
            aircraft: list("MUD_KBM_AIRCRAFT_KINDS"),
            bicycle: list("MUD_KBM_BICYCLE_KINDS"),
        }
    }

    /// The table of a vehicle of `kind`.
    fn context(&self, kind: Option<u8>) -> Context {
        match kind {
            Some(k) if self.aircraft.contains(&k) => Context::Aircraft,
            Some(k) if self.bicycle.contains(&k) => Context::Bicycle,
            _ => Context::Land,
        }
    }
}

fn parse_kinds(value: Option<&str>) -> Vec<u8> {
    value
        .unwrap_or_default()
        .split([',', ';', ' '])
        .filter_map(|k| k.trim().parse::<u8>().ok())
        .collect()
}

/// Mouse-look sensitivity multiplier for `MUD_KBM_PC=1`
/// (`MUD_MOUSE_SENS`; default `1.0` for the smoothed look,
/// [`LookTune::DEFAULT`] for the direct one).
#[cfg(windows)]
fn mouse_sens() -> f32 {
    mouse_sens_set().unwrap_or(1.0)
}

/// `MUD_MOUSE_SENS`, if set to a number above 0.
#[cfg(windows)]
fn mouse_sens_set() -> Option<f32> {
    static SENS: LazyLock<Option<f32>> = LazyLock::new(|| {
        std::env::var("MUD_MOUSE_SENS")
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
    });
    *SENS
}

/// Invert mouse Y axis for `MUD_KBM_PC=1` (`MUD_MOUSE_INVERT_Y=1`).
#[cfg(windows)]
fn mouse_invert_y() -> bool {
    static INVERT: LazyLock<bool> =
        LazyLock::new(|| std::env::var("MUD_MOUSE_INVERT_Y").is_ok_and(|v| parse_env_flag(&v)));
    *INVERT
}

/// Mouse look locks itself on a left click inside the game's window, as in
/// PC games (`MUD_MOUSE_CLICK_LOCK`, on by default with
/// `MUD_KBM_PC=1`; `0`: only `` ` `` locks it, as before). Esc, P
/// and `` ` `` free the cursor either way; the next click locks it again.
#[cfg(windows)]
fn mouse_click_lock() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| {
        std::env::var("MUD_MOUSE_CLICK_LOCK")
            .ok()
            .is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
    });
    *ON
}

/// Whether a left click locks mouse look: switched on, not locked yet, the
/// button just pressed, inside the game's window (not its frame).
#[cfg(any(windows, test))]
fn click_locks(enabled: bool, locked: bool, down: bool, was_down: bool, in_client: bool) -> bool {
    enabled && !locked && down && !was_down && in_client
}

/// The cursor's moves `moved` times `scale` (`MUD_DPI_AWARE`: 96 / the
/// window's DPI, so that a process aware of the desktop's scale turns the
/// view as much for a move as one that is not; 1 without the switch, the
/// moves as they are), the fractions carried in `rest` to the next poll.
#[cfg(any(windows, test))]
fn dpi_scaled(rest: &mut (f32, f32), moved: (i32, i32), scale: f32) -> (i32, i32) {
    if scale >= 1.0 {
        return moved;
    }
    let (x, y) = (moved.0 as f32 * scale + rest.0, moved.1 as f32 * scale + rest.1);
    let (whole_x, whole_y) = (x.trunc(), y.trunc());
    *rest = (x - whole_x, y - whole_y);
    (whole_x as i32, whole_y as i32)
}

/// Whether F6 frees or locks the mouse now: just pressed, with no Shift,
/// Ctrl or Alt (`held`: Shift+F6 raises the lighting stand-in), and not
/// while the F1 menu has the keys. 2026-12-11, the user's request to bring
/// larp's keys to the Mudskipper AMD build (larp's F6 frees and locks the
/// mouse).
#[cfg(any(windows, test))]
fn f6_toggles(down: bool, was_down: bool, held: [bool; 3], menu_open: bool) -> bool {
    down && !was_down && !held.iter().any(|&h| h) && !menu_open
}

/// Exponentially smoothed mouse-delta to right-stick velocity converter.
///
/// The poll loop runs at 125 Hz (8 ms) while 3D gameplay may render at low
/// framerates (~5 FPS). A 45 ms half-life keeps flicks alive long enough for
/// the next rendered frame to sample them while settling cleanly to zero.
#[cfg(any(windows, test))]
#[derive(Default)]
struct MouseLook {
    vx: f32,
    vy: f32,
}

#[cfg(any(windows, test))]
impl MouseLook {
    const BASE_SENS: f32 = 0.022;
    const HALF_LIFE_SECS: f32 = 0.045;
    const DEADZONE: f32 = 0.015;

    fn reset(&mut self) {
        self.vx = 0.0;
        self.vy = 0.0;
    }

    fn step(&mut self, dx: i32, dy: i32, dt: Duration, sens: f32, invert_y: bool) -> (f32, f32) {
        let dt_secs = dt.as_secs_f32().clamp(0.001, 0.25);
        let decay = 0.5_f32.powf(dt_secs / Self::HALF_LIFE_SECS);
        let scale = Self::BASE_SENS * sens;
        let y_sign = if invert_y { 1.0 } else { -1.0 };
        self.vx = (self.vx * decay + dx as f32 * scale).clamp(-1.0, 1.0);
        self.vy = (self.vy * decay + dy as f32 * scale * y_sign).clamp(-1.0, 1.0);
        // Only snap tiny residual decay to zero at rest so low-sensitivity
        // 1-pixel movements are never dropped.
        if dx == 0 && self.vx.abs() < Self::DEADZONE {
            self.vx = 0.0;
        }
        if dy == 0 && self.vy.abs() < Self::DEADZONE {
            self.vy = 0.0;
        }
        (self.vx, self.vy)
    }
}

/// Mouse look without smoothing (the default; `MUD_MOUSE_SMOOTH=1`:
/// [`MouseLook`]). The game turns its camera by a stick, once a frame: the
/// stick is the mouse's motion since the game's first pad read of the
/// frame before, as a speed (pixels over the time it took). Each frame gets
/// the motion made in it and nothing carries into the next, so a shake
/// left and right turns left and right; motion after a read is the next
/// frame's, none is dropped. The game still caps how fast the camera turns
/// (a full stick), and may put its own dead zone and curve on the stick
/// ([`shape`]).
#[cfg(any(windows, test))]
#[derive(Default)]
struct DirectLook {
    /// Pixels moved since the window began, and how long it has run.
    acc: (i64, i64),
    window: Duration,
    /// The game's pad reads at the last poll ([`PAD_READS`]), and its frame
    /// ([`crate::frames_begun`]) when the window began.
    reads: Option<u64>,
    frame: Option<u64>,
}

#[cfg(any(windows, test))]
impl DirectLook {
    /// Stick per pixel a second at sensitivity 1 (full at about 670 px/s,
    /// where the smoothed look settles too).
    const SCALE: f32 = 0.0015;
    /// A window this long starts over though the game has not read.
    const LONGEST: Duration = Duration::from_millis(250);

    fn reset(&mut self) {
        *self = DirectLook::default();
    }

    /// One poll: `dx`, `dy` pixels in `dt`; the game's pad reads and frame
    /// so far.
    fn step(&mut self, dx: i32, dy: i32, dt: Duration, reads: u64, frame: u64, tune: LookTune) -> (f32, f32) {
        let read = self.reads.is_none_or(|r| r != reads);
        self.reads = Some(reads);
        // The first read of a new frame took what came before it.
        if self.frame.is_none() || (read && self.frame != Some(frame)) || self.window >= DirectLook::LONGEST {
            self.acc = (0, 0);
            self.window = Duration::ZERO;
            self.frame = Some(frame);
        }
        self.acc.0 += i64::from(dx);
        self.acc.1 += i64::from(dy);
        self.window += dt.clamp(Duration::from_millis(1), DirectLook::LONGEST);
        let per_second = DirectLook::SCALE * tune.sens / self.window.as_secs_f32();
        let y_sign = if tune.invert_y { 1.0 } else { -1.0 };
        shape(
            self.acc.0 as f32 * per_second,
            self.acc.1 as f32 * per_second * y_sign,
            tune.deadzone,
            tune.curve,
        )
    }
}

/// How mouse look is tuned (`MUD_MOUSE_SENS`, `MUD_MOUSE_INVERT_Y`,
/// `MUD_MOUSE_DEADZONE`, `MUD_MOUSE_CURVE`).
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
struct LookTune {
    sens: f32,
    invert_y: bool,
    /// The game's stick dead zone to step over (0 to 0.9; `0`: none).
    deadzone: f32,
    /// The game's stick curve to undo: it is taken as `out = in^curve`
    /// (0.2 to 5; `1`: straight).
    curve: f32,
}

#[cfg(any(windows, test))]
impl LookTune {
    /// What the user settled on in game (2026-12-01): half the
    /// sensitivity, a 0.15 dead zone and a squared curve undone.
    const DEFAULT: LookTune = LookTune {
        sens: 0.5,
        invert_y: false,
        deadzone: 0.15,
        curve: 2.0,
    };
}

/// The look stick for the game's own stick handling: at most a full push
/// (keeping its direction), the curve undone, the dead zone stepped over.
#[cfg(any(windows, test))]
fn shape(x: f32, y: f32, deadzone: f32, curve: f32) -> (f32, f32) {
    let m = x.hypot(y);
    if m == 0.0 {
        return (0.0, 0.0);
    }
    let out = deadzone + (1.0 - deadzone) * m.min(1.0).powf(1.0 / curve);
    (x / m * out, y / m * out)
}

/// Mouse look smoothed as before (`MUD_MOUSE_SMOOTH=1`).
#[cfg(windows)]
fn mouse_smooth() -> bool {
    static SMOOTH: LazyLock<bool> =
        LazyLock::new(|| std::env::var("MUD_MOUSE_SMOOTH").is_ok_and(|v| parse_env_flag(&v)));
    *SMOOTH
}

#[cfg(windows)]
fn mouse_tune() -> LookTune {
    static TUNE: LazyLock<LookTune> = LazyLock::new(|| {
        let number = |name: &str, range: std::ops::RangeInclusive<f32>, default: f32| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| range.contains(v))
                .unwrap_or(default)
        };
        LookTune {
            sens: mouse_sens_set().unwrap_or(LookTune::DEFAULT.sens),
            invert_y: mouse_invert_y(),
            deadzone: number("MUD_MOUSE_DEADZONE", 0.0..=0.9, LookTune::DEFAULT.deadzone),
            curve: number("MUD_MOUSE_CURVE", 0.2..=5.0, LookTune::DEFAULT.curve),
        }
    });
    *TUNE
}

/// Gamepad reads by the title so far ([`DirectLook`]).
static PAD_READS: AtomicU64 = AtomicU64::new(0);

/// Input kinds the title has asked for (readings, callbacks, aggregates),
/// for the menu: whether it would take a mouse of its own, which would aim
/// with the game's own mouse code instead of a stick.
static KINDS_ASKED: AtomicU32 = AtomicU32::new(0);

/// How the title uses the mouse device, for the menu (whether a mouse of its
/// own reaches its code): reads it asked for with the mouse kind (current,
/// next, previous), mouse states it took from readings, and callbacks it
/// registered for the mouse kind.
static MOUSE_READS: AtomicU64 = AtomicU64::new(0);
static MOUSE_STATES: AtomicU64 = AtomicU64::new(0);
static MOUSE_CALLBACKS: AtomicU64 = AtomicU64::new(0);
/// The kinds the title asked aggregate devices of ([`create_aggregate`]).
static AGGREGATES_ASKED: AtomicU32 = AtomicU32::new(0);

fn asked_for(kind: u32) {
    if KINDS_ASKED.load(Ordering::Relaxed) & kind != kind {
        KINDS_ASKED.fetch_or(kind, Ordering::Relaxed);
    }
}

/// The input kinds in `mask` by name (`GameInput.h`), unknown bits in hex.
fn kind_names(mask: u32) -> String {
    const NAMES: [(u32, &str); 13] = [
        (0x1, "raw report"),
        (0x2, "controller axis"),
        (0x4, "controller button"),
        (0x8, "controller switch"),
        (KEYBOARD_KIND, "keyboard"),
        (MOUSE_KIND, "mouse"),
        (0x100, "touch"),
        (0x1000, "motion"),
        (0x1_0000, "arcade stick"),
        (0x2_0000, "flight stick"),
        (GAMEPAD_KIND, "gamepad"),
        (0x8_0000, "racing wheel"),
        (0x100_0000, "UI navigation"),
    ];
    let known = NAMES.iter().fold(0, |all, (bit, _)| all | bit);
    let mut names: Vec<String> = NAMES.iter().filter(|(bit, _)| mask & bit != 0).map(|(_, n)| (*n).to_owned()).collect();
    if mask & !known != 0 {
        names.push(format!("{:#x}", mask & !known));
    }
    if names.is_empty() { "nothing yet".to_owned() } else { names.join(", ") }
}

/// The menu's row of what the game asked for.
fn asked_row(mask: u32) -> String {
    let names = kind_names(mask);
    if mask & MOUSE_KIND != 0 {
        format!("{names} (a mouse of its own: it could aim with its own mouse code)")
    } else {
        names
    }
}

/// Edge-captured state for `[LMB, RMB, MMB]` so holding a button on window
/// chrome or in another app and dragging into the client area never fires
/// triggers or buttons.
#[cfg(any(windows, test))]
#[derive(Default)]
struct MouseButtons {
    seeded: bool,
    prev: [bool; 3],
    captured: [bool; 3],
}

#[cfg(any(windows, test))]
impl MouseButtons {
    fn reset(&mut self) {
        self.seeded = false;
        self.prev = [false; 3];
        self.captured = [false; 3];
    }

    fn update(&mut self, down: [bool; 3], eligible: bool) -> [bool; 3] {
        if !self.seeded {
            self.seeded = true;
            self.prev = down;
            self.captured = [false; 3];
            return self.captured;
        }
        for ((&is_down, prev), captured) in down.iter().zip(&mut self.prev).zip(&mut self.captured) {
            if !is_down {
                *captured = false;
            } else if !*prev && eligible {
                *captured = true;
            }
            *prev = is_down;
        }
        self.captured
    }
}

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

/// Host input, or a fake in tests.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    /// Motor speeds: low frequency (left), high frequency (right).
    fn rumble(&mut self, slot: usize, low: u16, high: u16);
    /// The sticks the scripted keys (`MUD_KEYS`) push now ([`sticks_at`]);
    /// at rest without them.
    fn sticks(&mut self) -> PadState {
        PadState::default()
    }
    /// Extra stand-in pad input from the mouse when `MUD_KBM_PC=1`.
    /// When `active` is false (a physical controller owns input), any active
    /// mouse-look capture must be released without warping the cursor.
    fn mouse(&mut self, _active: bool) -> MouseState {
        MouseState::default()
    }
    /// What the game says of its player, for the stand-in's keys
    /// (`MUD_KBM_CONTEXT`); asked only when they follow it.
    fn player(&mut self) -> PlayerState {
        PlayerState::NOT_READ
    }
    /// Until told otherwise, only pads already connected are read: a slot
    /// found empty is not asked again (`MUD_INPUT_FRESH`'s polls, on the
    /// title's first read of a frame: an empty XInput slot can take tens of
    /// milliseconds to answer).
    fn connected_only(&mut self, _only: bool) {}
}

/// The mouse for the stand-in pad: look as a right stick, and the buttons
/// (left, right, middle) pressed inside the game's window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MouseState {
    right_x: f32,
    right_y: f32,
    buttons: [bool; 3],
    /// Its moves since the last poll while mouse look is locked, in pixels
    /// (for the mouse device, [`mouse_device`]).
    moved: (i32, i32),
}

/// The mouse as it was before the keys followed the player (with
/// `MUD_KBM_CONTEXT=0`, or without `MUD_KBM_PC`):
/// look on the right stick, left shoots (RT), right aims (LT), middle looks
/// behind (R3). `buttons` are the mouse's, less any held over a switch.
fn mouse_on_foot(mouse: MouseState, buttons: [bool; 3]) -> PadState {
    let [lmb, rmb, mmb] = buttons;
    let on = |b: bool| if b { 1.0 } else { 0.0 };
    PadState {
        buttons: if mmb { RIGHT_STICK } else { 0 },
        left_trigger: on(rmb),
        right_trigger: on(lmb),
        right_x: mouse.right_x,
        right_y: mouse.right_y,
        ..Default::default()
    }
}

/// What an entry of the scripted keys (`MUD_KEYS`) presses.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    /// A key, by its virtual-key code (the stand-in pad's table maps it).
    Key(u8),
    /// A stick pushed, whatever the keys' table or a pad connected says: the
    /// left one (moving) or the right one (the camera), x and y from -1 to 1,
    /// up positive.
    Stick { right: bool, x: f32, y: f32 },
    /// Pad buttons pressed straight on the first pad and the stand-in,
    /// whatever the keys' table (by context) says (`PadMenu`, `PadB`, ...;
    /// 2026-12-12, scripted menu cycles for the crackle test).
    Button(u32),
    /// A trigger pressed straight on the first pad and the stand-in, the
    /// right one (the accelerator in a vehicle) or the left (`PadRT`,
    /// `PadLT`, by `*<0 to 1>`; 2026-12-12, driving test runs).
    Trigger { right: bool, value: f32 },
}

/// The entries of `MUD_KEYS` (`<seconds>:<what>,...`): each pressed 0.2 s
/// that long after input starts, or with `<from>-<to>:<what>` all that time.
/// What: a letter, a digit, `Enter`, `Esc`, `Tab`, `Back`, `Up`, `Down`,
/// `Left`, `Right`, `Space`; or a stick, `LeftStickUp`, `LeftStickDown`,
/// `LeftStickLeft`, `LeftStickRight` and the same of `RightStick` (any case),
/// pushed all the way or by `*<0 to 1>` (`30-90:LeftStickUp` walks for a
/// minute; `40-45:RightStickRight*0.5` turns the camera at half speed); or a
/// pad button pressed straight on the pad, whatever the keys' table says:
/// `PadMenu` (or `PadStart`), `PadView`, `PadA`, `PadB`, `PadX`, `PadY`,
/// `PadLB`, `PadRB`, `PadL3`, `PadR3`, `PadUp`, `PadDown`, `PadLeft`,
/// `PadRight` (any case); or a trigger, `PadRT` or `PadLT` (by `*<0 to 1>`).
/// `<at>+<seconds>:<what>` holds it that long from
/// `<at>` (`120+0.3:PadMenu`). Entries that say nothing known are left out.
fn parse_keys(list: &str) -> Vec<(Duration, Duration, Press)> {
    list.split(',')
        .filter_map(|entry| {
            let (at, what) = entry.split_once(':')?;
            let press = press_of(what.trim())?;
            let time = |t: &str| Duration::try_from_secs_f64(t.trim().parse().ok()?).ok();
            let (from, to) = if let Some((from, to)) = at.split_once('-') {
                (time(from)?, time(to)?)
            } else if let Some((from, held)) = at.split_once('+') {
                (time(from)?, time(from)? + time(held)?)
            } else {
                (time(at)?, time(at)? + Duration::from_millis(200))
            };
            Some((from, to, press))
        })
        .collect()
}

/// [`press_of`]'s pad buttons, by name after `Pad` (lower case).
fn pad_button(name: &str) -> Option<u32> {
    Some(match name {
        "menu" | "start" => MENU,
        "view" | "back" => VIEW,
        "a" => A,
        "b" => B,
        "x" => X,
        "y" => Y,
        "lb" => LEFT_SHOULDER,
        "rb" => RIGHT_SHOULDER,
        "l3" => LEFT_STICK,
        "r3" => RIGHT_STICK,
        "up" => UP,
        "down" => DOWN,
        "left" => LEFT,
        "right" => RIGHT,
        _ => return None,
    })
}

/// [`parse_keys`]'s one entry's what.
fn press_of(what: &str) -> Option<Press> {
    let (name, strength) = match what.split_once('*') {
        Some((name, strength)) => (name.trim(), strength.trim().parse::<f32>().ok().filter(|s| (0.0..=1.0).contains(s))?),
        None => (what, 1.0),
    };
    let lower = name.to_ascii_lowercase();
    if let Some(button) = lower.strip_prefix("pad").and_then(pad_button) {
        return Some(Press::Button(button));
    }
    match lower.as_str() {
        "padrt" => return Some(Press::Trigger { right: true, value: strength }),
        "padlt" => return Some(Press::Trigger { right: false, value: strength }),
        _ => {}
    }
    let stick = [("leftstick", false), ("rightstick", true)]
        .into_iter()
        .find_map(|(prefix, right)| lower.strip_prefix(prefix).map(|way| (right, way)));
    if let Some((right, way)) = stick {
        let (x, y) = match way {
            "up" => (0.0, 1.0),
            "down" => (0.0, -1.0),
            "left" => (-1.0, 0.0),
            "right" => (1.0, 0.0),
            _ => return None,
        };
        return Some(Press::Stick { right, x: x * strength, y: y * strength });
    }
    let vk = match name {
        "Enter" => 0x0D,
        "Esc" => 0x1B,
        "Tab" => 0x09,
        "Back" => 0x08,
        "Up" => 0x26,
        "Down" => 0x28,
        "Left" => 0x25,
        "Right" => 0x27,
        "Space" => 0x20,
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => k.as_bytes()[0].to_ascii_uppercase(),
        _ => return None,
    };
    Some(Press::Key(vk))
}

/// The keys of `script` held at `now` (since input started).
fn keys_at(script: &[(Duration, Duration, Press)], now: Duration) -> Vec<u8> {
    script
        .iter()
        .filter(|(from, to, _)| (*from..*to).contains(&now))
        .filter_map(|&(_, _, press)| match press {
            Press::Key(vk) => Some(vk),
            Press::Stick { .. } | Press::Button(_) | Press::Trigger { .. } => None,
        })
        .collect()
}

/// The sticks `script` pushes at `now`: those held then, added, each axis
/// within -1 and 1; and the pad buttons it presses then (`Pad...`).
fn sticks_at(script: &[(Duration, Duration, Press)], now: Duration) -> PadState {
    let mut pad = PadState::default();
    for &(from, to, press) in script {
        if !(from..to).contains(&now) {
            continue;
        }
        match press {
            Press::Stick { right: true, x, y } => (pad.right_x, pad.right_y) = (pad.right_x + x, pad.right_y + y),
            Press::Stick { right: false, x, y } => (pad.left_x, pad.left_y) = (pad.left_x + x, pad.left_y + y),
            Press::Button(button) => pad.buttons |= button,
            Press::Trigger { right: true, value } => pad.right_trigger = pad.right_trigger.max(value),
            Press::Trigger { right: false, value } => pad.left_trigger = pad.left_trigger.max(value),
            Press::Key(_) => {}
        }
    }
    let clamp = |v: f32| v.clamp(-1.0, 1.0);
    (pad.left_x, pad.left_y, pad.right_x, pad.right_y) = (clamp(pad.left_x), clamp(pad.left_y), clamp(pad.right_x), clamp(pad.right_y));
    pad
}

fn fallback_for(keys: &[KeyState], pc: bool) -> PadState {
    let on = |vk: u8| {
        if keys.iter().any(|k| k.virtual_key == vk) {
            1.0
        } else {
            0.0
        }
    };
    let table: &[(u8, u32)] = if pc { &PC_BUTTONS } else { &FALLBACK_BUTTONS };
    PadState {
        buttons: table
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit),
        left_trigger: if pc { 0.0 } else { on(b'Z') },
        right_trigger: if pc { 0.0 } else { on(b'C') },
        left_x: on(b'D') - on(b'A'),
        left_y: on(b'W') - on(b'S'),
        right_x: on(b'L') - on(b'J'),
        right_y: on(b'I') - on(b'K'),
    }
}

/// Two pads as one: buttons of both, and of each axis and trigger the one
/// pushed further.
fn merged(a: PadState, b: PadState) -> PadState {
    let further = |x: f32, y: f32| if y.abs() > x.abs() { y } else { x };
    PadState {
        buttons: a.buttons | b.buttons,
        left_trigger: further(a.left_trigger, b.left_trigger),
        right_trigger: further(a.right_trigger, b.right_trigger),
        left_x: further(a.left_x, b.left_x),
        left_y: further(a.left_y, b.left_y),
        right_x: further(a.right_x, b.right_x),
        right_y: further(a.right_y, b.right_y),
    }
}

/// What the game says of its player (`player_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayerState {
    /// Not known, and why: the on-foot keys.
    Unknown(&'static str),
    OnFoot,
    /// In a vehicle; its kind (a byte of the game's) when it could be read.
    InVehicle { kind: Option<u8> },
}

impl PlayerState {
    const NOT_READ: PlayerState = PlayerState::Unknown("not read");
}

impl Default for PlayerState {
    fn default() -> PlayerState {
        PlayerState::NOT_READ
    }
}

/// Which table the PC-style keys take: the game's own control contexts
/// that a vehicle's kind tells apart ([`VehicleKinds`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Context {
    #[default]
    OnFoot,
    /// Land and water vehicles (every vehicle whose kind is not listed).
    Land,
    Aircraft,
    Bicycle,
}

impl Context {
    /// The context's keys, as `controls.ini` has them (built in: [`FOOT`],
    /// [`LAND`], [`AIRCRAFT`], [`BICYCLE`]).
    fn table(self) -> &'static KeyTable {
        controls::controls().table(self)
    }

    /// For the menu.
    fn describe(self) -> &'static str {
        match self {
            Context::OnFoot => "on foot: W walks, Space jumps, left mouse shoots",
            Context::Land => "land / water vehicle: W/S gas and brake, A/D turn, Space handbrake",
            Context::Aircraft => "aircraft: W/S throttle, A/D yaw, number pad (or Shift/Ctrl) pitch and roll",
            Context::Bicycle => "bicycle: W pedals, S brakes, A/D turn, Shift sprints, Space bunnyhops",
        }
    }
}

/// Polls in a row (8 ms each) the player's state must ask for another
/// context before the keys switch: a global read between two of the game's
/// writes does not flip them.
const SWITCH_POLLS: u8 = 5;

/// How fast keys move the pedals and the steering in a vehicle: seconds
/// from rest to full (`MUD_KBM_STEER_MS`, default 250, the left stick;
/// `MUD_KBM_PEDAL_MS`, default 150, the triggers; `0`: at once). Back
/// towards rest goes faster ([`STEER_BACK`], [`PEDAL_BACK`] times).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ramp {
    steer: f32,
    pedal: f32,
}

const STEER_BACK: f32 = 2.5;
const PEDAL_BACK: f32 = 3.0;

impl Ramp {
    const DEFAULT: Ramp = Ramp { steer: 0.25, pedal: 0.15 };

    fn from_env() -> Ramp {
        let ms = |name: &str, default: f32| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && (0.0..=5000.0).contains(v))
                .map_or(default, |v| v / 1000.0)
        };
        Ramp {
            steer: ms("MUD_KBM_STEER_MS", Ramp::DEFAULT.steer),
            pedal: ms("MUD_KBM_PEDAL_MS", Ramp::DEFAULT.pedal),
        }
    }
}

/// `current` moved towards `target` by `dt` (seconds) where rest to full
/// takes `time`; towards rest (or the other side) `back` times as fast.
fn ramp(current: f32, target: f32, dt: f32, time: f32, back: f32) -> f32 {
    if time <= 0.0 {
        return target;
    }
    let outward = target != 0.0 && current * target >= 0.0 && target.abs() > current.abs();
    let step = dt / time * if outward { 1.0 } else { back };
    if current < target {
        (current + step).min(target)
    } else {
        (current - step).max(target)
    }
}

/// Applies one binding to `pad`; sticks add up (opposite keys cancel).
fn bind(pad: &mut PadState, what: Bind) {
    match what {
        Bind::Button(bit) => pad.buttons |= bit,
        Bind::LeftTrigger => pad.left_trigger = 1.0,
        Bind::RightTrigger => pad.right_trigger = 1.0,
        Bind::Left(x, y) => (pad.left_x, pad.left_y) = (pad.left_x + x, pad.left_y + y),
        Bind::Right(x, y) => (pad.right_x, pad.right_y) = (pad.right_x + x, pad.right_y + y),
    }
}

/// The keyboard and the mouse as the stand-in pad, between polls. With
/// `MUD_KBM_PC=1` the PC-style keys follow the player
/// (`MUD_KBM_CONTEXT`): [`FOOT`] on foot, [`LAND`], [`AIRCRAFT`] or
/// [`BICYCLE`] in a vehicle (by its kind, [`VehicleKinds`]), the pedals and
/// steering ramped ([`Ramp`]). When the table changes, every key and mouse
/// button held then is let go on the pad until it is released: W held
/// while getting in does not drive off, F held while getting out does not
/// get back in.
struct StandIn {
    mapping: Mapping,
    ramp: Ramp,
    kinds: VehicleKinds,
    context: Context,
    /// Polls in a row the player's state asked for another context.
    asked: u8,
    /// Keys and mouse buttons held at the last switch, until let go.
    stale_keys: Vec<u8>,
    stale_mouse: [bool; 3],
    /// From keys in a vehicle, ramped: the left stick, the triggers.
    left: (f32, f32),
    pedals: (f32, f32),
    /// The last poll (µs, [`now`]).
    last: Option<u64>,
    /// What the game said of its player at the last poll; switches so far.
    player: PlayerState,
    switches: u64,
    /// When the menu's rows were last given (µs), and for what.
    reported: Option<(u64, Context, PlayerState)>,
}

impl StandIn {
    fn new(mapping: Mapping, ramp: Ramp) -> StandIn {
        StandIn {
            mapping,
            ramp,
            kinds: VehicleKinds::default(),
            context: Context::OnFoot,
            asked: 0,
            stale_keys: Vec::new(),
            stale_mouse: [false; 3],
            left: (0.0, 0.0),
            pedals: (0.0, 0.0),
            last: None,
            player: PlayerState::NOT_READ,
            switches: 0,
            reported: None,
        }
    }

    fn from_env() -> StandIn {
        StandIn {
            kinds: VehicleKinds::from_env(),
            ..StandIn::new(Mapping::from_env(), Ramp::from_env())
        }
    }

    /// Whether the player's state is read each poll.
    fn follows_player(&self) -> bool {
        self.mapping == Mapping::Pc(ContextMode::Auto)
    }

    /// The stand-in pad at `now` (µs).
    fn pad(&mut self, now: u64, keys: &[KeyState], mouse: MouseState, player: PlayerState) -> PadState {
        let Mapping::Pc(mode) = self.mapping else {
            return merged(fallback_for(keys, false), mouse_on_foot(mouse, mouse.buttons));
        };
        let dt = self
            .last
            .replace(now)
            .map_or(POLL, |last| Duration::from_micros(now.saturating_sub(last)));
        self.step(mode, player, keys, mouse, dt)
    }

    /// One poll of the PC-style keys, `dt` after the last.
    fn step(
        &mut self,
        mode: ContextMode,
        player: PlayerState,
        keys: &[KeyState],
        mouse: MouseState,
        dt: Duration,
    ) -> PadState {
        self.player = player;
        let wanted = match (mode, player) {
            (ContextMode::Off, _) => Context::OnFoot,
            (ContextMode::Always(context), _) => context,
            (ContextMode::Auto, PlayerState::InVehicle { kind }) => self.kinds.context(kind),
            (ContextMode::Auto, _) => Context::OnFoot,
        };
        if wanted == self.context {
            self.asked = 0;
        } else {
            self.asked = self.asked.saturating_add(1);
            if self.asked >= SWITCH_POLLS {
                self.switch(wanted, keys, mouse.buttons);
            }
        }
        // Keys held over the switch count again once let go.
        self.stale_keys.retain(|&vk| keys.iter().any(|k| k.virtual_key == vk));
        for (stale, down) in self.stale_mouse.iter_mut().zip(mouse.buttons) {
            *stale &= down;
        }
        let live: Vec<KeyState> = keys
            .iter()
            .filter(|k| !self.stale_keys.contains(&k.virtual_key))
            .copied()
            .collect();
        let buttons: [bool; 3] = std::array::from_fn(|i| mouse.buttons[i] && !self.stale_mouse[i]);
        if mode == ContextMode::Off {
            return merged(fallback_for(&live, true), mouse_on_foot(mouse, buttons));
        }
        self.table(self.context.table(), &live, mouse, buttons, dt.as_secs_f32().min(0.25))
    }

    fn switch(&mut self, to: Context, keys: &[KeyState], mouse: [bool; 3]) {
        tracing::info!(from = ?self.context, to = ?to, player = ?self.player, "keyboard and mouse: the keys follow the player");
        self.context = to;
        self.asked = 0;
        self.stale_keys = keys.iter().map(|k| k.virtual_key).collect();
        self.stale_mouse = mouse;
        self.left = (0.0, 0.0);
        self.pedals = (0.0, 0.0);
        self.switches += 1;
    }

    /// One table: its keys (in a vehicle the triggers and the left stick
    /// ramped) and mouse buttons, the mouse's look on the right stick.
    fn table(&mut self, table: &KeyTable, keys: &[KeyState], mouse: MouseState, buttons: [bool; 3], dt: f32) -> PadState {
        let mut keyed = PadState::default();
        for &(vk, b) in table.keys.iter().copied().flatten() {
            if keys.iter().any(|k| k.virtual_key == vk) {
                bind(&mut keyed, b);
            }
        }
        let clamp = |v: f32| v.clamp(-1.0, 1.0);
        (keyed.left_x, keyed.left_y) = (clamp(keyed.left_x), clamp(keyed.left_y));
        (keyed.right_x, keyed.right_y) = (clamp(keyed.right_x), clamp(keyed.right_y));
        if table.ramped {
            let r = self.ramp;
            self.left.0 = ramp(self.left.0, keyed.left_x, dt, r.steer, STEER_BACK);
            self.left.1 = ramp(self.left.1, keyed.left_y, dt, r.steer, STEER_BACK);
            self.pedals.0 = ramp(self.pedals.0, keyed.left_trigger, dt, r.pedal, PEDAL_BACK);
            self.pedals.1 = ramp(self.pedals.1, keyed.right_trigger, dt, r.pedal, PEDAL_BACK);
            (keyed.left_x, keyed.left_y) = self.left;
            (keyed.left_trigger, keyed.right_trigger) = self.pedals;
        }
        let mut clicked = PadState {
            right_x: mouse.right_x,
            right_y: mouse.right_y,
            ..Default::default()
        };
        for (&down, b) in buttons.iter().zip(table.mouse) {
            if let (true, Some(b)) = (down, b) {
                bind(&mut clicked, b);
            }
        }
        merged(keyed, clicked)
    }

    /// The menu's rows (`F1`, game settings tab) at `now` (µs), when what
    /// they say changed or a second passed; none with the plain keys.
    fn report(&mut self, now: u64) -> Option<Vec<(String, String)>> {
        let Mapping::Pc(mode) = self.mapping else {
            return None;
        };
        let due = self.reported.is_none_or(|(at, context, player)| {
            context != self.context || player != self.player || now.saturating_sub(at) >= 1_000_000
        });
        if !due {
            return None;
        }
        self.reported = Some((now, self.context, self.player));
        let keys = match mode {
            ContextMode::Off => "on foot, as before (MUD_KBM_CONTEXT=0)",
            _ => self.context.describe(),
        };
        let said = match (mode, self.player) {
            (ContextMode::Off, _) => "not read (MUD_KBM_CONTEXT=0: the keys as before, everywhere)".to_owned(),
            (ContextMode::Always(_), _) => "not read (MUD_KBM_CONTEXT names the keys)".to_owned(),
            (ContextMode::Auto, PlayerState::OnFoot) => "on foot".to_owned(),
            (ContextMode::Auto, PlayerState::InVehicle { kind: Some(kind) }) => format!("in a vehicle (kind {kind})"),
            (ContextMode::Auto, PlayerState::InVehicle { kind: None }) => "in a vehicle (kind not readable)".to_owned(),
            (ContextMode::Auto, PlayerState::Unknown(why)) => format!("not known ({why}): on-foot keys"),
        };
        let list = |kinds: &[u8]| {
            if kinds.is_empty() {
                "none".to_owned()
            } else {
                kinds.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
            }
        };
        let ms = |s: f32| s * 1000.0;
        Some(vec![
            ("Keys now".to_owned(), keys.to_owned()),
            ("The game says".to_owned(), said),
            ("Switches".to_owned(), format!("{} since the start", self.switches)),
            (
                "Vehicle kinds".to_owned(),
                format!(
                    "aircraft {} (MUD_KBM_AIRCRAFT_KINDS), bicycle {} (MUD_KBM_BICYCLE_KINDS), others land / water",
                    list(&self.kinds.aircraft),
                    list(&self.kinds.bicycle)
                ),
            ),
            ("The game asks for".to_owned(), asked_row(KINDS_ASKED.load(Ordering::Relaxed))),
            (
                "Ramp to full".to_owned(),
                format!("steering {:.0} ms, pedals {:.0} ms", ms(self.ramp.steer), ms(self.ramp.pedal)),
            ),
        ])
    }
}

/// Whether the title sees one pad that is always there, fed by the keyboard
/// and by every host pad (on by default; `MUD_ONE_PAD=0` shows each host
/// pad as a device of its own, and the stand-in only while there is none).
/// The title keeps to the pad it started with: with the stand-in taken away
/// when a pad was switched on, it showed its controller-disconnected screen
/// until the pad was off again. It also keeps a pad the host lists twice (its
/// own slot and a remapper's) from being two players.
fn one_pad() -> bool {
    std::env::var_os("MUD_ONE_PAD").is_none_or(|v| v != "0")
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
    vtable: &'static Table<22>,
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
    match index {
        KEYBOARD => KEYBOARD_KIND,
        MOUSE => MOUSE_KIND,
        _ => GAMEPAD_KIND,
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..10].copy_from_slice(b"mudskipper");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency; and the two trigger motors where a
            // DualSense's adaptive triggers are on (`playstation`).
            rumble_motors: if index < PADS && playstation::enabled() {
                0xF
            } else if index <= FALLBACK {
                0x3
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
    Mouse(MouseReading),
}

/// A mouse reading as the title takes it (`GameInputMouseState`): the
/// buttons held (left 0x1, right 0x2, middle 0x4), the position (every move
/// so far added up, in the mouse's counts; y grows downwards) and the
/// wheels' sums.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MouseReading {
    buttons: u32,
    position_x: i64,
    position_y: i64,
    wheel_x: i64,
    wheel_y: i64,
}

const _: () = assert!(size_of::<MouseReading>() == 40 && std::mem::offset_of!(MouseReading, position_x) == 8);

/// The buttons of [`MouseState`] as GameInput's mouse buttons.
fn mouse_buttons(down: [bool; 3]) -> u32 {
    down.iter().zip([0x1, 0x2, 0x4]).filter(|(d, _)| **d).fold(0, |all, (_, bit)| all | bit)
}

/// The mouse as a device of the title's own, with the PC-style keys
/// (`MUD_MOUSE_DEVICE=1`; off by default: on by default for one build,
/// 2026-12-02, the camera did not follow it in game). The game asks for a
/// mouse (the menu's row), so it might aim with its own mouse code instead
/// of a stick. The stand-in pad's right stick then gets no mouse look; the
/// buttons still press the pad's too. The menu says how the game uses it
/// ([`MOUSE_READS`]).
fn mouse_device() -> bool {
    pc_kbm() && mouse_device_from(std::env::var("MUD_MOUSE_DEVICE").ok().as_deref())
}

/// [`mouse_device`] for the switch's value: on with `1`, `true`, `yes` or
/// `on`; off otherwise (unset or empty too).
fn mouse_device_from(value: Option<&str>) -> bool {
    value.is_some_and(parse_env_flag)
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
            Value::Mouse(_) => MOUSE_KIND,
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
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
    /// The keyboard and the mouse as a pad.
    stand_in: StandIn,
    /// The mouse is a device of its own ([`mouse_device`]), at this
    /// position.
    mouse_device: bool,
    mouse_position: (i64, i64),
    /// Short presses of the keys' pad kept until read ([`taps`]).
    taps: taps::Taps,
    /// The sticks the scripted keys push now (`MUD_KEYS`, [`sticks_at`]),
    /// on the stand-in pad.
    scripted: PadState,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// The title sees one pad ([`one_pad`]).
    one_pad: bool,
    /// The stand-in's keys follow the player, read each poll
    /// ([`StandIn::follows_player`]).
    follows_player: bool,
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
    fn new(source: Box<dyn Source>, one_pad: bool, stand_in: StandIn, mouse_device: bool) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            source: Mutex::new(source),
            one_pad,
            follows_player: stand_in.follows_player(),
            state: Mutex::new(State {
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
                stand_in,
                mouse_device,
                mouse_position: (0, 0),
                taps: taps::Taps::default(),
                scripted: PadState::default(),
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
        let hub = Hub::new(source, one_pad(), StandIn::from_env(), mouse_device());
        hub.poll();
        std::thread::spawn(move || {
            loop {
                // (`MUD_INPUT_FRESH`: woken early by the title's first read
                // of a frame, which waits for this poll; [`fresh`].)
                #[cfg(windows)]
                if let Some(asked) = fresh::wait(POLL) {
                    hub.poll_with(true);
                    fresh::done(asked);
                    continue;
                }
                #[cfg(not(windows))]
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        hub
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    /// While the overlay's menu has the input every pad reads as at rest
    /// (still connected), no key as held, and the mouse stand-in lets the
    /// cursor go.
    fn poll(&self) {
        self.poll_with(false);
    }

    /// [`Self::poll`]; `connected_only`: of the pads already connected only
    /// ([`Source::connected_only`]).
    fn poll_with(&self, connected_only: bool) {
        let (pads, keys, mouse, player, sticks) = {
            let mut source = lock(&self.source);
            source.connected_only(connected_only);
            let mut read: [Option<PadState>; PADS] = std::array::from_fn(|slot| source.pad(slot));
            // The scripted sticks (`MUD_KEYS`) on the first pad, and below on
            // the stand-in.
            let sticks = source.sticks();
            if sticks != PadState::default() {
                read[0] = read[0].map(|pad| merged(pad, sticks));
            }
            // The menu's pad keys (`mudskipper_gpu::overlay::input::pad`),
            // before the title is given the pads: a chord that opens it
            // already reads as at rest.
            #[cfg(windows)]
            mudskipper_gpu::overlay::input::pad(read.iter().flatten().fold(0, |b, p| b | p.buttons));
            // (Also while the pipelines of earlier runs are made before play:
            // `MUD_PRELOAD_ALL`.)
            let menu = overlay_captured();
            let pipelines = pipelines_held();
            let captured = menu || pipelines;
            // A press of start while only the pipelines hold the input shows
            // the "compile all" notice (2026-12-13, [`start_presses`]): the
            // keys are read for it then, as the title gets none.
            #[cfg(windows)]
            {
                let held = pipelines && !menu;
                let keys_now = if held { source.keys() } else { Vec::new() };
                start_presses(read.iter().flatten().fold(0, |b, p| b | p.buttons), &keys_now, held);
            }
            let pads = read.map(|p| p.map(|pad| if captured { PadState::default() } else { pad }));
            let keys = if captured { Vec::new() } else { source.keys() };
            let stand_in_active = self.one_pad || pads.iter().all(Option::is_none);
            let mouse = source.mouse(stand_in_active && !captured);
            // Read while the menu has the input too: it shows what was read.
            let player = if self.follows_player { source.player() } else { PlayerState::NOT_READ };
            (pads, keys, mouse, player, if captured { PadState::default() } else { sticks })
        };
        // (How old the host's state is when the title reads it, for
        // `MUD_INPUT_FRESH`'s line.)
        #[cfg(windows)]
        fresh::polled();
        // Noclip's controls, read while it is on (the F11 mod menu's noclip;
        // larp's, ported 2026-12-11 at the user's request). While a menu has
        // the input the pads are at rest and no key is held, so nothing moves.
        #[cfg(all(windows, target_arch = "x86_64"))]
        if crate::mod_cheats::noclip() {
            crate::mod_cheats::set_fly_controls(fly_controls(&pads, &keys));
        }
        // The exit button, read while the seat belt is on: a leave of the
        // player's soon after it is their own (2026-12-12 evening, the user:
        // "seatbelt and motorbike grip no fall off"; as the CMAC Engine's).
        #[cfg(all(windows, target_arch = "x86_64"))]
        if crate::mod_cheats::seat_belt() && exit_held(&pads, &keys) {
            crate::mod_cheats::note_exit_held();
        }
        let (events, report) = {
            let mut state = self.state();
            state.scripted = sticks;
            let events = state.poll(&self.devices, self.one_pad, pads, keys, mouse, player);
            let mut report = state.stand_in.report(now());
            if let Some(rows) = &mut report {
                let device = if state.mouse_device {
                    "on (MUD_MOUSE_DEVICE=1): the game gets the mouse's moves and buttons itself"
                } else {
                    "off: the mouse moves the right stick (MUD_MOUSE_DEVICE=1 gives the game a mouse)"
                };
                rows.push(("Mouse device".to_owned(), device.to_owned()));
                let (x, y) = state.mouse_position;
                rows.push((
                    "The game's use of it".to_owned(),
                    format!(
                        "{} reads asked for the mouse, {} mouse states taken, {} callbacks for it, aggregate devices asked of: {}; our position {x}, {y}",
                        MOUSE_READS.load(Ordering::Relaxed),
                        MOUSE_STATES.load(Ordering::Relaxed),
                        MOUSE_CALLBACKS.load(Ordering::Relaxed),
                        kind_names(AGGREGATES_ASKED.load(Ordering::Relaxed)),
                    ),
                ));
            }
            (events, report)
        };
        // What the keys follow, for the menu's game settings tab.
        #[cfg(windows)]
        if let Some(rows) = report {
            mudskipper_gpu::overlay::feed::publish("Keyboard and mouse (MUD_KBM_PC)", rows);
        }
        #[cfg(not(windows))]
        let _ = report;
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
        one_pad: bool,
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        mouse: MouseState,
        player: PlayerState,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        // With the mouse a device of its own its moves go there, not to the
        // stand-in's right stick.
        let look = if self.mouse_device {
            MouseState { right_x: 0.0, right_y: 0.0, ..mouse }
        } else {
            mouse
        };
        let mut stand_in = self.stand_in.pad(now, &keys, look, player);
        // With the PC-style keys: the map's clicks and the wheel
        // (`pad_extras`), and short presses kept until the title reads them.
        if matches!(self.stand_in.mapping, Mapping::Pc(_)) {
            stand_in = merged(stand_in, pad_extras());
            if taps::on() {
                stand_in = self.taps.poll(stand_in, true, now, PAD_READS.load(Ordering::Relaxed));
            }
        }
        // (The scripted sticks, `MUD_KEYS`: whatever the keys' table says.)
        stand_in = merged(stand_in, self.scripted);
        // A or X on the map, from a pad or the keys' stand-in, marks the F11
        // mod menu's waypoint (larp's, ported 2026-12-11).
        #[cfg(all(windows, target_arch = "x86_64"))]
        map_marks(pads.iter().flatten().fold(stand_in.buttons, |all, p| all | p.buttons));
        if self.mouse_device {
            self.mouse_position.0 += i64::from(mouse.moved.0);
            self.mouse_position.1 += i64::from(mouse.moved.1);
            let reading = MouseReading {
                buttons: mouse_buttons(mouse.buttons),
                position_x: self.mouse_position.0,
                position_y: self.mouse_position.1,
                ..Default::default()
            };
            self.update(devices, MOUSE, Some(Value::Mouse(reading)), now, &mut events);
        }
        if one_pad {
            let pad = pads.into_iter().flatten().fold(stand_in, merged);
            self.update(devices, FALLBACK, Some(Value::Pad(pad)), now, &mut events);
            self.update(devices, KEYBOARD, Some(Value::Keys(keys)), now, &mut events);
            return events;
        }
        let any_pad = pads.iter().any(Option::is_some);
        for (slot, pad) in pads.into_iter().enumerate() {
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        let fallback = (!any_pad).then_some(Value::Pad(stand_in));
        self.update(devices, FALLBACK, fallback, now, &mut events);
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
            tracing::info!(device = index, connected = !was, "input device");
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

#[cfg(windows)]
fn host() -> Box<dyn Source> {
    Box::new(host::Host::default())
}

#[cfg(not(windows))]
fn host() -> Box<dyn Source> {
    struct Nothing;
    impl Source for Nothing {
        fn pad(&mut self, _: usize) -> Option<PadState> {
            None
        }
        fn keys(&mut self) -> Vec<KeyState> {
            Vec::new()
        }
        fn rumble(&mut self, _: usize, _: u16, _: u16) {}
    }
    Box::new(Nothing)
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(host()));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::info!("GameInputCreate");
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
    tracing::warn!("input QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    // The title is about to take its input: AMD Anti-Lag 2's delay, once a
    // frame, where it is on (`MUD_ANTILAG`).
    #[cfg(windows)]
    {
        // (The input read's time for `MUD_LATENCY`, after the hold: one
        // load when off.)
        let before = mudskipper_gpu::latency::now_if_wanted();
        mudskipper_gpu::antilag::before_input();
        // (MUD_FRAME_LATENCY's wait and MUD_INPUT_LATE's hold: one load each
        // when off.)
        mudskipper_gpu::lowlag::before_input();
        // (MUD_INPUT_FRESH: the frame's first read waits for a poll made now;
        // a load and a swap when off.)
        fresh::read(crate::frames_begun());
        mudskipper_gpu::latency::input_read(before);
    }
    // A change of the title's settings the overlay's menu asked for may be
    // taken here, on the title's thread (one load while none waits).
    #[cfg(windows)]
    mudskipper_gpu::overlay::feed::title_thread_point();
    if kind & GAMEPAD_KIND != 0 {
        PAD_READS.fetch_add(1, Ordering::Relaxed);
    }
    if kind & MOUSE_KIND != 0 {
        MOUSE_READS.fetch_add(1, Ordering::Relaxed);
    }
    asked_for(kind);
    let hub = hub(this);
    let state = hub.state();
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
        "current reading"
    );
    hand(out, found)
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
    asked_for(kind);
    if kind & MOUSE_KIND != 0 {
        MOUSE_READS.fetch_add(1, Ordering::Relaxed);
    }
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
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
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    hand(out, history.iter().rev().find(|r| r.timestamp <= time))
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
    kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    asked_for(kind);
    if kind & MOUSE_KIND != 0 {
        MOUSE_CALLBACKS.fetch_add(1, Ordering::Relaxed);
    }
    tracing::warn!("input reading callbacks are never called");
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
    asked_for(kind);
    if kind & MOUSE_KIND != 0 {
        MOUSE_CALLBACKS.fetch_add(1, Ordering::Relaxed);
    }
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
        tracing::info!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input device callback"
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

/// Dispatcher: no title of ours asks for one.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
/// An aggregate device: every device of a kind as one. The title asks for
/// its mouse this way (it read no mouse otherwise, 2026-12-02); with the
/// mouse a device of its own (`MUD_MOUSE_DEVICE=1`) that is our mouse,
/// the only one. Any other kind, or without the mouse device: not
/// implemented, as before.
extern "system" fn create_aggregate(this: This, kind: u32, out: Out) -> HRESULT {
    asked_for(kind);
    AGGREGATES_ASKED.fetch_or(kind, Ordering::Relaxed);
    let hub = hub(this);
    if kind == MOUSE_KIND && hub.state().mouse_device {
        if out.is_null() {
            return E_INVALIDARG;
        }
        tracing::info!("aggregate mouse: our mouse device");
        // SAFETY: checked non-null; the title passes room for a pointer, and
        // devices need no reference.
        unsafe { out.write((&hub.devices[MOUSE] as *const Device).cast()) };
        return S_OK;
    }
    tracing::warn!(kind = format_args!("{kind:#x}"), "aggregate input device not implemented");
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
// shortcut: trigger motors are dropped (XInput has none). The host API that
// drives them without a redistributable is Windows.Gaming.Input (WinRT
// `Gamepad.Vibration`), which needs WinRT bindings this crate lacks outside
// diagnostics builds; the title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    let one_pad = device.hub().one_pad;
    if device.index >= PADS && !(one_pad && device.index == FALLBACK) {
        return;
    }
    let [low, high, left_trigger, right_trigger] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    // A DualSense's adaptive triggers take the trigger levels (`playstation`).
    if playstation::enabled() {
        playstation::set_levels(left_trigger, right_trigger);
    }
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    let mut source = lock(&device.hub().source);
    if one_pad {
        // The one pad is every host pad.
        for slot in 0..PADS {
            if source.pad(slot).is_some() {
                source.rumble(slot, speed(low), speed(high));
            }
        }
    } else {
        source.rumble(device.index, speed(low), speed(high));
    }
}
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device method not implemented"
    );
    E_NOTIMPL
}

/// The device interface (`GameInput.h`, `IGameInputDevice`): 22 methods, up
/// to exclusive raw access taken (0xa0) and given back (0xa8).
static DEVICE: Table<22> = Table([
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
    unsupported::<0xa0> as *const (), // exclusive raw access
    unsupported::<0xa8> as *const (), //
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
        Value::Pad(_) | Value::Mouse(_) => 0,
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
extern "system" fn mouse_state(this: *const Reading, out: *mut MouseReading) -> bool {
    MOUSE_STATES.fetch_add(1, Ordering::Relaxed);
    match &reading(this).value {
        Value::Mouse(state) if !out.is_null() => {
            // SAFETY: checked non-null; the title passes room for the state.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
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
    mouse_state as *const (),       // 0x80 mouse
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
#[cfg(windows)]
mod host {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HWND, POINT};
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
        GetCursorPos, GetForegroundWindow, GetWindowInfo, GetWindowThreadProcessId, HTCLIENT,
        PostMessageW, SetCursorPos, WINDOWINFO, WM_MOUSEMOVE, WM_SETCURSOR,
    };

    use super::*;

    /// Asking XInput about an empty slot is slow; look again this often.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);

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

    #[derive(Default)]
    pub(super) struct Host {
        empty_until: [Option<Instant>; PADS],
        mouse_locked: bool,
        just_locked: bool,
        toggle_was_down: bool,
        /// F6 at the last poll: it frees or locks the mouse as `` ` `` does
        /// (2026-12-11, larp's F6; [`f6_toggles`]).
        f6_was_down: bool,
        /// The left button at the last poll ([`click_locks`]).
        lmb_was_down: bool,
        anchor: (i32, i32),
        mouse_last_poll: Option<Instant>,
        mouse_look: MouseLook,
        direct_look: DirectLook,
        mouse_buttons: MouseButtons,
        /// PlayStation pads (`playstation`): per slot, whether XInput had a
        /// pad there when last asked; the HID pads' latest states, taken at
        /// slot 0; and the HID pad each slot shows (`None` for none).
        xinput_seen: [bool; PADS],
        ps_pads: Vec<(u64, PadState)>,
        ps_slots: [Option<u64>; PADS],
        /// Mouse look let the cursor go because the world map opened
        /// (`crate::mapmouse`); it is locked again when the map closes.
        map_released: bool,
        /// Only pads already connected are read ([`Source::connected_only`]).
        connected_only: bool,
        /// The cursor's moves in the desktop's scaled units left over from
        /// the last poll (`MUD_DPI_AWARE`: [`dpi_scaled`]).
        dpi_rest: (f32, f32),
    }

    impl Host {
        /// The PlayStation pad for `slot`, one with no XInput pad: the
        /// first HID pad goes to the first such slot, and so on (larp's
        /// `Host::pad`). None while XInput lists a pad, unless
        /// `MUD_DUALSENSE=1`; none at all with `MUD_DUALSENSE=0`.
        fn playstation(&mut self, slot: usize) -> Option<PadState> {
            if slot == 0 {
                let mode = super::playstation::mode();
                let xinput = self.xinput_seen.iter().any(|&seen| seen);
                self.ps_pads = if mode == super::playstation::Mode::Off
                    || mode == super::playstation::Mode::Auto && xinput
                {
                    Vec::new()
                } else {
                    super::playstation::pads()
                };
            }
            let empty_before = (0..slot).filter(|&i| !self.xinput_seen[i]).count();
            let found = self.ps_pads.get(empty_before).copied();
            self.ps_slots[slot] = found.map(|(id, _)| id);
            found.map(|(_, pad)| pad)
        }

        fn set_mouse_locked(&mut self, locked: bool, hwnd: Option<HWND>) {
            if self.mouse_locked == locked {
                return;
            }
            self.mouse_locked = locked;
            CURSOR_LOCKED.store(locked, Ordering::Release);
            if let Some(hwnd) = hwnd {
                // Prompt the window's UI thread to run WM_SETCURSOR right away
                // so the cursor hides/reappears the instant `~`/`Esc`/`P`
                // is pressed, even before moving the mouse.
                let lparam = (HTCLIENT as isize) | ((WM_MOUSEMOVE as isize) << 16);
                // SAFETY: asynchronous post to our own process's foreground window.
                unsafe {
                    let _ = PostMessageW(hwnd, WM_SETCURSOR, hwnd as usize, lparam);
                }
            }
        }

        fn reset_look(&mut self) {
            self.mouse_look.reset();
            self.direct_look.reset();
        }

        fn disarm_mouse(&mut self, hwnd: Option<HWND>, reason: &'static str) {
            if self.mouse_locked {
                self.set_mouse_locked(false, hwnd);
                tracing::info!(reason, "mouse look unlocked");
            }
            self.just_locked = false;
            self.reset_look();
            self.mouse_last_poll = None;
            self.toggle_was_down = false;
            self.f6_was_down = false;
            self.mouse_buttons.reset();
        }
    }

    impl Source for Host {
        fn sticks(&mut self) -> PadState {
            scripted_sticks()
        }

        fn connected_only(&mut self, only: bool) {
            self.connected_only = only;
        }

        fn pad(&mut self, slot: usize) -> Option<PadState> {
            if self.empty_until[slot].is_some_and(|until| self.connected_only || Instant::now() < until) {
                return self.playstation(slot);
            }
            let mut state = XINPUT_STATE::default();
            // SAFETY: room for the state.
            if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
                self.empty_until[slot] = Some(Instant::now() + EMPTY_SLOT_RECHECK);
                self.xinput_seen[slot] = false;
                return self.playstation(slot);
            }
            self.empty_until[slot] = None;
            self.xinput_seen[slot] = true;
            if slot == 0 {
                // Refreshes the PlayStation pads for the other slots.
                let _ = self.playstation(slot);
            }
            self.ps_slots[slot] = None;
            #[allow(unused_mut)]
            let mut pad = convert(&state.Gamepad);
            // The scripted keys (`MUD_KEYS`) also press the first
            // pad's buttons, by the stand-in pad's table: with a real pad
            // connected the stand-in is not there, and a title that listens
            // to the pad (the title's start screen) saw nothing.
            if slot == 0 {
                for vk in scripted() {
                    if let Some(&(_, button)) = super::FALLBACK_BUTTONS.iter().find(|(key, _)| *key == vk) {
                        pad.buttons |= button;
                    }
                }
            }
            Some(pad)
        }

        fn keys(&mut self) -> Vec<KeyState> {
            let mut down = scripted();
            if focused() {
                // Left/right modifier keys only, as devices report them; no
                // mouse buttons (below 0x08).
                let held: Vec<u8> = (0x08..=0xFE_u8)
                    .filter(|vk| !(0x10..=0x12).contains(vk) && !down.contains(vk))
                    // SAFETY: plain queries.
                    .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                    .collect();
                down.extend(held);
            }
            down.into_iter()
                .map(|vk| KeyState {
                    // SAFETY: plain query.
                    scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
                    virtual_key: vk,
                    // shortcut: no characters (code point 0);
                    // the title reads scan codes and virtual keys only.
                    ..Default::default()
                })
                .collect()
        }

        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            // A PlayStation pad's motors (`playstation`).
            if let Some(id) = self.ps_slots[slot] {
                super::playstation::rumble(id, low, high);
                return;
            }
            let speeds = XINPUT_VIBRATION {
                wLeftMotorSpeed: low,
                wRightMotorSpeed: high,
            };
            // SAFETY: a valid vibration; an empty slot just fails.
            unsafe { XInputSetState(slot as u32, &speeds) };
        }

        fn player(&mut self) -> PlayerState {
            #[cfg(target_arch = "x86_64")]
            {
                super::player_state::read()
            }
            #[cfg(not(target_arch = "x86_64"))]
            {
                PlayerState::Unknown("not on this architecture")
            }
        }

        fn mouse(&mut self, active: bool) -> MouseState {
            // F6 is the mouse's where the PC-style keys are on (2026-12-11,
            // larp's F6): the lighting stand-in's F6 gives way then.
            mudskipper_gpu::set_f6_mouse_key(pc_kbm());
            if !pc_kbm() || !active {
                self.disarm_mouse(foreground_window(), "stand-in inactive");
                return MouseState::default();
            }
            let Some(hwnd) = foreground_window() else {
                self.disarm_mouse(None, "focus lost");
                return MouseState::default();
            };

            let key_down = |vk: i32| {
                // SAFETY: plain async key state query.
                unsafe { GetAsyncKeyState(vk) < 0 }
            };

            // Toggle mouse-look lock with VK_OEM_3 (0xC0, `` ` `` / `~` on US
            // layouts) alone: F2 also started the recording, so one press did
            // both (master plan UI-0 and its decision UI-D5, 2026-12-07).
            let toggle_down = key_down(0xC0);
            // F6 alone frees or locks the mouse too (2026-12-11, the user's
            // request to bring larp's keys to the Mudskipper AMD build: larp's
            // F6 does; not with Shift, Ctrl or Alt, and not while the F1 menu
            // has the keys).
            let f6_down = key_down(0x75);
            let f6 = f6_toggles(
                f6_down,
                self.f6_was_down,
                [key_down(0x10), key_down(0x11), key_down(0x12)],
                mudskipper_gpu::overlay::captured(),
            );
            self.f6_was_down = f6_down;
            if (toggle_down && !self.toggle_was_down) || f6 {
                let next = !self.mouse_locked;
                self.set_mouse_locked(next, Some(hwnd));
                self.just_locked = next;
                self.reset_look();
                tracing::info!(locked = next, key = if f6 { "F6" } else { "`" }, "mouse look toggled");
            }
            self.toggle_was_down = toggle_down;

            // The world map with its mouse (`crate::mapmouse`,
            // MUD_MAP_MOUSE): the cursor is let go and the map takes the
            // mouse's messages; mouse look comes back when the map closes.
            if crate::mapmouse::is_map_active() {
                if self.mouse_locked {
                    self.set_mouse_locked(false, Some(hwnd));
                    self.reset_look();
                    self.map_released = true;
                    tracing::info!("mouse look unlocked (the world map is open)");
                }
                self.mouse_buttons.reset();
                return MouseState::default();
            }
            if std::mem::take(&mut self.map_released) && !self.mouse_locked {
                self.set_mouse_locked(true, Some(hwnd));
                self.just_locked = true;
                self.reset_look();
                self.mouse_buttons.reset();
                tracing::info!("mouse look locked again (the world map closed)");
            }

            // Esc (0x1B) or P opens the pause menu and frees the mouse so the
            // user is never trapped in mouse-look mode.
            if self.mouse_locked && (key_down(0x1B) || key_down(i32::from(b'P'))) {
                self.set_mouse_locked(false, Some(hwnd));
                self.just_locked = false;
                self.reset_look();
                tracing::info!("mouse look unlocked (menu key)");
            }

            let Some((c_left, c_top, c_right, c_bottom)) = client_rect_screen(hwnd) else {
                self.disarm_mouse(Some(hwnd), "client unavailable");
                return MouseState::default();
            };
            let mut pos = POINT::default();
            // SAFETY: valid pointer to our initialized POINT.
            if unsafe { GetCursorPos(&mut pos) } == 0 {
                self.disarm_mouse(Some(hwnd), "cursor query failed");
                return MouseState::default();
            }

            let in_client =
                (c_left..c_right).contains(&pos.x) && (c_top..c_bottom).contains(&pos.y);
            // A left click inside the window locks mouse look
            // (`MUD_MOUSE_CLICK_LOCK`); that click does not shoot: the
            // buttons start over, a held one counts once pressed again.
            let lmb_down = key_down(0x01);
            if click_locks(mouse_click_lock(), self.mouse_locked, lmb_down, self.lmb_was_down, in_client) {
                self.set_mouse_locked(true, Some(hwnd));
                self.just_locked = true;
                self.reset_look();
                self.mouse_buttons.reset();
                tracing::info!("mouse look locked (a click in the window)");
            }
            self.lmb_was_down = lmb_down;

            let now = Instant::now();
            let dt = self
                .mouse_last_poll
                .replace(now)
                .map_or(POLL, |prev| now.saturating_duration_since(prev));

            let mut moved = (0, 0);
            let (right_x, right_y) = if self.mouse_locked {
                let cx = c_left + (c_right - c_left) / 2;
                let cy = c_top + (c_bottom - c_top) / 2;
                let (dx, dy) = if self.just_locked {
                    self.just_locked = false;
                    if let Some(anchor) = recenter_cursor(cx, cy) {
                        self.anchor = anchor;
                    } else {
                        self.set_mouse_locked(false, Some(hwnd));
                        self.reset_look();
                        tracing::warn!("mouse look unlocked (cursor warp failed)");
                    }
                    (0, 0)
                } else {
                    let dx = pos.x - self.anchor.0;
                    let dy = pos.y - self.anchor.1;
                    if dx != 0 || dy != 0 {
                        if let Some(anchor) = recenter_cursor(cx, cy) {
                            self.anchor = anchor;
                            (dx, dy)
                        } else {
                            self.set_mouse_locked(false, Some(hwnd));
                            self.reset_look();
                            tracing::warn!("mouse look unlocked (cursor warp failed)");
                            (0, 0)
                        }
                    } else {
                        (0, 0)
                    }
                };
                // (`MUD_DPI_AWARE`: in the desktop's scaled units, as the
                // mouse look was tuned; unchanged without it.)
                let (dx, dy) = dpi_scaled(&mut self.dpi_rest, (dx, dy), mudskipper_gpu::window_mode::unscale(hwnd as isize));
                if self.mouse_locked {
                    moved = (dx, dy);
                    // F8's auto holds the vehicle camera while the mouse
                    // turns it (2026-12-11, larp's `note_mouse_motion`).
                    if dx != 0 || dy != 0 {
                        mudskipper_gpu::vehicle_camera_mouse_moved();
                    }
                }
                if !self.mouse_locked {
                    (0.0, 0.0)
                } else if mouse_smooth() {
                    self.mouse_look.step(dx, dy, dt, mouse_sens(), mouse_invert_y())
                } else {
                    let reads = PAD_READS.load(Ordering::Relaxed);
                    self.direct_look.step(dx, dy, dt, reads, crate::frames_begun(), mouse_tune())
                }
            } else {
                self.reset_look();
                (0.0, 0.0)
            };
            // The 1:1 camera (`crate::mousehook`, MUD_MOUSE_RAW) turns the
            // view itself while the title asks for it: not the stick too.
            let (right_x, right_y) =
                if crate::mousehook::camera_live() { (0.0, 0.0) } else { (right_x, right_y) };

            // What each button does depends on where the player is
            // (`StandIn`'s tables, `mouse_on_foot`).
            let buttons = self.mouse_buttons.update(
                [lmb_down, key_down(0x02), key_down(0x04)],
                self.mouse_locked || in_client,
            );
            MouseState {
                right_x,
                right_y,
                buttons,
                moved,
            }
        }
    }

    /// Debugging aid: `MUD_KEYS=<seconds>:<key>,...` holds each key for
    /// 0.2 s that long after input starts (`<from>-<to>:<key>`: all that
    /// time), with or without focus; sticks too ([`super::parse_keys`]). A
    /// key goes through the stand-in pad's table (to buttons, and on foot
    /// `W`/`A`/`S`/`D` to the left stick); a stick is pushed on the first pad
    /// and the stand-in whatever the table says ([`scripted_sticks`]). In
    /// every build since 2026-12-09 (test runs through the launcher with
    /// nobody at the keyboard press the start screen's A with `Enter`, and
    /// since 2026-12-10 walk or turn the camera); nothing when unset.
    fn script() -> &'static (Instant, Vec<(Duration, Duration, super::Press)>) {
        static SCRIPT: LazyLock<(Instant, Vec<(Duration, Duration, super::Press)>)> =
            LazyLock::new(|| (Instant::now(), super::parse_keys(&std::env::var("MUD_KEYS").unwrap_or_default())));
        &SCRIPT
    }

    /// The scripted keys held now ([`script`]).
    fn scripted() -> Vec<u8> {
        let (start, script) = script();
        super::keys_at(script, start.elapsed())
    }

    /// The scripted sticks pushed now ([`script`]); with `MUD_AUTO_STEER=1`,
    /// while they hold the left stick up, the right stick turned by the
    /// steering (`mudskipper_gpu::steer`: away from what is near ahead,
    /// or out of being stuck).
    fn scripted_sticks() -> PadState {
        let (start, script) = script();
        let mut sticks = super::sticks_at(script, start.elapsed());
        if mudskipper_gpu::steer::on() {
            // (`MUD_AUTO_STEER_DRIVE=1`: driving while the script holds the
            // accelerator, the right trigger or W in a vehicle; the turn is
            // the left stick's, the wheel, not the camera's.)
            let wants_to_drive = mudskipper_gpu::steer::driving() && (sticks.right_trigger > 0.5 || scripted().contains(&b'W'));
            // (Not in a vehicle yet, 2026-12-12, the user's: the character
            // wandered off before getting in. The accelerator and the wheel
            // wait, and Y is pressed for 0.3 s every 3 s: the game walks the
            // player to the nearest vehicle and gets in; none once in, where
            // Y would get out again.)
            if wants_to_drive && !super::player_in_vehicle() {
                sticks.right_trigger = 0.0;
                sticks.left_x = 0.0;
                sticks.left_y = 0.0;
                if start.elapsed().as_millis() % 3000 < 300 {
                    sticks.buttons |= super::Y;
                }
                mudskipper_gpu::steer::walking(false);
                return sticks;
            }
            let driving = wants_to_drive;
            let walking = sticks.left_y > 0.5 || driving;
            mudskipper_gpu::steer::walking(walking);
            // (The pace by the room ahead, `mudskipper_gpu::steer::throttle`:
            // the accelerator eased off and the brake on as something nears,
            // on foot the stick.)
            if driving {
                sticks.left_x = (sticks.left_x + mudskipper_gpu::steer::turn()).clamp(-1.0, 1.0);
                sticks.right_trigger = sticks.right_trigger.min(mudskipper_gpu::steer::throttle());
                sticks.left_trigger = sticks.left_trigger.max(mudskipper_gpu::steer::brake());
            } else if walking {
                sticks.right_x = (sticks.right_x + mudskipper_gpu::steer::turn()).clamp(-1.0, 1.0);
                sticks.left_y *= 0.4 + 0.6 * mudskipper_gpu::steer::throttle();
            }
        }
        sticks
    }

    /// The foreground window if it belongs to our process.
    fn foreground_window() -> Option<HWND> {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            GetWindowThreadProcessId(hwnd, &mut process);
            (process == GetCurrentProcessId()).then_some(hwnd)
        }
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused() -> bool {
        foreground_window().is_some()
    }

    /// Recenters the cursor at `(cx, cy)` and reads back its actual screen
    /// position so fractional DPI scaling never introduces phantom drift.
    /// Returns `None` if either Win32 call fails.
    fn recenter_cursor(cx: i32, cy: i32) -> Option<(i32, i32)> {
        // SAFETY: recenters the cursor inside our own foreground window.
        if unsafe { SetCursorPos(cx, cy) } == 0 {
            return None;
        }
        let mut settled = POINT::default();
        // SAFETY: valid pointer to our initialized POINT.
        if unsafe { GetCursorPos(&mut settled) } == 0 {
            return None;
        }
        Some((settled.x, settled.y))
    }

    /// Client area in screen coordinates directly from Win32 `GetWindowInfo`.
    fn client_rect_screen(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: valid initialized WINDOWINFO with cbSize set.
        if unsafe { GetWindowInfo(hwnd, &mut info) } == 0 {
            return None;
        }
        let rc = info.rcClient;
        if rc.right - rc.left < 64 || rc.bottom - rc.top < 64 {
            return None;
        }
        Some((rc.left, rc.top, rc.right, rc.bottom))
    }

    #[test]
    fn host_pads_convert_to_console_pads() {
        let pad = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START | XINPUT_GAMEPAD_DPAD_LEFT,
            bLeftTrigger: 255,
            sThumbLX: -32768,
            sThumbLY: 32767,
            ..Default::default()
        };
        let state = convert(&pad);
        assert_eq!(state.buttons, A | MENU | LEFT);
        assert_eq!(
            (
                state.left_trigger,
                state.left_x,
                state.left_y,
                state.right_x
            ),
            (1.0, -1.0, 1.0, 0.0)
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    use crate::HleResolver;
    use crate::HostPolicy;
    use mudskipper_loader::Provenance;
    use mudskipper_pe::ImportSymbol;

    /// The interface tables are as long as the header's: input 22 (to
    /// 0xa8), device 22 (to 0xa8), reading 25 (to 0xc0).
    #[test]
    fn tables_are_the_headers_length() {
        assert_eq!(INPUT.0.len() * 8, 0xb0);
        assert_eq!(DEVICE.0.len() * 8, 0xb0);
        let device: extern "system" fn(*const c_void) -> HRESULT =
            // SAFETY: the slot holds a method of that shape.
            unsafe { std::mem::transmute(DEVICE.0[0xa8 / 8]) };
        assert_eq!(device(std::ptr::null()), E_NOTIMPL);
    }

    /// `MUD_KEYS`: keys pressed for 0.2 s or held over a span, sticks pushed
    /// all the way or in part, any case; what says nothing known is left out.
    #[test]
    fn scripted_pad_buttons_are_pressed_for_their_time() {
        let script = parse_keys("120+0.3:PadMenu,123:padA,126-126.2:PadB,129:PadStart,130:PadNothing,131+x:PadB");
        let s = Duration::from_secs_f64;
        assert_eq!(
            script,
            [
                (s(120.0), s(120.3), Press::Button(MENU)),
                (s(123.0), s(123.2), Press::Button(A)),
                (s(126.0), s(126.2), Press::Button(B)),
                (s(129.0), s(129.2), Press::Button(MENU)),
            ]
        );
        assert_eq!(sticks_at(&script, s(120.25)), PadState { buttons: MENU, ..Default::default() });
        assert_eq!(sticks_at(&script, s(120.35)), PadState::default());
        assert_eq!(sticks_at(&script, s(126.1)), PadState { buttons: B, ..Default::default() });
        // No key from a pad button: the keys' table is not asked.
        assert!(keys_at(&script, s(123.1)).is_empty());
        // With a stick at once, both.
        let both = parse_keys("0-1:LeftStickUp,0+1:PadRB");
        assert_eq!(sticks_at(&both, s(0.5)), PadState { left_y: 1.0, buttons: RIGHT_SHOULDER, ..Default::default() });
    }

    #[test]
    fn scripted_triggers_press_the_pads_triggers() {
        let script = parse_keys("10-20:PadRT,15-20:PadLT*0.5,30-40:padrt*0.25");
        assert_eq!(script.len(), 3);
        let at = |s: f64| sticks_at(&script, Duration::from_secs_f64(s));
        assert_eq!((at(12.0).right_trigger, at(12.0).left_trigger), (1.0, 0.0));
        assert_eq!((at(16.0).right_trigger, at(16.0).left_trigger), (1.0, 0.5));
        assert_eq!(at(35.0).right_trigger, 0.25);
        assert_eq!(at(25.0), PadState::default());
        // No key: the keys' table is not asked.
        assert!(keys_at(&script, Duration::from_secs(12)).is_empty());
    }

    #[test]
    fn scripted_keys_hold_keys_and_push_sticks() {
        let script = parse_keys("10:Enter, 30-90:LeftStickUp,40-45:rightstickright*0.5,50-60:W,61:Nothing,70-71:LeftStickUp*2");
        let s = Duration::from_secs_f64;
        assert_eq!(
            script,
            [
                (s(10.0), s(10.2), Press::Key(0x0D)),
                (s(30.0), s(90.0), Press::Stick { right: false, x: 0.0, y: 1.0 }),
                (s(40.0), s(45.0), Press::Stick { right: true, x: 0.5, y: 0.0 }),
                (s(50.0), s(60.0), Press::Key(b'W')),
            ]
        );
        // Enter for its 0.2 s; W held over its span; no key from a stick.
        assert_eq!(keys_at(&script, s(10.1)), [0x0D]);
        assert!(keys_at(&script, s(10.3)).is_empty());
        assert_eq!(keys_at(&script, s(55.0)), [b'W']);
        assert!(keys_at(&script, s(35.0)).is_empty());
        // The left stick up over its minute, the camera turning at half speed
        // for five seconds of it; at rest after.
        assert_eq!(sticks_at(&script, s(35.0)), PadState { left_y: 1.0, ..Default::default() });
        assert_eq!(sticks_at(&script, s(42.0)), PadState { left_y: 1.0, right_x: 0.5, ..Default::default() });
        assert_eq!(sticks_at(&script, s(90.0)), PadState::default());
        // Two pushes of one stick add up, within -1 and 1.
        let both = parse_keys("0-1:LeftStickUp,0-1:LeftStickRight,0-1:LeftStickRight");
        assert_eq!(sticks_at(&both, s(0.5)), PadState { left_x: 1.0, left_y: 1.0, ..Default::default() });
    }

    /// The scripted sticks push the stand-in pad, and the first pad when one
    /// is there, whatever the keys' table says; the other pads are left alone.
    #[test]
    fn scripted_sticks_push_the_stand_in_and_the_first_pad() {
        let (hub, host) = fake();
        host.lock().unwrap().sticks = PadState { left_y: 1.0, right_x: -0.5, ..Default::default() };
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(r), PadState { left_y: 1.0, right_x: -0.5, ..Default::default() });
        release(r);
        let real = PadState { buttons: A, left_x: 0.25, ..Default::default() };
        host.lock().unwrap().pads[0] = Some(real);
        host.lock().unwrap().pads[1] = Some(real);
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, 0).unwrap();
        assert_eq!(pad(r), PadState { buttons: A, left_x: 0.25, left_y: 1.0, right_x: -0.5, ..Default::default() });
        release(r);
        let r = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(r), real);
        release(r);
    }

    #[derive(Default)]
    struct FakeHost {
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        mouse: MouseState,
        mouse_active_log: Vec<bool>,
        player: PlayerState,
        rumble: Vec<(usize, u16, u16)>,
        sticks: PadState,
    }

    struct Fake(Arc<Mutex<FakeHost>>);

    impl Source for Fake {
        fn sticks(&mut self) -> PadState {
            self.0.lock().unwrap().sticks
        }
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            self.0.lock().unwrap().pads[slot]
        }
        fn keys(&mut self) -> Vec<KeyState> {
            self.0.lock().unwrap().keys.clone()
        }
        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            self.0.lock().unwrap().rumble.push((slot, low, high));
        }
        fn mouse(&mut self, active: bool) -> MouseState {
            let mut host = self.0.lock().unwrap();
            host.mouse_active_log.push(active);
            if active {
                host.mouse
            } else {
                MouseState::default()
            }
        }
        fn player(&mut self) -> PlayerState {
            self.0.lock().unwrap().player
        }
    }

    fn fake() -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        fake_with(false)
    }

    /// A hub over a fake host, the keyboard as `FALLBACK_BUTTONS` (whatever
    /// `MUD_KBM_PC` says where the tests run).
    fn fake_with(one_pad: bool) -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        fake_mapped(one_pad, StandIn::new(Mapping::Plain, Ramp::DEFAULT))
    }

    fn fake_mapped(one_pad: bool, stand_in: StandIn) -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        let host = Arc::new(Mutex::new(FakeHost::default()));
        let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), one_pad, stand_in, false);
        hub.poll();
        (hub, host)
    }

    fn key(virtual_key: u8) -> KeyState {
        KeyState {
            scan_code: u32::from(virtual_key) + 0x100,
            virtual_key,
            ..Default::default()
        }
    }

    fn slot<F: Copy, T>(object: *const T, offset: usize) -> F {
        // SAFETY: our objects start with their table, which has the slot.
        let f = unsafe { *(*(object as *const *const *const ())).add(offset / 8) };
        // SAFETY: the caller names the slot's signature.
        unsafe { std::mem::transmute_copy(&f) }
    }

    /// Device callbacks seen: device index, current and previous status.
    type Log = Mutex<Vec<(usize, u32, u32)>>;

    extern "system" fn record(
        _token: u64,
        context: *mut c_void,
        device: *const Device,
        _timestamp: u64,
        current: u32,
        previous: u32,
    ) {
        // SAFETY: the test passes its log and one of the hub's devices.
        let (log, index) = unsafe { (&*(context as *const Log), (*device).index) };
        log.lock().unwrap().push((index, current, previous));
    }

    fn register(hub: &Hub, kind: u32, enumeration: u32, log: &Log) -> u64 {
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let mut token = 0;
        let context = log as *const Log as *mut c_void;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let hr = register(
            &hub.object,
            std::ptr::null(),
            kind,
            1,
            enumeration,
            context,
            Some(record),
            &mut token,
        );
        assert_eq!(hr, S_OK);
        assert_ne!(token, 0);
        token
    }

    fn result(hr: HRESULT, out: *const c_void) -> Result<*const Reading, HRESULT> {
        if hr == S_OK {
            Ok(out.cast())
        } else {
            assert!(out.is_null());
            Err(hr)
        }
    }

    fn current(hub: &Hub, kind: u32, device: usize) -> Result<*const Reading, HRESULT> {
        type Current = extern "system" fn(This, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let hr = slot::<Current, _>(&hub.object, 0x20)(
            &hub.object,
            kind,
            &hub.devices[device],
            &mut out,
        );
        result(hr, out)
    }

    fn walk(hub: &Hub, offset: usize, from: *const Reading) -> Result<*const Reading, HRESULT> {
        type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let device = reading(from).device;
        let hr =
            slot::<Walk, _>(&hub.object, offset)(&hub.object, from, GAMEPAD_KIND, device, &mut out);
        result(hr, out)
    }

    fn pad(reading: *const Reading) -> PadState {
        let mut state = PadState::default();
        let get =
            slot::<extern "system" fn(*const Reading, *mut PadState) -> bool, _>(reading, 0xb0);
        assert!(get(reading, &mut state));
        state
    }

    fn stamp(reading: *const Reading) -> (u64, u64) {
        let time = slot::<extern "system" fn(*const Reading) -> u64, _>(reading, 0x28);
        let sequence = slot::<extern "system" fn(*const Reading, u32) -> u64, _>(reading, 0x20);
        (time(reading), sequence(reading, GAMEPAD_KIND))
    }

    fn release(reading: *const Reading) {
        slot::<extern "system" fn(*const Reading) -> u32, _>(reading, 0x10)(reading);
    }

    #[test]
    fn ordinal_one_resolves_to_create() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("GameInput.dll", &ImportSymbol::Ordinal(1)),
            Some(Provenance::Hle)
        );
        assert_eq!(r.classify("GameInput.dll", &ImportSymbol::Ordinal(2)), None);
    }

    #[test]
    fn pads_connect_report_and_disconnect() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        // Blocking enumeration ran before registration returned: with no
        // host pad the keyboard's stand-in is the only one.
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            left_x: 0.5,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[1..],
            [(1, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
        );

        let first = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(first).buttons, A);
        assert_eq!(pad(first).left_x, 0.5);
        // No change, no new reading.
        hub.poll();
        let again = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(again, first);
        release(again);

        std::thread::sleep(Duration::from_millis(2));
        host.lock().unwrap().pads[1].as_mut().unwrap().buttons = B;
        hub.poll();
        let second = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(second).buttons, B);
        let (t1, s1) = stamp(first);
        let (t2, s2) = stamp(second);
        assert!(t2 > t1 && s2 == s1 + 1);
        assert!(t2 <= now());

        // The title's edge check: previous of current, and back again.
        assert_eq!(walk(hub, 0x30, second), Ok(first));
        assert_eq!(walk(hub, 0x28, first), Ok(second));
        assert_eq!(walk(hub, 0x28, second), Err(READING_NOT_FOUND));
        assert_eq!(walk(hub, 0x30, first), Err(READING_NOT_FOUND));
        for r in [first, first, second, second] {
            release(r);
        }

        host.lock().unwrap().pads[1] = None;
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[3..],
            [(1, 0, STATUS_CONNECTED), (FALLBACK, STATUS_CONNECTED, 0)]
        );
        assert_eq!(current(hub, GAMEPAD_KIND, 1), Err(DEVICE_DISCONNECTED));
        // The stand-in is back, at rest.
        let rest = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(rest), PadState::default());
        release(rest);
    }

    #[test]
    fn keys_feed_the_keyboard_and_the_stand_in_pad() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, KEYBOARD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(KEYBOARD, STATUS_CONNECTED, 0)]);

        let keys = vec![key(b'W'), key(0x0D), key(b'L'), key(b'C')];
        host.lock().unwrap().keys = keys.clone();
        hub.poll();
        let r = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
        let count = slot::<extern "system" fn(*const Reading) -> u32, _>(r, 0x70);
        let state =
            slot::<extern "system" fn(*const Reading, u32, *mut KeyState) -> u32, _>(r, 0x78);
        assert_eq!(count(r), 4);
        let mut got = [KeyState::default(); 8];
        assert_eq!(state(r, 8, got.as_mut_ptr()), 4);
        assert_eq!(got[..4], keys[..]);
        release(r);

        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(
            pad(r),
            PadState {
                buttons: A,
                left_y: 1.0,
                right_x: 1.0,
                right_trigger: 1.0,
                ..Default::default()
            }
        );
        release(r);
        // A keyboard reading is no gamepad reading.
        assert_eq!(current(hub, GAMEPAD_KIND, KEYBOARD), Err(READING_NOT_FOUND));
    }

    #[test]
    fn a_host_pad_feeds_the_one_pad_which_never_goes() {
        let (hub, host) = fake_with(true);
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);
        let pad = |hub: &Hub| match &hub.state().slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(p) => *p,
            Value::Keys(_) | Value::Mouse(_) => unreachable!(),
        };
        host.lock().unwrap().keys = vec![key(b'D')];
        hub.poll();
        assert_eq!(pad(hub).left_x, 1.0);
        // A pad is switched on, in any slot: its input arrives, beside the
        // keyboard's, and no device comes or goes.
        host.lock().unwrap().pads[2] = Some(PadState { buttons: A, left_y: -0.5, ..Default::default() });
        hub.poll();
        let p = pad(hub);
        assert_eq!((p.buttons, p.left_x, p.left_y), (A, 1.0, -0.5));
        let device: *const Device = &hub.devices[FALLBACK];
        set_rumble(device, &[1.0, 0.0, 0.0, 0.0]);
        assert_eq!(host.lock().unwrap().rumble, [(2, u16::MAX, 0)]);
        // And off again.
        host.lock().unwrap().pads[2] = None;
        host.lock().unwrap().keys.clear();
        hub.poll();
        assert_eq!(pad(hub), PadState::default());
        assert_eq!(log.lock().unwrap().len(), 1);
        assert!(!hub.state().slots[2].connected);
    }

    #[test]
    fn async_enumeration_waits_for_the_poll_and_unregistering_stops_callbacks() {
        let (hub, host) = fake();
        let log = Log::default();
        let token = register(hub, GAMEPAD_KIND, ASYNC_ENUMERATION, &log);
        assert!(log.lock().unwrap().is_empty());
        hub.poll();
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(unregister(&hub.object, token, 5000));
        host.lock().unwrap().pads[0] = Some(PadState::default());
        hub.poll();
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn unregistering_waits_for_a_running_callback() {
        use std::sync::atomic::AtomicBool;
        static INSIDE: AtomicBool = AtomicBool::new(false);
        static LEAVE: AtomicBool = AtomicBool::new(false);
        static FROM_INSIDE: AtomicU32 = AtomicU32::new(0);
        extern "system" fn slow(
            token: u64,
            context: *mut c_void,
            _: *const Device,
            _: u64,
            _: u32,
            _: u32,
        ) {
            // From inside its own callback, unregistering fails at once.
            let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(context, 0x68);
            if !unregister(context.cast(), token, 0) {
                FROM_INSIDE.fetch_add(1, Ordering::SeqCst);
            }
            INSIDE.store(true, Ordering::SeqCst);
            while !LEAVE.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let (hub, host) = fake();
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let mut token = 0;
        let context = (&raw const hub.object).cast_mut().cast();
        assert_eq!(
            register(&hub.object, std::ptr::null(), GAMEPAD_KIND, 1, 0, context, Some(slow), &mut token),
            S_OK
        );
        host.lock().unwrap().pads[1] = Some(PadState::default());
        let poller = std::thread::spawn(|| hub.poll());
        while !INSIDE.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(!unregister(&hub.object, token, 5000), "times out while it runs");
        let leave = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            LEAVE.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        assert!(unregister(&hub.object, token, u64::MAX), "waits for it");
        assert!(start.elapsed() >= Duration::from_millis(40));
        assert_eq!(FROM_INSIDE.load(Ordering::SeqCst), 1);
        poller.join().unwrap();
        leave.join().unwrap();
    }

    #[test]
    fn devices_are_found_by_id_and_rumble_reaches_the_host() {
        let (hub, host) = fake();
        host.lock().unwrap().pads[2] = Some(PadState::default());
        hub.poll();
        let device = &hub.devices[2] as *const Device;
        let info = slot::<extern "system" fn(*const Device) -> *const u8, _>(device, 0x18);
        // SAFETY: the info has the id at +0x20.
        let id = unsafe { *(info(device).add(0x20) as *const [u8; 32]) };
        assert_ne!(id, [0; 32]);

        type Find = extern "system" fn(This, *const [u8; 32], Out) -> HRESULT;
        let find = slot::<Find, _>(&hub.object, 0x80);
        let mut out = std::ptr::null();
        assert_eq!(find(&hub.object, &id, &mut out), S_OK);
        assert_eq!(out, device.cast());
        assert_eq!(find(&hub.object, &[1; 32], &mut out), DEVICE_NOT_FOUND);
        assert!(out.is_null());

        type Rumble = extern "system" fn(*const Device, *const [f32; 4]);
        let rumble = slot::<Rumble, _>(device, 0x50);
        rumble(device, &[0.5, 1.0, 1.0, 1.0]);
        rumble(&hub.devices[FALLBACK], &[1.0; 4]);
        rumble(device, std::ptr::null());
        assert_eq!(host.lock().unwrap().rumble, [(2, 32767, 65535), (2, 0, 0)]);
    }

    #[test]
    fn pc_kbm_maps_pc_style_keys_and_smooths_mouse_look() {
        let keys = vec![
            key(b'W'),
            key(0xA0), // Left Shift -> A (Sprint)
            key(0x20), // Space -> X (Jump)
            key(b'R'), // R -> B (Reload)
            key(b'F'), // F -> Y (Enter/Exit vehicle)
            key(0x09), // Tab -> LB (Weapon wheel)
            key(b'Q'), // Q -> RB (Cover)
            key(0xA2), // Left Ctrl -> L3 (Crouch)
            key(b'C'), // C -> R3 (Look behind), not RT
            key(b'E'), // E -> D-pad Right (Interact)
            key(b'Z'), // Z -> D-pad Down (Minimap), not LT
            key(b'V'), // V -> View (Camera)
            key(0x1B), // Esc -> Menu
        ];
        let mapped = fallback_for(&keys, true);
        assert_eq!(
            mapped.buttons,
            A | X
                | B
                | Y
                | LEFT_SHOULDER
                | RIGHT_SHOULDER
                | LEFT_STICK
                | RIGHT_STICK
                | RIGHT
                | DOWN
                | VIEW
                | MENU
        );
        assert_eq!(mapped.left_y, 1.0);
        assert_eq!(mapped.left_trigger, 0.0);
        assert_eq!(mapped.right_trigger, 0.0);

        // Mouse pad merges cleanly into the stand-in pad.
        let (hub, host) = fake_with(true);
        {
            let mut h = host.lock().unwrap();
            h.keys = vec![key(b'W')];
            h.mouse = MouseState {
                right_x: 0.75,
                right_y: -0.25,
                buttons: [true, true, true],
                ..Default::default()
            };
        }
        hub.poll();
        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        let got = pad(r);
        assert_eq!(got.buttons, RIGHT_STICK);
        assert_eq!(
            (
                got.left_y,
                got.left_trigger,
                got.right_trigger,
                got.right_x,
                got.right_y
            ),
            (1.0, 1.0, 1.0, 0.75, -0.25)
        );
        release(r);

        let mut look = MouseLook::default();
        let (rx, ry) = look.step(20, -10, POLL, 1.0, false);
        assert!(
            (0.3..=1.0).contains(&rx),
            "mouse right should push +right_x, got {rx}"
        );
        assert!(
            (0.15..=1.0).contains(&ry),
            "mouse up (-dy) should push +right_y, got {ry}"
        );
        // Inverted Y flips the vertical axis.
        look.reset();
        let (_, ry_inv) = look.step(0, -10, POLL, 1.0, true);
        assert!(ry_inv < -0.15, "invert_y should flip right_y, got {ry_inv}");
        // Decays back to zero when the mouse stops moving.
        for _ in 0..40 {
            look.step(0, 0, POLL, 1.0, false);
        }
        assert_eq!(look.step(0, 0, POLL, 1.0, false), (0.0, 0.0));
        // Low-sensitivity 1-pixel movement is not swallowed by the rest deadzone.
        let (fine_x, _) = look.step(1, 0, POLL, 0.3, false);
        assert!(
            fine_x > 0.0,
            "1px low-sens motion should stay non-zero, got {fine_x}"
        );

        // Strict boolean env parsing rejects "false", "0", " 0 ", and "".
        assert!(parse_env_flag("1"));
        assert!(parse_env_flag(" true "));
        assert!(parse_env_flag("YES"));
        assert!(!parse_env_flag("0"));
        assert!(!parse_env_flag(" 0 "));
        assert!(!parse_env_flag("false"));
        assert!(!parse_env_flag(""));

        // Dragging a held button from outside (chrome / another app) into the
        // client area must not fire triggers until released and pressed fresh.
        let mut buttons = MouseButtons::default();
        assert_eq!(buttons.update([true, false, false], true), [false; 3]);
        assert_eq!(buttons.update([true, false, false], true), [false; 3]);
        assert_eq!(buttons.update([false, false, false], true), [false; 3]);
        assert_eq!(buttons.update([true, false, false], false), [false; 3]);
        assert_eq!(buttons.update([true, false, false], true), [false; 3]);
        assert_eq!(buttons.update([false, false, false], true), [false; 3]);
        assert_eq!(
            buttons.update([true, false, true], true),
            [true, false, true]
        );
        assert_eq!(
            buttons.update([true, false, true], false),
            [true, false, true]
        );
        assert_eq!(buttons.update([false, false, false], false), [false; 3]);
    }

    #[test]
    fn physical_controller_takeover_disarms_mouse_pad_when_not_one_pad() {
        let (hub, host) = fake_with(false);
        host.lock().unwrap().pads[0] = Some(PadState {
            buttons: A,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(host.lock().unwrap().mouse_active_log.last(), Some(&false));

        host.lock().unwrap().pads[0] = None;
        hub.poll();
        assert_eq!(host.lock().unwrap().mouse_active_log.last(), Some(&true));
    }

    const IN_CAR: PlayerState = PlayerState::InVehicle { kind: Some(3) };
    const IN_PLANE: PlayerState = PlayerState::InVehicle { kind: Some(12) };
    const ON_BIKE: PlayerState = PlayerState::InVehicle { kind: Some(7) };
    const AT_ONCE: Ramp = Ramp { steer: 0.0, pedal: 0.0 };
    const NOTHING: [bool; 3] = [false; 3];
    const LMB: [bool; 3] = [true, false, false];

    fn held(vks: &[u8]) -> Vec<KeyState> {
        vks.iter().map(|&vk| key(vk)).collect()
    }

    /// The PC-style stand-in following the player, kinds 12 and 13 taken as
    /// aircraft and 7 as a bicycle.
    fn following(ramp: Ramp) -> StandIn {
        StandIn {
            kinds: VehicleKinds {
                aircraft: vec![12, 13],
                bicycle: vec![7],
            },
            ..StandIn::new(Mapping::Pc(ContextMode::Auto), ramp)
        }
    }

    /// Polls the PC-style stand-in `n` times, 8 ms apart, with the same
    /// player, keys and mouse buttons; the last pad.
    fn polls(s: &mut StandIn, n: u8, player: PlayerState, keys: &[u8], mouse: [bool; 3]) -> PadState {
        let Mapping::Pc(mode) = s.mapping else {
            unreachable!("the PC-style keys")
        };
        let keys = held(keys);
        let mouse = MouseState {
            buttons: mouse,
            ..Default::default()
        };
        (0..n).fold(PadState::default(), |_, _| s.step(mode, player, &keys, mouse, POLL))
    }

    /// No key is bound twice in a table (a table's lists together).
    #[test]
    fn each_key_does_one_thing_in_each_table() {
        for table in [&FOOT, &LAND, &AIRCRAFT, &BICYCLE] {
            let keys: Vec<u8> = table.keys.iter().copied().flatten().map(|&(vk, _)| vk).collect();
            for (i, vk) in keys.iter().enumerate() {
                assert!(!keys[i + 1..].contains(vk), "key {vk:#04x} twice");
            }
        }
    }

    /// On foot the game's own layout: W/A/S/D move, Space jumps (A), Shift
    /// runs (L3), Ctrl crouches (B), R melee (X), Q cover (RB), E and F
    /// interact (Y), Tab holsters (LB), C looks behind (R3); the left
    /// button shoots (RT), the right aims (LT); M the map (View), Esc pause
    /// (Menu), the arrows and Z the D-pad.
    #[test]
    fn on_foot_the_keys_are_the_games_on_foot_layout() {
        let mut s = following(AT_ONCE);
        let keys = [b'W', b'D', 0x20, 0xA0, 0xA2, b'R', b'Q', b'E', 0x09, b'C'];
        assert_eq!(
            polls(&mut s, 1, PlayerState::OnFoot, &keys, [true, true, false]),
            PadState {
                buttons: A | LEFT_STICK | B | X | RIGHT_SHOULDER | Y | LEFT_SHOULDER | RIGHT_STICK,
                left_trigger: 1.0,
                right_trigger: 1.0,
                left_x: 1.0,
                left_y: 1.0,
                ..Default::default()
            }
        );
        let pad = polls(&mut s, 1, PlayerState::OnFoot, &[b'M', 0x1B, 0x26, b'Z', 0x25, 0x27], NOTHING);
        assert_eq!(pad.buttons, VIEW | MENU | UP | DOWN | LEFT | RIGHT);
        assert_eq!(s.switches, 0);
    }

    /// Into a car: W/S the pedals (RT, LT), A/D turn, Space the handbrake
    /// (A), E the horn (L3), H the headlights (B), F exits (Y); the left
    /// button shoots (RB), the right does nothing. The keys switch once the
    /// game has said so for `SWITCH_POLLS` polls; out again, on foot.
    #[test]
    fn the_keys_follow_the_player_into_a_car_and_out() {
        let mut s = following(AT_ONCE);
        let walking = polls(&mut s, 1, PlayerState::OnFoot, b"W", LMB);
        assert_eq!(walking, PadState { left_y: 1.0, right_trigger: 1.0, ..Default::default() });

        polls(&mut s, SWITCH_POLLS - 1, IN_CAR, &[], NOTHING);
        assert_eq!(s.context, Context::OnFoot);
        polls(&mut s, 1, IN_CAR, &[], NOTHING);
        assert_eq!(s.context, Context::Land);
        let driving = polls(&mut s, 1, IN_CAR, &[b'W', b'D', 0x20, b'E'], [true, true, false]);
        assert_eq!(
            driving,
            PadState {
                buttons: A | LEFT_STICK | RIGHT_SHOULDER,
                right_trigger: 1.0,
                left_x: 1.0,
                ..Default::default()
            }
        );
        let braking = polls(&mut s, 1, IN_CAR, b"SAFH", NOTHING);
        assert_eq!(
            braking,
            PadState {
                buttons: Y | B,
                left_trigger: 1.0,
                left_x: -1.0,
                ..Default::default()
            }
        );

        polls(&mut s, SWITCH_POLLS, PlayerState::OnFoot, &[], NOTHING);
        assert_eq!(s.context, Context::OnFoot);
        let backing = polls(&mut s, 1, PlayerState::OnFoot, b"S", NOTHING);
        assert_eq!((backing.left_y, backing.left_trigger), (-1.0, 0.0));
        assert_eq!(s.switches, 2);
    }

    /// A vehicle's kind picks its table: aircraft yaw on A/D (X, B), W/S
    /// the throttle, the number pad the stick, G the undercarriage (L3);
    /// bicycles sprint on Shift (A) and bunnyhop on Space (B); a kind not
    /// listed (or not read) drives as a car.
    #[test]
    fn a_vehicles_kind_picks_the_aircraft_or_bicycle_keys() {
        let mut s = following(AT_ONCE);
        polls(&mut s, SWITCH_POLLS, IN_PLANE, &[], NOTHING);
        assert_eq!(s.context, Context::Aircraft);
        let climbing = polls(&mut s, 1, IN_PLANE, &[b'W', b'A', 0x68, 0x66, b'G'], LMB);
        assert_eq!(
            climbing,
            PadState {
                buttons: X | LEFT_STICK | RIGHT_SHOULDER,
                right_trigger: 1.0,
                left_x: 1.0,
                left_y: 1.0,
                ..Default::default()
            }
        );
        let sinking = polls(&mut s, 1, IN_PLANE, &[b'S', b'D', 0x65], NOTHING);
        assert_eq!(sinking, PadState { buttons: B, left_trigger: 1.0, left_y: -1.0, ..Default::default() });

        polls(&mut s, SWITCH_POLLS, ON_BIKE, &[], NOTHING);
        assert_eq!(s.context, Context::Bicycle);
        let riding = polls(&mut s, 1, ON_BIKE, &[b'W', 0xA0, 0x20, b'E'], NOTHING);
        assert_eq!(riding, PadState { buttons: A | B | LEFT_STICK, right_trigger: 1.0, ..Default::default() });

        polls(&mut s, SWITCH_POLLS, PlayerState::InVehicle { kind: None }, &[], NOTHING);
        assert_eq!(s.context, Context::Land);
        assert_eq!(s.switches, 3);

        assert_eq!(parse_kinds(Some("12, 13;7 x 300")), [12, 13, 7]);
        assert!(parse_kinds(None).is_empty());
    }

    /// What is held when the keys switch does nothing on the pad until let
    /// go: W held into the car does not drive off, the left button held
    /// does not shoot, S and F held out of it neither walk nor get back in.
    #[test]
    fn keys_held_over_a_switch_are_let_go_until_pressed_again() {
        let mut s = following(AT_ONCE);
        let walking = polls(&mut s, 1, PlayerState::OnFoot, b"WF", LMB);
        assert_eq!((walking.left_y, walking.buttons, walking.right_trigger), (1.0, Y, 1.0));
        let switched = polls(&mut s, SWITCH_POLLS, IN_CAR, b"WF", LMB);
        assert_eq!(s.context, Context::Land);
        assert_eq!(switched, PadState::default());
        // Still held: still nothing; what is pressed after the switch counts.
        let more = polls(&mut s, 3, IN_CAR, b"WFD", [true, false, true]);
        assert_eq!(more, PadState { buttons: RIGHT_STICK, left_x: 1.0, ..Default::default() });
        // Let go and pressed again.
        polls(&mut s, 1, IN_CAR, &[], NOTHING);
        let again = polls(&mut s, 1, IN_CAR, b"W", LMB);
        assert_eq!(again, PadState { buttons: RIGHT_SHOULDER, right_trigger: 1.0, ..Default::default() });

        let out = polls(&mut s, SWITCH_POLLS, PlayerState::OnFoot, b"SF", LMB);
        assert_eq!(s.context, Context::OnFoot);
        assert_eq!(out, PadState::default());
        let walking = polls(&mut s, 1, PlayerState::OnFoot, b"D", NOTHING);
        assert_eq!(walking, PadState { left_x: 1.0, ..Default::default() });
    }

    /// In a vehicle the keys ramp: A/D reach full lock in the steering time
    /// and come back 2.5 times as fast (through the middle when turning the
    /// other way), W/S reach full in the pedal time. On foot nothing ramps.
    #[test]
    fn keyboard_steering_and_pedals_ramp_in_a_vehicle() {
        let mut s = StandIn::new(Mapping::Pc(ContextMode::Always(Context::Land)), Ramp::DEFAULT);
        polls(&mut s, SWITCH_POLLS, PlayerState::NOT_READ, &[], NOTHING);
        assert_eq!(s.context, Context::Land);
        let first = polls(&mut s, 1, PlayerState::NOT_READ, b"DW", NOTHING);
        assert!((first.left_x - 0.008 / 0.25).abs() < 1e-5, "{}", first.left_x);
        assert!((first.right_trigger - 0.008 / 0.15).abs() < 1e-5, "{}", first.right_trigger);
        // 256 ms in all: full.
        let full = polls(&mut s, 31, PlayerState::NOT_READ, b"DW", NOTHING);
        assert_eq!((full.left_x, full.right_trigger), (1.0, 1.0));
        let turning = polls(&mut s, 1, PlayerState::NOT_READ, b"A", NOTHING);
        assert!((turning.left_x - (1.0 - 0.008 / 0.25 * STEER_BACK)).abs() < 1e-5, "{}", turning.left_x);
        assert!(turning.right_trigger < 1.0 - 0.008 / 0.15 * 2.0, "{}", turning.right_trigger);
        // Let go: at rest within 104 ms.
        let rest = polls(&mut s, 13, PlayerState::NOT_READ, &[], NOTHING);
        assert_eq!(rest, PadState::default());
        // The lean keys ramp as the steering does.
        let lean = polls(&mut s, 1, PlayerState::NOT_READ, &[0xA0], NOTHING);
        assert!((lean.left_y - 0.008 / 0.25).abs() < 1e-5, "{}", lean.left_y);

        let mut s = following(Ramp::DEFAULT);
        assert_eq!(polls(&mut s, 1, PlayerState::OnFoot, b"D", NOTHING).left_x, 1.0);
    }

    /// Not known (another build of the game, no player yet): the game's
    /// on-foot layout. `MUD_KBM_CONTEXT=0`: the mapping from before
    /// everywhere, unramped. A named context takes that table without
    /// reading the game. A flicker shorter than `SWITCH_POLLS` switches
    /// nothing.
    #[test]
    fn unknown_state_keeps_the_on_foot_keys_and_context_off_the_old_ones() {
        let keys = [b'W', b'D', 0xA0, b'Q', 0x20];
        let before = merged(fallback_for(&held(&keys), true), mouse_on_foot(MouseState::default(), [true, false, true]));
        assert_eq!(
            before,
            PadState {
                buttons: A | RIGHT_SHOULDER | X | RIGHT_STICK,
                right_trigger: 1.0,
                left_x: 1.0,
                left_y: 1.0,
                ..Default::default()
            }
        );
        for player in [IN_CAR, PlayerState::OnFoot, PlayerState::Unknown("another build")] {
            let mut s = StandIn::new(Mapping::Pc(ContextMode::Off), Ramp::DEFAULT);
            assert!(!s.follows_player());
            assert_eq!(polls(&mut s, 20, player, &keys, [true, false, true]), before, "{player:?}");
            assert_eq!(s.switches, 0);
        }
        let foot = PadState {
            buttons: LEFT_STICK | RIGHT_SHOULDER | A | RIGHT_STICK,
            right_trigger: 1.0,
            left_x: 1.0,
            left_y: 1.0,
            ..Default::default()
        };
        for player in [PlayerState::Unknown("another build"), PlayerState::NOT_READ] {
            let mut s = following(Ramp::DEFAULT);
            assert!(s.follows_player());
            assert_eq!(polls(&mut s, 20, player, &keys, [true, false, true]), foot, "{player:?}");
            assert_eq!(s.switches, 0);
        }

        let mut s = StandIn::new(Mapping::Pc(ContextMode::Always(Context::Bicycle)), AT_ONCE);
        assert!(!s.follows_player());
        polls(&mut s, SWITCH_POLLS, PlayerState::NOT_READ, &[], NOTHING);
        assert_eq!(polls(&mut s, 1, PlayerState::NOT_READ, &[0xA0], NOTHING).buttons, A);

        let mut s = following(AT_ONCE);
        polls(&mut s, SWITCH_POLLS - 1, IN_CAR, b"W", NOTHING);
        let pad = polls(&mut s, 1, PlayerState::OnFoot, b"W", NOTHING);
        assert_eq!((pad.left_y, pad.right_trigger, s.switches), (1.0, 0.0, 0));

        assert_eq!(parse_context_mode(None), ContextMode::Auto);
        assert_eq!(parse_context_mode(Some("1")), ContextMode::Auto);
        assert_eq!(parse_context_mode(Some(" 0 ")), ContextMode::Off);
        assert_eq!(parse_context_mode(Some("off")), ContextMode::Off);
        assert_eq!(parse_context_mode(Some(" Vehicle")), ContextMode::Always(Context::Land));
        assert_eq!(parse_context_mode(Some("aircraft")), ContextMode::Always(Context::Aircraft));
        assert_eq!(parse_context_mode(Some("bike")), ContextMode::Always(Context::Bicycle));
        assert_eq!(parse_context_mode(Some("foot")), ContextMode::Always(Context::OnFoot));
    }

    /// Through the hub: the host's player state picks the stand-in's keys
    /// and the menu's rows say what the game said; the plain keyboard table
    /// reads no player and gives no rows.
    #[test]
    fn the_hub_reads_the_player_for_the_stand_in_keys() {
        let (hub, host) = fake_mapped(true, following(AT_ONCE));
        let pad = |hub: &Hub| match &hub.state().slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(p) => *p,
            Value::Keys(_) | Value::Mouse(_) => unreachable!(),
        };
        host.lock().unwrap().player = PlayerState::OnFoot;
        host.lock().unwrap().keys = vec![key(b'W')];
        hub.poll();
        assert_eq!(pad(hub).left_y, 1.0);
        host.lock().unwrap().player = IN_CAR;
        host.lock().unwrap().keys.clear();
        for _ in 0..SWITCH_POLLS {
            hub.poll();
        }
        host.lock().unwrap().keys = vec![key(b'W')];
        hub.poll();
        let p = pad(hub);
        assert_eq!((p.left_y, p.right_trigger), (0.0, 1.0));
        let rows = hub.state().stand_in.report(u64::MAX).unwrap();
        assert!(rows.contains(&("The game says".to_owned(), "in a vehicle (kind 3)".to_owned())), "{rows:?}");
        assert!(rows.contains(&("Switches".to_owned(), "1 since the start".to_owned())), "{rows:?}");
        assert!(rows.iter().any(|(k, v)| k == "Vehicle kinds" && v.starts_with("aircraft 12, 13 ")), "{rows:?}");

        let (hub, host) = fake_with(true);
        host.lock().unwrap().player = IN_CAR;
        host.lock().unwrap().keys = vec![key(b'W')];
        hub.poll();
        assert_eq!(pad(hub).left_y, 1.0);
        assert_eq!(hub.state().stand_in.player, PlayerState::NOT_READ);
        assert_eq!(hub.state().stand_in.report(u64::MAX), None);
    }

    /// 2026-12-11, the user's request to bring larp's keys to the Mudskipper
    /// AMD build: F6 alone frees or locks the mouse once per press; not held
    /// from before, not with Shift (the lighting stand-in's Shift+F6), Ctrl
    /// or Alt, and not while the F1 menu has the keys.
    #[test]
    fn f6_alone_frees_or_locks_the_mouse_once_a_press() {
        assert!(f6_toggles(true, false, [false; 3], false));
        assert!(!f6_toggles(true, true, [false; 3], false));
        assert!(!f6_toggles(false, false, [false; 3], false));
        assert!(!f6_toggles(true, false, [true, false, false], false));
        assert!(!f6_toggles(true, false, [false, true, false], false));
        assert!(!f6_toggles(true, false, [false, false, true], false));
        assert!(!f6_toggles(true, false, [false; 3], true));
    }

    /// A fresh left click inside the window locks mouse look (unless
    /// switched off); a button held from before, a click on the frame, or
    /// one while locked does not. The click that locks does not shoot: the
    /// buttons start over and the held button counts once pressed again.
    /// `MUD_DPI_AWARE`: at 150% the cursor's moves count two thirds, the
    /// fractions carried, so no move is lost; at 100% (or not DPI aware)
    /// they are as they were.
    #[test]
    fn the_cursor_moves_keep_their_turn_with_the_process_dpi_aware() {
        let mut rest = (0.0, 0.0);
        assert_eq!(dpi_scaled(&mut rest, (7, -4), 1.0), (7, -4));
        assert_eq!(rest, (0.0, 0.0));
        let third = 96.0 / 144.0;
        let mut sum = (0, 0);
        for _ in 0..30 {
            let (x, y) = dpi_scaled(&mut rest, (3, -3), third);
            sum = (sum.0 + x, sum.1 + y);
        }
        assert!((59..=60).contains(&sum.0), "{sum:?}");
        assert!((-60..=-59).contains(&sum.1), "{sum:?}");
    }

    #[test]
    fn a_click_in_the_window_locks_mouse_look_without_shooting() {
        assert!(click_locks(true, false, true, false, true));
        assert!(!click_locks(true, false, true, true, true));
        assert!(!click_locks(true, false, true, false, false));
        assert!(!click_locks(true, true, true, false, true));
        assert!(!click_locks(false, false, true, false, true));

        let mut buttons = MouseButtons::default();
        buttons.update([false; 3], true);
        buttons.reset();
        assert_eq!(buttons.update([true, false, false], true), [false; 3]);
        assert_eq!(buttons.update([true, false, false], true), [false; 3]);
        assert_eq!(buttons.update([false; 3], true), [false; 3]);
        assert_eq!(buttons.update([true, false, false], true), [true, false, false]);
    }

    /// Mouse look without smoothing: the stick is the motion since the
    /// game's first pad read of a frame, as a speed. Nothing carries into
    /// the next frame (a shake right then left turns fully right, then
    /// fully left), more reads in one frame share its motion, a flick keeps
    /// its direction at full, and the game's dead zone and curve can be put
    /// back.
    #[test]
    fn direct_mouse_look_has_no_smoothing() {
        let tune = LookTune { sens: 1.0, invert_y: false, deadzone: 0.0, curve: 1.0 };
        let mut look = DirectLook::default();
        // Frame 1: 2 px right in 8 ms, 250 px/s.
        let (x, y) = look.step(2, 0, POLL, 1, 1, tune);
        assert!((x - 250.0 * DirectLook::SCALE).abs() < 1e-4 && y == 0.0, "{x} {y}");
        // No motion since, same frame: the speed over the frame so far.
        let (x, _) = look.step(0, 0, POLL, 1, 1, tune);
        assert!((x - 125.0 * DirectLook::SCALE).abs() < 1e-4, "{x}");
        // A second read in the same frame shares it.
        assert!(look.step(0, 0, POLL, 2, 1, tune).0 > 0.0);
        // The next frame's read took it: still, the stick is at rest at once.
        assert_eq!(look.step(0, 0, POLL, 3, 2, tune), (0.0, 0.0));
        // A shake: right in one frame, left in the next.
        assert_eq!(look.step(40, 0, POLL, 4, 3, tune).0, 1.0);
        assert_eq!(look.step(-40, 0, POLL, 5, 4, tune).0, -1.0);
        // Mouse up is stick up; a diagonal flick keeps its direction.
        look.reset();
        let (x, y) = look.step(30, -30, POLL, 6, 5, tune);
        assert!((x - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3 && (y - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3, "{x} {y}");
        let inverted = LookTune { invert_y: true, ..tune };
        look.reset();
        assert!(look.step(0, -30, POLL, 7, 6, inverted).1 < 0.0);

        assert_eq!(shape(0.0, 0.0, 0.2, 2.0), (0.0, 0.0));
        let (x, _) = shape(0.25, 0.0, 0.2, 2.0);
        assert!((x - (0.2 + 0.8 * 0.5)).abs() < 1e-5, "{x}");
        assert_eq!(shape(-3.0, 0.0, 0.2, 2.0), (-1.0, 0.0));

        // The defaults: half the sensitivity, a 0.15 dead zone stepped
        // over (one pixel already moves the game's camera), the squared
        // curve undone (1 px in 1 ms is 0.75 of a push: its square root).
        let t = LookTune::DEFAULT;
        assert_eq!((t.sens, t.invert_y, t.deadzone, t.curve), (0.5, false, 0.15, 2.0));
        look.reset();
        assert!(look.step(1, 0, POLL, 8, 7, t).0 > 0.15);
        look.reset();
        let (x, _) = look.step(1, 0, Duration::from_millis(1), 9, 8, t);
        let expected = 0.15 + 0.85 * (1000.0 * DirectLook::SCALE * 0.5_f32).sqrt();
        assert!((x - expected).abs() < 1e-4, "{x} {expected}");
    }

    /// The menu names the input kinds the game asked for; a read of the
    /// pad counts.
    #[test]
    fn the_kinds_the_game_asks_for_are_named() {
        assert_eq!(kind_names(0), "nothing yet");
        assert_eq!(kind_names(GAMEPAD_KIND | KEYBOARD_KIND), "keyboard, gamepad");
        assert_eq!(kind_names(MOUSE_KIND | 0x8000_0000), "mouse, 0x80000000");
        assert_eq!(asked_row(GAMEPAD_KIND), "gamepad");
        assert!(asked_row(MOUSE_KIND | GAMEPAD_KIND).starts_with("mouse, gamepad (a mouse of its own"));
        let (hub, _host) = fake();
        let _ = current(hub, GAMEPAD_KIND, FALLBACK).map(release);
        assert_ne!(KINDS_ASKED.load(Ordering::Relaxed) & GAMEPAD_KIND, 0);
    }

    /// The PC-style keys are on unless switched off (a scripted run keeps
    /// the plain table unless it asks), and a controller works alongside:
    /// with one pad, its buttons and sticks join the keys and the mouse,
    /// which stays active.
    #[test]
    fn pc_keys_are_on_by_default_and_a_controller_works_alongside() {
        assert!(pc_kbm_from(None, false));
        assert!(pc_kbm_from(Some(""), false));
        assert!(pc_kbm_from(Some("1"), false));
        assert!(pc_kbm_from(Some(" On "), true));
        assert!(!pc_kbm_from(Some("0"), false));
        assert!(!pc_kbm_from(Some("off"), false));
        assert!(!pc_kbm_from(None, true));

        let (hub, host) = fake_mapped(true, following(AT_ONCE));
        {
            let mut h = host.lock().unwrap();
            h.player = PlayerState::OnFoot;
            h.keys = vec![key(b'W'), key(0xA2)];
            h.mouse = MouseState {
                right_x: 0.25,
                right_y: 0.0,
                buttons: [true, false, false],
                ..Default::default()
            };
            h.pads[1] = Some(PadState {
                buttons: A,
                right_x: -0.5,
                left_trigger: 0.75,
                ..Default::default()
            });
        }
        hub.poll();
        let p = match &hub.state().slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(p) => *p,
            Value::Keys(_) | Value::Mouse(_) => unreachable!(),
        };
        assert_eq!(
            p,
            PadState {
                buttons: A | B,
                left_y: 1.0,
                right_x: -0.5,
                left_trigger: 0.75,
                right_trigger: 1.0,
                ..Default::default()
            }
        );
        assert_eq!(host.lock().unwrap().mouse_active_log.last(), Some(&true));
    }

    /// The mouse state of a reading (slot 0x80).
    fn mouse_of(reading: *const Reading) -> MouseReading {
        let mut state = MouseReading::default();
        let get = slot::<extern "system" fn(*const Reading, *mut MouseReading) -> bool, _>(reading, 0x80);
        assert!(get(reading, &mut state));
        state
    }

    /// With `MUD_MOUSE_DEVICE=1` the game has a mouse of its own: it
    /// comes with the devices, its readings add up the moves and carry the
    /// buttons, and the stand-in pad's right stick gets no mouse look (the
    /// buttons still press the pad's). Without it there is no mouse and the
    /// look stays on the stick.
    #[test]
    fn a_mouse_device_gets_the_moves_and_the_pad_no_look() {
        let host = Arc::new(Mutex::new(FakeHost::default()));
        let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), true, following(AT_ONCE), true);
        hub.poll();
        let log = Log::default();
        register(hub, MOUSE_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(MOUSE, STATUS_CONNECTED, 0)]);
        {
            let mut h = host.lock().unwrap();
            h.player = PlayerState::OnFoot;
            h.mouse = MouseState {
                right_x: 0.4,
                right_y: -0.2,
                buttons: [true, false, false],
                moved: (5, -3),
            };
        }
        hub.poll();
        let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
        assert_eq!(mouse_of(r), MouseReading { buttons: 0x1, position_x: 5, position_y: -3, ..Default::default() });
        release(r);
        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!((pad(r).right_x, pad(r).right_y, pad(r).right_trigger), (0.0, 0.0, 1.0));
        release(r);
        host.lock().unwrap().mouse.moved = (2, 1);
        hub.poll();
        let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
        assert_eq!((mouse_of(r).position_x, mouse_of(r).position_y), (7, -2));
        release(r);
        // A mouse reading is no gamepad reading.
        assert_eq!(current(hub, GAMEPAD_KIND, MOUSE), Err(READING_NOT_FOUND));
        assert_eq!(mouse_buttons([false, true, true]), 0x6);
        // Off unless switched on.
        assert!(!mouse_device_from(None));
        assert!(!mouse_device_from(Some("")));
        assert!(mouse_device_from(Some("1")));
        assert!(mouse_device_from(Some(" On ")));
        assert!(!mouse_device_from(Some("0")));
        // The game's reads of it, the states it took and its callbacks count.
        assert!(MOUSE_READS.load(Ordering::Relaxed) >= 2);
        assert!(MOUSE_STATES.load(Ordering::Relaxed) >= 3);
        assert!(MOUSE_CALLBACKS.load(Ordering::Relaxed) >= 1);

        let (hub, host) = fake_mapped(true, following(AT_ONCE));
        host.lock().unwrap().mouse = MouseState {
            right_x: 0.4,
            moved: (5, 0),
            ..Default::default()
        };
        hub.poll();
        assert_eq!(current(hub, MOUSE_KIND, MOUSE), Err(DEVICE_DISCONNECTED));
        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(r).right_x, 0.4);
        release(r);
    }

    /// The title asks for its mouse as an aggregate device: with the mouse
    /// device on, that is our mouse; otherwise, and for other kinds, not
    /// implemented as before.
    #[test]
    fn the_aggregate_mouse_is_our_mouse_device() {
        type Aggregate = extern "system" fn(This, u32, Out) -> HRESULT;
        let host = Arc::new(Mutex::new(FakeHost::default()));
        let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), true, following(AT_ONCE), true);
        hub.poll();
        let aggregate = slot::<Aggregate, _>(&hub.object, 0x78);
        let mut out = std::ptr::null();
        assert_eq!(aggregate(&hub.object, MOUSE_KIND, &mut out), S_OK);
        assert_eq!(out, (&hub.devices[MOUSE] as *const Device).cast());
        assert_eq!(aggregate(&hub.object, KEYBOARD_KIND, &mut out), E_NOTIMPL);
        assert!(out.is_null());
        assert_eq!(aggregate(&hub.object, MOUSE_KIND, std::ptr::null_mut()), E_INVALIDARG);
        assert_ne!(AGGREGATES_ASKED.load(Ordering::Relaxed) & MOUSE_KIND, 0);
        // Its readings are the mouse's, asked for by that device.
        host.lock().unwrap().mouse.moved = (3, 4);
        hub.poll();
        let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
        assert_eq!((mouse_of(r).position_x, mouse_of(r).position_y), (3, 4));
        release(r);

        let (hub, _host) = fake_mapped(true, following(AT_ONCE));
        let aggregate = slot::<Aggregate, _>(&hub.object, 0x78);
        assert_eq!(aggregate(&hub.object, MOUSE_KIND, &mut out), E_NOTIMPL);
        assert!(out.is_null());
    }
}
