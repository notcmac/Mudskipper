//! The AMD speed plan's sc-everything-13 (`research/speed-plan/PLAN.md`, the loader-title lane).
//!
//! The direct reads' commit ([`super::commit`]) took 1785 ms at the start of a run, never split
//! into its phases. Asked for by the app ([`set_tls_plan`], which `cmac_gpu::amd_speed::loader_title`
//! decides: AMD cards only, off by default):
//!
//! - **phases** (`CMAC_AMD_W0_COUNTERS` or the switch): each phase of the commit is timed (the
//!   copy, the checks, the thunks, the baseline patch, the plan, the hook-overlap take, the
//!   commit of the pages), and the plan's bytes hashed, handed to the app's report as plain words
//!   ([`Report`]);
//! - **parallel** (`CMAC_AMD_TLS_PLAN_PARALLEL`): the plan, which needs only the copy of the code
//!   from before the redirect and what the image holds after it, is made on a worker from the
//!   moment the image is redirected, so it overlaps the rest of the setup (imports, hooks, the
//!   device). The commit takes it only if every input it was made from is the one read at the
//!   commit (the checks, `.pdata`, the imports, the thunks, the TLS callbacks, the switches);
//!   else, or if the worker failed, the plan is made there as without it. The hook-overlap check
//!   reads the live code at the commit either way, so the code written is the same bytes.
//! - **in shares** (`CMAC_TLS_PLAN_PARALLEL`, any card, off by default): the parallel plan by
//!   several threads. The calls the redirect wrote are searched for in shares of the code
//!   ([`calls_in_shares`]) while the proof runs beside them ([`units_in_shares`]). The copy of the
//!   code is kept here too and the wait has a limit ([`WAIT_AT_MOST`]), so whatever becomes of
//!   those threads the commit can plan as without them, and says why in one line ([`not_used`]).
//!
//! Unasked, the mode stays 0: nothing is timed, hashed, joined or started, and the commit runs
//! as before.

use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use cmac_pe::ImageInfo;

use super::{
    IndexMode, LOAD_LEN, Prep, SNAPSHOT, SectionInput, Snapshot, UnitPlan, match_gs_load, patch, plan_sections,
    plan_units, prep_of,
};

/// The words of a [`Report`].
pub const TLS_PLAN_WORDS: usize = 12;
/// What the commit hands the app's report, in microseconds but for the last two words.
/// Index by [`SNAP`] .. [`HASH`].
pub type Report = [u64; TLS_PLAN_WORDS];

/// The copy of the code, before the redirect (at the image's mapping).
pub const SNAP: usize = 0;
/// The checks, `.pdata` and the imports.
pub const PREP: usize = 1;
/// Reading the live code and finding the thunks.
pub const THUNKS: usize = 2;
/// The baseline patch (the worker's, when its plan was taken).
pub const BASELINE: usize = 3;
/// The plan of the sections (the worker's, when its plan was taken).
pub const PLAN: usize = 4;
/// Reading the live code again and taking the plan over, unit by unit.
pub const TAKE: usize = 5;
/// Writing the changed pages and keeping the rewrites.
pub const COMMIT: usize = 6;
/// Waiting for the worker at the commit.
pub const WAIT: usize = 7;
/// The worker's own time, start to end.
pub const WORKER: usize = 8;
/// The commit on the title's main thread, start to end (with the wait).
pub const TOTAL: usize = 9;
/// [`FLAG_ASKED`], [`FLAG_USED`], [`FLAG_OK`].
pub const FLAGS: usize = 10;
/// The first 8 bytes of the BLAKE3 hash of the code as committed (0 when nothing was).
pub const HASH: usize = 11;

/// The parallel plan was asked for.
pub const FLAG_ASKED: u64 = 1;
/// The worker's plan was taken.
pub const FLAG_USED: u64 = 2;
/// The direct reads were made.
pub const FLAG_OK: u64 = 4;

const PHASES: u8 = 1;
const PARALLEL: u8 = 2;
const SHARES: u8 = 4;

/// `1` makes the parallel plan in shares, on any card (off by default).
/// `cmac_gpu::amd_speed::loader_title` reads it too, and asks for the parallel plan with it.
const IN_SHARES: &str = "CMAC_TLS_PLAN_PARALLEL";
/// The longest the commit waits for the plan in shares. One thread makes the whole plan in one to
/// two seconds, so one that is this late does not come.
const WAIT_AT_MOST: Duration = Duration::from_secs(10);

/// 0 unless the app asked ([`set_tls_plan`]).
static MODE: AtomicU8 = AtomicU8::new(0);
/// The app's report, set with the mode.
static REPORT: OnceLock<fn(&Report)> = OnceLock::new();
/// [`SNAP`], measured at the mapping.
static SNAPSHOT_US: AtomicU64 = AtomicU64::new(0);
/// The worker, from the redirect to the commit.
static WORKER_THREAD: Mutex<Option<JoinHandle<Option<Worked>>>> = Mutex::new(None);
/// The plan in shares, from the redirect to the commit.
static SHARED_PLAN: Mutex<Option<Shared>> = Mutex::new(None);

/// The mode for (phases, parallel), pure: parallel times its phases too.
pub(crate) const fn mode_of(phases: bool, parallel: bool) -> u8 {
    if parallel {
        PHASES | PARALLEL
    } else if phases {
        PHASES
    } else {
        0
    }
}

/// Asks for the speed plan's sc-everything-13, before the image is loaded: `phases` times the
/// commit's phases and hands them to `report`, `parallel` makes the plan on a worker too. Both
/// false is a no-op (the old way). Set once: a later call changes nothing.
pub fn set_tls_plan(phases: bool, parallel: bool, report: fn(&Report)) {
    let mode = mode_of(phases, parallel);
    if mode == 0 || REPORT.set(report).is_err() {
        return;
    }
    let shares = if parallel && cmac_core::switch::on(IN_SHARES) { SHARES } else { 0 };
    MODE.store(mode | shares, Ordering::Relaxed);
}

pub(crate) fn phases_on() -> bool {
    MODE.load(Ordering::Relaxed) & PHASES != 0
}

pub(crate) fn parallel_on() -> bool {
    MODE.load(Ordering::Relaxed) & PARALLEL != 0
}

fn shares_on() -> bool {
    MODE.load(Ordering::Relaxed) & SHARES != 0
}

/// The line of a plan in shares that the commit does not take. Without the switch it says nothing.
fn not_used(why: &str) {
    if shares_on() {
        tracing::warn!(
            why,
            "static TLS: the plan made by several threads is not used (CMAC_TLS_PLAN_PARALLEL): planned at the commit, as without it"
        );
    }
}

pub(crate) fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

pub(crate) fn snapshot_took(d: Duration) {
    SNAPSHOT_US.store(micros(d), Ordering::Relaxed);
}

/// The first 8 bytes of the BLAKE3 hash of `sections` (each with its length).
pub(crate) fn plan_hash(sections: &[Vec<u8>]) -> u64 {
    let mut h = blake3::Hasher::new();
    for s in sections {
        h.update(&(s.len() as u64).to_le_bytes());
        h.update(s);
    }
    let bytes = h.finalize();
    u64::from_le_bytes(bytes.as_bytes()[..8].try_into().expect("8 bytes"))
}

/// The commit's clock: off (every call a no-op) unless the phases were asked for.
pub(crate) struct Phases {
    at: Option<Instant>,
    began: Option<Instant>,
    us: Report,
}

impl Phases {
    pub(crate) fn start() -> Self {
        let now = phases_on().then(Instant::now);
        let mut us = [0; TLS_PLAN_WORDS];
        if now.is_some() {
            us[SNAP] = SNAPSHOT_US.load(Ordering::Relaxed);
            if parallel_on() {
                us[FLAGS] |= FLAG_ASKED;
            }
        }
        Self { at: now, began: now, us }
    }

    pub(crate) fn on(&self) -> bool {
        self.at.is_some()
    }

    /// The time since the last mark goes to `word`.
    pub(crate) fn mark(&mut self, word: usize) {
        if let Some(at) = self.at {
            let now = Instant::now();
            self.us[word] += micros(now - at);
            self.at = Some(now);
        }
    }

    /// The worker's plan was taken: its baseline and plan times.
    pub(crate) fn used_early(&mut self, micros: [u64; 2]) {
        if self.on() {
            self.us[FLAGS] |= FLAG_USED;
            self.planned_here(micros);
        }
    }

    /// The plan's baseline and plan times, the clock past them.
    pub(crate) fn planned_here(&mut self, micros: [u64; 2]) {
        if self.on() {
            self.us[BASELINE] = micros[0];
            self.us[PLAN] = micros[1];
            self.at = Some(Instant::now());
        }
    }

    /// The code as committed: the total, then its hash (not timed).
    pub(crate) fn committed(&mut self, sections: &[Vec<u8>]) {
        if let Some(began) = self.began {
            self.us[TOTAL] = micros(began.elapsed());
            self.us[HASH] = plan_hash(sections);
        }
    }

    /// Hands the words to the app's report, if asked.
    pub(crate) fn report(mut self, ok: bool) {
        let Some(began) = self.began else { return };
        if ok {
            self.us[FLAGS] |= FLAG_OK;
        } else {
            self.us[TOTAL] = micros(began.elapsed());
        }
        if let Some(report) = REPORT.get() {
            report(&self.us);
        }
    }

    #[cfg(test)]
    pub(crate) fn words(&self) -> &Report {
        &self.us
    }
}

/// What the worker plans from.
pub(super) struct Job {
    pub(super) snapshot: Snapshot,
    pub(super) prep: Prep,
    pub(super) thunks: usize,
    pub(super) callback_rvas: Vec<u32>,
    pub(super) elide_on: bool,
    pub(super) legacy_47118ed: bool,
}

/// The worker's plan, with what it was made from.
pub(crate) struct Early {
    prep: Prep,
    thunks: usize,
    callback_rvas: Vec<u32>,
    elide_on: bool,
    legacy_47118ed: bool,
    pub(super) units: UnitPlan,
}

impl Early {
    /// The plan, if it was made from exactly these inputs.
    pub(super) fn take_if_same(
        self,
        prep: &Prep,
        thunks: usize,
        callback_rvas: &[u32],
        elide_on: bool,
        legacy_47118ed: bool,
    ) -> Option<UnitPlan> {
        let same = self.prep == *prep
            && self.thunks == thunks
            && self.callback_rvas == callback_rvas
            && self.elide_on == elide_on
            && self.legacy_47118ed == legacy_47118ed;
        if !same {
            not_used("it was made from other inputs than the commit's");
        }
        same.then_some(self.units)
    }
}

/// The worker's answer: the copy back, and its plan if it made one.
pub(super) struct Worked {
    pub(super) snapshot: Snapshot,
    pub(super) early: Option<Early>,
    pub(super) micros: u64,
}

/// The sections of the copy, as the planner takes them.
fn inputs_of(snapshot: &Snapshot) -> Vec<SectionInput<'_>> {
    snapshot
        .sections
        .iter()
        .map(|(rva, orig)| SectionInput { start_va: snapshot.base + rva, section_rva: *rva, bytes: orig.as_slice() })
        .collect()
}

/// The plan of [`super::commit`], from `job` alone (no live code is read). A failed or
/// panicking plan gives none, and the copy back either way.
pub(super) fn work(job: Job) -> Worked {
    let began = Instant::now();
    let Job { snapshot, prep, thunks, callback_rvas, elide_on, legacy_47118ed } = job;
    let units = std::panic::catch_unwind(AssertUnwindSafe(|| {
        plan_units(
            &inputs_of(&snapshot),
            thunks,
            prep.tls_idx_rva,
            prep.index,
            &callback_rvas,
            &prep.pdata_funcs,
            &prep.chained_pdata,
            &prep.iat_arity,
            elide_on,
            legacy_47118ed,
            true,
        )
    }));
    let early = match units {
        Ok(Ok(units)) => Some(Early { prep, thunks, callback_rvas, elide_on, legacy_47118ed, units }),
        _ => None,
    };
    Worked { snapshot, early, micros: micros(began.elapsed()) }
}

fn work_from(rx: Receiver<Job>) -> Option<Worked> {
    rx.recv().ok().map(work)
}

/// The plan in shares, or why there is none, and its thread's microseconds.
type Answer = (Result<Early, String>, u64);

/// A plan in shares under way: the copy it is made from, held here as well, and where its answer
/// comes in.
struct Shared {
    snapshot: Arc<Snapshot>,
    answer: Receiver<Answer>,
}

/// How many threads search the code for calls: a quarter of the processors, four at most. They
/// run while the title is being set up.
fn share_count() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).clamp(1, 4))
}

/// `0..len` in at most `shares` ranges, in order, each but the last of one length.
fn share_ranges(len: usize, shares: usize) -> Vec<Range<usize>> {
    let each = len.div_ceil(shares.max(1)).max(1);
    (0..len).step_by(each).map(|lo| lo..(lo + each).min(len)).collect()
}

/// Every offset in `share` at which a load of the TLS array starts, in order. A load belongs to
/// the share it starts in and is read to its end, also past the end of the share.
fn loads_in(bytes: &[u8], share: Range<usize>) -> Vec<usize> {
    share.filter(|&i| bytes[i] == 0x65 && match_gs_load(bytes, i).is_some()).collect()
}

/// `sec` as the parent's redirect leaves it and the loads it found: [`patch`] with nothing
/// skipped, byte for byte. Only the search is split, and it writes nothing. What the shares found
/// is put together in the order of the shares, not in the order they end, and written by this
/// thread. (`share_ends` is called with its number at the end of each share: for the tests.)
fn calls_in_shares(
    sec: &SectionInput<'_>,
    thunks: usize,
    shares: usize,
    share_ends: impl Fn(usize) + Sync,
) -> Result<(Vec<u8>, usize)> {
    let (bytes, share_ends) = (sec.bytes, &share_ends);
    let (mut code, loads) = std::thread::scope(|s| -> Result<(Vec<u8>, Vec<usize>)> {
        let mut searches = Vec::new();
        for (k, share) in share_ranges(bytes.len(), shares).into_iter().enumerate() {
            let search = move || {
                let found = loads_in(bytes, share);
                share_ends(k);
                found
            };
            searches.push(std::thread::Builder::new().name("tls-plan-share".into()).spawn_scoped(s, search)?);
        }
        let code = bytes.to_vec();
        let mut loads = Vec::new();
        for search in searches {
            let Ok(found) = search.join() else { bail!("a thread that searched for calls died") };
            loads.extend(found);
        }
        Ok((code, loads))
    })?;
    let (mut found, mut next) = (0, 0);
    for at in loads {
        // One that starts inside the load before it: `patch` has gone past it.
        if at < next {
            continue;
        }
        found += patch(&mut code[at..at + LOAD_LEN], sec.start_va + at, thunks, &[])?;
        next = at + LOAD_LEN;
    }
    Ok((code, found))
}

/// [`plan_units`] by several threads, the same plan byte for byte: the calls are searched for
/// ([`calls_in_shares`]) while this thread makes the proof ([`plan_sections`]). The proof is not
/// split: what it learns of a called function it keeps for the functions after it, and how deep it
/// looks is limited, so what it proves depends on the order it goes in.
fn units_in_shares(
    snapshot: &Snapshot,
    prep: &Prep,
    thunks: usize,
    callback_rvas: &[u32],
    elide_on: bool,
    legacy_47118ed: bool,
    shares: usize,
) -> Result<UnitPlan> {
    let inputs = inputs_of(snapshot);
    let calls = || -> (Result<(Vec<Vec<u8>>, usize)>, u64) {
        let began = Instant::now();
        let mut baseline = Vec::with_capacity(inputs.len());
        let mut found = 0;
        for sec in &inputs {
            match calls_in_shares(sec, thunks, shares, |_| {}) {
                Ok((code, n)) => {
                    baseline.push(code);
                    found += n;
                }
                Err(why) => return (Err(why), 0),
            }
        }
        (Ok((baseline, found)), micros(began.elapsed()))
    };
    std::thread::scope(|s| -> Result<UnitPlan> {
        let calls = std::thread::Builder::new().name("tls-plan-calls".into()).spawn_scoped(s, calls)?;
        let began = Instant::now();
        let planned = plan_sections(
            &inputs,
            thunks,
            prep.tls_idx_rva,
            prep.index,
            callback_rvas,
            &prep.pdata_funcs,
            &prep.chained_pdata,
            &prep.iat_arity,
            elide_on,
            true,
            legacy_47118ed,
            IndexMode::Pinned,
            true,
        );
        let proof = micros(began.elapsed());
        let Ok((calls, search)) = calls.join() else { bail!("the thread that put the calls in died") };
        let (baseline, found) = calls?;
        Ok(UnitPlan { baseline, planned: planned?, found, micros: [search, proof] })
    })
}

/// Starts the plan in shares of `job`; the copy back and why, if no thread starts.
fn start_in_shares(job: Job, shares: usize) -> Result<Shared, (Snapshot, std::io::Error)> {
    let Job { snapshot, prep, thunks, callback_rvas, elide_on, legacy_47118ed } = job;
    let snapshot = Arc::new(snapshot);
    let read = Arc::clone(&snapshot);
    let (tx, answer) = channel();
    let started = std::thread::Builder::new().name("tls-plan".into()).stack_size(64 << 20).spawn(move || {
        let began = Instant::now();
        let units = std::panic::catch_unwind(AssertUnwindSafe(|| {
            units_in_shares(&read, &prep, thunks, &callback_rvas, elide_on, legacy_47118ed, shares)
        }));
        // Before the answer, so that the commit is the only holder and need not copy it.
        drop(read);
        let early = match units {
            Ok(Ok(units)) => Ok(Early { prep, thunks, callback_rvas, elide_on, legacy_47118ed, units }),
            Ok(Err(why)) => Err(format!("{why:#}")),
            Err(_) => Err("the thread that made the proof died".to_owned()),
        };
        // (Nobody listens any more if the commit gave up waiting.)
        let _ = tx.send((early, micros(began.elapsed())));
    });
    match started {
        Ok(_) => Ok(Shared { snapshot, answer }),
        Err(why) => Err((copy_back(snapshot), why)),
    }
}

/// The answer, waited for up to `limit`. A thread that died or is late is a reason like any other.
fn answer_of(answer: &Receiver<Answer>, limit: Duration) -> Answer {
    match answer.recv_timeout(limit) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => (Err(format!("it was not ready after {limit:?} of waiting")), 0),
        Err(RecvTimeoutError::Disconnected) => (Err("its thread died".to_owned()), 0),
    }
}

/// The copy of the code for the commit: the one held here, or a copy of it while a thread that is
/// late still reads that one.
fn copy_back(snapshot: Arc<Snapshot>) -> Snapshot {
    Arc::try_unwrap(snapshot).unwrap_or_else(|read| Snapshot {
        base: read.base,
        build: read.build,
        sections: read.sections.clone(),
    })
}

/// Starts the worker on the copy [`super::before_redirect`] kept, with the inputs read now, on
/// the loading thread, before any hook is placed. If anything is missing, or no thread starts,
/// the copy stays where it was and the commit plans as without it.
///
/// # Safety
/// `base` is the image `info` describes, mapped, redirected and not yet running.
pub(crate) unsafe fn spawn(base: usize, info: &ImageInfo) {
    let mut kept = SNAPSHOT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(snapshot) = kept.as_ref() else { return };
    // SAFETY: forwarded from the caller.
    let prep = match unsafe { prep_of(base, info, snapshot) } {
        Ok(prep) => prep,
        Err(why) => {
            not_used(&format!("{why:#}"));
            return;
        }
    };
    let thunks = super::super::THUNKS.load(Ordering::Relaxed);
    let Some(tls) = info.tls.as_ref().filter(|_| thunks != 0) else { return };
    let job = |snapshot: Snapshot| Job {
        snapshot,
        prep,
        thunks,
        callback_rvas: tls.callback_rvas.clone(),
        elide_on: super::elide_enabled(),
        legacy_47118ed: super::legacy_47118ed_enabled(),
    };
    if shares_on() {
        match start_in_shares(job(kept.take().expect("checked above")), share_count()) {
            Ok(shared) => *SHARED_PLAN.lock().unwrap_or_else(PoisonError::into_inner) = Some(shared),
            Err((snapshot, why)) => {
                *kept = Some(snapshot);
                not_used(&format!("no thread started: {why}"));
            }
        }
        return;
    }
    let (tx, rx) = channel();
    let Ok(handle) = std::thread::Builder::new()
        .name("tls-plan".into())
        .stack_size(64 << 20)
        .spawn(move || work_from(rx))
    else {
        return;
    };
    if let Err(back) = tx.send(job(kept.take().expect("checked above"))) {
        *kept = Some(back.0.snapshot);
        return;
    }
    *WORKER_THREAD.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
}

/// At the commit: the worker's copy and plan, waited for ([`WAIT`]); (None, None) if none was
/// started (then the copy is where [`super::before_redirect`] left it).
pub(super) fn join(phases: &mut Phases) -> (Option<Snapshot>, Option<Early>) {
    let shared = SHARED_PLAN.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(Shared { snapshot, answer }) = shared {
        let (early, took) = answer_of(&answer, WAIT_AT_MOST);
        phases.mark(WAIT);
        phases.us[WORKER] = took;
        let early = early.inspect_err(|why| not_used(why)).ok();
        return (Some(copy_back(snapshot)), early);
    }
    let handle = WORKER_THREAD.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(handle) = handle else { return (None, None) };
    let worked = handle.join().ok().flatten();
    phases.mark(WAIT);
    match worked {
        Some(w) => {
            if phases.on() {
                phases.us[WORKER] = w.micros;
            }
            (Some(w.snapshot), w.early)
        }
        None => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::AtomicUsize;

    use super::*;

    const VA: usize = 0x7ff6_3000_0000;
    const THUNKS_AT: usize = 0x7ff6_3100_0000;
    const SEC_RVA: usize = 0x1000;
    const SEC2_RVA: usize = 0x9000;
    const INDEX_RVA: usize = 0x40_0000;
    const LONG: Duration = Duration::from_secs(60);

    fn never(_: &Report) {
        panic!("unasked, nothing is reported");
    }

    /// `mov r64, gs:[0x58]`
    fn load(reg: u8) -> [u8; LOAD_LEN] {
        [0x65, 0x48 | ((reg >> 3) << 2), 0x8B, ((reg & 7) << 3) | 4, 0x25, 0x58, 0, 0, 0]
    }

    /// Every order of `0..n`.
    fn orders(n: usize) -> Vec<Vec<usize>> {
        if n == 0 {
            return vec![Vec::new()];
        }
        let mut all = Vec::new();
        for order in orders(n - 1) {
            for at in 0..n {
                let mut longer = order.clone();
                longer.insert(at, n - 1);
                all.push(longer);
            }
        }
        all
    }

    /// Lets share `order[0]` end first, then `order[1]`, and so on.
    fn ending_in(order: &[usize]) -> impl Fn(usize) + Sync {
        let ended = AtomicUsize::new(0);
        move |k| {
            let turn = order.iter().position(|&o| o == k).expect("the order names every share");
            while ended.load(Ordering::Acquire) != turn {
                std::thread::yield_now();
            }
            ended.store(turn + 1, Ordering::Release);
        }
    }

    /// Two code sections. The first holds `n` functions of 32 bytes with their function table:
    /// `mov eax, [_tls_index]; mov rcx, gs:[0x58]; mov rdx, [rcx + rax*8]; xor eax, eax; ret`,
    /// every third with a copy of `rcx`, so that its load keeps the call. The second holds a load
    /// no function table names.
    fn made_up(n: usize) -> (Snapshot, Vec<(u32, u32)>) {
        let (mut code, mut pdata) = (Vec::new(), Vec::new());
        for k in 0..n {
            let begin = code.len();
            code.extend([0x8B, 0x05]);
            code.extend(((INDEX_RVA as i64 - (SEC_RVA + code.len() + 4) as i64) as i32).to_le_bytes());
            code.extend(load(1));
            if k % 3 == 0 {
                code.extend([0x49, 0x89, 0xC8]); // mov r8, rcx
            }
            code.extend([0x48, 0x8B, 0x14, 0xC1, 0x31, 0xC0, 0xC3]);
            pdata.push(((SEC_RVA + begin) as u32, (SEC_RVA + code.len()) as u32));
            code.resize((k + 1) * 32, 0xCC);
        }
        let mut leaf = vec![0xCC; 3];
        leaf.extend(load(1));
        leaf.push(0xC3);
        (Snapshot { base: VA - SEC_RVA, build: true, sections: vec![(SEC_RVA, code), (SEC2_RVA, leaf)] }, pdata)
    }

    fn prep(pdata: &[(u32, u32)]) -> Prep {
        Prep {
            index: 18,
            tls_idx_rva: INDEX_RVA,
            pdata_funcs: pdata.to_vec(),
            chained_pdata: HashSet::new(),
            iat_arity: HashMap::new(),
        }
    }

    fn job(thunks: usize) -> Job {
        let (snapshot, pdata) = made_up(48);
        Job { snapshot, prep: prep(&pdata), thunks, callback_rvas: Vec::new(), elide_on: false, legacy_47118ed: false }
    }

    /// Loads on, across and right behind every border between two shares, one byte further each
    /// time, one at the very start and one the section ends in: the shares give the bytes and the
    /// count of one thread, in every order the shares can end in.
    #[test]
    fn calls_on_the_borders_of_shares_are_the_one_threads_whichever_share_ends_first() {
        let orders = orders(4);
        assert_eq!(orders.len(), 24);
        for len in [256usize, 255, 248] {
            let shares = share_ranges(len, 4);
            assert_eq!(shares.len(), 4);
            for before in 0..=LOAD_LEN {
                let mut bytes = vec![0x90u8; len];
                let mut put = |at: usize, what: &[u8]| bytes[at..at + what.len()].copy_from_slice(what);
                put(0, &load(0));
                for (share, reg) in shares[1..].iter().zip([1u8, 9, 15]) {
                    let at = share.start - before;
                    put(at, &load(reg));
                    put(at + LOAD_LEN, &load(8));
                    // All of a load but its last byte.
                    put(at + 2 * LOAD_LEN, &load(3)[..LOAD_LEN - 1]);
                }
                put(len - LOAD_LEN + 1, &load(2)[..LOAD_LEN - 1]);

                let mut one = bytes.clone();
                assert_eq!(patch(&mut one, VA, THUNKS_AT, &[]).unwrap(), 7);
                let sec = SectionInput { start_va: VA, section_rva: SEC_RVA, bytes: &bytes };
                for order in &orders {
                    let (code, found) = calls_in_shares(&sec, THUNKS_AT, 4, ending_in(order)).unwrap();
                    assert_eq!(found, 7, "{len} bytes, {before} before the border, ending {order:?}");
                    assert_eq!(code, one, "{len} bytes, {before} before the border, ending {order:?}");
                }
                // One share, and shares shorter than a load.
                for shares in [0, 1, 97] {
                    let (code, found) = calls_in_shares(&sec, THUNKS_AT, shares, |_| {}).unwrap();
                    assert_eq!((code, found), (one.clone(), 7), "{len} bytes in {shares} shares");
                }
            }
        }
        let none = SectionInput { start_va: VA, section_rva: SEC_RVA, bytes: &[] };
        assert_eq!(calls_in_shares(&none, THUNKS_AT, 4, |_| {}).unwrap(), (Vec::new(), 0));
    }

    /// The whole plan, with borders that cut loads in two: every word of it that the commit takes
    /// is the one thread's.
    #[test]
    fn the_plan_in_shares_is_the_one_threads_byte_for_byte() {
        let (snapshot, pdata) = made_up(48);
        let prep = prep(&pdata);
        let inputs = inputs_of(&snapshot);
        let one = plan_units(
            &inputs,
            THUNKS_AT,
            INDEX_RVA,
            prep.index,
            &[],
            &pdata,
            &prep.chained_pdata,
            &prep.iat_arity,
            false,
            false,
            false,
        )
        .unwrap();
        assert_eq!(one.found, 49);
        assert!(one.planned.keep_idx_active);
        assert_eq!(one.planned.patched_thunks, 17, "every third function and the leaf keep the call");
        assert_ne!(one.planned.sections, one.baseline);

        let code = inputs[0].bytes;
        let loads = loads_in(code, 0..code.len());
        let mut cut = 0;
        for shares in [1, 2, 3, 4, 7, 16] {
            let inside = |at: usize| loads.iter().any(|&l| l < at && at < l + LOAD_LEN);
            cut += share_ranges(code.len(), shares).iter().filter(|share| inside(share.start)).count();
            let plan = units_in_shares(&snapshot, &prep, THUNKS_AT, &[], false, false, shares).unwrap();
            assert_eq!(plan.found, one.found, "{shares} shares");
            assert_eq!(plan.baseline, one.baseline, "{shares} shares");
            assert_eq!(plan.planned.sections, one.planned.sections, "{shares} shares");
            assert_eq!(plan_hash(&plan.planned.sections), plan_hash(&one.planned.sections));
            assert_eq!(plan.planned.keep_idx_active, one.planned.keep_idx_active);
            assert_eq!(plan.planned.patched_thunks, one.planned.patched_thunks);
            assert_eq!(plan.planned.keep_idx_stats, one.planned.keep_idx_stats);
            assert_eq!(plan.planned.elide_stats, one.planned.elide_stats);
            assert_eq!(plan.planned.dyn_tls_init_rva, one.planned.dyn_tls_init_rva);
        }
        assert!(cut > 0, "no border cut a load");
    }

    /// Started and waited for as the commit does: the plan and the copy of the code. And each way
    /// it can fail gives the copy back whole and no plan, so that the commit plans by itself.
    #[test]
    fn a_plan_in_shares_that_fails_or_is_late_leaves_the_copy_and_no_plan() {
        let whole = job(THUNKS_AT).snapshot.sections;
        let pdata = job(THUNKS_AT).prep.pdata_funcs;

        let Shared { snapshot, answer } = start_in_shares(job(THUNKS_AT), 3).ok().unwrap();
        let early = answer_of(&answer, LONG).0.expect("a plan");
        assert_eq!(copy_back(snapshot).sections, whole);
        assert!(early.take_if_same(&prep(&pdata), THUNKS_AT, &[], false, false).is_some());

        // Thunks no call can reach: the planner's own refusal.
        let Shared { snapshot, answer } = start_in_shares(job(THUNKS_AT + (1 << 40)), 3).ok().unwrap();
        let why = answer_of(&answer, LONG).0.err().expect("no plan");
        assert!(why.contains("reach"), "{why}");
        assert_eq!(copy_back(snapshot).sections, whole);

        // A thread that searches dies.
        let sec = SectionInput { start_va: VA, section_rva: SEC_RVA, bytes: &whole[0].1 };
        assert!(calls_in_shares(&sec, THUNKS_AT, 3, |k| assert_ne!(k, 1, "meant to die")).is_err());

        // The thread of the plan is late, then dead, and still holds the copy.
        let (tx, answer) = channel::<Answer>();
        assert!(answer_of(&answer, Duration::from_millis(1)).0.err().unwrap().contains("not ready"));
        drop(tx);
        assert!(answer_of(&answer, LONG).0.err().unwrap().contains("died"));
        let snapshot = Arc::new(job(THUNKS_AT).snapshot);
        let read = Arc::clone(&snapshot);
        let copy = copy_back(snapshot);
        assert!(copy.build && copy.base == read.base && copy.sections == whole);
    }

    /// Unasked (every card but an AMD one with the switch or the counters): the mode stays 0, the
    /// clock is off, nothing is timed, hashed, joined or reported, and the commit is as before.
    #[test]
    fn unasked_the_commit_is_the_old_one() {
        assert_eq!(mode_of(false, false), 0);
        assert_eq!(mode_of(true, false), PHASES);
        assert_eq!(mode_of(false, true), PHASES | PARALLEL);
        set_tls_plan(false, false, never);
        assert!(REPORT.get().is_none());
        assert!(!phases_on() && !parallel_on() && !shares_on());
        let mut phases = Phases::start();
        assert!(!phases.on());
        for word in [PREP, THUNKS, TAKE, COMMIT, WAIT] {
            phases.mark(word);
        }
        phases.used_early([5, 6]);
        phases.planned_here([5, 6]);
        phases.committed(&[vec![1, 2, 3]]);
        assert_eq!(phases.words(), &[0; TLS_PLAN_WORDS]);
        assert!(matches!(join(&mut phases), (None, None)));
        phases.report(true);
    }

    #[test]
    fn the_plan_hash_tells_every_byte_and_length() {
        let a = vec![vec![1u8, 2, 3], vec![4]];
        let b = vec![vec![1u8, 2], vec![3, 4]];
        assert_eq!(plan_hash(&a), plan_hash(&a.clone()));
        assert_ne!(plan_hash(&a), plan_hash(&b));
        let mut c = a.clone();
        c[1][0] ^= 1;
        assert_ne!(plan_hash(&a), plan_hash(&c));
    }
}
