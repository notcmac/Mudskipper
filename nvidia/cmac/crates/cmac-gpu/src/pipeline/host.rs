//! Host pipelines for title pipelines (decision 0007, step 3): the
//! title's graphics state with the translated shaders, under a root
//! signature of our own that the translated shaders' bindings define
//! (`cmac_shader::emit`): per stage one block of root constants for the
//! user data, root views for the title's root views, static samplers for
//! the immediate samplers, and directly indexed heaps.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::sync::{Arc, LazyLock, OnceLock, RwLock};

use cmac_shader::emit::{ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::{Shader, Translated};
use crate::host::host;

pub(crate) use super::make::{QuadVariant, quad_variant};

// 2026-12-15. Keep live creation reuse local to each creation thread.
pub(super) mod states;
// 2026-12-15: specialize only the known position-only tile lighting pipelines.
pub(crate) mod tiles;
// 2026-12-16. Link only the NVIDIA mesh trial's oversized outputs.
mod linked;

// 2026-12-17. Share the real read-only catalog parser with the GI replay.
// The test must feed the translator the same containers as first play.
#[cfg(test)]
pub(crate) use super::created::ListedShaders as RecordedShaders;

#[cfg(test)]
#[path = "host/tests.rs"]
mod tests;

/// A stream's graphics state, owned (the title's stream lives only for the
/// creation call). Subobjects the stream leaves out keep D3D12's defaults.
pub(crate) struct GraphicsState {
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    /// Its depth bias in the host format's steps ([`GraphicsState::scale_bias`]).
    rasterizer: D3D12_RASTERIZER_DESC,
    /// The depth bias as the title gave it, and whether its depth is the
    /// console's 16-bit with stencil.
    title_bias: i32,
    d16: bool,
    depth: D3D12_DEPTH_STENCIL_DESC,
    depth_bounds: bool,
    /// Input elements, their names pointing into `names`.
    inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    names: Vec<CString>,
    strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    pub(crate) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(crate) targets: D3D12_RT_FORMAT_ARRAY,
    depth_format: DXGI_FORMAT,
    samples: DXGI_SAMPLE_DESC,
}

// SAFETY: `inputs`'s `SemanticName` pointers reference the `CString` heap buffers owned by
// `names`; after construction the state is only read.
unsafe impl Send for GraphicsState {}
// SAFETY: as above.
unsafe impl Sync for GraphicsState {}

impl Default for GraphicsState {
    fn default() -> Self {
        let target = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let keep = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        GraphicsState {
            blend: D3D12_BLEND_DESC {
                RenderTarget: [target; 8],
                ..Default::default()
            },
            sample_mask: u32::MAX,
            rasterizer: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_BACK,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            title_bias: 0,
            d16: false,
            depth: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                StencilReadMask: 0xff,
                StencilWriteMask: 0xff,
                FrontFace: keep,
                BackFace: keep,
                ..Default::default()
            },
            depth_bounds: false,
            inputs: Vec::new(),
            names: Vec::new(),
            strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_UNDEFINED,
            targets: D3D12_RT_FORMAT_ARRAY::default(),
            depth_format: DXGI_FORMAT_UNKNOWN,
            samples: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
        }
    }
}

/// Integer render target formats: D3D12 cannot blend into them.
fn integer_format(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R32G32B32A32_UINT
            | DXGI_FORMAT_R32G32B32A32_SINT
            | DXGI_FORMAT_R32G32B32_UINT
            | DXGI_FORMAT_R32G32B32_SINT
            | DXGI_FORMAT_R16G16B16A16_UINT
            | DXGI_FORMAT_R16G16B16A16_SINT
            | DXGI_FORMAT_R32G32_UINT
            | DXGI_FORMAT_R32G32_SINT
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R8G8B8A8_UINT
            | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R16G16_UINT
            | DXGI_FORMAT_R16G16_SINT
            | DXGI_FORMAT_R32_UINT
            | DXGI_FORMAT_R32_SINT
            | DXGI_FORMAT_R8G8_UINT
            | DXGI_FORMAT_R8G8_SINT
            | DXGI_FORMAT_R16_UINT
            | DXGI_FORMAT_R16_SINT
            | DXGI_FORMAT_R8_UINT
            | DXGI_FORMAT_R8_SINT
    )
}

/// The title's blend state as the host takes it: blending off on integer
/// render targets. The console ignores blending there, and titles leave it
/// on (the world sets it on an `R8_UINT` target), but D3D12 does not allow
/// it: vkd3d-proton refuses such a pipeline with `E_INVALIDARG` ("using
/// integer format is not supported"), and its draws are lost. With one
/// description for every target, each target gets its own copy so the
/// others keep theirs.
fn host_blend(blend: &D3D12_BLEND_DESC, targets: &D3D12_RT_FORMAT_ARRAY) -> D3D12_BLEND_DESC {
    let count = (targets.NumRenderTargets as usize).min(8);
    let per_target = blend.IndependentBlendEnable.as_bool();
    let blends = |i: usize| {
        blend.RenderTarget[if per_target { i } else { 0 }]
            .BlendEnable
            .as_bool()
    };
    if !(0..count).any(|i| integer_format(targets.RTFormats[i]) && blends(i)) {
        return *blend;
    }
    let mut host = *blend;
    if !per_target {
        host.IndependentBlendEnable = true.into();
        host.RenderTarget = [blend.RenderTarget[0]; 8];
    }
    for i in 0..count {
        if integer_format(targets.RTFormats[i]) {
            host.RenderTarget[i].BlendEnable = false.into();
        }
    }
    host
}

/// The title's 16-bit depth with stencil, hosted as D24_UNORM_S8_UINT
/// (`crate::resource::pc_format`).
const D16_S8: u32 = 118;

/// A step of the title's bias is 256 of the host's where its 16-bit depth is
/// hosted in 24 bits.
fn d16_bias(bias: i32) -> i32 {
    bias.saturating_mul(256)
}

/// `CMAC_D16_BIAS=0`: the bias as the title gave it, as until 2026-12-21:
/// 256 times too small, so lights' shadow maps shadowed their own surfaces
/// in moving rings and ripples.
fn d16_bias_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !matches!(std::env::var("CMAC_D16_BIAS").ok().as_deref().map(str::trim), Some("0" | "off")))
}

impl GraphicsState {
    /// The bias in the host format's steps: the rasterizer or the depth format
    /// may come first in the stream. From larp-more-better v0.8.1 (GPL-3.0-or-later,
    /// there from Beer), 2026-12-21.
    fn scale_bias(&mut self) {
        self.rasterizer.DepthBias = if self.d16 && d16_bias_on() { d16_bias(self.title_bias) } else { self.title_bias };
    }

    /// Says once for each kind of depth bias the title's pipelines carry: the depth format it is
    /// counted in here, whether the title's is the 16-bit one hosted in 24 bits, and its numbers.
    /// Lamps' shadow maps with too small a bias shade their own surfaces in ripples (2026-12-26:
    /// still seen before cars' headlights at night).
    pub(crate) fn note_bias(&self) {
        static SEEN: std::sync::Mutex<Vec<(i32, bool, i32, u32, u32)>> = std::sync::Mutex::new(Vec::new());
        let r = &self.rasterizer;
        if self.title_bias == 0 && r.SlopeScaledDepthBias == 0.0 {
            return;
        }
        let kind = (self.depth_format.0, self.d16, self.title_bias, r.SlopeScaledDepthBias.to_bits(), r.DepthBiasClamp.to_bits());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.len() < 64 && !seen.contains(&kind) {
            seen.push(kind);
            tracing::info!(
                format = self.depth_format.0,
                hosted_16_bit = self.d16,
                title = self.title_bias,
                host = r.DepthBias,
                slope = r.SlopeScaledDepthBias,
                clamp = r.DepthBiasClamp,
                "depth bias of the title's pipelines, one line a kind"
            );
        }
    }

    /// Whether a draw can set the quad sample mask with this pipeline (the
    /// title's dithered fade-in, `super::quad_pipeline`): depth-tested,
    /// depth format 20, triangles, one sample. Every quad mask variant seen
    /// in a catalog was of such a pipeline, but most pipelines of that kind
    /// never get one asked for.
    pub(crate) fn takes_quad_mask(&self) -> bool {
        self.depth.DepthEnable.as_bool() && self.depth_format.0 == 20 && self.topology.0 == 3 && self.samples.Count == 1
    }

    /// Whether this pipeline draws depth-tested colour geometry: depth test
    /// on, a depth target, and at least one colour target. A draw with one
    /// not made yet can go without it for a frame or two while a worker
    /// makes it (`super::make::ready`). Depth-only passes (shadow maps, the
    /// static shadow cache's cascades), fullscreen lighting, post and UI do
    /// not count. From vodka v0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
    /// `larp-gpu` `pipeline/host.rs`, `GraphicsState::is_depth_tested_geometry`),
    /// ported 2026-12-19.
    pub(crate) fn is_depth_tested_geometry(&self) -> bool {
        self.depth.DepthEnable.as_bool() && self.depth_format != DXGI_FORMAT_UNKNOWN && self.targets.NumRenderTargets > 0
    }

    /// Takes in one subobject of a stream: its type, then its data at +4
    /// (+8 for those holding pointers). Whether it took anything from it.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`.
    pub(crate) unsafe fn read(&mut self, kind: u32, at: *const u8) -> bool {
        // SAFETY: the caller passes a whole subobject.
        unsafe {
            let data = at.add(4);
            match kind {
                8 => self.blend = data.cast::<D3D12_BLEND_DESC>().read_unaligned(),
                9 => self.sample_mask = data.cast::<u32>().read_unaligned(),
                10 => {
                    self.rasterizer = data.cast::<D3D12_RASTERIZER_DESC>().read_unaligned();
                    self.title_bias = self.rasterizer.DepthBias;
                    self.scale_bias();
                }
                11 => {
                    self.depth = data.cast::<D3D12_DEPTH_STENCIL_DESC>().read_unaligned();
                    self.depth_bounds = false;
                }
                21 => {
                    let d = data.cast::<D3D12_DEPTH_STENCIL_DESC1>().read_unaligned();
                    self.depth_bounds = d.DepthBoundsTestEnable.as_bool();
                    self.depth = D3D12_DEPTH_STENCIL_DESC {
                        DepthEnable: d.DepthEnable,
                        DepthWriteMask: d.DepthWriteMask,
                        DepthFunc: d.DepthFunc,
                        StencilEnable: d.StencilEnable,
                        StencilReadMask: d.StencilReadMask,
                        StencilWriteMask: d.StencilWriteMask,
                        FrontFace: d.FrontFace,
                        BackFace: d.BackFace,
                    };
                }
                12 => {
                    let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                    if layout.pInputElementDescs.is_null() {
                        return false;
                    }
                    let elements = std::slice::from_raw_parts(
                        layout.pInputElementDescs,
                        layout.NumElements as usize,
                    );
                    self.names = elements
                        .iter()
                        .map(|e| CStr::from_ptr(e.SemanticName.0.cast()).to_owned())
                        .collect();
                    self.inputs = elements
                        .iter()
                        .zip(&self.names)
                        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
                            SemanticName: PCSTR(name.as_ptr().cast()),
                            Format: DXGI_FORMAT(
                                crate::resource::pc_format(e.Format.0 as u32) as i32
                            ),
                            ..*e
                        })
                        .collect();
                }
                13 => {
                    self.strip_cut =
                        D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(data.cast::<i32>().read_unaligned())
                }
                14 => {
                    self.topology =
                        D3D12_PRIMITIVE_TOPOLOGY_TYPE(data.cast::<i32>().read_unaligned())
                }
                15 => {
                    self.targets = data.cast::<D3D12_RT_FORMAT_ARRAY>().read_unaligned();
                    for f in &mut self.targets.RTFormats {
                        f.0 = crate::resource::target_format(crate::resource::pc_format(
                            f.0 as u32,
                        )) as i32;
                    }
                }
                16 => {
                    let f = data.cast::<u32>().read_unaligned();
                    self.depth_format = DXGI_FORMAT(crate::resource::pc_format(f) as i32);
                    self.d16 = f == D16_S8;
                    self.scale_bias();
                }
                17 => self.samples = data.cast::<DXGI_SAMPLE_DESC>().read_unaligned(),
                _ => return false,
            }
        }
        true
    }

    /// Installs input layout elements directly from owned semantic names and
    /// `[semantic_index, format, input_slot, aligned_byte_offset, input_slot_class, instance_data_step_rate]`
    /// records (matching `read(12, ...)` without an intermediate copy).
    pub(crate) fn set_input_layout(
        &mut self,
        names: Vec<CString>,
        fields: impl IntoIterator<Item = [u32; 6]>,
    ) {
        self.names = names;
        self.inputs = self
            .names
            .iter()
            .zip(fields)
            .map(|(name, f)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: f[0],
                Format: DXGI_FORMAT(crate::resource::pc_format(f[1]) as i32),
                InputSlot: f[2],
                AlignedByteOffset: f[3],
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(f[4] as i32),
                InstanceDataStepRate: f[5],
            })
            .collect();
    }

    /// Everything the state holds, as text: part of a pipeline's name in
    /// its blob on disk and of the key a title pipeline has across runs.
    pub(crate) fn describe(&self) -> String {
        // 2026-12-15. The same eight-target blend descriptor appears in
        // many distinct catalog states. Only its exact Debug text is shared.
        if crate::rev5::warmup() {
            self.describe_with(&states::Blend(&self.blend))
        } else {
            self.describe_with(&self.blend)
        }
    }

    /// 2026-12-15. One formatting rule for original and reused blend text.
    fn describe_with(&self, blend: &impl std::fmt::Debug) -> String {
        let inputs: Vec<String> = self
            .inputs
            .iter()
            .zip(&self.names)
            .map(|(e, name)| {
                format!(
                    "{name:?} {} {} {} {} {} {}",
                    e.SemanticIndex, e.Format.0, e.InputSlot, e.AlignedByteOffset, e.InputSlotClass.0, e.InstanceDataStepRate
                )
            })
            .collect();
        let bounds = if self.depth_bounds {
            " depth-bounds"
        } else {
            ""
        };
        format!(
            "{:?} {} {:?} {:?}{bounds} {inputs:?} {} {} {:?} {} {:?}",
            blend,
            self.sample_mask,
            self.rasterizer,
            self.depth,
            self.strip_cut.0,
            self.topology.0,
            self.targets,
            self.depth_format.0,
            self.samples
        )
    }

    /// The targets it draws to, as text: their formats and the depth
    /// format (`make::listed`'s wider choice of quad mask variants; taken
    /// from the darner_cmac_merge tree's same function).
    pub(crate) fn target_set(&self) -> String {
        format!("{:?} {}", self.targets, self.depth_format.0)
    }

    fn depth1(&self) -> D3D12_DEPTH_STENCIL_DESC1 {
        let d = &self.depth;
        D3D12_DEPTH_STENCIL_DESC1 {
            DepthEnable: d.DepthEnable,
            DepthWriteMask: d.DepthWriteMask,
            DepthFunc: d.DepthFunc,
            StencilEnable: d.StencilEnable,
            StencilReadMask: d.StencilReadMask,
            StencilWriteMask: d.StencilWriteMask,
            FrontFace: d.FrontFace,
            BackFace: d.BackFace,
            DepthBoundsTestEnable: self.depth_bounds.into(),
        }
    }

    /// The vertex buffer slots the input layout reads.
    fn slots(&self) -> u32 {
        self.inputs
            .iter()
            .fold(0, |m, e| m | 1 << e.InputSlot.min(31))
    }

    /// The input elements with their byte offsets worked out.
    fn elements(&self) -> Vec<Input> {
        let mut next = [0u32; 32];
        self.inputs
            .iter()
            .map(|e| {
                let slot = e.InputSlot.min(31) as usize;
                let format = e.Format.0 as u32;
                let offset = if e.AlignedByteOffset == D3D12_APPEND_ALIGNED_ELEMENT {
                    next[slot]
                } else {
                    e.AlignedByteOffset
                };
                let bytes = crate::resource::element(format).map_or(0, |(b, _)| b as u32);
                // Saturating: a catalog record can name an offset near
                // u32::MAX, which wrapped (or panicked in debug) here.
                next[slot] = offset.saturating_add(bytes);
                Input {
                    slot: slot as u32,
                    offset,
                    format,
                    per_instance: e.InputSlotClass == D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                }
            })
            .collect()
    }
}

/// One input element: vertex buffer slot, byte offset, format.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input {
    pub(crate) slot: u32,
    pub(crate) offset: u32,
    pub(crate) format: u32,
    pub(crate) per_instance: bool,
}

/// Keep per-vertex inputs contiguous by slot so rectangle draws can borrow
/// each slot's inputs without rebuilding a filtered heap vector. D3D12 limits
/// input layouts to 32 elements, so compact byte ranges are sufficient.
fn input_layout(mut inputs: Vec<Input>) -> (Arc<[Input]>, [(u8, u8); 32]) {
    inputs.retain(|input| !input.per_instance);
    inputs.sort_by_key(|input| input.slot);

    let mut ranges = [(0, 0); 32];
    let mut cursor = 0;
    for (slot, range) in ranges.iter_mut().enumerate() {
        let start = cursor;
        while cursor < inputs.len() && inputs[cursor].slot == slot as u32 {
            cursor += 1;
        }
        *range = (start as u8, cursor as u8);
    }

    (inputs.into(), ranges)
}

/// The console's own primitive topology types.
const RECTANGLES: i32 = 19;
const QUADS: i32 = 32;

/// One stage of a host pipeline and where its bindings go.
pub(crate) struct Stage {
    pub(crate) shader: Arc<Shader>,
    /// 2026-12-15: only a PSO built with the GI slot variant may repurpose
    /// its unused constants. Never attach the mode to a cached translation.
    pub(crate) gi: Option<crate::shader_replace::Gi>,
    /// 2026-12-22. The stage runs its replacement's native form (`crate::rt::native`): the root
    /// parameter of the table with the NVIDIA extension's slot. It reads no copy of the positions.
    pub(crate) native: Option<u32>,
    /// The root parameter of its user data, and its size in dwords.
    pub(crate) user_data: Option<(u32, u32)>,
    /// Root parameters of its root views: (title root parameter, ours).
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    pub(crate) root_srvs: Vec<(u8, u32)>,
    /// Root UAVs: one-view tables.
    pub(crate) root_uavs: Vec<(u8, u32)>,
    /// The program walks structures by the sites table
    /// (`cmac_shader::emit::sites::listed`) and binds no host structure
    /// view: what `crate::rt::walks_bound` is told of at each bind.
    pub(crate) walks_listed: bool,
    /// Its replacement picks structures from the view heap
    /// (`crate::shader_replace::heap_structures`): each bind keeps what the
    /// heap's structure slots show (`crate::rt::heap_structures`).
    pub(crate) heap_structures: bool,
    /// The stage runs its program's quad mask variant (`Shader::quad_translated`).
    pub(crate) quad: bool,
    /// The stage runs its program's translation without its replacement
    /// (`Shader::unreplaced_translated`): the host refused the pipeline with
    /// the replacement ([`replace_fallback`]). From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) 490597c, ported 2026-12-10.
    pub(crate) fallback: bool,
    /// The stage runs its program's stock form (`Shader::stock_translated`; `fallback` is set
    /// too): the program fell back from the translator overhaul (the next plan's scale-7).
    pub(crate) stock: bool,
    /// What a bind reads of the stage's program ([`Plan`]).
    pub(crate) plan: Plan,
    /// 2026-12-17. Its promoted constant views (`CMAC_PROMOTE_BINDINGS`,
    /// `cmac_shader::emit::Promoted::cbvs`): the title's table root
    /// parameter, the entry in that table, and our root parameter, a root
    /// constant buffer view the bind points at the bytes of the table's
    /// view (`crate::draw`'s `promoted`). Empty unless the switch is set.
    /// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2, after
    /// @frizzynero's Whiskey v0.1.1.
    /// 2026-12-18. Last, the view's number among the stage's rows
    /// (`cmac_shader::emit::USER_PROMOTED_ROWS`: four bits at `4 * (n % 8)`
    /// of rows word `n / 8`) where the stage's code adds them
    /// (`CMAC_PROMOTE_CBV_ROWS`), else `0xFF`: only such a view may be bound
    /// below its bytes. In the order of their tables and entries, so the
    /// bind reads a table's records together.
    /// 2026-12-22. And the end of the bytes the stage's code reads of the
    /// view at offsets fixed in it (`constant_reads`; 0: none, or
    /// `CMAC_PROMOTED_CBV_BOUNDS=0`): a draw whose view is shorter binds a
    /// copy with zeros after its bytes (`crate::draw`'s `promoted`,
    /// `padded_cbv`; from tequila, recompdev/tequila, GPL-3.0, 24d09388c).
    pub(crate) promoted_cbvs: Vec<(u8, u32, u32, u8, u32)>,
    /// 2026-12-18. Its views bound as root descriptor tables of one view
    /// each (`cmac_shader::emit::Promoted::table_srvs` and `table_uavs`,
    /// registers in `PROMOTED_TABLE_SPACE`): the title's table root
    /// parameter, the entry in that table, our root parameter, and for a
    /// raw buffer view its place in the stage's shifts dword
    /// (`USER_PROMOTED_SHIFTS`; 0xFF for the others). The bind points each
    /// table at the slot the stage's list has for the entry
    /// (`crate::draw`'s `promoted`). From vodka (skuza-oss/vodka,
    /// GPL-3.0-or-later) 0.7.2, its tier-3 table views.
    pub(crate) promoted_tables: Vec<(u8, u32, u32, u8)>,
    /// 2026-12-18. Its views that share one root descriptor table
    /// (`CMAC_PROMOTE_BUNDLE`, [`PromotedBundle`]); none unless the switch
    /// is set and the stage reads more views than it has DWORDs for.
    pub(crate) promoted_bundle: Option<PromotedBundle>,
    /// 2026-12-18. Its unordered-access views that share one root descriptor
    /// table, where vodka 0.7.7's translator made the stage and gave it two
    /// or more (`CMAC_SHADER_TRANSLATOR=vodka077`, [`vodka_params`]): bound as the
    /// bundle above is. None for every stage of this tree's translator.
    pub(crate) promoted_uav_bundle: Option<PromotedBundle>,
    /// 2026-12-18. Its sampler tables bound as root descriptor tables
    /// (`crate::vodka077::More::samplers`, vodka's `LARP_PROMOTE_SAMPLERS`):
    /// the title's table root parameter, the first entry there, the count,
    /// and our root parameter, which the bind points at the title's table in
    /// the host's sampler heap from that entry on. Empty for every stage of
    /// this tree's translator.
    pub(crate) promoted_samplers: Vec<(u8, u32, u8, u32)>,
    /// 2026-12-22. Its tables whose lists it reads as root constant buffer
    /// views (`crate::lmb081::More::flat`): the title's table root parameter
    /// and our root parameter, which the bind points at the stage's list of
    /// that table (`crate::draw`'s `promoted`). Empty for every stage LMB
    /// v0.8.1's translator did not make (`CMAC_SHADER_TRANSLATOR=lmb081`).
    pub(crate) flat_tables: Vec<(u8, u32)>,
    /// 2026-12-18. Its buffer views of tables bound as raw root views
    /// (`CMAC_PROMOTE_ROOT_SRVS`, `cmac_shader::emit::Promoted::srvs`): the
    /// title's table root parameter, the entry in that table, our root
    /// parameter (a root shader resource view), the end in bytes of the
    /// code's reads of the view, and the view's place in the stage's shifts
    /// dword (`USER_PROMOTED_SHIFTS`). The bind points each at the bytes its
    /// table's entry names in their host copy (`crate::draw`'s `promoted`);
    /// the stage's lists have no entry for them. Empty unless the switch is
    /// set. From vodka (skuza-oss/vodka, GPL-3.0-or-later) as at v0.7.7, its
    /// promoted root shader resource views, after @frizzynero's Whiskey
    /// v0.1.1.
    pub(crate) promoted_srvs: Vec<(u8, u32, u32, u32, u8)>,
    /// 2026-12-18. The stage runs the promoted form of its program's
    /// replacement (`crate::shader_replace::PromotedForm`,
    /// `CMAC_PROMOTE_REPLACED`), whose bindings the two fields above then
    /// are; and the user-data dword that form reads its raw views' shifts
    /// from, which no entry of the translation's user data names.
    pub(crate) promoted_form: Option<&'static crate::shader_replace::PromotedForm>,
    pub(crate) promoted_shifts: Option<u32>,
    /// 2026-12-17. The stage runs its program's unpromoted form ([`Lean`]):
    /// the pipeline's root signature had no room for the promoted one.
    pub(crate) lean: Option<Arc<Lean>>,
    /// 2026-12-18, `CMAC_STATIC_RANGES` ([`static_ranges`]): the stage's root parameters,
    /// a bit each, whose data the root signature calls static while set at execute. A bind
    /// sends those again once the list may have written buffer memory since it sent them
    /// (`crate::draw`'s `Sent::written`). None with the switch off.
    pub(crate) static_params: u64,
    /// 2026-12-22, `CMAC_INLINE_COMPUTE_V2` (`super::inline_v2`): the words an inline form's bind writes, or a stock
    /// program's inline sibling.
    pub(crate) inline: super::inline_v2::StageInline,
}

/// 2026-12-17. The unpromoted form of a program in a run that promotes
/// bindings (`crate::shader_cache::host_shader_unpromoted`), for the stages
/// of a pipeline whose root parameters pass the root signature's 64 DWORDs
/// with promoted ones: a stage is held to its share of them when it is
/// translated (`cmac_shader::emit::stage_root_cap`), but its partner may
/// have been past its own share before anything was promoted. Made at the
/// first such pipeline and kept for the run, with its host code (nothing
/// lets it go). From vodka (skuza-oss/vodka, GPL-3.0-or-later) 0.7.2 and
/// 0.7.3, its "lean" stages.
pub(crate) struct Lean {
    pub(crate) translated: Translated,
    dxil: Arc<[u8]>,
}

/// [`Lean`] of `shader` (its quad mask variant's with `quad`), made once.
/// None if it does not translate so, which is said. With `stock` (the stage's form is
/// `Form::Stock`, the next plan's scale-7 review fix, 2026-12-27) a form of its own, made after
/// the program fell back from the translator overhaul: a lean form made while it was armed is the
/// overhaul's and never stands in for the stock one.
fn lean_of(shader: &Arc<Shader>, quad: bool, stock: bool) -> Option<Arc<Lean>> {
    type Made = std::collections::HashMap<(String, &'static str, bool, bool), Option<Arc<Lean>>>;
    static MADE: OnceLock<std::sync::Mutex<Made>> = OnceLock::new();
    let made = MADE.get_or_init(Default::default);
    let key = (shader.hash.clone(), shader.stage, quad, stock);
    if let Some(lean) = made.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return lean.clone();
    }
    // (Outside the lock: a translation takes a while, and two threads that
    // make the same one make the same thing.)
    let lean = (|| {
        let container = shader.load_container_vec()?;
        let done = super::catch_translation(shader.stage, &shader.hash, quad, || {
            use cmac_shader::{Container, FourCC};
            crate::descriptor::host::probe_view_limit();
            let c = Container::parse(&container).map_err(|e| e.to_string())?;
            let programs = match c.part(FourCC::DXIL) {
                Some(part) => cmac_shader::native_programs(part.data).map_err(|e| e.to_string())?,
                None => Vec::new(),
            };
            let mut host = crate::lmb081::host_shader_unpromoted(&container, quad)?;
            // (2026-12-18: what vodka 0.7.7's translator says beyond the record goes by
            // the host code, which leaves the record here.)
            let more = crate::vodka077::more_of(&host.dxil);
            let dxil: Arc<[u8]> = Arc::from(std::mem::take(&mut host.dxil));
            let mut translated = super::native_half(host, programs);
            translated.vodka = more;
            Ok(Lean { translated, dxil })
        });
        match done {
            Ok(lean) => {
                crate::halves::translated(&shader.hash, shader.stage, &lean.translated.host);
                // (2026-12-25, `CMAC_SHADER_SAVE`, the cut plan's G-P7-I2: the unpromoted form's code,
                // which its pipelines past the root signature's size really run.)
                if let Some(dir) = super::shader_save::dir() {
                    let stem = super::shader_save::stem(&shader.hash, shader.stage);
                    let kind = match (quad, stock) {
                        (true, _) => "lean-quad",
                        // (2026-12-27, scale-7: the stock lean form after an overhaul fallback.)
                        (false, true) => "lean-stock",
                        (false, false) => "lean",
                    };
                    super::shader_save::write(dir, &format!("{stem}.{kind}.dxil"), &lean.dxil);
                }
                tracing::debug!(
                    stage = shader.stage,
                    hash = %shader.hash,
                    quad,
                    "promoted bindings: this program's unpromoted form is used where a pipeline has no room for more"
                );
                Some(Arc::new(lean))
            }
            Err(error) => {
                tracing::warn!(
                    stage = shader.stage,
                    hash = %shader.hash,
                    quad,
                    %error,
                    "promoted bindings: the unpromoted form does not translate, its pipeline over the root signature's size is refused"
                );
                None
            }
        }
    })();
    made.lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_insert(lean).clone()
}

/// Whether a pipeline whose root parameters cost `dwords` is made again
/// from its stages' unpromoted forms: past the root signature's size, not
/// already made so, and with something promoted to give up.
fn goes_lean(dwords: u32, lean: bool, promoted: impl IntoIterator<Item = bool>) -> bool {
    !lean && dwords > cmac_shader::emit::ROOT_SIGNATURE_DWORDS && promoted.into_iter().any(|p| p)
}

#[cfg(test)]
#[test]
fn a_pipeline_past_the_root_signature_goes_lean_once_and_only_with_promotions() {
    assert!(goes_lean(65, false, [false, true]));
    assert!(!goes_lean(64, false, [true, true]), "it fits");
    assert!(!goes_lean(70, true, [true]), "never a second time");
    assert!(!goes_lean(70, false, [false, false]), "nothing promoted: as it was before");
    assert!(!goes_lean(70, false, []));
}

/// What a bind of a stage reads of its program alone, laid out once when
/// the host pipeline is made (`crate::draw`'s `bind` and `table_lists`).
pub(crate) struct Plan {
    /// It reads its view tables through lists (`t<SLOT_TABLES>`).
    pub(crate) lists: bool,
    /// It reads title memory by address (`t<SLOT_MEMORY>`); it traces a
    /// host structure (a structure view's root SRV).
    pub(crate) memory: bool,
    pub(crate) structures: bool,
    /// The root SRV slots whose raw view's early bytes the shader adds
    /// (`USER_VIEW_BIAS`), one bit per slot.
    pub(crate) biased: [u64; 4],
    /// The user-data entry that holds structure view k's title address:
    /// (root parameter, dword).
    pub(crate) structure_user: [Option<(u8, u32)>; cmac_shader::emit::sites::RTAS_VIEWS as usize],
    /// The used-resource entries read through tables.
    pub(crate) table_used: Vec<cmac_shader::UsedResource>,
    /// The tables whose user-data dword the stage reads or whose entries it
    /// names, by root parameter in order.
    pub(crate) tables: Vec<TablePlan>,
}

/// One table of a [`Plan`].
pub(crate) struct TablePlan {
    pub(crate) slot: u8,
    /// Its used-resource entries.
    pub(crate) used: Vec<cmac_shader::UsedResource>,
    /// The kind the stage names entry k as (its first used-resource entry
    /// there), for k up to the highest entry it names.
    pub(crate) named: Vec<Option<cmac_shader::ResourceType>>,
    /// The entries it names, a bit each (entry k: bit k % 64 of word
    /// k / 64): what a bind tests a list's owed entries against.
    pub(crate) named_bits: Vec<u64>,
    /// The views it picks by a root constant (`root_indexed_views`).
    pub(crate) indexed: Vec<cmac_shader::resource::RootIndexedView>,
    /// The entries the shader moves halves through (`half_views`), in order,
    /// each once; and their dwords as the shader gives them.
    pub(crate) halves: Vec<u32>,
    pub(crate) half_dwords: Vec<u32>,
    /// The entries whose dword the shader takes as a view's slot alone
    /// (`slot_views`), and those whose reads need the view's end
    /// ([`ended_entries`]), as bits (entry k is bit k % 64 of word k / 64);
    /// `every_slot`: every entry of the table. At the others a buffer
    /// view's bytes may be named by their place.
    pub(crate) slot_bits: Vec<u64>,
    pub(crate) every_slot: bool,
    /// 2026-12-22. The entries the table's list must have, beside those
    /// named: the stage reads that many as a root constant buffer view, which
    /// has no end the card would check (`Stage::flat_tables`). 0: none.
    pub(crate) least: u32,
    /// The constant views in the table the shader reads (`constant_reads`):
    /// dword of the view, end of its reads at fixed offsets, reads at
    /// computed ones. Diagnostics builds.
    #[cfg(feature = "diagnostics")]
    pub(crate) constant_reads: Vec<(u32, u32, u32)>,
}

/// The entries of the table `slot` whose reads may pass the end of the title's view and rely on the zeros the console
/// gives there (2026-12-27). A buffer view named by its bytes' place has no end: such a read gives whatever memory follows.
///
/// They are the 64-byte records of the programs that look up what a ray hit. An object drawn in a batch reads its paint
/// there by its number in the batch, and where the batch has no paint of its own the title binds one record: every object
/// but the first reads past it, and flashed in another colour in reflections. The programs are known by two lists of the
/// scene's records that only they read, of 68 and of 116 bytes each. `CMAC_HIT_RECORD_ENDS=0` leaves them as they were.
fn ended_entries(table_used: &[cmac_shader::UsedResource], slot: u8) -> Vec<u32> {
    let records = |stride| table_used.iter().filter(move |u| u.kind == cmac_shader::ResourceType::Srv && u.stride == stride);
    if records(68).next().is_none() || records(116).next().is_none() {
        return Vec::new();
    }
    records(64).filter(|u| u.slot == slot).map(|u| u.table_offset_dwords / 8).collect()
}

fn hit_records_end() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| cmac_core::switch::on_unless_off("CMAC_HIT_RECORD_ENDS"));
    *ON
}

impl Plan {
    fn of(t: &Translated) -> Plan {
        use cmac_shader::RootType;
        use cmac_shader::emit::{SLOT_MEMORY, SLOT_TABLES, USER_VIEW_BIAS, sites};
        let host = &t.host;
        let mut biased = [0u64; 4];
        for u in host.user_data.iter().filter(|u| u.root == RootType::Other(USER_VIEW_BIAS)) {
            biased[usize::from(u.slot / 64)] |= 1 << (u.slot % 64);
        }
        let mut structure_user = [None; sites::RTAS_VIEWS as usize];
        for (k, user) in structure_user.iter_mut().enumerate() {
            *user = host
                .user_data
                .iter()
                .find(|u| u.root == RootType::Other(sites::USER_RTAS + k as u32))
                .map(|u| (u.slot, u.dword));
        }
        // (2026-12-17: but for its promoted constant views, `Stage::promoted_cbvs`,
        // which it reads through root views: its lists need no entry for them.)
        // (2026-12-18: nor for the buffer views it reads as raw root views,
        // `Stage::promoted_srvs`.)
        let promoted = |u: &cmac_shader::UsedResource| {
            (u.kind == cmac_shader::ResourceType::Cbv
                && host.promoted.cbvs.iter().any(|p| p.1 == u.slot && p.2 == u.table_offset_dwords / 8))
                || (u.kind == cmac_shader::ResourceType::Srv
                    && host.promoted.srvs.iter().any(|p| p.1 == u.slot && p.2 == u.table_offset_dwords / 8))
        };
        let table_used: Vec<_> = t.used.iter().filter(|u| u.root == RootType::Table && !promoted(u)).copied().collect();
        // (2026-12-18: a view bound as a table of one view stays an entry of
        // its list, which is where the bind finds its slot: a view of its
        // own there, never bytes named by their place.)
        let promoted_views = || host.promoted.table_srvs.iter().chain(&host.promoted.table_uavs);
        // (2026-12-22: and so do the views LMB's translator bound in its two tables, and the
        // tables whose lists it reads as constants: `crate::lmb081::More`.)
        let lmb = t.lmb.as_deref();
        let lmb_views = || lmb.into_iter().flat_map(|m| m.srvs.iter().chain(&m.uavs)).map(|&(_, slot, entry)| (slot, entry));
        let flat = || lmb.into_iter().flat_map(|m| m.flat.iter().copied());
        let mut slots: Vec<u8> = host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Table)
            .map(|u| u.slot)
            .chain(table_used.iter().map(|u| u.slot))
            .chain(lmb_views().map(|v| v.0))
            .chain(flat().map(|f| f.0))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let tables = slots
            .into_iter()
            .map(|slot| {
                let used: Vec<_> = table_used.iter().filter(|u| u.slot == slot).copied().collect();
                let mut named = Vec::new();
                for u in &used {
                    let k = (u.table_offset_dwords / 8) as usize;
                    if named.len() <= k {
                        named.resize(k + 1, None);
                    }
                    named[k].get_or_insert(u.kind);
                }
                let mut named_bits = vec![0u64; named.len().div_ceil(64)];
                for (k, _) in named.iter().enumerate().filter(|(_, kind)| kind.is_some()) {
                    named_bits[k / 64] |= 1 << (k % 64);
                }
                let half_dwords: Vec<u32> = host.half_views.iter().filter(|h| h.0 == slot).map(|h| h.1).collect();
                let mut halves: Vec<u32> = half_dwords.iter().map(|d| d / 8).collect();
                halves.sort_unstable();
                halves.dedup();
                TablePlan {
                    slot,
                    used,
                    named,
                    named_bits,
                    indexed: host.root_indexed_views.iter().filter(|v| v.table_slot == slot).copied().collect(),
                    halves,
                    half_dwords,
                    slot_bits: {
                        let mut bits = Vec::new();
                        let own = promoted_views().filter(|p| p.1 == slot).map(|p| p.2);
                        let own = own.chain(lmb_views().filter(|v| v.0 == slot).map(|v| v.1));
                        let own = own.chain(if hit_records_end() { ended_entries(&table_used, slot) } else { Vec::new() });
                        for entry in host
                            .slot_views
                            .iter()
                            .filter(|v| v.0 == slot && v.1 != cmac_shader::emit::EVERY_ENTRY)
                            .map(|v| v.1)
                            .chain(own)
                        {
                            let at = entry as usize / 64;
                            if bits.len() <= at {
                                bits.resize(at + 1, 0u64);
                            }
                            bits[at] |= 1 << (entry % 64);
                        }
                        bits
                    },
                    every_slot: host.slot_views.contains(&(slot, cmac_shader::emit::EVERY_ENTRY)),
                    least: flat().filter(|f| f.0 == slot).map(|f| f.1).max().unwrap_or(0),
                    #[cfg(feature = "diagnostics")]
                    constant_reads: host
                        .constant_reads
                        .iter()
                        .filter(|r| r.0 == slot)
                        .map(|&(_, dword, end, computed)| (dword, end, computed))
                        .collect(),
                }
            })
            .collect();
        Plan {
            lists: host.root_srvs.contains(&SLOT_TABLES)
                || promoted_views().next().is_some()
                || lmb_views().next().is_some()
                || flat().next().is_some(),
            memory: host.root_srvs.contains(&SLOT_MEMORY),
            structures: host.root_srvs.iter().any(|&s| sites::is_rtas_slot(s)),
            biased,
            structure_user,
            table_used,
            tables,
        }
    }

    /// Whether the shader adds the early bytes of root SRV `slot`'s raw view.
    pub(crate) fn biased(&self, slot: u8) -> bool {
        self.biased[usize::from(slot / 64)] & 1 << (slot % 64) != 0
    }
}

impl Stage {
    pub(crate) fn translated(&self) -> &Translated {
        // (2026-12-17: the unpromoted form where the pipeline was made from it.)
        if let Some(lean) = &self.lean {
            return &lean.translated;
        }
        // (The translation without its replacement where the pipeline was
        // made from it: vodka 490597c, 2026-12-10.)
        if self.quad {
            self.shader.quad_translated()
        } else if self.stock {
            // (2026-12-27, scale-7: the stock form after the overhaul's fallback.)
            self.shader.stock_translated()
        } else if self.fallback {
            self.shader.unreplaced_translated()
        } else {
            self.shader.translated()
        }
        .expect("host pipelines are made from translated shaders")
    }
}

/// `CMAC_REPLACE_FALLBACK` (on unless `0` or `off`): a pipeline the host
/// refuses with a shader replacement in it (its root signature or its
/// pipeline state) is made once more from the programs' own translations
/// ([`HostPipeline::new`]). Off: it stays refused and its draws are dropped,
/// as before. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 490597c, which
/// has no switch for it; ported 2026-12-10.
fn replace_fallback() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(
        &ON,
        "CMAC_REPLACE_FALLBACK",
        "a pipeline refused with a shader replacement is made again from the translation",
    )
}

/// The translation a stage of a pipeline is made from: its quad mask
/// variant, else, in the replacement fallback, the translation without its
/// replacement where the program has one, else the program's translation
/// (the replacement's code where it has one). `fallback`: vodka 490597c,
/// ported 2026-12-10. (2026-12-27, the next plan's scale-7 review fix: by the stage's
/// [`super::Form`], taken once per making with [`Shader::stage_form`], which adds the stock form
/// of a program that fell back from the translator overhaul.)
fn stage_translation(s: &Shader, form: super::Form) -> Option<&Translated> {
    s.form_translated(form)
}

#[cfg(test)]
#[test]
fn a_refused_pipeline_falls_back_once_and_only_from_a_replacement() {
    // (quad variant, code is a replacement's) per stage.
    assert!(can_fall_back(false, true, [(false, false), (false, true)]), "a replaced stage, the switch on");
    assert!(!can_fall_back(true, true, [(false, true)]), "never a second time");
    assert!(!can_fall_back(false, false, [(false, true)]), "CMAC_REPLACE_FALLBACK=0");
    assert!(!can_fall_back(false, true, [(false, false), (false, false)]), "nothing replaced");
    assert!(!can_fall_back(false, true, [(true, true)]), "a quad mask variant is no replacement");
    assert!(!can_fall_back(false, true, []));
}

/// Whether a refused pipeline of `stages` (each with whether it runs its
/// quad mask variant) is worth making again without replacements: not
/// already a fallback, the switch on, and a stage whose code is a
/// replacement's (vodka 490597c, ported 2026-12-10).
fn can_fall_back(fallback: bool, on: bool, replaced: impl IntoIterator<Item = (bool, bool)>) -> bool {
    !fallback && on && replaced.into_iter().any(|(quad, replaced)| !quad && replaced)
}

/// The next plan's scale-7 (2026-12-27): whether a refused pipeline whose stages have `forms`
/// (each taken once, [`Shader::stage_form`]) is made again from the stock form: a stage runs the
/// overhaul's form ([`super::StageForm::of`] decides: not a quad variant, not a replacement's code
/// outside the replacement fallback, listed and not fallen back). Each such program is sent back
/// to stock first (`amd_speed::overhaul_fallback::refused`), so the next making finds it
/// [`super::Form::Stock`] and this ends. No switch: nothing is armed by default, and an armed
/// program's refusal always falls back.
fn can_fall_back_to_stock(forms: &[super::StageForm]) -> bool {
    forms.iter().any(|f| f.overhauled)
}

#[cfg(test)]
#[test]
fn a_refused_overhauled_stage_falls_back_to_stock() {
    use super::{StageFacts, StageForm};
    let form = |quad, replaced, fallback, listed, fell_back| {
        StageForm::of(StageFacts { quad, title: true, replaced, fallback, listed, fell_back })
    };
    let plain = form(false, false, false, false, false);
    assert!(can_fall_back_to_stock(&[plain, form(false, false, false, true, false)]));
    assert!(!can_fall_back_to_stock(&[plain]), "nothing listed");
    assert!(!can_fall_back_to_stock(&[form(true, false, false, true, false)]), "a quad variant has no stock twin here");
    assert!(!can_fall_back_to_stock(&[form(false, true, false, true, false)]), "a replaced program runs its replacement");
    assert!(can_fall_back_to_stock(&[form(false, true, true, true, false)]), "the replacement fallback runs the overhaul's form");
    assert!(!can_fall_back_to_stock(&[form(false, false, false, true, true)]), "fallen back: stock, refused for good");
    assert!(!can_fall_back_to_stock(&[form(false, true, true, true, true)]));
    let made_here = StageForm::of(StageFacts { quad: false, title: false, replaced: false, fallback: false, listed: true, fell_back: false });
    assert!(!can_fall_back_to_stock(&[made_here]), "a raw sibling keeps its own code");
    assert!(!can_fall_back_to_stock(&[]));
}

/// The overhauled programs among `stages` with their `forms`, for
/// [`crate::amd_speed::overhaul_fallback::refused`].
fn overhauled_programs<'a>(stages: &[(&'a Arc<Shader>, D3D12_SHADER_VISIBILITY, bool)], forms: &[super::StageForm]) -> Vec<&'a str> {
    stages.iter().zip(forms).filter(|(_, f)| f.overhauled).map(|(&(s, _, _), _)| s.hash.as_str()).collect()
}

/// The programs among `stages` whose stage runs the stock form after the overhaul's fallback
/// (a refusal then stays: `overhaul_fallback::stays_refused`).
fn stock_programs<'a>(stages: &[(&'a Arc<Shader>, D3D12_SHADER_VISIBILITY, bool)], forms: &[super::StageForm]) -> Vec<&'a str> {
    stages.iter().zip(forms).filter(|(_, f)| f.form == super::Form::Stock).map(|(&(s, _, _), _)| s.hash.as_str()).collect()
}

pub(crate) struct HostPipeline {
    /// A compute pipeline (else graphics).
    pub(crate) compute: bool,
    /// A mesh pipeline (graphics without vertex input).
    pub(crate) mesh: bool,
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root: ID3D12RootSignature,
    /// Vertex, then pixel stage, or the compute stage.
    pub(crate) stages: Vec<Stage>,
    /// The vertex buffer slots it reads (bit per slot).
    pub(crate) slots: u32,
    pub(crate) inputs: Arc<[Input]>,
    pub(crate) input_ranges: [(u8, u8); 32],
    /// Has the geometry stage that completes the console's rectangles
    /// (`cmac_shader::emit::rect_list_gs`): its rectangle draws go out
    /// as the title gives them, three vertices a rectangle.
    pub(crate) rects: bool,
    /// 2026-12-15: optional six-vertex variant. Keep the GS for every other draw.
    pub(crate) tile_pso: Option<ID3D12PipelineState>,
    /// Its shaders, for reports of slow submissions.
    pub(crate) name: Arc<str>,
    /// Its depth, stencil, cull and blend state in short, for the frame
    /// listing (empty for compute).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(crate) state: String,
    /// The title's sample count and sample mask for it (1 and all enabled for
    /// compute): what the quad sample mask is compared with
    /// (`crate::draw::State::quad_class`).
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
    /// A quad mask variant (`super::quad_pipeline`) of a title pipeline with
    /// no pixel stage, which it was given (`super::quad_mask_stage`).
    pub(crate) quad_stage: bool,
    /// What the card's time spent in it goes under (`crate::cardzones::pipeline`): made at its
    /// first mark and kept for the run.
    pub(crate) card_name: std::sync::OnceLock<&'static str>,
    /// What its dispatches are marked under by pass on an AMD card
    /// (`crate::cardzones::family_mark`, 2026-12-25): found at its first mark and kept.
    pub(crate) card_family: std::sync::OnceLock<&'static str>,
    /// What the light estimate with ray tracing off follows of it
    /// (`crate::light::seen`), found at its first dispatch with rays off and
    /// kept. Added 2026-12-06 so the names in its container are searched
    /// once a pipeline, not at every dispatch.
    pub(crate) light_role: std::sync::OnceLock<crate::light::Seen>,
    /// One of the hair resolve's programs: its table names the hair colour
    /// tables (`crate::hairtables`, 2026-12-21).
    pub(crate) hair_resolve: bool,
    /// One of the two compute passes Ray Reconstruction's hooks read: the
    /// camera's constants, the hit distance's table (`crate::rr::Roles`,
    /// from vodka 2c10381's `PipelineFlags`, skuza-oss/vodka,
    /// GPL-3.0-or-later; 2026-12-22). Found here once so a dispatch asks two
    /// flags; neither for every other pipeline.
    pub(crate) rr: crate::rr::Roles,
    /// What an indirect execution asks of its programs (`crate::indirect::PipelineFlags`, from
    /// vodka 59c056f; 2026-12-22): of `stages` as they are here, which never change.
    pub(crate) indirect: crate::indirect::PipelineFlags,
    /// Whether `pso` was set on a list yet (`super::firstbind`).
    pub(crate) first_bind: super::firstbind::FirstBind,
    /// What it is to Beer RR (`super::raw`, larp-more-better v0.8.1, 2026-12-22): none on a boot that did not ask
    /// for it, and for every pipeline the raw reflections do not follow.
    pub(crate) raw: Option<super::raw::Part>,
}

/// How [`with_rect_fallback`] ended.
#[derive(Debug)]
enum Fallback<T> {
    /// Made, with the rectangle geometry stage if the `bool`.
    Made(T, bool),
    /// Its blob is on disk: not made now (`super::blobs::unless_on_disk`),
    /// and not refused.
    PassedOver,
    /// The host refused it.
    Refused(windows::core::Error),
}

/// A graphics pipeline by `make(with_gs)`: with the rectangle geometry
/// stage if `gs`, once more without it (after `retrying`) if the host
/// refused that. A creation `passed_over` says was passed over, the first
/// or the one without the geometry stage, is neither tried again nor
/// refused.
fn with_rect_fallback<T>(
    gs: bool,
    mut make: impl FnMut(bool) -> windows::core::Result<T>,
    passed_over: impl Fn() -> bool,
    retrying: impl FnOnce(),
) -> Fallback<T> {
    let made = make(gs);
    if made.is_err() && passed_over() {
        return Fallback::PassedOver;
    }
    let (made, gs) = match made {
        Err(_) if gs => {
            retrying();
            (make(false), false)
        }
        made => (made, gs),
    };
    match made {
        Ok(pso) => Fallback::Made(pso, gs),
        Err(_) if passed_over() => Fallback::PassedOver,
        Err(e) => Fallback::Refused(e),
    }
}

/// Logs a pipeline that gets no host pipeline, once per reason.
fn refuse(reason: &'static str, shaders: &[Arc<Shader>]) -> Option<HostPipeline> {
    static SEEN: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&reason) {
        seen.push(reason);
        tracing::warn!(?shaders, "host pipeline: none for this pipeline, {reason}");
    }
    None
}

/// 2026-12-18. `CMAC_LIGHT_ROLE_AT_MAKE` (off unless `1`): what the light estimate and the
/// green speck scrub follow of a compute program (`crate::light::seen`, names in its
/// container) is found where its host pipeline is made, from the container while the shader
/// still holds it, and not at the pipeline's first dispatch. There the container has mostly
/// been let go (it is, once the shader is on disk and translated), so it was read back from
/// the file of created shaders on the translating thread: 14 to 50 ms measured, a hitch at
/// each compute pipeline's first dispatch. The answer is the same one: `seen` reads nothing
/// but the container's bytes. A shader that no longer holds its container here (translated
/// before by another pipeline, or by a preparation ahead of this) is left to the first
/// dispatch, as before. Host only; no key changes.
fn light_role_at_make(compute: Option<&Shader>) -> std::sync::OnceLock<crate::light::Seen> {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let role = std::sync::OnceLock::new();
    let Some(cs) = compute else { return role };
    let on = *ON.get_or_init(|| {
        // 2026-12-25 (the cut plan): on by default on an AMD card. Six Benchmark flights there: with
        // CMAC_CONTAINER_INDEX, the reads at first dispatches fell from ~136 (2.6 s) a flight to 10
        // (0.8 ms), frames over 33 ms from 6-10 to 3, the 0.1% low from 26.6-27.4 to 30.4-32.5 fps;
        // pictures the same within noise. Unset on another card: off, as before.
        let value = std::env::var("CMAC_LIGHT_ROLE_AT_MAKE").ok();
        let on = crate::hwinfo::switch_on_for_amd(value.as_deref(), crate::hwinfo::amd_card);
        if on {
            tracing::info!(
                set = value.is_some(),
                "host pipeline: a compute program's light role is found where its pipeline is made (CMAC_LIGHT_ROLE_AT_MAKE; on by default on an AMD card)"
            );
        }
        crate::blackbox::note_speed_switch("light_role_at_make", on);
        on
    });
    if !on {
        return role;
    }
    let found = light_role_of(cs.container_guard().as_deref());
    let which = usize::from(found.is_none());
    if let Some(seen) = found {
        let _ = role.set(seen);
    }
    let made = MADE[which].fetch_add(1, Relaxed) + 1;
    let all = made + MADE[1 - which].load(Relaxed);
    if all.is_power_of_two() {
        tracing::info!(
            found_at_make = MADE[0].load(Relaxed),
            left_to_the_first_dispatch = MADE[1].load(Relaxed),
            "host pipeline: compute pipelines made so far, by where their light role is found (CMAC_LIGHT_ROLE_AT_MAKE)"
        );
    }
    role
}

/// The light role of a compute program whose container is `held`: `None` where the shader
/// holds none any more (nothing is read back here).
fn light_role_of(held: Option<&[u8]>) -> Option<crate::light::Seen> {
    held.map(crate::light::seen)
}

#[cfg(test)]
#[test]
fn a_compute_programs_light_role_at_make_is_what_its_container_says_and_nothing_without_one() {
    // No container held: left to the first dispatch.
    assert_eq!(light_role_of(None), None);
    // A container held: what `light::seen` says of it, whatever that is (here, no role).
    let container = b"no name the light estimate follows";
    assert_eq!(light_role_of(Some(container)), Some(crate::light::seen(container)));
    assert_eq!(light_role_of(Some(container)), Some(None));
}

impl HostPipeline {
    /// A host pipeline for vertex and pixel shaders with the graphics
    /// state `g`, or for one compute shader. With `quad`, the quad mask
    /// variant of the graphics one (`super::quad_pipeline`).
    pub(crate) fn new(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool) -> Option<HostPipeline> {
        Self::build(shaders, g, quad, false)
    }

    /// [`HostPipeline::new`]; with `fallback`, from the programs'
    /// translations without their replacements: the host refused the
    /// pipeline with a replacement in it ([`replace_fallback`]; from vodka
    /// (skuza-oss/vodka, GPL-3.0-or-later) 490597c, ported 2026-12-10).
    fn build(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool, fallback: bool) -> Option<HostPipeline> {
        // (2026-12-22: with its own root signature where a shared one was refused, `super::canon`.)
        super::canon::or_own(|| Self::build_as(shaders, g, quad, fallback, false))
    }

    /// [`HostPipeline::build`]; with `lean`, from the unpromoted forms of
    /// the stages that have promoted bindings ([`Lean`], 2026-12-17): the
    /// root parameters with them passed the root signature's size.
    fn build_as(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool, fallback: bool, lean: bool) -> Option<HostPipeline> {
        let _zone = cmac_tracy::zone!("host pipeline", "{shaders:?}");
        // For the report when the host device is removed: what this thread
        // has on disk from here on.
        super::blobs::label(format!("{shaders:?}"));
        let find = |stage| shaders.iter().find(|s| s.stage == stage);
        let compute = match shaders {
            [cs] if cs.stage == "compute" => Some(cs),
            _ => None,
        };
        if compute.is_none()
            && shaders
                .iter()
                .any(|s| !matches!(s.stage, "vertex" | "pixel" | "mesh"))
        {
            return refuse(
                "only vertex, mesh, pixel and compute stages are translated",
                shaders,
            );
        }
        let mesh = find("mesh");
        if quad && compute.is_some() {
            return refuse("a quad mask variant of a compute pipeline", shaders);
        }
        // The variant's pixel stage where the pipeline has none.
        let quad_stage = match (quad, find("pixel"), mesh.or(find("vertex"))) {
            (true, None, Some(first)) => Some(super::quad_mask_stage(first)?),
            _ => None,
        };
        // 2026-12-18, `CMAC_LIGHT_ROLE_AT_MAKE`: a compute program's light role from its
        // container while that is still held, before anything here translates it.
        let light_role = light_role_at_make(compute.map(|cs| &**cs));
        // Each stage, and whether it runs its program's quad mask variant.
        let stages = if let Some(cs) = compute {
            vec![(cs, D3D12_SHADER_VISIBILITY_ALL, false)]
        } else {
            let first = match (mesh, find("vertex")) {
                (Some(ms), _) => (ms, D3D12_SHADER_VISIBILITY_MESH, false),
                (None, Some(vs)) => (vs, D3D12_SHADER_VISIBILITY_VERTEX, false),
                (None, None) => return refuse("no vertex or mesh shader", shaders),
            };
            let mut stages = vec![first];
            stages.extend(find("pixel").map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, quad)));
            stages.extend(quad_stage.as_ref().map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, false)));
            stages
        };
        if mesh.is_some() && !host()?.mesh_shaders() {
            return refuse("the host GPU has no mesh shaders (or no shader model 6.6)", shaders);
        }
        // (With `fallback`, a replaced program's own translation: vodka
        // 490597c, 2026-12-10.)
        // (2026-12-27, the next plan's scale-7 review fix: each stage's form, the translator
        // overhaul's fallback state read once here; every reader below (the translation, the
        // stage's flags, its code, its lean form) uses this value alone, so a fallback on another
        // thread meanwhile cannot mix the overhauled and the stock form in one pipeline.)
        let forms: Vec<super::StageForm> = stages.iter().map(|&(s, _, quad)| s.stage_form(quad, fallback)).collect();
        let translation = |k: usize| stage_translation(stages[k].0, forms[k].form);
        // Whether a refusal below is tried once more without replacements.
        let replace_retry = can_fall_back(
            fallback,
            replace_fallback(),
            stages.iter().map(|&(s, _, q)| (q, s.translated().is_some_and(|t| t.replaced))),
        );
        // (2026-12-27, scale-7: or with an overhauled stage, made again with that program stock;
        // a replaced stage keeps its replacement unless the replacement fallback is due too.)
        let overhauled = overhauled_programs(&stages, &forms);
        let can_fallback = replace_retry || can_fall_back_to_stock(&forms);
        // (2026-12-27, scale-7: an overhauled program refused goes back to stock before the next making.)
        let to_stock = |site, e: &windows::core::Error| {
            crate::amd_speed::overhaul_fallback::refused(overhauled.iter().copied(), site, e.code().0);
        };
        // (2026-12-27, scale-7 review fix: a stock form refused too stays refused, and is said.)
        let stock = stock_programs(&stages, &forms);
        let stays = |site, e: &windows::core::Error| {
            crate::amd_speed::overhaul_fallback::stays_refused(stock.iter().copied(), site, e.code().0);
        };
        for k in 0..stages.len() {
            translation(k)?;
        }
        // 2026-12-17. With `lean`, the unpromoted form of each stage that
        // has promoted bindings, in place of its translation from here on.
        let mut leans: Vec<Option<Arc<Lean>>> = Vec::with_capacity(stages.len());
        for (k, &(s, _, quad)) in stages.iter().enumerate() {
            // (2026-12-22: and of every stage LMB's translator made, whose unpromoted form alone
            // has the 32-bit stage interface every other stage has.)
            let t = translation(k)?;
            leans.push(if lean && (has_promotions(t) || t.lmb.is_some()) {
                Some(lean_of(s, quad, forms[k].form == super::Form::Stock)?)
            } else {
                None
            });
        }
        let mut chosen: Vec<&Translated> = Vec::with_capacity(stages.len());
        for (k, lean) in leans.iter().enumerate() {
            chosen.push(match lean {
                Some(lean) => &lean.translated,
                None => translation(k)?,
            });
        }
        let translation = |k: usize, _: &Arc<Shader>, _: bool| Some(chosen[k]);
        let host = host()?;
        // The adapter does not change for the process: ask DXGI once, not
        // once per pipeline.
        static IS_AMD: OnceLock<bool> = OnceLock::new();
        let is_amd = *IS_AMD.get_or_init(|| host.is_amd());

        // The root signature the translated shaders' bindings define.
        let mut params: Vec<D3D12_ROOT_PARAMETER1> = Vec::new();
        // The ranges table parameters point at, alive until the root
        // signature is made.
        let mut ranges: Vec<Box<D3D12_DESCRIPTOR_RANGE1>> = Vec::new();
        let mut samplers = Vec::new();
        let mut bound = Vec::new();
        // Where the driver keeps the static samplers (`super::samplers`).
        let mut places = Vec::new();
        // On AMD, place every stage's user-data root constants ahead of all
        // root views so hot per-draw constants stay in the first user-data
        // SGPRs instead of spilling behind another stage's descriptors.
        let user_data = if constants_first(is_amd) {
            let wanted = stages
                .iter()
                .enumerate()
                .map(|(k, &(shader, visibility, quad))| Some((translation(k, shader, quad)?.host.user_data_dwords(), visibility)))
                .collect::<Option<Vec<_>>>()?;
            hoist_user_data(&mut params, &wanted)
        } else {
            vec![None; stages.len()]
        };
        for (k, &(shader, visibility, quad)) in stages.iter().enumerate() {
            let translated = translation(k, shader, quad)?;
            let t = &translated.host;
            // (2026-12-18, `CMAC_STATIC_RANGES`: the stage's own parameters begin here.)
            let first_param = params.len();
            // 2026-12-17. The stage's promoted constant views, as their
            // root parameters are laid out below.
            let mut promoted_cbvs = Vec::new();
            // (2026-12-18: and its raw root views of tables' buffers.)
            let mut promoted_srvs = Vec::new();
            // 2026-12-18. A compute replacement's promoted form, where the
            // folder has one and it fits this stage (`CMAC_PROMOTE_REPLACED`):
            // its bindings are laid out in place of the translation's
            // promoted ones (a replaced program's translation has none). Not
            // where the pipeline is made from translations or lean.
            let form = if compute.is_some() && !fallback && !lean && translated.replaced && crate::shader_replace::promote_replaced() {
                shader
                    .dxil_bytes_of(forms[k].form)
                    .and_then(|bytes| crate::shader_replace::promoted_form(&shader.hash, t, &bytes))
            } else {
                None
            };
            let promoted = form.map_or(&t.promoted, |form| &form.promoted);
            // This stage runs the translation in place of its replacement
            // (vodka 490597c, 2026-12-10).
            let stage_fallback = forms[k].fallback();
            let mut stage = Stage {
                shader: shader.clone(),
                gi: None,
                native: None,
                user_data: user_data[k],
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                walks_listed: !t.root_srvs.iter().any(|&s| cmac_shader::emit::sites::is_rtas_slot(s))
                    && u64::from_str_radix(&shader.hash, 16).is_ok_and(cmac_shader::emit::sites::listed),
                // (The replacement's way of picking structures is not the
                // translation's: vodka 490597c, 2026-12-10.)
                heap_structures: !stage_fallback && crate::shader_replace::heap_structures(&shader.hash),
                quad,
                fallback: stage_fallback,
                stock: forms[k].form == super::Form::Stock,
                plan: Plan::of(translated),
                promoted_cbvs: Vec::new(),
                promoted_tables: Vec::new(),
                promoted_bundle: None,
                promoted_uav_bundle: None,
                promoted_samplers: Vec::new(),
                flat_tables: Vec::new(),
                promoted_srvs: Vec::new(),
                promoted_form: form,
                promoted_shifts: form.and_then(|form| form.shifts),
                lean: leans[k].clone(),
                static_params: 0,
                inline: Default::default(),
            };
            super::inline_v2::laid(&mut stage, translated);
            let dwords = t.user_data_dwords();
            if dwords > 0 && stage.user_data.is_none() {
                stage.user_data = Some((params.len() as u32, dwords));
                params.push(user_data_param(dwords, visibility));
            }
            for (slots, kind, out) in [
                (
                    &t.root_cbvs,
                    D3D12_ROOT_PARAMETER_TYPE_CBV,
                    &mut stage.root_cbvs,
                ),
                (
                    &t.root_srvs,
                    D3D12_ROOT_PARAMETER_TYPE_SRV,
                    &mut stage.root_srvs,
                ),
                (
                    &t.root_uavs,
                    D3D12_ROOT_PARAMETER_TYPE_UAV,
                    &mut stage.root_uavs,
                ),
            ] {
                for &slot in slots {
                    let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                    // A one-view table: the title's root UAVs, a view of
                    // the buffer's host copy whose size bounds the shader's
                    // writes, and our table lists (`SLOT_TABLES`), which the
                    // view of the scratch chunk bounds. Everything else is a
                    // root descriptor: the title's root SRVs and constant
                    // views, at their bytes in the host copy
                    // (`crate::draw`), and ours (the tables of strides and
                    // of raw view shifts, the directory of title memory by
                    // address and its fault notes, ray tracing's).
                    let tabled = if uav {
                        !(slot == cmac_shader::emit::SLOT_FAULTS
                            || slot == cmac_shader::emit::sites::SLOT_RT_COUNTS
                            || crate::rt::is_positions_slot(slot))
                    } else {
                        kind == D3D12_ROOT_PARAMETER_TYPE_SRV && slot == cmac_shader::emit::SLOT_TABLES
                    };
                    if tabled {
                        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                            RangeType: if uav {
                                D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                            } else {
                                D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                            },
                            NumDescriptors: 1,
                            BaseShaderRegister: u32::from(slot),
                            RegisterSpace: ROOT_CBV_SPACE,
                            // 2026-12-18, `CMAC_STATIC_RANGES` (from vodka 0.7.7,
                            // skuza-oss/vodka, GPL-3.0-or-later, 6a4f304,
                            // `larp-gpu` `pipeline/host.rs`): the table lists'
                            // view is written at its slot before the table is
                            // set and the slot is held until the list has run
                            // (`crate::draw`'s `place`), and the scratch chunk
                            // is written on the CPU before the list is
                            // submitted and only read by the card.
                            Flags: if !uav && static_ranges() {
                                D3D12_DESCRIPTOR_RANGE_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE
                            } else {
                                D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                                    | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE
                            },
                            OffsetInDescriptorsFromTableStart: 0,
                        }));
                        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
                        out.push((slot, params.len() as u32));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                                    NumDescriptorRanges: 1,
                                    pDescriptorRanges: range,
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                        continue;
                    }
                    // 2026-12-17. A promoted constant view (`b128` on) is
                    // bound from its table's entry, not from a root view of
                    // the title's: a root constant buffer view like those,
                    // its data volatile as theirs is.
                    let promoted = t.promoted.cbvs.iter().find(|p| kind == D3D12_ROOT_PARAMETER_TYPE_CBV && p.0 == slot);
                    // 2026-12-18. And a raw root view of a table's buffer
                    // (`t160` on, `CMAC_PROMOTE_ROOT_SRVS`): a root shader
                    // resource view like the title's own, bound from its
                    // table's entry.
                    let raw = t.promoted.srvs.iter().find(|p| kind == D3D12_ROOT_PARAMETER_TYPE_SRV && p.0 == slot);
                    // (2026-12-18: vodka 0.7.7's translator numbers them from
                    // `t128`, and their places in the shifts dword likewise.)
                    let raw_base = if translated.vodka.is_some() {
                        crate::vodka077::PROMOTED_SRV_BASE
                    } else {
                        cmac_shader::emit::PROMOTED_SRV_BASE
                    };
                    if let Some(&(register, table, entry, end)) = raw
                        && let Some(place) = register.checked_sub(raw_base)
                        && usize::from(place) < cmac_shader::emit::PROMOTED_SRVS_MOST
                    {
                        promoted_srvs.push((table, entry, params.len() as u32, end, place));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: kind,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                    ShaderRegister: u32::from(slot),
                                    RegisterSpace: ROOT_CBV_SPACE,
                                    Flags: root_descriptor_flags(kind, slot),
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                        continue;
                    }
                    match promoted {
                        Some(&(register, table, entry)) => {
                            // (2026-12-18: its rows, where the translation asks for their word.)
                            let n = register - cmac_shader::emit::PROMOTED_CBV_BASE;
                            let rows = t.user_data.iter().any(|u| {
                                u.root == cmac_shader::RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS)
                                    && u.dword == u32::from(n / 8)
                            });
                            let n = if rows && usize::from(n / 8) < crate::draw::PROMOTED_ROWS_WORDS { n } else { 0xFF };
                            // 2026-12-22. The end of the code's reads of it at fixed offsets,
                            // for the bind (`CMAC_PROMOTED_CBV_BOUNDS`).
                            let end = if crate::shader_cache::promoted_cbv_bounds() {
                                crate::draw::promoted::fixed_end(&t.constant_reads, table, entry)
                            } else {
                                0
                            };
                            promoted_cbvs.push((table, entry, params.len() as u32, n, end));
                        }
                        None => out.push((slot, params.len() as u32)),
                    }
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: kind,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                ShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: root_descriptor_flags(kind, slot),
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
            }
            // 2026-12-18. The stage's views bound as tables of one view, and
            // the constant views of a replacement's promoted form (which no
            // register of the translation's root views names).
            // 2026-12-18. A stage vodka 0.7.7's translator made
            // (`CMAC_SHADER_TRANSLATOR=vodka077`): its table views, bundles and
            // sampler tables laid out as vodka's layer lays them out.
            let (form_cbvs, tables, bundle) = match translated.vodka.as_deref().filter(|_| form.is_none()) {
                Some(more) => {
                    let laid = vodka_params(promoted, more, visibility, &mut params, &mut ranges);
                    stage.promoted_uav_bundle = laid.uav_bundle;
                    stage.promoted_samplers = laid.samplers;
                    (Vec::new(), laid.tables, laid.bundle)
                }
                None => promoted_params(promoted, form.is_some(), visibility, &mut params, &mut ranges),
            };
            // 2026-12-22. A stage LMB v0.8.1's translator made (`CMAC_SHADER_TRANSLATOR=lmb081`):
            // its own bindings, of which the ones above have none.
            let bundle = match translated.lmb.as_deref() {
                Some(more) => {
                    let rows = t
                        .user_data
                        .iter()
                        .any(|u| u.root == cmac_shader::RootType::Other(cmac_shader::emit::USER_PROMOTED_ROWS));
                    let laid = lmb_params(more, rows, visibility, &mut params, &mut ranges);
                    promoted_cbvs.extend(laid.cbvs);
                    stage.promoted_uav_bundle = laid.uav_bundle;
                    stage.flat_tables = laid.flat;
                    laid.bundle
                }
                None => bundle,
            };
            // (2026-12-22: a replacement's own code, whose reads no translation names: end 0.)
            promoted_cbvs.extend(form_cbvs.into_iter().map(|(table, entry, param)| (table, entry, param, 0xFF, 0)));
            promoted_cbvs.sort_unstable();
            stage.promoted_tables = tables;
            stage.promoted_bundle = bundle;
            // 2026-12-18, `CMAC_STATIC_RANGES`: the stage's root views whose
            // data is static while set, called so in the signature.
            if static_ranges() {
                let stores = chosen.iter().any(|t| t.stores);
                stage.static_params = static_data(&mut params[first_param..], first_param, stores);
            }
            places.extend(super::samplers::places(&host.device, &t.static_samplers));
            for (n, s) in t.static_samplers.iter().enumerate() {
                // (Sharpened as `CMAC_ANISO` and `CMAC_MIP_BIAS` ask: `crate::sampler::Sharpen`.)
                let (filter, anisotropy, bias) =
                    crate::sampler::sharpen().apply(s.filter, s.max_anisotropy, s.mip_lod_bias, s.max_lod > s.min_lod);
                samplers.push(D3D12_STATIC_SAMPLER_DESC {
                    Filter: D3D12_FILTER(filter as i32),
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                    MipLODBias: bias,
                    MaxAnisotropy: anisotropy,
                    ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                    BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                    MinLOD: s.min_lod,
                    MaxLOD: s.max_lod,
                    ShaderRegister: n as u32,
                    RegisterSpace: SAMPLER_SPACE,
                    ShaderVisibility: visibility,
                });
            }
            stage.promoted_cbvs = promoted_cbvs;
            // (In the order of their tables and entries, as the constant views.)
            promoted_srvs.sort_unstable();
            stage.promoted_srvs = promoted_srvs;
            bound.push(stage);
        }
        // 2026-12-17. Past the root signature's 64 DWORDs with promoted
        // bindings: once more from the unpromoted forms of the stages that
        // have them, which is the pipeline as it is made without the switch.
        // (vodka 0.7.2; its 0.7.7 gives up one stage at a time, #2810.)
        // (2026-12-18: or without a replacement's promoted form.)
        let promotes = |s: &Stage| has_promotions(s.translated()) || s.promoted_form.is_some();
        if goes_lean(root_cost(&params).0, lean, bound.iter().map(promotes)) {
            tracing::debug!(
                ?shaders,
                dwords = root_cost(&params).0,
                "host root signature: no room for the promoted bindings, made from the unpromoted forms"
            );
            return Self::build_as(shaders, g, quad, fallback, true);
        }
        // 2026-12-22, `CMAC_CANON_ROOT` (from More Better, `super::canon`): the layout that all
        // pipelines of the kind share, where the stages fit it.
        if !is_amd {
            let visible: Vec<_> = stages.iter().map(|&(_, v, _)| v).collect();
            if let Some(shared) = super::canon::lay_out(&visible, &mut bound) {
                (params, ranges) = shared;
                if static_ranges() {
                    let data = static_data(&mut params, 0, chosen.iter().any(|t| t.stores));
                    bound.iter_mut().for_each(|stage| stage.static_params = data);
                }
            }
        }
        // 2026-12-22. A replacement that reads a hit's triangle: its native form, with one more
        // table behind the parameters (`crate::rt::native`; from LARP More Better v0.8.1).
        let native = match bound.as_mut_slice() {
            [stage]
                if compute.is_some()
                    && !fallback
                    && stage.promoted_form.is_none()
                    && stage.translated().replaced
                    && crate::shader_replace::reads_triangles(&stage.shader.hash) =>
            {
                let current = stage.shader.dxil_bytes_of(forms[0].form);
                let form = crate::rt::native::form(&stage.shader.hash, current.as_deref(), &mut params, &mut ranges);
                stage.native = form.as_ref().map(|form| form.param);
                form
            }
            _ => None,
        };
        // NVIDIA: this pipeline's blob only where its static samplers have
        // the places they had when it was compiled (`super::static_samplers`).
        let _samplers = super::static_samplers::making(&host.device, &samplers);
        // AMD: unused stages denied root access, and the root's cost noted
        // (upstream #5401, ported 2026-12-10).
        if is_amd {
            note_root_cost(&params);
        }
        let visible: Vec<D3D12_SHADER_VISIBILITY> = stages.iter().map(|&(_, v, _)| v).collect();
        let deny = if compute.is_some() || !deny_unused_stages(is_amd) {
            D3D12_ROOT_SIGNATURE_FLAG_NONE
        } else {
            denied_stages(&visible)
        };
        let (root, mut root_blob) = match root_signature(&host.device, &params, &samplers, compute.is_some(), deny) {
            Ok(root) => root,
            // With a replacement in it: once more from the translations
            // (vodka 490597c, 2026-12-10).
            Err(e) if can_fallback => {
                to_stock(crate::amd_speed::overhaul_fallback::Site::RootSignature, &e);
                tracing::warn!(
                    error = %e,
                    ?shaders,
                    "host root signature: refused with a shader replacement, made again from the translation"
                );
                return Self::build(shaders, g, quad, fallback || replace_retry);
            }
            Err(e) => {
                stays(crate::amd_speed::overhaul_fallback::Site::RootSignature, &e);
                tracing::warn!(error = %e, ?shaders, "host root signature: refused");
                return None;
            }
        };
        // (The parameters pointed at them until here.)
        drop(ranges);
        // `CMAC_SHADER_SAVE`: the serialized root signature and the graphics state, for RGA
        // (2026-12-23, the learning plan's Phase 0 shader room).
        save_for_rga(shaders, g, &root_blob);
        // Only names the cached blobs from here on.
        root_blob.extend(places);
        // From MiniXS (Androtim/MiniXS, GPL-3.0-or-later) 179d80e, from
        // Praisser 03ad2d8 (2026-12-10): each stage's host code
        // through its slot (`Shader::dxil_bytes`), held for this creation:
        // the bytes kept, or read back from the shader cache once they were
        // let go after the start (`CMAC_SHED_DXIL`). A stage whose code
        // cannot be had makes no pipeline, as one that does not translate.
        // (With `fallback`, a replaced program's own translation, as `translation`: the merge with
        // vodka 490597c, 2026-12-10.)
        // (2026-12-17: a lean stage's code is its unpromoted form's.)
        let dxils: Vec<Option<Arc<[u8]>>> = stages
            .iter()
            .zip(&leans)
            .zip(&forms)
            .map(|((&(s, _, _), lean), form)| match lean {
                Some(lean) => Some(lean.dxil.clone()),
                None => s.dxil_bytes_of(form.form),
            })
            .collect();
        if dxils.iter().any(Option::is_none) {
            tracing::warn!(?shaders, "host pipeline: a stage's host code is not to be had");
            return None;
        }
        // Read back for this creation alone: let go again when it ends,
        // whichever way (the stages a pipeline made in play reads would
        // otherwise stay held from then on).
        struct ShedAfter<'a>(&'a [(&'a Arc<Shader>, D3D12_SHADER_VISIBILITY, bool)]);
        impl Drop for ShedAfter<'_> {
            fn drop(&mut self) {
                if super::warmup_shed_active() {
                    for &(s, _, quad) in self.0 {
                        let _ = s.shed_dxil_if_safe(quad);
                    }
                }
            }
        }
        let _shed_after = ShedAfter(&stages);
        let code = |i: usize| {
            dxils.get(i).and_then(|o| o.as_deref()).map_or(D3D12_SHADER_BYTECODE::default(), |bytes| D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            })
        };
        // The same code as bytes for the pipeline's name on disk, borrowed
        // (a stage's DXIL runs to hundreds of kilobytes).
        let dxil = |i: usize| code_slice(dxils.get(i).and_then(|o| o.as_deref()));
        // 2026-12-22. LMB's translator passes 16-bit values between its stages in 16-bit
        // elements; a replacement, or a stage of another translator, has them in 32: such a
        // pair is made from the unpromoted forms, whose interface is 32-bit throughout. After
        // LMB's own check before it makes a pipeline (`larp-gpu` `pipeline/host.rs` 1544).
        if !lean
            && compute.is_none()
            && stages.len() > 1
            && chosen.iter().any(|t| t.lmb.is_some())
            && !crate::lmb081::interfaces_agree(dxil(0), dxil(1))
        {
            tracing::debug!(?shaders, "host pipeline: its stages pass values in elements of other sizes, made from the unpromoted forms");
            return Self::build_as(shaders, g, quad, fallback, true);
        }
        if compute.is_some() {
            // 2026-12-15: the GI variant changes only the bytecode. Hash the
            // exact bytes handed to the driver, including on an ordinary retry.
            let make = |bytes: &[u8]| {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    // SAFETY: a borrowed pointer the description never releases.
                    pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                    ..Default::default()
                };
                let name = super::blobs::name("compute", &root_blob, &[bytes], "");
                // Before the host compiles it: a crash in the driver's compiler
                // leaves this line without the "made" line after it.
                tracing::trace!(?shaders, "host pipeline: creating");
                super::blobs::pipeline(
                    &name,
                    "compute",
                    // SAFETY: the description points at live data; the cached
                    // blob outlives the call.
                    |cached| unsafe {
                        host.device.CreateComputePipelineState(&*with_cached(&desc, cached, |d, c| d.CachedPSO = c))
                    },
                )
            };
            // 2026-12-15: a refused optional variant retries the existing
            // replacement before the normal pure-translation fallback.
            // 2026-12-18. A replacement's promoted form first, where the
            // stage was laid out for one: refused, its bindings are left
            // unbound and the replacement runs as it is, as without the switch.
            let promoted_made = if let [stage] = bound.as_mut_slice()
                && let Some(form) = stage.promoted_form
            {
                match make(&form.bytes) {
                    Ok(pso) => {
                        tracing::info!(
                            hash = %stage.shader.hash,
                            constants = stage.promoted_cbvs.len(),
                            tables = stage.promoted_tables.len(),
                            "promoted bindings: a replacement's promoted form is active"
                        );
                        Some(pso)
                    }
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            hash = %stage.shader.hash,
                            "promoted bindings: a replacement's promoted form was refused, the replacement runs as it is"
                        );
                        stage.promoted_form = None;
                        stage.promoted_shifts = None;
                        stage.promoted_cbvs.clear();
                        stage.promoted_tables.clear();
                        stage.promoted_bundle = None;
                        None
                    }
                }
            } else {
                None
            };
            // (2026-12-22: or its native form; refused, the replacement runs as it is.)
            let native_made = native.and_then(|form| {
                crate::rt::native::pipeline(&host.device, &bound[0].shader.hash, || make(form.code))
            });
            if native_made.is_none() {
                bound.iter_mut().for_each(|stage| stage.native = None);
            }
            let made = if let Some(pso) = promoted_made.or(native_made) {
                Ok(pso)
            } else if crate::rev7::gi()
                && !fallback
                && let [stage] = bound.as_mut_slice()
                && stage.translated().replaced
                && let Some((pass, bytes)) = crate::shader_replace::gi_variant(
                    &stage.shader.hash, &stage.translated().host, dxil(0),
                )
            {
                match make(bytes) {
                    Ok(pso) => {
                        stage.gi = Some(pass);
                        tracing::info!(hash = %stage.shader.hash, ?pass, "NVIDIA GI slot pipeline active");
                        Ok(pso)
                    }
                    Err(error) => {
                        tracing::warn!(%error, ?pass, "GI slot pipeline refused, retrying ordinary replacement");
                        make(dxil(0))
                    }
                }
            } else {
                make(dxil(0))
            };
            let pso = match made {
                Ok(pso) => pso,
                // (vodka 490597c, 2026-12-10: once more from the translation.)
                Err(e) if can_fallback => {
                    to_stock(crate::amd_speed::overhaul_fallback::Site::Compute, &e);
                    tracing::warn!(
                        error = %e,
                        ?shaders,
                        "host pipeline: refused with a shader replacement, made again from the translation"
                    );
                    host.log_messages();
                    return Self::build(shaders, g, quad, fallback || replace_retry);
                }
                Err(e) => {
                    stays(crate::amd_speed::overhaul_fallback::Site::Compute, &e);
                    tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host pipeline: made");
            crate::host::name(&pso, || format!("{shaders:?}"));
            return Some(HostPipeline {
                compute: true,
                mesh: false,
                hair_resolve: bound.first().is_some_and(|s| crate::hairtables::resolves(&s.shader.hash)),
                rr: crate::rr::Roles::of(bound.iter().map(|s| s.shader.hash.as_str())),
                indirect: crate::indirect::PipelineFlags::new(&bound),
                first_bind: Default::default(),
                raw: super::raw::part(true, bound.iter().map(|s| s.shader.hash.as_str())),
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}").into(),
                slots: 0,
                inputs: Vec::new().into(),
                input_ranges: [(0, 0); 32],
                rects: false,
                tile_pso: None,
                state: String::new(),
                samples: 1,
                sample_mask: u32::MAX,
                quad_stage: false,
                card_name: std::sync::OnceLock::new(),
                card_family: std::sync::OnceLock::new(),
            // (2026-12-06: found at its first dispatch with rays off, crate::light.)
            // (2026-12-18: or here already, with `CMAC_LIGHT_ROLE_AT_MAKE`.)
            light_role,
            });
        }
        let Some(g) = g else {
            return refuse("graphics state not kept (plain description)", shaders);
        };
        let depth_bounds = if g.depth_bounds {
            if host.depth_bounds() {
                true
            } else {
                static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
                    tracing::warn!(
                        "depth bounds test: a pipeline enables it and the host GPU does not support it, its draws pass \
                         at every depth"
                    );
                }
                false
            }
        } else {
            false
        };
        // The variant's sample mask: all enabled, the quad mask in its place.
        let sample_mask = if quad { u32::MAX } else { g.sample_mask };
        let state = if quad { format!("{} quad mask", g.describe()) } else { g.describe() };
        if mesh.is_some() {
            // 2026-12-16. Link only an oversized ordinary pair. The generated
            // quad-mask stage has no source. Hash precisely the bytes used on
            // each attempt and preserve warm-up's deliberate on-disk skip.
            // (2026-12-17: nor a pair with a lean stage, which is linked
            // from the stages' own translations, not their unpromoted forms.)
            // 2026-12-18. A mesh stage vodka 0.7.7's translator made as its
            // reduced form (`CMAC_SHADER_TRANSLATOR=vodka077`) is linked to its pixel
            // stage by that translator, or the pipeline is refused.
            let reduced = chosen.first().is_some_and(|t| t.vodka.as_ref().is_some_and(|more| more.mesh_reduced));
            let paired = if reduced {
                // 2026-12-22. A stage whose code is the unpromoted form the bounds guard gave
                // out (`CMAC_PROMOTED_CBV_BOUNDS`) is linked in that form too: linked promoted,
                // its bindings are not those laid out and the pipeline was refused.
                let lean: Vec<bool> = leans
                    .iter()
                    .enumerate()
                    .map(|(k, lean)| {
                        // (2026-12-22: or that LMB's translator's fallback gave out so.)
                        let code = dxil(k);
                        lean.is_some() || crate::shader_cache::runs_unpromoted(code) || crate::lmb081::runs_unpromoted(code)
                    })
                    .collect();
                match linked::vodka_pair(&stages, &chosen, &lean, dxil(0), dxil(1)) {
                    Ok(pair) => pair,
                    Err(error) => {
                        tracing::warn!(?shaders, %error, "host pipeline: a reduced mesh stage does not link to its pixel stage");
                        return refuse("a reduced mesh stage that does not link to its pixel stage", shaders);
                    }
                }
            } else if !is_amd
                && quad_stage.is_none()
                && cmac_shader::emit::rev9_mesh_enabled()
                && leans.iter().all(Option::is_none)
                // (2026-12-22: this tree's translator links its own stages alone.)
                && chosen.iter().all(|t| t.lmb.is_none())
            {
                linked::pair(&stages, dxil(0), dxils.get(1).and_then(Option::as_deref), &chosen)
            } else {
                None
            };
            let make_mesh = |ms: &[u8], ps: &[u8]| {
                let name = super::blobs::name("mesh triangles", &root_blob, &[ms, ps], &state);
                let bytes = |b: &[u8]| if b.is_empty() {
                    D3D12_SHADER_BYTECODE::default()
                } else {
                    D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() }
                };
                mesh_pipeline(&host.device, &root, bytes(ms), bytes(ps), g, sample_mask, depth_bounds, &name)
            };
            tracing::trace!(?shaders, "host pipeline: creating");
            let made = if let Some(pair) = paired {
                match make_mesh(&pair.mesh, pair.pixel.as_deref().unwrap_or_default()) {
                    Ok(pso) => {
                        static FIRST: std::sync::Once = std::sync::Once::new();
                        FIRST.call_once(|| tracing::info!("rev9 linked mesh pipeline"));
                        Ok(pso)
                    }
                    Err(_) if super::blobs::passed_over() => return None,
                    Err(error) => {
                        tracing::warn!(%error, ?shaders, "rev9 linked mesh refused, retrying original stages");
                        make_mesh(dxil(0), dxil(1))
                    }
                }
            } else {
                make_mesh(dxil(0), dxil(1))
            };
            let pso = match made {
                Ok(pso) => pso,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
                Err(_) if super::blobs::passed_over() => return None,
                // (vodka 490597c, 2026-12-10: once more from the translation.)
                Err(e) if can_fallback => {
                    to_stock(crate::amd_speed::overhaul_fallback::Site::Mesh, &e);
                    tracing::warn!(
                        error = %e,
                        ?shaders,
                        "host mesh pipeline: refused with a shader replacement, made again from the translation"
                    );
                    host.log_messages();
                    return Self::build(shaders, Some(g), quad, fallback || replace_retry);
                }
                Err(e) => {
                    stays(crate::amd_speed::overhaul_fallback::Site::Mesh, &e);
                    tracing::warn!(error = %e, ?shaders, "host mesh pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host mesh pipeline: made");
            // Speed plan p07-s3 (`CMAC_AMD_W0_COUNTERS`, AMD only): the mesh cull proof's census.
            if crate::amd_speed::w0::on() {
                let program = bound.first().map_or("", |s| s.shader.hash.as_str());
                crate::amd_speed::translator_pipeline::mesh_cull_census(&g.rasterizer, dxil(1), program);
            }
            crate::host::name(&pso, || format!("{shaders:?}"));
            return Some(HostPipeline {
                compute: false,
                mesh: true,
                hair_resolve: false,
                rr: crate::rr::Roles::default(),
                indirect: crate::indirect::PipelineFlags::new(&bound),
                first_bind: Default::default(),
                raw: super::raw::part(false, bound.iter().map(|s| s.shader.hash.as_str())),
                pso,
                root,
                stages: bound,
                name: format!("{shaders:?}").into(),
                slots: 0,
                inputs: Vec::new().into(),
                input_ranges: [(0, 0); 32],
                rects: false,
                tile_pso: None,
                state: String::new(),
                samples: g.samples.Count.max(1),
                sample_mask: g.sample_mask,
                quad_stage: quad_stage.is_some(),
                card_name: std::sync::OnceLock::new(),
                card_family: std::sync::OnceLock::new(),
            // (2026-12-06: found at its first dispatch with rays off, crate::light.)
            light_role: std::sync::OnceLock::new(),
            });
        }

        // A pipeline the title makes for rectangles gets a geometry stage
        // that completes each one from the three vertices the vertex
        // shader made. Without it (refused here or by the host) the draws
        // fall back on what `draw` does for rectangles.
        let mut rect_gs = None;
        if g.topology.0 == RECTANGLES {
            // (The stages' code as held above: `CMAC_SHED_DXIL`, MiniXS 179d80e, with the fallback's
            // own translation, vodka 490597c; 2026-12-10.)
            let ps = dxils.get(1).and_then(|o| o.as_deref());
            let vs = dxils.first().and_then(|o| o.as_deref())?;
            match cmac_shader::emit::rect_list_gs(vs, ps) {
                Ok(gs) => rect_gs = Some(gs),
                Err(e) => tracing::warn!(error = %e, ?shaders, "rectangle geometry stage: not made, the draws fall back"),
            }
        }
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed pointer the description never releases.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            VS: code(0),
            PS: code(1),
            GS: rect_gs.as_ref().map_or(D3D12_SHADER_BYTECODE::default(), |gs| {
                D3D12_SHADER_BYTECODE {
                    pShaderBytecode: gs.as_ptr().cast(),
                    BytecodeLength: gs.len(),
                }
            }),
            BlendState: host_blend(&g.blend, &g.targets),
            SampleMask: sample_mask,
            RasterizerState: g.rasterizer,
            DepthStencilState: g.depth,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: g.inputs.as_ptr(),
                NumElements: g.inputs.len() as u32,
            },
            IBStripCutValue: g.strip_cut,
            // The console's rectangle and quad types draw as triangles on
            // the host (see `draw`).
            PrimitiveTopologyType: match g.topology.0 {
                RECTANGLES | QUADS => D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                _ => g.topology,
            },
            NumRenderTargets: g.targets.NumRenderTargets,
            RTVFormats: g.targets.RTFormats,
            DSVFormat: g.depth_format,
            SampleDesc: g.samples,
            ..Default::default()
        };
        // A pipeline with the geometry stage has a name of its own on
        // disk; the others keep theirs.
        let name = |gs: Option<&Vec<u8>>| match gs {
            Some(gs) => super::blobs::name("graphics rectangles", &root_blob, &[dxil(0), dxil(1), &gs[..]], &state),
            None => super::blobs::name("graphics", &root_blob, &[dxil(0), dxil(1)], &state),
        };
        let make = |desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, name: &str| {
            if depth_bounds {
                return graphics_depth_bounds_pipeline(&host.device, &root, desc, g.depth1(), name);
            }
            super::blobs::pipeline(
                name,
                "graphics",
                // SAFETY: the description points at live data; the cached
                // blob outlives the call.
                |cached| unsafe {
                    host.device.CreateGraphicsPipelineState(&*with_cached(desc, cached, |d, c| d.CachedPSO = c))
                },
            )
        };
        // Before the host compiles it: a crash in the driver's compiler
        // leaves this line without the "made" line after it.
        tracing::trace!(?shaders, "host pipeline: creating");
        let made = with_rect_fallback(
            rect_gs.is_some(),
            |with_gs| {
                if !with_gs {
                    desc.GS = D3D12_SHADER_BYTECODE::default();
                }
                make(&desc, &name(rect_gs.as_ref().filter(|_| with_gs)))
            },
            super::blobs::passed_over,
            || {
                tracing::warn!(?shaders, "host pipeline: refused with the rectangle geometry stage, made again without it");
                host.log_messages();
            },
        );
        let pso = match made {
            Fallback::Made(pso, with_gs) => {
                if !with_gs {
                    rect_gs = None;
                }
                pso
            }
            // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
            Fallback::PassedOver => return None,
            // (vodka 490597c, 2026-12-10: once more from the translation.)
            Fallback::Refused(e) if can_fallback => {
                to_stock(crate::amd_speed::overhaul_fallback::Site::Graphics, &e);
                tracing::warn!(
                    error = %e,
                    ?shaders,
                    "host pipeline: refused with a shader replacement, made again from the translation"
                );
                host.log_messages();
                return Self::build(shaders, Some(g), quad, fallback || replace_retry);
            }
            Fallback::Refused(e) => {
                stays(crate::amd_speed::overhaul_fallback::Site::Graphics, &e);
                tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                host.log_messages();
                return None;
            }
        };
        tracing::trace!(?shaders, "host pipeline: made");
        crate::host::name(&pso, || format!("{shaders:?}"));
        tracing::trace!(
            ?shaders,
            depth = ?g.depth,
            depth_bounds,
            dsv = g.depth_format.0,
            targets = ?&g.targets.RTFormats[..g.targets.NumRenderTargets.min(8) as usize],
            blend = ?g.blend.RenderTarget[0],
            cull = g.rasterizer.CullMode.0,
            "host pipeline: graphics state"
        );
        // 2026-12-15: adapt vodka 926b76c tiled lighting to a second, explicitly
        // keyed PSO. Keep the original root, layout checks and GS fully usable
        // for indexed and partial rectangles and driver refusals. Rev 8's
        // indirect path uses this same root but a distinct, paired VS.
        let tile_program = if g.topology.0 == RECTANGLES && !is_amd
            && (crate::rev7::tiles() || crate::rev8::tiles()) && stages.len() == 2
            && tiles::known(&stages[0].0.hash)
        {
            if rect_gs.is_none() || fallback || quad {
                tiles::decision("original GS unavailable or variant requested");
                None
            } else if !tiles::matches(bound[0].translated(), dxil(0), dxil(1)) {
                tiles::decision("vertex bindings or linked signatures changed");
                None
            } else if crate::rev8::tiles()
                && (!cmac_shader::emit::host_nvidia() || !tiles::paired(g, bound[1].translated()))
            {
                tiles::decision("paired draw needs NVIDIA and an opaque read-only pass");
                None
            } else {
                let bytes = crate::shader_replace::tile_vertex();
                if bytes.is_none() {
                    tiles::decision("missing or incompatible tile shader for the active heap");
                }
                bytes
            }
        } else { None };
        let tile_pso = if let Some(bytes) = tile_program {
            desc.GS = D3D12_SHADER_BYTECODE::default();
            desc.VS = D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
            desc.InputLayout = D3D12_INPUT_LAYOUT_DESC::default();
            let id = super::blobs::name("cmac direct tiles v1", &root_blob, &[bytes, dxil(1)], &state);
            // 2026-12-15: preserve the primary discovery record on success,
            // a warm disk hit, or driver rejection of this extra PSO.
            super::blobs::secondary(|| match make(&desc, &id) {
                Ok(p) => {
                    if crate::rev8::tiles() {
                        tiles::decision("paired pipeline ready");
                    }
                    Some(p)
                }
                Err(e) => {
                    if !super::blobs::passed_over() {
                        tracing::warn!(error = %e, "rev7 tile variant refused, keeping rectangle geometry");
                    }
                    None
                }
            })
        } else { None };
        let (inputs, input_ranges) = input_layout(g.elements());
        Some(HostPipeline {
            compute: false,
            mesh: false,
            hair_resolve: false,
            rr: crate::rr::Roles::default(),
            indirect: crate::indirect::PipelineFlags::new(&bound),
            first_bind: Default::default(),
            raw: super::raw::part(false, bound.iter().map(|s| s.shader.hash.as_str())),
            pso,
            root,
            stages: bound,
            name: format!("{shaders:?}").into(),
            slots: g.slots(),
            inputs,
            input_ranges,
            rects: rect_gs.is_some(),
            tile_pso,
            samples: g.samples.Count.max(1),
            sample_mask: g.sample_mask,
            quad_stage: quad_stage.is_some(),
            card_name: std::sync::OnceLock::new(),
            card_family: std::sync::OnceLock::new(),
            // (2026-12-06: found at its first dispatch with rays off, crate::light.)
            light_role: std::sync::OnceLock::new(),
            state: {
                let (d, r, b) = (&g.depth, &g.rasterizer, &g.blend.RenderTarget[0]);
                let face = |f: &D3D12_DEPTH_STENCILOP_DESC| {
                    format!(
                        "fail {} depth-fail {} pass {} func {}",
                        f.StencilFailOp.0, f.StencilDepthFailOp.0, f.StencilPassOp.0, f.StencilFunc.0
                    )
                };
                let bounds = if depth_bounds { " bounds true" } else { "" };
                format!(
                    "depth {} write {} func {}{bounds}; stencil {} read {:#x} write {:#x} front [{}] back [{}]; cull {} front-ccw {}; blend {} src {} dst {} op {} mask {:#x}",
                    d.DepthEnable.as_bool(),
                    d.DepthWriteMask.0,
                    d.DepthFunc.0,
                    d.StencilEnable.as_bool(),
                    d.StencilReadMask,
                    d.StencilWriteMask,
                    face(&d.FrontFace),
                    face(&d.BackFace),
                    r.CullMode.0,
                    r.FrontCounterClockwise.as_bool(),
                    b.BlendEnable.as_bool(),
                    b.SrcBlend.0,
                    b.DestBlend.0,
                    b.BlendOp.0,
                    b.RenderTargetWriteMask
                )
            },
        })
    }
}

/// The host's cached pipeline in `cached` (none: an empty one), as a
/// description or a stream gives it at creation (`pipeline::blobs`).
fn cached_pso(cached: Option<&[u8]>) -> D3D12_CACHED_PIPELINE_STATE {
    cached.map_or(D3D12_CACHED_PIPELINE_STATE::default(), |bytes| D3D12_CACHED_PIPELINE_STATE {
        pCachedBlob: bytes.as_ptr().cast(),
        CachedBlobSizeInBytes: bytes.len(),
    })
}

/// A copy of `desc` with `cached` set in it by `set` (`pipeline::blobs`).
/// Bit for bit, and never dropped: the description's root signature is a
/// borrowed pointer that neither copy releases.
fn with_cached<D>(
    desc: &D,
    cached: Option<&[u8]>,
    set: impl FnOnce(&mut D, D3D12_CACHED_PIPELINE_STATE),
) -> std::mem::ManuallyDrop<D> {
    // SAFETY: a plain description; the copy is never dropped (above).
    let mut copy = std::mem::ManuallyDrop::new(unsafe { std::ptr::read(desc) });
    set(&mut copy, cached_pso(cached));
    copy
}

/// A stream subobject: its type, then its description, pointer-aligned.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

fn stream_pipeline<S>(
    device: &ID3D12Device,
    stream: &mut S,
    name: &str,
    kind: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    /// The stream with a cached pipeline after its subobjects
    /// (`pipeline::blobs`).
    #[repr(C)]
    struct Cached<S> {
        stream: std::mem::ManuallyDrop<S>,
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<S>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(stream).cast(),
    };
    let cast;
    let device = match device2(device) {
        Some(device) => device,
        None => {
            cast = device.cast::<ID3D12Device2>()?;
            &cast
        }
    };
    super::blobs::pipeline(
        name,
        kind,
        |cached| match cached {
            // SAFETY: the stream holds whole subobjects pointing at live data.
            None => unsafe { device.CreatePipelineState(&desc) },
            Some(_) => {
                let mut with = Cached {
                    // SAFETY: subobjects of plain data and borrowed
                    // pointers, copied bit for bit and never dropped.
                    stream: std::mem::ManuallyDrop::new(unsafe { std::ptr::read(&*stream) }),
                    cached: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO, cached_pso(cached)),
                };
                let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                    SizeInBytes: size_of::<Cached<S>>(),
                    pPipelineStateSubobjectStream: std::ptr::from_mut(&mut with).cast(),
                };
                // SAFETY: as above; the cached blob outlives the call.
                unsafe { device.CreatePipelineState(&desc) }
            }
        },
    )
}

/// The host device's `ID3D12Device2`, asked of it once rather than at each
/// stream pipeline (mesh pipelines and those with the depth bounds test).
/// Shared between threads: D3D12 devices are free-threaded (as `make`'s
/// `Pending` relies on), and the binding marks the interface `Send + Sync`.
struct Device2(ID3D12Device2);

/// The `ID3D12Device2` of `device` if it is the device the first stream
/// pipeline was made on and has one; `None` for any other (a test's second
/// device), whose caller asks it afresh. The kept interface holds a
/// reference on that device, so its address is never reused by another.
fn device2(device: &ID3D12Device) -> Option<&'static ID3D12Device2> {
    use windows::core::Interface;
    static DEVICE2: OnceLock<(usize, Option<Device2>)> = OnceLock::new();
    let raw = device.as_raw() as usize;
    let (saved, device2) = DEVICE2.get_or_init(|| (raw, device.cast::<ID3D12Device2>().ok().map(Device2)));
    if *saved == raw { device2.as_ref().map(|d| &d.0) } else { None }
}

/// A graphics pipeline enabling the depth bounds test: `D3D12_GRAPHICS_PIPELINE_STATE_DESC`
/// has no field for `DepthBoundsTestEnable`, so it is created and loaded as a
/// pipeline-state stream with `DEPTH_STENCIL1`.
fn graphics_depth_bounds_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    d: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC1,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        vs: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
        input: Sub<D3D12_INPUT_LAYOUT_DESC>,
        strip_cut: Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    #[repr(C)]
    struct StreamGs {
        base: Stream,
        gs: Sub<D3D12_SHADER_BYTECODE>,
    }
    let targets = D3D12_RT_FORMAT_ARRAY {
        RTFormats: d.RTVFormats,
        NumRenderTargets: d.NumRenderTargets,
    };
    let base = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, d.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, d.PS),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, d.BlendState),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, d.SampleMask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, d.RasterizerState),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, d.InputLayout),
        strip_cut: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE, d.IBStripCutValue),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, d.PrimitiveTopologyType),
        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, targets),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, d.DSVFormat),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, d.SampleDesc),
    };
    if d.GS.pShaderBytecode.is_null() {
        let mut stream = base;
        stream_pipeline(device, &mut stream, name, "graphics")
    } else {
        let mut stream = StreamGs {
            base,
            gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, d.GS),
        };
        stream_pipeline(device, &mut stream, name, "graphics")
    }
}

/// A mesh pipeline from the title's graphics state: the pipeline-state
/// stream form (no input layout).
///
/// The stream names a triangle topology, which D3D12 does not need for a
/// mesh shader but the debug layer wants to agree with the shader (1323).
/// The translation makes triangle mesh shaders only (`mesh_prologue`
/// refuses others).
// Eight parts, each its own thing (2026-12-07, for the code checker).
#[allow(clippy::too_many_arguments)]
fn mesh_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ms: D3D12_SHADER_BYTECODE,
    ps: D3D12_SHADER_BYTECODE,
    g: &GraphicsState,
    sample_mask: u32,
    depth_bounds: bool,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream<D> {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    }
    let build = |depth: Sub<_>| {
        let mut stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth,
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, &mut stream, name, "mesh")
    };
    if depth_bounds {
        let mut stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, g.depth1()),
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, &mut stream, name, "mesh")
    } else {
        build(Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, g.depth))
    }
}

/// The bytes of a stage's shader code, borrowed from what the creation
/// holds of it (none for an absent stage): what [`HostPipeline::new`]'s
/// `code` points the description at. (From the held bytes, not from the
/// translation's `host.dxil`, since `CMAC_SHED_DXIL`: MiniXS 179d80e,
/// 2026-12-10.)
fn code_slice(dxil: Option<&[u8]>) -> &[u8] {
    dxil.unwrap_or(&[])
}

/// Root-descriptor flags for a non-tabled root parameter:
/// - Provably read-only layer metadata root SRVs (`SLOT_STRIDES`, `SLOT_SHIFTS`)
///   use `DATA_STATIC_WHILE_SET_AT_EXECUTE` (their entries cannot mutate while an
///   executing command list reads them without racing the descriptor heap itself),
///   letting drivers (notably AMD `amdxc64`) cache metadata loads in scalar cache
///   without volatile coherence overhead.
/// - Title root CBVs (`D3D12_ROOT_PARAMETER_TYPE_CBV`) stay `DATA_VOLATILE`
///   because 256B-aligned title CBVs can bind GPU-owned `shadow.buffer` memory
///   written by compute/copies while graphics root CBVs stay bound across `Sent`
///   deduplication.
/// - `SLOT_MEMORY` stays `DATA_VOLATILE` because `memory.rs` mutates the shared
///   CPU-mapped directory buffer concurrently while earlier lists run.
/// - Title root SRVs, ray-tracing TLAS SRVs (`SLOT_RTAS + k`), and all UAVs
///   stay `DATA_VOLATILE`.
fn root_descriptor_flags(
    kind: D3D12_ROOT_PARAMETER_TYPE,
    slot: u8,
) -> D3D12_ROOT_DESCRIPTOR_FLAGS {
    match kind {
        D3D12_ROOT_PARAMETER_TYPE_SRV
            if matches!(
                slot,
                cmac_shader::emit::SLOT_STRIDES | cmac_shader::emit::SLOT_SHIFTS
            ) =>
        {
            D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE
        }
        _ => D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
    }
}

/// 2026-12-18. `CMAC_STATIC_RANGES=1` (off unless set): a root signature says of the
/// data a stage only reads that it is static while set at execute, as vodka 0.7.7's
/// does (skuza-oss/vodka, GPL-3.0-or-later, 6a4f304, `larp-gpu` `pipeline/host.rs`,
/// whose comment names the card's cached loads of uniform data), under vodka's own
/// conditions and none looser: the range of the table lists (`t<SLOT_TABLES>`), every
/// root constant view, and the title's root views and the raw root views of tables'
/// buffers where no stage of the pipeline stores to buffer memory ([`static_data`]).
/// What stays as it was: the tables of strides and of shifts (static already), the
/// directory of title memory by address (written while earlier lists run), ray
/// tracing's structures (vodka calls them static and sends them again after a build;
/// here they stay volatile), every unordered-access view, every sampler, and the
/// promoted views' tables.
///
/// The signature changes, so a pipeline's blob has another name with the switch on
/// (`super::blobs::name` hashes the signature) and the warm manifest another identity
/// (the switch is in its environment); no shader is translated again and no key of
/// `crate::shader_cache` moves.
pub(crate) fn static_ranges() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("CMAC_STATIC_RANGES").is_some_and(|v| v == "1");
        if on {
            tracing::info!("CMAC_STATIC_RANGES: the data of table lists, root constant views and unwritten root views is called static while set");
        }
        on
    })
}

/// 2026-12-18, [`static_ranges`]. Calls static while set at execute the data of the root
/// views among `params` (a stage's own, the first of them root parameter `first`) that
/// vodka 0.7.7 calls so: every constant view; every shader resource view but the layer's
/// own tables and ray tracing's structures, unless a stage of the pipeline stores to
/// buffer memory (`stores`). Returns those parameters and the table lists' (whose range
/// is flagged where it is made), a bit each: `Stage::static_params`.
fn static_data(params: &mut [D3D12_ROOT_PARAMETER1], first: usize, stores: bool) -> u64 {
    use cmac_shader::emit::{SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, sites};
    let mut mask = 0u64;
    for (n, p) in params.iter_mut().enumerate() {
        let bit = 1u64.checked_shl((first + n) as u32).unwrap_or(0);
        match p.ParameterType {
            D3D12_ROOT_PARAMETER_TYPE_CBV | D3D12_ROOT_PARAMETER_TYPE_SRV => {
                // SAFETY: a root view's parameter holds a root descriptor.
                let view = unsafe { p.Anonymous.Descriptor };
                let ours = u8::try_from(view.ShaderRegister)
                    .is_ok_and(|s| matches!(s, SLOT_MEMORY | SLOT_SHIFTS | SLOT_STRIDES) || sites::is_rtas_slot(s));
                if p.ParameterType == D3D12_ROOT_PARAMETER_TYPE_CBV || !(ours || stores) {
                    p.Anonymous = D3D12_ROOT_PARAMETER1_0 {
                        Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                            Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE,
                            ..view
                        },
                    };
                    mask |= bit;
                }
            }
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                // SAFETY: a table's parameter holds a table; its one range is alive
                // (boxed, until the signature is made) or the pointer is null.
                let range = unsafe { p.Anonymous.DescriptorTable.pDescriptorRanges.as_ref() };
                if range.is_some_and(|r| {
                    r.RangeType == D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                        && r.RegisterSpace == ROOT_CBV_SPACE
                        && r.BaseShaderRegister == u32::from(SLOT_TABLES)
                }) {
                    mask |= bit;
                }
            }
            _ => {}
        }
    }
    mask
}

#[cfg(test)]
#[test]
fn static_data_is_called_so_under_vodkas_conditions_alone() {
    use cmac_shader::emit::{SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, sites};
    const STATIC: D3D12_ROOT_DESCRIPTOR_FLAGS = D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE;
    const VOLATILE: D3D12_ROOT_DESCRIPTOR_FLAGS = D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE;
    let view = |kind, slot: u8| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: u32::from(slot),
                RegisterSpace: ROOT_CBV_SPACE,
                Flags: root_descriptor_flags(kind, slot),
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let range = |kind, slot: u8| {
        Box::new(D3D12_DESCRIPTOR_RANGE1 {
            RangeType: kind,
            NumDescriptors: 1,
            BaseShaderRegister: u32::from(slot),
            RegisterSpace: ROOT_CBV_SPACE,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
            OffsetInDescriptorsFromTableStart: 0,
        })
    };
    let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SLOT_TABLES), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 3)];
    let table = |n: usize| D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &*ranges[n] },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let made = || {
        vec![
            view(D3D12_ROOT_PARAMETER_TYPE_CBV, 0),
            view(D3D12_ROOT_PARAMETER_TYPE_CBV, cmac_shader::emit::PROMOTED_CBV_BASE),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, 5),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, cmac_shader::emit::PROMOTED_SRV_BASE),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_MEMORY),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_STRIDES),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, SLOT_SHIFTS),
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, sites::SLOT_RTAS),
            view(D3D12_ROOT_PARAMETER_TYPE_UAV, 2),
            table(0),
            table(1),
        ]
    };
    let flags = |params: &[D3D12_ROOT_PARAMETER1]| -> Vec<_> {
        // SAFETY: each of the first nine is a root view's parameter.
        params[..9].iter().map(|p| unsafe { p.Anonymous.Descriptor.Flags }).collect()
    };
    let before = flags(&made());
    // No stage stores: the constant views, the title's view, the raw view of a table's
    // buffer and the table lists, the stage's first parameter being the signature's third.
    let mut params = made();
    assert_eq!(static_data(&mut params, 2, false), (0b1111 | 1 << 9) << 2);
    assert_eq!(flags(&params), [STATIC, STATIC, STATIC, STATIC, VOLATILE, STATIC, STATIC, VOLATILE, VOLATILE]);
    // A stage stores: the constant views and the table lists alone.
    let mut params = made();
    assert_eq!(static_data(&mut params, 0, true), 0b11 | 1 << 9);
    assert_eq!(flags(&params), [STATIC, STATIC, VOLATILE, VOLATILE, VOLATILE, STATIC, STATIC, VOLATILE, VOLATILE]);
    // What the layer's own tables were called before is what they are called still.
    assert_eq!([before[4], before[5], before[6], before[7]], [VOLATILE, STATIC, STATIC, VOLATILE]);
    // A parameter past the 64th has no bit and wraps onto none.
    assert_eq!(static_data(&mut made(), 64, false), 0);
}

/// 2026-12-18. Pushes the root parameters of a stage's promoted views
/// (`cmac_shader::emit::Promoted`) onto `params`: with `constants`, a root
/// constant buffer view for each constant view (a replacement's promoted
/// form: those of a translation are among its root views already); a root
/// descriptor table of one view for each table view, its range the one
/// register in the promoted tables' space, volatile as the tables of the
/// title's root unordered-access views are. Returns where a bind finds
/// each: `Stage::promoted_cbvs` and `Stage::promoted_tables`, the raw views
/// numbered for the shifts dword in the order `Promoted` has them.
/// (2026-12-18, `CMAC_PROMOTE_BUNDLE`: last, one table for the views of the
/// stage's bundle, its range their registers from the lowest to the highest:
/// [`PromotedBundle`].)
// Boxed so each range keeps its address while the vector grows: the parameters point at them.
#[allow(clippy::vec_box, clippy::type_complexity)]
fn promoted_params(
    promoted: &cmac_shader::emit::Promoted,
    constants: bool,
    visibility: D3D12_SHADER_VISIBILITY,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
) -> (Vec<(u8, u32, u32)>, Vec<(u8, u32, u32, u8)>, Option<PromotedBundle>) {
    let bundled = |shape: u8| shape & cmac_shader::emit::PROMOTED_BUNDLED != 0;
    let mut cbvs = Vec::new();
    for &(register, table, entry) in promoted.cbvs.iter().filter(|_| constants) {
        cbvs.push((table, entry, params.len() as u32));
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: u32::from(register),
                    RegisterSpace: ROOT_CBV_SPACE,
                    Flags: root_descriptor_flags(D3D12_ROOT_PARAMETER_TYPE_CBV, register),
                },
            },
            ShaderVisibility: visibility,
        });
    }
    let mut tables = Vec::new();
    let mut raw_views = 0u8;
    for (views, uav) in [(&promoted.table_srvs, false), (&promoted.table_uavs, true)] {
        for &(register, table, entry, shape) in views {
            // (The bundle's views have their one table below.)
            if !uav && bundled(shape) {
                continue;
            }
            ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                RangeType: if uav { D3D12_DESCRIPTOR_RANGE_TYPE_UAV } else { D3D12_DESCRIPTOR_RANGE_TYPE_SRV },
                NumDescriptors: 1,
                BaseShaderRegister: u32::from(register),
                RegisterSpace: cmac_shader::emit::PROMOTED_TABLE_SPACE,
                Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                OffsetInDescriptorsFromTableStart: 0,
            }));
            // (The box does not move when the vector grows.)
            let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last().expect("pushed just now");
            let shift = if shape == cmac_shader::emit::PROMOTED_SHAPE_RAW && raw_views < 16 {
                raw_views += 1;
                raw_views - 1
            } else {
                0xFF
            };
            tables.push((table, entry, params.len() as u32, shift));
            params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
                },
                ShaderVisibility: visibility,
            });
        }
    }
    let registers = || promoted.table_srvs.iter().filter(|v| bundled(v.3)).map(|v| v.0);
    let bundle = registers().min().zip(registers().max()).map(|(low, high)| {
        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: u32::from(high - low) + 1,
            BaseShaderRegister: u32::from(low),
            RegisterSpace: cmac_shader::emit::PROMOTED_TABLE_SPACE,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
            OffsetInDescriptorsFromTableStart: 0,
        }));
        // (The box does not move when the vector grows.)
        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last().expect("pushed just now");
        let views = promoted
            .table_srvs
            .iter()
            .filter(|v| bundled(v.3))
            .map(|&(register, table, entry, _)| (table, entry, register - low, 0xFF))
            .collect();
        let bundle = PromotedBundle { param: params.len() as u32, count: high - low + 1, views };
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
            },
            ShaderVisibility: visibility,
        });
        bundle
    });
    (cbvs, tables, bundle)
}

/// 2026-12-18. A stage's bundle (`CMAC_PROMOTE_BUNDLE`; the views of
/// `cmac_shader::emit::Promoted::table_srvs` with
/// `cmac_shader::emit::PROMOTED_BUNDLED` in their shape): one root descriptor
/// table of `count` shader resource views in registers in a row. The bind
/// points it at a run of view slots that holds, at each view's place in the
/// row, a copy of the view the stage's list has for its entry
/// (`crate::draw`'s `promoted`). From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) as at v0.7.7, its `BundlePlan`, after @frizzynero's
/// Whiskey v0.1.1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromotedBundle {
    /// Our root parameter.
    pub(crate) param: u32,
    /// The views of the table: its registers, with those between them that no
    /// view of the stage has (the null view's).
    pub(crate) count: u8,
    /// Each view: the title's table root parameter, the entry in that table,
    /// its place in the row, and (2026-12-18) for a raw buffer view of a
    /// stage vodka 0.7.7's translator made its place in the stage's shifts
    /// dword, else `0xFF`.
    pub(crate) views: Vec<(u8, u32, u8, u8)>,
}

/// 2026-12-18. Whether a stage's translation has bindings promoted out of
/// its tables: what a pipeline past the root signature's size gives up
/// ([`goes_lean`]). A stage vodka 0.7.7's translator made may have sampler
/// tables alone (`crate::vodka077::More::samplers`).
fn has_promotions(t: &Translated) -> bool {
    !t.host.promoted.is_empty()
        || t.vodka.as_ref().is_some_and(|more| !more.samplers.is_empty())
        // (2026-12-22: and one of LMB's translator says its own, `crate::lmb081::More`.)
        || t.lmb.as_ref().is_some_and(|more| more.promotes())
}

/// 2026-12-22. What [`lmb_params`] laid out: where a bind finds the stage's
/// constant views (as `Stage::promoted_cbvs`), its table of shader resource
/// views, its table of unordered-access views and the tables whose lists it
/// reads as constants (`Stage::flat_tables`).
struct LmbParams {
    cbvs: Vec<(u8, u32, u32, u8, u32)>,
    bundle: Option<PromotedBundle>,
    uav_bundle: Option<PromotedBundle>,
    flat: Vec<(u8, u32)>,
}

/// 2026-12-22. The root parameters of the bindings LMB v0.8.1's translator
/// gave a stage out of the title's tables (`CMAC_SHADER_TRANSLATOR=lmb081`,
/// `crate::lmb081::More`), in the spaces its code names them in (LARP More
/// Better, GPL-3.0-or-later, 82a3657, `larp-gpu`'s `pipeline/host.rs`): a root
/// constant buffer view for each constant view; one table for all its shader
/// resource views and one for its unordered-access views, each from register 0
/// to the highest, a register none has the null view's; and a root constant
/// buffer view for each table whose list it reads as constants. `rows`: the
/// stage's code adds the constant views' rows (four bits a register), so one may
/// be bound below its bytes. Everything volatile, as this tree's.
// Boxed so each range keeps its address while the vector grows: the parameters point at them.
#[allow(clippy::vec_box)]
fn lmb_params(
    more: &crate::lmb081::More,
    rows: bool,
    visibility: D3D12_SHADER_VISIBILITY,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
) -> LmbParams {
    use crate::lmb081::{FLAT_TABLE_SPACE, PROMO_CBV_SPACE, STATIC_VIEW_SPACE};
    let constants = |params: &mut Vec<D3D12_ROOT_PARAMETER1>, register: u8, space: u32| {
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: u32::from(register),
                    RegisterSpace: space,
                    Flags: root_descriptor_flags(D3D12_ROOT_PARAMETER_TYPE_CBV, register),
                },
            },
            ShaderVisibility: visibility,
        });
        params.len() as u32 - 1
    };
    let cbvs = more
        .cbvs
        .iter()
        .map(|&(register, table, entry, end)| {
            let param = constants(params, register, PROMO_CBV_SPACE);
            // (Eight views' rows in the one dword; and the end of the code's reads, all at
            // offsets fixed in it, for `CMAC_PROMOTED_CBV_BOUNDS`.)
            let number = if rows && register < 8 { register } else { 0xFF };
            let end = if crate::shader_cache::promoted_cbv_bounds() { end } else { 0 };
            (table, entry, param, number, end)
        })
        .collect();
    let mut row = |kind: D3D12_DESCRIPTOR_RANGE_TYPE, views: &[(u8, u8, u32)]| {
        let count = views.iter().map(|v| v.0).max()?.checked_add(1)?;
        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
            RangeType: kind,
            NumDescriptors: u32::from(count),
            BaseShaderRegister: 0,
            RegisterSpace: STATIC_VIEW_SPACE,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
            OffsetInDescriptorsFromTableStart: 0,
        }));
        // (The box does not move when the vector grows.)
        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
            },
            ShaderVisibility: visibility,
        });
        // (A raw view's shift is in its own list word, which the code reads: none among the
        // stage's shifts.)
        let views = views.iter().map(|&(register, table, entry)| (table, entry, register, 0xFF)).collect();
        Some(PromotedBundle { param: params.len() as u32 - 1, count, views })
    };
    let bundle = row(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, &more.srvs);
    let uav_bundle = row(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, &more.uavs);
    let flat = more.flat.iter().map(|&(table, _)| (table, constants(params, table, FLAT_TABLE_SPACE))).collect();
    LmbParams { cbvs, bundle, uav_bundle, flat }
}

// 2026-12-22. A stage of LMB's translator: its constant views, its two tables of views, then
// the tables read as constants, each in the space its code names it in; two DWORDs a root view
// and one a table.
#[cfg(test)]
#[test]
fn a_stage_of_lmbs_translator_is_laid_out_in_the_spaces_its_code_names() {
    let more = crate::lmb081::More {
        cbvs: vec![(0, 1, 4, 96), (3, 2, 0, 4096)],
        srvs: vec![(0, 1, 7), (2, 3, 1)],
        uavs: vec![(1, 1, 9)],
        flat: vec![(1, 12), (3, 2)],
    };
    let (mut params, mut ranges) = (vec![], vec![]);
    let laid = lmb_params(&more, true, D3D12_SHADER_VISIBILITY_ALL, &mut params, &mut ranges);
    assert_eq!(laid.cbvs, [(1, 4, 0, 0, 96), (2, 0, 1, 3, 4096)]);
    let bundle = laid.bundle.expect("a table of shader resource views");
    assert_eq!((bundle.param, bundle.count, &bundle.views[..]), (2, 3, &[(1, 7, 0, 0xFF), (3, 1, 2, 0xFF)][..]));
    let uavs = laid.uav_bundle.expect("a table of unordered-access views");
    assert_eq!((uavs.param, uavs.count, &uavs.views[..]), (3, 2, &[(1, 9, 1, 0xFF)][..]));
    assert_eq!(laid.flat, [(1, 4), (3, 5)]);
    assert_eq!(root_cost(&params).0, 2 * 4 + 2);
    let root = |n: usize| {
        assert_eq!(params[n].ParameterType, D3D12_ROOT_PARAMETER_TYPE_CBV);
        // SAFETY: a root constant buffer view's parameter.
        let view = unsafe { params[n].Anonymous.Descriptor };
        (view.ShaderRegister, view.RegisterSpace)
    };
    assert_eq!([root(0), root(1), root(4), root(5)], [(0, 2), (3, 2), (1, 3), (3, 3)]);
    let kinds: Vec<_> = ranges.iter().map(|r| (r.RangeType, r.BaseShaderRegister, r.NumDescriptors, r.RegisterSpace)).collect();
    assert_eq!(kinds, [(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0, 3, 4), (D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 0, 2, 4)]);
    // Without the rows' dword no view is bound below its bytes; nothing promoted, no parameter.
    let (mut params, mut ranges) = (vec![], vec![]);
    let laid = lmb_params(&more, false, D3D12_SHADER_VISIBILITY_ALL, &mut params, &mut ranges);
    assert!(laid.cbvs.iter().all(|c| c.3 == 0xFF));
    let (mut params, mut ranges) = (vec![], vec![]);
    let laid = lmb_params(&Default::default(), true, D3D12_SHADER_VISIBILITY_ALL, &mut params, &mut ranges);
    assert!(params.is_empty() && ranges.is_empty() && laid.bundle.is_none() && laid.uav_bundle.is_none());
}

/// 2026-12-18. What [`vodka_params`] laid out: where a bind finds the
/// stage's table views (`Stage::promoted_tables`), its bundle of shader
/// resource views, its bundle of unordered-access views and its sampler
/// tables (`Stage::promoted_samplers`).
struct VodkaParams {
    tables: Vec<(u8, u32, u32, u8)>,
    bundle: Option<PromotedBundle>,
    uav_bundle: Option<PromotedBundle>,
    samplers: Vec<(u8, u32, u8, u32)>,
}

/// 2026-12-18. [`promoted_params`] for a stage vodka 0.7.7's translator
/// made (`CMAC_SHADER_TRANSLATOR=vodka077`), whose code names its bindings as
/// vodka's layer lays them out (skuza-oss/vodka, GPL-3.0-or-later, 6a4f304,
/// `larp-gpu`'s `pipeline/host.rs`, after @frizzynero's Whiskey v0.1.1), in
/// that order: a table of one view for each shader resource view outside the
/// bundle; one table for the bundle, the last `more.bundle` of them, its
/// range their registers from the lowest to the highest; one table of
/// samplers for each sampler table; and for the unordered-access views a
/// table of one view where there is one, one table over their registers
/// where there are more. A raw buffer view's place in the shifts dword is
/// 15 less its register, for an unordered-access view less
/// `more.raw_uav_shift_base` too. The ranges are volatile, as this tree's.
// Boxed so each range keeps its address while the vector grows: the parameters point at them.
#[allow(clippy::vec_box)]
fn vodka_params(
    promoted: &cmac_shader::emit::Promoted,
    more: &crate::vodka077::More,
    visibility: D3D12_SHADER_VISIBILITY,
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
) -> VodkaParams {
    const RAW: u8 = 11;
    // One root descriptor table of one range: its root parameter. (A sampler range has no
    // data to be volatile.)
    let mut table = |kind: D3D12_DESCRIPTOR_RANGE_TYPE, first: u8, count: u8| {
        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
            RangeType: kind,
            NumDescriptors: u32::from(count),
            BaseShaderRegister: u32::from(first),
            RegisterSpace: cmac_shader::emit::PROMOTED_TABLE_SPACE,
            Flags: if kind == D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER {
                D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
            } else {
                D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE
            },
            OffsetInDescriptorsFromTableStart: 0,
        }));
        // (The box does not move when the vector grows.)
        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last().expect("pushed just now");
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
            },
            ShaderVisibility: visibility,
        });
        params.len() as u32 - 1
    };
    // One table over the registers of `shared`, each view at its place in the row.
    fn row(
        table: &mut dyn FnMut(D3D12_DESCRIPTOR_RANGE_TYPE, u8, u8) -> u32,
        kind: D3D12_DESCRIPTOR_RANGE_TYPE,
        shared: &[(u8, u8, u32, u8)],
        shift: &dyn Fn(u8, u8) -> u8,
    ) -> Option<PromotedBundle> {
        let low = shared.iter().map(|v| v.0).min()?;
        let count = shared.iter().map(|v| v.0).max()?.checked_sub(low)?.checked_add(1)?;
        let param = table(kind, low, count);
        let views = shared
            .iter()
            .map(|&(register, slot, entry, shape)| (slot, entry, register - low, shift(register, shape)))
            .collect();
        Some(PromotedBundle { param, count, views })
    }
    let srv_shift = |register: u8, shape: u8| if shape == RAW { 15u8.saturating_sub(register) } else { 0xFF };
    let uav_shift = |register: u8, shape: u8| {
        if shape & 0x3F == RAW { 15u8.saturating_sub(more.raw_uav_shift_base).saturating_sub(register) } else { 0xFF }
    };
    let bundled = match usize::from(more.bundle).min(promoted.table_srvs.len()) {
        n if n >= 2 => n,
        _ => 0,
    };
    let (own, shared) = promoted.table_srvs.split_at(promoted.table_srvs.len() - bundled);
    let mut tables = Vec::new();
    for &(register, slot, entry, shape) in own {
        let param = table(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, register, 1);
        tables.push((slot, entry, param, srv_shift(register, shape)));
    }
    let bundle = row(&mut table, D3D12_DESCRIPTOR_RANGE_TYPE_SRV, shared, &srv_shift);
    let mut samplers = Vec::new();
    for &(register, slot, first, count) in &more.samplers {
        let param = table(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, register, count);
        samplers.push((slot, first, count, param));
    }
    let uav_bundle = match promoted.table_uavs.as_slice() {
        [] => None,
        [one] => {
            let (register, slot, entry, shape) = *one;
            let param = table(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, register, 1);
            tables.push((slot, entry, param, uav_shift(register, shape)));
            None
        }
        several => row(&mut table, D3D12_DESCRIPTOR_RANGE_TYPE_UAV, several, &uav_shift),
    };
    VodkaParams { tables, bundle, uav_bundle, samplers }
}

// 2026-12-18. A stage of vodka 0.7.7's translator: its own tables, then the bundle (the last
// views of the list), then the sampler tables, then the unordered-access views; a raw view's
// place in the shifts dword counts down from 15 by its register.
#[cfg(test)]
#[test]
fn a_stage_of_vodkas_translator_is_laid_out_as_vodkas_layer_lays_it_out() {
    let promoted = cmac_shader::emit::Promoted {
        table_srvs: vec![(0, 1, 4, 11), (1, 1, 6, 2), (2, 0, 3, 2), (3, 0, 9, 11), (5, 2, 1, 0x82)],
        table_uavs: vec![(0, 1, 8, 2), (2, 1, 9, 11)],
        ..Default::default()
    };
    let more = crate::vodka077::More {
        bundle: 3,
        samplers: vec![(4, 3, 2, 5)],
        raw_uav_shift_base: 4,
        packed_shifts: true,
        mesh_reduced: false,
    };
    let (mut params, mut ranges) = (vec![], vec![]);
    let laid = vodka_params(&promoted, &more, D3D12_SHADER_VISIBILITY_PIXEL, &mut params, &mut ranges);
    assert_eq!(laid.tables, [(1, 4, 0, 15), (1, 6, 1, 0xFF)]);
    let bundle = laid.bundle.expect("a bundle");
    assert_eq!((bundle.param, bundle.count), (2, 4));
    assert_eq!(bundle.views, [(0, 3, 0, 0xFF), (0, 9, 1, 12), (2, 1, 3, 0xFF)]);
    assert_eq!(laid.samplers, [(3, 2, 5, 3)]);
    let uavs = laid.uav_bundle.expect("a bundle of unordered-access views");
    assert_eq!((uavs.param, uavs.count), (4, 3));
    assert_eq!(uavs.views, [(1, 8, 0, 0xFF), (1, 9, 2, 9)]);
    assert_eq!(params.len(), 5);
    assert_eq!(root_cost(&params).0, 5, "a DWORD a table");
    let kinds: Vec<_> = ranges.iter().map(|r| (r.RangeType, r.BaseShaderRegister, r.NumDescriptors)).collect();
    assert_eq!(
        kinds,
        [
            (D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0, 1),
            (D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 1, 1),
            (D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 2, 4),
            (D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, 4, 5),
            (D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 0, 3),
        ]
    );
    assert!(ranges.iter().all(|r| r.RegisterSpace == cmac_shader::emit::PROMOTED_TABLE_SPACE));
    // One unordered-access view: a table of its own among the others, no bundle; and a
    // bundle of fewer than two is none.
    let promoted = cmac_shader::emit::Promoted { table_srvs: vec![(0, 1, 4, 2)], table_uavs: vec![(1, 1, 9, 11)], ..Default::default() };
    let more = crate::vodka077::More { bundle: 1, raw_uav_shift_base: 2, ..Default::default() };
    let (mut params, mut ranges) = (vec![], vec![]);
    let laid = vodka_params(&promoted, &more, D3D12_SHADER_VISIBILITY_ALL, &mut params, &mut ranges);
    assert_eq!(laid.tables, [(1, 4, 0, 0xFF), (1, 9, 1, 12)]);
    assert!(laid.bundle.is_none() && laid.uav_bundle.is_none() && laid.samplers.is_empty());
}
// 2026-12-18. The views of a stage's bundle have one table between them, after the tables
// of one view: its range their registers from the lowest to the highest, each view at its
// register's place in the row; a DWORD for all of them. With no view of a bundle there is
// none.
#[cfg(test)]
#[test]
fn a_bundles_views_share_one_table_after_the_tables_of_one_view() {
    let b = cmac_shader::emit::PROMOTED_BUNDLED;
    let promoted = cmac_shader::emit::Promoted {
        table_srvs: vec![(0, 1, 5, 2), (1, 1, 2, 2 | b), (2, 0, 7, 4 | b), (4, 1, 9, 2 | b)],
        ..Default::default()
    };
    let (mut params, mut ranges) = (Vec::new(), Vec::new());
    let (cbvs, tables, bundle) = promoted_params(&promoted, false, D3D12_SHADER_VISIBILITY_PIXEL, &mut params, &mut ranges);
    assert!(cbvs.is_empty());
    assert_eq!(tables, [(1, 5, 0, 0xFF)]);
    let bundle = bundle.expect("a bundle");
    assert_eq!((bundle.param, bundle.count), (1, 4));
    assert_eq!(bundle.views, [(1, 2, 0, 0xFF), (0, 7, 1, 0xFF), (1, 9, 3, 0xFF)]);
    assert_eq!(params.len(), 2);
    assert_eq!(root_cost(&params).0, 2);
    assert_eq!(root_cost(&params).0, cmac_shader::emit::table_view_dwords(&promoted));
    let range = &ranges[1];
    assert_eq!(range.RangeType, D3D12_DESCRIPTOR_RANGE_TYPE_SRV);
    assert_eq!((range.NumDescriptors, range.BaseShaderRegister), (4, 1));
    assert_eq!(range.RegisterSpace, cmac_shader::emit::PROMOTED_TABLE_SPACE);

    let plain = cmac_shader::emit::Promoted { table_srvs: vec![(0, 1, 5, 2), (1, 1, 2, 2)], ..Default::default() };
    let (mut params, mut ranges) = (Vec::new(), Vec::new());
    let (_, tables, bundle) = promoted_params(&plain, false, D3D12_SHADER_VISIBILITY_PIXEL, &mut params, &mut ranges);
    assert_eq!((tables.len(), bundle, params.len()), (2, None, 2));
}

// 2026-12-18. The host's own word on the layout: each built promoted form makes a compute
// pipeline under a root signature of the parameters a GI stage has (eight dwords of user
// data, the lists' table, the shifts' root view, two immediate samplers) with those
// [`promoted_params`] lays out for the form's declaration, within 64 DWORDs; and makes none
// without them, so the test would notice a form that binds nothing promoted.
#[cfg(test)]
#[test]
#[ignore = "requires the app build's promoted forms and a D3D12 device that runs a wave of 32"]
fn the_promoted_forms_make_pipelines_under_the_root_parameters_laid_out_for_them() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a plain device creation on the default adapter.
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("a D3D12 device");
    let device = device.expect("a D3D12 device");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace/promoted");
    let all = D3D12_SHADER_VISIBILITY_ALL;
    let volatile = D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE;
    let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> = (0..2)
        .map(|n| D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: n,
            RegisterSpace: SAMPLER_SPACE,
            ShaderVisibility: all,
            ..Default::default()
        })
        .collect();
    // (Later that day: f0c91b4d2578f5bf with them.)
    for hash in ["34fb51b8a0312e82", "2dc364df5d3278b8", "940c2635dc1312f4", "f0c91b4d2578f5bf"] {
        let form = crate::shader_replace::promoted_form_at(&dir.join(format!("{hash}.compute.dxil"))).expect("a promoted form");
        let lists = Box::new(D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: u32::from(cmac_shader::emit::SLOT_TABLES),
            RegisterSpace: ROOT_CBV_SPACE,
            Flags: volatile,
            OffsetInDescriptorsFromTableStart: 0,
        });
        let mut params = vec![
            user_data_param(8, all),
            D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &*lists },
                },
                ShaderVisibility: all,
            },
            D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                        ShaderRegister: u32::from(cmac_shader::emit::SLOT_SHIFTS),
                        RegisterSpace: ROOT_CBV_SPACE,
                        Flags: root_descriptor_flags(D3D12_ROOT_PARAMETER_TYPE_SRV, cmac_shader::emit::SLOT_SHIFTS),
                    },
                },
                ShaderVisibility: all,
            },
        ];
        let own = params.len();
        let mut ranges = Vec::new();
        let (constants, tables, bundle) = promoted_params(&form.promoted, true, all, &mut params, &mut ranges);
        assert_eq!(bundle, None, "{hash}: a form declares a table for each of its views");
        assert_eq!(constants.len(), form.promoted.cbvs.len());
        assert_eq!(tables.len(), form.promoted.table_srvs.len() + form.promoted.table_uavs.len());
        assert_eq!(params.len(), own + constants.len() + tables.len());
        // The raw views are numbered from 0 in their order, the others have no shift.
        let shifts: Vec<u8> = tables.iter().map(|t| t.3).filter(|&s| s != 0xFF).collect();
        assert_eq!(shifts, (0..shifts.len() as u8).collect::<Vec<_>>());
        let dwords = root_cost(&params).0;
        assert!(dwords <= cmac_shader::emit::ROOT_SIGNATURE_DWORDS, "{hash}: {dwords} DWORDs");
        let make = |params: &[D3D12_ROOT_PARAMETER1]| {
            let (root, _) = root_signature(&device, params, &samplers, true, D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                // SAFETY: a borrowed pointer the description never releases.
                pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: form.bytes.as_ptr().cast(), BytecodeLength: form.bytes.len() },
                ..Default::default()
            };
            // SAFETY: the description points at live data.
            unsafe { device.CreateComputePipelineState::<ID3D12PipelineState>(&desc) }
        };
        make(&params).unwrap_or_else(|e| panic!("{hash}: the promoted form's pipeline was refused: {e}"));
        assert!(make(&params[..own]).is_err(), "{hash}: a pipeline without the promoted parameters");
        println!("{hash}: {} constant views, {} table views, {dwords} DWORDs", constants.len(), tables.len());
    }
}

pub(super) fn user_data_param(dwords: u32, visibility: D3D12_SHADER_VISIBILITY) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: 0,
                RegisterSpace: USER_DATA_SPACE,
                Num32BitValues: dwords,
            },
        },
        ShaderVisibility: visibility,
    }
}

/// 2026-12-22. The table of a stage's table lists, its range kept in `ranges`, and the root view
/// of the title's or of ours at `slot`: as `HostPipeline::build_as` lays them out, for the layouts
/// pipelines share (`super::canon`).
// (Boxed so that a range keeps its address while the vector grows.)
#[allow(clippy::vec_box)]
pub(super) fn lists_table(
    ranges: &mut Vec<Box<D3D12_DESCRIPTOR_RANGE1>>,
    visibility: D3D12_SHADER_VISIBILITY,
) -> D3D12_ROOT_PARAMETER1 {
    let range = Box::new(D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: u32::from(cmac_shader::emit::SLOT_TABLES),
        RegisterSpace: ROOT_CBV_SPACE,
        Flags: if static_ranges() {
            D3D12_DESCRIPTOR_RANGE_FLAG_DATA_STATIC_WHILE_SET_AT_EXECUTE
        } else {
            D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE
        },
        OffsetInDescriptorsFromTableStart: 0,
    });
    let at: *const D3D12_DESCRIPTOR_RANGE1 = &*range;
    ranges.push(range);
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: at },
        },
        ShaderVisibility: visibility,
    }
}

/// See [`lists_table`].
pub(super) fn root_srv_param(slot: u8, visibility: D3D12_SHADER_VISIBILITY) -> D3D12_ROOT_PARAMETER1 {
    let kind = D3D12_ROOT_PARAMETER_TYPE_SRV;
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: u32::from(slot),
                RegisterSpace: ROOT_CBV_SPACE,
                Flags: root_descriptor_flags(kind, slot),
            },
        },
        ShaderVisibility: visibility,
    }
}

/// Pushes one user-data root constants parameter per stage of `stages`
/// (`(dwords, visibility)`, none where `dwords == 0`) onto `params`, before
/// any root view, and returns each stage's `(root index, dwords)`.
pub(crate) fn hoist_user_data(
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    stages: &[(u32, D3D12_SHADER_VISIBILITY)],
) -> Vec<Option<(u32, u32)>> {
    stages
        .iter()
        .map(|&(dwords, visibility)| {
            (dwords > 0).then(|| {
                let at = params.len() as u32;
                params.push(user_data_param(dwords, visibility));
                (at, dwords)
            })
        })
        .collect()
}

/// On AMD (`is_amd()`), place every stage's user-data root constants ahead of
/// any stage's root views. Temporary A/B kill-switch `CMAC_ROOT_CONSTANTS_FIRST=0`
/// disables this for comparison; remove the env var once RX 9070 XT A/B confirms
/// the win. Never enabled when `!is_amd`.
fn constants_first(is_amd: bool) -> bool {
    static DISABLED: OnceLock<bool> = OnceLock::new();
    // LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
    // (cmd keeps one after `set X=1 && ...`) (2026-12-12).
    is_amd && !*DISABLED.get_or_init(|| std::env::var_os("CMAC_ROOT_CONSTANTS_FIRST").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "0")))
}

/// On AMD (`is_amd()`), set `D3D12_ROOT_SIGNATURE_FLAG_DENY_*_SHADER_ROOT_ACCESS`
/// for graphics stages absent from the pipeline. Temporary A/B kill-switch
/// `CMAC_ROOT_DENY_UNUSED=0` disables this for comparison; remove the env var
/// once RX 9070 XT A/B confirms the win. Never enabled when `!is_amd`.
fn deny_unused_stages(is_amd: bool) -> bool {
    static DISABLED: OnceLock<bool> = OnceLock::new();
    // LarpCity #5850 (RedactedMule, b44b6c9ed): the value is read with the spaces around it gone
    // (cmd keeps one after `set X=1 && ...`) (2026-12-12).
    is_amd && !*DISABLED.get_or_init(|| std::env::var_os("CMAC_ROOT_DENY_UNUSED").is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "0")))
}

/// Root dwords one AMD graphics stage can take before the driver spills the
/// rest of its root arguments to memory: an estimate of the user-data SGPRs
/// left after the ones the driver keeps for itself (heap bases, spill table
/// pointer), not a documented limit. It only drives the debug note in
/// `note_root_cost`.
const ROOT_DWORD_BUDGET: u32 = 13;

/// `(total_dwords, max_stage_dwords)` across `params` using D3D12 root cost
/// rules (constants = `Num32BitValues`, descriptor table = 1, root view = 2).
pub(crate) fn root_cost(params: &[D3D12_ROOT_PARAMETER1]) -> (u32, u32) {
    let mut total = 0u32;
    let mut all = 0u32;
    let mut vs = 0u32;
    let mut ms = 0u32;
    let mut ps = 0u32;
    for p in params {
        // SAFETY: `ParameterType` selects the active union field.
        let cost = unsafe {
            match p.ParameterType {
                D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => p.Anonymous.Constants.Num32BitValues,
                D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
                _ => 2,
            }
        };
        total += cost;
        match p.ShaderVisibility {
            D3D12_SHADER_VISIBILITY_ALL => all += cost,
            D3D12_SHADER_VISIBILITY_VERTEX => vs += cost,
            D3D12_SHADER_VISIBILITY_MESH => ms += cost,
            D3D12_SHADER_VISIBILITY_PIXEL => ps += cost,
            // Translated pipelines give geometry, hull, domain and
            // amplification no root parameter of their own, so the
            // per-stage maximum leaves them out; they still count in `total`.
            _ => {}
        }
    }
    let most = all + vs.max(ms).max(ps);
    (total, most)
}

fn note_root_cost(params: &[D3D12_ROOT_PARAMETER1]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static PIPELINES: AtomicU64 = AtomicU64::new(0);
    static OVER_BUDGET: AtomicU64 = AtomicU64::new(0);
    let n = PIPELINES.fetch_add(1, Ordering::Relaxed) + 1;
    let (total, most) = root_cost(params);
    if most > ROOT_DWORD_BUDGET {
        let over = OVER_BUDGET.fetch_add(1, Ordering::Relaxed) + 1;
        if over.is_power_of_two() {
            tracing::debug!(
                total_dwords = total,
                max_stage_dwords = most,
                budget = ROOT_DWORD_BUDGET,
                over_budget = over,
                pipelines = n,
                "amd root signature exceeds 13-dword user-data budget"
            );
        }
    }
}

/// The stages a graphics root signature denies root access to: those no
/// translated pipeline runs (hull, domain, amplification), plus any of vertex,
/// mesh, and pixel absent from `visible`. Geometry access is kept because
/// `rect_list_gs` may be attached after the root signature is created.
pub(crate) fn denied_stages(visible: &[D3D12_SHADER_VISIBILITY]) -> D3D12_ROOT_SIGNATURE_FLAGS {
    let mut deny = D3D12_ROOT_SIGNATURE_FLAG_DENY_HULL_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_DOMAIN_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_AMPLIFICATION_SHADER_ROOT_ACCESS;
    for (stage, flag) in [
        (D3D12_SHADER_VISIBILITY_VERTEX, D3D12_ROOT_SIGNATURE_FLAG_DENY_VERTEX_SHADER_ROOT_ACCESS),
        (D3D12_SHADER_VISIBILITY_MESH, D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS),
        (D3D12_SHADER_VISIBILITY_PIXEL, D3D12_ROOT_SIGNATURE_FLAG_DENY_PIXEL_SHADER_ROOT_ACCESS),
    ] {
        if !visible.contains(&stage) {
            deny |= flag;
        }
    }
    deny
}

/// `CMAC_SHADER_SAVE=<dir>`: `<hashes joined by '+'>.rs.bin`, the root signature's bytes as
/// serialized (RGA's `--rs-bin`), and for a graphics pipeline `<names>.pso.txt` ([`pso_text`]).
fn save_for_rga(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, root: &[u8]) {
    let Some(dir) = super::shader_save::dir() else {
        return;
    };
    let names = shaders.iter().map(|s| s.hash.as_str()).collect::<Vec<_>>().join("+");
    super::shader_save::write(dir, &format!("{names}.rs.bin"), root);
    if let Some(g) = g {
        super::shader_save::write(dir, &format!("{names}.pso.txt"), pso_text(g).as_bytes());
    }
}

/// A graphics state as `key=value` lines (numbers as D3D12 has them), which `rga-room.ps1`
/// turns into RGA's `.gpso`.
fn pso_text(g: &GraphicsState) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let count = (g.targets.NumRenderTargets as usize).min(8);
    let _ = writeln!(s, "format=1");
    let _ = writeln!(s, "rtv_count={count}");
    let rtvs: Vec<String> = g.targets.RTFormats[..count].iter().map(|f| f.0.to_string()).collect();
    let _ = writeln!(s, "rtv_formats={}", rtvs.join(" "));
    let _ = writeln!(s, "dsv_format={}", g.depth_format.0);
    let _ = writeln!(s, "topology_type={}", g.topology.0);
    let _ = writeln!(s, "sample_count={}", g.samples.Count);
    let _ = writeln!(s, "sample_quality={}", g.samples.Quality);
    for e in &g.inputs {
        // SAFETY: the names point into `g.names`, which `g` owns.
        let name = if e.SemanticName.is_null() { String::new() } else { unsafe { e.SemanticName.to_string() }.unwrap_or_default() };
        let _ = writeln!(
            s,
            "input={name} {} {} {} {} {} {}",
            e.SemanticIndex, e.Format.0, e.InputSlot, e.AlignedByteOffset, e.InputSlotClass.0, e.InstanceDataStepRate
        );
    }
    s
}

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn the_graphics_state_sidecar_names_targets_depth_and_inputs() {
        let mut g = GraphicsState::default();
        g.targets.NumRenderTargets = 2;
        g.targets.RTFormats[0] = DXGI_FORMAT_R16G16B16A16_FLOAT;
        g.targets.RTFormats[1] = DXGI_FORMAT_R8G8B8A8_UNORM;
        g.depth_format = DXGI_FORMAT_D32_FLOAT;
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        g.names = vec![CString::new("TEXCOORD").unwrap()];
        g.inputs = vec![D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(g.names[0].as_ptr().cast()),
            SemanticIndex: 1,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 12,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        }];
        let text = pso_text(&g);
        assert!(text.contains("rtv_count=2\n"), "{text}");
        assert!(text.contains(&format!("rtv_formats={} {}\n", DXGI_FORMAT_R16G16B16A16_FLOAT.0, DXGI_FORMAT_R8G8B8A8_UNORM.0)), "{text}");
        assert!(text.contains(&format!("dsv_format={}\n", DXGI_FORMAT_D32_FLOAT.0)), "{text}");
        assert!(text.contains(&format!("topology_type={}\n", D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE.0)), "{text}");
        assert!(text.contains(&format!("input=TEXCOORD 1 {} 0 12 0 0\n", DXGI_FORMAT_R32G32_FLOAT.0)), "{text}");
    }
}

fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    compute: bool,
    deny: D3D12_ROOT_SIGNATURE_FLAGS,
) -> windows::core::Result<(ID3D12RootSignature, Vec<u8>)> {
    let input = if compute {
        D3D12_ROOT_SIGNATURE_FLAG_NONE
    } else {
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: input
                    | D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED
                    | deny,
            },
        },
    };
    // SAFETY: the description points at live arrays; the blob is read in
    // full before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                let text = std::slice::from_raw_parts(
                    error.GetBufferPointer().cast::<u8>(),
                    error.GetBufferSize(),
                );
                tracing::warn!("host root signature: not serialized: {}", String::from_utf8_lossy(text));
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        Ok((cached_root(device, bytes)?, bytes.to_vec()))
    }
}

/// A root signature shared by every host pipeline whose serialized root
/// signature is the same. Made once, never changed after, and only read:
/// D3D12 root signatures are free-threaded immutable objects (as `make`'s
/// `Pending` relies on), and the binding marks the interface `Send + Sync`.
struct SharedRoot(ID3D12RootSignature);

/// The root signature `device` makes of the serialized `bytes`, made once
/// per device and bytes: many title pipelines translate to the same few
/// root signatures, and the host makes each anew otherwise. A failure is
/// not kept. Keyed by the device's address as well, so a second device (a
/// test's) never gets the first one's; the host itself makes one device for
/// the run (`crate::host::host`).
///
/// Keying by the raw address is sound although the map holds no reference
/// to the device itself: every root signature kept under an address is a
/// child of that device, and a D3D12 device child holds a reference on the
/// device that made it (`ID3D12DeviceChild::GetDevice` hands it back). The
/// entries are never removed, so a device with an entry here stays alive
/// for the process, and its address can never be freed and reused by
/// another device that would then be served the first one's root signatures.
fn cached_root(device: &ID3D12Device, bytes: &[u8]) -> windows::core::Result<ID3D12RootSignature> {
    use windows::core::Interface;
    type Roots = HashMap<usize, HashMap<Vec<u8>, SharedRoot>>;
    static ROOTS: LazyLock<RwLock<Roots>> = LazyLock::new(Default::default);
    let raw = device.as_raw() as usize;
    if let Some(root) = ROOTS.read().unwrap_or_else(|e| e.into_inner()).get(&raw).and_then(|roots| roots.get(bytes)) {
        return Ok(root.0.clone());
    }
    // Made outside the lock: the driver may take a while.
    // SAFETY: `bytes` is a whole serialized root signature.
    let made: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, bytes)? };
    let mut roots = ROOTS.write().unwrap_or_else(|e| e.into_inner());
    // Another thread may have made the same one meanwhile: every caller
    // takes the one kept first.
    let kept = roots.entry(raw).or_default().entry(bytes.to_vec()).or_insert(SharedRoot(made));
    Ok(kept.0.clone())
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn borrowed_code_names_blobs_as_copied_code_did() {
        let vs: Vec<u8> = (0..4096u32).map(|i| (i * 31 % 251) as u8).collect();
        let ps: Vec<u8> = (0..777u32).map(|i| (i * 7 % 13) as u8).collect();
        // The copies the names were made of before: a stage's bytes out of
        // its description, none for an absent stage.
        let copied = |code: Option<&[u8]>| -> Vec<u8> {
            let desc = code.map_or(D3D12_SHADER_BYTECODE::default(), |c| D3D12_SHADER_BYTECODE {
                pShaderBytecode: c.as_ptr().cast(),
                BytecodeLength: c.len(),
            });
            if desc.pShaderBytecode.is_null() {
                return Vec::new();
            }
            // SAFETY: points at `code`, alive here.
            unsafe { std::slice::from_raw_parts(desc.pShaderBytecode.cast::<u8>(), desc.BytecodeLength) }.to_vec()
        };
        let root = [9u8, 8, 7];
        let gs = [5u8; 33];
        for (kind, code, state) in [
            ("compute", vec![Some(&vs[..])], ""),
            ("graphics", vec![Some(&vs[..]), Some(&ps[..])], "state"),
            ("graphics", vec![Some(&vs[..]), None], "state"),
            ("mesh triangles", vec![Some(&ps[..]), Some(&vs[..])], "mesh state"),
        ] {
            let borrowed: Vec<&[u8]> = code.iter().map(|c| c.unwrap_or(&[])).collect();
            let copies: Vec<Vec<u8>> = code.iter().map(|&c| copied(c)).collect();
            let copies: Vec<&[u8]> = copies.iter().map(|c| &c[..]).collect();
            assert_eq!(
                super::super::blobs::name(kind, &root, &borrowed, state),
                super::super::blobs::name(kind, &root, &copies, state),
                "{kind}"
            );
            let mut with_gs = borrowed.clone();
            with_gs.push(&gs);
            let mut copies_gs = copies.clone();
            copies_gs.push(&gs);
            assert_eq!(
                super::super::blobs::name(kind, &root, &with_gs, state),
                super::super::blobs::name(kind, &root, &copies_gs, state),
            );
        }
        assert!(code_slice(None).is_empty());
    }

    /// A serialized root signature with `constants` root constants.
    fn serialized_root(constants: u32) -> Vec<u8> {
        let param = D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: constants },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { NumParameters: 1, pParameters: &param, ..Default::default() },
            },
        };
        let mut blob: Option<ID3DBlob> = None;
        // SAFETY: the description points at `param`, alive here.
        unsafe {
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, None).expect("serialized");
            let blob = blob.expect("blob");
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
        }
    }

    #[test]
    #[ignore = "requires a D3D12 hardware adapter and WARP"]
    fn root_signatures_and_device2_are_kept_per_device() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
        use windows::core::Interface;
        let device = |adapter: Option<&windows::core::IUnknown>| {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: a plain device creation.
            unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.expect("device");
            device.expect("device")
        };
        let hardware = device(None);
        // SAFETY: plain DXGI calls.
        let warp: IDXGIAdapter = unsafe { CreateDXGIFactory1::<IDXGIFactory4>().expect("factory").EnumWarpAdapter() }
            .expect("WARP");
        let warp = device(Some(&warp.cast().expect("IUnknown")));
        // vkd3d-proton (cmac under Wine) hands back the hardware device for
        // the WARP adapter, so there is no second device to compare with.
        let two_devices = hardware.as_raw() != warp.as_raw();
        if !two_devices {
            eprintln!("WARP gave the hardware device itself; the cross-device checks are skipped");
        }

        let (four, eight) = (serialized_root(4), serialized_root(8));
        let a = cached_root(&hardware, &four).expect("made");
        let b = cached_root(&hardware, &four).expect("kept");
        assert_eq!(a.as_raw(), b.as_raw(), "one root signature per device and bytes");
        assert_ne!(a.as_raw(), cached_root(&hardware, &eight).expect("made").as_raw());
        if two_devices {
            let w = cached_root(&warp, &four).expect("made on WARP");
            assert_ne!(a.as_raw(), w.as_raw(), "another device makes its own");
            assert_eq!(
                w.as_raw(),
                cached_root(&warp, &four).expect("kept").as_raw()
            );
        }
        assert!(cached_root(&hardware, b"not a root signature").is_err());
        assert!(cached_root(&hardware, b"not a root signature").is_err(), "a failure is not kept");

        let first = device2(&hardware).expect("ID3D12Device2");
        assert!(std::ptr::eq(first, device2(&hardware).expect("kept")));
        if two_devices {
            assert!(device2(&warp).is_none(), "another device asks afresh");
        }
    }
}

#[cfg(test)]
mod quad_mask_tests {
    use super::*;

    /// A state that takes the quad mask: depth test on, depth format 20
    /// (`DXGI_FORMAT_D32_FLOAT_S8X24_UINT`), triangles, one sample.
    fn eligible() -> GraphicsState {
        let mut g = GraphicsState::default();
        g.depth.DepthEnable = true.into();
        g.depth_format = DXGI_FORMAT(20);
        g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE(3);
        g.samples.Count = 1;
        g
    }

    #[test]
    fn takes_quad_mask_accepts_depth_tested_single_sample_triangles() {
        assert!(eligible().takes_quad_mask());
    }

    #[test]
    fn takes_quad_mask_rejects_each_other_case() {
        let mut g = eligible();
        g.depth.DepthEnable = false.into();
        assert!(!g.takes_quad_mask(), "depth test off");

        let mut g = eligible();
        g.depth_format = DXGI_FORMAT(40); // D32_FLOAT
        assert!(!g.takes_quad_mask(), "other depth format");
        g.depth_format = DXGI_FORMAT(0);
        assert!(!g.takes_quad_mask(), "no depth format");

        for topology in [0, 1, 2, 4] {
            let mut g = eligible();
            g.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE(topology);
            assert!(!g.takes_quad_mask(), "topology type {topology}");
        }

        for count in [2, 4, 8] {
            let mut g = eligible();
            g.samples.Count = count;
            assert!(!g.takes_quad_mask(), "{count} samples");
        }
    }

    #[test]
    fn the_default_state_does_not_take_the_quad_mask() {
        // Topology undefined and no depth format: not prewarmed.
        assert!(!GraphicsState::default().takes_quad_mask());
    }
}

#[cfg(test)]
mod input_layout_tests {
    use super::{input_layout, Input};

    #[test]
    fn groups_per_vertex_inputs_by_slot_and_preserves_order() {
        let (inputs, ranges) = input_layout(vec![
            Input {
                slot: 2,
                offset: 20,
                format: 1,
                per_instance: false,
            },
            Input {
                slot: 0,
                offset: 0,
                format: 1,
                per_instance: false,
            },
            Input {
                slot: 1,
                offset: 8,
                format: 1,
                per_instance: true,
            },
            Input {
                slot: 2,
                offset: 24,
                format: 1,
                per_instance: false,
            },
            Input {
                slot: 1,
                offset: 12,
                format: 1,
                per_instance: false,
            },
        ]);

        assert_eq!(ranges[0], (0, 1));
        assert_eq!(ranges[1], (1, 2));
        assert_eq!(ranges[2], (2, 4));
        assert_eq!(ranges[3], (4, 4));
        let slot_two = usize::from(ranges[2].0);
        assert_eq!(inputs[slot_two].offset, 20);
        assert_eq!(inputs[slot_two + 1].offset, 24);
    }
}

#[cfg(test)]
mod ended_entries_tests {
    use cmac_shader::{ResourceType, RootType, UsedResource};

    use super::ended_entries;

    fn read(kind: ResourceType, slot: u8, entry: u32, stride: u32) -> UsedResource {
        UsedResource { kind, root: RootType::Table, table_offset_dwords: entry * 8, lower_bound: 0, stride, dwords: 4, user_data: 0, slot }
    }

    #[test]
    fn only_the_programs_that_look_up_a_hit_have_records_with_an_end() {
        use ResourceType::{Srv, Uav};
        let hit = [read(Srv, 2, 0, 68), read(Srv, 2, 1, 116), read(Srv, 2, 70, 64), read(Srv, 3, 5, 64), read(Uav, 2, 9, 64), read(Srv, 2, 11, 32)];
        assert_eq!([2, 3, 4].map(|slot| ended_entries(&hit, slot)), [vec![70], vec![5], vec![]]);
        assert!(ended_entries(&hit[1..], 2).is_empty() && ended_entries(&[hit[0], hit[2]], 2).is_empty(), "another program");
    }
}
