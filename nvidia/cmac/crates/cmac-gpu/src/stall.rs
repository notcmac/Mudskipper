//! What our threads are waiting for when the title stops making frames.
//!
//! Each thread that waits at one of our locks or conditions notes what it
//! waits for in a slot of its own ([`doing`]: a word, an address or number,
//! and since when), and puts back what it noted before when the wait ends.
//! The noting is a few atomic stores, made only where a thread is about to
//! block (a lock found held, a condition waited on), so it costs nothing
//! on the paths that do not wait.
//!
//! A thread of ours ([`start`]) looks at the frame count once a second.
//! When no frame has begun for `CMAC_STALL_S` seconds (20 by default; 0
//! turns it off) it says, once per stall, every slot that is not idle: the
//! thread (its id and name), what it waits for, where, and for how long;
//! and the state of the locks it can look at without waiting (the guards'
//! and the journal's: held or free, and the thread that last took each).
//! One run stopped for 4 min 30 s with nothing said; this says who waits for
//! whom.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// What a thread is doing, as noted in its slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(crate) enum Doing {
    /// Nothing noted (running, or never waited).
    Nothing = 0,
    /// A kept thread with nothing to do (`crate::shadow`'s wide refresh).
    Idle,
    /// Waiting for the guards' lock (`crate::watch`).
    GuardsLock,
    /// Waiting for the write-watch journal's lock.
    JournalLock,
    /// Waiting to read title memory in place while the runtime changes its
    /// mapping (argument: the address).
    ReadingWait,
    /// The runtime waiting to change title memory's mapping until reads in
    /// place end (argument: the address).
    ChangeWait,
    /// Our handler of a write to a guarded block (argument: the address).
    Handler,
    /// Waiting for the card (a fence).
    CardWait,
    /// Waiting for the line of submissions sent ahead to move (a flight
    /// landed, joined, or the relay moved).
    LineWait,
    /// Waiting for the other threads' jobs of a wide refresh.
    WideWait,
    /// Waiting for a pipeline another thread makes.
    PipelineWait,
    /// Making a pipeline on this thread (a draw or dispatch waits for it).
    PipelineMake,
    /// A title thread waiting for a fence in `SetEventOnCompletion` with no
    /// event (`crate::fence`; argument: the value; 2026-12-22, the black
    /// box's named waits).
    TitleFenceWait,
    /// A host list's close waiting for the frame's pass over the view heap
    /// (`crate::draw` `settle_before_close`; argument: the pass owed). Noted
    /// only with the AMD speed plan's counters on (sc-streaming-08 step 1,
    /// `crate::amd_speed::texture_upload::heap_pass_settle`, 2026-12-26).
    HeapPassSettle,
}

impl Doing {
    fn from(n: u32) -> Doing {
        const ALL: [Doing; 14] = [
            Doing::Nothing,
            Doing::Idle,
            Doing::GuardsLock,
            Doing::JournalLock,
            Doing::ReadingWait,
            Doing::ChangeWait,
            Doing::Handler,
            Doing::CardWait,
            Doing::LineWait,
            Doing::WideWait,
            Doing::PipelineWait,
            Doing::PipelineMake,
            Doing::TitleFenceWait,
            Doing::HeapPassSettle,
        ];
        ALL.get(n as usize).copied().unwrap_or(Doing::Nothing)
    }
}

/// Threads with a slot at most; later ones note nothing.
const SLOTS: usize = 256;

/// A cache line of its own: only its thread writes it, and a slot shared
/// a line with two others before (each store of one thread took the line
/// from the others).
#[repr(align(64))]
struct Slot {
    /// The thread's id (0: free).
    thread: AtomicU32,
    what: AtomicU32,
    arg: AtomicU64,
    /// Milliseconds since the process's clock began, as [`COARSE`] had it.
    since: AtomicU64,
    /// When the thread last took lock 0 / 1 of [`TAKER`] ([`COARSE`] + 1; 0: never), stamped
    /// only with `CMAC_AMD_TAKER_SLOTS` on an AMD card (sc-memory-05,
    /// `crate::amd_speed::texture_upload::TAKER_SLOTS`); 0 otherwise and never read.
    took_at: [AtomicU64; 2],
    /// Notes made ([`doing`]) and locks taken ([`took`]) by the thread
    /// (diagnostics; only the thread itself counts, with a plain store).
    #[cfg(feature = "diagnostics")]
    counts: [AtomicU64; 2],
}

// Still one line a slot with `took_at` (sc-memory-05) and the diagnostics counts.
const _: () = assert!(std::mem::size_of::<Slot>() == 64);

static SLOT: [Slot; SLOTS] = [const {
    Slot {
        thread: AtomicU32::new(0),
        what: AtomicU32::new(0),
        arg: AtomicU64::new(0),
        since: AtomicU64::new(0),
        took_at: [const { AtomicU64::new(0) }; 2],
        #[cfg(feature = "diagnostics")]
        counts: [const { AtomicU64::new(0) }; 2],
    }
}; SLOTS];

/// The process's clock in milliseconds ([`now_ms`]) as the thread that
/// watches for stalls last read it (every 100 ms): what a note stores,
/// with no clock read of its own. One run: 8,346 notes and 26,239 locks
/// taken a frame, each with a read of the clock.
static COARSE: AtomicU64 = AtomicU64::new(0);

/// [`COARSE`], or the clock itself while nothing keeps it (the watching
/// thread not started, or `CMAC_STALL_S=0`).
fn coarse() -> u64 {
    match COARSE.load(Relaxed) {
        0 => now_ms(),
        at => at,
    }
}
static TAKEN: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// This thread's slot (`u32::MAX`: none yet; `SLOTS`: none left).
    static MINE: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) };
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

fn thread_id() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

fn slot() -> Option<&'static Slot> {
    let i = MINE.try_with(|m| {
        if m.get() == u32::MAX {
            let i = TAKEN.fetch_add(1, Relaxed).min(SLOTS as u32);
            if (i as usize) < SLOTS {
                SLOT[i as usize].thread.store(thread_id(), Relaxed);
            }
            m.set(i);
        }
        m.get()
    });
    i.ok().and_then(|i| SLOT.get(i as usize))
}

/// What [`doing`] returns: puts the slot back as it was when dropped.
pub(crate) struct Noted {
    before: Option<(u32, u64, u64)>,
    /// A named wait's group, start and kind ([`named_group`]), timed for
    /// the black box while it records.
    timed: Option<(usize, std::time::Instant, Doing)>,
    /// The profiler's zone of it (`cmac_tracy`).
    #[allow(dead_code)]
    zone: cmac_tracy::Zone,
}

/// The profiler's zone of `what`.
fn zone(what: Doing) -> cmac_tracy::Zone {
    use cmac_tracy::location as at;
    if !cmac_tracy::connected() {
        return cmac_tracy::Zone::off();
    }
    cmac_tracy::Zone::at(match what {
        Doing::Nothing => return cmac_tracy::Zone::off(),
        Doing::Idle => at!("idle"),
        Doing::GuardsLock => at!("wait: the guards' lock"),
        Doing::JournalLock => at!("wait: the write-watch journal's lock"),
        Doing::ReadingWait => at!("wait: reading in place while the mapping changes"),
        Doing::ChangeWait => at!("wait: a mapping change until reads in place end"),
        Doing::Handler => at!("guard fault: a write to a guarded block"),
        Doing::CardWait => at!("wait: the card (a fence)"),
        Doing::LineWait => at!("wait: the line of flights"),
        Doing::WideWait => at!("wait: the other threads' refresh jobs"),
        Doing::PipelineWait => at!("pipeline: wait for another thread's"),
        Doing::PipelineMake => at!("pipeline: make here"),
        Doing::TitleFenceWait => at!("wait: the title's thread for a fence"),
        // (The close's own zone, "list: close behind the heap pass", stays
        // around it in `settle_before_close`: none of its own, so the profile
        // reads the same with the counters on.)
        Doing::HeapPassSettle => return cmac_tracy::Zone::off(),
    })
}

impl Drop for Noted {
    fn drop(&mut self) {
        if let Some((group, at, what)) = self.timed {
            named_done(group, at.elapsed().as_micros() as u64, what);
        }
        if let (Some((what, arg, since)), Some(s)) = (self.before, slot()) {
            s.what.store(what, Relaxed);
            s.arg.store(arg, Relaxed);
            s.since.store(since, Relaxed);
        }
    }
}

/// Notes in this thread's slot that it is doing `what` (at `arg`) until
/// what this returns is dropped: plain stores into the thread's own cache
/// line, the time from [`COARSE`].
pub(crate) fn doing(what: Doing, arg: u64) -> Noted {
    let zone = zone(what);
    let timed = named_group(what).filter(|_| mudskipper_blackbox::running()).map(|g| (g, std::time::Instant::now(), what));
    let Some(s) = slot() else {
        return Noted { before: None, timed, zone };
    };
    #[cfg(feature = "diagnostics")]
    s.counts[0].store(s.counts[0].load(Relaxed) + 1, Relaxed);
    let before = (s.what.load(Relaxed), s.arg.load(Relaxed), s.since.load(Relaxed));
    s.arg.store(arg, Relaxed);
    s.since.store(coarse(), Relaxed);
    s.what.store(what as u32, Relaxed);
    Noted { before: Some(before), timed, zone }
}

// ---- named waits for the black box (2026-12-22) ----

/// The named waits' groups, as the black box's `stall_waits` event (781)
/// carries them on a hitch frame (`crate::blackbox`): our line's card
/// waits, the title's fence waits, the line of flights (and a wide
/// refresh's jobs), pipelines (waited for or made here).
pub(crate) const NAMED_GROUPS: [&str; 4] = ["card", "title_fence", "line", "pipelines"];

/// The group of a wait timed for the black box, if it is one. The locks and
/// the guards' handler are left out: they are noted thousands of times a
/// frame, and a clock read at each would cost more than they say.
pub(crate) fn named_group(what: Doing) -> Option<usize> {
    match what {
        Doing::CardWait => Some(0),
        Doing::TitleFenceWait => Some(1),
        Doing::LineWait | Doing::WideWait => Some(2),
        Doing::PipelineWait | Doing::PipelineMake => Some(3),
        // Timed by its own lane (`crate::amd_speed::texture_upload`), not here:
        // a fifth group would change the `stall_waits` event's words on every
        // card (sc-streaming-08 step 1, 2026-12-26).
        Doing::HeapPassSettle => None,
        _ => None,
    }
}

/// Per group the waits ended and their µs since the last [`take_named`];
/// the longest single wait (µs << 8 | its [`Doing`]).
static NAMED: [[AtomicU64; 2]; 4] = [const { [const { AtomicU64::new(0) }; 2] }; 4];
static LONGEST: AtomicU64 = AtomicU64::new(0);

fn named_done(group: usize, us: u64, what: Doing) {
    NAMED[group][0].fetch_add(1, Relaxed);
    NAMED[group][1].fetch_add(us, Relaxed);
    LONGEST.fetch_max((us.min(u64::MAX >> 8) << 8) | what as u64, Relaxed);
}

/// The named waits ended since the last call: per group (waits, µs), and
/// the longest (µs, its [`Doing`] number). Once a present (the black box).
pub(crate) fn take_named() -> ([[u64; 2]; 4], [u64; 2]) {
    let groups = NAMED.each_ref().map(|g| g.each_ref().map(|a| a.swap(0, Relaxed)));
    let l = LONGEST.swap(0, Relaxed);
    (groups, [l >> 8, l & 0xff])
}

/// Diagnostics: notes made ([`doing`]) and locks taken ([`took`]) since
/// the last call, all threads: summed from the slots.
#[cfg(feature = "diagnostics")]
pub(crate) fn notes() -> [u64; 2] {
    static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let taken = (TAKEN.load(Relaxed) as usize).min(SLOTS);
    std::array::from_fn(|i| {
        let all: u64 = SLOT[..taken].iter().map(|s| s.counts[i].load(Relaxed)).sum();
        all.saturating_sub(LAST[i].swap(all, Relaxed))
    })
}

/// The thread that last took a lock of [`crate::watch`] (0 the guards', 1
/// the journal's), and when ([`COARSE`]).
pub(crate) static TAKER: [[AtomicU64; 2]; 2] = [const { [const { AtomicU64::new(0) }; 2] }; 2];

/// This thread took lock `which` of [`TAKER`]. Stored only where it
/// changes: a thread that takes the lock again and again within the same
/// tenth of a second reads the line and leaves it shared.
pub(crate) fn took(which: usize) {
    #[cfg(feature = "diagnostics")]
    if let Some(s) = slot() {
        s.counts[1].store(s.counts[1].load(Relaxed) + 1, Relaxed);
    }
    // sc-memory-05 (`CMAC_AMD_TAKER_SLOTS`, AMD only, off by default): the stamp goes into this
    // thread's own line; `TAKER` is stamped too only with the counters on (for the report's
    // comparison) or by a thread with no slot. Off: as before.
    if crate::amd_speed::texture_upload::TAKER_SLOTS.on()
        && let Some(s) = slot()
    {
        let at = coarse() + 1;
        if s.took_at[which].load(Relaxed) != at {
            s.took_at[which].store(at, Relaxed);
        }
        if !crate::amd_speed::w0::on() {
            return;
        }
    }
    let (thread, at) = (u64::from(thread_id()), coarse());
    if TAKER[which][0].load(Relaxed) != thread {
        TAKER[which][0].store(thread, Relaxed);
    }
    if TAKER[which][1].load(Relaxed) != at {
        TAKER[which][1].store(at, Relaxed);
    }
}

/// The seconds without a new frame after which the stall is said
/// (`CMAC_STALL_S`, 20 by default; 0: never).
fn after_s() -> u64 {
    static S: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *S.get_or_init(|| parse_stall_s(std::env::var("CMAC_STALL_S").ok().as_deref()))
}

/// The stacks' reason at the `said`-th report of one stall: the first report
/// and the second, so a stall that ends before three times `CMAC_STALL_S` -
/// a tester's 20.7 s gap on a 20 s threshold, whose submitting thread sat
/// between submissions while a DirectStorage thread held the guards' lock -
/// still dumps every thread's stack, which names the waiter behind the lock
/// and not only the victim. [`stacks`] keeps it once per run either way.
///
/// 2026-12-11 (round 3 upstream sync): upstream #5891 (Yahia Kemari, b63acff4)
/// dumps them at the first report and again at the second; this tree had the
/// first already (vodka 968eb93, [`stacks_at_report`]), whose
/// `CMAC_STALL_STACKS_FIRST=0` keeps them at the second alone. Both stand:
/// the first report asks unless the switch is off, the second always asks.
fn stack_reason(said: u32) -> Option<&'static str> {
    stack_reason_at(said, stacks_at_report())
}

/// [`stack_reason`] where the stacks are first asked for at report `from`
/// (1, or 2 with `CMAC_STALL_STACKS_FIRST=0`).
fn stack_reason_at(said: u32, from: u32) -> Option<&'static str> {
    match said {
        1 if from <= 1 => Some("no frame for a while"),
        2 => Some("still no frame"),
        _ => None,
    }
}

/// `CMAC_STALL_S`'s value in seconds, 20 when unset or not a number.
/// Trimmed like the other env numbers: `set CMAC_STALL_S=0 && ...` in
/// cmd keeps the space, and a padded `0` must still turn the watcher off.
fn parse_stall_s(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse().ok()).unwrap_or(20)
}

/// The report of a stall that prints every thread's stack ([`stacks`]): the
/// first (`CMAC_STALL_STACKS_FIRST`, on by default), else the second. From
/// vodka (skuza-oss/vodka, GPL-3.0-or-later) 968eb93, issue #122: a stall
/// the title's own 30 s watchdog ends is never reported twice (2026-12-10).
fn stacks_at_report() -> u32 {
    static AT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *AT.get_or_init(|| stacks_report(std::env::var("CMAC_STALL_STACKS_FIRST").ok().as_deref()))
}

/// `CMAC_STALL_STACKS_FIRST`'s report: 1 unless it is `0`, `off`, `false`
/// or `no` (then 2, as before). (vodka 968eb93; 2026-12-10.)
fn stacks_report(value: Option<&str>) -> u32 {
    let off = value.map(str::trim).is_some_and(|v| {
        v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
    });
    if off { 2 } else { 1 }
}

/// Starts the thread that watches for stalls, once.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if after_s() == 0 {
        return;
    }
    ONCE.call_once(|| {
        COARSE.store(now_ms(), Relaxed);
        let _ = std::thread::Builder::new().name("cmac-stall".into()).spawn(|| {
            let mut frame = crate::frame::current();
            let mut since = std::time::Instant::now();
            // Said at the time, and once more at three times it (what
            // moved between the two tells a slow wait from a stuck one).
            // (2026-12-11, main-tree merge of the round 3 upstream sync:
            // upstream's typed `0u32` kept beside our hitch report's state.)
            let mut said = 0u32;
            // Whether this frame's hitch was said ([`HITCH_MS`]), and how many
            // were so far (2026-12-11).
            let (mut hitch_said, mut hitches) = (false, 0u32);
            loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                COARSE.store(now_ms(), Relaxed);
                crate::host::tick();
                let now = crate::frame::current();
                if now != frame {
                    (frame, since, said, hitch_said) = (now, std::time::Instant::now(), 0, false);
                    continue;
                }
                // A frame that has taken half a second so far (2026-12-11): what our
                // threads wait for while it lasts, said once for the frame and for the
                // first [`HITCH_REPORTS`] of the run. The user's run of 2026-12-11 had
                // in-world frames of about 1 s ((words left out))
                // with no pipeline work and the card part idle, and nothing said what
                // the frame waited for; the frame's end only says how long it took.
                // "0 threads of ours noted a wait" then points at the title itself
                // (its streaming, its own threads), anything else names our wait.
                let ms = since.elapsed().as_millis();
                if !hitch_said && ms >= HITCH_MS && hitches < HITCH_REPORTS {
                    (hitch_said, hitches) = (true, hitches + 1);
                    say_hitch(&format!("a frame not done after {ms} ms (frame {frame}, report {hitches} of at most {HITCH_REPORTS})"));
                }
                let s = since.elapsed().as_secs();
                if (said == 0 && s >= after_s()) || (said == 1 && s >= 3 * after_s()) {
                    said += 1;
                    say(&format!("no frame begun for {s} s (frame {frame})"));
                    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 968eb93, issue #122: the
                    // stacks at the first report (20 s by default), before the title's own
                    // 30 s watchdog ends the process and the second report never comes;
                    // `CMAC_STALL_STACKS_FIRST=0` keeps them at the second (2026-12-10).
                    // Upstream #5891 asks at the second too (`stack_reason`; 2026-12-11).
                    if let Some(reason) = stack_reason(said) {
                        stacks(reason);
                    }
                }
            }
        });
    });
}

/// What prints every thread's stack (`cmac_loader::dump_stacks`,
/// [`stacks_with`]).
static STACKS: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Keeps `dump` for [`stacks`].
pub(crate) fn stacks_with(dump: fn()) {
    let _ = STACKS.set(dump);
}

/// Every thread's stack, once per run: where each thread waits during a
/// stall (at a lock of ours, the title's, or in the system). At the first
/// report of a stall, `CMAC_STALL_S` without a frame, and again at the
/// second, three times it (the guard above makes the second a no-op; upstream
/// #5891, 2026-12-11). The first is from vodka 968eb93 (issue #122,
/// 2026-12-10); with `CMAC_STALL_STACKS_FIRST=0` only the second asks: a
/// title that has stopped for good says nothing else, and no debugger
/// attaches from outside under Proton. `CMAC_STACKS` (diagnostics builds)
/// prints them at set times instead.
fn stacks(why: &str) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(dump) = STACKS.get() else { return };
    if DONE.swap(true, Relaxed) {
        return;
    }
    tracing::warn!("stall: {why}; every thread's stack follows (said once)");
    dump();
}

/// The ids of this process's threads (2026-12-26, for [`crate::aside`]).
pub(crate) fn threads_of_ours() -> Vec<u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    let mut ids = Vec::new();
    // SAFETY: a snapshot of threads, closed below; a sized record.
    unsafe {
        let me = windows_sys::Win32::System::Threading::GetCurrentProcessId();
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return ids;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == me && entry.th32ThreadID != 0 {
                ids.push(entry.th32ThreadID);
            }
            entry.dwSize = size_of::<THREADENTRY32>() as u32;
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    ids
}

/// The name a thread was given (`SetThreadDescription`), if any.
pub(crate) fn name_of(thread: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    // SAFETY: a handle opened and closed here; the description is the
    // system's string, freed with `LocalFree`.
    unsafe {
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, thread);
        if handle.is_null() {
            return String::new();
        }
        let mut text: *mut u16 = std::ptr::null_mut();
        let ok = GetThreadDescription(handle, &mut text) >= 0 && !text.is_null();
        let mut name = String::new();
        if ok {
            let mut n = 0;
            while *text.add(n) != 0 && n < 256 {
                n += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            windows_sys::Win32::Foundation::LocalFree(text.cast());
        }
        CloseHandle(handle);
        name
    }
}

/// How long a frame runs before [`say_hitch`] looks at our threads (ms;
/// 2026-12-11). Below a second, so that a 1 s hitch is seen while it lasts.
const HITCH_MS: u128 = 500;

/// The most hitches said in a run ([`say_hitch`]), loading screens included
/// (2026-12-11): enough for a session's hitches, not a log of them all.
const HITCH_REPORTS: u32 = 60;

/// Says what our threads wait for during a long frame (2026-12-11): the
/// lines of [`say`] at info and without `stalls.log`, as a hitch is not a
/// stall. Only with the stall watcher on (`CMAC_STALL_S` not 0).
fn say_hitch(why: &str) {
    let (head, lines) = report(&format!("hitch: {why}"));
    tracing::info!("{head}");
    for line in &lines {
        tracing::info!("  hitch: {line}");
    }
}

/// [`say_hitch`]'s lines under `why` as it stands, for the thin hitch
/// measurement (`CMAC_THIN_HITCH_MS`, `crate::thinhitch`, 2026-12-18): what
/// each of our threads has noted it waits for, now. No thread is stopped.
pub(crate) fn say_waits(why: &str) {
    let (head, lines) = report(why);
    tracing::warn!("{head}");
    for line in &lines {
        tracing::warn!("  {line}");
    }
}

/// Every thread's stack, now, whatever was printed before (the thin hitch
/// measurement's, `CMAC_THIN_HITCH_STACKS`, 2026-12-18). False if nothing
/// prints stacks in this build ([`stacks_with`]).
pub(crate) fn dump_stacks_now() -> bool {
    match STACKS.get() {
        Some(dump) => {
            dump();
            true
        }
        None => false,
    }
}

/// Says what every thread with a slot is waiting for, and the locks'
/// state, under `why`.
pub(crate) fn say(why: &str) {
    let (head, lines) = report(&format!("stall: {why}"));
    // Into a file of its own first (`stalls.log` in `CMAC_DATA_DIR`):
    // if what stopped the title is the log itself (a writer that no
    // longer reads the output), the lines below never come out.
    if let Some(dir) = cmac_core::config::env_path("CMAC_DATA_DIR") {
        use std::io::Write;
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(std::path::Path::new(&dir).join("stalls.log"))
        {
            let _ = writeln!(file, "{head}");
            for line in &lines {
                let _ = writeln!(file, "  {line}");
            }
        }
    }
    // (The black box's `stall` event, written out at once, 2026-12-22.)
    crate::blackbox::stall(&head, &lines);
    tracing::warn!("{head}");
    for line in &lines {
        tracing::warn!("  stall: {line}");
    }
}

/// The head line and the per-thread and queue lines of a report under
/// `why` (the part of [`say`] that [`say_hitch`] shares; split out
/// 2026-12-11, the lines unchanged).
fn report(why: &str) -> (String, Vec<String>) {
    let now = now_ms();
    let taken = (TAKEN.load(Relaxed) as usize).min(SLOTS);
    let mut lines = Vec::new();
    let mut idle = 0;
    for s in &SLOT[..taken] {
        let what = Doing::from(s.what.load(Relaxed));
        match what {
            Doing::Nothing => continue,
            Doing::Idle => {
                idle += 1;
                continue;
            }
            _ => {}
        }
        let thread = s.thread.load(Relaxed);
        let arg = s.arg.load(Relaxed);
        let at = format!("at {arg:#x}");
        lines.push(format!(
            "thread {thread} \"{}\": {what:?} {at} for {} ms",
            name_of(thread),
            now.saturating_sub(s.since.load(Relaxed))
        ));
    }
    // What waiting queues hold: a title thread may wait for a fence whose
    // signal a queue holds behind a wait (`crate::queue::held_report`).
    let queues = crate::queue::held_report();
    let locks = crate::watch::locks_state();
    // sc-memory-05: with `CMAC_AMD_TAKER_SLOTS` on the last taker is the newest slot stamp (or
    // `TAKER`, stamped then only by threads with no slot, when newer); the line reads as before.
    let slots = crate::amd_speed::texture_upload::TAKER_SLOTS.on().then(|| taker_slots(taken));
    let taker = |w: usize| {
        let (t, at) = match &slots {
            Some(r) => (u64::from(r.slots[w].thread), r.slots[w].at),
            None => (TAKER[w][0].load(Relaxed), TAKER[w][1].load(Relaxed)),
        };
        format!("last taken by thread {t} \"{}\" {} ms ago", name_of(t as u32), now.saturating_sub(at))
    };
    let head = format!(
        "{why}; {}; {} threads of ours noted a wait ({idle} more idle); guards' lock {} ({}), journal's {} ({}); {}",
        crate::host::submitting_now(),
        lines.len(),
        if locks.0 { "held" } else { "free" },
        taker(0),
        if locks.1 { "held" } else { "free" },
        taker(1),
        locks.2
    );
    lines.extend(queues);
    if let Some(r) = &slots {
        crate::amd_speed::texture_upload::taker_report(r);
    }
    (head, lines)
}

/// The last taker of each lock from the first `taken` slots' stamps (sc-memory-05, only with
/// `CMAC_AMD_TAKER_SLOTS` on). With the counters on `TAKER` is kept beside them for the
/// comparison; without, it holds only slotless threads' takes and joins the scan.
fn taker_slots(taken: usize) -> crate::amd_speed::texture_upload::TakerReport {
    use crate::amd_speed::texture_upload::{TakerReport, last_taker};
    let kept = crate::amd_speed::w0::on();
    let shared = |w: usize| (TAKER[w][0].load(Relaxed) as u32, TAKER[w][1].load(Relaxed));
    let one = |w: usize| {
        let stamps = SLOT[..taken].iter().map(|s| (s.thread.load(Relaxed), s.took_at[w].load(Relaxed)));
        last_taker(stamps, (!kept).then(|| shared(w)))
    };
    TakerReport {
        slots: [one(0), one(1)],
        shared: kept.then(|| [shared(0).0, shared(1).0]),
        scanned: taken as u32,
    }
}

// The tests last in the file (clippy's own fix, the same behaviour; 2026-12-08).
#[cfg(test)]
mod tests {
    use super::{Doing, named_group, parse_stall_s, stack_reason_at, stacks_report};

    /// The heap pass settle's note reads back as itself in a report, and is in
    /// no named group, so the `stall_waits` event keeps its words (2026-12-26).
    #[test]
    fn the_heap_pass_settle_is_read_back_and_in_no_named_group() {
        assert_eq!(Doing::from(Doing::HeapPassSettle as u32), Doing::HeapPassSettle);
        assert_eq!(Doing::from(Doing::TitleFenceWait as u32), Doing::TitleFenceWait);
        assert_eq!(Doing::from(99), Doing::Nothing);
        assert_eq!(named_group(Doing::HeapPassSettle), None);
        assert_eq!(named_group(Doing::CardWait), Some(0));
        assert_eq!(named_group(Doing::PipelineMake), Some(3));
    }

    /// sc-memory-05 off (the switch not set, on any card): `took` stamps the shared `TAKER` as
    /// before and never this thread's slot, and the report reads `TAKER`.
    #[test]
    fn took_off_path_stamps_taker_and_not_the_slot() {
        use std::sync::atomic::Ordering::Relaxed;
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                assert!(!crate::amd_speed::texture_upload::TAKER_SLOTS.on());
                super::took(1);
                let s = super::slot().expect("a slot for the test thread");
                assert_eq!(s.took_at[1].load(Relaxed), 0);
                assert_eq!(s.took_at[0].load(Relaxed), 0);
                // Never put back to 0 once stamped (other tests may stamp it too).
                assert_ne!(super::TAKER[1][0].load(Relaxed), 0);
            });
        }
    }

    #[test]
    fn parse_stall_s_reads_a_padded_number_and_defaults_to_20() {
        assert_eq!(parse_stall_s(None), 20);
        assert_eq!(parse_stall_s(Some("30")), 30);
        assert_eq!(parse_stall_s(Some(" 30 ")), 30);
        assert_eq!(parse_stall_s(Some("0 ")), 0); // padded 0 still disables: start() checks == 0
        assert_eq!(parse_stall_s(Some("soon")), 20);
        assert_eq!(parse_stall_s(Some("-1")), 20);
    }

    /// The stacks at the first report by default, at the second when the
    /// switch is off (vodka 968eb93, issue #122; 2026-12-10).
    #[test]
    fn the_stacks_come_at_the_first_report_unless_switched_off() {
        assert_eq!(stacks_report(None), 1);
        assert_eq!(stacks_report(Some("1")), 1);
        assert_eq!(stacks_report(Some(" on ")), 1);
        assert_eq!(stacks_report(Some("0")), 2);
        assert_eq!(stacks_report(Some(" Off")), 2);
        assert_eq!(stacks_report(Some("no")), 2);
    }

    /// The first report dumps the stacks as well as the second, so a stall
    /// that ends between `CMAC_STALL_S` and three times it still names what
    /// the threads were waiting on; after the second there is nothing new to
    /// dump (`stacks` is once per run). (Upstream #5891's test, on
    /// `stack_reason_at`: with `CMAC_STALL_STACKS_FIRST=0` the first report
    /// does not ask; 2026-12-11.)
    #[test]
    fn both_stall_reports_dump_the_stacks_and_later_ones_do_not() {
        assert_eq!(stack_reason_at(1, 1), Some("no frame for a while"));
        assert_eq!(stack_reason_at(2, 1), Some("still no frame"));
        assert_eq!(stack_reason_at(3, 1), None);
        assert_eq!(stack_reason_at(0, 1), None);
        assert_eq!(stack_reason_at(1, 2), None);
        assert_eq!(stack_reason_at(2, 2), Some("still no frame"));
    }
}
