//! `CMAC_STAGE_QUICK_META` (on unless `0`, `off` or `false`): what a bind asks of a staged
//! view is read from the view's table entry alone, one cache line, in one look.
//!
//! Ported 2026-12-22 from vodka v0.9.0 (skuza-oss/vodka, `e71f45a`, GPL-3.0-or-later),
//! `crates/larp-gpu/src/descriptor/stage.rs`, commit ed4d78b and what followed it there:
//! `Entry::publish`, `detach` and `snapshot`, `quick_meta`, `probe_or_take`
//! (`LARP_STAGE_QUICK_META`, on there).
//!
//! An entry ([`Entry`]) holds, beside its key, the words of the record its view was made for
//! and the shift of the view's slot, under a version. So a bind does without:
//!
//! - the look at the view itself ([`Kept`], another cache line) to see that it is the record's;
//! - the look at the heap's shifts (a third) for the two bits a table's word carries;
//! - the second look at the entry where the first named a slot that is not ready in the list yet
//!   ([`look`] hands on what it read, [`take_looked`] takes it).
//!
//! # What throws the answer away
//!
//! Nothing is kept beside the key: [`Entry::snapshot`] answers only while the key does, so
//! whatever took the key away before takes this away in the same store. Every place that
//! changes what the full look would find, and what it does here:
//!
//! | Where | What changed | Here |
//! |---|---|---|
//! | `tell` (`changed`), over `RANGED` | a host copy the view reads: a streamed texture made anew, a buffer made or fed again | the key goes to 0: no answer |
//! | `tell`, over `RANGED_ENTRIES` | the same of a placed texture, a mip handle, a piece | the key goes to 0 |
//! | `left` | what lay at the view's address left | the entry's generation moves, then the key goes to 0: both are compared |
//! | `forgot` | the title released the resource; the record's number is given out again at another generation | the key goes to 0; the next record's generation is another |
//! | `sweep_table_incremental` | unused for some frames | the key goes to 0, then [`Entry::detach`] empties the entry before the view is let go |
//! | `take_kept`, `take_entry`, after `put_kept` | released, or ended, while the view was made | the key goes to 0 |
//! | `take_kept`, `take_entry`, before `put_kept` | a change met the view while it was made | it is never put here |
//! | `put_kept` | the entry gets another view | [`Entry::publish`]: words, shift, place and key are replaced under one version |
//! | `Kept`'s drop | the slot is given back, its shift set to 0 | only after one of the above and after every live list that looked before it ended (`retire`) |
//!
//! Each of them counts `MOVED` after its store as before, which ends the ways of the lists'
//! memo (`crate::draw` `StagedMemo`): the shift a way carries ends with its slot.
//!
//! The shift never changes while the view stands: it is written with the slot's descriptor, at
//! the view's making (`make_kept`), before the view is put here.
//!
//! A look while [`Entry::publish`] writes, or across one, finds an odd version or another one
//! at its end and gives nothing: the bind goes the full way, which waits for the entry's lock.
//! Only the lock's holder publishes. The others above only take the key away, which can make
//! an answer nothing, never another answer.
//!
//! What a look found is used at that bind, for a list that is live ([`Live`]): the view it
//! names is let go only after the list ends, as for `kept_answering`. It is kept nowhere.
//!
//! Not taken over: vodka's `shape` (what kind of view a slot shows, for its promoted views;
//! CMAC marks the typed ones, `HostHeap::typed_at`) and its `HAS_WHY` (diagnostics: a view whose
//! making noted something; here `Taken::why` is asked in the full path, and such a view is
//! never noted ready, so the quick path never ends with one a stage reads).

use std::sync::OnceLock;
use std::sync::atomic::{Ordering::AcqRel, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, fence};

use super::{
    Entry, Found, Got, KIND_SHIFT, Kept, Live, MIP, PLACED, PLACED_TABLE, Quick, Record, Shows, TEXTURE, Taken, answers,
    carried, carried_entry, entry_made, find, heap, now, quick, take, touch,
};

/// `CMAC_STAGE_QUICK_META`, read once for the run.
#[inline]
pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::draw::default_on("CMAC_STAGE_QUICK_META");
        tracing::info!(on, "staged views: a view's record, slot and shift are read from its entry in one look (CMAC_STAGE_QUICK_META)");
        on
    })
}

/// The shift the staged region's heap holds for host slot `index`, as a table's word carries
/// it: 4, 8 or 12, and 0 for every other (`crate::draw` `pack_shift_into_word`).
pub(super) fn shift_held(index: u32) -> u32 {
    let shift = super::super::host::held_shift(heap().and_then(|heap| heap.shifts.as_deref()), index);
    if shift <= 12 && shift & 3 == 0 { shift } else { 0 }
}

impl Entry {
    /// Puts a view in the entry: its place, the words of its record, its slot's shift and its
    /// key, under one version. The key it had. By the holder of the entry's lock alone.
    pub(super) fn publish(&self, view: *mut Kept, words: u64, shift: u32, key: u64) -> u64 {
        let version = self.version.load(Relaxed);
        // (At the counter's end the entry stays at an odd version for good and gives nothing
        // more, rather than a version it had before.)
        self.version.store(version.saturating_add(1), Relaxed);
        fence(Release);
        self.words.store(words, Relaxed);
        self.meta.store(shift, Relaxed);
        self.view.store(view, Release);
        let was = self.key.swap(key, AcqRel);
        self.version.store(version.saturating_add(2), Release);
        was
    }

    /// Empties the entry, whose key was taken away before. By the holder of its lock.
    pub(super) fn detach(&self) {
        if enabled() {
            self.publish(std::ptr::null_mut(), 0, 0, 0);
        } else {
            self.view.store(std::ptr::null_mut(), Release);
        }
    }

    /// The key, the shift and the place of the entry's view, if it answers for records of
    /// `generation` (`words`: of an entry of `PLACED_TABLE`, the record's words): all of one
    /// [`Self::publish`].
    ///
    /// The even version read first is of a publish that ended; a load here that sees a later
    /// one's store makes the version read last at least that one's odd one (its fence, ours).
    #[inline]
    pub(super) fn snapshot(&self, generation: u32, words: Option<u64>) -> Option<(u64, u32, *const Kept)> {
        let version = self.version.load(Acquire);
        if version & 1 != 0 {
            return None;
        }
        let record = self.words.load(Relaxed);
        let shift = self.meta.load(Relaxed);
        let view = self.view.load(Relaxed).cast_const();
        let key = self.key.load(Acquire);
        // (Of an entry of `PLACED_TABLE`; 0 in the other table.)
        let current = self.generation.load(Acquire);
        fence(Acquire);
        let same = self.version.load(Relaxed) == version
            && answers(key, generation)
            && (current == 0 || current == generation)
            && words.map_or((record >> 32) as u32 == generation, |words| words == record);
        same.then_some((key, shift, view))
    }
}

/// What one look at an entry found: the view, its slot, what it views and its shift. For the
/// bind that looked, whose list is live.
#[derive(Clone, Copy)]
pub(crate) struct Looked {
    entry: &'static Entry,
    kept: *const Kept,
    pub(crate) index: u32,
    pub(crate) texture: bool,
    pub(crate) shift: u8,
}

impl Looked {
    fn taken(&self) -> Taken {
        Taken { shows: Shows::Kept(self.kept), found: Found::Table, made: false }
    }
}

/// [`quick`], and in `seen` what the look at the record's entry found, for [`take_looked`] and
/// [`find_looked`] at the same bind. Nothing in `seen` with the switch off, for a slot the
/// record carries (no entry) and where the entry does not answer.
#[inline]
pub(crate) fn look(r: &Record, seen: &mut Option<Looked>) -> Option<Quick> {
    if !enabled() {
        return quick(r);
    }
    let (entry, generation, words) = match r.generation >> KIND_SHIFT {
        0 => (entry_made(r.i)?, r.generation, None),
        PLACED | MIP => {
            if r.generation >> KIND_SHIFT == PLACED
                && let Some(c) = carried(r)
            {
                return Some(Quick { index: c.index, texture: false, carried: true, shift: None });
            }
            let (i, generation) = carried_entry(r)?;
            (PLACED_TABLE.made(i)?, generation, Some(u64::from(r.generation) << 32 | u64::from(r.i)))
        }
        _ => return None,
    };
    let (key, shift, kept) = entry.snapshot(generation, words)?;
    let (index, texture, shift) = (key as u32, (key >> 32) as u32 & TEXTURE != 0, shift as u8);
    *seen = (!kept.is_null()).then_some(Looked { entry, kept, index, texture, shift });
    Some(Quick { index, texture, carried: false, shift: Some(shift) })
}

/// [`take`] for record `r`, whose entry this bind has looked at (`seen`, by [`look`]; none: it
/// is looked for now).
#[inline]
pub(crate) fn take_looked(r: &Record, live: &Live, seen: Option<Looked>) -> Got {
    match seen {
        Some(seen) => {
            debug_assert!(live.serial() != 0, "a staged view taken for a list not live");
            touch(&seen.entry.used, now());
            Got::Staged(seen.taken())
        }
        None => take(r, live),
    }
}

/// [`find`], as [`take_looked`].
#[inline]
pub(crate) fn find_looked(r: &Record, live: &Live, seen: Option<Looked>) -> Option<Taken> {
    match seen {
        Some(seen) => Some(seen.taken()),
        None => find(r, live),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From vodka v0.9.0, its `snapshot_rejects_odd_versions_revocation_reuse_and_exhaustion`:
    /// each way an answer ends (the table at the head of this file), on an entry of no table.
    #[test]
    fn an_entry_gives_nothing_once_its_key_its_generation_or_its_version_moved() {
        let entry = Entry::default();
        let key = |generation: u32, index: u32| u64::from(generation) << 32 | u64::from(index);
        let place = std::ptr::dangling_mut::<Kept>();
        assert!(entry.snapshot(7, None).is_none(), "nothing put yet");
        assert_eq!(entry.publish(place, key(7, 3), 8, key(7 | TEXTURE, 40)), 0);
        assert_eq!(entry.snapshot(7, None), Some((key(7 | TEXTURE, 40), 8, place.cast_const())));
        assert_eq!(entry.snapshot(7, Some(key(7, 3))).map(|s| s.1), Some(8));
        // Another record's words, another generation.
        assert!(entry.snapshot(7, Some(key(7, 4))).is_none());
        assert!(entry.snapshot(8, None).is_none());
        // A change, a release or the sweep takes the key away; the rest still lies there.
        entry.key.store(0, Release);
        assert!(entry.snapshot(7, None).is_none());
        // Another view in the entry: what is given is the new one's whole.
        entry.publish(place, key(9, 3), 4, key(9, 41));
        assert!(entry.snapshot(7, None).is_none());
        assert_eq!(entry.snapshot(9, None), Some((key(9, 41), 4, place.cast_const())));
        // What lay there left: the generation moves before the key goes.
        entry.generation.store(10, Release);
        assert!(entry.snapshot(9, None).is_none());
        entry.generation.store(9, Release);
        assert!(entry.snapshot(9, None).is_some());
        // Being written.
        entry.version.fetch_add(1, AcqRel);
        assert!(entry.snapshot(9, None).is_none());
        entry.version.fetch_add(1, Release);
        assert!(entry.snapshot(9, None).is_some());
        // Emptied.
        entry.publish(std::ptr::null_mut(), 0, 0, 0);
        assert!(entry.snapshot(9, None).is_none());
        // The counter's end: nothing more, for good.
        entry.version.store(u64::MAX - 1, Release);
        entry.publish(place, key(9, 3), 4, key(9, 41));
        assert!(entry.snapshot(9, None).is_none());
        entry.publish(place, key(9, 3), 4, key(9, 41));
        assert!(entry.snapshot(9, None).is_none());
    }
}
