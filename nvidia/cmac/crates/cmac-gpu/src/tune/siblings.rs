//! B2: up to four versions of one program (the learning plan's §5 B2, design-b2, review B §3;
//! 2026-12-23), and the glue that runs B3's check and B4's duel on them in play.
//!
//! **Before the world.** [`start`] at the host device registers B1's default candidates and B2's
//! dispatch counter with [`crate::tune`], opens the run's tuning ([`crate::tune::open`]) and takes
//! its plan ([`crate::tune::chosen`]): each program's adopted variant, and while tuning the next
//! to try of at most [`TUNING_PROGRAMS`] hot programs, [`MOST_SIBLINGS`] a program,
//! [`MOST_PROGRAMS`] in all. When a compute pipeline of a planned program is published
//! ([`made`], `pipeline/make.rs`'s publish hook), its siblings are queued as a low-priority job
//! kind under the compiler guard (`pipeline::make::side_job`): B3's classifier first (a program
//! it cannot check is never tuned), then B1's translation (`pipeline::abi::tuned_sibling`), the
//! ABI and pipeline checks (`rr`, hair resolve, Beer RR, the root signature, the views), and B5's
//! DXIL rule ([`crate::tune::made`]). The end marker names each variant before its compile
//! ([`crate::tune::making`]). At the fence before the world ([`close_preparation`]) nothing more
//! is made: what is not made by then is late (B5 counts it), the adopted variants that the one
//! gate allows ([`crate::tune::may_run_live`] with `Chosen`) become their program's slot, and
//! event 876 tells what was made and refused.
//!
//! **Per dispatch** ([`pick`], from `draw/inline_bind.rs`): slot 0 is exactly what runs today
//! (Beer RR's choice, then inline_v2's, then the stock pipeline), so "off" and "original" are
//! v2.2.1's. With no sibling made in the run ([`ready`] false, every run with the tuning off) the
//! cost is one `Acquire` load. With siblings: a binary search over at most 24 pipeline addresses,
//! then for the program under test ([`crate::tune::ACTIVE`]) the check's gate
//! ([`check::wants`]), the duel's ticket or the confirmation's, else the program's slot.
//!
//! **Each second** ([`second`], after `tune::second` in `host.rs`): the scheduler's armed program
//! is checked (twin check first, then the variant, one shadow check every
//! [`crate::tune::check_every`] frames), dueled once it may duel (an A/A check against the
//! original itself first, once a run, then the real duel with B3's tripwire for a variant proved
//! only in this run), and in "Tune my PC" the winners are confirmed as a whole frame. With nothing
//! armed, the duel's listing mode gives the hot list ([`crate::tune::hot`]). **Each frame**
//! ([`frame`]): the duel's frame, and the checks in flight read back into B5's verdicts.
//!
//! What a variant needs to run for real is [`crate::tune::may_run_live`]: checked at each duel's
//! and confirmation's start (`cardzones::duel`) and for each choice at the fence. Never in play:
//! a `Won` variant without "Tune my PC"'s confirmation (the owner's Q4).
//!
//! Black box: 876 `tune_siblings` (at the fence), 877 `tune_slot` (each slot change), the meta
//! `shader.tune.siblings`.
//!
//! Cache: NONE. No translator code (B1's tuned translations are its own keys); nothing here moves
//! a key on either card maker. No switch of its own: `CMAC_TUNE`'s part (`crate::tune::on`), held
//! on every card until Gate B; with it off nothing here is planned, queued, made or asked.
//! 2026-12-25 (the cut plan's X4b): `CMAC_TUNE_FORCE` (`super::forced`, unset by default) plans
//! forced programs on an AMD card with or without `CMAC_TUNE`: one sibling each, made without the
//! tuning's records, bound from the first frame ([`make_forced`], [`close_preparation`], [`pick`]).
//! 2026-12-25 (X5): a forced pixel program too, through B2g's graphics arm ([`made_draw`],
//! [`make_draw`], [`pick_draw`]) with or without `CMAC_TUNE_DRAWS`.
//!
//! Not in v1 (design-b2 §4, review B §3.7): folder (`replacement`) recipes, indirect dispatches
//! (they run the original), and a tuned translation kept in the shader cache (made again at each
//! start, on the siblings' worker).
//!
//! **Pixel programs (B2g, the plan's §5b, design-px §3; 2026-12-23).** With `CMAC_TUNE_DRAWS`
//! (`crate::new_work::tune_draws`, held on every card until Gate B-px; nothing without
//! `CMAC_TUNE`) the publish hook's graphics arm ([`made`]) takes a planned pixel program's graphics
//! pipelines, at most [`MOST_DRAW_PIPELINES`] a program: each sibling is the stock vertex stage and
//! graphics state with only the pixel stage tuned (`pipeline/make.rs`'s [`DrawMaker`]), one variant
//! translation per sibling and one pipeline per stock pipeline. B2g's identity rows ([`DrawRow`])
//! refuse a pipeline at the hook (mesh, Beer RR, quad mask, tiles, inline forms, lean forms, other
//! stages) and a variant after its translation ([`signature_row`]: the input and output
//! signatures and the shader flags byte-equal) and its build ([`draw_row`]: the root signature
//! object, the views, rectangles, vertex slots, samples, sample mask). Per draw ([`pick_draw`],
//! from `draw/inline_bind.rs`'s `pick_pair`): what runs today unless the program's slot or its
//! test says otherwise, and never over an inline_v2 pair (counted once a pipeline). Black box: the
//! rows go into event 876's lanes and the meta `shader.tune.draws` ([`draw_refusals`]). The
//! checks and duels on draws (B3g, B4g) are wave 5's other lane.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use mudskipper_blackbox::{self as bb, payload::learning as ev};
use windows::core::Interface;

use super::check::{self, Standing, Unchecked};
use super::{Arm, LiveUse, Ticket, VariantId, Verdict};
use crate::cardzones::duel;
use crate::pipeline::abi::{self, Shape};
use crate::pipeline::host::{GraphicsState, HostPipeline};
use crate::pipeline::{PipelineKey, Shader};

/// Programs with siblings in a run (the hot list's length).
pub(crate) const MOST_PROGRAMS: usize = 24;
/// Siblings of one program (with the original, four versions). "Tune my PC" asks up to
/// [`SESSION_EACH`] candidates of a program with none adopted or won, fewer beside those
/// (2026-12-24: 4, for three candidates and a winner, made a slot 4 the duel refuses, so the
/// scheduler stayed armed on it all run; back to 3, held to [`DUEL_SLOTS`]).
pub(crate) const MOST_SIBLINGS: usize = 3;
/// The sibling slots `cardzones::duel` judges: `refusal` and `confirm_start` take 1..=3 and
/// events 879 / 880 carry the slot in two bits. A plan's slot past them is never duelled.
const DUEL_SLOTS: usize = 3;
const _: () = assert!(MOST_SIBLINGS == DUEL_SLOTS, "every sibling slot must be one the duel takes");
/// Programs with candidates under test in one run of quiet tuning (`CMAC_TUNE=1`; the rest
/// carry only their choice).
pub(crate) const TUNING_PROGRAMS: usize = 4;
/// "Tune my PC" (2026-12-24): the hot programs with candidates, the candidates each, and in all.
///
/// Sized from what one run of the session can judge. A run is one flight of the session's track
/// (about 11 minutes with the load; "Tune my PC" flies it twice), so about 540 s of work once
/// the 10 s steady gate ([`super::sched::STEADY_S`]) and the scene breaks are taken out. A
/// variant that passes takes its proof, [`super::PROOF_COMPARES`] compares at one checked
/// dispatch every [`super::sched::CHECK_EVERY_SESSION`] frames (800 frames, about 13 s at
/// 60 fps), then its duel, 43 quads of four [`crate::cardzones::duel::BLOCK`]-frame blocks
/// (1,376 frames, about 23 s; up to twice that with the one extension, and out after 12 quads
/// when clearly slower). Less the run's one A/A check (a duel) and the whole-frame confirmation
/// (another, about 25 s), that is 12 or so variants a run, more when some differ or lose early,
/// fewer below 60 fps: about [`SESSION_SIBLINGS`] over the session's two flights. A candidate
/// not reached is made again in the next run (siblings are not kept), so planning a little over
/// one run's work costs only its making on the siblings' worker before the world (one
/// translation and one pipeline each, under a second for most, and what is not made by the
/// fence is counted late). The scheduler takes the programs in the hot list's order and each
/// program's candidates in turn, so the heaviest are judged first; [`SESSION_EACH`] spreads the
/// session over the top 8 to [`SESSION_PROGRAMS`] programs instead of four, and the next
/// flight plans each program's next three (a verdict settled is never asked again).
pub(crate) const SESSION_PROGRAMS: usize = 10;
pub(crate) const SESSION_EACH: usize = 3;
pub(crate) const SESSION_SIBLINGS: usize = 24;
/// Sibling pipelines in a run, all programs: the session's [`SESSION_SIBLINGS`] compute
/// siblings, and a pixel program's sibling takes one a graphics pipeline
/// ([`MOST_DRAW_PIPELINES`]), with room for the adopted and won ones (2026-12-24; was 96 for 4
/// programs of 3). [`ROOM`] still stops the making short of the commit limit.
const MOST_PSOS: u32 = 128;
/// Windows' commit headroom a sibling's making leaves (as `inline_v2::pairs`).
const ROOM: u64 = 8 << 30;
/// The listing's sums go to the hot list this often (seconds).
const LISTING_TAKE_S: u32 = 10;
/// A check session's card objects go after this many seconds with nothing checked.
const CLOSE_AFTER_S: u32 = 3;

/// What B2 may do with a sibling (B5's [`super::Use`]): nothing, under test only, or the choice.
const USE_NONE: u8 = 0;
const USE_TEST: u8 = 1;
const USE_CHOICE: u8 = 2;

/// One sibling of a program.
struct Sib {
    variant: VariantId,
    /// Its pipeline (of a pixel program: its first graphics pipeline; [`DRAWS`] has each).
    made: OnceLock<&'static HostPipeline>,
    usable: AtomicU8,
    /// Of a pixel program: its pixel stage and its use ([`USE_TEST`], [`USE_CHOICE`]), translated
    /// once for all its pipelines; `None` not made.
    pixel: OnceLock<Option<(Arc<Shader>, u8)>>,
}

/// One planned program.
pub(crate) struct Entry {
    program: u64,
    sibs: Vec<Sib>,
    /// The program's slot: 0 the original, 1..=[`MOST_SIBLINGS`] a sibling. Written only by [`set_current`].
    current: AtomicU8,
    /// The sibling under test (1..=[`MOST_SIBLINGS`], 0 none): the duel's arm B and the check's variant.
    testing: AtomicU8,
    /// The sibling a whole-frame confirmation runs (1..=[`MOST_SIBLINGS`], 0 none).
    confirming: AtomicU8,
    /// The stock pipeline's `pso` address (its last publish before the fence).
    stock_pso: AtomicUsize,
    queued: AtomicBool,
    lds_atomics: AtomicBool,
    /// B3 cannot check the program (its classifier, or the twin check): none of its siblings is made or used.
    uncheckable: AtomicBool,
    dispatches: AtomicU64,
    /// A pixel program: its siblings are graphics pipelines (B2g), it is never in [`FROZEN`].
    draw: AtomicBool,
    /// Its graphics pipelines taken (at most [`MOST_DRAW_PIPELINES`]).
    draw_pipelines: AtomicU8,
    /// 2026-12-25 (the cut plan's X4b). A `CMAC_TUNE_FORCE` entry (`super::forced`): its one sibling
    /// is made without the tuning's records and runs from the first frame; nothing tests or duels it.
    forced: bool,
    /// 2026-12-26 (the AMD speed plan's p02-s1, [`forced_indirect`]). A forced entry's indirect
    /// dispatches seen, and those that bound its sibling: counted only with
    /// `CMAC_AMD_INDIRECT_SIBLINGS` or `CMAC_AMD_W0_COUNTERS` on an AMD card (0 otherwise).
    indirect_seen: AtomicU64,
    indirect_taken: AtomicU64,
}

impl Entry {
    fn new(program: u64, variants: &[VariantId]) -> Entry {
        Entry {
            program,
            sibs: variants
                .iter()
                .map(|&variant| Sib { variant, made: OnceLock::new(), usable: AtomicU8::new(USE_NONE), pixel: OnceLock::new() })
                .collect(),
            current: AtomicU8::new(0),
            testing: AtomicU8::new(0),
            confirming: AtomicU8::new(0),
            stock_pso: AtomicUsize::new(0),
            queued: AtomicBool::new(false),
            lds_atomics: AtomicBool::new(false),
            uncheckable: AtomicBool::new(false),
            dispatches: AtomicU64::new(0),
            draw: AtomicBool::new(false),
            draw_pipelines: AtomicU8::new(0),
            forced: false,
            indirect_seen: AtomicU64::new(0),
            indirect_taken: AtomicU64::new(0),
        }
    }

    /// A forced entry's: `variant` its one sibling ([`Entry::forced`]).
    fn forced(program: u64, variant: VariantId) -> Entry {
        Entry { forced: true, ..Entry::new(program, &[variant]) }
    }

    /// Sibling `slot` (1..=[`MOST_SIBLINGS`]) if made.
    fn sibling(&self, slot: u8) -> Option<&'static HostPipeline> {
        let i = usize::from(slot).checked_sub(1)?;
        self.sibs.get(i)?.made.get().copied()
    }

    fn slot_of(&self, variant: VariantId) -> Option<u8> {
        self.sibs.iter().position(|s| s.variant == variant).map(|i| i as u8 + 1)
    }
}

/// The run's plan, by program (sorted).
static TABLE: OnceLock<Vec<&'static Entry>> = OnceLock::new();
/// The plan has programs: the publish hook looks (one load otherwise).
static PLANNED: AtomicBool = AtomicBool::new(false);
/// 2026-12-25 (the cut plan's X5). A `CMAC_TUNE_FORCE` entry is in the plan: the graphics arm of
/// [`made`] looks for forced pixel programs with `CMAC_TUNE_DRAWS` off as well.
static FORCED_ANY: AtomicBool = AtomicBool::new(false);
static CLOSED: AtomicBool = AtomicBool::new(false);
/// Any sibling made by the fence: dispatches ask (one `Acquire` load otherwise).
static READY: AtomicBool = AtomicBool::new(false);
/// At the fence: (stock `pso` address, entry), sorted, of the programs with a sibling made.
static FROZEN: OnceLock<Vec<(usize, &'static Entry)>> = OnceLock::new();
/// A sibling's publish against the fence.
static PUBLISH: Mutex<()> = Mutex::new(());
static MADE: AtomicU32 = AtomicU32::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
/// Refusals by event 876's lanes (`payload::learning::SIBLING_REFUSALS`).
static REFUSED: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// The duel running is an A/A check: its arm B binds the original.
static AA_RUNNING: AtomicBool = AtomicBool::new(false);
/// A check is armed or in flight: [`frame`] reads it back.
static CHECKING: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn entry(program: u64) -> Option<&'static Entry> {
    let t = TABLE.get()?;
    t.binary_search_by_key(&program, |e| e.program).ok().map(|i| t[i])
}

// ---- Before the world ----

/// B1's default candidates of a program, in order (each one knob, so a verdict names its knob):
/// the declared wave at 32 lanes, the wide pass set (`0x500E08FF`), the declared wave at 64,
/// split joins per lane (never widened by default: a driver crash on RDNA 4), the pass set's
/// ALU and guard halves, then the two pass knobs whose argument is exact on its own (the
/// invariant hoist, the dominating loads). Left out: the group-memory floor (exact only for
/// in-bounds accesses), the raw load width (a read near a view's end), the waterfall drop and
/// the interval scan (bounds the check may never meet), and the place-descriptors pass (AMD's
/// compiler has crashed on moved heap indices). A knob that does not apply to a program is
/// refused by B1 and marked refused by B5, so its slot goes to the next candidate in the next
/// run. "Tune my PC" plans the first three still open (2026-12-24: one wave size is the stock
/// one's on a program that declares it, so the other knobs follow it early).
fn default_candidates(program: u64) -> Vec<VariantId> {
    use cmac_shader::emit::{AmdKnobs, DeclaredWave, PassKnobs, SplitJoins, TuneHoist, TuneOptSet};
    let knob = |k: AmdKnobs| VariantId { knobs: k.word(), ..VariantId::ORIGINAL };
    let set = |s: TuneOptSet| knob(AmdKnobs { opt_set: Some(s), ..AmdKnobs::default() });
    let pass = |p: PassKnobs| knob(AmdKnobs { passes: p, ..AmdKnobs::default() });
    vec![
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() }),
        set(TuneOptSet::Wide),
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W64), ..AmdKnobs::default() }),
        knob(AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() }),
        set(TuneOptSet::AluSide),
        set(TuneOptSet::GuardSide),
        pass(PassKnobs { hoist: Some(TuneHoist::All), ..PassKnobs::NONE }),
        pass(PassKnobs { dom_loads: true, ..PassKnobs::NONE }),
    ]
    .into_iter()
    // (2026-12-28, to-do 11: then the part knobs, "Tune my PC" on an AMD card alone, `super::part_candidates`)
    .chain(super::part_candidates(program))
    .collect()
}

/// B2's dispatch count of a program this run (for the scheduler's parking).
fn dispatches_of(program: u64) -> Option<u64> {
    entry(program).map(|e| e.dispatches.load(Relaxed))
}

/// At the host device, after the learning parts are resolved (`host.rs`): the run's tuning opens
/// and its plan is taken. With the tuning off it reads, writes and plans nothing.
pub(crate) fn start(card: super::file::Card) {
    super::use_defaults(default_candidates);
    super::use_dispatches(dispatches_of);
    super::open(card);
    let forced = forced_at_start(card.vendor);
    let tuning = super::on() && super::mode() != super::Mode::Off;
    if !tuning && forced.is_empty() {
        return;
    }
    let chosen = if tuning {
        capped(&super::chosen(), &|p, v| super::may_run_live(p, v, LiveUse::Chosen), tuning_programs(super::mode()))
    } else {
        Vec::new()
    };
    plan(&chosen, forced);
}

/// 2026-12-25 (the cut plan's X4b). The `CMAC_TUNE_FORCE` entries a card of `vendor` takes (an AMD
/// card's only), logged with what was refused, and the meta `shader.tune.forced`. Nothing is
/// said with nothing forced, nor of the AMD default (the switch unset) on another card.
fn forced_at_start(vendor: u32) -> &'static [super::forced::Forced] {
    let (all, refused) = super::forced::entries();
    let default = super::forced::from_default();
    if (all.is_empty() && refused.is_empty()) || (default && vendor != 0x1002) {
        return &[];
    }
    for r in refused {
        tracing::warn!(switch = super::forced::SWITCH, "self-tuning siblings: a forced entry refused: {r}");
    }
    let taken = super::forced::for_vendor(vendor, all);
    // (2026-12-26: an entry's rewrite chain too, `+r<chain>`: the AMD default's e622 has one)
    let name = |f: &super::forced::Forced| {
        let chain = if f.chain != 0 { format!("+r{:x}", f.chain) } else { String::new() };
        format!("{:016x}={:#010x}{chain}", f.program, f.knobs)
    };
    // (2026-12-27, gain5-1a review: CMAC_AMD_SERIAL_PLACE's own entries apart, named by their
    // switch, so they are not folded into the AMD default's count.)
    // (2026-12-28, round 1 lane "scalar" P1: CMAC_AMD_XR1_PLACE's own entries apart too.)
    // (2026-12-29, round 2: CMAC_AMD_XR2_WORDS's own entries apart as well.)
    let (xr2, taken_rest): (Vec<&super::forced::Forced>, Vec<&super::forced::Forced>) = taken.iter().partition(|f| super::forced::from_xr2_words(f.program));
    let (xr1, taken_rest): (Vec<&super::forced::Forced>, Vec<&super::forced::Forced>) = taken_rest.into_iter().partition(|f| super::forced::from_xr1_place(f.program));
    let (serial, base): (Vec<_>, Vec<_>) = taken_rest.into_iter().partition(|f| super::forced::from_serial_place(f.program));
    let names: Vec<String> = base.iter().map(|f| name(f)).collect();
    let line = if taken.is_empty() && !all.is_empty() {
        format!("{} entries not taken: not an AMD card ({vendor:04x})", all.len())
    } else {
        let serial = if serial.is_empty() {
            String::new()
        } else {
            let s: Vec<String> = serial.iter().map(|f| name(f)).collect();
            format!("; {} forced by {}: {}", s.len(), super::forced::SERIAL_PLACE, s.join(" "))
        };
        let xr1 = if xr1.is_empty() {
            String::new()
        } else {
            let s: Vec<String> = xr1.iter().map(|f| name(f)).collect();
            format!("; {} forced by {}: {}", s.len(), super::forced::XR1_PLACE, s.join(" "))
        };
        let xr2 = if xr2.is_empty() {
            String::new()
        } else {
            let s: Vec<String> = xr2.iter().map(|f| name(f)).collect();
            format!("; {} forced by {}: {}", s.len(), super::forced::XR2_WORDS, s.join(" "))
        };
        format!(
            "{} programs forced{}: {}{serial}{xr1}{xr2}; {} entries refused",
            base.len(),
            if default { format!(" {}", super::forced::DEFAULT_NOTE) } else { String::new() },
            if names.is_empty() { "-".to_owned() } else { names.join(" ") },
            refused.len()
        )
    };
    tracing::info!(switch = super::forced::SWITCH, "self-tuning siblings: {line}");
    if bb::running() {
        bb::set_meta("shader.tune.forced", &line);
    }
    // (2026-12-27, the next plan's gain5-1a: which of its entries this card took, its own line and meta.)
    if vendor == 0x1002 && crate::amd_speed::switch(super::forced::SERIAL_PLACE) {
        let extra = super::forced::parse(super::forced::SERIAL_PLACE_ENTRIES).0;
        let took: Vec<String> = extra
            .iter()
            .map(|e| {
                // (2026-12-27 review: list membership only; whether the sibling was made and used
                // on the indirect path is for the 862/863 notes and the per-program sibling lines.)
                let mine = super::forced::of(e.program, taken) == Some(*e);
                format!("{:016x} {}", e.program, if mine { "in the forced list" } else { "NOT in the forced list" })
            })
            .collect();
        let line = format!(
            "serial-chain place word 0x400000 (gain5-1a): {} (list only; made/used: the 862/863 notes forced by {})",
            took.join(", "),
            super::forced::SERIAL_PLACE
        );
        tracing::info!(switch = super::forced::SERIAL_PLACE, "self-tuning siblings: {line} (AMD only; indirect dispatches need CMAC_AMD_INDIRECT_SIBLINGS)");
        if bb::running() {
            bb::set_meta("amd.serial_place", &line);
        }
    }
    // (2026-12-28, round 1 lane "scalar" P1: which of CMAC_AMD_XR1_PLACE's entries this card took,
    // its own line and meta, said once.)
    if vendor == 0x1002 && crate::amd_speed::switch(super::forced::XR1_PLACE) {
        let line = xr1_place_line(&super::forced::parse(super::forced::XR1_PLACE_ENTRIES).0, taken);
        tracing::info!(switch = super::forced::XR1_PLACE, "self-tuning siblings: {line} (AMD only)");
        if bb::running() {
            bb::set_meta("amd.xr1_place", &line);
        }
    }
    // (2026-12-29, round 2: which of CMAC_AMD_XR2_WORDS's entries this card took, its own line
    // and meta, said once.)
    if vendor == 0x1002 && crate::amd_speed::switch(super::forced::XR2_WORDS) {
        let line = xr2_words_line(&super::forced::parse(super::forced::XR2_WORDS_ENTRIES).0, taken);
        tracing::info!(switch = super::forced::XR2_WORDS, "self-tuning siblings: {line} (AMD only)");
        if bb::running() {
            bb::set_meta("amd.xr2_words", &line);
        }
    }
    taken
}

/// Round 1 P1's line (pure): each of its entries and whether the forced list holds it.
fn xr1_place_line(extra: &[super::forced::Forced], taken: &[super::forced::Forced]) -> String {
    let took: Vec<String> = extra
        .iter()
        .map(|e| {
            let mine = super::forced::of(e.program, taken) == Some(*e);
            format!("{:016x} {}", e.program, if mine { "in the forced list" } else { "NOT in the forced list" })
        })
        .collect();
    format!(
        "round 1 place word 0x400000 (xr1 scalar P1): {} (list only; made/used: the 862/863 notes forced by {})",
        if took.is_empty() { "no entry".to_owned() } else { took.join(", ") },
        super::forced::XR1_PLACE
    )
}

/// Round 2's line (pure): each of its entries, its word, and whether the forced list holds it.
fn xr2_words_line(extra: &[super::forced::Forced], taken: &[super::forced::Forced]) -> String {
    let took: Vec<String> = extra
        .iter()
        .map(|e| {
            let mine = super::forced::of(e.program, taken) == Some(*e);
            format!("{:016x}={:#x} {}", e.program, e.knobs, if mine { "in the forced list" } else { "NOT in the forced list" })
        })
        .collect();
    format!(
        "round 2 words (xr2, ray-tracing programs; exact passes, vector not yet checked): {} (list only; made/used: the 862/863 notes forced by {})",
        if took.is_empty() { "no entry".to_owned() } else { took.join(", ") },
        super::forced::XR2_WORDS
    )
}

/// Whether the host is an AMD card (false before the host device).
fn amd() -> bool {
    crate::host::host().is_some_and(|h| h.is_amd())
}

/// The plan of `chosen` (B5's list: the adopted first, then the candidates) and the `forced`
/// entries, which take their programs' places ([`forced_plan`]).
fn plan(chosen: &[(u64, VariantId)], forced: &[super::forced::Forced]) {
    let table = TABLE.get_or_init(|| {
        forced_plan(plan_of(chosen), forced)
            .into_iter()
            .map(|(p, v, f)| &*Box::leak(Box::new(if f { Entry::forced(p, v[0]) } else { Entry::new(p, &v) })))
            .collect()
    });
    FORCED_ANY.store(table.iter().any(|e| e.forced), Relaxed);
    PLANNED.store(!table.is_empty(), Release);
    let line = plan_line(table.iter().map(|e| (e.program, e.sibs.len())), super::mode());
    tracing::info!("self-tuning siblings: {line}");
    if bb::running() {
        bb::set_meta("shader.tune.siblings", &format!("planned: {line}"));
    }
}

/// The plan's words for the log and the meta `shader.tune.siblings` (2026-12-24: the limits and
/// each program's count, by program): "2 programs, 4 siblings planned (Tune my PC: up to 10
/// programs, 3 each, 24 in all; 34fb51b8a0312e82:3 39f0e9aeb156a61c:1)".
fn plan_line(by: impl Iterator<Item = (u64, usize)>, mode: super::Mode) -> String {
    let by: Vec<(u64, usize)> = by.collect();
    let total: usize = by.iter().map(|b| b.1).sum();
    let (programs, each, all) = if mode == super::Mode::Session {
        (SESSION_PROGRAMS, SESSION_EACH, SESSION_SIBLINGS)
    } else {
        (TUNING_PROGRAMS, 1, TUNING_PROGRAMS)
    };
    let each_program: Vec<String> = by.iter().map(|(p, n)| format!("{p:016x}:{n}")).collect();
    format!(
        "{} programs, {total} siblings planned ({}: up to {programs} programs, {each} each, {all} in all; {})",
        by.len(),
        mode.words(),
        if each_program.is_empty() { "-".to_owned() } else { each_program.join(" ") }
    )
}

/// The programs under test the run's mode allows: [`TUNING_PROGRAMS`] in quiet tuning; in
/// "Tune my PC" `tune::chosen` holds them to [`SESSION_PROGRAMS`] already, and a winner waiting
/// for its confirmation takes no place of a program under test.
fn tuning_programs(mode: super::Mode) -> usize {
    if mode == super::Mode::Session { MOST_PROGRAMS } else { TUNING_PROGRAMS }
}

/// The plan, pure: programs in B5's order, [`MOST_SIBLINGS`] each, at most [`MOST_PROGRAMS`],
/// and at most [`TUNING_PROGRAMS`] whose siblings are not all adopted; sorted by program.
pub(super) fn plan_of(chosen: &[(u64, VariantId)]) -> Vec<(u64, Vec<VariantId>)> {
    let mut by: Vec<(u64, Vec<VariantId>)> = Vec::new();
    for &(p, v) in chosen {
        if v == VariantId::ORIGINAL || p == 0 {
            continue;
        }
        if let Some((_, vs)) = by.iter_mut().find(|(q, _)| *q == p) {
            if vs.len() < MOST_SIBLINGS && !vs.contains(&v) {
                vs.push(v);
            }
        } else if by.len() < MOST_PROGRAMS {
            by.push((p, vec![v]));
        }
    }
    by.sort_by_key(|(p, _)| *p);
    by
}

/// [`plan_of`]'s programs with the `forced` ones (true: forced, one variant): a forced program
/// leaves the tuning's plan, so nothing tests or duels it; sorted by program.
fn forced_plan(by: Vec<(u64, Vec<VariantId>)>, forced: &[super::forced::Forced]) -> Vec<(u64, Vec<VariantId>, bool)> {
    let mut out: Vec<(u64, Vec<VariantId>, bool)> =
        by.into_iter().filter(|(p, _)| super::forced::of(*p, forced).is_none()).map(|(p, v)| (p, v, false)).collect();
    out.extend(forced.iter().map(|f| (f.program, vec![f.variant()], true)));
    out.sort_by_key(|(p, ..)| *p);
    out
}

/// [`plan_of`]'s tuning cap: `chosen` comes adopted-first; the programs past the first `most`
/// ([`tuning_programs`]) with a candidate keep only their adopted variants.
fn capped(chosen: &[(u64, VariantId)], adopted: &dyn Fn(u64, VariantId) -> bool, most: usize) -> Vec<(u64, VariantId)> {
    let mut tuning: Vec<u64> = Vec::new();
    chosen
        .iter()
        .copied()
        .filter(|&(p, v)| {
            if adopted(p, v) {
                return true;
            }
            if tuning.contains(&p) {
                return true;
            }
            if tuning.len() < most {
                tuning.push(p);
                return true;
            }
            false
        })
        .collect()
}

/// The publish hook (`pipeline/make.rs`, beside `inline_v2::graphics_made`): a compute pipeline of
/// a planned program has its siblings queued, once; a graphics one of a planned pixel program its
/// own with `CMAC_TUNE_DRAWS` ([`made_draw`], B2g: `key`, `shaders`, `state` and `maker` are its).
/// One load with nothing planned.
pub(crate) fn made(p: &HostPipeline, key: PipelineKey, shaders: &[Arc<Shader>], state: Option<&Arc<GraphicsState>>, maker: &DrawMaker) {
    if !PLANNED.load(Acquire) || CLOSED.load(Relaxed) {
        return;
    }
    if !p.compute {
        made_draw(p, key, shaders, state, maker);
        return;
    }
    if p.raw.is_some() || p.stages.len() != 1 {
        return;
    }
    let stage = &p.stages[0];
    if stage.inline.plan.is_some() || stage.shader.container_len() == 0 || stage.quad || stage.fallback || stage.lean.is_some() {
        return;
    }
    let Some(program) = u64::from_str_radix(&stage.shader.hash, 16).ok() else { return };
    let Some(e) = entry(program) else { return };
    e.stock_pso.store(p.pso.as_raw() as usize, Relaxed);
    // (o66-measure T11-P2 step 1: the program's distinct stock pipelines; CMAC_AMD_O66_MEASURE on an AMD card only.)
    crate::amd_speed::o66_measure::forced_stock_pso(program, e.forced, p.pso.as_raw() as usize);
    if e.queued.swap(true, Relaxed) {
        return;
    }
    let shape = Arc::new(Shape::of(p));
    for (i, sib) in e.sibs.iter().enumerate() {
        let slot = i as u8 + 1;
        let v = sib.variant;
        let (shader, shape) = (stage.shader.clone(), shape.clone());
        let job = crate::pipeline::side_job(crate::pipeline::SideJob {
            key: format!("tune:{program:016x}:{:016x}", v.pack()),
            make: Box::new(move || make_one(e, slot, &shader, &shape)),
            crashed: Box::new(move || {
                refuse(7);
                if e.forced {
                    forced_not_made(program, v, "the compiler crashed making it");
                } else {
                    super::refused(program, v, super::Refusal::CompileCrash);
                }
            }),
        });
        if !job {
            LATE.fetch_add(1, Relaxed);
        }
    }
}

fn refuse(lane: usize) {
    REFUSED[lane.min(7)].fetch_add(1, Relaxed);
}

/// Makes sibling `slot` of `e` from stock program `stock` (of stock pipeline `shape`), on the
/// siblings' worker.
fn make_one(e: &'static Entry, slot: u8, stock: &Arc<Shader>, shape: &Shape) {
    let v = e.sibs[usize::from(slot) - 1].variant;
    let program = e.program;
    if CLOSED.load(Acquire) {
        LATE.fetch_add(1, Relaxed);
        return;
    }
    if e.forced {
        make_forced(e, slot, stock, shape);
        return;
    }
    // B3's classifier, once a program: what it cannot check is never tuned.
    if slot == 1 {
        // The stock translation's root SRVs (every stage's; siblings are compute, one stage), for
        // B3's "reads SLOT_STRIDES and stores -> heap-picked" rule.
        let root_srvs: Vec<u8> = shape.stages.iter().flat_map(|s| s.root_srvs.iter().map(|&(slot, _)| slot)).collect();
        let sites = stock
            .with_container(|c| check::sites::classify_container(c, &root_srvs))
            .unwrap_or(check::sites::Sites::No(Unchecked::NotDecoded));
        match sites {
            check::sites::Sites::Yes { lds_atomics, .. } => e.lds_atomics.store(lds_atomics, Relaxed),
            check::sites::Sites::No(why) => {
                check::not_checkable_event(program, why, !amd());
                super::never(program);
                e.uncheckable.store(true, Relaxed);
            }
        }
    }
    if e.uncheckable.load(Relaxed) {
        refuse(7);
        super::refused(program, v, super::Refusal::NotCheckable);
        return;
    }
    if v.replacement != 0 || v.constants != 0 {
        // (Folder recipes and C1's constants are not made here in v1.)
        refuse(7);
        super::not_made(program, v);
        return;
    }
    // The rewrite search's candidate (`spare` not 0, §6c): its chain, over the base's knobs.
    let chain = if v.spare != 0 {
        match super::search_chain(program, v) {
            Some(c) => Some(c),
            None => {
                refuse(7);
                super::not_made(program, v);
                return;
            }
        }
    } else {
        None
    };
    let knobs = match cmac_shader::emit::AmdKnobs::from_word(v.knobs) {
        Ok(k) if !k.is_empty() || chain.is_some() => k,
        _ => {
            refuse(7);
            super::not_made(program, v);
            return;
        }
    };
    if MADE.load(Relaxed) >= MOST_PSOS {
        refuse(5);
        // (The budget's, not the variant's: open for a later run, review defect 4.)
        super::capped(program, v);
        return;
    }
    if crate::pipeline::commit_headroom().is_some_and(|h| h < ROOM) {
        refuse(4);
        super::refused(program, v, super::Refusal::OverBudget);
        return;
    }
    super::making(program, v);
    let label = match chain {
        Some(c) => format!("{slot} {:08x} r{:x}", v.knobs, c.word()),
        None => format!("{slot} {:08x}", v.knobs),
    };
    match abi::tuned_sibling(stock, shape, knobs, chain, &label) {
        Ok(made) => {
            let used = super::made(program, v, made.orig, made.var);
            let usable = match used {
                super::Use::Original => {
                    tracing::debug!(program = %format!("{program:016x}"), "self-tuning: a sibling made and not usable (its verdict)");
                    return;
                }
                super::Use::UnderTest => USE_TEST,
                super::Use::Sibling => USE_CHOICE,
            };
            let _g = lock(&PUBLISH);
            if CLOSED.load(Acquire) {
                LATE.fetch_add(1, Relaxed);
                // (Made, not usable this run: neither made nor refused.)
                super::late(program, v);
                return;
            }
            let sib = &e.sibs[usize::from(slot) - 1];
            if sib.made.set(Box::leak(Box::new(made.pipeline))).is_ok() {
                sib.usable.store(usable, Relaxed);
                MADE.fetch_add(1, Relaxed);
            }
        }
        Err(why) => {
            refuse(why.lane());
            tracing::info!(program = %format!("{program:016x}"), variant = %format!("{:016x}", v.pack()), "self-tuning: a sibling not made ({why:?})");
            if why.lasting() {
                super::refused(program, v, super::Refusal::Abi);
            } else {
                super::not_made(program, v);
            }
        }
    }
}

/// 2026-12-25 (the cut plan's X4b). [`make_one`] of a forced entry: B1's translation with the
/// entry's word, the same ABI and pipeline checks, but no classifier, no record of the tuning's
/// (`tune::making`, `made`), and the translator's tuning part on for this translation alone (the
/// thread's parts, `cmac_shader::emit::with_new_work`), so it takes effect with `CMAC_TUNE` off as
/// well. The sibling is the program's choice ([`USE_CHOICE`]); [`close_preparation`] points the
/// program at it.
fn make_forced(e: &'static Entry, slot: u8, stock: &Arc<Shader>, shape: &Shape) {
    let v = e.sibs[usize::from(slot) - 1].variant;
    let program = e.program;
    let chain = forced_chain(program);
    let knobs = match cmac_shader::emit::AmdKnobs::from_word(v.knobs) {
        Ok(k) if !k.is_empty() || chain.is_some() => k,
        _ => return forced_not_made(program, v, "no knob B1 takes"),
    };
    if MADE.load(Relaxed) >= MOST_PSOS {
        refuse(5);
        return forced_not_made(program, v, "the siblings' pipelines are all taken");
    }
    let parts = cmac_shader::emit::new_work_bits() | cmac_shader::emit::NEW_WORK_TUNE;
    let label = match chain {
        Some(c) => format!("{slot} {:08x} r{:x} forced", v.knobs, c.word()),
        None => format!("{slot} {:08x} forced", v.knobs),
    };
    match cmac_shader::emit::with_new_work(parts, || abi::tuned_sibling(stock, shape, knobs, chain, &label)) {
        Ok(made) => {
            if let (Some(c), Some(outcome)) = (chain, made.rewrite) {
                forced_chain_made(program, c, &outcome);
            }
            let _g = lock(&PUBLISH);
            if CLOSED.load(Acquire) {
                LATE.fetch_add(1, Relaxed);
                return forced_not_made(program, v, "made after the fence");
            }
            let sib = &e.sibs[usize::from(slot) - 1];
            if sib.made.set(Box::leak(Box::new(made.pipeline))).is_ok() {
                sib.usable.store(USE_CHOICE, Relaxed);
                MADE.fetch_add(1, Relaxed);
            }
        }
        Err(why) => {
            refuse(why.lane());
            forced_not_made(program, v, &format!("{why:?}"));
        }
    }
}

/// 2026-12-25 (the cut plan's PO-K7). A forced entry's rewrite chain (`super::forced`), for
/// `program` (forced on this card: [`forced_at_start`] took the same entries).
fn forced_chain(program: u64) -> Option<cmac_shader::emit::RewriteChain> {
    super::forced::of(program, &super::forced::entries().0).and_then(super::forced::Forced::rewrite_chain)
}

/// 2026-12-25 (the cut plan's PO-K7). A forced sibling made with a rewrite chain: a log line and
/// event 993 `tune_forced_chain` (the program, the chain's word, the sites, the module's cost
/// before and after, 32 bits each, saturating).
pub(crate) fn forced_chain_made(program: u64, chain: cmac_shader::emit::RewriteChain, outcome: &cmac_shader::emit::RewriteOutcome) {
    tracing::info!(
        program = %format!("{program:016x}"),
        chain = %format!("r{:x}", chain.word()),
        sites = outcome.total(),
        cost_before = outcome.score_before,
        cost_after = outcome.score_after,
        switch = super::forced::SWITCH,
        "self-tuning siblings: a forced rewrite chain made the program's sibling ({}; every value kept)",
        super::forced::chain_sites_words(outcome)
    );
    if bb::running() {
        let sat = |x: u64| x.min(u64::from(u32::MAX));
        let p = [program, chain.word(), u64::from(outcome.total()), sat(outcome.score_before) << 32 | sat(outcome.score_after)];
        bb::event_with(bb::EventKind::TuneForcedChain, 0, bb::intern(&format!("{program:016x}")), p);
    }
}

/// A forced entry not made (`why`): a warning, and event 863 `tuning_reject` (reason
/// `TRANSLATION`, the note naming the switch). It runs the stock pipeline.
fn forced_not_made(program: u64, v: VariantId, why: &str) {
    tracing::warn!(
        program = %format!("{program:016x}"),
        knobs = %format!("{:#010x}", v.knobs),
        switch = super::forced::SWITCH,
        "self-tuning siblings: a forced sibling not made, the program runs as it is ({why})"
    );
    if bb::running() {
        let e = ev::TuningReject { knob: ev::knob::SEVERAL, reason: ev::reject::TRANSLATION, nvidia: !amd(), program, ..Default::default() };
        let (aux, p) = e.event();
        // (2026-12-27: gain5-1a's own entries name CMAC_AMD_SERIAL_PLACE.)
        let by = super::forced::switch_of(program);
        let note = format!("variant {:016x} forced by {by}: not made ({why})", v.pack());
        bb::event_raw(ev::TuningReject::KIND as u16, aux, bb::intern(&format!("{program:016x}")), p, Some(&note));
    }
}

/// A forced sibling became its program's slot: event 862 `tuning_choice` with no proof (the
/// black box's verdict that a choice ran without one follows, as it should; the AMD default's,
/// whose note says so, are counted on an info line of their own), the note naming the switch.
fn forced_chosen(program: u64, v: VariantId) {
    tracing::info!(
        program = %format!("{program:016x}"),
        knobs = %format!("{:#010x}", v.knobs),
        switch = super::forced::SWITCH,
        "self-tuning siblings: a forced sibling runs in place of the program from the first frame"
    );
    if bb::running() {
        let e = ev::TuningChoice { knob: ev::knob::SEVERAL, nvidia: !amd(), program, ..Default::default() };
        let (aux, p) = e.event();
        // (2026-12-27: gain5-1a's own entries name CMAC_AMD_SERIAL_PLACE, never the AMD default.)
        let by = if super::forced::from_xr2_words(program) { super::forced::XR2_WORDS.to_owned() } else if super::forced::from_xr1_place(program) { super::forced::XR1_PLACE.to_owned() } else { super::forced::forced_by(super::forced::from_serial_place(program), super::forced::from_default()) };
        let note = format!("variant {:016x} forced by {by}", v.pack());
        bb::event_raw(ev::TuningChoice::KIND as u16, aux, bb::intern(&format!("{program:016x}")), p, Some(&note));
    }
    // 2026-12-25 (the cut plan's X5): with place's first-lane form, what its translation did to the
    // program's first-lane heap-index reads: a line and event 980 `tune_first_lane`.
    if let Some(n) = cmac_shader::emit::tune_first_lane_note(program) {
        tracing::info!(
            program = %format!("{program:016x}"),
            placed = n.placed,
            merged = n.merged,
            left = n.left,
            "self-tuning siblings: the forced first-lane form placed the program's first-lane heap reads (every read kept)"
        );
        if bb::running() {
            let p = [program, u64::from(n.placed), u64::from(n.merged), u64::from(n.left)];
            bb::event_with(bb::EventKind::TuneFirstLane, 0, bb::intern(&format!("{program:016x}")), p);
        }
    }
    // 2026-12-25 (the cut plan's PO-K1 step 3): with hoist's view-read form, the texel reads of
    // shader-resource views its translation moved out of loops: a line and event 988 `tune_view_reads`.
    if let Some(n) = cmac_shader::emit::tune_view_read_note(program) {
        tracing::info!(
            program = %format!("{program:016x}"),
            reads = n.reads,
            moves = n.moves,
            knobs = %format!("{:#010x}", v.knobs),
            "self-tuning siblings: the forced view-read form moved the program's shader-resource texel reads out of its loops (every read kept, once)"
        );
        if bb::running() {
            let p = [program, u64::from(n.reads), u64::from(n.moves), u64::from(v.knobs)];
            bb::event_with(bb::EventKind::TuneViewReads, 0, bb::intern(&format!("{program:016x}")), p);
        }
    }
    // 2026-12-25 (the cut plan's PO-K8): with the place knob's atomic merge, the splat's atomic
    // sites its translation merged across neighbouring lanes: a line and event 995 `tune_atomic_merge`.
    if let Some(n) = cmac_shader::emit::tune_atomic_merge_note(program) {
        tracing::info!(
            program = %format!("{program:016x}"),
            pairs = n.pairs,
            sites = n.sites,
            reads = n.reads,
            knobs = %format!("{:#010x}", v.knobs),
            "self-tuning siblings: the forced atomic merge merges the program's splat atomics across neighbouring lanes where their addresses meet (every site kept, the same memory written)"
        );
        if bb::running() {
            let p = [program, u64::from(n.pairs), u64::from(n.reads), u64::from(v.knobs)];
            bb::event_with(bb::EventKind::TuneAtomicMerge, 0, bb::intern(&format!("{program:016x}")), p);
        }
    }
}

/// The fence before the world (`pipeline/make.rs`, after inline_v2's): nothing is made from
/// here on; the adopted siblings become their programs' slots; event 876. Waits for nothing.
pub(crate) fn close_preparation() {
    if !PLANNED.load(Acquire) {
        // (2026-12-28, to-do item 9: why the pixel tuning has nothing, AMD only.)
        draws_why_said(DrawsSeen::default());
        return;
    }
    let dropped = crate::pipeline::side_close();
    let frozen = {
        let _g = lock(&PUBLISH);
        CLOSED.store(true, Release);
        LATE.fetch_add(dropped as u64, Relaxed);
        let mut f: Vec<(usize, &'static Entry)> = TABLE
            .get()
            .into_iter()
            .flatten()
            .filter(|e| !e.draw.load(Relaxed) && e.sibs.iter().any(|s| s.made.get().is_some()) && e.stock_pso.load(Relaxed) != 0)
            .map(|e| (e.stock_pso.load(Relaxed), *e))
            .collect();
        f.sort_by_key(|(k, _)| *k);
        f
    };
    // The plan's variants with no sibling published by now: B5 keeps the ones B2 said nothing of
    // open (late, not "not made"; nothing is published past `CLOSED`).
    let unready: Vec<(u64, VariantId)> =
        TABLE.get().into_iter().flatten().flat_map(|e| e.sibs.iter().filter(|s| s.made.get().is_none()).map(|s| (e.program, s.variant))).collect();
    super::fence(&unready);
    // (2026-12-28, to-do item 9: what the plan's programs showed before the fence, for the why line.)
    let seen = DrawsSeen::of(TABLE.get().map_or(&[][..], Vec::as_slice));
    let draws = freeze_draws();
    let mut current = 0;
    let mut draw_programs: Vec<&'static Entry> = Vec::new();
    for row in &draws {
        if !draw_programs.iter().any(|e| std::ptr::eq(*e, row.entry)) {
            draw_programs.push(row.entry);
        }
    }
    for e in frozen.iter().map(|&(_, e)| e).chain(draw_programs.iter().copied()) {
        if e.forced {
            if let Some(s) = e.sibs.first().filter(|s| s.made.get().is_some() && s.usable.load(Relaxed) == USE_CHOICE) {
                set_current(e, 1, 1);
                forced_chosen(e.program, s.variant);
                current += 1;
            }
            continue;
        }
        for (i, s) in e.sibs.iter().enumerate() {
            if s.usable.load(Relaxed) == USE_CHOICE && s.made.get().is_some() && super::may_run_live(e.program, s.variant, LiveUse::Chosen) {
                set_current(e, i as u8 + 1, 1);
                current += 1;
                break;
            }
        }
    }
    let any = !frozen.is_empty();
    let programs = frozen.len() + draw_programs.len();
    let _ = FROZEN.set(frozen);
    READY.store(any, Release);
    let draws_any = !draws.is_empty();
    // (sc-everything-08: with CMAC_AMD_TUNE_PICK_FILTER on an AMD card, the rows' filter; off, nothing.)
    crate::amd_speed::draw_indirect::tune_pick::freeze(draws.iter().map(|s| s.pso));
    let draw_line = draws_line(draws.len(), draw_programs.len());
    let _ = FROZEN_DRAWS.set(draws);
    DRAWS_READY.store(draws_any, Release);
    let made = MADE.load(Relaxed);
    let refused: [u64; 8] = std::array::from_fn(|i| REFUSED[i].load(Relaxed));
    let late = LATE.load(Relaxed);
    let line = format!(
        "{programs} programs with siblings, {made} made, {current} chosen, {late} late, refused: {}; the translator refused: {}",
        ev::SIBLING_REFUSALS.iter().zip(refused).filter(|(_, n)| *n > 0).map(|(w, n)| format!("{w} {n}")).collect::<Vec<_>>().join(", "),
        translator_refusals(&cmac_shader::emit::tune_counts())
    );
    tracing::info!("self-tuning siblings at the fence: {line}");
    if let Some(d) = &draw_line {
        tracing::info!("self-tuning pixel siblings at the fence: {d}");
    }
    draws_why_said(DrawsSeen { frozen_programs: draw_programs.len(), ..seen });
    if bb::running() {
        bb::set_meta("shader.tune.siblings", &line);
        if let Some(d) = &draw_line {
            bb::set_meta("shader.tune.draws", d);
        }
        let e = ev::TuneSiblings {
            amd: amd(),
            nvidia_on: !amd(),
            programs: TABLE.get().map_or(0, Vec::len) as u64,
            made: u64::from(made),
            late,
            refused,
        };
        let (aux, p) = e.event();
        // (The note carries the line: B1's refusals by name, which the lanes fold into "validation".)
        bb::event_raw(ev::TuneSiblings::KIND as u16, aux, bb::StrId::NONE, p, Some(&line));
    }
}

/// B1's refusals so far by name ("a declared wave size the code depends on 3, ..."), "-" none: the
/// fence's line, so a knob refused before any duel says why (2026-12-24).
fn translator_refusals(c: &cmac_shader::emit::TuneCounts) -> String {
    let named: Vec<String> = cmac_shader::emit::TuneRefusal::ALL
        .iter()
        .zip(c.refused)
        .filter(|(_, n)| *n > 0)
        .map(|(r, n)| format!("{} {n}", r.words()))
        .collect();
    if named.is_empty() { "-".to_owned() } else { named.join(", ") }
}

/// Points `e` at `slot` for real (0 the original) and records event 877 (`reason`: the
/// payload's `SLOT_REASONS`). A sibling slot only if made and allowed as the choice.
fn set_current(e: &Entry, slot: u8, reason: u64) {
    let from = e.current.swap(slot, Relaxed);
    if from == slot || !bb::running() {
        return;
    }
    let ev = ev::TuneSlot { program: e.program, from: u64::from(from), to: u64::from(slot), frame: crate::queue::presented(), reason };
    let (aux, p) = ev.event();
    bb::event_raw(ev::TuneSlot::KIND as u16, aux, bb::StrId::NONE, p, None);
}

// ---- Per dispatch ----

/// Whether any sibling was made in this run: one `Acquire` load (false with the tuning off).
#[inline(always)]
pub(crate) fn ready() -> bool {
    READY.load(Acquire)
}

/// A shadow check the dispatch is to run (B3): the sibling (`None`: the twin check, the original
/// against itself) and what is said of it.
pub(crate) struct Check {
    pub(crate) sibling: Option<&'static HostPipeline>,
    pub(crate) ask: crate::draw::CheckAsk,
}

/// What B2 says of one dispatch of a stock pipeline with siblings.
pub(crate) struct Pick {
    /// The sibling to bind; `None`: what runs today.
    pub(crate) bind: Option<&'static HostPipeline>,
    /// The duel's ticket ([`duel::before`] takes it).
    pub(crate) ticket: Option<Ticket>,
    pub(crate) check: Option<Check>,
}

fn frozen(pso: usize) -> Option<&'static Entry> {
    let f = FROZEN.get()?;
    f.binary_search_by_key(&pso, |(k, _)| *k).ok().map(|i| f[i].1)
}

/// The one pick (F4's contract, review B §1.4) for a dispatch of stock pipeline `stock`, once
/// [`ready`]: `None` for a pipeline without siblings, or with slot 0 and nothing under test (what
/// runs today). For the program under test it reads the duel's ticket in one load, so the bind
/// and the timestamps' arm agree.
pub(crate) fn pick(stock: &HostPipeline) -> Option<Pick> {
    let pso = stock.pso.as_raw() as usize;
    let e = frozen(pso)?;
    e.dispatches.fetch_add(1, Relaxed);
    if e.forced {
        return e.sibling(e.current.load(Relaxed)).map(|bind| Pick { bind: Some(bind), ticket: None, check: None });
    }
    if super::ACTIVE.load(Relaxed) == e.program {
        if check::wants(pso) {
            return Some(Pick { bind: None, ticket: None, check: check_for(e) });
        }
        if let Some(t) = duel::ticket(e.program) {
            let bind = if t.arm() == Arm::Variant && !AA_RUNNING.load(Relaxed) { e.sibling(e.testing.load(Relaxed)) } else { None };
            return Some(Pick { bind, ticket: Some(t), check: None });
        }
    }
    if duel::active()
        && let Some(t) = duel::confirm_ticket(e.program)
    {
        let bind = if t.arm() == Arm::Variant { e.sibling(e.confirming.load(Relaxed)) } else { None };
        return Some(Pick { bind, ticket: None, check: None });
    }
    match e.current.load(Relaxed) {
        0 => None,
        k => Some(Pick { bind: e.sibling(k), ticket: None, check: None }),
    }
}

/// 2026-12-26 (the AMD speed plan's p02-s1, `crate::amd_speed::draw_indirect::indirect_siblings`).
/// What an indirect dispatch of stock pipeline `stock` may take, once [`ready`]: a forced entry
/// (`CMAC_TUNE_FORCE` or the AMD default) with its slot's sibling (`None`: not made, or not its
/// program's slot). `None` for a pipeline that is not a forced entry's, with nothing counted or
/// asked of the tuning: a tuned (not forced) entry's ticket, check and duel are the direct path's
/// alone ([`pick`]), so an indirect dispatch never takes one.
pub(crate) fn forced_indirect(stock: &HostPipeline) -> Option<ForcedIndirect> {
    let e = frozen(stock.pso.as_raw() as usize).filter(|e| e.forced)?;
    Some(ForcedIndirect { e, sibling: e.sibling(e.current.load(Relaxed)) })
}

/// A forced entry an indirect dispatch found ([`forced_indirect`]).
pub(crate) struct ForcedIndirect {
    e: &'static Entry,
    /// The sibling it would bind (`None`: not made, or the program's slot is the original).
    pub(crate) sibling: Option<&'static HostPipeline>,
}

impl ForcedIndirect {
    /// The indirect dispatch is counted as seen.
    pub(crate) fn seen(&self) {
        self.e.indirect_seen.fetch_add(1, Relaxed);
    }

    /// The indirect dispatch binds the sibling: counted as the program's dispatch, as [`pick`]
    /// counts a direct one (the scheduler's parking reads it), and as taken.
    pub(crate) fn taken(&self) {
        self.e.dispatches.fetch_add(1, Relaxed);
        self.e.indirect_taken.fetch_add(1, Relaxed);
    }
}

/// 2026-12-26 (p02-s1). The forced compute entries with a sibling made, by program: (program,
/// direct dispatches that bound it, indirect dispatches seen, indirect dispatches that bound it).
/// The indirect counts stay 0 unless `CMAC_AMD_INDIRECT_SIBLINGS` or `CMAC_AMD_W0_COUNTERS` is on.
pub(crate) fn forced_census() -> Vec<(u64, u64, u64, u64)> {
    let Some(f) = FROZEN.get() else { return Vec::new() };
    let mut out: Vec<(u64, u64, u64, u64)> = f
        .iter()
        .map(|&(_, e)| e)
        .filter(|e| e.forced && e.sibs.iter().any(|s| s.made.get().is_some()))
        .map(|e| {
            let taken = e.indirect_taken.load(Relaxed);
            (e.program, e.dispatches.load(Relaxed).saturating_sub(taken), e.indirect_seen.load(Relaxed), taken)
        })
        .collect();
    out.sort_unstable();
    out.dedup_by_key(|r| r.0);
    out
}

/// The check the gate gave for `e`: the twin check until it passed, then the sibling under test.
/// None (and the gate's sample given back) where there is nothing to check with.
#[cold]
fn check_for(e: &Entry) -> Option<Check> {
    check_with(e, |slot| e.sibling(slot))
}

/// [`check_for`] with the sibling of `slot` as `sibling` gives it (a draw's: of its own stock
/// pipeline).
fn check_with(e: &Entry, sibling: impl Fn(u8) -> Option<&'static HostPipeline>) -> Option<Check> {
    let twin_done = matches!(check::tally(e.program, 0).map(|t| t.standing()), Some(Standing::TwinPassed));
    let lds_atomics = e.lds_atomics.load(Relaxed);
    if !twin_done {
        let ask = crate::draw::CheckAsk { program: e.program, variant: 0, twin: true, lds_atomics };
        return Some(Check { sibling: None, ask });
    }
    let slot = e.testing.load(Relaxed);
    let (Some(sibling), Some(sib)) = (sibling(slot), e.sibs.get(usize::from(slot).wrapping_sub(1))) else {
        check::refused(Unchecked::Other);
        return None;
    };
    let ask = crate::draw::CheckAsk { program: e.program, variant: sib.variant.pack(), twin: false, lds_atomics };
    // (A frame with a shadow check is no duel frame.)
    duel::spoil_now();
    Some(Check { sibling: Some(sibling), ask })
}

// ---- B2g: the pixel programs' siblings (the plan's §5b, design-px §3) ----

/// Graphics pipelines of one pixel program its siblings are made for (design-b2 decision 7; 4
/// until 2026-12-24). A pixel program is drawn through a handful of pipelines (its vertex stages,
/// target formats, blend states); a sibling is checked, and so bound, only on the first one with
/// its slot made ([`checked_rows`], `arm_checks`): the others' draws run the stock pipeline. The
/// second is the fallback for a first whose sibling was refused (its pipeline differs, the host
/// refused it). Each costs [`MOST_SIBLINGS`] driver compiles on the siblings' worker before the
/// world, none in it.
pub(crate) const MOST_DRAW_PIPELINES: usize = 2;

/// Graphics siblings made in one run, all pixel programs (2026-12-24, "Tune my PC" on AMD cards).
/// The run plans at most [`TUNING_PROGRAMS`] programs under test with [`MOST_SIBLINGS`] each, and
/// [`MOST_PSOS`] (96) is the compute and pixel siblings' shared cap: pixel programs alone could
/// take all of it, 96 driver compiles at the load. 24 is [`MOST_DRAW_PIPELINES`] (2) for each of
/// 12 variants (4 programs, 3 siblings), about 1-3 s of the worker's time at 40-120 ms a compile,
/// inside the load (the fence waits for none: what is late is only counted). Past it, `cap`: the
/// variant is not counted not made and stays open for a later run (`tune::capped`, review
/// defect 4; [`MOST_PSOS`] is 128 now, room for the whole compute plan beside it).
pub(crate) const MOST_DRAW_PSOS: u32 = 24;

/// How a pixel sibling is made: `pipeline/make.rs`'s own, handed at its publish hook (its stage
/// translation and raw sibling are that module's).
pub(crate) struct DrawMaker {
    /// The pixel stage tuned with B1's knobs, checked against the stock one (bindings,
    /// [`signature_row`], not the same code), with both DXIL hashes.
    pub(crate) pixel: PixelMaker,
    /// The graphics pipeline of the stock vertex stage, the tuned pixel stage and the stock state,
    /// named by the label.
    pub(crate) draw: PipelineMaker,
}

pub(crate) type PixelMaker =
    fn(&Arc<Shader>, cmac_shader::emit::AmdKnobs, Option<cmac_shader::emit::RewriteChain>) -> Result<(Arc<Shader>, [u8; 16], [u8; 16]), abi::Refused>;
pub(crate) type PipelineMaker = fn(&Arc<Shader>, &Arc<Shader>, &GraphicsState, &str) -> Option<HostPipeline>;

/// B2g's identity rows: why a graphics pipeline or a pixel sibling is not tuned (design-px §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawRow {
    /// Not the same root signature object.
    Root,
    /// The translation's bindings or the pipeline's views differ.
    Inputs,
    InputSignature,
    OutputSignature,
    /// The shader flags word (`SFI0`).
    Flags,
    /// The rectangle geometry stage.
    Rects,
    /// The vertex buffer slots.
    Slots,
    Samples,
    SampleMask,
    /// A six-vertex tile variant (Rev 8's tiles).
    Tile,
    /// A quad mask variant.
    Quad,
    Mesh,
    BeerRr,
    /// An inline_v2 form (the stage's, or the pair a draw binds today).
    InlinePair,
    /// A lean or fallback form.
    Lean,
    /// Not one vertex and one pixel stage of the title's own programs, or no graphics state.
    Stages,
    /// Windows' commit headroom under 8 GiB.
    Headroom,
    /// After the fence before the world.
    Late,
    /// The pipelines' cap ([`MOST_DRAW_PIPELINES`], [`MOST_DRAW_PSOS`], [`MOST_PSOS`]).
    Cap,
    /// The host refused the pipeline, or what is not said above.
    Other,
}

impl DrawRow {
    pub(crate) const ALL: [DrawRow; 20] = [
        DrawRow::Root,
        DrawRow::Inputs,
        DrawRow::InputSignature,
        DrawRow::OutputSignature,
        DrawRow::Flags,
        DrawRow::Rects,
        DrawRow::Slots,
        DrawRow::Samples,
        DrawRow::SampleMask,
        DrawRow::Tile,
        DrawRow::Quad,
        DrawRow::Mesh,
        DrawRow::BeerRr,
        DrawRow::InlinePair,
        DrawRow::Lean,
        DrawRow::Stages,
        DrawRow::Headroom,
        DrawRow::Late,
        DrawRow::Cap,
        DrawRow::Other,
    ];

    /// Its words in the log and the meta.
    pub(crate) const fn words(self) -> &'static str {
        match self {
            DrawRow::Root => "root",
            DrawRow::Inputs => "inputs",
            DrawRow::InputSignature => "input signature",
            DrawRow::OutputSignature => "output signature",
            DrawRow::Flags => "flags",
            DrawRow::Rects => "rects",
            DrawRow::Slots => "slots",
            DrawRow::Samples => "samples",
            DrawRow::SampleMask => "sample mask",
            DrawRow::Tile => "tile",
            DrawRow::Quad => "quad",
            DrawRow::Mesh => "mesh",
            DrawRow::BeerRr => "Beer RR",
            DrawRow::InlinePair => "inline pair",
            DrawRow::Lean => "lean",
            DrawRow::Stages => "stages",
            DrawRow::Headroom => "headroom",
            DrawRow::Late => "late",
            DrawRow::Cap => "cap",
            DrawRow::Other => "other",
        }
    }

    /// Its lane in event 876 (`payload::learning::SIBLING_REFUSALS`): 0 inputs differ, 2 lean
    /// form, 3 pipeline, 4 memory, 5 capacity, 7 other.
    pub(crate) const fn lane(self) -> usize {
        match self {
            DrawRow::Inputs | DrawRow::InputSignature | DrawRow::OutputSignature | DrawRow::Flags => 0,
            DrawRow::Lean => 2,
            DrawRow::Root
            | DrawRow::Rects
            | DrawRow::Slots
            | DrawRow::Samples
            | DrawRow::SampleMask
            | DrawRow::Tile
            | DrawRow::Quad
            | DrawRow::Mesh
            | DrawRow::BeerRr
            | DrawRow::InlinePair
            | DrawRow::Stages => 3,
            DrawRow::Headroom => 4,
            DrawRow::Cap => 5,
            DrawRow::Late | DrawRow::Other => 7,
        }
    }

    /// The row of a field `abi::pipeline_difference` or `abi::Refused::Abi` names.
    fn of_field(field: &str) -> DrawRow {
        if let Some(row) = DrawRow::ALL.into_iter().find(|r| r.words() == field) {
            return row;
        }
        match field {
            "compute" => DrawRow::Mesh,
            "raw" => DrawRow::BeerRr,
            "views" | "heap_structures" => DrawRow::Inputs,
            _ if abi_field(field) => DrawRow::Inputs,
            _ => DrawRow::Other,
        }
    }
}

/// A field of the translation's bindings (`abi::abi_difference`'s names).
fn abi_field(field: &str) -> bool {
    [
        "stage",
        "user_data",
        "static_samplers",
        "samplers",
        "root_cbvs",
        "root_srvs",
        "root_uavs",
        "root_indexed_views",
        "half_views",
        "slot_views",
        "promoted",
        "vodka",
        "threads",
    ]
    .contains(&field)
}

/// B2g's refusals by [`DrawRow::ALL`].
static DRAW_REFUSED: [AtomicU64; DrawRow::ALL.len()] = [const { AtomicU64::new(0) }; DrawRow::ALL.len()];
/// Graphics siblings made.
static DRAWS_MADE: AtomicU32 = AtomicU32::new(0);
/// The graphics pipelines the hook took, by key (each once).
static DRAW_SEEN: Mutex<Option<HashSet<PipelineKey>>> = Mutex::new(None);
/// Before the fence: (stock `pso` address, slot, the sibling, its program).
static DRAWS: Mutex<Vec<(usize, u8, &'static HostPipeline, &'static Entry)>> = Mutex::new(Vec::new());
/// Any graphics sibling made by the fence: draws ask (one `Acquire` load otherwise).
static DRAWS_READY: AtomicBool = AtomicBool::new(false);
/// At the fence: the stock graphics pipelines with a sibling, sorted by `pso` address.
static FROZEN_DRAWS: OnceLock<Vec<DrawSlot>> = OnceLock::new();

/// One stock graphics pipeline with siblings, at the fence.
struct DrawSlot {
    pso: usize,
    entry: &'static Entry,
    /// By slot - 1.
    sibs: [Option<&'static HostPipeline>; MOST_SIBLINGS],
    /// By slot - 1: this row's sibling is the program's checked one ([`checked_rows`]), the only
    /// one bound.
    checked: [bool; MOST_SIBLINGS],
    /// An inline_v2 pair was met at a draw of it: it runs today's, and is counted once.
    inline_met: AtomicBool,
}

/// A refusal by row `row`: its count and its lane in event 876.
fn refuse_draw(row: DrawRow) {
    DRAW_REFUSED[row as usize].fetch_add(1, Relaxed);
    if row == DrawRow::Late {
        LATE.fetch_add(1, Relaxed);
    } else {
        refuse(row.lane());
    }
}

/// B2g's refusals so far, by row, for the black box (event 876's pixel rows, the meta
/// `shader.tune.draws`).
pub(crate) fn draw_refusals() -> [(&'static str, u64); DrawRow::ALL.len()] {
    std::array::from_fn(|i| (DrawRow::ALL[i].words(), DRAW_REFUSED[i].load(Relaxed)))
}

/// What the hook sees of a stock graphics pipeline (pure, for [`hook_row`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DrawFacts {
    pub(crate) mesh: bool,
    pub(crate) beer: bool,
    pub(crate) quad: bool,
    pub(crate) tile: bool,
    pub(crate) inline: bool,
    pub(crate) lean: bool,
    /// One vertex and one pixel stage of the title's own programs, with its graphics state.
    pub(crate) two_stages: bool,
    /// 2026-12-25 (the cut plan's X5): one mesh and one pixel stage (no amplification stage) of the
    /// title's own programs, with its graphics state: what a forced pixel program takes besides
    /// [`Self::two_stages`] ([`forced_hook_row`]).
    pub(crate) mesh_pair: bool,
}

impl DrawFacts {
    fn of(p: &HostPipeline, shaders: &[Arc<Shader>], state: bool) -> DrawFacts {
        let stages_are = |names: &[&str]| p.stages.len() == names.len() && p.stages.iter().zip(names).all(|(s, n)| s.shader.stage == *n);
        let own = |names: &[&str]| {
            state
                && stages_are(names)
                && shaders.len() == 2
                && shaders.iter().zip(&p.stages).all(|(a, b)| Arc::ptr_eq(a, &b.shader))
                && p.stages.iter().all(|s| s.shader.container_len() != 0)
        };
        DrawFacts {
            mesh: p.mesh,
            beer: p.raw.is_some(),
            quad: p.quad_stage || p.stages.iter().any(|s| s.quad),
            tile: p.tile_pso.is_some(),
            inline: p.stages.iter().any(|s| s.inline.plan.is_some()),
            lean: p.stages.iter().any(|s| s.lean.is_some() || s.fallback),
            two_stages: own(&["vertex", "pixel"]),
            mesh_pair: p.mesh && own(&["mesh", "pixel"]),
        }
    }
}

/// The first identity row a stock graphics pipeline fails at the hook, `None` if its pixel
/// program may be tuned in it.
pub(crate) fn hook_row(f: &DrawFacts) -> Option<DrawRow> {
    [
        (f.mesh, DrawRow::Mesh),
        (f.beer, DrawRow::BeerRr),
        (f.quad, DrawRow::Quad),
        (f.tile, DrawRow::Tile),
        (f.inline, DrawRow::InlinePair),
        (f.lean, DrawRow::Lean),
        (!f.two_stages, DrawRow::Stages),
    ]
    .into_iter()
    .find(|(failed, _)| *failed)
    .map(|(_, row)| row)
}

/// 2026-12-25 (the cut plan's X5). [`hook_row`] for a forced pixel program (`CMAC_TUNE_FORCE`): a
/// mesh + pixel pipeline is taken as a vertex + pixel one is. Its sibling is made by the same
/// maker (`pipeline/make.rs` `tuned_draw`: `HostPipeline::new` of the stock first stage, the
/// variant's pixel stage and the stock state, which builds a mesh pipeline for a mesh stage), the
/// pixel stage's signatures and flags byte-equal to the stock's and the pipeline's rows
/// ([`draw_row`]) equal; mesh dispatches, direct and indirect, pick in `prepare_variant` as draws
/// do. Every other row stands (Beer RR, quad, tile, inline, lean, other stages).
pub(crate) fn forced_hook_row(f: &DrawFacts) -> Option<DrawRow> {
    let mesh_pair = f.mesh && f.mesh_pair;
    hook_row(&DrawFacts { mesh: f.mesh && !mesh_pair, two_stages: f.two_stages || mesh_pair, ..*f })
}

/// The first of the input signature, the output signature and the shader flags in which the
/// pixel code `variant` differs from `stock` (byte-equal parts, or both absent); `Other` for a
/// container that does not parse.
pub(crate) fn signature_row(stock: &[u8], variant: &[u8]) -> Option<DrawRow> {
    use cmac_shader::{Container, FourCC};
    let (Ok(a), Ok(b)) = (Container::parse(stock), Container::parse(variant)) else {
        return Some(DrawRow::Other);
    };
    [(FourCC::ISG1, DrawRow::InputSignature), (FourCC::OSG1, DrawRow::OutputSignature), (FourCC::SFI0, DrawRow::Flags)]
        .into_iter()
        .find(|&(part, _)| a.part(part).map(|p| p.data) != b.part(part).map(|p| p.data))
        .map(|(_, row)| row)
}

/// What a made graphics pipeline is bound by and drawn with, of [`draw_row`]'s rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DrawShape {
    pub(crate) shape: Shape,
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
}

impl DrawShape {
    fn of(p: &HostPipeline) -> DrawShape {
        DrawShape { shape: Shape::of(p), samples: p.samples, sample_mask: p.sample_mask }
    }
}

/// The first identity row in which sibling `b` differs from stock pipeline `a` (design-px §3:
/// rects, tile, slots, samples and the sample mask first, then `abi::pipeline_difference`'s
/// fields: the root signature object, the views, quad, lean, Beer RR), `None` if `b` may be
/// bound in its place.
pub(crate) fn draw_row(a: &DrawShape, b: &DrawShape) -> Option<DrawRow> {
    let rows = [
        (a.shape.rects != b.shape.rects, DrawRow::Rects),
        (a.shape.tile != b.shape.tile, DrawRow::Tile),
        (a.shape.slots != b.shape.slots, DrawRow::Slots),
        (a.samples != b.samples, DrawRow::Samples),
        (a.sample_mask != b.sample_mask, DrawRow::SampleMask),
    ];
    if let Some((_, row)) = rows.into_iter().find(|(differs, _)| *differs) {
        return Some(row);
    }
    abi::pipeline_difference(&a.shape, &b.shape).map(DrawRow::of_field)
}

/// The graphics arm of [`made`]: the stock graphics pipeline `p` (made of `shaders` and `state`,
/// known by `key`) of a planned pixel program has its siblings queued, once a pipeline, at most
/// [`MOST_DRAW_PIPELINES`] a program. Nothing without `CMAC_TUNE_DRAWS` or a forced entry (two loads;
/// 2026-12-25, the cut plan's X5: a forced pixel program, [`FORCED_ANY`]).
fn made_draw(p: &HostPipeline, key: PipelineKey, shaders: &[Arc<Shader>], state: Option<&Arc<GraphicsState>>, maker: &DrawMaker) {
    let tuning = crate::new_work::tune_draws();
    if !tuning && !FORCED_ANY.load(Relaxed) {
        return;
    }
    let Some(pixel) = p.stages.iter().find(|s| s.shader.stage == "pixel") else { return };
    let Some(program) = u64::from_str_radix(&pixel.shader.hash, 16).ok() else { return };
    // (2026-12-25, the cut plan's X5: a forced pixel program's pipelines are taken with or without
    // `CMAC_TUNE_DRAWS`, through the same identity rows; the tuning's own only with it.)
    let Some(e) = entry(program).filter(|e| e.forced || tuning) else { return };
    e.draw.store(true, Relaxed);
    // (The duels and the scheduler know it as a pixel program before the listing saw it.)
    if !e.forced {
        duel::note_draw_program(program);
    }
    if !lock(&DRAW_SEEN).get_or_insert_with(HashSet::new).insert(key) {
        return;
    }
    let facts = DrawFacts::of(p, shaders, state.is_some());
    // (2026-12-25, X5: a forced program's mesh + pixel pipelines too, `forced_hook_row`.)
    if let Some(row) = if e.forced { forced_hook_row(&facts) } else { hook_row(&facts) } {
        refuse_draw(row);
        tracing::debug!(program = %format!("{program:016x}"), "self-tuning: a pixel program's pipeline not taken ({})", row.words());
        return;
    }
    if usize::from(e.draw_pipelines.fetch_add(1, Relaxed)) >= MOST_DRAW_PIPELINES {
        refuse_draw(DrawRow::Cap);
        return;
    }
    let (Some(state), [vertex, pixel_shader]) = (state, shaders) else { return };
    let stock = Arc::new(DrawShape::of(p));
    let stock_pso = p.pso.as_raw() as usize;
    for (i, sib) in e.sibs.iter().enumerate() {
        let slot = i as u8 + 1;
        let v = sib.variant;
        let (vertex, pixel_shader, state, stock) = (vertex.clone(), pixel_shader.clone(), state.clone(), stock.clone());
        let (make_pixel, make_draw_fn) = (maker.pixel, maker.draw);
        let job = crate::pipeline::side_job(crate::pipeline::SideJob {
            key: format!("tune:{program:016x}:{:016x}:{key}", v.pack()),
            make: Box::new(move || {
                let draw = Draw { stock_pso, vertex: &vertex, pixel: &pixel_shader, state: &state, stock: &stock };
                make_draw(e, slot, &draw, make_pixel, make_draw_fn);
            }),
            crashed: Box::new(move || {
                refuse(7);
                if e.forced {
                    forced_not_made(program, v, "the compiler crashed making its pixel pipeline");
                } else {
                    super::refused(program, v, super::Refusal::CompileCrash);
                }
            }),
        });
        if !job {
            refuse_draw(DrawRow::Late);
        }
    }
}

/// One stock graphics pipeline a sibling is made for.
struct Draw<'a> {
    stock_pso: usize,
    vertex: &'a Arc<Shader>,
    pixel: &'a Arc<Shader>,
    state: &'a GraphicsState,
    stock: &'a DrawShape,
}

/// Makes sibling `slot` of pixel program `e` for stock pipeline `d`, on the siblings' worker: the
/// variant's pixel stage once ([`DrawMaker::pixel`], B5's DXIL rule), then its pipeline
/// ([`DrawMaker::draw`]) and [`draw_row`].
fn make_draw(e: &'static Entry, slot: u8, d: &Draw<'_>, make_pixel: PixelMaker, make_pipeline: PipelineMaker) {
    let sib = &e.sibs[usize::from(slot) - 1];
    let (program, v) = (e.program, sib.variant);
    // (2026-12-25, the cut plan's X5: a forced entry keeps no record of the tuning's; what is not
    // made is said by `forced_not_made`, and it runs the stock pipeline.)
    let note = |why: &str, record: &dyn Fn()| if e.forced { forced_not_made(program, v, why) } else { record() };
    if CLOSED.load(Acquire) {
        refuse_draw(DrawRow::Late);
        return;
    }
    if v.replacement != 0 || v.constants != 0 {
        // (Folder recipes and C1's constants are not made here in v1.)
        refuse_draw(DrawRow::Other);
        note("a folder recipe or constants", &|| super::not_made(program, v));
        return;
    }
    // (2026-12-25, the cut plan's PO-K7: a forced entry's rewrite chain, with or without knobs.)
    let chain = if e.forced { forced_chain(program) } else { None };
    let knobs = match cmac_shader::emit::AmdKnobs::from_word(v.knobs) {
        Ok(k) if !k.is_empty() || chain.is_some() => k,
        _ => {
            refuse_draw(DrawRow::Other);
            note("no knob B1 takes", &|| super::not_made(program, v));
            return;
        }
    };
    if MADE.load(Relaxed) >= MOST_PSOS || DRAWS_MADE.load(Relaxed) >= MOST_DRAW_PSOS {
        refuse_draw(DrawRow::Cap);
        // (The budget's, not the variant's: open for a later run, review defect 4.)
        note("the siblings' pipelines are all taken", &|| super::capped(program, v));
        return;
    }
    if crate::pipeline::commit_headroom().is_some_and(|h| h < ROOM) {
        refuse_draw(DrawRow::Headroom);
        note("too little commit headroom", &|| super::refused(program, v, super::Refusal::OverBudget));
        return;
    }
    let pixel = sib.pixel.get_or_init(|| {
        if e.forced {
            // (As `make_forced`: the translator's tuning part on for this translation alone.)
            let parts = cmac_shader::emit::new_work_bits() | cmac_shader::emit::NEW_WORK_TUNE;
            return match cmac_shader::emit::with_new_work(parts, || make_pixel(d.pixel, knobs, chain)) {
                Ok((shader, ..)) => Some((shader, USE_CHOICE)),
                Err(why) => {
                    let row = match &why {
                        abi::Refused::Abi(field) => DrawRow::of_field(field),
                        _ => DrawRow::Other,
                    };
                    DRAW_REFUSED[row as usize].fetch_add(1, Relaxed);
                    refuse(why.lane());
                    forced_not_made(program, v, &format!("{why:?}"));
                    None
                }
            };
        }
        super::making(program, v);
        match make_pixel(d.pixel, knobs, None) {
            Ok((shader, orig, var)) => match super::made(program, v, orig, var) {
                super::Use::Original => {
                    tracing::debug!(program = %format!("{program:016x}"), "self-tuning: a pixel sibling made and not usable (its verdict)");
                    None
                }
                super::Use::UnderTest => Some((shader, USE_TEST)),
                super::Use::Sibling => Some((shader, USE_CHOICE)),
            },
            Err(why) => {
                let row = match &why {
                    abi::Refused::Abi(field) => DrawRow::of_field(field),
                    _ => DrawRow::Other,
                };
                DRAW_REFUSED[row as usize].fetch_add(1, Relaxed);
                refuse(why.lane());
                tracing::info!(program = %format!("{program:016x}"), variant = %format!("{:016x}", v.pack()), "self-tuning: a pixel sibling not made ({why:?})");
                if why.lasting() {
                    super::refused(program, v, super::Refusal::Abi);
                } else {
                    super::not_made(program, v);
                }
                None
            }
        }
    });
    let Some((pixel, usable)) = pixel.clone() else { return };
    let label = format!("{slot} {:08x}", v.knobs);
    let Some(made) = make_pipeline(d.vertex, &pixel, d.state, &label) else {
        refuse_draw(DrawRow::Other);
        note("its pipeline not made", &|| super::not_made(program, v));
        return;
    };
    if let Some(row) = draw_row(d.stock, &DrawShape::of(&made)) {
        refuse_draw(row);
        tracing::info!(program = %format!("{program:016x}"), "self-tuning: a pixel sibling's pipeline differs ({})", row.words());
        note(&format!("its pipeline differs ({})", row.words()), &|| super::refused(program, v, super::Refusal::Abi));
        return;
    }
    let _g = lock(&PUBLISH);
    if CLOSED.load(Acquire) {
        refuse_draw(DrawRow::Late);
        // (Made, not usable this run unless an earlier pipeline of it was published in time.)
        if sib.made.get().is_none() {
            note("made after the fence", &|| super::late(program, v));
        }
        return;
    }
    let made: &'static HostPipeline = Box::leak(Box::new(made));
    lock(&DRAWS).push((d.stock_pso, slot, made, e));
    let _ = sib.made.set(made);
    sib.usable.store(usable, Relaxed);
    MADE.fetch_add(1, Relaxed);
    DRAWS_MADE.fetch_add(1, Relaxed);
}

/// At the fence (after [`CLOSED`]: nothing is pushed any more): the graphics siblings made, by stock
/// pipeline, sorted; each pixel program's first stock pipeline becomes its `stock_pso` (the one
/// its checks are armed on).
fn freeze_draws() -> Vec<DrawSlot> {
    let mut made = std::mem::take(&mut *lock(&DRAWS));
    made.sort_by_key(|&(pso, slot, ..)| (pso, slot));
    let mut slots: Vec<DrawSlot> = Vec::new();
    for (pso, slot, pipeline, e) in made {
        if slots.last().is_none_or(|s| s.pso != pso) {
            slots.push(DrawSlot { pso, entry: e, sibs: [None; MOST_SIBLINGS], checked: [false; MOST_SIBLINGS], inline_met: AtomicBool::new(false) });
            let _ = e.stock_pso.compare_exchange(0, pso, Relaxed, Relaxed);
        }
        if let Some(s) = slots.last_mut().and_then(|s| s.sibs.get_mut(usize::from(slot) - 1)) {
            *s = Some(pipeline);
        }
    }
    let rows: Vec<(u64, [bool; MOST_SIBLINGS])> = slots.iter().map(|s| (s.entry.program, s.sibs.map(|p| p.is_some()))).collect();
    for (s, checked) in slots.iter_mut().zip(checked_rows(&rows)) {
        s.checked = checked;
    }
    slots
}

/// Which row's sibling of each slot is the checked one (pure, 2026-12-24): of a program's rows
/// (stock pipelines, in the frozen order), the first with that slot made, the same row
/// `arm_checks` arms the check on. Only it binds the sibling (duel, confirmation, choice): a
/// sibling is proved on the pipeline its checks ran on, never on another stock pipeline (other
/// target formats, blend state, vertex stage), whose draws run the stock pipeline.
fn checked_rows(rows: &[(u64, [bool; MOST_SIBLINGS])]) -> Vec<[bool; MOST_SIBLINGS]> {
    let mut seen: Vec<(u64, [bool; MOST_SIBLINGS])> = Vec::new();
    rows.iter()
        .map(|&(program, made)| {
            let i = match seen.iter().position(|s| s.0 == program) {
                Some(i) => i,
                None => {
                    seen.push((program, [false; MOST_SIBLINGS]));
                    seen.len() - 1
                }
            };
            std::array::from_fn(|k| {
                let first = made[k] && !seen[i].1[k];
                seen[i].1[k] |= made[k];
                first
            })
        })
        .collect()
}

/// The meta line of the pixel siblings at the fence; `None` with `CMAC_TUNE_DRAWS` off.
fn draws_line(pipelines: usize, programs: usize) -> Option<String> {
    if !crate::new_work::tune_draws() {
        return None;
    }
    let refused: Vec<String> = draw_refusals().iter().filter(|(_, n)| *n > 0).map(|(w, n)| format!("{w} {n}")).collect();
    Some(format!(
        "{programs} pixel programs, {} siblings made for {pipelines} pipelines, refused: {}",
        DRAWS_MADE.load(Relaxed),
        if refused.is_empty() { "none".to_owned() } else { refused.join(", ") }
    ))
}

/// What the plan's programs showed by the fence (2026-12-28, to-do item 9: "0 pixel programs"
/// with the pixel tuning on said nothing of why). The tuning's own programs only, not forced ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DrawsSeen {
    /// Programs in the plan.
    planned: usize,
    /// Of them, seen as a compute program (a compute pipeline of theirs reached the hook).
    compute: usize,
    /// Seen as a pixel program (a graphics pipeline of theirs reached the hook).
    pixel: usize,
    /// Pixel programs with a sibling frozen for the world.
    frozen_programs: usize,
}

impl DrawsSeen {
    fn of(table: &[&'static Entry]) -> DrawsSeen {
        let own = || table.iter().filter(|e| !e.forced);
        DrawsSeen {
            planned: own().count(),
            compute: own().filter(|e| !e.draw.load(Relaxed) && e.stock_pso.load(Relaxed) != 0).count(),
            pixel: own().filter(|e| e.draw.load(Relaxed)).count(),
            frozen_programs: 0,
        }
    }
}

/// Why no pixel program has a sibling for the world, pure (to-do item 9); `None` when one has.
/// `refused`: the graphics pipelines not taken ([`draw_refusals`]); `made`: graphics siblings made.
fn draws_why(s: DrawsSeen, refused: u64, made: u32) -> Option<String> {
    if s.frozen_programs > 0 {
        return None;
    }
    let unseen = s.planned.saturating_sub(s.compute + s.pixel);
    Some(if s.planned == 0 {
        "nothing planned: the saved hot list names no program yet (pixel programs are timed only while the pixel \
         tuning lists, after the fence; a run that lists them plans them at the next start)"
            .to_owned()
    } else if s.pixel == 0 && unseen == 0 {
        format!(
            "all {} planned programs are compute programs: the saved hot list held no pixel program among the heaviest \
             (pixel programs enter it only from a run with the pixel tuning on; the next run with it plans them)",
            s.planned
        )
    } else if s.pixel == 0 {
        format!(
            "{unseen} of {} planned programs reached the hook as neither compute nor pixel before the fence (not made at \
             the preparation, or their pipelines left out); {} were compute",
            s.planned, s.compute
        )
    } else if made == 0 && refused > 0 {
        format!("{} planned pixel programs, every graphics pipeline of theirs refused ({refused}; see refused)", s.pixel)
    } else if made == 0 {
        format!("{} planned pixel programs, no sibling made before the fence (late or refused by the translator)", s.pixel)
    } else {
        format!("{} planned pixel programs, {made} siblings made, none frozen (none usable at the fence)", s.pixel)
    })
}

/// The why line and meta `shader.tune.draws_why` (to-do item 9): with the pixel tuning on, on an
/// AMD card only, when no pixel program has a sibling for the world.
fn draws_why_said(s: DrawsSeen) {
    if !crate::new_work::tune_draws() || !amd() {
        return;
    }
    let refused: u64 = draw_refusals().iter().map(|(_, n)| n).sum();
    let Some(why) = draws_why(s, refused, DRAWS_MADE.load(Relaxed)) else { return };
    tracing::info!("self-tuning pixel siblings: none for the world: {why}");
    if bb::running() {
        bb::set_meta("shader.tune.draws_why", &why);
    }
}

/// Whether any graphics sibling was made in this run: one `Acquire` load (false with
/// `CMAC_TUNE_DRAWS` off, on every card until Gate B-px).
#[inline(always)]
pub(crate) fn draws_ready() -> bool {
    DRAWS_READY.load(Acquire)
}

/// The one pick (F4's contract) for a draw of stock graphics pipeline `stock`, once
/// [`draws_ready`]: as [`pick`] for a dispatch, with the sibling of this stock pipeline. `inline`:
/// the draw binds an inline_v2 pair today, which is kept (slot 0 is what runs today; counted once
/// a pipeline).
pub(crate) fn pick_draw(stock: &HostPipeline, inline: bool) -> Option<Pick> {
    pick_draw_at(stock.pso.as_raw() as usize, inline)
}

fn pick_draw_at(pso: usize, inline: bool) -> Option<Pick> {
    let f = FROZEN_DRAWS.get()?;
    // (sc-everything-08: refused before the search where the rows' filter is built and has no bit
    // of `pso`; with no filter, every run with CMAC_AMD_TUNE_PICK_FILTER off, the search as before.)
    if !crate::amd_speed::draw_indirect::tune_pick::may_hold(pso) {
        return None;
    }
    let Ok(at) = f.binary_search_by_key(&pso, |s| s.pso) else {
        crate::amd_speed::draw_indirect::tune_pick::slow_miss();
        return None;
    };
    let row = &f[at];
    if inline {
        if !row.inline_met.swap(true, Relaxed) {
            refuse_draw(DrawRow::InlinePair);
        }
        return None;
    }
    let e = row.entry;
    // (2026-12-25, the cut plan's X5: a forced pixel program binds its sibling on every row it was
    // made for, each made from that row's own vertex stage and state and checked by `draw_row`;
    // no duel, check or count of the tuning's.)
    if e.forced {
        let i = usize::from(e.current.load(Relaxed)).checked_sub(1)?;
        return row.sibs.get(i).copied().flatten().map(|b| Pick { bind: Some(b), ticket: None, check: None });
    }
    // (Only the checked row's sibling binds: [`checked_rows`].)
    let sibling = |slot: u8| {
        let i = usize::from(slot).checked_sub(1)?;
        if !*row.checked.get(i)? {
            return None;
        }
        row.sibs.get(i).copied().flatten()
    };
    // (Counted for the scheduler's parking only on a row whose sibling may be checked: a program
    // drawn only through its other pipelines is parked, not held armed for ever.)
    if row.checked.contains(&true) {
        e.dispatches.fetch_add(1, Relaxed);
    }
    // (A draw's exactness check is not picked here: the draw call asks `check::draws::wants` with the
    // pipeline bound, the stock one, which is what this gives outside a duel. 2026-12-24, the wave-5 merge.)
    if super::ACTIVE.load(Relaxed) == e.program
        && let Some(t) = duel::ticket(e.program)
    {
        let bind = if t.arm() == Arm::Variant && !AA_RUNNING.load(Relaxed) { sibling(e.testing.load(Relaxed)) } else { None };
        return Some(Pick { bind, ticket: Some(t), check: None });
    }
    if duel::active()
        && let Some(t) = duel::confirm_ticket(e.program)
    {
        let bind = if t.arm() == Arm::Variant { sibling(e.confirming.load(Relaxed)) } else { None };
        return Some(Pick { bind, ticket: None, check: None });
    }
    let under_check = super::ACTIVE.load(Relaxed) == e.program && check::draws::armed_stock() == pso;
    let k = draw_slot(e.current.load(Relaxed), under_check)?;
    sibling(k).map(|b| Pick { bind: Some(b), ticket: None, check: None })
}

/// The slot a draw outside a duel binds (pure): the program's slot (0, the original: none), but
/// the stock pipeline while that pipeline is armed for a check of its program (2026-12-24: the
/// draws' gate asks for the stock pipeline bound, so a saved winner bound in its place would keep
/// every check of the program's other variants from running; both are exact, so the picture is
/// the same).
const fn draw_slot(current: u8, under_check: bool) -> Option<u8> {
    if current == 0 || under_check { None } else { Some(current) }
}

// ---- Each second and each frame ----

/// What runs for the armed program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Dueling,
    Confirming,
}

#[derive(Default)]
struct Driver {
    armed: Option<(u64, VariantId)>,
    phase: Phase,
    /// The checks fed to B5 so far, by (program, variant): matched, differed.
    fed: HashMap<(u64, u64), (u32, u32)>,
    listing_s: u32,
    idle_s: u32,
    session_open: bool,
    /// The winners a confirmation ran for (not asked again in the run).
    confirmed: Vec<(u64, VariantId)>,
}

static DRIVER: Mutex<Option<Driver>> = Mutex::new(None);

/// Arms B3's check of `e`'s sibling `slot` (variant `v`), one every `every`: a compute program's on
/// its stock pipeline (`check::arm`), a pixel program's through the draws' own gate
/// (`check::draws::arm`, "Tune my PC" with `CMAC_TUNE_DRAWS` only) on the first stock graphics
/// pipeline that has that slot made, so the check runs the sibling under test.
fn arm_checks(e: &Entry, v: VariantId, slot: u8, every: u64) -> bool {
    if !e.draw.load(Relaxed) {
        return check::arm(e.stock_pso.load(Relaxed), every);
    }
    let Some(i) = usize::from(slot).checked_sub(1) else { return false };
    let row = FROZEN_DRAWS.get().and_then(|f| f.iter().find(|r| std::ptr::eq(r.entry, e) && r.sibs.get(i).copied().flatten().is_some()));
    let Some(row) = row else { return false };
    let sibling = row.sibs[i].map(|s| (s, v.pack()));
    check::draws::arm(check::draws::Armed { program: e.program, stock: row.pso, sibling }, every)
}

/// No check of either kind runs any more.
fn disarm_checks() {
    check::disarm();
    check::draws::disarm();
}

/// Once a second, right after [`super::second`] (`host.rs`): runs the check, the duel, the
/// confirmation and the listing for what the scheduler armed. Returns at once unless the tuning
/// is at work (one load).
pub(crate) fn second(fps: f64, gpu_ms: f64) {
    if !matches!(super::mode(), super::Mode::Play | super::Mode::Session) {
        return;
    }
    let mut g = lock(&DRIVER);
    let d = g.get_or_insert_with(Driver::default);
    // What finished.
    if let Some(v) = duel::poll() {
        AA_RUNNING.store(false, Relaxed);
        if !v.aa
            && let Some(out) = duel_outcome(v.outcome, v.a_ns, v.b_ns, v.stats.mad, v.frames_used[1])
        {
            super::dueled(v.program, v.variant, out);
        }
        if d.phase == Phase::Dueling {
            d.phase = Phase::Idle;
        }
    }
    if let Some(c) = duel::confirm_poll() {
        let set: Vec<(u64, VariantId)> =
            c.set.iter().filter_map(|&(p, slot)| Some((p, entry(p)?.sibs.get(usize::from(slot).checked_sub(1)?)?.variant))).collect();
        match c.outcome {
            duel::ConfirmOutcome::Kept => super::whole_frame(&set, &[]),
            duel::ConfirmOutcome::Dropped => super::whole_frame(&[], &set),
            _ => {}
        }
        for &(p, _) in &c.set {
            if let Some(e) = entry(p) {
                e.confirming.store(0, Relaxed);
            }
        }
        if d.phase == Phase::Confirming {
            d.phase = Phase::Idle;
        }
    }
    // A pixel program whose draws were all refused (`check::draws::GIVE_UP_AFTER` in a row): it
    // settles unchecked, so the scheduler moves on next second and nothing of it is used.
    if let Some(program) = check::draws::take_gave_up()
        && let Some(e) = entry(program)
    {
        settle_unchecked(e);
    }
    let armed = super::armed();
    let active = super::ACTIVE.load(Relaxed);
    // A new armed program (or none): what ran for the last one stops.
    if armed.map(|a| (a.0, a.1)) != d.armed {
        if let Some((p, _)) = d.armed
            && let Some(e) = entry(p)
        {
            e.testing.store(0, Relaxed);
        }
        if d.phase == Phase::Dueling {
            duel::stop(duel::Abort::Stopped);
            AA_RUNNING.store(false, Relaxed);
        }
        if d.phase != Phase::Confirming {
            disarm_checks();
            d.phase = Phase::Idle;
        }
        d.armed = armed.map(|a| (a.0, a.1));
        if let Some((p, v, _)) = armed
            && let Some(e) = entry(p)
        {
            e.testing.store(e.slot_of(v).unwrap_or(0), Relaxed);
        }
    }
    let mut checking = false;
    match armed {
        Some((p, v, state)) if active == p && d.phase != Phase::Confirming => {
            duel::listing_stop();
            let e = entry(p);
            let slot = e.and_then(|e| e.slot_of(v)).unwrap_or(0);
            let made = e.is_some_and(|e| e.sibling(slot).is_some());
            let arm = |every: u64| e.is_some_and(|e| arm_checks(e, v, slot, every));
            if !made {
                // (Armed but not made this run: the scheduler parks it for want of dispatches.)
            } else if state.may_duel() {
                if d.phase != Phase::Dueling {
                    // (A pixel program's duels have their own A/A, §5b.)
                    let aa = !duel::aa_passed_for(p);
                    match duel::start(p, slot, v, aa) {
                        Ok(()) => {
                            AA_RUNNING.store(aa, Relaxed);
                            d.phase = Phase::Dueling;
                        }
                        Err(why) => tracing::debug!(program = %format!("{p:016x}"), "self-tuning: no duel ({})", why.words()),
                    }
                    // B3's tripwire while a variant proved only in this run runs live.
                    if state == Verdict::CheckedThisRun && arm(check::EVERY_TRIPWIRE) {
                        d.session_open = true;
                    } else if state != Verdict::CheckedThisRun {
                        disarm_checks();
                    }
                }
                checking = state == Verdict::CheckedThisRun;
            } else if d.phase != Phase::Checking {
                if arm(u64::from(super::check_every().max(1))) {
                    d.phase = Phase::Checking;
                    d.session_open = true;
                }
                checking = true;
            } else {
                checking = true;
            }
        }
        Some(_) => {
            // Armed, but no work this second (a menu, a scene break): nothing is checked.
            if d.phase == Phase::Checking {
                disarm_checks();
                d.phase = Phase::Idle;
            }
        }
        None => {
            if d.phase == Phase::Checking {
                disarm_checks();
                d.phase = Phase::Idle;
            }
            // "Tune my PC": the winners as a whole frame, once each.
            if super::mode() == super::Mode::Session && d.phase == Phase::Idle {
                confirm(d, fps, gpu_ms);
            }
            if d.phase == Phase::Idle && !duel::listing() {
                let _ = duel::listing_start();
            }
        }
    }
    CHECKING.store(checking || d.phase == Phase::Checking, Relaxed);
    // The listing's sums into the hot list.
    if duel::listing() {
        d.listing_s += 1;
        if d.listing_s >= LISTING_TAKE_S {
            d.listing_s = 0;
            let l = duel::listing_take();
            note_listed(l.programs.iter().filter(|t| t.draw).map(|t| t.program));
            let hot: Vec<(u64, u32)> =
                l.programs.iter().take(super::sched::HOT).map(|t| (t.program, (t.ms_a_frame * 1000.0).round().min(f64::from(u32::MAX)) as u32)).collect();
            if !hot.is_empty() {
                super::hot(&hot);
            }
        }
    }
    // The check's card objects go once nothing is checked for a while.
    if CHECKING.load(Relaxed) {
        d.idle_s = 0;
    } else if d.session_open {
        d.idle_s += 1;
        if d.idle_s >= CLOSE_AFTER_S {
            check::close();
            d.session_open = false;
        }
    }
}

/// What B5 keeps of a finished duel (not an A/A check): faster, slower, or a tie (a tie or an inconclusive duel
/// keeps the original); nothing for an abort or a nomination (the latter waits for "Tune my PC"'s own
/// confirmation). `mad` is the spread of `ln(B/A)`, given in ns of arm A.
fn duel_outcome(outcome: duel::Outcome, a_ns: f64, b_ns: f64, mad: f64, frames: u32) -> Option<super::DuelOutcome> {
    let faster = match outcome {
        duel::Outcome::Faster => Some(true),
        duel::Outcome::Slower => Some(false),
        duel::Outcome::NotFaster | duel::Outcome::Inconclusive => None,
        duel::Outcome::Nominated | duel::Outcome::Aborted(_) => return None,
    };
    let ns = |x: f64| x.max(0.0).min(f64::from(u32::MAX)) as u32;
    Some(super::DuelOutcome { faster, orig_ns: ns(a_ns), var_ns: ns(b_ns), mad_ns: ns(mad * a_ns), frames })
}

/// The checks of tally `t` not yet given to B5 (`fed` is what was): new matches, new differences.
fn news(fed: &mut (u32, u32), t: &check::Tally) -> (u32, u32) {
    let new = (t.matched.saturating_sub(fed.0), t.differed.saturating_sub(fed.1));
    *fed = (t.matched, t.differed);
    new
}

/// Starts the whole-frame confirmation of the winners made in this run (not asked before), of
/// those the end marker named at open (`tune::confirmable`); the rest wait for the next session.
fn confirm(d: &mut Driver, fps: f64, gpu_ms: f64) {
    let listed = super::confirmable();
    let won: Vec<(u64, VariantId)> = super::won().into_iter().filter(|w| !d.confirmed.contains(w) && listed.contains(w)).collect();
    let set: Vec<(u64, u8, VariantId)> = won
        .iter()
        .filter_map(|&(p, v)| {
            let e = entry(p)?;
            let slot = e.slot_of(v)?;
            e.sibling(slot)?;
            Some((p, slot, v))
        })
        .collect();
    let (set, waiting) = one_per_program(set, duel::CONFIRM_MAX);
    if waiting > 0 {
        tracing::info!(waiting, "self-tuning: one winner a program per confirmation: the others wait for the next");
    }
    if set.is_empty() {
        return;
    }
    // The frames are the card's when its busy time fills the second (no cap holding them).
    let card_bound = fps > 0.0 && gpu_ms * fps >= 900.0;
    for &(p, slot, _) in &set {
        if let Some(e) = entry(p) {
            e.confirming.store(slot, Relaxed);
        }
    }
    match duel::confirm_start(&set, card_bound) {
        Ok(()) => {
            d.phase = Phase::Confirming;
            d.confirmed.extend(set.iter().map(|s| (s.0, s.2)));
        }
        Err(why) => {
            for &(p, _, _) in &set {
                if let Some(e) = entry(p) {
                    e.confirming.store(0, Relaxed);
                }
            }
            tracing::debug!("self-tuning: no confirmation ({})", why.words());
        }
    }
}

/// The whole-frame confirmation set: at most `most`, and at most one winner of a program (its
/// first; `tune::won` gives the best ratio first). A program has one `confirming` slot and the
/// confirmation ticket matches by program, so a second winner of it would not run, yet be
/// adopted on Kept (review 2026-12-24, defect 2). The others wait for a later confirmation; the
/// count of those that wait is returned.
fn one_per_program(won: Vec<(u64, u8, VariantId)>, most: usize) -> (Vec<(u64, u8, VariantId)>, usize) {
    let mut seen = HashSet::new();
    let (set, waiting): (Vec<_>, Vec<_>) = won.into_iter().partition(|s| seen.insert(s.0));
    (set.into_iter().take(most).collect(), waiting.len())
}

/// A pixel program the draws' gate gave up (`check::draws::GIVE_UP_AFTER` refusals in a row,
/// 2026-12-24): never adopted unchecked. Its twin check never passed: the whole program is not
/// checkable (as a twin that differs: never tuned, every sibling settles). It did: the variant
/// under test settles as not checkable. Either way its draws run the stock pipeline from now on.
fn settle_unchecked(e: &Entry) {
    let twin_done = matches!(check::tally(e.program, 0).map(|t| t.standing()), Some(Standing::TwinPassed));
    let testing = e.testing.load(Relaxed);
    let (program, whole) = (e.program, settle_whole(twin_done, testing));
    if whole {
        super::never(program);
        e.uncheckable.store(true, Relaxed);
        for s in &e.sibs {
            super::refused(program, s.variant, super::Refusal::NotCheckable);
        }
    } else if let Some(s) = e.sibs.get(usize::from(testing) - 1) {
        super::refused(program, s.variant, super::Refusal::NotCheckable);
    }
    if e.current.load(Relaxed) != 0 && (whole || e.current.load(Relaxed) == testing) {
        set_current(e, 0, 2);
    }
    tracing::info!(program = %format!("{program:016x}"), whole, "self-tuning: a pixel program's draws could not be checked: settled unchecked, the stock pipeline kept");
}

/// The pixel programs the listing timed in this run (distinct), for event 878 and the log.
static DRAWS_LISTED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The listing's pixel programs of one take: counted once each in the run; a new one is said.
fn note_listed(programs: impl Iterator<Item = u64>) {
    let mut g = lock(&DRAWS_LISTED);
    let set = g.get_or_insert_with(HashSet::new);
    let before = set.len();
    set.extend(programs);
    if set.len() > before {
        tracing::info!(listed = set.len(), "self-tuning: pixel programs listed so far in the run");
    }
}

/// Distinct pixel programs the listing timed so far in this run (event 878).
pub(crate) fn draws_listed() -> u64 {
    lock(&DRAWS_LISTED).as_ref().map_or(0, |s| s.len() as u64)
}

/// A difference that came back for a variant that is no longer the armed one (2026-12-24: a
/// tripwire check still in flight when its duel ended and the scheduler moved on). The armed
/// pair's checks reach B5 through `news`; this one would be kept only in the run's tally, and the
/// variant could go on to win in a later run. Fed to B5 now (one difference is final), marked fed
/// so a later arm of the same pair does not feed it twice, and a pixel program's slot on it goes
/// back to the stock pipeline.
fn late_different(program: u64, v: VariantId, scene: u32) {
    let Some(t) = check::tally(program, v.pack()) else { return };
    {
        let mut g = lock(&DRIVER);
        let Some(d) = g.as_mut() else { return };
        if d.armed == Some((program, v)) {
            // (The armed pair: fed below, by `news`.)
            return;
        }
        let (_, differed) = news(d.fed.entry((program, v.pack())).or_default(), &t);
        if differed == 0 {
            return;
        }
    }
    super::compared(program, v, false, t.first.unwrap_or(0) as u32, scene);
    tracing::info!(program = %format!("{program:016x}"), variant = %format!("{:016x}", v.pack()), "self-tuning: a late check found a difference: the variant is bad");
    if let Some(e) = entry(program)
        && let Some(slot) = e.slot_of(v)
        && e.current.load(Relaxed) == slot
    {
        set_current(e, 0, 2);
    }
}

/// [`settle_unchecked`]'s rule (pure): the whole program when its twin never passed or no
/// variant is under test, else only the variant under test.
const fn settle_whole(twin_done: bool, testing: u8) -> bool {
    !twin_done || testing == 0
}

/// At each presented frame (`host.rs`, beside `cardzones::frame`), with the time since the last:
/// the duel's frame, and the checks in flight read back into B5's verdicts. Two loads with
/// nothing running.
pub(crate) fn frame(interval: std::time::Duration) {
    duel::frame(interval);
    // (2026-12-30, `CMAC_NVIDIA_PROGRAM_TURNS`: the comparisons of its forms, by the same check. One load without it.)
    crate::pipeline::nvidia_turns::frame();
    if !CHECKING.load(Relaxed) {
        return;
    }
    let scene = crate::sessionwatch::scene();
    let changed = check::poll(crate::queue::presented(), scene);
    for (program, variant, standing) in &changed {
        if *variant == 0 && matches!(standing, Standing::Unchecked(_)) {
            // The original differs from itself (or its checks are lost): never tuned, and its siblings settle.
            super::never(*program);
            if let Some(e) = entry(*program) {
                e.uncheckable.store(true, Relaxed);
                for s in &e.sibs {
                    super::refused(*program, s.variant, super::Refusal::NotCheckable);
                }
                // (A pixel program's saved winner goes too: its draws run the stock pipeline.)
                if e.draw.load(Relaxed) && e.current.load(Relaxed) != 0 {
                    set_current(e, 0, 2);
                }
            }
        } else if *variant != 0 && matches!(standing, Standing::Unchecked(_)) {
            // (Its checks are lost too often: no proof can come, the variant settles.)
            let v = VariantId::unpack(*variant);
            super::refused(*program, v, super::Refusal::NotCheckable);
            if let Some(e) = entry(*program)
                && e.draw.load(Relaxed)
                && let Some(slot) = e.slot_of(v)
                && e.current.load(Relaxed) == slot
            {
                set_current(e, 0, 2);
            }
        } else if *variant != 0 && *standing == Standing::Different {
            late_different(*program, VariantId::unpack(*variant), scene);
        }
    }
    let armed = lock(&DRIVER).as_ref().and_then(|d| d.armed);
    let Some((program, v)) = armed else { return };
    let Some(t) = check::tally(program, v.pack()) else { return };
    let (matched, differed) = {
        let mut g = lock(&DRIVER);
        let Some(d) = g.as_mut() else { return };
        news(d.fed.entry((program, v.pack())).or_default(), &t)
    };
    for _ in 0..matched {
        super::compared(program, v, true, 0, scene);
    }
    if differed > 0 {
        let first = t.first.unwrap_or(0) as u32;
        super::compared(program, v, false, first, scene);
        duel::stop(duel::Abort::Different);
        AA_RUNNING.store(false, Relaxed);
        disarm_checks();
        if let Some(e) = entry(program)
            && e.current.load(Relaxed) != 0
        {
            set_current(e, 0, 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-29 (round 2): CMAC_AMD_XR2_WORDS's line names each entry with its word and whether
    /// the forced list holds it.
    #[test]
    fn xr2_words_line_names_each_entry() {
        let extra = super::super::forced::parse(super::super::forced::XR2_WORDS_ENTRIES).0;
        let line = xr2_words_line(&extra, &extra[..1]);
        assert!(line.starts_with("round 2 words (xr2, ray-tracing programs; exact passes, vector not yet checked): 36f04a4ed0ad1d9b=0x60400000 in the forced list, "), "{line}");
        assert!(line.contains("9938c251a313fe28=0x60000000 NOT in the forced list"), "{line}");
        assert!(line.ends_with("forced by CMAC_AMD_XR2_WORDS)"), "{line}");
        assert!(xr2_words_line(&[], &[]).contains(": no entry ("));
    }

    /// 2026-12-28 (to-do item 9): "0 pixel programs" says why.
    #[test]
    fn no_pixel_program_at_the_fence_says_why() {
        let s = |planned, compute, pixel| DrawsSeen { planned, compute, pixel, frozen_programs: 0 };
        assert_eq!(draws_why(DrawsSeen { frozen_programs: 1, ..s(3, 2, 1) }, 0, 2), None);
        assert!(draws_why(s(0, 0, 0), 0, 0).unwrap().starts_with("nothing planned"));
        assert!(draws_why(s(10, 10, 0), 0, 0).unwrap().starts_with("all 10 planned programs are compute"));
        assert!(draws_why(s(10, 7, 0), 0, 0).unwrap().starts_with("3 of 10 planned programs"));
        assert!(draws_why(s(10, 8, 2), 4, 0).unwrap().contains("every graphics pipeline of theirs refused (4"));
        assert!(draws_why(s(10, 8, 2), 0, 0).unwrap().contains("no sibling made"));
        assert!(draws_why(s(10, 8, 2), 0, 3).unwrap().contains("3 siblings made, none frozen"));
    }

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::ORIGINAL }
    }

    /// Review 2026-12-24, defect 2: two winners of one program never share a confirmation set
    /// (one `confirming` slot a program); the first (best ratio) goes, the other waits.
    #[test]
    fn a_confirmation_takes_one_winner_a_program() {
        let won = vec![(1, 2, v(2)), (2, 1, v(1)), (1, 1, v(1)), (3, 3, v(3)), (1, 3, v(3))];
        let (set, waiting) = one_per_program(won.clone(), 24);
        assert_eq!(set, [(1, 2, v(2)), (2, 1, v(1)), (3, 3, v(3))], "the first of each program, in order");
        assert_eq!(waiting, 2, "program 1's others wait");
        let (set, _) = one_per_program(won, 2);
        assert_eq!(set, [(1, 2, v(2)), (2, 1, v(1))], "and at most the set's room");
        assert_eq!(one_per_program(Vec::new(), 24), (Vec::new(), 0));
    }

    /// 2026-12-24: a saved winner yields to the stock pipeline while its pipeline is armed for a
    /// check (the check can run), and binds again once disarmed.
    #[test]
    fn a_saved_winner_yields_to_the_stock_pipeline_while_checked() {
        assert_eq!(draw_slot(0, false), None);
        assert_eq!(draw_slot(0, true), None);
        assert_eq!(draw_slot(2, false), Some(2));
        assert_eq!(draw_slot(2, true), None, "armed here: the stock pipeline, so the draws' gate sees it");
    }

    /// 2026-12-24: of a program's stock pipelines only the first with a slot made binds that
    /// slot's sibling (the one its checks ran on); another program's rows are its own.
    #[test]
    fn only_the_checked_row_binds_a_sibling() {
        let rows = [(1, [true, false, true]), (2, [true, true, false]), (1, [true, true, true]), (1, [false, true, false])];
        assert_eq!(checked_rows(&rows), vec![[true, false, true], [true, true, false], [false, true, false], [false, false, false]]);
        assert!(checked_rows(&[]).is_empty());
        assert_eq!(MOST_DRAW_PIPELINES, 2, "the first and one fallback");
        assert!(MOST_DRAW_PSOS < MOST_PSOS);
    }

    /// Review defect 4 (2026-12-24): the shared cap holds every compute sibling the plan can hold
    /// beside the whole draw budget, so pixel siblings never take the compute ones' place; past
    /// the draw budget a variant is capped and stays open (`tune::capped`), never not made.
    #[test]
    fn the_pso_budget_holds_the_compute_plan_beside_the_draws() {
        const { assert!(SESSION_PROGRAMS * MOST_SIBLINGS + MOST_DRAW_PSOS as usize <= MOST_PSOS as usize) };
        const { assert!(MOST_PROGRAMS * MOST_SIBLINGS + MOST_DRAW_PSOS as usize <= MOST_PSOS as usize) };
        const { assert!(MOST_DRAW_PSOS as usize >= MOST_DRAW_PIPELINES * MOST_SIBLINGS, "one pixel program's whole set") };
    }

    /// 2026-12-24: a pixel program given up for checking settles whole until its twin passed,
    /// then only the variant under test; the listing's pixel programs are counted once each.
    #[test]
    fn a_given_up_program_settles_and_listed_programs_count_once() {
        assert!(settle_whole(false, 1), "the twin never passed: the whole program");
        assert!(settle_whole(true, 0), "nothing under test: the whole program");
        assert!(!settle_whole(true, 2), "the twin passed: the variant under test only");
        let before = draws_listed();
        note_listed([0xfeed_0001u64, 0xfeed_0002, 0xfeed_0001].into_iter());
        note_listed([0xfeed_0002u64].into_iter());
        assert_eq!(draws_listed(), before + 2);
    }

    /// 2026-12-25 (the cut plan's X4b): a forced program takes its place in the plan with its one
    /// variant, out of the tuning's hands; the others stay as planned, sorted by program.
    #[test]
    fn a_forced_program_takes_its_place_in_the_plan() {
        use super::super::forced::Forced;
        let tuned = plan_of(&[(3, v(1)), (9, v(1)), (9, v(2))]);
        let forced = [Forced { program: 9, knobs: 0x2000_0000, chain: 0 }, Forced { program: 5, knobs: 1, chain: 0 }];
        let plan = forced_plan(tuned.clone(), &forced);
        assert_eq!(plan, vec![(3, vec![v(1)], false), (5, vec![v(1)], true), (9, vec![v(0x2000_0000)], true)]);
        assert_eq!(forced_plan(tuned.clone(), &[]), tuned.into_iter().map(|(p, vs)| (p, vs, false)).collect::<Vec<_>>());
        assert!(forced_plan(Vec::new(), &[]).is_empty(), "nothing set: nothing planned");
        let e = Entry::forced(9, v(0x2000_0000));
        assert!(e.forced && e.sibs.len() == 1 && e.sibs[0].variant == v(0x2000_0000));
        assert!(!Entry::new(9, &[v(1)]).forced);
        assert_eq!(e.sibling(e.current.load(Relaxed)).map(|_| ()), None, "slot 0 until the fence: the stock pipeline");
    }

    #[test]
    fn the_plan_groups_by_program_caps_and_sorts() {
        let mut chosen = vec![(9, v(1)), (3, v(1)), (9, v(2)), (9, v(2)), (9, v(3)), (9, v(4)), (9, v(5)), (5, VariantId::ORIGINAL)];
        let plan = plan_of(&chosen);
        assert_eq!(plan, vec![(3, vec![v(1)]), (9, vec![v(1), v(2), v(3)])], "deduplicated, three a program, the original never");
        chosen = (1..=40).map(|p| (p, v(1))).collect();
        assert_eq!(plan_of(&chosen).len(), MOST_PROGRAMS);
    }

    #[test]
    fn at_most_four_programs_are_under_test_and_choices_always_stay() {
        let chosen: Vec<(u64, VariantId)> = (1..=8).map(|p| (p, v(1))).chain([(7, v(9))]).collect();
        let adopted = |p: u64, k: VariantId| p == 7 && k == v(9);
        let kept = capped(&chosen, &adopted, tuning_programs(super::super::Mode::Play));
        assert_eq!(kept.iter().filter(|x| !adopted(x.0, x.1)).map(|x| x.0).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert!(kept.contains(&(7, v(9))));
        // "Tune my PC": `tune::chosen` held the programs already; the cap keeps them all.
        let kept = capped(&chosen, &adopted, tuning_programs(super::super::Mode::Session));
        assert_eq!(kept.len(), chosen.len());
    }

    /// 2026-12-24: the session's sizing holds together, and the plan's words name its limits and
    /// each program's count.
    #[test]
    fn the_session_plan_fits_its_limits_and_says_them() {
        const { assert!(SESSION_EACH <= MOST_SIBLINGS, "a won variant takes one of the candidates' places") };
        const { assert!(MOST_SIBLINGS == DUEL_SLOTS && DUEL_SLOTS < 4, "slots 1..=3: the duel's range, events 879 / 880's two bits") };
        const { assert!(SESSION_PROGRAMS <= MOST_PROGRAMS && SESSION_SIBLINGS <= SESSION_PROGRAMS * SESSION_EACH) };
        const { assert!(SESSION_PROGRAMS * MOST_SIBLINGS <= MOST_PSOS as usize) };
        let line = plan_line([(0x34fb, 3), (0x39f0, 1)].into_iter(), super::super::Mode::Session);
        assert_eq!(
            line,
            "2 programs, 4 siblings planned (Tune my PC: up to 10 programs, 3 each, 24 in all; 00000000000034fb:3 00000000000039f0:1)"
        );
        assert!(plan_line(std::iter::empty(), super::super::Mode::Play).ends_with("up to 4 programs, 1 each, 4 in all; -)"));
    }

    /// The translator's refusals read by name in the fence's line.
    #[test]
    fn the_translator_refusals_read_by_name() {
        let mut c = cmac_shader::emit::TuneCounts::default();
        assert_eq!(translator_refusals(&c), "-");
        let at = |r: cmac_shader::emit::TuneRefusal| r.code() as usize - 1;
        c.refused[at(cmac_shader::emit::TuneRefusal::WaveDependent)] = 2;
        c.refused[at(cmac_shader::emit::TuneRefusal::SameAsDeclared)] = 1;
        assert_eq!(translator_refusals(&c), "the wave size the program declares already 1, a declared wave size the code depends on 2");
    }

    #[test]
    fn the_default_candidates_are_b1_words_that_round_trip() {
        let c = default_candidates(1);
        // (2026-12-28, to-do 11: B1's eight, then the 13 part knobs)
        assert_eq!(c.len(), 8 + 13);
        for x in &c {
            let k = cmac_shader::emit::AmdKnobs::from_word(x.knobs);
            assert!(k.is_ok_and(|k| !k.is_empty() && k.knobs().count() == 1), "one knob each: {:08x}", x.knobs);
            assert_eq!((x.replacement, x.constants, x.spare), (0, 0, 0));
        }
        let mut words: Vec<u32> = c.iter().map(|x| x.knobs).collect();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), c.len(), "no candidate twice");
        // Neither the floor, the raw load width, the waterfall drop, the scan nor the descriptor
        // placement by default.
        use cmac_shader::emit::TuneKnob as K;
        for x in &c {
            let k = cmac_shader::emit::AmdKnobs::from_word(x.knobs).unwrap();
            assert!(k.knobs().all(|n| !matches!(n, K::LdsFloor | K::RawLoadWidth | K::SamplerWaterfallDrop | K::IntervalScan | K::PlaceDescriptors)));
        }
        // Never the widened split joins by default (RDNA 4's driver crash).
        assert!(c.iter().all(|x| x.knobs >> 3 & 3 != 2));
    }

    #[test]
    fn slot_zero_is_today_and_a_sibling_slot_needs_its_pipeline() {
        let e = Entry::new(5, &[v(1), v(2)]);
        assert_eq!(e.current.load(Relaxed), 0);
        assert!(e.sibling(0).is_none() && e.sibling(1).is_none() && e.sibling(4).is_none());
        assert_eq!(e.slot_of(v(2)), Some(2));
        assert_eq!(e.slot_of(v(3)), None);
    }

    #[test]
    fn with_nothing_planned_the_hooks_do_nothing() {
        // (No plan in a unit test run: the tuning is off, as on every card until Gate B.)
        assert!(!ready());
        assert!(!PLANNED.load(Relaxed));
        assert!(frozen(0x1234).is_none());
        close_preparation();
        assert!(!ready(), "no fence work and nothing ready without a plan");
        // B2g: nothing made, a draw binds what it binds today (one load), nothing refused.
        assert!(!draws_ready());
        assert!(pick_draw_at(0x1234, false).is_none() && pick_draw_at(0x1234, true).is_none());
        assert!(FROZEN_DRAWS.get().is_none() && lock(&DRAWS).is_empty());
        assert_eq!(DRAWS_MADE.load(Relaxed), 0);
    }

    /// The wave-5 merge: a pixel program's check is armed only through the draws' gate, on a
    /// stock graphics pipeline that has the slot made; with none (every unit test run, every run
    /// with `CMAC_TUNE_DRAWS` off) nothing is armed, and slot 0 never arms.
    #[test]
    fn a_pixel_programs_check_needs_a_pipeline_with_its_slot() {
        let e = Entry::new(0x77, &[v(1)]);
        e.draw.store(true, Relaxed);
        assert!(!arm_checks(&e, v(1), 1, 1));
        assert!(!arm_checks(&e, v(1), 0, 1));
        assert!(check::draws::wants(0).is_none());
    }

    /// B2g on an NVIDIA card (0x10DE): `CMAC_TUNE_DRAWS` held there (nothing given) resolves
    /// off, so the graphics arm's first load ([`crate::new_work::tune_draws`]) is false. (The
    /// run's resolved word is not read here: `new_work`'s own tests store it under their lock,
    /// with the pixel tuning on for a moment; `new_work::tests::the_pixel_tuning_needs_the_tuning`
    /// covers the word.)
    #[test]
    fn the_pixel_tuning_is_held_on_nvidia() {
        use crate::new_work::{Part, Why, resolve};
        assert_eq!(resolve(None, false, true, false), (false, Why::NotAmd));
        assert_eq!(Part::of_switch("CMAC_TUNE_DRAWS"), Some(Part::TuneDraws));
    }

    /// B2g: one refusal per identity row at the hook, in order, and none for a plain pair.
    #[test]
    fn each_hook_row_refuses_its_pipeline() {
        let plain = DrawFacts { two_stages: true, ..DrawFacts::default() };
        assert_eq!(hook_row(&plain), None);
        let rows = [
            (DrawFacts { mesh: true, ..plain }, DrawRow::Mesh),
            (DrawFacts { beer: true, ..plain }, DrawRow::BeerRr),
            (DrawFacts { quad: true, ..plain }, DrawRow::Quad),
            (DrawFacts { tile: true, ..plain }, DrawRow::Tile),
            (DrawFacts { inline: true, ..plain }, DrawRow::InlinePair),
            (DrawFacts { lean: true, ..plain }, DrawRow::Lean),
            (DrawFacts { two_stages: false, ..plain }, DrawRow::Stages),
        ];
        for (facts, row) in rows {
            assert_eq!(hook_row(&facts), Some(row), "{facts:?}");
            assert_eq!(row.lane(), if row == DrawRow::Lean { 2 } else { 3 });
        }
        assert_eq!(hook_row(&DrawFacts { mesh: true, quad: true, ..plain }), Some(DrawRow::Mesh), "the first row");
        // 2026-12-25 (X5): a forced program takes a mesh + pixel pipeline, and only that mesh form.
        let mesh = DrawFacts { mesh: true, mesh_pair: true, ..DrawFacts::default() };
        assert_eq!(hook_row(&mesh), Some(DrawRow::Mesh), "the tuning's own: never");
        assert_eq!(forced_hook_row(&mesh), None);
        assert_eq!(forced_hook_row(&plain), None);
        assert_eq!(forced_hook_row(&DrawFacts { mesh: true, ..DrawFacts::default() }), Some(DrawRow::Mesh), "an amplified or other mesh form");
        assert_eq!(forced_hook_row(&DrawFacts { quad: true, ..mesh }), Some(DrawRow::Quad));
        assert_eq!(forced_hook_row(&DrawFacts { lean: true, ..mesh }), Some(DrawRow::Lean));
    }

    /// A DXBC container of `parts`, as `Container::parse` reads one.
    fn container(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let header = 0x20 + 4 * parts.len();
        let mut body = Vec::new();
        let mut offsets = Vec::new();
        for (cc, data) in parts {
            offsets.push((header + body.len()) as u32);
            body.extend_from_slice(*cc);
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(data);
        }
        let total = (header + body.len()) as u32;
        let mut out = b"DXBC".to_vec();
        out.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        for o in offsets {
            out.extend_from_slice(&o.to_le_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    /// B2g: the input and output signatures and the flags word are byte-equal, or refused by their row.
    #[test]
    fn the_signatures_and_flags_must_be_byte_equal() {
        let stock = container(&[(b"SFI0", &[1, 0, 0, 0, 0, 0, 0, 0]), (b"ISG1", &[2; 12]), (b"OSG1", &[3; 12]), (b"DXIL", &[9; 8])]);
        let same_but_code = container(&[(b"SFI0", &[1, 0, 0, 0, 0, 0, 0, 0]), (b"ISG1", &[2; 12]), (b"OSG1", &[3; 12]), (b"DXIL", &[7; 8])]);
        assert_eq!(signature_row(&stock, &same_but_code), None, "only the code differs");
        let input = container(&[(b"SFI0", &[1, 0, 0, 0, 0, 0, 0, 0]), (b"ISG1", &[4; 12]), (b"OSG1", &[3; 12])]);
        assert_eq!(signature_row(&stock, &input), Some(DrawRow::InputSignature));
        let output = container(&[(b"SFI0", &[1, 0, 0, 0, 0, 0, 0, 0]), (b"ISG1", &[2; 12]), (b"OSG1", &[3; 16])]);
        assert_eq!(signature_row(&stock, &output), Some(DrawRow::OutputSignature));
        let flags = container(&[(b"SFI0", &[1, 0, 1, 0, 0, 0, 0, 0]), (b"ISG1", &[2; 12]), (b"OSG1", &[3; 12])]);
        assert_eq!(signature_row(&stock, &flags), Some(DrawRow::Flags));
        let no_flags = container(&[(b"ISG1", &[2; 12]), (b"OSG1", &[3; 12])]);
        assert_eq!(signature_row(&stock, &no_flags), Some(DrawRow::Flags), "a part dropped differs");
        assert_eq!(signature_row(&stock, b"not a container"), Some(DrawRow::Other));
        for row in [DrawRow::InputSignature, DrawRow::OutputSignature, DrawRow::Flags] {
            assert_eq!(row.lane(), 0, "inputs differ");
            assert_eq!(DrawRow::of_field(row.words()), row, "abi::Refused::Abi carries its words");
        }
    }

    fn shape() -> DrawShape {
        DrawShape {
            shape: Shape {
                compute: false,
                mesh: false,
                rects: false,
                tile: false,
                slots: 0b11,
                quad_stage: false,
                root: 0x1000,
                hair_resolve: false,
                rr: crate::rr::Roles::default(),
                raw: false,
                stages: Vec::new(),
            },
            samples: 1,
            sample_mask: u32::MAX,
        }
    }

    /// B2g: one refusal per identity row after the build, and none for the same shape.
    #[test]
    fn each_built_row_refuses_its_sibling() {
        let a = shape();
        assert_eq!(draw_row(&a, &a.clone()), None);
        let with = |f: fn(&mut DrawShape)| {
            let mut b = shape();
            f(&mut b);
            draw_row(&a, &b)
        };
        assert_eq!(with(|b| b.shape.rects = true), Some(DrawRow::Rects));
        assert_eq!(with(|b| b.shape.tile = true), Some(DrawRow::Tile));
        assert_eq!(with(|b| b.shape.slots = 1), Some(DrawRow::Slots));
        assert_eq!(with(|b| b.samples = 4), Some(DrawRow::Samples));
        assert_eq!(with(|b| b.sample_mask = 1), Some(DrawRow::SampleMask));
        assert_eq!(with(|b| b.shape.root = 0x2000), Some(DrawRow::Root), "the same root signature object");
        assert_eq!(with(|b| b.shape.mesh = true), Some(DrawRow::Mesh));
        assert_eq!(with(|b| b.shape.quad_stage = true), Some(DrawRow::Quad));
        assert_eq!(with(|b| b.shape.raw = true), Some(DrawRow::BeerRr));
        assert_eq!(DrawRow::of_field("views"), DrawRow::Inputs);
        assert_eq!(DrawRow::of_field("root_srvs"), DrawRow::Inputs);
        assert_eq!(DrawRow::of_field("lean"), DrawRow::Lean);
        assert_eq!(DrawRow::of_field("stages"), DrawRow::Stages);
        assert_eq!(DrawRow::of_field("hair_resolve"), DrawRow::Other);
    }

    /// B2g's rows: each once, each a lane of event 876 and words of its own.
    #[test]
    fn the_draw_rows_are_pinned() {
        for (n, row) in DrawRow::ALL.into_iter().enumerate() {
            assert_eq!(row as usize, n);
            assert!(row.lane() < ev::SIBLING_REFUSALS.len());
            assert!(!DrawRow::ALL[..n].iter().any(|r| r.words() == row.words()), "{row:?}");
        }
        assert_eq!((DrawRow::Headroom.lane(), DrawRow::Cap.lane(), DrawRow::Late.lane()), (4, 5, 7));
        assert_eq!(draw_refusals().len(), DrawRow::ALL.len());
    }

    /// The end-to-end path of review B §7.5, without a card: one program through B1's default
    /// candidate (planned by B2), B2's making (B5's DXIL rule), B3's twin check and check (its
    /// tallies fed to B5 as the glue feeds them), B4's A/A duel and real duel (its decision rule and
    /// the glue's outcome), B5's file saved and read again over four runs, and chosen at the start
    /// (the plan and the fence's gate). The card side of each step has its own `#[ignore]` hardware
    /// tests (`tune::check::hardware_test`); the whole on the card waits for a standing run.
    #[test]
    fn end_to_end_one_program_from_its_knob_to_chosen_at_the_start() {
        use super::super::{TUNING, carry, file, live, live_rule, open_in};
        use check::{Outcome, Tally};
        let dir = std::env::temp_dir().join(format!("cmac-tune-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let id = carry::Identity {
            card: file::Card { vendor: 0x1002, device: 0x744c, subsys: 0x1, revision: 0xc8, driver: 7 },
            game: [4; 32],
            translator: [5; 32],
            knobs_version: super::super::KNOBS_VERSION,
        };
        let clean = |run: u32| live::Marker { state: live::End::Clean, run, pid: 1, started: 0, entries: Vec::new() };
        let p = 0x00c0_ffee_u64;
        // Run 1, quiet tuning: the listing put the program on the hot list.
        let (mut r, _) = open_in(&dir, false, id, true, false, 2);
        r.defaults = default_candidates;
        r.hot(&[(p, 2_500)]);
        let chosen = r.chosen();
        let plan = plan_of(&capped(&chosen, &|_, _| false, tuning_programs(r.mode)));
        let v = default_candidates(p)[0];
        assert_eq!(plan, [(p, vec![v])], "B1's first knob, planned by B2");
        // B2 made it: the DXIL rule opens a record.
        carry::made(&mut r.t, p, v, [1; 16], [2; 16], r.run);
        r.made.insert((p, v));
        assert_eq!(r.verdict(p, v), Some(Verdict::Untried));
        // B3: the twin check, then 200 compares over 3 scenes, each fed to B5 as `frame` feeds it.
        let mut twin = Tally::twin(false);
        for i in 0..check::TWIN_COMPARES {
            twin.record(Outcome::Equal, i % 2);
        }
        assert_eq!(twin.standing(), Standing::TwinPassed);
        let (mut t, mut fed) = (Tally::variant(0), (0, 0));
        for i in 0..check::PROVED_COMPARES {
            let scene = i % 3;
            t.record(Outcome::Equal, scene);
            let (same, differed) = news(&mut fed, &t);
            assert_eq!((same, differed), (1, 0));
            r.compared(p, v, true, 0, scene);
        }
        assert_eq!(t.standing(), Standing::CheckedThisRun);
        assert_eq!(r.verdict(p, v), Some(Verdict::CheckedThisRun), "B3 and B5 agree");
        // B4: the A/A check against the original itself is a tie; the real duel is a win.
        let quads = |m: f64| (0..duel::DUEL_RULE.min_quads).map(|i| m + if i % 2 == 0 { 0.001 } else { -0.001 }).collect::<Vec<f64>>();
        assert_eq!(duel::decide(&quads(0.0), &duel::DUEL_RULE).0, duel::Decision::NotFaster, "A/A");
        assert_eq!(duel::decide(&quads(-0.1), &duel::DUEL_RULE).0, duel::Decision::Faster);
        assert_eq!(duel_outcome(duel::Outcome::Aborted(duel::Abort::Different), 1.0, 1.0, 0.0, 1), None);
        assert_eq!(duel_outcome(duel::Outcome::Nominated, 1.0, 1.0, 0.0, 1), None);
        assert_eq!(duel_outcome(duel::Outcome::NotFaster, 1.0, 1.0, 0.0, 1).map(|o| o.faster), Some(None), "a tie");
        let won = duel_outcome(duel::Outcome::Faster, 1_000_000.0, 900_000.0, 0.01, 602).unwrap();
        assert_eq!((won.faster, won.orig_ns, won.var_ns, won.mad_ns, won.frames), (Some(true), 1_000_000, 900_000, 10_000, 602));
        r.dueled(p, v, won);
        assert_eq!(r.sched_verdict(p, v), Some(Verdict::Won), "won, waiting for its second run");
        r.reached_world = true;
        file::write_whole(&dir, TUNING, &r.finish().unwrap()).unwrap();
        live::write(&dir, &clean(1)).unwrap();
        // Run 2, quiet tuning: reloaded; the proof spans two runs, so the duel's win counts.
        let (mut r, _) = open_in(&dir, false, id, true, false, 2);
        r.defaults = default_candidates;
        carry::made(&mut r.t, p, v, [1; 16], [2; 16], r.run);
        r.compared(p, v, true, 0, 9);
        assert_eq!(r.verdict(p, v), Some(Verdict::Won));
        assert!(!live_rule(r.mode, Verdict::Won, LiveUse::Chosen, false), "never chosen in play without the confirmation (Q4)");
        r.reached_world = true;
        file::write_whole(&dir, TUNING, &r.finish().unwrap()).unwrap();
        live::write(&dir, &clean(2)).unwrap();
        // Run 3, Tune my PC: the winner is planned for its confirmation, and confirmed whole-frame.
        let (mut r, _) = open_in(&dir, false, id, true, false, 3);
        r.defaults = default_candidates;
        assert!(r.chosen().contains(&(p, v)), "a waiting winner is made in Tune my PC");
        assert!(live_rule(r.mode, Verdict::Won, LiveUse::ConfirmArm, false));
        r.whole_frame(&[(p, v)], &[]);
        assert_eq!(r.verdict(p, v), Some(Verdict::Adopted));
        r.reached_world = true;
        file::write_whole(&dir, TUNING, &r.finish().unwrap()).unwrap();
        live::write(&dir, &clean(3)).unwrap();
        // Run 4, saved choices: planned, and the fence's gate lets it be the program's slot.
        let (mut r, _) = open_in(&dir, false, id, true, false, 1);
        r.defaults = default_candidates;
        let chosen = r.chosen();
        let adopted = |q: u64, w: VariantId| r.verdict(q, w) == Some(Verdict::Adopted);
        assert_eq!(plan_of(&capped(&chosen, &adopted, tuning_programs(r.mode))), [(p, vec![v])]);
        assert!(live_rule(r.mode, Verdict::Adopted, LiveUse::Chosen, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 2026-12-24: B1's eight defaults are "Tune my PC"'s; quiet tuning (`CMAC_TUNE=1`) keeps
    /// the three knobs it always had, in their old order (wave 32, wave 64, split joins).
    #[test]
    fn quiet_tuning_asks_the_three_old_knobs_in_their_old_order() {
        use super::super::{carry, file, open_in};
        use cmac_shader::emit::{AmdKnobs, DeclaredWave, SplitJoins};
        let knob = |k: AmdKnobs| VariantId { knobs: k.word(), ..VariantId::ORIGINAL };
        let old = [
            knob(AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() }),
            knob(AmdKnobs { declared_wave: Some(DeclaredWave::W64), ..AmdKnobs::default() }),
            knob(AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() }),
        ];
        let id = carry::Identity {
            card: file::Card { vendor: 0x1002, device: 0x744c, subsys: 0x1, revision: 0xc8, driver: 7 },
            game: [4; 32],
            translator: [5; 32],
            knobs_version: super::super::KNOBS_VERSION,
        };
        let p = 0x00c0_ffee_u64;
        for (word, session) in [(2, false), (3, true)] {
            let dir = std::env::temp_dir().join(format!("cmac-tune-quiet-{word}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let (mut r, _) = open_in(&dir, false, id, true, false, word);
            assert_eq!(r.mode, if session { super::super::Mode::Session } else { super::super::Mode::Play });
            r.defaults = default_candidates;
            if session {
                assert_eq!(r.candidates(p), default_candidates(p), "Tune my PC: all eight and the part knobs, B1's order");
                assert_eq!(r.candidates(p).len(), 8 + 13);
            } else {
                assert_eq!(r.candidates(p), old, "quiet tuning: the old three, the old order");
                r.hot(&[(p, 2_500)]);
                assert_eq!(r.chosen(), [(p, old[0])]);
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A difference found mid-way is fed at once and condemns the variant (B3 → B5).
    #[test]
    fn a_difference_is_fed_once_and_never_again() {
        let mut t = check::Tally::variant(0);
        let mut fed = (0, 0);
        t.record(check::Outcome::Equal, 0);
        t.record(check::Outcome::Equal, 1);
        assert_eq!(news(&mut fed, &t), (2, 0));
        t.record(check::Outcome::Different { first: 0x40 }, 1);
        assert_eq!(news(&mut fed, &t), (0, 1));
        assert_eq!(news(&mut fed, &t), (0, 0), "each check is given to B5 once");
        assert_eq!(t.standing(), Standing::Different);
    }
}
