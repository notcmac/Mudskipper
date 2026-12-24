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
//!
//! Not in v1 (design-b2 §4, review B §3.7): graphics (pixel) siblings, folder (`replacement`)
//! recipes, indirect dispatches (they run the original), and a tuned translation kept in the
//! shader cache (made again at each start, on the siblings' worker).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use mudskipper_blackbox::{self as bb, payload::learning as ev};
use windows::core::Interface;

use super::check::{self, Standing, Unchecked};
use super::{Arm, LiveUse, Ticket, VariantId, Verdict};
use crate::cardzones::duel;
use crate::pipeline::Shader;
use crate::pipeline::abi::{self, Shape};
use crate::pipeline::host::HostPipeline;

/// Programs with siblings in a run (the hot list's length).
pub(crate) const MOST_PROGRAMS: usize = 24;
/// Siblings of one program (with the original, four versions).
pub(crate) const MOST_SIBLINGS: usize = 3;
/// Programs with candidates under test in one run (the rest carry only their choice).
pub(crate) const TUNING_PROGRAMS: usize = 4;
/// Sibling pipelines in a run, all programs.
const MOST_PSOS: u32 = 96;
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
    made: OnceLock<&'static HostPipeline>,
    usable: AtomicU8,
}

/// One planned program.
pub(crate) struct Entry {
    program: u64,
    sibs: Vec<Sib>,
    /// The program's slot: 0 the original, 1..=3 a sibling. Written only by [`set_current`].
    current: AtomicU8,
    /// The sibling under test (1..=3, 0 none): the duel's arm B and the check's variant.
    testing: AtomicU8,
    /// The sibling a whole-frame confirmation runs (1..=3, 0 none).
    confirming: AtomicU8,
    /// The stock pipeline's `pso` address (its last publish before the fence).
    stock_pso: AtomicUsize,
    queued: AtomicBool,
    lds_atomics: AtomicBool,
    /// B3 cannot check the program (its classifier, or the twin check): none of its siblings is made or used.
    uncheckable: AtomicBool,
    dispatches: AtomicU64,
}

impl Entry {
    fn new(program: u64, variants: &[VariantId]) -> Entry {
        Entry {
            program,
            sibs: variants.iter().map(|&variant| Sib { variant, made: OnceLock::new(), usable: AtomicU8::new(USE_NONE) }).collect(),
            current: AtomicU8::new(0),
            testing: AtomicU8::new(0),
            confirming: AtomicU8::new(0),
            stock_pso: AtomicUsize::new(0),
            queued: AtomicBool::new(false),
            lds_atomics: AtomicBool::new(false),
            uncheckable: AtomicBool::new(false),
            dispatches: AtomicU64::new(0),
        }
    }

    /// Sibling `slot` (1..=3) if made.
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

/// B1's default candidates of a program, in order: the declared wave at 32 and at 64 lanes,
/// split joins per lane (never widened by default: a driver crash on RDNA 4). A knob that does
/// not apply to a program is refused by B1 and, not made twice, marked refused by B5.
fn default_candidates(_program: u64) -> Vec<VariantId> {
    use cmac_shader::emit::{AmdKnobs, DeclaredWave, SplitJoins};
    let knob = |k: AmdKnobs| VariantId { knobs: k.word(), ..VariantId::ORIGINAL };
    vec![
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W32), ..AmdKnobs::default() }),
        knob(AmdKnobs { declared_wave: Some(DeclaredWave::W64), ..AmdKnobs::default() }),
        knob(AmdKnobs { split_joins: Some(SplitJoins::PerLane), ..AmdKnobs::default() }),
    ]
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
    if !super::on() || super::mode() == super::Mode::Off {
        return;
    }
    let chosen = super::chosen();
    plan(&capped(&chosen, &|p, v| super::may_run_live(p, v, LiveUse::Chosen)));
}

/// Whether the host is an AMD card (false before the host device).
fn amd() -> bool {
    crate::host::host().is_some_and(|h| h.is_amd())
}

/// The plan of `chosen` (B5's list: the adopted first, then the candidates).
fn plan(chosen: &[(u64, VariantId)]) {
    let table = TABLE.get_or_init(|| {
        let by = plan_of(chosen);
        by.into_iter().map(|(p, v)| &*Box::leak(Box::new(Entry::new(p, &v)))).collect()
    });
    PLANNED.store(!table.is_empty(), Release);
    let line = format!("{} programs, {} siblings planned", table.len(), table.iter().map(|e| e.sibs.len()).sum::<usize>());
    tracing::info!("self-tuning siblings: {line}");
    if bb::running() {
        bb::set_meta("shader.tune.siblings", &format!("planned: {line}"));
    }
}

/// The plan, pure: programs in B5's order, [`MOST_SIBLINGS`] each, at most [`MOST_PROGRAMS`],
/// and at most [`TUNING_PROGRAMS`] whose siblings are not all adopted; sorted by program.
fn plan_of(chosen: &[(u64, VariantId)]) -> Vec<(u64, Vec<VariantId>)> {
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

/// [`plan_of`]'s tuning cap: `chosen` comes adopted-first; the programs past the first
/// [`TUNING_PROGRAMS`] with a candidate keep only their adopted variants.
fn capped(chosen: &[(u64, VariantId)], adopted: &dyn Fn(u64, VariantId) -> bool) -> Vec<(u64, VariantId)> {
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
            if tuning.len() < TUNING_PROGRAMS {
                tuning.push(p);
                return true;
            }
            false
        })
        .collect()
}

/// The publish hook (`pipeline/make.rs`, beside `inline_v2::graphics_made`): a compute pipeline of
/// a planned program has its siblings queued, once. One load with nothing planned.
pub(crate) fn made(p: &HostPipeline) {
    if !PLANNED.load(Acquire) || CLOSED.load(Relaxed) {
        return;
    }
    if !p.compute || p.raw.is_some() || p.stages.len() != 1 {
        return;
    }
    let stage = &p.stages[0];
    if stage.inline.plan.is_some() || stage.shader.container_len() == 0 || stage.quad || stage.fallback || stage.lean.is_some() {
        return;
    }
    let Some(program) = u64::from_str_radix(&stage.shader.hash, 16).ok() else { return };
    let Some(e) = entry(program) else { return };
    e.stock_pso.store(p.pso.as_raw() as usize, Relaxed);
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
                super::refused(program, v, super::Refusal::CompileCrash);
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
        super::not_made(program, v);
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

/// The fence before the world (`pipeline/make.rs`, after inline_v2's): nothing is made from
/// here on; the adopted siblings become their programs' slots; event 876. Waits for nothing.
pub(crate) fn close_preparation() {
    if !PLANNED.load(Acquire) {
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
            .filter(|e| e.sibs.iter().any(|s| s.made.get().is_some()) && e.stock_pso.load(Relaxed) != 0)
            .map(|e| (e.stock_pso.load(Relaxed), *e))
            .collect();
        f.sort_by_key(|(k, _)| *k);
        f
    };
    let mut current = 0;
    for &(_, e) in &frozen {
        for (i, s) in e.sibs.iter().enumerate() {
            if s.usable.load(Relaxed) == USE_CHOICE && s.made.get().is_some() && super::may_run_live(e.program, s.variant, LiveUse::Chosen) {
                set_current(e, i as u8 + 1, 1);
                current += 1;
                break;
            }
        }
    }
    let any = !frozen.is_empty();
    let programs = frozen.len();
    let _ = FROZEN.set(frozen);
    READY.store(any, Release);
    let made = MADE.load(Relaxed);
    let refused: [u64; 8] = std::array::from_fn(|i| REFUSED[i].load(Relaxed));
    let late = LATE.load(Relaxed);
    let line = format!(
        "{programs} programs with siblings, {made} made, {current} chosen, {late} late, refused: {}",
        ev::SIBLING_REFUSALS.iter().zip(refused).filter(|(_, n)| *n > 0).map(|(w, n)| format!("{w} {n}")).collect::<Vec<_>>().join(", ")
    );
    tracing::info!("self-tuning siblings at the fence: {line}");
    if bb::running() {
        bb::set_meta("shader.tune.siblings", &line);
        let e = ev::TuneSiblings {
            amd: amd(),
            nvidia_on: !amd(),
            programs: TABLE.get().map_or(0, Vec::len) as u64,
            made: u64::from(made),
            late,
            refused,
        };
        let (aux, p) = e.event();
        bb::event_raw(ev::TuneSiblings::KIND as u16, aux, bb::StrId::NONE, p, None);
    }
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

/// The check the gate gave for `e`: the twin check until it passed, then the sibling under test.
/// None (and the gate's sample given back) where there is nothing to check with.
#[cold]
fn check_for(e: &Entry) -> Option<Check> {
    let twin_done = matches!(check::tally(e.program, 0).map(|t| t.standing()), Some(Standing::TwinPassed));
    let lds_atomics = e.lds_atomics.load(Relaxed);
    if !twin_done {
        let ask = crate::draw::CheckAsk { program: e.program, variant: 0, twin: true, lds_atomics };
        return Some(Check { sibling: None, ask });
    }
    let slot = e.testing.load(Relaxed);
    let (Some(sibling), Some(sib)) = (e.sibling(slot), e.sibs.get(usize::from(slot).wrapping_sub(1))) else {
        check::refused(Unchecked::Other);
        return None;
    };
    let ask = crate::draw::CheckAsk { program: e.program, variant: sib.variant.pack(), twin: false, lds_atomics };
    // (A frame with a shadow check is no duel frame.)
    duel::spoil_now();
    Some(Check { sibling: Some(sibling), ask })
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
            check::disarm();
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
            let pso = e.map_or(0, |e| e.stock_pso.load(Relaxed));
            let slot = e.and_then(|e| e.slot_of(v)).unwrap_or(0);
            let made = e.is_some_and(|e| e.sibling(slot).is_some());
            if !made {
                // (Armed but not made this run: the scheduler parks it for want of dispatches.)
            } else if state.may_duel() {
                if d.phase != Phase::Dueling {
                    let aa = !duel::aa_passed();
                    match duel::start(p, slot, v, aa) {
                        Ok(()) => {
                            AA_RUNNING.store(aa, Relaxed);
                            d.phase = Phase::Dueling;
                        }
                        Err(why) => tracing::debug!(program = %format!("{p:016x}"), "self-tuning: no duel ({})", why.words()),
                    }
                    // B3's tripwire while a variant proved only in this run runs live.
                    if state == Verdict::CheckedThisRun && check::arm(pso, check::EVERY_TRIPWIRE) {
                        d.session_open = true;
                    } else if state != Verdict::CheckedThisRun {
                        check::disarm();
                    }
                }
                checking = state == Verdict::CheckedThisRun;
            } else if d.phase != Phase::Checking {
                if check::arm(pso, u64::from(super::check_every().max(1))) {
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
                check::disarm();
                d.phase = Phase::Idle;
            }
        }
        None => {
            if d.phase == Phase::Checking {
                check::disarm();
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
        .take(duel::CONFIRM_MAX)
        .collect();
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

/// At each presented frame (`host.rs`, beside `cardzones::frame`), with the time since the last:
/// the duel's frame, and the checks in flight read back into B5's verdicts. Two loads with
/// nothing running.
pub(crate) fn frame(interval: std::time::Duration) {
    duel::frame(interval);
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
            }
        } else if *variant != 0 && matches!(standing, Standing::Unchecked(_)) {
            // (Its checks are lost too often: no proof can come, the variant settles.)
            super::refused(*program, VariantId::unpack(*variant), super::Refusal::NotCheckable);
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
        check::disarm();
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

    fn v(k: u32) -> VariantId {
        VariantId { knobs: k, ..VariantId::ORIGINAL }
    }

    #[test]
    fn the_plan_groups_by_program_caps_and_sorts() {
        let mut chosen = vec![(9, v(1)), (3, v(1)), (9, v(2)), (9, v(2)), (9, v(3)), (9, v(4)), (5, VariantId::ORIGINAL)];
        let plan = plan_of(&chosen);
        assert_eq!(plan, vec![(3, vec![v(1)]), (9, vec![v(1), v(2), v(3)])], "deduplicated, three a program, the original never");
        chosen = (1..=40).map(|p| (p, v(1))).collect();
        assert_eq!(plan_of(&chosen).len(), MOST_PROGRAMS);
    }

    #[test]
    fn at_most_four_programs_are_under_test_and_choices_always_stay() {
        let chosen: Vec<(u64, VariantId)> = (1..=8).map(|p| (p, v(1))).chain([(7, v(9))]).collect();
        let adopted = |p: u64, k: VariantId| p == 7 && k == v(9);
        let kept = capped(&chosen, &adopted);
        assert_eq!(kept.iter().filter(|x| !adopted(x.0, x.1)).map(|x| x.0).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert!(kept.contains(&(7, v(9))));
    }

    #[test]
    fn the_default_candidates_are_b1_words_that_round_trip() {
        let c = default_candidates(1);
        assert_eq!(c.len(), 3);
        for x in &c {
            assert!(cmac_shader::emit::AmdKnobs::from_word(x.knobs).is_ok_and(|k| !k.is_empty()));
            assert_eq!((x.replacement, x.constants), (0, 0));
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
        let plan = plan_of(&capped(&chosen, &|_, _| false));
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
        assert_eq!(plan_of(&capped(&chosen, &adopted)), [(p, vec![v])]);
        assert!(live_rule(r.mode, Verdict::Adopted, LiveUse::Chosen, false));
        let _ = std::fs::remove_dir_all(&dir);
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
