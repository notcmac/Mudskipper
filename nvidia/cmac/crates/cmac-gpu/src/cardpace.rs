//! 2026-12-24. For each of the title's frames, how long the card worked on
//! it, how long it had nothing to do in it, and how long before it was needed
//! the list that came last was there ([`Pace`]): what our own low latency wait
//! goes by (`crate::reflex` `own`).
//!
//! Two timestamps stand around every call that sends the title's lists to the
//! graphics queue, in small lists of their own in the same call. They are read
//! back behind the frame's present, some frames later, and never waited for.
//! Nothing is made, sent or read while that wait has no use for it.
//!
//! After COROQ 1.4.2 (EternalEXE/coroq, GPL-3.0-or-later): its
//! `host/frame_time.rs`, `frame_time/spans.rs` and `frame_time/wait.rs`,
//! taken down to the graphics queue and to what the wait reads.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// Frames whose timestamps may be on their way at once. One more is not timed.
const PLACES: usize = 4;
/// Calls timed in a frame (a frame has about eight). A frame with more is not
/// timed.
const CALLS: usize = 128;
/// Timestamps of a place: one before each call and one behind it.
const STAMPS: u32 = 2 * CALLS as u32;
/// How often the card's clock is set beside the processor's again.
const CALIBRATE_EVERY: Duration = Duration::from_millis(500);
/// Paces kept for a wait that does not come for them.
const KEPT: usize = 16;

/// A frame of the title's on the card, in microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pace {
    /// From the end of the frame before to this one's, without [`Pace::idle`].
    pub(crate) work: i64,
    /// The card had done all it was given and the next list was not sent yet.
    pub(crate) idle: i64,
    /// How long before the card got to it the call that came last was sent;
    /// below 0, how long the card waited for it.
    pub(crate) spare: i64,
}

/// One call: when it was sent, begun and done, on one clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Call {
    sent: i64,
    start: i64,
    end: i64,
}

/// The frame's pace in the clock's ticks, from its calls in the order the card
/// ran them; `free` is when the card was done with the frame before.
fn pace(calls: &[Call], free: i64) -> Option<Pace> {
    let first = free;
    let (mut free, mut idle, mut spare) = (free, 0, i64::MAX);
    for call in calls {
        spare = spare.min(free - call.sent);
        idle += (call.sent.min(call.start) - free).max(0);
        free = free.max(call.end);
    }
    (!calls.is_empty()).then_some(Pace { work: free - first - idle, idle, spare })
}

/// The card's clock beside the processor's, read together.
#[derive(Clone, Copy, Debug)]
struct Clocks {
    card: u64,
    counter: i64,
    card_hz: u64,
    counter_hz: i64,
}

impl Clocks {
    /// What the card's clock read at `counter` of the processor's.
    fn on_card(&self, counter: i64) -> i64 {
        let ticks = i128::from(counter - self.counter) * i128::from(self.card_hz) / i128::from(self.counter_hz);
        (i128::from(self.card) + ticks) as i64
    }

    fn us(&self, ticks: i64) -> i64 {
        (i128::from(ticks) * 1_000_000 / i128::from(self.card_hz)) as i64
    }
}

/// The frame being sent.
#[derive(Debug, Default)]
struct Open {
    place: Option<usize>,
    /// When each timed call was sent, on the processor's clock.
    sent: Vec<i64>,
    /// A call went untimed.
    short: bool,
}

/// A frame whose timestamps are on their way back.
#[derive(Debug)]
struct Landing {
    frame: u64,
    fence: u64,
    sent: Vec<i64>,
}

/// Which place each frame's timestamps go to.
#[derive(Debug, Default)]
struct Ring {
    frame: u64,
    open: Option<Open>,
    landing: [Option<Landing>; PLACES],
}

impl Ring {
    /// The place and the first of the two timestamps for a call sent at
    /// `counter`; none where the frame is not timed.
    fn call(&mut self, counter: i64) -> Option<(usize, u32)> {
        let place = (self.frame % PLACES as u64) as usize;
        let free = self.landing[place].is_none();
        let open = self.open.get_or_insert_with(|| Open { place: free.then_some(place), ..Open::default() });
        let place = open.place?;
        if open.sent.len() == CALLS {
            open.short = true;
            return None;
        }
        open.sent.push(counter);
        Some((place, 2 * (open.sent.len() as u32 - 1)))
    }

    /// The call given its timestamps last goes without them.
    fn untimed(&mut self) {
        if let Some(open) = &mut self.open {
            open.short = true;
        }
    }

    /// The frame has been presented: its place and calls, if all were timed.
    fn close(&mut self) -> Option<(u64, usize, Vec<i64>)> {
        let frame = self.frame;
        self.frame += 1;
        let open = self.open.take()?;
        let place = open.place?;
        (!open.short && !open.sent.is_empty()).then_some((frame, place, open.sent))
    }

    /// The frames whose timestamps are there at `done` of the fence, oldest
    /// first.
    fn landed(&mut self, done: u64) -> Vec<(usize, Landing)> {
        let mut out: Vec<(usize, Landing)> = Vec::new();
        for (place, slot) in self.landing.iter_mut().enumerate() {
            // (A lost card's fence reads its highest value.)
            if done != u64::MAX && slot.as_ref().is_some_and(|l| l.fence <= done) {
                out.extend(slot.take().map(|l| (place, l)));
            }
        }
        out.sort_unstable_by_key(|(_, l)| l.frame);
        out
    }
}

struct Stamps {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    mapped: *const u64,
    /// The small lists' allocator; a list is recorded once, when first needed.
    allocator: ID3D12CommandAllocator,
    lists: Vec<Option<ID3D12CommandList>>,
    resolve: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)>,
    fence: ID3D12Fence,
    signalled: u64,
    clocks: Clocks,
    calibrated: Instant,
    ring: Ring,
    /// The last frame read, and when the card was done with it.
    last: Option<(u64, i64)>,
}

// SAFETY: free-threaded Direct3D objects, and a mapping only read under the
// lock around the whole.
unsafe impl Send for Stamps {}

fn counter() -> i64 {
    let mut ticks = 0;
    // SAFETY: a plain query into a local.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut ticks) };
    ticks
}

fn clocks(queue: &ID3D12CommandQueue) -> Option<Clocks> {
    let (mut card, mut counter, mut counter_hz) = (0u64, 0u64, 0i64);
    // SAFETY: plain queries of our queue, into locals.
    let card_hz = unsafe {
        queue.GetClockCalibration(&mut card, &mut counter).ok()?;
        windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut counter_hz);
        queue.GetTimestampFrequency().ok()?
    };
    (card_hz > 0 && counter_hz > 0).then_some(Clocks { card, counter: counter as i64, card_hz, counter_hz })
}

impl Stamps {
    fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> windows::core::Result<Self> {
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let count = PLACES as u32 * STAMPS;
        let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(count) * 8,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let none = windows::core::Error::empty;
        let (mut heap, mut back) = (None::<ID3D12QueryHeap>, None::<ID3D12Resource>);
        let mut mapped = std::ptr::null_mut();
        // SAFETY: objects of our device, described above; the mapping lives as
        // long as the buffer, which this structure keeps.
        unsafe {
            let queries = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
            device.CreateQueryHeap(&queries, &mut heap)?;
            device.CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)?;
            let back = back.ok_or_else(none)?;
            back.Map(0, None, Some(&mut mapped))?;
            crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &readback, &back);
            let resolve = (0..PLACES)
                .map(|_| {
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
                    let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
                    list.Close()?;
                    Ok((allocator, list))
                })
                .collect::<windows::core::Result<Vec<_>>>()?;
            Ok(Self {
                heap: heap.ok_or_else(none)?,
                back,
                mapped: mapped.cast(),
                allocator: device.CreateCommandAllocator(kind)?,
                lists: vec![None; count as usize],
                resolve,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                signalled: 0,
                clocks: clocks(queue).ok_or_else(none)?,
                calibrated: Instant::now(),
                ring: Ring::default(),
                last: None,
            })
        }
    }

    /// The small list that takes timestamp `at`.
    fn list(&mut self, device: &ID3D12Device, at: u32) -> Option<ID3D12CommandList> {
        let slot = self.lists.get_mut(at as usize)?;
        if slot.is_none() {
            // SAFETY: the allocator has one list open at a time, under our
            // lock, and is never reset. A list is sent again only once its
            // place has landed, so never while the card may still run it.
            *slot = unsafe {
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &self.allocator, None).ok()?;
                list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, at);
                list.Close().ok()?;
                Some(list.cast().ok()?)
            };
        }
        slot.clone()
    }

    /// Has the card write the `count` timestamps of `place` where we read them.
    fn resolve(&mut self, queue: &ID3D12CommandQueue, place: usize, count: u32) -> windows::core::Result<u64> {
        let first = place as u32 * STAMPS;
        let (allocator, list) = &self.resolve[place];
        // SAFETY: the place has landed, so the card is done with this list.
        unsafe {
            allocator.Reset()?;
            list.Reset(allocator, None)?;
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, count, &self.back, u64::from(first) * 8);
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            queue.Signal(&self.fence, self.signalled + 1)?;
        }
        self.signalled += 1;
        Ok(self.signalled)
    }

    /// Reads what has landed.
    fn read(&mut self) -> Vec<Pace> {
        // SAFETY: our fence.
        let done = unsafe { self.fence.GetCompletedValue() };
        let mut out = Vec::new();
        for (place, landing) in self.ring.landed(done) {
            let first = place * STAMPS as usize;
            let longest = self.clocks.card_hz as i64;
            let mut calls = Vec::with_capacity(landing.sent.len());
            for (i, &sent) in landing.sent.iter().enumerate() {
                // SAFETY: inside the mapping; the card has written them.
                let [start, end] = [0, 1].map(|k| unsafe { self.mapped.add(first + 2 * i + k).read_volatile() } as i64);
                if start <= 0 || end < start || end - start > longest {
                    calls.clear();
                    break;
                }
                calls.push(Call { sent: self.clocks.on_card(sent), start, end });
            }
            calls.sort_unstable_by_key(|c| (c.start, c.end));
            let Some(end) = calls.iter().map(|c| c.end).max() else {
                self.last = None;
                continue;
            };
            let before = self.last.filter(|&(frame, _)| frame + 1 == landing.frame);
            if let Some(p) = before.and_then(|(_, free)| pace(&calls, free)) {
                let us = |ticks| self.clocks.us(ticks);
                out.push(Pace { work: us(p.work), idle: us(p.idle), spare: us(p.spare) });
            }
            self.last = Some((landing.frame, end));
        }
        out
    }
}

/// Whether frames are timed: our own wait asks for it at every game tick.
static WANTED: AtomicBool = AtomicBool::new(false);
/// The timestamps could not be made: no wait of ours in this run.
static FAILED: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<Stamps>> = Mutex::new(None);
static PACES: Mutex<VecDeque<Pace>> = Mutex::new(VecDeque::new());

/// Frames are timed from here on, or no longer.
pub(crate) fn want(on: bool) {
    if WANTED.swap(on, Relaxed) != on {
        PACES.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

pub(crate) fn able() -> bool {
    !FAILED.load(Relaxed)
}

/// The paces read since the last call.
pub(crate) fn take() -> VecDeque<Pace> {
    std::mem::take(&mut *PACES.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Sends the title's `lists` to the graphics queue with `send`, between two
/// timestamps where frames are timed.
pub(crate) fn sending<R>(
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    lists: &[Option<ID3D12CommandList>],
    send: impl FnOnce(&[Option<ID3D12CommandList>]) -> R,
) -> R {
    if !WANTED.load(Relaxed) || lists.is_empty() {
        return send(lists);
    }
    // (Held over the send: a frame's end on another thread cannot come between
    // a call's timestamps being taken and being sent.)
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if state.is_none() && able() {
        match Stamps::new(device, queue) {
            Ok(stamps) => *state = Some(stamps),
            Err(e) => {
                FAILED.store(true, Relaxed);
                tracing::warn!("low latency: no timestamps for our own wait ({e}); the driver's sleep stays");
            }
        }
    }
    let Some(stamps) = state.as_mut() else { return send(lists) };
    let Some((place, first)) = stamps.ring.call(counter()) else { return send(lists) };
    let at = place as u32 * STAMPS + first;
    let (Some(before), Some(behind)) = (stamps.list(device, at), stamps.list(device, at + 1)) else {
        stamps.ring.untimed();
        return send(lists);
    };
    let mut all = Vec::with_capacity(lists.len() + 2);
    all.push(Some(before));
    all.extend_from_slice(lists);
    all.push(Some(behind));
    send(&all)
}

/// The title's frame has been presented. `on_queue` runs what it is given with
/// the graphics queue under that queue's lock.
pub(crate) fn presented(on_queue: impl FnOnce(&mut dyn FnMut(&ID3D12CommandQueue))) {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(stamps) = state.as_mut() else { return };
    let paces = stamps.read();
    let closed = stamps.ring.close();
    let calibrate = WANTED.load(Relaxed) && stamps.calibrated.elapsed() >= CALIBRATE_EVERY;
    if closed.is_some() || calibrate {
        let mut closed = closed;
        on_queue(&mut |queue| {
            if let Some((frame, place, sent)) = closed.take()
                && let Ok(fence) = stamps.resolve(queue, place, 2 * sent.len() as u32)
            {
                stamps.ring.landing[place] = Some(Landing { frame, fence, sent });
            }
            if calibrate {
                stamps.calibrated = Instant::now();
                stamps.clocks = clocks(queue).unwrap_or(stamps.clocks);
            }
        });
    }
    drop(state);
    if !paces.is_empty() {
        let mut kept = PACES.lock().unwrap_or_else(PoisonError::into_inner);
        kept.extend(paces);
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(sent: i64, start: i64, end: i64) -> Call {
        Call { sent, start, end }
    }

    #[test]
    fn a_frame_is_its_work_and_the_time_the_card_had_none() {
        // All there in time: the last call was sent 40 before the card got to it.
        let even = [call(50, 100, 150), call(110, 150, 300)];
        assert_eq!(pace(&even, 100), Some(Pace { work: 200, idle: 0, spare: 40 }));
        // The second came 30 after the card was done with the first.
        let late = [call(50, 100, 150), call(180, 185, 300)];
        assert_eq!(pace(&late, 100), Some(Pace { work: 170, idle: 30, spare: -30 }));
        // Sent in time, begun late (a wait for another queue): work, not idle.
        let waited = [call(50, 160, 300)];
        assert_eq!(pace(&waited, 100), Some(Pace { work: 200, idle: 0, spare: 50 }));
        assert_eq!(pace(&[], 100), None);
    }

    #[test]
    fn the_processors_clock_is_read_on_the_cards() {
        let clocks = Clocks { card: 1_000_000, counter: 500, card_hz: 1_000_000_000, counter_hz: 10_000_000 };
        assert_eq!(clocks.on_card(500), 1_000_000);
        assert_eq!(clocks.on_card(510), 1_001_000);
        assert_eq!(clocks.on_card(490), 999_000);
        assert_eq!(clocks.us(2_500_000), 2_500);
    }

    #[test]
    fn a_place_is_used_again_only_once_its_timestamps_are_back() {
        let mut ring = Ring::default();
        for frame in 0..PLACES as u64 {
            assert_eq!(ring.call(7), Some((frame as usize, 0)));
            assert_eq!(ring.call(8), Some((frame as usize, 2)));
            let (closed, place, sent) = ring.close().unwrap();
            assert_eq!((closed, place, sent.as_slice()), (frame, frame as usize, &[7, 8][..]));
            ring.landing[place] = Some(Landing { frame, fence: frame + 1, sent });
        }
        // The first place has not landed: the frame goes untimed.
        assert_eq!(ring.call(9), None);
        assert!(ring.close().is_none());
        assert!(ring.landed(u64::MAX).is_empty(), "a lost card tells nothing");
        let frames: Vec<u64> = ring.landed(2).iter().map(|(_, l)| l.frame).collect();
        assert_eq!(frames, [0, 1], "oldest first");
        assert_eq!(ring.call(9), Some((1, 0)), "frame 5 is in the second place");
    }

    #[test]
    fn a_frame_with_an_untimed_call_is_not_read() {
        let mut ring = Ring::default();
        for i in 0..CALLS as u32 {
            assert_eq!(ring.call(0), Some((0, 2 * i)));
        }
        assert_eq!(ring.call(0), None);
        assert!(ring.close().is_none());
        assert!(ring.call(0).is_some());
        ring.untimed();
        assert!(ring.close().is_none());
        assert!(ring.close().is_none(), "a frame that sent nothing");
    }
}
