//! The game's music, for the fish's glow (2026-12-12, the user: "can we make
//! the fish glow? and in future can we make it glow with a background launch
//! so we launch game and it glows in line with music then glows normally for
//! all builds?").
//!
//! From PLAY ([`listen`]), a thread of its own reads how loud the game is from
//! the per-app meters Windows keeps for its volume mixer: each sound session's
//! `IAudioMeterInformation`, a peak level and nothing else (no sound is
//! recorded or kept). It reads the sessions of the game's process and of the
//! processes it starts (`larp.exe` on Larp+, `mudskipper.exe play` on
//! Mudskipper's engine: the same on both engines), on every active output
//! device, about 60 times a second, for the first [`LISTEN_MS`] of the run or
//! until the game ends. The level is shaped to jump up with a beat and fall
//! back gently ([`Shape`]), and how much the glow follows it eases in while
//! the game is making sound and out again when it is quiet, the time is up or
//! the game has ended ([`heard`]): the glow is its breath again then.
//!
//! The launcher's opening tune (2026-12-12, the user: "we have a launcher
//! theme opening tune ... need it to work with the mudskipper fish to glow
//! ... intergrate into launcher so when you open it it opens and the tune
//! plays along side it, not too loud just okay"): [`theme`] decodes it with
//! Windows' Media Foundation, plays it about 10 dB under its master with
//! `PlaySound`, and the glow follows its own samples in time with the sound,
//! on a fixed scale so the tune's volume automation (the user's screenshot of
//! it) shows: dim at the quiet start, rising with it, bright with the beat
//! while it holds, fading with it. A PLAY ends it.

use std::sync::OnceLock;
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
    /// The top stays where it was set ([`Shape::fixed`], the opening tune's):
    /// the level then follows the sound's own rise and fall.
    fixed: bool,
    /// The level, 0.0 to 1.0.
    level: f32,
    /// How long the sound has been quiet, ms.
    quiet: f32,
}

impl Shape {
    fn new() -> Shape {
        Shape { top: TOP_FLOOR_DB, fixed: false, level: 0.0, quiet: f32::INFINITY }
    }

    /// A shape measured from `top` (dB) always: for a sound whose loudest is
    /// known (the opening tune, 2026-12-12).
    fn fixed(top: f32) -> Shape {
        Shape { top, fixed: true, ..Shape::new() }
    }

    /// The level after a meter's `peak` (0.0 to 1.0) read `dt` ms after the
    /// last.
    fn next(&mut self, peak: f32, dt: f32) -> f32 {
        let db = if peak > 1e-5 { 20.0 * peak.log10() } else { -100.0 };
        self.top = if self.fixed {
            self.top
        } else if db > self.top {
            db
        } else {
            (self.top - TOP_FALLS_DB * dt / 1000.0).max(TOP_FLOOR_DB)
        };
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

/// `mix` eased toward `to` over `dt` ms: in over `ease_in` ms ([`EASE_IN_MS`]
/// for the game, [`THEME_EASE_IN_MS`] for the opening tune), out over
/// [`EASE_OUT_MS`], at an even pace.
fn ease(mix: f32, to: f32, dt: f32, ease_in: f32) -> f32 {
    if to > mix { (mix + dt / ease_in).min(to) } else { (mix - dt / EASE_OUT_MS).max(to) }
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
/// until the glow has eased back. It goes on from where the glow is (a PLAY
/// during the opening tune hands over without a jump). `true` where a newer
/// listening took over.
fn follow(generation: u64, mut shape: Shape, ease_in: f32, mut peak: impl FnMut() -> Option<f32>) -> bool {
    let mut last = Instant::now();
    let mut mix = f32::from_bits(MIX.load(Ordering::Relaxed));
    shape.level = f32::from_bits(LEVEL.load(Ordering::Relaxed));
    loop {
        if GENERATION.load(Ordering::Acquire) != generation {
            return true;
        }
        let now = peak();
        let dt = last.elapsed().as_secs_f32() * 1000.0;
        last = Instant::now();
        let level = shape.next(now.unwrap_or(0.0), dt);
        mix = ease(mix, if now.is_some() && shape.sounding() { 1.0 } else { 0.0 }, dt, ease_in);
        LEVEL.store(level.to_bits(), Ordering::Relaxed);
        MIX.store(mix.to_bits(), Ordering::Relaxed);
        if now.is_none() && mix <= 0.0 {
            return false;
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
        // (Through `follow` since 2026-12-12, shared with the opening tune.)
        let mut meters = Meters::new();
        let (began, mut looked) = (Instant::now(), None::<Instant>);
        follow(generation, Shape::new(), EASE_IN_MS, || {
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

/// The launcher's opening tune (2026-12-12): nine seconds made for
/// Mudskipper, as its 320 kbps MP3 (a ninth of its WAV's size, and as good
/// to the ear), its tag taken off (`docs/asset-policy.md`).
const THEME: &[u8] = include_bytes!("../../assets/launcher-theme.mp3");
/// How loud it plays: about 10 dB under its master, whose peaks reach
/// -0.8 dBFS and loudest stretch -11 dB RMS (the user: "not too loud just
/// okay").
const THEME_GAIN: f32 = 0.32;
/// The tune's top for the glow, dB: about its loudest peaks. Measured from
/// it and not from the loudest of late, the glow follows the tune's own
/// volume automation.
const THEME_TOP_DB: f32 = -2.0;
/// How long the glow takes to go over to the tune, ms.
const THEME_EASE_IN_MS: f32 = 400.0;
/// From a sample handed to Windows to its sound, about, ms: the glow is that
/// far behind the samples.
const THEME_LATENCY_MS: u64 = 60;
/// The tune's peaks are kept for each this many ms.
const BLOCK_MS: u64 = 10;
/// The tune as a WAV in memory, which Windows plays from: made once, kept
/// for the life of the launcher.
static THEME_WAV: OnceLock<Vec<u8>> = OnceLock::new();

/// Decoded sound: 16-bit samples, the channels interleaved.
struct Pcm {
    rate: u32,
    channels: u16,
    samples: Vec<i16>,
}

/// Plays the opening tune ([`THEME`]) as the launcher opens, on a thread of
/// its own, the glow following it (2026-12-12). A PLAY ([`listen`]) ends it.
pub(super) fn theme() {
    let generation = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let _ = std::thread::Builder::new().name("launcher theme".into()).spawn(move || play_theme(generation));
}

/// The opening tune's thread ([`theme`]): nothing plays where Windows cannot
/// decode it (an N edition without its media pack).
fn play_theme(generation: u64) {
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FLAGS, SND_MEMORY, SND_NODEFAULT};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::PCWSTR;
    // SAFETY: COM for this thread while the tune is decoded, ended here.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let pcm = decode(THEME);
    if com {
        // SAFETY: as above; `decode` has let go of its interfaces.
        unsafe { CoUninitialize() };
    }
    let Some(pcm) = pcm else { return };
    let peaks = block_peaks(&pcm);
    let wav = THEME_WAV.get_or_init(|| wav_of(&pcm, THEME_GAIN));
    if GENERATION.load(Ordering::Acquire) != generation {
        return;
    }
    // SAFETY: a WAV in memory that lives as long as the launcher
    // ([`THEME_WAV`]), played as it plays a sound of its own.
    let playing = unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_FLAGS(SND_MEMORY.0 | SND_ASYNC.0 | SND_NODEFAULT.0)) };
    if !playing.as_bool() {
        return;
    }
    let began = Instant::now();
    let taken = follow(generation, Shape::fixed(THEME_TOP_DB), THEME_EASE_IN_MS, || {
        peak_at(&peaks, (began.elapsed().as_millis() as u64).saturating_sub(THEME_LATENCY_MS))
    });
    if taken {
        // SAFETY: stops the sound the launcher plays (the game is starting).
        unsafe {
            let _ = PlaySoundW(PCWSTR::null(), None, SND_FLAGS(0));
        }
    }
}

/// `mp3` decoded by Windows' Media Foundation to 16-bit samples; `None`
/// where it cannot be. COM must be started on the thread.
fn decode(mp3: &[u8]) -> Option<Pcm> {
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFSample, MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_VERSION, MFAudioFormat_PCM, MFCreateMFByteStreamOnStream, MFCreateMediaType, MFCreateSourceReaderFromByteStream, MFMediaType_Audio, MFSTARTUP_LITE, MFShutdown,
        MFStartup,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;
    // SAFETY: Media Foundation started and ended here, its interfaces let go
    // inside (`read` returns before `MFShutdown`); each buffer is read while
    // locked, for the length it gives.
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE).ok()?;
        let read = || -> Option<Pcm> {
            let stream = SHCreateMemStream(Some(mp3))?;
            let bytes = MFCreateMFByteStreamOnStream(&stream).ok()?;
            let reader = MFCreateSourceReaderFromByteStream(&bytes, None::<&IMFAttributes>).ok()?;
            let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let want = MFCreateMediaType().ok()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).ok()?;
            want.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).ok()?;
            reader.SetCurrentMediaType(audio, None, &want).ok()?;
            let got = reader.GetCurrentMediaType(audio).ok()?;
            let rate = got.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).ok()?;
            let channels = got.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).ok()?;
            if got.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE).ok()? != 16 || rate == 0 || !(1..=8).contains(&channels) {
                return None;
            }
            let mut raw = Vec::new();
            loop {
                let (mut flags, mut sample) = (0u32, None::<IMFSample>);
                reader.ReadSample(audio, 0, None, Some(&raw mut flags), None, Some(&raw mut sample)).ok()?;
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer().ok()?;
                    let (mut at, mut len) = (std::ptr::null_mut(), 0u32);
                    buffer.Lock(&mut at, None, Some(&raw mut len)).ok()?;
                    if !at.is_null() {
                        raw.extend_from_slice(std::slice::from_raw_parts(at, len as usize));
                    }
                    let _ = buffer.Unlock();
                }
                // (A minute of sound at most: the tune is nine seconds.)
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || raw.len() > (rate * channels * 2 * 60) as usize {
                    break;
                }
            }
            let samples: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            (!samples.is_empty()).then_some(Pcm { rate, channels: channels as u16, samples })
        };
        let pcm = read();
        let _ = MFShutdown();
        pcm
    }
}

/// The loudest sample of every [`BLOCK_MS`] of `pcm`, 0.0 to 1.0.
fn block_peaks(pcm: &Pcm) -> Vec<f32> {
    let each = ((pcm.rate as u64 * BLOCK_MS / 1000) as usize * usize::from(pcm.channels)).max(1);
    pcm.samples.chunks(each).map(|block| block.iter().map(|&s| f32::from(s).abs() / 32768.0).fold(0.0, f32::max)).collect()
}

/// The tune's peak `ms` into it (the last two blocks: a read every 16 ms
/// misses none), `None` past its end.
fn peak_at(peaks: &[f32], ms: u64) -> Option<f32> {
    let i = (ms / BLOCK_MS) as usize;
    let now = *peaks.get(i)?;
    Some(now.max(peaks[i.saturating_sub(1)]))
}

/// `pcm` as a 16-bit WAV file in memory, each sample times `gain`.
fn wav_of(pcm: &Pcm, gain: f32) -> Vec<u8> {
    let data = (pcm.samples.len() * 2) as u32;
    let align = pcm.channels * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&pcm.channels.to_le_bytes());
    out.extend_from_slice(&pcm.rate.to_le_bytes());
    out.extend_from_slice(&(pcm.rate * u32::from(align)).to_le_bytes());
    out.extend_from_slice(&align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for &s in &pcm.samples {
        out.extend_from_slice(&((f32::from(s) * gain).round() as i16).to_le_bytes());
    }
    out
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
            mix = ease(mix, 1.0, 16.0, EASE_IN_MS);
        }
        assert_eq!(mix, 1.0);
        mix = ease(mix, 0.0, EASE_IN_MS, EASE_IN_MS);
        assert!(mix > 0.5, "out is slower than in: {mix}");
        mix = ease(mix, 0.0, EASE_OUT_MS, EASE_IN_MS);
        assert_eq!(mix, 0.0);
        assert_eq!(ease(0.0, 1.0, THEME_EASE_IN_MS, THEME_EASE_IN_MS), 1.0, "the tune's own ease in");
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
    fn the_tunes_shape_follows_its_own_rise_and_fall() {
        // A quiet start at about -30 dB stays dim on the tune's fixed scale
        // (the game's shape would lift it to its loudest of late), the hold
        // at about -4 dB is bright, and the fade dims it again.
        let (mut tune, mut game) = (Shape::fixed(THEME_TOP_DB), Shape::new());
        let quiet = (feed(&mut tune, 0.03, 1_500), feed(&mut game, 0.03, 1_500));
        assert!(quiet.0 < 0.25 && quiet.1 > 0.6, "quiet start: tune {}, game {}", quiet.0, quiet.1);
        let hold = feed(&mut tune, 0.6, 1_000);
        assert!(hold > 0.85, "{hold}");
        let fade = feed(&mut tune, 0.01, 1_000);
        assert!(fade < 0.1, "{fade}");
    }

    #[test]
    fn the_tune_becomes_a_quieter_wav_and_its_peaks_are_found_in_time() {
        // 4 ms of stereo at 1 kHz: then 10 ms blocks hold 20 samples.
        let pcm = Pcm { rate: 1_000, channels: 2, samples: (0..60).map(|i| if i == 25 { -32_768 } else if i < 20 { 1_000 } else { 0 }).collect() };
        let wav = wav_of(&pcm, 0.5);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 120);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 2, "channels");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 1_000, "rate");
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 4_000, "bytes a second");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 120);
        assert_eq!(i16::from_le_bytes([wav[44], wav[45]]), 500, "half as loud");
        let peaks = block_peaks(&pcm);
        assert_eq!(peaks.len(), 3);
        assert!((peaks[0] - 1_000.0 / 32_768.0).abs() < 1e-6 && peaks[1] == 1.0 && peaks[2] == 0.0);
        assert_eq!(peak_at(&peaks, 0), Some(peaks[0]));
        assert_eq!(peak_at(&peaks, 25), Some(1.0), "the block before counts too");
        assert_eq!(peak_at(&peaks, 30), None, "past the end");
    }

    #[test]
    fn the_opening_tune_decodes_to_nine_seconds_that_rise_hold_and_fade() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
        // SAFETY: COM for this test's thread, ended below.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let pcm = decode(THEME);
        if com {
            // SAFETY: as above.
            unsafe { CoUninitialize() };
        }
        // (A Windows without Media Foundation, as some servers are, plays no
        // tune: nothing to look at then.)
        let Some(pcm) = pcm else {
            eprintln!("Media Foundation could not decode the tune here");
            return;
        };
        let seconds = pcm.samples.len() as f32 / pcm.channels as f32 / pcm.rate as f32;
        assert!((8.9..9.3).contains(&seconds) && pcm.channels == 2, "{seconds} s, {} channels", pcm.channels);
        // Its volume automation: quiet in its first half second, loud from
        // about 2.5 s to 6 s, faded out by 8 s.
        let peaks = block_peaks(&pcm);
        let loudest = |from: f32, to: f32| peaks[(from * 100.0) as usize..(to * 100.0) as usize].iter().copied().fold(0.0, f32::max);
        assert!(loudest(0.0, 0.5) < 0.2 && loudest(2.5, 6.0) > 0.6 && loudest(8.0, 8.9) < 0.05, "{} {} {}", loudest(0.0, 0.5), loudest(2.5, 6.0), loudest(8.0, 8.9));
        // Played about 10 dB under: its loudest sample near a third.
        let wav = wav_of(&pcm, THEME_GAIN);
        let top = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap_or(0);
        assert!((8_000..12_000).contains(&top), "{top}");
    }

    #[test]
    fn nothing_is_heard_before_play() {
        // (No listening in the tests: the mix is 0.)
        if GENERATION.load(Ordering::Acquire) == 0 {
            assert_eq!(heard(), None);
        }
    }
}
