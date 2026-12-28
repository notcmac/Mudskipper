//! p05-s3 (the AMD speed plan, 2026-12-26): `CMAC_AMD_P05S3_TWIN`, the twin of program
//! 39f0e9aeb156a61c's hand build (`shaders/amd-39f0/`, both heaps) against its translation, bit
//! for bit on live inputs. Diagnostic only, never for play; AMD only (vendor 0x1002, not read on
//! any other card), off by default.
//!
//! It reuses B3's shadow check (`crate::tune::check`, the learning plan's §5 B3) with the four
//! changes of the p05-s3 twin study (`research/speed-plan/p05-s3/u-twin.md` §2):
//! 1. the classifier takes a resolved far jump (`s_setpc_b64`) as control flow, and
//! 2. a buffer integer atomic that commutes and returns nothing (no `glc`) as an output traced like
//!    a store, both only with [`sites::Rules::P05S3_TWIN`] (the tuning keeps v1's rules);
//! 3. the check lets the hand build through as a variant ([`admitted`], `draw/check.rs`) only when
//!    it is made beside the plain translation (the program not replaced for play), binds only what
//!    the translation declares, and its unordered views are a subset of the translation's
//!    (`crate::shader_replace::p05s3_twin_form`);
//! 4. it is armed by this switch ([`check::arm_twin`]), not through `CMAC_TUNE` (held on AMD
//!    cards), and stands aside while the tuning runs (one gate, one armed pipeline).
//!
//! **Order.** When 39f0's stock pipeline is published ([`made`], `pipeline/make.rs`), a second
//! pipeline is made from the hand build on the siblings' worker (`pipeline::abi::twin_sibling`:
//! the same host interface, so the same root signature object), never bound for play. Then one
//! dispatch every [`EVERY`] frames is checked ([`pick`], `draw/inline_bind.rs`): first the original
//! against itself ([`check::TWIN_COMPARES_LDS`] compares, as it uses group-memory atomics; this
//! also shows whether the program differs from itself, for example by a race between groups),
//! then the hand build against the original until [`check::PROVED_COMPARES`] compares. Every
//! output is compared as raw words, so -0, NaN payloads and denormals count. The game always goes
//! on with the original's bytes: the picture does not change while the check runs. The scenes are
//! counted and said, not required (a standing run sees one): the Benchmark track gives more.
//!
//! **Black box.** Event 738 `amd.p05s3.twin` (the registry's spare, given to this lane) at each
//! step and every 10 s while it runs; event 867 `tuning_check` of the hand build's checks with its
//! replacement bit (7); the meta `amd.p05s3.twin` with the last line. The log line:
//! `p05s3 twin: <phase>: compares N same M differ D lost L scenes S refused R (out k: words w,
//! first f, xor x)`.
//!
//! **Cost while on** [estimate]: the check's arena (3 x 192 MB of card memory) for the run, and
//! every [`EVERY`]th frame one more dispatch of 39f0 (0.78 ms measured for the original) with the
//! output copies. Off: [`ready`] is one load on the dispatch path and in the frame hook, [`made`]
//! one load at a pipeline's publish; nothing else runs, on any card.
//!
//! Cache: NONE. No translation key moves; the hand build is not put in the replacements' set, so
//! the folder's identity and a warm manifest stay as they are.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};

use mudskipper_blackbox::payload::pack_u32x2;
use windows::core::Interface;

use crate::pipeline::Shader;
use crate::pipeline::abi::Shape;
use crate::pipeline::host::HostPipeline;
use crate::shader_replace::TwinRefusal;
use crate::tune::check::{self, Standing, Unchecked, record::OutResult, sites};

/// The switch: an on word (`1`, `on`, `true`, `yes`) on an AMD card.
pub const TWIN: &str = "CMAC_AMD_P05S3_TWIN";
/// The play switch of the same hand build (the plumbing's): with it on the original is the
/// replacement, not the plain translation, and the twin stands aside ([`Why::Replaced`]).
pub const HAND: &str = "CMAC_AMD_39F0_HAND";
/// The program (the screen probes' ray activation pass).
pub const PROGRAM: u64 = 0x39f0_e9ae_b156_a61c;
pub const PROGRAM_HEX: &str = "39f0e9aeb156a61c";
/// Black-box code (the registry's spare 738, `reserved_events::SPEED_PLAN`).
pub const EV_P05S3_TWIN: u16 = 738;
/// One check every this many frames: 200 compares in about 40 s at 50 frames a second, so the
/// whole twin fits a standing run of 2 minutes [estimate].
pub const EVERY: u64 = 10;
/// The hand build's id in the check's tallies (`VariantId { replacement: 1 }`, packed).
pub(crate) const VARIANT: u64 = crate::tune::VariantId { knobs: 0, replacement: 1, constants: 0, spare: 0 }.pack();

/// The twin's phases (event 738's `aux` bits 0-1).
pub const PHASE_OFF: u8 = 0;
pub const PHASE_SELF: u8 = 1;
pub const PHASE_HAND: u8 = 2;
pub const PHASE_ENDED: u8 = 3;

/// Why the twin is where it is (event 738's `aux` bits 2-5).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Why {
    /// Armed: the original against itself first.
    Armed = 1,
    /// The tuning (`CMAC_TUNE`) is on: it owns the check's gate.
    TuningOn = 2,
    /// The program is replaced for play ([`HAND`] or a folder's file): the original is not the
    /// plain translation.
    Replaced = 3,
    /// The stock pipeline is not a plain one (raw, inline, quad, fallback, lean form).
    NotPlain = 4,
    /// The classifier refused the program (its code in the event's first difference word).
    NotCheckable = 5,
    /// Not both heaps' hand builds in the folder.
    NoBuild = 6,
    /// The hand build does not load, or binds what the translation does not.
    Refused = 7,
    /// Its pipeline was not made (the host, the root signature, the layout).
    NotMade = 8,
    /// The original differed from itself: nothing can be judged.
    SelfDiffers = 9,
    /// The hand build differed from the original.
    Different = 10,
    /// The hand build matched the original over every compare.
    Same = 11,
    /// Too many checks never came back.
    Lost = 12,
    /// The original matched itself: the hand build next.
    SelfSame = 13,
}

impl Why {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn words(self) -> &'static str {
        match self {
            Why::Armed => "armed, the original against itself first",
            Why::TuningOn => "stands aside: the tuning (CMAC_TUNE) owns the check",
            Why::Replaced => "stands aside: the program is replaced for play, the original is not the plain translation",
            Why::NotPlain => "stands aside: the stock pipeline is not a plain one",
            Why::NotCheckable => "the program is not checkable",
            Why::NoBuild => "no hand build of both heaps in amd-39f0/",
            Why::Refused => "the hand build is refused",
            Why::NotMade => "the hand build's pipeline was not made",
            Why::SelfDiffers => "the original differs from itself",
            Why::Different => "the hand build DIFFERS from the original",
            Why::Same => "the hand build matched the original",
            Why::Lost => "too many checks lost",
            Why::SelfSame => "the original matched itself, the hand build next",
        }
    }
}

static ON: OnceLock<bool> = OnceLock::new();
static QUEUED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static ADMITTED: AtomicBool = AtomicBool::new(false);
static PHASE: AtomicU8 = AtomicU8::new(PHASE_OFF);
static STOCK_PSO: AtomicUsize = AtomicUsize::new(0);
static SIBLING: OnceLock<&'static HostPipeline> = OnceLock::new();
static LDS: AtomicBool = AtomicBool::new(false);
static WIDE: AtomicBool = AtomicBool::new(false);
static PSV: AtomicBool = AtomicBool::new(false);
/// The first difference of each phase (the original against itself, the hand build).
static FIRST: Mutex<[Option<FirstDiff>; 2]> = Mutex::new([None, None]);
/// The last window line (`bb::now_us`).
static LAST_LINE_US: AtomicU64 = AtomicU64::new(0);
const LINE_GAP_US: u64 = 10_000_000;

/// The first differing output of a check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct FirstDiff {
    pub(crate) out: u32,
    pub(crate) words: u32,
    pub(crate) first: u64,
    pub(crate) xor: u32,
}

/// A tally's counts, as the twin reads them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Counts {
    pub(crate) matched: u32,
    pub(crate) differed: u32,
    pub(crate) lost: u32,
    pub(crate) scenes: u32,
    /// Lost too often to judge ([`Unchecked::Lost`]).
    pub(crate) lost_out: bool,
}

impl Counts {
    pub(crate) fn of(t: &check::Tally) -> Self {
        Counts {
            matched: t.matched,
            differed: t.differed,
            lost: t.lost,
            scenes: t.scenes(),
            lost_out: t.standing() == Standing::Unchecked(Unchecked::Lost),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the twin is on: asked for (`asked`, read only here) and an AMD card. Pure.
pub fn twin_for(amd: bool, asked: impl FnOnce() -> bool) -> bool {
    amd && asked()
}

/// [`twin_for`] of this run, read once (the card first: never read on another card's).
pub fn on() -> bool {
    *ON.get_or_init(|| twin_for(crate::amd_speed::amd(), || crate::amd_speed::switch(TWIN)))
}

/// Whether the twin is armed: one `Acquire` load (false on every run without the switch).
#[inline(always)]
pub fn ready() -> bool {
    READY.load(Acquire)
}

/// Whether a check of packed variant `variant` of `program` is the twin's admitted hand build.
pub(crate) const fn admits(on: bool, admitted: bool, program: u64, variant: u64) -> bool {
    on && admitted && program == PROGRAM && variant == VARIANT
}

/// [`admits`] in this run (`draw/check.rs`, for a replacement variant only).
pub(crate) fn admitted(program: u64, variant: u64) -> bool {
    admits(on(), ADMITTED.load(Relaxed), program, variant)
}

/// The publish hook (`pipeline/make.rs`, after the tuning's): for 39f0's first compute pipeline,
/// the hand build's pipeline is queued on the siblings' worker (or a thread of its own once the
/// worker takes no more). One load without the switch.
pub(crate) fn made(p: &HostPipeline) {
    if !on() {
        return;
    }
    if !p.compute || p.stages.len() != 1 {
        return;
    }
    let stage = &p.stages[0];
    if u64::from_str_radix(&stage.shader.hash, 16).ok() != Some(PROGRAM) || QUEUED.swap(true, Relaxed) {
        return;
    }
    if crate::tune::on() {
        return note(Why::TuningOn, 0, "");
    }
    if p.raw.is_some() || stage.inline.plan.is_some() || stage.shader.container_len() == 0 || stage.quad || stage.fallback || stage.lean.is_some() {
        return note(Why::NotPlain, 0, "");
    }
    if stage.translated().replaced {
        return note(Why::Replaced, 0, HAND);
    }
    let pso = p.pso.as_raw() as usize;
    let shape = Arc::new(Shape::of(p));
    let stock = stage.shader.clone();
    let (stock2, shape2) = (stock.clone(), shape.clone());
    let queued = crate::pipeline::side_job(crate::pipeline::SideJob {
        key: format!("p05s3-twin:{PROGRAM_HEX}"),
        make: Box::new(move || make(&stock, &shape, pso)),
        crashed: Box::new(|| note(Why::NotMade, 0, "the compiler crashed making it")),
    });
    if !queued {
        // (The siblings' worker takes no more after the fence before the world: once, on a thread
        // of its own.)
        let spawned = std::thread::Builder::new().name("p05s3-twin".to_owned()).spawn(move || make(&stock2, &shape2, pso));
        if spawned.is_err() {
            note(Why::NotMade, 0, "no thread to make it on");
        }
    }
}

/// Makes the hand build's pipeline and arms the twin (the worker's job).
fn make(stock: &Arc<Shader>, shape: &Shape, pso: usize) {
    // The classifier with the twin's rules, on the console program.
    let root_srvs: Vec<u8> = shape.stages.iter().flat_map(|s| s.root_srvs.iter().map(|&(slot, _)| slot)).collect();
    let verdict = stock
        .with_container(|c| sites::classify_container_with(c, &root_srvs, sites::Rules::P05S3_TWIN))
        .unwrap_or(sites::Sites::No(Unchecked::NotDecoded));
    let lds = match verdict {
        sites::Sites::Yes { lds_atomics, .. } => lds_atomics,
        sites::Sites::No(why) => {
            check::not_checkable_event(PROGRAM, why, false);
            return note(Why::NotCheckable, u64::from(why.code()), why.words());
        }
    };
    let Some(own) = stock.translated() else { return note(Why::NotMade, 0, "no translation") };
    let Some(code) = stock.dxil_bytes_for(false, false) else { return note(Why::NotMade, 0, "no translation code") };
    let form = match crate::shader_replace::p05s3_twin_form(PROGRAM_HEX, &own.host, &code) {
        Ok(form) => form,
        Err(TwinRefusal::NoBuild) => return note(Why::NoBuild, 0, ""),
        Err(TwinRefusal::Refused(why)) => return note(Why::Refused, 0, &why),
    };
    let (wide, psv) = (form.wide, form.psv_checked);
    let path = form.path.display().to_string();
    let blake = blake3::hash(&form.bytes).to_hex()[..16].to_owned();
    let pipeline = match crate::pipeline::abi::twin_sibling(stock, shape, form.bytes, "p05s3 twin") {
        Ok(p) => p,
        Err(why) => return note(Why::NotMade, 0, &format!("{why:?}")),
    };
    if SIBLING.set(Box::leak(Box::new(pipeline))).is_err() {
        return;
    }
    LDS.store(lds, Relaxed);
    WIDE.store(wide, Relaxed);
    PSV.store(psv, Relaxed);
    ADMITTED.store(true, Relaxed);
    STOCK_PSO.store(pso, Relaxed);
    if !check::arm_twin(pso, EVERY) {
        ADMITTED.store(false, Relaxed);
        return note(Why::TuningOn, 0, "");
    }
    PHASE.store(PHASE_SELF, Relaxed);
    READY.store(true, Release);
    let need = if lds { check::TWIN_COMPARES_LDS } else { check::TWIN_COMPARES };
    let text = format!(
        "{}: {need} compares, then the hand build ({path}, blake3 {blake}, {} heap, views {}) for {}; one check every {EVERY} frames",
        Why::Armed.words(),
        if wide { "2,097,152-slot" } else { "1,000,000-slot" },
        if psv { "held against the translation's PSV0" } else { "held against the host interface" },
        check::PROVED_COMPARES,
    );
    tracing::info!("p05s3 twin: {text}");
    say(PHASE_SELF, Why::Armed, Counts::default(), None, &text);
}

/// [`pick`]'s check for `phase`, `sibling` the hand build's pipeline: the original against
/// itself, then the hand build; none in another phase.
pub(crate) fn check_for(phase: u8, sibling: Option<&'static HostPipeline>, lds_atomics: bool) -> Option<crate::tune::siblings::Check> {
    let ask = |variant, twin| crate::draw::CheckAsk { program: PROGRAM, variant, twin, lds_atomics };
    match (phase, sibling) {
        (PHASE_SELF, _) => Some(crate::tune::siblings::Check { sibling: None, ask: ask(0, true) }),
        (PHASE_HAND, Some(s)) => Some(crate::tune::siblings::Check { sibling: Some(s), ask: ask(VARIANT, false) }),
        _ => None,
    }
}

/// Per dispatch of stock pipeline `stock`, once [`ready`] (`draw/inline_bind.rs`): the twin's
/// check where this is the armed pipeline and the check's gate says so.
pub(crate) fn pick(stock: &HostPipeline) -> Option<crate::tune::siblings::Check> {
    let pso = stock.pso.as_raw() as usize;
    if pso != STOCK_PSO.load(Relaxed) || !check::wants(pso) {
        return None;
    }
    let got = check_for(PHASE.load(Relaxed), SIBLING.get().copied(), LDS.load(Relaxed));
    if got.is_none() {
        // (The gate's `true` is followed by a refusal, so the next check may start.)
        check::refused(Unchecked::Other);
    }
    got
}

/// A check of 39f0 came back (`check::poll`): its first differing output, if any, for the line.
pub(crate) fn results(twin: bool, results: &[OutResult]) {
    if !READY.load(Relaxed) {
        return;
    }
    let Some((out, r)) = results.iter().enumerate().find(|(_, r)| r.differing != 0) else { return };
    let mut first = lock(&FIRST);
    let slot = &mut first[usize::from(!twin)];
    if slot.is_none() {
        *slot = Some(FirstDiff { out: out as u32, words: r.differing, first: r.first.unwrap_or(0), xor: r.xor });
    }
}

/// The next phase from `phase`, with the original's counts `own` and the hand build's `hand`
/// (`need`: the original's compares against itself), and why, when it moves.
pub(crate) fn step(phase: u8, own: Counts, hand: Counts, need: u32) -> (u8, Option<Why>) {
    match phase {
        PHASE_SELF if own.differed > 0 => (PHASE_ENDED, Some(Why::SelfDiffers)),
        PHASE_SELF if own.lost_out => (PHASE_ENDED, Some(Why::Lost)),
        PHASE_SELF if own.matched >= need => (PHASE_HAND, Some(Why::SelfSame)),
        PHASE_HAND if hand.differed > 0 => (PHASE_ENDED, Some(Why::Different)),
        PHASE_HAND if hand.lost_out => (PHASE_ENDED, Some(Why::Lost)),
        PHASE_HAND if hand.matched >= check::PROVED_COMPARES => (PHASE_ENDED, Some(Why::Same)),
        p => (p, None),
    }
}

/// Once a frame (`host.rs`, after the tuning's): the checks in flight read back, the next phase,
/// the window line. One load without the switch.
pub(crate) fn frame() {
    if !READY.load(Relaxed) {
        return;
    }
    // (The tuning is off while the twin runs: this is the only reader of the checks in flight.)
    let _ = check::poll(crate::queue::presented(), crate::sessionwatch::scene());
    let phase = PHASE.load(Relaxed);
    if phase == PHASE_ENDED {
        return;
    }
    let counts = |variant| check::tally(PROGRAM, variant).map(|t| Counts::of(&t)).unwrap_or_default();
    let (own, hand) = (counts(0), counts(VARIANT));
    let need = if LDS.load(Relaxed) { check::TWIN_COMPARES_LDS } else { check::TWIN_COMPARES };
    let (now, why) = step(phase, own, hand, need);
    // (The phase that ran until now: its counts and its first difference.)
    let shown = if phase == PHASE_HAND { hand } else { own };
    let first = lock(&FIRST)[usize::from(phase == PHASE_HAND)];
    match why {
        Some(why) => {
            PHASE.store(now, Relaxed);
            if now == PHASE_ENDED {
                check::disarm();
                // (The arena goes once nothing in flight can use it.)
                check::close();
            }
            let text = line(phase_words(phase), shown, refused(), first);
            if matches!(why, Why::Different | Why::SelfDiffers | Why::Lost) {
                tracing::warn!("{text}; {}", why.words());
            } else {
                tracing::info!("{text}; {}", why.words());
            }
            say(now, why, shown, first, &text);
        }
        None if due() => {
            let text = line(phase_words(phase), shown, refused(), first);
            tracing::info!("{text}");
            say(phase, Why::Armed, shown, first, &text);
        }
        None => {}
    }
}

/// The window is due (every [`LINE_GAP_US`]).
fn due() -> bool {
    let now = mudskipper_blackbox::now_us();
    let last = LAST_LINE_US.load(Relaxed);
    if last != 0 && now.saturating_sub(last) < LINE_GAP_US {
        return false;
    }
    LAST_LINE_US.store(now.max(1), Relaxed);
    true
}

/// The checks refused before anything was recorded, in all (the session's, which only the twin
/// uses while it runs).
fn refused() -> u64 {
    check::refusals().iter().sum()
}

fn phase_words(phase: u8) -> &'static str {
    match phase {
        PHASE_SELF => "the original against itself",
        PHASE_HAND => "the hand build against the original",
        PHASE_ENDED => "ended",
        _ => "not running",
    }
}

/// The log line of a window (pure).
pub(crate) fn line(what: &str, c: Counts, refused: u64, first: Option<FirstDiff>) -> String {
    let out = first.map_or_else(String::new, |f| format!(" (out {}: words {}, first {}, xor {:#010x})", f.out, f.words, f.first, f.xor));
    format!(
        "p05s3 twin: {what}: compares {} same {} differ {} lost {} scenes {} refused {refused}{out}",
        c.matched + c.differed,
        c.matched,
        c.differed,
        c.lost,
        c.scenes,
    )
}

/// Event 738's `aux` (pure): the phase, why, the wide heap's build, the views held against PSV0.
pub(crate) const fn aux(phase: u8, why: Why, wide: bool, psv: bool) -> u16 {
    (phase as u16 & 3) | (why.code() as u16 & 15) << 2 | (wide as u16) << 6 | (psv as u16) << 7
}

/// Event 738's words (pure).
pub(crate) fn words(c: Counts, first: Option<FirstDiff>) -> [u64; 4] {
    let (out, w, f, x) = first.map_or((0, 0, 0, 0), |f| (u64::from(f.out) + 1, u64::from(f.words), f.first & 0xFFFF_FFFF, u64::from(f.xor)));
    [PROGRAM, pack_u32x2(u64::from(c.matched), u64::from(c.differed)), pack_u32x2(out, w), pack_u32x2(f, x)]
}

/// A setup step that keeps the twin from running: the log, the meta, event 738 (phase 0).
fn note(why: Why, code: u64, more: &str) {
    let text = if more.is_empty() { why.words().to_owned() } else { format!("{} ({more})", why.words()) };
    tracing::warn!("p05s3 twin: {text}");
    let first = (code != 0).then_some(FirstDiff { out: 0, words: 0, first: code, xor: 0 });
    say(PHASE_OFF, why, Counts::default(), first, &text);
}

/// Event 738 and the meta `amd.p05s3.twin` (nothing without the black box).
fn say(phase: u8, why: Why, c: Counts, first: Option<FirstDiff>, text: &str) {
    if !mudskipper_blackbox::running() {
        return;
    }
    mudskipper_blackbox::set_meta("amd.p05s3.twin", text);
    let note = format!("{text}; lost {} refused {}", c.lost, refused());
    crate::amd_speed::event_note(EV_P05S3_TWIN, aux(phase, why, WIDE.load(Relaxed), PSV.load(Relaxed)), words(c, first), &note);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off by default; not read off AMD.
    #[test]
    fn off_by_default_and_not_read_off_amd() {
        assert!(!twin_for(false, || panic!("not read off AMD")));
        assert!(twin_for(true, || true) && !twin_for(true, || false));
        if std::env::var_os(TWIN).is_none() {
            assert!(!on());
            assert!(!ready());
            // Nothing admitted, nothing picked, nothing kept.
            assert!(!admitted(PROGRAM, VARIANT));
            results(false, &[OutResult { differing: 3, first: Some(9), xor: 1 }]);
            assert_eq!(*lock(&FIRST), [None, None]);
        }
        assert!(TWIN.starts_with(crate::amd_speed::PREFIX) && HAND.starts_with(crate::amd_speed::PREFIX));
    }

    /// The event code is the registry's spare 738, named in the black box's table.
    #[test]
    fn the_event_is_the_registry_spare_738() {
        use mudskipper_blackbox::schema::{EventKind, reserved_events::speed_plan_lane};
        assert!(crate::amd_speed::plan_code(EV_P05S3_TWIN));
        assert_eq!(speed_plan_lane(EV_P05S3_TWIN), Some("speed plan: registry (spare)"));
        assert_eq!(EventKind::from_code(EV_P05S3_TWIN).map(EventKind::name), Some("amd.p05s3.twin"));
        // Not one of the shader-replace lane's own (772-779, the play switch's 778 among them).
        assert!(!(772..780).contains(&EV_P05S3_TWIN));
    }

    /// The hand build's variant id: a replacement, nothing else, never the original.
    #[test]
    fn the_variant_is_a_replacement_and_only_it_is_admitted() {
        let v = crate::tune::VariantId::unpack(VARIANT);
        assert_eq!((v.knobs, v.replacement, v.constants, v.spare), (0, 1, 0, 0));
        assert!(admits(true, true, PROGRAM, VARIANT));
        assert!(!admits(false, true, PROGRAM, VARIANT), "switch off");
        assert!(!admits(true, false, PROGRAM, VARIANT), "not made");
        assert!(!admits(true, true, PROGRAM ^ 1, VARIANT), "another program");
        assert!(!admits(true, true, PROGRAM, 0), "the original");
        assert!(!admits(true, true, PROGRAM, crate::tune::VariantId { replacement: 2, ..crate::tune::VariantId::ORIGINAL }.pack()));
        assert_eq!(PROGRAM_HEX, format!("{PROGRAM:016x}"));
    }

    /// The original against itself first, the hand build only after; nothing in another phase.
    #[test]
    fn the_checks_come_in_order() {
        let own = check_for(PHASE_SELF, None, true).unwrap();
        assert!(own.sibling.is_none() && own.ask.twin && own.ask.variant == 0 && own.ask.lds_atomics && own.ask.program == PROGRAM);
        assert!(check_for(PHASE_HAND, None, true).is_none(), "no hand build made");
        assert!(check_for(PHASE_OFF, None, false).is_none());
        assert!(check_for(PHASE_ENDED, None, false).is_none());
    }

    /// The phases: self-twin clean moves on at `need` compares; one difference ends it; the hand
    /// build ends at 200 equal compares or one difference; lost checks end it.
    #[test]
    fn the_phases_step() {
        let c = |matched, differed| Counts { matched, differed, ..Counts::default() };
        let none = Counts::default();
        assert_eq!(step(PHASE_SELF, c(39, 0), none, 40), (PHASE_SELF, None));
        assert_eq!(step(PHASE_SELF, c(40, 0), none, 40), (PHASE_HAND, Some(Why::SelfSame)));
        assert_eq!(step(PHASE_SELF, c(40, 1), none, 40), (PHASE_ENDED, Some(Why::SelfDiffers)));
        assert_eq!(step(PHASE_SELF, Counts { lost_out: true, ..none }, none, 40), (PHASE_ENDED, Some(Why::Lost)));
        assert_eq!(step(PHASE_HAND, c(40, 0), c(199, 0), 40), (PHASE_HAND, None));
        assert_eq!(step(PHASE_HAND, c(40, 0), c(200, 0), 40), (PHASE_ENDED, Some(Why::Same)));
        assert_eq!(step(PHASE_HAND, c(40, 0), c(12, 1), 40), (PHASE_ENDED, Some(Why::Different)));
        assert_eq!(step(PHASE_HAND, c(40, 0), Counts { lost_out: true, ..none }, 40), (PHASE_ENDED, Some(Why::Lost)));
        assert_eq!(step(PHASE_ENDED, c(0, 9), c(0, 9), 40), (PHASE_ENDED, None));
        assert_eq!(step(PHASE_OFF, c(99, 0), none, 40), (PHASE_OFF, None));
    }

    /// The event's layout and the line.
    #[test]
    fn the_event_and_the_line() {
        assert_eq!(aux(PHASE_HAND, Why::Different, true, false), 2 | 10 << 2 | 1 << 6);
        assert_eq!(aux(PHASE_ENDED, Why::SelfSame, false, true), 3 | 13 << 2 | 1 << 7);
        // The note bit (15) and the draw bit (14) stay free.
        assert_eq!(aux(3, Why::SelfSame, true, true) & 0xC000, 0);
        let c = Counts { matched: 120, differed: 1, lost: 2, scenes: 1, lost_out: false };
        let f = FirstDiff { out: 2, words: 7, first: 0x1_0000_0005, xor: 0x8000_0000 };
        let w = words(c, Some(f));
        assert_eq!(w[0], PROGRAM);
        assert_eq!(w[1], pack_u32x2(120, 1));
        assert_eq!(w[2], pack_u32x2(3, 7));
        assert_eq!(w[3], pack_u32x2(5, 0x8000_0000));
        assert_eq!(words(c, None)[2], 0);
        assert_eq!(
            line("the hand build against the original", c, 4, Some(f)),
            "p05s3 twin: the hand build against the original: compares 121 same 120 differ 1 lost 2 scenes 1 refused 4 \
             (out 2: words 7, first 4294967301, xor 0x80000000)"
        );
        assert_eq!(line("x", Counts::default(), 0, None), "p05s3 twin: x: compares 0 same 0 differ 0 lost 0 scenes 0 refused 0");
        for why in [Why::Armed, Why::TuningOn, Why::Replaced, Why::NotPlain, Why::NotCheckable, Why::NoBuild, Why::Refused, Why::NotMade, Why::SelfDiffers, Why::Different, Why::Same, Why::Lost, Why::SelfSame] {
            assert!(why.code() < 16 && !why.words().is_empty());
        }
    }
}
