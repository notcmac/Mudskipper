//! 2026-12-17. Promoted bindings at a bind (`CMAC_PROMOTE_BINDINGS`, off unless set): a
//! stage translated with them reads a table's constant view through a root constant buffer
//! view of our own (`b128` on, `cmac_shader::emit::Promoted`), not through the table's list
//! and a raw view. Here each such root view is pointed at the bytes the table's entry names
//! for this draw or dispatch: the same bytes, from the same sources and in the same order
//! against the list's other work, as the unpromoted read has ([`super::table_constants`]),
//! but for the heap view, which a root view cannot stand in: memory fed on the card is bound
//! where it lies when it is on 256 bytes with the view's room, and is copied into the list's
//! scratch memory when it is not.
//!
//! 2026-12-18. A list keeps where each range of bytes was bound ([`Kept`]): a later view of
//! the same bytes in the list is pointed there with nothing asked and nothing copied again.

use super::replay::{CbvUse, Named, SrvUse};
use super::{Arg, Constants, PACKED_SLOT_MASK, Root, Source, State, entries_in, table_constants};
use crate::askwhy::{Ask, Who};
use crate::descriptor::View;
use crate::host::HostList;
use crate::tablefill::Described;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

/// The rows words a stage may have (`cmac_shader::emit::USER_PROMOTED_ROWS`): eight views
/// each, and a stage's share of the root signature holds no more than 32 constant views.
pub(crate) const PROMOTED_ROWS_WORDS: usize = 4;


/// What a table's record holds where a stage has a promoted constant view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// No record, or a constant view of no bytes.
    Null,
    /// Another kind of view.
    Other,
    /// A constant view of these bytes: title address, size.
    Constants(u64, u32),
}

impl Read {
    fn of(record: Named) -> Self {
        match crate::descriptor::view_of(record) {
            Some(View::Constant(address, size)) if address != 0 && size != 0 => Self::Constants(address, size),
            Some(View::Constant(..)) | None => Self::Null,
            Some(_) => Self::Other,
        }
    }
}

/// The view a record's words name for a raw root view: none for no record and a view of nothing.
fn viewed(record: Named) -> Option<View> {
    crate::descriptor::view_of(record).filter(|v| !crate::descriptor::stage::of_nothing(v))
}

/// What a promoted constant view was pointed at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// The view's bytes: the root view at this host GPU address, on 256 bytes, and the bytes
    /// this many rows of 16 bytes past it (0 unless the stage's code adds them,
    /// `CMAC_PROMOTE_CBV_ROWS`).
    At(u64, u32),
    /// Nothing to read: no table at the root parameter, an entry past the heap, no record, or
    /// a constant view of no bytes. Zeros, as the console's view of no bytes reads.
    Null,
    /// The entry's record is another kind of view: zeros (the unpromoted read has that view's
    /// slot read as a raw view of constants; no title program is known to do so).
    Other,
    /// The bytes could not be had (no scratch memory, a refused piece): zeros, where the
    /// unpromoted read has the null view.
    Missed,
}

/// Binds counted by [`Bound`], in its order; then, of those bound at their bytes
/// (2026-12-18): the ones a list had kept, the ones bound in the fed heap where they lie,
/// the ones copied into the list's scratch memory and the bytes of those copies. (What is
/// left of the first count was read on the card, or in a piece's system copy.)
static BOUND: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
const COUNTS: usize = 14;
const KEPT: usize = 4;
const IN_PLACE: usize = 5;
const FILLED: usize = 6;
const FILLED_BYTES: usize = 7;
/// (Bound in the fed heap below their bytes, the rows added by the code.)
const BELOW: usize = 8;
/// 2026-12-18. Kept answers dropped: after a bind that may write buffers on the card; because
/// the list, its refreshes or the frame are others; because host copies changed.
const DROP_WRITE: usize = 9;
const DROP_SCOPE: usize = 10;
const DROP_CHANGE: usize = 11;
/// 2026-12-22. Of those bound at their bytes: the views shorter than their stage's reads at
/// fixed offsets, bound in a copy with zeros after their bytes ([`State::padded_cbv`]; one a
/// list had kept counts there), and of those the copies made on the card.
const PADDED: usize = 12;
const PADDED_CARD: usize = 13;
/// The binds after which the counts are said again (a power of two).
const SAID_EVERY: u64 = 1 << 24;
/// The binds a state counts before it adds them to the run's while its list goes on (2026-12-18:
/// they were added whenever any host copy had changed between two binds, which is nearly every
/// bind: a dozen counters shared by the recording threads moved each time).
const TOLD_EVERY: u64 = 1 << 12;
/// The changes of host copies between two binds past which every kept answer is dropped
/// without a look at what changed ([`keep_past_changes`]).
const CHANGES_MOST: usize = 32;

/// 2026-12-18. `CMAC_PROMOTE_KEEP_PAST_CHANGES` (off unless `1`): when host copies changed
/// between two binds of a list (`crate::descriptor::stage::seq` moved: some 15,000 times a
/// frame, a texture placed, a buffer registered or let go), only the kept answers whose bytes
/// meet a changed span are dropped (`crate::descriptor::stage::changes_in`), not all of them. An
/// answer says where the bytes of one range of title memory read; which host copy answers for
/// a range changes only by a change told for addresses that meet it. No translation and no
/// key changes with it.
fn keep_past_changes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_PROMOTE_KEEP_PAST_CHANGES").is_ok_and(|s| s.trim() == "1");
        if on {
            tracing::info!("promoted bindings: kept answers outlive changes of host copies that do not meet their bytes (CMAC_PROMOTE_KEEP_PAST_CHANGES)");
        }
        on
    })
}

/// 2026-12-18. `CMAC_PROMOTE_KEEP_PAST_WRITES` (off unless `1`): the kept answers that say
/// where bytes of the fed heap lie in its card buffer ([`Kept::lying`]) are not dropped after
/// a bind that may write buffers on the card. On the rig a third to a quarter of all binds of
/// promoted constant views were answers dropped that way and found again, nine in ten of them
/// bytes of the fed heap. Such an answer is an address that is the same for the run: the fed
/// heap's copy and its card buffer are made once and never let go (`crate::heapfeed`), what
/// shaders write of it stays in that buffer (`Shadow::writes_stay`), and the card reads the
/// bytes there at its draw, in the list's order, whatever was written before. All that a
/// look-up again does is ask the list to hold the copy, which the list does until it is reset.
/// The answers copied into the list's scratch memory are dropped as before. No translation and
/// no key changes with it.
fn keep_past_writes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_PROMOTE_KEEP_PAST_WRITES").is_ok_and(|s| s.trim() == "1");
        if on {
            tracing::info!("promoted bindings: kept answers in the fed heap outlive binds that may write buffers (CMAC_PROMOTE_KEEP_PAST_WRITES)");
        }
        on
    })
}

/// 2026-12-18. `CMAC_PROMOTE_TIMES` (off unless `1`): one bind in [`times::EVERY`] on each
/// recording thread is timed, whole and by its parts for the promoted bindings, and the
/// averages are said every [`times::SAID_EVERY`] timed binds: what a bind costs the processor,
/// and what of it a memo of a stage's promoted arguments could save. Nothing is bound
/// differently.
pub(super) mod times {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Instant;

    /// A bind, from its pipeline to its last root argument.
    pub(in super::super) const WHOLE: usize = 0;
    /// A stage's lists of its tables' views (`State::table_lists`), promoted or not.
    pub(in super::super) const LISTS: usize = 1;
    /// A stage's views bound as tables of one view.
    pub(in super::super) const TABLES: usize = 2;
    /// A stage's promoted constant views.
    pub(in super::super) const CONSTANTS: usize = 3;
    /// A stage's bundle and its raw root views.
    pub(in super::super) const OTHERS: usize = 4;
    const PARTS: usize = 5;
    pub(super) const EVERY: u32 = 256;
    pub(super) const SAID_EVERY: u64 = 1 << 14;

    static NANOS: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];
    static TIMED: AtomicU64 = AtomicU64::new(0);
    thread_local! {
        static TURN: Cell<u32> = const { Cell::new(0) };
        static NOW: Cell<bool> = const { Cell::new(false) };
    }

    fn on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            let on = std::env::var("CMAC_PROMOTE_TIMES").is_ok_and(|s| s.trim() == "1");
            if on {
                tracing::info!("promoted bindings: one bind in {EVERY} is timed, whole and by its parts (CMAC_PROMOTE_TIMES)");
            }
            on
        })
    }

    /// A part of a bind being timed; its time is added when it is dropped.
    pub(in super::super) struct Timed(usize, Instant);

    impl Drop for Timed {
        fn drop(&mut self) {
            NANOS[self.0].fetch_add(self.1.elapsed().as_nanos() as u64, Relaxed);
            if self.0 == WHOLE {
                NOW.set(false);
                let timed = TIMED.fetch_add(1, Relaxed) + 1;
                if timed.is_multiple_of(SAID_EVERY) {
                    say();
                }
            }
        }
    }

    /// Says the averages of the binds timed since they were last said, in nanoseconds a
    /// bind (a part's time over the binds, whatever number of stages had that part).
    fn say() {
        let took: [u64; PARTS] = std::array::from_fn(|k| NANOS[k].swap(0, Relaxed) / SAID_EVERY);
        tracing::info!(
            whole = took[WHOLE],
            lists = took[LISTS],
            table_views = took[TABLES],
            constant_views = took[CONSTANTS],
            bundle_and_raw_views = took[OTHERS],
            "promoted bindings: nanoseconds a bind, of the last binds timed"
        );
    }

    /// A bind begins: timed if it is this thread's turn.
    #[inline]
    pub(in super::super) fn whole() -> Option<Timed> {
        if !on() {
            return None;
        }
        let turn = TURN.get().wrapping_add(1);
        TURN.set(turn);
        if !turn.is_multiple_of(EVERY) {
            return None;
        }
        NOW.set(true);
        Some(Timed(WHOLE, Instant::now()))
    }

    /// A part of the bind being bound begins: timed if the bind is.
    #[inline]
    pub(in super::super) fn part(part: usize) -> Option<Timed> {
        (on() && NOW.get()).then(|| Timed(part, Instant::now()))
    }
}

/// Whether the bytes of `range` (title address, size) meet one of the spans `changes`.
fn meets(range: (u64, u32), changes: &[(u64, u64)]) -> bool {
    let (start, end) = (range.0, range.0.saturating_add(u64::from(range.1)));
    changes.iter().any(|&(from, to)| start < to && from < end)
}

/// 2026-12-18. Where a list's promoted constant views read, by the bytes they name (title
/// address, size): a view of bytes the list bound before is pointed at the same place with
/// nothing asked again.
///
/// Kept are the two answers that hold for the list whatever it records next. Bytes of the
/// fed heap bound where they lie: the card reads them at its draw, and the list asked the
/// feed for them once (`Shadow::refresh`; asked again only once its refreshes were emptied).
/// And bytes copied into the list's scratch memory from title memory when the list is
/// submitted or closed: every such copy of one range in a list is made at the same moment,
/// so a second one would hold the same bytes. Not kept: what is read or copied on the card
/// in the list's order, and a piece's system copy read at the bind.
///
/// The answers stand while the list is the same one with its refreshes not emptied (a title
/// copy runs between: `HostList::refresh_key`), no change of the host copies was told
/// (`crate::descriptor::stage::seq`) and the frame is the same, as [`super::Memo`] and the
/// recorded input buffers stand; and, no further than a bind that may write buffers on the
/// card (a dispatch, a stage that stores), so that no answer is older than the last such
/// write. Emptied also when the list's tables are done or its state cleared.
///
/// The counts are the state's own until they are told (no counter shared between the
/// recording threads is touched at a bind).
#[derive(Default)]
pub(super) struct Kept {
    at: ((u64, u64), u64, u64),
    /// The bind before this one may write buffers on the card.
    wrote: bool,
    ranges: crate::host::FastMap<(u64, u32), u64>,
    /// 2026-12-18. With [`keep_past_writes`], the answers for bytes of the fed heap bound
    /// where they lie, which `ranges` holds without it: kept as those are but for the bind
    /// that may write buffers, which leaves them.
    lying: crate::host::FastMap<(u64, u32), u64>,
    counts: [u64; COUNTS],
    /// 2026-12-18. The state's binds of views as tables of one view, as [`TABLES`] counts
    /// them, until they are told with the rest: the run's counts were moved at every view of
    /// every bind by every recording thread, one line of memory passed between them all.
    tables: [u64; 3],
    /// 2026-12-18. Where the list's raw root views of tables' buffers read
    /// ([`State::bind_promoted_srvs`]), by the bytes they name (title address, the bytes of
    /// them the code reads): the host address of the first. Kept and dropped as `ranges` is;
    /// each stands for a refresh the list asked for those bytes, or its hold of a copy whose
    /// card buffer is the layer's. And the state's counts of such binds ([`RAWS`]).
    raws: crate::host::FastMap<(u64, u32), u64>,
    /// 2026-12-22. Where the list has the bytes of a raw root view that ends before the code's
    /// reads, with zeros after them (title address, the view's bytes there, the end of the
    /// reads): kept and dropped as `raws` is ([`State::short_srv`]).
    /// (2026-12-22: and the same of a promoted constant view that ends before its stage's
    /// reads at fixed offsets, where the copy is one filled from title memory:
    /// [`State::padded_cbv`]. Either copy is the view's bytes, then zeros, on 256 bytes.)
    padded: crate::host::FastMap<(u64, u32, u32), u64>,
    raw_counts: [u64; RAW_COUNTS],
    /// 2026-12-22. Moves each time an answer leaves any of the maps ([`Kept::stands`]).
    drops: u64,
    /// 2026-12-22. Of the bind of a stage's views under way: the views whose answer is in one of
    /// the maps now, or reads zeros whatever the maps hold. Only those may be bound again by
    /// their records ([`super::replay`]); a view that is not counted here ends its stage's.
    pub(super) sure: usize,
    /// 2026-12-28 (`CMAC_NATIVE_KEEP`, [`super::keep`]). Raw root views of a buffer object's copy: the
    /// answer holds until a write lock on an object opens, as that of a staged view of one does
    /// (`crate::draw`'s `Steady::Object`), and is dropped as those of `raws` are where a change meets
    /// its bytes. (No bind drops it: only the CPU writes such an object.) Looked at and filled only for
    /// a stage that asks for it (`open_kept`), under the locks opened by `opened`.
    objects: crate::host::FastMap<(u64, u32), u64>,
    opened: u64,
    pub(super) open_kept: bool,
}

impl Kept {
    /// 2026-12-22. A number that is the same only while no answer has left the maps (never 0):
    /// what a replay stands under.
    #[inline]
    pub(super) fn stands(&self) -> u64 {
        self.drops + 1
    }

    /// The answers kept, of every map.
    fn answers(&self) -> usize {
        self.ranges.len() + self.lying.len() + self.raws.len() + self.padded.len() + self.objects.len()
    }

    /// 2026-12-28. Before a bind that looks at the answers for buffer objects, `opened` write locks
    /// opened so far (`crate::bufobj::opened`): those of another count are over.
    pub(super) fn locks_opened(&mut self, opened: u64) {
        if std::mem::replace(&mut self.opened, opened) != opened && !self.objects.is_empty() {
            self.objects.clear();
            self.drops += 1;
        }
    }

    /// `CMAC_NATIVE_KEEP=check`: `gpu` is the list's copy of these constants.
    pub(super) fn has_a_copy(&self, address: u64, len: u32, gpu: u64) -> bool {
        self.ranges.get(&(address, len)) == Some(&gpu)
    }

    /// `CMAC_NATIVE_KEEP=check`: what the list has kept for these constants: where they lie, a copy of
    /// them, and copies with zeros after them.
    pub(super) fn kept_for(&self, address: u64, len: u32) -> (Option<u64>, Option<u64>, Vec<(u32, u64)>) {
        let range = (address, len);
        let padded = self.padded.iter().filter(|(k, _)| (k.0, k.1) == range).map(|(k, &gpu)| (k.2, gpu));
        (self.lying.get(&range).copied(), self.ranges.get(&range).copied(), padded.collect())
    }

    /// 2026-12-22. A stage's constant views were bound by a replay: `[at bytes, null, other]`.
    pub(super) fn replayed_cbvs(&mut self, [at, null, other]: [u64; 3]) {
        self.counts[0] += at;
        self.counts[KEPT] += at;
        self.counts[1] += null;
        self.counts[2] += other;
    }

    /// The same of raw root views.
    pub(super) fn replayed_srvs(&mut self, [at, null, other]: [u64; 3]) {
        self.raw_counts[RAW_ALL] += at + null + other;
        self.raw_counts[RAW_AT] += at;
        self.raw_counts[RAW_KEPT] += at;
        self.raw_counts[RAW_NULL] += null;
        self.raw_counts[RAW_OTHER] += other;
    }

    /// [`State::cbv_where_it_lies`] with the list's read of the bytes left for the caller to note.
    #[inline]
    pub(super) fn cbv_place(&mut self, address: u64, len: u64, rows: bool) -> Option<(u64, u32)> {
        let fed = crate::heapfeed::copy_holding(address, len).filter(|copy| copy.fed())?;
        let offset = fed.offset_in(address)?;
        let gpu = fed.gpu(address);
        let past = gpu % 256;
        let in_place = past == 0 && offset.is_multiple_of(256);
        if !(in_place || (rows && below_fits(past, offset, len)))
            || fed.room(address) + past < (past + len).next_multiple_of(256)
        {
            return None;
        }
        self.counts[if in_place { IN_PLACE } else { BELOW }] += 1;
        Some((gpu - past, (past / 16) as u32))
    }

    /// A draw or dispatch is being bound; `writes`: it may write buffers on the card.
    #[inline]
    pub(super) fn bind(&mut self, writes: bool) {
        if std::mem::replace(&mut self.wrote, writes) {
            let had = self.answers();
            self.counts[DROP_WRITE] += self.ranges.len() as u64;
            self.ranges.clear();
            self.raws.clear();
            self.padded.clear();
            self.drops += u64::from(self.answers() != had);
        }
    }

    /// Empties it where what its answers stand under moved, before a stage's views are
    /// looked up.
    pub(super) fn scope(&mut self, list: &HostList) {
        // Before the finds: a change they do not see moves the count after.
        let at = (list.refresh_key(), crate::descriptor::stage::seq(), crate::frame::current());
        if self.at != at {
            let before = std::mem::replace(&mut self.at, at);
            self.moved(before.0 == at.0 && before.2 == at.2, before.1, at.1);
        }
    }

    /// What the answers stand under moved: they are dropped. `same_list`: only host copies
    /// changed, between the counts `from` and `to`; then, with [`keep_past_changes`], only
    /// the answers whose bytes meet a change are (2026-12-18).
    fn moved(&mut self, same_list: bool, from: u64, to: u64) {
        let all = self.answers();
        let had = self.ranges.len() + self.lying.len();
        let changes = if same_list && all != 0 && keep_past_changes() {
            crate::descriptor::stage::changes_in(from, to).filter(|c| c.len() <= CHANGES_MOST)
        } else {
            None
        };
        match changes {
            Some(changes) => {
                self.ranges.retain(|&range, _| !meets(range, &changes));
                self.lying.retain(|&range, _| !meets(range, &changes));
                self.raws.retain(|&range, _| !meets(range, &changes));
                self.objects.retain(|&range, _| !meets(range, &changes));
                self.padded.retain(|&(at, len, _), _| !meets((at, len), &changes));
            }
            None => {
                self.ranges.clear();
                self.lying.clear();
                self.raws.clear();
                self.objects.clear();
                self.padded.clear();
            }
        }
        self.drops += u64::from(self.answers() != all);
        self.counts[if same_list { DROP_CHANGE } else { DROP_SCOPE }] += (had - self.ranges.len() - self.lying.len()) as u64;
        // (The counts are told when the list or the frame is another, and now and then.)
        if !same_list || self.counts[0] >= TOLD_EVERY {
            self.tell();
        }
    }

    /// Forgets every answer (the list's tables are done, the state is cleared).
    pub(super) fn clear(&mut self) {
        self.at = Default::default();
        self.wrote = false;
        self.drops += 1;
        self.ranges.clear();
        self.lying.clear();
        self.raws.clear();
        self.objects.clear();
        self.padded.clear();
        self.tell();
    }

    /// Adds the state's counts to the run's, and says the run's each [`SAID_EVERY`] binds.
    fn tell(&mut self) {
        if self.tables != [0; 3] {
            tell_tables(std::mem::take(&mut self.tables));
        }
        if self.raw_counts[RAW_ALL] != 0 {
            tell_raws(std::mem::take(&mut self.raw_counts));
        }
        if self.counts[0] == 0 && self.counts[1..4] == [0; 3] {
            return;
        }
        let before = BOUND[0].fetch_add(self.counts[0], Relaxed);
        for k in 1..COUNTS {
            BOUND[k].fetch_add(self.counts[k], Relaxed);
        }
        let now = before + self.counts[0];
        self.counts = [0; COUNTS];
        if before / SAID_EVERY != now / SAID_EVERY {
            let n = |k: usize| BOUND[k].load(Relaxed);
            tracing::info!(
                bound = now,
                null = n(1),
                other_views = n(2),
                missed = n(3),
                kept = n(KEPT),
                in_place = n(IN_PLACE),
                below = n(BELOW),
                copied = n(FILLED),
                copied_bytes = n(FILLED_BYTES),
                dropped_after_write = n(DROP_WRITE),
                dropped_other_list = n(DROP_SCOPE),
                dropped_by_change = n(DROP_CHANGE),
                zeros_after = n(PADDED),
                zeros_after_on_card = n(PADDED_CARD),
                "promoted bindings: constant views bound as root views so far"
            );
        }
    }
}

/// 2026-12-18. Binds of views as tables of one view ([`State::bind_promoted_tables`]): at a
/// view's slot, at the null slot the list has for the entry, and at the null slot because the
/// list gave no slot for it.
static TABLES: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Adds a state's counts of such binds to the run's, and says the run's each time the binds
/// pass a doubling from 2^16 on. (2026-12-18: a state's counts together, [`Kept::tables`],
/// where each view of each bind moved the run's.)
fn tell_tables(counts: [u64; 3]) {
    let before = TABLES[0].fetch_add(counts[0], Relaxed);
    TABLES[1].fetch_add(counts[1], Relaxed);
    TABLES[2].fetch_add(counts[2], Relaxed);
    let now = before + counts[0];
    if now >= 1 << 16 && (before < 1 << 16 || now.leading_zeros() != before.leading_zeros()) {
        tracing::info!(
            bound = now,
            null = TABLES[1].load(Relaxed),
            missed = TABLES[2].load(Relaxed),
            "promoted bindings: table views bound as root tables so far"
        );
    }
}

/// 2026-12-18. Binds of buffer views of tables as raw root views
/// ([`State::bind_promoted_srvs`], `CMAC_PROMOTE_ROOT_SRVS`): all of them; then those bound at
/// their bytes, and of those the ones a list had kept and the ones of a view shorter than the
/// code's reads (bound all the same: the reads past it stay in its host copy); then those that
/// read zeros: no record or a view of nothing, another kind of view, bytes that could not be
/// had, and a host copy that ends before the code's reads do.
static RAWS: [AtomicU64; RAW_COUNTS] = [const { AtomicU64::new(0) }; RAW_COUNTS];
const RAW_COUNTS: usize = 11;
const RAW_ALL: usize = 0;
const RAW_AT: usize = 1;
const RAW_KEPT: usize = 2;
const RAW_PAST: usize = 3;
const RAW_NULL: usize = 4;
const RAW_OTHER: usize = 5;
const RAW_MISSED: usize = 6;
const RAW_SHORT: usize = 7;
/// 2026-12-22. Of the short ones (either way): copied with zeros after them into the list's
/// upload memory, and on the card.
const RAW_PADDED: usize = 8;
const RAW_PADDED_CARD: usize = 9;
/// 2026-12-22. Of the views padded in upload memory from the fed heap: those with a byte that
/// is not zero in the (first 16) bytes the code reads past the view. In fresh title memory
/// these are zeros, as the title's view reads; in memory used before they are what the last
/// owner left. A share that grows with the session is the long-play fault's cause.
const RAW_PAST_SET: usize = 10;

/// 2026-12-27 (the review of the next plan's dk-2). A raw root view whose bytes could not be had
/// ([`RAW_MISSED`]): it reads zeros where the unpromoted read reads the bytes through the list, so it
/// is counted for `CMAC_AMD_ROOT_VIEWS` (nothing unless armed; the short ones are counted where they
/// are found short). Returns `RAW_MISSED`.
fn raw_missed(end: u64) -> usize {
    crate::blackbox::root_views_past(0, 0, end as u32, 0);
    RAW_MISSED
}

/// Adds a state's counts of such binds to the run's, and says the run's each time the binds
/// pass a doubling from 2^16 on.
fn tell_raws(counts: [u64; RAW_COUNTS]) {
    let before = RAWS[RAW_ALL].fetch_add(counts[RAW_ALL], Relaxed);
    for k in 1..RAW_COUNTS {
        RAWS[k].fetch_add(counts[k], Relaxed);
    }
    let now = before + counts[RAW_ALL];
    if now >= 1 << 16 && (before < 1 << 16 || now.leading_zeros() != before.leading_zeros()) {
        say_raws();
    }
}

/// Says the run's counts of such binds: at a doubling, and at a mark (F4, 2026-12-22).
pub(crate) fn say_raws() {
    let n = |k: usize| RAWS[k].load(Relaxed);
    tracing::info!(
        bound = n(RAW_ALL),
        at_bytes = n(RAW_AT),
        kept = n(RAW_KEPT),
        view_shorter_than_reads = n(RAW_PAST),
        null = n(RAW_NULL),
        other_views = n(RAW_OTHER),
        missed = n(RAW_MISSED),
        copy_shorter_than_reads = n(RAW_SHORT),
        zeros_after = n(RAW_PADDED),
        zeros_after_on_card = n(RAW_PADDED_CARD),
        not_zero_past_view = n(RAW_PAST_SET),
        root_constants_missed = super::ROOT_CONSTANTS_MISSED.load(Relaxed),
        // (2026-12-22: the programs the bounds guard runs unpromoted, `CMAC_PROMOTED_CBV_BOUNDS`.)
        programs_unpromoted_for_bounds = crate::shader_cache::unbounded_cbv_programs(),
        "promoted bindings: buffer views bound as raw root views so far"
    );
}

/// The views of a stage looked up in their tables' lists before any is bound
/// ([`State::bind_promoted_tables`]), and the tables whose list is kept at hand meanwhile.
const TABLE_VIEWS_AT_ONCE: usize = 32;
const TABLE_LISTS_AT_HAND: usize = 4;

/// 2026-12-18. `CMAC_PROMOTE_BUNDLE`: the runs of view slots a list filled with copies of
/// the views of stages' bundles (`crate::pipeline::host::PromotedBundle`), by the heap and
/// the slots copied, in their order in the row: a bind of the same slots in the same order
/// is pointed at the run made for them, with nothing taken and nothing copied.
///
/// Why a run stands for the list's whole life. The slots copied are the ones the stage's
/// list names at the bind: staged slots, single slots of the list's own, the null slot. A
/// staged slot a live list named shows the same view until the list ends
/// (`crate::descriptor::stage`, the order of lists), a single slot is written once, when
/// the list takes it, and the null slot never changes; and the run's slots are dynamic
/// slots the list holds until its submission has run. So a copy equals its source for as
/// long as the list could bind it, and holds no host resource of its own: the source's
/// slot does, for as long. Nothing here is checked against the heap's writes, because no
/// write the list can meet changes a slot it named. Emptied with the list's dynamic slots
/// (its tables done, its state cleared), which is also where it stops being live.
/// `CMAC_PROMOTE_BUNDLE_FRESH=1` (a check, [`fresh`]) keeps no run: every bind copies.
///
/// **A trial only, not to be offered as it is** (2026-12-18): the copy reads its sources in
/// the shader-visible heap (`HostHeap::copy_views`), which D3D12 does not allow. The condition
/// for offering `CMAC_PROMOTE_BUNDLE` is a second heap that is not shader-visible, written
/// beside every staged, single and null slot, for the copies to read
/// (`nvidia/cmac-port-notes.md`). With the switch unset nothing here runs: no stage has a
/// bundle, so no run is cut and nothing is copied.
#[derive(Default)]
pub(super) struct Bundles {
    /// The hash of a run's heap and slots: its index in `runs`.
    by_hash: crate::host::FastMap<u64, u32>,
    /// Each run: its heap, its first slot, and where its sources lie in `sources`.
    runs: Vec<(usize, u32, u32, u8)>,
    sources: Vec<u32>,
    /// Slots taken from the heap and not cut into a run yet, and their heap.
    free: (usize, std::ops::Range<u32>),
    counts: [u64; BUNDLE_COUNTS],
    /// 2026-12-22. What [`State::raw_twin`] found for this list, by the heap and the typed
    /// view's slot, where the answer is the list's own and not the staged view's
    /// (`crate::descriptor::stage::twin`): the raw view made in a single slot of the list's for
    /// a typed view that is in one (kept as a run is and for the same reasons), or [`NO_TWIN`]
    /// for a view that has none in this list, which is not asked again.
    twins: crate::host::FastMap<(usize, u32), u32>,
}

/// In [`Bundles::twins`]: the typed view has no raw view in this list.
const NO_TWIN: u32 = u32::MAX;

/// 2026-12-22. Raw views made for typed ones since the start ([`State::raw_twin`]): in a
/// staging slot, for every list ([`T_STAGED`]); in a single slot of one list ([`T_LIST`]); and
/// those that could not be made, the typed view staying ([`T_LEFT`]). Said at every doubling
/// of each, so that a play log tells whether the title has such bindings at all.
static TWINS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
const T_STAGED: usize = 0;
const T_LIST: usize = 1;
const T_LEFT: usize = 2;

/// Binds of bundles, and of those: pointed at a run the list had, runs made, views copied
/// into them, views that were the null view because the list had no slot for them, binds
/// that found no free run of slots (the draw or dispatch is dropped), and binds made with
/// no run kept (`CMAC_PROMOTE_BUNDLE_FRESH`).
static BUNDLED: [AtomicU64; BUNDLE_COUNTS] = [const { AtomicU64::new(0) }; BUNDLE_COUNTS];
/// (2026-12-19: and binds whose slots lay in a row already, bound where they are; and slots
/// left uncut of a batch, given back before the next batch was taken.)
const BUNDLE_COUNTS: usize = 9;
const B_BOUND: usize = 0;
const B_FOUND: usize = 1;
const B_MADE: usize = 2;
const B_COPIED: usize = 3;
const B_NULL: usize = 4;
const B_REFUSED: usize = 5;
const B_FRESH: usize = 6;
const B_IN_PLACE: usize = 7;
const B_TAILS: usize = 8;
/// The binds of bundles after which the counts are said again (a power of two).
const BUNDLES_SAID_EVERY: u64 = 1 << 20;
/// The slots a list takes from the heap at once to cut bundles' runs from: one lock of
/// the heap's allocator a batch, not a run.
const RUN_SLOTS_AT_ONCE: u32 = 64;

/// `CMAC_PROMOTE_BUNDLE_FRESH` (off unless `1`): no run is kept, every bind of a bundle
/// copies its views into a run of its own. A check for the one thing a kept run could get
/// wrong, a view that changed under it: a picture fault that goes away with this set was a
/// stale run. It changes no translation and no key, and it takes many more slots.
fn fresh() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_PROMOTE_BUNDLE_FRESH").is_ok_and(|s| s.trim() == "1");
        if on {
            tracing::info!("promoted bindings: no bundle's run is kept, every bind copies its views (CMAC_PROMOTE_BUNDLE_FRESH)");
        }
        on
    })
}

impl Bundles {
    /// Forgets every run (the list's dynamic slots are given back with them).
    pub(super) fn clear(&mut self) {
        self.by_hash.clear();
        self.runs.clear();
        self.sources.clear();
        self.free = (0, 0..0);
        self.twins.clear();
        self.tell();
    }

    /// The hash of a heap and the slots copied from it, in their order.
    fn hash(heap: usize, slots: &[u32]) -> u64 {
        let mut h = (heap as u64).rotate_left(21) ^ slots.len() as u64;
        for &slot in slots {
            h = (h ^ u64::from(slot)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        h ^ (h >> 32)
    }

    /// The first slot of the run the list made for these slots of `heap`, if it made one.
    fn find(&self, hash: u64, heap: usize, slots: &[u32]) -> Option<u32> {
        let &(of, first, at, len) = self.runs.get(*self.by_hash.get(&hash)? as usize)?;
        let kept = self.sources.get(at as usize..at as usize + usize::from(len))?;
        (of == heap && kept == slots).then_some(first)
    }

    /// Keeps the run at `first` as the one made for these slots of `heap`. (Another set of
    /// slots with the same hash loses its place: its run stays the list's until it ends.)
    fn keep(&mut self, hash: u64, heap: usize, slots: &[u32], first: u32) {
        self.by_hash.insert(hash, self.runs.len() as u32);
        self.runs.push((heap, first, self.sources.len() as u32, slots.len() as u8));
        self.sources.extend_from_slice(slots);
    }

    /// `n` slots in a row of what the list took from `heap` and has not cut yet.
    fn cut(&mut self, heap: usize, n: u32) -> Option<u32> {
        let (of, free) = &mut self.free;
        (*of == heap && free.end - free.start >= n).then(|| {
            free.start += n;
            free.start - n
        })
    }

    /// 2026-12-19. What is left uncut of the slots the list took, taken out of `dynamic`
    /// (the list's holds: heap, first, count) and returned to be given back to the heap,
    /// before the list takes a new batch: the leftover was held until the list's submission
    /// had run and never used, a whole batch less a run at most for every new batch a list
    /// took. No run was cut from it (runs are cut from its start), so nothing names it.
    fn untaken_tail(&mut self, dynamic: &mut Vec<(usize, u32, u32)>) -> Option<(usize, u32, u32)> {
        let (heap, rest) = std::mem::replace(&mut self.free, (0, 0..0));
        if rest.is_empty() {
            return None;
        }
        // The hold the leftover ends: the batch it was cut from.
        let at = dynamic.iter().rposition(|&(of, first, n)| of == heap && first <= rest.start && first + n == rest.end)?;
        let (_, first, _) = dynamic[at];
        if rest.start == first {
            dynamic.remove(at);
        } else {
            dynamic[at].2 = rest.start - first;
        }
        Some((heap, rest.start, rest.end - rest.start))
    }

    /// Adds the state's counts to the run's, and says the run's each [`BUNDLES_SAID_EVERY`]
    /// binds, and at the first.
    fn tell(&mut self) {
        if self.counts == [0; BUNDLE_COUNTS] {
            return;
        }
        let before = BUNDLED[B_BOUND].fetch_add(self.counts[B_BOUND], Relaxed);
        for k in 1..BUNDLE_COUNTS {
            BUNDLED[k].fetch_add(self.counts[k], Relaxed);
        }
        let now = before + self.counts[B_BOUND];
        self.counts = [0; BUNDLE_COUNTS];
        if before == 0 || before / BUNDLES_SAID_EVERY != now / BUNDLES_SAID_EVERY {
            let n = |k: usize| BUNDLED[k].load(Relaxed);
            tracing::info!(
                bound = now,
                from_cache = n(B_FOUND),
                built = n(B_MADE),
                views_copied = n(B_COPIED),
                views_from_cpu_copy = crate::descriptor::host::bundle_sources().0,
                views_from_visible_heap = crate::descriptor::host::bundle_sources().1,
                null_views = n(B_NULL),
                no_free_run = n(B_REFUSED),
                uncached = n(B_FRESH),
                in_place = n(B_IN_PLACE),
                tail_slots_given_back = n(B_TAILS),
                "promoted bindings: bundles of views bound as one root table so far"
            );
        }
    }
}

/// Binds of bundles that found no free run of slots so far: each a draw or dispatch dropped
/// (2026-12-21, for the F2 recording's skipped draws).
pub(crate) fn refused_runs() -> u64 {
    BUNDLED[B_REFUSED].load(Relaxed)
}

/// 2026-12-19. The first of `slots` where they lie in a row in the heap already (each the one
/// after the one before): the stage's table is pointed there, with nothing copied and no slot
/// taken. The slots are those the stage's list names, which show the same views for as long
/// as the list can bind them ([`Bundles`]), so the run is the copy a bundle would have made.
fn in_a_row(slots: &[u32]) -> Option<u32> {
    let &first = slots.first()?;
    slots
        .iter()
        .enumerate()
        .all(|(i, &slot)| u32::try_from(i).ok().and_then(|i| first.checked_add(i)) == Some(slot))
        .then_some(first)
}

impl State {
    /// 2026-12-18. Points a stage's bundle (`CMAC_PROMOTE_BUNDLE`,
    /// `pipeline::host::PromotedBundle`) at a run of view slots that holds, at each view's
    /// place in the row, a copy of the view the stage's list has for its entry at this bind
    /// ([`State::table_lists`] ran before this), and the null view at the places between: the
    /// run the list made for those very slots before ([`Bundles`]), or one cut now from
    /// dynamic slots the list holds until its submission has run. An entry the list has no
    /// slot of its own for is the null view, as for a table of one view
    /// ([`State::bind_promoted_tables`]). None if no run of slots is free: the caller drops
    /// the draw or dispatch, whose stage would read whatever the table was last pointed at.
    /// (2026-12-18: else the shifts of its raw buffer views that have a place in the stage's
    /// shifts dword, which only a stage of the translator has,
    /// `CMAC_SHADER_TRANSLATOR=vodka077`; and its bundle of unordered-access views is bound so
    /// too. Nothing for a stage of this tree's translator.)
    pub(super) fn bind_promoted_bundle(
        &mut self,
        list: &HostList,
        compute: bool,
        bundle: &crate::pipeline::host::PromotedBundle,
    ) -> Option<u32> {
        let Some((heap_key, host)) = (match self.heaps[0] {
            0 => None,
            heap => {
                let heap = crate::descriptor::heap(heap as super::This);
                heap.host().map(|host| (std::ptr::from_ref(heap) as usize, host))
            }
        }) else {
            // (No view heap: `table_lists` dropped the draw before this.)
            return None;
        };
        let null = host.title_null();
        let mut shifts = 0u32;
        let mut slots = [null; cmac_shader::emit::BUNDLE_MOST + 16];
        let count = usize::from(bundle.count).min(slots.len());
        let slots = &mut slots[..count];
        let mut nulls = 0;
        // (Raw views whose slot shows a typed one: rare, so nothing is allocated for them.)
        let mut typed: Vec<(u8, u32, u8, u8, u32)> = Vec::new();
        // (The views of one table follow each other: its list is looked up once.)
        let mut listed: Option<(u8, Option<&[u32]>)> = None;
        for &(slot, entry, place, shift) in &bundle.views {
            let words = match listed {
                Some((of, words)) if of == slot => words,
                _ => {
                    let words = self.listed_words(compute, slot);
                    listed = Some((slot, words));
                    words
                }
            };
            let view = match words.and_then(|w| w.get(entry as usize)) {
                Some(&word) if word & cmac_shader::emit::BYTES_IN_HEAP == 0 => word & PACKED_SLOT_MASK,
                _ => {
                    once!(slot, entry, "promoted bindings: a bundled view's list has no slot for it, it reads the null view");
                    nulls += 1;
                    null
                }
            };
            if shift != 0xFF {
                if host.typed_at(view) {
                    typed.push((slot, entry, place, shift, view));
                }
                // (0, 4, 8 or 12 bytes, as for a table of one view.)
                shifts |= ((host.shift_of(view) >> 2) & 3) << (2 * u32::from(shift));
            }
            if let Some(at) = slots.get_mut(usize::from(place)) {
                *at = view;
            }
        }
        // 2026-12-22. Those that the stage reads or writes raw are shown to it raw. (A typed
        // view's shift is 0: nothing of it is among the shifts yet.)
        for (slot, entry, place, shift, view) in typed {
            if let Some(twin) = self.raw_twin(host, heap_key, compute, slot, entry, view) {
                shifts |= ((host.shift_of(twin) >> 2) & 3) << (2 * u32::from(shift));
                if let Some(at) = slots.get_mut(usize::from(place)) {
                    *at = twin;
                }
            }
        }
        self.promoted_bundles.counts[B_NULL] += nulls;
        let first = self.bundle_run(heap_key, host, slots)?;
        // SAFETY: an open list with the pipeline's root signature and the view heap set; a run
        // of that heap's slots the list holds until its submission has run, each a copy of a
        // view the list's refresh keeps as it does the list's own.
        unsafe { self.sent.set(list, compute, bundle.param, Arg::Table, host.gpu_handle(first).ptr) };
        Some(shifts)
    }

    /// The first of a run of slots of the view heap `host` that holds copies of the views at
    /// `slots`, in their order: the run the list made for those very slots before ([`Bundles`]),
    /// the slots themselves where they lie in a row, or a run cut now from dynamic slots the list
    /// holds until its submission has run. None if no run of slots is free.
    pub(super) fn bundle_run(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap, slots: &[u32]) -> Option<u32> {
        self.promoted_bundles.counts[B_BOUND] += 1;
        let keep = !fresh();
        let hash = Bundles::hash(heap_key, slots);
        Some(match self.promoted_bundles.find(hash, heap_key, slots).filter(|_| keep) {
            Some(first) => {
                self.promoted_bundles.counts[B_FOUND] += 1;
                first
            }
            // 2026-12-19. Slots in a row already: bound where they are.
            None if in_a_row(slots).is_some() => {
                self.promoted_bundles.counts[B_IN_PLACE] += 1;
                slots[0]
            }
            None => {
                let n = slots.len() as u32;
                let first = match self.promoted_bundles.cut(heap_key, n) {
                    Some(first) => Some(first),
                    None => {
                        // 2026-12-19. The leftover of the batch before is given back first,
                        // not held unused until the list has run.
                        if let Some((heap, first, k)) = self.promoted_bundles.untaken_tail(&mut self.dynamic) {
                            crate::descriptor::release_dynamic(heap, first, k);
                            self.promoted_bundles.counts[B_TAILS] += u64::from(k);
                        }
                        // 2026-12-23. (Just the run where slots are short: no batch's end to
                        // give back in pieces.)
                        let batch = if host.short_of_slots() { n } else { RUN_SLOTS_AT_ONCE.max(n) };
                        let taken = [batch, n].into_iter().find_map(|k| Some((host.dynamic(k)?, k)));
                        taken.map(|(first, k)| {
                            self.dynamic.push((heap_key, first, k));
                            self.promoted_bundles.free = (heap_key, first + n..first + k);
                            first
                        })
                    }
                };
                let Some(first) = first.filter(|&first| host.copy_views(first, slots)) else {
                    self.promoted_bundles.counts[B_REFUSED] += 1;
                    return None;
                };
                self.promoted_bundles.counts[B_MADE] += 1;
                self.promoted_bundles.counts[B_COPIED] += u64::from(n);
                if keep {
                    self.promoted_bundles.keep(hash, heap_key, slots, first);
                } else {
                    self.promoted_bundles.counts[B_FRESH] += 1;
                }
                first
            }
        })
    }

    /// 2026-12-22. The slot of a raw view of the same bytes as the typed buffer view at host slot
    /// `typed` of `host`, which the stage's list has for `entry` of the table at root parameter
    /// `slot` and which the stage's code reads or writes raw. The console's raw loads, stores and
    /// atomics take the bytes whatever the view's format (a counter bound as `RWBuffer<uint>`:
    /// the particle programs of the weather write theirs through such places); D3D12 leaves them
    /// undefined through a typed view, and only the views a program picks from the heap have a
    /// typed path in its code. None where it cannot be made: the typed view stays, as until
    /// today, and the draw goes on.
    ///
    /// A staged view (nearly every view a list names) has one raw view for all lists, in a
    /// staging slot, made at the first bind that asks and standing as long as the typed view
    /// (`crate::descriptor::stage::make_twin`): no dynamic slot is taken for it and nothing is
    /// made at later binds. A typed view in a single slot of the list's own has its raw view in
    /// another single slot of the list ([`Bundles::twins`]). A view that has none is not asked
    /// again: for its life if it can have none, else for this list.
    pub(super) fn raw_twin(
        &mut self,
        host: &crate::descriptor::host::HostHeap,
        heap_key: usize,
        compute: bool,
        slot: u8,
        entry: u32,
        typed: u32,
    ) -> Option<u32> {
        use crate::descriptor::stage::{self, Twin};
        let staged = if stage::region_in(&host.heap) { stage::twin(typed) } else { None };
        match staged {
            Some(Twin::Shown(twin)) => return Some(twin),
            Some(Twin::Refused) => return None,
            Some(Twin::Unasked) | None => {}
        }
        if let Some(&twin) = self.promoted_bundles.twins.get(&(heap_key, typed)) {
            return (twin != NO_TWIN).then_some(twin);
        }
        let mut record = Vec::with_capacity(1);
        self.promoted_records(None, compute, std::iter::once((slot, entry)), &mut record);
        let made = viewed(record[0]).as_ref().and_then(|view| {
            if staged.is_some() {
                return stage::make_twin(typed, view);
            }
            let twin = self.single(heap_key, host)?;
            if host.raw_twin(twin, view) {
                return Some(twin);
            }
            // (Not written: the list's next single view takes it.)
            self.singles.1.push(twin);
            None
        });
        let counted = match made {
            Some(_) if staged.is_some() => T_STAGED,
            Some(_) => T_LIST,
            None => T_LEFT,
        };
        let n = TWINS[counted].fetch_add(1, Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::info!(
                compute,
                slot,
                entry,
                made = TWINS[T_STAGED].load(Relaxed) + TWINS[T_LIST].load(Relaxed),
                made_for_one_list = TWINS[T_LIST].load(Relaxed),
                left_typed = TWINS[T_LEFT].load(Relaxed),
                "promoted bindings: typed buffer views a stage takes raw, shown to it raw, so far"
            );
        }
        // (A staged view's raw view is found by the view's slot from now on. Every other
        // answer is this list's.)
        if !(staged.is_some() && made.is_some()) {
            self.promoted_bundles.twins.insert((heap_key, typed), made.unwrap_or(NO_TWIN));
        }
        made
    }

    /// 2026-12-22. Points each of a stage's tables read as root constant views
    /// (`pipeline::host::Stage::flat_tables`: the title's table root parameter, our root
    /// parameter) at the list the stage has for the table at this bind
    /// ([`State::table_lists`] ran before this): the words the stage would else read through
    /// `t<SLOT_TABLES>`, entry k's in dword k, in the list's scratch memory, written before the
    /// list is submitted and held until it has run. The list has every entry the stage reads
    /// (`TablePlan::least`). False where there is none or it begins off the 256 bytes a
    /// root constant view has to begin on: the caller drops the draw.
    pub(super) fn bind_flat_tables(&mut self, list: &HostList, compute: bool, tables: &[(u8, u32)]) -> bool {
        for &(slot, param) in tables {
            let Some(placed) = self.scratch.starts.iter().rfind(|p| p.slot == slot) else {
                return false;
            };
            let raw = placed.chunk as *mut std::ffi::c_void;
            // SAFETY: the buffer of a scratch chunk the list holds until its reset, which no
            // recording call sees happen (`HostList::scratch_view`); borrowed for this call.
            let Some(buffer) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else {
                return false;
            };
            // SAFETY: a live buffer.
            let gpu = unsafe { buffer.GetGPUVirtualAddress() } + placed.offset;
            if gpu % 256 != 0 {
                return false;
            }
            // SAFETY: an open list with the pipeline's root signature set; the address is in
            // that buffer.
            unsafe { self.sent.set(list, compute, param, Arg::Cbv, gpu) };
        }
        true
    }

    /// 2026-12-27 (the review of dk-2). Whether the list the stage reads at this bind for the table
    /// at root parameter `slot` names entry `entry`'s bytes by their place in the heap
    /// (`cmac_shader::emit::BYTES_IN_HEAP`).
    fn listed_by_place(&self, compute: bool, slot: u8, entry: u32) -> bool {
        self.listed_words(compute, slot)
            .and_then(|l| l.get(entry as usize))
            .is_some_and(|&w| w & cmac_shader::emit::BYTES_IN_HEAP != 0)
    }

    /// The words of the list the stage reads at this bind for the table at root parameter
    /// `slot`: the table's standing list, or the stage's own copy of it.
    pub(super) fn listed_words(&self, compute: bool, slot: u8) -> Option<&[u32]> {
        let placed = self.scratch.starts.iter().rfind(|p| p.slot == slot)?;
        let words = match placed.source {
            Source::Own(first) => self.scratch.words.get(first..)?,
            Source::Kept(n) => self.own_tables.words(n),
            Source::Table(at) => {
                let built = self.built_ref_opt(compute, at)?;
                if !built.made {
                    return None;
                }
                &built.words
            }
        };
        words.get(..placed.len)
    }

    /// 2026-12-18. Points each of a stage's views bound as tables of one view
    /// (`pipeline::host::Stage::promoted_tables`: the title's table root parameter, the entry,
    /// our root parameter, the place of a raw view's shift) at the host slot the stage's list
    /// has for the entry at this bind: the view the unpromoted read finds through the list,
    /// made and kept as the list's other entries are ([`State::table_lists`], which ran before
    /// this). Returns the stage's shifts dword (`cmac_shader::emit::USER_PROMOTED_SHIFTS`).
    ///
    /// An entry the list has no slot of its own for (its table not placed, bytes named by
    /// their place) is pointed at the null slot, as an entry past its table is in the list.
    pub(super) fn bind_promoted_tables(&mut self, list: &HostList, compute: bool, tables: &[(u8, u32, u32, u8)]) -> u32 {
        let Some((heap_key, host)) = (match self.heaps[0] {
            0 => None,
            heap => {
                let heap = crate::descriptor::heap(heap as super::This);
                heap.host().map(|host| (std::ptr::from_ref(heap) as usize, host))
            }
        }) else {
            // (No view heap: `table_lists` dropped the draw before this.)
            return 0;
        };
        let null = host.title_null();
        let mut shifts = 0u32;
        let mut counts = [0u64; 3];
        // 2026-12-18. A table's list is found once for the views of a run, not once a view
        // (for a persistent table that is a look into the state's map of them), and the
        // counts are the state's until they are told ([`Kept::tables`]). What is bound is
        // what was.
        for run in tables.chunks(TABLE_VIEWS_AT_ONCE) {
            let mut words = [None::<u32>; TABLE_VIEWS_AT_ONCE];
            // (2026-12-27, the review of dk-2: whether the view's table has a list at this bind.)
            let mut placed = [true; TABLE_VIEWS_AT_ONCE];
            {
                let mut at_hand = [(0u8, None::<&[u32]>); TABLE_LISTS_AT_HAND];
                let mut held = 0;
                for ((&(slot, entry, ..), word), placed) in run.iter().zip(&mut words).zip(&mut placed) {
                    let listed = match at_hand[..held].iter().find(|l| l.0 == slot) {
                        Some(l) => l.1,
                        None => {
                            let listed = self.listed_words(compute, slot);
                            if held < TABLE_LISTS_AT_HAND {
                                at_hand[held] = (slot, listed);
                                held += 1;
                            }
                            listed
                        }
                    };
                    *placed = listed.is_some();
                    *word = listed.and_then(|l| l.get(entry as usize)).copied();
                }
            }
            for ((&(slot, entry, param, shift), word), placed) in run.iter().zip(words).zip(placed) {
                let mut view = match word {
                    Some(word) if word & cmac_shader::emit::BYTES_IN_HEAP == 0 => word & PACKED_SLOT_MASK,
                    _ => {
                        // 2026-12-27 (the next plan's dk-2): bytes named by their place in the heap,
                        // which the list reads and the null view does not, and (the review of dk-2)
                        // a table with no list at this bind, whose unpromoted read is not shown to be
                        // the null view: counted for `CMAC_AMD_ROOT_VIEWS` (an entry past its placed
                        // table reads the null view both ways).
                        if let Some(why) = crate::blackbox::table_view_inexact(word, placed) {
                            crate::blackbox::root_views_past(slot, entry, 0, why);
                        }
                        once!(slot, entry, "promoted bindings: a table view's list has no slot for it, it reads the null view");
                        counts[2] += 1;
                        null
                    }
                };
                if word.is_some() {
                    counts[usize::from(view == null)] += 1;
                }
                if shift != 0xFF {
                    // 2026-12-22. A typed view the stage reads or writes raw: shown to it raw.
                    if host.typed_at(view)
                        && let Some(twin) = self.raw_twin(host, heap_key, compute, slot, entry, view)
                    {
                        view = twin;
                    }
                    // (0, 4, 8 or 12 bytes: `pack_shift_into_word`.)
                    shifts |= ((host.shift_of(view) >> 2) & 3) << (2 * u32::from(shift));
                }
                // SAFETY: an open list with the pipeline's root signature and the view heap set; a
                // slot of that heap, whose view the list's refresh keeps as it does the list's.
                unsafe { self.sent.set(list, compute, param, Arg::Table, host.gpu_handle(view).ptr) };
            }
        }
        for (told, n) in self.promoted_kept.tables.iter_mut().zip(counts) {
            *told += n;
        }
        shifts
    }

    /// The word the list the stage reads at this bind has for `entry` of the table at root
    /// parameter `slot`: of the table's standing list, or of the stage's own copy of it.
    #[cfg(test)]
    fn listed_word(&self, compute: bool, slot: u8, entry: u32) -> Option<u32> {
        self.listed_words(compute, slot)?.get(entry as usize).copied()
    }

    /// 2026-12-18. `CMAC_PROMOTE_ROOT_SRVS`: points each of a stage's raw root views of
    /// tables' buffers (`pipeline::host::Stage::promoted_srvs`: the title's table root
    /// parameter, the entry, our root parameter, the end of the code's reads, the view's place
    /// in the shifts dword) at the bytes its table's entry names, where they lie in their host
    /// copy: no view is made and no slot taken, the list's table has no entry for it. The root
    /// view begins on the 16 bytes at or below the first byte; the bytes between go into the
    /// stage's shifts dword (`cmac_shader::emit::USER_PROMOTED_SHIFTS`), which is returned and
    /// which the code adds to its offsets. None: there is no buffer of zeros for a view that
    /// reads nothing.
    ///
    /// The bytes are those the unpromoted read finds: the host copy the entry's view would be
    /// made on (`crate::descriptor::host::buffer_copy`), brought up to date for the list as
    /// that view's use is ([`super::readable`]), but only as far as the code reads. A root view
    /// has no end, and every read of these views is at an offset fixed in the code, below
    /// `end`: where the title's view, or its host copy, is shorter than that, the root view is
    /// of a copy of the view's own bytes with zeros after them, as the console reads them
    /// ([`Self::short_srv`]; 2026-12-22: it was bound where it lies and the code read on into
    /// whatever followed the view, another object's data in memory used before).
    pub(super) fn bind_promoted_srvs(
        &mut self,
        list: &HostList,
        compute: bool,
        srvs: &[(u8, u32, u32, u32, u8)],
    ) -> Option<u32> {
        self.promoted_kept.scope(list);
        // 2026-12-22. The stage's records first, all of them; a bind of the list whose records
        // were the same is made again from what it found, where that still stands.
        let mut records = std::mem::take(&mut self.replay.records);
        records.clear();
        self.promoted_records(Some(list.id()), compute, srvs.iter().map(|p| (p.0, p.1)), &mut records);
        let shifts = match self.replay_srvs(list, compute, srvs, &records) {
            Some(shifts) => Some(shifts),
            None => self.bind_srvs_named(list, compute, srvs, &records),
        };
        self.replay.records = records;
        shifts
    }

    /// Where the buffer view named by `record` is bound, for one of a stage's raw root views; the
    /// bytes between there and its first go into the stage's `shifts`. None: it reads zeros, and
    /// there is no buffer of them.
    pub(super) fn srv_named(
        &mut self,
        list: &HostList,
        (slot, entry, _, end, place): SrvUse,
        record: Named,
        shifts: &mut u32,
    ) -> Option<u64> {
        self.promoted_kept.raw_counts[RAW_ALL] += 1;
        let at = match viewed(record) {
            None => Err(RAW_NULL),
            Some(view) => self.promoted_srv(list, &view, u64::from(end)),
        };
        match at {
            Ok(gpu) => {
                self.promoted_kept.raw_counts[RAW_AT] += 1;
                // (0, 4, 8 or 12 bytes, in units of 4.)
                *shifts |= (((gpu & 15) >> 2) as u32) << (2 * u32::from(place));
                Some(gpu & !15)
            }
            Err(why) => {
                self.promoted_kept.raw_counts[why] += 1;
                match why {
                    // (A null view or another kind of view reads zeros at every bind.)
                    RAW_NULL => self.promoted_kept.sure += 1,
                    RAW_OTHER => {
                        self.promoted_kept.sure += 1;
                        once!(slot, entry, "promoted bindings: a table entry read as a raw root view holds no buffer view, it reads zeros")
                    }
                    RAW_MISSED => {
                        once!(slot, entry, "promoted bindings: a raw root view's bytes could not be had, it reads zeros")
                    }
                    RAW_SHORT => {
                        once!(slot, entry, end, "promoted bindings: a raw root view's host copy ends before the code's reads, it reads zeros")
                    }
                    _ => {}
                }
                crate::shadow::zeros()
            }
        }
    }

    /// [`State::bind_promoted_srvs`] with the views' records read (`records`, one each).
    fn bind_srvs_named(&mut self, list: &HostList, compute: bool, srvs: &[SrvUse], records: &[Named]) -> Option<u32> {
        let mut shifts = 0u32;
        let counts = |kept: &Kept| [RAW_AT, RAW_NULL, RAW_OTHER].map(|k| kept.raw_counts[k]);
        let before = counts(&self.promoted_kept);
        self.promoted_kept.sure = 0;
        self.replay.args.clear();
        let counting = crate::blackbox::root_views_counting();
        for (&of, &record) in srvs.iter().zip(records) {
            let (slot, entry, param, end, _) = of;
            // 2026-12-27 (the review of dk-2): no view, where the list names bytes by their place in the
            // heap, which the unpromoted read reads: counted for `CMAC_AMD_ROOT_VIEWS` (a record of
            // nothing reads zeros both ways).
            if counting && viewed(record).is_none() && self.listed_by_place(compute, slot, entry) {
                crate::blackbox::root_views_past(slot, entry, end, 0);
            }
            let gpu = self.srv_named(list, of, record, &mut shifts)?;
            // SAFETY: an open list with the pipeline's root signature set; the address is in
            // a host copy the list holds until it is reset, with the code's reads inside it,
            // or in the buffer of zeros (64 KiB, as far as any such read goes).
            unsafe { self.sent.set(list, compute, param, Arg::Srv, gpu) };
            self.replay.args.push((param, gpu));
        }
        let after = counts(&self.promoted_kept);
        self.keep_srvs(compute, srvs, records, shifts, std::array::from_fn(|k| after[k] - before[k]));
        Some(shifts)
    }

    /// The words that name the view at each of `uses` (root parameter of a table, entry), into
    /// `out`; zeros, which name none, for no table there and an entry past its heap. The uses of
    /// one table follow each other: its records are read under one hold of it.
    ///
    /// `list` (the host list of the bind whose table lists were just made): a transient table's
    /// records are those its list was built from at this bind, where one stands for the fill now
    /// bound (`CMAC_BIND_UNIFIED`, [`super::replay`]). None: every record is read where it lies.
    fn promoted_records(&self, list: Option<u64>, compute: bool, uses: impl Iterator<Item = (u8, u32)>, out: &mut Vec<Named>) {
        let list = list.filter(|_| super::replay::unified());
        let mut uses = uses.peekable();
        while let Some(&(slot, _)) = uses.peek() {
            let entries = std::iter::from_fn(|| uses.next_if(|u| u.0 == slot)).map(|u| u.1);
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(slot)) else {
                out.extend(entries.map(|_| [0; 3]));
                continue;
            };
            // An entry past its heap has no record (as `State::list_entry` names the null slot).
            let most = self.heap_of(table).map_or(0, |heap| entries_in(heap, table));
            let bound = self.table_slots[usize::from(compute)].get(usize::from(slot)).filter(|s| s.table == table);
            // Not while the title rewrites a persistent table (`crate::list::thin`, as the list
            // of the table is built under).
            let _table = match bound.map_or(Described::None, |s| s.described) {
                Described::Persistent(i) => crate::list::table_reading(i),
                _ => None,
            };
            let built = bound.filter(|s| matches!(s.described, Described::Transient(_))).map(|s| &*s.built).filter(|b| {
                b.made && Some(b.list) == list && b.part == self.part && b.live == self.live.serial()
            });
            out.extend(entries.map(|entry| {
                if entry >= most {
                    return [0; 3];
                }
                built
                    .and_then(|b| b.named_at(entry))
                    .unwrap_or_else(|| crate::descriptor::read_record::<3>(table + u64::from(entry) * 32))
            }));
        }
    }

    /// The host address of the first byte of buffer view `view` for a raw root view whose
    /// code reads `end` bytes of it; else the count of what it is instead ([`RAWS`]).
    fn promoted_srv(&mut self, list: &HostList, view: &View, end: u64) -> Result<u64, usize> {
        let Some((address, len)) = crate::descriptor::host::buffer_range(view) else {
            return Err(RAW_OTHER);
        };
        if len == 0 || crate::shadow::in_null_page(address) {
            return Err(RAW_NULL);
        }
        // (`end` is within 64 KiB: `cmac_shader`'s planner takes no view read further.)
        let need = len.min(end);
        let key = (address, need as u32);
        if len >= end
            && let Some(&gpu) = self.promoted_kept.raws.get(&key)
        {
            self.promoted_kept.raw_counts[RAW_KEPT] += 1;
            self.promoted_kept.sure += 1;
            return Ok(gpu);
        }
        if self.promoted_kept.open_kept
            && len >= end
            && let Some(&gpu) = self.promoted_kept.objects.get(&key)
        {
            self.promoted_kept.raw_counts[RAW_KEPT] += 1;
            self.promoted_kept.sure += 1;
            return Ok(gpu);
        }
        let Some((copy, at, _)) = crate::descriptor::host::buffer_copy(view) else {
            return Err(raw_missed(end));
        };
        let copy: &std::sync::Arc<crate::shadow::Shadow> = &copy;
        if at != address || copy.offset_in(address).is_none() {
            return Err(raw_missed(end));
        }
        // 2026-12-22. The view, or its host copy, ends before the code's reads: its own bytes,
        // then zeros, as the title's view reads them. (Bound in its host copy, the code read on
        // into whatever lay behind the view; with a copy that ended before the reads, all of
        // the view read zeros, its own bytes too.)
        let have = len.min(copy.left(address));
        if have < end {
            // 2026-12-27 (the next plan's dk-2): counted for `CMAC_AMD_ROOT_VIEWS`, whose exactness
            // holds only while no such bind happens.
            crate::blackbox::root_views_past(0, 0, end as u32, have as u32);
            return self.short_srv(list, copy, address, have, end, if len < end { RAW_PAST } else { RAW_SHORT });
        }
        let gpu = copy.gpu(address);
        // (The shift is in units of 4 bytes.)
        if gpu & 3 != 0 {
            return Err(raw_missed(end));
        }
        copy.refresh(list, address, need, Ask::sized(Who::TableSrv, need));
        if !copy.uploaded() {
            // (A buffer object's copy is asked at every use: a write lock that opens on the
            // object later in the list is noted by the ask, `Shadow::owned_use`.)
            self.promoted_kept.raws.insert(key, gpu);
            self.promoted_kept.sure += 1;
        } else if self.promoted_kept.open_kept {
            self.promoted_kept.objects.insert(key, gpu);
            self.promoted_kept.sure += 1;
        }
        Ok(gpu)
    }

    /// 2026-12-22. The first `have` bytes at `address` of a raw root view whose code reads to
    /// `end`, with zeros after them. Bytes only the CPU writes (the fed heap outside the card's
    /// own ranges, a piece no program writes) go into the list's upload memory: no command and
    /// no barrier is recorded, and the list keeps the answer. Anything else is copied on the
    /// card in the list's order (`HostList::card_padded`). (On 2026-12-19 all of them were
    /// copied on the card, about 26,000 a second, which cost a third of the frame rate.)
    fn short_srv(
        &mut self,
        list: &HostList,
        copy: &std::sync::Arc<crate::shadow::Shadow>,
        address: u64,
        have: u64,
        end: u64,
        why: usize,
    ) -> Result<u64, usize> {
        self.promoted_kept.raw_counts[why] += 1;
        let key = (address, have as u32, end as u32);
        if let Some(&gpu) = self.promoted_kept.padded.get(&key) {
            self.promoted_kept.raw_counts[RAW_KEPT] += 1;
            self.promoted_kept.sure += 1;
            return Ok(gpu);
        }
        let n = have as usize;
        // (A buffer object's bytes too: only the CPU writes one and title memory stays the
        // truth, `crate::bufobj`. On the card each use of one was a copy and its barriers, and
        // none was kept; 1fb7b9d took them on the CPU for that on 2026-12-20.)
        let fed = copy.uploaded() || copy.fed() && !crate::heapfeed::touches_cards_own(address, have);
        let piece = if copy.pieces_buffer() { crate::pieces::ConstantRead::find(address, n) } else { None };
        if (fed || piece.is_some())
            && let Some((_, _, gpu, to)) = list.scratch_view(end)
        {
            // SAFETY: `end` fresh bytes of the list's upload memory, which it holds until its
            // reset.
            let into = unsafe { std::slice::from_raw_parts_mut(to, end as usize) };
            // (The view's own bytes too: a deferred fill whose source is gone when it runs
            // leaves them as they are, and the memory held another list's constants.)
            into.fill(0);
            let taken = match piece {
                Some(piece) => piece.copy(&mut into[..n]).is_some(),
                None => {
                    // (At the list's close where the bytes are the transient pool's or frame
                    // memory's, `crate::fillclose`; a buffer object's at the submission.)
                    list.defer_fill(to, address as *const u8, n, crate::host::StepFrom::FillTable);
                    let mut past = [0u8; 16];
                    let m = (end as usize - n).min(past.len());
                    if crate::heapfeed::holds(address + have, m as u64)
                        && crate::safecopy::copy_known((address + have) as *const u8, past.as_mut_ptr(), m)
                        && past != [0; 16]
                    {
                        self.promoted_kept.raw_counts[RAW_PAST_SET] += 1;
                    }
                    true
                }
            };
            if taken {
                self.promoted_kept.raw_counts[RAW_PADDED] += 1;
                self.promoted_kept.padded.insert(key, gpu);
                self.promoted_kept.sure += 1;
                return Ok(gpu);
            }
        }
        copy.refresh(list, address, have, Ask::sized(Who::TableSrv, have));
        let Some(gpu) = list.card_padded(copy, address, have, end) else {
            return Err(RAW_MISSED);
        };
        self.promoted_kept.raw_counts[RAW_PADDED_CARD] += 1;
        if !copy.uploaded() {
            self.promoted_kept.padded.insert(key, gpu);
            self.promoted_kept.sure += 1;
        }
        Ok(gpu)
    }

    /// Points each of a stage's promoted constant views (`pipeline::host::Stage::promoted_cbvs`:
    /// the title's table root parameter, the entry, our root parameter, the view's number
    /// among the stage's rows or `0xFF`, and the end of the stage's reads of it at fixed
    /// offsets) at its bytes for the draw or dispatch being bound.
    /// Returns the stage's rows words (`cmac_shader::emit::USER_PROMOTED_ROWS`).
    pub(super) fn bind_promoted(
        &mut self,
        list: &HostList,
        compute: bool,
        promoted: &[(u8, u32, u32, u8, u32)],
        program: &str,
    ) -> [u32; PROMOTED_ROWS_WORDS] {
        self.promoted_kept.scope(list);
        // (2026-12-22: the records first, then a replay, as in [`State::bind_promoted_srvs`].)
        let mut records = std::mem::take(&mut self.replay.records);
        records.clear();
        self.promoted_records(Some(list.id()), compute, promoted.iter().map(|p| (p.0, p.1)), &mut records);
        let words = match self.replay_cbvs(list, compute, promoted, &records) {
            Some(words) => words,
            None => self.bind_cbvs_named(list, compute, promoted, &records, program),
        };
        self.replay.records = records;
        words
    }

    /// Where the constant view named by `record` reads, for one of a stage's promoted constant
    /// views; the rows it is bound below its bytes go into the stage's rows `words`. None: it
    /// reads zeros, and there is no buffer of them.
    pub(super) fn cbv_named(
        &mut self,
        list: &HostList,
        (slot, entry, _, number, end): CbvUse,
        record: Named,
        words: &mut [u32; PROMOTED_ROWS_WORDS],
    ) -> Option<u64> {
        let bound = match Read::of(record) {
            Read::Null => Bound::Null,
            Read::Other => Bound::Other,
            // 2026-12-22. A view that ends before the stage's reads of it: its bytes
            // with zeros after them, looked for before any answer kept by the bytes
            // alone (another stage may have had a shorter copy of the same view kept).
            Read::Constants(address, size) => match fixed_cbv_padding(end, size) {
                Some(need) => self.padded_cbv(list, address, size, need),
                None => self.promoted_cbv(list, address, size, number != 0xFF),
            },
        };
        self.promoted_kept.counts[match bound {
            Bound::At(..) => 0,
            Bound::Null => 1,
            Bound::Other => 2,
            Bound::Missed => 3,
        }] += 1;
        match bound {
            Bound::At(gpu, rows) => {
                if rows != 0 {
                    words[usize::from(number / 8)] |= rows << (4 * u32::from(number % 8));
                }
                Some(gpu)
            }
            // (A null view or another kind of view reads zeros at every bind.)
            Bound::Null => {
                self.promoted_kept.sure += 1;
                crate::shadow::zeros()
            }
            Bound::Other => {
                self.promoted_kept.sure += 1;
                once!(slot, entry, "promoted bindings: a table entry read as constants holds another kind of view, it reads zeros");
                crate::shadow::zeros()
            }
            Bound::Missed => {
                once!(slot, entry, "promoted bindings: a constant view's bytes could not be had, it reads zeros");
                crate::shadow::zeros()
            }
        }
    }

    /// [`State::bind_promoted`] with the views' records read (`records`, one each).
    fn bind_cbvs_named(
        &mut self,
        list: &HostList,
        compute: bool,
        promoted: &[CbvUse],
        records: &[Named],
        program: &str,
    ) -> [u32; PROMOTED_ROWS_WORDS] {
        let mut words = [0u32; PROMOTED_ROWS_WORDS];
        let counts = |kept: &Kept| [0, 1, 2].map(|k| kept.counts[k]);
        let before = counts(&self.promoted_kept);
        self.promoted_kept.sure = 0;
        self.replay.args.clear();
        let counting = crate::blackbox::root_views_counting() || cmac_shader::emit::amd_promote_armed();
        for (&of, &record) in promoted.iter().zip(records) {
            let (slot, entry, param, _, end) = of;
            // 2026-12-25 (cut plan X6). A view that ends before the stage's reads of it: counted for
            // `CMAC_AMD_PROMOTE_CBVS`, whose exactness holds only while no such bind happens;
            // (2026-12-27, the review of dk-2) for `CMAC_AMD_ROOT_VIEWS` where dk-2 names the stage's
            // program.
            if counting
                && let Read::Constants(_, size) = Read::of(record)
                && fixed_cbv_padding(end, size).is_some()
            {
                if crate::blackbox::root_views_owns(compute, program) {
                    crate::blackbox::root_views_past(slot, entry, end, size);
                } else {
                    crate::blackbox::amd_promote_past(slot, entry, end, size);
                }
            }
            // (No buffer of zeros, which a run has from its start: the parameter keeps what the
            // list had there.)
            let Some(gpu) = self.cbv_named(list, of, record, &mut words) else { continue };
            // SAFETY: an open list with the pipeline's root signature set; the address is in
            // a buffer that lives until the list has run (a host copy the list's refresh
            // holds, the list's own scratch or card copy, or the buffer of zeros).
            unsafe { self.sent.set(list, compute, param, Arg::Cbv, gpu) };
            self.replay.args.push((param, gpu));
        }
        let after = counts(&self.promoted_kept);
        self.keep_cbvs(compute, promoted, records, words, std::array::from_fn(|k| after[k] - before[k]));
        words
    }

    /// The host address of `len` bytes of constants at title address `address` that lie in the fed
    /// heap where a root view can begin, and the rows of 16 bytes between it and them (0 but where
    /// the stage's code adds the `rows`); the list's read of them is noted. None: bytes elsewhere,
    /// or where no view begins, or with no room for a view's 256 bytes.
    #[inline]
    pub(super) fn cbv_where_it_lies(&mut self, list: &HostList, address: u64, len: u64, rows: bool) -> Option<(u64, u32)> {
        let at = self.promoted_kept.cbv_place(address, len, rows)?;
        crate::heapfeed::copy_holding(address, len)?.refresh(list, address, len, Ask::sized(Who::TableCbv, len));
        Some(at)
    }

    /// Where a constant view of `size` bytes at title address `address` reads; `rows`: the
    /// stage's code adds the view's rows, so it may be bound below its bytes.
    fn promoted_cbv(&mut self, list: &HostList, address: u64, size: u32, rows: bool) -> Bound {
        // 2026-12-18. Bytes the list bound before: there again ([`Kept`]). (Kept below their
        // first byte: for a stage that adds the rows.)
        let range = (address, size);
        // (2026-12-18: with `keep_past_writes`, in one of two maps. 2026-12-28: in either, where the
        // stage can take it: bytes kept below their first byte for one that adds the rows hid the copy
        // made for one that does not, which was made again at every bind.)
        let of = &self.promoted_kept;
        let taken = |kept: &&u64| rows || **kept & 0xFF == 0;
        let kept = of.lying.get(&range).filter(taken).or_else(|| of.ranges.get(&range).filter(taken));
        if let Some(&kept) = kept {
            self.promoted_kept.counts[KEPT] += 1;
            self.promoted_kept.sure += 1;
            return Bound::At(kept & !0xFF, (kept & 0xFF) as u32);
        }
        // Bytes of the fed heap on 256 bytes with the view's room: bound where they lie, as
        // `table_constants` answers for them with no heap view, but with no count taken of
        // the feed's copy or its buffer (the feed holds both for the run,
        // `crate::heapfeed::copy_holding`: a count every recording thread would move).
        // And, for a stage that adds the rows, bytes of the fed heap off 256 bytes: bound
        // where they lie too, at the 256 bytes below them with the rows between (the card
        // reads the bytes the unpromoted read finds through the heap view; nothing is copied).
        let len = u64::from(size);
        if let Some((gpu, below)) = self.cbv_where_it_lies(list, address, len, rows) {
            let kept = &mut self.promoted_kept;
            kept.sure += 1;
            if keep_past_writes() { &mut kept.lying } else { &mut kept.ranges }.insert(range, gpu | u64::from(below));
            return Bound::At(gpu, below);
        }
        let mut filled = 0;
        match table_constants(list, None, &mut self.memo, address, size, Some(&mut filled)) {
            Some(Constants::At(..)) if filled != 0 => {
                self.promoted_kept.counts[FILLED] += 1;
                self.promoted_kept.counts[FILLED_BYTES] += len;
                self.promoted_kept.ranges.insert(range, filled);
                self.promoted_kept.sure += 1;
                Bound::At(filled, 0)
            }
            // SAFETY: a live buffer.
            Some(Constants::At(buffer, offset)) => Bound::At(unsafe { buffer.GetGPUVirtualAddress() } + offset, 0),
            // (Never the heap view: none was offered.)
            Some(Constants::InHeap(_)) | None => Bound::Missed,
        }
    }

    /// 2026-12-22. Where a constant view of `size` bytes at title address `address` reads for
    /// a stage whose code reads it, at offsets fixed in the code, up to `need` bytes (more
    /// than `size`, on 256 bytes: [`fixed_cbv_padding`]): in a copy of its own with zeros after
    /// the view's bytes, as the console reads past a view's end. Bound where they lie, or in
    /// a copy of the view's own 256 bytes, such reads went on into what lay behind the view:
    /// another object's constants, others every frame (`CMAC_PROMOTED_CBV_BOUNDS`).
    ///
    /// The bytes come from where [`table_constants`] has them, by its tests in its order:
    /// copied on the card where the card holds their truth (the card's own part of the fed
    /// heap, what flights write, memory the GPU owns; [`Self::padded_on_card`]), else filled
    /// from title memory into the list's upload memory when it is submitted or closed. That
    /// fill is the one answer a list keeps ([`Kept::padded`], by the bytes and the reads'
    /// end), as [`Self::promoted_cbv`] keeps its own.
    fn padded_cbv(&mut self, list: &HostList, address: u64, size: u32, need: u64) -> Bound {
        let key = (address, size, need as u32);
        if let Some(&gpu) = self.promoted_kept.padded.get(&key) {
            self.promoted_kept.counts[KEPT] += 1;
            self.promoted_kept.sure += 1;
            return Bound::At(gpu, 0);
        }
        self.promoted_kept.counts[PADDED] += 1;
        let len = u64::from(size);
        let (first, last) = (address as usize, address as usize + size as usize);
        // The card's own part of the fed heap is not in title memory: copied on the card, or
        // zeros (never the fill below). The rest of the fed heap is title memory's.
        // (2026-12-28: lent, not counted, here and below, `Memo::find_held`.)
        if crate::heapfeed::holds(address, len)
            && let Some(shadow) = self.memo.find_held(address, len, super::Asker::Constants)
            && shadow.fed()
            && crate::heapfeed::touches_cards_own(address, len)
        {
            return self.padded_on_card(list, &shadow, address, size, need).unwrap_or(Bound::Missed);
        }
        if crate::host::late()
            && crate::host::flights_write(first, last)
            && let Some(shadow) = self.memo.find_held(address, len, super::Asker::Constants)
            && !shadow.writes_stay()
            && crate::host::flights_write_only(&shadow, first, last)
            && let Some(bound) = self.padded_on_card(list, &shadow, address, size, need)
        {
            return bound;
        }
        if (crate::regions::owned(first, size as usize) || crate::pieces::holds(address, len))
            && let Some(shadow) = self.memo.find_held(address, len, super::Asker::Constants)
            && shadow.owned()
            && let Some(bound) = self.padded_on_card(list, &shadow, address, size, need)
        {
            return bound;
        }
        if crate::rev5::bindings() && crate::pieces::holds(address, len) {
            super::piece_view_missing(false);
            return Bound::Missed;
        }
        if crate::regions::touches_owned(first, size as usize) {
            crate::regions::refused(crate::regions::Refused::Constants, first, size as usize);
        }
        let Some((_, _, gpu, to)) = list.scratch_view(need) else {
            return Bound::Missed;
        };
        // SAFETY: `need` fresh bytes of the list's upload memory, which it holds until its
        // reset; the fill at its close writes the first `size` of them.
        unsafe { std::ptr::write_bytes(to.add(size as usize), 0, (need - len) as usize) };
        list.defer_fill(to, address as *const u8, size as usize, crate::host::StepFrom::FillTable);
        self.promoted_kept.padded.insert(key, gpu);
        self.promoted_kept.sure += 1;
        Bound::At(gpu, 0)
    }

    /// 2026-12-22. [`Self::padded_cbv`] of bytes whose truth is in the card buffer of the host
    /// copy `shadow`: read on the CPU from a piece's system copy where no program writes the
    /// piece (as `piece_constants` reads one), else copied on the card in the list's order
    /// with zeros after them (`HostList::card_padded`, on 256 bytes). None where neither can
    /// be had. Not kept: each is the bytes as they are where the list stands.
    fn padded_on_card(
        &mut self,
        list: &HostList,
        shadow: &std::sync::Arc<crate::shadow::Shadow>,
        address: u64,
        size: u32,
        need: u64,
    ) -> Option<Bound> {
        let len = u64::from(size);
        shadow.refresh(list, address, len, Ask::sized(Who::TableCbv, len));
        if shadow.pieces_buffer()
            && let Some(piece) = crate::pieces::ConstantRead::find(address, size as usize)
            && let Some((_, _, gpu, to)) = list.scratch_view(need)
        {
            // SAFETY: `need` fresh bytes of the list's upload memory, which it holds until its
            // reset.
            let into = unsafe { std::slice::from_raw_parts_mut(to, need as usize) };
            into[size as usize..].fill(0);
            if piece.copy(&mut into[..size as usize]).is_some() {
                return Some(Bound::At(gpu, 0));
            }
        }
        let gpu = list.card_padded(shadow, address, len, need)?;
        self.promoted_kept.counts[PADDED_CARD] += 1;
        Some(Bound::At(gpu, 0))
    }
}

/// 2026-12-22. The end of the bytes a stage's code reads, at offsets fixed in it, of the
/// constant view at `entry` of the table in root parameter `slot`, from the translation's
/// `constant_reads` (which names a view by its dword in the table: eight an entry); 0 where it
/// reads none so. Kept with the stage's promoted view when its pipeline is laid out
/// (`pipeline::host::Stage::promoted_cbvs`).
pub(crate) fn fixed_end(reads: &[(u8, u32, u32, u32)], slot: u8, entry: u32) -> u32 {
    let Some(dword) = entry.checked_mul(8) else {
        return 0;
    };
    reads.iter().find(|r| (r.0, r.1) == (slot, dword)).map_or(0, |r| r.2)
}

/// 2026-12-22. The bytes a promoted constant view of `size` bytes is bound with where its
/// stage's code reads it up to byte `end` at fixed offsets ([`fixed_end`]): `end` on 256
/// bytes where the reads pass the view's own bytes and stay inside the 64 KiB a root constant
/// view shows; none where they end inside the view (it is bound as it was). A fixed offset can
/// be inside that window and outside this draw's view.
pub(super) fn fixed_cbv_padding(end: u32, size: u32) -> Option<u64> {
    (end > size && end <= 0x1_0000).then(|| u64::from(end).next_multiple_of(256))
}

/// Whether a view of `len` bytes that lies `past` bytes past 256 bytes of its buffer, `offset`
/// bytes into the buffer, may be bound at those 256 bytes with its rows added by the code: on
/// 16 bytes (a row), with the 256 bytes below it in the buffer, and ending within the 64 KiB
/// a constant buffer view may show.
fn below_fits(past: u64, offset: u64, len: u64) -> bool {
    past.is_multiple_of(16) && past <= offset && past + len <= 1 << 16
}
#[cfg(test)]
mod tests {
    use super::super::{At, Placed, Source, State};
    use super::{Kept, below_fits, in_a_row, meets};

    // 2026-12-19. A bundle whose slots lie in a row is bound at the first of them, with no
    // slot taken; any other order, a gap or a slot twice is copied into a run of its own.
    #[test]
    fn a_bundle_is_bound_where_its_slots_lie_only_when_they_lie_in_a_row() {
        assert_eq!(in_a_row(&[7]), Some(7));
        assert_eq!(in_a_row(&[300_000, 300_001, 300_002]), Some(300_000));
        assert_eq!(in_a_row(&[]), None);
        assert_eq!(in_a_row(&[7, 9]), None, "a gap");
        assert_eq!(in_a_row(&[8, 7]), None, "another order");
        assert_eq!(in_a_row(&[7, 7]), None, "a slot twice");
        assert_eq!(in_a_row(&[u32::MAX, 0]), None, "no wrap");
    }

    // 2026-12-19. When a list takes a new batch of slots for bundles, what it left uncut of
    // the batch before is taken out of its holds and given back, not held unused until the
    // list has run; the runs cut before stay held.
    #[test]
    fn a_batchs_uncut_tail_is_given_back_before_the_next_batch_and_its_runs_stay_held() {
        use super::Bundles;
        let heap = 0x1000usize;
        let mut b = Bundles::default();
        let mut dynamic = vec![(heap, 10u32, 16u32), (heap, 200, 64)];
        b.free = (heap, 200..264);
        assert_eq!(b.cut(heap, 60), Some(200));
        // Four left, too few for a run of five: they go back, the 60 cut stay held.
        assert_eq!(b.cut(heap, 5), None);
        assert_eq!(b.untaken_tail(&mut dynamic), Some((heap, 260, 4)));
        assert_eq!(dynamic, vec![(heap, 10, 16), (heap, 200, 60)]);
        assert_eq!(b.cut(heap, 1), None, "nothing is left to cut");
        assert_eq!(b.untaken_tail(&mut dynamic), None, "given back once");
        // A batch nothing was cut from goes back whole.
        dynamic.push((heap, 400, 64));
        b.free = (heap, 400..464);
        assert_eq!(b.untaken_tail(&mut dynamic), Some((heap, 400, 64)));
        assert_eq!(dynamic, vec![(heap, 10, 16), (heap, 200, 60)]);
        // A leftover no hold ends is not given back (nothing is given back twice).
        b.free = (heap, 30..40);
        assert_eq!(b.untaken_tail(&mut dynamic), None);
        assert_eq!(dynamic, vec![(heap, 10, 16), (heap, 200, 60)]);
        b.free = (0x2000, 200..260);
        assert_eq!(b.untaken_tail(&mut dynamic), None, "another heap's");
    }

    // 2026-12-18. `CMAC_PROMOTE_KEEP_PAST_CHANGES`: a kept answer is dropped by a change of
    // host copies only where the change's span meets the answer's bytes.
    #[test]
    fn a_change_meets_an_answer_only_where_their_bytes_overlap() {
        let range = (0x1000u64, 0x100u32);
        assert!(meets(range, &[(0x1000, 0x1100)]));
        assert!(meets(range, &[(0, 0x1001)]), "its first byte");
        assert!(meets(range, &[(0x10FF, 0x2000)]), "its last byte");
        assert!(meets(range, &[(0x1040, 0x1041)]), "inside it");
        assert!(meets(range, &[(0, 8), (0x1080, 0x1090)]), "any of them");
        assert!(!meets(range, &[(0, 0x1000)]), "ends where it begins");
        assert!(!meets(range, &[(0x1100, 0x2000)]), "begins where it ends");
        assert!(!meets(range, &[]));
        assert!(meets((u64::MAX - 4, 16), &[(u64::MAX - 1, u64::MAX)]), "no wrap of the end");
    }

    // 2026-12-18. `CMAC_PROMOTE_BUNDLE`: a run a list filled is the one for a bind of the
    // very slots it was filled from, in their order, in that heap, and for no other; runs
    // are cut from the slots the list took; and nothing is left once the list's dynamic
    // slots are given back.
    #[test]
    fn a_bundles_run_is_found_again_only_for_the_same_slots_of_the_same_heap_in_their_order() {
        use super::Bundles;
        let mut b = Bundles::default();
        let (heap, slots) = (0x1000usize, [7u32, 9, 9, 300_000]);
        let hash = Bundles::hash(heap, &slots);
        assert_eq!(b.find(hash, heap, &slots), None);
        b.keep(hash, heap, &slots, 131_100);
        assert_eq!(b.find(hash, heap, &slots), Some(131_100));
        // Another order, another heap, fewer slots: each another run's.
        let other = [9u32, 7, 9, 300_000];
        assert_eq!(b.find(Bundles::hash(heap, &other), heap, &other), None);
        assert_eq!(b.find(Bundles::hash(0x2000, &slots), 0x2000, &slots), None);
        assert_eq!(b.find(Bundles::hash(heap, &slots[..3]), heap, &slots[..3]), None);
        // And never by the hash alone.
        assert_eq!(b.find(hash, heap, &other), None);
        assert_eq!(b.find(hash, 0x2000, &slots), None);
        b.keep(Bundles::hash(heap, &other), heap, &other, 131_104);
        assert_eq!(b.find(Bundles::hash(heap, &other), heap, &other), Some(131_104));
        assert_eq!(b.find(hash, heap, &slots), Some(131_100));
        // Runs are cut from what the list took of that heap, while it lasts.
        assert_eq!(b.cut(heap, 4), None);
        b.free = (heap, 200..264);
        assert_eq!(b.cut(heap, 60), Some(200));
        assert_eq!(b.cut(heap, 5), None, "four are left");
        assert_eq!(b.cut(0x2000, 2), None, "another heap's slots");
        assert_eq!(b.cut(heap, 4), Some(260));
        assert_eq!(b.cut(heap, 1), None);
        // Emptied with the list's dynamic slots: nothing is found again. (2026-12-22: nor a raw
        // view made for a typed one, whose slot is given back too.)
        b.twins.insert((heap, 9), 131_200);
        b.clear();
        assert!(b.twins.is_empty());
        assert_eq!(b.find(hash, heap, &slots), None);
        assert_eq!(b.cut(heap, 1), None);
    }

    // 2026-12-18. Bytes off 256 bytes are bound at the 256 bytes below them only where the
    // code's rows can say how far past they lie (on 16 bytes), those 256 bytes are in the
    // buffer, and the view still ends within the 64 KiB a constant buffer view shows.
    #[test]
    fn bytes_off_256_are_bound_below_them_only_on_a_row_in_the_buffer_within_64_kib() {
        assert!(below_fits(16, 16, 64));
        assert!(below_fits(240, 0x1_00F0, 256));
        assert!(!below_fits(8, 264, 64), "not on a row");
        assert!(!below_fits(24, 280, 64), "not on a row");
        assert!(!below_fits(16, 0, 64), "the 256 bytes below are before the buffer");
        assert!(below_fits(240, 240, (1 << 16) - 240));
        assert!(!below_fits(240, 240, (1 << 16) - 239), "past 64 KiB with its rows");
    }

    // 2026-12-22. A promoted constant view is bound in a copy with zeros after its bytes
    // exactly where its stage's fixed reads pass the bytes this draw's view has: up to the
    // reads' end on 256 bytes.
    #[test]
    fn promoted_cbv_padding_follows_the_bound_view_and_fixed_read_end() {
        use super::{fixed_cbv_padding, fixed_end};
        let reads: [(u8, u32, u32, u32); 4] = [(1, 16, 16, 0), (2, 8, 256, 0), (2, 16, 260, 0), (2, 24, 65536, 0)];
        let padding = |slot: u8, entry: u32, size: u32| fixed_cbv_padding(fixed_end(&reads, slot, entry), size);
        assert_eq!(padding(2, 2, 256), Some(512));
        assert_eq!(padding(2, 2, 260), None);
        assert_eq!(padding(2, 1, 16), Some(256));
        assert_eq!(padding(1, 2, 16), None);
        assert_eq!(padding(2, 3, 32), Some(65536));
        assert_eq!(padding(2, 4, 32), None);
        assert_eq!(padding(2, u32::MAX, 16), None);
        // (Ours.) The entry, not the dword; no fixed read, or the guard off, is the end 0;
        // and past the 64 KiB a root view shows nothing is copied (such a program runs
        // unpromoted, `crate::shader_cache`).
        assert_eq!(fixed_end(&reads, 2, 16), 0);
        assert_eq!(fixed_end(&reads, 2, 2), 260);
        assert_eq!(fixed_cbv_padding(0, 32), None);
        assert_eq!(fixed_cbv_padding(0x1_0010, 32), None);
        assert_eq!(fixed_cbv_padding(33, 32), Some(256));
    }

    // 2026-12-22. Such a copy is kept by the view's bytes and the end of the reads it was made
    // for, apart from the answers kept by the bytes alone: a stage that reads the same view
    // further never finds a shorter copy, and the copy goes when those answers go.
    #[test]
    fn a_padded_copy_of_a_constant_view_is_kept_by_its_bytes_and_the_end_of_its_reads() {
        let mut kept = Kept::default();
        kept.bind(false);
        kept.ranges.insert((0x1000, 16), 0x5000);
        kept.padded.insert((0x1000, 16, 256), 0x6000);
        assert_eq!(kept.padded.get(&(0x1000, 16, 512)), None, "read further: another copy");
        assert_eq!(kept.padded.get(&(0x1000, 16, 256)), Some(&0x6000));
        assert_eq!(kept.ranges.get(&(0x1000, 16)), Some(&0x5000), "the view's own bytes, kept apart");
        kept.bind(true);
        kept.bind(false);
        assert!(kept.padded.is_empty() && kept.ranges.is_empty(), "none outlives a bind that may write");
        kept.padded.insert((0x1000, 16, 256), 0x6000);
        kept.moved(false, 0, 1);
        assert!(kept.padded.is_empty(), "another list's");
    }

    // 2026-12-18. What a list kept of its promoted constant views serves the binds up to
    // and with one that may write buffers on the card, and none after it; and nothing is
    // left of it once it is cleared.
    #[test]
    fn what_a_list_kept_of_its_constant_views_goes_after_a_bind_that_may_write() {
        let mut kept = Kept::default();
        kept.bind(false);
        kept.ranges.insert((0x1000, 64), 0x5000);
        kept.bind(false);
        assert_eq!(kept.ranges.get(&(0x1000, 64)), Some(&0x5000));
        // (2026-12-18, `CMAC_PROMOTE_KEEP_PAST_WRITES`: an answer in the fed heap, kept apart.)
        kept.lying.insert((0x9000, 64), 0x7000);
        // The writing bind itself reads what stood before its writes.
        kept.bind(true);
        assert_eq!(kept.ranges.len(), 1);
        kept.ranges.insert((0x2000, 64), 0x6000);
        kept.bind(false);
        assert!(kept.ranges.is_empty(), "neither what stood before the write nor what the writing bind found");
        assert_eq!(kept.lying.get(&(0x9000, 64)), Some(&0x7000), "bytes of the fed heap lie where they lay");
        kept.ranges.insert((0x3000, 64), 0x7000);
        kept.bind(false);
        assert_eq!(kept.ranges.len(), 1);
        // (Another list, or changes of host copies not looked at: those go too.)
        kept.moved(false, 0, 1);
        assert!(kept.lying.is_empty() && kept.ranges.is_empty());
        kept.lying.insert((0x9000, 64), 0x7000);
        kept.ranges.insert((0x3000, 64), 0x7000);
        kept.at = ((7, 1), 2, 3);
        kept.wrote = true;
        kept.clear();
        assert!(kept.ranges.is_empty() && kept.lying.is_empty() && !kept.wrote && kept.at == Default::default());
        // (2026-12-18: the same of what it kept of its raw root views.)
        kept.raws.insert((0x1000, 16), 0x5008);
        kept.bind(true);
        assert_eq!(kept.raws.get(&(0x1000, 16)), Some(&0x5008));
        kept.bind(false);
        assert!(kept.raws.is_empty());
        kept.raws.insert((0x1000, 16), 0x5008);
        kept.moved(false, 0, 1);
        assert!(kept.raws.is_empty(), "another list's answers");
        kept.raws.insert((0x1000, 16), 0x5008);
        kept.clear();
        assert!(kept.raws.is_empty());
    }

    // 2026-12-28. Where a buffer object's bytes are bound stands while no write lock on an object
    // opens, past a bind that may write buffers, and goes with the list; and whoever remembers a bind
    // by [`Kept::stands`] is told of either.
    #[test]
    fn an_answer_for_a_buffer_object_stands_until_a_write_lock_opens() {
        let mut kept = Kept::default();
        kept.locks_opened(3);
        kept.objects.insert((0x1000, 16), 0x5008);
        let stands = kept.stands();
        kept.bind(true);
        kept.bind(false);
        kept.locks_opened(3);
        assert_eq!((kept.objects.len(), kept.stands()), (1, stands));
        kept.locks_opened(4);
        assert!(kept.objects.is_empty() && kept.stands() != stands, "a lock opened");
        kept.objects.insert((0x1000, 16), 0x5008);
        let stands = kept.stands();
        kept.moved(false, 0, 1);
        assert!(kept.objects.is_empty() && kept.stands() != stands, "another list's");
    }

    // 2026-12-18. A view bound as a table of one view is at the slot the list the stage
    // reads has for its entry: the table's standing list or the stage's own copy, never an
    // entry past either, a table the bind placed no list for, or a list no longer made.
    #[test]
    fn a_promoted_table_views_slot_is_the_word_of_the_list_the_stage_reads() {
        let mut state = State::default();
        let at = At::Persistent(8);
        let built = state.built_mut(true, at);
        built.made = true;
        built.words.extend([5, 6, 7]);
        state.scratch.words.extend([0, 0, 0, 40, 41, 99]);
        state.scratch.starts = vec![
            Placed { slot: 1, source: Source::Table(at), len: 3, chunk: 77, offset: 640 },
            Placed { slot: 0, source: Source::Own(3), len: 2, chunk: 77, offset: 32 },
        ];
        assert_eq!(state.listed_word(true, 1, 2), Some(7));
        assert_eq!(state.listed_word(true, 1, 3), None);
        assert_eq!(state.listed_word(true, 0, 0), Some(40));
        assert_eq!(state.listed_word(true, 0, 1), Some(41));
        assert_eq!(state.listed_word(true, 0, 2), None, "past the stage's own list, though words follow");
        assert_eq!(state.listed_word(true, 2, 0), None);
        state.built_mut(true, at).made = false;
        assert_eq!(state.listed_word(true, 1, 2), None);
    }
}
