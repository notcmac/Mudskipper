//! Ours, 2026-12-30: the first job pool's workers a step higher while the frame waits for the
//! title's tick (`CMAC_JOB_RAISE`, how many of them, or `all`; [`MOST`] unless set, `0` is off) and
//! their old level at any other time. `CMAC_JOB_RAISE_LEVEL`, 1 (unless set) or 2: how high.
//! `CMAC_JOB_RAISE_REST`, 128 to 4096 (unless set) frames: the longest rest between two raises.
//!
//! [`super::roles`] keeps the job workers below the threads that record and submit. Measured on one
//! PC of 8 cores, two flights each way (average / 1% low): with the processor at its limit all
//! workers one step higher gave 77.5 / 51 frames a second instead of 71 / 53; with the card at its
//! limit nothing; on 4 of the cores 43 / 33 instead of 47.5 / 32, the recording then starved. So it
//! pays only while all of this holds ([`Rule`]):
//! - nothing holds the frames back: no wait of ours before the tick, for the card or for a cap;
//! - the render thread is done with its recording and stands before the flip;
//! - the title's threads have more than [`FEW`] processors, looked at again and again: the
//!   process's mask can change from outside;
//! - the frames did get shorter, the long ones not much longer. The render thread also stands before the
//!   flip where the title's wait for the present before last holds it, behind the translation or the
//!   submit thread, which a raise only slows down; that wait is timed nowhere. So each raise is a trial
//!   ([`Trial`]), and one that passed is looked at again now and then, with the workers down for a second.
//!
//! The raise takes away its own evidence, as the tick gets shorter and the recording longer. So it
//! takes a render thread that stands long, and is given up only for one that does not stand at all;
//! and a raise that did not last makes the next one wait longer.
//!
//! It stays below the recording and render threads: where the cap for small processors
//! (`CMAC_TITLE_PRIORITY_MAX`, 12 logical processors or fewer) leaves these no higher level there is
//! none. Level 2 beside theirs has to be asked for.
//!
//! How many: a wake calls the sleepers from the first slot on, so the first few workers do most of
//! the tick's chain of small jobs. All of them awake at once, in the heaviest frames, hold nearly
//! every processor against what runs at the normal level (translation, streaming, the driver's
//! threads); with a few raised the others still give way.
//! Measured with [`MOST`] on the same PC, the processor at its limit, two flights with it and one
//! without: 73.1 and 73.7 frames a second instead of 70.7, the 1% low 51.7 and 52.1 instead of 52.5.
//!
//! The title's main thread sets the levels, before a tick and our waits, and only at a change. A
//! worker makes itself known at its first sleep; the mixer, which starts at the same routine, never
//! sleeps there. Off, each hook is one test of a value read once.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, OwnedHandle};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use cmac_gpu::stagetimes::{APART, STOOD, now};

use super::roles;

const SWITCH: &str = "CMAC_JOB_RAISE";
const SWITCH_LEVEL: &str = "CMAC_JOB_RAISE_LEVEL";
const SWITCH_REST: &str = "CMAC_JOB_RAISE_REST";
/// So many workers with nothing set.
const MOST: usize = 6;

const US: u64 = 1_000;
const MS: u64 = 1_000 * US;
/// Waits below the first are none; from the second on they held the frame back.
const WAITED: [u64; 2] = [200 * US, MS];
/// The render thread stood so long for the tick that it still will with the workers raised, which
/// took 1.6 of the 5.6 ms it stood on average. Below [`STOOD`] it did not stand at all.
const STOOD_WELL: u64 = 2 * MS;
/// Up: at least so many of the last 64 frames for it, and at most so many against it.
const UP: [u32; 2] = [48, 4];
/// Back: so many against it of the last so many.
const BACK: [u32; 2] = [12, 24];
/// Frames until the next raise after one that did not last, twice as many each time, from the first
/// to the second.
const REST: [u32; 2] = [128, 4096];
/// The frames with a raise and without it are compared by so many of each; so many after a change count
/// for nothing.
const PROOF: usize = 64;
const SETTLE: u32 = 16;
/// Shorter: their mean time by more than one in so many (2 %). In two flights through the city without a
/// raise such means, 16 frames apart, were 2 % shorter by themselves in 14 to 19 of 100, and in 91 to 94
/// against a flight with the workers raised. With the frames before and behind a look set against those
/// in it, 8 to 9 and 95 to 96.
const SHORTER: u64 = 50;
/// And the longest eighth of them longer by no more than one in so many (8 %). By itself it was in 2 to 3
/// of 100, and in 9 to 21 with the workers raised, where a few more frames are long; a limit of 5 % would
/// have it 8 to 14 and 18 to 31. Long frames rarer than one in [`PROOF`] escape it.
const LONGER: u64 = 12;
/// A frame of more than so many medians is a hitch of another cause (loading, a file): nothing is
/// compared with it. None of those flights, with the workers raised or not, had one.
const FAR: u32 = 4;
/// Frames that may go by without a comparison for that, after the first it was due at.
const UNPROVED: u32 = 256;
/// Frames until a raise that proved itself is looked at again, twice as many each time, from the first
/// to the second.
const AGAIN: [u32; 2] = [1024, 8192];
/// With so many processors or fewer the recording needs them.
const FEW: u32 = 8;
/// They are counted every so many frames.
const LOOK: u32 = 32;
/// The counts are said so often, and no more changes than this between two of them.
const SAY: u64 = 20_000 * MS;
const LINES: u32 = 8;
/// As many slots of the pool as `all` stands for.
const ALL: usize = 64;

/// Why the workers are raised or go back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The frame waits for the tick.
    Tick,
    /// Our wait, the card or a cap holds the frames back.
    Held,
    /// The tick waits for the render thread.
    Render,
    /// The frames got no shorter by it, or the long ones longer, or there were none to compare.
    NoShorter,
    Longer,
    Hitches,
    /// Down and up again to compare.
    Look,
    /// Too few processors.
    Processors,
    /// No tick for [`APART`]: a pause, loading.
    Pause,
}

impl Why {
    fn words(self) -> &'static str {
        match self {
            Why::Tick => "the frame waits for the title's tick",
            Why::Held => "our wait, the card or a cap holds the frames back",
            Why::Render => "the tick waits for the render thread",
            Why::NoShorter => "it made the frames no shorter",
            Why::Longer => "it made the long frames longer",
            Why::Hitches => "too many hitches to tell what it does",
            Why::Look => "a look at the frames without it",
            Why::Processors => "too few processors",
            Why::Pause => "the ticks stopped",
        }
    }
}

/// The workers are to be raised or to go back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Change {
    raised: bool,
    why: Why,
    /// Worth a line of the log.
    said: bool,
}

/// Since the last line: the frames and those raised; those that spoke for it, for neither and against
/// it by reason; those that had to go by before the next raise; the changes, and the raises that failed
/// their trial.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    frames: u32,
    raised: u32,
    fors: u32,
    between: u32,
    held: u32,
    render: u32,
    rested: u32,
    changes: u32,
    failed: u32,
}

/// The mean time of some frames, and that of the longest eighth of them, in microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Times {
    mean: u64,
    long: u64,
}

/// How far a raise has proved itself, by the frames' times without it and with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trial {
    /// No raise.
    None,
    /// Raised, to be set against the frames before it.
    First { before: Times },
    Proved,
    /// A look: the workers are down, and up again. Taken from both sides, a scene that gets steadily
    /// heavier or lighter does not count.
    Down { before: Times },
    Up { before: Times, without: Times },
}

/// When the workers are raised. Times in nanoseconds, 0: not yet.
#[derive(Debug, PartialEq, Eq)]
struct Rule {
    /// The tick under way: when it was asked for, our wait before it, whether the frame heaps were
    /// flipped in it, and how long the render thread had stood then.
    asked: u64,
    waited: u64,
    flipped: bool,
    stood: Option<u64>,
    /// A bit a frame, the last one lowest: for the raise, against it.
    fors: u64,
    against: u64,
    /// The last frames' times in microseconds, and how many there have been since the last pause.
    times: [u32; PROOF],
    seen: usize,
    /// The workers are up now; not so in a look, which is part of the raise.
    raised: bool,
    trial: Trial,
    /// Frames since the trial's last step, and until the next look.
    step: u32,
    again: u32,
    /// What the last trial compared: the frames without the raise, and with it.
    compared: Option<[Times; 2]>,
    /// Frames to go until the next raise, and to go after one that does not last.
    rest: u32,
    longer: u32,
    /// The most frames until the next raise ([`SWITCH_REST`]).
    longest: u32,
    processors: u32,
    looked: u32,
    counts: Counts,
    said: u64,
}

impl Rule {
    const NEW: Rule = Rule {
        asked: 0,
        waited: 0,
        flipped: false,
        stood: None,
        fors: 0,
        against: 0,
        times: [0; PROOF],
        seen: 0,
        raised: false,
        trial: Trial::None,
        step: 0,
        again: 0,
        compared: None,
        rest: 0,
        longer: REST[0],
        longest: REST[1],
        processors: 0,
        looked: 0,
        counts: Counts {
            frames: 0,
            raised: 0,
            fors: 0,
            between: 0,
            held: 0,
            render: 0,
            rested: 0,
            changes: 0,
            failed: 0,
        },
        said: 0,
    };

    /// The main thread is about to tick, ahead of our waits: the frame before is judged. `held`: what
    /// the last present says was waited for the card or a cap.
    fn asked(&mut self, now: u64, held: u64, processors: impl FnOnce() -> u32) -> Option<Change> {
        let since = now.saturating_sub(self.asked);
        let follows = self.asked != 0 && since < APART;
        self.asked = now;
        let waited = std::mem::take(&mut self.waited) + held;
        let stood = self.stood.take();
        self.flipped = false;
        if !follows {
            return self.stopped();
        }
        self.times[self.seen % PROOF] = (since / US) as u32;
        self.seen += 1;
        self.counts.frames += 1;
        self.counts.raised += u32::from(self.raised);
        // (A flip with no recording done before it: the render thread was not seen to stand.)
        let against = if waited >= WAITED[1] {
            self.counts.held += 1;
            Some(Why::Held)
        } else if stood.unwrap_or(0) < STOOD {
            self.counts.render += 1;
            Some(Why::Render)
        } else {
            None
        };
        let speaks_for = waited < WAITED[0] && stood.unwrap_or(0) >= STOOD_WELL;
        self.counts.fors += u32::from(speaks_for);
        self.counts.between += u32::from(!speaks_for && against.is_none());
        self.fors = self.fors << 1 | u64::from(speaks_for);
        self.against = self.against << 1 | u64::from(against.is_some());
        if self.looked == 0 {
            self.processors = processors();
        }
        self.looked = (self.looked + 1) % LOOK;
        if self.trial != Trial::None {
            self.step += 1;
            if self.processors <= FEW {
                return Some(self.end(Why::Processors));
            }
            let last = self.against & ((1 << BACK[1]) - 1);
            return match against.filter(|_| last.count_ones() >= BACK[0]) {
                Some(why) => Some(self.end(why)),
                None => self.proof(),
            };
        }
        self.counts.rested += u32::from(self.rest != 0);
        self.rest = self.rest.saturating_sub(1);
        let up = self.rest == 0
            && self.processors > FEW
            && self.fors.count_ones() >= UP[0]
            && self.against.count_ones() <= UP[1];
        if !up {
            return None;
        }
        let before = self.last_times()?;
        self.goes_on(Trial::First { before });
        Some(self.turn(true, Why::Tick))
    }

    /// Those of the last [`PROOF`] frames; `None` with a hitch among them.
    fn last_times(&self) -> Option<Times> {
        let mut times = self.times;
        let times = &mut times[..self.seen.min(PROOF)];
        times.sort_unstable();
        let (&most, median) = (times.last()?, times[times.len() / 2]);
        if most > FAR * median {
            return None;
        }
        let mean = |times: &[u32]| times.iter().map(|&time| u64::from(time)).sum::<u64>() / times.len() as u64;
        Some(Times { mean: mean(times), long: mean(&times[times.len() - times.len().div_ceil(8)..]) })
    }

    /// The trial's next step, once its frames are there.
    fn proof(&mut self) -> Option<Change> {
        let due = if self.trial == Trial::Proved { self.again } else { SETTLE + PROOF as u32 };
        if self.step < due {
            return None;
        }
        let Some(now) = self.last_times() else {
            // (The next frames, until the hitch is none of the last.)
            return (self.step >= due + UNPROVED).then(|| self.end(Why::Hitches));
        };
        match self.trial {
            Trial::None => None,
            Trial::First { before } => self.verdict(before, now, AGAIN[0]),
            Trial::Proved => {
                self.goes_on(Trial::Down { before: now });
                Some(self.turn(false, Why::Look))
            }
            Trial::Down { before } => {
                self.goes_on(Trial::Up { before, without: now });
                Some(self.turn(true, Why::Look))
            }
            Trial::Up { before, without } => {
                let with = Times { mean: (before.mean + now.mean) / 2, long: (before.long + now.long) / 2 };
                let end = self.verdict(without, with, (2 * self.again).min(AGAIN[1]));
                if end.is_none() {
                    // (Only a look that it passed says that a raise is worth another soon.)
                    self.longer = REST[0];
                }
                end
            }
        }
    }

    /// `without` the raise and `with` it: given up, or looked at again after so many frames.
    fn verdict(&mut self, without: Times, with: Times, again: u32) -> Option<Change> {
        self.compared = Some([without, with]);
        if with.mean + without.mean / SHORTER >= without.mean {
            return Some(self.end(Why::NoShorter));
        }
        if with.long > without.long + without.long / LONGER {
            return Some(self.end(Why::Longer));
        }
        self.again = again;
        self.goes_on(Trial::Proved);
        None
    }

    fn goes_on(&mut self, trial: Trial) {
        (self.trial, self.step) = (trial, 0);
    }

    /// Our waits are over: the title's tick begins.
    fn began(&mut self, now: u64) {
        self.waited = now.saturating_sub(self.asked);
    }

    /// The main thread flips the frame heaps, the render thread idle; `recorded`: when that was done,
    /// 0 if it is not known to be. Also where no tick runs: raised workers go back there.
    fn flipped(&mut self, now: u64, recorded: &AtomicU64) -> Option<Change> {
        if self.asked == 0 {
            return None;
        }
        if now.saturating_sub(self.asked) >= APART {
            return self.stopped();
        }
        if !self.flipped {
            self.flipped = true;
            let done = recorded.swap(0, Relaxed);
            self.stood = (done != 0).then(|| now.saturating_sub(done));
        }
        None
    }

    /// The ticks have stopped for a while: nothing seen before counts.
    fn stopped(&mut self) -> Option<Change> {
        (self.fors, self.against, self.seen) = (0, 0, 0);
        (self.trial != Trial::None).then(|| self.end(Why::Pause))
    }

    /// The raise ends. A pause and the processors say nothing of the next one.
    fn end(&mut self, why: Why) -> Change {
        let failed = matches!(why, Why::NoShorter | Why::Longer | Why::Hitches);
        if failed || matches!(why, Why::Held | Why::Render) {
            self.rest = self.longer.min(self.longest);
            self.longer = (2 * self.rest).min(self.longest);
        }
        self.counts.failed += u32::from(failed);
        (self.fors, self.against, self.seen) = (0, 0, 0);
        self.goes_on(Trial::None);
        self.turn(false, why)
    }

    /// The workers go up, or back, where they may be already (at the end of a raise in a look).
    fn turn(&mut self, raised: bool, why: Why) -> Change {
        self.counts.changes += u32::from(self.raised != raised);
        self.raised = raised;
        Change { raised, why, said: why != Why::Look && self.counts.changes <= LINES }
    }

    /// The counts, every [`SAY`].
    fn due(&mut self, now: u64) -> Option<Counts> {
        if self.said == 0 {
            self.said = now;
        }
        if now.saturating_sub(self.said) < SAY {
            return None;
        }
        self.said = now;
        let counts = std::mem::take(&mut self.counts);
        (counts.frames != 0).then_some(counts)
    }
}

/// A worker of the first pool, by a handle of ours: the title may close its own.
struct Worker {
    slot: usize,
    id: u32,
    thread: OwnedHandle,
    /// The level it is to have again; `None`: not raised by us, or back.
    otherwise: Option<i32>,
}

impl Worker {
    fn raise(&mut self, level: i32) {
        use windows_sys::Win32::System::Threading::{GetThreadPriority, SetThreadPriority};
        let thread = self.thread.as_raw_handle();
        // SAFETY: a thread handle of ours. (What it answers when it fails is above every level.)
        let was = unsafe { GetThreadPriority(thread) };
        // SAFETY: as above.
        if was < level && unsafe { SetThreadPriority(thread, level) } != 0 {
            self.otherwise = Some(was);
        }
    }

    /// Back, unless somebody else has set it lower since. Who has it higher now may have it so for a
    /// while and put the raise back then: it stays owed, and is asked after again.
    fn back(&mut self, level: i32) {
        use windows_sys::Win32::System::Threading::{GetThreadPriority, SetThreadPriority};
        let thread = self.thread.as_raw_handle();
        let Some(otherwise) = self.otherwise else { return };
        // SAFETY: a thread handle of ours.
        let is = unsafe { GetThreadPriority(thread) };
        if is == level {
            // SAFETY: as above.
            unsafe { SetThreadPriority(thread, otherwise) };
        }
        if is <= level {
            self.otherwise = None;
        }
    }
}

/// The workers that made themselves known, and whether they are raised now.
struct Workers {
    all: Vec<Worker>,
    raised: bool,
}

impl Workers {
    const NEW: Workers = Workers { all: Vec::new(), raised: false };

    /// `thread` is the worker of `slot`, in the place of one that was there before.
    fn add(&mut self, slot: usize, thread: OwnedHandle, level: i32) {
        // SAFETY: a thread handle of ours.
        let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread.as_raw_handle()) };
        let mut worker = Worker { slot, id, thread, otherwise: None };
        if self.raised {
            worker.raise(level);
        }
        self.all.retain(|other| other.slot != slot);
        self.all.push(worker);
    }

    fn turn(&mut self, raised: bool, level: i32) {
        self.raised = raised;
        for worker in &mut self.all {
            if raised { worker.raise(level) } else { worker.back(level) }
        }
    }

    /// The title asks for `given` for the thread `id`: `set` sets it, for a raised worker the raise.
    fn asked(&mut self, id: u32, given: i32, level: i32, set: impl FnOnce(i32) -> i32) -> i32 {
        let raised = self.raised && given < level;
        let Some(worker) = self.all.iter_mut().find(|worker| worker.id == id) else { return set(given) };
        let done = set(if raised { level } else { given });
        if done != 0 {
            worker.otherwise = raised.then_some(given);
        }
        done
    }
}

static RULE: Mutex<Rule> = Mutex::new(Rule::NEW);
/// Taken by a worker once in its life, by the main thread at a change, and where the title sets a
/// thread's priority.
static WORKERS: Mutex<Workers> = Mutex::new(Workers::NEW);
/// When the render thread was done recording the last frame; 0 while it records.
static RECORDED: AtomicU64 = AtomicU64::new(0);

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many of the pool's workers, from the first slot on, and to which level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    most: usize,
    level: i32,
}

static PLAN: OnceLock<Option<Plan>> = OnceLock::new();

/// What is to be done; `None` before [`start`] and where nothing is.
#[inline]
fn plan() -> Option<Plan> {
    PLAN.get().copied().flatten()
}

#[inline]
pub fn on() -> bool {
    plan().is_some()
}

fn how_many(raw: Option<&str>) -> usize {
    match raw.map(str::trim) {
        Some(all) if all.eq_ignore_ascii_case("all") => ALL,
        Some(n) => n.parse().unwrap_or(0).min(ALL),
        None => MOST,
    }
}

fn how_high(raw: Option<&str>) -> i32 {
    raw.and_then(|v| v.trim().parse().ok()).unwrap_or(1).clamp(1, 2)
}

/// The most frames until the next raise: a long drive on a PC whose processor is the limit has one
/// raise after another end for the recording, also those that made the frames shorter, and at 28 frames
/// a second [`REST`]'s last is two and a half minutes (a player's log, 2026-12-31).
fn how_long(raw: Option<&str>) -> u32 {
    raw.and_then(|v| v.trim().parse().ok()).unwrap_or(REST[1]).clamp(REST[0], REST[1])
}

/// The plan, or why there is none. `asked`: the level asked for; `cap`: what the cap for small
/// processors leaves of one; `jobs`: the job workers' level, `None` where each thread has the title's;
/// `ours`: whether they sleep by the layer.
fn planned(
    most: usize,
    asked: i32,
    cap: impl Fn(i32) -> i32,
    jobs: Option<i32>,
    ours: bool,
) -> Result<Plan, &'static str> {
    let (level, recording) = (cap(asked), cap(roles::HIGHEST));
    match jobs.map(&cap) {
        None => Err("every thread runs at the priority the title asks for (CMAC_THREAD_ROLES=0)"),
        // (Beside the recording only at level 2, asked for and uncapped.)
        Some(_) if level >= recording && recording < roles::HIGHEST => {
            Err("the recording and render threads have no higher priority here (CMAC_TITLE_PRIORITY_MAX, or 12 logical \
                 processors or fewer)")
        }
        Some(have) if have >= level => Err("they run at that priority or above it already (CMAC_JOB_PRIO)"),
        Some(_) if !ours => Err("they sleep as the title has them (CMAC_JOB_FUTEX=0, or another build)"),
        Some(_) => Ok(Plan { most, level }),
    }
}

/// Reads the switches. Once, before the title runs; `ours`: the job workers sleep by the layer, where
/// they make themselves known.
pub fn start(ours: bool) {
    PLAN.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        let most = how_many(var(SWITCH).as_deref());
        if most == 0 {
            return None;
        }
        let level = how_high(var(SWITCH_LEVEL).as_deref());
        let longest = how_long(var(SWITCH_REST).as_deref());
        lock(&RULE).longest = longest;
        let plan = planned(most, level, super::capped_title_priority, roles::jobs(), ours);
        match plan {
            Ok(Plan { most, level }) => tracing::info!(
                most,
                level,
                otherwise = roles::jobs().map(super::capped_title_priority),
                recording = super::capped_title_priority(roles::HIGHEST),
                longest_rest = longest,
                "job workers: so many of the first pool are raised while the frame waits for the title's tick \
                 ({SWITCH}, {SWITCH_LEVEL}, {SWITCH_REST})"
            ),
            Err(why) => tracing::info!("job workers: {SWITCH} does nothing: {why}"),
        }
        plan.ok()
    });
}

/// The calling thread is the worker of the first pool's slot `slot`.
pub fn worker(slot: usize) {
    let Some(plan) = plan().filter(|plan| slot < plan.most) else { return };
    // SAFETY: this thread's pseudo-handle, borrowed to make one of our own of it.
    let thread = unsafe { BorrowedHandle::borrow_raw(windows_sys::Win32::System::Threading::GetCurrentThread()) };
    match thread.try_clone_to_owned() {
        Ok(thread) => lock(&WORKERS).add(slot, thread, plan.level),
        Err(error) => tracing::warn!(%error, slot, "job workers: {SWITCH}: a worker is left as it is, no handle of it"),
    }
}

/// The title sets the priority of `thread`, which comes to `given`; `set` calls the host's function.
pub(super) fn title_sets(thread: *mut c_void, given: i32, set: impl FnOnce(i32) -> i32) -> i32 {
    let Some(plan) = plan() else { return set(given) };
    // SAFETY: the title's handle, as the host's own call takes it; 0 if it is none.
    let id = unsafe { windows_sys::Win32::System::Threading::GetThreadId(thread) };
    lock(&WORKERS).asked(id, given, plan.level, set)
}

/// The main thread is about to run a game tick, ahead of our waits.
#[inline]
pub fn tick_asked() {
    if let Some(plan) = plan() {
        judge(plan);
    }
}

fn judge(plan: Plan) {
    let now = now();
    let mut rule = lock(&RULE);
    let change = rule.asked(now, cmac_gpu::reflex::held_us() * US, processors);
    let (counts, processors, compared) = (rule.due(now), rule.processors, rule.compared);
    // (With the processors, every so many frames: a worker that somebody had higher when they went back.)
    let owed = !rule.raised && rule.looked == 1;
    drop(rule);
    if let Some(change) = change {
        turn(plan, change);
    } else if owed {
        lock(&WORKERS).turn(false, plan.level);
    }
    if let Some(c) = counts {
        let known = lock(&WORKERS).all.len();
        // (The last trial: the frames' mean time without the raise and with it, and the long ones'.)
        let [without, with] = compared.map_or([None; 2], |both| both.map(Some));
        tracing::info!(
            without_us = without.map(|t| t.mean),
            with_us = with.map(|t| t.mean),
            long_without_us = without.map(|t| t.long),
            long_with_us = with.map(|t| t.long),
            "job workers ({SWITCH}): raised in {} of {} frames, {} changes, {} raises failed their trial; for a raise \
             {} frames, neither for nor against {}, against it our wait, the card or a cap in {} and the render \
             thread in {}; {} frames had to go by after a raise given up; {known} workers known, {processors} \
             processors",
            c.raised,
            c.frames,
            c.changes,
            c.failed,
            c.fors,
            c.between,
            c.held,
            c.render,
            c.rested,
        );
    }
}

/// Those waits are over.
#[inline]
pub fn tick_began() {
    if on() {
        lock(&RULE).began(now());
    }
}

/// The main thread flips the frame heaps.
#[inline]
pub fn flipped() {
    if let Some(plan) = plan() {
        let change = lock(&RULE).flipped(now(), &RECORDED);
        if let Some(change) = change {
            turn(plan, change);
        }
    }
}

/// The render thread begins to record a frame's phases, or is done with them.
#[inline]
pub fn recording(begins: bool) {
    if on() {
        RECORDED.store(if begins { 0 } else { now() }, Relaxed);
    }
}

#[cold]
fn turn(plan: Plan, change: Change) {
    lock(&WORKERS).turn(change.raised, plan.level);
    if change.said {
        let now = if change.raised { "raised" } else { "back at their own level" };
        tracing::info!("job workers {now} ({SWITCH}): {}", change.why.words());
    }
}

/// The logical processors the title's threads may run on now.
fn processors() -> u32 {
    use windows_sys::Win32::System::Threading::{
        ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetProcessAffinityMask,
    };
    let (mut process, mut system) = (0usize, 0usize);
    // SAFETY: the pseudo-handle of this process and two words of ours.
    let told = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system) } != 0;
    // SAFETY: a plain query.
    let everywhere = || unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    in_masks(told.then_some(process), super::bound_to(), everywhere)
}

/// [`processors`] for the process's mask (`None`: not told, and then none), the one the title's
/// threads are bound to, and the count of every group's, for a process with threads in several: its
/// mask is 0, and it can not have been limited to a part of one.
fn in_masks(process: Option<usize>, bound: Option<usize>, everywhere: impl FnOnce() -> u32) -> u32 {
    match process {
        None => 0,
        Some(0) => bound.map_or_else(everywhere, usize::count_ones),
        Some(process) => match process & bound.unwrap_or(process) {
            0 => process.count_ones(),
            both => both.count_ones(),
        },
    }
}

#[cfg(test)]
mod tests;
