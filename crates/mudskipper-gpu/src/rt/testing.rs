//! The builds' tests on the real card: a queue, list and fence of their own
//! on the host device, buffers to fill and read back, and a [`Rec`] that
//! records on that list.

use std::any::Any;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::work::{Rec, SizeSlot};

/// Held by each test on the card while it runs ([`Card`] holds it), and by
/// tests that look at the builds' shared state (live size slots): those on
/// the card make and drop such state on the shared device, so tests running
/// beside them would see it (2026-12-12: `with_the_switch_unset_nothing_is_made`
/// failed in a full run, passing alone).
pub(crate) static CARD_TESTS: Mutex<()> = Mutex::new(());

/// [`CARD_TESTS`], taken (a test that panicked while holding it left
/// nothing to undo).
pub(crate) fn card_tests() -> MutexGuard<'static, ()> {
    CARD_TESTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host device with a queue, list and fence of the test's own.
pub(crate) struct Card {
    pub(crate) device: ID3D12Device,
    pub(crate) queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    pub(crate) list: ID3D12GraphicsCommandList4,
    fence: ID3D12Fence,
    event: HANDLE,
    signalled: std::cell::Cell<u64>,
    /// [`CARD_TESTS`], for as long as the test has the card.
    _serial: MutexGuard<'static, ()>,
}

impl Card {
    /// The card, or `None` (said) without a host device or DXR tier 1.1.
    pub(crate) fn new() -> Option<Card> {
        let Some(host) = crate::host::host() else {
            eprintln!("no D3D12 device: not run");
            return None;
        };
        super::probe(&host.device);
        if !super::hardware() {
            eprintln!("the card has no DXR tier 1.1: not run");
            return None;
        }
        let serial = card_tests();
        let device = host.device.clone();
        // SAFETY: plain object creation on the host device.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            list.Close().ok()?;
            let list = list.cast::<ID3D12GraphicsCommandList4>().ok()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            Some(Card { device, queue, allocator, list, fence, event, signalled: 0.into(), _serial: serial })
        }
    }

    /// Records `f` on the list, runs it and waits; whether it ran and the
    /// device is not lost.
    pub(crate) fn run(&self, f: impl FnOnce(&ID3D12GraphicsCommandList4)) -> bool {
        // SAFETY: our own allocator, list, queue and fence; the previous run
        // was waited for.
        unsafe {
            if self.allocator.Reset().is_err() || self.list.Reset(&self.allocator, None).is_err() {
                return false;
            }
            f(&self.list);
            if self.list.Close().is_err() {
                return false;
            }
            // (the structure memory's mappings first, as at a submission)
            super::sparse::send(&self.queue);
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            self.wait()
        }
    }

    /// Waits for everything sent to the queue.
    pub(crate) fn wait(&self) -> bool {
        let value = self.signalled.get() + 1;
        self.signalled.set(value);
        // SAFETY: our queue, fence and event.
        unsafe {
            if self.queue.Signal(&self.fence, value).is_err() || self.fence.SetEventOnCompletion(value, self.event).is_err() {
                return false;
            }
            WaitForSingleObject(self.event, 10_000);
            self.fence.GetCompletedValue() >= value && self.device.GetDeviceRemovedReason().is_ok()
        }
    }

    /// An upload buffer holding `bytes` (at least 256 bytes).
    pub(crate) fn upload(&self, bytes: &[u8]) -> ID3D12Resource {
        let buffer = buffer(&self.device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, bytes.len().max(256) as u64, false);
        // SAFETY: a mapped upload buffer at least as large.
        unsafe {
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
            buffer.Unmap(0, None);
        }
        buffer
    }

    /// A card buffer with unordered access, in the common state.
    pub(crate) fn uav(&self, len: u64) -> ID3D12Resource {
        buffer(&self.device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, len.max(256), true)
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        let _ = self.wait();
    }
}

/// A committed buffer.
fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES, size: u64, uav: bool) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: plain buffer creation.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out).unwrap() };
    out.unwrap()
}

/// `len` bytes of `resource` (a buffer in the common state) read back.
pub(crate) fn readback_bytes(card: &Card, resource: &ID3D12Resource, len: u64) -> Vec<u8> {
    readback_at(card, resource, 0, len)
}

/// `len` bytes of `resource` from `offset`, read back.
pub(crate) fn readback_at(card: &Card, resource: &ID3D12Resource, offset: u64, len: u64) -> Vec<u8> {
    let back = buffer(&card.device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, len.max(256), false);
    // SAFETY: an open list of ours; both buffers hold the range.
    assert!(card.run(|list| unsafe { list.CopyBufferRegion(&back, 0, resource, offset, len) }));
    // SAFETY: a readback buffer of at least `len` bytes, the copy done.
    unsafe {
        let mut data = std::ptr::null_mut();
        back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len as usize }), Some(&mut data)).unwrap();
        let out = std::slice::from_raw_parts(data.cast::<u8>(), len as usize).to_vec();
        back.Unmap(0, None);
        out
    }
}

/// A [`Rec`] on a test's list: title memory with a host copy is the test's
/// own ranges (title start, bytes, the buffer holding the copy).
pub(crate) struct TestRec<'a> {
    pub(crate) list: &'a ID3D12GraphicsCommandList4,
    pub(crate) device: &'a ID3D12Device,
    pub(crate) ranges: Vec<(u64, u64, ID3D12Resource)>,
    pub(crate) held: RefCell<Vec<Box<dyn Any + Send + Sync>>>,
    pub(crate) uploads: RefCell<Vec<ID3D12Resource>>,
    /// The writes asked for once the list has run: (title address, slot, value).
    pub(crate) writes: RefCell<Vec<(u64, Option<Arc<SizeSlot>>, u64)>>,
    /// The flags to set once the list has run ([`Rec::after_run`]).
    pub(crate) ran: RefCell<Vec<Arc<std::sync::atomic::AtomicBool>>>,
}

impl<'a> TestRec<'a> {
    pub(crate) fn new(card: &'a Card, ranges: Vec<(u64, u64, ID3D12Resource)>) -> TestRec<'a> {
        TestRec { list: &card.list, device: &card.device, ranges, held: Default::default(), uploads: Default::default(), writes: Default::default(), ran: Default::default() }
    }

    /// The writes asked for, done (the list has run): into title memory;
    /// and the flags of [`Rec::after_run`] set.
    pub(crate) fn land(&self) {
        for flag in self.ran.borrow_mut().drain(..) {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
        for (dest, slot, value) in self.writes.borrow_mut().drain(..) {
            let v = slot.map_or(value, |s| s.value());
            // SAFETY: the tests name eight writable bytes of their own.
            unsafe { (dest as *mut u64).write_unaligned(v) };
        }
    }
}

impl Rec for TestRec<'_> {
    fn list(&self) -> &ID3D12GraphicsCommandList4 {
        self.list
    }

    fn upload(&self, len: u64) -> Option<(u64, *mut u8)> {
        let b = buffer(self.device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, len.max(256), false);
        // SAFETY: a live upload buffer, kept with the test.
        unsafe {
            let mut data = std::ptr::null_mut();
            b.Map(0, None, Some(&mut data)).ok()?;
            let gpu = b.GetGPUVirtualAddress();
            self.uploads.borrow_mut().push(b);
            Some((gpu, data.cast()))
        }
    }

    fn source(&self, at: u64, len: u64) -> Option<u64> {
        self.ranges.iter().find(|r| at >= r.0 && at + len <= r.0 + r.1).map(|r| {
            // SAFETY: a live buffer.
            unsafe { r.2.GetGPUVirtualAddress() + (at - r.0) }
        })
    }

    fn hold(&self, held: Box<dyn Any + Send + Sync>) {
        self.held.borrow_mut().push(held);
    }

    fn write_after(&self, dest: u64, slot: Option<&Arc<SizeSlot>>, value: u64) {
        self.writes.borrow_mut().push((dest, slot.cloned(), value));
    }

    fn after_run(&self, flag: Arc<std::sync::atomic::AtomicBool>) {
        self.ran.borrow_mut().push(flag);
    }
}
