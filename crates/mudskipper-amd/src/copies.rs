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
    /// The present at which it was last looked up (windows).
    used: AtomicU64,
    /// Its side in the card's own memory, which shaders use (big buffers,
    /// `MUD_CARD_BUFFERS`): the mapped copy above is then the CPU's side,
    /// taken from title memory and copied up before the lists that read it.
    card: Option<(ID3D12Resource, u64)>,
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
/// Bytes the card wrote that were not put back, the title having written
/// them meanwhile.
static KEPT_TITLE: AtomicU64 = AtomicU64::new(0);
/// Bytes held on the card's own memory by card sides.
static CARD_BYTES: AtomicU64 = AtomicU64::new(0);
static CARD_UP: AtomicU64 = AtomicU64::new(0);
static CARD_DOWN: AtomicU64 = AtomicU64::new(0);

/// Card sides: bytes held, bytes copied up, bytes read back; bytes the
/// title's own writes kept from a write-back.
pub(crate) fn card_counts() -> [u64; 4] {
    [CARD_BYTES.load(Relaxed), CARD_UP.load(Relaxed), CARD_DOWN.load(Relaxed), KEPT_TITLE.load(Relaxed)]
}

pub(crate) fn card_moved(up: u64, down: u64) {
    CARD_UP.fetch_add(up, Relaxed);
    CARD_DOWN.fetch_add(down, Relaxed);
}

/// Whether big buffers get a side in the card's own memory
/// (`MUD_CARD_BUFFERS`, on; `=0` off). Shaders reading the PC's memory
/// through the bus are slow: in the old engine a skinning list went from
/// 50.5 to 4.5 ms on the card with it.
fn card_buffers() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_CARD_BUFFERS").is_none_or(|v| v != "0"))
}

/// The smallest buffer that gets a card side, and the most bytes card
/// sides hold, for a card budget of `budget` bytes (the old engine's
/// measured lines: from 64 KiB up to 8 GiB on 20 GB and more).
fn card_limits(budget: u64) -> (u64, u64) {
    const GIB: u64 = 1 << 30;
    match budget {
        b if b >= 20 * GIB => (64 << 10, 8 * GIB),
        b if b >= 12 * GIB => (4 << 20, 2 * GIB),
        _ => (16 << 20, 512 << 20),
    }
}

/// Whether a buffer of `len` bytes gets a card side now (and its bytes are
/// counted as held if so).
fn wants_card(len: u64) -> bool {
    if !card_buffers() {
        return false;
    }
    let budget = crate::host::host().and_then(|h| h.video_memory()).map_or(0, |m| m[0]);
    let (least, most) = card_limits(budget);
    if len < least {
        return false;
    }
    let size = len.next_multiple_of(1 << 16);
    let held = CARD_BYTES.fetch_add(size, Relaxed);
    if held + size > most {
        CARD_BYTES.fetch_sub(size, Relaxed);
        return false;
    }
    true
}

fn card_side(device: &ID3D12Device, size: u64) -> Option<(ID3D12Resource, u64)> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation on a live device.
    if let Err(e) = unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made) } {
        CARD_BYTES.fetch_sub(size, Relaxed);
        tracing::warn!(error = %e, size, "no card side for a buffer: it is read from the PC's memory");
        return None;
    }
    let r = made?;
    // SAFETY: a plain query.
    let gpu = unsafe { r.GetGPUVirtualAddress() };
    Some((r, gpu))
}

impl Drop for Copy {
    fn drop(&mut self) {
        if self.card.is_some() {
            CARD_BYTES.fetch_sub(self.len.next_multiple_of(1 << 16), Relaxed);
        }
    }
}

/// Bytes taken from title memory, written back to it, and bytes that could
/// not be read (zeros in the copy), since the start.
pub(crate) fn counts() -> [u64; 3] {
    [BYTES_TAKEN.load(Relaxed), BYTES_BACK.load(Relaxed), UNREADABLE.load(Relaxed)]
}

impl Copy {
    fn new(start: u64, len: u64, card: bool) -> Result<Copy, String> {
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
        let card = card.then(|| card_side(&host.device, size)).flatten();
        Ok(Copy { start, len, resource, gpu, mapped: mapped.cast(), taken: Mutex::new(vec![0; pages as usize]), used: AtomicU64::new(crate::watch::frames::presents()), card })
    }

    /// The card address of title address `at` (its card side's, if any).
    pub(crate) fn gpu_at(&self, at: u64) -> u64 {
        self.card.as_ref().map_or(self.gpu, |(_, g)| *g) + (at - self.start)
    }

    /// The buffer shaders use: the card side, else the mapped copy.
    pub(crate) fn target(&self) -> &ID3D12Resource {
        self.card.as_ref().map_or(&self.resource, |(r, _)| r)
    }

    /// The card side, if the copy has one.
    pub(crate) fn card(&self) -> Option<&ID3D12Resource> {
        self.card.as_ref().map(|(r, _)| r)
    }

    /// Bytes of the span from `at` to its end.
    pub(crate) fn left(&self, at: u64) -> u64 {
        (self.start + self.len).saturating_sub(at)
    }

    /// Brings `[at, at + len)` of the copy up to date with title memory:
    /// the pages written since the copy took them. Submit thread only.
    /// Adds the title ranges it took to `took` (for the card side).
    pub(crate) fn refresh(&self, at: u64, len: u64, took: &mut Vec<(u64, u64)>) {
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
            (a, b)
        };
        for (k, &w) in written.iter().enumerate() {
            let p = first + k as u64;
            let slot = &mut taken[(p - base) as usize];
            let stale = *slot == 0 || w > *slot;
            if stale {
                *slot = n;
                run.get_or_insert(p);
            } else if let Some(from) = run.take() {
                took.push(take(from, p));
            }
        }
        if let Some(from) = run {
            took.push(take(from, first + written.len() as u64));
        }
    }

    /// A snapshot of `[at, at + len)` of the copy as it is (before shaders
    /// write it).
    pub(crate) fn snapshot(&self, at: u64, len: u64) -> Vec<u8> {
        let (a, b) = self.clamp(at, len);
        // SAFETY: inside the mapping.
        unsafe { std::slice::from_raw_parts(self.mapped.add((a - self.start) as usize), (b - a) as usize) }.to_vec()
    }

    /// After the card ran: the words of `[at, ..)` the card changed (they
    /// differ from `before`) go back to title memory, but only where the
    /// title's own word is still what it was before (`before`): a word the
    /// title wrote meanwhile is the title's (it writes the same buffers
    /// while the card runs; putting older bytes there broke its records in
    /// the old engine). `card` is what the card side holds after the run,
    /// read back; without it the mapped copy is what the card wrote. With
    /// it, the mapped copy takes the card's words too.
    pub(crate) fn write_back(&self, at: u64, before: &[u8], card: Option<&[u8]>) {
        let (a, b) = self.clamp(at, before.len() as u64);
        let n = (b - a) as usize;
        // SAFETY: inside the mapping; the card is done with it.
        let mapped = unsafe { std::slice::from_raw_parts_mut(self.mapped.add((a - self.start) as usize), n) };
        let now: &[u8] = card.map_or(&*mapped, |c| &c[..n.min(c.len())]);
        let n = now.len();
        let mut title: Option<Vec<u8>> = None;
        let mut k = 0;
        while k + 4 <= n {
            if now[k..k + 4] == before[k..k + 4] {
                k += 4;
                continue;
            }
            let title = title.get_or_insert_with(|| {
                let mut t = vec![0u8; n];
                read_title(a, t.as_mut_ptr(), n);
                t
            });
            let from = k;
            while k + 4 <= n && now[k..k + 4] != before[k..k + 4] && title[k..k + 4] == before[k..k + 4] {
                k += 4;
            }
            if k > from {
                write_title(a + from as u64, &now[from..k]);
                BYTES_BACK.fetch_add((k - from) as u64, Relaxed);
            } else {
                // The title wrote this word meanwhile: its own stands.
                KEPT_TITLE.fetch_add(4, Relaxed);
                k += 4;
            }
        }
        if let Some(c) = card {
            let m = c.len().min(mapped.len());
            mapped[..m].copy_from_slice(&c[..m]);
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
    let _reading = crate::memory::reading();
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

/// The host copy holding the `len` bytes from `at`: as [`find`]; where that
/// is a window the range runs past, a window from the same start long
/// enough for it (up to [`SPAN_MAX`]), which takes the shorter one's place.
/// A title buffer's copy is its whole buffer: a range past it is the
/// caller's to refuse.
pub(crate) fn find_span(at: u64, len: u64) -> Option<Arc<Copy>> {
    let c = find(at)?;
    let end = at.checked_add(len)?;
    if end <= c.start + c.len || crate::resource::at(at).is_some_and(|(r, _)| crate::resource::Resource::of(r).desc.dimension == 1) {
        return Some(c);
    }
    let start = at & !(WINDOW - 1);
    let need = (end - start).next_multiple_of(WINDOW);
    if need > SPAN_MAX {
        return Some(c);
    }
    if let Some(w) = WINDOWS.read().unwrap_or_else(PoisonError::into_inner).get(&start)
        && w.len >= need
    {
        return Some(w.clone());
    }
    let made = match Copy::new(start, need, false) {
        Ok(c) => Arc::new(c),
        Err(why) => {
            tracing::error!(%why, "title memory has no host copy");
            return Some(c);
        }
    };
    LONGER.fetch_add(1, Relaxed);
    let mut windows = WINDOWS.write().unwrap_or_else(PoisonError::into_inner);
    match windows.get(&start) {
        Some(w) if w.len >= need => Some(w.clone()),
        _ => {
            windows.insert(start, made.clone());
            Some(made)
        }
    }
}

/// The longest window [`find_span`] makes.
const SPAN_MAX: u64 = 256 << 20;
static LONGER: AtomicU64 = AtomicU64::new(0);

/// Windows made longer for a view that ran past one.
pub(crate) fn longer_windows() -> u64 {
    LONGER.load(Relaxed)
}

fn buffer(key: usize, start: u64, len: u64) -> Option<Arc<Copy>> {
    if let Some(c) = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|m| m.get(&key)) {
        return Some(c.clone());
    }
    // Made outside the lock: creation takes milliseconds, and every
    // recording worker looks copies up.
    let made = match Copy::new(start, len, wants_card(len)) {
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
        c.used.store(crate::watch::frames::presents(), Relaxed);
        return Some(c.clone());
    }
    let made = match Copy::new(start, WINDOW, false) {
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

/// The title freed `[at, at + len)`: windows wholly inside go (whoever
/// holds one keeps it until done).
pub(crate) fn freed(at: u64, len: u64) {
    let mut windows = WINDOWS.write().unwrap_or_else(PoisonError::into_inner);
    let gone: Vec<u64> = windows.range(at..(at + len).saturating_sub(WINDOW - 1).max(at)).map(|(&s, _)| s).filter(|&s| s + WINDOW <= at + len).collect();
    for s in gone {
        windows.remove(&s);
    }
}

/// Presents a window may go unused before it is let go (its next use
/// copies it anew): some 20 s of play.
const WINDOW_IDLE_PRESENTS: u64 = 900;

/// At each present: windows unused for a while go, so loose memory the
/// title stopped using does not stay copied (the old engine's windows
/// grew to 4.3 GB without this).
pub(crate) fn presented() {
    let now = crate::watch::frames::presents();
    if !now.is_multiple_of(60) {
        return;
    }
    let mut windows = WINDOWS.write().unwrap_or_else(PoisonError::into_inner);
    let before = windows.len();
    windows.retain(|_, c| c.used.load(Relaxed) + WINDOW_IDLE_PRESENTS > now);
    if windows.len() != before {
        drop(windows);
        crate::descriptor::host::changed();
    }
}

/// Bytes held in copies: buffers, windows.
pub(crate) fn bytes() -> [u64; 2] {
    let b = BUFFERS.read().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(0, |m| m.values().map(|c| c.len).sum());
    [b, WINDOWS.read().unwrap_or_else(PoisonError::into_inner).len() as u64 * WINDOW]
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
        let copy = Copy::new(base, len, false).expect("a host copy");
        let host = |off: u64| copy.mapped.wrapping_add(off as usize).cast::<u32>();
        let mut took = Vec::new();
        copy.refresh(base, len, &mut took);
        assert_eq!(took, [(base, base + len)]);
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
        let mut took = Vec::new();
        copy.refresh(base, len, &mut took);
        assert_eq!(BYTES_TAKEN.load(Relaxed) - before, PAGE);
        assert_eq!(took, [(base + 5 * PAGE, base + 6 * PAGE)]);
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
            // Both wrote this one: the title's stands.
            host(PAGE + 48).write(0x9999);
            title(PAGE + 48).write(0x4444);
        }
        copy.write_back(base, &snapshot, None);
        // SAFETY: inside the allocation.
        unsafe {
            assert_eq!(title(PAGE + 16).read(), 0xabcd);
            assert_eq!(title(PAGE + 32).read(), 0x5555);
            assert_eq!(title(PAGE + 48).read(), 0x4444);
        }
        // A card side: what the card holds after the run (read back) goes
        // to title memory and to the mapped side.
        let carded = Copy::new(base, len, true).expect("a host copy with a card side");
        assert!(carded.card().is_some());
        assert_ne!(carded.gpu_at(base), carded.gpu);
        let snapshot = carded.snapshot(base, 64);
        let mut card = snapshot.clone();
        card[0..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        carded.write_back(base, &snapshot, Some(&card));
        // SAFETY: inside the allocation and the mapping.
        unsafe {
            assert_eq!(title(0).read(), 0x1234_5678);
            assert_eq!(carded.mapped.cast::<u32>().read(), 0x1234_5678);
        }
        // SAFETY: ours.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }

    /// Runs on this PC's card (the new engine's first run, 2026-12-08): a
    /// range that starts near a window's end gets a copy that holds all of
    /// it, so its view never runs past the copy.
    #[test]
    fn a_range_past_a_windows_end_gets_a_longer_window() {
        if crate::host::start().is_err() {
            eprintln!("no card: skipped");
            return;
        }
        let len = 3 * WINDOW;
        // SAFETY: fresh memory standing in for title memory.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        assert_ne!(base, 0);
        let window_start = base.next_multiple_of(WINDOW);
        let at = window_start + WINDOW - 0x10000;
        let short = find(at).expect("a window");
        assert_eq!(short.start + short.len, window_start + WINDOW);
        let long = find_span(at, 0x4b000).expect("a longer window");
        assert!(long.start <= at && at + 0x4b000 <= long.start + long.len, "{:#x}+{:#x}", long.start, long.len);
        // The longer one is the window from then on.
        assert!(Arc::ptr_eq(&find(at).expect("a window"), &long));
        drop((short, long));
        // SAFETY: our own allocation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
