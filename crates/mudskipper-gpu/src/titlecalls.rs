//! What the title's threads spend in calls into the layer, and on the
//! faults of our guards over its memory, a frame (always counted: two clock
//! reads a call; for the recording's frame and HITCH lines).
//!
//! A third of the hitches in the world of the release runs of 2026-12-10
//! were the title's present itself 40-108 ms late, with our line standing at
//! nothing, nearly all of them while textures streamed in. What its threads
//! did meanwhile was not known: its file reads and opens, DirectStorage,
//! memory and its waits for asynchronous work go through us
//! (`mudskipper-hle`), as do its queue calls and present (here), and its
//! writes to memory we guard fault into our handler (`crate::watch`). Its
//! waits for its own events and semaphores go to the system and are not
//! counted.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// A family of the title's calls into the layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Call {
    /// `ReadFile`, `ReadFileEx`, `ReadFileScatter`, `fread`: the whole call.
    FileRead,
    /// Of those, ours before the system's read: the memory readied for the
    /// kernel's write and the guards opened over it.
    FileReadOurs,
    /// `CreateFile*`, `fopen`, `_wfopen`.
    FileOpen,
    /// DirectStorage: files opened, requests and statuses queued, submits,
    /// a queue closed.
    DStorage,
    /// `XMemVirtualAlloc`, and `XMemAllocDefault` and `XMemFreeDefault` (ours;
    /// not the title's own allocation hooks).
    MemoryAlloc,
    /// Physical pages allocated, mapped and freed, the title's frees of
    /// virtual memory.
    MemoryMap,
    /// `XAsyncGetStatus` asked to wait (not dispatches: they run the
    /// title's own callbacks).
    AsyncWait,
    /// A queue's `ExecuteCommandLists`.
    Execute,
    /// A queue's `Signal` and `Wait` of a fence.
    Fence,
    /// The present.
    Present,
    /// Waits for a frame event (the flip before each present, the polls of
    /// the frame's token).
    FrameEvent,
    /// `MakeResident` of new memory on the title's own thread (a texture's
    /// host copy made as its list is recorded): a part of whatever call it is
    /// in, said apart.
    Resident,
}

/// How many [`Call`]s there are.
pub const CALLS: usize = 12;

/// What they are called in the recording, in [`Call`]'s order.
pub const NAMES: [&str; CALLS] = [
    "file reads",
    "of them ours before the system's",
    "file opens",
    "DirectStorage",
    "memory allocations",
    "physical pages and mappings",
    "waits for async work",
    "ExecuteCommandLists",
    "fences",
    "the present",
    "frame events",
    "MakeResident on its own threads",
];

/// A part of the title's mapping calls (`Call::MemoryMap`), by call and by
/// what in them took the time (`mudskipper-hle` `xmem`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum MapPart {
    /// `XMemMapPhysicalPages`, whole (the title's own calls and those a
    /// scatter makes page by page).
    Map,
    /// `XMemMapPhysicalPagesScatter`, whole.
    Scatter,
    /// Physical pages allocated or freed, and the title's frees of virtual
    /// memory, whole.
    PagesAndFrees,
    /// Of the maps: in the private graphics heap, nothing done (a count).
    Private,
    /// Into the table of streamed pages (`MUD_SOFT_PAGES`).
    Soft,
    /// The same pages where they are already: left as they were (a count).
    Same,
    /// Nothing mapped there to unmap: left as it was (`MUD_MAP_QUICK`, a
    /// count).
    NothingToUnmap,
    /// Waiting for page-mapping copies asked before.
    Aliases,
    /// Waiting for the mapping lock (another mapping call, the copier).
    Lock,
    /// Waiting for our reads of title memory in place to end (the change's
    /// write lock).
    Readers,
    /// The table of streamed pages told (`soft::take`).
    SoftTake,
    /// The system's unmaps (`UnmapViewOfFile2`).
    HostUnmap,
    /// The system's placeholder cuts (`VirtualFree`).
    HostSplit,
    /// The system's maps (`MapViewOfFile3`).
    HostMap,
    /// The system's commits (`VirtualAlloc`).
    HostCommit,
    /// Our notices of the change to the GPU side, and the record of what is
    /// shown.
    Notices,
}

/// How many [`MapPart`]s there are.
pub const MAP_PARTS: usize = 16;

/// What they are called in the recording, in [`MapPart`]'s order.
pub const MAP_NAMES: [&str; MAP_PARTS] = [
    "XMemMapPhysicalPages",
    "scatter",
    "pages allocated and freed",
    "in the private heap",
    "into the table of streamed pages",
    "the same pages left",
    "nothing to unmap",
    "waiting for page-mapping copies",
    "waiting for the mapping lock",
    "waiting for our reads in place",
    "the table of streamed pages told",
    "the system's unmaps",
    "the system's cuts",
    "the system's maps",
    "the system's commits",
    "our notices",
];

/// Since the start, by [`MapPart`]: how many, nanoseconds.
static MAP: [[AtomicU64; 2]; MAP_PARTS] = [const { [const { AtomicU64::new(0) }; 2] }; MAP_PARTS];

/// A part of a mapping call took `took` (zero: only counted).
pub fn map_part(part: MapPart, took: Duration) {
    let sum = &MAP[part as usize];
    sum[0].fetch_add(1, Relaxed);
    sum[1].fetch_add(took.as_nanos().min(u128::from(u64::MAX)) as u64, Relaxed);
}

/// A part of a mapping call being timed ([`map_span`]).
pub struct MapSpan(MapPart, Instant);

/// The part `part` of a mapping call begins: timed until what this returns
/// is dropped (parts may be inside one another).
pub fn map_span(part: MapPart) -> MapSpan {
    MapSpan(part, Instant::now())
}

impl Drop for MapSpan {
    fn drop(&mut self) {
        map_part(self.0, self.1.elapsed());
    }
}

/// A part of the title's DirectStorage calls (`Call::DStorage`,
/// `mudskipper-hle` `dstorage`) and of its `ExecuteCommandLists`
/// (`Call::Execute`, `crate::queue`), by call and by what in them took the
/// time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Part {
    /// DirectStorage: a file opened, whole.
    DsOpen,
    /// A request enqueued, whole.
    DsEnqueue,
    /// A status entry enqueued, whole.
    DsStatus,
    /// The queue submitted, whole.
    DsSubmit,
    /// A queue closed, whole (it waits for the reads running).
    DsClose,
    /// Of those: waiting for room in a full queue (our reads to finish).
    DsRoom,
    /// Waiting for the queues' lock (our readers take it to start and end).
    DsLock,
    /// `ExecuteCommandLists`: the recorded lists closed and handed to the
    /// translating threads (`MUD_THIN`).
    ExHandOver,
    /// The submission readied for the line (`MUD_SUBMIT_PREP`'s plan).
    ExPrep,
    /// Put into the line.
    ExPush,
    /// Waiting for room in the line (`MUD_SUBMIT_DEPTH`).
    ExRoom,
    /// What the title's CPU wrote in the twinned graphics heap sent up
    /// (`MUD_PORT_TWIN`, `crate::port::twin::title_submits`).
    ExTwin,
    /// DirectStorage, in the submits (2026-12-13, the fast drive's class D
    /// stutter: the title's thread 6-25 ms a quarter second in our submit,
    /// only 0.6 ms of it waiting for the lock): sorting a batch's reads
    /// costliest first, under the queues' lock.
    DsSort,
    /// Putting a batch's commands in the workers' lists (numbering the reads
    /// and status entries; what its queue held handed over first), under the
    /// queues' lock, its sort apart.
    DsMove,
    /// Waking our readers for the reads added, after the lock.
    DsWake,
}

/// How many [`Part`]s there are.
pub const PARTS: usize = 15;

/// What they are called in the recording, in [`Part`]'s order.
pub const PART_NAMES: [&str; PARTS] = [
    "files opened",
    "requests enqueued",
    "statuses enqueued",
    "submits",
    "queues closed",
    "waiting for room in a full queue",
    "waiting for the queues' lock",
    "lists handed to translation",
    "readied for the line",
    "put into the line",
    "waiting for room in the line",
    "the graphics heap's twin sent up",
    "sorting a batch's reads",
    "putting a batch in the workers' lists",
    "waking our readers",
];

/// Since the start, by [`Part`]: how many, nanoseconds.
static PART: [[AtomicU64; 2]; PARTS] = [const { [const { AtomicU64::new(0) }; 2] }; PARTS];

/// A part of a call took `took`.
pub fn part(which: Part, took: Duration) {
    let sum = &PART[which as usize];
    sum[0].fetch_add(1, Relaxed);
    sum[1].fetch_add(took.as_nanos().min(u128::from(u64::MAX)) as u64, Relaxed);
}

/// A part of a call being timed ([`part_span`]).
pub struct PartSpan(Part, Instant);

/// The part `which` of a call begins: timed until what this returns is
/// dropped (parts may be inside one another).
pub fn part_span(which: Part) -> PartSpan {
    PartSpan(which, Instant::now())
}

impl Drop for PartSpan {
    fn drop(&mut self) {
        part(self.0, self.1.elapsed());
    }
}

/// [`so_far`]'s length: by [`Call`], calls and ns; the faults
/// ([`FAULT_COUNTS`]); by [`MapPart`], how many and ns; by [`Part`], the
/// same.
pub const SO_FAR: usize = 2 * CALLS + FAULT_COUNTS + 2 * MAP_PARTS + 2 * PARTS;

/// How a fault of our guards over title memory was handled (`crate::watch`'s
/// handler, by the order it tries them).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FaultPath {
    /// A page the runtime's table of streamed pages shows was mapped there
    /// (`crate::soft::fault`: the runtime's system calls, then its notices).
    Mapped,
    /// The store was done beside the guard (`crate::titlewrite`).
    Stored,
    /// The guarded block was opened (its claim, `VirtualProtect`).
    Opened,
}

const FAULT_PATHS: usize = 3;

/// What a fault of our guards waited for in our handler ([`fault_wait`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FaultWait {
    /// A block's claim, held by a thread changing its protection.
    Claims,
    /// The guards' lock.
    Guards,
    /// The runtime's notices of a page it mapped at the fault
    /// (`crate::soft::title_memory_soft_mapped`, `title_memory_coming`; the
    /// claims they wait for are in them too).
    Notices,
}

const FAULT_WAITS: usize = 3;

/// The faults' counts in [`so_far`]: the title's code's (count, ns), other
/// code's (count, ns); by [`FaultPath`] (count, ns); other code's on
/// threads of ours (count, ns); those of a millisecond or more (count, ns);
/// by [`FaultWait`], ns.
pub const FAULT_COUNTS: usize = 4 + 2 * FAULT_PATHS + 2 + 2 + FAULT_WAITS;
const F_PATHS: usize = 4;
const F_OURS: usize = F_PATHS + 2 * FAULT_PATHS;
const F_SLOW: usize = F_OURS + 2;
const F_WAITS: usize = F_SLOW + 2;

/// What [`so_far`] gives (and a frame's change of it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Counts(pub(crate) [u64; SO_FAR]);

impl Default for Counts {
    fn default() -> Self {
        Counts([0; SO_FAR])
    }
}

impl Counts {
    /// What came since `before`.
    pub(crate) fn since(&self, before: &Counts) -> Counts {
        Counts(std::array::from_fn(|i| self.0[i].saturating_sub(before.0[i])))
    }
}

/// Since the start, by [`Call`]: calls, nanoseconds.
static IN: [[AtomicU64; 2]; CALLS] = [const { [const { AtomicU64::new(0) }; 2] }; CALLS];

/// Since the start: faults of our guards over title memory taken by the
/// title's code and their nanoseconds in our handler, then the same of
/// other code (ours, the system's); then the rest of [`FAULT_COUNTS`].
static FAULTS: [AtomicU64; FAULT_COUNTS] = [const { AtomicU64::new(0) }; FAULT_COUNTS];

thread_local! {
    /// Whether this thread is inside a counted call: one counted call
    /// made inside another counts once.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
    /// Whether this thread is in our guards' handler ([`in_fault`]), and
    /// what it waited for there so far, by [`FaultWait`] (ns).
    static FAULTING: Cell<bool> = const { Cell::new(false) };
    static WAITED: [Cell<u64>; FAULT_WAITS] = const { [const { Cell::new(0) }; FAULT_WAITS] };
}

/// This thread is in our guards' handler until what this returns is
/// dropped: its waits there are noted ([`fault_wait`]) for [`fault`].
pub(crate) fn in_fault() -> InFault {
    let was = FAULTING.replace(true);
    if !was {
        WAITED.with(|w| w.iter().for_each(|c| c.set(0)));
    }
    InFault(was)
}

/// [`in_fault`]'s mark.
pub(crate) struct InFault(bool);

impl Drop for InFault {
    fn drop(&mut self) {
        FAULTING.set(self.0);
    }
}

/// This thread waited `took` for `what`: noted if it is in our guards'
/// handler ([`in_fault`]).
pub(crate) fn fault_wait(what: FaultWait, took: Duration) {
    if FAULTING.get() {
        WAITED.with(|w| {
            let c = &w[what as usize];
            c.set(c.get().saturating_add(took.as_nanos().min(u128::from(u64::MAX)) as u64));
        });
    }
}

/// [`fault_wait`] of the time until what this returns is dropped (a clock
/// read only in our guards' handler).
pub(crate) fn fault_wait_span(what: FaultWait) -> FaultWaitSpan {
    FaultWaitSpan(FAULTING.get().then(|| (what, Instant::now())))
}

/// [`fault_wait_span`]'s timing.
pub(crate) struct FaultWaitSpan(Option<(FaultWait, Instant)>);

impl Drop for FaultWaitSpan {
    fn drop(&mut self) {
        if let Some((what, since)) = self.0 {
            fault_wait(what, since.elapsed());
        }
    }
}

/// A call being timed ([`span`]).
pub struct Span(Option<(Call, Instant)>);

/// The title called into `call` on this thread: timed until what this
/// returns is dropped (not inside another counted call).
pub fn span(call: Call) -> Span {
    if INSIDE.replace(true) {
        return Span(None);
    }
    // (The busiest thread's waits in the F2 recording, `crate::titlewaits`;
    // 2026-12-14: one load with F2 off.)
    crate::titlewaits::call_began(call);
    Span(Some((call, Instant::now())))
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some((call, since)) = self.0 else { return };
        INSIDE.set(false);
        let took = since.elapsed();
        add(call, took);
        crate::titlewaits::call_ended(call, took);
    }
}

/// Whether this thread is inside a counted call of the title's ([`span`]):
/// the parts of its mapping calls are counted only there, not those our
/// own threads make.
pub fn inside() -> bool {
    INSIDE.get()
}

/// A part of a call (`call`) that took `took`, counted apart.
pub fn add(call: Call, took: Duration) {
    let sum = &IN[call as usize];
    sum[0].fetch_add(1, Relaxed);
    sum[1].fetch_add(took.as_nanos().min(u128::from(u64::MAX)) as u64, Relaxed);
}

/// The title's image: its start and end (0, 0: not known).
static IMAGE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// The title's image's start and its size (0, 0: not known yet), for code
/// of ours that reads its globals (`crate::loading_cap`).
pub(crate) fn image() -> (usize, usize) {
    let (start, end) = (IMAGE[0].load(std::sync::atomic::Ordering::Relaxed), IMAGE[1].load(std::sync::atomic::Ordering::Relaxed));
    (start, end.saturating_sub(start))
}

/// The title's main image is mapped at `base` (by the loader, with its
/// headers): its extent, from them, tells its code from ours in [`fault`].
///
/// # Safety
/// `base` is the start of a mapped PE image.
pub unsafe fn set_image(base: usize) {
    if base == 0 {
        return;
    }
    // SAFETY: the caller's: the DOS header (its signature, and the offset of
    // the PE header at 0x3C), then the PE signature and the optional
    // header's `SizeOfImage` (offset 56 in the PE32+ optional header, which
    // follows the 4-byte signature and the 20-byte file header).
    let size = unsafe {
        if std::ptr::read_unaligned(base as *const u16) != 0x5A4D {
            return;
        }
        let pe = base + std::ptr::read_unaligned((base + 0x3C) as *const u32) as usize;
        if std::ptr::read_unaligned(pe as *const u32) != 0x4550 {
            return;
        }
        std::ptr::read_unaligned((pe + 24 + 56) as *const u32) as usize
    };
    IMAGE[1].store(base.saturating_add(size), Relaxed);
    IMAGE[0].store(base, Relaxed);
}

/// Where the title's main image is mapped ([`set_image`]), once it is: for
/// looks at its globals by image offset (`crate::descriptor::host`'s
/// `MUD_SLOT_CAUSES`, `MUD_DEFAULT_SLOTS`).
pub(crate) fn image_base() -> Option<usize> {
    Some(IMAGE[0].load(Relaxed)).filter(|&base| base != 0)
}

/// Whether the code at `at` is the title's own (its main image).
fn title_code(at: usize) -> bool {
    let (start, end) = (IMAGE[0].load(Relaxed), IMAGE[1].load(Relaxed));
    start != 0 && (start..end).contains(&at)
}

/// A fault of our guards over title memory, at the instruction `rip`, was
/// handled (`path`) since `began` (`crate::watch`): counted as the title's
/// or other, other code's on threads of ours apart (`ours`: named threads
/// of ours, `std::thread`'s, the title's have no such name), with what it
/// waited for in the handler ([`in_fault`]).
pub(crate) fn fault(rip: usize, began: Instant, path: FaultPath, ours: impl FnOnce() -> bool) {
    let ns = began.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    let title = title_code(rip);
    let at = if title { 0 } else { 2 };
    FAULTS[at].fetch_add(1, Relaxed);
    FAULTS[at + 1].fetch_add(ns, Relaxed);
    let p = F_PATHS + 2 * path as usize;
    FAULTS[p].fetch_add(1, Relaxed);
    FAULTS[p + 1].fetch_add(ns, Relaxed);
    // (Inside a submission's refresh: counted there too.)
    crate::refreshcost::fault(ns, path == FaultPath::Mapped);
    if !title && ours() {
        FAULTS[F_OURS].fetch_add(1, Relaxed);
        FAULTS[F_OURS + 1].fetch_add(ns, Relaxed);
    }
    if ns >= 1_000_000 {
        FAULTS[F_SLOW].fetch_add(1, Relaxed);
        FAULTS[F_SLOW + 1].fetch_add(ns, Relaxed);
    }
    if FAULTING.get() {
        WAITED.with(|w| {
            for (k, c) in w.iter().enumerate() {
                FAULTS[F_WAITS + k].fetch_add(c.replace(0), Relaxed);
            }
        });
    }
}

/// What there is so far, for the recording: by [`Call`], calls and
/// nanoseconds; then the faults ([`FAULT_COUNTS`]); then by [`MapPart`],
/// how many and ns; then by [`Part`], the same ([`SO_FAR`]).
pub(crate) fn so_far() -> Counts {
    Counts(std::array::from_fn(|i| {
        if i < 2 * CALLS {
            IN[i / 2][i % 2].load(Relaxed)
        } else if i < 2 * CALLS + FAULT_COUNTS {
            FAULTS[i - 2 * CALLS].load(Relaxed)
        } else if i < 2 * CALLS + FAULT_COUNTS + 2 * MAP_PARTS {
            let j = i - 2 * CALLS - FAULT_COUNTS;
            MAP[j / 2][j % 2].load(Relaxed)
        } else {
            let j = i - 2 * CALLS - FAULT_COUNTS - 2 * MAP_PARTS;
            PART[j / 2][j % 2].load(Relaxed)
        }
    }))
}

/// The [`Part`]s of a family in `d` ([`so_far`]'s) as text, the costliest
/// first: by call (`calls`), then what in them took the time (`inside`);
/// `None` if none was counted.
fn parts_text(d: &[u64; SO_FAR], family: &str, calls: &[Part], inside: &[Part]) -> Option<String> {
    let p = &d[2 * CALLS + FAULT_COUNTS + 2 * MAP_PARTS..];
    let ms = |ns: u64| ns as f64 / 1e6;
    let said = |parts: &[Part]| -> Vec<String> {
        let mut by: Vec<Part> = parts.iter().copied().filter(|&q| p[2 * q as usize] > 0).collect();
        by.sort_by_key(|&q| std::cmp::Reverse(p[2 * q as usize + 1]));
        by.iter().map(|&q| format!("{} {:.1} ms ({})", PART_NAMES[q as usize], ms(p[2 * q as usize + 1]), p[2 * q as usize])).collect()
    };
    let (by_call, in_them) = (said(calls), said(inside));
    if by_call.is_empty() && in_them.is_empty() {
        return None;
    }
    let mut text = format!("of {family}:");
    if !by_call.is_empty() {
        text.push_str(&format!(" {}", by_call.join(", ")));
    }
    if !in_them.is_empty() {
        text.push_str(&format!("{} in them {}", if by_call.is_empty() { "" } else { ";" }, in_them.join(", ")));
    }
    Some(text)
}

/// The mapping calls' parts of `d` ([`so_far`]'s) as text: by call, then
/// the five parts in them that took the most, then the calls left as they
/// were.
fn map_text(d: &[u64; SO_FAR]) -> Option<String> {
    let m = &d[2 * CALLS + FAULT_COUNTS..];
    let ms = |ns: u64| ns as f64 / 1e6;
    let said = |p: MapPart| (m[2 * p as usize], m[2 * p as usize + 1]);
    let calls = [MapPart::Map, MapPart::Scatter, MapPart::PagesAndFrees];
    let counts = [MapPart::Private, MapPart::Same, MapPart::NothingToUnmap];
    let by_call: Vec<String> = calls
        .iter()
        .filter(|&&p| said(p).0 > 0)
        .map(|&p| format!("{} {:.1} ms ({})", MAP_NAMES[p as usize], ms(said(p).1), said(p).0))
        .collect();
    if by_call.is_empty() {
        return None;
    }
    let mut parts: Vec<usize> =
        (0..MAP_PARTS).filter(|&p| !calls.iter().chain(&counts).any(|&c| c as usize == p) && m[2 * p + 1] > 0).collect();
    parts.sort_by_key(|&p| std::cmp::Reverse(m[2 * p + 1]));
    let inside: Vec<String> =
        parts.iter().take(5).map(|&p| format!("{} {:.1} ms ({})", MAP_NAMES[p], ms(m[2 * p + 1]), m[2 * p])).collect();
    let left: Vec<String> =
        counts.iter().filter(|&&p| said(p).0 > 0).map(|&p| format!("{} {}", MAP_NAMES[p as usize], said(p).0)).collect();
    let mut text = format!("of the mappings: {}", by_call.join(", "));
    if !inside.is_empty() {
        text.push_str(&format!("; in them {}", inside.join(", ")));
    }
    if !left.is_empty() {
        text.push_str(&format!("; {}", left.join(", ")));
    }
    Some(text)
}

/// A frame's (or a stretch's) part of [`so_far`] as text: the title's time
/// in our calls, the costliest three families, and the faults; `None` if
/// there is not `least_ms` of either. Its waits for frame events (the flip
/// before each present: the frame's pace) are said apart and do not count
/// toward `least_ms`; so is `MakeResident` on its threads (a part of other
/// calls). With a millisecond or more of mappings, what in them took it.
pub(crate) fn text(d: &[u64; SO_FAR], least_ms: f64) -> Option<String> {
    let ms = |ns: u64| ns as f64 / 1e6;
    // (Of the file reads, ours is a part, not more time; the frame events
    // are the pace; MakeResident is a part of another call.)
    let counted = |c: usize| {
        c != Call::FileReadOurs as usize && c != Call::FrameEvent as usize && c != Call::Resident as usize
    };
    let total: u64 = (0..CALLS).filter(|&c| counted(c)).map(|c| d[2 * c + 1]).sum();
    let faults = &d[2 * CALLS..2 * CALLS + FAULT_COUNTS];
    let resident = Call::Resident as usize;
    if ms(total) < least_ms && ms(faults[1] + faults[3]) < least_ms && ms(d[2 * resident + 1]) < least_ms {
        return None;
    }
    let mut by: Vec<usize> =
        (0..CALLS).filter(|&c| c != Call::FrameEvent as usize && c != resident && d[2 * c + 1] > 0).collect();
    by.sort_by_key(|&c| std::cmp::Reverse(d[2 * c + 1]));
    let costliest: Vec<String> =
        by.iter().take(3).map(|&c| format!("{} {:.1} ms ({})", NAMES[c], ms(d[2 * c + 1]), d[2 * c])).collect();
    let mut said = format!("the title in our calls {:.1} ms", ms(total));
    if !costliest.is_empty() {
        said.push_str(&format!(": {}", costliest.join(", ")));
    }
    let event = Call::FrameEvent as usize;
    if d[2 * event + 1] > 0 {
        said.push_str(&format!("; waiting for frame events {:.1} ms ({})", ms(d[2 * event + 1]), d[2 * event]));
    }
    if d[2 * resident + 1] > 0 {
        said.push_str(&format!("; {} {:.1} ms ({})", NAMES[resident], ms(d[2 * resident + 1]), d[2 * resident]));
    }
    let map = Call::MemoryMap as usize;
    if ms(d[2 * map + 1]) >= 1.0
        && let Some(parts) = map_text(d)
    {
        said.push_str(&format!("; {parts}"));
    }
    // (DirectStorage's and ExecuteCommandLists' parts, from a millisecond.)
    use Part::*;
    let storage = Call::DStorage as usize;
    if ms(d[2 * storage + 1]) >= 1.0
        && let Some(parts) = parts_text(d, "DirectStorage", &[DsOpen, DsEnqueue, DsStatus, DsSubmit, DsClose], &[DsRoom, DsLock, DsSort, DsMove, DsWake])
    {
        said.push_str(&format!("; {parts}"));
    }
    let execute = Call::Execute as usize;
    if ms(d[2 * execute + 1]) >= 1.0
        && let Some(parts) = parts_text(d, "ExecuteCommandLists", &[], &[ExTwin, ExHandOver, ExPrep, ExPush, ExRoom])
    {
        said.push_str(&format!("; {parts}"));
    }
    if faults[0] + faults[2] > 0 {
        said.push_str(&format!(
            "; faults of our guards: the title's {} ({:.1} ms), others {} ({:.1} ms)",
            faults[0],
            ms(faults[1]),
            faults[2],
            ms(faults[3])
        ));
        if ms(faults[1] + faults[3]) >= 1.0 {
            said.push_str(&fault_detail(faults));
        }
    }
    Some(said)
}

/// The faults' detail ([`FAULT_COUNTS`] of a change of [`so_far`]): other
/// code's on threads of ours, those of a millisecond or more, by
/// [`FaultPath`], and what they waited for ([`FaultWait`]).
fn fault_detail(f: &[u64]) -> String {
    let ms = |ns: u64| ns as f64 / 1e6;
    let paths: Vec<String> = [("mapped", FaultPath::Mapped), ("stored", FaultPath::Stored), ("opened", FaultPath::Opened)]
        .iter()
        .map(|&(name, path)| {
            let at = F_PATHS + 2 * path as usize;
            match f[at] {
                0 => format!("{name} 0"),
                n => format!("{name} {n} ({:.1} ms)", ms(f[at + 1])),
            }
        })
        .collect();
    let waited = |what: FaultWait| ms(f[F_WAITS + what as usize]);
    format!(
        ", of them on threads of ours {} ({:.1} ms); {} of 1 ms or more ({:.1} ms); by how: {}; in them waiting for blocks' claims {:.1} ms, \
         the guards' lock {:.1} ms, the runtime's notices of a page it mapped {:.1} ms",
        f[F_OURS],
        ms(f[F_OURS + 1]),
        f[F_SLOW],
        ms(f[F_SLOW + 1]),
        paths.join(", "),
        waited(FaultWait::Claims),
        waited(FaultWait::Guards),
        waited(FaultWait::Notices),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call inside another counts once; the text names the costliest three
    /// and the faults, and nothing below its floor.
    #[test]
    fn the_titles_calls_are_counted_once_and_said() {
        let before = so_far().0;
        {
            let _outer = span(Call::FileRead);
            let _inner = span(Call::FileOpen);
        }
        let after = so_far().0;
        assert_eq!(after[2 * Call::FileRead as usize] - before[2 * Call::FileRead as usize], 1);
        assert_eq!(after[2 * Call::FileOpen as usize] - before[2 * Call::FileOpen as usize], 0);

        let mut d = [0u64; SO_FAR];
        (d[0], d[1]) = (12, 8_000_000);
        (d[2], d[3]) = (12, 3_000_000);
        (d[6], d[7]) = (30, 2_000_000);
        (d[8], d[9]) = (5, 1_000_000);
        (d[14], d[15]) = (40, 500_000);
        (d[20], d[21]) = (2, 9_000_000);
        (d[2 * CALLS], d[2 * CALLS + 1]) = (1_100, 400_000);
        (d[2 * CALLS + 2], d[2 * CALLS + 3]) = (103, 500_000);
        assert_eq!(
            text(&d, 1.0).as_deref(),
            Some(
                "the title in our calls 11.5 ms: file reads 8.0 ms (12), of them ours before the system's 3.0 ms (12), \
                 DirectStorage 2.0 ms (30); waiting for frame events 9.0 ms (2); faults of our guards: the title's 1100 \
                 (0.4 ms), others 103 (0.5 ms)"
            )
        );
        assert_eq!(text(&[0; SO_FAR], 1.0), None);
        // The frame's pace alone says nothing.
        let mut pace = [0u64; SO_FAR];
        (pace[20], pace[21]) = (1, 12_000_000);
        assert_eq!(text(&pace, 2.0), None);
    }

    /// The mapping calls: by call, the parts in them that took the most, and
    /// those left as they were; MakeResident on the title's threads apart.
    #[test]
    fn the_mappings_say_what_in_them_took_the_time() {
        let mut d = [0u64; SO_FAR];
        let map = Call::MemoryMap as usize;
        (d[2 * map], d[2 * map + 1]) = (50_494, 295_300_000);
        let resident = Call::Resident as usize;
        (d[2 * resident], d[2 * resident + 1]) = (16, 446_600_000);
        let base = 2 * CALLS + FAULT_COUNTS;
        let mut part = |p: MapPart, n: u64, ns: u64| (d[base + 2 * p as usize], d[base + 2 * p as usize + 1]) = (n, ns);
        part(MapPart::Map, 50_000, 290_000_000);
        part(MapPart::PagesAndFrees, 494, 5_300_000);
        part(MapPart::Readers, 20_000, 200_000_000);
        part(MapPart::Lock, 50_000, 40_000_000);
        part(MapPart::HostUnmap, 3_000, 20_000_000);
        part(MapPart::Notices, 3_000, 10_000_000);
        part(MapPart::Same, 30_000, 0);
        assert_eq!(
            text(&d, 1.0).as_deref(),
            Some(
                "the title in our calls 295.3 ms: physical pages and mappings 295.3 ms (50494); MakeResident on its own \
                 threads 446.6 ms (16); of the mappings: XMemMapPhysicalPages 290.0 ms (50000), pages allocated and freed \
                 5.3 ms (494); in them waiting for our reads in place 200.0 ms (20000), waiting for the mapping lock 40.0 ms \
                 (50000), the system's unmaps 20.0 ms (3000), our notices 10.0 ms (3000); the same pages left 30000"
            )
        );
    }

    /// DirectStorage's parts by call and what in them took the time; those
    /// of ExecuteCommandLists.
    #[test]
    fn directstorage_and_execute_say_their_parts() {
        let mut d = [0u64; SO_FAR];
        let storage = Call::DStorage as usize;
        (d[2 * storage], d[2 * storage + 1]) = (103, 955_700_000);
        let execute = Call::Execute as usize;
        (d[2 * execute], d[2 * execute + 1]) = (38, 17_700_000);
        let base = 2 * CALLS + FAULT_COUNTS + 2 * MAP_PARTS;
        let mut part = |p: Part, n: u64, ns: u64| (d[base + 2 * p as usize], d[base + 2 * p as usize + 1]) = (n, ns);
        part(Part::DsEnqueue, 90, 950_000_000);
        part(Part::DsStatus, 12, 5_000_000);
        part(Part::DsSubmit, 1, 700_000);
        part(Part::DsRoom, 3, 940_000_000);
        part(Part::DsLock, 103, 2_000_000);
        part(Part::ExHandOver, 38, 3_000_000);
        part(Part::ExPush, 38, 1_000_000);
        let text = text(&d, 1.0).unwrap();
        assert!(
            text.contains(
                "; of DirectStorage: requests enqueued 950.0 ms (90), statuses enqueued 5.0 ms (12), submits 0.7 ms (1); \
                 in them waiting for room in a full queue 940.0 ms (3), waiting for the queues' lock 2.0 ms (103)"
            ),
            "{text}"
        );
        assert!(
            text.contains("; of ExecuteCommandLists: in them lists handed to translation 3.0 ms (38), put into the line 1.0 ms (38)"),
            "{text}"
        );
    }

    /// The submit's parts (2026-12-13): its sort, its move into the
    /// workers' lists and its wake are said in them, the costliest first.
    #[test]
    fn directstorage_submits_say_their_sort_move_and_wake() {
        let mut d = [0u64; SO_FAR];
        let storage = Call::DStorage as usize;
        (d[2 * storage], d[2 * storage + 1]) = (22, 17_000_000);
        let base = 2 * CALLS + FAULT_COUNTS + 2 * MAP_PARTS;
        let mut part = |p: Part, n: u64, ns: u64| (d[base + 2 * p as usize], d[base + 2 * p as usize + 1]) = (n, ns);
        part(Part::DsSubmit, 2, 16_000_000);
        part(Part::DsLock, 22, 600_000);
        part(Part::DsSort, 2, 200_000);
        part(Part::DsMove, 2, 1_100_000);
        part(Part::DsWake, 2, 14_000_000);
        let text = text(&d, 1.0).unwrap();
        assert!(
            text.contains(
                "; in them waking our readers 14.0 ms (2), putting a batch in the workers' lists 1.1 ms (2), \
                 waiting for the queues' lock 0.6 ms (22), sorting a batch's reads 0.2 ms (2)"
            ),
            "{text}"
        );
    }

    #[test]
    fn code_outside_the_image_is_not_the_titles() {
        assert!(!title_code(0x1000));
    }

    /// A fault is counted by how it was handled, by thread and by length,
    /// with what it waited for in the handler (and nothing waited outside
    /// it); from a millisecond of faults the text says all of it.
    #[test]
    fn faults_say_how_they_were_handled_and_what_they_waited_for() {
        let before = so_far();
        {
            let _in = in_fault();
            fault_wait(FaultWait::Claims, Duration::from_millis(2));
            drop(fault_wait_span(FaultWait::Notices));
            WAITED.with(|w| assert_eq!(w[FaultWait::Claims as usize].get(), 2_000_000));
            fault(0x10, Instant::now() - Duration::from_millis(3), FaultPath::Mapped, || true);
            // Taken by the fault.
            WAITED.with(|w| assert!(w.iter().all(|c| c.get() == 0)));
        }
        fault_wait(FaultWait::Guards, Duration::from_millis(5));
        WAITED.with(|w| assert_eq!(w[FaultWait::Guards as usize].get(), 0));
        // (Other tests' faults may come in between: at least this one.)
        let d = so_far().since(&before).0;
        let f = &d[2 * CALLS..2 * CALLS + FAULT_COUNTS];
        assert!(f[2] >= 1 && f[F_PATHS + 2 * FaultPath::Mapped as usize] >= 1 && f[F_OURS] >= 1 && f[F_SLOW] >= 1);
        assert!(f[F_WAITS + FaultWait::Claims as usize] >= 2_000_000);

        let mut d = [0u64; SO_FAR];
        let f = 2 * CALLS;
        (d[f], d[f + 1], d[f + 2], d[f + 3]) = (8, 100_000, 11, 88_500_000);
        let path = |p: FaultPath| f + F_PATHS + 2 * p as usize;
        (d[path(FaultPath::Mapped)], d[path(FaultPath::Mapped) + 1]) = (11, 88_400_000);
        (d[path(FaultPath::Opened)], d[path(FaultPath::Opened) + 1]) = (8, 200_000);
        (d[f + F_OURS], d[f + F_OURS + 1]) = (11, 88_400_000);
        (d[f + F_SLOW], d[f + F_SLOW + 1]) = (10, 88_000_000);
        d[f + F_WAITS + FaultWait::Claims as usize] = 80_100_000;
        d[f + F_WAITS + FaultWait::Notices as usize] = 2_000_000;
        assert_eq!(
            text(&d, 1.0).as_deref(),
            Some(
                "the title in our calls 0.0 ms; faults of our guards: the title's 8 (0.1 ms), others 11 (88.5 ms), of them on threads of \
                 ours 11 (88.4 ms); 10 of 1 ms or more (88.0 ms); by how: mapped 11 (88.4 ms), stored 0, opened 8 (0.2 ms); in them waiting \
                 for blocks' claims 80.1 ms, the guards' lock 0.0 ms, the runtime's notices of a page it mapped 2.0 ms"
            )
        );
    }
}
