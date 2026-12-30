//! The final picture's pass (`shaders/replace/7c649c422f6208e4.pixel.hlsl`) before and after the work
//! nothing read went to where it is read (2026-12-30): both forms draw the same made-up inputs on
//! Windows' software adapter, and every pixel's bits are compared.

use std::path::{Path, PathBuf};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

const WIDTH: u32 = 96;
const HEIGHT: u32 = 72;
const DRAWS: usize = 64;
const TEXELS: usize = (WIDTH * HEIGHT) as usize;

/// What the pass has now, and what stood there before: each of the first occurs once.
const BEFORE: [(&str, &str); 8] = [
    (
        "    float4 _665 = CB4(656);\n",
        "    float4 _647 = CB4(0);\n    float _648 = _647.z;\n    float4 _665 = CB4(656);\n",
    ),
    (
        "    precise float _29 = TEXCOORD.y - _685.w;\n    float _737 = saturate(_29);\n",
        "    precise float _28 = _647.w + 1.0f;\n    precise float _29 = TEXCOORD.y - _685.w;\n    float _737 = saturate(_29);\n    bool _738 = cb.Load(min(cb_base + 1040u, 2147483584u)) != 0u;\n",
    ),
    (
        "    float _744 = saturate(_31);\n",
        "    float _744 = saturate(_31);
    precise float _32 = _28 - heap_tex2d(min(_9.Load(((_499 + 1024u) >> 5u) << 2u), NULL_SLOT)).SampleLevel(_12, float2(TEXCOORD.x, TEXCOORD.y), 0.0f).x;
    precise float _33 = 1.0f / _32;
    precise float _34 = _648 * _33;
    float _748 = ((_648 == 0.0f) || (_33 == 0.0f)) ? 0.0f : _34;
",
    ),
    (
        "    bool _738 = false;
    uint _1453 = 0u;
    uint _1498 = 0u;
    if (!_565)
    {
        _738 = cb.Load(min(cb_base + 1040u, 2147483584u)) != 0u;
        if (_738)
        {
            float4 b0 = heap_buf(min(_9.Load(_502), NULL_SLOT)).Load(0u);
            _1453 = asuint(b0.x);
            _1498 = asuint(b0.y);
        }
        else
        {
            float4 r3e0 = CB4(992);
            _1453 = asuint(r3e0.z);
            _1498 = asuint(r3e0.w);
        }
    }
",
        "    uint _1453;
    uint _1498;
    if (_738)
    {
        float4 b0 = heap_buf(min(_9.Load(_502), NULL_SLOT)).Load(0u);
        _1453 = asuint(b0.x);
        _1498 = asuint(b0.y);
    }
    else
    {
        float4 r3e0 = CB4(992);
        _1453 = asuint(r3e0.z);
        _1498 = asuint(r3e0.w);
    }
",
    ),
    (NOISE, ""),
    ("mad(noise, 2.0f, -1.0f), TEXCOORD.x)", "mad(heap_tex2darr(_2680).Load(int4(uint3(_2633, _2634, _2673), 0u)).x, 2.0f, -1.0f), TEXCOORD.x)"),
    (
        "float _4077 = mad(noise, 2.0f, -1.0f);",
        "float _4077 = mad(heap_tex2darr(_2680).Load(int4(uint3(63u & uint(gl_FragCoord.x), 63u & uint(gl_FragCoord.y), _2673), 0u)).x, 2.0f, -1.0f);",
    ),
    (
        "            float4 _647 = CB4(0);
            float _648 = _647.z;
            precise float _28 = _647.w + 1.0f;
            precise float _32 = _28 - heap_tex2d(min(_9.Load(((_499 + 1024u) >> 5u) << 2u), NULL_SLOT)).SampleLevel(_12, float2(TEXCOORD.x, TEXCOORD.y), 0.0f).x;
            precise float _33 = 1.0f / _32;
            precise float _34 = _648 * _33;
            float _748 = ((_648 == 0.0f) || (_33 == 0.0f)) ? 0.0f : _34;
",
        "",
    ),
];
const NOISE: &str = "    float noise = heap_tex2darr(_2680).Load(int4(uint3(63u & uint(gl_FragCoord.x), 63u & uint(gl_FragCoord.y), _2673), 0u)).x;\n";

/// One wrong form for each thing that moved: a comparison that does not see these sees nothing.
const WRONG: [(&str, &str); 3] = [
    ("    if (!_565)\n", "    if (_565)\n"),
    ("            precise float _28 = _647.w + 1.0f;\n", "            precise float _28 = _647.w + 1.5f;\n"),
    ("int4(uint3(63u & uint(gl_FragCoord.x), 63u & uint(gl_FragCoord.y), _2673), 0u)", "int4(uint3(63u & uint(gl_FragCoord.y), 63u & uint(gl_FragCoord.x), _2673), 0u)"),
];

const VERTEX: &str = "
cbuffer U : register(b0, space0) { float4 ud[3]; };
struct Out { float4 at : SV_Position; float4 a : TEXCOORD0; float b : TEXCOORD1; };
Out main(uint v : SV_VertexID)
{
    float2 uv = float2((v << 1u) & 2u, v & 2u);
    Out o;
    o.at = float4(uv * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    o.a = float4(uv, ud[0][v], 1.0f);
    o.b = ud[1][v];
    return o;
}
";

fn swapped(source: &str, new: &str, old: &str) -> String {
    assert_eq!(source.matches(new).count(), 1, "once in the pass: {new}");
    source.replace(new, old)
}

fn dxc() -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("DXC") {
        return Some(named.into());
    }
    let mut found: Vec<PathBuf> = std::fs::read_dir(r"C:\Program Files (x86)\Windows Kits\10\bin")
        .ok()?
        .flatten()
        .map(|e| e.path().join("x64").join("dxc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}

/// As `apps/cmac/build.rs` compiles it.
fn compile(dxc: &Path, dir: &Path, include: &Path, name: &str, source: &str, args: &[&str]) -> Vec<u8> {
    let (input, output) = (dir.join(format!("{name}.hlsl")), dir.join(format!("{name}.dxil")));
    std::fs::write(&input, source).unwrap();
    let ran = std::process::Command::new(dxc)
        .args(["-nologo", "-E", "main", "-HV", "2021", "-enable-16bit-types", "-O3", "-Qstrip_reflect", "-Qstrip_debug"])
        .args(args)
        .arg("-I")
        .arg(include)
        .arg("-Fo")
        .arg(&output)
        .arg(&input)
        .output()
        .expect("dxc did not start");
    assert!(ran.status.success(), "dxc {name}: {}", String::from_utf8_lossy(&ran.stderr));
    std::fs::read(&output).unwrap()
}

/// The same numbers in every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 24) as u32
    }

    fn unit(&mut self) -> f32 {
        (self.next() & 0xff_ffff) as f32 / 16_777_216.0
    }

    /// Mostly what a constant is; `wild`: now and then what is no number, or none to count with.
    fn number(&mut self, wild: bool) -> f32 {
        match self.next() % 64 {
            0..=5 => 0.0,
            6..=8 => 1.0,
            9 => -0.0,
            10..=14 => self.unit() * 100.0,
            15..=24 => self.unit() * 4.0 - 2.0,
            25 if wild => f32::NAN,
            26 if wild => f32::INFINITY,
            27 if wild => f32::NEG_INFINITY,
            28 if wild => 1.0e-40,
            _ => self.unit(),
        }
    }
}

struct Bed {
    device: ID3D12Device,
    heap: ID3D12DescriptorHeap,
    root: ID3D12RootSignature,
}

impl Bed {
    fn resource(&self, props: D3D12_HEAP_PROPERTIES, desc: D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let mut made = None;
        // SAFETY: initialized descriptions; the out pointer lives through the call.
        unsafe { self.device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
        made.unwrap()
    }

    fn buffer(&self, kind: D3D12_HEAP_TYPE, bytes: u64, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(bytes) };
        self.resource(D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, desc, state)
    }

    fn upload(&self, words: &[u32]) -> ID3D12Resource {
        let made = self.buffer(D3D12_HEAP_TYPE_UPLOAD, words.len() as u64 * 4, D3D12_RESOURCE_STATE_GENERIC_READ);
        // SAFETY: the mapping holds `words.len()` dwords and is let go here.
        unsafe {
            let mut at = std::ptr::null_mut();
            made.Map(0, None, Some(&mut at)).unwrap();
            std::ptr::copy_nonoverlapping(words.as_ptr(), at.cast(), words.len());
            made.Unmap(0, None);
        }
        made
    }

    fn view(&self, slot: u32, resource: &ID3D12Resource, desc: Option<&D3D12_SHADER_RESOURCE_VIEW_DESC>) {
        // SAFETY: `slot` is one of the heap's; the resource lives through the test.
        unsafe {
            let step = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            let at = self.heap.GetCPUDescriptorHandleForHeapStart().ptr + (slot * step) as usize;
            self.device.CreateShaderResourceView(resource, desc.map(|d| d as *const _), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at });
        }
    }

    /// A float texture of made-up texels in the software adapter's own memory, seen through `slot`.
    fn texture(&self, slot: u32, dimension: D3D12_RESOURCE_DIMENSION, size: [u32; 3], numbers: &mut Numbers, wild: bool) -> ID3D12Resource {
        let made = self.resource(
            D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
            D3D12_RESOURCE_DESC {
                Dimension: dimension,
                Width: u64::from(size[0]),
                Height: size[1],
                DepthOrArraySize: size[2] as u16,
                MipLevels: 1,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COMMON,
        );
        let volume = dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
        let (depth, slices) = if volume { (size[2], 1) } else { (1, size[2]) };
        let row = size[0] * 16;
        for slice in 0..slices {
            let texels: Vec<f32> = (0..size[0] * size[1] * depth * 4).map(|_| numbers.number(wild)).collect();
            // SAFETY: the texels hold the whole subresource at these pitches.
            unsafe {
                made.Map(slice, None, None).unwrap();
                made.WriteToSubresource(slice, None, texels.as_ptr().cast(), row, row * size[1]).unwrap();
                made.Unmap(slice, None);
            }
        }
        self.view(slot, &made, None);
        made
    }
}

fn root_signature(device: &ID3D12Device) -> ID3D12RootSignature {
    let srv = |register| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 1 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 12 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        srv(252),
        srv(253),
    ];
    let (clamp, wrap) = (D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_TEXTURE_ADDRESS_MODE_WRAP);
    let (point, linear) = (D3D12_FILTER_MIN_MAG_MIP_POINT, D3D12_FILTER_MIN_MAG_MIP_LINEAR);
    let samplers = [(0, point, clamp), (1, linear, clamp), (2, linear, wrap)].map(|(register, filter, address)| D3D12_STATIC_SAMPLER_DESC {
        Filter: filter,
        AddressU: address,
        AddressV: address,
        AddressW: address,
        MaxLOD: f32::MAX,
        ShaderRegister: register,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        ..Default::default()
    });
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
    };
    let mut blob = None;
    // SAFETY: the description points at live parameters and samplers; the blob is read while held.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        device.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize())).unwrap()
    }
}

fn pipeline(bed: &Bed, vertex: &[u8], pixel: &[u8]) -> windows::core::Result<ID3D12PipelineState> {
    let code = |code: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() };
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed pointer, never released by the description.
        pRootSignature: unsafe { std::mem::transmute_copy(&bed.root) },
        VS: code(vertex),
        PS: code(pixel),
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
    desc.RTVFormats[0] = DXGI_FORMAT_R32G32B32A32_FLOAT;
    // SAFETY: the code and the root signature live through the call.
    unsafe { bed.device.CreateGraphicsPipelineState(&desc) }
}

/// Table bytes of the pass's textures: table B, but the last, which is table A's.
const FLAT: [u32; 9] = [0x400, 0x4c0, 0x80, 0x480, 0x100, 0x3a0, 0x4e0, 0x460, 0x420];
const VOLUMES: [u32; 5] = [0x4a0, 0x240, 0x300, 0xc0, 0x3e0];
const LINES: [u32; 3] = [0x1c0, 0x2c0, 0xa0];
const LAYERS: u32 = 0x2a0;
const EACH: u32 = 4;
/// One draw's buffers, 0x800 bytes each: the constants, table B +0x500, +0x520, +0x60, table A +0x80 and
/// +0xc0, all raw; table B +0 and +0x20 by format.
const REGION: usize = 0x200;
const REGIONS: usize = 8;
/// One draw's two tables, 0x1000 bytes each: a list word for every 32.
const TABLE: usize = 0x80;

/// Draws every form with the same `DRAWS` sets of inputs: the target's words, form by form; and for each set
/// whether dword 0x514 is not 0.
fn drawn(bed: &Bed, forms: &[ID3D12PipelineState]) -> (Vec<Vec<u32>>, Vec<bool>) {
    let mut numbers = Numbers(0x7c64_9c42_2f62_08e4);
    let textures: Vec<ID3D12Resource> = (0..EACH)
        .flat_map(|i| {
            let wild = i == 3;
            [
                bed.texture(i, D3D12_RESOURCE_DIMENSION_TEXTURE2D, [16, 16, 1], &mut numbers, wild),
                bed.texture(EACH + i, D3D12_RESOURCE_DIMENSION_TEXTURE3D, [8, 8, 8], &mut numbers, wild),
                bed.texture(2 * EACH + i, D3D12_RESOURCE_DIMENSION_TEXTURE1D, [32, 1, 1], &mut numbers, wild),
                bed.texture(3 * EACH + i, D3D12_RESOURCE_DIMENSION_TEXTURE2D, [64, 64, 32], &mut numbers, false),
            ]
        })
        .collect();

    let (mut data, mut lists, mut roots, mut modes) = (Vec::new(), vec![0u32; DRAWS * 2 * TABLE], Vec::new(), Vec::new());
    for draw in 0..DRAWS {
        let wild = draw % 8 == 7;
        let at = data.len();
        data.extend((0..REGION * REGIONS).map(|_| numbers.number(wild).to_bits()));
        let mut set = |region: usize, byte: usize, word: u32| data[at + region * REGION + byte / 4] = word;
        // The dwords the pass branches on: each at 0 and not 0.
        let new_curve = draw % 2 == 1;
        set(0, 0x514, u32::from(new_curve));
        for byte in [0x410, 0x40c, 0x500, 0x26c, 0x3c0] {
            set(0, byte, if numbers.next() % 2 == 0 { 0 } else { 0.75f32.to_bits() });
        }
        set(1, 0xc, numbers.next() % 2);
        // The grade's count: 1 in three of four, so that the depth is read.
        set(3, 0, u32::from(numbers.next() % 4 != 0));
        set(4, 0, (0.25 + numbers.unit()).to_bits());
        modes.push(new_curve);

        let first = 4 * EACH + (draw * REGIONS) as u32;
        let (a, b) = (draw * 2 * TABLE, (draw * 2 + 1) * TABLE);
        let mut word = |table: usize, byte: u32, slot: u32| lists[table + byte as usize / 32] = slot;
        for (kind, places) in [&FLAT[..], &VOLUMES, &LINES].into_iter().enumerate() {
            for &byte in places {
                // (The fourth of each kind holds what is no number: for the wild draws alone.)
                word(b, byte, kind as u32 * EACH + numbers.next() % if wild { EACH } else { EACH - 1 });
            }
        }
        word(a, LAYERS, 3 * EACH + numbers.next() % EACH);
        for (region, (table, byte)) in [(b, 0x540), (b, 0x500), (b, 0x520), (b, 0x60), (a, 0x80), (a, 0xc0), (b, 0), (b, 0x20)].into_iter().enumerate() {
            word(table, byte, first + region as u32);
        }
        let mut root = [0u32; 12];
        for value in &mut root[..8] {
            *value = (numbers.unit() * 2.0).to_bits();
        }
        (root[8], root[9]) = (a as u32 * 32, b as u32 * 32);
        roots.push(root);
    }
    let buffer = bed.upload(&data);
    for draw in 0..DRAWS {
        for region in 0..REGIONS {
            let raw = region < 6;
            let words = if raw { 1 } else { 4 };
            bed.view(
                4 * EACH + (draw * REGIONS + region) as u32,
                &buffer,
                Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: if raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT_R32G32B32A32_FLOAT },
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: ((draw * REGIONS + region) * REGION / words) as u64,
                            NumElements: (REGION / words) as u32,
                            StructureByteStride: 0,
                            Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
                        },
                    },
                }),
            );
        }
    }
    let lists = bed.upload(&lists);
    let shifts = bed.upload(&vec![0u32; 4 * EACH as usize + DRAWS * REGIONS]);

    let (rt, copied) = (D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE);
    let target = bed.resource(
        D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(WIDTH),
            Height: HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        },
        rt,
    );
    let picture = TEXELS * 16;
    assert_eq!(picture % D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize, 0);
    let back = bed.buffer(D3D12_HEAP_TYPE_READBACK, (picture * DRAWS * forms.len()) as u64, D3D12_RESOURCE_STATE_COPY_DEST);
    // SAFETY: every resource lives to the fence's wait, and what is recorded names live ones only.
    unsafe {
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue = bed.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let fence: ID3D12Fence = bed.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let allocator: ID3D12CommandAllocator = bed.device.CreateCommandAllocator(kind).unwrap();
        let list: ID3D12GraphicsCommandList = bed.device.CreateCommandList(0, kind, &allocator, None).unwrap();
        let rtvs: ID3D12DescriptorHeap = bed
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .unwrap();
        let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
        bed.device.CreateRenderTargetView(&target, None, rtv);
        list.SetDescriptorHeaps(&[Some(bed.heap.clone())]);
        list.SetGraphicsRootSignature(&bed.root);
        list.SetGraphicsRootShaderResourceView(1, lists.GetGPUVirtualAddress());
        list.SetGraphicsRootShaderResourceView(2, shifts.GetGPUVirtualAddress());
        list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list.RSSetViewports(&[D3D12_VIEWPORT { Width: WIDTH as f32, Height: HEIGHT as f32, MaxDepth: 1.0, ..Default::default() }]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: WIDTH as i32, bottom: HEIGHT as i32 }]);
        for (draw, root) in roots.iter().enumerate() {
            list.SetGraphicsRoot32BitConstants(0, 12, root.as_ptr().cast(), 0);
            for (form, pipeline) in forms.iter().enumerate() {
                list.SetPipelineState(pipeline);
                list.OMSetRenderTargets(1, Some(&rtv), false, None);
                list.ClearRenderTargetView(rtv, &[-7.0; 4], None);
                list.DrawInstanced(3, 1, 0, 0);
                list.ResourceBarrier(&[crate::host::transition(&target, rt, copied)]);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: (picture * (form * DRAWS + draw)) as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                                Width: WIDTH,
                                Height: HEIGHT,
                                Depth: 1,
                                RowPitch: WIDTH * 16,
                            },
                        },
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&target),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                list.ResourceBarrier(&[crate::host::transition(&target, copied, rt)]);
            }
        }
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
        bed.device.GetDeviceRemovedReason().unwrap();
        drop(textures);
        let mut at = std::ptr::null_mut();
        back.Map(0, None, Some(&mut at)).unwrap();
        let words = std::slice::from_raw_parts(at.cast::<u32>(), TEXELS * 4 * DRAWS * forms.len());
        let read = words.chunks_exact(TEXELS * 4 * DRAWS).map(<[u32]>::to_vec).collect();
        back.Unmap(0, Some(&D3D12_RANGE::default()));
        (read, modes)
    }
}

/// The same bits, or neither a number.
fn same(a: u32, b: u32) -> bool {
    a == b || (f32::from_bits(a).is_nan() && f32::from_bits(b).is_nan())
}

#[test]
fn the_final_pictures_pass_draws_the_same_bits_as_before_its_unread_work_moved() {
    let Some(dxc) = dxc() else {
        println!("no dxc.exe (Windows SDK, or DXC=<path>): the picture pass was not drawn");
        return;
    };
    let include = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let source = std::fs::read_to_string(include.join("7c649c422f6208e4.pixel.hlsl")).unwrap().replace("\r\n", "\n");
    let before = BEFORE.iter().fold(source.clone(), |text, (new, old)| swapped(&text, new, old));
    let mut texts = vec![("before".to_owned(), before), ("now".to_owned(), source.clone())];
    texts.extend(WRONG.iter().enumerate().map(|(i, (new, wrong))| (format!("wrong-{i}"), swapped(&source, new, wrong))));

    let dir = std::env::temp_dir().join(format!("cmac-picture-pass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let vertex = compile(&dxc, &dir, &include, "vertex", VERTEX, &["-T", "vs_6_6"]);
    let codes: Vec<Vec<u8>> = texts
        .iter()
        .map(|(name, text)| compile(&dxc, &dir, &include, name, text, &["-T", "ps_6_6", "-DCMAC_USER_ZERO", "-DCMAC_VIEW_HEAP_SIZE=1000000u"]))
        .collect();
    let _ = std::fs::remove_dir_all(&dir);

    let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain making of a device and a heap; the out pointer lives through the call.
    let bed = unsafe {
        let adapter = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter::<IDXGIAdapter>().unwrap();
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        let device = device.unwrap();
        let heap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 4 * EACH + (DRAWS * REGIONS) as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .unwrap();
        Bed { root: root_signature(&device), device, heap }
    };
    let forms: Vec<ID3D12PipelineState> = codes.iter().map(|code| pipeline(&bed, &vertex, code).expect("the software adapter takes the pass")).collect();
    let (read, modes) = drawn(&bed, &forms);

    // Per form and curve: the words that differ from what the pass drew before.
    let words = TEXELS * 4;
    let differ = |form: usize, new_curve: bool| -> usize {
        (0..DRAWS)
            .filter(|&draw| modes[draw] == new_curve)
            .map(|draw| {
                let at = draw * words..(draw + 1) * words;
                read[0][at.clone()].iter().zip(&read[form][at]).filter(|(a, b)| !same(**a, **b)).count()
            })
            .sum()
    };
    for new_curve in [false, true] {
        assert_eq!(differ(1, new_curve), 0, "words that changed, new curve {new_curve}");
        // The inputs make pictures: numbers, and not one number.
        let mut seen: Vec<u32> = (0..DRAWS)
            .filter(|&draw| modes[draw] == new_curve)
            .flat_map(|draw| read[0][draw * words..(draw + 1) * words].iter().copied())
            .filter(|&word| f32::from_bits(word).is_finite())
            .collect();
        let (all, finite) = (DRAWS / 2 * words, seen.len());
        seen.sort_unstable();
        seen.dedup();
        println!("new curve {new_curve}: {all} words, {finite} finite, {} different ones", seen.len());
        assert!(finite * 2 > all && seen.len() > all / 100, "new curve {new_curve}: {finite} of {all}, {} different", seen.len());
    }
    let wrong = [2, 3, 4].map(|form| [differ(form, false), differ(form, true)]);
    println!("words the wrong forms change (old curve, new curve): {wrong:?}");
    assert!(wrong[0][0] > 0, "the exposure is not seen: {wrong:?}");
    assert!(wrong[1][1] > 0, "the depth is not seen: {wrong:?}");
    assert!(wrong[2][0] > 0 && wrong[2][1] > 0, "the noise is not seen: {wrong:?}");
}
