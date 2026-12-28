//! 2026-12-22. A stage's promoted views bound again by what their records say
//! (`CMAC_PROMOTED_CONTENT_REPLAY`, on unless `0`/`off`/`false`), and the records of a bind read
//! once for the lists and the root views (`CMAC_BIND_UNIFIED`, on unless `0`/`off`/`false`).
//!
//! The title fills a table anew for nearly every draw, mostly with the records the draw before
//! had. A stage whose promoted views name the very records of an earlier bind of the list is
//! given the root arguments that bind found, with no view decoded and no address looked up.
//!
//! What a replay stands on, and what ends it. An answer here is never the only one of its
//! kind: it repeats what [`super::promoted::Kept`] would answer now, so it goes when that goes.
//!
//! - **The question is the same.** Every use of the stage (its table, entry, root parameter, the
//!   end of its reads, its place in the shifts) and the words of every record are compared
//!   whole, not by a hash or a pipeline's address. Another table, a record written anew, a slot
//!   of the title's heap used again for another view: other words, not found.
//! - **The words mean the same.** Kept only where every record holds its view whole
//!   (`crate::descriptor::holds_its_view`: a constant view, a view of placed memory, no view).
//!   A record that names an entry of the views' table or a mip handle could name another view,
//!   or none, under the same words once its resource is released: such a stage is never kept.
//! - **The bytes are where they were.** Kept only where every view that reads bytes was answered
//!   from `Kept` or put into it by that bind. `Kept` is emptied, all of it or the answers a
//!   change meets, when a host copy is made, replaced or let go (a texture streamed in, a buffer
//!   made again: `crate::descriptor::stage::seq`), when the list or its refreshes are others,
//!   when the frame is another, and after a bind that may write buffers on the card. Each time
//!   anything leaves it its count (`Kept::stands`) moves, and every replay of before is void.
//!   Bytes read or copied on the card in the list's order, a buffer object's copy (asked at
//!   every use) and bytes that could not be had are in no `Kept`, so their stage is not kept.
//! - **The root arguments.** They are set through `Sent` as at any bind, which knows what the
//!   list has.
//!
//! With `CMAC_BIND_UNIFIED` the records of a transient table are those its list was built from
//! at this very bind ([`super::Built`]), not read again from title memory: the lists and the root
//! views of one draw then name one and the same table. Only where that list stands for the fill
//! now bound (`State::set_table_noted` takes `made` away at every fill), in this part of the
//! title's list, this host list and this live serial; any other table is read where it lies, a
//! persistent one under the hold that keeps the title's rewrite out.
//!
//! From vodka 0.9.0 (skuza-oss/vodka, GPL-3.0-or-later): `PromotedContentEntry` with
//! `LARP_PROMOTED_CONTENT_REPLAY` (3d1091f), and `ResolveOnce` with `LARP_BIND_UNIFIED` (e3f5a2c), in
//! `larp-gpu`'s `draw.rs`. Vodka keeps its replays beside a cache by the tables' addresses, which
//! CMAC has not.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::promoted::PROMOTED_ROWS_WORDS;
use super::{Arg, Built, State, default_on};
use crate::host::HostList;

/// A stage's promoted constant view (`pipeline::host::Stage::promoted_cbvs`).
pub(super) type CbvUse = (u8, u32, u32, u8, u32);
/// A stage's raw root view (`pipeline::host::Stage::promoted_srvs`).
pub(super) type SrvUse = (u8, u32, u32, u32, u8);
/// The words of a record a view is named by (`crate::descriptor::view_of`).
pub(super) type Named = [u32; 3];

/// Replays kept of either kind, one a place (vodka's `PROMOTED_CONTENT_SETS`).
const PLACES: usize = 16;

pub(super) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = default_on("CMAC_PROMOTED_CONTENT_REPLAY");
        tracing::info!(on, "promoted bindings: a stage's views are bound again by their records (CMAC_PROMOTED_CONTENT_REPLAY)");
        on
    })
}

/// Whether a transient table's records are taken from its list ([`Built::named_at`]).
pub(super) fn unified() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = default_on("CMAC_BIND_UNIFIED");
        tracing::info!(on, "promoted bindings: a bind reads a table's records once (CMAC_BIND_UNIFIED)");
        on
    })
}

/// What one bind of a stage's promoted views of a kind found.
#[derive(Default)]
struct Bound<U> {
    /// `Kept::stands` at that bind; 0: nothing here.
    stands: u64,
    compute: bool,
    uses: Vec<U>,
    records: Vec<Named>,
    /// Root parameter and address, in the order they are set.
    args: Vec<(u32, u64)>,
    /// The stage's rows words, or its shifts in the first.
    words: [u32; PROMOTED_ROWS_WORDS],
    /// Of its views: at bytes, null, another kind of view.
    tally: [u64; 3],
}

#[derive(Default)]
struct Bounds<U>(Option<Box<[Bound<U>]>>);

impl<U: Copy + Default + PartialEq> Bounds<U> {
    /// The one place a stage with these records may be at.
    fn place(uses: &[U], records: &[Named]) -> usize {
        const _: () = assert!(PLACES.is_power_of_two());
        let mut h = uses.as_ptr() as u64;
        for r in records {
            h = (h ^ u64::from(r[1]) ^ u64::from(r[2]) << 32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            h ^= h >> 29;
        }
        (h >> (64 - PLACES.trailing_zeros())) as usize
    }

    fn find(&self, stands: u64, compute: bool, uses: &[U], records: &[Named]) -> Option<&Bound<U>> {
        let at = &self.0.as_ref()?[Self::place(uses, records)];
        (at.stands == stands && at.compute == compute && at.records == records && at.uses == uses).then_some(at)
    }

    fn keep(&mut self, of: Bound<U>, uses: &[U], records: &[Named], args: &mut Vec<(u32, u64)>) {
        let places = self.0.get_or_insert_with(|| (0..PLACES).map(|_| Bound::default()).collect());
        let at = &mut places[Self::place(uses, records)];
        (at.stands, at.compute, at.words, at.tally) = (of.stands, of.compute, of.words, of.tally);
        at.uses.clear();
        at.uses.extend_from_slice(uses);
        at.records.clear();
        at.records.extend_from_slice(records);
        // (Its own vector goes back for the next bind.)
        std::mem::swap(&mut at.args, args);
    }
}

/// A state's replays. They hold nothing of the host's, and are void once `Kept` is cleared.
#[derive(Default)]
pub(super) struct Replay {
    cbvs: Bounds<CbvUse>,
    srvs: Bounds<SrvUse>,
    /// The records of the bind under way, and the arguments it set.
    pub(super) records: Vec<Named>,
    pub(super) args: Vec<(u32, u64)>,
    /// Stages asked for and found, until they are told.
    asked: u64,
    found: u64,
}

/// Stages with promoted views bound since the start, and those bound by a replay.
static REPLAYED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The stages a state counts before it adds them to the run's.
const TOLD_EVERY: u64 = 1 << 12;

impl Replay {
    fn count(&mut self, found: bool) {
        self.asked += 1;
        self.found += u64::from(found);
        if self.asked < TOLD_EVERY {
            return;
        }
        let (asked, found) = (std::mem::take(&mut self.asked), std::mem::take(&mut self.found));
        let found = REPLAYED[1].fetch_add(found, Relaxed) + found;
        let before = REPLAYED[0].fetch_add(asked, Relaxed);
        let now = before + asked;
        if before == 0 || now.leading_zeros() != before.leading_zeros() {
            tracing::info!(stages = now, replayed = found, "promoted bindings: stages bound again by their records so far");
        }
    }
}

impl Built {
    /// The words of the record this list was built from at slot `k` of its table, for an entry
    /// the layout names and no unordered view (whose memory a stage of the draw may write); none
    /// for any other, which is read where it lies.
    pub(super) fn named_at(&self, k: u32) -> Option<Named> {
        let i = usize::from(*self.at.get(k as usize)?).checked_sub(1)?;
        let entry = *self.entries.get(i)?;
        if entry & crate::tablefill::INDEX != k || entry >> crate::tablefill::CLASS_SHIFT & 3 == crate::tablefill::UAV {
            return None;
        }
        // (Made from what the filling thread told, `State::stand_told`: the line has the words.)
        if self.from_told {
            let line = self.told.get(i).filter(|l| l.kind() != crate::tabletold::Line::RECORD)?;
            let [tag, _, _, _] = crate::descriptor::record_of(line.i, line.generation);
            return Some([tag as u32, line.i, line.generation]);
        }
        let record = (*self.records.get(i)?)?;
        Some([record[0] as u32, (record[0] >> 32) as u32, record[1] as u32])
    }
}

impl State {
    /// Binds a stage's promoted constant views as the bind that is kept for these records did,
    /// if one is: the stage's rows words. (`Kept::scope` has been asked for this bind.)
    pub(super) fn replay_cbvs(
        &mut self,
        list: &HostList,
        compute: bool,
        uses: &[CbvUse],
        records: &[Named],
    ) -> Option<[u32; PROMOTED_ROWS_WORDS]> {
        if !enabled() {
            return None;
        }
        let bound = self.replay.cbvs.find(self.promoted_kept.stands(), compute, uses, records);
        let words = bound.map(|bound| {
            for &(param, gpu) in &bound.args {
                // SAFETY: an open list with the pipeline's root signature set; the address is one
                // `Kept` answers now (the module's notes) or the buffer of zeros.
                unsafe { self.sent.set(list, compute, param, Arg::Cbv, gpu) };
            }
            self.promoted_kept.replayed_cbvs(bound.tally);
            bound.words
        });
        self.replay.count(words.is_some());
        words
    }

    /// [`State::replay_cbvs`] of a stage's raw root views: its shifts.
    pub(super) fn replay_srvs(&mut self, list: &HostList, compute: bool, uses: &[SrvUse], records: &[Named]) -> Option<u32> {
        if !enabled() {
            return None;
        }
        let bound = self.replay.srvs.find(self.promoted_kept.stands(), compute, uses, records);
        let shifts = bound.map(|bound| {
            for &(param, gpu) in &bound.args {
                // SAFETY: as in `replay_cbvs`.
                unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) };
            }
            self.promoted_kept.replayed_srvs(bound.tally);
            bound.words[0]
        });
        self.replay.count(shifts.is_some());
        shifts
    }

    /// The bind just made of a stage's constant views, kept if every view's answer stands with
    /// `Kept` and every record holds its view whole.
    pub(super) fn keep_cbvs(
        &mut self,
        compute: bool,
        uses: &[CbvUse],
        records: &[Named],
        words: [u32; PROMOTED_ROWS_WORDS],
        tally: [u64; 3],
    ) {
        if enabled() && self.promoted_kept.sure == uses.len() && self.replay.args.len() == uses.len() && lasting(records) {
            let of = Bound { stands: self.promoted_kept.stands(), compute, words, tally, ..Bound::default() };
            self.replay.cbvs.keep(of, uses, records, &mut self.replay.args);
        }
    }

    /// [`State::keep_cbvs`] of a stage's raw root views.
    pub(super) fn keep_srvs(&mut self, compute: bool, uses: &[SrvUse], records: &[Named], shifts: u32, tally: [u64; 3]) {
        if enabled() && self.promoted_kept.sure == uses.len() && self.replay.args.len() == uses.len() && lasting(records) {
            let mut words = [0; PROMOTED_ROWS_WORDS];
            words[0] = shifts;
            let of = Bound { stands: self.promoted_kept.stands(), compute, words, tally, ..Bound::default() };
            self.replay.srvs.keep(of, uses, records, &mut self.replay.args);
        }
    }
}

/// Whether each record says for good what view it names.
fn lasting(records: &[Named]) -> bool {
    records.iter().all(|&r| crate::descriptor::holds_its_view(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound(stands: u64) -> Bound<CbvUse> {
        Bound { stands, tally: [1, 0, 0], ..Bound::default() }
    }

    /// A replay is found only for the same uses, the same words and the same count of what left
    /// `Kept`: a record written anew (a heap slot used again, another buffer) and any answer
    /// dropped (a texture streamed in, a buffer made again, a write on the card) both end it.
    #[test]
    fn a_replay_ends_with_the_records_or_with_what_kept_dropped() {
        let mut kept = Bounds::<CbvUse>::default();
        let uses: Vec<CbvUse> = vec![(1, 4, 9, 0xFF, 0)];
        let records = [[7, 0x1000, 1 << 30]];
        kept.keep(bound(3), &uses, &records, &mut vec![(9, 0x5000)]);
        assert_eq!(kept.find(3, false, &uses, &records).map(|b| b.args.clone()), Some(vec![(9, 0x5000)]));
        assert!(kept.find(4, false, &uses, &records).is_none(), "something left `Kept`");
        assert!(kept.find(3, true, &uses, &records).is_none(), "another bind point");
        assert!(kept.find(3, false, &uses, &[[7, 0x2000, 1 << 30]]).is_none(), "a record written anew");
        let other: Vec<CbvUse> = vec![(1, 5, 9, 0xFF, 0)];
        assert!(kept.find(3, false, &other, &records).is_none(), "another entry");
        assert!(Bounds::<CbvUse>::default().find(0, false, &[], &[]).is_none());
    }

    /// A list answers for a record only where its layout names the slot and it is no unordered
    /// view.
    #[test]
    fn a_list_gives_the_record_of_an_entry_it_names() {
        use crate::tablefill::{CLASS_SHIFT, SRV, UAV};
        let record = [0x1111_2222_3333_4444, 0x5555_6666_7777_8888, 0, 0];
        let built = Built {
            entries: vec![2 | SRV << CLASS_SHIFT, 3 | UAV << CLASS_SHIFT, 5 | SRV << CLASS_SHIFT],
            at: vec![0, 0, 1, 2, 0, 3],
            records: vec![Some(record), Some(record), None],
            ..Built::default()
        };
        assert_eq!(built.named_at(2), Some([0x3333_4444, 0x1111_2222, 0x7777_8888]));
        assert_eq!(built.named_at(3), None, "an unordered view");
        assert_eq!(built.named_at(5), None, "past the heap's end");
        assert_eq!(built.named_at(0), None, "not named");
        assert_eq!(built.named_at(9), None, "past the table");
    }
}
