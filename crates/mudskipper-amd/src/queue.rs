//! Command queues (spec: `docs/amd-engine/abi-queue.md` section 2). Each title
//! queue owns a timeline (`timeline.rs`): every call goes onto it in the
//! title's order and returns at once.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE;

use crate::fence::Fence;
use crate::list::{self, Piece};
use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, S_OK, Table, This, guid};
use crate::timeline::{Entry, FenceRef, MemoryWrite, Timeline};

const IID: Iid = guid(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);

fn known() -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [IID, p[0], p[1], p[2]]
}

/// The PC description: kind, priority, flags, nodes.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QueueDesc {
    kind: u32,
    priority: i32,
    flags: u32,
    nodes: u32,
}

/// The console's: kind, flags, engine or pipe, queue.
#[repr(C)]
pub(crate) struct QueueDescX {
    kind: u32,
    flags: u32,
    engine: u32,
    queue: u32,
}

#[repr(C)]
pub(crate) struct Queue {
    object: Object,
    /// +0x10: the title reads the list type right after the header.
    kind: u32,
    desc: QueueDesc,
    timeline: Arc<Timeline>,
}
const _: () = assert!(std::mem::offset_of!(Queue, kind) == 0x10);

impl Queue {
    fn of<'a>(this: This) -> &'a Queue {
        // SAFETY: the title passes one of our queues.
        unsafe { &*this.cast::<Queue>() }
    }
}

/// Device 0x40.
pub(crate) extern "system" fn create(_: This, desc: *const QueueDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes its description (null is tolerated).
    let Some(&desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    make(desc, iid, out)
}

/// Device 0x180: the host picks its engines itself, so the queue is made as on PC.
pub(crate) extern "system" fn create_x(_: This, desc: *const QueueDescX, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: as above.
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    make(QueueDesc { kind: desc.kind, priority: 0, flags: desc.flags, nodes: 1 }, iid, out)
}

fn make(desc: QueueDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    let Some(host) = crate::host::host() else {
        return E_INVALIDARG;
    };
    // Bundles cannot be queued; anything unknown runs as graphics.
    let kind = match desc.kind {
        2 | 3 => desc.kind,
        _ => 0,
    };
    let timeline = match Timeline::new(&host.device, D3D12_COMMAND_LIST_TYPE(kind as i32)) {
        Ok(t) => t,
        Err(e) => crate::host::fail(&format!("no host queue: {e}")),
    };
    tracing::info!(kind = desc.kind, "queue");
    let table: &'static Table<44> = if crate::device::newer() { &NEWER_FUNCTIONS } else { &FUNCTIONS };
    let queue = Box::new(Queue { object: Object::new(table), kind: desc.kind, desc, timeline });
    object::hand_out(object::QUEUE, queue, iid, &known(), out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(object::QUEUE, iid, object::is(iid, &known()).then_some(this), out)
}

/// Queues live as long as the process (their threads hold their timelines).
extern "system" fn release(this: This) -> u32 {
    object::release(this)
}

/// The entries for `lists`: each tape cut at its waits and writes, work
/// between cuts made by workers.
fn entries(queue: &Queue, lists: &[This]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut run = Vec::new();
    for &l in lists {
        let Some(tape) = list::sealed(l) else { continue };
        let pieces = tape.pieces();
        let made = crate::translate::start(tape.clone(), &pieces, queue.kind, list::kind(l));
        let mut made = made.into_iter();
        for piece in pieces {
            match piece {
                Piece::Work(_) => run.extend(made.next()),
                Piece::Wait(w) => {
                    if !run.is_empty() {
                        out.push(Entry::Run(std::mem::take(&mut run)));
                    }
                    out.push(Entry::MemoryWait(w));
                }
                Piece::Write(w) => {
                    if !run.is_empty() {
                        out.push(Entry::Run(std::mem::take(&mut run)));
                    }
                    let id = crate::timeline::announce_write(w.address, w.written, w.wide);
                    out.push(Entry::MemoryWrite(MemoryWrite { id, ..w }));
                }
            }
        }
    }
    if !run.is_empty() {
        out.push(Entry::Run(run));
    }
    out
}

/// 10 / 0x50.
extern "system" fn execute(this: This, count: u32, lists: *const This) {
    if lists.is_null() || count == 0 {
        return;
    }
    // SAFETY: the title passes `count` lists.
    let lists = unsafe { std::slice::from_raw_parts(lists, count as usize) };
    let q = Queue::of(this);
    let entries = entries(q, lists);
    q.timeline.push(entries);
}

/// 33 / 0x108 (newer 0x118): frames are paced elsewhere, so it runs as a plain one.
extern "system" fn execute_x(this: This, count: u32, lists: *const This, _token: u64, _flags: u32) {
    execute(this, count, lists);
}

/// Markers and events only matter to profilers.
extern "system" fn marker(_: This) {}

extern "system" fn signal(this: This, fence: This, value: u64) -> HRESULT {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    let f = Fence::of(fence);
    let id = f.announce(value);
    Queue::of(this).timeline.push([Entry::Signal(FenceRef::new(f), value, id)]);
    S_OK
}

/// SignalX: our work is coherent when it has run.
extern "system" fn signal_x(this: This, fence: This, value: u64, _flush: u32) -> HRESULT {
    signal(this, fence, value)
}

extern "system" fn signal2_x(this: This, fence: This, value: u64, _bottom: *const u8, _top: *const u8) -> HRESULT {
    signal(this, fence, value)
}

/// From here on the queue runs nothing until the fence reaches the value
/// (the caller never waits).
extern "system" fn wait(this: This, fence: This, value: u64) -> HRESULT {
    if fence.is_null() {
        return E_INVALIDARG;
    }
    Queue::of(this).timeline.push([Entry::Wait(FenceRef::new(Fence::of(fence)), value)]);
    S_OK
}

extern "system" fn wait_x(this: This, fence: This, value: u64, _sync: *const u8) -> HRESULT {
    wait(this, fence, value)
}

/// The title's GPU clock: 100 MHz.
pub(crate) const TIMESTAMP_FREQUENCY: u64 = 100_000_000;

extern "system" fn timestamp_frequency(_: This, out: *mut u64) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null.
    unsafe { out.write_unaligned(TIMESTAMP_FREQUENCY) };
    S_OK
}

extern "system" fn clock_calibration(_: This, gpu: *mut u64, cpu: *mut u64) -> HRESULT {
    if gpu.is_null() || cpu.is_null() {
        return E_INVALIDARG;
    }
    let mut now = 0i64;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    // SAFETY: checked non-null.
    unsafe {
        gpu.write_unaligned(crate::timeline::card_time());
        cpu.write_unaligned(now as u64);
    }
    S_OK
}

/// Suspend and resume: on the console the queue drains and its schedule
/// drops; failing reads as a failed suspend.
extern "system" fn suspend_x(_: This, _flags: u32) -> HRESULT {
    tracing::info!("queue suspend");
    S_OK
}

extern "system" fn resume_x(_: This) -> HRESULT {
    tracing::info!("queue resume");
    S_OK
}

/// TLB invalidation and kickoff: nothing to do for work run on the host.
extern "system" fn nothing(_: This) {}

extern "system" fn desc(this: This, out: *mut QueueDesc) {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write_unaligned(Queue::of(this).desc) };
    }
}

/// A run of pages to map: kind (0 pool pages from `start`, 1 pool page
/// `start` repeated, 2 unmapped, 3 left as is), start, count.
#[repr(C)]
struct PageRange {
    kind: u32,
    start: u32,
    count: u32,
}

#[repr(C)]
struct PageBatch {
    destination: u64,
    count: u32,
    ranges: *const PageRange,
}

const PAGE: u64 = 64 << 10;

/// The ranges `(to, from, len)` a page mapping copy names; false if any was
/// out of the pool or of an unknown kind (skipped).
fn page_ranges(batches: &[PageBatch], pool: u64, pool_pages: u32) -> (Vec<(u64, u64, u64)>, bool) {
    let mut out = Vec::new();
    let mut ok = true;
    for b in batches {
        if b.ranges.is_null() {
            continue;
        }
        // SAFETY: the title passes `count` ranges per batch.
        let ranges = unsafe { std::slice::from_raw_parts(b.ranges, b.count as usize) };
        let mut at = b.destination;
        for r in ranges {
            let len = u64::from(r.count) * PAGE;
            let fits = |n: u32| r.start.checked_add(n).is_some_and(|end| end <= pool_pages);
            match r.kind {
                0 if fits(r.count) => out.push((at, pool + u64::from(r.start) * PAGE, len)),
                1 if fits(1) => out.extend((0..u64::from(r.count)).map(|k| (at + k * PAGE, pool + u64::from(r.start) * PAGE, PAGE))),
                2 => out.push((at, 0, len)),
                3 => {}
                _ => ok = false,
            }
            at += len;
        }
    }
    (out, ok)
}

/// CopyPageMappingsBatchX `(count, batches, pool, pool_pages, flags)`. On the
/// console the copy is on the queue's timeline: what was submitted before it
/// sees the mappings of before. Here too: the timeline's thread maps once
/// everything before it was made.
extern "system" fn copy_page_mappings(this: This, count: u32, batches: *const PageBatch, pool: u64, pool_pages: u32, _flags: u32) -> HRESULT {
    if !crate::memory::have_mapper() || (batches.is_null() && count > 0) {
        return E_INVALIDARG;
    }
    if count == 0 {
        return S_OK;
    }
    // SAFETY: the title passes `count` batches.
    let batches = unsafe { std::slice::from_raw_parts(batches, count as usize) };
    let (ranges, ok) = page_ranges(batches, pool, pool_pages);
    if !ok {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!("a page mapping copy named pages out of its pool or of an unknown kind"));
    }
    Queue::of(this).timeline.push([Entry::Cpu(Box::new(move || {
        if !crate::memory::map(&ranges) {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!("a page mapping failed (a source page not mapped)"));
        }
    }))]);
    S_OK
}

extern "system" fn present(this: This, planes: u32, parameters: *const crate::present::Plane, _more: *const u8) -> HRESULT {
    crate::present::present(&Queue::of(this).timeline, planes, parameters);
    S_OK
}

/// Base-layout slots; newer queues have every slot from 14 on two later.
const METHODS: [(usize, *const ()); 22] = [
    (0, query as *const ()),
    (2, release as *const ()),
    (7, object::parent_device as *const ()),
    (10, execute as *const ()),
    (11, marker as *const ()),
    (12, marker as *const ()),
    (13, marker as *const ()),
    (14, signal as *const ()),
    (15, wait as *const ()),
    (16, timestamp_frequency as *const ()),
    (17, clock_calibration as *const ()),
    (21, suspend_x as *const ()),
    (22, resume_x as *const ()),
    (23, signal_x as *const ()),
    (24, nothing as *const ()),
    (25, nothing as *const ()),
    (26, desc as *const ()),
    (29, copy_page_mappings as *const ()),
    (30, present as *const ()),
    (32, signal2_x as *const ()),
    (33, execute_x as *const ()),
    (35, wait_x as *const ()),
];

const fn table(newer: bool) -> Table<44> {
    let mut f = object::d3d12_object(object::missing_table::<{ object::QUEUE }, 44>());
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer && slot >= 14 { slot + 2 } else { slot }] = method;
        i += 1;
    }
    if newer {
        // The two profiler markers the newer layout adds.
        f[14] = marker as *const ();
        f[15] = marker as *const ();
    }
    Table(f)
}

static FUNCTIONS: Table<44> = table(false);
static NEWER_FUNCTIONS: Table<44> = table(true);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newer_layout_has_the_title_s_offsets() {
        let at = |off: usize| NEWER_FUNCTIONS.0[off / 8];
        assert_eq!(at(0x80), signal as *const ());
        assert_eq!(at(0x88), wait as *const ());
        assert_eq!(at(0x90), timestamp_frequency as *const ());
        assert_eq!(at(0x98), clock_calibration as *const ());
        assert_eq!(at(0xb8), suspend_x as *const ());
        assert_eq!(at(0xc0), resume_x as *const ());
        assert_eq!(at(0xc8), signal_x as *const ());
        assert_eq!(at(0xe0), desc as *const ());
        assert_eq!(at(0xf8), copy_page_mappings as *const ());
        assert_eq!(at(0x100), present as *const ());
        assert_eq!(at(0x118), execute_x as *const ());
        assert_eq!(at(0x128), wait_x as *const ());
        assert_eq!(at(0x70), marker as *const ());
        assert_eq!(FUNCTIONS.0[0x70 / 8], signal as *const ());
        assert_eq!(FUNCTIONS.0[0xf0 / 8], present as *const ());
    }

    #[test]
    fn page_ranges_follow_the_four_kinds() {
        let ranges = [
            PageRange { kind: 0, start: 2, count: 2 },
            PageRange { kind: 1, start: 5, count: 2 },
            PageRange { kind: 2, start: 0, count: 1 },
            PageRange { kind: 3, start: 0, count: 1 },
            PageRange { kind: 0, start: 7, count: 2 }, // out of an 8-page pool
            PageRange { kind: 2, start: 0, count: 1 },
        ];
        let b = [PageBatch { destination: 0x100_0000, count: ranges.len() as u32, ranges: ranges.as_ptr() }];
        let (out, ok) = page_ranges(&b, 0x800_0000, 8);
        let p = PAGE;
        let d = 0x100_0000;
        assert!(!ok);
        assert_eq!(
            out,
            [
                (d, 0x800_0000 + 2 * p, 2 * p),
                (d + 2 * p, 0x800_0000 + 5 * p, p),
                (d + 3 * p, 0x800_0000 + 5 * p, p),
                (d + 4 * p, 0, p),
                (d + 8 * p, 0, p),
            ]
        );
    }
}
