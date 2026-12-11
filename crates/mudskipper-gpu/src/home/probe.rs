//! The read probe (`MUD_HOME_READPROBE=1`, with `MUD_HOME_GPU`; off by
//! default): whether the title's CPU reads the buffers `MUD_HOME_GPU`
//! claims, whose title memory never gets what shaders wrote there.
//!
//! The 4 KiB pages wholly inside a claimed buffer are made no-access a tick
//! after the claim (a frame-rate line, about a second). A fault on one is
//! taken by a handler of ours ahead of the others: the page gets its
//! protection back and the access is made again; what faulted is noted (the
//! address, read or write, the code's address, the thread). A page opened so
//! is made no-access again two ticks later. Each tick the notes are looked
//! at: whose code it was (our executable's, the title's images', or other
//! code: system libraries, on the title's threads or ours, told by the
//! thread's name), which claimed buffer, and the first ones are said in the
//! log with their details. Every ten seconds a line of totals, by buffer and
//! by code (`HOME readprobe`, the log and the recording).
//!
//! Writes of the kernel's into title memory (storage reads, our copies the
//! kernel makes, `crate::watch::writing`, `crate::watch::kernel_writing`)
//! open the pages first, and nothing is made no-access again where one was
//! asked for in the last three ticks: a kernel write to a no-access page
//! fails, it does not fault. Our own reads of title memory go through
//! `crate::safecopy` (needed: without it the probe stays off), whose faults
//! are taken here as any.
//!
//! With `MUD_HOME_GPU_EXEMPT_READ=1` a buffer the title's code is caught
//! reading (here, or by a read lock: [`super::read_locked`]) stops being
//! claimed: its copy lands what shaders write again from its next declared
//! write, and buffers made with the same bind flags, mem_flags and size are
//! not claimed for the rest of the run ([`super::exempted`]).
//!
//! shortcut: a buffer smaller than a page, or the parts of pages it shares
//! with others, is not probed (the others' accesses would fault too).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// The kernel's page.
const PAGE: usize = 4096;
/// A page opened is made no-access again this many ticks later; nothing is
/// made no-access within this many ticks of a kernel write asked for there
/// ([`BUSY_TICKS`]).
const REARM_TICKS: u64 = 2;
const BUSY_TICKS: u64 = 3;
/// At most so many runs of pages are made no-access in a tick (the first
/// ticks after a load hold thousands of new claims).
const ARM_RUNS_MOST: usize = 4096;
/// At most so many faults are kept between two ticks.
const EVENTS_MOST: usize = 1 << 16;
/// So many faults are said one by one, in all: by others' code, by ours.
const SAID_MOST: [u64; 2] = [96, 16];

/// `MUD_HOME_READPROBE=1`, with `MUD_HOME_GPU` (given or named by `MUD_AB`)
/// and `crate::safecopy` on.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("MUD_HOME_READPROBE").is_ok_and(|v| v.trim() == "1");
        let on = asked && super::gpu_wanted() && crate::safecopy::on();
        if asked {
            tracing::info!(
                on,
                "home read probe (MUD_HOME_READPROBE=1): the pages of buffers MUD_HOME_GPU claims made no-access, every \
                 access noted (needs MUD_HOME_GPU and MUD_SAFE_COPY)"
            );
        }
        on
    })
}

/// `MUD_HOME_GPU_EXEMPT_READ=1`: buffers the title reads stay unclaimed.
pub(crate) fn exempt_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default since 2026-12-09 with MUD_HOME_GPU=2 (`=0` off): a
    // buffer the title takes a read lock on goes back to being landed.
    *ON.get_or_init(|| std::env::var("MUD_HOME_GPU_EXEMPT_READ").map_or(true, |v| v.trim() != "0"))
}

/// The pages and what is to be done with them.
#[derive(Default)]
struct State {
    /// Pages made no-access, and the protection each had.
    armed: HashMap<usize, u32>,
    /// Runs of pages `[first, last)` to make no-access: claims made since.
    queued: Vec<(usize, usize)>,
    /// Pages opened by a fault, and the tick it was in.
    opened: HashMap<usize, u64>,
    /// Runs of pages a kernel write was asked for in, and the tick.
    busy: Vec<(usize, usize, u64)>,
    tick: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Whether any page is no-access or to be (the hot paths' way out).
static ANY: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A fault taken: the address, the code's, the thread, read (0), write (1)
/// or another access (8: running it).
#[derive(Clone, Copy)]
struct Fault {
    at: usize,
    rip: usize,
    thread: u32,
    kind: usize,
}

static EVENTS: Mutex<Vec<Fault>> = Mutex::new(Vec::new());
/// Since the last line: faults dropped for room, pages opened for kernel
/// writes, pages made no-access again, read locks the title took on
/// claimed buffers.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const DROPPED: usize = 0;
const KERNEL_OPENED: usize = 1;
const REARMED: usize = 2;
const READ_LOCKS: usize = 3;

/// Claimed buffers whose pages were queued, and those too small for a
/// whole page, since the start.
static CLAIMS_SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A claim of `[start, end)` was made: its whole pages are made no-access at
/// the next tick.
pub(crate) fn queue(start: usize, end: usize) {
    if !on() {
        return;
    }
    let (first, last) = (start.div_ceil(PAGE), end / PAGE);
    if first >= last {
        CLAIMS_SEEN[1].fetch_add(1, Relaxed);
        return;
    }
    CLAIMS_SEEN[0].fetch_add(1, Relaxed);
    state().get_or_insert_with(State::default).queued.push((first, last));
    ANY.store(true, Relaxed);
    install();
}

/// The claim of `[start, end)` ended (a release, a creation over it, an
/// exemption): its pages get their protection back, before the title's
/// allocator has the memory again.
pub(crate) fn forget(start: usize, end: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    let (first, last) = (start.div_ceil(PAGE), end / PAGE);
    if first >= last {
        return;
    }
    let mut guard = state();
    let Some(state) = guard.as_mut() else { return };
    state.queued.retain(|&(a, b)| b <= first || a >= last);
    for page in first..last {
        state.opened.remove(&page);
        if let Some(protect) = state.armed.remove(&page) {
            give_back(page, protect);
        }
    }
}

/// The kernel (or a copy of ours it makes) is to write `[at, at + len)` of
/// title memory (`crate::watch::writing`, `crate::watch::kernel_writing`):
/// pages there are opened, and none is made no-access for a while.
pub(crate) fn opening(at: usize, len: usize) {
    if !ANY.load(Relaxed) || len == 0 {
        return;
    }
    let (first, last) = (at / PAGE, at.saturating_add(len).div_ceil(PAGE));
    let mut guard = state();
    let Some(state) = guard.as_mut() else { return };
    let tick = state.tick;
    state.busy.push((first, last, tick));
    if state.armed.is_empty() {
        return;
    }
    let pages: Vec<usize> = if last - first <= state.armed.len() {
        (first..last).filter(|p| state.armed.contains_key(p)).collect()
    } else {
        state.armed.keys().copied().filter(|p| (first..last).contains(p)).collect()
    };
    for page in pages {
        if let Some(protect) = state.armed.remove(&page) {
            give_back(page, protect);
            state.opened.insert(page, tick);
            COUNTS[KERNEL_OPENED].fetch_add(1, Relaxed);
        }
    }
}

/// The title took a read lock on a claimed buffer (counted on the line).
pub(crate) fn read_locked() {
    COUNTS[READ_LOCKS].fetch_add(1, Relaxed);
}

/// `page`'s protection back.
fn give_back(page: usize, protect: u32) {
    let mut old = 0;
    // SAFETY: a page of title memory we made no-access ourselves.
    unsafe { windows_sys::Win32::System::Memory::VirtualProtect((page * PAGE) as *const _, PAGE, protect, &mut old) };
}

/// Makes the pages of `[first, last)` that are committed and plainly
/// read-write no-access (the rest is left as it is: another protection is
/// someone else's), a call for each stretch of like pages.
fn arm_run(state: &mut State, first: usize, last: usize) {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect, VirtualQuery,
    };
    let mut at = first;
    while at < last {
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of its size.
        if unsafe { VirtualQuery((at * PAGE) as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            return;
        }
        let end = ((info.BaseAddress as usize + info.RegionSize) / PAGE).clamp(at + 1, last);
        if info.State == MEM_COMMIT && info.Protect == PAGE_READWRITE {
            let mut old = 0;
            // SAFETY: committed read-write pages of a buffer the title
            // created and still has (claimed); its release forgets them
            // first ([`forget`]).
            if unsafe { VirtualProtect((at * PAGE) as *const _, (end - at) * PAGE, PAGE_NOACCESS, &mut old) } != 0 {
                for page in at..end {
                    state.armed.insert(page, PAGE_READWRITE);
                }
            }
        }
        at = end;
    }
}

/// Registers the fault handler, once, ahead of those registered before it
/// (the guards', the alias pool's, the write-combined heap's).
fn install() {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler only looks at pages of ours and their protections.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(fault));
    });
}

/// The handler: a fault on a page made no-access here opens it, is noted,
/// and the access is made again.
unsafe extern "system" fn fault(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH};
    if !ANY.load(Relaxed) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the system passes the exception being dispatched.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let (kind, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
    let page = at / PAGE;
    let opened_here = {
        let mut guard = state();
        let Some(state) = guard.as_mut() else {
            return EXCEPTION_CONTINUE_SEARCH;
        };
        match state.armed.remove(&page) {
            Some(protect) => {
                let mut old = 0;
                // SAFETY: a page we made no-access, given its protection back.
                let back = unsafe {
                    windows_sys::Win32::System::Memory::VirtualProtect((page * PAGE) as *const _, PAGE, protect, &mut old)
                } != 0;
                if !back {
                    return EXCEPTION_CONTINUE_SEARCH;
                }
                let tick = state.tick;
                state.opened.insert(page, tick);
                true
            }
            // Opened by another thread a moment ago: made again.
            None if state.opened.contains_key(&page) => false,
            None => return EXCEPTION_CONTINUE_SEARCH,
        }
    };
    if opened_here {
        // SAFETY: a plain query.
        let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
        if events.len() < EVENTS_MOST {
            events.push(Fault { at, rip: r.ExceptionAddress as usize, thread, kind });
        } else {
            COUNTS[DROPPED].fetch_add(1, Relaxed);
        }
    }
    EXCEPTION_CONTINUE_EXECUTION
}

// ----- What a fault was -----

/// Whose code faulted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Who {
    /// The title's images.
    Title,
    /// Other code (a system library) on a thread not ours.
    OtherOnTitle,
    /// Other code on a thread of ours.
    OtherOnOurs,
    /// Our executable.
    Ours,
}

const WHO_NAMES: [&str; 4] =
    ["the title's code", "other code on the title's threads", "other code on our threads", "our code"];

impl Who {
    /// The title's own access (what the exemption and the line's first
    /// totals are about).
    fn titles(self) -> bool {
        matches!(self, Who::Title | Who::OtherOnTitle)
    }
}

/// Our executable's addresses.
fn our_image() -> (usize, usize) {
    static OURS: OnceLock<(usize, usize)> = OnceLock::new();
    *OURS.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut info = MODULEINFO { lpBaseOfDll: std::ptr::null_mut(), SizeOfImage: 0, EntryPoint: std::ptr::null_mut() };
        // SAFETY: our own module, and room for its answer.
        let ok = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            GetModuleInformation(GetCurrentProcess(), module, &mut info, size_of::<MODULEINFO>() as u32)
        } != 0;
        if ok { (info.lpBaseOfDll as usize, info.lpBaseOfDll as usize + info.SizeOfImage as usize) } else { (0, 0) }
    })
}

/// The file name of the image `address` is in, and where in it.
fn place(address: usize) -> Option<(String, usize)> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW, GetModuleHandleExW,
    };
    const FLAGS: u32 = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let mut module = std::ptr::null_mut();
    let mut name = [0u16; 1024];
    // SAFETY: an address, and room for the answers.
    let n = unsafe {
        if GetModuleHandleExW(FLAGS, address as *const u16, &mut module) == 0 {
            return None;
        }
        GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32)
    } as usize;
    let path = String::from_utf16_lossy(&name[..n]);
    let file = path.rsplit(['\\', '/']).next()?.to_owned();
    (!file.is_empty()).then(|| (file, address - module as usize))
}

/// Whether an image of that file name is one of the title's (the loader
/// keeps them as `mudskipper-image-<hash>.dll`).
fn title_image(file: &str) -> bool {
    file.to_ascii_lowercase().starts_with("mudskipper-image-")
}

/// A thread's name, if it has one.
fn thread_name(thread: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::System::Threading::{GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened here and closed; the name is the system's,
    // freed as asked.
    unsafe {
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread);
        if handle.is_null() {
            return None;
        }
        let mut name = std::ptr::null_mut();
        let mut text = None;
        if GetThreadDescription(handle, &mut name) >= 0 && !name.is_null() {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            text = Some(String::from_utf16_lossy(std::slice::from_raw_parts(name, len)));
            LocalFree(name.cast());
        }
        CloseHandle(handle);
        text.filter(|t| !t.is_empty())
    }
}

/// Whether a thread is ours: named by us (`mudskipper-…`, and the names
/// Rust's threads of ours are given).
fn our_thread(name: Option<&str>) -> bool {
    name.is_some_and(|n| n.starts_with("mudskipper") || n.starts_with("tokio") || n == "main")
}

/// What is known of the code and threads seen, kept for the run.
#[derive(Default)]
struct Known {
    /// Code address: its image's file name and the offset there.
    sites: HashMap<usize, Option<(String, usize)>>,
    /// Thread: its name.
    threads: HashMap<u32, Option<String>>,
}

impl Known {
    fn site(&mut self, rip: usize) -> Option<(String, usize)> {
        self.sites.entry(rip).or_insert_with(|| place(rip)).clone()
    }

    fn thread(&mut self, thread: u32) -> Option<String> {
        self.threads.entry(thread).or_insert_with(|| thread_name(thread)).clone()
    }

    fn who(&mut self, f: &Fault) -> Who {
        let (lo, hi) = our_image();
        if (lo..hi).contains(&f.rip) {
            return Who::Ours;
        }
        if self.site(f.rip).is_some_and(|(file, _)| title_image(&file)) {
            return Who::Title;
        }
        if our_thread(self.thread(f.thread).as_deref()) { Who::OtherOnOurs } else { Who::OtherOnTitle }
    }

    fn site_text(&mut self, rip: usize) -> String {
        match self.site(rip) {
            Some((file, offset)) => format!("{file}+{offset:#x}"),
            None => format!("{rip:#x}"),
        }
    }
}

/// The totals since the last line: by whose code and access (read, write,
/// other); by claimed buffer (start: its claim then, title reads, title
/// writes, our reads, our writes); by code (rip: whose, reads, writes).
#[derive(Default)]
struct Totals {
    by_who: [[u64; 3]; 4],
    by_buffer: HashMap<usize, (Option<(usize, u16, u16)>, [u64; 4])>,
    by_site: HashMap<usize, (Who, [u64; 2])>,
}

struct Looked {
    known: Known,
    totals: Totals,
    /// Faults said one by one so far: others', ours.
    said: [u64; 2],
    /// Buffers left unclaimed as read by the title, so far.
    exempted: u64,
}

static LOOKED: Mutex<Option<Looked>> = Mutex::new(None);

/// Each tick (a frame-rate line): the faults noted since are looked at,
/// claims the title reads end (with `MUD_HOME_GPU_EXEMPT_READ=1`), and pages
/// are made no-access (claims made since, pages opened two ticks ago).
pub(crate) fn tick() {
    if !ANY.load(Relaxed) {
        return;
    }
    let faults = std::mem::take(&mut *EVENTS.lock().unwrap_or_else(|e| e.into_inner()));
    let mut exempt: Vec<usize> = Vec::new();
    {
        let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        let looked = looked.get_or_insert_with(|| Looked { known: Known::default(), totals: Totals::default(), said: [0; 2], exempted: 0 });
        for f in &faults {
            let who = looked.known.who(f);
            let access = match f.kind {
                0 => 0,
                1 => 1,
                _ => 2,
            };
            looked.totals.by_who[who as usize][access] += 1;
            let claim = super::claim_holding(f.at);
            let key = claim.map_or(f.at / PAGE * PAGE, |c| c.0);
            let entry = looked.totals.by_buffer.entry(key).or_insert((claim.map(|c| (c.1, c.2, c.3)), [0; 4]));
            let slot = match (who.titles(), access) {
                (true, 0) => 0,
                (true, _) => 1,
                (false, 0) => 2,
                (false, _) => 3,
            };
            entry.1[slot] += 1;
            let site = looked.totals.by_site.entry(f.rip).or_insert((who, [0; 2]));
            site.1[usize::from(access != 0)] += 1;
            if who.titles() && access == 0 && exempt_on() && let Some(c) = claim {
                exempt.push(c.0);
            }
            // The first ones in words.
            let which = usize::from(who == Who::Ours);
            if looked.said[which] < SAID_MOST[which] {
                looked.said[which] += 1;
                let site = looked.known.site_text(f.rip);
                let thread = looked.known.thread(f.thread).unwrap_or_else(|| "unnamed".into());
                let buffer = match claim {
                    Some((start, end, bind, flags)) => {
                        format!("{:#x} into the claimed buffer {start:#x}+{:#x} (bind {bind:#x} flags {flags:#x})", f.at - start, end - start)
                    }
                    None => "in no claim now".into(),
                };
                tracing::info!(
                    "HOME readprobe: {} {} {:#x}, {buffer}; code {site}, thread {} ({thread})",
                    WHO_NAMES[who as usize],
                    ["read", "wrote", "ran"][access],
                    f.at,
                    f.thread,
                );
            }
        }
        looked.exempted += exempt.len() as u64;
    }
    exempt.sort_unstable();
    exempt.dedup();
    for start in exempt {
        super::exempt(start);
    }
    arm_due();
}

/// Makes the pages due no-access: claims made since the last tick, and
/// pages opened [`REARM_TICKS`] ago, where no kernel write was asked for
/// lately.
fn arm_due() {
    let mut guard = state();
    let Some(state) = guard.as_mut() else { return };
    state.tick += 1;
    let tick = state.tick;
    state.busy.retain(|&(_, _, t)| t + BUSY_TICKS > tick);
    let busy = |state: &State, first: usize, last: usize| state.busy.iter().any(|&(a, b, _)| a < last && b > first);
    let mut runs: Vec<(usize, usize)> = std::mem::take(&mut state.queued);
    let due: Vec<usize> = state.opened.iter().filter(|&(_, &t)| t + REARM_TICKS <= tick).map(|(&p, _)| p).collect();
    for page in due {
        state.opened.remove(&page);
        runs.push((page, page + 1));
        COUNTS[REARMED].fetch_add(1, Relaxed);
    }
    let mut left = Vec::new();
    let mut made = 0;
    for (first, last) in runs {
        if made >= ARM_RUNS_MOST || busy(state, first, last) {
            left.push((first, last));
            continue;
        }
        // (Pages armed already, by a claim made over them again, are left.)
        let mut at = first;
        while at < last {
            if state.armed.contains_key(&at) {
                at += 1;
                continue;
            }
            let end = (at..last).find(|p| state.armed.contains_key(p)).unwrap_or(last);
            arm_run(state, at, end);
            made += 1;
            at = end;
        }
    }
    state.queued.extend(left);
}

/// The line, every ten seconds: totals since the last one.
pub(crate) fn line() -> String {
    let totals = {
        let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        looked.as_mut().map(|l| std::mem::take(&mut l.totals)).unwrap_or_default()
    };
    let (sites, exempted) = {
        let mut looked = LOOKED.lock().unwrap_or_else(|e| e.into_inner());
        match looked.as_mut() {
            Some(l) => {
                let mut sites: Vec<(usize, Who, [u64; 2])> = totals.by_site.iter().map(|(&rip, &(who, n))| (rip, who, n)).collect();
                sites.sort_by(|a, b| (b.2[0], b.2[1]).cmp(&(a.2[0], a.2[1])).then(a.0.cmp(&b.0)));
                let named: Vec<String> = sites
                    .iter()
                    .take(10)
                    .map(|&(rip, who, n)| format!("{} ({}) {} reads {} writes", l.known.site_text(rip), WHO_NAMES[who as usize], n[0], n[1]))
                    .collect();
                (named, l.exempted)
            }
            None => (Vec::new(), 0),
        }
    };
    let (armed, queued, opened) =
        state().as_ref().map_or((0, 0, 0), |s| (s.armed.len(), s.queued.iter().map(|r| r.1 - r.0).sum::<usize>(), s.opened.len()));
    let c: [u64; 4] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let mut buffers: Vec<(usize, Option<(usize, u16, u16)>, [u64; 4])> =
        totals.by_buffer.iter().map(|(&start, &(claim, n))| (start, claim, n)).collect();
    buffers.sort_by(|a, b| (b.2[0], b.2[1], b.2[2]).cmp(&(a.2[0], a.2[1], a.2[2])).then(a.0.cmp(&b.0)));
    let named_buffers: Vec<String> = buffers
        .iter()
        .take(10)
        .map(|&(start, claim, n)| {
            let what = claim.map_or_else(
                || "no claim".to_owned(),
                |(end, bind, flags)| format!("+{:#x} bind {bind:#x} flags {flags:#x}", end - start),
            );
            format!("{start:#x}{what}: the title's reads {} writes {}, ours {} and {}", n[0], n[1], n[2], n[3])
        })
        .collect();
    let w = &totals.by_who;
    format!(
        "HOME readprobe (MUD_HOME_READPROBE{}): pages no-access now {armed} ({:.1} MB), {queued} waiting, {opened} opened; \
         claimed buffers probed {} (holding no whole page, not probed: {}); since the last line, faults by the title's code: \
         {} reads, {} writes; by other code on the title's threads: {} reads, {} writes; by other code on our threads: {} \
         reads, {} writes; by ours: {} reads, {} writes; pages opened for kernel writes {}, made no-access again {}, faults \
         not kept for room {}; read locks the title took on claimed buffers {}. The buffers (most read by the title first): \
         {}. The code: {}. Left unclaimed as read by the title so far: {exempted}{}",
        if exempt_on() { ", MUD_HOME_GPU_EXEMPT_READ=1" } else { "" },
        (armed * PAGE) as f64 / (1 << 20) as f64,
        CLAIMS_SEEN[0].load(Relaxed),
        CLAIMS_SEEN[1].load(Relaxed),
        w[Who::Title as usize][0],
        w[Who::Title as usize][1],
        w[Who::OtherOnTitle as usize][0],
        w[Who::OtherOnTitle as usize][1],
        w[Who::OtherOnOurs as usize][0],
        w[Who::OtherOnOurs as usize][1],
        w[Who::Ours as usize][0],
        w[Who::Ours as usize][1],
        c[KERNEL_OPENED],
        c[REARMED],
        c[DROPPED],
        c[READ_LOCKS],
        if named_buffers.is_empty() { "none".to_owned() } else { named_buffers.join("; ") },
        if sites.is_empty() { "none".to_owned() } else { sites.join("; ") },
        super::exempt_text(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_and_images_are_told_apart() {
        assert!(title_image("mudskipper-image-b99f876b74d4a77f.dll"));
        assert!(title_image("MUDSKIPPER-IMAGE-0123.DLL"));
        assert!(!title_image("mudskipper.exe"));
        assert!(!title_image("ntdll.dll"));
        assert!(our_thread(Some("mudskipper-land-2")));
        assert!(!our_thread(Some("RenderThread")));
        assert!(!our_thread(None));
        // Our own code is in our image.
        let (lo, hi) = our_image();
        let here = threads_and_images_are_told_apart as fn() as usize;
        assert!(lo < hi && (lo..hi).contains(&here), "{lo:#x}..{hi:#x} {here:#x}");
    }

    /// A page made no-access here faults into the handler, opens, and the
    /// read is made again and noted; the tick makes it no-access again two
    /// ticks later; forgetting it gives it back.
    #[test]
    fn a_read_of_a_probed_page_is_noted_and_goes_on() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: memory of the test's own.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * PAGE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        // SAFETY: ours, writable.
        unsafe { *((base + PAGE + 8) as *mut u64) = 0x1234_5678 };
        let (first, last) = (base / PAGE + 1, base / PAGE + 3);
        {
            let mut guard = state();
            let state = guard.get_or_insert_with(State::default);
            arm_run(state, first, last);
            assert!(state.armed.contains_key(&first) && state.armed.contains_key(&(last - 1)));
        }
        ANY.store(true, Relaxed);
        install();
        // SAFETY: ours; the handler opens the page.
        let read = unsafe { std::ptr::read_volatile((base + PAGE + 8) as *const u64) };
        assert_eq!(read, 0x1234_5678);
        let noted: Vec<Fault> =
            EVENTS.lock().unwrap().iter().copied().filter(|f| f.at / PAGE == first).collect();
        assert_eq!(noted.len(), 1);
        assert_eq!(noted[0].kind, 0, "a read");
        {
            let guard = state();
            let state = guard.as_ref().unwrap();
            assert!(!state.armed.contains_key(&first));
            assert!(state.opened.contains_key(&first));
            assert!(state.armed.contains_key(&(last - 1)), "the other page stays no-access");
        }
        // A write to the second page: noted as a write.
        // SAFETY: ours; the handler opens the page.
        unsafe { std::ptr::write_volatile((base + 2 * PAGE) as *mut u32, 7) };
        assert!(EVENTS.lock().unwrap().iter().any(|f| f.at / PAGE == last - 1 && f.kind == 1));
        // A kernel write asked for opens nothing more and keeps them open.
        opening(base, 4 * PAGE);
        forget(base, base + 4 * PAGE);
        {
            let guard = state();
            let state = guard.as_ref().unwrap();
            assert!(!state.armed.contains_key(&first) && !state.opened.contains_key(&first));
        }
        EVENTS.lock().unwrap().retain(|f| f.at / PAGE < first || f.at / PAGE >= last);
        // SAFETY: the test's own memory, nothing armed in it any more.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
