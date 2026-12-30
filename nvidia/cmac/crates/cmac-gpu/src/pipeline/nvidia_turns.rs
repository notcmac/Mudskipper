//! 2026-12-30. `CMAC_NVIDIA_PROGRAM_TURNS=@<file>`, off unless set, on NVIDIA cards alone: a measurement. Each program
//! the file names has two forms alive, today's and another one, which run by turns in one flight; the log says what
//! each costs the card and whether both write the same.
//!
//! **The file.** A line a program, `<hash> <form>`; a line that begins with `#` says nothing. The forms:
//! - `vodka`: by vodka 0.7.7's translator, for a program LARP More Better's makes today;
//! - `plain`: by LARP More Better's translator without a tuning;
//! - `{"sink_lca":"Off",...}`: by the same with these tunings alone, as `CMAC_LMB_SHADER_TUNE_JSON` names them;
//! - `short`: its shortened form in the folder `CMAC_SHORTENED_PROGRAMS`, which then stands in no translation's place;
//! - `zones`: for the program that sorts the tiles of the sun's shadows, `CMAC_SUN_ZONE_SKIP`'s
//!   (`crate::vodka077::translate_sun_zones`);
//! - `with:<hash>`: today's form in both, by the turns of the program named there: what that one's other form costs or
//!   saves in this one, which works on what it wrote.
//!
//! **The turns.** Blocks of [`BLOCK`] frames. Of every two blocks one is the other form's, in an order of each
//! program's own ([`others_turn`]): what the turns of one program do to the next one's time falls on both its forms
//! alike. The other form is a whole pipeline of its own, bound by its own layout, for dispatches and for draws.
//!
//! **The time.** With `CMAC_CARD_TIMES=1` each form has a row of its own among the card's times (`~today`, `~other`).
//! Of every report the time of one stretch in each is taken by the stretches of both, so a program that ran more often
//! in one form's blocks is no cheaper by it. The reports' differences give the mean and its error ([`judged`]).
//!
//! **The same output.** One program after another has its outputs compared bit for bit by the self-tuning's check
//! (`crate::tune::check`): today's form with itself first, then the other with today's, on the inputs of the game's own
//! dispatch, which goes on with today's bytes. A form that writes anything else is never run again. Only direct
//! dispatches of a form with today's bindings can be compared so; for every other the log says why not, and it needs a
//! comparison of the picture.
//!
//! Not for play: where the two forms of a program that places corners differ by a hair, the frame in which the block
//! changes can hold both.
//!
//! Cache: NONE. The other forms are made anew in each run and kept nowhere, and no pipeline of today's is another by it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use windows::core::Interface;

use super::Shader;
use super::abi::{Shape, abi_difference, pipeline_difference};
use super::host::{GraphicsState, HostPipeline};
use crate::tune::check::{self, Unchecked, sites};

const SWITCH: &str = "CMAC_NVIDIA_PROGRAM_TURNS";
/// The frames of a block.
const BLOCK: u64 = 8;
/// What the rows of the two forms end in, before the queue's name.
const TODAY: &str = " ~today";
const OTHER: &str = " ~other";
/// The other form's name in the check's tallies.
const VARIANT: u64 = crate::tune::VariantId { knobs: 1, replacement: 0, constants: 0, spare: 0 }.pack();
/// A comparison every so many frames, at most.
const EVERY: u64 = 2;
/// Comparisons of today's form with itself (twice as many with group-memory atomics), and of the other with it.
const SELF_COMPARES: u32 = 10;
const COMPARES: u32 = 40;
/// Frames after which the next program's turn comes, whatever this one's comparisons came to.
const COMPARED_FOR: u64 = 900;
/// A win or a loss is more than this many ms a frame, and more than this many standard errors, over as many reports.
const LEAST_MS: f64 = 0.01;
const ERRORS: f64 = 4.0;
const LEAST_REPORTS: usize = 6;
/// The programs' lines are said at every so many reports (about 20 s).
const SAID_EVERY: u64 = 4;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The other form of a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Vodka,
    Short,
    Zones,
    /// Today's, by the turns of the program of this hash.
    With(u64),
    /// By LARP More Better's translator, with the tunings of this JSON object (none: without one).
    Lmb(Option<String>),
}

/// One program of the file.
struct Program {
    hash: u64,
    form: Form,
    /// The form as the file has it.
    said: String,
    /// Its stage in the other form, made once, with the binding in which it differs from today's.
    stage: OnceLock<Result<(Arc<Shader>, Option<&'static str>), String>>,
    /// The comparison under way ([`IDLE`], [`ITSELF`], [`BOTH`]): today's form runs alone while there is one.
    phase: AtomicU8,
    /// Its outputs differ: the other form is never run again.
    differs: AtomicBool,
    /// A pipeline of it has its other form.
    stands: AtomicBool,
    /// Something changed since the last report, which says nothing of it then.
    moved: AtomicBool,
    /// What came of the comparison, and why pipelines of it have no other form.
    outputs: Mutex<String>,
    refused: Mutex<String>,
    /// Of each report: today's ms a frame and what the other form adds to it.
    reports: Mutex<Vec<[f64; 2]>>,
}

const IDLE: u8 = 0;
const ITSELF: u8 = 1;
const BOTH: u8 = 2;

/// The pipelines of the same programs, which share their two rows in the card's times.
struct Row {
    program: &'static Program,
    /// Whose turns they are: the program itself, or the one it goes with ([`Form::With`]).
    lead: &'static Program,
    today: &'static str,
    other: &'static str,
    /// Pipelines whose other form is still to be made, and those that have none: the rows compare nothing then.
    pending: AtomicU32,
    without: AtomicU32,
}

/// What a pipeline of today's knows of its turns (`HostPipeline::turn`).
pub(crate) struct Turn {
    row: &'static Row,
    pso: usize,
    other: OnceLock<&'static HostPipeline>,
    lds_atomics: AtomicBool,
    /// The frame of its last direct dispatch.
    dispatched: AtomicU64,
}

static READY: AtomicBool = AtomicBool::new(false);
static ROWS: Mutex<Option<HashMap<String, &'static Row>>> = Mutex::new(None);

/// Whether any pipeline takes turns: one load.
#[inline(always)]
pub(crate) fn ready() -> bool {
    READY.load(Relaxed)
}

/// The programs `text` names, and the lines that say none.
fn parsed(text: &str) -> (Vec<(u64, Form, String)>, Vec<String>) {
    let (mut programs, mut unread): (Vec<(u64, Form, String)>, Vec<String>) = Default::default();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (hash, said) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let said = said.trim();
        let form = match said {
            "vodka" => Some(Form::Vodka),
            "short" => Some(Form::Short),
            "plain" => Some(Form::Lmb(None)),
            "zones" => Some(Form::Zones),
            with if with.starts_with("with:") => {
                with.strip_prefix("with:").filter(|h| h.len() == 16).and_then(|h| u64::from_str_radix(h, 16).ok()).map(Form::With)
            }
            knobs if knobs.starts_with('{') && knobs.ends_with('}') => Some(Form::Lmb(Some(knobs.to_owned()))),
            _ => None,
        };
        let hash = u64::from_str_radix(hash, 16).ok().filter(|h| hash.len() == 16 && programs.iter().all(|p| p.0 != *h));
        match (hash, form) {
            (Some(hash), Some(form)) => programs.push((hash, form, said.to_owned())),
            _ => unread.push(line.to_owned()),
        }
    }
    (programs, unread)
}

/// The file the switch names.
fn file() -> Option<&'static str> {
    static FILE: OnceLock<Option<String>> = OnceLock::new();
    FILE.get_or_init(|| {
        let value = std::env::var(SWITCH).ok().filter(|v| !v.trim().is_empty())?;
        if !crate::card_is_nvidia() {
            tracing::warn!("{SWITCH}: for NVIDIA cards alone, not used");
            return None;
        }
        let Some(file) = value.trim().strip_prefix('@') else {
            tracing::warn!("{SWITCH}: '@' and a file's path is needed, not used");
            return None;
        };
        Some(file.to_owned())
    })
    .as_deref()
}

fn programs() -> &'static [Program] {
    static ALL: OnceLock<Vec<Program>> = OnceLock::new();
    ALL.get_or_init(|| {
        let Some(file) = file() else { return Vec::new() };
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) => {
                tracing::warn!(error = %e, "{SWITCH}: the file cannot be read, not used");
                return Vec::new();
            }
        };
        let (programs, unread) = parsed(&text);
        for line in unread {
            tracing::warn!("{SWITCH}: not a program and a form, or a program named before: {line}");
        }
        let timed = crate::cardzones::draws_by_pipeline();
        tracing::info!(
            programs = programs.len(),
            timed,
            "{SWITCH}: two forms of these programs run by turns, a measurement{}",
            if timed { "" } else { "; without CMAC_CARD_TIMES=1 nothing is timed" }
        );
        let program = |(hash, form, said)| Program {
            hash,
            form,
            said,
            stage: OnceLock::new(),
            phase: AtomicU8::new(IDLE),
            differs: AtomicBool::new(false),
            stands: AtomicBool::new(false),
            moved: AtomicBool::new(true),
            outputs: Mutex::new("not compared yet".to_owned()),
            refused: Mutex::default(),
            reports: Mutex::default(),
        };
        programs.into_iter().map(program).collect()
    })
}

/// Whether the shortened form of program `hash` runs by turns, so not in its translation's place.
pub(crate) fn turns_short(hash: u64) -> bool {
    file().is_some() && programs().iter().any(|p| p.hash == hash && p.form == Form::Short)
}

fn named(shader: &Shader) -> Option<&'static Program> {
    let hash = u64::from_str_radix(&shader.hash, 16).ok()?;
    programs().iter().find(|p| p.hash == hash)
}

/// The publish hook (`make.rs`): the other form of pipeline `p`, of `shaders` and `state`, is made where one of its
/// programs is named.
pub(super) fn made(p: &HostPipeline, shaders: &[Arc<Shader>], state: Option<&Arc<GraphicsState>>) {
    if programs().is_empty() {
        return;
    }
    let mut stages = shaders.iter().enumerate().filter_map(|(i, s)| Some((i, named(s)?)));
    let Some((at, program)) = stages.next() else { return };
    let plain = p.raw.is_none()
        && !p.quad_stage
        && p.stages.iter().all(|s| s.inline.plan.is_none() && !s.quad && !s.fallback && s.lean.is_none());
    let name = crate::cardzones::name_of(p);
    let row: &'static Row = *lock(&ROWS).get_or_insert_with(HashMap::new).entry(name.clone()).or_insert_with(|| {
        let text = |form: &str| -> &'static str { Box::leak(format!("{name}{form}").into_boxed_str()) };
        Box::leak(Box::new(Row {
            program,
            lead: program.lead().unwrap_or(program),
            today: text(TODAY),
            other: text(OTHER),
            pending: AtomicU32::new(0),
            without: AtomicU32::new(0),
        }))
    });
    let turn: &'static Turn = Box::leak(Box::new(Turn {
        row,
        pso: p.pso.as_raw() as usize,
        other: OnceLock::new(),
        lds_atomics: AtomicBool::new(false),
        dispatched: AtomicU64::new(0),
    }));
    if p.turn.set(turn).is_err() {
        return;
    }
    READY.store(true, Relaxed);
    if stages.next().is_some() {
        return turn.has_none("two of its programs are named");
    }
    if program.lead().is_none() {
        return turn.has_none("the file has no other form of the program it goes with");
    }
    if !plain {
        return turn.has_none("today's pipeline is not made of its programs' plain translations");
    }
    row.pending.fetch_add(1, Relaxed);
    let (shaders, state, shape) = (shaders.to_vec(), state.cloned(), Shape::of(p));
    in_line(Box::new(move || {
        match make(turn, at, &shaders, state.as_deref(), &shape) {
            Ok(other) => {
                let _ = turn.other.set(Box::leak(Box::new(other)));
                turn.row.program.stands.store(true, Relaxed);
            }
            Err(why) => turn.has_none(&why),
        }
        turn.row.program.moved.store(true, Relaxed);
        turn.row.pending.fetch_sub(1, Relaxed);
    }));
}

type Job = Box<dyn FnOnce() + Send>;

/// Hands `job` to the one thread that makes the other forms, below the title's own work.
fn in_line(job: Job) {
    static TO: Mutex<Option<std::sync::mpsc::Sender<Job>>> = Mutex::new(None);
    let mut to = lock(&TO);
    let to = to.get_or_insert_with(|| {
        let (to, jobs) = std::sync::mpsc::channel::<Job>();
        let made = std::thread::Builder::new().name("cmac-program-turns".into()).spawn(move || {
            use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
            // SAFETY: this thread's own handle.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            for job in jobs {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    tracing::error!("{SWITCH}: making a form panicked, its pipelines are not judged");
                }
            }
        });
        if let Err(e) = made {
            tracing::warn!(error = %e, "{SWITCH}: no thread to make the other forms on, there is none");
        }
        to
    });
    let _ = to.send(job);
}

impl Turn {
    /// This pipeline keeps today's form: its rows hold draws of one form in both forms' blocks, and are not judged.
    fn has_none(&self, why: &str) {
        self.row.without.fetch_add(1, Relaxed);
        let mut refused = lock(&self.row.program.refused);
        if refused.is_empty() {
            tracing::info!("program turns: {:016x} {} has no other form: {why}", self.row.program.hash, self.row.program.said);
            *refused = why.to_owned();
        }
    }
}

impl Program {
    /// Whose turns it takes: its own, or those of the program it goes with, if the file gives that one another form.
    fn lead(&'static self) -> Option<&'static Program> {
        match self.form {
            Form::With(hash) => programs().iter().find(|p| p.hash == hash && !matches!(p.form, Form::With(_))),
            _ => Some(self),
        }
    }

    /// Its two forms run by turns, neither compared nor given up.
    fn runs_both(&self) -> bool {
        self.phase.load(Relaxed) == IDLE && !self.differs.load(Relaxed)
    }

    /// Its stage `stock` in the other form.
    fn stage(&self, stock: &Shader) -> Result<&(Arc<Shader>, Option<&'static str>), String> {
        let made = self.stage.get_or_init(|| {
            let own = stock.translated().ok_or("it has no translation")?;
            if own.replaced {
                return Err("a replacement runs today".to_owned());
            }
            let container = stock.load_container_vec().ok_or("the title's program is not to be had")?;
            let variant = super::catch_translation(stock.stage, &stock.hash, false, || {
                super::translation_of(&container, |c| crate::lmb081::other_form(c, &self.form))
            })?;
            let today = stock.dxil_bytes_for(false, false).ok_or("today's code is not to be had")?;
            if *today == *variant.host.dxil {
                return Err("it is the same code as today's".to_owned());
            }
            let difference = abi_difference(own, &variant);
            Ok((Shader::raw_sibling(stock, variant), difference))
        });
        made.as_ref().map_err(Clone::clone)
    }
}

/// The other form of the pipeline of `shaders`, `shape` today's, with the stage at `at` in its program's other form.
fn make(turn: &'static Turn, at: usize, shaders: &[Arc<Shader>], state: Option<&GraphicsState>, shape: &Shape) -> Result<HostPipeline, String> {
    let program = turn.row.program;
    let stock = &shaders[at];
    let mut shaders = shaders.to_vec();
    let difference = match program.form {
        Form::With(_) => None,
        _ => {
            let (stage, difference) = program.stage(stock)?;
            shaders[at] = stage.clone();
            *difference
        }
    };
    let made = {
        let _compile = super::guard::Compile::begin();
        HostPipeline::new(&shaders, state, false)
    };
    let other = made.ok_or("the host refused its pipeline")?;
    if other.stages.iter().any(|s| s.lean.is_some() || s.fallback) {
        return Err("its stages do not go together but as other forms of both".to_owned());
    }
    crate::host::name(&other.pso, || format!("{} {}", stock.hash, program.said));
    let _ = other.card_name.set(turn.row.other);
    super::prebind::ahead(&other);
    // Whether its outputs can be compared.
    let verdict = match difference.or_else(|| pipeline_difference(shape, &Shape::of(&other))) {
        _ if matches!(program.form, Form::With(_)) => Err("one form".to_owned()),
        // (It writes other lists of tiles, which is the point of it: only the picture can say whether that is right.)
        _ if program.form == Form::Zones => Err("other lists of tiles as meant, not compared".to_owned()),
        _ if !other.compute => Err("a draw's are not compared".to_owned()),
        Some(field) => Err(format!("other bindings ({field}), not compared")),
        None => {
            let root_srvs: Vec<u8> = shape.stages.iter().flat_map(|s| s.root_srvs.iter().map(|&(slot, _)| slot)).collect();
            match stock.with_container(|c| sites::classify_container(c, &root_srvs)) {
                Some(sites::Sites::Yes { lds_atomics, .. }) => Ok(lds_atomics),
                Some(sites::Sites::No(why)) => Err(format!("not compared, {}", why.words())),
                None => Err("not compared, the title's program is not to be had".to_owned()),
            }
        }
    };
    match verdict {
        Ok(lds_atomics) => {
            turn.lds_atomics.store(lds_atomics, Relaxed);
            lock(&COMPARED).waiting.push(turn);
        }
        Err(why) => *lock(&program.outputs) = why,
    }
    Ok(other)
}

/// Whether frame `frame` is the other form's for the program `hash`.
fn others_turn(hash: u64, frame: u64) -> bool {
    let block = frame / BLOCK;
    // (Mixed so that neither near programs nor near blocks follow one another.)
    let mut x = (hash ^ (block / 2)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 32)).wrapping_mul(0xd6e8_feb8_6659_fd93);
    x ^= x >> 32;
    (block ^ x) & 1 == 1
}

/// What a dispatch or draw of pipeline `stock` binds, `today` being what it would: the other form in its blocks.
pub(crate) fn pick<'a>(stock: &'a HostPipeline, today: &'a HostPipeline) -> &'a HostPipeline {
    let Some(turn) = stock.turn.get() else { return today };
    let Row { program, lead, .. } = turn.row;
    // (One that goes with another runs the same in both blocks: the stock pipeline, which its second one repeats.)
    let today = if matches!(program.form, Form::With(_)) { stock } else { today };
    let _ = today.card_name.get_or_init(|| turn.row.today);
    let Some(other) = turn.other.get() else { return today };
    let turns = program.runs_both() && lead.runs_both();
    if turns && others_turn(lead.hash, crate::queue::presented()) { other } else { today }
}

/// An indirect dispatch of `stock` cannot run its other form.
#[cold]
pub(crate) fn not_indirect(stock: &HostPipeline) {
    if let Some(turn) = stock.turn.get()
        && turn.row.without.load(Relaxed) == 0
    {
        turn.has_none("its indirect dispatches count their first group in another place");
    }
}

/// The comparison a direct dispatch of `stock` is to run, once it is this program's turn.
pub(crate) fn compare(stock: &HostPipeline) -> Option<crate::tune::siblings::Check> {
    let turn = *stock.turn.get()?;
    turn.dispatched.store(crate::queue::presented(), Relaxed);
    let phase = turn.row.program.phase.load(Relaxed);
    if phase == IDLE || !check::wants(turn.pso) {
        return None;
    }
    let ask = |variant, twin| crate::draw::CheckAsk {
        program: turn.row.program.hash,
        variant,
        twin,
        lds_atomics: turn.lds_atomics.load(Relaxed),
    };
    Some(match turn.other.get() {
        Some(other) if phase == BOTH => crate::tune::siblings::Check { sibling: Some(other), ask: ask(VARIANT, false) },
        _ => crate::tune::siblings::Check { sibling: None, ask: ask(0, true) },
    })
}

/// The comparisons: the program under way with the frame it began in and the refusals counted before, and those that wait
/// until they are dispatched directly. The first pipeline of a program is compared for all.
struct Compared {
    now: Option<(&'static Turn, u64, [u64; 16])>,
    waiting: Vec<&'static Turn>,
    /// The check's memory is held.
    open: bool,
    ever: bool,
}

static COMPARED: Mutex<Compared> = Mutex::new(Compared { now: None, waiting: Vec::new(), open: false, ever: false });

/// What is next for a program in `phase`: the next phase, or what came of it (true: its outputs differ). `own` and
/// `other`: the comparisons of today's form with itself and of the other form, those alike and those that differ.
fn step(phase: u8, own: (u32, u32), other: (u32, u32), lds_atomics: bool) -> Result<u8, (bool, String)> {
    let need = if lds_atomics { 2 * SELF_COMPARES } else { SELF_COMPARES };
    match phase {
        _ if own.1 > 0 => Err((false, "today's form differs from itself, not compared".to_owned())),
        _ if other.1 > 0 => Err((true, format!("DIFFERENT after {} alike", other.0))),
        _ if other.0 >= COMPARES => Err((false, format!("the same in {} comparisons", other.0))),
        ITSELF if own.0 >= need => Ok(BOTH),
        phase => Ok(phase),
    }
}

/// Once a frame: the comparisons that came back, and the next.
pub(crate) fn frame() {
    if !ready() {
        return;
    }
    let mut c = lock(&COMPARED);
    if !c.ever && c.waiting.is_empty() {
        return;
    }
    let frame = crate::queue::presented();
    let _ = check::poll(frame, crate::sessionwatch::scene());
    if let Some((turn, began, refusals)) = c.now {
        let program = turn.row.program;
        let count = |variant| check::tally(program.hash, variant).map_or((0, 0), |t| (t.matched, t.differed));
        let (own, other) = (count(0), count(VARIANT));
        let phase = program.phase.load(Relaxed);
        let next = match step(phase, own, other, turn.lds_atomics.load(Relaxed)) {
            Ok(_) if frame.saturating_sub(began) > COMPARED_FOR => {
                let now = check::refusals();
                let why = Unchecked::ALL.iter().max_by_key(|w| now[usize::from(w.code())] - refusals[usize::from(w.code())]);
                let why = why.filter(|w| now[usize::from(w.code())] > refusals[usize::from(w.code())]);
                let why = why.map_or("it was hardly dispatched directly", |w| w.words());
                Err((false, format!("{} of {COMPARES} comparisons, all alike: {why}", other.0)))
            }
            next => next,
        };
        match next {
            Ok(next) if next != phase => {
                program.phase.store(next, Relaxed);
                check::arm_turns(turn.pso, EVERY);
            }
            Ok(_) => {}
            Err((differs, outputs)) => {
                check::disarm();
                program.differs.store(differs, Relaxed);
                *lock(&program.outputs) = outputs;
                program.moved.store(true, Relaxed);
                program.phase.store(IDLE, Relaxed);
                say(program, 0);
                c.now = None;
            }
        }
    }
    if c.now.is_some() {
        return;
    }
    let runs = |t: &&Turn| t.dispatched.load(Relaxed) + 2 > frame && frame > 2;
    if let Some(turn) = c.waiting.iter().copied().find(runs) {
        let program = turn.row.program;
        c.waiting.retain(|t| t.row.program.hash != program.hash);
        if check::arm_turns(turn.pso, EVERY) {
            program.moved.store(true, Relaxed);
            program.phase.store(ITSELF, Relaxed);
            (c.open, c.ever) = (true, true);
            c.now = Some((turn, frame, check::refusals()));
        } else {
            *lock(&program.outputs) = "not compared, the self-tuning has the check".to_owned();
        }
    } else if c.open && c.waiting.is_empty() {
        c.open = false;
        check::close();
    }
}

/// The time and the stretches a frame of both forms by row, today's first: `rows` as `crate::cardzones` has them.
fn both(rows: &[(f64, f64, f64, String)]) -> HashMap<(&str, &str), [(f64, f64); 2]> {
    let mut out: HashMap<(&str, &str), [(f64, f64); 2]> = HashMap::new();
    for (ms, stretches, _, name) in rows {
        for (form, mark) in [TODAY, OTHER].into_iter().enumerate() {
            if let Some(row) = name.split_once(mark) {
                out.entry(row).or_default()[form] = (*ms, *stretches);
            }
        }
    }
    out
}

/// Today's ms a frame, had all stretches run today's form, and what the other adds. None unless both ran.
fn by_stretch([today, other]: [(f64, f64); 2]) -> Option<[f64; 2]> {
    let all = today.1 + other.1;
    (today.1 > 0.0 && other.1 > 0.0).then(|| [today.0 / today.1 * all, (other.0 / other.1 - today.0 / today.1) * all])
}

/// What `reports` say: today's ms a frame, what the other form adds, [`ERRORS`] standard errors of that, and the verdict.
/// Won and lost: by more than [`LEAST_MS`] and more than the error, and the same way in both halves of the flight.
fn judged(reports: &[[f64; 2]]) -> (f64, f64, f64, &'static str) {
    let mean = |of: &[[f64; 2]], n: usize| of.iter().map(|r| r[n]).sum::<f64>() / of.len().max(1) as f64;
    let (today, adds) = (mean(reports, 0), mean(reports, 1));
    let n = reports.len();
    if n < LEAST_REPORTS {
        return (today, adds, 0.0, "too few reports");
    }
    let spread = reports.iter().map(|r| (r[1] - adds).powi(2)).sum::<f64>() / (n - 1) as f64;
    let error = ERRORS * (spread / n as f64).sqrt();
    let (first, second) = reports.split_at(n / 2);
    let sure = adds.abs() > error.max(LEAST_MS) && mean(first, 1) * mean(second, 1) > 0.0;
    let verdict = match sure {
        true if adds < 0.0 => "win",
        true => "loss",
        false => "noise",
    };
    (today, adds, error, verdict)
}

/// The line of `program`, said at every [`SAID_EVERY`]th report `number`; as a row of the results' file.
fn say(program: &Program, number: u64) -> String {
    let reports = lock(&program.reports);
    let (today, adds, error, mut verdict) = judged(&reports);
    let (outputs, refused) = (lock(&program.outputs).clone(), lock(&program.refused).clone());
    if program.differs.load(Relaxed) {
        verdict = "differs";
    } else if reports.is_empty() {
        verdict = if refused.is_empty() { "not seen" } else { "none" };
    }
    if number % SAID_EVERY == 0 {
        tracing::info!(
            "program turns: {:016x} {}: {verdict}; today {today:.3} ms a frame, the other form {adds:+.4} ms, give or take \
             {error:.4}, over {} reports; outputs: {outputs}{}{refused}",
            program.hash,
            program.said,
            reports.len(),
            if refused.is_empty() { "" } else { "; pipelines without the other form: " },
        );
    }
    let n = reports.len();
    format!("{:016x}\t{}\t{verdict}\t{today:.4}\t{adds:.4}\t{error:.4}\t{n}\t{outputs}\t{refused}\n", program.hash, program.said)
}

/// A report of the card's times (`crate::cardzones::report`): what each program's forms took in it goes to the sums, the
/// programs' lines into the log and into `<file>.result.tsv`.
pub(crate) fn report(rows: &[(f64, f64, f64, String)]) {
    if !ready() {
        return;
    }
    static REPORTS: AtomicU64 = AtomicU64::new(0);
    let number = REPORTS.fetch_add(1, Relaxed) + 1;
    let mut sums: HashMap<u64, [f64; 2]> = HashMap::new();
    {
        let known = lock(&ROWS);
        for ((base, _), forms) in both(rows) {
            let Some(row) = known.as_ref().and_then(|known| known.get(base)) else { continue };
            if row.pending.load(Relaxed) == 0 && row.without.load(Relaxed) == 0 && let Some([today, adds]) = by_stretch(forms) {
                let sum = sums.entry(row.program.hash).or_default();
                *sum = [sum[0] + today, sum[1] + adds];
            }
        }
    }
    let mut text = "program\tform\tverdict\ttoday_ms\tother_adds_ms\tgive_or_take\treports\toutputs\twithout\n".to_owned();
    let still = |p: &Program| !p.moved.swap(false, Relaxed) && p.runs_both() && p.stands.load(Relaxed);
    let still: HashMap<u64, bool> = programs().iter().map(|p| (p.hash, still(p))).collect();
    for program in programs() {
        let both = still[&program.hash] && program.lead().is_some_and(|lead| still[&lead.hash]);
        if let Some(sum) = sums.get(&program.hash).filter(|_| both) {
            lock(&program.reports).push(*sum);
        }
        text.push_str(&say(program, number));
    }
    if let Some(file) = file()
        && let Err(e) = std::fs::write(format!("{file}.result.tsv"), text)
    {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(error = %e, "{SWITCH}: the results cannot be written beside the file"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_names_programs_and_forms() {
        let text = "\u{feff}# round 1\n0123456789abcdef vodka\n00000000000000aa  {\"sink_lca\":\"Off\"}\r\n\
                    00000000000000bb plain\n00000000000000cc short\n0123456789abcdef plain\n12 vodka\n00000000000000dd {\"a\"\n\
                    00000000000000ee zones\n00000000000000ff with:00000000000000ee\n0000000000000011 with:ee\n";
        let (programs, unread) = parsed(text);
        let forms: Vec<_> = programs.iter().map(|p| (p.0, p.1.clone())).collect();
        assert_eq!(
            forms,
            [
                (0x0123_4567_89ab_cdef, Form::Vodka),
                (0xaa, Form::Lmb(Some("{\"sink_lca\":\"Off\"}".to_owned()))),
                (0xbb, Form::Lmb(None)),
                (0xcc, Form::Short),
                (0xee, Form::Zones),
                (0xff, Form::With(0xee)),
            ]
        );
        assert_eq!(unread, ["0123456789abcdef plain", "12 vodka", "00000000000000dd {\"a\"", "0000000000000011 with:ee"]);
    }

    #[test]
    fn each_two_blocks_have_one_of_each_form_and_programs_do_not_keep_step() {
        let blocks = |hash: u64| (0..2000u64).map(|b| others_turn(hash, b * BLOCK)).collect::<Vec<_>>();
        let (a, b) = (blocks(0x7bde_fdfd_e461_f6e3), blocks(0x7bde_fdfd_e461_f6e4));
        for hash in [0u64, 1, 0x7bde_fdfd_e461_f6e3] {
            assert!(blocks(hash).chunks(2).all(|pair| pair[0] != pair[1]));
            assert!((0..64).all(|f| others_turn(hash, f) == others_turn(hash, f / BLOCK * BLOCK)), "a block is of one form");
        }
        let alike = a.iter().zip(&b).filter(|(a, b)| a == b).count();
        assert!((800..1200).contains(&alike), "two programs in step in {alike} of 2000 blocks");
    }

    #[test]
    fn a_form_is_judged_by_the_time_of_a_stretch() {
        let row = |name: &str, ms: f64, stretches: f64| (ms, stretches, 0.0, name.to_owned());
        let rows = [
            row("compute 1 ~today", 0.30, 3.0),
            row("compute 1 ~other", 0.08, 1.0),
            row("compute 1 ~today (compute queue)", 1.0, 1.0),
            row("compute 2", 5.0, 1.0),
        ];
        let both = both(&rows);
        assert_eq!(both.len(), 2);
        let [today, adds] = by_stretch(both[&("compute 1", "")]).unwrap();
        assert!((today - 0.4).abs() < 1e-9 && (adds + 0.08).abs() < 1e-9, "{today} {adds}");
        assert!(by_stretch(both[&("compute 1", " (compute queue)")]).is_none(), "one form alone says nothing");
    }

    #[test]
    fn a_verdict_needs_the_least_time_the_errors_and_both_halves() {
        let flight = |adds: &[f64]| judged(&adds.iter().map(|&a| [0.5, a]).collect::<Vec<_>>()).3;
        assert_eq!(flight(&[-0.02; 5]), "too few reports");
        assert_eq!(flight(&[-0.021, -0.019, -0.020, -0.022, -0.018, -0.020]), "win");
        assert_eq!(flight(&[0.021, 0.019, 0.020, 0.022, 0.018, 0.020]), "loss");
        assert_eq!(flight(&[-0.004, -0.004, -0.004, -0.004, -0.004, -0.004]), "noise", "too little");
        assert_eq!(flight(&[-0.2, 0.1, -0.1, 0.15, -0.3, 0.2]), "noise", "too unsure");
        assert_eq!(judged(&[]).3, "too few reports");
    }

    #[test]
    fn a_form_is_compared_after_today_s_with_itself_and_dropped_when_it_differs() {
        assert_eq!(step(ITSELF, (9, 0), (0, 0), false), Ok(ITSELF));
        assert_eq!(step(ITSELF, (10, 0), (0, 0), false), Ok(BOTH));
        assert_eq!(step(ITSELF, (10, 0), (0, 0), true), Ok(ITSELF), "group-memory atomics: twice as many");
        assert!(matches!(step(ITSELF, (3, 1), (0, 0), false), Err((false, _))), "nothing can be said of the other form");
        assert_eq!(step(BOTH, (10, 0), (39, 0), false), Ok(BOTH));
        assert!(matches!(step(BOTH, (10, 0), (40, 0), false), Err((false, _))));
        assert!(matches!(step(BOTH, (10, 0), (39, 1), false), Err((true, _))));
    }

    /// The switch's file and `CMAC_CORPUS_DXBC_DIR`, the title's programs as `<name>.dxbc`: which of the file's forms can be
    /// made, each line by itself, and which are the code of another form. As in play with
    /// `CMAC_SHADER_TRANSLATOR=vodka077`.
    #[test]
    #[ignore = "needs the title's programs"]
    fn which_forms_can_be_made() {
        let file = std::env::var(SWITCH).expect(SWITCH);
        let dir = std::env::var("CMAC_CORPUS_DXBC_DIR").expect("CMAC_CORPUS_DXBC_DIR");
        cmac_shader::emit::set_host_nvidia(true);
        crate::shader_replace::open().unwrap();
        let (mut made, mut seen) = (0, 0);
        for line in std::fs::read_to_string(file.trim_start_matches('@')).unwrap().lines() {
            let Some((hash, form, said)) = parsed(line).0.pop() else { continue };
            let Ok(container) = std::fs::read(format!("{dir}/{hash:016x}.dxbc")) else { continue };
            seen += 1;
            let by = |form: &Form| super::super::translation_of(&container, |c| crate::lmb081::other_form(c, form));
            let other = match by(&form) {
                Ok(other) => other,
                Err(why) => {
                    println!("{hash:016x} {said}: {why}");
                    continue;
                }
            };
            made += 1;
            let beside = |name: &str, form: &Form| match by(form) {
                Ok(t) if t.host.dxil == other.host.dxil => format!("the code of {name}"),
                Ok(t) => format!("bindings of {name}: {}", abi_difference(&t, &other).map_or("the same", |field| field)),
                Err(why) => format!("no {name}: {why}"),
            };
            println!("{hash:016x} {said}: {}; {}", beside("vodka", &Form::Vodka), beside("plain", &Form::Lmb(None)));
        }
        println!("{made} of {seen} forms made");
        assert!(made > 0);
    }

    #[test]
    fn nothing_takes_turns_without_the_switch() {
        if std::env::var_os(SWITCH).is_none() {
            assert!(!ready() && programs().is_empty() && !turns_short(0x0123_4567_89ab_cdef));
            frame();
            report(&[]);
        }
    }
}
