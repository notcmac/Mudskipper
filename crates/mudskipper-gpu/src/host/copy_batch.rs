//! Batched, sorted buffer copies (`MUD_COPY_BATCH=1`; off by default since
//! the 2026-12-06 evening merge, plan rule 1: on by default only after an A/B
//! on an AMD and an NVIDIA card, and Mudskipper(1) had it on with none on
//! record; with it off every copy is recorded as before, one call each, in
//! the order given). After larp's `LARP_OPT_COPY_BATCH` (`larp-gpu/src/perf_flags.rs`,
//! its `host.rs` `copy_send_refs`): the copies of one list that write no byte
//! another of them writes are sorted by destination, source and offset, and
//! those that run on from one another on both sides, the same buffers, go as
//! one `CopyBufferRegion`.
//!
//! Larp sent its uploads as a list and an `ExecuteCommandLists` per run of
//! copies; Mudskipper's sends to copies in the card's memory are one list a
//! submission already (`card_plan`, `send`), their ranges sorted and joined
//! per copy (`crate::shadow::card_dirty`), so nothing there runs on. What
//! does is the fetches of what shaders wrote: the 64 KiB pieces of a copy
//! that the compare flagged, laid behind one another in the fetch buffer in
//! title order (`Host::card_back` and the relay's fetch), so that a run of
//! flagged pieces is a run on both sides. Each was a copy of its own, on the
//! thread that waits for them.
//!
//! The same on AMD and NVIDIA cards: the same bytes are copied, by fewer
//! commands.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};
use windows::core::Interface;

/// Whether it is on (`MUD_COPY_BATCH=1`; off unless set since the
/// 2026-12-06 evening merge, plan rule 1, until its A/B on both makers).
/// Read once.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("MUD_COPY_BATCH").is_none_or(|v| v != "0");
        if on {
            tracing::info!("copy batching: on, fetched pieces that run on from one another go as one copy (MUD_COPY_BATCH)");
        }
        on
    })
}

/// One buffer copy: `len` bytes to `to` at `at`, from `from` at `offset`
/// (`to` and `from` name the buffers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Run {
    pub(super) to: usize,
    pub(super) at: u64,
    pub(super) from: usize,
    pub(super) offset: u64,
    pub(super) len: u64,
}

/// `runs` sorted by destination, source and destination offset, and those
/// that run on from one another on both sides merged. For copies of which
/// no two write the same byte: their order does not matter then, and the
/// result copies every byte from where it did.
pub(super) fn coalesce(mut runs: Vec<Run>) -> Vec<Run> {
    if runs.len() > 2 {
        runs.sort_unstable_by_key(|r| (r.to, r.from, r.at));
    }
    let mut out: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs.into_iter().filter(|r| r.len > 0) {
        match out.last_mut() {
            Some(last)
                if last.to == run.to
                    && last.from == run.from
                    && last.at + last.len == run.at
                    && last.offset + last.len == run.offset =>
            {
                last.len += run.len;
            }
            _ => out.push(run),
        }
    }
    out
}

/// Copies recorded, and calls they took (counted with the batching on).
static COUNTS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// Records into `list` the copies `copies` (offset in `to`, source, offset
/// in it, bytes), all into `to`, no two of them into the same byte. With the
/// batching off one `CopyBufferRegion` each, in order, as before.
///
/// # Safety
/// An open list; live buffers, the ranges inside them.
pub(super) unsafe fn record<'a>(
    list: &ID3D12GraphicsCommandList,
    to: &ID3D12Resource,
    copies: impl Iterator<Item = (u64, &'a ID3D12Resource, u64, u64)>,
) {
    if !on() {
        for (at, from, offset, len) in copies {
            // SAFETY: the caller's.
            unsafe { list.CopyBufferRegion(to, at, from, offset, len) };
        }
        return;
    }
    // The sources by their pointer, to record from.
    let mut sources: Vec<&ID3D12Resource> = Vec::new();
    let runs: Vec<Run> = copies
        .map(|(at, from, offset, len)| {
            sources.push(from);
            Run { to: to.as_raw() as usize, at, from: from.as_raw() as usize, offset, len }
        })
        .collect();
    let given = runs.len() as u64;
    sources.sort_unstable_by_key(|s| s.as_raw() as usize);
    sources.dedup_by_key(|s| s.as_raw() as usize);
    let runs = coalesce(runs);
    for run in &runs {
        let Ok(i) = sources.binary_search_by_key(&run.from, |s| s.as_raw() as usize) else {
            continue;
        };
        // SAFETY: the caller's; the run lies inside copies it was given.
        unsafe { list.CopyBufferRegion(to, run.at, sources[i], run.offset, run.len) };
    }
    COUNTS[0].fetch_add(given, Relaxed);
    COUNTS[1].fetch_add(runs.len() as u64, Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if (runs.len() as u64) < given && !SAID.swap(true, Relaxed) {
        tracing::info!(given, recorded = runs.len(), "copy batching: the first copies merged (MUD_COPY_BATCH)");
    }
}

/// The log's line: copies given per frame and the calls they took (with the
/// batching on, and copies given).
pub(super) fn line(frames: f64) {
    let [given, recorded] = [COUNTS[0].swap(0, Relaxed), COUNTS[1].swap(0, Relaxed)];
    if given > 0 {
        tracing::info!(
            "copy batching per frame (MUD_COPY_BATCH): {:.0} fetch copies went as {:.0} calls",
            given as f64 / frames,
            recorded as f64 / frames,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(to: usize, at: u64, from: usize, offset: u64, len: u64) -> Run {
        Run { to, at, from, offset, len }
    }

    /// Pieces of one copy laid behind one another go as one copy; a gap on
    /// either side, or another source, ends it.
    #[test]
    fn runs_on_both_sides_are_merged() {
        let runs = vec![
            run(1, 0, 7, 65536, 65536),
            run(1, 65536, 7, 131072, 65536),
            run(1, 131072, 7, 196608, 1000),
            // A gap in the source.
            run(1, 132072, 7, 300000, 64),
            // Another source, on in the destination.
            run(1, 132136, 8, 300064, 64),
        ];
        assert_eq!(
            coalesce(runs),
            vec![run(1, 0, 7, 65536, 132072), run(1, 132072, 7, 300000, 64), run(1, 132136, 8, 300064, 64)]
        );
    }

    /// Sorted first: pieces of a copy split by another's in the given order
    /// still merge; every byte goes where it went.
    #[test]
    fn sorting_brings_runs_together() {
        let runs = vec![run(1, 0, 7, 0, 16), run(1, 100, 8, 0, 16), run(1, 16, 7, 16, 16), run(1, 32, 7, 32, 16)];
        let merged = coalesce(runs.clone());
        assert_eq!(merged, vec![run(1, 0, 7, 0, 48), run(1, 100, 8, 0, 16)]);
        let bytes = |rs: &[Run]| {
            let mut b: Vec<(usize, u64, usize, u64)> =
                rs.iter().flat_map(|r| (0..r.len).map(move |k| (r.to, r.at + k, r.from, r.offset + k))).collect();
            b.sort_unstable();
            b
        };
        assert_eq!(bytes(&runs), bytes(&merged));
    }

    #[test]
    fn empty_runs_are_left_out() {
        assert_eq!(coalesce(vec![run(1, 0, 7, 0, 0), run(1, 0, 7, 0, 8)]), vec![run(1, 0, 7, 0, 8)]);
        assert!(coalesce(Vec::new()).is_empty());
    }

    #[test]
    fn two_runs_are_merged_without_sorting() {
        assert_eq!(coalesce(vec![run(1, 0, 7, 0, 8), run(1, 8, 7, 8, 8)]), vec![run(1, 0, 7, 0, 16)]);
    }
}
