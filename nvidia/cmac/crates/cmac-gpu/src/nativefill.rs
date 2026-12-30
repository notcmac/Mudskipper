//! The title's descriptor tables filled by the layer itself (`CMAC_NATIVE_TABLES`; 2026-12-28):
//! the first part of the native path (`CMAC_NATIVE`), in which the layer does natively what the
//! title does for a console's graphics unit.
//!
//! The title fills a table for nearly every draw (`crate::tablefill`): for each entry its layout
//! names, it follows the binding slot to an object, the object to a record of 32 bytes, and copies
//! that record into the table. The layer then read the table back, entry by entry, to tell the
//! thread that makes the host list what it holds (`crate::tabletold`). Here both are one pass: the
//! layer walks the title's bindings, copies each record and tells its line from the bytes in hand.
//! The layout's words are decoded once, not twice, and nothing is read back from the table.
//!
//! What is done to the title's state is what its own function does: loose bytes standing in a slot
//! are brought into the graphics heap by the title's own function, the slot's count is cleared and
//! its object kept. The records are still copied into the table: a stage that asks for one again
//! finds it where it always was.
//!
//! The switch: `1` fills natively; `check` lets the title fill, then walks its bindings and
//! compares every record with the one the title put into the table ([`check`]); `0` leaves the
//! title's function alone. Unset, it is on with `CMAC_NATIVE` and off without.

use std::arch::x86_64::{__m128i, _mm_loadu_si128, _mm_storeu_si128};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::tablefill::{CBV, CLASS_SHIFT, INDEX, SRV, UAV};
use crate::tabletold::Telling;

/// `CMAC_NATIVE`: the native path as a whole, off unless set (the launcher's "CMAC
/// Native"). Each part has a switch of its own that is asked first.
pub(crate) fn native() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_NATIVE");
        tracing::info!(on, "native: the native path (CMAC_NATIVE)");
        on
    })
}

/// The engine that plays, by the name the launcher has for it (its `cmac::native::NAME`), the same
/// in every language: the window's title, F3's full panel, F5's, the F1 menu's foot and a
/// recording's head say it.
pub fn engine_name() -> &'static str {
    named(native())
}

fn named(native: bool) -> &'static str {
    if native { "CMAC Native" } else { "CMAC" }
}

/// What a part's own switch asks for (`CMAC_NATIVE_TABLES`, `CMAC_NATIVE_FINDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    Check,
    On,
}

/// The mode a part's switch asks for with `value`; unset, it is on with the native path.
pub(crate) fn mode_of(value: Option<&str>, native: impl FnOnce() -> bool) -> Mode {
    let word = value.map(str::trim).unwrap_or_default();
    match word {
        "" if native() => Mode::On,
        "" => Mode::Off,
        _ if word.eq_ignore_ascii_case("check") => Mode::Check,
        _ if ["0", "off", "false", "no"].iter().any(|off| word.eq_ignore_ascii_case(off)) => Mode::Off,
        _ => Mode::On,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_of(std::env::var("CMAC_NATIVE_TABLES").ok().as_deref(), native);
        tracing::info!(?mode, placed = PLACED.get().is_some(), "native: descriptor tables filled by the layer (CMAC_NATIVE_TABLES)");
        mode
    })
}

/// Whether tables are filled natively now. (`CMAC_TURNS=titlesfill` gives them back by turns.)
#[inline]
fn on() -> bool {
    mode() == Mode::On && !crate::turns::on(crate::turns::Way::TitlesFill)
}

/// Whether a table's constants are told by their place in the title's graphics heap
/// (`crate::tabletold`'s `Line::constants`): with the native tables, by turns with them.
#[inline]
pub(crate) fn constants() -> bool {
    on()
}

/// Where a context of the title's keeps what is bound to it, and the title's functions that bring
/// loose bytes in: `cmac_game::hooks::BoundViews`, its functions by their address.
#[derive(Clone, Copy, Debug)]
pub struct Bound {
    /// How far the binding block a fill is given lies into its context.
    pub block: usize,
    /// In the context, by slot: the objects (8 bytes each).
    pub shader: usize,
    pub unordered: usize,
    pub constant: usize,
    /// In the context, by slot: how many loose bytes stand there (2 bytes each).
    pub shader_loose: usize,
    pub constant_loose: usize,
    /// In an object: the address of its record.
    pub view_record: usize,
    pub constant_record: usize,
    /// `(context, slot, bytes, how many)`: the slot's object, its loose bytes brought in.
    pub bring: [usize; 2],
}

struct Placed {
    /// Of graphics contexts and of async compute ones.
    bound: [Bound; 2],
    /// The addresses of the pointers to the records of nothing bound, by class.
    nulls: [usize; 3],
}

static PLACED: OnceLock<Placed> = OnceLock::new();

/// The front end says where the title keeps its bindings, before the title runs.
pub fn place(bound: [Bound; 2], nulls: [usize; 3]) {
    let _ = PLACED.set(Placed { bound, nulls });
}

/// The binding slot a layout's word names.
#[inline(always)]
fn slot_of(word: u32) -> usize {
    (word & 0x7FF) as usize
}

/// Which record stands for nothing bound where a layout's word names a shader resource view or an
/// unordered access view.
#[inline(always)]
fn null_of(word: u32) -> usize {
    if word & 0x8000 != 0 { 4 } else { (word >> 12 & 3) as usize }
}

/// The entry of a layout's word, as `crate::tablefill::entries` has it.
#[inline(always)]
fn entry_of(word: u32, class: u32) -> u32 {
    word >> 16 & 0x3FF | class << CLASS_SHIFT
}

impl Bound {
    /// The object in `slot` of the run at `objects`, its loose bytes brought in if any stand there
    /// (`loose`: the run of their counts, and which function brings them).
    ///
    /// # Safety
    /// `context` is a context of the title's, on the thread that records into it.
    #[inline(always)]
    unsafe fn object(&self, context: usize, slot: usize, objects: usize, loose: Option<(usize, usize)>) -> usize {
        let place = (context + objects + slot * 8) as *mut usize;
        // SAFETY: by contract, a slot of the context's.
        unsafe {
            if let Some((counts, which)) = loose {
                let count = (context + counts + slot * 2) as *mut u16;
                let bytes = count.read();
                if bytes != 0 {
                    count.write(0);
                    // SAFETY: the title's function of this signature, called as its own fill does.
                    let bring: extern "system" fn(usize, usize, usize, usize) -> usize =
                        std::mem::transmute(self.bring[which]);
                    let object = bring(context, slot, place.read(), usize::from(bytes));
                    place.write(object);
                    return object;
                }
            }
            place.read()
        }
    }
}

impl Placed {
    /// Each entry of a table of `layout`, in the order of the layout's words, with the address of
    /// the record that belongs into it.
    ///
    /// # Safety
    /// As [`Bound::object`], and `layout` is a layout the title fills a table of `context` by.
    #[inline(always)]
    unsafe fn walk(&self, bound: &Bound, context: usize, layout: u64, mut with: impl FnMut(u32, usize)) {
        // SAFETY: by contract: the layout's counts and words, slots of the context, the objects
        // the title bound there, and its records of nothing bound.
        unsafe {
            let many = |at: u64| ((layout + at) as *const u8).read();
            let mut at = (layout + 24) as *const u32;
            let mut next = || {
                let word = at.read_unaligned();
                at = at.add(1);
                word
            };
            let or_null = |object: usize, record: usize, null: usize| {
                let holds = if object != 0 { object + record } else { null };
                (holds as *const usize).read()
            };
            for _ in 0..many(11) {
                let word = next();
                let object = bound.object(context, slot_of(word), bound.shader, Some((bound.shader_loose, 0)));
                with(entry_of(word, SRV), or_null(object, bound.view_record, self.nulls[0] + null_of(word) * 8));
            }
            for _ in 0..many(13) {
                let word = next();
                let object = bound.object(context, slot_of(word), bound.unordered, None);
                with(entry_of(word, UAV), or_null(object, bound.view_record, self.nulls[1] + null_of(word) * 8));
            }
            for _ in 0..many(15) {
                let word = next();
                let object = bound.object(context, slot_of(word), bound.constant, Some((bound.constant_loose, 1)));
                with(entry_of(word, CBV), or_null(object, bound.constant_record, self.nulls[2]));
            }
        }
    }
}

/// Fills the table at `table` as `layout` lays it out from what is bound to the context of the
/// binding block `block`, and tells the layer what it holds: all the title's fill does, and
/// `crate::tablefill::filled` after it. False: nothing was done, and the title's own function has
/// to. `which`: 0 for the fill of graphics contexts, 1 for async compute's.
///
/// Called by the front end in place of the title's function, with that function's arguments, on
/// the thread that records into the context.
#[inline]
pub fn fill(which: usize, block: u64, layout: u64, table: u64) -> bool {
    if !on() || layout == 0 {
        return false;
    }
    let Some(placed) = PLACED.get() else { return false };
    let bound = &placed.bound[which];
    // SAFETY: the layout the title fills by, its slot count.
    let count = u32::from(unsafe { ((layout + 8) as *const u16).read_unaligned() });
    let mut telling = Telling::begin(count);
    // SAFETY: the title's own arguments of the fill, on its thread. Each record is 32 bytes and
    // each entry a slot of the table, which the title's fill writes in the same way.
    unsafe {
        placed.walk(bound, block as usize - bound.block, layout, |entry, record| {
            // Two stores of 16 bytes: a reader takes a record's first 16 whole
            // (`crate::descriptor`'s `Stripe`).
            let from = record as *const __m128i;
            let to = (table + u64::from(entry & INDEX) * 32) as *mut __m128i;
            let halves = [_mm_loadu_si128(from), _mm_loadu_si128(from.add(1))];
            _mm_storeu_si128(to, halves[0]);
            _mm_storeu_si128(to.add(1), halves[1]);
            telling.entry(&std::mem::transmute::<[__m128i; 2], [u64; 4]>(halves), entry);
        });
    }
    telling.end(table);
    crate::tablefill::note(table, layout);
    said(&FILLED, 1);
    true
}

/// With `check`: compares the table the title has just filled with what [`fill`] would have put
/// there. (The title's fill has brought all loose bytes in, so the walk finds none and calls
/// nothing.) The first differences are said, and how many tables and entries were compared.
#[inline]
pub fn check(which: usize, block: u64, layout: u64, table: u64) {
    if mode() == Mode::Check && layout != 0 {
        compare(which, block, layout, table);
    }
}

#[inline(never)]
fn compare(which: usize, block: u64, layout: u64, table: u64) {
    let Some(placed) = PLACED.get() else { return };
    let bound = &placed.bound[which];
    let (mut same, mut other) = (0, 0);
    // SAFETY: as in [`fill`]; the table is the one the title's fill has just written.
    unsafe {
        placed.walk(bound, block as usize - bound.block, layout, |entry, record| {
            let ours = (record as *const [u64; 4]).read_unaligned();
            let theirs = ((table + u64::from(entry & INDEX) * 32) as *const [u64; 4]).read_unaligned();
            if ours == theirs {
                same += 1;
                return;
            }
            other += 1;
            static SAID: AtomicU32 = AtomicU32::new(0);
            if SAID.fetch_add(1, Relaxed) < 20 {
                tracing::warn!(which, entry = format_args!("{entry:#x}"), ?ours, ?theirs, "native tables: a record is other than the title's");
            }
        });
    }
    COMPARED[1].fetch_add(same, Relaxed);
    COMPARED[2].fetch_add(other, Relaxed);
    said(&COMPARED[0], 1);
}

/// Tables filled natively; with `check` the tables compared, and their entries the same and other.
static FILLED: AtomicU64 = AtomicU64::new(0);
static COMPARED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Counts `by` more in `count`, by the thread's own store (`crate::lean`'s reason: no line of
/// memory all recording threads write at every table), and says the counts at the first and each
/// time the sum has doubled.
fn said(count: &'static AtomicU64, by: u64) {
    /// Tables a thread counts for itself before it adds them.
    const EACH: u64 = 4096;
    thread_local! {
        static MINE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let mine = MINE.get() + by;
    let first = count.load(Relaxed) == 0;
    if mine < EACH && !first {
        MINE.set(mine);
        return;
    }
    MINE.set(0);
    let before = count.fetch_add(mine, Relaxed);
    let now = before + mine;
    if before == 0 || now.leading_zeros() != before.leading_zeros() {
        let [compared, same, other] = std::array::from_fn(|n| COMPARED[n].load(Relaxed));
        tracing::info!(filled = FILLED.load(Relaxed), compared, same, other, "native tables: so far");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_follows_the_native_path_unless_it_is_said() {
        for native in [false, true] {
            let mode = |value| mode_of(value, || native);
            let follows = if native { Mode::On } else { Mode::Off };
            assert_eq!((mode(None), mode(Some(" "))), (follows, follows));
            assert_eq!((mode(Some("0")), mode(Some("OFF "))), (Mode::Off, Mode::Off));
            assert_eq!((mode(Some("1")), mode(Some("on"))), (Mode::On, Mode::On));
            assert_eq!(mode(Some(" Check")), Mode::Check);
        }
        assert_eq!((named(false), named(true)), ("CMAC", "CMAC Native"));
        assert_eq!(engine_name(), named(native()));
    }

    /// The parts of a layout's word, as the title's fill takes them: `and 7FFh`, `bextr 20Ch` or 4
    /// for a word whose bit 15 is set, `shr 0Bh` and `and 7FE0h` for the slot's place in bytes.
    #[test]
    fn a_layouts_word_is_taken_apart_as_the_title_does() {
        for word in [0u32, 0x0123_2345, 0x03FF_FFFF, 0x0200_9001, 0xFFFF_3456, 0x8001_7FFF] {
            assert_eq!(slot_of(word), (word & 0x7FF) as usize);
            let null = if (word as u16 as i16) < 0 { 4 } else { word >> 12 & 3 };
            assert_eq!(null_of(word), null as usize);
            for class in [SRV, UAV, CBV] {
                let entry = entry_of(word, class);
                assert_eq!((entry & INDEX) * 32, word >> 11 & 0x7FE0);
                assert_eq!(entry >> CLASS_SHIFT, class);
            }
        }
    }

    /// Room for a context, for objects, for a layout: bytes the walk writes through their address.
    #[repr(align(64))]
    struct Room<const N: usize>(std::cell::UnsafeCell<[u8; N]>);

    impl<const N: usize> Room<N> {
        fn new() -> Self {
            Self(std::cell::UnsafeCell::new([0; N]))
        }
        fn at(&self) -> usize {
            self.0.get() as usize
        }
        fn put<T: Copy>(&self, at: usize, value: T) {
            assert!(at + size_of::<T>() <= N);
            // SAFETY: within the room, checked above; one thread has it.
            unsafe { self.0.get().cast::<u8>().add(at).cast::<T>().write_unaligned(value) };
        }
        fn get<T: Copy>(&self, at: usize) -> T {
            assert!(at + size_of::<T>() <= N);
            // SAFETY: as in `put`.
            unsafe { self.0.get().cast::<u8>().add(at).cast::<T>().read_unaligned() }
        }
    }

    /// The walk finds the record of what is bound, brings loose bytes in once, with the title's
    /// function, and takes the record of nothing bound for an empty slot, by the word's kind.
    #[test]
    fn a_walk_finds_what_the_titles_fill_would_copy() {
        thread_local! {
            static BROUGHT: std::cell::RefCell<Vec<(usize, usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
            static OBJECT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        }
        extern "system" fn bring(_: usize, slot: usize, bytes: usize, many: usize) -> usize {
            BROUGHT.with_borrow_mut(|b| b.push((slot, bytes, many)));
            OBJECT.get()
        }
        let bring = bring as *const () as usize;
        let bound = Bound {
            block: 0x800,
            shader: 0x40,
            unordered: 0x140,
            constant: 0x240,
            shader_loose: 0x340,
            constant_loose: 0x380,
            view_record: 0x18,
            constant_record: 0x38,
            bring: [bring; 2],
        };
        // Objects, each with its record's address: a view's at 0, an unordered one's at 0x40, the
        // constants' at 0x80. (The records are only named here.)
        let objects = Room::<0x100>::new();
        objects.put(0x18, 0x1111_usize);
        objects.put(0x40 + 0x18, 0x2222_usize);
        objects.put(0x80 + 0x38, 0x3333_usize);
        OBJECT.set(objects.at() + 0x80);
        // The pointers to the records of nothing: five, five, one.
        let nothing = Room::<0x80>::new();
        for n in 0..5_usize {
            nothing.put(n * 8, 0xA0 + n);
            nothing.put(0x30 + n * 8, 0xB0 + n);
        }
        nothing.put(0x58, 0xC0_usize);
        let placed = Placed { bound: [bound; 2], nulls: [nothing.at(), nothing.at() + 0x30, nothing.at() + 0x58] };
        let context = Room::<0x800>::new();
        context.put(0x40 + 3 * 8, objects.at());
        context.put(0x140 + 2 * 8, objects.at() + 0x40);
        // Loose constants in slot 5: 48 bytes at 0x7777.
        context.put(0x240 + 5 * 8, 0x7777_usize);
        context.put(0x380 + 5 * 2, 48_u16);
        // Three shader resource views (one bound, two of nothing), two unordered ones, two constants.
        let layout = Room::<0x40>::new();
        layout.put(8, 9_u16);
        for (at, n) in [(11, 3_u8), (13, 2), (15, 2)] {
            layout.put(at, n);
        }
        let words = [0x0004_0003_u32, 0x0001_2007, 0x0000_9008, 0x0005_0002, 0x0006_1009, 0x0007_0005, 0x0008_0006];
        for (n, word) in words.into_iter().enumerate() {
            layout.put(24 + n * 4, word);
        }
        let walked = || {
            let mut found = Vec::new();
            // SAFETY: the rooms above, as the title lays its own out.
            unsafe { placed.walk(&bound, context.at(), layout.at() as u64, |entry, record| found.push((entry, record))) };
            found
        };
        let of = |k: u32, class: u32| k | class << CLASS_SHIFT;
        let want = [
            (of(4, SRV), 0x1111),
            (of(1, SRV), 0xA2),
            (of(0, SRV), 0xA4),
            (of(5, UAV), 0x2222),
            (of(6, UAV), 0xB1),
            (of(7, CBV), 0x3333),
            (of(8, CBV), 0xC0),
        ];
        assert_eq!(walked(), want);
        assert_eq!(BROUGHT.with_borrow(Vec::clone), [(5, 0x7777, 48)]);
        // The slot has the object now and nothing loose: the same table again, nothing brought.
        assert_eq!((context.get::<usize>(0x240 + 5 * 8), context.get::<u16>(0x380 + 5 * 2)), (objects.at() + 0x80, 0));
        assert_eq!(walked(), want);
        assert_eq!(BROUGHT.with_borrow(Vec::len), 1);
        // The entries are those the layer decodes from the same layout.
        let mut entries = Vec::new();
        let described = crate::tablefill::Described::Transient(layout.at() as u64);
        assert_eq!(crate::tablefill::entries(described, &mut entries), Some(9));
        assert_eq!(entries, want.map(|w| w.0));
    }
}
