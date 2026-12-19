//! Translated shaders kept on disk (decision 0003): under the configured
//! cache folder, keyed by the container's content, by the translator's
//! version ([`mudskipper_shader::TRANSLATOR_VERSION`]) and by its settings.
//! A rebuild that leaves the version keeps every translation: the store
//! grows by the shaders a change made translate, not by a whole new set
//! each build (16 GB of sets of earlier builds had piled up when the key
//! was the translator's source). Entries go through `mudskipper-pipeline`'s
//! content-addressed cache, which writes them atomically; an entry that
//! does not read back is translated again.
//!
//! Each entry also names the build of the translator that made it (the
//! BLAKE3 of its sources, `build.rs`). One of an earlier build is served
//! as it is, and counted; `mudskipper shaders` ([`precompile`]) translates it
//! again, keeps the new one and says how many came out different (then
//! the version should have been bumped). `MUD_SHADER_FRESH=1` does the
//! same in a run; `MUD_SHADER_KEY=source` keys by the translator's
//! source as before (a separate set for each build).
//!
//! The entry is our own encoding of [`HostShader`]: a field added to it
//! must be added to `encode` and `decode` too, and [`FORMAT`] bumped.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The encoding of entries ([`encode`]), part of the key.
const FORMAT: u32 = 2;

use mudskipper_pipeline::{Cache, Converter};
use mudskipper_shader::emit::{HostShader, StaticSampler, UserData};
use mudskipper_shader::resource::RootIndexedView;
use mudskipper_shader::{HwStage, RootType};

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
/// Hits on entries an earlier build of the translator made (served as they
/// are, or when refreshing translated again); of those translated again,
/// how many came out different.
static STALE: AtomicU64 = AtomicU64::new(0);
static REFRESHED: AtomicU64 = AtomicU64::new(0);
static CHANGED: AtomicU64 = AtomicU64::new(0);

/// The build of the translator (the BLAKE3 of its sources, `build.rs`).
const SOURCE: &str = env!("MUD_TRANSLATOR");

/// How cached translations are keyed (`MUD_SHADER_KEY`).
fn keyed_by_source() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_SHADER_KEY").is_ok_and(|v| v == "source"))
}

/// Whether a run translates entries of an earlier build again
/// (`MUD_SHADER_FRESH=1`; [`precompile`] always does).
fn refresh_in_runs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_SHADER_FRESH").is_some_and(|v| v == "1"))
}

/// Keeps translated shaders in `dir` from now on.
pub fn use_shader_cache(dir: PathBuf) {
    match Cache::open(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(e) => tracing::warn!(error = %e, "no shader cache"),
    }
}

/// Shaders found in the cache and translated since the start.
pub(crate) fn counts() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// Since the start: entries of an earlier build of the translator met,
/// those of them translated again, and those that came out different.
pub fn stale_counts() -> (u64, u64, u64) {
    (STALE.load(Ordering::Relaxed), REFRESHED.load(Ordering::Relaxed), CHANGED.load(Ordering::Relaxed))
}

/// What identifies a translation beside its container: the translator's
/// version (or with `MUD_SHADER_KEY=source` its sources), the form of
/// entries, the settings it runs with, and what it was told of the host.
/// Not our executable: a rebuild of anything else used to translate every
/// shader again.
fn build() -> [u8; 32] {
    build_for(mudskipper_shader::emit::mesh_split_default())
}

/// [`build`] for translations whose over-cap mesh programs are split
/// (`split`) or not (`MUD_MESH_SPLIT`): [`host_shader_split_at`], the
/// fallback where an unsplit pipeline is refused, keys its translations as
/// split whatever the run's choice.
fn build_for(split: bool) -> [u8; 32] {
    // The view heap's null slot differs by host GPU: a translation cached
    // without the clamp must not be served (`host_settings` below).
    crate::descriptor::host::probe_view_limit();
    static FIXED: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    let (before, after) = FIXED.get_or_init(|| {
        let limit = mudskipper_shader::emit::loop_limit();
        if limit != mudskipper_shader::emit::DEFAULT_LOOP_LIMIT {
            tracing::warn!(
                limit,
                "MUD_SHADER_LOOP_LIMIT: translated loops stop sooner"
            );
        }
        let mut bytes = if keyed_by_source() {
            SOURCE.as_bytes().to_vec()
        } else {
            format!("version {}", mudskipper_shader::TRANSLATOR_VERSION).into_bytes()
        };
        bytes.extend_from_slice(&FORMAT.to_le_bytes());
        bytes.extend_from_slice(&limit.to_le_bytes());
        // Which group barriers wait is part of the translation too.
        bytes.push(mudskipper_shader::emit::group_sync());
        // So are the switches that pick the form of a wave64 program:
        // without them here a run with `MUD_WAVE_WIDE=0` was
        // served the translations an earlier run of the same
        // executable had cached with the switch unset.
        for name in [
            "MUD_WAVE_WIDE",
            "MUD_WAVE_DEEP_SKIPS",
            "MUD_WAVE_OWN_BITS",
            "MUD_WAVE_LOCAL",
            "MUD_LDS_FLAGS",
            "MUD_F16_NEAREST",
            "MUD_F16_MODE",
            "MUD_CS_DERIVATIVES",
            "MUD_HELPER_OWN",
            "MUD_FIRSTLANE_OWN",
            "MUD_FIRST_HALF",
            "MUD_STRICT_JOINS",
            "MUD_MESH_OUTPUT_STRICT",
            "MUD_BVH_FENCES",
            "MUD_BVH_BOUNDS",
            "MUD_CUBE_ARRAYS",
            "MUD_F32_DENORM",
            "MUD_LDS_BOUNDS",
            "MUD_LDS_FIRST_INIT",
            "MUD_TRACK_GUARDS",
            "MUD_GROUP_FENCE",
        ] {
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(b'=');
            if let Some(value) = std::env::var_os(name) {
                bytes.extend_from_slice(value.as_encoded_bytes());
            }
            bytes.push(0);
        }
        // And which clean-up passes ran over the translated code.
        bytes.extend_from_slice(&mudskipper_shader::emit::shader_opt().to_le_bytes());
        // Renderer port 5 (`MUD_PORT_CBV`, on by default since 2026-12-10;
        // `=0` off): constant buffers read as raw bytes. In the key while on,
        // whether by default or set, so a run with `MUD_PORT_CBV=0` is never
        // served the port's translations, nor one with the port the others.
        if mudskipper_shader::emit::constants_raw() {
            bytes.extend_from_slice(b"MUD_PORT_CBV=1");
        }
        // How mesh programs are given to the host (`MUD_MESH_SPLIT`,
        // `MUD_MESH_REAL_COUNTS`): before, a run with `MUD_MESH_SPLIT=0` was
        // served the split forms cached without it. The split form's bytes
        // ([`mesh_split_key`]) go here, between the two halves, as each
        // translation is split or not ([`build_for`]).
        let before = std::mem::take(&mut bytes);
        // The programs' own counts only when on (`=0` is the translations
        // without them, as unset), with their form, which changes with the
        // translator while the version stays (the version keys the forms
        // without them): translations made with an earlier form are not
        // served.
        if mudskipper_shader::emit::mesh_real_counts_on() {
            bytes.extend_from_slice(b"MUD_MESH_REAL_COUNTS=1\0");
            bytes.extend_from_slice(&mudskipper_shader::emit::MESH_COUNTS_FORM.to_le_bytes());
        }
        // The maxima with every primitive past the program's count culled
        // (`MUD_MESH_CULL_PAST=1`, 2026-12-14), only when on: off keeps the
        // key of the translations made before it.
        if mudskipper_shader::emit::mesh_cull_past_on() {
            bytes.extend_from_slice(b"MUD_MESH_CULL_PAST=1\0");
        }
        // Comparing samplers given the comparison reduction (`MUD_CMP_SAMPLER_FIX=1`, 2026-12-19,
        // larp-more-better v0.6.3 via vodka-rdna bee70e6), only when on: off keeps the key.
        if mudskipper_shader::emit::cmp_sampler_fix() {
            bytes.extend_from_slice(b"MUD_CMP_SAMPLER_FIX=1\0");
        }
        // Two translation switches that are on unset, keyed only when
        // set, so the translations made before keep their key: without
        // them here a run with `=0` was served the translations made with
        // them on (`MUD_EARLY_DEPTH`, `MUD_SIZE_FROM_TABLE`). Likewise the
        // ray queries' committed-hit guard (`MUD_RQ_HIT_GUARD`, vodka 0.8.0,
        // 2026-12-19): only lifted translations have ray queries, and those
        // an earlier build made are translated again (`lifted_shader`).
        for name in ["MUD_EARLY_DEPTH", "MUD_SIZE_FROM_TABLE", "MUD_RQ_HIT_GUARD"] {
            if let Some(value) = std::env::var_os(name) {
                bytes.extend_from_slice(name.as_bytes());
                bytes.push(b'=');
                bytes.extend_from_slice(value.as_encoded_bytes());
                bytes.push(0);
            }
        }
        // Which plans of real counts are off (`MUD_MESH_COUNTS_SHARED`,
        // `MUD_MESH_COUNTS_AT_END`), only when one is.
        if let Some(plans) = mudskipper_shader::emit::mesh_counts_plans_key() {
            bytes.extend_from_slice(b"MUD_MESH_COUNTS_PLANS=");
            bytes.extend_from_slice(plans.as_bytes());
            bytes.push(0);
        }
        // A mesh program's shared memory in whole granules
        // (`MUD_MESH_LDS_WHOLE`), only when on: `=0` keeps the key of the
        // translations made before it. Without it here the build that
        // brought it was served those, keyed by the version alone, and the
        // pole it fixed stayed invisible (2026-12-03).
        if mudskipper_shader::emit::mesh_lds_whole() {
            bytes.extend_from_slice(b"MUD_MESH_LDS_WHOLE=1\0");
        }
        // Pages without a copy noted after the reads that follow
        // (`MUD_FAULT_NOTES_LATE`, on unset), keyed while on so the
        // translations made before it are not served.
        if mudskipper_shader::emit::fault_notes_late() {
            bytes.extend_from_slice(b"MUD_FAULT_NOTES_LATE=1\0");
        }
        // The node test's second half looked up again (`MUD_BVH_PAGE_REUSE=0`),
        // likewise only when set.
        if !mudskipper_shader::emit::bvh_page_reuse() {
            bytes.extend_from_slice(b"MUD_BVH_PAGE_REUSE=0");
        }
        // The walk left out for a measurement (`MUD_RT_WALK_OFF=1`),
        // likewise only when set.
        if mudskipper_shader::emit::rt_walk_off() {
            bytes.extend_from_slice(b"MUD_RT_WALK_OFF=1\0");
        }
        // The reflections' trace left out (`MUD_REFLECT_SSR_ONLY`, on): a
        // set of translations of its own while it is on.
        if mudskipper_shader::emit::reflect_ssr_only() {
            bytes.extend_from_slice(b"MUD_REFLECT_SSR_ONLY=1\0");
        }
        // The form of legacy products (`MUD_LEGACY_MUL`), likewise only
        // when set: a set of translations of its own per form.
        if let Some(form) = mudskipper_shader::emit::legacy_mul_key() {
            bytes.extend_from_slice(b"MUD_LEGACY_MUL=");
            bytes.extend_from_slice(form.as_bytes());
        }
        // Ranges in that form's clean-up (`MUD_LEGACY_RANGES`), only when
        // on: translations made with it off keep their key.
        if let Some(on) = mudskipper_shader::emit::legacy_ranges_key() {
            bytes.extend_from_slice(b"\0MUD_LEGACY_RANGES=");
            bytes.extend_from_slice(on.as_bytes());
        }
        // Their more proofs (`MUD_LEGACY_PROOFS`), only when on:
        // translations made with them off keep their key.
        if let Some(on) = mudskipper_shader::emit::legacy_proofs_key() {
            bytes.extend_from_slice(b"\0MUD_LEGACY_PROOFS=");
            bytes.extend_from_slice(on.as_bytes());
        }
        // The exact changes of docs/gpu-plan.md B4-B6 that are on
        // (`MUD_MESH_QUAD_OPS` ...), only when any is: with all off,
        // translations keep their key.
        let exact = mudskipper_shader::emit::exact_changes_key();
        if !exact.is_empty() {
            bytes.extend_from_slice(b"\0MUD_EXACT=");
            bytes.extend_from_slice(exact.as_bytes());
        }
        (before, bytes)
    });
    let mut hash = fixed_hasher(before, after, split);
    for value in mudskipper_shader::emit::host_settings() {
        hash.update(&value.to_le_bytes());
    }
    // Folding (`crate::fold` of the shader crate), only on a host of 32-lane waves where it is
    // reached: an AMD card's key stays as it was.
    if let Some(fold) = mudskipper_shader::emit::fold_key() {
        hash.update(fold.as_bytes());
    }
    // Heap indices read as one value for the wave (MUD_HEAP_FIRST_LANE), only
    // when on: the key of a card without it stays as it was.
    if let Some(first) = mudskipper_shader::emit::heap_first_lane_key() {
        hash.update(first.as_bytes());
    }
    // The programs whose heap indices are marked non-uniform
    // (`MUD_HEAP_NONUNIFORM`): in the key only when there are some.
    if let Some(list) = mudskipper_shader::emit::heap_nonuniform_key() {
        hash.update(b"MUD_HEAP_NONUNIFORM=");
        hash.update(list.as_bytes());
    }
    // The replacement shaders of host ray tracing (`crate::rt::replace`),
    // only while a set is in use (`MUD_RT_HOST=1` on an AMD card with DXR
    // 1.1): with it off every key stays as it was.
    #[cfg(windows)]
    if let Some(set) = crate::rt::replace::key() {
        hash.update(b"MUD_RT_HOST=1\0");
        hash.update(&set);
    }
    *hash.finalize().as_bytes()
}

/// What the form of over-cap mesh programs adds to the key ([`build_for`]):
/// nothing split, so the split translations keep the key they had with
/// `MUD_MESH_SPLIT` unset (any card's before 2026-12-14, and any other maker's
/// since); `MUD_MESH_SPLIT=0` unsplit, the key the switch at `0` gave them,
/// so an AMD card's unsplit translations made with it set are served. The
/// form is in every key, so a cache made on one maker's card serves another
/// maker's only translations of the form that card asks for, and the split
/// fallback of a refused program has a key of its own beside its unsplit one.
fn mesh_split_key(split: bool) -> &'static [u8] {
    if split { b"" } else { b"MUD_MESH_SPLIT=0\0" }
}

/// The key's hash over its fixed bytes ([`build_for`]): the two halves with
/// the split form's bytes between them, one stream, so its hash is that of
/// the bytes made in one piece as before.
fn fixed_hasher(before: &[u8], after: &[u8], split: bool) -> blake3::Hasher {
    let mut hash = blake3::Hasher::new();
    hash.update(before);
    hash.update(mesh_split_key(split));
    hash.update(after);
    hash
}

/// What tells one set of translations from another ([`build`]).
pub(crate) fn translation() -> [u8; 32] {
    build()
}

/// The key of lifted translations (`crate::rt::lift`, `MUD_RT_LIFT`): a set
/// of their own beside [`build`]'s, which they leave as it is. The form of
/// the lifting ([`mudskipper_shader::emit::lift::LIFT_FORM`]) is in it, as
/// translations are keyed by the translator's version.
#[cfg(windows)]
pub(crate) fn lifted_translation() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&build());
    hash.update(b"MUD_RT_LIFT=1\0");
    hash.update(&mudskipper_shader::emit::lift::LIFT_FORM.to_le_bytes());
    *hash.finalize().as_bytes()
}

/// The lifted translation of `container`, whose program's hash is `hash`
/// (`crate::rt::lift`), from the cache when there is one; why not. An entry
/// an earlier build of the translator made is translated again (at most
/// the table's few programs). `log` is told what was lifted, when it is
/// translated.
#[cfg(windows)]
pub(crate) fn lifted_shader(container: &[u8], hash: u64, log: impl Fn(&str) + Send + Sync) -> Result<HostShader, String> {
    let translate = |c: &[u8]| {
        mudskipper_shader::emit::lift::translate_lifted(c, hash).map(|(shader, done)| {
            log(&done);
            shader
        })
    };
    // (`MUD_INDEX_PROBE`: probed as the plain translations are.)
    if mudskipper_shader::emit::index_probe_wanted(container) {
        let translate = |c: &[u8]| mudskipper_shader::emit::with_index_probe(c, || translate(c));
        return match CACHE.get() {
            Some(cache) => cached(cache, &probed(lifted_translation()), container, translate, true),
            None => translate(container),
        };
    }
    match CACHE.get() {
        Some(cache) => cached(cache, &lifted_translation(), container, translate, true),
        None => translate(container),
    }
}

/// Hex encoding of the current shader translation build key (probing the host
/// first so GPU capabilities are included, as [`precompile`] does).
pub fn translation_hex() -> String {
    let _ = crate::host::host();
    blake3::Hash::from(build()).to_hex().to_string()
}

/// What the outcome of `mudskipper shaders` depends on besides the
/// containers it finds (the scan passed over when nothing changed, B1,
/// 2026-12-12, `MUD_SCAN_SKIP`): the key its translations are kept by, the
/// probe's key and which programs it takes (`MUD_INDEX_PROBE`), and the
/// build of the translator, as [`precompile`] translates again the entries
/// an earlier build made. The host is opened first, as [`precompile`] does.
pub fn scan_key() -> String {
    let _ = crate::host::host();
    let mut hash = blake3::Hasher::new();
    hash.update(b"mudskipper shaders scan key 1\0");
    hash.update(&build());
    hash.update(&probed(build()));
    hash.update(format!("{:?}", mudskipper_shader::emit::index_probe_stages()).as_bytes());
    hash.update(SOURCE.as_bytes());
    hash.finalize().to_hex().to_string()
}

/// [`precompile`], with the cache's entry the translation is kept in
/// (`None` without a cache): the scan's record lists them (B1,
/// `MUD_SCAN_SKIP`), and a scan is passed over only while they are all there.
pub fn precompile_at(container: &[u8]) -> Result<(bool, Option<PathBuf>), String> {
    ENTRY.with(|e| e.borrow_mut().take());
    let was_there = precompile(container)?;
    Ok((was_there, ENTRY.with(|e| e.borrow_mut().take())))
}

/// Where the cache keeps the translation a run is served for `container`
/// under the current key (the probe's where `MUD_INDEX_PROBE` takes it), as
/// [`host_shader`] looks it up; `None` without a cache, or for a program
/// translated anew each run (`MUD_ZERO_MIP_LOADS`). Nothing is translated:
/// the entry may not be there. (B2, 2026-12-12: each known pipeline's own
/// fingerprint, `crate::pipeline::known::own`.)
pub(crate) fn served_path(container: &[u8]) -> Option<PathBuf> {
    let cache = CACHE.get()?;
    if zero_mip_named(container) {
        return None;
    }
    let build = if mudskipper_shader::emit::index_probe_wanted(container) { probed(build()) } else { build() };
    Some(entry_path(cache, &build, container))
}

/// The entry [`cached`] keeps `container`'s translation under `build` in.
fn entry_path(cache: &Cache, build: &[u8; 32], container: &[u8]) -> PathBuf {
    let input = [&build[..], container].concat();
    let converter = Translate {
        translate: |_: &[u8]| Err::<HostShader, String>(String::new()),
        source: SOURCE,
        ran: AtomicBool::new(false),
    };
    cache.path_for(&mudskipper_pipeline::CacheKey::new(&converter, &input))
}

/// What a host pipeline made from the cache entry `bytes` depends on: the
/// BLAKE3 of the translation, after the build of the translator that made
/// it (a rebuild that translates the same keeps it). `None` where the entry
/// does not read (a run translates it again).
pub(crate) fn served_output(bytes: &[u8]) -> Option<[u8; 32]> {
    decode(bytes)?;
    let made_by = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    Some(*blake3::hash(bytes.get(8 + made_by..)?).as_bytes())
}

/// What tells [`served_path`]'s places under one key from those under
/// another: the key, the probe's, which programs the probe takes, and the
/// programs translated anew each run.
pub(crate) fn served_keyset() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"served keyset 1\0");
    hash.update(&build());
    hash.update(&probed(build()));
    hash.update(format!("{:?}", mudskipper_shader::emit::index_probe_stages()).as_bytes());
    hash.update(std::env::var("MUD_ZERO_MIP_LOADS").unwrap_or_default().as_bytes());
    *hash.finalize().as_bytes()
}

/// Whether `MUD_ZERO_MIP_LOADS` names `container`'s program (translated
/// anew each run, not cached).
fn zero_mip_named(container: &[u8]) -> bool {
    let Ok(names) = std::env::var("MUD_ZERO_MIP_LOADS") else { return false };
    let hash = &blake3::hash(container).to_hex()[..16];
    names.split(',').any(|n| n.trim().eq_ignore_ascii_case(hash))
}

/// Puts the translation of `container` into the cache before any title asks
/// for it (`mudskipper shaders`): whether it was there already, or why it does
/// not translate. The host is opened first, as a run does: what the card
/// can do decides the form of some programs.
pub fn precompile(container: &[u8]) -> Result<bool, String> {
    let _ = crate::host::host();
    let misses = MISSES.load(Ordering::Relaxed);
    if mudskipper_shader::emit::index_probe_wanted(container) {
        let translate = |c: &[u8]| {
            mudskipper_shader::emit::with_index_probe(c, || mudskipper_shader::emit::translate(c)).map_err(|e| e.to_string())
        };
        match CACHE.get() {
            Some(cache) => cached(cache, &probed(build()), container, translate, true)?,
            None => translate(container)?,
        };
        return Ok(MISSES.load(Ordering::Relaxed) == misses);
    }
    let translate = |c: &[u8]| mudskipper_shader::emit::translate(c).map_err(|e| e.to_string());
    match CACHE.get() {
        Some(cache) => cached(cache, &build(), container, translate, true)?,
        None => translate(container)?,
    };
    // (Counts other threads' misses too: the caller only adds them up.)
    Ok(MISSES.load(Ordering::Relaxed) == misses)
}

/// The translation of a console shader container, from the cache when
/// there is one.
pub(crate) fn host_shader(container: &[u8]) -> Result<HostShader, String> {
    host_shader_as(container, mudskipper_shader::emit::mesh_split_default())
}

/// [`host_shader`] with over-cap mesh programs split (`split`) or not
/// (`MUD_MESH_SPLIT`), translated and keyed so ([`build_for`]).
fn host_shader_as(container: &[u8], split: bool) -> Result<HostShader, String> {
    let translate =
        |c: &[u8]| mudskipper_shader::emit::with_mesh_split(split, || mudskipper_shader::emit::translate(c)).map_err(|e| e.to_string());
    let build = || build_for(split);
    // A diagnostic (`MUD_ZERO_MIP_LOADS=<hash>,…`): the programs named
    // read zeros from every level they load (the title's culling programs:
    // nothing in front of anything in their depth pyramid). Translated
    // anew each run, not cached.
    if zero_mip_named(container) {
        let hash = &blake3::hash(container).to_hex()[..16];
        tracing::warn!(hash, "MUD_ZERO_MIP_LOADS: this program's level reads give zeros");
        return mudskipper_shader::emit::with_zero_mip_loads(|| translate(container));
    }
    // `MUD_INDEX_PROBE` (diagnostics): the programs it picks are translated
    // with its store and kept under a key of their own; the rest are served
    // as ever, so only those are translated again.
    if mudskipper_shader::emit::index_probe_wanted(container) {
        let translate = |c: &[u8]| mudskipper_shader::emit::with_index_probe(c, || translate(c));
        return match CACHE.get() {
            Some(cache) => cached(cache, &probed(build()), container, translate, refresh_in_runs()),
            None => translate(container),
        };
    }
    match CACHE.get() {
        Some(cache) => cached(cache, &build(), container, translate, refresh_in_runs()),
        None => translate(container),
    }
}

/// The key of translations with `MUD_INDEX_PROBE`'s store: `build` (of
/// plain or lifted translations) and the watched indices and dimensions.
fn probed(build: [u8; 32]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&build);
    // (The probe's form: 3, its store at the program's end into u240,
    // 2026-12-11; the first form's stores went with every view, and form 2's
    // u252 met host ray tracing's counters.)
    hash.update(b"MUD_INDEX_PROBE form 3\0");
    hash.update(b"MUD_INDEX_PROBE=");
    hash.update(format!("{:?} {:?}", mudskipper_shader::emit::index_probe_slots(), mudskipper_shader::emit::index_probe_dims()).as_bytes());
    *hash.finalize().as_bytes()
}

thread_local! {
    /// The entry the last lookup on this thread served its translation from
    /// ([`host_shader_at`]).
    static ENTRY: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// [`host_shader`], with the cache's entry it was served from, when there
/// is one: the host code can be read back from it later
/// ([`host_code_from`]; `crate::pipeline`'s `MUD_SHADER_LET_GO`).
pub(crate) fn host_shader_at(container: &[u8]) -> Result<(HostShader, Option<std::path::PathBuf>), String> {
    ENTRY.with(|e| e.borrow_mut().take());
    let shader = host_shader(container)?;
    Ok((shader, ENTRY.with(|e| e.borrow_mut().take())))
}

/// [`host_shader_at`] with over-cap mesh programs split, whatever the run's
/// choice (`MUD_MESH_SPLIT`): the fallback for a mesh program whose unsplit
/// pipeline the driver refused (`crate::pipeline::split_after_refusal`).
/// Kept under the split form's key ([`mesh_split_key`]), so the next run
/// that falls back is served it; the unsplit translation keeps its own entry.
pub(crate) fn host_shader_split_at(container: &[u8]) -> Result<(HostShader, Option<std::path::PathBuf>), String> {
    ENTRY.with(|e| e.borrow_mut().take());
    let shader = host_shader_as(container, true)?;
    Ok((shader, ENTRY.with(|e| e.borrow_mut().take())))
}

/// The host code (`HostShader::dxil`) of the cache's entry at `path`, read
/// back; `None` if it is gone or does not read.
pub(crate) fn host_code_from(path: &std::path::Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    decode(&bytes).map(|(shader, _)| shader.dxil)
}

/// The cache entry's converter: the build and the container in, the
/// encoded translation out. `ran` tells a miss from a hit.
struct Translate<'a, F> {
    translate: F,
    /// The build of the translator, written into the entry.
    source: &'a str,
    ran: AtomicBool,
}

impl<F: Fn(&[u8]) -> Result<HostShader, String> + Send + Sync> Converter for Translate<'_, F> {
    fn id(&self) -> &'static str {
        "shader.dxil"
    }
    fn version(&self) -> u32 {
        // The build fingerprint in the input does the versioning.
        1
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.ran.store(true, Ordering::Relaxed);
        let shader = (self.translate)(&input[32..]).map_err(anyhow::Error::msg)?;
        Ok(encode(&shader, self.source))
    }
}

/// `refresh`: an entry an earlier build of the translator made is
/// translated again (and replaced) rather than served.
fn cached(
    cache: &Cache,
    build: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
    refresh: bool,
) -> Result<HostShader, String> {
    cached_by(cache, build, SOURCE, container, translate, refresh)
}

/// [`cached`] with the build of the translator given (`source`).
fn cached_by(
    cache: &Cache,
    build: &[u8; 32],
    source: &str,
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
    refresh: bool,
) -> Result<HostShader, String> {
    let input = [&build[..], container].concat();
    let converter = Translate {
        translate,
        source,
        ran: AtomicBool::new(false),
    };
    let mut old: Option<HostShader> = None;
    for _ in 0..3 {
        let path = cache
            .get_or_convert(&converter, &input)
            .map_err(|e| format!("{e:#}"))?;
        if let Some((shader, made_by)) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
            let ran = converter.ran.load(Ordering::Relaxed);
            if !ran && made_by != source.as_bytes() {
                STALE.fetch_add(1, Ordering::Relaxed);
                if refresh && old.is_none() {
                    // Translated again in its place; what came out before
                    // is what the new one is compared with.
                    tracing::debug!(path = %path.display(), "shader cache entry of an earlier translator; translating again");
                    old = Some(shader);
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Ordering::Relaxed) {
                    tracing::info!("shader translations of an earlier build of the translator (same version) are served; `mudskipper shaders` translates them again");
                }
            }
            if let Some(old) = old.take() {
                REFRESHED.fetch_add(1, Ordering::Relaxed);
                if old != shader {
                    CHANGED.fetch_add(1, Ordering::Relaxed);
                }
            }
            let (counter, what) = if ran {
                (&MISSES, "translated and cached")
            } else {
                (&HITS, "from the cache")
            };
            counter.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(path = %path.display(), "shader {what}");
            ENTRY.with(|e| *e.borrow_mut() = Some(path.clone()));
            return Ok(shader);
        }
        tracing::debug!(path = %path.display(), "unreadable shader cache entry; translating again");
        let _ = std::fs::remove_file(&path);
    }
    MISSES.fetch_add(1, Ordering::Relaxed);
    (converter.translate)(container)
}

const MAGIC: &[u8; 4] = b"VSH2";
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

/// Little-endian words and length-prefixed lists, after the build of the
/// translator that made the entry (`source`, length-prefixed).
fn encode(s: &HostShader, source: &str) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    word(&mut out, source.len() as u32);
    out.extend(source.as_bytes());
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
    out
}

/// The shader and the build of the translator that made it.
fn decode(bytes: &[u8]) -> Option<(HostShader, Vec<u8>)> {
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
    let made_by = r.list()?;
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
    r.0.is_empty().then_some((
        HostShader {
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        },
        made_by,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader() -> HostShader {
        HostShader {
            stage: HwStage::Ps,
            dxil: b"DXBC and the rest".to_vec(),
            user_data: vec![UserData {
                index: 8,
                slot: 1,
                root: RootType::Table,
                dword: 0,
            }],
            samplers: vec![[0x400, 0xc0_0000, 0x18f0_0000, 0]],
            static_samplers: vec![StaticSampler::from_words([
                0x400,
                0xc0_0000,
                0x18f0_0000,
                0,
            ])],
            root_cbvs: vec![2],
            root_srvs: vec![0, 3],
            root_uavs: vec![1],
            root_indexed_views: vec![RootIndexedView {
                table_slot: 1,
                constant_slot: 2,
                constant_dword: 3,
                byte_offset: 32,
                shift: 5,
            }],
        }
    }

    /// `MUD_SHADER_LET_GO`: a translation's host code held apart, let go
    /// once unused, and read back from its cache entry, the same bytes; its
    /// entry gone, none.
    #[test]
    fn host_code_let_go_comes_back_from_its_cache_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry");
        std::fs::write(&path, encode(&shader(), SOURCE)).unwrap();
        let mut t = crate::pipeline::translated_from(Vec::new(), shader());
        t.hold_code_with(true, Some(path.clone()));
        assert!(t.host.dxil.is_empty(), "moved out");
        assert_eq!(&*t.dxil(), b"DXBC and the rest");
        // Asked for just now: kept; unused for a minute: let go.
        let now = crate::host::now_ms();
        assert_eq!(t.let_code_go(now, 60), 0);
        assert_eq!(t.let_code_go(now + 61_000, 60), b"DXBC and the rest".len() as u64);
        assert_eq!(&*t.dxil(), b"DXBC and the rest", "read back");
        assert_eq!(t.let_code_go(crate::host::now_ms() + 61_000, 60), b"DXBC and the rest".len() as u64);
        std::fs::remove_file(&path).unwrap();
        assert!(t.dxil().is_empty(), "its entry gone");
        // Off: nothing moved.
        let mut kept = crate::pipeline::translated_from(Vec::new(), shader());
        kept.hold_code_with(false, Some(path));
        assert_eq!(&*kept.dxil(), b"DXBC and the rest");
        assert!(!kept.host.dxil.is_empty());
    }

    #[test]
    fn translations_come_back_from_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [7u8; 32];
        let container = b"a console container".as_slice();
        let runs = AtomicU64::new(0);
        let translate = |_: &[u8]| {
            runs.fetch_add(1, Ordering::Relaxed);
            Ok(shader())
        };
        assert_eq!(cached(&cache, &build, container, translate, false), Ok(shader()));
        assert_eq!(cached(&cache, &build, container, translate, false), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 1, "the second came from disk");

        // Another build translates again.
        assert_eq!(cached(&cache, &[8; 32], container, translate, false), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 2);

        // A damaged entry is a miss, translated and stored again.
        for e in walk(dir.path()) {
            std::fs::write(e, b"VSH2 broken").unwrap();
        }
        assert_eq!(cached(&cache, &build, container, translate, false), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);
        assert_eq!(cached(&cache, &build, container, translate, false), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 3);

        // Failures are not stored.
        let fail = |_: &[u8]| Err::<HostShader, _>("unsupported".to_owned());
        assert!(cached(&cache, &build, b"other", fail, false).is_err());
    }

    fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                files.extend(walk(&e.path()));
            } else {
                files.push(e.path());
            }
        }
        files
    }

    /// B2 (2026-12-12): the place [`entry_path`] names is the entry
    /// [`cached`] wrote, and [`served_output`] tells translations apart by
    /// what they hold, not by the build of the translator that made them.
    #[test]
    fn the_served_entry_is_found_without_translating_and_its_output_ignores_the_build() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [5u8; 32];
        let container = b"a container for the warm".as_slice();
        let path = entry_path(&cache, &build, container);
        assert!(!path.exists());
        assert_eq!(cached(&cache, &build, container, |_| Ok(shader()), false), Ok(shader()));
        assert!(path.is_file(), "the entry cached wrote");
        assert_ne!(entry_path(&cache, &[6; 32], container), path, "another key, another place");
        let output = served_output(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(served_output(&encode(&shader(), "another build")), Some(output));
        let mut other = shader();
        other.dxil.push(0);
        assert_ne!(served_output(&encode(&other, SOURCE)), Some(output));
        other = shader();
        other.root_srvs.clear();
        assert_ne!(served_output(&encode(&other, SOURCE)), Some(output), "the root views are in it too");
        assert_eq!(served_output(b"VSH2 broken"), None);
    }

    /// `MUD_MESH_SPLIT` (2026-12-14): the split form is in every key. The
    /// split key is the one the switch unset gave before, the unsplit one the
    /// one `MUD_MESH_SPLIT=0` gave, so both sets already on disk are served.
    #[test]
    fn the_mesh_split_form_keeps_the_keys_it_had() {
        let (before, after) = (b"version 1 and the settings before".as_slice(), b"and after".as_slice());
        let old = |split_bytes: &[u8]| *blake3::hash(&[before, split_bytes, after].concat()).as_bytes();
        let key = |split| *fixed_hasher(before, after, split).finalize().as_bytes();
        assert_eq!(key(true), old(b""), "split: the key with the switch unset");
        assert_eq!(key(false), old(b"MUD_MESH_SPLIT=0\0"), "unsplit: the key with the switch at 0");
        assert_ne!(key(true), key(false));
        // An AMD card's run (unsplit) and another maker's (split) keep
        // their translations apart: neither is served the other's.
        let run = |switch: Option<&str>, amd| key(mudskipper_shader::emit::mesh_split_choice(switch, amd));
        assert_eq!(run(None, true), key(false));
        assert_eq!(run(None, false), key(true));
        assert_ne!(run(None, true), run(None, false));
        // Forced by hand, the same key on every maker's card.
        assert_eq!(run(Some("1"), true), run(Some("1"), false));
        assert_eq!(run(Some("0"), true), run(Some("0"), false));
    }

    /// The fallback's split translation is kept under the split key beside
    /// the unsplit one: the next run that falls back is served it without
    /// translating, and neither key serves the other's translation.
    #[test]
    fn the_split_fallback_is_cached_under_its_own_key() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let (before, after) = (b"fixed".as_slice(), b"rest".as_slice());
        let key = |split| *fixed_hasher(before, after, split).finalize().as_bytes();
        let container = b"an over-cap mesh program".as_slice();
        let runs = AtomicU64::new(0);
        // The translation as asked: split ones carry the host's mark.
        let translate = |split: bool| {
            let runs = &runs;
            move |_: &[u8]| {
                runs.fetch_add(1, Ordering::Relaxed);
                let mut s = shader();
                if split {
                    s.user_data.push(UserData { index: 0, slot: 0, root: RootType::Other(mudskipper_shader::emit::USER_MESH_SPLIT), dword: 4 });
                }
                Ok(s)
            }
        };
        let unsplit = cached(&cache, &key(false), container, translate(false), false).unwrap();
        let split = cached(&cache, &key(true), container, translate(true), false).unwrap();
        assert_ne!(unsplit, split);
        assert_eq!(runs.load(Ordering::Relaxed), 2);
        assert_ne!(entry_path(&cache, &key(false), container), entry_path(&cache, &key(true), container));
        // The next run: both served from disk, each its own.
        assert_eq!(cached(&cache, &key(false), container, translate(true), false).unwrap(), unsplit);
        assert_eq!(cached(&cache, &key(true), container, translate(false), false).unwrap(), split);
        assert_eq!(runs.load(Ordering::Relaxed), 2, "nothing translated again");
    }

    #[test]
    fn entries_round_trip_and_reject_damage() {
        let bytes = encode(&shader(), "made by");
        assert_eq!(decode(&bytes), Some((shader(), b"made by".to_vec())));
        assert_eq!(decode(&bytes[..bytes.len() - 1]), None);
        assert_eq!(decode(&[bytes.as_slice(), &[0]].concat()), None);
        assert_eq!(decode(b"VSH0"), None);
        // Entries of the encoding before the translator's build was in them.
        let mut v1 = bytes.clone();
        v1[3] = b'1';
        assert_eq!(decode(&v1), None);
    }

    /// An entry an earlier build of the translator made, under the same
    /// version: served as it is; when refreshing translated again in its
    /// place, and a different result counted.
    #[test]
    fn entries_of_an_earlier_translator_are_served_or_refreshed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(dir.path()).unwrap();
        let build = [9u8; 32];
        let container = b"a container of an earlier build".as_slice();
        let runs = AtomicU64::new(0);
        let old = || {
            let mut s = shader();
            s.dxil = b"the old translation".to_vec();
            s
        };
        let first = |_: &[u8]| {
            runs.fetch_add(1, Ordering::Relaxed);
            Ok(old())
        };
        assert_eq!(cached_by(&cache, &build, "build a", container, first, false), Ok(old()));
        let now = |_: &[u8]| {
            runs.fetch_add(1, Ordering::Relaxed);
            Ok(shader())
        };
        let (stale, refreshed, changed) = stale_counts();
        // The next build, same version: the old translation, not translated.
        assert_eq!(cached_by(&cache, &build, "build b", container, now, false), Ok(old()));
        assert_eq!(runs.load(Ordering::Relaxed), 1);
        // Refreshing: translated again and kept.
        assert_eq!(cached_by(&cache, &build, "build b", container, now, true), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 2);
        // Now the entry is this build's: served when refreshing too.
        assert_eq!(cached_by(&cache, &build, "build b", container, now, true), Ok(shader()));
        assert_eq!(runs.load(Ordering::Relaxed), 2);
        // (Other tests count too; these at least.)
        let (s, r, c) = stale_counts();
        assert!(s >= stale + 2 && r > refreshed && c > changed, "{s} {r} {c}");
    }
}
