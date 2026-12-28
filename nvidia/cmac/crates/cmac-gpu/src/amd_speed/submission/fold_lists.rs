//! p11-s4 (= p09-a3 = p13-a5 fold part; speed plan section 3, F0121, F0149; 2026-12-26): fewer
//! host lists that hold only barriers, on AMD, by one switch, `CMAC_AMD_FOLD_BARRIER_LISTS`.
//!
//! With carriers on, about 17-19 of the title's host lists sent a frame at Normal hold barriers
//! alone (`crate::rec`'s count, black-box 905 [measured, gate-logs F5]), almost never two side by
//! side. A closed D3D12 list cannot take another's commands, so a fold has to be decided where
//! the recordings are placed into host lists (`list::carrier`'s `plan`), not at the call:
//!
//! - **The fold.** A free recording of at most [`TINY_WORDS`] words (a barrier call is a few
//!   dozen) that only the threads' share (`CMAC_CARRIER_RUN_WORDS` and the share of the run
//!   among the translating threads) parts from the run just before it goes behind that run, in
//!   the same host list. The kind, `CMAC_CARRIER_MAX_WORDS` and `CMAC_CARRIER_MAX_SEGMENTS` still
//!   bind. The recordings stay in the submission's order in the same `ExecuteCommandLists` call,
//!   as any two free recordings carriers put together, so the card runs the same commands in the
//!   same order; one list start fewer. Recordings that stand alone (a wait for a memory value or
//!   for earlier work, a bottom-of-pipe write a queue waits for, one named twice) are not
//!   touched: their own host list is what keeps them right.
//! - **F0149.** A title list submitted again with no reset and a wait for earlier work gets a
//!   list of ours with that wait alone (`host`'s `sync_list`), right ahead of its prelude when it
//!   has one. With the switch on the wait is recorded at the start of the prelude instead (the
//!   same barrier, at the same place in the call), and the sync list is not sent. A hook in
//!   `host.rs` (exec/hooks/submission.md); without it this part does nothing.
//!
//! On only with the switch set on an AMD card (vendor 0x1002, [`super::super::Switch`]). Off,
//! and on every other card, the placing and the lists are as before, nothing is counted and
//! nothing is said. On, each window (`host::carrying::line`): black-box event 857
//! `amd.barrier_list_folded` ([`payload`]) and the log line "barrier-only lists: ..." ([`text`]).
//! Judged untimed (protocol U), with the debug layer and picdiff (exact expected).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_FOLD_BARRIER_LISTS";

/// The lane's black-box code for the window (`amd.barrier_list_folded`).
pub const CODE: u16 = 857;

/// The most words a recording may hold to be folded over the threads' share: a third of a
/// chunk (`list::thin`'s 384), against the run's 1536 words; the threads' split moves by at most
/// that.
pub const TINY_WORDS: u64 = 128;

static FOLD: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether the switch is on (set, and an AMD card). One atomic load once the host device is made.
#[inline]
pub fn on() -> bool {
    FOLD.on()
}

/// Whether a free recording of `words` may go behind the run before it over the share, with the
/// fold `on` (the caller's reading of [`on`]). Pure.
#[inline]
pub const fn joins(on: bool, words: u64) -> bool {
    on && words <= TINY_WORDS
}

/// Recordings the fold put behind the run before them.
static FOLDED: AtomicU64 = AtomicU64::new(0);
/// Title host lists sent with barriers alone (`crate::rec::goes`), while the switch is on.
static SENT: AtomicU64 = AtomicU64::new(0);
/// Sync lists whose wait went into the prelude after them (F0149).
static SYNCS: AtomicU64 = AtomicU64::new(0);

/// A recording folded (`list::carrier`'s `plan_with`; only with the fold on).
#[inline]
pub fn folded() {
    if on() {
        FOLDED.fetch_add(1, Relaxed);
    }
}

/// A title host list with barriers alone went to its call.
#[inline]
pub fn barrier_only_sent() {
    if on() {
        SENT.fetch_add(1, Relaxed);
    }
}

/// F0149, at submission: whether the title's wait for earlier work of a list that has one
/// (`syncs`) is recorded at the start of its prelude, if it gets one, instead of a sync list.
#[inline]
pub fn sync_on_prelude(syncs: bool) -> bool {
    syncs && on()
}

/// F0149, in the prelude, before its first barrier: the title's wait for earlier work, as
/// `host`'s `sync_list` records it (`crate::barriers::sync_on`).
pub fn record_sync(list: &ID3D12GraphicsCommandList) {
    match crate::barriers::sync_on(list) {
        Ok(()) => {
            SYNCS.fetch_add(1, Relaxed);
        }
        Err(e) => {
            // (A sync list that fails the same way is not sent either: the same as before.)
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!(error = %e, "barrier-only lists: a wait for earlier work did not record into a prelude (said once)"));
        }
    }
}

/// Event 857's words: p0 recordings folded, p1 barrier-only title lists still sent, p2 sync
/// lists folded into preludes, each ×10 a frame; p3 [`TINY_WORDS`]. `aux`: the window's frames.
pub fn payload(counts: [u64; 3], frames: f64) -> [u64; 4] {
    let frames = frames.max(1.0);
    let x10 = |n: u64| (n as f64 / frames * 10.0).round() as u64;
    [x10(counts[0]), x10(counts[1]), x10(counts[2]), TINY_WORDS]
}

/// The window's log line.
pub fn text(counts: [u64; 3], frames: f64) -> String {
    let frames = frames.max(1.0);
    let a = |n: u64| n as f64 / frames;
    format!(
        "barrier-only lists: {:.1} folded of {:.1} a frame ({:.1} recordings of at most {TINY_WORDS} words put behind \
         the run before them, {:.1} title lists with barriers alone still sent); sync lists folded into preludes \
         {:.1} a frame (p11-s4, {SWITCH})",
        a(counts[0]),
        a(counts[0] + counts[1]),
        a(counts[0]),
        a(counts[1]),
        a(counts[2]),
    )
}

/// `host::carrying::line`, each window: the event and the line, then the counts start again.
/// Nothing at all unless [`on`].
pub fn window(frames: f64) {
    if !on() {
        return;
    }
    let counts = [FOLDED.swap(0, Relaxed), SENT.swap(0, Relaxed), SYNCS.swap(0, Relaxed)];
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::super::event(CODE, aux, payload(counts, frames));
    tracing::info!("{}", text(counts, frames));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NVIDIA (any card but 0x1002): off whatever is set; nothing joins, nothing is counted, no
    /// sync list is folded.
    #[test]
    fn off_on_other_cards() {
        crate::amd_speed::test_card(false, || {
            assert!(!on());
            assert!(!joins(on(), 1));
            assert!(!sync_on_prelude(true));
            let before = (FOLDED.load(Relaxed), SENT.load(Relaxed));
            folded();
            barrier_only_sent();
            assert_eq!((FOLDED.load(Relaxed), SENT.load(Relaxed)), before);
        });
        assert!(!crate::amd_speed::on_for(true, false));
    }

    #[test]
    fn only_tiny_recordings_join() {
        assert!(joins(true, TINY_WORDS));
        assert!(!joins(true, TINY_WORDS + 1));
        assert!(!joins(false, 0));
        assert!(!sync_on_prelude(false));
    }

    #[test]
    fn the_window_reads_a_frame() {
        assert_eq!(payload([300, 5400, 30], 300.0), [10, 180, 1, TINY_WORDS]);
        let line = text([300, 5400, 30], 300.0);
        assert!(line.starts_with("barrier-only lists: 1.0 folded of 19.0 a frame"), "{line}");
        assert!(line.contains("18.0 title lists with barriers alone still sent"), "{line}");
        assert!(line.ends_with("(p11-s4, CMAC_AMD_FOLD_BARRIER_LISTS)"), "{line}");
    }
}
