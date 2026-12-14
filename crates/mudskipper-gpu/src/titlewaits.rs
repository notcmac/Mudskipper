//! What the title's threads wait on, a frame of the F2 recording
//! (`MUD_REC_TITLE_WAITS`, on unless `0` or `off`; added 2026-12-14).
//!
//! Why: the heavy traffic frames of the drives of 2026-12-14 (about 28 ms)
//! follow the title's busiest thread: the frame time goes with its time on
//! the processor and the title's in all (0.83-0.87), much less with our
//! line's (0.39-0.60). That thread is some 16-17 ms on the processor and
//! 10-12 ms off it in such a frame, and what it is off for was not known:
//! the title's waits for its own events, semaphores and locks went straight
//! to the system (`crate::threadcpu` tells on and off, `crate::titlecalls`
//! only its calls into us).
//!
//! How: `mudskipper-hle`'s `title_waits` module stands in the title's
//! imports of the system's waits (`WaitForSingleObject(Ex)`,
//! `WaitForMultipleObjects(Ex)`, `Sleep`, `SleepEx`, `SwitchToThread`,
//! `EnterCriticalSection`, `AcquireSRWLock*`, `SleepConditionVariable*`),
//! of the calls that set what they wait for (`SetEvent`,
//! `ReleaseSemaphore`, `ReleaseMutex`: who set it last) and of those that
//! make it (`CreateEvent*`, `CreateSemaphore*`, `CreateMutex*`: its kind).
//! While F2 records each wait is timed on its thread's own slot ([`begin`],
//! [`end`]); a lock or critical section taken at once is not a wait and not
//! timed. The title's calls into us are counted there too, by
//! `crate::titlecalls`' spans: our present (the game held for room in our
//! line), the frame events, its files and DirectStorage, the rest of its
//! calls; and its GPU fence waits: `crate::fence::wait`'s, or its own
//! `Sleep` in the fence wait (title+0x4fb0ad0 to +0x4fb0e90), with the time
//! between two of them on one thread as spinning at the fence (on the
//! processor: the `pause` loop between the sleeps).
//!
//! Each frame line then says, for the title's busiest thread of the frame
//! (by its time on the processor, `crate::threadcpu`): which thread it is
//! (its role, where it started in the title), how many of its waits began
//! on the slow cores, its waits by kind (ms, count, the longest), the three
//! objects it waited for longest (with who set each last), and its time off
//! the processor not in any wait seen (ready but given no processor, page
//! faults, waits not seen). A wait still going at the frame's end counts in
//! the frame up to then and the rest in the next. A line a second in the log
//! sums them, with which threads were the busiest and every title thread's
//! waits by kind.
//!
//! Cost: with F2 off, one load a call; while it records, two clock reads,
//! the processor's number and a few stores to the thread's own slot a wait
//! (about 0.1 us: the test measures it), and the frame's reading of the
//! slots (some microseconds; the log line says it).

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What a wait was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// An event (made by `CreateEvent*`, or set by `SetEvent`).
    Event,
    /// A semaphore (the title's job system's, among others).
    Semaphore,
    /// A critical section, a slim lock, a condition variable or a mutex.
    Lock,
    /// A GPU fence: an event set when a fence reaches a value, a sleep in
    /// the title's fence wait.
    Fence,
    /// Between two of the title's sleeps in its fence wait on one thread:
    /// spinning at the fence, on the processor.
    FenceSpin,
    /// Our frame events (the flip before each present, the frame's token).
    FrameEvent,
    /// Our present (the game held for room in our line).
    Present,
    /// `Sleep`, `SleepEx`, `SwitchToThread` elsewhere.
    Sleep,
    /// Files, DirectStorage and asynchronous work through us.
    Io,
    /// The title's other calls into us (`ExecuteCommandLists`, a queue's
    /// fence calls, memory).
    OurCalls,
    /// Any other handle (a thread's end, one not seen made).
    Other,
}

/// How many [`Kind`]s there are.
pub const KINDS: usize = 11;

impl Kind {
    const ALL: [Kind; KINDS] = [
        Kind::Event,
        Kind::Semaphore,
        Kind::Lock,
        Kind::Fence,
        Kind::FenceSpin,
        Kind::FrameEvent,
        Kind::Present,
        Kind::Sleep,
        Kind::Io,
        Kind::OurCalls,
        Kind::Other,
    ];

    fn of(n: u64) -> Option<Kind> {
        Self::ALL.get(usize::try_from(n).ok()?).copied()
    }
}

/// The kinds as the lines say them, in [`Kind`]'s order.
const NAMES: [&str; KINDS] = [
    "events",
    "semaphores",
    "locks",
    "GPU fences",
    "spinning at GPU fences",
    "frame events",
    "our present",
    "sleeps and yields",
    "files and DirectStorage",
    "our other calls",
    "other handles",
];

/// One object of a kind, as the list of the most waited for says it.
const ONE: [&str; KINDS] = [
    "event",
    "semaphore",
    "lock",
    "GPU fence",
    "GPU fence spin",
    "frame event",
    "our call",
    "sleep at",
    "our call",
    "our call",
    "handle",
];

/// Whether the title's waits are stood in for (`MUD_REC_TITLE_WAITS`; on
/// unless `0` or `off`), read once: `mudskipper-hle` registers its module
/// only then.
pub fn hooked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on_unless_off(std::env::var("MUD_REC_TITLE_WAITS").ok().as_deref()))
}

/// Waits counted without F2, for tests ([`arm_for_tests`]).
static FORCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Tests (here and `mudskipper-hle`'s) count waits without F2.
#[doc(hidden)]
pub fn arm_for_tests() {
    FORCE.store(true, Relaxed);
}

/// Whether waits are counted now: F2 records (and [`hooked`]).
pub fn armed() -> bool {
    FORCE.load(Relaxed) || (crate::overlay::record::recording() && hooked())
}

/// Nanoseconds since the first look at the clock here (never 0).
fn now() -> u64 {
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}

/// The calling thread's id.
fn this_thread() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: plain query of the calling thread.
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        1
    }
}

/// Whether the calling thread runs on a slow core now (never on a processor
/// of one kind).
fn on_slow_core() -> bool {
    #[cfg(windows)]
    {
        crate::cores::on_slow_core()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// How many objects a thread's slot keeps of a frame, the longest waited for.
const TOP: usize = 4;

/// An object a thread waited for in the frame: what, its kind, how often,
/// how long.
struct Obj {
    object: AtomicUsize,
    kind: AtomicU32,
    n: AtomicU32,
    ns: AtomicU64,
}

impl Obj {
    const fn new() -> Self {
        Self { object: AtomicUsize::new(0), kind: AtomicU32::new(0), n: AtomicU32::new(0), ns: AtomicU64::new(0) }
    }
}

/// A thread's waits in the frame of [`Slot::epoch`]. Written by its own
/// thread alone (loads and stores, no locked adds), read by the frame's line.
struct Slot {
    id: AtomicU32,
    epoch: AtomicU64,
    n: [AtomicU32; KINDS],
    ns: [AtomicU64; KINDS],
    longest: [AtomicU64; KINDS],
    top: [Obj; TOP],
    /// The wait going on: when it began (0: none), its kind and object.
    since: AtomicU64,
    now_kind: AtomicU32,
    now_object: AtomicUsize,
    /// Waits begun in the frame, and of them on a slow core.
    waits: AtomicU32,
    slow: AtomicU32,
    /// When its last sleep in the title's fence wait ended (0: none yet).
    fence_end: AtomicU64,
}

impl Slot {
    const fn new() -> Self {
        Self {
            id: AtomicU32::new(0),
            epoch: AtomicU64::new(0),
            n: [const { AtomicU32::new(0) }; KINDS],
            ns: [const { AtomicU64::new(0) }; KINDS],
            longest: [const { AtomicU64::new(0) }; KINDS],
            top: [const { Obj::new() }; TOP],
            since: AtomicU64::new(0),
            now_kind: AtomicU32::new(0),
            now_object: AtomicUsize::new(0),
            waits: AtomicU32::new(0),
            slow: AtomicU32::new(0),
            fence_end: AtomicU64::new(0),
        }
    }

    /// The counts belong to frame `epoch` from now: an earlier frame's are
    /// dropped (its line read them).
    fn refresh(&self, epoch: u64) {
        if self.epoch.load(Relaxed) == epoch {
            return;
        }
        for k in 0..KINDS {
            self.n[k].store(0, Relaxed);
            self.ns[k].store(0, Relaxed);
            self.longest[k].store(0, Relaxed);
        }
        for o in &self.top {
            o.n.store(0, Relaxed);
            o.ns.store(0, Relaxed);
        }
        self.waits.store(0, Relaxed);
        self.slow.store(0, Relaxed);
        self.epoch.store(epoch, Relaxed);
    }

    /// A wait of `kind` for `object` began `at`, on a slow core or not.
    fn began(&self, at: u64, kind: Kind, object: usize, slow: bool, epoch: u64) {
        self.refresh(epoch);
        self.now_kind.store(kind as u32, Relaxed);
        self.now_object.store(object, Relaxed);
        self.since.store(at, Relaxed);
        self.waits.store(self.waits.load(Relaxed).wrapping_add(1), Relaxed);
        if slow {
            self.slow.store(self.slow.load(Relaxed).wrapping_add(1), Relaxed);
        }
    }

    /// The wait that began `began` ended `at`: counted in frame `epoch`
    /// from its start `frame_at` (the part before went to the frame before,
    /// as a wait going on at its end).
    fn ended(&self, began: u64, at: u64, kind: Kind, object: usize, epoch: u64, frame_at: u64) {
        self.since.store(0, Relaxed);
        self.refresh(epoch);
        if kind == Kind::Fence {
            let last = self.fence_end.load(Relaxed);
            if last != 0 && began > last && began - last < SPIN_GAP_NS {
                self.add(Kind::FenceSpin, object, began.saturating_sub(last.max(frame_at)), began - last);
            }
            self.fence_end.store(at, Relaxed);
        }
        self.add(kind, object, at.saturating_sub(began.max(frame_at)), at.saturating_sub(began));
    }

    /// `part` ns of a wait of `full` ns counted.
    fn add(&self, kind: Kind, object: usize, part: u64, full: u64) {
        let k = kind as usize;
        self.n[k].store(self.n[k].load(Relaxed).wrapping_add(1), Relaxed);
        self.ns[k].store(self.ns[k].load(Relaxed).saturating_add(part), Relaxed);
        if full > self.longest[k].load(Relaxed) {
            self.longest[k].store(full, Relaxed);
        }
        let (mut least, mut least_ns) = (0, u64::MAX);
        for (i, o) in self.top.iter().enumerate() {
            let n = o.n.load(Relaxed);
            if n > 0 && o.object.load(Relaxed) == object && o.kind.load(Relaxed) == kind as u32 {
                o.n.store(n.wrapping_add(1), Relaxed);
                o.ns.store(o.ns.load(Relaxed).saturating_add(part), Relaxed);
                return;
            }
            let ns = if n == 0 { 0 } else { o.ns.load(Relaxed) };
            if ns < least_ns {
                (least, least_ns) = (i, ns);
            }
        }
        // (A new object takes an empty place, or the least's if it waited longer.)
        let o = &self.top[least];
        if o.n.load(Relaxed) == 0 || part > least_ns {
            o.object.store(object, Relaxed);
            o.kind.store(kind as u32, Relaxed);
            o.ns.store(part, Relaxed);
            o.n.store(1, Relaxed);
        }
    }
}

/// Two sleeps in the title's fence wait this close on one thread are one
/// wait, spinning between them.
const SPIN_GAP_NS: u64 = 2_000_000;

/// The most threads given a slot; past it, a thread's waits are not counted.
const SLOTS_MOST: usize = 512;
static SLOTS: [Slot; SLOTS_MOST] = [const { Slot::new() }; SLOTS_MOST];
/// Slots given out (may pass [`SLOTS_MOST`]: those past it are none).
static USED: AtomicUsize = AtomicUsize::new(0);
/// The frame being counted, and when it began ([`now`]).
static EPOCH: AtomicU64 = AtomicU64::new(1);
static FRAME_AT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// This thread's slot (`usize::MAX`: none asked for yet).
    static MINE: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// The calling thread's slot, given at its first counted wait.
fn mine() -> Option<usize> {
    let i = MINE.with(|m| {
        let i = m.get();
        if i != usize::MAX {
            return i;
        }
        let i = USED.fetch_add(1, Relaxed);
        if i < SLOTS_MOST {
            SLOTS[i].id.store(this_thread(), Relaxed);
        }
        m.set(i);
        i
    });
    (i < SLOTS_MOST).then_some(i)
}

/// A wait being timed ([`begin`]).
pub struct Wait {
    slot: usize,
    began: u64,
    kind: Kind,
    object: usize,
}

/// The calling thread begins a wait of `kind` for `object`: timed until
/// [`end`]; `None` while F2 does not record.
pub fn begin(kind: Kind, object: usize) -> Option<Wait> {
    if !armed() {
        return None;
    }
    let slot = mine()?;
    let at = now();
    SLOTS[slot].began(at, kind, object, on_slow_core(), EPOCH.load(Relaxed));
    Some(Wait { slot, began: at, kind, object })
}

/// The calling thread begins a wait for `handle`, its kind as it was made
/// or set ([`tag`], [`signalled`]).
pub fn begin_handle(handle: usize) -> Option<Wait> {
    if !armed() {
        return None;
    }
    begin(meta_of(handle).0.unwrap_or(Kind::Other), handle)
}

/// The wait ended.
pub fn end(wait: Wait) {
    SLOTS[wait.slot].ended(wait.began, now(), wait.kind, wait.object, EPOCH.load(Relaxed), FRAME_AT.load(Relaxed));
}

/// `f`, timed as a wait of `kind` for `object`.
pub fn timed<R>(kind: Kind, object: usize, f: impl FnOnce() -> R) -> R {
    let Some(wait) = begin(kind, object) else { return f() };
    let out = f();
    end(wait);
    out
}

/// The kind of the title's call `call` into us, as a wait.
fn kind_of_call(call: crate::titlecalls::Call) -> Kind {
    use crate::titlecalls::Call;
    match call {
        Call::Present => Kind::Present,
        Call::FrameEvent => Kind::FrameEvent,
        Call::FileRead | Call::FileReadOurs | Call::FileOpen | Call::DStorage | Call::AsyncWait => Kind::Io,
        _ => Kind::OurCalls,
    }
}

/// The title's thread began a call `call` into us (`crate::titlecalls`'
/// span): a wait going on until [`call_ended`].
pub(crate) fn call_began(call: crate::titlecalls::Call) {
    if !armed() {
        return;
    }
    if let Some(slot) = mine() {
        SLOTS[slot].began(now(), kind_of_call(call), call as usize, on_slow_core(), EPOCH.load(Relaxed));
    }
}

/// The title's call `call` into us that took `took` ended.
pub(crate) fn call_ended(call: crate::titlecalls::Call, took: Duration) {
    if !armed() {
        return;
    }
    let Some(slot) = mine() else { return };
    let at = now();
    let began = at.saturating_sub(took.as_nanos().min(u128::from(u64::MAX)) as u64).max(1);
    SLOTS[slot].ended(began, at, kind_of_call(call), call as usize, EPOCH.load(Relaxed), FRAME_AT.load(Relaxed));
}

// --- What the handles are, and who set them last ---

/// Places in the table of handles.
const TABLE: usize = 4096;
static KEYS: [AtomicUsize; TABLE] = [const { AtomicUsize::new(0) }; TABLE];
/// A handle's kind + 1 (0: not known) in the low byte, the thread that set
/// it last in the high word.
static META: [AtomicU64; TABLE] = [const { AtomicU64::new(0) }; TABLE];
/// Places looked at for a handle.
const PROBES: usize = 16;

/// `handle`'s place in the table (made there with `insert`). Handles that
/// are none or the calling process's or thread's own have none.
fn place_of(handle: usize, insert: bool) -> Option<usize> {
    if handle == 0 || handle >= usize::MAX - 16 {
        return None;
    }
    let first = ((handle >> 2) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - TABLE.trailing_zeros());
    for probe in 0..PROBES {
        let i = (first as usize + probe) & (TABLE - 1);
        match KEYS[i].load(Relaxed) {
            k if k == handle => return Some(i),
            0 if insert => match KEYS[i].compare_exchange(0, handle, Relaxed, Relaxed) {
                Ok(_) => return Some(i),
                Err(k) if k == handle => return Some(i),
                Err(_) => {}
            },
            0 => return None,
            _ => {}
        }
    }
    None
}

/// The title made `handle`, a `kind` (always, recording or not: they are
/// made long before; who set it last is forgotten).
pub fn tag(handle: usize, kind: Kind) {
    if let Some(i) = place_of(handle, true) {
        META[i].store(kind as u64 + 1, Relaxed);
    }
}

/// The calling thread of the title's sets `handle` (an event, a semaphore
/// a mutex: `kind` if not known otherwise).
pub fn signalled(handle: usize, kind: Kind) {
    if !armed() {
        return;
    }
    if let Some(i) = place_of(handle, true) {
        let known = META[i].load(Relaxed) & 0xff;
        let kind = if known != 0 { known } else { kind as u64 + 1 };
        META[i].store(kind | u64::from(this_thread()) << 32, Relaxed);
    }
}

/// `handle`'s kind (if known) and the title thread that set it last (0:
/// none seen).
fn meta_of(handle: usize) -> (Option<Kind>, u32) {
    let Some(i) = place_of(handle, false) else { return (None, 0) };
    let meta = META[i].load(Relaxed);
    let kind = meta & 0xff;
    ((kind != 0).then(|| Kind::of(kind - 1)).flatten(), (meta >> 32) as u32)
}

// --- Where the title's threads started ---

/// The title's threads made through its `CreateThread`: id and where its
/// routine is (an offset into the title's image, or the address).
static STARTS: Mutex<Vec<(u32, usize, bool)>> = Mutex::new(Vec::new());
const STARTS_MOST: usize = 2048;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title made the thread behind `thread` (its handle) to run `start`
/// (`mudskipper-hle`'s `CreateThread`).
pub fn thread_made(thread: *mut std::ffi::c_void, start: usize) {
    #[cfg(windows)]
    {
        tag(thread as usize, Kind::Other);
        // SAFETY: a plain query of the title's new handle.
        let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread as _) };
        if id == 0 {
            return;
        }
        let (base, size) = crate::titlecalls::image();
        let in_image = base != 0 && start >= base && start - base < size;
        let mut starts = lock(&STARTS);
        starts.retain(|s| s.0 != id);
        if starts.len() < STARTS_MOST {
            starts.push((id, if in_image { start - base } else { start }, in_image));
        }
    }
    #[cfg(not(windows))]
    let _ = (thread, start);
}

/// Where thread `id` started, said.
fn start_of(id: u32) -> Option<String> {
    lock(&STARTS)
        .iter()
        .find(|s| s.0 == id)
        .map(|&(_, at, in_image)| if in_image { format!("started at title+{at:#x}") } else { format!("started at {at:#x}") })
}

// --- The frame's line ---

/// One thread's waits in a frame, as read ([`read`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Waits {
    pub(crate) id: u32,
    pub(crate) n: [u32; KINDS],
    pub(crate) ms: [f64; KINDS],
    pub(crate) longest_ms: [f64; KINDS],
    /// The objects waited for longest: object, kind, count, ms.
    pub(crate) top: Vec<(usize, Kind, u32, f64)>,
    pub(crate) waits: u32,
    pub(crate) slow: u32,
}

impl Waits {
    /// The time in waits, not counting spinning at fences (on the processor).
    fn off_ms(&self) -> f64 {
        (0..KINDS).filter(|&k| k != Kind::FenceSpin as usize).map(|k| self.ms[k]).sum()
    }
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

/// `slot`'s waits in frame `epoch`, begun `frame_at`, read `at` (a wait
/// going on counted up to `at`).
fn read(slot: &Slot, epoch: u64, at: u64, frame_at: u64) -> Waits {
    let mut w = Waits { id: slot.id.load(Relaxed), ..Default::default() };
    if slot.epoch.load(Relaxed) == epoch {
        for k in 0..KINDS {
            w.n[k] = slot.n[k].load(Relaxed);
            w.ms[k] = ms(slot.ns[k].load(Relaxed));
            w.longest_ms[k] = ms(slot.longest[k].load(Relaxed));
        }
        for o in &slot.top {
            let n = o.n.load(Relaxed);
            if let (true, Some(kind)) = (n > 0, Kind::of(u64::from(o.kind.load(Relaxed)))) {
                w.top.push((o.object.load(Relaxed), kind, n, ms(o.ns.load(Relaxed))));
            }
        }
        w.waits = slot.waits.load(Relaxed);
        w.slow = slot.slow.load(Relaxed);
    }
    let since = slot.since.load(Relaxed);
    if since != 0
        && let Some(kind) = Kind::of(u64::from(slot.now_kind.load(Relaxed)))
    {
        let k = kind as usize;
        let part = ms(at.saturating_sub(since.max(frame_at)));
        w.ms[k] += part;
        w.longest_ms[k] = w.longest_ms[k].max(ms(at.saturating_sub(since)));
        let object = slot.now_object.load(Relaxed);
        match w.top.iter_mut().find(|t| t.0 == object && t.1 == kind) {
            Some(t) => t.3 += part,
            None => w.top.push((object, kind, 0, part)),
        }
    }
    w.top.sort_by(|a, b| b.3.total_cmp(&a.3));
    w
}

/// What the line says of an object: `object` of `kind`, and of who set it
/// last (`setter`).
fn object_text(object: usize, kind: Kind, setter: &str) -> String {
    match kind {
        Kind::Present | Kind::FrameEvent | Kind::Io | Kind::OurCalls => {
            format!("our call: {}", crate::titlecalls::NAMES.get(object).copied().unwrap_or("?"))
        }
        _ if object & PLACE != 0 => format!("{} title+{:#x}", ONE[kind as usize], object & !PLACE),
        _ => format!("{} {object:#x}{setter}", ONE[kind as usize]),
    }
}

/// Marks an object that is a place in the title (a sleep's caller, as an
/// offset into its image), not a handle or an address.
const PLACE: usize = 1 << 62;

/// The object for a wait at `offset` into the title's image (a sleep's
/// caller).
pub fn place(offset: usize) -> usize {
    offset | PLACE
}

/// The busiest thread's part of the frame line: `who` it is, its `w`aits,
/// its time `off_ms` the processor; `setter` says who set an object last.
/// Pure.
pub(crate) fn text_of(w: &Waits, who: &str, off_ms: f64, setter: impl Fn(usize) -> String) -> String {
    let mut kinds: Vec<usize> = (0..KINDS).filter(|&k| w.n[k] > 0 || w.ms[k] >= 0.05).collect();
    kinds.sort_by(|&a, &b| w.ms[b].total_cmp(&w.ms[a]));
    let kinds: Vec<String> = kinds
        .iter()
        .map(|&k| format!("{} {:.1} ms ({}, the longest {:.1})", NAMES[k], w.ms[k], w.n[k], w.longest_ms[k]))
        .collect();
    let kinds = if kinds.is_empty() { "none".to_owned() } else { kinds.join(", ") };
    let top: Vec<String> = w
        .top
        .iter()
        .take(3)
        .filter(|t| t.3 >= 0.05)
        .map(|&(object, kind, n, ms)| format!("{} {ms:.1} ms ({n})", object_text(object, kind, &setter(object))))
        .collect();
    let top = if top.is_empty() { String::new() } else { format!("; the most: {}", top.join(", ")) };
    format!(
        "busiest's waits ({who}; {} of {} waits begun on the slow cores): {kinds}{top}; its time off the processor {off_ms:.1} ms, not in a wait seen {:.1}",
        w.slow,
        w.waits,
        off_ms - w.off_ms()
    )
}

/// The frame's busiest title thread (`crate::threadcpu`): its id, its time
/// on and off the processor, its role if it has one.
pub(crate) struct Busiest<'a> {
    pub(crate) id: u32,
    pub(crate) on_ms: f64,
    pub(crate) off_ms: f64,
    pub(crate) role: Option<&'a str>,
}

/// A second's sums for the log line ([`frame`]).
struct Second {
    began: Instant,
    frames: u32,
    busiest: [f64; KINDS],
    on: f64,
    off: f64,
    unseen: f64,
    all: [f64; KINDS],
    ids: Vec<(u32, u32)>,
    read_ms: f64,
    read_most: f64,
}

static SECOND: Mutex<Option<Second>> = Mutex::new(None);

/// For the frame line (`crate::threadcpu`, while F2 records): every title
/// thread's waits of the frame read, the next frame begun; the busiest's
/// part of the line (`None` without a busiest, or with the waits not stood
/// in for).
pub(crate) fn frame(busiest: Option<Busiest<'_>>) -> Option<String> {
    let began = Instant::now();
    let (epoch, at, frame_at) = (EPOCH.load(Relaxed), now(), FRAME_AT.load(Relaxed));
    let used = USED.load(Relaxed).min(SLOTS_MOST);
    let mut all = [0.0; KINDS];
    let mut theirs: Option<Waits> = None;
    for slot in &SLOTS[..used] {
        let id = slot.id.load(Relaxed);
        if id == 0 || (slot.epoch.load(Relaxed) != epoch && slot.since.load(Relaxed) == 0) {
            continue;
        }
        let w = read(slot, epoch, at, frame_at);
        for (sum, ms) in all.iter_mut().zip(w.ms) {
            *sum += ms;
        }
        if busiest.as_ref().is_some_and(|b| b.id == id) {
            theirs = Some(w);
        }
    }
    EPOCH.store(epoch + 1, Relaxed);
    FRAME_AT.store(at, Relaxed);
    if !hooked() {
        return None;
    }
    let busiest = busiest?;
    let w = theirs.unwrap_or_else(|| Waits { id: busiest.id, ..Default::default() });
    let who = who(busiest.id, busiest.role);
    let text = text_of(&w, &who, busiest.off_ms, |object| setter(object, used));
    let read_ms = began.elapsed().as_secs_f64() * 1e3;
    second(&w, &busiest, &all, read_ms);
    Some(text)
}

/// Who thread `id` is: its id, its role, where it started.
fn who(id: u32, role: Option<&str>) -> String {
    let mut who = format!("thread {id}");
    if let Some(role) = role {
        who.push_str(&format!(", the {role} thread"));
    }
    if let Some(start) = start_of(id) {
        who.push_str(&format!(", {start}"));
    }
    who
}

/// Who set `object` last, said after it: a title thread (with its share of
/// waits on the slow cores this frame), or none seen (ours or the system's).
fn setter(object: usize, used: usize) -> String {
    let (_, by) = meta_of(object);
    if by == 0 {
        return String::new();
    }
    let epoch = EPOCH.load(Relaxed).saturating_sub(1);
    let slow = SLOTS[..used].iter().rev().find(|s| s.id.load(Relaxed) == by).and_then(|s| {
        let waits = s.waits.load(Relaxed);
        (s.epoch.load(Relaxed) == epoch && waits > 0).then(|| format!(", {} of {waits} of its waits on the slow cores", s.slow.load(Relaxed)))
    });
    format!(" set last by thread {by}{}", slow.unwrap_or_default())
}

/// The second's sums, and its log line once a second has passed.
fn second(w: &Waits, busiest: &Busiest<'_>, all: &[f64; KINDS], read_ms: f64) {
    let mut second = lock(&SECOND);
    let s = second.get_or_insert_with(|| Second {
        began: Instant::now(),
        frames: 0,
        busiest: [0.0; KINDS],
        on: 0.0,
        off: 0.0,
        unseen: 0.0,
        all: [0.0; KINDS],
        ids: Vec::new(),
        read_ms: 0.0,
        read_most: 0.0,
    });
    s.frames += 1;
    for k in 0..KINDS {
        s.busiest[k] += w.ms[k];
        s.all[k] += all[k];
    }
    s.on += busiest.on_ms;
    s.off += busiest.off_ms;
    s.unseen += busiest.off_ms - w.off_ms();
    match s.ids.iter_mut().find(|i| i.0 == busiest.id) {
        Some(i) => i.1 += 1,
        None => s.ids.push((busiest.id, 1)),
    }
    s.read_ms += read_ms;
    s.read_most = s.read_most.max(read_ms);
    if s.began.elapsed() < Duration::from_secs(1) {
        return;
    }
    let s = second.take().expect("just filled");
    drop(second);
    tracing::info!("{}", second_text(&s));
}

/// The log line of a second. Pure.
fn second_text(s: &Second) -> String {
    let f = f64::from(s.frames.max(1));
    let kinds = |sums: &[f64; KINDS]| {
        let mut k: Vec<usize> = (0..KINDS).filter(|&k| sums[k] / f >= 0.05).collect();
        k.sort_by(|&a, &b| sums[b].total_cmp(&sums[a]));
        let k: Vec<String> = k.iter().map(|&k| format!("{} {:.1}", NAMES[k], sums[k] / f)).collect();
        if k.is_empty() { "none".to_owned() } else { k.join(", ") }
    };
    let mut ids = s.ids.clone();
    ids.sort_by_key(|i| std::cmp::Reverse(i.1));
    let ids: Vec<String> = ids.iter().take(4).map(|&(id, n)| format!("{} ({n})", who(id, None))).collect();
    format!(
        "the title's waits (F2, MUD_REC_TITLE_WAITS), a second of {} frames: the busiest thread by frames {}{}; its ms a frame: {:.1} on the processor, {:.1} off, in waits {}, not in a wait seen {:.1}; all the title's threads' waits, ms a frame: {}; reading them {:.3} ms a frame (the most {:.3})",
        s.frames,
        ids.join(", "),
        if s.ids.len() > 4 { format!(" and {} more", s.ids.len() - 4) } else { String::new() },
        s.on / f,
        s.off / f,
        kinds(&s.busiest),
        s.unseen / f,
        kinds(&s.all),
        s.read_ms / f,
        s.read_most,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn a_wait_counts_in_its_frame_and_one_across_the_end_is_split() {
        let s = Slot::new();
        s.began(10 * MS, Kind::Semaphore, 0x40, true, 1);
        assert_eq!(s.since.load(Relaxed), 10 * MS);
        s.ended(10 * MS, 13 * MS, Kind::Semaphore, 0x40, 1, 0);
        s.began(14 * MS, Kind::Event, 0x80, false, 1);
        // The frame ends at 20 ms with the event's wait going on: 6 ms of it
        // in this frame.
        let w = read(&s, 1, 20 * MS, 0);
        assert_eq!((w.n[Kind::Semaphore as usize], w.ms[Kind::Semaphore as usize]), (1, 3.0));
        assert_eq!((w.n[Kind::Event as usize], w.ms[Kind::Event as usize]), (0, 6.0));
        assert_eq!((w.waits, w.slow), (2, 1));
        assert_eq!(w.top[0], (0x80, Kind::Event, 0, 6.0));
        assert_eq!(w.top[1], (0x40, Kind::Semaphore, 1, 3.0));
        // It ends at 25 ms in the next frame (begun at 20): 5 ms there, the
        // longest 11; the frame before's counts are gone.
        s.ended(14 * MS, 25 * MS, Kind::Event, 0x80, 2, 20 * MS);
        let w = read(&s, 2, 30 * MS, 20 * MS);
        assert_eq!((w.n[Kind::Event as usize], w.ms[Kind::Event as usize], w.longest_ms[Kind::Event as usize]), (1, 5.0, 11.0));
        assert_eq!(w.n[Kind::Semaphore as usize], 0);
        assert_eq!((w.waits, w.slow), (0, 0), "begun in the frame before");
        // A slot of an earlier frame with nothing going on reads empty.
        assert_eq!(read(&s, 3, 40 * MS, 30 * MS).ms, [0.0; KINDS]);
    }

    #[test]
    fn the_objects_waited_for_longest_are_kept() {
        let s = Slot::new();
        for (i, ms) in [1u64, 2, 3, 4].iter().enumerate() {
            s.add(Kind::Semaphore, 0x100 + i * 4, ms * MS, ms * MS);
        }
        // A fifth, short: not kept; a long one takes the least's place.
        s.add(Kind::Event, 0x900, MS / 2, MS / 2);
        s.add(Kind::Event, 0xa00, 9 * MS, 9 * MS);
        // The same again adds to its own.
        s.add(Kind::Semaphore, 0x10c, MS, MS);
        let w = read(&s, 0, 0, 0);
        let kept: Vec<(usize, u32, f64)> = w.top.iter().map(|t| (t.0, t.2, t.3)).collect();
        assert_eq!(kept, vec![(0xa00, 1, 9.0), (0x10c, 2, 5.0), (0x108, 1, 3.0), (0x104, 1, 2.0)]);
        assert_eq!(w.n[Kind::Semaphore as usize], 5);
        assert!((w.ms[Kind::Semaphore as usize] - 11.0).abs() < 1e-9);
        assert_eq!(w.longest_ms[Kind::Event as usize], 9.0);
    }

    #[test]
    fn sleeps_close_together_in_the_fence_wait_count_the_spin_between() {
        let s = Slot::new();
        s.ended(MS, 2 * MS, Kind::Fence, 0x4fb0c27, 1, 0);
        // 0.5 ms spinning, then a sleep of 0.5 ms; then one 5 ms later: no
        // spin counted.
        s.ended(2 * MS + MS / 2, 3 * MS, Kind::Fence, 0x4fb0c27, 1, 0);
        s.ended(8 * MS, 9 * MS, Kind::Fence, 0x4fb0c27, 1, 0);
        let w = read(&s, 1, 10 * MS, 0);
        assert_eq!((w.n[Kind::Fence as usize], w.ms[Kind::Fence as usize]), (3, 2.5));
        assert_eq!((w.n[Kind::FenceSpin as usize], w.ms[Kind::FenceSpin as usize]), (1, 0.5));
        assert_eq!(w.off_ms(), 2.5, "spinning is on the processor");
    }

    #[test]
    fn handles_keep_their_kind_and_who_set_them() {
        arm_for_tests();
        let h = 0x7_7770_0000usize;
        assert_eq!(meta_of(h), (None, 0));
        tag(h, Kind::Semaphore);
        assert_eq!(meta_of(h), (Some(Kind::Semaphore), 0));
        signalled(h, Kind::Event);
        assert_eq!(meta_of(h), (Some(Kind::Semaphore), this_thread()), "made a semaphore, stays one");
        let e = 0x7_7770_0004usize;
        signalled(e, Kind::Event);
        assert_eq!(meta_of(e).0, Some(Kind::Event));
        // Made again: who set it is forgotten.
        tag(e, Kind::Fence);
        assert_eq!(meta_of(e), (Some(Kind::Fence), 0));
        // None, the process's and the thread's own handles are not kept.
        for none in [0usize, usize::MAX, usize::MAX - 1] {
            tag(none, Kind::Event);
            assert_eq!(meta_of(none), (None, 0));
        }
    }

    #[test]
    fn the_line_says_the_busiest_s_waits() {
        let mut w = Waits { id: 7, waits: 41, slow: 40, ..Default::default() };
        w.n[Kind::Semaphore as usize] = 40;
        w.ms[Kind::Semaphore as usize] = 6.12;
        w.longest_ms[Kind::Semaphore as usize] = 1.2;
        w.n[Kind::Present as usize] = 1;
        w.ms[Kind::Present as usize] = 2.0;
        w.longest_ms[Kind::Present as usize] = 2.0;
        w.n[Kind::FenceSpin as usize] = 3;
        w.ms[Kind::FenceSpin as usize] = 0.4;
        w.longest_ms[Kind::FenceSpin as usize] = 0.2;
        w.top = vec![(0x1a4, Kind::Semaphore, 30, 4.0), (crate::titlecalls::Call::Present as usize, Kind::Present, 1, 2.0)];
        let text = text_of(&w, "thread 7, started at title+0x10", 10.4, |o| if o == 0x1a4 { " set last by thread 9".into() } else { String::new() });
        assert_eq!(
            text,
            "busiest's waits (thread 7, started at title+0x10; 40 of 41 waits begun on the slow cores): semaphores 6.1 ms (40, the longest 1.2), \
             our present 2.0 ms (1, the longest 2.0), spinning at GPU fences 0.4 ms (3, the longest 0.2); the most: semaphore 0x1a4 set last by \
             thread 9 4.0 ms (30), our call: the present 2.0 ms (1); its time off the processor 10.4 ms, not in a wait seen 2.3"
        );
        let none = text_of(&Waits::default(), "thread 1", 3.0, |_| String::new());
        assert!(none.contains("): none; its time off the processor 3.0 ms, not in a wait seen 3.0"), "{none}");
        // A sleep's place in the title.
        assert_eq!(object_text(place(0x4fb0c27), Kind::Fence, ""), "GPU fence title+0x4fb0c27");
        assert_eq!(object_text(place(0x123456), Kind::Sleep, ""), "sleep at title+0x123456");
        assert_eq!(object_text(0x1a4, Kind::Fence, " set last by thread 3"), "GPU fence 0x1a4 set last by thread 3");
    }

    #[test]
    fn the_second_s_line_sums_its_frames() {
        let mut s = Second {
            began: Instant::now(),
            frames: 2,
            busiest: [0.0; KINDS],
            on: 32.0,
            off: 20.0,
            unseen: 4.0,
            all: [0.0; KINDS],
            ids: vec![(5, 1), (6, 1)],
            read_ms: 0.02,
            read_most: 0.015,
        };
        s.busiest[Kind::Semaphore as usize] = 12.0;
        s.all[Kind::Semaphore as usize] = 200.0;
        s.all[Kind::Lock as usize] = 0.02;
        let text = second_text(&s);
        assert!(text.contains("a second of 2 frames: the busiest thread by frames thread 5 (1), thread 6 (1);"), "{text}");
        assert!(text.contains("16.0 on the processor, 10.0 off, in waits semaphores 6.0, not in a wait seen 2.0;"), "{text}");
        assert!(text.contains("ms a frame: semaphores 100.0; reading them 0.010 ms a frame (the most 0.015)"), "{text}");
    }

    /// The cost of a counted wait on the waiting thread, and of the frame's
    /// reading with 100 threads' slots (measured 2026-12-14: printed with
    /// `--nocapture`).
    #[test]
    fn a_wait_and_the_frame_s_reading_are_cheap() {
        arm_for_tests();
        let n = 20_000u32;
        let began = Instant::now();
        for i in 0..n {
            let w = begin(Kind::Semaphore, 0x4000 + (i as usize % 8) * 4).expect("armed");
            end(w);
        }
        let us = began.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        println!("a counted wait: {us:.3} us");
        assert!(us < 5.0, "{us} us a wait");
        // 100 threads with waits of their own.
        let threads: Vec<_> = (0..100)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..10 {
                        timed(Kind::Event, 0x8000, || ());
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let id = this_thread();
        let began = Instant::now();
        let rounds = 200;
        let mut text = None;
        for _ in 0..rounds {
            text = frame(Some(Busiest { id, on_ms: 16.0, off_ms: 12.0, role: None }));
        }
        let us = began.elapsed().as_secs_f64() * 1e6 / f64::from(rounds);
        println!("the frame's reading with {} slots: {us:.1} us", USED.load(Relaxed).min(SLOTS_MOST));
        assert!(us < 100.0, "{us} us a frame");
        if hooked() {
            assert!(text.is_some_and(|t| t.starts_with(&format!("busiest's waits (thread {id}"))));
        }
    }
}
