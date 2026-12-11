//! Host ray tracing's time on the CPU, by part, on whichever thread spends
//! it (the title's at its builder's calls, ours translating lists or making
//! view heap slots): the "host built" line's "CPU a frame" (2026-12-10, a
//! slowest list of 42 ms with host ray tracing against 10 to 15 without).
//!
//! Each part is timed where it runs ([`time`]); a part may hold others (the
//! builds hold the reading of their inputs), so the parts are not summed.
//! Two clock reads a part: nothing reaches here with host ray tracing off.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What is timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// At the title's builder calls: the wait for our threads to translate
    /// what the title list holds so far (`crate::list::thin::for_external`).
    ListWait,
    /// At the title's builder calls: recording the builds or copies there,
    /// all of it.
    Builds,
    /// Of the builds: reading the title's descriptions (headers, geometries).
    Inputs,
    /// Of the builds: the driver's sizes (`GetRaytracingAccelerationStructurePrebuildInfo`).
    Sizes,
    /// Of the builds: the title buffers they read, their copies refreshed.
    Sources,
    /// A view heap slot made, noted as a structure view or let go of
    /// (`super::bind::slot_made`).
    SlotViews,
    /// Structure views made in the title's heap (`super::bind::structure_view`).
    StructureViews,
    /// The binds of replaced draws and dispatches (`super::bind::stage`).
    Binds,
    /// Of the binds: the heap slots showing structures made again and held
    /// (`heap_slots`).
    HeapSlots,
    /// Copies of compacted sizes (`super::builds::size_copied`).
    SizeCopies,
    /// Title memory let go of, its structures ended (`super::builds::released`).
    Ends,
    /// At the title's builder calls with `MUD_RT_BUILDS_IN_STREAM`: what the
    /// builds read of its descriptions, kept for later (`super::builds`).
    Kept,
    /// At a submission: the structure memory's mappings sent to the queue
    /// (`super::sparse::send`, on the submitting thread).
    Mappings,
}

const PARTS: usize = 13;

const NAMES: [&str; PARTS] = [
    "waiting for the list's translation",
    "builds recorded",
    "of them inputs read",
    "of them sizes asked",
    "of them sources refreshed",
    "slots noted",
    "structure views made",
    "binds",
    "of them heap slots",
    "size copies",
    "ends",
    "descriptions kept",
    "mappings sent",
];

/// Per part: times, nanoseconds, the longest.
static SPENT: [[AtomicU64; 3]; PARTS] = [const { [const { AtomicU64::new(0) }; 3] }; PARTS];

/// A part being timed: counted when dropped.
pub(crate) struct Timed {
    part: Part,
    began: std::time::Instant,
}

impl Drop for Timed {
    fn drop(&mut self) {
        let ns = self.began.elapsed().as_nanos() as u64;
        let s = &SPENT[self.part as usize];
        s[0].fetch_add(1, Relaxed);
        s[1].fetch_add(ns, Relaxed);
        s[2].fetch_max(ns, Relaxed);
    }
}

/// Times `part` until what it gives is dropped.
pub(crate) fn time(part: Part) -> Timed {
    Timed { part, began: std::time::Instant::now() }
}

/// The parts since the last call, a frame over `frames`: name, times, ms,
/// the longest ms; the parts not reached left out.
fn take(frames: f64) -> Vec<(&'static str, f64, f64, f64)> {
    let frames = frames.max(1.0);
    SPENT
        .iter()
        .zip(NAMES)
        .filter_map(|(s, name)| {
            let n = s[0].swap(0, Relaxed);
            let ns = s[1].swap(0, Relaxed);
            let most = s[2].swap(0, Relaxed);
            (n > 0).then(|| (name, n as f64 / frames, ns as f64 / 1e6 / frames, most as f64 / 1e6))
        })
        .collect()
}

/// The recorder's text: "; CPU a frame: ..." since the last one (frames
/// counted by `crate::frame`), empty with nothing reached.
pub(crate) fn text() -> String {
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    let now = crate::frame::current();
    let last = LAST.swap(now, Relaxed);
    let frames = if last == u64::MAX { 1.0 } else { now.saturating_sub(last) as f64 };
    words(&take(frames))
}

fn words(parts: &[(&'static str, f64, f64, f64)]) -> String {
    if parts.is_empty() {
        return String::new();
    }
    let parts: Vec<String> =
        parts.iter().map(|(name, n, ms, most)| format!("{name} {ms:.2} ms ({n:.1}, the longest {most:.2})")).collect();
    format!("; CPU a frame: {}", parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_says_each_part_reached_a_frame() {
        let parts = [("binds", 12.0, 0.5, 0.1), ("ends", 0.5, 0.01, 0.02)];
        assert_eq!(
            words(&parts),
            "; CPU a frame: binds 0.50 ms (12.0, the longest 0.10), ends 0.01 ms (0.5, the longest 0.02)"
        );
        assert_eq!(words(&[]), "");
    }
}
