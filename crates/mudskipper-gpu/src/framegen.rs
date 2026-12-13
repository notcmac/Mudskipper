//! Frame generation's inputs and its rate meter. Every generated frame is
//! GDFG's (`crate::interp`: game data frame generation, from the game's own
//! motion vectors, depth, camera and UI layer), shown by our own thread
//! (`crate::host::multi`) through a plain DXGI flip-model swap chain. AMD
//! FidelityFX frame generation (FSR's interpolation, its frame-generation
//! swap chain and its DLL) was removed on 2026-12-12 at the user's word ("we
//! also need to remove fsr frame gen because its bad and ours is far
//! better"); the FSR upscaler (`mudskipper_hle::modules::fidelityfx`) stays.
//!
//! Two ways of using it (the user's, 2026-12-12):
//! - the frame generation switch (`MUD_FSR_FRAMEGEN`, the F1 menu's and the
//!   launcher's, [`crate::live::FRAMEGEN`]): in-between frames, 2x to 4x,
//!   shown as frame generation;
//! - always, unseen (`MUD_FG_GAP_FILL`, `crate::host::multi`'s gaps): where
//!   the game's next frame is late, the last one carried on along its motion
//!   is shown at the time it was due; never counted as frame generation.
//!
//! Pieces:
//! - [`upscaler_selected`]: the run has the PC upscaler, whose dispatch has
//!   the depth, motion vectors and camera values the frames are made from.
//! - [`prepare`], called by the upscaler bridge right after it recorded the
//!   title's upscaling on the title's list: the game's motion and depth
//!   stashed for our frames (`crate::interp::stash`), numbered so the
//!   present they go with is known when the list is submitted
//!   ([`submitted_prepare`]).
//! - The HUD-less picture ([`hudless_on`], [`capture_hudless`]) and the
//!   title's UI layer ([`ui_layer_on`]): the title's HUD is never moved by
//!   the scene's motion.
//! - [`Rates`]: the presenter's meter of real and generated frames for the
//!   overlay and the log.
//!
//! The NVIDIA path (`crate::nv::dlssg`) takes the same prepare inputs where
//! DLSS frame generation is in place of ours.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// A texture as the upscaler bridge hands it over (the layout of the
/// FidelityFX API's resource description, which the title's dispatch uses):
/// the host resource, its description (type, format, width, height, depth,
/// mips, flags, usage) and its state in the API's bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resource {
    pub resource: *mut std::ffi::c_void,
    pub description: [u32; 8],
    pub state: u32,
}

impl Resource {
    pub const EMPTY: Resource = Resource { resource: std::ptr::null_mut(), description: [0; 8], state: 0 };
}

const _: () = assert!(size_of::<Resource>() == 48);

/// The upscaler context's creation flags the stash reads: motion vectors at
/// display resolution, and depth larger near.
const DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
const DEPTH_INVERTED: u32 = 1 << 3;

/// What this run's frame generation is, for the menu and the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// No upscaler chosen yet.
    Off,
    /// The run has no PC upscaler: no game motion to make frames from.
    NoUpscaler,
    /// The upscaler is in place: GDFG's frames can be made.
    Ready,
}

static STATUS: Mutex<Status> = Mutex::new(Status::Off);

fn set_status(status: Status) {
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

pub(crate) fn status() -> Status {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Whether our frames can be made this run: the PC upscaler is in place and
/// DLSS frame generation is not in place of ours (`crate::nv::dlssg`).
pub(crate) fn ready() -> bool {
    status() == Status::Ready && !crate::nv::dlssg::in_place()
}

/// `MUD_FSR_FRAMEGEN` (`1` on, `0` off), else what the menu saved
/// (`fsr_framegen`), else off.
fn parse_asked(variable: Option<&str>, saved: Option<&str>) -> bool {
    match variable.map(str::trim) {
        Some(v) if !v.is_empty() => v != "0",
        _ => saved.is_some_and(|v| v.trim() == "1"),
    }
}

/// Whether this run starts with frame generation switched on (read once;
/// the menu switches it live, [`crate::live::FRAMEGEN`]).
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| {
        parse_asked(
            std::env::var("MUD_FSR_FRAMEGEN").ok().as_deref(),
            crate::overlay::saved("fsr_framegen").as_deref(),
        )
    })
}

/// The run has no PC upscaler: our frames have no game motion to be made
/// from (said so if frame generation was asked for).
pub fn no_upscaler() {
    if asked() {
        tracing::warn!(
            "frame generation was asked for (MUD_FSR_FRAMEGEN) but the run has no PC upscaler (-Fsr3 or -Fsr4K, MUD_FSR_4K), whose depth and motion vectors it needs: not used"
        );
    }
    set_status(Status::NoUpscaler);
}

/// The PC upscaler is in place: our frames can be made from its dispatches.
pub fn upscaler_selected() {
    if status() != Status::Ready {
        tracing::info!(
            "frame generation: GDFG's frames from the upscaler's depth and motion vectors, shown by our own thread through a plain swap chain (switch: MUD_FSR_FRAMEGEN, the menu's Frame generation; gaps filled unseen: MUD_FG_GAP_FILL)"
        );
    }
    set_status(Status::Ready);
}

/// The presenter makes its swap chain (a plain DXGI flip-model one): where
/// DLSS frame generation takes the place of ours is decided now
/// (`crate::nv::dlssg::replaces_fsr`, as when FFX's swap chain was asked for).
pub(crate) fn swap_chain_made() {
    let _ = crate::nv::dlssg::replaces_fsr();
}

/// The swap chain's buffers' size, for the stash's grid with motion vectors
/// at display resolution.
static DISPLAY: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// The presenter's swap chain is made or its buffers changed.
pub(crate) fn presenting(size: (u32, u32), _format: DXGI_FORMAT) {
    *DISPLAY.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
}

/// The title's reset (a camera cut), taken by the next generation.
static RESET: AtomicBool = AtomicBool::new(false);
/// The title frame (present number) of the last prepare submitted.
static PREPARED_FOR: AtomicU64 = AtomicU64::new(0);
/// The number of the last pass recorded.
static PREPARE_ID: AtomicU64 = AtomicU64::new(0);

/// The game's frame time (milliseconds) of the last prepare passes, by
/// number: how much time the stashed motion is of (`crate::host::multi`'s
/// gap frames carry it on by a share of it).
static FRAME_TIMES: Mutex<[(u64, f32); 8]> = Mutex::new([(0, 0.0); 8]);

/// The game's frame time of prepare pass `id`, in milliseconds, if known and
/// plausible.
pub(crate) fn frame_time_of(id: u64) -> Option<f32> {
    let (at, ms) = FRAME_TIMES.lock().unwrap_or_else(|e| e.into_inner())[(id % 8) as usize];
    (at == id && id != 0 && ms.is_finite() && (1.0..=250.0).contains(&ms)).then_some(ms)
}

/// The list with prepare pass `id` is being submitted. Lists are translated
/// ahead of the presents before them: numbered by the present it was recorded
/// at, a pass was put with another frame's picture (motion of one frame over
/// the pixels of another), or two had one number.
pub(crate) fn submitted_prepare(id: u64) {
    // NVIDIA: DLSS frame generation's inputs (`crate::nv::dlssg`).
    if crate::nv::dlssg::in_place() && crate::nv::dlssg::submitted(id) {
        return;
    }
    PREPARED_FOR.store(id, Relaxed);
}

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// The API's resource state bits as D3D12's.
fn d3d12_state(state: u32) -> D3D12_RESOURCE_STATES {
    // (common 1, unordered access 2, compute read 4, pixel read 8, copy
    // source 16, copy destination 32, indirect argument 64, present 128,
    // render target 256.)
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

/// What the upscaler bridge has for a prepare pass: the textures as it gave
/// them to the upscaler (host resources, the title's descriptions, the API's
/// states) and the dispatch's values.
pub struct PrepareInputs {
    pub depth: Resource,
    pub motion: Resource,
    /// The reactive and transparency masks the title gave the upscaler
    /// (a null resource: none), for our own in-between frames.
    pub reactive: Resource,
    pub transparency: Resource,
    pub render_size: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    /// Milliseconds.
    pub frame_time_ms: f32,
    pub reset: bool,
    pub near: f32,
    pub far: f32,
    /// Radians.
    pub fov: f32,
    pub meters: f32,
    /// The upscaler context's creation flags and largest render size.
    pub upscaler_flags: u32,
    pub max_render: [u32; 2],
}

/// Whether our frames are wanted now: the switch (in-between frames) or the
/// gaps filled unseen (`crate::host::multi::gaps_on`).
pub(crate) fn wanted_now() -> bool {
    crate::live::FRAMEGEN.get() || crate::host::multi::gaps_on()
}

/// Right behind the title's upscaling on its list: the game's motion and
/// depth stashed for our frames, the pass numbered. False if nothing was
/// recorded (no upscaler run, frame generation not wanted, no swap chain
/// yet).
pub fn prepare(list: &crate::external::Recording<'_>, inputs: &PrepareInputs) -> bool {
    // NVIDIA: DLSS frame generation in place of ours (`crate::nv::dlssg`).
    if crate::nv::dlssg::in_place() {
        crate::nv::dlssg::dispatched(list, inputs);
        return false;
    }
    if status() != Status::Ready {
        return false;
    }
    // (Auto-steer's sample of the game's depth, on its list: `crate::steer`.)
    // SAFETY: the bridge's host resource, live while the list records.
    if let Some(depth) = unsafe { ID3D12Resource::from_raw_borrowed(&inputs.depth.resource) } {
        crate::host::steer_at_prepare(list.host_list(), depth, d3d12_state(inputs.depth.state));
    }
    if !wanted_now() {
        return false;
    }
    let Some(screen) = *DISPLAY.lock().unwrap_or_else(|e| e.into_inner()) else {
        return false;
    };
    // (The card-cost ring times this pass apart from the upscaler.)
    list.retime(crate::external::PREPARE_COST);
    let frame = PREPARE_ID.load(Relaxed) + 1;
    if inputs.reset {
        RESET.store(true, Relaxed);
    }
    PREPARE_ID.store(frame, Relaxed);
    FRAME_TIMES.lock().unwrap_or_else(|e| e.into_inner())[(frame % 8) as usize] = (frame, inputs.frame_time_ms);
    list.prepared(frame);
    // (`MUD_FG_SHADOW_MASK=4`: the pixels whose sun shadow changed since the
    // last real frame, for the band our in-between frames make afresh on
    // their lane. Nothing without the switch.)
    if crate::fgshadow::on()
        // SAFETY: the bridge's host resource, live while the list records.
        && let Some(title) = unsafe { ID3D12Resource::from_raw_borrowed(&inputs.motion.resource) }
    {
        crate::fgshadow::prepare(list, title, d3d12_state(inputs.motion.state), inputs.motion_scale, frame);
    }
    // The game's motion for our frames (`crate::interp`).
    if crate::interp::stash_wanted() {
        stash_motion(list.commands(), frame, inputs, screen);
    }
    if frame.is_multiple_of(600) {
        tracing::info!(
            frame,
            render = ?inputs.render_size,
            jitter = ?inputs.jitter,
            motion_scale = ?inputs.motion_scale,
            frame_time_ms = inputs.frame_time_ms,
            reset = inputs.reset,
            near = inputs.near,
            far = inputs.far,
            fov = inputs.fov,
            depth = ?inputs.depth.description,
            motion = ?inputs.motion.description,
            "frame generation: what a prepare pass is given"
        );
    }
    once!(info, frame, render = ?inputs.render_size, ?screen, "frame generation: the game's motion first stashed for GDFG's frames");
    true
}

/// The game's motion vectors and depth of prepare pass `frame` stashed for
/// `crate::interp`'s frames.
fn stash_motion(list: &ID3D12GraphicsCommandList, frame: u64, inputs: &PrepareInputs, display: (u32, u32)) {
    // SAFETY: the bridge's host resources, live while the list records.
    let (Some(motion), Some(depth)) = (unsafe { ID3D12Resource::from_raw_borrowed(&inputs.motion.resource) }, unsafe {
        ID3D12Resource::from_raw_borrowed(&inputs.depth.resource)
    }) else {
        return;
    };
    let flags = inputs.upscaler_flags;
    let grid = if flags & DISPLAY_RESOLUTION_MOTION_VECTORS != 0 { [display.0, display.1] } else { inputs.render_size };
    let done = crate::interp::stash(&crate::interp::GameMotion {
        list,
        frame,
        motion: (motion, d3d12_state(inputs.motion.state)),
        depth: (depth, d3d12_state(inputs.depth.state)),
        render: inputs.render_size,
        grid,
        scale: inputs.motion_scale,
        inverted: flags & DEPTH_INVERTED != 0,
        // SAFETY: as above (a null resource: none given).
        reactive: unsafe { ID3D12Resource::from_raw_borrowed(&inputs.reactive.resource) }.map(|r| (r, d3d12_state(inputs.reactive.state))),
        // SAFETY: as above.
        transparency: unsafe { ID3D12Resource::from_raw_borrowed(&inputs.transparency.resource) }
            .map(|r| (r, d3d12_state(inputs.transparency.state))),
        // (GDFG: the camera its velocity pass drew with, by its render size
        // and jitter.)
        camera: crate::fgcamera::on().then(|| crate::fgcamera::take(inputs.render_size, inputs.jitter)).flatten(),
    });
    once!(info, done, render = ?inputs.render_size, ?grid, scale = ?inputs.motion_scale, "motion interpolation: the game's motion stashed for the in-between frames");
}

/// The presented frame rate from the swap chain's statistics over
/// `seconds`, if they are plausible for `real` frames: at least as many,
/// at most four times as many (and the gap frames).
fn presented_rate(before: u32, after: u32, real: u32, seconds: f64) -> Option<f64> {
    let shown = after.wrapping_sub(before);
    (seconds > 0.0 && real > 0 && shown >= real && shown <= real * 5)
        .then(|| f64::from(shown) / seconds)
}

/// What one present was: one of the game's frames, one of our in-between
/// frames (whether made with the HUD-less picture), or a gap frame (the last
/// real frame carried on while the next one is late; not frame generation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Real,
    Between { hudless: bool },
    Gap,
}

/// What a present adds to the rate meter: real frames, generated frames, and
/// generated frames made with the HUD-less picture. A gap frame adds none.
fn counted(shown: Shown) -> [u32; 3] {
    match shown {
        Shown::Real => [1, 0, 0],
        Shown::Between { hudless } => [0, 1, u32::from(hudless)],
        Shown::Gap => [0, 0, 0],
    }
}

/// The presenter's meter of real and generated frames, for the overlay's
/// frame generation line (only while in-between frames are made or the
/// switch is on: gap frames never show as frame generation) and the log.
pub(crate) struct Rates {
    since: Instant,
    real: u32,
    generated: u32,
    gaps: u32,
    statistics: Option<u32>,
    rate: Option<crate::overlay::ui::Generation>,
    /// Generated frames given a HUD-less picture since the last rate.
    with_hudless: u32,
}

impl Rates {
    pub(crate) fn new() -> Rates {
        Rates { since: Instant::now(), real: 0, generated: 0, gaps: 0, statistics: None, rate: None, with_hudless: 0 }
    }

    /// After a present (`shown`): counts it, and every second reads how many
    /// the swap chain presented.
    pub(crate) fn after_present(&mut self, swap_chain: &IDXGISwapChain3, shown: Shown) {
        let [real, made, hudless] = counted(shown);
        self.real += real;
        self.generated += made;
        self.with_hudless += hudless;
        self.gaps += u32::from(shown == Shown::Gap);
        let seconds = self.since.elapsed().as_secs_f64();
        if seconds < 1.0 {
            return;
        }
        let mut stats = DXGI_FRAME_STATISTICS::default();
        // SAFETY: a plain query of our swap chain.
        let count = unsafe { swap_chain.GetFrameStatistics(&mut stats) }.ok().map(|()| stats.PresentCount);
        let measured = match (self.statistics, count) {
            (Some(before), Some(after)) => presented_rate(before, after, self.real, seconds),
            _ => None,
        };
        let real_fps = f64::from(self.real) / seconds;
        let share = f64::from(self.generated) / f64::from(self.real.max(1));
        let hudless = f64::from(self.with_hudless) / f64::from(self.generated.max(1));
        static LINES: AtomicU64 = AtomicU64::new(0);
        if self.generated > 0 && LINES.fetch_add(1, Relaxed).is_multiple_of(10) {
            tracing::info!(
                "frame generation (GDFG): {} of {} frames generated, {} of them with the HUD-less picture; since the start: in-between frames made with both frames' cameras {} (MUD_FRAMEGEN_CAMERA), with the title's UI layer {} (MUD_FRAMEGEN_UI_LAYER); frames shown as they are, nothing moved: without the game's motion (menus, paused) {}, with UI and no HUD-less picture {}",
                self.generated,
                self.real,
                self.with_hudless,
                crate::interp::CAMERA_FRAMES.load(Relaxed),
                crate::interp::UI_FRAMES.load(Relaxed),
                crate::interp::without_motion(),
                crate::interp::MISSED_FRAMES.load(Relaxed),
            );
        }
        // (Gap frames are shown, not generated: the presented rate counts
        // them, the frame generation line only with frames generated or the
        // switch on.)
        self.rate = (self.generated > 0 || crate::live::FRAMEGEN.get()).then(|| crate::overlay::ui::Generation {
            presented_fps: measured.unwrap_or(real_fps * (1.0 + share) + f64::from(self.gaps) / seconds),
            real_fps,
            measured: measured.is_some(),
            share,
            hudless,
        });
        (self.since, self.real, self.generated, self.gaps, self.statistics) = (Instant::now(), 0, 0, 0, count);
        self.with_hudless = 0;
    }

    /// The rates for the overlay.
    pub(crate) fn rate(&self) -> Option<crate::overlay::ui::Generation> {
        self.rate
    }
}

/// The HUD-less picture (`MUD_FRAMEGEN_HUDLESS`, on unless `0`): the
/// title's picture as it is right before its UI composite, which our frames
/// are made from so that the UI's pixels are never moved by the scene's
/// motion.
///
/// The title draws its HUD (Scaleform) into a target of its own, cleared
/// each frame, then lays it over the finished picture with one triangle over
/// the screen of the programs `sga_dr_vs_pos_color_tex` and `default_ps_tex`
/// into the picture it presents (capture-1, lists 332-337: the TAA2 spatial
/// upscale writes #66, the UI goes into #3947, `337:14` composites #3947
/// over #66). Before the first such draw of a frame whose target is the
/// presented picture's size and format, the target is copied on the title's
/// list ([`capture_hudless`]); our thread takes it at the present
/// ([`hudless_picture`]). A frame without it (menus, another composite) has
/// none, as before.
pub(crate) fn hudless_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = hudless_switch(std::env::var("MUD_FRAMEGEN_HUDLESS").ok().as_deref());
        tracing::info!(on, "frame generation: the HUD-less picture before the title's UI composite (MUD_FRAMEGEN_HUDLESS)");
        on
    })
}

fn hudless_switch(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// A program of the title's UI composite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiPart {
    Vertex,
    Pixel,
}

/// The UI composite's programs, by the names in their containers.
const UI_COMPOSITE: [(&str, &[u8], UiPart); 2] = [
    ("vertex", b"sga_dr_vs_pos_color_tex", UiPart::Vertex),
    ("pixel", b"default_ps_tex", UiPart::Pixel),
];

fn ui_part_of(stage: &str, container: &[u8]) -> Option<UiPart> {
    UI_COMPOSITE
        .iter()
        .find(|(s, name, _)| *s == stage && container.windows(name.len()).any(|w| w == *name))
        .map(|(.., part)| *part)
}

/// Its part in the title's UI composite, for a shader of `stage` (none
/// without the HUD-less picture).
pub(crate) fn ui_part(stage: &str, container: &[u8]) -> Option<UiPart> {
    hudless_on().then(|| ui_part_of(stage, container)).flatten()
}

/// The title's presented picture: width and height, and format (from the
/// presenter, each present).
static PICTURE: AtomicU64 = AtomicU64::new(0);
static PICTURE_FORMAT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

pub(crate) fn presented_picture(size: (u32, u32), format: DXGI_FORMAT) {
    PICTURE.store((u64::from(size.0) << 32) | u64::from(size.1), Relaxed);
    PICTURE_FORMAT.store(format.0, Relaxed);
}

/// Formats one swap chain format is copied from (as the presenter's).
fn family(format: i32) -> Option<u8> {
    Some(match format {
        27..=32 => 1,
        87 | 90 | 91 => 2,
        23..=25 => 3,
        9..=14 => 4,
        _ => return None,
    })
}

/// Whether a target of `size` and `format` is the presented picture's.
fn is_picture(size: (u32, u32), format: i32, picture: u64, picture_format: i32) -> bool {
    let (w, h) = ((picture >> 32) as u32, picture as u32);
    w != 0 && size == (w, h) && family(format).is_some() && family(format) == family(picture_format)
}

/// The title's copy of the HUD-less picture (kept in the common state
/// between uses), its size and format.
static HUDLESS: Mutex<Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>> = Mutex::new(None);
/// Lists with a copy submitted since the last present ([`submitted_hudless`]).
static CAPTURES: AtomicU64 = AtomicU64::new(0);

/// A list that copies the HUD-less picture is being submitted. Lists are
/// translated on several threads ahead of the presents before them: which
/// frame a copy is of is known only here, on the thread that presents too.
/// (Counted as it was recorded, the next frame's copy was taken for this
/// one's, or left out as a second one, and the UI was interpolated.)
pub(crate) fn submitted_hudless(list: usize) {
    CAPTURES.fetch_add(1, Relaxed);
    if crate::hudfirst::on() {
        crate::hudfirst::submitted(list);
    }
}

/// At a present: the title's HUD-less picture for it, its size and format,
/// if a copy was submitted since the present before (the first of them
/// with `MUD_FRAMEGEN_HUD_FIRST`, the last otherwise); counted for the
/// recording's HUDLESS line.
fn taken_hudless() -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    let copies = CAPTURES.swap(0, Relaxed);
    let taken = if crate::hudfirst::on() {
        crate::hudfirst::presented()
    } else if copies == 0 {
        None
    } else {
        HUDLESS.lock().unwrap_or_else(|e| e.into_inner()).clone()
    };
    crate::hudfirst::counted(copies, taken.is_some());
    taken
}

/// For our own frames (`crate::host::multi`),
/// at the game's present: the title's HUD-less picture of this frame (the
/// common state), if one was taken for it and it is `picture`'s size.
pub(crate) fn hudless_picture(picture: (u32, u32)) -> Option<ID3D12Resource> {
    if !hudless_on() {
        return None;
    }
    let title = taken_hudless().filter(|(_, size, _)| *size == picture);
    // (A UI composite whose copy found no slot since the last present: this
    // frame has UI the HUD-less picture does not leave out.)
    MISSED_NOW.store(HUDLESS_MISSED.swap(0, Relaxed) > 0 && title.is_none(), Relaxed);
    let ui = title.as_ref().and_then(|_| crate::hudfirst::presented_ui()).filter(|_| ui_layer_on());
    *TAKEN_UI.lock().unwrap_or_else(|e| e.into_inner()) = ui;
    title.map(|(t, ..)| t)
}

/// `MUD_FRAMEGEN_UI_LAYER` (on unless `0`; the user's drive E, 2026-12-12: the
/// HUD ghosted in the in-between frames). Off for an afternoon: the texture
/// the UI composite reads first in the world (with 5 levels) is not the UI
/// layer, and laid over the in-between frames it smeared the HUD's colours
/// over the scene (play-1797079901). The UI layer is the composite's view of
/// the picture's size with one level ([`ui_read`]; the title draws its UI, the
/// minimap among it, into it: `MUD_FG_TARGET_PROBE`): with it the HUD of the
/// in-between frames sits between its real frames' (play-1797085911: the
/// health bar 0.64 from the next real frame's against 1.25 between real
/// frames, the median of 0 to 255). The title draws its UI into a
/// texture of its own and lays it over the picture with one triangle (its UI
/// composite, [`UI_COMPOSITE`]). That texture is copied there, beside the
/// HUD-less picture ([`capture_hudless`], with `MUD_FRAMEGEN_HUD_FIRST`'s
/// copies, `crate::hudfirst::ui_texture_for`), and our in-between frames lay
/// it over the scene as the composite does (`crate::interp`'s `vectors`),
/// wherever that remakes the real frame from its HUD-less picture; elsewhere
/// the HUD is told by the difference of the two pictures, as before.
pub(crate) fn ui_layer_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = ui_layer_of(std::env::var("MUD_FRAMEGEN_UI_LAYER").ok().as_deref());
        tracing::info!(on, "frame generation: the title's UI layer laid over our in-between frames as its composite lays it (MUD_FRAMEGEN_UI_LAYER)");
        on
    })
}

/// [`ui_layer_on`]'s value: on unless `0` or `off`. Pure.
fn ui_layer_of(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// UI composites since the last present whose HUD-less copy found no slot
/// (`crate::hudfirst`'s all busy), and whether [`hudless_picture`]'s last call
/// was of a frame with UI and no HUD-less picture ([`hudless_missed`]).
static HUDLESS_MISSED: AtomicU64 = AtomicU64::new(0);
static MISSED_NOW: AtomicBool = AtomicBool::new(false);

/// Whether the frame [`hudless_picture`] was last asked for has UI and no
/// HUD-less picture (its copy found no slot): its in-between frames are the
/// frame as it is, nothing of it moved, the UI with it (2026-12-12, the
/// user's "why are motion vectors being applied to UI?": made from the
/// picture with its UI, the in-between frames moved the health bars with the
/// scene).
pub(crate) fn hudless_missed() -> bool {
    MISSED_NOW.load(Relaxed)
}

/// The UI layer copy taken with the HUD-less picture [`hudless_picture`]
/// gave last, its size and format.
static TAKEN_UI: Mutex<Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)>> = Mutex::new(None);

/// The UI layer copy taken with the HUD-less picture [`hudless_picture`]
/// gave last (on the same thread, right after it).
pub(crate) fn ui_layer() -> Option<ID3D12Resource> {
    TAKEN_UI.lock().unwrap_or_else(|e| e.into_inner()).take().map(|(t, ..)| t)
}

thread_local! {
    /// The title's UI composite is being bound on this thread ([`ui_binding`]),
    /// and the texture it reads, once seen ([`ui_read`]).
    static UI_BOUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static UI_SOURCE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A pipeline's views are about to be made for a draw (`crate::draw`): note
/// whether it is the title's UI composite.
pub(crate) fn ui_binding(p: &crate::pipeline::host::HostPipeline) {
    let bound = p.is_ui_composite && wanted_now() && ui_layer_on();
    UI_BOUND.with(|b| b.set(bound));
    if bound {
        UI_SOURCE.with(|s| s.set(0));
    }
}

/// `MUD_FRAMEGEN_STENCIL_LOG=1` (a probe, off by default; 2026-12-12): which
/// stencil bits the title's programs write, so that frame generation's
/// stencil classes (`MUD_FRAMEGEN_STENCIL_MASK`) can name the bits of cars
/// and people. A line once per program, reference and write mask (at most
/// [`STENCIL_LINES`]).
pub(crate) fn stencil_log_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_FRAMEGEN_STENCIL_LOG").is_ok_and(|v| matches!(v.trim(), "1" | "on")))
}

/// The most lines [`stencil_noted`] says.
const STENCIL_LINES: usize = 512;

/// A draw of `p`, whose depth state writes stencil bits, with the stencil
/// reference `reference` (`crate::draw`'s preparation): said once per
/// program, reference and write mask ([`stencil_log_on`]).
pub(crate) fn stencil_noted(p: &crate::pipeline::host::HostPipeline, reference: Option<u32>) {
    static SEEN: Mutex<Vec<(usize, u32, u8)>> = Mutex::new(Vec::new());
    let key = (std::ptr::from_ref(p) as usize, reference.unwrap_or(u32::MAX), p.stencil_writes);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() >= STENCIL_LINES || seen.contains(&key) {
        return;
    }
    seen.push(key);
    drop(seen);
    tracing::info!(
        program = %crate::host::costs::name_of(p),
        reference = ?reference.map(|r| format!("{r:#04x}")),
        write_mask = format_args!("{:#04x}", p.stencil_writes),
        bits = format_args!("{:#04x}", reference.unwrap_or(0) & u32::from(p.stencil_writes)),
        "stencil: a program writes stencil bits (MUD_FRAMEGEN_STENCIL_LOG)"
    );
}

/// `MUD_FG_PROGRAM_PROBE=<names>` (a probe, off by default; 2026-12-12, GDFG):
/// for each of the title's programs whose name holds one of the
/// comma-separated `names` (`crate::host::costs::name_of`), a log line once
/// per texture it reads or writes as its views are made: its format, size,
/// levels and flags (at most [`PROBE_LINES`]). Which of a pass's textures is
/// which (the glass's own motion before `CS_CombineVelocityTextures`
/// combines it, say) is told so.
fn probe_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        std::env::var("MUD_FG_PROGRAM_PROBE")
            .ok()
            .map(|v| v.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default()
    })
}

/// The most lines [`probe_view`] says.
const PROBE_LINES: usize = 256;

thread_local! {
    /// The probed program being bound on this thread ([`probe_binding`]).
    static PROBING: std::cell::RefCell<Option<std::sync::Arc<str>>> = const { std::cell::RefCell::new(None) };
}

/// A pipeline's views are about to be made (`crate::draw`'s bind): whether
/// it is a probed program ([`probe_names`]).
pub(crate) fn probe_binding(p: &crate::pipeline::host::HostPipeline) {
    let names = probe_names();
    if names.is_empty() {
        return;
    }
    let name = crate::host::costs::name_of(p);
    let probed = names.iter().any(|n| name.contains(n.as_str()));
    PROBING.with(|c| *c.borrow_mut() = probed.then_some(name));
}

/// A texture a view of the program being bound reads (`write` false) or
/// writes: said once per program and texture while probing.
pub(crate) fn probe_view(resource: crate::object::This, write: bool) {
    let Some(program) = PROBING.with(|c| c.borrow().clone()) else { return };
    static SEEN: Mutex<Vec<(usize, usize, bool)>> = Mutex::new(Vec::new());
    let key = (std::sync::Arc::as_ptr(&program).cast::<u8>() as usize, resource as usize, write);
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() >= PROBE_LINES || seen.contains(&key) {
            return;
        }
        seen.push(key);
    }
    let Some(texture) = crate::resource::host_resource(resource) else { return };
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    tracing::info!(
        %program,
        write,
        title = format_args!("{:#x}", resource as usize),
        format = d.Format.0,
        width = d.Width,
        height = d.Height,
        layers = d.DepthOrArraySize,
        levels = d.MipLevels,
        flags = format_args!("{:#x}", d.Flags.0),
        "probe: a texture the program reads or writes (MUD_FG_PROGRAM_PROBE)"
    );
}

/// `MUD_FG_TARGET_PROBE=<frames>` (a probe, off by default; 2026-12-12, the
/// user's "fix the ui": the minimap is in the HUD-less picture): every draw
/// into a target of the presented picture's size, in order, for the frames
/// named (comma separated; `1`: the 13,000th and 15,000th, in the world in a
/// scripted run), with its program, target and format: which passes draw on
/// the picture after the upscaling and before the UI composite.
fn target_probe_frames() -> &'static [u64] {
    static FRAMES: OnceLock<Vec<u64>> = OnceLock::new();
    FRAMES.get_or_init(|| match std::env::var("MUD_FG_TARGET_PROBE").ok().as_deref().map(str::trim) {
        None | Some("" | "0") => Vec::new(),
        Some("1") => vec![13_000, 15_000],
        Some(list) => list.split(',').filter_map(|f| f.trim().parse().ok()).collect(),
    })
}

/// A draw of `p` into the title's render target `target` (`crate::draw`'s
/// preparation): said while probing ([`target_probe_on`]).
pub(crate) fn target_probe(p: &crate::pipeline::host::HostPipeline, target: usize) {
    let frames = target_probe_frames();
    if frames.is_empty() || target == 0 {
        return;
    }
    let frame = crate::frame::current();
    if !frames.contains(&frame) {
        return;
    }
    let picture = PICTURE.load(Relaxed);
    let (w, h) = ((picture >> 32) as u32, picture as u32);
    let Some(texture) = crate::resource::host_resource(target as crate::object::This) else { return };
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    if (d.Width as u32, d.Height) != (w, h) {
        return;
    }
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) >= 600 {
        return;
    }
    tracing::info!(
        frame,
        program = %crate::host::costs::name_of(p),
        target = format_args!("{target:#x}"),
        format = d.Format.0,
        ui_composite = p.is_ui_composite,
        "probe: a draw into a target of the picture's size (MUD_FG_TARGET_PROBE)"
    );
}

/// A texture a draw reads (`crate::draw`'s shader views): of the UI
/// composite's, its UI layer: the one of the presented picture's size with
/// one level (the title draws its UI, the minimap among it, into such an
/// RGBA8 target: `MUD_FG_TARGET_PROBE`, play-1797085700; the composite's first
/// view in the world is another texture of 5 levels, which laid over the
/// in-between frames smeared the HUD's colours, 2026-12-12).
pub(crate) fn ui_read(resource: crate::object::This) {
    if !UI_BOUND.with(std::cell::Cell::get) || UI_SOURCE.with(std::cell::Cell::get) != 0 {
        return;
    }
    let Some(texture) = crate::resource::host_resource(resource) else { return };
    // SAFETY: a plain query of a live texture.
    let d = unsafe { texture.GetDesc() };
    let picture = PICTURE.load(Relaxed);
    let size = ((picture >> 32) as u32, picture as u32);
    if d.MipLevels == 1 && d.DepthOrArraySize == 1 && (d.Width as u32, d.Height) == size {
        UI_SOURCE.with(|s| s.set(resource as usize));
    }
}

/// The number of the prepare pass submitted for this present (its stash of
/// the game's motion: `crate::interp`'s request).
pub(crate) fn prepared_for() -> u64 {
    PREPARED_FOR.load(Relaxed)
}

/// The title's reset (a camera cut) since the last generation, taken.
pub(crate) fn take_reset() -> bool {
    RESET.swap(false, Relaxed)
}

/// Before the title's UI composite on `list`, whose first target is
/// `resource` (host texture `texture`, in the render target state): copies
/// it, once a frame, if it is the presented picture and frames are being
/// generated. On the same queue as the presenter, so the copy runs before
/// that frame's present and after the one before.
pub(crate) fn capture_hudless(
    list: &crate::host::HostList,
    resource: crate::object::This,
    texture: &ID3D12Resource,
) {
    if !ready() || !wanted_now() {
        return;
    }
    // SAFETY: a plain query of a live texture.
    let desc = unsafe { texture.GetDesc() };
    let size = (desc.Width as u32, desc.Height);
    // (A copy of the whole texture: one level, one layer, one sample, as ours.)
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.MipLevels == 1
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1;
    if !plain
        || !is_picture(
            size,
            desc.Format.0,
            PICTURE.load(Relaxed),
            PICTURE_FORMAT.load(Relaxed),
        )
    {
        once!(
            info,
            ?size,
            format = desc.Format.0,
            "frame generation: a UI composite into another target than the presented picture; no HUD-less picture from it"
        );
        return;
    }
    // (The first of a list: the title has one composite a frame.)
    const HUDLESS_COPY: usize = usize::MAX - 0x4a;
    if !list.first_use(HUDLESS_COPY) {
        return;
    }
    let frame = crate::queue::title_presents() + 1;
    // (MUD_FRAMEGEN_HUD_FIRST: each copy in a texture of its own, the
    // present takes the first of its frame: `crate::hudfirst`.)
    let mut kept = HUDLESS.lock().unwrap_or_else(|e| e.into_inner());
    let copy = if crate::hudfirst::on() {
        drop(kept);
        let made = || texture_made(size, desc.Format).map(|(t, ..)| t);
        let Some(copy) = crate::hudfirst::texture_for(list.id(), size, desc.Format, made) else {
            // (No slot free: this frame has UI and no HUD-less picture;
            // its in-between frames must not move the UI, `hudless_missed`.)
            HUDLESS_MISSED.fetch_add(1, Relaxed);
            return;
        };
        copy
    } else {
        if kept
            .as_ref()
            .is_none_or(|(_, s, f)| (*s, *f) != (size, desc.Format))
        {
            *kept = texture_made(size, desc.Format);
        }
        let Some((copy, ..)) = kept.as_ref() else {
            return;
        };
        copy.clone()
    };
    let copy = &copy;
    const RENDER_TARGET: u32 = 0x4;
    const COPY_SOURCE: u32 = 0x800;
    crate::list::ensure_state(list, resource, COPY_SOURCE);
    list.keep(copy);
    // SAFETY: an open list (its held barriers go first, by its `Deref`); the
    // title's target is in the copy state, ours common between uses.
    unsafe {
        let l = &list.list;
        l.ResourceBarrier(&[crate::host::transition(
            copy,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )]);
        l.CopyResource(copy, texture);
        l.ResourceBarrier(&[crate::host::transition(
            copy,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    crate::list::ensure_state(list, resource, RENDER_TARGET);
    list.copies_hudless();
    // The title's UI layer, beside it in the same slot (`MUD_FRAMEGEN_UI_LAYER`).
    if crate::hudfirst::on() && ui_layer_on() {
        capture_ui(list);
    }
    once!(
        info,
        ?size,
        format = desc.Format.0,
        frame,
        "frame generation: the picture is copied before the title's UI composite (HUD-less)"
    );
}

/// Copies the texture the title's UI composite reads (its UI layer, noted by
/// [`ui_read`] as the draw's views were made) into the HUD-less copy's slot
/// (`crate::hudfirst::ui_texture_for`), on `list`, right before the
/// composite reads it.
fn capture_ui(list: &crate::host::HostList) {
    const COPY_SOURCE: u32 = 0x800;
    const SHADER_RESOURCE: u32 = 0x40 | 0x80;
    let source = UI_SOURCE.with(|s| s.replace(0));
    if source == 0 {
        once!(info, "frame generation: no UI layer seen for the title's UI composite; the HUD told by the pictures (MUD_FRAMEGEN_UI_LAYER)");
        return;
    }
    let source = source as crate::object::This;
    let Some(texture) = crate::resource::host_resource(source) else { return };
    // SAFETY: a plain query of a live texture.
    let desc = unsafe { texture.GetDesc() };
    // (In the world the title's UI texture has levels below its first, 5 in
    // play-1797074810; the composite draws the first: that one is copied.)
    let plain = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.DepthOrArraySize == 1 && desc.SampleDesc.Count == 1;
    if !plain {
        once!(info, levels = desc.MipLevels, layers = desc.DepthOrArraySize, "frame generation: the UI layer is no plain texture; the HUD told by the pictures (MUD_FRAMEGEN_UI_LAYER)");
        return;
    }
    let size = (desc.Width as u32, desc.Height);
    let made = || texture_made(size, desc.Format).map(|(t, ..)| t);
    let Some(copy) = crate::hudfirst::ui_texture_for(list.id(), size, desc.Format, made) else { return };
    crate::list::ensure_state(list, source, COPY_SOURCE);
    list.keep(&copy);
    // SAFETY: an open list (its held barriers go first); the title's UI
    // texture in the copy state, ours common between uses.
    unsafe {
        let l = &list.list;
        l.ResourceBarrier(&[crate::host::transition(&copy, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST)]);
        if desc.MipLevels <= 1 {
            l.CopyResource(&copy, texture);
        } else {
            // (Its first level alone, into ours of one level.)
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&copy),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            l.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        l.ResourceBarrier(&[crate::host::transition(&copy, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
    }
    crate::list::ensure_state(list, source, SHADER_RESOURCE);
    once!(info, ?size, format = desc.Format.0, "frame generation: the title's UI layer copied beside the HUD-less picture (MUD_FRAMEGEN_UI_LAYER)");
}

fn texture_made(
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<(ID3D12Resource, (u32, u32), DXGI_FORMAT)> {
    let device = &crate::host::host()?.device;
    texture(device, size, format, D3D12_RESOURCE_STATE_COMMON).map(|t| (t, size, format))
}

/// A texture of ours, in `state`.
fn texture(
    device: &ID3D12Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a texture.
    match unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    } {
        Ok(()) => made,
        Err(e) => {
            once!(warn, error = %e, ?size, format = format.0, "frame generation: no texture for the HUD-less picture; frames go without it");
            None
        }
    }
}


/// A line for the menu: what frame generation is this run.
pub(crate) fn status_line() -> (String, bool) {
    match status() {
        Status::Off => ("Waiting for the upscaler: our frames are made from its depth and motion vectors.".to_owned(), false),
        Status::NoUpscaler => ("Needs the PC FSR upscaler (-Fsr3 / -Fsr4K): applies on restart with it.".to_owned(), false),
        Status::Ready if crate::nv::dlssg::in_place() => ("DLSS frame generation is in place of GDFG on this card.".to_owned(), true),
        Status::Ready => ("Switches at the next frame (GDFG, shown by our own thread).".to_owned(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_comes_from_the_variable_then_the_menu() {
        assert!(!parse_asked(None, None));
        assert!(parse_asked(Some("1"), None));
        assert!(!parse_asked(Some("0"), Some("1")));
        assert!(parse_asked(Some(" 1 "), Some("0")));
        assert!(parse_asked(None, Some("1")));
        assert!(!parse_asked(Some(""), Some("0")));
        assert!(parse_asked(Some(""), Some("1")));
        assert!(!parse_asked(None, Some("yes")));
    }

    /// The UI composite's two programs are found by their names (capture-1,
    /// `337:14`), each in its own stage; their kin are not.
    #[test]
    fn the_ui_composite_is_found_by_its_programs() {
        let container = |name: &str| [b"DXBC....".as_slice(), name.as_bytes(), b"\0RDAT".as_slice()].concat();
        assert_eq!(ui_part_of("vertex", &container("sga_dr_vs_pos_color_tex")), Some(UiPart::Vertex));
        assert_eq!(ui_part_of("pixel", &container("default_ps_tex")), Some(UiPart::Pixel));
        assert_eq!(ui_part_of("vertex", &container("sga_dr_vs_pos")), None);
        assert_eq!(ui_part_of("pixel", &container("sga_dr_ps")), None);
        assert_eq!(ui_part_of("pixel", &container("sga_dr_vs_pos_color_tex")), None);
        assert_eq!(ui_part_of("compute", &container("default_ps_tex")), None);
        assert!(hudless_switch(None) && hudless_switch(Some("1")) && !hudless_switch(Some(" 0")));
    }

    /// The copy is taken only of a target that is the presented picture:
    /// its size, and a format the presenter copies alike.
    #[test]
    fn only_the_presented_picture_is_taken() {
        let picture = (3840u64 << 32) | 2160;
        assert!(is_picture((3840, 2160), 28, picture, 28));
        assert!(is_picture((3840, 2160), 29, picture, 28)); // its sRGB view's format
        assert!(!is_picture((3840, 2160), 87, picture, 28));
        assert!(!is_picture((2560, 1440), 28, picture, 28)); // the UI's own target at another size
        assert!(!is_picture((3840, 2160), 28, 0, 28)); // nothing presented yet
        assert!(!is_picture((3840, 2160), 41, picture, 41));
    }

    /// In-between frames count as generated; gap frames as neither real nor
    /// generated (they never show as frame generation).
    #[test]
    fn our_in_between_frames_count_as_generated_and_gap_frames_as_neither() {
        assert_eq!(counted(Shown::Real), [1, 0, 0]);
        assert_eq!(counted(Shown::Between { hudless: true }), [0, 1, 1]);
        assert_eq!(counted(Shown::Between { hudless: false }), [0, 1, 0]);
        assert_eq!(counted(Shown::Gap), [0, 0, 0]);
        // Three for one at 10 fps: 10 real, 20 generated, 30 shown.
        let second = (0..10)
            .flat_map(|_| [Shown::Between { hudless: true }, Shown::Between { hudless: true }, Shown::Real])
            .map(counted);
        let sum = second.fold([0; 3], |a, c| [a[0] + c[0], a[1] + c[1], a[2] + c[2]]);
        assert_eq!(sum, [10, 20, 20]);
    }

    #[test]
    fn presented_rates_must_be_plausible() {
        assert_eq!(presented_rate(100, 220, 60, 1.0), Some(120.0));
        assert_eq!(presented_rate(u32::MAX - 9, 50, 30, 1.0), Some(60.0));
        assert_eq!(presented_rate(100, 120, 60, 1.0), None);
        assert_eq!(presented_rate(100, 500, 60, 1.0), None);
        assert_eq!(presented_rate(100, 160, 0, 1.0), None);
    }

    /// The game's frame time is kept by the pass's number, and only when
    /// plausible.
    #[test]
    fn a_prepare_pass_frame_time_is_found_by_its_number() {
        FRAME_TIMES.lock().unwrap()[(1001 % 8) as usize] = (1001, 22.5);
        assert_eq!(frame_time_of(1001), Some(22.5));
        assert_eq!(frame_time_of(1009), None, "another pass in the same place");
        FRAME_TIMES.lock().unwrap()[(1002 % 8) as usize] = (1002, 0.0);
        assert_eq!(frame_time_of(1002), None);
        assert_eq!(frame_time_of(0), None);
    }
}
