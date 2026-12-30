//! 2026-12-22. Translator as a third translator of this engine
//! (`CMAC_SHADER_TRANSLATOR=lmb081`; off unless set, and for NVIDIA cards alone).
//!
//! The translator is LMB's `larp-shader` crate as it is at v0.8.1 (GPL-3.0-or-later, 82a3657),
//! kept whole in `crates/lmb-shader` (its switches are named `CMAC_LMB_*` there, and it reads a
//! raw view's shift where this layer packs it: see the headers of the files changed for that).
//! It is a later child of the translator the other two come from, with many more passes that
//! make the card's work smaller, and with bindings of its own out of the title's tables
//! ([`More`]). This file is what stands between it and the layer, as `crate::vodka077` is for
//! another port's.
//!
//! **With the switch unset nothing here runs.** Every way into this file asks [`translates`]
//! or [`asked`] first and else goes on to `crate::shader_cache` as before; nothing of it is in
//! a file the other two translators' keys are made of. With it set, its translations are
//! entries of their own ([`key`], names that begin `lmb081`), beside the others' in the same
//! folder: three translators' entries never mix, and going back finds the old ones whole.
//!
//! **What keeps another translation in such a run.** A program the replacement folder has code
//! for (a replacement takes the interface of this tree's translation), and one with a screen
//! effect left out (LMB's translator leaves none out), are not given to it.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Once, OnceLock};

use cmac_pipeline::{Cache, Converter};
use cmac_shader::emit::{HostShader, StaticSampler, Strips, UserData};
use cmac_shader::resource::RootIndexedView;
use lmb_shader::emit as theirs;

/// The name `CMAC_SHADER_TRANSLATOR` gives this translator.
pub(crate) const NAME: &str = "lmb081";

/// What LMB's translator says of a stage beyond the fields of this tree's record: the views it
/// reads through root parameters of the host's where the console program reads a table. It
/// travels in the record itself ([`more_of`]), never by the host code: two programs whose
/// code is the same bytes may read other entries of other tables.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct More {
    /// Constant views as root constant buffer views: the register `b<n>` in
    /// [`PROMO_CBV_SPACE`], the title's table root parameter, the entry there, and the end of
    /// the bytes read of it. Reads at offsets the code computes are not among them: they go
    /// through the table's own view as before (LMB's `lower.rs`), which the card bounds.
    pub(crate) cbvs: Vec<(u8, u8, u32, u32)>,
    /// Shader resource views and unordered-access views, each kind one root descriptor table in
    /// [`STATIC_VIEW_SPACE`]: the register (its place in the table), the title's table root
    /// parameter, the entry there.
    pub(crate) srvs: Vec<(u8, u8, u32)>,
    pub(crate) uavs: Vec<(u8, u8, u32)>,
    /// Tables whose list of view slots is read as a root constant buffer view, `b<slot>` in
    /// [`FLAT_TABLE_SPACE`]: the title's table root parameter, and how many entries are read.
    pub(crate) flat: Vec<(u8, u32)>,
}

impl More {
    /// Whether the stage has anything a root signature must have room for.
    pub(crate) fn promotes(&self) -> bool {
        !(self.cbvs.is_empty() && self.srvs.is_empty() && self.uavs.is_empty() && self.flat.is_empty())
    }
}

pub(crate) const PROMO_CBV_SPACE: u32 = theirs::PROMO_CBV_SPACE;
pub(crate) const STATIC_VIEW_SPACE: u32 = theirs::STATIC_VIEW_SPACE;
pub(crate) const FLAT_TABLE_SPACE: u32 = theirs::FLAT_TABLE_SPACE;

pub(crate) fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| named() || only().is_some())
}

/// Whether every program is this translator's: `CMAC_SHADER_TRANSLATOR` names it.
fn named() -> bool {
    static NAMED: OnceLock<bool> = OnceLock::new();
    *NAMED.get_or_init(|| names_it(std::env::var("CMAC_SHADER_TRANSLATOR").ok().as_deref()))
}

struct Only {
    programs: HashSet<u64>,
    /// The engine's own list ([`FASTER`]), for the cards it was measured on alone.
    built_in: bool,
    /// With the tunings of [`FASTER_TUNES`]: the engine's own list, and a file that says so
    /// ([`WITH_TUNINGS`]).
    tuned: bool,
}

/// The line a file of `CMAC_LMB_ONLY` asks for the measured tunings with (the launcher's `tune`).
const WITH_TUNINGS: &str = "# with the measured tunings";

/// 2026-12-24. The programs an RTX 50 card ran faster in this translator's code than, each timed on
/// the card itself in the same flight over the city (`CMAC_CARD_TIMES_FILE`), and faster by more
/// than two flights of the same code differ. Those that gained from a tuning of their own have it in
/// [`FASTER_TUNES`]. (Not this translator's register modes, `CMAC_LMB_BLACKWELL_REG_OPT`: the four
/// that were flown over the same programs gained nothing together, and the card was reset in the
/// flight of the fifth, `f32-ur-aggr`.)
const FASTER: &[u64] = include!("lmb081/faster.rs");

/// The tuning some of [`FASTER`] ran faster with, in the form of `CMAC_LMB_SHADER_TUNE_JSON`.
const FASTER_TUNES: &str = include_str!("lmb081/faster-tunes.json");

/// Whether this run's programs have the tunings of [`FASTER_TUNES`]: the engine's own list on a
/// card it was measured for, or a file that asks for them.
fn with_tunings() -> bool {
    only().is_some_and(|only| only.tuned) && on()
}

/// 2026-12-24. The programs that are this translator's in a run, by the first sixteen digits of the
/// BLAKE3 of their container (as every log line names them): all others keep the translations and
/// the pipelines they have. So a program is drawn by whichever translator's code the card runs
/// faster, without the 80,000 pipelines of the title being made again. [`FASTER`] unless
/// `CMAC_LMB_ONLY=<file>` names a list of its own (`auto` is as if it were not set); none with
/// `CMAC_LMB_ONLY=0`, with a file that lists nothing, and where another translator is named.
fn only() -> Option<&'static Only> {
    static ONLY: OnceLock<Option<Only>> = OnceLock::new();
    ONLY.get_or_init(|| {
        let set = std::env::var_os("CMAC_LMB_ONLY").filter(|p| !p.is_empty() && p != "auto");
        if set.as_deref().and_then(|v| v.to_str()).is_some_and(|v| matches!(v.trim(), "0" | "off")) {
            return None;
        }
        if named() || !crate::vodka077::asked() {
            if set.is_some() {
                tracing::warn!("CMAC_LMB_ONLY: only beside CMAC_SHADER_TRANSLATOR=vodka077, not used");
            }
            return None;
        }
        let Some(path) = set else {
            return (!FASTER.is_empty()).then(|| Only { programs: FASTER.iter().copied().collect(), built_in: true, tuned: true });
        };
        let (programs, tuned) = match std::fs::read_to_string(&path) {
            Ok(text) => (programs_listed(&text), asks_for_tunings(&text)),
            Err(e) => {
                tracing::warn!(error = %e, "CMAC_LMB_ONLY: the list cannot be read, not used");
                return None;
            }
        };
        tracing::info!(programs = programs.len(), tuned, "CMAC_LMB_ONLY: these programs alone are LARP More Better v0.8.1's translator's");
        (!programs.is_empty()).then_some(Only { programs, built_in: false, tuned })
    })
    .as_ref()
}

/// Which programs are this translator's, for the identity the prepared pipelines are kept under
/// (`crate::pipeline::manifest`): another list is other pipelines, though no translation's own
/// key moves for it ([`key`]). Nothing where every program is.
pub(crate) fn list_digest() -> Option<[u8; 32]> {
    let only = only()?;
    let mut programs: Vec<u64> = only.programs.iter().copied().collect();
    programs.sort_unstable();
    let mut hash = blake3::Hasher::new();
    for program in programs {
        hash.update(&program.to_le_bytes());
    }
    if only.tuned {
        hash.update(FASTER_TUNES.as_bytes());
    }
    Some(*hash.finalize().as_bytes())
}

/// Whether a list has the line [`WITH_TUNINGS`].
fn asks_for_tunings(text: &str) -> bool {
    text.lines().any(|line| line.trim() == WITH_TUNINGS)
}

/// The programs a list names: the first word of each line, if it is sixteen hex digits.
fn programs_listed(text: &str) -> HashSet<u64> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.len() == 16)
        .filter_map(|word| u64::from_str_radix(word, 16).ok())
        .collect()
}

/// Whether the listed program of `container` (its `hash`) can be given to this translator: it
/// [`stands_alone`]. Found out once a program.
fn may_be_given(container: &[u8], hash: u64) -> bool {
    static KNOWN: Mutex<BTreeMap<u64, bool>> = Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    *known.entry(hash).or_insert_with(|| {
        let alone = stands_alone(container, hash);
        if !alone {
            tracing::info!("CMAC_LMB_ONLY: {hash:016x} shares a layout with other programs, it stays with vodka 0.7.7's translator");
        }
        alone
    })
}

/// Whether one program may be this translator's while the others are another port's: the two read
/// the same code of it. Each rewrites the code of some programs that share data with others, and
/// not alike: the lighting tiles' word past pixel 4,096, the lists of tiles two halves of a console
/// wave allocate, the shadow atlas's bytes. One of those programs alone in the other's layout would
/// be read wrong in every picture. A program that cannot be read is not given away either.
fn stands_alone(container: &[u8], hash: u64) -> bool {
    /// The two writers of the shadow atlas beside the seven LMB rewrites after the code is read.
    const ATLAS_WRITERS: [u64; 2] = [0xeb9a_057a_81d1_8c42, 0xe6ac_855a_4cdd_b16d];
    if theirs::shadow_atlas_layout_hashes().contains(&hash) || ATLAS_WRITERS.contains(&hash) || theirs::rr_raw(hash) {
        return false;
    }
    let codes = || {
        let parsed = lmb_shader::Container::parse(container).ok()?;
        let part = parsed.part(lmb_shader::FourCC::DXIL)?.data;
        let lmb: Vec<_> = lmb_shader::native_programs(part).ok()?.iter().map(|p| p.patched_code()).collect();
        let vodka: Vec<_> = larp_shader::native_programs(part).ok()?.iter().map(|p| p.patched_code()).collect();
        Some((lmb, vodka))
    };
    codes().is_some_and(|(lmb, vodka)| !lmb.is_empty() && lmb == vodka)
}

/// Whether a `CMAC_SHADER_TRANSLATOR` value names it.
fn names_it(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == NAME)
}

/// Whether programs are translated by it in this run (an NVIDIA card). Asked once the host is
/// known.
pub fn on() -> bool {
    if !asked() {
        return false;
    }
    // (The engine's own list: silent on every other card, which keeps the one translator.)
    if only().is_some_and(|only| only.built_in) {
        return cmac_shader::emit::host_nvidia() && facts().blackwell;
    }
    if cmac_shader::emit::host_nvidia() {
        return true;
    }
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        tracing::warn!("CMAC_SHADER_TRANSLATOR=lmb081: for NVIDIA cards alone, this tree's own translator is used")
    });
    false
}

/// Whether the program of `container` is given to it: every program in a run with the switch
/// but one the replacement folder has code for and one with a screen effect left out.
pub fn translates(container: &[u8]) -> bool {
    if !on() {
        return false;
    }
    let hash = blake3::hash(container).to_hex();
    let hash = &hash[..16];
    // (Without a list every program goes on; with one, a listed one does.)
    let number = u64::from_str_radix(hash, 16).unwrap_or_default();
    if !named() && !only().is_some_and(|only| only.programs.contains(&number)) {
        return false;
    }
    // (The folder is asked first: reading it settles the lighting tiles' word, which
    // `stands_alone` has to know.)
    !["vertex", "pixel", "compute", "mesh"].iter().any(|stage| crate::shader_replace::has(hash, stage))
        && !crate::shader_cache::postfx_strips(container).any()
        && (named() || may_be_given(container, number))
}

/// Says once which translator this run's shaders are made by.
pub(crate) fn say() {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        let translator = if on() && named() {
            NAME
        } else if crate::vodka077::on() {
            "vodka077"
        } else {
            "cmac"
        };
        tracing::info!(translator, "shader translator of this run (CMAC_SHADER_TRANSLATOR)");
    });
}

/// What the host can do, as far as a translation follows from it.
#[derive(Debug, Clone, Copy)]
struct Facts {
    windows: bool,
    blackwell: bool,
    native_16bit: bool,
    ray_queries: bool,
}

/// [`Facts`] of a translation without a device ([`offline_host`]).
static OFFLINE: OnceLock<Facts> = OnceLock::new();

/// For the offline command, which makes no device: the host taken for granted, a card of
/// native Windows with 16-bit shader operations and ray queries. `CMAC_LMB_HOST_NATIVE_16BIT=0`
/// and `CMAC_LMB_HOST_BLACKWELL=1` say otherwise. Nothing unless the switch is set.
pub fn offline_host() {
    if !asked() {
        return;
    }
    let set = |name: &str, unset: bool| match std::env::var(name).as_deref().map(str::trim) {
        Ok("1" | "on" | "true" | "yes") => true,
        Ok("0" | "off" | "false" | "no") => false,
        _ => unset,
    };
    let _ = OFFLINE.set(Facts {
        windows: true,
        blackwell: set("CMAC_LMB_HOST_BLACKWELL", false),
        native_16bit: set("CMAC_LMB_HOST_NATIVE_16BIT", true),
        ray_queries: true,
    });
}

fn facts() -> Facts {
    if let Some(&facts) = OFFLINE.get() {
        return facts;
    }
    let host = crate::host::host();
    Facts {
        windows: !crate::host::on_wine(),
        blackwell: host.is_some_and(|h| h.is_nvidia_blackwell()),
        native_16bit: crate::host::native_16bit_ops() == Some(true),
        ray_queries: host.and_then(|h| crate::host::raytracing_tier(&h.device)).is_some_and(|tier| tier >= 11),
    }
}

/// Gives LMB's translator the host as this layer has it, as LMB's own layer does when its
/// device is made (`larp-gpu`'s `host.rs` 2813-2888): what does not change once, the wave size
/// and the view heap's limits whenever they differ.
fn ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let facts = facts();
        theirs::set_host_nvidia(true);
        theirs::set_host_nvidia_windows(facts.windows);
        theirs::set_host_amd(false);
        theirs::set_host_blackwell(facts.blackwell);
        theirs::set_host_native_16bit(facts.native_16bit);
        // (Triangle positions from the layer's pool, no extension: the programs that would
        // read them all have replacements here, so none is given to this translator.)
        theirs::sites::set_host_rt(facts.ray_queries, false, false);
        theirs::set_learned_no_live_quads(Vec::new());
        // As LMB's `pipeline/cs_canon.rs` `latch_cs_bank0`: both on unless switched off.
        let flag = |name: &str| {
            !std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
        };
        theirs::set_cs_bank0(theirs::CsBank0::resolve(
            flag("CMAC_LMB_CS_S23_SINGLE_BANK"),
            flag("CMAC_LMB_CS_SINGLE_ROOT"),
        ));
        let tuned = if with_tunings() {
            theirs::set_measured_tunes(FASTER_TUNES).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "the measured tunings cannot be read, not used");
                0
            })
        } else {
            0
        };
        let state = |on: bool| passes().into_iter().filter(|p| p.1 == on).map(|p| p.0).collect::<Vec<_>>().join(" ");
        let set = switches_set();
        tracing::info!(
            sources = %hex(&lmb_shader::TRANSLATOR_DIGEST),
            blackwell = facts.blackwell,
            native_16bit = facts.native_16bit,
            measured_tunings = tuned,
            passes_on = %state(true),
            passes_off = %state(false),
            fast_math = ?theirs::fast_fp_mode(),
            switches_set = %if set.is_empty() { "none".to_owned() } else { set.join(" ") },
            "CMAC_SHADER_TRANSLATOR=lmb081: programs without a replacement are translated by LARP More Better v0.8.1's translator"
        );
    });
    let wave = cmac_shader::emit::host_max_wave();
    if theirs::host_uses_wave32() != cmac_shader::emit::host_uses_wave32() || !WAVE_GIVEN.swap(true, Relaxed) {
        theirs::set_host_max_wave(wave);
    }
    let (heap, title) = (cmac_shader::emit::view_heap_limit(), cmac_shader::emit::view_title_limit());
    if theirs::view_heap_limit() != heap {
        theirs::set_view_heap_limit(heap);
    }
    if theirs::view_title_limit() != title {
        theirs::set_view_title_limit(title);
    }
}

/// Whether LMB's translator was given the wave size once (it has no way of being asked it).
static WAVE_GIVEN: AtomicBool = AtomicBool::new(false);

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The `CMAC_LMB_*` switches set in this run, as `NAME=value`.
fn switches_set() -> Vec<String> {
    lmb_shader::SWITCHES
        .iter()
        .filter_map(|name| Some(format!("{name}={}", std::env::var_os(name)?.to_string_lossy())))
        .collect()
}

/// LMB's passes that a switch turns on or off, by the short names its notes give them, and
/// whether each runs now: for the log line at the start. The clean-up passes over the emitted
/// code are one number, `CMAC_LMB_SHADER_OPT`.
fn passes() -> Vec<(&'static str, bool)> {
    vec![
        ("wide-user-data-loads", theirs::abi_wide_loads_enabled()),
        ("nextgen-codegen", theirs::nextgen_codegen_enabled()),
        ("gfx-reg-opt", theirs::gfx_reg_opt_enabled()),
        ("lighting-gates", theirs::lighting_gates_enabled()),
        ("loop-lighting-gates", theirs::loop_lighting_gates_enabled()),
        ("pixel-wave-skip", theirs::pixel_wave_skip_enabled()),
        ("wave-fast-skip", theirs::wave_fast_skip_enabled()),
        ("wavec-opt", theirs::wavec_opt_enabled()),
        ("wave-scalar-tests", theirs::wave_scalar_tests_enabled()),
        ("flm3-fast", theirs::flm3_fast_enabled()),
        ("flm-fmad", theirs::flm_fmad_enabled()),
        ("finite-legacy-mul", theirs::w14_finite_legacy_mul_enabled()),
        ("legacy-mul-zero-sign", theirs::legacy_mul_zero_sign_enabled()),
        ("fmad-contract", theirs::e3_fmad_contract_enabled()),
        ("load-vec-wide", theirs::e3_load_vec_wide_enabled()),
        ("load-vectorize-align", theirs::load_vectorize_align_enabled()),
        ("demand-sink", theirs::e3_demand_sink_enabled()),
        ("sink-lca", theirs::sink_lca()),
        ("native-f16-ext", theirs::e3_native_f16_ext_enabled()),
        ("f16-ssa", theirs::f16_ssa_enabled()),
        ("mesh-f16-io", theirs::mesh_fp16_io_enabled()),
        ("mesh-f16-sram", theirs::mesh_f16_intrinsic_sram_enabled()),
        ("mesh-fold", theirs::w14_mesh_workgroup_fold_enabled()),
        ("mesh-fold-v2", theirs::w14_mesh_workgroup_fold_v2_enabled()),
        ("mesh-fold-dyn", theirs::e3_mesh_fold_dyn_enabled()),
        ("uniform-viewid", theirs::e3_uniform_viewid_enabled()),
        ("uniform-size-view", theirs::nv_uniform_size_view_enabled()),
        ("lds-preload", theirs::w5_e2_lds_preload_enabled()),
        ("rayquery-dead-lds", theirs::rayquery_dead_lds_enabled()),
        ("write-only-lds-strip", theirs::write_only_lds_strip_enabled()),
        ("fixed-lds-stores", theirs::fixed_lds_stores_enabled()),
        ("f1-fast-scan", theirs::f1_fast_scan_enabled()),
        ("lane-guard-demand", theirs::lane_guard_demand_enabled()),
        ("unread-query-state-drop", theirs::unread_query_state_drop_enabled()),
        ("pressure-hoist", theirs::w32_pressure_hoist_enabled()),
        ("pressure-v2", theirs::w32_pressure_v2_enabled()),
        ("cbv-remat", theirs::w32_cbv_remat_enabled()),
        ("flat-tables", theirs::flat_table_uldc_enabled()),
        ("promoted-constants", theirs::promo_cbv_uldc_enabled()),
        ("promoted-constants-compute", theirs::uldc_cs_s2_only_enabled()),
        ("flat-tables-compute", theirs::uldc_cs_s3_only_enabled()),
        ("gfx-flat-tables", theirs::e3_gfx_uldc_s3_enabled()),
        ("static-views", theirs::static_view_promo_enabled()),
        ("static-views-pixel", theirs::ps_space4_enabled()),
        ("dense-user-data", theirs::dense_user_data()),
    ]
}

/// What the keys of its translations take in, beside the program and its rules: its sources as
/// its own build script digests them, this file's part ([`FORMAT`]), and its settings as it
/// runs with them. After LMB's `host_profile` (`larp-gpu`'s `shader_cache.rs` 242-348). And
/// another port's, which is where a program it does not translate goes.
pub(crate) fn key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        crate::descriptor::host::probe_view_limit();
        ready();
        let mut hash = blake3::Hasher::new();
        hash.update(b"cmac: LARP More Better v0.8.1's translator");
        hash.update(&FORMAT.to_le_bytes());
        hash.update(&lmb_shader::TRANSLATOR_DIGEST);
        let bank0 = theirs::cs_bank0();
        for flag in [
            bank0.s23(),
            bank0.single_root(),
            theirs::host_uses_wave32(),
            theirs::native_blackwell_wave32(),
            theirs::sites::nvapi_op98(),
            theirs::sites::triangle_positions_6_10(),
            theirs::sites::host_ray_queries(),
            theirs::host_nvidia(),
            theirs::host_nvidia_windows(),
            theirs::host_blackwell(),
            theirs::host_is_amd(),
            theirs::host_native_16bit(),
            theirs::heap_first_lane(),
            theirs::bvh_fences_enabled(),
            theirs::coherent_views_enabled(),
        ] {
            hash.update(&[u8::from(flag)]);
        }
        for (name, on) in passes() {
            hash.update(name.as_bytes());
            hash.update(&[u8::from(on)]);
        }
        hash.update(&[theirs::e3_gfx_uldc_ps_s2_cap()]);
        for number in [
            theirs::cs_space4_min_insts() as u64,
            theirs::ps_space4_max_inputs() as u64,
            u64::from(theirs::loop_limit()),
            u64::from(theirs::view_heap_limit()),
            u64::from(theirs::view_title_limit()),
            u64::from(theirs::shader_opt()),
            u64::from(theirs::host_float_bits()),
        ] {
            hash.update(&number.to_le_bytes());
        }
        // Its switches, as they are written (LMB leaves out one set to its own default; here
        // that translates again, which is the safe side).
        for name in lmb_shader::SWITCHES {
            if let Some(value) = std::env::var_os(name) {
                hash.update(name.as_bytes());
                hash.update(value.as_encoded_bytes());
                hash.update(&[0]);
            }
        }
        if let Some(digest) = theirs::blackwell_reg_table_digest() {
            hash.update(b"blackwell table");
            hash.update(&digest);
        }
        if let Some(value) = theirs::no_live_quads_key() {
            hash.update(b"no live quads");
            hash.update(value.as_bytes());
        }
        hash.update(b"vodka077");
        hash.update(&crate::vodka077::key());
        *hash.finalize().as_bytes()
    })
}

/// Which translator made a translation of this file's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Lmb,
    /// Another port's, where LMB's gave none that fits ([`fell_back`]).
    Vodka,
    /// In its unpromoted form, for the bounds of a root constant view
    /// (`crate::shader_cache::PROMOTED_CBV_BOUNDS_ENV`).
    VodkaUnbounded,
}

/// The translation of `container`: LMB's, else another port's. `quad`: the quad mask
/// variant; `unpromoted`: the form without bindings out of the title's tables, its stage
/// interface in 32-bit elements ([`plain`]).
fn translate(container: &[u8], quad: bool, unpromoted: bool) -> Result<(HostShader, By), String> {
    ready();
    match by_lmb(container, quad, unpromoted) {
        Ok(host) => Ok((host, By::Lmb)),
        Err(reason) => {
            let made = by_vodka(container, quad, unpromoted)
                .map_err(|e| format!("{reason}; by vodka 0.7.7's translator: {e}"))?;
            fell_back(container, &reason);
            Ok(made)
        }
    }
}

fn by_lmb(container: &[u8], quad: bool, unpromoted: bool) -> Result<HostShader, String> {
    let translate = || if quad { theirs::translate_quad_masked(container) } else { theirs::translate(container) };
    // Its promoted constant views' rows in four bits each, as the bind makes them for every
    // translator (`crate::draw`'s `promoted`): never the twelve bits of its wider window.
    let make = || theirs::with_promo_window(false, || if unpromoted { plain(translate) } else { translate() });
    // (A panic is a program it does not translate, not one without a shader.)
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make))
        .map_err(|_| "the translator panicked".to_owned())?
        .map_err(|e| e.to_string())?;
    if let Some(reason) = does_not_fit(&made) {
        return Err(reason.to_owned());
    }
    Ok(ours(made))
}

/// `translate` with none of the bindings [`More`] is for and with stage interfaces of 32-bit
/// elements alone, as this tree's and the translators write them: a stage that runs so fits
/// beside any other stage. After LMB's `pipeline.rs` 549-551.
fn plain<R>(translate: impl FnOnce() -> R) -> R {
    use theirs::{
        CsBank0, with_cs_bank0, with_cs_single_root, with_e3_gfx_uldc_s3, with_flat_table_uldc, with_mesh_f16_intrinsic_sram,
        with_mesh_fp16_io, with_promo_cbv_uldc, with_ps_space4, with_static_view_promo, with_uldc_cs_s2_only,
        with_uldc_cs_s3_only,
    };
    let interface = || with_mesh_f16_intrinsic_sram(false, || with_mesh_fp16_io(false, translate));
    let views = || with_static_view_promo(false, || with_ps_space4(false, || with_e3_gfx_uldc_s3(false, interface)));
    let tables = || with_flat_table_uldc(false, || with_promo_cbv_uldc(false, || with_cs_single_root(false, views)));
    with_cs_bank0(CsBank0::default(), || with_uldc_cs_s3_only(false, || with_uldc_cs_s2_only(false, tables)))
}

/// Why this layer cannot run LMB's translation `t`, if it cannot.
fn does_not_fit(t: &theirs::HostShader) -> Option<&'static str> {
    use lmb_shader::{HwStage, RootType};
    if t.user_data.iter().any(|u| u.root == RootType::Other(theirs::USER_PROMO_DELTAS_WIDE)) {
        return Some("rows of promoted constant views in a form this layer does not make");
    }
    if t.user_data.iter().any(|u| matches!(root(u.root), cmac_shader::RootType::Other(n) if !fills(n))) {
        return Some("a user-data dword this layer has no value for");
    }
    if t.root_uavs.iter().any(|&s| s == theirs::sites::SLOT_POOL || theirs::sites::is_rtas_slot(s)) {
        return Some("triangle positions out of buffers this layer does not bind");
    }
    if theirs::uses_nvapi_op98(&t.dxil) {
        return Some("an extension of the driver's this layer does not set up");
    }
    if t.static_views.iter().any(|v| usize::from(v.reg) >= MOST_VIEWS) {
        return Some("more promoted views than a bind lays out");
    }
    if t.stage == HwStage::Ms && !matches!(cmac_shader::emit::mesh_within_limit(&t.dxil), Ok(true)) {
        return Some("a mesh stage over the host's output limit");
    }
    None
}

/// Whether a bind of this layer fills a user-data dword from `source`, one beside the title's own
/// (`crate::draw`'s `host_word`; the rows' in `promoted.rs`). LMB's others are its sun shadows'
/// for ray reconstruction.
fn fills(source: u32) -> bool {
    use cmac_shader::emit::{self as e, sites};
    [
        e::USER_QUAD_MASK,
        e::USER_ZERO,
        e::USER_VIEW_BIAS,
        e::USER_VIEW_ADDRESS,
        e::USER_VIEW_ADDRESS + 1,
        e::USER_GROUP_BASE,
        e::USER_MEMORY_BASE,
        e::USER_PROMOTED_ROWS,
    ]
    .contains(&source)
        || source.wrapping_sub(sites::USER_RTAS) < u32::from(sites::RTAS_VIEWS)
}

/// The most views one promoted table may have (`crate::draw`'s `bind_promoted_bundle`).
const MOST_VIEWS: usize = 64;

/// Translation, as a run by that translator has it: the sun-tile programs and one that reads a
/// root constant view where none is bounded without promoted bindings (`crate::shader_cache`'s
/// `vodka_translation` and `bounded`).
fn by_vodka(container: &[u8], quad: bool, unpromoted: bool) -> Result<(HostShader, By), String> {
    let make = |unpromoted: bool| crate::vodka077::translate(container, quad, unpromoted, Strips::default());
    let unpromoted = unpromoted || crate::vodka077::keeps_unpromoted(container);
    let made = make(unpromoted)?;
    let unbounded = || larp_shader::emit::HostShader::unbounded_cbv_of(&made.promoted.cbvs, &made.constant_reads).is_some();
    if !unpromoted && crate::shader_cache::promoted_cbv_bounds() && unbounded() {
        return make(true).map(|lean| (lean, By::VodkaUnbounded));
    }
    Ok((made, By::Vodka))
}

static FELL_BACK: Mutex<Option<HashSet<[u8; 32]>>> = Mutex::new(None);

fn fell_back(container: &[u8], reason: &str) {
    let hash = blake3::hash(container);
    let programs = {
        let mut met = FELL_BACK.lock().unwrap_or_else(|e| e.into_inner());
        let met = met.get_or_insert_with(HashSet::new);
        if !met.insert(*hash.as_bytes()) {
            return;
        }
        met.len()
    };
    tracing::debug!(hash = &hash.to_hex()[..16], reason, "lmb081: this program takes vodka 0.7.7's translation");
    // (Said at the first and at every doubling of them, as the bounds guard's are.)
    if programs.is_power_of_two() {
        tracing::info!(programs, reason, "lmb081: programs that take vodka 0.7.7's translation, and the last one's reason");
    }
}

/// The BLAKE3 of the host code of each stage of the this file gave out unpromoted for the
/// bounds of a root constant view: a mesh stage of the linked anew is linked in that form
/// (`crate::shader_cache::runs_unpromoted`, which knows those of its own alone).
static UNPROMOTED: Mutex<Option<HashSet<[u8; 32]>>> = Mutex::new(None);

pub(crate) fn runs_unpromoted(dxil: &[u8]) -> bool {
    if !asked() || dxil.is_empty() {
        return false;
    }
    let hash = *blake3::hash(dxil).as_bytes();
    UNPROMOTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|given| given.contains(&hash))
}

fn stage(s: lmb_shader::HwStage) -> cmac_shader::HwStage {
    use cmac_shader::HwStage as O;
    use lmb_shader::HwStage as T;
    match s {
        T::Ls => O::Ls,
        T::Hs => O::Hs,
        T::Es => O::Es,
        T::Gs => O::Gs,
        T::Vs => O::Vs,
        T::Ps => O::Ps,
        T::Ms => O::Ms,
        T::Cs => O::Cs,
    }
}

/// A user-data dword's source. The two translators number their sources alike but for the
/// dword of the promoted constant views' rows, four bits a register from `b0` up in both.
fn root(r: lmb_shader::RootType) -> cmac_shader::RootType {
    use cmac_shader::RootType as O;
    use lmb_shader::RootType as T;
    match r {
        T::Constants => O::Constants,
        T::Descriptor => O::Descriptor,
        T::Table => O::Table,
        T::ImmediateSampler => O::ImmediateSampler,
        T::ResourceHeap => O::ResourceHeap,
        T::SamplerHeap => O::SamplerHeap,
        T::Other(theirs::USER_PROMO_DELTAS) => O::Other(cmac_shader::emit::USER_PROMOTED_ROWS),
        T::Other(n) => O::Other(n),
    }
}

/// LMB's record of a translation as this tree's, with [`More`] in it ([`carry`]).
fn ours(t: theirs::HostShader) -> HostShader {
    let view = |v: &theirs::StaticView| (v.reg, v.table_slot, u32::from(v.entry_idx));
    let more = More {
        cbvs: t.promo_cbvs.iter().map(|c| (c.reg, c.table_slot, u32::from(c.entry_idx), c.max_bytes)).collect(),
        srvs: t.static_views.iter().filter(|v| !v.uav).map(view).collect(),
        uavs: t.static_views.iter().filter(|v| v.uav).map(view).collect(),
        flat: t.flat_tables.clone(),
    };
    // (The host declares `s<n>` for the n-th: where the program names its samplers by their
    // places in LMB's list of the title's, that whole list, as LMB's root signature does.)
    let samplers = t.declared_samplers();
    debug_assert!(samplers.iter().zip(0..).all(|(s, n)| s.0 == n));
    HostShader {
        stage: stage(t.stage),
        dxil: t.dxil,
        user_data: t
            .user_data
            .into_iter()
            .map(|u| {
                let root = root(u.root);
                let rows = root == cmac_shader::RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS);
                UserData { index: u.index, slot: u.slot, root, dword: if rows { 0 } else { u.dword } }
            })
            .collect(),
        samplers: carry(&more),
        static_samplers: samplers
            .into_iter()
            .map(|(_, s)| StaticSampler {
                filter: s.filter,
                address: s.address,
                mip_lod_bias: s.mip_lod_bias,
                max_anisotropy: s.max_anisotropy,
                comparison: s.comparison,
                border: s.border,
                min_lod: s.min_lod,
                max_lod: s.max_lod,
            })
            .collect(),
        root_cbvs: t.root_cbvs,
        root_srvs: t.root_srvs,
        root_uavs: t.root_uavs,
        root_indexed_views: t
            .root_indexed_views
            .into_iter()
            .map(|v| RootIndexedView {
                table_slot: v.table_slot,
                constant_slot: v.constant_slot,
                constant_dword: v.constant_dword,
                byte_offset: v.byte_offset,
                shift: v.shift,
            })
            .collect(),
        half_views: t.half_views,
        half_accesses: t.half_accesses,
        lds_meetings: t.lds_meetings,
        constant_reads: t.constant_reads,
        slot_views: t.slot_views,
        promoted: Default::default(),
    }
}

/// What the first of the rows that carry [`More`] begins with.
const CARRIED: u32 = u32::from_le_bytes(*b"LM81");

/// [`More`] as rows of the record's `samplers`. Those words are the console's own of the
/// stage's immediate samplers, which the layer reads nowhere (it takes `static_samplers`, the
/// same decoded): in a record of this file's they say this instead, so that it goes wherever
/// the record goes. The first row is no sampler's: its own check words are in it.
fn carry(more: &More) -> Vec<[u32; 4]> {
    let mut rows = vec![[0; 4]];
    let place = |register: u8, table: u8| u32::from(register) | u32::from(table) << 8;
    rows.extend(more.cbvs.iter().map(|&(register, table, entry, end)| [1, place(register, table), entry, end]));
    rows.extend(more.srvs.iter().map(|&(register, table, entry)| [2, place(register, table), entry, 0]));
    rows.extend(more.uavs.iter().map(|&(register, table, entry)| [3, place(register, table), entry, 0]));
    rows.extend(more.flat.iter().map(|&(table, entries)| [4, place(0, table), entries, 0]));
    let n = rows.len() as u32;
    rows[0] = [CARRIED, !CARRIED, n, CARRIED ^ n];
    rows
}

/// [`More`] of the translation `host`: none unless LMB's translator made it. Asked when the
/// layer takes a translation in, never at a draw.
pub(crate) fn more_of(host: &HostShader) -> Option<Arc<More>> {
    if !asked() {
        return None;
    }
    carried(&host.samplers).map(Arc::new)
}

fn carried(rows: &[[u32; 4]]) -> Option<More> {
    let (first, rows) = rows.split_first()?;
    let n = rows.len() as u32 + 1;
    if *first != [CARRIED, !CARRIED, n, CARRIED ^ n] {
        return None;
    }
    let mut more = More::default();
    for &[kind, place, a, b] in rows {
        let (register, table) = (place as u8, (place >> 8) as u8);
        match kind {
            1 => more.cbvs.push((register, table, a, b)),
            2 => more.srvs.push((register, table, a)),
            3 => more.uavs.push((register, table, a)),
            4 => more.flat.push((table, a)),
            _ => return None,
        }
    }
    Some(more)
}

// The way in: what the layer calls in place of `crate::shader_cache`'s three.

/// The translation of `container`: by this translator where it is asked for
/// ([`translates`]), else `crate::shader_cache::host_shader`.
pub(crate) fn host_shader(container: &[u8]) -> Result<HostShader, String> {
    if translates(container) {
        return translation(container, false, false);
    }
    crate::shader_cache::host_shader(container)
}

/// The quad mask variant of [`host_shader`].
pub(crate) fn host_shader_quad_masked(container: &[u8]) -> Result<HostShader, String> {
    if translates(container) {
        return translation(container, true, false);
    }
    crate::shader_cache::host_shader_quad_masked(container)
}

/// The form without bindings of its own (a lean stage's, with `quad` its quad mask variant's).
pub(crate) fn host_shader_unpromoted(container: &[u8], quad: bool) -> Result<HostShader, String> {
    if translates(container) {
        return translation(container, quad, true);
    }
    crate::shader_cache::host_shader_unpromoted(container, quad)
}

/// 2026-12-30. The form `form` of the program of `container`, for turns with the one it runs today
/// (`crate::pipeline::nvidia_turns`). Not kept in the cache.
pub(crate) fn other_form(container: &[u8], form: &crate::pipeline::nvidia_turns::Form) -> Result<HostShader, String> {
    use crate::pipeline::nvidia_turns::Form;
    let knobs = match form {
        Form::Vodka => return crate::shader_cache::host_shader(container),
        Form::Short => return crate::vodka077::translate_shortened(container),
        Form::Zones => return crate::vodka077::translate_sun_zones(container),
        Form::With(_) => return Err("it is today's form".to_owned()),
        Form::Lmb(knobs) => knobs.as_deref(),
    };
    let hash = blake3::hash(container).to_hex()[..16].to_owned();
    if crate::shader_cache::postfx_strips(container).any() {
        return Err("a screen effect of it is left out".to_owned());
    }
    if !may_be_given(container, u64::from_str_radix(&hash, 16).unwrap_or_default()) {
        return Err("it shares a layout with other programs".to_owned());
    }
    ready();
    let translate = || by_lmb(container, false, crate::vodka077::keeps_unpromoted(container));
    // (The tunings built in are by program for the whole run: a form with others waits for a way to give them a call.)
    let tuned = theirs::tunes_named(FASTER_TUNES).is_ok_and(|all| all.iter().any(|p| format!("{p:016x}") == hash));
    match knobs {
        None if !tuned || !with_tunings() => translate(),
        _ => Err("its tunings cannot be given for one form yet".to_owned()),
    }
}

/// The sibling of one of the five reflection programs that writes the reflections before the
/// title's own filter, by this translator: `keep` as LMB's `RrRaw::keep`. None where the
/// program is not one of them or is not this translator's to translate; `crate::shader_cache`
/// has this tree's own sibling then. Not kept in the cache. Asked by `crate::pipeline::raw`,
/// which makes the siblings.
pub(crate) fn host_shader_rr_raw(container: &[u8], keep: u16) -> Option<Result<HostShader, String>> {
    let hash = u64::from_str_radix(&blake3::hash(container).to_hex()[..16], 16).ok()?;
    if !theirs::rr_raw(hash) || !translates(container) {
        return None;
    }
    ready();
    let made = theirs::with_promo_window(false, || theirs::translate_rr_raw(container, theirs::RrRaw { keep }));
    Some(made.map_err(|e| e.to_string()).and_then(|t| match does_not_fit(&t) {
        Some(reason) => Err(reason.to_owned()),
        None => Ok(ours(t)),
    }))
}

/// Whether the first stage `first` of a pipeline and its pixel stage `pixel` (their host code)
/// pass every value in elements of the same type: LMB's translator keeps the console's 16-bit
/// elements where the host has 16-bit operations, the others write them as 32-bit ones, and a
/// host pipeline of the two is refused. An input the first stage does not write is none of this
/// check's business, and neither is code it cannot read: the host says what is wrong with those.
pub(crate) fn interfaces_agree(first: &[u8], pixel: &[u8]) -> bool {
    use cmac_shader::{Container, FourCC};
    // (Semantic name in one case, its index, the element's component type; the title's own
    // semantics alone: the system's have the type the host asks for.)
    fn elements(code: &[u8], part: FourCC) -> Vec<(String, u32, u32)> {
        let read = || {
            let c = Container::parse(code).ok()?;
            let data = c.part(part)?.data;
            let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?));
            let (count, base) = (word(0)? as usize, word(4)? as usize);
            let mut out = Vec::new();
            for i in 0..count.min(256) {
                let at = base.checked_add(32 * i)?;
                if word(at + 12)? != 0 {
                    continue;
                }
                let name = data.get(word(at + 4)? as usize..)?.split(|&b| b == 0).next()?;
                out.push((String::from_utf8_lossy(name).to_ascii_uppercase(), word(at + 8)?, word(at + 16)?));
            }
            Some(out)
        };
        read().unwrap_or_default()
    }
    let mut written = elements(first, FourCC::OSG1);
    written.extend(elements(first, FourCC::PSG1));
    elements(pixel, FourCC::ISG1).iter().all(|(name, index, kind)| {
        written.iter().find(|w| w.0 == *name && w.1 == *index).is_none_or(|w| w.2 == *kind)
    })
}

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

/// Keeps this translator's shaders in `dir` from now on, beside the others': nothing unless
/// the switch is set.
pub fn use_cache(dir: &Path) {
    if !asked() {
        return;
    }
    match Cache::open(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(e) => tracing::warn!(error = %e, "lmb081: the shader cache cannot be opened, every shader is translated afresh"),
    }
}

/// Shaders found in the cache and translated since the start, whichever translator's.
pub(crate) fn counts() -> (u64, u64) {
    let (hits, misses) = crate::shader_cache::counts();
    (hits + HITS.load(Relaxed), misses + MISSES.load(Relaxed))
}

fn translation(container: &[u8], quad: bool, unpromoted: bool) -> Result<HostShader, String> {
    // The two sun-tile programs never take a promoted form: with the they drew black blocks in
    // the sun's shadows (`crate::vodka077::keeps_unpromoted`), and nobody has looked at LMB's.
    let unpromoted = unpromoted || crate::vodka077::keeps_unpromoted(container);
    let id = match (quad, unpromoted) {
        (false, false) => "lmb081.dxil",
        (true, false) => "lmb081-quad-mask.dxil",
        (false, true) => "lmb081-unpromoted.dxil",
        (true, true) => "lmb081-quad-mask-unpromoted.dxil",
    };
    let translate = move |c: &[u8]| translate(c, quad, unpromoted);
    let made = match CACHE.get() {
        Some(cache) => cached(cache, id, key(), &rules(container), container, translate),
        None => translate(container),
    };
    let (host, by) = made?;
    if by == By::VodkaUnbounded {
        let hash = *blake3::hash(&host.dxil).as_bytes();
        UNPROMOTED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(hash);
    }
    Ok(host)
}

/// The key part that is the program's own: the rules by hash of both translators that may make
/// it, and whether a build with diagnostics makes another translation of it.
fn rules(container: &[u8]) -> [u8; 32] {
    // (The measured tunings are among the rules, and are given with the host.)
    ready();
    let mut hash = blake3::Hasher::new();
    hash.update(&theirs::rules_for(container));
    hash.update(&crate::vodka077::rules_for(container));
    hash.update(&[
        u8::from(theirs::differs_by_diagnostics(container)),
        u8::from(crate::vodka077::differs_by_diagnostics(container)),
        u8::from(theirs::learned_no_live_quads_takes(container)),
    ]);
    *hash.finalize().as_bytes()
}

/// The cache entry's converter: the key, the rules and the container in ([`KEYED`] bytes before
/// the container), the encoded translation out.
struct Translate<F> {
    id: &'static str,
    translate: F,
    ran: AtomicBool,
}

const KEYED: usize = 32 + 32;

/// This file's part in the key: the entry's encoding, and how LMB's translator is called here.
/// Raise it with either.
const FORMAT: u32 = 1;

impl<F: Fn(&[u8]) -> Result<(HostShader, By), String> + Send + Sync> Converter for Translate<F> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn version(&self) -> u32 {
        FORMAT
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.ran.store(true, Relaxed);
        let (shader, by) = (self.translate)(&input[KEYED..]).map_err(anyhow::Error::msg)?;
        Ok(encode(&shader, by))
    }
}

/// `translate`'s answer for `container`, from the cache when there is one
/// (`crate::shader_cache`'s `cached`).
fn cached(
    cache: &Cache,
    id: &'static str,
    key: &[u8; 32],
    rules: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<(HostShader, By), String> + Send + Sync,
) -> Result<(HostShader, By), String> {
    let input = [&key[..], &rules[..], container].concat();
    let converter = Translate { id, translate, ran: AtomicBool::new(false) };
    for _ in 0..2 {
        let path = cache.get_or_convert(&converter, &input).map_err(|e| format!("{e:#}"))?;
        if let Some(made) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
            let counter = if converter.ran.load(Relaxed) { &MISSES } else { &HITS };
            counter.fetch_add(1, Relaxed);
            return Ok(made);
        }
        tracing::debug!(path = %path.display(), "lmb081: shader cache entry unreadable, translated again");
        let _ = std::fs::remove_file(&path);
    }
    MISSES.fetch_add(1, Relaxed);
    (converter.translate)(container)
}

const MAGIC: &[u8; 4] = b"LM81";

const STAGES: [cmac_shader::HwStage; 8] = {
    use cmac_shader::HwStage as S;
    [S::Ls, S::Hs, S::Es, S::Gs, S::Vs, S::Ps, S::Ms, S::Cs]
};

fn root_code(r: cmac_shader::RootType) -> u32 {
    use cmac_shader::RootType as R;
    match r {
        R::Constants => 0,
        R::Descriptor => 1,
        R::Table => 2,
        R::ImmediateSampler => 3,
        R::ResourceHeap => 4,
        R::SamplerHeap => 5,
        R::Other(x) => 6 + x,
    }
}

fn root_type(code: u32) -> cmac_shader::RootType {
    use cmac_shader::RootType as R;
    match code {
        0 => R::Constants,
        1 => R::Descriptor,
        2 => R::Table,
        3 => R::ImmediateSampler,
        4 => R::ResourceHeap,
        5 => R::SamplerHeap,
        x => R::Other(x - 6),
    }
}

/// An entry: little-endian words and lists with their lengths ahead, closed by a digest of all
/// of it (`crate::shader_cache`'s entries have none; a torn one is caught here before its code
/// reaches the driver).
fn encode(s: &HostShader, by: By) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    fn words(out: &mut Vec<u8>, words: &[u32]) {
        for w in words {
            out.extend(w.to_le_bytes());
        }
    }
    fn bytes(out: &mut Vec<u8>, bytes: &[u8]) {
        words(out, &[bytes.len() as u32]);
        out.extend(bytes);
    }
    let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u32;
    let by = match by {
        By::Lmb => 0,
        By::Vodka => 1,
        By::VodkaUnbounded => 2,
    };
    words(&mut out, &[stage, by]);
    bytes(&mut out, &s.dxil);
    words(&mut out, &[s.user_data.len() as u32]);
    for u in &s.user_data {
        words(&mut out, &[u.index, u32::from(u.slot), root_code(u.root), u.dword]);
    }
    words(&mut out, &[s.samplers.len() as u32]);
    for row in &s.samplers {
        words(&mut out, row);
    }
    words(&mut out, &[s.static_samplers.len() as u32]);
    for t in &s.static_samplers {
        let [u, v, w] = t.address;
        let (bias, low, high) = (t.mip_lod_bias.to_bits(), t.min_lod.to_bits(), t.max_lod.to_bits());
        words(&mut out, &[t.filter, u, v, w, bias, t.max_anisotropy, t.comparison, t.border, low, high]);
    }
    for slots in [&s.root_cbvs, &s.root_srvs, &s.root_uavs] {
        bytes(&mut out, slots);
    }
    words(&mut out, &[s.root_indexed_views.len() as u32]);
    for v in &s.root_indexed_views {
        words(&mut out, &[u32::from(v.table_slot), u32::from(v.constant_slot), v.constant_dword, v.byte_offset, u32::from(v.shift)]);
    }
    words(&mut out, &[s.half_views.len() as u32]);
    for &(slot, dword) in &s.half_views {
        words(&mut out, &[u32::from(slot), dword]);
    }
    words(&mut out, &[s.half_accesses, s.lds_meetings[0], s.lds_meetings[1], s.constant_reads.len() as u32]);
    for &(slot, dword, end, computed) in &s.constant_reads {
        words(&mut out, &[u32::from(slot), dword, end, computed]);
    }
    words(&mut out, &[s.slot_views.len() as u32]);
    for &(slot, entry) in &s.slot_views {
        words(&mut out, &[u32::from(slot), entry]);
    }
    // Own bindings, of a program that took its translation (none in LMB's).
    let p = &s.promoted;
    words(&mut out, &[p.cbvs.len() as u32]);
    for &(register, slot, entry) in &p.cbvs {
        words(&mut out, &[u32::from(register), u32::from(slot), entry]);
    }
    for views in [&p.table_srvs, &p.table_uavs] {
        words(&mut out, &[views.len() as u32]);
        for &(register, slot, entry, shape) in views {
            words(&mut out, &[u32::from(register), u32::from(slot), entry, u32::from(shape)]);
        }
    }
    words(&mut out, &[p.srvs.len() as u32]);
    for &(register, slot, entry, end) in &p.srvs {
        words(&mut out, &[u32::from(register), u32::from(slot), entry, end]);
    }
    crate::vodka077::encode_more(&s.dxil, &mut out);
    let digest = *blake3::hash(&out).as_bytes();
    out.extend(digest);
    out
}

fn decode(entry: &[u8]) -> Option<(HostShader, By)> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn byte(&mut self) -> Option<u8> {
            u8::try_from(self.word()?).ok()
        }
        fn bytes(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
        fn list<T>(&mut self, mut one: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
            let n = self.word()? as usize;
            let mut out = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                out.push(one(self)?);
            }
            Some(out)
        }
    }
    let (body, digest) = entry.split_at_checked(entry.len().checked_sub(32)?)?;
    if blake3::hash(body).as_bytes()[..] != *digest {
        return None;
    }
    let mut r = Reader(body);
    if r.take(4)? != MAGIC {
        return None;
    }
    let stage = *STAGES.get(r.word()? as usize)?;
    let by = match r.word()? {
        0 => By::Lmb,
        1 => By::Vodka,
        2 => By::VodkaUnbounded,
        _ => return None,
    };
    let dxil = r.bytes()?;
    let user_data =
        r.list(|r| Some(UserData { index: r.word()?, slot: r.byte()?, root: root_type(r.word()?), dword: r.word()? }))?;
    let samplers = r.list(|r| Some([r.word()?, r.word()?, r.word()?, r.word()?]))?;
    let static_samplers = r.list(|r| {
        Some(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        })
    })?;
    let (root_cbvs, root_srvs, root_uavs) = (r.bytes()?, r.bytes()?, r.bytes()?);
    let root_indexed_views = r.list(|r| {
        Some(RootIndexedView {
            table_slot: r.byte()?,
            constant_slot: r.byte()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: r.byte().filter(|&s| s < 32)?,
        })
    })?;
    let half_views = r.list(|r| Some((r.byte()?, r.word()?)))?;
    let half_accesses = r.word()?;
    let lds_meetings = [r.word()?, r.word()?];
    let constant_reads = r.list(|r| Some((r.byte()?, r.word()?, r.word()?, r.word()?)))?;
    let slot_views = r.list(|r| Some((r.byte()?, r.word()?)))?;
    let cbvs = r.list(|r| Some((r.byte()?, r.byte()?, r.word()?)))?;
    let table_srvs = r.list(|r| Some((r.byte()?, r.byte()?, r.word()?, r.byte()?)))?;
    let table_uavs = r.list(|r| Some((r.byte()?, r.byte()?, r.word()?, r.byte()?)))?;
    let srvs = r.list(|r| Some((r.byte()?, r.byte()?, r.word()?, r.word()?)))?;
    // An LMB stage says what it binds in its record; a stage of the behind it.
    if by == By::Lmb && carried(&samplers).is_none() {
        return None;
    }
    if by != By::Lmb && (r.0.is_empty() || !crate::vodka077::decode_more(&dxil, &mut r.0)) {
        return None;
    }
    let host = HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        half_views,
        half_accesses,
        lds_meetings,
        constant_reads,
        slot_views,
        promoted: cmac_shader::emit::Promoted { cbvs, table_srvs, table_uavs, srvs },
    };
    r.0.is_empty().then_some((host, by))
}

/// A form of a program as [`offline`] translated it.
pub struct Offline {
    /// `promoted`, `unpromoted` or `quad mask`.
    pub form: &'static str,
    pub shader: Result<HostShader, String>,
    /// Why LMB's translator gave none, where the translation is another port's.
    pub fell_back: Option<String>,
    /// The constant views, shader resource views, unordered-access views and tables it reads
    /// through root parameters of the host's.
    pub promoted: [usize; 4],
}

/// Where two translations of one program part, in words.
fn difference(a: &HostShader, b: &HostShader) -> String {
    if a.dxil != b.dxil {
        let first = a.dxil.iter().zip(&b.dxil).skip(20).position(|(x, y)| x != y).map_or(a.dxil.len().min(b.dxil.len()), |n| n + 20);
        return format!("code of {} and {} bytes, from byte {first} on", a.dxil.len(), b.dxil.len());
    }
    let (a, b) = (HostShader { dxil: Vec::new(), ..a.clone() }, HostShader { dxil: Vec::new(), ..b.clone() });
    format!("the same code, other records: {a:?} and {b:?}")
}

/// The program of `container` in every form the layer may ask for, as at run time: for the
/// offline command. Each is translated twice, and a second translation of other bytes is an
/// error of its own.
pub fn offline(container: &[u8]) -> Vec<Offline> {
    let one = |form: &'static str, quad: bool, unpromoted: bool| {
        let (made, again) = (translate(container, quad, unpromoted), translate(container, quad, unpromoted));
        let fell_back = matches!(&made, Ok((_, By::Vodka | By::VodkaUnbounded)))
            .then(|| by_lmb(container, quad, unpromoted).err().unwrap_or_default());
        let shader = match (made, again) {
            (Ok(a), Ok(b)) if a != b => Err(format!("lmb081: two translations of it are other bytes: {}", difference(&a.0, &b.0))),
            (made, _) => made.map(|m| m.0),
        };
        let more = shader.as_ref().ok().and_then(|h| carried(&h.samplers)).unwrap_or_default();
        let promoted = [more.cbvs.len(), more.srvs.len(), more.uavs.len(), more.flat.len()];
        Offline { form, shader, fell_back, promoted }
    };
    let mut out = vec![one("promoted", false, crate::vodka077::keeps_unpromoted(container)), one("unpromoted", false, true)];
    if out[0].shader.as_ref().is_ok_and(|h| h.stage == cmac_shader::HwStage::Ps) {
        out.push(one("quad mask", true, false));
    }
    out
}

#[cfg(test)]
mod tests;
