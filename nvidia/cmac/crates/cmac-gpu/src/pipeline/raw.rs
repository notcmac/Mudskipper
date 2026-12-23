//! The sibling pipelines of Beer RR (`crate::rrraw`): beside each of the title's five stock programs of the
//! reflections' resolve, the same program with the raw change, bound in its place for a raw frame.
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later), `crates/larp-gpu/src/pipeline/host.rs`
//! (`KeepSlots`, `RawSibling`, `rr_raw_sibling`, `raw_executed`), `pipeline/dual.rs` (`abi_difference`) and
//! `pipeline.rs` (`rr_raw_translated_for`); 2026-12-22. Beer RR by Beer, as credited by larp-more-better.
//!
//! Two things are CMAC's own. A sibling is made on the preparation's worker (`crate::rrraw::start_preparation`)
//! from the moment the title's program is first seen, and never after the fence before the world
//! (`crate::rrraw::state::close_preparation`), where larp-more-better makes it when the title makes the stock
//! pipeline, and again in play for another keep mask. And it is a whole [`HostPipeline`], laid out from the raw
//! translation's own bindings, one for a program and not one for each of the title's pipelines: this layer's stock
//! pipeline can run a replacement or a promoted form, whose bindings no translation shares. The raw translation
//! still has to ask for exactly what the title's own program does ([`abi_difference`]), or it is refused.
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

use super::host::HostPipeline;
use super::{Shader, Translated};
use crate::host::HostList;
use crate::rrraw::state::{self, BootFrame, BootNote, CULL, PROGRAMS, Refusal, SiblingResult, Taint, Token};

const RAW_KEEP_SLOTS: usize = 4;

struct KeepSlot<T> {
    key: u16,
    made: OnceLock<Option<T>>,
}

struct KeepSlots<T>([OnceLock<KeepSlot<T>>; RAW_KEEP_SLOTS]);

impl<T> KeepSlots<T> {
    const fn new() -> Self {
        Self([const { OnceLock::new() }; RAW_KEEP_SLOTS])
    }

    fn made(&self, key: u16) -> Option<&T> {
        self.0.iter().filter_map(OnceLock::get).find(|slot| slot.key == key)?.made.get()?.as_ref()
    }

    fn reserve(&self, key: u16) -> Option<&KeepSlot<T>> {
        self.0
            .iter()
            .map(|slot| slot.get_or_init(|| KeepSlot { key, made: OnceLock::new() }))
            .find(|slot| slot.key == key)
    }

    fn fill(&self, key: u16, make: impl FnOnce() -> Result<T, Refusal>) -> Option<SiblingResult> {
        let Some(slot) = self.reserve(key) else {
            return Some(Err(Refusal::NoSlot));
        };
        let mut published = None;
        slot.made.get_or_init(|| {
            let made = make();
            published = Some(made.as_ref().map(|_| ()).map_err(|refusal| *refusal));
            made.ok()
        });
        published
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawDispatch {
    Sibling,
    Absent,
    Stock,
}

fn raw_dispatch(token: Token, sibling_bound: bool) -> RawDispatch {
    match (sibling_bound, token.raw) {
        (true, _) => RawDispatch::Sibling,
        (false, true) => RawDispatch::Absent,
        (false, false) => RawDispatch::Stock,
    }
}

fn raw_key(program: u64, keep: u16) -> u16 {
    if program == CULL { keep } else { 0 }
}

fn raw_bound_key(program: u64, token: Token) -> Option<u16> {
    token.raw.then(|| raw_key(program, token.knobs.keep))
}

/// The siblings by program ([`PROGRAMS`]), the cull's by keep mask too.
static MADE: [KeepSlots<HostPipeline>; PROGRAMS.len()] = [const { KeepSlots::new() }; PROGRAMS.len()];

fn slots(program: u64) -> Option<&'static KeepSlots<HostPipeline>> {
    PROGRAMS.iter().position(|&known| known == program).map(|index| &MADE[index])
}

/// The sibling a dispatch of `program` runs under `token`: none under a stock token, and where none was made.
pub(crate) fn bound(program: u64, token: Token) -> Option<&'static HostPipeline> {
    slots(program)?.made(raw_bound_key(program, token)?)
}

/// What a pipeline of the title's is to Beer RR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// A compute program the raw chain follows: one of the five, or one that fills or shows a surface it reads.
    Compute(u64),
    /// The drawn form of the reflection trace.
    Trace,
}

/// [`Part`] of a pipeline with stages of these program hashes; none on a boot that did not ask for Beer RR.
pub(super) fn part<'a>(compute: bool, hashes: impl Iterator<Item = &'a str> + Clone) -> Option<Part> {
    if !state::requested() {
        return None;
    }
    part_of(compute, hashes)
}

fn part_of<'a>(compute: bool, hashes: impl Iterator<Item = &'a str> + Clone) -> Option<Part> {
    let mut programs = hashes.filter_map(|hash| u64::from_str_radix(hash, 16).ok());
    if !compute {
        return crate::rrraw::trace_stages(programs).then_some(Part::Trace);
    }
    programs.next().filter(|&program| state::follows(program)).map(Part::Compute)
}

/// Reports a dispatch of one of the five programs that was recorded; `sibling`: with the raw one bound.
pub(crate) fn executed(list: &HostList, program: u64, token: Token, boot: Option<BootFrame>, sibling: bool) {
    if let Some(frame) = boot {
        state::boot_note(list, frame, BootNote::Dispatch { program, sibling });
        return;
    }
    match raw_dispatch(token, sibling) {
        RawDispatch::Sibling => state::note_bound(program, token),
        RawDispatch::Absent => raw_sibling_absent(),
        RawDispatch::Stock => {}
    }
}

#[cold]
fn raw_sibling_absent() {
    state::taint(Taint::Refused(crate::rrraw::SIBLING_ABSENT));
}

// The queue between the title's threads, which see its programs, and the preparation's worker, which makes the
// siblings (CMAC, 2026-12-22).
struct Asked {
    programs: Vec<(u64, Arc<Shader>)>,
    seen: Vec<u64>,
    closed: bool,
}

static ASKED: Mutex<Asked> = Mutex::new(Asked { programs: Vec::new(), seen: Vec::new(), closed: false });
static MORE: Condvar = Condvar::new();

fn asked() -> MutexGuard<'static, Asked> {
    ASKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A program the title has was seen for the first time in this run: one of the five gets its sibling made. One
/// load of a flag on a boot that did not ask for Beer RR.
pub(super) fn seen(shader: &Arc<Shader>) {
    if shader.stage != "compute" || !state::preparing() {
        return;
    }
    let Some(program) = u64::from_str_radix(&shader.hash, 16).ok().filter(|program| PROGRAMS.contains(program)) else {
        return;
    };
    let mut asked = asked();
    if asked.closed || asked.seen.contains(&program) {
        return;
    }
    asked.seen.push(program);
    asked.programs.push((program, shader.clone()));
    MORE.notify_all();
}

/// Makes the siblings of the programs [`seen`], on the preparation's worker, until all five are tried or [`close`]
/// was called and none waits.
pub(crate) fn make_asked() {
    let mut tried = 0;
    while tried < PROGRAMS.len() {
        let next = {
            let mut asked = asked();
            loop {
                if let Some(next) = asked.programs.pop() {
                    break Some(next);
                }
                if asked.closed {
                    break None;
                }
                asked = MORE.wait(asked).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let Some((program, shader)) = next else { return };
        make(program, &shader, state::boot_keep());
        tried += 1;
    }
}

/// No sibling is asked for from here on: [`make_asked`] ends with those that wait.
pub(crate) fn close() {
    asked().closed = true;
    MORE.notify_all();
}

fn make(program: u64, stock: &Arc<Shader>, keep: u16) {
    let Some(slots) = slots(program) else { return };
    if let Some(result) = slots.fill(raw_key(program, keep), || sibling(stock, keep)) {
        state::note_sibling(program, keep, result);
    }
}

fn sibling(stock: &Arc<Shader>, keep: u16) -> Result<HostPipeline, Refusal> {
    let own = stock.translated().ok_or(Refusal::NoDxil)?;
    // A replacement's code is ours and not the title's: the raw change is made to the title's own program, and that
    // is what the sibling is measured by.
    let own = if own.replaced { stock.unreplaced_translated().ok_or(Refusal::NoDxil)? } else { own };
    let container = stock.load_container_vec().ok_or(Refusal::NoDxil)?;
    let raw = cmac_shader::emit::RrRaw { keep };
    let made = super::catch_translation(stock.stage, &stock.hash, false, || {
        // (By the translator that made the stock program: LARP More Better's where the run has it, and this
        // tree's for the one with a replacement. At the merge of `crate::lmb081`, 2026-12-22.)
        super::translation_of(&container, |container| match crate::lmb081::host_shader_rr_raw(container, keep) {
            Some(made) => made,
            None => crate::shader_cache::host_shader_rr_raw(container, raw),
        })
    });
    let variant = made.map_err(|error| {
        tracing::warn!(hash = %stock.hash, keep, %error, "rr raw variant: does not translate, the stock program stays bound");
        Refusal::NoDxil
    })?;
    if let Some(field) = abi_difference(own, &variant) {
        return Err(Refusal::Abi(field));
    }
    if variant.host.dxil.is_empty() {
        return Err(Refusal::NoDxil);
    }
    if stock.dxil_bytes_for(false, true).is_some_and(|code| *code == *variant.host.dxil) {
        return Err(Refusal::SameAsStock);
    }
    let mut pipeline = HostPipeline::new(&[Shader::raw_sibling(stock, variant)], None, false).ok_or(Refusal::PsoRefused)?;
    // Made again from the program's unpromoted form for want of room in the root signature: that is the stock
    // program's form, by its hash, without the raw change.
    if pipeline.stages.iter().any(|stage| stage.lean.is_some() || stage.fallback) {
        return Err(Refusal::BoundOther);
    }
    for stage in &mut pipeline.stages {
        // (What a replacement under this hash does, and the raw translation does not.)
        stage.heap_structures = false;
    }
    crate::host::name(&pipeline.pso, || format!("{} rr raw {keep:03x}", stock.hash));
    super::prebind::ahead(&pipeline);
    Ok(pipeline)
}

type AbiField = (&'static str, fn(&Translated, &Translated) -> bool);

/// What the bindings of a stage follow from, of its translation's record and of what vodka 0.7.7's translator says
/// beside it (`crate::vodka077::More`).
const ABI_FIELDS: [AbiField; 13] = [
    ("stage", |a, b| a.host.stage == b.host.stage),
    ("user_data", |a, b| a.host.user_data == b.host.user_data),
    ("static_samplers", |a, b| a.host.static_samplers == b.host.static_samplers),
    ("samplers", |a, b| a.host.samplers == b.host.samplers),
    ("root_cbvs", |a, b| a.host.root_cbvs == b.host.root_cbvs),
    ("root_srvs", |a, b| a.host.root_srvs == b.host.root_srvs),
    ("root_uavs", |a, b| a.host.root_uavs == b.host.root_uavs),
    ("root_indexed_views", |a, b| a.host.root_indexed_views == b.host.root_indexed_views),
    ("half_views", |a, b| a.host.half_views == b.host.half_views),
    ("slot_views", |a, b| a.host.slot_views == b.host.slot_views),
    ("promoted", |a, b| a.host.promoted == b.host.promoted),
    ("vodka", |a, b| a.vodka == b.vodka),
    ("threads", |a, b| a.threads == b.threads),
];

fn abi_difference(a: &Translated, b: &Translated) -> Option<&'static str> {
    ABI_FIELDS.iter().find(|(_, same)| !same(a, b)).map(|(name, _)| *name)
}

#[cfg(test)]
mod abi_tests {
    use super::super::{Translated, native_half};
    use super::abi_difference;
    use cmac_shader::emit::{HostShader, Promoted, UserData};
    use cmac_shader::{HwStage, RootType};

    fn stock() -> HostShader {
        HostShader {
            stage: HwStage::Cs,
            dxil: vec![7],
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0; 2],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            promoted: Promoted::default(),
        }
    }

    fn of(host: HostShader) -> Translated {
        native_half(host, Vec::new())
    }

    fn changed() -> Vec<(&'static str, Translated)> {
        let with = |name: &'static str, change: fn(&mut Translated)| {
            let mut shader = of(stock());
            change(&mut shader);
            (name, shader)
        };
        vec![
            with("stage", |s| s.host.stage = HwStage::Ps),
            with("user_data", |s| {
                s.host.user_data.push(UserData { index: 0, slot: 1, root: RootType::Constants, dword: 2 });
            }),
            with("static_samplers", |s| s.host.static_samplers.push(sampler())),
            with("samplers", |s| s.host.samplers.push([1, 2, 3, 4])),
            with("root_cbvs", |s| s.host.root_cbvs.push(3)),
            with("root_srvs", |s| s.host.root_srvs.push(3)),
            with("root_uavs", |s| s.host.root_uavs.push(3)),
            with("root_indexed_views", |s| {
                s.host.root_indexed_views.push(cmac_shader::resource::RootIndexedView {
                    table_slot: 1,
                    constant_slot: 2,
                    constant_dword: 3,
                    byte_offset: 4,
                    shift: 5,
                });
            }),
            with("half_views", |s| s.host.half_views.push((1, 2))),
            with("slot_views", |s| s.host.slot_views.push((1, 2))),
            with("promoted", |s| s.host.promoted.cbvs.push((128, 1, 2))),
            with("vodka", |s| s.vodka = Some(std::sync::Arc::new(crate::vodka077::More { bundle: 3, ..Default::default() }))),
            with("threads", |s| s.threads = Some([8, 8, 1])),
        ]
    }

    fn sampler() -> cmac_shader::emit::StaticSampler {
        cmac_shader::emit::StaticSampler::from_words([0; 4])
    }

    #[test]
    fn abi_difference_names_the_field_that_differs() {
        let stock = of(stock());
        let changed = changed();
        assert_eq!(changed.len(), super::ABI_FIELDS.len(), "every compared field has a case");
        for (name, shader) in &changed {
            assert_eq!(abi_difference(&stock, shader), Some(*name));
            assert_eq!(abi_difference(shader, &stock), Some(*name));
        }
    }

    #[test]
    fn abi_difference_ignores_what_no_binding_depends_on() {
        let base = of(stock());
        let mut other = stock();
        other.dxil = vec![1, 2, 3];
        other.lds_meetings = [4, 1];
        other.half_accesses = 9;
        other.constant_reads.push((1, 2, 3, 4));
        assert_eq!(abi_difference(&base, &of(other)), None);
    }

    #[test]
    fn abi_difference_reports_the_first_of_several_fields() {
        let base = of(stock());
        let mut other = stock();
        other.slot_views.push((1, 2));
        other.user_data.push(UserData { index: 0, slot: 1, root: RootType::Constants, dword: 2 });
        assert_eq!(abi_difference(&base, &of(other)), Some("user_data"));
    }
}

#[cfg(test)]
mod rr_raw_slot_tests {
    use super::{KeepSlots, Part, RAW_KEEP_SLOTS, RawDispatch, part, part_of, raw_bound_key, raw_dispatch, raw_key};
    use crate::rrraw::state::{self, CULL, Knobs, MATERIAL, OPAQUE, PROGRAMS, Refusal, Token, WATER, WATER_SSR};

    fn token(raw: bool, keep: u16) -> Token {
        Token { title_frame: 7, serial: 3, raw, issued: true, knobs: Knobs { keep, ..Knobs::BOOT } }
    }

    #[test]
    fn rr_raw_only_the_cull_is_keyed_by_the_keep_mask() {
        assert_eq!(raw_key(CULL, 0x444), 0x444);
        assert_eq!(raw_key(CULL, 0x244), 0x244);
        for program in [OPAQUE, WATER, WATER_SSR, MATERIAL] {
            assert_eq!(raw_key(program, 0x444), raw_key(program, 0x244), "{program:016x}");
        }
    }

    #[test]
    fn rr_raw_stock_token_selects_no_sibling() {
        for program in [OPAQUE, WATER, WATER_SSR, CULL, MATERIAL] {
            assert_eq!(raw_bound_key(program, Token::STOCK), None, "{program:016x}");
            assert_eq!(raw_bound_key(program, token(false, 0x244)), None, "{program:016x}");
            assert_eq!(raw_bound_key(program, token(true, 0x244)), Some(raw_key(program, 0x244)), "{program:016x}");
        }
    }

    #[test]
    fn rr_raw_keep_slots_hold_one_program_per_mask_and_make_each_once() {
        let slots = KeepSlots::<u32>::new();
        assert_eq!(slots.made(0x444), None);
        assert_eq!(slots.fill(0x444, || Ok(1)), Some(Ok(())));
        assert_eq!(slots.fill(0x244, || Ok(2)), Some(Ok(())));
        assert_eq!(slots.made(0x444), Some(&1));
        assert_eq!(slots.made(0x244), Some(&2));
        assert_eq!(slots.made(0x144), None);
        assert_eq!(slots.fill(0x444, || panic!("a mask that has its program is not made again")), None);
        assert_eq!(slots.made(0x444), Some(&1));
    }

    #[test]
    fn rr_raw_refused_mask_stays_refused_and_binds_nothing() {
        let slots = KeepSlots::<u32>::new();
        assert_eq!(slots.fill(0x744, || Err(Refusal::Abi("user_data"))), Some(Err(Refusal::Abi("user_data"))));
        assert_eq!(slots.made(0x744), None);
        assert_eq!(slots.fill(0x744, || panic!("a refused mask is not tried again")), None);
        assert_eq!(slots.fill(0x444, || Ok(1)), Some(Ok(())));
        assert_eq!(slots.made(0x444), Some(&1));
    }

    #[test]
    fn rr_raw_keep_slot_is_reserved_before_its_program_is_made_and_only_the_maker_reports() {
        let slots = std::sync::Arc::new(KeepSlots::<u32>::new());
        let (entered, has_entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let first = {
            let slots = slots.clone();
            std::thread::spawn(move || {
                slots.fill(0x244, || {
                    entered.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(1)
                })
            })
        };
        has_entered.recv().unwrap();
        assert_eq!(slots.made(0x244), None, "a reserved mask binds nothing until its program is published");
        assert_eq!(slots.fill(0x444, || Ok(2)), Some(Ok(())), "another mask takes the next slot meanwhile");
        let (started, has_started) = std::sync::mpsc::channel();
        let second = {
            let slots = slots.clone();
            std::thread::spawn(move || {
                started.send(()).unwrap();
                slots.fill(0x244, || panic!("a reserved mask is not made a second time"))
            })
        };
        has_started.recv().unwrap();
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), Some(Ok(())), "the maker reports what it published");
        assert_eq!(second.join().unwrap(), None, "the caller that found the mask reserved reports nothing");
        assert_eq!((slots.made(0x244), slots.made(0x444)), (Some(&1), Some(&2)));
    }

    #[test]
    fn rr_raw_dispatch_under_a_raw_token_without_a_published_sibling_is_absent() {
        let raw = token(true, 0x244);
        let bound = |slots: &KeepSlots<u32>, token: Token| {
            raw_dispatch(token, raw_bound_key(CULL, token).and_then(|key| slots.made(key)).is_some())
        };
        let slots = KeepSlots::<u32>::new();
        assert_eq!(bound(&slots, raw), RawDispatch::Absent, "a mask nobody made");
        assert_eq!(slots.fill(0x244, || Err(Refusal::PsoRefused)), Some(Err(Refusal::PsoRefused)));
        assert_eq!(bound(&slots, raw), RawDispatch::Absent, "a refused mask");
        let full = KeepSlots::<u32>::new();
        for mask in 0..RAW_KEEP_SLOTS as u16 {
            full.fill(mask, || Ok(0));
        }
        assert_eq!(full.fill(0x244, || Ok(1)), Some(Err(Refusal::NoSlot)));
        assert_eq!(bound(&full, raw), RawDispatch::Absent, "a mask past the last slot");
        let made = KeepSlots::<u32>::new();
        made.fill(0x244, || Ok(1));
        assert_eq!(bound(&made, raw), RawDispatch::Sibling, "the control: a published mask binds");
        assert_eq!(bound(&made, token(false, 0x244)), RawDispatch::Stock, "a stock token is not absent and binds no sibling");
        assert_eq!(bound(&made, Token::STOCK), RawDispatch::Stock);
    }

    #[test]
    fn rr_raw_mask_past_the_last_slot_is_refused_without_being_made() {
        let slots = KeepSlots::<u32>::new();
        for mask in 0..RAW_KEEP_SLOTS as u16 {
            assert_eq!(slots.fill(mask, || Ok(u32::from(mask))), Some(Ok(())));
        }
        assert_eq!(slots.fill(0x444, || panic!("no slot is left to hold it")), Some(Err(Refusal::NoSlot)));
        assert_eq!(slots.made(0x444), None);
        assert_eq!(slots.made(1), Some(&1));
    }

    /// From larp-more-better's `pipeline/dual.rs` (`rr_raw_siblings_match_the_stock_abi_for_every_keep_mask`), and here
    /// up to the pipeline itself: every program of the title's gets its sibling, for each keep mask of the cull. The
    /// programs are the title's own and lie in no repository: without `CMAC_CORPUS_DXBC_DIR` there is nothing to check.
    #[test]
    fn rr_raw_each_of_the_titles_five_programs_gets_a_sibling_pipeline() {
        let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR").map(std::path::PathBuf::from) else {
            eprintln!("rr raw siblings: not checked, CMAC_CORPUS_DXBC_DIR names no directory");
            return;
        };
        if let Some(text) = in_a_run_of_its_own() {
            println!("{}", text.lines().filter(|line| line.contains("rr raw sibling of ")).collect::<Vec<_>>().join("\n"));
            return;
        }
        crate::shader_replace::open().unwrap();
        let mut made = 0;
        for program in PROGRAMS {
            let bytes = std::fs::read(dir.join(format!("{program:016x}.dxbc"))).expect("a program of the title's");
            assert_eq!(&blake3::hash(&bytes).as_bytes()[..8], &program.to_be_bytes());
            let stock = super::super::shader("compute", &bytes);
            let own = stock.translated().expect("the stock translation");
            for keep in [0x444, 0x244, 0x144, 0x744, 0x440] {
                if program != CULL && keep != 0x444 {
                    continue;
                }
                let sibling = match super::sibling(&stock, keep) {
                    Ok(sibling) => sibling,
                    Err(why) => panic!("{program:016x} keep {keep:03x}: {why:?}"),
                };
                assert!(sibling.compute && sibling.stages.len() == 1);
                assert_eq!(sibling.stages[0].shader.hash, stock.hash, "{program:016x}: the title's name for it");
                let code = sibling.stages[0].shader.dxil_bytes(false).expect("its code is kept");
                assert_ne!(Some(code), stock.dxil_bytes(false), "{program:016x} keep {keep:03x} is not the stock program");
                made += 1;
            }
            println!("rr raw sibling of {program:016x}: made (the stock program here: {})", if own.replaced { "a replacement" } else { "the title's" });
        }
        assert_eq!(made, 9);
    }

    /// Prints each line of the log to the standard output, whichever thread wrote it.
    struct Printed;

    impl tracing::Subscriber for Printed {
        fn enabled(&self, of: &tracing::Metadata<'_>) -> bool {
            *of.level() <= tracing::Level::INFO
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            struct Message(String);
            impl tracing::field::Visit for Message {
                fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            println!("{}", message.0);
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// Runs the calling test once more in a process of its own with Beer RR asked for, since a run is armed once at
    /// most: none in that process, and what it printed in the first one.
    fn in_a_run_of_its_own() -> Option<String> {
        const CASE: &str = "CMAC_TEST_RR_RAW_BOOT";
        if std::env::var_os(CASE).is_some() {
            tracing::subscriber::set_global_default(Printed).unwrap();
            return None;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
            .env(CASE, "1")
            .env("CMAC_RR_RAW", "1")
            .env("CMAC_RR_RAW_TITLE", "beer")
            // The folder of replacements lies beside a built engine, not beside this test: none, unless one is named.
            .env("CMAC_SHADER_REPLACE", std::env::var_os("CMAC_SHADER_REPLACE").unwrap_or_else(|| "0".into()))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success() && text.contains("1 passed;"), "{text}{}", String::from_utf8_lossy(&output.stderr));
        Some(text)
    }

    fn arm_lines(text: &str) -> Vec<&str> {
        text.lines().filter_map(|line| line.find("CMAC_RR_RAW_ARM ").map(|at| line[at..].trim())).collect()
    }

    static PUT_BACK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    fn put_back(_: &'static str) -> bool {
        // (The title may ask for its next frame at once: the programs have to be stock before this is called.)
        assert!(!state::armed() && !state::boot_mode());
        PUT_BACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn reported() -> state::ArmReport {
        state::ArmReport { sites: state::ArmReport::ALL_SITES, hooks: 0, title: state::TitleMode::Beer, reason: "ok" }
    }

    /// CMAC's own rule: nothing is made once the world shows. The title made none of the five programs here, so at the
    /// fence the whole run is stock, its state is put back once and one line names the first piece that is missing.
    #[test]
    fn rr_raw_a_piece_missing_at_the_fence_makes_the_run_stock_and_one_line_names_it() {
        if let Some(text) = in_a_run_of_its_own() {
            let lines = arm_lines(&text);
            assert_eq!(lines.len(), 2, "{text}");
            assert!(lines[0].contains(" ok=1 ") && lines[0].ends_with(" reason=ok"), "{lines:?}");
            assert!(lines[1].contains(" ok=0 ") && lines[1].contains(" siblings=0/5 host_pso=4/4 "), "{lines:?}");
            assert!(lines[1].ends_with(" reason=not_ready:sibling:fd8393c7f4e0e3da:not_made"), "{lines:?}");
            return;
        }
        use std::sync::atomic::Ordering::Relaxed;
        state::on_stand_down(put_back);
        assert!(state::arm(reported()));
        assert!(state::boot_mode() && state::preparing());
        state::close_preparation();
        assert!(!state::armed() && !state::boot_mode() && !state::preparing());
        assert_eq!(PUT_BACK.load(Relaxed), 1);
        assert!(state::boot_frame().is_none());
        // Too late: nothing is asked for and nothing is made.
        super::seen(&std::sync::Arc::new(super::Shader::for_test("compute", "fd8393c7f4e0e3da")));
        assert!(super::asked().programs.is_empty());
        state::close_preparation();
        assert_eq!(PUT_BACK.load(Relaxed), 1, "once a run");
    }

    /// The whole preparation with the title's own programs, one of them seen before the title's report and the others
    /// after it: every piece is there at the fence and the run is raw. (`CMAC_CORPUS_DXBC_DIR`, as above.)
    #[test]
    fn rr_raw_a_run_with_every_piece_stays_armed_at_the_fence() {
        let Some(dir) = std::env::var_os("CMAC_CORPUS_DXBC_DIR").map(std::path::PathBuf::from) else {
            eprintln!("rr raw preparation: not checked, CMAC_CORPUS_DXBC_DIR names no directory");
            return;
        };
        if let Some(text) = in_a_run_of_its_own() {
            let lines = arm_lines(&text);
            assert_eq!(lines.len(), 2, "{text}");
            assert!(lines[1].contains(" ok=1 ") && lines[1].ends_with(" siblings=5/5 host_pso=4/4 reason=ok"), "{lines:?}");
            for program in PROGRAMS {
                assert!(text.contains(&format!("CMAC_RR_RAW_SIBLING hash={program:016x}")), "{program:016x}: {text}");
            }
            println!("{}", text.lines().filter(|line| line.contains("CMAC_RR_RAW")).collect::<Vec<_>>().join("\n"));
            return;
        }
        crate::shader_replace::open().unwrap();
        state::on_stand_down(put_back);
        for (index, program) in PROGRAMS.into_iter().enumerate() {
            let bytes = std::fs::read(dir.join(format!("{program:016x}.dxbc"))).expect("a program of the title's");
            super::super::shader("compute", &bytes);
            if index == 0 {
                assert!(state::arm(reported()));
            }
        }
        state::close_preparation();
        assert!(state::armed() && state::boot_mode() && !state::preparing());
        assert_eq!(PUT_BACK.load(std::sync::atomic::Ordering::Relaxed), 0);
        for program in PROGRAMS {
            assert!(super::bound(program, token(true, state::boot_keep())).is_some(), "{program:016x}");
            assert!(super::bound(program, Token::STOCK).is_none(), "{program:016x}");
        }
    }

    /// A pipeline can be made before the title's state is reported: what it is to the chain is known all the same.
    #[test]
    fn rr_raw_every_program_of_the_chain_is_known_before_arming() {
        assert!(!crate::rrraw::armed());
        let of = |compute: bool, programs: &[u64]| {
            let hashes: Vec<String> = programs.iter().map(|program| format!("{program:016x}")).collect();
            part_of(compute, hashes.iter().map(String::as_str))
        };
        use state::{ALPHA_RESOLVE, COMPUTE_TRACE, RESOLVE, SPATIAL_FILTER, SSR_VARIANT, STOCK_ONLY, WATER_RESOLVE};
        let chain = [ALPHA_RESOLVE, COMPUTE_TRACE, RESOLVE, SPATIAL_FILTER, SSR_VARIANT, WATER_RESOLVE];
        for program in PROGRAMS.into_iter().chain(chain).chain(STOCK_ONLY) {
            assert_eq!(of(true, &[program]), Some(Part::Compute(program)), "{program:016x}");
        }
        assert_eq!(of(true, &[0x1234_5678_9abc_def0]), None);
        assert_eq!(of(true, &[]), None);
    }

    /// CMAC's own: a boot that did not ask for Beer RR has no part in any pipeline and asks for no sibling.
    #[test]
    fn rr_raw_off_marks_no_pipeline_and_asks_for_no_sibling() {
        assert!(!crate::rrraw::requested(), "the test process runs with CMAC_RR_RAW unset");
        for program in PROGRAMS {
            let hash = format!("{program:016x}");
            assert_eq!(part_of(true, [hash.as_str()].into_iter()), Some(Part::Compute(program)), "the control");
            assert_eq!(part(true, [hash.as_str()].into_iter()), None);
            super::seen(&std::sync::Arc::new(super::Shader::for_test("compute", &hash)));
            assert!(super::bound(program, token(true, 0x444)).is_none());
        }
        assert!(super::asked().programs.is_empty(), "no program was queued");
    }
}
