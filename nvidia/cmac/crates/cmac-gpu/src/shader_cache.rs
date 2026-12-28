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
            // (2026-12-10).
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
        // cmac-key:sibling-begin
        // 2026-12-22. An AMD card's second try with 32-lane forms (`CMAC_WAVE32_RETRY`): its code
        // and that it is armed, only where it is (an AMD card of 64-lane waves, the switch not
        // off), so an NVIDIA card's keys stay as they were.
        if let Some(retry) = cmac_shader::emit::wave32_retry_key() {
            hash.update(b"wave32_retry:");
            hash.update(&retry);
        }
        // 2026-12-23. And the translator's code that only an AMD host runs, on such a host.
        if let Some(amd) = cmac_shader::emit::amd_code_key() {
            hash.update(b"amd host code:");
            hash.update(amd);
        }
        // cmac-key:new-work-begin vote-fold
        // 2026-12-23. An AMD card's wave-vote fold (`CMAC_VOTE_FOLD`) while it is armed: its code,
        // `alike`'s and the programs it takes; nothing where it is not (every NVIDIA card).
        if let Some(fold) = cmac_shader::emit::vote_fold_key() {
            hash.update(b"vote fold:");
            hash.update(&fold);
        }
        // cmac-key:new-work-end
        // cmac-key:new-work-begin lds-trim
        // 2026-12-23 (the learning plan §2.1). On a card that is not AMD's: the code and the bit
        // of the all-program part (C2) while a tester turned it on; nothing while it is off.
        if let Some(nv) = cmac_shader::emit::nv_new_work_key() {
            hash.update(b"nv new work:");
            hash.update(&nv);
        }
        // cmac-key:new-work-end
        // cmac-key:sibling-end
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
    // cmac-key:sibling-begin
    say_mesh_lanes();
    // cmac-key:sibling-end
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

// cmac-key:sibling-begin
/// 2026-12-26. `CMAC_MESH_LANES` (`larp_shader::emit::mesh_lanes_so_far`): what the rewrite came
/// to for the listed mesh programs translated in this run so far (a program found in the cache is
/// not translated, so not counted), said at the first and at every doubling of them.
fn say_mesh_lanes() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static SAID: AtomicU64 = AtomicU64::new(0);
    let (rewritten, refused) = larp_shader::emit::mesh_lanes_so_far();
    let seen = rewritten + refused.iter().map(|r| r.1).sum::<u64>();
    if seen.is_power_of_two() && SAID.swap(seen, Relaxed) != seen {
        tracing::info!(
            rewritten,
            refused = ?refused,
            "mesh lanes: listed mesh programs translated in this run so far (CMAC_MESH_LANES)"
        );
    }
}
// cmac-key:sibling-end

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
    // cmac-key:sibling-begin
    // 2026-12-25. Programs with another form of their own ([`crate::vodka077::own_waves`]): an
    // entry of another name, so no other program's is made again.
    let id = match (id, crate::vodka077::own_waves(container)) {
        ("vodka077.dxil", true) => "vodka077-own-waves.dxil",
        ("vodka077-unpromoted.dxil", true) => "vodka077-own-waves-unpromoted.dxil",
        (id, _) => id,
    };
    // cmac-key:sibling-end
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
    // 2026-12-22. A promoted form that reads one of its root constant views where no root view
    // is bounded gives way to the program's unpromoted form (`CMAC_PROMOTED_CBV_BOUNDS`).
    if !unpromoted && promoted_cbv_bounds() {
        return bounded(container, quad_masked, out);
    }
    out
}

/// 2026-12-22. `CMAC_PROMOTED_CBV_BOUNDS` (on unless `0`, `off`, `false` or `no`): a program
/// vodka 0.7.7's translator gave a promoted root constant view that its code reads at an
/// offset it computes, or at a fixed offset past the 64 KiB such a view spans, runs its
/// unpromoted form ([`bounded`]). A root view has no size and the card checks none: such a
/// read went on into the bytes behind the view, the constants of the frame's other draws,
/// which change every frame, and whole objects took wrong colours, more of them the longer the
/// play (vodka's issue 4356). Unpromoted, the read goes through the table's own view, which
/// the card ends where the title's ends. `0` keeps every program promoted, to compare.
///
/// No entry of the cache changes by it, only which of a program's two entries is used, so it is
/// no part of a translation's key; it is part of what names a warm pass's pipelines, as every
/// `CMAC_` switch is (`pipeline::manifest`).
///
/// From tequila (recompdev/tequila, GPL-3.0) a777eb6d4, which picks the form in its layer's
/// `pipeline.rs`, at each of four places. Here it is picked where every translation is given
/// out, so play, preparation, the warm passes, the quad mask variant and the code read back
/// after it was let go (`pipeline::Shader::dxil_bytes`) all get the same form.
pub(crate) const PROMOTED_CBV_BOUNDS_ENV: &str = "CMAC_PROMOTED_CBV_BOUNDS";

/// Whether the bounds guard is on ([`PROMOTED_CBV_BOUNDS_ENV`]): read once.
pub(crate) fn promoted_cbv_bounds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = promoted_cbv_bounds_asked(std::env::var(PROMOTED_CBV_BOUNDS_ENV).ok().as_deref());
        if !on {
            tracing::info!(
                "promoted constant views: the bounds guard is off ({PROMOTED_CBV_BOUNDS_ENV}=0), a program that \
                 reads one where no root view is bounded stays promoted"
            );
        }
        on
    })
}

/// Whether a `CMAC_PROMOTED_CBV_BOUNDS` value leaves the guard on: none, and every one but `0`,
/// `off`, `false` and `no` (in any case, the spaces and quotes around it left out).
fn promoted_cbv_bounds_asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim().trim_matches('"').trim().to_ascii_lowercase();
        matches!(v.as_str(), "0" | "off" | "false" | "no")
    })
}

/// The programs (a quad mask variant counts on its own) that run their unpromoted form for
/// the bounds guard in this run so far.
static UNBOUNDED_CBV_PROGRAMS: AtomicU64 = AtomicU64::new(0);

/// [`UNBOUNDED_CBV_PROGRAMS`], for the play log (`draw::promoted`).
pub(crate) fn unbounded_cbv_programs() -> u64 {
    UNBOUNDED_CBV_PROGRAMS.load(Ordering::Relaxed)
}

/// The first promoted root constant view of the translation `host` that its code reads where
/// no root view is bounded: its register, its table's root parameter, its entry there, the end
/// of its bytes read at offsets fixed in the code, and the number of its reads at offsets the
/// code computes. The test is vodka's translator's crate's own, kept beside the window it
/// declares for such a view (`larp_shader`'s `emit/shader.rs`, `ROOT_CBV_BYTES`); both lists
/// are the ones that translator made (`crate::vodka077`'s `ours`).
fn unbounded_cbv(host: &HostShader) -> Option<(u8, u8, u32, u32, u32)> {
    larp_shader::emit::HostShader::unbounded_cbv_of(&host.promoted.cbvs, &host.constant_reads)
        .map(|view| (view.b_reg, view.slot, view.entry, view.end, view.computed))
}

/// What the bounds guard decided for each program in this run, by the BLAKE3 of its container
/// and whether for its quad mask variant: whether it runs its unpromoted form. The first
/// answer stands for the run ([`bounds_decided`]).
static BOUNDS_DECIDED: std::sync::Mutex<Option<std::collections::HashMap<([u8; 32], bool), bool>>> =
    std::sync::Mutex::new(None);

/// Whether the program `key` runs its unpromoted form, and whether this call decided it: what
/// was decided for it before in this run, else `translates` (whether its unpromoted form
/// translates), which is kept. A pipeline's layout is made from the translation given out
/// first and its code may be read back much later: the two are never of different forms, also
/// where the unpromoted form could be had at one of the two times only.
fn bounds_decided(key: ([u8; 32], bool), translates: bool) -> (bool, bool) {
    use std::collections::hash_map::Entry;
    let mut decided = BOUNDS_DECIDED.lock().unwrap_or_else(|e| e.into_inner());
    match decided.get_or_insert_with(std::collections::HashMap::new).entry(key) {
        Entry::Occupied(runs) => (*runs.get(), false),
        Entry::Vacant(place) => {
            place.insert(translates);
            (translates, true)
        }
    }
}

/// The BLAKE3 of the host code of every unpromoted form the bounds guard gave out in this run.
static BOUNDS_UNPROMOTED: std::sync::Mutex<Option<std::collections::HashSet<[u8; 32]>>> = std::sync::Mutex::new(None);

fn note_unpromoted(dxil: &[u8]) {
    let hash = *blake3::hash(dxil).as_bytes();
    BOUNDS_UNPROMOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(std::collections::HashSet::new)
        .insert(hash);
}

/// 2026-12-22. Whether the host code `dxil` is an unpromoted form the bounds guard gave out in
/// place of its program's promoted one ([`bounded`]). A mesh stage linked anew to its pixel
/// stage (`pipeline::host`'s `linked::vodka_pair`) is linked in the form its pipeline is laid
/// out for: such a stage linked promoted has other bindings, and its pipeline was refused.
pub(crate) fn runs_unpromoted(dxil: &[u8]) -> bool {
    if dxil.is_empty() {
        return false;
    }
    // (No hash of the code where the guard gave out nothing.)
    let any = BOUNDS_UNPROMOTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|given| !given.is_empty());
    if !any {
        return false;
    }
    let hash = *blake3::hash(dxil).as_bytes();
    BOUNDS_UNPROMOTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|given| given.contains(&hash))
}

/// 2026-12-22. What the bounds guard ([`PROMOTED_CBV_BOUNDS_ENV`]) gives out for a program
/// whose promoted form (its quad mask variant's with `quad_masked`) is `promoted`: the
/// unpromoted form, from its own entry of the cache, where the promoted one reads a root
/// constant view where no root view is bounded ([`unbounded_cbv`]); else `promoted` as it is.
/// A program whose unpromoted form does not translate stays promoted, which is said (tequila
/// does the same). The answer stands for the run ([`bounds_decided`]): once the unpromoted form
/// was given out, an error is given where it cannot be had again, never the promoted form.
fn bounded(container: &[u8], quad_masked: bool, promoted: Result<HostShader, String>) -> Result<HostShader, String> {
    let view = match &promoted {
        Ok(host) => unbounded_cbv(host),
        Err(_) => None,
    };
    let Some((b_reg, table, entry, end, computed)) = view else {
        return promoted;
    };
    let program = blake3::hash(container);
    // (Outside the lock: a translation takes a while, and two threads that make the same one
    // make the same thing.)
    let lean = vodka_translation(container, quad_masked, true);
    let (runs, first) = bounds_decided((*program.as_bytes(), quad_masked), lean.is_ok());
    let hash = program.to_hex();
    let hash = &hash[..16];
    if !runs {
        if first && let Err(error) = &lean {
            tracing::warn!(
                hash,
                quad = quad_masked,
                %error,
                "promoted constant views: a program reads one where no root view is bounded and its unpromoted \
                 form does not translate, it stays promoted"
            );
        }
        return promoted;
    }
    let lean = lean?;
    note_unpromoted(&lean.dxil);
    if first {
        // (Said at the first and at every doubling of them, as the mesh folds are.)
        let programs = UNBOUNDED_CBV_PROGRAMS.fetch_add(1, Ordering::Relaxed) + 1;
        if programs.is_power_of_two() {
            tracing::info!(
                programs,
                "promoted constant views: programs that read one at an offset their code computes, or past \
                 64 KiB, run their unpromoted form ({PROMOTED_CBV_BOUNDS_ENV}=0 keeps them promoted)"
            );
        }
        tracing::debug!(
            hash,
            quad = quad_masked,
            b_reg,
            table,
            entry,
            end,
            computed,
            "promoted constant views: a root constant view is read where no root view is bounded, the \
             program's unpromoted form is used"
        );
    }
    Ok(lean)
}

// 2026-12-22. The guard's test on this tree's record. From tequila (recompdev/tequila, GPL-3.0)
// a777eb6d4, the tests of its `pipeline.rs` (`unbounded_cbv_tests`).
#[cfg(test)]
fn promoted_reading(constant_reads: Vec<(u8, u32, u32, u32)>) -> HostShader {
    HostShader {
        stage: HwStage::Ps,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: vec![128, 129],
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0, 0],
        constant_reads,
        slot_views: Vec::new(),
        // Entries 0 and 2 of the table in root parameter 1: dwords 0 and 16.
        promoted: cmac_shader::emit::Promoted { cbvs: vec![(128, 1, 0), (129, 1, 2)], ..Default::default() },
    }
}

/// A promoted root constant view read at a computed offset (a material's constant array
/// indexed per layer) reads past the host's copy of the view with nothing to stop it, and so
/// does one read at a fixed offset past the 64 KiB a constant view spans.
#[cfg(test)]
#[test]
fn a_root_constant_view_read_at_a_computed_offset_runs_unpromoted() {
    let computed = promoted_reading(vec![(1, 0, 64, 0), (1, 16, 32, 3)]);
    assert_eq!(unbounded_cbv(&computed), Some((129, 1, 2, 32, 3)));
    let far = promoted_reading(vec![(1, 0, 0x1_0010, 0)]);
    assert_eq!(unbounded_cbv(&far), Some((128, 1, 0, 0x1_0010, 0)));
}

/// Fixed offsets inside the root view's window, and computed reads of views left in their
/// table, keep the promotion; so does a program with nothing promoted.
#[cfg(test)]
#[test]
fn fixed_reads_keep_their_root_constant_views() {
    let fixed = promoted_reading(vec![(1, 0, 256, 0), (1, 16, 0x1_0000, 0), (1, 8, 16, 4), (2, 16, 16, 4)]);
    assert_eq!(unbounded_cbv(&fixed), None);
    assert_eq!(unbounded_cbv(&promoted_reading(Vec::new())), None);
    let mut lean = promoted_reading(vec![(1, 0, 64, 7), (1, 16, 0x2_0000, 3)]);
    lean.promoted = Default::default();
    assert_eq!(unbounded_cbv(&lean), None, "the unpromoted form has no root view to bound");
}

#[cfg(test)]
#[test]
fn the_bounds_guard_is_on_unless_switched_off() {
    for on in [None, Some("1"), Some("on"), Some(""), Some("yes")] {
        assert!(promoted_cbv_bounds_asked(on), "{on:?}");
    }
    for off in ["0", "off", " OFF ", "\"0\"", "FALSE", "no"] {
        assert!(!promoted_cbv_bounds_asked(Some(off)), "{off}");
    }
}

/// The first answer for a program stands for the run, whatever a later try comes to, and each
/// of its two variants has its own; the code given out for the guard is known again by its
/// bytes, and no other is.
#[cfg(test)]
#[test]
fn the_guards_answer_for_a_program_stands_and_its_code_is_known_again() {
    let program = *blake3::hash(b"the_guards_answer_for_a_program_stands").as_bytes();
    assert_eq!(bounds_decided((program, false), true), (true, true));
    assert_eq!(bounds_decided((program, false), false), (true, false), "the unpromoted form stays");
    assert_eq!(bounds_decided((program, true), false), (false, true), "the quad mask variant on its own");
    assert_eq!(bounds_decided((program, true), true), (false, false), "the promoted form stays");
    let code = b"the_guards_answer_for_a_program_stands: its unpromoted code";
    assert!(!runs_unpromoted(code));
    assert!(!runs_unpromoted(&[]));
    note_unpromoted(code);
    assert!(runs_unpromoted(code));
    assert!(!runs_unpromoted(b"the_guards_answer_for_a_program_stands: its promoted code"));
    assert!(!runs_unpromoted(&[]));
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

// cmac-key:sibling-begin
/// 2026-12-22. The names of the Beer RR siblings' entries: this tree's translator's and vodka
/// 0.7.7's, each in the promoted form and without promoted bindings. No stock entry has one.
const RR_RAW_IDS: [[&str; 2]; 2] = [
    ["shader-rr-raw.dxil", "shader-rr-raw-unpromoted.dxil"],
    ["vodka077-rr-raw.dxil", "vodka077-rr-raw-unpromoted.dxil"],
];

/// 2026-12-22. Fits the four programs `cmac_shader::emit::FULL_RES` (the reflections' temporal
/// resolves and spatial filters) to reflections traced at the screen's resolution, for what puts
/// them there: Beer RR and ultra global illumination. Without it such reflections show dark lines
/// every 8 pixels under this tree's own translator; vodka 0.7.7's has the four fitted always.
///
/// To be called once at the start, before the preparation and before the warm manifest is read.
/// Not called, everything is as it was. Called, the four have cache entries of their own beside
/// the ones they had, and nothing else changes; they suit half resolution too.
pub fn ask_full_res_reflections() {
    cmac_shader::emit::set_full_res_reflections(true);
    tracing::info!("reflections at the screen's resolution: the four programs that filter them are fitted to it");
}

/// 2026-12-22. The Beer RR sibling of one of the five programs `cmac_shader::emit::RR_RAW`, from
/// the cache when there is one: a second translation of the title's own program, with the
/// instructions changed that LARP More Better changes for it (larp-more-better v0.8.1, 82a3657,
/// GPL-3.0-or-later, `larp-gpu/src/shader_cache.rs` `host_shader_rr_raw`; Beer RR by Beer, as
/// credited by larp-more-better). `raw.keep`, the ray budget of each layer, is the cull
/// program's alone and part of its entry's key.
///
/// Made by the translator that makes the program's stock translation ([`host_shader`]) and in
/// the form it is given out in, so that the two have the same bindings. A program with a
/// replacement is no exception: its stock translation is the one the replacement takes its
/// interface from. The replacement itself is not used here; the sibling is the title's program.
///
/// `Err`: there is no sibling, and the stock program is to be used; the reason is logged. An
/// instruction to change that is not where it was read is such a reason ("missing raw reflection
/// instruction"), so a sibling is never the stock code under another name.
///
/// Called only for Beer RR: with it off no sibling is made and the cache holds what it held.
#[allow(dead_code)]
pub(crate) fn host_shader_rr_raw(container: &[u8], raw: cmac_shader::emit::RrRaw) -> Result<HostShader, String> {
    let program = blake3::hash(container);
    let made = match program.as_bytes().first_chunk::<8>().map(|b| u64::from_be_bytes(*b)) {
        Some(hash) if cmac_shader::emit::rr_raw_for(hash) => rr_raw_sibling(container, raw),
        _ => Err("not one of the programs with a sibling".to_owned()),
    };
    if let Err(error) = &made {
        let hash = program.to_hex();
        tracing::warn!(
            hash = &hash[..16],
            keep = format_args!("{:03x}", raw.keep),
            error = %error,
            "Beer RR: no sibling of this program, its stock translation is used"
        );
    }
    made
}

fn rr_raw_sibling(container: &[u8], raw: cmac_shader::emit::RrRaw) -> Result<HostShader, String> {
    let vodka = vodka_translates(container);
    let unpromoted = if vodka {
        // (The bounds guard decides by the promoted translation, [`bounded`].)
        crate::vodka077::keeps_unpromoted(container) || runs_unpromoted(&host_shader(container)?.dxil)
    } else {
        keeps_unpromoted(container) && trial_translation(container).is_none()
    };
    let strips = if vodka { vodka_strips(container) } else { postfx_strips(container) };
    let translate = move |c: &[u8]| {
        if vodka {
            return crate::vodka077::translate_rr_raw(c, raw, unpromoted, strips);
        }
        let translate = || cmac_shader::emit::translate_rr_raw(c, raw).map_err(|e| e.to_string());
        cmac_shader::emit::with_postfx_strips(strips, || {
            if unpromoted { cmac_shader::emit::with_promotion(false, translate) } else { translate() }
        })
    };
    let Some(cache) = CACHE.get() else {
        return translate(container);
    };
    let (rules, diagnostics) = if vodka {
        (crate::vodka077::rules_for_rr_raw(container, raw), crate::vodka077::differs_by_diagnostics(container))
    } else {
        (cmac_shader::emit::rules_for_rr_raw(container, raw), cmac_shader::emit::differs_by_diagnostics(container))
    };
    cached(
        cache,
        RR_RAW_IDS[usize::from(vodka)][usize::from(unpromoted)],
        build(),
        cmac_shader::emit::host_uses_wave32(),
        diagnostics,
        &postfx_key(rules, strips),
        container,
        translate,
    )
}

/// The translator's identity for a cache pack (`crate::cachepack`): what every cached
/// translation's name is bound to. (2026-12-22. Between the sibling lines, which no stock key
/// hashes whatever is switched on: this file is in the keys, and a line of code elsewhere in it
/// would have every player translate every shader again.)
pub(crate) fn translator_identity() -> [u8; 32] {
    *build()
}

#[cfg(test)]
#[path = "shader_cache/rr_raw_tests.rs"]
mod rr_raw_tests;
// cmac-key:sibling-end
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
