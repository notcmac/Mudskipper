//! The self-tuning shaders' one owner (2026-12-23, the learning plan's §2.4, F4): the saved
//! verdicts, the program under test, the one gate for every live use of a variant, the one pick
//! contract and the one variant id. Written before B2-B8 are coded so they code against one
//! contract; here only the types and the signatures, with no behaviour: nothing is tuned, read,
//! written or started, and [`current`] gives back the original.
//!
//! The parts that come here, each by its own lane: `siblings` (B2), `check/` (B3), `file` and
//! `carry` (B5), `sched` (B6), `live` (B8), `pack` (B7). The timing duel stays in
//! `cardzones::duel` (B4), which needs the private `Stamps`.
//!
//! Cache: NONE. Not in the translator; it moves no key.
//!
//! Whether the tuning runs at all: [`on`], from `crate::new_work` (`CMAC_TUNE`, held on every
//! card until its gate: off there, and then nothing here is asked).
//!
//! B5, B6 and B8 (wave 2, 2026-12-23; design-b5b6b8, review B §6): the run's state lives here.
//! - [`use_dir`] / [`use_dir_read_only`] (`apps/cmac` `run.rs`, `run/prepare.rs`) and
//!   [`set_game`] say where `cache\tuning\` is and which game build runs; nothing is made there
//!   until the tuning is on and has something to write.
//! - [`open`] at the host device (its call is the integration lane's, `host.rs` after the AMD
//!   block) reads `tuning.bin` ([`file`]), carries it over a change ([`carry`]), judges the last
//!   run's end ([`live`]), and fixes the run's [`Mode`]. With the tuning off (every NVIDIA card
//!   while held) it reads, writes and starts nothing.
//! - [`chosen`], [`candidates`], [`making`], [`made`], [`compared`], [`dueled`],
//!   [`whole_frame`], [`refused`], [`hot`] are the B2/B3/B4 calls into the saved verdicts.
//! - [`second`] (after `sessionwatch::second`, the integration lane's call) runs the scheduler
//!   ([`sched`]), sets [`ACTIVE`], writes the progress file of a "Tune my PC" run and saves at
//!   most once a minute.
//! - [`end_clean`] beside each normal `blackbox::stop()`, [`lost`] in the card-lost path.
//! - The `cmac tune` command's work: [`status`], [`export`], [`reset`], [`pack_command`].
//!
//! The owner's rule (Q4, 2026-12-23): a winner is used in play only once a (words left out) run
//! confirmed it (whole frame); in quiet play a `Won` variant waits.
//!
//! The progress of a "Tune my PC" run goes to `cache\tuning\progress.txt` (no new switch: the
//! launcher knows the cache folder): `state=listing|tuning|confirming|done`, `programs=`,
//! `settled=`, `scene=` (the session watch's scene number), `checking=`, `dueling=` lines.
//!
//! Black box: 862 `tuning_choice` (adopted), 863 `tuning_reject`, 866 `tuning_session`, 869
//! `tuning_safety`; the meta `shader.tune`; event 860's bits 41-44 and 54-55 are
//! `crate::new_work`'s (a run turned off after bad ends says why 5 there).

// B3: the exactness check on the card.
pub(crate) mod check;
pub(crate) mod carry;
pub(crate) mod file;
pub(crate) mod live;
pub(crate) mod pack;
pub(crate) mod sched;
// B2: the siblings, and the glue that runs B3 and B4 on them in play (wave 3).
pub(crate) mod siblings;
// §6c: the rewrite search (lane W6-search).
pub(crate) mod search;
// 2026-12-25 (the cut plan's X4b): forced per-program variants on an AMD card (`CMAC_TUNE_FORCE`).
pub mod forced;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use mudskipper_blackbox::{self as bb, payload::learning as ev};

/// Whether the tuning's machinery runs in this run: the tuning on, or the learned constants on
/// (they bring it in without B's knobs; `crate::new_work::tune_machinery`).
pub(crate) fn on() -> bool {
    crate::new_work::tune_machinery()
}

/// What makes a sibling differ from the original: one 64-bit id, the file's and the black
/// box's (events 862/863). Packed: `knobs` bits 0-31, `replacement` 32-39, `constants` 40-55,
/// `spare` 56-63.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct VariantId {
    /// B1's knob word (32 bits, its own packing; no replacement and no version in it).
    pub knobs: u32,
    /// A prebuilt folder chosen as a knob: 0 none, 1.. the folder's index in `shader_replace`'s
    /// list.
    pub replacement: u8,
    /// C1: the low 16 bits of the learned fields' hash, 0 none.
    pub constants: u16,
    /// Reserved, 0.
    pub spare: u8,
}

impl VariantId {
    /// The original program: every knob at rest.
    pub(crate) const ORIGINAL: VariantId = VariantId { knobs: 0, replacement: 0, constants: 0, spare: 0 };

    pub(crate) const fn pack(self) -> u64 {
        self.knobs as u64 | (self.replacement as u64) << 32 | (self.constants as u64) << 40 | (self.spare as u64) << 56
    }

    pub(crate) const fn unpack(v: u64) -> Self {
        VariantId { knobs: v as u32, replacement: (v >> 32) as u8, constants: (v >> 40) as u16, spare: (v >> 56) as u8 }
    }
}

/// The one state machine of a variant, stored in B5's record (`state` byte; its code). B2's
/// run-time view is derived from it, never stored apart. Codes 16 and up are bad: never used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Verdict {
    /// Nothing known yet.
    Untried = 0,
    /// Some compares passed, not enough yet.
    Checking = 1,
    /// Coverage reached over runs (200 compares, 3 scenes, 2 runs).
    Passed = 2,
    /// Passed, and the duel was won.
    Won = 3,
    /// Passed, but not faster.
    Lost = 4,
    /// Won, and the whole-frame check confirmed it: used from the first frame.
    Adopted = 5,
    /// 200 compares and 3 scenes in this run: a duel may run (with the check's tripwire), a
    /// choice may not. Not carried to the next run as such (it reads back as `Checking`).
    CheckedThisRun = 6,
    /// It differed: the detail is the first differing byte.
    BadDifferent = 16,
    /// The card or the compiler crashed with it.
    BadCrashed = 17,
    /// Refused (ABI, not made, over budget).
    BadRefused = 18,
    /// It won alone, and the whole-frame check dropped it.
    DroppedWholeFrame = 19,
}

impl Verdict {
    /// Never used again (on this card and driver).
    pub(crate) const fn is_bad(self) -> bool {
        self as u8 >= 16
    }

    /// May run live in a duel: checked in this run, or passed over runs.
    pub(crate) const fn may_duel(self) -> bool {
        matches!(self, Verdict::CheckedThisRun | Verdict::Passed | Verdict::Won | Verdict::Lost | Verdict::Adopted)
    }

    /// May be the program's choice.
    pub(crate) const fn may_be_chosen(self) -> bool {
        matches!(self, Verdict::Adopted)
    }

    /// Its code in the file.
    pub(crate) const fn code(self) -> u8 {
        self as u8
    }

    /// The verdict of a code in the file, `None` for a code this build does not know.
    pub(crate) const fn of_code(code: u8) -> Option<Verdict> {
        Some(match code {
            0 => Verdict::Untried,
            1 => Verdict::Checking,
            2 => Verdict::Passed,
            3 => Verdict::Won,
            4 => Verdict::Lost,
            5 => Verdict::Adopted,
            6 => Verdict::CheckedThisRun,
            16 => Verdict::BadDifferent,
            17 => Verdict::BadCrashed,
            18 => Verdict::BadRefused,
            19 => Verdict::DroppedWholeFrame,
            _ => return None,
        })
    }
}

/// Why a variant would run for real: every live use goes through [`may_run_live`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum LiveUse {
    /// Arm B of a timing duel (B4).
    DuelArm,
    /// Arm B of the whole-frame confirmation (B4).
    ConfirmArm,
    /// The program's choice, used from the first frame.
    Chosen,
}

/// The program under test (its container hash), 0 for none. Only `sched` (B6) sets it; the
/// check (B3) and the duel (B4) read it.
pub(crate) static ACTIVE: AtomicU64 = AtomicU64::new(0);

/// The one gate for every live use of a variant. A duel of a `CheckedThisRun` variant keeps
/// the check's tripwire on (one shadow check every 120 frames; a difference ends the duel and
/// marks it bad). Off (or before [`open`]) nothing runs live, at the cost of one load.
///
/// - a duel's arm B: in `1` or `session`, the program under test, a verdict that may duel;
/// - a confirmation's arm B: in `session` only, a `Won` or `Adopted` variant;
/// - the choice: `Adopted` (the owner's Q4: confirmed by a (words left out) run).
pub(crate) fn may_run_live(program: u64, variant: VariantId, why: LiveUse) -> bool {
    let mode = mode();
    if mode == Mode::Off {
        return false;
    }
    let run = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(state) = run.as_ref().and_then(|r| r.verdict(program, variant)) else {
        return false;
    };
    // A `Won` confirmation arm runs only with its name in the end marker ([`confirmable`]; lock
    // order RUN before LIVE). An `Adopted` one already runs as the choice: no entry needed.
    let unlisted = why == LiveUse::ConfirmArm && state == Verdict::Won && !listed_unconfirmed(program, variant);
    live_rule(mode, state, why, ACTIVE.load(Relaxed) == program) && !unlisted
}

/// [`may_run_live`]'s rule, pure.
fn live_rule(mode: Mode, state: Verdict, why: LiveUse, under_test: bool) -> bool {
    match why {
        LiveUse::DuelArm => matches!(mode, Mode::Play | Mode::Session) && under_test && state.may_duel(),
        LiveUse::ConfirmArm => mode == Mode::Session && matches!(state, Verdict::Won | Verdict::Adopted),
        LiveUse::Chosen => state.may_be_chosen(),
    }
}

/// Which arm of a duel a dispatch was recorded as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Arm {
    Original = 0,
    Variant = 1,
}

/// What one dispatch of the program under test was recorded as (B4's `before` and `after`
/// take it): `(block << 1) | arm` read once, and the frame's low 32 bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Ticket {
    state: u64,
    frame: u32,
}

impl Ticket {
    pub(crate) const fn new(block: u32, arm: Arm, frame: u32) -> Self {
        Ticket { state: (block as u64) << 1 | arm as u64, frame }
    }

    pub(crate) const fn arm(&self) -> Arm {
        if self.state & 1 == 0 { Arm::Original } else { Arm::Variant }
    }

    pub(crate) const fn block(&self) -> u32 {
        (self.state >> 1) as u32
    }

    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }
}

// The one pick (F4) is `siblings::pick`: what a dispatch of a stock pipeline runs now, and the duel's
// ticket while its program is under test (`ACTIVE`); slot 0, what runs today, otherwise.

// ---- The run: B5's saved choices, B6's schedule, B8's safety (wave 2, 2026-12-23) ----

pub(crate) use carry::Use;
use file::{Card, Tuning, VariantRec};
use live::{End, Kind};

/// The tuning's mode in this run (design-b5b6b8 §4.1). The code is event 860's bits 54-55 and
/// event 866's `mode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(crate) enum Mode {
    /// Nothing read, nothing tried, saved choices unused.
    Off = 0,
    /// Adopted choices used, nothing new tried (`CMAC_TUNE=saved`, a preparation pass).
    Saved = 1,
    /// Saved choices and quiet tuning while playing (`CMAC_TUNE=1`).
    Play = 2,
    /// "Tune my PC" (`CMAC_TUNE=session`, the launcher's handshake).
    Session = 3,
}

impl Mode {
    const fn of(code: u8) -> Mode {
        match code & 3 {
            1 => Mode::Saved,
            2 => Mode::Play,
            3 => Mode::Session,
            _ => Mode::Off,
        }
    }

    pub(crate) const fn words(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Saved => "saved choices only",
            Mode::Play => "quiet tuning while playing",
            Mode::Session => "Tune my PC",
        }
    }

    const fn works(self) -> bool {
        matches!(self, Mode::Play | Mode::Session)
    }
}

/// The mode, pure: `tune_on` / `const_on` the parts on (`crate::new_work`), `word` `CMAC_TUNE`'s
/// as it read it (0 not read, 1 `saved`, 2 `1`, 3 `session`), the "off after bad ends" mark, and
/// a preparation pass (at most `Saved`). The learned constants alone bring the machinery in
/// (`Play`) without B's knobs.
pub(crate) fn mode_for(tune_on: bool, const_on: bool, word: u8, off_after_bad_ends: bool, read_only: bool) -> Mode {
    if off_after_bad_ends || !(tune_on || const_on) {
        return Mode::Off;
    }
    let m = if !tune_on {
        Mode::Play
    } else {
        match word {
            1 => Mode::Saved,
            3 => Mode::Session,
            _ => Mode::Play,
        }
    };
    if read_only { Mode::Saved } else { m }
}

static MODE: AtomicU8 = AtomicU8::new(Mode::Off as u8);

/// The run's mode (`Off` before [`open`]): one relaxed load.
pub(crate) fn mode() -> Mode {
    Mode::of(MODE.load(Relaxed))
}

/// The program the scheduler armed (named in `live.bin`); [`ACTIVE`] is it while the gate
/// allows work, 0 otherwise.
static ARMED: AtomicU64 = AtomicU64::new(0);

/// B1's knob meaning version (B1 owns it; wave 3 points this at B1's constant).
pub(crate) const KNOBS_VERSION: u32 = 1;

/// A proof: compares, distinct scenes, distinct runs (B3's rule).
pub(crate) const PROOF_COMPARES: u32 = 200;
pub(crate) const PROOF_SCENES: u16 = 3;
pub(crate) const PROOF_RUNS: u8 = 2;

const TUNING: &str = "tuning.bin";
const BAD: &str = "tuning.bad.bin";
const PROGRESS: &str = "progress.txt";
/// Runs (that reached the world with the tuning at work) a program stays on the hot list after
/// the listing last named it; `carry::age` drops its record after `carry::DORMANT_RUNS`.
const HOT_STALE_RUNS: u32 = 3;
/// The file is written at most this often while playing.
const SAVE_EVERY_S: u32 = 60;
/// The progress file of a "Tune my PC" run, this often.
const PROGRESS_EVERY_S: u32 = 5;
const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;

/// The tuning runs on AMD's and NVIDIA's cards only (design-b5b6b8 §4.1).
const fn known_vendor(vendor: u32) -> bool {
    matches!(vendor, AMD | NVIDIA)
}

static DIR: OnceLock<(PathBuf, bool)> = OnceLock::new();
static GAME: OnceLock<[u8; 32]> = OnceLock::new();
static RUN: Mutex<Option<Run>> = Mutex::new(None);
/// The end marker and its folder, apart from [`RUN`] so the card-lost path takes only this.
/// Lock order: [`RUN`] before this.
static LIVE: Mutex<Option<(PathBuf, live::Marker)>> = Mutex::new(None);
/// B1's default candidates of a program (the integration lane registers them).
static DEFAULTS: OnceLock<fn(u64) -> Vec<VariantId>> = OnceLock::new();
/// B2's dispatch count of a program this run (monotonic), for parking.
static DISPATCHES: OnceLock<fn(u64) -> Option<u64>> = OnceLock::new();

/// The snapshots of `tuning.bin` taken for a save, numbered in the order they were taken.
static SNAPSHOTS: AtomicU64 = AtomicU64::new(0);
/// The snapshot last written. Its lock orders every save (one writer of the part file at a
/// time).
static SAVED: Mutex<u64> = Mutex::new(0);

/// Writes snapshot `at` of `tuning.bin` (flushed to the disk) unless a later one was written
/// already: the minute's save on its own thread and the end's save never interleave on the
/// part file, and an older snapshot never lands over a newer one (review waves 0-2,
/// mod.rs:1342). Ok(false): skipped as older.
fn save_in_order(dir: &Path, at: u64, bytes: &[u8]) -> std::io::Result<bool> {
    let mut last = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    if at <= *last {
        return Ok(false);
    }
    file::write_whole_synced(dir, TUNING, bytes)?;
    *last = at;
    Ok(true)
}

/// The folder of the saved choices, `cache\tuning\` (`apps/cmac` `run.rs`). Nothing is made in
/// it until the tuning is on and writes.
pub fn use_dir(dir: PathBuf) {
    let _ = DIR.set((dir, false));
}

/// The same for a preparation pass (`run/prepare.rs`): read only; it makes the chosen siblings
/// and writes nothing (no file, no end marker).
pub fn use_dir_read_only(dir: PathBuf) {
    let _ = DIR.set((dir, true));
}

/// The game build's BLAKE3 (`run.rs`, beside the cache pack's).
pub fn set_game(hash: [u8; 32]) {
    let _ = GAME.set(hash);
}

/// B1's default candidates of a program, in its order.
pub(crate) fn use_defaults(f: fn(u64) -> Vec<VariantId>) {
    let _ = DEFAULTS.set(f);
}

/// B2's dispatch counter of a program this run.
pub(crate) fn use_dispatches(f: fn(u64) -> Option<u64>) {
    let _ = DISPATCHES.set(f);
}

/// The translator's identity, from outside it (`cmac_shader::sources()`'s code as the keys
/// read it, B's and C1's own code, and the AMD code key): no `Cache:` file is touched for it.
/// The DXIL rule is what really judges a translator change.
///
/// Review waves 0-2, tune/mod.rs:384: the sources' code (`cmac_shader::code_of`, no whole-line
/// comments) instead of their raw text, so a comment edit keeps the saved tuning; and
/// `new_work_code(Tune)` / `new_work_code(ConstLearn)`, so a change to the knobs' own code
/// (`emit/new_work/tune.rs`, not in `sources()`) moves it. (Version 2: the identity changes
/// once, nothing was saved under version 1 outside tests.)
pub(crate) fn translator_identity() -> [u8; 32] {
    use cmac_shader::NewWorkPart;
    identity_of(
        cmac_shader::sources(),
        cmac_shader::new_work_code(NewWorkPart::Tune),
        cmac_shader::new_work_code(NewWorkPart::ConstLearn),
        cmac_shader::emit::amd_code_key().unwrap_or(&[0; 32]),
        cmac_shader::sibling_code(),
    )
}

/// [`translator_identity`] over given inputs.
fn identity_of(sources: &[&str], tune: &[u8; 32], constants: &[u8; 32], amd: &[u8; 32], siblings: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(b"cmac tuning translator 2");
    for s in sources {
        let code = cmac_shader::code_of(s);
        h.update(&(code.len() as u64).to_le_bytes());
        h.update(code.as_bytes());
    }
    h.update(tune);
    h.update(constants);
    h.update(amd);
    h.update(siblings); // (code_of drops sibling lines; a host not AMD's runs them too)
    *h.finalize().as_bytes()
}

/// What a duel decided (B4 calls [`dueled`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DuelOutcome {
    /// `Some(true)` faster, `Some(false)` slower, `None` a tie.
    pub faster: Option<bool>,
    /// The arms' medians a frame, ns, and the variant's spread (MAD), ns.
    pub orig_ns: u32,
    pub var_ns: u32,
    pub mad_ns: u32,
    /// Frames an arm.
    pub frames: u32,
}

/// Why B2 could not use a variant (B5 §4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Its inputs (the ABI) differ from the original's.
    Abi,
    /// The host compile crashed (`pipeline/guard.rs`).
    CompileCrash,
    /// The host compile hung.
    // (Not caught on the siblings' worker in v1: `pipeline::guard`'s hang watch looks at the title's workers only.)
    #[allow(dead_code)]
    CompileHang,
    /// Over the card's memory budget.
    OverBudget,
    /// B3 cannot check the program (its classifier, or the original differs from itself): never tuned.
    NotCheckable,
}

/// A variant's proof from its counts (B3's rule): `Passed` over runs, `CheckedThisRun` in this
/// run alone, else `Checking`. A settled verdict is kept.
pub(crate) fn coverage(state: Verdict, compares: u32, scenes: u16, runs: u8, run_compares: u32, run_scenes: usize) -> Verdict {
    if !matches!(state, Verdict::Untried | Verdict::Checking | Verdict::CheckedThisRun) {
        return state;
    }
    if compares >= PROOF_COMPARES && scenes >= PROOF_SCENES && runs >= PROOF_RUNS {
        Verdict::Passed
    } else if run_compares >= PROOF_COMPARES && run_scenes >= usize::from(PROOF_SCENES) {
        Verdict::CheckedThisRun
    } else {
        Verdict::Checking
    }
}

/// What [`open_in`] found, for the log and the black box.
#[derive(Debug, Default)]
pub(crate) struct Opened {
    pub damage: Option<file::Damage>,
    pub dropped: u32,
    pub carried: carry::Carried,
    pub judged: live::Judged,
    pub aged: usize,
    pub pack: bool,
    /// The marker this run wrote (Play and Session).
    pub marker: Option<live::Marker>,
    /// A write failed at open (the run then only uses what is saved).
    pub write_failed: bool,
    /// The rewrite search's records over a change (§6c, [`search::carry`]).
    pub search: search::SearchCarried,
}

/// One run's tuning state.
#[derive(Debug)]
pub(crate) struct Run {
    dir: PathBuf,
    read_only: bool,
    t: Tuning,
    id: carry::Identity,
    mode: Mode,
    /// This run's number (the header's runs + 1).
    run: u32,
    reached_world: bool,
    dirty: bool,
    seconds: u32,
    since_save: u32,
    best_gpu_ms: f64,
    frames: f64,
    sched: sched::Sched,
    /// Made this run (B2), and asked of B2 at the preparation.
    made: HashSet<(u64, VariantId)>,
    asked: Vec<(u64, VariantId)>,
    /// B2 said it did not make (refused for now) ([`not_made`]).
    unmade: HashSet<(u64, VariantId)>,
    /// "Tune my PC" on AMD: asked and cut off by the fence before the world (not made by then,
    /// or made and published after it), so not usable this run: neither made nor refused, it
    /// stays open ([`Run::fence`], [`Run::late`]; 2026-12-24).
    late: HashSet<(u64, VariantId)>,
    /// What the preparation asked for (event 866's note, 2026-12-24): programs, variants, and the
    /// new candidates among them (neither adopted nor waiting for the confirmation).
    planned: Planned,
    /// Programs the preparation left out, past B2's [`siblings::MOST_PROGRAMS`] (event 866's note).
    past_plan: u32,
    /// Asked and refused by B2's pipelines' budget this run (2026-12-24, review defect 4): taken
    /// out of `asked`, so [`Run::finish`] does not count them not made (event 866's end note).
    capped: u32,
    /// This run's passing compares and scene ids.
    cover: HashMap<(u64, VariantId), (u32, HashSet<u32>)>,
    checks: u32,
    adopted: u32,
    rejected: u32,
    session_open: bool,
    /// B1's default candidates (registered by [`use_defaults`]; none until then).
    defaults: fn(u64) -> Vec<VariantId>,
    /// The rewrite search (§6c) works in this run ([`search::on`], set at [`open`]), what it did,
    /// and the programs it looked at with something done.
    search_on: bool,
    search: search::RunCounts,
    search_programs: HashSet<u64>,
}

fn no_defaults(_: u64) -> Vec<VariantId> {
    Vec::new()
}

/// Whether a B1 default is quiet tuning's (2026-12-24): the three knobs it always had, the
/// declared wave at 32 and 64 lanes and split joins per lane. B1's other defaults (the pass sets,
/// the hoist, the dominating loads) are "Tune my PC"'s only, so nothing outside a session
/// changes; kept in B1's order, so quiet tuning asks the three in their old order.
fn quiet_default(v: &VariantId) -> bool {
    use cmac_shader::emit::{AmdKnobs, DeclaredWave, SplitJoins};
    let knob = |k: AmdKnobs| VariantId { knobs: k.word(), ..VariantId::ORIGINAL };
    [
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() }),
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W64), ..AmdKnobs::default() }),
        knob(AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() }),
    ]
    .contains(v)
}

/// Whether `v` is a part knobs' candidate ([`part_candidates`]): its knob word has the part flag.
fn is_part_candidate(v: &VariantId) -> bool {
    cmac_shader::emit::AmdKnobs::from_word(v.knobs).is_ok_and(|k| !k.parts.is_empty())
}

/// 2026-12-28 (to-do item 11). The part knobs' "Tune my PC" candidates of `program` (B1's
/// defaults' tail, `siblings::default_candidates`; an AMD card's session only: quiet tuning keeps
/// its three and [`Run::candidates`] drops them off AMD; never forced in play): one knob
/// each, so a verdict names its knob. K1 the half forms (both, then each alone), K2 the guard
/// if-regions (`gs+if`, `if`), K3 each overhaul transform alone, K4 the one-exit forms, K6 the
/// uniform reads. Each is refused by the translator where it is the switch's form already, finds
/// nothing to do, or cannot run (no native 16-bit operations, a fallen-back program), so its slot
/// goes to the next. Left out: K5 keep-rolled (its offline RGA gate first, the bits are reserved),
/// the guard's `gs` (the pass set's guard side), the half forms' fused form (not exact), and the
/// known losers ([`KNOWN_PART_LOSERS`]).
pub(crate) fn part_candidates(program: u64) -> Vec<VariantId> {
    use cmac_shader::emit::{
        AmdKnobs, TUNE_OVERHAUL_LOOP_CAPS as LOOP_CAPS, TUNE_OVERHAUL_SCALAR_WRAP as SCALAR_WRAP,
        TUNE_OVERHAUL_SHARED_BOUNDS as SHARED_BOUNDS, TuneExitForm as Exit, TuneGuardForm as Guard, TuneHalfForm as Half,
        TunePartKnobs as P, TuneUniformReads as Uniform,
    };
    let none = P::default();
    let all = [
        P { half: Some(Half::Both), ..none },
        P { half: Some(Half::Alu), ..none },
        P { half: Some(Half::Value), ..none },
        P { guard: Some(Guard::GsIf), ..none },
        P { guard: Some(Guard::If), ..none },
        P { overhaul: SHARED_BOUNDS, ..none },
        P { overhaul: LOOP_CAPS, ..none },
        P { overhaul: SCALAR_WRAP, ..none },
        P { one_exit: Some(Exit::Exit), ..none },
        P { one_exit: Some(Exit::Loop), ..none },
        P { one_exit: Some(Exit::All), ..none },
        P { uniform: Some(Uniform::ScalarReads), ..none },
        P { uniform: Some(Uniform::HelperOwn), ..none },
    ];
    all.into_iter()
        .filter(|p| !KNOWN_PART_LOSERS.contains(&(program, *p)))
        .map(|p| VariantId { knobs: AmdKnobs { parts: p, ..AmdKnobs::default() }.word(), ..VariantId::ORIGINAL })
        .collect()
}

/// The part knobs measured slower on their program (to-do 11's seeds): 17af's loop caps (C11:
/// 0.126 -> 0.148 ms in its heavy windows) and 982f's exit form (+0.027 ms, the cut plan's batch
/// 2). Never offered there.
const KNOWN_PART_LOSERS: [(u64, cmac_shader::emit::TunePartKnobs); 2] = {
    use cmac_shader::emit::{TUNE_OVERHAUL_LOOP_CAPS, TuneExitForm, TunePartKnobs as P};
    [
        (0x17af_15c4_015c_b4b6, P { overhaul: TUNE_OVERHAUL_LOOP_CAPS, ..P::NONE }),
        (0x982f_3ccc_d5c0_4294, P { one_exit: Some(TuneExitForm::Exit), ..P::NONE }),
    ]
};

impl Run {
    fn new(dir: PathBuf, read_only: bool, t: Tuning, id: carry::Identity, mode: Mode) -> Run {
        let run = t.header.runs.saturating_add(1);
        Run {
            dir,
            read_only,
            t,
            id,
            mode,
            run,
            reached_world: false,
            dirty: false,
            seconds: 0,
            since_save: 0,
            best_gpu_ms: 0.0,
            frames: 0.0,
            sched: sched::Sched::default(),
            made: HashSet::new(),
            asked: Vec::new(),
            unmade: HashSet::new(),
            late: HashSet::new(),
            planned: Planned::default(),
            past_plan: 0,
            capped: 0,
            cover: HashMap::new(),
            checks: 0,
            adopted: 0,
            rejected: 0,
            session_open: false,
            defaults: DEFAULTS.get().copied().unwrap_or(no_defaults),
            search_on: false,
            search: search::RunCounts::default(),
            search_programs: HashSet::new(),
        }
    }

    fn nvidia(&self) -> bool {
        self.id.card.vendor == NVIDIA
    }

    fn index(&self, program: u64, variant: VariantId) -> Option<usize> {
        self.t.variants.iter().position(|v| v.program == program && v.variant == variant && !v.dormant())
    }

    fn verdict(&self, program: u64, variant: VariantId) -> Option<Verdict> {
        self.index(program, variant).map(|i| self.t.variants[i].state)
    }

    /// The verdict as the scheduler sees it: a variant that won its duel in the run it was
    /// checked in waits for its second run (no more work in this one).
    fn sched_verdict(&self, program: u64, variant: VariantId) -> Option<Verdict> {
        let i = self.index(program, variant)?;
        let v = &self.t.variants[i];
        Some(if v.state == Verdict::CheckedThisRun && v.flags & file::VARIANT_DUEL_WON != 0 { Verdict::Won } else { v.state })
    }

    /// The hot list, the heaviest first, without the programs never tuned and those the
    /// listing has not named for [`HOT_STALE_RUNS`] runs (review waves 0-2, mod.rs:536).
    fn hot_list(&self) -> Vec<u64> {
        let fresh = |p: &file::ProgramRec| self.run.saturating_sub(p.last_seen_run) < HOT_STALE_RUNS;
        let mut p: Vec<&file::ProgramRec> = self.t.programs.iter().filter(|p| p.flags & file::PROGRAM_NEVER == 0 && fresh(p)).collect();
        p.sort_by(|a, b| b.ms_x1000.cmp(&a.ms_x1000).then(a.program.cmp(&b.program)));
        p.into_iter().take(sched::HOT).map(|p| p.program).collect()
    }

    /// The pack's first, then B1's defaults, then the variants the file already has for it (so
    /// work in progress goes on when B1's list changes), then the rewrite search's still to judge
    /// (§6c; a search variant only while its chain is known and not banned).
    fn candidates(&self, program: u64) -> Vec<VariantId> {
        let mut defaults = (self.defaults)(program);
        if self.mode != Mode::Session {
            defaults.retain(quiet_default);
        }
        if self.id.card.vendor != AMD {
            // (2026-12-28, to-do 11: the part knobs, B1's defaults' tail, are an AMD card's alone)
            defaults.retain(|v| !is_part_candidate(v));
        }
        defaults.extend(
            self.t
                .variants
                .iter()
                .filter(|v| v.program == program && !v.dormant() && search::may_offer(&self.t, program, v.variant))
                .map(|v| v.variant),
        );
        defaults.extend(search::pending(&self.t, program));
        let pack = pack::pack_of_card(self.id.card.vendor, self.id.card.device, self.id.knobs_version);
        pack::order(program, pack, &defaults, &self.t)
    }

    /// The next variant of `program` to work on: made this run, its verdict open.
    fn next_variant(&self, program: u64) -> Option<VariantId> {
        self.candidates(program)
            .into_iter()
            .find(|&v| self.made.contains(&(program, v)) && self.sched_verdict(program, v).is_some_and(sched::open))
    }

    fn won_waiting(&self) -> usize {
        self.t.variants.iter().filter(|v| !v.dormant() && v.state == Verdict::Won).count()
    }

    fn reject(&mut self, i: usize, state: Verdict, detail: u32, reason: u8, offset: u64) {
        let in_use = self.t.variants[i].state == Verdict::Adopted;
        let v = &mut self.t.variants[i];
        v.state = state;
        v.detail = detail;
        v.last_run = self.run;
        let v = *v;
        self.rejected += 1;
        self.dirty = true;
        reject_event(&v, reason, offset, self.nvidia(), in_use);
        tracing::info!(
            program = %format!("{:016x}", v.program),
            variant = %format!("{:016x}", v.variant.pack()),
            "tuning: a variant rejected ({}, detail {detail})",
            ev::reject::NAMES.get(usize::from(reason)).copied().unwrap_or("?")
        );
        live_remove(v.program, v.variant);
    }

    fn compared(&mut self, program: u64, variant: VariantId, same: bool, first_diff: u32, scene: u32) {
        if !self.mode.works() {
            return;
        }
        let Some(i) = self.index(program, variant) else {
            return;
        };
        if self.t.variants[i].state.is_bad() {
            return;
        }
        self.checks += 1;
        if !same {
            self.reject(i, Verdict::BadDifferent, first_diff, ev::reject::DIFFERENT, u64::from(first_diff));
            return;
        }
        let id = self.run << 8 | (scene & 0xff);
        let cover = self.cover.entry((program, variant)).or_default();
        cover.0 += 1;
        let new_scene = cover.1.insert(id);
        let (run_compares, run_scenes) = (cover.0, cover.1.len());
        let run = self.run;
        let v = &mut self.t.variants[i];
        v.compares = v.compares.saturating_add(1);
        if new_scene {
            v.scenes = v.scenes.saturating_add(1);
        }
        if run_compares == 1 {
            v.runs = v.runs.saturating_add(1);
        }
        v.last_run = run;
        let next = coverage(v.state, v.compares, v.scenes, v.runs, run_compares, run_scenes);
        // A duel won in the run it was checked in counts once the proof spans the runs.
        v.state = if next == Verdict::Passed && v.flags & file::VARIANT_DUEL_WON != 0 { Verdict::Won } else { next };
        self.dirty = true;
    }

    fn dueled(&mut self, program: u64, variant: VariantId, d: DuelOutcome) {
        if !self.mode.works() {
            return;
        }
        let Some(i) = self.index(program, variant) else {
            return;
        };
        let v = &mut self.t.variants[i];
        if !v.state.may_duel() || matches!(v.state, Verdict::Won | Verdict::Lost | Verdict::Adopted) {
            return;
        }
        v.orig_ns = d.orig_ns;
        v.var_ns = d.var_ns;
        v.mad_ns = d.mad_ns;
        v.duel_frames = d.frames;
        v.last_run = self.run;
        self.dirty = true;
        match d.faster {
            Some(true) if v.state == Verdict::CheckedThisRun => v.flags |= file::VARIANT_DUEL_WON,
            Some(true) => v.state = Verdict::Won,
            slower => {
                let detail = if slower.is_some() { 1 } else { 2 };
                self.reject(i, Verdict::Lost, detail, ev::reject::SLOWER, ev::NO_OFFSET);
            }
        }
    }

    fn whole_frame(&mut self, kept: &[(u64, VariantId)], dropped: &[(u64, VariantId)]) {
        if self.mode != Mode::Session {
            tracing::debug!("tuning: a whole-frame result outside a Tune my PC run is not used (the owner's Q4)");
            return;
        }
        for &(p, v) in kept {
            if let Some(i) = self.index(p, v)
                && self.t.variants[i].state == Verdict::Won
            {
                let r = &mut self.t.variants[i];
                r.state = Verdict::Adopted;
                r.last_run = self.run;
                let r = *r;
                self.adopted += 1;
                self.dirty = true;
                choice_event(&r, self.nvidia(), true, false);
                live_remove(p, v);
                tracing::info!(
                    program = %format!("{p:016x}"),
                    variant = %format!("{:016x}", v.pack()),
                    "tuning: a variant adopted ({} -> {} ns a frame)",
                    r.orig_ns,
                    r.var_ns
                );
            }
        }
        for &(p, v) in dropped {
            if let Some(i) = self.index(p, v)
                && self.t.variants[i].state == Verdict::Won
            {
                self.reject(i, Verdict::DroppedWholeFrame, 0, ev::reject::FRAME_CHECK, ev::NO_OFFSET);
            }
        }
    }

    fn refused(&mut self, program: u64, variant: VariantId, why: Refusal) {
        if self.mode == Mode::Off || self.read_only {
            return;
        }
        let i = match self.index(program, variant) {
            Some(i) => i,
            None => {
                let mut r = VariantRec::new(program, variant, [0; 16], [0; 16]);
                r.last_run = self.run;
                self.t.variants.push(r);
                self.t.variants.len() - 1
            }
        };
        if self.t.variants[i].state.is_bad() {
            return;
        }
        let (state, detail, reason) = match why {
            Refusal::Abi => (Verdict::BadRefused, carry::REFUSED_ABI, ev::reject::INPUTS_DIFFER),
            Refusal::CompileCrash => (Verdict::BadCrashed, 3, ev::reject::CRASH),
            Refusal::CompileHang => (Verdict::BadCrashed, 4, ev::reject::CRASH),
            Refusal::OverBudget => (Verdict::BadRefused, carry::REFUSED_BUDGET, ev::reject::MEMORY),
            Refusal::NotCheckable => (Verdict::BadRefused, carry::REFUSED_NOT_CHECKABLE, ev::reject::NOT_CHECKABLE),
        };
        self.reject(i, state, detail, reason, ev::NO_OFFSET);
    }

    fn hot(&mut self, list: &[(u64, u32)]) {
        if !self.mode.works() {
            return;
        }
        for &(program, ms_x1000) in list {
            match self.t.programs.iter_mut().find(|p| p.program == program) {
                Some(p) => {
                    p.ms_x1000 = ms_x1000;
                    p.last_seen_run = self.run;
                }
                None => self.t.programs.push(file::ProgramRec { program, ms_x1000, last_seen_run: self.run, chosen: 0xff, ..Default::default() }),
            }
        }
        self.dirty = true;
    }

    /// The variants B2 makes at the preparation: the adopted ones, and in `1` / `session` the next
    /// to try of the hot programs: in `1` one each of the first [`siblings::TUNING_PROGRAMS`]; in
    /// "Tune my PC" up to [`siblings::SESSION_EACH`] each of the first
    /// [`siblings::SESSION_PROGRAMS`], [`siblings::SESSION_SIBLINGS`] in all (2026-12-24, its
    /// sizing). B2's plan holds [`siblings::MOST_PROGRAMS`] programs: a hot program past them gets
    /// no candidates, and `asked` holds only what the plan keeps ([`siblings::plan_of`]), so a
    /// variant the plan leaves out is never counted as asked and not made ([`Run::finish`]).
    fn chosen(&mut self) -> Vec<(u64, VariantId)> {
        if self.mode == Mode::Off {
            return Vec::new();
        }
        let mut out: Vec<(u64, VariantId)> =
            self.t.variants.iter().filter(|v| !v.dormant() && v.state.may_be_chosen()).map(|v| (v.program, v.variant)).collect();
        // ("Tune my PC" confirms the winners waiting from earlier runs: they are made too, wave 3.)
        if self.mode == Mode::Session {
            out.extend(self.t.variants.iter().filter(|v| !v.dormant() && v.state == Verdict::Won).map(|v| (v.program, v.variant)));
        }
        out.dedup();
        let mut past_plan: Vec<u64> = Vec::new();
        if self.mode.works() {
            let (programs, each, mut left) = if self.mode == Mode::Session {
                (siblings::SESSION_PROGRAMS, siblings::SESSION_EACH, siblings::SESSION_SIBLINGS)
            } else {
                (siblings::TUNING_PROGRAMS, 1, siblings::TUNING_PROGRAMS)
            };
            let mut tuning = 0;
            for p in self.hot_list() {
                if tuning == programs || left == 0 {
                    break;
                }
                let have = out.iter().filter(|x| x.0 == p).count();
                let room = siblings::MOST_SIBLINGS.saturating_sub(have).min(each).min(left);
                let next: Vec<(u64, VariantId)> = self
                    .candidates(p)
                    .into_iter()
                    .filter(|&v| !out.contains(&(p, v)) && self.sched_verdict(p, v).is_none_or(sched::open))
                    .take(room)
                    .map(|v| (p, v))
                    .collect();
                // A program the plan has no place for: its candidates would never be made.
                if !next.is_empty() {
                    let plan = siblings::plan_of(&out);
                    if plan.len() >= siblings::MOST_PROGRAMS && !plan.iter().any(|(q, _)| *q == p) {
                        past_plan.push(p);
                        continue;
                    }
                }
                if !next.is_empty() {
                    tuning += 1;
                    left -= next.len();
                    out.extend(next);
                }
            }
        }
        let plan = siblings::plan_of(&out);
        let held = |p: u64, v: VariantId| plan.iter().any(|(q, vs)| *q == p && vs.contains(&v));
        past_plan.extend(out.iter().filter(|&&(p, v)| p != 0 && v != VariantId::ORIGINAL && !held(p, v)).map(|x| x.0));
        past_plan.sort_unstable();
        past_plan.dedup();
        self.past_plan = past_plan.len() as u32;
        if !past_plan.is_empty() {
            tracing::info!(
                "self-tuning: {} programs past the {}-program plan left out this run (not asked): {}",
                past_plan.len(),
                siblings::MOST_PROGRAMS,
                past_plan.iter().map(|p| format!("{p:016x}")).collect::<Vec<_>>().join(" ")
            );
        }
        self.asked = out.iter().copied().filter(|&(p, v)| held(p, v)).collect();
        self.planned = Planned::of(&self.asked, |p, v| self.verdict(p, v).is_some_and(|s| s.may_be_chosen() || s == Verdict::Won));
        out
    }

    /// The seconds' work (module comment); `dispatches` is B2's counter.
    fn tick(&mut self, mut s: sched::Second, fps: f64, dispatches: &dyn Fn(u64) -> Option<u64>) -> Effects {
        let mut e = Effects::default();
        self.seconds += 1;
        self.since_save += 1;
        self.frames += fps.max(0.0);
        let world = s.draws >= sched::WORLD_DRAWS;
        if world && !self.reached_world {
            self.reached_world = true;
            self.t.header.runs = self.run;
            self.dirty = true;
        }
        s.best_gpu_ms = self.best_gpu_ms;
        e.work = sched::may_work(&s);
        if world && s.gpu_ms > 0.0 && (self.best_gpu_ms == 0.0 || s.gpu_ms < self.best_gpu_ms) {
            self.best_gpu_ms = s.gpu_ms;
        }
        if e.work && !self.session_open {
            self.session_open = true;
            e.session_start = true;
        }
        let mut sc = std::mem::take(&mut self.sched);
        let hot = self.hot_list();
        let action = {
            let next = |p: u64| self.next_variant(p);
            let verdict = |p: u64, v: VariantId| self.sched_verdict(p, v);
            sc.step(&sched::View { work: e.work, hot: &hot, next: &next, verdict: &verdict, dispatches })
        };
        match action {
            sched::Action::Stay => {}
            sched::Action::Arm(p, v) => {
                let kind = if self.verdict(p, v).is_some_and(Verdict::may_duel) { Kind::Duel } else { Kind::Check };
                e.arm = Some((p, v, kind));
            }
            sched::Action::Disarm { program, variant, parked } => {
                e.disarm = Some((program, variant));
                if parked {
                    tracing::debug!(program = %format!("{program:016x}"), "tuning: parked (no dispatch for {} s)", sched::PARK_S);
                }
            }
        }
        if action == sched::Action::Stay {
            self.search_second(&mut sc, e.work, &hot);
        }
        if self.mode == Mode::Session && self.seconds.is_multiple_of(PROGRESS_EVERY_S) {
            e.progress = Some(self.progress_text(&sc, &hot, dispatches));
        }
        self.sched = sc;
        if self.dirty && self.since_save >= SAVE_EVERY_S && !self.read_only {
            e.save = Some(file::encode(&self.t));
            self.dirty = false;
            self.since_save = 0;
        }
        e
    }

    /// Whether `program`'s fixed menu has settled (the rewrite search's start, §6c): every
    /// candidate that is not the search's has its verdict in.
    fn menu_settled(&self, program: u64) -> bool {
        self.candidates(program).iter().filter(|v| v.spare == 0).all(|&v| self.sched_verdict(program, v).is_some_and(|s| !sched::open(s)))
    }

    /// B's best variant of `program` for a new search to start from (`spare` 0; one B2 can make
    /// a chain over: no folder, no constants): the adopted one, else the fastest won, else the
    /// original.
    fn search_base(&self, program: u64) -> VariantId {
        let ratio = |v: &VariantRec| if v.orig_ns == 0 { u64::MAX } else { u64::from(v.var_ns) * 1000 / u64::from(v.orig_ns) };
        let usable = |v: &&VariantRec| v.program == program && !v.dormant() && v.variant.spare == 0 && v.variant.replacement == 0 && v.variant.constants == 0;
        let of = |state: Verdict| self.t.variants.iter().filter(usable).filter(|v| v.state == state).min_by_key(|v| (ratio(v), v.variant.pack())).map(|v| v.variant);
        of(Verdict::Adopted).or_else(|| of(Verdict::Won)).unwrap_or(VariantId::ORIGINAL)
    }

    /// The rewrite search's second (§6c), after the scheduler stayed: the next settled hot
    /// program ([`sched::Sched::search_step`]) has its open chains settled ([`search::settle`],
    /// a line for each ban) and, once its estimates are in ([`search::Rules::ready`]), its next
    /// round planned ([`search::plan`]); the candidates are made at the next preparation.
    fn search_second(&mut self, sc: &mut sched::Sched, work: bool, hot: &[u64]) {
        if let Some(rules) = search::rules() {
            self.search_with(rules, sc, work, hot);
        }
    }

    /// [`Run::search_second`] with the rule set `rules`.
    fn search_with(&mut self, rules: &dyn search::Rules, sc: &mut sched::Sched, work: bool, hot: &[u64]) {
        let program = {
            let settled = |p: u64| self.menu_settled(p);
            sc.search_step(work, self.search_on, hot, &settled)
        };
        let Some(program) = program else {
            return;
        };
        let s = search::settle(&mut self.t, program, &mut self.search);
        for &(chain, verdict) in &s.banned {
            crate::blackbox::tune::search_ban(program, chain, verdict);
        }
        let mut did = !s.banned.is_empty() || s.closed;
        let base = self.search_base(program);
        if let Some((over, chains)) = search::next_round(&self.t, rules, program, base) {
            if !rules.ready(program, over, &chains) {
                if did {
                    self.search_programs.insert(program);
                    self.search.programs = self.search_programs.len() as u32;
                    self.dirty = true;
                }
                return;
            }
            match search::plan(&mut self.t, rules, program, base, self.run, &mut self.search) {
                search::Planned::Round(vs) => {
                    did = true;
                    let words: Vec<String> = vs.iter().filter_map(|&v| search::chain_of(&self.t, program, v)).map(search::Chain::words).collect();
                    let from = search::best(&self.t, program).map_or("the base".to_owned(), |v| format!("{:016x}", v.pack()));
                    tracing::info!(program = %format!("{program:016x}"), "rewrite search: round planned over {:016x} from {from}: chains {}", base.pack(), words.join(" "));
                }
                search::Planned::Done | search::Planned::NoCost => did = true,
                search::Planned::Waiting | search::Planned::Full => {}
            }
        }
        if did {
            self.search_programs.insert(program);
            self.search.programs = self.search_programs.len() as u32;
            self.dirty = true;
        }
    }

    /// The rewrite search's line (§6c, `blackbox::tune::search_line`): on or off and why, this
    /// run's counts and the suspect rules.
    fn search_line(&self) {
        let why = if self.search_on {
            "CMAC_TUNE"
        } else if crate::new_work::tune_search_off() {
            "CMAC_TUNE=nosearch"
        } else if search::rules().is_none() {
            // (`open` registers the rules on an AMD card with the tuning's part on; the learned
            // constants alone bring the machinery in without it.)
            if self.id.card.vendor == AMD { "no rule set: the tuning's part off" } else { "no rule set: not an AMD card" }
        } else {
            self.mode.words()
        };
        crate::blackbox::tune::search_line(self.search_on, why, &self.search, &search::suspect_rules(&self.t));
    }

    /// The progress file's text (module comment).
    fn progress_text(&self, sc: &sched::Sched, hot: &[u64], dispatches: &dyn Fn(u64) -> Option<u64>) -> String {
        let next = |p: u64| self.next_variant(p);
        let verdict = |p: u64, v: VariantId| self.sched_verdict(p, v);
        let view = sched::View { work: false, hot, next: &next, verdict: &verdict, dispatches };
        let state = if hot.is_empty() {
            "listing"
        } else if sc.idle(&view) {
            if self.won_waiting() > 0 { "confirming" } else { "done" }
        } else {
            "tuning"
        };
        let settled = hot.iter().filter(|&&p| self.candidates(p).iter().all(|&v| self.sched_verdict(p, v).is_some_and(|s| !sched::open(s)))).count();
        let mut text = format!("state={state}\nprograms={}\nsettled={settled}\nscene={}\n", hot.len(), crate::sessionwatch::scene());
        if let Some((p, v)) = sc.armed()
            && let Some(i) = self.index(p, v)
        {
            let r = &self.t.variants[i];
            if r.state.may_duel() {
                text.push_str(&format!("dueling={p:016x} {:016x}\n", v.pack()));
            } else {
                text.push_str(&format!(
                    "checking={p:016x} {:016x} {}/{PROOF_COMPARES} scenes={}/{PROOF_SCENES} runs={}/{PROOF_RUNS}\n",
                    v.pack(),
                    r.compares,
                    r.scenes,
                    r.runs
                ));
            }
        }
        text
    }

    /// B2's pipelines' budget refused `(p, v)` before it was made (review defect 4): not the
    /// variant's fault, so it is no longer asked (never counted not made, open for a later run).
    /// Counted once a run.
    fn capped(&mut self, p: u64, v: VariantId) {
        if self.made.contains(&(p, v)) {
            return;
        }
        let before = self.asked.len();
        self.asked.retain(|&a| a != (p, v));
        if self.asked.len() < before {
            self.capped = self.capped.saturating_add(1);
        }
    }

    /// Only "Tune my PC" on AMD keeps a late variant open (nothing else changes).
    fn keeps_late(&self) -> bool {
        self.mode == Mode::Session && self.id.card.vendor == AMD
    }

    /// At the fence before the world (B2's [`siblings::close_preparation`]): `unready` are the
    /// plan's variants with no sibling published by then. One B2 said nothing of yet (still
    /// queued, in hand, or its stock pipeline not published) is late, not "not made".
    fn fence(&mut self, unready: &[(u64, VariantId)]) {
        if !self.keeps_late() {
            return;
        }
        for &(p, v) in unready {
            if !self.made.contains(&(p, v)) && !self.unmade.contains(&(p, v)) && !self.verdict(p, v).is_some_and(|s| s.is_bad()) {
                self.late.insert((p, v));
            }
        }
    }

    /// B2: a variant made but published after the fence, not usable this run: late.
    fn late(&mut self, program: u64, variant: VariantId) {
        if self.keeps_late() {
            self.made.remove(&(program, variant));
            self.late.insert((program, variant));
        }
    }

    /// The run's end: the variants asked and not made, the session's record. Gives the file's
    /// bytes when there is something to write.
    fn finish(&mut self) -> Option<Vec<u8>> {
        if self.read_only || self.mode == Mode::Off {
            return None;
        }
        if self.capped > 0 {
            tracing::info!("self-tuning: {} variants capped by the pipelines' budget, left open for a later run", self.capped);
        }
        let asked = std::mem::take(&mut self.asked);
        // Only a run that reached the world had the time to make what it asked for.
        let asked = if self.reached_world { asked } else { Vec::new() };
        let mut late = 0u32;
        for (p, v) in asked {
            if self.made.contains(&(p, v)) {
                continue;
            }
            // Cut off by the fence: neither made nor refused, asked again next run.
            if self.late.contains(&(p, v)) {
                late += 1;
                continue;
            }
            // A variant never made has no record yet: a placeholder (no code) counts its runs, so
            // a candidate that is never made gives way to the next (review waves 0-2, mod.rs:834).
            let i = self.index(p, v).unwrap_or_else(|| {
                let mut r = VariantRec::new(p, v, [0; 16], [0; 16]);
                r.last_run = self.run;
                self.t.variants.push(r);
                self.t.variants.len() - 1
            });
            let r = &mut self.t.variants[i];
            r.not_made = r.not_made.saturating_add(1);
            if r.not_made >= 2 && !r.state.is_bad() {
                self.reject(i, Verdict::BadRefused, carry::REFUSED_NOT_MADE, ev::reject::TRANSLATION, ev::NO_OFFSET);
            }
            self.dirty = true;
        }
        if late > 0 {
            tracing::info!("self-tuning: {late} variants asked were late at the fence: neither made nor refused, they stay open");
        }
        if self.mode.works() && self.reached_world {
            self.t.sessions.push(file::SessionRec {
                run: self.run,
                mode: self.mode as u8,
                seconds: self.seconds,
                checks: self.checks,
                adopted: self.adopted.min(255) as u8,
                rejected: self.rejected.min(255) as u8,
                end: End::header_code(Some(End::Clean)),
            });
            let keep = self.t.sessions.len().saturating_sub(file::SESSIONS_KEPT);
            self.t.sessions.drain(..keep);
            self.dirty = true;
        }
        if self.session_open {
            session_event(self, true, if self.sched.armed().is_none() { 1 } else { 4 });
        }
        self.dirty.then(|| {
            self.dirty = false;
            file::encode(&self.t)
        })
    }
}

/// What a second's tick asks the caller to do once the run's lock is let go.
#[derive(Debug, Default)]
struct Effects {
    work: bool,
    session_start: bool,
    arm: Option<(u64, VariantId, Kind)>,
    disarm: Option<(u64, VariantId)>,
    save: Option<Vec<u8>>,
    progress: Option<String>,
}

/// Reads `dir`'s file for this run and fixes the mode (file work only, no global state): the
/// file read (a damaged one kept aside as `tuning.bad.bin`), carried, the last end judged, the
/// dormant aged, the file written back when that changed it, the end marker written (`Live`
/// for `1` and `session`; removed once judged when this run does not tune).
pub(crate) fn open_in(dir: &Path, read_only: bool, id: carry::Identity, tune_on: bool, const_on: bool, word: u8) -> (Run, Opened) {
    let mut o = Opened::default();
    let path = dir.join(TUNING);
    let mut t = match std::fs::read(&path) {
        Ok(b) => match file::decode(&b) {
            Ok(d) => {
                o.dropped = d.dropped;
                d.tuning
            }
            Err(file::Damage::Newer) => {
                // A newer build's file: left as it is (no marker judged or written, nothing
                // saved), and the tuning off for this run (review waves 0-2, mod.rs:895).
                o.damage = Some(file::Damage::Newer);
                return (Run::new(dir.to_owned(), true, Tuning::default(), id, Mode::Off), o);
            }
            Err(damage) => {
                o.damage = Some(damage);
                if !read_only {
                    let _ = std::fs::remove_file(dir.join(BAD));
                    let _ = std::fs::rename(&path, dir.join(BAD));
                }
                Tuning::default()
            }
        },
        Err(_) => Tuning::default(),
    };
    // A game build not told (a pass that does not hash the game) is the file's: unknown is no
    // change.
    let id = if id.game == [0; 32] { carry::Identity { game: t.header.game, ..id } } else { id };
    o.carried = carry::carry(&mut t, &id);
    // The rewrite search's chains over the same change (§6c): a new rule set drops them all.
    o.search = search::carry(&mut t, &o.carried, search::rules().map(|r| r.version()));
    let marker = if read_only { None } else { live::read(dir) };
    // A marker whose judgement was saved and whose removal then failed is not judged twice
    // (review waves 0-2, mod.rs:928).
    match &marker {
        Some(m) if m.stamp() != 0 && m.stamp() == t.header.judged => {}
        _ => o.judged = live::judge(&mut t, marker.as_ref()),
    }
    if let Some(m) = &marker {
        t.header.judged = m.stamp();
    }
    let run = t.header.runs.saturating_add(1);
    o.aged = carry::age(&mut t, run);
    o.pack = !pack::pack_of_card(id.card.vendor, id.card.device, id.knobs_version).is_empty();
    if o.pack {
        t.header.flags |= file::FLAG_FROM_PACK;
    }
    let off = t.header.flags & file::FLAG_OFF_AFTER_BAD_ENDS != 0;
    let mode = mode_for(tune_on, const_on, word, off, read_only);
    let changed = o.damage.is_some()
        || o.dropped > 0
        || o.carried.changed()
        || o.search.changed()
        || marker.is_some()
        || o.aged > 0
        || o.pack;
    let mut r = Run::new(dir.to_owned(), read_only, t, id, mode);
    if !read_only {
        if changed && file::write_whole_synced(dir, TUNING, &file::encode(&r.t)).is_err() {
            o.write_failed = true;
        }
        // With the judgement not saved the old marker stays, to be judged at the next start
        // against the file it was not applied to (review waves 0-2, mod.rs:928).
        if o.write_failed {
            tracing::debug!("tuning: the judgement was not saved; the end marker stays");
        } else if mode.works() {
            let m = live::Marker { state: End::Live, run, pid: std::process::id(), started: unix_now(), entries: unconfirmed_entries(&r) };
            match live::write(dir, &m) {
                Ok(()) => o.marker = Some(m),
                Err(_) => {
                    o.write_failed = true;
                    // Judged and saved (its stamp is in the file): never judged again.
                    let _ = std::fs::remove_file(dir.join(live::NAME));
                }
            }
        } else if marker.is_some() {
            // Judged once: never judged again.
            let _ = std::fs::remove_file(dir.join(live::NAME));
        }
        if o.write_failed && mode.works() {
            // No end marker, no tuning: only what is saved.
            r.mode = Mode::Saved;
        }
    }
    (r, o)
}

/// Confirmation arms a "Tune my PC" run's marker names at most (two places stay for the
/// scheduler's arm and a variant being made).
pub(crate) const CONFIRM_LISTED: usize = live::MOST - 2;

/// The end marker's entries at a run's start (design-b5b6b8 §4.2): in a "Tune my PC" run the
/// `Won` variants its whole-frame confirmation may run, the heaviest programs' first. Quiet play
/// never runs a `Won` variant (the owner's Q4), so it lists none: a crash there is not theirs.
fn unconfirmed_entries(r: &Run) -> Vec<(Kind, u64, VariantId)> {
    if r.mode != Mode::Session {
        return Vec::new();
    }
    let hot = r.hot_list();
    let rank = |p: u64| hot.iter().position(|&h| h == p).unwrap_or(usize::MAX);
    let mut won: Vec<&VariantRec> = r.t.variants.iter().filter(|v| !v.dormant() && v.state == Verdict::Won).collect();
    won.sort_by_key(|v| (rank(v.program), v.program, v.variant.pack()));
    won.into_iter().take(CONFIRM_LISTED).map(|v| (Kind::Unconfirmed, v.program, v.variant)).collect()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// At the host device, after the learning parts are resolved and before B2 queues siblings (the
/// integration lane's call, `host.rs` after the AMD block): the run's tuning opens. With the
/// tuning off nothing is read, written or started.
pub(crate) fn open(card: Card) {
    use crate::new_work::{Part, Why};
    let tune_on = crate::new_work::on(Part::Tune);
    let const_on = crate::new_work::on(Part::ConstLearn);
    let word = (crate::new_work::shader_opt_bits() >> 54 & 3) as u8;
    let game = GAME.get().copied().unwrap_or([0; 32]);
    let id = carry::Identity { card, game, translator: if tune_on || const_on { translator_identity() } else { [0; 32] }, knobs_version: KNOBS_VERSION };
    let why = if known_vendor(card.vendor) { crate::new_work::why(Part::Tune).words() } else { "not an AMD or NVIDIA card" };
    // 2026-12-28 (to-do item 10): whether play uses the saved winners by the AMD default.
    if card.vendor == AMD && bb::running() {
        let said = if crate::new_work::tune_saved_default() { "on (AMD default: CMAC_TUNE=saved)" } else { "off" };
        bb::set_meta("amd.tune_saved", said);
    }
    // The rewrite search's rule set (§6c): the translator's rules take effect on an AMD host only.
    if card.vendor == AMD && tune_on {
        search::use_rules(&search::SHADER_RULES);
        // (2026-12-28, to-do 11: event 875 for each tuned translation, the part knobs' lanes in
        // its text; an AMD card with the tuning on alone)
        cmac_shader::emit::set_tune_note(crate::blackbox::tune::tune_translate_note);
    }
    let mut opened = open_with(DIR.get().cloned(), id, tune_on, const_on, word);
    if let Some(r) = opened.as_mut() {
        r.search_on = r.mode.works() && search::on(r.mode);
        if r.mode.works() && !r.search_on {
            r.search_line();
        }
    }
    // Event 860's mode bits say the mode the tuning runs in (review waves 0-2, mod.rs:934).
    crate::new_work::lower_tune_mode(opened.as_ref().map_or(Mode::Off, |r| r.mode) as u8);
    let Some(r) = opened else {
        tracing::info!(card = %format!("{:04x}", card.vendor), "self-tuning shaders (CMAC_TUNE): off ({why}); nothing read or written");
        if bb::running() {
            bb::set_meta("shader.tune", &format!("off ({why})"));
            let e = ev::TuningSession { mode: 0, nvidia: card.vendor == NVIDIA, ..Default::default() };
            let (aux, p) = e.event();
            bb::event_raw(ev::TuningSession::KIND as u16, aux, bb::StrId::NONE, p, None);
        }
        return;
    };
    if r.mode == Mode::Off && tune_on && r.t.header.flags & file::FLAG_OFF_AFTER_BAD_ENDS != 0 {
        crate::new_work::turn_off(Part::Tune, Why::OffAfterCrashes);
    }
    let v = &r.t.variants;
    let count = |f: &dyn Fn(&VariantRec) -> bool| v.iter().filter(|x| !x.dormant() && f(x)).count();
    let line = format!(
        "{} ({why}); run {}, {} programs, {} adopted, {} won and waiting for Tune my PC, {} rejected, {} bad ends in a row{}",
        r.mode.words(),
        r.run,
        r.t.programs.len(),
        count(&|x| x.state == Verdict::Adopted),
        count(&|x| x.state == Verdict::Won),
        count(&|x| x.state.is_bad() || x.state == Verdict::Lost),
        r.t.header.bad_ends,
        if r.t.header.flags & file::FLAG_OFF_AFTER_BAD_ENDS != 0 { "; off after two bad ends (a reset, a new driver or engine build tries again)" } else { "" }
    );
    let line = if r.mode == Mode::Play { line + "; quiet tuning asks B1's three old knobs only" } else { line };
    tracing::info!("self-tuning shaders (CMAC_TUNE): {line}");
    if bb::running() {
        bb::set_meta("shader.tune", &line);
    }
    *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(StatusCounts::of(&r.t));
    *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
}

/// The tuning's lines of the launcher's status file `<cache>\learning.txt` (plan §7, design-a5):
/// counts only, and `tuning_key`, a hash of the adopted choices (empty when none, so an untouched
/// PC's preparation mark keeps its name). Set at [`open`] and again at [`end_clean`], which runs
/// before the library writes the file; nothing while the tuning is off.
static STATUS: Mutex<Option<StatusCounts>> = Mutex::new(None);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StatusCounts {
    /// Programs on the hot list with no variant left in work.
    done: u32,
    /// Programs on the hot list.
    hot: u32,
    /// Variants adopted (used from the first frame).
    chosen: u32,
    /// Variants bad or slower.
    rejected: u32,
    /// The adopted choices' hash, 8 hex digits; empty when nothing is adopted.
    key: String,
}

impl StatusCounts {
    fn of(t: &Tuning) -> StatusCounts {
        let live = || t.variants.iter().filter(|v| !v.dormant());
        let mut adopted: Vec<(u64, VariantId)> = live().filter(|v| v.state == Verdict::Adopted).map(|v| (v.program, v.variant)).collect();
        adopted.sort_unstable_by_key(|&(p, v)| (p, v.pack()));
        let key = if adopted.is_empty() {
            String::new()
        } else {
            let mut h = blake3::Hasher::new();
            for (p, v) in &adopted {
                h.update(&p.to_le_bytes());
                h.update(&v.pack().to_le_bytes());
            }
            h.finalize().to_hex()[..8].to_owned()
        };
        let in_work = |p: u64| live().any(|v| v.program == p && sched::open(v.state));
        StatusCounts {
            done: t.programs.iter().filter(|p| !in_work(p.program)).count() as u32,
            hot: t.programs.len() as u32,
            chosen: adopted.len() as u32,
            rejected: live().filter(|v| v.state.is_bad() || v.state == Verdict::Lost).count() as u32,
            key,
        }
    }

    fn lines(&self, lines: &mut Vec<(&'static str, String)>) {
        lines.push(("tune_done", self.done.to_string()));
        lines.push(("tune_hot", self.hot.to_string()));
        lines.push(("tune_chosen", self.chosen.to_string()));
        lines.push(("tune_rejected", self.rejected.to_string()));
        if !self.key.is_empty() {
            lines.push(("tuning_key", self.key.clone()));
        }
    }
}

/// The hook `cmac-hle`'s library calls when it writes `<cache>\learning.txt`
/// (`dstorage::add_learning_status`): the tuning's counts, nothing while it is off.
pub fn learning_status(lines: &mut Vec<(&'static str, String)>) {
    if let Some(s) = STATUS.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
        s.lines(lines);
    }
}

/// [`open`] over a given folder and parts: `None` when the tuning is off (nothing touched) or
/// no folder was given. Sets the run's state and records events 869 and 863.
fn open_with(dir: Option<(PathBuf, bool)>, id: carry::Identity, tune_on: bool, const_on: bool, word: u8) -> Option<Run> {
    MODE.store(Mode::Off as u8, Relaxed);
    ARMED.store(0, Relaxed);
    ACTIVE.store(0, Relaxed);
    // Another card maker than AMD or NVIDIA: off, nothing read (design-b5b6b8 §4.1
    // `Off(OtherVendor)`; review waves 0-2, mod.rs:955).
    if !(tune_on || const_on) || !known_vendor(id.card.vendor) {
        return None;
    }
    let Some((dir, read_only)) = dir else {
        tracing::warn!("self-tuning shaders: on, but no cache folder was given; off for this run");
        return None;
    };
    let (r, o) = open_in(&dir, read_only, id, tune_on, const_on, word);
    if o.search.changed() {
        crate::blackbox::tune::search_carried(&o.search);
    }
    match o.damage {
        Some(file::Damage::Newer) => tracing::warn!("self-tuning shaders: tuning.bin is a newer build's; left as it is, off for this run"),
        Some(d) => tracing::warn!("self-tuning shaders: tuning.bin {}; kept aside as {BAD}, started empty", d.words()),
        None => {}
    }
    if o.write_failed {
        tracing::warn!("self-tuning shaders: {} could not be written; only saved choices are used this run", dir.display());
    }
    // 2026-12-28 (to-do item 8): which end the last run's note says, AMD only (a scene-tool flight
    // the launcher marked reads "ended by the scene tool", event 869's last end 3).
    if r.id.card.vendor == AMD {
        tracing::info!(
            "self-tuning shaders: the last run's end: {} (bad ends in a row: {})",
            o.judged.last.map_or("no note (a first run, or after a reset)", End::words),
            r.t.header.bad_ends
        );
    }
    safety_events(&r, &o);
    *LIVE.lock().unwrap_or_else(PoisonError::into_inner) = o.marker.clone().map(|m| (dir.clone(), m));
    MODE.store(r.mode as u8, Relaxed);
    Some(r)
}

/// Event 869's 2-bit last end: 0 no note, 1 clean, 2 unclean or the card lost, 3 ended by the
/// scene tool (2026-12-28, to-do item 8: only the launcher's AMD flights write that end, so no
/// other card ever records 3).
const fn last_end_field(last: Option<End>) -> u8 {
    match last {
        None => 0,
        Some(End::Clean) => 1,
        Some(End::Live | End::CardLost) => 2,
        Some(End::EndedByTool) => 3,
    }
}

/// Event 869 for what the start found, and 863 for each variant the last end condemned.
fn safety_events(r: &Run, o: &Opened) {
    if !bb::running() {
        return;
    }
    let last_end = last_end_field(o.judged.last);
    let base = ev::TuningSafety {
        last_end,
        unclean_in_row: r.t.header.bad_ends.min(15),
        nvidia: r.nvidia(),
        identity: r.id.hash64(),
        ..Default::default()
    };
    let send = |e: ev::TuningSafety, note: Option<&str>| {
        let (aux, p) = e.event();
        bb::event_raw(ev::TuningSafety::KIND as u16, aux, bb::StrId::NONE, p, note);
    };
    let mut any = false;
    if let Some(d) = o.damage {
        send(ev::TuningSafety { what: if d == file::Damage::Newer { 10 } else { 4 }, ..base }, Some(d.words()));
        any = true;
    }
    if o.write_failed {
        send(ev::TuningSafety { what: 9, ..base }, None);
        any = true;
    }
    if o.dropped > 0 {
        send(ev::TuningSafety { what: 8, choices_dropped: u64::from(o.dropped), ..base }, None);
        any = true;
    }
    if o.carried.changed() {
        let c = &o.carried;
        let note = format!("card {}, driver {}, game {}, engine {}", c.new_card, c.new_driver, c.new_game, c.new_engine);
        send(
            ev::TuningSafety {
                what: 3,
                choices_kept: u64::from(c.choices_kept),
                choices_dropped: u64::from(c.choices_dropped),
                bad_kept: u64::from(c.bad_kept),
                bad_dropped: u64::from(c.bad_dropped),
                ..base
            },
            Some(&note),
        );
        any = true;
    }
    for &(program, variant) in &o.judged.condemned {
        send(ev::TuningSafety { what: 1, program, ..base }, Some(&format!("{program:016x}:{:016x}", variant.pack())));
        if let Some(i) = r.index(program, variant) {
            reject_event(&r.t.variants[i], ev::reject::CRASH, ev::NO_OFFSET, r.nvidia(), false);
        }
        any = true;
    }
    if o.judged.turned_off {
        let live: Vec<String> = o.judged.condemned.iter().chain(&o.judged.suspects).map(|(p, v)| format!("{p:016x}:{:016x}", v.pack())).collect();
        send(ev::TuningSafety { what: 2, ..base }, Some(&live.join(", ")));
        any = true;
    }
    if o.pack {
        send(ev::TuningSafety { what: 6, ..base }, None);
        any = true;
    }
    if !any {
        send(ev::TuningSafety { what: 7, ..base }, None);
    }
}

fn knob_of(v: VariantId) -> (u8, u8) {
    match (v.knobs, v.replacement, v.constants) {
        (0, r, 0) if r != 0 => (ev::knob::REPLACEMENT, r.min(15)),
        (0, 0, c) if c != 0 => (ev::knob::CONST_LEARN, 0),
        _ => (ev::knob::SEVERAL, 0),
    }
}

fn program_text(program: u64) -> bb::StrId {
    bb::intern(&format!("{program:016x}"))
}

/// Event 862 `tuning_choice`.
fn choice_event(r: &VariantRec, nvidia: bool, frame_checked: bool, loaded: bool) {
    if !bb::running() {
        return;
    }
    let (knob, value) = knob_of(r.variant);
    let e = ev::TuningChoice {
        knob,
        value,
        from_pack: r.flags & file::VARIANT_FROM_PACK != 0,
        loaded,
        frame_checked,
        nvidia,
        program: r.program,
        original_us_x10: u64::from(r.orig_ns) / 100,
        chosen_us_x10: u64::from(r.var_ns) / 100,
        compares: u64::from(r.compares),
        scenes: u64::from(r.scenes),
        runs: u64::from(r.runs),
        duel_frames: u64::from(r.duel_frames),
        mad_us_x10: u64::from(r.mad_ns) / 100,
        margin_x10: if r.mad_ns == 0 { 0 } else { u64::from(r.orig_ns.saturating_sub(r.var_ns)) * 10 / u64::from(r.mad_ns) },
    };
    let (aux, p) = e.event();
    bb::event_raw(ev::TuningChoice::KIND as u16, aux, program_text(r.program), p, Some(&format!("variant {:016x}", r.variant.pack())));
}

/// Event 863 `tuning_reject`.
fn reject_event(r: &VariantRec, reason: u8, offset: u64, nvidia: bool, in_use: bool) {
    if !bb::running() {
        return;
    }
    let (knob, value) = knob_of(r.variant);
    let e = ev::TuningReject {
        knob,
        value,
        reason,
        in_use,
        nvidia,
        program: r.program,
        offset,
        output: 0,
        compares_before: u64::from(r.compares),
        original_us_x10: u64::from(r.orig_ns) / 100,
        variant_us_x10: u64::from(r.var_ns) / 100,
    };
    let (aux, p) = e.event();
    let note = format!("variant {:016x}, state {:?}, detail {}", r.variant.pack(), r.state, r.detail);
    bb::event_raw(ev::TuningReject::KIND as u16, aux, program_text(r.program), p, Some(&note));
}

/// What one preparation asked B2 for (event 866's note).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Planned {
    programs: u32,
    variants: u32,
    /// Variants neither adopted nor waiting for the confirmation: the new candidates.
    candidates: u32,
    /// Programs with a new candidate (under test this run).
    tuning: u32,
}

impl Planned {
    /// Of `chosen`'s list; `kept`: a variant adopted or won already.
    fn of(chosen: &[(u64, VariantId)], kept: impl Fn(u64, VariantId) -> bool) -> Planned {
        let mut programs: Vec<u64> = chosen.iter().map(|c| c.0).collect();
        programs.sort_unstable();
        programs.dedup();
        let new: Vec<&(u64, VariantId)> = chosen.iter().filter(|&&(p, v)| !kept(p, v)).collect();
        let mut tuning: Vec<u64> = new.iter().map(|c| c.0).collect();
        tuning.sort_unstable();
        tuning.dedup();
        Planned { programs: programs.len() as u32, variants: chosen.len() as u32, candidates: new.len() as u32, tuning: tuning.len() as u32 }
    }

    fn words(&self) -> String {
        format!(
            "planned {} variants of {} programs, {} new candidates of {} programs under test",
            self.variants, self.programs, self.candidates, self.tuning
        )
    }
}

/// Event 866 `tuning_session`, at a session's start and end. Its note says what the
/// preparation planned ([`Planned`]; the payload's lanes are full).
fn session_event(r: &Run, end: bool, ended_why: u8) {
    if !bb::running() {
        return;
    }
    let v = &r.t.variants;
    let e = ev::TuningSession {
        kind: if r.mode == Mode::Session { 2 } else { 1 },
        end,
        ended_why: if end { ended_why } else { 0 },
        mode: r.mode as u8,
        nvidia: r.nvidia(),
        hot: r.hot_list().len() as u64,
        chosen: v.iter().filter(|x| !x.dormant() && x.state == Verdict::Adopted).count() as u64,
        rejected: u64::from(r.rejected),
        waiting: r.won_waiting() as u64,
        now: r.sched.armed().map_or(0, |a| a.0),
        checks: u64::from(r.checks),
        check_ms: 0,
        frames: r.frames as u64,
    };
    let (aux, p) = e.event();
    let mut note = r.planned.words();
    if r.past_plan > 0 {
        note.push_str(&format!(", {} programs past the {}-program plan left out", r.past_plan, siblings::MOST_PROGRAMS));
    }
    if end && r.capped > 0 {
        note.push_str(&format!(", {} capped by the pipelines' budget (left open)", r.capped));
    }
    if end && !r.late.is_empty() {
        note.push_str(&format!(", {} late at the fence (kept open)", r.late.len()));
    }
    bb::event_raw(ev::TuningSession::KIND as u16, aux, bb::StrId::NONE, p, Some(&note));
}

/// Adds an entry to the end marker and writes it before returning (the variant is used only
/// after). False when there is no marker (no tuning at work) or the write failed.
///
/// No entry is ever dropped to make room (a variant still being made may crash): a full marker
/// says no. Variants being made leave one place free, so the scheduler's arm always fits
/// (review waves 0-2, mod.rs:1175).
fn live_add(kind: Kind, program: u64, variant: VariantId) -> bool {
    let mut g = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((dir, m)) = g.as_mut() else {
        return false;
    };
    live_push(m, kind, program, variant) && live::write(dir, m).is_ok()
}

/// [`live_add`]'s room rule, pure: false (nothing changed) when the marker has no place for it.
fn live_push(m: &mut live::Marker, kind: Kind, program: u64, variant: VariantId) -> bool {
    if m.entries.contains(&(kind, program, variant)) {
        return true;
    }
    let room = if kind == Kind::Making { live::MOST - 1 } else { live::MOST };
    if m.entries.len() >= room {
        return false;
    }
    m.entries.push((kind, program, variant));
    true
}

/// The `Won` variants a "Tune my PC" run's whole-frame confirmation may run (B4's
/// `confirm_start` set): those the end marker named at [`open`], at most [`CONFIRM_LISTED`].
/// The rest wait for the next session.
pub(crate) fn confirmable() -> Vec<(u64, VariantId)> {
    let g = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    g.as_ref().map_or_else(Vec::new, |(_, m)| m.entries.iter().filter(|e| e.0 == Kind::Unconfirmed).map(|e| (e.1, e.2)).collect())
}

/// Whether the end marker names `(program, variant)` as a confirmation arm.
fn listed_unconfirmed(program: u64, variant: VariantId) -> bool {
    let g = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    g.as_ref().is_some_and(|(_, m)| m.entries.contains(&(Kind::Unconfirmed, program, variant)))
}

/// Removes every entry of `(program, variant)` from the end marker.
fn live_remove(program: u64, variant: VariantId) {
    let mut g = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((dir, m)) = g.as_mut() else {
        return;
    };
    let before = m.entries.len();
    m.entries.retain(|e| (e.1, e.2) != (program, variant));
    if m.entries.len() != before {
        let _ = live::write(dir, m);
    }
}

fn with_run<R>(f: impl FnOnce(&mut Run) -> R) -> Option<R> {
    RUN.lock().unwrap_or_else(PoisonError::into_inner).as_mut().map(f)
}

/// B2's preparation list: the adopted variants and, while tuning, the next to try of each hot
/// program.
pub(crate) fn chosen() -> Vec<(u64, VariantId)> {
    with_run(Run::chosen).unwrap_or_default()
}

/// What to try of `program`, in order: the starting pack's first, then B1's.
#[cfg_attr(not(test), allow(dead_code))] // (Its callers are tests; wave 3.)
pub(crate) fn candidates(program: u64) -> Vec<VariantId> {
    with_run(|r| if r.mode.works() { r.candidates(program) } else { Vec::new() }).unwrap_or_default()
}

/// B2, making a rewrite search candidate (`spare` not 0, §6c): its chain as the translator's,
/// `None` when the chain is not known or banned (it is not made then).
pub(crate) fn search_chain(program: u64, variant: VariantId) -> Option<cmac_shader::emit::RewriteChain> {
    with_run(|r| search::chain_of(&r.t, program, variant)).flatten().and_then(search::shader_chain)
}

/// B2, before a variant's compile: the end marker names it (kind 5), so a crash in the making
/// is pinned on it. False: the marker could not name it (full of variants still being made, or
/// not written): B2 must not make it now, and may ask again once a [`made`] or [`refused`]
/// freed a place (review waves 0-2, mod.rs:1175). True with the tuning not at work (a saved
/// choice is made without a marker: it is proved).
pub(crate) fn making(program: u64, variant: VariantId) -> bool {
    !mode().works() || live_add(Kind::Making, program, variant)
}

/// B2, once a sibling is made, with both DXIL hashes (16 bytes of BLAKE3): the DXIL rule, and
/// what B2 may do with it.
pub(crate) fn made(program: u64, variant: VariantId, orig: [u8; 16], var: [u8; 16]) -> Use {
    let used = with_run(|r| {
        if r.mode == Mode::Off {
            return Use::Original;
        }
        let i = carry::made(&mut r.t, program, variant, orig, var, r.run);
        let pack = pack::pack_of_card(r.id.card.vendor, r.id.card.device, r.id.knobs_version);
        if pack.iter().any(|e| e.program == program && e.variant == variant.pack()) {
            r.t.variants[i].flags |= file::VARIANT_FROM_PACK;
        }
        if !r.late.contains(&(program, variant)) {
            r.made.insert((program, variant));
        }
        search::note_made(&mut r.search, variant);
        r.dirty = true;
        let s = r.t.variants[i].state;
        if s.may_be_chosen() {
            Use::Sibling
        } else if sched::open(s) && r.mode.works() {
            Use::UnderTest
        } else {
            Use::Original
        }
    });
    live_remove(program, variant);
    used.unwrap_or(Use::Original)
}

/// B3, per compare: the same bits or the first differing byte; `scene` is
/// `crate::sessionwatch::scene()`.
pub(crate) fn compared(program: u64, variant: VariantId, same: bool, first_diff: u32, scene: u32) {
    with_run(|r| r.compared(program, variant, same, first_diff, scene));
}

/// B4, at a duel's verdict.
pub(crate) fn dueled(program: u64, variant: VariantId, d: DuelOutcome) {
    with_run(|r| r.dueled(program, variant, d));
}

/// B4's whole-frame confirmation ("Tune my PC" only).
pub(crate) fn whole_frame(kept: &[(u64, VariantId)], dropped: &[(u64, VariantId)]) {
    with_run(|r| r.whole_frame(kept, dropped));
}

/// B2: a variant it did not make (refused for now, or late): its end-marker entry goes.
pub(crate) fn not_made(program: u64, variant: VariantId) {
    with_run(|r| {
        r.unmade.insert((program, variant));
    });
    live_remove(program, variant);
}

/// B2: a variant its pipelines' budget refused before it was made (review defect 4): as
/// [`not_made`], and it is not counted not made at the run's end ([`Run::capped`]).
pub(crate) fn capped(program: u64, variant: VariantId) {
    live_remove(program, variant);
    with_run(|r| r.capped(program, variant));
}

/// B2 at the fence before the world: the plan's variants with no sibling published by then
/// ([`Run::fence`]).
pub(crate) fn fence(unready: &[(u64, VariantId)]) {
    with_run(|r| r.fence(unready));
}

/// B2: a variant made and published after the fence ([`Run::late`]).
pub(crate) fn late(program: u64, variant: VariantId) {
    with_run(|r| r.late(program, variant));
}

/// The scheduler's armed program and variant with its verdict (B2's glue, once a second).
pub(crate) fn armed() -> Option<(u64, VariantId, Verdict)> {
    if ARMED.load(Relaxed) == 0 {
        return None;
    }
    with_run(|r| {
        let (p, v) = r.sched.armed()?;
        Some((p, v, r.verdict(p, v)?))
    })
    .flatten()
}

/// The variants that won their duel and wait for "Tune my PC"'s whole-frame confirmation, the
/// best ratio first (a confirmation takes one winner a program: its fastest goes first).
pub(crate) fn won() -> Vec<(u64, VariantId)> {
    let ratio = |v: &VariantRec| if v.orig_ns == 0 { u64::MAX } else { u64::from(v.var_ns) * 1000 / u64::from(v.orig_ns) };
    with_run(|r| {
        let mut w: Vec<&VariantRec> = r.t.variants.iter().filter(|v| !v.dormant() && v.state == Verdict::Won).collect();
        w.sort_by_key(|v| (ratio(v), v.variant.pack()));
        w.into_iter().map(|v| (v.program, v.variant)).collect()
    })
    .unwrap_or_default()
}

/// B2: a variant it cannot use.
pub(crate) fn refused(program: u64, variant: VariantId, why: Refusal) {
    with_run(|r| r.refused(program, variant, why));
}

/// B4's listing: the heaviest programs with their card time a frame (µs).
pub(crate) fn hot(list: &[(u64, u32)]) {
    with_run(|r| r.hot(list));
}

/// B3: a program it cannot check (atomics, racy reads) is never tuned.
pub(crate) fn never(program: u64) {
    with_run(|r| {
        if let Some(p) = r.t.programs.iter_mut().find(|p| p.program == program) {
            p.flags |= file::PROGRAM_NEVER;
            r.dirty = true;
        }
    });
}

/// The shadow check's rate this run, frames between two checked dispatches (0: none).
pub(crate) fn check_every() -> u32 {
    sched::check_every(mode())
}

/// Once a second, right after `crate::sessionwatch::second` (the integration lane's call):
/// whether the program under test may be worked on in the next second, the scheduler's step,
/// the end marker before any variant is used, the progress file, and a save at most once a
/// minute (on its own thread). Returns at once unless the tuning is at work.
pub(crate) fn second(fps: f64, gpu_ms: f64, draws: f64) {
    let mode = mode();
    if !mode.works() {
        return;
    }
    let s = sched::Second {
        mode,
        // A second between the world and a break (a light menu) keeps the steady count but is
        // not the world: no work in it.
        steady_s: if crate::sessionwatch::clock().in_world() { crate::sessionwatch::steady_s() } else { 0.0 },
        menu: crate::overlay::middle_shown(),
        draws,
        gpu_ms,
        best_gpu_ms: 0.0,
        card_times: crate::cardzones::times(),
    };
    let counter = |p: u64| DISPATCHES.get().and_then(|f| f(p));
    let mut g = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(r) = g.as_mut() else {
        return;
    };
    let e = r.tick(s, fps, &counter);
    if e.session_start {
        session_event(r, false, 0);
    }
    if let Some((p, v)) = e.disarm {
        ARMED.store(0, Relaxed);
        ACTIVE.store(0, Relaxed);
        live_remove(p, v);
    }
    if let Some((p, v, kind)) = e.arm {
        if live_add(kind, p, v) {
            ARMED.store(p, Relaxed);
            tracing::debug!(program = %format!("{p:016x}"), variant = %format!("{:016x}", v.pack()), "tuning: armed ({kind:?})");
        } else {
            // Never used without its name in the marker: only what is saved from here on.
            tracing::warn!("self-tuning shaders: the end marker could not be written; no more tuning this run");
            r.mode = Mode::Saved;
            MODE.store(Mode::Saved as u8, Relaxed);
            crate::new_work::lower_tune_mode(Mode::Saved as u8);
            if bb::running() {
                let e = ev::TuningSafety { what: 9, unclean_in_row: r.t.header.bad_ends.min(15), nvidia: r.nvidia(), identity: r.id.hash64(), program: p, ..Default::default() };
                let (aux, words) = e.event();
                bb::event_raw(ev::TuningSafety::KIND as u16, aux, bb::StrId::NONE, words, Some("the end marker could not be written mid-run"));
            }
        }
    }
    ACTIVE.store(if e.work && Mode::of(MODE.load(Relaxed)).works() { ARMED.load(Relaxed) } else { 0 }, Relaxed);
    let dir = r.dir.clone();
    // The snapshot's place in the order, taken under the run's lock (review waves 0-2,
    // mod.rs:1342).
    let save = e.save.map(|bytes| (SNAPSHOTS.fetch_add(1, Relaxed) + 1, bytes));
    drop(g);
    if let Some(text) = e.progress {
        let _ = file::write_whole(&dir, PROGRESS, text.as_bytes());
    }
    if let Some((at, bytes)) = save {
        let spawned = std::thread::Builder::new().name("cmac-tune".into()).spawn(move || {
            if let Err(err) = save_in_order(&dir, at, &bytes) {
                tracing::warn!("self-tuning shaders: tuning.bin not saved: {err}");
            }
        });
        if spawned.is_err() {
            tracing::warn!("self-tuning shaders: no thread for the save; kept for the run's end");
            with_run(|r| r.dirty = true);
        }
    }
}

/// A clean end (beside each normal `blackbox::stop()`): the session's record and the file
/// written, the end marker `Clean`. Once a run; nothing with the tuning off.
pub fn end_clean() {
    let run = RUN.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(mut r) = run {
        let progress = (r.mode == Mode::Session).then(|| {
            let sc = std::mem::take(&mut r.sched);
            let hot = r.hot_list();
            let counter = |p: u64| DISPATCHES.get().and_then(|f| f(p));
            let text = r.progress_text(&sc, &hot, &counter);
            r.sched = sc;
            text
        });
        if r.mode.works() {
            r.search_line();
        }
        if let Some(bytes) = r.finish()
            && let Err(err) = save_in_order(&r.dir, SNAPSHOTS.fetch_add(1, Relaxed) + 1, &bytes)
        {
            tracing::warn!("self-tuning shaders: tuning.bin not saved at the end: {err}");
        }
        // The launcher's status lines (`learning_status`): the library writes them after this.
        *STATUS.lock().unwrap_or_else(PoisonError::into_inner) = Some(StatusCounts::of(&r.t));
        if let Some(text) = progress {
            let _ = file::write_whole(&r.dir, PROGRESS, text.as_bytes());
        }
    }
    if let Some((dir, mut m)) = LIVE.lock().unwrap_or_else(PoisonError::into_inner).take() {
        m.state = End::Clean;
        m.entries.clear();
        let _ = live::write(&dir, &m);
    }
    ARMED.store(0, Relaxed);
    ACTIVE.store(0, Relaxed);
    MODE.store(Mode::Off as u8, Relaxed);
}

/// The card is lost (`host_gpu_failed`, right after the black box): the end marker says so,
/// written at once, with what was live. Nothing with the tuning off.
pub fn lost(what: &str) {
    if let Some((dir, mut m)) = LIVE.lock().unwrap_or_else(PoisonError::into_inner).take() {
        m.state = End::CardLost;
        let _ = live::write(&dir, &m);
        tracing::warn!("self-tuning shaders: the card was lost ({what}) with {} variant(s) live; judged at the next start", m.entries.len());
    }
}

// ---- The `cmac tune` command (design-b5b6b8 §2.3, §4.4) ----

/// `cmac tune status [--json]`: what `dir`'s files say (the launcher reads the JSON).
pub fn status(dir: &Path, json: bool) -> String {
    let bytes = std::fs::read(dir.join(TUNING));
    let decoded = bytes.as_deref().map(file::decode);
    let marker = live::read(dir);
    let (exists, damaged, t) = match decoded {
        Ok(Ok(d)) => (true, false, d.tuning),
        Ok(Err(_)) => (true, true, Tuning::default()),
        Err(_) => (false, false, Tuning::default()),
    };
    let live: Vec<&VariantRec> = t.variants.iter().filter(|v| !v.dormant()).collect();
    let n = |f: &dyn Fn(Verdict) -> bool| live.iter().filter(|v| f(v.state)).count();
    let adopted = n(&|s| s == Verdict::Adopted);
    let waiting = n(&|s| s == Verdict::Won);
    let rejected = n(&|s| s.is_bad() || s == Verdict::Lost);
    let checking = n(&sched::open);
    let off = t.header.flags & file::FLAG_OFF_AFTER_BAD_ENDS != 0;
    let last_run = t.sessions.last().map_or(0, |s| s.run);
    let last_end = marker.as_ref().map_or("none", |m| m.state.words());
    if json {
        format!(
            "{{\"exists\":{exists},\"damaged\":{damaged},\"vendor\":{},\"device\":{},\"runs\":{},\"programs\":{},\"adopted\":{adopted},\
             \"waiting\":{waiting},\"rejected\":{rejected},\"checking\":{checking},\"bad_ends\":{},\"off_after_bad_ends\":{off},\
             \"last_tuned_run\":{last_run},\"last_end\":\"{last_end}\"}}",
            t.header.card.vendor,
            t.header.card.device,
            t.header.runs,
            t.programs.len(),
            t.header.bad_ends
        )
    } else if !exists {
        format!("no saved tuning in {}", dir.display())
    } else if damaged {
        format!("{}: damaged; the next run keeps it aside and starts empty", dir.join(TUNING).display())
    } else {
        format!(
            "card {:04x}:{:04x}, {} runs; {} programs tracked: {adopted} adopted, {waiting} won and waiting for Tune my PC, \
             {rejected} rejected, {checking} in work; {} bad ends in a row{}; last end: {last_end}",
            t.header.card.vendor,
            t.header.card.device,
            t.header.runs,
            t.programs.len(),
            t.header.bad_ends,
            if off { " (tuning off after two bad ends)" } else { "" }
        )
    }
}

/// `cmac tune export <file>`: a copy of the saved choices for a tester's report, with no record
/// but the tuning's own (no learned constants: they live in `constlearn.bin`, never asked for).
pub fn export(dir: &Path, to: &Path) -> Result<String, String> {
    let bytes = std::fs::read(dir.join(TUNING)).map_err(|e| format!("no saved tuning in {}: {e}", dir.display()))?;
    let mut d = file::decode(&bytes).map_err(|e| format!("the saved tuning is damaged: {}", e.words()))?;
    d.tuning.other.clear();
    let out = file::encode(&d.tuning);
    std::fs::write(to, &out).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(format!("exported {} bytes to {}", out.len(), to.display()))
}

/// `cmac tune reset`: the saved choices, the end marker and the progress deleted (the game must
/// not run: the launcher's button checks).
pub fn reset(dir: &Path) -> Result<String, String> {
    let mut gone = Vec::new();
    for name in [TUNING, live::NAME, BAD, PROGRESS] {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => gone.push(name),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", dir.join(name).display())),
        }
    }
    Ok(if gone.is_empty() { "nothing to reset".to_owned() } else { format!("reset: {} deleted; the next sessions tune again", gone.join(", ")) })
}

/// `cmac tune pack --generation <rdnaN> <tuning.bin>...`: the Rust source of a starting pack
/// from testers' files (dev side only).
pub fn pack_command(generation: &str, files: &[PathBuf]) -> Result<String, String> {
    let g = pack::generation_named(generation).ok_or_else(|| format!("{generation}: none of rdna1, rdna2, rdna3, rdna4"))?;
    let mut read = Vec::new();
    for f in files {
        let b = std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
        read.push(file::decode(&b).map_err(|e| format!("{}: {}", f.display(), e.words()))?.tuning);
    }
    let (entries, left_out) = pack::agreed(&read, g);
    let name = generation.to_ascii_uppercase();
    // (2026-12-28, to-do item 10: what the files held, so an empty table says why: only `Adopted`
    // variants go in; a `Won` one waits for "Tune my PC"'s whole-frame confirmation.)
    let count = |s: Verdict| read.iter().flat_map(|t| t.variants.iter()).filter(|r| r.state == s && !r.dormant()).count();
    Ok(format!(
        "// {} file(s), {left_out} left out (another generation or knob version); {} adopted, {} won and not yet confirmed\n{}",
        files.len(),
        count(Verdict::Adopted),
        count(Verdict::Won),
        pack::pack_source(&name, &entries)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-28 (to-do item 10): `cmac tune pack --generation rdna3 <tuning.bin>` end to end, from
    /// a file as the engine writes it (an RX 7900 XTX's, 0x744c) to the table's Rust source.
    #[test]
    fn the_rdna3_pack_is_made_from_a_saved_file() {
        let dir = std::env::temp_dir().join(format!("cmac-tune-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let v = |k: u32| VariantId { knobs: k, ..VariantId::ORIGINAL };
        let rec = |k: u32, state: Verdict| {
            let mut r = VariantRec::new(0x39f0_e9ae_b156_a61c, v(k), [1; 16], [2; 16]);
            (r.state, r.orig_ns, r.var_ns) = (state, 1000, 900);
            r
        };
        let mut t = Tuning { variants: vec![rec(1, Verdict::Adopted), rec(2, Verdict::Won), rec(3, Verdict::BadDifferent)], ..Tuning::default() };
        t.header.card = Card { vendor: AMD, device: 0x744c, ..Card::default() };
        t.header.knobs_version = KNOBS_VERSION;
        let file = dir.join(TUNING);
        std::fs::write(&file, file::encode(&t)).unwrap();
        let out = pack_command("rdna3", std::slice::from_ref(&file)).unwrap();
        assert!(out.starts_with("// 1 file(s), 0 left out (another generation or knob version); 1 adopted, 1 won and not yet confirmed\n"), "{out}");
        assert!(out.contains("pub(crate) const RDNA3: &[PackEntry] = &[\n"), "{out}");
        assert!(out.contains(&format!("program: 0x39f0e9aeb156a61c, variant: 0x{:016x}, rank: 0, gain_pct_x10: 100, pcs: 1", v(1).pack())), "{out}");
        assert_eq!(out.matches("PackEntry {").count(), 1, "only the adopted one: {out}");
        // Another generation's table leaves the file out; a name it does not know is refused.
        assert!(pack_command("rdna2", std::slice::from_ref(&file)).unwrap().contains("1 left out"));
        assert!(pack_command("rdna9", std::slice::from_ref(&file)).is_err());
        assert!(pack_command("rdna3", &[dir.join("none.bin")]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2026-12-28 (to-do item 8): event 869 tells the scene tool's end from a clean one.
    #[test]
    fn event_869_says_which_end_the_note_had() {
        let field: Vec<u8> = [None, Some(End::Clean), Some(End::Live), Some(End::CardLost), Some(End::EndedByTool)].into_iter().map(last_end_field).collect();
        assert_eq!(field, [0, 1, 2, 2, 3]);
    }

    #[test]
    fn a_variant_id_is_64_bits_and_round_trips() {
        let v = VariantId { knobs: 0xdead_beef, replacement: 7, constants: 0xabcd, spare: 0x5a };
        assert_eq!(v.pack(), 0x5aab_cd07_dead_beef);
        assert_eq!(VariantId::unpack(v.pack()), v);
        assert_eq!(VariantId::ORIGINAL.pack(), 0);
    }

    #[test]
    fn the_verdicts_codes_and_rules() {
        assert!(Verdict::BadDifferent.is_bad() && Verdict::DroppedWholeFrame.is_bad() && !Verdict::Adopted.is_bad());
        assert!(Verdict::CheckedThisRun.may_duel() && !Verdict::CheckedThisRun.may_be_chosen());
        assert!(!Verdict::Checking.may_duel() && !Verdict::BadCrashed.may_duel());
        assert_eq!((Verdict::Adopted.code(), Verdict::BadRefused.code()), (5, 18));
    }

    /// With the tuning off nothing changes the pick, and nothing may run live (the plan's §0b.4,
    /// for this stub: no thread, file or pool exists to be made).
    #[test]
    fn off_the_pick_is_the_original() {
        // (The pick is `siblings::pick`: with no sibling made nothing is asked of it.)
        assert!(!siblings::ready());
        assert!(!may_run_live(42, VariantId::ORIGINAL, LiveUse::Chosen));
        assert_eq!(ACTIVE.load(std::sync::atomic::Ordering::Relaxed), 0);
        let t = Ticket::new(9, Arm::Variant, 3);
        assert_eq!((t.block(), t.arm(), t.frame()), (9, Arm::Variant, 3));
    }

    // ---- B5, B6, B8 (wave 2) ----

    /// The tests that touch this module's statics, one at a time.
    static ONE: Mutex<()> = Mutex::new(());

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cmac-tune-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn amd() -> carry::Identity {
        carry::Identity {
            card: Card { vendor: 0x1002, device: 0x744c, subsys: 0x1, revision: 0xc8, driver: 0x0020_0000_7d1d_07da },
            game: [4; 32],
            translator: [5; 32],
            knobs_version: KNOBS_VERSION,
        }
    }

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::default() }
    }

    fn two_variants(_: u64) -> Vec<VariantId> {
        vec![v(1), v(2)]
    }

    fn five_variants(_: u64) -> Vec<VariantId> {
        (1..=5).map(v).collect()
    }

    /// 2026-12-24: "Tune my PC" asks for up to three open candidates of each of the ten
    /// heaviest programs, 24 in all, beside the winners it confirms; quiet tuning one each of
    /// four. Only that is asked, so the programs past the cap are never counted as not made.
    #[test]
    fn a_session_plans_several_candidates_of_the_heaviest_programs() {
        let dir = temp("session-plan");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 3);
        assert_eq!(r.mode, Mode::Session);
        r.defaults = five_variants;
        let list: Vec<(u64, u32)> = (1..=12u64).map(|p| (p, 2000 - p as u32)).collect();
        r.hot(&list);
        // Program 1's first candidate is settled, its second won earlier (to confirm).
        set_state(&mut r, 1, v(1), Verdict::Lost);
        set_state(&mut r, 1, v(2), Verdict::Won);
        let chosen = r.chosen();
        assert_eq!(chosen.len(), 1 + siblings::SESSION_SIBLINGS, "the winner, then 24 candidates");
        assert_eq!(chosen[0], (1, v(2)));
        let of = |p: u64| chosen.iter().filter(|c| c.0 == p).map(|c| c.1).collect::<Vec<_>>();
        // The winner takes one of program 1's three slots (the duel's 1..=3), so two open beside it.
        assert_eq!(of(1), [v(2), v(3), v(4)], "the winner and the next two open");
        assert!(chosen.iter().all(|c| of(c.0).len() <= siblings::MOST_SIBLINGS), "never a slot past the duel's");
        assert_eq!(of(2), [v(1), v(2), v(3)]);
        assert_eq!(of(8), [v(1), v(2), v(3)]);
        assert_eq!(of(9), [v(1)], "24 in all: two, seven programs of three, then one");
        assert!(of(10).is_empty());
        assert_eq!(
            r.planned,
            Planned { programs: 9, variants: 25, candidates: 24, tuning: 9 },
            "the new candidates apart from the winner"
        );
        assert!(r.planned.words().starts_with("planned 25 variants of 9 programs"));
        // A program with fewer open candidates leaves its places to the next ones.
        for k in 1..=4 {
            set_state(&mut r, 2, v(k), Verdict::Lost);
        }
        let chosen = r.chosen();
        assert_eq!(chosen.iter().filter(|c| c.0 == 2).count(), 1);
        assert_eq!(chosen.iter().filter(|c| c.0 == 9).count(), 3, "the places left go on down the list");
        // Quiet tuning: one each of four, so nothing past them is asked (and counted not made).
        let dir2 = temp("play-plan");
        let (mut q, _) = open_in(&dir2, false, amd(), true, false, 2);
        assert_eq!(q.mode, Mode::Play);
        q.defaults = five_variants;
        q.hot(&list);
        assert_eq!(q.chosen(), [(1, v(1)), (2, v(1)), (3, v(1)), (4, v(1))]);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    /// Review defect 3 (2026-12-24): B2's plan holds 24 programs. With 20 programs carrying an
    /// adopted or won variant, only four hot programs get candidates, and with 30 the ones past
    /// the plan are not asked: nothing is counted not made (so never `REFUSED_NOT_MADE`).
    #[test]
    fn the_programs_past_the_plan_are_neither_given_candidates_nor_asked() {
        let dir = temp("program-cap");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 3);
        assert_eq!(r.mode, Mode::Session);
        r.defaults = five_variants;
        // 20 programs with a choice (100..=119; the even ones adopted, the odd ones won).
        for p in 100..120u64 {
            set_state(&mut r, p, v(1), if p % 2 == 0 { Verdict::Adopted } else { Verdict::Won });
        }
        let list: Vec<(u64, u32)> = (1..=12u64).map(|p| (p, 2000 - p as u32)).collect();
        r.hot(&list);
        let chosen = r.chosen();
        let mut programs: Vec<u64> = chosen.iter().map(|c| c.0).collect();
        programs.sort_unstable();
        programs.dedup();
        assert_eq!(programs.len(), siblings::MOST_PROGRAMS, "20 with a choice and 4 hot programs");
        assert!(chosen.iter().all(|c| c.0 >= 100 || c.0 <= 4), "no candidates past the plan");
        assert_eq!(r.asked, chosen, "all of it planned");
        assert_eq!(r.past_plan, 8, "hot programs 5..=12 left out");
        assert_eq!(r.planned.programs as usize, siblings::MOST_PROGRAMS);
        // 30 programs with a choice: the plan keeps 24 of them and none of the hot ones.
        for p in 120..130u64 {
            set_state(&mut r, p, v(1), Verdict::Adopted);
        }
        let chosen = r.chosen();
        assert!(chosen.iter().all(|c| c.0 >= 100), "no hot program has a place");
        let plan = siblings::plan_of(&chosen);
        let planned: Vec<(u64, VariantId)> = plan.iter().flat_map(|(p, vs)| vs.iter().map(|&x| (*p, x))).collect();
        assert_eq!(r.asked.len(), planned.len());
        assert!(r.asked.iter().all(|a| planned.contains(a)), "only what the plan keeps is asked");
        assert_eq!(r.past_plan, 6 + 12, "six with a choice and the twelve hot ones");
        // Two runs that make what the plan held: nothing is refused as not made.
        for _ in 0..2 {
            r.chosen();
            r.made = r.asked.iter().copied().collect();
            r.reached_world = true;
            let _ = r.finish();
        }
        assert!(r.t.variants.iter().all(|x| x.not_made == 0 && !x.state.is_bad()), "nothing counted not made");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn world(mode: Mode) -> sched::Second {
        sched::Second { mode, steady_s: 30.0, menu: false, draws: 5000.0, gpu_ms: 8.0, best_gpu_ms: 0.0, card_times: false }
    }

    #[test]
    fn mode_for_every_word() {
        assert_eq!(mode_for(false, false, 2, false, false), Mode::Off, "both parts off (every NVIDIA card while held)");
        assert_eq!(mode_for(true, false, 0, false, false), Mode::Play, "on by default: quiet tuning");
        assert_eq!(mode_for(true, false, 2, false, false), Mode::Play);
        assert_eq!(mode_for(true, false, 1, false, false), Mode::Saved);
        assert_eq!(mode_for(true, false, 3, false, false), Mode::Session);
        assert_eq!(mode_for(true, true, 3, true, false), Mode::Off, "off after two bad ends, saved choices too");
        assert_eq!(mode_for(true, false, 3, false, true), Mode::Saved, "a preparation pass is at most saved");
        assert_eq!(mode_for(false, true, 0, false, false), Mode::Play, "the learned constants bring the machinery");
        assert_eq!(Mode::of(Mode::Session as u8), Mode::Session);
    }

    #[test]
    fn the_live_gate_by_use() {
        use LiveUse::*;
        use Verdict::*;
        assert!(live_rule(Mode::Play, CheckedThisRun, DuelArm, true));
        assert!(!live_rule(Mode::Play, CheckedThisRun, DuelArm, false), "only the program under test duels");
        assert!(!live_rule(Mode::Saved, Passed, DuelArm, true));
        assert!(!live_rule(Mode::Play, Checking, DuelArm, true));
        assert!(live_rule(Mode::Session, Won, ConfirmArm, false));
        assert!(!live_rule(Mode::Play, Won, ConfirmArm, false), "confirmations are Tune my PC's");
        assert!(live_rule(Mode::Saved, Adopted, Chosen, false));
        assert!(!live_rule(Mode::Play, Won, Chosen, false), "a winner waits for Tune my PC (Q4)");
        assert!(!live_rule(Mode::Session, BadDifferent, Chosen, false));
    }

    #[test]
    fn coverage_needs_compares_scenes_and_two_runs() {
        use Verdict::*;
        assert_eq!(coverage(Untried, 1, 1, 1, 1, 1), Checking);
        assert_eq!(coverage(Checking, 200, 3, 1, 200, 3), CheckedThisRun);
        assert_eq!(coverage(Checking, 200, 2, 1, 200, 2), Checking);
        assert_eq!(coverage(Checking, 250, 4, 2, 50, 1), Passed);
        assert_eq!(coverage(Won, 1, 1, 1, 1, 1), Won, "a settled verdict is kept");
        assert_eq!(coverage(BadDifferent, 900, 9, 9, 900, 9), BadDifferent);
    }

    /// One variant from nothing to adopted over three runs: checked in run 1 (and its duel won
    /// there), proved in run 2, confirmed by a "Tune my PC" run; then used from the first frame.
    #[test]
    fn a_variant_goes_from_untried_to_adopted_over_runs() {
        let dir = temp("cycle");
        let p = 0xabcd;
        // Run 1, quiet tuning.
        let (mut r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!((r.mode, r.run), (Mode::Play, 1));
        assert!(o.marker.is_some() && dir.join(live::NAME).exists(), "the end marker before any work");
        r.defaults = two_variants;
        r.hot(&[(p, 1500)]);
        assert_eq!(r.chosen(), [(p, v(1))], "the next to try is made at the preparation");
        assert_eq!(carry::made(&mut r.t, p, v(1), [1; 16], [2; 16], r.run), 0);
        r.made.insert((p, v(1)));
        // The gate opens: the scheduler arms it.
        let none = |_: u64| -> Option<u64> { None };
        let e = r.tick(world(Mode::Play), 60.0, &none);
        assert!(e.work);
        assert_eq!(e.arm, Some((p, v(1), Kind::Check)));
        for i in 0..200 {
            r.compared(p, v(1), true, 0, i % 3);
        }
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::CheckedThisRun));
        r.dueled(p, v(1), DuelOutcome { faster: Some(true), orig_ns: 1_000_000, var_ns: 900_000, mad_ns: 10_000, frames: 600 });
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::CheckedThisRun), "no choice in the run that checked it");
        assert_eq!(r.sched_verdict(p, v(1)), Some(Verdict::Won), "but no more work this run");
        let e = r.tick(world(Mode::Play), 60.0, &none);
        assert_eq!(e.disarm, Some((p, v(1))));
        let bytes = r.finish().expect("written at the end");
        file::write_whole(&dir, TUNING, &bytes).unwrap();
        live::write(&dir, &live::Marker { state: End::Clean, run: 1, pid: 1, started: 0, entries: Vec::new() }).unwrap();
        // Run 2: the proof spans the runs; the duel won in run 1 makes it Won.
        let (mut r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!((r.run, o.judged.last), (2, Some(End::Clean)));
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::Checking));
        carry::made(&mut r.t, p, v(1), [1; 16], [2; 16], r.run);
        r.compared(p, v(1), true, 0, 7);
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::Won));
        // Play never confirms (Q4): a whole-frame result outside a session is not used.
        r.whole_frame(&[(p, v(1))], &[]);
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::Won));
        r.reached_world = true;
        file::write_whole(&dir, TUNING, &r.finish().unwrap()).unwrap();
        live::write(&dir, &live::Marker { state: End::Clean, run: 2, pid: 1, started: 0, entries: Vec::new() }).unwrap();
        // Run 3, Tune my PC: confirmed whole frame.
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 3);
        assert_eq!(r.mode, Mode::Session);
        r.whole_frame(&[(p, v(1))], &[]);
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::Adopted));
        let progress = r.progress_text(&sched::Sched::default(), &r.hot_list(), &none);
        assert!(progress.starts_with("state=done\nprograms=1\n"), "{progress}");
        r.reached_world = true;
        file::write_whole(&dir, TUNING, &r.finish().unwrap()).unwrap();
        // Run 4, saved choices only: chosen from the first frame, nothing tried, no marker.
        let _ = std::fs::remove_file(dir.join(live::NAME));
        let (mut r, o) = open_in(&dir, false, amd(), true, false, 1);
        assert_eq!(r.mode, Mode::Saved);
        assert!(o.marker.is_none() && !dir.join(live::NAME).exists(), "a run with nothing tried writes no marker");
        r.defaults = two_variants;
        assert_eq!(r.chosen(), [(p, v(1))]);
        assert_eq!(r.t.sessions.iter().map(|s| s.mode).collect::<Vec<_>>(), [2, 2, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two rules: rule 1 takes 100 off the start's 1000, rule 2 takes 50.
    struct TwoRules;

    impl search::Rules for TwoRules {
        fn version(&self) -> u32 {
            1
        }
        fn ids(&self) -> &[search::RuleId] {
            &[1, 2]
        }
        fn cost(&self, _: u64, _: VariantId, chain: search::Chain) -> Option<search::Cost> {
            let off: u32 = chain.rules().map(|r| if r == 1 { 100 } else { 50 }).sum();
            Some(search::Cost { instructions: 1000 - off, registers: 0, loads: 0 })
        }
    }

    /// Rule estimates not in yet: the round waits.
    struct NotReady;

    impl search::Rules for NotReady {
        fn version(&self) -> u32 {
            1
        }
        fn ids(&self) -> &[search::RuleId] {
            &[1]
        }
        fn cost(&self, _: u64, _: VariantId, _: search::Chain) -> Option<search::Cost> {
            None
        }
        fn ready(&self, _: u64, _: VariantId, _: &[search::Chain]) -> bool {
            false
        }
    }

    fn set_state(r: &mut Run, p: u64, x: VariantId, state: Verdict) {
        if r.index(p, x).is_none() {
            carry::made(&mut r.t, p, x, [1; 16], [2; 16], r.run);
        }
        let i = r.index(p, x).unwrap();
        r.t.variants[i].state = state;
    }

    #[test]
    fn the_rewrite_search_plans_over_a_settled_menu_and_bans_a_different_chain() {
        let dir = temp("search");
        let p = 0x5e;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(p, 1500)]);
        // Off (`CMAC_TUNE=nosearch`, or no rule set): nothing, even with a settled menu.
        set_state(&mut r, p, v(1), Verdict::Lost);
        set_state(&mut r, p, v(2), Verdict::BadDifferent);
        r.search_with(&TwoRules, &mut sched::Sched::default(), true, &[p]);
        assert!(r.t.searches.is_empty() && r.t.chains.is_empty(), "the search off");
        r.search_on = true;
        // The menu still open: nothing planned.
        set_state(&mut r, p, v(1), Verdict::Checking);
        r.search_with(&TwoRules, &mut sched::Sched::default(), true, &[p]);
        assert!(r.t.searches.is_empty(), "the fixed menu first");
        set_state(&mut r, p, v(1), Verdict::Lost);
        // Not without the gate.
        r.search_with(&TwoRules, &mut sched::Sched::default(), false, &[p]);
        assert!(r.t.searches.is_empty());
        // The estimates not in: nothing recorded yet.
        r.search_with(&NotReady, &mut sched::Sched::default(), true, &[p]);
        assert!(r.t.searches.is_empty(), "waits for the estimates");
        // A round: both rules beat the start, over the original (nothing adopted or won).
        r.search_with(&TwoRules, &mut sched::Sched::default(), true, &[p]);
        let pending = search::pending(&r.t, p);
        assert_eq!(pending.len(), 2);
        assert!(pending.iter().all(|x| x.spare != 0 && x.knobs == 0));
        assert_eq!(search::chain_of(&r.t, p, pending[0]).map(search::Chain::words).as_deref(), Some("1"));
        assert_eq!((r.search.planned, r.search.programs), (2, 1));
        // B2 makes the first at the next preparation.
        assert_eq!(r.chosen(), [(p, pending[0])]);
        assert!(r.candidates(p).ends_with(&pending));
        // It differs: banned at the next look, never offered again; the second is next.
        set_state(&mut r, p, pending[0], Verdict::BadDifferent);
        r.search_with(&TwoRules, &mut sched::Sched::default(), true, &[p]);
        assert_eq!(r.search.banned, 1);
        assert!(!r.candidates(p).contains(&pending[0]));
        assert_eq!(r.chosen(), [(p, pending[1])]);
        assert_eq!(search::suspect_rules(&r.t), Vec::<search::RuleId>::new());
        // Saved and read back: the same chains (the file's records).
        let bytes = r.finish().expect("written");
        let back = file::decode(&bytes).unwrap().tuning;
        assert_eq!((back.chains.clone(), back.searches.clone()), (r.t.chains.clone(), r.t.searches.clone()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_difference_rejects_at_once_and_unclean_ends_turn_tuning_off() {
        let dir = temp("unclean");
        let p = 0x77;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(p, 900)]);
        carry::made(&mut r.t, p, v(1), [1; 16], [2; 16], r.run);
        carry::made(&mut r.t, p, v(2), [1; 16], [3; 16], r.run);
        r.compared(p, v(1), false, 0x40, 0);
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::BadDifferent));
        assert_eq!(r.t.variants[0].detail, 0x40);
        assert_eq!(r.candidates(p), [v(2)], "a bad variant is never tried again");
        file::write_whole(&dir, TUNING, &file::encode(&r.t)).unwrap();
        // The run is killed with v(2) under check: the marker stays Live.
        live::write(&dir, &live::Marker { state: End::Live, run: 1, pid: 1, started: 0, entries: vec![(Kind::Check, p, v(2))] }).unwrap();
        let (r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!(o.judged.suspects, [(p, v(2))]);
        assert_eq!((r.t.header.bad_ends, r.mode), (1, Mode::Play));
        // And again: condemned, and two bad ends turn the tuning off (saved choices too).
        live::write(&dir, &live::Marker { state: End::Live, run: 2, pid: 1, started: 0, entries: vec![(Kind::Check, p, v(2))] }).unwrap();
        let (r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!(o.judged.condemned, [(p, v(2))]);
        assert!(o.judged.turned_off);
        assert_eq!(r.mode, Mode::Off);
        assert!(!dir.join(live::NAME).exists(), "judged once, never again");
        // A new driver tries again.
        let newer = carry::Identity { card: Card { driver: amd().card.driver + 1, ..amd().card }, ..amd() };
        let (r, _) = open_in(&dir, false, newer, true, false, 2);
        assert_eq!(r.mode, Mode::Play);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:834: a candidate asked for and never made is refused after two
    /// runs that reached the world, record or not, and the next candidate is asked for; a run
    /// that never reached the world does not count.
    #[test]
    fn a_candidate_never_made_gives_way_after_two_world_runs() {
        let dir = temp("notmade");
        let p = 0x99;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(p, 900)]);
        assert_eq!(r.chosen(), [(p, v(1))]);
        // A run quit at the menu: nothing counted.
        assert!(r.finish().is_some());
        assert_eq!(r.index(p, v(1)), None);
        for n in 1..=2u8 {
            assert_eq!(r.chosen(), [(p, v(1))]);
            r.reached_world = true;
            r.finish();
            let i = r.index(p, v(1)).expect("a placeholder record");
            assert_eq!(r.t.variants[i].not_made, n);
        }
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::BadRefused));
        assert_eq!(r.chosen(), [(p, v(2))], "the next candidate");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review defect 4 (2026-12-24): a candidate the pipelines' budget refused before it was made
    /// is never counted not made, however many runs: it stays open and is asked again.
    #[test]
    fn a_candidate_capped_by_the_budget_stays_open() {
        let dir = temp("capped");
        let p = 0x9a;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(p, 900)]);
        for _ in 0..3 {
            assert_eq!(r.chosen(), [(p, v(1))], "asked again");
            r.reached_world = true;
            r.capped(p, v(1));
            r.capped(p, v(1));
            r.finish();
            assert!(r.index(p, v(1)).is_none_or(|i| r.t.variants[i].not_made == 0), "never counted not made");
        }
        assert_eq!(r.capped, 3, "counted once a run");
        assert_ne!(r.verdict(p, v(1)), Some(Verdict::BadRefused));
        // Made on one pipeline and capped on another: just made.
        r.made.insert((p, v(1)));
        r.capped(p, v(1));
        assert_eq!(r.capped, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2026-12-24 (variants review, late made): in "Tune my PC" a variant cut off by the fence
    /// before the world (made but published after it, or never reached) is neither made nor
    /// refused: it stays open over runs, while one B2 said it did not make still gives way.
    /// Quiet tuning keeps the old count.
    #[test]
    fn a_variant_late_at_the_fence_stays_open() {
        let dir = temp("late-made");
        let p = 0x9a;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 3);
        assert_eq!(r.mode, Mode::Session);
        r.defaults = five_variants;
        r.hot(&[(p, 900)]);
        for _ in 0..2 {
            assert_eq!(r.chosen(), [(p, v(1)), (p, v(2)), (p, v(3))]);
            (r.made.clear(), r.late.clear(), r.unmade.clear());
            // v(1) made before the fence and published after it; v(2) still queued; v(3) not made.
            carry::made(&mut r.t, p, v(1), [1; 16], [2; 16], r.run);
            r.made.insert((p, v(1)));
            r.unmade.insert((p, v(3)));
            r.fence(&[(p, v(1)), (p, v(2)), (p, v(3))]);
            r.late(p, v(1));
            assert!(!r.made.contains(&(p, v(1))), "a late sibling is never armed");
            r.reached_world = true;
            r.finish();
        }
        let i = r.index(p, v(1)).expect("its record");
        assert_eq!(r.t.variants[i].not_made, 0);
        assert!(r.verdict(p, v(1)).is_some_and(sched::open), "made late: open");
        assert!(r.verdict(p, v(2)).is_none_or(sched::open), "never reached: open");
        assert_eq!(r.verdict(p, v(3)), Some(Verdict::BadRefused), "not made: gives way");
        assert_eq!(r.chosen(), [(p, v(1)), (p, v(2)), (p, v(4))]);
        let _ = std::fs::remove_dir_all(&dir);

        // Quiet tuning: nothing changes, the fence keeps nothing open.
        let dir = temp("late-made-play");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(p, 900)]);
        for _ in 0..2 {
            assert_eq!(r.chosen(), [(p, v(1))]);
            r.fence(&[(p, v(1))]);
            assert!(r.late.is_empty());
            r.reached_world = true;
            r.finish();
        }
        assert_eq!(r.verdict(p, v(1)), Some(Verdict::BadRefused));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:1175: no entry is dropped for room, and variants being made
    /// leave the arm's place.
    #[test]
    fn the_marker_never_drops_an_entry_for_room() {
        let mut m = live::Marker { state: End::Live, run: 1, pid: 1, started: 0, entries: Vec::new() };
        for k in 0..live::MOST as u32 - 1 {
            assert!(live_push(&mut m, Kind::Making, 1, v(k)));
        }
        assert!(!live_push(&mut m, Kind::Making, 1, v(99)), "the last place is the arm's");
        assert!(live_push(&mut m, Kind::Making, 1, v(0)), "already named");
        assert!(live_push(&mut m, Kind::Check, 2, v(1)));
        assert!(!live_push(&mut m, Kind::Duel, 3, v(1)), "full: no");
        assert_eq!(m.entries.len(), live::MOST);
        assert!(m.entries.iter().filter(|e| e.0 == Kind::Making).count() == live::MOST - 1, "nothing dropped");
    }

    /// Review 2026-12-24, defect 2: the winners come best ratio first, so the one winner a
    /// program a confirmation takes is that program's fastest.
    #[test]
    fn the_winners_come_best_ratio_first() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = temp("won-order");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 3);
        for (k, var_ns) in [(1, 900), (2, 700), (3, 800)] {
            let mut w = VariantRec::new(0xb0, v(k), [1; 16], [2; 16]);
            w.state = Verdict::Won;
            (w.orig_ns, w.var_ns) = (1000, var_ns);
            r.t.variants.push(w);
        }
        *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
        assert_eq!(won(), [(0xb0, v(2)), (0xb0, v(3)), (0xb0, v(1))]);
        *RUN.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:922: a "Tune my PC" run's marker names the `Won` variants its
    /// confirmation may run, and the gate lets only those run; quiet play names none.
    #[test]
    fn a_session_marker_names_its_confirmation_arms() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = temp("confirm");
        let p = 0xc0f1;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        for k in 1..=CONFIRM_LISTED as u32 + 2 {
            let mut w = VariantRec::new(p, v(k), [1; 16], [2; 16]);
            w.state = Verdict::Won;
            r.t.variants.push(w);
        }
        let mut adopted = VariantRec::new(p, v(100), [1; 16], [3; 16]);
        adopted.state = Verdict::Adopted;
        r.t.variants.push(adopted);
        file::write_whole(&dir, TUNING, &file::encode(&r.t)).unwrap();
        let (_, o) = open_in(&dir, false, amd(), true, false, 2);
        assert!(o.marker.unwrap().entries.is_empty(), "quiet play never runs a Won variant");
        let _ = std::fs::remove_file(dir.join(live::NAME));
        let r = open_with(Some((dir.clone(), false)), amd(), true, false, 3).unwrap();
        assert_eq!(r.mode, Mode::Session);
        *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(r);
        let listed = live::read(&dir).unwrap().entries;
        assert_eq!(listed.len(), CONFIRM_LISTED);
        assert!(listed.iter().all(|e| e.0 == Kind::Unconfirmed));
        assert_eq!(confirmable().len(), CONFIRM_LISTED);
        assert!(may_run_live(p, v(1), LiveUse::ConfirmArm));
        assert!(!may_run_live(p, v(CONFIRM_LISTED as u32 + 1), LiveUse::ConfirmArm), "not named: waits");
        assert!(may_run_live(p, v(100), LiveUse::ConfirmArm), "an adopted arm already runs as the choice");
        end_clean();
        assert_eq!(live::read(&dir).unwrap().state, End::Clean);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:928: an end marker is judged exactly once: kept when its
    /// judgement could not be saved, and not judged again when its removal failed after.
    #[test]
    fn an_end_marker_is_judged_exactly_once() {
        let dir = temp("judgedonce");
        let p = 0x5151;
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 1);
        carry::made(&mut r.t, p, v(1), [1; 16], [2; 16], r.run);
        file::write_whole(&dir, TUNING, &file::encode(&r.t)).unwrap();
        let old = live::Marker { state: End::Live, run: 1, pid: 77, started: 1_700_000_000, entries: vec![(Kind::Check, p, v(1))] };
        live::write(&dir, &old).unwrap();
        // Judged (saved choices only: the marker is removed) ...
        let (r, o) = open_in(&dir, false, amd(), true, false, 1);
        assert_eq!((o.judged.suspects.len(), r.t.header.bad_ends), (1, 1));
        assert!(!dir.join(live::NAME).exists());
        // ... and its removal "failed": the same marker is not judged again.
        live::write(&dir, &old).unwrap();
        let (r, o) = open_in(&dir, false, amd(), true, false, 1);
        assert_eq!((o.judged, r.t.header.bad_ends), (live::Judged::default(), 1));
        assert_eq!(r.t.variants[r.index(p, v(1)).unwrap()].suspect, 1);
        // The file cannot be written (a folder in its place): the marker stays for the next start.
        let dir2 = temp("judgedkept");
        std::fs::create_dir_all(dir2.join(TUNING)).unwrap();
        live::write(&dir2, &old).unwrap();
        let (r, o) = open_in(&dir2, false, amd(), true, false, 2);
        assert!(o.write_failed && r.mode == Mode::Saved);
        assert_eq!(live::read(&dir2), Some(old), "the crash evidence is kept");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    /// Review waves 0-2, mod.rs:1342: an older snapshot never lands over a newer one, whatever
    /// order the minute's thread and the end's save reach the disk in.
    #[test]
    fn saves_land_in_snapshot_order() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = temp("saveorder");
        let older = SNAPSHOTS.fetch_add(2, Relaxed) + 1;
        let newer = older + 1;
        assert!(save_in_order(&dir, newer, b"newer").unwrap());
        assert!(!save_in_order(&dir, older, b"older").unwrap(), "the older snapshot is skipped");
        assert_eq!(std::fs::read(dir.join(TUNING)).unwrap(), b"newer");
        // Writers on two threads at once: one part file at a time, the last snapshot stays.
        let (a, b) = (SNAPSHOTS.fetch_add(1, Relaxed) + 1, SNAPSHOTS.fetch_add(1, Relaxed) + 1);
        let big_a = vec![b'a'; 1 << 20];
        let big_b = vec![b'b'; 1 << 16];
        std::thread::scope(|s| {
            s.spawn(|| save_in_order(&dir, a, &big_a).unwrap());
            s.spawn(|| save_in_order(&dir, b, &big_b).unwrap());
        });
        assert_eq!(std::fs::read(dir.join(TUNING)).unwrap(), big_b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:536: a program the listing stopped naming leaves the hot list,
    /// so a newly hot one takes its place.
    #[test]
    fn a_program_no_longer_listed_leaves_the_hot_list() {
        let dir = temp("stale");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.hot(&[(1, 9000)]);
        assert_eq!(r.hot_list(), [1]);
        r.run += HOT_STALE_RUNS - 1;
        r.hot(&[(2, 100)]);
        assert_eq!(r.hot_list(), [1, 2]);
        r.run += 1;
        assert_eq!(r.hot_list(), [2], "stale after {HOT_STALE_RUNS} runs unnamed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, mod.rs:955: on another card maker the tuning is off and touches
    /// nothing, whatever the switches say.
    #[test]
    fn another_card_maker_reads_and_writes_nothing() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = temp("othervendor");
        let other = carry::Identity { card: Card { vendor: 0x8086, device: 0x56a0, ..Card::default() }, ..amd() };
        assert!(open_with(Some((dir.clone(), false)), other, true, true, 2).is_none());
        assert_eq!(mode(), Mode::Off);
        assert!(!dir.exists());
    }

    /// Review waves 0-2, mod.rs:895: a newer build's file is left as it is and the tuning is
    /// off for the run; an older version is still damage.
    #[test]
    fn a_newer_builds_file_is_left_as_it_is() {
        let dir = temp("newer");
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = file::encode(&Tuning::default());
        bytes[8] = 2;
        std::fs::write(dir.join(TUNING), &bytes).unwrap();
        let marker = live::Marker { state: End::Live, run: 3, pid: 9, started: 5, entries: Vec::new() };
        live::write(&dir, &marker).unwrap();
        let (mut r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!((o.damage, r.mode), (Some(file::Damage::Newer), Mode::Off));
        assert!(r.finish().is_none());
        assert_eq!(std::fs::read(dir.join(TUNING)).unwrap(), bytes, "left as it is");
        assert!(!dir.join(BAD).exists());
        assert_eq!(live::read(&dir), Some(marker), "its marker too");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review waves 0-2, tune/mod.rs:384: a comment edit keeps the tuning's translator identity;
    /// B's or C1's own code, the sources' code and the AMD key move it.
    #[test]
    fn the_translator_identity_follows_code_not_comments() {
        let (z, one) = ([0u8; 32], [1u8; 32]);
        let base = identity_of(&["fn a() {}\n// a note\n"], &z, &z, &z, &z);
        assert_eq!(identity_of(&["// another note\nfn a() {}\n\n"], &z, &z, &z, &z), base, "comments and blank lines");
        assert_ne!(identity_of(&["fn b() {}\n"], &z, &z, &z, &z), base);
        assert_ne!(identity_of(&["fn a() {}\n"], &one, &z, &z, &z), base, "B's knob code");
        assert_ne!(identity_of(&["fn a() {}\n"], &z, &one, &z, &z), base, "C1's code");
        assert_ne!(identity_of(&["fn a() {}\n"], &z, &z, &one, &z), base, "the AMD code key");
        assert_ne!(identity_of(&["fn a() {}\n"], &z, &z, &z, &one), base, "the sibling code");
        assert_eq!(translator_identity(), translator_identity());
    }

    #[test]
    fn a_damaged_file_is_kept_aside_and_the_run_starts_empty() {
        let dir = temp("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(TUNING), vec![b'x'; 400]).unwrap();
        let (r, o) = open_in(&dir, false, amd(), true, false, 2);
        assert_eq!(o.damage, Some(file::Damage::Magic));
        assert!(dir.join(BAD).exists());
        assert!(r.t.variants.is_empty());
        assert!(file::decode(&std::fs::read(dir.join(TUNING)).unwrap()).is_ok(), "a fresh file in its place");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_preparation_pass_reads_and_writes_nothing_back() {
        let dir = temp("prepare");
        let (r, o) = open_in(&dir, true, amd(), true, false, 2);
        assert_eq!(r.mode, Mode::Saved);
        assert!(o.marker.is_none());
        assert!(!dir.exists(), "nothing made");
    }

    /// The plan's §0b.4 for this part: on an NVIDIA card with the tuning held off nothing is
    /// read or written, no marker, no thread, and nothing runs live.
    #[test]
    fn nvidia_with_tuning_off_reads_and_writes_nothing() {
        let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = temp("nvidia");
        let nv = carry::Identity { card: Card { vendor: 0x10de, device: 0x2684, ..Card::default() }, ..amd() };
        assert!(open_with(Some((dir.clone(), false)), nv, false, false, 0).is_none());
        assert_eq!(mode(), Mode::Off);
        second(60.0, 8.0, 5000.0);
        end_clean();
        assert!(!dir.exists(), "no folder, no file, no marker");
        assert!(!may_run_live(1, v(1), LiveUse::Chosen));
        assert_eq!((ARMED.load(Relaxed), ACTIVE.load(Relaxed)), (0, 0));
        assert!(chosen().is_empty() && candidates(1).is_empty());
        assert_eq!(made(1, v(1), [0; 16], [0; 16]), Use::Original);
    }

    #[test]
    fn the_gate_keeps_work_out_of_breaks_and_menus() {
        let dir = temp("gate");
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.defaults = two_variants;
        r.hot(&[(5, 100)]);
        carry::made(&mut r.t, 5, v(1), [0; 16], [1; 16], r.run);
        r.made.insert((5, v(1)));
        let none = |_: u64| -> Option<u64> { None };
        let e = r.tick(sched::Second { menu: true, ..world(Mode::Play) }, 60.0, &none);
        assert!(!e.work && e.arm.is_none());
        let e = r.tick(sched::Second { steady_s: 3.0, ..world(Mode::Play) }, 60.0, &none);
        assert!(!e.work && e.arm.is_none());
        assert!(r.reached_world && r.t.header.runs == 1, "the run counts once it reached the world");
        let e = r.tick(world(Mode::Play), 60.0, &none);
        assert!(e.work && e.session_start && e.arm.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cache_pack_leaves_the_tuning_folder_out() {
        let dir = temp("cachepack");
        let (shaders, pipelines, tuning) = (dir.join("shaders"), dir.join("pipelines"), dir.join("tuning"));
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::create_dir_all(&pipelines).unwrap();
        std::fs::write(shaders.join("ab").join("cdef"), b"CONTROL-a translation").unwrap();
        let (r, _) = open_in(&tuning, false, amd(), true, false, 2);
        file::write_whole(&tuning, TUNING, &file::encode(&r.t)).unwrap();
        assert!(tuning.join(TUNING).exists() && tuning.join(live::NAME).exists());
        let id = cmac_pipeline::packfile::Identity {
            game: [4; 32],
            translator: [5; 32],
            card: cmac_pipeline::packfile::Card::default(),
            driver: 0,
            pix: false,
            engine: "test".into(),
        };
        // The run's places, as `cachepack` gives them: the translations, the blobs, the lists.
        let places = cmac_pipeline::packfile::Places { shaders: Some(shaders.as_path()), blobs: None, lists: Some(pipelines.as_path()) };
        let to = dir.join("out.cmacpack");
        cmac_pipeline::packfile::write_pack(&to, &id, &places, &mut |_, _| {}).unwrap();
        let pack = std::fs::read(&to).unwrap();
        let has = |needle: &[u8]| pack.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"CONTROL-a translation"), "the control is packed");
        assert!(!has(&file::MAGIC) && !has(b"CMACLIV1"), "no tuning file is packed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn status_export_and_reset() {
        let dir = temp("cli");
        assert!(status(&dir, false).starts_with("no saved tuning"));
        assert!(status(&dir, true).contains("\"exists\":false"));
        let (mut r, _) = open_in(&dir, false, amd(), true, false, 2);
        r.t.other.push((4, vec![1, 2, 3]));
        let mut a = VariantRec::new(1, v(1), [0; 16], [0; 16]);
        a.state = Verdict::Adopted;
        r.t.variants.push(a);
        file::write_whole(&dir, TUNING, &file::encode(&r.t)).unwrap();
        let json = status(&dir, true);
        assert!(json.contains("\"exists\":true") && json.contains("\"adopted\":1") && json.contains("\"vendor\":4098"), "{json}");
        let to = dir.join("export.bin");
        export(&dir, &to).unwrap();
        let back = file::decode(&std::fs::read(&to).unwrap()).unwrap().tuning;
        assert!(back.other.is_empty(), "nothing but the tuning's own records");
        assert_eq!(back.variants, r.t.variants);
        assert!(reset(&dir).unwrap().contains("tuning.bin"));
        assert!(!dir.join(TUNING).exists() && !dir.join(live::NAME).exists());
        assert_eq!(reset(&dir).unwrap(), "nothing to reset");
        assert!(pack_command("rdna9", &[]).is_err());
        assert!(pack_command("rdna3", &[to]).unwrap().contains("pub(crate) const RDNA3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The launcher's status lines (design-a5): counts of the hot list, done, adopted and
    /// rejected, and a `tuning_key` only when something is adopted (an untouched PC's mark keeps
    /// its name); the key follows the adopted set, not the order it was saved in.
    #[test]
    fn the_status_lines_count_the_tuning_and_key_only_adopted_choices() {
        let rec = |p: u64, k: u32, state: Verdict| {
            let mut r = VariantRec::new(p, v(k), [0; 16], [0; 16]);
            r.state = state;
            r
        };
        let prog = |p: u64| file::ProgramRec { program: p, chosen: 0xff, ..Default::default() };
        let mut t = Tuning {
            programs: vec![prog(1), prog(2), prog(3)],
            variants: vec![rec(1, 1, Verdict::Adopted), rec(2, 1, Verdict::Checking), rec(2, 2, Verdict::BadDifferent), rec(3, 1, Verdict::Lost)],
            ..Default::default()
        };
        let s = StatusCounts::of(&t);
        assert_eq!((s.done, s.hot, s.chosen, s.rejected), (2, 3, 1, 2));
        assert_eq!(s.key.len(), 8);
        let mut lines = Vec::new();
        s.lines(&mut lines);
        assert_eq!(lines.iter().map(|l| l.0).collect::<Vec<_>>(), ["tune_done", "tune_hot", "tune_chosen", "tune_rejected", "tuning_key"]);
        // The same adopted set in another order: the same key.
        t.variants.reverse();
        assert_eq!(StatusCounts::of(&t).key, s.key);
        // Nothing adopted: no key line.
        t.variants.retain(|r| r.state != Verdict::Adopted);
        let none = StatusCounts::of(&t);
        assert!(none.key.is_empty());
        let mut lines = Vec::new();
        none.lines(&mut lines);
        assert!(lines.iter().all(|l| l.0 != "tuning_key"));
    }
}

/// 2026-12-28 (to-do item 11): the part knobs' "Tune my PC" candidates.
#[cfg(test)]
mod part_candidate_tests {
    use super::*;
    use cmac_shader::emit::{AmdKnobs, TUNE_PART_FLAG_BIT};

    #[test]
    fn the_part_candidates_are_one_part_knob_each_never_quiet_and_skip_the_known_losers() {
        let c = part_candidates(0x1234);
        assert_eq!(c.len(), 13);
        let mut words: Vec<u32> = c.iter().map(|v| v.knobs).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), c.len(), "no candidate twice");
        for v in &c {
            assert_eq!((v.replacement, v.constants, v.spare), (0, 0, 0), "the knob word alone (spare is B2's search slot)");
            assert_ne!(v.knobs & TUNE_PART_FLAG_BIT, 0);
            let k = AmdKnobs::from_word(v.knobs).expect("a word the translator reads");
            assert_eq!(k.lds_floor_dwords, None);
            assert_eq!(k.knobs().count(), 1, "one knob each: {k:?}");
            assert!(!quiet_default(v), "never quiet tuning's");
            assert!(is_part_candidate(v), "dropped off AMD");
        }
        assert!(!is_part_candidate(&VariantId::ORIGINAL));
        let floor = AmdKnobs { lds_floor_dwords: Some(cmac_shader::emit::MAX_LDS_FLOOR_DWORDS), ..AmdKnobs::default() };
        assert!(!is_part_candidate(&VariantId { knobs: floor.word(), ..VariantId::ORIGINAL }), "the floor's top is no part knob");
        // The seeds: 17af's loop caps and 982f's exit form are never offered there.
        for (program, loser) in KNOWN_PART_LOSERS {
            let word = AmdKnobs { parts: loser, ..AmdKnobs::default() }.word();
            assert!(c.iter().any(|v| v.knobs == word), "offered elsewhere");
            let mine = part_candidates(program);
            assert_eq!(mine.len(), 12);
            assert!(mine.iter().all(|v| v.knobs != word), "{program:016x}");
        }
    }
}
