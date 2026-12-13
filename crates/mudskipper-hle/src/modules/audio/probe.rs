//! The title's audio device as its own flags say, each second
//! (`MUD_AUDIO_STALLS`, with `super::timing`'s stall watch; 2026-12-12, the
//! 130 to 160 ms stops of the mix at menu exits and in play). Reads only;
//! nothing of the title is changed.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets; the
//! decompile, `claude-tools/decomp-plan`):
//!
//! - The audio device object (its pointer at +0xa924088) runs its mix
//!   (+0x6d8da0: voices, our coprocessor, Opus and convolution calls, the
//!   results read back) from a "time critical" helper's loop (+0x1e95040,
//!   console processors 8-13), in one of several ways its bytes say:
//!   - **paced by the audio frame ticker** (+0x3cdfa, with +0x3cdfd): before
//!     each mix the loop waits on a semaphore (+0x9aea320) that only the
//!     ticker ("audioFrameTimer", +0x25a57b0, "above normal", 8-13) releases
//!     (through the device's methods +0x58 and +0x60; +0x43ad840 releases it
//!     and counts at +0x1564, likely one of them); the waits begun count at
//!     +0x1560, the mixes after them at +0x156c. The ticker
//!     itself may first wait on its own semaphore (+0xaa414f4 set; +0xaa414f5
//!     while it holds a tick);
//!   - **paced by the output device's event** (+0x3dd84): mix, then wait
//!     for the device (+0x43ae310, at most its period);
//!   - **paced by a timer** with no device (+0x3cdf9; +0x9aea330 set when the
//!     device was not found at start, +0x43ad8b0: the "Fake Audio Mixer").
//! - Each mix is first handed to the job pool (+0x43ae230: the mix job
//!   +0x537f810, the pool's "time critical" worker of console processor 13)
//!   unless +0x1554 is set, the loop sleeping +0x9ae9988 ms (2) and then
//!   taking the mix back if the job had not begun it; +0x9ae9a00 counts the
//!   mixes taken either way.
//!
//! The line, when a flag changed and at least every 10 s: the flags, and per
//! second the mixes taken, the longest time between two of them (looked at
//! every 5 ms), and the ticker's releases and the paced waits and mixes.
//!
//! Each global is found through an instruction of the title that names it
//! (its bytes compared, its displacement checked); another build of the
//! title, and the probe stays off and says so.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::title_stream::Site;

// The globals (image offsets).
const DEVICE: usize = 0xa92_4088;
const NO_DEVICE: usize = 0x9ae_a330;
const MIX_SLEEP_MS: usize = 0x9ae_9988;
const MIXES: usize = 0x9ae_9a00;
const TICKER_WAITS: usize = 0xaa4_14f4;
const TICKER_HOLDS: usize = 0xaa4_14f5;

// The device object's fields (offsets in it).
const BY_TICKER: usize = 0x3_cdfa;
const BY_TICKER_ARMED: usize = 0x3_cdfd;
const BY_DEVICE: usize = 0x3_dd84;
const BY_TIMER: usize = 0x3_cdf9;
const OUTPUT_THREAD: usize = 0x3_cea8;
const MIX_INLINE: usize = 0x1554;
const PACED_WAITS: usize = 0x1560;
const TICKER_RELEASES: usize = 0x1564;
const PACED_MIXES: usize = 0x156c;

const SITES: [Site; 6] = [
    // +0x25a57b0 (the audio frame ticker): mov rax, [device].
    Site { at: 0x25a_57f2, bytes: &[0x48, 0x8b, 0x05, 0x8f, 0xe8, 0x37, 0x08], disp: 3, global: DEVICE },
    // The same: cmp byte [waits], 1 ; mov byte [holds], 1.
    Site { at: 0x25a_57b5, bytes: &[0x80, 0x3d, 0x38, 0xbd, 0x49, 0x08, 0x01], disp: 2, global: TICKER_WAITS },
    Site { at: 0x25a_57cf, bytes: &[0xc6, 0x05, 0x1f, 0xbd, 0x49, 0x08, 0x01], disp: 2, global: TICKER_HOLDS },
    // +0x43adb20 (the mixing helper started): cmp byte [no device], 1.
    Site { at: 0x43a_db25, bytes: &[0x80, 0x3d, 0x04, 0xc8, 0x73, 0x05, 0x01], disp: 2, global: NO_DEVICE },
    // +0x43ae230 (a mix handed to the pool): cmp dword [sleep], 0 ; mov
    // edi, [mixes].
    Site { at: 0x43a_e24c, bytes: &[0x83, 0x3d, 0x35, 0xb7, 0x73, 0x05, 0x00], disp: 2, global: MIX_SLEEP_MS },
    Site { at: 0x43a_e267, bytes: &[0x8b, 0x3d, 0x93, 0xb7, 0x73, 0x05], disp: 2, global: MIXES },
];

/// `n` bytes at `address` of our own process, if they can be read.
fn peek(address: usize, n: usize) -> Option<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if n > 8 || address == 0 {
        return None;
    }
    let mut value = [0u8; 8];
    // SAFETY: the kernel copies at most eight bytes into `value`, and fails
    // where there is nothing to read.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, value.as_mut_ptr().cast(), n, std::ptr::null_mut())
    };
    (ok != 0).then(|| u64::from_le_bytes(value))
}

/// Whether every site's bytes are the title's (the first that is not, if one).
fn verify(base: usize) -> Result<(), usize> {
    for site in &SITES {
        let same = site.bytes.iter().enumerate().all(|(i, &b)| peek(base + site.at + i, 1) == Some(u64::from(b)));
        if !same || site.target() != Some(site.global) {
            return Err(site.at);
        }
    }
    Ok(())
}

/// The device's flags at one look.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Flags {
    device: bool,
    by_ticker: u8,
    by_ticker_armed: u8,
    by_device: u8,
    by_timer: u8,
    output_thread: u8,
    mix_inline: u8,
    no_device: u8,
    mix_sleep_ms: u32,
    ticker_waits: u8,
    ticker_holds: u8,
}

/// The device's counters at one look.
#[derive(Clone, Copy, Default)]
struct Counts {
    mixes: u32,
    paced_waits: u32,
    ticker_releases: u32,
    paced_mixes: u32,
}

fn look(base: usize) -> (Flags, Counts) {
    if base == 0 {
        return (Flags::default(), Counts::default());
    }
    let g = |offset: usize, n: usize| peek(base + offset, n).unwrap_or(0);
    let device = g(DEVICE, 8) as usize;
    let d = |offset: usize, n: usize| if device == 0 { 0 } else { peek(device + offset, n).unwrap_or(0) };
    let flags = Flags {
        device: device != 0,
        by_ticker: d(BY_TICKER, 1) as u8,
        by_ticker_armed: d(BY_TICKER_ARMED, 1) as u8,
        by_device: d(BY_DEVICE, 1) as u8,
        by_timer: d(BY_TIMER, 1) as u8,
        output_thread: d(OUTPUT_THREAD, 1) as u8,
        mix_inline: d(MIX_INLINE, 1) as u8,
        no_device: g(NO_DEVICE, 1) as u8,
        mix_sleep_ms: g(MIX_SLEEP_MS, 4) as u32,
        ticker_waits: g(TICKER_WAITS, 1) as u8,
        ticker_holds: g(TICKER_HOLDS, 1) as u8,
    };
    let counts = Counts {
        mixes: g(MIXES, 4) as u32,
        paced_waits: d(PACED_WAITS, 4) as u32,
        ticker_releases: d(TICKER_RELEASES, 4) as u32,
        paced_mixes: d(PACED_MIXES, 4) as u32,
    };
    (flags, counts)
}

impl Flags {
    fn text(&self) -> String {
        format!(
            "device {} paced by ticker {} (armed {}) by device {} by timer {} (no device {}); output thread {}; \
             mix inline {}, else the pool and a {} ms sleep; ticker waits {} holds {}",
            u8::from(self.device),
            self.by_ticker,
            self.by_ticker_armed,
            self.by_device,
            self.by_timer,
            self.no_device,
            self.output_thread,
            self.mix_inline,
            self.mix_sleep_ms,
            self.ticker_waits,
            self.ticker_holds,
        )
    }
}

/// The last second's line, for the stall watch's (empty before the first).
static LATEST: Mutex<String> = Mutex::new(String::new());

/// The device's flags and the last second's counts, as the last line said
/// them (`super::timing`'s stall watch logs it with each stop).
pub(crate) fn latest() -> String {
    let text = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if text.is_empty() { "not read yet".to_owned() } else { text }
}

/// One second's counts: the mixes, the longest time with none, and the
/// paced handshakes.
#[derive(Default)]
struct Second {
    mixes: u32,
    gap_max: Duration,
    paced_waits: u32,
    ticker_releases: u32,
    paced_mixes: u32,
}

impl Second {
    fn text(&self) -> String {
        format!(
            "last second: {} mixes taken, the longest without one {:.0} ms; paced waits {}, ticker releases {}, \
             paced mixes {}",
            self.mixes,
            self.gap_max.as_secs_f64() * 1000.0,
            self.paced_waits,
            self.ticker_releases,
            self.paced_mixes,
        )
    }
}

/// Starts the probe once, if the title's image is known.
pub(crate) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let Some(base) = crate::runtime::main_image() else {
        return;
    };
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("mudskipper audio device probe".into()).spawn(move || run(base));
        if let Err(e) = spawned {
            tracing::warn!(%e, "audio device probe: its thread did not start");
        }
    });
}

fn run(base: usize) {
    if let Err(at) = verify(base) {
        tracing::info!(
            site = format_args!("{at:#x}"),
            "audio device probe off: the title's bytes there are not the ones expected (another build?)"
        );
        return;
    }
    let (mut logged, mut counts) = look(base);
    let mut logged_at: Option<Instant> = None;
    let mut second = Instant::now();
    let mut last_mix = Instant::now();
    let mut window = Second::default();
    loop {
        std::thread::sleep(Duration::from_millis(5));
        let mixes = peek(base + MIXES, 4).unwrap_or(0) as u32;
        let now = Instant::now();
        if mixes != counts.mixes {
            window.mixes += mixes.wrapping_sub(counts.mixes);
            counts.mixes = mixes;
            last_mix = now;
        }
        window.gap_max = window.gap_max.max(now - last_mix);
        if now - second < Duration::from_secs(1) {
            continue;
        }
        second = now;
        let (flags, now_counts) = look(base);
        window.paced_waits = now_counts.paced_waits.wrapping_sub(counts.paced_waits);
        window.ticker_releases = now_counts.ticker_releases.wrapping_sub(counts.ticker_releases);
        window.paced_mixes = now_counts.paced_mixes.wrapping_sub(counts.paced_mixes);
        counts = Counts { mixes: counts.mixes, ..now_counts };
        let text = format!("{}; {}", flags.text(), window.text());
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = text.clone();
        if due(flags != logged, logged_at.map(|at| now - at)) {
            tracing::info!(device = %text, "audio device: the title's flags and mixes (MUD_AUDIO_STALLS)");
            (logged, logged_at) = (flags, Some(now));
        }
        window = Second::default();
    }
}

/// Whether the second's line is logged: the flags changed, it is the
/// first, or 10 s have passed since the last.
fn due(changed: bool, since: Option<Duration>) -> bool {
    changed || since.is_none_or(|s| s >= Duration::from_secs(10))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_site_names_its_global() {
        for site in &SITES {
            assert_eq!(site.target(), Some(site.global), "{:#x}", site.at);
        }
    }

    #[test]
    fn a_line_when_the_flags_change_and_every_10_s() {
        assert!(due(false, None), "the first");
        assert!(due(true, Some(Duration::from_secs(1))));
        assert!(!due(false, Some(Duration::from_secs(9))));
        assert!(due(false, Some(Duration::from_secs(10))));
    }

    /// No title here: every look reads nothing, and says so plainly.
    #[test]
    fn a_look_without_the_title_is_empty() {
        let (flags, counts) = look(0);
        assert_eq!(flags, Flags::default());
        assert_eq!(counts.mixes, 0);
        assert!(flags.text().starts_with("device 0 "));
        assert_eq!(latest(), "not read yet");
    }
}
