//! Opt-in warm-up of the NVIDIA driver's shader cache (DXCache) views at
//! startup, on Windows (`CMAC_DRIVER_WARM=1`; off unless asked for).
//!
//! What (2026-12-17): once, at the end of preparation, a below-normal
//! background thread looks for the DXCache file views the driver has mapped
//! into this process and asks the system to read a strictly bounded sample of
//! them into memory with `PrefetchVirtualMemory`: the head of each view, then
//! evenly spaced pieces, at most [`BUDGET`] bytes in all, within [`DEADLINE`].
//!
//! Why: the driver reads its cache through these views. On a cold file cache
//! (after a reboot, or after the system dropped the file's pages) its first
//! reads fault the pages in from disk one at a time while the first pipelines
//! are created. A prefetch issues the same reads ahead, in large requests.
//!
//! The case: startup hitches during the first pipeline creations on NVIDIA
//! under Windows with a large DXCache and a cold file cache.
//!
//! How it stays cautious:
//! - Only views of this process whose mapped file is under
//!   `\NVIDIA\DXCache\` and that are mapped data files are touched.
//! - Nothing is read or written from user mode: the prefetch is a kernel
//!   request on an address range, so there are no user-mode faults, no SEH
//!   and no dereference of memory that can be unmapped underneath us. Each
//!   piece is checked to still be the same view (allocation and file name)
//!   just before it is requested.
//! - No working-set trim, no unlock, no eviction, no file system edits.
//! - A pressure guard ([`room`]) caps the bytes by the free physical memory
//!   and stops before any piece that would cross the floor or when the
//!   system's memory load is high. A deadline and a slow-disk stop bound the
//!   time. Under Wine nothing is done (Windows' own driver only).
//! - If the driver has not mapped its cache yet, a few looks are taken and
//!   then the thread ends; nothing forces a mapping (no probe compile).
//!
//! Credit: the view discovery and revalidation ([`query`], [`mapped_path`],
//! [`allocation_info`], [`allocation_end`], [`skip_allocation`],
//! [`walk_allocation`], [`allocation_span`], [`scan_region`], [`find`],
//! [`view_len`], [`covers_piece`], [`still_view`], [`is_driver_cache`]) and
//! several tests are adapted from vodka v0.7.7 (tag 6a4f304,
//! GPL-3.0-or-later), `drivercache.rs`, whose own `warm_at_startup` maps the
//! cache by a probe compile and then trims it. This file keeps that name and
//! the discovery, and replaces the trim with a bounded prefetch. API
//! behaviour per Microsoft's Win32 documentation of `PrefetchVirtualMemory`,
//! `QueryVirtualMemoryInformation`, `GetMappedFileNameW` and
//! `GlobalMemoryStatusEx`. 2026-12-17.

use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::Memory::WIN32_MEMORY_REGION_INFORMATION;

const PAGE: usize = 4096;
/// One prefetch request (new, 2026-12-17).
const PIECE: usize = 4 << 20;
/// Bytes from the start of each view taken first (new, 2026-12-17).
const HEAD: usize = 16 << 20;
/// Most bytes requested in all, before the pressure guard (new, 2026-12-17).
const BUDGET: u64 = 256 << 20;
/// Smallest file view taken as a cache (vodka v0.7.7 `find`).
const MIN_CACHE_REGION: usize = 4 << 20;
/// Most views kept from one scan (new, 2026-12-17).
const MOST_VIEWS: usize = 16;
/// Looks for a mapped cache, and the gap between them (new, 2026-12-17).
const LOOKS: u32 = 4;
const LOOK_GAP: Duration = Duration::from_millis(1500);
/// The whole warm, from the thread's start (new, 2026-12-17).
const DEADLINE: Duration = Duration::from_secs(10);
/// One scan of the address space (new, 2026-12-17).
const SCAN_LIMIT: Duration = Duration::from_secs(2);
/// A piece slower than this means a busy or slow disk: stop (new, 2026-12-17).
const SLOW_PIECE: Duration = Duration::from_millis(250);
/// Pause between pieces (as vodka v0.7.7 `take_out` pauses between pieces).
const PIECE_GAP: Duration = Duration::from_millis(2);
/// Free physical memory always left alone: the larger of this and an eighth
/// of the RAM (new, 2026-12-17).
const FLOOR_LEAST: u64 = 2 << 30;
/// Memory load (percent) at or above which nothing is requested (new, 2026-12-17).
const LOAD_MOST: u32 = 85;

/// Whether a `CMAC_DRIVER_WARM` value asks for the warm: `1` only, with the
/// spaces around it gone (cmd keeps one after `set X=1 && ...`). New,
/// 2026-12-17; opt-in, so unset or anything else leaves startup as before.
fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Warms the driver's shader cache views once, in the background, when
/// `CMAC_DRIVER_WARM=1`. Returns at once. New, 2026-12-17 (same name as
/// vodka v0.7.7's, which trims instead; see the module comment).
pub(crate) fn warm_at_startup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if !asked(std::env::var("CMAC_DRIVER_WARM").ok().as_deref()) {
            return;
        }
        if on_wine() {
            tracing::info!("driver shader cache warm: skipped under Wine (CMAC_DRIVER_WARM=1)");
            return;
        }
        if let Err(error) = std::thread::Builder::new().name("cmac-driver-warm".into()).spawn(run) {
            tracing::warn!(%error, "driver shader cache warm: could not start (CMAC_DRIVER_WARM=1)");
        }
    });
}

/// The warm thread (new, 2026-12-17).
fn run() {
    lower_priority();
    let started = Instant::now();
    let deadline = started + DEADLINE;
    let mut looks = 0u32;
    let mut scan_cut = false;
    let mut views = Vec::new();
    while looks < LOOKS && Instant::now() < deadline {
        if looks > 0 {
            std::thread::sleep(LOOK_GAP);
        }
        looks += 1;
        let (found, complete) = find(Instant::now() + SCAN_LIMIT);
        scan_cut |= !complete;
        if !found.is_empty() {
            views = found;
            break;
        }
    }
    if views.is_empty() {
        tracing::info!(
            looks,
            scan_cut,
            elapsed_ms = started.elapsed().as_millis(),
            "driver shader cache warm: no NVIDIA DXCache view mapped; nothing warmed"
        );
        return;
    }
    let mapped_mb = views.iter().map(|v| v.len as u64).sum::<u64>() >> 20;
    let before = memory();
    let budget = before.map_or(0, room).min(BUDGET);
    let lens: Vec<usize> = views.iter().map(|v| v.len).collect();
    let plan = plan_pieces(&lens, budget);
    let planned_mb = plan.iter().map(|p| p.len as u64).sum::<u64>() >> 20;
    let (tally, stop) = match before {
        None => (Tally::default(), Stop::NoFigures),
        Some(_) if budget == 0 => (Tally::default(), Stop::Pressure),
        Some(_) => execute(
            &plan,
            deadline,
            Instant::now,
            |len| memory().is_some_and(|m| room(m) >= len as u64),
            |p| warm_piece(&views[p.view], p.offset, p.len),
            std::thread::sleep,
        ),
    };
    let after = memory();
    tracing::info!(
        looks, scan_cut, views = views.len(), mapped_mb, budget_mb = budget >> 20, planned_mb,
        warmed_mb = tally.warmed >> 20, pieces = tally.pieces, skipped = tally.skipped,
        refused = tally.refused, stop = ?stop,
        avail_mb_before = before.map(|m| m.avail >> 20), load_before = before.map(|m| m.load),
        avail_mb_after = after.map(|m| m.avail >> 20), load_after = after.map(|m| m.load),
        elapsed_ms = started.elapsed().as_millis(),
        "driver shader cache warm (CMAC_DRIVER_WARM=1)"
    );
}

/// Below normal, so the warm yields to the title's own threads (new, 2026-12-17).
fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: the pseudo-handle of this thread, which this module started.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Whether this runs under Wine, by ntdll's `wine_get_version` export. Local,
/// since this file uses nothing outside it (new, 2026-12-17; vodka v0.7.7
/// leaves its fast region query off under Wine as well).
fn on_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    static WINE: OnceLock<bool> = OnceLock::new();
    *WINE.get_or_init(|| {
        // SAFETY: looks up an export of ntdll, always loaded; nothing is called.
        unsafe {
            let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
            !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
        }
    })
}

// ---- Pressure guard (new, 2026-12-17) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Memory {
    /// Available physical bytes (free, zeroed and standby).
    avail: u64,
    total: u64,
    /// Percent of physical memory in use.
    load: u32,
}

fn memory() -> Option<Memory> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut s = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid out structure with its length set, as the call requires.
    (unsafe { GlobalMemoryStatusEx(&mut s) } != 0).then_some(Memory {
        avail: s.ullAvailPhys,
        total: s.ullTotalPhys,
        load: s.dwMemoryLoad,
    })
}

/// Bytes the warm may still bring in: a quarter of what is available above
/// the floor (the larger of [`FLOOR_LEAST`] and an eighth of the RAM), and
/// nothing at or above [`LOAD_MOST`] percent load.
fn room(m: Memory) -> u64 {
    if m.load >= LOAD_MOST {
        return 0;
    }
    let floor = FLOOR_LEAST.max(m.total / 8);
    m.avail.saturating_sub(floor) / 4
}

// ---- Bounded sampling (new, 2026-12-17) ----

/// `len` bytes at `offset` into view number `view`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    view: usize,
    offset: usize,
    len: usize,
}

/// The pieces to request, at most `budget` bytes, page aligned, each inside
/// its view and at most [`PIECE`] long: first the [`HEAD`] of every view,
/// then evenly spaced pieces past the heads, shared by the views' sizes.
/// The cache's file format is not known here, so this is a sample, not a
/// map of what the driver will read.
fn plan_pieces(lens: &[usize], budget: u64) -> Vec<Piece> {
    let mut left = usize::try_from(budget).unwrap_or(usize::MAX) & !(PAGE - 1);
    let mut out = Vec::new();
    for (view, &len) in lens.iter().enumerate() {
        let head = (len & !(PAGE - 1)).min(HEAD);
        let mut offset = 0;
        while offset < head && left > 0 {
            let n = PIECE.min(head - offset).min(left);
            out.push(Piece {
                view,
                offset,
                len: n,
            });
            offset += n;
            left -= n;
        }
    }
    let tails: Vec<usize> = lens
        .iter()
        .map(|&len| (len & !(PAGE - 1)).saturating_sub(HEAD))
        .collect();
    let total: u128 = tails.iter().map(|&t| t as u128).sum();
    let samples = left / PIECE;
    if total == 0 || samples == 0 {
        return out;
    }
    for (view, &tail) in tails.iter().enumerate() {
        // Floors, so the shares never add up to more than `samples`.
        let share = (samples as u128 * tail as u128 / total) as usize;
        let count = share.min(tail / PIECE);
        if count == 0 {
            continue;
        }
        // At least PIECE (count <= tail / PIECE) and page aligned, so the
        // pieces neither overlap nor pass the view's end.
        let stride = (tail / count) & !(PAGE - 1);
        for i in 0..count {
            out.push(Piece {
                view,
                offset: HEAD + i * stride,
                len: PIECE,
            });
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Warm {
    /// Requested.
    Done,
    /// No longer that view (or out of range): not requested.
    Skipped,
    /// The system refused the request.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Done,
    Deadline,
    Pressure,
    Slow,
    Refused,
    NoFigures,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally {
    warmed: u64,
    pieces: u32,
    skipped: u32,
    refused: u32,
}

/// Requests the plan's pieces in order, stopping at the deadline, before a
/// piece the pressure guard has no room for, after a slow piece, or at the
/// first refusal. The clock, guard, request and pause are passed in for tests.
fn execute(
    plan: &[Piece],
    deadline: Instant,
    mut now: impl FnMut() -> Instant,
    mut has_room: impl FnMut(usize) -> bool,
    mut warm: impl FnMut(&Piece) -> Warm,
    mut pause: impl FnMut(Duration),
) -> (Tally, Stop) {
    let mut tally = Tally::default();
    for piece in plan {
        if now() >= deadline {
            return (tally, Stop::Deadline);
        }
        if !has_room(piece.len) {
            return (tally, Stop::Pressure);
        }
        let began = now();
        let result = warm(piece);
        let took = now().saturating_duration_since(began);
        match result {
            Warm::Done => {
                tally.warmed += piece.len as u64;
                tally.pieces += 1;
            }
            Warm::Skipped => tally.skipped += 1,
            Warm::Refused => {
                tally.refused += 1;
                return (tally, Stop::Refused);
            }
        }
        if took > SLOW_PIECE {
            return (tally, Stop::Slow);
        }
        pause(PIECE_GAP);
    }
    (tally, Stop::Done)
}

/// Requests `[base + offset, base + offset + len)` of `view` with
/// `PrefetchVirtualMemory`, only while that range is still the same view of
/// the same file (as vodka v0.7.7 `take_out` checks each piece before it
/// trims). New, 2026-12-17.
fn warm_piece(view: &CacheView, offset: usize, len: usize) -> Warm {
    use windows_sys::Win32::System::Memory::{PrefetchVirtualMemory, WIN32_MEMORY_RANGE_ENTRY};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let Some(at) = view.base.checked_add(offset) else {
        return Warm::Skipped;
    };
    let Some(last) = at.checked_add(len).and_then(|end| end.checked_sub(1)) else {
        return Warm::Skipped;
    };
    if len == 0
        || offset.checked_add(len).is_none_or(|end| end > view.len)
        || !still_view(view, at, last)
        || mapped_path(at).as_deref() != Some(view.path.as_str())
    {
        return Warm::Skipped;
    }
    let entry = WIN32_MEMORY_RANGE_ENTRY {
        VirtualAddress: at as *mut _,
        NumberOfBytes: len,
    };
    // SAFETY: one valid entry for our own process. The call only asks the
    // memory manager to read the range's backing file in; it reads and writes
    // nothing through these addresses in user mode, so a view unmapped since
    // the check above makes it fail or read some other file's pages, never
    // fault. No flags.
    if unsafe { PrefetchVirtualMemory(GetCurrentProcess(), 1, &entry, 0) } != 0 {
        Warm::Done
    } else {
        Warm::Refused
    }
}

// ---- View discovery (adapted from vodka v0.7.7 drivercache.rs) ----

#[derive(Clone, Debug, PartialEq, Eq)]
struct CacheView {
    base: usize,
    len: usize,
    path: String,
}

/// Whether a mapped file is the driver's shader cache, by its path as the
/// system gives it (`\Device\HarddiskVolumeN\...\NVIDIA\DXCache\x.nvph`).
/// From vodka v0.7.7 `is_driver_cache`, unchanged.
fn is_driver_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\nvidia\\dxcache\\")
}

/// From vodka v0.7.7 `query`, unchanged.
fn query(at: usize) -> Option<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0).then_some(m)
}

/// From vodka v0.7.7 `mapped_path`, unchanged.
fn mapped_path(at: usize) -> Option<String> {
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut name = [0u16; 1024];
    // SAFETY: queries a mapping in this process and writes at most name.len() words.
    let n = unsafe {
        K32GetMappedFileNameW(
            GetCurrentProcess(),
            at as *const _,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    (n > 0 && (n as usize) < name.len()).then(|| String::from_utf16_lossy(&name[..n as usize]))
}

/// The whole allocation containing `at`, even across protection changes.
/// From vodka v0.7.7 `allocation_info`; changed 2026-12-17 to use this
/// file's [`on_wine`] instead of the host module's.
fn allocation_info(at: usize) -> Option<WIN32_MEMORY_REGION_INFORMATION> {
    use std::ffi::c_void;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Memory::MemoryRegionInfo;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    type Query = unsafe extern "system" fn(
        *mut c_void,
        *const c_void,
        i32,
        *mut c_void,
        usize,
        *mut usize,
    ) -> i32;
    static API: OnceLock<Option<Query>> = OnceLock::new();
    let query = API.get_or_init(|| {
        if on_wine() {
            return None;
        }
        // SAFETY: the memory API set resolves to an already loaded system
        // module. The signature matches QueryVirtualMemoryInformation.
        unsafe {
            let module = GetModuleHandleA(c"api-ms-win-core-memory-l1-1-4.dll".as_ptr().cast());
            if module.is_null() {
                return None;
            }
            let proc = GetProcAddress(module, c"QueryVirtualMemoryInformation".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                Query,
            >(proc))
        }
    });
    let query = query.as_ref()?;

    let mut info = WIN32_MEMORY_REGION_INFORMATION::default();
    // SAFETY: the query inspects our own address space and fills the
    // supplied structure. The allocation can disappear between queries.
    let ok = unsafe {
        query(
            GetCurrentProcess(),
            at as *const _,
            MemoryRegionInfo,
            std::ptr::from_mut(&mut info).cast(),
            size_of_val(&info),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(info)
}

/// From vodka v0.7.7 `allocation_end`, unchanged.
fn allocation_end(base: usize, from: usize) -> Option<usize> {
    let info = allocation_info(base)?;
    let end = base.checked_add(info.RegionSize)?;
    (info.AllocationBase as usize == base && end >= from && end.is_multiple_of(PAGE)).then_some(end)
}

/// Skip the allocation in one query where possible, falling back to
/// galloping and binary search with `VirtualQuery` from `from`.
/// From vodka v0.7.7 `skip_allocation`, unchanged.
fn skip_allocation(alloc_base: usize, from: usize) -> usize {
    allocation_end(alloc_base, from).unwrap_or_else(|| walk_allocation(alloc_base, from))
}

/// From vodka v0.7.7 `walk_allocation`, unchanged.
fn walk_allocation(alloc_base: usize, from: usize) -> usize {
    let mut lo = from;
    let mut step = 64usize << 10;
    let mut hi: Option<usize> = None;
    while let Some(probe) = lo.checked_add(step) {
        if let Some(m) = query(probe)
            && m.AllocationBase as usize == alloc_base
        {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            step = step.saturating_mul(2).min(1usize << 30);
        } else {
            hi = Some(probe);
            break;
        }
    }
    let Some(mut hi) = hi else {
        return lo;
    };
    while lo < hi {
        let mid = lo + ((hi - lo) / 2);
        let aligned = mid & !(PAGE - 1);
        if aligned <= lo {
            if let Some(m) = query(lo)
                && m.AllocationBase as usize == alloc_base
            {
                lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            }
            break;
        }
        if let Some(m) = query(aligned)
            && m.AllocationBase as usize == alloc_base
        {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        } else {
            hi = aligned;
        }
    }
    lo
}

// memoryapi.h: MappedDataFile is the second bit, independent of other attributes.
// (vodka v0.7.7.)
const MAPPED_DATA_FILE: u32 = 1 << 1;

/// The complete extent of the allocation at `at` and whether it is a mapped
/// data file. From vodka v0.7.7 `allocation_span`, unchanged.
fn allocation_span(at: usize, info: &WIN32_MEMORY_REGION_INFORMATION) -> Option<(usize, bool)> {
    let end = at.checked_add(info.RegionSize)?;
    if at == 0 || info.AllocationBase as usize != at || end <= at || !end.is_multiple_of(PAGE) {
        return None;
    }
    // SAFETY: the query initializes this union. All bit patterns are valid u32s.
    let flags = unsafe { info.Anonymous.Flags };
    Some((end, flags & MAPPED_DATA_FILE != 0))
}

/// From vodka v0.7.7 `scan_region`, unchanged.
fn scan_region(at: usize) -> Option<(usize, bool)> {
    use windows_sys::Win32::System::Memory::MEM_MAPPED;
    if let Some(span) = allocation_info(at).and_then(|info| allocation_span(at, &info)) {
        return Some(span);
    }
    let m = query(at)?;
    let base = m.BaseAddress as usize;
    let alloc = m.AllocationBase as usize;
    let next = base.checked_add(m.RegionSize)?;
    if alloc == 0 {
        return Some((next, false));
    }
    if m.Type == MEM_MAPPED && alloc == base && base == at {
        let len = view_len(base);
        return if len == 0 {
            Some((next, false))
        } else {
            Some((base.checked_add(len)?, true))
        };
    }
    Some((skip_allocation(alloc, next), false))
}

/// The views of the driver's shader cache in this process, and whether the
/// scan went to the end. From vodka v0.7.7 `find`; changed 2026-12-17 to
/// stop at `limit` or after [`MOST_VIEWS`] views (returning `false`), and to
/// leave out vodka's mapped-size counter (reported by [`run`] instead).
fn find(limit: Instant) -> (Vec<CacheView>, bool) {
    let mut views = Vec::new();
    let mut at = 0usize;
    let mut steps = 0u32;
    while let Some((end, file)) = scan_region(at) {
        if end <= at {
            break;
        }
        let len = end - at;
        if file
            && len >= MIN_CACHE_REGION
            && let Some(path) = mapped_path(at).filter(|p| is_driver_cache(p))
        {
            views.push(CacheView {
                base: at,
                len,
                path,
            });
            if views.len() >= MOST_VIEWS {
                return (views, false);
            }
        }
        at = end;
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(128) {
            if Instant::now() >= limit {
                return (views, false);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    (views, true)
}

/// The length of the view at `base`. From vodka v0.7.7 `view_len`, unchanged.
fn view_len(base: usize) -> usize {
    let Some(m) = query(base) else {
        return 0;
    };
    if m.AllocationBase as usize != base {
        return 0;
    }
    let end = skip_allocation(base, (m.BaseAddress as usize).saturating_add(m.RegionSize));
    end.saturating_sub(base)
}

/// A single allocation snapshot must cover both endpoints of `[at, last]`.
/// From vodka v0.7.7 `covers_piece`, unchanged.
fn covers_piece(
    view: &CacheView,
    at: usize,
    last: usize,
    info: &WIN32_MEMORY_REGION_INFORMATION,
) -> bool {
    // SAFETY: the query initialized the union; all bit patterns are valid u32s.
    let flags = unsafe { info.Anonymous.Flags };
    flags & MAPPED_DATA_FILE != 0
        && info.AllocationBase as usize == view.base
        && info.RegionSize == view.len
        && view.base <= at
        && at <= last
        && view
            .base
            .checked_add(info.RegionSize)
            .is_some_and(|end| last < end)
}

/// From vodka v0.7.7 `still_view`, unchanged.
fn still_view(view: &CacheView, at: usize, last: usize) -> bool {
    if let Some(info) = allocation_info(at) {
        return covers_piece(view, at, last, &info);
    }
    // Wine, older Windows, or a failed query. Never retry a known mismatch.
    [at, last].into_iter().all(|addr| {
        query(addr).is_some_and(|m| {
            m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED
                && m.AllocationBase as usize == view.base
        })
    })
}

#[cfg(test)]
mod tests {
    //! New tests 2026-12-17; those marked "vodka" are adapted from vodka
    //! v0.7.7 (tag 6a4f304, GPL-3.0-or-later) `drivercache.rs`. None maps a
    //! cache, changes a working set, or touches memory it did not map itself.
    use super::*;
    use std::cell::Cell;

    const MIB: usize = 1 << 20;
    const GIB: u64 = 1 << 30;

    #[test]
    fn the_warm_is_off_unless_asked_for() {
        assert!(!asked(None));
        for off in ["", "0", "on", "true", "2", "01"] {
            assert!(!asked(Some(off)), "{off:?}");
        }
        for on in ["1", " 1", "1 "] {
            assert!(asked(Some(on)), "{on:?}");
        }
    }

    #[test]
    fn names_the_driver_cache() {
        // 2026-12-17. Use a neutral device path for vodka’s case-insensitive
        // cache directory test. No account or real cache file is needed.
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\CacheRoot\NVIDIA\DXCache\408da91c.nvph"
        ));
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\CacheRoot\NVIDIA\DxCache\0002a91c.nvph"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\CacheRoot\D3DSCache\31ef\a.dxcache-shm"
        ));
    }

    #[test]
    fn the_guard_leaves_the_floor_and_a_loaded_system_alone() {
        let m = Memory {
            avail: 20 * GIB,
            total: 32 * GIB,
            load: 40,
        };
        assert_eq!(
            room(m),
            (20 * GIB - 4 * GIB) / 4,
            "an eighth of 32 GiB is the floor"
        );
        assert_eq!(
            room(Memory {
                avail: 3 * GIB,
                total: 8 * GIB,
                load: 60
            }),
            GIB / 4,
            "2 GiB floor"
        );
        assert_eq!(
            room(Memory {
                avail: GIB,
                total: 8 * GIB,
                load: 60
            }),
            0,
            "under the floor"
        );
        assert_eq!(
            room(Memory {
                load: LOAD_MOST,
                ..m
            }),
            0,
            "loaded"
        );
        assert_eq!(
            room(Memory {
                avail: 0,
                total: 0,
                load: 0
            }),
            0
        );
    }

    fn check(plan: &[Piece], lens: &[usize], budget: u64) {
        let total: u64 = plan.iter().map(|p| p.len as u64).sum();
        assert!(total <= budget, "{total} > {budget}");
        for (i, p) in plan.iter().enumerate() {
            assert!(
                p.len > 0 && p.len <= PIECE && p.len.is_multiple_of(PAGE),
                "{p:?}"
            );
            assert!(
                p.offset.is_multiple_of(PAGE) && p.offset + p.len <= lens[p.view],
                "{p:?}"
            );
            for q in &plan[i + 1..] {
                let apart = q.view != p.view
                    || q.offset >= p.offset + p.len
                    || p.offset >= q.offset + q.len;
                assert!(apart, "{p:?} overlaps {q:?}");
            }
        }
    }

    #[test]
    fn nothing_is_planned_without_a_budget_or_a_page() {
        assert!(plan_pieces(&[1 << 30], 0).is_empty());
        assert!(plan_pieces(&[1 << 30], PAGE as u64 - 1).is_empty());
        assert!(plan_pieces(&[PAGE - 1], BUDGET).is_empty());
        assert!(plan_pieces(&[], BUDGET).is_empty());
    }

    #[test]
    fn a_small_view_is_taken_whole_and_once() {
        let lens = [6 * MIB + 100];
        let plan = plan_pieces(&lens, BUDGET);
        assert_eq!(
            plan,
            [
                Piece {
                    view: 0,
                    offset: 0,
                    len: PIECE
                },
                Piece {
                    view: 0,
                    offset: PIECE,
                    len: 2 * MIB
                },
            ]
        );
        check(&plan, &lens, BUDGET);
    }

    #[test]
    fn a_tiny_budget_takes_part_of_the_first_head() {
        let plan = plan_pieces(&[1 << 30, 1 << 30], 3 * PAGE as u64 + 5);
        assert_eq!(
            plan,
            [Piece {
                view: 0,
                offset: 0,
                len: 3 * PAGE
            }]
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn large_views_get_heads_then_samples_by_size_within_the_budget() {
        let lens = [16usize << 30, 1 << 30, 5 * MIB];
        let plan = plan_pieces(&lens, BUDGET);
        check(&plan, &lens, BUDGET);
        // Heads first, in view order.
        let heads: Vec<_> = plan.iter().take_while(|p| p.offset < HEAD).collect();
        assert_eq!(heads.len(), 4 + 4 + 2);
        assert!(heads.windows(2).all(|w| w[0].view <= w[1].view));
        // Samples past the heads, more for the larger view, evenly spaced.
        let samples = |view| {
            plan.iter()
                .filter(|p| p.view == view && p.offset >= HEAD)
                .count()
        };
        assert!(samples(0) > samples(1) && samples(1) > 0 && samples(2) == 0);
        // The heads took 16 + 16 + 5 MiB.
        assert!(samples(0) + samples(1) <= (BUDGET as usize - 37 * MIB) / PIECE);
        let first: Vec<_> = plan
            .iter()
            .filter(|p| p.view == 0 && p.offset >= HEAD)
            .collect();
        let stride = first[1].offset - first[0].offset;
        assert!(
            stride >= PIECE
                && first
                    .windows(2)
                    .all(|w| w[1].offset - w[0].offset == stride)
        );
    }

    fn clock() -> (Cell<Instant>, Instant) {
        let start = Instant::now();
        (Cell::new(start), start)
    }

    fn pieces(n: usize) -> Vec<Piece> {
        (0..n)
            .map(|i| Piece {
                view: 0,
                offset: i * PIECE,
                len: PIECE,
            })
            .collect()
    }

    #[test]
    fn execute_requests_every_piece_when_nothing_stops_it() {
        let (now, start) = clock();
        let mut pauses = 0;
        let (tally, stop) = execute(
            &pieces(3),
            start + DEADLINE,
            || now.get(),
            |_| true,
            |_| Warm::Done,
            |_| pauses += 1,
        );
        assert_eq!(stop, Stop::Done);
        assert_eq!(
            tally,
            Tally {
                warmed: 3 * PIECE as u64,
                pieces: 3,
                skipped: 0,
                refused: 0
            }
        );
        assert_eq!(pauses, 3);
    }

    #[test]
    fn execute_stops_at_the_deadline_pressure_a_slow_piece_or_a_refusal() {
        let (now, start) = clock();
        let step = |d: Duration| now.set(now.get() + d);
        // A piece and its pause take 1.5 s: the second would start at the deadline.
        let (tally, stop) = execute(
            &pieces(4),
            start + Duration::from_millis(1500),
            || now.get(),
            |_| true,
            |_| {
                step(Duration::from_millis(100));
                Warm::Done
            },
            |_| step(Duration::from_millis(1400)),
        );
        assert_eq!((tally.pieces, stop), (1, Stop::Deadline));

        let (now, start) = clock();
        // Room for one piece only.
        let mut room = 2;
        let (tally, stop) = execute(
            &pieces(4),
            start + DEADLINE,
            || now.get(),
            |_| {
                room -= 1;
                room > 0
            },
            |_| Warm::Done,
            |_| {},
        );
        assert_eq!((tally.pieces, stop), (1, Stop::Pressure));

        let (now, start) = clock();
        let (tally, stop) = execute(
            &pieces(4),
            start + DEADLINE,
            || now.get(),
            |_| true,
            |_| {
                now.set(now.get() + SLOW_PIECE + Duration::from_millis(1));
                Warm::Done
            },
            |_| {},
        );
        assert_eq!((tally.pieces, stop), (1, Stop::Slow));

        let (now, start) = clock();
        let mut n = 0;
        let (tally, stop) = execute(
            &pieces(4),
            start + DEADLINE,
            || now.get(),
            |_| true,
            |_| {
                n += 1;
                [Warm::Skipped, Warm::Done, Warm::Refused][n - 1]
            },
            |_| {},
        );
        assert_eq!(stop, Stop::Refused);
        assert_eq!(
            tally,
            Tally {
                warmed: PIECE as u64,
                pieces: 1,
                skipped: 1,
                refused: 1
            }
        );
    }

    #[test]
    fn a_piece_past_the_view_or_the_address_space_is_skipped() {
        // Synthetic views: rejected before any system call.
        let view = CacheView {
            base: usize::MAX - PAGE + 1,
            len: PIECE + PAGE,
            path: String::new(),
        };
        assert_eq!(warm_piece(&view, PAGE, PIECE), Warm::Skipped);
        let view = CacheView {
            base: 1 << 20,
            len: PIECE,
            path: String::new(),
        };
        assert_eq!(warm_piece(&view, PAGE, PIECE), Warm::Skipped);
        assert_eq!(warm_piece(&view, 0, 0), Warm::Skipped);
    }

    #[test]
    fn skips_a_partly_committed_reservation_without_crossing_its_end() {
        // vodka; plus: a private reservation is never warmed.
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let size = 32 * PAGE;
        // SAFETY: reserve private pages and commit only the first one.
        let ptr = unsafe { VirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE, PAGE_READWRITE) };
        assert!(!ptr.is_null());
        let base = ptr as usize;
        // SAFETY: the first page lies in our reservation.
        let committed = unsafe { VirtualAlloc(ptr, PAGE, MEM_COMMIT, PAGE_READWRITE) };
        let from = base + PAGE;
        let walked = walk_allocation(base, from);
        let skipped = skip_allocation(base, from);
        let scanned = scan_region(base);
        let private = CacheView {
            base,
            len: size,
            path: String::new(),
        };
        let mistaken_for_file = still_view(&private, from, base + size - 1);
        let warmed = warm_piece(&private, 0, PAGE);
        // SAFETY: release the whole reservation by its original base.
        unsafe { VirtualFree(ptr, 0, MEM_RELEASE) };
        assert_eq!(committed, ptr);
        assert_eq!(walked, base + size);
        assert_eq!(skipped, walked);
        assert_eq!(scanned, Some((walked, false)));
        assert!(!mistaken_for_file);
        assert_eq!(warmed, Warm::Skipped);
    }

    #[cfg(windows)]
    #[test]
    fn warms_only_a_view_that_is_still_the_same_file() {
        // vodka (the mapping); the warm checks are new. A separate read-only
        // view of the first four pages of this test binary, made here.
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
        };
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let len = PAGE * 4;
        // SAFETY: the file stays open through creation, and the mapped view
        // holds a reference to the mapping after the handle is closed.
        let mapped = unsafe {
            let handle = CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            );
            assert!(!handle.is_null());
            let mapped = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, len);
            CloseHandle(handle);
            mapped
        };
        let base = mapped.Value as usize;
        assert_ne!(base, 0);
        let path = mapped_path(base).unwrap_or_default();
        let view = CacheView {
            base,
            len,
            path: path.clone(),
        };
        let span = scan_region(base);
        let valid = still_view(&view, base + PAGE, base + len - 1);
        let warmed = warm_piece(&view, PAGE, 2 * PAGE);
        let other = warm_piece(
            &CacheView {
                path: format!("{path}x"),
                ..view.clone()
            },
            0,
            PAGE,
        );
        // SAFETY: the test owns this view and no longer uses it.
        unsafe { UnmapViewOfFile(mapped) };
        let gone = warm_piece(&view, 0, PAGE);
        assert!(!path.is_empty());
        assert!(!is_driver_cache(&path));
        assert_eq!(span, Some((base + len, true)));
        assert!(valid);
        assert_eq!(warmed, Warm::Done);
        assert_eq!(other, Warm::Skipped);
        assert_eq!(gone, Warm::Skipped);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn checks_both_endpoints_and_identity_of_large_file_views() {
        // vodka. Synthetic metadata only.
        let base = 1usize << 36;
        let len = 16usize << 30;
        let end = base + len;
        let view = CacheView {
            base,
            len,
            path: String::new(),
        };
        let mut info = WIN32_MEMORY_REGION_INFORMATION {
            AllocationBase: base as *mut _,
            RegionSize: len,
            ..Default::default()
        };
        info.Anonymous.Flags = 0b10;
        assert!(covers_piece(&view, base, end - 1, &info));
        info.Anonymous.Flags = 0b1000_0010;
        assert_eq!(allocation_span(base, &info), Some((end, true)));
        assert_eq!(allocation_span(base + PAGE, &info), None);
        let mut fake = info;
        fake.RegionSize = 0;
        assert_eq!(allocation_span(base, &fake), None);
        fake.RegionSize = usize::MAX;
        assert_eq!(allocation_span(base, &fake), None);
        assert!(!covers_piece(&view, base - PAGE, base, &info));
        assert!(!covers_piece(&view, end - PAGE, end, &info));
        info.AllocationBase = (base + PAGE) as *mut _;
        assert!(!covers_piece(
            &view,
            base + PIECE,
            base + 2 * PIECE - 1,
            &info
        ));
        info.AllocationBase = base as *mut _;
        for flags in [0, 1, 4, 8, 16] {
            info.Anonymous.Flags = flags;
            assert!(!covers_piece(&view, base, base + PIECE - 1, &info));
        }
    }

    #[test]
    fn a_scan_returns_only_driver_cache_views_within_its_limit() {
        // Read-only: queries this test process's address space.
        let began = Instant::now();
        let (views, _) = find(began + SCAN_LIMIT);
        assert!(began.elapsed() < SCAN_LIMIT + Duration::from_secs(1));
        assert!(views.len() <= MOST_VIEWS);
        for v in &views {
            assert!(
                is_driver_cache(&v.path) && v.len >= MIN_CACHE_REGION,
                "{v:?}"
            );
        }
    }
}
