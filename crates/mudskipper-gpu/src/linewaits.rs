//! Where our line's thread is while it is off the processor in its work
//! (`MUD_LINE_WAITS=1`; off by default; `MUD_AB` can pick it; a diagnostic in
//! every build, 2026-12-12).
//!
//! Why: in the user's drive C (play-1797030984, traffic, ray tracing) the
//! line's thread worked 23-27 ms a frame and ran on the processor 54-61 % of
//! it (`crate::queue::behind`'s "work per frame" line, which counts the
//! thread's cycles), while the card stood idle behind it 7-9 ms a frame. A
//! whole core of its own (`MUD_LANE_CORE`) and "time critical" while it works
//! (`MUD_LANE_CRITICAL`) were measured and gained nothing, so most of the 9-11
//! ms off the processor are waits, not turns taken by other threads; which
//! waits, no line said.
//!
//! How: while the line's thread works ([`work_begins`] to [`work_ends`], the
//! same stretches the "work per frame" line counts), a thread of ours looks
//! at it about every millisecond, as the system has it:
//! `NtQueryInformationThread`'s system thread information (its state, and why
//! it waits) and, while it waits in a system call, which call (its last
//! system call, matched by number to `ntdll`'s exports read at the start).
//! Each look counts the time since the one before for one cause:
//! - running;
//! - ready to run, not running: put aside for another thread (preempted),
//!   its turn over, or woken and not run yet;
//! - waiting for our helpers: where our code marks a wait for threads it
//!   shares its work with ([`helpers`]: the heap's views and refreshes found
//!   beside it, the twin's copier, the send stage);
//! - waiting for locks: a wait for an address (the standard library's locks
//!   and conditions, SRW locks, `WaitOnAddress`) not so marked;
//! - waiting for events and handles (`WaitForSingleObject` and the like:
//!   events of ours, the driver's);
//! - in D3D12's kernel calls: system calls of win32k (the D3D kernel thunks
//!   the runtime and the driver make);
//! - in kernel memory calls: the address space's (protections, the write
//!   watch, queries, maps), and kernel locks where no call is known;
//! - in page faults; asleep; anything else.
//!
//! The looking thread runs on the slow cores where the processor has some
//! (`crate::cores::slow_mask`), so it never takes the line's processor, at
//! "above normal". A look is two system calls of a microsecond or so.
//! Nothing here changes what the line does.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationThread(
        thread: *mut c_void,
        class: i32,
        out: *mut c_void,
        len: u32,
        returned: *mut u32,
    ) -> i32;
}

/// `ThreadLastSystemCall`.
const LAST_SYSTEM_CALL: i32 = 21;
/// `ThreadSystemThreadInformation` (since Windows 10).
const SYSTEM_THREAD_INFORMATION: i32 = 40;

/// `SYSTEM_THREAD_INFORMATION`, as the system fills it in (x64).
// (Laid out as the system's; only the state and the reason are read.)
#[allow(dead_code)]
#[repr(C)]
#[derive(Default)]
struct ThreadInformation {
    kernel_time: i64,
    user_time: i64,
    create_time: i64,
    wait_time: u32,
    start: usize,
    process: usize,
    thread: usize,
    priority: i32,
    base_priority: i32,
    context_switches: u32,
    state: u32,
    wait_reason: u32,
}

/// `THREAD_LAST_SYSCALL_INFORMATION` (x64, since Windows 10 1703).
// (As above: only the number is read.)
#[allow(dead_code)]
#[repr(C)]
#[derive(Default)]
struct LastSystemCall {
    first_argument: usize,
    number: u16,
    pad: [u16; 3],
    wait_time: u64,
}

/// What a look found the line's thread doing, by cause; their names, in
/// this order, are [`NAMES`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Cause {
    Running = 0,
    Preempted,
    TurnOver,
    Woken,
    Helpers,
    Locks,
    Events,
    D3d12,
    Memory,
    KernelLocks,
    Faults,
    Asleep,
    Other,
}

pub(crate) const CAUSES: usize = Cause::Other as usize + 1;

/// [`Cause`]'s words in the line, in its order.
pub(crate) const NAMES: [&str; CAUSES] = [
    "running",
    "preempted",
    "its turn over",
    "woken, not run yet",
    "our helpers",
    "locks",
    "events and handles",
    "D3D12's kernel calls",
    "kernel memory calls",
    "kernel locks",
    "page faults",
    "asleep",
    "other",
];

/// What a system call the line's thread waits in is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Call {
    /// A wait for an address: locks, conditions, `WaitOnAddress`.
    Lock,
    /// A wait for handles.
    Event,
    /// A sleep or a yield.
    Sleep,
    /// The address space's.
    Memory,
    /// win32k's (numbers from 0x1000 on): D3D's kernel thunks.
    Win32k,
    Other,
}

/// The system calls of each kind, by `ntdll` export.
const LOCK_CALLS: [&str; 3] = ["NtWaitForAlertByThreadId", "NtWaitForKeyedEvent", "NtReleaseKeyedEvent"];
const EVENT_CALLS: [&str; 6] = [
    "NtWaitForSingleObject",
    "NtWaitForMultipleObjects",
    "NtWaitForMultipleObjects32",
    "NtSignalAndWaitForSingleObject",
    "NtRemoveIoCompletion",
    "NtRemoveIoCompletionEx",
];
const SLEEP_CALLS: [&str; 2] = ["NtDelayExecution", "NtYieldExecution"];
const MEMORY_CALLS: [&str; 15] = [
    "NtProtectVirtualMemory",
    "NtGetWriteWatch",
    "NtResetWriteWatch",
    "NtQueryVirtualMemory",
    "NtAllocateVirtualMemory",
    "NtAllocateVirtualMemoryEx",
    "NtFreeVirtualMemory",
    "NtMapViewOfSection",
    "NtMapViewOfSectionEx",
    "NtUnmapViewOfSection",
    "NtUnmapViewOfSectionEx",
    "NtFlushVirtualMemory",
    "NtLockVirtualMemory",
    "NtUnlockVirtualMemory",
    "NtCreateSection",
];

/// The cause of a look: the thread's `state` and `reason` (the system's
/// numbers), whether our code marked a wait for helpers (`helpers`), and the
/// kind of system call it waits in, if known.
fn cause(state: u32, reason: u32, helpers: bool, call: Option<Call>) -> Cause {
    // (KTHREAD_STATE: 1 ready, 2 running, 3 standby, 5 waiting, 6 transition,
    // 7 deferred ready, 9 waiting for its process to come in.
    // KWAIT_REASON: 1/8 free page, 2/9 page in, 19 page out, 39 physical
    // fault; 30 quantum end, 31 dispatch interrupt, 32 preempted, 38
    // deferred preempt; 37 alert by thread id, 21 keyed event; 0/7
    // executive, 6/13 user request, 15 queue; 4/11 delay, 33 yield; 18
    // virtual memory, 26 kernel, 27 resource, 28 push lock, 29 mutex, 34
    // fast mutex, 35 guarded mutex, 36 rundown.)
    match state {
        2 => Cause::Running,
        1 | 3 | 7 => match reason {
            32 | 38 | 31 => Cause::Preempted,
            30 => Cause::TurnOver,
            _ => Cause::Woken,
        },
        6 => Cause::Faults,
        5 | 9 => match reason {
            1 | 2 | 8 | 9 | 19 | 39 => Cause::Faults,
            _ if helpers => Cause::Helpers,
            _ => match call {
                Some(Call::Lock) => Cause::Locks,
                Some(Call::Event) => Cause::Events,
                Some(Call::Sleep) => Cause::Asleep,
                Some(Call::Memory) => Cause::Memory,
                Some(Call::Win32k) => Cause::D3d12,
                Some(Call::Other) | None => match reason {
                    37 | 21 => Cause::Locks,
                    0 | 7 | 6 | 13 | 15 => Cause::Events,
                    4 | 11 | 33 => Cause::Asleep,
                    18 | 26 | 27 | 28 | 29 | 34 | 35 | 36 => Cause::KernelLocks,
                    _ => Cause::Other,
                },
            },
        },
        _ => Cause::Other,
    }
}

/// The system call numbers of `ntdll`'s exports of each kind, read from their
/// stubs (`mov r10, rcx; mov eax, <number>`); a stub that is not one (patched
/// by another program) is left out.
pub(crate) struct Numbers(Vec<(u16, Call)>);

impl Numbers {
    pub(crate) fn read() -> Numbers {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        // SAFETY: ntdll is in every process.
        let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
        let mut out = Vec::new();
        if ntdll.is_null() {
            return Numbers(out);
        }
        let kinds: [(&[&str], Call); 4] =
            [(&LOCK_CALLS, Call::Lock), (&EVENT_CALLS, Call::Event), (&SLEEP_CALLS, Call::Sleep), (&MEMORY_CALLS, Call::Memory)];
        for (names, call) in kinds {
            for name in names {
                let Ok(c) = std::ffi::CString::new(*name) else { continue };
                // SAFETY: a module of the process and a name.
                let Some(at) = (unsafe { GetProcAddress(ntdll, c.as_ptr().cast()) }) else { continue };
                // SAFETY: an export's first bytes, in the module's code.
                let head: [u8; 8] = unsafe { std::ptr::read_unaligned((at as *const u8).cast()) };
                if let Some(number) = stub_number(&head) {
                    out.push((number, call));
                }
            }
        }
        Numbers(out)
    }

    fn call(&self, number: u16) -> Call {
        if number >= 0x1000 {
            return Call::Win32k;
        }
        self.0.iter().find(|(n, _)| *n == number).map_or(Call::Other, |(_, c)| *c)
    }
}

/// The number a system call stub loads (`4c 8b d1 b8 nn nn 00 00`).
fn stub_number(head: &[u8; 8]) -> Option<u16> {
    (head[..4] == [0x4c, 0x8b, 0xd1, 0xb8] && head[6] == 0 && head[7] == 0).then(|| u16::from_le_bytes([head[4], head[5]]))
}

/// The state and wait reason of `thread`, as the system has it.
fn thread_state(thread: *mut c_void) -> Option<(u32, u32)> {
    let mut info = ThreadInformation::default();
    // SAFETY: a handle with the right to query it, and a record of the size asked.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            SYSTEM_THREAD_INFORMATION,
            (&raw mut info).cast(),
            size_of::<ThreadInformation>() as u32,
            std::ptr::null_mut(),
        )
    };
    (status >= 0).then_some((info.state, info.wait_reason))
}

/// The system call `thread` waits in, if it does.
fn last_call(thread: *mut c_void) -> Option<u16> {
    let mut info = LastSystemCall::default();
    // SAFETY: as in `thread_state`.
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            LAST_SYSTEM_CALL,
            (&raw mut info).cast(),
            size_of::<LastSystemCall>() as u32,
            std::ptr::null_mut(),
        )
    };
    (status >= 0).then_some(info.number)
}

/// One look at `thread`: its cause.
pub(crate) fn look(thread: *mut c_void, numbers: &Numbers, helpers: bool) -> Option<Cause> {
    let (state, reason) = thread_state(thread)?;
    let call = matches!(state, 5 | 9).then(|| last_call(thread)).flatten().map(|n| numbers.call(n));
    Some(cause(state, reason, helpers, call))
}

/// Whether it is on now.
fn on() -> bool {
    match bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| match crate::ab::bit("MUD_LINE_WAITS") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_LINE_WAITS")),
    })
}

/// Whether it may be on at all (asked, or `MUD_AB` names it).
fn asked() -> bool {
    !matches!(bit(), Ok(false))
}

thread_local! {
    /// Whether this thread is the line's ([`work_begins`]; `None`: not
    /// asked yet).
    static LINE: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The line's thread's name (`crate::queue::behind`'s worker). Work of the
/// line done on another thread (without `MUD_ASYNC_SUBMIT`, on the title's)
/// is not looked at.
const LINE_NAME: &str = "mudskipper-submit";

/// Whether the calling thread is the line's.
fn is_line() -> bool {
    LINE.get().unwrap_or(false)
}

/// Whether the line's thread is in its work now.
static WORKING: AtomicBool = AtomicBool::new(false);
/// Whether it waits for helpers now ([`helpers`]).
static HELPERS: AtomicU8 = AtomicU8::new(0);
/// Since the last line: microseconds by [`Cause`], and the looks.
static TIME: [AtomicU64; CAUSES] = [const { AtomicU64::new(0) }; CAUSES];
static LOOKS: AtomicU64 = AtomicU64::new(0);
/// Looks the system did not answer, since the start.
static UNANSWERED: AtomicU64 = AtomicU64::new(0);
/// The line's thread, a handle of ours (0: not yet).
static THREAD: AtomicUsize = AtomicUsize::new(0);

/// The line's thread begins a piece of its work (`crate::queue::behind`'s
/// `oncpu::Go::begin`): the first time, it is the one looked at, and the
/// looking thread starts.
pub(crate) fn work_begins() {
    if !asked() {
        return;
    }
    let line = match LINE.get() {
        Some(line) => line,
        None => {
            let line = std::thread::current().name() == Some(LINE_NAME);
            LINE.set(Some(line));
            if line {
                start();
            }
            line
        }
    };
    if line {
        WORKING.store(true, Relaxed);
    }
}

/// The piece of work is over.
pub(crate) fn work_ends() {
    if is_line() {
        WORKING.store(false, Relaxed);
    }
}

/// While it is held, the line's thread waits for threads it shares its work
/// with (nothing on any other thread).
pub(crate) struct Helpers(bool);

/// Marks a wait of the calling thread for its helpers, if it is the line's.
pub(crate) fn helpers() -> Helpers {
    let line = is_line();
    if line {
        HELPERS.fetch_add(1, Relaxed);
    }
    Helpers(line)
}

impl Drop for Helpers {
    fn drop(&mut self) {
        if self.0 {
            HELPERS.fetch_sub(1, Relaxed);
        }
    }
}

/// The looking thread, once: the calling thread (the line's) is the one it
/// looks at.
fn start() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
    };
    // SAFETY: our own thread; the handle stays open.
    let thread = unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_GET_CONTEXT, 0, GetCurrentThreadId()) };
    if thread.is_null() || THREAD.compare_exchange(0, thread as usize, Relaxed, Relaxed).is_err() {
        return;
    }
    let thread = thread as usize;
    let spawned = std::thread::Builder::new().name("mudskipper-line-waits".into()).spawn(move || {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
        };
        let slow = crate::cores::slow_mask();
        // SAFETY: the calling thread's own pseudo handle.
        unsafe {
            if slow != 0 {
                SetThreadAffinityMask(GetCurrentThread(), slow);
            }
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        let numbers = Numbers::read();
        tracing::info!(
            calls = numbers.0.len(),
            slow = slow != 0,
            "the line's thread is looked at while it works, about every millisecond (MUD_LINE_WAITS)"
        );
        looks(thread, &numbers);
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "the line's thread cannot be looked at (MUD_LINE_WAITS)");
    }
}

/// The longest stretch one look stands for: a look that comes late (the
/// looking thread kept from its processor) does not stand for all of it.
const LONGEST: Duration = Duration::from_millis(5);

fn looks(thread: usize, numbers: &Numbers) -> ! {
    let mut last = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(1));
        let now = Instant::now();
        let since = now.duration_since(last).min(LONGEST);
        last = now;
        if !on() || !WORKING.load(Relaxed) {
            continue;
        }
        let helpers = HELPERS.load(Relaxed) > 0;
        match look(thread as *mut c_void, numbers, helpers) {
            Some(cause) => {
                TIME[cause as usize].fetch_add(since.as_micros() as u64, Relaxed);
                LOOKS.fetch_add(1, Relaxed);
            }
            None => {
                if UNANSWERED.fetch_add(1, Relaxed) == 0 {
                    tracing::warn!(
                        error = %std::io::Error::last_os_error(),
                        "the system did not say where the line's thread is (MUD_LINE_WAITS)"
                    );
                }
            }
        }
    }
}

/// For the line's "work per frame" line: the time by cause since the last,
/// over `frames` frames (emptied); `None` with nothing looked at.
pub(crate) fn words(frames: f64) -> Option<String> {
    let us: [u64; CAUSES] = std::array::from_fn(|k| TIME[k].swap(0, Relaxed));
    let looks = LOOKS.swap(0, Relaxed);
    (looks > 0 && frames > 0.0).then(|| text(&us, looks, frames))
}

/// [`words`]' text.
fn text(us: &[u64; CAUSES], looks: u64, frames: f64) -> String {
    let ms = |k: Cause| us[k as usize] as f64 / 1000.0 / frames;
    let ready = ms(Cause::Preempted) + ms(Cause::TurnOver) + ms(Cause::Woken);
    let waits: Vec<String> = [
        Cause::Helpers,
        Cause::Locks,
        Cause::Events,
        Cause::D3d12,
        Cause::Memory,
        Cause::KernelLocks,
        Cause::Faults,
        Cause::Asleep,
        Cause::Other,
    ]
    .into_iter()
    .map(|k| format!("{} {:.2}", NAMES[k as usize], ms(k)))
    .collect();
    format!(
        "; in that work as the system had it (MUD_LINE_WAITS, {:.0} looks a frame): running {:.2} ms, ready to run but not \
         running {:.2} ({} {:.2}, {} {:.2}, {} {:.2}), waiting: {}",
        looks as f64 / frames,
        ms(Cause::Running),
        ready,
        NAMES[Cause::Preempted as usize],
        ms(Cause::Preempted),
        NAMES[Cause::TurnOver as usize],
        ms(Cause::TurnOver),
        NAMES[Cause::Woken as usize],
        ms(Cause::Woken),
        waits.join(", "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;

    #[test]
    fn the_records_are_the_systems_size() {
        assert_eq!(size_of::<ThreadInformation>(), 80);
        assert_eq!(std::mem::offset_of!(ThreadInformation, state), 68);
        assert_eq!(std::mem::offset_of!(ThreadInformation, wait_reason), 72);
        assert_eq!(size_of::<LastSystemCall>(), 24);
        assert_eq!(NAMES.len(), CAUSES);
    }

    #[test]
    fn each_state_and_wait_has_its_cause() {
        assert_eq!(cause(2, 0, true, None), Cause::Running);
        assert_eq!(cause(1, 32, false, None), Cause::Preempted);
        assert_eq!(cause(7, 38, false, None), Cause::Preempted);
        assert_eq!(cause(3, 30, false, None), Cause::TurnOver);
        assert_eq!(cause(1, 37, true, None), Cause::Woken, "woken from a wait: not a wait any more");
        // A page fault is a page fault, marked or not.
        assert_eq!(cause(5, 9, true, Some(Call::Lock)), Cause::Faults);
        assert_eq!(cause(6, 0, false, None), Cause::Faults);
        // A marked wait is for our helpers, whatever it waits with.
        assert_eq!(cause(5, 37, true, Some(Call::Lock)), Cause::Helpers);
        assert_eq!(cause(5, 6, true, Some(Call::Event)), Cause::Helpers);
        // Else by the system call, then by the reason.
        assert_eq!(cause(5, 37, false, Some(Call::Lock)), Cause::Locks);
        assert_eq!(cause(5, 6, false, Some(Call::Event)), Cause::Events);
        assert_eq!(cause(5, 4, false, Some(Call::Sleep)), Cause::Asleep);
        assert_eq!(cause(5, 28, false, Some(Call::Memory)), Cause::Memory);
        assert_eq!(cause(5, 6, false, Some(Call::Win32k)), Cause::D3d12);
        assert_eq!(cause(5, 37, false, None), Cause::Locks);
        assert_eq!(cause(5, 13, false, Some(Call::Other)), Cause::Events);
        assert_eq!(cause(5, 28, false, None), Cause::KernelLocks);
        assert_eq!(cause(5, 11, false, None), Cause::Asleep);
        assert_eq!(cause(5, 5, false, None), Cause::Other);
        assert_eq!(cause(0, 0, false, None), Cause::Other);
    }

    #[test]
    fn a_stub_gives_its_number() {
        assert_eq!(stub_number(&[0x4c, 0x8b, 0xd1, 0xb8, 0x34, 0x12, 0, 0]), Some(0x1234));
        assert_eq!(stub_number(&[0xe9, 0x8b, 0xd1, 0xb8, 0x34, 0x12, 0, 0]), None, "patched by another program");
        assert_eq!(stub_number(&[0x4c, 0x8b, 0xd1, 0xb8, 0x34, 0x12, 1, 0]), None);
        let numbers = Numbers(vec![(5, Call::Lock)]);
        assert_eq!(numbers.call(5), Call::Lock);
        assert_eq!(numbers.call(6), Call::Other);
        assert_eq!(numbers.call(0x1005), Call::Win32k);
    }

    #[test]
    fn the_line_reads_as_milliseconds_a_frame() {
        let mut us = [0u64; CAUSES];
        us[Cause::Running as usize] = 30_000;
        us[Cause::Preempted as usize] = 4_000;
        us[Cause::Woken as usize] = 2_000;
        us[Cause::Helpers as usize] = 6_000;
        us[Cause::D3d12 as usize] = 1_000;
        let line = text(&us, 40, 2.0);
        assert!(line.contains("20 looks a frame): running 15.00 ms, ready to run but not running 3.00 (preempted 2.00, its turn over 0.00, woken, not run yet 1.00)"), "{line}");
        assert!(line.contains("waiting: our helpers 3.00, locks 0.00, events and handles 0.00, D3D12's kernel calls 0.50"), "{line}");
        assert!(line.ends_with("other 0.00"), "{line}");
    }

    /// Threads waiting each way, looked at as the line's is: the system
    /// answers, and each wait has the cause it should.
    #[test]
    fn threads_waiting_each_way_are_told_apart() {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            CreateEventW, INFINITE, OpenThread, SetEvent, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, WaitForSingleObject,
        };
        let numbers = Numbers::read();
        assert!(numbers.0.len() >= 4, "ntdll's stubs: {}", numbers.0.len());
        let open = |h: &std::thread::JoinHandle<()>| {
            // SAFETY: a live thread of this process.
            let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(h.as_raw_handle()) };
            // SAFETY: as above.
            unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_GET_CONTEXT, 0, id) }
        };
        let settled = |thread: *mut c_void, want: Cause| {
            // (Until it stands in its wait.)
            for _ in 0..400 {
                if look(thread, &numbers, false) == Some(want) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        // A lock held elsewhere.
        let lock = std::sync::Arc::new(std::sync::Mutex::new(()));
        let held = lock.lock().unwrap();
        let other = lock.clone();
        let locked = std::thread::spawn(move || drop(other.lock()));
        let thread = open(&locked);
        assert!(!thread.is_null());
        assert!(settled(thread, Cause::Locks), "{:?}", look(thread, &numbers, false));
        // SAFETY: the handle opened.
        unsafe { CloseHandle(thread) };
        drop(held);
        locked.join().unwrap();
        // An event.
        // SAFETY: a new unnamed event.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) } as usize;
        // SAFETY: the event, open until the end of the test.
        let waiting = std::thread::spawn(move || unsafe {
            WaitForSingleObject(event as _, INFINITE);
        });
        let thread = open(&waiting);
        assert!(settled(thread, Cause::Events), "{:?}", look(thread, &numbers, false));
        // A wait marked as for helpers.
        assert_eq!(look(thread, &numbers, true), Some(Cause::Helpers));
        // SAFETY: the handles opened.
        unsafe {
            CloseHandle(thread);
            SetEvent(event as _);
        }
        waiting.join().unwrap();
        // SAFETY: as above.
        unsafe { CloseHandle(event as _) };
        // Asleep (the system's `Sleep`: the standard library's sleep waits
        // for a timer, an event as the system has it).
        // SAFETY: a plain sleep.
        let sleeping = std::thread::spawn(|| unsafe { windows_sys::Win32::System::Threading::Sleep(800) });
        let thread = open(&sleeping);
        assert!(settled(thread, Cause::Asleep), "{:?}", look(thread, &numbers, false));
        // SAFETY: the handle opened.
        unsafe { CloseHandle(thread) };
        sleeping.join().unwrap();
    }

    #[test]
    fn only_the_lines_thread_marks_its_waits() {
        // (This test thread is not the line's: nothing marked.)
        let before = HELPERS.load(Relaxed);
        {
            let _mark = helpers();
            assert_eq!(HELPERS.load(Relaxed), before);
        }
        std::thread::spawn(|| {
            LINE.set(Some(true));
            let mark = helpers();
            assert!(HELPERS.load(Relaxed) >= 1);
            drop(mark);
        })
        .join()
        .unwrap();
    }
}
