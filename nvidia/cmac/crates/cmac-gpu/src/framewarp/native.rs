//! LARP More Better's own camera warp, beside NVIDIA's. In first person the camera's own step is
//! carried on by depth, so that near things move further than far ones; and where NVIDIA's file is
//! not there, or its warp failed, the look is turned around the eye here. Both are on whenever
//! Frame Warp itself runs, and both run only where the warp goes straight to the window: with
//! frame generation on, every frame takes the path it took before.
//!
//! From LARP More Better v0.8.1 (larp-more-better/larp-more-better, 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/framewarp.rs`, `framewarp.hlsl` and the camera step of `framewarp/pose.rs`
//! (`LARP_FRAME_WARP_PARALLAX`, `LARP_FRAME_WARP_BACKEND`); 2026-12-22.
//!
//! Different here:
//! - The look's prediction stays the one this engine has ([`super::PoseTracker`]); only the
//!   camera's position between the last two frames is new to it.
//! - The interface is in planes of its own that go over the picture afterwards, so More Better's
//!   passes that find it in the picture are not needed.
//! - On a horse, a boat or in a wagon the step is left out: what the player sits on moves with the
//!   camera, and a step by depth would push it.
//! - The pipelines are made before the world shows ([`prepare_before_world`]) or not at all.
//! - The matrices are root constants: no mapped memory to keep per frame.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Once, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use super::{ConsumedInput, View, WarpPath, axis, dot3, orbit_view, to_f32_16, transition};

const SHADER: &str = include_str!("native.hlsl");
const PASSES: usize = 6;
const ROTATE: usize = 0;
const KEEP: usize = 1;
const CLEAR: usize = 2;
const SPLAT: usize = 3;
const SELECT: usize = 4;
const RESOLVE: usize = 5;

/// The entry point of pass `pass` in `native.hlsl`.
fn entry(pass: usize) -> PCSTR {
    match pass {
        ROTATE => s!("CS_Rotate"),
        KEEP => s!("CS_KeepBackground"),
        CLEAR => s!("CS_Clear"),
        SPLAT => s!("CS_ForwardSplat"),
        SELECT => s!("CS_SelectSplatSource"),
        _ => s!("CS_ResolveInpaint"),
    }
}

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const BACKGROUND: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const SPLATS: DXGI_FORMAT = DXGI_FORMAT_R32_UINT;
/// Recorded frames whose descriptors can wait for the card at once.
const SLOTS: usize = 8;
const SRVS: usize = 4;
const VIEWS: usize = SRVS + 4;
/// The three matrices and the options (`native.hlsl`, b0 and b1).
const MATRIX_WORDS: u32 = 48;
const OPTION_WORDS: u32 = 8;
const INVERTED: u32 = 1;
const HISTORY: u32 = 2;

/// Who turns the picture around the eye (`CMAC_FRAME_WARP_BACKEND`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Backend {
    /// NVIDIA's warp, and the passes here where it cannot (unset).
    #[default]
    Either,
    /// The passes here alone (`native`).
    Native,
    /// NVIDIA's warp alone (`0` or `ngx`).
    Ngx,
}

/// The two switches of the passes here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    /// `CMAC_FRAME_WARP_PARALLAX`, on unless `0`: in first person the camera's step by depth.
    step: bool,
    backend: Backend,
}

impl Asked {
    fn parse(parallax: Option<&str>, backend: Option<&str>) -> Self {
        let backend = match backend.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("native") => Backend::Native,
            Some("0" | "off" | "false" | "no" | "ngx" | "nvidia") => Backend::Ngx,
            _ => Backend::Either,
        };
        Self { step: super::switch(parallax, true), backend }
    }

    fn any(self) -> bool {
        self.step || self.backend != Backend::Ngx
    }

    /// Whether the passes here turn a frame that NVIDIA's warp could turn (`ngx`) or could not.
    fn turns(self, ngx: bool) -> bool {
        match self.backend {
            Backend::Either => !ngx,
            Backend::Native => true,
            Backend::Ngx => false,
        }
    }
}

pub(super) fn asked() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let parallax = std::env::var("CMAC_FRAME_WARP_PARALLAX").ok();
        let backend = std::env::var("CMAC_FRAME_WARP_BACKEND").ok();
        Asked::parse(parallax.as_deref(), backend.as_deref())
    })
}

/// Whether the warp here may stand in for NVIDIA's: Frame Warp's row of F1 is then there without
/// `nvngx_latewarp.dll`.
pub fn may_stand_in() -> bool {
    asked().backend != Backend::Ngx
}

/// Whether it can: asked for, and its passes are made.
pub(super) fn stands_in() -> bool {
    may_stand_in() && MADE.get().is_some_and(Option::is_some)
}

// ----- What a frame is warped by -----

/// The picture is turned around the eye, or redrawn by depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Turn,
    Step,
}

pub(super) struct Plan {
    kind: Kind,
    /// The late camera's picture to the rendered one, back, and to the last frame's.
    late: [[f32; 16]; 3],
    /// The rendered picture to the last frame's.
    to_last: [f32; 16],
    /// When the last frame's camera was, where the two make one movement; and this one's.
    last: Option<u64>,
    this: u64,
    /// The projection's two depth terms, as the shader takes them.
    lens: [f32; 2],
    inverted: bool,
    /// Whether the warp would show. A frame it does not is only remembered for the next.
    pub(super) visible: bool,
}

/// More Better's cuts between two frames: past these they are no one movement.
fn steady(last: &View, view: &View, ns: u64) -> bool {
    let moved: [f64; 3] = std::array::from_fn(|i| view.to_world[3][i] - last.to_world[3][i]);
    (1_000_000..=150_000_000).contains(&ns)
        && dot3(moved, moved) <= 2.5 * 2.5
        && (last.fov - view.fov).abs() <= 3.0_f32.to_radians()
        && dot3(axis(last, 2), axis(view, 2)) >= 25.0_f64.to_radians().cos()
}

/// The camera's movement of the last frame carried on for `frames` of it: two at the most, and
/// 15 cm at the most.
fn carried(moved: [f64; 3], frames: f64) -> [f64; 3] {
    let k = frames.clamp(0.0, 2.0);
    let far = dot3(moved, moved).sqrt() * k;
    if !far.is_finite() {
        return [0.0; 3];
    }
    moved.map(|v| v * k * if far > 0.15 { 0.15 / far } else { 1.0 })
}

fn stepped(mut view: View, by: [f64; 3]) -> View {
    for (at, by) in view.to_world[3].iter_mut().zip(by) {
        *at += by;
    }
    let at = axis(&view, 3);
    for i in 0..3 {
        view.from_world[3][i] = -dot3(at, axis(&view, i));
    }
    view
}

/// Whether a step moves anything half a pixel of the window: the nearest thing it can move is
/// 0.75 m away (what is nearer is the weapon and the hands, and stays).
fn step_shows(by: [f64; 3], view: &View, size: [u32; 2]) -> bool {
    let [x, y, back] = [0, 1, 2].map(|i| dot3(axis(view, i), by));
    let depth = 0.75 + back;
    let dx = (view.to_clip[0][0] * x).abs() + back.abs();
    let dy = (view.to_clip[1][1] * y).abs() + back.abs();
    (dx * f64::from(size[0])).hypot(dy * f64::from(size[1])) >= depth
}

/// The frame's warp by the passes here, or none where the frame goes the way it always went:
/// under frame generation, and where NVIDIA's warp turns it (`ngx`: it can) and there is no step
/// to add. `behind` is the frame before and when its camera was, `turned` whether `turn` shows.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    asked: Asked,
    path: WarpPath,
    ngx: bool,
    view: &View,
    c: ConsumedInput,
    turn: [f64; 2],
    turned: bool,
    behind: Option<&(View, u64)>,
    now: u64,
    size: [u32; 2],
    inverted: bool,
) -> Option<Plan> {
    let step = asked.step && c.first && !c.vehicle;
    if path != WarpPath::Direct || !(step || asked.turns(ngx)) {
        return None;
    }
    let last = behind.filter(|(v, ns)| steady(v, view, c.frame_ns.saturating_sub(*ns)));
    let mut target = orbit_view(view, turn[0], turn[1], 0.0);
    let mut by = [0.0; 3];
    if step && let Some((v, ns)) = last {
        let late = now.saturating_sub(c.frame_ns);
        if late <= 120_000_000 {
            let moved = std::array::from_fn(|i| view.to_world[3][i] - v.to_world[3][i]);
            by = carried(moved, late as f64 / (c.frame_ns - ns) as f64);
            target = stepped(target, by);
        }
    }
    let before = last.map_or(view, |(v, _)| v);
    let plan = Plan {
        kind: if step { Kind::Step } else { Kind::Turn },
        late: [
            to_f32_16(&target.clip_to_clip_of(view)),
            to_f32_16(&view.clip_to_clip_of(&target)),
            to_f32_16(&target.clip_to_clip_of(before)),
        ],
        to_last: to_f32_16(&view.clip_to_clip_of(before)),
        last: last.map(|(_, ns)| *ns),
        this: c.frame_ns,
        // This engine's cameras look down their negative third axis: depth = b / metres - a.
        lens: [-view.to_clip[2][2] as f32, view.to_clip[3][2] as f32],
        inverted,
        visible: turned || (step && step_shows(by, view, size)),
    };
    let finite = plan.late.iter().flatten().chain(&plan.to_last).chain(&plan.lens).all(|v| v.is_finite());
    finite.then_some(plan)
}

// ----- What it is drawn with -----

struct Pipelines {
    root: ID3D12RootSignature,
    passes: Vec<ID3D12PipelineState>,
}

static MADE: OnceLock<Option<Pipelines>> = OnceLock::new();

/// Makes the passes: called while the title is held before the world shows, also with Frame Warp
/// off, so that turning it on in play makes no pipeline. Nothing is made later; a run without
/// them warps as before.
pub(crate) fn prepare_before_world() {
    if !asked().any() || MADE.get().is_some() {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let began = std::time::Instant::now();
    let made = MADE.get_or_init(|| match Pipelines::new(&host.device) {
        Ok(made) => Some(made),
        Err(error) => {
            tracing::warn!(%error, "frame warp: More Better's passes could not be made; the warp stays as it was");
            None
        }
    });
    tracing::info!(
        made = made.is_some(),
        asked = ?asked(),
        ms = began.elapsed().as_millis() as u64,
        "frame warp: More Better's passes, before the world shows"
    );
}

/// The passes' bytecode, each compiled on a thread of its own.
fn compiled() -> windows::core::Result<Vec<Vec<u8>>> {
    std::thread::scope(|scope| {
        let going: Vec<_> = (0..PASSES)
            .map(|pass| scope.spawn(move || crate::host::compile(SHADER, entry(pass), s!("cs_5_1"))))
            .collect();
        going
            .into_iter()
            .map(|t| t.join().unwrap_or_else(|_| Err(windows::core::Error::empty())))
            .collect()
    })
}

impl Pipelines {
    fn new(device: &ID3D12Device) -> windows::core::Result<Self> {
        let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            OffsetInDescriptorsFromTableStart: at,
            ..Default::default()
        };
        let ranges = [
            range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SRVS as u32, 0),
            range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, (VIEWS - SRVS) as u32, SRVS as u32),
        ];
        let params = [
            crate::host::root_param_constants(0, MATRIX_WORDS),
            crate::host::root_param_constants(1, OPTION_WORDS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let codes = compiled()?;
        // SAFETY: the descriptions and the bytecode live through the calls that read them.
        unsafe {
            let mut blob = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let mut passes = Vec::with_capacity(PASSES);
            for code in &codes {
                passes.push(device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })?);
            }
            Ok(Self { root, passes })
        }
    }
}

/// The sizes and formats of one frame's pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    size: [u32; 2],
    render: [u32; 2],
    /// The picture's own format, and the one it is read and written as.
    color: DXGI_FORMAT,
    view: DXGI_FORMAT,
    depth: DXGI_FORMAT,
}

impl Layout {
    fn new(
        color: &D3D12_RESOURCE_DESC,
        depth: &D3D12_RESOURCE_DESC,
        render: [u32; 2],
        size: [u32; 2],
        output: DXGI_FORMAT,
    ) -> Option<Self> {
        let plain = |d: &D3D12_RESOURCE_DESC| {
            d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && d.DepthOrArraySize == 1
                && d.SampleDesc.Count == 1
                && d.MipLevels == 1
                && !d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        };
        let whole = (color.Width, color.Height) == (u64::from(size[0]), size[1]);
        let inside = u64::from(render[0]) <= depth.Width && render[1] <= depth.Height;
        if !plain(color) || !plain(depth) || !whole || !inside || render.contains(&0) || size.contains(&0) {
            return None;
        }
        // The stored values as they are: a view that decodes sRGB would change them on the way.
        let view = match color.Format {
            DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM => DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_B8G8R8A8_TYPELESS | DXGI_FORMAT_B8G8R8A8_UNORM => DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => DXGI_FORMAT_R10G10B10A2_UNORM,
            DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => DXGI_FORMAT_R16G16B16A16_FLOAT,
            _ => return None,
        };
        let depth = match depth.Format {
            DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
            DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
            DXGI_FORMAT_R24G8_TYPELESS => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
            DXGI_FORMAT_R32G8X24_TYPELESS => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
            _ => return None,
        };
        (view == output).then_some(Self { size, render, color: color.Format, view, depth })
    }

    fn half(self) -> [u32; 2] {
        self.render.map(|n| n.div_ceil(2))
    }
}

fn typed_store(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
    // SAFETY: a query into a live structure of the size it names.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
    };
    asked.is_ok() && support.Support2.contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
}

fn texture(
    device: &ID3D12Device,
    size: [u32; 2],
    format: DXGI_FORMAT,
    written: bool,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: if written { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain texture of ours in a default heap.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.ok()?;
    made.inspect(|t| crate::hostmem::committed(crate::hostmem::Pool::FrameGen, &heap, t))
}

/// What one kind of warp keeps from frame to frame.
struct Set {
    layout: Layout,
    /// This frame's and the last one's: the picture (a turn), or what lies behind nearer things at
    /// half the render size (a step). At rest shader-readable.
    pair: [ID3D12Resource; 2],
    /// A step's nearest depth and its source, by pixel. Always unordered.
    splats: Option<[ID3D12Resource; 2]>,
}

impl Set {
    fn new(device: &ID3D12Device, kind: Kind, layout: Layout) -> Option<Self> {
        let (pair, splats) = match kind {
            Kind::Turn => {
                let made = || texture(device, layout.size, layout.color, false, READ);
                ([made()?, made()?], None)
            }
            Kind::Step => {
                let half = || texture(device, layout.half(), BACKGROUND, true, READ);
                let full = || texture(device, layout.render, SPLATS, true, WRITE);
                ([half()?, half()?], Some([full()?, full()?]))
            }
        };
        Some(Self { layout, pair, splats })
    }
}

/// A texture and the format it is seen as, or nothing.
type Bound<'a> = Option<(&'a ID3D12Resource, DXGI_FORMAT)>;

struct Views {
    heap: ID3D12DescriptorHeap,
    step: usize,
    slots: [Arc<()>; SLOTS],
}

impl Views {
    fn new(device: &ID3D12Device) -> Option<Self> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: a plain heap and a query of the same device.
        unsafe {
            let heap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: (SLOTS * VIEWS) as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
            Some(Self { heap, step, slots: std::array::from_fn(|_| Arc::new(())) })
        }
    }

    fn free(&self) -> Option<usize> {
        self.slots.iter().position(|s| Arc::strong_count(s) == 1)
    }

    /// Writes slot `slot`'s views (`native.hlsl` t0 to t3, u0 to u3; none reads as nothing), and
    /// where the card finds them.
    fn write(
        &self,
        device: &ID3D12Device,
        slot: usize,
        reads: [Bound<'_>; SRVS],
        writes: [Bound<'_>; VIEWS - SRVS],
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let start = slot * VIEWS * self.step;
        // SAFETY: the slot is leased to this recording alone, its place lies inside the heap, and
        // a view of nothing names its format.
        unsafe {
            let base = self.heap.GetCPUDescriptorHandleForHeapStart().ptr + start;
            let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base + i * self.step };
            for (i, bound) in reads.into_iter().enumerate() {
                let none = if i == 2 { DXGI_FORMAT_R32_FLOAT } else { BACKGROUND };
                let (resource, format) = bound.map_or((None, none), |(r, f)| (Some(r), f));
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                    },
                };
                device.CreateShaderResourceView(resource, Some(&desc), at(i));
            }
            for (i, bound) in writes.into_iter().enumerate() {
                let none = if i == 1 || i == 2 { SPLATS } else { BACKGROUND };
                let (resource, format) = bound.map_or((None, none), |(r, f)| (Some(r), f));
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                device.CreateUnorderedAccessView(resource, None, Some(&desc), at(SRVS + i));
            }
            D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.heap.GetGPUDescriptorHandleForHeapStart().ptr + start as u64 }
        }
    }
}

/// Held by the list that recorded a frame until it has run.
#[must_use]
pub(crate) struct Hold {
    _slot: Arc<()>,
    _views: Arc<Views>,
    _set: Arc<Set>,
    _resources: [Option<ID3D12Resource>; 3],
}

/// The warp's own memory between frames.
#[derive(Default)]
pub(super) struct Native {
    views: Option<Arc<Views>>,
    turn: Option<Arc<Set>>,
    step: Option<Arc<Set>>,
    /// What the last recorded frame left: its kind, which of the pair, and when its camera was.
    kept: Option<(Kind, usize, u64)>,
    stores: Option<(DXGI_FORMAT, bool)>,
}

impl Native {
    /// Lets go of the textures (lists that still use them hold them).
    pub(super) fn release(&mut self) {
        self.turn = None;
        self.step = None;
        self.kept = None;
    }

    /// Whether the frame can be recorded here: the passes are made, the pictures are ones they can
    /// read and write, the textures are there and a place for the views is free. The output is
    /// written as `output`.
    pub(super) fn ready(
        &mut self,
        device: &ID3D12Device,
        color: &ID3D12Resource,
        (depth, render): (&ID3D12Resource, [u32; 2]),
        size: [u32; 2],
        output: DXGI_FORMAT,
        plan: &Plan,
    ) -> bool {
        static SAID: Once = Once::new();
        if !MADE.get().is_some_and(Option::is_some) {
            SAID.call_once(|| tracing::warn!("frame warp: More Better's passes were not made before the world: warping as before"));
            return false;
        }
        // SAFETY: plain descriptions of live textures.
        let layout = unsafe { Layout::new(&color.GetDesc(), &depth.GetDesc(), render, size, output) };
        let Some(layout) = layout else {
            SAID.call_once(|| tracing::warn!("frame warp: a picture More Better's passes cannot take: warping as before"));
            return false;
        };
        self.made_ready(device, layout, plan.kind).is_some()
    }

    fn made_ready(&mut self, device: &ID3D12Device, layout: Layout, kind: Kind) -> Option<()> {
        if self.stores.is_none_or(|(format, _)| format != layout.view) {
            self.stores = Some((layout.view, typed_store(device, layout.view)));
        }
        if !self.stores?.1 {
            return None;
        }
        if self.views.is_none() {
            self.views = Views::new(device).map(Arc::new);
        }
        self.views.as_ref()?.free()?;
        let set = match kind {
            Kind::Turn => &mut self.turn,
            Kind::Step => &mut self.step,
        };
        if set.as_ref().is_none_or(|s| s.layout != layout) {
            // The old ones go first: they stand beside the new ones only while their lists run.
            *set = None;
            self.kept = None;
            *set = Some(Arc::new(Set::new(device, kind, layout)?));
            tracing::info!(?layout, ?kind, "frame warp: More Better's textures");
        }
        Some(())
    }

    /// Records the frame: into `output`, where the warp shows, and what the next frame needs of
    /// this one. `color` and `depth` are readable by compute shaders and `output` is writable,
    /// before and after. A turn's picture is kept by [`Self::keep_picture`], behind this.
    pub(super) fn record(
        &mut self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        color: &ID3D12Resource,
        depth: &ID3D12Resource,
        output: Option<&ID3D12Resource>,
        plan: &Plan,
    ) -> Option<Hold> {
        let made = MADE.get()?.as_ref()?;
        let set = match plan.kind {
            Kind::Turn => self.turn.clone(),
            Kind::Step => self.step.clone(),
        }?;
        let views = self.views.clone()?;
        let slot = views.free()?;
        let hold = Hold {
            _slot: views.slots[slot].clone(),
            _views: views.clone(),
            _set: set.clone(),
            _resources: [Some(color.clone()), Some(depth.clone()), output.cloned()],
        };
        // What was kept is of the frame before this one, or it is of no use.
        let last = self.kept.filter(|(kind, _, _)| *kind == plan.kind);
        let history = last.is_some_and(|(_, _, of)| plan.last == Some(of));
        let old = last.map_or(1, |(_, at, _)| at);
        let new = 1 - old;
        let layout = set.layout;
        let step = plan.kind == Kind::Step;
        let splat = |i: usize| set.splats.as_ref().map(|s| (&s[i], SPLATS));
        let table = views.write(
            device,
            slot,
            [
                Some((color, layout.view)),
                (!step).then_some((&set.pair[old], layout.view)),
                Some((depth, layout.depth)),
                step.then_some((&set.pair[old], BACKGROUND)),
            ],
            [
                output.map(|o| (o, layout.view)),
                splat(0),
                splat(1),
                step.then_some((&set.pair[new], BACKGROUND)),
            ],
        );
        let flags = u32::from(plan.inverted) * INVERTED + u32::from(history) * HISTORY;
        let [w, h] = layout.size;
        let [rw, rh] = layout.render;
        let options = [w, h, rw, rh, flags, plan.lens[0].to_bits(), plan.lens[1].to_bits(), 0];
        // SAFETY: an open list, our own root signature, pipelines and views; the textures are held
        // by `hold` until the list has run.
        unsafe {
            list.SetDescriptorHeaps(&[Some(views.heap.clone())]);
            list.SetComputeRootSignature(&made.root);
            list.SetComputeRoot32BitConstants(1, OPTION_WORDS, options.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(2, table);
            let run = |pass: usize, size: [u32; 2]| {
                list.SetPipelineState(&made.passes[pass]);
                list.Dispatch(size[0].div_ceil(16), size[1].div_ceil(16), 1);
            };
            if output.is_some() {
                list.SetComputeRoot32BitConstants(0, MATRIX_WORDS, plan.late.as_ptr().cast(), 0);
                if step {
                    for pass in [CLEAR, SPLAT, SELECT, RESOLVE] {
                        order(list);
                        run(pass, if pass == RESOLVE { layout.size } else { layout.render });
                    }
                } else {
                    run(ROTATE, layout.size);
                }
            }
            if step {
                let of_this = [plan.late[0], plan.late[1], plan.to_last];
                list.SetComputeRoot32BitConstants(0, MATRIX_WORDS, of_this.as_ptr().cast(), 0);
                list.ResourceBarrier(&[transition(&set.pair[new], READ, WRITE)]);
                run(KEEP, layout.half());
                list.ResourceBarrier(&[transition(&set.pair[new], WRITE, READ)]);
                self.kept = Some((Kind::Step, new, plan.this));
            }
        }
        Some(hold)
    }

    /// Keeps the picture of a turned frame for the next one's edges, behind [`Self::record`],
    /// whose [`Hold`] holds both sides. Nothing for a step, whose passes have kept what they need.
    pub(super) fn keep_picture(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        color: &crate::resource::HostTexture,
        plan: &Plan,
    ) {
        if plan.kind != Kind::Turn {
            return;
        }
        let Some(set) = &self.turn else { return };
        let old = self.kept.filter(|(kind, _, _)| *kind == Kind::Turn).map_or(1, |(_, at, _)| at);
        let into = &set.pair[1 - old];
        let (read, unread) = crate::barriers::bracket(color, crate::barriers::ACCESS_COPY_SOURCE);
        crate::barriers::record_textures(list, &read);
        // SAFETY: an open list; one size, format and mip on both sides ([`Layout::new`]).
        unsafe {
            list.ResourceBarrier(&[transition(into, READ, D3D12_RESOURCE_STATE_COPY_DEST)]);
            list.CopyResource(into, &color.texture);
            list.ResourceBarrier(&[transition(into, D3D12_RESOURCE_STATE_COPY_DEST, READ)]);
        }
        crate::barriers::record_textures(list, &unread);
        self.kept = Some((Kind::Turn, 1 - old, plan.this));
    }
}

/// Every unordered write before this is done before what follows reads or writes it.
fn order(list: &ID3D12GraphicsCommandList) {
    // SAFETY: a barrier on an open list that names no resource.
    unsafe {
        list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() }]);
    }
}

// ----- What F1 says -----

static LAST: AtomicU8 = AtomicU8::new(0);

/// The last warped frame was recorded here (`by`), or by NVIDIA's warp (none).
pub(super) fn note_last(by: Option<&Plan>) {
    LAST.store(by.map_or(0, |p| if p.kind == Kind::Step { 2 } else { 1 }), Ordering::Relaxed);
}

/// The status line, with the warp's name put right where the one here did it.
pub(super) fn name_in(status: String) -> String {
    named(status, LAST.load(Ordering::Relaxed))
}

fn named(status: String, by: u8) -> String {
    match by {
        1 => status.replace("NVIDIA Reflex 2 (NGX)", "More Better's turn"),
        2 => status.replace("NVIDIA Reflex 2 (NGX)", "More Better's depth"),
        _ => status,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_view;
    use super::*;

    const MS: u64 = 1_000_000;

    fn on_foot() -> ConsumedInput {
        ConsumedInput { first: true, frame_ns: 100 * MS, ..Default::default() }
    }

    fn planned(asked: Asked, path: WarpPath, ngx: bool, c: ConsumedInput, step: f64, turn: f64) -> Option<Plan> {
        let last = test_view([10.0, 20.0, 1.8], 0.0, 0.0);
        let view = test_view([10.0 + step, 20.0, 1.8], 0.0, 0.0);
        plan(asked, path, ngx, &view, c, [turn, 0.0], turn != 0.0, Some(&(last, 80 * MS)), 110 * MS, [2560, 1440], true)
    }

    #[test]
    fn both_are_on_unless_turned_off() {
        let on = Asked { step: true, backend: Backend::Either };
        assert_eq!(Asked::parse(None, None), on);
        assert_eq!(Asked::parse(Some("0"), Some("0")), Asked { step: false, backend: Backend::Ngx });
        assert_eq!(Asked::parse(Some("1"), Some(" Native ")), Asked { step: true, backend: Backend::Native });
        assert!(on.any() && !Asked::parse(Some("off"), Some("ngx")).any());
        // NVIDIA's warp turns the picture where it can.
        assert!(!on.turns(true) && on.turns(false));
        assert!(Asked::parse(None, Some("native")).turns(true));
        assert!(!Asked::parse(None, Some("ngx")).turns(false));
    }

    #[test]
    fn a_frame_under_frame_generation_is_never_warped_here() {
        for path in [WarpPath::FrameGeneration, WarpPath::RotationField] {
            for backend in [Backend::Either, Backend::Native, Backend::Ngx] {
                for ngx in [false, true] {
                    assert!(planned(Asked { step: true, backend }, path, ngx, on_foot(), 0.05, 0.01).is_none());
                }
            }
        }
    }

    #[test]
    fn the_step_is_for_first_person_on_foot_and_the_turn_for_a_missing_file() {
        let on = Asked { step: true, backend: Backend::Either };
        let kind = |ngx, c| planned(on, WarpPath::Direct, ngx, c, 0.05, 0.01).map(|p| p.kind);
        assert_eq!(kind(true, on_foot()), Some(Kind::Step));
        assert_eq!(kind(false, on_foot()), Some(Kind::Step));
        for c in [ConsumedInput { first: false, ..on_foot() }, ConsumedInput { vehicle: true, ..on_foot() }] {
            assert_eq!(kind(true, c), None);
            assert_eq!(kind(false, c), Some(Kind::Turn));
        }
    }

    #[test]
    fn a_still_camera_shows_nothing_and_a_walking_one_does() {
        let on = Asked { step: true, backend: Backend::Either };
        let still = planned(on, WarpPath::Direct, true, on_foot(), 0.0, 0.0).unwrap();
        assert!(!still.visible && still.last == Some(80 * MS));
        assert!(planned(on, WarpPath::Direct, true, on_foot(), 0.05, 0.0).unwrap().visible);
        // A jump is no movement: nothing is carried on, and nothing kept is used.
        let jump = planned(on, WarpPath::Direct, true, on_foot(), 3.0, 0.0).unwrap();
        assert!(!jump.visible && jump.last.is_none());
    }

    #[test]
    fn a_step_is_carried_two_frames_and_fifteen_centimetres_at_most() {
        assert_eq!(carried([0.02, 0.0, 0.0], 0.5), [0.01, 0.0, 0.0]);
        assert!((carried([0.02, 0.0, 0.0], 9.0)[0] - 0.04).abs() < 1e-12);
        assert!((carried([0.0, 2.0, 0.0], 1.0)[1] - 0.15).abs() < 1e-12);
        assert_eq!(carried([f64::NAN, 0.0, 0.0], 1.0), [0.0; 3]);
    }

    #[test]
    fn a_step_to_the_right_moves_near_things_further_left_than_far_ones() {
        let on = Asked { step: true, backend: Backend::Either };
        let p = planned(on, WarpPath::Direct, true, on_foot(), 0.05, 0.0).unwrap();
        // The middle of the picture, `metres` away, in the late camera's.
        let shift = |metres: f32| {
            let z = p.lens[1] / metres + p.lens[0];
            let m = &p.late[1];
            (z * m[8] + m[12]) / (z * m[11] + m[15])
        };
        assert!(shift(1.0) < 10.0 * shift(100.0) && shift(100.0) < 0.0, "{} {}", shift(1.0), shift(100.0));
    }

    #[test]
    fn the_status_line_names_who_warped() {
        let line = || "NVIDIA Reflex 2 (NGX) | 120 us GPU".to_owned();
        assert_eq!(named(line(), 0), line());
        assert_eq!(named(line(), 1), "More Better's turn | 120 us GPU");
        assert_eq!(named(line(), 2), "More Better's depth | 120 us GPU");
    }
}