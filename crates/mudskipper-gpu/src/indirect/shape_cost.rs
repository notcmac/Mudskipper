//! What a mesh draw costs this card by its shape (step R0 of
//! docs/render-cost-plan.md, G1, G3, G5, G6 and S3): a measurement, not a
//! check (it asserts only that the card answered).
//!
//! The title's mesh programs run 128 lanes a group; our translation
//! declares their most vertices and primitives at the console's (256 and
//! more), at the lanes only when the outputs would pass 32 KiB
//! (`mudskipper_shader` `lower.rs`). Each variant here is [`CALLS`] direct mesh
//! draws of a program of 128 lanes writing 128 small vertices and 64
//! triangles, changed in one way from the first: its declared maxima, the
//! rows of a vertex, the groups a draw, depth only, a barrier before every
//! draw, or another pipeline or root signature every draw. Timed on the card
//! by one pair of timestamps around the whole batch.
//!
//! The rows a vertex can have are bounded by the mesh outputs' 32 KiB: 4, 8
//! and 12 at maxima of 128 (20 would need maxima of 64).
//!
//! Needs a card with mesh shaders and the Windows SDK's `dxc.exe`; run by
//! name, no game needed:
//! `cargo test -p mudskipper-gpu --release -- --ignored mesh_shape_cost --nocapture`

use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::bare_cost::{buffer, heap, texture};
use super::call_cost::dxc_tool;

/// Mesh draws in a batch.
const CALLS: u32 = 4_000;
const WIDTH: u32 = 2560;
const HEIGHT: u32 = 1440;
/// Root constants the programs declare, as in `call_cost`.
const CONSTANTS: u32 = 48;
/// The lanes of a group, and the vertices it writes (half as many
/// triangles).
const LANES: u32 = 128;

/// A program of [`LANES`] lanes: `MOST` vertices and primitives declared,
/// `ROWS` attribute rows besides the position, one of two root signatures
/// (`OTHER`); each lane writes a vertex of a small triangle (a few pixels)
/// at a place of its own, and the pixel programs read every row.
const SOURCE: &str = r#"
#ifdef OTHER
#define RS "RootConstants(num32BitConstants=48, b0), DescriptorTable(SRV(t0)), RootConstants(num32BitConstants=1, b1)"
#else
#define RS "RootConstants(num32BitConstants=48, b0), DescriptorTable(SRV(t0))"
#endif
cbuffer Set : register(b0) { uint4 c[12]; };
Texture2D<float4> image : register(t0);
struct V { float4 at : SV_Position; float4 a[ROWS] : ATTR; };
[RootSignature(RS)]
[outputtopology("triangle")]
[numthreads(LANES, 1, 1)]
void tri(uint i : SV_GroupThreadID, uint g : SV_GroupID, out vertices V v[MOST], out indices uint3 t[MOST]) {
    SetMeshOutputCounts(LANES, LANES / 2);
    uint cell = (g * 61 + i / 3 + (c[0].x & 1)) % 2304;
    float2 at = float2(cell % 64, cell / 64) / float2(64.0, 36.0) * 1.8 - 0.9;
    float2 corner = float2((i % 3) == 1, (i % 3) == 2) * 0.002;
    v[i].at = float4(at + corner, 0.5, 1.0);
    [unroll]
    for (uint r = 0; r < ROWS; r++) {
        v[i].a[r] = float4(i, r, g, c[r % 12].x);
    }
    if (i < LANES / 2) {
        uint first = (i * 2) % LANES;
        t[i] = uint3(first, (first + 1) % LANES, (first + 2) % LANES);
    }
}
[RootSignature(RS)]
float4 first(V v) : SV_Target {
    float4 s = image.Load(int3(0, 0, 0));
    [unroll]
    for (uint r = 0; r < ROWS; r++) {
        s += v.a[r];
    }
    return s;
}
[RootSignature(RS)]
float4 second(V v) : SV_Target {
    float4 s = 1.0 - image.Load(int3(0, 0, 0));
    [unroll]
    for (uint r = 0; r < ROWS; r++) {
        s -= v.a[r];
    }
    return s;
}
"#;

/// A program's shape: declared maxima, rows of a vertex (with its
/// position), and whether it has the other root signature.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shape {
    most: u32,
    rows: u32,
    other_root: bool,
}

/// [`SOURCE`]'s `entry` for `profile` and `shape`.
fn compiled(tool: &std::path::Path, entry: &str, profile: &str, shape: Shape) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!(
        "mudskipper-shape-cost-{}-{entry}-{}-{}-{}",
        std::process::id(),
        shape.most,
        shape.rows,
        u8::from(shape.other_root)
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let source = dir.join("shape.hlsl");
    std::fs::write(&source, SOURCE).ok()?;
    let out = dir.join(format!("{entry}.dxil"));
    let mut command = std::process::Command::new(tool);
    command
        .args(["-nologo", "-T", profile, "-E", entry])
        .arg(format!("-DLANES={LANES}"))
        .arg(format!("-DMOST={}", shape.most))
        .arg(format!("-DROWS={}", shape.rows - 1));
    if shape.other_root {
        command.arg("-DOTHER=1");
    }
    let status = command.arg("-Fo").arg(&out).arg(&source).status().ok()?;
    let code = if status.success() { std::fs::read(&out).ok() } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    code
}

#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

/// A mesh pipeline of `ms` and `ps` (none: depth only, written).
fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, ms: &[u8], ps: Option<&[u8]>) -> Option<ID3D12PipelineState> {
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].RenderTargetWriteMask = 0xf;
    let mut formats = [DXGI_FORMAT(0); 8];
    if ps.is_some() {
        formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    }
    let mut stream = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, code(ms)),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps.map(code).unwrap_or_default()),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, blend),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, u32::MAX),
        raster: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
        ),
        // Tested and not written with a pixel program; written depth only.
        depth: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: if ps.is_some() { D3D12_DEPTH_WRITE_MASK_ZERO } else { D3D12_DEPTH_WRITE_MASK_ALL },
                DepthFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
                ..Default::default()
            },
        ),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: u32::from(ps.is_some()) },
        ),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, DXGI_FORMAT_D32_FLOAT),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }),
    };
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<Stream>(),
        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
    };
    let device = device.cast::<ID3D12Device2>().ok()?;
    // SAFETY: the stream holds whole subobjects pointing at live data.
    unsafe { device.CreatePipelineState(&desc) }.ok()
}

/// A pipeline of the rig: its root signature, the pipeline, its twin (the
/// other pixel program) and whether it draws depth only.
struct Pipe {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    twin: Option<ID3D12PipelineState>,
    depth_only: bool,
}

/// What is recorded before every draw of a batch.
#[derive(Clone, Copy, PartialEq)]
enum Extra {
    Nothing,
    /// A UAV barrier of everything (the card drains, as around a clamp
    /// pass).
    Barrier,
    /// The twin pipeline, the root constants and the table set again.
    Pipeline,
    /// The other root signature's pipeline (index given), with its root
    /// signature, the root constants and the table set again.
    Root(usize),
}

struct Rig {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList6,
    fence: ID3D12Fence,
    submitted: u64,
    event: HANDLE,
    pipes: Vec<(Shape, Pipe)>,
    _kept: Vec<ID3D12Resource>,
    _target_heaps: [ID3D12DescriptorHeap; 2],
    heaps: [Option<ID3D12DescriptorHeap>; 2],
    table: D3D12_GPU_DESCRIPTOR_HANDLE,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    depth_written: D3D12_CPU_DESCRIPTOR_HANDLE,
    depth_tested: D3D12_CPU_DESCRIPTOR_HANDLE,
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    card: String,
}

/// What failed, by the line of this file.
fn why<T>(x: Option<T>, line: u32) -> Result<T, String> {
    x.ok_or_else(|| format!("shape_cost.rs line {line}"))
}

impl Rig {
    /// The default adapter and a pipeline of each of `shapes` (with
    /// `depth_only` for those so marked); why not without one, on a
    /// software adapter, without mesh shaders or without `dxc.exe`.
    fn new(shapes: &[(Shape, bool)]) -> Result<Self, String> {
        let tool = why(dxc_tool(), line!())?;
        // SAFETY: plain object creation on a device of our own; the views are
        // made in heaps that live as long as the rig.
        unsafe {
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(|e| e.to_string())?;
            let device = why(device, line!())?;
            let desc = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
                .and_then(|a| a.cast::<IDXGIAdapter1>())
                .and_then(|a| a.GetDesc1())
                .map_err(|e| e.to_string())?;
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                return Err("a software adapter".into());
            }
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS7,
                    std::ptr::from_mut(&mut options).cast(),
                    size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS7>() as u32,
                )
                .map_err(|e| e.to_string())?;
            if options.MeshShaderTier == D3D12_MESH_SHADER_TIER_NOT_SUPPORTED {
                return Err("no mesh shaders".into());
            }
            let card = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(|e| e.to_string())?;
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList6 = device
                .CreateCommandList::<_, _, ID3D12GraphicsCommandList>(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .and_then(|l| l.cast())
                .map_err(|e| e.to_string())?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;

            let mut pipes = Vec::new();
            for &(shape, depth_only) in shapes {
                let ms = why(compiled(&tool, "tri", "ms_6_5", shape), line!())?;
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &ms[..]).map_err(|e| e.to_string())?;
                let pipe = if depth_only {
                    Pipe { pso: why(pipeline(&device, &root, &ms, None), line!())?, root, twin: None, depth_only }
                } else {
                    let first = why(compiled(&tool, "first", "ps_6_5", shape), line!())?;
                    let second = why(compiled(&tool, "second", "ps_6_5", shape), line!())?;
                    Pipe {
                        pso: why(pipeline(&device, &root, &ms, Some(&first)), line!())?,
                        twin: Some(why(pipeline(&device, &root, &ms, Some(&second)), line!())?),
                        root,
                        depth_only,
                    }
                };
                pipes.push((shape, pipe));
            }

            let size = (WIDTH, HEIGHT);
            let colour = texture(&device, size, DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATE_RENDER_TARGET);
            let depth = texture(&device, size, DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_DEPTH_WRITE);
            let image = texture(&device, (4, 4), DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
            let back = buffer(&device, 16, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut stamps: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut stamps)
                .map_err(|e| e.to_string())?;
            let stamps = why(stamps, line!())?;

            let rtvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false);
            let target = rtvs.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&colour, None, target);
            let dsvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 2, false);
            let dsv_step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) as usize;
            let depth_written = dsvs.GetCPUDescriptorHandleForHeapStart();
            let mut depth_tested = depth_written;
            depth_tested.ptr += dsv_step;
            device.CreateDepthStencilView(&depth, None, depth_written);
            let tested = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT_D32_FLOAT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH,
                ..Default::default()
            };
            device.CreateDepthStencilView(&depth, Some(&tested), depth_tested);
            let views = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 1, true);
            let samplers = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 1, true);
            device.CreateShaderResourceView(&image, None, views.GetCPUDescriptorHandleForHeapStart());
            let table = views.GetGPUDescriptorHandleForHeapStart();
            list.ClearRenderTargetView(target, &[0.0; 4], None);
            list.ClearDepthStencilView(depth_written, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
            let mut rig = Rig {
                queue,
                allocator,
                list,
                fence,
                submitted: 0,
                event,
                pipes,
                _kept: vec![colour, depth, image],
                _target_heaps: [rtvs, dsvs],
                heaps: [Some(views), Some(samplers)],
                table,
                target,
                depth_written,
                depth_tested,
                stamps,
                back,
                card,
            };
            rig.finish();
            Ok(rig)
        }
    }

    /// Closes the open list, runs it, waits for the card and opens the list
    /// again.
    fn finish(&mut self) {
        self.submitted += 1;
        // SAFETY: our list, queue and fence; the allocator is reset only
        // after the card finished everything recorded from it.
        unsafe {
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            self.queue.Signal(&self.fence, self.submitted).unwrap();
            self.fence.SetEventOnCompletion(self.submitted, self.event).unwrap();
            WaitForSingleObject(self.event, INFINITE);
            self.allocator.Reset().unwrap();
            self.list.Reset(&self.allocator, None).unwrap();
        }
    }

    /// One batch of [`CALLS`] draws of pipeline `at`, `groups` groups each,
    /// with `extra` before every draw: the microseconds a draw took on the
    /// card.
    fn batch(&mut self, at: usize, groups: u32, extra: Extra) -> f64 {
        let l = self.list.clone();
        let values = [2u32; CONSTANTS as usize];
        let pipe = &self.pipes[at].1;
        // SAFETY: an open list with everything a draw needs set before each;
        // our query heap and read-back buffer; live views.
        unsafe {
            let set = |root: &ID3D12RootSignature, pso: &ID3D12PipelineState, with_root: bool| {
                if with_root {
                    l.SetGraphicsRootSignature(root);
                }
                l.SetPipelineState(pso);
                l.SetGraphicsRoot32BitConstants(0, CONSTANTS, values.as_ptr().cast(), 0);
                l.SetGraphicsRootDescriptorTable(1, self.table);
            };
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            l.SetDescriptorHeaps(&self.heaps);
            set(&pipe.root, &pipe.pso, true);
            if pipe.depth_only {
                l.OMSetRenderTargets(0, None, false, Some(&self.depth_written));
            } else {
                l.OMSetRenderTargets(1, Some(&self.target), false, Some(&self.depth_tested));
            }
            l.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: WIDTH as f32, Height: HEIGHT as f32, MinDepth: 0.0, MaxDepth: 1.0 }]);
            l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: WIDTH as i32, bottom: HEIGHT as i32 }]);
            let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
            for n in 0..CALLS {
                let odd = n % 2 == 1;
                match extra {
                    Extra::Nothing => {}
                    Extra::Barrier => l.ResourceBarrier(std::slice::from_ref(&barrier)),
                    Extra::Pipeline => match (&pipe.twin, odd) {
                        (Some(twin), true) => set(&pipe.root, twin, false),
                        _ => set(&pipe.root, &pipe.pso, false),
                    },
                    Extra::Root(other) => {
                        let p = if odd { &self.pipes[other].1 } else { pipe };
                        set(&p.root, &p.pso, true);
                    }
                }
                l.DispatchMesh(groups, 1, 1);
            }
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            l.ResolveQueryData(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.back, 0);
        }
        self.finish();
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: 16 };
        // SAFETY: a read-back buffer the finished list resolved two
        // timestamps into.
        let ticks = unsafe {
            self.back.Map(0, Some(&range), Some(&mut data)).unwrap();
            let stamps = std::slice::from_raw_parts(data.cast::<u64>(), 2).to_vec();
            self.back.Unmap(0, None);
            stamps[1].saturating_sub(stamps[0])
        };
        // SAFETY: a plain query of our queue.
        let frequency = unsafe { self.queue.GetTimestampFrequency() }.unwrap_or(1).max(1);
        ticks as f64 * 1e6 / frequency as f64 / f64::from(CALLS)
    }
}

#[test]
#[ignore = "a measurement on the card: run it by name with --ignored --nocapture"]
fn mesh_shape_cost() {
    let base = Shape { most: 128, rows: 4, other_root: false };
    let shapes = [
        (base, false),
        (Shape { most: 256, ..base }, false),
        (Shape { rows: 8, ..base }, false),
        (Shape { rows: 12, ..base }, false),
        (base, true),
        (Shape { other_root: true, ..base }, false),
    ];
    let mut rig = match Rig::new(&shapes) {
        Ok(rig) => rig,
        Err(why) => {
            eprintln!("skipped (no hardware adapter with mesh shaders, or no dxc.exe in the Windows SDK): {why}");
            return;
        }
    };
    eprintln!(
        "mesh shape cost on {}: {CALLS} direct mesh draws of {LANES} lanes writing {LANES} small vertices and {} triangles into {WIDTH}x{HEIGHT}, three batches each, the least kept",
        rig.card,
        LANES / 2
    );
    // The first batch pays for whatever the driver does at first use.
    rig.batch(0, 1, Extra::Nothing);
    let variants: [(&str, usize, u32, Extra); 11] = [
        ("(a) maxima 128, 4 rows, 1 group a draw", 0, 1, Extra::Nothing),
        ("(b) maxima 256", 1, 1, Extra::Nothing),
        ("(c) 8 rows", 2, 1, Extra::Nothing),
        ("(d) 12 rows", 3, 1, Extra::Nothing),
        ("(e) 4 groups a draw", 0, 4, Extra::Nothing),
        ("(f) 16 groups a draw", 0, 16, Extra::Nothing),
        ("(g) 64 groups a draw", 0, 64, Extra::Nothing),
        ("(h) depth only, written, no pixel program", 4, 1, Extra::Nothing),
        ("(i) a UAV barrier of everything before every draw", 0, 1, Extra::Barrier),
        ("(j) another pipeline every draw, constants and table set again", 0, 1, Extra::Pipeline),
        ("(k) another root signature and pipeline every draw, constants and table set again", 0, 1, Extra::Root(5)),
    ];
    let mut least = Vec::new();
    for (name, at, groups, extra) in variants {
        let mut runs: Vec<f64> = (0..3).map(|_| rig.batch(at, groups, extra)).collect();
        runs.sort_by(f64::total_cmp);
        let per_group = if groups > 1 { format!(", {:.3} a group", runs[0] / f64::from(groups)) } else { String::new() };
        eprintln!(
            "{name}: {:.3} microseconds a draw on the card{per_group} (the three: {:.3}, {:.3}, {:.3})",
            runs[0], runs[0], runs[1], runs[2]
        );
        least.push(runs[0]);
    }
    assert!(least.iter().all(|us| us.is_finite() && *us > 0.0), "the card gave no time for a batch");
}
