//! Idle memory of the card let go by age (`CMAC_VRAM_TRIM`), before the
//! system runs out of budget and moves memory the frame needs to the PC's.
//!
//! A thread of its own (`cmac-vram-trim`, below normal priority) looks at the
//! card's use four times a second. The nearer the use is to the budget, the
//! shorter an object may lie idle before it goes ([`rules::Tier`]). A card with
//! a budget of 12 GiB or more is left alone until its use comes within the
//! reserve of the target ([`rules::Load::has_room`]).
//!
//! **What is let go, and what proves it unused.** Two kinds, both made again
//! whole from what is still there:
//! - the card's copy of a title buffer (`shadow/trim.rs`): title memory has
//!   the bytes. Only the table of buffers holds it (`Arc::strong_count` 1: no
//!   list that was not reset since, no answer a draw state keeps), only it
//!   holds its host buffer (`host::references` 1: no descriptor slot views
//!   it), no shader write was ever declared for it, nothing waits to go into
//!   it or come back;
//! - a kept mip texture (`mips/trimmed.rs`): no handle shows it. Only the
//!   store holds it, and only it holds its host texture.
//!
//! All of it is looked at again under the table's own lock at the moment the
//! object leaves the table, with its last use the one it was offered with: one
//! used in between stays. The memory itself is freed when every submission
//! that ran at that moment has finished (`crate::host::retire_release_many`).
//! The tables are only tried (`try_lock`, `try_read`, `try_write`): a busy one
//! is left for the next look.
//!
//! What is let go and how much of it was asked for again is said in one line a
//! minute, while there is any, so that a log says whether a fault in the
//! picture can come from here.
//!
//! 2026-12-22. Its third kind, a title texture's own host texture let go and made again
//! at the next bind, is not here. A title's view slot keeps the texture it shows
//! (`descriptor/host.rs`), so by the rule above there is next to none to take; and one
//! made again shows zeros where the record of its memory is gone
//! (`texevents::object_made`), or for a submission where its slot is made in that
//! submission's drain (`descriptor::stated_late`): a black object.

pub(crate) mod rules;
#[cfg(test)]
mod tests;

use std::any::Any;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) use rules::{Candidate, KINDS, Kind, Load, Rule, Tier};

/// What `CMAC_VRAM_TRIM` asks for, read once.
pub(crate) fn rule() -> Rule {
    static ASKED: OnceLock<Rule> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let rule = rule_of(cmac_core::switch::word("CMAC_VRAM_TRIM", &["0", "off", "1", "on", "auto", "lmb"]));
        tracing::info!(
            ?rule,
            "card memory: idle copies are let go by age when the card runs short (CMAC_VRAM_TRIM; 0: never, lmb: from \
             70% of the budget on every card)"
        );
        rule
    })
}

fn rule_of(word: Option<&str>) -> Rule {
    match word {
        Some("0" | "off") => Rule::Off,
        Some("lmb") => Rule::Everywhere,
        _ => Rule::ByCard,
    }
}

/// Whether there is a trimmer: the uses it judges ages by are noted then.
pub(crate) fn on() -> bool {
    rule() != Rule::Off
}

/// What a source let go: out of its table, not freed yet.
pub(crate) struct Gone {
    pub(crate) objects: u64,
    pub(crate) bytes: u64,
    pub(crate) retired: Vec<Box<dyn Any + Send>>,
}

impl Gone {
    pub(crate) fn none() -> Self {
        Self { objects: 0, bytes: 0, retired: Vec::new() }
    }

    pub(crate) fn push(&mut self, bytes: u64, object: impl Any + Send) {
        self.objects += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.retired.push(Box::new(object));
    }
}

/// Where the idle objects come from (a trait for the tests).
pub(crate) trait Sources {
    fn now(&self) -> u64;
    /// The objects idle for `ms` and `frames`.
    fn offer(&mut self, ms: u64, frames: u64, out: &mut Vec<Candidate>);
    /// Takes the `chosen` that are still unused out of their table.
    fn let_go(&mut self, kind: Kind, chosen: &[Candidate]) -> Gone;
    /// Empty heaps back to the system: their bytes.
    fn release_empty_heaps(&mut self, _tier: Tier, _freed_bytes: u64) -> u64 {
        0
    }
}

/// Looks between two tries at the empty heaps with nothing let go, doubled
/// while they find nothing.
const EMPTY_HEAPS_EVERY: u64 = 4;
const EMPTY_HEAPS_MOST: u64 = 120;

/// The trimmer between two looks.
pub(crate) struct State {
    tier: Tier,
    ticks: u64,
    stretch: u64,
    /// Let go and back soon, this second.
    second: [u64; 2],
    window: VecDeque<[u64; 2]>,
    quiet_s: u64,
    heaps_next: u64,
    heaps_nothing: u32,
}

impl State {
    pub(crate) fn new() -> Self {
        Self {
            tier: Tier::Calm,
            ticks: 0,
            stretch: 1,
            second: [0; 2],
            window: VecDeque::new(),
            quiet_s: 0,
            heaps_next: 0,
            heaps_nothing: 0,
        }
    }
}

/// One look's outcome.
#[derive(Debug)]
pub(crate) struct Tick {
    pub(crate) tier: Tier,
    /// The sources were asked.
    pub(crate) passed: bool,
    /// By kind: objects and bytes let go.
    pub(crate) gone: [[u64; 2]; KINDS],
}

/// One look: with nothing to let go (`rules::goal` 0) no source is asked and
/// no lock of theirs taken.
pub(crate) fn step(
    state: &mut State,
    rule: Rule,
    load: Option<Load>,
    sources: &mut impl Sources,
    at_once: bool,
    back: u64,
) -> Tick {
    state.ticks = state.ticks.saturating_add(1);
    state.second[1] = state.second[1].saturating_add(back);
    if state.ticks.is_multiple_of(1000 / rules::TICK_MS) {
        state.window.push_back(state.second);
        if state.window.len() > rules::WINDOW_S {
            state.window.pop_front();
        }
        state.quiet_s = if state.second[1] > 0 { 0 } else { state.quiet_s.saturating_add(1) };
        let [let_go, soon] = state.window.iter().fold([0u64; 2], |s, w| [s[0] + w[0], s[1] + w[1]]);
        let (stretch, eased) = rules::stretch(state.stretch, let_go, soon, state.quiet_s);
        state.stretch = stretch;
        if eased {
            state.quiet_s = 0;
        }
        state.second = [0; 2];
    }

    let was = state.tier;
    let tier = load.map_or(Tier::Calm, |l| rules::tier(rule, &l, was));
    state.tier = tier;
    if tier < Tier::Critical {
        (state.heaps_nothing, state.heaps_next) = (0, 0);
    }
    let mut out = Tick { tier, passed: false, gone: [[0; 2]; KINDS] };
    let Some(load) = load else { return out };
    if !(at_once || tier > was || state.ticks.is_multiple_of(u64::from(tier.pass().every))) {
        return out;
    }
    let goal = rules::goal(rule, &load, tier);
    if goal == 0 {
        return out;
    }

    out.passed = true;
    let pass = tier.pass();
    let mut offered = Vec::new();
    sources.offer(
        pass.idle_ms.saturating_mul(state.stretch),
        pass.idle_frames.saturating_mul(state.stretch),
        &mut offered,
    );
    let chosen = rules::choose(rule, &offered, sources.now(), tier, state.stretch, goal);
    let mut freed = 0u64;
    for kind in Kind::ALL {
        let of_kind: Vec<Candidate> = chosen.iter().copied().filter(|c| c.kind == kind).collect();
        if of_kind.is_empty() {
            continue;
        }
        let gone = sources.let_go(kind, &of_kind);
        out.gone[kind as usize] = [gone.objects, gone.bytes];
        freed = freed.saturating_add(gone.bytes);
        state.second[0] = state.second[0].saturating_add(gone.objects);
        if !gone.retired.is_empty() {
            // Freed once every submission running now has finished.
            crate::host::retire_release_many(gone.retired.len(), usize::try_from(gone.bytes).unwrap_or(usize::MAX), gone.retired);
        }
    }
    let stepped_up = tier > was && tier >= Tier::Critical;
    if freed > 0 || stepped_up || (tier >= Tier::Critical && state.ticks >= state.heaps_next) {
        let released = sources.release_empty_heaps(tier, freed);
        if freed > 0 || released > 0 {
            state.heaps_nothing = 0;
            state.heaps_next = state.ticks + EMPTY_HEAPS_EVERY;
        } else {
            state.heaps_nothing = (state.heaps_nothing + 1).min(5);
            state.heaps_next = state.ticks + (EMPTY_HEAPS_EVERY << state.heaps_nothing).min(EMPTY_HEAPS_MOST);
        }
    }
    out
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::new()));
static AT_ONCE: AtomicBool = AtomicBool::new(false);
static THREAD: OnceLock<Option<std::thread::Thread>> = OnceLock::new();
static TIER: AtomicU8 = AtomicU8::new(0);
static STRETCH: AtomicU64 = AtomicU64::new(1);

/// Whether the card was over its budget at the last look, or is not back at its target since
/// ([`Tier::Over`]): every idle empty heap goes then. Never with `CMAC_VRAM_TRIM=0`.
pub(crate) fn over() -> bool {
    TIER.load(Relaxed) == Tier::Over as u8
}

const LET_GO: usize = 0;
const LET_GO_BYTES: usize = 1;
const MADE_AGAIN: usize = 2;
const BACK_SOON: usize = 3;
const COUNTS: usize = 4;
/// By kind, since the start.
static TOTAL: [[AtomicU64; COUNTS]; KINDS] = [const { [const { AtomicU64::new(0) }; COUNTS] }; KINDS];
/// Early returns not yet given to [`step`].
static BACK_PENDING: AtomicU64 = AtomicU64::new(0);
/// Passes, and the longest in microseconds.
static PASSES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn totals() -> [[u64; COUNTS]; KINDS] {
    std::array::from_fn(|k| std::array::from_fn(|i| TOTAL[k][i].load(Relaxed)))
}

/// Starts the trimmer's thread, once and only with a trimmer
/// (`crate::cardmem::pressure_tick`, as a frame of the title begins).
pub(crate) fn start() {
    if THREAD.get().is_some() || !on() || crate::host::host_if_initialized().is_none() {
        return;
    }
    THREAD.get_or_init(|| {
        let made = std::thread::Builder::new().name("cmac-vram-trim".into()).spawn(|| {
            priority(false);
            let mut said = Said::new();
            loop {
                std::thread::park_timeout(Duration::from_millis(rules::TICK_MS));
                live_tick(AT_ONCE.swap(false, Relaxed), &mut said);
            }
        });
        match made {
            Ok(handle) => Some(handle.thread().clone()),
            Err(e) => {
                tracing::warn!(error = %e, "card memory: no thread to let idle copies go; they stay as before");
                None
            }
        }
    });
}

/// Has the trimmer look now (a refused allocation, `super::commit`).
pub(crate) fn wake() {
    if let Some(Some(thread)) = THREAD.get() {
        AT_ONCE.store(true, Relaxed);
        thread.unpark();
    }
}

/// This thread at normal priority, or below it: it holds a table's lock for a
/// moment only at normal priority, so that a frame's thread never waits for
/// one that is not run.
fn priority(normal: bool) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
    };
    // SAFETY: a plain call on the thread itself.
    unsafe { SetThreadPriority(GetCurrentThread(), if normal { THREAD_PRIORITY_NORMAL } else { THREAD_PRIORITY_BELOW_NORMAL }) };
}

/// An object let go at `trimmed` (`crate::host::moment`) was made again:
/// counted, and one that comes back soon makes the next ones wait longer.
pub(crate) fn made_again(kind: Kind, trimmed: u64) {
    let t = &TOTAL[kind as usize];
    t[MADE_AGAIN].fetch_add(1, Relaxed);
    if !rules::idle(crate::host::moment(), trimmed, rules::SOON_MS, 0) {
        t[BACK_SOON].fetch_add(1, Relaxed);
        BACK_PENDING.fetch_add(1, Relaxed);
    }
}

/// The tables of the running title.
struct Live {
    /// On the trimmer's own thread ([`priority`]).
    own: bool,
}

impl Live {
    fn raised<T>(&self, run: impl FnOnce() -> T) -> T {
        if !self.own {
            return run();
        }
        priority(true);
        let out = run();
        priority(false);
        out
    }
}

impl Sources for Live {
    fn now(&self) -> u64 {
        crate::host::moment()
    }

    fn offer(&mut self, ms: u64, frames: u64, out: &mut Vec<Candidate>) {
        self.raised(|| {
            crate::shadow::trim::offer(ms, frames, out);
            crate::mips::trim_offer(ms, frames, out);
        });
    }

    fn let_go(&mut self, kind: Kind, chosen: &[Candidate]) -> Gone {
        self.raised(|| match kind {
            Kind::Buffer => crate::shadow::trim::let_go(chosen),
            Kind::Mips => crate::mips::trim_let_go(chosen),
        })
    }

    fn release_empty_heaps(&mut self, tier: Tier, freed: u64) -> u64 {
        if tier < Tier::Warm && freed == 0 {
            return 0;
        }
        // 2026-12-29: within the budget the empty heaps are the business of the worker that makes
        // them (`crate::nextheap`). Thrown away here, they were made again a moment later, and the
        // driver took up to 190 ms for each. For an allocation refused everything empty goes.
        let bytes = if !self.own || !crate::nextheap::watches() {
            crate::heaps::release_empty_card_heaps(usize::from(tier < Tier::Warm))
        } else if tier == Tier::Over {
            crate::heaps::release_idle_empty_card_heaps()
        } else {
            0
        };
        crate::directslab::reclaim();
        crate::rt::trim_transients();
        bytes
    }
}

fn record(tick: &Tick, stretch: u64, took: Duration) {
    TIER.store(tick.tier as u8, Relaxed);
    STRETCH.store(stretch, Relaxed);
    if tick.passed {
        PASSES[0].fetch_add(1, Relaxed);
        PASSES[1].fetch_max(took.as_micros() as u64, Relaxed);
    }
    for kind in Kind::ALL {
        let [n, bytes] = tick.gone[kind as usize];
        TOTAL[kind as usize][LET_GO].fetch_add(n, Relaxed);
        TOTAL[kind as usize][LET_GO_BYTES].fetch_add(bytes, Relaxed);
    }
}

fn live_tick(at_once: bool, said: &mut Said) {
    let load = super::fresh_figures().filter(|f| f.budget != 0).map(|f| Load { used: f.used, budget: f.budget });
    let back = BACK_PENDING.swap(0, Relaxed);
    let began = Instant::now();
    let (tick, stretch) = {
        let mut state = STATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let tick = step(&mut state, rule(), load, &mut Live { own: true }, at_once, back);
        (tick, state.stretch)
    };
    record(&tick, stretch, began.elapsed());
    said.minute(load);
}

/// A pass at once as if over the budget, for an allocation the system refused
/// (`super::commit`), on the caller's thread: the bytes let go. The caller
/// holds none of the tables' locks (they are tried only). None while the
/// trimmer's own look runs: it is woken.
pub(crate) fn trim_urgent() -> u64 {
    if !on() {
        return 0;
    }
    let budget = super::fresh_figures().filter(|f| f.budget != 0);
    let load = budget.map_or(Load { used: 1 << 30, budget: 1 << 30 }, |f| Load { used: f.used.max(f.budget), budget: f.budget });
    let began = Instant::now();
    let Ok(mut state) = STATE.try_lock() else {
        wake();
        return 0;
    };
    let tick = step(&mut state, rule(), Some(load), &mut Live { own: false }, true, 0);
    let stretch = state.stretch;
    drop(state);
    record(&tick, stretch, began.elapsed());
    tick.gone.iter().map(|g| g[1]).sum()
}

/// What the minute's line said last.
struct Said {
    at: Instant,
    totals: [[u64; COUNTS]; KINDS],
    refused: [u64; 4],
}

impl Said {
    const EVERY: Duration = Duration::from_secs(60);

    fn new() -> Said {
        Said { at: Instant::now(), totals: totals(), refused: super::commit::counts() }
    }

    /// Once a minute, what was let go and made again since the last line;
    /// nothing said while there was nothing.
    fn minute(&mut self, load: Option<Load>) {
        if self.at.elapsed() < Said::EVERY {
            return;
        }
        self.at = Instant::now();
        let (now, refused) = (totals(), super::commit::counts());
        if now == self.totals && refused == self.refused {
            return;
        }
        let since = |k: usize, i: usize| now[k][i] - self.totals[k][i];
        let kinds: Vec<String> = Kind::ALL
            .iter()
            .map(|&kind| {
                let k = kind as usize;
                format!(
                    "{} {} ({} MB; {} made again, {} of them within {} s)",
                    kind.name(),
                    since(k, LET_GO),
                    since(k, LET_GO_BYTES) >> 20,
                    since(k, MADE_AGAIN),
                    since(k, BACK_SOON),
                    rules::SOON_MS / 1000,
                )
            })
            .collect();
        let load = load.unwrap_or(Load { used: 0, budget: 0 });
        tracing::info!(
            "card memory: let go in the last minute, unused: {}; refused allocations {}, made after memory was given back \
             {}; the use {} of a budget of {} MB ({}); ages x{} (CMAC_VRAM_TRIM, CMAC_COMMIT_GIVE_BACK)",
            kinds.join(", "),
            refused[0] - self.refused[0],
            refused[1] - self.refused[1],
            load.used >> 20,
            load.budget >> 20,
            Tier::of(TIER.load(Relaxed)).name(),
            STRETCH.load(Relaxed),
        );
        (self.totals, self.refused) = (now, refused);
    }
}

/// The end of the account's line (`super::line`): the counts since the start.
pub(crate) fn summary() -> String {
    if !on() {
        return "; idle copies stay (CMAC_VRAM_TRIM=0)".to_owned();
    }
    let t = totals();
    let kinds: Vec<String> = Kind::ALL
        .iter()
        .map(|&kind| {
            let [n, bytes, again, soon] = t[kind as usize];
            format!("{} {n} ({} MB, {again} made again, {soon} soon)", kind.name(), bytes >> 20)
        })
        .collect();
    format!(
        "; let go unused since the start (CMAC_VRAM_TRIM): {}; {} passes, the longest {} us",
        kinds.join(", "),
        PASSES[0].load(Relaxed),
        PASSES[1].load(Relaxed),
    )
}
