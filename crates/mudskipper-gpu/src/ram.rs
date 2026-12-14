//! The process's memory by owner, every ten seconds, in the log and the
//! recording (`RAM by owner`; the goal of 2026-12-10: at most 16 GB of the
//! process's commit, as the Series X has). On a thread of its own:
//!
//! - what the system counts for the process (its private commit, the shared
//!   commit of the sections it made, working set and of it the private part)
//!   and for the PC (commit in use and its limit, physical memory free);
//! - a walk of the process's address space (`VirtualQuery`; `MUD_RAM_WALK=0`
//!   leaves it out): its committed memory in the title's reservations (as
//!   `mudskipper_hle`'s xmem tells them, `crate::reservations`; an address
//!   belongs to the smallest that holds it) by the kind the title asked for
//!   (memory its GPU reaches write-combined, other memory its GPU reaches,
//!   its CPU's alone: the console's GPU bits in the protection), private or
//!   views of physical pages, and what is reserved there and not committed;
//!   images; the rest, private or mapped;
//! - of the rest, what the layer knows: the heaps (`HeapSummary`: the
//!   process heap, where Rust's blocks under 1 MiB went before mimalloc and
//!   go with `MUD_MIMALLOC=0`, and every other heap: the title's own, the
//!   driver's), mimalloc's committed memory (`crate::bigalloc`, since
//!   2026-12-13: Rust's blocks under 1 MiB, the title's `XMemAlloc` among
//!   them; its own count, read without a lock, so in every line), Rust's big
//!   blocks (`crate::bigalloc`:
//!   DirectStorage's read buffers, the translating threads' maps), the PC's
//!   memory our D3D12 buffers take (`crate::ledger`'s makers: upload,
//!   shared: the copies' CPU sides and windows, read-back), which kind of
//!   memory those are (one small upload and one shared buffer made once and
//!   looked up), the title's physical pages (`crate::inplace`: sections made
//!   and their bytes), and the shader containers, translations and pipeline
//!   library's file (`crate::pipeline::kept`, inside the heap and the big
//!   blocks); "unknown" is the private rest none of those explains;
//! - the private rest by its regions' size and protection, and the share of
//!   each out of the working set: on this driver the card's own memory lies
//!   there too (its commit is the process's, never in the working set; in
//!   the user's Test 25, play-1796922293, the walk's private memory came to
//!   42,010 MB against a private commit of 41,915 with 18,908 of the card's,
//!   and "unknown" less the card's stayed at 3.4 to 6.6 GB through three
//!   runs), so the regions of a block's size stand beside our blocks of
//!   textures, windows and card sides, and the unknown is told again less
//!   the card's own memory in use.
//!
//! The title's reservations are never forgotten (a range it gave back counts
//! as its until something else is there). A walk that passes two seconds
//! stops where it is and says so.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Starts the thread, once.
pub(crate) fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new().name("mudskipper-ram-census".into()).spawn(|| {
        // (`MUD_CORE_RULES`: work ahead of need, on the slow cores.)
        crate::cores::ahead_of_need("mudskipper-ram-census");
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            // (`MUD_HEAP_OPTIMIZE`: the heaps' free memory given back first.)
            if let Some((ms, before, after)) = heap_optimize() {
                let mb = |b: u64| b >> 20;
                let text = format!(
                    "heaps optimised (MUD_HEAP_OPTIMIZE): {ms} ms; the private working set {} -> {} MB, the private commit {} -> {} MB",
                    mb(before.0),
                    mb(after.0),
                    mb(before.1),
                    mb(after.1),
                );
                tracing::info!("{text}");
                crate::overlay::recording_line(&text);
            }
            let text = line();
            tracing::info!("{text}");
            crate::overlay::recording_line(&text);
            // (Diagnostics builds, `MUD_HEAP_SITES`: whose our heap's blocks are.)
            #[cfg(feature = "diagnostics")]
            if let Some(sites) = crate::heapsites::line() {
                tracing::info!("{sites}");
                crate::overlay::recording_line(&sites);
            }
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "no thread for the RAM census");
    }
}

/// Whether the line walks the address space (`MUD_RAM_WALK`, on; `0` or
/// `off`: only the counters, no `VirtualQuery`, which takes the address
/// space's lock shared, region by region, and no `QueryWorkingSetEx` of the
/// sampled pages, which takes the working set's). `MUD_AB` can pick it
/// (2026-12-12: whether the walk is the freezes of 0.15-0.6 s every 10-12 s
/// in drive D, where no heap was summed).
fn walk_on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_RAM_WALK") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("MUD_RAM_WALK").as_deref().map(str::trim), Ok("0" | "off")))
}

/// What the system counts: the process's private commit, shared commit,
/// working set, private working set; the PC's commit in use, its limit and
/// the physical memory free (bytes).
#[derive(Default, Clone, Copy)]
struct Counted {
    private: u64,
    shared: u64,
    working: u64,
    private_working: u64,
    commit: u64,
    limit: u64,
    free: u64,
}

fn counted() -> Option<Counted> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION, PROCESS_MEMORY_COUNTERS,
        PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure (the larger form, as its
    // size says).
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) } != 0;
    if !ok {
        return None;
    }
    let mut p = PERFORMANCE_INFORMATION { cb: size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
    // SAFETY: a sized structure.
    let pc = unsafe { K32GetPerformanceInfo(&mut p, p.cb) } != 0;
    let page = if pc { p.PageSize as u64 } else { 0 };
    Some(Counted {
        private: c.PrivateUsage as u64,
        shared: c.SharedCommitUsage,
        working: c.WorkingSetSize as u64,
        private_working: c.PrivateWorkingSetSize as u64,
        commit: p.CommitTotal as u64 * page,
        limit: p.CommitLimit as u64 * page,
        free: p.PhysicalAvailable as u64 * page,
    })
}

/// The process's private commit and private working set (bytes; the latter
/// is Task Manager's "memory"), for the F1 panel (`crate::host::panel`,
/// 2026-12-13): one query of the process's counters, no walk.
pub(crate) fn private_and_working() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure (the larger form, as its
    // size says).
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) } != 0;
    ok.then_some((c.PrivateUsage as u64, c.PrivateWorkingSetSize as u64))
}

/// `MUD_HEAP_OPTIMIZE=<seconds>` (off by default; release builds too):
/// every so many seconds (on the census's ten-second beat) the system is
/// asked to give back what the process's heaps hold free
/// (`HeapSetInformation(NULL, HeapOptimizeResources)`: every heap's caches
/// emptied and its free pages decommitted), and the line says what it took
/// and the private working set and commit before and after
/// ([`heap_optimize`]). In play-1796954038 (`MUD_RAM_HEAPS=1`) our process
/// heap held 3,374 MB committed against 2,918 MB allocated.
fn heap_optimize_secs() -> u64 {
    static SECS: OnceLock<u64> = OnceLock::new();
    *SECS.get_or_init(|| heap_optimize_secs_of(std::env::var("MUD_HEAP_OPTIMIZE").ok().as_deref()))
}

/// [`heap_optimize_secs`] for the variable's text: unset, `0` or not a
/// number: 0 (off).
fn heap_optimize_secs_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// Asks the system to give back what every heap of the process holds free
/// (`HeapSetInformation(NULL, HeapOptimizeResources)`); whether it took it.
fn optimize_heaps_now() -> bool {
    use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    /// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`.
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    let info = Optimize { version: 1, flags: 0 };
    // SAFETY: every heap of the process (a null handle), and a sized
    // structure of the class's form.
    unsafe { HeapSetInformation(std::ptr::null_mut(), HeapOptimizeResources, (&raw const info).cast(), size_of::<Optimize>()) != 0 }
}

/// [`heap_optimize_secs`]'s call, if its time has come: milliseconds it
/// took, and (private working set, private commit) before and after.
fn heap_optimize() -> Option<(u64, (u64, u64), (u64, u64))> {
    let secs = heap_optimize_secs();
    if secs == 0 {
        return None;
    }
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(secs)) {
            return None;
        }
        *last = Some(std::time::Instant::now());
    }
    let look = || counted().map(|c| (c.private_working, c.private)).unwrap_or_default();
    let before = look();
    let began = std::time::Instant::now();
    if !optimize_heaps_now() {
        tracing::warn!(error = %std::io::Error::last_os_error(), "the heaps could not be optimised (MUD_HEAP_OPTIMIZE)");
        return None;
    }
    let ms = began.elapsed().as_millis() as u64;
    Some((ms, before, look()))
}

/// Whether the line sums the heaps (`MUD_RAM_HEAPS=1`; off by default):
/// `HeapSummary` holds each heap's lock while it walks it, and every thread
/// that allocates waits meanwhile (24 ms for a process heap of two million
/// small blocks, `tests::cost`, release, 2026-12-10; but 1.2-2.0 s in the
/// game's world, runs 2 and 3 of 2026-12-12: every list thread, the relay
/// and the submitting thread stood still that long every 10-12 s, the
/// screen with them). A probe for short runs only. `MUD_AB` can pick it.
fn heaps_on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_RAM_HEAPS") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_RAM_HEAPS").is_some_and(|v| v == "1"))
}

/// The heaps' committed and allocated bytes: the process heap's, then all
/// the others' together; how many others; and each other's, the largest
/// committed first ([`LARGEST_HEAPS`] at most).
fn heaps() -> ([u64; 2], [u64; 2], usize, Vec<[u64; 2]>) {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Memory::{GetProcessHeap, GetProcessHeaps, HEAP_SUMMARY, HeapSummary};
    let summary = |heap: HANDLE| {
        let mut s = HEAP_SUMMARY { cb: size_of::<HEAP_SUMMARY>() as u32, ..Default::default() };
        // SAFETY: a heap of the process, and a sized structure.
        let ok = unsafe { HeapSummary(heap, 0, &mut s) } != 0;
        if ok { [s.cbCommitted as u64, s.cbAllocated as u64] } else { [0, 0] }
    };
    // SAFETY: no arguments.
    let process = unsafe { GetProcessHeap() };
    let mut all: Vec<HANDLE> = vec![std::ptr::null_mut(); 256];
    // SAFETY: room for as many handles as said.
    let n = unsafe { GetProcessHeaps(all.len() as u32, all.as_mut_ptr()) } as usize;
    all.truncate(n.min(256));
    let mut others = [0u64; 2];
    let mut each = Vec::new();
    for &heap in all.iter().filter(|&&h| h != process) {
        let s = summary(heap);
        others[0] += s[0];
        others[1] += s[1];
        each.push(s);
    }
    let count = each.len();
    (summary(process), others, count, largest(each))
}

/// The other heaps told one by one in the line, the largest first.
const LARGEST_HEAPS: usize = 5;

/// Of heaps' committed and allocated bytes, the [`LARGEST_HEAPS`] most
/// committed, the largest first.
fn largest(mut each: Vec<[u64; 2]>) -> Vec<[u64; 2]> {
    each.sort_unstable_by_key(|s| std::cmp::Reverse(s[0]));
    each.truncate(LARGEST_HEAPS);
    each
}

/// The loaded modules' images: start, end, name.
fn modules() -> Vec<(usize, usize, String)> {
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleBaseNameW, K32GetModuleInformation, MODULEINFO};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut handles: Vec<HMODULE> = vec![std::ptr::null_mut(); 1024];
    let mut needed = 0u32;
    // SAFETY: our own process; room for as many handles as said.
    let ok = unsafe {
        K32EnumProcessModules(GetCurrentProcess(), handles.as_mut_ptr(), (handles.len() * size_of::<HMODULE>()) as u32, &mut needed)
    } != 0;
    if !ok {
        return Vec::new();
    }
    handles.truncate((needed as usize / size_of::<HMODULE>()).min(handles.len()));
    let mut out: Vec<(usize, usize, String)> = handles
        .into_iter()
        .filter_map(|module| {
            let mut info = MODULEINFO::default();
            // SAFETY: a module of our process and a sized structure.
            let ok = unsafe { K32GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<MODULEINFO>() as u32) } != 0;
            let mut name = [0u16; 260];
            // SAFETY: as above; room for the name as said.
            let n = unsafe { K32GetModuleBaseNameW(GetCurrentProcess(), module, name.as_mut_ptr(), name.len() as u32) } as usize;
            let start = info.lpBaseOfDll as usize;
            ok.then(|| (start, start + info.SizeOfImage as usize, String::from_utf16_lossy(&name[..n.min(name.len())])))
        })
        .collect();
    out.sort_unstable();
    out
}

/// What a heap block that begins with `head` (its first sixteen bytes, or
/// fewer) holds, by them: an object of a module (its first eight bytes a
/// pointer into that module's image: a C++ object's table of functions),
/// one of the formats compiled shaders come in, or else.
fn block_kind(head: &[u8], modules: &[(usize, usize, String)]) -> String {
    if head.len() >= 8 {
        let first = u64::from_le_bytes(head[..8].try_into().unwrap_or_default()) as usize;
        let i = modules.partition_point(|m| m.0 <= first);
        if let Some(m) = i.checked_sub(1).map(|i| &modules[i]).filter(|m| first < m.1) {
            return format!("objects of {}", m.2);
        }
    }
    let kind = if head.starts_with(b"\x7fELF") {
        "ELF code objects (compiled shaders)"
    } else if head.starts_with(b"DXBC") {
        "DXBC or DXIL containers"
    } else if head.starts_with(b"BC\xc0\xde") || head.starts_with(b"\xde\xc0\x17\x0b") {
        "LLVM bitcode"
    } else if head.starts_with(b"MZ") {
        "PE images"
    } else if head.iter().all(|&b| b == 0) {
        "zeros at their start"
    } else {
        "other data"
    };
    kind.to_owned()
}

/// Step 2 of the RAM plan (2026-12-11, with [`heaps_on`]): the largest heap
/// other than the process heap (1.5 GB of the 6 GB the line could not name
/// in play-1796950690), whose is it: one busy block in each [`LOOK_EVERY`]
/// looked at by [`block_kind`], under the heap's lock, at most a quarter of
/// a second, once a minute. Its committed bytes, blocks walked, blocks
/// looked at, and the bytes of those looked at by kind, the most first.
fn heap_identity() -> Option<(u64, u64, u64, Vec<(String, u64)>, String)> {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Memory::{
        GetProcessHeap, GetProcessHeaps, HEAP_SUMMARY, HeapLock, HeapSummary, HeapUnlock, HeapWalk, PROCESS_HEAP_ENTRY,
    };
    const BUSY: u16 = 0x0004;
    const LOOK_EVERY: u64 = 16;
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(60)) {
            return None;
        }
        *last = Some(std::time::Instant::now());
    }
    // SAFETY: no arguments.
    let process = unsafe { GetProcessHeap() };
    let mut all: Vec<HANDLE> = vec![std::ptr::null_mut(); 256];
    // SAFETY: room for as many handles as said.
    let n = unsafe { GetProcessHeaps(all.len() as u32, all.as_mut_ptr()) } as usize;
    all.truncate(n.min(256));
    let committed = |heap: HANDLE| {
        let mut s = HEAP_SUMMARY { cb: size_of::<HEAP_SUMMARY>() as u32, ..Default::default() };
        // SAFETY: a heap of the process, and a sized structure.
        if unsafe { HeapSummary(heap, 0, &mut s) } != 0 { s.cbCommitted as u64 } else { 0 }
    };
    let (heap, size) = all.iter().filter(|&&h| h != process).map(|&h| (h, committed(h))).max_by_key(|&(_, c)| c)?;
    // (Heaps come in the order they were made: where it stands among them.)
    let order = all.iter().position(|&h| h == heap).unwrap_or(0);
    let modules = modules();
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let (mut walked, mut looked) = (0u64, 0u64);
    // Of the blocks looked at: bytes by size (up to 256 B, 4 KiB, 64 KiB,
    // more), those whose first sixteen bytes are text, and a few of their
    // first 32 bytes, spread over the walk.
    let mut sizes = [0u64; 4];
    let mut text = 0u64;
    let mut heads: Vec<String> = Vec::new();
    let began = std::time::Instant::now();
    // SAFETY: a heap of the process; it is unlocked below whatever happens
    // between (nothing here panics on its blocks: a block's bytes are read
    // only within its size).
    if unsafe { HeapLock(heap) } == 0 {
        return None;
    }
    let mut entry = PROCESS_HEAP_ENTRY::default();
    // SAFETY: the heap is locked; `entry` is what the walk carries on from.
    while unsafe { HeapWalk(heap, &mut entry) } != 0 {
        if entry.wFlags & BUSY == 0 {
            continue;
        }
        walked += 1;
        if walked % LOOK_EVERY == 0 && !entry.lpData.is_null() {
            looked += 1;
            let n = (entry.cbData as usize).min(16);
            // SAFETY: a busy block of the locked heap, `cbData` bytes long.
            let head = unsafe { std::slice::from_raw_parts(entry.lpData.cast::<u8>(), n) };
            *kinds.entry(block_kind(head, &modules)).or_insert(0) += u64::from(entry.cbData);
            let bytes = u64::from(entry.cbData);
            sizes[match bytes {
                0..=256 => 0,
                257..=4096 => 1,
                4097..=65536 => 2,
                _ => 3,
            }] += bytes;
            text += u64::from(head.len() == 16 && head.iter().all(|&b| (0x20..0x7f).contains(&b) || b == b'\t' || b == b'\n'));
            if looked % 4096 == 1 && heads.len() < 6 {
                let m = (entry.cbData as usize).min(32);
                // SAFETY: as above.
                let first = unsafe { std::slice::from_raw_parts(entry.lpData.cast::<u8>(), m) };
                let hex: String = first.iter().map(|b| format!("{b:02x}")).collect();
                let shown: String = first.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
                heads.push(format!("{} B: {hex} \"{shown}\"", entry.cbData));
            }
        }
        if walked % 4096 == 0 && began.elapsed() > std::time::Duration::from_millis(250) {
            break;
        }
    }
    // SAFETY: locked above.
    unsafe { HeapUnlock(heap) };
    let mut kinds: Vec<(String, u64)> = kinds.into_iter().collect();
    kinds.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    let mb = |b: u64| b as f64 / f64::from(1u32 << 20);
    let extra = format!(
        "made {} of the process's {} heaps; of the blocks looked at, by size: up to 256 B {:.0} MB, to 4 KiB {:.0}, to 64 KiB {:.0}, more {:.0}; {text} of {looked} begin with text; some of them: {}",
        order + 1,
        all.len(),
        mb(sizes[0]),
        mb(sizes[1]),
        mb(sizes[2]),
        mb(sizes[3]),
        heads.join("; "),
    );
    Some((size, walked, looked, kinds, extra))
}

/// The console's GPU access bits in a protection the title asked for
/// (0x800 to 0x40000: `mudskipper_hle` xmem), and its write-combined bit.
const GPU_BITS: u32 = 0x7_f800;
const WRITE_COMBINED: u32 = 0x400;

/// The kinds of the title's memory, as the line names them.
const KINDS: [&str; 4] = [
    "its GPU reaches, write-combined",
    "its GPU reaches, other",
    "its CPU's alone",
    "the texture pool's CPU window (window A, or the pager's arena)",
];

/// Set in a reservation's protection as [`paint`] keeps it: the texture
/// pool's CPU window ([`pool_window`]). Above every console bit.
const POOL_WINDOW: u32 = 0x8000_0000;

/// Whether a reservation of `len` bytes asked with `protect` is the texture
/// pool's CPU window: window A (protection 4, flags 0x21, 24 GiB, made in
/// FUN_141e6c110), or the pager's arena that stands for both windows
/// (`MUD_PAGER`, asked so too, 48 GiB). Its protection names no GPU bit, but
/// it is the texture pool's memory (the decompile plan's R0.10 walk of
/// 2026-12-12: 5,185 MB there were "its CPU's alone").
fn pool_window(len: usize, protect: u32) -> bool {
    protect == 4 && len >= 16 << 30
}

fn kind_of(protect: u32) -> usize {
    if protect & POOL_WINDOW != 0 {
        return 3;
    }
    match (protect & GPU_BITS != 0, protect & WRITE_COMBINED != 0) {
        (true, true) => 0,
        (true, false) => 1,
        (false, _) => 2,
    }
}

/// The title's reservations as pieces that do not overlap: start, then end
/// and the protection of the smallest reservation holding them.
type Painted = BTreeMap<usize, (usize, u32)>;

/// Paints `regions` (base, bytes, protection) largest first, so that a
/// smaller one inside a larger one has its part; the texture pool's CPU
/// window marked ([`POOL_WINDOW`]).
fn paint(mut regions: Vec<(usize, usize, u32)>) -> Painted {
    for r in &mut regions {
        if pool_window(r.1, r.2) {
            r.2 |= POOL_WINDOW;
        }
    }
    regions.sort_by_key(|r| std::cmp::Reverse(r.1));
    let mut map = Painted::new();
    for (start, len, protect) in regions {
        let end = start.saturating_add(len);
        let met: Vec<(usize, (usize, u32))> =
            map.range(..end).rev().take_while(|(_, (e, _))| *e > start).map(|(&s, &v)| (s, v)).collect();
        for (s, (e, p)) in met {
            map.remove(&s);
            if s < start {
                map.insert(s, (start, p));
            }
            if e > end {
                map.insert(end, (e, p));
            }
        }
        map.insert(start, (end, protect));
    }
    map
}

/// How `[at, at + len)` splits between the title's kinds: bytes in each,
/// and the bytes in none.
fn split(map: &Painted, at: usize, len: usize) -> ([u64; 4], u64) {
    let end = at.saturating_add(len);
    let mut by = [0u64; 4];
    let mut inside = 0u64;
    for (&s, &(e, p)) in map.range(..end).rev().take_while(|(_, (e, _))| *e > at) {
        let n = (e.min(end) - s.max(at)) as u64;
        by[kind_of(p)] += n;
        inside += n;
    }
    (by, (end - at) as u64 - inside)
}

/// Committed bytes by where they lie, and the title's reserved bytes not
/// committed; regions walked; whether the walk stopped early.
#[derive(Default, Debug, PartialEq, Eq)]
struct Walk {
    /// In the title's reservations, by [`KINDS`]: private, views of physical
    /// pages, reserved and not committed.
    title: [[u64; 3]; 4],
    images: u64,
    private: u64,
    mapped: u64,
    regions: u64,
    cut: bool,
    ms: u64,
    /// One page in each [`STRIDE`] of committed memory (not images): its
    /// address, [`SAMPLED`] place, and for the private rest its region's
    /// [`REST_SIZES`] class ([`NO_CLASS`] otherwise), looked up in the
    /// working set after the walk ([`resident`]).
    samples: Vec<(usize, u8, u8)>,
    /// By [`SAMPLED`] place: pages sampled, and of them in the working set.
    sampled: [[u64; 2]; 7],
    /// Bytes of a block of ours (`crate::pool::block_bytes`), for
    /// [`REST_SIZES`]; 0: 32 MiB.
    block: usize,
    /// The private rest by its regions' [`REST_SIZES`] class: regions, bytes,
    /// pages sampled and of them in the working set.
    rest_sizes: [[u64; 4]; 5],
    /// The private rest's bytes by [`REST_PROTECTS`].
    rest_protects: [u64; 4],
}

/// The classes of the private rest's regions by size: a region is pages
/// of one allocation alike in state and protection (`VirtualQuery`). The
/// card's own memory shows in the private rest on this driver (its commit
/// is the process's private commit, never in the working set; the walk's
/// private memory came to the whole private commit with it in the runs of
/// 2026-12-10, play-1796922293: 42,010 MB against 41,915); the blocks of
/// textures, windows and card sides are of a block's size each.
const REST_SIZES: [&str; 5] =
    ["under 1 MiB", "from 1 MiB to under a block", "a block's size", "over a block, under 256 MiB", "256 MiB and more"];

/// A sample of a page not in the private rest.
const NO_CLASS: u8 = u8::MAX;

/// The classes of the private rest's bytes by their pages' protection.
const REST_PROTECTS: [&str; 4] = ["read-write", "write-combined", "uncached", "other (guard pages, read-only, code, none)"];

/// The [`REST_SIZES`] class of a region of `size` bytes, with blocks of
/// `block` bytes (0: 32 MiB).
fn size_class(size: usize, block: usize) -> usize {
    let block = if block == 0 { 32 << 20 } else { block };
    match size {
        s if s < 1 << 20 => 0,
        s if s == block => 2,
        s if s < block => 1,
        s if s < 256 << 20 => 3,
        _ => 4,
    }
}

/// The [`REST_PROTECTS`] class of a region's protection.
fn protect_class(protect: u32) -> usize {
    use windows_sys::Win32::System::Memory::{PAGE_NOCACHE, PAGE_READWRITE, PAGE_WRITECOMBINE};
    if protect & PAGE_WRITECOMBINE != 0 {
        1
    } else if protect & PAGE_NOCACHE != 0 {
        2
    } else if protect == PAGE_READWRITE {
        0
    } else {
        3
    }
}

/// One page in each this many bytes of committed memory is looked up in the
/// working set.
const STRIDE: usize = 256 << 10;

/// The places [`Walk::sampled`] counts: the title's private memory by
/// [`KINDS`], its views of physical pages, the rest private and mapped.
const SAMPLED: [&str; 7] = [
    "the title's private memory its GPU reaches write-combined",
    "its GPU reaches otherwise",
    "its CPU's alone",
    "the texture pool's CPU window",
    "the title's views of physical pages",
    "the private rest",
    "the mapped rest",
];
/// Of [`SAMPLED`]: the title's views, the private rest, the mapped rest.
const VIEWS: usize = 4;
const REST: usize = 5;

impl Walk {
    /// Adds a region of `size` bytes at `at` in `state` (`MEM_COMMIT`,
    /// `MEM_RESERVE`) of `kind` (`MEM_PRIVATE`, `MEM_MAPPED`, `MEM_IMAGE`)
    /// whose pages are of `protect`.
    fn add(&mut self, map: &Painted, at: usize, size: usize, state: u32, kind: u32, protect: u32) {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_RESERVE};
        if state == MEM_RESERVE {
            let (by, _) = split(map, at, size);
            for (k, n) in by.into_iter().enumerate() {
                self.title[k][2] += n;
            }
            return;
        }
        if state != MEM_COMMIT {
            return;
        }
        if kind == MEM_IMAGE {
            self.images += size as u64;
            return;
        }
        let mapped = kind == MEM_MAPPED;
        let class = size_class(size, self.block);
        let mut page = at.next_multiple_of(STRIDE);
        while page < at.saturating_add(size) {
            let place = match split(map, page, 1) {
                (_, 1) => REST + usize::from(mapped),
                _ if mapped => VIEWS,
                (by, _) => by.iter().position(|&n| n > 0).unwrap_or(2),
            };
            self.samples.push((page, place as u8, if place == REST { class as u8 } else { NO_CLASS }));
            page += STRIDE;
        }
        let (by, rest) = split(map, at, size);
        for (k, n) in by.into_iter().enumerate() {
            self.title[k][usize::from(mapped)] += n;
        }
        if mapped {
            self.mapped += rest;
        } else {
            self.private += rest;
            if rest > 0 {
                self.rest_sizes[class][0] += 1;
                self.rest_sizes[class][1] += rest;
                self.rest_protects[protect_class(protect)] += rest;
            }
        }
    }
}

/// The walk of the address space (two seconds at most).
fn walk() -> Walk {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    let map = paint(crate::reservations::all());
    let mut w = Walk { block: crate::pool::block_bytes() as usize, ..Walk::default() };
    let began = std::time::Instant::now();
    let mut at = 0x1_0000usize;
    loop {
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of its size.
        if unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let (base, size) = (info.BaseAddress as usize, info.RegionSize);
        w.add(&map, base, size, info.State, info.Type, info.Protect);
        w.regions += 1;
        let next = base.saturating_add(size.max(4096));
        if next <= at {
            break;
        }
        at = next;
        if w.regions.is_multiple_of(4096) && began.elapsed().as_secs() >= 2 {
            w.cut = true;
            break;
        }
    }
    resident(&mut w);
    w.ms = began.elapsed().as_millis() as u64;
    w
}

/// Looks the walk's sampled pages up in the working set
/// (`QueryWorkingSetEx`, in batches): a page out of it was never touched,
/// or was trimmed (paged out or on the standby list).
fn resident(w: &mut Walk) {
    use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let samples = std::mem::take(&mut w.samples);
    // The card's memory the CPU maps: valid to the query, never in the
    // working set the system counts ([`CARD_MAPPED`]).
    let (_, card) = card_mapped_now();
    // (Small batches, the thread yielding between them: the query holds
    // the working set's lock, which page faults on every thread take.)
    for batch in samples.chunks(1024) {
        std::thread::yield_now();
        let mut info: Vec<PSAPI_WORKING_SET_EX_INFORMATION> = batch
            .iter()
            .map(|&(at, ..)| PSAPI_WORKING_SET_EX_INFORMATION { VirtualAddress: at as *mut _, ..Default::default() })
            .collect();
        let bytes = (info.len() * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32;
        // SAFETY: our own process, and an array of the size given.
        if unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), info.as_mut_ptr().cast(), bytes) } == 0 {
            return;
        }
        for (&(at, place, class), i) in batch.iter().zip(&info) {
            if in_ranges(&card, at) {
                continue;
            }
            // SAFETY: every bit pattern of the union is a valid integer.
            let valid = unsafe { i.VirtualAttributes.Flags } & 1;
            let s = &mut w.sampled[usize::from(place)];
            s[0] += 1;
            s[1] += valid as u64;
            if let Some(r) = w.rest_sizes.get_mut(usize::from(class)) {
                r[2] += 1;
                r[3] += valid as u64;
            }
        }
    }
}

/// The card's memory the CPU maps (resizable BAR: `D3D12_HEAP_TYPE_GPU_UPLOAD`),
/// as mapped (step 0b of the RAM plan, 2026-12-11): by where the mapping
/// starts, its bytes, the allocation `VirtualQuery` found it in (a mapping
/// whose memory went, or holds another allocation now, is forgotten at the
/// next line), and what made it. Measured (`tests::
/// cards_mapped_memory_in_the_working_set`, this PC's RX 9070 XT, 2026-12-11):
/// 256 MB of it mapped and written left the working set and the private
/// working set (Task Manager's "memory", the user's measure) as they were
/// and took 256 MB of the private commit; 256 MB of upload memory took 256
/// MB of each. `QueryWorkingSetEx` says its pages are valid all the same, so
/// the walk's samples leave them out ([`resident`]).
static CARD_MAPPED: std::sync::Mutex<BTreeMap<usize, (usize, usize, &'static str)>> = std::sync::Mutex::new(BTreeMap::new());

/// What [`CARD_MAPPED`] names: windows placed in blocks, other mapped card
/// buffers, GPU upload buffers, the 32-bit graphics heap's twin.
pub(crate) const CARD_MAPPERS: [&str; 4] = ["windows in blocks", "mapped card buffers", "GPU upload buffers", "the graphics heap's twin"];

/// The allocation `at` lies in (`VirtualQuery`'s), if it is committed.
fn allocation_of(at: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data the query fills in.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of its size.
    let ok = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
    (ok && info.State == MEM_COMMIT).then_some(info.AllocationBase as usize)
}

/// `len` bytes of the card's memory the CPU maps at `at`, made by `owner`
/// (one of [`CARD_MAPPERS`]): looked up in the working set at every line.
pub(crate) fn card_mapped(at: *mut u8, len: u64, owner: &'static str) {
    if at.is_null() || len == 0 {
        return;
    }
    let Some(base) = allocation_of(at as usize) else {
        return;
    };
    CARD_MAPPED.lock().unwrap_or_else(|e| e.into_inner()).insert(at as usize, (len as usize, base, owner));
}

/// Of [`CARD_MAPPED`] (those forgotten that went first): bytes mapped by
/// [`CARD_MAPPERS`], and the ranges mapped, in order and joined.
fn card_mapped_now() -> ([u64; 4], Vec<(usize, usize)>) {
    let alive: Vec<(usize, usize, &'static str)> = {
        let mut map = CARD_MAPPED.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|&at, &mut (_, base, _)| allocation_of(at) == Some(base));
        map.iter().map(|(&at, &(len, _, owner))| (at, len, owner)).collect()
    };
    let mut bytes = [0u64; 4];
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(alive.len());
    for (at, len, owner) in alive {
        bytes[CARD_MAPPERS.iter().position(|&n| n == owner).unwrap_or(1)] += len as u64;
        match ranges.last_mut() {
            Some(last) if at <= last.1 => last.1 = last.1.max(at + len),
            _ => ranges.push((at, at + len)),
        }
    }
    (bytes, ranges)
}

/// Whether `at` lies in one of `ranges` (in order, apart).
fn in_ranges(ranges: &[(usize, usize)], at: usize) -> bool {
    let i = ranges.partition_point(|r| r.1 <= at);
    ranges.get(i).is_some_and(|r| r.0 <= at)
}

/// The PC's memory our D3D12 buffers take, as the ledger notes it: upload,
/// shared made for the copies (`shadow.rs`), other shared, read-back.
fn d3d12() -> [u64; 4] {
    let mut pc = [0u64; 4];
    for p in crate::ledger::parts().iter().filter(|p| !p.local) {
        let i = if p.name.starts_with("upload buffers") {
            0
        } else if p.name.starts_with("shared buffers") && p.name.contains("shadow.rs:") {
            1
        } else if p.name.starts_with("shared buffers") {
            2
        } else if p.name.starts_with("read-back buffers") {
            3
        } else {
            // In the card's memory the CPU writes through the bus.
            continue;
        };
        pc[i] += p.bytes;
    }
    pc
}

/// Which kind of memory (`MEM_PRIVATE`, `MEM_MAPPED`, ...) an upload buffer
/// and a shared buffer of ours lie in, as `VirtualQuery` sees where they are
/// mapped: found once, with one small buffer of each made and let go.
fn d3d12_kinds() -> Option<[u32; 2]> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    static FOUND: OnceLock<[u32; 2]> = OnceLock::new();
    if let Some(found) = FOUND.get() {
        return Some(*found);
    }
    let host = crate::host::made_host()?;
    let kind = |at: *mut u8| {
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of its size.
        let ok = unsafe { VirtualQuery(at.cast_const().cast(), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
        if ok { info.Type } else { 0 }
    };
    let (upload, up) = host.upload_buffer(64 << 10)?;
    let (shared, sp) = host.shared_buffer(64 << 10)?;
    let found = [kind(up), kind(sp)];
    drop((upload, shared));
    Some(*FOUND.get_or_init(|| found))
}

/// The name of a kind of memory.
fn kind_name(kind: u32) -> &'static str {
    use windows_sys::Win32::System::Memory::{MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE};
    match kind {
        MEM_PRIVATE => "private",
        MEM_MAPPED => "mapped",
        MEM_IMAGE => "image",
        _ => "not found",
    }
}

/// Everything the line says, gathered.
struct Found {
    counted: Option<Counted>,
    walk: Option<Walk>,
    /// `None`: not summed ([`heaps_on`]).
    heaps: Option<([u64; 2], [u64; 2], usize)>,
    /// The other heaps' committed and allocated bytes, the largest first
    /// ([`largest`]; empty when not summed).
    largest_heaps: Vec<[u64; 2]>,
    big: [u64; 2],
    d3d12: [u64; 4],
    kinds: Option<[u32; 2]>,
    sections: [u64; 3],
    kept: [u64; 7],
    /// The card's memory for us: its own budget and use, the PC's shared
    /// budget and use (`Host::video_memory`).
    card: Option<[u64; 4]>,
    /// `crate::host::ALIVE`: host lists, scratch chunks and bytes, spare
    /// chunks and bytes, chunks reused, other upload buffers and bytes.
    lists: [u64; 8],
    /// Host lists alive never reset (`crate::host::LISTS[3]`).
    never_reset: u64,
    /// Preludes of their own, allocators and lists pooled for preludes.
    preludes: [u64; 3],
    /// `crate::host::cmdpool::counts`, and the idle host lists by type.
    cmdpool: [u64; 6],
    idle: [u64; 2],
    staging_line: String,
    /// `crate::texture::memory`, `let_go`.
    staged: [u64; 3],
    staged_gone: [u64; 2],
    /// `crate::reservations::TOUCH_COUNTS`.
    touch: [u64; 7],
    /// Host lists by where they are in their round (`crate::host::LIST_PHASES`).
    phases: [u64; 7],
    /// Blocks of textures, windows and card sides now
    /// (`crate::pool::block_counts`), each of a block's size.
    blocks: [u64; 3],
    /// Bytes of F2's pictures kept in memory (`crate::overlay::pictures`):
    /// a tool's, in Rust's big blocks.
    pictures: u64,
    /// [`card_mapped_now`]'s bytes.
    card_mapped: [u64; 4],
    /// [`heap_identity`] (with [`heaps_on`], once a minute).
    heap_identity: Option<(u64, u64, u64, Vec<(String, u64)>, String)>,
    /// With [`heaps_on`]: our blocks under 1 MiB alive (Rust's allocations,
    /// in mimalloc or else the process heap) and of them the title's
    /// `XMemAlloc` (`crate::bigalloc::small_live`).
    small: [u64; 2],
    /// mimalloc's committed and reserved bytes (`crate::bigalloc::mimalloc_memory`);
    /// `None` with Rust's blocks in the process heap.
    mimalloc: Option<[u64; 2]>,
}

/// The line.
fn line() -> String {
    let pooled = crate::host::preludes::counts();
    let (heaps, largest_heaps) = match heaps_on().then(heaps) {
        Some((process, others, count, largest)) => (Some((process, others, count)), largest),
        None => (None, Vec::new()),
    };
    text(&Found {
        counted: counted(),
        walk: walk_on().then(walk),
        heaps,
        largest_heaps,
        big: crate::bigalloc::held(),
        d3d12: d3d12(),
        kinds: d3d12_kinds(),
        sections: crate::inplace::sections(),
        kept: crate::pipeline::kept(),
        card: crate::host::made_host().and_then(crate::host::Host::video_memory),
        lists: std::array::from_fn(|i| crate::host::ALIVE[i].load(Relaxed)),
        never_reset: crate::host::LISTS[3].load(Relaxed),
        preludes: [crate::host::OWN_PRELUDES.load(Relaxed), pooled[2], pooled[3]],
        cmdpool: crate::host::cmdpool::counts(),
        idle: crate::list::idle_counts(),
        staging_line: crate::pool::staging_line(),
        staged: crate::texture::memory(),
        staged_gone: crate::texture::let_go(),
        touch: std::array::from_fn(|i| crate::reservations::TOUCH_COUNTS[i].load(Relaxed)),
        phases: std::array::from_fn(|i| crate::host::LIST_PHASES[i].load(Relaxed)),
        blocks: crate::pool::block_counts(),
        pictures: crate::overlay::pictures::kept_bytes(),
        card_mapped: card_mapped_now().0,
        heap_identity: if heaps_on() { heap_identity() } else { None },
        small: crate::bigalloc::small_live(),
        mimalloc: crate::bigalloc::mimalloc_memory(),
    })
}

/// [`line`]'s text from what it found.
fn text(f: &Found) -> String {
    use std::fmt::Write;
    use windows_sys::Win32::System::Memory::MEM_PRIVATE;
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let c = f.counted.unwrap_or_default();
    let mut s = format!(
        "RAM by owner: the process's private commit {:.0} MB and shared commit {:.0} MB (the system's commit for us {:.0} MB); \
         working set {:.0} MB, {:.0} MB of it private; the PC's commit {:.0} of {:.0} MB, physical memory free {:.0} MB.",
        mb(c.private),
        mb(c.shared),
        mb(c.private + c.shared),
        mb(c.working),
        mb(c.private_working),
        mb(c.commit),
        mb(c.limit),
        mb(c.free),
    );
    // The card's memory as the system counts it for us: on this driver its
    // own memory counts against the private commit too (`crate::copystat`'s
    // split of 2026-11-28: 32,883 MB private = 10,022 MB of the card's own +
    // 12,464 MB of the PC's shared with it + 10,397 MB), and is never in
    // the working set.
    if let Some([_, own, _, shared]) = f.card {
        let _ = write!(
            s,
            " Of the private commit: the card's own memory in use {:.0} MB (it counts against the commit, never in the working \
             set), the PC's memory the card uses {:.0} MB, the rest {:.0} MB.",
            mb(own),
            mb(shared),
            mb(c.private.saturating_sub(own + shared)),
        );
        // The RAM measure (the user's: the private commit less the card's
        // own memory), and the same less F2's pictures: a tool's memory, up
        // to 1 GB (`MUD_REC_PICTURES_GB`, 4 before 2026-12-13) of Rust's big
        // blocks while pictures are taken.
        let measure = c.private.saturating_sub(own);
        let _ = write!(
            s,
            " The private commit less the card's own memory {:.0} MB; less the recording's pictures kept in memory too (F2, \
             MUD_REC_PICTURES_GB; {:.0} MB of Rust's big blocks) {:.0} MB.",
            mb(measure),
            mb(f.pictures),
            mb(measure.saturating_sub(f.pictures)),
        );
    }
    // The card's memory the CPU maps (0b of the RAM plan): in the private
    // commit, never in the working set the system counts.
    let mapped: u64 = f.card_mapped.iter().sum();
    let _ = write!(
        s,
        " The card's memory the CPU maps (resizable BAR) {:.0} MB ({}): in the private commit, never in the working set (measured 2026-12-11); the walk's samples leave it out.",
        mb(mapped),
        CARD_MAPPERS.iter().zip(&f.card_mapped).map(|(name, &m)| format!("{name} {:.0}", mb(m))).collect::<Vec<_>>().join(", "),
    );
    let ([heap, heap_allocated], [others, others_allocated], other_heaps) = f.heaps.unwrap_or_default();
    let d3d12: u64 = f.d3d12.iter().sum();
    // Our D3D12 buffers count as private where an upload buffer lies in
    // private memory.
    let d3d12_private = f.kinds.is_some_and(|k| k[0] == MEM_PRIVATE);
    // mimalloc's committed memory lies in the private rest as the heaps'
    // does (Rust's blocks under 1 MiB, in the process heap before it).
    let mimalloc_committed = f.mimalloc.map_or(0, |m| m[0]);
    let explained = heap + others + mimalloc_committed + f.big[0] + if d3d12_private { d3d12 } else { 0 };
    if let Some(w) = &f.walk {
        let _ = write!(
            s,
            " The title's memory (a walk of {} regions in {} ms{}), committed private / views of physical pages / reserved and not committed:",
            w.regions,
            w.ms,
            if w.cut { ", stopped at two seconds" } else { "" },
        );
        for (name, t) in KINDS.iter().zip(&w.title) {
            let _ = write!(s, " {name} {:.0} / {:.0} / {:.0} MB;", mb(t[0]), mb(t[1]), mb(t[2]));
        }
        let title_private: u64 = w.title.iter().map(|t| t[0]).sum();
        let _ = write!(
            s,
            " in all {:.0} MB private. Images {:.0} MB. The rest {:.0} MB private and {:.0} MB mapped (views of our own of the title's pages, other sections).",
            mb(title_private),
            mb(w.images),
            mb(w.private),
            mb(w.mapped),
        );
        // What of it is in the working set, by the sampled pages: the rest
        // was never touched, or was trimmed.
        let views: u64 = w.title.iter().map(|t| t[1]).sum();
        let committed = [w.title[0][0], w.title[1][0], w.title[2][0], w.title[3][0], views, w.private, w.mapped];
        let _ = write!(s, " Out of the working set (one page in each {} KiB looked at):", STRIDE >> 10);
        for ((name, &[n, valid]), bytes) in SAMPLED.iter().zip(&w.sampled).zip(committed) {
            let out = (u128::from(bytes) * u128::from(n - valid)).checked_div(u128::from(n)).unwrap_or(0) as u64;
            let _ = write!(s, " {name} {:.0} of {:.0} MB;", mb(out), mb(bytes));
        }
    }
    let _ = write!(
        s,
        " Of ours and others': {}; \
         Rust's big blocks of 1 MiB and more (DirectStorage's read buffers, translations' maps) {:.0} MB, {:.0} MB of them kept for reuse, \
         {:.0} MB of them F2's pictures; \
         our D3D12 buffers in the PC's memory {:.0} MB (upload {:.0}, the copies' CPU sides and windows {:.0}, other shared {:.0}, read-back {:.0}; \
         their memory {}); the title's physical pages: {} sections of {:.0} MB (their committed pages are the shared commit), {} whole views of ours; \
         shader containers {} ({:.0} MB), translations {} ({:.0} MB), the pipeline library's file {:.0} MB (in the heap and the big blocks).",
        {
            let largest = f.largest_heaps.iter().map(|&[c, a]| format!("{:.0} MB ({:.0})", mb(c), mb(a))).collect::<Vec<_>>().join(", ");
            let heaps = match (f.heaps.is_some(), f.mimalloc.is_some()) {
                (true, false) => format!(
                    "the process heap {:.0} MB committed ({:.0} MB allocated: our blocks under 1 MiB {:.0} MB, of them the title's XMemAlloc {:.0} MB; the rest, about {:.0} MB, the C and C++ runtimes' of the driver, D3D12 and the other libraries); {other_heaps} other heaps (the title's own, the driver's) {:.0} MB ({:.0} MB), the largest of them {largest}",
                    mb(heap),
                    mb(heap_allocated),
                    mb(f.small[0]),
                    mb(f.small[1]),
                    mb(heap_allocated.saturating_sub(f.small[0])),
                    mb(others),
                    mb(others_allocated),
                ),
                // Our blocks are mimalloc's: the process heap holds the
                // runtimes' alone.
                (true, true) => format!(
                    "the process heap {:.0} MB committed ({:.0} MB allocated: the C and C++ runtimes' of the driver, D3D12 and the other libraries; our blocks are mimalloc's); {other_heaps} other heaps (the title's own, the driver's) {:.0} MB ({:.0} MB), the largest of them {largest}",
                    mb(heap),
                    mb(heap_allocated),
                    mb(others),
                    mb(others_allocated),
                ),
                (false, _) => "the heaps not summed (MUD_RAM_HEAPS=1)".to_owned(),
            };
            match f.mimalloc {
                Some([committed, reserved]) => format!(
                    "{heaps}; Rust's blocks under 1 MiB in mimalloc (MUD_MIMALLOC) {:.0} MB committed (with its free pages not yet given back) of {:.0} MB reserved{}",
                    mb(committed),
                    mb(reserved),
                    if f.heaps.is_some() {
                        format!(", {:.0} MB of blocks alive, of them the title's XMemAlloc {:.0} MB", mb(f.small[0]), mb(f.small[1]))
                    } else {
                        String::new()
                    },
                ),
                None => heaps,
            }
        },
        mb(f.big[0]),
        mb(f.big[1]),
        mb(f.pictures),
        mb(d3d12),
        mb(f.d3d12[0]),
        mb(f.d3d12[1]),
        mb(f.d3d12[2]),
        mb(f.d3d12[3]),
        f.kinds.map_or("not looked at yet".to_owned(), |k| format!("upload {}, shared {}", kind_name(k[0]), kind_name(k[1]))),
        f.sections[0],
        mb(f.sections[1]),
        f.sections[2],
        f.kept[0],
        mb(f.kept[1]),
        f.kept[2],
        mb(f.kept[3]),
        mb(f.kept[4]),
    );
    // Whose the largest other heap is (step 2 of the RAM plan).
    if let Some((committed, walked, looked, kinds, extra)) = &f.heap_identity {
        let total: u64 = kinds.iter().map(|k| k.1).sum::<u64>().max(1);
        let named: Vec<String> = kinds
            .iter()
            .take(8)
            .map(|(kind, bytes)| format!("{kind} {:.0}% (about {:.0} MB)", 100.0 * *bytes as f64 / total as f64, mb(committed * bytes / total)))
            .collect();
        let _ = write!(
            s,
            " The largest other heap, {:.0} MB: of its {walked} blocks walked, {looked} looked at (one in sixteen) hold by their bytes: {}; {extra}.",
            mb(*committed),
            named.join(", "),
        );
    }
    if let Some(w) = &f.walk {
        let unknown = w.private.saturating_sub(explained);
        let _ = write!(
            s,
            " Unknown: {:.0} MB of the private rest ({}the driver's own, other runtimes', thread stacks).",
            mb(unknown),
            match (f.heaps.is_some(), f.mimalloc.is_some()) {
                (true, _) => "",
                (false, false) => "the heaps: our small allocations, the title's XMemAlloc and its own heaps; ",
                (false, true) => "the heaps: the title's own, the runtimes' and the driver's; ",
            },
        );
        // Of what: the regions by size and protection, and the card's own
        // memory, which this driver gives the address space too.
        let _ = write!(s, " The private rest by its regions' size (regions, MB, out of the working set):");
        for (i, (name, &[n, bytes, sampled, valid])) in REST_SIZES.iter().zip(&w.rest_sizes).enumerate() {
            let out = (sampled - valid).saturating_mul(100).checked_div(sampled).unwrap_or(0);
            let _ = write!(s, " {name} {n} ({:.0} MB, {out}%)", mb(bytes));
            if i == 2 {
                let [textures, windows, sides] = f.blocks;
                let _ = write!(
                    s,
                    " [{} MiB; blocks of ours of that size: textures' {textures}, windows' {windows}, card sides' {sides}]",
                    if w.block == 0 { 32 } else { w.block >> 20 },
                );
            }
            let _ = write!(s, "{}", if i + 1 < REST_SIZES.len() { ";" } else { "." });
        }
        let _ = write!(s, " By protection:");
        for (i, (name, &bytes)) in REST_PROTECTS.iter().zip(&w.rest_protects).enumerate() {
            let _ = write!(s, " {name} {:.0} MB{}", mb(bytes), if i + 1 < REST_PROTECTS.len() { "," } else { "." });
        }
        if let Some([_, own, ..]) = f.card {
            let _ = write!(
                s,
                " Unknown less the card's own memory in use (its commit lies in the private rest on this driver when the regions of a \
                 block's size, out of the working set, come to the blocks): {:.0} MB.",
                mb(unknown.saturating_sub(own)),
            );
        }
    }
    // Command memory: an allocator for each host list that holds one (with
    // `MUD_ALLOCATOR_POOL` those handed to title lists at their submission
    // give theirs back), those waiting in that pool, those of preludes.
    let [lists, chunks, chunk_bytes, spare_chunks, spare_bytes, _, others_up, others_up_bytes] = f.lists;
    let [waiting, given, taken, made, dropped, without] = f.cmdpool;
    let holding = lists.saturating_sub(without);
    let allocators = holding + waiting + f.preludes[0] + f.preludes[1];
    let _ = write!(
        s,
        " Command memory (the driver's, in the PC's memory the card reads; at least 1 MB an allocator, more as recordings grow, \
         kept through resets): {allocators} allocators, at least {allocators} MB ({lists} host lists alive, {holding} with one, \
         {} of them idle ready to record ({} drawing, {} compute), {} never reset; {} preludes of their own; {} allocators and {} \
         lists pooled for preludes, MUD_PRELUDE_POOL); allocators held only while a list records or runs (MUD_ALLOCATOR_POOL \
         {}): {waiting} waiting, since the start {given} given back, {taken} taken again, {made} made new, {dropped} let go past \
         the cap; the host lists by where they are: ours (or not given to a title list yet) {}, handed to a title list at its \
         submission and nothing recorded since {}, a title list's open {}, closed and not submitted {}, taken by a submission (on \
         the card or not given back yet) {}, ran and ready to record {}, ran and waiting the bury lag to be reset {}; the lists' scratch chunks {chunks} ({:.0} MB, \
         {spare_chunks} of them kept spare {:.0} MB) and other upload buffers {others_up} ({:.0} MB).",
        f.idle[0] + f.idle[1],
        f.idle[0],
        f.idle[1],
        f.never_reset,
        f.preludes[0],
        f.preludes[1],
        f.preludes[2],
        crate::host::cmdpool::cap().map_or_else(|| "off".to_owned(), |n| format!("at most {n} waiting")),
        f.phases[0],
        f.phases[1],
        f.phases[2],
        f.phases[3],
        f.phases[4],
        f.phases[5],
        f.phases[6],
        mb(chunk_bytes),
        mb(spare_bytes),
        mb(others_up_bytes),
    );
    let _ = write!(
        s,
        " {}; staging buffers textures keep for their next refresh {} ({:.0} MB; {} in the table), let go as idle since the \
         start {} ({:.0} MB).",
        f.staging_line,
        f.staged[0],
        mb(f.staged[1]),
        f.staged[2],
        f.staged_gone[0],
        mb(f.staged_gone[1]),
    );
    let t = &f.touch;
    let _ = write!(
        s,
        " The title's GPU-reached memory committed at first touch (MUD_TITLE_COMMIT_ON_TOUCH): {} reservations of {:.0} MB made \
         without their commit; since the start {} pages ({:.0} MB) committed at a touch, {} ranges committed before the kernel or \
         the card used them ({:.0} MB anew); {} faults found their page committed by another meanwhile (made again all the same).",
        t[4],
        mb(t[5]),
        t[0],
        mb(t[1]),
        t[2],
        mb(t[3]),
        t[6],
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEM_RESERVE, PAGE_GUARD, PAGE_NOCACHE, PAGE_READONLY, PAGE_READWRITE,
        PAGE_WRITECOMBINE,
    };

    const RW: u32 = PAGE_READWRITE;

    /// How long the line's parts that take a lock others need hold it, with
    /// a process heap of two million small blocks and a large address space
    /// (a measurement: `cargo test -p mudskipper-gpu --lib ram::tests::cost
    /// -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement for the PC it runs on"]
    fn cost() {
        let blocks: Vec<Box<[u8; 48]>> = (0..2_000_000).map(|_| Box::new([0u8; 48])).collect();
        let views: Vec<Vec<u8>> = (0..20_000).map(|_| vec![1u8; 64 << 10]).collect();
        let began = std::time::Instant::now();
        let h = heaps();
        let heap_ms = began.elapsed().as_secs_f64() * 1000.0;
        let began = std::time::Instant::now();
        let w = walk();
        let walk_ms = began.elapsed().as_secs_f64() * 1000.0;
        println!(
            "heaps {heap_ms:.2} ms ({} MB committed in the process heap, {} others); walk {walk_ms:.2} ms, {} regions, {} pages sampled",
            h.0[0] >> 20,
            h.2,
            w.regions,
            w.sampled.iter().map(|s| s[0]).sum::<u64>()
        );
        drop((blocks, views));
    }

    #[test]
    fn memory_is_told_by_the_smallest_reservation() {
        let map = paint(vec![(0x1000_0000, 0x100_0000, 0x4), (0x1040_0000, 0x10_0000, 0x2404), (0x2000_0000, 0x1000, 0x22004)]);
        assert_eq!(split(&map, 0x1000_1000, 0x1000), ([0, 0, 0x1000, 0], 0));
        assert_eq!(split(&map, 0x1040_8000, 0x1000), ([0x1000, 0, 0, 0], 0), "the part inside");
        assert_eq!(split(&map, 0x103F_F000, 0x2000), ([0x1000, 0, 0x1000, 0], 0), "across its start");
        assert_eq!(split(&map, 0x2000_0000, 0x2000), ([0, 0x1000, 0, 0], 0x1000), "past its end");
        assert_eq!(split(&map, 0x10, 0x10), ([0; 4], 0x10));
        let mut w = Walk::default();
        w.add(&map, 0x1040_8000, 0x1000, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x1000_1000, 0x2000, MEM_COMMIT, MEM_MAPPED, RW);
        w.add(&map, 0x1000_4000, 0x3000, MEM_RESERVE, MEM_MAPPED, 0);
        w.add(&map, 0x3000_0000, 100, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x4000_0000, 200, MEM_COMMIT, MEM_MAPPED, RW);
        w.add(&map, 0x5000_0000, 300, MEM_COMMIT, MEM_IMAGE, RW);
        assert_eq!(w.title, [[0x1000, 0, 0], [0, 0, 0], [0, 0x2000, 0x3000], [0, 0, 0]]);
        assert_eq!((w.private, w.mapped, w.images), (100, 200, 300));
        assert_eq!(w.rest_sizes[0], [1, 100, 0, 0], "the private rest's one region");
        // One page in each 256 KiB sampled, by place.
        let mut w = Walk::default();
        w.add(&map, 0x1040_0000, 0x10_0000, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x1000_0000, 0x8_0000, MEM_COMMIT, MEM_MAPPED, RW);
        w.add(&map, 0x3000_0000, 0x4_0000, MEM_COMMIT, MEM_PRIVATE, RW);
        let places: Vec<u8> = w.samples.iter().map(|s| s.1).collect();
        assert_eq!(places, [0, 0, 0, 0, 4, 4, 5]);
    }

    /// The texture pool's CPU window (protection 4, 16 GiB or more: window A,
    /// or the pager's arena) is the pool's memory, not the CPU's alone.
    #[test]
    fn the_texture_pools_cpu_window_is_told_apart() {
        let map = paint(vec![(0x1_0000_0000, 24 << 30, 0x4), (0x7_0000_0000, 1 << 30, 0x4), (0x9_0000_0000, 48 << 30, 0x4)]);
        assert_eq!(split(&map, 0x1_0000_0000, 0x1000), ([0, 0, 0, 0x1000], 0));
        assert_eq!(split(&map, 0x9_1000_0000, 0x1000), ([0, 0, 0, 0x1000], 0), "the pager's arena");
        assert_eq!(split(&map, 0x7_0000_0000, 0x1000), ([0, 0, 0x1000, 0], 0), "a smaller one is the CPU's alone");
        let mut w = Walk::default();
        w.add(&map, 0x1_0000_0000, 0x8_0000, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x1_0010_0000, 0x4_0000, MEM_COMMIT, MEM_MAPPED, RW);
        assert_eq!(w.title[3], [0x8_0000, 0x4_0000, 0]);
        let places: Vec<u8> = w.samples.iter().map(|s| s.1).collect();
        assert_eq!(places, [3, 3, VIEWS as u8]);
    }

    /// The private rest by its regions' size and protection: the card's own
    /// memory, given the address space by this driver, is told by the
    /// regions of a block's size, out of the working set.
    #[test]
    fn the_private_rest_is_told_by_its_regions() {
        const MIB: usize = 1 << 20;
        assert_eq!(size_class(4096, 0), 0);
        assert_eq!(size_class(MIB, 0), 1);
        assert_eq!(size_class(32 * MIB, 0), 2);
        assert_eq!(size_class(16 * MIB, 16 * MIB), 2);
        assert_eq!(size_class(32 * MIB, 16 * MIB), 3);
        assert_eq!(size_class(33 * MIB, 0), 3);
        assert_eq!(size_class(256 * MIB, 0), 4);
        assert_eq!(protect_class(RW), 0);
        assert_eq!(protect_class(RW | PAGE_WRITECOMBINE), 1);
        assert_eq!(protect_class(RW | PAGE_NOCACHE), 2);
        assert_eq!(protect_class(RW | PAGE_GUARD), 3);
        assert_eq!(protect_class(PAGE_READONLY), 3);
        let map = paint(vec![(0x1000_0000, 0x100_0000, 0x4)]);
        let mut w = Walk { block: 32 * MIB, ..Walk::default() };
        w.add(&map, 0x4000_0000, 32 * MIB, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x6000_0000, 0x1000, MEM_COMMIT, MEM_PRIVATE, RW | PAGE_WRITECOMBINE);
        // The title's, and a mapped region: not the private rest.
        w.add(&map, 0x1000_0000, 0x4_0000, MEM_COMMIT, MEM_PRIVATE, RW);
        w.add(&map, 0x7000_0000, 2 * MIB, MEM_COMMIT, MEM_MAPPED, RW);
        assert_eq!(w.rest_sizes[2], [1, 32 << 20, 0, 0]);
        assert_eq!(w.rest_sizes[0], [1, 0x1000, 0, 0]);
        assert_eq!(w.rest_protects, [32 << 20, 0x1000, 0, 0]);
        assert_eq!(w.samples.iter().filter(|s| s.2 == 2).count(), 128, "one page in each 256 KiB of the block");
        assert!(w.samples.iter().filter(|s| usize::from(s.1) != REST).all(|s| s.2 == NO_CLASS));
        // The line: the classes, our blocks beside those of a block's size,
        // and the unknown less the card's own memory.
        let mut rest_sizes = [[0u64; 4]; 5];
        rest_sizes[0] = [5000, 2 << 30, 400, 300];
        rest_sizes[2] = [271, 271 * (32 << 20), 100, 0];
        let walk = Walk {
            private: 16 << 30,
            block: 32 * MIB,
            rest_sizes,
            rest_protects: [12 << 30, 1 << 30, 0, 3 << 30],
            ..Default::default()
        };
        let text = text(&findings(walk));
        // 16,384 - 1,024 - 512 - 512 - 1,024 (as below); less 2,048 of the card's.
        assert!(text.contains("Unknown: 13312 MB of the private rest"), "{text}");
        // Whose the largest other heap is.
        assert!(
            text.contains(
                "The largest other heap, 1024 MB: of its 1000 blocks walked, 62 looked at (one in sixteen) hold by their bytes: objects of amdxc64.dll 75% (about 768 MB), other data 25% (about 256 MB); made 3 of the process's 9 heaps."
            ),
            "{text}"
        );
        // The card's memory the CPU maps.
        assert!(
            text.contains(
                "The card's memory the CPU maps (resizable BAR) 2048 MB (windows in blocks 2048, mapped card buffers 0, GPU upload buffers 0, the graphics heap's twin 0): in the private commit, never in the working set"
            ),
            "{text}"
        );
        assert!(text.contains(" under 1 MiB 5000 (2048 MB, 25%);"), "{text}");
        assert!(
            text.contains("a block's size 271 (8672 MB, 100%) [32 MiB; blocks of ours of that size: textures' 271, windows' 47, card sides' 30];"),
            "{text}"
        );
        assert!(
            text.contains("By protection: read-write 12288 MB, write-combined 1024 MB, uncached 0 MB, other (guard pages, read-only, code, none) 3072 MB."),
            "{text}"
        );
        assert!(text.contains("block's size, out of the working set, come to the blocks): 11264 MB."), "{text}");
        // The RAM measure, and the same less F2's pictures (a tool's memory).
        assert!(
            text.contains(
                "The private commit less the card's own memory 3072 MB; less the recording's pictures kept in memory too (F2, \
                 MUD_REC_PICTURES_GB; 256 MB of Rust's big blocks) 2816 MB."
            ),
            "{text}"
        );
        assert!(text.contains("512 MB, 0 MB of them kept for reuse, 256 MB of them F2's pictures;"), "{text}");
        // The other heaps, the largest told one by one.
        assert!(
            text.contains("3 other heaps (the title's own, the driver's) 512 MB (256 MB), the largest of them 300 MB (250), 100 MB (90);"),
            "{text}"
        );
        let each = vec![[1, 1], [9, 2], [5, 5], [7, 1], [3, 0], [8, 8], [2, 2]];
        assert_eq!(largest(each), vec![[9, 2], [8, 8], [7, 1], [5, 5], [3, 0]], "the five most committed, the largest first");
    }

    #[test]
    fn heap_optimize_is_off_unless_given_seconds() {
        assert_eq!(heap_optimize_secs_of(None), 0);
        assert_eq!(heap_optimize_secs_of(Some("0")), 0);
        assert_eq!(heap_optimize_secs_of(Some("often")), 0);
        assert_eq!(heap_optimize_secs_of(Some(" 30 ")), 30);
    }

    /// What `MUD_HEAP_OPTIMIZE` gives back: 400 MB of small blocks made, nine
    /// in ten let go (the rest keep the heap from shrinking by itself), then
    /// the heaps optimised; the private working set and commit at each step
    /// (`cargo test --release -p mudskipper-gpu --lib
    /// ram::tests::heap_optimize_gives_back_what_is_free -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement on the PC it runs on"]
    fn heap_optimize_gives_back_what_is_free() {
        let look = || counted().map(|c| (c.private_working >> 20, c.private >> 20)).expect("the counters");
        let before = look();
        let blocks: Vec<Vec<u8>> = (0..100_000u32).map(|i| vec![i as u8; 4000]).collect();
        let made = look();
        let kept: Vec<Vec<u8>> = blocks.into_iter().enumerate().filter(|(i, _)| i % 10 == 0).map(|(_, b)| b).collect();
        let freed = look();
        let began = std::time::Instant::now();
        assert!(optimize_heaps_now(), "optimised");
        let took = began.elapsed();
        let after = look();
        eprintln!(
            "(private working set, private commit) MB: before {before:?}, 400 MB made {made:?}, nine in ten let go {freed:?}, \
             optimised in {took:?} {after:?}"
        );
        drop(kept);
    }

    /// Step 2 of the RAM plan: a heap block is told by its first bytes, a
    /// pointer into a module first.
    #[test]
    fn heap_blocks_are_told_by_their_first_bytes() {
        let modules = vec![(0x1000, 0x2000, "a.dll".to_owned())];
        assert_eq!(block_kind(&0x1800u64.to_le_bytes(), &modules), "objects of a.dll");
        assert_eq!(block_kind(&0x2000u64.to_le_bytes(), &modules), "other data", "the image's end is not in it");
        assert_eq!(block_kind(b"\x7fELF\x02\x01\x01\x00", &modules), "ELF code objects (compiled shaders)");
        assert_eq!(block_kind(b"DXBC\x01\x02\x03\x04", &modules), "DXBC or DXIL containers");
        assert_eq!(block_kind(&[0u8; 16], &modules), "zeros at their start");
        assert_eq!(block_kind(b"ab", &modules), "other data", "shorter than a pointer");
    }

    /// 0b of the RAM plan (2026-12-11): whether the system counts the
    /// card's memory the CPU maps (`D3D12_HEAP_TYPE_GPU_UPLOAD`, resizable
    /// BAR) in our (private) working set, against the PC's memory of an
    /// upload buffer: 256 MB of each made, written whole, and the counters
    /// and [`card_mapped_now`] looked at (`cargo test --release -p
    /// mudskipper-gpu --lib ram::tests::cards_mapped_memory_in_the_working_set
    /// -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement on the card it runs on"]
    fn cards_mapped_memory_in_the_working_set() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_HEAP_TYPE_UPLOAD,
            D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_GENERIC_READ,
            D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12Device, ID3D12Resource,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        const BYTES: usize = 256 << 20;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation on the default adapter.
        unsafe { D3D12CreateDevice(None, windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a device");
        let device = device.expect("a device");
        let make = |heap: D3D12_HEAP_TYPE| -> Option<(ID3D12Resource, *mut u8)> {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: BYTES as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let state = if heap == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COMMON };
            let mut buffer: Option<ID3D12Resource> = None;
            let mut data = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a buffer the CPU maps.
            unsafe {
                device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut buffer)
                    .ok()?;
                let b = buffer?;
                b.Map(0, None, Some(&mut data)).ok()?;
                // SAFETY: the mapping, `BYTES` long.
                std::ptr::write_bytes(data.cast::<u8>(), 1, BYTES);
                Some((b, data.cast()))
            }
        };
        let look = || {
            let c = counted().expect("the counters");
            (c.working >> 20, c.private_working >> 20, c.private >> 20)
        };
        let before = look();
        let Some((card, at)) = make(D3D12_HEAP_TYPE_GPU_UPLOAD) else {
            eprintln!("no GPU upload heap here (resizable BAR off?)");
            return;
        };
        card_mapped(at, BYTES as u64, "GPU upload buffers");
        let with_card = look();
        let noted = card_mapped_now().0[2];
        let (pc, _) = make(D3D12_HEAP_TYPE_UPLOAD).expect("an upload buffer");
        let with_pc = look();
        eprintln!(
            "(working set, private working set, private commit) MB: before {before:?}; with 256 MB of the card's memory mapped and \
             written {with_card:?} ({} MB of it noted); with 256 MB of upload memory more {with_pc:?}",
            noted >> 20,
        );
        drop((card, pc));
    }

    /// Whether the card's own memory shows in the walk's private memory on
    /// this driver: eight heaps of 32 MiB of it made, the private commit,
    /// the walk's private memory and its regions of 32 MiB before and after
    /// (a measurement on the card it runs on: `cargo test -p mudskipper-gpu
    /// --lib ram::tests::cards_memory_in_the_walk -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement on the card it runs on"]
    fn cards_memory_in_the_walk() {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12CreateDevice,
            ID3D12Device, ID3D12Heap,
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain creation on the default adapter.
        unsafe { D3D12CreateDevice(None, windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a device");
        let device = device.expect("a device");
        let look = || {
            let c = counted().expect("the counters");
            let w = walk();
            let private = w.private + w.title.iter().map(|t| t[0]).sum::<u64>();
            (c.private >> 20, private >> 20, w.rest_sizes[2][0], w.rest_sizes[2][1] >> 20, w.rest_sizes[2][2] - w.rest_sizes[2][3])
        };
        let before = look();
        let heaps: Vec<ID3D12Heap> = (0..8)
            .map(|_| {
                let desc = D3D12_HEAP_DESC {
                    SizeInBytes: 32 << 20,
                    Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    Alignment: 0,
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                };
                let mut heap: Option<ID3D12Heap> = None;
                // SAFETY: plain creation.
                unsafe { device.CreateHeap(&desc, &mut heap) }.expect("a heap");
                heap.expect("a heap")
            })
            .collect();
        let after = look();
        println!(
            "with 8 heaps of 32 MiB of the card's memory: the private commit {} -> {} MB; the walk's private memory {} -> {} MB; \
             its regions of 32 MiB {} -> {} ({} -> {} MB; sampled pages out of the working set {} -> {})",
            before.0, after.0, before.1, after.1, before.2, after.2, before.3, after.3, before.4, after.4
        );
        drop(heaps);
    }

    /// A line's findings for [`text`], with `walk`.
    fn findings(walk: Walk) -> Found {
        Found {
            counted: Some(Counted { private: 5 << 30, shared: 3 << 30, working: 4 << 30, ..Default::default() }),
            walk: Some(walk),
            heaps: Some(([1 << 30, 1 << 29], [1 << 29, 1 << 28], 3)),
            largest_heaps: vec![[300 << 20, 250 << 20], [100 << 20, 90 << 20]],
            big: [1 << 29, 0],
            d3d12: [1 << 29, 1 << 29, 0, 0],
            kinds: Some([MEM_PRIVATE, MEM_PRIVATE]),
            sections: [2, 6 << 30, 1],
            kept: [3, 1 << 20, 4, 1 << 20, 1 << 28, 0, 0],
            card: Some([20 << 30, 2 << 30, 30 << 30, 1 << 30]),
            lists: [600, 10, 20 << 20, 2, 4 << 20, 0, 3, 3 << 20],
            never_reset: 7,
            preludes: [0, 8, 4],
            cmdpool: [10, 0, 0, 0, 0, 100],
            idle: [40, 2],
            staging_line: "staging blocks of textures 0 MB".to_owned(),
            staged: [5, 50 << 20, 4],
            staged_gone: [1, 1 << 20],
            touch: [16, 1 << 20, 2, 1 << 21, 1, 1 << 30, 3],
            phases: [5, 300, 20, 10, 60, 40, 7],
            blocks: [271, 47, 30],
            pictures: 256 << 20,
            card_mapped: [2 << 30, 0, 0, 0],
            heap_identity: Some((
                1 << 30,
                1000,
                62,
                vec![("objects of amdxc64.dll".to_owned(), 3 << 20), ("other data".to_owned(), 1 << 20)],
                "made 3 of the process's 9 heaps".to_owned(),
            )),
            small: [600 << 20, 200 << 20],
            mimalloc: None,
        }
    }

    #[test]
    fn the_line_says_the_unknown_rest() {
        let walk = Walk {
            private: 4 << 30,
            mapped: 1 << 30,
            regions: 5,
            ms: 7,
            sampled: [[0, 0], [0, 0], [0, 0], [0, 0], [0, 0], [4, 1], [0, 0]],
            ..Default::default()
        };
        let found = Found {
            counted: Some(Counted { private: 5 << 30, shared: 3 << 30, working: 4 << 30, ..Default::default() }),
            walk: Some(walk),
            heaps: Some(([1 << 30, 1 << 29], [1 << 29, 1 << 28], 3)),
            largest_heaps: Vec::new(),
            big: [1 << 29, 0],
            d3d12: [1 << 29, 1 << 29, 0, 0],
            kinds: Some([MEM_PRIVATE, MEM_PRIVATE]),
            sections: [2, 6 << 30, 1],
            kept: [3, 1 << 20, 4, 1 << 20, 1 << 28, 0, 0],
            card: Some([20 << 30, 2 << 30, 30 << 30, 1 << 30]),
            lists: [600, 10, 20 << 20, 2, 4 << 20, 0, 3, 3 << 20],
            never_reset: 7,
            preludes: [0, 8, 4],
            cmdpool: [10, 0, 0, 0, 0, 100],
            idle: [40, 2],
            staging_line: "staging blocks of textures 0 MB".to_owned(),
            staged: [5, 50 << 20, 4],
            staged_gone: [1, 1 << 20],
            touch: [16, 1 << 20, 2, 1 << 21, 1, 1 << 30, 3],
            phases: [5, 300, 20, 10, 60, 40, 7],
            blocks: [0, 0, 0],
            pictures: 0,
            card_mapped: [0; 4],
            heap_identity: None,
            small: [0; 2],
            mimalloc: None,
        };
        let text = text(&found);
        assert!(text.contains("the card's own memory in use 2048 MB (it counts against the commit, never in the working set), the PC's memory the card uses 1024 MB, the rest 2048 MB"), "{text}");
        assert!(text.contains("518 allocators, at least 518 MB (600 host lists alive, 500 with one, 42 of them idle ready to record (40 drawing, 2 compute), 7 never reset; 0 preludes of their own; 8 allocators and 4 lists pooled"), "{text}");
        assert!(text.contains("staging buffers textures keep for their next refresh 5 (50 MB; 4 in the table)"), "{text}");
        assert!(text.contains("1 reservations of 1024 MB made without their commit; since the start 16 pages (1 MB) committed at a touch, 2 ranges"), "{text}");
        assert!(text.contains("3 faults found their page committed by another meanwhile"), "{text}");
        assert!(text.contains("ours (or not given to a title list yet) 5, handed to a title list at its submission and nothing recorded since 300, a title list's open 20"), "{text}");
        assert!(text.contains("private commit 5120 MB and shared commit 3072 MB (the system's commit for us 8192 MB)"), "{text}");
        assert!(text.contains("a walk of 5 regions in 7 ms)"), "{text}");
        assert!(text.contains("our D3D12 buffers in the PC's memory 1024 MB"), "{text}");
        assert!(text.contains("their memory upload private, shared private"), "{text}");
        // 4,096 - 1,024 (the process heap) - 512 (others) - 512 (big) - 1,024 (D3D12).
        assert!(text.contains("Unknown: 1024 MB of the private rest"), "{text}");
        assert!(text.contains("the private rest 3072 of 4096 MB;"), "{text}");
        let text = super::text(&Found { kinds: Some([MEM_MAPPED, MEM_MAPPED]), walk: None, ..found });
        assert!(!text.contains("Unknown"), "{text}");
    }

    /// With Rust's blocks in mimalloc (2026-12-13): its committed memory is
    /// told and explained, our blocks are not taken out of the process
    /// heap's allocated bytes, and without the heaps summed the unknown says
    /// what it holds.
    #[test]
    fn the_line_tells_mimalloc() {
        let walk = || Walk { private: 4 << 30, regions: 5, ms: 7, ..Default::default() };
        let found = Found { mimalloc: Some([256 << 20, 512 << 20]), ..findings(walk()) };
        let text = text(&found);
        assert!(
            text.contains("the process heap 1024 MB committed (512 MB allocated: the C and C++ runtimes' of the driver, D3D12 and the other libraries; our blocks are mimalloc's)"),
            "{text}"
        );
        assert!(
            text.contains("Rust's blocks under 1 MiB in mimalloc (MUD_MIMALLOC) 256 MB committed (with its free pages not yet given back) of 512 MB reserved, 600 MB of blocks alive, of them the title's XMemAlloc 200 MB;"),
            "{text}"
        );
        // 4,096 - 1,024 (the process heap) - 512 (others) - 256 (mimalloc) - 512 (big) - 1,024 (D3D12).
        assert!(text.contains("Unknown: 768 MB of the private rest (the driver's own"), "{text}");
        let text = super::text(&Found { heaps: None, mimalloc: Some([256 << 20, 512 << 20]), ..findings(walk()) });
        assert!(text.contains("the heaps not summed (MUD_RAM_HEAPS=1); Rust's blocks under 1 MiB in mimalloc (MUD_MIMALLOC) 256 MB committed (with its free pages not yet given back) of 512 MB reserved;"), "{text}");
        // 4,096 - 256 (mimalloc) - 512 (big) - 1,024 (D3D12).
        assert!(text.contains("Unknown: 2304 MB of the private rest (the heaps: the title's own, the runtimes' and the driver's; "), "{text}");
    }
}
