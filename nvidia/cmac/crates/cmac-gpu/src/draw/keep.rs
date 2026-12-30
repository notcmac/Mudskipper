//! The bind of a stage by what the list remembers of its last one (`crate::nativekeep`,
//! `CMAC_NATIVE_KEEP`; 2026-12-28).
//!
//! [`State::bind_kept`] goes through the stage's plan, works out the entries that say something else
//! than at its last bind, and leaves its root arguments for [`State::set_direct`]. Where it can not
//! be bound so, nothing is set, nothing is remembered, and the stage is bound as any other.

use windows::Win32::Graphics::Direct3D12::D3D12_GPU_DESCRIPTOR_HANDLE;

use cmac_shader::emit::{BYTES_IN_HEAP, CONSTANTS_IN_HEAP};

use super::direct::Found;
use super::promoted::{PROMOTED_ROWS_WORDS, fixed_cbv_padding};
use super::replay::Named;
use super::{
    Arg, Ask, At, Counts, Own, PACKED_SLOT_MASK, Placed, Reads, Root, Source, State, TableSlot, Who, bytes_word, entries_in, entry_kind,
    pack_staged_word, snapped, stand_snapshot, strip_table_word_shift,
};
use crate::descriptor::host::HostHeap;
use crate::descriptor::{self, Heap, stage as staged};
use crate::host::HostList;
use crate::nativebind::Known;
use crate::nativekeep::Road;
use crate::nativekeep::{Layout, Of, Table, Tally, Unsure, Use, Why};
use crate::object::This;
use crate::pipeline::host::Stage;
use crate::tablefill::{self, Described, INDEX};
use crate::tabletold::Line;

/// The stages a list remembers, each at the one place its number falls on.
/// (With 64 a fifth of all binds found another stage's there, or none of their list.)
const MEMOS: usize = 256;

/// What the lists under way remember, one of these for each. Nothing in it is of use to another list,
/// so it goes from a list that closes to the next that binds: the last one given back first, which the
/// processor still has at hand. (Kept by every draw state for itself it was some 300 KB each, of 128
/// states and more, and a busy frame made and freed those of the states above
/// `crate::list::SPARE_STATES_MOST`, a few hundred pieces of memory each.)
pub(super) struct Memos {
    /// The list's own number here (`Room::turn`), never one another list had.
    turn: u64,
    at: Vec<Memo>,
}

/// [`Memos`] no list has, at most [`SPARE_MOST`].
static SPARE: std::sync::Mutex<Vec<Box<Memos>>> = std::sync::Mutex::new(Vec::new());
const SPARE_MOST: usize = 64;

impl Memos {
    fn taken() -> Box<Memos> {
        static TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let spare = SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let mut memos = spare.unwrap_or_else(|| Box::new(Memos { turn: 0, at: std::iter::repeat_with(Memo::default).take(MEMOS).collect() }));
        memos.turn = TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        memos
    }

    fn given_back(self: Box<Memos>) {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        if spare.len() < SPARE_MOST {
            spare.push(self);
        } else {
            // (Freed with the lock let go.)
            drop(spare);
            drop(self);
        }
    }
}

/// Lets go of all that no list has (the commit valve, `crate::list::let_go_idle_lists`).
pub(crate) fn let_go_spare() {
    let spare = std::mem::take(&mut *SPARE.lock().unwrap_or_else(|e| e.into_inner()));
    drop(spare);
}

/// The memory and the slots a list has given out are the same while this is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Room {
    /// [`Memos::turn`]; 0: none.
    turn: u64,
    part: u64,
    list: u64,
    live: u64,
    heap: usize,
}

/// What one entry said at the stage's last bind, and what came of it.
#[derive(Clone, Copy, Default)]
struct Had {
    /// (Of a table with no lines: nothing.)
    line: Line,
    /// The root argument; of a view in a row of views, its slot; of a word, nothing.
    value: u64,
    /// Its bits among the stage's shifts, or in its word of the stage's rows.
    more: u32,
    /// Where its line was among the table's.
    next: u16,
    /// It holds for a later bind too.
    sure: bool,
}

impl Had {
    /// Whether `line` (none: the table's layout does not name the entry) is the one the entry was
    /// last worked out by. (An answer found by a record since leaves it as it was: [`Stand`].)
    /// (No line of an entry is the default one, which no entry has.)
    #[inline]
    fn says(&self, line: Option<Line>) -> bool {
        line.unwrap_or_default() == self.line
    }
}

/// What the answers remembered of a table's entries are to the table bound there now. It alone says
/// whether an entry is left as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stand {
    /// Found the way this table is gone through: by the lines of a filled one, each for the line it
    /// was found by; or by the records of this very table, not written since.
    Same,
    /// They would pass for that, but were found the other way, from a table bound in between. With
    /// their place in `Tally::crossed`.
    Crossed(usize),
    /// Of another table.
    Other,
}

impl Stand {
    /// Whether an entry with the answer `had` is left as it is. `holds`: what the answer rests on
    /// stands (the list's slots or its addresses and, by lines, its line).
    #[inline]
    fn leaves(self, had: &Had, holds: bool) -> bool {
        matches!(self, Stand::Same) && holds && had.sure
    }

    /// [`Self::leaves`] at the entry's turn: counted.
    #[inline]
    fn passes(self, had: &Had, holds: bool, tally: &mut Tally) -> bool {
        let leaves = self.leaves(had, holds);
        tally.same += u32::from(leaves);
        if let Stand::Crossed(way) = self
            && holds
            && had.sure
        {
            tally.crossed[way] += 1;
        }
        leaves
    }
}

/// A table kept from frame to frame, as its entries were read.
///
/// 2026-12-29. A stage can meet such a table and a filled one by turns at one place of a list. What
/// is remembered of the entries ([`Had`]) is of the table bound last alone: a kept table that comes
/// back after a filled one, and a filled one with the lines of a fill before a kept one, were each
/// taken for unchanged, and the stage kept a view of the table in between.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct TableHad {
    table: u64,
    writes: u64,
    sure: bool,
    /// The entries' answers were found by the lines of a filled table, bound here after this one.
    lines: bool,
}

impl TableHad {
    /// A filled table is gone through by its lines now.
    #[inline]
    fn by_lines(&mut self) -> Stand {
        self.sure = false;
        if std::mem::replace(&mut self.lines, true) { Stand::Same } else { Stand::Crossed(1) }
    }

    /// The table at `table` is gone through by its records now. `writes`: the count of the title's
    /// writes into it; none for a filled one no lines were told of, which nothing makes known again.
    #[inline]
    fn by_records(&mut self, table: u64, writes: Option<u64>) -> Stand {
        let again = writes.is_some_and(|writes| (self.table, self.writes) == (table, writes));
        let lines = std::mem::take(&mut self.lines);
        // (No kept table is at 0.)
        (self.table, self.writes) = writes.map_or((0, 0), |writes| (table, writes));
        self.sure = false;
        match (again, lines) {
            (true, false) => Stand::Same,
            (true, true) => Stand::Crossed(0),
            (false, _) => Stand::Other,
        }
    }

    /// Whether the kept table at `table`, of `writes` writes, is the one gone through last, with an
    /// answer for every entry that holds.
    #[inline]
    fn whole(&self, table: u64, writes: u64) -> bool {
        self.sure && !self.lines && (self.table, self.writes) == (table, writes)
    }
}

/// What a list remembers of a stage.
#[derive(Default)]
pub(super) struct Memo {
    /// The stage's number (`Layout::number`); 0: none.
    of: u32,
    room: Room,
    counts: Counts,
    /// `promoted::Kept::stands` then.
    stands: u64,
    tables: Vec<TableHad>,
    uses: Vec<Had>,
    /// The stage's own lists, where they lie and the slot of the view they are read through.
    words: Vec<u32>,
    chunk: usize,
    offset: u64,
    view: u32,
    /// The first slot of its row of views.
    row: u32,
}

/// What a bind rests on.
struct Bind<'a> {
    list: &'a HostList,
    heap: &'a Heap,
    host: &'a HostHeap,
    key: usize,
    now: Counts,
    null: u32,
    fed: Option<(u64, u64)>,
    stage: &'a Stage,
    compute: bool,
    /// The stage's code takes words without shifts.
    plain: bool,
    /// What was remembered of slots and words holds; and of addresses.
    slots: bool,
    addresses: bool,
    /// `CMAC_NATIVE_KEEP=check`.
    checks: bool,
    /// The stage's own number.
    of: u32,
}

impl Bind<'_> {
    /// Counts what came of an entry, for the check alone.
    #[inline]
    fn tell(&self, u: &Use, came: usize) {
        if self.checks {
            crate::nativekeep::of_kind(u.of, came);
        }
    }

    /// Counts how a line's word was found, for the check alone.
    #[inline]
    fn by(&self, road: Road) {
        if self.checks {
            crate::nativekeep::by_road(road);
        }
    }
}

/// A view table at a bind.
#[derive(Clone, Copy)]
struct Open {
    slot: u8,
    table: u64,
    /// Its first descriptor in the heap, and how many it can have there.
    first: u32,
    most: u32,
    /// The slots told are what a look gives now.
    same: bool,
}

/// What of the stage has to be written anew.
#[derive(Clone, Copy, Default)]
struct Fresh {
    words: bool,
    row: bool,
}

/// Ranges of the fed heap a bind reads, noted for the list together.
struct Ranges {
    n: usize,
    at: [(u64, u64); 32],
}

impl Ranges {
    fn new() -> Ranges {
        Ranges { n: 0, at: [(0, 0); 32] }
    }

    #[inline]
    fn push(&mut self, list: &HostList, range: (u64, u64)) {
        if self.n == self.at.len() {
            self.note(list);
        }
        self.at[self.n] = range;
        self.n += 1;
    }

    /// (As `State::stand_told` notes a table's: the copy asked once, the others under one hold.)
    fn note(&mut self, list: &HostList) {
        let ranges = &self.at[..std::mem::take(&mut self.n)];
        if let Some((&(at, len), others)) = ranges.split_first()
            && let Some(copy) = crate::heapfeed::copy_holding(at, len)
        {
            copy.refresh(list, at, len, Ask::sized(Who::TableSrv, len));
            if !others.is_empty() {
                crate::heapfeed::reads_all(list.fed_names(), others.iter().copied());
            }
        }
    }
}

/// The line of `entry` among `lines`: where it was the last time, else looked for; `next` is then its
/// place. None if the table's layout does not name the entry.
#[inline]
fn line_at(lines: &[Line], entry: u16, next: &mut u16) -> Option<Line> {
    let is = |l: &Line| l.entry() & INDEX == u32::from(entry);
    if let Some(line) = lines.get(usize::from(*next)).filter(|l| is(l)) {
        return Some(*line);
    }
    let at = lines.iter().position(is)?;
    *next = at as u16;
    Some(lines[at])
}

impl State {
    /// The list binds no more, or is cleared: what it remembers goes to the next.
    pub(super) fn give_back_kept(&mut self) {
        if let Some(memos) = self.kept_binds.take() {
            memos.given_back();
        }
    }

    /// Finds what `stage` is bound to (`Layout`), working out only what changed since its last bind
    /// in the list. Its root arguments are kept for [`Self::set_direct`], what its user data says
    /// goes into `made`, and its lists are written. With the answer: the view its lists are read
    /// through, if its code reads any.
    #[inline(never)]
    pub(super) fn bind_kept(
        &mut self,
        list: &HostList,
        stage: &Stage,
        of: &Layout,
        known: Known,
        compute: bool,
        made: &mut Vec<(u8, u32)>,
    ) -> Option<(Found, Option<D3D12_GPU_DESCRIPTOR_HANDLE>)> {
        let mut memos = self.kept_binds.take().unwrap_or_else(Memos::taken);
        let turn = memos.turn;
        let memo = &mut memos.at[of.number as usize % MEMOS];
        let mut tally = Tally::default();
        let found = self.find_kept(list, stage, of, known.plain_words, compute, (turn, &mut *memo), made, &mut tally);
        if found.is_err() {
            memo.of = 0;
            made.clear();
        }
        self.kept_binds = Some(memos);
        crate::nativekeep::counted(found.as_ref().err().copied(), tally);
        found.ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn find_kept(
        &mut self,
        list: &HostList,
        stage: &Stage,
        of: &Layout,
        plain: bool,
        compute: bool,
        (turn, memo): (u64, &mut Memo),
        made: &mut Vec<(u8, u32)>,
        tally: &mut Tally,
    ) -> Result<(Found, Option<D3D12_GPU_DESCRIPTOR_HANDLE>), Why> {
        let heap = match self.heaps[0] {
            0 => return Err(Why::Heap),
            h => descriptor::heap(h as This),
        };
        let host = heap.host().ok_or(Why::Heap)?;
        let key = std::ptr::from_ref(heap) as usize;
        // Every table first: nothing is asked for a stage that goes the other way for one of them.
        for t in &of.tables {
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(usize::from(t.slot)) else {
                return Err(Why::NotBound);
            };
            let at = self.table_slots[usize::from(compute)].get(usize::from(t.slot));
            if !at.is_some_and(|at| at.table == table && at.described != Described::None) {
                return Err(Why::NotTold);
            }
        }
        let (staged_here, now) = self.begin_views(list, host, key);
        if !staged_here {
            return Err(Why::Heap);
        }
        if of.addresses {
            self.promoted_kept.scope(list);
            // (The count `State::begin_views` read, before any view is asked.)
            self.promoted_kept.locks_opened(self.seen.opened);
        }
        let stands = self.promoted_kept.stands();
        let room = Room { turn, part: self.part, list: list.id(), live: self.live.serial(), heap: key };
        let null = host.title_null();
        if memo.of != of.number {
            *memo = Memo { of: of.number, words: std::mem::take(&mut memo.words), uses: std::mem::take(&mut memo.uses), tables: std::mem::take(&mut memo.tables), ..Memo::default() };
            memo.words.clear();
            memo.words.resize(usize::from(of.words), null);
            memo.uses.clear();
            memo.uses.resize(of.uses.len(), Had::default());
            memo.tables.clear();
            memo.tables.resize(of.tables.len(), TableHad::default());
        }
        let roomy = memo.room == room;
        tally.new = !roomy;
        let slots = roomy && memo.counts == now;
        tally.emptied = roomy && !slots;
        tally.moved = slots && of.addresses && memo.stands != stands;
        let b = Bind {
            list,
            heap,
            host,
            key,
            now,
            null,
            fed: crate::heapfeed::fed_range(),
            stage,
            compute,
            plain,
            slots,
            addresses: slots && memo.stands == stands,
            checks: crate::nativekeep::checking(),
            of: of.number,
        };
        let mut fresh = Fresh { words: !roomy, row: !roomy };
        let mut ranges = Ranges::new();
        for (t, had) in of.tables.iter().zip(&mut memo.tables) {
            let uses = usize::from(t.from)..usize::from(t.to);
            self.table_kept(&b, t, had, (&of.uses[uses.clone()], &mut memo.uses[uses]), &mut memo.words, (&mut fresh, &mut ranges, tally))?;
        }
        ranges.note(list);
        (memo.room, memo.counts, memo.stands) = (room, now, stands);

        // The root arguments, all of them: the list is sent those it does not have.
        let mut sets = std::mem::take(&mut self.scratch.direct);
        sets.clear();
        let (mut shifts, mut rows) = (0u32, [0u32; PROMOTED_ROWS_WORDS]);
        for (u, had) in of.uses.iter().zip(&memo.uses) {
            match u.of {
                Of::Word { .. } => {}
                Of::View { param, .. } => {
                    shifts |= had.more;
                    sets.push((param, Arg::Table, had.value));
                }
                Of::Bundled { .. } => shifts |= had.more,
                Of::Raw { param, .. } => {
                    shifts |= had.more;
                    sets.push((param, Arg::Srv, had.value));
                }
                Of::Constants { param, row, .. } => {
                    if had.more != 0 {
                        rows[usize::from(row / 8)] |= had.more;
                    }
                    sets.push((param, Arg::Cbv, had.value));
                }
            }
        }
        let bundled = self.row_kept(&b, of, memo, fresh.row);
        if let Ok(Some(set)) = bundled {
            sets.push(set);
        }
        self.scratch.direct = sets;
        bundled?;

        // Its lists: put again where a word of them is another.
        self.scratch.starts.clear();
        self.scratch.words.clear();
        let view = if of.words == 0 {
            made.extend(of.tables.iter().map(|t| (t.slot, 0)));
            None
        } else {
            if fresh.words {
                tally.wrote = true;
                (memo.chunk, memo.offset) = self.put(list, key, host, &memo.words).ok_or(Why::NoRoom)?;
                memo.view = *self.list_views.get(&(key, memo.chunk)).ok_or(Why::NoRoom)?;
            }
            for t in of.tables.iter().filter(|t| t.words != 0) {
                let offset = memo.offset + u64::from(t.word) * 4;
                made.push((t.slot, (offset * 8) as u32));
                // (For the tables read as root constant views, `State::bind_flat_tables`.)
                let source = Source::Own(usize::from(t.word));
                self.scratch.starts.push(Placed { slot: t.slot, source, len: usize::from(t.words), chunk: memo.chunk, offset });
            }
            Some(host.gpu_handle(memo.view))
        };
        // The samplers' tables, as with lists.
        for &n in &of.samplers {
            let table = &stage.plan.tables[usize::from(n)];
            if let Some(&Root::Table(at)) = self.roots_ref(compute).get(usize::from(table.slot)) {
                if heap.index(at).is_some() {
                    return Err(Why::Heap);
                }
                self.other_heaps_table(list, compute, at, &table.used);
            }
        }
        Ok((Found { shifts, rows }, view))
    }

    /// The stage's row of views: where it lies, made anew if a slot of it is another.
    fn row_kept(&mut self, b: &Bind, of: &Layout, memo: &mut Memo, fresh: bool) -> Result<Option<super::direct::Set>, Why> {
        let Some(bundle) = &b.stage.promoted_bundle else { return Ok(None) };
        if fresh {
            let mut slots = [b.null; cmac_shader::emit::BUNDLE_MOST + 16];
            let count = usize::from(bundle.count).min(slots.len());
            for (u, had) in of.uses.iter().zip(&memo.uses) {
                if let Of::Bundled { place, .. } = u.of
                    && let Some(at) = slots[..count].get_mut(usize::from(place))
                {
                    *at = had.value as u32;
                }
            }
            memo.row = self.bundle_run(b.key, b.host, &slots[..count]).ok_or(Why::NoRoom)?;
        }
        Ok(Some((bundle.param, Arg::Table, b.host.gpu_handle(memo.row).ptr)))
    }

    /// The entries of one table: those that changed, worked out.
    #[inline]
    fn table_kept(
        &mut self,
        b: &Bind,
        t: &Table,
        kept: &mut TableHad,
        (uses, had): (&[Use], &mut [Had]),
        words: &mut [u32],
        (fresh, ranges, tally): (&mut Fresh, &mut Ranges, &mut Tally),
    ) -> Result<(), Why> {
        let bound = &mut self.table_slots[usize::from(b.compute)][usize::from(t.slot)];
        let (table, described) = (bound.table, bound.described);
        // Whether what the list made ready for an entry still stands.
        let ready = |u: &Use| if u.of.by_address() { b.addresses } else { b.slots };
        if matches!(described, Described::Transient(_)) && !bound.built.told.is_empty() {
            let told = std::mem::take(&mut bound.built.told);
            let same = bound.built.told_under.0 == b.now.moved;
            let stand = kept.by_lines();
            let mut open = None;
            let most = entries_in(b.heap, table);
            // (A table at the heap's very end may hold fewer entries than another with these lines.)
            let whole = most > INDEX;
            let each = || -> Result<(), Why> {
                for (u, had) in uses.iter().zip(had) {
                    let line = line_at(&told, u.entry, &mut had.next);
                    if stand.passes(had, ready(u) && whole && had.says(line), tally) {
                        b.tell(u, 0);
                        continue;
                    }
                    let open = match open {
                        Some(open) => open,
                        None => *open.insert(Open {
                            slot: t.slot,
                            table,
                            first: b.heap.index(table).ok_or(Why::Heap)?,
                            most,
                            same,
                        }),
                    };
                    let unsure = self.entry_told(b, open, u, line, had, words, fresh, ranges)?;
                    had.sure = tally.worked(unsure);
                    b.tell(u, 2 - usize::from(had.sure));
                }
                Ok(())
            };
            let done = each();
            self.table_slots[usize::from(b.compute)][usize::from(t.slot)].built.told = told;
            return done;
        }
        // Not written since: nothing of it is read, so no hold of it is taken. (A rewrite still under way
        // counts at its end, and it is of draws recorded after this one.)
        if let Described::Persistent(i) = described
            && b.slots
            && (b.addresses || !t.addresses)
            && kept.whole(table, tablefill::writes(i))
        {
            tally.same += uses.len() as u32;
            if b.checks {
                uses.iter().for_each(|u| b.tell(u, 0));
            }
            return Ok(());
        }
        // (Not while the title rewrites that table: `crate::list::thin`.)
        let (reading, writes) = match described {
            Described::Persistent(i) => (crate::list::table_reading(i), tablefill::writes(i)),
            _ => (None, 0),
        };
        // (Only a table known by its count of writes is known again.)
        let stand = kept.by_records(table, matches!(described, Described::Persistent(_)).then_some(writes));
        let first = b.heap.index(table).ok_or(Why::Heap)?;
        let most = entries_in(b.heap, table);
        let mut sure = true;
        // Those bound by their address: by the records, under the hold of the table.
        for (u, had) in uses.iter().zip(&mut *had).filter(|(u, _)| u.of.by_address()) {
            if stand.passes(had, ready(u), tally) {
                b.tell(u, 0);
                continue;
            }
            let entry = u32::from(u.entry);
            let record = if entry < most { descriptor::read_record::<3>(table + u64::from(entry) * 32) } else { [0; 3] };
            let unsure = self.address_kept(b, u, record, None, had, ranges)?;
            had.sure = tally.worked(unsure);
            b.tell(u, 2 - usize::from(had.sure));
            sure &= had.sure;
        }
        let asked = |u: &Use, had: &Had| !(u.of.by_address() || stand.leaves(had, ready(u)));
        if let Some(plan) = t.plan.filter(|_| t.views && uses.iter().zip(&*had).any(|(u, had)| asked(u, had))) {
            let plan = &b.stage.plan.tables[usize::from(plan)];
            let at = match described {
                Described::Persistent(i) => At::Persistent(i),
                _ => At::Slot(t.slot),
            };
            let reads = Reads { named: &plan.named, bits: &plan.named_bits, picks: &[] };
            let _reading = self.list_kept(b, at, (table, first, described), writes, reads, reading)?;
            if b.checks && matches!(described, Described::Persistent(_)) {
                crate::nativekeep::met(b.list.id(), b.of, table, writes);
            }
            // The list is taken out of its place for all its entries, not looked for at each.
            let lent = self.lent.take().unwrap_or_default();
            let built = std::mem::replace(self.built_mut(b.compute, at), lent);
            let mut each = || -> Result<bool, Why> {
                let mut sure = true;
                for (u, had) in uses.iter().zip(&mut *had).filter(|(u, _)| !u.of.by_address()) {
                    if stand.passes(had, ready(u), tally) {
                        b.tell(u, 0);
                        continue;
                    }
                    let k = u32::from(u.entry);
                    let mut word = built.words.get(k as usize).copied().unwrap_or(b.null);
                    let mut unsure = built.owes(k).then_some(Unsure::Owed);
                    let alone = !matches!(u.of, Of::Word { alone: false, .. });
                    if alone && word & BYTES_IN_HEAP != 0 && built.bytes.contains(&(k as TableSlot)) {
                        let entry = built.at.get(k as usize).and_then(|&at| built.entries.get(usize::from(at).checked_sub(1)?)).copied();
                        let kind = entry_kind(entry.ok_or(Why::NotTold)?);
                        // (Where the list's making put the record, with `CMAC_STAND_SNAPSHOT`.)
                        let record_at = self.stand_snap.at(k, table + u64::from(k) * 32);
                        let holds;
                        (word, holds) = self.view_entry_kept(b.list, b.host, b.key, record_at, kind, b.now).ok_or(Why::NoRoom)?;
                        unsure = (!holds).then_some(Unsure::Bytes);
                    }
                    self.slot_kept(b, t.slot, u, word, had, words, fresh);
                    if b.checks {
                        had.line = Line::naming(descriptor::read_record::<3>(table + u64::from(k) * 32));
                    }
                    had.sure = tally.worked(unsure);
                    b.tell(u, 2 - usize::from(had.sure));
                    sure &= had.sure;
                }
                Ok(sure)
            };
            let all = each();
            self.lent = Some(std::mem::replace(self.built_mut(b.compute, at), built));
            sure &= all?;
        }
        kept.sure = sure && matches!(described, Described::Persistent(_));
        Ok(())
    }

    /// The list of a table with no lines told, standing, with what the stage reads made ready
    /// (`State::stage_lists`). `reading`: the hold that keeps the title from rewriting the table;
    /// it comes back where records may still be read in the table itself.
    fn list_kept<G>(
        &mut self,
        b: &Bind,
        at: At,
        (table, first, described): (u64, u32, Described),
        writes: u64,
        reads: Reads<'_>,
        reading: Option<G>,
    ) -> Result<Option<G>, Why> {
        if let Some(built) = self.built_ref_opt(b.compute, at)
            && built.made
            && built.words.len() >= reads.named.len()
            && (built.part, built.list, built.live, built.heap) == (self.part, b.list.id(), self.live.serial(), b.key)
            && built.writes == writes
            && built.counts == b.now
            && super::elide::owes_nothing(built, &reads)
        {
            self.stand_snap.none();
            return Ok(reading);
        }
        let lent = self.lent.take().unwrap_or_default();
        let mut built = std::mem::replace(self.built_mut(b.compute, at), lent);
        // (As `State::stage_lists` hands the hold on; without a snapshot it goes back to the caller,
        // who reads records where they lie.)
        let (reading, passed) = if stand_snapshot() { (None, reading) } else { (reading, None) };
        let mut snap = std::mem::take(&mut self.stand_snap);
        let stood = self.stand(b.list, b.host, b.heap, b.key, true, (table, first, described), b.now, reads, &mut built, (passed, &[], &mut snap));
        self.stand_snap = snap;
        self.lent = Some(std::mem::replace(self.built_mut(b.compute, at), built));
        stood.map(|()| reading).ok_or(Why::NoRoom)
    }

    /// One entry of a table whose lines are at hand (`line`: none where its layout does not name it),
    /// worked out.
    #[allow(clippy::too_many_arguments)]
    fn entry_told(
        &mut self,
        b: &Bind,
        open: Open,
        u: &Use,
        line: Option<Line>,
        had: &mut Had,
        words: &mut [u32],
        fresh: &mut Fresh,
        ranges: &mut Ranges,
    ) -> Result<Option<Unsure>, Why> {
        had.line = line.unwrap_or_default();
        let k = u32::from(u.entry);
        if u.of.by_address() {
            // The words that name the view (`super::Built::named_at`); zeros, which name none, past
            // the table's heap; and where no line says it, as they lie there.
            let (record, placed) = match line {
                _ if k >= open.most => ([0; 3], None),
                Some(line) if line.nothing() => ([0; 3], None),
                Some(line) => {
                    let [tag, ..] = descriptor::record_of(line.i, line.generation);
                    let placed = b.fed.filter(|_| line.constants()).map(|(start, _)| line.bytes(start));
                    ([tag as u32, line.i, line.generation], placed)
                }
                None => (descriptor::read_record::<3>(open.table + u64::from(k) * 32), None),
            };
            let unsure = self.address_kept(b, u, record, placed, had, ranges)?;
            return Ok(if line.is_none() { Some(Unsure::NoLine) } else { unsure });
        }
        // (One the table's layout does not name is null at every bind that finds no line of it.)
        let (word, unsure) = match line {
            None => (b.null, None),
            Some(line) => self.word_told(b, open, line, !matches!(u.of, Of::Word { alone: false, .. }), ranges)?,
        };
        self.slot_kept(b, open.slot, u, word, had, words, fresh);
        Ok(unsure)
    }

    /// The word a list has for the entry `line` tells of, its memory made ready, and what keeps that
    /// from holding for a later bind: by the questions `State::stand_told` asks. `alone`: for a use
    /// that takes a word as a slot alone.
    #[inline]
    fn word_told(&mut self, b: &Bind, open: Open, line: Line, alone: bool, ranges: &mut Ranges) -> Result<(u32, Option<Unsure>), Why> {
        let e = line.entry();
        if e & INDEX >= open.most || line.nothing() {
            b.by(Road::Null);
            return Ok((b.null, None));
        }
        let mut road = Road::Record;
        match line.kind() {
            Line::BYTES if !alone || line.constants() => {
                if let Some((start, _)) = b.fed {
                    let (address, len) = line.bytes(start);
                    if let Some(units) = b.host.heap_view(address, len) {
                        ranges.push(b.list, (address, u64::from(len)));
                        b.by(Road::Bytes);
                        return Ok((BYTES_IN_HEAP | units, None));
                    }
                }
            }
            Line::BYTES => road = Road::BytesAsked,
            Line::STAGED if open.same => {
                let (index, shift, texture) = line.slot();
                road = Road::Unnamed;
                if let Some(n) = staged::numbered(index)
                    && self.seen.named.test(n)
                {
                    if self.seen.ready(b.list, n, entry_kind(e), texture).is_some() {
                        b.by(Road::Slot);
                        return Ok((pack_staged_word(index, Some(shift), b.host), None));
                    }
                    road = Road::Unready;
                }
            }
            Line::STAGED => road = Road::Moved,
            _ => {}
        }
        b.by(road);
        self.word_asked(b, open, line, alone)
    }

    #[inline(never)]
    fn word_asked(&mut self, b: &Bind, open: Open, line: Line, alone: bool) -> Result<(u32, Option<Unsure>), Why> {
        let e = line.entry();
        let k = e & INDEX;
        let there = open.table + u64::from(k) * 32;
        let again;
        let whole = line.kind() != Line::RECORD && descriptor::words_alone(line.generation);
        let handle = if whole {
            again = descriptor::record_of(line.i, line.generation);
            snapped(&again)
        } else {
            there
        };
        // (Of a mip handle, the record may be another view's behind the same line. Any other names
        // the same view, and that view's slot is the list's while it stands, wherever it was found.)
        let other = (!line.names_its_view()).then_some(Unsure::Record);
        // A use that takes a slot alone gets a view of the bytes. That they are bytes of the fed heap a
        // line says itself, with nothing read again; the view's own memory is made ready as any's.
        let bytes = alone
            && line.kind() == Line::BYTES
            && b.fed.is_some_and(|(start, _)| {
                let (address, len) = line.bytes(start);
                b.host.heap_view(address, len).is_some()
            });
        if !whole && let Some(word) = if bytes { Some(b.null) } else { bytes_word(b.list, b.host, there) } {
            if !alone {
                return Ok((word, other));
            }
            let (word, holds) = self.view_entry_kept(b.list, b.host, b.key, handle, entry_kind(e), b.now).ok_or(Why::NoRoom)?;
            return Ok((word, other.or((!holds).then_some(Unsure::Bytes))));
        }
        let entry = self
            .list_entry(b.list, Some(open.first + k), b.host, b.key, true, handle, entry_kind(e), true, None)
            .ok_or(Why::NoRoom)?;
        // Constants copied when they were asked for are of that point of the list; those the card
        // reads in place, and none at all, are the same at every bind.
        let lies = entry.own != Own::Place
            || entry.word & CONSTANTS_IN_HEAP != 0
            || whole && descriptor::constants_in(line.i, line.generation).is_some_and(|(address, size)| address == 0 || size == 0);
        Ok((entry.word, other.or(entry.owed.then_some(Unsure::Owed)).or((!lies).then_some(Unsure::Copied))))
    }

    /// A use of an entry by its slot, or by its word in the stage's lists: what comes of `word`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn slot_kept(&mut self, b: &Bind, slot: u8, u: &Use, word: u32, had: &mut Had, words: &mut [u32], fresh: &mut Fresh) {
        let place = match u.of {
            Of::Word { at, .. } => {
                let word = if b.plain { strip_table_word_shift(word) } else { word };
                let at = &mut words[usize::from(at)];
                fresh.words |= *at != word;
                *at = word;
                return;
            }
            Of::View { place, .. } => place,
            Of::Bundled { shift, .. } => shift,
            Of::Raw { .. } | Of::Constants { .. } => return,
        };
        // (An entry named by its bytes' place has no slot: the null view, `State::bind_promoted_tables`.)
        let mut view = if word & BYTES_IN_HEAP == 0 { word & PACKED_SLOT_MASK } else { b.null };
        had.more = 0;
        if place != 0xFF {
            // A typed view the stage reads raw: shown to it raw.
            if b.host.typed_at(view)
                && let Some(twin) = self.raw_twin(b.host, b.key, b.compute, slot, u32::from(u.entry), view)
            {
                view = twin;
            }
            had.more = ((b.host.shift_of(view) >> 2) & 3) << (2 * u32::from(place));
        }
        if matches!(u.of, Of::Bundled { .. }) {
            fresh.row |= had.value != u64::from(view);
            had.value = u64::from(view);
        } else {
            had.value = b.host.gpu_handle(view).ptr;
        }
    }

    /// A use of an entry by its address, of the view `record` names; `placed`: constants of the fed
    /// heap, by their place.
    fn address_kept(
        &mut self,
        b: &Bind,
        u: &Use,
        record: Named,
        placed: Option<(u64, u32)>,
        had: &mut Had,
        ranges: &mut Ranges,
    ) -> Result<Option<Unsure>, Why> {
        self.promoted_kept.sure = 0;
        match u.of {
            Of::Raw { of, .. } => {
                had.more = 0;
                let view = b.stage.promoted_srvs[usize::from(of)];
                self.promoted_kept.open_kept = true;
                let at = self.srv_named(b.list, view, record, &mut had.more);
                self.promoted_kept.open_kept = false;
                had.value = at.ok_or(Why::NoRoom)?;
            }
            Of::Constants { of, row, .. } => {
                let view = b.stage.promoted_cbvs[usize::from(of)];
                // Constants the title wrote for this draw, bound where they lie.
                if let Some((address, len)) = placed
                    && fixed_cbv_padding(view.4, len).is_none()
                    && let Some((gpu, below)) = self.promoted_kept.cbv_place(address, u64::from(len), row != 0xFF)
                {
                    ranges.push(b.list, (address, u64::from(len)));
                    had.value = gpu;
                    had.more = if below == 0 { 0 } else { below << (4 * u32::from(row % 8)) };
                    return Ok(None);
                }
                let mut rows = [0u32; PROMOTED_ROWS_WORDS];
                had.value = self.cbv_named(b.list, view, record, &mut rows).ok_or(Why::NoRoom)?;
                had.more = if row == 0xFF { 0 } else { rows[usize::from(row / 8)] };
            }
            _ => return Ok(None),
        }
        Ok(if self.promoted_kept.sure == 0 {
            Some(if matches!(u.of, Of::Raw { .. }) { Unsure::RawAddress } else { Unsure::ConstantAddress })
        } else {
            (!descriptor::holds_its_view(record)).then_some(Unsure::Ends)
        })
    }

    /// `CMAC_NATIVE_KEEP=check`: all there is to say of the view a stage has at root parameter `param`:
    /// what is remembered of its entry, what its table says now, and what the list has for that.
    #[inline(never)]
    fn said_of(&self, of: &Layout, compute: bool, param: u32) -> String {
        let Some(memos) = &self.kept_binds else { return String::new() };
        let memo = &memos.at[of.number as usize % MEMOS];
        for t in &of.tables {
            for (u, had) in of.uses[usize::from(t.from)..usize::from(t.to)].iter().zip(&memo.uses[usize::from(t.from)..]) {
                if !matches!(u.of, Of::Raw { param: p, .. } | Of::Constants { param: p, .. } if p == param) {
                    continue;
                }
                let at = &self.table_slots[usize::from(compute)][usize::from(t.slot)];
                let record = descriptor::read_record::<3>(at.table + u64::from(u.entry) * 32);
                let now = descriptor::constants_in(record[1], record[2]);
                let kept = now.map(|(address, len)| self.promoted_kept.kept_for(address, len));
                let fed = now.map(|(address, len)| crate::heapfeed::holds(address, u64::from(len)));
                let table = if matches!(at.described, Described::Persistent(_)) { "kept" } else { "new" };
                return format!(
                    "slot {} entry {} of a {table} table, {:?}, remembered {:x?} by {:?}, constants now {now:x?} (fed {fed:?}), the list has {kept:x?}",
                    t.slot, u.entry, u.of, had.value, had.line
                );
            }
        }
        String::new()
    }

    /// `CMAC_NATIVE_KEEP=check`: what was found (its root arguments in `Scratch::direct`, its words in
    /// the stage's memo) against what the other way has bound now, and what the user data says.
    pub(super) fn compare_kept(&mut self, stage: &Stage, of: &Layout, compute: bool, found: Found, had: (u32, [u32; PROMOTED_ROWS_WORDS])) {
        let Some(memos) = self.kept_binds.take() else { return };
        let memo = &memos.at[of.number as usize % MEMOS];
        if memo.of != of.number {
            self.kept_binds = Some(memos);
            return;
        }
        let mut first = None;
        let (mut all, mut other, mut elsewhere) = (1, 0, 0);
        // A view can have more slots than one, and the other way may find it at another. It is the
        // same view where what is remembered of the entry is what its table says now.
        let mut of_others = Vec::new();
        // An address worked out for one bind alone may be a copy made for it: the other way makes one
        // of its own of the same bytes.
        let mut copies = Vec::new();
        // Another thread told of a change between the two ways: the list's answers there were dropped,
        // and the other way found them anew.
        let dropped = self.promoted_kept.stands() != memo.stands;
        let mut rows_of_copies = [0u32; PROMOTED_ROWS_WORDS];
        for t in &of.tables {
            for (u, had) in of.uses[usize::from(t.from)..usize::from(t.to)].iter().zip(&memo.uses[usize::from(t.from)..]) {
                // Constants bound where they lie, of which the list has a copy beside: made for a stage
                // that can not begin below them, and as good for this one. (By the view the line names,
                // however it says it: with `CMAC_NATIVE_TABLES=check` none says constants by their place,
                // and such copies were counted as something else.)
                if let Of::Constants { param, row, .. } = u.of
                    && let Some((address, len)) = descriptor::constants_in(had.line.i, had.line.generation)
                {
                    let bound = self.sent.at(compute, param).value;
                    if self.promoted_kept.has_a_copy(address, len, bound) {
                        copies.push(param);
                        // (The copy begins at its bytes, with no rows before them.)
                        if row != 0xFF {
                            rows_of_copies[usize::from(row / 8)] |= 0xF << (4 * u32::from(row % 8));
                        }
                    }
                }
            }
            let table = self.table_slots[usize::from(compute)][usize::from(t.slot)].table;
            let words = self.listed_words(compute, t.slot).unwrap_or(&[]);
            for (u, had) in of.uses[usize::from(t.from)..usize::from(t.to)].iter().zip(&memo.uses[usize::from(t.from)..]) {
                if u.of.by_address() {
                    if let (false, Of::Raw { param, .. } | Of::Constants { param, .. }) = (had.sure && !dropped, u.of) {
                        copies.push(param);
                    }
                    continue;
                }
                let same = had.line.is_of(descriptor::read_record::<3>(table + u64::from(u.entry) * 32));
                match u.of {
                    Of::Word { at, alone } => {
                        let (word, listed) = (memo.words[usize::from(at)], words.get(usize::from(u.entry)).copied());
                        all += 1;
                        let slot = |w: u32| w & BYTES_IN_HEAP == 0;
                        if Some(word) == listed {
                        } else if same && listed.is_some_and(|l| slot(l) && slot(word) && (l ^ word) & !PACKED_SLOT_MASK == 0) {
                            elsewhere += 1;
                        } else {
                            other += 1;
                            first.get_or_insert_with(|| {
                                format!(
                                    "slot {} entry {} (alone {alone}, sure {}, line {:?}): word {word:#x}, the list has {listed:x?}",
                                    t.slot, u.entry, had.sure, had.line
                                )
                            });
                        }
                    }
                    Of::View { param, .. } if !same => of_others.push(param),
                    Of::Bundled { .. } if !same => of_others.extend(stage.promoted_bundle.iter().map(|b| b.param)),
                    _ => {}
                }
            }
        }
        self.kept_binds = Some(memos);
        let sets = std::mem::take(&mut self.scratch.direct);
        for &(param, kind, value) in &sets {
            let at = self.sent.at(compute, param);
            let (had_kind, had) = (at.kind, at.value);
            all += 1;
            if (had_kind, had) == (kind as u8, value) {
                continue;
            }
            if had_kind == kind as u8 && if matches!(kind, Arg::Table) { !of_others.contains(&param) } else { copies.contains(&param) } {
                elsewhere += 1;
                continue;
            }
            other += 1;
            first.get_or_insert_with(|| {
                let sure = !copies.contains(&param);
                let of = self.said_of(of, compute, param);
                format!("parameter {param} (sure {sure}): kind {} {value:#x}, the list has kind {had_kind} {had:#x}; {of}", kind as u8)
            });
        }
        self.scratch.direct = sets;
        let rows = |rows: [u32; PROMOTED_ROWS_WORDS]| -> [u32; PROMOTED_ROWS_WORDS] { std::array::from_fn(|k| rows[k] & !rows_of_copies[k]) };
        if (found.shifts, rows(found.rows)) != (had.0, rows(had.1)) {
            other += 1;
            first.get_or_insert_with(|| format!("shifts {:#x} rows {:x?}, not {:#x} {:x?}", found.shifts, found.rows, had.0, had.1));
        }
        crate::nativekeep::compared(&stage.shader.hash, all, (other, elsewhere), || first.unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line is found where it was the last time, and wherever else it is; the place found is kept.
    #[test]
    fn a_line_is_looked_for_where_it_was() {
        let lines: Vec<Line> = [1, 4, 5, 9].into_iter().map(Line::bare).collect();
        let mut next = 0;
        assert_eq!(line_at(&lines, 5, &mut next).map(|l| l.entry() & INDEX), Some(5));
        assert_eq!(next, 2);
        assert_eq!(line_at(&lines, 5, &mut next).map(|l| l.entry() & INDEX), Some(5), "the same again");
        assert_eq!(line_at(&lines[1..], 5, &mut next).map(|l| l.entry() & INDEX), Some(5), "one place further on");
        assert_eq!(next, 1);
        assert_eq!(line_at(&lines, 2, &mut next), None, "not named");
        assert_eq!(next, 1, "one not there leaves the place");
        assert_eq!(line_at(&[], 1, &mut next), None);
    }

    /// The line of entry 4 that names view `i`.
    fn line(i: u32) -> Line {
        let mut line = Line::bare(4);
        line.i = i;
        line
    }

    /// One entry of a stage at one place of a list, bound to table after table. Whether it is left as
    /// it is, the code of `State::table_kept` says (`TableHad`, `Stand`). Each bind gives what the
    /// table has now and answers what the stage is bound to: the same, unless something remembered
    /// was taken for it.
    #[derive(Default)]
    struct Place {
        table: TableHad,
        had: Had,
        tally: Tally,
    }

    impl Place {
        fn entry(&mut self, stand: Stand, holds: bool, value: u64) -> u64 {
            if !stand.passes(&self.had, holds, &mut self.tally) {
                self.had.value = value;
                self.had.sure = self.tally.worked(None);
            }
            self.had.value
        }

        /// A filled table, told by its lines.
        fn filled(&mut self, line: Option<Line>, value: u64) -> u64 {
            let stand = self.table.by_lines();
            let value = self.entry(stand, self.had.says(line), value);
            self.had.line = line.unwrap_or_default();
            value
        }

        /// A filled table no lines were told of. (The entry's line stays, as with a kept one.)
        fn unlined(&mut self, table: u64, value: u64) -> u64 {
            let stand = self.table.by_records(table, None);
            self.entry(stand, true, value)
        }

        fn kept(&mut self, table: u64, writes: u64, value: u64) -> u64 {
            if self.table.whole(table, writes) {
                return self.had.value;
            }
            let stand = self.table.by_records(table, Some(writes));
            let value = self.entry(stand, true, value);
            self.table.sure = self.had.sure;
            value
        }
    }

    /// A kept table, a filled one, and the same kept table again: its own view, not the filled one's.
    #[test]
    fn a_kept_table_back_after_a_filled_one_is_read_again() {
        let mut place = Place::default();
        assert_eq!(place.kept(0x1000, 3, 10), 10);
        assert_eq!(place.filled(Some(line(1)), 20), 20);
        assert_eq!(place.kept(0x1000, 3, 10), 10);
        assert_eq!(place.tally.crossed, [1, 0], "it was the same table, not written since");
        // And after more than one filled table.
        assert_eq!(place.filled(Some(line(1)), 20), 20);
        assert_eq!(place.filled(Some(line(2)), 21), 21);
        assert_eq!(place.kept(0x1000, 3, 10), 10);
        assert_eq!((place.tally.crossed, place.tally.same), ([2, 1], 0));
    }

    /// A filled table, a kept one, and a filled one with the first one's lines: the view the line
    /// names, not the kept table's. So too where neither filled table names the entry.
    #[test]
    fn a_line_of_before_a_kept_table_is_worked_out_again() {
        for line in [Some(line(1)), None] {
            let mut place = Place::default();
            assert_eq!(place.filled(line, 20), 20);
            assert_eq!(place.kept(0x1000, 3, 10), 10);
            assert!(place.had.says(line), "the line alone does not tell: {line:?}");
            assert_eq!(place.filled(line, 20), 20);
            // And after more than one kept table.
            assert_eq!(place.kept(0x1000, 3, 10), 10);
            assert_eq!(place.kept(0x2000, 0, 11), 11);
            assert_eq!(place.filled(line, 20), 20);
            assert_eq!((place.tally.crossed, place.tally.same), ([1, 2], 0));
        }
        // With no filled table before: one that does not name the entry.
        let mut place = Place::default();
        assert_eq!(place.kept(0x1000, 3, 10), 10);
        assert_eq!(place.filled(None, 20), 20);
    }

    /// A filled table no lines were told of is known by nothing: neither it nor what came before it
    /// is taken for unchanged.
    #[test]
    fn a_filled_table_without_lines_is_never_known_again() {
        let mut place = Place::default();
        assert_eq!(place.filled(Some(line(1)), 20), 20);
        assert_eq!(place.unlined(0x3000, 30), 30);
        assert_eq!(place.filled(Some(line(1)), 20), 20, "a line of before it");
        assert_eq!(place.tally.crossed, [0, 1]);
        // At one address again and again; and a kept table there that nothing wrote into.
        assert_eq!(place.unlined(0x3000, 30), 30);
        assert_eq!(place.unlined(0x3000, 31), 31);
        assert_eq!(place.kept(0x3000, 0, 10), 10);
        // A kept table, one without lines, and the kept one.
        assert_eq!(place.kept(0x1000, 3, 11), 11);
        assert_eq!(place.unlined(0x3000, 30), 30);
        assert_eq!(place.kept(0x1000, 3, 11), 11);
        assert_eq!((place.tally.crossed, place.tally.same), ([0, 1], 0));
    }

    /// Tables of one kind after another are known as before: only what changed is worked out.
    #[test]
    fn tables_of_one_kind_are_still_known_again() {
        let mut place = Place::default();
        for (line_of, value, worked) in [(1, 20, 1), (1, 20, 1), (2, 21, 2), (2, 21, 2)] {
            assert_eq!(place.filled(Some(line(line_of)), value), value);
            assert_eq!(place.tally.other, worked);
        }
        assert_eq!((place.tally.crossed, place.tally.same), ([0, 0], 2));
        let mut place = Place::default();
        for (table, writes, value, worked) in [(0x1000, 3, 10, 1), (0x1000, 3, 10, 1), (0x1000, 4, 12, 2), (0x2000, 4, 13, 3), (0x2000, 4, 13, 3)] {
            assert_eq!(place.kept(table, writes, value), value);
            assert_eq!(place.tally.other, worked);
        }
        // Another entry of the table holds for one bind alone: this one is still left as it is.
        place.table.sure = false;
        assert_eq!(place.kept(0x2000, 4, 13), 13);
        assert_eq!((place.tally.other, place.tally.same, place.tally.crossed), (3, 1, [0, 0]));
    }

    /// What one list left is not taken for the next one's: the number is another each time, and never
    /// that of a place nothing was remembered in.
    #[test]
    fn what_goes_from_list_to_list_is_known_as_another_lists() {
        let mut state = State::default();
        assert!(state.kept_binds.is_none(), "none until a stage is bound");
        let mut seen = vec![Room::default().turn];
        for _ in 0..3 {
            let memos = Memos::taken();
            assert_eq!(memos.at.len(), MEMOS);
            assert!(!seen.contains(&memos.turn));
            seen.push(memos.turn);
            state.kept_binds = Some(memos);
            state.settle_before_close();
            assert!(state.kept_binds.is_none(), "given back when the list closes");
        }
        state.kept_binds = Some(Memos::taken());
        state.clear();
        assert!(state.kept_binds.is_none(), "and when it is cleared without");
    }
}
