//! Fills of table constant views done at the list's close, on the thread
//! that records it, instead of by the submitting thread at submission.
//! A fill the close does not take stays a step of the submission.
//!
//! A table's constant view reads its bytes from the list's scratch memory,
//! filled from title memory (`draw.rs` `table_constants`). A fill whose
//! source lies in the transient pool, the one reservation labelled GPU
//! execute-read (`crate::regions::in_execute_read`), is done when the
//! title closes the list (`HostList::close`, at the title's Close or at a
//! cut): the GPU never writes that memory, so no title copy, shader or
//! flight changes it and no step of a submission orders against it; its
//! pages are reused only once the GPU passed the submission that released
//! them; the title's upload functions write a range before they bind it;
//! and what the title hands its callers to write is written by the
//! recording context before it closes the list (the premise; the check
//! below counts it).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

// Rev 7, 2026-12-15. Share the exact (destination, source, length) tuple
// between whole-list validation and the bounded retry at a list's close.
type Fill = (usize, usize, usize);

#[cfg(not(feature = "diagnostics"))]
static RETRY_FILLS: AtomicU64 = AtomicU64::new(0);
#[cfg(not(feature = "diagnostics"))]
static GROUPED_FILLS: AtomicU64 = AtomicU64::new(0);

/// Rev 7, 2026-12-15. Report how many fills avoided per-fill validation
/// after their whole-list span was refused. Only trace runs add counts.
#[cfg(not(feature = "diagnostics"))]
pub(crate) fn take_groups() -> (u64, u64) {
    (RETRY_FILLS.swap(0, Relaxed), GROUPED_FILLS.swap(0, Relaxed))
}

/// Since the last report: fills done at a close and their bytes, their
/// microseconds summed over threads, the closes that did any; fills left
/// to the submission with the source outside the transient pool, and the
/// bytes of those left; fills held for a
/// close that the submission did (no close came); the check's fills
/// compared, different and their bytes that differ.
#[cfg(feature = "diagnostics")]
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

#[cfg(feature = "diagnostics")]
mod at {
    pub(super) const DONE: usize = 0;
    pub(super) const DONE_BYTES: usize = 1;
    pub(super) const DONE_US: usize = 2;
    pub(super) const CLOSES: usize = 3;
    pub(super) const LEFT_ELSEWHERE: usize = 4;
    pub(super) const LEFT: usize = 5;
    pub(super) const LEFT_BYTES: usize = 6;
    pub(super) const UNCLOSED: usize = 7;
    pub(super) const COMPARED: usize = 8;
    pub(super) const DIFFERENT: usize = 9;
    pub(super) const DIFFERENT_BYTES: usize = 10;
}

#[cfg(feature = "diagnostics")]
fn add(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Relaxed);
}

/// A list's fills held for its close: (destination in its scratch memory,
/// source in title memory, bytes); with the check, the bytes each copied
/// and where they are kept.
#[derive(Default)]
pub(crate) struct AtClose {
    fills: Vec<Fill>,
    /// Title memory of the fed heap the list's own steps copy into, as (start, bytes).
    written: Vec<(usize, usize)>,
    /// The fills to sample at the close, and what the close took of them ([`SAMPLED`]).
    sample: Vec<(usize, usize)>,
    samples: Vec<(usize, Vec<u8>)>,
    /// With `CMAC_AMD_FILL_SAMPLE_OFF` (AMD cards only): the frame-heap fills held and not
    /// counted on `FRAME_FILLS`, told to `crate::amd_speed::descriptors` once at the run.
    uncounted: u64,
    #[cfg(feature = "diagnostics")]
    kept: Vec<u8>,
    /// (source, bytes, offset in `kept`).
    #[cfg(feature = "diagnostics")]
    copied: Vec<(usize, usize, usize)>,
}

/// 2026-12-21. Whether title memory `[src, src + len)` is a part of the fed graphics heap the
/// title writes from the CPU, outside the transient pool: its frame heaps and pools. Constants
/// there that no root view can show where they lie (off 256 bytes, with a translator that adds
/// no rows) were filled at the submission. The title may have reused the memory by then, and
/// the draw read another object's constants for a frame: seen as black and white flashes on
/// clothes and foliage. vodka found it (skuza-oss/vodka, GPL-3.0-or-later, c29e142) and copies
/// the bytes on the card; here they are taken at the list's close, as the transient pool's
/// are, with no barrier added to the list. `CMAC_FRAME_FILLS_AT_CLOSE=0` takes them at the
/// submission as before.
fn frame_memory(src: usize, len: usize) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_FRAME_FILLS_AT_CLOSE", "constants of the frame heaps are taken at the list's close")
        && crate::heapfeed::holds(src as u64, len as u64)
        && !crate::heapfeed::touches_cards_own(src as u64, len as u64)
}

/// 2026-12-21. One fill in this many of the frame heaps' is compared with its source at the
/// submission: how often the bytes there had changed since the close.
const SAMPLED: u64 = 64;
static FRAME_FILLS: crate::lean::Tally = crate::lean::Tally::new();
static FRAME_CHANGED: AtomicU64 = AtomicU64::new(0);

/// Whether two ranges, as (start, bytes), share a byte.
fn share(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.0.saturating_add(b.1) && b.0 < a.0.saturating_add(a.1)
}

impl AtClose {
    /// The list copies into title memory `[dst, dst + len)` at its submission: a fill from
    /// there keeps its place among those steps.
    pub(crate) fn copied_into(&mut self, dst: usize, len: usize) {
        if crate::heapfeed::holds(dst as u64, len as u64) {
            self.written.push((dst, len));
        }
    }

    /// At the submission: the sampled fills' sources against what the close took of them.
    pub(crate) fn sampled(&mut self) {
        for (src, taken) in self.samples.drain(..) {
            let mut now = vec![0u8; taken.len()];
            crate::host::copy_mapped(now.as_mut_ptr(), src as *const u8, now.len(), false);
            if now != taken {
                let n = FRAME_CHANGED.fetch_add(1, Relaxed) + 1;
                if n.is_power_of_two() {
                    tracing::info!(
                        sampled_changed = n,
                        fills = FRAME_FILLS.sum(),
                        one_in = SAMPLED,
                        "frame constants: the title had changed them between the list's close and its submission \
                         (the close's bytes are used; said at powers of two)"
                    );
                }
            }
        }
    }

    /// Whether a fill of `len` bytes from `src` (made by `from`) is held for
    /// the close, then held; else it stays a step of the submission.
    pub(crate) fn hold(&mut self, dst: usize, src: usize, len: usize, from: crate::host::StepFrom) -> bool {
        if from != crate::host::StepFrom::FillTable {
            return false;
        }
        let frame = !crate::regions::in_execute_read(src, len);
        if frame && (!frame_memory(src, len) || self.written.iter().any(|&w| share(w, (src, len)))) {
            #[cfg(feature = "diagnostics")]
            {
                add(at::LEFT_ELSEWHERE, 1);
                add(at::LEFT, 1);
                add(at::LEFT_BYTES, len as u64);
            }
            return false;
        }
        self.fills.push((dst, src, len));
        if frame {
            // sc-diagnostics-04: off by default and on every other card, so as before. With the
            // sample on, one in SAMPLED counted on the lanes' tally (2.2.5); with it off, none and
            // the tally is not touched (`crate::amd_speed::descriptors::sample_this`'s rule, on
            // the tally that 2.2.5 made FRAME_FILLS).
            let off = crate::amd_speed::descriptors::FILL_SAMPLE_OFF.on();
            if !off && FRAME_FILLS.add(1).is_multiple_of(SAMPLED) {
                self.sample.push((src, len));
            }
            self.uncounted += u64::from(off);
        }
        true
    }

    /// Where in title memory the fills still held will read (from, to): those of
    /// a list that comes to its submission without a close
    /// (`crate::host::coalesce_blocked`; vodka 773405c, 2026-12-22).
    pub(crate) fn pending_reads(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.fills.iter().map(|&(_, src, len)| (src, src.saturating_add(len)))
    }

    /// The held fills, done now on this thread: at the list's close, or
    /// (`closed` false) by the submission for a list that came to it
    /// without one.
    pub(crate) fn run(&mut self, closed: bool) {
        if self.uncounted != 0 {
            crate::amd_speed::descriptors::fills_not_counted(std::mem::take(&mut self.uncounted));
        }
        if self.fills.is_empty() {
            return;
        }
        for (src, len) in self.sample.drain(..) {
            if closed {
                let mut taken = vec![0u8; len];
                crate::host::copy_mapped(taken.as_mut_ptr(), src as *const u8, len, false);
                self.samples.push((src, taken));
            }
        }
        let _zone = cmac_tracy::zone!("list: fills of table constant views at the close");
        #[cfg(feature = "diagnostics")]
        {
            let started = std::time::Instant::now();
            for &(dst, src, len) in &self.fills {
                // Its source in place where views the runtime mapped show it
                // (`crate::safecopy::read`), as the step at submission reads it.
                let read = crate::safecopy::step();
                // With the check, the bytes are kept for [`Self::check`].
                let offset = self.kept.len();
                self.kept.resize(offset + len, 0);
                crate::host::copy_mapped(self.kept[offset..].as_mut_ptr(), src as *const u8, len, false);
                // SAFETY: `dst` is `len` bytes of the list's scratch memory,
                // which it holds until its reset; `kept` is ours.
                unsafe { std::ptr::copy_nonoverlapping(self.kept[offset..].as_ptr(), dst as *mut u8, len) };
                self.copied.push((src, len, offset));
                crate::safecopy::count_step(crate::host::StepFrom::FillTable, read.how(), len);
                drop(read);
                add(if closed { at::DONE_BYTES } else { at::LEFT_BYTES }, len as u64);
            }
            let n = self.fills.len() as u64;
            if closed {
                add(at::DONE, n);
                add(at::CLOSES, 1);
                add(at::DONE_US, started.elapsed().as_micros() as u64);
            } else {
                add(at::UNCLOSED, n);
                add(at::LEFT, n);
            }
        }
        #[cfg(not(feature = "diagnostics"))]
        {
            // Batch the global lock checks (OWNED, COMMITTED, SPANS, VIEWS) once
            // across the bounding source span instead of acquiring 5 global locks
            // per 256 B–4 KB fill across all recording threads.
            // Rev 7, 2026-12-15. Both paths use the same guard, copy only
            // the named bytes and release it before the kernel fallback.
            let known = |(dst, src, len): Fill| {
                len == 0 || crate::safecopy::copy_known(src as *const u8, dst as *mut u8, len)
            };
            let mapped = |(dst, src, len): Fill| {
                crate::host::copy_mapped(dst as *mut u8, src as *const u8, len, false);
            };
            let mut failed: Vec<usize> = Vec::new();
            let batched = if let Some(_guard) = source_guard(&self.fills) {
                for (i, &fill) in self.fills.iter().enumerate() {
                    if !known(fill) {
                        failed.push(i);
                    }
                }
                true
            } else {
                false
            };
            // `_guard` (title_memory_reading_now) is dropped above before any
            // `copy_mapped` fallback, preserving watch.rs's non-reentrant rule.
            if batched {
                for i in failed {
                    mapped(self.fills[i]);
                }
            } else if closed && self.fills.len() >= 8 && crate::rev7::cpu() {
                // Rev 7, 2026-12-15. One unmapped gap can reject an entire
                // list. Retry consecutive groups only here. A list without
                // a close keeps the original submission-time behavior.
                let grouped = retry_groups(&self.fills, source_guard, known, mapped);
                if crate::rev5::trace() {
                    RETRY_FILLS.fetch_add(self.fills.len() as u64, Relaxed);
                    GROUPED_FILLS.fetch_add(grouped as u64, Relaxed);
                }
            } else {
                for &fill in &self.fills {
                    mapped(fill);
                }
            }
        }
        self.fills.clear();
    }

    /// Diagnostics builds, at the list's submission: each fill's bytes, kept
    /// at the close, against its source now, which the fill at submission
    /// would copy.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn check(&mut self) {
        if self.copied.is_empty() {
            return;
        }
        static SAID: AtomicU64 = AtomicU64::new(0);
        let mut now: Vec<u8> = Vec::new();
        for &(src, len, offset) in &self.copied {
            now.clear();
            now.resize(len, 0);
            // Read as the fill at submission reads it.
            let read = crate::safecopy::step();
            crate::host::copy_mapped(now.as_mut_ptr(), src as *const u8, len, false);
            drop(read);
            add(at::COMPARED, 1);
            let then = &self.kept[offset..offset + len];
            if then != now.as_slice() {
                let differ = then.iter().zip(&now).filter(|(a, b)| a != b).count();
                let first = then.iter().zip(&now).position(|(a, b)| a != b).unwrap_or(0);
                add(at::DIFFERENT, 1);
                add(at::DIFFERENT_BYTES, differ as u64);
                if SAID.fetch_add(1, Relaxed) < 16 {
                    tracing::warn!(
                        "fills of table constant views: one filled at its list's close differs from its source at \
                         submission: {src:#x}+{len:#x}, {differ} bytes, the first at +{first:#x} ({}) (the first 16)",
                        crate::regions::describe(crate::regions::base_of(src))
                    );
                }
            }
        }
        self.kept.clear();
        self.copied.clear();
    }

    /// Whether no fill is held.
    pub(crate) fn is_empty(&self) -> bool {
        self.fills.is_empty()
    }

    /// At the list's reset.
    pub(crate) fn reuse(&mut self) {
        use crate::host::Reuse;
        self.fills.reuse();
        self.written.clear();
        self.sample.clear();
        self.samples.clear();
        self.uncounted = 0;
        #[cfg(feature = "diagnostics")]
        {
            self.kept.reuse();
            self.copied.reuse();
        }
    }
}

/// Diagnostics: the report's line, per frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn line(frames: f64) {
    let c: Vec<f64> = COUNTS.iter().map(|c| c.swap(0, Relaxed) as f64).collect();
    let f = |i: usize| c[i] / frames;
    if f(at::DONE) + f(at::LEFT) == 0.0 {
        return;
    }
    let check = format!(
        "; check: {:.0} compared with their source at submission, {:.1} different ({:.0} bytes)",
        f(at::COMPARED),
        f(at::DIFFERENT),
        f(at::DIFFERENT_BYTES)
    );
    tracing::debug!(
        "  fills of table constant views per frame: {:.0} done at their list's close ({:.2} MB, {:.2} ms summed over the \
         recording threads, at {:.0} closes); {:.0} left to the submission ({:.2} MB): {:.0} with the source \
         outside the transient pool, {:.0} held for a close that did not come{check}",
        f(at::DONE),
        f(at::DONE_BYTES) / 1e6,
        f(at::DONE_US) / 1e3,
        f(at::CLOSES),
        f(at::LEFT),
        f(at::LEFT_BYTES) / 1e6,
        f(at::LEFT_ELSEWHERE),
        f(at::UNCLOSED),
    );
}

/// Rev 7, 2026-12-15. The read guard for a mapped range must live
/// through every copy it protects. Committed heaps stay mapped for the run.
#[cfg(not(feature = "diagnostics"))]
enum SourceRead {
    Stable,
    Mapped { _guard: crate::watch::Reading },
}

#[cfg(not(feature = "diagnostics"))]
fn source_guard(fills: &[Fill]) -> Option<SourceRead> {
    let Some((src, len)) = source_bounds(fills) else {
        return fills.iter().all(|&(_, _, n)| n == 0).then_some(SourceRead::Stable);
    };
    // Rev 7, 2026-12-15. A saturated end cannot prove the whole range
    // is readable. Leave any such source to the ordinary guarded copy.
    if len == usize::MAX - src || crate::regions::touches_taken(src, len) {
        return None;
    }
    if crate::regions::in_committed_heap(src, len) {
        return Some(SourceRead::Stable);
    }
    let guard = crate::watch::title_memory_reading_now(src, len)?;
    crate::titleviews::shown(src, len).then_some(SourceRead::Mapped { _guard: guard })
}

/// Rev 7, 2026-12-15. One retry per group of 4–16, with no sorting,
/// allocation or recursion. On a fault, drop the guard before retrying
/// the entire failing fill and the rest of that group in source order.
#[cfg(any(test, not(feature = "diagnostics")))]
fn retry_groups<G>(
    fills: &[Fill],
    mut guard: impl FnMut(&[Fill]) -> Option<G>,
    mut known: impl FnMut(Fill) -> bool,
    mut mapped: impl FnMut(Fill),
) -> usize {
    let width = fills.len().div_ceil(2).clamp(4, 16);
    let mut grouped = 0;
    for group in fills.chunks(width) {
        let copied = if group.len() >= 4 && let Some(_guard) = guard(group) {
            group.iter().position(|&fill| !known(fill)).unwrap_or(group.len())
        } else {
            0
        };
        grouped += copied;
        for &fill in &group[copied..] {
            mapped(fill);
        }
    }
    grouped
}

/// The span of title memory the sources of `fills` (`(dst, src, len)`)
/// lie in: its start and length, from the first byte of the lowest to the
/// end of the highest, empty fills left out. None when every fill is
/// empty. Rev 7, 2026-12-15. Gaps count in both whole and subgroup checks.
#[cfg_attr(feature = "diagnostics", allow(dead_code))]
fn source_bounds(fills: &[Fill]) -> Option<(usize, usize)> {
    let mut min_src = usize::MAX;
    let mut max_end = 0usize;
    for &(_, src, len) in fills {
        if len > 0 {
            min_src = min_src.min(src);
            max_end = max_end.max(src.saturating_add(len));
        }
    }
    (max_end > min_src).then(|| (min_src, max_end - min_src))
}

#[cfg(test)]
mod source_bounds_tests {
    use super::{Fill, retry_groups, share, source_bounds};

    // 2026-12-21. A fill from memory the list itself copies into stays a step of the
    // submission, behind that copy: any byte shared, none at the ends.
    #[test]
    fn ranges_share_only_the_bytes_both_hold() {
        assert!(share((0x1000, 0x100), (0x10FF, 1)));
        assert!(share((0x1000, 0x100), (0xF00, 0x101)));
        assert!(share((0x1000, 0x100), (0x1040, 16)));
        assert!(!share((0x1000, 0x100), (0x1100, 16)));
        assert!(!share((0x1000, 0x100), (0xF00, 0x100)));
        assert!(!share((usize::MAX - 4, 16), (0, 16)), "no wrap of the end");
    }

    /// Rev 7, 2026-12-15. An overflowing range must not qualify as an
    /// empty or fully covered source, even in a one-element subgroup.
    #[cfg(not(feature = "diagnostics"))]
    #[test]
    fn fill_guard_rejects_truncated_ranges_before_reading() {
        assert!(super::source_guard(&[(1, usize::MAX - 4, 16)]).is_none());
        assert!(super::source_guard(&[(1, usize::MAX, 1)]).is_none());
        assert!(super::source_guard(&[(1, usize::MAX, 0)]).is_some());
    }

    /// Rev 7, 2026-12-15. Simulate a missing middle span and a partially
    /// failed copy in the following group. Check release before fallback,
    /// no reordering, and no retry of a successful copy.
    #[test]
    fn fill_retry_drops_mapping_guard_before_fallback_and_keeps_order() {
        use std::cell::{Cell, RefCell};
        struct Guard<'a>(&'a Cell<bool>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                assert!(self.0.replace(false));
            }
        }
        let held = Cell::new(false);
        let events = RefCell::new(Vec::new());
        let mut probes = Vec::new();
        let fills: Vec<Fill> = (0..51).map(|i| (i, (51 - i) * 32, 16)).collect();
        let done = retry_groups(
            &fills,
            |group| {
                assert!(!held.get());
                probes.push((group[0].0, group.len()));
                if group[0].0 == 16 {
                    return None;
                }
                held.set(true);
                Some(Guard(&held))
            },
            |(i, _, _)| {
                assert!(held.get());
                events.borrow_mut().push((i, true));
                i != 37
            },
            |(i, _, _)| {
                assert!(!held.get());
                events.borrow_mut().push((i, false));
            },
        );
        assert_eq!(done, 21);
        assert_eq!(probes, [(0, 16), (16, 16), (32, 16)]);
        let expected: Vec<_> = (0..16).map(|i| (i, true))
            .chain((16..32).map(|i| (i, false)))
            .chain((32..=37).map(|i| (i, true)))
            .chain((37..51).map(|i| (i, false)))
            .collect();
        assert_eq!(events.into_inner(), expected);
        assert!(!held.get());
    }

    /// Rev 7, 2026-12-15. A gap between two legal runs must not force a
    /// read of the gap or a per-fill retry of either group.
    #[test]
    fn fill_retry_validates_each_consecutive_span_once() {
        let fills: Vec<Fill> = (0..8)
            .map(|i| (i, if i < 4 { 64 * i } else { 4096 + 64 * (i - 4) }, 64))
            .collect();
        assert_eq!(source_bounds(&fills), Some((0, 4352)));
        let mut spans = Vec::new();
        let mut copied = Vec::new();
        let done = retry_groups(
            &fills,
            |group| {
                spans.push(source_bounds(group));
                Some(())
            },
            |fill| {
                copied.push(fill);
                true
            },
            |_| panic!("unexpected fallback"),
        );
        assert_eq!(spans, [Some((0, 256)), Some((4096, 256))]);
        assert_eq!(done, 8);
        assert_eq!(copied, fills);
    }

    #[test]
    fn the_span_runs_from_the_lowest_source_to_the_highest_end() {
        assert_eq!(source_bounds(&[]), None);
        assert_eq!(source_bounds(&[(1, 0x5000, 0), (2, 0x9000, 0)]), None);
        assert_eq!(source_bounds(&[(1, 0x5000, 0x100)]), Some((0x5000, 0x100)));
        // Out of order, with a gap and an empty fill outside the others.
        assert_eq!(
            source_bounds(&[(1, 0x8000, 0x40), (2, 0x5000, 0x100), (3, 0x1000, 0), (4, 0x6000, 0x1000)]),
            Some((0x5000, 0x3040))
        );
        // A source at the top of memory does not wrap.
        assert_eq!(source_bounds(&[(1, usize::MAX - 4, 16)]), Some((usize::MAX - 4, 4)));
    }
}
