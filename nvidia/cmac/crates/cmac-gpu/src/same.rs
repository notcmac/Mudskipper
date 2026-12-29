//! Of what the title says it wrote, only the bytes the card does not hold
//! already go over. Ours, 2026-12-25.
//!
//! - `CMAC_HEAP_SAME` (on unless `0`; needs `CMAC_REBAR_FED_HEAP`): in the
//!   title's graphics heap (`crate::heapfeed`).
//! - `CMAC_OBJECT_SAME` (on unless `0`): in buffer objects and in taken buffers
//!   (`crate::shadow`, its `closesame`).
//!
//! The title writes its caches back over whole pools at every frame, whatever
//! changed in them, and closes a lock on a whole object for a few bytes. On the
//! console a line nobody wrote goes nowhere, so that costs next to nothing
//! there. Here every announced byte went to the card again: in the city 33 MB of
//! the heap, 19.8 MB of objects and 6 MB of taken buffers a frame, of which 23.7,
//! 18.4 and 4.9 MB were what had gone up the time before (`CMAC_SAME_COUNT`).
//! Most went as copies at the front of a submission, and the card's cores waited
//! about 0.9 ms a frame for them (Nsight Systems, RTX 5070 Ti).
//!
//! **What is kept.** A hash of 63 bits for each [`BLOCK`] bytes of the memory
//! (the heap, or one copy's): of the bytes the newest send of that block carried.
//! An announcement of [`LEAST`] bytes or more is hashed block by block first;
//! then, with every other send of the range kept out (the heap's stripes, a
//! copy's own lock), the blocks whose hash is the one kept are left out, and what
//! remains goes over in runs ([`Same::changed`]).
//!
//! **Why the card ends with the same bytes.**
//! - A hash is kept only of bytes that were sent: they are copied into memory
//!   of ours, hashed there, and go on from there. The title may write them
//!   meanwhile; what is kept is what the card got.
//! - A queued copy takes its bytes after the locks are let go. Until then its
//!   blocks hold the ticket of that announcement, which equals no hash, and the
//!   hash goes in only if the ticket still stands: a later send of the block has
//!   put its own there.
//! - A block sent in part, or on another way (a small write, a gap between two
//!   small writes filled from title memory), is forgotten: the next announcement
//!   of it goes over.
//! - The bytes compared are read after the announcement began. If they are what
//!   the newest send carried, the card holds, once the copies queued have run,
//!   what this announcement would have left there.
//!
//! **What the card writes itself.** The title's CPU may write the very bytes it
//! wrote before over what a shader left there (a counter set to zero again).
//! That has to reach the card, and nothing in title memory tells it from a line
//! that was not written. So a block that a shader or a copy on the card was ever
//! given to write is never left out ([`Same::card_writes`]). One of a taken buffer
//! that lists copy into on the card is sent while such a list is not done, and
//! once more after that ([`Same::lend`]): the title has rings that small copies
//! walk through, and in the end each of their blocks had been written once.
//!
//! Given to write is not having a view made: the title keeps one unordered view
//! over its whole heap. It is a program that stores being bound with the view in
//! a table entry it names, with a root view or with a pointer; and, from the
//! first such program on that may use a view its bind does not name, every view
//! there is ([`Views`], [`picks`]). The title's programs of that kind (the ones
//! that move the points of characters) store by an element's number alone and by
//! the view's format: only views that have one count for them. (For a program that
//! stores by the element alone, those of records count too, and the first bytes of
//! a raw view, whose elements have no size on the console. The title's view over
//! the whole heap may be such a one.)
//!
//! `CMAC_SAME_CHECK=1` proves it on a card (`crate::host`, its `samecheck`).

use std::sync::atomic::{
    AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::AcqRel, Ordering::Acquire, Ordering::Relaxed, Ordering::Release, Ordering::SeqCst, fence,
};

/// Bytes a hash is of.
pub(crate) const BLOCK: usize = 1 << 10;

/// The fewest bytes of an announcement that is looked at: one whole block lies
/// in it, wherever it begins.
pub(crate) const LEAST: usize = 2 * BLOCK;

/// Title bytes read at a time into memory of ours before they are hashed.
const CHUNK: usize = 16 * BLOCK;

/// Set in a block's entry while the bytes of its newest send are not taken yet;
/// the bits below name the announcement.
const TICKET: u64 = 1 << 63;

/// Runs of offsets `[from, to)`, apart and in order.
pub(crate) type Runs = smallvec::SmallVec<[(usize, usize); 8]>;

/// Reads title memory (from, into, bytes); zeros for what cannot be read.
pub(crate) type Read = fn(usize, *mut u8, usize);

/// Bytes looked at, left out, sent, unchanged but the card may write them; runs
/// sent, announcements looked at, announcements with nothing to send.
pub(crate) struct Counts([AtomicU64; 7]);
const LOOKED: usize = 0;
const LEFT_OUT: usize = 1;
const SENT: usize = 2;
const CARDS: usize = 3;
const RUNS: usize = 4;
const RANGES: usize = 5;
const NOTHING: usize = 6;

impl Counts {
    pub(crate) const fn new() -> Counts {
        Counts([const { AtomicU64::new(0) }; 7])
    }

    fn add(&self, at: usize, n: usize) {
        if n != 0 {
            self.0[at].fetch_add(n as u64, Relaxed);
        }
    }

    /// The meter's words, `frames` frames after the last; `None`: nothing was
    /// looked at.
    pub(crate) fn words(&self, frames: f64) -> Option<String> {
        let c = self.0.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
        (c[RANGES] != 0.0).then(|| {
            format!(
                "{:.1} looked at ({:.2} MB), {:.2} MB left out, {:.2} MB sent in {:.1} runs, {:.1} with nothing to send; {:.2} MB \
                 sent though unchanged, as the card may write there",
                c[RANGES],
                c[LOOKED] / 1e6,
                c[LEFT_OUT] / 1e6,
                c[SENT] / 1e6,
                c[RUNS],
                c[NOTHING],
                c[CARDS] / 1e6,
            )
        })
    }
}

/// Which views a program that stores may use though its bind does not name them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub(crate) enum Picked {
    None = 0,
    /// Those with a format: it stores by one, which takes a view that has one.
    Formats = 1,
    /// Those with elements, and the first bytes of the raw ones ([`shown`]).
    Elements = 2,
    Any = 3,
}

/// What an unordered view is on the console.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shape {
    /// Bytes.
    Raw,
    /// Records of so many bytes.
    Records,
    /// Elements of a format.
    Format,
}

/// The most that a program bound so far may use ([`picks`]).
static PICKED: AtomicU8 = AtomicU8::new(0);

/// Through which unordered views shaders may write though no bind names them ([`picks`]).
pub(crate) fn picked() -> Picked {
    match PICKED.load(SeqCst) {
        0 => Picked::None,
        1 => Picked::Formats,
        2 => Picked::Elements,
        _ => Picked::Any,
    }
}

/// The bytes a store by an element's number alone reaches through a raw view: its elements have
/// no size, and it stores four dwords at most.
const RAW_REACH: usize = 16;

/// Program `hash`, about to be bound, stores and may use a view that its bind
/// does not name (`crate::pipeline`, its `picks_views`). Whether more views count
/// as the card's to write from here on.
pub(crate) fn picks(hash: &str, how: &crate::tune::check::sites::Picks) -> bool {
    if crate::cardzones::times() {
        static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if said.len() < 200 && !said.iter().any(|h| h == hash) {
            tracing::info!(
                program = hash,
                why = how.why.words(),
                how = how.how,
                through = ?how.through,
                "this program stores through a view its bind does not name"
            );
            said.push(hash.to_owned());
        }
    }
    let now = how.through;
    if picked() >= now || PICKED.fetch_max(now as u8, SeqCst) >= now as u8 {
        return false;
    }
    fence(SeqCst);
    tracing::info!(
        program = hash,
        through = ?now,
        "CMAC_HEAP_SAME, CMAC_OBJECT_SAME: this program stores and may use views no table entry it names shows; what \
         unordered views show counts as the card's to write from here on (through: which of them)"
    );
    true
}

/// What of a view of `[from, to)` a program reaches that may use `through`.
fn shown(from: usize, to: usize, shape: Shape, through: Picked) -> Option<(usize, usize)> {
    let to = match (through, shape) {
        (Picked::Any, _) | (Picked::Elements, Shape::Records | Shape::Format) | (Picked::Formats, Shape::Format) => to,
        (Picked::Elements, Shape::Raw) => to.min(from.saturating_add(RAW_REACH)),
        (Picked::Formats, _) | (Picked::None, _) => from,
    };
    (from < to).then_some((from, to))
}

/// What programs may use, each kept by itself; [`Picked`]'s number less one is the place.
const THROUGH: [Picked; 3] = [Picked::Formats, Picked::Elements, Picked::Any];

/// What the unordered views of a stretch show: written by nobody until a program
/// is bound that may use one its bind does not name ([`picks`]). Whoever notes a
/// view asks [`picked`] after it, and `picks` comes before a look at what is noted.
pub(crate) struct Views {
    /// From the first to the last byte of what each of [`THROUGH`] reaches.
    of: [[AtomicUsize; 2]; THROUGH.len()],
}

impl Views {
    pub(crate) const fn new() -> Views {
        Views { of: [const { [AtomicUsize::new(usize::MAX), AtomicUsize::new(0)] }; THROUGH.len()] }
    }

    /// A view of `[from, to)` is made, on the console of this `shape`. What
    /// of it the card may write already, by what is bound so far.
    pub(crate) fn note(&self, from: usize, to: usize, shape: Shape) -> Option<(usize, usize)> {
        for (at, through) in self.of.iter().zip(THROUGH) {
            if let Some((from, to)) = shown(from, to, shape, through) {
                at[0].fetch_min(from, SeqCst);
                at[1].fetch_max(to, SeqCst);
            }
        }
        fence(SeqCst);
        shown(from, to, shape, picked())
    }

    /// What the card may write of them by what is bound so far, from the first
    /// to the last byte (`from >= to`: nothing).
    pub(crate) fn written(&self) -> (usize, usize) {
        match (picked() as usize).checked_sub(1) {
            None => (usize::MAX, 0),
            Some(at) => (self.of[at][0].load(SeqCst), self.of[at][1].load(SeqCst)),
        }
    }
}

/// [`Views`] by the block, for a stretch with many of them (the title's heap):
/// between two views lies what neither shows.
pub(crate) struct ViewBlocks {
    /// A bit per [`BLOCK`], for each of [`THROUGH`].
    bits: std::sync::Mutex<[Vec<u64>; THROUGH.len()]>,
}

impl ViewBlocks {
    pub(crate) const fn new() -> ViewBlocks {
        ViewBlocks { bits: std::sync::Mutex::new([const { Vec::new() }; THROUGH.len()]) }
    }

    /// As [`Views::note`].
    pub(crate) fn note(&self, from: usize, to: usize, shape: Shape) -> Option<(usize, usize)> {
        {
            let mut bits = self.bits.lock().unwrap_or_else(|e| e.into_inner());
            for (bits, through) in bits.iter_mut().zip(THROUGH) {
                let Some((from, to)) = shown(from, to, shape, through) else { continue };
                let most = (to - 1) / BLOCK / 64 + 1;
                if bits.len() < most {
                    bits.resize(most, 0);
                }
                for (word, new) in words(from, to) {
                    bits[word] |= new;
                }
            }
        }
        fence(SeqCst);
        shown(from, to, shape, picked())
    }

    /// As [`Views::written`], in runs of whole blocks.
    pub(crate) fn written(&self) -> Vec<(usize, usize)> {
        let Some(at) = (picked() as usize).checked_sub(1) else { return Vec::new() };
        let bits = self.bits.lock().unwrap_or_else(|e| e.into_inner());
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for block in (0..bits[at].len() * 64).filter(|b| bits[at][b / 64] & 1 << (b % 64) != 0) {
            match runs.last_mut() {
                Some(run) if run.1 == block * BLOCK => run.1 += BLOCK,
                _ => runs.push((block * BLOCK, (block + 1) * BLOCK)),
            }
        }
        runs
    }
}

/// Programs whose bind names the title's one view of its whole graphics heap and
/// that write nothing, through it, where the title's processor alone does
/// (`crate::heapfeed::processors_part`: the two pools, and the frame heaps' buffers
/// below their top cursor): the scene's culling, which counts into the
/// records of draws and lists what is drawn. Any other program given that view may
/// write all of it.
///
/// Each was found with `CMAC_SAME_CHECK=2`, which takes every program for one of
/// them, says which are given the view, and reads the heap back from the card.
/// Three flights in three places (2026-12-25), 230 looks at 50 MB each: always
/// these seven; what they had written lay at the top of one frame heap's two
/// buffers and in the card's own ranges.
const KEEP_OFF_THE_PROCESSORS: [&str; 7] = [
    "17af15c4015cb4b6",
    "1c4b3c0547e3e6fa",
    "42f717f1b4d18e94",
    "55679a0547649d0b",
    "89d08e561897d4e5",
    "9209777e8face9dd",
    "fdd56d97a806bcca",
];

thread_local! {
    /// Whether the program this thread binds stores, and is one of
    /// [`KEEP_OFF_THE_PROCESSORS`] ([`bound`]).
    static KEEPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The stage whose bind is under way on this thread ([`asking`]): its kind and its
    /// program's hash.
    static ASKING: std::cell::Cell<Option<(&'static str, *const str)>> = const { std::cell::Cell::new(None) };
    /// Whether its tables are looked at now ([`bound`]).
    static TABLES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Program `hash` is bound on this thread (`""`: none any more).
pub(crate) fn bound(hash: &str, stores: bool) {
    KEEPS.set(stores && (KEEP_OFF_THE_PROCESSORS.contains(&hash) || !hash.is_empty() && crate::host::same_check_trusts()));
    TABLES.set(!hash.is_empty());
}

/// The bind of a stage, for as long as this lives ([`asking`]).
pub(crate) struct Asking<'a>(Option<(&'static str, *const str)>, std::marker::PhantomData<&'a str>);

/// The stage `stage` of program `hash` is bound on this thread as long as what this
/// returns lives; `writes`: it may write what the card holds. For the lines about who
/// had the heap marked (`crate::heapfeed`, its `lost`, 2026-12-29).
pub(crate) fn asking<'a>(stage: &'static str, hash: &'a str, writes: bool) -> Asking<'a> {
    if writes {
        crate::heapfeed::writer_bound(hash);
    }
    Asking(ASKING.replace(Some((stage, std::ptr::from_ref(hash)))), std::marker::PhantomData)
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        ASKING.set(self.0);
    }
}

/// The stage whose bind is under way on this thread ([`asker`]).
pub(crate) struct Asker {
    pub(crate) stage: &'static str,
    pub(crate) hash: String,
    /// Its tables are looked at; else what it is given is a root view's or by address.
    pub(crate) tables: bool,
}

/// The stage whose bind is under way on this thread, if there is one ([`asking`]).
pub(crate) fn asker() -> Option<Asker> {
    let (stage, hash) = ASKING.get()?;
    // SAFETY: an [`Asking`] that borrows the letters lives on this thread: its end takes them
    // out of the cell again.
    let hash = unsafe { &*hash }.to_owned();
    Some(Asker { stage, hash, tables: TABLES.get() })
}

/// Whether the program this thread binds, given the whole heap to write (`by`:
/// where in the layer), writes nothing where the title's processor alone does.
pub(crate) fn keeps_off_the_processors(by: &'static std::panic::Location<'static>) -> bool {
    let keeps = KEEPS.get();
    if keeps && crate::host::same_check_trusts() {
        static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let program = BINDS.with_borrow(Clone::clone);
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&program) {
            tracing::info!(%program, "this program is given the whole graphics heap to write, by {by} (CMAC_SAME_CHECK=2: the processor's parts are not marked)");
            said.push(program);
        }
    }
    keeps
}

thread_local! {
    /// The program this thread binds ([`binding`]).
    static BINDS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// A measurement's (`CMAC_CARD_TIMES`): program `hash` is bound on this thread.
pub(crate) fn binding(hash: &str) {
    if crate::cardzones::times() {
        BINDS.with_borrow_mut(|binds| {
            binds.clear();
            binds.push_str(hash);
        });
    }
}

/// A measurement's: the program this thread bound last ([`binding`]).
pub(crate) fn bound_last() -> String {
    BINDS.with_borrow(Clone::clone)
}

/// A measurement's: the card was given `len` bytes at `at` of `whose` to write,
/// `new` of them not known before. Said for the first of each kind.
pub(crate) fn say_given(whose: &str, (at, len): (usize, usize), new: usize, by: &'static std::panic::Location<'static>) {
    type Given = (u32, String, usize, usize);
    static SAID: std::sync::Mutex<Vec<Given>> = std::sync::Mutex::new(Vec::new());
    const MOST: usize = 600;
    if new == 0 || !crate::cardzones::times() {
        return;
    }
    let program = BINDS.with_borrow(Clone::clone);
    // (By how much and from which MiB: a ring's place moves with every frame.)
    let given = (by.line(), program, at >> 20, len);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() >= MOST || said.contains(&given) {
        return;
    }
    tracing::info!(program = %given.1, "the card may write {len:#x} bytes at {at:#x} of {whose} ({new:#x} not known before), by {by}");
    said.push(given);
}

/// What the card holds of a stretch of title memory, as far as it is known.
/// Every range is of offsets from its first byte.
pub(crate) struct Same {
    /// Per block: 0 not known, a [`TICKET`], or the hash.
    held: Box<[AtomicU64]>,
    /// Per block a bit: the card may write it.
    card: Box<[AtomicU64]>,
    /// Per block the copies into it on lists that are not done yet ([`Same::lend`]).
    lent: Box<[AtomicU32]>,
    /// `CMAC_SAME_CHECK`: how often each block went over unchanged, as the card may
    /// write it.
    anyway: Option<Box<[AtomicU32]>>,
    /// From this offset on the card may write every byte.
    card_from: AtomicUsize,
    tickets: AtomicU64,
    /// The bytes there are. The last block may be a shorter one.
    len: usize,
    /// Unchanged bytes between two runs that are sent rather than have a copy of
    /// its own for each.
    join: usize,
    read: Read,
    counts: &'static Counts,
}

/// The words of a bit for each block, each with the bits of the blocks that
/// `[from, to)` (`from < to`) meets.
fn words(from: usize, to: usize) -> impl Iterator<Item = (usize, u64)> {
    let (first, last) = (from / BLOCK, (to - 1) / BLOCK);
    (first / 64..=last / 64).map(move |word| {
        let (a, b) = (first.max(word * 64), last.min(word * 64 + 63));
        (word, (u64::MAX >> (63 - (b - a))) << (a - word * 64))
    })
}

impl Same {
    /// For `len` bytes, of which nothing is known.
    pub(crate) fn new(len: usize, join: usize, read: Read, counts: &'static Counts) -> Same {
        let blocks = len.div_ceil(BLOCK);
        Same {
            held: (0..blocks).map(|_| AtomicU64::new(0)).collect(),
            card: (0..blocks.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
            lent: (0..blocks).map(|_| AtomicU32::new(0)).collect(),
            anyway: crate::host::same_check_on().then(|| (0..blocks).map(|_| AtomicU32::new(0)).collect()),
            card_from: AtomicUsize::new(usize::MAX),
            tickets: AtomicU64::new(0),
            len,
            join,
            read,
            counts,
        }
    }

    /// The blocks that lie whole in `[from, to)`.
    fn whole(&self, from: usize, to: usize) -> std::ops::Range<usize> {
        let first = from.div_ceil(BLOCK);
        first..if to == self.len { to.div_ceil(BLOCK) } else { to / BLOCK }.max(first)
    }

    /// Where `block` ends.
    fn end_of(&self, block: usize) -> usize {
        ((block + 1) * BLOCK).min(self.len)
    }

    /// What the card holds of the blocks that `[from, to)` meets is not known any
    /// more. A caller that keeps no other send of them out and reads title memory
    /// for the card calls this first: an announcement that still finds the hash
    /// read title memory before, so those bytes or later ones are read then.
    pub(crate) fn forget(&self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        for entry in self.held.iter().take((to - 1) / BLOCK + 1).skip(from / BLOCK) {
            entry.store(0, Release);
        }
        fence(SeqCst);
    }

    /// The card may write `[from, to)` from now on. How many of
    /// their blocks it was not known of.
    pub(crate) fn card_writes(&self, from: usize, to: usize) -> usize {
        let to = to.min(self.held.len() * BLOCK);
        if from >= to || from >= self.card_from.load(Acquire) {
            return 0;
        }
        let mut new = 0;
        for (word, bits) in words(from, to) {
            if self.card[word].load(Relaxed) & bits != bits {
                new += (bits & !self.card[word].fetch_or(bits, AcqRel)).count_ones() as usize;
            }
        }
        if (to - 1) / BLOCK + 1 == self.held.len() {
            self.card_from.fetch_min(from, AcqRel);
        }
        new
    }

    /// Whether every block that `[from, to)` meets is known as one the card may
    /// write.
    pub(crate) fn told(&self, from: usize, to: usize) -> bool {
        let to = to.min(self.held.len() * BLOCK);
        from >= to
            || from >= self.card_from.load(Acquire)
            || words(from, to).all(|(word, bits)| self.card[word].load(Acquire) & bits == bits)
    }

    /// Per block the hash of what the card holds, 0 where that is not known or
    /// the card may write (`CMAC_SAME_CHECK`).
    pub(crate) fn known(&self) -> Vec<u64> {
        let known = |(block, entry): (usize, &AtomicU64)| {
            let held = entry.load(Acquire);
            if held & TICKET != 0 || self.may_be_written(block) { 0 } else { held }
        };
        self.held.iter().enumerate().map(known).collect()
    }

    /// `CMAC_SAME_CHECK`: where blocks went over unchanged since this was asked last,
    /// as the card may write them: stretches from and to in blocks (up to 64 others
    /// between two), and how many blocks went.
    pub(crate) fn sent_anyway(&self) -> Vec<(usize, usize, u64)> {
        let mut stretches: Vec<(usize, usize, u64)> = Vec::new();
        for (block, times) in self.anyway.iter().flatten().enumerate() {
            let times = u64::from(times.swap(0, Relaxed));
            match stretches.last_mut() {
                _ if times == 0 => {}
                Some(last) if block <= last.1 + 64 => *last = (last.0, block + 1, last.2 + times),
                _ => stretches.push((block, block + 1, times)),
            }
        }
        stretches
    }

    fn may_be_written(&self, block: usize) -> bool {
        self.card[block / 64].load(Acquire) & 1 << (block % 64) != 0 || self.lent[block].load(SeqCst) != 0
    }

    /// The blocks that `[from, to)` meets.
    fn met(&self, from: usize, to: usize) -> &[AtomicU32] {
        let to = to.min(self.len);
        if from < to { &self.lent[from / BLOCK..(to - 1) / BLOCK + 1] } else { &[] }
    }

    /// A list that is being recorded copies into `[from, to)` on the card. Until
    /// that list is done ([`Same::returned`]) those blocks count as the card's to
    /// write.
    pub(crate) fn lend(&self, from: usize, to: usize) {
        for lent in self.met(from, to) {
            lent.fetch_add(1, SeqCst);
        }
    }

    /// The card is done with a list that [`Same::lend`] was told of, or it never
    /// ran. What the blocks hold is what it wrote there, or what was sent since:
    /// not known. The next send of each is known again. (Forgotten before they
    /// are given back: a send that went before the list's copy is never taken for
    /// what they hold, for its hash is gone, or its ticket is.)
    pub(crate) fn returned(&self, from: usize, to: usize) {
        self.forget(from, to.min(self.len));
        for lent in self.met(from, to) {
            lent.fetch_sub(1, SeqCst);
        }
    }

    /// The hashes of the blocks that lie whole in `[from, to)` as title memory
    /// (offset 0 at `title`) has them now. No lock needed.
    fn look(&self, title: usize, from: usize, to: usize, hashes: &mut Vec<u64>) {
        hashes.clear();
        let mut chunk = Chunk::new();
        let blocks = self.whole(from, to);
        let mut at = blocks.start * BLOCK;
        while hashes.len() < blocks.len() {
            let len = ((blocks.end - at / BLOCK) * BLOCK).min(CHUNK).min(self.len - at);
            hashes.extend(chunk.read(self.read, title + at, len).chunks(BLOCK).map(hash));
            at += len;
        }
        // Behind those reads and ahead of what is compared ([`Same::forget`]).
        fence(SeqCst);
    }

    /// The runs of `[from, to)` that have to go over, `hashes` being those of its
    /// whole blocks ([`Same::look`]): what the card is not known to hold, what it
    /// may write itself, the ends that are no whole block, and what lies between
    /// two of these if it is short. No other send of the range is under way.
    pub(crate) fn changed(&self, from: usize, to: usize, hashes: &[u64]) -> Runs {
        let mut runs = Runs::new();
        let mut add = |a: usize, b: usize| match runs.last_mut() {
            Some(last) if a - last.1 <= self.join => last.1 = b,
            _ => runs.push((a, b)),
        };
        let blocks = self.whole(from, to);
        debug_assert_eq!(blocks.len(), hashes.len());
        let (head, tail) = ((blocks.start * BLOCK).min(to), (blocks.end * BLOCK).min(self.len));
        if from < head {
            add(from, head);
        }
        let mut cards = 0;
        for (block, &hash) in blocks.zip(hashes) {
            let (a, b) = (block * BLOCK, self.end_of(block));
            if self.held[block].load(Acquire) == hash {
                if !self.may_be_written(block) {
                    continue;
                }
                cards += b - a;
                if let Some(anyway) = &self.anyway {
                    anyway[block].fetch_add(1, Relaxed);
                }
            }
            add(a, b);
        }
        if head <= tail && tail < to {
            add(tail, to);
        }
        let sent: usize = runs.iter().map(|&(a, b)| b - a).sum();
        self.counts.add(LOOKED, to - from);
        self.counts.add(LEFT_OUT, to - from - sent);
        self.counts.add(SENT, sent);
        self.counts.add(CARDS, cards);
        self.counts.add(RUNS, runs.len());
        self.counts.add(RANGES, 1);
        self.counts.add(NOTHING, usize::from(runs.is_empty()));
        runs
    }

    /// `runs` are written in place now, offset 0 mapped at `map` and in title
    /// memory at `title`. No other send of them is under way.
    pub(crate) fn write(&self, title: usize, map: usize, runs: &[(usize, usize)]) {
        for &(from, to) in runs {
            self.carry(title, (from, to), (map + from) as *mut u8, |_, entry, hash, _| entry.store(hash, Release));
        }
    }

    /// `runs` are queued as copies whose bytes are taken later, by [`Same::take`]
    /// with the ticket this returns. In the order they are queued.
    pub(crate) fn queued(&self, runs: &[(usize, usize)]) -> u64 {
        let ticket = TICKET | self.tickets.fetch_add(1, Relaxed);
        for &(from, to) in runs {
            for entry in self.held.iter().take((to - 1) / BLOCK + 1).skip(from / BLOCK) {
                entry.store(ticket, Release);
            }
        }
        ticket
    }

    /// The bytes of `runs`, queued under `ticket`, as title memory has them now,
    /// one run behind the other into `into`. No lock needed.
    pub(crate) fn take(&self, title: usize, ticket: u64, runs: &[(usize, usize)], into: *mut u8) {
        let mut at = 0;
        for &(from, to) in runs {
            // SAFETY: the piece was cut for the bytes of all runs.
            let dst = unsafe { into.add(at) };
            self.carry(title, (from, to), dst, |_, entry, hash, _| {
                let _ = entry.compare_exchange(ticket, hash, AcqRel, Relaxed);
            });
            at += to - from;
        }
    }

    /// [`Same::take`] that tells `kept` (its guard, the block, the block's bytes) of each
    /// whole block whose hash went in, with `lock` (block) held over the ticket's compare
    /// and the note: whoever takes the same lock sees the two as one step
    /// (`CMAC_AMD_HEAP_SAME`'s shadow, `crate::heapfeed`'s `amdsame`, 2026-12-29).
    pub(crate) fn take_noted<G>(
        &self,
        title: usize,
        ticket: u64,
        runs: &[(usize, usize)],
        into: *mut u8,
        lock: impl Fn(usize) -> G,
        kept: impl Fn(&mut G, usize, &[u8]),
    ) {
        let mut at = 0;
        for &(from, to) in runs {
            // SAFETY: the piece was cut for the bytes of all runs.
            let dst = unsafe { into.add(at) };
            self.carry(title, (from, to), dst, |block, entry, hash, bytes| {
                let mut held = lock(block);
                if entry.compare_exchange(ticket, hash, AcqRel, Relaxed).is_ok() && hash != 0 {
                    kept(&mut held, block, bytes);
                }
            });
            at += to - from;
        }
    }

    /// Whether `block`'s entry is the hash `hash` now (not a ticket, not 0).
    pub(crate) fn holds(&self, block: usize, hash: u64) -> bool {
        hash & TICKET == 0 && hash != 0 && self.held.get(block).is_some_and(|entry| entry.load(Acquire) == hash)
    }

    /// The blocks that lie whole in `[from, to)`, as [`Same::changed`] takes them.
    pub(crate) fn whole_blocks(&self, from: usize, to: usize) -> std::ops::Range<usize> {
        self.whole(from, to)
    }

    /// Title memory at `from` into `into`, by this one's reader (zeros where it faults).
    pub(crate) fn read_into(&self, from: usize, into: &mut [u8]) {
        (self.read)(from, into.as_mut_ptr(), into.len());
    }

    /// Whether the card may write `block` itself ([`Same::card_writes`], [`Same::lend`]).
    pub(crate) fn may_write(&self, block: usize) -> bool {
        self.may_be_written(block)
    }

    /// Title memory of `[from, to)` into `dst`, by way of memory of ours; `keep`
    /// is given each block's entry and what the card is known to hold of it from
    /// now on (0 for a block that is carried in part).
    fn carry(&self, title: usize, (from, to): (usize, usize), dst: *mut u8, keep: impl Fn(usize, &AtomicU64, u64, &[u8])) {
        let mut chunk = Chunk::new();
        let mut at = from;
        while at < to {
            let end = ((at / BLOCK + CHUNK / BLOCK) * BLOCK).min(to);
            let bytes = chunk.read(self.read, title + at, end - at);
            // SAFETY: `dst` has room for the run, and only this thread writes it now.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.add(at - from), bytes.len()) };
            while at < end {
                let block = at / BLOCK;
                let next = self.end_of(block).min(end);
                let whole = at == block * BLOCK && next == self.end_of(block);
                let these = &bytes[bytes.len() - (end - at)..][..next - at];
                keep(block, &self.held[block], if whole { hash(these) } else { 0 }, these);
                at = next;
            }
        }
    }

    /// The bytes the card may write, and all there are.
    pub(crate) fn cards(&self) -> (usize, usize) {
        let blocks: u32 = self.card.iter().map(|word| word.load(Relaxed).count_ones()).sum();
        (blocks as usize * BLOCK, self.held.len() * BLOCK)
    }
}

/// Memory of ours that title memory is read into.
#[repr(align(64))]
struct Chunk(std::mem::MaybeUninit<[u8; CHUNK]>);

impl Chunk {
    fn new() -> Chunk {
        Chunk(std::mem::MaybeUninit::uninit())
    }

    /// `len` bytes of title memory at `from`, as they are now.
    fn read(&mut self, read: Read, from: usize, len: usize) -> &[u8] {
        assert!(len <= CHUNK);
        let into = self.0.as_mut_ptr().cast::<u8>();
        read(from, into, len);
        // SAFETY: `read` filled the `len` bytes.
        unsafe { std::slice::from_raw_parts(into, len) }
    }
}

thread_local! {
    static HASHES: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The hashes of an announcement's whole blocks ([`Same::look`]), in this
/// thread's buffer, which they go back to.
pub(crate) struct Looked(Vec<u64>);

impl Looked {
    pub(crate) fn at(same: &Same, title: usize, (from, to): (usize, usize)) -> Looked {
        let mut hashes = HASHES.with(|kept| std::mem::take(&mut *kept.borrow_mut()));
        same.look(title, from, to, &mut hashes);
        Looked(hashes)
    }

    pub(crate) fn hashes(&self) -> &[u64] {
        &self.0
    }
}

impl Drop for Looked {
    fn drop(&mut self) {
        let hashes = std::mem::take(&mut self.0);
        HASHES.with(|kept| *kept.borrow_mut() = hashes);
    }
}

/// Odd numbers of mixed bits.
const KEYS: [u64; 4] = [0x2d35_8dcc_aa6c_78a5, 0x8bb8_4b93_962e_acc9, 0x4b33_a62e_d433_d4a3, 0x4d5a_2da5_1de1_aa47];

/// The 128-bit product of `a` and `b`, its halves folded (as
/// `crate::shadow::unchanged` has it, after wyhash).
#[inline(always)]
fn fold(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    product as u64 ^ (product >> 64) as u64
}

/// A block's hash: neither 0 nor a [`TICKET`]. (The last one's if it is shorter:
/// as if zeros followed. It always is as short.)
pub(crate) fn hash(block: &[u8]) -> u64 {
    if block.len() < BLOCK {
        let mut filled = [0; BLOCK];
        filled[..block.len()].copy_from_slice(block);
        return hash(&filled);
    }
    debug_assert_eq!(block.len(), BLOCK);
    let mut lanes = KEYS;
    for stripe in block.chunks_exact(64) {
        let word = |i: usize| u64::from_le_bytes(stripe[i * 8..i * 8 + 8].try_into().unwrap());
        lanes[0] = fold(word(0) ^ KEYS[1], word(1) ^ lanes[0]);
        lanes[1] = fold(word(2) ^ KEYS[2], word(3) ^ lanes[1]);
        lanes[2] = fold(word(4) ^ KEYS[3], word(5) ^ lanes[2]);
        lanes[3] = fold(word(6) ^ KEYS[0], word(7) ^ lanes[3]);
    }
    let [a, b, c, d] = lanes;
    (fold(fold(a ^ KEYS[3], b ^ KEYS[2]) ^ KEYS[1], fold(c ^ KEYS[1], d ^ KEYS[0]) ^ KEYS[0]) & !TICKET).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(seed: u64) -> impl FnMut() -> u64 {
        let mut x = seed;
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    fn over(len: usize, join: usize) -> Same {
        static COUNTS: Counts = Counts::new();
        // SAFETY: the tests' own memory, read on the thread that writes it.
        Same::new(len, join, |from, into, len| unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }, &COUNTS)
    }

    fn changed(same: &Same, title: &[u8], from: usize, to: usize) -> Runs {
        let mut hashes = Vec::new();
        same.look(title.as_ptr() as usize, from, to, &mut hashes);
        same.changed(from, to, &hashes)
    }

    #[test]
    fn a_hash_follows_every_byte_and_is_never_a_mark() {
        let mut next = numbers(0x9e37_79b9_7f4a_7c15);
        let mut block = [0u8; BLOCK];
        assert!(hash(&block) != 0 && hash(&block) & TICKET == 0);
        block.fill_with(|| (next() >> 24) as u8);
        let h = hash(&block);
        for at in 0..BLOCK {
            for bit in [0x01, 0x80] {
                block[at] ^= bit;
                assert_ne!(hash(&block), h, "byte {at} bit {bit:#x}");
                block[at] ^= bit;
            }
        }
        // Two changes that a plain sum or product would let cancel.
        for (a, b) in [(7, 15), (7, 71), (15, 79), (3, 7)] {
            block[a] ^= 0x80;
            block[b] ^= 0x80;
            assert_ne!(hash(&block), h);
            block[a] ^= 0x80;
            block[b] ^= 0x80;
        }
        let mut swapped = block;
        swapped.copy_within(64..128, 0);
        swapped[64..128].copy_from_slice(&block[..64]);
        assert_ne!(hash(&swapped), h);
    }

    #[test]
    fn only_what_the_card_does_not_hold_goes_over() {
        let len = 64 * BLOCK;
        let mut title = vec![7u8; len];
        let mut card = vec![0u8; len];
        let same = over(len, 0);
        let map = card.as_mut_ptr() as usize;
        assert_eq!(changed(&same, &title, 0, len)[..], [(0, len)], "nothing is known at first");
        same.write(title.as_ptr() as usize, map, &[(0, len)]);
        assert!(changed(&same, &title, 0, len).is_empty());
        title[5 * BLOCK + 3] = 1;
        title[9 * BLOCK] = 1;
        assert_eq!(changed(&same, &title, 0, len)[..], [(5 * BLOCK, 6 * BLOCK), (9 * BLOCK, 10 * BLOCK)]);
        // The ends that are no whole block always go.
        let (from, to) = (BLOCK + 8, 4 * BLOCK + 16);
        assert_eq!(changed(&same, &title, from, to)[..], [(from, 2 * BLOCK), (4 * BLOCK, to)]);
        // Joined where little lies between.
        let same = over(len, 3 * BLOCK);
        same.write(title.as_ptr() as usize, map, &[(0, len)]);
        title[5 * BLOCK + 3] = 2;
        title[9 * BLOCK] = 2;
        title[20 * BLOCK] = 2;
        assert_eq!(changed(&same, &title, 0, len)[..], [(5 * BLOCK, 10 * BLOCK), (20 * BLOCK, 21 * BLOCK)]);
    }

    /// An object's length is any: its last bytes are a block of their own.
    #[test]
    fn a_shorter_last_block_is_left_out_too() {
        for len in [2 * BLOCK + 1, 20 * BLOCK - 1, 33 * BLOCK + 512] {
            let mut title = vec![7u8; len];
            let mut card = vec![0u8; len];
            let same = over(len, 0);
            same.write(title.as_ptr() as usize, card.as_mut_ptr() as usize, &[(0, len)]);
            assert!(card == title);
            assert!(changed(&same, &title, 0, len).is_empty(), "{len} bytes");
            title[len - 1] = 1;
            let last = (len - 1) / BLOCK * BLOCK;
            assert_eq!(changed(&same, &title, 0, len)[..], [(last, len)]);
            let mut piece = vec![0u8; len - last];
            let ticket = same.queued(&[(last, len)]);
            same.take(title.as_ptr() as usize, ticket, &[(last, len)], piece.as_mut_ptr());
            assert!(piece == title[last..]);
            assert!(changed(&same, &title, 0, len).is_empty(), "{len} bytes");
            // Not with only a part of them.
            assert_eq!(changed(&same, &title, 0, len - 1)[..], [(last, len - 1)][..usize::from(len - 1 > last)]);
        }
    }

    #[test]
    fn a_block_the_card_may_write_always_goes_over() {
        let len = 200 * BLOCK;
        let title = vec![3u8; len];
        let mut card = vec![0u8; len];
        let same = over(len, 0);
        same.write(title.as_ptr() as usize, card.as_mut_ptr() as usize, &[(0, len)]);
        assert!(!same.told(70 * BLOCK, 70 * BLOCK + 1));
        assert_eq!(same.card_writes(70 * BLOCK + 5, 71 * BLOCK + 1), 2);
        assert_eq!(same.card_writes(70 * BLOCK, 72 * BLOCK), 0, "known already");
        assert!(same.told(70 * BLOCK, 72 * BLOCK) && same.told(5, 5));
        assert!(!same.told(70 * BLOCK - 1, 72 * BLOCK) && !same.told(70 * BLOCK, 72 * BLOCK + 1));
        let known = same.known();
        assert!(known[70] == 0 && known[71] == 0 && known[69] == hash(&title[..BLOCK]) && known[72] == known[69]);
        assert_eq!(changed(&same, &title, 0, len)[..], [(70 * BLOCK, 72 * BLOCK)]);
        // To the end of the heap, and past it.
        assert_eq!(same.card_writes(150 * BLOCK, usize::MAX), 50);
        assert_eq!(same.card_writes(160 * BLOCK, len), 0);
        assert!(same.told(150 * BLOCK, usize::MAX) && !same.told(149 * BLOCK, usize::MAX));
        assert_eq!(changed(&same, &title, 0, len)[..], [(70 * BLOCK, 72 * BLOCK), (150 * BLOCK, len)]);
    }

    /// Blocks that a list copies into go over while the list is not done, once
    /// more after it, and then no more.
    #[test]
    fn a_block_a_list_copies_into_goes_over_until_it_was_sent_after_the_list() {
        let len = 40 * BLOCK + 9;
        let title = vec![3u8; len];
        let mut card = vec![0u8; len];
        let (at, map) = (title.as_ptr() as usize, card.as_mut_ptr() as usize);
        let same = over(len, 0);
        same.write(at, map, &[(0, len)]);
        let theirs = [(7 * BLOCK, 9 * BLOCK)];
        same.lend(7 * BLOCK + 5, 8 * BLOCK + 1);
        same.lend(8 * BLOCK, 9 * BLOCK);
        assert!(same.known()[7] == 0 && same.known()[8] == 0 && same.known()[9] != 0);
        assert_eq!(changed(&same, &title, 0, len)[..], theirs);
        same.write(at, map, &theirs);
        assert_eq!(changed(&same, &title, 0, len)[..], theirs, "the lists are not done");
        // One of the two is done: the block that both write is still lent.
        same.returned(7 * BLOCK + 5, 8 * BLOCK + 1);
        same.write(at, map, &theirs);
        assert_eq!(changed(&same, &title, 0, len)[..], [(8 * BLOCK, 9 * BLOCK)]);
        same.returned(8 * BLOCK, 9 * BLOCK);
        assert_eq!(changed(&same, &title, 0, len)[..], [(8 * BLOCK, 9 * BLOCK)], "what the list wrote");
        same.write(at, map, &[(8 * BLOCK, 9 * BLOCK)]);
        assert!(changed(&same, &title, 0, len).is_empty());
        // A send whose bytes are taken after the list is done leaves nothing known.
        same.lend(3 * BLOCK, 4 * BLOCK);
        let runs = changed(&same, &title, 0, len);
        assert_eq!(runs[..], [(3 * BLOCK, 4 * BLOCK)]);
        let ticket = same.queued(&runs);
        same.returned(3 * BLOCK, 4 * BLOCK);
        let mut piece = vec![0u8; BLOCK];
        same.take(at, ticket, &runs, piece.as_mut_ptr());
        assert_eq!(changed(&same, &title, 0, len)[..], [(3 * BLOCK, 4 * BLOCK)]);
        // Past the end, and nothing at all.
        same.lend(40 * BLOCK, usize::MAX);
        same.lend(len, len + 5);
        same.lend(5, 5);
        same.returned(40 * BLOCK, usize::MAX);
        same.returned(len, len + 5);
        same.returned(5, 5);
        assert_eq!(changed(&same, &title, 0, len)[..], [(3 * BLOCK, 4 * BLOCK), (40 * BLOCK, len)]);
    }

    #[test]
    fn views_count_from_the_program_that_may_use_them() {
        // (The only test that tells of such programs: what is bound is the process' own.)
        let picks_views = |through| crate::tune::check::sites::Picks {
            why: crate::tune::check::Unchecked::HeapPicked,
            how: String::new(),
            through,
        };
        let (views, blocks) = (Views::new(), ViewBlocks::new());
        // A raw view of eight blocks, one of records in the last two, one of a format in the
        // last, one of nothing.
        let made = [
            (0, 8 * BLOCK, Shape::Raw),
            (6 * BLOCK, 8 * BLOCK, Shape::Records),
            (7 * BLOCK, 8 * BLOCK, Shape::Format),
            (9, 9, Shape::Format),
        ];
        for (from, to, shape) in made {
            assert_eq!((views.note(from, to, shape), blocks.note(from, to, shape)), (None, None));
        }
        let nothing = views.written();
        assert!(nothing.0 >= nothing.1 && blocks.written().is_empty());

        assert!(picks("a", &picks_views(Picked::Formats)));
        assert!(!picks("b", &picks_views(Picked::Formats)));
        assert_eq!(views.written(), (7 * BLOCK, 8 * BLOCK));
        assert_eq!(blocks.written(), [(7 * BLOCK, 8 * BLOCK)]);
        assert_eq!(views.note(0, BLOCK, Shape::Records), None);
        assert_eq!(blocks.note(0, 8, Shape::Raw), None);
        assert_eq!(blocks.note(5 * BLOCK, 5 * BLOCK + 8, Shape::Format), Some((5 * BLOCK, 5 * BLOCK + 8)));
        assert_eq!(blocks.written(), [(5 * BLOCK, 6 * BLOCK), (7 * BLOCK, 8 * BLOCK)]);

        assert!(picks("c", &picks_views(Picked::Elements)));
        assert!(!picks("d", &picks_views(Picked::Elements)) && !picks("e", &picks_views(Picked::Formats)));
        assert_eq!(views.written(), (0, 8 * BLOCK), "from the first to the last byte");
        assert_eq!(blocks.written(), [(0, BLOCK), (5 * BLOCK, 8 * BLOCK)]);
        assert_eq!(views.note(BLOCK, 4 * BLOCK, Shape::Raw), Some((BLOCK, BLOCK + RAW_REACH)));
        assert_eq!(blocks.note(BLOCK, BLOCK + 8, Shape::Raw), Some((BLOCK, BLOCK + 8)));
        assert_eq!(blocks.written(), [(0, 2 * BLOCK), (5 * BLOCK, 8 * BLOCK)]);

        assert!(picks("f", &picks_views(Picked::Any)));
        assert!(!picks("g", &picks_views(Picked::Elements)) && !picks("h", &picks_views(Picked::Any)));
        assert_eq!(blocks.written(), [(0, 8 * BLOCK)]);
        assert_eq!(blocks.note(200 * BLOCK, 201 * BLOCK, Shape::Raw), Some((200 * BLOCK, 201 * BLOCK)));
        assert_eq!(blocks.written(), [(0, 8 * BLOCK), (200 * BLOCK, 201 * BLOCK)]);
    }

    /// Who asks is known during a stage's bind on this thread, and at no other time.
    #[test]
    fn the_stage_that_is_bound_is_known_until_its_bind_is_over() {
        let who = || asker().map(|asker| (asker.stage, asker.hash, asker.tables));
        assert!(who().is_none());
        {
            let hash = String::from("17af15c4015cb4b6");
            bound(&hash, true);
            let _asks = asking("cs", &hash, true);
            assert_eq!(who(), Some(("cs", hash.clone(), true)));
            assert!(KEEPS.get());
            // Its tables are done: root views and memory by address come.
            bound("", false);
            assert_eq!(who(), Some(("cs", hash.clone(), false)));
            assert!(!KEEPS.get());
            {
                let _inner = asking("vs", "0123456789abcdef", false);
                assert_eq!(who(), Some(("vs", "0123456789abcdef".to_owned(), false)));
            }
            assert_eq!(who(), Some(("cs", hash.clone(), false)));
            let elsewhere = std::thread::spawn(|| asker().is_none());
            assert!(elsewhere.join().unwrap());
        }
        assert!(who().is_none());
    }

    #[test]
    fn a_forgotten_block_goes_over() {
        let len = 8 * BLOCK;
        let title = vec![3u8; len];
        let mut card = vec![0u8; len];
        let same = over(len, 0);
        same.write(title.as_ptr() as usize, card.as_mut_ptr() as usize, &[(0, len)]);
        same.forget(2 * BLOCK + 1, 2 * BLOCK + 2);
        same.forget(5 * BLOCK - 1, 5 * BLOCK + 1);
        same.forget(7 * BLOCK, 7 * BLOCK);
        assert_eq!(changed(&same, &title, 0, len)[..], [(2 * BLOCK, 3 * BLOCK), (4 * BLOCK, 6 * BLOCK)]);
    }

    /// Two queued copies of one block whose bytes are taken the other way round:
    /// the card ends with the later number's bytes, and so does what is kept.
    #[test]
    fn a_queued_copy_overtaken_by_a_later_one_leaves_no_hash() {
        let len = 4 * BLOCK;
        let mut title = vec![1u8; len];
        let same = over(len, 0);
        let at = |title: &[u8]| title.as_ptr() as usize;
        let run = [(BLOCK, 2 * BLOCK)];
        let (mut first, mut second) = (vec![0u8; BLOCK], vec![0u8; BLOCK]);
        let (a, b) = (same.queued(&run), same.queued(&run));
        assert_eq!(changed(&same, &title, BLOCK, 3 * BLOCK)[..], [(BLOCK, 3 * BLOCK)], "a ticket is no hash");
        same.take(at(&title), b, &run, second.as_mut_ptr());
        title.fill(2);
        same.take(at(&title), a, &run, first.as_mut_ptr());
        assert_eq!((first[0], second[0]), (2, 1));
        // The card holds 1 (`b` is the later copy): 2 has to go over.
        assert_eq!(changed(&same, &title, BLOCK, 3 * BLOCK)[..], [(BLOCK, 3 * BLOCK)]);
        title.fill(1);
        assert_eq!(changed(&same, &title, BLOCK, 3 * BLOCK)[..], [(2 * BLOCK, 3 * BLOCK)]);
    }

    /// The title writes here and there and announces wide ranges, small ones and
    /// ranges the card writes too; every announcement goes one of the ways there
    /// are. The card then holds title memory wherever it was announced.
    #[test]
    fn the_card_holds_what_was_announced_whatever_was_left_out() {
        const LEN: usize = 96 * BLOCK - 200;
        for join in [0, BLOCK, 4 * BLOCK] {
            let mut next = numbers(0x1234_5678_9abc_def1 ^ join as u64);
            let mut title = vec![0u8; LEN];
            // What the console's card would hold.
            let mut wanted = vec![0u8; LEN];
            let mut card = vec![0u8; LEN];
            let same = over(LEN, join);
            let base = title.as_ptr() as usize;
            let (mut left_out, mut sent) = (0, 0);
            for round in 0..20_000 {
                for _ in 0..next() % 3 {
                    let at = next() as usize % LEN;
                    let len = (next() as usize % 40).min(LEN - at);
                    // (Few values, so that a block often gets its old bytes back.)
                    title[at..at + len].fill((next() % 3) as u8);
                }
                if next() % 50 == 0 {
                    // The card writes a range it was given.
                    let at = (next() as usize % (LEN / 2 - 64)) & !15;
                    same.card_writes(at, at + 64);
                    wanted[at..at + 64].fill(0xEE);
                    card[at..at + 64].fill(0xEE);
                }
                let from = next() as usize % (LEN - 1);
                let most = if next() % 4 == 0 { 300 } else { LEN };
                let to = from + 1 + next() as usize % (LEN - from).min(most);
                wanted[from..to].copy_from_slice(&title[from..to]);
                if to - from < LEAST {
                    same.forget(from, to);
                    card[from..to].copy_from_slice(&title[from..to]);
                } else {
                    let runs = changed(&same, &title, from, to);
                    let bytes: usize = runs.iter().map(|&(a, b)| b - a).sum();
                    left_out += to - from - bytes;
                    sent += bytes;
                    if next() % 2 == 0 {
                        same.write(base, card.as_mut_ptr() as usize, &runs);
                    } else if !runs.is_empty() {
                        let ticket = same.queued(&runs);
                        let mut piece = vec![0u8; bytes];
                        same.take(base, ticket, &runs, piece.as_mut_ptr());
                        let mut at = 0;
                        for &(a, b) in &runs {
                            card[a..b].copy_from_slice(&piece[at..at + b - a]);
                            at += b - a;
                        }
                    }
                }
                assert!(card == wanted, "round {round}, join {join}");
            }
            assert!(left_out > sent / 4, "{left_out} left out, {sent} sent");
        }
    }
}
