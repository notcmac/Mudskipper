//! Small host copies packed in shared slabs of card memory the CPU maps
//! (`D3D12_HEAP_TYPE_GPU_UPLOAD`).
//!
//! Ported from vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 82200c5,
//! its `directslab` (itself adapted from LMB v0.6.3), 2026-12-20. A host
//! copy of a small buffer object (`crate::shadow` `uploaded_copy`) or of a
//! small range of memory the GPU owns (`owned_copy`) is otherwise a buffer
//! of its own on 64 KiB; here it is a slice of a 4 MiB slab on 1536 bytes.
//!
//! - 1536 bytes is the least common multiple of 512 (a placed footprint's
//!   offset), 256 (a constant view), 16, 12, 8, 4, 2 and 1 (element sizes):
//!   every slice's start and length serve any view or copy a copy of its
//!   own on 64 KiB would.
//! - Buffer objects' copies and taken memory's copies keep slabs of their
//!   own, so that copies of different lifetimes do not hold each other's
//!   slabs.
//! - A slice let go of waits until the submission after the one recording
//!   when it was let go has finished, then goes back to its slab; a slice
//!   used again is zeroed by the CPU first (and the write-combined writes
//!   fenced), so a copy is zeroed as a committed buffer is.
//! - A slab with nothing live and nothing waiting is released at once.
//!
//! `CMAC_FED_DIRECT`: on by default on a card with less than 10 GiB of
//! dedicated memory where `crate::cardmem::share_pool` holds; `1` on any
//! card, `0` off. Runtime only.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// The start and length of every slice are multiples of this.
pub(crate) const ALIGN: u64 = 1536;

/// Bytes of a slab: a multiple of 64 KiB.
const SLAB_SIZE: u64 = 4 << 20;

/// Bytes of a slab slices are cut from: the most on [`ALIGN`].
const USABLE: u64 = (SLAB_SIZE / ALIGN) * ALIGN;

/// The longest slice, with the bytes past a typed view's last element
/// (`crate::descriptor::host::VIEW_SLACK`). A longer copy is three quarters
/// used or more in a buffer of its own on 64 KiB.
const MAX_SLICE: u64 = 48 << 10;

/// The longest copy a slice is cut for.
pub(crate) const MAX_PAYLOAD: u64 = MAX_SLICE - crate::descriptor::host::VIEW_SLACK;

// Views a page wide (`crate::memory`) take a copy's offset as 0.
const _: () = assert!(MAX_SLICE < crate::pager::PAGE as u64);

/// Which slabs a slice is cut from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PoolKind {
    /// Buffer objects' copies.
    Uploaded,
    /// Copies of memory the GPU owns.
    Taken,
}

/// The free ranges of a slab: no two touch (neighbours are joined).
#[derive(Default)]
struct FreeRuns {
    /// Start to length.
    spans: BTreeMap<u64, u64>,
    bytes: u64,
}

impl FreeRuns {
    fn take(&mut self, len: u64) -> Option<u64> {
        if self.bytes < len {
            return None;
        }
        let (&at, &span) = self.spans.iter().find(|&(_, &n)| n >= len)?;
        self.spans.remove(&at);
        if span > len {
            self.spans.insert(at + len, span - len);
        }
        self.bytes -= len;
        Some(at)
    }

    fn give(&mut self, at: u64, len: u64) {
        self.bytes += len;
        let (mut start, mut end) = (at, at + len);
        if let Some((&before, &n)) = self.spans.range(..at).next_back()
            && before + n == at
        {
            self.spans.remove(&before);
            start = before;
        }
        if let Some(n) = self.spans.remove(&end) {
            end += n;
        }
        self.spans.insert(start, end - start);
    }
}

/// What of a slab is cut, free and waiting.
#[derive(Default)]
struct Ranges {
    /// Nothing past this was ever cut.
    bump: u64,
    free: FreeRuns,
    live: u32,
    waiting: u32,
}

impl Ranges {
    /// A slice of `len`, and whether it was used before (and so must be zeroed).
    fn take(&mut self, len: u64) -> Option<(u64, bool)> {
        let slice = if let Some(at) = self.free.take(len) {
            (at, true)
        } else if self.bump + len <= USABLE {
            self.bump += len;
            (self.bump - len, false)
        } else {
            return None;
        };
        self.live += 1;
        Some(slice)
    }

    fn let_go(&mut self) {
        self.live -= 1;
        self.waiting += 1;
    }

    /// The slice back; whether the slab is empty now.
    fn back(&mut self, at: u64, len: u64) -> bool {
        self.waiting -= 1;
        self.free.give(at, len);
        self.live == 0 && self.waiting == 0
    }
}

struct Slab {
    buffer: ID3D12Resource,
    data: *mut u8,
    gpu: u64,
    ranges: Ranges,
}

// SAFETY: D3D12 resources are free-threaded; `data` is the slab's mapping,
// of which each live slice is written by its owner alone.
unsafe impl Send for Slab {}

struct Waiting {
    slab: u64,
    at: u64,
    len: u64,
    /// The submission that must have finished.
    until: u64,
}

struct Pool {
    next: u64,
    slabs: BTreeMap<u64, Slab>,
    waiting: VecDeque<Waiting>,
}

impl Pool {
    const fn new() -> Self {
        Self { next: 1, slabs: BTreeMap::new(), waiting: VecDeque::new() }
    }

    /// Slices whose wait is over back to their slabs; slabs left empty into
    /// `empty`, released by the caller with the lock let go.
    fn take_back(&mut self, finished: u64, empty: &mut Vec<Slab>) {
        // In the order let go of, which is the order of their waits.
        while self.waiting.front().is_some_and(|w| w.until <= finished) {
            let Some(w) = self.waiting.pop_front() else { break };
            if let Some(slab) = self.slabs.get_mut(&w.slab)
                && slab.ranges.back(w.at, w.len)
                && let Some(slab) = self.slabs.remove(&w.slab)
            {
                empty.push(slab);
            }
        }
    }

    /// A slice of `len` from the oldest slab that has room (so that the
    /// newest empty first): slab, start, buffer, mapping, GPU address,
    /// whether to zero it.
    fn cut(&mut self, len: u64) -> Option<(u64, u64, ID3D12Resource, *mut u8, u64, bool)> {
        self.slabs.iter_mut().find_map(|(&id, slab)| {
            let (at, used) = slab.ranges.take(len)?;
            Some((id, at, slab.buffer.clone(), slab.data, slab.gpu + at, used))
        })
    }
}

static UPLOADED: Mutex<Pool> = Mutex::new(Pool::new());
static TAKEN: Mutex<Pool> = Mutex::new(Pool::new());

fn pool(kind: PoolKind) -> &'static Mutex<Pool> {
    match kind {
        PoolKind::Uploaded => &UPLOADED,
        PoolKind::Taken => &TAKEN,
    }
}

/// A slice held: its copy, and every view and list that names it. When the
/// last holder lets go, the slice waits for the submission after the one
/// that may be recording now.
pub(crate) struct DirectLease {
    kind: PoolKind,
    slab: u64,
    at: u64,
    len: u64,
}

impl Drop for DirectLease {
    fn drop(&mut self) {
        let mut pool = pool(self.kind).lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slab) = pool.slabs.get_mut(&self.slab) {
            slab.ranges.let_go();
            // A list recording now may submit after `started` moves on.
            pool.waiting.push_back(Waiting {
                slab: self.slab,
                at: self.at,
                len: self.len,
                until: crate::host::started().saturating_add(1),
            });
        }
    }
}

/// A slice cut by [`alloc`].
pub(crate) struct DirectAlloc {
    pub(crate) buffer: ID3D12Resource,
    /// The slice's GPU address.
    pub(crate) gpu: u64,
    /// The slice's start in `buffer`.
    pub(crate) base_offset: u64,
    /// The slice's bytes.
    pub(crate) alloc_len: u64,
    pub(crate) lease: Arc<DirectLease>,
}

thread_local! {
    /// While a view is made ([`capture_view_lease`]): the slice it names.
    static VIEW_LEASE: RefCell<Option<Option<Arc<DirectLease>>>> = const { RefCell::new(None) };
}

/// Puts back what [`VIEW_LEASE`] held before a capture (captures nest).
struct Scope(Option<Option<Arc<DirectLease>>>);

impl Drop for Scope {
    fn drop(&mut self) {
        let _ = VIEW_LEASE.replace(self.0.take());
    }
}

/// `make`'s answer, with the slice the view it made names if any
/// ([`note_view_lease`]): a view kept for later (a heap slot, a staged
/// view, a list's view) holds that slice and no copy, and may outlive the
/// copy, or find another copy when looked up again.
pub(crate) fn capture_view_lease<R>(make: impl FnOnce() -> R) -> (R, Option<Arc<DirectLease>>) {
    if ENABLED.get() == Some(&false) {
        return (make(), None);
    }
    let _scope = Scope(VIEW_LEASE.replace(Some(None)));
    let made = make();
    (made, VIEW_LEASE.take().flatten())
}

/// A view being made names `lease`'s slice (`crate::shadow::Shadow::gpu`
/// and `offset`, through which every view finds its address).
pub(crate) fn note_view_lease(lease: &Arc<DirectLease>) {
    VIEW_LEASE.with_borrow_mut(|capture| {
        if let Some(held) = capture
            && held.as_ref().is_none_or(|before| !Arc::ptr_eq(before, lease))
        {
            *held = Some(lease.clone());
        }
    });
}

static ENABLED: OnceLock<bool> = OnceLock::new();

fn enabled(host: &crate::host::Host) -> bool {
    *ENABLED.get_or_init(|| {
        let asked = match std::env::var("CMAC_FED_DIRECT").as_deref().map(str::trim) {
            Ok("1" | "on") => Some(true),
            Ok("0" | "off") => Some(false),
            _ => None,
        };
        let on = enabled_for(asked, host.adapter_memory()) && host.gpu_upload_heaps();
        tracing::info!(on, "small host copies packed in slabs of card memory the CPU maps (CMAC_FED_DIRECT)");
        on
    })
}

/// On by default on a card with less than 10 GiB of its own memory (as
/// `crate::heaps` sizes its heaps): a lower budget alone does not.
fn enabled_for(asked: Option<bool>, dedicated: u64) -> bool {
    asked.unwrap_or(dedicated != 0 && dedicated < (10 << 30))
}

/// The slice for a copy of `len` bytes, with a typed view's slack; `None`
/// past [`MAX_PAYLOAD`].
fn slice_len(len: u64) -> Option<u64> {
    (len <= MAX_PAYLOAD).then(|| (len + crate::descriptor::host::VIEW_SLACK).next_multiple_of(ALIGN))
}

/// The slice for a copy of `len` bytes, if it may have one: not one whose
/// bytes are read back (its ranges are taken from 0).
fn eligible_slice(len: u64, readback: bool) -> Option<u64> {
    if readback { None } else { slice_len(len) }
}

/// A zeroed slice for a copy of `len` bytes, if the copy may have one, the
/// host has the heaps and the switch is on. `readback`: the copy's bytes
/// are read back to the title (none then).
pub(crate) fn alloc(kind: PoolKind, len: u64, readback: bool) -> Option<DirectAlloc> {
    let len = eligible_slice(len, readback)?;
    let host = crate::host::host()?;
    if !enabled(host) || !crate::cardmem::share_pool() {
        return None;
    }
    cut(host, kind, len)
}

fn cut(host: &crate::host::Host, kind: PoolKind, len: u64) -> Option<DirectAlloc> {
    let finished = crate::host::finished();
    let mut empty = Vec::new();
    let found = {
        let mut pool = pool(kind).lock().unwrap_or_else(|e| e.into_inner());
        pool.take_back(finished, &mut empty);
        pool.cut(len)
    };
    drop(empty);
    let (slab, at, buffer, data, gpu, used) = match found {
        Some(found) => found,
        None => {
            // A new slab, made with the lock let go.
            let (buffer, data) = host.direct_slab_buffer(SLAB_SIZE).filter(|(_, data)| !data.is_null())?;
            crate::host::name(&buffer, || match kind {
                PoolKind::Uploaded => "packed slab: buffer objects' copies (4 MiB)".into(),
                PoolKind::Taken => "packed slab: copies of memory the GPU owns (4 MiB)".into(),
            });
            // SAFETY: a live buffer.
            let base = unsafe { buffer.GetGPUVirtualAddress() };
            let mut pool = pool(kind).lock().unwrap_or_else(|e| e.into_inner());
            // Another thread may have made one meanwhile: cut from it, and
            // let this one go (not a slab held by a single slice).
            if let Some(found) = pool.cut(len) {
                found
            } else {
                let id = pool.next;
                pool.next += 1;
                let ranges = Ranges { bump: len, live: 1, ..Ranges::default() };
                pool.slabs.insert(id, Slab { buffer: buffer.clone(), data, gpu: base, ranges });
                (id, 0, buffer, data, base, false)
            }
        }
    };
    if used {
        // SAFETY: `at + len <= USABLE <= SLAB_SIZE`; the slice is this
        // caller's alone, back from a wait the GPU's use of it is over by.
        unsafe { zero_slice(data.add(at as usize), len as usize) };
    }
    Some(DirectAlloc { buffer, gpu, base_offset: at, alloc_len: len, lease: Arc::new(DirectLease { kind, slab, at, len }) })
}

/// SAFETY: `len` bytes at `data` are the caller's to write, and the GPU uses
/// none of them.
unsafe fn zero_slice(data: *mut u8, len: usize) {
    // SAFETY: by the contract; the fence orders the write-combined writes
    // before any later submission.
    unsafe {
        std::ptr::write_bytes(data, 0, len);
        #[cfg(target_arch = "x86_64")]
        std::arch::x86_64::_mm_sfence();
    }
}

/// Slices whose wait is over back to their slabs, and empty slabs released
/// (from `crate::shadow::trim_uploads`).
pub(crate) fn reclaim() {
    if ENABLED.get() != Some(&true) {
        return;
    }
    let finished = crate::host::finished();
    let mut empty = Vec::new();
    for kind in [PoolKind::Uploaded, PoolKind::Taken] {
        if let Ok(mut pool) = pool(kind).try_lock() {
            pool.take_back(finished, &mut empty);
        }
    }
    drop(empty);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alignment_serves_every_view_and_footprint() {
        for unit in [512u64, 256, 16, 12, 8, 4, 2, 1] {
            assert_eq!(ALIGN % unit, 0, "{unit}");
        }
        assert_eq!(MAX_SLICE % ALIGN, 0);
        assert_eq!(USABLE % ALIGN, 0);
        const { assert!(USABLE <= SLAB_SIZE && SLAB_SIZE - USABLE < ALIGN) };
    }

    #[test]
    fn slices_round_up_with_the_view_slack_and_refuse_long_copies() {
        for len in (0..=MAX_PAYLOAD).step_by(7) {
            let width = slice_len(len).unwrap();
            assert_eq!(width % ALIGN, 0);
            assert!(width <= MAX_SLICE);
            assert!((4096..4096 + ALIGN).contains(&(width - len)));
        }
        assert_eq!(slice_len(MAX_PAYLOAD), Some(MAX_SLICE));
        assert_eq!(slice_len(MAX_PAYLOAD + 1), None);
        assert_eq!(slice_len(u64::MAX), None);
        assert_eq!(eligible_slice(MAX_PAYLOAD, false), Some(MAX_SLICE));
        assert_eq!(eligible_slice(MAX_PAYLOAD, true), None);
    }

    #[test]
    fn free_runs_join_their_neighbours() {
        let mut f = FreeRuns::default();
        f.give(0, ALIGN);
        f.give(2 * ALIGN, ALIGN);
        assert_eq!((f.spans.len(), f.bytes), (2, 2 * ALIGN));
        f.give(ALIGN, ALIGN);
        assert_eq!(f.spans.get(&0), Some(&(3 * ALIGN)));
        assert_eq!(f.take(2 * ALIGN), Some(0));
        assert_eq!(f.spans.get(&(2 * ALIGN)), Some(&ALIGN));
        assert_eq!(f.take(ALIGN), Some(2 * ALIGN));
        assert!(f.spans.is_empty());
        assert_eq!((f.bytes, f.take(ALIGN)), (0, None));
    }

    #[test]
    fn a_slab_is_cut_up_to_its_aligned_end_and_reuses_what_came_back() {
        let mut r = Ranges::default();
        for at in (0..USABLE).step_by(ALIGN as usize) {
            assert_eq!(r.take(ALIGN), Some((at, false)));
        }
        assert_eq!(r.take(ALIGN), None);
        r.let_go();
        assert!(!r.back(ALIGN, ALIGN));
        assert_eq!(r.take(ALIGN), Some((ALIGN, true)));
    }

    #[test]
    fn slices_come_back_after_their_wait_and_an_empty_slab_is_told() {
        let mut r = Ranges::default();
        assert_eq!(r.take(ALIGN), Some((0, false)));
        assert_eq!(r.take(ALIGN), Some((ALIGN, false)));
        r.let_go();
        // Not back yet: a new slice is cut past it.
        assert_eq!(r.take(ALIGN), Some((2 * ALIGN, false)));
        assert!(!r.back(0, ALIGN));
        assert_eq!(r.take(ALIGN), Some((0, true)));
        for _ in 0..3 {
            r.let_go();
        }
        assert!(!r.back(2 * ALIGN, ALIGN));
        assert!(!r.back(ALIGN, ALIGN));
        assert!(r.back(0, ALIGN));
    }

    #[test]
    fn zeroing_a_slice_leaves_its_neighbours() {
        let mut bytes = [0xA5u8; 3 * ALIGN as usize];
        let start = ALIGN as usize;
        // SAFETY: the test's own bytes.
        unsafe { zero_slice(bytes[start..].as_mut_ptr(), start) };
        assert!(bytes[..start].iter().all(|&b| b == 0xA5));
        assert!(bytes[start..2 * start].iter().all(|&b| b == 0));
        assert!(bytes[2 * start..].iter().all(|&b| b == 0xA5));
    }

    #[test]
    fn on_by_default_below_ten_gib_with_an_override() {
        assert!(enabled_for(None, 8 << 30));
        assert!(enabled_for(None, (10 << 30) - 1));
        assert!(!enabled_for(None, 10 << 30));
        assert!(!enabled_for(None, 0));
        assert!(enabled_for(Some(true), 24 << 30));
        assert!(!enabled_for(Some(false), 8 << 30));
    }

    #[test]
    fn a_capture_holds_the_slice_a_view_named() {
        let lease = Arc::new(DirectLease { kind: PoolKind::Taken, slab: u64::MAX, at: 0, len: ALIGN });
        let ((), held) = capture_view_lease(|| {
            note_view_lease(&lease);
            note_view_lease(&lease);
        });
        assert!(held.is_some_and(|held| Arc::ptr_eq(&held, &lease)));
        // Outside a capture nothing is held.
        note_view_lease(&lease);
        assert_eq!(Arc::strong_count(&lease), 1);
        let (_, none) = capture_view_lease(|| ());
        assert!(none.is_none());
    }
}
