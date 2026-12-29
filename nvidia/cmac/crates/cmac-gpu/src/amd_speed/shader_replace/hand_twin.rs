//! Translator plan phase 3 (2026-12-28): `CMAC_AMD_HAND_TWIN=<hash>`, the p05-s3 twin
//! ([`super::p05s3_twin`]) made general: a COMPUTE hand program of `shaders/amd-hand/` (both heaps'
//! builds in `target/shader-replace/amd-hand/`) against its translation, bit for bit on live inputs.
//! Diagnostic only, never for play; AMD only (vendor 0x1002, not read on any other card), off by
//! default.
//!
//! The same machinery as the p05-s3 twin: when the named program's stock compute pipeline is
//! published ([`made`], `pipeline/make.rs`), the hand build's pipeline is made beside it with the
//! plain translation's host interface (`pipeline::abi::twin_sibling`: the same root signature
//! object), never bound for play; B3's shadow check (`crate::tune::check`, armed by this switch
//! through [`check::arm_twin`], never with `CMAC_TUNE` on) then checks one dispatch every
//! [`EVERY`] frames: the original against itself first (a race between groups shows here as
//! "raced"), then the hand build against the original until [`check::PROVED_COMPARES`] compares.
//! Outputs are compared as raw words. The game always goes on with the original's bytes.
//!
//! Stands aside: with `CMAC_TUNE` on, with `CMAC_AMD_P05S3_TWIN` on (one gate, one armed
//! pipeline), and when the program is replaced for play (`CMAC_AMD_HAND` naming it, or a folder's
//! file): the original must be the plain translation. Refuses a hand build that binds what the
//! translation does not declare (so a build with `.views` structure views, which add root views,
//! is refused) or whose unordered views are not a subset of the translation's.
//!
//! **Graphics.** Not covered: B3's draw form (`tune::check::draws`, B3g) checks pixel programs'
//! render targets, but only inside a tuning session ("Tune my PC"), with a variant made by the
//! tuning's graphics maker, and it refuses replacement variants; vertex and mesh outputs
//! (interpolants, primitives) are not captured at all. A graphics twin would need (1) an arm of
//! `draws` by its own switch outside the tuning, like [`check::arm_twin`]; (2) a graphics sibling
//! made from the stock pipeline's full state with the hand pixel code (`inline_v2::graphics_made`'s
//! inputs); (3) the draw check admitting that replacement variant as `draw/check.rs` admits this
//! one; and for vertex/mesh (4) a capture of the stage's outputs, which does not exist. Graphics
//! hand programs are judged by the picture pair (off / on pictures) instead.
//!
//! **Black box.** Event 735 `amd.hand.twin` (the layout of 738 `amd.p05s3.twin`), the meta
//! `amd.hand.twin`. The log line: `hand twin <hash>: <phase>: compares N exact M inexact D raced R
//! lost L scenes S refused F (out k: words w, first f, xor x)`.
//!
//! Cache: NONE. The hand build is not put in the replacements' set.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock};

use mudskipper_blackbox::payload::pack_u32x2;
use windows::core::Interface;

use super::p05s3_twin::{Counts, FirstDiff, PHASE_ENDED, PHASE_HAND, PHASE_OFF, PHASE_SELF, Why, aux, step};
use crate::pipeline::Shader;
use crate::pipeline::abi::Shape;
use crate::pipeline::host::HostPipeline;
use crate::shader_replace::TwinRefusal;
use crate::tune::check::{self, Unchecked, record::OutResult, sites};

pub use super::hand::HAND_TWIN as TWIN;
use super::hand::{EV_HAND_TWIN, HAND};

/// One check every this many frames (the p05-s3 twin's).
pub const EVERY: u64 = super::p05s3_twin::EVERY;
/// The hand build's id in the check's tallies (a replacement, as the p05-s3 twin's).
pub(crate) const VARIANT: u64 = super::p05s3_twin::VARIANT;

static ON: OnceLock<Option<u64>> = OnceLock::new();
static QUEUED: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static ADMITTED: AtomicBool = AtomicBool::new(false);
static PHASE: AtomicU8 = AtomicU8::new(PHASE_OFF);
static STOCK_PSO: AtomicUsize = AtomicUsize::new(0);
static SIBLING: OnceLock<&'static HostPipeline> = OnceLock::new();
static LDS: AtomicBool = AtomicBool::new(false);
static WIDE: AtomicBool = AtomicBool::new(false);
static PSV: AtomicBool = AtomicBool::new(false);
static FIRST: Mutex<[Option<FirstDiff>; 2]> = Mutex::new([None, None]);
static LAST_LINE_US: AtomicU64 = AtomicU64::new(0);
const LINE_GAP_US: u64 = 10_000_000;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The program the twin is asked for (pure): a 16-hex-digit hash on an AMD card; `None` unset,
/// off, any other word, or another card (where the value is not read).
pub fn twin_for(amd: bool, value: impl FnOnce() -> Option<String>) -> Result<Option<u64>, String> {
    if !amd {
        return Ok(None);
    }
    let Some(value) = value() else { return Ok(None) };
    let value = value.trim().trim_matches('"').trim();
    if ["", "0", "off", "false", "no", "none"].iter().any(|w| value.eq_ignore_ascii_case(w)) {
        return Ok(None);
    }
    super::hand::program_hash(value)
        .and_then(|h| u64::from_str_radix(&h, 16).ok())
        .map(Some)
        .ok_or_else(|| format!("`{value}` is not one program hash of 16 hex digits"))
}

/// The program of this run's twin, read once (the card first: never read on another card's).
pub fn program() -> Option<u64> {
    *ON.get_or_init(|| match twin_for(crate::amd_speed::amd(), || std::env::var(TWIN).ok()) {
        Ok(Some(p)) => {
            tracing::info!("{TWIN}: {p:016x} (the hand twin, compute only; AMD cards only)");
            crate::blackbox::note_speed_switch(TWIN, true);
            Some(p)
        }
        Ok(None) => None,
        Err(why) => {
            tracing::warn!("{TWIN} refused, off: {why}");
            None
        }
    })
}

/// Whether the twin is on (this run, an AMD card, a program named).
pub fn on() -> bool {
    program().is_some()
}

/// Whether the twin is armed: one `Acquire` load (false on every run without the switch).
#[inline(always)]
pub fn ready() -> bool {
    READY.load(Acquire)
}

/// Whether a check of packed variant `variant` of `program` is the twin's admitted hand build (pure).
pub(crate) const fn admits(twin: Option<u64>, admitted: bool, program: u64, variant: u64) -> bool {
    matches!(twin, Some(p) if p == program) && admitted && variant == VARIANT
}

/// [`admits`] in this run (`draw/check.rs`, for a replacement variant only).
pub(crate) fn admitted(program: u64, variant: u64) -> bool {
    admits(ON.get().copied().flatten(), ADMITTED.load(Relaxed), program, variant)
}

/// The publish hook (`pipeline/make.rs`): for the named program's first compute pipeline, the hand
/// build's pipeline is queued on the siblings' worker. One load without the switch.
pub(crate) fn made(p: &HostPipeline) {
    let Some(program) = program() else { return };
    if !p.compute || p.stages.len() != 1 {
        return;
    }
    let stage = &p.stages[0];
    if u64::from_str_radix(&stage.shader.hash, 16).ok() != Some(program) || QUEUED.swap(true, Relaxed) {
        return;
    }
    if crate::tune::on() {
        return note(program, Why::TuningOn, 0, "");
    }
    if super::p05s3_twin::on() {
        return note(program, Why::TuningOn, 0, "CMAC_AMD_P05S3_TWIN owns the check");
    }
    if p.raw.is_some() || stage.inline.plan.is_some() || stage.shader.container_len() == 0 || stage.quad || stage.fallback || stage.lean.is_some() {
        return note(program, Why::NotPlain, 0, "");
    }
    if stage.translated().replaced {
        return note(program, Why::Replaced, 0, HAND);
    }
    let pso = p.pso.as_raw() as usize;
    let shape = Arc::new(Shape::of(p));
    let stock = stage.shader.clone();
    let (stock2, shape2) = (stock.clone(), shape.clone());
    let queued = crate::pipeline::side_job(crate::pipeline::SideJob {
        key: format!("hand-twin:{program:016x}"),
        make: Box::new(move || make(program, &stock, &shape, pso)),
        crashed: Box::new(move || note(program, Why::NotMade, 0, "the compiler crashed making it")),
    });
    if !queued {
        let spawned = std::thread::Builder::new().name("hand-twin".to_owned()).spawn(move || make(program, &stock2, &shape2, pso));
        if spawned.is_err() {
            note(program, Why::NotMade, 0, "no thread to make it on");
        }
    }
}

/// Makes the hand build's pipeline and arms the twin (the worker's job).
fn make(program: u64, stock: &Arc<Shader>, shape: &Shape, pso: usize) {
    let root_srvs: Vec<u8> = shape.stages.iter().flat_map(|s| s.root_srvs.iter().map(|&(slot, _)| slot)).collect();
    let verdict = stock
        .with_container(|c| sites::classify_container_with(c, &root_srvs, sites::Rules::P05S3_TWIN))
        .unwrap_or(sites::Sites::No(Unchecked::NotDecoded));
    let lds = match verdict {
        sites::Sites::Yes { lds_atomics, .. } => lds_atomics,
        sites::Sites::No(why) => {
            check::not_checkable_event(program, why, false);
            return note(program, Why::NotCheckable, u64::from(why.code()), why.words());
        }
    };
    let Some(own) = stock.translated() else { return note(program, Why::NotMade, 0, "no translation") };
    let Some(code) = stock.dxil_bytes_for(false, false) else { return note(program, Why::NotMade, 0, "no translation code") };
    let hex = format!("{program:016x}");
    let form = match crate::shader_replace::hand_twin_form(&hex, &own.host, &code) {
        Ok(form) => form,
        Err(TwinRefusal::NoBuild) => return note(program, Why::NoBuild, 0, "not both heaps' compute builds in amd-hand/"),
        Err(TwinRefusal::Refused(why)) => return note(program, Why::Refused, 0, &why),
    };
    let (wide, psv) = (form.wide, form.psv_checked);
    let path = form.path.display().to_string();
    let blake = blake3::hash(&form.bytes).to_hex()[..16].to_owned();
    let pipeline = match crate::pipeline::abi::twin_sibling(stock, shape, form.bytes, "hand twin") {
        Ok(p) => p,
        Err(why) => return note(program, Why::NotMade, 0, &format!("{why:?}")),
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
        return note(program, Why::TuningOn, 0, "");
    }
    PHASE.store(PHASE_SELF, Relaxed);
    READY.store(true, Release);
    let need = if lds { check::TWIN_COMPARES_LDS } else { check::TWIN_COMPARES };
    let text = format!(
        "hand twin {hex}: armed, the original against itself first: {need} compares, then the hand build ({path}, blake3 {blake}, {} heap, views {}) for {}; one check every {EVERY} frames",
        if wide { "2,097,152-slot" } else { "1,000,000-slot" },
        if psv { "held against the translation's PSV0" } else { "held against the host interface" },
        check::PROVED_COMPARES,
    );
    tracing::info!("{text}");
    say(program, PHASE_SELF, Why::Armed, Counts::default(), None, &text);
}

/// [`pick`]'s check for `phase` (pure but for the program).
pub(crate) fn check_for(program: u64, phase: u8, sibling: Option<&'static HostPipeline>, lds_atomics: bool) -> Option<crate::tune::siblings::Check> {
    let ask = |variant, twin| crate::draw::CheckAsk { program, variant, twin, lds_atomics };
    match (phase, sibling) {
        (PHASE_SELF, _) => Some(crate::tune::siblings::Check { sibling: None, ask: ask(0, true) }),
        (PHASE_HAND, Some(s)) => Some(crate::tune::siblings::Check { sibling: Some(s), ask: ask(VARIANT, false) }),
        _ => None,
    }
}

/// Per dispatch of stock pipeline `stock`, once [`ready`] (`draw/inline_bind.rs`).
pub(crate) fn pick(stock: &HostPipeline) -> Option<crate::tune::siblings::Check> {
    let pso = stock.pso.as_raw() as usize;
    if pso != STOCK_PSO.load(Relaxed) || !check::wants(pso) {
        return None;
    }
    let program = program()?;
    let got = check_for(program, PHASE.load(Relaxed), SIBLING.get().copied(), LDS.load(Relaxed));
    if got.is_none() {
        check::refused(Unchecked::Other);
    }
    got
}

/// A check of the program came back (`check::poll`): its first differing output, for the line.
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

/// Once a frame (`host.rs`): the checks in flight read back, the next phase, the window line.
pub(crate) fn frame() {
    if !READY.load(Relaxed) {
        return;
    }
    let Some(program) = program() else { return };
    let _ = check::poll(crate::queue::presented(), crate::sessionwatch::scene());
    let phase = PHASE.load(Relaxed);
    if phase == PHASE_ENDED {
        return;
    }
    let counts = |variant| check::tally(program, variant).map(|t| Counts::of(&t)).unwrap_or_default();
    let (own, hand) = (counts(0), counts(VARIANT));
    let need = if LDS.load(Relaxed) { check::TWIN_COMPARES_LDS } else { check::TWIN_COMPARES };
    let (now, why) = step(phase, own, hand, need);
    let first = lock(&FIRST)[usize::from(phase == PHASE_HAND)];
    let refused: u64 = check::refusals().iter().sum();
    match why {
        Some(why) => {
            PHASE.store(now, Relaxed);
            if now == PHASE_ENDED {
                check::disarm();
                check::close();
            }
            let text = format!("{}; {}", line(program, phase, own, hand, refused, first), words(why));
            if matches!(why, Why::Different | Why::SelfDiffers | Why::Lost) {
                tracing::warn!("{text}");
            } else {
                tracing::info!("{text}");
            }
            say(program, now, why, if phase == PHASE_HAND { hand } else { own }, first, &text);
        }
        None if due() => {
            let text = line(program, phase, own, hand, refused, first);
            tracing::info!("{text}");
            say(program, phase, Why::Armed, if phase == PHASE_HAND { hand } else { own }, first, &text);
        }
        None => {}
    }
}

fn due() -> bool {
    let now = mudskipper_blackbox::now_us();
    let last = LAST_LINE_US.load(Relaxed);
    if last != 0 && now.saturating_sub(last) < LINE_GAP_US {
        return false;
    }
    LAST_LINE_US.store(now.max(1), Relaxed);
    true
}

/// The words of a step (the p05-s3 twin's, with this route's names).
pub(crate) fn words(why: Why) -> &'static str {
    match why {
        Why::NoBuild => "no compute hand build of both heaps in amd-hand/",
        Why::SelfDiffers => "RACED: the original differs from itself, nothing can be judged",
        Why::Different => "INEXACT: the hand build differs from the original",
        Why::Same => "EXACT: the hand build matched the original over every compare",
        why => why.words(),
    }
}

/// The log line of a window (pure): `exact` / `inexact` the hand build's compares, `raced` the
/// original's compares against itself that differed.
pub(crate) fn line(program: u64, phase: u8, own: Counts, hand: Counts, refused: u64, first: Option<FirstDiff>) -> String {
    let what = match phase {
        PHASE_SELF => "the original against itself",
        PHASE_HAND => "the hand build against the original",
        PHASE_ENDED => "ended",
        _ => "not running",
    };
    let out = first.map_or_else(String::new, |f| format!(" (out {}: words {}, first {}, xor {:#010x})", f.out, f.words, f.first, f.xor));
    format!(
        "hand twin {program:016x}: {what}: compares {} exact {} inexact {} raced {} lost {} scenes {} refused {refused}{out}",
        hand.matched + hand.differed,
        hand.matched,
        hand.differed,
        own.differed,
        own.lost + hand.lost,
        own.scenes.max(hand.scenes),
    )
}

/// Event 735's words (pure): the layout of 738's.
pub(crate) fn event_words(program: u64, c: Counts, first: Option<FirstDiff>) -> [u64; 4] {
    let (out, w, f, x) = first.map_or((0, 0, 0, 0), |f| (u64::from(f.out) + 1, u64::from(f.words), f.first & 0xFFFF_FFFF, u64::from(f.xor)));
    [program, pack_u32x2(u64::from(c.matched), u64::from(c.differed)), pack_u32x2(out, w), pack_u32x2(f, x)]
}

fn note(program: u64, why: Why, code: u64, more: &str) {
    let text = if more.is_empty() { words(why).to_owned() } else { format!("{} ({more})", words(why)) };
    let text = format!("hand twin {program:016x}: {text}");
    tracing::warn!("{text}");
    let first = (code != 0).then_some(FirstDiff { out: 0, words: 0, first: code, xor: 0 });
    say(program, PHASE_OFF, why, Counts::default(), first, &text);
}

fn say(program: u64, phase: u8, why: Why, c: Counts, first: Option<FirstDiff>, text: &str) {
    if !mudskipper_blackbox::running() {
        return;
    }
    mudskipper_blackbox::set_meta("amd.hand.twin", text);
    crate::amd_speed::event_note(EV_HAND_TWIN, aux(phase, why, WIDE.load(Relaxed), PSV.load(Relaxed)), event_words(program, c, first), text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_not_read_off_amd() {
        assert_eq!(twin_for(false, || panic!("not read off AMD")), Ok(None));
        assert_eq!(twin_for(true, || None), Ok(None));
        assert_eq!(twin_for(true, || Some("off".to_owned())), Ok(None));
        assert_eq!(twin_for(true, || Some("39F0E9AEB156A61C".to_owned())), Ok(Some(0x39f0_e9ae_b156_a61c)));
        for bad in ["1", "all", "39f0e9ae", "39f0e9aeb156a61c,0873f80dd84a3c5c"] {
            assert!(twin_for(true, || Some(bad.to_owned())).is_err(), "{bad}");
        }
        if std::env::var_os(TWIN).is_none() {
            assert!(!on() && !ready());
            assert!(!admitted(0x39f0_e9ae_b156_a61c, VARIANT));
            results(false, &[OutResult { differing: 3, first: Some(9), xor: 1 }]);
            assert_eq!(*lock(&FIRST), [None, None]);
        }
    }

    #[test]
    fn only_the_named_program_s_hand_build_is_admitted() {
        let p = 0x0873_f80d_d84a_3c5c;
        assert!(admits(Some(p), true, p, VARIANT));
        assert!(!admits(None, true, p, VARIANT));
        assert!(!admits(Some(p), false, p, VARIANT));
        assert!(!admits(Some(p), true, p ^ 1, VARIANT));
        assert!(!admits(Some(p), true, p, 0));
    }

    #[test]
    fn the_checks_come_in_order_for_the_named_program() {
        let p = 0x0873_f80d_d84a_3c5c;
        let own = check_for(p, PHASE_SELF, None, false).unwrap();
        assert!(own.sibling.is_none() && own.ask.twin && own.ask.variant == 0 && own.ask.program == p);
        assert!(check_for(p, PHASE_HAND, None, false).is_none());
        assert!(check_for(p, PHASE_OFF, None, false).is_none() && check_for(p, PHASE_ENDED, None, false).is_none());
    }

    #[test]
    fn the_line_says_exact_inexact_and_raced() {
        let c = |matched, differed| Counts { matched, differed, ..Counts::default() };
        assert_eq!(
            line(0x0873_f80d_d84a_3c5c, PHASE_HAND, c(40, 0), c(120, 1), 4, None),
            "hand twin 0873f80dd84a3c5c: the hand build against the original: compares 121 exact 120 inexact 1 raced 0 lost 0 scenes 0 refused 4"
        );
        assert!(line(1, PHASE_SELF, c(3, 2), c(0, 0), 0, None).contains("raced 2"));
        assert!(words(Why::Same).starts_with("EXACT") && words(Why::Different).starts_with("INEXACT") && words(Why::SelfDiffers).starts_with("RACED"));
        let w = event_words(7, c(5, 1), None);
        assert_eq!((w[0], w[1], w[2]), (7, pack_u32x2(5, 1), 0));
    }
}
