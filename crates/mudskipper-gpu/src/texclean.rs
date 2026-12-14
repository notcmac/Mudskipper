//! The texture cleaner (`MUD_TEX_CLEANER=1`; off by default; 2026-12-13):
//! textures picked by index kept up to date with their memory when it is
//! rewritten with nothing told, rather than when the byte schedule's next
//! look happens to come (`crate::draw`'s `RECHECK_FRAMES`: 4, 12, 40, 120
//! and 400 frames after an upload).
//!
//! The drive of 2026-12-13 21:24-21:28 had 208 such late finds (a slot that
//! showed its memory's earlier bytes for 40 frames for most, 117-120 for
//! some, 1,797 at the most): a wrong texture that popped to the right one.
//! Three parts:
//!
//! 1. **Who wrote it** (always on, [`writers`]): each kind of writer of title
//!    memory notes the frame it wrote each 64 KiB in; a late find says which
//!    wrote its texture's memory since the upload (`writer=` of the
//!    `LATE FIND` line), and the ten-second line counts them.
//! 2. **Marks at the writes** (with the switch): a DirectStorage or file
//!    read landed, one of the title's copies done by us, a read back or a
//!    texture back put into title memory, a guarded block the title's
//!    processor wrote: the textures picked by index whose memory meets it
//!    ([`registry::Registry`], by 64 KiB) are marked, and the texture pass
//!    makes their look due (`HostHeap::texture_slots_cleaned`): the same look
//!    and upload the byte schedule makes, only sooner.
//! 3. **The cleaner** (with the switch, [`cleaner`]): a thread hashes those
//!    textures' memory as the looks do, the repeat offenders every 50 ms or
//!    so, then those uploaded in the last 10 s, then the rest in turn,
//!    within `MUD_TEX_CLEANER_MB_S` (400 MB/s by default); one found changed
//!    is marked as above.
//!
//! Nothing here shows anything: the pass decides, as for its own looks
//! (memory not there, reads on their way, the card's room). A mark is only
//! a look made sooner; a slot that holds another record since is forgotten.
//!
//! **Tuning round of 2026-12-13** (the drive of 22:18-22:21, frames over
//! 50 ms 50 against 13 without the cleaner):
//! - the registry is the cleaner thread's alone: the pass and the writers
//!   send it what they know over a channel ([`Msg`]), and take nothing it
//!   holds. In that drive the registry sat under a lock the pass took for
//!   each of some 10,000 uploads a second, and waited up to 5.2 ms for it in
//!   one call (15-24 ms a second in all) behind a thread below normal
//!   priority;
//! - the pass makes at most [`frame_most`] looks due a frame from the marks,
//!   of at most `MUD_TEX_CLEANER_FRAME_MB` (4 MB) of textures, repeat
//!   offenders first, then the writes', then the cleaner's, the oldest first
//!   in each; the rest wait for the next frames ([`pace::Spread`]);
//! - a look a mark made that finds the texture changed is not a late find
//!   of the schedule: it is said apart (`MARKED FIND`, `found_by`), so the
//!   `LATE FIND` count compares with the drives before.

pub mod writers;

mod cleaner;
mod pace;
mod registry;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

pub use writers::Writer;
pub(crate) use registry::{Key, Mark, SOURCES, Source};

/// [`on`] once read: 0 not yet, 1 off, 2 on.
static ON: AtomicU8 = AtomicU8::new(0);

/// Whether the cleaner is armed (`MUD_TEX_CLEANER`; on by default), or
/// `MUD_AB` names it: the writers and the pass tell its thread what they
/// know, and the thread keeps its registry. Whether it hashes and its marks
/// are served is [`serving`].
pub(crate) fn on() -> bool {
    match ON.load(Relaxed) {
        2 => true,
        1 => false,
        _ => {
            // On by default since 2026-12-13 (the user's drive 22:55 with the tuned
            // cleaner: no stale textures seen, the pass 3-4 ms a second; the user:
            // "make it default"); `0` or `off` turns it off. (2026-12-14: armed
            // too where `MUD_AB` names it, which then decides, as for its other
            // switches.)
            let on = crate::switch::on_unless_off(std::env::var("MUD_TEX_CLEANER").ok().as_deref()) || ab_bit().is_some();
            ON.store(if on { 2 } else { 1 }, Relaxed);
            on
        }
    }
}

/// The cleaner's bit in `MUD_AB` (`None`: it does not name it), read once.
fn ab_bit() -> Option<u32> {
    static BIT: OnceLock<Option<u32>> = OnceLock::new();
    *BIT.get_or_init(|| crate::ab::bit("MUD_TEX_CLEANER"))
}

/// Whether the cleaner works now (2026-12-14, `MUD_AB=<s>,MUD_TEX_CLEANER`
/// in every build): armed ([`on`]) and, where `MUD_AB` names it, in a phase
/// with it on. In a phase with it off its thread hashes nothing and drops
/// the marks it makes, and the passes serve none (those carried are let
/// go); the rest goes on as when it works (the writers' and the pass's
/// messages, its registry, the late finds' attribution), so a phase with it
/// on begins where the registry stands.
pub(crate) fn serving() -> bool {
    serving_of(on(), ab_bit(), crate::ab::bits())
}

/// [`serving`] for `armed`, the bit `bit` and the switches on now `bits`.
/// Pure.
fn serving_of(armed: bool, bit: Option<u32>, bits: u32) -> bool {
    armed && bit.is_none_or(|b| bits >> b & 1 != 0)
}

/// [`on`] for the guards' fault handler: one load, never the environment
/// (off until something else has read it: the texture pass does at once).
fn on_read() -> bool {
    ON.load(Relaxed) == 2
}

/// The bytes the cleaner hashes a second at most, in MB of 1,000,000 bytes
/// (`MUD_TEX_CLEANER_MB_S`; 400 by default, 1 to 100,000). (Until the tuning
/// round of 2026-12-13 counted in MiB: the line said 419.4 MB/s of a budget
/// of 400.)
pub(crate) fn mb_s() -> u64 {
    static MB: OnceLock<u64> = OnceLock::new();
    *MB.get_or_init(|| number_of(std::env::var("MUD_TEX_CLEANER_MB_S").ok().as_deref(), 400, 100_000))
}

/// The bytes of textures the pass makes due a frame from the marks at most,
/// in MB (`MUD_TEX_CLEANER_FRAME_MB`; 4 by default, 1 to 1,000; at least
/// one texture a frame whatever its size).
pub(crate) fn frame_mb() -> u64 {
    static MB: OnceLock<u64> = OnceLock::new();
    *MB.get_or_init(|| number_of(std::env::var("MUD_TEX_CLEANER_FRAME_MB").ok().as_deref(), 4, 1_000))
}

/// The textures the pass makes due a frame from the marks at most.
pub(crate) const fn frame_most() -> usize {
    32
}

fn number_of(value: Option<&str>, default: u64, most: u64) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|&n| n > 0).map_or(default, |n| n.min(most))
}

/// Frames after a guard's open its textures' look is due: the title has
/// begun to write the block, and goes on writing it.
const GUARD_AFTER: u64 = 2;

/// What the pass and the writers tell the cleaner's thread.
pub(crate) enum Msg {
    /// A slot uploaded whole ([`uploaded`]).
    Upload { key: Key, record: u64, at: u64, len: u64, print: u64, frame: u64, now_ms: u64 },
    /// A slot not whole any more, or away ([`forget_slot`], [`forget`]).
    Forget(Key),
    /// A look found the slot's texture changed ([`found_changed`]).
    Offence(Key, u64),
    /// Memory written, its bytes there ([`wrote`]).
    Wrote { at: u64, len: u64, source: Source, after: u64, frame: u64 },
}

/// Messages on their way at most: past them they are lost (counted).
const BACKLOG_MOST: u64 = 1 << 20;

/// The channel to the cleaner's thread (made with it, [`cleaner::start`]).
static TX: OnceLock<std::sync::mpsc::Sender<Msg>> = OnceLock::new();

fn send(msg: Msg) {
    let Some(tx) = TX.get() else { return };
    if BACKLOG.fetch_add(1, Relaxed) >= BACKLOG_MOST {
        BACKLOG.fetch_sub(1, Relaxed);
        LOST.fetch_add(1, Relaxed);
        return;
    }
    if tx.send(msg).is_err() {
        BACKLOG.fetch_sub(1, Relaxed);
    }
}

/// Messages sent and not yet taken; lost since the start.
static BACKLOG: AtomicU64 = AtomicU64::new(0);
static LOST: AtomicU64 = AtomicU64::new(0);

/// The lowest start and highest end of the textures ever registered: writes
/// outside send nothing (set by the cleaner's thread).
static BOUNDS: [AtomicU64; 2] = [AtomicU64::new(u64::MAX), AtomicU64::new(0)];

/// What the cleaner's thread knows now: textures, repeat offenders, recent
/// uploads (for the line).
static KNOWN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The marks the cleaner's thread made, for the passes (which only try its
/// lock: a pass never waits for it).
static PENDING: Mutex<Vec<Mark>> = Mutex::new(Vec::new());

/// Since the start, by [`Source`]: textures marked.
static MARKS: [AtomicU64; SOURCES] = [const { AtomicU64::new(0) }; SOURCES];
/// Since the start: marks the pass took: looks made due sooner (in its
/// queue), slots put back in it, slots that hold another record since
/// (forgotten), slots due already.
static APPLIED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Since the start: the pass's frames that made the most looks due or
/// reached the bytes ([`frame_mb`], [`frame_most`]) with marks left over;
/// the most looks made due in one frame since the last line; passes that
/// found the marks' lock taken (and took them the next time).
static SPREAD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the start, by what found it ([`Source`], then the byte schedule's
/// looks): looks that found a texture changed (each is uploaded again).
static FOUND: [AtomicU64; SOURCES + 1] = [const { AtomicU64::new(0) }; SOURCES + 1];
/// Since the start: bytes hashed by the cleaner, textures hashed, its
/// thread's processor time (µs), rounds of all textures done.
static CLEANER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// The pass's cost of the cleaner (marks taken and made due, uploads and
/// finds told): in all (ns), the longest call since the last line (ns),
/// calls.
static PASS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The writers' cost of telling the cleaner: calls, in all (ns), the longest
/// since the last line (ns).
static HOOK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Guards' opens: told, lost (the ring was full), marks they made.
static GUARDS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the start, of the late finds: by each writer of their memory since
/// the upload (one may count under several), the shaders' writes landed
/// ([`writers::WRITERS`]), and none known.
static LATE_BY: [AtomicU64; writers::WRITERS + 2] = [const { AtomicU64::new(0) }; writers::WRITERS + 2];

fn pass_cost(began: std::time::Instant) {
    let ns = began.elapsed().as_nanos() as u64;
    PASS[0].fetch_add(ns, Relaxed);
    PASS[1].fetch_max(ns, Relaxed);
    PASS[2].fetch_add(1, Relaxed);
}

/// `writer` wrote title memory `[at, at + len)` (its bytes are there): noted
/// for the late finds and, with the switch, sent to the cleaner's thread,
/// which marks the textures there. Called by the runtime's threads, some
/// with their locks held: atomics and a channel's send alone.
pub fn wrote(writer: Writer, at: usize, len: usize) {
    if len == 0 {
        return;
    }
    let frame = crate::frame::current();
    writers::note(writer, at as u64, len as u64, frame);
    if !on() {
        return;
    }
    let (source, after) = match writer {
        Writer::Ds => (Source::Ds, 0),
        Writer::File => (Source::File, 0),
        Writer::Copy => (Source::Copy, 1),
        Writer::Back => (Source::Back, 1),
        Writer::Guard | Writer::Notice | Writer::Pager => return,
    };
    let (at, len) = (at as u64, len as u64);
    if at.saturating_add(len) <= BOUNDS[0].load(Relaxed) || at >= BOUNDS[1].load(Relaxed) {
        return;
    }
    let began = std::time::Instant::now();
    send(Msg::Wrote { at, len, source, after, frame });
    let ns = began.elapsed().as_nanos() as u64;
    HOOK[0].fetch_add(1, Relaxed);
    HOOK[1].fetch_add(ns, Relaxed);
    HOOK[2].fetch_max(ns, Relaxed);
}

/// `writer` is writing, or will write, `[at, at + len)`: noted for the late
/// finds alone (no mark: the bytes are not there yet, or nothing is to be
/// done of it). Atomics alone.
pub fn note(writer: Writer, at: usize, len: usize) {
    writers::note(writer, at as u64, len as u64, crate::frame::current());
}

/// The guards' opens, by the address of the block (+1; 0: none), for the
/// cleaner's thread ([`drain_guards`]).
const RING: usize = 1 << 12;
static RING_AT: [AtomicU64; RING] = [const { AtomicU64::new(0) }; RING];
static RING_HEAD: AtomicU64 = AtomicU64::new(0);

/// The title's processor wrote the guarded block at `at` (a fault opened
/// it, or our handler made the store): noted; with the switch, put in the
/// ring for the cleaner's thread. Atomics alone: the fault handler calls it.
pub(crate) fn guard_hit(at: usize) {
    const BLOCK: u64 = 64 << 10;
    let block = at as u64 & !(BLOCK - 1);
    writers::note(Writer::Guard, block, BLOCK, crate::frame::current());
    if !on_read() || block.saturating_add(BLOCK) <= BOUNDS[0].load(Relaxed) || block >= BOUNDS[1].load(Relaxed) {
        return;
    }
    let i = RING_HEAD.fetch_add(1, Relaxed);
    RING_AT[i as usize % RING].store(block + 1, Relaxed);
    GUARDS[0].fetch_add(1, Relaxed);
}

/// The cleaner's thread: the guards' opens since the last call, each
/// block's textures marked (due [`GUARD_AFTER`] frames on).
fn drain_guards(reg: &mut registry::Registry, frame: u64) {
    static TAIL: AtomicU64 = AtomicU64::new(0);
    let head = RING_HEAD.load(Relaxed);
    let mut tail = TAIL.load(Relaxed);
    if head == tail {
        return;
    }
    if head - tail > RING as u64 {
        GUARDS[1].fetch_add(head - tail - RING as u64, Relaxed);
        tail = head - RING as u64;
    }
    let mut blocks = Vec::with_capacity((head - tail) as usize);
    for i in tail..head {
        let at = RING_AT[i as usize % RING].swap(0, Relaxed);
        if at != 0 {
            blocks.push(at - 1);
        }
    }
    TAIL.store(head, Relaxed);
    blocks.sort_unstable();
    blocks.dedup();
    let marked: usize = blocks.iter().map(|&b| reg.mark_range(b, b + (64 << 10), Source::Guard, GUARD_AFTER, frame)).sum();
    GUARDS[2].fetch_add(marked as u64, Relaxed);
    MARKS[Source::Guard as usize].fetch_add(marked as u64, Relaxed);
}

/// The cleaner's thread: what a message tells.
fn take(reg: &mut registry::Registry, msg: Msg) {
    match msg {
        Msg::Upload { key, record, at, len, print, frame, now_ms } => reg.upload(key, record, at, len, print, frame, now_ms),
        Msg::Forget(key) => reg.forget(key),
        Msg::Offence(key, now_ms) => reg.offence(key, now_ms),
        Msg::Wrote { at, len, source, after, frame } => {
            let marked = reg.mark_range(at, at.saturating_add(len), source, after, frame);
            MARKS[source as usize].fetch_add(marked as u64, Relaxed);
        }
    }
}

/// The cleaner's thread: what it knows told to the others (the writers'
/// bounds, the line's counts), and its marks handed to the passes; while it
/// is not [`serving`], its marks and those waiting for a pass let go.
fn publish(reg: &mut registry::Registry, serving: bool) {
    if reg.bounds != (0, 0) {
        BOUNDS[0].store(reg.bounds.0, Relaxed);
        BOUNDS[1].store(reg.bounds.1, Relaxed);
    }
    KNOWN[0].store(reg.len() as u64, Relaxed);
    KNOWN[1].store(reg.offenders() as u64, Relaxed);
    KNOWN[2].store(reg.recent() as u64, Relaxed);
    let marks = reg.drain_marks();
    if !serving {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).clear();
        return;
    }
    if !marks.is_empty() {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        pending.extend(marks);
        // (No pass takes them: no heap with such textures draws now.)
        if pending.len() > 1 << 17 {
            let over = pending.len() - (1 << 17);
            pending.drain(..over);
        }
    }
}

/// Slot `index` of host heap `host`, holding record `record`, was uploaded
/// whole from `[at, at + len)` with fingerprint `print` in `frame`: told to
/// the cleaner (with the switch; nothing without).
pub(crate) fn uploaded(host: usize, index: u32, record: u64, at: u64, len: u64, print: u64, frame: u64) {
    if !on() || record == 0 {
        return;
    }
    let began = std::time::Instant::now();
    cleaner::start();
    send(Msg::Upload { key: (host, index), record, at, len, print, frame, now_ms: crate::host::now_ms() });
    UPLOADS.fetch_add(1, Relaxed);
    pass_cost(began);
}

/// Uploads whole told ([`uploaded`]), since the start.
static UPLOADS: AtomicU64 = AtomicU64::new(0);

/// Slot `index` of host heap `host` was uploaded in part, or its memory is
/// away: not the cleaner's until it is uploaded whole again (with the
/// switch; nothing without).
pub(crate) fn forget_slot(host: usize, index: u32) {
    if on() {
        send(Msg::Forget((host, index)));
    }
}

/// Slot `key` holds another record than the one registered: forgotten.
pub(crate) fn forget(key: Key) {
    send(Msg::Forget(key));
}

/// The looks the marks made due lately, by slot: what made each, and the
/// frame (the passes' alone).
static LOOKS: Mutex<Option<HashMap<Key, (Source, u64)>>> = Mutex::new(None);

/// A look made due by a mark counts as the mark's find for this many frames.
const FOUND_BY_FRAMES: u64 = 16;

/// A look of the pass found slot `key`'s texture changed in `frame` (it is
/// uploaded again): an offence for the cleaner's order; counted by what made
/// the look, which is returned (`None`: the byte schedule's).
pub(crate) fn found_changed(key: Key, frame: u64) -> Option<Source> {
    if !on() {
        return None;
    }
    let began = std::time::Instant::now();
    send(Msg::Offence(key, crate::host::now_ms()));
    let by = LOOKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|looks| looks.remove(&key))
        .filter(|&(_, at)| frame.saturating_sub(at) <= FOUND_BY_FRAMES)
        .map(|(source, _)| source);
    FOUND[by.map_or(SOURCES, |s| s as usize)].fetch_add(1, Relaxed);
    pass_cost(began);
    by
}

/// What the pass did with a mark ([`APPLIED`]'s order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    Sooner = 0,
    PutBack,
    Stale,
    Due,
}

/// The marks carried from frame to frame, by heap (the passes' alone).
static SPREADS: Mutex<Option<HashMap<usize, pace::Spread>>> = Mutex::new(None);

/// The pass of host heap `host` in `frame`: the marks the cleaner's thread
/// handed over since (if its lock is free: a pass never waits for it), with
/// those carried from frames before; `apply` makes a slot's look due (or
/// finds the slot holds another record) and says what it did. At most
/// [`frame_most`] looks of at most [`frame_mb`] MB are made due, repeat
/// offenders first, then the writes' marks, then the cleaner's, the oldest
/// first; the rest wait for the next frame. Returns how many looks were
/// made due.
pub(crate) fn serve_marks(host: usize, frame: u64, mut apply: impl FnMut(&Mark) -> Applied) -> usize {
    if !serving() {
        // (A phase of `MUD_AB` with the cleaner off: the marks this heap
        // carried are let go, as the thread drops those it makes.)
        if on() && let Some(spreads) = SPREADS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            spreads.remove(&host);
        }
        return 0;
    }
    let began = std::time::Instant::now();
    let fresh = match PENDING.try_lock() {
        Ok(mut pending) => {
            if pending.is_empty() {
                Vec::new()
            } else {
                // Those of this heap; the others' stay.
                let (mine, others): (Vec<Mark>, Vec<Mark>) = pending.drain(..).partition(|m| m.key.0 == host);
                *pending = others;
                mine
            }
        }
        Err(_) => {
            SPREAD[2].fetch_add(1, Relaxed);
            Vec::new()
        }
    };
    let mut spreads = SPREADS.lock().unwrap_or_else(|e| e.into_inner());
    let spread = spreads.get_or_insert_with(HashMap::new).entry(host).or_default();
    spread.add(fresh);
    if spread.is_empty() {
        drop(spreads);
        pass_cost(began);
        return 0;
    }
    let mut looks = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
    let looks = looks.get_or_insert_with(HashMap::new);
    if looks.len() > 1 << 16 {
        looks.retain(|_, &mut (_, at)| frame.saturating_sub(at) <= FOUND_BY_FRAMES);
    }
    let (made, left) = spread.serve(frame_most(), frame_mb() * 1_000_000, |m| {
        let how = apply(m);
        APPLIED[how as usize].fetch_add(1, Relaxed);
        let made = matches!(how, Applied::Sooner | Applied::PutBack);
        if made {
            looks.insert(m.key, (m.source, frame));
        }
        made
    });
    drop(spreads);
    if left > 0 {
        SPREAD[0].fetch_add(1, Relaxed);
    }
    SPREAD[1].fetch_max(made as u64, Relaxed);
    pass_cost(began);
    made
}

/// For a late find of the texture in `[at, at + len)`, `after_upload`
/// frames after its upload: what wrote its memory since (the `writer=` of
/// the `LATE FIND` line); counted by writer if `count` (the schedule's late
/// finds).
pub(crate) fn late_writer(at: u64, len: u64, after_upload: u64, count: bool) -> String {
    let frame = crate::frame::current();
    let ago = writers::since(at, len, frame.saturating_sub(after_upload), frame);
    // (The card's shader writes landed there since the upload: `crate::land`.)
    let shader = crate::land::landed_since(at as usize, len as usize)
        .filter(|&f| f + after_upload >= frame)
        .map(|f| frame.saturating_sub(f));
    let (text, bits) = writers::text(&ago, shader);
    if count {
        if bits == 0 {
            LATE_BY[writers::WRITERS + 1].fetch_add(1, Relaxed);
        }
        for (i, n) in LATE_BY.iter().enumerate().take(writers::WRITERS + 1) {
            if bits >> i & 1 != 0 {
                n.fetch_add(1, Relaxed);
            }
        }
    }
    text
}

/// What a texture found changed was marked by, for the `LATE FIND` and
/// `MARKED FIND` lines.
pub(crate) fn found_by_text(by: Option<Source>) -> &'static str {
    by.map_or("schedule", |s| registry::SOURCE_NAMES[s as usize])
}

/// Every ten seconds at most (from the frame-rate line): the late finds by
/// writer, and with the switch the cleaner's work and cost.
pub(crate) fn ten_second_line() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static BEFORE: Mutex<Option<(std::time::Instant, Vec<u64>)>> = Mutex::new(None);
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if now < last + 10_000 || LAST.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let load = |a: &[AtomicU64]| a.iter().map(|n| n.load(Relaxed)).collect::<Vec<_>>();
    let all: Vec<u64> = [
        load(&LATE_BY),
        load(&MARKS),
        load(&APPLIED),
        load(&FOUND),
        load(&CLEANER),
        load(&PASS),
        load(&HOOK),
        load(&GUARDS),
        vec![UPLOADS.load(Relaxed), SPREAD[0].load(Relaxed), SPREAD[2].load(Relaxed), LOST.load(Relaxed)],
    ]
    .concat();
    // (The first call only notes where things stand: a line over the time
    // since the start divided by one second said 4,152 MB/s.)
    let Some((seconds, was)) = ({
        let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
        before.replace((std::time::Instant::now(), all.clone())).map(|(at, was)| (at.elapsed().as_secs_f64().max(1.0), was))
    }) else {
        return;
    };
    let d: Vec<u64> = all.iter().zip(&was).map(|(a, b)| a.saturating_sub(*b)).collect();
    // The longest costs and the most in a frame are since the last line.
    let pass_longest = PASS[1].swap(0, Relaxed);
    let hook_longest = HOOK[2].swap(0, Relaxed);
    let frame_most_made = SPREAD[1].swap(0, Relaxed);
    let mut at = 0;
    let mut part = |n: usize| {
        let p = d[at..at + n].to_vec();
        at += n;
        p
    };
    let late = part(writers::WRITERS + 2);
    let marks = part(SOURCES);
    let applied = part(4);
    let found = part(SOURCES + 1);
    let cleaner = part(4);
    let pass = part(3);
    let hook = part(3);
    let guards = part(3);
    let [registered, capped, busy, lost] = part(4)[..] else { return };
    let by_writer: Vec<String> = writers::NAMES
        .iter()
        .chain(["shader", "none known"].iter())
        .zip(&late)
        .filter(|&(_, &n)| n > 0)
        .map(|(name, n)| format!("{name} {n}"))
        .collect();
    let late_text = if by_writer.is_empty() { "none".to_owned() } else { by_writer.join(", ") };
    if !on() {
        if late.iter().any(|&n| n > 0) {
            tracing::info!(
                "texture cleaner (MUD_TEX_CLEANER=0, attribution alone): late finds since the line before by what wrote the \
                 texture's memory since its upload (one may count under several): {late_text}"
            );
        }
        return;
    }
    let [count, offenders, recent] = KNOWN.each_ref().map(|n| n.load(Relaxed));
    let waiting = PENDING.try_lock().map_or(0, |p| p.len());
    let carried: usize = SPREADS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |s| s.values().map(pace::Spread::len).sum());
    let named = |v: &[u64], names: &[&str]| -> String {
        names.iter().zip(v).map(|(name, n)| format!("{name} {n}")).collect::<Vec<_>>().join(", ")
    };
    let mut found_names = registry::SOURCE_NAMES.to_vec();
    found_names.push("schedule");
    // (`MUD_AB`, 2026-12-14: the phase now; the line spans both.)
    let phase = match ab_bit() {
        Some(_) if serving() => ", MUD_AB: working now",
        Some(_) => ", MUD_AB: idle now",
        None => "",
    };
    tracing::info!(
        "texture cleaner (MUD_TEX_CLEANER=1{phase}) since the line before ({seconds:.0} s): dirty marks by source {}; the pass took \
         {} (looks made sooner {}, slots put back in its queue {}, slots holding another record forgotten {}, due already {}; \
         at most {} looks of {} MB a frame: {capped} frames had marks left for the next, the most made due in one frame \
         {frame_most_made}; {busy} passes found the marks' lock taken), {waiting} waiting for a pass, {carried} carried; looks \
         that found the texture changed and uploaded it again, by what made the look: {}; hashed {:.1} MB/s ({:.0} textures/s, \
         budget {} MB/s; {} rounds of all), the cleaner's thread {:.2} ms of processor a second; the pass's cost of the \
         cleaner (marks, {registered} uploads told, finds) {:.3} ms a second, the longest call {:.3} ms; the writers' cost of \
         telling it {} calls, {:.0} ns each, the longest {:.3} ms; {} messages waiting, {lost} lost; guards' opens {} ({} lost, \
         {} marks); textures known {count} ({offenders} repeat offenders, {recent} uploaded in the last 10 s); late finds of \
         the schedule by what wrote the memory since the upload: {late_text}",
        named(&marks, &registry::SOURCE_NAMES),
        applied.iter().sum::<u64>(),
        applied[0],
        applied[1],
        applied[2],
        applied[3],
        frame_most(),
        frame_mb(),
        named(&found, &found_names),
        cleaner[0] as f64 / 1e6 / seconds,
        cleaner[1] as f64 / seconds,
        mb_s(),
        cleaner[3],
        cleaner[2] as f64 / 1e3 / seconds,
        pass[0] as f64 / 1e6 / seconds,
        pass_longest as f64 / 1e6,
        hook[0],
        if hook[0] == 0 { 0.0 } else { hook[1] as f64 / hook[0] as f64 },
        hook_longest as f64 / 1e6,
        BACKLOG.load(Relaxed),
        guards[0],
        guards[1],
        guards[2],
    );
}

#[cfg(test)]
mod tests {
    /// What the hot paths cost, measured: a write noted (attribution), a
    /// write looked up among 60,000 textures and marked (on the cleaner's
    /// thread), a look's hashing (`cargo test -p mudskipper-gpu --lib
    /// texclean::tests::costs -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn costs() {
        use super::registry::{Registry, Source};
        let best = |f: &mut dyn FnMut() -> u64| {
            (0..5)
                .map(|_| {
                    let t = std::time::Instant::now();
                    let n = f().max(1);
                    t.elapsed().as_nanos() as f64 / n as f64
                })
                .fold(f64::MAX, f64::min)
        };
        let base = 0x7B00_0000_0000u64;
        // A DirectStorage write of 256 KiB, noted.
        let note = best(&mut || {
            for i in 0..10_000u64 {
                super::writers::note(super::Writer::Ds, base + i * (256 << 10), 256 << 10, 7);
            }
            10_000
        });
        // A message sent over the channel and taken.
        let (tx, rx) = std::sync::mpsc::channel::<super::Msg>();
        let send = best(&mut || {
            for i in 0..10_000u64 {
                let _ = tx.send(super::Msg::Forget((1, i as u32)));
            }
            while rx.try_recv().is_ok() {}
            10_000
        });
        // 60,000 textures of 176 KiB each 256 KiB apart; writes of 256 KiB
        // over them, half meeting none (in between).
        let mut r = Registry::default();
        for i in 0..60_000u64 {
            r.upload((1, i as u32), i + 1, base + i * (512 << 10), 176 << 10, i, 1, 1);
        }
        let mut k = 0u64;
        let mark = best(&mut || {
            for _ in 0..10_000 {
                k = (k + 1) % 120_000;
                r.mark_range(base + k * (256 << 10), base + (k + 1) * (256 << 10), Source::Ds, 0, 2);
            }
            r.drain_marks();
            10_000
        });
        // A look's hashing of a 176 KiB texture (three windows of 16 KiB).
        let texture = vec![0x5Au8; 176 << 10];
        let at = texture.as_ptr() as u64;
        let hash = best(&mut || {
            for _ in 0..200 {
                std::hint::black_box(crate::texture::fingerprint(at, 176 << 10));
            }
            200
        });
        println!(
            "a write noted {note:.0} ns; a message sent and taken {send:.0} ns; a 256 KiB write looked up among 60,000 textures \
             and marked {mark:.0} ns; a look's hash of 176 KiB {hash:.0} ns ({:.0} MB/s of 48 KiB looks)",
            (48u64 << 10) as f64 / hash * 1e3
        );
    }

    #[test]
    fn the_numbers_read_as_asked() {
        assert_eq!(super::number_of(None, 400, 100_000), 400);
        assert_eq!(super::number_of(Some(" 250 "), 400, 100_000), 250);
        assert_eq!(super::number_of(Some("0"), 400, 100_000), 400);
        assert_eq!(super::number_of(Some("x"), 4, 1_000), 4);
        assert_eq!(super::number_of(Some("999999"), 400, 100_000), 100_000);
    }

    /// `MUD_AB` (2026-12-14): armed and not named, it works; named, it works
    /// in the phases with its bit on alone; not armed, never.
    #[test]
    fn the_cleaner_works_in_its_on_phases() {
        assert!(super::serving_of(true, None, 0));
        assert!(!super::serving_of(false, None, u32::MAX));
        assert!(super::serving_of(true, Some(1), 0b10));
        assert!(!super::serving_of(true, Some(1), 0b01));
        assert!(!super::serving_of(true, Some(0), 0b10));
        assert!(!super::serving_of(false, Some(0), 0b01));
    }
}
