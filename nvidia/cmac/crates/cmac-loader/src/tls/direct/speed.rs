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
//!
//! Unasked, the mode stays 0: nothing is timed, hashed, joined or started, and the commit runs
//! as before.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cmac_pe::ImageInfo;

use super::{Prep, SNAPSHOT, SectionInput, Snapshot, UnitPlan, plan_units, prep_of};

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

/// 0 unless the app asked ([`set_tls_plan`]).
static MODE: AtomicU8 = AtomicU8::new(0);
/// The app's report, set with the mode.
static REPORT: OnceLock<fn(&Report)> = OnceLock::new();
/// [`SNAP`], measured at the mapping.
static SNAPSHOT_US: AtomicU64 = AtomicU64::new(0);
/// The worker, from the redirect to the commit.
static WORKER_THREAD: Mutex<Option<JoinHandle<Option<Worked>>>> = Mutex::new(None);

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
    MODE.store(mode, Ordering::Relaxed);
}

pub(crate) fn phases_on() -> bool {
    MODE.load(Ordering::Relaxed) & PHASES != 0
}

pub(crate) fn parallel_on() -> bool {
    MODE.load(Ordering::Relaxed) & PARALLEL != 0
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
        (self.prep == *prep
            && self.thunks == thunks
            && self.callback_rvas == callback_rvas
            && self.elide_on == elide_on
            && self.legacy_47118ed == legacy_47118ed)
            .then_some(self.units)
    }
}

/// The worker's answer: the copy back, and its plan if it made one.
pub(super) struct Worked {
    pub(super) snapshot: Snapshot,
    pub(super) early: Option<Early>,
    pub(super) micros: u64,
}

/// The plan of [`super::commit`], from `job` alone (no live code is read). A failed or
/// panicking plan gives none, and the copy back either way.
pub(super) fn work(job: Job) -> Worked {
    let began = Instant::now();
    let Job { snapshot, prep, thunks, callback_rvas, elide_on, legacy_47118ed } = job;
    let units = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let inputs: Vec<SectionInput<'_>> = snapshot
            .sections
            .iter()
            .map(|(rva, orig)| SectionInput { start_va: snapshot.base + rva, section_rva: *rva, bytes: orig.as_slice() })
            .collect();
        plan_units(
            &inputs,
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
    let Ok(prep) = (unsafe { prep_of(base, info, snapshot) }) else { return };
    let thunks = super::super::THUNKS.load(Ordering::Relaxed);
    let Some(tls) = info.tls.as_ref().filter(|_| thunks != 0) else { return };
    let (tx, rx) = channel();
    let Ok(handle) = std::thread::Builder::new()
        .name("tls-plan".into())
        .stack_size(64 << 20)
        .spawn(move || work_from(rx))
    else {
        return;
    };
    let job = Job {
        snapshot: kept.take().expect("checked above"),
        prep,
        thunks,
        callback_rvas: tls.callback_rvas.clone(),
        elide_on: super::elide_enabled(),
        legacy_47118ed: super::legacy_47118ed_enabled(),
    };
    if let Err(back) = tx.send(job) {
        *kept = Some(back.0.snapshot);
        return;
    }
    *WORKER_THREAD.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
}

/// At the commit: the worker's copy and plan, waited for ([`WAIT`]); (None, None) if none was
/// started (then the copy is where [`super::before_redirect`] left it).
pub(super) fn join(phases: &mut Phases) -> (Option<Snapshot>, Option<Early>) {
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
    use super::*;

    fn never(_: &Report) {
        panic!("unasked, nothing is reported");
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
        assert!(!phases_on() && !parallel_on());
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
