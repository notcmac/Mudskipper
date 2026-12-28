//! `CMAC_THIN_HITCH_MS=<ms>`, a measurement only: what the threads that
//! translate the title's lists (`crate::list::thin`) did in a frame whose
//! submissions waited that long for them.
//!
//! Off unless set to a number above 0 (read once); with it off every hook
//! here is one load and a branch. With it on, each call a translating thread
//! makes of a stream is timed (one clock read a call), each chunk's time on
//! the clock and on a processor (the thread's cycle count) is kept by thread,
//! by list and by kind of call, each wait for a persistent table's lock is
//! timed, and each submission notes how long it translated itself and how
//! long it slept. At every present the frame's sums are taken; when its
//! submissions waited `<ms>` or more in all, they are said (at most
//! [`REPORTS`] times a run) and otherwise dropped.
//!
//! A watcher thread looks every few milliseconds at the submission under
//! way: once it has waited `<ms>`, it says what each of the layer's threads
//! has noted it waits for (`crate::stall`, no thread is stopped for that);
//! and with `CMAC_THIN_HITCH_STACKS=<n>` it prints every thread's stack as
//! well, for the first `<n>` such submissions (that stops each thread for a
//! moment and lengthens the hitch it looks at).
//!
//! Time "on a processor" is the thread's cycle count over the processor's
//! cycle rate as measured since the start: where a thread's time on the
//! clock is far above it, the thread stood blocked or was not scheduled.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The kinds of call a stream holds, at most (`crate::list::thin`'s numbers).
pub(crate) const OPS: usize = 64;
/// A lane per translating thread and one for every other thread.
const LANES: usize = 33;
/// A single call from which it is said on its own, in nanoseconds.
const SLOW_NS: u64 = 1_000_000;
/// The most single calls kept in a frame, and said.
const SLOW_MOST: usize = 24;
/// The most reports in a run.
const REPORTS: u32 = 40;

/// `CMAC_THIN_HITCH_MS` in microseconds (0: off).
pub(crate) fn threshold_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| {
        let us = std::env::var("CMAC_THIN_HITCH_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).saturating_mul(1000);
        if us != 0 {
            let _ = EPOCH.set((Instant::now(), tsc()));
            let stacks = std::env::var("CMAC_THIN_HITCH_STACKS").ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
            tracing::info!(
                "thin hitch (CMAC_THIN_HITCH_MS): frames whose submissions wait {} ms or more for list translation are \
                 said, with what the translating threads did; every thread's stack at the first {stacks} of them \
                 (CMAC_THIN_HITCH_STACKS)",
                us / 1000
            );
            let watcher = std::thread::Builder::new().name("cmac-thin-hitch".into()).spawn(move || watch(us, stacks));
            if let Err(e) = watcher {
                tracing::warn!("thin hitch: no thread to look at a waiting submission ({e})");
            }
        }
        us
    })
}

/// Whether the measurement is on.
#[inline]
pub(crate) fn on() -> bool {
    threshold_us() != 0
}

/// When the measurement began, and the processor's cycle count then.
static EPOCH: OnceLock<(Instant, u64)> = OnceLock::new();

#[allow(unused_unsafe)]
fn tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: the instruction reads a counter and nothing else.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

/// Microseconds since the measurement began, never 0.
fn micros() -> u64 {
    EPOCH.get().map_or(1, |(t, _)| t.elapsed().as_micros() as u64 + 1)
}

/// The processor's cycles in a millisecond, as measured since the start.
fn cycles_per_ms() -> f64 {
    let Some((t, c)) = EPOCH.get() else { return 0.0 };
    let ms = t.elapsed().as_secs_f64() * 1e3;
    if ms < 1.0 { 0.0 } else { tsc().wrapping_sub(*c) as f64 / ms }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> *mut core::ffi::c_void;
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
    fn K32GetProcessMemoryInfo(process: *mut core::ffi::c_void, counters: *mut MemoryCounters, size: u32) -> i32;
}

/// `PROCESS_MEMORY_COUNTERS`.
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    cb: u32,
    page_faults: u32,
    rest: [usize; 8],
}

/// This thread's cycles on a processor so far.
pub(crate) fn thread_cycles() -> u64 {
    #[cfg(windows)]
    {
        let mut cycles = 0u64;
        // SAFETY: the current thread's pseudo handle and a place for the count.
        unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
        cycles
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The process's page faults so far (soft ones included).
fn page_faults() -> u32 {
    #[cfg(windows)]
    {
        let mut c = MemoryCounters { cb: size_of::<MemoryCounters>() as u32, ..Default::default() };
        // SAFETY: our own process and a structure of the size said.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        c.page_faults
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// The names of the kinds of call, by number, and which of them draw or
/// dispatch (told once by `crate::list::thin`).
static NAMES: OnceLock<(Vec<&'static str>, u64)> = OnceLock::new();

/// The kinds of call are named `names`, by number.
pub(crate) fn names(names: Vec<&'static str>) {
    let draws = names
        .iter()
        .enumerate()
        .take(OPS)
        .filter(|(_, n)| n.starts_with("DRAW") || n.starts_with("DISPATCH") || n.starts_with("EXECUTE"))
        .fold(0u64, |mask, (i, _)| mask | 1 << i);
    let _ = NAMES.set((names, draws));
}

fn name(op: usize) -> &'static str {
    NAMES.get().and_then(|(n, _)| n.get(op).copied()).unwrap_or("?")
}

thread_local! {
    /// Nanoseconds this thread waited for a persistent table's lock since
    /// its last chunk ended, and the waits.
    static TABLE_WAIT: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// This thread waited since `since` for a persistent table's lock.
pub(crate) fn table_waited(since: Instant) {
    let ns = since.elapsed().as_nanos() as u64;
    TABLE_WAIT.set({
        let (sum, n) = TABLE_WAIT.get();
        (sum + ns, n + 1)
    });
}

/// The parts of a translated call that are timed on their own (for the
/// calls said singly): a draw's or dispatch's whole bind, and inside it the
/// setting of heaps, root signature and pipeline, the tables' lists and the
/// title memory read by address; the driver's draw or dispatch call; what
/// follows a dispatch. And, wherever they run (inside the others too): the
/// bringing of a copy of title memory up to date, the making of a host
/// texture.
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Part {
    Bind,
    SetHeaps,
    Tables,
    Memory,
    Call,
    After,
    Refresh,
    Texture,
    HeapPass,
    HeapLooks,
    Container,
    // (Host 6, 2026-12-18: the setting split, and a draw's parts.)
    SetRoot,
    SetPipeline,
    KeepPipeline,
    Prepare,
    Inputs,
    Targets,
    // (2026-12-18: an indirect execution's part before its bind.)
    Record,
}
const PARTS: usize = 18;
const PART_NAMES: [&str; PARTS] = [
    "bind",
    "of bind: SetDescriptorHeaps",
    "of bind: tables' lists",
    "of bind: title memory by address",
    "driver's draw/dispatch call",
    "after the dispatch",
    "anywhere: copies of title memory brought up to date",
    "anywhere: host textures made",
    "anywhere: the frame's pass over the view heap's buffer views (State::heap_buffers)",
    "of that pass: looking at the slots named",
    "anywhere: shader containers read back from disk",
    "of bind: root signature",
    "of bind: SetPipelineState",
    "of bind: pipeline kept for the list",
    "a draw's preparing (holds its bind)",
    "of preparing: vertex and index buffers",
    "of preparing: targets",
    "an indirect execution's records found, brought up to date and clamped",
];

/// Shader containers read back from disk since the last present
/// (`crate::pipeline`'s): how many, their nanoseconds.
static CONTAINERS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A shader container was read back from disk in `ns` nanoseconds.
pub(crate) fn container_read(ns: u64) {
    if on() {
        CONTAINERS[0].fetch_add(1, Relaxed);
        CONTAINERS[1].fetch_add(ns, Relaxed);
    }
}

/// The passes over the view heap's buffer views since the last present:
/// how many, their nanoseconds, the views they looked at, the copies they
/// asked up to date, and how many of them looked at every slot of the heap.
/// (Its own counts: the periodic line takes `crate::draw`'s.)
static HEAP_PASSES: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A pass over the view heap's buffer views (`crate::draw`'s) looked at
/// `views` slots and asked `copies` copies up to date; `all`: it looked at
/// every slot of the heap.
pub(crate) fn heap_pass_looked(views: usize, copies: usize, all: bool) {
    if on() {
        HEAP_PASSES[2].fetch_add(views as u64, Relaxed);
        HEAP_PASSES[3].fetch_add(copies as u64, Relaxed);
        HEAP_PASSES[4].fetch_add(u64::from(all), Relaxed);
    }
}

/// Those counts, taken.
fn heap_passes() -> [u64; 5] {
    [0, 1, 2, 3, 4].map(|i| HEAP_PASSES[i].swap(0, Relaxed))
}

thread_local! {
    /// Nanoseconds in each part since this thread's call began.
    static PART_NS: std::cell::Cell<[u64; PARTS]> = const { std::cell::Cell::new([0; PARTS]) };
}

/// A part of a call under way, timed until dropped.
pub(crate) struct Timed(Part, Instant);

/// Times `part` of the call this thread translates until the value is
/// dropped; nothing with the measurement off.
#[inline]
pub(crate) fn part(part: Part) -> Option<Timed> {
    on().then(|| Timed(part, Instant::now()))
}

impl Drop for Timed {
    fn drop(&mut self) {
        let ns = self.1.elapsed().as_nanos() as u64;
        if matches!(self.0, Part::HeapPass) {
            HEAP_PASSES[0].fetch_add(1, Relaxed);
            HEAP_PASSES[1].fetch_add(ns, Relaxed);
        }
        let mut parts = PART_NS.get();
        parts[self.0 as usize] += ns;
        PART_NS.set(parts);
    }
}

/// One chunk of a stream being translated, on the translating thread's
/// stack.
pub(crate) struct Chunk {
    began: Instant,
    cycles: u64,
    /// The call under way and when it began.
    last: Option<(usize, Instant)>,
    /// Per kind of call: calls, nanoseconds, the longest.
    ops: [(u32, u64, u64); OPS],
    slow: [(usize, u64, [u64; PARTS]); 4],
    slow_n: usize,
    /// The parts of all its calls, nanoseconds (for its list's line).
    parts: [u64; PARTS],
}

impl Chunk {
    pub(crate) fn begin() -> Chunk {
        PART_NS.set([0; PARTS]);
        Chunk {
            began: Instant::now(),
            cycles: thread_cycles(),
            last: None,
            ops: [(0, 0, 0); OPS],
            slow: [(0, 0, [0; PARTS]); 4],
            slow_n: 0,
            parts: [0; PARTS],
        }
    }

    fn close(&mut self, now: Instant) {
        if let Some((op, since)) = self.last.take() {
            let ns = now.saturating_duration_since(since).as_nanos() as u64;
            let o = &mut self.ops[op];
            *o = (o.0 + 1, o.1 + ns, o.2.max(ns));
            let parts = PART_NS.get();
            for (sum, part) in self.parts.iter_mut().zip(parts) {
                *sum += part;
            }
            if ns >= SLOW_NS {
                if self.slow_n < self.slow.len() {
                    self.slow[self.slow_n] = (op, ns, parts);
                    self.slow_n += 1;
                } else if let Some(least) = self.slow.iter_mut().min_by_key(|s| s.1)
                    && least.1 < ns
                {
                    *least = (op, ns, parts);
                }
            }
            PART_NS.set([0; PARTS]);
        }
    }

    /// A call of kind `op` begins (the one before it has ended).
    #[inline]
    pub(crate) fn op(&mut self, op: u64) {
        let now = Instant::now();
        self.close(now);
        self.last = Some(((op as usize).min(OPS - 1), now));
    }

    /// The chunk is translated: on translating thread `lane` (`LANES - 1`
    /// and above: another thread), for the list of ours at `list`.
    pub(crate) fn end(mut self, lane: usize, list: usize) {
        let now = Instant::now();
        self.close(now);
        let wall = now.saturating_duration_since(self.began).as_nanos() as u64;
        let cycles = thread_cycles().wrapping_sub(self.cycles);
        let (table_ns, table_waits) = TABLE_WAIT.replace((0, 0));
        let draws_mask = NAMES.get().map_or(0, |(_, d)| *d);
        let (mut calls, mut draws) = (0u64, 0u64);
        for (i, o) in self.ops.iter().enumerate() {
            calls += u64::from(o.0);
            if draws_mask >> i & 1 != 0 {
                draws += u64::from(o.0);
            }
        }
        let lane = lane.min(LANES - 1);
        let at = micros();
        let mut frame = frame();
        let f = frame.get_or_insert_with(Frame::new);
        let l = &mut f.lanes[lane];
        l.wall_ns += wall;
        l.cycles += cycles;
        l.chunks += 1;
        l.calls += calls;
        l.draws += draws;
        l.longest_ns = l.longest_ns.max(wall);
        l.table_ns += table_ns;
        l.table_waits += table_waits;
        for (sum, o) in f.ops.iter_mut().zip(&self.ops) {
            *sum = (sum.0 + u64::from(o.0), sum.1 + o.1, sum.2.max(o.2));
        }
        let s = f.lists.entry(list).or_insert_with(|| ListStat { first_us: at.saturating_sub(wall / 1000), ..Default::default() });
        s.ns += wall;
        s.cycles += cycles;
        s.calls += calls;
        s.draws += draws;
        s.chunks += 1;
        s.lanes |= 1 << lane;
        // (Its calls by kind and their parts, for the line of the lists that took longest.)
        if s.ops.is_empty() {
            s.ops.resize(OPS, (0, 0));
        }
        for (sum, o) in s.ops.iter_mut().zip(&self.ops) {
            *sum = (sum.0 + o.0, sum.1 + o.1);
        }
        for (sum, part) in s.parts.iter_mut().zip(self.parts) {
            *sum += part;
        }
        s.last_us = at;
        for &(op, ns, parts) in &self.slow[..self.slow_n] {
            if f.slow.len() < SLOW_MOST {
                f.slow.push(Slow { op, ns, lane, list, at_us: at, parts });
            } else if let Some(least) = f.slow.iter_mut().min_by_key(|s| s.ns)
                && least.ns < ns
            {
                *least = Slow { op, ns, lane, list, at_us: at, parts };
            }
        }
    }
}

#[derive(Default, Clone, Copy)]
struct LaneStat {
    wall_ns: u64,
    cycles: u64,
    chunks: u64,
    calls: u64,
    draws: u64,
    longest_ns: u64,
    table_ns: u64,
    table_waits: u64,
}

#[derive(Default)]
struct ListStat {
    ns: u64,
    cycles: u64,
    calls: u64,
    draws: u64,
    chunks: u64,
    lanes: u64,
    first_us: u64,
    last_us: u64,
    /// Per kind of call (empty, or [`OPS`] long): calls, nanoseconds.
    ops: Vec<(u32, u64)>,
    /// The parts of its calls, nanoseconds ([`Part`]; they overlap as in a
    /// slow call's).
    parts: [u64; PARTS],
}

struct Slow {
    op: usize,
    ns: u64,
    lane: usize,
    list: usize,
    at_us: u64,
    parts: [u64; PARTS],
}

/// One submission's wait for its lists (`crate::list::thin::submitted`).
#[derive(Default, Clone, Copy)]
pub(crate) struct Submission {
    /// When it began ([`micros`]).
    pub(crate) at_us: u64,
    pub(crate) lists: u32,
    /// Of them, those not translated to their end when it began.
    pub(crate) pending: u32,
    pub(crate) waited_us: u64,
    /// Translating lists itself, and those lists.
    pub(crate) inline_us: u64,
    pub(crate) inline_lists: u32,
    /// Asleep until a translating thread moved, the sleeps, those that ended
    /// by their time, and of those the ones that found the list done.
    pub(crate) asleep_us: u64,
    pub(crate) sleeps: u32,
    pub(crate) timeouts: u32,
    pub(crate) done_at_timeout: u32,
}

struct Frame {
    began_us: u64,
    faults: u32,
    lanes: [LaneStat; LANES],
    ops: [(u64, u64, u64); OPS],
    lists: HashMap<usize, ListStat>,
    slow: Vec<Slow>,
    submissions: Vec<Submission>,
    /// Waits of other callers for a list's stream so far (a method not
    /// written down): how many, microseconds.
    external: (u64, u64),
    /// Host objects made in the frame, by kind (`crate::made`).
    made: Vec<(&'static str, u32)>,
    rewrites: Rewrites,
}

impl Frame {
    fn new() -> Frame {
        Frame {
            began_us: micros(),
            faults: page_faults(),
            lanes: [LaneStat::default(); LANES],
            ops: [(0, 0, 0); OPS],
            lists: HashMap::new(),
            slow: Vec::new(),
            submissions: Vec::new(),
            external: (0, 0),
            made: Vec::new(),
            rewrites: Rewrites::default(),
        }
    }
}

static FRAME: Mutex<Option<Frame>> = Mutex::new(None);

fn frame() -> std::sync::MutexGuard<'static, Option<Frame>> {
    FRAME.lock().unwrap_or_else(|e| e.into_inner())
}

/// When the submission under way began ([`micros`]; 0: none), for the
/// watcher.
static SUBMITTING: AtomicU64 = AtomicU64::new(0);

/// A submission begins to wait for its lists: when ([`micros`]), and
/// whether it is the one the watcher looks at.
pub(crate) fn submission_begins() -> (u64, bool) {
    let at = micros();
    (at, SUBMITTING.compare_exchange(0, at, Relaxed, Relaxed).is_ok())
}

/// That submission has its lists.
pub(crate) fn submission_ends(watched: bool, s: Submission) {
    if watched {
        SUBMITTING.store(0, Relaxed);
    }
    if s.pending == 0 && s.waited_us < 100 {
        return;
    }
    let mut frame = frame();
    let f = frame.get_or_insert_with(Frame::new);
    if f.submissions.len() < 64 {
        f.submissions.push(s);
    }
}

thread_local! {
    /// The rewrite of persistent tables under way on this thread: when its
    /// first lock was asked for, the nanoseconds it waited for locks, the
    /// tables it locked.
    static REWRITE: std::cell::Cell<Option<(Instant, u64, u32)>> = const { std::cell::Cell::new(None) };
}

/// This thread, rewriting, asked at `since` for a persistent table's locks
/// and has them now (`crate::list::thin::table_writing`).
pub(crate) fn rewrite_locked(since: Instant) {
    let ns = since.elapsed().as_nanos() as u64;
    REWRITE.set(Some(match REWRITE.get() {
        Some((began, waited, tables)) => (began, waited + ns, tables + 1),
        None => (since, ns, 1),
    }));
}

/// This thread's rewrite has ended and let its tables' locks go.
pub(crate) fn rewrite_ended() {
    let Some((began, waited, tables)) = REWRITE.take() else { return };
    let whole = began.elapsed().as_nanos() as u64;
    let mut frame = frame();
    let f = frame.get_or_insert_with(Frame::new);
    let r = &mut f.rewrites;
    *r = Rewrites {
        count: r.count + 1,
        tables: r.tables + u64::from(tables),
        waited_ns: r.waited_ns + waited,
        whole_ns: r.whole_ns + whole,
        longest_ns: r.longest_ns.max(whole),
    };
}

/// The rewrites of persistent tables that ended in a frame.
#[derive(Default, Clone, Copy)]
struct Rewrites {
    count: u64,
    tables: u64,
    /// Waiting for the tables' locks (for draws being translated to leave).
    waited_ns: u64,
    /// From the first lock asked for to the rewrite's end, and the longest.
    whole_ns: u64,
    longest_ns: u64,
}

/// A host object of kind `what` was made (`crate::made`): counted in the
/// frame.
pub(crate) fn made(what: &'static str) {
    let mut frame = frame();
    let f = frame.get_or_insert_with(Frame::new);
    match f.made.iter_mut().find(|m| m.0 == what) {
        Some(m) => m.1 += 1,
        None => f.made.push((what, 1)),
    }
}

/// A caller other than a submission waited `us` microseconds for a list's
/// stream so far.
pub(crate) fn external_waited(us: u64) {
    let mut frame = frame();
    let f = frame.get_or_insert_with(Frame::new);
    f.external = (f.external.0 + 1, f.external.1 + us);
}

/// The watcher: says what the layer's threads wait for once a submission
/// has waited `us` microseconds, and prints every thread's stack at the
/// first `stacks` of them.
fn watch(us: u64, stacks: u32) {
    let (mut said_for, mut said, mut dumped) = (0u64, 0u32, 0u32);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(3));
        let since = SUBMITTING.load(Relaxed);
        if since == 0 || since == said_for {
            continue;
        }
        let waited = micros().saturating_sub(since);
        if waited < us || said >= REPORTS {
            continue;
        }
        said_for = since;
        said += 1;
        WATCHED.store(true, Relaxed);
        crate::stall::say_waits(&format!(
            "thin hitch: a submission has waited {:.1} ms for list translation and still waits",
            waited as f64 / 1e3
        ));
        if dumped < stacks {
            dumped += 1;
            tracing::warn!("thin hitch: every thread's stack follows ({dumped} of {stacks}, CMAC_THIN_HITCH_STACKS)");
            if !crate::stall::dump_stacks_now() {
                tracing::warn!("thin hitch: nothing to print stacks with in this build");
            }
        }
    }
}

// 2026-12-18. `CMAC_TICK_HITCH_MS`, a measurement of its own (it needs no `CMAC_THIN_HITCH_MS`).
// The rig's longest frames in the world (92 to 168 ms) hold none of the layer's sums: the title
// begins no game tick for that long, and nothing said what its threads were in meanwhile.

/// When the tick measurement began.
static TICK_EPOCH: OnceLock<Instant> = OnceLock::new();
/// When the title's last game tick began (microseconds since [`TICK_EPOCH`], never 0; 0: none
/// yet), and how long after the one before it (0: the first).
static TICKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The tick ([`TICKED`]'s time) after which the watcher said the title begins none.
static TICK_SAID: AtomicU64 = AtomicU64::new(0);

/// `CMAC_TICK_HITCH_MS` in microseconds (0, unset or not a number: off; read once). With it,
/// once the title has begun no game tick for that long after ticks that came sooner, the
/// watcher says what each of the layer's threads has noted it waits for and the state of its
/// locks (`crate::stall::say_waits`, which stops no thread), and at the first
/// `CMAC_TICK_HITCH_STACKS=<n>` of them (0 unset) prints every thread's stack as the stall
/// watcher does: that stops the threads for the print, so the hitch it is taken in is longer
/// than it would have been. When the late tick comes its lateness is said too. At most
/// [`REPORTS`] in a run. Nothing else changes: no tick, sleep or wait is moved.
fn tick_threshold_us() -> u64 {
    static US: OnceLock<u64> = OnceLock::new();
    *US.get_or_init(|| {
        let us = std::env::var("CMAC_TICK_HITCH_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).saturating_mul(1000);
        if us != 0 {
            let _ = TICK_EPOCH.set(Instant::now());
            let stacks = std::env::var("CMAC_TICK_HITCH_STACKS").ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
            tracing::info!(
                "tick hitch (CMAC_TICK_HITCH_MS): said once the title has begun no game tick for {} ms, with what the \
                 layer's threads wait for; every thread's stack at the first {stacks} of them (CMAC_TICK_HITCH_STACKS)",
                us / 1000
            );
            let watcher = std::thread::Builder::new().name("cmac-tick-hitch".into()).spawn(move || watch_ticks(us, stacks));
            if let Err(e) = watcher {
                tracing::warn!("tick hitch: no thread to look at a late game tick ({e})");
            }
        }
        us
    })
}

/// Microseconds since the tick measurement began, never 0.
fn tick_micros() -> u64 {
    TICK_EPOCH.get().map_or(1, |t| t.elapsed().as_micros() as u64 + 1)
}

/// The title's update thread is about to run a game tick (`crate::frametrace::tick`): its time
/// for the watcher, and its lateness said if the watcher spoke of the wait for it.
pub(crate) fn ticked() {
    if tick_threshold_us() == 0 {
        return;
    }
    let now = tick_micros();
    let before = TICKED[0].swap(now, Relaxed);
    let gap = if before == 0 { 0 } else { now.saturating_sub(before) };
    TICKED[1].store(gap, Relaxed);
    if before != 0 && TICK_SAID.load(Relaxed) == before {
        tracing::warn!("tick hitch: the game tick began {:.1} ms after the one before (CMAC_TICK_HITCH_MS)", gap as f64 / 1e3);
    }
}

/// Whether the watcher speaks of a tick `waited` microseconds late: at the threshold `us` or
/// past it, and only after a tick that came sooner than that after its own (`gap`, 0 for the
/// first): a title that was ticking, not one that loads or shows a menu.
fn tick_is_late(waited: u64, gap: u64, us: u64) -> bool {
    waited >= us && gap != 0 && gap < us
}

/// The ticks' watcher: see [`tick_threshold_us`].
fn watch_ticks(us: u64, stacks: u32) {
    let (mut looked_at, mut said, mut dumped) = (0u64, 0u32, 0u32);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(3));
        let last = TICKED[0].load(Relaxed);
        if last == 0 || last == looked_at || said >= REPORTS {
            continue;
        }
        let waited = tick_micros().saturating_sub(last);
        if waited < us {
            continue;
        }
        // (Once for a tick, late or not: the next look is at the next tick.)
        looked_at = last;
        if !tick_is_late(waited, TICKED[1].load(Relaxed), us) {
            continue;
        }
        said += 1;
        TICK_SAID.store(last, Relaxed);
        crate::stall::say_waits(&format!(
            "tick hitch: the title has begun no game tick for {:.1} ms and still has not (CMAC_TICK_HITCH_MS)",
            waited as f64 / 1e3
        ));
        if dumped < stacks {
            dumped += 1;
            tracing::warn!("tick hitch: every thread's stack follows ({dumped} of {stacks}, CMAC_TICK_HITCH_STACKS)");
            if !crate::stall::dump_stacks_now() {
                tracing::warn!("tick hitch: nothing to print stacks with in this build");
            }
        }
    }
}

/// The watcher said something of a submission of this frame.
static WATCHED: AtomicBool = AtomicBool::new(false);
static SAID: AtomicU32 = AtomicU32::new(0);

/// A present, `dt_us` after the one before: the frame's sums are taken, and
/// said if its submissions waited the threshold or more.
pub(crate) fn present(dt_us: u64) {
    let threshold = threshold_us();
    if threshold == 0 {
        return;
    }
    let next = Frame::new();
    let faults_now = next.faults;
    let heap = heap_passes();
    let containers = [0, 1].map(|i| CONTAINERS[i].swap(0, Relaxed));
    let Some(f) = frame().replace(next) else { return };
    let watched = WATCHED.swap(false, Relaxed);
    let waited: u64 = f.submissions.iter().map(|s| s.waited_us).sum();
    if waited < threshold || SAID.fetch_add(1, Relaxed) >= REPORTS {
        return;
    }
    let ms = |us: u64| us as f64 / 1e3;
    let nms = |ns: u64| ns as f64 / 1e6;
    let per_ms = cycles_per_ms();
    let cpu_ms = |cycles: u64| if per_ms > 0.0 { cycles as f64 / per_ms } else { -1.0 };
    let sum = |get: fn(&Submission) -> u64| f.submissions.iter().map(get).sum::<u64>();
    let lane_name = |lane: usize| if lane >= LANES - 1 { "callers".to_string() } else { format!("list-{lane}") };
    let all_draws: u64 = f.lanes.iter().map(|l| l.draws).sum();
    tracing::warn!(
        "thin hitch (CMAC_THIN_HITCH_MS): a frame of {:.1} ms in which {} submissions waited {:.1} ms for list translation; \
         of that the submitting threads translated lists themselves {:.1} ms ({} lists) and slept {:.1} ms in {} sleeps \
         for translating threads ({} sleeps ended by their time, {} of them with the list found done: a wake-up that \
         did not come); {} draws and dispatches translated in the frame in {} lists; other callers waited {:.1} ms in {} \
         waits for a list's stream; page faults of the process in the frame {}; pipelines being made now {}; the watcher \
         saw it under way: {}",
        ms(dt_us),
        f.submissions.len(),
        ms(waited),
        ms(sum(|s| s.inline_us)),
        sum(|s| u64::from(s.inline_lists)),
        ms(sum(|s| s.asleep_us)),
        sum(|s| u64::from(s.sleeps)),
        sum(|s| u64::from(s.timeouts)),
        sum(|s| u64::from(s.done_at_timeout)),
        all_draws,
        f.lists.len(),
        ms(f.external.1),
        f.external.0,
        faults_now.wrapping_sub(f.faults),
        crate::pipeline::making(),
        watched,
    );
    let made: Vec<String> = f.made.iter().map(|(what, n)| format!("{what} {n}")).collect();
    tracing::warn!(
        "thin hitch: host objects made in the frame (each can be a wait in the driver): {}",
        if made.is_empty() { "none".to_string() } else { made.join("; ") }
    );
    tracing::warn!(
        "thin hitch: passes over the view heap's buffer views that ended in the frame (for programs that pick buffers \
         by an index they compute; the first such draw or dispatch of a frame makes it): {} taking {:.2} ms, {} views \
         looked at, {} copies asked up to date, {} of the passes over every slot of the heap",
        heap[0],
        nms(heap[1]),
        heap[2],
        heap[3],
        heap[4],
    );
    tracing::warn!(
        "thin hitch: shader containers read back from disk in the frame (a compute pipeline's first dispatch asks for \
         its own): {} taking {:.2} ms",
        containers[0],
        nms(containers[1]),
    );
    let r = f.rewrites;
    tracing::warn!(
        "thin hitch: persistent tables rewritten by title threads in the frame: {} rewrites of {} tables; they waited \
         {:.2} ms for the tables' locks (for draws being translated to leave them) and lasted {:.2} ms from the first \
         lock asked for to the end (the longest {:.2} ms); a draw of such a table waits that long",
        r.count,
        r.tables,
        nms(r.waited_ns),
        nms(r.whole_ns),
        nms(r.longest_ns),
    );
    let lanes: Vec<String> = f
        .lanes
        .iter()
        .enumerate()
        .filter(|(_, l)| l.chunks != 0)
        .map(|(i, l)| {
            format!(
                "{} {:.1}/{:.1}/{}/{}/{}/{:.1}/{:.2} in {}",
                lane_name(i),
                nms(l.wall_ns),
                cpu_ms(l.cycles),
                l.chunks,
                l.calls,
                l.draws,
                nms(l.longest_ns),
                nms(l.table_ns),
                l.table_waits,
            )
        })
        .collect();
    tracing::warn!(
        "thin hitch: translating threads in the frame, as ms translating on the clock / of that on a processor / chunks / \
         calls / draws and dispatches / longest chunk ms / ms waiting for a persistent table's lock in so many waits: {}",
        lanes.join("; ")
    );
    let mut ops: Vec<(usize, (u64, u64, u64))> = f.ops.iter().copied().enumerate().filter(|(_, o)| o.0 != 0).collect();
    ops.sort_unstable_by_key(|(_, o)| std::cmp::Reverse(o.1));
    let ops: Vec<String> = ops
        .iter()
        .take(12)
        .map(|(i, o)| format!("{} {} calls {:.2} ms, longest {:.2} ms", name(*i), o.0, nms(o.1), nms(o.2)))
        .collect();
    tracing::warn!("thin hitch: the calls translated, by kind, the heaviest first: {}", ops.join("; "));
    let mut lists: Vec<(&usize, &ListStat)> = f.lists.iter().collect();
    lists.sort_unstable_by_key(|(_, s)| std::cmp::Reverse(s.ns));
    let rel = |at: u64| ms(at.saturating_sub(f.began_us));
    let lists: Vec<String> = lists
        .iter()
        .take(8)
        .map(|(list, s)| {
            let on: Vec<String> = (0..LANES).filter(|i| s.lanes >> i & 1 != 0).map(lane_name).collect();
            // A list of 5 ms or more: its heaviest kinds of call, and the parts of its calls of
            // half a millisecond or more in all (what makes one list cost several times another).
            let what = if s.ns >= 5_000_000 {
                let mut kinds: Vec<(usize, (u32, u64))> = s.ops.iter().copied().enumerate().filter(|(_, o)| o.0 != 0).collect();
                kinds.sort_unstable_by_key(|(_, o)| std::cmp::Reverse(o.1));
                let kinds: Vec<String> =
                    kinds.iter().take(4).map(|(i, o)| format!("{} {} calls {:.2} ms", name(*i), o.0, nms(o.1))).collect();
                let parts: Vec<String> = s
                    .parts
                    .iter()
                    .zip(PART_NAMES)
                    .filter(|(ns, _)| **ns >= 500_000)
                    .map(|(ns, what)| format!("{what} {:.2}", nms(*ns)))
                    .collect();
                format!(", its heaviest calls: {}, of them in ms [{}]", kinds.join(", "), parts.join(", "))
            } else {
                String::new()
            };
            format!(
                "list {:#x}: {:.1} ms on the clock, {:.1} on a processor, {} calls, {} draws and dispatches, {} chunks, on {}, \
                 from {:.1} to {:.1} ms into the frame{what}",
                **list,
                nms(s.ns),
                cpu_ms(s.cycles),
                s.calls,
                s.draws,
                s.chunks,
                on.join("+"),
                rel(s.first_us),
                rel(s.last_us),
            )
        })
        .collect();
    tracing::warn!("thin hitch: the lists that took longest to translate: {}", lists.join("; "));
    let mut slow = f.slow;
    slow.sort_unstable_by_key(|s| std::cmp::Reverse(s.ns));
    if !slow.is_empty() {
        let slow: Vec<String> = slow
            .iter()
            .map(|s| {
                let parts: Vec<String> = s
                    .parts
                    .iter()
                    .zip(PART_NAMES)
                    .filter(|(ns, _)| **ns >= 100_000)
                    .map(|(ns, what)| format!("{what} {:.2}", nms(*ns)))
                    .collect();
                format!(
                    "{} {:.2} ms on {} in list {:#x}, its chunk ended {:.1} ms into the frame, of it in ms [{}]",
                    name(s.op),
                    nms(s.ns),
                    lane_name(s.lane),
                    s.list,
                    rel(s.at_us),
                    parts.join(", ")
                )
            })
            .collect();
        tracing::warn!("thin hitch: single calls of {} ms or more, the longest first: {}", SLOW_NS / 1_000_000, slow.join("; "));
    }
    let subs: Vec<String> = f
        .submissions
        .iter()
        .filter(|s| s.waited_us >= 1000)
        .map(|s| {
            format!(
                "at {:.1} ms: {} lists, {} not yet translated, waited {:.1} ms (translating {} itself {:.1}, asleep {:.1} in {})",
                rel(s.at_us),
                s.lists,
                s.pending,
                ms(s.waited_us),
                s.inline_lists,
                ms(s.inline_us),
                ms(s.asleep_us),
                s.sleeps
            )
        })
        .collect();
    tracing::warn!("thin hitch: the submissions that waited a millisecond or more: {}", subs.join("; "));
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-18, `CMAC_TICK_HITCH_MS`.
    #[test]
    fn a_late_tick_is_said_only_after_ticks_that_came_sooner() {
        // 60 ms threshold: late from 60 ms on, after a tick 17 ms after its own.
        assert!(!tick_is_late(59_999, 17_000, 60_000));
        assert!(tick_is_late(60_000, 17_000, 60_000));
        assert!(tick_is_late(151_300, 17_000, 60_000));
        // Not after the first tick, nor after one that was itself late (loading, a menu).
        assert!(!tick_is_late(151_300, 0, 60_000));
        assert!(!tick_is_late(151_300, 60_000, 60_000));
        assert!(!tick_is_late(151_300, 787_500, 60_000));
    }

    #[test]
    fn every_part_has_its_name() {
        assert_eq!(Part::Record as usize + 1, PARTS);
    }

    #[test]
    fn a_chunk_keeps_its_calls_by_kind_and_its_slowest() {
        let mut c = Chunk::begin();
        c.op(3);
        c.op(3);
        c.op(200);
        c.close(Instant::now());
        assert_eq!(c.ops[3].0, 2);
        // A number past the table's end is counted in its last place.
        assert_eq!(c.ops[OPS - 1].0, 1);
        assert!(c.last.is_none());
    }
}
