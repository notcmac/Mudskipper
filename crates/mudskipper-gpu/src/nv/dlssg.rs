//! NVIDIA only: DLSS frame generation between the title's presented frames,
//! through NGX ([`super::ngx`]), in place of Mudskipper's own frame
//! generation (FidelityFX's, `crate::framegen`), which stays in the program.
//!
//! On an NVIDIA card it is on by default (the user's word, 2026-12-05: keep
//! Mudskipper's own, off where an NVIDIA card is). `MUD_NV_DLSSG=1`, `2` or
//! `3`: that many frames generated to each of the title's (2x to 4x; 1 by
//! default), within what NGX offers; `MUD_NV_DLSSG=0`: Mudskipper's own.
//! Frames are generated while the frame generation switch is on (the
//! launcher's `-FrameGen`, `MUD_FSR_FRAMEGEN`, and the menu's switch,
//! `crate::live::FRAMEGEN`), as Mudskipper's own are.
//!
//! Which of the two runs is decided once, when the swap chain is made
//! ([`replaces_fsr`]): DLSS's when NGX starts and offers frame generation
//! (then FidelityFX's swap chain is not made, `crate::framegen::Swap::create`,
//! and its prepare pass is not recorded); Mudskipper's own when it does not
//! (no driver support, no `nvngx_dlssg.dll` in the DLSS folder), said why.
//!
//! Ported on 2026-12-05 from CNF-Larp v2026.12.05
//! (`crates/larp-gpu/src/dlssfg.rs`: its DLSS generator; FSR's left out),
//! GPL-3.0. CNF's design, kept:
//!
//! - The frame's depth and motion vectors, which the title names in its
//!   upscaler dispatch and may write again before its present, are copied
//!   where the dispatch stands into textures of ours ([`dispatched`]); they
//!   wait by list until that list is submitted ([`submitted`]).
//! - At a present the frames between the last picture and this one are
//!   generated on a list of ours and the first is shown at once; the others
//!   and the title's own picture, kept in a texture of ours, are shown at
//!   even steps of the title's frame time by a thread of ours ([`pacer`]).
//!   The title's present never waits for any of it.
//! - A count asked for is taken at the title's next present ([`switch`]).
//! - Generation that fails 8 times in a row is given up for the run.
//!
//! What differs here:
//! - The camera: CNF reads the title's viewport record through a hook; here
//!   it is read from the title's velocity pass ([`super::fg_camera`],
//!   Darner's port of VIctory PR #2751), near, far and field of view from
//!   the dispatch.
//! - Our lists are Mudskipper's own host lists, sent through its submission
//!   (`Host::execute_own`), so they run after the title's lists sent before
//!   them, as the presenter's copy does.
//! - Motion vector scale: given as a share of the motion vectors' size
//!   (Streamline's form, which Mudskipper's DLSS constants use and DLSS
//!   upscales right with); `MUD_NV_DLSSG_MVEC=raw` gives FidelityFX's scale
//!   as it is, as CNF does.
//! - Frames presented in two planes, borderless with black sides, or with
//!   the menu open are presented the plain way (nothing generated).
//! - Mudskipper's overlay (fps counter, HUD) is drawn onto each picture we
//!   show after generation, so it is on every frame and never interpolated;
//!   the counter's rates and its "DLSS frame generation" come from here
//!   ([`rate`], [`method_label`]).
//!
//! On an AMD or Intel card nothing here runs.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, IDXGISwapChain3};
use windows::core::Interface;

use super::ngx::{Map, Params, succeeded};
use crate::host::{Host, HostList, transition};

/// `NVSDK_NGX_Feature_FrameGeneration`.
const NGX_FEATURE_FRAME_GENERATION: i32 = 11;

/// The most frames generated to one of the title's (a 4x rate).
const MOST_GENERATED: u32 = 3;

/// The state our input copies are in between the lists that use them.
const INPUT_REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// The state our pictures (the kept frame and the generated ones) are in
/// between the lists that use them.
const PICTURE_REST: D3D12_RESOURCE_STATES =
    D3D12_RESOURCE_STATES(D3D12_RESOURCE_STATE_COPY_SOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0);

/// Evaluations that fail in a row before generation is given up for the run.
const FAILURES_TO_GIVE_UP: u32 = 8;

// FidelityFX's creation flags (`ffx_upscale.h`).
const FFX_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FFX_MV_JITTERED: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The count asked for (`MUD_NV_DLSSG`, 0-3, 1 when unset; 0 when the card
/// is not NVIDIA's).
fn asked_count() -> u32 {
    static ASKED: OnceLock<u32> = OnceLock::new();
    if !super::ngx::asked() {
        return 0;
    }
    *ASKED.get_or_init(|| (super::number("MUD_NV_DLSSG", 1) as u32).min(MOST_GENERATED))
}

/// Whether DLSS frame generation is asked for on this card.
pub(crate) fn asked() -> bool {
    asked_count() > 0
}

/// What NGX offers (the most frames it generates to one), or why not.
static OFFERED: OnceLock<Result<u32, String>> = OnceLock::new();
/// Why generation was given up for the run.
static GAVE_UP: OnceLock<String> = OnceLock::new();

/// What NGX offers; NGX is started on the host device first if it was not
/// (the swap chain may be made before the upscaler's folder is read).
fn offered() -> Result<u32, String> {
    if !asked() {
        return Err("not asked for".to_owned());
    }
    OFFERED
        .get_or_init(|| {
            match crate::host::host() {
                Some(host) => {
                    super::ngx::start(&host.device);
                }
                None => return Err("no host device yet".to_owned()),
            }
            available()
        })
        .clone()
}

/// Decided once, at the first question (the swap chain's making): DLSS frame
/// generation in place of Mudskipper's own.
static IN_PLACE: OnceLock<bool> = OnceLock::new();

/// Whether DLSS frame generation takes the place of Mudskipper's own
/// (FidelityFX's): asked for on an NVIDIA card (the default there) and
/// offered by NGX. Not offered: Mudskipper's own runs, as on other cards.
pub(crate) fn replaces_fsr() -> bool {
    if !asked() {
        return false;
    }
    *IN_PLACE.get_or_init(|| match offered() {
        Ok(most) => {
            tracing::info!(
                "frame generation: DLSS's (NGX, NVIDIA path) in place of Mudskipper's own on this NVIDIA card; at most {most} \
                 generated to each frame of the title ({}x), {} asked (MUD_NV_DLSSG; 0 gives Mudskipper's own back)",
                most + 1,
                asked_count()
            );
            true
        }
        Err(why) => {
            tracing::warn!("frame generation: DLSS's is not there ({why}); Mudskipper's own (FidelityFX's) is used, as on other cards");
            false
        }
    })
}

/// Whether it was decided that DLSS frame generation is in place (no
/// deciding here: for the hot paths).
pub(crate) fn in_place() -> bool {
    IN_PLACE.get().copied().unwrap_or(false)
}

/// The count wanted now: in place of Mudskipper's own, not given up, and
/// the frame generation switch on.
fn wanted() -> u32 {
    if !replaces_fsr() || GAVE_UP.get().is_some() || !crate::live::FRAMEGEN.get() {
        return 0;
    }
    match offered() {
        Ok(most) => asked_count().min(most),
        Err(_) => 0,
    }
}

/// The most frames NGX's feature generates to one of the title's, or why
/// it is not there.
fn available() -> Result<u32, String> {
    let ngx = super::ngx::ngx().ok_or("NGX is not ready (DLSS by NGX's line says why)")?;
    let _held = super::ngx::lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: the core's export; it writes the map's pointer.
    let result = unsafe { (ngx.capability)(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!("NGX gave no capability parameters ({result:#x})"));
    }
    let map = Map { params: caps, layout: ngx.layout };
    let available = map.get_i32(c"FrameGeneration.Available");
    let old_driver = map.get_i32(c"FrameGeneration.NeedsUpdatedDriver");
    let init_result = map.get_i32(c"FrameGeneration.FeatureInitResult");
    let driver = (map.get_u32(c"FrameGeneration.MinDriverVersionMajor"), map.get_u32(c"FrameGeneration.MinDriverVersionMinor"));
    let most = map.get_u32(c"DLSSG.MultiFrameCountMax");
    // SAFETY: a map from the capability call, which the caller destroys.
    unsafe { (ngx.destroy)(caps) };
    if old_driver.is_some_and(|v| v != 0) {
        return Err(format!("frame generation needs a newer driver (at least {:?}.{:?})", driver.0, driver.1));
    }
    if available != Some(1) {
        return Err(format!(
            "frame generation is not available (FrameGeneration.Available {available:?}, FeatureInitResult {init_result:?}; \
             the model nvngx_dlssg.dll is looked for in the DLSS folder, MUD_DLSS_DIR)"
        ));
    }
    Ok(most.unwrap_or(1).clamp(1, MOST_GENERATED))
}

static GENERATED_EACH: AtomicU32 = AtomicU32::new(0);

fn generated_each() -> u32 {
    GENERATED_EACH.load(Relaxed)
}

/// The title's camera as CNF's generator takes it: rows right, up, back and
/// position in the world, and the projection's planes, vertical field of
/// view in degrees and aspect.
#[derive(Clone, Copy, Debug)]
struct Camera {
    matrix: [[f32; 4]; 4],
    near: f32,
    far: f32,
    fov_degrees: f32,
    aspect: f32,
}

/// Our copies of a frame's depth and motion vectors.
struct InputCopies {
    depth: ID3D12Resource,
    vectors: ID3D12Resource,
    /// Width, height and format of the title's two textures.
    made_for: [(u64, u32, i32); 2],
}

// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for InputCopies {}
// SAFETY: as above.
unsafe impl Sync for InputCopies {}

/// A frame's inputs, from its dispatch to its present.
struct Inputs {
    copies: Arc<InputCopies>,
    render: [u32; 2],
    /// The part of the motion vector texture the frame uses.
    vectors_size: [u32; 2],
    vectors_scale: [f32; 2],
    jitter: [f32; 2],
    reset: bool,
    planes: [f32; 2],
    fov: f32,
    depth_inverted: bool,
    vectors_jittered: bool,
    camera: Option<Camera>,
}

static COPIES: Mutex<Option<Arc<InputCopies>>> = Mutex::new(None);

/// Inputs by the number their list was marked with, until it is submitted.
static PENDING: Mutex<Vec<(u64, Inputs)>> = Mutex::new(Vec::new());
static PENDING_ANY: AtomicBool = AtomicBool::new(false);
/// The numbers given (never 0: a list's mark 0 is none).
static NEXT_ID: AtomicU64 = AtomicU64::new(1 << 48);

/// The inputs of the dispatch last submitted, until a present takes them.
static SUBMITTED: Mutex<Option<Inputs>> = Mutex::new(None);

// Since the last line.
static GENERATED: AtomicU64 = AtomicU64::new(0);
static PRESENTED: AtomicU64 = AtomicU64::new(0);
static TITLE_FRAMES: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static NO_INPUTS: AtomicU64 = AtomicU64::new(0);
static NO_CAMERA: AtomicU64 = AtomicU64::new(0);
static STEPPED_ASIDE: AtomicU64 = AtomicU64::new(0);
static RESETS: AtomicU64 = AtomicU64::new(0);
static LATE: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static COPIED: AtomicU64 = AtomicU64::new(0);

/// Since the start, for the overlay's rates ([`rate`]): the title's frames
/// that came to [`present`], and the generated pictures shown.
static RATE_COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Where the overlay's upload slots for our lists begin (the presenter's
/// own lists use those from 0, `crate::host`).
pub(crate) const PANEL_SLOTS_FROM: usize = 64;

/// What the overlay's fps counter names as the maker of generated frames
/// while these are DLSS's (`crate::overlay::ui::counter_lines`).
pub(crate) fn method_label() -> Option<&'static str> {
    in_place().then_some("DLSS frame generation")
}

/// Frame generation's rates over the last second or more, for the
/// overlay's counter and HUD (`crate::overlay::ui::Generation`): the
/// title's frames, and those plus the generated pictures shown (both
/// counted here, so "measured"). `None` while these are not DLSS's.
pub(crate) fn rate() -> Option<crate::overlay::ui::Generation> {
    struct Window {
        since: Instant,
        counts: [u64; 2],
        rate: Option<crate::overlay::ui::Generation>,
    }
    static WINDOW: Mutex<Option<Window>> = Mutex::new(None);
    if !in_place() {
        return None;
    }
    let counts = [RATE_COUNTS[0].load(Relaxed), RATE_COUNTS[1].load(Relaxed)];
    let mut window = held(&WINDOW);
    let w = window.get_or_insert_with(|| Window { since: Instant::now(), counts, rate: None });
    let seconds = w.since.elapsed().as_secs_f64();
    if seconds >= 1.0 {
        let title = counts[0].saturating_sub(w.counts[0]) as f64;
        let generated = counts[1].saturating_sub(w.counts[1]) as f64;
        w.rate = Some(crate::overlay::ui::Generation {
            presented_fps: (title + generated) / seconds,
            real_fps: title / seconds,
            measured: true,
            share: generated / title.max(1.0),
            // The title's picture goes in with its UI: DLSS's frame
            // generation is given no HUD-less one.
            hudless: 0.0,
        });
        (w.since, w.counts) = (Instant::now(), counts);
    }
    w.rate
}

fn describe(texture: &ID3D12Resource) -> (D3D12_RESOURCE_DESC, (u64, u32, i32)) {
    // SAFETY: a live resource.
    let desc = unsafe { texture.GetDesc() };
    (desc, (desc.Width, desc.Height, desc.Format.0))
}

/// A texture of ours like `desc`, in `state`.
fn texture(desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Option<ID3D12Resource> {
    let host = crate::host::host()?;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) } {
        Ok(()) => made,
        Err(e) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(
                    error = %e,
                    width = desc.Width,
                    height = desc.Height,
                    format = desc.Format.0,
                    "DLSS frame generation: a texture of ours could not be made (said once)"
                );
            }
            None
        }
    }
}

/// Our copies for a depth and a motion vector texture of the title: the
/// ones there are if they fit, else new ones.
fn input_copies(depth: &ID3D12Resource, vectors: &ID3D12Resource) -> Option<Arc<InputCopies>> {
    let (depth_desc, depth_key) = describe(depth);
    let (vectors_desc, vectors_key) = describe(vectors);
    let mut slot = held(&COPIES);
    if let Some(copies) = slot.as_ref().filter(|c| c.made_for == [depth_key, vectors_key]) {
        return Some(copies.clone());
    }
    // As the title's, less what only its own use needs: a copy is written
    // by copies and read by the feature.
    let like = |mut desc: D3D12_RESOURCE_DESC| {
        desc.Alignment = 0;
        desc.Flags &= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        desc
    };
    let made = Arc::new(InputCopies {
        depth: texture(&like(depth_desc), INPUT_REST)?,
        vectors: texture(&like(vectors_desc), INPUT_REST)?,
        made_for: [depth_key, vectors_key],
    });
    // The ones replaced are kept while a title list that copies into them
    // may still be to run (16 title presents on).
    static REPLACED: Mutex<Vec<(u64, Arc<InputCopies>)>> = Mutex::new(Vec::new());
    let now = crate::queue::title_presents();
    let mut replaced = held(&REPLACED);
    replaced.retain(|(after, _)| *after > now);
    if let Some(old) = slot.take() {
        replaced.push((now + 16, old));
    }
    tracing::info!(
        depth = format_args!("{}x{} format {}", depth_key.0, depth_key.1, depth_key.2),
        motion_vectors = format_args!("{}x{} format {}", vectors_key.0, vectors_key.1, vectors_key.2),
        "DLSS frame generation: copies of the frame's depth and motion vectors made"
    );
    *slot = Some(made.clone());
    Some(made)
}

/// FidelityFX's resource state as D3D12's (as `crate::framegen` reads it).
fn d3d12_state(state: u32) -> D3D12_RESOURCE_STATES {
    let mut out = D3D12_RESOURCE_STATE_COMMON;
    for (bit, d3d12) in [
        (2, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
        (4, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
        (8, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE),
        (16, D3D12_RESOURCE_STATE_COPY_SOURCE),
        (32, D3D12_RESOURCE_STATE_COPY_DEST),
        (64, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT),
        (128, D3D12_RESOURCE_STATE_PRESENT),
        (256, D3D12_RESOURCE_STATE_RENDER_TARGET),
    ] {
        if state & bit != 0 {
            out |= d3d12;
        }
    }
    out
}

/// The title's upscaler dispatch was answered on `list` with `inputs`: the
/// frame's depth and motion vectors are copied where the dispatch stands,
/// and its camera is taken (`crate::framegen::prepare` calls this in place
/// of FSR's prepare pass).
pub(crate) fn dispatched(list: &crate::external::Recording<'_>, inputs: &crate::framegen::PrepareInputs) {
    if generated_each() == 0 {
        return;
    }
    let (Some(depth), Some(vectors)) = (
        // SAFETY: host resources the bridge holds through the call.
        unsafe { ID3D12Resource::from_raw_borrowed(&inputs.depth.resource) },
        // SAFETY: as above.
        unsafe { ID3D12Resource::from_raw_borrowed(&inputs.motion.resource) },
    ) else {
        return;
    };
    let Some(copies) = input_copies(depth, vectors) else { return };
    let (depth_state, vectors_state) = (d3d12_state(inputs.depth.state), d3d12_state(inputs.motion.state));
    let commands = list.commands();
    let to_copy = |resource: &ID3D12Resource, state: D3D12_RESOURCE_STATES, back: bool| {
        if state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 != 0 {
            return None;
        }
        Some(if back {
            transition(resource, D3D12_RESOURCE_STATE_COPY_SOURCE, state)
        } else {
            transition(resource, state, D3D12_RESOURCE_STATE_COPY_SOURCE)
        })
    };
    // SAFETY: the title's open host list; the title's two textures in the
    // states it handed them to its upscaler in (barriered to a copy's read
    // and back), ours in their state of rest.
    unsafe {
        let mut before: Vec<_> = [to_copy(depth, depth_state, false), to_copy(vectors, vectors_state, false)].into_iter().flatten().collect();
        before.push(transition(&copies.depth, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST));
        before.push(transition(&copies.vectors, INPUT_REST, D3D12_RESOURCE_STATE_COPY_DEST));
        commands.ResourceBarrier(&before);
        commands.CopyResource(&copies.depth, depth);
        commands.CopyResource(&copies.vectors, vectors);
        let mut after: Vec<_> = [to_copy(depth, depth_state, true), to_copy(vectors, vectors_state, true)].into_iter().flatten().collect();
        after.push(transition(&copies.depth, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST));
        after.push(transition(&copies.vectors, D3D12_RESOURCE_STATE_COPY_DEST, INPUT_REST));
        commands.ResourceBarrier(&after);
    }
    COPIED.fetch_add(1, Relaxed);
    let flags = inputs.upscaler_flags;
    let at_output = flags & FFX_DISPLAY_RESOLUTION_MV != 0;
    let camera = super::fg_camera::take(inputs.render_size, inputs.jitter).map(|s| Camera {
        matrix: [
            [s.right[0], s.right[1], s.right[2], 0.0],
            [s.up[0], s.up[1], s.up[2], 0.0],
            [s.back[0], s.back[1], s.back[2], 0.0],
            [s.position[0], s.position[1], s.position[2], 1.0],
        ],
        near: inputs.near,
        far: inputs.far,
        fov_degrees: inputs.fov.to_degrees(),
        aspect: if s.scale[0] > 0.0 { s.scale[1] / s.scale[0] } else { 0.0 },
    });
    let (desc_w, desc_h) = {
        let (_, key) = describe(vectors);
        (key.0 as u32, key.1)
    };
    let id = NEXT_ID.fetch_add(1, Relaxed);
    let frame = Inputs {
        copies,
        render: inputs.render_size,
        vectors_size: if at_output { [desc_w, desc_h] } else { inputs.render_size },
        vectors_scale: inputs.motion_scale,
        jitter: inputs.jitter,
        reset: inputs.reset,
        planes: [inputs.near, inputs.far],
        fov: inputs.fov,
        depth_inverted: flags & FFX_DEPTH_INVERTED != 0,
        vectors_jittered: flags & FFX_MV_JITTERED != 0,
        camera,
    };
    list.prepared(id);
    let mut pending = held(&PENDING);
    if pending.len() >= 8 {
        pending.remove(0);
    }
    pending.push((id, frame));
    PENDING_ANY.store(true, Relaxed);
}

/// A list marked `id` is submitted (`crate::framegen::submitted_prepare`):
/// its inputs are the ones the next present takes. True: the mark was ours.
pub(crate) fn submitted(id: u64) -> bool {
    if !PENDING_ANY.load(Relaxed) {
        return false;
    }
    let mut pending = held(&PENDING);
    let ours = pending.iter().position(|(k, _)| *k == id).map(|i| {
        let (_, mut inputs) = pending.remove(i);
        let mut submitted = held(&SUBMITTED);
        // A dispatch no present took: its reset still counts.
        inputs.reset |= submitted.as_ref().is_some_and(|earlier| earlier.reset);
        *submitted = Some(inputs);
    });
    PENDING_ANY.store(!pending.is_empty(), Relaxed);
    ours.is_some()
}

type M4 = [[f64; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut out = [[0.0; 4]; 4];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn single(m: &M4) -> [[f32; 4]; 4] {
    m.map(|row| row.map(|v| v as f32))
}

/// A camera as the feature wants it. Vectors are rows and a matrix stands
/// to their right, as in the title: translation in the fourth row.
#[derive(Clone, Copy)]
struct View {
    to_world: M4,
    from_world: M4,
    to_clip: M4,
    from_clip: M4,
    near: f32,
    far: f32,
    /// Radians.
    fov: f32,
    aspect: f32,
}

impl View {
    /// From the title's camera, if it is one: finite, its axes of length
    /// one and at right angles, and its projection the one the dispatch
    /// names (CNF's `View::of`).
    fn of(camera: &Camera, inputs: &Inputs) -> Option<View> {
        let m = camera.matrix;
        let axis = |i: usize| [f64::from(m[i][0]), f64::from(m[i][1]), f64::from(m[i][2])];
        let (right, up, back, at) = (axis(0), axis(1), axis(2), axis(3));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let all = [right, up, back, at];
        if !all.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        let unit = |a: [f64; 3]| (dot(a, a) - 1.0).abs() < 0.02;
        let square = |a: [f64; 3], b: [f64; 3]| dot(a, b).abs() < 0.02;
        if !(unit(right) && unit(up) && unit(back) && square(right, up) && square(up, back) && square(back, right)) {
            return None;
        }
        let (near, far) = (f64::from(camera.near.min(camera.far)), f64::from(camera.near.max(camera.far)));
        let fov = f64::from(camera.fov_degrees).to_radians();
        let aspect = f64::from(camera.aspect);
        if !(near > 0.0 && far > near && far.is_finite() && fov > 0.01 && fov < 3.1 && aspect > 0.1 && aspect < 10.0) {
            return None;
        }
        let (least, most) = (f64::from(inputs.planes[0].min(inputs.planes[1])), f64::from(inputs.planes[0].max(inputs.planes[1])));
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-3 * a.abs().max(b.abs());
        if !(close(near, least) && close(far, most) && close(fov, f64::from(inputs.fov))) {
            return None;
        }
        let to_world = [
            [right[0], right[1], right[2], 0.0],
            [up[0], up[1], up[2], 0.0],
            [back[0], back[1], back[2], 0.0],
            [at[0], at[1], at[2], 1.0],
        ];
        let from_world = [
            [right[0], up[0], back[0], 0.0],
            [right[1], up[1], back[1], 0.0],
            [right[2], up[2], back[2], 0.0],
            [-dot(at, right), -dot(at, up), -dot(at, back), 1.0],
        ];
        // The camera looks down its negative third axis; depth runs from 0
        // at the near plane to 1 at the far one, or the other way round.
        let (sx, sy) = (1.0 / ((fov / 2.0).tan() * aspect), 1.0 / (fov / 2.0).tan());
        let (a, b) = if inputs.depth_inverted {
            (near / (far - near), near * far / (far - near))
        } else {
            (far / (near - far), near * far / (near - far))
        };
        let to_clip = [[sx, 0.0, 0.0, 0.0], [0.0, sy, 0.0, 0.0], [0.0, 0.0, a, -1.0], [0.0, 0.0, b, 0.0]];
        let from_clip = [[1.0 / sx, 0.0, 0.0, 0.0], [0.0, 1.0 / sy, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0 / b], [0.0, 0.0, -1.0, a / b]];
        Some(View { to_world, from_world, to_clip, from_clip, near: near as f32, far: far as f32, fov: fov as f32, aspect: aspect as f32 })
    }

    /// This camera's clip space to `other`'s.
    fn clip_to_clip_of(&self, other: &View) -> M4 {
        mul(&mul(&mul(&self.from_clip, &self.to_world), &other.from_world), &other.to_clip)
    }

    /// The camera in the world: its right, up and forward axes and its
    /// position.
    fn axes(&self) -> [[f32; 3]; 4] {
        let row = |i: usize, sign: f64| [0, 1, 2].map(|j| (self.to_world[i][j] * sign) as f32);
        [row(0, 1.0), row(1, 1.0), row(2, -1.0), row(3, 1.0)]
    }
}

/// A host list of ours and the submission it was last sent in.
struct OwnList {
    list: HostList,
    sent: u64,
}

/// The pictures of ours a frame goes through: the title's own, kept until
/// it is shown, and the generated ones.
struct Pictures {
    kept: ID3D12Resource,
    generated: Vec<ID3D12Resource>,
    made_for: (u32, u32, i32),
}

/// What the feature is made for: one is made again when any of it changes.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Made {
    picture: (u32, u32, i32),
    render: [u32; 2],
}

/// NGX's feature and the map it is evaluated with.
struct Feature {
    handle: usize,
    params: usize,
    made_for: Made,
}

impl Drop for Feature {
    fn drop(&mut self) {
        let Some(ngx) = super::ngx::ngx() else { return };
        let _held = super::ngx::lock();
        // SAFETY: a handle and a map from the core; every list of ours that
        // evaluated the feature has run ([`Presenting::retire`]).
        unsafe {
            let result = (ngx.release)(self.handle as *mut c_void);
            if !succeeded(result) {
                tracing::warn!(result = format_args!("{result:#x}"), "DLSS frame generation: the feature could not be released");
            }
            (ngx.destroy)(self.params as *mut Params);
        }
    }
}

/// One of our pictures to show.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Generated(usize),
    Kept,
}

/// Everything the presenting side has, under one lock: the thread that
/// presents the title's frames and [`pacer`] take turns.
struct Presenting {
    swap_chain: IDXGISwapChain3,
    /// The size and format of the swap chain's buffers.
    window: ([u32; 2], DXGI_FORMAT),
    lists: Vec<OwnList>,
    pictures: Option<Arc<Pictures>>,
    feature: Option<Arc<Feature>>,
    /// What a feature that could not be made was asked for: not asked again.
    refused: Option<Made>,
    /// Things lists of ours name, each until its submission has run.
    retiring: Vec<(u64, Box<dyn std::any::Any + Send>)>,
    /// The pictures still to show of the title's last frame, with their times.
    waiting: VecDeque<(Instant, Shown)>,
    last: Option<Instant>,
    interval: Duration,
    earlier: Option<View>,
    anew: bool,
    step: Duration,
    failures: u32,
}

// SAFETY: host objects that are free-threaded (a swap chain, lists used by
// whoever holds the lock), plain values, and NGX's handles used under its lock.
unsafe impl Send for Presenting {}
// SAFETY: as above.
unsafe impl Send for Feature {}
// SAFETY: as above.
unsafe impl Sync for Feature {}
// SAFETY: D3D12 resources are free-threaded.
unsafe impl Send for Pictures {}
// SAFETY: as above.
unsafe impl Sync for Pictures {}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

/// Told when [`Presenting::waiting`] gains a picture.
static WAITING: Condvar = Condvar::new();

impl Presenting {
    fn new(swap_chain: &IDXGISwapChain3, window: ([u32; 2], DXGI_FORMAT)) -> Presenting {
        Presenting {
            swap_chain: swap_chain.clone(),
            window,
            lists: Vec::new(),
            pictures: None,
            feature: None,
            refused: None,
            retiring: Vec::new(),
            waiting: VecDeque::new(),
            last: None,
            interval: Duration::from_micros(33_333),
            earlier: None,
            anew: true,
            step: Duration::from_micros(33_333),
            failures: 0,
        }
    }

    /// Records with `record` into a list of ours whose last run has
    /// finished (a new one if none has; given with its place among ours) and
    /// sends it behind everything sent before. False if there was no list or
    /// it was not sent.
    fn run(&mut self, host: &Host, record: impl FnOnce(&HostList, usize)) -> bool {
        let finished = crate::host::finished();
        self.retiring.retain(|(value, _)| *value > finished);
        let index = match self.lists.iter().position(|l| l.sent <= finished) {
            Some(i) => i,
            None => match host.new_list() {
                Ok(list) => {
                    list.close();
                    self.lists.push(OwnList { list, sent: 0 });
                    self.lists.len() - 1
                }
                Err(e) => {
                    tracing::warn!(error = %e, "DLSS frame generation: no host list");
                    return false;
                }
            },
        };
        let own = &mut self.lists[index];
        own.list.reset();
        record(&own.list, index);
        own.list.close();
        let sent = host.execute_own(&own.list);
        own.sent = sent;
        if sent == 0 {
            tracing::warn!("DLSS frame generation: a list of ours was not sent");
            return false;
        }
        true
    }

    /// Keeps `thing` until the list of ours sent last has run.
    fn retire(&mut self, thing: Box<dyn std::any::Any + Send>) {
        let last = self.lists.iter().map(|l| l.sent).max().unwrap_or(0);
        self.retiring.push((last, thing));
    }

    /// Shows one of our pictures: copied into the swap chain's buffer on a
    /// list of ours, then presented.
    fn show(&mut self, host: &Host, shown: Shown) {
        let Some(pictures) = self.pictures.clone() else { return };
        let source = match shown {
            Shown::Kept => pictures.kept.clone(),
            Shown::Generated(i) => pictures.generated[i].clone(),
        };
        // SAFETY: our swap chain.
        let back = unsafe {
            let index = self.swap_chain.GetCurrentBackBufferIndex();
            self.swap_chain.GetBuffer::<ID3D12Resource>(index)
        };
        let Ok(back) = back else { return };
        let ran = self.run(host, |own, _| {
            let list = &own.list;
            // SAFETY: an open list of ours, the swap chain's current buffer
            // and a picture of ours in its state of rest.
            unsafe {
                list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)]);
                list.CopyResource(&back, &source);
                list.ResourceBarrier(&[transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT)]);
            }
        });
        if ran {
            // SAFETY: our swap chain, whose current buffer a list on the
            // queue writes.
            let _ = unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)) };
            PRESENTED.fetch_add(1, Relaxed);
            if matches!(shown, Shown::Generated(_)) {
                RATE_COUNTS[1].fetch_add(1, Relaxed);
            }
        }
    }

    /// The title's next frame is here: of what still waits, the generated
    /// pictures are let go and the title's own picture is shown now.
    fn catch_up(&mut self, host: &Host) {
        let waiting = std::mem::take(&mut self.waiting);
        for (_, shown) in waiting {
            match shown {
                Shown::Generated(_) => {
                    DROPPED.fetch_add(1, Relaxed);
                }
                Shown::Kept => {
                    LATE.fetch_add(1, Relaxed);
                    self.show(host, Shown::Kept);
                }
            }
        }
    }

    /// Waits until every list of ours has run (bounded: a removed device
    /// never finishes).
    fn wait(&self) {
        let last = self.lists.iter().map(|l| l.sent).max().unwrap_or(0);
        let until = Instant::now() + Duration::from_secs(2);
        while crate::host::finished() < last && Instant::now() < until {
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Our pictures for a frame of this size and format, with `count`
    /// generated ones.
    fn pictures_for(&mut self, size: [u32; 2], format: DXGI_FORMAT, count: usize) -> Option<Arc<Pictures>> {
        let key = (size[0], size[1], format.0);
        if let Some(p) = self.pictures.as_ref().filter(|p| p.made_for == key && p.generated.len() == count) {
            return Some(p.clone());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let kept = texture(&desc, PICTURE_REST)?;
        let generated = (0..count).map(|_| texture(&desc, PICTURE_REST)).collect::<Option<Vec<_>>>()?;
        let made = Arc::new(Pictures { kept, generated, made_for: key });
        if let Some(old) = self.pictures.replace(made.clone()) {
            self.retire(Box::new(old));
        }
        Some(made)
    }
}

/// Makes NGX's feature on `list` for pictures of `picture` and inputs of
/// `render`.
fn make_feature(list: &ID3D12GraphicsCommandList, made: Made) -> Option<Feature> {
    let ngx = super::ngx::ngx()?;
    let (picture, render) = (made.picture, made.render);
    if let Some(host) = crate::host::host() {
        host.log_video_memory("right before the DLSS frame generation feature is made");
    }
    let _held = super::ngx::lock();
    let mut params = std::ptr::null_mut();
    // SAFETY: the export; it writes the map's pointer.
    let result = unsafe { (ngx.allocate)(&mut params) };
    if !succeeded(result) || params.is_null() {
        tracing::error!(result = format_args!("{result:#x}"), "DLSS frame generation: no parameter map");
        return None;
    }
    let map = Map { params, layout: ngx.layout };
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", picture.0);
    map.set_u32(c"Height", picture.1);
    map.set_u32(c"DLSSG.BackbufferFormat", picture.2 as u32);
    map.set_u32(c"DLSSG.InternalWidth", render[0]);
    map.set_u32(c"DLSSG.InternalHeight", render[1]);
    map.set_u32(c"DLSSG.DynamicResolution", 0);
    let mut handle = std::ptr::null_mut();
    // SAFETY: an open list of ours, a map of the core's and its out pointer.
    let result = unsafe { (ngx.create)(list.as_raw(), NGX_FEATURE_FRAME_GENERATION, params, &mut handle) };
    if !succeeded(result) || handle.is_null() {
        // SAFETY: a map from `allocate`.
        unsafe { (ngx.destroy)(params) };
        tracing::error!(
            result = format_args!("{result:#x}"),
            picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
            render = format_args!("{}x{}", render[0], render[1]),
            "DLSS frame generation: the feature could not be made; the title's frames are presented as they are"
        );
        return None;
    }
    tracing::info!(
        picture = format_args!("{}x{} format {}", picture.0, picture.1, picture.2),
        render = format_args!("{}x{}", render[0], render[1]),
        generated_each = generated_each(),
        "DLSS frame generation: feature made"
    );
    Some(Feature { handle: handle as usize, params: params as usize, made_for: made })
}

/// What one of NGX's evaluations is told, besides its index.
struct Evaluation<'a> {
    feature: &'a Feature,
    pictures: &'a Pictures,
    inputs: &'a Inputs,
    view: &'a View,
    clip_to_earlier: [[f32; 4]; 4],
    earlier_to_clip: [[f32; 4]; 4],
    reset: bool,
    count: u32,
}

/// Whether the motion vector scale is given as FidelityFX's (CNF's form).
fn raw_scale() -> bool {
    static RAW: OnceLock<bool> = OnceLock::new();
    *RAW.get_or_init(|| std::env::var("MUD_NV_DLSSG_MVEC").is_ok_and(|v| v.trim() == "raw"))
}

/// Evaluates NGX's generated frame `index` (from 1) on `list`; the result
/// code.
fn evaluate(list: &ID3D12GraphicsCommandList, e: &Evaluation, index: u32) -> u32 {
    let Some(ngx) = super::ngx::ngx() else { return 0xBAD0_0000 };
    let map = Map { params: e.feature.params as *mut Params, layout: ngx.layout };
    let (inputs, view) = (e.inputs, e.view);
    let to_clip = single(&view.to_clip);
    let from_clip = single(&view.from_clip);
    let identity = single(&[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    let [right, up, forward, at] = view.axes();
    let (width, height) = (inputs.render[0].max(1) as f32, inputs.render[1].max(1) as f32);
    let scale = |v: f32, size: u32| {
        let v = if v == 0.0 { 1.0 } else { v };
        if raw_scale() { v } else { v / size.max(1) as f32 }
    };
    let _held = super::ngx::lock();
    map.set_resource(c"DLSSG.Backbuffer", e.pictures.kept.as_raw());
    map.set_resource(c"DLSSG.MVecs", inputs.copies.vectors.as_raw());
    map.set_resource(c"DLSSG.Depth", inputs.copies.depth.as_raw());
    map.set_resource(c"DLSSG.HUDLess", std::ptr::null_mut());
    map.set_resource(c"DLSSG.UI", std::ptr::null_mut());
    map.set_resource(c"DLSSG.UIAlpha", std::ptr::null_mut());
    map.set_resource(c"DLSSG.BidirectionalDistortionField", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputInterpolated", e.pictures.generated[index as usize - 1].as_raw());
    map.set_resource(c"DLSSG.OutputReal", std::ptr::null_mut());
    map.set_resource(c"DLSSG.OutputDisableInterpolation", std::ptr::null_mut());
    map.set_u32(c"DLSSG.MultiFrameCount", e.count);
    map.set_u32(c"DLSSG.MultiFrameIndex", index);
    map.set_pointer(c"DLSSG.CameraViewToClip", to_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToCameraView", from_clip.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToLensClip", identity.as_ptr().cast());
    map.set_pointer(c"DLSSG.ClipToPrevClip", e.clip_to_earlier.as_ptr().cast());
    map.set_pointer(c"DLSSG.PrevClipToClip", e.earlier_to_clip.as_ptr().cast());
    // The upscaler's jitter is in render pixels; in clip space as the title
    // gives it to its shaders: twice it, with y down, over the size (CNF's).
    map.set_f32(c"DLSSG.JitterOffsetX", 2.0 * inputs.jitter[0] / width);
    map.set_f32(c"DLSSG.JitterOffsetY", -2.0 * inputs.jitter[1] / height);
    map.set_f32(c"DLSSG.MvecScaleX", scale(inputs.vectors_scale[0], inputs.vectors_size[0]));
    map.set_f32(c"DLSSG.MvecScaleY", scale(inputs.vectors_scale[1], inputs.vectors_size[1]));
    map.set_f32(c"DLSSG.CameraPinholeOffsetX", 0.0);
    map.set_f32(c"DLSSG.CameraPinholeOffsetY", 0.0);
    for (names, v) in [
        ([c"DLSSG.CameraPosX", c"DLSSG.CameraPosY", c"DLSSG.CameraPosZ"], at),
        ([c"DLSSG.CameraUpX", c"DLSSG.CameraUpY", c"DLSSG.CameraUpZ"], up),
        ([c"DLSSG.CameraRightX", c"DLSSG.CameraRightY", c"DLSSG.CameraRightZ"], right),
        ([c"DLSSG.CameraFwdX", c"DLSSG.CameraFwdY", c"DLSSG.CameraFwdZ"], forward),
    ] {
        for (name, value) in names.into_iter().zip(v) {
            map.set_f32(name, value);
        }
    }
    map.set_f32(c"DLSSG.CameraNear", view.near);
    map.set_f32(c"DLSSG.CameraFar", view.far);
    map.set_f32(c"DLSSG.CameraFOV", view.fov);
    map.set_f32(c"DLSSG.CameraAspectRatio", view.aspect);
    map.set_u32(c"DLSSG.ColorBuffersHDR", u32::from(e.pictures.made_for.2 == DXGI_FORMAT_R16G16B16A16_FLOAT.0));
    map.set_u32(c"DLSSG.DepthInverted", u32::from(inputs.depth_inverted));
    map.set_u32(c"DLSSG.CameraMotionIncluded", 1);
    map.set_u32(c"DLSSG.Reset", u32::from(e.reset && index == 1));
    map.set_u32(c"DLSSG.NotRenderingGameFrames", 0);
    map.set_u32(c"DLSSG.OrthoProjection", 0);
    map.set_u32(c"DLSSG.MvecDilated", 0);
    map.set_u32(c"DLSSG.MvecJittered", u32::from(inputs.vectors_jittered));
    map.set_u32(c"DLSSG.MenuDetectionEnabled", 0);
    for (base, size, used) in [
        ([c"DLSSG.MVecsSubrectBaseX", c"DLSSG.MVecsSubrectBaseY"], [c"DLSSG.MVecsSubrectWidth", c"DLSSG.MVecsSubrectHeight"], inputs.vectors_size),
        ([c"DLSSG.DepthSubrectBaseX", c"DLSSG.DepthSubrectBaseY"], [c"DLSSG.DepthSubrectWidth", c"DLSSG.DepthSubrectHeight"], inputs.render),
    ] {
        map.set_u32(base[0], 0);
        map.set_u32(base[1], 0);
        map.set_u32(size[0], used[0]);
        map.set_u32(size[1], used[1]);
    }
    // SAFETY: an open list of ours, a live feature and its map; the
    // matrices the map points to live until the call returns.
    unsafe { (ngx.evaluate)(list.as_raw(), e.feature.handle as *const c_void, map.params, std::ptr::null()) }
}

/// Generation goes off at the title's next present and stays off.
fn give_up(why: std::fmt::Arguments) {
    if GAVE_UP.set(why.to_string()).is_ok() {
        tracing::error!("DLSS frame generation is off for the rest of the run: {why}; the title's frames are presented as they are");
    }
}

/// Inputs gathered so far are let go: no present takes them.
fn forget_inputs() {
    held(&PENDING).clear();
    PENDING_ANY.store(false, Relaxed);
    *held(&SUBMITTED) = None;
    *held(&COPIES) = None;
}

/// Takes up `wanted` at this present of the title's where it is not the
/// count in use; the count in use after.
fn switch(presenting: &mut Option<Presenting>, host: &Host, swap_chain: &IDXGISwapChain3, window: ([u32; 2], DXGI_FORMAT), wanted: u32) -> u32 {
    let current = generated_each();
    if wanted == current {
        return current;
    }
    if wanted == 0 {
        if let Some(mut p) = presenting.take() {
            // The last frame's own picture before the caller presents this
            // one; then nothing of ours runs when all of it is released.
            p.catch_up(host);
            p.wait();
        }
        forget_inputs();
        GENERATED_EACH.store(0, Relaxed);
        tracing::info!("DLSS frame generation: off; the title's frames are presented as they are");
        return 0;
    }
    match presenting {
        Some(p) => {
            p.anew = true;
            p.earlier = None;
            p.failures = 0;
        }
        None => {
            forget_inputs();
            *presenting = Some(Presenting::new(swap_chain, window));
            static PACER: Once = Once::new();
            PACER.call_once(|| {
                let _ = std::thread::Builder::new().name("mud-dlssg-pacer".into()).spawn(pacer);
            });
        }
    }
    GENERATED_EACH.store(wanted, Relaxed);
    tracing::info!(generated_each = wanted, "DLSS frame generation: on, {wanted} generated to each frame of the title ({}x)", wanted + 1);
    wanted
}

/// The title presents `shown` (a host texture of `size`, in `state`, which
/// it stays in) into `swap_chain`, whose buffers are of the same size and of
/// `format`. True: its picture is shown by us, after the frames generated
/// before it. False: the caller presents it as it always did (`plain`: it
/// has to), and nothing of ours waits to be shown.
#[allow(clippy::too_many_arguments)]
pub(crate) fn present(
    host: &Host,
    swap_chain: &IDXGISwapChain3,
    shown: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plain: bool,
    overlay: &mut dyn FnMut(&HostList, usize, &ID3D12Resource, D3D12_RESOURCE_STATES),
) -> bool {
    let target = wanted();
    if target == 0 && generated_each() == 0 {
        return false;
    }
    let mut presenting = held(&PRESENTING);
    let each = switch(&mut presenting, host, swap_chain, (size, format), target);
    if each == 0 {
        return false;
    }
    let Some(p) = presenting.as_mut() else { return false };
    if p.swap_chain != *swap_chain {
        p.swap_chain = swap_chain.clone();
    }
    // What still waits is shown in the window as it was when it was made.
    p.catch_up(host);
    p.window = (size, format);
    TITLE_FRAMES.fetch_add(1, Relaxed);
    RATE_COUNTS[0].fetch_add(1, Relaxed);
    every_five_seconds();
    let now = Instant::now();
    if let Some(last) = p.last.replace(now) {
        p.step = now.duration_since(last);
        // Half the last step and half the one before: one long frame does
        // not double the next frame's steps.
        let step = p.step.clamp(Duration::from_millis(4), Duration::from_millis(100));
        p.interval = (p.interval + step) / 2;
    }
    let inputs = held(&SUBMITTED).take();
    let aside = |p: &mut Presenting, counter: &AtomicU64| {
        counter.fetch_add(1, Relaxed);
        p.anew = true;
        p.earlier = None;
        false
    };
    if plain {
        return aside(p, &STEPPED_ASIDE);
    }
    let Some(inputs) = inputs else { return aside(p, &NO_INPUTS) };
    let Some(view) = inputs.camera.as_ref().and_then(|camera| View::of(camera, &inputs)) else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(
                camera = ?inputs.camera,
                planes = ?inputs.planes,
                fov = inputs.fov,
                "DLSS frame generation: no camera from the velocity pass for this upscaling (none read, or its axes not of \
                 length one and at right angles); such frames are presented as they are (said once; counted)"
            );
        }
        return aside(p, &NO_CAMERA);
    };
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        tracing::info!(
            camera = ?inputs.camera,
            render = format_args!("{}x{}", inputs.render[0], inputs.render[1]),
            motion_vectors = format_args!(
                "{}x{} scale {} {} ({})",
                inputs.vectors_size[0],
                inputs.vectors_size[1],
                inputs.vectors_scale[0],
                inputs.vectors_scale[1],
                if raw_scale() { "as FidelityFX's" } else { "a share of their size" }
            ),
            jitter = format_args!("{} {}", inputs.jitter[0], inputs.jitter[1]),
            depth_inverted = inputs.depth_inverted,
            picture = format_args!("{}x{} format {}", size[0], size[1], format.0),
            "DLSS frame generation: the first frame with inputs"
        );
    });
    let wanted_feature = Made { picture: (size[0], size[1], format.0), render: inputs.render };
    if p.refused == Some(wanted_feature) {
        return aside(p, &FAILED);
    }
    let Some(pictures) = p.pictures_for(size, format, each as usize) else {
        give_up(format_args!("no textures for the generated frames"));
        return aside(p, &FAILED);
    };
    let reset = p.anew || inputs.reset || p.earlier.is_none();
    let earlier = p.earlier.unwrap_or(view);
    let mut feature = p.feature.clone().filter(|f| f.made_for == wanted_feature);
    let mut made = None;
    let mut failure: Option<String> = None;
    let ran = p.run(host, |own, index| {
        let list = &own.list;
        if feature.is_none() {
            made = Some(make_feature(list, wanted_feature).map(Arc::new));
            feature = made.clone().flatten();
        }
        // SAFETY: an open list of ours; the title's picture in `state`,
        // barriered to a copy's read and back; our pictures and copies in
        // their states of rest, which they are left in.
        unsafe {
            let readable = state.0 & D3D12_RESOURCE_STATE_COPY_SOURCE.0 != 0;
            let mut before = vec![transition(&pictures.kept, PICTURE_REST, D3D12_RESOURCE_STATE_COPY_DEST)];
            if !readable {
                before.push(transition(shown, state, D3D12_RESOURCE_STATE_COPY_SOURCE));
            }
            list.ResourceBarrier(&before);
            list.CopyResource(&pictures.kept, shown);
            let mut after = vec![transition(&pictures.kept, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)];
            if !readable {
                after.push(transition(shown, D3D12_RESOURCE_STATE_COPY_SOURCE, state));
            }
            list.ResourceBarrier(&after);
            if let Some(feature) = &feature {
                let to_write: Vec<_> =
                    pictures.generated.iter().map(|g| transition(g, PICTURE_REST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)).collect();
                list.ResourceBarrier(&to_write);
                let evaluation = Evaluation {
                    feature,
                    pictures: &pictures,
                    inputs: &inputs,
                    view: &view,
                    clip_to_earlier: single(&view.clip_to_clip_of(&earlier)),
                    earlier_to_clip: single(&earlier.clip_to_clip_of(&view)),
                    reset,
                    count: each,
                };
                for index in 1..=each {
                    let result = evaluate(list, &evaluation, index);
                    if !succeeded(result) {
                        failure = Some(format!("an evaluation returned {result:#x}"));
                        break;
                    }
                }
                let to_show: Vec<_> =
                    pictures.generated.iter().map(|g| transition(g, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, PICTURE_REST)).collect();
                list.ResourceBarrier(&to_show);
            }
            list.ResourceBarrier(&[transition(&pictures.kept, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, PICTURE_REST)]);
        }
        // Mudskipper's overlay (the fps counter, the HUD) onto each picture
        // to show, after generation: drawn as it is on every frame shown,
        // never interpolated.
        let slot = PANEL_SLOTS_FROM + index;
        overlay(own, slot, &pictures.kept, PICTURE_REST);
        if feature.is_some() && failure.is_none() {
            for generated in &pictures.generated {
                overlay(own, slot, generated, PICTURE_REST);
            }
        }
    });
    // What the list names, until it has run.
    p.retire(Box::new((pictures.clone(), inputs.copies.clone(), feature.clone())));
    match made {
        Some(Some(new)) => {
            if let Some(old) = p.feature.replace(new) {
                p.retire(Box::new(old));
            }
        }
        Some(None) => p.refused = Some(wanted_feature),
        None => {}
    }
    if !ran {
        give_up(format_args!("a list of ours was not sent"));
        return aside(p, &FAILED);
    }
    if feature.is_none() || failure.is_some() {
        FAILED.fetch_add(1, Relaxed);
        if let Some(why) = failure {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::error!("DLSS frame generation: {why}; the frame is presented as it is (said once; counted)");
            }
            p.failures += 1;
            if p.failures >= FAILURES_TO_GIVE_UP {
                give_up(format_args!("{FAILURES_TO_GIVE_UP} generations failed in a row, the last: {why}"));
            }
        }
        // The title's picture is in ours: shown from there, once.
        p.anew = true;
        p.earlier = None;
        p.show(host, Shown::Kept);
        return true;
    }
    p.failures = 0;
    p.anew = false;
    p.earlier = Some(view);
    RESETS.fetch_add(u64::from(reset), Relaxed);
    GENERATED.fetch_add(u64::from(each), Relaxed);
    // The first generated frame now; the others and the title's own at
    // even steps of its frame time.
    p.show(host, Shown::Generated(0));
    let step = p.interval / (each + 1);
    for k in 1..each {
        p.waiting.push_back((now + step * k, Shown::Generated(k as usize)));
    }
    p.waiting.push_back((now + step * each, Shown::Kept));
    drop(presenting);
    WAITING.notify_one();
    true
}

/// The swap chain's buffers are about to be made again: nothing of ours
/// waits to be shown, and no list of ours that names a buffer still runs.
pub(crate) fn before_resize() {
    if !asked() {
        return;
    }
    let mut presenting = held(&PRESENTING);
    let Some(p) = presenting.as_mut() else { return };
    DROPPED.fetch_add(p.waiting.len() as u64, Relaxed);
    p.waiting.clear();
    p.anew = true;
    p.earlier = None;
    p.wait();
}

/// The thread that shows the pictures that wait, each at its time.
fn pacer() {
    let Some(host) = crate::host::host() else { return };
    let mut presenting = held(&PRESENTING);
    loop {
        let due = presenting.as_ref().and_then(|p| p.waiting.front().map(|(at, _)| *at));
        presenting = match due {
            None => WAITING.wait(presenting).unwrap_or_else(|e| e.into_inner()),
            Some(at) => {
                let now = Instant::now();
                if at > now {
                    WAITING.wait_timeout(presenting, at - now).unwrap_or_else(|e| e.into_inner()).0
                } else {
                    if let Some(p) = presenting.as_mut()
                        && let Some((_, shown)) = p.waiting.pop_front()
                    {
                        p.show(host, shown);
                    }
                    presenting
                }
            }
        };
    }
}

/// A line every five seconds: what was counted since the last.
fn every_five_seconds() {
    static BASE: OnceLock<Instant> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(5);
    let now = BASE.get_or_init(Instant::now).elapsed().as_secs();
    let next = NEXT.load(Relaxed);
    if now < next || NEXT.compare_exchange(next, now + 5, Relaxed, Relaxed).is_err() {
        return;
    }
    let seconds = (now + 5 - next).max(1) as f64;
    let take = |v: &AtomicU64| v.swap(0, Relaxed) as f64;
    let title = take(&TITLE_FRAMES).max(1.0);
    tracing::info!(
        "DLSS frame generation {}x: per second {:.1} generated, {:.1} presented by it, {:.1} of the title's frames; per frame of \
         the title {:.2} input copies, {:.2} presented as they are for no submitted dispatch, {:.2} for no camera, {:.2} stepped \
         aside (menu, two planes, black sides), {:.2} failed, {:.2} resets, {:.2} of its own pictures shown late, {:.2} generated \
         pictures let go",
        generated_each() + 1,
        take(&GENERATED) / seconds,
        take(&PRESENTED) / seconds,
        title / seconds,
        take(&COPIED) / title,
        take(&NO_INPUTS) / title,
        take(&NO_CAMERA) / title,
        take(&STEPPED_ASIDE) / title,
        take(&FAILED) / title,
        take(&RESETS) / title,
        take(&LATE) / title,
        take(&DROPPED) / title,
    );
}
