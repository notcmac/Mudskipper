//! Two savings where a stage's bind reads its tables' lists (`State::stage_lists`).
//!
//! Ported 2026-12-22 from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit
//! 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/draw.rs`: `State::stand_idle`
//! (`LARP_W4_STAGE_ELIDE`, on there) and `own_table_cache` (the second half of
//! `LARP_DRAW_BYTE_VIEWS_CACHE`, on there; its first half, the views' slots, is
//! `State::view_entry`'s `byte_views` here since 2026-12-10).
//!
//! **`CMAC_STAGE_ELIDE`, on unless `0`.** A table's list that stands is placed as it is without
//! the full bind's steps (`super::standing_fast`). That asked that no entry of it owes work,
//! and, unless `CMAC_STANDING_FAST_BYTES=1`, that it has no entry named by its bytes' place for
//! any stage whose program takes some entries as slots. With this switch it is asked of the
//! entries this stage reads only. Nothing is remembered: every condition is looked at anew at
//! each bind, and `State::stand` under the same conditions does nothing (its walk is over the
//! owed entries the stage reads, there are none, and no view is made after it).
//!
//! **`CMAC_OWN_TABLE_CACHE`, on unless `0`.** A stage that cannot read the table's list as it
//! is (some entries need views of their own, or its program takes words without shifts) had a
//! list of its own written at every bind. Its place is kept and given again.
//!
//! What makes a kept list wrong, and where it is thrown away:
//!
//! | What changes | Where it shows |
//! |---|---|
//! | the table's own words | they never change where they lie: a list with another word is put at a new place (`State::stand`, `Built::retake`), and the place is compared |
//! | a record behind an entry that has a view of its own, the word staying the same (another size at the same address) | the record's 32 bytes are compared, with the entry's class |
//! | which entries the stage reads or takes as slots | the list of those entries is compared |
//! | a view's memory must be made readable again; the part of the title's list, the host list, the live serial | [`super::ByteViewStamp`], as for the views' slots |
//! | the scratch memory and the single slots go back (reset, the list ran) | [`OwnTables::clear`] in `State::clear` and `State::tables_done` |
//!
//! A list is kept only if each of its own views is one `State::view_entry` keeps under the same
//! stamp: its memory was steady, so a bind that finds the list again owes nothing.
//!
//! Stricter than More Better, which compares neither the records nor the counts.

use std::sync::OnceLock;

use cmac_shader::ResourceType;

use super::{Built, ByteViewStamp, Reads, State, record_bytes_at, strip_table_word_shift};

fn stage_elide() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_STAGE_ELIDE", "a standing table is placed as it is where the stage reads nothing owed in it")
}

fn own_table_cache() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::lmbsmall::on(&ON, "CMAC_OWN_TABLE_CACHE", "a stage's own list of a table is found again within the command list")
}

/// Whether no entry of `built` that the stage reads (`reads`) owes work.
#[inline]
pub(super) fn owes_nothing(built: &Built, reads: &Reads) -> bool {
    built.owed == 0
        || (stage_elide()
            && !owing_read(&built.owing, reads.bits)
            && !reads.picks.iter().any(|&k| built.owes(k)))
}

fn owing_read(owing: &[u64], reads: &[u64]) -> bool {
    owing.iter().zip(reads).any(|(owing, reads)| owing & reads != 0)
}

/// Whether the entries named by their bytes' place are looked at one by one for this stage
/// (`super::reads_a_slot_by_bytes`).
#[inline]
pub(super) fn looks_at_bytes() -> bool {
    super::standing_fast_bytes() || stage_elide()
}

/// The lists kept, each at the one place its key falls on.
const SLOTS: usize = 64;

/// A stage's own list to look for or to keep.
#[derive(Clone, Copy)]
pub(super) struct Key {
    stamp: ByteViewStamp,
    heap: usize,
    /// The table's list it is made from: where that lies.
    chunk: usize,
    offset: u64,
    /// The stage takes words without shifts.
    plain: bool,
    /// The stage's plan, only to choose a place in the store.
    plan: usize,
    /// The title address of the table.
    table: u64,
}

impl Key {
    fn same(&self, other: &Key) -> bool {
        self.stamp == other.stamp
            && self.heap == other.heap
            && self.chunk == other.chunk
            && self.offset == other.offset
            && self.plain == other.plain
    }

    fn place(&self) -> usize {
        let h = (self.offset ^ (self.plan as u64 >> 4) ^ (self.chunk as u64).rotate_left(23)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        (h >> 56) as usize % SLOTS
    }
}

/// An entry with a view of its own: its index, class and record.
type Viewed = (u32, u8, [u64; 4]);

struct Kept {
    key: Option<Key>,
    viewed: Vec<Viewed>,
    chunk: usize,
    offset: u64,
    /// The list's words as they lie there: what is bound by a word of the list, not through it (a
    /// promoted view, an inline one, a replacement's), reads them here, never the table's own.
    words: Vec<u32>,
}

/// The own lists of a command list's stages.
#[derive(Default)]
pub(super) struct OwnTables {
    /// Empty until the first is kept.
    slots: Vec<Kept>,
    any: bool,
}

impl OwnTables {
    pub(super) fn clear(&mut self) {
        if std::mem::take(&mut self.any) {
            self.slots.iter_mut().for_each(|s| s.key = None);
        }
    }

    /// Its place in the store, where it lies and how long it is.
    fn find(&self, key: &Key, viewed: impl ExactSizeIterator<Item = Viewed>) -> Option<(usize, usize, u64, usize)> {
        let n = key.place();
        let s = self.slots.get(n)?;
        let same = s.key.as_ref().is_some_and(|k| k.same(key)) && s.viewed.len() == viewed.len() && s.viewed.iter().copied().eq(viewed);
        same.then_some((n, s.chunk, s.offset, s.words.len()))
    }

    /// The words of the list kept at place `n` ([`Self::find`]).
    pub(super) fn words(&self, n: usize) -> &[u32] {
        self.slots.get(n).map_or(&[], |s| &s.words)
    }

    fn keep(&mut self, key: Key, viewed: impl Iterator<Item = Viewed>, words: &[u32], (chunk, offset): (usize, u64)) {
        if self.slots.is_empty() {
            self.slots.resize_with(SLOTS, || Kept { key: None, viewed: Vec::new(), chunk: 0, offset: 0, words: Vec::new() });
        }
        let s = &mut self.slots[key.place()];
        s.viewed.clear();
        s.viewed.extend(viewed);
        s.words.clear();
        s.words.extend_from_slice(words);
        (s.key, s.chunk, s.offset) = (Some(key), chunk, offset);
        self.any = true;
    }
}

/// The class `State::view_entry` keeps an entry's slot under.
fn class(kind: ResourceType) -> u8 {
    match kind {
        ResourceType::Srv => 0,
        ResourceType::Uav => 1,
        ResourceType::Cbv => 2,
        _ => 3,
    }
}

impl State {
    /// The key of a stage's own list made from the table's list at (`chunk`, `offset`), or none
    /// where such a list is not kept: `alone` says that the stage reads this one table, that
    /// nothing but views of its own and stripped shifts tells its list from the table's.
    pub(super) fn own_table_key(
        &self,
        stamp: ByteViewStamp,
        heap: usize,
        (chunk, offset): (usize, u64),
        (plain, plan, table): (bool, usize, u64),
        alone: bool,
    ) -> Option<Key> {
        // (Not in a diagnostics build: its checks read a table's words where they lie.)
        (alone && !cfg!(feature = "diagnostics") && own_table_cache())
            .then_some(Key { stamp, heap, chunk, offset, plain, plan, table })
    }

    fn own_viewed<'a>(&'a self, key: &Key, viewed: &'a [(u32, ResourceType)]) -> impl ExactSizeIterator<Item = Viewed> + 'a {
        let table = key.table;
        viewed.iter().map(move |&(k, kind)| (k, class(kind), record_bytes_at(self.stand_snap.at(k, table + u64::from(k) * 32))))
    }

    /// Where the stage's own list of `key` with the views `viewed` lies: its place in the store
    /// ([`OwnTables::words`]), chunk, offset, words.
    pub(super) fn own_table_kept(&self, key: &Key, viewed: &[(u32, ResourceType)]) -> Option<(usize, usize, u64, usize)> {
        self.own_tables.find(key, self.own_viewed(key, viewed))
    }

    /// The stage's own list `words` of `key` was put at `at`: kept if each of its own views is
    /// one [`State::view_entry`] keeps, and is the one in `words`.
    pub(super) fn own_table_made(&mut self, key: Key, viewed: &[(u32, ResourceType)], words: &[u32], at: (usize, u64)) {
        let records: Vec<Viewed> = self.own_viewed(&key, viewed).collect();
        let steady = records.iter().all(|&(k, class, record)| {
            self.byte_views.get(&(key.heap, record, class)).is_some_and(|&(word, made)| {
                let word = if key.plain { strip_table_word_shift(word) } else { word };
                made == key.stamp && words.get(k as usize) == Some(&word)
            })
        });
        if steady {
            self.own_tables.keep(key, records.into_iter(), words, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Counts;
    use super::*;

    fn key() -> Key {
        Key {
            stamp: ByteViewStamp { part: 1, list: 2, live: 3, counts: Counts::default() },
            heap: 4,
            chunk: 5,
            offset: 64,
            plain: false,
            plan: 0x1000,
            table: 0x10_0000,
        }
    }

    #[test]
    fn only_what_the_stage_reads_counts_as_owed() {
        assert!(owing_read(&[0b100], &[0b110]));
        assert!(!owing_read(&[0b100], &[0b011]));
        assert!(!owing_read(&[0, 1], &[u64::MAX]));
        assert!(!owing_read(&[], &[u64::MAX]));
    }

    #[test]
    fn a_kept_list_is_found_only_as_it_was_made() {
        let view: Viewed = (3, 0, [1, 2, 3, 4]);
        let mut tables = OwnTables::default();
        assert_eq!(tables.find(&key(), [view].into_iter()), None);
        let words: Vec<u32> = (0..12).collect();
        tables.keep(key(), [view].into_iter(), &words, (9, 256));
        let n = key().place();
        assert_eq!(tables.find(&key(), [view].into_iter()), Some((n, 9, 256, 12)));
        assert_eq!(tables.words(n), words, "its own words, not the table's");
        // Another record at the entry, another class, other entries.
        assert_eq!(tables.find(&key(), [(3, 0, [1, 2, 3, 5])].into_iter()), None);
        assert_eq!(tables.find(&key(), [(3, 1, [1, 2, 3, 4])].into_iter()), None);
        assert_eq!(tables.find(&key(), std::iter::empty()), None);
        // Another place of the table's list, another state of the list, another heap, plain words.
        for other in [
            Key { offset: 128, ..key() },
            Key { chunk: 6, ..key() },
            Key { heap: 8, ..key() },
            Key { plain: true, ..key() },
            Key { stamp: ByteViewStamp { list: 7, ..key().stamp }, ..key() },
            Key { stamp: ByteViewStamp { live: 7, ..key().stamp }, ..key() },
            Key { stamp: ByteViewStamp { part: 7, ..key().stamp }, ..key() },
        ] {
            assert_eq!(tables.find(&other, [view].into_iter()), None);
        }
        tables.clear();
        assert_eq!(tables.find(&key(), [view].into_iter()), None);
    }
}
