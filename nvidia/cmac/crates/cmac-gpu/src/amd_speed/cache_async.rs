//! The AMD speed plan's `cache-async` lane (`research/speed-plan/exec/lanes.md` section 4, row 12):
//! its black-box codes 742-749 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 742 `amd.catalog_save` (sc-barriers-16): one shader-catalog append. aux 1 = the unlocked
//!   save (`CMAC_AMD_SAVE_UNLOCKED`), 0 = today's save timed under `CMAC_AMD_W0_COUNTERS`;
//!   words: shaders written, µs the container locks were held, µs of the file's `sync_data`
//!   (0 on the locked save: it runs inside the held time), bytes written.
//! - 743 `amd.cache_nosync` (sc-barriers-20): the shader cache writes entries without a flush
//!   (`CMAC_AMD_CACHE_NOSYNC`), each with a checksum mark a later process checks. aux 0 = turned
//!   on (at the host), 1 = every 256 writes, 2 = a check failed; words: entries written without
//!   a flush, marked entries found whole, marked entries found damaged (made again), 0.
//! - 744 `amd.blob_queue` (sc-barriers-19): the pipeline blob writer's counts, under
//!   `CMAC_AMD_W0_COUNTERS`. aux 0 = a save of the lists, 1 = the engine's end, 2 = a preparation
//!   pass's end, 3 = the diagnostics report; words: entries queued, written, left, most at once.
//!   Its runner half (`CMAC_AMD_BENCH_DRAIN`, Play's passes before the Benchmark flights) is the
//!   launcher's (`apps/mudskipper/src/launcher/cmac/bench_drain.rs`).
//! - 745 `bb.report_missing` (sc-streaming-25): the previous run's report, written by the
//!   launcher before the start (`CMAC_AMD_BB_REPORT_AT_START`), recorded once at the black box's
//!   start. aux 0 = the launcher's word read and the game's own write skipped, 1 = no usable word
//!   (the game writes it a minute in as today); words: ms the launcher took, outcome (0 none
//!   missing, 1 written, 2 failed, 3 no word), 0, 0. The launcher's half is
//!   `apps/mudskipper/src/launcher/cmac/bb_report.rs`.
//! - 746 `game.save_submit` (sc-barriers-18): one game save, written on the save worker
//!   (`CMAC_AMD_SAVE_ASYNC`) or in the title's call (timed under `CMAC_AMD_W0_COUNTERS`). See
//!   [`GameSave::words`]. The worker is `cmac-hle` `modules/xgamesave/save_async.rs`.
//! - 747 `game.save_wait` (sc-barriers-18): the title waited for queued saves (aux 0 another save
//!   operation, 1 the ending; words µs waited, saves queued, 0, 0). Recorded by `save_async.rs`.
//! - 748 `amd.view_guard` (sc-memory-09): the view-finish guard's find walk (`cmac`
//!   `heap_events.rs`, `without_unheld`), the probe of every listed object in the frame's instance
//!   map before the title's finish job. aux 0 = a window's counts with today's walk, 1 = the
//!   prefetching walk turned on (`CMAC_AMD_VIEW_GUARD_PREFETCH`, words 0), 2 = a window's counts
//!   with the prefetching walk; words: lists walked, entries walked, µs of the find walks, entries
//!   left out (unheld). Windows of 5 s, under `CMAC_AMD_W0_COUNTERS`. See [`ViewGuard`].
//!   sc-barriers-23 rides the same switch and event (no code of its own): with it on, the
//!   graphics queue's enqueue (`heap_events.rs`, `enqueue_pages`) reuses one freed-page list per
//!   thread instead of a new one per enqueue; aux 1 is recorded the first time either runs.
//! - 749 `xasync.delay` (sc-barriers-22): the task queues' delayed submits
//!   (`XTaskQueueSubmitDelayedCallback`, `XAsyncSchedule` with a delay; `cmac-hle`
//!   `modules/xasync.rs`). aux 0 = a window's counts with today's thread per delay, 1 = the one
//!   delay timer turned on (`CMAC_AMD_XASYNC_TIMER`, recorded once, words 0), 2 = a window's
//!   counts with the timer; words: delayed submits, threads started for them, most delay threads
//!   alive at once, `pack_u32x2(the caller thread that submitted most, its submits)`. Windows of
//!   5 s, under `CMAC_AMD_W0_COUNTERS`. See [`DelayWindow`]. The timer is `cmac-hle`
//!   `modules/xasync/delay_timer.rs`.

use std::time::{Duration, Instant};

use super::{Switch, w0};

/// sc-barriers-20: the shader cache (`cmac_pipeline::Cache`) publishes a translated entry
/// without `sync_all`, and checks a checksum mark beside it in a later process
/// (`Cache::set_unsynced`). The plan's proposed name `CMAC_CACHE_NOSYNC`, with the plan's prefix.
pub const CACHE_NOSYNC: &str = "CMAC_AMD_CACHE_NOSYNC";

/// `amd.cache_nosync` (sc-barriers-20).
pub const CACHE_NOSYNC_CODE: u16 = 743;

static NOSYNC: Switch = Switch::new(CACHE_NOSYNC);

/// sc-barriers-20, at the host's making (`host.rs`, beside `set_host_amd`): turns the shader
/// cache's unflushed writes on, on an AMD card with `CMAC_AMD_CACHE_NOSYNC` set. Otherwise
/// nothing at all: the cache keeps today's flush before every publish and writes no mark.
pub fn on_host(is_amd: bool) {
    if !nosync_for(NOSYNC.asked(), is_amd) {
        return;
    }
    cmac_pipeline::Cache::set_unsynced(report_nosync);
    note_nosync(NoSync::Started, cmac_pipeline::Cache::unsynced_counts());
}

/// Whether the shader cache writes without a flush: asked and an AMD card. Pure.
pub(crate) const fn nosync_for(asked: bool, amd: bool) -> bool {
    super::on_for(asked, amd)
}

/// Why `amd.cache_nosync` is recorded (its aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoSync {
    Started = 0,
    Counts = 1,
    Failed = 2,
}

/// The cache's report (every 256 writes, and on each failed check): a failed check where the fail
/// count grew since the last report.
fn report_nosync(counts: cmac_pipeline::Unsynced) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST_FAILS: AtomicU64 = AtomicU64::new(0);
    let before = LAST_FAILS.swap(counts.fails, Ordering::Relaxed);
    note_nosync(nosync_why(before, counts.fails), counts);
}

/// A failed check where the fail count grew, else the periodic counts. Pure.
pub(crate) const fn nosync_why(fails_before: u64, fails: u64) -> NoSync {
    if fails > fails_before { NoSync::Failed } else { NoSync::Counts }
}

/// The event's aux and words.
pub(crate) fn nosync_words(why: NoSync, c: cmac_pipeline::Unsynced) -> (u16, [u64; 4]) {
    (why as u16, [c.writes, c.verified, c.fails, 0])
}

/// The log line the plan row names.
pub(crate) fn nosync_line(c: cmac_pipeline::Unsynced) -> String {
    format!(
        "shader cache: writes {}, checksum fails {} (whole {}, no flush: {CACHE_NOSYNC})",
        c.writes, c.fails, c.verified
    )
}

fn note_nosync(why: NoSync, counts: cmac_pipeline::Unsynced) {
    let (aux, p) = nosync_words(why, counts);
    super::event(CACHE_NOSYNC_CODE, aux, p);
    tracing::info!("{}", nosync_line(counts));
}

/// sc-barriers-16: the shader catalog's append (`pipeline::created::append_shaders`) holds each
/// shader's container lock only to copy its bytes, not over the write and the `sync_data`.
pub const SAVE_UNLOCKED: &str = "CMAC_AMD_SAVE_UNLOCKED";

/// `amd.catalog_save` (sc-barriers-16).
pub const CATALOG_SAVE: u16 = 742;

static UNLOCKED: Switch = Switch::new(SAVE_UNLOCKED);

/// Whether the shader catalog's append runs without the container locks (sc-barriers-16): AMD
/// card and `CMAC_AMD_SAVE_UNLOCKED` set. Off by default and on every other card.
pub fn save_unlocked() -> bool {
    UNLOCKED.on()
}

/// For today's (locked) append: a start time only with the W0 counters on (AMD), else nothing.
pub fn locked_timer() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// Today's (locked) append ended: with [`locked_timer`]'s start, records how long the locks were
/// held (the whole write and sync). Nothing without a start.
pub fn note_locked(since: Option<Instant>, shaders: usize, bytes: u64) {
    if let Some(since) = since {
        note(Save { unlocked: false, shaders, held: since.elapsed(), sync: Duration::ZERO, bytes });
    }
}

/// The unlocked append ended (only called with [`save_unlocked`] on).
pub fn note_unlocked(shaders: usize, held: Duration, sync: Duration, bytes: u64) {
    note(Save { unlocked: true, shaders, held, sync, bytes });
}

/// One catalog append's figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Save {
    pub unlocked: bool,
    pub shaders: usize,
    pub held: Duration,
    pub sync: Duration,
    pub bytes: u64,
}

impl Save {
    /// The black-box event's aux and words.
    pub(crate) fn words(&self) -> (u16, [u64; 4]) {
        let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        (u16::from(self.unlocked), [self.shaders as u64, us(self.held), us(self.sync), self.bytes])
    }

    /// The log line the plan row names.
    pub(crate) fn line(&self) -> String {
        let (_, [n, held, sync, bytes]) = self.words();
        if self.unlocked {
            format!("catalog save: shaders {n}, locks held {held} µs, sync {sync} µs, bytes {bytes}")
        } else {
            format!("catalog save (locked): shaders {n}, locks held {held} µs (write and sync inside), bytes {bytes}")
        }
    }
}

fn note(save: Save) {
    let (aux, p) = save.words();
    super::event(CATALOG_SAVE, aux, p);
    tracing::info!("{}", save.line());
}

/// `amd.blob_queue` (sc-barriers-19): the pipeline blob writer's queue (`pipeline::blobs`).
pub const BLOB_QUEUE_CODE: u16 = 744;

/// Where the blob writer's counts were taken (the event's aux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobAt {
    /// A save of the lists (at most every 20 s while entries are written): on an end by force,
    /// the last of these is what the black box has.
    Save = 0,
    /// The engine's own end (`blobs::end`, after its 2 s wait).
    End = 1,
    /// The end of a preparation pass (`blobs::finish_preload`, acknowledged by the writer).
    Preparation = 2,
    /// The diagnostics report.
    Report = 3,
}

/// The blob writer's counts since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlobQueue {
    /// Entries given to the writer.
    pub queued: u64,
    /// Entries it wrote.
    pub written: u64,
    /// Entries given and not written yet.
    pub left: u64,
    /// The most not written at once.
    pub peak: u64,
}

/// sc-barriers-19: records the blob writer's counts `at` (event 744 and its line), with the W0
/// counters on (an AMD card and `CMAC_AMD_W0_COUNTERS`). Otherwise nothing: `counts` is not
/// even called, so the writer's path is today's.
pub fn note_blob_queue(at: BlobAt, counts: impl FnOnce() -> BlobQueue) {
    if !w0::on() {
        return;
    }
    let q = counts();
    let (aux, p) = blob_words(at, q);
    super::event(BLOB_QUEUE_CODE, aux, p);
    tracing::info!("{}", blob_line(at, q));
}

/// The event's aux and words: queued, written, left, peak.
pub(crate) const fn blob_words(at: BlobAt, q: BlobQueue) -> (u16, [u64; 4]) {
    (at as u16, [q.queued, q.written, q.left, q.peak])
}

/// The log line the plan row names.
pub(crate) fn blob_line(at: BlobAt, q: BlobQueue) -> String {
    let when = match at {
        BlobAt::End => "left at end",
        BlobAt::Preparation => "left at the preparation's end",
        BlobAt::Save | BlobAt::Report => "left now",
    };
    format!("blob writer: queued {}, written {}, {when} {} (most at once {})", q.queued, q.written, q.left, q.peak)
}

/// sc-streaming-25: the previous run's missing black-box report is written by the launcher just
/// before it starts the game (`apps/mudskipper/src/launcher/cmac/bb_report.rs`), and the game
/// skips its own (`blackbox::report_missing_later`, a minute in). The plan's proposed name.
pub const REPORT_AT_START: &str = "CMAC_AMD_BB_REPORT_AT_START";

/// The launcher's word: `<none|written|failed>,<ms>` (the launcher's `bb_report::DONE`).
pub const REPORT_DONE: &str = "CMAC_AMD_BB_REPORT_DONE";

/// `bb.report_missing` (sc-streaming-25).
pub const REPORT_MISSING_CODE: u16 = 745;

/// sc-streaming-25, at the black box's start (`blackbox::start`, in place of the bare
/// `report_missing_later()`): whether the launcher wrote the previous run's report, so that
/// the game does not. True only on an AMD card with `CMAC_AMD_BB_REPORT_AT_START` set and the
/// launcher's word [`REPORT_DONE`] saying `written` or `none`; then it records event 745 and
/// its line. Off (unset, or any other card): false at once, nothing recorded or logged, and the
/// game writes the report a minute in as today.
pub fn launcher_wrote_report() -> bool {
    if !super::switch(REPORT_AT_START) {
        return false;
    }
    let said = std::env::var(REPORT_DONE).ok();
    let plan = report_plan(said.as_deref());
    super::event(REPORT_MISSING_CODE, plan.aux, plan.words);
    tracing::info!("{}", plan.line);
    plan.skip
}

/// What the game does with the launcher's word (switch on, AMD).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportPlan {
    /// The game skips its own write a minute in.
    pub skip: bool,
    /// 0: the launcher's word read (it wrote, or none was missing), 1: no word or a word
    /// that it failed (the game keeps its own later write).
    pub aux: u16,
    /// ms the launcher took, outcome (0 none missing, 1 written, 2 failed, 3 no word), 0, 0.
    pub words: [u64; 4],
    /// The log line the plan row names.
    pub line: String,
}

/// The launcher's word read. Pure.
pub(crate) fn report_plan(said: Option<&str>) -> ReportPlan {
    let parsed = said.and_then(|s| {
        let (what, ms) = s.trim().split_once(',')?;
        let ms: u64 = ms.trim().parse().ok()?;
        let outcome = match what.trim() {
            "none" => 0,
            "written" => 1,
            "failed" => 2,
            _ => return None,
        };
        Some((outcome, ms))
    });
    match parsed {
        Some((outcome @ (0 | 1), ms)) => ReportPlan {
            skip: true,
            aux: 0,
            words: [ms, outcome, 0, 0],
            line: if outcome == 1 {
                format!("black box: previous run's report written by the launcher, {ms} ms ({REPORT_AT_START})")
            } else {
                format!("black box: previous run's report: none missing (the launcher looked, {ms} ms; {REPORT_AT_START})")
            },
        },
        Some((_, ms)) => ReportPlan {
            skip: false,
            aux: 1,
            words: [ms, 2, 0, 0],
            line: format!("black box: previous run's report not written by the launcher ({ms} ms); the game writes it a minute in"),
        },
        None => ReportPlan {
            skip: false,
            aux: 1,
            words: [0, 3, 0, 0],
            line: format!(
                "black box: {REPORT_AT_START} set but no word from the launcher ({REPORT_DONE}); the game writes the previous run's report a minute in"
            ),
        },
    }
}

/// sc-barriers-18: a game save's update (`XGameSaveSubmitUpdateAsync`) is written on a save
/// worker of ours instead of inside the title's call; the call stays pending until it is
/// written (`cmac-hle` `modules/xgamesave/save_async.rs`). The plan's proposed switch, with the
/// plan's prefix.
pub const SAVE_ASYNC: &str = "CMAC_AMD_SAVE_ASYNC";

/// `game.save_submit` (sc-barriers-18).
pub const SAVE_SUBMIT_CODE: u16 = 746;

static ASYNC_SAVE: Switch = Switch::new(SAVE_ASYNC);

/// Whether game saves are written off the title's thread (sc-barriers-18): an AMD card and
/// `CMAC_AMD_SAVE_ASYNC` set. Off by default and on every other card.
pub fn save_async() -> bool {
    ASYNC_SAVE.on()
}

/// Whether a game save is timed and recorded (event 746 and its line): the async save, or today's
/// save under `CMAC_AMD_W0_COUNTERS`. Both are AMD only; otherwise nothing is timed.
pub fn save_timed(asynchronous: bool) -> bool {
    asynchronous || w0::on()
}

/// One game save's figures (sc-barriers-18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameSave {
    /// Written on the save worker (the switch on), else inside the title's call.
    pub asynchronous: bool,
    /// The save failed (its HRESULT is negative).
    pub failed: bool,
    /// How long the title's call took: the copy and the queueing when asynchronous, the whole
    /// write when not.
    pub caller: Duration,
    /// How long the write took (the lock wait included).
    pub write: Duration,
    /// Bytes of blob data the update brings.
    pub bytes: u64,
    /// The title's thread (Windows thread id) and the thread that wrote it.
    pub caller_thread: u32,
    pub writer_thread: u32,
    /// Asynchronous saves still queued ahead of this one when it was queued.
    pub ahead: u32,
}

impl GameSave {
    /// The black-box event's aux and words: aux bit 0 async, bit 1 failed, bits 2-14 saves
    /// queued ahead (at most 8191); words µs of the title's call, µs of the write, bytes,
    /// `pack_u32x2(title's thread, writer's thread)`.
    pub fn words(&self) -> (u16, [u64; 4]) {
        let us = |d: Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        let ahead = self.ahead.min(0x1fff) as u16;
        let aux = u16::from(self.asynchronous) | u16::from(self.failed) << 1 | ahead << 2;
        let threads = mudskipper_blackbox::payload::pack_u32x2(u64::from(self.caller_thread), u64::from(self.writer_thread));
        (aux, [us(self.caller), us(self.write), self.bytes, threads])
    }

    /// The log line the plan row names: "game save: ms, thread T, async yes/no".
    pub fn line(&self) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let failed = if self.failed { ", failed" } else { "" };
        if self.asynchronous {
            format!(
                "game save: {:.2} ms in the title's call, written in {:.2} ms, thread {} (written on {}), async yes, {} bytes, {} ahead{failed}",
                ms(self.caller),
                ms(self.write),
                self.caller_thread,
                self.writer_thread,
                self.bytes,
                self.ahead
            )
        } else {
            format!(
                "game save: {:.2} ms, thread {}, async no, {} bytes{failed}",
                ms(self.caller),
                self.caller_thread,
                self.bytes
            )
        }
    }
}

/// Records one game save (event 746 and its line). Call it only where [`save_timed`] said yes.
pub fn note_game_save(save: &GameSave) {
    let (aux, p) = save.words();
    super::event(SAVE_SUBMIT_CODE, aux, p);
    tracing::info!("{}", save.line());
}

/// sc-memory-09 step 2: the view-finish guard's find walk prefetches the lines the next entries'
/// probes will read (their entity's skip byte and object, the object's generation, the map's first
/// group). A hint only: the same entries are found and left out, the full guard stays. The plan's
/// proposed switch, with the plan's prefix.
pub const VIEW_GUARD_PREFETCH: &str = "CMAC_AMD_VIEW_GUARD_PREFETCH";

/// `amd.view_guard` (sc-memory-09).
pub const VIEW_GUARD_CODE: u16 = 748;

/// How long a window of the guard's counts is before it is recorded.
const VIEW_GUARD_WINDOW: Duration = Duration::from_secs(5);

static GUARD_PREFETCH: Switch = Switch::new(VIEW_GUARD_PREFETCH);

/// Whether the view-finish guard's find walk prefetches (sc-memory-09 step 2): an AMD card and
/// `CMAC_AMD_VIEW_GUARD_PREFETCH` set. Off by default and on every other card. Records event 748
/// aux 1 and its line once, the first time it is on.
pub fn view_guard_prefetch() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TOLD: AtomicBool = AtomicBool::new(false);
    let on = GUARD_PREFETCH.on();
    if on && !TOLD.load(Ordering::Relaxed) && !TOLD.swap(true, Ordering::Relaxed) {
        super::event(VIEW_GUARD_CODE, 1, [0; 4]);
        tracing::info!(
            "view finish guard: the find walk prefetches the next entries' lines, the enqueue reuses its freed list ({VIEW_GUARD_PREFETCH})"
        );
    }
    on
}

/// sc-memory-09 step 1: a start time for the guard's find walk, only with the W0 counters on
/// (AMD), else nothing (nothing timed, counted or recorded).
#[inline]
pub fn view_guard_timer() -> Option<Instant> {
    w0::on().then(Instant::now)
}

/// The guard's counts of one window (sc-memory-09).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewGuard {
    /// Views whose list was walked.
    pub lists: u64,
    /// Entries the find walks probed (each list's count).
    pub entries: u64,
    /// µs of the find walks.
    pub us: u64,
    /// Entries left out (the map does not hold their object).
    pub unheld: u64,
    /// The walk prefetched.
    pub prefetch: bool,
}

impl ViewGuard {
    /// The black-box event's aux and words (aux 0 today's walk, 2 the prefetching walk).
    pub fn words(&self) -> (u16, [u64; 4]) {
        (if self.prefetch { 2 } else { 0 }, [self.lists, self.entries, self.us, self.unheld])
    }

    /// The log line the plan row names: "view finish guard: lists L, entries E, us U, unheld
    /// found X".
    pub fn line(&self, over: Duration) -> String {
        format!(
            "view finish guard: lists {}, entries {}, us {}, unheld found {} (over {:.1} s, prefetch {})",
            self.lists,
            self.entries,
            self.us,
            self.unheld,
            over.as_secs_f64(),
            if self.prefetch { "on" } else { "off" }
        )
    }
}

/// The window being counted: lists, entries, ns, unheld.
static GUARD_COUNTS: [w0::Counter; 4] = [const { w0::Counter::new() }; 4];
/// The window's start: ms since [`guard_epoch`] plus one; 0 not started.
static GUARD_START: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn guard_epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// One list's walk ended: with [`view_guard_timer`]'s start (taken before the find walk) and the
/// find walk's end `found`, counts the list, its `entries`, the walk's time and the `unheld`
/// entries left out; every 5 s records the window (event 748 and its line). Nothing without a
/// start.
pub fn note_view_guard(since: Option<Instant>, found: Instant, entries: usize, unheld: usize, prefetch: bool) {
    let Some(since) = since else {
        return;
    };
    let ns = u64::try_from(found.saturating_duration_since(since).as_nanos()).unwrap_or(u64::MAX);
    if let Some((window, over)) = count_view_guard(found, [1, entries as u64, ns, unheld as u64], prefetch) {
        let (aux, p) = window.words();
        super::event(VIEW_GUARD_CODE, aux, p);
        tracing::info!("{}", window.line(over));
    }
}

/// Adds one list's counts to the window; the window and its length when it is 5 s old (taken,
/// a new one begun).
fn count_view_guard(at: Instant, counts: [u64; 4], prefetch: bool) -> Option<(ViewGuard, Duration)> {
    use std::sync::atomic::Ordering;
    for (c, n) in GUARD_COUNTS.iter().zip(counts) {
        c.add_if(true, n);
    }
    let now = u64::try_from(at.saturating_duration_since(guard_epoch()).as_millis()).unwrap_or(u64::MAX - 1) + 1;
    let start = GUARD_START.load(Ordering::Relaxed);
    if start == 0 {
        let _ = GUARD_START.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        return None;
    }
    let over = Duration::from_millis(now.saturating_sub(start));
    if over < VIEW_GUARD_WINDOW || GUARD_START.compare_exchange(start, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return None;
    }
    let [lists, entries, ns, unheld] = GUARD_COUNTS.each_ref().map(w0::Counter::take);
    Some((ViewGuard { lists, entries, us: ns / 1000, unheld, prefetch }, over))
}

/// sc-barriers-22: a delayed submit waits on one timer thread with a deadline heap
/// (`cmac-hle` `modules/xasync/delay_timer.rs`) instead of a new thread per delay. Terminate still
/// runs the waiting tasks as canceled. The plan's proposed switch.
pub const XASYNC_TIMER: &str = "CMAC_AMD_XASYNC_TIMER";

/// `xasync.delay` (sc-barriers-22).
pub const XASYNC_DELAY_CODE: u16 = 749;

/// How long a window of the delayed-submit counts is before it is recorded.
const DELAY_WINDOW: Duration = Duration::from_secs(5);

/// Caller threads one window keeps apart (the rest are counted together, not named).
const DELAY_CALLERS: usize = 16;

static DELAY_TIMER: Switch = Switch::new(XASYNC_TIMER);

/// Whether delayed submits wait on the one delay timer (sc-barriers-22): an AMD card and
/// `CMAC_AMD_XASYNC_TIMER` set. Off by default and on every other card: a thread per delay, as
/// today. Records event 749 aux 1 and its line once, the first time it is on.
pub fn xasync_timer() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TOLD: AtomicBool = AtomicBool::new(false);
    let on = DELAY_TIMER.on();
    if on && !TOLD.load(Ordering::Relaxed) && !TOLD.swap(true, Ordering::Relaxed) {
        super::event(XASYNC_DELAY_CODE, 1, [0; 4]);
        tracing::info!("xasync: delayed submits wait on one delay timer ({XASYNC_TIMER})");
    }
    on
}

/// Whether delayed submits are counted (event 749 windows and their line): the W0 counters on an
/// AMD card. Off, nothing is counted, timed or recorded.
#[inline]
pub fn delay_counted() -> bool {
    w0::on()
}

/// One window's delayed-submit counts (sc-barriers-22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DelayWindow {
    /// Delayed submits.
    pub submits: u64,
    /// Threads started for them (a thread per delay; the timer's own thread once).
    pub threads: u64,
    /// Most delay threads alive at once (seen at a submit).
    pub most_alive: u64,
    /// The caller thread (Windows thread id) that submitted most, and its submits.
    pub caller: u32,
    pub caller_submits: u64,
    /// Different caller threads seen (16 named at most; any more add one).
    pub callers: u64,
    /// The delay timer was on.
    pub timer: bool,
}

impl DelayWindow {
    /// The black-box event's aux (0 a thread per delay, 2 the timer) and words.
    pub fn words(&self) -> (u16, [u64; 4]) {
        let caller =
            mudskipper_blackbox::payload::pack_u32x2(u64::from(self.caller), self.caller_submits.min(u64::from(u32::MAX)));
        (if self.timer { 2 } else { 0 }, [self.submits, self.threads, self.most_alive, caller])
    }

    /// The log line the plan row names: "delayed submits N/5 s, threads T".
    pub fn line(&self, over: Duration) -> String {
        format!(
            "xasync: delayed submits {}/{:.1} s, threads {} (most alive {}), caller thread {} ({} of them, {} callers), timer {}",
            self.submits,
            over.as_secs_f64(),
            self.threads,
            self.most_alive,
            self.caller,
            self.caller_submits,
            self.callers,
            if self.timer { "on" } else { "off" }
        )
    }
}

/// A window being counted.
#[derive(Debug, Default)]
pub(crate) struct DelayCounts {
    start: Option<Instant>,
    submits: u64,
    threads: u64,
    most_alive: u64,
    callers: Vec<(u32, u64)>,
    more_callers: bool,
}

static DELAY_COUNTS: std::sync::Mutex<DelayCounts> = std::sync::Mutex::new(DelayCounts {
    start: None,
    submits: 0,
    threads: 0,
    most_alive: 0,
    callers: Vec::new(),
    more_callers: false,
});

/// One delayed submit (call only where [`delay_counted`] said yes): from `caller` (Windows thread
/// id), `new_thread` if a thread was started for it, `alive` delay threads alive after it; every
/// 5 s records the window (event 749 and its line).
pub fn note_delay_submit(caller: u32, new_thread: bool, alive: u64, timer: bool) {
    let window = {
        let mut c = DELAY_COUNTS.lock().unwrap_or_else(|e| e.into_inner());
        count_delay(&mut c, Instant::now(), caller, new_thread, alive, timer)
    };
    if let Some((w, over)) = window {
        let (aux, p) = w.words();
        super::event(XASYNC_DELAY_CODE, aux, p);
        tracing::info!("{}", w.line(over));
    }
}

/// Adds one delayed submit to the window; the window and its length when it is 5 s old (taken,
/// the next one begun empty).
pub(crate) fn count_delay(
    c: &mut DelayCounts,
    at: Instant,
    caller: u32,
    new_thread: bool,
    alive: u64,
    timer: bool,
) -> Option<(DelayWindow, Duration)> {
    let start = *c.start.get_or_insert(at);
    c.submits += 1;
    c.threads += u64::from(new_thread);
    c.most_alive = c.most_alive.max(alive);
    if let Some((_, n)) = c.callers.iter_mut().find(|(t, _)| *t == caller) {
        *n += 1;
    } else if c.callers.len() < DELAY_CALLERS {
        c.callers.push((caller, 1));
    } else {
        c.more_callers = true;
    }
    let over = at.saturating_duration_since(start);
    if over < DELAY_WINDOW {
        return None;
    }
    let done = std::mem::take(c);
    let (caller, caller_submits) =
        done.callers.iter().copied().max_by_key(|&(t, n)| (n, std::cmp::Reverse(t))).unwrap_or((0, 0));
    let callers = done.callers.len() as u64 + u64::from(done.more_callers);
    let w = DelayWindow {
        submits: done.submits,
        threads: done.threads,
        most_alive: done.most_alive,
        caller,
        caller_submits,
        callers,
        timer,
    };
    Some((w, over))
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_unlocked_is_off_on_other_cards_and_unset() {
        // Another card: off whatever is asked.
        assert!(!super::super::test_card(false, save_unlocked));
        assert!(!super::super::on_for(true, false));
        // Unset (the tests do not set it): off on AMD too.
        if std::env::var_os(SAVE_UNLOCKED).is_none() {
            assert!(!super::super::test_card(true, save_unlocked));
        }
    }

    #[test]
    fn locked_timer_is_none_without_w0() {
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(locked_timer().is_none());
            // Nothing recorded, nothing logged.
            note_locked(None, 3, 30);
        }
    }

    #[test]
    fn cache_nosync_is_off_on_other_cards_and_unset() {
        // Another card: off whatever is asked, and the host's call leaves the cache as it is.
        assert!(!nosync_for(true, false));
        assert!(!nosync_for(false, true));
        assert!(nosync_for(true, true));
        if std::env::var_os(CACHE_NOSYNC).is_none() {
            on_host(false);
            on_host(true);
            assert!(!cmac_pipeline::Cache::unsynced(), "unset: today's flushed writes, no mark");
            assert_eq!(cmac_pipeline::Cache::unsynced_counts(), cmac_pipeline::Unsynced::default());
        }
    }

    #[test]
    fn cache_nosync_words_and_line() {
        let c = cmac_pipeline::Unsynced { writes: 512, verified: 30, fails: 2 };
        assert_eq!(nosync_words(NoSync::Counts, c), (1, [512, 30, 2, 0]));
        assert_eq!(nosync_words(NoSync::Started, c).0, 0);
        assert_eq!(nosync_words(NoSync::Failed, c).0, 2);
        assert_eq!(nosync_line(c), "shader cache: writes 512, checksum fails 2 (whole 30, no flush: CMAC_AMD_CACHE_NOSYNC)");
        assert_eq!(nosync_why(1, 2), NoSync::Failed);
        assert_eq!(nosync_why(2, 2), NoSync::Counts);
        assert!(super::super::plan_code(CACHE_NOSYNC_CODE));
    }

    #[test]
    fn blob_queue_is_nothing_without_w0() {
        // Off (another card, or the counters unset): the counts are never read, nothing recorded.
        if std::env::var_os(w0::SWITCH).is_none() {
            let mut read = false;
            note_blob_queue(BlobAt::End, || {
                read = true;
                BlobQueue::default()
            });
            assert!(!read, "off: the writer's counts are not even read");
        }
        assert!(!super::super::on_for(true, false));
    }

    #[test]
    fn blob_queue_words_and_line() {
        let q = BlobQueue { queued: 900, written: 850, left: 50, peak: 400 };
        assert_eq!(blob_words(BlobAt::End, q), (1, [900, 850, 50, 400]));
        assert_eq!(blob_words(BlobAt::Save, q).0, 0);
        assert_eq!(blob_words(BlobAt::Preparation, q).0, 2);
        assert_eq!(blob_words(BlobAt::Report, q).0, 3);
        assert_eq!(blob_line(BlobAt::End, q), "blob writer: queued 900, written 850, left at end 50 (most at once 400)");
        assert!(blob_line(BlobAt::Save, q).contains("left now 50"));
        assert!(super::super::plan_code(BLOB_QUEUE_CODE));
    }

    #[test]
    fn report_at_start_is_off_on_other_cards_and_unset() {
        // Another card: never skipped, whatever is asked or said; nothing recorded.
        assert!(!super::super::test_card(false, launcher_wrote_report));
        // Unset (the tests do not set it): today's write a minute in, on AMD too.
        if std::env::var_os(REPORT_AT_START).is_none() {
            assert!(!super::super::test_card(true, launcher_wrote_report));
        }
    }

    #[test]
    fn report_plan_reads_the_launchers_word() {
        let w = report_plan(Some("written,37"));
        assert!(w.skip);
        assert_eq!((w.aux, w.words), (0, [37, 1, 0, 0]));
        assert_eq!(w.line, "black box: previous run's report written by the launcher, 37 ms (CMAC_AMD_BB_REPORT_AT_START)");
        let n = report_plan(Some("none,2"));
        assert!(n.skip);
        assert_eq!(n.words, [2, 0, 0, 0]);
        // Failed, absent or garbled: the game keeps its own write.
        for said in [Some("failed,12"), None, Some(""), Some("written"), Some("maybe,3"), Some("written,x")] {
            let p = report_plan(said);
            assert!(!p.skip, "{said:?}");
            assert_eq!(p.aux, 1, "{said:?}");
        }
        assert_eq!(report_plan(Some("failed,12")).words, [12, 2, 0, 0]);
        assert_eq!(report_plan(None).words, [0, 3, 0, 0]);
        assert!(super::super::plan_code(REPORT_MISSING_CODE));
    }

    #[test]
    fn save_async_is_off_on_other_cards_and_unset() {
        assert!(!super::super::test_card(false, save_async));
        if std::env::var_os(SAVE_ASYNC).is_none() {
            assert!(!super::super::test_card(true, save_async));
        }
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(!save_timed(false), "off: today's save is not even timed");
        }
        assert!(save_timed(true));
    }

    #[test]
    fn game_save_words_and_line() {
        let s = GameSave {
            asynchronous: true,
            failed: false,
            caller: Duration::from_micros(250),
            write: Duration::from_micros(18_000),
            bytes: 4096,
            caller_thread: 7,
            writer_thread: 9,
            ahead: 2,
        };
        let (aux, p) = s.words();
        assert_eq!(aux, 1 | 2 << 2);
        assert_eq!(p[..3], [250, 18_000, 4096]);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[3]), [7, 9]);
        assert_eq!(
            s.line(),
            "game save: 0.25 ms in the title's call, written in 18.00 ms, thread 7 (written on 9), async yes, 4096 bytes, 2 ahead"
        );
        let sync = GameSave { asynchronous: false, failed: true, caller: Duration::from_millis(18), writer_thread: 7, ahead: 0, ..s };
        assert_eq!(sync.words().0, 2);
        assert_eq!(sync.line(), "game save: 18.00 ms, thread 7, async no, 4096 bytes, failed");
        let many = GameSave { ahead: 100_000, ..s };
        assert_eq!(many.words().0 >> 2, 0x1fff);
        assert!(super::super::plan_code(SAVE_SUBMIT_CODE));
    }

    #[test]
    fn save_words_and_line() {
        let s = Save {
            unlocked: true,
            shaders: 4,
            held: Duration::from_micros(12),
            sync: Duration::from_micros(3400),
            bytes: 9000,
        };
        assert_eq!(s.words(), (1, [4, 12, 3400, 9000]));
        assert_eq!(s.line(), "catalog save: shaders 4, locks held 12 µs, sync 3400 µs, bytes 9000");
        let l = Save { unlocked: false, sync: Duration::ZERO, ..s };
        assert_eq!(l.words().0, 0);
        assert!(l.line().starts_with("catalog save (locked): shaders 4, locks held 12 µs"));
    }

    #[test]
    fn view_guard_is_off_on_other_cards_and_unset() {
        // Another card: no prefetch and no timer, whatever is asked.
        assert!(!super::super::test_card(false, view_guard_prefetch));
        assert!(!super::super::on_for(true, false));
        if std::env::var_os(VIEW_GUARD_PREFETCH).is_none() {
            assert!(!super::super::test_card(true, view_guard_prefetch), "unset: today's walk on AMD too");
        }
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(super::super::test_card(true, view_guard_timer).is_none());
            assert!(super::super::test_card(false, view_guard_timer).is_none());
            // No start: nothing counted, recorded or logged.
            note_view_guard(None, Instant::now(), 900, 1, false);
        }
        assert!(super::super::plan_code(VIEW_GUARD_CODE));
    }

    #[test]
    fn xasync_timer_is_off_on_other_cards_and_unset() {
        // Another card: a thread per delay whatever is asked; nothing counted.
        assert!(!super::super::test_card(false, xasync_timer));
        assert!(!super::super::on_for(true, false));
        if std::env::var_os(XASYNC_TIMER).is_none() {
            assert!(!super::super::test_card(true, xasync_timer), "unset: a thread per delay on AMD too");
        }
        if std::env::var_os(w0::SWITCH).is_none() {
            assert!(!super::super::test_card(true, delay_counted));
            assert!(!super::super::test_card(false, delay_counted));
        }
        assert!(super::super::plan_code(XASYNC_DELAY_CODE));
    }

    #[test]
    fn delay_window_words_and_line() {
        let t0 = Instant::now();
        let mut c = DelayCounts::default();
        assert_eq!(count_delay(&mut c, t0, 7, true, 1, false), None);
        assert_eq!(count_delay(&mut c, t0 + Duration::from_secs(1), 7, true, 3, false), None);
        assert_eq!(count_delay(&mut c, t0 + Duration::from_secs(2), 9, true, 2, false), None);
        let (w, over) = count_delay(&mut c, t0 + Duration::from_secs(5), 7, false, 1, false).expect("5 s: the window");
        assert_eq!(over, Duration::from_secs(5));
        assert_eq!(
            w,
            DelayWindow { submits: 4, threads: 3, most_alive: 3, caller: 7, caller_submits: 3, callers: 2, timer: false }
        );
        // The next window begins empty.
        assert_eq!(count_delay(&mut c, t0 + Duration::from_secs(6), 1, false, 1, true), None);
        assert_eq!(c.submits, 1);
        let (aux, p) = w.words();
        assert_eq!(aux, 0);
        assert_eq!(p[..3], [4, 3, 3]);
        assert_eq!(mudskipper_blackbox::payload::unpack_u32x2(p[3]), [7, 3]);
        assert_eq!(DelayWindow { timer: true, ..w }.words().0, 2);
        assert_eq!(
            w.line(Duration::from_secs(5)),
            "xasync: delayed submits 4/5.0 s, threads 3 (most alive 3), caller thread 7 (3 of them, 2 callers), timer off"
        );
        // More than 16 callers: counted together, not named.
        let mut m = DelayCounts::default();
        for t in 0..20 {
            let _ = count_delay(&mut m, t0, t, false, 0, true);
        }
        let (w, _) = count_delay(&mut m, t0 + Duration::from_secs(5), 3, false, 0, true).expect("5 s");
        assert_eq!((w.callers, w.caller, w.caller_submits), (17, 3, 2));
    }

    #[test]
    fn view_guard_window_words_and_line() {
        let t0 = Instant::now();
        // The first list starts the window; one 2 s in adds to it; one 6 s in ends it.
        assert_eq!(count_view_guard(t0, [1, 100, 4_000, 0], false), None);
        assert_eq!(count_view_guard(t0 + Duration::from_secs(2), [1, 50, 2_500, 1], false), None);
        let (w, over) = count_view_guard(t0 + Duration::from_secs(6), [1, 10, 500, 0], false).expect("5 s: the window");
        assert_eq!(w, ViewGuard { lists: 3, entries: 160, us: 7, unheld: 1, prefetch: false });
        assert!(over >= Duration::from_secs(5));
        // The next window begins empty.
        assert_eq!(count_view_guard(t0 + Duration::from_secs(7), [1, 1, 1, 0], true), None);
        assert_eq!(w.words(), (0, [3, 160, 7, 1]));
        assert_eq!(ViewGuard { prefetch: true, ..w }.words().0, 2);
        assert_eq!(
            w.line(Duration::from_millis(5_000)),
            "view finish guard: lists 3, entries 160, us 7, unheld found 1 (over 5.0 s, prefetch off)"
        );
    }
}
