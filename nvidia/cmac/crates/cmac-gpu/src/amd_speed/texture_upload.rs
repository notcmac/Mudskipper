//! The AMD speed plan's `texture-upload` lane (`research/speed-plan/exec/lanes.md` section 4, row 8):
//! its black-box codes 833-840 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! - sc-barriers-01 step 0 (2026-12-26): the bytes the texture events upload into title texture
//!   objects' host copies (`crate::texevents` `feed_made`, sent by `Host::object_send` under the
//!   costs line's row [`OBJECT_ROW`]), by the class of event that fed them. With `CMAC_CARD_TIMES`
//!   the report logs them a frame next to that row's card time, so bytes / row ms gives the rate
//!   the copies read upload memory at. Only with `CMAC_AMD_W0_COUNTERS` on an AMD card; off (and
//!   on every other card) nothing is counted, logged or recorded, and no command changes. The
//!   change the count gates (the copies reading card memory) is sc-gpu-05's, one change for both
//!   items: [`object_from_vram`] and [`object_fallback`] are its counts, 0 until it is built.
//! - sc-streaming-08 step 1 (2026-12-26): how long host lists' closes wait for the frame's pass over
//!   the view heap (`crate::draw` `settle_before_close`'s slow branch, [`heap_pass_settle`]): each
//!   such wait is noted in the stall watcher's slot as `Doing::HeapPassSettle` (so a thin hitch or
//!   stall report names it) and timed here. Every 5 s with the host's other lines
//!   ([`heap_pass_settle_line`]): "heap pass settle: waits N, >2 ms M, longest X ms" and black-box
//!   event [`EV_HEAP_PASS_SETTLE`] (`stall.heap_pass_settle`). Only with `CMAC_AMD_W0_COUNTERS` on an
//!   AMD card; off nothing is noted, timed, logged or recorded, and the close waits as before.
//!   Measurement only; step 2 (`CMAC_AMD_HEAP_PASS_EARLY`, the pass at the first list open) is
//!   round 2 and gated by this line.
//! - sc-diagnostics-03 (2026-12-26): `crate::texevents` `placed` walks the registry for the other
//!   entries a placed view's range meets (`Registry::meeting` and a collect) under the registry's
//!   lock, for every view the title places; only the diagnostics build reads that list (its
//!   `OVERLAPS` count and the followed overlaps), a release build drops it. With
//!   `CMAC_AMD_TEX_OVERLAP_OFF` on an AMD card a release build skips the walk ([`overlap_list`]);
//!   the diagnostics build always keeps it. Nothing the card is given changes either way. With the
//!   counters on, the line "texture overlap list: skipped N events (release) ..." and black-box
//!   event [`EV_TEX_OVERLAP`] (`amd.tex_overlap_off`) with the `CMAC_CARD_TIMES` report: the
//!   events, those skipped, and how long `placed` held the registry for them ([`overlap_hold`]).
//! - sc-everything-09 (2026-12-26): `crate::texevents` `Hosted::texture` asks the driver for the
//!   size of every host texture it has made for a placement (`GetResourceAllocationInfo` on the
//!   made texture's description), though `crate::texheap` `texture` was given that size by the
//!   allocator a moment before on the same thread (the piece's size: the same query on the same
//!   description). With `CMAC_AMD_ALLOC_SIZE_FROM_HEAP` on an AMD card the allocator's size is kept
//!   for that texture ([`placed_bytes`], a thread-local matched by the texture's pointer, so no
//!   signature in `crate::resource` changes) and the driver is not asked ([`alloc_size`]); the
//!   `GetDesc` check stays. Off (and on every other card) the driver is asked as before. Only the
//!   host's byte counts read the value; nothing the card is given changes. With the counters on,
//!   one in [`ALLOC_CHECK_EVERY`] is still asked and compared, and the `CMAC_CARD_TIMES` report logs
//!   "host textures: made N, size from heap H, driver queries Q, mismatches X" and black-box event
//!   [`EV_ALLOC_SIZE`] (`amd.alloc_size`).
//! - sc-streaming-28 (2026-12-26): `crate::residency` `set_pageable` casts the host device to
//!   `ID3D12Device1` for every `SetResidencyPriority` call. With `CMAC_AMD_RESIDENCY_SKIP` on an AMD
//!   card the first cast is kept (for that device only; another device is cast as before) and used
//!   after. Off (and on every other card) every call casts, as before. Priorities, and which objects
//!   get them, do not change, so nothing the card is given changes. The row's optional part (skip
//!   the call while the budget is 16 GB or more and use under 85%) is NOT built: an object skipped
//!   while use is low keeps the default priority when use later climbs past 85%, and nothing tags
//!   it again then, so render targets would page out with streamed textures [read in code]. With
//!   the counters on, the `CMAC_CARD_TIMES` report logs "residency priority calls N, skipped 0"
//!   (with failures, casts saved and the calls' time) and black-box event [`EV_RESIDENCY`]
//!   (`amd.residency`): that time is the most a budget skip could ever save.
//! - sc-memory-05 (2026-12-26): `crate::stall` `took` stamps the thread that last took the guards'
//!   or the journal's lock (`crate::watch`) into one shared line (`stall::TAKER`), inside the lock's
//!   critical section; every change of taker moves that line between cores. With
//!   `CMAC_AMD_TAKER_SLOTS` on an AMD card each thread stamps the time into its own stall slot (its
//!   own cache line, stored only on change) and a stall or hitch report finds the last taker by the
//!   newest stamp ([`last_taker`]); its head line reads as before. A thread with no slot (past 256)
//!   still stamps `TAKER`. With the counters on as well, `TAKER` is kept too, for the comparison.
//!   Each report with the switch on logs "stall report: last taker found via slots (same as TAKER:
//!   yes/no)" and records black-box event [`EV_TAKER_SLOTS`] (`amd.taker_slots`). Off (and on every
//!   other card) `TAKER` is stamped as before and nothing is logged or recorded. Bookkeeping only:
//!   nothing the card is given changes.
//! - sc-streaming-18 (2026-12-26): `crate::bufahead`'s worker drops a written buffer view that a
//!   frame's caps (`CMAC_BUFFER_AHEAD_FRAME_MB` 32 / `_FRAME_N` 32) refuse, so its draw makes the
//!   copy itself. With `CMAC_AMD_BUFAHEAD_CARRY` on an AMD card the worker carries it ([`Carry`],
//!   [`CARRY_MOST`] at most) and makes it first in the next frame, in that frame's budget; in a
//!   frame that lasts long it lets the oldest through every [`LET_THROUGH_MS`] once written that
//!   long ago. A carried view written again, made, cleared or 2 s old is dropped. The caps and
//!   their env values are not raised (the row: not 4x; `FRAME_N` 64 is not built). Off (and on
//!   every other card) a refused view is dropped as before. Same copies, made earlier: nothing the
//!   card is given changes. The minute line gets "carried N, let through M, lock waits W" and
//!   black-box event [`EV_BUFAHEAD_CARRY`] (`amd.bufahead`) with the switch on.
//! - sc-streaming-19 (2026-12-26): `crate::meshsites` `note` parses each mesh program's DXIL (the
//!   K3 guard's census) on the pipeline worker that translated it, a bit at a time, before the
//!   pipeline is made, so a frame that waits on that pipeline waits on the parse too. With
//!   `CMAC_AMD_MESH_SITES_LAZY` on an AMD card `note` queues a copy of the DXIL for one background
//!   thread ([`MESH_SITES_LAZY`]), which parses it with a word-at-a-time reader (the same result:
//!   tested against the bit reader) and counts it; the fence's and the end's census first parse
//!   whatever is still queued, so the census still counts every program. Off (and on every other
//!   card) `note` parses on the worker as before. Read-only diagnostic: nothing the card is given
//!   changes. With the switch on, each census logs "mesh sites census: programs N, parse ms total
//!   X" and records black-box event [`EV_MESH_SITES`] (`amd.mesh_sites`, aux [`AUX_MESH_SITES`]).
//! - sc-new-02 (2026-12-26): `crate::cardsend` takes each submission's changed bytes of the copies
//!   in card memory into a snapshot of its own only with `CMAC_SEND_BAR` set (off by default); else
//!   the graphics queue's copies read the copies' CPU sides (system memory) over the bus. With
//!   `CMAC_AMD_SEND_BAR` on an AMD card an unset `CMAC_SEND_BAR` reads as `1` ([`SEND_BAR`]): the
//!   snapshot in card memory the CPU writes, the upload heap where there is none. An explicit
//!   `CMAC_SEND_BAR` wins; `CMAC_SEND_PAIRS` stays its own switch. The same bytes go up (and no
//!   later submission's bytes can be read by an earlier one). Off (and on every other card) nothing
//!   changes. With the switch or `CMAC_AMD_W0_COUNTERS` on (step 1 measures the volume with the
//!   snapshot off), once a second: "send-up: snapshot on/off, MB per frame X in N ranges, snapshot
//!   pool MB P" (log tag `SENDUP`) and black-box event [`EV_MESH_SITES`] with aux kind
//!   [`AUX_SEND_UP`] (`amd.send_bar`).
//! - sc-gpu-05 (2026-12-26): `crate::texevents`' 32 MiB upload arenas live in the upload heap
//!   (system memory), so every copy cut from them reads over the bus. With `CMAC_AMD_TEXEV_REBAR`
//!   on an AMD card with `GPU_UPLOAD` heaps they are made in card memory the CPU maps
//!   ([`TEXEV_REBAR`], [`arena_memory`]); one that cannot be made there falls back to the upload
//!   heap. Off (and on every other card) arenas are made as before. Same bytes, same textures: the
//!   picture does not change. The measurement that decides it: with the counters on,
//!   `Host::object_send`'s row [`OBJECT_ROW`] is split into the barriers into the copy layout, the
//!   copies ([`OBJECT_COPY_ROW`]) and the barriers back ([`OBJECT_BACK_ROW`]) (hooks in
//!   `cardzones` and `host`). With the switch or the split on, the `CMAC_CARD_TIMES` report logs
//!   "texture-object uploads (sc-gpu-05) ...: copy ms C, bracket ms B ..., arenas card-mapped
//!   yes/no" (tag `TEXREBAR`) and records black-box event [`EV_MESH_SITES`] with aux kind
//!   [`AUX_TEXEV_REBAR`] (`amd.texev_rebar`), also once at the first arena made with the switch on.
//! - order 66 roadmap C3 (T05-P1 = T06-P1 = T15-P4, 2026-12-28): sc-gpu-05's card-memory arenas
//!   were each a new committed resource the driver zeroes, let go once full. With
//!   `CMAC_AMD_TEXEV_ARENA_POOL` as well (AMD only, off by default; nothing without
//!   `CMAC_AMD_TEXEV_REBAR`) they are cut from `crate::heaps`' card-mapped heaps, which stay and are
//!   taken again once an arena's last copy has finished ([`TEXEV_ARENA_POOL`]); a piece that cannot
//!   be had falls back to the committed arena, counted. The `TEXREBAR` line gets "arena pool: cut
//!   from card-mapped heaps P, fell back to committed F, card-mapped heaps held H (MB, free), made
//!   since the start M" and the sc-gpu-05 event's fourth word the pool's bits ([`pool_word`]); the
//!   black box's speed-plan detector warns on a fallback.

use super::w0::Counter;

/// The classes of event that feed a texture object's host copy (`crate::texevents` `Counts`).
pub const OBJECT_VIDEO: usize = 0;
pub const OBJECT_UNMAP: usize = 1;
pub const OBJECT_MADE: usize = 2;
pub const OBJECT_LOCK: usize = 3;
/// Their names in the log line, by class.
pub const OBJECT_KINDS: [&str; 4] = ["video planes", "unmaps", "copies made", "lock writes"];

/// The costs line's row of the copies into texture objects (`Host::object_send`'s layer, graphics
/// queue): its card time holds the copies and the bracket barriers around them.
pub const OBJECT_ROW: &str = "layer: uploads into texture objects";

/// Above this rate the copies are taken as bound by the bus reading upload memory (PLAN.md row
/// sc-barriers-01: "more than ~15 GB/s"), the gate for the VRAM change.
pub const BUS_BOUND_GBS: f64 = 15.0;

/// Black-box code: one per report window, while counting (see [`object_event_words`]).
pub const EV_OBJECT_BYTES: u16 = 833;

static OBJECT_BYTES: [Counter; 4] = [const { Counter::new() }; 4];
static OBJECT_UPLOADS: Counter = Counter::new();
static OBJECT_FROM_VRAM: Counter = Counter::new();
static OBJECT_FALLBACK: Counter = Counter::new();

/// One texture object's upload of `bytes` (its footprints' total) for an event of class `kind`.
/// Nothing unless [`super::w0::on`].
#[inline]
pub fn object_bytes(kind: usize, bytes: u64) {
    object_bytes_if(super::w0::on(), kind, bytes);
}

#[inline]
fn object_bytes_if(on: bool, kind: usize, bytes: u64) {
    if !on {
        return;
    }
    OBJECT_BYTES[kind.min(OBJECT_BYTES.len() - 1)].add_if(true, bytes);
    OBJECT_UPLOADS.add_if(true, 1);
}

/// For sc-gpu-05 (the VRAM path): `bytes` of an upload into a texture object read from card memory.
pub fn object_from_vram(bytes: u64) {
    OBJECT_FROM_VRAM.add(bytes);
}

/// For sc-gpu-05: an upload that wanted card memory and fell back to upload memory.
pub fn object_fallback() {
    OBJECT_FALLBACK.add(1);
}

/// One report window's object uploads, a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectWindow {
    /// Bytes a frame by class ([`OBJECT_KINDS`]).
    pub by_kind: [f64; 4],
    pub bytes: f64,
    pub uploads: f64,
    /// The row's card ms a frame (0 when the row was not timed).
    pub row_ms: f64,
    /// bytes / row time; `None` when the row was not timed.
    pub gbs: Option<f64>,
    pub from_vram: f64,
    pub fallback: f64,
}

impl ObjectWindow {
    /// Pure: the window's figures from the counts taken over `frames` and the row's ms a frame.
    pub fn new(by_kind: [u64; 4], uploads: u64, from_vram: u64, fallback: u64, frames: f64, row_ms: f64) -> Self {
        let frames = frames.max(1.0);
        let by_kind = by_kind.map(|b| b as f64 / frames);
        let bytes = by_kind.iter().sum::<f64>();
        let gbs = (row_ms > 0.0).then(|| bytes / (row_ms * 1e-3) / 1e9);
        Self {
            by_kind,
            bytes,
            uploads: uploads as f64 / frames,
            row_ms,
            gbs,
            from_vram: from_vram as f64 / frames,
            fallback: fallback as f64 / frames,
        }
    }

    /// Whether the rate passes the plan's gate for the VRAM change.
    pub fn bus_bound(&self) -> bool {
        self.gbs.is_some_and(|g| g > BUS_BOUND_GBS)
    }

    /// The plan row's log line ("object uploads: B bytes/frame, G GB/s, from VRAM N, fallback F").
    pub fn line(&self, frames: f64) -> String {
        let kinds: Vec<String> =
            OBJECT_KINDS.iter().zip(self.by_kind).map(|(name, b)| format!("{name} {b:.0}")).collect();
        let gbs = self.gbs.map_or_else(|| "- (row not timed)".to_owned(), |g| format!("{g:.2}"));
        format!(
            "object uploads (sc-barriers-01, CMAC_AMD_W0_COUNTERS), per frame over {frames:.0} frames: {:.0} bytes/frame \
             in {:.2} uploads ({}), {gbs} GB/s over the row \"{OBJECT_ROW}\" {:.3} ms (its copies and bracket \
             barriers together, so the copies' own rate is at least this), from VRAM {:.0} bytes, fallback {:.2}; \
             bus-bound (over {BUS_BOUND_GBS:.0} GB/s, the gate for sc-gpu-05's VRAM change): {}",
            self.bytes,
            self.uploads,
            kinds.join(", "),
            self.row_ms,
            self.from_vram,
            self.fallback,
            if self.bus_bound() { "yes" } else { "no" },
        )
    }
}

/// [`EV_OBJECT_BYTES`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when bus-bound);
/// p0 = bytes a frame | from VRAM bytes a frame << 32; p1 = video | unmap bytes a frame << 32;
/// p2 = made | lock bytes a frame << 32; p3 = row us a frame | MB/s << 32 (0 when not timed).
pub fn object_event_words(w: &ObjectWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let r = |v: f64| v.max(0.0).round() as u64;
    let aux = (r(frames).min(u64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.bus_bound() { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let k = w.by_kind;
    (
        aux,
        [
            pack_u32x2(r(w.bytes), r(w.from_vram)),
            pack_u32x2(r(k[OBJECT_VIDEO]), r(k[OBJECT_UNMAP])),
            pack_u32x2(r(k[OBJECT_MADE]), r(k[OBJECT_LOCK])),
            pack_u32x2(r(w.row_ms * 1e3), r(w.gbs.unwrap_or(0.0) * 1e3)),
        ],
    )
}

/// This lane's part of the `CMAC_CARD_TIMES` report ([`super::card_rows`]): no rows of its own; with
/// the counters on, the object uploads' line and black-box event; with sc-gpu-05's switch or split
/// on, its line and event ([`rebar_line`]). `rows` is only read.
#[allow(clippy::ptr_arg, reason = "the seam's fn type (super::card_rows) takes &mut Vec for every lane")]
pub fn card_rows(frames: f64, rows: &mut Vec<super::CardRow>) {
    rebar_line(frames, rows);
    if !super::w0::on() {
        return;
    }
    let by_kind = std::array::from_fn(|i| OBJECT_BYTES[i].take());
    let w = ObjectWindow::new(
        by_kind,
        OBJECT_UPLOADS.take(),
        OBJECT_FROM_VRAM.take(),
        OBJECT_FALLBACK.take(),
        frames,
        object_row_ms(rows),
    );
    crate::overlay::record::logged("OBJUP", w.line(frames));
    let (aux, p) = object_event_words(&w, frames);
    super::event(EV_OBJECT_BYTES, aux, p);
    overlap_line(frames);
    alloc_line(frames);
    residency_line(frames);
}

/// The [`OBJECT_ROW`] row's ms a frame among the report's rows (graphics queue), else 0; with
/// sc-gpu-05's split ([`split_on`]) the sum of its three rows, so it is the whole layer as before.
fn object_row_ms(rows: &[super::CardRow]) -> f64 {
    rows.iter()
        .filter(|(_, _, _, name)| [OBJECT_ROW, OBJECT_COPY_ROW, OBJECT_BACK_ROW].contains(&name.as_str()))
        .map(|r| r.0)
        .sum()
}

// ---- sc-streaming-08 step 1: a list's close behind the heap pass ----

/// Black-box code `stall.heap_pass_settle`: one per 5 s line, while counting (see
/// [`settle_event_words`]).
pub const EV_HEAP_PASS_SETTLE: u16 = 834;

/// A close's wait counted as long from this (PLAN.md row sc-streaming-08: "waits over 2 ms").
pub const SETTLE_LONG_US: u64 = 2_000;

static SETTLE_WAITS: Counter = Counter::new();
static SETTLE_LONG: Counter = Counter::new();
static SETTLE_US: Counter = Counter::new();
static SETTLE_GAVE_UP: Counter = Counter::new();
/// The longest single wait since the last line (µs); written only while counting.
static SETTLE_LONGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A close's wait for the heap pass, noted and timed until dropped ([`heap_pass_settle`]).
pub struct SettleWait {
    _noted: crate::stall::Noted,
    at: std::time::Instant,
}

impl Drop for SettleWait {
    fn drop(&mut self) {
        settle_done(self.at.elapsed().as_micros() as u64);
    }
}

/// Before a close waits for pass `owed` (the slow branch of `settle_before_close`): with the
/// counters on, notes `Doing::HeapPassSettle` in this thread's stall slot and times the wait until
/// the value is dropped. `None` (nothing noted, no clock read) unless [`super::w0::on`].
#[inline]
pub fn heap_pass_settle(owed: u64) -> Option<SettleWait> {
    settle_begin(super::w0::on(), owed)
}

#[inline]
fn settle_begin(on: bool, owed: u64) -> Option<SettleWait> {
    on.then(|| SettleWait {
        _noted: crate::stall::doing(crate::stall::Doing::HeapPassSettle, owed),
        at: std::time::Instant::now(),
    })
}

/// A close that gave up on a pass nobody finished (its wait returned false). Nothing unless
/// [`super::w0::on`].
pub fn heap_pass_settle_gave_up() {
    SETTLE_GAVE_UP.add(1);
}

fn settle_done(us: u64) {
    // (Only a [`SettleWait`] calls this, and one is made only while counting.)
    SETTLE_WAITS.add_if(true, 1);
    SETTLE_US.add_if(true, us);
    SETTLE_LONG.add_if(us > SETTLE_LONG_US, 1);
    SETTLE_LONGEST.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
}

/// One 5 s line's settle waits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettleWindow {
    pub waits: u64,
    /// Waits over [`SETTLE_LONG_US`].
    pub long: u64,
    pub total_us: u64,
    pub longest_us: u64,
    pub gave_up: u64,
}

impl SettleWindow {
    /// The detector: a wait over [`SETTLE_LONG_US`] in the window (the gate for step 2, together
    /// with whether those windows hold the 0.1% frames).
    pub fn long_seen(&self) -> bool {
        self.long > 0
    }

    /// The plan row's log line ("heap pass settle: waits N, >2 ms M, longest X ms").
    pub fn line(&self, frames: f64) -> String {
        let frames = frames.max(1.0);
        format!(
            "heap pass settle: waits {}, >2 ms {}, longest {:.2} ms (sc-streaming-08 step 1, CMAC_AMD_W0_COUNTERS; over \
             {frames:.0} frames: {:.3} ms a frame in all, {:.2} waits a frame, gave up on a pass nobody finished {})",
            self.waits,
            self.long,
            self.longest_us as f64 / 1e3,
            self.total_us as f64 / 1e3 / frames,
            self.waits as f64 / frames,
            self.gave_up,
        )
    }
}

/// [`EV_HEAP_PASS_SETTLE`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when a wait was over
/// 2 ms); p0 = waits | over 2 ms << 32; p1 = total µs; p2 = longest µs; p3 = gave up.
pub fn settle_event_words(w: &SettleWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let aux = (frames.max(0.0).round().min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.long_seen() { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (aux, [pack_u32x2(c(w.waits), c(w.long)), w.total_us, w.longest_us, w.gave_up])
}

fn settle_take() -> SettleWindow {
    SettleWindow {
        waits: SETTLE_WAITS.take(),
        long: SETTLE_LONG.take(),
        total_us: SETTLE_US.take(),
        longest_us: SETTLE_LONGEST.swap(0, std::sync::atomic::Ordering::Relaxed),
        gave_up: SETTLE_GAVE_UP.take(),
    }
}

/// The host's 5 s line (`Host`'s logged block, next to the heap pass's debug lines): the settle
/// waits over `frames` as an info line and a black-box event. Nothing unless [`super::w0::on`].
pub fn heap_pass_settle_line(frames: f64) {
    if !super::w0::on() {
        return;
    }
    let w = settle_take();
    crate::overlay::record::logged("HPSETTLE", w.line(frames));
    let (aux, p) = settle_event_words(&w, frames);
    super::event(EV_HEAP_PASS_SETTLE, aux, p);
}

// ---- sc-diagnostics-03: the overlap list only the diagnostics build reads ----

/// The switch: a release build's `placed` skips the overlap list (AMD cards only, off by default).
pub static TEX_OVERLAP_OFF: super::Switch = super::Switch::new("CMAC_AMD_TEX_OVERLAP_OFF");

/// Black-box code `amd.tex_overlap_off`: one per report window, while counting (see
/// [`overlap_event_words`]).
pub const EV_TEX_OVERLAP: u16 = 835;

static OVERLAP_EVENTS: Counter = Counter::new();
static OVERLAP_SKIPPED: Counter = Counter::new();
static OVERLAP_HOLD_US: Counter = Counter::new();
/// The longest single hold since the last line (µs); written only while counting.
static OVERLAP_HOLD_MOST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether `placed` makes the overlap list: always in a diagnostics build (which reads it), else
/// unless [`TEX_OVERLAP_OFF`] is on. Off (and on every other card) the list is made as before.
#[inline]
pub fn overlap_list() -> bool {
    overlap_list_for(cfg!(feature = "diagnostics"), TEX_OVERLAP_OFF.on())
}

/// Pure: the list is made in a diagnostics build or when the switch is off.
pub const fn overlap_list_for(diagnostics: bool, off: bool) -> bool {
    diagnostics || !off
}

/// Before `placed`'s first hold of the registry: the clock, only while counting.
#[inline]
pub fn overlap_hold_begin() -> Option<std::time::Instant> {
    super::w0::on().then(std::time::Instant::now)
}

/// After that hold: counts the event, whether its list was skipped, and the hold's time. Nothing
/// unless [`overlap_hold_begin`] read the clock (the counters on).
#[inline]
pub fn overlap_hold(began: Option<std::time::Instant>, made_list: bool) {
    let Some(at) = began else { return };
    overlap_count(at.elapsed().as_micros() as u64, made_list);
}

fn overlap_count(us: u64, made_list: bool) {
    // (Only after a clock read, which happens only while counting.)
    OVERLAP_EVENTS.add_if(true, 1);
    OVERLAP_SKIPPED.add_if(!made_list, 1);
    OVERLAP_HOLD_US.add_if(true, us);
    OVERLAP_HOLD_MOST.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
}

/// One report window's placed views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapWindow {
    pub events: u64,
    /// Events whose overlap list was skipped.
    pub skipped: u64,
    pub hold_us: u64,
    pub longest_us: u64,
    /// Whether the switch is on in this run.
    pub off: bool,
}

impl OverlapWindow {
    /// The plan row's log line ("texture overlap list: skipped N events (release)").
    pub fn line(&self, frames: f64) -> String {
        let frames = frames.max(1.0);
        format!(
            "texture overlap list: skipped {} events (release) of {} placed views (sc-diagnostics-03, \
             CMAC_AMD_TEX_OVERLAP_OFF {}; over {frames:.0} frames: {:.2} views a frame, the registry held for \
             them {:.4} ms a frame in all, longest hold {:.3} ms)",
            self.skipped,
            self.events,
            if self.off { "on" } else { "off" },
            self.events as f64 / frames,
            self.hold_us as f64 / 1e3 / frames,
            self.longest_us as f64 / 1e3,
        )
    }
}

/// [`EV_TEX_OVERLAP`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when the switch is on);
/// p0 = events | skipped << 32; p1 = hold µs in all; p2 = longest hold µs; p3 = 0.
pub fn overlap_event_words(w: &OverlapWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let aux = (frames.max(0.0).round().min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.off { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (aux, [pack_u32x2(c(w.events), c(w.skipped)), w.hold_us, w.longest_us, 0])
}

fn overlap_take() -> OverlapWindow {
    OverlapWindow {
        events: OVERLAP_EVENTS.take(),
        skipped: OVERLAP_SKIPPED.take(),
        hold_us: OVERLAP_HOLD_US.take(),
        longest_us: OVERLAP_HOLD_MOST.swap(0, std::sync::atomic::Ordering::Relaxed),
        off: TEX_OVERLAP_OFF.on(),
    }
}

/// The report's overlap line and event ([`card_rows`], which checked the counters).
fn overlap_line(frames: f64) {
    let w = overlap_take();
    crate::overlay::record::logged("TEXOVERLAP", w.line(frames));
    let (aux, p) = overlap_event_words(&w, frames);
    super::event(EV_TEX_OVERLAP, aux, p);
}

// ---- sc-everything-09: a placed host texture's size from the allocator ----

/// The switch: `Hosted::texture` takes the allocator's size, not the driver's (AMD cards only, off
/// by default).
pub static ALLOC_SIZE_FROM_HEAP: super::Switch = super::Switch::new("CMAC_AMD_ALLOC_SIZE_FROM_HEAP");

/// Black-box code `amd.alloc_size`: one per report window, while counting (see
/// [`alloc_event_words`]).
pub const EV_ALLOC_SIZE: u16 = 836;

/// With the counters on, one in this many textures sized from the allocator is still asked of the
/// driver and compared (the first always).
pub const ALLOC_CHECK_EVERY: u64 = 8;

std::thread_local! {
    /// The last texture `crate::texheap` `texture` placed on this thread, and the allocator's size
    /// for it; written only with the switch on.
    static PLACED: std::cell::Cell<(usize, u64)> = const { std::cell::Cell::new((0, 0)) };
}

static ALLOC_MADE: Counter = Counter::new();
static ALLOC_FROM_HEAP: Counter = Counter::new();
static ALLOC_QUERIES: Counter = Counter::new();
static ALLOC_CHECKED: Counter = Counter::new();
static ALLOC_MISMATCH: Counter = Counter::new();
/// Every texture sized from the allocator, for the one-in-[`ALLOC_CHECK_EVERY`] pick (counting only).
static ALLOC_PICK: Counter = Counter::new();

/// `crate::texheap` `texture` placed `texture` (its raw pointer) in a piece of `bytes`. Kept for
/// [`alloc_size`] only with [`ALLOC_SIZE_FROM_HEAP`] on; otherwise nothing.
#[inline]
pub fn placed_bytes(texture: *mut std::ffi::c_void, bytes: u64) {
    if ALLOC_SIZE_FROM_HEAP.on() {
        PLACED.with(|p| p.set((texture as usize, bytes)));
    }
}

/// The allocator's size for `texture` if this thread placed it last and the switch is on; taken.
fn heap_bytes_for(on: bool, texture: *mut std::ffi::c_void) -> Option<u64> {
    if !on {
        return None;
    }
    let (at, bytes) = PLACED.with(|p| p.replace((0, 0)));
    (at != 0 && at == texture as usize && bytes != 0).then_some(bytes)
}

/// What `Hosted::texture` sizes `texture` by: off (and on every other card) `query()` (the driver,
/// as before); with [`ALLOC_SIZE_FROM_HEAP`] on, the allocator's size from [`placed_bytes`] where it
/// has one for this texture, else `query()`. With the counters on, a sample is cross-checked.
#[inline]
pub fn alloc_size(texture: *mut std::ffi::c_void, query: impl FnOnce() -> u64) -> u64 {
    alloc_size_if(ALLOC_SIZE_FROM_HEAP.on(), super::w0::on(), texture, query)
}

fn alloc_size_if(on: bool, counting: bool, texture: *mut std::ffi::c_void, query: impl FnOnce() -> u64) -> u64 {
    let heap = heap_bytes_for(on, texture);
    if !counting {
        return heap.unwrap_or_else(query);
    }
    ALLOC_MADE.add_if(true, 1);
    let Some(heap) = heap else {
        ALLOC_QUERIES.add_if(true, 1);
        return query();
    };
    ALLOC_FROM_HEAP.add_if(true, 1);
    let pick = ALLOC_PICK.get();
    ALLOC_PICK.add_if(true, 1);
    if pick.is_multiple_of(ALLOC_CHECK_EVERY) {
        let driver = query();
        ALLOC_QUERIES.add_if(true, 1);
        ALLOC_CHECKED.add_if(true, 1);
        if driver != heap {
            if ALLOC_MISMATCH.get() == 0 {
                tracing::warn!(
                    heap,
                    driver,
                    "host textures: the allocator's size for a placed texture is not the driver's \
                     (CMAC_AMD_ALLOC_SIZE_FROM_HEAP; said once a window, counted)"
                );
            }
            ALLOC_MISMATCH.add_if(true, 1);
        }
    }
    heap
}

/// One report window's placed host textures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AllocWindow {
    pub made: u64,
    /// Sized from the allocator (no driver query).
    pub from_heap: u64,
    /// Driver queries (those not sized from the allocator, and the cross-checks).
    pub queries: u64,
    pub checked: u64,
    pub mismatches: u64,
    /// Whether the switch is on in this run.
    pub on: bool,
}

impl AllocWindow {
    /// The plan row's log line ("host textures: made N, size from heap H, driver queries Q,
    /// mismatches X").
    pub fn line(&self, frames: f64) -> String {
        format!(
            "host textures: made {}, size from heap {}, driver queries {}, mismatches {} (sc-everything-09, \
             CMAC_AMD_ALLOC_SIZE_FROM_HEAP {}; over {:.0} frames; {} of those from the heap cross-checked with the \
             driver, one in {ALLOC_CHECK_EVERY})",
            self.made,
            self.from_heap,
            self.queries,
            self.mismatches,
            if self.on { "on" } else { "off" },
            frames.max(1.0),
            self.checked,
        )
    }
}

/// [`EV_ALLOC_SIZE`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when the switch is on);
/// p0 = made | from heap << 32; p1 = driver queries | mismatches << 32; p2 = cross-checked; p3 = 0.
pub fn alloc_event_words(w: &AllocWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let aux = (frames.max(0.0).round().min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.on { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (aux, [pack_u32x2(c(w.made), c(w.from_heap)), pack_u32x2(c(w.queries), c(w.mismatches)), w.checked, 0])
}

fn alloc_take() -> AllocWindow {
    AllocWindow {
        made: ALLOC_MADE.take(),
        from_heap: ALLOC_FROM_HEAP.take(),
        queries: ALLOC_QUERIES.take(),
        checked: ALLOC_CHECKED.take(),
        mismatches: ALLOC_MISMATCH.take(),
        on: ALLOC_SIZE_FROM_HEAP.on(),
    }
}

/// The report's host texture line and event ([`card_rows`], which checked the counters).
fn alloc_line(frames: f64) {
    let w = alloc_take();
    crate::overlay::record::logged("ALLOCSIZE", w.line(frames));
    let (aux, p) = alloc_event_words(&w, frames);
    super::event(EV_ALLOC_SIZE, aux, p);
}

// ---- sc-streaming-28: residency priorities with the device's ID3D12Device1 cast once ----

/// The switch: `crate::residency` `set_pageable` casts the host device to `ID3D12Device1` once and
/// keeps it (AMD cards only, off by default). Off (and on every other card) it casts every call, as
/// before. Which objects get which priority does not change.
pub static RESIDENCY_SKIP: super::Switch = super::Switch::new("CMAC_AMD_RESIDENCY_SKIP");

/// Black-box code `amd.residency`: one per report window, while counting (see
/// [`residency_event_words`]).
pub const EV_RESIDENCY: u16 = 837;

static RES_CALLS: Counter = Counter::new();
static RES_FAILED: Counter = Counter::new();
static RES_CASTS_SAVED: Counter = Counter::new();
static RES_US: Counter = Counter::new();
/// The longest single `SetResidencyPriority` since the last line (µs); written only while counting.
static RES_LONGEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Before a `SetResidencyPriority` call: the clock, only while counting ([`super::w0::on`]).
#[inline]
pub fn residency_begin() -> Option<std::time::Instant> {
    super::w0::on().then(std::time::Instant::now)
}

/// After it: counted and timed only when [`residency_begin`] read the clock.
#[inline]
pub fn residency_done(began: Option<std::time::Instant>, ok: bool) {
    let Some(at) = began else { return };
    let us = at.elapsed().as_micros() as u64;
    RES_CALLS.add_if(true, 1);
    RES_FAILED.add_if(true, u64::from(!ok));
    RES_US.add_if(true, us);
    RES_LONGEST.fetch_max(us, std::sync::atomic::Ordering::Relaxed);
}

/// The kept `ID3D12Device1` was used in place of a cast (counting only).
#[inline]
pub fn residency_cast_saved() {
    RES_CASTS_SAVED.add(1);
}

/// One report window's residency priority calls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResidencyWindow {
    pub calls: u64,
    pub failed: u64,
    /// Casts to `ID3D12Device1` the kept one stood in for.
    pub casts_saved: u64,
    pub total_us: u64,
    pub longest_us: u64,
    /// Whether the switch is on in this run.
    pub on: bool,
}

impl ResidencyWindow {
    /// The plan row's log line ("residency priority calls N, skipped M"). M is 0: the row's
    /// optional budget skip is not built (see the module notes).
    pub fn line(&self, frames: f64) -> String {
        format!(
            "residency priority calls {}, skipped 0 (sc-streaming-28, CMAC_AMD_RESIDENCY_SKIP {}; over {:.0} frames; \
             failed {}, device casts saved {}, {} us in all, longest {} us; the budget skip is not built)",
            self.calls,
            if self.on { "on" } else { "off" },
            frames.max(1.0),
            self.failed,
            self.casts_saved,
            self.total_us,
            self.longest_us,
        )
    }
}

/// [`EV_RESIDENCY`]'s words: aux = frames (`AUX_FRAMES`, `AUX_SWITCH` when the switch is on);
/// p0 = calls | failed << 32; p1 = casts saved; p2 = total µs; p3 = longest µs.
pub fn residency_event_words(w: &ResidencyWindow, frames: f64) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let aux = (frames.max(0.0).round().min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16)
        | if w.on { mudskipper_blackbox::AUX_SWITCH } else { 0 };
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (aux, [pack_u32x2(c(w.calls), c(w.failed)), w.casts_saved, w.total_us, w.longest_us])
}

fn residency_take() -> ResidencyWindow {
    ResidencyWindow {
        calls: RES_CALLS.take(),
        failed: RES_FAILED.take(),
        casts_saved: RES_CASTS_SAVED.take(),
        total_us: RES_US.take(),
        longest_us: RES_LONGEST.swap(0, std::sync::atomic::Ordering::Relaxed),
        on: RESIDENCY_SKIP.on(),
    }
}

/// The report's residency line and event ([`card_rows`], which checked the counters).
fn residency_line(frames: f64) {
    let w = residency_take();
    crate::overlay::record::logged("RESIDENCY", w.line(frames));
    let (aux, p) = residency_event_words(&w, frames);
    super::event(EV_RESIDENCY, aux, p);
}

// ---- sc-memory-05: the locks' last taker stamped in each thread's own stall slot ----

/// The switch: `crate::stall` `took` stamps each thread's own slot in place of the shared
/// `stall::TAKER` line (AMD cards only, off by default). Off (and on every other card) `TAKER` is
/// stamped as before.
pub static TAKER_SLOTS: super::Switch = super::Switch::new("CMAC_AMD_TAKER_SLOTS");

/// Black-box code `amd.taker_slots`: one per stall or hitch report while the switch is on (see
/// [`taker_event_words`]).
pub const EV_TAKER_SLOTS: u16 = 838;

/// The last taker of one lock as the slots say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taker {
    /// The thread's id (0: no thread took the lock).
    pub thread: u32,
    /// When, as the stall watcher's coarse clock had it (ms).
    pub at: u64,
    /// Other threads stamped at the same time (the slots cannot order them; the coarse clock moves
    /// every 100 ms).
    pub ties: u32,
}

/// The newest stamp among `(thread, stamp)`, a stamp being the coarse time + 1 (0: never took the
/// lock), against `shared` (`TAKER`'s thread and time, given when only threads with no slot stamp
/// it): the newer of the two. Pure, for the report and its test.
pub fn last_taker(slots: impl IntoIterator<Item = (u32, u64)>, shared: Option<(u32, u64)>) -> Taker {
    let mut best = Taker { thread: 0, at: 0, ties: 0 };
    let mut stamp = 0u64;
    for (thread, s) in slots {
        if s == 0 {
            continue;
        }
        if s > stamp {
            (stamp, best) = (s, Taker { thread, at: s - 1, ties: 0 });
        } else if s == stamp {
            best.ties += 1;
        }
    }
    match shared {
        Some((thread, at)) if thread != 0 && (stamp == 0 || at > best.at) => Taker { thread, at, ties: 0 },
        _ => best,
    }
}

/// One report's answer for both locks (0 the guards', 1 the journal's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakerReport {
    pub slots: [Taker; 2],
    /// `TAKER`'s thread per lock, when it is kept beside the slots (the counters on).
    pub shared: Option<[u32; 2]>,
    /// The slots looked at.
    pub scanned: u32,
}

impl TakerReport {
    /// Whether the slots name the same thread as `TAKER` for lock `w` (None: `TAKER` not kept).
    pub fn same(&self, w: usize) -> Option<bool> {
        self.shared.map(|t| t[w] == self.slots[w].thread)
    }

    /// The plan row's log line.
    pub fn line(&self) -> String {
        let yn = |s: Option<bool>| match s {
            Some(true) => "yes",
            Some(false) => "no",
            None => "not kept",
        };
        let both = match (self.same(0), self.same(1)) {
            (Some(a), Some(b)) => Some(a && b),
            _ => None,
        };
        format!(
            "stall report: last taker found via slots (same as TAKER: {}; sc-memory-05, CMAC_AMD_TAKER_SLOTS on; \
             guards' lock thread {} ({}, {} more in the same tick), journal's thread {} ({}, {} more); {} slots)",
            yn(both),
            self.slots[0].thread,
            yn(self.same(0)),
            self.slots[0].ties,
            self.slots[1].thread,
            yn(self.same(1)),
            self.slots[1].ties,
            self.scanned,
        )
    }
}

/// [`EV_TAKER_SLOTS`]'s words: aux = `AUX_SWITCH` | slots scanned (at most 0x3FFF); p0 = guards'
/// thread | journal's thread << 32; p1 = their stamps' coarse ms (guards' | journal's << 32); p2 =
/// bit 0 guards' same as `TAKER`, bit 1 journal's same, bit 2 `TAKER` kept; p3 = ties (guards' |
/// journal's << 32).
pub fn taker_event_words(r: &TakerReport) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    let aux = (r.scanned.min(0x3FFF) as u16) | mudskipper_blackbox::AUX_SWITCH;
    let flags =
        u64::from(r.same(0) == Some(true)) | (u64::from(r.same(1) == Some(true)) << 1) | (u64::from(r.shared.is_some()) << 2);
    (
        aux,
        [
            pack_u32x2(u64::from(r.slots[0].thread), u64::from(r.slots[1].thread)),
            pack_u32x2(c(r.slots[0].at), c(r.slots[1].at)),
            flags,
            pack_u32x2(u64::from(r.slots[0].ties), u64::from(r.slots[1].ties)),
        ],
    )
}

/// A report's taker line and event (`crate::stall` `report`, only with the switch on). The line is
/// logged on its own, so the report's own lines read as before.
pub fn taker_report(r: &TakerReport) {
    tracing::info!("{}", r.line());
    let (aux, p) = taker_event_words(r);
    super::event(EV_TAKER_SLOTS, aux, p);
}

// ---- sc-streaming-18: buffer copies a frame's caps refused, carried into the next frame ----

/// The switch: `crate::bufahead`'s worker keeps the views a frame's caps refused
/// (`CMAC_BUFFER_AHEAD_FRAME_MB` / `_FRAME_N`) and makes them first in the next frame, in that
/// frame's budget; and in a frame that lasts long (loading) it lets the oldest one through every
/// [`LET_THROUGH_MS`] once its range was written that long ago (AMD cards only, off by default).
/// Off (and on every other card) a refused view is dropped as before. The caps, and the env values
/// that set them, are not changed: the same copies are made, earlier.
pub static BUFAHEAD_CARRY: super::Switch = super::Switch::new("CMAC_AMD_BUFAHEAD_CARRY");

/// Black-box code `amd.bufahead`: one with each session-watch minute line while the switch is on
/// (see [`carry_event_words`]).
pub const EV_BUFAHEAD_CARRY: u16 = 839;

/// The most views carried at once; past it a refused view is dropped, as with the switch off.
pub const CARRY_MOST: usize = 256;
/// A carried view is let through a full frame's caps once written this long ago, one per this long.
pub const LET_THROUGH_MS: u64 = 20;
/// With views carried the worker looks again this often, so a new frame's budget is used.
pub const CARRY_WAIT_MS: u64 = 4;
/// A carried view older than this is dropped (as `crate::bufahead` hands a range again after it).
pub const CARRY_STALE_MS: u64 = 2_000;

/// One view a frame's caps refused: its range and when it was written (its note's `first`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Carried {
    pub address: u64,
    pub len: u64,
    pub first: std::time::Instant,
}

/// The worker's carried views, oldest first, and when it last let one through the caps.
#[derive(Debug, Default)]
pub struct Carry {
    q: std::collections::VecDeque<Carried>,
    let_through_at: Option<std::time::Instant>,
}

impl Carry {
    pub const fn new() -> Self {
        Self { q: std::collections::VecDeque::new(), let_through_at: None }
    }

    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }

    pub fn len(&self) -> usize {
        self.q.len()
    }

    /// Carried; false (not carried) at [`CARRY_MOST`].
    pub fn push(&mut self, c: Carried) -> bool {
        if self.q.len() >= CARRY_MOST {
            return false;
        }
        self.q.push_back(c);
        true
    }

    pub fn front(&self) -> Option<Carried> {
        self.q.front().copied()
    }

    pub fn pop(&mut self) -> Option<Carried> {
        self.q.pop_front()
    }

    /// With the frame's caps full: whether the oldest carried view goes through now (written
    /// [`LET_THROUGH_MS`] ago or more, and none let through in the last [`LET_THROUGH_MS`]).
    /// Marks the time when it does.
    pub fn may_let_through(&mut self, now: std::time::Instant) -> bool {
        let gap = std::time::Duration::from_millis(LET_THROUGH_MS);
        let Some(c) = self.q.front() else { return false };
        let old = now.saturating_duration_since(c.first) >= gap;
        let spaced = self.let_through_at.is_none_or(|at| now.saturating_duration_since(at) >= gap);
        if old && spaced {
            self.let_through_at = Some(now);
        }
        old && spaced
    }
}

/// Whether a carried view is still the one its note says (`note`: the note's end, its `first`, and
/// whether it is still queued): not written again, not dropped, not made, and under
/// [`CARRY_STALE_MS`] old. Else it is dropped.
pub fn carried_still_wanted(note: Option<(u64, std::time::Instant, bool)>, c: &Carried, now: std::time::Instant) -> bool {
    note.is_some_and(|(end, first, queued)| {
        queued
            && end == c.address.saturating_add(c.len)
            && first == c.first
            && now.saturating_duration_since(first) < std::time::Duration::from_millis(CARRY_STALE_MS)
    })
}

use std::sync::atomic::{AtomicU64 as A64, Ordering::Relaxed as R};
// (Since the start, as the minute line's own counts. Written only with the switch on.)
static CARRIED: A64 = A64::new(0);
static LET_THROUGH: A64 = A64::new(0);
static CARRIED_MADE: A64 = A64::new(0);
static CARRIED_STALE: A64 = A64::new(0);
static CARRY_FULL: A64 = A64::new(0);
static CARRY_LOCK_WAITS: A64 = A64::new(0);
static CARRY_LOCK_US: A64 = A64::new(0);
static CARRY_NOW: A64 = A64::new(0);

/// The worker's counts, with the switch on (`crate::bufahead`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarryCount {
    /// Refused by the frame's caps and carried.
    Carried,
    /// Let through a full frame's caps ([`Carry::may_let_through`]).
    LetThrough,
    /// Taken from the carry to be made (or found made) in a later frame.
    Made,
    /// Dropped: written again, made, cleared or too old ([`carried_still_wanted`]).
    Stale,
    /// Not carried: the carry was at [`CARRY_MOST`] (dropped as with the switch off).
    Full,
}

pub fn carry_count(c: CarryCount) {
    let at = match c {
        CarryCount::Carried => &CARRIED,
        CarryCount::LetThrough => &LET_THROUGH,
        CarryCount::Made => &CARRIED_MADE,
        CarryCount::Stale => &CARRIED_STALE,
        CarryCount::Full => &CARRY_FULL,
    };
    at.fetch_add(1, R);
}

/// The views carried now, for the minute line.
pub fn carry_now(n: usize) {
    CARRY_NOW.store(n as u64, R);
}

/// A lock the carry takes on the worker (the notes' table, which the title's view writes and the
/// draws' slow fetches take too): tried first, and when it is held the wait is counted and timed,
/// so the line shows whether the carry's lookups ever wait on (or hold up) another thread.
pub fn carry_lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let at = std::time::Instant::now();
            let g = m.lock().unwrap_or_else(|e| e.into_inner());
            CARRY_LOCK_WAITS.fetch_add(1, R);
            CARRY_LOCK_US.fetch_add(at.elapsed().as_micros() as u64, R);
            g
        }
    }
}

/// The carry's counts since the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarryWindow {
    pub carried: u64,
    pub let_through: u64,
    pub made: u64,
    pub stale: u64,
    pub full: u64,
    pub lock_waits: u64,
    pub lock_us: u64,
    pub now: u64,
}

impl CarryWindow {
    fn read() -> Self {
        Self {
            carried: CARRIED.load(R),
            let_through: LET_THROUGH.load(R),
            made: CARRIED_MADE.load(R),
            stale: CARRIED_STALE.load(R),
            full: CARRY_FULL.load(R),
            lock_waits: CARRY_LOCK_WAITS.load(R),
            lock_us: CARRY_LOCK_US.load(R),
            now: CARRY_NOW.load(R),
        }
    }

    /// The plan row's clause on the minute line ("carried N, let through M, lock waits").
    pub fn line(&self) -> String {
        format!(
            "carried into the next frame (sc-streaming-18, CMAC_AMD_BUFAHEAD_CARRY on): carried {}, let through {}, lock waits {} \
             ({:.2} ms); of the carried {} made or found, {} stale, {} not carried at the most ({CARRY_MOST}), {} waiting now",
            self.carried,
            self.let_through,
            self.lock_waits,
            self.lock_us as f64 / 1e3,
            self.made,
            self.stale,
            self.full,
            self.now,
        )
    }
}

/// [`EV_BUFAHEAD_CARRY`]'s words (all since the start): aux = `AUX_SWITCH` | views carried now
/// (at most 0x3FFF); p0 = carried | let through << 32; p1 = made | stale << 32; p2 = lock waits |
/// not carried at the most << 32; p3 = lock wait µs.
pub fn carry_event_words(w: &CarryWindow) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    let aux = (w.now.min(0x3FFF) as u16) | mudskipper_blackbox::AUX_SWITCH;
    (
        aux,
        [
            pack_u32x2(c(w.carried), c(w.let_through)),
            pack_u32x2(c(w.made), c(w.stale)),
            pack_u32x2(c(w.lock_waits), c(w.full)),
            w.lock_us,
        ],
    )
}

/// With `crate::bufahead`'s minute line: the carry's clause, and its black-box event. `None` (and
/// nothing recorded) with the switch off, so the line reads as before.
pub fn carry_minute() -> Option<String> {
    if !BUFAHEAD_CARRY.on() {
        return None;
    }
    let w = CarryWindow::read();
    let (aux, p) = carry_event_words(&w);
    super::event(EV_BUFAHEAD_CARRY, aux, p);
    Some(w.line())
}

// ---- sc-streaming-19: the mesh sites census parsed off the pipeline worker ----

/// The switch: `crate::meshsites` `note` queues the mesh program's DXIL for one background thread
/// instead of parsing it on the pipeline worker (AMD cards only, off by default; the census runs
/// on AMD cards only anyway). Off (and on every other card) the worker parses it as before.
pub static MESH_SITES_LAZY: super::Switch = super::Switch::new("CMAC_AMD_MESH_SITES_LAZY");

/// Black-box code `amd.mesh_sites`: one with each mesh sites census (the fence's, the end's) while
/// the switch is on (see [`mesh_sites_event_words`]). Its aux carries [`AUX_MESH_SITES`] in bits
/// 12-13, so a later item of this lane can share the code with another kind there.
pub const EV_MESH_SITES: u16 = 840;
/// [`EV_MESH_SITES`]'s kind (bits 12-13 of aux): the mesh sites census.
pub const AUX_MESH_SITES: u16 = 1 << 12;

/// The census's parse counts with the switch on, since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshSitesParse {
    /// Programs the census counted.
    pub programs: u64,
    /// Programs parsed: by the background thread, and at a census or with the queue full (inline).
    pub background: u64,
    pub inline: u64,
    /// The parses' time, total and longest, in ns.
    pub total_ns: u64,
    pub longest_ns: u64,
    /// The most programs queued at once.
    pub queued_peak: u64,
}

impl MeshSitesParse {
    /// "mesh sites census: programs N, parse ms total X (...)".
    pub fn line(&self) -> String {
        format!(
            "mesh sites census: programs {}, parse ms total {:.2} (sc-streaming-19, CMAC_AMD_MESH_SITES_LAZY on: \
             longest {:.2} ms, off the pipeline workers {}, at a census or with the queue full {}, queued at most {})",
            self.programs,
            self.total_ns as f64 / 1e6,
            self.longest_ns as f64 / 1e6,
            self.background,
            self.inline,
            self.queued_peak
        )
    }
}

/// [`EV_MESH_SITES`]'s words: aux = [`AUX_MESH_SITES`] | `AUX_SWITCH` | queued at most (max 0xFFF);
/// p0 = programs; p1 = background | inline << 32; p2 = parse ns total; p3 = longest parse ns.
pub fn mesh_sites_event_words(s: &MeshSitesParse) -> (u16, [u64; 4]) {
    use mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    let aux = AUX_MESH_SITES | mudskipper_blackbox::AUX_SWITCH | s.queued_peak.min(0xFFF) as u16;
    (aux, [s.programs, pack_u32x2(c(s.background), c(s.inline)), s.total_ns, s.longest_ns])
}

/// With a mesh sites census while the switch is on: its line, and its black-box event.
pub fn mesh_sites_census(s: &MeshSitesParse) -> String {
    let (aux, p) = mesh_sites_event_words(s);
    super::event(EV_MESH_SITES, aux, p);
    s.line()
}

// ---- sc-new-02: each submission's send-ups from a snapshot in card memory ----

/// The switch: with `CMAC_SEND_BAR` unset, `crate::cardsend` takes each submission's changed
/// bytes into a snapshot in card memory the CPU writes (as `CMAC_SEND_BAR=1`), so the graphics
/// queue's copies read card memory, not the copies' CPU sides over the bus. AMD cards only, off by
/// default; an explicit `CMAC_SEND_BAR` value wins either way. Off (and on every other card) the
/// copies read the CPU sides as before.
pub static SEND_BAR: super::Switch = super::Switch::new("CMAC_AMD_SEND_BAR");

/// [`EV_MESH_SITES`]'s second kind (bits 12-13 of aux): the send-up window (sc-new-02).
pub const AUX_SEND_UP: u16 = 2 << 12;
/// In [`AUX_SEND_UP`]'s aux: the snapshot was on in the window (bit 11; frames in bits 0-10).
pub const AUX_SEND_SNAPSHOT: u16 = 1 << 11;

/// Since the last line: copies, ranges and bytes the submissions sent up (with or without a
/// snapshot), counted while [`send_counting`].
static SEND: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
/// Since the start: snapshot memory made and released, bytes (while [`send_counting`]).
static SEND_POOL: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Whether the send-ups are counted: the switch on, or the AMD counters on (step 1, the volume
/// with the snapshot off). Neither on another card.
pub fn send_counting() -> bool {
    SEND_BAR.on() || super::w0::on()
}

/// `crate::cardsend` `take`: the ranges of each copy a submission sends up.
pub fn send_up_noted<'a>(copies: impl Iterator<Item = &'a [(usize, usize)]>) {
    if !send_counting() {
        return;
    }
    let (mut n, mut ranges, mut bytes) = (0u64, 0u64, 0u64);
    for r in copies {
        n += 1;
        ranges += r.len() as u64;
        bytes += r.iter().map(|&(a, b)| (b - a) as u64).sum::<u64>();
    }
    use std::sync::atomic::Ordering::Relaxed;
    SEND[0].fetch_add(n, Relaxed);
    SEND[1].fetch_add(ranges, Relaxed);
    SEND[2].fetch_add(bytes, Relaxed);
}

/// `crate::cardsend`: snapshot memory made (`made`) or released (not), bytes.
pub fn send_pool(made: bool, bytes: u64) {
    if bytes > 0 && send_counting() {
        SEND_POOL[usize::from(!made)].fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
    }
}

/// One second's send-ups (the host's once-a-second lines).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SendWindow {
    pub frames: f64,
    /// Copies, ranges and bytes sent up.
    pub copies: u64,
    pub ranges: u64,
    pub bytes: u64,
    /// Whether the snapshot is on (`CMAC_SEND_BAR`, or [`SEND_BAR`]), and the bytes it took
    /// (each range on 16).
    pub snapshot: bool,
    pub snapshot_bytes: u64,
    /// Snapshot memory alive (made less released) and spare now, bytes.
    pub pool: u64,
    pub spare: u64,
    /// [`SEND_BAR`] on.
    pub switch: bool,
}

impl SendWindow {
    /// "send-up: snapshot on, MB per frame X in N ranges, snapshot pool MB P (...)".
    pub fn line(&self) -> String {
        let f = self.frames.max(1.0);
        format!(
            "send-up: snapshot {}, MB per frame {:.2} in {:.0} ranges, snapshot pool MB {} (sc-new-02, \
             CMAC_AMD_SEND_BAR {}: copies a frame {:.1}, snapshot MB a frame {:.2}, spare MB {}, frames {:.0})",
            if self.snapshot { "on" } else { "off" },
            self.bytes as f64 / f / 1e6,
            self.ranges as f64 / f,
            self.pool >> 20,
            if self.switch { "on" } else { "off" },
            self.copies as f64 / f,
            self.snapshot_bytes as f64 / f / 1e6,
            self.spare >> 20,
            self.frames
        )
    }

    /// [`EV_MESH_SITES`]'s words for this kind: aux = [`AUX_SEND_UP`] | `AUX_SWITCH` (the switch) |
    /// [`AUX_SEND_SNAPSHOT`] | frames (max 0x7FF); p0 = bytes sent up; p1 = ranges | copies << 32;
    /// p2 = snapshot bytes; p3 = pool MB | spare MB << 32.
    pub fn event_words(&self) -> (u16, [u64; 4]) {
        use mudskipper_blackbox::payload::pack_u32x2;
        let c = |v: u64| v.min(u64::from(u32::MAX));
        let mut aux = AUX_SEND_UP | (self.frames.max(0.0) as u64).min(0x7FF) as u16;
        if self.switch {
            aux |= mudskipper_blackbox::AUX_SWITCH;
        }
        if self.snapshot {
            aux |= AUX_SEND_SNAPSHOT;
        }
        (aux, [self.bytes, pack_u32x2(c(self.ranges), c(self.copies)), self.snapshot_bytes, pack_u32x2(self.pool >> 20, self.spare >> 20)])
    }
}

/// `crate::cardsend` `line`, once a second: while [`send_counting`], the window's line and its
/// black-box event; `snapshot` (asked only then) gives whether the snapshot is on, the bytes it
/// took since the last line, and the spare memory now. Off nothing is read, logged or recorded.
pub fn send_up_line(frames: f64, snapshot: impl FnOnce() -> (bool, u64, u64)) {
    if !send_counting() {
        return;
    }
    use std::sync::atomic::Ordering::Relaxed;
    let (on, snapshot_bytes, spare) = snapshot();
    let [copies, ranges, bytes] = [0, 1, 2].map(|i| SEND[i].swap(0, Relaxed));
    let pool = SEND_POOL[0].load(Relaxed).saturating_sub(SEND_POOL[1].load(Relaxed));
    let w = SendWindow { frames, copies, ranges, bytes, snapshot: on, snapshot_bytes, pool, spare, switch: SEND_BAR.on() };
    let (aux, p) = w.event_words();
    super::event(EV_MESH_SITES, aux, p);
    crate::overlay::record::logged("SENDUP", w.line());
}

// ---- sc-gpu-05: the texture events' arenas in card memory the CPU maps ----

/// sc-gpu-05 (F0138): the texture events' 32 MiB upload arenas (`crate::texevents` `make_upload`,
/// every copy the registry cuts: textures, mips, the texture objects' host copies, the card
/// detile's input) made in card memory the CPU maps (`Host::card_mapped_buffer`, a `GPU_UPLOAD`
/// heap) in place of the upload heap, so the card's copies read its own memory, not system memory
/// over the bus. Only where the host has `GPU_UPLOAD` heaps; an arena that cannot be made there
/// falls back to the upload heap. Buffers of their own (past `OWN_UPLOAD`) stay in the upload heap.
/// AMD (0x1002) only and off by default; NVIDIA (and every other card) keeps `Pool::Upload` arenas.
/// The same bytes reach the same textures, so the picture does not change.
pub static TEXEV_REBAR: super::Switch = super::Switch::new("CMAC_AMD_TEXEV_REBAR");

/// The rows the split of [`OBJECT_ROW`] adds (counters on, [`split_on`]): [`OBJECT_ROW`] keeps the
/// barriers into the copy layout, these the copies and the barriers back (with the held send's
/// upload wait).
pub const OBJECT_COPY_ROW: &str = "layer: uploads into texture objects: copies";
pub const OBJECT_BACK_ROW: &str = "layer: uploads into texture objects: barriers back";

/// The plan row's gate: the copies' own card time a frame at or above this keeps the arena switch.
pub const COPY_GATE_MS: f64 = 0.15;

/// [`EV_MESH_SITES`]'s third kind (bits 12-13 of aux): sc-gpu-05's window (`amd.texev_rebar`).
pub const AUX_TEXEV_REBAR: u16 = 3 << 12;
/// In [`AUX_TEXEV_REBAR`]'s aux: arenas were made in card memory (bit 11; frames in bits 0-10).
pub const AUX_ARENAS_CARD: u16 = 1 << 11;

/// Whether `Host::object_send` splits its layer's zone in three (copies apart from the bracket
/// barriers): with the AMD counters on only (`CMAC_AMD_W0_COUNTERS`, 0x1002). The marks are
/// timestamps, taken only with `CMAC_CARD_TIMES` (or the profiler) as well.
pub fn split_on() -> bool {
    super::w0::on()
}

/// The timestamps a layer list's heap holds (`crate::cardzones` `layer`): 3 as before (its one mark,
/// the close's, a measured read-back's), 9 with the split: two marks more (this split, or the
/// present bars' at the clear), and four more for the present's copy layer's loading-watch look
/// (`crate::overlay::loading`, waste hunt item 2, 2026-12-29: its turn, copy, count or turn back,
/// and what follows it).
pub fn layer_stamps() -> u32 {
    layer_stamps_for(split_on())
}

/// [`layer_stamps`], pure.
pub const fn layer_stamps_for(split: bool) -> u32 {
    if split { 9 } else { 3 }
}

/// Where an arena is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArenaMemory {
    /// The upload heap (system memory), as before.
    Upload,
    /// Card memory the CPU maps (`GPU_UPLOAD`).
    CardMapped,
}

/// Pure: an arena's memory for the switch's answer (`on`: asked and an AMD card) and whether the
/// host has `GPU_UPLOAD` heaps.
pub const fn arena_memory_for(on: bool, gpu_upload: bool) -> ArenaMemory {
    if on && gpu_upload { ArenaMemory::CardMapped } else { ArenaMemory::Upload }
}

/// The memory the next arena is wanted in. `gpu_upload` is asked only with the switch on (off, the
/// host's mapped-memory query and its log line stay where they were).
pub fn arena_memory(gpu_upload: impl FnOnce() -> bool) -> ArenaMemory {
    if !TEXEV_REBAR.on() {
        return ArenaMemory::Upload;
    }
    arena_memory_for(true, gpu_upload())
}

static ARENAS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// An arena wanted in card memory was made there (`card`), or fell back to the upload heap. Called
/// with the switch on only. The first of each logs and records [`EV_MESH_SITES`] (kind
/// [`AUX_TEXEV_REBAR`]), so a run without `CMAC_CARD_TIMES` still says which memory it used.
pub fn arena_made(card: bool) {
    let before = ARENAS[usize::from(!card)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if before == 0 {
        if card {
            tracing::info!("texture events: upload arenas in card memory the CPU maps (CMAC_AMD_TEXEV_REBAR, GPU_UPLOAD)");
        } else {
            tracing::warn!("texture events: an upload arena could not be made in card memory; the upload heap (CMAC_AMD_TEXEV_REBAR)");
        }
        let w = RebarWindow { arenas: arenas(), switch: true, ..RebarWindow::default() };
        let (aux, p) = w.event_words();
        super::event(EV_MESH_SITES, aux, p);
    }
}

/// Arenas made in card memory and those that fell back, since the start.
fn arenas() -> [u64; 2] {
    ARENAS.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed))
}

// ---- order 66 C3 (T05-P1 = T06-P1 = T15-P4): sc-gpu-05's arenas pooled in card-mapped heaps ----

/// Order 66 roadmap C3 (2026-12-28): with [`TEXEV_REBAR`] each card-memory arena was a new
/// committed `GPU_UPLOAD` resource (`Host::card_mapped_buffer`), which the driver zeroes, 32 MiB at a
/// time, and which is let go once it is full (about 4,593 a full-track flight [measured, c2f-judge]).
/// With `CMAC_AMD_TEXEV_ARENA_POOL` as well (AMD 0x1002 only, off by default) an arena is cut as a
/// placed buffer from `crate::heaps`' [`crate::heaps::Kind::CardMapped`] heaps (32 MiB each, one
/// arena a heap), which stay: making one maps and zeroes nothing, and the heap of a full arena is
/// taken again by a later one. An arena's piece comes back only when its buffer is destroyed, and
/// the buffer only once every submission whose copies read it has finished (each cut holds the
/// buffer, `Host::object_send` and the copy sends retire it: `crate::host::retire`), so no arena is
/// written again while the card may read it. While this is on, the card-mapped kind keeps
/// [`POOL_EMPTY_HEAPS`] empty heaps (not one) for the next arenas (`crate::heaps` `put_back`). A
/// piece that cannot be had (no heap, the host refused, the mapping failed) falls back to the
/// committed arena of before, counted ([`pool_made`]). Off (and on every other card, and without
/// `CMAC_AMD_TEXEV_REBAR`) arenas are made as before. The same bytes reach the same textures.
pub static TEXEV_ARENA_POOL: super::Switch = super::Switch::new("CMAC_AMD_TEXEV_ARENA_POOL");

/// Empty card-mapped heaps kept while [`TEXEV_ARENA_POOL`] is on (one before, as for every kind):
/// the queue holds its arena and two spares, and the arena of the last fill is still retiring.
pub const POOL_EMPTY_HEAPS: usize = 2;

/// Pure: whether an arena wanted in card memory is cut from the card-mapped heaps (`card`: the
/// arena is wanted in card memory, [`arena_memory`]; `on`: the pool switch, AMD only).
pub const fn arena_pool_for(card: bool, on: bool) -> bool {
    card && on
}

/// Whether the next card-memory arena is cut from the card-mapped heaps (`crate::texevents`
/// `arena_buffer`, only once [`arena_memory`] said card memory).
pub fn arena_pool() -> bool {
    arena_pool_for(true, TEXEV_ARENA_POOL.on())
}

/// Pure: the empty heaps a kind keeps (`crate::heaps` `put_back`): one, as before, but for the
/// card-mapped kind while the pool is on.
pub const fn empty_heaps_kept_for(card_mapped: bool, on: bool) -> usize {
    if card_mapped && on { POOL_EMPTY_HEAPS } else { 1 }
}

/// [`empty_heaps_kept_for`] with the switch (asked for the card-mapped kind only).
pub fn empty_heaps_kept(card_mapped: bool) -> usize {
    empty_heaps_kept_for(card_mapped, card_mapped && TEXEV_ARENA_POOL.on())
}

/// Arenas cut from a card-mapped heap piece, and those that fell back to a committed one, since the
/// start (written with the pool on only).
static POOLED: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// An arena wanted from the card-mapped heaps was cut there (`placed`), or fell back to a committed
/// one. Called with the pool on only. The first of each logs and records the sc-gpu-05 event (with
/// the pool's counts), so a run without `CMAC_CARD_TIMES` still says whether the pool worked.
pub fn pool_made(placed: bool) {
    let before = POOLED[usize::from(!placed)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if before == 0 {
        if placed {
            tracing::info!(
                "texture events: card-memory arenas cut from heaps of ours (CMAC_AMD_TEXEV_ARENA_POOL, not zeroed, reused)"
            );
        } else {
            tracing::warn!(
                "texture events: a card-memory arena could not be cut from a heap of ours; committed as before (CMAC_AMD_TEXEV_ARENA_POOL)"
            );
        }
        let w = RebarWindow { arenas: arenas(), switch: true, ..RebarWindow::default() }.with_pool(true);
        let (aux, p) = w.event_words();
        super::event(EV_MESH_SITES, aux, p);
    }
}

/// Arenas pooled and fallen back, since the start.
fn pooled() -> [u64; 2] {
    POOLED.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed))
}

/// Pure: the pool's bits of the sc-gpu-05 event's fourth word ([`RebarWindow::event_words`]): the
/// switch (bit 2), arenas pooled (bits 3-31), fallbacks (bits 32-63); 0 with the pool off.
pub const fn pool_word(on: bool, pooled: [u64; 2]) -> u64 {
    if !on {
        return 0;
    }
    let placed = if pooled[0] < (1 << 29) - 1 { pooled[0] } else { (1 << 29) - 1 };
    let fell = if pooled[1] < u32::MAX as u64 { pooled[1] } else { u32::MAX as u64 };
    1 << 2 | placed << 3 | fell << 32
}

/// Pure, for the black box's reader: (pool on, arenas pooled, fallbacks) from the fourth word.
pub const fn pool_from_word(p3: u64) -> (bool, u64, u64) {
    (p3 & 4 != 0, (p3 >> 3) & ((1 << 29) - 1), p3 >> 32)
}

std::thread_local! {
    /// Whether this thread's last cut of the registry's upload memory was from an arena in card
    /// memory (set with the switch on only, [`note_cut`]).
    static CUT_CARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `crate::texevents` `Queue::cut`: the cut just made is from card memory (`card`) or not. Nothing
/// with the switch off.
#[inline]
pub fn note_cut(card: bool) {
    if TEXEV_REBAR.on() {
        CUT_CARD.with(|c| c.set(card));
    }
}

/// A texture object's upload of `bytes`, fed from this thread's last cut: counted as read from card
/// memory ([`object_from_vram`]) or not ([`object_fallback`]). Nothing with the switch off (and the
/// counts themselves only with the counters on).
#[inline]
pub fn object_cut(bytes: u64) {
    if !TEXEV_REBAR.on() {
        return;
    }
    if CUT_CARD.with(std::cell::Cell::get) {
        object_from_vram(bytes);
    } else {
        object_fallback();
    }
}

/// One report window of sc-gpu-05: the split rows' ms a frame and the arenas.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RebarWindow {
    pub frames: f64,
    /// Whether the rows were split ([`split_on`]); else only `bracket_ms` (the whole row) is known.
    pub split: bool,
    /// [`OBJECT_ROW`]'s ms a frame: the barriers into the copy layout (the whole layer unsplit).
    pub bracket_ms: f64,
    pub copy_ms: f64,
    pub back_ms: f64,
    /// Arenas made in card memory, and fallen back, since the start.
    pub arenas: [u64; 2],
    /// [`TEXEV_REBAR`] on.
    pub switch: bool,
    /// Order 66 C3: arenas cut from the card-mapped heaps, and fallen back to committed ones, since
    /// the start ([`pool_made`]).
    pub pooled: [u64; 2],
    /// [`TEXEV_ARENA_POOL`] on.
    pub pool_switch: bool,
    /// The card-mapped heaps (`crate::heaps::kind_figures`): held now, their bytes, free bytes, and
    /// those made since the start; all 0 unless the pool is on.
    pub heaps: [u64; 4],
}

impl RebarWindow {
    /// Pure: the window from the report's rows.
    pub fn new(frames: f64, split: bool, rows: &[super::CardRow], arenas: [u64; 2], switch: bool) -> Self {
        let ms = |name: &str| rows.iter().find(|r| r.3 == name).map_or(0.0, |r| r.0);
        Self {
            frames,
            split,
            bracket_ms: ms(OBJECT_ROW),
            copy_ms: ms(OBJECT_COPY_ROW),
            back_ms: ms(OBJECT_BACK_ROW),
            arenas,
            switch,
            ..Self::default()
        }
    }

    /// The window with the pool's counts and the card-mapped heaps' figures, read now (`on`: the
    /// pool switch; off they stay 0 and nothing is read).
    pub fn with_pool(self, on: bool) -> Self {
        if !on {
            return self;
        }
        let [held, bytes, free, _] = crate::heaps::kind_figures(crate::heaps::Kind::CardMapped);
        let made = crate::heaps::made_of(crate::heaps::Kind::CardMapped);
        Self { pooled: pooled(), pool_switch: true, heaps: [held, bytes, free, made], ..self }
    }

    /// The plan's gate: the copies' own time at or above [`COPY_GATE_MS`]; `None` unsplit.
    pub fn gate(&self) -> Option<bool> {
        self.split.then_some(self.copy_ms >= COPY_GATE_MS)
    }

    /// The plan row's line ("texture-object uploads: copy ms C, bracket ms B, arenas card-mapped yes/no").
    pub fn line(&self) -> String {
        let (copy, gate) = match self.gate() {
            Some(g) => (format!("{:.3}", self.copy_ms), if g { "yes" } else { "no" }),
            None => ("- (not split: CMAC_AMD_W0_COUNTERS off)".to_owned(), "-"),
        };
        format!(
            "texture-object uploads (sc-gpu-05) per frame over {:.0} frames: copy ms {copy}, bracket ms {:.3} \
             (into the copy layout {:.3}, back {:.3}), arenas card-mapped {} (card {}, fell back {}), \
             CMAC_AMD_TEXEV_REBAR {}; copy at least {COPY_GATE_MS} ms (the gate): {gate}",
            self.frames,
            self.bracket_ms + self.back_ms,
            self.bracket_ms,
            self.back_ms,
            if self.arenas[0] > 0 { "yes" } else { "no" },
            self.arenas[0],
            self.arenas[1],
            if self.switch { "on" } else { "off" },
        ) + &self.pool_line()
    }

    /// The pool's part of [`Self::line`] (order 66 C3): nothing with the pool off.
    fn pool_line(&self) -> String {
        if !self.pool_switch {
            return String::new();
        }
        format!(
            "; arena pool (CMAC_AMD_TEXEV_ARENA_POOL on): cut from card-mapped heaps {}, fell back to committed {}, \
             card-mapped heaps held {} ({} MB, {} MB free), made since the start {}",
            self.pooled[0],
            self.pooled[1],
            self.heaps[0],
            self.heaps[1] >> 20,
            self.heaps[2] >> 20,
            self.heaps[3],
        )
    }

    /// [`EV_MESH_SITES`]'s words for this kind: aux = [`AUX_TEXEV_REBAR`] | `AUX_SWITCH` (the switch)
    /// | [`AUX_ARENAS_CARD`] (arenas in card memory) | frames (max 0x7FF); p0 = copy us | bracket in
    /// us << 32; p1 = back us | split (0/1) << 32; p2 = arenas in card memory | fallen back << 32;
    /// p3 = the gate (0 no, 1 yes, 2 not split; bits 0-1) | the arena pool's switch (bit 2) | arenas
    /// cut from card-mapped heaps (bits 3-31) | pool fallbacks to committed << 32 (order 66 C3; 0
    /// above bit 1 with the pool off).
    pub fn event_words(&self) -> (u16, [u64; 4]) {
        use mudskipper_blackbox::payload::pack_u32x2;
        let us = |ms: f64| (ms.max(0.0) * 1e3).round() as u64;
        let mut aux = AUX_TEXEV_REBAR | (self.frames.max(0.0) as u64).min(0x7FF) as u16;
        if self.switch {
            aux |= mudskipper_blackbox::AUX_SWITCH;
        }
        if self.arenas[0] > 0 {
            aux |= AUX_ARENAS_CARD;
        }
        let gate = match self.gate() {
            Some(false) => 0,
            Some(true) => 1,
            None => 2,
        };
        (
            aux,
            [
                pack_u32x2(us(self.copy_ms), us(self.bracket_ms)),
                pack_u32x2(us(self.back_ms), u64::from(self.split)),
                pack_u32x2(self.arenas[0], self.arenas[1]),
                gate | pool_word(self.pool_switch, self.pooled),
            ],
        )
    }
}

/// [`card_rows`]'s part for sc-gpu-05: with the switch or the split on, the line (tag `TEXREBAR`)
/// and its event. Off nothing is read, logged or recorded.
fn rebar_line(frames: f64, rows: &[super::CardRow]) {
    let (switch, split) = (TEXEV_REBAR.on(), split_on());
    if !switch && !split {
        return;
    }
    let w = RebarWindow::new(frames, split, rows, arenas(), switch).with_pool(switch && TEXEV_ARENA_POOL.on());
    crate::overlay::record::logged("TEXREBAR", w.line());
    let (aux, p) = w.event_words();
    super::event(EV_MESH_SITES, aux, p);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sc-new-02 off (another card, or the switch not set): the switch reads off, so
    /// `cardsend::wanted` keeps `None` with `CMAC_SEND_BAR` unset (no snapshot, the copies read the
    /// CPU sides as before), and nothing is counted or logged.
    #[test]
    fn send_bar_off_path_keeps_no_snapshot() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_SEND_BAR and CMAC_AMD_W0_COUNTERS are not set in tests.)
                assert!(!SEND_BAR.on());
                assert!(!send_counting());
                assert_eq!(crate::cardsend::mode(None, SEND_BAR.on()), None);
                let r: &[(usize, usize)] = &[(0, 64)];
                send_up_noted([r].into_iter());
                send_pool(true, 1 << 20);
                let mut asked = false;
                send_up_line(60.0, || {
                    asked = true;
                    (false, 0, 0)
                });
                assert!(!asked, "off: the snapshot side is not read");
            });
        }
        use std::sync::atomic::Ordering::Relaxed;
        assert_eq!(SEND.each_ref().map(|a| a.load(Relaxed)), [0, 0, 0]);
        assert_eq!(SEND_POOL.each_ref().map(|a| a.load(Relaxed)), [0, 0]);
        assert!(!super::super::on_for(true, false), "another card: never on");
    }

    #[test]
    fn send_up_window_line_and_words() {
        use mudskipper_blackbox::payload::pack_u32x2;
        let w = SendWindow {
            frames: 60.0,
            copies: 600,
            ranges: 12_000,
            bytes: 180_000_000,
            snapshot: true,
            snapshot_bytes: 190_000_000,
            pool: 48 << 20,
            spare: 16 << 20,
            switch: true,
        };
        assert!(w.line().starts_with("send-up: snapshot on, MB per frame 3.00 in 200 ranges, snapshot pool MB 48 "));
        let (aux, p) = w.event_words();
        assert_eq!(aux, AUX_SEND_UP | mudskipper_blackbox::AUX_SWITCH | AUX_SEND_SNAPSHOT | 60);
        assert_eq!(aux & (3 << 12), AUX_SEND_UP);
        assert_ne!(AUX_SEND_UP, AUX_MESH_SITES);
        assert_eq!(p, [180_000_000, pack_u32x2(12_000, 600), 190_000_000, pack_u32x2(48, 16)]);
        let off = SendWindow { snapshot: false, switch: false, frames: 5000.0, ..w };
        assert!(off.line().starts_with("send-up: snapshot off, "));
        assert_eq!(off.event_words().0, AUX_SEND_UP | 0x7FF);
    }

    /// sc-streaming-19 off (another card, or the switch not set): the switch reads off, so
    /// `meshsites::note` parses on the pipeline worker as before and nothing is recorded.
    #[test]
    fn mesh_sites_lazy_off_path_keeps_the_inline_parse() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_MESH_SITES_LAZY is not set in tests.)
                assert!(!MESH_SITES_LAZY.on());
            });
        }
        assert!(!super::super::on_for(true, false), "another card: never on");
    }

    #[test]
    fn mesh_sites_event_words_pack() {
        let s = MeshSitesParse { programs: 9, background: 7, inline: 2, total_ns: 3_500_000, longest_ns: 900_000, queued_peak: 5 };
        let (aux, p) = mesh_sites_event_words(&s);
        assert_eq!(aux, AUX_MESH_SITES | mudskipper_blackbox::AUX_SWITCH | 5);
        assert_eq!(p, [9, 7 | 2 << 32, 3_500_000, 900_000]);
        assert!(super::super::plan_code(EV_MESH_SITES));
        assert!(s.line().starts_with("mesh sites census: programs 9, parse ms total 3.50 "));
        let big = MeshSitesParse { queued_peak: 1 << 20, ..s };
        assert_eq!(mesh_sites_event_words(&big).0 & 0xFFF, 0xFFF);
    }

    /// sc-memory-05 off (another card, or the switch not set): the switch reads off, so
    /// `stall::took` stamps `TAKER` as before and `report` reads it as before.
    #[test]
    fn taker_slots_off_path_keeps_taker() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_TAKER_SLOTS is not set in tests.)
                assert!(!TAKER_SLOTS.on());
            });
        }
        assert!(!super::super::on_for(true, false));
        assert!(!super::super::on_for(false, true));
    }

    /// The "last taker" scan: the newest stamp wins, ties are counted, a slot that never took the
    /// lock is skipped, and `TAKER` (stamped by threads with no slot) wins when newer.
    #[test]
    fn last_taker_scan() {
        assert_eq!(last_taker([], None), Taker { thread: 0, at: 0, ties: 0 });
        assert_eq!(last_taker([(7, 0), (8, 0)], None).thread, 0);
        // Stamps are coarse ms + 1: a take at ms 0 is still seen.
        assert_eq!(last_taker([(7, 1)], None), Taker { thread: 7, at: 0, ties: 0 });
        assert_eq!(last_taker([(7, 501), (8, 901), (9, 301)], None), Taker { thread: 8, at: 900, ties: 0 });
        assert_eq!(last_taker([(7, 901), (8, 901), (9, 301)], None), Taker { thread: 7, at: 900, ties: 1 });
        // A thread with no slot took it later: TAKER's answer.
        assert_eq!(last_taker([(7, 501)], Some((40, 800))), Taker { thread: 40, at: 800, ties: 0 });
        assert_eq!(last_taker([(7, 901)], Some((40, 800))).thread, 7);
        assert_eq!(last_taker([], Some((40, 0))).thread, 40);
        assert_eq!(last_taker([(7, 901)], Some((0, 0))).thread, 7);
    }

    #[test]
    fn taker_report_line_and_words() {
        use mudskipper_blackbox::payload::pack_u32x2;
        let r = TakerReport {
            slots: [Taker { thread: 11, at: 900, ties: 0 }, Taker { thread: 12, at: 400, ties: 2 }],
            shared: Some([11, 13]),
            scanned: 30,
        };
        assert!(r.line().starts_with("stall report: last taker found via slots (same as TAKER: no;"));
        assert_eq!((r.same(0), r.same(1)), (Some(true), Some(false)));
        let (aux, p) = taker_event_words(&r);
        assert_eq!(aux, 30 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p, [pack_u32x2(11, 12), pack_u32x2(900, 400), 0b101, pack_u32x2(0, 2)]);
        let yes = TakerReport { shared: Some([11, 12]), ..r };
        assert!(yes.line().starts_with("stall report: last taker found via slots (same as TAKER: yes;"));
        assert_eq!(taker_event_words(&yes).1[2], 0b111);
        let alone = TakerReport { shared: None, ..r };
        assert!(alone.line().contains("same as TAKER: not kept"));
        assert_eq!(taker_event_words(&alone).1[2], 0);
    }

    /// sc-everything-09 off (another card, or the switch not set): the driver is asked as before,
    /// nothing is kept or counted.
    #[test]
    fn alloc_off_path_asks_the_driver_and_counts_nothing() {
        let t = 0x1000usize as *mut std::ffi::c_void;
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_ALLOC_SIZE_FROM_HEAP and CMAC_AMD_W0_COUNTERS are not set in tests.)
                assert!(!ALLOC_SIZE_FROM_HEAP.on());
                placed_bytes(t, 4096);
                assert_eq!(PLACED.with(std::cell::Cell::get), (0, 0));
                let mut asked = 0;
                assert_eq!(
                    alloc_size(t, || {
                        asked += 1;
                        65_536
                    }),
                    65_536
                );
                assert_eq!(asked, 1);
                assert_eq!(ALLOC_MADE.get() + ALLOC_FROM_HEAP.get() + ALLOC_QUERIES.get() + ALLOC_MISMATCH.get(), 0);
            });
        }
        // Set on another card the switch stays off.
        assert!(!super::super::on_for(true, false));
        // Even with a value kept, off asks the driver.
        PLACED.with(|p| p.set((t as usize, 4096)));
        assert_eq!(alloc_size_if(false, false, t, || 65_536), 65_536);
        PLACED.with(|p| p.set((0, 0)));
    }

    #[test]
    fn alloc_on_takes_the_heap_size_only_for_that_texture() {
        let (t, other) = (0x2000usize as *mut std::ffi::c_void, 0x3000usize as *mut std::ffi::c_void);
        PLACED.with(|p| p.set((t as usize, 8192)));
        assert_eq!(alloc_size_if(true, false, t, || panic!("no driver query")), 8192);
        // Taken: a second ask, or another texture, goes to the driver.
        assert_eq!(alloc_size_if(true, false, t, || 7), 7);
        PLACED.with(|p| p.set((t as usize, 8192)));
        assert_eq!(alloc_size_if(true, false, other, || 9), 9);
        assert_eq!(PLACED.with(std::cell::Cell::get), (0, 0));
    }

    /// sc-streaming-28 off (another card, or the counters not asked for): no clock, no count, no
    /// line or event; the switch is off, so every call casts as before.
    #[test]
    fn residency_off_path_times_and_counts_nothing() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_RESIDENCY_SKIP and CMAC_AMD_W0_COUNTERS are not set in tests.)
                assert!(!RESIDENCY_SKIP.on());
                let began = residency_begin();
                assert!(began.is_none());
                residency_done(began, false);
                residency_cast_saved();
                assert_eq!(RES_CALLS.get() + RES_FAILED.get() + RES_CASTS_SAVED.get() + RES_US.get(), 0);
                assert_eq!(RES_LONGEST.load(std::sync::atomic::Ordering::Relaxed), 0);
            });
        }
        assert!(!super::super::on_for(true, false));
    }

    #[test]
    fn residency_window_line_and_words() {
        let w = ResidencyWindow { calls: 40, failed: 1, casts_saved: 39, total_us: 800, longest_us: 90, on: true };
        assert!(w.line(300.0).starts_with("residency priority calls 40, skipped 0 (sc-streaming-28"));
        assert!(w.line(300.0).contains("device casts saved 39"));
        let (aux, p) = residency_event_words(&w, 300.0);
        assert_eq!(aux, 300 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p, [mudskipper_blackbox::payload::pack_u32x2(40, 1), 39, 800, 90]);
        let off = ResidencyWindow { on: false, casts_saved: 0, ..w };
        assert!(off.line(1.0).contains("CMAC_AMD_RESIDENCY_SKIP off"));
        assert_eq!(residency_event_words(&off, 2.0).0, 2);
    }

    #[test]
    fn alloc_window_line_and_words() {
        let w = AllocWindow { made: 400, from_heap: 398, queries: 52, checked: 50, mismatches: 0, on: true };
        assert!(w.line(300.0).starts_with("host textures: made 400, size from heap 398, driver queries 52, mismatches 0"));
        let (aux, p) = alloc_event_words(&w, 300.0);
        assert_eq!(aux, 300 | mudskipper_blackbox::AUX_SWITCH);
        use mudskipper_blackbox::payload::pack_u32x2;
        assert_eq!(p, [pack_u32x2(400, 398), pack_u32x2(52, 0), 50, 0]);
        let off = AllocWindow { on: false, ..w };
        assert!(off.line(1.0).contains("CMAC_AMD_ALLOC_SIZE_FROM_HEAP off"));
        assert_eq!(alloc_event_words(&off, 2.0).0, 2);
    }

    /// sc-diagnostics-03 off (another card, or the switch not set): the list is made as before in
    /// every build, no clock is read and nothing is counted, logged or recorded.
    #[test]
    fn overlap_off_path_makes_the_list_and_counts_nothing() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_TEX_OVERLAP_OFF and CMAC_AMD_W0_COUNTERS are not set in tests.)
                assert!(!TEX_OVERLAP_OFF.on());
                assert!(overlap_list());
                let began = overlap_hold_begin();
                assert!(began.is_none());
                overlap_hold(began, false);
                assert_eq!(OVERLAP_EVENTS.get() + OVERLAP_SKIPPED.get() + OVERLAP_HOLD_US.get(), 0);
            });
        }
        // Set on another card the switch stays off; on an AMD card only a release build skips.
        assert!(overlap_list_for(false, super::super::on_for(true, false)));
        assert!(!overlap_list_for(false, super::super::on_for(true, true)));
        assert!(overlap_list_for(true, true));
        assert!(overlap_list_for(true, false));
    }

    #[test]
    fn overlap_window_line_and_words() {
        let w = OverlapWindow { events: 600, skipped: 600, hold_us: 1_200, longest_us: 40, off: true };
        assert!(w.line(300.0).starts_with("texture overlap list: skipped 600 events (release) of 600"));
        let (aux, p) = overlap_event_words(&w, 300.0);
        assert_eq!(aux, 300 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p, [mudskipper_blackbox::payload::pack_u32x2(600, 600), 1_200, 40, 0]);
        let kept = OverlapWindow { off: false, skipped: 0, ..w };
        assert!(kept.line(1.0).contains("CMAC_AMD_TEX_OVERLAP_OFF off"));
        assert_eq!(overlap_event_words(&kept, 2.0).0, 2);
    }

    /// sc-streaming-08 off (another card, or the counters not asked for): no note, no clock, no
    /// count, no line or event; the close's wait is the old one.
    #[test]
    fn settle_off_path_notes_and_counts_nothing() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                assert!(!super::super::w0::on());
                assert!(heap_pass_settle(7).is_none());
                assert!(settle_begin(false, 7).is_none());
                heap_pass_settle_gave_up();
                heap_pass_settle_line(300.0);
                assert_eq!(SETTLE_GAVE_UP.get() + SETTLE_WAITS.get() + SETTLE_US.get(), 0);
            });
        }
    }

    #[test]
    fn settle_window_line_and_words() {
        let w = SettleWindow { waits: 12, long: 2, total_us: 9_000, longest_us: 4_250, gave_up: 0 };
        assert!(w.long_seen());
        assert!(w.line(300.0).starts_with("heap pass settle: waits 12, >2 ms 2, longest 4.25 ms"));
        let (aux, p) = settle_event_words(&w, 300.0);
        assert_eq!(aux, 300 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p, [mudskipper_blackbox::payload::pack_u32x2(12, 2), 9_000, 4_250, 0]);
        let quiet = SettleWindow { waits: 3, long: 0, total_us: 300, longest_us: 150, gave_up: 1 };
        assert!(!quiet.long_seen());
        assert_eq!(settle_event_words(&quiet, 0.0).0, 0);
    }

    fn counted() -> u64 {
        OBJECT_BYTES.iter().map(Counter::get).sum::<u64>() + OBJECT_UPLOADS.get()
    }

    /// Off (another card, or the counters not asked for): nothing counted, no row added or changed,
    /// so the recorded commands and the costs line are as they were.
    #[test]
    fn off_path_counts_nothing_and_leaves_rows() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_W0_COUNTERS is not set in tests: off on both cards.)
                assert!(!super::super::w0::on());
                let before = counted();
                object_bytes(OBJECT_VIDEO, 1 << 20);
                object_bytes_if(false, OBJECT_LOCK, 4096);
                object_from_vram(77);
                object_fallback();
                assert_eq!(counted(), before);
                assert_eq!(OBJECT_FROM_VRAM.get() + OBJECT_FALLBACK.get(), 0);
                let mut rows: Vec<super::super::CardRow> = vec![(0.12, 1.0, 0.2, OBJECT_ROW.into()), (1.0, 2.0, 0.5, "x".into())];
                let was = rows.clone();
                card_rows(60.0, &mut rows);
                assert_eq!(rows, was);
            });
        }
    }

    #[test]
    fn window_rate_and_gate() {
        // 120 frames, 2.4 GB in all: 20 MB a frame; row 1 ms a frame -> 20 GB/s, bus-bound.
        let w = ObjectWindow::new([1_200_000_000, 0, 1_200_000_000, 0], 240, 0, 0, 120.0, 1.0);
        assert_eq!(w.bytes, 20_000_000.0);
        assert_eq!(w.uploads, 2.0);
        assert!((w.gbs.unwrap() - 20.0).abs() < 1e-9);
        assert!(w.bus_bound());
        let (aux, p) = object_event_words(&w, 120.0);
        assert_eq!(aux, 120 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p[0], 20_000_000);
        assert_eq!(p[2] & 0xFFFF_FFFF, 10_000_000);
        assert_eq!(p[3], mudskipper_blackbox::payload::pack_u32x2(1000, 20_000));
        // Row not timed: no rate, not bus-bound.
        let w = ObjectWindow::new([1, 2, 3, 4], 4, 0, 0, 1.0, 0.0);
        assert_eq!(w.gbs, None);
        assert!(!w.bus_bound());
        assert!(w.line(1.0).contains("row not timed"));
        // 5 MB a frame in 1 ms: 5 GB/s, under the gate.
        assert!(!ObjectWindow::new([5_000_000, 0, 0, 0], 1, 0, 0, 1.0, 1.0).bus_bound());
    }

    #[test]
    fn row_is_found_by_name() {
        let rows: Vec<super::super::CardRow> =
            vec![(0.5, 1.0, 0.5, "other".into()), (0.14, 3.0, 0.1, OBJECT_ROW.into()), (0.3, 1.0, 0.3, format!("{OBJECT_ROW} (compute queue)"))];
        assert_eq!(object_row_ms(&rows), 0.14);
        assert_eq!(object_row_ms(&[]), 0.0);
    }

    /// sc-streaming-18 off (another card, or the switch not set): the switch reads off, so the
    /// worker drops a refused view as before, and the minute line gets no clause and records nothing.
    #[test]
    fn carry_off_path_drops_as_before_and_says_nothing() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_BUFAHEAD_CARRY is not set in tests.)
                assert!(!BUFAHEAD_CARRY.on());
                assert_eq!(carry_minute(), None);
            });
        }
        assert!(!super::super::on_for(true, false));
    }

    /// The carry keeps its oldest first, holds `CARRY_MOST` at most, and lets one through a full
    /// frame only once it was written `LET_THROUGH_MS` ago, one per `LET_THROUGH_MS`.
    #[test]
    fn carry_order_most_and_let_through() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut c = Carry::new();
        assert!(!c.may_let_through(ms(100)), "nothing carried");
        for i in 0..CARRY_MOST as u64 {
            assert!(c.push(Carried { address: 0x1000 * (i + 1), len: 64, first: ms(i) }));
        }
        assert!(!c.push(Carried { address: 1, len: 1, first: t0 }), "past the most");
        assert_eq!((c.len(), c.front().map(|f| f.address)), (CARRY_MOST, Some(0x1000)));
        // Written at 0: not yet at 19 ms, through at 20, then not again until 40.
        assert!(!c.may_let_through(ms(19)));
        assert!(c.may_let_through(ms(20)));
        assert_eq!(c.pop().map(|f| f.address), Some(0x1000));
        assert!(!c.may_let_through(ms(39)));
        assert!(c.may_let_through(ms(40)));
        assert_eq!(c.len(), CARRY_MOST - 1);
    }

    /// A carried view is made only while its note is the same one, still queued, and young.
    #[test]
    fn carried_view_is_wanted_only_while_its_note_is_the_same() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let c = Carried { address: 0x1000, len: 0x100, first: t0 };
        let now = t0 + Duration::from_millis(5);
        assert!(carried_still_wanted(Some((0x1100, t0, true)), &c, now));
        assert!(!carried_still_wanted(None, &c, now), "cleared");
        assert!(!carried_still_wanted(Some((0x1100, t0, false)), &c, now), "made or skipped since");
        assert!(!carried_still_wanted(Some((0x1080, t0, true)), &c, now), "another range");
        assert!(!carried_still_wanted(Some((0x1100, now, true)), &c, now), "written again");
        assert!(!carried_still_wanted(Some((0x1100, t0, true)), &c, t0 + Duration::from_millis(CARRY_STALE_MS)), "too old");
    }

    #[test]
    fn carry_line_and_words() {
        let w = CarryWindow { carried: 7, let_through: 2, made: 6, stale: 1, full: 0, lock_waits: 3, lock_us: 1500, now: 4 };
        let line = w.line();
        assert!(line.contains("carried 7, let through 2, lock waits 3 (1.50 ms)"), "{line}");
        let (aux, p) = carry_event_words(&w);
        assert_eq!(aux, 4 | mudskipper_blackbox::AUX_SWITCH);
        assert_eq!(p, [7 | (2 << 32), 6 | (1 << 32), 3, 1500]);
    }

    /// The carry's lock: an unheld lock is taken without a counted wait.
    #[test]
    fn carry_lock_takes_a_free_lock_without_a_wait() {
        let m = std::sync::Mutex::new(5u32);
        let before = CARRY_LOCK_WAITS.load(R);
        assert_eq!(*carry_lock(&m), 5);
        assert_eq!(CARRY_LOCK_WAITS.load(R), before);
    }

    /// sc-gpu-05 off (another card, or the switch not set): arenas stay in the upload heap, the
    /// host's mapped-memory query is not asked, a cut notes nothing, an object upload counts nothing,
    /// a layer keeps its 3 timestamps and the report gets no line.
    #[test]
    fn texev_rebar_off_path_keeps_upload_arenas() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_TEXEV_REBAR and CMAC_AMD_W0_COUNTERS are not set in tests.)
                assert!(!TEXEV_REBAR.on());
                assert!(!split_on());
                assert_eq!(layer_stamps(), 3);
                let mut asked = false;
                assert_eq!(
                    arena_memory(|| {
                        asked = true;
                        true
                    }),
                    ArenaMemory::Upload
                );
                assert!(!asked, "off: the GPU_UPLOAD query is not asked");
                CUT_CARD.with(|c| c.set(false));
                note_cut(true);
                assert!(!CUT_CARD.with(std::cell::Cell::get), "off: a cut notes nothing");
                let before = (OBJECT_FROM_VRAM.get(), OBJECT_FALLBACK.get());
                object_cut(1 << 20);
                assert_eq!((OBJECT_FROM_VRAM.get(), OBJECT_FALLBACK.get()), before);
            });
        }
        // NVIDIA (any card but 0x1002): never card-mapped, even asked and with GPU_UPLOAD heaps.
        assert!(!super::super::on_for(true, false));
        assert_eq!(arena_memory_for(super::super::on_for(true, false), true), ArenaMemory::Upload);
        assert_eq!(arena_memory_for(false, true), ArenaMemory::Upload);
        assert_eq!(arena_memory_for(true, false), ArenaMemory::Upload, "no GPU_UPLOAD heaps: the upload heap");
        assert_eq!(arena_memory_for(true, true), ArenaMemory::CardMapped);
        assert_eq!(layer_stamps_for(false), 3);
        assert_eq!(layer_stamps_for(true), 9);
    }

    /// The split rows, the gate, the line and the event's words.
    #[test]
    fn texev_rebar_window_line_and_words() {
        use mudskipper_blackbox::payload::pack_u32x2;
        let rows: Vec<super::super::CardRow> = vec![
            (0.03, 1.0, 0.05, OBJECT_ROW.into()),
            (0.20, 1.0, 0.40, OBJECT_COPY_ROW.into()),
            (0.02, 1.0, 0.03, OBJECT_BACK_ROW.into()),
            (1.00, 1.0, 1.00, "other".into()),
        ];
        // The object uploads' rate still reads the whole layer.
        assert!((object_row_ms(&rows) - 0.25).abs() < 1e-12);
        let w = RebarWindow::new(60.0, true, &rows, [4, 1], true);
        assert_eq!(w.gate(), Some(true));
        let (aux, p) = w.event_words();
        assert_eq!(aux, AUX_TEXEV_REBAR | mudskipper_blackbox::AUX_SWITCH | AUX_ARENAS_CARD | 60);
        assert_eq!(p, [pack_u32x2(200, 30), pack_u32x2(20, 1), pack_u32x2(4, 1), 1]);
        assert!(w.line().contains("copy ms 0.200, bracket ms 0.050"), "{}", w.line());
        assert!(w.line().contains("arenas card-mapped yes (card 4, fell back 1)"));
        assert!(super::super::plan_code(EV_MESH_SITES));
        // Unsplit (counters off, switch on): copy unknown, the gate not judged.
        let u = RebarWindow::new(60.0, false, &rows[..1], [0, 0], true);
        assert_eq!(u.gate(), None);
        assert_eq!(u.event_words().1[3], 2);
        assert_eq!(u.event_words().0 & AUX_ARENAS_CARD, 0);
        assert!(u.line().contains("arenas card-mapped no"));
        // Below the gate.
        let low = RebarWindow { copy_ms: 0.149, ..w };
        assert_eq!(low.gate(), Some(false));
        // The kinds sharing code 840 stay apart.
        assert_ne!(AUX_TEXEV_REBAR, AUX_MESH_SITES);
        assert_ne!(AUX_TEXEV_REBAR, AUX_SEND_UP);
        // The pool off: its bits stay 0 and the line has no pool part.
        assert!(!w.line().contains("arena pool"));
    }

    /// Order 66 C3 off (another card, or the switch not set): no arena is cut from the card-mapped
    /// heaps and every kind keeps one empty heap, as before. NVIDIA never pools, even asked.
    #[test]
    fn texev_arena_pool_off_keeps_committed_arenas_and_one_empty_heap() {
        for amd in [false, true] {
            super::super::test_card(amd, || {
                // (CMAC_AMD_TEXEV_ARENA_POOL is not set in tests.)
                assert!(!TEXEV_ARENA_POOL.on());
                assert!(!arena_pool());
                assert_eq!(empty_heaps_kept(true), 1);
                assert_eq!(empty_heaps_kept(false), 1);
            });
        }
        assert!(!arena_pool_for(true, super::super::on_for(true, false)), "NVIDIA: never");
        assert!(!arena_pool_for(false, true), "not wanted in card memory: the upload heap, as before");
        assert!(arena_pool_for(true, true));
        assert_eq!(empty_heaps_kept_for(false, true), 1, "other kinds keep one, pool on or not");
        assert_eq!(empty_heaps_kept_for(true, false), 1);
        assert_eq!(empty_heaps_kept_for(true, true), POOL_EMPTY_HEAPS);
        assert_eq!(pool_word(false, [9, 9]), 0);
    }

    /// The pool's line part and its bits of the event's fourth word, read back.
    #[test]
    fn texev_arena_pool_line_and_words() {
        let w = RebarWindow {
            pooled: [4593, 2],
            pool_switch: true,
            heaps: [3, 96 << 20, 32 << 20, 5],
            ..RebarWindow::new(60.0, false, &[], [4595, 0], true)
        };
        let line = w.line();
        assert!(
            line.contains(
                "arena pool (CMAC_AMD_TEXEV_ARENA_POOL on): cut from card-mapped heaps 4593, fell back to committed 2, \
                 card-mapped heaps held 3 (96 MB, 32 MB free), made since the start 5"
            ),
            "{line}"
        );
        let p3 = w.event_words().1[3];
        assert_eq!(p3 & 3, 2, "the gate still reads: not split");
        assert_eq!(pool_from_word(p3), (true, 4593, 2));
        assert_eq!(pool_from_word(pool_word(true, [u64::MAX, u64::MAX])), (true, (1 << 29) - 1, u64::from(u32::MAX)));
        assert_eq!(pool_from_word(2), (false, 0, 0));
    }
}
