//! Translator plan phase 3, N1 (2026-12-28): the native narrowing probe. Is the card's own f32 ->
//! f16 conversion bit-identical to the translator's exact narrowing (`Lower::f16_short`, model
//! `f16native::model::short`, `exact = false`) over every f32 bit pattern?
//!
//! Standalone: test code only (`#[cfg(test)]`), so the exe holds none of it and nothing the
//! engine records changes on any card. It runs on a device of its own, on the first AMD (0x1002)
//! adapter only; on a PC without one it skips. It uses the card, so it is `#[ignore]`; run it by
//! hand with the Windows SDK's dxc (or the one `DXC` names):
//! `cargo test --release -p cmac-gpu --lib narrow_probe -- --ignored --nocapture`.
//! A driver update can change the answer: re-run it per driver (the line prints the version).
//!
//! What it does:
//! - `every`: all 2^32 f32 bit patterns, each through `f16_short` to nearest even and toward zero
//!   (lifted op for op from the emitter into HLSL: integer steps, `round`/`trunc`, `fptoui`), and
//!   through the two native conversions DXIL has: `fptrunc` (`(half)x`, 16-bit types on) and
//!   `legacyF32ToF16` (`f32tof16`): four comparisons, each counted by the input's class; and the
//!   round-1 value form (`Lower::xr1_value_form`, `CMAC_AMD_XR1_F16_VALUE`) against the short form
//!   to nearest even. The lifted short form is checked against the CPU model by a per-2^20
//!   bucket sum.
//! - `fused`: 2^30 random (a, b, c) near the half range, `a * b`, `a + b` and `mad(a, b, c)` in
//!   f32, then narrowed by `f16_short` toward zero and by `fptrunc`: a driver that folds the
//!   conversion into the f32 operation (one rounding where the translator rounds twice) shows here
//!   (`CMAC_AMD_XR1_F16_RTZ`'s open fact).
//!
//! Result 2026-12-28, driver 32.0.32031.5009, RX 7900 XTX: both native conversions round toward
//! zero (`v_cvt_pk_rtz_f16_f32` in RGA): bit-identical to the short form toward zero over every
//! f32, NaN payloads included, and no fold; 2,231,337,984 differences against nearest even; the
//! value form 0 differences. So no native narrowing to nearest even exists in DXIL on this card.
//!
//! Not covered [read in code]: a pixel program's float mode (the probe is compute; the host's
//! mode is 0xC0 for both in the RGA ELFs the round-1 notes name), and folds with operations
//! other than the three above.

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

const AMD: u32 = 0x1002;

/// The comparisons: (name, which short form: 0 to nearest even, 1 toward zero).
const COMPARE: [(&str, u32); 8] = [
    ("fptrunc vs short rne", 0),
    ("fptrunc vs short rtz", 1),
    ("legacyF32ToF16 vs short rne", 0),
    ("legacyF32ToF16 vs short rtz", 1),
    ("fused mul: fptrunc vs short rtz", 1),
    ("fused add: fptrunc vs short rtz", 1),
    ("fused mad: fptrunc vs short rtz", 1),
    ("round-1 value form (P2) vs short rne", 0),
];

const CLASSES: [&str; 11] = [
    "nan",
    "inf",
    "beyond 65504",
    "+0",
    "-0",
    "f32 denormal",
    "f16 denormal range",
    "f16 denormal tie",
    "normal tie",
    "normal exact",
    "normal rounded",
];

/// Words of the output buffer: mismatches at `MISS + k * 11 + class`, example counts at
/// `EXN + k`, examples (x, short, native, k) at `EX + (k * 16 + j) * 4`.
const MISS: usize = 32;
const EXN: usize = 128;
const EX: usize = 256;
const OUT_WORDS: usize = 1024;
const BUCKETS: usize = 4096;

const PROGRAM: &str = r#"
RWByteAddressBuffer outb : register(u0);
RWByteAddressBuffer sums : register(u1);
cbuffer C : register(b0) { uint base; uint p0; uint p1; uint p2; };

// Lower::f16_short, exact = false, to nearest even: op for op as emitted.
uint short_rne(uint x) {
    uint t = x >> 16;
    uint sign = t & 0x8000;
    uint a = x & 0x7FFFFFFF;
    uint rebased = a - 0x38000000;
    uint lsb = (rebased >> 13) & 1;
    uint up = rebased + 0xFFF;
    up = up + lsb;
    uint normal = up >> 13;
    normal = select(normal >= 0x7C00, 0x7C00u, normal);
    float scaled = asfloat(a + 0x0C000000);
    scaled = round(scaled);
    uint den = (uint)scaled;
    uint r = select(a < 0x38800000, den, normal);
    uint nan = ((a >> 13) & 0x3FF) | 0x7E00;
    r = select(a > 0x7F800000, nan, r);
    return r | sign;
}

// Lower::f16_short, exact = false, toward zero.
uint short_rtz(uint x) {
    uint t = x >> 16;
    uint sign = t & 0x8000;
    uint a = x & 0x7FFFFFFF;
    uint rebased = a - 0x38000000;
    uint normal = rebased >> 13;
    bool over = normal >= 0x7C00;
    uint big = select(over, 0x7BFFu, normal);
    normal = select(a == 0x7F800000, 0x7C00u, big);
    float scaled = asfloat(a + 0x0C000000);
    scaled = trunc(scaled);
    uint den = (uint)scaled;
    uint r = select(a < 0x38800000, den, normal);
    uint nan = ((a >> 13) & 0x3FF) | 0x7E00;
    r = select(a > 0x7F800000, nan, r);
    return r | sign;
}

uint cls(uint x) {
    uint a = x & 0x7FFFFFFF;
    if (a > 0x7F800000) return 0;
    if (a == 0x7F800000) return 1;
    if (a > 0x477FE000) return 2;
    if (a == 0) return (x >> 31) != 0 ? 4 : 3;
    if (a < 0x00800000) return 5;
    if (a < 0x38800000) {
        float s = asfloat(a + 0x0C000000);
        return (s - floor(s)) == 0.5 ? 7 : 6;
    }
    uint low = a & 0x1FFF;
    return low == 0x1000 ? 8 : (low == 0 ? 9 : 10);
}

uint fp_native(float f) { return (uint)asuint16((half)f); }
uint lg_native(float f) { return f32tof16(f) & 0xFFFF; }

// The round-1 value form (P2, Lower::xr1_value_form): |x| rounded onto the f16 grid in f32,
// then one legacyF32ToF16; a NaN today's bits; the sign put back.
uint value_form(uint x) {
    uint a = x & 0x7FFFFFFF;
    int e = (int)(x & 0x7F800000);
    e = max(e, (int)(113u << 23));
    e = min(e, (int)(142u << 23));
    uint ue = (uint)e + (13u << 23);
    float step = asfloat(ue);
    float up = asfloat(a) + step;
    float r = up - step;
    r = select(r > 65504.0, asfloat(0x7F800000u), r);
    uint h = f32tof16(r);
    uint nan = ((a >> 13) & 0x3FF) | 0x7E00;
    h = select(a > 0x7F800000, nan, h);
    return h | ((x >> 16) & 0x8000);
}

groupshared uint miss[8 * 11];

void note(uint k, uint x, uint s, uint n, inout bool found, inout uint4 first) {
    if (s != n) {
        uint old;
        InterlockedAdd(miss[k * 11 + cls(x)], 1u, old);
        if (!found) { found = true; first = uint4(x, s, n, k); }
    }
}

void example(bool found, uint4 first) {
    if (found && WavePrefixCountBits(found) == 0) {
        uint k = first.w;
        uint old;
        outb.InterlockedAdd(128 * 4 + k * 4, 1u, old);
        if (old < 16) outb.Store4((256 + (k * 16 + old) * 4) * 4, first);
    }
}

void flush(uint tid) {
    GroupMemoryBarrierWithGroupSync();
    for (uint i = tid; i < 8 * 11; i += 256) {
        if (miss[i] != 0) outb.InterlockedAdd((32 + i) * 4, miss[i]);
    }
}

[numthreads(256, 1, 1)]
void every(uint tid : SV_GroupIndex, uint2 g : SV_GroupID) {
    for (uint i = tid; i < 8 * 11; i += 256) miss[i] = 0;
    GroupMemoryBarrierWithGroupSync();
    uint x0 = base + (((g.y * 128 + g.x) * 256 + tid) << 6);
    uint h = 0;
    bool f0 = false, f1 = false, f2 = false, f3 = false, f7 = false;
    uint4 e0 = 0, e1 = 0, e2 = 0, e3 = 0, e7 = 0;
    for (uint j = 0; j < 64; j++) {
        uint x = x0 + j;
        float f = asfloat(x);
        uint sr = short_rne(x);
        uint sz = short_rtz(x);
        uint nf = fp_native(f);
        uint nl = lg_native(f);
        h += (sr | (sz << 16)) * (x | 1);
        note(0, x, sr, nf, f0, e0);
        note(1, x, sz, nf, f1, e1);
        note(2, x, sr, nl, f2, e2);
        note(3, x, sz, nl, f3, e3);
        note(7, x, sr, value_form(x), f7, e7);
    }
    sums.InterlockedAdd((x0 >> 20) * 4, h);
    example(f0, e0);
    example(f1, e1);
    example(f2, e2);
    example(f3, e3);
    example(f7, e7);
    flush(tid);
}

uint pcg(uint v) {
    uint state = v * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// A float with a random sign and mantissa, its exponent 127 + (-span .. span).
float near(uint r, uint q, uint span) {
    uint e = 127 + (q % (2 * span + 1)) - span;
    return asfloat((r & 0x807FFFFF) | (e << 23));
}

[numthreads(256, 1, 1)]
void fused(uint tid : SV_GroupIndex, uint2 g : SV_GroupID) {
    for (uint i = tid; i < 8 * 11; i += 256) miss[i] = 0;
    GroupMemoryBarrierWithGroupSync();
    uint n0 = base + (((g.y * 128 + g.x) * 256 + tid) << 4);
    bool f4 = false, f5 = false, f6 = false;
    uint4 e4 = 0, e5 = 0, e6 = 0;
    for (uint j = 0; j < 16; j++) {
        uint s = pcg(n0 + j);
        uint r1 = pcg(s ^ 0x9E3779B9), r2 = pcg(r1), r3 = pcg(r2), r4 = pcg(r3);
        float a = near(r1, r4 & 0xFF, 12);
        float b = near(r2, (r4 >> 8) & 0xFF, 12);
        float c = near(r3, (r4 >> 16) & 0xFF, 17);
        float m = a * b;
        float d = a + c;
        float fm = mad(a, b, c);
        note(4, asuint(m), short_rtz(asuint(m)), fp_native(m), f4, e4);
        note(5, asuint(d), short_rtz(asuint(d)), fp_native(d), f5, e5);
        note(6, asuint(fm), short_rtz(asuint(fm)), fp_native(fm), f6, e6);
    }
    example(f4, e4);
    example(f5, e5);
    example(f6, e6);
    flush(tid);
}
"#;

/// The CPU model of `f16_short` (`exact = false`), as `f16native::model::short`.
fn short(x: u32, rtz: bool) -> u32 {
    let sign = (x >> 16) & 0x8000;
    let a = x & 0x7FFF_FFFF;
    let rebased = a.wrapping_sub(0x3800_0000);
    let normal = if rtz {
        rebased >> 13
    } else {
        let lsb = (rebased >> 13) & 1;
        rebased.wrapping_add(0xFFF).wrapping_add(lsb) >> 13
    };
    let over = normal >= 0x7C00;
    let normal = if rtz {
        let big = if over { 0x7BFF } else { normal };
        if a == 0x7F80_0000 { 0x7C00 } else { big }
    } else if over {
        0x7C00
    } else {
        normal
    };
    let f = f32::from_bits(a.wrapping_add(0x0C00_0000));
    let den = if rtz { f.trunc() } else { f.round_ties_even() } as u32;
    let r = if a < 0x3880_0000 { den } else { normal };
    let r = if a > 0x7F80_0000 { ((a >> 13) & 0x3FF) | 0x7E00 } else { r };
    r | sign
}

/// The input's class (`CLASSES`), as the program's `cls`.
fn class(x: u32) -> usize {
    let a = x & 0x7FFF_FFFF;
    if a > 0x7F80_0000 {
        0
    } else if a == 0x7F80_0000 {
        1
    } else if a > 0x477F_E000 {
        2
    } else if a == 0 {
        if x >> 31 != 0 { 4 } else { 3 }
    } else if a < 0x0080_0000 {
        5
    } else if a < 0x3880_0000 {
        let s = f32::from_bits(a + 0x0C00_0000);
        if s - s.floor() == 0.5 { 7 } else { 6 }
    } else {
        match a & 0x1FFF {
            0x1000 => 8,
            0 => 9,
            _ => 10,
        }
    }
}

/// The CPU's bucket sums (as the program's `h`) and class sizes, over every f32.
fn cpu_sums() -> (Vec<u32>, [u64; 11]) {
    let threads = 32u64;
    let per = (1u64 << 32) / threads;
    let parts: Vec<(Vec<u32>, [u64; 11])> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|t| {
                s.spawn(move || {
                    let mut sums = vec![0u32; BUCKETS];
                    let mut sizes = [0u64; 11];
                    for x in (t * per)..((t + 1) * per) {
                        let x = x as u32;
                        let v = short(x, false) | (short(x, true) << 16);
                        let b = (x >> 20) as usize;
                        sums[b] = sums[b].wrapping_add(v.wrapping_mul(x | 1));
                        sizes[class(x)] += 1;
                    }
                    (sums, sizes)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sums = vec![0u32; BUCKETS];
    let mut sizes = [0u64; 11];
    for (p, z) in parts {
        for (a, b) in sums.iter_mut().zip(p) {
            *a = a.wrapping_add(b);
        }
        for (a, b) in sizes.iter_mut().zip(z) {
            *a += b;
        }
    }
    (sums, sizes)
}

fn dxc() -> std::path::PathBuf {
    if let Some(named) = std::env::var_os("DXC") {
        return named.into();
    }
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("x64").join("dxc.exe"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop().unwrap_or_else(|| "dxc".into())
}

/// The program's `entry` as DXIL (`cs_6_6`, 16-bit types on, as the translator's modules with
/// half types; no denormal mode written, as the translator writes none; `-Gis`: no fast-math
/// flags, as the translator writes none, so `(a + c) - c` and the f32 operations stay).
fn compile(entry: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("cmac-narrow-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("probe.hlsl");
    let output = dir.join(format!("probe-{entry}.dxil"));
    std::fs::write(&input, PROGRAM).unwrap();
    let ran = std::process::Command::new(dxc())
        .args(["-nologo", "-O3", "-Gis", "-HV", "2021", "-T", "cs_6_6", "-E", entry, "-enable-16bit-types", "-Fo"])
        .arg(&output)
        .arg(&input)
        .output()
        .expect("dxc did not start: name it in DXC");
    assert!(ran.status.success(), "dxc {entry}: {}", String::from_utf8_lossy(&ran.stderr));
    std::fs::read(&output).unwrap()
}

fn buffer(d: &ID3D12Device, len: u64, heap: D3D12_HEAP_TYPE, uav: bool, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: heap, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: initialized descriptions; the out pointer lives through the call.
    unsafe { d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap() };
    made.unwrap()
}

/// What the card gave: the output words and the bucket sums; and the driver's version.
fn run_card() -> Option<(Vec<u32>, Vec<u32>, String)> {
    // SAFETY: plain DXGI enumeration; the adapters live through the loop.
    let adapters: Vec<IDXGIAdapter1> = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect()
    };
    // SAFETY: a live adapter.
    let vendors: Vec<u32> = adapters.iter().map(|a| unsafe { a.GetDesc1() }.map_or(0, |d| d.VendorId)).collect();
    let Some(at) = vendors.iter().position(|&v| v == AMD) else {
        eprintln!("narrow probe: skipped, no AMD adapter (vendors {vendors:x?})");
        return None;
    };
    // SAFETY: a live adapter.
    let umd = unsafe { adapters[at].CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0);
    let driver = crate::amdgen::driver_version(umd);
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live adapter; the out pointer lives through the call.
    if unsafe { D3D12CreateDevice(&adapters[at], D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
        eprintln!("narrow probe: skipped, no D3D12 device on the AMD adapter");
        return None;
    }
    let d = device?;
    let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
    // SAFETY: the out structure is the feature's.
    let ok = unsafe { d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut o4).cast(), size_of_val(&o4) as u32) }.is_ok();
    if !ok || !o4.Native16BitShaderOpsSupported.as_bool() {
        eprintln!("narrow probe: skipped, no native 16-bit shader operations");
        return None;
    }
    use crate::host::{root_param_constants, root_param_descriptor, transition};
    // SAFETY: initialized descriptions throughout; every pointer lives through its call, every
    // resource past the wait.
    unsafe {
        let queue: ID3D12CommandQueue =
            d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
        let root = crate::host::root_signature_from_params(
            &d,
            &[
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
                root_param_constants(0, 4),
            ],
        )
        .ok()?;
        let pso = |entry: &str| -> ID3D12PipelineState {
            let cs = compile(entry);
            d.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
                ..Default::default()
            })
            .unwrap()
        };
        let psos = [pso("every"), pso("fused")];
        let out_len = (OUT_WORDS * 4) as u64;
        let sums_len = (BUCKETS * 4) as u64;
        let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let out = buffer(&d, out_len, D3D12_HEAP_TYPE_DEFAULT, true, ua);
        let sums = buffer(&d, sums_len, D3D12_HEAP_TYPE_DEFAULT, true, ua);
        let back = buffer(&d, out_len + sums_len, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
        let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
        let allocator: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
        let event = CreateEventW(None, false, false, None).ok()?;
        // One list a pass of 2^28 inputs (2^26 for `fused`), each waited for.
        let mut fenced = 0u64;
        let mut pass = |k: usize, base: u32, last: bool| {
            let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&psos[k]);
            list.SetComputeRootUnorderedAccessView(0, out.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(1, sums.GetGPUVirtualAddress());
            let c: [u32; 4] = [base, 0, 0, 0];
            list.SetComputeRoot32BitConstants(2, 4, c.as_ptr().cast(), 0);
            list.Dispatch(128, 128, 1);
            if last {
                list.ResourceBarrier(&[
                    transition(&out, ua, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    transition(&sums, ua, D3D12_RESOURCE_STATE_COPY_SOURCE),
                ]);
                list.CopyBufferRegion(&back, 0, &out, 0, out_len);
                list.CopyBufferRegion(&back, out_len, &sums, 0, sums_len);
            }
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            fenced += 1;
            queue.Signal(&fence, fenced).unwrap();
            fence.SetEventOnCompletion(fenced, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 30_000), WAIT_OBJECT_0, "the probe's list did not finish");
            allocator.Reset().unwrap();
        };
        for p in 0..16u32 {
            pass(0, p << 28, false);
        }
        for p in 0..16u32 {
            pass(1, p << 26, p == 15);
        }
        CloseHandle(event).unwrap();
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let words = std::slice::from_raw_parts(mapped.cast::<u32>(), OUT_WORDS + BUCKETS).to_vec();
        back.Unmap(0, None);
        Some((words[..OUT_WORDS].to_vec(), words[OUT_WORDS..].to_vec(), driver))
    }
}

/// The probe itself (uses the card: by hand, see the module's text).
#[test]
#[ignore = "uses an AMD card (phase 3 N1): run by hand on a quiet PC, no flight up"]
fn narrow_probe_rdna3() {
    let Some((out, sums, driver)) = run_card() else { return };
    let (want, sizes) = cpu_sums();
    let bad_buckets = sums.iter().zip(&want).filter(|(a, b)| a != b).count();
    println!("narrow probe: driver {driver}");
    println!(
        "narrow probe: lifted short form vs CPU model: {} of {BUCKETS} buckets differ{}",
        bad_buckets,
        if bad_buckets == 0 { " (the HLSL lift is the emitter's)" } else { " (THE LIFT IS WRONG: results below are void)" }
    );
    println!(
        "narrow probe: class sizes: {}",
        CLASSES.iter().zip(sizes).map(|(c, n)| format!("{c} {n}")).collect::<Vec<_>>().join(", ")
    );
    for (k, (name, _)) in COMPARE.iter().enumerate() {
        let miss = &out[MISS + k * 11..MISS + k * 11 + 11];
        let total: u64 = miss.iter().map(|&m| u64::from(m)).sum();
        let of = if k < 4 || k == 7 { "2^32 inputs" } else { "2^30 samples" };
        let by: Vec<String> = CLASSES.iter().zip(miss).filter(|(_, m)| **m != 0).map(|(c, m)| format!("{c} {m}")).collect();
        println!("narrow probe: {name}: {total} mismatches over {of}{}{}", if by.is_empty() { "" } else { ": " }, by.join(", "));
        let n = (out[EXN + k] as usize).min(16);
        for j in 0..n.min(4) {
            let e = &out[EX + (k * 16 + j) * 4..EX + (k * 16 + j) * 4 + 4];
            println!("narrow probe:   e.g. f32 {:08x} ({}) short {:04x} native {:04x}", e[0], f32::from_bits(e[0]), e[1], e[2]);
        }
    }
}

#[test]
fn the_model_rounds_as_the_emitter() {
    assert_eq!(short(1.0f32.to_bits(), false), 0x3C00);
    assert_eq!(short(0x3F80_1000, false), 0x3C00);
    assert_eq!(short(0x3F80_3000, false), 0x3C02);
    assert_eq!(short(0x3F80_1FFF, true), 0x3C00);
    assert_eq!(short(65520.0f32.to_bits(), false), 0x7C00);
    assert_eq!(short(65520.0f32.to_bits(), true), 0x7BFF);
    assert_eq!(short(f32::INFINITY.to_bits(), true), 0x7C00);
    assert_eq!(short(2f32.powi(-24).to_bits(), false), 0x0001);
    assert_eq!(short(0x8000_0000, false), 0x8000);
    assert_eq!(short(0x7FC0_0000, false), 0x7E00);
    assert_eq!(class(0x7FC0_0000), 0);
    assert_eq!(class(0x3F80_1000), 8);
    assert_eq!(class(0x3F80_0000), 9);
    assert_eq!(class(0x8000_0000), 4);
    // 2^-25 is half of the smallest half denormal: a tie.
    assert_eq!(class(2f32.powi(-25).to_bits()), 7);
}
