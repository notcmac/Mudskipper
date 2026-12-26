//! The AMD speed plan's `memory-shadow` lane (`research/speed-plan/exec/lanes.md` section 4, row 7):
//! its black-box codes 825-832 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far: 825 `amd.lazy_merge_scratch` (sc-memory-12).

use super::w0::Counter;

/// sc-memory-12 (2026-12-26): `Shadow::merge_under_writes` takes its page-sized scratch, into
/// which title memory is read, only when the first stale page comes. Off (and on every other
/// card), it is zeroed before `crate::watch::writes_into` can still say "not known" and return,
/// as before.
pub static LAZY_MERGE_SCRATCH: super::Switch = super::Switch::new("CMAC_AMD_LAZY_MERGE_SCRATCH");

/// Black-box code of the merge-scratch line: words calls, allocated, frames, 0; aux the frames.
pub const CODE_LAZY_MERGE_SCRATCH: u16 = 825;

/// Merges that reached the scratch, with [`LAZY_MERGE_SCRATCH`] on (W0 counters).
static MERGE_CALLS: Counter = Counter::new();
/// Of those, the merges that allocated it (a stale page came).
static MERGE_ALLOCATED: Counter = Counter::new();

/// The page-sized scratch of one `Shadow::merge_under_writes` call. Its bytes are the same on
/// both paths: zeroed when taken, then read into page by page.
pub(crate) struct MergeScratch {
    page: Vec<u8>,
    len: usize,
}

impl MergeScratch {
    /// The scratch of `len` bytes, as [`LAZY_MERGE_SCRATCH`] asks.
    pub(crate) fn new(len: usize) -> Self {
        Self::for_switch(LAZY_MERGE_SCRATCH.on(), len)
    }

    /// Off: allocated and zeroed now (the old path, nothing counted). On: when first used.
    fn for_switch(lazy: bool, len: usize) -> Self {
        if !lazy {
            return Self { page: vec![0u8; len], len };
        }
        MERGE_CALLS.add(1);
        Self { page: Vec::new(), len }
    }

    /// Its first `n` bytes, allocated (zeroed) on the first call of the lazy path.
    pub(crate) fn page(&mut self, n: usize) -> &mut [u8] {
        if self.page.len() != self.len {
            MERGE_ALLOCATED.add(1);
            self.page = vec![0u8; self.len];
        }
        &mut self.page[..n]
    }
}

/// The merge-scratch line ("merge scratch: calls C, allocated A") and its black-box event, while
/// [`LAZY_MERGE_SCRATCH`] and the W0 counters are on; nothing otherwise.
fn note_merge_scratch(frames: f64) {
    if !(LAZY_MERGE_SCRATCH.on() && super::w0::on()) {
        return;
    }
    let (calls, allocated) = (MERGE_CALLS.take(), MERGE_ALLOCATED.take());
    let frames_n = frames.max(0.0) as u64;
    tracing::info!(target: "amd.lazy_merge_scratch", "merge scratch: calls {calls}, allocated {allocated} ({frames_n} frames)");
    let aux = frames_n.min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::event(CODE_LAZY_MERGE_SCRATCH, aux, [calls, allocated, frames_n, 0]);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet (its
/// lines are CPU counts, logged here at the same cadence).
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    note_merge_scratch(frames);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_scratch_off_is_the_old_zeroed_page() {
        let mut s = MergeScratch::for_switch(false, 64 << 10);
        assert_eq!(s.page.len(), 64 << 10, "off: allocated before any page, as before");
        assert!(s.page.iter().all(|&b| b == 0));
        let p = s.page(100).as_ptr();
        assert_eq!(s.page(100).as_ptr(), p, "off: never reallocated");
    }

    #[test]
    fn merge_scratch_lazy_gives_the_same_bytes() {
        let mut lazy = MergeScratch::for_switch(true, 4096);
        assert!(lazy.page.is_empty(), "on: nothing until the first stale page");
        let mut old = MergeScratch::for_switch(false, 4096);
        assert_eq!(lazy.page(4096), old.page(4096));
        lazy.page(10).copy_from_slice(&[7; 10]);
        old.page(10).copy_from_slice(&[7; 10]);
        // Reused, not reallocated, after the first page, like the old one.
        assert_eq!(lazy.page(4096), old.page(4096));
    }

    #[test]
    fn switch_off_on_other_cards() {
        use super::super::{on_for, test_card};
        assert!(!on_for(true, false), "asked on another card: off");
        assert!(!on_for(false, true));
        assert!(on_for(true, true));
        // Unset in tests: off on any card, so the old scratch is taken.
        test_card(false, || assert!(!LAZY_MERGE_SCRATCH.on()));
        test_card(true, || assert!(!LAZY_MERGE_SCRATCH.on()));
    }

    #[test]
    fn no_line_while_off() {
        // Off: no counts are taken (nothing counted) and no event is written.
        super::super::test_card(false, || note_merge_scratch(60.0));
        assert_eq!(MERGE_CALLS.get(), 0);
        assert_eq!(MERGE_ALLOCATED.get(), 0);
    }
}
