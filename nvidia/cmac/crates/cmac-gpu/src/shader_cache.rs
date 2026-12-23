//! Translated shaders kept on disk (decision 0003): under the configured
//! cache folder, keyed by the container's content, by the translator
//! that translated it (the BLAKE3 of its sources and settings, [`build`]),
//! and by the rules by hash that apply to the container's program
//! (`cmac_shader::emit::rules_for`), so a changed translator never serves
//! an old translation, one that did not change keeps its translations
//! through a rebuild, and a rule by hash edited, added or removed translates
//! again only the programs it applies to. The screen effects the screen effect
//! options leave out of a program are part of its key too, and only of the
//! keys of the programs they change ([`postfx_key`]; from vodka,
//! skuza-oss/vodka, GPL-3.0-or-later, 16cf2f1 and c8f4ca2, 2026-12-10). Entries go through
//! `cmac-pipeline`'s content-addressed cache, which writes them
//! atomically; an entry that does not read back is translated again.
//!
//! The entry is our own encoding of [`HostShader`]: a field added to it
//! must be added to `encode` and `decode` too (entries of older builds
//! are ignored anyway).

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cmac_pipeline::{Cache, Converter};
// `Strips` from vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1: the screen effects left out
// of a translation (2026-12-10).
use cmac_shader::emit::{HostShader, StaticSampler, Strips, UserData};
use cmac_shader::resource::RootIndexedView;
use cmac_shader::{HwStage, RootType};

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

/// Keeps translated shaders in `dir` from now on.
pub fn use_shader_cache(dir: PathBuf) {
    match Cache::open(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(e) => tracing::warn!(error = %e, "shader cache: cannot be opened, every shader is translated afresh"),
    }
}

/// Shaders found in the cache and translated since the start.
pub(crate) fn counts() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// What identifies this translator: the BLAKE3 of its sources
/// (`cmac_shader::sources`: the rules by hash are not among them, each
/// program's key takes its own, [`cached`]), of this file (the entries' encoding), of
/// and of the translation settings it runs with (the loop limit, the view heap's null slot and the
/// end of the title's slots there, the clean-up passes, and every
/// `CMAC_` switch a translation reads, `cmac_shader::SWITCHES`).
fn build() -> &'static [u8; 32] {
    static BUILD: OnceLock<[u8; 32]> = OnceLock::new();
    BUILD.get_or_init(|| {
        let limit = cmac_shader::emit::loop_limit();
        if limit != cmac_shader::emit::DEFAULT_LOOP_LIMIT {
            tracing::info!(
                limit,
                "CMAC_SHADER_LOOP_LIMIT: translated loops stop sooner"
            );
        }
        let mut hash = blake3::Hasher::new();
        // The code without its whole-line comments since 2026-12-12 (`cmac_shader::code_of`): a comment
        // edited in the translator no longer gives every player a new translation of every shader.
        for source in cmac_shader::sources().iter().copied().chain([include_str!("shader_cache.rs")]) {
            let code = cmac_shader::code_of(source);
            hash.update(&(code.len() as u64).to_le_bytes());
            hash.update(code.as_bytes());
        }
        hash.update(&limit.to_le_bytes());
        // So are the view heap's null slot (it differs by host GPU) and the
        // null slot that ends the title's slots there (it follows from the
        // host's own regions, `descriptor/host.rs`): a translation cached
        // with another clamp must not be served.
        crate::descriptor::host::probe_view_limit();
        hash.update(&cmac_shader::emit::view_heap_limit().to_le_bytes());
        hash.update(&cmac_shader::emit::view_title_limit().to_le_bytes());
        // And whether the host runs waves of 32 (wave64 programs are made
        // for them then): known once the host is made, as it is now.
        hash.update(&[u8::from(cmac_shader::emit::host_uses_wave32())]);
        hash.update(&cmac_shader::emit::host_float_bits().to_le_bytes());
        // And whether the host is NVIDIA's, whose graphics stages read user
        // data at rows the driver cannot know (`cmac_shader::emit::USER_ZERO`).
        hash.update(&[u8::from(cmac_shader::emit::host_nvidia())]);
        // And the AMD workarounds as this host takes them (taken in from upstream LarpCity's AMD
        // releases on 2026-12-10): BVH builder fences, globally coherent views and first-lane heap indices, whose
        // defaults follow the host (`cmac_shader::emit::set_host_amd`), not only the switches below.
        hash.update(&[
            u8::from(cmac_shader::emit::bvh_fences_enabled()),
            u8::from(cmac_shader::emit::coherent_views_enabled()),
            u8::from(cmac_shader::emit::heap_first_lane_enabled()),
            // From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) 9c7e942: joined descriptors
            // left per lane on an AMD host (`CMAC_AMD_SPLIT_JOINS`), as this host takes it
            // (2026-12-10). The effective value: since 2026-12-23 its default also follows the
            // AMD card's family (off before RDNA 4), so an RX 7000 card never reuses a split
            // translation nor an RX 9000 card a widened one.
            u8::from(cmac_shader::emit::amd_split_joins_enabled()),
        ]);
        // And the programs whose heap indices are marked non-uniform: their default list
        // depends on the host (an RX 6000 card), not only on `CMAC_HEAP_NONUNIFORM`. Nothing
        // where the list is empty, so other hosts' keys do not move for it. (From larp-amd,
        // iceboerg00/larp-amd, GPL-3.0-or-later, 39da78c; 2026-12-10.)
        for program in cmac_shader::emit::heap_nonuniform_programs() {
            hash.update(b"CMAC_HEAP_NONUNIFORM:");
            hash.update(&program.to_le_bytes());
        }
        // From LarpCity (larpcity/larp, GPL-3.0-or-later) #5437 (2de369b2), 2026-12-11 (round 5
        // upstream sync): nothing is hashed where the waterfall loops are not kept, so an NVIDIA
        // host's key moves only by the translator's own change.
        // And whether pixel shaders keep the console's own waterfall loops (Windows RDNA 1),
        // separating enabled vs. disabled translations within the same build (even when
        // `CMAC_PS_KEEP_WATERFALL` is unset and resolved from the host default). Adding
        // `CMAC_PS_KEEP_WATERFALL` to `SWITCHES` and modifying `cmac-shader` sources already
        // gives every host a fresh cache identity once.
        if cmac_shader::emit::ps_keep_waterfall_enabled() {
            hash.update(b"ps_keep_waterfall");
        }
        // So are the switches a translation reads: without them here a
        // run with a translator switch set is served the translations an
        // earlier run of the same executable cached with the switch unset.
        for name in cmac_shader::SWITCHES {
            hash.update(name.as_bytes());
            hash.update(b"=");
            if let Some(value) = std::env::var_os(name) {
                hash.update(value.as_encoded_bytes());
            }
            hash.update(&[0]);
        }
        // And `CMAC_NO_LIVE_QUADS` as it comes out on this host, an AMD card's default
        // included (the host device is made by now, as for the fences above): nothing when
        // it takes no program, so the keys of other hosts stay as they were.
        if let Some(value) = cmac_shader::emit::no_live_quads_key() {
            hash.update(b"CMAC_NO_LIVE_QUADS=");
            hash.update(value.as_bytes());
            hash.update(&[0]);
        }
        // And which clean-up passes ran over the translated code.
        hash.update(&cmac_shader::emit::shader_opt().to_le_bytes());
        // cmac-key:added-begin
        // 2026-12-22. An AMD card's second try with 32-lane forms (`CMAC_WAVE32_RETRY`): its code
        // and that it is armed, only where it is (an AMD card of 64-lane waves, the switch not
        // off), so an NVIDIA card's keys stay as they were.
        if let Some(retry) = cmac_shader::emit::wave32_retry_key() {
            hash.update(b"wave32_retry:");
            hash.update(&retry);
        }
        // cmac-key:added-end
        // cmac-key:added-begin
        // 2026-12-17. And the later switches (`cmac_shader::LATER_SWITCHES`: promoted bindings and
        // what follows them, from vodka 0.7.2) while one of them is on: nothing while none is, and
        // the sources above are then hashed without the code added for them
        // (`cmac_shader::code_of`), so the key is the one it was and the translations a player
        // keeps are served. With one on, every key is another: old and new entries never mix.
        if let Some(later) = cmac_shader::later_key() {
            hash.update(b"later switches");
            hash.update(&later);
            tracing::info!(
                promote_bindings = cmac_shader::emit::promote_bindings_switch(),
                half_host = cmac_shader::emit::half_host(),
                "shader cache: a later switch is on, this run's translations have keys of their own"
            );
        }
        // 2026-12-18. And the form of the fast float shortcuts while `CMAC_SHADER_OPT` names
        // one (`cmac_shader::emit::fast_fp_key`: vodka 0.7.7's strict set and legacy product):
        // nothing with neither named, as in every profile so far.
        if let Some(form) = cmac_shader::emit::fast_fp_key() {
            hash.update(b"fast floats");
            hash.update(form.as_bytes());
        }
        // 2026-12-18. And the other translator while `CMAC_SHADER_TRANSLATOR` names it
        // (`crate::vodka077`: vodka 0.7.7's, with its sources and its settings as it runs):
        // nothing while it does not, so the keys are the ones they were; with it every key
        // is another, and the two translators' entries never mix.
        if crate::vodka077::on() {
            hash.update(b"translator vodka077");
            hash.update(&crate::vodka077::key());
        }
        // cmac-key:added-end
        *hash.finalize().as_bytes()
    })
}

/// The translation of a console shader container, from the cache when
/// there is one.
pub(crate) fn host_shader(container: &[u8]) -> Result<HostShader, String> {
    // cmac-key:added-begin
    if vodka_translates(container) {
        return vodka_translation(container, false, false);
    }
    say_mesh_folds();
    if keeps_unpromoted(container) {
        if let Some(kept) = trial_translation(container) {
            return Ok(kept);
        }
        return host_shader_unpromoted(container, false);
    }
    // cmac-key:added-end
    let translate = |c: &[u8]| cmac_shader::emit::translate(c).map_err(|e| e.to_string());
    translation(container, "shader.dxil", translate)
}

// cmac-key:added-begin
/// 2026-12-18. `CMAC_MESH_FOLD` (`cmac_shader::emit::mesh_fold_enabled`): what the fold came to
/// for the mesh programs translated in this run so far (a program found in the cache is not
/// translated, so not counted), said at the first and at every doubling of them.
fn say_mesh_folds() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    if !cmac_shader::emit::mesh_fold_enabled() {
        return;
    }
    static SAID: AtomicU64 = AtomicU64::new(0);
    let (folded, refused) = cmac_shader::emit::mesh_fold_so_far();
    let seen = folded[0] + refused.iter().map(|r| r.1).sum::<u64>();
    if seen.is_power_of_two() && SAID.swap(seen, Relaxed) != seen {
        tracing::info!(
            folded = folded[0],
            by_counts = folded[1],
            counts_from_thread_0 = folded[2],
            refused = ?refused,
            "mesh fold: mesh programs of 64, 96 or 128 threads translated in this run so far (CMAC_MESH_FOLD)"
        );
    }
}

/// 2026-12-17. The promoted translation of a compute program that has a replacement and is of
/// the trial in force (`CMAC_TRIAL_TRANSLATE`), where the replacement steps aside for it
/// (`crate::shader_replace::trial_keeps`, the tests `shader_replace::apply` makes next): it runs
/// as translated, so it has the promoted form any program without a replacement has, under
/// that form's own entry. None where the replacement is used after all: the unpromoted form.
fn trial_translation(container: &[u8]) -> Option<HostShader> {
    let hash = blake3::hash(container).to_hex();
    let hash = &hash[..16];
    if !crate::shader_replace::trial_names(hash) {
        return None;
    }
    let translate = |c: &[u8]| cmac_shader::emit::translate(c).map_err(|e| e.to_string());
    let host = translation(container, "shader.dxil", translate).ok()?;
    crate::shader_replace::trial_keeps(hash, &host).then_some(host)
}

/// 2026-12-17. Whether the program of `container` keeps its unpromoted form though bindings
/// are promoted (`CMAC_PROMOTE_BINDINGS`): one the replacement folder has code for. A
/// replacement is written against the unpromoted translation's bindings (it reads its
/// constants through the table lists) and takes the translation's interface as its own
/// (`crate::shader_replace::apply`), so the translation beside it must be that form: for the
/// replacement itself, for the translation used when it is refused, and for the fallback
/// without it. (vodka gives its replacements sidecars that name their promoted bindings;
/// ours have none yet.)
fn keeps_unpromoted(container: &[u8]) -> bool {
    if !cmac_shader::emit::promote_bindings_enabled() {
        return false;
    }
    let hash = blake3::hash(container).to_hex();
    let hash = &hash[..16];
    ["vertex", "pixel", "compute", "mesh"].iter().any(|stage| crate::shader_replace::has(hash, stage))
}

/// 2026-12-17. The unpromoted form of a program's translation (its quad mask variant with
/// `quad_masked`) in a run that promotes bindings: what the same program translates to with
/// `CMAC_PROMOTE_BINDINGS` unset, kept in an entry of its own beside the promoted one. For a
/// program with a replacement ([`keeps_unpromoted`]) and for a stage of a pipeline whose root
/// signature has no room for its promoted form (`pipeline::host`; vodka's "lean" stages).
pub(crate) fn host_shader_unpromoted(container: &[u8], quad_masked: bool) -> Result<HostShader, String> {
    if vodka_translates(container) {
        return vodka_translation(container, quad_masked, true);
    }
    let translate = move |c: &[u8]| {
        cmac_shader::emit::with_promotion(false, || {
            if quad_masked {
                cmac_shader::emit::translate_quad_masked(c)
            } else {
                cmac_shader::emit::translate(c)
            }
            .map_err(|e| e.to_string())
        })
    };
    let id = if quad_masked { "shader-quad-mask-unpromoted.dxil" } else { "shader-unpromoted.dxil" };
    translation(container, id, translate)
}

/// 2026-12-18. Whether the program of `container` is translated by vodka 0.7.7's translator
/// (`CMAC_SHADER_TRANSLATOR=vodka077`, `crate::vodka077::translates`): every program in such a run
/// but one the replacement folder has code for, which keeps the translation it has without
/// the switch.
fn vodka_translates(container: &[u8]) -> bool {
    crate::vodka077::translates(container)
}

/// 2026-12-18. The screen effects left out of the program of `container` where vodka 0.7.7's
/// translator translates it: of those asked ([`postfx_asked`]), the ones that translator
/// leaves out of this program.
pub(crate) fn vodka_strips(container: &[u8]) -> Strips {
    crate::vodka077::strips(container, postfx_asked())
}

/// 2026-12-18. The translation of a program by vodka 0.7.7's translator
/// ([`vodka_translates`]), from the cache when there is one: the quad mask variant with
/// `quad_masked`, the form without promoted bindings with `unpromoted` (a lean stage's), each
/// an entry of its own under names no translation of this tree's translator has. The screen
/// effects left out, the rules by hash and the diagnostics mark that go into the entry's key
/// are that translator's own (vodka's `shader_cache::translation`).
fn vodka_translation(container: &[u8], quad_masked: bool, unpromoted: bool) -> Result<HostShader, String> {
    // 2026-12-21. The two sun-tile programs never take the promoted form (black blocks in the
    // sun's shadows). An entry of another name, so none cached before is read again.
    let guarded = crate::vodka077::keeps_unpromoted(container);
    if guarded {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("sun-tile guard active: the two sun shadow programs use unpromoted bindings"));
    }
    let unpromoted = unpromoted || guarded;
    let id = match (quad_masked, unpromoted) {
        (false, false) => "vodka077.dxil",
        (true, false) => "vodka077-quad-mask.dxil",
        (false, true) => "vodka077-unpromoted.dxil",
        (true, true) => "vodka077-quad-mask-unpromoted.dxil",
    };
    let strips = vodka_strips(container);
    let translate = move |c: &[u8]| crate::vodka077::translate(c, quad_masked, unpromoted, strips);
    let out = match CACHE.get() {
        Some(cache) => cached(
            cache,
            id,
            build(),
            cmac_shader::emit::host_uses_wave32(),
            crate::vodka077::differs_by_diagnostics(container),
            &postfx_key(crate::vodka077::rules_for(container), strips),
            container,
            translate,
        ),
        None => translate(container),
    };
    if strips.any() {
        stripped(container, id, strips, &out);
    }
    out
}
// cmac-key:added-end

/// The quad mask variant of a pixel program's translation
/// (`cmac_shader::emit::translate_quad_masked`), from the cache when there
/// is one: an entry of its own, beside the program's translation.
pub(crate) fn host_shader_quad_masked(container: &[u8]) -> Result<HostShader, String> {
    // cmac-key:added-begin
    if vodka_translates(container) {
        return vodka_translation(container, true, false);
    }
    if keeps_unpromoted(container) {
        return host_shader_unpromoted(container, true);
    }
    // cmac-key:added-end
    let translate = |c: &[u8]| cmac_shader::emit::translate_quad_masked(c).map_err(|e| e.to_string());
    translation(container, "shader-quad-mask.dxil", translate)
}

fn translation(
    container: &[u8],
    id: &'static str,
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<HostShader, String> {
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 (2026-12-10): the screen effects
    // left out of this program ([`postfx_strips`]), set around the translation itself, so every
    // way to it (a cache miss, the retry of an entry that does not read back, no cache) on
    // whatever thread asks for it translates with them; and part of the key of this program's
    // entry alone ([`postfx_key`]). With every effect kept (the default) nothing changes.
    let strips = postfx_strips(container);
    let translate = |c: &[u8]| cmac_shader::emit::with_postfx_strips(strips, || translate(c));
    let out = match CACHE.get() {
        Some(cache) => cached(
            cache,
            id,
            build(),
            cmac_shader::emit::host_uses_wave32(),
            cmac_shader::emit::differs_by_diagnostics(container),
            &postfx_key(cmac_shader::emit::rules_for(container), strips),
            container,
            translate,
        ),
        None => translate(container),
    };
    if strips.any() {
        stripped(container, id, strips, &out);
    }
    out
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and c8f4ca2, after Darner's
// `darner-gpu` `shader_cache` (TrustNo1, GPL-3.0-or-later, release v2026.12.04.01): the screen
// effect rows' switches, read once at the first translation (2026-12-10). vodka's composite
// vignette strip is not wired: our `vignette` row stays `cmac-hle`'s live `screenfx` one.

/// Whether each screen effect is kept, as the settings asked ([`ask_depth_of_field`],
/// [`ask_dark_edges`], [`ask_heat_haze`]); kept unless asked otherwise.
static KEEP_DEPTH_OF_FIELD: AtomicBool = AtomicBool::new(true);
static KEEP_DARK_EDGES: AtomicBool = AtomicBool::new(true);
static KEEP_HEAT_HAZE: AtomicBool = AtomicBool::new(true);

/// The screen effects left out, as they were asked at the first translation ([`postfx_asked`]).
static ASKED: OnceLock<Strips> = OnceLock::new();

/// Keeps the title's depth of field (`kept`) or leaves it out of the programs that work out a
/// circle of confusion (the F1 `depth_of_field` row, `CMAC_DEPTH_OF_FIELD`). Given by
/// `cmac_hle::settings` when it loads, before the title runs: read once, at the first
/// translation, so a later ask changes nothing until the next start.
pub fn ask_depth_of_field(kept: bool) {
    ask(&KEEP_DEPTH_OF_FIELD, kept, "depth_of_field", |s| s.dof);
}

/// Keeps the screen gradient behind the dark screen edges (`kept`) or leaves it out of the
/// composite and of the local-exposure grid together (the F1 `dark_edges` row,
/// `CMAC_DARK_EDGES`); as [`ask_depth_of_field`].
pub fn ask_dark_edges(kept: bool) {
    ask(&KEEP_DARK_EDGES, kept, "dark_edges", |s| s.gradient);
}

/// Keeps the heat-haze shimmer distortion (`kept`) or takes the built-in zero-heat-haze skip
/// path in `PS_EarlyComposite_HeatHaze_*` and `CS_*ApplyDiffusionInScattering_HeatHaze` (the
/// F1 `heat_haze` row, `CMAC_HEAT_HAZE`); as [`ask_depth_of_field`].
pub fn ask_heat_haze(kept: bool) {
    ask(&KEEP_HEAT_HAZE, kept, "heat_haze", |s| s.heat_haze);
}

fn ask(keep: &AtomicBool, kept: bool, row: &str, left_out: fn(Strips) -> bool) {
    keep.store(kept, Ordering::Relaxed);
    if let Some(&asked) = ASKED.get()
        && left_out(asked) == kept
    {
        tracing::warn!(
            row,
            kept,
            "screen effects: asked after the first translation, it takes effect at the next start"
        );
    }
}

/// The strips for the screen effects kept or not (the composite's vignette never: see above).
fn strips_of(depth_of_field: bool, dark_edges: bool, heat_haze: bool) -> Strips {
    Strips {
        vignette: false,
        gradient: !dark_edges,
        dof: !depth_of_field,
        heat_haze: !heat_haze,
    }
}

/// The screen effects left out, read once at the first translation (the settings ask before
/// the title runs, [`ask_depth_of_field`]) and said then when any is. The translator reads
/// none of them, so they are not in `cmac_shader::SWITCHES`: only the programs they change get
/// keys of their own ([`postfx_key`]).
fn postfx_asked() -> Strips {
    *ASKED.get_or_init(|| {
        let asked = strips_of(
            KEEP_DEPTH_OF_FIELD.load(Ordering::Relaxed),
            KEEP_DARK_EDGES.load(Ordering::Relaxed),
            KEEP_HEAT_HAZE.load(Ordering::Relaxed),
        );
        if asked.any() {
            tracing::info!(
                depth_of_field = !asked.dof,
                dark_edges = !asked.gradient,
                heat_haze = !asked.heat_haze,
                "screen effects left out (F1 depth_of_field / dark_edges / heat_haze, \
                 CMAC_DEPTH_OF_FIELD / CMAC_DARK_EDGES / CMAC_HEAT_HAZE = 0): \
                 the programs they change are translated without them"
            );
        }
        asked
    })
}

/// Which of the screen effects asked to be left out ([`postfx_asked`]) change the program of
/// `container` (`cmac_shader::emit::postfx_strips_for`: only a program of exactly the shape
/// looked for); none when none is asked, without a look at the container.
pub(crate) fn postfx_strips(container: &[u8]) -> Strips {
    let asked = postfx_asked();
    if !asked.any() {
        return Strips::default();
    }
    cmac_shader::emit::postfx_strips_for(container, asked)
}

/// The key part of a program's rules by hash (`cmac_shader::emit::rules_for`), with the screen
/// effects left out of it: `rules` unchanged when none is, so every other program keeps its
/// entry, whatever the options; else a digest of its own for each set of them, so a
/// translation is never served to a run that leaves out other effects.
fn postfx_key(rules: [u8; 32], strips: Strips) -> [u8; 32] {
    if !strips.any() {
        return rules;
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(&rules);
    hasher.update(b"postfx strips");
    hasher.update(&[
        u8::from(strips.vignette),
        u8::from(strips.gradient),
        u8::from(strips.dof),
        u8::from(strips.heat_haze),
    ]);
    *hasher.finalize().as_bytes()
}

/// Says that a program was given out with screen effects left out: a warning when it does not
/// translate without them.
fn stripped(container: &[u8], id: &'static str, strips: Strips, out: &Result<HostShader, String>) {
    let hash = blake3::hash(container).to_hex();
    let hash = &hash[..16];
    match out {
        Err(e) => tracing::warn!(
            hash,
            entry = id,
            ?strips,
            error = %e,
            "screen effects left out: the program does not translate without them"
        ),
        Ok(_) => tracing::debug!(hash, entry = id, ?strips, "screen effects left out of this program"),
    }
}

/// The cache entry's converter: the build, host wave mode, diagnostics mark,
/// rules and container in ([`KEYED`] bytes before the container), the encoded
/// translation out. `ran` tells a miss from a hit.
struct Translate<F> {
    /// The converter's name: the translation or its quad mask variant.
    id: &'static str,
    translate: F,
    ran: AtomicBool,
}

impl<F: Fn(&[u8]) -> Result<HostShader, String> + Send + Sync> Converter for Translate<F> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn version(&self) -> u32 {
        // Version 1 did not distinguish translations made for 32-lane hosts.
        2
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.ran.store(true, Ordering::Relaxed);
        let shader = (self.translate)(&input[KEYED..]).map_err(anyhow::Error::msg)?;
        let _zone = cmac_tracy::zone!("shader cache: encode");
        Ok(encode(&shader))
    }
}

/// The key's bytes before the container: the build, the host wave mode, the
/// diagnostics mark and the rules.
const KEYED: usize = 32 + 1 + 1 + 32;

/// `diagnostics`: whether this build's translation of the container is one a
/// build without the diagnostics feature does not make
/// (`cmac_shader::emit::differs_by_diagnostics`). Only those entries are
/// kept apart: every other translation is the same in both builds, which
/// share them. `rules`: the digest of the rules by hash that apply to the
/// container's program (`cmac_shader::emit::rules_for`).
// Eight parts, each its own thing (2026-12-07, for the code checker).
#[allow(clippy::too_many_arguments)]
fn cached(
    cache: &Cache,
    id: &'static str,
    build: &[u8; 32],
    wave32: bool,
    diagnostics: bool,
    rules: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<HostShader, String> {
    let input = [&build[..], &[u8::from(wave32)], &[u8::from(diagnostics)], &rules[..], container].concat();
    debug_assert_eq!(input.len(), KEYED + container.len());
    let converter = Translate {
        id,
        translate,
        ran: AtomicBool::new(false),
    };
    for _ in 0..2 {
        let path = cache
            .get_or_convert(&converter, &input)
            .map_err(|e| format!("{e:#}"))?;
        let read = {
            let _zone = cmac_tracy::zone!("shader cache: read");
            std::fs::read(&path).ok().and_then(|b| decode(&b))
        };
        if let Some(shader) = read {
            let (counter, what) = if converter.ran.load(Ordering::Relaxed) {
                (&MISSES, "translated and cached")
            } else {
                (&HITS, "from the cache")
            };
            counter.fetch_add(1, Ordering::Relaxed);
            tracing::trace!(path = %path.display(), "shader cache: {what}");
            return Ok(shader);
        }
        tracing::debug!(path = %path.display(), "shader cache: entry unreadable, translated again");
        let _ = std::fs::remove_file(&path);
    }
    MISSES.fetch_add(1, Ordering::Relaxed);
    (converter.translate)(container)
}

const MAGIC: &[u8; 4] = b"VSH1";
const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

fn root_code(r: RootType) -> u32 {
    match r {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => 6 + x,
    }
}

fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// Little-endian words and length-prefixed lists.
fn encode(s: &HostShader) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u32;
    word(&mut out, stage);
    word(&mut out, s.dxil.len() as u32);
    out.extend(&s.dxil);
    word(&mut out, s.user_data.len() as u32);
    for u in &s.user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut out, v);
        }
    }
    word(&mut out, s.samplers.len() as u32);
    for sampler in &s.samplers {
        for &v in sampler {
            word(&mut out, v);
        }
    }
    word(&mut out, s.static_samplers.len() as u32);
    for t in &s.static_samplers {
        let [u, v, w] = t.address;
        let words = [
            t.filter,
            u,
            v,
            w,
            t.mip_lod_bias.to_bits(),
            t.max_anisotropy,
            t.comparison,
            t.border,
            t.min_lod.to_bits(),
            t.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut out, v);
        }
    }
    for slots in [&s.root_cbvs, &s.root_srvs, &s.root_uavs] {
        word(&mut out, slots.len() as u32);
        out.extend(slots);
    }
    word(&mut out, s.root_indexed_views.len() as u32);
    for view in &s.root_indexed_views {
        for value in [
            u32::from(view.table_slot),
            u32::from(view.constant_slot),
            view.constant_dword,
            view.byte_offset,
            u32::from(view.shift),
        ] {
            word(&mut out, value);
        }
    }
    word(&mut out, s.half_views.len() as u32);
    for &(slot, dword) in &s.half_views {
        word(&mut out, u32::from(slot));
        word(&mut out, dword);
    }
    word(&mut out, s.half_accesses);
    for n in s.lds_meetings {
        word(&mut out, n);
    }
    word(&mut out, s.constant_reads.len() as u32);
    for &(slot, dword, end, computed) in &s.constant_reads {
        for value in [u32::from(slot), dword, end, computed] {
            word(&mut out, value);
        }
    }
    word(&mut out, s.slot_views.len() as u32);
    for &(slot, entry) in &s.slot_views {
        word(&mut out, u32::from(slot));
        word(&mut out, entry);
    }
    // cmac-key:added-begin
    // 2026-12-18. What a translation of vodka 0.7.7's translator says beyond these fields
    // (`crate::vodka077::More`): nothing for a translation of this tree's translator.
    crate::vodka077::encode_more(&s.dxil, &mut out);
    // 2026-12-17. The promoted bindings, behind everything else and only where there are any:
    // the entry of a translation without them is the bytes it was.
    if !s.promoted.is_empty() {
        out.extend(PROMOTED);
        word(&mut out, s.promoted.cbvs.len() as u32);
        for &(register, slot, entry) in &s.promoted.cbvs {
            word(&mut out, u32::from(register));
            word(&mut out, u32::from(slot));
            word(&mut out, entry);
        }
        // (2026-12-18: and the views bound as tables of one view, `PRM2`.)
        for views in [&s.promoted.table_srvs, &s.promoted.table_uavs] {
            word(&mut out, views.len() as u32);
            for &(register, slot, entry, shape) in views {
                word(&mut out, u32::from(register));
                word(&mut out, u32::from(slot));
                word(&mut out, entry);
                word(&mut out, u32::from(shape));
            }
        }
        // (2026-12-18: and, only where there are any, the buffer views bound as raw root
        // views, `PRS1`: an entry without them is the bytes it was.)
        if !s.promoted.srvs.is_empty() {
            out.extend(PROMOTED_SRVS);
            word(&mut out, s.promoted.srvs.len() as u32);
            for &(register, slot, entry, end) in &s.promoted.srvs {
                word(&mut out, u32::from(register));
                word(&mut out, u32::from(slot));
                word(&mut out, entry);
                word(&mut out, end);
            }
        }
    }
    // cmac-key:added-end
    out
}

// cmac-key:added-begin
/// What begins an entry's promoted bindings ([`encode`]).
const PROMOTED: &[u8; 4] = b"PRM2";
/// 2026-12-18. What begins the raw root views among them, where there are any.
const PROMOTED_SRVS: &[u8; 4] = b"PRS1";

/// The promoted bindings at the end of an entry, `rest` being what follows the fields every
/// entry has: none where nothing follows; `None` for anything else that is not a whole list
/// of them with at least one.
///
/// 2026-12-18. `raw_base`: the first register a raw root view of this entry's translation may
/// have ([`decode`]: this tree's translator numbers them from `t160`, vodka 0.7.7's, whose
/// entries hold `crate::vodka077::More`, from `t128`). Read against this tree's alone, every
/// entry of the other translator with such a view was no entry: unreadable, deleted and
/// translated again at each start (10,902 of 19,549 programs on the rig, some 2,200
/// thread-seconds a start).
fn decode_promoted(rest: &mut &[u8], raw_base: u8) -> Option<cmac_shader::emit::Promoted> {
    let mut promoted = cmac_shader::emit::Promoted::default();
    if rest.is_empty() {
        return Some(promoted);
    }
    let mut word = || {
        let (head, tail) = rest.split_at_checked(4)?;
        *rest = tail;
        Some(u32::from_le_bytes(head.try_into().ok()?))
    };
    if word()? != u32::from_le_bytes(*PROMOTED) {
        return None;
    }
    let n = word()? as usize;
    promoted.cbvs.reserve(n.min(128));
    for _ in 0..n {
        let register = u8::try_from(word()?).ok().filter(|&r| r >= cmac_shader::emit::PROMOTED_CBV_BASE)?;
        promoted.cbvs.push((register, u8::try_from(word()?).ok()?, word()?));
    }
    // (2026-12-18: the views bound as tables of one view.)
    for uav in [false, true] {
        let n = word()? as usize;
        let views = if uav { &mut promoted.table_uavs } else { &mut promoted.table_srvs };
        views.reserve(n.min(128));
        for _ in 0..n {
            views.push((u8::try_from(word()?).ok()?, u8::try_from(word()?).ok()?, word()?, u8::try_from(word()?).ok()?));
        }
    }
    // (2026-12-18: the raw root views, where anything follows: a whole list of at least one,
    // each in a register such a view has.)
    if let Some(tag) = word() {
        if tag != u32::from_le_bytes(*PROMOTED_SRVS) {
            return None;
        }
        let n = word()? as usize;
        if n == 0 || n > cmac_shader::emit::PROMOTED_SRVS_MOST {
            return None;
        }
        for _ in 0..n {
            let base = raw_base;
            let register = u8::try_from(word()?).ok().filter(|&r| r >= base && usize::from(r - base) < cmac_shader::emit::PROMOTED_SRVS_MOST)?;
            promoted.srvs.push((register, u8::try_from(word()?).ok()?, word()?, word()?));
        }
    }
    (!promoted.is_empty()).then_some(promoted)
}

#[cfg(test)]
#[test]
fn an_entry_without_promoted_bindings_is_the_bytes_it_was_and_one_with_them_reads_back() {
    let mut shader = HostShader {
        stage: HwStage::Cs,
        dxil: vec![0x44, 0x58, 0x42, 0x43, 7],
        user_data: vec![UserData { index: 3, slot: 1, root: RootType::Table, dword: 0 }],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: vec![2],
        root_srvs: vec![cmac_shader::emit::SLOT_TABLES],
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0, 0],
        constant_reads: vec![(1, 8, 16, 0)],
        slot_views: vec![(1, 0)],
        promoted: Default::default(),
    };
    let plain = encode(&shader);
    // The last field every entry has is its last bytes: nothing of the promoted bindings.
    assert!(plain.ends_with(&[1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]));
    assert!(!plain.windows(4).any(|w| w == PROMOTED));
    assert_eq!(decode(&plain).as_ref(), Some(&shader));
    shader.root_cbvs.push(128);
    shader.promoted.cbvs.push((128, 1, 1));
    let promoted = encode(&shader);
    assert_eq!(decode(&promoted).as_ref(), Some(&shader));
    // Cut short, or with a register no promoted view has, it is no entry.
    assert_eq!(decode(&promoted[..promoted.len() - 1]), None);
    let mut low = promoted.clone();
    let at = low.len() - 20;
    low[at] = 5;
    assert_eq!(decode(&low), None);
    let mut none = plain.clone();
    none.extend(PROMOTED);
    none.extend([0u8; 12]);
    assert_eq!(decode(&none), None);
    // (2026-12-18: the views bound as tables of one view read back too.)
    shader.promoted.table_srvs.push((0, 0, 86, 2));
    shader.promoted.table_srvs.push((1, 1, 3, cmac_shader::emit::PROMOTED_SHAPE_RAW));
    shader.promoted.table_uavs.push((0, 1, 23, 2));
    let tables = encode(&shader);
    assert_eq!(decode(&tables).as_ref(), Some(&shader));
    assert_eq!(decode(&tables[..tables.len() - 4]), None);
    // (2026-12-18: and the raw root views, behind the bytes an entry without them has.)
    shader.root_srvs.push(cmac_shader::emit::PROMOTED_SRV_BASE + 1);
    shader.promoted.srvs.push((cmac_shader::emit::PROMOTED_SRV_BASE + 1, 1, 9, 24));
    let raw = encode(&shader);
    assert!(raw.windows(4).any(|w| w == PROMOTED_SRVS) && !tables.windows(4).any(|w| w == PROMOTED_SRVS));
    assert_eq!(decode(&raw).as_ref(), Some(&shader));
    assert_eq!(decode(&raw[..raw.len() - 4]), None);
    let mut low = raw.clone();
    let at = low.len() - 16;
    low[at] = 5;
    assert_eq!(decode(&low), None);
    // Alone, with no other promoted binding, they read back too.
    shader.promoted.cbvs.clear();
    shader.promoted.table_srvs.clear();
    shader.promoted.table_uavs.clear();
    assert_eq!(decode(&encode(&shader)).as_ref(), Some(&shader));
}

/// 2026-12-18. An entry of vodka 0.7.7's translator reads back with its raw root views where
/// that translator numbers them, below this tree's first: it was no entry before, and so was
/// translated again at every start. An entry of this tree's translator with such a register
/// is still none, and so is the other's with one past the registers such views have.
#[cfg(test)]
#[test]
fn an_entry_of_the_other_translator_reads_back_with_its_raw_root_views() {
    let theirs = crate::vodka077::PROMOTED_SRV_BASE;
    assert!(theirs < cmac_shader::emit::PROMOTED_SRV_BASE);
    let most = cmac_shader::emit::PROMOTED_SRVS_MOST as u8;
    // (Each with host code of its own: what the other translator says beyond the record is
    // kept by the host code, for the whole test run.)
    let shader = |mark: u8, register: u8| {
        let mut promoted = cmac_shader::emit::Promoted::default();
        promoted.srvs.push((register, 1, 9, 24));
        HostShader {
            stage: HwStage::Ps,
            dxil: vec![0x44, 0x58, 0x42, 0x43, 0x77, mark],
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: vec![register],
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0, 0],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            promoted,
        }
    };
    // The entry as the cache holds it for the other translator: what that translator says
    // beyond the record (`crate::vodka077::encode_more`: its mark, its flags, the bundle's
    // slot, the shift base, no sampler table) in front of the promoted bindings.
    let entry_of = |s: &HostShader| {
        let plain = encode(s);
        let at = plain.windows(4).position(|w| w == PROMOTED).expect("promoted bindings");
        let mut entry = plain[..at].to_vec();
        entry.extend(crate::vodka077::MARK);
        entry.extend([0u8; 16]);
        entry.extend(&plain[at..]);
        entry
    };
    let ours = shader(1, theirs + 1);
    assert_eq!(decode(&encode(&ours)), None, "no raw root view of this tree's translator is below its first register");
    let made = shader(2, theirs + 1);
    let entry = entry_of(&made);
    assert_eq!(decode(&entry).as_ref(), Some(&made));
    // And once more: the entry read at the next start.
    assert_eq!(decode(&entry).as_ref(), Some(&made));
    let last = shader(3, theirs + most - 1);
    assert_eq!(decode(&entry_of(&last)).as_ref(), Some(&last));
    let past = shader(4, theirs + most);
    assert_eq!(decode(&entry_of(&past)), None);
    // This tree's own are read as they were.
    let own = shader(5, cmac_shader::emit::PROMOTED_SRV_BASE + 1);
    assert_eq!(decode(&encode(&own)).as_ref(), Some(&own));
    assert_eq!(decode(&entry_of(&shader(6, cmac_shader::emit::PROMOTED_SRV_BASE + 1))), None, "the other translator has no view there");
}
// cmac-key:added-end

fn decode(bytes: &[u8]) -> Option<HostShader> {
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
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let stage = *STAGES.get(r.word()? as usize)?;
    let dxil = r.list()?;
    let n = r.word()? as usize;
    let mut user_data = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        user_data.push(UserData {
            index: r.word()?,
            slot: u8::try_from(r.word()?).ok()?,
            root: root_type(r.word()?),
            dword: r.word()?,
        });
    }
    let n = r.word()? as usize;
    let mut samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.word()? as usize;
    let mut static_samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let n = r.word()? as usize;
    let mut root_indexed_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        root_indexed_views.push(RootIndexedView {
            table_slot: u8::try_from(r.word()?).ok()?,
            constant_slot: u8::try_from(r.word()?).ok()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: u8::try_from(r.word()?).ok().filter(|&s| s < 32)?,
        });
    }
    let n = r.word()? as usize;
    let mut half_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        half_views.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    let half_accesses = r.word()?;
    let lds_meetings = [r.word()?, r.word()?];
    let n = r.word()? as usize;
    let mut constant_reads = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        constant_reads.push((u8::try_from(r.word()?).ok()?, r.word()?, r.word()?, r.word()?));
    }
    let n = r.word()? as usize;
    let mut slot_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        slot_views.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    // cmac-key:added-begin
    // (2026-12-18: kept by the host code for the layer, `crate::vodka077::more_of`.)
    let before = r.0.len();
    if !crate::vodka077::decode_more(&dxil, &mut r.0) {
        return None;
    }
    // 2026-12-18. An entry that held it is of vodka's translator, whose raw root views are
    // numbered from its own first register (`t128`), not from this tree's (`t160`).
    let raw_base = if r.0.len() != before {
        crate::vodka077::PROMOTED_SRV_BASE
    } else {
        cmac_shader::emit::PROMOTED_SRV_BASE
    };
    let promoted = decode_promoted(&mut r.0, raw_base)?;
    // cmac-key:added-end
    r.0.is_empty().then_some(HostShader {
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
        // cmac-key:added-begin
        promoted,
        // cmac-key:added-end
    })
}

#[cfg(test)]
#[path = "../../cmac-shader/tests/page_boundaries/dispatch.rs"]
mod page_boundary;

#[cfg(test)]
#[test]
#[ignore = "requires D3D12 with shader model 6.6"]
fn page_boundary_shader_cache_replays_dispatch() {
    use cmac_shader::emit::{self, host::Host};

    let host = Host::new().expect("D3D12 host");
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cmac-shader-boundary-{}-{unique}", std::process::id()));
    let cache = Cache::open(&dir).expect("create empty shader cache");
    let lookup = |cache: &Cache, container: &[u8], translate: fn(&[u8]) -> Result<HostShader, String>| {
        let build = build();
        cached(
            cache,
            "shader.dxil",
            build,
            emit::host_uses_wave32(),
            emit::differs_by_diagnostics(container),
            &emit::rules_for(container),
            container,
            translate,
        )
        .expect("load shader translation")
    };

    let before = counts();
    page_boundary::resident_boundary_load(&host, |container| {
        lookup(&cache, container, |bytes| emit::translate(bytes).map_err(|e| e.to_string()))
    });
    assert_eq!(counts(), (before.0, before.1 + 1), "cold dispatch must translate");

    let cache = Cache::open(&dir).expect("reopen populated shader cache");
    page_boundary::resident_boundary_load(&host, |container| {
        lookup(&cache, container, |_| panic!("disk cache did not serve the translation"))
    });
    assert_eq!(counts(), (before.0 + 1, before.1 + 1), "warm dispatch must load from disk");
    std::fs::remove_dir_all(dir).expect("remove test shader cache");
}

#[cfg(test)]
#[test]
fn scoped_rules_invalidation_preserves_unaffected_cache_entries() {
    use std::sync::atomic::AtomicUsize;

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cmac-shader-scoped-{}-{unique}", std::process::id()));
    let cache = Cache::open(&dir).expect("open scoped cache");

    let stub = |tag: u8| -> HostShader {
        HostShader {
            stage: HwStage::Cs,
            dxil: vec![0x44, 0x58, 0x42, 0x43, tag],
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0, 0],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
            // cmac-key:added-begin
            promoted: Default::default(),
            // cmac-key:added-end
        }
    };

    let build_digest = [0xAAu8; 32];
    let containers: [&[u8]; 4] = [
        b"bucket-rayquery",
        b"bucket-alike",
        b"bucket-own-bits",
        b"bucket-plain",
    ];
    let base_rules: [[u8; 32]; 4] = [[1u8; 32], [2u8; 32], [3u8; 32], [0u8; 32]];

    let run_pass = |rules: &[[u8; 32]; 4]| -> usize {
        let misses = AtomicUsize::new(0);
        for (i, &c) in containers.iter().enumerate() {
            let tag = i as u8;
            let got = cached(&cache, "shader.dxil", &build_digest, true, false, &rules[i], c, |_| {
                misses.fetch_add(1, Ordering::Relaxed);
                Ok(stub(tag))
            })
            .expect("cached lookup");
            assert_eq!(got.dxil, vec![0x44, 0x58, 0x42, 0x43, tag]);
        }
        misses.load(Ordering::Relaxed)
    };

    // Cold pass: all 4 entries miss.
    assert_eq!(run_pass(&base_rules), 4);
    // Warm pass: all 4 hit on disk.
    assert_eq!(run_pass(&base_rules), 0);

    // Independent change in each scoped bucket invalidates only that 1 entry; 3 remain warm.
    for bucket in 0..3 {
        let mut mutated = base_rules;
        mutated[bucket][0] ^= 0xFF;
        assert_eq!(run_pass(&mutated), 1, "bucket {bucket} flip must miss exactly 1 entry");
        // Immediate replay with the mutated rules is 100% warm again.
        assert_eq!(run_pass(&mutated), 0);
    }

    // Aux-only edit leaves both `build_digest` and `rules` unchanged: 0 misses.
    assert_eq!(run_pass(&base_rules), 0);
    std::fs::remove_dir_all(dir).expect("remove test scoped cache");
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 and c8f4ca2: the screen effects' key
/// and strips (2026-12-10).
#[cfg(test)]
mod postfx_tests {
    use super::*;

    #[test]
    fn only_a_stripped_program_gets_a_key_of_its_own() {
        let none = Strips::default();
        // Nothing left out: the key part is the rules' own, as before the strips existed.
        assert_eq!(postfx_key([7; 32], none), [7; 32]);
        assert_eq!(postfx_key([0; 32], none), [0; 32]);
        let keys = [
            postfx_key([7; 32], Strips { vignette: true, ..none }),
            postfx_key([7; 32], Strips { gradient: true, ..none }),
            postfx_key([7; 32], Strips { dof: true, ..none }),
            postfx_key([7; 32], Strips { heat_haze: true, ..none }),
            postfx_key([7; 32], Strips { vignette: true, gradient: true, ..none }),
            postfx_key([7; 32], Strips { vignette: true, gradient: true, dof: true, heat_haze: true }),
        ];
        for (n, key) in keys.iter().enumerate() {
            assert_ne!(*key, [7; 32]);
            assert!(keys[n + 1..].iter().all(|other| other != key));
        }
        // And of the rules too.
        assert_ne!(postfx_key([8; 32], Strips { vignette: true, ..none }), keys[0]);
    }

    #[test]
    fn each_effect_left_out_is_its_own_strip() {
        let none = Strips::default();
        // Every effect kept, as by default: nothing is left out.
        assert_eq!(strips_of(true, true, true), none);
        assert!(!strips_of(true, true, true).any());
        assert_eq!(strips_of(false, true, true), Strips { dof: true, ..none });
        assert_eq!(strips_of(true, false, true), Strips { gradient: true, ..none });
        assert_eq!(strips_of(true, true, false), Strips { heat_haze: true, ..none });
        // The composite's vignette is never asked here (our row is the live one).
        assert_eq!(strips_of(false, false, false), Strips { vignette: false, gradient: true, dof: true, heat_haze: true });
    }
}
