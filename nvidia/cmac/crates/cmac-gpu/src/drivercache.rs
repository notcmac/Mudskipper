//! The graphics driver's shader cache files, mapped into the process, kept
//! out of its working set.
//!
//! From DropItLikeItsHot (RicerBoy/DropItLikeItsHot, larp-dilih, GPL-3.0-or-later)
//! d5e78d19, fbd2a3a4, 84779706 and 46fd9740, `crates/cmac-gpu/src/drivercache.rs`,
//! ported 2026-12-10: its state at 46fd9740 (1.2.2), without its memory line
//! (`CMAC_MEMORY_LINE`, `memline.rs`, off by default there) and without the
//! later quiet-time trims (`CMAC_DRIVER_CACHE_QUIET`, 1.3 RC4, written there from
//! another package's note; not taken). The thread is started from the frame
//! line's second (`Host`'s meter), as there.
//!
//! NVIDIA's driver maps its disk cache of compiled shaders
//! (`%LOCALAPPDATA%\NVIDIA\DXCache\*.nvph`) whole into the process, and the
//! pages it has read stay in the process's working set: in one run at 1440p,
//! views of 8 and 2 GB with 6.9 GB of them in memory, of a working set of
//! 17.5 GB, while the PC had under 1 GB available and paged the layer's own
//! memory out (hundreds of reads from disk a second). They are pages of a
//! file, shared, so a task manager's private column never shows them.
//!
//! The driver reads its whole cache file in at the start (5 of the 8 GB in
//! the first two minutes, stale entries of earlier shader builds included)
//! and afterwards only the entries of the pipelines it makes. So each view
//! is taken out of the working set once, at the first look that finds it,
//! and never again (unless the PC runs short, below): what the start-up read
//! and nothing used since leaves, and every page the driver reads after that
//! stays where it is. A thread of its own looks every [`every`] seconds (the
//! driver maps one of its files only once loading is under way).
//! `VirtualUnlock` on memory that is not locked takes the pages out. They are
//! clean pages of a file, never in the page file: they go to the standby
//! list, still in memory and counted as available, and one read again is a
//! soft fault (or a read of the cache file, if the system has reused it).
//! Pieces of [`PIECE`] bytes with a pause between keep page faults of other
//! threads from waiting on the working set's lock for long.
//!
//! `CMAC_DRIVER_CACHE_TRIM`: seconds between looks, 0 for none (default
//! [`DEFAULT_EVERY`]).
//!
//! The looks stop after the first [`LOOKS`] unless the pressure re-trim is on:
//! each look walks the address space, and a look every minute all session hung
//! the game for seconds there (its 1.2; 46fd9740 went back to the first five).
//! While the PC has less than `CMAC_DRIVER_CACHE_PRESSURE_MB` available
//! (default [`DEFAULT_LOW_MB`], 0 never), every view is taken out again at
//! each look: those pages are the cheapest the system can have back (clean, a
//! soft fault if read again), where left in the working set the system trims
//! the layer's and the title's own pages beside them and reads them back from
//! the page file.
//!
//! Merged with vodka's version of the same module (skuza-oss/vodka,
//! GPL-3.0-or-later, `crates/cmac-gpu/src/drivercache.rs` at ed07de8 and
//! b766927), 2026-12-10: the walk of the address space skips each
//! allocation whole in a few queries ([`skip_allocation`]: the title's
//! reservations are tens of thousands of regions, and a region-by-region walk
//! took tens of seconds of a core there), views under 4 MiB are not asked
//! their file's name, the thread runs at the idle priority and rests a
//! millisecond every 128 allocations, and each piece is taken out only while
//! its range is still a view of the driver's cache ([`take_out`]). Our
//! switches, defaults and look count stay as they were.
//!
//! 2026-12-19, after a 4.9 s freeze on a 32 GB PC: the thread started only at
//! the frame line's first second, so its first look came a minute after the
//! title was in the world, minutes after the driver had read its 16 GB cache
//! view in during the pipeline preload (the PC down to 1 GB available, the
//! working set 19.5 GB, the title's own pages paged out). As in vodka 0.8.1
//! (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/drivercache.rs`:
//! `start` before the pipeline workers, `wait_for_pressure`, the burst check
//! after an uncached pipeline, and the re-trim of the same view only under
//! physical pressure while preloads are made), the thread now starts with
//! the pipeline workers ([`start`]); its first look comes [`FIRST`] after;
//! between looks it samples the PC's available memory each second and looks
//! at once after two samples under `CMAC_DRIVER_CACHE_EARLY_MB` (default
//! [`DEFAULT_EARLY_MB`], 0 never); an uncached pipeline asks for a look (the
//! driver maps its grown cache again, a fresh view); and a look under that
//! pressure while pipelines are still queued takes the views already done
//! out again too. Looks that were not scheduled stay [`GAP`] apart (a minute
//! once the scheduled ones are over and nothing is queued), so the walks of
//! the address space never come every few seconds in the world.
//!
//! 2026-12-21, the owner's preparation made 84,705 pipelines with 1 of its 16
//! workers: the driver read its cache (files of 32 and 16 GB by then) into 22 GB
//! of working set within 14 s, and this thread, asked at once, never finished
//! taking them out: at the idle priority beside busy workers it got no processor
//! for the whole 197 s. So while pipelines are made in bulk the thread runs at the
//! normal priority ([`Pace`]); in the launcher's preparation, where no title runs,
//! it also looks four times a second, may look again after [`GAP_PREPARING`], and
//! does not rest between pieces. In the world it is idle, as before.
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_EVERY: u64 = 60;
/// The first look, after the thread starts (vodka 0.8.1 looks once the
/// title's render phases are made, its `warm_at_startup`).
const FIRST: Duration = Duration::from_secs(5);
/// Available memory, in MB, under which the next look comes early.
const DEFAULT_EARLY_MB: u64 = 4096;
/// The least time between looks that were not scheduled, while looks are
/// scheduled or pipelines queued; [`GAP_LATER`] after.
const GAP: Duration = Duration::from_secs(10);
const GAP_LATER: Duration = Duration::from_secs(60);
/// The least time between them in the launcher's preparation (2026-12-21).
const GAP_PREPARING: Duration = Duration::from_secs(2);
/// The least time between them before the world shows (2026-12-22): a view the
/// driver maps then is found within seconds, not at the next minute's look.
const GAP_START: Duration = Duration::from_secs(2);
/// Scheduled looks while the start pass or the render phases' fence is under
/// way (2026-12-22); they are not among the first [`LOOKS`].
const START_EVERY: Duration = Duration::from_secs(5);
/// While views are taken out before the world shows, the address space is
/// walked again this often for a view the driver mapped meanwhile (2026-12-22).
const RELOOK: Duration = Duration::from_secs(2);
/// What is taken out of one view before the next view's turn ([`take_all`]).
const CHUNK: usize = 16 * PIECE;

/// How the thread works now (2026-12-21).
///
/// 2026-12-22, the stutter at the start of play: `Bulk` was the start pass and
/// the render phases' fence only, with a look at most every [`GAP`], a rest
/// between pieces, and the idle priority again from the menu on. In the owner's
/// 13 newest runs the 32 GB view was found 3 to 4 s into the start and its
/// take-out ended 53 to 68 s later, the 16 GB view 20 to 60 s after that (in play
/// in 6 of them), while the memory guard stood paused for want of that memory.
/// So `Bulk` is now everything before the world shows (the start pass, the menu,
/// the world's load and the fence): normal priority, no rest between pieces, a
/// sample four times a second, a look at most every [`GAP_START`], and the views
/// taken out in turns with a new look every [`RELOOK`] ([`take_all`]). Once the
/// world shows it is `Idle`, as before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    /// In the world: at the idle priority.
    Idle,
    /// Before the world shows: the start pass, the menu, the fence.
    Bulk,
    /// The launcher's preparation: no title runs.
    Preparing,
}

impl Pace {
    fn of(preparing: bool, before_world: bool) -> Pace {
        if preparing {
            Pace::Preparing
        } else if before_world {
            Pace::Bulk
        } else {
            Pace::Idle
        }
    }

    /// Now, this thread's priority set to match.
    fn now() -> Pace {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE, THREAD_PRIORITY_NORMAL};
        thread_local!(static SET: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) });
        let pace = Pace::of(crate::pipeline::preparing(), crate::pipeline::before_world());
        let idle = pace == Pace::Idle;
        if SET.replace(Some(idle)) != Some(idle) {
            // SAFETY: this thread's own pseudo handle.
            unsafe { SetThreadPriority(GetCurrentThread(), if idle { THREAD_PRIORITY_IDLE } else { THREAD_PRIORITY_NORMAL }) };
        }
        pace
    }

    /// Between samples of the available memory.
    fn step(self) -> Duration {
        if self == Pace::Idle { STEP } else { Duration::from_millis(250) }
    }

    /// Between pieces taken out.
    fn rest(self) -> Duration {
        if self == Pace::Idle { Duration::from_millis(2) } else { Duration::ZERO }
    }

    /// The least time between unscheduled looks ([`gap`] in the world).
    fn gap(self, scheduled_left: bool, queued: bool) -> Duration {
        match self {
            Pace::Preparing => GAP_PREPARING,
            Pace::Bulk => GAP_START,
            Pace::Idle => gap(scheduled_left, queued),
        }
    }

    /// Whether the address space is walked again while views are taken out
    /// ([`RELOOK`]): never in the world.
    fn relooks(self) -> bool {
        self != Pace::Idle
    }

    /// Whether the views done already may be taken out again, `since` their last
    /// take-out: before the world the looks come every [`GAP_START`], and the
    /// re-trim under pressure keeps the [`GAP`] it had (2026-12-22).
    fn retrim_rested(self, since: Option<Duration>) -> bool {
        self != Pace::Bulk || since.is_none_or(|s| s >= GAP)
    }
}

/// Until the next scheduled look, and whether this one counts among the first
/// [`LOOKS`]: every [`START_EVERY`] and uncounted while the start pass or the
/// fence is under way (`bulk`), else every `every`, counted, as before
/// (2026-12-22).
fn scheduled(bulk: bool, every: Duration) -> (Duration, bool) {
    if bulk { (every.min(START_EVERY), false) } else { (every, true) }
}

/// Whether the thread runs and looks early under memory pressure (vodka
/// 0.8.1's `pressure_check_pending`, skuza-oss/vodka, GPL-3.0-or-later,
/// `crates/larp-gpu/src/drivercache.rs:15-19`; ported 2026-12-22): only then
/// are drawn pipelines held back for a trim (`crate::pipeline`'s hold).
static PRESSURE_TRIMS: AtomicBool = AtomicBool::new(false);

pub(crate) fn pressure_trims() -> bool {
    PRESSURE_TRIMS.load(Ordering::Relaxed)
}

/// Between samples of the available memory.
const STEP: Duration = Duration::from_secs(1);

/// An uncached pipeline was made since the last look (vodka 0.8.1's
/// `PENDING`).
static PENDING: AtomicBool = AtomicBool::new(false);

/// Called after the driver made a pipeline of no blob of ours: the driver may
/// have grown and mapped its cache file again (vodka 0.8.1's
/// `uncached_pipeline_created`). Only a flag; the thread looks at its pace.
pub(crate) fn uncached_pipeline_created() {
    PENDING.store(true, Ordering::Relaxed);
}

/// `CMAC_DRIVER_CACHE_EARLY_MB`: available MB under which the next look
/// comes early, 0 for never.
fn early_mb() -> u64 {
    std::env::var("CMAC_DRIVER_CACHE_EARLY_MB")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_EARLY_MB)
}

/// Why a look is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    Scheduled,
    /// Two samples in a row under `CMAC_DRIVER_CACHE_EARLY_MB`.
    Pressure,
    /// An uncached pipeline was made.
    Burst,
}

/// The least time between unscheduled looks.
fn gap(scheduled_left: bool, queued: bool) -> Duration {
    if scheduled_left || queued { GAP } else { GAP_LATER }
}

/// Whether a look under pressure takes the views done already out again:
/// only while pipelines are queued (vodka 0.8.1's trial rule; in the world a
/// re-trim each minute made the driver read its cache back in, larp-dilih
/// 49d9a7c), or with `CMAC_DRIVER_CACHE_PRESSURE_MB` as before.
fn retrims(why: Why, queued: bool, short: bool) -> bool {
    short || (why == Why::Pressure && queued)
}

/// Waits until `deadline` (none: no more scheduled looks), or until two
/// samples in a row are under `early_mb`, or an uncached pipeline was made,
/// whichever is first, keeping unscheduled looks `gap` after `last`.
fn wait(deadline: Option<Instant>, early_mb: u64, last: Option<Instant>) -> Why {
    let mut low = false;
    loop {
        let now = Instant::now();
        if deadline.is_some_and(|d| now >= d) {
            return Why::Scheduled;
        }
        let queued = crate::pipeline::making() > 0 || crate::pipeline::memory_wanted();
        let pace = Pace::now();
        let rested = last.is_none_or(|l| now.duration_since(l) >= pace.gap(deadline.is_some(), queued));
        let short = early_mb != 0
            && crate::host::available_physical_ram().is_some_and(|a| a < early_mb << 20);
        if rested && low && short {
            return Why::Pressure;
        }
        low = short;
        if rested && PENDING.swap(false, Ordering::Relaxed) {
            return Why::Burst;
        }
        let step = deadline.map_or(pace.step(), |d| d.saturating_duration_since(now).min(pace.step()));
        std::thread::sleep(step);
    }
}
/// Looks after which a view found new is said to be mapped late, and after
/// which the looks stop (unless the pressure re-trim is on).
const LOOKS: u32 = 5;
/// Available memory under which views are taken out again, in MB.
// 0 = off by default: in larp-dilih 1.2 (3072) the re-trim each minute under
// memory pressure made the driver page its cache back in, hanging the game
// for seconds (49d9a7c).
const DEFAULT_LOW_MB: u64 = 0;
const PIECE: usize = 64 << 20;
/// The system's page (vodka's [`skip_allocation`] aligns its probes to it).
const PAGE: usize = 4096;
/// Views smaller than this are not asked their file's name: the driver's
/// cache files it maps are gigabytes (vodka's `MIN_CACHE_REGION`, 2026-12-10).
const MIN_CACHE_VIEW: usize = 4 << 20;

/// Seconds between looks, 0 for none.
fn every() -> u64 {
    std::env::var("CMAC_DRIVER_CACHE_TRIM")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_EVERY)
}

/// `CMAC_DRIVER_CACHE_PRESSURE_MB`: available MB under which every view is
/// taken out again at each look, 0 for never.
fn low_mb() -> u64 {
    std::env::var("CMAC_DRIVER_CACHE_PRESSURE_MB")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_LOW_MB)
}

/// Whether the views are taken out again: the PC has under `low_mb`
/// available (and `low_mb` is not 0).
fn short_of_memory(available: u64, low_mb: u64) -> bool {
    low_mb != 0 && available < low_mb << 20
}

/// Whether a mapped file is the driver's shader cache, by its path as the
/// system gives it (`\Device\HarddiskVolume3\Users\...\NVIDIA\DXCache\x.nvph`).
fn is_driver_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\nvidia\\dxcache\\")
}

/// Starts the thread once, if it has not started (the frame line's second
/// calls this; the pipeline workers' start calls [`start`] earlier).
pub(crate) fn second() {
    start();
}

/// Starts the thread once: from the pipeline workers' start, before the
/// preload has the driver read its cache in (vodka 0.8.1 starts its own
/// there, `drivercache::start` in `workers`), or from the frame line's
/// second.
pub(crate) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        // (Both callers ask on an NVIDIA card only: the warm-map's gate, 2026-12-22.)
        ON_NVIDIA.store(true, Ordering::Relaxed);
        let every = every();
        if every == 0 {
            tracing::info!(
                "driver shader cache: left in the working set (CMAC_DRIVER_CACHE_TRIM=0)"
            );
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("cmac driver cache trim".into())
            .spawn(move || run(every));
        PRESSURE_TRIMS.store(spawned.is_ok() && early_mb() != 0, Ordering::Relaxed);
        TRIMMER_RUNS.store(spawned.is_ok(), Ordering::Relaxed);
    });
}

fn run(every: u64) {
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later): the walks and the takes out
    // at the idle priority, so they never wait the title's or the host's threads
    // on a processor of few cores (2026-12-10); but while pipelines are made in
    // bulk ([`Pace`], 2026-12-21).
    Pace::now();
    let low_mb = low_mb();
    let early_mb = early_mb();
    let mut done = Vec::new();
    let mut looks = 0u32;
    let mut last: Option<Instant> = None;
    // When views were last taken out ([`Pace::retrim_rested`]).
    let mut taken: Option<Instant> = None;
    // The views seen so far, by their base ([`first_seen`]).
    let mut seen: Vec<usize> = Vec::new();
    let mut deadline = Some(Instant::now() + FIRST);
    loop {
        let why = wait(deadline, early_mb, last);
        // (Counted for the warm-map's wait, [`look_now`]: 2026-12-22.)
        let look = LOOKS_BEGUN.fetch_add(1, Ordering::Relaxed) + 1;
        if why == Why::Scheduled {
            let (next, counted) = scheduled(crate::pipeline::bulk_building(), Duration::from_secs(every));
            looks = looks.saturating_add(u32::from(counted));
            deadline = (looks < LOOKS || low_mb != 0).then(|| Instant::now() + next);
        }
        let found = find();
        last = Some(Instant::now());
        let new = first_seen(&mut seen, &found);
        say_first_seen(&new, found.len(), "a look");
        if !new.is_empty() {
            keep_names(&found);
        }
        let fresh_views = fresh(found.clone(), &done);
        let available = crate::host::available_physical_ram().unwrap_or(u64::MAX);
        // (Pipelines the memory guard kept back wait for this memory too: 2026-12-22.)
        let queued = crate::pipeline::making() > 0 || crate::pipeline::memory_wanted();
        let short = short_of_memory(available, low_mb);
        let again = retrims(why, queued, short)
            && Pace::now().retrim_rested(taken.map(|t| t.elapsed()))
            && found.len() > fresh_views.len();
        let views = if again { found } else { fresh_views };
        if why != Why::Scheduled && !views.is_empty() {
            tracing::info!(
                "driver shader cache: a look before its time ({why:?}; the PC has {} MB available, CMAC_DRIVER_CACHE_EARLY_MB {early_mb}; pipelines queued {queued})",
                available >> 20
            );
        }
        if !views.is_empty() {
            let before = working_set();
            // (A view whose range stopped being the cache's while it was taken out
            // is looked at again next time: vodka's check, 2026-12-10.)
            // 2026-12-22: in turns, and before the world shows with a new look every
            // [`RELOOK`] for a view the driver maps meanwhile (its second cache file),
            // which joins the turns ([`take_all`]).
            let done_before = done.clone();
            let mut relooked = Instant::now();
            let began = relooked;
            let (views, skipped) = take_all(
                views,
                &mut done,
                |known| {
                    if !Pace::now().relooks() || relooked.elapsed() < RELOOK {
                        return Vec::new();
                    }
                    let found = find();
                    let new = first_seen(&mut seen, &found);
                    say_first_seen(&new, found.len(), "a take-out");
                    if !new.is_empty() {
                        keep_names(&found);
                    }
                    let more = found.into_iter().filter(|v| !known.contains(&v.0) && !done_before.contains(&v.0)).collect();
                    relooked = Instant::now();
                    more
                },
                |base, at, n| {
                    take_out(at, n, || Pace::now().rest(), |at, n| {
                        still_view(base, at)
                            && still_view(base, at + n - 1)
                            && mapped_path(at).is_some_and(|p| is_driver_cache(&p))
                    })
                },
            );
            taken = Some(Instant::now());
            let after = working_set();
            // The memory guard reads the memory again now, not at its next sample
            // (vodka 0.8.1 resamples its drawn preloads after a trim,
            // `resample_drawn_preloads`; ported 2026-12-22).
            crate::pipeline::memory_freed();
            let mb = |b: u64| b >> 20;
            // How long a take-out lasts was never in a log: a view of 32 GB took about
            // a minute at the start, by the times of two other lines (2026-12-22; read
            // by `hitch-summary.ps1`). The two lines below keep their words.
            tracing::info!(
                views = views.len(),
                mb = mb(views.iter().map(|v| v.1 as u64).sum()),
                ms = began.elapsed().as_millis() as u64,
                again,
                skipped,
                world_showing = !crate::pipeline::before_world(),
                available_before_mb = mb(available),
                available_mb = mb(crate::host::available_physical_ram().unwrap_or(u64::MAX)),
                "driver shader cache: a take-out ended"
            );
            if again {
                tracing::info!(
                    "driver shader cache: the PC has {} MB available (under CMAC_DRIVER_CACHE_PRESSURE_MB {low_mb}, or under CMAC_DRIVER_CACHE_EARLY_MB {early_mb} while pipelines are queued): {} views of {} MB taken out of the working set again; the working set {} -> {} MB; pieces skipped as the range was no longer that view {skipped}",
                    mb(available),
                    views.len(),
                    mb(views.iter().map(|v| v.1 as u64).sum()),
                    mb(before),
                    mb(after),
                );
            } else {
                tracing::info!(
                    "driver shader cache: {} views of {} MB taken out of the working set once{}; the working set {} -> {} MB; pieces skipped as the range was no longer that view {skipped}",
                    views.len(),
                    mb(views.iter().map(|v| v.1 as u64).sum()),
                    if looks > LOOKS { " (mapped late)" } else { "" },
                    mb(before),
                    mb(after),
                );
            }
        }
        // Each look walks the address space (`find`) while the title maps and
        // unmaps memory: in larp-dilih 1.2, looking every minute all session
        // hung the game for seconds each minute. As in its 1.1 and 1.2.2, the
        // scheduled looks are only the first LOOKS, unless the pressure re-trim
        // was asked for; after them (2026-12-19, as vodka 0.8.1) only memory
        // pressure or an uncached pipeline brings a look, a minute apart at
        // least once nothing is queued ([`gap`]).
        LOOKS_ENDED.store(look, Ordering::Relaxed);
    }
}

/// The views of `found` whose base is not among those taken out already.
fn fresh(found: Vec<(usize, usize)>, done: &[usize]) -> Vec<(usize, usize)> {
    found.into_iter().filter(|v| !done.contains(&v.0)).collect()
}

/// Takes `views` (base and length) out of the working set, [`CHUNK`] bytes of
/// each in turn: `take(base, at, n)` takes `[at, at + n)` of the view at `base`
/// and returns the pieces it skipped ([`take_out`]). After each round
/// `more(bases)` is asked for views found meanwhile, which join the turns: taken
/// one after the other, a second view stood whole in the working set for the
/// minute a first of 32 GB took. A view taken whole joins `done`; one that went
/// away is left for the next look, the rest of it counted as skipped. Returns
/// every view taken and the pieces skipped. 2026-12-22.
fn take_all(
    views: Vec<(usize, usize)>,
    done: &mut Vec<usize>,
    mut more: impl FnMut(&[usize]) -> Vec<(usize, usize)>,
    mut take: impl FnMut(usize, usize, usize) -> u64,
) -> (Vec<(usize, usize)>, u64) {
    // Each view with where its next turn starts (`None`: over).
    let mut work: Vec<(usize, usize, Option<usize>)> = views.into_iter().map(|(base, len)| (base, len, Some(0))).collect();
    let mut skipped = 0u64;
    loop {
        let mut any = false;
        for w in &mut work {
            let (base, len, Some(off)) = *w else { continue };
            any = true;
            let n = CHUNK.min(len - off);
            let missed = take(base, base + off, n);
            if missed != 0 {
                skipped += missed + (len - off - n).div_ceil(PIECE) as u64;
                w.2 = None;
            } else if off + n >= len {
                w.2 = None;
                if !done.contains(&base) {
                    done.push(base);
                }
            } else {
                w.2 = Some(off + n);
            }
        }
        if !any {
            break;
        }
        let known: Vec<usize> = work.iter().map(|w| w.0).collect();
        for (base, len) in more(&known) {
            if !known.contains(&base) {
                work.push((base, len, Some(0)));
            }
        }
    }
    (work.into_iter().map(|w| (w.0, w.1)).collect(), skipped)
}

// The warm-map at the start (2026-12-22).
//
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.8.1 (da4549a; its commit
// a40d8cf), `crates/larp-gpu/src/drivercache.rs:306-407` (`needs_probe`,
// `compile_probe`, `probe`, `warm_at_startup`), called where its render phases
// are made (`pipeline/make.rs:2182-2203`); and its commit 0a38d9b (#4984, credit
// @fromthemoonx): "even with a large DXCache view mapped, creating the indirect
// clamp can page in a second file", so the clamp's own pipeline is made on the
// probe's thread under the same deadline.
//
// The driver walks a cache file whole when it maps it. In 5 of the owner's 33
// runs it mapped its second file (16 GB) in play, about 20 s in: one frame of
// 13.6 to 15.8 s, in a pipeline made on the title's thread. Here that work is
// asked for at the render phases' fence, before the world shows: one throwaway
// compute pipeline no cache has (its literal is the time), so the driver
// compiles it and stores it, and then the clamp's pipeline. Never in play:
// begun once, at the first build of the render phases
// (`crate::pipeline`'s `wait_until_all_made`).
//
// Differences from vodka, on purpose:
// - v0.8.1 compiles its probe only when no view of 1 GiB is mapped. On the
//   owner's PC a view of 32 GB is mapped seconds into the start and it is the
//   SECOND file that froze play, so the probe is compiled at every start
//   (`forced` in the line says whether no large view was mapped).
// - It waits 15 s. The four freezes measured were 13.6, 14.5, 15.7 and 15.8 s
//   for the file of 16 GB (about 1.1 GB/s); both files, 48 GB, would take about
//   45 s at that pace. The wait here is [`WARM_LIMIT`]. (Its later commit
//   e55a8b2 keeps the title until the driver returns, 600 s at most.)
// - The views it finds are taken out by the trimmer's own thread, asked to
//   look at once and waited for [`TRIM_LIMIT`] at most ([`look_now`]), not
//   here: that thread alone knows which are done.
// - Two things of its later commit e55a8b2 are NOT taken. Its check of free
//   memory against the cache folder's size: 64.7 GB of caches on a 32 GB PC
//   would turn the warm-map off for good on the PC it is for. And its keeping
//   the trimmer off while the probe runs: that goes with the check (a cache
//   that fits); here the cache does not fit, and the trimmer takes pages out
//   beside the driver's walk of its first file at every start as it is.

/// A view this large is the driver's cache mapped (vodka's `needs_probe`).
const LARGE_VIEW: usize = 1 << 30;
/// The most the fence waits for the probe's thread.
const WARM_LIMIT: Duration = Duration::from_secs(60);
/// The most the fence then waits for the trimmer's look. A take-out is slow
/// whatever the pace: in the launcher's preparation of 2026-12-22 (no rest
/// between pieces) two views of 49,152 MB took 99 s, about 130 ms a piece of
/// 64 MiB, so the 16 GB of a second file take about 33 s.
const TRIM_LIMIT: Duration = Duration::from_secs(60);
/// Between two checks of whether that look ended.
const LOOK_STEP: Duration = Duration::from_millis(50);

/// No warm-map begun, or it failed: as before this change.
const WARM_OFF: u8 = 0;
/// Begun and not ended: the driver may be mapping a cache file.
const WARM_PENDING: u8 = 1;
/// Ended, the probe compiled.
const WARM_DONE: u8 = 2;
static WARM: AtomicU8 = AtomicU8::new(WARM_OFF);
/// [`start`] was called: an NVIDIA card.
static ON_NVIDIA: AtomicBool = AtomicBool::new(false);
/// The trimmer's thread runs.
static TRIMMER_RUNS: AtomicBool = AtomicBool::new(false);
/// Looks the trimmer began, and the number of the last one that ended.
static LOOKS_BEGUN: AtomicU64 = AtomicU64::new(0);
static LOOKS_ENDED: AtomicU64 = AtomicU64::new(0);

/// Whether a warm-map was begun and its probe has not ended: the fence went
/// on at [`WARM_LIMIT`] and the driver is still at it
/// (`crate::pipeline`'s rule for the title's own thread).
pub(crate) fn warm_pending() -> bool {
    WARM.load(Ordering::Relaxed) == WARM_PENDING
}

/// The word `auto` of `CMAC_DRIVER_CACHE_WARM`: vodka v0.9.0's rule by free memory (skuza-oss/vodka,
/// GPL-3.0-or-later, `drivercache.rs` `WarmMode::Auto`, `fits_in_ram`, `cache_inventory`,
/// `unmapped_large_bytes`; its commit e55a8b2; 2026-12-22). Not what an unset switch does: with it
/// a cache larger than the free memory gets no warm-map, and that is the PC this one is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoWarm {
    /// The probe and the clamp, as with the switch on.
    Probe,
    /// The clamp alone: every file is mapped, or the second does not fit.
    Clamp,
    /// Nothing: the cache does not fit.
    Skip,
}

const RAM_MARGIN: u64 = 512 << 20;

fn fits_in_ram(available: Option<u64>, cache: Option<u64>) -> bool {
    let required = cache.and_then(|n| n.checked_add(RAM_MARGIN));
    matches!((available, required), (Some(available), Some(needed)) if available >= needed)
}

/// The rule for the cache's `files` (name and size; none: not known) and the leaf names of the
/// `mapped` ones, a large one among them or not (`large`).
fn auto_warm(files: Option<&[(String, u64)]>, mapped: &[String], large: bool, available: Option<u64>) -> AutoWarm {
    if !large {
        let whole = files.and_then(|files| files.iter().try_fold(0u64, |sum, f| sum.checked_add(f.1)));
        return if fits_in_ram(available, whole) { AutoWarm::Probe } else { AutoWarm::Skip };
    }
    let Some(files) = files else { return AutoWarm::Probe };
    // A junction changes the path's front: files and views are matched by their leaf names.
    let left = files
        .iter()
        .filter(|(name, size)| *size >= LARGE_VIEW as u64 && !mapped.iter().any(|m| m.eq_ignore_ascii_case(name)))
        .fold(0u64, |sum, f| sum.saturating_add(f.1));
    if left != 0 && fits_in_ram(available, Some(left)) { AutoWarm::Probe } else { AutoWarm::Clamp }
}

/// The files of the driver's cache folder by name and size, none opened.
fn cache_files() -> Option<Vec<(String, u64)>> {
    let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("NVIDIA").join("DXCache");
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut files = Vec::new();
    for (i, entry) in entries.enumerate() {
        if i >= 65_536 {
            return None;
        }
        let entry = entry.ok()?;
        let metadata = entry.metadata().ok()?;
        if metadata.is_file() {
            files.push((entry.file_name().into_string().ok()?, metadata.len()));
        }
    }
    Some(files)
}

/// `CMAC_DRIVER_CACHE_WARM`: on unless `0`, `off`, `false` or `no` (vodka's
/// `LARP_DRIVER_CACHE_WARM`; its `auto` is on by [`auto_warm`]'s rule).
fn warm_asked(value: Option<&str>) -> bool {
    !value.map(str::trim).is_some_and(|v| ["0", "off", "false", "no"].iter().any(|off| v.eq_ignore_ascii_case(off)))
}

/// Whether no large view is mapped (vodka v0.8.1's `needs_probe`).
fn needs_probe(views: &[(usize, usize)]) -> bool {
    !views.iter().any(|v| v.1 >= LARGE_VIEW)
}

/// "An internal, never dispatched PSO. Its literal changes on every launch
/// and survives optimization because the shader writes it to the UAV." vodka
/// v0.8.1's `compile_probe`, with this tree's host calls.
fn compile_probe() -> windows::core::Result<()> {
    use crate::host;
    use std::mem::ManuallyDrop;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_ROOT_PARAMETER_TYPE_UAV, D3D12_SHADER_BYTECODE, ID3D12PipelineState,
    };
    use windows::core::s;

    let device = &host::host().ok_or_else(windows::core::Error::empty)?.device;
    let literal = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u32;
    let source =
        format!("RWByteAddressBuffer u : register(u0); [numthreads(1,1,1)] void main() {{ u.Store(0, {literal}u); }}");
    let code = host::compile(&source, s!("main"), s!("cs_5_1"))?;
    let params = [host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)];
    let root = host::root_signature_from_params(device, &params)?;
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root)),
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: the signature and shader bytes live through creation.
    let result = unsafe { device.CreateComputePipelineState::<ID3D12PipelineState>(&desc) };
    drop(ManuallyDrop::into_inner(desc.pRootSignature));
    result.map(drop)
}

/// What the probe's thread did: the throwaway pipeline compiled, and the
/// clamp's pipeline made.
type Probed = (bool, bool);

/// The probe's thread: the throwaway pipeline, then the clamp's whatever the
/// first gave (vodka 0a38d9b keeps "both operations under one deadline"), and
/// the state the warm-map ends in ([`ended`]).
fn run_probe(state: &AtomicU8, compile: impl FnOnce() -> bool, clamp: impl FnOnce() -> bool) -> Probed {
    let compiled = compile();
    let clamped = clamp();
    ended(state, compiled);
    (compiled, clamped)
}

/// The probe ended, late or in time: no longer pending. One that failed
/// leaves everything as before this change.
fn ended(state: &AtomicU8, compiled: bool) {
    state.store(if compiled { WARM_DONE } else { WARM_OFF }, Ordering::Relaxed);
}

/// What the wait for the probe's thread gave, in vodka's words, and whether
/// the clamp's pipeline was made (`None`: not known yet).
fn probe_status(result: Result<Probed, std::sync::mpsc::RecvTimeoutError>) -> (&'static str, Option<bool>) {
    use std::sync::mpsc::RecvTimeoutError;
    match result {
        Ok((true, clamp)) => ("compiled", Some(clamp)),
        Ok((false, clamp)) => ("compile failed", Some(clamp)),
        // "A driver call cannot be cancelled. The thread owns all its resources
        // and can safely finish after the startup hold has ended." (vodka)
        Err(RecvTimeoutError::Timeout) => ("timed out", None),
        Err(RecvTimeoutError::Disconnected) => ("thread exited", None),
    }
}

/// Runs the probe on a thread of its own and waits for it `limit` at most
/// (vodka's `probe`): `state` is pending from here until that thread ends,
/// which may be after the wait. What came of it, as [`probe_status`] has it.
fn probe(
    state: &'static AtomicU8,
    limit: Duration,
    compile: impl FnOnce() -> bool + Send + 'static,
    clamp: impl FnOnce() -> bool + Send + 'static,
) -> (&'static str, Option<bool>) {
    state.store(WARM_PENDING, Ordering::Relaxed);
    let (send, recv) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new().name("cmac-cache-probe".into()).spawn(move || {
        let _ = send.send(run_probe(state, compile, clamp));
    });
    let (status, clamp) = match worker {
        Ok(_) => probe_status(recv.recv_timeout(limit)),
        Err(_) => ("spawn failed", None),
    };
    if matches!(status, "spawn failed" | "thread exited") {
        state.store(WARM_OFF, Ordering::Relaxed);
    }
    (status, clamp)
}

/// Whether look `want` of the trimmer's ended within `limit`: `ended()` is the
/// number of the last look that ended, `rest()` rests and returns the time
/// waited so far.
fn look_wait(want: u64, mut ended: impl FnMut() -> u64, limit: Duration, mut rest: impl FnMut() -> Duration) -> bool {
    loop {
        if ended() >= want {
            return true;
        }
        if rest() >= limit {
            return ended() >= want;
        }
    }
}

/// Asks the trimmer for a look at once (as after an uncached pipeline,
/// [`uncached_pipeline_created`]) and waits until a look that began after the
/// asking has ended, `limit` at most: vodka's `warm_at_startup` takes the
/// fresh views out itself before it returns, and here the trimmer's thread
/// does. The time waited and whether that look ended; `None` without a
/// trimmer (`CMAC_DRIVER_CACHE_TRIM=0`).
fn look_now(limit: Duration) -> Option<(Duration, bool)> {
    if !TRIMMER_RUNS.load(Ordering::Relaxed) {
        return None;
    }
    let want = LOOKS_BEGUN.load(Ordering::Relaxed) + 1;
    PENDING.store(true, Ordering::Relaxed);
    let began = Instant::now();
    let ended = look_wait(want, || LOOKS_ENDED.load(Ordering::Relaxed), limit, || {
        std::thread::sleep(LOOK_STEP);
        began.elapsed()
    });
    Some((began.elapsed(), ended))
}

/// The warm-map (vodka's `warm_at_startup`): once a run, on an NVIDIA card
/// only, from the render phases' fence and nowhere else, so before the world
/// shows. Starts the probe's thread, waits for it [`WARM_LIMIT`] at most, has
/// the trimmer take out what the driver mapped ([`look_now`]) and says once
/// what came of it. Harmless whatever that is: a probe that failed, never ran
/// or is turned off (`CMAC_DRIVER_CACHE_WARM=0`) leaves everything as before.
pub(crate) fn warm_at_startup() {
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if !ON_NVIDIA.load(Ordering::Relaxed) || BEGUN.swap(true, Ordering::Relaxed) {
        return;
    }
    if !warm_asked(std::env::var("CMAC_DRIVER_CACHE_WARM").ok().as_deref()) {
        tracing::info!(status = "disabled", "driver shader cache: startup warm-map disabled (CMAC_DRIVER_CACHE_WARM=0)");
        return;
    }
    let began = Instant::now();
    let before = find();
    let forced = needs_probe(&before);
    let auto = std::env::var("CMAC_DRIVER_CACHE_WARM").is_ok_and(|v| v.trim().eq_ignore_ascii_case("auto"));
    let rule = if auto {
        let leaf = |path: String| path.rsplit('\\').next().unwrap_or_default().to_owned();
        let mapped: Vec<String> = before.iter().filter_map(|v| mapped_path(v.0)).map(leaf).collect();
        auto_warm(cache_files().as_deref(), &mapped, !forced, crate::host::available_physical_ram())
    } else {
        AutoWarm::Probe
    };
    if rule == AutoWarm::Skip {
        tracing::info!(status = "skipped_low_ram", "driver shader cache: no startup warm-map, the cache does not fit in the free memory (CMAC_DRIVER_CACHE_WARM=auto)");
        return;
    }
    let (status, clamp) = probe(
        &WARM,
        WARM_LIMIT,
        move || rule == AutoWarm::Clamp || compile_probe().is_ok(),
        // (Not once the world shows: the fence went on at its limit and the
        // clamp is left to its first use, as before. No pipeline of ours is
        // begun in play.)
        || crate::pipeline::before_world() && crate::indirect::own_pipeline().is_some(),
    );
    let probe_ms = began.elapsed().as_millis() as u64;
    let looked = look_now(TRIM_LIMIT);
    let views = find();
    tracing::info!(
        forced,
        status,
        clamp = clamp.map_or("not known", |made| if made { "made" } else { "not made" }),
        views_before = before.len(),
        views = views.len(),
        mapped_mb = views.iter().map(|v| v.1 as u64).sum::<u64>() >> 20,
        warm_mapped = !needs_probe(&views),
        pending = warm_pending(),
        probe_ms,
        trim = match looked {
            None => "no trimmer",
            Some((_, true)) => "looked",
            Some((_, false)) => "not over at its limit",
        },
        trim_ms = looked.map_or(0, |l| l.0.as_millis() as u64),
        elapsed_ms = began.elapsed().as_millis() as u64,
        limit_s = WARM_LIMIT.as_secs(),
        trim_limit_s = TRIM_LIMIT.as_secs(),
        "driver shader cache: startup warm-map"
    );
}

/// The region at `at` (vodka's `query`, 2026-12-10).
fn query(at: usize) -> Option<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0).then_some(m)
}

/// The name of the file mapped at `at`, as the system gives it (vodka's
/// `mapped_path`, 2026-12-10).
fn mapped_path(at: usize) -> Option<String> {
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut name = [0u16; 1024];
    // SAFETY: our own process; `name` holds that many characters.
    let n = unsafe { K32GetMappedFileNameW(GetCurrentProcess(), at as *const _, name.as_mut_ptr(), name.len() as u32) };
    (n > 0 && (n as usize) < name.len()).then(|| String::from_utf16_lossy(&name[..n as usize]))
}

/// The end of the allocation of base `alloc_base` that goes on at `from`, in
/// a few queries: steps from 64 KiB doubling to 1 GiB while the regions are
/// still the allocation's, then halves back between the last of them and the
/// first that is not. From vodka (skuza-oss/vodka, GPL-3.0-or-later),
/// `skip_allocation`, ported 2026-12-10: a walk region by region crossed the
/// tens of thousands of regions of the title's reservations at each look.
fn skip_allocation(alloc_base: usize, from: usize) -> usize {
    let ours = |at: usize| query(at).filter(|m| m.AllocationBase as usize == alloc_base);
    let mut lo = from;
    let mut step = 64usize << 10;
    let mut hi = None;
    while let Some(probe) = lo.checked_add(step) {
        if let Some(m) = ours(probe) {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            step = step.saturating_mul(2).min(1 << 30);
        } else {
            hi = Some(probe);
            break;
        }
    }
    let Some(mut hi) = hi else { return lo };
    while lo < hi {
        let mid = (lo + (hi - lo) / 2) & !(PAGE - 1);
        if mid <= lo {
            if let Some(m) = ours(lo) {
                lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            }
            break;
        }
        if let Some(m) = ours(mid) {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        } else {
            hi = mid;
        }
    }
    lo
}

/// Whether `at` still lies in a mapped view of allocation base `base`
/// (vodka's `still_view`, 2026-12-10).
fn still_view(base: usize, at: usize) -> bool {
    query(at).is_some_and(|m| {
        m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED && m.AllocationBase as usize == base
    })
}

/// The views of the driver's shader cache in the process: base and length.
/// (The walk is vodka's, 2026-12-10: an allocation is skipped whole
/// ([`skip_allocation`]), a view's length is found before its file's name is
/// asked, and the thread rests a millisecond every 128 steps.)
fn find() -> Vec<(usize, usize)> {
    use windows_sys::Win32::System::Memory::MEM_MAPPED;
    let mut views = Vec::new();
    let mut at = 0usize;
    let mut steps = 0u32;
    while let Some(m) = query(at) {
        let base = m.BaseAddress as usize;
        let alloc = m.AllocationBase as usize;
        let mut next = base.checked_add(m.RegionSize);
        if m.Type == MEM_MAPPED && alloc == base {
            // One entry per view: its first region (a view's regions share its allocation base).
            let len = view_len(base);
            if len >= MIN_CACHE_VIEW && mapped_path(base).is_some_and(|p| is_driver_cache(&p)) {
                views.push((base, len));
            }
            if len > 0 {
                next = base.checked_add(len);
            }
        } else if alloc != 0 {
            // The rest of this allocation (a view's later regions, or a reservation's).
            let end = skip_allocation(alloc, base.saturating_add(m.RegionSize));
            if end > base {
                next = Some(end);
            }
        }
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(128) {
            std::thread::sleep(Duration::from_millis(1));
        }
        match next {
            Some(n) if n > at => at = n,
            _ => break,
        }
    }
    views
}

/// The length of the view at `base`: its regions while they share it as
/// their allocation base (in a few queries, [`skip_allocation`]; vodka's,
/// 2026-12-10); 0 where `base` starts no allocation.
fn view_len(base: usize) -> usize {
    let Some(m) = query(base).filter(|m| m.AllocationBase as usize == base) else { return 0 };
    skip_allocation(base, (m.BaseAddress as usize).saturating_add(m.RegionSize)).saturating_sub(base)
}

/// Takes `[base, base + len)` out of the working set, [`PIECE`] bytes at a
/// time with `pause()` between, each piece only while `still(at, n)` says its
/// range is still the view's; returns the pieces skipped (vodka's check,
/// 2026-12-10: the driver may unmap a view between the look and the take).
fn take_out(base: usize, len: usize, pause: impl Fn() -> Duration, still: impl Fn(usize, usize) -> bool) -> u64 {
    use windows_sys::Win32::System::Memory::VirtualUnlock;
    let mut at = base;
    let end = base + len;
    while at < end {
        let n = PIECE.min(end - at);
        if !still(at, n) {
            return (end - at).div_ceil(PIECE) as u64;
        }
        // SAFETY: a view of the process's own, checked just above; on memory that is
        // not locked the call fails with ERROR_NOT_LOCKED and has taken the pages out
        // of the working set.
        unsafe { VirtualUnlock(at as *const _, n) };
        at += n;
        let pause = pause();
        if !pause.is_zero() {
            std::thread::sleep(pause);
        }
    }
    0
}

/// The process's working set in bytes.
fn working_set() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.WorkingSetSize as u64
}

/// The process's page faults so far (the system's count is of 32 bits and
/// wraps).
fn page_faults() -> u32 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.PageFaultCount
}

/// For the frame-rate line every 5 s (`crate::host`): the PC's free memory
/// and the process's page faults so far, so that a session's log shows
/// whether memory was short, and the game faulting pages in, when frames
/// were long. Two calls every 5 s; nothing is decided by them. 2026-12-22;
/// `hitch-summary.ps1` reads the words, so they stay as they are.
pub(crate) fn memory_text() -> String {
    memory_text_of(crate::host::available_physical_ram(), page_faults())
}

fn memory_text_of(free: Option<u64>, faults: u32) -> String {
    let free = free.map_or_else(|| "unknown".to_owned(), |bytes| (bytes >> 20).to_string());
    format!("{free} MB of RAM free, {faults} page faults so far")
}

/// The views of `found` not seen in any look before, which `seen` then
/// holds: said once each ([`say_first_seen`]).
fn first_seen(seen: &mut Vec<usize>, found: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let new: Vec<(usize, usize)> = found.iter().copied().filter(|v| !seen.contains(&v.0)).collect();
    seen.extend(new.iter().map(|v| v.0));
    new
}

/// The file the names of the driver's cache files mapped here are kept in,
/// in the pipelines folder ([`keep_names`]).
const NAMES: &str = "driver-cache-files.txt";

/// Keeps the names of the driver's cache files behind `views` beside our own
/// pipelines, a line each. The driver keeps a pair a program name and says
/// nowhere which is whose, so a file mapped into this process is the one sure
/// sign that it is ours; the launcher clears the pair once it has grown far
/// past what the engine uses (its `cmac/drivertidy.rs`, 2026-12-23: 48 GB
/// read whole at every start, 30 s and all of the PC's memory). Names seen by
/// an earlier run stay in the list: the driver maps its second file late, and
/// a run that ended before it saw one file alone.
fn keep_names(views: &[(usize, usize)]) {
    let Some(file) = crate::pipeline::blobs_dir().map(|dir| dir.join(NAMES)) else { return };
    let was = std::fs::read_to_string(&file).unwrap_or_default();
    let here = views.iter().filter_map(|v| mapped_path(v.0));
    if let Some(text) = names_with(&was, here)
        && let Err(e) = std::fs::write(&file, text)
    {
        tracing::debug!("driver shader cache: the list of its files could not be written ({e})");
    }
}

/// The list `was` with the file names of `paths` it lacks, or `None` where it
/// lacks none.
fn names_with(was: &str, paths: impl Iterator<Item = String>) -> Option<String> {
    let mut names: Vec<String> = was.lines().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).collect();
    let before = names.len();
    for path in paths {
        let name = path.rsplit('\\').next().unwrap_or_default();
        if !name.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            names.push(name.to_owned());
        }
    }
    (names.len() > before).then(|| names.join("\n") + "\n")
}

/// One line for each view of the driver's cache the first time the thread
/// sees it mapped, with its size and whether the world is showing: when the
/// driver mapped each of its files is what a session's log could not say
/// (2026-12-22; read by `hitch-summary.ps1`). `during`: "a look" or "a
/// take-out".
fn say_first_seen(new: &[(usize, usize)], views: usize, during: &'static str) {
    for view in new {
        tracing::info!(
            mb = (view.1 as u64) >> 20,
            world_showing = !crate::pipeline::before_world(),
            during,
            views,
            "driver shader cache: a view seen for the first time"
        );
    }
}

/// Its tests, from larp-dilih (d5e78d19, fbd2a3a4, 84779706; ported 2026-12-10).
#[cfg(test)]
mod tests {
    use super::*;

    // The warm-map's tests (2026-12-22). `needs_probe` is vodka v0.8.1's test of that
    // name (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/drivercache.rs:852-860`)
    // on this tree's views (base and length); the others follow its commit 0a38d9b's
    // `startup_warm_modes_default_to_auto`,
    // `mapped_auto_holds_trims_on_the_probe_worker_and_rescans_after_the_clamp` and
    // `failed_clamp_restores_trims_and_keeps_inline_compiles_disabled` as far as they fit:
    // there is no `TrimState` here, the trimmer's thread keeps what is done.
    #[test]
    fn needs_probe() {
        let small = (PAGE, 16 << 20);
        assert!(super::needs_probe(&[]));
        assert!(super::needs_probe(&[small]));
        assert!(super::needs_probe(&[small, (PAGE, (1 << 30) - PAGE)]));
        assert!(!super::needs_probe(&[small, (PAGE, 1 << 30)]));
        assert!(!super::needs_probe(&[(PAGE, (1 << 30) + PAGE)]));
    }

    #[test]
    fn the_list_of_the_drivers_files_grows_by_names_alone() {
        let path = |name: &str| format!(r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\{name}");
        let first = names_with("", [path("33cba91c6334c561.nvph")].into_iter()).unwrap();
        assert_eq!(first, "33cba91c6334c561.nvph\n");
        let both = names_with(&first, [path("33CBA91C6334C561.nvph"), path("0002a91c6334c561.nvph")].into_iter()).unwrap();
        assert_eq!(both, "33cba91c6334c561.nvph\n0002a91c6334c561.nvph\n");
        assert_eq!(names_with(&both, [path("0002a91c6334c561.nvph")].into_iter()), None);
        assert_eq!(names_with(&both, std::iter::empty()), None);
    }

    #[test]
    fn auto_goes_by_the_free_memory_and_the_files_not_mapped() {
        let gb = 1u64 << 30;
        let file = |name: &str, size| (name.to_owned(), size);
        let files = [file("a.nvph", 2 * gb), file("b.nvph", 3 * gb), file("small.nvph", 1 << 20)];
        let mapped = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        // No large file mapped: the whole folder and the margin must fit, and be known.
        assert_eq!(auto_warm(Some(&files), &[], false, Some(6 * gb)), AutoWarm::Probe);
        assert_eq!(auto_warm(Some(&files), &[], false, Some(5 * gb)), AutoWarm::Skip);
        assert_eq!(auto_warm(None, &[], false, Some(64 * gb)), AutoWarm::Skip);
        assert_eq!(auto_warm(Some(&files), &[], false, None), AutoWarm::Skip);
        // One mapped: the other must fit; both mapped: the clamp alone; the folder unknown: the probe.
        assert_eq!(auto_warm(Some(&files), &mapped(&["A.nvph"]), true, Some(4 * gb)), AutoWarm::Probe);
        assert_eq!(auto_warm(Some(&files), &mapped(&["a.nvph"]), true, Some(3 * gb)), AutoWarm::Clamp);
        assert_eq!(auto_warm(Some(&files), &mapped(&["a.nvph", "b.nvph"]), true, Some(64 * gb)), AutoWarm::Clamp);
        assert_eq!(auto_warm(None, &mapped(&["a.nvph"]), true, None), AutoWarm::Probe);
    }

    #[test]
    fn the_warm_map_is_on_unless_turned_off() {
        for value in ["0", " off ", "FALSE", "no"] {
            assert!(!warm_asked(Some(value)), "{value}");
        }
        for value in [None, Some("1"), Some("ON"), Some(" true "), Some("auto"), Some(""), Some("2"), Some("invalid")] {
            assert!(warm_asked(value), "{value:?}");
        }
    }

    #[test]
    fn the_probe_and_the_clamp_run_on_the_probes_thread_and_end_the_warm_map() {
        static STATE: AtomicU8 = AtomicU8::new(WARM_OFF);
        let caller = std::thread::current().id();
        let on_the_probes_thread = move || {
            std::thread::current().id() != caller && STATE.load(Ordering::Relaxed) == WARM_PENDING
        };
        let limit = Duration::from_secs(30);
        assert_eq!(probe(&STATE, limit, on_the_probes_thread, on_the_probes_thread), ("compiled", Some(true)));
        assert_eq!(STATE.load(Ordering::Relaxed), WARM_DONE);
        // The clamp is made whatever the probe gave, and a probe that failed leaves
        // everything as before this change.
        assert_eq!(probe(&STATE, limit, || false, on_the_probes_thread), ("compile failed", Some(true)));
        assert_eq!(STATE.load(Ordering::Relaxed), WARM_OFF);
        // A clamp that was not made does not undo a probe that compiled.
        assert_eq!(probe(&STATE, limit, || true, || false), ("compiled", Some(false)));
        assert_eq!(STATE.load(Ordering::Relaxed), WARM_DONE);
    }

    #[test]
    fn a_probe_past_its_limit_is_pending_until_its_thread_ends() {
        static STATE: AtomicU8 = AtomicU8::new(WARM_OFF);
        let (go, held) = std::sync::mpsc::channel::<()>();
        let began = Instant::now();
        let outcome = probe(
            &STATE,
            Duration::from_millis(20),
            move || {
                let _ = held.recv();
                true
            },
            || true,
        );
        assert_eq!(outcome, ("timed out", None));
        assert!(began.elapsed() < Duration::from_secs(10), "the wait is bounded");
        assert_eq!(STATE.load(Ordering::Relaxed), WARM_PENDING);
        // The driver returns later: the thread ends the warm-map itself.
        go.send(()).unwrap();
        let began = Instant::now();
        while STATE.load(Ordering::Relaxed) == WARM_PENDING && began.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(STATE.load(Ordering::Relaxed), WARM_DONE);
    }

    #[test]
    fn the_frame_lines_memory_words_are_as_their_reader_knows_them() {
        assert_eq!(memory_text_of(Some(3 << 30), 123), "3072 MB of RAM free, 123 page faults so far");
        assert_eq!(memory_text_of(None, 0), "unknown MB of RAM free, 0 page faults so far");
        // The real ones: figures, in those words.
        let text = memory_text();
        assert!(text.contains(" MB of RAM free, ") && text.ends_with(" page faults so far"), "{text}");
        assert!(text.as_bytes()[0].is_ascii_digit(), "{text}");
    }

    #[test]
    fn a_view_is_said_seen_once() {
        let mut seen = Vec::new();
        let first = (0x1000_0000, 32 << 30);
        let second = (0x9_0000_0000, 16 << 30);
        assert_eq!(first_seen(&mut seen, &[first]), vec![first]);
        assert!(first_seen(&mut seen, &[first]).is_empty());
        assert_eq!(first_seen(&mut seen, &[first, second]), vec![second]);
        assert!(first_seen(&mut seen, &[second, first]).is_empty());
        assert_eq!(seen, vec![first.0, second.0]);
    }

    #[test]
    fn the_probes_outcome_is_said_in_vodkas_words() {
        use std::sync::mpsc::RecvTimeoutError;
        assert_eq!(probe_status(Ok((true, true))), ("compiled", Some(true)));
        assert_eq!(probe_status(Ok((false, false))), ("compile failed", Some(false)));
        assert_eq!(probe_status(Err(RecvTimeoutError::Timeout)), ("timed out", None));
        assert_eq!(probe_status(Err(RecvTimeoutError::Disconnected)), ("thread exited", None));
    }

    #[test]
    fn the_wait_for_the_trimmers_look_ends_with_the_look_or_at_its_limit() {
        use std::cell::Cell;
        let limit = Duration::from_secs(30);
        // The look asked for has ended: no rest.
        assert!(look_wait(3, || 3, limit, || panic!("no rest")));
        // It ends after three rests; a look that began before the asking (2) is not it.
        let (ended, waited) = (Cell::new(2u64), Cell::new(Duration::ZERO));
        let rest = || {
            waited.set(waited.get() + LOOK_STEP);
            if waited.get() >= 3 * LOOK_STEP {
                ended.set(3);
            }
            waited.get()
        };
        assert!(look_wait(3, || ended.get(), limit, rest));
        assert_eq!(waited.get(), 3 * LOOK_STEP);
        // It never ends: the wait stops at its limit.
        let waited = Cell::new(Duration::ZERO);
        let rest = || {
            waited.set(waited.get() + LOOK_STEP);
            waited.get()
        };
        assert!(!look_wait(3, || 2, limit, rest));
        assert_eq!(waited.get(), limit);
    }

    #[test]
    fn a_view_is_taken_out_once() {
        let found = vec![(0x1000_0000, 8 << 30), (0x9000_0000, 2 << 30)];
        assert_eq!(fresh(found.clone(), &[]), found);
        assert_eq!(
            fresh(found.clone(), &[0x1000_0000]),
            vec![(0x9000_0000, 2 << 30)]
        );
        assert!(fresh(found, &[0x1000_0000, 0x9000_0000]).is_empty());
    }

    /// Unscheduled looks: 10 s apart while looks are scheduled or pipelines
    /// queued, a minute after (2026-12-19).
    #[test]
    fn unscheduled_looks_keep_apart() {
        assert_eq!(gap(true, false), GAP);
        assert_eq!(gap(false, true), GAP);
        assert_eq!(gap(false, false), GAP_LATER);
        // The preparation alone looks again sooner, and rests nowhere (2026-12-21).
        assert_eq!(Pace::of(true, true), Pace::Preparing);
        assert_eq!(Pace::of(false, true), Pace::Bulk);
        assert_eq!(Pace::of(false, false), Pace::Idle);
        assert_eq!(Pace::Preparing.gap(true, true), GAP_PREPARING);
        assert_eq!(Pace::Idle.gap(true, false), GAP);
        assert_eq!(Pace::Idle.gap(false, false), GAP_LATER);
        assert!(Pace::Preparing.rest().is_zero() && !Pace::Idle.rest().is_zero());
    }

    /// The pace in each phase (2026-12-22): before the world shows (the start
    /// pass, the menu, the fence) no rest between pieces, a sample four times a
    /// second and a look at most every 2 s; in the world the quiet pace it had.
    #[test]
    fn the_pace_is_fast_before_the_world_and_quiet_in_it() {
        // (`Pace::of` is given `crate::pipeline::before_world`.)
        assert_eq!(Pace::of(false, true), Pace::Bulk);
        assert_eq!(Pace::of(false, false), Pace::Idle);
        assert!(Pace::Bulk.rest().is_zero());
        assert_eq!(Pace::Bulk.step(), Duration::from_millis(250));
        assert_eq!(Pace::Bulk.gap(true, true), GAP_START);
        assert_eq!(Pace::Bulk.gap(false, false), GAP_START);
        assert!(Pace::Bulk.relooks() && Pace::Preparing.relooks());
        // In the world: as before this change.
        assert_eq!(Pace::Idle.rest(), Duration::from_millis(2));
        assert_eq!(Pace::Idle.step(), STEP);
        assert_eq!(Pace::Idle.gap(true, true), GAP);
        assert_eq!(Pace::Idle.gap(false, true), GAP);
        assert_eq!(Pace::Idle.gap(false, false), GAP_LATER);
        assert!(!Pace::Idle.relooks());
        // Scheduled looks: every 5 s and uncounted in the start pass and at the
        // fence, every minute and among the first five otherwise.
        let minute = Duration::from_secs(60);
        assert_eq!(scheduled(true, minute), (START_EVERY, false));
        assert_eq!(scheduled(false, minute), (minute, true));
        assert_eq!(scheduled(true, Duration::from_secs(2)), (Duration::from_secs(2), false), "a shorter setting stands");
        // The views done are taken out again at most every 10 s before the world,
        // however often the looks come; elsewhere the looks' own gap decides.
        assert!(Pace::Bulk.retrim_rested(None));
        assert!(!Pace::Bulk.retrim_rested(Some(Duration::from_secs(9))));
        assert!(Pace::Bulk.retrim_rested(Some(GAP)));
        assert!(Pace::Idle.retrim_rested(Some(Duration::ZERO)) && Pace::Preparing.retrim_rested(Some(Duration::ZERO)));
    }

    /// The views are taken out in turns, and one found while they are joins
    /// the turns: the second cache file's view is not left whole until the
    /// first is done (2026-12-22).
    #[test]
    fn a_view_found_while_another_is_taken_out_joins_the_turns() {
        let (a, b) = ((0x1000_0000usize, 3 * CHUNK), (0x9_0000_0000usize, CHUNK + PIECE));
        let mut done = Vec::new();
        let mut asked = 0;
        let mut turns = Vec::new();
        let (views, skipped) = take_all(
            vec![a],
            &mut done,
            |known| {
                asked += 1;
                // Mapped during the first round; offered again later, and not taken twice.
                if known.contains(&b.0) { vec![b] } else if asked == 1 { vec![b] } else { Vec::new() }
            },
            |base, at, n| {
                turns.push((base, at - base, n));
                0
            },
        );
        assert_eq!(views, vec![a, b]);
        assert_eq!(skipped, 0);
        assert_eq!(
            turns,
            vec![
                (a.0, 0, CHUNK),
                (a.0, CHUNK, CHUNK),
                (b.0, 0, CHUNK),
                (a.0, 2 * CHUNK, CHUNK),
                (b.0, CHUNK, PIECE),
            ]
        );
        assert_eq!(done, vec![a.0, b.0]);
        assert_eq!(asked, 3, "asked after every round with something in it");
    }

    /// A view that went away mid-way is not done, and what was left of it is
    /// counted as skipped, as one take of the whole view counted it.
    #[test]
    fn a_view_gone_while_taken_out_is_left_for_the_next_look() {
        let gone = (0x1000_0000usize, 2 * CHUNK + PIECE);
        let whole = (0x9_0000_0000usize, PIECE);
        let mut done = Vec::new();
        let (views, skipped) = take_all(vec![gone, whole], &mut done, |_| Vec::new(), |base, at, n| {
            // Its second turn finds it unmapped after two pieces.
            if base == gone.0 && at == base + CHUNK { (n.div_ceil(PIECE) - 2) as u64 } else { 0 }
        });
        assert_eq!(views, vec![gone, whole]);
        assert_eq!(skipped, 14 + 1, "the rest of that turn and the piece after it");
        assert_eq!(done, vec![whole.0]);
    }

    /// The views done are taken out again under pressure only while
    /// pipelines are queued, or below `CMAC_DRIVER_CACHE_PRESSURE_MB`
    /// (vodka 0.8.1's trial rule; 2026-12-19).
    #[test]
    fn views_done_are_retrimmed_under_pressure_while_queued() {
        assert!(retrims(Why::Pressure, true, false));
        assert!(!retrims(Why::Pressure, false, false));
        assert!(!retrims(Why::Burst, true, false));
        assert!(!retrims(Why::Scheduled, true, false));
        assert!(retrims(Why::Scheduled, false, true));
    }

    #[test]
    fn views_are_taken_out_again_only_when_short() {
        assert!(short_of_memory(2 << 30, 3072));
        assert!(!short_of_memory(4 << 30, 3072));
        assert!(!short_of_memory(0, 0));
    }

    #[test]
    fn names_the_driver_cache() {
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\408da91c99a368bd.nvph"
        ));
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DxCache\0002a91c.nvph"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\D3DSCache\31ef\a.dxcache-shm"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\Windows\System32\locale.nls"
        ));
    }

    /// A touched view of a section is in the working set, and out of it
    /// after `take_out`; its bytes stay readable.
    #[test]
    fn takes_a_view_out_of_the_working_set() {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        };
        use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        const LEN: usize = 8 << 20;
        let resident = |base: usize| {
            let mut q: Vec<[usize; 2]> = (0..LEN / 4096).map(|i| [base + i * 4096, 0]).collect();
            // SAFETY: our own process; `q` holds that many entries of two words.
            assert!(
                unsafe {
                    K32QueryWorkingSetEx(
                        GetCurrentProcess(),
                        q.as_mut_ptr().cast(),
                        (q.len() * 16) as u32,
                    )
                } != 0
            );
            q.iter().filter(|e| e[1] & 1 != 0).count()
        };
        // SAFETY: a section of ours, mapped, written, read and unmapped here.
        unsafe {
            let section = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE,
                0,
                LEN as u32,
                std::ptr::null(),
            );
            assert!(!section.is_null());
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, LEN).Value as *mut u8;
            assert!(!view.is_null());
            for i in (0..LEN).step_by(4096) {
                view.add(i).write(i as u8 | 1);
            }
            let base = view as usize;
            assert_eq!(resident(base), LEN / 4096);
            assert_eq!(view_len(base), LEN);
            // (The range check is vodka's, 2026-12-10; a section of no file has no
            // name, so only the view is checked here.)
            let still = |at: usize, n: usize| still_view(base, at) && still_view(base, at + n - 1);
            assert_eq!(take_out(base, LEN, || Duration::ZERO, still), 0);
            assert!(
                resident(base) < LEN / 4096 / 8,
                "{} pages still in the working set",
                resident(base)
            );
            assert!(
                (0..LEN)
                    .step_by(4096)
                    .all(|i| view.add(i).read() == i as u8 | 1)
            );
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.cast() });
            CloseHandle(section);
            // A view no longer there is skipped whole, nothing taken out.
            assert_eq!(take_out(base, LEN, || Duration::ZERO, still), LEN.div_ceil(PIECE) as u64);
        }
    }

    /// An allocation of many regions is skipped to its end, and only to its
    /// end ([`skip_allocation`], from vodka, 2026-12-10).
    #[test]
    fn an_allocation_of_many_regions_is_skipped_whole() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        const LEN: usize = 16 << 20;
        // SAFETY: a reservation of ours, committed in part, released here.
        unsafe {
            // (What follows it is free or another allocation: of another base
            // either way, so its end is where the walk must stop.)
            let base = VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            // Every other 64 KiB committed: 256 regions and more in the reservation.
            for at in (base..base + LEN).step_by(128 << 10) {
                assert!(!VirtualAlloc(at as *const _, 64 << 10, MEM_COMMIT, PAGE_READWRITE).is_null());
            }
            assert_eq!(skip_allocation(base, base + (64 << 10)), base + LEN);
            assert_eq!(view_len(base), LEN);
            assert_eq!(view_len(base + (64 << 10)), 0);
            assert_ne!(VirtualFree(base as *mut _, 0, MEM_RELEASE), 0);
        }
    }
}
