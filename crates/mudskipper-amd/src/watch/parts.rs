//! Card and CPU time per part (stage 8 of the 2026-12-08 rebuild), filled
//! into the frame log: each frame's card time, and once a second a PARTS
//! line.
//!
//! Card: each submission on a graphics or compute queue is bracketed by
//! timestamps (small lists recorded once, one per slot of a ring), split at
//! the lists our steps add first (uploads): the card's time on our uploads
//! and on the title's lists, per queue. A graphics queue runs its
//! submissions one after another, so the sum of its spans is the time it
//! was busy. Copy queues are not stamped. `MUD_CARD_STAMPS=0`: none.
//!
//! CPU: workers recording host lists (summed over workers), the steps run
//! before a submission (refreshes, uploads) and the submit threads' whole
//! work per submission.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// Parts, each summed in nanoseconds since the last frame.
pub(crate) const DIRECT_UPLOADS: usize = 0;
pub(crate) const DIRECT_LISTS: usize = 1;
pub(crate) const COMPUTE_UPLOADS: usize = 2;
pub(crate) const COMPUTE_LISTS: usize = 3;
pub(crate) const RECORD: usize = 4;
pub(crate) const BEFORE: usize = 5;
pub(crate) const SUBMIT: usize = 6;
/// Of the steps before sending: texture checks and uploads.
pub(crate) const TEXTURES: usize = 7;
const PARTS: usize = 8;
const NAMES: [&str; PARTS] = [
    "graphics queue: uploads",
    "graphics queue: lists",
    "compute queue: uploads",
    "compute queue: lists",
    "CPU: recording (all workers)",
    "CPU: steps before sending",
    "CPU: submitting",
    "CPU: of the steps, textures",
];

/// This frame's sums (taken at a present), and this second's.
static FRAME: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];
static SECOND: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];

pub(crate) fn add(part: usize, took: Duration) {
    add_ns(part, took.as_nanos() as u64);
}

fn add_ns(part: usize, ns: u64) {
    FRAME[part].fetch_add(ns, Relaxed);
}

/// At a present: the frame's card and submit times (ms), and its parts go
/// into the second's.
pub(crate) fn take_frame() -> (f32, f32) {
    let mut v = [0u64; PARTS];
    for (k, f) in FRAME.iter().enumerate() {
        v[k] = f.swap(0, Relaxed);
        SECOND[k].fetch_add(v[k], Relaxed);
    }
    let ms = |ns: u64| ns as f32 / 1e6;
    (ms(v[DIRECT_UPLOADS] + v[DIRECT_LISTS]), ms(v[SUBMIT]))
}

/// The PARTS line over the second's `frames` (ms per frame).
pub(crate) fn second_line(frames: usize) -> String {
    let n = frames.max(1) as f64;
    let parts: Vec<String> = SECOND
        .iter()
        .zip(NAMES)
        .map(|(s, name)| format!("{name} {:.2}", s.swap(0, Relaxed) as f64 / 1e6 / n))
        .collect();
    format!("PARTS ms a frame: {}", parts.join(", "))
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CARD_STAMPS").is_none_or(|v| v != "0"))
}

/// Slots per queue: three a submission, far more than the card is behind.
const SLOTS: usize = 4096;

/// A queue's timestamps: a query heap, its read-back, and one closed list
/// per slot that stamps it and copies it out (made at the slot's first use:
/// all at once they took seconds).
pub(crate) struct Stamps {
    lists: Vec<OnceLock<Option<ID3D12CommandList>>>,
    device: ID3D12Device,
    kind: D3D12_COMMAND_LIST_TYPE,
    heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    allocator: std::sync::Mutex<ID3D12CommandAllocator>,
    values: *const u64,
    /// Ticks a second.
    frequency: u64,
    next: AtomicUsize,
    compute: bool,
}

// SAFETY: closed lists and a mapped read-back buffer, read after the card
// wrote it.
unsafe impl Send for Stamps {}
// SAFETY: as above.
unsafe impl Sync for Stamps {}

impl Stamps {
    /// Stamps for `queue` (graphics and compute only).
    pub(crate) fn new(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> Option<Self> {
        if !on() {
            return None;
        }
        // SAFETY: plain queries and creation on a live device.
        unsafe {
            let kind = queue.GetDesc().Type;
            if kind != D3D12_COMMAND_LIST_TYPE_DIRECT && kind != D3D12_COMMAND_LIST_TYPE_COMPUTE {
                return None;
            }
            let frequency = queue.GetTimestampFrequency().ok().filter(|&f| f > 0)?;
            let mut heap: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: SLOTS as u32, NodeMask: 0 }, &mut heap)
                .ok()?;
            let heap = heap?;
            let mut readback: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: (SLOTS * 8) as u64,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut readback,
                )
                .ok()?;
            let readback = readback?;
            let mut values = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut values)).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).ok()?;
            Some(Self {
                lists: (0..SLOTS).map(|_| OnceLock::new()).collect(),
                device: device.clone(),
                kind,
                heap,
                readback,
                allocator: std::sync::Mutex::new(allocator),
                values: values.cast_const().cast(),
                frequency,
                next: AtomicUsize::new(0),
                compute: kind == D3D12_COMMAND_LIST_TYPE_COMPUTE,
            })
        }
    }

    /// The next slot and its list (`None`: it could not be made).
    pub(crate) fn stamp(&self) -> Option<(usize, ID3D12CommandList)> {
        let slot = self.next.fetch_add(1, Relaxed) % SLOTS;
        let list = self.lists[slot].get_or_init(|| self.make(slot as u32)).clone()?;
        Some((slot, list))
    }

    fn make(&self, slot: u32) -> Option<ID3D12CommandList> {
        let allocator = self.allocator.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: a list recorded and closed under the allocator's lock.
        unsafe {
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, self.kind, &*allocator, None).ok()?;
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, slot, 1, &self.readback, u64::from(slot) * 8);
            list.Close().ok()?;
            list.cast().ok()
        }
    }

    /// Once the card ran a submission stamped at `start`, `split` (after
    /// our uploads) and `end`: its parts.
    pub(crate) fn landed(&self, start: usize, split: usize, end: usize) {
        // SAFETY: inside the mapped buffer; the card wrote these slots
        // before the point this runs after.
        let at = |slot: usize| unsafe { self.values.add(slot).read_volatile() };
        let (a, b, c) = (at(start), at(split), at(end));
        let ns = |from: u64, to: u64| to.saturating_sub(from).saturating_mul(1_000_000_000) / self.frequency;
        // (A span of over a second is a slot reused before it was read.)
        let (uploads, lists) = (ns(a, b), ns(b, c));
        if uploads + lists > 1_000_000_000 {
            return;
        }
        let (u, l) = if self.compute { (COMPUTE_UPLOADS, COMPUTE_LISTS) } else { (DIRECT_UPLOADS, DIRECT_LISTS) };
        add_ns(u, uploads);
        add_ns(l, lists);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_takes_its_parts_and_the_second_sums_them() {
        add(DIRECT_LISTS, Duration::from_millis(12));
        add(DIRECT_UPLOADS, Duration::from_millis(2));
        add(SUBMIT, Duration::from_millis(3));
        let (card, submit) = take_frame();
        assert!(card >= 14.0 && submit >= 3.0, "{card} {submit}");
        let line = second_line(1);
        assert!(line.starts_with("PARTS ms a frame: graphics queue: uploads"), "{line}");
    }

    /// Runs on this PC's card: a stamped empty submission lands with
    /// small, ordered times.
    #[test]
    fn stamps_bracket_a_submission_on_the_card() {
        if crate::host::start().is_err() {
            eprintln!("no card: skipped");
            return;
        }
        let host = crate::host::host().expect("a host");
        let stamps = Stamps::new(&host.device, &host.direct).expect("stamps on the graphics queue");
        let (a, la) = stamps.stamp().expect("a stamp");
        let (b, lb) = stamps.stamp().expect("a stamp");
        let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.expect("a fence");
        // SAFETY: closed lists of this device; our own fence.
        unsafe {
            host.direct.ExecuteCommandLists(&[Some(la), Some(lb)]);
            host.direct.Signal(&fence, 1).expect("a signal");
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("a wait");
        }
        // SAFETY: inside the mapped buffer, written by the card.
        let (ta, tb) = unsafe { (stamps.values.add(a).read_volatile(), stamps.values.add(b).read_volatile()) };
        assert!(ta > 0 && tb >= ta, "{ta} {tb}");
    }
}
