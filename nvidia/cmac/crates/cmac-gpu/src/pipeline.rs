//! Pipeline states. Both descriptions start as on PC: the root signature,
//! then the shader stages (five for graphics, one for compute); streams
//! carry the rest of the graphics state as subobjects of the standard
//! types.
//!
//! Host pipelines are made on a pipeline's first draw, not at creation:
//! The title creates some 60,000 pipelines in its first 20
//! seconds and draws with a few dozen (decision 0007, step 3). Shader
//! containers are shared by content hash and translated once, on first
//! use (decision 0003).
//!
//! shortcut: only vertex plus pixel pipelines from streams and compute
//! pipelines get host pipelines; mesh, tessellation and geometry stages,
//! and the plain graphics description, keep their containers only. The 32-byte
//! packet after the header stays zero: titles only copy it inline, which
//! our null command-list limits keep from running.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::{Arc, Mutex, OnceLock};

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, PIPELINE, Table, This, guid};
use crate::resource::PAGEABLE_IIDS;

const PIPELINE_IIDS: [Iid; 4] = [
    guid(
        0x765a30f3,
        0xf624,
        0x4c6f,
        [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
    ),
    PAGEABLE_IIDS[0],
    PAGEABLE_IIDS[1],
    PAGEABLE_IIDS[2],
];

#[repr(C)]
pub(crate) struct Bytecode {
    code: *const u8,
    size: usize,
}

#[repr(C)]
pub(crate) struct GraphicsHead {
    root: This,
    /// Vertex, pixel, domain, hull, geometry.
    stages: [Bytecode; 5],
}

#[repr(C)]
pub(crate) struct ComputeHead {
    root: This,
    stage: Bytecode,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PipelineKey(pub(crate) [u8; 16]);

impl PipelineKey {
    #[cfg(test)]
    pub(crate) const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.len() != 32 {
            return None;
        }
        let mut out = [0u8; 16];
        for i in 0..16 {
            let hi = hex_nibble(bytes[2 * i])?;
            let lo = hex_nibble(bytes[2 * i + 1])?;
            out[i] = (hi << 4) | lo;
        }
        Some(Self(out))
    }

    pub(crate) fn hex_bytes(&self) -> [u8; 32] {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = [0u8; 32];
        for (i, &b) in self.0.iter().enumerate() {
            out[2 * i] = HEX[(b >> 4) as usize];
            out[2 * i + 1] = HEX[(b & 0x0f) as usize];
        }
        out
    }

    pub(crate) fn quad_key(&self) -> Self {
        let mut input = [0u8; 42];
        input[..32].copy_from_slice(&self.hex_bytes());
        input[32..].copy_from_slice(b" quad mask");
        let hash = blake3::hash(&input);
        let mut out = [0u8; 16];
        out.copy_from_slice(&hash.as_bytes()[..16]);
        Self(out)
    }
}

#[inline]
const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

impl std::fmt::Display for PipelineKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let buf = self.hex_bytes();
        // SAFETY: `hex_bytes` writes only ASCII hex characters.
        let s = unsafe { std::str::from_utf8_unchecked(&buf) };
        f.write_str(s)
    }
}

impl std::fmt::Debug for PipelineKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

#[cfg(feature = "diagnostics")]
fn extract_entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end]
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

/// 2026-12-20. Whether the hot flags are cached: a shared shader's
/// translation published for a lone pointer read ([`Published`]), whether
/// any pipeline is to be skipped in one byte, a list's recording state under
/// one lock (`crate::host`), and the card zones' state in one byte.
/// `CMAC_HOT_FLAGS_CACHE`, on unless `0`; read only when a cache is made,
/// never on a hit. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later)
/// 8af762a's `LARP_HOT_FLAGS_CACHE`.
pub(crate) fn hot_flags_cache() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var_os("CMAC_HOT_FLAGS_CACHE").is_some_and(|v| v == "0"))
}

/// 2026-12-20. A pointer to a `OnceLock`'s result once it is made (a
/// failure included), not owning it: only a cell that never moves and is
/// never emptied may be published, as a shared shader's in [`SHADERS`]
/// (never removed). From vodka 0.8.1 8af762a.
struct Published<T> {
    ptr: std::sync::atomic::AtomicPtr<Option<T>>,
    enabled: bool,
}

impl<T> Published<T> {
    fn new(enabled: bool) -> Self {
        Self { ptr: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()), enabled }
    }

    #[inline(always)]
    fn get(&self) -> Option<&Option<T>> {
        // SAFETY: only a permanent cell is published ([`Published::publish`]);
        // Acquire pairs with its Release, and null is none yet.
        unsafe { self.ptr.load(std::sync::atomic::Ordering::Acquire).as_ref() }
    }

    /// SAFETY: when enabled, `result` must be a made cell's that never moves
    /// or is emptied and lives as long as `self`.
    unsafe fn publish(&self, result: &Option<T>) {
        if self.enabled {
            self.ptr.store(std::ptr::from_ref(result).cast_mut(), std::sync::atomic::Ordering::Release);
        }
    }
}

impl<T> Default for Published<T> {
    fn default() -> Self {
        Self::new(false)
    }
}

/// A shader container a title passed, shared by every pipeline with the
/// same bytes.
pub(crate) struct Shader {
    pub(crate) stage: &'static str,
    /// The first 8 bytes of its BLAKE3, as logged.
    pub(crate) hash: String,
    container_len: usize,
    #[cfg(feature = "diagnostics")]
    entry_name: Option<Box<str>>,
    container: Mutex<Option<Vec<u8>>>,
    persisted: std::sync::atomic::AtomicBool,
    translated: OnceLock<Option<Translated>>,
    /// `translated` once made, for a lone pointer read ([`hot_flags_cache`];
    /// shared shaders only, which stay in [`SHADERS`] for good).
    translation: Published<Translated>,
    /// The translation alone, without its replacement: made only when the
    /// host refuses a pipeline that used the replacement
    /// ([`Shader::unreplaced_translated`], `CMAC_REPLACE_FALLBACK`). From
    /// vodka (skuza-oss/vodka, GPL-3.0-or-later) 490597c, ported 2026-12-10.
    unreplaced: OnceLock<Option<Translated>>,
    /// The program's own translation made after it fell back from the translator overhaul
    /// ([`Shader::stock_translated`]; the next plan's scale-7, 2026-12-27): its stock form, made
    /// only once the driver refused the overhauled one. Boxed: empty for nearly every shader.
    stock: OnceLock<Option<Box<Translated>>>,
    /// A pixel program's quad mask variant ([`Shader::quad_translated`]).
    quad: OnceLock<Option<Translated>>,
    /// Builds or consumes data in the title's culling chain: waited for in
    /// full and never skipped (`crate::cullfirst`, `CMAC_CULL_FIRST`; from
    /// vodka 64253c8, ported 2026-12-10).
    pub(crate) cull: bool,
}


impl std::fmt::Debug for Shader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.stage, self.hash)
    }
}

/// Every container seen, by full content hash.
static SHADERS: Mutex<Option<HashMap<[u8; 32], Arc<Shader>>>> = Mutex::new(None);

/// For the memory lines: containers kept and their bytes, translations
/// kept and the bytes of their host code. A container is let go once it is
/// stored and translated (`try_release_container`), and host code once the
/// start's pipelines are made (`shed_dxil`, `CMAC_SHED_DXIL`).
static KEPT: [std::sync::atomic::AtomicU64; 4] = [const { std::sync::atomic::AtomicU64::new(0) }; 4];

// From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) 179d80e (its #553), which
// took it from Praisser 03ad2d8: the host code (DXIL) of the
// translations is let go once the start's pipelines are made, and read back
// from the shader cache on disk when a later pipeline needs it. Only
// pipeline creation reads the code; what a draw reads (the bindings, the
// resources used, the plan) stays. MiniXS counted 19,170 programs and 820 MB
// let go after its warm-up, with no failed read back (2026-12-10).
//
// Off unless asked for here, where MiniXS has it on: this tree lets most
// pipelines go again after the start on a PC without a great deal of RAM
// (`make`'s keeps) and makes them again at their first draw, so reading code
// back is the common case in play, not the rare one, and each reading costs
// a container read and a cache read on the thread that makes the pipeline.
// What that does to hitches needs a run with the title.

/// `CMAC_SHED_DXIL` (off unless `1`, `on`, `true` or `yes`; on in MiniXS):
/// whether translations' host code is let go after the start's pipelines
/// are made.
fn shed_dxil_enabled_from(val: Option<&str>) -> bool {
    val.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

pub(super) fn shed_dxil_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| shed_dxil_enabled_from(std::env::var("CMAC_SHED_DXIL").ok().as_deref()))
}

/// `CMAC_CONTAINER_INDEX` (off unless `1`, read once; 2026-12-18): a
/// container read back from `created-shaders.bin` ([`Shader::with_container`]
/// once its bytes were let go) is found through the file's index, one seek
/// and one container hashed (`created::indexed_shader_bytes`, as with
/// `CMAC_SHED_DXIL=1` but without letting any host code go), where the scan
/// reads the file from its start and hashes every container before it. The
/// same bytes either way (each answer is checked against its hash, and the
/// scan answers where the index cannot).
///
/// Why: the light programs' role (`crate::light::scrub_after`,
/// `after_dispatch`) asks for the container at each compute pipeline's first
/// dispatch, on the thread that translates the list. A run measured 14 to
/// 47 ms after such dispatches (`CMAC_THIN_HITCH_MS`), the thread in
/// BLAKE3, with a file of 197 MB.
///
/// The index is made on a thread of its own when the switch is first read
/// ([`container_index_early`] reads it at the start).
pub(crate) fn container_index() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // 2026-12-25 (the cut plan): on by default on an AMD card (with CMAC_LIGHT_ROLE_AT_MAKE,
        // `host::light_role_at_make`, measured there in six Benchmark flights). Unset on another
        // card: off, as before.
        let value = std::env::var("CMAC_CONTAINER_INDEX").ok();
        let on = crate::hwinfo::switch_on_for_amd(value.as_deref(), crate::hwinfo::amd_card);
        crate::blackbox::note_speed_switch("container_index", on);
        if on {
            tracing::info!(
                set = value.is_some(),
                "shader containers: read back through the index of their file (CMAC_CONTAINER_INDEX; on by default on an AMD card)"
            );
            if let Err(error) = std::thread::Builder::new().name("cmac-container-index".into()).spawn(created::index_shaders) {
                tracing::warn!(%error, "shader containers: no thread for the index; the first read back makes it");
            }
        }
        on
    })
}

/// Reads [`container_index`] at the start, so that its index is made before
/// play asks for a container.
pub(crate) fn container_index_early() {
    let _ = container_index();
}

/// Containers read back from disk since the last periodic line
/// ([`read_back_line`]): how many, their nanoseconds, the longest.
static READ_BACK: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// A container's read back from disk, begun at `since`, has ended (a
/// measurement, 2026-12-18).
fn read_back(since: std::time::Instant) {
    use std::sync::atomic::Ordering::Relaxed;
    let ns = since.elapsed().as_nanos() as u64;
    READ_BACK[0].fetch_add(1, Relaxed);
    READ_BACK[1].fetch_add(ns, Relaxed);
    READ_BACK[2].fetch_max(ns, Relaxed);
    crate::thinhitch::container_read(ns);
}

/// The periodic line of [`READ_BACK`]: INFO with `CMAC_CARD_TIMES`, said
/// only when a container was read back.
pub(crate) fn read_back_line() {
    use std::sync::atomic::Ordering::Relaxed;
    let [n, ns, longest] = [0, 1, 2].map(|i| READ_BACK[i].swap(0, Relaxed));
    if n == 0 {
        return;
    }
    let (ms, longest) = (ns as f64 / 1e6, longest as f64 / 1e6);
    if crate::cardzones::times() {
        tracing::info!(
            "shader containers read back from disk since the last line: {n} taking {ms:.2} ms, the longest {longest:.2} \
             ms (through the file's index: {})",
            shed_dxil_enabled() || container_index()
        );
    } else {
        tracing::debug!("shader containers read back from disk since the last line: {n} taking {ms:.2} ms, the longest {longest:.2} ms");
    }
}

/// Set once [`shed_dxil`] ran: a pipeline made later lets its stages' code
/// go again when it is made (`host::HostPipeline`'s creation).
static WARMUP_SHED_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn warmup_shed_active() -> bool {
    WARMUP_SHED_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
}

/// Whether translations are kept on disk, so host code that was let go can
/// be read back. The shader cache counts a hit or a miss only when it is
/// open (`shader_cache::cached`), and by the time the start's pipelines are
/// made thousands of programs went through it. Asked this way because
/// `shader_cache.rs` is itself part of the cache's key: a function added
/// there would translate every program again (2026-12-10).
fn shader_cache_on_disk() -> bool {
    let (hits, misses) = crate::lmb081::counts();
    hits + misses > 0
}

/// Lets go of the host code of every translation that can be read back
/// ([`Shader::shed_dxil_if_safe`]), once the start's pipelines are made
/// (`make`'s "every queued one is made"). Nothing without a shader cache on
/// disk, or without `CMAC_SHED_DXIL=1`.
pub(crate) fn shed_dxil() {
    if !shed_dxil_enabled() || !shader_cache_on_disk() {
        return;
    }
    // First where each stored container lies, on this thread: reading host
    // code back needs its container, and without the index each one reads
    // the whole of `created-shaders.bin` (`created::index_shaders`).
    created::index_shaders();
    WARMUP_SHED_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
    let snapshot: Vec<Arc<Shader>> = {
        let guard = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|m| m.values().cloned().collect()).unwrap_or_default()
    };
    let (mut count, mut freed) = (0u64, 0u64);
    for s in &snapshot {
        for quad in [false, true] {
            if let Some(bytes) = s.shed_dxil_if_safe(quad) {
                count += 1;
                freed += bytes;
            }
        }
    }
    if count > 0 {
        tracing::info!(
            count,
            freed_mb = format_args!("{:.1}", freed as f64 / (1024.0 * 1024.0)),
            "shader translations: host code let go now that the start's pipelines are made, read back from the \
             shader cache when a later pipeline needs it (CMAC_SHED_DXIL)"
        );
    }
}

/// What the shader table keeps in memory: containers and their bytes,
/// translations and their bytes.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn kept() -> [u64; 4] {
    use std::sync::atomic::Ordering::Relaxed;
    [
        KEPT[0].load(Relaxed),
        KEPT[1].load(Relaxed),
        KEPT[2].load(Relaxed),
        KEPT[3].load(Relaxed),
    ]
}

// This thread's share of `KEPT`'s containers and their bytes, kept in test
// builds only. A test then reads its own changes while other tests make and
// release shaders beside it (2026-12-10: the release-order test compared the
// global counts and failed now and then with 142 against 139, three shaders of
// another test made between its two reads).
#[cfg(test)]
thread_local! {
    static KEPT_HERE: std::cell::Cell<[i64; 2]> = const { std::cell::Cell::new([0; 2]) };
}

/// Adds to this thread's share of the containers kept (test builds only).
#[cfg(test)]
fn kept_here_add(count: i64, bytes: usize) {
    let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
    KEPT_HERE.with(|k| {
        let [c, b] = k.get();
        k.set([c + count, b + count.signum() * bytes]);
    });
}

/// This thread's share of the containers kept and their bytes (test builds only).
#[cfg(test)]
fn kept_here() -> [i64; 2] {
    KEPT_HERE.with(std::cell::Cell::get)
}

/// The shared container for `bytes`.
fn shader(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    shader_hashed(stage, bytes, blake3::hash(bytes))
}

/// `full` was computed from these bytes, not from a pipeline's short recorded name.
fn shader_hashed(stage: &'static str, bytes: &[u8], full: blake3::Hash) -> Arc<Shader> {
    let mut shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    let shader = shaders
        .get_or_insert_with(HashMap::new)
        .entry(*full.as_bytes())
        .or_insert_with(|| {
            KEPT[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            KEPT[1].fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
            // This thread's share too, for the tests (2026-12-10).
            #[cfg(test)]
            kept_here_add(1, bytes.len());
            Arc::new(Shader {
                stage,
                hash: full.to_hex()[..16].to_owned(),
                container_len: bytes.len(),
                #[cfg(feature = "diagnostics")]
                entry_name: extract_entry_name(bytes).map(Box::from),
                container: Mutex::new(Some(bytes.to_vec())),
                persisted: std::sync::atomic::AtomicBool::new(false),
                translated: OnceLock::new(),
                translation: Published::new(hot_flags_cache()),
                // (Made only after a refusal: vodka 490597c, 2026-12-10.)
                unreplaced: OnceLock::new(),
                // (The next plan's scale-7 stock form: made only after an overhaul fallback.)
                stock: OnceLock::new(),
                quad: OnceLock::new(),
                // The culling chain's programs, by the name the container
                // carries (`CMAC_CULL_FIRST`; vodka 64253c8, 2026-12-10).
                cull: crate::cullfirst::on() && crate::cullfirst::of_container(stage, bytes),
            })
        })
        .clone();
    drop(shaders);
    // (Beer RR alone: one of its five programs gets its raw sibling made, 2026-12-22.)
    raw::seen(&shader);
    shader
}

/// A translated shader and the console resources its code reads.
pub(crate) struct Translated {
    pub(crate) host: cmac_shader::emit::HostShader,
    pub(crate) used: Vec<cmac_shader::UsedResource>,
    /// Whether the shader's code can store to buffer memory ([`stores`]);
    /// true when its code is not known.
    pub(crate) stores: bool,
    /// Whether it can store through raw addresses ([`stores_by_address`]);
    /// true when its code is not known.
    pub(crate) stores_by_address: bool,
    /// Whether it can store to textures through unordered access
    /// ([`stores_images`]); true when its code is not known.
    pub(crate) stores_images: bool,
    /// Whether it stores through a view that no table entry it names shows:
    /// one it picks from the view heap itself ([`reads_heap`]), or a table's
    /// entry at a place it computes. What it stores to may then be any view
    /// there is. Which store (for a log); also where its code is not known.
    pub(crate) picks_views: Option<Arc<crate::tune::check::sites::Picks>>,
    /// A compute program's thread-group size on the console (`numthreads`;
    /// a host group runs one console group, whatever its own size).
    pub(crate) threads: Option<[u32; 3]>,
    /// Its code is a replacement's (`crate::shader_replace`), not the translation's.
    pub(crate) replaced: bool,
    /// 2026-12-18. What vodka 0.7.7's translator says of the stage beyond `host`
    /// (`crate::vodka077::More`, `CMAC_SHADER_TRANSLATOR=vodka077`): none for every translation of
    /// this tree's translator.
    pub(crate) vodka: Option<Arc<crate::vodka077::More>>,
    /// 2026-12-22. What LMB v0.8.1's translator says of the stage beyond `host`
    /// (`crate::lmb081::More`, `CMAC_SHADER_TRANSLATOR=lmb081`): none for every translation of
    /// the other two.
    pub(crate) lmb: Option<Arc<crate::lmb081::More>>,
    /// Its host code (DXIL), taken out of `host.dxil` when the translation
    /// is kept ([`Translated::store_dxil`]): let go after the start's
    /// pipelines are made ([`shed_dxil`]) and read back from the shader
    /// cache when asked for again ([`Shader::dxil_bytes`]). Readers go
    /// through `dxil_bytes`, never `host.dxil`, which is empty from then on
    /// (MiniXS 179d80e, 2026-12-10).
    dxil: Mutex<Option<Arc<[u8]>>>,
}

impl Translated {
    /// Moves `host.dxil` into the slot it can be let go from, and counts it
    /// in [`KEPT`] (MiniXS 179d80e, 2026-12-10).
    fn store_dxil(&mut self) {
        let bytes: Arc<[u8]> = Arc::from(std::mem::take(&mut self.host.dxil));
        let len = bytes.len() as u64;
        *self.dxil.lock().unwrap_or_else(|e| e.into_inner()) = Some(bytes);
        KEPT[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        KEPT[3].fetch_add(len, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Which of a program's translations a stage of one pipeline making runs (the next plan's
/// scale-7, 2026-12-27; taken once per stage, [`Shader::stage_form`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// [`Shader::translated`]: the program's translation, or its replacement's code.
    Own,
    /// [`Shader::quad_translated`].
    Quad,
    /// [`Shader::unreplaced_translated`]: a replaced program's own translation (the
    /// replacement fallback, vodka 490597c).
    Unreplaced,
    /// [`Shader::stock_translated`]: the stock form of a program that fell back from the
    /// translator overhaul.
    Stock,
}

/// The facts [`StageForm::of`] decides from, each read once (typed, for the tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageFacts {
    /// The stage runs the program's quad mask variant.
    pub(crate) quad: bool,
    /// A title program (it has a container): not a stage made here (a raw sibling, the quad
    /// mask stage), whose code is its own and never swapped for the stock form.
    pub(crate) title: bool,
    /// Its code is a replacement's.
    pub(crate) replaced: bool,
    /// The making is the replacement fallback.
    pub(crate) fallback: bool,
    /// The translator overhaul lists the program in this process.
    pub(crate) listed: bool,
    /// It fell back to stock in this run.
    pub(crate) fell_back: bool,
}

/// A stage's form in one making, and whether that form is the overhaul's (a refusal then sends
/// the program back to stock).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StageForm {
    pub(crate) form: Form,
    pub(crate) overhauled: bool,
}

impl StageForm {
    /// Pure. A quad variant keeps its translation and is never counted (no stock twin made here);
    /// a stage made here keeps its own code; a replacement's code is not the overhaul's; the
    /// program's own translation (plain, or the replacement fallback's) is the overhaul's while
    /// the program is listed and has not fallen back, and the stock form once it has.
    pub(crate) const fn of(f: StageFacts) -> Self {
        let (form, overhauled) = if f.quad {
            (Form::Quad, false)
        } else if !f.title || (f.replaced && !f.fallback) {
            (Form::Own, false)
        } else if f.fell_back {
            (Form::Stock, false)
        } else if f.replaced {
            (Form::Unreplaced, f.listed)
        } else {
            (Form::Own, f.listed)
        };
        Self { form, overhauled }
    }

    /// The stage runs a form other than [`Shader::translated`]'s and its quad variant's
    /// (`host::Stage::fallback`).
    pub(crate) const fn fallback(self) -> bool {
        matches!(self.form, Form::Unreplaced | Form::Stock)
    }
}

#[cfg(test)]
#[test]
fn a_stage_form_is_decided_once_from_typed_facts() {
    let f = |quad, title, replaced, fallback, listed, fell_back| {
        StageForm::of(StageFacts { quad, title, replaced, fallback, listed, fell_back })
    };
    let own = |overhauled| StageForm { form: Form::Own, overhauled };
    // Nothing listed (every program today, every NVIDIA run): as before the overhaul.
    assert_eq!(f(false, true, false, false, false, false), own(false));
    assert_eq!(f(false, true, true, true, false, false), StageForm { form: Form::Unreplaced, overhauled: false });
    // Listed, plain: the overhaul's form; fallen back: the stock form.
    assert_eq!(f(false, true, false, false, true, false), own(true));
    assert_eq!(f(false, true, false, true, true, true), StageForm { form: Form::Stock, overhauled: false });
    // A quad variant: its own, never counted.
    assert_eq!(f(true, true, false, false, true, false), StageForm { form: Form::Quad, overhauled: false });
    assert_eq!(f(true, true, false, false, true, true).form, Form::Quad);
    // A replacement runs its replacement (not the overhaul's) outside the replacement fallback.
    assert_eq!(f(false, true, true, false, true, false), own(false));
    assert_eq!(f(false, true, true, false, true, true), own(false));
    // In the replacement fallback a listed program's own translation is the overhaul's (review
    // finding 3), and the stock form once it fell back.
    assert_eq!(f(false, true, true, true, true, false), StageForm { form: Form::Unreplaced, overhauled: true });
    assert_eq!(f(false, true, true, true, true, true), StageForm { form: Form::Stock, overhauled: false });
    // A stage made here (raw sibling, quad mask stage) keeps its code (review finding 8).
    assert_eq!(f(false, false, false, false, true, true), own(false));
    assert_eq!(f(false, false, false, false, true, false), own(false));
    assert!(f(false, true, true, true, true, false).fallback() && f(false, true, false, false, true, true).fallback());
    assert!(!own(true).fallback());
}

impl Shader {
    /// [`Shader::dxil_bytes`] for one making of a pipeline: with `fallback`, a
    /// replaced program's own translation ([`Shader::unreplaced_translated`],
    /// whose code is never let go), as `pipeline::host`'s `stage_translation`
    /// picks it. (2026-12-10, the merge of MiniXS 179d80e, which reads every
    /// stage's code through its slot, with vodka 490597c, which makes a refused
    /// pipeline again from the translations: both kept.)
    /// (Callers outside one pipeline's making pair it with [`Shader::translated`]: it never
    /// reads the overhaul's fallback state; a stage reads its own through [`Shader::dxil_bytes_of`].)
    pub(crate) fn dxil_bytes_for(&self, quad: bool, fallback: bool) -> Option<Arc<[u8]>> {
        if !quad && fallback && self.translated().is_some_and(|t| t.replaced) {
            let t = self.unreplaced_translated()?;
            return t.dxil.lock().unwrap_or_else(|e| e.into_inner()).clone();
        }
        self.dxil_bytes(quad)
    }

    /// The next plan's scale-7 (2026-12-27): which form a stage of this program runs in one
    /// making of a pipeline, with `quad` and `fallback` (the replacement fallback), the
    /// overhaul's state read once here ([`StageForm::of`]): every reader of that making uses this
    /// value alone, so a fallback on another thread cannot mix two forms in one pipeline.
    pub(crate) fn stage_form(&self, quad: bool, fallback: bool) -> StageForm {
        use crate::amd_speed::overhaul_fallback as of;
        // (Fell back first, then listed: listed is fixed for the process.)
        let fell = of::fell_back(&self.hash);
        StageForm::of(StageFacts {
            quad,
            title: self.container_len > 0,
            replaced: self.translated().is_some_and(|t| t.replaced),
            fallback,
            listed: of::listed(&self.hash),
            fell_back: fell,
        })
    }

    /// The translation of `form` ([`StageForm`]).
    pub(crate) fn form_translated(&self, form: Form) -> Option<&Translated> {
        match form {
            Form::Own => self.translated(),
            Form::Quad => self.quad_translated(),
            Form::Unreplaced => self.unreplaced_translated(),
            Form::Stock => self.stock_translated(),
        }
    }

    /// The host code of `form`'s translation, for one making of a pipeline.
    pub(crate) fn dxil_bytes_of(&self, form: Form) -> Option<Arc<[u8]>> {
        match form {
            Form::Own => self.dxil_bytes(false),
            Form::Quad => self.dxil_bytes(true),
            Form::Unreplaced | Form::Stock => {
                let t = self.form_translated(form)?;
                t.dxil.lock().unwrap_or_else(|e| e.into_inner()).clone()
            }
        }
    }

    /// The host code (DXIL) of its translation, or of its quad mask variant
    /// with `quad`, for making a pipeline: the bytes held, or read back from
    /// the shader cache once they were let go ([`shed_dxil`]; they are not
    /// kept again). None if it does not translate, or its code cannot be
    /// read back, which is said (MiniXS 179d80e, 2026-12-10).
    pub(crate) fn dxil_bytes(&self, quad: bool) -> Option<Arc<[u8]>> {
        let t = if quad { self.quad_translated()? } else { self.translated()? };
        if let Some(bytes) = t.dxil.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Some(Arc::clone(bytes));
        }
        let Some(container) = self.load_container_vec() else {
            tracing::warn!(
                stage = self.stage,
                hash = %self.hash,
                quad,
                "shader: its host code was let go and its container cannot be read back (CMAC_SHED_DXIL)"
            );
            return None;
        };
        let reloaded = if quad {
            crate::lmb081::host_shader_quad_masked(&container)
        } else {
            crate::lmb081::host_shader(&container)
        };
        match reloaded {
            Ok(host) => Some(Arc::from(host.dxil)),
            Err(e) => {
                tracing::warn!(
                    stage = self.stage,
                    hash = %self.hash,
                    quad,
                    error = %e,
                    "shader: its host code was let go and could not be read back from the shader cache (CMAC_SHED_DXIL)"
                );
                None
            }
        }
    }

    /// Lets go of the host code this shader's translation holds (its quad
    /// mask variant's with `quad`) where [`Shader::dxil_bytes`] can read the
    /// same bytes back: a program of the title's (it has a container), with
    /// a shader cache on disk, whose code is the translation's and not a
    /// replacement's (a replacement's bytes are not in the cache). The bytes
    /// let go (MiniXS 179d80e, 2026-12-10).
    pub(crate) fn shed_dxil_if_safe(&self, quad: bool) -> Option<u64> {
        if self.container_len == 0 || !shed_dxil_enabled() || !shader_cache_on_disk() {
            return None;
        }
        let slot = if quad { &self.quad } else { &self.translated };
        let t = slot.get()?.as_ref()?;
        if t.replaced {
            return None;
        }
        let taken = t.dxil.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let len = taken.len() as u64;
        KEPT[2].fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        KEPT[3].fetch_sub(len, std::sync::atomic::Ordering::Relaxed);
        Some(len)
    }

    /// The stage of a raw sibling (`raw`, 2026-12-22): `stock`'s program under its name, with `variant` for its
    /// translation, whose code is kept for good (a shader without a container lets nothing go).
    fn raw_sibling(stock: &Shader, mut variant: Translated) -> Arc<Shader> {
        // Never released, as the shared shaders: its translation can be published.
        static KEPT_FOR_GOOD: Mutex<Vec<Arc<Shader>>> = Mutex::new(Vec::new());
        variant.store_dxil();
        let shader = Arc::new(Shader {
            stage: stock.stage,
            hash: stock.hash.clone(),
            container_len: 0,
            #[cfg(feature = "diagnostics")]
            entry_name: stock.entry_name.clone(),
            container: Mutex::new(None),
            persisted: std::sync::atomic::AtomicBool::new(false),
            translated: OnceLock::from(Some(variant)),
            translation: Published::new(hot_flags_cache()),
            unreplaced: OnceLock::new(),
            // (The next plan's scale-7 stock form: made only after an overhaul fallback.)
            stock: OnceLock::new(),
            quad: OnceLock::new(),
            cull: stock.cull,
        });
        KEPT_FOR_GOOD.lock().unwrap_or_else(|e| e.into_inner()).push(shader.clone());
        shader
    }

    #[cfg(test)]
    pub(super) fn for_test(stage: &'static str, hash: &str) -> Self {
        Self {
            stage,
            hash: hash.to_owned(),
            container_len: 0,
            #[cfg(feature = "diagnostics")]
            entry_name: None,
            container: Mutex::new(None),
            persisted: std::sync::atomic::AtomicBool::new(false),
            translated: OnceLock::new(),
            // (A test's shader is not in `SHADERS`: never published.)
            translation: Published::new(false),
            // (Made only after a refusal: vodka 490597c, 2026-12-10.)
            unreplaced: OnceLock::new(),
            // (The next plan's scale-7 stock form: made only after an overhaul fallback.)
            stock: OnceLock::new(),
            quad: OnceLock::new(),
            // (`CMAC_CULL_FIRST`'s mark: none in tests; 2026-12-10.)
            cull: false,
        }
    }

    pub(crate) fn container_len(&self) -> usize {
        self.container_len
    }

    #[cfg(feature = "diagnostics")]
    pub(crate) fn entry_name(&self) -> Option<&str> {
        self.entry_name.as_deref()
    }

    pub(super) fn container_guard(&self) -> std::sync::MutexGuard<'_, Option<Vec<u8>>> {
        self.container.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn with_container<R>(&self, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
        {
            let guard = self.container_guard();
            if let Some(bytes) = guard.as_deref() {
                return Some(f(bytes));
            }
        }
        // (Timed: a measurement, 2026-12-18.)
        let since = std::time::Instant::now();
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Container);
        let reloaded = created::load_shader_bytes(&self.hash);
        drop(timed);
        read_back(since);
        Some(f(&reloaded?))
    }

    fn load_container_vec(&self) -> Option<Vec<u8>> {
        {
            let guard = self.container_guard();
            if let Some(bytes) = guard.as_ref() {
                return Some(bytes.clone());
            }
        }
        // (Timed: a measurement, 2026-12-18.)
        let since = std::time::Instant::now();
        let timed = crate::thinhitch::part(crate::thinhitch::Part::Container);
        let reloaded = created::load_shader_bytes(&self.hash);
        drop(timed);
        read_back(since);
        reloaded
    }

    /// Marks this shader as persisted on disk in `created-shaders.bin` and
    /// releases retained container bytes if primary translation has finished.
    pub(crate) fn mark_persisted(&self) {
        self.persisted.store(true, std::sync::atomic::Ordering::SeqCst);
        self.try_release_container();
    }

    fn try_release_container(&self) {
        std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
        if !self.persisted.load(std::sync::atomic::Ordering::Acquire) || self.translated.get().is_none() {
            return;
        }
        let taken = self.container_guard().take();
        if let Some(bytes) = taken {
            KEPT[0].fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            KEPT[1].fetch_sub(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
            // This thread's share too, for the tests (2026-12-10).
            #[cfg(test)]
            kept_here_add(-1, bytes.len());
        }
    }

    /// The translation, made on first use; a shader that does not
    /// translate is logged once. Once made, a shared shader's is read
    /// through one pointer ([`Published`]; vodka 0.8.1 8af762a, 2026-12-20).
    #[inline(always)]
    pub(crate) fn translated(&self) -> Option<&Translated> {
        if let Some(t) = self.translation.get() {
            return t.as_ref();
        }
        let out = self.translated_cell();
        if let Some(result) = self.translated.get() {
            // SAFETY: only `shader_hashed` enables publication, and
            // `SHADERS` keeps that `Arc` for good; the cell is never emptied.
            unsafe { self.translation.publish(result) };
        }
        out
    }

    #[cold]
    #[inline(never)]
    fn translated_cell(&self) -> Option<&Translated> {
        let out = timed(
            &self.translated,
            || {
                let Some(container) = self.load_container_vec() else {
                    tracing::warn!(
                        stage = self.stage,
                        hash = %self.hash,
                        "shader: container bytes unavailable for translation"
                    );
                    return None;
                };
                let zone = cmac_tracy::zone!("shader translation", "{} {}", self.stage, self.hash);
                // From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b (mihalij, ExzoTikStyle, vanya890): a translator panic is caught and the shader taken as untranslated, so a pipeline worker is not lost (2026-12-12, round 8).
                let mut done = catch_translation(self.stage, &self.hash, false, || translate(&container, false));
                drop(zone);
                // A program that does not translate, with a replacement whose interface is made
                // from the console layout (`shader_replace::without_translation`).
                let mut without = false;
                if let Err(e) = &done
                    && let Some(t) = untranslated(&container, &self.hash, self.stage)
                {
                    tracing::debug!(
                        stage = self.stage,
                        hash = %self.hash,
                        error = %e,
                        "shader: does not translate, its replacement is used without a translation"
                    );
                    done = Ok(t);
                    without = true;
                }
                // `CMAC_SHADER_SAVE=<dir>`: each shader as the title gave it (`.cdxil`) and as
                // translated (`.dxil`), by the hash crash reports name it with; and (2026-12-23,
                // the learning plan's Phase 0 shader room) the translation's interface
                // (`.iface.txt`, [`shader_save::interface`]): its root views, the constant views it
                // reads and its group size, for the offline room and branch scans.
                if let Some(dir) = shader_save::dir() {
                    let stem = shader_save::stem(&self.hash, self.stage);
                    shader_save::write(dir, &format!("{stem}.cdxil"), &container);
                    if let Ok(t) = &done {
                        shader_save::write(dir, &format!("{stem}.dxil"), &t.host.dxil);
                        let text = shader_save::interface(&t.host, t.threads, without);
                        shader_save::write(dir, &format!("{stem}.iface.txt"), text.as_bytes());
                    }
                }
                // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 16cf2f1 (2026-12-10): a program
                // translated with screen effects left out (`shader_cache::postfx_strips`, the
                // screen effect rows) keeps that translation, as a replacement was written from
                // the translation with them (a gradient left out of the local-exposure grid and
                // not of the composite shows blocks the grid's size). One that does not
                // translate and comes with its own interface (`without`) is still the
                // replacement's, as it was. Nothing changes with every effect kept.
                let stripped = !without
                    && done.is_ok()
                    && crate::shader_cache::postfx_strips(&container).any()
                    && crate::shader_replace::has(&self.hash, self.stage);
                if stripped {
                    tracing::info!(
                        stage = self.stage,
                        hash = %self.hash,
                        "shader replacement not used: screen effects are left out of this program, \
                         its replacement has them; the translation without them is used"
                    );
                }
                // Our own code for the program in place of the translation's, its bindings the
                // translation's (`shader_replace`); after the save, which keeps the translator's
                // output.
                match &mut done {
                    Ok(_) if stripped => {}
                    Ok(t) => {
                        let applied = crate::shader_replace::apply(&self.hash, self.stage, &mut t.host);
                        t.replaced = applied.is_some();
                        // `CMAC_SHADER_SAVE`: the code the pipeline is really made from, where a
                        // replacement took the translation's place (2026-12-23, Phase 0).
                        if t.replaced
                            && let Some(dir) = shader_save::dir()
                        {
                            let stem = shader_save::stem(&self.hash, self.stage);
                            shader_save::write(dir, &format!("{stem}.replaced.dxil"), &t.host.dxil);
                        }
                        if without && applied.is_none() {
                            done = Err("it does not translate, and its replacement was refused".to_owned());
                        }
                    }
                    Err(_) => crate::shader_replace::untranslated(&self.hash, self.stage),
                }
                if let Ok(t) = &mut done {
                    crate::halves::translated(&self.hash, self.stage, &t.host);
                    // 2026-12-25 (the cut plan's X12 T6): a mesh program's output sites, on an AMD card, of
                    // the translator's own code (not a replacement's).
                    if self.stage == "mesh" && !t.replaced && crate::hwinfo::amd_card() {
                        crate::meshsites::note(&self.hash, &t.host.dxil, console_vgprs(&container));
                    }
                    #[cfg(feature = "diagnostics")]
                    if let [made, left] = t.host.lds_meetings
                        && made + left > 0
                    {
                        use std::sync::atomic::Ordering::Relaxed;
                        LDS_MEETINGS[0].fetch_add(1, Relaxed);
                        LDS_MEETINGS[1].fetch_add(u64::from(made), Relaxed);
                        LDS_MEETINGS[2].fetch_add(u64::from(left), Relaxed);
                        tracing::debug!(
                            hash = %self.hash,
                            made,
                            left,
                            "console waves in two host waves: LDS meetings made, and left out where no LDS write lies \
                             since they met"
                        );
                    }
                    // Its host code goes into the slot it can be let go from, counted
                    // there as it was here (`CMAC_SHED_DXIL`; MiniXS 179d80e, 2026-12-10).
                    t.store_dxil();
                }
                match &done {
                    Ok(t) => tracing::trace!(
                        stage = self.stage,
                        hash = %self.hash,
                        user_data = t.host.user_data.len(),
                        samplers = t.host.samplers.len(),
                        "shader: translated"
                    ),
                    // One of the title's known ones (#81): counted, and said in one line for all.
                    Err(e) if known::harmless(self.stage, &self.hash, e) => {
                        tracing::debug!(
                            stage = self.stage,
                            hash = %self.hash,
                            error = %e,
                            "shader: does not translate, its pipelines' draws are dropped (known, harmless, see #81)"
                        );
                        known::met();
                    }
                    Err(e) => tracing::warn!(
                        stage = self.stage,
                        hash = %self.hash,
                        error = %e,
                        "shader: does not translate, its pipelines' draws are dropped"
                    ),
                }
                if let Some(e) = cmac_shader::emit::live_quads_fell_back() {
                    tracing::debug!(
                        hash = %self.hash,
                        error = %e,
                        "killed lanes: leave at the kill in this program, which does not translate with them going on \
                         with their quad"
                    );
                }
                #[cfg(feature = "diagnostics")]
                if done.is_ok() && self.stage == "pixel" {
                    let kills = cmac_shader::emit::live_quad_kills(&container);
                    if kills > 0 {
                        use std::sync::atomic::Ordering::Relaxed;
                        LIVE_QUADS[0].fetch_add(1, Relaxed);
                        LIVE_QUADS[1].fetch_add(kills as u64, Relaxed);
                        tracing::trace!(hash = %self.hash, kills, "killed lanes go on with their quad");
                    }
                }
                #[cfg(feature = "diagnostics")]
                if done.is_ok() {
                    use std::sync::atomic::Ordering::Relaxed;
                    for (k, n) in cmac_shader::emit::lane_reads(&container).into_iter().enumerate() {
                        if n > 0 {
                            LANE_READS[2 * k].fetch_add(1, Relaxed);
                            LANE_READS[2 * k + 1].fetch_add(n as u64, Relaxed);
                        }
                    }
                }
                done.ok()
            },
        );
        self.try_release_container();
        out
    }

    /// The translation of the console program alone, without its
    /// replacement (`crate::shader_replace`), made on first use: what a
    /// pipeline is made from once more when the host refused it with the
    /// replacement (`host::HostPipeline::new`, `CMAC_REPLACE_FALLBACK`). A
    /// replacement of another build of the layer or of a foreign pack can ask
    /// for a root signature or bindings this host refuses (0x80070057), and
    /// every draw of its pipelines was dropped: a black world. None where the
    /// program does not translate (a replacement with an interface of its
    /// own has nothing to fall back to). From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) 490597c, ported 2026-12-10; here the container is
    /// read back from the created-shaders file when it was let go.
    pub(crate) fn unreplaced_translated(&self) -> Option<&Translated> {
        timed(&self.unreplaced, || self.own_translation(false))
    }

    /// The next plan's scale-7 (2026-12-27): the program's own translation made after it fell
    /// back from the translator overhaul (`amd_speed::overhaul_fallback`), so the stock form
    /// under the stock key, whatever [`Shader::translated`] or [`Shader::unreplaced_translated`]
    /// were made as while it was armed. Made on first use, which is only by a pipeline's stage
    /// whose [`StageForm`] is [`Form::Stock`] (read after the fallback).
    pub(crate) fn stock_translated(&self) -> Option<&Translated> {
        timed(&self.stock, || self.own_translation(true).map(Box::new)).map(|t| &**t)
    }

    /// The program's own translation (no replacement, no quad mask), for
    /// [`Shader::unreplaced_translated`] and (`stock`) [`Shader::stock_translated`]; its code is
    /// never let go.
    fn own_translation(&self, stock: bool) -> Option<Translated> {
        let what = if stock { "the stock form after the overhaul's fallback" } else { "the translation without its replacement" };
        let Some(container) = self.load_container_vec() else {
            tracing::warn!(stage = self.stage, hash = %self.hash, "shader: container bytes unavailable for {what}");
            return None;
        };
        let zone = cmac_tracy::zone!("shader translation (own form)", "{} {} {}", self.stage, self.hash, stock);
        // (LarpCity #1586 cf0996a2b: a panic caught, 2026-12-12, round 8.)
        let done = catch_translation(self.stage, &self.hash, false, || translate(&container, false));
        drop(zone);
        match done {
            Ok(mut t) => {
                // Counted and noted as the first translation is.
                crate::halves::translated(&self.hash, self.stage, &t.host);
                // Its host code into its slot, counted there (2026-12-10, the merge of
                // MiniXS 179d80e with vodka 490597c): a pipeline made again from it reads it
                // through `dxil_bytes_of`. Nothing lets this one go.
                t.store_dxil();
                Some(t)
            }
            Err(e) => {
                tracing::warn!(
                    stage = self.stage,
                    hash = %self.hash,
                    error = %e,
                    "shader: {what} does not translate, nothing to fall back to"
                );
                None
            }
        }
    }

    /// A pixel program's quad mask variant, made on first use: its translation
    /// that begins by killing the pixels the draw's quad sample mask leaves out
    /// and is depth-tested after it runs
    /// (`cmac_shader::emit::translate_quad_masked`). None for other stages, for
    /// a program that does not translate, and for one whose code is a
    /// replacement's (a replacement has no variant): its draws with a quad
    /// sample mask are drawn whole. Each is said once.
    pub(crate) fn quad_translated(&self) -> Option<&Translated> {
        timed(
            &self.quad,
            || {
                // 2026-12-20: a replaced pixel program's too, from the program's own code (the
                // container), as an unreplaced one's: a stage keeps the translation it was made
                // from (`pipeline::host::Stage::translated`, as `CMAC_REPLACE_FALLBACK` does).
                // Without it, tequila's g-buffer and foliage replacements drew the title's quad
                // masked draws whole: blocky light under a uv lamp in a southside house.
                if self.stage != "pixel" {
                    return None;
                }
                let Some(container) = self.load_container_vec() else {
                    tracing::warn!(
                        hash = %self.hash,
                        "quad mask variant: container bytes unavailable"
                    );
                    return None;
                };
                let zone = cmac_tracy::zone!("shader translation (quad mask variant)", "{}", self.hash);
                // (LarpCity #1586 cf0996a2b: a panic caught, 2026-12-12, round 8.)
                let done = catch_translation(self.stage, &self.hash, true, || translate(&container, true));
                drop(zone);
                match done {
                    // (`mut`: its host code goes into its slot below; MiniXS 179d80e, 2026-12-10.)
                    Ok(mut t) => {
                        let first = depth_first(&container);
                        let stores = t.stores || t.stores_images;
                        tracing::trace!(
                            hash = %self.hash,
                            depth_tested_first_on_the_console = first,
                            stores,
                            "quad mask variant: translated"
                        );
                        #[cfg(feature = "diagnostics")]
                        crate::draw::quad_variant_translated(first, stores);
                        // (2026-12-25, `CMAC_SHADER_SAVE`, the cut plan's G-P7-I2: the code its quad masked
                        // draws really run, beside the plain translation's.)
                        if let Some(dir) = shader_save::dir() {
                            let stem = shader_save::stem(&self.hash, self.stage);
                            shader_save::write(dir, &format!("{stem}.quad.dxil"), &t.host.dxil);
                            let text = shader_save::interface(&t.host, t.threads, false);
                            shader_save::write(dir, &format!("{stem}.quad.iface.txt"), text.as_bytes());
                        }
                        t.store_dxil();
                        Some(t)
                    }
                    Err(e) => {
                        tracing::warn!(
                            hash = %self.hash,
                            error = %e,
                            "quad mask variant: does not translate, draws with a quad sample mask are drawn whole"
                        );
                        None
                    }
                }
            },
        )
    }
}

/// The time taken to have a shader's translation (or its quad mask
/// variant's), in ns since the start: by the thread that made it (with the
/// cache's read and the console program's parse; a variant's includes its
/// program's translation where that was made for it), and by threads that
/// waited for another's to be made. Read by the "host pipelines: all made" line.
pub(crate) static TRANSLATION_NS: [std::sync::atomic::AtomicU64; 2] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// `cell`'s translation, made by `init` on first use, its time counted in
/// [`TRANSLATION_NS`] unless it was there already.
fn timed<T>(cell: &OnceLock<Option<T>>, init: impl FnOnce() -> Option<T>) -> Option<&T> {
    if let Some(t) = cell.get() {
        return t.as_ref();
    }
    let began = std::time::Instant::now();
    let mut made_here = false;
    let t = cell.get_or_init(|| {
        made_here = true;
        init()
    });
    let ns = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
    TRANSLATION_NS[usize::from(!made_here)].fetch_add(ns, std::sync::atomic::Ordering::Relaxed);
    // (2026-12-12: counted for the launcher's time left, [`FIRST_TRANSLATIONS`].)
    if made_here {
        FIRST_TRANSLATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    t.as_ref()
}

/// The translations made in this run, each the first of its kind for its shader (its own, its quad mask
/// variant's, its translation without a replacement), from the cache on disk or translated anew.
///
/// 2026-12-12, for the launcher's time left (`make::preload_shaders`; the user: (words left out)
/// 
///): after a new translator every shader is translated again, the first time a pipeline uses it, so the
/// first pipelines of a list, which bring most of its shaders, are slow and the rest fast. Counted, the
/// shaders still to translate tell the launcher how much of the slow part is left.
pub(crate) static FIRST_TRANSLATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the console depth-tests the pixel program of `container` before it
/// runs (its depth control's test-before-the-program bit, 12, with no depth,
/// stencil or coverage export, bits 0 to 2 and 8). For the diagnostics'
/// counts: the translation declares such a program early depth and stencil
/// to the host unless its outputs' kinds forbid it (`cmac_shader`
/// `lower::early_depth`), and its quad mask variant does not.
fn depth_first(container: &[u8]) -> bool {
    use cmac_shader::{Container, FourCC, HwStage, native::StageIo};
    let Some(programs) = Container::parse(container)
        .ok()
        .and_then(|c| cmac_shader::native_programs(c.part(FourCC::DXIL)?.data).ok())
    else {
        return false;
    };
    programs.iter().any(|p| {
        matches!((p.stage, &p.io), (HwStage::Ps, StageIo::Ps { db_shader_control, .. })
            if db_shader_control & 1 << 12 != 0 && db_shader_control & (0b111 | 1 << 8) == 0)
    })
}

/// The pixel stage of the quad mask variant of a pipeline that has none, for
/// its first stage `first` (`cmac_shader::emit::quad_mask_ps`): it reads
/// nothing of the title's and stores nothing.
pub(crate) fn quad_mask_stage(first: &Shader) -> Option<Arc<Shader>> {
    // The first stage's code through its slot: held, or read back once let
    // go (`CMAC_SHED_DXIL`; MiniXS 179d80e, 2026-12-10).
    let first_dxil = first.dxil_bytes(false)?;
    let mut host = match cmac_shader::emit::quad_mask_ps(&first_dxil) {
        Ok(host) => host,
        Err(e) => {
            tracing::warn!(first = %first.hash, error = %e, "quad mask variant: no pixel stage made");
            return None;
        }
    };
    // This stage has no container to read its code back from: it keeps it
    // (`shed_dxil_if_safe` passes over a shader without a container).
    let dxil: Arc<[u8]> = Arc::from(std::mem::take(&mut host.dxil));
    let translated = OnceLock::new();
    let _ = translated.set(Some(Translated {
        host,
        used: Vec::new(),
        stores: false,
        stores_by_address: false,
        stores_images: false,
        picks_views: None,
        threads: None,
        replaced: false,
        vodka: None,
        lmb: None,
        dxil: Mutex::new(Some(dxil)),
    }));
    Some(Arc::new(Shader {
        stage: "pixel",
        // (not a program's hash: nothing is found by it)
        hash: format!("{}-quad-mask", first.hash),
        container_len: 0,
        #[cfg(feature = "diagnostics")]
        entry_name: None,
        container: Mutex::new(None),
        persisted: std::sync::atomic::AtomicBool::new(true),
        translated,
        // (A standalone stage can move: never published, 8af762a.)
        translation: Published::new(false),
        // (Ours, never replaced: no fallback; vodka 490597c, 2026-12-10.)
        unreplaced: OnceLock::new(),
        // (The next plan's scale-7 stock form: made only after an overhaul fallback.)
        stock: OnceLock::new(),
        quad: OnceLock::new(),
        // (Ours, not the title's: not in its culling chain; 2026-12-10.)
        cull: false,
    }))
}

/// For a program that does not translate, what its replacement binds when
/// the folder has one with an interface (`shader_replace::without_translation`),
/// and the console resources its code reads, as [`translate`] gives them.
fn untranslated(container: &[u8], hash: &str, stage: &str) -> Option<Translated> {
    use cmac_shader::{Container, FourCC};
    let c = Container::parse(container).ok()?;
    let programs = cmac_shader::native_programs(c.part(FourCC::DXIL)?.data).ok()?;
    use cmac_shader::HwStage;
    let native = programs.iter().find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs))?;
    let host = crate::shader_replace::without_translation(hash, stage, native)?;
    Some(native_half(host, programs))
}

// From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b (mihalij, ExzoTikStyle, vanya890): a translation that
// panics is logged and taken as failed instead of unwinding through a pipeline worker (2026-12-12, round 8).
fn catch_translation<T>(
    stage: &str,
    hash: &str,
    quad_masked: bool,
    translate: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(translate)) {
        Ok(result) => result,
        Err(_) => {
            tracing::error!(stage, hash, quad_masked, "shader: translation panicked");
            Err("shader translation panicked".to_owned())
        }
    }
}

/// The translation of `container`, or with `quad_masked` its quad mask variant
/// (`cmac_shader::emit::translate_quad_masked`).
fn translate(container: &[u8], quad_masked: bool) -> Result<Translated, String> {
    translation_of(container, |container| {
        if quad_masked { crate::lmb081::host_shader_quad_masked(container) } else { crate::lmb081::host_shader(container) }
    })
}

/// The translation of `container` that `host_shader` makes of it, with what the console programs in it say
/// (`raw`'s siblings beside [`translate`], 2026-12-22).
fn translation_of(
    container: &[u8],
    host_shader: impl FnOnce(&[u8]) -> Result<cmac_shader::emit::HostShader, String>,
) -> Result<Translated, String> {
    use cmac_shader::{Container, FourCC};
    // The translation depends on it (a view index past a capped heap).
    crate::descriptor::host::probe_view_limit();
    crate::lmb081::say();
    // Speed plan sc-gpu-24 (`CMAC_AMD_RULES_MEMO`, an AMD card, off by default): this decode is
    // timed and served to the translator's own decodes of these bytes (the cache key's rules
    // digest, a fresh translation); the same program, so the same key and translation. Off: as it was.
    let memo = crate::amd_speed::translator_pipeline::rules_memo_on();
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let programs = match c.part(FourCC::DXIL) {
        Some(part) => crate::amd_speed::translator_pipeline::native_programs(part.data, memo).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let host = if memo {
        crate::amd_speed::translator_pipeline::rules_memo(c.raw, &programs, || host_shader(container))
    } else {
        host_shader(container)
    };
    Ok(native_half(host?, programs))
}

/// 2026-12-25 (the cut plan's X12 T6). The VGPRs the console code of `container`'s mesh (else first)
/// program uses, by its native record (0 not read): beside the mesh output sites (`crate::meshsites`).
fn console_vgprs(container: &[u8]) -> u16 {
    use cmac_shader::{Container, FourCC, HwStage};
    let Some(programs) = Container::parse(container)
        .ok()
        .and_then(|c| c.part(FourCC::DXIL).and_then(|p| cmac_shader::native_programs(p.data).ok()))
    else {
        return 0;
    };
    programs.iter().find(|p| p.stage == HwStage::Ms).or(programs.first()).map_or(0, |p| p.vgprs)
}

/// [`Translated`] of `host` and the console programs of its container.
fn native_half(host: cmac_shader::emit::HostShader, programs: Vec<cmac_shader::NativeProgram>) -> Translated {
    use cmac_shader::HwStage;
    let stores = programs.is_empty() || programs.iter().any(stores);
    let stores_by_address = programs.is_empty() || programs.iter().any(stores_by_address);
    let stores_images = programs.is_empty() || programs.iter().any(stores_images);
    let some = host.slot_views.iter().any(|v| v.1 == cmac_shader::emit::EVERY_ENTRY);
    use crate::tune::check::{Unchecked, sites};
    let picks_views = match programs.is_empty() {
        true => Some(sites::Picks { why: Unchecked::NotDecoded, how: "no code".to_owned(), through: crate::same::Picked::Any }),
        false => programs
            .iter()
            .filter(|p| (some || reads_heap(p)) && self::stores(p))
            .filter_map(sites::stores_to_picked)
            .max_by_key(|picks| picks.through),
    }
    .map(Arc::new);
    let threads = programs.iter().find_map(|p| match p.io {
        cmac_shader::native::StageIo::Cs(cs) => Some(cs.threads),
        _ => None,
    });
    let used = programs
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs
            )
        })
        .map(|p| p.used)
        .unwrap_or_default();
    // (2026-12-18: by the host code while the record still has it, `crate::vodka077::more_of`.)
    let vodka = crate::vodka077::more_of(&host.dxil);
    // (2026-12-22: and this by the record, `crate::lmb081::more_of`.)
    let lmb = crate::lmb081::more_of(&host);
    // (`dxil`: filled when the translation is kept, `Translated::store_dxil`; MiniXS 179d80e, 2026-12-10.)
    Translated {
        host,
        used,
        stores,
        stores_by_address,
        stores_images,
        picks_views,
        threads,
        replaced: false,
        vodka,
        lmb,
        dxil: Mutex::new(None),
    }
}

/// The console's ray-tracing structure builder (the console's ray-tracing structure builder DLL; its programs are the
/// ones with a spilled user-data table) never runs: its calls are answered by host structures
/// (`crate::bvh`), so its stages are dispatched only when those calls are not hooked. Its
/// pipelines are created by the DLL as any other; none gets a host pipeline, and a dispatch of
/// one is dropped (`draw.rs`).
/// Whether `shaders` are a pipeline of the structure builder.
fn of_builder(shaders: &[Arc<Shader>]) -> bool {
    use cmac_shader::{Container, FourCC};
    let [shader] = shaders else { return false };
    if shader.stage != "compute" {
        return false;
    }
    shader
        .with_container(|bytes| {
            let Ok(c) = Container::parse(bytes) else {
                return false;
            };
            c.part(FourCC::DXIL)
                .and_then(|part| cmac_shader::native_programs(part.data).ok())
                .is_some_and(|programs| programs.iter().any(cmac_shader::spill::is_spilled))
        })
        .unwrap_or(false)
}

/// Whether the title's pipeline `this` is one of the structure builder's.
pub(crate) fn is_builder(this: This) -> bool {
    !this.is_null() && pipeline(this).builder
}

/// Whether a console program can store to buffer memory: it has a buffer,
/// typed-buffer, scalar-memory, flat or global store or atomic, or code
/// that is not all known (an instruction of those kinds outside our table,
/// an indirect jump, code that does not decode). Stores to textures
/// (image instructions) and to the program's own scratch memory do not
/// count: neither reaches a buffer's host copy. After upstream #413,
/// which leaves scalar-memory stores out and counts image stores.
fn stores(program: &cmac_shader::NativeProgram) -> bool {
    use cmac_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        let name = i.name();
        match i.encoding {
            Encoding::Mubuf
            | Encoding::Mtbuf
            | Encoding::Smem
            | Encoding::Flat
            | Encoding::Global => name.is_none_or(|n| {
                (n.contains("store") || n.contains("atomic")) && !n.contains("scratch")
            }),
            Encoding::Sop1 => name.is_none_or(|n| matches!(n, "s_setpc_b64" | "s_swappc_b64")),
            _ => false,
        }
    })
}

/// Whether a console program can store to a texture through unordered
/// access: an image store or atomic, or code that does not decode. With
/// [`stores`] these are all of a program's unordered-access writes.
fn stores_images(program: &cmac_shader::NativeProgram) -> bool {
    use cmac_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        matches!(i.encoding, Encoding::Mimg) && i.name().is_none_or(|n| n.contains("store") || n.contains("atomic"))
    })
}

/// Whether a console program can store through a raw address (title
/// memory by address, `memory.rs`): a flat, global or scalar-memory store
/// or atomic, or code that is not all known. A program that reads by
/// address and stores only through its views writes no copy of title
/// memory by address.
fn stores_by_address(program: &cmac_shader::NativeProgram) -> bool {
    use cmac_shader::gfx10::{Encoding, decode};
    let Ok(code) = decode(&program.code) else {
        return true;
    };
    code.iter().any(|i| {
        let name = i.name();
        match i.encoding {
            Encoding::Smem | Encoding::Flat | Encoding::Global => {
                name.is_none_or(|n| (n.contains("store") || n.contains("atomic")) && !n.contains("scratch"))
            }
            Encoding::Sop1 => name.is_none_or(|n| matches!(n, "s_setpc_b64" | "s_swappc_b64")),
            _ => false,
        }
    })
}

/// Whether a console program is given the view heap ([`cmac_shader::RootType::ResourceHeap`]
/// in its layout): it can read a view's record at a place it computes, which
/// no table of its bind names. Without it every record it reads is one of its
/// tables', or it builds one around an address. Ours, 2026-12-25
/// (`CMAC_HEAP_SAME`, `CMAC_OBJECT_SAME`).
fn reads_heap(program: &cmac_shader::NativeProgram) -> bool {
    program.layout.iter().any(|p| p.root == cmac_shader::RootType::ResourceHeap)
}

#[repr(C)]
struct Pipeline {
    object: Object,
    packet: [u32; 8],
    /// Each used stage's container.
    shaders: Vec<Arc<Shader>>,
    /// Whether a list has bound it yet (its shaders are logged then).
    bound: std::sync::atomic::AtomicBool,
    /// What its host pipeline is made from, and the host pipeline once made
    /// (by a worker: the title may release the pipeline meanwhile).
    host: Arc<make::Pending>,
    /// Its quad mask variant's ([`quad_pipeline`]): the one queued at the
    /// start if the list had it (`make::listed`), else queued when a draw
    /// first asks for it.
    quad: OnceLock<Arc<make::Pending>>,
    /// Its program is the title's checkerboard one for the sun's shadows: the one with every pixel runs in its place ([`full_sun`]).
    half_sun: bool,
    /// One of the ray-tracing structure builder's ([`of_builder`]): never made nor run.
    builder: bool,
}
const _: () = assert!(offset_of!(Pipeline, packet) == 0x10);

/// The sun's shadows with every pixel computed (`CMAC_FULL_SUN_SHADOWS`, on
/// unless `0`; 2026-12-26).
///
/// The title has two programs for them, made in every run. The one it runs,
/// `CS_ShadowRenderTiledCascadesCB`, computes every second pixel, as on a
/// checkerboard, and gives the pixel beside it the same value where their
/// depths are alike. The soft edge of such a shadow is a few samples a pixel
/// turned by a noise, which the upscaler joins over frames as long as each
/// pixel's noise is its own; given in pairs it can come out as streaks and
/// grain that follow the camera. The other, `CS_ShadowRenderTiledCascades`,
/// computes every pixel. (It is not what a player saw as "the shadows build as
/// I drive": that is the step from the first shadow map to the next, the same
/// with both programs.) Both read the same
/// tables under the same root signature, a thread group for each tile of the
/// same lists. While it is not made, the title's own choice runs.
///
/// From Yotikz (Kosko4578/yotikz, GPL-3.0-or-later, `2759c07`),
/// `crates/yotikz-gpu/src/pipeline.rs` `HALF_SHADOWS`, `FULL_SHADOWS`, which
/// measured the same card time for both on an RTX 4060; here, by turns within one
/// flight (`crate::turns`) on an RTX 5070 Ti, a frame took as long with either, to
/// four hundredths of a millisecond.
mod full_sun {
    use super::{Arc, OnceLock, Shader, host, make};

    const HALF: &str = "be6ce5d849d51127";
    const FULL: &str = "191ecaed66eea3b1";

    #[derive(Debug, PartialEq, Eq)]
    enum Kind {
        Half,
        Full,
        Other,
    }

    /// Which of the two a pipeline of this one program is.
    fn kind(stage: &str, hash: &str) -> Kind {
        match (stage, hash) {
            ("compute", HALF) => Kind::Half,
            ("compute", FULL) => Kind::Full,
            _ => Kind::Other,
        }
    }

    /// What the full program's host pipeline is made from, once the title has created it.
    static MADE_FROM: OnceLock<Arc<make::Pending>> = OnceLock::new();

    fn on(value: Option<&str>) -> bool {
        !value.map(str::trim).is_some_and(|v| ["0", "off", "false", "no"].iter().any(|o| v.eq_ignore_ascii_case(o)))
    }

    fn asked() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| on(std::env::var("CMAC_FULL_SUN_SHADOWS").ok().as_deref()))
    }

    /// Whether a pipeline of these programs is the half one, to be stood in
    /// for; keeps the full one's as it comes by.
    pub(super) fn created(shaders: &[Arc<Shader>], host: &Arc<make::Pending>) -> bool {
        let [only] = shaders else { return false };
        match kind(only.stage, &only.hash) {
            Kind::Half => asked(),
            Kind::Full => {
                if asked() {
                    let _ = MADE_FROM.set(host.clone());
                }
                false
            }
            Kind::Other => false,
        }
    }

    /// The full program's host pipeline, once made; queued until then.
    pub(super) fn instead<'a>() -> Option<&'a host::HostPipeline> {
        let from = MADE_FROM.get().filter(|_| !crate::turns::on(crate::turns::Way::HalfSun))?;
        if make::peek(from).is_none() {
            make::hint(from);
            return None;
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::info!("sun shadows: every pixel computed, not a checkerboard (CMAC_FULL_SUN_SHADOWS)"));
        make::ready(from)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_two_programs_of_the_suns_shadows_are_meant() {
            assert_eq!(kind("compute", "be6ce5d849d51127"), Kind::Half);
            assert_eq!(kind("compute", "191ecaed66eea3b1"), Kind::Full);
            // The see-through ones' checkerboard stays the title's.
            assert_eq!(kind("compute", "922e1d0ee1e19a85"), Kind::Other);
            assert_eq!(kind("pixel", "be6ce5d849d51127"), Kind::Other);
        }

        #[test]
        fn every_pixel_unless_told_off() {
            for value in [None, Some(""), Some("1"), Some("on")] {
                assert!(on(value), "{value:?}");
            }
            for value in ["0", " Off ", "false", "no"] {
                assert!(!on(Some(value)), "{value}");
            }
        }

        /// No full program there: the title's own runs.
        #[test]
        fn without_the_full_program_nothing_stands_in() {
            assert!(MADE_FROM.get().is_none() && instead().is_none());
        }
    }
}

/// Stage names, in description order.
const GRAPHICS_STAGES: [&str; 5] = ["vertex", "pixel", "domain", "hull", "geometry"];

fn pipeline<'a>(this: This) -> &'a Pipeline {
    // SAFETY: the title passes one of our pipelines.
    unsafe { &*this.cast::<Pipeline>() }
}

/// List method: logs each pipeline's shaders the first time a list binds
/// it, so a run lists the shaders its frames need first.
pub(crate) fn bound(this: This) {
    if this.is_null() {
        return;
    }
    let p = pipeline(this);
    // Rev 5, 2026-12-15. From vodka v0.7.5 (926b76c, GPL-3.0-or-later,
    // pipeline.rs::bound). Avoid a write to the shared cache line on later
    // binds. The atomic exchange still elects exactly one first caller.
    use std::sync::atomic::Ordering::Relaxed;
    if (crate::rev5::pso() && p.bound.load(Relaxed)) || p.bound.swap(true, Relaxed) {
        return;
    }
    let frame = crate::frame::current();
    for shader in &p.shaders {
        tracing::trace!(pipeline = ?this, frame, stage = shader.stage, size = shader.container_len(), hash = %shader.hash, "pipeline: first bind");
    }
}

/// Rev 5, 2026-12-15. A deferred recording can name a pipeline before its
/// translation needs it. Pass only an owned pending object to the existing
/// queue. Reset can also supply null or a placeholder with a different table.
pub(crate) fn hint(this: This) {
    // SAFETY: the recorder holds a reference to the supplied object.
    if this.is_null() || unsafe { (*this).table() } != FUNCTIONS.0.as_ptr() {
        return;
    }
    let p = pipeline(this);
    if !p.bound.load(std::sync::atomic::Ordering::Relaxed) && !p.builder {
        make::hint(&p.host);
    }
}

/// The host pipeline of a title pipeline; `None` if one of its shaders does
/// not translate, the host refuses it, or it is still being made (its first
/// use starts that, see [`make`]).
/// 2026-12-20. A process-local id for a host pipeline's name, for a list's
/// reports: the name's address, a key only, never read through or kept on
/// disk. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 8af762a.
#[inline(always)]
pub(crate) fn pipeline_id(name: &Arc<str>) -> u64 {
    name.as_ptr() as u64
}

/// The name of [`pipeline_id`] `id`, looked up only for a report; `None`
/// when its pipeline is gone or the index is busy (from 8af762a).
pub(crate) fn pipeline_name(id: u64) -> Option<Arc<str>> {
    make::pipeline_name(id)
}

pub(crate) fn host_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    let p = pipeline(this);
    if p.half_sun
        && let Some(full) = full_sun::instead()
    {
        return Some(full);
    }
    make::ready(&p.host)
}

/// Non-blocking peek of a title pipeline's host pipeline: returns `Some` only
/// if it is already made, without queuing, waiting, or advancing drop tracking.
/// Used by read-only draw probes so a single draw call never invokes
/// [`make::ready`] twice before `prepare`.
pub(crate) fn peek_host_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    let p = pipeline(this);
    if p.half_sun
        && let Some(full) = full_sun::instead()
    {
        return Some(full);
    }
    make::peek(&p.host)
}

/// The quad mask variant of a title pipeline's host pipeline: its pixel
/// program's variant in place of the program (`Shader::quad_translated`), or a
/// pixel stage that kills by the mask where it has none, and the sample mask
/// all enabled (the quad mask takes the pipeline's place). Queued on first use;
/// `None` while it is being made, or if it cannot be made.
pub(crate) fn quad_pipeline<'a>(this: This) -> Option<&'a host::HostPipeline> {
    if this.is_null() {
        return None;
    }
    let p = pipeline(this);
    make::ready(p.quad.get_or_init(|| make::shared(make::Pending::quad_of(&p.host))))
}

/// Host pipelines queued and not made yet.
pub(crate) fn making() -> u64 {
    make::waiting()
}

/// Host pipelines left out on purpose since the start (R2-V1, 2026-12-06;
/// Mudskipper's twin is its `pipeline::left_out`).
pub(crate) fn left_out() -> u64 {
    make::left_out_count()
}

/// Host pipelines, for the performance panel: made (compiled by the
/// driver) and loaded from the library since the start; being made now (our
/// translation and the driver's compile), and queued and not made yet.
pub(crate) fn host_counts() -> [u64; 4] {
    use std::sync::atomic::Ordering::Relaxed;
    [blobs::MADE.load(Relaxed), blobs::LOADED.load(Relaxed), make::making_now(), make::waiting()]
}

/// Draws and dispatches dropped since the last [`take_drops`], by reason
/// (diagnostics).
#[cfg(feature = "diagnostics")]
static DROPS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// Shader hashes as printed in the pipeline diagnostics.
fn parse_skip_hashes(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .filter_map(|hash| {
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Some(hash.to_ascii_lowercase())
            } else {
                tracing::warn!(
                    hash,
                    "CMAC_SKIP_PIPELINES: expects 16-digit shader hashes, this one is ignored"
                );
                None
            }
        })
        .collect()
}

/// The skip list `hashes` with `left_out` added (each once).
fn with_left_out(mut hashes: Vec<String>, left_out: &[String]) -> Vec<String> {
    for h in left_out {
        if !hashes.contains(h) {
            hashes.push(h.clone());
        }
    }
    hashes
}

#[test]
fn left_out_amd_replacements_join_the_skip_list_once() {
    let left = ["1250dc0656b3c091".to_owned()];
    assert_eq!(with_left_out(Vec::new(), &left), left.to_vec());
    assert_eq!(with_left_out(left.to_vec(), &left), left.to_vec());
    assert_eq!(with_left_out(parse_skip_hashes("ffd9788ba9fec033"), &[]), vec!["ffd9788ba9fec033".to_owned()]);
}

#[inline(always)]
fn skipped_shader(shaders: &[Arc<Shader>]) -> Option<&str> {
    // 2026-12-20. Whether no pipeline is to be skipped, in one byte (1 none,
    // 2 some): the cell still orders every read of the hashes (vodka 0.8.1,
    // skuza-oss/vodka, GPL-3.0-or-later, 8af762a).
    static HAS_SKIPPED_SHADERS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    if HAS_SKIPPED_SHADERS.load(std::sync::atomic::Ordering::Relaxed) == 1 {
        return None;
    }
    let hashes = HASHES.get_or_init(|| {
        let value = std::env::var("CMAC_SKIP_PIPELINES").unwrap_or_default();
        // With them the AMD replacements left out for want of their inlined build: dropped,
        // never run as translated (`shader_replace::inlined_left_out`, 2026-12-22).
        let hashes = with_left_out(parse_skip_hashes(&value), crate::shader_replace::inlined_left_out());
        if hot_flags_cache() {
            HAS_SKIPPED_SHADERS.store(if hashes.is_empty() { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
        }
        hashes
    });
    // A pipeline of the culling chain is never skipped (`CMAC_CULL_FIRST`;
    // from vodka 64253c8, ported 2026-12-10).
    if hashes.is_empty() || shaders.iter().any(|shader| shader.cull) {
        return None;
    }
    shaders
        .iter()
        .find(|shader| hashes.contains(&shader.hash))
        .map(|shader| shader.hash.as_str())
}

#[test]
fn hot_flags_follow_the_runtime_switch_and_preserve_terminal_results() {
    // From vodka 0.8.1 8af762a (2026-12-20).
    let enabled = std::env::var_os("CMAC_HOT_FLAGS_CACHE").as_deref() != Some(std::ffi::OsStr::new("0"));
    assert_eq!(hot_flags_cache(), enabled);
    static SUCCESS: Option<u32> = Some(42);
    static FAILURE: Option<u32> = None;
    for result in [&SUCCESS, &FAILURE] {
        for cache in [false, true] {
            let slot = Published::new(cache);
            assert!(slot.get().is_none());
            // SAFETY: each slot publishes one immutable static value.
            unsafe { slot.publish(result) };
            assert_eq!(slot.get().is_some(), cache);
            assert!(std::ptr::eq(slot.get().unwrap_or(result), result));
        }
    }
}

/// Whether `this` is one of the title's passes whose dispatches show Beer RR
/// a water or glass surface. From larp-more-better v0.8.1 (82a3657,
/// GPL-3.0-or-later), 2026-12-22.
pub(crate) fn captures_rr_surfaces(this: This) -> bool {
    !this.is_null() && pipeline(this).shaders.first()
        .and_then(|shader| u64::from_str_radix(&shader.hash, 16).ok())
        .is_some_and(crate::rrraw::guides::surfaces::captures)
}

pub(crate) fn is_skipped(this: This) -> bool {
    !this.is_null() && skipped_shader(&pipeline(this).shaders).is_some()
}

/// Counts a draw or dispatch of `this` intentionally skipped or dropped
/// for want of a host pipeline (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn note_drop(this: This) {
    let why = if this.is_null() {
        Some("no pipeline set".to_owned())
    } else {
        let p = pipeline(this);
        skipped_shader(&p.shaders)
            .map(|hash| format!("skipped shader {hash}"))
            .or_else(|| {
                let why = make::missing(&p.host);
                if why.as_deref() == Some("being made") {
                    make::note_dropped(&p.host);
                }
                why
            })
    };
    if let Some(why) = why {
        note_why_of(this, why);
    }
}

/// Counts a draw or dispatch dropped for `why` (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn note_why(why: String) {
    note_why_of(std::ptr::null_mut(), why);
}

/// [`note_why`] for a draw or dispatch of `this`: its listing line names
/// the pipeline's programs (and whether they are the structure builder's).
#[cfg(feature = "diagnostics")]
pub(crate) fn note_why_of(this: This, why: String) {
    crate::capture::op(0, || {
        let mut line = format!("DROPPED {why}");
        if !this.is_null() {
            let p = pipeline(this);
            for shader in &p.shaders {
                line.push_str(" | ");
                line.push_str(&shader.hash);
                if p.builder {
                    line.push_str(" (the structure builder's)");
                }
            }
        }
        line
    });
    let mut drops = DROPS.lock().unwrap_or_else(|e| e.into_inner());
    *drops.get_or_insert_with(HashMap::new).entry(why).or_default() += 1;
}

/// The drops counted since the last call, most first (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn take_drops() -> Vec<(String, u64)> {
    let drops = DROPS.lock().unwrap_or_else(|e| e.into_inner()).take();
    let mut drops: Vec<(String, u64)> = drops.into_iter().flatten().collect();
    // Frame reports only show the first 40 reasons. Keep ties ordered so
    // a HashMap iteration order change cannot change which reasons appear.
    drops.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    drops
}

/// The stage's container, if it has one.
fn copy(stage: &'static str, code: &Bytecode) -> Option<Arc<Shader>> {
    if code.code.is_null() || code.size == 0 {
        return None;
    }
    // SAFETY: the title passes `size` bytes of shader code.
    Some(shader(stage, unsafe {
        std::slice::from_raw_parts(code.code, code.size)
    }))
}

fn hand_out(
    shaders: Vec<Arc<Shader>>,
    graphics: Option<host::GraphicsState>,
    mut record: created::Record,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    tracing::trace!(?shaders, "pipeline: created");
    // Rev 6, 2026-12-15. From vodka #2946 (1f4f058, GPL-3.0-or-later).
    // Share only the decoded graphics state, never the shaders or key.
    // The creation thread can also reuse the existing description text.
    let host = match graphics {
        Some(state) if crate::rev5::states() => {
            let (state, text) = state.live_stream();
            make::Pending::new_described(shaders.clone(), Some(state), &text)
        }
        state => make::Pending::new(shaders.clone(), state.map(Arc::new)),
    };
    let builder = of_builder(&shaders);
    // The structure builder's are never made; every other is queued for
    // the workers now, and listed for the next start.
    let host = if builder || shaders.is_empty() {
        Arc::new(host)
    } else {
        for s in &shaders {
            record.shader(s);
        }
        created::note(host.key(), &record, &shaders);
        make::created(host)
    };
    let quad = OnceLock::new();
    // (Made and kept as ever: it runs until the other is there.)
    let half_sun = full_sun::created(&shaders, &host);
    let pipeline = Box::new(Pipeline {
        object: Object::new(&FUNCTIONS),
        packet: [0; 8],
        host,
        quad,
        half_sun,
        builder,
        shaders,
        bound: std::sync::atomic::AtomicBool::new(false),
    });
    object::hand_out(PIPELINE, pipeline, iid, &PIPELINE_IIDS, out)
}

/// Device method.
pub(crate) extern "system" fn create_graphics(
    _: This,
    desc: *const GraphicsHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let stages = GRAPHICS_STAGES.iter().zip(&desc.stages);
    let shaders = stages.filter_map(|(s, c)| copy(s, c)).collect();
    hand_out(shaders, None, created::Record::new(false), iid, out)
}

/// Device method.
pub(crate) extern "system" fn create_compute(
    _: This,
    desc: *const ComputeHead,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    hand_out(
        copy("compute", &desc.stage).into_iter().collect(),
        None,
        created::Record::new(false),
        iid,
        out,
    )
}

/// Device method 0x1f0: the plain compute description plus console
/// extensions `(desc, extension count, extensions, iid, out)`.
/// shortcut: the extensions (console shader settings) are ignored, as is
/// the rest of the description.
pub(crate) extern "system" fn create_compute_x(
    this: This,
    desc: *const ComputeHead,
    _extensions: u32,
    _extended: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    create_compute(this, desc, iid, out)
}

/// A pipeline described as a stream: its size and the subobjects, each a
/// type then its data, padded to 8 bytes before the next subobject.
#[repr(C)]
pub(crate) struct StreamDesc {
    size: usize,
    stream: *const u8,
}

/// A subobject type's size (type included), and the stage it is if it is a
/// shader. The console numbers amplification and mesh shaders 23 and 24
/// (PC: 24 and 25); its own types from 25 on are not sized yet.
fn subobject(kind: u32) -> Option<(usize, Option<&'static str>)> {
    let stage = |name| Some((24, Some(name)));
    match kind {
        1 => stage("vertex"),
        2 => stage("pixel"),
        3 => stage("domain"),
        4 => stage("hull"),
        5 => stage("geometry"),
        6 => stage("compute"),
        23 => stage("amplification"),
        24 => stage("mesh"),
        0 => Some((16, None)),
        12 | 19 => Some((24, None)),
        7 | 15 => Some((40, None)),
        8 => Some((336, None)),
        10 => Some((48, None)),
        11 => Some((56, None)),
        17 => Some((16, None)),
        21 => Some((64, None)),
        22 => Some((32, None)),
        9 | 13 | 14 | 16 | 18 | 20 => Some((8, None)),
        _ => None,
    }
}

/// Bytes of a subobject the reader uses, excluding its trailing alignment.
/// Blend and sample-description subobjects are padded to 8 bytes for the next
/// subobject, but the final subobject need not include that padding.
fn subobject_data_size(kind: u32, padded_size: usize) -> usize {
    let data_size = match kind {
        8 => std::mem::size_of::<windows::Win32::Graphics::Direct3D12::D3D12_BLEND_DESC>(),
        17 => std::mem::size_of::<windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC>(),
        _ => return padded_size,
    };
    4 + data_size
}

/// The exclusive end of a subobject. A missing alignment tail is allowed
/// only when the subobject's data ends exactly at the end of the stream.
fn subobject_end(at: usize, padded_size: usize, data_size: usize, total: usize) -> Option<usize> {
    let data_end = at.checked_add(data_size)?;
    let padded_end = at.checked_add(padded_size)?;
    if padded_end <= total {
        Some(padded_end)
    } else {
        (data_end == total).then_some(data_end)
    }
}
/// Device method: a pipeline from a stream; the shaders are kept, and the
/// graphics state for the host pipeline.
pub(crate) extern "system" fn create_stream(
    _: This,
    desc: *const StreamDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.stream.is_null() {
        return E_INVALIDARG;
    }
    let mut shaders = Vec::new();
    let mut graphics = host::GraphicsState::default();
    let mut record = created::Record::new(true);
    let mut at = 0;
    while desc
        .size
        .checked_sub(at)
        .is_some_and(|remaining| remaining >= 8)
    {
        // SAFETY: inside the stream the title passes.
        let kind = unsafe { desc.stream.add(at).cast::<u32>().read_unaligned() };
        let Some((size, stage)) = subobject(kind) else {
            tracing::warn!(
                kind,
                at,
                "pipeline subobject: of unknown size, the rest of the description is ignored"
            );
            break;
        };
        let data_size = subobject_data_size(kind, size);
        let Some(end) = subobject_end(at, size, data_size, desc.size) else {
            tracing::warn!(
                kind,
                at,
                size,
                data_size,
                total = desc.size,
                "pipeline subobject: truncated, the description is rejected"
            );
            return E_INVALIDARG;
        };
        if let Some(stage) = stage {
            // SAFETY: `subobject_end` checked that the 24-byte shader
            // subobject fits in `desc.stream`, with its `Bytecode` at +8.
            let code = unsafe { desc.stream.add(at + 8).cast::<Bytecode>().read_unaligned() };
            shaders.extend(copy(stage, &code));
        }
        // SAFETY: the subobject's data bytes, `data_size`, were checked above.
        unsafe {
            if graphics.read(kind, desc.stream.add(at)) {
                record.subobject(kind, desc.stream.add(at), data_size);
            }
        }
        at = end;
    }
    graphics.note_bias();
    // 2026-12-15. Defer allocation until the live state lookup misses.
    hand_out(shaders, Some(graphics), record, iid, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let found = object::is(iid, &PIPELINE_IIDS).then_some(this);
    object::answer(PIPELINE, iid, found, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Pipeline>(this)
}

/// IUnknown 3, object 4, device child 1, pipeline 3.
static FUNCTIONS: Table<24> = {
    let mut f = object::d3d12_object(object::missing_table::<PIPELINE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const (); // 0x38
    Table(f)
};

mod blobs;
/// The folder the pipelines are kept in (`cache\pipelines`), where the run has one.
pub(crate) fn blobs_dir() -> Option<&'static std::path::Path> {
    blobs::dir().map(std::path::PathBuf::as_path)
}
mod canon;
mod guard;
// A fault of the driver's compiler in a creation, caught (`CMAC_COMPILER_SEH`; from larp-amd
// fdfe2bd, 2026-12-10).
mod seh;
pub(crate) mod static_samplers;
pub(crate) use blobs::{WindowsIdentity, set_windows_identity};
mod catalog;
mod created;

/// The container of program `program` (its short hash), read back from `created-shaders.bin`:
/// for the rewrite search's cost estimate (`tune::search`, the learning plan's §6c), on its own
/// thread. `None` when it is not there.
pub(crate) fn container_of(program: u64) -> Option<Vec<u8>> {
    created::load_shader_bytes(&format!("{program:016x}"))
}
// Rev 5, 2026-12-15. Distinguish cached driver loads from waiting on a worker.
mod first_use;
pub(crate) use first_use::report_first_use;
pub(crate) mod host;
mod known;
mod make;
// Play while compiling (`CMAC_PLAY_COMPILE`; S2.3, 2026-12-07).
mod play_compile;
pub(crate) use make::frame_presented;
pub(crate) use make::{bulk_building, draws_without_pipeline, guard_report, preparing};
// Before the world shows, and the memory guard's kept-back pipelines (`crate::drivercache`, 2026-12-22).
pub(crate) use make::{before_world, entered_world, memory_freed, memory_wanted};
// The self-tuning's siblings: their guarded maker and the commit headroom (`crate::tune::siblings`, 2026-12-23).
pub(crate) use make::{SideJob, commit_headroom_now as commit_headroom, side_close, side_job};
mod manifest;
// A kept pipeline set once on a list of ours before play (`CMAC_PSO_PREBIND`; from vodka v0.7.7,
// 2026-12-18).
mod firstbind;
mod prebind;
// Compute programs' inline table views (`CMAC_INLINE_COMPUTE_V2`, from vodka v0.9.0, 2026-12-22).
mod inline_v1;
pub(crate) mod inline_v2;
// Beer RR's sibling pipelines (larp-more-better v0.8.1, 2026-12-22).
pub(crate) mod raw;
// What a second pipeline of a program shares with the stock one; the self-tuning's siblings (2026-12-23).
pub(crate) mod abi;
pub(crate) mod samplers;

/// A real bind's `SetPipelineState` took `time` (`crate::draw`, timed only
/// with `CMAC_THIN_HITCH_MS`): [`prebind::bound`].
pub(crate) fn real_bind(pso: usize, time: std::time::Duration, compute: bool, name: &str) {
    prebind::bound(pso, time, compute, name);
}

/// The periodic line of the pipelines set ahead and of slow real binds
/// ([`prebind::line`]).
pub(crate) fn prebind_line() {
    prebind::line();
}

/// Has the blobs' writer append to the lists of the title's creations
/// (`blobs::save_soon`); called by the host's sweep.
pub(crate) fn save_lists_soon() {
    blobs::save_soon();
}

/// The pipelines' part of the report when the host device is removed
/// (`blobs::removal_note`).
pub(crate) fn removal_note() -> String {
    blobs::removal_note()
}

/// `dump` prints every thread's stack (`cmac_loader::dump_stacks`); the
/// stall observer calls it once a run, at its second report of a stall
/// (`crate::stall`).
pub fn stacks_at_stall(dump: fn()) {
    crate::stall::stacks_with(dump);
}

pub use make::configure_graphics_pipeline_residency;
pub use make::configure_preload_threads;
// 2026-12-15: same verified preparation exit for both launch paths.
pub use make::finish_preload;

/// 2026-12-22. What the warm manifest's identity follows from before the host's
/// device is made (`manifest::inputs_now`), its first sixteen bytes as two
/// numbers: the launcher's question before a preload pass
/// (`CMAC_PRELOAD_STAGE=inputs`). Asked before [`prepare_shader_device`], once
/// the caches' folders and the shader replacements are known.
pub fn preload_inputs() -> Option<(u64, u64)> {
    let hash = manifest::inputs_now()?;
    let half = |at: usize| u64::from_le_bytes(std::array::from_fn(|i| hash[at + i]));
    Some((half(0), half(8)))
}

// 2026-12-17. Use the actual Play device, descriptor limits, and translation
// cache in the windowless preparation process. Do not warm a guessed device.
pub fn prepare_shader_device() -> bool {
    if crate::host::host().is_none() {
        return false;
    }
    crate::descriptor::host::probe_view_limit();
    true
}

/// 2026-12-17. Keep the existing panic boundary for corrupt source files.
/// A successful scan warms translations only. Real PSOs come from recipes.
pub fn prepare_shader(bytes: &[u8]) -> bool {
    catch_translation("offline", "shader", false, || crate::lmb081::host_shader(bytes)).is_ok()
}

/// The same hit and miss counters that Play uses, for the launcher's ETA.
pub fn preparation_translations() -> (u64, u64) {
    crate::lmb081::counts()
}

pub use make::{preparation_pool, preparation_progress, preparation_translating, preparation_workers};

/// Keeps compiled host pipelines, and the list of the pipelines the title
/// creates, in `dir` (a folder of the cache) across runs.
pub fn use_pipeline_cache(dir: std::path::PathBuf) {
    blobs::use_pipeline_cache(dir);
}

/// The title's watchdog heartbeat is at `at` (`cmac_loader::watchdog_heartbeat`):
/// while the title's threads wait for pipelines it is fed ([`make`]).
pub fn feed_watchdog_at(at: usize) {
    make::feed_watchdog_at(at);
}

/// Whether the title is kept at its menu while its pipelines are made
/// (`make::holding_input`). Since 2026-12-12 (vodka b419376, v0.6.3) the input gate only: where the
/// render phases' wait is placed the menu gets its input during the startup compile
/// (`CMAC_STARTUP_INPUT`).
pub fn holding_input() -> bool {
    make::holding_input()
}

/// Start pressed while [`holding_input`] holds (A or Menu, Enter or Space; `cmac-hle`'s input tells it):
/// the "compile all" notice shows at the top (`make::start_pressed_while_held`; 2026-12-13, the user: a
/// press there gives (words left out)
///).
pub fn start_pressed_while_held() {
    make::start_pressed_while_held();
}

/// Whether the startup compile is under way, whatever the input gate lets through
/// (`make::startup_active`; vodka b419376, 2026-12-12).
pub(crate) fn startup_active() -> bool {
    make::startup_active()
}

/// The stack of a thread of ours that translates shaders and makes pipelines (`make::worker_stack`):
/// the pipeline workers, the deferred lists' translators and `cmac translate`'s threads; `None`: the
/// default. From vodka (skuza-oss/vodka, GPL-3.0-or-later) open pull request #905 (bc3e152, by
/// rinsrevenge, its issue #481), 2026-12-12.
pub fn worker_stack_size() -> Option<usize> {
    make::worker_stack()
}

/// The title begins building its render phases (`make::render_phases_building`): called by the
/// detour before the title's own routine runs (2026-12-12, with vodka b419376's startup input).
pub fn render_phases_building() {
    make::render_phases_building();
}

/// When the title got its input, the hold above over
/// (`make::input_given_at`); `None` before.
pub fn input_given_at() -> Option<std::time::Instant> {
    make::input_given_at()
}

/// Holds the calling title thread until every queued pipeline is made
/// (`make::wait_until_all_made`).
pub fn wait_until_all_made() {
    make::wait_until_all_made();
}

/// How many of `max` threads that compile host pipelines may compile at
/// once with Windows' commit headroom now (`make::effective_compile_slots`):
/// for an offline warm of the cache (`cmac translate --pipelines`), by the
/// same line a run's bulk compile is held at. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 9ce1d88, its PR #153 by NAJEMWEHBE; ported 2026-12-10.
pub fn compile_slots(max: usize) -> usize {
    make::effective_compile_slots(max, make::commit_headroom_now())
}

/// The detour that calls [`wait_until_all_made`] is placed
/// (`make::render_phases_hooked`).
pub fn render_phases_hooked() {
    make::render_phases_hooked();
}

/// Whether that detour is placed: the fence before the world, which Beer RR (`crate::rrraw`) goes by.
pub fn render_phases_are_hooked() -> bool {
    make::render_phases_are_hooked()
}

/// Before the host device is made (`blobs::prepare_host`).
pub(crate) fn prepare_host() {
    blobs::prepare_host();
}

/// The launcher's preload pass: the listed pipelines made before the title
/// starts, which then does not (`make::preload_before_title`; 2026-12-06).
/// False without a list of earlier runs.
pub fn preload_before_title() -> bool {
    make::preload_before_title()
}

/// How far [`preload_before_title`] is: the list queued whole, pipelines
/// made, and made plus queued (`make::preload_counts`).
pub fn preload_counts() -> (bool, u64, u64) {
    make::preload_counts()
}

/// How far [`preload_before_title`]'s translations are: programs translated and those the list needs
/// (`make::preload_shaders`; 2026-12-12, for the launcher's time left).
pub fn preload_shaders() -> (u64, u64) {
    make::preload_shaders()
}

/// At the end of a run: the pipelines' blobs still queued are written
/// (`blobs::end`), and the title's creations the lists on disk lack
/// (`created::save`).
pub fn save_pipeline_cache() {
    // 2026-12-17. A clean end reports zero as well as positive miss counts.
    if make::entered_world() {
        first_use::report_world();
    } else {
        tracing::info!("pipelines: no world loading boundary observed");
    }
    blobs::end();
    blobs::save_created();
}

/// The F1 menu's "Save pipeline library" (Tools tab, as on Mudskipper;
/// 2026-12-07, the user's word: Mudskipper's menu items in cmac's menu): the
/// title's creations the list on disk lacks are listed for the next start
/// now, not at the next 20 s save or the end, and the counts said in the log
/// (unlike [`save_pipeline_cache`], it does not wait for the blob writer, so
/// the frame is not held). False if the list could not be written.
pub fn save_lists_now() -> bool {
    match created::save() {
        Some(Ok((new, listed))) => {
            tracing::info!(new, listed, "pipelines (menu): listed for the next start");
            true
        }
        Some(Err(e)) => {
            tracing::warn!(error = %e, "pipelines (menu): the list for the next start is not saved");
            false
        }
        None => {
            tracing::info!("pipelines (menu): nothing new to list");
            true
        }
    }
}

/// The diagnostics report's line of the pipeline blobs (`blobs::report`).
#[cfg(feature = "diagnostics")]
pub(crate) fn blobs_report() {
    blobs::report();
}

/// Pixel programs translated (or taken from the cache) whose killed lanes go on with their
/// quad, and their kills (`cmac_shader::emit::live_quad_kills`).
#[cfg(feature = "diagnostics")]
static LIVE_QUADS: [std::sync::atomic::AtomicU64; 2] = [const { std::sync::atomic::AtomicU64::new(0) }; 2];

/// Compute programs translated (or taken from the cache), not replaced, whose console waves run
/// as two host waves that meet around their LDS accesses, with their meetings made and left out
/// (`cmac_shader::emit::HostShader::lds_meetings`).
#[cfg(feature = "diagnostics")]
static LDS_MEETINGS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The diagnostics report's line of [`LDS_MEETINGS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn lds_meetings_report() {
    use std::sync::atomic::Ordering::Relaxed;
    tracing::debug!(
        "compute programs whose console waves are two host waves meeting around their LDS accesses: {} \
         translated since the start, {} meetings made in them and {} left out where no LDS write lies since \
         they met (each named in a line \"console waves in two host waves\")",
        LDS_MEETINGS[0].load(Relaxed),
        LDS_MEETINGS[1].load(Relaxed),
        LDS_MEETINGS[2].load(Relaxed)
    );
}

/// Programs translated (or taken from the cache) that read other lanes as the console's lanes, and
/// those instructions, by kind (`cmac_shader::emit::lane_reads`): pixel reads within a quad,
/// compute samples with implicit derivatives, `ds_bpermute_b32` in a compute wave of 64.
#[cfg(feature = "diagnostics")]
static LANE_READS: [std::sync::atomic::AtomicU64; 6] = [const { std::sync::atomic::AtomicU64::new(0) }; 6];

/// The diagnostics report's line of [`LANE_READS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn lane_reads_report() {
    use std::sync::atomic::Ordering::Relaxed;
    let n = |k: usize| LANE_READS[k].load(Relaxed);
    tracing::debug!(
        "cross-lane reads as the console's, translated since the start: pixel programs reading within their \
         quads through quad operations (helper lanes included) {} ({} reads); compute programs sampling by \
         gradients from their quads {} ({} samples); compute programs permuting within each half of a wave of \
         64 {} ({} permutes)",
        n(0),
        n(1),
        n(2),
        n(3),
        n(4),
        n(5)
    );
}

/// The diagnostics report's line of [`LIVE_QUADS`].
#[cfg(feature = "diagnostics")]
pub(crate) fn live_quads_report() {
    use std::sync::atomic::Ordering::Relaxed;
    tracing::debug!(
        "pixel programs whose killed lanes go on with their quad (structure::live_quad_sources): {} \
         translated since the start, {} kills in them (each named in a line \"killed lanes go on \
         with their quad\")",
        LIVE_QUADS[0].load(Relaxed),
        LIVE_QUADS[1].load(Relaxed)
    );
}

#[cfg(test)]
mod stream_tests {
    use super::{PIPELINE_IIDS, StreamDesc, create_stream, release, subobject_data_size, subobject_end};

    #[test]
    fn create_stream_reads_unaligned_shader_bytecode_without_ub() {
        // Place a 24-byte vertex shader subobject (kind = 1, empty Bytecode at +8)
        // at unaligned offsets (+1 and +4) inside an aligned backing buffer.
        #[repr(align(8))]
        struct Backing([u8; 32]);

        for offset in [1usize, 4usize] {
            let mut backing = Backing([0u8; 32]);
            let subobject = &mut backing.0[offset..offset + 24];
            subobject[0..4].copy_from_slice(&1u32.to_le_bytes()); // vertex shader

            let desc = StreamDesc { size: 24, stream: subobject.as_ptr() };
            let mut out = std::ptr::null();
            let hr = create_stream(std::ptr::null(), &desc, &PIPELINE_IIDS[0], &mut out);
            assert_eq!(hr, 0, "offset {offset}: expected S_OK");
            assert!(!out.is_null());
            assert_eq!(release(out), 0);
        }
    }

    #[test]
    fn stream_subobject_bounds_allow_only_missing_final_padding() {
        // Blend (336 padded, 332 read) and sample description (16 padded,
        // 12 read) may omit their final 4-byte alignment tail.
        assert_eq!(subobject_data_size(8, 336), 332);
        assert_eq!(subobject_data_size(17, 16), 12);
        assert_eq!(subobject_end(0, 336, 332, 336), Some(336));
        assert_eq!(subobject_end(0, 336, 332, 332), Some(332));
        assert_eq!(subobject_end(0, 16, 12, 12), Some(12));

        // Rasterizer's 48 bytes are its 4-byte type plus 44-byte data, not
        // trailing padding; other subobjects have no optional tail either.
        assert_eq!(subobject_data_size(10, 48), 48);
        assert_eq!(subobject_data_size(9, 8), 8);
        assert_eq!(subobject_end(0, 48, 48, 48), Some(48));
        assert_eq!(subobject_end(0, 8, 8, 8), Some(8));
        assert_eq!(subobject_end(8, 8, 8, 16), Some(16));

        // Partial padding is not enough to start another subobject.
        assert_eq!(subobject_end(0, 336, 332, 333), None);
        assert_eq!(subobject_end(0, 336, 332, 335), None);
        assert_eq!(subobject_end(0, 336, 332, 331), None);
        assert_eq!(subobject_end(0, 16, 12, 13), None);
        assert_eq!(subobject_end(0, 16, 12, 15), None);

        // Checked arithmetic still rejects wrapped offsets and ends.
        assert_eq!(subobject_end(usize::MAX, 8, 4, usize::MAX), None);
        assert_eq!(subobject_end(usize::MAX - 3, 8, 4, usize::MAX), None);
    }
}

#[cfg(test)]
mod key_and_container_tests {
    use super::*;

    #[test]
    fn pipeline_key_parse_format_and_quad_key_parity() {
        let raw = "4c62d289523e020bb8d6062ef4017d4b";
        let upper = raw.to_ascii_uppercase();
        let parsed = PipelineKey::parse(raw).expect("valid lowercase key");
        assert_eq!(PipelineKey::parse(&upper), Some(parsed));
        assert_eq!(parsed.to_string(), raw);
        assert_eq!(format!("{parsed:?}"), raw);
        assert_eq!(PipelineKey::parse(&raw[..31]), None);
        assert_eq!(PipelineKey::parse(&format!("{raw}a")), None);
        assert_eq!(PipelineKey::parse("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"), None);

        let expected_quad = &blake3::hash(format!("{raw} quad mask").as_bytes()).to_hex()[..32];
        assert_eq!(parsed.quad_key().to_string(), expected_quad);
    }

    #[test]
    fn shader_container_releases_only_after_persisted_and_translated_and_reloads_from_disk() {
        let dir = std::env::temp_dir().join(format!(
            "cmac-shader-release-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let payload_a = b"unique test payload A PS_Demo_01_Wrapped \xde\xad\xbe\xef".to_vec();
        let payload_b = b"unique test payload B PS_Demo_02_Wrapped \xca\xfe\xba\xbe".to_vec();
        // This thread's counts, not the global ones other tests move while this
        // one runs (2026-12-10, a race that failed it now and then).
        let before = kept_here();

        // Order 1: persist first, then finish translation.
        let sa = shader("pixel", &payload_a);
        assert_eq!(sa.container_len(), payload_a.len());
        #[cfg(feature = "diagnostics")]
        assert_eq!(sa.entry_name(), Some("PS_Demo_01_Wrapped"));

        let mut disk = None;
        let noted = Mutex::new(None);
        let mut rec = created::Record::new(false);
        rec.shader(&sa);
        let k = make::key_of(std::iter::once((sa.stage, sa.hash.as_str())), None);
        {
            let mut n = noted.lock().unwrap();
            let inner = n.get_or_insert_with(created::Noted::default);
            inner.note(k, &rec, std::slice::from_ref(&sa));
        }
        assert!(matches!(created::save_in_dir(&dir, &mut disk, &noted), Some(Ok((1, 1)))));
        assert!(sa.container_guard().is_some(), "container must remain before translation finishes");

        let _ = sa.translated.set(None);
        sa.try_release_container();
        assert!(sa.container_guard().is_none(), "container must release once persisted + translated");
        assert_eq!(sa.container_len(), payload_a.len());
        #[cfg(feature = "diagnostics")]
        assert_eq!(sa.entry_name(), Some("PS_Demo_01_Wrapped"));

        // Order 2: finish translation first (container stays!), then persist -> releases!
        let sb = shader("pixel", &payload_b);
        let _ = sb.translated.set(None);
        sb.try_release_container();
        assert!(sb.container_guard().is_some(), "container must remain before persisted on disk");

        let mut rec_b = created::Record::new(false);
        rec_b.shader(&sb);
        let kb = make::key_of(std::iter::once((sb.stage, sb.hash.as_str())), None);
        {
            let mut n = noted.lock().unwrap();
            let inner = n.get_or_insert_with(created::Noted::default);
            inner.note(kb, &rec_b, std::slice::from_ref(&sb));
        }
        assert!(matches!(created::save_in_dir(&dir, &mut disk, &noted), Some(Ok((1, 2)))));
        assert!(sb.container_guard().is_none(), "mark_persisted must release already-translated container");

        let after = kept_here();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1], before[1]);

        // Reload on demand from created-shaders.bin by short hash.
        let target_a = u64::from_str_radix(&sa.hash, 16).unwrap();
        let target_b = u64::from_str_radix(&sb.hash, 16).unwrap();
        assert_eq!(created::load_shader_bytes_in(&dir, target_a).as_deref(), Some(payload_a.as_slice()));
        assert_eq!(created::load_shader_bytes_in(&dir, target_b).as_deref(), Some(payload_b.as_slice()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // After MiniXS 179d80e (2026-12-10): `CMAC_SHED_DXIL`'s words (off unless set here).
    #[test]
    fn shed_dxil_flag_parser_defaults_off_and_accepts_on_values() {
        assert!(!shed_dxil_enabled_from(None));
        assert!(!shed_dxil_enabled_from(Some("")));
        assert!(shed_dxil_enabled_from(Some("1")));
        assert!(shed_dxil_enabled_from(Some(" TRUE ")));
        assert!(shed_dxil_enabled_from(Some("on")));
        assert!(shed_dxil_enabled_from(Some("yes")));
        assert!(!shed_dxil_enabled_from(Some("0")));
        assert!(!shed_dxil_enabled_from(Some("off")));
        assert!(!shed_dxil_enabled_from(Some("no")));
    }

    /// A shader with no container (a quad mask stage of ours, a test's) and
    /// one that was never translated have no host code to let go.
    #[test]
    fn nothing_is_let_go_of_a_shader_without_a_container_or_a_translation() {
        let synthetic = Shader::for_test("pixel", "0000000000000001");
        assert_eq!(synthetic.shed_dxil_if_safe(false), None);
        assert_eq!(synthetic.shed_dxil_if_safe(true), None);
        let untranslated = shader("pixel", b"a container nothing translated yet, for the shed test");
        assert_eq!(untranslated.shed_dxil_if_safe(false), None);
        assert_eq!(untranslated.shed_dxil_if_safe(true), None);
    }

    /// From MiniXS 179d80e (its `store_dxil_moves_host_dxil_into_sheddable_slot`,
    /// 2026-12-10), with the read through `Shader::dxil_bytes` added: a kept
    /// translation's host code leaves `host.dxil` for its slot, is counted,
    /// and is what a pipeline's creation is given while it is held.
    #[test]
    fn a_kept_translations_host_code_moves_to_its_slot_and_is_read_from_it() {
        let host = cmac_shader::emit::HostShader {
            stage: cmac_shader::HwStage::Ps,
            dxil: vec![1, 2, 3, 4],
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
            // (2026-12-17: `HostShader::promoted`, none here.)
            promoted: Default::default(),
        };
        let mut t = Translated {
            host,
            used: Vec::new(),
            stores: false,
            stores_by_address: false,
            stores_images: false,
            picks_views: None,
            threads: None,
            replaced: false,
            vodka: None,
            lmb: None,
            dxil: Mutex::new(None),
        };
        t.store_dxil();
        assert!(t.host.dxil.is_empty());
        assert_eq!(t.dxil.lock().unwrap().as_deref(), Some(&[1u8, 2, 3, 4][..]));

        let shader = shader("pixel", b"a container for the test of the host code's slot");
        assert!(shader.translated.set(Some(t)).is_ok());
        assert_eq!(shader.dxil_bytes(false).as_deref(), Some(&[1u8, 2, 3, 4][..]));
        // Held: asked again, the same bytes, and still in the slot.
        assert_eq!(shader.dxil_bytes(false).as_deref(), Some(&[1u8, 2, 3, 4][..]));
        assert!(shader.translated().is_some_and(|t| t.dxil.lock().unwrap().is_some()));
    }
}

// From LarpCity (larpcity/larp, GPL-3.0) #1586 cf0996a2b: a panicked translation is kept as failed, once
// (2026-12-12, round 8).
#[cfg(test)]
#[test]
fn a_translation_panic_is_cached_as_a_failed_shader_once() {
    let cell = OnceLock::new();
    let attempts = std::sync::atomic::AtomicUsize::new(0);

    // (Without the `Some(..?)` clippy refuses; the same value, 2026-12-12, round 8.)
    let first = timed(&cell, || {
        catch_translation("pixel", "panic-test", false, || {
            attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            panic!("simulated shader translation panic");
        })
        .ok()
    });
    assert!(first.is_none());

    let second = timed(&cell, || {
        attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(())
    });
    assert!(second.is_none());
    assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 1);
}

/// `CMAC_SHADER_SAVE=<dir>`: the files a translation leaves for offline study (RGA, the learning
/// plan's Phase 0 shader room). Nothing is read or written unless the variable is set. "Becomes
/// default or removed": a debugging aid that already existed; the 2026-12-23 additions (the
/// interface sidecar and the replaced code) add no switch.
mod shader_save {
    use cmac_shader::emit::HostShader;
    use std::fmt::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    /// Files written since the start, for the log line every 1,000.
    static WRITTEN: AtomicU64 = AtomicU64::new(0);

    /// The folder, read once; made on the first read.
    pub(super) fn dir() -> Option<&'static Path> {
        static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
        DIR.get_or_init(|| {
            let dir = PathBuf::from(std::env::var_os("CMAC_SHADER_SAVE").filter(|v| !v.is_empty())?);
            let _ = std::fs::create_dir_all(&dir);
            tracing::info!(dir = %dir.display(), "CMAC_SHADER_SAVE: each translated shader is saved");
            Some(dir)
        })
        .as_deref()
    }

    /// The name every file of one shader starts with: its hash (as crash reports and the card
    /// times name it) and its stage.
    pub(super) fn stem(hash: &str, stage: &str) -> String {
        format!("{hash}.{stage}")
    }

    /// Writes one file; a failure is not the run's concern.
    pub(super) fn write(dir: &Path, name: &str, bytes: &[u8]) {
        if std::fs::write(dir.join(name), bytes).is_ok() {
            let n = WRITTEN.fetch_add(1, Relaxed) + 1;
            if n.is_multiple_of(1000) {
                tracing::info!(files = n, "CMAC_SHADER_SAVE: files written since the start");
            }
        }
    }

    /// The translation's interface as `key=value` lines: what the offline scripts need beside
    /// the DXIL (the constant views it reads at fixed places, for the branch scan and the
    /// constant probe; the group size, for the waves a dispatch fills). Numbers only.
    pub(super) fn interface(host: &HostShader, threads: Option<[u32; 3]>, without: bool) -> String {
        fn list<T>(items: &[T], one: impl Fn(&T) -> String) -> String {
            items.iter().map(one).collect::<Vec<_>>().join(" ")
        }
        let mut s = String::new();
        let _ = writeln!(s, "format=1");
        let _ = writeln!(s, "stage={:?}", host.stage);
        let _ = writeln!(s, "dxil_bytes={}", host.dxil.len());
        let _ = writeln!(s, "untranslated_replacement={}", u8::from(without));
        let _ = writeln!(s, "threads={}", threads.map_or_else(String::new, |[x, y, z]| format!("{x},{y},{z}")));
        let _ = writeln!(
            s,
            "user_data={}",
            list(&host.user_data, |u| format!("{}:{}:{:?}:{}", u.index, u.slot, u.root, u.dword))
        );
        let _ = writeln!(s, "root_cbvs={}", list(&host.root_cbvs, u8::to_string));
        let _ = writeln!(s, "root_srvs={}", list(&host.root_srvs, u8::to_string));
        let _ = writeln!(s, "root_uavs={}", list(&host.root_uavs, u8::to_string));
        let _ = writeln!(s, "static_samplers={}", host.static_samplers.len());
        let _ = writeln!(
            s,
            "constant_reads={}",
            list(&host.constant_reads, |&(param, dword, end, computed)| format!("{param}:{dword}:{end}:{computed}"))
        );
        let _ = writeln!(s, "slot_views={}", list(&host.slot_views, |&(param, entry)| format!("{param}:{entry}")));
        let _ = writeln!(s, "half_views={}", list(&host.half_views, |&(param, dword)| format!("{param}:{dword}")));
        let _ = writeln!(s, "lds_meetings={},{}", host.lds_meetings[0], host.lds_meetings[1]);
        s
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_files_of_one_shader_share_its_hash_and_stage() {
            assert_eq!(stem("0123456789abcdef", "compute"), "0123456789abcdef.compute");
            assert_eq!(format!("{}.iface.txt", stem("ab", "pixel")), "ab.pixel.iface.txt");
        }

        #[test]
        fn the_interface_names_each_constant_view_and_the_group_size() {
            let host = HostShader {
                stage: cmac_shader::native::HwStage::Cs,
                dxil: vec![0; 12],
                user_data: Vec::new(),
                samplers: Vec::new(),
                static_samplers: Vec::new(),
                root_cbvs: vec![1, 4],
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                root_indexed_views: Vec::new(),
                half_views: Vec::new(),
                half_accesses: 0,
                lds_meetings: [5, 2],
                constant_reads: vec![(2, 8, 64, 0), (2, 16, 256, 3)],
                slot_views: vec![(3, 0)],
                promoted: cmac_shader::emit::Promoted::default(),
            };
            let text = interface(&host, Some([64, 1, 1]), false);
            let field = |key: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
                    .map(str::to_owned)
            };
            assert_eq!(field("format").as_deref(), Some("1"));
            assert_eq!(field("stage").as_deref(), Some("Cs"));
            assert_eq!(field("dxil_bytes").as_deref(), Some("12"));
            assert_eq!(field("threads").as_deref(), Some("64,1,1"));
            assert_eq!(field("constant_reads").as_deref(), Some("2:8:64:0 2:16:256:3"));
            assert_eq!(field("root_cbvs").as_deref(), Some("1 4"));
            assert_eq!(field("slot_views").as_deref(), Some("3:0"));
            assert_eq!(field("lds_meetings").as_deref(), Some("5,2"));
            assert_eq!(field("untranslated_replacement").as_deref(), Some("0"));
            assert_eq!(interface(&host, None, true).lines().find(|l| l.starts_with("threads=")), Some("threads="));
        }
    }
}
