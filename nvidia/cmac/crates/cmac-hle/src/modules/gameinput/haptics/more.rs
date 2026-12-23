//! More of the DualSense than `haptics.rs` has: LARP More Better's later state of the same file,
//! kept in files of its own beside it.
//!
//! - `feel`: the PS5 build's haptic feel (`CMAC_DS_PS5_FEEL`).
//! - `speaker`: the pad's speaker and the police radio on it (`CMAC_DS_SPEAKER`,
//!   `CMAC_DS_SPEAKER_GAIN_DB`, `CMAC_DS_POLICE_RADIO`).
//! - here and `report`: while haptics stream to a DualSense, its output reports leave the
//!   rumble-emulation bits clear (the pad then plays its actuators from the stream) and the
//!   title's motor speeds are played as a hum on the actuators (`CMAC_DS_RUMBLE_HUM`); a wired
//!   pad is told whether channels 1 and 2 go to its speaker or its headphone jack.
//! - `bluetooth`: haptics over Bluetooth (`CMAC_DS_BT_HAPTICS`).
//! - `band`: the actuators' low-pass, used with the PS5 feel.
//!
//! Every switch is on unless it says `0` (`off`, `false`, `no`), is read once at the start, and
//! `0` writes no byte of the title's code for its part. Nothing here acts before [`install`] ran
//! (and nothing at all with `CMAC_DUALSENSE=0`, or with `dualsense-ps5.dll` loaded, which does
//! all of this itself).
//!
//! The lines in the existing files that call in here, one line each:
//! `haptics.rs`: `pub(super) mod more;`, [`step`] in `output_step`, [`play_bluetooth`] in
//! `player::run`, [`Player::start`], [`Player::fill`] and [`Player::mix`] in `player::play`,
//! [`install`] in `install`. `playstation.rs` (the pad reader, `host::read`): [`pad_input`],
//! [`report_due`], [`shape_report`], [`report_written`], [`exit_report`].
//!
//! Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later), `crates/larp-hle/src/modules/gameinput/haptics.rs` and the pad reader of
//! `crates/larp-hle/src/modules/gameinput/playstation.rs`, with their tests; 2026-12-22. More
//! Better credits the standalone "dualsense-ps5-compatibility" mod and "DualSense PS5 Parity"
//! for the speaker and the feel, and Sdore's SAxense for the Bluetooth report.
//!
//! Left out: More Better's `feedback.rs` (the title's vibration slider as a gate on all of this;
//! CMAC's adaptive triggers left it out too), and its mod loader's word that the mod is planned.
//!
//! CMAC's own here: the switches `CMAC_DS_RUMBLE_HUM` and `CMAC_DS_BT_HAPTICS` (More Better has
//! none for these two), the per-pad state kept here rather than in the reader, the name of a
//! site that did not match in the log, and a pad's reports go back to rumble emulation while
//! haptics are switched off in F10 (`ACTIVE`).
//!
//! Not tried on a controller: no PlayStation pad was connected to the PC this was written on.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::super::playstation::{self, Sony, Triggers};
use super::{ACTIVE, BACKLOG, DEFAULT_GAIN_DB, GAIN, HOOKED, HapticsSetting, LOG, RATE, RING, Ring, parse_haptics_setting};

mod band;
#[cfg(windows)]
mod bluetooth;
mod feel;
mod report;
mod speaker;

use report::AudioPath;

/// Set by [`install`]: the pad reader's lines act from then on.
static ARMED: AtomicBool = AtomicBool::new(false);
/// `CMAC_DS_RUMBLE_HUM` and `CMAC_DS_BT_HAPTICS`.
static HUM: AtomicBool = AtomicBool::new(true);
static BT: AtomicBool = AtomicBool::new(true);
/// The actuators' low-pass, with the PS5 feel.
static BAND: AtomicBool = AtomicBool::new(false);
/// The PS5 feel's gain is in the title's code (set by [`install`]): [`start_gain_db`].
static PS5_GAIN: AtomicBool = AtomicBool::new(false);
/// Haptics reports are going out to a Bluetooth DualSense.
static BLUETOOTH_STREAMING: AtomicBool = AtomicBool::new(false);
/// The motor speeds asked of a streaming DualSense (heavy's high byte, then light's), and when.
static MOTORS: AtomicU32 = AtomicU32::new(0);
static MOTORS_AT: AtomicU64 = AtomicU64::new(0);
/// When a PlayStation pad's reader, and a Bluetooth DualSense's, last handed in a report.
static PAD_SEEN: AtomicU64 = AtomicU64::new(0);
static BT_PAD_SEEN: AtomicU64 = AtomicU64::new(0);

/// A pad, its motors' speeds and a Bluetooth link count as there for this long after their last
/// sign of life: a pad in full-report mode reports hundreds of times a second.
const FRESH_MS: u64 = 1000;
/// A pad that was silent this long may have been sent a release by its reader (rumble bits set):
/// its mode and audio path are sent again.
const QUIET_MS: u64 = 400;
/// A pad's state is forgotten this long after its last report (when another pad comes).
const FORGET_MS: u64 = 10_000;

/// Milliseconds on this module's clock, from 1 (0 is "never").
fn now_ms() -> u64 {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64 + 1
}

fn fresh(at: u64, now: u64) -> bool {
    at != 0 && now.saturating_sub(at) < FRESH_MS
}

/// Whether a PlayStation pad is open now (More Better's `playstation::connected()`): one whose
/// reader handed in a report within the last second.
fn pad_open() -> bool {
    ARMED.load(Ordering::Relaxed) && fresh(PAD_SEEN.load(Ordering::Relaxed), now_ms())
}

/// The same for a DualSense over Bluetooth.
fn bluetooth_pad_open() -> bool {
    ARMED.load(Ordering::Relaxed) && fresh(BT_PAD_SEEN.load(Ordering::Relaxed), now_ms())
}

/// Whether haptics stream to a DualSense on this link now: its output reports must then leave
/// the rumble-emulation bits clear. Not while haptics are switched off (`ACTIVE`).
fn streaming(bluetooth: bool) -> bool {
    if bluetooth {
        BLUETOOTH_STREAMING.load(Ordering::Acquire)
    } else {
        speaker::PLAYING.load(Ordering::Acquire) && ACTIVE.load(Ordering::Acquire)
    }
}

/// The motor speeds (heavy, light) the title asks of a streaming DualSense, played as a hum.
fn set_motors((heavy, light): (u16, u16)) {
    MOTORS.store(u32::from(heavy >> 8) << 8 | u32::from(light >> 8), Ordering::Relaxed);
    MOTORS_AT.store(now_ms(), Ordering::Relaxed);
}

fn motors() -> (f32, f32) {
    motors_of(MOTORS.load(Ordering::Relaxed), fresh(MOTORS_AT.load(Ordering::Relaxed), now_ms()))
}

/// Still once the pad that asked has been gone for a second (More Better's reader stills them as
/// it ends; CMAC's reader has no line of ours at its end).
fn motors_of(m: u32, fresh: bool) -> (f32, f32) {
    if !fresh {
        return (0.0, 0.0);
    }
    (f32::from((m >> 8) as u8) / 255.0, f32::from(m as u8) / 255.0)
}

/// File names the standalone DualSense PS5 mod goes by in a mods folder; it plays the haptics,
/// the pad speaker and the PS5 feel itself.
const DUALSENSE_MOD: [&str; 2] = ["dualsense-ps5.dll", "dualsense_ps5.dll"];

#[cfg(windows)]
fn dualsense_mod_loaded() -> bool {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    DUALSENSE_MOD.iter().any(|name| {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated name; a plain query.
        !unsafe { GetModuleHandleW(wide.as_ptr()) }.is_null()
    })
}

/// The motors of a pad in haptics mode, as a hum on its actuators: the heavy one at 60 Hz on the
/// left, the light one at 160 Hz on the right.
#[derive(Default)]
struct Hum {
    t: u32,
}

impl Hum {
    const HEAVY_HZ: f32 = 60.0;
    const LIGHT_HZ: f32 = 160.0;
    const LEVEL: f32 = 0.5;

    fn add(&mut self, frames: &mut [[f32; 2]], (heavy, light): (f32, f32), scale: f32) -> bool {
        if heavy == 0.0 && light == 0.0 {
            self.t = 0;
            return false;
        }
        let step = std::f32::consts::TAU / RATE as f32;
        for frame in frames {
            let t = self.t as f32 * step;
            frame[0] += heavy * Self::LEVEL * scale * (Self::HEAVY_HZ * t).sin();
            frame[1] += light * Self::LEVEL * scale * (Self::LIGHT_HZ * t).sin();
            self.t = (self.t + 1) % (RATE / 20);
        }
        true
    }
}

/// With the PS5 gain in the title, ours starts at 0 dB (More Better's `default_gain_db`): the
/// linear gain to start with, `None` to leave what `haptics.rs` took from `CMAC_HAPTICS_GAIN_DB`
/// or its own +8 dB.
fn start_gain(ps5_gain: bool, gain_set: bool) -> Option<f32> {
    (ps5_gain && !gain_set).then_some(1.0)
}

/// The same rule in dB (More Better's `default_gain_db`): what the actuators start with when
/// `CMAC_HAPTICS_GAIN_DB` holds no number.
fn start_gain_db_of(ps5_gain: bool) -> f32 {
    if ps5_gain { 0.0 } else { DEFAULT_GAIN_DB }
}

/// For F1's haptics gain row, whose value with nothing kept is this one (2026-12-22, the review of
/// this port: the row said +8 dB while the pad played at 0 dB, and +8 dB chosen there was not kept
/// for the next start). +8 dB before [`install`] ran and wherever the feel's gain is not in.
pub(in crate::modules::gameinput) fn start_gain_db() -> f32 {
    start_gain_db_of(PS5_GAIN.load(Ordering::Relaxed))
}

// ---------------------------------------------------------------------------------------------
// The start.

/// A switch that is on unless it says off (`0`, `off`, `false`, `no`), as `CMAC_DS_HAPTICS`.
fn on_unless_off(raw: Option<&str>) -> bool {
    parse_haptics_setting(raw) != HapticsSetting::Off
}

/// A switch that is off unless it says on (`1`, `on`, `true`, `yes`): the pad's speaker
/// (2026-12-23, the owner: phone calls came out of the controller unasked).
fn off_unless_on(raw: Option<&str>) -> bool {
    parse_haptics_setting(raw) == HapticsSetting::ForceOn
}

/// What the switches ask for.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    /// `CMAC_DS_PS5_FEEL` as it is (`feel::wanted` reads it).
    feel: Option<String>,
    speaker: bool,
    /// Linear.
    speaker_gain: f32,
    radio: bool,
    hum: bool,
    bluetooth: bool,
    /// `CMAC_HAPTICS_GAIN_DB` holds a number.
    gain_set: bool,
}

impl Asked {
    fn read(var: impl Fn(&str) -> Option<String>) -> Asked {
        Asked {
            feel: var("CMAC_DS_PS5_FEEL"),
            speaker: off_unless_on(var("CMAC_DS_SPEAKER").as_deref()),
            speaker_gain: speaker::speaker_gain_from_text(var("CMAC_DS_SPEAKER_GAIN_DB").as_deref()),
            radio: on_unless_off(var("CMAC_DS_POLICE_RADIO").as_deref()),
            hum: on_unless_off(var("CMAC_DS_RUMBLE_HUM").as_deref()),
            bluetooth: on_unless_off(var("CMAC_DS_BT_HAPTICS").as_deref()),
            gain_set: var("CMAC_HAPTICS_GAIN_DB").is_some_and(|v| v.trim().parse::<f32>().is_ok_and(|db| db.is_finite())),
        }
    }
}

/// What the start found.
#[derive(Clone, Copy, Debug)]
struct Found {
    /// `haptics.rs` put its hook in front of the mixer's output step.
    hooked: bool,
    /// PlayStation pads are read (`CMAC_DUALSENSE` is not `0`).
    pads_read: bool,
    /// `dualsense-ps5.dll` is loaded.
    mod_loaded: bool,
}

/// What was placed in the title's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Done {
    /// Everything left to the mod.
    deferred: bool,
    feel_wanted: bool,
    feel: feel::Placed,
    /// `None`: not tried (switched off, or the mixer hook is not in).
    speaker: Option<Result<(), speaker::NotHooked>>,
}

/// Places what `asked` wants in the image of `size` bytes at `base`.
///
/// # Safety
/// The image is mapped and none of its code runs yet.
#[cfg(windows)]
unsafe fn place(base: usize, size: usize, asked: &Asked, found: Found, pad_present: impl FnOnce() -> bool) -> Done {
    if found.mod_loaded {
        return Done { deferred: true, feel_wanted: false, feel: feel::Placed::default(), speaker: None };
    }
    let feel_wanted = found.pads_read && feel::wanted(asked.feel.as_deref(), pad_present);
    // SAFETY: by contract.
    let feel = if feel_wanted { unsafe { feel::install(base, size) } } else { feel::Placed::default() };
    // SAFETY: by contract.
    let speaker = (asked.speaker && found.hooked).then(|| unsafe { speaker::hook_pad_speaker(base, size, asked.radio) });
    Done { deferred: false, feel_wanted, feel, speaker }
}

/// Reads the switches and places their parts, once, after `haptics.rs` placed its own hook.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and nothing of it runs yet.
#[cfg(windows)]
pub(super) unsafe fn install(base: usize, size: usize) {
    let asked = Asked::read(|name| std::env::var(name).ok());
    let found = Found {
        hooked: HOOKED.load(Ordering::Acquire),
        pads_read: playstation::mode() != playstation::Mode::Off,
        mod_loaded: dualsense_mod_loaded(),
    };
    // SAFETY: by contract.
    let done = unsafe { place(base, size, &asked, found, playstation::present) };
    if done.deferred {
        tracing::info!(
            "haptics: dualsense-ps5.dll is loaded; its pad speaker and PS5 feel are used, ours (CMAC_DS_SPEAKER, CMAC_DS_POLICE_RADIO, CMAC_DS_PS5_FEEL, CMAC_DS_RUMBLE_HUM, CMAC_DS_BT_HAPTICS) are left out"
        );
        return;
    }
    speaker::SPEAKER.store(asked.speaker, Ordering::Relaxed);
    speaker::SPEAKER_GAIN.store(asked.speaker_gain.to_bits(), Ordering::Relaxed);
    speaker::RADIO.store(asked.radio, Ordering::Relaxed);
    HUM.store(asked.hum, Ordering::Relaxed);
    BT.store(asked.bluetooth, Ordering::Relaxed);
    BAND.store(done.feel_wanted, Ordering::Relaxed);
    let unity = start_gain(done.feel.gain, asked.gain_set);
    PS5_GAIN.store(done.feel.gain, Ordering::Relaxed);
    if let Some(gain) = unity {
        GAIN.store(gain.to_bits(), Ordering::Relaxed);
    }
    ARMED.store(found.pads_read, Ordering::Release);
    tracing::info!(
        wanted = done.feel_wanted,
        ps5_gain = done.feel.gain,
        engine_haptics = done.feel.engine,
        shake_levels = done.feel.shake,
        haptics_gain_0db = unity.is_some(),
        "haptics: DualSense PS5 feel (CMAC_DS_PS5_FEEL: not set, only with a PlayStation pad there at the start; 0 writes nothing)"
    );
    let differing = done.feel.differing();
    if !differing.is_empty() {
        tracing::warn!(
            "haptics: PS5 feel: not this build's code at {} (another build?); nothing was written there",
            differing.join(", ")
        );
    }
    match done.speaker {
        Some(Ok(())) => tracing::info!(
            police_radio = asked.radio,
            "haptics: the pad speaker's hooks are in: the title makes a Pad mix group, and route 6 goes to it while a DualSense's audio plays (CMAC_DS_SPEAKER, CMAC_DS_POLICE_RADIO; 0 writes nothing)"
        ),
        Some(Err(speaker::NotHooked::Differs(place))) => tracing::warn!(
            "haptics: the pad speaker is not hooked: {place} is not this build's code (another build?); nothing was written, its sounds stay on the main output"
        ),
        Some(Err(why)) => tracing::warn!(?why, "haptics: the pad speaker is not hooked; its sounds stay on the main output"),
        None if !asked.speaker => tracing::info!(
            "haptics: pad speaker off (CMAC_DS_SPEAKER=1 turns it on); controller-speaker and police-radio audio stay on main output"
        ),
        None => tracing::debug!("haptics: no mixer hook (CMAC_DS_HAPTICS=0 or another build), so no pad speaker either"),
    }
    tracing::info!(
        rumble_hum = asked.hum,
        bluetooth_haptics = asked.bluetooth,
        speaker_gain_db = format_args!("{:.1}", 20.0 * asked.speaker_gain.log10()),
        pads_read = found.pads_read,
        "haptics: a streaming DualSense's reports leave rumble emulation and its motors hum on the actuators (CMAC_DS_RUMBLE_HUM), haptics go to a Bluetooth DualSense in report 0x32 (CMAC_DS_BT_HAPTICS), the speaker's gain (CMAC_DS_SPEAKER_GAIN_DB)"
    );
}

/// A page of our own within a rel32's reach below the image, for the jumps out of its code.
#[cfg(windows)]
unsafe fn alloc_near(base: usize) -> *mut u8 {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};
    const GRANULE: usize = 0x1_0000;
    const REACH: usize = 0x6000_0000;
    let mut at = (base & !(GRANULE - 1)).saturating_sub(GRANULE);
    let lowest = base.saturating_sub(REACH).max(GRANULE);
    while at >= lowest {
        // SAFETY: asks for a page at an address nothing of ours uses; a taken one is refused.
        let page = unsafe { VirtualAlloc(at as *const _, 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
        if !page.is_null() {
            return page.cast();
        }
        at -= GRANULE;
    }
    std::ptr::null_mut()
}

/// Writes `bytes` over the title's code at `at`; `false` when it would not become writable.
///
/// # Safety
/// `at` and the bytes after it are mapped, were compared by the caller, and do not run yet.
#[cfg(windows)]
unsafe fn write_image(at: usize, bytes: &[u8]) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    let mut old = 0;
    // SAFETY: by contract; the protection is put back.
    unsafe {
        if VirtualProtect(at as *const _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
        VirtualProtect(at as *const _, bytes.len(), old, &mut old);
    }
    true
}

fn absolute_jump(to: usize) -> [u8; 14] {
    let mut j = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    j[6..].copy_from_slice(&(to as u64).to_le_bytes());
    j
}

// ---------------------------------------------------------------------------------------------
// The mixer and the player (`haptics.rs`).

/// In the mixer's output step, for every group: the Pad group's frame goes to the speaker's ring.
///
/// # Safety
/// `group` is one of the title's mix groups, during its output step.
pub(super) unsafe fn step(group: usize) {
    // SAFETY: by contract.
    unsafe { speaker::step(group) };
}

/// With no 4-channel USB endpoint: plays on a Bluetooth DualSense for as long as it is there.
/// `false` when there is none (or `CMAC_DS_BT_HAPTICS=0`): nothing was done.
#[cfg(windows)]
pub(super) fn play_bluetooth() -> bool {
    if !ARMED.load(Ordering::Relaxed) || !BT.load(Ordering::Relaxed) {
        return false;
    }
    let Some(link) = bluetooth::Link::open() else {
        return false;
    };
    bluetooth::play(&link);
    true
}

/// What the motors, the speaker and the low-pass add to the frames on their way to the pad's
/// endpoint: the count to play, with the frames past the haptics' own zeroed, the hum added
/// (scaled so that the gain applied later brings it to its level), and with `band` the frames
/// after gain and low-pass in its buffer.
#[allow(clippy::too_many_arguments)]
fn prepare(
    frames: &mut [[f32; 2]],
    got_haptics: usize,
    got_speaker: usize,
    want: usize,
    motors: (f32, f32),
    gain: f32,
    hum: &mut Hum,
    band: Option<(&mut band::Band, &mut [[f32; 2]])>,
) -> usize {
    let humming = motors != (0.0, 0.0);
    let got = got_haptics.max(got_speaker).max(if humming { want } else { 0 });
    // Nothing to play: the endpoint runs dry (it plays silence) rather than add latency.
    if got > 0 {
        frames[got_haptics..got].fill([0.0; 2]);
        // (The player's gain is never 0; were it, no hum rather than a division by it.)
        hum.add(&mut frames[..got], motors, if gain > 0.0 { 1.0 / gain } else { 0.0 });
        if let Some((band, banded)) = band {
            for (to, frame) in banded[..got].iter_mut().zip(&frames[..got]) {
                *to = band.push([frame[0] * gain, frame[1] * gain]);
            }
        }
    }
    got
}

/// Into `out` (interleaved, `channels` wide, channels 3 and 4 already written by
/// `haptics::interleave`): the speaker's frames on channels 1 and 2, and with `banded` those
/// frames on channels 3 and 4 in place of what is there.
fn mix_into(out: &mut [f32], channels: usize, speaker: &[[f32; 2]], speaker_gain: f32, banded: Option<&[[f32; 2]]>) {
    if channels < 4 {
        return;
    }
    for (i, o) in out.chunks_exact_mut(channels).enumerate() {
        if let Some(frame) = speaker.get(i) {
            o[0] = (frame[0] * speaker_gain).clamp(-1.0, 1.0);
            o[1] = (frame[1] * speaker_gain).clamp(-1.0, 1.0);
        }
        if let Some(frame) = banded.and_then(|banded| banded.get(i)) {
            o[2] = frame[0].clamp(-1.0, 1.0);
            o[3] = frame[1].clamp(-1.0, 1.0);
        }
    }
}

/// What this module keeps for one run of the pad's audio stream (`haptics::player::play`).
pub(super) struct Player {
    speaker: Vec<[f32; 2]>,
    banded: Vec<[f32; 2]>,
    got: usize,
    got_speaker: usize,
    /// `ACTIVE` as it was last seen: F10 switches it while the stream plays.
    active: bool,
    band_on: bool,
    hum: Hum,
    band: band::Band,
    logged: Instant,
}

impl Player {
    /// The stream of `size` frames has started: route 6 may go to the pad from now on.
    pub(super) fn start(size: usize) -> Player {
        {
            let mut ring = speaker::lock_speaker();
            match ring.as_mut() {
                Some(ring) => ring.clear(),
                None => *ring = Some(Ring::new(RING)),
            }
        }
        // As in More Better, whether or not the hooks are in: without them nothing reads this.
        speaker::set_playing(true);
        tracing::info!(
            speaker_live = speaker::speaker_live(),
            police_radio = speaker::RADIO.load(Ordering::Relaxed),
            low_pass = BAND.load(Ordering::Relaxed),
            "haptics: the pad's audio plays; with speaker_live, route 6 (the pad speaker's sounds) goes to its channels 1 and 2"
        );
        Player {
            speaker: vec![[0.0; 2]; size],
            banded: vec![[0.0; 2]; size],
            got: 0,
            got_speaker: 0,
            active: ACTIVE.load(Ordering::Relaxed),
            band_on: false,
            hum: Hum::default(),
            band: band::Band::new(),
            logged: Instant::now(),
        }
    }

    /// After the haptics ring gave `got_haptics` of the `want` frames asked for: how many frames
    /// to play, the speaker's and the hum's included.
    pub(super) fn fill(&mut self, frames: &mut [[f32; 2]], got_haptics: usize, want: usize) -> usize {
        let want = want.min(frames.len()).min(self.speaker.len());
        let got_haptics = got_haptics.min(want);
        // CMAC's own: haptics switched off or on in F10 while the stream plays. Route 6 goes back
        // to the main output, or to the pad again, at once (More Better has no live switch).
        let active = ACTIVE.load(Ordering::Relaxed);
        if active != self.active {
            self.active = active;
            speaker::refresh_route_six();
        }
        let log = LOG.load(Ordering::Relaxed) && self.logged.elapsed() >= Duration::from_secs(5);
        let speaker_on = speaker::SPEAKER.load(Ordering::Relaxed);
        let mut peak = 0.0f32;
        self.got_speaker = match speaker::lock_speaker().as_mut() {
            Some(ring) if speaker_on => {
                ring.trim(BACKLOG);
                let got = ring.pop_into(&mut self.speaker[..want]);
                peak = ring.peak;
                if log {
                    ring.frames = 0;
                    ring.dropped = 0;
                    ring.peak = 0.0;
                }
                got
            }
            Some(ring) => {
                ring.clear();
                0
            }
            None => 0,
        };
        if log {
            tracing::info!(
                speaker_peak_db = 20.0 * peak.max(1e-9).log10(),
                route6 = speaker::ROUTED.swap(0, Ordering::Relaxed),
                "haptics: speaker levels"
            );
            self.logged = Instant::now();
        }
        let gain = f32::from_bits(GAIN.load(Ordering::Relaxed));
        self.band_on = BAND.load(Ordering::Relaxed);
        let band = self.band_on.then_some((&mut self.band, &mut self.banded[..]));
        self.got = prepare(frames, got_haptics, self.got_speaker, want, motors(), gain, &mut self.hum, band);
        self.got
    }

    /// After `haptics::interleave` wrote the frames [`Player::fill`] counted into `out`.
    pub(super) fn mix(&self, out: &mut [f32], channels: usize) {
        let speaker_gain =
            if speaker::SPEAKER.load(Ordering::Relaxed) { f32::from_bits(speaker::SPEAKER_GAIN.load(Ordering::Relaxed)) } else { 0.0 };
        let banded = self.band_on.then_some(&self.banded[..self.got]);
        mix_into(out, channels, &self.speaker[..self.got_speaker], speaker_gain, banded);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        speaker::set_playing(false);
        if let Some(ring) = speaker::lock_speaker().as_mut() {
            ring.clear();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The pad reader (`playstation.rs`).

/// What this module keeps for one connection of a DualSense, between the reader's lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PadMore {
    id: u64,
    /// When its reader last handed in a report.
    seen: u64,
    headphones: bool,
    /// What the pad was sent last, `None` before the first report that went out.
    sent_path: Option<AudioPath>,
    sent_mode: Option<bool>,
    /// What the report being built carries.
    due_path: Option<AudioPath>,
    due_mode: bool,
}

/// What a pad's motors' hum is to do, from [`PadMore::due`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Motors {
    /// Haptics mode: the title's speeds are played as a hum.
    Play,
    /// Haptics mode ended and the pad has not been told yet: still.
    Still,
    Leave,
}

impl PadMore {
    /// A report came in.
    fn input(&mut self, now: u64, wired: bool, headphones: bool) {
        if now.saturating_sub(self.seen) > QUIET_MS {
            self.sent_mode = None;
            self.sent_path = None;
        }
        self.seen = now;
        if wired {
            self.headphones = headphones;
        }
    }

    /// Before the reader decides whether to send: what the next report carries, whether one must
    /// go out for it, and what the hum is to do.
    fn due(&mut self, bluetooth: bool, hum: bool, streaming: bool, speaker_live: bool) -> (bool, Motors) {
        let mode = hum && streaming;
        let motors = if mode {
            Motors::Play
        } else if self.sent_mode == Some(true) {
            Motors::Still
        } else {
            Motors::Leave
        };
        let wired = !bluetooth;
        let wanted = report::audio_path(wired && speaker_live, self.headphones);
        self.due_path = report::should_send_audio_path(wired, self.sent_path, wanted).then_some(wanted);
        self.due_mode = mode;
        (self.due_path.is_some() || (hum && self.sent_mode != Some(mode)), motors)
    }

    /// The report the reader built, as it goes out.
    fn shape(&self, report: &mut [u8], bluetooth: bool) {
        if self.due_mode {
            report::haptics_mode(report, bluetooth);
        }
        if let Some(path) = self.due_path {
            report::with_audio_path(report, Sony::DualSense, bluetooth, path);
        }
    }

    /// The report went out (`ok`) or did not: the audio path the pad now has, when it is new.
    fn written(&mut self, ok: bool) -> Option<AudioPath> {
        if !ok {
            return None;
        }
        self.sent_mode = Some(self.due_mode);
        let path = self.due_path.take()?;
        self.sent_path = Some(path);
        Some(path)
    }

    /// The reader's last report as the game ends: a wired pad's audio goes back to its jack.
    fn exit(&self, report: &mut [u8], bluetooth: bool) {
        if !bluetooth && self.sent_path != Some(AudioPath::Jack) {
            report::with_audio_path(report, Sony::DualSense, bluetooth, AudioPath::Jack);
        }
    }
}

static PADS: Mutex<Vec<PadMore>> = Mutex::new(Vec::new());

fn lock_pads() -> std::sync::MutexGuard<'static, Vec<PadMore>> {
    PADS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pad `id`'s state, made when it is not there yet (and the long silent ones forgotten then).
fn with_pad<T>(id: u64, now: u64, f: impl FnOnce(&mut PadMore) -> T) -> T {
    let mut pads = lock_pads();
    let at = match pads.iter().position(|pad| pad.id == id) {
        Some(at) => at,
        None => {
            pads.retain(|pad| now.saturating_sub(pad.seen) < FORGET_MS);
            pads.push(PadMore { id, seen: now, ..PadMore::default() });
            pads.len() - 1
        }
    };
    f(&mut pads[at])
}

/// Pad `id`'s state, `None` when none was made.
fn known_pad<T>(id: u64, f: impl FnOnce(&mut PadMore) -> T) -> Option<T> {
    lock_pads().iter_mut().find(|pad| pad.id == id).map(f)
}

/// The reader read a report of pad `id`.
pub(in crate::modules::gameinput) fn pad_input(id: u64, kind: Sony, bluetooth: bool, report: &[u8]) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    let now = now_ms();
    PAD_SEEN.store(now, Ordering::Relaxed);
    if kind != Sony::DualSense {
        return;
    }
    if bluetooth {
        BT_PAD_SEEN.store(now, Ordering::Relaxed);
    }
    let headphones = report::headphones_in(kind, report, bluetooth);
    with_pad(id, now, |pad| pad.input(now, !bluetooth, headphones));
}

/// Before the reader decides whether to send pad `id` a report: works out what the next report
/// carries, and when one must go out for it (the haptics mode or the audio path changed) makes
/// the reader send one, by the means it has itself for a report that did not go out: the
/// triggers taken as not sent. `wanted` are the motor speeds the title asks for.
pub(in crate::modules::gameinput) fn report_due(id: u64, kind: Sony, bluetooth: bool, wanted: (u16, u16), sent_triggers: &mut Triggers) {
    if !ARMED.load(Ordering::Relaxed) || kind != Sony::DualSense {
        return;
    }
    let (hum, streaming, speaker_live) = (HUM.load(Ordering::Relaxed), streaming(bluetooth), speaker::speaker_live());
    let (send, motors) = with_pad(id, now_ms(), |pad| pad.due(bluetooth, hum, streaming, speaker_live));
    match motors {
        Motors::Play => set_motors(wanted),
        Motors::Still => set_motors((0, 0)),
        Motors::Leave => {}
    }
    if send {
        *sent_triggers = Triggers { left: [0xFF; 11], right: [0xFF; 11] };
    }
}

/// The report the reader built for pad `id`, as it is to go out.
pub(in crate::modules::gameinput) fn shape_report(mut report: Vec<u8>, id: u64, kind: Sony, bluetooth: bool) -> Vec<u8> {
    if ARMED.load(Ordering::Relaxed) && kind == Sony::DualSense {
        known_pad(id, |pad| pad.shape(&mut report, bluetooth));
    }
    report
}

/// Whether that report went out.
pub(in crate::modules::gameinput) fn report_written(id: u64, kind: Sony, ok: bool) {
    if !ARMED.load(Ordering::Relaxed) || kind != Sony::DualSense {
        return;
    }
    let Some((Some(path), headphones)) = known_pad(id, |pad| (pad.written(ok), pad.headphones)) else {
        return;
    };
    tracing::info!(
        speaker = path == AudioPath::Speaker,
        headphones,
        "PlayStation pad audio: channels 1 and 2 to the {}",
        match path {
            AudioPath::Speaker => "speaker",
            AudioPath::Jack => "headphone jack",
        }
    );
}

/// The reader's release report for pad `id` as the game ends, as it is to go out.
pub(in crate::modules::gameinput) fn exit_report(mut report: Vec<u8>, id: u64, kind: Sony, bluetooth: bool) -> Vec<u8> {
    if ARMED.load(Ordering::Relaxed) && kind == Sony::DualSense {
        known_pad(id, |pad| pad.exit(&mut report, bluetooth));
        set_motors((0, 0));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_motors_hum_on_the_actuators_only_while_they_run() {
        let mut hum = Hum::default();
        let mut frames = [[0.0f32; 2]; 480];
        assert!(!hum.add(&mut frames, (0.0, 0.0), 1.0));
        assert!(frames.iter().all(|f| *f == [0.0, 0.0]));
        assert!(hum.add(&mut frames, (1.0, 0.0), 0.5));
        let peak = |c: usize| frames.iter().fold(0f32, |m, f| m.max(f[c].abs()));
        assert!((peak(0) - Hum::LEVEL * 0.5).abs() < 0.01);
        assert_eq!(peak(1), 0.0);
        assert_eq!(hum.t, 480 % (RATE / 20));
        assert!(!hum.add(&mut frames, (0.0, 0.0), 1.0));
        assert_eq!(hum.t, 0);
    }

    /// More Better's `set_motors_keeps_the_high_bytes_heavy_first`, on the packed value (the
    /// process's own is other tests' too).
    #[test]
    fn set_motors_keeps_the_high_bytes_heavy_first() {
        let pack = |(heavy, light): (u16, u16)| u32::from(heavy >> 8) << 8 | u32::from(light >> 8);
        let (heavy, light) = motors_of(pack((0xFF00, 0x8000)), true);
        assert_eq!(heavy, 1.0);
        assert!((light - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(motors_of(pack((0, 0)), true), (0.0, 0.0));
        // CMAC's own: a pad that has been gone for a second asks for nothing any more.
        assert_eq!(motors_of(pack((0xFF00, 0x8000)), false), (0.0, 0.0));
        assert!(fresh(5, 5) && fresh(5, 1004) && !fresh(5, 1005) && !fresh(0, 1));
    }

    #[test]
    fn each_link_streams_on_its_own_flag() {
        BLUETOOTH_STREAMING.store(true, Ordering::Release);
        assert!(streaming(true));
        BLUETOOTH_STREAMING.store(false, Ordering::Release);
        assert!(!streaming(true));
    }

    #[test]
    fn with_the_ps5_gain_in_the_title_ours_defaults_to_unity() {
        assert_eq!(start_gain(true, false), Some(1.0));
        // Not there, or the player set a gain: what `haptics.rs` took stays.
        assert_eq!(start_gain(false, false), None);
        assert_eq!(start_gain(true, true), None);
        let read = |gain: Option<&str>| Asked::read(|name| (name == "CMAC_HAPTICS_GAIN_DB").then(|| gain.map(str::to_owned)).flatten()).gain_set;
        assert!(read(Some("6")) && read(Some(" -3.5 ")) && read(Some("0")));
        assert!(!read(None) && !read(Some("")) && !read(Some("loud")) && !read(Some("inf")));
        // What F1's gain row shows with nothing kept is the same rule, in dB.
        assert_eq!((start_gain_db_of(true), start_gain_db_of(false)), (0.0, DEFAULT_GAIN_DB));
        assert_eq!(start_gain(true, false), Some(10f32.powf(start_gain_db_of(true) / 20.0)));
        assert_eq!(DEFAULT_GAIN_DB, 8.0);
    }

    #[test]
    fn the_mod_is_known_by_both_of_its_file_names() {
        assert!(DUALSENSE_MOD.contains(&"dualsense-ps5.dll"));
        assert!(DUALSENSE_MOD.contains(&"dualsense_ps5.dll"));
        #[cfg(windows)]
        assert!(!dualsense_mod_loaded());
    }

    /// More Better's player, for the tests below: its `interleave` of both pairs of channels.
    fn more_better_interleave(haptics: &[[f32; 2]], speaker: &[[f32; 2]], gain: f32, speaker_gain: f32, channels: usize, out: &mut [f32]) {
        out.fill(0.0);
        if channels < 4 {
            return;
        }
        for (i, o) in out.chunks_exact_mut(channels).enumerate() {
            if let Some(frame) = speaker.get(i) {
                o[0] = (frame[0] * speaker_gain).clamp(-1.0, 1.0);
                o[1] = (frame[1] * speaker_gain).clamp(-1.0, 1.0);
            }
            if let Some(frame) = haptics.get(i) {
                o[2] = (frame[0] * gain).clamp(-1.0, 1.0);
                o[3] = (frame[1] * gain).clamp(-1.0, 1.0);
            }
        }
    }

    /// What CMAC's player plays with this module's lines in it: `haptics::interleave`, then ours.
    fn ours(haptics: &[[f32; 2]], speaker: &[[f32; 2]], gain: f32, speaker_gain: f32, channels: usize, out: &mut [f32]) {
        let want = out.len() / channels.max(1);
        let mut frames = vec![[7.0f32; 2]; want];
        frames[..haptics.len()].copy_from_slice(haptics);
        let got = prepare(&mut frames, haptics.len(), speaker.len(), want, (0.0, 0.0), gain, &mut Hum::default(), None);
        let out = &mut out[..got * channels];
        super::super::interleave(&frames[..got], gain, channels, out);
        mix_into(out, channels, speaker, speaker_gain, None);
    }

    #[test]
    fn speaker_plays_on_channels_1_and_2_beside_the_haptics() {
        let mut out = [9.0f32; 12];
        ours(&[[0.1, -0.2]], &[[0.25, 0.25], [-0.5, -0.5], [0.8, 0.8]], 2.0, 2.0, 4, &mut out);
        assert_eq!(out, [0.5, 0.5, 0.2, -0.4, -1.0, -1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
        let mut theirs = [9.0f32; 12];
        more_better_interleave(&[[0.1, -0.2]], &[[0.25, 0.25], [-0.5, -0.5], [0.8, 0.8]], 2.0, 2.0, 4, &mut theirs);
        assert_eq!(out, theirs);
        let mut out = [9.0f32; 4];
        ours(&[], &[[0.3, 0.3], [0.4, 0.4]], 1.0, 1.0, 2, &mut out);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn speaker_off_mutes_channels_1_and_2_and_supports_plus_12db() {
        // +12 dB speaker gain (More Better's #141): 10^(12/20) ~= 3.98107
        let gain_12 = speaker::speaker_gain_from_text(Some("12"));
        assert!((gain_12 - 10f32.powf(12.0 / 20.0)).abs() < 1e-4, "got {gain_12}");
        let gain_plus12 = speaker::speaker_gain_from_text(Some("+12.0"));
        assert!((gain_plus12 - gain_12).abs() < 1e-4);
        // With the speaker off its gain is 0: silence on channels 1 and 2 even with frames there.
        let mut out = [99.0f32; 8];
        ours(&[[0.25, -0.25], [0.5, -0.5]], &[[0.8, 0.8], [-0.8, -0.8]], 1.0, 0.0, 4, &mut out);
        assert_eq!(out, [0.0, 0.0, 0.25, -0.25, 0.0, 0.0, 0.5, -0.5]);
    }

    /// With neither a hum, nor the speaker, nor the low-pass, the player plays what it played
    /// before these lines went in: the same count, and the same samples.
    #[test]
    fn with_nothing_to_add_the_player_plays_what_it_did() {
        let haptics = [[0.1f32, -0.2], [0.3, 0.9], [-0.7, 0.05]];
        for want in [3, 8] {
            let mut frames = vec![[7.0f32; 2]; 8];
            frames[..3].copy_from_slice(&haptics);
            let before = frames.clone();
            let got = prepare(&mut frames, 3, 0, want, (0.0, 0.0), 2.5, &mut Hum::default(), None);
            assert_eq!(got, 3);
            assert_eq!(frames, before);
            let (mut was, mut is) = ([9.0f32; 12], [9.0f32; 12]);
            super::super::interleave(&before[..3], 2.5, 4, &mut was);
            super::super::interleave(&frames[..got], 2.5, 4, &mut is);
            mix_into(&mut is, 4, &[], 1.0, None);
            assert_eq!(is, was);
        }
        // Nothing at all: nothing is played, as before.
        let mut frames = vec![[7.0f32; 2]; 8];
        assert_eq!(prepare(&mut frames, 0, 0, 8, (0.0, 0.0), 1.0, &mut Hum::default(), None), 0);
        assert_eq!(frames, vec![[7.0f32; 2]; 8]);
    }

    /// The hum fills what the stream asks for and comes out at its level whatever the gain; with
    /// the PS5 feel the frames pass the gain and the low-pass before they are played, exactly as
    /// More Better's player has them.
    #[test]
    fn the_hum_and_the_low_pass_reach_the_actuators_as_in_more_better() {
        let (gain, want) = (2.0f32, 960);
        let haptics: Vec<[f32; 2]> = (0..100).map(|i| [(i as f32 * 0.07).sin() * 0.4, (i as f32 * 0.11).cos() * 0.3]).collect();
        let speaker = vec![[0.25f32, 0.25]; 40];
        for (motors, with_band) in [((1.0, 0.5), false), ((1.0, 0.5), true), ((0.0, 0.0), true)] {
            // More Better's `play`, with its names.
            let mut theirs_frames = vec![[7.0f32; 2]; want];
            theirs_frames[..haptics.len()].copy_from_slice(&haptics);
            let humming = motors != (0.0, 0.0);
            let got_theirs = haptics.len().max(speaker.len()).max(if humming { want } else { 0 });
            theirs_frames[haptics.len()..got_theirs].fill([0.0; 2]);
            let mut their_hum = Hum::default();
            their_hum.add(&mut theirs_frames[..got_theirs], motors, 1.0 / gain);
            let mut their_gain = gain;
            if with_band {
                let mut their_band = band::Band::new();
                for frame in &mut theirs_frames[..got_theirs] {
                    *frame = their_band.push([frame[0] * their_gain, frame[1] * their_gain]);
                }
                their_gain = 1.0;
            }
            let mut theirs = vec![9.0f32; got_theirs * 4];
            more_better_interleave(&theirs_frames[..got_theirs], &speaker, their_gain, 0.5, 4, &mut theirs);

            // CMAC's `play` with this module's lines.
            let mut frames = vec![[7.0f32; 2]; want];
            frames[..haptics.len()].copy_from_slice(&haptics);
            let (mut our_band, mut banded) = (band::Band::new(), vec![[0.0f32; 2]; want]);
            let band = with_band.then_some((&mut our_band, &mut banded[..]));
            let got = prepare(&mut frames, haptics.len(), speaker.len(), want, motors, gain, &mut Hum::default(), band);
            assert_eq!(got, got_theirs);
            assert_eq!(got, if humming { want } else { 100 });
            let mut out = vec![9.0f32; got * 4];
            super::super::interleave(&frames[..got], gain, 4, &mut out);
            mix_into(&mut out, 4, &speaker, 0.5, with_band.then_some(&banded[..got]));
            assert_eq!(out, theirs, "motors {motors:?}, low-pass {with_band}");
            if humming && !with_band {
                // Past the haptics' own frames the left actuator carries the heavy motor's hum
                // alone, at its level.
                let peak = out.chunks_exact(4).skip(100).fold(0f32, |m, o| m.max(o[2].abs()));
                assert!((peak - Hum::LEVEL).abs() < 0.01, "the hum peaks at {peak}");
            }
        }
    }

    #[test]
    fn the_switches_are_on_unless_they_say_off_and_the_speaker_off_unless_on() {
        let none = Asked::read(|_| None);
        assert_eq!(none, Asked { feel: None, speaker: false, speaker_gain: 1.0, radio: true, hum: true, bluetooth: true, gain_set: false });
        for off in ["0", " 0 ", "off", "FALSE", "no"] {
            let asked = Asked::read(|_| Some(off.to_owned()));
            assert!(!asked.speaker && !asked.radio && !asked.hum && !asked.bluetooth, "{off:?}");
            assert!(!feel::wanted(asked.feel.as_deref(), || panic!("off needs no pad probe")), "{off:?}");
        }
        for on in ["1", "on", "true", "", "auto", "junk"] {
            let asked = Asked::read(|_| Some(on.to_owned()));
            assert!(asked.radio && asked.hum && asked.bluetooth, "{on:?}");
            assert_eq!(asked.speaker, matches!(on, "1" | "on" | "true"), "{on:?}");
        }
        let one = Asked::read(|name| (name == "CMAC_DS_POLICE_RADIO").then(|| "0".to_owned()));
        assert_eq!(one, Asked { radio: false, ..none.clone() });
        let gain = Asked::read(|name| (name == "CMAC_DS_SPEAKER_GAIN_DB").then(|| "-6".to_owned()));
        assert!((gain.speaker_gain - 10f32.powf(-6.0 / 20.0)).abs() < 1e-6);
    }

    // The pad reader's lines.

    const USB_LEN: usize = 48;

    fn built(bluetooth: bool, low: u16, high: u16) -> Vec<u8> {
        let triggers = Triggers { right: [0x26, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10], left: [0x21, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0] };
        playstation::rumble_report_with_lightbar(Sony::DualSense, bluetooth, if bluetooth { 547 } else { USB_LEN }, low, high, triggers, Some([3, 5, 7]))
    }

    fn shaped(pad: &PadMore, bluetooth: bool, low: u16, high: u16) -> Vec<u8> {
        let mut report = built(bluetooth, low, high);
        pad.shape(&mut report, bluetooth);
        report
    }

    /// A wired DualSense with nothing streaming: its first report says "audio to the jack" (More
    /// Better's #163), and from then on every report is byte for byte what the reader built.
    #[test]
    fn a_wired_pad_that_is_not_streaming_is_told_its_audio_path_once_and_nothing_else() {
        for hum in [true, false] {
            let mut pad = PadMore::default();
            assert_eq!(pad.due(false, hum, false, false), (true, Motors::Leave), "hum {hum}");
            let first = shaped(&pad, false, 0x1200, 0x3400);
            let mut expected = built(false, 0x1200, 0x3400);
            report::with_audio_path(&mut expected, Sony::DualSense, false, AudioPath::Jack);
            assert_eq!(first, expected);
            let differing: Vec<usize> = (0..first.len()).filter(|&i| first[i] != built(false, 0x1200, 0x3400)[i]).collect();
            assert_eq!(differing, [1], "only the audio control's flag (its path byte is 0 already)");
            assert_eq!(pad.written(true), Some(AudioPath::Jack));
            for _ in 0..3 {
                assert_eq!(pad.due(false, hum, false, false), (false, Motors::Leave));
                assert_eq!(shaped(&pad, false, 0xFF00, 0x8000), built(false, 0xFF00, 0x8000));
                assert_eq!(pad.written(true), None);
            }
        }
    }

    /// A Bluetooth DualSense has no audio path: with nothing streaming nothing is ever changed,
    /// and with the hum switched off nothing is even with haptics streaming.
    #[test]
    fn a_bluetooth_pad_s_reports_are_left_as_built_while_nothing_streams() {
        let mut pad = PadMore::default();
        // The hum on: one report goes out to say "no haptics mode" (the first one goes anyway).
        assert_eq!(pad.due(true, true, false, true), (true, Motors::Leave));
        assert_eq!(shaped(&pad, true, 0x1200, 0x3400), built(true, 0x1200, 0x3400));
        assert_eq!(pad.written(true), None);
        assert_eq!(pad.due(true, true, false, true), (false, Motors::Leave));
        assert_eq!(shaped(&pad, true, 0x1200, 0x3400), built(true, 0x1200, 0x3400));
        // The hum off (`CMAC_DS_RUMBLE_HUM=0`): never a report of ours, streaming or not.
        let mut pad = PadMore::default();
        for streaming in [false, true, true, false] {
            assert_eq!(pad.due(true, false, streaming, true), (false, Motors::Leave));
            assert_eq!(shaped(&pad, true, 0x1200, 0x3400), built(true, 0x1200, 0x3400));
            pad.written(true);
        }
        // And a wired pad with the hum off keeps its rumble bits while haptics stream.
        let mut pad = PadMore::default();
        pad.due(false, false, true, false);
        pad.written(true);
        assert_eq!(pad.due(false, false, true, false), (false, Motors::Leave));
        assert_eq!(shaped(&pad, false, 0xFF00, 0x8000), built(false, 0xFF00, 0x8000));
    }

    /// Haptics start to stream: one report goes out at once that leaves rumble emulation, every
    /// report after it stays in haptics mode with the motors still (they hum instead), and when
    /// the stream ends one report puts the rumble bits back.
    #[test]
    fn a_streaming_pad_goes_into_haptics_mode_and_out_of_it_again() {
        for bluetooth in [false, true] {
            let common = if bluetooth { 3 } else { 1 };
            let mut pad = PadMore::default();
            pad.due(bluetooth, true, false, false);
            pad.written(true);
            assert_eq!(pad.due(bluetooth, true, true, false), (true, Motors::Play), "bluetooth {bluetooth}");
            let report = shaped(&pad, bluetooth, 0xFF00, 0x8000);
            assert_eq!(report[common] & 0x03, 0);
            assert_eq!(report[common] & 0x0C, 0x0C, "the triggers' flags went with the rumble's");
            assert_eq!((report[common + 2], report[common + 3]), (0, 0));
            let mut expected = built(bluetooth, 0xFF00, 0x8000);
            report::haptics_mode(&mut expected, bluetooth);
            assert_eq!(report, expected);
            // It did not go out: asked for again.
            assert_eq!(pad.written(false), None);
            assert_eq!(pad.due(bluetooth, true, true, false), (true, Motors::Play));
            pad.written(true);
            // In haptics mode: no report of ours, but every report the reader sends stays in it.
            assert_eq!(pad.due(bluetooth, true, true, false), (false, Motors::Play));
            assert_eq!(shaped(&pad, bluetooth, 0x4000, 0x4000)[common] & 0x03, 0);
            pad.written(true);
            // The stream ends: still the hum, and one report with the rumble bits and the motors.
            assert_eq!(pad.due(bluetooth, true, false, false), (true, Motors::Still));
            assert_eq!(shaped(&pad, bluetooth, 0x4000, 0x2000), built(bluetooth, 0x4000, 0x2000));
            pad.written(true);
            assert_eq!(pad.due(bluetooth, true, false, false), (false, Motors::Leave));
        }
    }

    /// The speaker comes alive, headphones go in, the pad falls silent: each is one report.
    #[test]
    fn the_audio_path_follows_the_speaker_the_headphones_and_a_silence() {
        let mut pad = PadMore { seen: 100, ..PadMore::default() };
        pad.due(false, true, false, false);
        assert_eq!(pad.written(true), Some(AudioPath::Jack));
        // The speaker is live: the pad is told to play channels 1 and 2 on it.
        assert_eq!(pad.due(false, true, true, true), (true, Motors::Play));
        let report = shaped(&pad, false, 0, 0);
        assert_eq!(report[1] & 0xA3, 0xA0, "audio control and speaker volume, no rumble bits");
        assert_eq!((report[6], report[8], report[38]), (0x64, 0x30, 0x02));
        assert_eq!(report[2] & 0x80, 0x80);
        assert_eq!(pad.written(true), Some(AudioPath::Speaker));
        assert_eq!(pad.due(false, true, true, true), (false, Motors::Play));
        // Headphones in the pad: back to the jack, though the speaker is live.
        pad.input(110, true, true);
        assert_eq!(pad.due(false, true, true, true), (true, Motors::Play));
        assert_eq!(shaped(&pad, false, 0, 0)[8], 0);
        assert_eq!(pad.written(true), Some(AudioPath::Jack));
        // A Bluetooth pad's headphones bit is not taken (its reader gives none for the wire).
        let mut other = PadMore::default();
        other.input(1, false, true);
        assert!(!other.headphones);
        // Out again, then silent for longer than a reader waits before it releases the triggers
        // (with the rumble bits): mode and path are sent again.
        pad.input(120, true, false);
        pad.due(false, true, true, true);
        assert_eq!(pad.written(true), Some(AudioPath::Speaker));
        assert_eq!(pad.due(false, true, true, true), (false, Motors::Play));
        pad.input(120 + QUIET_MS, true, false);
        assert_eq!(pad.due(false, true, true, true), (false, Motors::Play));
        pad.input(120 + 2 * QUIET_MS + 1, true, false);
        assert_eq!((pad.sent_mode, pad.sent_path), (None, None));
        assert_eq!(pad.due(false, true, true, true), (true, Motors::Play));
    }

    /// As the game ends a wired pad's audio is put back on its jack, unless it is there.
    #[test]
    fn the_last_report_puts_a_wired_pad_s_audio_back_on_its_jack() {
        let release = || playstation::release_report(Sony::DualSense, false, USB_LEN, false);
        let mut jack = release();
        report::with_audio_path(&mut jack, Sony::DualSense, false, AudioPath::Jack);
        assert_ne!(jack, release());
        for (sent, expected) in [(None, &jack), (Some(AudioPath::Speaker), &jack), (Some(AudioPath::Jack), &release())] {
            let pad = PadMore { sent_path: sent, ..PadMore::default() };
            let mut report = release();
            pad.exit(&mut report, false);
            assert_eq!(&report, expected, "{sent:?}");
        }
        let bluetooth = playstation::release_report(Sony::DualSense, true, 547, false);
        let mut report = bluetooth.clone();
        PadMore::default().exit(&mut report, true);
        assert_eq!(report, bluetooth);
    }

    /// Until the start has run (`ARMED`; never in the tests) every one of the reader's lines
    /// leaves things exactly as they were, and so does each for a DualShock 4 after it.
    #[test]
    fn before_the_start_the_reader_s_lines_do_nothing() {
        assert!(!ARMED.load(Ordering::Relaxed));
        const ID: u64 = 0xFFFF_0000_0000_0001;
        let own = Triggers { left: [1; 11], right: [2; 11] };
        for (kind, bluetooth) in [(Sony::DualSense, false), (Sony::DualSense, true), (Sony::DualShock4, false)] {
            let mut sent = own;
            pad_input(ID, kind, bluetooth, &[0x01; 64]);
            report_due(ID, kind, bluetooth, (0xFF00, 0xFF00), &mut sent);
            assert_eq!(sent, own);
            let report = built(bluetooth, 0xFF00, 0x8000);
            assert_eq!(shape_report(report.clone(), ID, kind, bluetooth), report);
            report_written(ID, kind, true);
            assert_eq!(exit_report(report.clone(), ID, kind, bluetooth), report);
        }
        assert!(known_pad(ID, |_| ()).is_none());
        assert!(!pad_open() && !bluetooth_pad_open());
        #[cfg(windows)]
        assert!(!play_bluetooth());
    }

    #[test]
    fn a_pad_s_state_is_kept_by_its_connection_and_forgotten_when_long_silent() {
        const A: u64 = 0xFFFF_0000_0000_00A0;
        const B: u64 = 0xFFFF_0000_0000_00B0;
        with_pad(A, 1000, |pad| pad.sent_mode = Some(true));
        assert_eq!(with_pad(A, 1500, |pad| (pad.seen, pad.sent_mode)), (1000, Some(true)));
        // Another pad comes while A has been silent for less than the limit: A stays.
        with_pad(B, 1000 + FORGET_MS - 1, |_| ());
        assert!(known_pad(A, |_| ()).is_some());
        lock_pads().retain(|pad| pad.id != B);
        // And once it has been silent for longer, it goes when the next one comes.
        with_pad(B, 1000 + FORGET_MS, |_| ());
        assert!(known_pad(A, |_| ()).is_none());
        lock_pads().retain(|pad| pad.id != B);
    }

    // The start, on a stand-in for the title's image.

    /// Address space of the title's size, of which only the pages named are there (as code that
    /// can be read and written).
    #[cfg(windows)]
    pub(super) struct StandIn {
        pub base: usize,
        pub size: usize,
        pages: Vec<usize>,
    }

    #[cfg(windows)]
    impl StandIn {
        const PAGE: usize = 0x1000;

        /// With the pages that hold the offsets `within`.
        pub(super) fn new(within: &[usize]) -> StandIn {
            use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc};
            let size = 0xB00_0000;
            let mut pages: Vec<usize> = within.iter().map(|at| at & !(Self::PAGE - 1)).collect();
            pages.sort_unstable();
            pages.dedup();
            assert!(pages.iter().all(|page| page + Self::PAGE <= size));
            // SAFETY: address space of ours, and in it the pages named.
            unsafe {
                let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_NOACCESS) as usize;
                assert_ne!(base, 0, "no address space for the stand-in image");
                for page in &pages {
                    assert!(!VirtualAlloc((base + page) as *const _, Self::PAGE, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
                }
                StandIn { base, size, pages }
            }
        }

        fn there(&self, at: usize, len: usize) -> bool {
            (at..at + len.max(1)).step_by(Self::PAGE).chain([at + len.max(1) - 1]).all(|byte| self.pages.contains(&(byte & !(Self::PAGE - 1))))
        }

        pub(super) fn put(&self, at: usize, bytes: &[u8]) {
            assert!(self.there(at, bytes.len()), "title+{at:#x} is not in the stand-in image");
            // SAFETY: pages of ours, by the check in front.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + at) as *mut u8, bytes.len()) };
        }

        pub(super) fn get(&self, at: usize, len: usize) -> Vec<u8> {
            assert!(self.there(at, len), "title+{at:#x} is not in the stand-in image");
            // SAFETY: as above.
            unsafe { std::slice::from_raw_parts((self.base + at) as *const u8, len) }.to_vec()
        }

        /// Every byte of the pages that are there.
        pub(super) fn bytes(&self) -> Vec<u8> {
            self.pages.iter().flat_map(|&page| self.get(page, Self::PAGE)).collect()
        }

        /// The image offsets of the bytes that are not what they were in `before`.
        pub(super) fn changed(&self, before: &[u8]) -> Vec<usize> {
            let now = self.bytes();
            assert_eq!(now.len(), before.len());
            (0..now.len()).filter(|&i| now[i] != before[i]).map(|i| self.pages[i / Self::PAGE] + i % Self::PAGE).collect()
        }
    }

    #[cfg(windows)]
    impl Drop for StandIn {
        fn drop(&mut self) {
            use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
            // SAFETY: the reservation made in `new`.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    /// A stand-in image that holds this build's bytes at every site of the feel and the speaker.
    #[cfg(windows)]
    fn whole_stand_in() -> StandIn {
        let mut pages = feel::stand_in_pages();
        pages.extend(speaker::stand_in_pages());
        let image = StandIn::new(&pages);
        feel::stand_in_fill(&image);
        speaker::stand_in_fill(&image);
        image
    }

    #[cfg(windows)]
    const ALL_THERE: Found = Found { hooked: true, pads_read: true, mod_loaded: false };

    /// Each switch's off value, and each thing the start can find that rules a part out, leaves
    /// every byte of the image as it was. (What is placed with a switch on is in `feel`'s and
    /// `speaker`'s own tests; the police radio's off value is in `speaker`'s.)
    #[cfg(windows)]
    #[test]
    fn off_values_write_no_byte_of_the_title_s_code() {
        let image = whole_stand_in();
        let before = image.bytes();
        let nothing = Done { deferred: false, feel_wanted: false, feel: feel::Placed::default(), speaker: None };
        let no_probe = || -> bool { panic!("no pad probe is needed for this") };
        // SAFETY (all of these): the stand-in image, which no code runs in.
        for off in ["0", "off", "FALSE", " no "] {
            let asked = Asked::read(|name| matches!(name, "CMAC_DS_PS5_FEEL" | "CMAC_DS_SPEAKER").then(|| off.to_owned()));
            assert_eq!(unsafe { place(image.base, image.size, &asked, ALL_THERE, no_probe) }, nothing, "{off:?}");
            assert_eq!(image.bytes(), before, "{off:?}");
        }
        // Everything switched on by hand, but the mod is loaded: all of it is the mod's.
        let on = Asked::read(|name| name.starts_with("CMAC_DS_").then(|| "1".to_owned()));
        assert!(on.speaker && on.radio && feel::wanted(on.feel.as_deref(), no_probe));
        let found = Found { mod_loaded: true, ..ALL_THERE };
        assert_eq!(unsafe { place(image.base, image.size, &on, found, no_probe) }, Done { deferred: true, ..nothing });
        assert_eq!(image.bytes(), before);
        // `CMAC_DUALSENSE=0` (no PlayStation pad is read) and no mixer hook (`CMAC_DS_HAPTICS=0`):
        // neither the feel, though asked for by hand, nor the speaker.
        let found = Found { hooked: false, pads_read: false, mod_loaded: false };
        assert_eq!(unsafe { place(image.base, image.size, &on, found, no_probe) }, nothing);
        assert_eq!(image.bytes(), before);
        // Not set, and no PlayStation pad at the start: no feel (the speaker switched off here).
        let auto = Asked::read(|name| (name == "CMAC_DS_SPEAKER").then(|| "0".to_owned()));
        assert_eq!(unsafe { place(image.base, image.size, &auto, ALL_THERE, || false) }, nothing);
        assert_eq!(image.bytes(), before);
    }

    /// In a process of its own (what is placed keeps its addresses for the process): as More
    /// Better ships it (with the speaker on), with a PlayStation pad there at the start, the ten
    /// sites are written and no other byte; without a pad the speaker's six alone. As CMAC ships
    /// it (the speaker off, 2026-12-23) the speaker's are left alone.
    #[cfg(windows)]
    #[test]
    fn the_speaker_and_the_feel_write_their_ten_sites_and_nothing_else() {
        const CHILD: &str = "CMAC_TEST_DS_MORE_DEFAULTS";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("1 passed;"), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        let image = whole_stand_in();
        let before = image.bytes();
        // SAFETY: the stand-in image, which no code runs in.
        let done = unsafe { place(image.base, image.size, &Asked::read(|_| None), ALL_THERE, || false) };
        assert_eq!(done, Done { deferred: false, feel_wanted: false, feel: feel::Placed::default(), speaker: None });
        assert!(image.changed(&before).is_empty(), "nothing asked for, nothing written");
        drop(image);

        let defaults = Asked::read(|name| (name == "CMAC_DS_SPEAKER").then(|| "1".to_owned()));
        let speaker_sites: Vec<usize> = speaker::WRITTEN.iter().flat_map(|&(_, at, len, _)| at..at + len).collect();
        let feel_sites: Vec<usize> = feel::WRITTEN.iter().flat_map(|&(_, at, len)| at..at + len).collect();

        let image = whole_stand_in();
        let before = image.bytes();
        // SAFETY: the stand-in image, which no code runs in.
        let done = unsafe { place(image.base, image.size, &defaults, ALL_THERE, || false) };
        assert_eq!(done, Done { deferred: false, feel_wanted: false, feel: feel::Placed::default(), speaker: Some(Ok(())) });
        let changed = image.changed(&before);
        assert!(!changed.is_empty() && changed.iter().all(|at| speaker_sites.contains(at)), "{changed:x?}");
        drop(image);

        let image = whole_stand_in();
        let before = image.bytes();
        // SAFETY: as above.
        let done = unsafe { place(image.base, image.size, &defaults, ALL_THERE, || true) };
        let all = feel::Placed { gain: true, engine: true, shake: true, differs: [false; 4] };
        assert_eq!(done, Done { deferred: false, feel_wanted: true, feel: all, speaker: Some(Ok(())) });
        let changed = image.changed(&before);
        assert!(changed.iter().all(|at| speaker_sites.contains(at) || feel_sites.contains(at)), "{changed:x?}");
        for (name, at, len) in feel::WRITTEN.into_iter().chain(speaker::WRITTEN.map(|(name, at, len, _)| (name, at, len))) {
            assert!(changed.iter().any(|&c| c >= at && c < at + len), "{name} was not written");
        }
    }

    /// The ten sites this module writes and the one `haptics.rs` writes share no byte.
    #[test]
    fn the_written_sites_share_no_byte() {
        let mut sites: Vec<(&str, usize, usize)> = feel::WRITTEN.to_vec();
        sites.extend(speaker::WRITTEN.map(|(name, at, len, _)| (name, at, len)));
        sites.push(("the mixer's output step", super::super::OUTPUT_STEP, super::super::OUTPUT_PROLOGUE.len()));
        assert_eq!(sites.len(), 11);
        for (i, a) in sites.iter().enumerate() {
            for b in &sites[i + 1..] {
                assert!(a.1 + a.2 <= b.1 || b.1 + b.2 <= a.1, "{} and {} share bytes", a.0, b.0);
            }
        }
    }
}
