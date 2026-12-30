//! The host's two queues. The title has one graphics queue and four
//! compute queues, ordered against each other only by its own fences (its
//! value waits and bottom-of-pipe writes, and its queue fences). Its
//! graphics queue's submissions run on host queue [`GRAPHICS`], those of
//! its compute queues on [`COMPUTE`], one host queue for the four, in the
//! order they are submitted.
//!
//! The copies into buffers in the card's memory that a title event says
//! are final and that no list still to run depends on as they were (the
//! fed graphics heap, buffer objects, taken buffers, the pieces' bytes)
//! go to the copy queue (`crate::host::Host::copy_send`, `pieces_send`);
//! every submission's
//! queue goes behind its fence, and neither host queue waits for the other
//! on their account. Everything else of the layer's own that goes to the
//! card ahead of a submission's lists (the readback objects' bytes,
//! textures, the sends to copies in the card's memory, the card copies
//! between host copies) goes to [`GRAPHICS`],
//! whichever queue the lists run on: those sends are numbered and ordered
//! on one queue (`crate::shadow`'s notes on the relay, `QUEUE_ORDER` in `crate::host`),
//! and the relay's fetch of card copies' pieces is ordered among them
//! there. A submission's lists run on its own host queue with their
//! preludes (the fills on the card), the copies behind them and the compare
//! of copies in the card's memory.
//!
//! The two queues are ordered against each other by host fence waits
//! (`ID3D12CommandQueue::Wait` on the other queue's fence, at a value
//! already signalled), each placed by `crate::host::Host::order`, only
//! where something asks ([`WHY_TITLE`] to [`WHY_FETCH`]), the same way
//! round for both queues where the reason is what both lists touch:
//! - a value wait of the title's that a flight's bottom-of-pipe write
//!   meets;
//! - a title list with a wait for earlier work: behind everything sent to
//!   the other queue before it;
//! - a texture or a range of a host copy both touch, one writing it, or
//!   what the layer's copies on the card, its compare or its fills read
//!   and the other writes, or two compares;
//! - a texture a submission does not write that the layer's copy of a
//!   texture read back takes to the copy layout and back: behind a flight
//!   of the other queue that names it, and, as a flight may read it
//!   through a view picked from a heap (not tracked), behind every flight
//!   of the other queue unless the newest names it (`crate::host`
//!   `untold`);
//! - the other way round, a flight of the other queue whose copy back
//!   takes a texture to the copy layout and back, which the submission
//!   does not name and may reach through a view picked from a heap: behind
//!   the whole flight, where the title's waits put the submission behind a
//!   mark inside it (the copy back follows the flight's marks) or the
//!   flight does not write the texture (`crate::host` `bracketed`). The
//!   layout changes the title's barriers state order nothing here: they
//!   stand where they stand on the console (`crate::barriers`), and the
//!   title orders them by its fences;
//! - the layer's sends to the graphics queue: one goes behind every
//!   compute flight the card may still run (what their shaders read
//!   through views picked from a heap is not tracked); compute lists go
//!   behind every send before them (the graphics queue's fence is
//!   signalled behind a submission's sends), so a compute submission with
//!   sends of its own goes behind everything sent to the graphics queue
//!   before it;
//! - the relay's fetch of card copies' pieces (on the graphics queue,
//!   behind every compute flight sent before it): compute lists sent after
//!   it go behind it, so that it never reads a piece a later flight is
//!   writing.
//!
//! Settles and the title's fence waits order the queues on the CPU: what
//! they wait for has run.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_DIRECT,
};

/// The host queue of the title's graphics queue, of the layer's own sends,
/// presents and synchronous submissions.
pub(crate) const GRAPHICS: usize = 0;
/// The host queue of the title's compute queues.
pub(crate) const COMPUTE: usize = 1;

/// Whether host queue `queue` takes compute lists: [`COMPUTE`] with
/// `CMAC_ASYNC_COMPUTE=1` (`crate::asynccompute`). Else it is a second direct
/// queue, which takes the host lists as they are made (all direct) and every
/// resource state the layer moves textures to. With it the host lists of the
/// title's compute lists, their preludes and the lists behind them are
/// compute lists, with no move to or from a state of the graphics stages
/// (targets, depth, pixel-shader reads) on them. The waits between the
/// queues are fence waits, which a compute queue takes as they are.
pub(crate) fn compute_lists(queue: usize) -> bool {
    queue == COMPUTE && crate::asynccompute::on()
}

/// Whether the host lists of a title list of kind `kind`
/// (`D3D12_COMMAND_LIST_TYPE`: 2 compute) are compute lists. (Not with one
/// queue: `crate::asynccompute` is off then.)
pub(crate) fn compute_kind(kind: u32) -> bool {
    kind == 2 && crate::asynccompute::on()
}

/// The type of host queue [`COMPUTE`] ([`compute_lists`]).
pub(crate) fn compute_type() -> D3D12_COMMAND_LIST_TYPE {
    if compute_lists(COMPUTE) { D3D12_COMMAND_LIST_TYPE_COMPUTE } else { D3D12_COMMAND_LIST_TYPE_DIRECT }
}

/// The title's queue kind (`D3D12_COMMAND_LIST_TYPE`: 2 compute) as the
/// host queue its submissions run on.
pub(crate) fn for_kind(kind: u32) -> usize {
    if kind == 2 && !one() { COMPUTE } else { GRAPHICS }
}

/// `CMAC_ONE_QUEUE=1`: the title's compute queues' submissions run on
/// the graphics host queue too, in the order they are submitted, to tell
/// whether a fault needs the two queues.
fn parse_one_queue(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.trim() == "1")
}

fn one() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = parse_one_queue(std::env::var("CMAC_ONE_QUEUE").ok().as_deref());
        if on {
            tracing::info!("host queues: one (CMAC_ONE_QUEUE=1); the title's compute queues' submissions run on the graphics host queue");
        }
        on
    })
}

/// Whether `CMAC_ONE_QUEUE=1` puts every submission on the graphics host
/// queue (`crate::rtq` then keeps its builds there too).
pub(crate) fn one_queue() -> bool {
    one()
}

/// The other host queue.
pub(crate) const fn other(queue: usize) -> usize {
    1 - queue
}

/// A host queue's name for the log.
pub(crate) fn name(queue: usize) -> &'static str {
    if queue == COMPUTE { "compute" } else { "graphics" }
}

/// Why a host queue was told to wait for the other ([`waited`]): a value
/// wait of the title's met by a flight's bottom-of-pipe write.
pub(crate) const WHY_TITLE: usize = 0;
/// Its lists, or the layer's work in them (copies on the card, the
/// compare of copies in the card's memory, fills on the card), touch a
/// texture or a range of a host copy that a flight of the other queue
/// touches, one of the two writing it (a texture: or taking it to a copy
/// layout and back for a copy back).
pub(crate) const WHY_SHARED: usize = 1;
/// The layer's sends to the graphics queue: there, a send ahead of its
/// lists (readback objects' bytes and textures up, card copies, the
/// relay's fetch, tile mappings) touching what a compute
/// flight names; on
/// the compute queue, the lists behind the sends before them. (The copy
/// queue's are not waits for the other queue.)
pub(crate) const WHY_SEND: usize = 2;
/// A send on the graphics queue, or a texture a submission does not write
/// that the layer takes to a copy layout and back, where the layer cannot
/// tell whether a flight of the other queue
/// reads it (views picked from a heap by a computed index are not
/// tracked): behind every flight of the other queue. Or a texture a flight
/// of the other queue takes to a copy layout and back that the
/// submission may reach so: behind that flight.
pub(crate) const WHY_UNTOLD: usize = 3;
/// A title list with a wait for earlier work (its setup lists, run before
/// a list that reuses a transient page another queue released): behind
/// everything submitted before it on the other host queue.
pub(crate) const WHY_SETUP: usize = 4;
/// On the compute queue: behind the relay's fetch of card copies' pieces
/// on the graphics queue (a wait on the relay's own fence).
pub(crate) const WHY_FETCH: usize = 5;
/// The reasons counted.
const WHYS: usize = 6;

/// 2026-12-25, cut plan T7 (map M07 §5.6): the hand-offs between the host
/// queues in any build, with `CMAC_CARD_TIMES` alone (`crate::cardzones::times`;
/// nothing is counted without it), for its report ([`handoffs_report`]): per
/// host queue the title's submissions prepared for it, those sent with their
/// lists, and the waits for the other queue it was told by reason; the
/// graphics queue's waits for [`WHY_UNTOLD`] asked by the layer's sends, by
/// the send's kind; settles that waited for compute flights. The same counts
/// as the diagnostics' line ([`line`]) less what only a diagnostics build
/// works out (sent beside the other queue's work, unordered pairs, the
/// textures behind an untold wait, repeats, the bottom-of-pipe writes).
/// Counters of their own, so that a diagnostics build's line and this one do
/// not take each other's.
static HANDOFFS: [[std::sync::atomic::AtomicU64; HANDOFF_SLOTS]; 2] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; HANDOFF_SLOTS] }; 2];
/// A queue's [`HANDOFFS`]: prepared, sent, then the waits by reason.
const HANDOFF_SLOTS: usize = 2 + WHYS;
static HANDOFF_SENDS: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];
static HANDOFF_SETTLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`HANDOFFS`]'s slot `at` of host queue `queue` counted, with `CMAC_CARD_TIMES`.
#[inline]
fn handoff(queue: usize, at: usize) {
    if crate::cardzones::times() {
        HANDOFFS[queue][at].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Diagnostics, since the last report, per host queue: the title's
/// submissions prepared for it, the `ExecuteCommandLists` of their lists,
/// of them those sent with work of the other queue the card may still run
/// that the queue was not told to wait for, the waits for the other queue
/// it was told by reason.
#[cfg(feature = "diagnostics")]
static COUNTS: [[std::sync::atomic::AtomicU64; 3 + WHYS]; 2] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 3 + WHYS] }; 2];
/// Diagnostics, since the last report, per host queue: of the submissions
/// that were told to wait for [`WHY_UNTOLD`] by them, the textures
/// `crate::host`'s `untold` found in the submissions, and those its
/// `bracketed` found in the other queue's flights.
#[cfg(feature = "diagnostics")]
static UNTOLD: [[std::sync::atomic::AtomicU64; 2]; 2] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; 2];
/// Diagnostics, since the last report: the graphics queue's waits for
/// [`WHY_UNTOLD`] asked by a send of the layer's, by the send's kind (the
/// `SEND_` places).
#[cfg(feature = "diagnostics")]
static UNTOLD_SENDS: [std::sync::atomic::AtomicU64; 7] = [const { std::sync::atomic::AtomicU64::new(0) }; 7];

/// The kinds of the layer's sends to the graphics queue that go behind the
/// compute flights (`crate::host::Host::graphics_send`): the readback
/// objects' bytes, the texture events' uploads, the mip handles' copies,
/// the uploads into title texture objects, the sends to copies in the
/// card's memory with the card copies between host copies, and the tile
/// mappings of reserved buffers taken out (`crate::sparse`).
pub(crate) const SEND_READBACK: usize = 0;
pub(crate) const SEND_EVENT_TEXTURES: usize = 1;
pub(crate) const SEND_MIP_HANDLES: usize = 2;
pub(crate) const SEND_OBJECT_TEXTURES: usize = 3;
pub(crate) const SEND_COPIES: usize = 4;
pub(crate) const SEND_TILES: usize = 5;
/// The layer's passes over the picture the title presents.
pub(crate) const SEND_LAYER_PASSES: usize = 6;

/// Diagnostics, since the last report, per host queue: of its
/// submissions against the flights of the other queue the card may still
/// run that the title's waits leave unordered, the pairs where one writes
/// a texture the other touches, a range of a host copy the other touches,
/// and the pairs that both name a copy of memory the GPU owns or a buffer
/// object.
#[cfg(feature = "diagnostics")]
static UNORDERED: [[std::sync::atomic::AtomicU64; 3]; 2] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 3] }; 2];
/// Diagnostics, since the last report: settles that waited for compute
/// flights.
#[cfg(feature = "diagnostics")]
static SETTLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Diagnostics, since the last report, per host queue: title lists
/// submitted again with no reset since their last submission; of them,
/// those with a wait for earlier work; and those whose first submission
/// did work besides (not run again).
#[cfg(feature = "diagnostics")]
static REPEATS: [[std::sync::atomic::AtomicU64; 3]; 2] = [const { [const { std::sync::atomic::AtomicU64::new(0) }; 3] }; 2];

/// A title list is submitted to host queue `queue` again with no reset
/// since; whether it holds a wait for earlier work, and whether its first
/// submission did other work (diagnostics).
pub(crate) fn repeated(queue: usize, syncs: bool, worked: bool) {
    #[cfg(feature = "diagnostics")]
    for (i, on) in [true, syncs, worked].into_iter().enumerate() {
        if on {
            REPEATS[queue][i].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (queue, syncs, worked);
}

#[cfg(feature = "diagnostics")]
fn count(queue: usize, at: usize) {
    COUNTS[queue][at].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// A submission is prepared for host queue `queue` (diagnostics, and
/// [`HANDOFFS`] with `CMAC_CARD_TIMES`).
pub(crate) fn submitted(queue: usize) {
    crate::host::preludesplit::submitted(queue);
    handoff(queue, 0);
    #[cfg(feature = "diagnostics")]
    count(queue, 0);
}

/// A submission's lists went to host queue `queue`; `beside`: the other
/// queue had work the card may still run that this one was not told to
/// wait for (diagnostics; [`HANDOFFS`] with `CMAC_CARD_TIMES`, without `beside`).
pub(crate) fn sent(queue: usize, beside: bool) {
    handoff(queue, 1);
    // (p11-s1 counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::submit_splits::host_sent(queue);
    #[cfg(feature = "diagnostics")]
    {
        count(queue, 1);
        if beside {
            count(queue, 2);
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = beside;
}

/// Host queue `queue` was told to wait for the other, for `why`
/// (diagnostics).
pub(crate) fn waited(queue: usize, why: usize) {
    handoff(queue, 2 + why);
    #[cfg(feature = "diagnostics")]
    count(queue, 3 + why);
}

/// The textures `crate::host`'s `untold` and `bracketed` found for a
/// submission to host queue `queue`; `waited`: the queue was told to wait
/// for [`WHY_UNTOLD`] by them (diagnostics).
pub(crate) fn untold_textures(queue: usize, found: [u32; 2], waited: bool) {
    #[cfg(feature = "diagnostics")]
    if waited {
        for (c, n) in UNTOLD[queue].iter().zip(found) {
            c.fetch_add(u64::from(n), std::sync::atomic::Ordering::Relaxed);
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (queue, found, waited);
}

/// The graphics queue was told to wait for [`WHY_UNTOLD`] by a send of the
/// layer's of `kind` (a `SEND_` place; diagnostics).
pub(crate) fn untold_send(kind: usize) {
    if crate::cardzones::times() {
        HANDOFF_SENDS[kind].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(feature = "diagnostics")]
    UNTOLD_SENDS[kind].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// A settle waited while compute flights were in the air (diagnostics).
pub(crate) fn settled() {
    if crate::cardzones::times() {
        HANDOFF_SETTLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(feature = "diagnostics")]
    SETTLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Pairs of a submission to host queue `queue` and flights of the other
/// queue that the title's waits leave unordered: one writing a texture the
/// other touches, one writing a range of a host copy the other touches,
/// both naming a copy of memory the GPU owns or a buffer object
/// (diagnostics).
pub(crate) fn unordered(queue: usize, pairs: [u64; 3]) {
    #[cfg(feature = "diagnostics")]
    for (c, n) in UNORDERED[queue].iter().zip(pairs) {
        c.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (queue, pairs);
}

/// A window's [`HANDOFFS`] a frame: per host queue its slots, the graphics
/// queue's untold waits by the kind of send that asked, the settles.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Handoffs {
    queues: [[f64; HANDOFF_SLOTS]; 2],
    sends: [f64; 7],
    settled: f64,
}

/// The counts since the last report, a frame over `frames`, and zero again.
fn take_handoffs(frames: f64) -> Handoffs {
    use std::sync::atomic::Ordering::Relaxed;
    let per = |c: &std::sync::atomic::AtomicU64| c.swap(0, Relaxed) as f64 / frames;
    Handoffs {
        queues: HANDOFFS.each_ref().map(|q| q.each_ref().map(per)),
        sends: HANDOFF_SENDS.each_ref().map(per),
        settled: per(&HANDOFF_SETTLED),
    }
}

/// The release line of a window's hand-offs ([`handoffs_report`]).
fn handoffs_said(h: &Handoffs, frames: f64) -> String {
    let (g, k) = (&h.queues[GRAPHICS], &h.queues[COMPUTE]);
    let why = |q: &[f64; HANDOFF_SLOTS], why: usize| q[2 + why];
    let s = &h.sends;
    format!(
        "host queue hand-offs per frame (CMAC_CARD_TIMES) over {frames:.0} frames: graphics {:.1} submissions \
         prepared, {:.1} sent with their lists; {:.1} waits for compute flights (the title's value waits {:.1}, a \
         texture or range both touch {:.1}, a send touching what a flight names {:.1}, could not tell {:.1} (asked by \
         the layer's sends: {:.1} readback objects' bytes, {:.1} the texture events' uploads, {:.1} the mip handles' \
         copies, {:.1} uploads into texture objects, {:.1} sends to copies in the card's memory and card copies, {:.1} \
         tile mappings taken out, {:.1} the layer's passes over the picture), a title list's wait for earlier work \
         {:.1}); compute {:.1} prepared, {:.1} sent; {:.1} waits for the graphics queue (the title's value waits \
         {:.1}, the sends ahead of them {:.1}, a texture or range both touch {:.1}, could not tell {:.1}, a title \
         list's wait for earlier work {:.1}, the relay's fetch of card copies' pieces {:.1}); {:.1} settles with \
         compute flights in the air",
        g[0],
        g[1],
        g[2..].iter().sum::<f64>(),
        why(g, WHY_TITLE),
        why(g, WHY_SHARED),
        why(g, WHY_SEND),
        why(g, WHY_UNTOLD),
        s[SEND_READBACK],
        s[SEND_EVENT_TEXTURES],
        s[SEND_MIP_HANDLES],
        s[SEND_OBJECT_TEXTURES],
        s[SEND_COPIES],
        s[SEND_TILES],
        s[SEND_LAYER_PASSES],
        why(g, WHY_SETUP),
        k[0],
        k[1],
        k[2..].iter().sum::<f64>(),
        why(k, WHY_TITLE),
        why(k, WHY_SEND),
        why(k, WHY_SHARED),
        why(k, WHY_UNTOLD),
        why(k, WHY_SETUP),
        why(k, WHY_FETCH),
        h.settled,
    )
}

/// The black box's `queue_handoffs` (959) of a window, each ×10 a frame,
/// four to a word (`pack_u16x4`, saturating): graphics prepared, graphics
/// sent, compute prepared, compute sent; the graphics queue's waits for the
/// title's value waits, a texture or range both touch, a send, could not
/// tell; the compute queue's the same; the graphics queue's and the compute
/// queue's for a title list's wait for earlier work, the compute queue's for
/// the relay's fetch, the settles with compute flights in the air.
fn handoffs_payload(h: &Handoffs) -> [u64; 4] {
    use mudskipper_blackbox::payload::pack_u16x4;
    let x10 = |v: f64| (v * 10.0).round().max(0.0) as u64;
    let (g, k) = (&h.queues[GRAPHICS], &h.queues[COMPUTE]);
    let waits = |q: &[f64; HANDOFF_SLOTS]| {
        pack_u16x4(x10(q[2 + WHY_TITLE]), x10(q[2 + WHY_SHARED]), x10(q[2 + WHY_SEND]), x10(q[2 + WHY_UNTOLD]))
    };
    [
        pack_u16x4(x10(g[0]), x10(g[1]), x10(k[0]), x10(k[1])),
        waits(g),
        waits(k),
        pack_u16x4(x10(g[2 + WHY_SETUP]), x10(k[2 + WHY_SETUP]), x10(k[2 + WHY_FETCH]), x10(h.settled)),
    ]
}

/// With `CMAC_CARD_TIMES`, at its report over `frames` frames
/// (`crate::cardzones`; 2026-12-25, cut plan T7): the hand-offs between the
/// host queues since the last, as a line at info and the black box's
/// `queue_handoffs` (959). Nothing without the switch.
pub(crate) fn handoffs_report(frames: f64) {
    if !crate::cardzones::times() || frames < 1.0 {
        return;
    }
    let h = take_handoffs(frames);
    tracing::info!("{}", handoffs_said(&h, frames));
    if mudskipper_blackbox::running() {
        crate::blackbox::note_queue_handoffs(handoffs_payload(&h), frames as u64);
    }
}

/// Kinds of the title's bottom-of-pipe writes ([`write`]): a value of 32
/// or 64 bits, the GPU clock, the system clock.
pub(crate) const WRITE_VALUE32: usize = 0;
pub(crate) const WRITE_VALUE64: usize = 1;
pub(crate) const WRITE_GPU_CLOCK: usize = 2;
pub(crate) const WRITE_SYSTEM_CLOCK: usize = 3;
/// What became of a value write ([`write`]): at memory a value wait has
/// named; of those, the host list ended at it, the write joined to the
/// host list before (nothing recorded between), left to its flight's end
/// for want of a host list.
pub(crate) const WRITE_WAITED: usize = 4;
pub(crate) const WRITE_ENDED: usize = 5;
pub(crate) const WRITE_JOINED: usize = 6;
pub(crate) const WRITE_NO_LIST: usize = 7;

/// Diagnostics, since the last report: the title's bottom-of-pipe writes by
/// kind and what became of them (the `WRITE_` places); per host queue, the
/// groups its submissions were sent in beyond one each (each an
/// `ExecuteCommandLists` and a fence signal: a list ending at a value
/// write); waits for memory values met by a flight's write at a mark
/// before the flight's end, and at its end.
#[cfg(feature = "diagnostics")]
static WRITES: [std::sync::atomic::AtomicU64; 12] = [const { std::sync::atomic::AtomicU64::new(0) }; 12];

/// A bottom-of-pipe write of the title's, or what became of one (a
/// `WRITE_` place; diagnostics).
pub(crate) fn write(what: usize) {
    #[cfg(feature = "diagnostics")]
    WRITES[what].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = what;
}

/// A submission to host queue `queue` was sent in one more group
/// (diagnostics).
pub(crate) fn marked(queue: usize) {
    // (p11-s1 counter: AMD with `CMAC_AMD_W0_COUNTERS` only, else nothing.)
    crate::amd_speed::submission::submit_splits::marked(queue);
    #[cfg(feature = "diagnostics")]
    WRITES[8 + queue].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = queue;
}

/// A wait for a memory value was met by the write of a flight in the air;
/// `early`: from a mark before the flight's end (diagnostics).
pub(crate) fn met_at(early: bool) {
    #[cfg(feature = "diagnostics")]
    WRITES[if early { 10 } else { 11 }].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "diagnostics"))]
    let _ = early;
}

/// The diagnostics report's line of the bottom-of-pipe writes, per frame.
#[cfg(feature = "diagnostics")]
fn writes_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    let w = WRITES.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
    tracing::debug!(
        "  bottom-of-pipe writes of the title per frame: values of 32 bits {:.1}, of 64 bits {:.1}, the GPU clock \
         {:.1}, the system clock {:.1}; of the values, {:.1} at memory a value wait has named: their host list \
         ended there {:.1}, joined to the host list before with nothing between {:.1}, left to their flight's end \
         for want of a host list {:.1}; groups the submissions were sent in beyond one each (an \
         ExecuteCommandLists and a fence signal each): graphics {:.1}, compute {:.1}; waits for memory values met \
         by a flight's write: from a mark before the flight's end {:.1}, from its end {:.1}",
        w[WRITE_VALUE32],
        w[WRITE_VALUE64],
        w[WRITE_GPU_CLOCK],
        w[WRITE_SYSTEM_CLOCK],
        w[WRITE_WAITED],
        w[WRITE_ENDED],
        w[WRITE_JOINED],
        w[WRITE_NO_LIST],
        w[8 + GRAPHICS],
        w[8 + COMPUTE],
        w[10],
        w[11],
    );
}

/// The diagnostics report's line, per frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn line(frames: f64) {
    writes_line(frames);
    use std::sync::atomic::Ordering::Relaxed;
    let c = COUNTS.each_ref().map(|q| q.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames));
    let u = UNORDERED.each_ref().map(|q| q.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames));
    let settled = SETTLED.swap(0, Relaxed) as f64 / frames;
    let r = REPEATS.each_ref().map(|q| q.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames));
    let (g, k) = (&c[GRAPHICS], &c[COMPUTE]);
    let why = |q: &[f64; 3 + WHYS], why: usize| q[3 + why];
    let t = UNTOLD.each_ref().map(|q| q.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames));
    let sends = UNTOLD_SENDS.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
    let untold = |q: usize| {
        format!(
            "{:.1} textures of the submissions told to wait by theirs, taken to a copy layout for a copy back and not \
             written, {:.1} of the flights they were told to wait for, taken to a copy layout for a copy back behind \
             the flight and not named by the submission",
            t[q][0], t[q][1]
        )
    };
    let (untold_g, untold_k) = (untold(GRAPHICS), untold(COMPUTE));
    tracing::debug!(
        "  host queues per frame: graphics {:.1} submissions prepared, {:.1} sent with their lists, {:.1} of them \
         with compute work on the card they were not told to wait for; {:.1} waits for compute flights (the title's \
         value waits {:.1}, a texture or range both touch {:.1}, a send touching what a flight names {:.1}, could \
         not tell {:.1} ({untold_g}; of the waits, asked by the layer's sends: {:.1} readback objects' bytes, {:.1} \
         the texture events' uploads, {:.1} the mip handles' copies, {:.1} uploads into texture objects, {:.1} sends \
         to copies in the card's memory and card copies, {:.1} tile mappings taken out), a title list's wait for \
         earlier work {:.1}); {settled:.1} settles with compute flights in the air; compute {:.1} prepared, {:.1} \
         sent, {:.1} of them with graphics work on the card they were not told to wait for; {:.1} waits for the \
         graphics queue, each by what asked the furthest (the title's value waits {:.1}, the sends ahead of them \
         {:.1}, a texture or range both touch {:.1}, could not tell {:.1} ({untold_k}), a title list's wait for earlier work {:.1}, the relay's fetch of card \
         copies' pieces {:.1}); title lists submitted again with no reset since: graphics {:.1} ({:.1} with a wait \
         for earlier work, {:.1} whose first submission did other work, not run again), compute {:.1} ({:.1}, \
         {:.1}); pairs the title's waits leave unordered, one writing what the other touches (0 if the title's \
         fences order all it shares between its queues; the layer orders those it sees): a graphics submission \
         against compute flights {:.1} by textures, {:.1} by ranges of host copies, a compute submission against \
         graphics flights {:.1}, {:.1}; such pairs that both name a copy of memory the GPU owns or a buffer object \
         (reads and writes not told apart; the layer does nothing to those in a list and leaves them to the \
         title's fences): {:.1}, {:.1}",
        g[0],
        g[1],
        g[2],
        g[3..].iter().sum::<f64>(),
        why(g, WHY_TITLE),
        why(g, WHY_SHARED),
        why(g, WHY_SEND),
        why(g, WHY_UNTOLD),
        sends[SEND_READBACK],
        sends[SEND_EVENT_TEXTURES],
        sends[SEND_MIP_HANDLES],
        sends[SEND_OBJECT_TEXTURES],
        sends[SEND_COPIES],
        sends[SEND_TILES],
        why(g, WHY_SETUP),
        k[0],
        k[1],
        k[2],
        k[3..].iter().sum::<f64>(),
        why(k, WHY_TITLE),
        why(k, WHY_SEND),
        why(k, WHY_SHARED),
        why(k, WHY_UNTOLD),
        why(k, WHY_SETUP),
        why(k, WHY_FETCH),
        r[GRAPHICS][0],
        r[GRAPHICS][1],
        r[GRAPHICS][2],
        r[COMPUTE][0],
        r[COMPUTE][1],
        r[COMPUTE][2],
        u[GRAPHICS][0],
        u[GRAPHICS][1],
        u[COMPUTE][0],
        u[COMPUTE][1],
        u[GRAPHICS][2],
        u[COMPUTE][2],
    );
}

#[cfg(test)]
mod tests {
    use super::parse_one_queue;
    use super::{
        COMPUTE, GRAPHICS, HANDOFF_SLOTS, Handoffs, SEND_COPIES, SEND_LAYER_PASSES, WHY_FETCH, WHY_SEND, WHY_SETUP,
        WHY_SHARED, WHY_TITLE, WHY_UNTOLD, handoffs_payload, handoffs_said,
    };

    /// Cut plan T7 (2026-12-25): a window's hand-offs as the release line and the black
    /// box's words, each where its reason says.
    #[test]
    fn handoffs_go_to_their_reasons_in_the_line_and_the_black_box() {
        let mut h = Handoffs::default();
        let mut g = [0.0; HANDOFF_SLOTS];
        (g[0], g[1]) = (10.0, 9.5);
        (g[2 + WHY_TITLE], g[2 + WHY_SHARED], g[2 + WHY_SEND], g[2 + WHY_UNTOLD], g[2 + WHY_SETUP]) =
            (1.0, 2.0, 3.0, 4.0, 0.5);
        let mut k = [0.0; HANDOFF_SLOTS];
        (k[0], k[1]) = (6.0, 6.0);
        (k[2 + WHY_TITLE], k[2 + WHY_SEND], k[2 + WHY_FETCH], k[2 + WHY_SETUP]) = (0.2, 7.0, 0.3, 0.1);
        h.queues[GRAPHICS] = g;
        h.queues[COMPUTE] = k;
        (h.sends[SEND_COPIES], h.sends[SEND_LAYER_PASSES]) = (2.5, 1.5);
        h.settled = 0.4;
        let line = handoffs_said(&h, 300.0);
        assert!(line.starts_with("host queue hand-offs per frame (CMAC_CARD_TIMES) over 300 frames: graphics 10.0 submissions prepared, 9.5 sent"), "{line}");
        assert!(line.contains("; 10.5 waits for compute flights (the title's value waits 1.0, a texture or range both touch 2.0, a send touching what a flight names 3.0, could not tell 4.0 ("), "{line}");
        assert!(line.contains("2.5 sends to copies in the card's memory and card copies, 0.0 tile mappings taken out, 1.5 the layer's passes over the picture), a title list's wait for earlier work 0.5)"), "{line}");
        assert!(line.contains("compute 6.0 prepared, 6.0 sent; 7.6 waits for the graphics queue (the title's value waits 0.2, the sends ahead of them 7.0, a texture or range both touch 0.0, could not tell 0.0, a title list's wait for earlier work 0.1, the relay's fetch of card copies' pieces 0.3); 0.4 settles"), "{line}");
        use mudskipper_blackbox::payload::unpack_u16x4;
        let p = handoffs_payload(&h);
        assert_eq!(unpack_u16x4(p[0]), [100, 95, 60, 60]);
        assert_eq!(unpack_u16x4(p[1]), [10, 20, 30, 40]);
        assert_eq!(unpack_u16x4(p[2]), [2, 0, 70, 0]);
        assert_eq!(unpack_u16x4(p[3]), [5, 1, 3, 4]);
        // Saturating, never wrapping into the next field.
        h.queues[GRAPHICS][0] = 1e6;
        assert_eq!(unpack_u16x4(handoffs_payload(&h)[0]), [0xFFFF, 95, 60, 60]);
    }

    #[test]
    fn one_queue_flag_trims_environment_whitespace() {
        assert!(parse_one_queue(Some("1")));
        assert!(parse_one_queue(Some(" 1 \r\n")));
        assert!(!parse_one_queue(None));
        assert!(!parse_one_queue(Some("0 ")));
        assert!(!parse_one_queue(Some("true")));
    }
}
