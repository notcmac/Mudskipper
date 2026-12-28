//! What a descriptor table holds, told by the thread that fills it
//! (`CMAC_TABLES_AT_FILL`, on unless `0`; 2026-12-26).
//!
//! The title fills a table for nearly every draw and binds it at once
//! (`crate::tablefill`). The table's records were then read back, 32 bytes an
//! entry, by the thread that makes the host list of the recorded calls: from
//! memory another core had written a moment before, each record followed by a
//! look at the view it names. At a busy crossing that was a quarter of all the
//! time the recording threads had.
//!
//! Here the thread that filled the table says at once what each entry is, while
//! the records lie in its own cache: a [`Line`] of 16 bytes an entry, written into the
//! stream of recorded calls behind the bind. The thread that makes the host
//! list (`crate::draw`'s `State::stand_told`) reads the lines one after the
//! other and asks of each only what is the list's own: whether it named the
//! view already and made it readable.
//!
//! A line says no more than the look it stands for would say at the bind:
//!
//! - [`Line::BYTES`]: bytes of the title's graphics heap, by their place in the heap
//!   view. The record alone says it, and a transient table's records are not
//!   written after its fill.
//! - [`Line::STAGED`]: the slot and shift of the view, as `stage::quick` gave them.
//!   They stand while `stage::moved` is what it was before the first look
//!   ([`Told::moved`]): the rule every list that stands is kept by. Where the
//!   count has moved, the view is looked up again by the two words the line has.
//! - [`Line::NAMED`]: no more than those two words, which hold all that a look needs (a
//!   constant view, a view with no slot yet).
//! - [`Line::RECORD`]: anything else. The record is read where it lies, as before.
//!
//! With the native tables (`crate::nativefill`, 2026-12-28) the layer fills the table itself and
//! tells the lines from the records on their way into it ([`Telling`]), and constants of the
//! title's graphics heap are [`Line::BYTES`] too ([`Line::constants`]).
//!
//! Off in diagnostics builds, whose checks read the records.

use std::cell::RefCell;
use std::sync::OnceLock;

use crate::descriptor::{self, stage};
use crate::tablefill::{CBV, CLASS_SHIFT, INDEX};

/// `CMAC_TABLES_AT_FILL`: read once, said once. (`CMAC_TURNS=tablesatbind` takes it back by
/// turns.)
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_TABLES_AT_FILL") && !cfg!(feature = "diagnostics");
        tracing::info!(on, "perf: what a descriptor table holds is told by the thread that fills it (CMAC_TABLES_AT_FILL)");
        on
    });
    on && !crate::turns::on(crate::turns::Way::TablesAtBind)
}

/// One entry of a table, as the thread that filled it found it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Line {
    /// The record's two words: what it names (`crate::descriptor::Record`).
    pub(crate) i: u32,
    pub(crate) generation: u32,
    /// By the kind: the place in the heap view in units of 16 bytes; the
    /// view's slot, its shift ([`Line::SHIFT_AT`], in units of 4 bytes) and whether it is of a
    /// texture ([`Line::TEXTURE`]).
    how: u32,
    /// The entry's index in the table (10 bits), its class (2), the kind (2),
    /// and of bytes their length in units of 4 (18).
    what: u32,
}

impl Line {
    pub(crate) const RECORD: u32 = 0;
    pub(crate) const BYTES: u32 = 1;
    pub(crate) const STAGED: u32 = 2;
    pub(crate) const NAMED: u32 = 3;

    /// How a [`Line::RECORD`] is where the record is none of the layer's.
    const NOTHING: u32 = 1;
    const TEXTURE: u32 = 1 << 31;
    /// (Where a table's word has it too: `crate::draw`'s `pack_shift_into_word`.)
    const SHIFT_AT: u32 = 28;
    const SLOT: u32 = (1 << Self::SHIFT_AT) - 1;
    /// The longest bytes a line can say, in units of 4.
    const LONGEST: u64 = (1 << 18) - 1;

    fn new(entry: u32, kind: u32) -> Line {
        Line { what: entry & 0x3FF | (entry >> CLASS_SHIFT & 3) << 10 | kind << 12, ..Line::default() }
    }

    /// A line that names `entry` and says nothing of it.
    #[cfg(test)]
    pub(crate) fn bare(entry: u32) -> Line {
        Self::new(entry, Self::RECORD)
    }

    /// The entry as `crate::tablefill::entries` has it: its index, its class at
    /// `CLASS_SHIFT`.
    #[inline]
    pub(crate) fn entry(self) -> u32 {
        self.what & 0x3FF | (self.what >> 10 & 3) << CLASS_SHIFT
    }

    #[inline]
    pub(crate) fn kind(self) -> u32 {
        self.what >> 12 & 3
    }

    /// Of bytes: their address, given where the fed heap begins, and their length.
    #[inline]
    pub(crate) fn bytes(self, heap: u64) -> (u64, u32) {
        (heap + u64::from(self.how) * 16, (self.what >> 14) * 4)
    }

    /// Of a staged view: its slot, its shift in bytes, whether it is of a texture.
    #[inline]
    pub(crate) fn slot(self) -> (u32, u8, bool) {
        (self.how & Self::SLOT, ((self.how >> Self::SHIFT_AT & 3) << 2) as u8, self.how & Self::TEXTURE != 0)
    }

    /// A line that says no more than the first words of a record do (for a check).
    pub(crate) fn naming([tag, i, generation]: [u32; 3]) -> Line {
        let of = descriptor::record_of(i, generation)[0] as u32 == tag;
        Line { i, generation, how: if of { 0 } else { Self::NOTHING }, ..Line::new(0, Self::RECORD) }
    }

    /// Whether `record`, its first words, names the view the line is of; no view, where that is of
    /// none.
    pub(crate) fn is_of(self, record: [u32; 3]) -> bool {
        let there = Line::naming(record);
        if self.nothing() || there.nothing() { self.nothing() == there.nothing() } else { (self.i, self.generation) == (there.i, there.generation) }
    }

    /// Whether the entry's record is none of the layer's: it names no view.
    #[inline]
    pub(crate) fn nothing(self) -> bool {
        self.kind() == Self::RECORD && self.how == Self::NOTHING
    }

    /// 2026-12-28 (`crate::draw`'s `Memo`). Whether two equal lines are of the same view, whatever
    /// else their records hold: all but one read where it lies that is of a mip handle.
    #[inline]
    pub(crate) fn names_its_view(self) -> bool {
        self.kind() != Self::RECORD || self.how == Self::NOTHING || descriptor::words_name(self.generation)
    }

    /// Whether the line says constants by their place: [`Line::BYTES`] of a constant view, whose
    /// place is the entry's word for every stage and no view of bytes (`crate::draw`).
    #[inline]
    pub(crate) fn constants(self) -> bool {
        self.kind() == Self::BYTES && descriptor::constants_in(self.i, self.generation).is_some()
    }

    /// The line of `entry`, whose record's 32 bytes are `record`; `constants`: constants of the
    /// fed heap are said by their place ([`Line::constants`]).
    #[inline]
    fn of(record: &[u64; 4], entry: u32, heap: Option<(u64, u64)>, constants: bool) -> Line {
        let (i, generation) = ((record[0] >> 32) as u32, record[1] as u32);
        let line = |kind: u32| Line { i, generation, ..Line::new(entry, kind) };
        if !descriptor::is_record(record) {
            return Line { how: Self::NOTHING, ..line(Line::RECORD) };
        }
        // Bytes of the fed heap, on 16 bytes and no longer than a line can say.
        let bytes = |at: u64, len: u32| {
            let units = u64::from(len).div_ceil(4);
            let (from, to) = heap?;
            let fits = at >= from
                && at + units * 4 <= to
                && (at - from).is_multiple_of(16)
                && (at - from) / 16 <= u64::from(u32::MAX)
                && units <= Self::LONGEST;
            fits.then(|| {
                let of = line(Line::BYTES);
                Line { how: ((at - from) / 16) as u32, what: of.what | (units as u32) << 14, ..of }
            })
        };
        // What the two words say whole.
        let alone = descriptor::words_alone(generation);
        let rest = line(if alone { Line::NAMED } else { Line::RECORD });
        // (2026-12-28. Constants of the fed heap: a list names them by their place as it does a
        // view's bytes. Only where the layout too names the entry as constants.)
        if constants
            && entry >> CLASS_SHIFT & 3 == CBV
            && let Some((at, len)) = descriptor::constants_in(i, generation)
        {
            return if len != 0 && len.is_multiple_of(4) { bytes(at, len).unwrap_or(rest) } else { rest };
        }
        let Some(r) = descriptor::staged_record_in(record) else { return rest };
        if let Some((at, len)) = stage::carried_bytes(&r) {
            return bytes(at, len).unwrap_or(line(Line::RECORD));
        }
        match stage::quick(&r) {
            // (A slot its record carries is its set's only until the set ends, which nothing counts.)
            Some(q) if !q.carried && q.index <= Self::SLOT => match q.shift {
                Some(shift) if shift <= 12 && shift & 3 == 0 => Line {
                    how: q.index | u32::from(shift >> 2) << Self::SHIFT_AT | if q.texture { Self::TEXTURE } else { 0 },
                    ..line(Line::STAGED)
                },
                _ => rest,
            },
            _ => rest,
        }
    }
}

/// A table as its fill was told.
#[derive(Default)]
pub(crate) struct Told {
    /// The table's address; 0: nothing told, or taken by its bind.
    table: u64,
    /// `stage::moved` before the first look.
    pub(crate) moved: u64,
    /// The table's size in slots.
    pub(crate) count: u32,
    pub(crate) lines: Vec<Line>,
    entries: Vec<u32>,
}

thread_local! {
    static TOLD: RefCell<Told> =
        const { RefCell::new(Told { table: 0, moved: 0, count: 0, lines: Vec::new(), entries: Vec::new() }) };
}

/// The calling thread has filled the table at `table` as `layout` lays it out
/// (`crate::tablefill::filled`).
pub(crate) fn filled(table: u64, layout: u64) {
    TOLD.with_borrow_mut(|told| {
        // (What was told of the fill before is over, told anew or not: an address comes again.)
        told.table = 0;
        if layout == 0 || !on() {
            return;
        }
        told.entries.clear();
        told.lines.clear();
        let Some(count) = crate::tablefill::entries(crate::tablefill::Described::Transient(layout), &mut told.entries) else {
            return;
        };
        if told.entries.is_empty() {
            return;
        }
        // (Before the first look: a count that moves from here on is found moved at the bind.)
        told.moved = stage::moved();
        told.count = count;
        let heap = crate::heapfeed::fed_range();
        let constants = crate::nativefill::constants();
        told.lines.extend(told.entries.iter().map(|&entry| {
            let record = (table + u64::from(entry & INDEX) * 32) as *const [u64; 4];
            // SAFETY: a slot of the table this thread's fill has just written, 32 bytes.
            Line::of(&unsafe { record.read_unaligned() }, entry, heap, constants)
        }));
        told.table = table;
    });
}

/// A table being filled by the layer itself (`crate::nativefill`): its lines are told one by one,
/// from the records on their way into it. The thread's [`Told`] is taken out while the fill runs,
/// which may call the title's code.
pub(crate) struct Telling {
    told: Told,
    heap: Option<(u64, u64)>,
    tells: bool,
    constants: bool,
}

impl Telling {
    /// Before the first record of a table of `count` slots is read.
    #[inline]
    pub(crate) fn begin(count: u32) -> Telling {
        let mut told = TOLD.take();
        told.table = 0;
        told.lines.clear();
        // (Before the first look, as in [`filled`].)
        (told.moved, told.count) = (stage::moved(), count);
        Telling { told, heap: crate::heapfeed::fed_range(), tells: on(), constants: crate::nativefill::constants() }
    }

    /// `entry` (its index, its class at `CLASS_SHIFT`) has the record `record`. One at or past the
    /// table's size is left out, as `crate::tablefill::entries` leaves it out.
    #[inline]
    pub(crate) fn entry(&mut self, record: &[u64; 4], entry: u32) {
        if self.tells && entry & INDEX < self.told.count {
            self.told.lines.push(Line::of(record, entry, self.heap, self.constants));
        }
    }

    /// The table at `table` is filled: told, for the bind that follows on this thread.
    #[inline]
    pub(crate) fn end(self, table: u64) {
        let mut told = self.told;
        if self.tells && !told.lines.is_empty() {
            told.table = table;
        }
        TOLD.set(told);
    }
}

/// What the calling thread told of the table at `table`, which it binds now, if it was told: once.
#[inline]
pub(crate) fn taken<R>(table: u64, with: impl FnOnce(Option<&Told>) -> R) -> R {
    TOLD.with_borrow_mut(|told| {
        if told.table != table || table == 0 {
            return with(None);
        }
        let answer = with(Some(told));
        told.table = 0;
        answer
    })
}

/// `CMAC_TABLES_AT_FILL_CHECK=1` (a measurement; off): whether each line is compared, where the
/// list is made, with the one its record gives there.
#[inline]
pub(crate) fn checks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| cmac_core::switch::on("CMAC_TABLES_AT_FILL_CHECK"))
}

/// With [`checks`]: how many of `lines` (each of a slot below `in_heap`) are other than what the
/// records of the table at `table` say now. Of two lines of a staged view both have to name the
/// same view; their slots are compared where no slot moved between (`same`).
pub(crate) fn other(lines: &[Line], table: u64, in_heap: u32, same: bool) -> u64 {
    let heap = crate::heapfeed::fed_range();
    let constants = crate::nativefill::constants();
    let mut other = 0;
    for line in lines.iter().filter(|l| l.entry() & INDEX < in_heap) {
        let at = (table + u64::from(line.entry() & INDEX) * 32) as *const [u64; 4];
        // SAFETY: a slot of a table in the title's descriptor heap, 32 bytes, as every bind reads it.
        let now = Line::of(&unsafe { at.read_unaligned() }, line.entry(), heap, constants);
        let same_view = (now.i, now.generation) == (line.i, line.generation);
        // (A view that had no slot at the fill may have one now; and constants are said either
        // way where `CMAC_TURNS` changed sides between.)
        let same_how =
            now == *line || line.kind() == Line::NAMED || line.constants() && !constants || !same && line.kind() == Line::STAGED;
        if !(same_view && same_how) {
            other += 1;
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
                tracing::warn!(told = ?line, now = ?now, same, "tables at fill: a line is other than its record");
            }
        }
    }
    other
}

/// The lines as a stream's words.
pub(crate) fn as_bytes(lines: &[Line]) -> &[u8] {
    // SAFETY: plain words.
    unsafe { std::slice::from_raw_parts(lines.as_ptr().cast(), std::mem::size_of_val(lines)) }
}

/// The lines `words` hold ([`as_bytes`]).
pub(crate) fn in_words(words: &[u64]) -> &[Line] {
    const _: () = assert!(size_of::<Line>() == 16 && align_of::<Line>() <= align_of::<u64>());
    // SAFETY: plain words, as many whole lines as the words hold.
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() / 2) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tablefill::{CBV, SRV, UAV};

    /// A line keeps the entry, its kind and what the kind says, each apart from the others.
    #[test]
    fn a_line_holds_the_entry_and_what_it_is() {
        for (k, class) in [(0, SRV), (1023, UAV), (77, CBV)] {
            let entry = k | class << CLASS_SHIFT;
            for kind in [Line::RECORD, Line::BYTES, Line::STAGED, Line::NAMED] {
                let line = Line::new(entry, kind);
                assert_eq!((line.entry(), line.kind()), (entry, kind));
            }
        }
        let bytes = Line { how: 0x1_2345, what: Line::new(9, Line::BYTES).what | 40 << 14, ..Line::default() };
        assert_eq!(bytes.bytes(0x10_0000), (0x10_0000 + 0x12_3450, 160));
        assert_eq!((bytes.entry(), bytes.kind()), (9, Line::BYTES));
        let staged = Line { how: 0x34567 | 2 << Line::SHIFT_AT | Line::TEXTURE, ..Line::new(3, Line::STAGED) };
        assert_eq!(staged.slot(), (0x34567, 8, true));
        // Through the stream and back.
        let lines = [bytes, staged];
        let words: Vec<u64> = as_bytes(&lines).chunks(8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(in_words(&words), lines);
    }

    /// A record of no view is read where it lies; a constant view's two words say it whole.
    #[test]
    fn a_record_the_words_do_not_hold_is_read_where_it_lies() {
        #[repr(align(32))]
        struct Slot([u64; 4]);
        let none = Slot([1, 2, 3, 4]);
        assert_eq!(Line::of(&none.0, 5, None, true).kind(), Line::RECORD);
        let slot = Slot([0; 4]);
        descriptor::create_cbv(std::ptr::null_mut(), &[0x1234_5000, 0x1, 256, 0], std::ptr::from_ref(&slot) as u64);
        // SAFETY: the slot above, which the call wrote.
        let record = unsafe { std::ptr::from_ref(&slot.0).read_volatile() };
        let line = Line::of(&record, 5 | CBV << CLASS_SHIFT, None, true);
        assert_eq!(line.kind(), Line::NAMED);
        let again = descriptor::record_of(line.i, line.generation);
        assert!(matches!(descriptor::view_in(&again), Some(descriptor::View::Constant(0x1_1234_5000, 256))));
    }

    /// Constants of the fed heap are said by their place where that is asked for, the layout
    /// names them as constants and they lie in the heap on 16 bytes; else by their words.
    #[test]
    fn constants_of_the_fed_heap_are_said_by_their_place() {
        const AT: u64 = 0x1_1234_5000;
        let told = |at: u64, size: u32, class: u32, heap: (u64, u64), asked: bool| {
            #[repr(align(32))]
            struct Slot([u64; 4]);
            let slot = Slot([0; 4]);
            descriptor::create_cbv(std::ptr::null_mut(), &[at as u32, (at >> 32) as u32, size, 0], std::ptr::from_ref(&slot) as u64);
            // SAFETY: the slot above, which the call wrote.
            let record = unsafe { std::ptr::from_ref(&slot.0).read_volatile() };
            Line::of(&record, 5 | class << CLASS_SHIFT, Some(heap), asked)
        };
        let heap = (AT - 0x100, AT + 0x1000);
        let line = told(AT, 272, CBV, heap, true);
        assert_eq!((line.kind(), line.constants(), line.bytes(heap.0)), (Line::BYTES, true, (AT, 272)));
        assert_eq!(line.entry(), 5 | CBV << CLASS_SHIFT);
        // Its words still name the view whole.
        assert_eq!(descriptor::constants_in(line.i, line.generation), Some((AT, 272)));
        let named = |line: Line| line.kind() == Line::NAMED && !line.constants();
        assert!(named(told(AT, 272, CBV, heap, false)), "not asked for");
        assert!(named(told(AT, 272, SRV, heap, true)), "another class");
        assert!(named(told(AT + 8, 272, CBV, heap, true)), "off 16 bytes");
        assert!(named(told(AT, 0, CBV, heap, true)), "no constants");
        assert!(named(told(AT, 0x2000, CBV, heap, true)), "past the heap's end");
        assert!(named(told(AT, 272, CBV, (AT + 16, AT + 0x1000), true)), "before its start");
    }

    /// What the layer's own fill tells, entry by entry, is taken by the bind of its table.
    #[test]
    fn a_fill_of_our_own_tells_its_lines_to_the_bind() {
        TOLD.with_borrow_mut(|t| (t.table, t.count, t.lines) = (0x3000, 9, vec![Line::new(1, Line::NAMED)]));
        let mut telling = Telling::begin(4);
        assert!(taken(0x3000, |t| t.is_none()), "what was told before is over");
        telling.tells = true;
        telling.entry(&[1, 2, 3, 4], 3 | UAV << CLASS_SHIFT);
        telling.entry(&[1, 2, 3, 4], 4);
        telling.end(0x5000);
        let entries = taken(0x5000, |t| t.map(|t| (t.count, t.lines.iter().map(|l| l.entry()).collect::<Vec<_>>())));
        assert_eq!(entries, Some((4, vec![3 | UAV << CLASS_SHIFT])), "the entry past the table is left out");
        // None told, none taken.
        Telling::begin(4).end(0x6000);
        assert!(taken(0x6000, |t| t.is_none()));
    }

    /// What a thread told is taken once, by the bind of that very table.
    #[test]
    fn a_table_told_is_taken_once_by_its_own_bind() {
        TOLD.with_borrow_mut(|t| (t.table, t.count, t.lines) = (0x1000, 2, vec![Line::new(1, Line::NAMED)]));
        assert!(taken(0x2000, |t| t.is_none()), "another table");
        assert_eq!(taken(0x1000, |t| t.map(|t| (t.count, t.lines.len()))), Some((2, 1)));
        assert!(taken(0x1000, |t| t.is_none()), "taken already");
        assert!(taken(0, |t| t.is_none()));
    }
}
