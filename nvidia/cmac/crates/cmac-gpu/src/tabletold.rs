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
//! Off in diagnostics builds, whose checks read the records.

use std::cell::RefCell;
use std::sync::OnceLock;

use crate::descriptor::{self, stage};
use crate::tablefill::{CLASS_SHIFT, INDEX};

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

    const TEXTURE: u32 = 1 << 31;
    /// (Where a table's word has it too: `crate::draw`'s `pack_shift_into_word`.)
    const SHIFT_AT: u32 = 28;
    const SLOT: u32 = (1 << Self::SHIFT_AT) - 1;
    /// The longest bytes a line can say, in units of 4.
    const LONGEST: u64 = (1 << 18) - 1;

    fn new(entry: u32, kind: u32) -> Line {
        Line { what: entry & 0x3FF | (entry >> CLASS_SHIFT & 3) << 10 | kind << 12, ..Line::default() }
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

    /// The line of `entry`, whose record's 32 bytes are `record`.
    fn of(record: &[u64; 4], entry: u32, heap: Option<(u64, u64)>) -> Line {
        let (i, generation) = ((record[0] >> 32) as u32, record[1] as u32);
        let line = |kind: u32| Line { i, generation, ..Line::new(entry, kind) };
        if !descriptor::is_record(record) {
            return line(Line::RECORD);
        }
        // What the two words say whole.
        let alone = descriptor::words_alone(generation);
        let rest = line(if alone { Line::NAMED } else { Line::RECORD });
        let Some(r) = descriptor::staged_record_in(record) else { return rest };
        if let Some((at, len)) = stage::carried_bytes(&r) {
            let units = u64::from(len).div_ceil(4);
            return match heap {
                Some((from, to))
                    if at >= from
                        && at + units * 4 <= to
                        && (at - from).is_multiple_of(16)
                        && (at - from) / 16 <= u64::from(u32::MAX)
                        && units <= Self::LONGEST =>
                {
                    let of = line(Line::BYTES);
                    Line { how: ((at - from) / 16) as u32, what: of.what | (units as u32) << 14, ..of }
                }
                _ => line(Line::RECORD),
            };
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
        told.lines.extend(told.entries.iter().map(|&entry| {
            let record = (table + u64::from(entry & INDEX) * 32) as *const [u64; 4];
            // SAFETY: a slot of the table this thread's fill has just written, 32 bytes.
            Line::of(&unsafe { record.read_unaligned() }, entry, heap)
        }));
        told.table = table;
    });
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
    let mut other = 0;
    for line in lines.iter().filter(|l| l.entry() & INDEX < in_heap) {
        let at = (table + u64::from(line.entry() & INDEX) * 32) as *const [u64; 4];
        // SAFETY: a slot of a table in the title's descriptor heap, 32 bytes, as every bind reads it.
        let now = Line::of(&unsafe { at.read_unaligned() }, line.entry(), heap);
        let same_view = (now.i, now.generation) == (line.i, line.generation);
        // (A view that had no slot at the fill may have one now.)
        let same_how = now == *line || line.kind() == Line::NAMED || !same && line.kind() == Line::STAGED;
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
        assert_eq!(Line::of(&none.0, 5, None).kind(), Line::RECORD);
        let slot = Slot([0; 4]);
        descriptor::create_cbv(std::ptr::null_mut(), &[0x1234_5000, 0x1, 256, 0], std::ptr::from_ref(&slot) as u64);
        // SAFETY: the slot above, which the call wrote.
        let record = unsafe { std::ptr::from_ref(&slot.0).read_volatile() };
        let line = Line::of(&record, 5 | CBV << CLASS_SHIFT, None);
        assert_eq!(line.kind(), Line::NAMED);
        let again = descriptor::record_of(line.i, line.generation);
        assert!(matches!(descriptor::view_in(&again), Some(descriptor::View::Constant(0x1_1234_5000, 256))));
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
