//! `CMAC_AMD_HEAP_SAME` (AMD cards only, vendor 0x1002; on by default on an AMD card since 2026-12-29, =0 turns it off): of the fed graphics
//! heap's announcements, only the 1 KiB blocks the card does not hold already go over the copy
//! queue. Ours, 2026-12-29 (waste hunt item 1, the user's OK for this memory-system item).
//!
//! **Why.** Flight F0 (2026-12-29, `CMAC_SAME_COUNT`) [measured]: the heap is announced at
//! 30.4 MB a frame in the world; 20.3 MB of it (67 %) lies in whole blocks exactly as they were
//! sent last (cache write-backs 13.3 MB, transient releases 7.0 MB). On AMD the log said "fed
//! ... through the copy queue; nothing compared".
//!
//! **The route: no placement change.** The heap stays where it is on AMD (its card buffer in
//! the card's own memory, `direct::wanted()` false, so `Host`'s fed-heap pool is never put in
//! CPU-mapped memory). What is turned on is the copy-queue form of `CMAC_HEAP_SAME` that
//! `direct::start_queued` already had for a card the CPU does not map: [`crate::same::Same`]
//! (a 63-bit hash per block, a ticket per copy in flight, the card's own blocks) behind the
//! stripes' order locks, every write a queued copy (`Marks::queues`). None of the in-place
//! parts comes along: no mapping, no writes in place, no list names, no gathered small writes,
//! no cut epoch (`heapfeed::cut` stays off, `direct::wanted()` is false).
//!
//! **Every way bytes reach the card copy, and what keeps the hashes true** [read in code;
//! audit `research/wastehunt/heap-writers.md` A1-A12, B1-B13]:
//! - A1 the first fill (`heapfeed::fill`): one whole `Feed::queue`, outside `Same`; every
//!   block starts unknown (entry 0), so nothing is left out until a send of ours hashed it.
//! - A2/A3 the feed's own lock (unsharded): this switch needs the shards
//!   (`heapfeed::sharded`), so with `CMAC_OPT_FEED_UNLOCKED=0` or the diagnostics check it
//!   stays off ([`start`]).
//! - A4 small writes (< `same::LEAST`, or a range not looked at): `Marks::put` forgets their
//!   blocks under the stripes' locks before they are snapshotted and numbered.
//! - A5 gaps bridged at a submission and A7 retaken lost writes: `take_unannounced`, which
//!   forgets first.
//! - A6 large writes: `Marks::put_changed` compares, numbers and tickets them under the
//!   stripes' locks (`Shard::stage_runs`); the bytes are taken later and a block's hash goes
//!   in only if its ticket still stands ([`crate::same::Same::take`]).
//! - A8 no upload memory: `stage_runs` fails before its ticket, so the entries still name
//!   what the card holds; a write that was dropped never went up and changed nothing.
//! - A9 the layer's own writes: ordinary small announcements (A4).
//! - A11/A12 the early send and the upload rings: copies made from `Queued`, after the skip.
//! - B1-B10 the card writes the copy itself (shader stores, copies and RT sizes into it, views
//!   that may be written, the culling programs' whole-heap bind): `heapfeed::card_writes`,
//!   `writes_told`, `view_to_write`, `picks_views` and `kept` all reach `Same::card_writes`
//!   now (they asked `direct::in_use()`, which is true with this on); such a block is never
//!   left out again.
//! - B11 the card's own ranges (frame heaps 4 and 5): refused, and `cards_own` forgets the old
//!   and new ranges at each move.
//! - Heap re-made or resized, device reset: none happens. `fill` refuses a second heap,
//!   `FED` and `RANGE` and `direct::MARKS` are set once for the run, and the layer has no
//!   device-reset recovery; were one added, `direct::MARKS` would have to be dropped with it.
//!
//! **The check** (`=check`, a measurement): the same path, but every announcement goes over
//! whole, as without the switch, and what would be left out is counted. Two proofs run:
//! - **What the card holds** (the one that counts): the heap is read back from the card every
//!   other second (`host::samecheck`, the `CMAC_SAME_CHECK` machinery, turned on by itself for
//!   the heap alone while this check runs), and every block whose hash is known has to have
//!   that hash in the card's bytes. That sees what the hashes cannot see themselves: a copy
//!   order that is wrong, a writer of the card copy that was missed, a copy that was lost. A
//!   block found so at two looks running turns the skip off ([`card_look`]).
//! - **The compare** (a small one): of each announcement, at most [`PROVE_MOST`] left-out
//!   blocks are held against a byte shadow of what their newest send carried ([`Shadow`],
//!   kept in the same step as the hash): this only proves that equal hashes are equal bytes
//!   (a 63-bit collision), nothing about the card. A block whose title bytes or entry moved
//!   since its look is counted apart.
//!
//! With `=1` the first [`SELF_CHECK_FRAMES`] frames after the heap is made, and further frames
//! until [`SELF_CHECK_CARD_LOOKS`] of the card's read backs found the heap as known (and
//! [`SELF_CHECK_BLOCKS`] blocks were compared), at most [`SELF_CHECK_MOST_FRAMES`], run as the
//! check runs. A difference, or a self-check that ends with too few read backs, turns the skip
//! off for the run with a WARN: what the card is known to hold is forgotten, the whole heap is
//! sent once more, and from then on the heap is fed as today (no look, no stripes' locks).
//! The shadow is let go once the self-check is over.
//!
//! The read back's cost, only while the check runs [estimate]: a copy of the heap (174 MB) on
//! the graphics queue and 174 MB of read-back memory every other second.
//!
//! Black box: meta `speed.CMAC_AMD_HEAP_SAME` (the switch) and `amd.heap_same` (the state);
//! event 918 `amd.heap_same` every 5 s, event 919 `amd.heap_same_off` when the skip goes off.
//! Log: one line every 5 s (MB sent, MB left out, the compare's microseconds, the writers'
//! wait, the checks).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::same::{BLOCK, Runs, Same};

/// The switch's name.
pub(crate) const SWITCH: &str = "CMAC_AMD_HEAP_SAME";

static HEAP_SAME: crate::amd_speed::Switch = crate::amd_speed::Switch::new(SWITCH);

/// Black box code `amd.heap_same` (918), every 5 s: `aux` the way (0 left out, 1 checked, 2
/// whole); bytes sent of the announcements looked at and the small ones; bytes left out (with
/// `=check` or in the check: that would have been); `pack(proved, differed)`;
/// `pack(compare microseconds, writers' wait microseconds)`.
pub(crate) const EV_LINE: u16 = 918;
/// Black box code `amd.heap_same_off` (919), once, when the skip goes off: `aux` 1 the compare
/// found a block that differs, 2 the card's read back did, 3 the self-check ended with too few
/// read backs; the block (`u64::MAX` where none); blocks compared; blocks that differed;
/// frames since the heap was made.
pub(crate) const EV_OFF: u16 = 919;

/// With `=1`, the frames after the heap is made that run as `=check` runs.
pub(crate) const SELF_CHECK_FRAMES: u64 = 600;
/// And further frames until so many left-out blocks were compared ...
pub(crate) const SELF_CHECK_BLOCKS: u64 = 4096;
/// ... and so many of the card's read backs found the heap as known ...
pub(crate) const SELF_CHECK_CARD_LOOKS: u64 = 2;
/// ... at most so many frames in all.
pub(crate) const SELF_CHECK_MOST_FRAMES: u64 = 3600;
/// Left-out blocks compared against the shadow per announcement, at most (under the stripes'
/// locks: a bounded cost, about 16 KiB read and hashed).
pub(crate) const PROVE_MOST: usize = 16;

/// The shadow's bytes kept together.
const STRIPE: usize = 64 << 10;

/// What the switch asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    /// `=1`: unchanged blocks are left out (after the self-check).
    Skip,
    /// `=check`: all goes over; what would be left out is counted and proved.
    Check,
}

/// The mode for the switch's answer `on` (asked and an AMD card) and its value. Pure.
pub(crate) fn mode_for(on: bool, value: Option<&str>) -> Mode {
    match (on, value.map(|v| v.trim().to_ascii_lowercase())) {
        (false, _) => Mode::Off,
        (true, Some(v)) if v == "check" => Mode::Check,
        (true, _) => Mode::Skip,
    }
}

/// How one announcement goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// Only the runs the card does not hold.
    LeftOut = 0,
    /// Whole, and what would be left out proved.
    Checked = 1,
    /// Whole, unproved (the skip went off).
    Whole = 2,
}

/// Whether the self-check of `=1` still runs, `frames` after the heap was made with `proved`
/// blocks compared and `looks` read backs that found the heap as known. Pure.
pub(crate) fn self_check_due(frames: u64, proved: u64, looks: u64) -> bool {
    frames < SELF_CHECK_FRAMES
        || ((proved < SELF_CHECK_BLOCKS || looks < SELF_CHECK_CARD_LOOKS) && frames < SELF_CHECK_MOST_FRAMES)
}

/// Whether a self-check that is over proved enough: `looks` clean read backs. Pure.
pub(crate) fn self_check_passed(looks: u64) -> bool {
    looks >= SELF_CHECK_CARD_LOOKS
}

/// The way for `mode`, the skip gone off (`off`), and the self-check so far (`frames` since
/// the heap was made, blocks `proved`, clean read backs `looks`). A self-check that is over
/// without enough read backs leaves out nothing. Pure.
pub(crate) fn way_for(mode: Mode, off: bool, frames: u64, proved: u64, looks: u64) -> Way {
    match mode {
        Mode::Check => Way::Checked,
        Mode::Skip if off => Way::Whole,
        Mode::Skip if self_check_due(frames, proved, looks) => Way::Checked,
        Mode::Skip if !self_check_passed(looks) => Way::Whole,
        Mode::Skip => Way::LeftOut,
        Mode::Off => Way::Whole,
    }
}

/// The bytes the newest send of each block carried, kept while the check runs: per
/// [`STRIPE`], made when first written.
pub(crate) struct Shadow {
    stripes: Box<[Mutex<Option<Box<[u8]>>>]>,
    /// Bytes made, for the log.
    made: AtomicU64,
}

impl Shadow {
    pub(crate) fn new(len: usize) -> Shadow {
        Shadow { stripes: (0..len.div_ceil(STRIPE)).map(|_| Mutex::new(None)).collect(), made: AtomicU64::new(0) }
    }

    /// The lock of `block`'s stripe.
    pub(crate) fn lock(&self, block: usize) -> MutexGuard<'_, Option<Box<[u8]>>> {
        self.stripes[block * BLOCK / STRIPE].lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `bytes` are what the card holds of `block` now (`held`: its stripe's lock). Nothing once
    /// the shadow is let go (`kept` false, read under the lock: a take that began before
    /// [`Shadow::drop_all`] makes no stripe again).
    pub(crate) fn put(&self, held: &mut Option<Box<[u8]>>, block: usize, bytes: &[u8], kept: bool) {
        if !kept {
            return;
        }
        let stripe = held.get_or_insert_with(|| {
            self.made.fetch_add(STRIPE as u64, Relaxed);
            vec![0u8; STRIPE].into_boxed_slice()
        });
        let at = block * BLOCK % STRIPE;
        stripe[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// Whether `block`'s kept bytes are `bytes` (`held`: its stripe's lock).
    pub(crate) fn same(held: &Option<Box<[u8]>>, block: usize, bytes: &[u8]) -> bool {
        let at = block * BLOCK % STRIPE;
        held.as_deref().is_some_and(|stripe| &stripe[at..at + bytes.len()] == bytes)
    }

    /// Lets every stripe go: the bytes it held.
    fn drop_all(&self) -> u64 {
        for stripe in self.stripes.iter() {
            *stripe.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        self.made.swap(0, Relaxed)
    }
}

/// The run's state, from the heap's fill on.
struct Amd {
    mode: Mode,
    /// Presents when the heap was made.
    made_at: u64,
    shadow: Shadow,
}

static AMD: OnceLock<Amd> = OnceLock::new();
/// The skip went off for the run.
static OFF: AtomicBool = AtomicBool::new(false);
/// The shadow is kept (from the start; let go once no check runs any more).
static SHADOWING: AtomicBool = AtomicBool::new(false);

/// The counts of the 5 s line: announcements looked at, their bytes sent and left out; small
/// ones sent; blocks proved, moved meanwhile, differing; compare ns; writers' wait us.
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const LOOKED: usize = 0;
const SENT: usize = 1;
const LEFT: usize = 2;
const SMALL: usize = 3;
const PROVED: usize = 4;
const MOVED: usize = 5;
const DIFFERED: usize = 6;
const COMPARE_NS: usize = 7;
const WAIT_US: usize = 8;
/// Proved and differing in all (the self-check's).
static PROVED_ALL: AtomicU64 = AtomicU64::new(0);
static DIFFERED_ALL: AtomicU64 = AtomicU64::new(0);
/// The card's read backs of the heap, and those that found every known block as known.
static CARD_LOOKS: AtomicU64 = AtomicU64::new(0);
static CARD_LOOKS_CLEAN: AtomicU64 = AtomicU64::new(0);
/// The whole heap is to be sent once more (the skip went off): the next announcement does it.
static RESEND: AtomicBool = AtomicBool::new(false);

fn add(at: usize, n: u64) {
    if n != 0 {
        COUNTS[at].fetch_add(n, Relaxed);
    }
}

/// The mode the switch asks for (read once). `check` is not an on word of the switch reader:
/// it is read first, so it is said once as this switch's and not warned of as an unknown word.
fn asked_mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let value = std::env::var(SWITCH).ok();
        if value.as_deref().is_some_and(|v| v.trim().eq_ignore_ascii_case("check")) {
            let amd = crate::amd_speed::amd();
            tracing::info!(amd, on = amd, "{SWITCH}=check: the AMD speed plan's switch as a measurement (AMD cards only)");
            crate::blackbox::note_speed_switch(SWITCH, amd);
            return mode_for(amd, value.as_deref());
        }
        mode_for(HEAP_SAME.on(), value.as_deref())
    })
}

/// The heap of `len` bytes is made (`direct::start_queued`, under the feed's lock, before its
/// range is published), not in memory the CPU maps: whether it goes this way. `sharded`: the
/// announcements go through the shards. Nothing, and false, on another card or with it off.
pub(super) fn start(len: usize, sharded: bool) -> bool {
    let mode = asked_mode();
    if mode == Mode::Off {
        return false;
    }
    if !sharded {
        tracing::warn!(
            "{SWITCH}: the fed graphics heap's announcements do not go through the shards (CMAC_OPT_FEED_UNLOCKED=0 or the \
             heap's check); nothing is left out, the heap is fed as before"
        );
        crate::amd_speed::meta("amd.heap_same", "off: not sharded");
        return false;
    }
    let amd = Amd { mode, made_at: crate::overlay::perf::presents(), shadow: Shadow::new(len) };
    if AMD.set(amd).is_err() {
        return false;
    }
    SHADOWING.store(true, Relaxed);
    tracing::info!(
        ?mode,
        heap_mb = len as f64 / 1e6,
        hashes_mb = (len.div_ceil(BLOCK) * 13) as f64 / 1e6,
        self_check_frames = SELF_CHECK_FRAMES,
        "{SWITCH}: the fed graphics heap stays in the card's own memory and goes through the copy queue; of each announcement \
         only the 1 KiB blocks the card does not hold go over (=check: all go, what would be left out is proved)"
    );
    crate::amd_speed::meta("amd.heap_same", if mode == Mode::Check { "check" } else { "self-check" });
    true
}

/// Whether this way is in use (the heap made with it).
pub(super) fn on() -> bool {
    AMD.get().is_some()
}

fn frames_since(amd: &Amd) -> u64 {
    crate::overlay::perf::presents().saturating_sub(amd.made_at)
}

/// The way of the next announcement.
fn way(amd: &Amd) -> Way {
    way_for(amd.mode, OFF.load(Relaxed), frames_since(amd), PROVED_ALL.load(Relaxed), CARD_LOOKS_CLEAN.load(Relaxed))
}

/// Whether the skip is off for the run: the heap is then fed as without the switch (no look,
/// no stripes' locks: `heapfeed::written_sharded`, `direct::look`).
pub(super) fn off() -> bool {
    OFF.load(Relaxed) && on()
}

/// Whether the whole heap is to be sent once more now (once, after the skip went off).
pub(super) fn resend_due() -> bool {
    RESEND.load(Relaxed) && RESEND.swap(false, Relaxed)
}

/// Whether the card's read back of the heap is to run now (`host::samecheck`): while the
/// check runs (`=check`, or `=1`'s self-check), the skip not off.
pub(crate) fn reads_back() -> bool {
    AMD.get().is_some_and(|amd| !OFF.load(Relaxed) && way(amd) == Way::Checked)
}

/// `Marks::put_changed` of heap offsets `[from, to)` (title memory at `title`), under the
/// stripes' locks: `runs` are what [`Same::changed`] found, `hashes` the look's. The runs that
/// go over. `ns`: what the look and the compare took.
pub(super) fn decide(same: &Same, title: usize, (from, to): (usize, usize), hashes: &[u64], runs: Runs, ns: u64) -> Runs {
    let Some(amd) = AMD.get() else { return runs };
    let sent: usize = runs.iter().map(|&(a, b)| b - a).sum();
    add(LOOKED, 1);
    add(COMPARE_NS, ns);
    let way = way(amd);
    if way == Way::LeftOut {
        add(SENT, sent as u64);
        add(LEFT, (to - from - sent) as u64);
        return runs;
    }
    add(SENT, (to - from) as u64);
    add(LEFT, (to - from - sent) as u64);
    if way == Way::Checked {
        prove(amd, same, title, (from, to), hashes, &runs);
    }
    let mut whole = Runs::new();
    whole.push((from, to));
    whole
}

/// Each whole block of `[from, to)` that `runs` leave out against the shadow: title memory
/// read again, if its hash is still the look's and the entry still that hash, must be the
/// bytes the block's newest send carried.
fn prove(amd: &Amd, same: &Same, title: usize, range: (usize, usize), hashes: &[u64], runs: &[(usize, usize)]) {
    // (Under the stripes' locks: bounded, at most [`PROVE_MOST`] blocks, from a start that
    // moves on with each announcement.)
    static START: AtomicU64 = AtomicU64::new(0);
    let start = START.fetch_add(PROVE_MOST as u64 * 7 + 1, Relaxed) as usize;
    let found = proved(&amd.shadow, same, title, range, hashes, runs, start, PROVE_MOST);
    add(PROVED, found.proved);
    add(MOVED, found.moved);
    add(DIFFERED, found.differed);
    PROVED_ALL.fetch_add(found.proved, Relaxed);
    if let Some(block) = found.first_differing {
        DIFFERED_ALL.fetch_add(found.differed, Relaxed);
        turn_off(amd, 1, block);
    }
}

/// What [`proved`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) proved: u64,
    pub(crate) moved: u64,
    pub(crate) differed: u64,
    pub(crate) first_differing: Option<usize>,
}

/// [`prove`]'s look, with nothing counted: at most `most` left-out blocks, from the `start`th
/// whole block on (wrapping), so that a bounded look still reaches every part over time.
#[allow(clippy::too_many_arguments)]
pub(crate) fn proved(
    shadow: &Shadow,
    same: &Same,
    title: usize,
    (from, to): (usize, usize),
    hashes: &[u64],
    runs: &[(usize, usize)],
    start: usize,
    most: usize,
) -> Found {
    let mut found = Found::default();
    let blocks = same.whole_blocks(from, to);
    let mut bytes = [0u8; BLOCK];
    let n = blocks.len();
    let mut looked = 0;
    for i in (0..n).map(|i| (i + start % n.max(1)) % n) {
        if looked >= most {
            break;
        }
        let (block, hash) = (blocks.start + i, hashes[i]);
        // (A whole block lies in `[from, to)`; only the heap's last may be shorter.)
        let (a, b) = (block * BLOCK, ((block + 1) * BLOCK).min(to));
        let run = runs.partition_point(|&(_, end)| end <= a);
        if run < runs.len() && runs[run].0 < b {
            continue;
        }
        looked += 1;
        let len = (b - a).min(BLOCK);
        let now = &mut bytes[..len];
        same.read_into(title + a, now);
        if crate::same::hash(now) != hash {
            found.moved += 1;
            continue;
        }
        let held = shadow.lock(block);
        if !same.holds(block, hash) || same.may_write(block) {
            found.moved += 1;
            continue;
        }
        if Shadow::same(&held, block, now) {
            found.proved += 1;
        } else {
            found.differed += 1;
            found.first_differing.get_or_insert(block);
        }
    }
    found
}

/// The skip goes off for the run (`why` 1 the compare, 2 the card's read back, 3 too few read
/// backs by the self-check's end), said once. What the card is known to hold is forgotten, and
/// the whole heap is sent once more by the next announcement ([`resend_due`]): a block left out
/// before this that the card did not hold is repaired. No lock is taken here.
fn turn_off(amd: &Amd, why: u16, block: usize) {
    if OFF.swap(true, Relaxed) {
        return;
    }
    super::direct::forget(0, usize::MAX);
    RESEND.store(true, Relaxed);
    let what = match why {
        1 => "a block left out differs from what its newest send carried",
        2 => "the card's read back found a block not as known",
        _ => "the self-check ended before the card's read back found the heap as known twice",
    };
    tracing::warn!(
        block,
        proved = PROVED_ALL.load(Relaxed),
        differed = DIFFERED_ALL.load(Relaxed),
        card_looks = CARD_LOOKS.load(Relaxed),
        card_looks_clean = CARD_LOOKS_CLEAN.load(Relaxed),
        frames = frames_since(amd),
        "{SWITCH}: {what}; the whole heap is sent once more, and nothing is left out for the rest of the run (fed as before)"
    );
    let meta = match why {
        1 => "off: the compare differed",
        2 => "off: the card's read back differed",
        _ => "off: too few read backs",
    };
    crate::amd_speed::meta("amd.heap_same", meta);
    crate::amd_speed::event(
        EV_OFF,
        why,
        [block as u64, PROVED_ALL.load(Relaxed), DIFFERED_ALL.load(Relaxed), frames_since(amd)],
    );
}

/// The bytes of a queued announcement's `runs` ([`Same::take`]); the shadow is kept with them
/// while a check may run.
pub(super) fn take(same: &Same, title: usize, ticket: u64, runs: &Runs, into: *mut u8) {
    match AMD.get() {
        Some(amd) if SHADOWING.load(Relaxed) => same.take_noted(
            title,
            ticket,
            runs,
            into,
            |block| amd.shadow.lock(block),
            |held, block, bytes| amd.shadow.put(held, block, bytes, SHADOWING.load(Relaxed)),
        ),
        _ => same.take(title, ticket, runs, into),
    }
}

/// A small announcement of `len` bytes went over whole (`Marks::put`).
pub(super) fn small(len: usize) {
    if on() {
        add(SMALL, len as u64);
    }
}

/// The frame's wait of a submission for the heap's writers (`HITCH_US[HITCH_HEAPFEED]`, the
/// fed heap's part of the black box's `wait_other_us`), for the 5 s line.
pub(crate) fn waited(us: u64) {
    if on() {
        add(WAIT_US, us);
    }
}

/// What a read back of the heap from the card found (`host::samecheck`): `looked` blocks known,
/// `wrong` of them not as known, `twice` of those not as known at the look before too.
pub(crate) fn card_look(looked: usize, wrong: usize, twice: usize) {
    let Some(amd) = AMD.get() else { return };
    let verdict = look_verdict(looked, wrong, twice);
    CARD_LOOKS.fetch_add(1, Relaxed);
    tracing::info!(looked, wrong, twice, ?verdict, "{SWITCH}: the card's read back of the heap");
    match verdict {
        LookVerdict::Clean => {
            CARD_LOOKS_CLEAN.fetch_add(1, Relaxed);
        }
        LookVerdict::Differs => {
            DIFFERED_ALL.fetch_add(twice as u64, Relaxed);
            turn_off(amd, 2, usize::MAX);
        }
        LookVerdict::Unsure => {}
    }
}

/// What one read back says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LookVerdict {
    /// Blocks were known and every one was as known.
    Clean,
    /// Nothing known, or blocks not as known once (they may have been sent meanwhile).
    Unsure,
    /// A block not as known at two looks running: the card does not hold what is known.
    Differs,
}

/// [`card_look`]'s verdict. Pure.
pub(crate) fn look_verdict(looked: usize, wrong: usize, twice: usize) -> LookVerdict {
    match () {
        _ if twice > 0 => LookVerdict::Differs,
        _ if looked > 0 && wrong == 0 => LookVerdict::Clean,
        _ => LookVerdict::Unsure,
    }
}

/// The 5 s line (`heapfeed::line`, every second).
pub(super) fn line() {
    let Some(amd) = AMD.get() else { return };
    static LAST: Mutex<Option<(std::time::Instant, u64)>> = Mutex::new(None);
    let now = std::time::Instant::now();
    let presents = crate::overlay::perf::presents();
    let frames = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let (at, was) = *last.get_or_insert((now, presents));
        if now.duration_since(at) < std::time::Duration::from_secs(5) {
            return;
        }
        *last = Some((now, presents));
        presents.saturating_sub(was).max(1) as f64
    };
    let c: [u64; 9] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let way = way(amd);
    if amd.mode == Mode::Skip && way != Way::Checked && SHADOWING.swap(false, Relaxed) {
        let mb = amd.shadow.drop_all() as f64 / 1e6;
        let looks = CARD_LOOKS_CLEAN.load(Relaxed);
        if !OFF.load(Relaxed) && !self_check_passed(looks) {
            turn_off(amd, 3, usize::MAX);
        }
        tracing::info!(
            proved = PROVED_ALL.load(Relaxed),
            differed = DIFFERED_ALL.load(Relaxed),
            card_looks = CARD_LOOKS.load(Relaxed),
            card_looks_clean = looks,
            shadow_mb = mb,
            "{SWITCH}: the self-check is over ({}); its shadow let go",
            if OFF.load(Relaxed) {
                "the skip is off"
            } else {
                "the card's read backs found the heap as known, unchanged blocks are left out from here on"
            }
        );
        if !OFF.load(Relaxed) {
            crate::amd_speed::meta("amd.heap_same", "on");
        }
    }
    let way = self::way(amd);
    let mb = |v: u64| v as f64 / 1e6 / frames;
    // (The compare's time is the look's hashing and the compare under the stripes' locks, each
    // timed on the title thread that announced and summed over all of them: processor time, not
    // a frame's wall time.)
    tracing::info!(
        "{SWITCH} ({}) per frame over {frames:.0} frames: {:.1} announcements looked at, {:.2} MB sent of them and {:.2} MB {} \
         ({:.1} %), {:.2} MB of small ones sent; the compare {:.1} us of title threads' time, the submissions' wait for the \
         heap's writers {:.1} us; blocks compared with the shadow: {} the same, {} moved meanwhile, {} differed (in all {} the \
         same, {} differed); the card's read backs {} ({} found it as known); the shadow {:.1} MB",
        match way {
            Way::LeftOut => "leaving out",
            Way::Checked => "checking, all sent",
            Way::Whole => "off, all sent",
        },
        c[LOOKED] as f64 / frames,
        mb(c[SENT]),
        mb(c[LEFT]),
        if way == Way::LeftOut { "left out" } else { "that would be left out" },
        if c[SENT] + c[LEFT] == 0 { 0.0 } else { 100.0 * c[LEFT] as f64 / (c[SENT] + c[LEFT]) as f64 },
        mb(c[SMALL]),
        c[COMPARE_NS] as f64 / 1e3 / frames,
        c[WAIT_US] as f64 / frames,
        c[PROVED],
        c[MOVED],
        c[DIFFERED],
        PROVED_ALL.load(Relaxed),
        DIFFERED_ALL.load(Relaxed),
        CARD_LOOKS.load(Relaxed),
        CARD_LOOKS_CLEAN.load(Relaxed),
        amd.shadow.made.load(Relaxed) as f64 / 1e6,
    );
    let pack = |a: u64, b: u64| (a & 0xFFFF_FFFF) | (b << 32);
    crate::amd_speed::event(
        EV_LINE,
        way as u16,
        [c[SENT] + c[SMALL], c[LEFT], pack(c[PROVED], c[DIFFERED]), pack(c[COMPARE_NS] / 1000, c[WAIT_US])],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_its_words_and_is_off_on_another_card() {
        assert_eq!(mode_for(false, Some("1")), Mode::Off);
        assert_eq!(mode_for(false, Some("check")), Mode::Off);
        assert_eq!(mode_for(true, Some("1")), Mode::Skip);
        assert_eq!(mode_for(true, Some(" Check ")), Mode::Check);
        assert_eq!(mode_for(true, None), Mode::Skip);
        // The plan's switch: on only where asked AND an AMD card.
        crate::amd_speed::test_card(false, || assert!(!HEAP_SAME.on() || std::env::var_os(SWITCH).is_none()));
    }

    #[test]
    fn the_self_check_runs_first_and_a_difference_ends_the_skip() {
        const LOOKS: u64 = SELF_CHECK_CARD_LOOKS;
        assert_eq!(way_for(Mode::Skip, false, 0, 0, 0), Way::Checked);
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_FRAMES - 1, u64::MAX, u64::MAX), Way::Checked);
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_FRAMES, SELF_CHECK_BLOCKS, LOOKS), Way::LeftOut);
        // Too few compared, or too few of the card's read backs: the check goes on, up to its most.
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_FRAMES, SELF_CHECK_BLOCKS - 1, LOOKS), Way::Checked);
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_FRAMES, SELF_CHECK_BLOCKS, LOOKS - 1), Way::Checked);
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_MOST_FRAMES, 0, LOOKS), Way::LeftOut);
        // Over without enough read backs: nothing is left out (and the line turns the skip off).
        assert_eq!(way_for(Mode::Skip, false, SELF_CHECK_MOST_FRAMES, u64::MAX, LOOKS - 1), Way::Whole);
        assert!(!self_check_passed(LOOKS - 1) && self_check_passed(LOOKS));
        assert_eq!(way_for(Mode::Skip, true, 0, 0, 0), Way::Whole);
        assert_eq!(way_for(Mode::Skip, true, 1 << 40, 1 << 40, 1 << 40), Way::Whole);
        assert_eq!(way_for(Mode::Check, false, 1 << 40, 1 << 40, 0), Way::Checked);
        assert_eq!(way_for(Mode::Check, true, 0, 0, 0), Way::Checked);
    }

    /// Going off asks for one whole resend, once, and is said once. (The only test that turns
    /// it off: the run's state is the process' own.)
    #[test]
    fn going_off_sends_the_whole_heap_once_more() {
        let amd = Amd { mode: Mode::Skip, made_at: 0, shadow: Shadow::new(STRIPE) };
        assert!(!resend_due());
        turn_off(&amd, 1, 9);
        assert!(OFF.load(Relaxed));
        assert!(resend_due(), "the whole heap once more");
        assert!(!resend_due(), "only once");
        turn_off(&amd, 2, usize::MAX);
        assert!(!resend_due(), "said and sent once for the run");
    }

    #[test]
    fn a_read_back_differs_only_at_two_looks_running() {
        assert_eq!(look_verdict(100, 0, 0), LookVerdict::Clean);
        assert_eq!(look_verdict(0, 0, 0), LookVerdict::Unsure, "nothing known proves nothing");
        assert_eq!(look_verdict(100, 3, 0), LookVerdict::Unsure, "sent meanwhile, maybe");
        assert_eq!(look_verdict(100, 3, 1), LookVerdict::Differs);
    }

    /// A bounded compare looks at no more than its most, and from where it is told to start.
    #[test]
    fn the_compare_under_the_locks_is_bounded() {
        static COUNTS: crate::same::Counts = crate::same::Counts::new();
        let len = 64 * BLOCK;
        let title = vec![5u8; len];
        let same = Same::new(len, 0, read, &COUNTS);
        let shadow = Shadow::new(len);
        let all = (0, len);
        let (_, runs) = look(&same, &title, all);
        send(&same, &shadow, &title, &runs);
        let (hashes, runs) = look(&same, &title, all);
        let at = title.as_ptr() as usize;
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, PROVE_MOST).proved, PROVE_MOST as u64);
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 60, PROVE_MOST).proved, PROVE_MOST as u64, "wrapping");
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 7, usize::MAX).proved, 64);
        // A wrong block past the bounded look is not found by it, and is found from its start.
        {
            let mut held = shadow.lock(40);
            shadow.put(&mut held, 40, &[1; BLOCK], true);
        }
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, PROVE_MOST).differed, 0);
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 40, PROVE_MOST).first_differing, Some(40));
        // Let go, the shadow takes nothing more.
        let mut held = shadow.lock(3);
        shadow.put(&mut held, 3, &[2; BLOCK], false);
        assert!(!Shadow::same(&held, 3, &[2; BLOCK]));
    }

    fn read(from: usize, into: *mut u8, len: usize) {
        // SAFETY: the tests' own bytes, both of `len`.
        unsafe { std::ptr::copy_nonoverlapping(from as *const u8, into, len) }
    }

    /// Sends `runs` of `title` as the heap's queued copies do, the shadow kept with them.
    fn send(same: &Same, shadow: &Shadow, title: &[u8], runs: &[(usize, usize)]) {
        let mut piece = vec![0u8; runs.iter().map(|&(a, b)| b - a).sum()];
        let ticket = same.queued(runs);
        same.take_noted(title.as_ptr() as usize, ticket, runs, piece.as_mut_ptr(), |b| shadow.lock(b), |held, b, bytes| {
            shadow.put(held, b, bytes, true)
        });
    }

    fn look(same: &Same, title: &[u8], range: (usize, usize)) -> (Vec<u64>, Runs) {
        let looked = crate::same::Looked::at(same, title.as_ptr() as usize, range);
        let hashes = looked.hashes().to_vec();
        let runs = same.changed(range.0, range.1, &hashes);
        (hashes, runs)
    }

    /// The check proves every left-out block against the bytes its newest send carried, and
    /// finds a block whose kept hash is not what the card got.
    #[test]
    fn the_check_proves_each_left_out_block_and_finds_a_wrong_one() {
        static COUNTS: crate::same::Counts = crate::same::Counts::new();
        let len = 3 * STRIPE + 512;
        let mut title = vec![5u8; len];
        let same = Same::new(len, 0, read, &COUNTS);
        let shadow = Shadow::new(len);
        let at = title.as_ptr() as usize;
        let all = (0, len);
        let (hashes, runs) = look(&same, &title, all);
        assert_eq!(runs[..], [all], "nothing known at first");
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, usize::MAX), Found::default());
        send(&same, &shadow, &title, &runs);
        let blocks = len.div_ceil(BLOCK) as u64;
        // All left out, all proved (the last, shorter block too).
        let (hashes, runs) = look(&same, &title, all);
        assert!(runs.is_empty());
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, usize::MAX), Found { proved: blocks, ..Found::default() });
        // One block changed: sent, the rest proved; once sent it is proved again.
        title[STRIPE + 7] = 9;
        let (hashes, runs) = look(&same, &title, all);
        assert_eq!(runs[..], [(STRIPE, STRIPE + BLOCK)]);
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, usize::MAX).proved, blocks - 1);
        send(&same, &shadow, &title, &runs);
        let (hashes, runs) = look(&same, &title, all);
        assert_eq!(proved(&shadow, &same, at, all, &hashes, &runs, 0, usize::MAX).proved, blocks);
        // Title memory that moves between the look and the proof is counted apart.
        let (hashes, runs) = look(&same, &title, all);
        title[2 * BLOCK] = 1;
        let found = proved(&shadow, &same, title.as_ptr() as usize, all, &hashes, &runs, 0, usize::MAX);
        assert_eq!((found.proved, found.moved, found.differed), (blocks - 1, 1, 0));
        title[2 * BLOCK] = 5;
        // A block the card may write is never left out, so never proved.
        same.card_writes(5 * BLOCK, 6 * BLOCK);
        let (hashes, runs) = look(&same, &title, all);
        assert_eq!(runs[..], [(5 * BLOCK, 6 * BLOCK)]);
        // A wrong kept hash (here: the shadow told other bytes than were sent) is found.
        {
            let mut held = shadow.lock(9);
            shadow.put(&mut held, 9, &[0xEE; BLOCK], true);
        }
        let found = proved(&shadow, &same, at, all, &hashes, &runs, 0, usize::MAX);
        assert_eq!((found.differed, found.first_differing), (1, Some(9)));
        assert_eq!(found.proved, blocks - 2);
    }

    #[test]
    fn the_shadow_keeps_blocks_by_their_stripe() {
        let shadow = Shadow::new(3 * STRIPE + 100);
        let block = STRIPE / BLOCK + 3;
        let bytes = [7u8; BLOCK];
        {
            let mut held = shadow.lock(block);
            assert!(!Shadow::same(&held, block, &bytes), "nothing kept yet");
            shadow.put(&mut held, block, &bytes, true);
            assert!(Shadow::same(&held, block, &bytes));
            assert!(!Shadow::same(&held, block + 1, &bytes));
        }
        // The last block may be short.
        let last = (3 * STRIPE + 100) / BLOCK;
        let mut held = shadow.lock(last);
        shadow.put(&mut held, last, &[9u8; 100], true);
        assert!(Shadow::same(&held, last, &[9u8; 100]) && !Shadow::same(&held, last, &[8u8; 100]));
        drop(held);
        assert_eq!(shadow.drop_all(), 2 * STRIPE as u64);
        assert!(!Shadow::same(&shadow.lock(block), block, &bytes));
    }
}
