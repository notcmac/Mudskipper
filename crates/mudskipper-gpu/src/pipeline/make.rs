//! Host pipelines are made by workers, not by the title thread that first
//! records a draw with them. Translating a shader and the host driver's
//! compile take from milliseconds to seconds each (structurisation of the
//! biggest compute programs ~0.4 s, some driver compiles 3.4 s), and
//! the title's first world frame wants over 1,200 new pipelines: made
//! on its recording threads, that frame took more than 30 s and the
//! title's GPU watchdog ended the run (decision 0007, "Pipelines made off
//! the title's threads").
//!
//! A first use queues the pipeline and waits for it within a budget per
//! frame, so the cheap ones (menus, one-off passes such as a colour-grading
//! bake) are there at once as before; past the budget a draw or dispatch
//! whose pipeline is not ready is dropped, as an untranslated one is.
//!
//! The default budget is half a second per title frame. A pass the title
//! runs only once and whose pipeline takes longer is lost. Passes over the
//! screen (no vertex input, no depth) have workers and a longer budget of
//! their own ([`screen_budget`]): the title fills its lighting tables with
//! such draws once, at the world's first frame, and behind a world's worth of
//! pipelines they were dropped; that run had no lamps and no diffuse light to
//! its end (run textures-d2, the first after a new translation; Belobug
//! 18e57db8 found the same).
//!
//! Three switches from larp (cnf-amd 2026.12.05-amd-4.2,
//! `larp-gpu/src/pipeline/make.rs`, GPL-3.0-or-later); the first two are on
//! by default since 2026-12-06, the third since 2026-12-10 (`0` turns each
//! off):
//!
//! - `MUD_WATCHDOG_FEED=1`: the title's watchdog is fed twice a second while
//!   pipelines are queued or a title thread waits for one ([`feeder`]), on
//!   the build whose heartbeat is known (`mudskipper_game::watchdog_heartbeat`).
//! - `MUD_PIPELINE_NO_DROP=1` (feeds the watchdog too): a draw or dispatch
//!   whose pipeline is being made waits for it however long that takes
//!   ([`wait_for`]), in place of the frame's budget. larp's cold runs that
//!   dropped once-only work (hair strands, the sky's and the lights' caches)
//!   stayed wrong for minutes; a warm run drops almost nothing either way.
//! - `MUD_PIPELINE_MAKE_HERE=1`: a pipeline a title thread waits for goes
//!   ahead of the queue ([`hurry`]): a graphics one no worker has taken is
//!   made at once by a rush worker of its own (normal priority, under the
//!   compiler guard, unlike larp's, which made it on the title's thread); a
//!   compute one goes to the front of the asked-for queue. In one larp run
//!   `PS_BakeDecorations` needed 11 ms of the driver but waited its 500 ms
//!   behind 1,757 compute pipelines and was dropped.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    /// Taken by a worker from [`Queue::slow`].
    was_slow: AtomicBool,
    made: OnceLock<Option<HostPipeline>>,
    /// What identifies it across runs (shader containers and state), and
    /// whether a draw or dispatch has requested it yet.
    key: String,
    used: AtomicBool,
    /// A pass over the screen ([`GraphicsState::screen_pass`]).
    screen: bool,
    /// A wait without a budget for it reached `MUD_PIPELINE_WAIT_MOST_S`
    /// ([`wait_for`]): its later draws wait within the frame's budget only
    /// (2026-12-07, Round 5 R5-1.5).
    gave_up: AtomicBool,
    /// A title thread waits for it ([`raise_maker`], `MUD_PIPELINE_WAITED_RAISE`).
    waited: AtomicBool,
    /// The slot of the worker making it now (`usize::MAX`: none).
    maker: AtomicUsize,
    /// Started at the title's creation of it ([`early`]; diagnostics,
    /// `MUD_FRESH_WHY`).
    #[cfg(feature = "diagnostics")]
    early: AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let mut key = blake3::Hasher::new();
        for s in &shaders {
            key.update(s.stage.as_bytes());
            key.update(s.hash.as_bytes());
        }
        key.update(graphics.as_ref().map(|g| g.describe()).unwrap_or_default().as_bytes());
        Pending {
            screen: graphics.as_ref().is_some_and(|g| g.screen_pass()),
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            was_slow: AtomicBool::new(false),
            made: OnceLock::new(),
            key: key.finalize().to_hex()[..32].to_owned(),
            used: AtomicBool::new(false),
            gave_up: AtomicBool::new(false),
            waited: AtomicBool::new(false),
            maker: AtomicUsize::new(usize::MAX),
            #[cfg(feature = "diagnostics")]
            early: AtomicBool::new(false),
        }
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    fn make(&self) {
        // Not through `OnceLock::get_or_init`: a worker the driver's compiler
        // crashed under stays inside the call for good (see [`guard_start`]),
        // and anyone else asking would wait for it forever.
        if self.made.get().is_none() {
            let made = if is_bad_key(&self.key) {
                SKIPPED_BAD.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(key = self.key, shaders = ?self.shaders, "not made: the driver's compiler crashed on it before");
                None
            } else if glass_prepass_left_out(&self.shaders, glass_prepass_skip()) {
                // `MUD_AMD_GLASS_PREPASS_SKIP=1` (2026-12-06, the plan's H3):
                // not handed to a compiler known to crash on it.
                SKIPPED_BAD.fetch_add(1, Ordering::Relaxed);
                tracing::info!(key = self.key, "not made: the glass pre-pass AMD's compiler crashes on (MUD_AMD_GLASS_PREPASS_SKIP)");
                None
            } else {
                let _building = crate::timeline::span("pipeline: build a host pipeline");
                let began = Instant::now();
                let made = HostPipeline::new(&self.shaders, self.graphics.as_deref());
                let ms = began.elapsed().as_millis() as u64;
                super::library::note_time(&self.key, ms);
                // (`MUD_FRESH_WHY`: why one compiled was not made ahead.)
                #[cfg(feature = "diagnostics")]
                super::fresh::made(
                    &self.key,
                    &self.shaders,
                    self.graphics.is_some(),
                    self.screen,
                    self.used.load(Ordering::Relaxed),
                    self.early.load(Ordering::Relaxed),
                    ms,
                    made.is_some(),
                );
                made
            };
            let _ = self.made.set(made);
        }
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
}

/// Pipelines not made for being on the list of those the driver's compiler
/// crashes on.
static SKIPPED_BAD: AtomicU64 = AtomicU64::new(0);

/// [`SKIPPED_BAD`] so far, for the stats line (R2-V1, 2026-12-06).
pub(super) fn left_out() -> u64 {
    SKIPPED_BAD.load(Ordering::Relaxed)
}

/// The keys of the pipelines the driver's compiler crashed or hung on
/// (`warm-bad.txt` beside the pipeline library). Recorded entries use
/// `<key> fp=<fingerprint> ...` so older binaries still see the key in
/// column one while driver or translator changes retry them automatically;
/// bare `<key> ...` lines remain compatible and `#` begins a comment.
/// Loaded on first use; `MUD_WARM_BAD=0` leaves the file unread.
static BAD_KEYS: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

fn bad_keys<R>(f: impl FnOnce(&mut std::collections::HashSet<String>) -> R) -> R {
    let mut keys = BAD_KEYS.lock().unwrap_or_else(|e| e.into_inner());
    let keys = keys.get_or_insert_with(|| {
        if super::known::bad_list_disabled() {
            return Default::default();
        }
        let listed = super::library::folder()
            .and_then(|d| std::fs::read_to_string(d.join(super::known::WARM_BAD_FILE)).ok())
            .unwrap_or_default();
        if listed.is_empty() {
            return Default::default();
        }
        super::known::parse_bad_keys(&listed, &super::known::fingerprint())
    });
    f(keys)
}

fn is_bad_key(key: &str) -> bool {
    bad_keys(|keys| keys.contains(key))
}

/// The breakable glass's alpha pre-pass pixel program, whose pipeline AMD's
/// `amdxc64` compiler crashes on (RX 9060 XT and 9070 XT; larp's
/// `pipeline\make.rs` `AMD_GLASS_PREPASS`, the same hash of the same program).
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// `MUD_AMD_GLASS_PREPASS_SKIP=1` on an AMD card (off unless set; the master
/// plan's H3, added 2026-12-06 as the twin of larp's
/// `LARP_AMD_GLASS_PREPASS`, which larp does by default on AMD): the
/// pipelines of [`AMD_GLASS_PREPASS`] are not made, so the compiler never
/// sees them. Without it the guard ([`guard_start`]) catches the crash when
/// it comes, lists the pipeline in `warm-bad.txt` and leaves it out from
/// then on: one crash caught, a worker replaced. Either way its draws go
/// without a host pipeline (counted with the dropped ones).
fn glass_prepass_skip() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var_os("MUD_AMD_GLASS_PREPASS_SKIP").is_some_and(|v| v == "1")) && crate::nv::amd()
}

/// Whether a pipeline of `shaders` is left out by [`glass_prepass_skip`]
/// (`skip`).
fn glass_prepass_left_out(shaders: &[Arc<Shader>], skip: bool) -> bool {
    skip && shaders.iter().any(|s| s.hash == AMD_GLASS_PREPASS)
}

/// Whether the driver's compiler crashes are caught
/// (`MUD_COMPILER_GUARD=0`: not).
fn guard_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_COMPILER_GUARD").is_none_or(|v| v != "0"))
}

/// Worker threads that can be told apart by the guard, over the run.
const MAX_SLOTS: usize = 128;
/// Per worker slot: its compile crashed (set in the handler), where.
static CRASHED: [AtomicBool; MAX_SLOTS] = [const { AtomicBool::new(false) }; MAX_SLOTS];
static FAULT_ADDR: [AtomicU64; MAX_SLOTS] = [const { AtomicU64::new(0) }; MAX_SLOTS];
static FAULT_RIP: [AtomicU64; MAX_SLOTS] = [const { AtomicU64::new(0) }; MAX_SLOTS];
static NEXT_SLOT: AtomicUsize = AtomicUsize::new(0);
/// The event the handler signals (a Win32 handle).
static CRASH_EVENT: AtomicUsize = AtomicUsize::new(0);
/// What each slot's worker is making, and what kind of worker it is.
/// Never locked by the handler.
static ACTIVE_JOBS: Mutex<Vec<Option<(Arc<Pending>, Kind)>>> = Mutex::new(Vec::new());

thread_local! {
    /// This worker's slot (`usize::MAX`: none).
    static WORKER_SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
    /// Whether this thread is inside the compile of a pipeline.
    static COMPILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A worker's compile of `p`: noted for the guard while it lasts.
struct Compile {
    slot: usize,
}

impl Compile {
    fn begin(slot: usize, p: &Arc<Pending>, kind: Kind) -> Compile {
        if slot < MAX_SLOTS && guard_on() {
            let mut jobs = ACTIVE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if jobs.len() < MAX_SLOTS {
                jobs.resize(MAX_SLOTS, None);
            }
            jobs[slot] = Some((p.clone(), kind));
            COMPILING.set(true);
        }
        Compile { slot }
    }
}

impl Drop for Compile {
    fn drop(&mut self) {
        if COMPILING.replace(false) && self.slot < MAX_SLOTS {
            let mut jobs = ACTIVE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(job) = jobs.get_mut(self.slot) {
                *job = None;
            }
        }
    }
}

/// `MUD_PIPELINE_WAITED_RAISE` (off unless set; `MUD_AB` can pick it; 2026-12-12, the
/// translator review): the worker compiling a pipeline a title thread waits for runs at
/// the priority of the title's own job threads ("highest") until that compile ends,
/// instead of its own (the general workers "lowest", the screen workers "below normal",
/// the rush workers "normal": [`spawn_worker`]). The driver's compiler is one thread per
/// pipeline; with the processor full (the title's eight job threads at "highest", our
/// list translators at "normal" and above) a compile the title waits for got the time
/// they left: in the drive play-1797021364 ten fresh compiles took 487 ms each (the
/// longest 2,373 ms), where the warm makes a pipeline in about 140 ms of a thread
/// (1,000 every 8.5 s on 16 threads). The waiting title thread gives up its processor
/// meanwhile. `above`: "above normal" instead. The same pipelines, the same code: only
/// when it is ready changes. The pipelines line counts the compiles raised.
fn waited_raise() -> Option<i32> {
    use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_HIGHEST};
    static SAID: OnceLock<Option<i32>> = OnceLock::new();
    if let Some(on) = crate::ab::pick("MUD_PIPELINE_WAITED_RAISE") {
        return on.then_some(THREAD_PRIORITY_HIGHEST);
    }
    *SAID.get_or_init(|| match std::env::var("MUD_PIPELINE_WAITED_RAISE").as_deref().map(str::trim) {
        Ok("1" | "on" | "highest") => Some(THREAD_PRIORITY_HIGHEST),
        Ok("above") => Some(THREAD_PRIORITY_ABOVE_NORMAL),
        _ => None,
    })
}

/// Per worker slot: a handle of its thread (0: none), the priority it runs at when
/// not raised, and whether it is raised now ([`raise_maker`]).
static WORKER_THREAD: [AtomicUsize; MAX_SLOTS] = [const { AtomicUsize::new(0) }; MAX_SLOTS];
static WORKER_BASE: [std::sync::atomic::AtomicI32; MAX_SLOTS] =
    [const { std::sync::atomic::AtomicI32::new(0) }; MAX_SLOTS];
static RAISED_NOW: [AtomicBool; MAX_SLOTS] = [const { AtomicBool::new(false) }; MAX_SLOTS];
/// Compiles raised because a title thread waited for them.
static RAISED: AtomicU64 = AtomicU64::new(0);

/// The calling worker's thread, kept for [`raise_maker`] at `slot`, running at `base`.
fn note_worker_thread(slot: usize, base: i32) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_INFORMATION,
    };
    if slot >= MAX_SLOTS {
        return;
    }
    // SAFETY: our own thread; the handle stays open as long as the worker (for good).
    let thread = unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, GetCurrentThreadId()) };
    if !thread.is_null() {
        WORKER_BASE[slot].store(base, Ordering::Relaxed);
        WORKER_THREAD[slot].store(thread as usize, Ordering::Release);
    }
}

/// Sets the priority of the worker at `slot`.
fn set_worker_priority(slot: usize, priority: i32) {
    let thread = WORKER_THREAD.get(slot).map_or(0, |t| t.load(Ordering::Acquire));
    if thread != 0 {
        // SAFETY: a handle of one of our worker threads, open for good.
        unsafe { windows_sys::Win32::System::Threading::SetThreadPriority(thread as windows_sys::Win32::Foundation::HANDLE, priority) };
    }
}

/// A title thread is about to wait for `p` ([`wait`], [`wait_for`]): with
/// [`waited_raise`], the worker making it now runs at that priority until it is made;
/// a worker that takes it later raises itself ([`worker_takes`]).
fn raise_maker(p: &Pending) {
    let Some(priority) = waited_raise() else { return };
    p.waited.store(true, Ordering::SeqCst);
    let slot = p.maker.load(Ordering::SeqCst);
    if slot < MAX_SLOTS && p.made.get().is_none() && !RAISED_NOW[slot].swap(true, Ordering::SeqCst) {
        set_worker_priority(slot, priority);
        RAISED.fetch_add(1, Ordering::Relaxed);
    }
}

/// The worker at `slot` takes `p`: noted as its maker, and raised if a title thread
/// waits for it already (else back at its own priority, should a raise for the
/// pipeline before have come after that one was made).
fn worker_takes(slot: usize, p: &Pending) {
    if slot >= MAX_SLOTS {
        return;
    }
    p.maker.store(slot, Ordering::SeqCst);
    let Some(priority) = waited_raise() else {
        if RAISED_NOW[slot].swap(false, Ordering::SeqCst) {
            set_worker_priority(slot, WORKER_BASE[slot].load(Ordering::Relaxed));
        }
        return;
    };
    // (Set every time: a raise that came just after the last compile ended is undone here.)
    if p.waited.load(Ordering::SeqCst) {
        if !RAISED_NOW[slot].swap(true, Ordering::SeqCst) {
            RAISED.fetch_add(1, Ordering::Relaxed);
        }
        set_worker_priority(slot, priority);
    } else {
        RAISED_NOW[slot].store(false, Ordering::SeqCst);
        set_worker_priority(slot, WORKER_BASE[slot].load(Ordering::Relaxed));
    }
}

/// The worker at `slot` has made `p`: back at its own priority if it was raised.
fn worker_made(slot: usize, p: &Pending) {
    if slot >= MAX_SLOTS {
        return;
    }
    p.maker.store(usize::MAX, Ordering::SeqCst);
    if RAISED_NOW[slot].swap(false, Ordering::SeqCst) {
        set_worker_priority(slot, WORKER_BASE[slot].load(Ordering::Relaxed));
    }
}

/// Installs the handler for the driver's compiler crashing (AMD's does on an
/// RX 9070 XT, and not on the same pipelines in every run: an access of the
/// first pages in `amdxc64.dll`) and the thread that deals with what it
/// left. The handler does the least there is: it notes where, signals, and
/// leaves the worker asleep for good. No allocation, no lock, no file: the
/// crash may have been under any of them. The watcher puts the pipeline on
/// the list of those left out (`warm-bad.txt`), says it is not made, gives
/// the worker's place in the counts back and starts another worker.
fn guard_start() {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    use windows_sys::Win32::System::Threading::CreateEventW;
    static ONCE: std::sync::Once = std::sync::Once::new();
    if !guard_on() {
        return;
    }
    ONCE.call_once(|| {
        // SAFETY: an unnamed auto-reset event, no security attributes.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            tracing::warn!("no event for the driver's compiler crashes: they are not caught");
            return;
        }
        CRASH_EVENT.store(event as usize, Ordering::Release);
        let spawned = std::thread::Builder::new().name("mudskipper-pipeline-watch".into()).spawn(watch);
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread for the driver's compiler crashes: they are not caught");
            return;
        }
        // SAFETY: a handler that lives as long as the process.
        unsafe {
            AddVectoredExceptionHandler(1, Some(compiler_crashed));
        }
        tracing::info!("the driver's compiler crashing on a worker is caught (MUD_COMPILER_GUARD=0: not)");
    });
}

/// The handler: a worker inside a compile read or wrote one of the first
/// pages. See [`guard_start`].
unsafe extern "system" fn compiler_crashed(
    info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) -> i32 {
    use windows_sys::Win32::System::Threading::{SetEvent, Sleep};
    const ACCESS_VIOLATION: i32 = 0xc000_0005_u32 as i32;
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: the system passes a live record.
    let record = unsafe { &*(*info).ExceptionRecord };
    if record.ExceptionCode != ACCESS_VIOLATION || record.NumberParameters < 2 || record.ExceptionInformation[1] >= 0x10000 {
        return CONTINUE_SEARCH;
    }
    if !COMPILING.try_with(|c| c.get()).unwrap_or(false) {
        return CONTINUE_SEARCH;
    }
    let slot = WORKER_SLOT.try_with(|s| s.get()).unwrap_or(usize::MAX);
    if slot >= MAX_SLOTS {
        return CONTINUE_SEARCH;
    }
    let _ = COMPILING.try_with(|c| c.set(false));
    FAULT_ADDR[slot].store(record.ExceptionInformation[1] as u64, Ordering::Relaxed);
    #[cfg(target_arch = "x86_64")]
    // SAFETY: the system passes a live context.
    FAULT_RIP[slot].store(unsafe { (*(*info).ContextRecord).Rip }, Ordering::Relaxed);
    CRASHED[slot].store(true, Ordering::Release);
    let event = CRASH_EVENT.load(Ordering::Acquire);
    if event != 0 {
        // SAFETY: the event lives as long as the process.
        unsafe { SetEvent(event as windows_sys::Win32::Foundation::HANDLE) };
    }
    loop {
        // SAFETY: a plain sleep.
        unsafe { Sleep(u32::MAX - 1) };
    }
}

/// The thread that deals with the workers the compiler crashed under.
fn watch() {
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    loop {
        let event = CRASH_EVENT.load(Ordering::Acquire);
        // SAFETY: the event lives as long as the process.
        unsafe { WaitForSingleObject(event as windows_sys::Win32::Foundation::HANDLE, INFINITE) };
        for slot in 0..MAX_SLOTS {
            if CRASHED[slot].swap(false, Ordering::AcqRel) {
                lost(slot);
            }
        }
    }
}

/// The worker at `slot` is gone with the pipeline it was making.
fn lost(slot: usize) {
    let job = {
        let mut jobs = ACTIVE_JOBS.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get_mut(slot).and_then(Option::take)
    };
    let Some((p, kind)) = job else {
        return;
    };
    tracing::error!(
        key = p.key,
        shaders = ?p.shaders,
        rip = format_args!("{:#x}", FAULT_RIP[slot].load(Ordering::Relaxed)),
        address = format_args!("{:#x}", FAULT_ADDR[slot].load(Ordering::Relaxed)),
        "the driver's compiler crashed making a pipeline: it is left out, the worker is replaced"
    );
    let known = bad_keys(|keys| !keys.insert(p.key.clone()));
    if !known && let Some(dir) = super::library::folder() {
        use std::io::Write;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(super::known::WARM_BAD_FILE));
        if let Ok(mut f) = file {
            let fingerprint = super::known::fingerprint();
            let reason = format!("ended the compiler in a run: {:?}", p.shaders);
            let _ = writeln!(f, "{}", super::known::format_bad_entry(&p.key, &fingerprint, &reason));
        }
    }
    let _ = p.made.set(None);
    if p.was_slow.swap(false, Ordering::Relaxed) {
        let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        queue.slow_now = queue.slow_now.saturating_sub(1);
        AVAILABLE.notify_all();
    }
    {
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
    if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
        drained();
    }
    if !spawn_worker(kind) {
        tracing::warn!("no worker to take the place of the one the compiler crashed under");
    }
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// The hashes of the shaders `p` is made of.
pub(crate) fn hashes(p: &Pending) -> String {
    let hashes: Vec<&str> = p.shaders.iter().map(|s| s.hash.as_str()).collect();
    hashes.join("+")
}

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// Waiting allowed per title frame, over all threads
/// (`MUD_PIPELINE_WAIT_MS`, 500; the overlay's menu changes it).
fn wait_budget() -> Duration {
    Duration::from_millis(crate::live::PIPELINE_WAIT_MS.get().max(0.0) as u64)
}

/// As [`wait_budget`], for passes over the screen (`MUD_SCREEN_WAIT_MS`,
/// 10 s; 0: like the others). Below the title's 30 s watchdog.
fn screen_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let millis = std::env::var("MUD_SCREEN_WAIT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
        Duration::from_millis(millis)
    })
}

/// Whether passes over the screen go before the others.
fn screens_first() -> bool {
    !screen_budget().is_zero()
}

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// Whether `p` was made and has no host pipeline (a shader of it did not
/// translate, or the host refused it): its draws are never run.
pub(crate) fn refused(p: &Pending) -> bool {
    matches!(p.made.get(), Some(None))
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    // A still-pending pipeline was requested by the title too. Prewarm it
    // on the next launch, even if this run never got to use it.
    if !p.used.load(Ordering::Relaxed) && !p.used.swap(true, Ordering::Relaxed) {
        super::library::note_used(&p.key);
    }
    if p.made.get().is_none() {
        // 2026-12-07 (Round 5, R5-1.5): a pipeline the driver's compiler
        // crashed or hung on before is left out here at once, not queued
        // behind the others and waited for (`MUD_PIPELINE_CRASHED_NO_WAIT`).
        if crashed_no_wait(crashed_no_wait_asked(), is_bad_key(&p.key)) {
            // The make's first test is that list: nothing is compiled.
            p.make();
            NOT_WAITED.fetch_add(1, Ordering::Relaxed);
            return p.made.get()?.as_ref();
        }
        start(p, REQUESTED);
        // One whose wait without a budget gave up (`MUD_PIPELINE_WAIT_MOST_S`)
        // waits within the frame's budget from then on (R5-1.5).
        if no_drop() && !p.gave_up.load(Ordering::Relaxed) {
            wait_for(p, crate::frame::current());
        } else {
            wait(p, crate::frame::current());
        }
    }
    p.made.get()?.as_ref()
}

/// `MUD_PIPELINE_CRASHED_NO_WAIT` (Round 5 R5-1.5, 2026-12-07; on by default
/// since 2026-12-10, `0` or `off` turns it off): a pipeline on the list of those the driver's compiler crashed
/// or hung on (`warm-bad.txt`) is left out at its first use, on the title's
/// thread: never queued, never waited for, counted ([`NOT_WAITED`]). Without
/// it such a pipeline is queued like any other and left out only when a worker
/// reaches it; under `MUD_PIPELINE_NO_DROP` the draw waits that long (on an
/// RX 7900 XTX, 7 Dec: compute `39f0e9aeb156a61c` 60 s behind 2,497 being
/// made, two hang dumps). larp's twin is its `make` (`larp-gpu`
/// `pipeline/make.rs`), which tests the list first and is run on the title's
/// thread when no worker has the pipeline.
fn crashed_no_wait_asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    // On by default (2026-12-10), at the user's word: "turn on all
    // reccomened switches ... to speed up game and make faster quicker, more
    // fps, less hitches". larp's `make` does the same unasked.
    *ON.get_or_init(|| crashed_no_wait_on(std::env::var("MUD_PIPELINE_CRASHED_NO_WAIT").ok().as_deref()))
}

/// Whether the switch's text leaves [`crashed_no_wait_asked`] on: unset or
/// anything but `0`/`off`.
fn crashed_no_wait_on(said: Option<&str>) -> bool {
    said.is_none_or(|v| !matches!(v.trim(), "0" | "off"))
}

/// Whether a pipeline is left out at once: the switch is on (`asked`) and it is
/// on the list (`listed`).
fn crashed_no_wait(asked: bool, listed: bool) -> bool {
    asked && listed
}

/// Pipelines left out at their first use by [`crashed_no_wait`].
static NOT_WAITED: AtomicU64 = AtomicU64::new(0);

/// `MUD_PIPELINE_WAIT_MOST_S=<s>` (Round 5 R5-1.5, 2026-12-07; unset is
/// [`WAIT_MOST_DEFAULT_S`] since 2026-12-10, no bound before): a wait without a budget (`MUD_PIPELINE_NO_DROP`) ends
/// after `s` seconds; that draw or dispatch goes without the pipeline, and
/// later ones wait within the frame's budget only, until it is made. A
/// compile the driver hangs in never ends, and without a bound the frame
/// waited for it until the hang dump (no frame begun for 20 s) and the player
/// closed the game: 19:39 run of 7 Dec. Below 20 for no hang dump; 0 or not a
/// number: unbounded. The twin is larp's `LARP_PIPELINE_WAIT_MOST_S`.
fn wait_most() -> Option<Duration> {
    static MOST: OnceLock<Option<Duration>> = OnceLock::new();
    *MOST.get_or_init(|| parse_wait_most(std::env::var("MUD_PIPELINE_WAIT_MOST_S").ok().as_deref()))
}

/// The bound of [`wait_most`] when the switch is not set (2026-12-10, the
/// user's "less hitches"): a compile the driver hangs in costs one draw
/// after 15 s instead of a freeze, below the 20 s of the hang dump.
const WAIT_MOST_DEFAULT_S: u64 = 15;

/// The bound of [`wait_most`] from the switch's text.
fn parse_wait_most(said: Option<&str>) -> Option<Duration> {
    let s: u64 = match said {
        None => WAIT_MOST_DEFAULT_S,
        Some(text) => text.trim().parse().ok()?,
    };
    (s > 0).then(|| Duration::from_secs(s))
}

/// Waits without a budget that reached [`wait_most`].
static GAVE_UP: AtomicU64 = AtomicU64::new(0);

/// Makes `p` on this thread if it is not made yet (waiting for a worker
/// that is making it); whether it has a host pipeline.
pub(crate) fn now(p: &Arc<Pending>) -> bool {
    p.make();
    p.made.get().is_some_and(|made| made.is_some())
}

/// At the title's creation of a pipeline: starts it at once if an earlier
/// run drew with it (during loading, so the world's first frames find it).
/// The first one holds the title's input with `MUD_PRELOAD_ALL` ([`hold`]).
pub(crate) fn early(p: &Arc<Pending>) {
    if preload_all() {
        static HELD: std::sync::Once = std::sync::Once::new();
        HELD.call_once(hold);
    }
    if !p.shaders.is_empty() && super::library::wanted_early(&p.key) {
        super::library::EARLY.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        p.early.store(true, Ordering::Relaxed);
        start(p, EARLY);
    }
}

/// `MUD_PRELOAD_ALL=1` (off by default; from larp, `make.rs` `listed` and
/// `holding_input`, cnf-amd 2026.12.05-amd-4.2, GPL-3.0-or-later): the
/// title gets no input from its first creation of a pipeline until no
/// pipeline has been queued or made for [`HOLD_EMPTY`]. Its menu shows and
/// the world cannot be started while the pipelines earlier runs drew with
/// are still being made (the start-up card says so, with what is left), so
/// none is compiled at its first draw in play or its draw dropped. The
/// workers' policy is the same (the slow quarter, the passes over the
/// screen, `mudskipper warm`'s cache); held once, at most [`HOLD_MOST`]:
/// the pipelines the title creates later are made beside it as before.
pub(crate) fn preload_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_PRELOAD_ALL").is_some_and(|v| v == "1"))
}

/// Whether the title's input is held ([`preload_all`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// How long the queue stays empty before the hold ends: the title creates
/// its menu's pipelines in bursts a moment apart.
const HOLD_EMPTY: Duration = Duration::from_secs(3);
/// The longest hold, whatever is still queued.
const HOLD_MOST: Duration = Duration::from_secs(600);

/// Whether the title gets no input yet ([`preload_all`]).
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Relaxed)
}

/// Holds the title's input and starts the thread that ends the hold.
fn hold() {
    HOLD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("mudskipper-preload-hold".into()).spawn(|| {
        let began = Instant::now();
        let mut empty_since: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_millis(250));
            // The most queued at once, the whole the "compile all" notice counts against (2026-12-13).
            HOLD_PEAK.fetch_max(WAITING.load(Ordering::Relaxed), Ordering::Relaxed);
            let empty = WAITING.load(Ordering::Relaxed) == 0;
            let since = if empty { *empty_since.get_or_insert_with(Instant::now) } else {
                empty_since = None;
                Instant::now()
            };
            let done = empty && since.elapsed() >= HOLD_EMPTY;
            if done || began.elapsed() >= HOLD_MOST {
                HOLD.store(false, Ordering::Relaxed);
                tracing::info!(
                    seconds = began.elapsed().as_secs(),
                    still_queued = WAITING.load(Ordering::Relaxed),
                    early = super::library::EARLY.load(Ordering::Relaxed),
                    "pipelines (MUD_PRELOAD_ALL): the title gets its input, the pipelines of earlier runs made"
                );
                return;
            }
        }
    });
    match spawned {
        Ok(_) => tracing::info!("pipelines (MUD_PRELOAD_ALL): the title's input is held until the pipelines of earlier runs are made"),
        Err(e) => {
            tracing::warn!(error = %e, "pipelines (MUD_PRELOAD_ALL): no thread to end the hold; the title's input is not held");
            HOLD.store(false, Ordering::Relaxed);
        }
    }
}

// The "compile all" notice (2026-12-13, the user: "the complie all should not allow you to click x for
// player on ps5 or a on xbox until they are all complied / if the user does click it it will give a
// popup mudskipper style saying you enabled complied all so we need to wait for it to finish to remove
// stutters and hitching"). With Always compile pipelines on, the launcher asks for the hold
// (`MUD_PRELOAD_ALL=1`, [`preload_all`]); a press of start while it holds (A or Menu on a pad, Cross or
// Options on a PlayStation one, Enter or Space) is told by `mudskipper-hle`'s input
// ([`start_pressed_while_held`]), and the overlay shows the notice ([`hold_notice`],
// `overlay::ui::compile_all_notice`) for [`NOTICE_FOR`] after the last such press. The twin of the CMAC
// Engine's (`cmac-gpu` `pipeline::make`): the same words, in the same order.

/// How long the notice stays after a press (2026-12-13).
const NOTICE_FOR: Duration = Duration::from_secs(8);
/// When start was last pressed while the input was held, milliseconds after [`NOTICE_EPOCH`] (0: never).
static NOTICE_PRESSED_MS: AtomicU64 = AtomicU64::new(0);
static NOTICE_EPOCH: OnceLock<Instant> = OnceLock::new();
/// The notice was said in the log (once a run).
static NOTICE_SAID: AtomicBool = AtomicBool::new(false);
/// The most pipelines queued at once during the hold ([`hold`]): the whole the notice counts against.
static HOLD_PEAK: AtomicU64 = AtomicU64::new(0);

/// Milliseconds after [`NOTICE_EPOCH`], from 1.
fn notice_now_ms() -> u64 {
    u64::try_from(NOTICE_EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1
}

/// A press of start while the title's input is held ([`holding_input`]): the notice shows (2026-12-13).
pub fn start_pressed_while_held() {
    if !holding_input() {
        return;
    }
    NOTICE_PRESSED_MS.store(notice_now_ms(), Ordering::Relaxed);
    if !NOTICE_SAID.swap(true, Ordering::Relaxed) {
        tracing::info!("pipelines: start pressed while the title waits for them (Always compile pipelines): the notice shows");
    }
}

/// [`hold_notice`]'s time: the input held and start pressed in the last [`NOTICE_FOR`] (milliseconds; a
/// press of 0 is none).
fn notice_due(held: bool, pressed_ms: u64, now_ms: u64) -> bool {
    held && pressed_ms != 0 && now_ms.saturating_sub(pressed_ms) < NOTICE_FOR.as_millis() as u64
}

/// The notice to show now (2026-12-13): the pipelines made of those the hold waits for, `(made, of)`,
/// while it shows; `None` otherwise.
pub(crate) fn hold_notice() -> Option<(u64, u64)> {
    if !notice_due(holding_input(), NOTICE_PRESSED_MS.load(Ordering::Relaxed), notice_now_ms()) {
        return None;
    }
    let waiting = WAITING.load(Ordering::Relaxed);
    let of = HOLD_PEAK.fetch_max(waiting, Ordering::Relaxed).max(waiting);
    Some((of - waiting, of))
}

/// Whether the frame's budget is one for all threads together: a thread
/// that waits takes what is left of it and gives back what it did not
/// use. Counted only when a wait had ended, the budget was one per thread:
/// each of the title's five recording threads began its first wait of a
/// frame with nothing counted yet and waited the whole half second, 2.5 s
/// of waiting in every frame in which pipelines were being made (runs
/// 34-49: "2504 ms waiting for pipelines" in each such frame).
/// On by default; `MUD_PIPELINE_WAIT_SHARED=0` counts as before.
fn shared_budget() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_PIPELINE_WAIT_SHARED").is_none_or(|v| v != "0"))
}

/// Waits for `p` while frame `frame` has budget left.
fn wait(p: &Arc<Pending>, frame: u64) {
    let screen = p.screen && screens_first();
    let budget = if screen { screen_budget() } else { wait_budget() };
    if budget.is_zero() {
        return;
    }
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now); of the passes over the screen too.
    static SPENT: [Mutex<(u64, Duration)>; 2] = [const { Mutex::new((u64::MAX, Duration::ZERO)) }; 2];
    let spent_of = &SPENT[usize::from(screen)];
    let shared = shared_budget();
    let left = {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        let left = budget.saturating_sub(spent.1);
        if shared {
            spent.1 += left;
        }
        left
    };
    if left.is_zero() {
        return;
    }
    if !screen && make_here() {
        hurry(p);
    }
    raise_maker(p);
    let waiting = crate::timeline::span("pipeline: first use waits for a host pipeline");
    let started = Instant::now();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner()).0;
    }
    drop(held);
    let waited = started.elapsed().min(left);
    waiting.end();
    if screen && waited > Duration::from_millis(500) {
        tracing::info!(
            ms = waited.as_millis() as u64,
            made = p.made.get().is_some(),
            shaders = ?p.shaders,
            "a pass over the screen was waited for (MUD_SCREEN_WAIT_MS=0: dropped past half a second a frame)"
        );
    }
    {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            if shared {
                spent.1 = spent.1.saturating_sub(left - waited);
            } else {
                spent.1 += waited;
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

const NOT_QUEUED: u8 = 0;
const EARLY: u8 = 1;
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

/// How many workers may make pipelines at once that are known to take long
/// and that no draw has asked for: a quarter of them. On a fresh cache (a
/// change of the translator or the driver) the early list begins with
/// programs that take tens of seconds each: all 16 workers were in them
/// through the whole of the title's loading, 97 pipelines made in 20 s, and
/// the first minute and a half of the world ran at 0.5 to 1.6 s a frame,
/// dropping up to 2,900 draws a frame (run shaders-1).
/// `MUD_PIPELINE_SLOW=0`: in the order the title creates them, as before.
fn slow_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if std::env::var_os("MUD_PIPELINE_SLOW").is_some_and(|v| v == "0") {
            usize::MAX
        } else {
            (worker_count(None, std::thread::available_parallelism().map_or(2, |n| n.get()), small_cpu()) / 4).max(1)
        }
    })
}

struct Queue {
    /// Requested passes over the screen: before all others, and the only ones
    /// [`SCREEN_WORKERS`] take.
    screen: VecDeque<Arc<Pending>>,
    early: VecDeque<Arc<Pending>>,
    /// Those of the early ones known to take long, and how many of them are
    /// being made ([`slow_limit`]).
    slow: VecDeque<Arc<Pending>>,
    slow_now: usize,
    requested: VecDeque<Arc<Pending>>,
    /// Claimed for a title thread that waits ([`hurry`]): only
    /// [`Kind::Rush`] workers take them.
    rush: VecDeque<Arc<Pending>>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            screen: VecDeque::new(),
            early: VecDeque::new(),
            slow: VecDeque::new(),
            slow_now: 0,
            requested: VecDeque::new(),
            rush: VecDeque::new(),
        }
    }

    /// Queues an unrequested pipeline or promotes one queued at creation.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        self.push_as(p, priority, slow_limit() != usize::MAX && super::library::slow(&p.key))
    }

    fn push_as(&mut self, p: &Arc<Pending>, priority: u8, slow: bool) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED && p.screen && screens_first() {
            self.screen.push_back(p.clone());
        } else if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if slow {
            self.slow.push_back(p.clone());
        } else {
            self.early.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    fn pop(&mut self, kind: Kind, slow_limit: usize) -> Option<Arc<Pending>> {
        if kind == Kind::Rush {
            return self.rush.pop_front();
        }
        // An early entry can have been promoted and claimed already; an
        // asked-for one claimed for a rush worker ([`hurry`]), or put
        // further forward as well ([`bump`]) and taken there.
        let unclaimed = |list: &mut VecDeque<Arc<Pending>>, state: u8| {
            std::iter::from_fn(|| list.pop_front()).find(|p| p.queue_state.load(Ordering::Relaxed) == state)
        };
        let mut p = unclaimed(&mut self.screen, REQUESTED);
        if p.is_none() && kind == Kind::Any {
            p = unclaimed(&mut self.requested, REQUESTED).or_else(|| unclaimed(&mut self.early, EARLY));
            if p.is_none() && self.slow_now < slow_limit {
                p = unclaimed(&mut self.slow, EARLY);
                if let Some(p) = &p {
                    p.was_slow.store(true, Ordering::Relaxed);
                    self.slow_now += 1;
                }
            }
        }
        let p = p?;
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(p)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// Start or promote work for a draw without waiting behind the entire early
/// list. Queue changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    if p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make();
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        // (One woken could be a worker that takes passes over the screen
        // alone: it would leave the pipeline to nobody.)
        AVAILABLE.notify_all();
    }
}

/// Workers that make passes over the screen alone, besides the others.
const SCREEN_WORKERS: usize = 2;

/// What a worker takes: anything, passes over the screen alone, or the
/// pipelines title threads wait for ([`hurry`]) alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Any,
    Screens,
    Rush,
}

/// Rush workers ([`hurry`]).
const RUSH_WORKERS: usize = 4;

fn next(kind: Kind) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(p) = queue.pop(kind, slow_limit()) {
            return p;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: `asked` (`MUD_PIPELINE_WORKERS`, 1 to
/// 64), else two thirds of the logical processors, 2 to 16. They run below the
/// title's own threads, and a cold cache queues hundreds at once. `small`:
/// the physical cores of a processor of fewer than eight with
/// `MUD_SMALL_CPU=1` ([`small_cpu`]): then at most one worker a core (at
/// least two), never more than without it.
fn worker_count(asked: Option<usize>, processors: usize, small: Option<usize>) -> usize {
    match asked {
        Some(n) => n.clamp(1, 64),
        None => {
            let usual = (processors * 2 / 3).clamp(2, 16);
            small.map_or(usual, |cores| usual.min(cores.max(2)))
        }
    }
}

/// `MUD_SMALL_CPU=1` (off unless set; the master plan's S3.4, "fewer
/// pipeline and subrender workers on CPUs under 8 cores", added 2026-12-06
/// with larp's twin `LARP_SMALL_CPU`): the physical cores of this processor
/// if they are fewer than eight, for [`worker_count`]. On six cores and
/// twelve threads the workers were eight, beside the title's fourteen
/// threads, each worker busy for the whole of a compile; one a core keeps
/// them off the second thread of the cores the title's threads run on. The
/// recording threads need nothing here: `MUD_RECORD_THREADS=auto` adds
/// none under twenty logical processors already. `None`: as before.
fn small_cpu() -> Option<usize> {
    static SMALL: OnceLock<Option<usize>> = OnceLock::new();
    *SMALL.get_or_init(|| {
        if !std::env::var_os("MUD_SMALL_CPU").is_some_and(|v| v == "1") {
            return None;
        }
        let cores = crate::cores::cores_and_threads().map(|(cores, _)| cores).filter(|&cores| cores < 8);
        tracing::info!(
            cores,
            "MUD_SMALL_CPU=1: {}",
            if cores.is_some() { "at most one pipeline worker a core" } else { "eight cores or more (or not known); nothing changes" }
        );
        cores
    })
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let workers = worker_count(
            std::env::var("MUD_PIPELINE_WORKERS")
                .ok()
                .and_then(|v| v.trim().parse().ok()),
            std::thread::available_parallelism().map_or(2, |n| n.get()),
            small_cpu(),
        );
        tracing::info!(workers, "pipeline workers");
        let screens = if screens_first() { SCREEN_WORKERS } else { 0 };
        let rush = if make_here() { RUSH_WORKERS } else { 0 };
        guard_start();
        for i in 0..workers + screens + rush {
            let kind = if i < workers {
                Kind::Any
            } else if i < workers + screens {
                Kind::Screens
            } else {
                Kind::Rush
            };
            if spawn_worker(kind) {
                running = true;
            }
        }
        running
    })
}

/// Starts one worker of `kind`.
fn spawn_worker(kind: Kind) -> bool {
    let slot = NEXT_SLOT.fetch_add(1, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name(match kind {
            Kind::Rush => format!("mudskipper-pipelines-rush-{slot}"),
            _ => format!("mudskipper-pipelines-{slot}"),
        })
        .spawn(move || {
            WORKER_SLOT.set(slot);
            // Below the title's own threads (loading, recording),
            // and the streaming one, which is below normal itself
            // (`MUD_PIPELINE_LOWEST=0`: level with it, as before). Rush
            // workers stay at normal: a title thread waits for each.
            let lowest = kind == Kind::Any && std::env::var_os("MUD_PIPELINE_LOWEST").is_none_or(|v| v != "0");
            let mut base = windows::Win32::System::Threading::THREAD_PRIORITY_NORMAL;
            if kind != Kind::Rush {
                // SAFETY: a plain call on our own thread.
                unsafe {
                    use windows::Win32::System::Threading::*;
                    let priority = if lowest { THREAD_PRIORITY_LOWEST } else { THREAD_PRIORITY_BELOW_NORMAL };
                    let _ = SetThreadPriority(GetCurrentThread(), priority);
                    base = priority;
                }
            }
            // (`MUD_PIPELINE_WAITED_RAISE`: raised while a title thread waits for its compile.)
            note_worker_thread(slot, base.0);
            loop {
                let p = next(kind);
                worker_takes(slot, &p);
                {
                    // (If the compiler crashes in here this thread never
                    // returns: `lost` does what follows for it.)
                    let _compile = Compile::begin(slot, &p, kind);
                    p.make();
                }
                worker_made(slot, &p);
                if kind == Kind::Rush {
                    MADE_RUSHED.fetch_add(1, Ordering::Relaxed);
                }
                if p.was_slow.load(Ordering::Relaxed) {
                    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                    queue.slow_now -= 1;
                    AVAILABLE.notify_all();
                }
                if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
                    drained();
                } else if !saves_when_idle() {
                    super::library::save(false);
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "no pipeline worker");
        false
    } else {
        true
    }
}

/// Whether the library is saved only when the workers run out of work
/// (`MUD_LIBRARY_SAVE_IDLE`, on; `0`: also every 20 s while they work,
/// as before). A save writes the whole library (0.26 to 1.5 GB) to disk on
/// one of the workers: while pipelines are being made is when the title
/// loads a scene, and reads its own assets from the same disk.
fn saves_when_idle() -> bool {
    crate::toggled!("MUD_LIBRARY_SAVE_IDLE")
}

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: logged after a batch of 10 or more, and
/// the cache saved (at most every 20 s).
fn drained() {
    use super::library::{EARLY, LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::info!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            started_early = EARLY.load(Ordering::Relaxed),
            "host pipelines all made"
        );
        tracing::info!("{}", super::library::paths_line());
        if feeds() || make_here() {
            // With the two counts of Round 5's R5-1.5 (2026-12-07): waits
            // that reached their bound, pipelines left out without a wait.
            let line = format!(
                "PIPELINES all made: made by rush workers {}, waits without a budget {} (longest {} ms, \
                 {} stopped at MUD_PIPELINE_WAIT_MOST_S), crashed-list pipelines left out without a wait {}, \
                 watchdog fed {} times, compiles raised while waited for {} (MUD_PIPELINE_WAITED_RAISE)",
                MADE_RUSHED.load(Ordering::Relaxed),
                WAITS_FOR.load(Ordering::Relaxed),
                LONGEST_WAIT_MS.load(Ordering::Relaxed),
                GAVE_UP.load(Ordering::Relaxed),
                NOT_WAITED.load(Ordering::Relaxed),
                FEEDS.load(Ordering::Relaxed),
                RAISED.load(Ordering::Relaxed),
            );
            tracing::info!("{line}");
            crate::overlay::recording_line(&line);
        }
    }
    super::library::save(false);
}

/// `MUD_PIPELINE_MAKE_HERE`: pipelines title threads wait for go ahead
/// of the queue ([`hurry`]). On by default since 2026-12-10, at the user's
/// word ("turn on all reccomened switches ... less hitches"): larp puts a
/// pipeline it waits for ahead of the queue by design. `0` turns it off.
fn make_here() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("MUD_PIPELINE_MAKE_HERE").ok().is_none_or(|v| v.trim() != "0");
        if on {
            tracing::info!(RUSH_WORKERS, "pipelines a title thread waits for go ahead of the queue (MUD_PIPELINE_MAKE_HERE)");
        }
        on
    })
}

/// Pipelines made by rush workers ([`hurry`]).
static MADE_RUSHED: AtomicU64 = AtomicU64::new(0);

/// Puts `p`, which a title thread is about to wait for, ahead of the
/// queue: a graphics pipeline no worker has taken is claimed for the rush
/// workers; a compute one (a driver can take many seconds over one, and
/// would hold a rush worker that long) goes to the front of the asked-for
/// queue.
fn hurry(p: &Arc<Pending>) {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let state = p.queue_state.load(Ordering::Relaxed);
    if state != EARLY && state != REQUESTED {
        return;
    }
    if p.graphics.is_some() || no_drop() {
        // The entries in the other lists are passed over from now on.
        p.queue_state.store(MAKING, Ordering::Relaxed);
        queue.rush.push_back(p.clone());
    } else if state == REQUESTED {
        // The entry further back is passed over once a worker has taken it.
        queue.requested.push_front(p.clone());
    }
    AVAILABLE.notify_all();
}

/// `MUD_PIPELINE_NO_DROP=1`: draws and dispatches wait for every pipeline
/// being made ([`wait_for`]), where the title's watchdog can be fed.
/// Mudskipper(1) had it on unless `0`; off unless set since the 2026-12-06
/// evening merge (plan rule 1: on by default only after an A/B on an AMD
/// and an NVIDIA card).
fn no_drop() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if !asked("MUD_PIPELINE_NO_DROP") {
            return false;
        }
        let known = HEARTBEAT.load(Ordering::Relaxed) != 0;
        if known {
            tracing::info!("draws and dispatches wait for every pipeline being made, however long (MUD_PIPELINE_NO_DROP)");
        } else {
            tracing::warn!("MUD_PIPELINE_NO_DROP: the title's watchdog is not known for this build; the frame's budget is kept");
        }
        known
    })
}

/// Whether the watchdog is fed ([`feeder`]): `MUD_WATCHDOG_FEED=1`, or
/// `MUD_PIPELINE_NO_DROP=1`, which needs it. (Off unless set since the
/// 2026-12-06 evening merge, plan rule 1; Mudskipper(1) had both on.)
fn feeds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| ["MUD_WATCHDOG_FEED", "MUD_PIPELINE_NO_DROP"].iter().any(|name| asked(name)))
}

/// A switch set to `1` (or `on`). Was Mudskipper(1)'s `on_unless_zero`
/// (on unless `0`) until the 2026-12-06 evening merge (plan rule 1).
fn asked(name: &str) -> bool {
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    std::env::var(name).map_or(true, |v| !matches!(v.trim(), "0" | "off"))
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);
/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);
/// Title threads waiting in [`wait_for`] now; the waits there so far, and
/// the longest.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);
static WAITS_FOR: AtomicU64 = AtomicU64::new(0);
static LONGEST_WAIT_MS: AtomicU64 = AtomicU64::new(0);

/// The title's watchdog heartbeat is at `at`: an aligned 8-byte time in
/// the title's data that three of its functions store as it advances. The
/// watchdog thread looks at it once a second and ends the process when it
/// has not changed for 30 looks in a row; only it reads the value, and
/// only to see whether it changed (larp-loader `hooks.rs`).
pub(crate) fn feed_watchdog_at(at: usize) {
    // (`is_multiple_of`, as CI's clippy asks, 2026-12-06.)
    if at == 0 || !at.is_multiple_of(8) {
        return;
    }
    HEARTBEAT.store(at, Ordering::Relaxed);
    if feeds() {
        feeder();
    }
}

/// Starts, once, the thread that feeds the title's watchdog twice a
/// second while pipelines are queued or being made ([`WAITING`]) or a title
/// thread waits for one ([`IN_WAIT`]). While the queue is not empty, and
/// not only while a title thread waits: at its start the title maps its
/// memory pool for hundreds of frames' worth of time without ending a
/// frame, and that stretch grows with what the workers compile beside it
/// (larp: 88 s with every pipeline compiled anew; three runs were ended by
/// the watchdog in it).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("mudskipper-watchdog-feed".into()).spawn(|| {
            let mut said = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0 && (WAITING.load(Ordering::Relaxed) != 0 || IN_WAIT.load(Ordering::Relaxed) != 0) {
                    // SAFETY: the heartbeat of this build of the title
                    // (`mudskipper_game::watchdog_heartbeat`, checked to lie
                    // in the image), an aligned 8-byte value in its mapped
                    // data; the title only stores times there and compares
                    // them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !said {
                        said = true;
                        tracing::info!("title's watchdog: fed while pipelines are being made (MUD_WATCHDOG_FEED)");
                    }
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Waits for `p` until it is made, however long that takes
/// (`MUD_PIPELINE_NO_DROP`); the watchdog is fed meanwhile ([`feeder`]).
/// With `MUD_PIPELINE_MAKE_HERE` it goes ahead of the queue first.
fn wait_for(p: &Arc<Pending>, frame: u64) {
    let _ = frame;
    if make_here() {
        hurry(p);
    }
    raise_maker(p);
    IN_WAIT.fetch_add(1, Ordering::Relaxed);
    let span = crate::timeline::span("pipeline: first use waits until a host pipeline is made");
    let started = Instant::now();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut said = Duration::from_secs(60);
    // The bound (`MUD_PIPELINE_WAIT_MOST_S`, R5-1.5, 2026-12-07).
    let most = wait_most();
    while p.made.get().is_none() {
        let tick = most.map_or(Duration::from_secs(1), |m| m.saturating_sub(started.elapsed()).min(Duration::from_secs(1)));
        held = done.wait_timeout(held, tick).unwrap_or_else(|e| e.into_inner()).0;
        if p.made.get().is_none() && most.is_some_and(|m| started.elapsed() >= m) {
            p.gave_up.store(true, Ordering::Relaxed);
            GAVE_UP.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                s = started.elapsed().as_secs(),
                being_made = waiting(),
                shaders = ?p.shaders,
                "pipeline: a draw or dispatch stopped waiting for it (MUD_PIPELINE_WAIT_MOST_S): it goes without it, and later ones wait within the frame's budget until it is made"
            );
            break;
        }
        if started.elapsed() >= said {
            said *= 2;
            tracing::warn!(
                s = started.elapsed().as_secs(),
                being_made = waiting(),
                shaders = ?p.shaders,
                "pipeline: a draw or dispatch is still waiting for it (MUD_PIPELINE_NO_DROP)"
            );
        }
    }
    drop(held);
    span.end();
    IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    WAITS_FOR.fetch_add(1, Ordering::Relaxed);
    LONGEST_WAIT_MS.fetch_max(started.elapsed().as_millis() as u64, Ordering::Relaxed);
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::PipelineWaitUs, started.elapsed().as_micros() as u64);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The "compile all" notice (2026-12-13), as the CMAC Engine's: 8 s after a press of start while
    /// the input is held, gone at once when the hold ends, never without a press; a press with the input
    /// not held does nothing.
    #[test]
    fn the_compile_all_notice_follows_the_press_and_the_hold() {
        assert!(!notice_due(true, 0, 5_000));
        assert!(notice_due(true, 1_000, 1_000));
        assert!(notice_due(true, 1_000, 8_999));
        assert!(!notice_due(true, 1_000, 9_000));
        assert!(!notice_due(false, 1_000, 1_500));
        if !holding_input() {
            start_pressed_while_held();
            assert_eq!(NOTICE_PRESSED_MS.load(Ordering::Relaxed), 0);
            assert_eq!(hold_notice(), None);
        }
    }

    // 2026-12-07 (Round 5, R5-1.5): the bound of a wait without a budget,
    // from the switch's text; none unless a whole number of seconds above 0.
    // Unset: 15 s since 2026-12-10.
    #[test]
    fn a_wait_without_a_budget_is_bounded_unless_asked_not_to_be() {
        assert_eq!(parse_wait_most(None), Some(Duration::from_secs(WAIT_MOST_DEFAULT_S)), "15 s without the switch");
        assert_eq!(parse_wait_most(Some("15")), Some(Duration::from_secs(15)));
        assert_eq!(parse_wait_most(Some(" 8 ")), Some(Duration::from_secs(8)));
        assert_eq!(parse_wait_most(Some("0")), None);
        assert_eq!(parse_wait_most(Some("soon")), None);
        assert_eq!(parse_wait_most(Some("-3")), None);
    }

    // 2026-12-07 (R5-1.5): a listed pipeline is left out at once only with the
    // switch on; one not on the list is queued and waited for as before.
    #[test]
    fn a_crashed_pipeline_is_left_out_at_once_only_when_asked() {
        assert!(crashed_no_wait(true, true));
        assert!(!crashed_no_wait(false, true), "off when switched off");
        assert!(!crashed_no_wait(true, false));
        // On by default since 2026-12-10; `0` or `off` turns it off.
        assert!(crashed_no_wait_on(None));
        assert!(crashed_no_wait_on(Some("1")));
        assert!(!crashed_no_wait_on(Some(" 0 ")));
        assert!(!crashed_no_wait_on(Some("off")));
        // Left out by the make itself, without a compile: the bad list is
        // the make's first test (`a_pipeline_on_the_bad_list_is_not_compiled`).
        let p = Pending::new(Vec::new(), None);
        assert!(!p.gave_up.load(Ordering::Relaxed), "a new pipeline has not given up a wait");
    }

    #[test]
    fn worker_count_follows_the_processors_and_the_switch() {
        assert_eq!(worker_count(None, 1, None), 2);
        assert_eq!(worker_count(None, 24, None), 16);
        assert_eq!(worker_count(None, 64, None), 16);
        assert_eq!(worker_count(Some(0), 24, None), 1);
        assert_eq!(worker_count(Some(20), 24, None), 20);
        // `MUD_SMALL_CPU=1` (2026-12-06): one a core under eight cores,
        // never more than before, at least two; a number asked for stands.
        assert_eq!(worker_count(None, 12, Some(6)), 6);
        assert_eq!(worker_count(None, 8, Some(4)), 4);
        assert_eq!(worker_count(None, 4, Some(4)), 2);
        assert_eq!(worker_count(None, 2, Some(1)), 2);
        assert_eq!(worker_count(Some(10), 12, Some(6)), 10);
    }

    /// A first use queues the pipeline and, within the budget, gets the
    /// worker's answer (here: no host pipeline for no shaders).
    #[test]
    fn first_use_is_made_by_a_worker() {
        let p = Arc::new(Pending::new(Vec::new(), None));
        assert!(ready(&p).is_none());
        assert_ne!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        let started = Instant::now();
        while p.made.get().is_none() && started.elapsed() < Duration::from_secs(10) {
            std::thread::yield_now();
        }
        assert!(matches!(p.made.get(), Some(None)));
    }

    /// `MUD_AMD_GLASS_PREPASS_SKIP` (2026-12-06, the plan's H3): a pipeline
    /// with the glass pre-pass among its programs, and only one, when asked.
    #[test]
    fn the_glass_pre_pass_is_left_out_only_when_asked() {
        let mut glass = super::super::made("ps", b"glass", &blake3::hash(b"glass"));
        glass.hash = AMD_GLASS_PREPASS.to_owned();
        let other = Arc::new(super::super::made("vs", b"other", &blake3::hash(b"other")));
        let glass = Arc::new(glass);
        assert!(glass_prepass_left_out(&[other.clone(), glass.clone()], true));
        assert!(!glass_prepass_left_out(&[other.clone(), glass], false));
        assert!(!glass_prepass_left_out(&[other], true));
        assert!(!glass_prepass_left_out(&[], true));
    }

    /// A pipeline the compiler crashed on is not made again: no compile.
    #[test]
    fn a_pipeline_on_the_bad_list_is_not_compiled() {
        let mut p = Pending::new(Vec::new(), None);
        p.key = "bad-pipeline-test".to_owned();
        bad_keys(|keys| keys.insert(p.key.clone()));
        let before = SKIPPED_BAD.load(Ordering::Relaxed);
        p.make();
        assert!(matches!(p.made.get(), Some(None)));
        assert!(SKIPPED_BAD.load(Ordering::Relaxed) > before);
    }

    #[test]
    fn pending_pipeline_is_recorded_for_the_next_launch() {
        let mut p = Pending::new(Vec::new(), None);
        p.key = "pending-pipeline-test".to_owned();
        // Simulate a worker that has taken the job but cannot finish it yet.
        p.queue_state.store(MAKING, Ordering::Relaxed);
        let p = Arc::new(p);

        assert!(!super::super::library::wanted_early(&p.key));
        assert!(ready(&p).is_none());
        assert!(p.made.get().is_none());
        assert!(super::super::library::wanted_early(&p.key));
    }

    #[test]
    fn draws_promote_early_pipelines_without_claiming_them_twice() {
        let earlier = Arc::new(Pending::new(Vec::new(), None));
        let promoted = Arc::new(Pending::new(Vec::new(), None));
        let requested = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();

        assert_eq!(queue.push(&earlier, EARLY), Some(true));
        assert_eq!(queue.push(&promoted, EARLY), Some(true));
        assert_eq!(queue.push(&requested, REQUESTED), Some(true));
        assert_eq!(queue.push(&promoted, REQUESTED), Some(false));
        assert_eq!(queue.push(&promoted, REQUESTED), None);

        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &requested));
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &promoted));
        assert_eq!(queue.push(&promoted, REQUESTED), None);
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &earlier));
        assert!(queue.pop(Kind::Any, 1).is_none());
    }

    #[test]
    fn pipelines_known_to_take_long_leave_workers_for_the_others() {
        let new = || Arc::new(Pending::new(Vec::new(), None));
        let (long, longer, asked, quick) = (new(), new(), new(), new());
        let mut queue = Queue::new();
        for p in [&long, &longer, &asked] {
            assert_eq!(queue.push_as(p, EARLY, true), Some(true));
        }
        assert_eq!(queue.push_as(&quick, EARLY, false), Some(true));
        // The quick one first, then one long one at a time; one a draw asks
        // for waits for nobody.
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &quick));
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &long));
        assert!(queue.pop(Kind::Any, 1).is_none());
        assert_eq!(queue.push_as(&asked, REQUESTED, true), Some(false));
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &asked));
        assert!(!asked.was_slow.load(Ordering::Relaxed));
        assert!(queue.pop(Kind::Any, 1).is_none());
        queue.slow_now -= 1;
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &longer));
        assert!(queue.pop(Kind::Any, 1).is_none());
    }

    /// Passes over the screen go before all others, and workers of their own
    /// take nothing else.
    #[test]
    fn passes_over_the_screen_go_first() {
        let of = |screen| {
            let mut p = Pending::new(Vec::new(), None);
            p.screen = screen;
            Arc::new(p)
        };
        let (world, screen) = (of(false), of(true));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&world, REQUESTED), Some(true));
        assert_eq!(queue.push(&screen, REQUESTED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(Kind::Screens, 1).unwrap(), &screen));
        assert!(queue.pop(Kind::Screens, 1).is_none());
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &world));
    }

    /// One claimed for the rush workers is taken by them alone, and passed
    /// over where it was queued before.
    #[test]
    fn a_claimed_pipeline_is_taken_by_rush_workers_alone() {
        let new = || Arc::new(Pending::new(Vec::new(), None));
        let (first, claimed) = (new(), new());
        let mut queue = Queue::new();
        assert_eq!(queue.push(&first, REQUESTED), Some(true));
        assert_eq!(queue.push(&claimed, REQUESTED), Some(true));
        // As `hurry` does under the lock.
        claimed.queue_state.store(MAKING, Ordering::Relaxed);
        queue.rush.push_back(claimed.clone());
        assert!(Arc::ptr_eq(&queue.pop(Kind::Rush, 1).unwrap(), &claimed));
        assert!(queue.pop(Kind::Rush, 1).is_none());
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &first));
        assert!(queue.pop(Kind::Any, 1).is_none());
    }

    /// One put at the front is made once: its entry further back is passed
    /// over.
    #[test]
    fn a_pipeline_put_at_the_front_is_taken_once() {
        let new = || Arc::new(Pending::new(Vec::new(), None));
        let (first, later) = (new(), new());
        let mut queue = Queue::new();
        assert_eq!(queue.push(&first, REQUESTED), Some(true));
        assert_eq!(queue.push(&later, REQUESTED), Some(true));
        queue.requested.push_front(later.clone());
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &later));
        assert!(Arc::ptr_eq(&queue.pop(Kind::Any, 1).unwrap(), &first));
        assert!(queue.pop(Kind::Any, 1).is_none());
    }
}
