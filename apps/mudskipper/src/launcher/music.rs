//! The game's music, for the fish's glow (2026-12-12): it glows
//! with the music while the game runs, and slowly by itself otherwise.
//!
//! From PLAY ([`listen`]), a thread of its own reads how loud the game is from
//! the per-app meters Windows keeps for its volume mixer: each sound session's
//! `IAudioMeterInformation`, a peak level and nothing else (no sound is
//! recorded or kept). It reads the sessions of the game's process and of the
//! processes it starts (`cmac.exe` on CMAC, `mudskipper.exe play` on
//! Mudskipper's engine: the same on both engines), on every active output
//! device, about 60 times a second, for the first [`LISTEN_MS`] of the run or
//! until the game ends. The level is shaped to jump up with a beat and fall
//! back gently ([`Shape`]), and how much the glow follows it eases in while
//! the game is making sound and out again when it is quiet, the time is up or
//! the game has ended ([`heard`]): the glow is its breath again then.
//!
//! (The launcher's opening tune, of 2026-12-12, went on 2026-12-28 with the
//! rest of the opening: the launcher makes no sound of its own.)

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How long after PLAY the glow follows the game's sound: the start, the
/// studio logos and the title's music.
const LISTEN_MS: u64 = 180_000;
/// How long the glow takes to go over to the music, and back to its breath.
const EASE_IN_MS: f32 = 1_200.0;
const EASE_OUT_MS: f32 = 3_000.0;
/// How often the meters are read, and how often the game's sessions are
/// looked for again (a game opens its sound some seconds in, and may open
/// more sessions later).
const READ_EVERY: Duration = Duration::from_millis(16);
const LOOK_EVERY: Duration = Duration::from_millis(1_000);

/// The level's window under the loudest of late, in dB: a sound this far
/// below it is 0, at it 1.
const RANGE_DB: f32 = 24.0;
/// How fast the loudest of late falls back, dB a second, and its floor.
const TOP_FALLS_DB: f32 = 3.0;
const TOP_FLOOR_DB: f32 = -30.0;
/// Under this the game counts as quiet, dB.
const QUIET_DB: f32 = -50.0;
/// Quiet this long, ms: the glow goes back to its breath.
const QUIET_MS: f32 = 2_000.0;
/// How fast the level follows a louder sound and a softer one (ms to about
/// two thirds of the way).
const ATTACK_MS: f32 = 35.0;
const RELEASE_MS: f32 = 280.0;

/// The shaped level and how much the glow follows it, as `f32` bits.
static LEVEL: AtomicU32 = AtomicU32::new(0);
static MIX: AtomicU32 = AtomicU32::new(0);
/// Which listening is the latest: a new PLAY ends the one before.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// What the glow hears now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Heard {
    /// The game's sound shaped, 0.0 to 1.0.
    pub(super) level: f32,
    /// How much the glow follows it: 0.0 its breath, 1.0 the music.
    pub(super) weight: f32,
}

/// What the glow hears now; `None` where it follows nothing (no PLAY yet, the
/// game quiet, or the listening over and eased back).
pub(super) fn heard() -> Option<Heard> {
    let mix = f32::from_bits(MIX.load(Ordering::Relaxed));
    (mix > 0.0).then(|| Heard { level: f32::from_bits(LEVEL.load(Ordering::Relaxed)), weight: smooth(mix) })
}

/// The ease of `x` (0 to 1): slow at both ends.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The meter's peaks shaped into the glow's level: in dB under the loudest
/// of late (so a quiet title's music pulses as well as a loud one's), up at
/// once with a beat and down gently.
#[derive(Debug)]
struct Shape {
    /// The loudest of late, dB.
    top: f32,
    /// The level, 0.0 to 1.0.
    level: f32,
    /// How long the sound has been quiet, ms.
    quiet: f32,
}

impl Shape {
    fn new() -> Shape {
        Shape { top: TOP_FLOOR_DB, level: 0.0, quiet: f32::INFINITY }
    }

    /// The level after a meter's `peak` (0.0 to 1.0) read `dt` ms after the
    /// last.
    fn next(&mut self, peak: f32, dt: f32) -> f32 {
        let db = if peak > 1e-5 { 20.0 * peak.log10() } else { -100.0 };
        self.top = if db > self.top { db } else { (self.top - TOP_FALLS_DB * dt / 1000.0).max(TOP_FLOOR_DB) };
        let to = ((db - (self.top - RANGE_DB)) / RANGE_DB).clamp(0.0, 1.0);
        let tau = if to > self.level { ATTACK_MS } else { RELEASE_MS };
        self.level += (to - self.level) * (1.0 - (-dt / tau).exp());
        self.quiet = if db > QUIET_DB { 0.0 } else { self.quiet + dt };
        self.level
    }

    /// Whether the game has made sound lately.
    fn sounding(&self) -> bool {
        self.quiet < QUIET_MS
    }
}

/// `mix` eased toward `to` over `dt` ms: in over [`EASE_IN_MS`], out over
/// [`EASE_OUT_MS`], at an even pace.
fn ease(mix: f32, to: f32, dt: f32) -> f32 {
    if to > mix { (mix + dt / EASE_IN_MS).min(to) } else { (mix - dt / EASE_OUT_MS).max(to) }
}

/// `root` and every process started from it, by `(process, parent)` pairs.
fn tree(root: u32, pairs: &[(u32, u32)]) -> Vec<u32> {
    let mut all = vec![root];
    let mut i = 0;
    while i < all.len() {
        let parent = all[i];
        for &(process, of) in pairs {
            if of == parent && process != 0 && !all.contains(&process) {
                all.push(process);
            }
        }
        i += 1;
    }
    all
}

/// Every process now, as `(process, parent)`.
fn processes() -> Vec<(u32, u32)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    let mut pairs = Vec::new();
    // SAFETY: a snapshot of ours, read with an entry sized as Windows asks
    // and closed here.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return pairs;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more {
            pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    pairs
}

/// The meters of the game's sound sessions.
struct Meters {
    devices: windows::Win32::Media::Audio::IMMDeviceEnumerator,
    meters: Vec<windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation>,
}

impl Meters {
    /// The devices' list, on a thread that has COM; `None` where Windows
    /// has no sound.
    fn new() -> Option<Meters> {
        use windows::Win32::Media::Audio::MMDeviceEnumerator;
        use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
        // SAFETY: COM is started on this thread ([`run`]).
        let devices = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
        Some(Meters { devices, meters: Vec::new() })
    }

    /// Looks again for the sound sessions of `processes` on every active
    /// output device.
    fn look(&mut self, processes: &[u32]) {
        use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
        use windows::Win32::Media::Audio::{DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, eRender};
        use windows::Win32::System::Com::CLSCTX_ALL;
        use windows::core::Interface;
        let mut found = Vec::new();
        // SAFETY: COM calls on interfaces of ours, on this thread's COM.
        unsafe {
            let Ok(list) = self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return };
            for d in 0..list.GetCount().unwrap_or(0) {
                let Ok(device) = list.Item(d) else { continue };
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let Ok(sessions) = manager.GetSessionEnumerator() else { continue };
                for s in 0..sessions.GetCount().unwrap_or(0) {
                    let Ok(session) = sessions.GetSession(s) else { continue };
                    let Ok(control) = session.cast::<IAudioSessionControl2>() else { continue };
                    if control.GetProcessId().is_ok_and(|p| processes.contains(&p))
                        && let Ok(meter) = session.cast::<IAudioMeterInformation>()
                    {
                        found.push(meter);
                    }
                }
            }
        }
        self.meters = found;
    }

    /// The loudest of the game's sessions now, 0.0 to 1.0.
    fn peak(&self) -> f32 {
        // SAFETY: the meters are live interfaces of ours.
        self.meters.iter().filter_map(|m| unsafe { m.GetPeakValue() }.ok()).fold(0.0, f32::max)
    }
}

/// The game, started as process `pid`, is to be listened to (2026-12-12): a
/// thread of its own follows its sound for the glow until [`LISTEN_MS`] is up
/// or the game ends, then eases the glow back. A listening before it ends.
pub(super) fn listen(pid: u32) {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = std::thread::Builder::new().name("launcher music".into()).spawn(move || run(pid, generation));
}

/// Follows a sound for the glow (2026-12-12): `peak` gives its peak now (0.0
/// to 1.0), `None` once it is over; the level and the weight go to [`heard`]
/// until the glow has eased back, or a newer listening takes over. It goes on
/// from where the glow is.
fn follow(generation: u64, mut peak: impl FnMut() -> Option<f32>) {
    let (mut shape, mut last) = (Shape::new(), Instant::now());
    let mut mix = f32::from_bits(MIX.load(Ordering::Relaxed));
    shape.level = f32::from_bits(LEVEL.load(Ordering::Relaxed));
    loop {
        if GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        let now = peak();
        let dt = last.elapsed().as_secs_f32() * 1000.0;
        last = Instant::now();
        let level = shape.next(now.unwrap_or(0.0), dt);
        mix = ease(mix, if now.is_some() && shape.sounding() { 1.0 } else { 0.0 }, dt);
        LEVEL.store(level.to_bits(), Ordering::Relaxed);
        MIX.store(mix.to_bits(), Ordering::Relaxed);
        if now.is_none() && mix <= 0.0 {
            return;
        }
        std::thread::sleep(READ_EVERY);
    }
}

/// The listening thread ([`listen`]).
fn run(pid: u32, generation: u64) {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: COM for this thread, ended below; the game's process handle is
    // ours, closed below (null where it cannot be opened: then only the time
    // ends the listening).
    let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let game = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    let ended = || !game.is_null() && unsafe { WaitForSingleObject(game, 0) } == WAIT_OBJECT_0;
    {
        let mut meters = Meters::new();
        let (began, mut looked) = (Instant::now(), None::<Instant>);
        follow(generation, || {
            if began.elapsed() >= Duration::from_millis(LISTEN_MS) || ended() {
                return None;
            }
            let m = meters.as_mut()?;
            if looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
                m.look(&tree(pid, &processes()));
                looked = Some(Instant::now());
            }
            Some(m.peak())
        });
    }
    // SAFETY: as above.
    unsafe {
        if !game.is_null() {
            CloseHandle(game);
        }
        if started {
            CoUninitialize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds `shape` a peak a frame (16 ms) for `ms`: the level reached.
    fn feed(shape: &mut Shape, peak: f32, ms: u32) -> f32 {
        let mut level = 0.0;
        for _ in 0..ms / 16 {
            level = shape.next(peak, 16.0);
        }
        level
    }

    #[test]
    fn a_beat_lifts_the_level_at_once_and_it_falls_back_gently() {
        let mut shape = Shape::new();
        // Music at about -20 dB with a beat at about -6 dB twice a second.
        for _ in 0..5 {
            feed(&mut shape, 0.5, 96);
            feed(&mut shape, 0.1, 400);
        }
        let low = shape.level;
        let up = feed(&mut shape, 0.5, 96);
        assert!(up > low + 0.3, "a beat shows within a tenth of a second: {low} to {up}");
        let after = feed(&mut shape, 0.1, 160);
        assert!(after < up && after > low, "it falls back gently: {up} to {after}");
        assert!(shape.sounding());
    }

    #[test]
    fn a_quiet_title_pulses_as_well_as_a_loud_one() {
        // The same music 20 dB quieter reaches about the same levels once the
        // loudest of late has followed it down.
        let (mut loud, mut soft) = (Shape::new(), Shape::new());
        for _ in 0..20 {
            feed(&mut loud, 0.5, 400);
            feed(&mut loud, 0.1, 400);
            feed(&mut soft, 0.05, 400);
            feed(&mut soft, 0.01, 400);
        }
        let (a, b) = (feed(&mut loud, 0.5, 200), feed(&mut soft, 0.05, 200));
        assert!((a - b).abs() < 0.15, "loud {a}, soft {b}");
    }

    #[test]
    fn silence_is_quiet_after_two_seconds() {
        let mut shape = Shape::new();
        assert!(!shape.sounding(), "nothing heard yet");
        feed(&mut shape, 0.3, 500);
        assert!(shape.sounding());
        feed(&mut shape, 0.0, 1_500);
        assert!(shape.sounding(), "a short pause is still the music");
        let level = feed(&mut shape, 0.0, 1_000);
        assert!(!shape.sounding() && level < 0.05, "{level}");
    }

    #[test]
    fn the_mix_eases_in_quickly_and_out_slowly() {
        let mut mix = 0.0;
        for _ in 0..(EASE_IN_MS as u32 / 16 + 1) {
            mix = ease(mix, 1.0, 16.0);
        }
        assert_eq!(mix, 1.0);
        mix = ease(mix, 0.0, EASE_IN_MS);
        assert!(mix > 0.5, "out is slower than in: {mix}");
        mix = ease(mix, 0.0, EASE_OUT_MS);
        assert_eq!(mix, 0.0);
        assert_eq!(smooth(0.0), 0.0);
        assert_eq!(smooth(1.0), 1.0);
        assert!((smooth(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_games_tree_is_it_and_what_it_started() {
        // 10 started 11 and 12; 12 started 13; 20 is another program, and a
        // process whose parent is itself (0, the idle process) is not looped on.
        let pairs = [(0, 0), (10, 1), (11, 10), (12, 10), (13, 12), (20, 1)];
        let mut all = tree(10, &pairs);
        all.sort_unstable();
        assert_eq!(all, [10, 11, 12, 13]);
        assert_eq!(tree(99, &pairs), [99], "a game already gone is only itself");
    }

    #[test]
    fn nothing_is_heard_before_play() {
        // (No listening in the tests: the mix is 0.)
        if GENERATION.load(Ordering::Acquire) == 0 {
            assert_eq!(heard(), None);
        }
    }
}
