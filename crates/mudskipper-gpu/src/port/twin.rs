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

/// The private heap ([`private_heap_made`]), if any.
pub(super) fn private_heap() -> Option<(usize, usize)> {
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
/// submissions left out (synced as the title submitted).
static STATS: [AtomicU64; 17] = [const { AtomicU64::new(0) }; 17];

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
    let whole = place(device, &heap, 0, bytes as u64).map_err(|e| format!("no buffer over the heap: {e}"))?;
    let mut data: *mut std::ffi::c_void = std::ptr::null_mut();
    let none = D3D12_RANGE { Begin: 0, End: 0 };
    // SAFETY: a live buffer in a heap the CPU maps; nothing is read.
    unsafe { whole.Map(0, Some(&none), Some(&mut data)) }.map_err(|e| format!("not mapped: {e}"))?;
    if data.is_null() {
        return Err("mapped at null".into());
    }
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
    let mut twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    for twin in twins.iter().filter(|t| t.end > at && t.start < end) {
        twin.gone.store(true, Ordering::Release);
        twin.ask.notify_all();
    }
    twins.retain(|t| t.end <= at || t.start >= end);
    ANY.store(!twins.is_empty(), Ordering::Release);
    drop(twins);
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
pub(crate) fn title_submits() {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    crate::heapfeed::layer_writes_due();
    let started = std::time::Instant::now();
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for twin in &twins {
        twin.sync();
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
pub(crate) fn sync(value: u64) {
    if !ANY.load(Ordering::Acquire) || LAST.swap(value, Ordering::AcqRel) == value {
        return;
    }
    crate::heapfeed::layer_writes_due();
    if at_title_submit() && !OURS.swap(false, Ordering::AcqRel) {
        STATS[16].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let started = std::time::Instant::now();
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for twin in &twins {
        twin.sync();
    }
    // The CPU's writes to the mapping (write-combined) are out before the
    // lists that read them are given to the queue.
    std::sync::atomic::fence(Ordering::SeqCst);
    for twin in &twins {
        twin.ask_back(value);
    }
    STATS[0].fetch_add(1, Ordering::Relaxed);
    STATS[3].fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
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
    let twins: Vec<Arc<Twin>> = TWINS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for twin in &twins {
        twin.sync();
    }
    std::sync::atomic::fence(Ordering::SeqCst);
}

impl Twin {
    /// [`sync`] of this twin.
    fn sync(&self) {
        if self.exact {
            // Fed: the title's announcements put its writes in the twin as
            // they come (`fed`), nothing from the write watch.
            if !crate::heapfeed::on() {
                self.sync_parts();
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
    fn sync_parts(&self) {
        const PAGE: usize = crate::watch::PAGE;
        let mut sent = self.sent.lock().unwrap_or_else(|e| e.into_inner());
        sent.generation = sent.generation.wrapping_add(1);
        let generation = sent.generation;
        let whole = sent.bytes.is_empty();
        // (The asking resets the kernel's notes: a page the title writes
        // from here on is found again at the next sync, so a page copied
        // while the title writes it goes up again then.)
        let Some((now, pages)) = crate::watch::writes(self.start, self.end, true) else {
            STATS[4].fetch_add(1, Ordering::Relaxed);
            return;
        };
        let since = sent.after;
        let due: Vec<(usize, u64)> = pages.into_iter().filter(|&(_, asked)| asked > since).map(|(page, _)| (page, since)).collect();
        let parts = crate::watch::parts_written(&due);
        let mut moved = 0;
        for (&(page, _), parts) in due.iter().zip(parts) {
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
                let from = (page * PAGE + first * PART).max(self.start);
                let to = (page * PAGE + k * PART).min(self.end);
                if from >= to {
                    continue;
                }
                let at = from - self.start;
                let len = to - from;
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
        }
        self.generation.store(generation, Ordering::Release);
        sent.after = now;
        STATS[1].fetch_add(due.len() as u64, Ordering::Relaxed);
        STATS[2].fetch_add(moved as u64, Ordering::Relaxed);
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
         syncs at our submissions left out (synced as the title submitted)",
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
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
