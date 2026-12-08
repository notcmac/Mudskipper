//! Host pipelines: a title pipeline's translated shaders and graphics state
//! as a host root signature and pipeline state (spec: `spec-binding.md`
//! sections 2 and 5). The translator's output is a fixed contract: user
//! data in `b0, space0` per stage, the title's root views in space 1, our
//! strides table at `t255, space1`, immediate samplers as static samplers,
//! and every table read straight from the directly indexed heaps.
//!
//! Made once per title pipeline: early, by the workers, when the title
//! creates one that earlier runs drew with (`book`), or at its first draw
//! if that comes first (whoever comes first makes it; the other waits for
//! it). Compiled forms are kept on disk and used again (`book::create`).

use std::sync::{Arc, OnceLock};

use mudskipper_shader::emit::{HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_FAULTS, SLOT_MEMORY, SLOT_STRIDES, USER_DATA_SPACE, USER_MESH_SPLIT};
use mudskipper_shader::native::{StageIo, UsedResource};
use mudskipper_shader::{HwStage, RootType};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::state::GraphicsState;
use super::{Kind, Pending, Shader};

/// A translated shader and what the host reads of its console program.
pub(crate) struct Translated {
    pub(crate) host: HostShader,
    /// A compute program's threads in a group.
    pub(crate) threads: Option<[u32; 3]>,
    /// The console's list of the resources the program reads.
    pub(crate) used: Vec<UsedResource>,
}

impl Shader {
    /// The translation, made on first use (through the shader cache); a
    /// shader that does not translate is logged once.
    pub(crate) fn translated(&self) -> Option<&Arc<Translated>> {
        self.translated
            .get_or_init(|| match translate(&self.container) {
                Ok(t) => Some(Arc::new(t)),
                Err(e) => {
                    tracing::warn!(shader = ?self, error = %e, "shader not translated");
                    crate::watch::faults::note(crate::watch::faults::Fault::ShaderRefused);
                    None
                }
            })
            .as_ref()
    }
}

fn translate(container: &[u8]) -> Result<Translated, String> {
    use mudskipper_shader::{Container, FourCC};
    super::shaders::settle();
    let c = Container::parse(container).map_err(|e| e.to_string())?;
    let programs = match c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)) {
        Some(part) => mudskipper_shader::native_programs(part.data).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let host = crate::shader_cache::host_shader(container)?;
    let threads = programs.iter().find_map(|p| match &p.io {
        StageIo::Cs(cs) if cs.threads.iter().all(|&n| n > 0) => Some(cs.threads),
        _ => None,
    });
    let used = programs
        .into_iter()
        .find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Ms | HwStage::Cs | HwStage::Gs))
        .map(|p| p.used)
        .unwrap_or_default();
    Ok(Translated { host, threads, used })
}

/// One stage of a host pipeline and where its bindings go.
pub(crate) struct Stage {
    pub(crate) translated: Arc<Translated>,
    /// The root parameter of its user data, and its size in dwords.
    pub(crate) user_data: Option<(u32, u32)>,
    /// Root parameters of its root views: (title root parameter, ours).
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    /// Title root SRVs and UAVs are one-view tables (their size bounds the
    /// reads: a mesh shader's vertex fetch has no record limit, and a read
    /// past the host copy reached freed memory, upstream PR #493); ours
    /// (strides, memory, faults) stay root descriptors.
    pub(crate) root_srvs: Vec<(u8, u32)>,
    pub(crate) root_uavs: Vec<(u8, u32)>,
}

/// A title pipeline on the host.
pub(crate) struct HostPipeline {
    pub(crate) compute: bool,
    pub(crate) mesh: bool,
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root: ID3D12RootSignature,
    pub(crate) stages: Vec<Stage>,
    /// The vertex buffer slots its input layout reads.
    pub(crate) slots: u32,
    /// Its rectangles are made by our geometry stage.
    pub(crate) rect_stage: bool,
    /// It draws rectangles (console topology type 19).
    pub(crate) rectangles: bool,
    /// Host mesh groups per console group.
    pub(crate) mesh_split: u32,
    /// Its compute program's group size.
    pub(crate) threads: Option<[u32; 3]>,
    pub(crate) name: String,
}

// SAFETY: D3D12 objects are free-threaded; the rest is plain data.
unsafe impl Send for HostPipeline {}
// SAFETY: as above.
unsafe impl Sync for HostPipeline {}

/// The console's own topology types.
const RECTANGLES: i32 = 19;
const QUADS: i32 = 32;

impl Pending {
    /// The host pipeline, made on first ask; `None` if it cannot be made
    /// (logged and counted once).
    pub(crate) fn host(&self) -> Option<&Arc<HostPipeline>> {
        self.host
            .get_or_init(|| match make(&self.shaders, &self.kind) {
                Ok(p) => Some(Arc::new(p)),
                Err(why) => {
                    tracing::warn!(shaders = ?self.shaders, %why, "no host pipeline");
                    crate::watch::faults::note(crate::watch::faults::Fault::PipelineRefused);
                    None
                }
            })
            .as_ref()
    }

    /// The host pipeline for a draw or dispatch: the first use goes into
    /// the drawn book, and a wait for one not yet made is counted.
    pub(crate) fn host_at_draw(&self) -> Option<&Arc<HostPipeline>> {
        let p = match self.host.get() {
            Some(made) => made.as_ref(),
            None => {
                let began = std::time::Instant::now();
                let p = self.host();
                super::book::waited(began.elapsed());
                p
            }
        };
        if p.is_some() && !self.drawn.swap(true, std::sync::atomic::Ordering::Relaxed) {
            super::book::note_drawn(&self.key);
        }
        p
    }
}

/// Pipelines waiting to be made in the background.
static EARLY: std::sync::Mutex<Vec<std::sync::Weak<Pending>>> = std::sync::Mutex::new(Vec::new());
static EARLY_READY: std::sync::Condvar = std::sync::Condvar::new();

/// Whether pipelines are made ahead, at creation (`MUD_PIPELINES_EARLY`, on;
/// `=0`: at first draw only): those in the drawn book (every one with
/// `MUD_EARLY_ALL=1`).
fn early_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_PIPELINES_EARLY").is_none_or(|v| v != "0"))
}

/// Queues `p` to be made ahead by the workers (`book::workers`, below
/// normal priority: the title's own threads come first) if earlier runs
/// drew with it.
pub(crate) fn early(p: &Arc<Pending>) {
    if !early_on() || crate::host::host().is_none() || !super::book::wanted_early(&p.key) {
        return;
    }
    super::book::queued();
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        for n in 0..super::book::workers() {
            let _ = std::thread::Builder::new().name(format!("mudskipper-amd pipelines {n}")).spawn(early_loop);
        }
    });
    EARLY.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Arc::downgrade(p));
    EARLY_READY.notify_one();
}

fn early_loop() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the current thread's own handle.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    loop {
        let next = {
            let mut q = EARLY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while q.is_empty() {
                q = EARLY_READY.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            q.pop()
        };
        // (One the title released meanwhile is not made.)
        if let Some(p) = next.and_then(|w| w.upgrade()) {
            let _ = p.host();
        }
        super::book::early_made();
    }
}

fn make(shaders: &[Arc<Shader>], kind: &Kind) -> Result<HostPipeline, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let device = &host.device;
    let name = format!("{shaders:?}");
    let find = |stage| shaders.iter().find(|s| s.stage == stage);
    let compute = matches!(kind, Kind::Compute);
    if !compute && shaders.iter().any(|s| !matches!(s.stage, "vertex" | "pixel" | "mesh" | "geometry")) {
        return Err("only vertex, mesh, geometry, pixel and compute stages are translated".into());
    }
    let (mesh, geometry) = (find("mesh"), find("geometry"));
    if mesh.is_some() && geometry.is_some() {
        return Err("a mesh pipeline with a geometry stage".into());
    }
    let stages: Vec<(&Arc<Shader>, D3D12_SHADER_VISIBILITY)> = if compute {
        vec![(find("compute").ok_or("a compute pipeline without its program")?, D3D12_SHADER_VISIBILITY_ALL)]
    } else {
        let first = match (mesh, find("vertex")) {
            (Some(ms), _) => (ms, D3D12_SHADER_VISIBILITY_MESH),
            (None, Some(vs)) => (vs, D3D12_SHADER_VISIBILITY_VERTEX),
            (None, None) => return Err("no vertex or mesh shader".into()),
        };
        let mut stages = vec![first];
        stages.extend(find("pixel").map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL)));
        stages.extend(geometry.map(|gs| (gs, D3D12_SHADER_VISIBILITY_GEOMETRY)));
        stages
    };
    let mut translated = Vec::new();
    for (s, _) in &stages {
        translated.push(s.translated().ok_or_else(|| format!("{s:?} does not translate"))?.clone());
    }
    let aniso_point_mip = {
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
        // SAFETY: the query writes the structure of the given size; an older
        // runtime that does not know it means no support.
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS19, (&raw mut o).cast(), size_of_val(&o) as u32) }.is_ok()
            && o.AnisoFilterWithPointMipSupported.as_bool()
    };

    // The root signature the translated shaders' bindings define.
    let mut params: Vec<D3D12_ROOT_PARAMETER1> = Vec::new();
    // The ranges table parameters point at, alive until it is made.
    let mut ranges: Vec<Box<D3D12_DESCRIPTOR_RANGE1>> = Vec::new();
    let mut samplers = Vec::new();
    let mut bound = Vec::new();
    for (k, &(_, visibility)) in stages.iter().enumerate() {
        let t = &translated[k].host;
        let mut stage = Stage { translated: translated[k].clone(), user_data: None, root_cbvs: Vec::new(), root_srvs: Vec::new(), root_uavs: Vec::new() };
        let dwords = t.user_data_dwords();
        if dwords > 0 {
            stage.user_data = Some((params.len() as u32, dwords));
            params.push(D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: USER_DATA_SPACE, Num32BitValues: dwords },
                },
                ShaderVisibility: visibility,
            });
        }
        for (slots, kind, out) in [
            (&t.root_cbvs, D3D12_ROOT_PARAMETER_TYPE_CBV, &mut stage.root_cbvs),
            (&t.root_srvs, D3D12_ROOT_PARAMETER_TYPE_SRV, &mut stage.root_srvs),
            (&t.root_uavs, D3D12_ROOT_PARAMETER_TYPE_UAV, &mut stage.root_uavs),
        ] {
            for &slot in slots {
                let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                let ours = if uav { slot == SLOT_FAULTS } else { slot == SLOT_STRIDES || slot == SLOT_MEMORY };
                out.push((slot, params.len() as u32));
                if kind != D3D12_ROOT_PARAMETER_TYPE_CBV && !ours {
                    ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                        RangeType: if uav { D3D12_DESCRIPTOR_RANGE_TYPE_UAV } else { D3D12_DESCRIPTOR_RANGE_TYPE_SRV },
                        NumDescriptors: 1,
                        BaseShaderRegister: u32::from(slot),
                        RegisterSpace: ROOT_CBV_SPACE,
                        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                        OffsetInDescriptorsFromTableStart: 0,
                    }));
                    let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last().expect("just pushed");
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range },
                        },
                        ShaderVisibility: visibility,
                    });
                } else {
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: kind,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                ShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
            }
        }
        for (n, s) in t.static_samplers.iter().enumerate() {
            let filter = s.filter_for_host(aniso_point_mip);
            samplers.push(D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER(filter as i32),
                AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                MipLODBias: s.mip_lod_bias,
                MaxAnisotropy: crate::descriptor::sampler::anisotropy_for(filter, s.max_anisotropy),
                ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                MinLOD: s.min_lod,
                MaxLOD: s.max_lod,
                ShaderRegister: n as u32,
                RegisterSpace: SAMPLER_SPACE,
                ShaderVisibility: visibility,
            });
        }
        bound.push(stage);
    }
    let mesh_split = translated
        .iter()
        .flat_map(|t| t.host.user_data.iter())
        .find(|u| u.root == RootType::Other(USER_MESH_SPLIT))
        .map_or(1, |u| u.dword.max(1));
    let (root, root_bytes) = root_signature(device, &params, &samplers, compute).map_err(|e| format!("root signature refused: {e}"))?;
    drop(ranges);
    // A host pipeline's file name: everything its description holds.
    let file_name = |parts: &[&[u8]]| {
        let mut h = blake3::Hasher::new();
        for part in std::iter::once(&root_bytes[..]).chain(parts.iter().copied()) {
            h.update(&(part.len() as u64).to_le_bytes());
            h.update(part);
        }
        h.finalize().to_hex()[..32].to_owned()
    };
    let code = |t: &Translated| D3D12_SHADER_BYTECODE { pShaderBytecode: t.host.dxil.as_ptr().cast(), BytecodeLength: t.host.dxil.len() };
    let of = |v: D3D12_SHADER_VISIBILITY| stages.iter().position(|(_, s)| *s == v).map(|k| &*translated[k]);
    let pipeline = |pso, slots, rect_stage, rectangles| HostPipeline {
        compute,
        mesh: mesh.is_some(),
        pso,
        root: root.clone(),
        stages: Vec::new(),
        slots,
        rect_stage,
        rectangles,
        mesh_split,
        threads: translated[0].threads,
        name: name.clone(),
    };
    let mut made = if compute {
        let pso = super::book::create(&file_name(&[b"compute", &translated[0].host.dxil]), |cached| {
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                // SAFETY: a borrowed pointer the description never releases.
                pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                CS: code(&translated[0]),
                CachedPSO: cached,
                ..Default::default()
            };
            // SAFETY: the description points at live code (and cached bytes).
            unsafe { device.CreateComputePipelineState(&desc) }
        })
        .map_err(|e| format!("the driver refuses it: {e}"))?;
        pipeline(pso, 0, false, false)
    } else {
        let Kind::Graphics(Some(g)) = kind else {
            return Err("graphics state not kept (plain description)".into());
        };
        let depth_bounds = g.depth_bounds && depth_bounds_supported(device);
        if g.depth_bounds && !depth_bounds {
            tracing::warn!(%name, "the host has no depth bounds test: this pipeline's draws pass at every depth");
        }
        let ps = of(D3D12_SHADER_VISIBILITY_PIXEL).map(code).unwrap_or_default();
        let ps_dxil = of(D3D12_SHADER_VISIBILITY_PIXEL).map_or(&[][..], |t| &t.host.dxil[..]);
        let state = g.key_text();
        if mesh.is_some() {
            let name = file_name(&[b"mesh", &translated[0].host.dxil, ps_dxil, state.as_bytes(), &[u8::from(depth_bounds)]]);
            let pso = super::book::create(&name, |cached| mesh_pipeline(device, &root, code(&translated[0]), ps, g, depth_bounds, cached))
                .map_err(|e| format!("the driver refuses its mesh pipeline: {e}"))?;
            pipeline(pso, 0, false, false)
        } else {
            let title_gs = of(D3D12_SHADER_VISIBILITY_GEOMETRY);
            let rectangles = g.topology.0 == RECTANGLES;
            let mut rect_gs = None;
            if rectangles && title_gs.is_none() {
                match mudskipper_shader::emit::rect_list_gs(&translated[0].host.dxil, of(D3D12_SHADER_VISIBILITY_PIXEL).map(|t| &t.host.dxil[..])) {
                    Ok(gs) => rect_gs = Some(gs),
                    Err(e) => tracing::warn!(error = %e, %name, "no rectangle geometry stage"),
                }
            }
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                // SAFETY: a borrowed pointer the description never releases.
                pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                VS: code(&translated[0]),
                PS: ps,
                GS: match (title_gs, rect_gs.as_ref()) {
                    (Some(t), _) => code(t),
                    (None, Some(gs)) => D3D12_SHADER_BYTECODE { pShaderBytecode: gs.as_ptr().cast(), BytecodeLength: gs.len() },
                    (None, None) => D3D12_SHADER_BYTECODE::default(),
                },
                BlendState: super::state::host_blend(&g.blend, &g.targets),
                SampleMask: g.sample_mask,
                RasterizerState: g.rasterizer,
                DepthStencilState: g.depth,
                InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: g.inputs.as_ptr(), NumElements: g.inputs.len() as u32 },
                IBStripCutValue: g.strip_cut,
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
            let vs_dxil = &translated[0].host.dxil[..];
            let create = |desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, gs: &[u8]| {
                let name = file_name(&[b"graphics", vs_dxil, ps_dxil, gs, state.as_bytes(), &[u8::from(depth_bounds)]]);
                super::book::create(&name, |cached| {
                    // SAFETY: a bitwise copy; its root signature is a borrowed
                    // pointer neither copy releases.
                    let mut desc: D3D12_GRAPHICS_PIPELINE_STATE_DESC = unsafe { std::mem::transmute_copy(desc) };
                    desc.CachedPSO = cached;
                    if depth_bounds {
                        graphics_depth_bounds(device, &root, &desc, g.depth1())
                    } else {
                        // SAFETY: the description points at live code and state.
                        unsafe { device.CreateGraphicsPipelineState(&desc) }
                    }
                })
            };
            let gs_dxil: &[u8] = match (title_gs, rect_gs.as_ref()) {
                (Some(t), _) => &t.host.dxil,
                (None, Some(gs)) => gs,
                (None, None) => &[],
            };
            let mut pso = create(&desc, gs_dxil);
            if pso.is_err() && rect_gs.is_some() {
                tracing::warn!(%name, "host pipeline refused with the rectangle geometry stage; made without");
                desc.GS = D3D12_SHADER_BYTECODE::default();
                rect_gs = None;
                pso = create(&desc, &[]);
            }
            let pso = pso.map_err(|e| format!("the driver refuses it: {e}"))?;
            pipeline(pso, g.slots(), rect_gs.is_some(), rectangles)
        }
    };
    made.stages = bound;
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a null-terminated name, for debugging tools and crash reports.
    let _ = unsafe { made.pso.SetName(windows::core::PCWSTR(wide.as_ptr())) };
    tracing::debug!(%name, "host pipeline");
    Ok(made)
}

fn depth_bounds_supported(device: &ID3D12Device) -> bool {
    let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS2::default();
    // SAFETY: a plain capability query.
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS2, (&raw mut o).cast(), size_of_val(&o) as u32) }.is_ok()
        && o.DepthBoundsTestSupported.as_bool()
}

/// A pipeline stream subobject: its type, then its data (pointer-aligned).
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

fn stream_pipeline<S>(device: &ID3D12Device, stream: &mut S) -> windows::core::Result<ID3D12PipelineState> {
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC { SizeInBytes: size_of::<S>(), pPipelineStateSubobjectStream: std::ptr::from_mut(stream).cast() };
    let device = device.cast::<ID3D12Device2>()?;
    // SAFETY: the stream holds whole subobjects pointing at live data.
    unsafe { device.CreatePipelineState(&desc) }
}

fn graphics_depth_bounds(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    d: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC1,
) -> windows::core::Result<ID3D12PipelineState> {
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        vs: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        gs: Sub<D3D12_SHADER_BYTECODE>,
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
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let mut stream = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, d.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, d.PS),
        gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, d.GS),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, d.BlendState),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, d.SampleMask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, d.RasterizerState),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, d.InputLayout),
        strip_cut: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE, d.IBStripCutValue),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, d.PrimitiveTopologyType),
        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, D3D12_RT_FORMAT_ARRAY { RTFormats: d.RTVFormats, NumRenderTargets: d.NumRenderTargets }),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, d.DSVFormat),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, d.SampleDesc),
        cached: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO, d.CachedPSO),
    };
    stream_pipeline(device, &mut stream)
}

/// A mesh pipeline as a stream. It names the TRIANGLE topology, which a
/// pipeline library needs to load it back.
fn mesh_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ms: D3D12_SHADER_BYTECODE,
    ps: D3D12_SHADER_BYTECODE,
    g: &GraphicsState,
    depth_bounds: bool,
    cached: D3D12_CACHED_PIPELINE_STATE,
) -> windows::core::Result<ID3D12PipelineState> {
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let mut depth = g.depth1();
    depth.DepthBoundsTestEnable = depth_bounds.into();
    let mut stream = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, super::state::host_blend(&g.blend, &g.targets)),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, g.sample_mask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE),
        cached: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO, cached),
    };
    stream_pipeline(device, &mut stream)
}

const DIRECTLY_INDEXED: D3D12_ROOT_SIGNATURE_FLAGS =
    D3D12_ROOT_SIGNATURE_FLAGS(D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED.0 | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED.0);

fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    compute: bool,
) -> windows::core::Result<(ID3D12RootSignature, Vec<u8>)> {
    let input = if compute { D3D12_ROOT_SIGNATURE_FLAG_NONE } else { D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: input | DIRECTLY_INDEXED,
            },
        },
    };
    // SAFETY: the description points at live parameters and ranges.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                tracing::warn!("root signature: {}", crate::host::blob_text(&error));
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        Ok((device.CreateRootSignature(0, bytes)?, bytes.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on this PC's card: a pipeline's compiled form, kept in a file
    /// as `book` writes it, reads back and the driver makes the pipeline
    /// from it.
    #[test]
    fn a_kept_pipeline_is_made_again_from_its_file() {
        if crate::host::start().is_err() {
            eprintln!("no card: skipped");
            return;
        }
        let device = &crate::host::host().expect("a host").device;
        let ps = mudskipper_shader::emit::host::stub_ps();
        let vs = mudskipper_shader::emit::host::stub_vs(&ps).expect("a vertex stub");
        let (root, _) = root_signature(device, &[], &[], false).expect("a root signature");
        let make = |cached: D3D12_CACHED_PIPELINE_STATE| {
            let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
            targets[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            let state = GraphicsState::default();
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                // SAFETY: a borrowed pointer the description never releases.
                pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs.dxil.as_ptr().cast(), BytecodeLength: vs.dxil.len() },
                PS: D3D12_SHADER_BYTECODE { pShaderBytecode: ps.dxil.as_ptr().cast(), BytecodeLength: ps.dxil.len() },
                BlendState: state.blend,
                SampleMask: u32::MAX,
                RasterizerState: state.rasterizer,
                DepthStencilState: D3D12_DEPTH_STENCIL_DESC::default(),
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                CachedPSO: cached,
                ..Default::default()
            };
            // SAFETY: the description points at live code (and bytes).
            unsafe { device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc) }
        };
        let first = make(D3D12_CACHED_PIPELINE_STATE::default()).expect("a pipeline");
        // SAFETY: a live pipeline; the bytes are copied while the blob lives.
        let bytes = unsafe {
            let blob = first.GetCachedBlob().expect("a compiled form");
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
        };
        let card = super::super::book::card();
        let file = super::super::book::encode(card, &bytes);
        let kept = super::super::book::decode(card, &file).expect("the file reads back");
        make(D3D12_CACHED_PIPELINE_STATE { pCachedBlob: kept.as_ptr().cast(), CachedBlobSizeInBytes: kept.len() })
            .expect("the driver makes it from the kept bytes");
    }
}
