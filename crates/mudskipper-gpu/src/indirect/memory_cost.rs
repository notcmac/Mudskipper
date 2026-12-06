//! What reading title memory by address costs this card, and which part of
//! our way of doing it (`mudskipper_shader::emit`'s `memory`): a measurement,
//! not a check (it asserts only that the card answered).
//!
//! With ray tracing on (recording 054549), five of the title's programs that
//! walk its structures or read the triangles hit by address take 25-28 ms of
//! the card a frame; the builder some 1 ms. Every read by address in them
//! goes through our directory (an 8-byte entry per 64 KiB page: the copy
//! that holds it and where), a branch that notes a page without a copy, and
//! a view picked from the heap per lane (non-uniform: on AMD a loop over the
//! copies a wave's lanes touch). Each variant here walks the same graph of
//! 16-byte nodes the way a trace does (every lane from the same root, each
//! step to one of the node's four children, the child picked per lane, most
//! children in the parent's page), with one part of that way changed, so
//! what each part costs is told apart: read straight from one view, through
//! the directory into one view, through the directory into per-lane views
//! over 1, 4 or 16 copies, with the fault branch, and per-lane views without
//! the directory.
//!
//! Needs the Windows SDK's `dxc.exe` (shader model 6.6); run by name, no game
//! needed:
//! `cargo test -p mudskipper-gpu --release -- --ignored memory_read_cost --nocapture`

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

use super::bare_cost::{buffer, heap};
use super::call_cost::dxc_tool;

/// Pages of 64 KiB in the walked memory (256 MiB: past all the card's caches,
/// its 96 MB last-level one too, as the structures a frame walks are).
const PAGES: u32 = 4096;
const PAGE: u64 = 1 << 16;
const BYTES: u64 = PAGES as u64 * PAGE;
/// The copy layouts: how many copies the pages are spread over.
const LAYOUTS: [u32; 3] = [1, 4, 16];
/// Threads a group, groups a dispatch, steps a thread.
const THREADS: u32 = 64;
const GROUPS: u32 = 4096;
const STEPS: u32 = 256;
/// The heap slot of the notes' view (after the walked memory's views).
const NOTES: u32 = 1 + 1 + 4 + 16;

/// `MODE` 0: the node read straight from one view at its address. 1: its
/// page's directory entry read, then the node from one view at the entry's
/// start. 2: the entry read, then the node from the copy it names through a
/// view picked per lane. 3: the copy and its start made from the page (no
/// directory), through a view picked per lane. 4: as 2, but where every
/// lane of the wave names the same copy, its view taken once for the wave
/// (a branch on that), else as 2. 5: the first lane's copy's view read by
/// every lane, then, where some lane names another, those lanes read again
/// through a view picked per lane. `FAULTS` 1: as the
/// translation, the page clamped into the directory and a page without a
/// copy noted behind a branch (never taken here). `BOX` 0: a 16-byte node of
/// four child addresses. 1: a 128-byte box node, as the title's 32-bit one
/// (seven reads of 16 bytes, the first the children, the rest summed so they
/// are read). 2: the same and its test as our emulation does it (four slab
/// tests of the lane's ray against six bounds each, the children sorted by
/// distance in a network of five swaps), the child taken among the sorted
/// ones. Root constants: c.x the pages, c.y the first view of the layout,
/// c.z the layout's directory's byte, c.w the layout's copies.
const SOURCE: &str = r#"
#define RS "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=4, b0), SRV(t0), UAV(u0)"
cbuffer Set : register(b0) { uint4 c; };
ByteAddressBuffer directory : register(t0);
RWByteAddressBuffer sink : register(u0);

static uint deferred[7];
static uint deferred_n = 0;

uint4 node(uint addr) {
    uint page = addr >> 16;
    uint within = addr & 0xFFFF;
#if MODE == 0
    RWByteAddressBuffer flat = ResourceDescriptorHeap[0];
    return flat.Load4(addr);
#else
#if FAULTS
    page = min(page, c.x - 1);
#endif
#if MODE == 3
    uint copy = page % c.w + 1;
    uint start = (page / c.w) << 16;
#else
    uint2 e = directory.Load2(c.z + page * 8);
    uint copy = e.x;
    uint start = e.y;
#endif
#if FAULTS == 1
    [branch] if (copy == 0) sink.Store((page % 1023 + 1) * 4, page);
#elif FAULTS == 3
    // The note kept, written after the node's reads (all of them).
    deferred[deferred_n++ % 7] = copy == 0 ? page : 0xFFFFFFFFu;
#elif FAULTS == 2
    // No branch: lanes whose page is there write past the notes' view, which
    // the card drops (a view in the heap is bounds-checked).
    RWByteAddressBuffer notes = ResourceDescriptorHeap[NOTES];
    notes.Store(copy == 0 ? (page % 1023 + 1) * 4 : 0x7FFFFFF0u, page);
#endif
#if MODE == 1
    RWByteAddressBuffer one = ResourceDescriptorHeap[0];
    return one.Load4(start + within);
#elif MODE == 4
    uint first = WaveReadLaneFirst(copy);
    [branch] if (WaveActiveAllTrue(copy == first)) {
        RWByteAddressBuffer w = ResourceDescriptorHeap[c.y + first - 1];
        return w.Load4(start + within);
    }
    RWByteAddressBuffer v = ResourceDescriptorHeap[NonUniformResourceIndex(c.y + copy - 1)];
    return v.Load4(start + within);
#elif MODE == 5
    uint first = WaveReadLaneFirst(copy);
    RWByteAddressBuffer w = ResourceDescriptorHeap[c.y + first - 1];
    uint4 got = w.Load4(start + within);
    [branch] if (WaveActiveAnyTrue(copy != first)) {
        RWByteAddressBuffer v = ResourceDescriptorHeap[NonUniformResourceIndex(c.y + copy - 1)];
        if (copy != first) got = v.Load4(start + within);
    }
    return got;
#else
    RWByteAddressBuffer v = ResourceDescriptorHeap[NonUniformResourceIndex(c.y + copy - 1)];
    return v.Load4(start + within);
#endif
#endif
}

// Bounds from any bits: finite, and within a few units.
float3 bound(uint3 v) { return asfloat((v & 0x007FFFFFu) | 0x3F800000u) * 4.0 - 6.0; }

void swap(inout float a, inout float b, inout uint x, inout uint y) {
    if (b < a) { float t = a; a = b; b = t; uint u = x; x = y; y = u; }
}

[RootSignature(RS)]
[numthreads(64, 1, 1)]
void walk(uint3 id : SV_DispatchThreadID) {
    uint pick = id.x * 2654435761u;
    uint addr = 0;
    uint sum = 0;
    float3 o = float3(id.x & 7, (id.x >> 3) & 7, 1.0) * 0.25;
    float3 inv = 1.0 / float3(0.3 + (id.x & 3) * 0.1, 0.7, -0.5 + ((id.x >> 2) & 3) * 0.2);
    [loop] for (uint s = 0; s < STEPS; s++) {
        uint4 n = node(addr);
        uint k = (pick >> ((s * 2) & 31)) & 3;
#if BOX >= 1
        uint base = addr & ~0x7Fu;
        uint4 r[6];
        [unroll] for (uint j = 0; j < 6; j++) r[j] = node(base + 16 * (j + 1));
#endif
#if BOX == 2
        float d[4];
        uint at[4] = { 0, 1, 2, 3 };
        [unroll] for (uint q = 0; q < 4; q++) {
            uint4 a = r[(q * 6) / 4], b = r[(q * 6 + 3) / 4];
            float3 lo = bound(uint3(a.x, a.y, a.z) ^ q), hi = lo + abs(bound(uint3(b.y, b.z, b.w)));
            float3 t1 = (lo - o) * inv, t2 = (hi - o) * inv;
            float3 near = min(t1, t2), far = max(t1, t2);
            float tn = max(max(near.x, near.y), max(near.z, 0.0));
            float tf = min(min(far.x, far.y), min(far.z, 1e30));
            d[q] = tn <= tf ? tn : 1e30;
        }
        swap(d[0], d[1], at[0], at[1]); swap(d[2], d[3], at[2], at[3]);
        swap(d[0], d[2], at[0], at[2]); swap(d[1], d[3], at[1], at[3]);
        swap(d[1], d[2], at[1], at[2]);
        k = at[k];
#elif BOX == 1
        [unroll] for (uint j2 = 0; j2 < 6; j2++) sum += r[j2].x ^ r[j2].y ^ r[j2].z ^ r[j2].w;
#endif
#if FAULTS == 3
        [unroll] for (uint f = 0; f < 7; f++) {
            uint pg = deferred[f];
            [branch] if (pg != 0xFFFFFFFFu) sink.Store((pg % 1023 + 1) * 4, pg);
        }
        deferred_n = 0;
#endif
        addr = k == 0 ? n.x : k == 1 ? n.y : k == 2 ? n.z : n.w;
        sum += addr;
        pick = pick * 1664525u + 1013904223u;
    }
    if (sum == 0x9e3779b9u) sink.Store(0, sum);
}
"#;

#[derive(Clone, Copy)]
struct Shape {
    mode: u32,
    faults: bool,
    boxes: u32,
    /// The notes without a branch (`FAULTS` 2).
    unbranched: bool,
    /// The notes written after the node's reads (`FAULTS` 3).
    deferred: bool,
}

/// [`SOURCE`] compiled for `shape`.
fn compiled(tool: &std::path::Path, shape: Shape) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("mudskipper-memory-cost-{}-{}-{}-{}-{}", std::process::id(), shape.mode, u8::from(shape.faults), shape.boxes, u8::from(shape.unbranched) + 2 * u8::from(shape.deferred)));
    std::fs::create_dir_all(&dir).ok()?;
    let source = dir.join("walk.hlsl");
    std::fs::write(&source, SOURCE).ok()?;
    let out = dir.join("walk.dxil");
    let status = std::process::Command::new(tool)
        .args(["-nologo", "-T", "cs_6_6", "-E", "walk"])
        .arg(format!("-DMODE={}", shape.mode))
        .arg(format!("-DFAULTS={}", if shape.deferred { 3 } else if shape.unbranched { 2 } else { u8::from(shape.faults) }))
        .arg(format!("-DNOTES={NOTES}"))
        .arg(format!("-DSTEPS={STEPS}"))
        .arg(format!("-DBOX={}", shape.boxes))
        .arg("-Fo")
        .arg(&out)
        .arg(&source)
        .status()
        .ok()?;
    let code = if status.success() { std::fs::read(&out).ok() } else { None };
    let _ = std::fs::remove_dir_all(&dir);
    code
}

/// The walked memory, in title order: 16-byte nodes of four child addresses,
/// each child in the parent's page three times in four, else anywhere.
fn graph() -> Vec<u32> {
    let mut words = vec![0u32; (BYTES / 4) as usize];
    let mut x = 0x1234_5678u64;
    let mut next = || {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as u32
    };
    for (at, node) in words.chunks_exact_mut(4).enumerate() {
        let page = (at as u64 * 16 / PAGE) as u32;
        for child in node.iter_mut() {
            let r = next();
            let to_page = if r & 3 != 0 { page } else { next() % PAGES };
            let within = (next() % (PAGE as u32 / 16)) * 16;
            *child = (to_page << 16) | within;
        }
    }
    words
}

/// The pages of `words` spread over `copies` copies: page p in copy
/// `p % copies` at `p / copies` pages in.
fn spread(words: &[u32], copies: u32) -> Vec<Vec<u32>> {
    let per = (PAGE / 4) as usize;
    let mut out = vec![Vec::with_capacity(words.len() / copies as usize); copies as usize];
    for (p, page) in words.chunks_exact(per).enumerate() {
        out[p % copies as usize].extend_from_slice(page);
    }
    out
}

struct Rig {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    submitted: u64,
    event: HANDLE,
    pipes: Vec<(ID3D12RootSignature, ID3D12PipelineState)>,
    _kept: Vec<ID3D12Resource>,
    views: ID3D12DescriptorHeap,
    directory: ID3D12Resource,
    sink: ID3D12Resource,
    stamps: ID3D12QueryHeap,
    back: ID3D12Resource,
    card: String,
}

fn why<T>(x: Option<T>, line: u32) -> Result<T, String> {
    x.ok_or_else(|| format!("memory_cost.rs line {line}"))
}

impl Rig {
    fn new(shapes: &[Shape]) -> Result<Self, String> {
        let tool = why(dxc_tool(), line!())?;
        // SAFETY: plain object creation on a device of our own; views made in
        // a heap that lives as long as the rig; uploads waited for.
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
            let card = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_owned();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(|e| e.to_string())?;
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).map_err(|e| e.to_string())?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            let event = CreateEventW(None, false, false, None).map_err(|e| e.to_string())?;

            let mut pipes = Vec::new();
            for &shape in shapes {
                let cs = why(compiled(&tool, shape), line!())?;
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &cs[..]).map_err(|e| e.to_string())?;
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
                    ..Default::default()
                };
                let pso: ID3D12PipelineState = device.CreateComputePipelineState(&desc).map_err(|e| e.to_string())?;
                pipes.push((root, pso));
            }

            // The memory: one view in title order, then each layout's copies;
            // the directories of each layout after one another.
            let words = graph();
            let mut contents: Vec<Vec<u32>> = vec![words.clone()];
            for &k in &LAYOUTS {
                contents.extend(spread(&words, k));
            }
            let mut directory_words = Vec::new();
            for &k in &LAYOUTS {
                for p in 0..PAGES {
                    directory_words.push(p % k + 1);
                    directory_words.push((p / k) << 16);
                }
            }
            let mut rig_kept = Vec::new();
            let mut uploads = Vec::new();
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            assert_eq!(contents.len() as u32, NOTES);
            let views = heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NOTES + 1, true);
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let upload = |words: &[u32], uploads: &mut Vec<ID3D12Resource>, list: &ID3D12GraphicsCommandList, to: &ID3D12Resource| {
                let bytes = (words.len() * 4) as u64;
                let up = buffer(&device, bytes, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).unwrap();
                std::ptr::copy_nonoverlapping(words.as_ptr(), data.cast::<u32>(), words.len());
                up.Unmap(0, None);
                list.CopyBufferRegion(to, 0, &up, 0, bytes);
                uploads.push(up);
            };
            for (i, words) in contents.iter().enumerate() {
                let bytes = (words.len() * 4) as u64;
                let b = buffer(&device, bytes, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
                upload(words, &mut uploads, &list, &b);
                let mut at = views.GetCPUDescriptorHandleForHeapStart();
                at.ptr += i * step;
                let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV { FirstElement: 0, NumElements: words.len() as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
                    },
                };
                device.CreateUnorderedAccessView(&b, None, Some(&raw), at);
                rig_kept.push(b);
            }
            let directory = buffer(&device, (directory_words.len() * 4) as u64, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON);
            upload(&directory_words, &mut uploads, &list, &directory);
            let sink = buffer(&device, 4096, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
            let notes = buffer(&device, 4096, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
            let mut at = views.GetCPUDescriptorHandleForHeapStart();
            at.ptr += NOTES as usize * step;
            let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV { FirstElement: 0, NumElements: 1024, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
                },
            };
            device.CreateUnorderedAccessView(&notes, None, Some(&raw), at);
            rig_kept.push(notes);
            let back = buffer(&device, 16, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut stamps: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut stamps)
                .map_err(|e| e.to_string())?;
            let stamps = why(stamps, line!())?;
            let mut rig = Rig {
                queue,
                allocator,
                list,
                fence,
                submitted: 0,
                event,
                pipes,
                _kept: rig_kept,
                views,
                directory,
                sink,
                stamps,
                back,
                card,
            };
            rig.finish();
            drop(uploads);
            Ok(rig)
        }
    }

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

    /// One dispatch of pipeline `at` over layout `layout` (an index of
    /// [`LAYOUTS`]): the nanoseconds a node read took per lane.
    fn walk(&mut self, at: usize, layout: usize) -> f64 {
        let first_view = 1 + LAYOUTS[..layout].iter().sum::<u32>();
        let constants = [PAGES, first_view, layout as u32 * PAGES * 8, LAYOUTS[layout]];
        let l = self.list.clone();
        let (root, pso) = &self.pipes[at];
        // SAFETY: an open list with everything the dispatch reads set; our
        // query heap and read-back buffer; live views.
        unsafe {
            l.SetDescriptorHeaps(&[Some(self.views.clone())]);
            l.SetComputeRootSignature(root);
            l.SetPipelineState(pso);
            l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, self.directory.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(2, self.sink.GetGPUVirtualAddress());
            l.EndQuery(&self.stamps, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            l.Dispatch(GROUPS, 1, 1);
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
        ticks as f64 * 1e9 / frequency as f64 / f64::from(GROUPS * THREADS * STEPS)
    }
}

#[test]
#[ignore = "a measurement on the card: run it by name with --ignored --nocapture"]
fn memory_read_cost() {
    let shapes = [
        Shape { mode: 0, faults: false, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 1, faults: false, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 1, faults: true, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 2, faults: false, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 2, faults: true, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 3, faults: false, boxes: 0, unbranched: false, deferred: false },
        Shape { mode: 0, faults: false, boxes: 1, unbranched: false, deferred: false },
        Shape { mode: 0, faults: false, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 2, faults: true, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 1, faults: true, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 3, faults: false, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 4, faults: true, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 5, faults: true, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 2, faults: false, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 1, faults: false, boxes: 2, unbranched: false, deferred: false },
        Shape { mode: 2, faults: true, boxes: 2, unbranched: true, deferred: false },
        Shape { mode: 2, faults: true, boxes: 0, unbranched: true, deferred: false },
        Shape { mode: 2, faults: true, boxes: 2, unbranched: false, deferred: true },
    ];
    // (Name, pipeline, layout.)
    let variants: [(&str, usize, usize); 34] = [
        ("(a) straight from one view at the address", 0, 0),
        ("(b) the directory, then one view", 1, 0),
        ("(c) the directory with the clamp and fault branch, then one view", 2, 0),
        ("(d) the directory, then a view per lane, all pages in 1 copy", 3, 0),
        ("(e) the same over 4 copies", 3, 1),
        ("(f) the same over 16 copies", 3, 2),
        ("(g) as the translation: clamp, directory, fault branch, a view per lane, 1 copy", 4, 0),
        ("(h) the same over 4 copies", 4, 1),
        ("(i) the same over 16 copies", 4, 2),
        ("(j) a view per lane without the directory, 16 copies", 5, 2),
        ("(k) 128-byte box nodes, straight from one view, not tested", 6, 0),
        ("(l) the same, tested as our emulation does (slab tests, sorting network)", 7, 0),
        ("(m) the same as the translation reads them (clamp, directory, fault branch, a view per lane, 4 copies)", 8, 1),
        ("(n) the same, all pages in 1 copy", 8, 0),
        ("(o) the same over 16 copies", 8, 2),
        ("(p) tested boxes through the directory with clamp and fault branch, then one view", 9, 0),
        ("(q) tested boxes through a view per lane without the directory, 4 copies", 10, 1),
        ("(r) as (m), but one view for the wave where all its lanes name the same copy, 1 copy", 11, 0),
        ("(s) the same over 4 copies", 11, 1),
        ("(t) the same over 16 copies", 11, 2),
        ("(u) as (m), the first lane's view for all, lanes naming another read again, 1 copy", 12, 0),
        ("(v) the same over 4 copies", 12, 1),
        ("(w) the same over 16 copies", 12, 2),
        ("(x) as (m) without the clamp and fault branch, 1 copy", 13, 0),
        ("(y) the same over 4 copies", 13, 1),
        ("(z) the same over 16 copies", 13, 2),
        ("(z2) tested boxes through the directory without the fault branch, then one view", 14, 0),
        ("(n2) as (n), the notes written without a branch (dropped past the view where the page is there), 1 copy", 15, 0),
        ("(m2) the same over 4 copies", 15, 1),
        ("(o2) the same over 16 copies", 15, 2),
        ("(h2) 16-byte nodes as the translation reads them, the notes without a branch, 4 copies", 16, 1),
        ("(n3) as (n), the notes written after the node's reads, 1 copy", 17, 0),
        ("(m3) the same over 4 copies", 17, 1),
        ("(o3) the same over 16 copies", 17, 2),
    ];
    let mut rig = match Rig::new(&shapes) {
        Ok(rig) => rig,
        Err(why) => {
            eprintln!("skipped (no hardware adapter, or no dxc.exe in the Windows SDK): {why}");
            return;
        }
    };
    eprintln!(
        "memory read cost on {}: {} lanes walking {STEPS} nodes each through {} MiB, every lane from the same root, two warm rounds, then the least of five rounds; ns a node read per lane (the card's throughput: lanes overlap)",
        rig.card,
        GROUPS * THREADS,
        BYTES >> 20
    );
    // (Two rounds of every variant first, so the card's clocks are up and
    // each pipeline's first use is paid; then rounds over all variants in
    // turn, so a clock that still moves moves every variant alike.)
    for _ in 0..2 {
        for &(_, at, layout) in &variants {
            rig.walk(at, layout);
        }
    }
    let mut least = [f64::INFINITY; 34];
    for _ in 0..5 {
        for (i, &(_, at, layout)) in variants.iter().enumerate() {
            least[i] = least[i].min(rig.walk(at, layout));
        }
    }
    let all = least.to_vec();
    for ((name, _, _), ns) in variants.iter().zip(&all) {
        eprintln!("{name}: {ns:.3} ({:.2}x the first)", ns / all[0]);
    }
    assert!(all.iter().all(|ns| ns.is_finite() && *ns > 0.0), "the card gave no time for a walk");
}
