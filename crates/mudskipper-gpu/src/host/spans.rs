//! Diagnostics: how long the card itself works on our submissions, by its own
//! timestamps (`MUD_CARD_SPANS=1`). The clock of the frame line
//! (`card_clock_line`) counts from the call that sends a submission to the
//! moment a thread of ours wakes behind its last signal: the time the system
//! takes to hand a submission to the card and to report it done is in it, 40
//! times a frame. Here lists made once, of nothing but a timestamp, stand
//! around each submission, and between each stretch of the title's lists and
//! one of ours (the uploads ahead of a list, our own steps, the compare):
//! how much of the card's time is our work beside the title's. (What we put
//! inside the title's lists, barriers and indirect clamps, counts as the
//! title's.)

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Host;

/// Stamps in the ring, each written by a list of its own: some twenty frames
/// of submissions before the first are read and used again.
const STAMPS: usize = 8192;

/// The most stamps one submission takes (a stretch of the title's lists and
/// one of ours in turn that many times, and it is not stamped).
const MOST_STAMPS: usize = STAMPS / 8;

/// The stamps of the submissions to the drawing queue.
pub(super) struct Spans {
    _allocator: ID3D12CommandAllocator,
    _heap: ID3D12QueryHeap,
    _back: ID3D12Resource,
    /// The mapped results, one a stamp.
    data: usize,
    /// The list writing each stamp.
    lists: Vec<ID3D12CommandList>,
    ticks_per_ms: f64,
    ring: Ring,
    sums: Sums,
}

// SAFETY: free-threaded objects and a mapping only read behind a lock.
unsafe impl Send for Spans {}

/// A submission's stamps: from `first` on in the ring, one in front of it,
/// one between each two of its stretches and one behind it.
#[derive(Debug, Clone, PartialEq)]
struct Record {
    first: usize,
    /// The host fence's value once the submission is done.
    value: u64,
    /// Of each stretch: whether its lists are ours (else the title's).
    ours: Vec<bool>,
    /// The title queue's kind ([`TITLE_KIND`]).
    kind: u8,
}

impl Record {
    fn stamps(&self) -> usize {
        self.ours.len() + 1
    }
}

/// Which stamps are taken, by the records of the submissions that took them
/// in the order made.
#[derive(Debug)]
struct Ring {
    size: usize,
    next: usize,
    used: usize,
    records: VecDeque<Record>,
}

impl Ring {
    fn new(size: usize) -> Ring {
        Ring { size, next: 0, used: 0, records: VecDeque::new() }
    }

    /// Stamps for a submission of `ours.len()` stretches, done at the fence
    /// value `value`: its record, and the records whose stamps it takes
    /// again, oldest first, to be read before it goes. None (nothing taken)
    /// while one of those is not `done` by its value: a list sent again while
    /// the card still runs it makes the card go on, on this card's driver
    /// (an RX 7900 XTX, 2026-11-30), to the lists sent after it the last
    /// time, not to those after it this time.
    fn take(&mut self, ours: Vec<bool>, kind: u8, value: u64, done: impl Fn(u64) -> bool) -> Option<(Record, Vec<Record>)> {
        let record = Record { first: self.next, value, ours, kind };
        let n = record.stamps();
        let (mut room, mut old) = (self.size - self.used, 0);
        for r in &self.records {
            if room >= n {
                break;
            }
            if !done(r.value) {
                return None;
            }
            room += r.stamps();
            old += 1;
        }
        if room < n {
            return None;
        }
        let free: Vec<Record> = self.records.drain(..old).collect();
        self.used = self.used + n - free.iter().map(Record::stamps).sum::<usize>();
        self.next = (self.next + n) % self.size;
        self.records.push_back(record.clone());
        Some((record, free))
    }

    /// Every record, the ring left empty.
    #[cfg(test)]
    fn drain(&mut self) -> Vec<Record> {
        self.used = 0;
        self.records.drain(..).collect()
    }
}

/// What the stamps read so far add up to.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Sums {
    /// Submissions, ticks the card worked on them, ticks between them.
    count: u64,
    busy: u64,
    between: u64,
    /// Ticks of the longest one, and the last one's end.
    longest: u64,
    last: u64,
    /// Ticks worked on submissions of the title's drawing queue, of parts of
    /// several queues joined, of its compute queue and of its copy queue (by
    /// the queue's list type: 0, 1 for joined, 2, 3).
    by_kind: [u64; 4],
    /// Ticks worked on stretches of lists of ours.
    ours: u64,
}

impl Sums {
    /// A submission that ran from `start` to `end` (card ticks), after those
    /// before it. The start's stamp may be of before the last one's end: the
    /// part before that end is the last one's.
    fn add(&mut self, start: u64, end: u64) -> u64 {
        if start == 0 || end < start {
            return 0;
        }
        let start = start.max(self.last);
        let took = end.saturating_sub(start);
        if self.last != 0 {
            self.between += start - self.last;
        }
        self.count += 1;
        self.busy += took;
        self.longest = self.longest.max(took);
        self.last = end.max(self.last);
        took
    }

    /// A submission by its stamps (card ticks) around its stretches, `ours`
    /// saying of each whether its lists are ours. One never written (0), or
    /// stamps out of order: nothing.
    fn add_stamped(&mut self, stamps: &[u64], ours: &[bool], kind: u8) {
        if stamps.len() != ours.len() + 1 || stamps.contains(&0) || stamps.windows(2).any(|w| w[1] < w[0]) {
            return;
        }
        let floor = self.last;
        let took = self.add(stamps[0], stamps[stamps.len() - 1]);
        self.by_kind[usize::from(kind).min(3)] += took;
        for (w, _) in stamps.windows(2).zip(ours).filter(|(_, ours)| **ours) {
            self.ours += w[1].saturating_sub(w[0].max(floor));
        }
    }
}

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CARD_SPANS").is_some_and(|v| v == "1"))
}

static SPANS_MADE: Mutex<Option<Option<Spans>>> = Mutex::new(None);

thread_local! {
    /// The kind of the title queue whose submission this thread makes now
    /// (`crate::queue::behind`): 0 drawing, 1 parts of several joined, 2
    /// compute, 3 copy.
    static TITLE_KIND: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The submission this thread makes next is of a title queue of `kind`
/// ([`TITLE_KIND`]).
pub(crate) fn title_queue_kind(kind: u32) {
    TITLE_KIND.set(kind);
}

/// What [`title_queue_kind`] was told last (`crate::host::cq`).
pub(super) fn title_kind_now() -> u32 {
    TITLE_KIND.get()
}

/// What [`title_queue_kind`] was told last.
#[cfg(feature = "diagnostics")]
pub(super) fn title_kind() -> u32 {
    TITLE_KIND.get()
}

impl Host {
    /// With stamps asked for: a stamp in front of the lists of a submission
    /// about to be sent to the drawing queue, one behind them, and one
    /// between each two stretches of them of which one is of the title's
    /// lists (`title`, as raw pointers) and the other of ours. Gives where
    /// each list went and, last, one past the last of them; `None` (the lists
    /// as they were) without stamps, or while the stamps the submission
    /// would take are still the card's. `value`: the host fence's once the
    /// submission is done.
    pub(super) fn stamp_between(
        &self,
        lists: &mut Vec<Option<ID3D12CommandList>>,
        title: impl FnOnce() -> Vec<*mut c_void>,
        value: u64,
    ) -> Option<Vec<usize>> {
        // SAFETY: a read of our fence.
        let completed = || unsafe { self.fence.GetCompletedValue() };
        self.stamp_between_as(lists, title, value, |v| completed() >= v)
    }

    /// [`Host::stamp_between`], with `done` saying whether the submission
    /// of a fence value is done.
    fn stamp_between_as(
        &self,
        lists: &mut Vec<Option<ID3D12CommandList>>,
        title: impl FnOnce() -> Vec<*mut c_void>,
        value: u64,
        done: impl Fn(u64) -> bool,
    ) -> Option<Vec<usize>> {
        if !on() {
            return None;
        }
        let title = title();
        let classes: Vec<Option<bool>> = lists.iter().map(|l| l.as_ref().map(|l| !title.contains(&l.as_raw()))).collect();
        let mut ours: Vec<bool> = Vec::new();
        for &c in classes.iter().flatten() {
            if ours.last() != Some(&c) {
                ours.push(c);
            }
        }
        if ours.is_empty() {
            ours.push(false);
        }
        if ours.len() + 1 > MOST_STAMPS {
            return None;
        }
        let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
        let spans = made
            .get_or_insert_with(|| {
                self.make_spans()
                    .inspect_err(|e| tracing::warn!(error = %e, "no stamps around submissions"))
                    .ok()
            })
            .as_mut()?;
        let (record, free) = spans.ring.take(ours, TITLE_KIND.get().min(3) as u8, value, done)?;
        // The submissions whose stamps these are again, long done.
        for old in &free {
            spans.read(old);
        }
        let mut stamps = (0..record.stamps()).map(|k| Some(spans.lists[(record.first + k) % STAMPS].clone()));
        let mut out = Vec::with_capacity(lists.len() + record.stamps());
        let mut moved = Vec::with_capacity(lists.len() + 1);
        out.push(stamps.next().flatten());
        let mut was = None;
        for (list, class) in lists.drain(..).zip(classes) {
            if let Some(c) = class {
                if was.is_some_and(|w| w != c) {
                    out.push(stamps.next().flatten());
                }
                was = Some(c);
            }
            moved.push(out.len());
            out.push(list);
        }
        moved.push(out.len());
        out.push(stamps.next().flatten());
        debug_assert!(stamps.next().is_none());
        *lists = out;
        Some(moved)
    }

    fn make_spans(&self) -> windows::core::Result<Spans> {
        let device = &self.device;
        // SAFETY: plain object creation; lists of one allocator recorded one
        // after the other.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: STAMPS as u32, NodeMask: 0 },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = self.read_back_buffer(8 * STAMPS as u64).ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            std::ptr::write_bytes(data.cast::<u8>(), 0, 8 * STAMPS);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(STAMPS);
            for i in 0..STAMPS as u32 {
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i, 1, &back, u64::from(i) * 8);
                list.Close()?;
                lists.push(list.cast()?);
            }
            Ok(Spans {
                _allocator: allocator,
                _heap: heap,
                _back: back,
                data: data as usize,
                lists,
                ticks_per_ms: self.queue.GetTimestampFrequency()? as f64 / 1000.0,
                ring: Ring::new(STAMPS),
                sums: Sums::default(),
            })
        }
    }
}

impl Spans {
    /// What the stamps of `record` say, into the sums; the stamps 0 again
    /// (not written).
    fn read(&mut self, record: &Record) {
        let stamps: Vec<u64> = (0..record.stamps())
            .map(|k| {
                // SAFETY: inside the mapping; written by the card at whole words.
                unsafe {
                    let at = (self.data as *mut u64).add((record.first + k) % STAMPS);
                    let stamp = at.read_volatile();
                    at.write_volatile(0);
                    stamp
                }
            })
            .collect();
        self.sums.add_stamped(&stamps, &record.ours, record.kind);
    }
}

/// Every stamp not read yet, read (all submissions done).
#[cfg(test)]
fn read_all() {
    let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Some(spans)) = made.as_mut() {
        for record in spans.ring.drain() {
            spans.read(&record);
        }
    }
}

/// The GPU timestamps the title was given since the last frame-rate line:
/// how many, how often a later one was 1 ms or more after the one before
/// (written with another submission), and where the first few lie.
static STAMPED: Mutex<(u64, u64, u64, Vec<usize>)> = Mutex::new((0, 0, 0, Vec::new()));

/// The title's GPU timestamp at `at` was given the value `now` (ticks of 10
/// ns).
#[cfg(feature = "diagnostics")]
pub(crate) fn stamped(at: usize, now: u64) {
    if !on() {
        return;
    }
    let mut s = STAMPED.lock().unwrap_or_else(|e| e.into_inner());
    s.0 += 1;
    s.1 += u64::from(now.saturating_sub(s.2) > 100_000);
    s.2 = now;
    if s.3.len() < 64 && !s.3.contains(&at) {
        s.3.push(at);
        tracing::info!(address = format_args!("{at:#x}"), now, "a GPU timestamp of the title");
    }
}

/// The viewports' sizes seen (each said once): whether the title draws its
/// scene at sizes of its choice.
#[cfg(feature = "diagnostics")]
pub(crate) fn viewport(width: u32, height: u32) {
    if !on() || width < 1024 || height < 576 {
        return;
    }
    static SEEN: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < 200 && !seen.contains(&(width, height)) {
        seen.push((width, height));
        tracing::info!(width, height, "a viewport of the title");
    }
}

/// What the last frame-rate line said, for the overlay ([`shown`]).
static SHOWN: Mutex<Option<ByQueue>> = Mutex::new(None);

/// The card's work per frame by the title's queue, in ms: all of it, the
/// drawing queue's, its compute queue's, its copy queue's, that of parts of
/// several queues joined in one submission, and the card idle between
/// submissions; and of all of it, our lists' stretches.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ByQueue {
    pub(crate) busy: f64,
    pub(crate) drawing: f64,
    pub(crate) compute: f64,
    pub(crate) copy: f64,
    pub(crate) joined: f64,
    pub(crate) idle: f64,
    pub(crate) ours: f64,
}

fn per_frame(s: &Sums, ticks_per_ms: f64, frames: f64) -> ByQueue {
    let ms = |ticks: u64| ticks as f64 / ticks_per_ms / frames.max(1e-9);
    ByQueue {
        busy: ms(s.busy),
        drawing: ms(s.by_kind[0]),
        joined: ms(s.by_kind[1]),
        compute: ms(s.by_kind[2]),
        copy: ms(s.by_kind[3]),
        idle: ms(s.between),
        ours: ms(s.ours),
    }
}

/// The card's work per frame by the title's queue as the last frame-rate
/// line had it (`MUD_CARD_SPANS=1`; none otherwise, or before the first).
pub(crate) fn shown() -> Option<ByQueue> {
    if !on() {
        return None;
    }
    *SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// For the frame-rate line: what the stamps read since the last one say, per
/// frame (they are of some [`STAMPS`] stamps ago).
pub(super) fn line(frames: f64) {
    {
        let mut s = STAMPED.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 > 0 {
            tracing::info!(
                "GPU timestamps the title asked for per frame: {:.1}, in {:.1} groups written at one time",
                s.0 as f64 / frames,
                s.1 as f64 / frames
            );
        }
        (s.0, s.1) = (0, 0);
    }
    let mut made = SPANS_MADE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(spans)) = made.as_mut() else {
        return;
    };
    let last = spans.sums.last;
    let s = std::mem::replace(&mut spans.sums, Sums { last, ..Sums::default() });
    let ms = |ticks: u64| ticks as f64 / spans.ticks_per_ms / frames;
    *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(per_frame(&s, spans.ticks_per_ms, frames));
    tracing::info!(
        "the card's own stamps per frame: {:.1} submissions, working {:.1} ms (of the title's drawing queue {:.1}, \
         its compute queue {:.1}, its copy queue {:.1}, parts of several joined {:.1}; on lists of ours {:.1}), \
         idle between them {:.1} ms, the longest {:.1} ms",
        s.count as f64 / frames,
        ms(s.busy),
        ms(s.by_kind[0]),
        ms(s.by_kind[2]),
        ms(s.by_kind[3]),
        ms(s.by_kind[1]),
        ms(s.ours),
        ms(s.between),
        s.longest as f64 / spans.ticks_per_ms
    );
}

#[cfg(test)]
mod tests {
    use super::{ByQueue, Record, Ring, Sums, per_frame};

    #[test]
    fn the_overlay_gets_the_split_per_frame() {
        let mut s = Sums::default();
        // Two frames: 10 and 6 ms of drawing, 4 of compute, 1 ms idle
        // between; 3 ms of it on lists of ours.
        s.add_stamped(&[1_000, 3_000, 11_000], &[true, false], 0);
        s.add_stamped(&[12_000, 16_000], &[false], 2);
        s.add_stamped(&[16_000, 21_000, 22_000], &[false, true], 0);
        let q = per_frame(&s, 1_000.0, 2.0);
        assert_eq!(q, ByQueue { busy: 10.0, drawing: 8.0, compute: 2.0, copy: 0.0, joined: 0.0, idle: 0.5, ours: 1.5 });
        assert_eq!(q.drawing + q.compute + q.copy + q.joined, q.busy);
    }

    #[test]
    fn submissions_add_up_without_counting_anything_twice() {
        let mut s = Sums::default();
        s.add(100, 150);
        s.add(140, 200); // began before the last one ended
        s.add(260, 270);
        assert_eq!((s.count, s.busy, s.between, s.longest, s.last), (3, 110, 60, 50, 270));
        // Never written, or nonsense: nothing.
        s.add(0, 0);
        s.add(300, 290);
        assert_eq!(s.count, 3);
        // Whole inside the last one.
        s.add(265, 268);
        assert_eq!((s.count, s.busy, s.between), (4, 110, 60));
    }

    #[test]
    fn our_stretches_count_once_and_only_when_all_stamps_were_written() {
        let mut s = Sums::default();
        s.add_stamped(&[100, 150], &[true], 0);
        // Began before the last one ended: our first stretch from its end on.
        s.add_stamped(&[140, 160, 190, 200], &[true, false, true], 0);
        assert_eq!((s.count, s.busy, s.ours), (2, 100, 50 + 10 + 10));
        // A stamp not written, out of order, or not one a stretch and one
        // more: nothing.
        let before = s;
        s.add_stamped(&[300, 0, 320], &[true, false], 0);
        s.add_stamped(&[300, 290, 320], &[true, false], 0);
        s.add_stamped(&[300, 320], &[true, false], 0);
        assert_eq!(s, before);
    }

    #[test]
    fn the_ring_gives_back_the_oldest_stamps_first_once_done() {
        let all = |_| true;
        let mut ring = Ring::new(10);
        let (a, free) = ring.take(vec![false, true], 0, 1, all).expect("room");
        assert_eq!((a.first, free.len()), (0, 0));
        let (b, free) = ring.take(vec![true, false, true], 2, 2, all).expect("room");
        assert_eq!((b.first, free.len()), (3, 0));
        // 3 + 4 taken; 4 more do not fit: the oldest is read first, once
        // done; not done, nothing is taken.
        assert_eq!(ring.take(vec![false, true, false], 0, 3, |v| v < 1), None);
        assert_eq!((ring.next, ring.used, ring.records.len()), (7, 7, 2));
        let (c, free) = ring.take(vec![false, true, false], 0, 3, |v| v <= 1).expect("room");
        assert_eq!((c.first, free), (7, vec![a.clone()]));
        assert_eq!(ring.used, 8);
        // Around the end: 4 more, and the next oldest goes.
        let (d, free) = ring.take(vec![true, false, true], 1, 4, all).expect("room");
        assert_eq!((d.first, free), (1, vec![b]));
        assert_eq!(ring.drain(), vec![c, d.clone()]);
        assert_eq!(d, Record { first: 1, value: 4, ours: vec![true, false, true], kind: 1 });
        assert_eq!(ring.used, 0);
        // More than the ring holds: never.
        assert_eq!(ring.take(vec![true; 10], 0, 5, all), None);
    }

    /// On the card, with `MUD_CARD_SPANS=1` set (run on its own:
    /// `cargo test -p mudskipper-gpu --release the_overlay_rows_come_from_the_card -- --ignored`):
    /// submissions between the stamps give the overlay its rows, split by
    /// the title queue's kind they were told and by whose lists they ran.
    #[test]
    #[ignore = "needs MUD_CARD_SPANS=1 and a card"]
    fn the_overlay_rows_come_from_the_card() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::core::Interface;
        assert!(super::on(), "set MUD_CARD_SPANS=1");
        let Some(host) = crate::host::host() else {
            return;
        };
        const MIB: u64 = 1 << 20;
        // SAFETY: objects of our own; closed lists on the host's queue.
        unsafe {
            let buffer = || -> ID3D12Resource {
                let mut made: Option<ID3D12Resource> = None;
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: 16 * MIB,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut made,
                    )
                    .expect("a buffer");
                made.expect("a buffer")
            };
            let (from, to) = (buffer(), buffer());
            let allocator: ID3D12CommandAllocator =
                host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let copying = |bytes: u64| -> ID3D12CommandList {
                let list: ID3D12GraphicsCommandList =
                    host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
                let common = D3D12_RESOURCE_STATE_COMMON;
                list.ResourceBarrier(&[
                    crate::host::transition(&from, common, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    crate::host::transition(&to, common, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                list.CopyBufferRegion(&to, 0, &from, 0, bytes);
                list.ResourceBarrier(&[
                    crate::host::transition(&from, D3D12_RESOURCE_STATE_COPY_SOURCE, common),
                    crate::host::transition(&to, D3D12_RESOURCE_STATE_COPY_DEST, common),
                ]);
                list.Close().expect("closed");
                list.cast().expect("a list")
            };
            // Ours copy 16 times what the title's do. (Two of each: a list
            // sent again while the card runs it goes on to the wrong lists,
            // [`Ring::take`].)
            let (ours, title) = (copying(16 * MIB), copying(MIB));
            let (ours_2, title_2) = (copying(16 * MIB), copying(MIB));
            // In front, ours, a stamp, the title's (a list that is none
            // among them), a stamp, ours, behind. (Not sent: its stamps are
            // never written, and read as nothing.)
            let mut lists = vec![Some(ours.clone()), Some(title.clone()), None, Some(title.clone()), Some(ours.clone())];
            let done = |_| true;
            let moved = host.stamp_between_as(&mut lists, || vec![title.as_raw()], 0, done).expect("stamps");
            assert_eq!(moved, [1, 3, 4, 5, 7, 8]);
            assert_eq!(lists.len(), 9);
            assert!([0, 2, 6, 8].iter().all(|&at| lists[at].is_some()) && lists[4].is_none());
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            // (Each submission waited for: its lists are sent again.)
            for i in 0..64 {
                super::title_queue_kind(if i % 4 == 0 { 2 } else { 0 });
                let mut lists = vec![Some(ours.clone()), Some(title.clone()), Some(title_2.clone()), Some(ours_2.clone())];
                let titles = || vec![title.as_raw(), title_2.as_raw()];
                let moved = host.stamp_between_as(&mut lists, titles, i + 1, done).expect("stamps");
                assert_eq!(moved, [1, 3, 4, 6, 7]);
                host.queue.ExecuteCommandLists(&lists);
                host.queue.Signal(&fence, i + 1).expect("a signal");
                while fence.GetCompletedValue() < i + 1 {
                    std::thread::yield_now();
                }
            }
        }
        assert_eq!(super::shown(), None, "nothing before the first line");
        super::read_all();
        super::line(1.0);
        let q = super::shown().expect("the rows");
        eprintln!("{q:?}");
        assert!(q.busy > 0.0 && q.compute > 0.0 && q.drawing > q.compute, "{q:?}");
        assert!((q.drawing + q.compute + q.joined + q.copy - q.busy).abs() < 1e-9);
        // (16 times the bytes, less for the barriers and stamps each
        // stretch has: about 4 times the time on an RX 7900 XTX.)
        assert!(q.ours > 2.0 * (q.busy - q.ours) && q.ours < q.busy, "{q:?}");
    }
}
