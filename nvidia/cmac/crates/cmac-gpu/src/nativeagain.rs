//! A table filled anew with what the table before it holds is that table (`CMAC_NATIVE_REPEATS`;
//! 2026-12-28): the fourth part of the native path (`crate::nativefill`).
//!
//! The title makes a new table of 32-byte records for every table of nearly every draw: over
//! eleven thousand a frame in the city. Many hold, record for record, what the same root parameter
//! has been given just before. A console's graphics unit does not mind. Here each new table is told
//! to the thread that makes the host list, which forgets what it knew of that parameter, asks for
//! every view again, builds the table's list and compares it with the one it had.
//!
//! The thread that has filled the table compares its records with those of the last table it bound
//! at that parameter of the same list, all 32 bytes of each, while they lie in its cache. Where all
//! are the same it writes down only that the parameter keeps what it has. For the thread that
//! makes the list the title has then bound nothing: what a draw does with a table bound since an
//! earlier draw is what it always did.
//!
//! What that stands on:
//!
//! - The table before is of the same recording ([`Lasts::begin`]), and the title does not write a
//!   transient table's records again after their fill (`crate::tabletold` stands on the same).
//! - The parameter still has the table before: that is looked at where the list is made
//!   (`crate::draw`'s `State::table_again`), whatever was recorded between. If it does not, the new
//!   table is bound as ever: it is filled like any other.
//!
//! The switch: `1` does this; `check` writes both down, the note and the table, compares the two
//! tables where the list is made, and binds the new one; `0` leaves it. Unset, it is on with
//! `CMAC_NATIVE` and off without.

use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::nativefill::{Mode, mode_of, native};
use crate::tablefill::{self, Described, INDEX};
use crate::tabletold::{Line, Told};

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_REPEATS").ok().as_deref(), native);
        tracing::info!(?mode, "native: a table that says what the one before it says is that one (CMAC_NATIVE_REPEATS)");
        mode
    })
}

/// Whether repeats are looked for now. (`CMAC_TURNS=tablestold` takes that away by turns.)
#[inline]
pub(crate) fn on() -> bool {
    mode() != Mode::Off && !crate::turns::on(crate::turns::Way::TablesTold)
}

/// With `check`: the note is compared, not followed.
#[inline]
pub(crate) fn checking() -> bool {
    mode() == Mode::Check
}

/// The root parameters looked at. (The title's have fewer.)
const SLOTS: usize = 32;

/// The table bound last at a root parameter: where it is (0: none known) and the layout it was
/// filled by.
#[derive(Clone, Copy, Default)]
struct Last {
    table: u64,
    layout: u64,
}

/// The tables a list's recording has bound last, of graphics and of compute.
pub(crate) struct Lasts([[Last; SLOTS]; 2]);

impl Default for Lasts {
    fn default() -> Lasts {
        Lasts([[Last::default(); SLOTS]; 2])
    }
}

impl Lasts {
    /// A recording begins: the tables of the one before may lie where nothing is any more.
    pub(crate) fn begin(&mut self) {
        self.0 = [[Last::default(); SLOTS]; 2];
    }

    /// The table at `table`, just filled by `layout` and found to hold `told`, is bound at root
    /// parameter `slot`. The table bound there before, where it holds the same.
    ///
    /// # Safety
    /// Both that table and this one are tables the title filled in the recording since
    /// [`Lasts::begin`]: their records can be read.
    pub(crate) unsafe fn again(&mut self, compute: bool, slot: u32, table: u64, layout: u64, told: &Told) -> Option<u64> {
        let last = self.0[usize::from(compute)].get_mut(slot as usize)?;
        // SAFETY: by contract.
        let same = last.table != 0 && last.layout == layout && unsafe { same_records(last.table, table, &told.lines) };
        counted(same);
        let before = last.table;
        // (With `check` the new table is bound all the same.)
        if !same || checking() {
            *last = Last { table, layout };
        }
        same.then_some(before)
    }

    /// Something else is bound at root parameter `slot`: a table nothing was told of.
    #[inline]
    pub(crate) fn other(&mut self, compute: bool, slot: u32) {
        if let Some(last) = self.0[usize::from(compute)].get_mut(slot as usize) {
            last.table = 0;
        }
    }
}

/// Whether the tables at `a` and `b` have the same record at every entry of `lines`. (From the last
/// entry on: constants come last in a layout, and they are what differs from draw to draw.)
///
/// # Safety
/// Both tables have readable records at those entries.
#[inline]
unsafe fn same_records(a: u64, b: u64, lines: &[Line]) -> bool {
    lines.iter().rev().all(|line| {
        let at = u64::from(line.entry() & INDEX) * 32;
        // SAFETY: by contract, 32 bytes each.
        unsafe { ((a + at) as *const [u64; 4]).read_unaligned() == ((b + at) as *const [u64; 4]).read_unaligned() }
    })
}

/// Tables told, and those that were repeats.
static TOLD: AtomicU64 = AtomicU64::new(0);
static AGAIN: AtomicU64 = AtomicU64::new(0);
/// Repeats whose parameter had another table where the list was made; with `check` those compared
/// there, and entries that differed.
static GONE: AtomicU64 = AtomicU64::new(0);
static COMPARED: AtomicU64 = AtomicU64::new(0);
static OTHER: AtomicU64 = AtomicU64::new(0);

/// Counts a table, by the thread's own store first (`crate::lean`'s reason), and says the counts
/// each time the sum has doubled.
#[inline]
fn counted(same: bool) {
    /// Tables a thread counts for itself before it adds them.
    const EACH: u32 = 4096;
    thread_local! {
        static MINE: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    }
    let (told, again) = MINE.get();
    let mine = (told + 1, again + u32::from(same));
    if mine.0 < EACH {
        MINE.set(mine);
        return;
    }
    MINE.set((0, 0));
    AGAIN.fetch_add(u64::from(mine.1), Relaxed);
    let before = TOLD.fetch_add(u64::from(mine.0), Relaxed);
    let now = before + u64::from(mine.0);
    if before == 0 || now.leading_zeros() != before.leading_zeros() {
        let [again, gone, compared, other] = [&AGAIN, &GONE, &COMPARED, &OTHER].map(|c| c.load(Relaxed));
        tracing::info!(told = now, again, gone, compared, other, "native repeats: so far");
    }
}

/// A repeat's parameter had another table by the time the list was made.
#[cold]
pub(crate) fn gone() {
    GONE.fetch_add(1, Relaxed);
}

/// With `check`, where the list is made: whether the parameter still has the table at `old`
/// (`stands`), and the tables at `old` and `new` hold the same by `layout`.
#[inline(never)]
pub(crate) fn compared(stands: bool, old: u64, new: u64, layout: u64) {
    if !stands {
        gone();
        return;
    }
    let mut entries = Vec::new();
    if tablefill::entries(Described::Transient(layout), &mut entries).is_none() {
        return;
    }
    let differ = entries.iter().filter(|&&entry| {
        let at = u64::from(entry & INDEX) * 32;
        // SAFETY: records of two tables of the list being made, which every bind reads so.
        unsafe { ((old + at) as *const [u64; 4]).read_unaligned() != ((new + at) as *const [u64; 4]).read_unaligned() }
    });
    let other = differ.count() as u64;
    COMPARED.fetch_add(1, Relaxed);
    if other != 0 && OTHER.fetch_add(other, Relaxed) == 0 {
        tracing::warn!(
            old = format_args!("{old:#x}"),
            new = format_args!("{new:#x}"),
            other,
            "native repeats: two tables said to be the same are not where the list is made (the first)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tablefill::{CBV, CLASS_SHIFT, SRV};

    /// Tables of eight records each in one block of memory.
    struct Tables(Vec<[u64; 4]>);

    impl Tables {
        fn new() -> Tables {
            Tables((0..32u64).map(|n| [n % 8 + 1, 7, n % 8, 3]).collect())
        }
        fn at(&self, table: usize) -> u64 {
            self.0[table * 8..].as_ptr() as u64
        }
    }

    fn told(entries: &[u32]) -> Told {
        let mut told = Told::default();
        told.lines.extend(entries.iter().map(|&e| Line::bare(e)));
        told
    }

    #[test]
    fn a_table_with_the_same_records_is_the_one_before() {
        let mut tables = Tables::new();
        let entries = [SRV << CLASS_SHIFT, 3 | SRV << CLASS_SHIFT, 5 | CBV << CLASS_SHIFT];
        let told = told(&entries);
        let mut lasts = Lasts::default();
        // SAFETY (here and below): all tables lie in `tables`.
        let mut bind = |tables: &Tables, slot, table, layout| unsafe { lasts.again(false, slot, tables.at(table), layout, &told) };
        assert_eq!(bind(&tables, 2, 0, 0x10), None, "nothing was bound there");
        assert_eq!(bind(&tables, 2, 1, 0x10), Some(tables.at(0)));
        // The first one stays the one that is bound.
        assert_eq!(bind(&tables, 2, 2, 0x10), Some(tables.at(0)));
        assert_eq!(bind(&tables, 3, 1, 0x10), None, "another root parameter");
        assert_eq!(bind(&tables, 2, 1, 0x20), None, "another layout");
        assert_eq!(bind(&tables, 2, 2, 0x20), Some(tables.at(1)));
        // An entry the layout does not name may differ; one it names, in its last byte, may not.
        tables.0[3 * 8 + 4] = [9; 4];
        assert_eq!(bind(&tables, 2, 3, 0x20), Some(tables.at(1)));
        tables.0[3 * 8 + 5][3] ^= 1 << 63;
        assert_eq!(bind(&tables, 2, 3, 0x20), None);
        assert_eq!(bind(&tables, 2, 1, 0x20), None, "the other one is bound now");
        assert_eq!(bind(&tables, SLOTS as u32, 1, 0x20), None, "past the parameters looked at");
        assert_eq!(bind(&tables, SLOTS as u32, 1, 0x20), None);
    }

    #[test]
    fn a_new_recording_and_another_table_forget() {
        let tables = Tables::new();
        let told = told(&[CBV << CLASS_SHIFT]);
        let mut lasts = Lasts::default();
        // SAFETY (here and below): all tables lie in `tables`.
        let bind = |lasts: &mut Lasts, compute, table| unsafe { lasts.again(compute, 0, tables.at(table), 1, &told) };
        assert_eq!(bind(&mut lasts, true, 0), None);
        assert_eq!(bind(&mut lasts, false, 1), None, "graphics and compute have parameters of their own");
        assert_eq!(bind(&mut lasts, true, 1), Some(tables.at(0)));
        lasts.other(true, 0);
        assert_eq!(bind(&mut lasts, true, 1), None);
        assert_eq!(bind(&mut lasts, false, 0), Some(tables.at(1)));
        lasts.begin();
        assert_eq!(bind(&mut lasts, false, 0), None);
        lasts.other(false, u32::MAX);
    }
}
