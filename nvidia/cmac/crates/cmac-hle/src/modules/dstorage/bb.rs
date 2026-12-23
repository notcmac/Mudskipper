//! The learning library's black-box events (the learning plan's System A, 2026-12-23):
//! 898 `library_minute`, 899 `area_learned`, 900 `prefetch_minute`, 901 `library_upkeep`,
//! 902 `prefetch_more`, 904 `library_detiled_off`, 905 `learning_reset` and
//! 906 `prefetch_state`, packed with the pure structs of
//! `mudskipper_blackbox::payload::learning`.
//!
//! A skeleton made by the black-box registry lane (wave 0) so the library lanes own this file.
//! Counts only: no position, cell id, store key or file name ever enters an event or a note
//! (session files may leave the PC with zip-logs).
//!
//! A1 (wave 2): 898 from the store's figures each minute on the black box's thread
//! ([`minute`], called by `minute::bb_minute`, where the streaming is measured: an AMD card, or
//! the library on by `CMAC_NVIDIA_NEW_WORK`); 901 and 905 from the library itself. An event
//! made before the black box runs (the store opens early) waits here, at most [`WAITING_MOST`],
//! and goes out at the black box's next tick ([`drain`]). With the library off, 901 and 905
//! are never made.

use std::sync::Mutex;

use mudskipper_blackbox::payload::learning::{LearningReset, LibraryMinute, LibraryUpkeep};
use mudskipper_blackbox::{EventKind, StrId};

use super::store::StoreSnap;

/// Events kept while the black box is not running yet.
const WAITING_MOST: usize = 64;

/// An event and its note, waiting for the black box.
struct Waiting {
    kind: EventKind,
    aux: u16,
    p: [u64; 4],
    note: Option<String>,
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

fn emit(kind: EventKind, (aux, p): (u16, [u64; 4]), note: Option<String>) {
    if mudskipper_blackbox::running() {
        mudskipper_blackbox::event_raw(kind as u16, aux, StrId::NONE, p, note.as_deref());
        return;
    }
    let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    if waiting.len() < WAITING_MOST {
        waiting.push(Waiting { kind, aux, p, note });
    }
}

/// The events made before the black box ran, in their order (on its thread, each tick).
pub(super) fn drain() {
    if !mudskipper_blackbox::running() {
        return;
    }
    let waiting = std::mem::take(&mut *WAITING.lock().unwrap_or_else(|e| e.into_inner()));
    for w in waiting {
        mudskipper_blackbox::event_raw(w.kind as u16, w.aux, StrId::NONE, w.p, w.note.as_deref());
    }
}

/// 901 `library_upkeep`, with its note (`thrash=N; stored=N; punched_mib=N; bad_after_evict=N`
/// and the action's own counts; the detector reads them).
pub(super) fn library_upkeep(event: LibraryUpkeep, note: String) {
    emit(LibraryUpkeep::KIND, event.event(), Some(note));
}

/// An event of the area map and the loading ahead (899, 900, 902, 906; A3/A4, wave 3), packed
/// by its `payload::learning` struct, with an optional note of counts.
pub(super) fn event(kind: EventKind, packed: (u16, [u64; 4]), note: Option<String>) {
    emit(kind, packed, note);
}

/// 905 `learning_reset`, one per line of the launcher's reset marker.
pub(super) fn learning_reset(event: LearningReset) {
    emit(LearningReset::KIND, event.event(), None);
}

/// Event 898 from the store's figures over the window (Phase 0's lookups and state; A1's live
/// size, run counter and hit ‰ history). Pure.
pub(super) fn library_minute(now: &StoreSnap, was: &StoreSnap, amd: bool, library: bool) -> LibraryMinute {
    let d = |a: u64, b: u64| if a >= b { a - b } else { a };
    let lookups = now.hits + now.misses;
    LibraryMinute {
        amd,
        library,
        at_cap: now.full,
        not_writing: !now.writing,
        identity_changed: now.identity_changed,
        state: now.state.min(3),
        hits: d(now.hits, was.hits),
        misses: d(now.misses, was.misses),
        entries: now.entries,
        // With the library, its live bytes; without it the data's end (dead records are not
        // counted then).
        mib: if now.library { now.live_bytes >> 20 } else { now.data_end >> 20 },
        hit_permille: if now.library { (now.hits * 1000).checked_div(lookups).unwrap_or(0) } else { 0 },
        hit_permille_last: now.hit_last,
        hit_permille_before: now.hit_before,
        run: now.run,
        ..LibraryMinute::default()
    }
}

/// On the black box's thread once a minute: event 898.
pub(super) fn minute(now: &StoreSnap, was: &StoreSnap) {
    use cmac_gpu::new_work::{Part, on};
    drain();
    let amd = cmac_gpu::hwinfo::amd_card();
    let lib = library_minute(now, was, amd, on(Part::Library) || now.library);
    emit(LibraryMinute::KIND, lib.event(), None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudskipper_blackbox::EventRec;

    fn back(lib: LibraryMinute) -> LibraryMinute {
        let (aux, p) = lib.event();
        LibraryMinute::of(&EventRec { kind: LibraryMinute::KIND as u16, aux, p, ..Default::default() })
    }

    #[test]
    fn event_898_takes_the_stores_minute_and_round_trips() {
        let was = StoreSnap { hits: 100, misses: 50, ..StoreSnap::default() };
        let now = StoreSnap {
            hits: 160,
            misses: 70,
            entries: 4_000,
            data_end: 3 << 30,
            state: 2,
            full: true,
            writing: false,
            ..StoreSnap::default()
        };
        let lib = library_minute(&now, &was, true, false);
        let got = back(lib);
        assert_eq!(got, lib);
        assert_eq!((got.hits, got.misses, got.entries, got.mib, got.state), (60, 20, 4_000, 3 << 10, 2));
        assert!(got.amd && got.at_cap && got.not_writing && !got.library);
        assert_eq!((got.pc_hits, got.run, got.hit_permille), (0, 0, 0), "A1's and A2's fields stay 0 without the library");
    }

    /// With the library on: its live bytes (not the data's end), the run's hit ‰ and the history.
    #[test]
    fn event_898_carries_the_librarys_size_run_and_hit_history() {
        let now = StoreSnap {
            hits: 750,
            misses: 250,
            entries: 70_000,
            data_end: 50 << 30,
            library: true,
            live_bytes: 30 << 30,
            run: 12,
            hit_last: 640,
            hit_before: 500,
            identity_changed: true,
            ..StoreSnap::default()
        };
        let got = back(library_minute(&now, &StoreSnap::default(), true, true));
        assert_eq!((got.mib, got.hit_permille, got.hit_permille_last, got.hit_permille_before, got.run), (30 << 10, 750, 640, 500, 12));
        assert!(got.library && got.identity_changed);
    }
}
