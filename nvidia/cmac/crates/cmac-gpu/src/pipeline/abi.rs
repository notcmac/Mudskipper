//! What a second pipeline of one of the title's programs must share with the stock one to be bound in its place: the
//! translation's bindings ([`abi_difference`], Beer RR's and the self-tuning's), and the pipeline's own layout and
//! the hooks a dispatch runs by it ([`pipeline_difference`], the self-tuning's). And the making of one self-tuning
//! sibling ([`tuned_sibling`], the learning plan's §5 B2).
//!
//! `ABI_FIELDS` and `abi_difference` came here from `super::raw` on 2026-12-23, unchanged, with their tests.
//!
//! [`pipeline_difference`] (review B §3.4): a sibling whose root signature, views, heap flag, rectangle stage or
//! vertex slots differ is refused, and so is one whose Ray Reconstruction roles, hair resolve or Beer RR part
//! differ: those hooks read the bound pipeline, and would otherwise stop on a tuned program. (`crate::draw` also
//! keeps running them by the stock pipeline; this is the second line.) The root signature must be the same
//! object: `super::host`'s root signatures are kept by their bytes, so the same layout gives the same object, and
//! the exactness check (B3) needs it so.
//!
//! Cache: NONE. Nothing here is in a translation key; a tuned translation's key is B1's
//! (`cmac_shader::emit::rules_for_amd_tuned`), and it is not kept in the shader cache in v1 (made again each run).
use std::sync::Arc;

use super::host::HostPipeline;
use super::{Shader, Translated};

type AbiField = (&'static str, fn(&Translated, &Translated) -> bool);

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

/// The first binding field whose value differs between two translations of one program, `None` if they bind alike.
pub(super) fn abi_difference(a: &Translated, b: &Translated) -> Option<&'static str> {
    ABI_FIELDS.iter().find(|(_, same)| !same(a, b)).map(|(name, _)| *name)
}

/// What a stage of a made pipeline is bound by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StageShape {
    pub(crate) user_data: Option<(u32, u32)>,
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    pub(crate) root_srvs: Vec<(u8, u32)>,
    pub(crate) root_uavs: Vec<(u8, u32)>,
    pub(crate) flat_tables: Vec<(u8, u32)>,
    pub(crate) promoted_cbvs: Vec<(u8, u32, u32, u8, u32)>,
    pub(crate) promoted_tables: Vec<(u8, u32, u32, u8)>,
    pub(crate) promoted_srvs: Vec<(u8, u32, u32, u32, u8)>,
    pub(crate) promoted_shifts: Option<u32>,
    pub(crate) bundles: (bool, bool),
    pub(crate) static_params: u64,
    pub(crate) lean: bool,
    pub(crate) fallback: bool,
    pub(crate) quad: bool,
    pub(crate) walks_listed: bool,
    pub(crate) heap_structures: bool,
}

/// What a made pipeline is bound by and what the dispatch path's hooks read of it: the part of a [`HostPipeline`] a
/// sibling must share with the stock pipeline ([`pipeline_difference`]). Kept apart from the pipeline, which the
/// maker moves after its publish hook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) compute: bool,
    pub(crate) mesh: bool,
    pub(crate) rects: bool,
    pub(crate) tile: bool,
    pub(crate) slots: u32,
    pub(crate) quad_stage: bool,
    /// The root signature object's address.
    pub(crate) root: usize,
    pub(crate) hair_resolve: bool,
    pub(crate) rr: crate::rr::Roles,
    pub(crate) raw: bool,
    pub(crate) stages: Vec<StageShape>,
}

impl Shape {
    pub(crate) fn of(p: &HostPipeline) -> Shape {
        use windows::core::Interface;
        Shape {
            compute: p.compute,
            mesh: p.mesh,
            rects: p.rects,
            tile: p.tile_pso.is_some(),
            slots: p.slots,
            quad_stage: p.quad_stage,
            root: p.root.as_raw() as usize,
            hair_resolve: p.hair_resolve,
            rr: p.rr,
            raw: p.raw.is_some(),
            stages: p
                .stages
                .iter()
                .map(|s| StageShape {
                    user_data: s.user_data,
                    root_cbvs: s.root_cbvs.clone(),
                    root_srvs: s.root_srvs.clone(),
                    root_uavs: s.root_uavs.clone(),
                    flat_tables: s.flat_tables.clone(),
                    promoted_cbvs: s.promoted_cbvs.clone(),
                    promoted_tables: s.promoted_tables.clone(),
                    promoted_srvs: s.promoted_srvs.clone(),
                    promoted_shifts: s.promoted_shifts,
                    bundles: (s.promoted_bundle.is_some(), s.promoted_uav_bundle.is_some()),
                    static_params: s.static_params,
                    lean: s.lean.is_some(),
                    fallback: s.fallback,
                    quad: s.quad,
                    walks_listed: s.walks_listed,
                    heap_structures: s.heap_structures,
                })
                .collect(),
        }
    }
}

type ShapeField = (&'static str, fn(&Shape, &Shape) -> bool);

/// The pipeline fields a sibling must share with the stock pipeline, in the order they are reported.
const SHAPE_FIELDS: [ShapeField; 12] = [
    ("compute", |a, b| a.compute == b.compute && a.mesh == b.mesh),
    ("rects", |a, b| a.rects == b.rects && a.tile == b.tile),
    ("slots", |a, b| a.slots == b.slots),
    ("quad", |a, b| a.quad_stage == b.quad_stage && a.stages.iter().zip(&b.stages).all(|(x, y)| x.quad == y.quad)),
    ("lean", |a, b| !a.stages.iter().chain(&b.stages).any(|s| s.lean || s.fallback)),
    ("stages", |a, b| a.stages.len() == b.stages.len()),
    ("root", |a, b| a.root == b.root),
    ("views", |a, b| {
        a.stages.iter().zip(&b.stages).all(|(x, y)| {
            x.user_data == y.user_data
                && x.root_cbvs == y.root_cbvs
                && x.root_srvs == y.root_srvs
                && x.root_uavs == y.root_uavs
                && x.flat_tables == y.flat_tables
                && x.promoted_cbvs == y.promoted_cbvs
                && x.promoted_tables == y.promoted_tables
                && x.promoted_srvs == y.promoted_srvs
                && x.promoted_shifts == y.promoted_shifts
                && x.bundles == y.bundles
                && x.static_params == y.static_params
                && x.walks_listed == y.walks_listed
        })
    }),
    ("heap_structures", |a, b| a.stages.iter().zip(&b.stages).all(|(x, y)| x.heap_structures == y.heap_structures)),
    ("hair_resolve", |a, b| a.hair_resolve == b.hair_resolve),
    ("rr", |a, b| a.rr == b.rr),
    ("raw", |a, b| !a.raw && !b.raw),
];

/// The first pipeline field in which sibling `b` differs from stock pipeline `a`, `None` if `b` may be bound in its
/// place. A lean or fallback stage on either side, or a Beer RR part, refuses it ("lean", "raw").
pub(crate) fn pipeline_difference(a: &Shape, b: &Shape) -> Option<&'static str> {
    SHAPE_FIELDS.iter().find(|(_, same)| !same(a, b)).map(|(name, _)| *name)
}

/// Why no tuned sibling was made (the self-tuning's refusals; event 876's lanes by [`Refused::lane`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The stock program is not this tree's plain translation (a replacement, another translator, no code).
    NotStock(&'static str),
    /// B1 did not translate the knobs (refused, or nothing changed).
    NotTranslated(String),
    /// Its bindings differ from the stock translation's (the field).
    Abi(&'static str),
    /// The same code as the stock translation.
    SameAsStock,
    /// The host refused the pipeline.
    ByTheHost,
    /// The pipeline differs from the stock one (the field; "lean" for a lean or fallback form).
    Pipeline(&'static str),
}

impl Refused {
    /// Its lane in event 876 (`payload::learning::SIBLING_REFUSALS`): 0 inputs differ, 1 the same as the original,
    /// 2 lean form, 3 pipeline, 7 other.
    pub(crate) fn lane(&self) -> usize {
        match self {
            Refused::Abi(_) => 0,
            Refused::SameAsStock => 1,
            Refused::Pipeline("lean") => 2,
            Refused::Pipeline(_) | Refused::ByTheHost => 3,
            Refused::NotStock(_) | Refused::NotTranslated(_) => 7,
        }
    }

    /// Whether the variant can never be used (its inputs or its pipeline differ): the saved verdict says so.
    pub(crate) fn lasting(&self) -> bool {
        matches!(self, Refused::Abi(_) | Refused::Pipeline(_))
    }
}

/// A tuned sibling made.
pub(crate) struct Made {
    pub(crate) pipeline: HostPipeline,
    /// The first 16 bytes of the BLAKE3 of the stock and of the sibling's host code (B5's DXIL rule).
    pub(crate) orig: [u8; 16],
    pub(crate) var: [u8; 16],
    /// 2026-12-25 (the cut plan's PO-K7). With a rewrite chain: what it did (sites by rule, cost).
    pub(crate) rewrite: Option<cmac_shader::emit::RewriteOutcome>,
}

fn dxil_hash(bytes: &[u8]) -> [u8; 16] {
    let h = blake3::hash(bytes);
    let mut out = [0; 16];
    out.copy_from_slice(&h.as_bytes()[..16]);
    out
}

/// Why a stock translation takes no tuned or forced sibling (compute here, pixel in
/// `make::tuned_pixel`): a replacement (`replaced`: a folder's file, `CMAC_AMD_39F0_HAND`, or a hand
/// program `CMAC_AMD_HAND` takes, 2026-12-28) or another translator's code. So a program run by its
/// replacement (a hand program) has no sibling on any path: its direct and indirect dispatches and
/// draws all bind the stock pipeline, which is made from the replacement. Pure.
pub(crate) fn tuned_refusal(replaced: bool, other_translator: bool) -> Option<Refused> {
    if replaced {
        return Some(Refused::NotStock("a replacement"));
    }
    if other_translator {
        return Some(Refused::NotStock("another translator"));
    }
    None
}

/// A tuned or forced translation of `container`, with what a rewrite chain did. Every sibling is translated here:
/// the screen effects left out of the stock translation (`crate::shader_cache::postfx_strips`) are left out of it
/// too. Without that the local-exposure grid's forced sibling kept the dark screen edges the composite had lost,
/// and the sky showed squares of the grid's size (2027-01-01). With every effect kept nothing changes.
pub(crate) fn tuned_translation(
    container: &[u8],
    knobs: cmac_shader::emit::AmdKnobs,
    chain: Option<cmac_shader::emit::RewriteChain>,
) -> Result<(cmac_shader::emit::HostShader, Option<cmac_shader::emit::RewriteOutcome>), String> {
    use cmac_shader::emit;
    emit::with_postfx_strips(crate::shader_cache::postfx_strips(container), || match chain {
        Some(chain) => emit::translate_amd_searched(container, knobs, chain)
            .map(|t| (t.shader, Some(t.outcome)))
            .map_err(|e| e.refusal.words().to_owned()),
        None => emit::translate_amd_tuned(container, knobs).map(|t| (t.shader, None)).map_err(|e| e.refusal.words().to_owned()),
    })
}

/// The self-tuning's sibling of compute program `stock` (the stage of stock pipeline `shape`) with B1's `knobs`:
/// translated by `cmac_shader::emit::translate_amd_tuned` (never the stock code under another name), its bindings
/// checked against the stock translation's, made as a whole pipeline of its own under the compiler guard, and
/// checked against the stock pipeline. `label` names it for tools (`{hash} tune {label}`) and its card time.
/// Called on the self-tuning's maker (`super::make::side_job`), before the fence before the world only.
/// With a rewrite `chain` (the rewrite search's candidate, the learning plan's §6c) it is translated by
/// `cmac_shader::emit::translate_amd_searched` instead: the chain over the base's `knobs` (empty: the stock form).
pub(crate) fn tuned_sibling(
    stock: &Arc<Shader>,
    shape: &Shape,
    knobs: cmac_shader::emit::AmdKnobs,
    chain: Option<cmac_shader::emit::RewriteChain>,
    label: &str,
) -> Result<Made, Refused> {
    let own = stock.translated().ok_or(Refused::NotStock("no translation"))?;
    // (A knob varies the title's program; a replacement is another algorithm. Folder recipes are not in v1.)
    if let Some(why) = tuned_refusal(own.replaced, own.vodka.is_some() || own.lmb.is_some()) {
        return Err(why);
    }
    if stock.container_len() == 0 {
        return Err(Refused::NotStock("a sibling"));
    }
    let container = stock.load_container_vec().ok_or(Refused::NotStock("no container"))?;
    let mut rewrite = None;
    let variant = super::catch_translation(stock.stage, &stock.hash, false, || {
        super::translation_of(&container, |c| {
            let (shader, outcome) = tuned_translation(c, knobs, chain)?;
            rewrite = outcome;
            Ok(shader)
        })
    })
    .map_err(Refused::NotTranslated)?;
    if let Some(field) = abi_difference(own, &variant) {
        return Err(Refused::Abi(field));
    }
    let stock_code = stock.dxil_bytes_for(false, false).ok_or(Refused::NotStock("no code"))?;
    if variant.host.dxil.is_empty() {
        return Err(Refused::NotTranslated("no code".to_owned()));
    }
    if *stock_code == *variant.host.dxil {
        return Err(Refused::SameAsStock);
    }
    let (orig, var) = (dxil_hash(&stock_code), dxil_hash(&variant.host.dxil));
    let made = {
        let _compile = super::guard::Compile::begin();
        HostPipeline::new(&[Shader::raw_sibling(stock, variant)], None, false)
    };
    let pipeline = made.ok_or(Refused::ByTheHost)?;
    if let Some(field) = pipeline_difference(shape, &Shape::of(&pipeline)) {
        return Err(Refused::Pipeline(field));
    }
    crate::host::name(&pipeline.pso, || format!("{} tune {label}", stock.hash));
    // (Its card time apart from the original's: `crate::cardzones` names a pipeline by this at its first mark.)
    let _ = pipeline.card_name.set(Box::leak(format!("{} ~t{label}", stock.hash).into_boxed_str()));
    super::prebind::ahead(&pipeline);
    Ok(Made { pipeline, orig, var, rewrite })
}

/// p05-s3 (2026-12-26, `CMAC_AMD_P05S3_TWIN`, `crate::amd_speed::shader_replace::p05s3_twin`): stock
/// program `stock`'s sibling whose code is `dxil` (39f0's hand build), every other part of the plain
/// translation kept: the same host interface, so the same root signature object and the same bind
/// as the stock pipeline `shape` describes. Never bound for play: only B3's shadow check runs it,
/// on the stock pipeline's bound arguments. `label` names it for the host and the card times.
pub(crate) fn twin_sibling(stock: &Arc<Shader>, shape: &Shape, dxil: Vec<u8>, label: &str) -> Result<HostPipeline, Refused> {
    let own = stock.translated().ok_or(Refused::NotStock("no translation"))?;
    if own.replaced {
        // (The twin compares the hand build with the plain translation: with the program replaced
        // for play, CMAC_AMD_39F0_HAND or a folder's file, the original is no longer that.)
        return Err(Refused::NotStock("a replacement"));
    }
    if own.vodka.is_some() || own.lmb.is_some() {
        return Err(Refused::NotStock("another translator"));
    }
    if dxil.is_empty() {
        return Err(Refused::NotTranslated("no code".to_owned()));
    }
    let stock_code = stock.dxil_bytes_for(false, false).ok_or(Refused::NotStock("no code"))?;
    if *stock_code == *dxil {
        return Err(Refused::SameAsStock);
    }
    let mut host = own.host.clone();
    host.dxil = dxil;
    let variant = Translated {
        host,
        used: own.used.clone(),
        stores: own.stores,
        stores_by_address: own.stores_by_address,
        stores_images: own.stores_images,
        picks_views: own.picks_views.clone(),
        threads: own.threads,
        // (Its bind is the stock pipeline's in the check: the translation's words and views.)
        replaced: false,
        vodka: None,
        lmb: None,
        dxil: std::sync::Mutex::new(None),
    };
    if let Some(field) = abi_difference(own, &variant) {
        return Err(Refused::Abi(field));
    }
    let made = {
        let _compile = super::guard::Compile::begin();
        HostPipeline::new(&[Shader::raw_sibling(stock, variant)], None, false)
    };
    let pipeline = made.ok_or(Refused::ByTheHost)?;
    if let Some(field) = pipeline_difference(shape, &Shape::of(&pipeline)) {
        return Err(Refused::Pipeline(field));
    }
    crate::host::name(&pipeline.pso, || format!("{} {label}", stock.hash));
    let _ = pipeline.card_name.set(Box::leak(format!("{} ~{label}", stock.hash).into_boxed_str()));
    Ok(pipeline)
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
mod shape_tests {
    use super::*;

    #[test]
    fn every_sibling_is_translated_with_the_screen_effects_left_out() {
        // (Split so that this test does not count itself.)
        let calls = [concat!("translate_amd_", "tuned("), concat!("translate_amd_", "searched(")];
        for (file, source, want) in [
            ("abi.rs", include_str!("abi.rs"), 1),
            ("make.rs", include_str!("make.rs"), 0),
            ("offline.rs", include_str!("../offline.rs"), 0),
        ] {
            for call in calls {
                assert_eq!(source.matches(call).count(), want, "{file}: {call} only in tuned_translation");
            }
        }
    }

    // 2026-12-28 (translator plan phase 3): a program run by its replacement (a hand program taken by
    // `CMAC_AMD_HAND` sets `replaced` as a folder's file does) gets no tuned or forced sibling, so the
    // hand form is what its direct and indirect dispatches and draws bind; the plain translation does.
    #[test]
    fn a_replaced_program_takes_no_tuned_or_forced_sibling() {
        assert_eq!(tuned_refusal(true, false), Some(Refused::NotStock("a replacement")));
        assert_eq!(tuned_refusal(true, true), Some(Refused::NotStock("a replacement")));
        assert_eq!(tuned_refusal(false, true), Some(Refused::NotStock("another translator")));
        assert_eq!(tuned_refusal(false, false), None);
    }

    fn stage() -> StageShape {
        StageShape {
            user_data: Some((0, 4)),
            root_cbvs: vec![(1, 0)],
            root_srvs: vec![],
            root_uavs: vec![(2, 0)],
            flat_tables: vec![],
            promoted_cbvs: vec![],
            promoted_tables: vec![],
            promoted_srvs: vec![],
            promoted_shifts: None,
            bundles: (false, false),
            static_params: 0,
            lean: false,
            fallback: false,
            quad: false,
            walks_listed: false,
            heap_structures: false,
        }
    }

    fn shape() -> Shape {
        Shape {
            compute: true,
            mesh: false,
            rects: false,
            tile: false,
            slots: 0,
            quad_stage: false,
            root: 0x1000,
            hair_resolve: false,
            rr: crate::rr::Roles::default(),
            raw: false,
            stages: vec![stage()],
        }
    }

    #[test]
    fn a_sibling_of_the_same_shape_may_be_bound() {
        assert_eq!(pipeline_difference(&shape(), &shape()), None);
    }

    #[test]
    fn pipeline_difference_names_each_field_including_the_dispatch_hooks() {
        let cases: Vec<(&str, fn(&mut Shape))> = vec![
            ("compute", |s| s.compute = false),
            ("rects", |s| s.tile = true),
            ("slots", |s| s.slots = 3),
            ("quad", |s| s.stages[0].quad = true),
            ("lean", |s| s.stages[0].lean = true),
            ("lean", |s| s.stages[0].fallback = true),
            ("stages", |s| s.stages.push(stage())),
            ("root", |s| s.root = 0x2000),
            ("views", |s| s.stages[0].root_uavs.push((3, 0))),
            ("views", |s| s.stages[0].user_data = None),
            ("heap_structures", |s| s.stages[0].heap_structures = true),
            ("hair_resolve", |s| s.hair_resolve = true),
            ("raw", |s| s.raw = true),
        ];
        for (name, change) in cases {
            let mut b = shape();
            change(&mut b);
            assert_eq!(pipeline_difference(&shape(), &b), Some(name), "{name}");
        }
        // A stock pipeline with a lean form or a Beer RR part is never tuned either.
        let mut a = shape();
        a.raw = true;
        assert_eq!(pipeline_difference(&a, &a), Some("raw"));
    }

    #[test]
    fn refusals_fall_in_their_event_lanes() {
        assert_eq!(Refused::Abi("user_data").lane(), 0);
        assert_eq!(Refused::SameAsStock.lane(), 1);
        assert_eq!(Refused::Pipeline("lean").lane(), 2);
        assert_eq!(Refused::Pipeline("root").lane(), 3);
        assert_eq!(Refused::NotTranslated("x".into()).lane(), 7);
        assert!(Refused::Pipeline("rr").lasting() && Refused::Abi("x").lasting());
        assert!(!Refused::SameAsStock.lasting() && !Refused::NotTranslated("x".into()).lasting());
    }
}
