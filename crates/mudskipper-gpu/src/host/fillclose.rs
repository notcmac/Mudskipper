//! Constant fills done at the list's close, on the thread that records it,
//! instead of by the submitting thread at submission (`MUD_FILL_CLOSE`,
//! live; off by default). Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `larp-gpu/src/fillclose.rs`, GPL-3.0-or-later). A fill the close does
//! not take stays a step of the submission, as without the switch.
//!
//! A table's constant view reads its bytes from the list's scratch memory,
//! filled from title memory (`crate::draw` `fresh_constant`,
//! [`HostList::defer_constants`]). A fill whose source lies in the transient
//! pool, the one reservation labelled GPU execute-read
//! (`crate::reservations::in_execute_read`), is held and done when the list
//! closes: the GPU never writes that memory, so no title copy, shader or
//! flight changes it and no step of a submission orders against it; its
//! pages are reused only once the GPU passed the submission that released
//! them; and what the title hands its callers to write there is written
//! before it closes the list (larp's premise; `MUD_FILL_CLOSE_CHECK=1`
//! compares each held fill with its source at submission and counts what
//! differs). Not held: a fill whose source a copy of the list put there
//! (`place::Sources`), and every fill while the graphics heap's twin is read
//! for fills (`MUD_PORT_TWIN_FILLS`). Host memory copies only: the same on
//! every card.

use super::*;
use std::sync::atomic::AtomicU64;

/// A list's fills held for its close: (destination in its scratch memory,
/// source in title memory, bytes); with the check, the bytes each copied
/// and where they are kept.
#[derive(Default)]
pub(super) struct AtClose {
    fills: Vec<(usize, usize, usize)>,
    kept: Vec<u8>,
    /// (source, bytes, offset in `kept`).
    copied: Vec<(usize, usize, usize)>,
}

/// Fills done at a close and their bytes, their microseconds summed over
/// threads, the closes that did any; fills a submission did (no close came
/// first); the check's fills compared, different, and their bytes that
/// differ.
static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
const DONE: usize = 0;
const DONE_BYTES: usize = 1;
const DONE_US: usize = 2;
const CLOSES: usize = 3;
const UNCLOSED: usize = 4;
const COMPARED: usize = 5;
const DIFFERENT: usize = 6;
const DIFFERENT_BYTES: usize = 7;

fn add(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Ordering::Relaxed);
}

/// `MUD_FILL_CLOSE_CHECK=1`: each held fill compared with its source at
/// submission (read once).
fn check() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_FILL_CLOSE_CHECK").is_ok_and(|v| v.trim() == "1"))
}

/// Whether a fill from `src` (`len` bytes) may wait for the list's close:
/// the switch on, the twin not read for fills, the source in the transient
/// pool.
fn holdable(src: usize, len: usize) -> bool {
    crate::live::FILL_CLOSE.get() && !crate::port::twin::fills_read_twin() && crate::reservations::in_execute_read(src, len)
}

impl HostList {
    /// A constant fill ([`HostList::defer_constants`]) held for the list's
    /// close, if it may be; whether it was.
    pub(super) fn hold_at_close(&self, dst: *mut u8, src: *const u8, len: usize) -> bool {
        let (dst, src) = (dst as usize, src as usize);
        if !holdable(src, len) {
            return false;
        }
        let mut deferred = self.deferred();
        // Put by a copy of the list's ahead of it: read at submission.
        if deferred.placed.of(src, len).is_some() {
            return false;
        }
        deferred.at_close.fills.push((dst, src, len));
        true
    }

    /// The held fills, done now on this thread: at the list's close
    /// (`closed`), or by the submission for any a close did not do, which
    /// then compares what the closes did with the sources now (the check).
    pub(super) fn fills_at_close(&self, closed: bool) {
        let mut at = {
            let mut deferred = self.deferred();
            if deferred.at_close.fills.is_empty() && (closed || deferred.at_close.copied.is_empty()) {
                return;
            }
            std::mem::take(&mut deferred.at_close)
        };
        let started = std::time::Instant::now();
        let checking = closed && check();
        let n = at.fills.len() as u64;
        let mut bytes = 0u64;
        for &(dst, src, len) in &at.fills {
            if checking {
                let offset = at.kept.len();
                at.kept.resize(offset + len, 0);
                copy_mapped(at.kept[offset..].as_mut_ptr(), src as *const u8, len, false);
                // SAFETY: `dst` is `len` bytes of the list's scratch memory,
                // which it holds until its reset; `kept` is ours.
                unsafe { std::ptr::copy_nonoverlapping(at.kept[offset..].as_ptr(), dst as *mut u8, len) };
                at.copied.push((src, len, offset));
            } else {
                copy_mapped(dst as *mut u8, src as *const u8, len, false);
            }
            bytes += len as u64;
        }
        at.fills.clear();
        if closed {
            if n > 0 {
                add(DONE, n);
                add(DONE_BYTES, bytes);
                add(CLOSES, 1);
                add(DONE_US, started.elapsed().as_micros() as u64);
            }
        } else {
            add(UNCLOSED, n);
            compare(&mut at);
        }
        // (The vectors go back for the list's next fills.)
        let mut deferred = self.deferred();
        if deferred.at_close.fills.is_empty() && deferred.at_close.copied.is_empty() {
            deferred.at_close = at;
        }
    }
}

/// The check, at submission: each fill's bytes kept at the close against its
/// source now, which the fill at submission would have copied.
fn compare(at: &mut AtClose) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let mut now: Vec<u8> = Vec::new();
    for &(src, len, offset) in &at.copied {
        now.clear();
        now.resize(len, 0);
        copy_mapped(now.as_mut_ptr(), src as *const u8, len, false);
        add(COMPARED, 1);
        let then = &at.kept[offset..offset + len];
        if then != now.as_slice() {
            let differ = then.iter().zip(&now).filter(|(a, b)| a != b).count();
            add(DIFFERENT, 1);
            add(DIFFERENT_BYTES, differ as u64);
            if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                tracing::warn!(
                    "constant fills at the close (MUD_FILL_CLOSE_CHECK): one differs from its source at submission: \
                     {src:#x}+{len:#x}, {differ} bytes (the first 16 said)"
                );
            }
        }
    }
    at.kept.clear();
    at.copied.clear();
}

/// For the frame-rate line: what the closes did per frame over `frames`
/// (nothing if they did nothing).
pub(crate) fn line(frames: f64) -> Option<String> {
    let c: [f64; 8] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed) as f64 / frames);
    if c[DONE] + c[UNCLOSED] == 0.0 {
        return None;
    }
    let check = if check() {
        format!(
            "; checked {:.0}, {:.1} differed from their source at submission ({:.0} bytes)",
            c[COMPARED], c[DIFFERENT], c[DIFFERENT_BYTES]
        )
    } else {
        String::new()
    };
    Some(format!(
        "constant fills at the list's close (MUD_FILL_CLOSE): {:.0} ({:.2} MB, {:.2} ms summed over the recording threads, at \
         {:.0} closes), {:.0} left to the submission{check}",
        c[DONE],
        c[DONE_BYTES] / 1e6,
        c[DONE_US] / 1e3,
        c[CLOSES],
        c[UNCLOSED],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off, or with a source outside the transient pool, nothing is held.
    #[test]
    fn only_fills_from_the_transient_pool_are_held() {
        const POOL: usize = 0x7d00_0000_0000;
        crate::reservations::title_reserved(POOL, 0x10_0000, 0x8404);
        crate::live::FILL_CLOSE.set(false);
        assert!(!holdable(POOL + 0x100, 0x40));
        crate::live::FILL_CLOSE.set(true);
        let held = holdable(POOL + 0x100, 0x40) && !holdable(POOL + 0x20_0000, 0x40) && !holdable(0x1000, 0x40);
        crate::live::FILL_CLOSE.set(false);
        assert!(held);
    }

    /// The check finds a source that changed after the close.
    #[test]
    fn the_check_counts_a_source_changed_since_the_close() {
        let mut source = vec![1u8; 64];
        let mut at = AtClose { fills: Vec::new(), kept: source.clone(), copied: vec![(source.as_ptr() as usize, 64, 0)] };
        let before = COUNTS[DIFFERENT].load(Ordering::Relaxed);
        compare(&mut at);
        assert_eq!(COUNTS[DIFFERENT].load(Ordering::Relaxed), before);
        source[3] = 2;
        let mut at = AtClose { fills: Vec::new(), kept: vec![1u8; 64], copied: vec![(source.as_ptr() as usize, 64, 0)] };
        compare(&mut at);
        assert!(COUNTS[DIFFERENT].load(Ordering::Relaxed) > before);
        assert!(at.kept.is_empty() && at.copied.is_empty());
    }
}
