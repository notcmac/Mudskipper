//! B3's hardware tests (design-b3 §11, tests 10-14): the recorder core ([`super::record`])
//! driven on a device of the test's own, with FXC programs, as the game drives it. They need a
//! D3D12 device with enhanced barriers, so they are `#[ignore]` (run them with
//! `cargo test -p cmac-gpu tune::check::hardware_test -- --ignored`), and they skip, never fail,
//! where no such device is.
//!
//! The outputs are a raw buffer (as a root UAV) and mip 1 of a 3-mip `RWTexture2D<float4>` (as a
//! table entry), so the buffer and the texture paths, the footprints and the brackets all run.

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, s};

use super::record::{self, Arena, ComparePass, OutResult, Out, PlainWaits, Ring, Shadow};
use crate::barriers::{self, ACCESS_COPY_SOURCE, LAYOUT_UNORDERED_ACCESS};

/// Threads of one dispatch (16 groups of 64) and the buffer's words.
const THREADS: u32 = 1024;
/// The texture: 32×32 at mip 0, so mip 1 is 16×16 (texels 0..256).
const SIDE: u32 = 32;

struct Stand {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

/// A device with enhanced barriers, or `None` (the test skips).
fn stand() -> Option<Stand> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: the out pointer lives through the call.
    if unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
        eprintln!("skipped: no D3D12 device");
        return None;
    }
    let device = device?;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    // SAFETY: the out structure is the feature's.
    let ok = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, (&raw mut options).cast(), size_of_val(&options) as u32)
    }
    .is_ok();
    if !ok || !options.EnhancedBarriersSupported.as_bool() {
        eprintln!("skipped: the device has no enhanced barriers");
        return None;
    }
    // SAFETY: an initialized description.
    let queue = unsafe {
        device.CreateCommandQueue::<ID3D12CommandQueue>(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .ok()?;
    Some(Stand { device, queue })
}

impl Stand {
    /// Records `record` into a fresh direct list, runs it and waits.
    fn run(&self, record: impl FnOnce(&ID3D12GraphicsCommandList)) {
        // SAFETY: the allocator, list and fence live until the fence is reached.
        unsafe {
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            record(&list);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            self.queue.Signal(&fence, 1).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 10_000), WAIT_OBJECT_0, "the list did not finish");
            CloseHandle(event).unwrap();
            self.device.GetDeviceRemovedReason().unwrap();
        }
    }

    fn texture(&self) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(SIDE),
            Height: SIDE,
            DepthOrArraySize: 1,
            MipLevels: 3,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: initialized descriptions; the out pointer lives through the call.
        unsafe {
            self.device
                .CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, None, &mut made)
                .unwrap()
        };
        made.unwrap()
    }
}

/// The programs' common part: `O` the buffer (root UAV), `T` mip 1 of the texture (table).
/// `body` writes `O` at word `i` and, for `i < 256`, texel `p` of `T`.
fn program(body: &str) -> String {
    format!(
        "RWByteAddressBuffer O : register(u0);
RWTexture2D<float4> T : register(u1);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {{
    uint i = id.x;
    uint2 p = uint2(i % 16, i / 16);
    {body}
}}"
    )
}

/// `f(i)`: the original's values.
const ORIGINAL: &str = "
    O.Store(4 * i, i * 2654435761u ^ 0x9e3779b9u);
    if (i < 256) { T[p] = asfloat(uint4(0x40000000u + i * 3u + 1u, 0x40000000u | (i ^ 0x55u), 0x80000000u, 0x3f800000u + i)); }";

/// The same values another way (an unrolled sum in place of the products).
const EXACT_VARIANT: &str = "
    uint h = 0;
    [unroll] for (uint b = 0; b < 32; b++) { if ((i >> b) & 1) { h += 2654435761u << b; } }
    O.Store(4 * i, h ^ 0x9e3779b9u);
    if (i < 256) { T[p] = asfloat(uint4(0x40000000u + i + i + i + 1u, 0x40000000u | (i ^ 0x55u), 0x80000000u, 0x3f800000u + i)); }";

/// One bit off: bit 0 of word 777 of the buffer and of texel (5, 9)'s first channel.
const ONE_BIT_VARIANT: &str = "
    O.Store(4 * i, (i * 2654435761u ^ 0x9e3779b9u) ^ (i == 777 ? 1u : 0u));
    if (i < 256) { T[p] = asfloat(uint4((0x40000000u + i * 3u + 1u) ^ (i == 9 * 16 + 5 ? 1u : 0u), 0x40000000u | (i ^ 0x55u), 0x80000000u, 0x3f800000u + i)); }";

/// Another NaN payload in buffer word 3, `+0` where the original writes `-0` in word 5, and in the
/// texture's third channel of texel 0. (The texture's first channel is a normal float: with
/// denormals there, as `asfloat(i)`, FXC's program stored the `-0` as `+0`, first run here
/// 2026-12-23. Both runs then store the same, so the check rightly sees no difference.)
const ZERO_NAN_ORIGINAL: &str = "
    O.Store(4 * i, i == 3 ? 0x7fc00001u : i == 5 ? 0x80000000u : i);
    if (i < 256) { T[p] = asfloat(uint4(0x40000000u + i, 0u, i == 0 ? 0x80000000u : 0u, 0u)); }";
const ZERO_NAN_VARIANT: &str = "
    O.Store(4 * i, i == 3 ? 0x7fc00002u : i == 5 ? 0u : i);
    if (i < 256) { T[p] = asfloat(uint4(0x40000000u + i, 0u, 0u, 0u)); }";

/// Read, modify, write: a broken restore would add twice.
const ADD_ONCE: &str = "
    O.Store(4 * i, O.Load(4 * i) + i + 1u);
    if (i < 256) { T[p] = T[p] + float4(1, 2, 3, 4); }";

struct Rig {
    stand: Stand,
    root: ID3D12RootSignature,
    heap: ID3D12DescriptorHeap,
    buffer: ID3D12Resource,
    texture: ID3D12Resource,
    arena: Arena,
    ring: Ring,
    compare: ComparePass,
}

fn rig() -> Option<Rig> {
    let stand = stand()?;
    let d = &stand.device;
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: 1,
        BaseShaderRegister: 1,
        ..Default::default()
    };
    let table = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let root = crate::host::root_signature_from_params(d, &[crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0), table]).unwrap();
    // SAFETY: an initialized description.
    let heap: ID3D12DescriptorHeap = unsafe {
        d.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
    .unwrap();
    let buffer = record::buffer(d, u64::from(THREADS) * 4, D3D12_HEAP_TYPE_DEFAULT, true).unwrap();
    let texture = stand.texture();
    let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 1, PlaneSlice: 0 } },
    };
    // SAFETY: a live texture and the heap's only slot.
    unsafe { d.CreateUnorderedAccessView(&texture, None, Some(&view), heap.GetCPUDescriptorHandleForHeapStart()) };
    Some(Rig {
        arena: Arena::new(d, 1 << 20).unwrap(),
        ring: Ring::new(d).unwrap(),
        compare: ComparePass::new(d).unwrap(),
        stand,
        root,
        heap,
        buffer,
        texture,
    })
}

impl Rig {
    fn pso(&self, body: &str) -> ID3D12PipelineState {
        let code = crate::host::compile(&program(body), s!("main"), s!("cs_5_1")).unwrap();
        // SAFETY: the description and the code live through the call.
        unsafe {
            self.stand
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&self.root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .unwrap()
        }
    }

    fn outs(&self) -> Vec<Out> {
        vec![
            Out::Buffer { buffer: self.buffer.clone(), offset: 0, len: u64::from(THREADS) * 4, root: true, readback: false },
            Out::Texture { texture: self.texture.clone(), subs: smallvec::smallvec![1], layout: LAYOUT_UNORDERED_ACCESS, readback: false },
        ]
    }

    /// One shadow check of `variant` against `original` as check `check` with seq `seq`, then the
    /// outputs' bytes after it: the buffer's words and mip 1's texels (as words). The result must
    /// not be there before the list ran (test 14).
    fn check(&self, original: &str, variant: &str, check: u32, seq: u32) -> (Option<Vec<OutResult>>, record::Plan, Vec<u32>, Vec<u32>) {
        let (o, v) = (self.pso(original), self.pso(variant));
        let outs = self.outs();
        let plan = record::plan(&self.stand.device, &outs, self.arena.budget).unwrap();
        let before = record::results(&self.ring, check, seq, plan.outs);
        assert!(before.is_none(), "a slot held seq {seq} before its list ran");
        let words = u64::from(THREADS) * 4;
        let tex = plan.pieces[1];
        let back_bytes = words.next_multiple_of(512) + tex.pitch * u64::from(tex.rows);
        let readback = record::buffer(&self.stand.device, back_bytes, D3D12_HEAP_TYPE_READBACK, false).unwrap();
        self.stand.run(|list| {
            let list7: ID3D12GraphicsCommandList7 = list.cast().unwrap();
            // SAFETY: an open list; every resource lives through the run.
            unsafe {
                list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
                list.SetComputeRootSignature(&self.root);
                list.SetComputeRootUnorderedAccessView(0, self.buffer.GetGPUVirtualAddress());
                list.SetComputeRootDescriptorTable(1, self.heap.GetGPUDescriptorHandleForHeapStart());
                list.SetPipelineState(&o);
                let shadow = Shadow { list, outs: &outs, plan: &plan, arena: &self.arena, ring: &self.ring, check, seq };
                let waits = PlainWaits(&list7);
                shadow.before(&waits, &v, &o, None, &mut || list.Dispatch(THREADS / 64, 1, 1));
                list.Dispatch(THREADS / 64, 1, 1);
                shadow.after(&waits, &self.compare);
                // The outputs as they are now, for the restore's test.
                record::global(&list7, barriers::Global { sync: [barriers::SYNC_ALL, barriers::SYNC_COPY], access: [barriers::ACCESS_COMMON, barriers::ACCESS_COMMON] });
                list.CopyBufferRegion(&readback, 0, &self.buffer, 0, words);
                let [to, from] = barriers::around(&self.texture, [1, 0, 0, 0, 0, 0], LAYOUT_UNORDERED_ACCESS, ACCESS_COPY_SOURCE);
                barriers::record_textures(list, &[to]);
                let mut fp = tex.footprint.unwrap();
                fp.Offset = words.next_multiple_of(512);
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&readback),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 1 },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                barriers::record_textures(list, &[from]);
            }
        });
        let got = record::results(&self.ring, check, seq, plan.outs).map(|r| r.to_vec());
        let mut mapped = std::ptr::null_mut();
        // SAFETY: a read-back buffer the finished list wrote.
        let (buffer, texels) = unsafe {
            readback.Map(0, None, Some(&mut mapped)).unwrap();
            let all = std::slice::from_raw_parts(mapped.cast::<u32>(), (back_bytes / 4) as usize);
            let buffer = all[..THREADS as usize].to_vec();
            let first = (words.next_multiple_of(512) / 4) as usize;
            let mut texels = Vec::new();
            for row in 0..tex.rows as usize {
                let at = first + row * (tex.pitch / 4) as usize;
                texels.extend_from_slice(&all[at..at + (tex.row_bytes / 4) as usize]);
            }
            readback.Unmap(0, None);
            (buffer, texels)
        };
        (got, plan, buffer, texels)
    }
}

/// Test 10: an exact variant passes on both outputs.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn an_exact_variant_passes() {
    let Some(rig) = rig() else { return };
    let (got, _, _, _) = rig.check(ORIGINAL, EXACT_VARIANT, 0, 1);
    let got = got.expect("the check's result came back");
    assert_eq!(got.len(), 2);
    for r in got {
        assert_eq!((r.differing, r.first), (0, None), "{r:?}");
    }
    // The twin check (V = O) passes too.
    let (got, _, _, _) = rig.check(ORIGINAL, ORIGINAL, 1, 2);
    assert!(got.unwrap().iter().all(|r| r.differing == 0));
}

/// Test 11: a one-bit variant is caught once per output, at its place.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn a_one_bit_variant_is_caught_at_its_offset() {
    let Some(rig) = rig() else { return };
    let (got, plan, _, _) = rig.check(ORIGINAL, ONE_BIT_VARIANT, 2, 3);
    let got = got.expect("the check's result came back");
    assert_eq!((got[0].differing, got[0].xor), (1, 1));
    let spot = record::locate(&plan, 0, got[0].first.unwrap()).unwrap();
    assert_eq!(spot.byte, 777 * 4);
    assert_eq!((got[1].differing, got[1].xor), (1, 1));
    let spot = record::locate(&plan, 1, got[1].first.unwrap()).unwrap();
    assert_eq!((spot.sub, spot.x, spot.y, spot.byte % 16), (1, 5, 9, 0));
}

/// Test 12: after the whole sequence the outputs equal one plain run of the original.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn the_restore_leaves_outputs_as_a_plain_run() {
    let Some(rig) = rig() else { return };
    // (Fresh outputs are zero: committed resources are.)
    let (got, _, buffer, texels) = rig.check(ADD_ONCE, ADD_ONCE, 3, 4);
    assert!(got.unwrap().iter().all(|r| r.differing == 0), "the restore gave the original the variant's inputs back");
    for (i, w) in buffer.iter().enumerate() {
        assert_eq!(*w, i as u32 + 1, "word {i}");
    }
    let one: Vec<u32> = [1.0f32, 2.0, 3.0, 4.0].map(f32::to_bits).to_vec();
    for (t, texel) in texels.chunks(4).enumerate() {
        assert_eq!(texel, &one[..], "texel {t}");
    }
}

/// Test 13: `+0` against `-0`, and two NaN payloads, differ (a raw compare, not a float one).
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn a_negative_zero_and_nan_payload_differ() {
    let Some(rig) = rig() else { return };
    let (got, plan, _, _) = rig.check(ZERO_NAN_ORIGINAL, ZERO_NAN_VARIANT, 4, 5);
    let got = got.expect("the check's result came back");
    assert_eq!((got[0].differing, got[0].first, got[0].xor), (2, Some(3), 3 ^ 0x8000_0000));
    let spot = record::locate(&plan, 0, got[0].first.unwrap()).unwrap();
    assert_eq!(spot.byte, 12);
    assert_eq!((got[1].differing, got[1].xor), (1, 0x8000_0000));
    let spot = record::locate(&plan, 1, got[1].first.unwrap()).unwrap();
    assert_eq!((spot.x, spot.y, spot.byte), (0, 0, 8));
}

/// Test 14: a slot is not taken for a check's result before its list ran (asserted inside
/// `check`), and a later seq in the same ring place replaces it.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn the_seq_tells_a_stale_slot() {
    let Some(rig) = rig() else { return };
    let (got, plan, _, _) = rig.check(ORIGINAL, ORIGINAL, 5, 6);
    assert!(got.is_some());
    // Ring place 5 + RING_CHECKS is the same slots: seq 6 is there, seq 7 is not yet.
    assert!(record::results(&rig.ring, 5 + record::RING_CHECKS, 7, plan.outs).is_none());
    assert!(record::results(&rig.ring, 5 + record::RING_CHECKS, 6, plan.outs).is_some());
}

// ---- B3g: the draw form (the learning plan's §5b, design-px §12; 2026-12-23) ----
//
// A full-screen triangle over two 32×32 `R32_FLOAT` render targets (MRT) and a pixel-stage
// `RWByteAddressBuffer` (a root UAV), drawn directly or through `ExecuteIndirect`, each draw call
// issued by `draws::DrawCall` as the game's are. The targets start in the render-target layout.

use super::draws::DrawCall;

/// The pixel programs' common part: `R0` and `R1` the targets, `U` the pixel UAV at texel
/// index `i` (0..1024).
fn pixel_program(body: &str) -> String {
    format!(
        "RWByteAddressBuffer U : register(u2);
struct Out {{ float r0 : SV_Target0; float r1 : SV_Target1; }};
float4 vs(uint v : SV_VertexID) : SV_Position {{
    float2 t = float2((v << 1) & 2, v & 2);
    return float4(t * float2(2, -2) + float2(-1, 1), 0, 1);
}}
Out ps(float4 at : SV_Position) {{
    uint2 p = uint2(at.xy);
    uint i = p.y * 32 + p.x;
    Out o;
    {body}
    return o;
}}"
    )
}

const PX_ORIGINAL: &str = "o.r0 = 1.0 + i; o.r1 = 0.5 * i; U.Store(4 * i, i ^ 0x5a5a5a5au);";
/// The same values another way.
const PX_EXACT: &str = "o.r0 = (float)(i + 1); o.r1 = (float)i * 0.5; U.Store(4 * i, (i | 0x5a5a5a5au) - (i & 0x5a5a5a5au));";
/// One bit off in the second target only, at texel (7, 3).
const PX_SECOND_TARGET: &str =
    "o.r0 = 1.0 + i; o.r1 = asfloat(asuint(0.5 * i) ^ (i == 3 * 32 + 7 ? 1u : 0u)); U.Store(4 * i, i ^ 0x5a5a5a5au);";
/// One bit off in the pixel UAV only, at word 100.
const PX_UAV: &str = "o.r0 = 1.0 + i; o.r1 = 0.5 * i; U.Store(4 * i, (i ^ 0x5a5a5a5au) ^ (i == 100 ? 1u : 0u));";

const PX_SIDE: u32 = 32;

struct DrawRig {
    stand: Stand,
    root: ID3D12RootSignature,
    targets: [ID3D12Resource; 2],
    rtvs: ID3D12DescriptorHeap,
    uav: ID3D12Resource,
    args: ID3D12Resource,
    signature: ID3D12CommandSignature,
    arena: Arena,
    ring: Ring,
    compare: ComparePass,
}

fn draw_rig() -> Option<DrawRig> {
    let stand = stand()?;
    let d = &stand.device;
    let root = crate::host::root_signature_from_params(d, &[crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 2)]).unwrap();
    // SAFETY: an initialized description.
    let rtvs: ID3D12DescriptorHeap = unsafe {
        d.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 2, ..Default::default() })
    }
    .unwrap();
    let target = || {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(PX_SIDE),
            Height: PX_SIDE,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: initialized descriptions; the out pointer lives through the call.
        unsafe { d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut made).unwrap() };
        made.unwrap()
    };
    let targets = [target(), target()];
    // SAFETY: live targets and the heap's two slots.
    unsafe {
        let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
        let start = rtvs.GetCPUDescriptorHandleForHeapStart();
        for (k, t) in targets.iter().enumerate() {
            d.CreateRenderTargetView(t, None, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + k * step });
        }
    }
    let uav = record::buffer(d, u64::from(PX_SIDE * PX_SIDE) * 4, D3D12_HEAP_TYPE_DEFAULT, true).unwrap();
    // The indirect draw's arguments: three vertices, one instance.
    let args = record::buffer(d, 16, D3D12_HEAP_TYPE_UPLOAD, false).unwrap();
    let mut mapped = std::ptr::null_mut();
    // SAFETY: an upload buffer of 16 bytes.
    unsafe {
        args.Map(0, None, Some(&mut mapped)).unwrap();
        mapped.cast::<[u32; 4]>().write([3, 1, 0, 0]);
        args.Unmap(0, None);
    }
    let arg = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, ..Default::default() };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: an initialized description (no root arguments: no root signature needed).
    unsafe {
        d.CreateCommandSignature(
            &D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 16, NumArgumentDescs: 1, pArgumentDescs: &arg, NodeMask: 0 },
            None,
            &mut signature,
        )
        .unwrap()
    };
    Some(DrawRig {
        arena: Arena::new(d, 1 << 20).unwrap(),
        ring: Ring::new(d).unwrap(),
        compare: ComparePass::new(d).unwrap(),
        stand,
        root,
        targets,
        rtvs,
        uav,
        args,
        signature: signature.unwrap(),
    })
}

/// The render-target layout (`D3D12_BARRIER_LAYOUT_RENDER_TARGET`).
const LAYOUT_RENDER_TARGET: u32 = 2;

impl DrawRig {
    /// A graphics pipeline of `body`; `add`: additive blending (one + one) on both targets.
    fn pso(&self, body: &str, add: bool) -> ID3D12PipelineState {
        let source = pixel_program(body);
        let vs = crate::host::compile(&source, s!("vs"), s!("vs_5_1")).unwrap();
        let ps = crate::host::compile(&source, s!("ps"), s!("ps_5_1")).unwrap();
        let mut blend = D3D12_BLEND_DESC { IndependentBlendEnable: false.into(), ..Default::default() };
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: add.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ONE,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ONE,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            RenderTargetWriteMask: 0xf,
            ..Default::default()
        };
        let mut formats = [windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN; 8];
        formats[0] = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_FLOAT;
        formats[1] = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_FLOAT;
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: the root signature lives through the call (a borrowed pointer).
            pRootSignature: unsafe { std::mem::transmute_copy(&self.root) },
            VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs.as_ptr().cast(), BytecodeLength: vs.len() },
            PS: D3D12_SHADER_BYTECODE { pShaderBytecode: ps.as_ptr().cast(), BytecodeLength: ps.len() },
            BlendState: blend,
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 2,
            RTVFormats: formats,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // SAFETY: the description and the code live through the call.
        unsafe { self.stand.device.CreateGraphicsPipelineState(&desc).unwrap() }
    }

    fn outs(&self) -> Vec<Out> {
        let mut outs = vec![Out::Buffer { buffer: self.uav.clone(), offset: 0, len: u64::from(PX_SIDE * PX_SIDE) * 4, root: true, readback: false }];
        for t in &self.targets {
            outs.push(Out::Texture { texture: t.clone(), subs: smallvec::smallvec![0], layout: LAYOUT_RENDER_TARGET, readback: false });
        }
        outs
    }

    /// One draw check of `variant` against `original` (check `check`, seq `seq`), the targets
    /// cleared to `clear` first; `indirect`: through `ExecuteIndirect`. Returns the results and
    /// the first target's texels after it, as floats.
    fn check(&self, original: &str, variant: &str, add: bool, clear: f32, indirect: bool, check: u32, seq: u32) -> (Vec<OutResult>, record::Plan, Vec<f32>) {
        let (o, v) = (self.pso(original, add), self.pso(variant, add));
        let outs = self.outs();
        let plan = record::plan(&self.stand.device, &outs, self.arena.budget).unwrap();
        let back = record::buffer(&self.stand.device, 32 * 256, D3D12_HEAP_TYPE_READBACK, false).unwrap();
        let tex = plan.pieces[1];
        self.stand.run(|list| {
            let list7: ID3D12GraphicsCommandList7 = list.cast().unwrap();
            let call = if indirect {
                DrawCall::Indirect { signature: &self.signature, max: 1, args: &self.args, at: 0, count: None, count_at: 0 }
            } else {
                DrawCall::Direct { count: 3, instances: 1, from: 0, first_instance: 0 }
            };
            // SAFETY: an open list; every resource lives through the run.
            unsafe {
                let step = self.stand.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
                let start = self.rtvs.GetCPUDescriptorHandleForHeapStart();
                let handles = [start, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + step }];
                for h in handles {
                    list.ClearRenderTargetView(h, &[clear, clear, clear, clear], None);
                }
                list.OMSetRenderTargets(2, Some(handles.as_ptr()), false, None);
                list.RSSetViewports(&[D3D12_VIEWPORT { Width: PX_SIDE as f32, Height: PX_SIDE as f32, MaxDepth: 1.0, ..Default::default() }]);
                list.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: PX_SIDE as i32, bottom: PX_SIDE as i32 }]);
                list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                list.SetGraphicsRootSignature(&self.root);
                list.SetGraphicsRootUnorderedAccessView(0, self.uav.GetGPUVirtualAddress());
                list.SetPipelineState(&o);
                let shadow = Shadow { list, outs: &outs, plan: &plan, arena: &self.arena, ring: &self.ring, check, seq };
                let waits = PlainWaits(&list7);
                record::global(&list7, barriers::Global { sync: [barriers::SYNC_ALL, barriers::SYNC_ALL], access: [barriers::ACCESS_COMMON, barriers::ACCESS_COMMON] });
                shadow.before(&waits, &v, &o, None, &mut || call.issue(list));
                call.issue(list);
                shadow.after(&waits, &self.compare);
                // The first target as it is now, for the restore's test.
                record::global(&list7, barriers::Global { sync: [barriers::SYNC_ALL, barriers::SYNC_COPY], access: [barriers::ACCESS_COMMON, barriers::ACCESS_COMMON] });
                let [to, from] = barriers::around(&self.targets[0], [0, 0, 0, 0, 0, 0], LAYOUT_RENDER_TARGET, ACCESS_COPY_SOURCE);
                barriers::record_textures(list, &[to]);
                let mut fp = tex.footprint.unwrap();
                fp.Offset = 0;
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.targets[0]),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                barriers::record_textures(list, &[from]);
            }
        });
        let got = record::results(&self.ring, check, seq, plan.outs).expect("the check's result came back").to_vec();
        let mut mapped = std::ptr::null_mut();
        // SAFETY: a read-back buffer the finished list wrote.
        let texels = unsafe {
            back.Map(0, None, Some(&mut mapped)).unwrap();
            let all = std::slice::from_raw_parts(mapped.cast::<f32>(), 32 * 64);
            let mut v = Vec::new();
            for row in 0..tex.rows as usize {
                let at = row * (tex.pitch / 4) as usize;
                v.extend_from_slice(&all[at..at + PX_SIDE as usize]);
            }
            back.Unmap(0, None);
            v
        };
        (got, plan, texels)
    }
}

/// Design-px §12, test 1: an exact pixel variant passes on every output, direct and indirect;
/// the twin check too.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn an_exact_pixel_variant_passes_direct_and_indirect() {
    let Some(rig) = draw_rig() else { return };
    for (k, indirect) in [false, true].into_iter().enumerate() {
        let (got, _, _) = rig.check(PX_ORIGINAL, PX_EXACT, false, 0.0, indirect, 10 + k as u32, 20 + k as u32);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|r| r.differing == 0), "indirect {indirect}: {got:?}");
    }
    let (got, _, _) = rig.check(PX_ORIGINAL, PX_ORIGINAL, false, 0.0, false, 12, 22);
    assert!(got.iter().all(|r| r.differing == 0));
}

/// Tests 2 and 4: a one-bit difference in the second target only is caught there, at its texel.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn a_difference_in_the_second_target_only_is_caught_at_its_texel() {
    let Some(rig) = draw_rig() else { return };
    let (got, plan, _) = rig.check(PX_ORIGINAL, PX_SECOND_TARGET, false, 0.0, false, 13, 23);
    assert_eq!((got[0].differing, got[1].differing), (0, 0), "{got:?}");
    assert_eq!((got[2].differing, got[2].xor), (1, 1));
    let spot = record::locate(&plan, 2, got[2].first.unwrap()).unwrap();
    assert_eq!((spot.x, spot.y), (7, 3));
}

/// Test 5: a pixel-stage UAV difference is caught.
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn a_pixel_uav_difference_is_caught() {
    let Some(rig) = draw_rig() else { return };
    let (got, plan, _) = rig.check(PX_ORIGINAL, PX_UAV, false, 0.0, true, 14, 24);
    assert_eq!((got[0].differing, got[0].xor), (1, 1));
    assert_eq!(record::locate(&plan, 0, got[0].first.unwrap()).unwrap().byte, 400);
    assert_eq!((got[1].differing, got[2].differing), (0, 0));
}

/// Tests 3 and 7: with additive blending onto a target that is not zero, the restore gives the
/// original the variant's old bytes back: both agree, and the target after the check is what one
/// plain draw makes (the frame goes on as without the check).
#[test]
#[ignore = "needs a D3D12 device with enhanced barriers"]
fn additive_blending_agrees_after_the_restore() {
    let Some(rig) = draw_rig() else { return };
    let (got, _, texels) = rig.check(PX_ORIGINAL, PX_EXACT, true, 5.0, false, 15, 25);
    assert!(got.iter().all(|r| r.differing == 0), "{got:?}");
    for (i, t) in texels.iter().enumerate() {
        assert_eq!(*t, 5.0 + 1.0 + i as f32, "texel {i}: blended once onto the cleared value");
    }
}
