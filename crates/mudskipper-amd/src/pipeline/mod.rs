//! Pipeline states (spec: `docs/amd-engine/abi-device.md`). Both plain
//! descriptions start as on PC: the root signature, then the shader stages
//! (five for graphics, one for compute); streams carry the rest of the
//! graphics state as subobjects of the standard types.
//!
//! Shader containers are shared by content hash (BLAKE3) and translated
//! once, on first use; host pipelines are made from a pipeline's shaders
//! and state when a list first draws with it (the title creates tens of
//! thousands and draws with a few hundred). The 32-byte packet after the
//! header stays zero: titles copy it inline into their lists' shadow.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use crate::object::{self, E_INVALIDARG, HRESULT, Iid, Object, PIPELINE, Table, This, guid};

#[cfg(windows)]
pub(crate) mod book;
#[cfg(windows)]
pub(crate) mod host;
#[cfg(windows)]
pub(crate) mod shaders;
#[cfg(windows)]
pub(crate) mod state;

const PIPELINE_IID: Iid = guid(0x765a30f3, 0xf624, 0x4c6f, [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45]);

fn iids() -> [Iid; 4] {
    let p = crate::ids::PAGEABLE_IIDS;
    [PIPELINE_IID, p[0], p[1], p[2]]
}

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

/// A shader container a title passed, shared by every pipeline with the
/// same bytes.
pub(crate) struct Shader {
    pub(crate) stage: &'static str,
    /// The first 8 bytes of its BLAKE3, as logged.
    pub(crate) hash: String,
    pub(crate) container: Vec<u8>,
    /// Its translation, made on first use.
    #[cfg(windows)]
    translated: std::sync::OnceLock<Option<Arc<host::Translated>>>,
}

impl std::fmt::Debug for Shader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.stage, self.hash)
    }
}

/// Every container seen, by full content hash.
static SHADERS: Mutex<Option<HashMap<[u8; 32], Arc<Shader>>>> = Mutex::new(None);

/// Containers kept and their bytes (none is let go: pipelines are made
/// again and again from the same few thousand).
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub(crate) fn kept() -> [u64; 2] {
    [KEPT[0].load(Relaxed), KEPT[1].load(Relaxed)]
}

/// The shared container for `bytes`.
fn shader(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    let full = blake3::hash(bytes);
    let mut shaders = SHADERS.lock().unwrap_or_else(|e| e.into_inner());
    shaders
        .get_or_insert_with(HashMap::new)
        .entry(*full.as_bytes())
        .or_insert_with(|| {
            KEPT[0].fetch_add(1, Relaxed);
            KEPT[1].fetch_add(bytes.len() as u64, Relaxed);
            Arc::new(Shader {
                stage,
                hash: full.to_hex()[..16].to_owned(),
                container: bytes.to_vec(),
                #[cfg(windows)]
                translated: std::sync::OnceLock::new(),
            })
        })
        .clone()
}

/// What a pipeline is: graphics (with its state when it came as a stream)
/// or compute.
pub(crate) enum Kind {
    Graphics(Option<Box<GraphicsDesc>>),
    Compute,
}

/// A stream's graphics state on the host's terms.
#[cfg(windows)]
pub(crate) type GraphicsDesc = state::GraphicsState;
#[cfg(not(windows))]
pub(crate) struct GraphicsDesc;

/// What a host pipeline is made from, and the host pipeline once made (by
/// a background maker or a list's worker: the title may release the
/// pipeline meanwhile).
pub(crate) struct Pending {
    /// Each used stage's container.
    pub(crate) shaders: Vec<Arc<Shader>>,
    pub(crate) kind: Kind,
    /// Its key in the drawn book: its shaders and graphics state.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) key: [u8; 16],
    /// A draw or dispatch used it (noted in the book once).
    #[cfg(windows)]
    drawn: std::sync::atomic::AtomicBool,
    #[cfg(windows)]
    host: std::sync::OnceLock<Option<Arc<host::HostPipeline>>>,
}

/// The key of a title pipeline made of `shaders` and `kind`.
fn key(shaders: &[Arc<Shader>], kind: &Kind) -> [u8; 16] {
    let mut h = blake3::Hasher::new();
    let mut part = |bytes: &[u8]| {
        h.update(&(bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    };
    part(match kind {
        Kind::Compute => b"compute",
        Kind::Graphics(None) => b"plain graphics",
        Kind::Graphics(Some(_)) => b"graphics",
    });
    for s in shaders {
        part(s.stage.as_bytes());
        part(s.hash.as_bytes());
    }
    #[cfg(windows)]
    if let Kind::Graphics(Some(g)) = kind {
        part(g.key_text().as_bytes());
    }
    let mut key = [0; 16];
    key.copy_from_slice(&h.finalize().as_bytes()[..16]);
    key
}

#[repr(C)]
pub(crate) struct Pipeline {
    object: Object,
    packet: [u32; 8],
    /// The root signature it was made with (not held: the title keeps it).
    pub(crate) root: This,
    pub(crate) pending: Arc<Pending>,
}
const _: () = assert!(offset_of!(Pipeline, packet) == 0x10);

// SAFETY: the root signature's address is only read; the rest is owned.
unsafe impl Send for Pipeline {}
// SAFETY: as above.
unsafe impl Sync for Pipeline {}
// SAFETY: the graphics state's pointers point into its own names.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

/// Stage names, in description order.
const GRAPHICS_STAGES: [&str; 5] = ["vertex", "pixel", "domain", "hull", "geometry"];

/// The pipeline behind `this` (none for null).
pub(crate) fn pipeline<'a>(this: This) -> Option<&'a Pipeline> {
    // SAFETY: the title passes one of our pipelines or null.
    unsafe { this.cast::<Pipeline>().as_ref() }
}

fn copy(stage: &'static str, code: &Bytecode) -> Option<Arc<Shader>> {
    if code.code.is_null() || code.size == 0 {
        return None;
    }
    // SAFETY: the title passes `size` bytes of shader code.
    Some(shader(stage, unsafe { std::slice::from_raw_parts(code.code, code.size) }))
}

static MADE: AtomicU64 = AtomicU64::new(0);

/// Pipelines made since the start.
pub(crate) fn made() -> u64 {
    MADE.load(Relaxed)
}

fn hand_out(root: This, shaders: Vec<Arc<Shader>>, kind: Kind, iid: *const Iid, out: *mut This) -> HRESULT {
    tracing::trace!(?shaders, "pipeline state");
    MADE.fetch_add(1, Relaxed);
    let pending = Arc::new(Pending {
        key: key(&shaders, &kind),
        shaders,
        kind,
        #[cfg(windows)]
        drawn: std::sync::atomic::AtomicBool::new(false),
        #[cfg(windows)]
        host: std::sync::OnceLock::new(),
    });
    #[cfg(windows)]
    host::early(&pending);
    let pipeline = Box::new(Pipeline { object: Object::new(&FUNCTIONS), packet: [0; 8], root, pending });
    object::hand_out(PIPELINE, pipeline, iid, &iids(), out)
}

/// Device 0x50.
pub(crate) extern "system" fn create_graphics(_: This, desc: *const GraphicsHead, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let shaders = GRAPHICS_STAGES.iter().zip(&desc.stages).filter_map(|(s, c)| copy(s, c)).collect();
    hand_out(desc.root, shaders, Kind::Graphics(None), iid, out)
}

/// Device 0x58.
pub(crate) extern "system" fn create_compute(_: This, desc: *const ComputeHead, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    hand_out(desc.root, copy("compute", &desc.stage).into_iter().collect(), Kind::Compute, iid, out)
}

/// Device 0x1f0: the plain compute description plus console extensions
/// `(desc, extension count, extensions, iid, out)`. The extensions are
/// console shader hints the host has no use for.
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
/// type then its data, padded to 8 bytes.
#[repr(C)]
pub(crate) struct StreamDesc {
    size: usize,
    stream: *const u8,
}

/// A subobject type's size (type included), and the stage it is if it is a
/// shader. The console numbers amplification and mesh shaders 23 and 24
/// (PC: 24 and 25); its own types 25 to 29 (pixel shader options, depth
/// stencil options, graphics shader limits, tessellation parameters,
/// compute shader limits) are hardware hints and skipped.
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
        25 => Some((40, None)),
        26 | 29 => Some((32, None)),
        27 => Some((64, None)),
        28 => Some((16, None)),
        _ => None,
    }
}

/// What a stream holds: root signature, shaders, whether it is compute,
/// and (on Windows) its graphics state.
struct Parsed {
    root: This,
    shaders: Vec<Arc<Shader>>,
    compute: bool,
    #[cfg(windows)]
    state: Box<state::GraphicsState>,
}

/// Reads `size` bytes of stream at `stream`.
///
/// # Safety
/// `stream` points at `size` readable bytes of subobjects.
unsafe fn parse(stream: *const u8, size: usize) -> Parsed {
    let mut parsed = Parsed {
        root: std::ptr::null(),
        shaders: Vec::new(),
        compute: false,
        #[cfg(windows)]
        state: Box::default(),
    };
    let mut at = 0;
    while at + 8 <= size {
        // SAFETY: inside the stream.
        let kind = unsafe { stream.add(at).cast::<u32>().read_unaligned() };
        let Some((length, stage)) = subobject(kind) else {
            tracing::warn!(kind, at, "pipeline subobject of unknown size; the rest is ignored");
            break;
        };
        if at + length > size {
            tracing::warn!(kind, at, "pipeline subobject runs past the stream; the rest is ignored");
            break;
        }
        if kind == 0 {
            // SAFETY: the root signature subobject holds a pointer at +8.
            parsed.root = unsafe { stream.add(at + 8).cast::<This>().read_unaligned() };
        }
        if let Some(stage) = stage {
            parsed.compute |= stage == "compute";
            // SAFETY: a shader subobject has its bytecode at +8.
            let code = unsafe { stream.add(at + 8).cast::<Bytecode>().read_unaligned() };
            parsed.shaders.extend(copy(stage, &code));
        }
        #[cfg(windows)]
        // SAFETY: a whole subobject of this kind lies at `at`.
        unsafe {
            parsed.state.read(kind, stream.add(at))
        };
        at += length;
    }
    parsed
}

/// Device 0x2b0: a pipeline from a stream.
pub(crate) extern "system" fn create_stream(_: This, desc: *const StreamDesc, iid: *const Iid, out: *mut This) -> HRESULT {
    // SAFETY: the title passes a description (null is tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    if desc.stream.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the title passes `size` bytes of stream.
    let parsed = unsafe { parse(desc.stream, desc.size) };
    let kind = if parsed.compute {
        Kind::Compute
    } else {
        #[cfg(windows)]
        let state = Some(parsed.state);
        #[cfg(not(windows))]
        let state = None;
        Kind::Graphics(state)
    };
    hand_out(parsed.root, parsed.shaders, kind, iid, out)
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(PIPELINE, iid, object::is(iid, &iids()).then_some(this), out)
}

extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<Pipeline>(this)
}

/// IUnknown 3, object 4, device child 1, pipeline 3 (cached blob and the
/// newer ones: not asked of a console pipeline).
static FUNCTIONS: Table<24> = Table({
    let mut f = object::d3d12_object(object::missing_table::<PIPELINE, 24>());
    f[0] = query as *const ();
    f[2] = release as *const ();
    f[7] = object::parent_device as *const ();
    f
});

#[cfg(test)]
mod tests {
    use super::*;

    fn code(bytes: &[u8]) -> Bytecode {
        Bytecode { code: bytes.as_ptr(), size: bytes.len() }
    }

    #[test]
    fn containers_are_shared_by_content() {
        let a = shader("vertex", b"pipeline-test-shared");
        let b = shader("pixel", b"pipeline-test-shared");
        assert!(Arc::ptr_eq(&a, &b));
        assert_ne!(a.hash, shader("vertex", b"pipeline-test-other").hash);
    }

    #[test]
    fn a_stream_gives_root_shaders_and_kind() {
        let vertex = b"pipeline-test-vertex".to_vec();
        let pixel = b"pipeline-test-pixel".to_vec();
        let root = 0x1234usize as This;
        let mut stream: Vec<u8> = Vec::new();
        let mut put = |kind: u32, body: &[u8], size: usize| {
            let start = stream.len();
            stream.extend(kind.to_le_bytes());
            stream.extend([0u8; 4]);
            stream.extend(body);
            stream.resize(start + size, 0);
        };
        put(0, &(root as usize).to_le_bytes(), 16);
        let v = code(&vertex);
        let p = code(&pixel);
        let as_bytes = |c: &Bytecode| [(c.code as usize).to_le_bytes(), c.size.to_le_bytes()].concat();
        put(1, &as_bytes(&v), 24);
        put(2, &as_bytes(&p), 24);
        put(13, &[], 8); // depth format: whatever it is, it is 8 bytes
        // SAFETY: the stream is whole.
        let parsed = unsafe { parse(stream.as_ptr(), stream.len()) };
        assert_eq!(parsed.root, root);
        assert!(!parsed.compute);
        let stages: Vec<_> = parsed.shaders.iter().map(|s| s.stage).collect();
        assert_eq!(stages, ["vertex", "pixel"]);
    }

    #[test]
    fn an_unknown_subobject_stops_the_walk() {
        let mut stream = 99u32.to_le_bytes().to_vec();
        stream.resize(64, 0);
        // SAFETY: the stream is whole.
        let parsed = unsafe { parse(stream.as_ptr(), stream.len()) };
        assert!(parsed.shaders.is_empty() && parsed.root.is_null());
    }
}
