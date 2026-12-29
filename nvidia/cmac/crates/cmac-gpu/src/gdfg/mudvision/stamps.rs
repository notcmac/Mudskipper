//! Per-frame phase timestamps, M0 (interfaces §1.5, L03).
//!
//! The card timer (`crate::cardzones`) only sums per window; this keeps eight timestamps of each of the
//! title's frames ([`Mark`]) in a query heap of our own (8 marks × [`FRAMES`] frames), so the spread of
//! the time at which N+1's G-buffer (and with it its motion) is done can be read frame by frame.
//!
//! - The marks are taken where a thin list is translated, at the phase edges [`mark_of`] names
//!   (`phase::edge` calls [`write`]), and at the close of every recording for the phase it ended in
//!   (`phase::closed`: an edge into no phase), so a phase that ends with its list (parallel worker lists)
//!   is stamped too. Every "out of" mark keeps the stamp the card runs last; Start keeps the earliest the
//!   card runs of up to [`STARTS`] candidates (each recording that begins the frame writes one). [`Mark::End`] is the layer's own: the first query of the list
//!   [`at_present`] sends behind the frame's lists on the graphics queue, which then resolves the frame's
//!   queries into a mapped read-back buffer. Nothing waits for them: a frame is read once our fence says the
//!   resolve has run, some frames later.
//! - Every 5 s, event 1003 per mark (aux = mark, p = p5/p50/p95/p99 µs from [`Mark::Start`]).
//! - On only with `CMAC_AMD_MUDVISION_STAMPS` or the master (`switches::wants_phases`), AMD only. Off:
//!   nothing is made, written or sent.
//!
//! Every query of the heap is ended once when it is made, so a resolve never reads a query that was never
//! issued. A mark the CPU did not write this frame, or whose value is not after the frame's start, or more
//! than [`LONGEST_US`] after it (a list that ran late, or not before our resolve, still holding a value of
//! 64 frames ago), is left out.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Start = 0,
    GbufEnd = 1,
    CascadesEnd = 2,
    LightingEnd = 3,
    SceneEnd = 4,
    FsrEnd = 5,
    HudEnd = 6,
    End = 7,
}

/// Marks a frame.
const MARKS: usize = 8;
/// Start candidates a frame: the earliest the card ran is its Start; candidates past these are not taken.
const STARTS: usize = 8;
/// Queries a frame: the marks (Start's own unused: it is chosen from the candidates), then the candidates.
const PER_FRAME: usize = MARKS + STARTS;
/// Frames in the ring.
const FRAMES: usize = 64;
/// Queries in the heap.
const QUERIES: u32 = (PER_FRAME * FRAMES) as u32;
/// Resolve lists in flight at once; a frame that finds none free is not read.
const RESOLVES: usize = 8;
/// A mark further than this from its frame's start is not of this frame.
const LONGEST_US: u64 = 250_000;
/// How often 1003 is emitted.
const WINDOW: Duration = Duration::from_secs(5);
/// Samples a mark keeps in one window (the rest of the window is not counted).
const WINDOW_CAP: usize = 4096;

/// The phase numbers of the edges (`phase.rs`'s constants, kept here so this mapping stands alone).
const BEGIN: u8 = 62;
const DEPTH_PREPASS: u8 = 65;
const GBUFFER_LAST: u8 = 82;
const CASCADES: [u8; 4] = [23, 24, 25, 26];
const LIGHTING: u8 = 1;
const SCENE_WATER: u8 = 11;
const HUD: u8 = 30;

/// The query of `mark` of the frame in ring slot `slot`.
fn query(slot: usize, mark: Mark) -> u32 {
    (slot * PER_FRAME + mark as usize) as u32
}

/// The query of Start candidate `k` (< [`STARTS`]) of the frame in ring slot `slot`.
fn start_query(slot: usize, k: usize) -> u32 {
    (slot * PER_FRAME + MARKS + k) as u32
}

/// The frame's Start: the earliest of the `candidates` the card ran this frame, that is at or before the
/// frame's End and not more than [`LONGEST_US`] before it (a candidate written but not run before the
/// resolve still holds an older frame's value); 0 when none. Pure.
fn earliest_start(candidates: &[u64], end: u64, hz: u64) -> u64 {
    if hz == 0 || end == 0 {
        return 0;
    }
    let longest = u128::from(LONGEST_US) * u128::from(hz) / 1_000_000;
    candidates.iter().copied().filter(|&c| c != 0 && c <= end && u128::from(end - c) <= longest).min().unwrap_or(0)
}

/// Whether the stamps run: STAMPS, or the master (which reads [`last_gbuf_end_us`]).
fn active() -> bool {
    super::switches::wants_phases()
}

/// The frame now being recorded (the title's presents counted by [`at_present`]).
static RECORDING: AtomicU64 = AtomicU64::new(0);
/// Per ring slot: the marks the CPU wrote for the frame now in it.
static WRITTEN: [AtomicU8; FRAMES] = [const { AtomicU8::new(0) }; FRAMES];
/// Per ring slot: the Start candidates handed out for the frame now in it (may pass [`STARTS`]).
static STARTED: [AtomicU32; FRAMES] = [const { AtomicU32::new(0) }; FRAMES];
/// Start candidates not taken (more than [`STARTS`] in a frame), for the 5 s debug line.
static STARTS_DROPPED: AtomicU64 = AtomicU64::new(0);
/// The query heap, once made by [`at_present`]. (Its own lock: [`write`] runs on translating threads, and
/// never under [`READER`], whose holder sends a list and so may translate.)
static HEAP: Mutex<Option<ID3D12QueryHeap>> = Mutex::new(None);
static READER: Mutex<Option<Reader>> = Mutex::new(None);
/// The heap could not be made: no stamps in this run.
static FAILED: AtomicU8 = AtomicU8::new(0);
/// The latest read frame's GbufEnd − Start, µs; `u32::MAX` when none.
static LAST_GBUF_END_US: AtomicU32 = AtomicU32::new(u32::MAX);
/// The latest read frame's End on the graphics queue's clock (ticks), and that frame's number; 0 when none.
static LAST_END_TICKS: AtomicU64 = AtomicU64::new(0);
static LAST_END_FRAME: AtomicU64 = AtomicU64::new(0);
/// GbufEnd stamps read but not yet handed to the queue start probe (graphics queue ticks), only while
/// `CMAC_AMD_MUDVISION_PROBE` is on; at most [`GBUF_ENDS_KEPT`].
static GBUF_ENDS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
const GBUF_ENDS_KEPT: usize = 16;

/// A timestamp query of `mark` for the frame now being recorded, written into `list` (a ring of
/// 8 marks × 64 frames, our own query heap, resolved at the frame's present).
///
/// [`Mark::Start`] takes one of the frame's [`STARTS`] candidates (the earliest the card runs is kept, not the
/// first the CPU translates); every other mark the last one the card runs (a phase that spans several lists
/// ends with the last). Copy lists take none (their queue's timestamps are another heap kind). Nothing before
/// the heap is made, or with the stamps off.
pub(crate) fn write(list: &ID3D12GraphicsCommandList, mark: Mark) {
    if !active() {
        return;
    }
    let frame = RECORDING.load(Relaxed);
    let slot = (frame % FRAMES as u64) as usize;
    let bit = 1u8 << mark as u8;
    // SAFETY: a plain query of a live list.
    let kind = unsafe { list.GetType() };
    if kind != D3D12_COMMAND_LIST_TYPE_DIRECT && kind != D3D12_COMMAND_LIST_TYPE_COMPUTE {
        return;
    }
    let heap = HEAP.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(heap) = heap.as_ref() else { return };
    let at = if mark == Mark::Start {
        let k = STARTED[slot].fetch_add(1, Relaxed) as usize;
        if k >= STARTS {
            STARTS_DROPPED.fetch_add(1, Relaxed);
            return;
        }
        start_query(slot, k)
    } else {
        query(slot, mark)
    };
    WRITTEN[slot].fetch_or(bit, Relaxed);
    // SAFETY: an open list being translated; the index is inside our heap.
    unsafe { list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
}

/// Called by phase::edge: which mark, if any, the edge is.
///
/// - Start: into 62 (begin of the frame's draws), or into 65 (depth prepass) when not from 62 or the G-buffer.
/// - GbufEnd: out of the G-buffer (65-82) into a phase outside it (or none: the list's close). 82 → 79 is not
///   its end; the stamp the card runs last is kept, so with parallel lists it is the G-buffer's real end. CascadesEnd: out of the cascades 23-26. LightingEnd: out of 1.
///   SceneEnd: out of 11 (scene, water).
/// - FsrEnd: into 30 (HUD): post effects and the upscaler are done.
/// - HudEnd: out of 30, except into the next frame's 62 (that edge is the next frame's Start).
/// - End is never an edge: [`at_present`] takes it.
pub(crate) fn mark_of(from: Option<u8>, to: Option<u8>) -> Option<Mark> {
    if from == to {
        return None;
    }
    let out_of = |p: u8| from == Some(p);
    let into = |p: u8| to == Some(p);
    let cascade = |p: Option<u8>| p.is_some_and(|p| CASCADES.contains(&p));
    let gbuffer = |p: Option<u8>| p.is_some_and(|p| (DEPTH_PREPASS..=GBUFFER_LAST).contains(&p));
    if into(BEGIN) || (into(DEPTH_PREPASS) && !out_of(BEGIN) && !gbuffer(from)) {
        Some(Mark::Start)
    } else if gbuffer(from) && !gbuffer(to) {
        Some(Mark::GbufEnd)
    } else if cascade(from) && !cascade(to) {
        Some(Mark::CascadesEnd)
    } else if out_of(LIGHTING) {
        Some(Mark::LightingEnd)
    } else if out_of(SCENE_WATER) {
        Some(Mark::SceneEnd)
    } else if into(HUD) {
        Some(Mark::FsrEnd)
    } else if out_of(HUD) {
        Some(Mark::HudEnd)
    } else {
        None
    }
}

/// The offsets of a frame's marks from its Start, µs, from the resolved `ticks` and the CPU's `written`
/// bits (Start and End always count as written by the caller where they were). None where a mark was not
/// written, or is not inside `(0, LONGEST_US]` after Start; all None without a Start. Pure.
fn offsets(ticks: &[u64; MARKS], written: u8, hz: u64) -> [Option<u32>; MARKS] {
    let mut out = [None; MARKS];
    if written & 1 == 0 || hz == 0 || ticks[0] == 0 {
        return out;
    }
    out[0] = Some(0);
    for m in 1..MARKS {
        if written & (1 << m) == 0 || ticks[m] <= ticks[0] {
            continue;
        }
        let us = u128::from(ticks[m] - ticks[0]) * 1_000_000 / u128::from(hz);
        if us <= u128::from(LONGEST_US) {
            out[m] = Some(us as u32);
        }
    }
    out
}

/// A window's samples per mark.
#[derive(Default)]
struct Window {
    samples: [Vec<u32>; MARKS],
    frames: u64,
    untimed: u64,
}

impl Window {
    fn add(&mut self, offs: &[Option<u32>; MARKS]) {
        if offs[0].is_none() {
            self.untimed += 1;
            return;
        }
        self.frames += 1;
        for (m, o) in offs.iter().enumerate() {
            if let Some(us) = *o
                && self.samples[m].len() < WINDOW_CAP
            {
                self.samples[m].push(us);
            }
        }
    }

    /// Each mark after Start that has samples: (mark, p5/p50/p95/p99). Empties the window.
    fn take(&mut self) -> Vec<(u16, [u32; 4])> {
        let out = self
            .samples
            .iter_mut()
            .enumerate()
            .skip(1)
            .filter(|(_, s)| !s.is_empty())
            .map(|(m, s)| (m as u16, super::events::percentiles(s)))
            .collect();
        *self = Self::default();
        out
    }
}

/// A frame whose resolve is on its way.
struct Landing {
    frame: u64,
    slot: usize,
    written: u8,
    /// Start candidates written (at most [`STARTS`]).
    starts: usize,
    fence: u64,
}

/// What [`at_present`] keeps: the read-back buffer, the resolve lists, our fence.
struct Reader {
    back: ID3D12Resource,
    mapped: *const u64,
    fence: ID3D12Fence,
    signalled: u64,
    hz: u64,
    resolves: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>,
    next: usize,
    landing: VecDeque<Landing>,
    window: Window,
    since: Instant,
}

// SAFETY: `mapped` points into `back`'s persistent mapping, which lives as long as the reader; the reader
// is only used under `READER`'s lock.
unsafe impl Send for Reader {}

impl Reader {
    /// Makes the heap (published in [`HEAP`]), the read-back buffer, the lists and the fence; sends one list
    /// that ends every query once.
    fn new(host: &crate::host::Host) -> windows::core::Result<(Self, ID3D12QueryHeap)> {
        let device = &host.device;
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let none = windows::core::Error::empty;
        let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(QUERIES) * 8,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let (mut heap, mut back) = (None::<ID3D12QueryHeap>, None::<ID3D12Resource>);
        let mut mapped = std::ptr::null_mut();
        // SAFETY: objects of our device, described above; the mapping lives as long as the buffer, which the
        // reader keeps.
        unsafe {
            let queries = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: QUERIES, NodeMask: 0 };
            device.CreateQueryHeap(&queries, &mut heap)?;
            let heap = heap.ok_or_else(none)?;
            device.CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)?;
            let back = back.ok_or_else(none)?;
            back.Map(0, None, Some(&mut mapped))?;
            crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, &back);
            let resolves = (0..RESOLVES)
                .map(|_| {
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
                    let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list, 0))
                })
                .collect::<windows::core::Result<Vec<_>>>()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            // Every query issued once, so no resolve reads one that never was.
            let (allocator, list, _) = &resolves[0];
            allocator.Reset()?;
            list.Reset(allocator, None)?;
            for at in 0..QUERIES {
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, at);
            }
            list.Close()?;
            host.run_own(list, &fence, 1)?;
            let mut reader = Self {
                back,
                mapped: mapped.cast_const().cast(),
                fence,
                signalled: 1,
                hz: host.graphics_timestamp_frequency().ok_or_else(none)?,
                resolves,
                next: 1,
                landing: VecDeque::new(),
                window: Window::default(),
                since: Instant::now(),
            };
            reader.resolves[0].2 = 1;
            Ok((reader, heap))
        }
    }

    /// Records frame `frame`'s End and resolve into a free list; None where none is free.
    fn record(&mut self, heap: &ID3D12QueryHeap, slot: usize) -> Option<(usize, ID3D12GraphicsCommandList)> {
        // SAFETY: our fence.
        let done = unsafe { self.fence.GetCompletedValue() };
        let at = self.next;
        let (allocator, list, used) = &self.resolves[at];
        if *used > done {
            return None;
        }
        // SAFETY: the card is done with this list (its fence value passed); the indices are the slot's.
        unsafe {
            allocator.Reset().ok()?;
            list.Reset(allocator, None).ok()?;
            list.EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, query(slot, Mark::End));
            let first = query(slot, Mark::Start);
            list.ResolveQueryData(heap, D3D12_QUERY_TYPE_TIMESTAMP, first, PER_FRAME as u32, &self.back, u64::from(first) * 8);
            list.Close().ok()?;
        }
        self.next = (at + 1) % RESOLVES;
        Some((at, list.clone()))
    }

    /// Reads every frame whose resolve has run, oldest first, into the window.
    fn read(&mut self) {
        // SAFETY: our fence.
        let done = unsafe { self.fence.GetCompletedValue() };
        while self.landing.front().is_some_and(|l| l.fence <= done) {
            let Some(l) = self.landing.pop_front() else { break };
            let mut all = [0u64; PER_FRAME];
            for (m, t) in all.iter_mut().enumerate() {
                // SAFETY: inside the mapping; the card has written the slot's values.
                *t = unsafe { self.mapped.add(l.slot * PER_FRAME + m).read_volatile() };
            }
            let mut ticks = [0u64; MARKS];
            ticks.copy_from_slice(&all[..MARKS]);
            ticks[Mark::Start as usize] = earliest_start(&all[MARKS..MARKS + l.starts], ticks[Mark::End as usize], self.hz);
            let offs = offsets(&ticks, l.written, self.hz);
            if let Some(g) = offs[Mark::GbufEnd as usize] {
                LAST_GBUF_END_US.store(g, Relaxed);
                if super::probe::runs() {
                    let mut ends = GBUF_ENDS.lock().unwrap_or_else(PoisonError::into_inner);
                    if ends.len() == GBUF_ENDS_KEPT {
                        ends.remove(0);
                    }
                    ends.push(ticks[Mark::GbufEnd as usize]);
                }
            }
            if offs[0].is_some() && offs[Mark::End as usize].is_some() {
                LAST_END_TICKS.store(ticks[Mark::End as usize], Relaxed);
                LAST_END_FRAME.store(l.frame, Relaxed);
            }
            self.window.add(&offs);
        }
    }

    fn emit_if_due(&mut self) {
        if self.since.elapsed() < WINDOW {
            return;
        }
        self.since = Instant::now();
        let (frames, untimed) = (self.window.frames, self.window.untimed);
        for (mark, p) in self.window.take() {
            super::events::emit(super::events::STAMPS, mark, p.map(u64::from));
        }
        let dropped = STARTS_DROPPED.swap(0, Relaxed);
        tracing::debug!("mud-vision stamps: {frames} frames timed, {untimed} not, {dropped} start candidates past {STARTS}");
    }
}

/// At each title present (dlssfg hook): resolve the oldest complete frame, add its 8 offsets (µs from Start)
/// to the window; every 5 s emit 1003 per mark (aux = mark, p = p5/p50/p95/p99 µs).
///
/// The frame just presented gets its End and its resolve in one list of ours on the graphics queue, behind
/// its lists; frames whose resolve has run are read. The first call makes the heap (that frame is not timed).
pub(crate) fn at_present(host: &crate::host::Host) {
    if !active() || FAILED.load(Relaxed) != 0 {
        return;
    }
    let frame = RECORDING.load(Relaxed);
    let slot = (frame % FRAMES as u64) as usize;
    let mut reader = READER.lock().unwrap_or_else(PoisonError::into_inner);
    if reader.is_none() {
        match Reader::new(host) {
            Ok((made, heap)) => {
                *reader = Some(made);
                *HEAP.lock().unwrap_or_else(PoisonError::into_inner) = Some(heap);
            }
            Err(e) => {
                FAILED.store(1, Relaxed);
                tracing::warn!("mud-vision stamps: no query heap ({e}); no stamps in this run");
                return;
            }
        }
        next_frame(frame);
        return;
    }
    let Some(r) = reader.as_mut() else { return };
    let heap = HEAP.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let written = WRITTEN[slot].load(Relaxed) | (1 << Mark::End as u8);
    let starts = (STARTED[slot].load(Relaxed) as usize).min(STARTS);
    if let Some(heap) = heap
        && written & 1 != 0
        && r.landing.len() < FRAMES - RESOLVES
        && let Some((at, list)) = r.record(&heap, slot)
    {
        let value = r.signalled + 1;
        if host.run_own(&list, &r.fence, value).is_ok() {
            r.signalled = value;
            r.resolves[at].2 = value;
            r.landing.push_back(Landing { frame, slot, written, starts, fence: value });
        }
    }
    r.read();
    r.emit_if_due();
    drop(reader);
    next_frame(frame);
}

/// The frame after `frame` is now recorded: its slot starts with no marks.
fn next_frame(frame: u64) {
    let next = frame + 1;
    let slot = (next % FRAMES as u64) as usize;
    WRITTEN[slot].store(0, Relaxed);
    STARTED[slot].store(0, Relaxed);
    RECORDING.store(next, Relaxed);
}

/// The latest complete frame's GbufEnd − Start in µs (clock.rs and camera.rs read it).
pub(crate) fn last_gbuf_end_us() -> Option<u32> {
    let us = LAST_GBUF_END_US.load(Relaxed);
    (us != u32::MAX).then_some(us)
}

/// The frame [`at_present`] counts as being recorded now (the one after the last title present it saw).
pub(crate) fn recording() -> u64 {
    RECORDING.load(Relaxed)
}

/// The GbufEnd stamps read since the last call (graphics queue ticks), for the queue start probe's pairing
/// (`probe::gbuf_end_seen`). Empty unless `CMAC_AMD_MUDVISION_PROBE` is on.
pub(crate) fn take_gbuf_ends() -> Vec<u64> {
    std::mem::take(&mut *GBUF_ENDS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The latest read frame's End on the graphics queue's timestamp clock (ticks), with that frame's number
/// as [`at_present`] counts them (L03 interface note: for camera.rs's lead).
pub(crate) fn last_end() -> Option<(u64, u64)> {
    let ticks = LAST_END_TICKS.load(Relaxed);
    (ticks != 0).then(|| (LAST_END_FRAME.load(Relaxed), ticks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_of_the_phase_edges() {
        let e = |f: u8, t: u8| mark_of(Some(f), Some(t));
        assert_eq!(e(30, 62), Some(Mark::Start));
        assert_eq!(mark_of(None, Some(62)), Some(Mark::Start));
        assert_eq!(e(83, 65), Some(Mark::Start));
        assert_eq!(e(62, 65), None, "62 then 65: Start was 62");
        assert_eq!(e(82, 26), Some(Mark::GbufEnd));
        assert_eq!(e(82, 79), None, "82 back into the G-buffer: not its end");
        assert_eq!(e(79, 1), Some(Mark::GbufEnd), "out of the G-buffer from any of its phases");
        assert_eq!(mark_of(Some(79), None), Some(Mark::GbufEnd), "a list's close inside the G-buffer");
        assert_eq!(e(82, 65), None, "82 then the prepass: neither Start nor the end");
        assert_eq!(mark_of(Some(82), None), Some(Mark::GbufEnd));
        assert_eq!(e(81, 82), None);
        assert_eq!(e(26, 42), Some(Mark::CascadesEnd));
        assert_eq!(e(23, 24), None, "between cascades");
        assert_eq!(e(1, 11), Some(Mark::LightingEnd));
        assert_eq!(e(11, 13), Some(Mark::SceneEnd));
        assert_eq!(e(15, 30), Some(Mark::FsrEnd));
        assert_eq!(e(30, 2), Some(Mark::HudEnd));
        assert_eq!(mark_of(Some(30), None), Some(Mark::HudEnd));
        assert_eq!(e(67, 69), None);
        assert_eq!(e(82, 82), None);
        assert_eq!(mark_of(None, None), None);
    }

    #[test]
    fn query_indices_fill_the_heap() {
        assert_eq!(query(0, Mark::Start), 0);
        assert_eq!(query(0, Mark::End), 7);
        assert_eq!(start_query(0, 0), 8);
        assert_eq!(start_query(0, STARTS - 1), (PER_FRAME - 1) as u32);
        assert_eq!(query(1, Mark::Start), PER_FRAME as u32);
        assert_eq!(start_query(FRAMES - 1, STARTS - 1), QUERIES - 1);
    }

    #[test]
    fn start_is_the_earliest_candidate_the_card_ran() {
        let hz = 1_000_000;
        // Translated in the order 500, 300, 900; the card ran 300 first.
        assert_eq!(earliest_start(&[500, 300, 900], 20_000, hz), 300);
        // A candidate not run before the resolve (a value of 64 frames ago, or never written: 0) is passed over.
        let end = 1_000_000;
        assert_eq!(earliest_start(&[end - 500, 0, end - LONGEST_US - 1], end, hz), end - 500);
        // After the frame's End: not this frame.
        assert_eq!(earliest_start(&[30_000, 700], 20_000, hz), 700);
        // At LONGEST_US before End: kept.
        assert_eq!(earliest_start(&[1_000], 1_000 + LONGEST_US, hz), 1_000);
        // None, no End, or no clock: 0.
        assert_eq!(earliest_start(&[], 20_000, hz), 0);
        assert_eq!(earliest_start(&[5], 0, hz), 0);
        assert_eq!(earliest_start(&[5], 10, 0), 0);
    }

    #[test]
    fn offsets_from_start_in_microseconds() {
        // 1 MHz clock: ticks are µs.
        let t = [1_000, 8_000, 8_300, 14_000, 17_000, 18_500, 19_000, 19_200];
        let o = offsets(&t, 0xff, 1_000_000);
        assert_eq!(o, [Some(0), Some(7_000), Some(7_300), Some(13_000), Some(16_000), Some(17_500), Some(18_000), Some(18_200)]);
        // 100 MHz: 700_000 ticks = 7 ms.
        let o = offsets(&[100, 700_100, 0, 0, 0, 0, 0, 1_900_100], 0b1000_0011, 100_000_000);
        assert_eq!(o[1], Some(7_000));
        assert_eq!(o[7], Some(19_000));
        assert_eq!(o[2], None);
    }

    #[test]
    fn offsets_leave_out_unwritten_stale_and_late_marks() {
        let hz = 1_000_000;
        // No Start: nothing.
        assert_eq!(offsets(&[5, 10, 0, 0, 0, 0, 0, 20], 0b1000_0010, hz), [None; MARKS]);
        // Start written but zero (never ran): nothing.
        assert_eq!(offsets(&[0, 10, 0, 0, 0, 0, 0, 20], 0xff, hz)[1], None);
        // Not written on the CPU: left out even with a value.
        assert_eq!(offsets(&[5, 10, 0, 0, 0, 0, 0, 20], 0b1000_0001, hz)[1], None);
        // Before Start (a value of 64 frames ago): left out.
        assert_eq!(offsets(&[500, 10, 0, 0, 0, 0, 0, 900], 0xff, hz)[1], None);
        // Further than LONGEST_US: left out; at it: kept.
        assert_eq!(offsets(&[1, 1 + LONGEST_US + 1, 1 + LONGEST_US, 0, 0, 0, 0, 0], 0xff, hz)[1..3], [None, Some(LONGEST_US as u32)]);
        // A zero clock: nothing.
        assert_eq!(offsets(&[1, 2, 3, 4, 5, 6, 7, 8], 0xff, 0), [None; MARKS]);
    }

    #[test]
    fn window_percentiles_per_mark() {
        let mut w = Window::default();
        for i in 1..=100u32 {
            let mut o = [None; MARKS];
            o[0] = Some(0);
            o[Mark::GbufEnd as usize] = Some(6_000 + i * 10);
            o[Mark::End as usize] = Some(19_000 + i);
            w.add(&o);
        }
        w.add(&[None; MARKS]);
        assert_eq!((w.frames, w.untimed), (100, 1));
        let got = w.take();
        assert_eq!(got, vec![(1, [6_050, 6_500, 6_950, 6_990]), (7, [19_005, 19_050, 19_095, 19_099])]);
        assert_eq!((w.frames, w.untimed), (0, 0));
        assert!(w.take().is_empty(), "the window starts empty again");
    }

    #[test]
    fn window_caps_its_samples() {
        let mut w = Window::default();
        let mut o = [None; MARKS];
        o[0] = Some(0);
        o[1] = Some(1);
        for _ in 0..WINDOW_CAP + 10 {
            w.add(&o);
        }
        assert_eq!(w.samples[1].len(), WINDOW_CAP);
        assert_eq!(w.frames, (WINDOW_CAP + 10) as u64);
    }

    #[test]
    fn off_nothing_is_kept() {
        // The skeleton's switches read off: nothing runs and nothing is known.
        assert!(!active());
        assert_eq!(last_gbuf_end_us(), None);
        assert_eq!(last_end(), None);
    }
}
