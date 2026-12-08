//! Host copies of title buffers and of loose title memory (spec:
//! `spec-memory.md` 0, 1, 7.2 steps 1-2).
//!
//! Title memory stays the truth. Every title buffer the card reads gets a
//! copy of the same length in system memory (write-back, unordered access
//! allowed: shaders write some), made at its first use; memory the card
//! reads outside any buffer gets a copy of its aligned 4 MiB window. A
//! title address inside the span is the same offset in the copy.
//!
//! Copies are brought up to date by the submit thread just before the
//! lists that read them are sent, in the order the lists recorded it, page
//! by page: only pages the title wrote since the copy took them
//! (`watch::pages`). What shaders wrote goes back to title memory after
//! the card ran the lists, and only the words that changed: writing back a
//! copy's older bytes over the title's own newer ones broke its records.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::watch::pages::{self, PAGE};

/// The window loose memory is copied in.
pub(crate) const WINDOW: u64 = 4 << 20;

/// A host copy of a title span.
pub(crate) struct Copy {
    pub(crate) start: u64,
    pub(crate) len: u64,
    pub(crate) resource: ID3D12Resource,
    /// Its address on the card.
    pub(crate) gpu: u64,
    mapped: *mut u8,
    /// Per page of the span: the asking at which the copy last took it
    /// (0: never).
    taken: Mutex<Vec<u64>>,
}

// SAFETY: the mapping is persistent and its writers take `taken`'s lock or
// run in submission order on one thread; D3D12 resources are free-threaded.
unsafe impl Send for Copy {}
// SAFETY: as above.
unsafe impl Sync for Copy {}

/// Copies of title buffers, by resource object.
static BUFFERS: RwLock<Option<HashMap<usize, Arc<Copy>>>> = RwLock::new(None);
/// Copies of loose memory, by window start.
static WINDOWS: RwLock<BTreeMap<u64, Arc<Copy>>> = RwLock::new(BTreeMap::new());

static BYTES_TAKEN: AtomicU64 = AtomicU64::new(0);
static BYTES_BACK: AtomicU64 = AtomicU64::new(0);
static UNREADABLE: AtomicU64 = AtomicU64::new(0);

/// Bytes taken from title memory, written back to it, and bytes that could
/// not be read (zeros in the copy), since the start.
pub(crate) fn counts() -> [u64; 3] {
    [BYTES_TAKEN.load(Relaxed), BYTES_BACK.load(Relaxed), UNREADABLE.load(Relaxed)]
}

impl Copy {
    fn new(start: u64, len: u64) -> Result<Copy, String> {
        let host = crate::host::host().ok_or("no host device")?;
        let size = len.next_multiple_of(1 << 16);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            CreationNodeMask: 0,
            VisibleNodeMask: 0,
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: plain creation on a live device; the outputs are ours.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
                .map_err(|e| format!("no host copy of {len} bytes: {e}"))?;
        }
        let resource = resource.ok_or("no host copy")?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: a CPU-visible buffer, mapped once for its life.
        unsafe { resource.Map(0, None, Some(&mut mapped)) }.map_err(|e| format!("host copy not mapped: {e}"))?;
        // SAFETY: a live buffer.
        let gpu = unsafe { resource.GetGPUVirtualAddress() };
        let pages = (start + len).div_ceil(PAGE) - start / PAGE;
        Ok(Copy { start, len, resource, gpu, mapped: mapped.cast(), taken: Mutex::new(vec![0; pages as usize]) })
    }

    /// The card address of title address `at`.
    pub(crate) fn gpu_at(&self, at: u64) -> u64 {
        self.gpu + (at - self.start)
    }

    /// Bytes of the span from `at` to its end.
    pub(crate) fn left(&self, at: u64) -> u64 {
        (self.start + self.len).saturating_sub(at)
    }

    /// Brings `[at, at + len)` of the copy up to date with title memory:
    /// the pages written since the copy took them. Submit thread only.
    pub(crate) fn refresh(&self, at: u64, len: u64) {
        let at = at.max(self.start);
        let end = (at + len.max(1)).min(self.start + self.len);
        if at >= end {
            return;
        }
        let (n, written) = pages::ask(at, end - at);
        let first = at / PAGE;
        let base = self.start / PAGE;
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let mut run: Option<u64> = None;
        let take = |from: u64, to: u64| {
            let a = (from * PAGE).max(self.start);
            let b = (to * PAGE).min(self.start + self.len);
            // SAFETY: inside the mapping.
            let dst = unsafe { self.mapped.add((a - self.start) as usize) };
            read_title(a, dst, (b - a) as usize);
            BYTES_TAKEN.fetch_add(b - a, Relaxed);
        };
        for (k, &w) in written.iter().enumerate() {
            let p = first + k as u64;
            let slot = &mut taken[(p - base) as usize];
            let stale = *slot == 0 || w > *slot;
            if stale {
                *slot = n;
                run.get_or_insert(p);
            } else if let Some(from) = run.take() {
                take(from, p);
            }
        }
        if let Some(from) = run {
            take(from, first + written.len() as u64);
        }
    }

    /// A snapshot of `[at, at + len)` of the copy as it is (before shaders
    /// write it).
    pub(crate) fn snapshot(&self, at: u64, len: u64) -> Vec<u8> {
        let (a, b) = self.clamp(at, len);
        // SAFETY: inside the mapping.
        unsafe { std::slice::from_raw_parts(self.mapped.add((a - self.start) as usize), (b - a) as usize) }.to_vec()
    }

    /// After the card ran: the words of `[at, ..)` that differ from
    /// `before` go back to title memory, and nothing else.
    pub(crate) fn write_back(&self, at: u64, before: &[u8]) {
        let (a, b) = self.clamp(at, before.len() as u64);
        // SAFETY: inside the mapping; the card is done with it.
        let now = unsafe { std::slice::from_raw_parts(self.mapped.add((a - self.start) as usize), (b - a) as usize) };
        let mut k = 0;
        while k + 4 <= now.len() {
            if now[k..k + 4] != before[k..k + 4] {
                let from = k;
                while k + 4 <= now.len() && now[k..k + 4] != before[k..k + 4] {
                    k += 4;
                }
                write_title(a + from as u64, &now[from..k]);
                BYTES_BACK.fetch_add((k - from) as u64, Relaxed);
            } else {
                k += 4;
            }
        }
    }

    /// Copies `[at, at + dst.len())` of the copy (as it is) into `dst`;
    /// bytes past its end are zeros.
    pub(crate) fn read_into(&self, at: u64, dst: &mut [u8]) {
        let (a, b) = self.clamp(at, dst.len() as u64);
        let n = (b - a) as usize;
        // SAFETY: inside the mapping.
        let src = unsafe { std::slice::from_raw_parts(self.mapped.add((a - self.start) as usize), n) };
        dst[..n].copy_from_slice(src);
        dst[n..].fill(0);
    }

    fn clamp(&self, at: u64, len: u64) -> (u64, u64) {
        let a = at.clamp(self.start, self.start + self.len);
        (a, (a + len).min(self.start + self.len))
    }
}

/// Reads title memory, zeros where it cannot be read (unmapped or
/// uncommitted; counted).
fn read_title(at: u64, dst: *mut u8, len: usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0usize;
    // SAFETY: our own process; the destination holds `len` bytes.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, dst.cast(), len, &mut done) } != 0;
    if ok {
        return;
    }
    // Page by page, so one unreadable page does not cost the rest.
    let mut off = 0usize;
    while off < len {
        let step = (PAGE as usize - ((at as usize + off) % PAGE as usize)).min(len - off);
        // SAFETY: as above.
        let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), (at as usize + off) as *const _, dst.add(off).cast(), step, &mut done) } != 0;
        if !ok {
            // SAFETY: inside the destination.
            unsafe { std::ptr::write_bytes(dst.add(off), 0, step) };
            UNREADABLE.fetch_add(step as u64, Relaxed);
            crate::watch::faults::note(crate::watch::faults::Fault::ReadUnmapped);
        }
        off += step;
    }
}

/// Writes title memory (what the card wrote), noting it as written.
fn write_title(at: u64, bytes: &[u8]) {
    use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0usize;
    // SAFETY: our own process; a failed write (memory gone) changes nothing.
    let _ = unsafe { WriteProcessMemory(GetCurrentProcess(), at as *const _, bytes.as_ptr().cast(), bytes.len(), &mut done) };
    pages::wrote(at, bytes.len() as u64);
}

/// The host copy holding title address `at`, made at its first use: the
/// buffer's when a title buffer holds it, else its window's.
pub(crate) fn find(at: u64) -> Option<Arc<Copy>> {
    if at == 0 {
        return None;
    }
    if let Some((r, _)) = crate::resource::at(at) {
        let resource = crate::resource::Resource::of(r);
        if resource.desc.dimension == 1 {
            return buffer(r as usize, resource.address, resource.desc.width);
        }
    }
    window(at)
}

fn buffer(key: usize, start: u64, len: u64) -> Option<Arc<Copy>> {
    if let Some(c) = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(&key)) {
        return Some(c.clone());
    }
    // Made outside the lock: creation takes milliseconds, and every
    // recording worker looks copies up.
    let made = match Copy::new(start, len) {
        Ok(c) => Arc::new(c),
        Err(why) => {
            tracing::error!(%why, "a title buffer has no host copy");
            crate::watch::faults::note(crate::watch::faults::Fault::DeviceError);
            return None;
        }
    };
    let mut map = BUFFERS.write().unwrap_or_else(PoisonError::into_inner);
    Some(map.get_or_insert_with(HashMap::new).entry(key).or_insert(made).clone())
}

fn window(at: u64) -> Option<Arc<Copy>> {
    let start = at & !(WINDOW - 1);
    if let Some(c) = WINDOWS.read().unwrap_or_else(PoisonError::into_inner).get(&start) {
        return Some(c.clone());
    }
    let made = match Copy::new(start, WINDOW) {
        Ok(c) => Arc::new(c),
        Err(why) => {
            tracing::error!(%why, "title memory has no host copy");
            return None;
        }
    };
    Some(WINDOWS.write().unwrap_or_else(PoisonError::into_inner).entry(start).or_insert(made).clone())
}

/// The title released buffer `key`: its copy goes once no list holds it
/// (lists hold their copies until the card ran them).
pub(crate) fn released(key: usize) {
    if let Some(map) = BUFFERS.write().unwrap_or_else(PoisonError::into_inner).as_mut() {
        map.remove(&key);
    }
}

/// Copies made: buffers, windows.
pub(crate) fn made() -> [usize; 2] {
    let b = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(0, HashMap::len);
    [b, WINDOWS.read().unwrap_or_else(PoisonError::into_inner).len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

    /// Runs on this PC's card: a copy takes the title's bytes, takes again
    /// only what was written, and gives back only the words shaders changed.
    #[test]
    fn a_copy_follows_title_memory_and_gives_back_only_changes() {
        if crate::host::start().is_err() {
            eprintln!("no card: skipped");
            return;
        }
        const MEM_WRITE_WATCH: u32 = 0x0020_0000;
        let len = 64 * PAGE;
        // SAFETY: fresh watched memory standing in for title memory.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len as usize, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as u64;
        assert_ne!(base, 0);
        let title = |off: u64| (base + off) as *mut u32;
        // Title memory has been touched: the kernel counts the first touch
        // of a page, even a read, as a write.
        // SAFETY: inside the allocation.
        unsafe {
            std::ptr::write_bytes(base as *mut u8, 0, len as usize);
            title(8).write(0x1111);
        }
        let copy = Copy::new(base, len).expect("a host copy");
        let host = |off: u64| copy.mapped.wrapping_add(off as usize).cast::<u32>();
        copy.refresh(base, len);
        // SAFETY: inside the mapping.
        assert_eq!(unsafe { host(8).read() }, 0x1111);
        // A write on a page the copy took: taken again; a page untouched
        // since is not copied over what the copy holds.
        let before = BYTES_TAKEN.load(Relaxed);
        // SAFETY: inside both.
        unsafe {
            title(5 * PAGE).write(0x2222);
            host(9 * PAGE).write(0x7777);
        }
        copy.refresh(base, len);
        assert_eq!(BYTES_TAKEN.load(Relaxed) - before, PAGE);
        // SAFETY: inside the mapping.
        unsafe {
            assert_eq!(host(5 * PAGE).read(), 0x2222);
            assert_eq!(host(9 * PAGE).read(), 0x7777);
        }
        // Shaders write one word; the title meanwhile wrote another of the
        // same page: only the shader's word goes back.
        let snapshot = copy.snapshot(base, 2 * PAGE);
        // SAFETY: inside both.
        unsafe {
            host(PAGE + 16).write(0xabcd);
            title(PAGE + 32).write(0x5555);
        }
        copy.write_back(base, &snapshot);
        // SAFETY: inside the allocation.
        unsafe {
            assert_eq!(title(PAGE + 16).read(), 0xabcd);
            assert_eq!(title(PAGE + 32).read(), 0x5555);
        }
        // SAFETY: ours.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
