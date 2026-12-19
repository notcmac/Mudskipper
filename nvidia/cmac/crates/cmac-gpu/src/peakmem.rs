//! The most memory this run has held, for the launcher's "Last run" badge
//! on its memory bar (from vodka 0.8.0's launcher, 2026-12-19). The card's
//! own memory in use is kept from the looks the layer takes anyway (no
//! query of its own); the PC's is the system's peak working set, asked once
//! a frame-rate line. A line is said only when either grew by
//! [`STEP`] or more since the last, so a run says a handful of them; the
//! launcher reads the last after the game ends (it never asks during play).
//! Mudskipper's own engine (`mudskipper-gpu`) says the same line.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The most of the card's own memory seen in use, in bytes.
static CARD: AtomicU64 = AtomicU64::new(0);
/// What the last line said: the card's, then the PC's, in bytes.
static SAID: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// The growth that earns a new line.
const STEP: u64 = 64 << 20;

/// Notes the card's own memory in use at a look.
pub(crate) fn note_card(used: u64) {
    CARD.fetch_max(used, Relaxed);
}

/// Says the line where either peak grew by [`STEP`] since the last.
pub(crate) fn line() {
    let (card, pc) = (CARD.load(Relaxed), peak_working_set());
    let grew = |i: usize, now: u64| now >= SAID[i].load(Relaxed) + STEP;
    if grew(0, card) || grew(1, pc) {
        SAID[0].store(card, Relaxed);
        SAID[1].store(pc, Relaxed);
        tracing::info!("{}", text(card, pc));
    }
}

/// The line, read back by the launcher (`launcher::window::session`).
fn text(card: u64, pc: u64) -> String {
    format!("peak memory: the card's own {} MB, the PC's {} MB (the most in use so far)", card >> 20, pc >> 20)
}

/// The process's peak working set, in bytes (0 where the system says none).
fn peak_working_set() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } == 0 {
        return 0;
    }
    c.PeakWorkingSetSize as u64
}

#[cfg(test)]
#[test]
fn the_peak_line_says_megabytes() {
    assert_eq!(
        text(9_800 << 20, 6_100 << 20),
        "peak memory: the card's own 9800 MB, the PC's 6100 MB (the most in use so far)"
    );
    assert!(peak_working_set() > 0);
}
