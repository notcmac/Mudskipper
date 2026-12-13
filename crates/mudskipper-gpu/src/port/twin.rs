//! Renderer port 1's memory in the card's own memory (`MUD_PORT_TWIN=1`;
//! off by default, an NVIDIA card's start settings turn it on:
//! `crate::maker`). Off, nothing here runs and port 1 is as before.
//!
//! In place, the title's 32-bit graphics heap (its ring of constants, and
//! what the skinning passes write through one view of all of it) is the
//! PC's memory, which the card reads across the bus. An RX 7900 XTX takes
//! that well. An RTX 5070 Ti (driver 616.92, 2026-12-05) does not: the
//! title's mesh programs took 95.6 ms of the card a frame with the heap in
//! place and 12.3 ms with it in the card's memory, the whole frame 4-5 fps
//! against 11-15 (runs mesh-quad-counts-notes and copied-slots-393k,
//! docs/nvidia-port-runlog.md).
//!
//! So here a region of port 1 is opened on a **twin**: memory of the card's
//! own that the CPU maps (`D3D12_HEAP_TYPE_GPU_UPLOAD`, a resizable BAR), of
//! the region's size, the title's buffers and windows placed in it at the
//! same offsets as in place. The card reads and writes the twin; the title's
//! CPU keeps its own memory. What in place made one memory is kept so in
//! both directions:
//!
//! - **Up** ([`sync`], from `crate::host::cq`'s `execute`, before each
//!   submission goes to the card): of the 64 KiB blocks the write watch
//!   found written since the last sync (`crate::watch`: guarded, a write
//!   faults once and is noted), the bytes that differ from what was last
//!   sent go up. A block holds constants the CPU writes and vertices the
//!   skinning passes write between two submissions of one frame: sent whole
//!   it would put the CPU's old bytes over the card's new ones (run
//!   port-twin-whole: characters torn into shards).
//! - **Back** (a thread of its own, about once a frame): behind a submission
//!   that has landed the twin is copied to the PC's memory (a copy queue of
//!   ours, 185 MB across the bus, beside the drawing queue), and what
//!   shaders changed there goes into the title's memory and into what was
//!   sent, word by word, where the CPU has not written since. Without it the
//!   title's memory never held what shaders wrote: a byte the CPU wrote
//!   again with the value it had before (its ring of constants comes round
//!   to the same places with the same values) differed from nothing that was
//!   sent, and the skinning passes' vertices stayed under it (run
//!   port-twin-1: vehicles, characters and roads in shards); and code of
//!   ours that reads this memory on the CPU (fills of constant buffers) read
//!   what the CPU had, as the copies of it did.
//!
//! Both of those know what the CPU wrote only by its values: the write watch
//! notes view memory (the title's pages as `xmem` maps them) by 64 KiB
//! blocks, so a block's bytes are compared with what was sent, and a byte
//! the CPU wrote again with the value it had before is not seen. Every run
//! on views came out in shards (runs port-twin-*, port-twin-back-*,
//! docs/nvidia-port-runlog.md). So, **exact** (the default with the
//! switch; `MUD_PORT_TWIN_PRIVATE=0` goes back to views, a diagnostic):
//! `xmem` makes the title's 32-bit graphics heap one block of private memory
//! the kernel watches for writes ([`private_heap_wanted`],
//! [`private_heap_made`]); the title's splits, page mappings and parts in it
//! are answered without doing anything, the physical pages it gives for it
//! stay unused. The kernel names each 4 KiB page written, whatever the value
//! written, and a sync sends exactly those pages whole ([`Twin::sync_parts`];
//! nothing read back). It draws whole without the launcher's Fast choice
//! (runs twin-safe and twin-nofast, 13-14 fps against 4-5 in place; an NVIDIA
//! card's runs leave Fast out, the launcher's `Choices::fast_in_effect`) and
//! in shards with it (runs twin-fast-a, twin-fast-a1), the twin's own counts
//! the same in both. The shards are Fast's `MUD_MESH_REAL_COUNTS=1` (mesh
//! programs giving the host their own counts; run bis-meshcounts), not the
//! twin. The runs before those, all with Fast, were taken to show that
//! the title's constants sharing 4 KiB pages with what the skinning passes
//! write tears it. The heap's first two parts
//! ([`HEAP_PREFIX`]) stay off the twin, in place at the title's own address
//! ([`prefix_in_place`]). A build with this design ran on this PC at 27.5
//! fps with skinned characters whole (the RTX 5070 tree's, 2026-12-05
//! 02:32); that build also patches the title's code to place its constant
//! buffers on 256 bytes, as `mudskipper_loader::constant_ring` does here
//! (`MUD_TITLE_CBV_ALIGN=256`); those read in the twin where the title wrote
//! them ([`constants_at`]). The twin is synced as the title submits
//! ([`title_submits`]), as that build's is.
//!
//! What it assumes (as in place, a run that breaks one shows a wrong
//! picture, not a crash):
//! 1. The title does not rewrite bytes a submission still reads (the
//!    console's rule): a sync sends what the CPU wrote up to now, which may
//!    be newer than what an earlier submission was recorded against.
//! 2. What shaders write reaches the CPU's memory a frame or so later, not
//!    as each submission lands. Parts of the region sent up after the
//!    submission a read-back runs behind are left to the next read-back.
//! 3. A word the title writes between the read-back's look at it and its
//!    write is lost (a window of a few instructions).
//! 4. Exact: a 4 KiB page the CPU writes holds no bytes shaders wrote that
//!    are read later (the CPU's page is sent over them); nothing on the CPU
//!    needs what shaders wrote in the twin's part of the heap; the title does
//!    not rely on two addresses showing the same pages of the heap.
//!
//! The design of a card-memory twin of this heap, the heap as private
//! memory the kernel watches included, is the one of the RTX 5070 tree's
//! `heap_twin` (a contributor's, credited in docs/nvidia-port-runlog.md);
//! none of its code is used: this is written for this tree's port, `xmem`
//! and write watch.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// The parts a sync compares and a read-back looks through first.
const PART: usize = 4096;

/// The lines a sync's generation is kept for, and a read-back skips. Kept
/// for 4 KiB parts, a read-back skipped 1,100 parts a frame that the CPU
/// had sent bytes of since: those where its constants and the skinning
/// passes' vertices lie side by side, where what shaders wrote was then
/// never brought back (run port-twin-back-fills).
const LINE: usize = 64;

/// Syncs between two read-backs asked for (about 20 a frame).
const BACK_EVERY: u64 = 16;

/// `MUD_PORT_TWIN=1` (read once), or `MUD_HEAP_FEED=2` with the title's
/// heap hooks all in (the fed twin on any card, `crate::heapfeed`), with
/// renderer port 1 on.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    (*ON.get_or_init(|| std::env::var("MUD_PORT_TWIN").is_ok_and(|v| v.trim() == "1")) || crate::heapfeed::twin_wanted()) && super::on()
}

/// What shaders wrote is brought back (`MUD_PORT_TWIN_BACK=0`: not, a
/// diagnostic).
fn back_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_PORT_TWIN_BACK").is_ok_and(|v| v.trim() == "0"))
}

/// Diagnostic, `MUD_PORT_TWIN_WHOLE=1`: a written block goes up whole, not
/// only the bytes that differ from what was sent.
fn whole() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_PORT_TWIN_WHOLE").is_ok_and(|v| v.trim() == "1"))
}

/// Diagnostic, `MUD_PORT_TWIN_PARTS=1`: of a written block, a 4 KiB part in
/// which any byte differs from what was sent goes up whole (as a write watch
/// of 4 KiB pages would send it), not only the bytes that differ.
fn parts() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_PORT_TWIN_PARTS").is_ok_and(|v| v.trim() == "1"))
}

/// Twins synced as the title submits ([`title_submits`]; on with the twin,
/// `MUD_PORT_TWIN_AT_SUBMIT=0`: only at our submissions, a diagnostic).
fn at_title_submit() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_PORT_TWIN_AT_SUBMIT").is_ok_and(|v| v.trim() == "0"))
}

/// An exact twin sends each 4 KiB page the kernel names whole
/// ([`Twin::sync_parts`]); diagnostic, `MUD_PORT_TWIN_EXACT_WORDS=1`: only
/// its 8-byte words that differ from what was sent.
fn exact_whole() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_PORT_TWIN_EXACT_WORDS").is_ok_and(|v| v.trim() == "1"))
}

/// Exact (`MUD_PORT_TWIN_PRIVATE`, on unless `0`, with the twin on): the
/// title's graphics heap as private memory the kernel watches.
fn private_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_PORT_TWIN_PRIVATE").is_ok_and(|v| v.trim() == "0")) && on()
}

/// How the title asks for its 32-bit graphics heap: one
/// reservation below 4 GiB of this allocation type (`MEM_RESERVE |
/// MEM_RESERVE_PLACEHOLDER`) and size (185 MiB), later split into five parts
/// that are given physical pages. No other reservation of its asks for both.
const HEAP_KIND: u32 = 0x4_2000;
const HEAP_BYTES: usize = 0xb90_0000;
/// The heap's first two parts (10 MiB and 1 MiB): kept off the twin, copied
/// as other title memory. The three after them (the transient pool, the
/// per-frame arenas, the constant heaps: what shaders read and write through
/// one view of all of it) are the twin's.
pub(super) const HEAP_PREFIX: usize = 0xb0_0000;

/// The heap's first two parts in place at the title's own address, as port
/// 1 has them without a twin (`MUD_PORT_TWIN_PREFIX_COPIED=1`: copied as
/// other title memory, a diagnostic). In run twin-prefix-in-place no title
/// buffer or window asked for them through port 1 at all; the picture was
/// as torn as with them copied.
pub(super) fn prefix_in_place() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("MUD_PORT_TWIN_PREFIX_COPIED").is_ok_and(|v| v.trim() == "1"))
}

/// The private heap, `[start, end)` (end 0: none).
static PRIVATE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// For `xmem`: the allocation type and size of the reservation to make
/// private memory the kernel watches, committed at once (exact twin on,
/// none made yet); `None`: reserve as always.
pub fn private_heap_wanted() -> Option<(u32, usize)> {
    (private_on() && PRIVATE[1].load(Ordering::Acquire) == 0).then_some((HEAP_KIND, HEAP_BYTES))
}

/// For `xmem`: the title's graphics heap is private memory the kernel
/// watches, at `[at, at + len)`.
pub fn private_heap_made(at: usize, len: usize) {
    PRIVATE[0].store(at, Ordering::Release);
    PRIVATE[1].store(at + len, Ordering::Release);
    tracing::info!(
        at = format_args!("{at:#x}"),
        mb = len >> 20,
        twin = format_args!("{:#x}", at + HEAP_PREFIX),
        "renderer port 1: the title's graphics heap is private memory the kernel watches for writes; past its first two parts, a twin in the \
         card's memory, sent the 4 KiB pages the CPU wrote (MUD_PORT_TWIN)"
    );
}

/// The private heap ([`private_heap_made`]), if any. (Also for A2,
/// `crate::watch`'s `MUD_ASK_COLD`, which leaves it to this file's cold blocks.)
pub(crate) fn private_heap() -> Option<(usize, usize)> {
    let end = PRIVATE[1].load(Ordering::Acquire);
    (end != 0).then(|| (PRIVATE[0].load(Ordering::Acquire), end))
}

/// A region's twin.
pub(super) struct Twin {
    /// Title memory `[start, end)`.
    start: usize,
    end: usize,
    pub(super) heap: ID3D12Heap,
    /// A buffer over all of the heap, mapped: the CPU writes the twin through
    /// it and never reads it (a read crosses the bus a few bytes at a time);
    /// the read-back copies out of it.
    whole: ID3D12Resource,
    mapped: usize,
    /// In the private heap: the kernel names the pages written, which go up
    /// whole ([`Twin::sync_parts`]; `sent` keeps no bytes, but with
    /// `MUD_PORT_TWIN_EXACT_WORDS=1`, where their words that differ from it
    /// go up).
    exact: bool,
    sent: Mutex<Sent>,
    /// The sync generation of the last sync, for a read-back asked after it.
    generation: AtomicU32,
    /// A read-back asked for: behind which submission, and the generation
    /// of that submission's sync.
    asked: Mutex<Option<(u64, u32)>>,
    ask: Condvar,
    /// The read-back thread is at work or asked: no other asking.
    busy: AtomicBool,
    /// Syncs since the last read-back was asked for.
    since_back: AtomicU64,
    /// The region was forgotten: the read-back thread ends.
    gone: AtomicBool,
    /// An exact twin's blocks and whether they are cold ([`cold_after`]).
    cold: Option<Arc<Cold>>,
}

// SAFETY: D3D12 objects are free-threaded; `mapped` is an address written
// under `sent`'s lock only.
unsafe impl Send for Twin {}
// SAFETY: as above.
unsafe impl Sync for Twin {}

/// What went up last: the region's bytes as sent (and as brought back), the
/// write watch's asking up to which the CPU's writes are in them, the sync
/// generation (one up each sync) and, for each 64-byte line, the generation
/// that last sent bytes of it.
struct Sent {
    bytes: Vec<u8>,
    after: u64,
    generation: u32,
    lines: Vec<u32>,
}

/// The twins of the regions open now ([`sync`] goes through them).
static TWINS: Mutex<Vec<Arc<Twin>>> = Mutex::new(Vec::new());
/// Whether any twin is open (a quick look for [`sync`]).
static ANY: AtomicBool = AtomicBool::new(false);
/// The submission last synced for ([`sync`] once each).
static LAST: AtomicU64 = AtomicU64::new(u64::MAX);

/// Since the last frame line: syncs, blocks found written, bytes sent,
/// microseconds; askings the watch could not answer; then since the start:
/// twins made, their bytes, refused. Then since the last frame line:
/// read-backs, bytes merged, parts skipped (sent since), microseconds
/// copying, microseconds merging, waits for a submission that timed out;
/// constant buffers read in a twin where the title wrote them, and in a
/// twin's region filled at submission ([`constants_at`]); syncs at our
/// submissions left out (synced as the title submitted); microseconds an
/// exact twin's syncs asked the write watch ([`Twin::parts_due`]); with
/// `MUD_TWIN_ASIDE` ([`aside`]) syncs handed to our copier, its
/// microseconds doing them, and the waits for them ([`settle`]) and their
/// microseconds; syncs the copier found queued behind one of the same twin
/// as it took that one, and those of them done with it ([`merge`]).
static STATS: [AtomicU64; 24] = [const { AtomicU64::new(0) }; 24];

/// The twin of title memory `[start, start + bytes)` (64 KiB aligned,
/// committed): the heap made, the region's bytes copied in, its blocks
/// watched from now on, and what shaders write there brought back by a
/// thread of its own. `Err` says why not (the region then goes in place as
/// before).
pub(super) fn make(device: &ID3D12Device, start: usize, bytes: usize) -> Result<Arc<Twin>, String> {
    let host = crate::host::host().ok_or("no host device")?;
    if !host.mapped_card_memory() {
        return Err("the driver has no card memory the CPU maps (resizable BAR off?)".into());
    }
    let end = start + bytes;
    // Watched from here on: what the title writes after this asking is sent
    // at the next sync; what it wrote before is in the copy just below.
    let (after, _) = crate::watch::writes(start, end, true).ok_or("the write watch does not answer for the region")?;
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes as u64,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateHeap(&desc, &mut heap) }.map_err(|e| format!("no heap of {} MB in the card's memory: {e}", bytes >> 20))?;
    let heap = heap.ok_or("no heap")?;
    // (`MUD_HEAP_PRIORITY`: card memory the CPU maps, elevated; 2026-12-13.)
    crate::heap_priority::set(device, &heap, crate::heap_priority::Kind::CardMapped, bytes as u64);
    // (`MUD_VRAM_LEDGER`: the card's memory by owner, `crate::vram`.)
    static SLOT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    crate::ledger::note(&heap, crate::ledger::slot_in(&SLOT, "the 32-bit graphics heap's twin", true), bytes as u64, || {
        format!("the twin of the title's graphics memory {start:#x}+{bytes:#x}")
    });
    let whole = place(device, &heap, 0, bytes as u64).map_err(|e| format!("no buffer over the heap: {e}"))?;
    let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
    let none = D3D12_RANGE { Begin: 0, End: 0 };
    // SAFETY: a live buffer in a heap the CPU maps; nothing is read.
    unsafe { whole.Map(0, Some(&none), Some(&mut data)) }.map_err(|e| format!("not mapped: {e}"))?;
    if data.is_null() {
        return Err("mapped at null".into());
    }
    // (Whether the system counts it in our working set: `crate::ram`.)
    crate::ram::card_mapped(data.cast(), bytes as u64, "the graphics heap's twin");
    crate::host::name(&whole, || format!("twin of the title's graphics memory {start:#x}+{bytes:#x}"));
    let exact = private_heap().is_some_and(|(heap, heap_end)| heap <= start && end <= heap_end);
    // Fed (`crate::heapfeed`): an exact twin is filled and listed under the
    // feed's lock, so that no announcement falls between the two.
    let mut held = if exact { crate::heapfeed::hold() } else { None };
    // (A page the title writes meanwhile is found written after `after` and
    // goes up at the first sync.) Exact too keeps what was sent: of a page
    // the kernel names, only the words that differ from it go up
    // ([`Twin::sync_parts`]).
    let sent = if exact && exact_whole() {
        // SAFETY: committed title memory (the caller's), and the mapping of
        // a buffer of `bytes`; the twin is ours alone until it is in `TWINS`.
        unsafe { std::ptr::copy_nonoverlapping(start as *const u8, data.cast::<u8>(), bytes) };
        Sent { bytes: Vec::new(), after, generation: 0, lines: Vec::new() }
    } else {
        // SAFETY: as above.
        let sent_bytes = unsafe { std::slice::from_raw_parts(start as *const u8, bytes) }.to_vec();
        // SAFETY: as above.
        unsafe { std::ptr::copy_nonoverlapping(sent_bytes.as_ptr(), data.cast::<u8>(), bytes) };
        Sent { bytes: sent_bytes, after, generation: 0, lines: vec![0; bytes.div_ceil(LINE)] }
    };
    let twin = Arc::new(Twin {
        start,
        end,
        heap,
        whole,
        mapped: data as usize,
        exact,
        sent: Mutex::new(sent),
        generation: AtomicU32::new(0),
        asked: Mutex::new(None),
        ask: Condvar::new(),
        busy: AtomicBool::new(false),
        since_back: AtomicU64::new(0),
        gone: AtomicBool::new(false),
        cold: exact.then(|| Arc::new(Cold::new(start, end))),
    });
    // (Exact: nothing is read back. What it would merge into the title's
    // memory the kernel would name as written, and its pages would go up
    // over what shaders wrote since.)
    if back_on() && !exact {
        let reader = twin.clone();
        if let Err(e) = std::thread::Builder::new().name("port twin read-back".into()).spawn(move || reader.back_loop()) {
            return Err(format!("no read-back thread: {e}"));
        }
    }
    TWINS.lock().unwrap_or_else(|e| e.into_inner()).push(twin.clone());
    ANY.store(true, Ordering::Release);
    if let Some(cold) = &twin.cold {
        COLDS.write().unwrap_or_else(|e| e.into_inner()).push(cold.clone());
    }
    if let Some(held) = held.as_mut() {
        held.filled(start, bytes);
    }
    drop(held);
    STATS[5].fetch_add(1, Ordering::Relaxed);
    STATS[6].fetch_add(bytes as u64, Ordering::Relaxed);
    tracing::info!(
        start = format_args!("{start:#x}"),
        mb = bytes >> 20,
        exact,
        back = back_on() && !exact,
        "renderer port 1: a region of the title's graphics memory on a twin in the card's memory, what the CPU wrote sent before each submission \
         (MUD_PORT_TWIN)"
    );
    Ok(twin)
}

/// A refused twin, counted for the frame line.
pub(super) fn refused() {
    STATS[7].fetch_add(1, Ordering::Relaxed);
}

/// A buffer of `size` bytes at `offset` of a twin's heap, which shaders may
/// read and write, in the common state.
pub(super) fn place(device: &ID3D12Device, heap: &ID3D12Heap, offset: u64, size: u64) -> windows::core::Result<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut placed: Option<ID3D12Resource> = None;
    // SAFETY: plain creation in a live heap.
    unsafe { device.CreatePlacedResource(heap, offset, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut placed)? };
    placed.ok_or_else(windows::core::Error::empty)
}

/// The twins over `[at, end)` are not synced any more (their regions are
/// forgotten: the title mapped other pages there).
pub(super) fn forget(at: usize, end: usize) {
    // (The copies handed over so far are done before the region is let go;
    // one handed over after this skips a twin marked gone.)
    settle();
    let mut twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    for twin in twins.iter().filter(|t| t.end > at && t.start < end) {
        twin.gone.store(true, Ordering::Release);
        twin.ask.notify_all();
    }
    twins.retain(|t| t.end <= at || t.start >= end);
    ANY.store(!twins.is_empty(), Ordering::Release);
    drop(twins);
    // Cold blocks there opened, and no fault there taken for ours any more.
    let mut colds = COLDS.write().unwrap_or_else(|e| e.into_inner());
    for cold in colds.iter().filter(|c| c.end > at && c.start < end) {
        cold.open(cold.start, cold.end);
    }
    colds.retain(|c| c.end <= at || c.start >= end);
    drop(colds);
    crate::heapfeed::forgotten(at, end);
}

/// The title said it wrote title memory `[from, to)` (`crate::heapfeed`,
/// under the feed's lock): what of it an exact twin holds is copied into
/// the twin's mapping now, from title memory, and is out (write-combined)
/// before this returns, so before any submission the title makes after its
/// announcement. The bytes put in.
pub(crate) fn fed(from: usize, to: usize) -> usize {
    if !ANY.load(Ordering::Acquire) {
        return 0;
    }
    let twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    let mut put = 0;
    for twin in twins.iter().filter(|t| t.exact && t.end > from && t.start < to) {
        let (a, b) = (from.max(twin.start), to.min(twin.end));
        // SAFETY: committed title memory of the twin's region, and the
        // twin's mapping of the same bytes (the CPU never reads it).
        unsafe { std::ptr::copy_nonoverlapping(a as *const u8, (twin.mapped + (a - twin.start)) as *mut u8, b - a) };
        put += b - a;
    }
    drop(twins);
    if put > 0 {
        std::sync::atomic::fence(Ordering::SeqCst);
    }
    put
}

/// `MUD_TWIN_ASIDE` (on by default, `0`: off; `MUD_AB` switches it while the title
/// runs): an exact twin's sync as the title submits ([`title_submits`]) is
/// handed whole to a thread of ours that starts on it at once ([`hand`]):
/// the write watch's asking which 4 KiB pages the CPU wrote, and their copy
/// into the twin's mapping. The syncs took 0.55 ms of each of the title's
/// `ExecuteCommandLists`, two thirds of it the asking, 4.4 ms a frame (the
/// user's drive of 2026-12-10, recording 044703: "the graphics heap's twin
/// sent up 17-20 ms" a quarter second in HITCH lines). Only a submission
/// that goes to the line (`MUD_ASYNC_SUBMIT`) does so; the line's thread
/// waits for all the syncs handed over so far before it works on what it
/// holds, and so does each submission of ours before it goes to the card
/// ([`settle`]).
///
/// What [`title_submits`] holds to stays so: the sync starts as the title
/// submits, not a dozen submissions later at ours, so the CPU's copy of a
/// page goes up ahead of the card's writes of the submissions in between
/// (they run a dozen behind; a sync takes about half a millisecond), and
/// no submission reaches the card before the syncs asked ahead of it. What
/// a sync finds written and copies is title memory as of the copier's
/// asking, a moment after the title submitted: it may hold writes the CPU
/// made since for a later submission, which go up early (assumption 1 of
/// the module's head, as for a page the title writes while a sync copies
/// it); the asking resets the kernel's notes, so a page written after it is
/// found again by the next sync.
///
/// On by default since 2026-12-10 (`MUD_TWIN_ASIDE=0`: as before): in the
/// user's drive of that day (release, RT on, `MUD_AB=20`, recording 055514,
/// world frames) the title's `ExecuteCommandLists` time went from 4.9-5.0 ms
/// a frame to 0.02-0.03 ms; the copier did 7.2 syncs a frame in 4.15 ms of
/// its own, and our line waited for it 2.4 times a frame, 1.9 ms in all; no
/// shards were seen.
fn aside() -> bool {
    crate::toggled!("MUD_TWIN_ASIDE")
}

/// A copy handed to the twins' copier ([`aside`]).
type Handed = Box<dyn FnOnce() + Send>;

/// The copies handed over and not taken yet, in order: each with the twin
/// it syncs (its address; 0: not a sync, [`hand_sync`]).
static COPIES: Mutex<std::collections::VecDeque<(usize, Handed)>> = Mutex::new(std::collections::VecDeque::new());
static COPIES_COME: Condvar = Condvar::new();

/// W8 (`MUD_TWIN_MERGE=1`; off by default; `MUD_AB` can pick it): the
/// copier, taking a twin's sync while the title's later submits have queued
/// more syncs of the same twin behind it, does them as one: one asking of
/// the write watch and one copy of what it names, as of then, each of them
/// counted done. A sync asks the kernel about all of the twin's 174 MB
/// whatever the title wrote: 3.6-4.1 ms a frame of the copier's 5.3-5.8 in
/// the user's drive of 2026-12-10 (play-1796938358: 8 syncs a frame, 280
/// blocks of 64 KiB written), while our line waited for it 2-2.3 times a
/// frame, 2.2-2.5 ms. What it changes: none. The copier reads title memory
/// when it gets to a sync, not as of the title's submit, so a sync done late
/// already holds the later submits' bytes; done together, the earlier one's
/// submission (which waits for it, [`settle`]) has them a little later. Not
/// with `MUD_TWIN_SNAPSHOT` or `MUD_TWIN_DIFFS`, which keep a sync's bytes
/// as of its own submit.
fn merge() -> bool {
    if snapshot() || diffs_on() {
        return false;
    }
    if let Some(on) = crate::ab::pick("MUD_TWIN_MERGE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| merge_of(std::env::var("MUD_TWIN_MERGE").ok().as_deref()))
}

/// [`merge`]'s switch as set: on only for `1`.
fn merge_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// W8 (`MUD_TWIN_COPIER_FAST=1`; off by default; read once, as the copier
/// starts: not with `MUD_AB`): the copier asks to run on the fast cores
/// (`crate::cores::keep_on_fast_cores`), as the line's other helpers do.
/// The kernel's walk of the twin's 174 MB took 132 µs on a fast core of
/// this PC's i9-14900KF and 284 µs on a slow one (a bench of the same
/// asking, 35 blocks of 64 KiB written between askings, 2026-12-10).
fn copier_fast() -> bool {
    copier_fast_of(std::env::var("MUD_TWIN_COPIER_FAST").ok().as_deref())
}

/// [`copier_fast`]'s switch as set: on only for `1`.
fn copier_fast_of(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Takes from `copies` the syncs right behind the one just taken that are
/// of the same twin (`tag`, not 0), if [`merge`]; how many there were, and
/// how many it took.
fn take_merged(copies: &mut std::collections::VecDeque<(usize, Handed)>, tag: usize, merge: bool) -> (u64, u64) {
    if tag == 0 {
        return (0, 0);
    }
    let behind = copies.iter().take_while(|(t, _)| *t == tag).count();
    if !merge {
        return (behind as u64, 0);
    }
    // (Not run: the one taken asks the watch after their submits.)
    copies.drain(..behind).for_each(drop);
    (behind as u64, behind as u64)
}
/// Copies handed over, and copies done (their writes out of the
/// write-combining buffers), since the start.
static HANDED: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);
/// Held to count a copy done ([`DONE`]) and to wait for one ([`settle`]).
static DONE_LOCK: Mutex<()> = Mutex::new(());
static DONE_COME: Condvar = Condvar::new();

/// `copy` goes to the twins' copier, a thread of ours (started at the first),
/// which does the copies one after the other in the order handed. (Every
/// copy handed now is a sync, [`hand_sync`].)
#[cfg(test)]
fn hand(copy: Handed) {
    hand_as(0, copy);
}

/// [`hand`] of a sync of the twin at `twin` ([`take_merged`]).
fn hand_sync(twin: &Arc<Twin>, copy: Handed) {
    hand_as(Arc::as_ptr(twin) as usize, copy);
}

/// [`hand`], with the twin a sync is of (`tag`; 0: none).
fn hand_as(tag: usize, copy: Handed) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("twin copier".into()).spawn(copier);
        if let Err(error) = spawned {
            tracing::error!(%error, "renderer port 1: no thread for the twins' copies (MUD_TWIN_ASIDE): copied where they are asked");
        }
    });
    let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    copies.push_back((tag, copy));
    HANDED.fetch_add(1, Ordering::AcqRel);
    drop(copies);
    COPIES_COME.notify_one();
    STATS[18].fetch_add(1, Ordering::Relaxed);
}

/// The twins' copier ([`hand`]).
fn copier() {
    if copier_fast() {
        crate::cores::keep_on_fast_cores("mudskipper-twin-copier");
    }
    loop {
        let (copy, merged) = {
            let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some((tag, copy)) = copies.pop_front() {
                    let (behind, merged) = take_merged(&mut copies, tag, merge());
                    STATS[22].fetch_add(behind, Ordering::Relaxed);
                    STATS[23].fetch_add(merged, Ordering::Relaxed);
                    break (copy, merged);
                }
                copies = COPIES_COME.wait(copies).unwrap_or_else(|e| e.into_inner());
            }
        };
        let began = std::time::Instant::now();
        // (A panic is the copy's alone: the submissions waiting for it go on.)
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(copy)).is_err() {
            tracing::error!("renderer port 1: a copy into a twin panicked (MUD_TWIN_ASIDE)");
        }
        // The writes to the mapping (write-combined) are out before the copy
        // counts as done: before any submission that waits for it is given
        // to the queue.
        std::sync::atomic::fence(Ordering::SeqCst);
        STATS[19].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
        let lock = DONE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // (The syncs done with it, [`merge`], are done too.)
        DONE.fetch_add(1 + merged, Ordering::AcqRel);
        drop(lock);
        DONE_COME.notify_all();
    }
}

/// `MUD_TWIN_SETTLE_LATE=1` (off by default; `MUD_AB` can pick it): the
/// line does not [`settle`] before it prepares the title's submissions
/// (`crate::queue::behind`'s `look`), only before each goes to the card
/// ([`sync`], from `crate::host::cq`'s `execute`, as always), so that the
/// copier's work for the title's later submissions runs beside the
/// preparing instead of ahead of it. In the heavy scene of 2026-12-10
/// (recording 131038) our side waited for the copier 1.6-1.8 ms a frame
/// (1.6-2 waits), the copier doing 7.8 syncs a frame in 4.3-4.9 ms, while
/// our line runs a dozen of the title's submissions behind. What it
/// changes: a step of ours that writes title memory in a twin's region
/// while preparing ([`wrote_through`]) may meet a copy of the same page
/// still under way; the sync at our submission sends such pages again
/// ([`ours`]).
pub(crate) fn settle_late() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_TWIN_SETTLE_LATE") {
        Some(bit) => Err(bit),
        None => Ok(std::env::var_os("MUD_TWIN_SETTLE_LATE").is_some_and(|v| v == "1")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// `MUD_TWIN_SETTLE_OWN` (on by default since 2026-12-11; `0` turns it off;
/// `MUD_AB` can pick it). In the A/B walk play-1796992428 (recording
/// 123351), our side waited for the copier 0.33-0.44 ms a frame with it,
/// against 1.83-2.01 without. The frame was 20.85 ms mean against 22.01
/// (median 19.7 against 21.0, p99 33.8 against 37.5), and nothing was seen
/// going wrong. With it, our side
/// waits for the copier only up to the syncs of the title submits whose
/// lists the submission holds ([`settle_for`]), not for every sync handed so
/// far, before it prepares a submission and before it sends it ([`sync`]).
/// As with [`settle_late`], the line does not wait before it looks at its
/// entries. In the walk RE1 of 2026-12-11 (play-1796980638) our side waited
/// for the copier 1.7-2.95 ms a frame, about 2 times, outside the frame
/// line's "line worked": the line runs about 3 of the title's submits behind
/// and [`settle`] waited for theirs too. What it changes: nothing a
/// submission reads. The copier reads title memory when it gets to a sync,
/// not as of the title's submit ([`merge`]), so copies of later submits
/// already land while our submissions run; a step of ours that writes title
/// memory in a twin's region meets them as with [`settle_late`] ([`ours`]).
pub(crate) fn settle_own() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_TWIN_SETTLE_OWN") {
        Some(bit) => Err(bit),
        None => Ok(settle_own_of(std::env::var("MUD_TWIN_SETTLE_OWN").ok().as_deref())),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// [`settle_own`] as set: on unless `0`.
fn settle_own_of(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// Per title submit's sync handed to the copier ([`title_submits`]): its
/// number and the copies handed by the end of its handing, the newest last.
static MARKS: Mutex<std::collections::VecDeque<(u64, u64)>> = Mutex::new(std::collections::VecDeque::new());
/// [`MARKS`] kept at most.
const MARKS_KEPT: usize = 256;

/// [`settle_for`]: narrow settles, the copies left to the copier by them
/// (handed but not waited for), settles of every copy (no mark known), and
/// of the narrow ones those of a submission that holds no list of the
/// title's ([`NEWEST`]).
static OWN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The newest title submit's sync of the submissions [`settle_for`] has
/// met. A submission that holds none of the title's lists (one of ours
/// alone: what a present or an upload sends, a fetch of what flights wrote)
/// reads nothing newer of the twins than those before it in the line, and
/// waits for that much. In the A/B walk play-1796992428 such submissions
/// still waited for every sync about 2 times a frame: every title list
/// has its title submit's sync (`title_submits` is called before the
/// title's lists go to the line, on the same thread), ours had none.
static NEWEST: AtomicU64 = AtomicU64::new(0);

/// Title submit `t`'s syncs are handed: the copies handed by now noted.
fn mark_handed(t: u64) {
    let handed = HANDED.load(Ordering::Acquire);
    let mut marks = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    if marks.len() >= MARKS_KEPT {
        marks.pop_front();
    }
    marks.push_back((t, handed));
}

/// The copies handed by the end of the handings of the title submits up to
/// `t`, of those noted ([`mark_handed`]); `None`: none noted.
fn handed_by(marks: &std::collections::VecDeque<(u64, u64)>, t: u64) -> Option<u64> {
    // (The most of them: two title threads may note out of order, and a
    // later noting counts every copy handed before it.)
    marks.iter().filter(|&&(m, _)| m <= t).map(|&(_, handed)| handed).max()
}

/// [`settle`] for a submission whose lists' newest title submit's sync is
/// `t`: up to the copies handed by the end of its handing (with
/// [`settle_own`]; otherwise, and with `t` older than every mark kept,
/// every copy). `t` unknown (a submission of ours alone): the newest title
/// submit met so far ([`NEWEST`]); none met yet: every copy.
pub(crate) fn settle_for(t: Option<u64>) {
    if !settle_own() {
        settle();
        return;
    }
    // (None known: a submission of ours alone, as of the newest title
    // submit met, [`NEWEST`].)
    let t = match t.filter(|&t| t > 0) {
        Some(t) => {
            NEWEST.fetch_max(t, Ordering::AcqRel);
            Some(t)
        }
        None => {
            let newest = NEWEST.load(Ordering::Acquire);
            (newest > 0).then(|| {
                OWN[3].fetch_add(1, Ordering::Relaxed);
                newest
            })
        }
    };
    let upto = t.and_then(|t| handed_by(&MARKS.lock().unwrap_or_else(|e| e.into_inner()), t));
    let Some(upto) = upto else {
        OWN[2].fetch_add(1, Ordering::Relaxed);
        settle();
        return;
    };
    OWN[0].fetch_add(1, Ordering::Relaxed);
    OWN[1].fetch_add(HANDED.load(Ordering::Acquire).saturating_sub(upto.max(DONE.load(Ordering::Acquire))), Ordering::Relaxed);
    settle_to(upto);
}

/// [`settle_own`]'s part of the frame line (empty when it never ran).
fn own_line(frames: f64) -> String {
    let s: [f64; 4] = std::array::from_fn(|i| OWN[i].swap(0, Ordering::Relaxed) as f64);
    if s[0] == 0.0 && s[2] == 0.0 {
        return String::new();
    }
    format!(
        "; waits for the submission's own syncs alone (MUD_TWIN_SETTLE_OWN): {:.1} a frame, leaving {:.1} syncs a frame to the copier \
         meanwhile; {:.1} for every sync (none known); of the first, {:.1} of submissions of ours alone (as of the newest title submit met)",
        s[0] / frames,
        s[1] / frames,
        s[2] / frames,
        s[3] / frames,
    )
}

/// Every copy handed to the copier so far ([`hand`]) is done: waited for if
/// not (counted). Nothing to wait for without `MUD_TWIN_ASIDE`.
pub(crate) fn settle() {
    settle_to(HANDED.load(Ordering::Acquire));
}

/// [`settle`] up to the `handed`-th copy. Without a copier thread (none
/// could be started) the copies are done here.
fn settle_to(handed: u64) {
    if DONE.load(Ordering::Acquire) >= handed {
        return;
    }
    let began = std::time::Instant::now();
    // (`MUD_LINE_WAITS`: the line's thread waiting for its helpers.)
    let _helpers = crate::linewaits::helpers();
    let mut lock = DONE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    while DONE.load(Ordering::Acquire) < handed {
        let (again, timed) = DONE_COME.wait_timeout(lock, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner());
        lock = again;
        if timed.timed_out() && DONE.load(Ordering::Acquire) < handed {
            // The copier is not there (or stuck): the copies left are done
            // by this thread, in order.
            drop(lock);
            copy_left();
            lock = DONE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        }
    }
    drop(lock);
    STATS[20].fetch_add(1, Ordering::Relaxed);
    STATS[21].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
}

/// The copies not taken by the copier yet, done by this thread.
fn copy_left() {
    loop {
        let Some((_, copy)) = COPIES.lock().unwrap_or_else(|e| e.into_inner()).pop_front() else {
            return;
        };
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(copy)).is_err() {
            tracing::error!("renderer port 1: a copy into a twin panicked (MUD_TWIN_ASIDE)");
        }
        std::sync::atomic::fence(Ordering::SeqCst);
        let lock = DONE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        DONE.fetch_add(1, Ordering::AcqRel);
        drop(lock);
        DONE_COME.notify_all();
    }
}

/// Steps of ours wrote title memory since the last sync ([`ours`]).
static OURS: AtomicBool = AtomicBool::new(false);

/// A step of ours wrote title memory, where is not known: the next sync at a
/// host submission is not left out ([`sync`]).
pub(crate) fn ours() {
    if ANY.load(Ordering::Acquire) {
        OURS.store(true, Ordering::Release);
    }
}

/// The title submits lists (its `ExecuteCommandLists`, on its thread,
/// before anything of them is done): what its CPU wrote in every twin's
/// region goes up now, ahead of the card. Our submissions run a dozen of the
/// title's behind; sent only then, a page the CPU wrote for a later
/// submission went over what the card had written since in the same page
/// (the skinning passes' vertices beside the title's constants: characters,
/// cars and roads in shards, runs port-twin-*). Sent now, the CPU's copy of
/// such a page goes up before the card writes its part. As the RTX 5070
/// tree's `heap_twin` does (its `title_submits` and the thread ahead of
/// it), ported 2026-12-05.
///
/// With `MUD_TWIN_ASIDE` ([`aside`]) and `to_line` (the submission goes to
/// the line, `MUD_ASYNC_SUBMIT`, whose thread [`settle`]s before it works on
/// it) an exact twin's sync is handed to a thread of ours that starts on it
/// at once.
pub(crate) fn title_submits(to_line: bool) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    // This title submit's sync, for its submission's lists
    // (`crate::host::prep::SubmissionPrep::twin`, [`submitted_here`]).
    let t = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    HERE.set(t);
    crate::heapfeed::layer_writes_due();
    let started = std::time::Instant::now();
    let aside = to_line && aside();
    if !aside {
        // (Switched off by `MUD_AB` with copies still handed over: they go
        // first, as they would have.)
        settle();
    }
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut handed = false;
    for twin in &twins {
        if aside && twin.exact && !crate::heapfeed::on() {
            twin.sync_aside(t);
            handed = true;
        } else {
            twin.sync(t);
        }
    }
    // (What a submission of its lists waits for, `MUD_TWIN_SETTLE_OWN`.)
    if handed {
        mark_handed(t);
    }
    // The CPU's writes to the mapping (write-combined) are out before the
    // lists that read them are given to the queue.
    std::sync::atomic::fence(Ordering::SeqCst);
    STATS[0].fetch_add(1, Ordering::Relaxed);
    STATS[3].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
}

/// Before submission `value` goes to the card: what the CPU changed in every
/// twin's region since the last sync goes up (once a submission, however
/// many calls it is sent in); every so often a read-back is asked for
/// behind it. An exact twin is synced as the title submits
/// ([`title_submits`]): here only after steps of ours wrote title memory.
pub(crate) fn sync(value: u64) -> Option<ID3D12CommandList> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    // What the title's syncs handed to the copier is in the twins before
    // anything of ours goes to the card (`MUD_TWIN_ASIDE`; one look without).
    // (With `MUD_TWIN_SETTLE_OWN` those of the title submits whose lists
    // it holds, at the first call that sends of it; none known: every one.)
    if settle_own() {
        if LAST.load(Ordering::Acquire) != value {
            settle_for(upto_peek(value));
        }
    } else {
        settle();
    }
    if LAST.swap(value, Ordering::AcqRel) == value {
        return None;
    }
    // The newest title submit among this submission's lists
    // ([`will_send`]; none known: all synced so far).
    let upto = upto_of(value);
    // (`MUD_TWIN_DIFFS`: pages the twin holds newer than this submission's
    // title submit, and of them those whose bytes differ.)
    if diffs_on() {
        count_newer(upto);
    }
    crate::heapfeed::layer_writes_due();
    if at_title_submit() && !OURS.swap(false, Ordering::AcqRel) {
        STATS[16].fetch_add(1, Ordering::Relaxed);
        // (`MUD_TWIN_SNAPSHOT`: the title submits' snapshots this
        // submission's lists read, copied into the twin in front of them.)
        return apply(value, upto);
    }
    let started = std::time::Instant::now();
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // (A sync of its own: what steps of ours wrote. With snapshots, behind
    // every one taken before it, whatever title submit those were for.)
    let t = SEQ.fetch_add(1, Ordering::AcqRel) + 1;
    for twin in &twins {
        twin.sync(t);
    }
    // The CPU's writes to the mapping (write-combined) are out before the
    // lists that read them are given to the queue.
    std::sync::atomic::fence(Ordering::SeqCst);
    for twin in &twins {
        twin.ask_back(value);
    }
    STATS[0].fetch_add(1, Ordering::Relaxed);
    STATS[3].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
    apply(value, None)
}

/// `MUD_TWIN_SNAPSHOT=1` (off by default; `MUD_AB` can pick it): an exact
/// twin's sync at a title submit ([`title_submits`]) copies the pages the
/// CPU wrote into upload memory of ours (a snapshot), not into the twin;
/// the snapshots go into the twin on the drawing queue, by a list of copies
/// in front of the first of our submissions whose lists that title submit
/// made ([`apply`]), so that each submission reads the twin as it was when
/// its title submit was made. Without it the twin holds only the newest:
/// by our submission's turn (3-9 ms after the title's), the syncs of the
/// title's later submits are in it already, and our submission reads their
/// bytes where the title wrote a page again (the fps agent's byte test of
/// 2026-12-10: the title writes bytes submitted lists read within those
/// milliseconds; [`diffs_on`] counts how often that meets the twin).
fn snapshot() -> bool {
    static BIT: std::sync::OnceLock<Result<bool, u32>> = std::sync::OnceLock::new();
    match BIT.get_or_init(|| match crate::ab::bit("MUD_TWIN_SNAPSHOT") {
        Some(bit) => Err(bit),
        None => Ok(std::env::var_os("MUD_TWIN_SNAPSHOT").is_some_and(|v| v == "1")),
    }) {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// `MUD_TWIN_DIFFS=1` (off by default): at each of our submissions' turns,
/// the 4 KiB pages of the twin that hold a later title submit's bytes than
/// the submission's own (synced since), and of them those whose bytes
/// differ from what that title submit's sync put there (a hash of each
/// page as synced): how often a submission reads the title's later writes
/// in the twin ([`count_newer`]). It hashes every page synced (about
/// 3,300 a frame of the city, on the twins' copier).
fn diffs_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_TWIN_DIFFS").is_some_and(|v| v == "1"))
}

/// Title submits synced ([`title_submits`]) and syncs of our own ([`sync`]).
static SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread's last title submit's sync ([`submitted_here`]).
    static HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The sync of this thread's last title submit (0: none), for the
/// submission's lists (`crate::queue::behind`'s submission of them, on the
/// same thread right after [`title_submits`]).
pub(crate) fn submitted_here() -> u64 {
    HERE.get()
}

/// Our submissions about to go and the newest title submit's sync among
/// their lists ([`will_send`], [`upto_of`]).
static UPTO: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Our submission `value` holds lists of the title submits whose syncs go up
/// to `newest` (`None`: none known), told before it goes ([`sync`]).
pub(crate) fn will_send(value: u64, newest: Option<u64>) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let Some(newest) = newest.filter(|&t| t > 0) else { return };
    let mut upto = UPTO.lock().unwrap_or_else(|e| e.into_inner());
    if upto.len() >= 256 {
        upto.drain(..128);
    }
    upto.push((value, newest));
}

/// [`will_send`]'s word for `value`, left in place.
fn upto_peek(value: u64) -> Option<u64> {
    UPTO.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|&&(v, _)| v == value).map(|&(_, t)| t)
}

/// [`will_send`]'s word for `value`, taken.
fn upto_of(value: u64) -> Option<u64> {
    let mut upto = UPTO.lock().unwrap_or_else(|e| e.into_inner());
    let at = upto.iter().position(|&(v, _)| v == value)?;
    Some(upto.swap_remove(at).1)
}

/// The bytes of an upload chunk ([`Chunk`]).
const CHUNK: u64 = 4 << 20;
/// Chunks kept free at most.
const CHUNKS_KEPT: usize = 16;

/// Upload memory of ours a snapshot's pages are copied into.
struct Chunk {
    buffer: ID3D12Resource,
    data: usize,
}

/// A title submit's sync taken as a snapshot ([`snapshot`]): its number,
/// the twin's buffer, and per chunk the runs (offset in the twin, offset in
/// the chunk, bytes).
struct Snapshot {
    t: u64,
    whole: ID3D12Resource,
    mapped: usize,
    pieces: Vec<(Chunk, Vec<(u64, u64, u64)>)>,
}

// SAFETY: D3D12 objects are free-threaded; the addresses are mappings of
// ours, written by whoever holds the snapshot.
unsafe impl Send for Chunk {}
// SAFETY: as above.
unsafe impl Send for Snapshot {}

/// Snapshots not in the twin yet, in the order they were taken (the order of
/// the write watch's askings, so of the CPU's state).
static PENDING: Mutex<std::collections::VecDeque<Snapshot>> = Mutex::new(std::collections::VecDeque::new());
/// Free chunks, and chunks a submission's copies read (back once it ran).
static FREE_CHUNKS: Mutex<Vec<Chunk>> = Mutex::new(Vec::new());
static USED_CHUNKS: Mutex<std::collections::VecDeque<(u64, Vec<Chunk>)>> = Mutex::new(std::collections::VecDeque::new());
/// Lists of copies ([`apply`]) and the submission each last went with.
#[allow(clippy::type_complexity)]
static COPY_LISTS: Mutex<Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, u64)>> = Mutex::new(Vec::new());

/// Since the start ([`snapshot`], [`diffs_on`]): snapshots taken, their
/// bytes, snapshots applied, lists of copies, chunks made, snapshots that
/// fell back to the twin directly; submissions looked at, pages newer than
/// the submission's title submit, of them differing, of them with no older
/// hash kept.
static SNAP: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// A free chunk (one made if none is).
fn chunk() -> Option<Chunk> {
    let done = crate::host::submissions().1;
    {
        let mut used = USED_CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        let mut free = FREE_CHUNKS.lock().unwrap_or_else(|e| e.into_inner());
        while used.front().is_some_and(|&(value, _)| value <= done) {
            if let Some((_, chunks)) = used.pop_front() {
                free.extend(chunks);
            }
        }
        free.truncate(CHUNKS_KEPT);
        if let Some(chunk) = free.pop() {
            return Some(chunk);
        }
    }
    let host = crate::host::host()?;
    let (buffer, data) = host.upload_buffer(CHUNK)?;
    crate::host::name(&buffer, || "the graphics heap twin's snapshots (a chunk)".into());
    SNAP[4].fetch_add(1, Ordering::Relaxed);
    Some(Chunk { buffer, data: data as usize })
}

/// `runs` (title address, bytes) of a twin of title memory from `start`
/// into chunks of [`CHUNK`] bytes: per chunk, (offset in the twin, offset in
/// the chunk, bytes), the chunks taken by `take`.
fn into_chunks<C>(start: usize, runs: &[(usize, usize)], mut take: impl FnMut() -> Option<C>) -> Option<Vec<(C, Vec<(u64, u64, u64)>)>> {
    let mut pieces: Vec<(C, Vec<(u64, u64, u64)>)> = Vec::new();
    let mut used = CHUNK;
    for &(from, len) in runs {
        let (mut from, mut len) = (from as u64, len as u64);
        while len > 0 {
            if used == CHUNK {
                pieces.push((take()?, Vec::new()));
                used = 0;
            }
            let n = len.min(CHUNK - used);
            pieces.last_mut()?.1.push((from - start as u64, used, n));
            used += n;
            from += n;
            len -= n;
        }
    }
    Some(pieces)
}

/// The snapshots taken up to the last one for a title submit no later than
/// `upto` (`None`: all), in their order, as a list of copies into the twins,
/// to go in front of submission `value`'s lists; `None`: nothing to copy.
fn apply(value: u64, upto: Option<u64>) -> Option<ID3D12CommandList> {
    let taken: Vec<Snapshot> = {
        let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        // (Taken in another order than numbered where title threads raced:
        // everything up to the last one wanted, as the CPU's state was then.)
        let last = applied_prefix(pending.iter().map(|s| s.t), upto);
        pending.drain(..last).collect()
    };
    if taken.is_empty() {
        return None;
    }
    match record(value, &taken) {
        Some(list) => {
            SNAP[2].fetch_add(taken.len() as u64, Ordering::Relaxed);
            SNAP[3].fetch_add(1, Ordering::Relaxed);
            let chunks: Vec<Chunk> = taken.into_iter().flat_map(|s| s.pieces.into_iter().map(|(chunk, _)| chunk)).collect();
            USED_CHUNKS.lock().unwrap_or_else(|e| e.into_inner()).push_back((value, chunks));
            Some(list)
        }
        None => {
            // No list: the CPU copies them into the twins now, in order (as
            // without snapshots; slow, read from upload memory).
            for s in &taken {
                for (chunk, runs) in &s.pieces {
                    for &(twin_at, at, len) in runs {
                        // SAFETY: the chunk's mapping and the twin's, inside both.
                        unsafe { std::ptr::copy_nonoverlapping((chunk.data + at as usize) as *const u8, (s.mapped + twin_at as usize) as *mut u8, len as usize) };
                    }
                }
            }
            SNAP[5].fetch_add(taken.len() as u64, Ordering::Relaxed);
            std::sync::atomic::fence(Ordering::SeqCst);
            None
        }
    }
}

/// Of snapshots numbered `ts` in the order they were taken, how many from
/// the front go for a submission whose lists' title submits go up to `upto`
/// (`None`: all): up to the last numbered no later than it.
fn applied_prefix(mut ts: impl DoubleEndedIterator<Item = u64> + ExactSizeIterator, upto: Option<u64>) -> usize {
    match upto {
        None => ts.len(),
        Some(upto) => ts.rposition(|t| t <= upto).map_or(0, |at| at + 1),
    }
}

/// A list of `snapshots`' copies into their twins, to go with submission
/// `value` (a list whose last submission ran is used again).
fn record(value: u64, snapshots: &[Snapshot]) -> Option<ID3D12CommandList> {
    let host = crate::host::host()?;
    let done = crate::host::submissions().1;
    let (allocator, list) = {
        let mut lists = COPY_LISTS.lock().unwrap_or_else(|e| e.into_inner());
        match lists.iter_mut().find(|(.., v)| *v <= done) {
            Some((allocator, list, v)) => {
                *v = value;
                (allocator.clone(), list.clone())
            }
            None => {
                // SAFETY: plain creations.
                let allocator: ID3D12CommandAllocator = unsafe { host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.ok()?;
                // SAFETY: as above.
                let list: ID3D12GraphicsCommandList =
                    unsafe { host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.ok()?;
                // SAFETY: a new list, open.
                unsafe { list.Close() }.ok()?;
                lists.push((allocator.clone(), list.clone(), value));
                (allocator, list)
            }
        }
    };
    let transition = |resource: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    };
    let mut wholes: Vec<ID3D12Resource> = Vec::new();
    for s in snapshots {
        if !wholes.iter().any(|w| w.as_raw() == s.whole.as_raw()) {
            wholes.push(s.whole.clone());
        }
    }
    // SAFETY: the list's last run finished (its submission is done); the
    // twins' buffers and the chunks live while the copies run (the chunks
    // are held until the submission ran, the twins while open).
    unsafe {
        allocator.Reset().ok()?;
        list.Reset(&allocator, None).ok()?;
        let into: Vec<D3D12_RESOURCE_BARRIER> =
            wholes.iter().map(|w| transition(w, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)).collect();
        list.ResourceBarrier(&into);
        for s in snapshots {
            for (chunk, runs) in &s.pieces {
                for &(twin_at, at, len) in runs {
                    list.CopyBufferRegion(&s.whole, twin_at, &chunk.buffer, at, len);
                }
            }
        }
        let mut back: Vec<D3D12_RESOURCE_BARRIER> =
            wholes.iter().map(|w| transition(w, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)).collect();
        // (The title's lists read and write the same memory through other
        // buffers placed over the twin's heap.)
        back.push(D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                    pResourceBefore: std::mem::ManuallyDrop::new(None),
                    pResourceAfter: std::mem::ManuallyDrop::new(None),
                }),
            },
        });
        list.ResourceBarrier(&back);
        list.Close().ok()?;
    }
    list.cast().ok()
}

/// Every page a direct sync put in the twin ([`diffs_on`]): per 4 KiB page
/// of the twin, the last syncs that put it and a hash of its bytes then.
static PAGE_HASHES: Mutex<Option<std::collections::HashMap<u64, std::collections::VecDeque<(u64, u64)>>>> = Mutex::new(None);
/// The syncs done, newest last, with the pages each put ([`diffs_on`]).
static SYNCED: Mutex<std::collections::VecDeque<(u64, Vec<u64>)>> = Mutex::new(std::collections::VecDeque::new());
/// The newest sync done ([`diffs_on`]).
static DONE_T: AtomicU64 = AtomicU64::new(0);

/// A hash of a page's bytes (FNV-1a over its 8-byte words).
fn page_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for word in bytes.chunks(8) {
        let mut w = [0u8; 8];
        w[..word.len()].copy_from_slice(word);
        hash = (hash ^ u64::from_le_bytes(w)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Sync `t` put `runs` (title address, bytes) of the twin of memory from
/// `start` ([`diffs_on`]): each 4 KiB page's hash noted.
fn note_synced(t: u64, start: usize, runs: &[(usize, usize)]) {
    const PAGE: usize = 4096;
    let mut pages = Vec::new();
    let mut guard = PAGE_HASHES.lock().unwrap_or_else(|e| e.into_inner());
    let all = guard.get_or_insert_with(Default::default);
    for &(from, len) in runs {
        let mut at = from;
        while at < from + len {
            let end = (at / PAGE + 1) * PAGE;
            let end = end.min(from + len);
            // SAFETY: committed title memory of the region (the caller's).
            let hash = page_hash(unsafe { std::slice::from_raw_parts(at as *const u8, end - at) });
            let page = ((at - start) / PAGE) as u64;
            let kept = all.entry(page).or_default();
            if kept.len() >= 8 {
                kept.pop_front();
            }
            kept.push_back((t, hash));
            pages.push(page);
            at = end;
        }
    }
    drop(guard);
    let mut synced = SYNCED.lock().unwrap_or_else(|e| e.into_inner());
    if synced.len() >= 256 {
        synced.pop_front();
    }
    synced.push_back((t, pages));
    DONE_T.fetch_max(t, Ordering::AcqRel);
}

/// At a submission's turn whose lists' title submits go up to `upto`
/// ([`diffs_on`]): the pages a later sync put in the twin already, and of
/// them those whose bytes differ from the sync up to `upto` (or with none
/// of those kept), counted.
fn count_newer(upto: Option<u64>) {
    let Some(upto) = upto else { return };
    let synced = SYNCED.lock().unwrap_or_else(|e| e.into_inner());
    let hashes = PAGE_HASHES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(hashes) = hashes.as_ref() else { return };
    let (newer, differ, unknown) = newer_of(upto, synced.iter().map(|(t, pages)| (*t, pages.as_slice())), |page| hashes.get(&page));
    SNAP[6].fetch_add(1, Ordering::Relaxed);
    SNAP[7].fetch_add(newer, Ordering::Relaxed);
    SNAP[8].fetch_add(differ, Ordering::Relaxed);
    SNAP[9].fetch_add(unknown, Ordering::Relaxed);
}

/// [`count_newer`]'s count: of the pages `synced` (sync, pages) put after
/// `upto`, how many (each once), of them those whose last hash differs from
/// the last up to `upto`, and those with no hash up to `upto` kept.
fn newer_of<'a>(
    upto: u64,
    synced: impl Iterator<Item = (u64, &'a [u64])>,
    hashes: impl Fn(u64) -> Option<&'a std::collections::VecDeque<(u64, u64)>>,
) -> (u64, u64, u64) {
    let mut seen = std::collections::HashSet::new();
    let (mut newer, mut differ, mut unknown) = (0, 0, 0);
    for (t, pages) in synced {
        if t <= upto {
            continue;
        }
        for &page in pages {
            if !seen.insert(page) {
                continue;
            }
            newer += 1;
            let Some(kept) = hashes(page) else { continue };
            let old = kept.iter().rev().find(|(t, _)| *t <= upto);
            let new = kept.back();
            match (old, new) {
                (Some(old), Some(new)) if old.1 != new.1 => differ += 1,
                (None, _) => unknown += 1,
                _ => {}
            }
        }
    }
    (newer, differ, unknown)
}

/// Every ten seconds (from `crate::pool::room`), with [`snapshot`] or
/// [`diffs_on`]: [`SNAP`] since the start.
pub(crate) fn snapshot_tick() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !ANY.load(Ordering::Acquire) || !(snapshot() || diffs_on() || SNAP[0].load(Ordering::Relaxed) > 0) {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 10_000 || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let s: [u64; 10] = std::array::from_fn(|i| SNAP[i].load(Ordering::Relaxed));
    let looked = s[6].max(1) as f64;
    tracing::info!(
        "renderer port 1's twin, since the start: snapshots (MUD_TWIN_SNAPSHOT) taken {} ({} MB), applied {} in {} lists of copies, \
         chunks made {}, fallen back to the twin directly {}; at our submissions' turns (MUD_TWIN_DIFFS) {} looked at, pages of 4 KiB the \
         twin held from a later title submit {:.1} a submission, of them differing {:.1}, with no older hash kept {:.1}",
        s[0],
        s[1] >> 20,
        s[2],
        s[3],
        s[4],
        s[5],
        s[6],
        s[7] as f64 / looked,
        s[8] as f64 / looked,
        s[9] as f64 / looked,
    );
}

/// Diagnostic (`MUD_PORT_TWIN_FILLS=1`, with the twin on): a fill of a
/// constant buffer whose bytes lie in a twin reads them from the twin (what
/// the CPU wrote, synced first, and what shaders wrote there), not from the
/// title's memory. Slow: the CPU reads the card's memory across the bus.
pub(crate) fn fills_read_twin() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_PORT_TWIN_FILLS").is_ok_and(|v| v.trim() == "1")) && on()
}

/// Where the twin's mapping holds title memory `[at, at + len)`, if a twin
/// holds all of it.
pub(crate) fn mapped_at(at: usize, len: usize) -> Option<usize> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    let twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    twins.iter().find(|t| t.start <= at && at.checked_add(len).is_some_and(|end| end <= t.end)).map(|t| t.mapped + (at - t.start))
}

/// The twin's buffer and the card's address that read the constant buffer of
/// `size` bytes at title `address`, when a twin holds it and it starts on 256
/// bytes (the PC's constant buffer placement): the card reads it where the
/// title wrote it, sent up before the submission like the rest of the twin,
/// and nothing is filled at submission. `None`: filled as before. Darner's
/// `heap_twin::constants_at`, with which the RTX 5070 tree drew whole
/// (ported 2026-12-05, see the module's head).
pub(crate) fn constants_at(address: u64, size: u32) -> Option<(ID3D12Resource, u64)> {
    if !ANY.load(Ordering::Acquire) || !address.is_multiple_of(256) {
        return None;
    }
    let at = usize::try_from(address).ok()?;
    let bytes = u64::from(size).next_multiple_of(256).max(256) as usize;
    let twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    let twin = twins.iter().find(|t| t.start <= at && at.checked_add(bytes).is_some_and(|end| end <= t.end))?;
    // SAFETY: a live buffer over the whole twin.
    let gpu = unsafe { twin.whole.GetGPUVirtualAddress() } + (at - twin.start) as u64;
    STATS[14].fetch_add(1, Ordering::Relaxed);
    Some((twin.whole.clone(), gpu))
}

/// A constant buffer in a twin's region filled at submission (not on 256
/// bytes), counted for the frame line.
pub(crate) fn constants_filled(address: u64) {
    if ANY.load(Ordering::Acquire) && mapped_at(address as usize, 1).is_some() {
        STATS[15].fetch_add(1, Ordering::Relaxed);
    }
}

/// A step of ours copied `len` bytes into title memory at `at`: the same
/// bytes go into the twin now, if one holds them (Darner's
/// `heap_twin::wrote_through`).
pub(crate) fn wrote_through(at: usize, len: usize) {
    // Fed (`crate::heapfeed`): an exact twin takes them through the feed
    // (its lock, the check's model).
    let fed = crate::heapfeed::on();
    if fed {
        crate::heapfeed::layer_wrote(at, len);
    }
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(twin) = twins.iter().find(|t| !(fed && t.exact) && t.start <= at && at.checked_add(len).is_some_and(|end| end <= t.end)) {
        // SAFETY: the title's memory just written, and the twin's mapping of
        // the same bytes.
        unsafe { std::ptr::copy_nonoverlapping(at as *const u8, (twin.mapped + (at - twin.start)) as *mut u8, len) };
    }
}

/// Every twin synced now, whatever submission is next ([`fills_read_twin`]).
pub(crate) fn sync_all() {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    settle();
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for twin in &twins {
        twin.sync(SEQ.fetch_add(1, Ordering::AcqRel) + 1);
    }
    std::sync::atomic::fence(Ordering::SeqCst);
}

impl Twin {
    /// [`sync`] of this twin.
    fn sync(&self, t: u64) {
        if self.exact {
            // Fed: the title's announcements put its writes in the twin as
            // they come (`fed`), nothing from the write watch.
            if !crate::heapfeed::on() {
                self.sync_parts(t);
            }
            return;
        }
        const PAGE: usize = crate::watch::PAGE;
        let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
        let Some((now, pages)) = crate::watch::writes(self.start, self.end, true) else {
            STATS[4].fetch_add(1, Ordering::Relaxed);
            return;
        };
        let since = sent.after;
        sent.generation = sent.generation.wrapping_add(1);
        let generation = sent.generation;
        let Sent { bytes, lines: gens, .. } = &mut *sent;
        let mut blocks = 0;
        let mut moved = 0;
        for (page, asked) in pages {
            if asked <= since {
                continue;
            }
            let from = (page * PAGE).max(self.start);
            let to = ((page + 1) * PAGE).min(self.end);
            if from >= to {
                continue;
            }
            blocks += 1;
            let at = from - self.start;
            let len = to - from;
            let gens = &mut gens[at / LINE..(at + len).div_ceil(LINE)];
            if whole() {
                let sent = &mut bytes[at..at + len];
                // SAFETY: as below.
                unsafe {
                    std::ptr::copy_nonoverlapping(from as *const u8, sent.as_mut_ptr(), len);
                    std::ptr::copy_nonoverlapping(sent.as_ptr(), (self.mapped + at) as *mut u8, len);
                }
                gens.fill(generation);
                moved += len;
                continue;
            }
            // SAFETY: committed title memory of the region (the title may
            // be writing it: a torn value is sent again at the next sync,
            // its block being noted again), and the twin's mapping at the
            // same offset.
            moved += unsafe {
                send_changed(std::slice::from_raw_parts(from as *const u8, len), &mut bytes[at..at + len], (self.mapped + at) as *mut u8, gens, generation)
            };
        }
        sent.after = now;
        self.generation.store(generation, Ordering::Release);
        STATS[1].fetch_add(blocks, Ordering::Relaxed);
        STATS[2].fetch_add(moved as u64, Ordering::Relaxed);
    }

    /// [`sync`] of an exact twin: each 4 KiB page the kernel found written
    /// since the last sync goes up whole (`MUD_PORT_TWIN_EXACT_WORDS=1`: only
    /// its 8-byte words that differ from what was sent). Neither draws whole
    /// (2026-12-05): a page holds the title's constants side by side with
    /// vertices the skinning passes wrote (about 1,100 such pages a frame,
    /// run port-twin-back-fills), so a whole page sends the CPU's stale copy
    /// of those vertices over them (skinned characters, cars and plants in
    /// shards, runs port-twin-private, port-twin-private-fills-2); words
    /// alone miss the CPU writing a word again with the value it sent before
    /// over one shaders wrote since (buildings in shards too, run
    /// port-twin-exact-words). Which of the two a word of a written page is
    /// cannot be told below the kernel's 4 KiB.
    fn sync_parts(&self, t: u64) {
        let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
        let whole = sent.bytes.is_empty();
        let Some((generation, runs, pages)) = self.parts_due(&mut sent) else {
            return;
        };
        // (`MUD_TWIN_SNAPSHOT`, or snapshots of before still to go: into
        // upload memory of ours, to go into the twin in front of the lists
        // that read them, [`apply`].)
        let pending = !PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_empty();
        if whole && (snapshot() || pending) {
            let moved = self.take_snapshot(t, &runs);
            self.generation.store(generation, Ordering::Release);
            STATS[1].fetch_add(pages as u64, Ordering::Relaxed);
            STATS[2].fetch_add(moved as u64, Ordering::Relaxed);
            return;
        }
        if diffs_on() && whole {
            note_synced(t, self.start, &runs);
        }
        let mut moved = 0;
        for &(from, len) in &runs {
            let at = from - self.start;
            if whole {
                // SAFETY: committed title memory of the region, and the
                // twin's mapping at the same offset.
                unsafe { std::ptr::copy_nonoverlapping(from as *const u8, (self.mapped + at) as *mut u8, len) };
                moved += len;
                continue;
            }
            // (`at` is on 4 KiB: the region starts on 64 KiB.)
            let Sent { bytes, lines: gens, .. } = &mut *sent;
            // SAFETY: committed title memory of the region (a value torn
            // by the title writing it now is sent again at the next sync:
            // the kernel names its page again), and the twin's mapping
            // at the same offset.
            moved += unsafe {
                send_changed(
                    std::slice::from_raw_parts(from as *const u8, len),
                    &mut bytes[at..at + len],
                    (self.mapped + at) as *mut u8,
                    &mut gens[at / LINE..(at + len).div_ceil(LINE)],
                    generation,
                )
            };
        }
        self.generation.store(generation, Ordering::Release);
        STATS[1].fetch_add(pages as u64, Ordering::Relaxed);
        STATS[2].fetch_add(moved as u64, Ordering::Relaxed);
    }

    /// [`Twin::sync_parts`] as the title submits, with `MUD_TWIN_ASIDE`
    /// ([`aside`]): all of it, the write watch's asking and the copying,
    /// handed to the twins' copier, which does the syncs one after the other
    /// in the order handed. The asking was two thirds of a sync's time in the
    /// user's drive of 2026-12-10 (0.36 of 0.55 ms; recording 044703), so
    /// moving only the copying left most of it on the title's thread.
    /// [`snapshot`]: the CPU's bytes of `runs` (title address, bytes) as of
    /// now, into chunks of upload memory, queued as sync `t`'s snapshot for
    /// [`apply`]; the bytes. No chunk: into the twin at once, as without.
    fn take_snapshot(&self, t: u64, runs: &[(usize, usize)]) -> usize {
        let Some(pieces) = into_chunks(self.start, runs, chunk) else {
            for &(from, len) in runs {
                // SAFETY: committed title memory of the region, and the
                // twin's mapping at the same offset.
                unsafe { std::ptr::copy_nonoverlapping(from as *const u8, (self.mapped + (from - self.start)) as *mut u8, len) };
            }
            SNAP[5].fetch_add(1, Ordering::Relaxed);
            return runs.iter().map(|r| r.1).sum();
        };
        let mut bytes = 0;
        for (chunk, parts) in &pieces {
            for &(twin_at, at, len) in parts {
                // SAFETY: committed title memory of the region, and the
                // chunk's mapping, inside it ([`into_chunks`]).
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        (self.start + twin_at as usize) as *const u8,
                        (chunk.data + at as usize) as *mut u8,
                        len as usize,
                    );
                }
                bytes += len as usize;
            }
        }
        SNAP[0].fetch_add(1, Ordering::Relaxed);
        SNAP[1].fetch_add(bytes as u64, Ordering::Relaxed);
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push_back(Snapshot { t, whole: self.whole.clone(), mapped: self.mapped, pieces });
        bytes
    }

    fn sync_aside(self: &Arc<Self>, t: u64) {
        let twin = Arc::clone(self);
        hand_sync(self, Box::new(move || {
            if !twin.gone.load(Ordering::Acquire) {
                twin.sync_parts(t);
            }
        }));
    }

    /// Of an exact twin, with `sent` held: the write watch asked which 4 KiB
    /// parts of the region the CPU wrote since the last sync (the asking
    /// resets the kernel's notes: a page the title writes from here on is
    /// found again at the next sync, so a page copied while the title writes
    /// it goes up again then). The sync's generation, the parts as runs
    /// (title address, bytes), and how many 64 KiB blocks they lie in;
    /// `None` (counted): the watch did not answer.
    fn parts_due(&self, sent: &mut Sent) -> Option<(u32, Vec<(usize, usize)>, usize)> {
        let asking = std::time::Instant::now();
        sent.generation = sent.generation.wrapping_add(1);
        let generation = sent.generation;
        // (`MUD_TWIN_COLD`: the kernel asked only about the blocks written
        // lately; off, the cold ones opened again first.)
        let after = cold_after();
        // (`MUD_RING_FROM_TITLE=1`: the title's constant ring, if this
        // region holds it, is not walked by the kernel nor made cold; what
        // its allocations named goes up instead, below.)
        let ring = crate::ringwrites::ring_in(self.start, self.end);
        let cold = self.cold.as_ref().filter(|c| after > 0 || c.count.load(Ordering::Relaxed) > 0);
        let answer = match cold.map(|c| c.plan(after, ring)) {
            Some(runs) if after > 0 => crate::watch::writes_in(self.start, self.end, &without(&runs, ring)).or_else(|| crate::watch::writes(self.start, self.end, true)),
            _ if ring.is_some() => crate::watch::writes_in(self.start, self.end, &without(&[(self.start, self.end)], ring))
                .or_else(|| crate::watch::writes(self.start, self.end, true)),
            _ => crate::watch::writes(self.start, self.end, true),
        };
        let Some((now, pages)) = answer else {
            STATS[4].fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let since = sent.after;
        let due: Vec<(usize, u64)> = pages.into_iter().filter(|&(_, asked)| asked > since).map(|(page, _)| (page, since)).collect();
        if let Some(cold) = cold
            && after > 0
        {
            cold.after(due.iter().map(|&(page, _)| page));
        }
        let parts = crate::watch::parts_written(&due);
        let mut runs = runs_of(due.iter().map(|&(page, _)| page).zip(parts), self.start, self.end);
        // (`MUD_RING_FROM_TITLE=check`: the constant ring's pages the kernel
        // named, matched with those its allocator named.)
        crate::ringwrites::kernel_saw(self.start, self.end, &runs);
        // (`MUD_RING_FROM_TITLE=1`: the ring's bytes its contexts allocated
        // since, each final at its list's close, go up; ring pages others'
        // askings noted in the journal go as well, above.)
        if let Some(ring) = ring {
            runs.extend(crate::ringwrites::take_runs(ring));
        }
        sent.after = now;
        STATS[17].fetch_add(asking.elapsed().as_micros() as u64, Ordering::Relaxed);
        Some((generation, runs, due.len()))
    }

    /// After the sync for submission `value`: a read-back behind it, if
    /// none is under way and enough syncs went by.
    fn ask_back(&self, value: u64) {
        if self.exact
            || !back_on()
            || self.since_back.fetch_add(1, Ordering::Relaxed) + 1 < BACK_EVERY
            || self.busy.swap(true, Ordering::AcqRel)
        {
            return;
        }
        self.since_back.store(0, Ordering::Relaxed);
        *self.asked.lock().unwrap_or_else(|e| e.into_inner()) = Some((value, self.generation.load(Ordering::Acquire)));
        self.ask.notify_one();
    }

    /// The read-back thread: each read-back asked for, behind its
    /// submission.
    fn back_loop(self: Arc<Twin>) {
        let Some(host) = crate::host::host() else { return };
        let mut back = match Back::new(&host.device, self.end - self.start) {
            Ok(back) => back,
            Err(e) => {
                tracing::warn!(error = %e, "renderer port 1: no read-back of the twin; what shaders write stays on the card (MUD_PORT_TWIN)");
                return;
            }
        };
        loop {
            let (value, generation) = {
                let mut asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if self.gone.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(a) = asked.take() {
                        break a;
                    }
                    asked = self.ask.wait(asked).unwrap_or_else(|e| e.into_inner());
                }
            };
            let copying = std::time::Instant::now();
            if !back.landed(host.submission_fence(), value) {
                STATS[13].fetch_add(1, Ordering::Relaxed);
                self.busy.store(false, Ordering::Release);
                continue;
            }
            if let Err(e) = back.read(&self.whole) {
                tracing::warn!(error = %e, "renderer port 1: the twin's read-back failed; no more read-backs (MUD_PORT_TWIN)");
                return;
            }
            STATS[11].fetch_add(copying.elapsed().as_micros() as u64, Ordering::Relaxed);
            let merging = std::time::Instant::now();
            // SAFETY: the read-back buffer holds the region's bytes, mapped.
            let (merged, skipped) = self.merge(unsafe { std::slice::from_raw_parts(back.data, back.size) }, generation);
            STATS[8].fetch_add(1, Ordering::Relaxed);
            STATS[9].fetch_add(merged, Ordering::Relaxed);
            STATS[10].fetch_add(skipped, Ordering::Relaxed);
            STATS[12].fetch_add(merging.elapsed().as_micros() as u64, Ordering::Relaxed);
            self.busy.store(false, Ordering::Release);
        }
    }

    /// What shaders changed, as `card` (the twin read back behind a
    /// submission whose sync had `generation`) holds it, into the title's
    /// memory and into what was sent: each word that differs from what was
    /// sent, where the CPU has not written it since and no later sync sent
    /// bytes of its line. Bytes merged, lines skipped.
    fn merge(&self, card: &[u8], generation: u32) -> (u64, u64) {
        const BLOCK: usize = 64 << 10;
        let (mut merged, mut skipped) = (0u64, 0u64);
        let mut at = 0;
        while at < card.len() {
            let to = (at + BLOCK).min(card.len());
            // A block at a time: a sync waits for one block at most.
            let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
            let Sent { bytes, lines: gens, .. } = &mut *sent;
            let mut part = at;
            while part < to {
                let end = (part + PART).min(to);
                if card[part..end] != bytes[part..end] {
                    let mut line = part;
                    while line < end {
                        let past = (line + LINE).min(end);
                        if card[line..past] != bytes[line..past] {
                            // (Generations are counted up from the twin's
                            // start and do not wrap in a session: 2^32 syncs.)
                            if gens[line / LINE] > generation {
                                skipped += 1;
                            } else {
                                // SAFETY: committed title memory of the region.
                                merged += unsafe { merge_words(&card[line..past], &mut bytes[line..past], (self.start + line) as *mut u8) };
                            }
                        }
                        line = past;
                    }
                }
                part = end;
            }
            drop(sent);
            at = to;
        }
        (merged, skipped)
    }
}

/// Of `card`, each 8-byte word that differs from `sent` goes into `title`
/// and `sent` where `title` still holds what was sent (the CPU did not
/// write it since); the bytes moved.
///
/// # Safety
/// `title` is readable and writable for `card.len()` bytes.
unsafe fn merge_words(card: &[u8], sent: &mut [u8], title: *mut u8) -> u64 {
    let mut moved = 0;
    let mut at = 0;
    while at < card.len() {
        let word = (at + 8).min(card.len());
        if card[at..word] != sent[at..word] {
            // SAFETY: the caller's.
            let now = unsafe { std::slice::from_raw_parts(title.add(at), word - at) };
            if now == &sent[at..word] {
                // SAFETY: the caller's.
                unsafe { std::ptr::copy_nonoverlapping(card.as_ptr().add(at), title.add(at), word - at) };
                sent[at..word].copy_from_slice(&card[at..word]);
                moved += (word - at) as u64;
            }
        }
        at = word;
    }
    moved
}

/// The read-back's own copy queue, list, fences and buffer in the PC's
/// memory.
struct Back {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    /// Set when the read-back's copy is done.
    copied: HANDLE,
    /// Set when a submission waited for has landed.
    landed: HANDLE,
    _buffer: ID3D12Resource,
    data: *const u8,
    size: usize,
}

impl Back {
    fn new(device: &ID3D12Device, size: usize) -> windows::core::Result<Back> {
        // SAFETY: plain creation of objects of our own, and the mapping of a
        // buffer in the PC's memory that stays mapped while it lives.
        unsafe {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let copied = CreateEventW(None, false, false, None)?;
            let landed = CreateEventW(None, false, false, None)?;
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut buffer: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)?;
            let buffer = buffer.ok_or_else(windows::core::Error::empty)?;
            crate::host::name(&buffer, || "read-back of renderer port 1's twin".to_owned());
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data))?;
            Ok(Back { queue, allocator, list, fence, done: 0, copied, landed, _buffer: buffer, data: data.cast::<u8>().cast_const(), size })
        }
    }

    /// Whether the drawing queue's submission `value` has landed (two
    /// seconds at most are waited for).
    fn landed(&self, fence: &ID3D12Fence, value: u64) -> bool {
        // SAFETY: a live fence, our event.
        unsafe {
            if fence.GetCompletedValue() >= value {
                return true;
            }
            if fence.SetEventOnCompletion(value, self.landed).is_err() {
                return false;
            }
            WaitForSingleObject(self.landed, 2_000);
            fence.GetCompletedValue() >= value
        }
    }

    /// The twin (`from`, all of it) copied into the buffer, waited for.
    fn read(&mut self, from: &ID3D12Resource) -> windows::core::Result<()> {
        // SAFETY: our own list, queue, fence and event, one read at a time;
        // two live buffers of `size` bytes.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            self.list.CopyBufferRegion(&self._buffer, 0, from, 0, self.size as u64);
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.done += 1;
            self.queue.Signal(&self.fence, self.done)?;
            self.fence.SetEventOnCompletion(self.done, self.copied)?;
            while self.fence.GetCompletedValue() < self.done {
                WaitForSingleObject(self.copied, 1_000);
                if self.fence.GetCompletedValue() < self.done {
                    crate::host::host().map_or(Ok(()), |h| h.device.GetDeviceRemovedReason())?;
                }
            }
        }
        Ok(())
    }
}

/// `spans` (title memory, from and to) without `cut` (`None`: as they are),
/// empty pieces left out.
fn without(spans: &[(usize, usize)], cut: Option<(usize, usize)>) -> Vec<(usize, usize)> {
    let Some((cut_from, cut_to)) = cut else {
        return spans.to_vec();
    };
    let mut out = Vec::with_capacity(spans.len() + 1);
    for &(from, to) in spans {
        if from < cut_from.min(to) {
            out.push((from, cut_from.min(to)));
        }
        if cut_to.max(from) < to {
            out.push((cut_to.max(from), to));
        }
    }
    out
}

/// The 4 KiB parts written of 64 KiB blocks (block number, bit `k` for part
/// `k`), as runs of title memory (address, bytes) within `[start, end)`.
fn runs_of(written: impl IntoIterator<Item = (usize, u16)>, start: usize, end: usize) -> Vec<(usize, usize)> {
    const PAGE: usize = crate::watch::PAGE;
    let mut runs = Vec::new();
    for (page, parts) in written {
        let mut k = 0;
        while k < 16 {
            if parts & 1 << k == 0 {
                k += 1;
                continue;
            }
            // A run of written parts.
            let first = k;
            while k < 16 && parts & 1 << k != 0 {
                k += 1;
            }
            let from = (page * PAGE + first * PART).max(start);
            let to = (page * PAGE + k * PART).min(end);
            if from < to {
                runs.push((from, to - from));
            }
        }
    }
    runs
}

/// Of `title`, the runs of 8-byte words that differ from `sent` go into
/// `sent` and into `twin` at the same offsets, and the 64-byte lines they
/// lie in are given `generation` in `gens` (one each from the start of
/// `title`); the bytes moved.
///
/// # Safety
/// `twin` is writable for `title.len()` bytes.
unsafe fn send_changed(title: &[u8], sent: &mut [u8], twin: *mut u8, gens: &mut [u32], generation: u32) -> usize {
    let mut moved = 0;
    let mut part = 0;
    while part < title.len() {
        let end = (part + PART).min(title.len());
        if title[part..end] != sent[part..end] {
            if parts() {
                sent[part..end].copy_from_slice(&title[part..end]);
                // SAFETY: the caller's; `part..end` lies in the twin.
                unsafe { std::ptr::copy_nonoverlapping(sent.as_ptr().add(part), twin.add(part), end - part) };
                gens[part / LINE..end.div_ceil(LINE)].fill(generation);
                moved += end - part;
                part = end;
                continue;
            }
            let mut at = part;
            while at < end {
                let word = (at + 8).min(end);
                if title[at..word] == sent[at..word] {
                    at = word;
                    continue;
                }
                // A run of differing words.
                let first = at;
                while at < end {
                    let word = (at + 8).min(end);
                    if title[at..word] == sent[at..word] {
                        break;
                    }
                    at = word;
                }
                sent[first..at].copy_from_slice(&title[first..at]);
                // SAFETY: the caller's; `first..at` lies in the twin.
                unsafe { std::ptr::copy_nonoverlapping(sent.as_ptr().add(first), twin.add(first), at - first) };
                gens[first / LINE..at.div_ceil(LINE)].fill(generation);
                moved += at - first;
            }
        }
        part = end;
    }
    moved
}

/// `MUD_TWIN_COLD=<syncs>` (on by default since 2026-12-11 at
/// [`COLD_AFTER`] syncs, also for `1`; `0`: off; read once; `MUD_AB` can pick
/// it, on at the number given): an exact twin's
/// syncs ask the kernel only about the blocks the title wrote lately. A
/// 64 KiB block of the region that none of the last `<syncs>` syncs found
/// written is made read-only, **cold**, and the kernel is not asked about it
/// any more: the next write there, the title's or ours, faults, and the block
/// is made writable again and asked about from the next sync on
/// ([`cold_fault`]); a write of the kernel's (a file read into it) opens it
/// first ([`cold_kernel_writes`]). The kernel's write watch goes on through
/// all of it and still names each 4 KiB page written (measured 2026-12-11, a
/// program of its own: written, read-only and back, the page named; asked
/// while read-only, an answer): what a sync sends is what it sent without.
///
/// Why: a sync asked the kernel about all 174 MB of the region, 8 times a
/// frame, 295 µs each: 2.36 ms a frame of the copier's, which our side waited
/// 1.90 ms a frame for (walk play-1796958796; 89% of the kernel's askings of
/// that frame, all threads). An asking walks about 1 µs a MiB (171 µs over the
/// 174 MB, 12.5 over 8 MiB, 2.6 over 64 KiB, measured apart), besides what it
/// finds written. What it costs: a fault of the title's at the first write
/// into a cold block (its thread's, a few µs, said in the frame line with our
/// handler's share), and 1.2 µs of ours for each block made cold.
///
/// Walked twice (A/B, 20 s phases, release): at 16 syncs (play-1796963807,
/// recording 043650) about 88 blocks a frame went cold and were written
/// again, a fault each of ~30 µs in our handler plus ~67 that found the block
/// opened by another, 2.45 ms a frame of the title's threads and 0.56 faults a
/// frame of 1 ms or more; at 480 (play-1796966048, recording 051411) 0.1
/// faults a frame, none of 1 ms, 2.5 blocks a frame made cold, the kernel
/// walking ~50 MB a sync in 15 runs: the syncs' asking 1.99-2.24 ms a frame
/// against 2.34-3.00, our side's wait for the copier 2.17-2.60 against
/// 2.42-3.06, frames 20.55 ms against 20.78 (recording), no write refused.
fn cold_after() -> u32 {
    static SET: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let set = *SET.get_or_init(|| cold_after_of(std::env::var("MUD_TWIN_COLD").ok().as_deref()));
    match crate::ab::pick("MUD_TWIN_COLD") {
        Some(true) if set == 0 => COLD_AFTER,
        Some(false) => 0,
        _ => set,
    }
}

/// [`cold_after`] as set: `0` off (0); unset, `1` or not a number
/// [`COLD_AFTER`]; another number that many syncs (2 at least).
fn cold_after_of(value: Option<&str>) -> u32 {
    match value.map(str::trim).map(str::parse::<u32>) {
        Some(Ok(0)) => 0,
        None | Some(Err(_)) | Some(Ok(1)) => COLD_AFTER,
        Some(Ok(n)) => n.max(2),
    }
}

/// Syncs without a write before a block goes cold by default: about a second
/// (eight syncs a frame). A fault costs ~30 µs where blocks churn, keeping a
/// block asked about ~0.5 µs a frame: only a block quiet for some 60 frames
/// is worth making cold (at 16 syncs, 88 a frame went cold and faulted back).
const COLD_AFTER: u32 = 480;

/// A block's state in [`Cold`]: cold (read-only by our hand), or, below it,
/// the syncs since one found it written.
const COLD: u32 = 1 << 31;

/// Blocks of the region not asked about between two that are, as few as
/// this, are asked about too: a call to the kernel costs about as much as
/// walking 1 MiB.
const COLD_GAP: usize = 16;

/// The write watch's block (64 KiB).
const COLD_BLOCK: usize = crate::watch::PAGE;

/// An exact twin's region by 64 KiB block for [`cold_after`]: each block's
/// state ([`COLD`] or its quiet syncs).
struct Cold {
    start: usize,
    end: usize,
    blocks: Box<[AtomicU32]>,
    /// Held while a block goes cold or is opened, with its protection
    /// changed under it; a sync's plan reads the blocks under it.
    lock: Mutex<()>,
    /// Blocks cold now.
    count: AtomicUsize,
}

/// The cold regions, for the fault handler ([`cold_fault`]).
static COLDS: std::sync::RwLock<Vec<Arc<Cold>>> = std::sync::RwLock::new(Vec::new());
/// Whether a block was ever made cold (a quick look for the fault handler).
static ANY_COLD: AtomicBool = AtomicBool::new(false);

/// Since the last frame line: blocks opened by a write's fault, nanoseconds
/// of our handler for them, blocks made cold, blocks opened for a write of
/// the kernel's, syncs asked in part, KiB those askings walked, the runs
/// they asked, blocks cold at those syncs (summed), protections refused,
/// faults on a block another thread had opened.
static COLD_STATS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

impl Cold {
    fn new(start: usize, end: usize) -> Cold {
        let n = (end - start).div_ceil(COLD_BLOCK);
        Cold { start, end, blocks: (0..n).map(|_| AtomicU32::new(0)).collect(), lock: Mutex::new(()), count: AtomicUsize::new(0) }
    }

    /// Title memory of blocks `[from, to)`.
    fn span(&self, from: usize, to: usize) -> (usize, usize) {
        (self.start + from * COLD_BLOCK, (self.start + to * COLD_BLOCK).min(self.end))
    }

    /// Blocks `[from, to)` made read-only, or read-write again; whether the
    /// system did.
    fn protect(&self, from: usize, to: usize, writable: bool) -> bool {
        use windows_sys::Win32::System::Memory::{PAGE_READONLY, PAGE_READWRITE, VirtualProtect};
        let (at, end) = self.span(from, to);
        let mut old = 0;
        // SAFETY: committed title memory of the region (the private heap,
        // read-write when made); only its protection changes.
        let done = unsafe { VirtualProtect(at as *const _, end - at, if writable { PAGE_READWRITE } else { PAGE_READONLY }, &mut old) } != 0;
        if !done {
            COLD_STATS[8].fetch_add(1, Ordering::Relaxed);
        }
        done
    }

    /// Before a sync's asking: the blocks no sync found written for `after`
    /// syncs made cold (not those the kernel is writing now), each run in one
    /// call; with `after` 0, every cold block opened again. The ranges to ask
    /// the kernel about: every block that was not cold, those made cold now
    /// among them (what came before their protection is in this asking), runs
    /// closer than [`COLD_GAP`] joined. The blocks of `keep` (title memory,
    /// `MUD_RING_FROM_TITLE=1`'s ring, which the kernel is not asked about)
    /// are never made cold: a write there would fault every time.
    fn plan(&self, after: u32, keep: Option<(usize, usize)>) -> Vec<(usize, usize)> {
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.blocks.len();
        if after == 0 {
            self.open_held(0, n);
            return vec![(self.start, self.end)];
        }
        let hot: Vec<bool> = self.blocks.iter().map(|b| b.load(Ordering::Acquire) < COLD).collect();
        // (Read under the lock: a write the kernel begins after this opens
        // what is made cold here, once the lock is let go.)
        let first = self.start / COLD_BLOCK;
        let busy = crate::watch::kernel_left_alone_in(first, first + n);
        let kept = |i: usize| {
            let (at, end) = self.span(i, i + 1);
            keep.is_some_and(|(from, to)| at < to && from < end)
        };
        let mut cooled = 0;
        let mut i = 0;
        while i < n {
            let ready = |i: usize| {
                hot[i] && !kept(i) && self.blocks[i].load(Ordering::Acquire) >= after && !busy.iter().any(|&(a, b)| (a..b).contains(&(first + i)))
            };
            if !ready(i) {
                i += 1;
                continue;
            }
            let from = i;
            while i < n && ready(i) {
                self.blocks[i].store(COLD, Ordering::Release);
                i += 1;
            }
            // (Before the protection: a write that faults after it finds the
            // handler looking.)
            ANY_COLD.store(true, Ordering::SeqCst);
            if self.protect(from, i, false) {
                cooled += i - from;
            } else {
                for block in &self.blocks[from..i] {
                    block.store(0, Ordering::Release);
                }
            }
        }
        if cooled > 0 {
            self.count.fetch_add(cooled, Ordering::Relaxed);
            COLD_STATS[2].fetch_add(cooled as u64, Ordering::Relaxed);
        }
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (i, _) in hot.iter().enumerate().filter(|(_, h)| **h) {
            match runs.last_mut() {
                Some((_, to)) if i - *to <= COLD_GAP => *to = i + 1,
                _ => runs.push((i, i + 1)),
            }
        }
        let walked: usize = runs.iter().map(|&(a, b)| b - a).sum();
        COLD_STATS[4].fetch_add(1, Ordering::Relaxed);
        COLD_STATS[5].fetch_add((walked * (COLD_BLOCK >> 10)) as u64, Ordering::Relaxed);
        COLD_STATS[6].fetch_add(runs.len() as u64, Ordering::Relaxed);
        COLD_STATS[7].fetch_add(self.count.load(Ordering::Relaxed) as u64, Ordering::Relaxed);
        runs.into_iter().map(|(a, b)| self.span(a, b)).collect()
    }

    /// After the sync's asking: the blocks of `written` (64 KiB pages found
    /// written since the last sync) quiet for no sync, the others not cold
    /// one sync quieter. (Only the sync makes a block cold, and it is this
    /// thread's; who opens one only changes it from cold.)
    fn after(&self, written: impl Iterator<Item = usize>) {
        let first = self.start / COLD_BLOCK;
        let mut found = vec![false; self.blocks.len()];
        for page in written {
            if let Some(f) = page.checked_sub(first).and_then(|i| found.get_mut(i)) {
                *f = true;
            }
        }
        for (block, found) in self.blocks.iter().zip(found) {
            let quiet = block.load(Ordering::Acquire);
            if quiet >= COLD {
                continue;
            }
            let next = if found { 0 } else { (quiet + 1).min(COLD - 1) };
            let _ = block.compare_exchange(quiet, next, Ordering::AcqRel, Ordering::Relaxed);
        }
    }

    /// The cold blocks of `[from, to)` opened, with the lock held; how many.
    fn open_held(&self, from: usize, to: usize) -> usize {
        let mut opened = 0;
        let mut i = from;
        while i < to {
            if self.blocks[i].load(Ordering::Acquire) < COLD {
                i += 1;
                continue;
            }
            let run = i;
            while i < to && self.blocks[i].load(Ordering::Acquire) >= COLD {
                i += 1;
            }
            // (Left cold if the system refuses: a fault there opens it, or
            // fails as it would have.)
            if self.protect(run, i, true) {
                for block in &self.blocks[run..i] {
                    block.store(0, Ordering::Release);
                }
                opened += i - run;
            }
        }
        if opened > 0 {
            self.count.fetch_sub(opened, Ordering::Relaxed);
        }
        opened
    }

    /// The cold blocks of title memory `[at, end)` opened; how many.
    fn open(&self, at: usize, end: usize) -> usize {
        let (at, end) = (at.max(self.start), end.min(self.end));
        if at >= end || self.count.load(Ordering::Acquire) == 0 {
            return 0;
        }
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.open_held((at - self.start) / COLD_BLOCK, (end - self.start).div_ceil(COLD_BLOCK))
    }

    /// A write at `at` (in the region) faulted: its block opened if it is
    /// cold. Whether the write may be made again.
    fn fault(&self, at: usize) -> bool {
        let began = std::time::Instant::now();
        let i = (at - self.start) / COLD_BLOCK;
        let held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.blocks[i].load(Ordering::Acquire) < COLD {
            drop(held);
            // Another thread opened it after this one faulted: made again.
            // (Not ours otherwise: the fault goes on to the other handlers.)
            let again = crate::watch::writable(at);
            if again {
                COLD_STATS[9].fetch_add(1, Ordering::Relaxed);
            }
            return again;
        }
        let opened = self.open_held(i, i + 1) == 1;
        drop(held);
        if opened {
            COLD_STATS[0].fetch_add(1, Ordering::Relaxed);
            COLD_STATS[1].fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        opened
    }
}

/// The cold region holding `at`, if any.
fn cold_at(at: usize) -> Option<Arc<Cold>> {
    COLDS.read().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.start <= at && at < c.end).cloned()
}

/// From the write fault handler (`crate::watch`, first in the process): a
/// write at `at` faulted. Whether it was into a cold block of a twin's
/// region ([`cold_after`]), now open, and the write may be made again.
pub(crate) fn cold_fault(at: usize) -> bool {
    if !ANY_COLD.load(Ordering::Acquire) {
        return false;
    }
    cold_at(at).is_some_and(|c| c.fault(at))
}

/// The kernel is about to write title memory `[at, at + len)`
/// (`crate::watch::kernel_writing`, `crate::watch::writing`): the cold blocks
/// there opened first (a write of the kernel's into a read-only page fails,
/// it does not fault). A sync does not make a block cold while the kernel
/// writes it (`crate::watch::kernel_left_alone_in`). How many were opened
/// (counted by `crate::watch::kernel_will_complete`).
pub(crate) fn cold_kernel_writes(at: usize, len: usize) -> usize {
    if !ANY_COLD.load(Ordering::Acquire) || len == 0 {
        return 0;
    }
    let end = at.saturating_add(len);
    let colds: Vec<Arc<Cold>> = COLDS.read().unwrap_or_else(|e| e.into_inner()).iter().filter(|c| c.start < end && at < c.end).cloned().collect();
    let mut all = 0;
    for cold in colds {
        let opened = cold.open(at, end);
        COLD_STATS[3].fetch_add(opened as u64, Ordering::Relaxed);
        all += opened;
    }
    all
}

/// [`cold_after`]'s part of the frame line (empty when it never ran).
fn cold_line(frames: f64) -> String {
    let s: [f64; 10] = std::array::from_fn(|i| COLD_STATS[i].swap(0, Ordering::Relaxed) as f64);
    if s[4] == 0.0 && s[0] == 0.0 && s[3] == 0.0 {
        return String::new();
    }
    let syncs = s[4].max(1.0);
    let blocks: usize = COLDS.read().unwrap_or_else(|e| e.into_inner()).iter().map(|c| c.blocks.len()).sum();
    format!(
        "; quiet blocks read-only (MUD_TWIN_COLD): {:.1} syncs a frame asked in part, the kernel walking {:.1} MB of each in {:.1} runs \
         ({:.0} of {blocks} blocks read-only), {:.1} blocks a frame made read-only, {:.1} opened by a write's fault ({:.2} µs each in our handler, \
         {:.1} found opened by another), {:.1} opened for the kernel's writes, {:.1} protections refused",
        s[4] / frames,
        s[5] / 1024.0 / syncs,
        s[6] / syncs,
        s[7] / syncs,
        s[2] / frames,
        s[0] / frames,
        s[1] / 1000.0 / s[0].max(1.0),
        s[9] / frames,
        s[3] / frames,
        s[8] / frames,
    )
}

/// For the frame-rate line.
pub(super) fn log(frames: f64) {
    if !on() {
        return;
    }
    let mut per: Vec<f64> = STATS[..5].iter().map(|s| s.swap(0, Ordering::Relaxed) as f64 / frames).collect();
    per.extend(STATS[8..].iter().map(|s| s.swap(0, Ordering::Relaxed) as f64 / frames));
    tracing::info!(
        "renderer port 1 on twins in the card's memory (MUD_PORT_TWIN=1): {} made ({} MB), {} refused; per frame {:.1} syncs, {:.0} blocks of 64 KiB \
         found written, {:.1} KB of changed bytes sent, {:.2} ms; {:.1} askings the write watch could not answer; {:.2} read-backs, {:.1} KB of what \
         shaders wrote merged into the title's memory, {:.1} parts skipped (sent since), {:.1} ms copying, {:.1} ms merging, {:.2} waits for a \
         submission timed out; constant buffers {:.0} read in the twin where the title wrote them, {:.0} filled (not on 256 bytes); {:.1} \
         syncs at our submissions left out (synced as the title submitted); {:.2} ms of the syncs asking the write watch which pages; \
         syncs handed to our copier (MUD_TWIN_ASIDE) {:.1}, done there in {:.2} ms, waited for by our side {:.2} times, {:.2} ms; syncs found queued behind one of the same twin {:.1}, done with it (MUD_TWIN_MERGE) {:.1}{}",
        STATS[5].load(Ordering::Relaxed),
        STATS[6].load(Ordering::Relaxed) >> 20,
        STATS[7].load(Ordering::Relaxed),
        per[0],
        per[1],
        per[2] / 1024.0,
        per[3] / 1000.0,
        per[4],
        per[5],
        per[6] / 1024.0,
        per[7],
        per[8] / 1000.0,
        per[9] / 1000.0,
        per[10],
        per[11],
        per[12],
        per[13],
        per[14] / 1000.0,
        per[15],
        per[16] / 1000.0,
        per[17],
        per[18] / 1000.0,
        per[19],
        per[20],
        cold_line(frames) + &own_line(frames),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_TWIN_SETTLE_OWN`: on unless `0`; a submission waits for the
    /// copies handed by the end of the handings up to its title submit, the
    /// most of them where two title threads noted out of order.
    #[test]
    fn a_submission_waits_for_its_own_syncs_alone() {
        assert!(settle_own_of(None) && !settle_own_of(Some("0")) && !settle_own_of(Some(" 0 ")) && settle_own_of(Some("1")));
        let marks: std::collections::VecDeque<(u64, u64)> = [(3, 5), (5, 9), (4, 11), (8, 14)].into_iter().collect();
        assert_eq!(handed_by(&marks, 2), None);
        assert_eq!(handed_by(&marks, 3), Some(5));
        assert_eq!(handed_by(&marks, 4), Some(11));
        assert_eq!(handed_by(&marks, 7), Some(11));
        assert_eq!(handed_by(&marks, 9), Some(14));
    }

    /// `MUD_TWIN_SNAPSHOT`: a snapshot's runs fill chunks in order, a run
    /// split where a chunk ends, each piece at its offset in the twin.
    #[test]
    fn snapshot_runs_fill_chunks_in_order() {
        let start = 0x5830_0000usize;
        let mut made = 0;
        let pieces = into_chunks(start, &[(start + 0x1000, 0x2000), (start + 0x10_0000, CHUNK as usize)], || {
            made += 1;
            Some(made)
        })
        .expect("chunks");
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0].0, 1);
        assert_eq!(pieces[0].1, vec![(0x1000, 0, 0x2000), (0x10_0000, 0x2000, CHUNK - 0x2000)]);
        assert_eq!(pieces[1].1, vec![(0x10_0000 + CHUNK - 0x2000, 0, 0x2000)]);
        // No chunk: none at all.
        assert!(into_chunks::<u32>(start, &[(start, 16)], || None).is_none());
    }

    /// The snapshots a submission takes: up to the last numbered no later
    /// than its lists' newest title submit, in the order taken (title
    /// threads may take them out of their numbers' order); none known: all.
    #[test]
    fn a_submission_takes_the_snapshots_up_to_its_title_submit() {
        let ts = [3u64, 4, 6, 5, 7];
        assert_eq!(applied_prefix(ts.iter().copied(), Some(4)), 2);
        assert_eq!(applied_prefix(ts.iter().copied(), Some(5)), 4, "6 was taken before 5: it goes with it");
        assert_eq!(applied_prefix(ts.iter().copied(), Some(2)), 0);
        assert_eq!(applied_prefix(ts.iter().copied(), Some(9)), 5);
        assert_eq!(applied_prefix(ts.iter().copied(), None), 5);
    }

    /// `MUD_TWIN_DIFFS`: the pages a later sync put, each once, and of them
    /// those whose bytes differ from the sync up to the submission's.
    #[test]
    fn pages_newer_than_a_submission_are_counted_and_compared() {
        let mut hashes: std::collections::HashMap<u64, std::collections::VecDeque<(u64, u64)>> = Default::default();
        hashes.insert(1, [(2, 0xa), (5, 0xa)].into_iter().collect());
        hashes.insert(2, [(2, 0xb), (6, 0xc)].into_iter().collect());
        hashes.insert(3, [(6, 0xd)].into_iter().collect());
        let synced: Vec<(u64, Vec<u64>)> = vec![(2, vec![1, 2]), (5, vec![1]), (6, vec![2, 3, 1])];
        let count = |upto| newer_of(upto, synced.iter().map(|(t, p)| (*t, p.as_slice())), |page| hashes.get(&page));
        // Up to 4: pages 1 (same bytes again), 2 (other bytes), 3 (no older).
        assert_eq!(count(4), (3, 1, 1));
        // Up to 6: nothing newer.
        assert_eq!(count(6), (0, 0, 0));
        // A page's hash: other bytes, another hash.
        assert_ne!(page_hash(&[1, 2, 3]), page_hash(&[1, 2, 4]));
    }

    /// The written parts of 64 KiB blocks become runs of title memory,
    /// clipped to the region, one block's runs apart from the next's.
    #[test]
    fn written_parts_make_runs_in_the_region() {
        const PAGE: usize = crate::watch::PAGE;
        // The region starts a part into block 2 and ends a part short of 4.
        let (start, end) = (2 * PAGE + PART, 4 * PAGE - PART);
        // Block 2: parts 0, 1, 2 and 15; block 3: all of them; block 5: out.
        let runs = runs_of([(2, 0b1000_0000_0000_0111u16), (3, u16::MAX), (5, 1)], start, end);
        assert_eq!(runs, vec![(start, 2 * PART), (3 * PAGE - PART, PART), (3 * PAGE, PAGE - PART)]);
        assert!(runs_of([(3, 0)], start, end).is_empty());
    }

    /// `MUD_TWIN_MERGE`: of the copies queued behind a sync just taken,
    /// those right behind it of the same twin are taken with it (counted
    /// either way, taken only when merging); not one of another twin, nor
    /// what follows that, nor a copy that is no sync.
    #[test]
    fn syncs_queued_behind_one_of_the_same_twin_are_done_with_it() {
        let mut queued: std::collections::VecDeque<(usize, Handed)> =
            [1usize, 1, 2, 1, 0].into_iter().map(|tag| (tag, Box::new(|| {}) as Handed)).collect();
        assert_eq!(take_merged(&mut queued, 1, false), (2, 0));
        assert_eq!(queued.len(), 5);
        assert_eq!(take_merged(&mut queued, 1, true), (2, 2));
        assert_eq!(queued.iter().map(|c| c.0).collect::<Vec<_>>(), [2, 1, 0]);
        assert_eq!(take_merged(&mut queued, 0, true), (0, 0));
        assert_eq!(queued.len(), 3);
        assert!(!merge_of(None) && !merge_of(Some("0")) && merge_of(Some("1")));
        assert!(!copier_fast_of(None) && !copier_fast_of(Some("")) && copier_fast_of(Some(" 1")));
    }

    /// Copies handed to the copier (`MUD_TWIN_ASIDE`) are all done once
    /// [`settle`] returns, however slow each is.
    #[test]
    fn handed_copies_are_done_when_settled() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        for i in 0..8 {
            let seen = seen.clone();
            hand(Box::new(move || {
                std::thread::sleep(std::time::Duration::from_millis(2));
                seen.lock().unwrap().push(i);
            }));
        }
        settle();
        let mut seen = seen.lock().unwrap().clone();
        // (In the order handed, but for a copier so slow that the waiting
        // thread did the rest.)
        seen.sort_unstable();
        assert_eq!(seen, (0..8).collect::<Vec<_>>());
        assert!(DONE.load(Ordering::Acquire) >= HANDED.load(Ordering::Acquire));
        // (Whether a settle with nothing handed since waits is not asked
        // here: the waits are counted for the whole process, and tests beside
        // this one hand copies and settle too.)
    }

    /// Only the words that differ go up, in runs; the rest of the twin
    /// (what the card wrote) stays; the parts sent are given the generation.
    #[test]
    fn only_changed_words_are_sent() {
        let mut title = vec![0u8; 3 * 4096 + 12];
        let mut sent = title.clone();
        let mut twin = vec![0xeeu8; title.len()];
        let mut gens = vec![0u32; title.len().div_ceil(LINE)];
        // Nothing changed: nothing goes.
        // SAFETY: `twin` holds `title.len()` bytes.
        assert_eq!(unsafe { send_changed(&title, &mut sent, twin.as_mut_ptr(), &mut gens, 1) }, 0);
        assert!(twin.iter().all(|&b| b == 0xee));
        assert!(gens.iter().all(|&g| g == 0));
        // Two bytes in one word, a run of three words across a part's end,
        // and the last bytes (past the last whole word).
        title[17] = 1;
        title[18] = 2;
        for b in &mut title[4096 - 8..4096 + 16] {
            *b = 9;
        }
        let last = title.len() - 1;
        title[last] = 7;
        // SAFETY: as above.
        let moved = unsafe { send_changed(&title, &mut sent, twin.as_mut_ptr(), &mut gens, 2) };
        assert_eq!(moved, 8 + 24 + 4);
        assert_eq!(sent, title);
        assert_eq!(&twin[16..24], &title[16..24]);
        assert_eq!(&twin[4096 - 8..4096 + 16], &title[4096 - 8..4096 + 16]);
        assert_eq!(twin[last], 7);
        // The lines sent: byte 17's, the two the run spans, the last.
        let given: Vec<usize> = gens.iter().enumerate().filter(|g| *g.1 == 2).map(|g| g.0).collect();
        assert_eq!(given, [0, 4096 / LINE - 1, 4096 / LINE, last / LINE]);
        // What was not changed is the card's still.
        assert!(twin[..16].iter().chain(&twin[24..4096 - 8]).chain(&twin[4096 + 16..last - 3]).all(|&b| b == 0xee));
    }

    /// What the card changed comes into the title's memory and what was
    /// sent, but not over a word the CPU wrote since; then a CPU write of
    /// the value it had before shaders wrote goes up again.
    #[test]
    fn what_shaders_wrote_is_merged_where_the_cpu_did_not_write() {
        let mut title = vec![5u8; 64];
        let mut sent = title.clone();
        let mut card = title.clone();
        // Shaders wrote words 1 and 2; the CPU wrote word 2 since the sync.
        card[8..24].fill(0xaa);
        title[16..24].fill(0x11);
        // SAFETY: `title` holds 64 bytes.
        let moved = unsafe { merge_words(&card, &mut sent, title.as_mut_ptr()) };
        assert_eq!(moved, 8);
        assert!(title[8..16].iter().all(|&b| b == 0xaa), "the card's word is the title's");
        assert!(title[16..24].iter().all(|&b| b == 0x11), "the CPU's later word stays");
        assert!(sent[8..16].iter().all(|&b| b == 0xaa));
        assert!(sent[16..24].iter().all(|&b| b == 5), "still to be sent: the CPU's");
        // The CPU writes word 1 back to 5, the value it had before: it differs
        // from what was sent (the card's), so it goes up.
        title[8..16].fill(5);
        let mut twin = card.clone();
        let mut gens = vec![0u32; 1];
        // SAFETY: `twin` holds 64 bytes.
        let moved = unsafe { send_changed(&title, &mut sent, twin.as_mut_ptr(), &mut gens, 3) };
        assert_eq!(moved, 16);
        assert!(twin[8..24].iter().zip(&title[8..24]).all(|(a, b)| a == b));
    }

    /// `MUD_TWIN_COLD`: on at the default number unless `0`; another number
    /// that many syncs.
    #[test]
    fn quiet_blocks_go_cold_unless_told_not_to() {
        assert_eq!(cold_after_of(None), COLD_AFTER);
        assert_eq!(cold_after_of(Some("0")), 0);
        assert_eq!(cold_after_of(Some("soon")), COLD_AFTER);
        assert_eq!(cold_after_of(Some(" 1 ")), COLD_AFTER);
        assert_eq!(cold_after_of(Some("1000")), 1000);
    }

    /// `MUD_TWIN_COLD`, in memory the kernel watches as the private heap: the
    /// blocks no sync found written go read-only and out of the kernel's
    /// asking; a write into one faults, opens it, and the next asking names
    /// its 4 KiB page; a write of the kernel's opens one first; off, all of
    /// them are opened.
    #[test]
    fn a_cold_block_written_is_asked_about_again_with_its_page() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READONLY, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualQuery,
        };
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        const BLOCKS: usize = 64;
        // SAFETY: a fresh write-watched allocation, freed at the end.
        let start = unsafe { VirtualAlloc(std::ptr::null(), BLOCKS * COLD_BLOCK, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as usize;
        assert_ne!(start, 0);
        let end = start + BLOCKS * COLD_BLOCK;
        let cold = Arc::new(Cold::new(start, end));
        COLDS.write().unwrap().push(cold.clone());
        let protection = |block: usize| {
            // SAFETY: a query of our allocation into a local.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            unsafe { VirtualQuery((start + block * COLD_BLOCK) as *const _, &mut info, std::mem::size_of_val(&info)) };
            info.Protect
        };
        let write = |block: usize, part: usize| {
            // SAFETY: committed memory of ours (read-only by our hand when
            // cold: the fault handler opens it).
            unsafe { ((start + block * COLD_BLOCK + part * PART + 8) as *mut u8).write_volatile(7) };
        };
        // One sync as `parts_due` makes it: the blocks found written since
        // the last, with their parts.
        let mut since = crate::watch::writes(start, end, true).expect("watched").0;
        let mut sync = |after: u32| {
            let runs = cold.plan(after, None);
            let (now, pages) = crate::watch::writes_in(start, end, &runs).expect("asked");
            let due: Vec<(usize, u64)> = pages.into_iter().filter(|&(_, asked)| asked > since).map(|(page, _)| (page, since)).collect();
            cold.after(due.iter().map(|&(page, _)| page));
            let parts = crate::watch::parts_written(&due);
            since = now;
            (runs, due.iter().map(|&(page, _)| page - start / COLD_BLOCK).zip(parts).collect::<Vec<_>>())
        };
        write(3, 0);
        let (runs, found) = sync(2);
        assert_eq!(runs, vec![(start, end)], "nothing cold yet: all of it asked");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, 3);
        write(3, 1);
        sync(2);
        // Every block but 3 quiet for two syncs: cold now, asked about this
        // once more (what came before the protection).
        write(3, 3);
        let (runs, _) = sync(2);
        assert_eq!(runs, vec![(start, end)]);
        assert_eq!(cold.count.load(Ordering::Relaxed), BLOCKS - 1);
        assert_eq!(protection(10), PAGE_READONLY);
        assert_eq!(protection(3), PAGE_READWRITE);
        write(3, 4);
        let (runs, _) = sync(2);
        assert_eq!(runs, vec![(start + 3 * COLD_BLOCK, start + 4 * COLD_BLOCK)], "only the block written lately");
        // A write into a cold block: it faults and is opened; the next sync
        // asks about it, and finds the 4 KiB page written.
        write(40, 5);
        assert_eq!(protection(40), PAGE_READWRITE);
        let (runs, found) = sync(2);
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(runs.contains(&(start + 40 * COLD_BLOCK, start + 41 * COLD_BLOCK)), "{runs:?}");
        assert_eq!(found.iter().find(|f| f.0 == 40).map(|f| f.1), Some(1 << 5), "{found:?}");
        // The kernel's write: opened before it.
        assert_eq!(protection(50), PAGE_READONLY);
        drop(crate::watch::kernel_writing(start + 50 * COLD_BLOCK + 100, 16));
        assert_eq!(protection(50), PAGE_READWRITE);
        assert!(cold.blocks[50].load(Ordering::Relaxed) < COLD);
        // Off: every block opened, the whole range asked.
        let (runs, _) = sync(0);
        assert_eq!(runs, vec![(start, end)]);
        assert_eq!(cold.count.load(Ordering::Relaxed), 0);
        assert_eq!(protection(10), PAGE_READWRITE);
        COLDS.write().unwrap().retain(|c| !Arc::ptr_eq(c, &cold));
        // SAFETY: our allocation.
        unsafe { VirtualFree(start as *mut _, 0, MEM_RELEASE) };
    }

    /// `MUD_RING_FROM_TITLE=1`: the ring's blocks, kept out of the kernel's
    /// asking, never go cold however quiet the kernel finds them; the asking
    /// is the region without them.
    #[test]
    fn the_rings_blocks_never_go_cold() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        const BLOCKS: usize = 32;
        // SAFETY: a fresh write-watched allocation, freed at the end.
        let start = unsafe { VirtualAlloc(std::ptr::null(), BLOCKS * COLD_BLOCK, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as usize;
        assert_ne!(start, 0);
        let end = start + BLOCKS * COLD_BLOCK;
        let cold = Arc::new(Cold::new(start, end));
        COLDS.write().unwrap().push(cold.clone());
        // The ring: blocks 8 to 15 (a part of block 16 too).
        let ring = (start + 8 * COLD_BLOCK, start + 16 * COLD_BLOCK + 100);
        for _ in 0..4 {
            let runs = cold.plan(1, Some(ring));
            cold.after(std::iter::empty());
            let asked = without(&runs, Some(ring));
            assert!(asked.iter().all(|&(a, b)| b <= ring.0 || a >= ring.1), "{asked:?}");
        }
        assert_eq!(cold.count.load(Ordering::Relaxed), BLOCKS - 9, "all but the ring's 9 blocks cold");
        assert!((8..=16).all(|b| cold.blocks[b].load(Ordering::Relaxed) < COLD));
        assert!(cold.blocks[7].load(Ordering::Relaxed) >= COLD && cold.blocks[17].load(Ordering::Relaxed) >= COLD);
        cold.plan(0, Some(ring));
        COLDS.write().unwrap().retain(|c| !Arc::ptr_eq(c, &cold));
        // SAFETY: our allocation.
        unsafe { VirtualFree(start as *mut _, 0, MEM_RELEASE) };
    }

    #[test]
    fn spans_without_a_cut() {
        let spans = [(0, 10), (20, 30), (40, 50)];
        assert_eq!(without(&spans, None), spans);
        assert_eq!(without(&spans, Some((25, 45))), [(0, 10), (20, 25), (45, 50)]);
        assert_eq!(without(&spans, Some((0, 50))), []);
        assert_eq!(without(&spans, Some((10, 20))), spans, "a cut between them");
        assert_eq!(without(&[(0, 100)], Some((30, 60))), [(0, 30), (60, 100)]);
    }

    /// `MUD_TWIN_COLD` with a thread writing as syncs go on: a few blocks
    /// often, others now and then (cold by then, most of them). No 4 KiB page
    /// written is left unnamed by the syncs.
    #[test]
    fn no_write_is_lost_while_blocks_go_cold() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const MEM_WRITE_WATCH: u32 = 0x20_0000;
        let _one = crate::watch::one_test_at_a_time();
        crate::watch::install();
        const BLOCKS: usize = 128;
        const PARTS: usize = COLD_BLOCK / PART;
        // SAFETY: a fresh write-watched allocation, freed at the end.
        let start = unsafe { VirtualAlloc(std::ptr::null(), BLOCKS * COLD_BLOCK, MEM_RESERVE | MEM_COMMIT | MEM_WRITE_WATCH, PAGE_READWRITE) } as usize;
        assert_ne!(start, 0);
        let end = start + BLOCKS * COLD_BLOCK;
        let cold = Arc::new(Cold::new(start, end));
        COLDS.write().unwrap().push(cold.clone());
        let mut since = crate::watch::writes(start, end, true).expect("watched").0;
        let stop = Arc::new(AtomicBool::new(false));
        let writer = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut written = vec![0u16; BLOCKS];
                let mut x = 0x9e37_79b9_7f4a_7c15u64;
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) || n < 20_000 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let block = if x.is_multiple_of(8) { (x >> 8) as usize % BLOCKS } else { (x >> 8) as usize % 4 };
                    let part = (x >> 32) as usize % PARTS;
                    // SAFETY: committed memory of ours (read-only by our hand
                    // when cold: the fault handler opens it).
                    unsafe { ((start + block * COLD_BLOCK + part * PART) as *mut u64).write_volatile(n) };
                    written[block] |= 1 << part;
                    n += 1;
                    if n.is_multiple_of(64) {
                        std::thread::yield_now();
                    }
                }
                written
            })
        };
        let mut found = vec![0u16; BLOCKS];
        let mut sync = |after: u32| {
            let runs = cold.plan(after, None);
            let (now, pages) = crate::watch::writes_in(start, end, &runs).expect("asked");
            let due: Vec<(usize, u64)> = pages.into_iter().filter(|&(_, asked)| asked > since).map(|(page, _)| (page, since)).collect();
            cold.after(due.iter().map(|&(page, _)| page));
            since = now;
            due.iter().map(|&(page, _)| page - start / COLD_BLOCK).zip(crate::watch::parts_written(&due)).collect::<Vec<_>>()
        };
        let mut note = |named: Vec<(usize, u16)>| named.into_iter().for_each(|(block, parts)| found[block] |= parts);
        let began = std::time::Instant::now();
        let mut syncs = 0;
        while began.elapsed() < std::time::Duration::from_millis(300) || syncs < 200 {
            note(sync(2));
            syncs += 1;
        }
        stop.store(true, Ordering::Relaxed);
        let written = writer.join().unwrap();
        // The last sync after the last write.
        note(sync(2));
        let missed: Vec<(usize, u16)> = written.iter().zip(&found).enumerate().filter(|(_, (w, f))| **w & !**f != 0).map(|(b, (w, f))| (b, w & !f)).collect();
        assert!(missed.is_empty(), "pages written and never named: {missed:?}");
        assert!(COLD_STATS[0].load(Ordering::Relaxed) > 0 || cold.count.load(Ordering::Relaxed) > 0, "blocks went cold");
        sync(0);
        COLDS.write().unwrap().retain(|c| !Arc::ptr_eq(c, &cold));
        // SAFETY: our allocation.
        unsafe { VirtualFree(start as *mut _, 0, MEM_RELEASE) };
    }
}
