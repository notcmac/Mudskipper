//! Parts of the draw path from vodka (skuza-oss/vodka) v0.9.0, commit e71f45a,
//! `crates/larp-gpu/src/draw.rs`, GPL-3.0-or-later. Ported 2026-12-22.
//!
//! - `CMAC_TRANSIENT_KEEP_ON_STREAM` (vodka 5d661a0 `TransientTableCache::sync` and
//!   `revalidate`, on since c4a8763): a transient table's list kept under another count of
//!   changes of host copies is given again once every one of its words still answers for
//!   its record ([`TransientTables::lookup_past_change`]).
//! - `CMAC_CARRY_STREAM_ISOLATE` (vodka 8c3a92e `StagedMemo::sync` and `advance`): the staged
//!   memo keeps its ways across such a change and asks each again once
//!   ([`carry_stream_isolate`], `StagedMemo::sync_past_change`).
//! - `CMAC_DEPTH_READ_STICKY` (vodka 4a50ea7 `steady_texture_read`): a shader's read of a
//!   depth texture stays ready until a texture of the list is written.
//! - `CMAC_STAND_PREFETCH` (vodka d1bcdd2 `StagedMemo::prefetch_ahead`, on since c4a8763):
//!   while a list is built, the memo set and the staged entry of the record three ahead are
//!   fetched.
//!
//! Each is on unless its switch is `0` (as vodka 0.9.0 ships them; the owner's word of
//! 2026-12-22): with `0` the engine does what it did before.
//!
//! What ends an answer kept here, so that no draw is given a view of what lay there before:
//!
//! | what happens | a kept table's list | a way of the staged memo |
//! |---|---|---|
//! | a streamed texture is replaced, a buffer's copy is made again, a change meets a view's memory | `stage::seq` moves: every record of the list is asked for its slot again, and the list is given only if each gives the slot it has | `stage::seq` moves: the record is asked again before the way answers |
//! | a view's slot is given to another view (its entry's key cleared or replaced) | `stage::moved` is in the key: never found again | `stage::moved` is in the scope: all ways end |
//! | a frame set or an idle view ends, uncounted | the record gives the slot no more: not found | the record gives the slot no more: no answer |
//! | the title writes the record | every byte of each record is compared | the record's index and generation are the way's key |
//! | a shader's or a copy's write to a texture or buffer of the list, a buffer refreshed | the list's counts are in the key | the counts are in the scope |
//! | another host list, heap, part of the title's list, or the state's lists end | in the key (their slots may be other views' from then on) | in the scope |

use std::sync::OnceLock;

use super::{
    Own, StagedMemo, StagedScope, StagedSlot, TransientHit, TransientKey, TransientStorage, TransientTables,
    carries_past_change, names_the_same,
};
use crate::descriptor::host::TextureSide;
use crate::descriptor::stage::Quick;

/// Whether switch `name` is on: unless it is `0`, `off` or `false`, read once for the run and
/// said if it is off.
fn switch(cell: &OnceLock<bool>, name: &str, what: &str) -> bool {
    *cell.get_or_init(|| {
        let on = super::default_on(name);
        if !on {
            tracing::info!("perf: off: {what} ({name}=0)");
        }
        on
    })
}

/// `CMAC_TRANSIENT_KEEP_ON_STREAM`.
pub(super) fn transient_keep_on_stream() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch(&ON, "CMAC_TRANSIENT_KEEP_ON_STREAM", "transient tables kept across changes of host copies")
}

/// `CMAC_CARRY_STREAM_ISOLATE`.
pub(super) fn carry_stream_isolate() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch(&ON, "CMAC_CARRY_STREAM_ISOLATE", "staged memo kept across changes of host copies")
}

/// `CMAC_DEPTH_READ_STICKY`.
pub(super) fn depth_read_sticky() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch(&ON, "CMAC_DEPTH_READ_STICKY", "a depth texture's shader read stays ready until a write")
}

/// `CMAC_STAND_PREFETCH`.
#[cfg(target_arch = "x86_64")]
pub(super) fn stand_prefetch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    switch(&ON, "CMAC_STAND_PREFETCH", "staged entries fetched ahead while a table list is built")
}

impl TransientKey {
    /// Whether a list kept under `self` is the one `asked` for but for the count of changes
    /// of host copies ([`StagedScope::seq`]): the same heap, host list, live serial, counts
    /// (the staged slots moved among them), part, layout, size and records' hash.
    fn differs_in_seq_alone(self, asked: TransientKey) -> bool {
        self.scope.seq != asked.scope.seq
            && self == TransientKey { scope: StagedScope { seq: self.scope.seq, ..asked.scope }, ..asked }
    }
}

impl TransientTables {
    /// [`TransientTables::lookup`]; with `keep` (`CMAC_TRANSIENT_KEEP_ON_STREAM`) a list kept
    /// under another count of changes of host copies is found too, once each of its words
    /// still answers for its record ([`TransientTables::restamp`]).
    ///
    /// What the count stood for: a change of host copies can make a record give another slot
    /// with no staged slot counted as moved (a view of a frame set that ended, a view kept by
    /// address let go idle: `crate::descriptor::stage`'s `MOVED`). So each record is asked
    /// again ([`carries_past_change`]: `stage::quick` must give the very slot the list has),
    /// and a list with one word that no longer answers is not given: it is built as before.
    /// Everything else the key holds is compared as before, and the caller proves each
    /// slot named, ready and packed alike afterwards (`Seen::transient_hit_buffers`).
    pub(super) fn lookup_past_change(
        &mut self,
        key: TransientKey,
        entries: &[u32],
        records: &[[u64; 4]],
        keep: bool,
    ) -> Option<TransientHit<'_>> {
        if keep {
            self.restamp(key, entries, records, |record, word| carries_past_change(Own::None, record, word));
        }
        self.lookup(key, entries, records)
    }

    /// vodka's `TransientTableCache::revalidate`: each list kept in `key`'s set under a key
    /// that differs from it in the count of changes of host copies alone, for these very
    /// entries and records, gets `key` once `answers` holds for every record and the word
    /// kept for it. A list one of whose words does not answer keeps its old key and is
    /// found no more.
    fn restamp(
        &mut self,
        key: TransientKey,
        entries: &[u32],
        records: &[[u64; 4]],
        answers: impl Fn(&[u64; 4], u32) -> bool,
    ) {
        let index = key.hash as usize & (Self::SETS - 1);
        match &mut self.0 {
            TransientStorage::Compact(sets) => {
                let Some(set) = sets.get_mut(index) else { return };
                for way in &mut set.ways {
                    if !way.key.is_some_and(|kept| kept.differs_in_seq_alone(key)) {
                        continue;
                    }
                    let len = usize::from(way.len);
                    if names_the_same(entries, &way.entries[..len], records.len())
                        && way.records[..len] == *records
                        && records.iter().zip(&way.words[..len]).all(|(record, &word)| answers(record, word))
                    {
                        way.key = Some(key);
                    }
                }
            }
            TransientStorage::Boxed(sets) => {
                let Some(set) = sets.get_mut(index) else { return };
                for way in set.ways.iter_mut().flatten() {
                    if !way.key.differs_in_seq_alone(key) {
                        continue;
                    }
                    let b = &way.built;
                    if names_the_same(entries, &b.entries, records.len())
                        && b.records.len() == records.len()
                        && b.records.iter().zip(records).all(|(was, now)| was.as_ref() == Some(now))
                        && b.entries.iter().zip(records).all(|(&e, record)| {
                            b.words.get((e & crate::tablefill::INDEX) as usize).is_some_and(|&word| answers(record, word))
                        })
                    {
                        way.key = key;
                    }
                }
            }
        }
    }
}

impl StagedMemo {
    /// vodka's `StagedMemo::sync` with its `isolate`: a scope that differs from the memo's
    /// in the count of changes of host copies alone keeps the ways (`isolate`,
    /// `CMAC_CARRY_STREAM_ISOLATE`), each to be asked again once
    /// ([`StagedMemo::asked_again`]); any other change of scope ends them all, as before.
    #[inline]
    pub(super) fn sync_past_change(&mut self, scope: StagedScope, isolate: bool) {
        if self.scope != scope {
            let seq_only = isolate && scope == (StagedScope { seq: scope.seq, ..self.scope });
            self.scope = scope;
            self.advance(seq_only);
        }
    }

    /// vodka's `StagedMemo::advance`: a new epoch. Ways of an epoch before `first_valid`
    /// are dead; `seq_only` leaves that where it is, so the ways live so far stay, of an
    /// older epoch than the memo's.
    #[inline]
    pub(super) fn advance(&mut self, seq_only: bool) {
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.entries.fill([StagedSlot::default(); 2]);
            self.epoch = 1;
            self.first_valid = 1;
        } else if !seq_only {
            self.first_valid = self.epoch;
        }
    }

    /// The way `way` of `set`, kept for `key` from before a change of host copies, asked
    /// again: `quick` is what the record gives now, and is the answer. The way holds it
    /// under the memo's epoch if it is an ordinary buffer's slot, else nothing. (vodka's
    /// `StagedMemo::repeat` keeps the way's slot where `stage::quick` gives the same one:
    /// here what `quick` gives is taken, the same slot in that case.)
    #[inline]
    pub(super) fn asked_again(&mut self, set: usize, way: usize, key: u64, quick: Option<Quick>) -> Option<Quick> {
        match quick {
            Some(q) if !q.texture && !q.carried => {
                self.entries[set][way] = StagedSlot::of(key, &q, self.epoch);
                self.set_mru(set, way);
            }
            _ => self.entries[set][way] = StagedSlot::default(),
        }
        quick
    }

    /// vodka's `StagedMemo::prefetch_ahead`: the memo's set and the staged entry of the
    /// record three after `i` in `records` (one bind's records read before, whole) are
    /// fetched towards the cache. Nothing is read from the title's slots, decoded to a
    /// resource or changed: a hint.
    #[cfg(target_arch = "x86_64")]
    #[inline]
    pub(super) fn prefetch_ahead(memo: Option<&StagedMemo>, records: &[[u64; 4]], i: usize) {
        use core::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        let Some(words) = i.checked_add(3).and_then(|j| records.get(j)) else { return };
        let Some(r) = crate::descriptor::staged_record_in(words) else { return };
        if let Some(memo) = memo {
            let set = &memo.entries[Self::index((u64::from(r.generation) << 32) | u64::from(r.i))];
            // SAFETY: the set is inside the memo, which the state owns: a hint at its address.
            unsafe { _mm_prefetch::<_MM_HINT_T0>(std::ptr::from_ref(set).cast()) };
        }
        crate::descriptor::stage::prefetch_entry(&r);
    }
}

/// vodka's `steady_texture_read`: whether a shader's read of a texture, made readable now,
/// stays so with nothing left to do at its next use in the list, until a texture of the list
/// is written (`HostList::texture_writes`, counted when a use of a texture the list names
/// goes to one that writes it: a target, a depth target written, unordered access, a copy's
/// destination, a clear).
///
/// `sticky` (`CMAC_DEPTH_READ_STICKY`): a depth texture's read stands like any other's. A
/// read through a depth view that only reads is of the same class as a shader's
/// (`crate::host::use_class`), so it ends nothing; a depth view that writes is another class
/// and counts. Left asked at every use: a view the title placed, an alias's copy, a view
/// cast over another format's texture, a view with a twin, and a texture of the layer's own
/// whose rest state is not the shader-read state (it is moved for each use).
///
/// Without it, as before: a view the title placed, an alias's copy and every depth texture
/// are asked at every use.
pub(super) fn steady_texture_read(side: &TextureSide, placed: bool, flags: u32, rest: Option<u32>, sticky: bool) -> bool {
    const DEPTH_STENCIL: u32 = 0x2;
    const SHADER_READ: u32 = 0x40 | 0x80;
    !placed
        && side.alias.is_none()
        && if sticky {
            rest.is_none_or(|state| state & SHADER_READ == SHADER_READ) && !side.cast && side.twin.is_none()
        } else {
            flags & DEPTH_STENCIL == 0
        }
}

#[cfg(test)]
mod tests {
    use super::super::{Built, Counts, DEPTH_READ, DEPTH_WRITE};
    use super::*;
    use crate::descriptor::stage;

    fn storages() -> [TransientTables; 2] {
        [TransientTables(TransientStorage::Compact(Vec::new())), TransientTables(TransientStorage::Boxed(Vec::new()))]
    }

    fn offset_of(hit: Option<TransientHit<'_>>) -> Option<u64> {
        hit.map(|hit| {
            let mut b = Built::default();
            hit.restore_into(&mut b, 0);
            b.offset
        })
    }

    /// A list of two entries (slots 0 and 2 of a table of 3) whose words are `words`, kept
    /// under `key`.
    fn keep(cache: &mut TransientTables, key: TransientKey, records: [[u64; 4]; 2], words: [u32; 2], offset: u64) {
        let built = Built {
            made: true,
            entries: vec![0, 2],
            at: vec![1, 0, 2],
            words: vec![words[0], 0, words[1]],
            records: records.into_iter().map(Some).collect(),
            layout: key.layout,
            count: key.count,
            chunk: 90,
            offset,
            ..Built::default()
        };
        cache.remember(key, &built, 0);
    }

    fn key_for(records: &[[u64; 4]], seq: u64) -> TransientKey {
        let scope = StagedScope { heap: 5, list: 8, live: 3, counts: Counts::default(), seq };
        TransientKey { scope, part: 7, layout: 6, count: 3, hash: TransientTables::hash(6, 3, records) }
    }

    /// vodka 5d661a0's `transient_keep_on_stream_only_preserves_sequence_changes`, for this
    /// engine's key: a change of host copies alone keeps a list whose records still answer,
    /// and stamps it; a change of anything else the key holds never does; with the switch
    /// off every change of the count is a miss, as before.
    #[test]
    fn a_kept_table_outlives_only_a_change_of_host_copies() {
        let entries = [0, 2];
        for (n, mut cache) in storages().into_iter().enumerate() {
            let at = 0x3F_E500 + 4 * n as u32;
            let base = 0xFFFF_8000_7E50_0000 + 0x1000 * n as u64;
            let records = [
                stage::indexed_test_record(at, 20, (base, base + 0x40)),
                stage::indexed_test_record(at + 1, 21, (base + 0x100, base + 0x140)),
            ];
            let key = key_for(&records, 4);
            // (The second word with a packed shift: the slot is what is asked.)
            keep(&mut cache, key, records, [20, 21 | 2 << 28], 500);
            let later = |seq| TransientKey { scope: StagedScope { seq, ..key.scope }, ..key };
            // Off: a miss, and the list stays under its own count.
            assert!(cache.lookup_past_change(later(5), &entries, &records, false).is_none());
            assert_eq!(offset_of(cache.lookup(key, &entries, &records)), Some(500));
            // On, and anything else of the key another: never kept.
            let c = Counts::default();
            for other in [
                TransientKey { scope: StagedScope { heap: 6, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { list: 9, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { live: 4, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { counts: Counts { moved: 1, ..c }, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { counts: Counts { buffers: 1, ..c }, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { counts: Counts { textures: 1, ..c }, ..later(5).scope }, ..key },
                TransientKey { scope: StagedScope { counts: Counts { objects: 1, ..c }, ..later(5).scope }, ..key },
                TransientKey { part: 8, ..later(5) },
                TransientKey { layout: 7, ..later(5) },
                TransientKey { count: 4, ..later(5) },
                TransientKey { hash: key.hash ^ 16, ..later(5) },
            ] {
                assert!(cache.lookup_past_change(other, &entries, &records, true).is_none());
            }
            // Other entries or other records under the later count: not this list.
            assert!(cache.lookup_past_change(later(5), &[0, 1], &records, true).is_none());
            let mut changed = records;
            changed[1][3] ^= 1;
            assert!(cache.lookup_past_change(later(5), &entries, &changed, true).is_none());
            // None of those stamped it.
            assert_eq!(offset_of(cache.lookup(key, &entries, &records)), Some(500));
            // On: kept, and stamped with the later count.
            assert_eq!(offset_of(cache.lookup_past_change(later(5), &entries, &records, true)), Some(500));
            assert_eq!(offset_of(cache.lookup(later(5), &entries, &records)), Some(500));
            assert!(cache.lookup(key, &entries, &records).is_none());
            // And again, several changes on.
            assert_eq!(offset_of(cache.lookup_past_change(later(9), &entries, &records, true)), Some(500));
        }
    }

    /// The check that stands in for the count (vodka 5d661a0's
    /// `transient_stream_revalidates_each_way_and_unread_staged_word`): a list is kept across
    /// a change of host copies only if every record still gives the very slot the list has
    /// for it. Fails if [`TransientTables::restamp`] stamps without asking.
    #[test]
    fn a_kept_table_whose_record_gives_another_slot_is_not_kept() {
        let entries = [0, 2];
        for (n, mut cache) in storages().into_iter().enumerate() {
            let at = 0x3F_E510 + 4 * n as u32;
            let base = 0xFFFF_8000_7E51_0000 + 0x1000 * n as u64;
            let (first, second) = ((base, base + 0x40), (base + 0x100, base + 0x140));
            let records = [stage::indexed_test_record(at, 30, first), stage::indexed_test_record(at + 1, 31, second)];
            let key = key_for(&records, 4);
            let later = |seq| TransientKey { scope: StagedScope { seq, ..key.scope }, ..key };
            // A word of another slot than its record gives (the second entry's): not kept,
            // and not stamped.
            keep(&mut cache, key, records, [30, 32], 500);
            assert!(cache.lookup_past_change(later(5), &entries, &records, true).is_none());
            assert!(cache.lookup(later(5), &entries, &records).is_none());
            assert_eq!(offset_of(cache.lookup(key, &entries, &records)), Some(500));
            // The right words: kept.
            keep(&mut cache, key, records, [30, 31], 650);
            assert_eq!(offset_of(cache.lookup_past_change(later(5), &entries, &records, true)), Some(650));
            // A change meets the second record's view: its entry answers no more. (In the
            // engine that also counts a staged slot moved, which the key holds; here the key
            // is left as it was, to show the asking alone.)
            stage::changed(second.0, second.1);
            assert!(cache.lookup_past_change(later(6), &entries, &records, true).is_none());
            assert!(cache.lookup(later(6), &entries, &records).is_none());
            // A change elsewhere would have kept it: the first record still answers.
            assert!(carries_past_change(Own::None, &records[0], 30));
            assert!(!carries_past_change(Own::None, &records[1], 31));
        }
    }

    /// A record that carries the slot of a view of a frame set: with no device here no
    /// set's slot answers (`stage::framed_test_record`), so this shows that such a record is
    /// asked, and that a list is not kept on the strength of its other records.
    #[test]
    fn a_kept_table_with_a_set_s_slot_that_does_not_answer_is_not_kept() {
        let entries = [0, 2];
        for (n, mut cache) in storages().into_iter().enumerate() {
            let at = 0x3F_E520 + 4 * n as u32;
            let base = 0xFFFF_8000_7E52_0000 + 0x1000 * n as u64;
            let (set, framed) = stage::framed_test_record((0x12_3460_0000 + 0x1000 * n as u64, 0x12_3460_0040 + 0x1000 * n as u64));
            let records = [stage::indexed_test_record(at, 40, (base, base + 0x40)), framed];
            let key = key_for(&records, 4);
            keep(&mut cache, key, records, [40, 1], 500);
            drop(set);
            let later = TransientKey { scope: StagedScope { seq: 5, ..key.scope }, ..key };
            assert!(cache.lookup_past_change(later, &entries, &records, true).is_none());
            assert_eq!(offset_of(cache.lookup(key, &entries, &records)), Some(500));
        }
    }

    /// vodka 8c3a92e's `carry_and_memo_isolate_only_unrelated_streaming`, the memo's half:
    /// with the isolate a way outlives a change of host copies alone and is asked again
    /// once; without it, and at any other change of scope, it is dead.
    #[test]
    fn the_memo_keeps_a_way_only_across_a_change_of_host_copies_and_asks_it_again() {
        use crate::descriptor::Record;
        let scope = StagedScope { heap: 5, list: 8, live: 3, counts: Counts::default(), seq: 4 };
        let streamed = StagedScope { seq: 7, ..scope };
        let a = Record { i: 1, generation: 2, carried: [0; 5] };
        let query = |index| Some(Quick { index, texture: false, carried: false, shift: None });
        let primed = || {
            let mut memo = StagedMemo::new(scope);
            assert_eq!(memo.resolve(&a, 0, || query(15)).unwrap().index, 15);
            assert_eq!(memo.resolve(&a, 0, || panic!("a way of the memo's epoch is not asked")).unwrap().index, 15);
            memo
        };
        // Without the isolate a change of host copies ends every way, as before.
        let mut memo = primed();
        memo.sync_past_change(streamed, false);
        assert_eq!(memo.first_valid, memo.epoch);
        assert!(memo.resolve(&a, 0, || None).is_none());
        // With it the way stays, of an older epoch, and is asked again: what the record
        // gives now is the answer, not what the way held.
        let mut memo = primed();
        memo.sync_past_change(streamed, true);
        assert!(memo.first_valid < memo.epoch);
        assert_eq!(memo.resolve(&a, 0, || query(16)).unwrap().index, 16);
        // Asked once: it is of the memo's epoch now.
        assert_eq!(memo.resolve(&a, 0, || panic!("asked a second time")).unwrap().index, 16);
        // A record that gives nothing now: no answer, and the way is gone.
        let mut memo = primed();
        memo.sync_past_change(streamed, true);
        assert!(memo.resolve(&a, 0, || None).is_none());
        assert_eq!(memo.resolve(&a, 0, || query(17)).unwrap().index, 17);
        // A texture's slot or a carried one is the answer, and is not kept.
        for (texture, carried) in [(true, false), (false, true)] {
            let mut memo = primed();
            memo.sync_past_change(streamed, true);
            let q = Quick { index: 18, texture, carried, shift: None };
            assert_eq!(memo.resolve(&a, 0, || Some(q)).unwrap().index, 18);
            assert!(memo.resolve(&a, 0, || None).is_none());
        }
        // Any other change of scope, with the count changed too or not: dead with the
        // isolate as without.
        for next in [
            StagedScope { heap: 6, ..streamed },
            StagedScope { list: 9, ..streamed },
            StagedScope { live: 9, ..streamed },
            StagedScope { counts: Counts { moved: 1, ..Counts::default() }, ..streamed },
            StagedScope { counts: Counts { buffers: 1, ..Counts::default() }, ..streamed },
            StagedScope { counts: Counts { textures: 1, ..Counts::default() }, ..scope },
            StagedScope { counts: Counts { objects: 1, ..Counts::default() }, ..scope },
        ] {
            let mut memo = primed();
            memo.sync_past_change(next, true);
            assert_eq!(memo.first_valid, memo.epoch);
            assert!(memo.resolve(&a, 0, || None).is_none());
        }
        // A way kept across one change of host copies is dead at the next other change.
        let mut memo = primed();
        memo.sync_past_change(streamed, true);
        memo.sync_past_change(StagedScope { list: 9, ..streamed }, true);
        assert!(memo.resolve(&a, 0, || None).is_none());
        // The epoch's wrap empties the memo whatever the change.
        let mut memo = primed();
        memo.epoch = u32::MAX;
        memo.sync_past_change(streamed, true);
        assert_eq!((memo.epoch, memo.first_valid), (1, 1));
        assert!(memo.resolve(&a, 0, || None).is_none());
    }

    /// vodka d1bcdd2's `stand_prefetch_leaves_snapshot_and_memo_untouched_at_the_tail`.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn the_prefetch_changes_nothing_and_stays_inside_the_records() {
        let scope = StagedScope { heap: 5, list: 8, live: 3, counts: Counts::default(), seq: 4 };
        let words = stage::indexed_test_record(0x3F_E530, 10, (0xFFFF_8000_7E53_0000, 0xFFFF_8000_7E53_0040));
        let r = crate::descriptor::staged_record_in(&words).expect("a staged record");
        let records = [[0; 4], [0; 4], [0; 4], words, [u64::MAX; 4]];
        let mut memo = StagedMemo::new(scope);
        let query = |index| Some(Quick { index, texture: false, carried: false, shift: None });
        assert_eq!(memo.resolve(&r, 0, || query(10)).unwrap().index, 10);
        let before = (memo.epoch, memo.first_valid, memo.mru);
        for with_memo in [true, false] {
            for len in 0..=records.len() {
                for i in 0..=len {
                    StagedMemo::prefetch_ahead(with_memo.then_some(&memo), &records[..len], i);
                }
            }
            StagedMemo::prefetch_ahead(with_memo.then_some(&memo), &records, usize::MAX);
            assert_eq!((memo.epoch, memo.first_valid, memo.mru), before);
        }
        assert_eq!(memo.resolve(&r, 0, || panic!("the way is still there")).unwrap().index, 10);
        assert_eq!(stage::quick(&r).map(|q| q.index), Some(10));
    }

    /// vodka 4a50ea7's `depth_srv_stands_through_read_only_depth_until_write_or_reset`, the
    /// parts that need no host list: the rule, and what ends the readiness. A read through a
    /// depth view that only reads is of the shader read's class, so a list notes no change
    /// of use for it; a depth view that writes is another class, a write, and
    /// `HostList::uses` counts it in `texture_writes`, which empties the list's bits of the
    /// textures made readable (`Seen::textures_now`).
    #[test]
    fn a_depth_texture_s_read_stands_until_a_use_that_writes() {
        use crate::host::use_class;
        const DEPTH_STENCIL: u32 = 0x2;
        const SHADER_READ: u32 = 0x40 | 0x80;
        let side = TextureSide::default();
        assert!(!steady_texture_read(&side, false, DEPTH_STENCIL, None, false));
        assert!(steady_texture_read(&side, false, DEPTH_STENCIL, None, true));
        let shader = use_class(SHADER_READ);
        assert_eq!(use_class(DEPTH_READ), shader);
        assert_ne!(use_class(DEPTH_WRITE), shader);
        // Every use that writes a texture is a class of its own, never the read's: the
        // count of writes moves for each of them.
        for write in [0x4, 0x8, DEPTH_WRITE, 0x400, 0x1000] {
            assert_ne!(use_class(write), shader, "{write:#x}");
        }
    }

    /// vodka 4a50ea7's `segment_rest_and_special_reads_cannot_leave_texture_readiness`.
    #[test]
    fn a_resting_placed_cast_or_alias_read_is_asked_at_every_use() {
        const SHADER_READ: u32 = 0x40 | 0x80;
        const COPY_SOURCE: u32 = 0x800;
        let mut side = TextureSide::default();
        for flags in [0, 2] {
            for rest in [0, DEPTH_WRITE, DEPTH_READ, 0x40, 0x80, COPY_SOURCE] {
                assert!(!steady_texture_read(&side, false, flags, Some(rest), true));
            }
            for rest in [SHADER_READ, SHADER_READ | COPY_SOURCE] {
                assert!(steady_texture_read(&side, false, flags, Some(rest), true));
            }
            assert!(!steady_texture_read(&side, true, flags, None, true));
            side.cast = true;
            assert!(!steady_texture_read(&side, false, flags, None, true));
            side.cast = false;
            side.alias = Some(1);
            assert!(!steady_texture_read(&side, false, flags, None, true));
            assert!(!steady_texture_read(&side, false, flags, None, false));
            side.alias = None;
        }
        // Without the switch, as before: the rest state, a cast and a twin are not asked;
        // a placed view, an alias and a depth texture are.
        assert!(steady_texture_read(&side, false, 0, Some(0), false));
        assert!(!steady_texture_read(&side, true, 0, None, false));
        assert!(!steady_texture_read(&side, false, 2, Some(SHADER_READ), false));
    }
}
