//! M3 shadows (interfaces §1.17, L23): N+1's sun cascade shadow maps and their matrices, so slides 2-3 can
//! move a shadow that moved between N and N+1 (a car's shadow on still ground) instead of carrying N's.
//!
//! How it works, behind `CMAC_AMD_MUDVISION_SHADOW` (off by default; only under the master, so AMD only):
//! - **Phase.** A draw's phase is the render phase its recording was made in (`crate::cardzones::scope`, which
//!   the thin lists' chunk hand-off puts on whichever thread translates the chunk). While it is one of the
//!   cascade phases (23-26) the draw is looked at. (Not a thread-local set at phase words: a chunk moves to
//!   another thread with no phase word, and would carry that thread's last phase.)
//! - **Draws.** `draw.rs` calls [`cascade_draw`] for a draw with a depth target bound: the depth texture, the
//!   first viewport and the draw's constants (root constants, root views, the first views of its tables). The
//!   first constants that hold a sun cascade's view-projection ([`find_matrix`]: an orthographic, affine matrix,
//!   not a camera) name that phase's cascade. Read on the CPU, as `crate::fgcamera` reads the velocity pass.
//! - **Copy.** At the end of the cascades (`phase::cascades_end`, host.rs submit) [`record_copy`] copies the
//!   first two cascades' depth textures into our own (a ring of 3 slots, so N's maps survive the title
//!   drawing N+1's into the same textures), and [`copied`] notes the group signal behind it.
//! - **Slides.** [`maps_for`] gives the slide pass N+1's and N's maps, each with a matrix that takes N+1's screen
//!   (NDC x, y and its device depth) straight to the map's texel space (u, v, depth, w): the cascade matrix with
//!   its viewport folded in, times the inverse of N+1's camera (`camera::next_camera`). `shadow.hlsl` compares
//!   the two visibilities and scales the warped colour by their lighting ratio.
//! - **Gate.** No cascade matrix in [`GIVE_UP_FRAMES`] frames: the shadow fix stops for the run (the
//!   `mudvision_shadow` 1012 counts show `maps_found` 0, the black box's inputs-missing detector warns).
//!   [`flags`] sets the slide's SHADOW bit only when the maps are there.
//!
//! Matrices are row-major, `m[row][col]`, `out = m · v`. The slide pass puts their bytes into the root
//! constants as they are; HLSL's default column-major packing then reads the transpose, so the shader
//! multiplies `mul(v, m)`.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_D24_UNORM_S8_UINT, DXGI_FORMAT_D32_FLOAT,
    DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
    DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, DXGI_FORMAT_R32_TYPELESS,
    DXGI_FORMAT_R32G8X24_TYPELESS, DXGI_FORMAT_UNKNOWN,
};

use super::Config;
use super::frame::{FrameId, Sent};
use super::phase::CASCADES;

/// The title's screen shadow mask, copied (`CMAC_AMD_MUDVISION_SHADOW_MASK`; a child of this module so it shares the
/// copy helpers).
#[path = "shadowmask.rs"]
pub(crate) mod mask;

pub(crate) struct Maps<'a> {
    /// N+1's first two cascades (the second is the first again when only one was found).
    pub n1: [&'a ID3D12Resource; 2],
    /// N's, the same way.
    pub n: [&'a ID3D12Resource; 2],
    /// N+1's NDC (x, y, device depth, 1) → N+1's first cascade map texels (u, v, depth, w); divide by w.
    pub n1_matrix: [[f32; 4]; 4],
    /// N+1's NDC → N's first cascade map texels, the same way.
    pub n_matrix: [[f32; 4]; 4],
    pub ready: crate::gdfg::mudvision::frame::Sent,
    /// N+1's and N's screen shadow masks (`[n1, n]`, t14 and t15, flags bit 2), only with SHADOW_MASK and N+1's
    /// copy already finished on the card ([`mask::masks_for`]); None: the slide uses the cascades.
    #[allow(dead_code)] // (Read by slide.rs once the integrator binds t14/t15: see `mask`'s notes.)
    pub mask: Option<[&'a ID3D12Resource; 2]>,
}

/// Ring slots of our copies: N's and N+1's maps are read while N+2's are copied.
const SLOTS: usize = 3;
/// Copy sets made in a run (each a size of the title's cascade textures; a quality change makes another).
const MOST_SETS: usize = 4;
/// Frames with cascades looked at and no matrix found before the shadow fix stops for the run.
pub(crate) const GIVE_UP_FRAMES: u32 = 240;
/// Constant bytes looked through for a matrix, per buffer.
const SCAN_BYTES: usize = 1024;
/// Views of a table looked at (descriptors of 32 bytes, as `crate::fgcamera`).
const TABLE_VIEWS: u64 = 4;
const DESCRIPTOR_BYTES: u64 = 32;
/// Draws of one cascade phase whose constants are read before the phase is left alone for the frame.
const TRIES: u8 = 8;
/// Seconds between 1012 events.
const SAY_EVERY_US: u64 = 5_000_000;

/// Whether the shadow fix runs: the master and `CMAC_AMD_MUDVISION_SHADOW`, not given up, and the memory guard's
/// level lets it copy the maps (not at Reduced or Off: `memory::shadow_copy_allowed`). Cheap.
#[inline]
pub(crate) fn wanted() -> bool {
    super::config().shadow
        && super::on()
        && !GAVE_UP.load(Relaxed)
        && super::memory::shadow_copy_allowed(super::memory::current())
}

/// The slide's flag bits this lane decides (`common.hlsl`: 1 SHADOW, 2 SHADOW_MASK): SHADOW only with the switch
/// and the maps found for this slide; SHADOW_MASK only with its switch, the maps, and the game's mask done in
/// time (no mask source yet: callers pass false). Pure.
#[allow(dead_code)] // (slide.rs sets the same bits from `Extra::shadow`; kept for the mask source, L23 note 5.)
pub(crate) fn flags(cfg: &Config, maps_found: bool, mask_in_time: bool) -> u32 {
    let shadow = cfg.master && cfg.shadow && maps_found;
    u32::from(shadow) | (u32::from(shadow && cfg.shadow_mask && mask_in_time) << 1)
}

/// The SRV format of a depth texture copy (the slide pass's view of t7-t10). Pure.
pub(crate) fn srv_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    match f {
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24G8_TYPELESS => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        _ => DXGI_FORMAT_UNKNOWN,
    }
}

fn bytes_per_texel(f: DXGI_FORMAT) -> u64 {
    match srv_format(f) {
        DXGI_FORMAT_R16_UNORM => 2,
        DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => 8,
        _ => 4,
    }
}

// ---- Matrices (pure) ----

type M4 = [[f64; 4]; 4];

fn to64(m: &[[f32; 4]; 4]) -> M4 {
    m.map(|r| r.map(f64::from))
}

fn to32(m: &M4) -> [[f32; 4]; 4] {
    m.map(|r| r.map(|x| x as f32))
}

fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

fn row_len(r: &[f32; 4]) -> f32 {
    (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt()
}

/// A sun cascade's view-projection in 16 constant words, as `m · v` rows: an orthographic projection of a
/// rotation (affine; the three rows of its 3×3 part orthogonal), scaled down (a cascade covers more than a few
/// metres), so neither a camera's projection (not affine) nor a plain view matrix (not scaled). Either storage
/// order is taken (rows of `m · v`, or of `v · m`). None: not such a matrix. Pure.
pub(crate) fn decode_matrix(w: &[f32; 16]) -> Option<[[f32; 4]; 4]> {
    if !w.iter().all(|x| x.is_finite()) {
        return None;
    }
    let rows: [[f32; 4]; 4] = std::array::from_fn(|r| [w[4 * r], w[4 * r + 1], w[4 * r + 2], w[4 * r + 3]]);
    let m = if rows[3] == [0.0, 0.0, 0.0, 1.0] {
        rows
    } else if w[3] == 0.0 && w[7] == 0.0 && w[11] == 0.0 && w[15] == 1.0 {
        std::array::from_fn(|r| std::array::from_fn(|c| rows[c][r]))
    } else {
        return None;
    };
    let len = [row_len(&m[0]), row_len(&m[1]), row_len(&m[2])];
    if len.iter().any(|&l| !(l > 1e-7)) {
        return None;
    }
    for i in 0..3 {
        for j in i + 1..3 {
            let d: f32 = (0..3).map(|k| m[i][k] * m[j][k]).sum();
            if (d / (len[i] * len[j])).abs() > 0.001 {
                return None;
            }
        }
    }
    // A cascade wider than 4 m: x and y scales below 0.5; a square-ish cascade.
    let ratio = len[0] / len[1];
    if len[0] >= 0.5 || len[1] >= 0.5 || !(0.5..=2.0).contains(&ratio) {
        return None;
    }
    Some(m)
}

/// The first cascade matrix in `words` (at a 16-byte step, as constants are packed). Pure.
pub(crate) fn find_matrix(words: &[f32]) -> Option<[[f32; 4]; 4]> {
    (0..words.len().saturating_sub(15)).step_by(4).find_map(|at| {
        let w: &[f32; 16] = words[at..at + 16].try_into().ok()?;
        decode_matrix(w)
    })
}

/// The cascade matrix `m` (world → clip, w = 1) followed by the viewport `[x, y, width, height]` (pixels) on a
/// map of `size` (pixels): world → (u, v, depth, 1) in the map's texture coordinates. Pure.
pub(crate) fn atlas_fold(m: &[[f32; 4]; 4], viewport: [f32; 4], size: [u32; 2]) -> [[f32; 4]; 4] {
    let (sw, sh) = (f64::from(size[0].max(1)), f64::from(size[1].max(1)));
    let [x, y, w, h] = viewport.map(f64::from);
    // u = (x + (cx · 0.5 + 0.5) · w) / sw, v = (y + (0.5 − cy · 0.5) · h) / sh.
    let fold: M4 = [
        [0.5 * w / sw, 0.0, 0.0, (x + 0.5 * w) / sw],
        [0.0, -0.5 * h / sh, 0.0, (y + 0.5 * h) / sh],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    to32(&mul(&fold, &to64(m)))
}

/// A camera's world → clip (with its jitter offsets, as its depth was drawn), the projection
/// `crate::fgcamera::by_cameras` undoes. Pure.
fn camera_matrix(c: &crate::fgcamera::Camera) -> M4 {
    let d = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| f64::from(a[i]) * f64::from(b[i])).sum::<f64>();
    let axis = |a: [f32; 3]| [f64::from(a[0]), f64::from(a[1]), f64::from(a[2]), -d(a, c.position)];
    let view: M4 = [axis(c.right), axis(c.up), axis(c.back), [0.0, 0.0, 0.0, 1.0]];
    let (s, o, z) = (c.scale.map(f64::from), c.offset.map(f64::from), c.depth.map(f64::from));
    let projection: M4 =
        [[s[0], 0.0, o[0], 0.0], [0.0, s[1], o[1], 0.0], [0.0, 0.0, z[0], z[1]], [0.0, 0.0, -1.0, 0.0]];
    mul(&projection, &view)
}

/// The inverse of `m` (cofactors), None when it is singular. Pure.
fn invert(m: &M4) -> Option<M4> {
    let a: [f64; 16] = std::array::from_fn(|i| m[i / 4][i % 4]);
    let mut inv = [0.0f64; 16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11]
        - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11]
        + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11]
        - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10]
        + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11]
        + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11]
        - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11]
        + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10]
        - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7]
        - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7]
        + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7]
        - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6]
        + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7]
        + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7]
        - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7]
        + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6]
        - a[8] * a[2] * a[5];
    let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    if !det.is_finite() || det.abs() < 1e-30 {
        return None;
    }
    Some(std::array::from_fn(|r| std::array::from_fn(|c| inv[4 * r + c] / det)))
}

/// N+1's NDC (x, y, device depth, 1) → a map's texels (u, v, depth, w): `texels` (world → texels,
/// [`atlas_fold`]) times the inverse of `next`'s camera. None: the camera does not invert. Pure.
pub(crate) fn screen_to_shadow(next: &crate::fgcamera::Camera, texels: &[[f32; 4]; 4]) -> Option<[[f32; 4]; 4]> {
    let m = mul(&to64(texels), &invert(&camera_matrix(next))?);
    m.iter().flatten().all(|x| x.is_finite()).then(|| to32(&m))
}

// ---- The maps-found gate (pure) ----

/// Frames with cascades looked at, and how many found a matrix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gate {
    pub frames: u32,
    pub found: u32,
}

impl Gate {
    /// One frame's verdict: true when its first cascade was found.
    pub(crate) fn frame(&mut self, found: bool) {
        self.frames = self.frames.saturating_add(1);
        self.found = self.found.saturating_add(u32::from(found));
    }
    /// No matrix in [`GIVE_UP_FRAMES`] frames: the cascades are not what this lane looks for.
    pub(crate) fn gave_up(&self) -> bool {
        self.found == 0 && self.frames >= GIVE_UP_FRAMES
    }
}

// ---- Runtime ----

/// One cascade as its draws showed it.
struct Cascade {
    phase: u8,
    texture: Arc<crate::resource::HostTexture>,
    viewport: [f32; 4],
    matrix: [[f32; 4]; 4],
}

/// Our copies of one size of cascade texture: a texture per slot, made once and kept for the run (so
/// [`maps_for`] can lend them as `'static`).
struct CopySet {
    desc: D3D12_RESOURCE_DESC,
    slots: [ID3D12Resource; SLOTS],
}

/// One frame's copied maps.
#[derive(Clone, Copy)]
struct Copied {
    id: FrameId,
    textures: [&'static ID3D12Resource; 2],
    /// World → the first cascade's texels.
    texels: [[f32; 4]; 4],
    ready: Option<Sent>,
}

#[derive(Default)]
struct Window {
    frames: u64,
    found: u64,
    started_us: u64,
}

#[derive(Default)]
struct Store {
    /// This frame's cascades so far, one per phase (the newest wins).
    pending: Vec<Cascade>,
    sets: Vec<&'static CopySet>,
    /// The state of each set's slot textures (`sets[i]`, slot).
    states: Vec<[D3D12_RESOURCE_STATES; SLOTS]>,
    copied: [Option<Copied>; SLOTS],
    gate: Gate,
    window: Window,
}

// SAFETY: the textures and the copies' COM pointers are only used under the lock or as `'static` references
// to objects that are never released; D3D12 resources are free-threaded.
unsafe impl Send for Store {}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
static GAVE_UP: AtomicBool = AtomicBool::new(false);
/// Bumped at each copy: a thread's "this phase is done" mark of an older frame no longer holds.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static READS: AtomicU64 = AtomicU64::new(0);
static MAPS_GIVEN: AtomicU64 = AtomicU64::new(0);
/// Copies refused because the slot already held the frame or a later one ([`slot_use`]).
static REFUSED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// (phase, generation, tries) of the thread's last looks.
    static DONE: Cell<(u8, u64, u8)> = const { Cell::new((0, u64::MAX, 0)) };
}

fn store() -> std::sync::MutexGuard<'static, Option<Store>> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

/// Via `phase::edge`. Nothing to do: [`cascade_draw`] takes the phase of the recording it translates
/// (`crate::cardzones::scope`), which moves with a chunk to another thread; a per-thread value set here did not
/// (review 2026-12-29). Kept so the edge hook stays one line; the integrator may drop the call.
#[inline]
pub(crate) fn at_cascade_edge(_list: &crate::host::HostList, _phase: u8) {}

/// The cascade phase (23-26) of the phase name `scope` (the recording's render phase), 0 for any other. Pure
/// but for `phase::number_of`'s per-thread cache.
pub(crate) fn cascade_of(scope: Option<&'static str>) -> u8 {
    scope.and_then(super::phase::number_of).filter(|p| CASCADES.contains(p)).unwrap_or(0)
}

/// draw.rs: a draw with a depth target `depth` (the depth view's title resource) and the first viewport
/// `[x, y, width, height]`, its root constants `roots`, root views `views` (address, size) and descriptor
/// tables `tables` (first handles). While the thread is in a cascade phase, the first constants that hold a
/// cascade matrix name the phase's cascade. Call only while [`wanted`]; cheap after the phase's first find.
pub(crate) fn cascade_draw(depth: crate::object::This, viewport: [f32; 4], tables: &[u64], views: &[(u64, u64)], roots: &[&[u32]]) {
    let phase = cascade_of(crate::cardzones::scope());
    if phase == 0 || !wanted() {
        return;
    }
    let generation = GENERATION.load(Relaxed);
    let (done_phase, done_generation, tries) = DONE.with(Cell::get);
    let tries = if done_phase == phase && done_generation == generation { tries } else { 0 };
    if tries >= TRIES {
        return;
    }
    let found = find_in_constants(tables, views, roots);
    DONE.with(|d| d.set((phase, generation, if found.is_some() { TRIES } else { tries + 1 })));
    let Some(matrix) = found else { return };
    let Some(texture) = crate::resource::host_copy(depth) else { return };
    READS.fetch_add(1, Relaxed);
    let mut guard = store();
    let s = guard.get_or_insert_with(Store::default);
    s.pending.retain(|c| c.phase != phase);
    s.pending.push(Cascade { phase, texture, viewport, matrix });
}

/// A cascade matrix in a draw's constants: root constants first, then root views, then its tables' views.
fn find_in_constants(tables: &[u64], views: &[(u64, u64)], roots: &[&[u32]]) -> Option<[[f32; 4]; 4]> {
    for words in roots {
        let floats: Vec<f32> = words.iter().map(|&w| f32::from_bits(w)).collect();
        if let Some(m) = find_matrix(&floats) {
            return Some(m);
        }
    }
    for &(address, size) in views {
        if let Some(m) = read_constants(address, size).and_then(|w| find_matrix(&w)) {
            return Some(m);
        }
    }
    for &table in tables {
        for i in 0..TABLE_VIEWS {
            let Some(handle) = table.checked_add(i * DESCRIPTOR_BYTES) else { break };
            if let Some(crate::descriptor::View::Constant(address, size)) = crate::descriptor::view(handle)
                && let Some(m) = read_constants(address, u64::from(size)).and_then(|w| find_matrix(&w))
            {
                return Some(m);
            }
        }
    }
    None
}

/// The first [`SCAN_BYTES`] of a constant buffer at `address`, as floats; none in a buffer the card owns.
fn read_constants(address: u64, size: u64) -> Option<Vec<f32>> {
    let len = usize::try_from(size.min(SCAN_BYTES as u64)).ok()? & !3;
    if address == 0 || len < 64 || crate::regions::touches_taken(address as usize, len) {
        return None;
    }
    let mut bytes = vec![0u8; len];
    if !crate::host::read_into(address as *const u8, &mut bytes) {
        return None;
    }
    Some(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

fn transition(list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) {
    if from == to {
        return;
    }
    let barrier = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer for the call only; the barrier is never dropped as an owner.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    };
    // SAFETY: a list of ours, open; the texture is ours and alive.
    unsafe { list.ResourceBarrier(&[barrier]) };
}

/// The flags of our copy of a texture with `flags`: the title's, less "no shader reads" (the slide reads ours). Pure.
pub(crate) fn copy_flags(flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_FLAGS {
    D3D12_RESOURCE_FLAGS(flags.0 & !D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0)
}

/// Whether a cascade texture of `desc` can be copied for the slide: one plain 2D level with a depth format. Pure.
pub(crate) fn copyable(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1
        && srv_format(desc.Format) != DXGI_FORMAT_UNKNOWN
}

/// What a copy of frame `id` into a ring slot that holds `held` does: write it, or leave it (the slot already
/// holds `id`: a second copy point for the same frame would rewrite textures a slide may be reading with no wait
/// against it; or it holds a later frame: this copy is out of order). Pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotUse {
    Write,
    Again,
    Older,
}

pub(crate) fn slot_use(held: Option<FrameId>, id: FrameId) -> SlotUse {
    match held {
        Some(h) if h == id => SlotUse::Again,
        Some(h) if h > id => SlotUse::Older,
        _ => SlotUse::Write,
    }
}

/// The copy set for textures like `desc`, made now if none is (at most [`MOST_SETS`] in a run).
fn set_for(s: &mut Store, device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<usize> {
    let same = |d: &D3D12_RESOURCE_DESC| {
        d.Width == desc.Width && d.Height == desc.Height && d.Format == desc.Format && d.Flags == desc.Flags
    };
    if let Some(i) = s.sets.iter().position(|set| same(&set.desc)) {
        return Some(i);
    }
    if s.sets.len() >= MOST_SETS {
        return None;
    }
    let ours = D3D12_RESOURCE_DESC { Flags: copy_flags(desc.Flags), ..*desc };
    let made: Option<Vec<ID3D12Resource>> = (0..SLOTS)
        .map(|_| {
            let mut texture: Option<ID3D12Resource> = None;
            // SAFETY: plain committed texture of the title's own description.
            unsafe {
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &ours,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut texture,
                )
            }
            .ok()?;
            texture
        })
        .collect();
    let slots: [ID3D12Resource; SLOTS] = made?.try_into().ok()?;
    super::memory::made(desc.Width * u64::from(desc.Height) * bytes_per_texel(desc.Format) * SLOTS as u64);
    tracing::info!(width = desc.Width, height = desc.Height, format = desc.Format.0, "mud-vision: shadow map copies made");
    s.sets.push(Box::leak(Box::new(CopySet { desc: *desc, slots })));
    s.states.push([D3D12_RESOURCE_STATE_COPY_DEST; SLOTS]);
    Some(s.sets.len() - 1)
}

/// host.rs submit, graphics queue: our own list placed after list `phase::cascades_end`. Copies this frame's
/// first two cascade textures (`id`'s, N+1's) into slot `id % 3`, bracketing the title's textures with
/// `crate::barriers::bracket(.., ACCESS_COPY_SOURCE)` and putting them back. False: nothing to copy (no
/// cascade matrix found this frame, an array or multi-level map, no room for another copy set) → no slide
/// uses shadows against this frame; or (review 2026-12-29) the slot already holds `id` or a later frame: a
/// second copy point of one frame is refused (counted in [`refused`]) rather than rewrite textures a slide may
/// be reading on the present queue with no wait against it. Everything is checked before anything is recorded,
/// so the tracked states only change on true (the list is submitted only then).
pub(crate) fn record_copy(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, id: FrameId) -> bool {
    if !wanted() {
        return false;
    }
    GENERATION.fetch_add(1, Relaxed);
    let mut guard = store();
    let s = guard.get_or_insert_with(Store::default);
    let pending = std::mem::take(&mut s.pending);
    let slot = (id.0 % SLOTS as u64) as usize;
    if slot_use(s.copied[slot].map(|c| c.id), id) != SlotUse::Write {
        REFUSED.fetch_add(1, Relaxed);
        return false;
    }
    let first = pending.iter().find(|c| c.phase == CASCADES[0]);
    s.gate.frame(first.is_some());
    s.window.frames += 1;
    s.window.found += u64::from(first.is_some());
    mask::cascade_frame();
    say(s);
    if s.gate.gave_up() {
        if !GAVE_UP.swap(true, Relaxed) {
            tracing::warn!(frames = s.gate.frames, "mud-vision: no sun cascade matrix found; the shadow fix stops for this run");
            emit(s);
        }
        return false;
    }
    let Some(first) = first else { return false };
    let second = pending.iter().find(|c| c.phase == CASCADES[1]).unwrap_or(first);
    // (First every check and the copy sets: nothing is recorded, and no state noted, unless both can be copied.)
    let mut plan: Vec<(&Cascade, usize)> = Vec::with_capacity(2);
    for cascade in [first, second] {
        // SAFETY: the title's texture is held by the Arc.
        let desc = unsafe { cascade.texture.texture.GetDesc() };
        if !copyable(&desc) {
            return false;
        }
        let Some(i) = set_for(s, &host.device, &desc) else { return false };
        plan.push((cascade, i));
    }
    let mut textures: Vec<&'static ID3D12Resource> = Vec::with_capacity(2);
    let mut done: Vec<(*const crate::resource::HostTexture, &'static ID3D12Resource)> = Vec::new();
    for (cascade, i) in plan {
        let key = Arc::as_ptr(&cascade.texture);
        if let Some(&(_, t)) = done.iter().find(|(k, _)| *k == key) {
            textures.push(t);
            continue;
        }
        let ours: &'static ID3D12Resource = &s.sets[i].slots[slot];
        let (there, back) = crate::barriers::bracket(&cascade.texture, crate::barriers::ACCESS_COPY_SOURCE);
        crate::barriers::record_textures(list, &there);
        transition(list, ours, s.states[i][slot], D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: same description, ours in COPY_DEST, the title's in a copy-source layout.
        unsafe { list.CopyResource(ours, &cascade.texture.texture) };
        crate::barriers::record_textures(list, &back);
        transition(list, ours, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        s.states[i][slot] = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        done.push((key, ours));
        textures.push(ours);
    }
    // SAFETY: as above.
    let size = unsafe { first.texture.texture.GetDesc() };
    let texels = atlas_fold(&first.matrix, first.viewport, [size.Width as u32, size.Height]);
    s.copied[slot] = Some(Copied { id, textures: [textures[0], textures[1]], texels, ready: None });
    true
}

/// The copy list's group signal arrived (`HostList::after_group_signal`): `id`'s maps are ready at `sent`.
pub(crate) fn copied(id: FrameId, sent: Sent) {
    if let Some(s) = store().as_mut()
        && let Some(c) = s.copied.iter_mut().flatten().find(|c| c.id == id)
    {
        c.ready = Some(sent);
    }
    if let Some(f) = super::frame::ring().get_mut(id) {
        f.shadow_ready = Some(sent);
    }
}

/// N+1's and N's maps for the slides of N, with N+1's camera (`camera::next_camera`). None: off, either frame's
/// maps not copied, N+1's copy not yet signalled, or no N+1 camera.
pub(crate) fn maps_for(n: FrameId) -> Option<Maps<'static>> {
    if !wanted() {
        return None;
    }
    let (now, next) = {
        let guard = store();
        let s = guard.as_ref()?;
        let find = |id: FrameId| s.copied.iter().flatten().find(|c| c.id == id).copied();
        (find(n)?, find(FrameId(n.0 + 1))?)
    };
    let ready = next.ready?;
    let camera = super::camera::next_camera(n)?;
    let maps = Maps {
        n1: next.textures,
        n: now.textures,
        n1_matrix: screen_to_shadow(&camera, &next.texels)?,
        n_matrix: screen_to_shadow(&camera, &now.texels)?,
        ready,
        mask: mask::masks_for(n),
    };
    MAPS_GIVEN.fetch_add(1, Relaxed);
    Some(maps)
}

/// 1012 every 5 s (maps_found, read_in_place, mask_in_time, frames), from the copy point.
fn say(s: &mut Store) {
    let now = now_us();
    if s.window.started_us == 0 {
        s.window.started_us = now.max(1);
        return;
    }
    if now.saturating_sub(s.window.started_us) >= SAY_EVERY_US {
        emit(s);
        s.window = Window { started_us: now.max(1), ..Window::default() };
    }
}

fn emit(s: &Store) {
    // Copies only: the maps are never read in place (the title draws N+1's into N's textures). mask_in_time: slides
    // given the screen masks since the last 1012 (`mask::masks_for`).
    let (in_time, late) = mask::take_counts();
    super::events::emit(super::events::SHADOW, 0, [s.window.found, 0, in_time, s.window.frames]);
    tracing::debug!(
        reads = READS.load(Relaxed),
        given = MAPS_GIVEN.load(Relaxed),
        found = s.window.found,
        frames = s.window.frames,
        mask_in_time = in_time,
        mask_late = late,
        refused = REFUSED.load(Relaxed) + mask::refused(),
        "mud-vision: shadow maps"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sun view-projection: rotation `r` (rows), the cascade `half` metres each side, depth over `range`.
    fn sun(half: f32, range: f32, at: [f32; 3]) -> [[f32; 4]; 4] {
        // Light looking down and a bit across: right, up, back orthonormal.
        let s = std::f32::consts::FRAC_1_SQRT_2;
        let r = [[1.0, 0.0, 0.0], [0.0, s, s], [0.0, -s, s]];
        let scale = [1.0 / half, 1.0 / half, 1.0 / range];
        std::array::from_fn(|i| {
            if i == 3 {
                return [0.0, 0.0, 0.0, 1.0];
            }
            let row = r[i].map(|x| x * scale[i]);
            let t = -(row[0] * at[0] + row[1] * at[1] + row[2] * at[2]) + if i == 2 { 0.5 } else { 0.0 };
            [row[0], row[1], row[2], t]
        })
    }

    fn flat(m: &[[f32; 4]; 4]) -> [f32; 16] {
        std::array::from_fn(|i| m[i / 4][i % 4])
    }

    fn apply(m: &[[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|r| (0..4).map(|c| m[r][c] * v[c]).sum())
    }

    #[test]
    fn decodes_a_cascade_in_either_order() {
        let m = sun(40.0, 500.0, [10.0, 20.0, 5.0]);
        assert_eq!(decode_matrix(&flat(&m)), Some(m));
        let t: [[f32; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| m[c][r]));
        assert_eq!(decode_matrix(&flat(&t)), Some(m));
    }

    #[test]
    fn refuses_cameras_views_and_junk() {
        // A perspective projection: not affine.
        let p = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.7, 0.0, 0.0], [0.0, 0.0, 0.0, 0.1], [0.0, 0.0, -1.0, 0.0]];
        assert_eq!(decode_matrix(&flat(&p)), None);
        // A plain view matrix (unit scales).
        let v = sun(1.0, 1.0, [3.0, 4.0, 5.0]);
        assert_eq!(decode_matrix(&flat(&v)), None);
        // Identity, zeros, NaN, a shear.
        let mut i = [0.0; 16];
        for k in 0..4 {
            i[5 * k] = 1.0;
        }
        assert_eq!(decode_matrix(&i), None);
        assert_eq!(decode_matrix(&[0.0; 16]), None);
        let mut n = flat(&sun(40.0, 500.0, [0.0; 3]));
        n[0] = f32::NAN;
        assert_eq!(decode_matrix(&n), None);
        let mut sheared = sun(40.0, 500.0, [0.0; 3]);
        sheared[0][1] = 0.02;
        assert_eq!(decode_matrix(&flat(&sheared)), None);
        // Too unequal x and y scales.
        let mut long = sun(40.0, 500.0, [0.0; 3]);
        long[0] = long[0].map(|x| x * 4.0);
        assert_eq!(decode_matrix(&flat(&long)), None);
    }

    #[test]
    fn finds_a_matrix_after_other_constants() {
        let m = sun(20.0, 300.0, [1.0, 2.0, 3.0]);
        let mut words = vec![0.5f32; 8];
        words.extend(flat(&m));
        words.extend([1.0; 4]);
        assert_eq!(find_matrix(&words), Some(m));
        // Not at a 16-byte step: not found.
        let mut off = vec![0.5f32; 2];
        off.extend(flat(&m));
        assert_eq!(find_matrix(&off), None);
        assert_eq!(find_matrix(&[]), None);
    }

    #[test]
    fn atlas_fold_maps_clip_to_the_viewport() {
        let id: [[f32; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| f32::from(u8::from(r == c))));
        // Right half of a 2048 × 1024 atlas.
        let f = atlas_fold(&id, [1024.0, 0.0, 1024.0, 1024.0], [2048, 1024]);
        let corner = apply(&f, [-1.0, 1.0, 0.25, 1.0]);
        assert!((corner[0] - 0.5).abs() < 1e-6 && corner[1].abs() < 1e-6 && corner[2] == 0.25);
        let other = apply(&f, [1.0, -1.0, 0.0, 1.0]);
        assert!((other[0] - 1.0).abs() < 1e-6 && (other[1] - 1.0).abs() < 1e-6);
    }

    fn camera() -> crate::fgcamera::Camera {
        let s = std::f32::consts::FRAC_1_SQRT_2;
        crate::fgcamera::Camera {
            position: [5.0, -3.0, 2.0],
            right: [s, s, 0.0],
            up: [0.0, 0.0, 1.0],
            back: [s, -s, 0.0],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.0004, -0.0003],
            depth: [0.0, 0.1],
            viewport: [1920.0, 1080.0],
        }
    }

    #[test]
    fn screen_to_shadow_lands_where_the_world_point_does() {
        let c = camera();
        let texels = atlas_fold(&sun(50.0, 400.0, [0.0; 3]), [0.0, 0.0, 2048.0, 2048.0], [2048, 2048]);
        let m = screen_to_shadow(&c, &texels).expect("inverts");
        for (p, depth) in [([0.3f32, 0.6f32], 0.01f32), ([0.5, 0.5], 0.002), ([0.9, 0.1], 0.05)] {
            // The world point under (p, depth) by the camera (as fgcamera::by_cameras does).
            let z = -c.depth[1] / (depth + c.depth[0]);
            let ndc = [p[0] * 2.0 - 1.0, 1.0 - p[1] * 2.0];
            let v = [-z * (ndc[0] + c.offset[0]) / c.scale[0], -z * (ndc[1] + c.offset[1]) / c.scale[1], z];
            let w: [f32; 3] = std::array::from_fn(|i| c.position[i] + v[0] * c.right[i] + v[1] * c.up[i] + v[2] * c.back[i]);
            let want = apply(&texels, [w[0], w[1], w[2], 1.0]);
            let got = apply(&m, [ndc[0], ndc[1], depth, 1.0]);
            for k in 0..3 {
                assert!((got[k] / got[3] - want[k]).abs() < 1e-3, "{k}: {} vs {}", got[k] / got[3], want[k]);
            }
        }
    }

    #[test]
    fn inverse_round_trips() {
        let m = camera_matrix(&camera());
        let i = invert(&m).expect("invertible");
        let one = mul(&m, &i);
        for r in 0..4 {
            for c in 0..4 {
                assert!((one[r][c] - if r == c { 1.0 } else { 0.0 }).abs() < 1e-9);
            }
        }
        assert!(invert(&[[0.0; 4]; 4]).is_none());
    }

    fn cfg(master: bool, shadow: bool, mask: bool) -> Config {
        let mut c = *super::super::config();
        c.master = master;
        c.shadow = shadow;
        c.shadow_mask = mask;
        c
    }

    #[test]
    fn flags_need_the_switches_and_the_maps() {
        assert_eq!(flags(&cfg(true, true, false), true, false), 1);
        assert_eq!(flags(&cfg(true, true, false), false, false), 0, "maps not found: off");
        assert_eq!(flags(&cfg(true, false, true), true, true), 0, "SHADOW off");
        assert_eq!(flags(&cfg(false, true, true), true, true), 0, "master off");
        assert_eq!(flags(&cfg(true, true, true), true, false), 1, "mask late");
        assert_eq!(flags(&cfg(true, true, true), true, true), 3);
    }

    #[test]
    fn gate_gives_up_only_without_any_find() {
        let mut g = Gate::default();
        for _ in 0..GIVE_UP_FRAMES - 1 {
            g.frame(false);
        }
        assert!(!g.gave_up());
        g.frame(false);
        assert!(g.gave_up());
        let mut h = Gate::default();
        h.frame(true);
        for _ in 0..GIVE_UP_FRAMES * 2 {
            h.frame(false);
        }
        assert!(!h.gave_up(), "found once: the cascades are there");
    }

    #[test]
    fn srv_formats_of_depth() {
        assert_eq!(srv_format(DXGI_FORMAT_D32_FLOAT), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(srv_format(DXGI_FORMAT_R32_TYPELESS), DXGI_FORMAT_R32_FLOAT);
        assert_eq!(srv_format(DXGI_FORMAT_D16_UNORM), DXGI_FORMAT_R16_UNORM);
        assert_eq!(srv_format(DXGI_FORMAT_D24_UNORM_S8_UINT), DXGI_FORMAT_R24_UNORM_X8_TYPELESS);
        assert_eq!(srv_format(DXGI_FORMAT_D32_FLOAT_S8X24_UINT), DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS);
        assert_eq!(srv_format(DXGI_FORMAT_UNKNOWN), DXGI_FORMAT_UNKNOWN);
        assert_eq!(bytes_per_texel(DXGI_FORMAT_D32_FLOAT_S8X24_UINT), 8);
    }

    #[test]
    fn fragment_compiles_and_is_used() {
        use windows::core::s;
        const KERNEL: &str = concat!(
            include_str!("common.hlsl"),
            include_str!("shadow.hlsl"),
            "[RootSignature(RS)] [numthreads(8, 8, 1)] void main(uint3 id : SV_DispatchThreadID) {\n",
            "  float3 c = mv_shadow_adjust(MvN[id.xy].rgb, int2(id.xy), MvNextDepth[id.xy]);\n",
            "  c = mv_shadow_adjust_at(c, float2(0.25, 0.5), float2(0.3, 0.5), MvNextDepth[id.xy]);\n",
            "  MvOut[id.xy] = float4(c, 1);\n}\n"
        );
        crate::host::compile(KERNEL, s!("main"), s!("cs_5_1")).expect("shadow.hlsl compiles");
        // And the whole slide source still compiles with the fragment in it.
        crate::host::compile(super::super::slide::SOURCE, s!("slide"), s!("cs_5_1")).expect("slide source compiles");
    }

    /// `shadow.hlsl`'s `mv_shadow_factor`, line for line (the shader is not run in tests).
    fn factor(now: f32, next: f32, t: f32) -> f32 {
        const SHADE: f32 = 0.45;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let l = lerp(now, next, t.max(0.0)).clamp(0.0, 1.0);
        lerp(SHADE, 1.0, l) / lerp(SHADE, 1.0, now)
    }

    #[test]
    fn the_shadow_change_follows_the_slide_fraction() {
        let shade = 0.45f32;
        // A shadow moving off a lit point: none of N+1's change at a = 0, half at 0.5, all at 1.
        assert!((factor(0.0, 1.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((factor(0.0, 1.0, 0.5) - (shade + 0.5 * (1.0 - shade)) / shade).abs() < 1e-6);
        assert!((factor(0.0, 1.0, 1.0) - 1.0 / shade).abs() < 1e-6);
        // Carried on past N+1: kept at fully lit, never brighter.
        assert!((factor(0.0, 1.0, 1.5) - 1.0 / shade).abs() < 1e-6);
        assert!((factor(1.0, 0.0, 1.5) - shade).abs() < 1e-6);
        // No change between the frames: no change at any a.
        for t in [0.0, 0.3, 1.0, 1.4] {
            assert!((factor(0.6, 0.6, t) - 1.0).abs() < 1e-6);
        }
        let src = include_str!("shadow.hlsl");
        assert!(src.contains("saturate(lerp(now, next, max(t, 0.0)))"), "the mirror above matches the shader");
        assert!(src.contains("mv_shadow_factor(now, next, a)"), "the step uses the slide's own fraction");
    }

    #[test]
    fn the_world_point_comes_from_the_landing_and_its_own_depth() {
        let src = include_str!("shadow.hlsl");
        // The NDC is built from q (N+1's point), not the output pixel.
        assert!(src.contains("float4(q.x * 2.0 - 1.0, 1.0 - q.y * 2.0, depth_n1, 1.0)"));
        // Without the slide's landing, the depth is read at the landing found here, not taken from the caller.
        assert!(src.contains("MvNextDepth.Load(int3(at, 0)).r"));
        assert!(src.contains("return mv_shadow_adjust_at(c, q, saturate(q + m), d);"));
    }

    #[test]
    fn a_draw_takes_its_recordings_cascade_phase() {
        assert_eq!(cascade_of(Some("phase 23: cascade shadows 0")), 23);
        assert_eq!(cascade_of(Some("phase 26: cascade shadows 3")), 26);
        assert_eq!(cascade_of(Some("phase 22: cascade shadows")), 0, "the parent phase draws no cascade");
        assert_eq!(cascade_of(Some("phase 67: g-buffer, opaque")), 0);
        assert_eq!(cascade_of(None), 0);
    }

    #[test]
    fn a_draw_on_a_thread_that_last_translated_a_cascade_is_not_a_cascade() {
        // The review's case: a thread whose last chunk was in cascade 23 now translates a G-buffer chunk. The
        // chunk hand-off sets the recording's phase (`cardzones::title_records`); the draw takes that one.
        let before = crate::cardzones::title_records(Some("phase 23: cascade shadows 0"));
        assert_eq!(cascade_of(crate::cardzones::scope()), 23);
        crate::cardzones::title_records(Some("phase 67: g-buffer, opaque"));
        assert_eq!(cascade_of(crate::cardzones::scope()), 0);
        crate::cardzones::title_records(before);
    }

    #[test]
    fn a_frame_is_copied_once_and_never_over_a_later_one() {
        assert_eq!(slot_use(None, FrameId(5)), SlotUse::Write);
        assert_eq!(slot_use(Some(FrameId(2)), FrameId(5)), SlotUse::Write);
        assert_eq!(slot_use(Some(FrameId(5)), FrameId(5)), SlotUse::Again, "a second copy point of one frame");
        assert_eq!(slot_use(Some(FrameId(8)), FrameId(5)), SlotUse::Older);
    }

    #[test]
    fn copies_are_readable_and_only_plain_depth_maps_are_taken() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_DIMENSION_TEXTURE3D};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        let flags = D3D12_RESOURCE_FLAGS(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 | D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0);
        assert_eq!(copy_flags(flags), D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
        let map = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 2048,
            Height: 2048,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_D32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        assert!(copyable(&map));
        assert!(!copyable(&D3D12_RESOURCE_DESC { DepthOrArraySize: 4, ..map }), "an array");
        assert!(!copyable(&D3D12_RESOURCE_DESC { MipLevels: 2, ..map }));
        assert!(!copyable(&D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..map }));
        assert!(!copyable(&D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, ..map }));
        assert!(!copyable(&D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..map }));
    }

    #[test]
    fn off_by_default() {
        assert!(!wanted());
        assert!(maps_for(FrameId(1)).is_none());
        assert_eq!(flags(super::super::config(), true, true), 0);
    }
}
