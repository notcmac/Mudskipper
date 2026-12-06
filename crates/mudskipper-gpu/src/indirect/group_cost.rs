//! What a heavy mesh group costs this card, and what of it makes it cost
//! (the combined GPU plan, after 1d: "the card is busy but waiting"): a
//! measurement, not a check (it asserts only that the card answered).
//!
//! The title's main world program (`MS_VS_TransformD + PS_DeferredTextured`)
//! translates to a mesh stage of some 12,700 instructions with about 600
//! buffer loads, 128 lanes a group and 33 dwords a vertex out (the
//! recorder's DXIL line). Its draws run one group or a few; its largest,
//! some 150 groups, cost about 1 µs a group on the card, against 0.036 µs
//! for the bench's light program (`shape_cost`). Each variant here is a
//! stand-in of that shape, written in HLSL (no game data), changed in one
//! way: its loads made fewer, per lane, each after the one before, or each
//! behind a branch of its own; fewer values kept live (registers) or more;
//! less arithmetic; fewer outputs. Each is drawn as many one-group draws
//! and as fewer 64-group draws, timed on the card by one pair of
//! timestamps around the whole batch; what a group costs is told both
//! ways, so that one-group draws that only wait (the card idle beside
//! them) show as costing more a group than full ones.
//!
//! Needs a card with mesh shaders and the Windows SDK's `dxc.exe`; run by
//! name, no game needed:
//! `cargo test -p mudskipper-gpu --release -- --ignored mesh_group_cost --nocapture`

use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::bare_cost::{buffer, heap, texture};
use super::call_cost::dxc_tool;

const WIDTH: u32 = 2560;
const HEIGHT: u32 = 1440;
/// Root constants the programs declare, as in `call_cost`.
const CONSTANTS: u32 = 48;
/// The lanes of a group, and the vertices it writes (half as many
/// triangles), as the title's main world program.
const LANES: u32 = 128;
/// Bytes of the buffer the loads read.
const DATA: u64 = 1 << 20;

/// The stand-in: `STEPS` steps, each a load (the first `LOADS`; `MODE` 0
/// at an address the same in every lane, 1 at one of the lane's own, 2 and
/// 3 the same each made from the value the load before gave; with `SPLIT`
/// each behind a branch on a root constant that is always taken) and `ALU`
/// multiply-adds; `LIVE` four-value accumulators kept to the end (the
/// registers it needs); `ROWS` attribute rows a vertex besides the
/// position. Root constants: c[1].x 0, c[2].x 1.0, c[3].x all ones.
const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=48, b0), DescriptorTable(SRV(t0, numDescriptors=2))"
cbuffer Set : register(b0) { uint4 c[12]; };
Texture2D<float4> image : register(t0);
ByteAddressBuffer data : register(t1);
struct V { float4 at : SV_Position; float4 a[ROWS] : ATTR; };

uint address(uint k, uint i, uint before) {
#if MODE == 0
    return (k * 16) & 0xFFFF0;
#elif MODE == 1
    return (k * 16 + i * 4) & 0xFFFFC;
#elif MODE == 2
    return (k * 16 + (before & c[1].x)) & 0xFFFF0;
#else
    return (k * 16 + i * 4 + (before & c[1].x)) & 0xFFFFC;
#endif
}

[RootSignature(RS)]
[outputtopology("triangle")]
[numthreads(LANES, 1, 1)]
void tri(uint i : SV_GroupThreadID, uint g : SV_GroupID, out vertices V v[LANES], out indices uint3 t[LANES]) {
    SetMeshOutputCounts(LANES, LANES / 2);
    float4 acc[LIVE];
    [unroll]
    for (uint r = 0; r < LIVE; r++) {
        acc[r] = float4(i + r, r, g, asfloat(c[2].x) * r);
    }
    uint before = 0;
    float x = asfloat(c[2].x) + i;
    float y = asfloat(c[2].x) - i;
    [unroll]
    for (uint k = 0; k < STEPS; k++) {
        if (k < LOADS) {
#if SPLIT
            [branch]
            if ((c[3].x >> (k & 31)) & 1)
#endif
            {
                uint w = data.Load(address(k, i, before));
                before = w;
                acc[k % LIVE].x += asfloat(w);
            }
        }
        [unroll]
        for (uint q = 0; q < ALU; q++) {
            x = mad(x, acc[(k + q) % LIVE].y, 0.5);
            y = mad(y, acc[(k + q + 1) % LIVE].w, -0.25);
            acc[(k + q) % LIVE].z += x;
            acc[(k + q + 1) % LIVE].w += y;
        }
    }
    uint cell = (g * 61 + i / 3 + (c[0].x & 1)) % 2304;
    float2 at = float2(cell % 64, cell / 64) / float2(64.0, 36.0) * 1.8 - 0.9;
    float2 corner = float2((i % 3) == 1, (i % 3) == 2) * 0.002;
    v[i].at = float4(at + corner, 0.5, 1.0);
    [unroll]
    for (uint r = 0; r < ROWS; r++) {
        float4 s = 0;
        [unroll]
        for (uint j = r; j < LIVE; j += ROWS) {
            s += acc[j];
        }
        v[i].a[r] = s;
    }
    if (i < LANES / 2) {
        uint first = (i * 2) % LANES;
        t[i] = uint3(first, (first + 1) % LANES, (first + 2) % LANES);
    }
}

[RootSignature(RS)]
float4 shade(V v) : SV_Target {
    float4 s = image.Load(int3(0, 0, 0));
    [unroll]
    for (uint r = 0; r < ROWS; r++) {
        s += v.a[r];
    }
    return s;
}
"#;

/// A stand-in's shape ([`SOURCE`]'s defines).
#[derive(Clone, Copy, PartialEq, Debug)]
struct Shape {
    steps: u32,
    loads: u32,
    mode: u32,
    split: bool,
    alu: u32,
    live: u32,
    rows: u32,
}

/// [`SOURCE`]'s `entry` for `profile` and `shape`.
fn compiled(tool: &std::path::Path, entry: &str, profile: &str, shape: Shape) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!(
        "mudskipper-group-cost-{}-{entry}-{}-{}-{}-{}-{}-{}-{}",
        std::process::id(),
        shape.steps,
        shape.loads,
        shape.mode,
        u8::from(shape.split),
        shape.alu,
        shape.live,
        shape.rows
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let source = dir.join("group.hlsl");
    std::fs::write(&source, SOURCE).ok()?;
    let out = dir.join(format!("{entry}.dxil"));
    let status = std::process::Command::new(tool)
        .args(["-nologo", "-T", profile, "-E", entry])
        .arg(format!("-DLANES={LANES}"))
        .arg(format!("-DSTEPS={}", shape.steps))
        .arg(format!("-DLOADS={}", shape.loads))
        .arg(format!("-DMODE={}", shape.mode))
        .arg(format!("-DSPLIT={}", u8::from(shape.split)))
        .arg(format!("-DALU={}", shape.alu))
        .arg(format!("-DLIVE={}", shape.live))
        .arg(format!("-DROWS={}", shape.rows))
        .arg("-Fo")
        .arg(&out)
        .arg(&source)
        .status()
        .ok()?;
    let code = if status.success() { std::fs::read(&out).ok() } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    code
}

#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

/// A mesh pipeline of `ms` and `ps`, one colour target, depth tested.
fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, ms: &[u8], ps: &[u8]) -> Option<ID3D12PipelineState> {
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
    formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    let mut stream = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, code(ms)),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, code(ps)),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, blend),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, u32::MAX),
        raster: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
        ),
        depth: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL,
            D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
                ..Default::default()
            },
        ),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: 1 },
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

struct Rig {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList6,
    fence: ID3D12Fence,
    submitted: u64,
    event: HANDLE,
    pipes: Vec<(ID3D12RootSignature, ID3D12PipelineState)>,
    _kept: Vec<ID3D12Resource>,
    _target_heaps: [ID3D12DescriptorHeap; 2],
    heaps: [Option<ID3D12DescriptorHeap>; 2],
    table: D3D12_GPU_DESCRIPTOR_HANDLE,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    depth: D3D12_CPU_DESCRIPTOR_HANDLE,
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    card: String,
}

/// What failed, by the line of this file.
fn why<T>(x: Option<T>, line: u32) -> Result<T, String> {
    x.ok_or_else(|| format!("group_cost.rs line {line}"))
}

impl Rig {
    /// The default adapter and a pipeline of each of `shapes`; why not
    /// without one, on a software adapter, without mesh shaders or without
    /// `dxc.exe`.
    fn new(shapes: &[Shape]) -> Result<Self, String> {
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
            for &shape in shapes {
                let ms = why(compiled(&tool, "tri", "ms_6_5", shape), line!())?;
                let ps = why(compiled(&tool, "shade", "ps_6_5", shape), line!())?;
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &ms[..]).map_err(|e| e.to_string())?;
                let pso = why(pipeline(&device, &root, &ms, &ps), line!())?;
                pipes.push((root, pso));
            }

            let size = (WIDTH, HEIGHT);
            let colour = texture(&device, size, DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATE_RENDER_TARGET);
            let depth = texture(&device, size, DXGI_FORMAT_D32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_STATE_DEPTH_READ);
            let image = texture(&device, (4, 4), DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
            // (A committed buffer starts zeroed: every load reads 0.)
            let data = buffer(&device, DATA, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
            let back = buffer(&device, 16, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut stamps: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut stamps)
                .map_err(|e| e.to_string())?;
            let stamps = why(stamps, line!())?;

            let rtvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false);
            let target = rtvs.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&colour, None, target);
            let dsvs = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV, 1, false);
            let depth_view = dsvs.GetCPUDescriptorHandleForHeapStart();
            let read_only = D3D12_DEPTH_STENCIL_VIEW_DESC {
                Format: DXGI_FORMAT_D32_FLOAT,
                ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH,
                ..Default::default()
            };
            device.CreateDepthStencilView(&depth, Some(&read_only), depth_view);
            let views = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2, true);
            let samplers = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 1, true);
            let first = views.GetCPUDescriptorHandleForHeapStart();
            device.CreateShaderResourceView(&image, None, first);
            let mut second = first;
            second.ptr += device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: (DATA / 4) as u32, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAG_RAW },
                },
            };
            device.CreateShaderResourceView(&data, Some(&raw), second);
            let table = views.GetGPUDescriptorHandleForHeapStart();
            list.ClearRenderTargetView(target, &[0.0; 4], None);
            let mut rig = Rig {
                queue,
                allocator,
                list,
                fence,
                submitted: 0,
                event,
                pipes,
                _kept: vec![colour, depth, image, data],
                _target_heaps: [rtvs, dsvs],
                heaps: [Some(views), Some(samplers)],
                table,
                target,
                depth: depth_view,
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

    /// One batch of `calls` draws of pipeline `at`, `groups` groups each:
    /// the microseconds a group took on the card.
    fn batch(&mut self, at: usize, calls: u32, groups: u32) -> f64 {
        let l = self.list.clone();
        let mut values = [2u32; CONSTANTS as usize];
        values[4] = 0;
        values[8] = 1.0f32.to_bits();
        values[12] = u32::MAX;
        let (root, pso) = &self.pipes[at];
        // SAFETY: an open list with everything a draw needs set; our query
        // heap and read-back buffer; live views.
        unsafe {
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            l.SetDescriptorHeaps(&self.heaps);
            l.SetGraphicsRootSignature(root);
            l.SetPipelineState(pso);
            l.SetGraphicsRoot32BitConstants(0, CONSTANTS, values.as_ptr().cast(), 0);
            l.SetGraphicsRootDescriptorTable(1, self.table);
            l.OMSetRenderTargets(1, Some(&self.target), false, Some(&self.depth));
            l.RSSetViewports(&[D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: WIDTH as f32, Height: HEIGHT as f32, MinDepth: 0.0, MaxDepth: 1.0 }]);
            l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: WIDTH as i32, bottom: HEIGHT as i32 }]);
            for _ in 0..calls {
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
        ticks as f64 * 1e6 / frequency as f64 / f64::from(calls * groups)
    }
}

#[test]
#[ignore = "a measurement on the card: run it by name with --ignored --nocapture"]
fn mesh_group_cost() {
    // The title's main world program, as the recorder counts it: some 600
    // loads in a mesh stage of 12,700 instructions, 33 dwords a vertex out.
    let heavy = Shape { steps: 600, loads: 600, mode: 0, split: false, alu: 4, live: 16, rows: 8 };
    let variants: [(&str, Shape); 12] = [
        ("(a) the stand-in: 600 loads the same in every lane, 4 x 600 multiply-adds a chain, 16 values live, 8 rows", heavy),
        ("(b) loads at each lane's own address", Shape { mode: 1, ..heavy }),
        ("(c) each load's address from the load before, the same in every lane", Shape { mode: 2, ..heavy }),
        ("(d) each load's address from the load before, each lane's own", Shape { mode: 3, ..heavy }),
        ("(e) each load behind a branch of its own (always taken)", Shape { split: true, ..heavy }),
        ("(f) 150 loads", Shape { loads: 150, ..heavy }),
        ("(g) no loads", Shape { loads: 0, ..heavy }),
        ("(h) a quarter of the arithmetic", Shape { alu: 1, ..heavy }),
        ("(i) 4 values live (fewer registers)", Shape { live: 4, rows: 4, ..heavy }),
        ("(j) 48 values live (more registers)", Shape { live: 48, ..heavy }),
        ("(k) 2 rows out", Shape { rows: 2, ..heavy }),
        ("(l) light: no loads, no arithmetic", Shape { steps: 1, loads: 0, alu: 0, live: 4, rows: 4, ..heavy }),
    ];
    let shapes: Vec<Shape> = variants.iter().map(|v| v.1).collect();
    let mut rig = match Rig::new(&shapes) {
        Ok(rig) => rig,
        Err(why) => {
            eprintln!("skipped (no hardware adapter with mesh shaders, or no dxc.exe in the Windows SDK): {why}");
            return;
        }
    };
    eprintln!(
        "mesh group cost on {}: stand-ins of {LANES} lanes into {WIDTH}x{HEIGHT}, drawn as 2,000 one-group draws and as 100 draws of 64 groups, three batches each, the least kept; µs a group",
        rig.card
    );
    let mut least = Vec::new();
    for (at, (name, _)) in variants.iter().enumerate() {
        // (The first batch pays for whatever the driver does at first use.)
        rig.batch(at, 20, 1);
        let mut best = |calls, groups| {
            let mut runs: Vec<f64> = (0..3).map(|_| rig.batch(at, calls, groups)).collect();
            runs.sort_by(f64::total_cmp);
            runs[0]
        };
        let one = best(2_000, 1);
        let full = best(100, 64);
        eprintln!("{name}: {one:.3} in one-group draws, {full:.3} in 64-group draws ({:.1}x)", one / full);
        least.push(one);
        least.push(full);
    }
    assert!(least.iter().all(|us| us.is_finite() && *us > 0.0), "the card gave no time for a batch");
}
