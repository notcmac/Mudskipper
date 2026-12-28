//! o66 roadmap C4 (T03-P1, 2026-12-28): the d16 probe for program 59b1. Is a native d16 texture
//! return (`dx.op.sample.f16` and kin, the texture unit narrowing to f16) bit-identical to what the
//! translator does today for a console `image_* ... d16` op: an f32 sample, then `f16_short`
//! (to nearest even, NaN payload top quieted; `lower.rs` `f16_bits(x, false, "image_d16", ..)`)?
//! The form is built only if every bit agrees over every format, sampler, filter and LOD here.
//!
//! Standalone: test code only (`#[cfg(test)]`), so the exe holds none of it and nothing the
//! engine records changes on any card. It runs on a device of its own, on the first AMD (0x1002)
//! adapter only; on a PC without one it skips. It uses the card, so it is `#[ignore]`; run it by
//! hand with the Windows SDK's dxc (or the one `DXC` names):
//! `cargo test --release -p cmac-gpu --lib d16_probe -- --ignored --nocapture`.
//!
//! What it does, per texture format (41 float-returning ones: unorm, snorm, srgb, float, packed,
//! BC1-7), per data set (random bytes; for float formats also a finite set with no infinity or
//! NaN texel), per sampler (point, mixed, trilinear, trilinear with bias and clamp, anisotropic 4
//! and 16) and per operation (`SampleLevel` at 0 as `image_sample_lz`, `SampleLevel` at a random
//! LOD in -1..7.5 as `_l`, `SampleGrad` with random anisotropic gradients as `_d`/implicit LOD,
//! `Load` of a random mip, `GatherRed`): 4096 lanes each through both forms, compared channel by
//! channel, bit by bit. Lines: `d16 probe: <format> <set> <op> <sampler>: ...` for every case
//! with a difference, a line per format, then `d16 probe verdict: ...`.
//!
//! Not covered [read in code, not built here]: comparison samplers (`SampleCmp`; a d16 op with a
//! compare is not in 59b1's census), integer formats (the design leaves them alone), and the
//! translator's own SRV declaration (the form would keep its f32 declaration with the half
//! overload; dxc here declares the SRV as half, as the half overload needs).

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

/// AMD's PCI vendor id: the only vendor the probe runs on.
const AMD: u32 = 0x1002;
/// The texture's side at mip 0, and its mips (64 down to 1).
const SIDE: u32 = 64;
const MIPS: u16 = 7;
/// Lanes a case samples.
const LANES: u32 = 4096;
/// Bytes a case's result takes in the output buffer (four words a lane, either form).
const CASE_BYTES: u64 = LANES as u64 * 16;

/// Both forms: `FORM` 0 is today's (an f32 sample), 1 the native d16 (a half sample).
const PROGRAM: &str = r#"
#if FORM == 1
Texture2D<half4> tex : register(t0);
#define R4 half4
#else
Texture2D<float4> tex : register(t0);
#define R4 float4
#endif
SamplerState smp : register(s0);
RWByteAddressBuffer outb : register(u0);
StructuredBuffer<float4> inp : register(t1);
cbuffer C : register(b0) { uint n; uint mips; uint size; uint base; };
[numthreads(64, 1, 1)]
void cs(uint i : SV_DispatchThreadID) {
    if (i >= n) return;
    float4 q = inp[i];
    float4 g = inp[i + n];
    R4 r;
#if OP == 0
    r = tex.SampleLevel(smp, q.xy, 0);
#elif OP == 1
    r = tex.SampleLevel(smp, q.xy, q.z);
#elif OP == 2
    r = tex.SampleGrad(smp, q.xy, g.xy, g.zw);
#elif OP == 3
    uint mip = (uint)q.w % mips;
    uint s = max(size >> mip, 1u);
    r = tex.Load(int3(uint2(frac(q.xy) * s) % s, mip));
#else
    r = tex.GatherRed(smp, q.xy);
#endif
#if FORM == 1
    uint2 h = uint2(asuint16(r.x) | ((uint)asuint16(r.y) << 16), asuint16(r.z) | ((uint)asuint16(r.w) << 16));
    outb.Store2(base + i * 16, h);
#else
    outb.Store4(base + i * 16, asuint(r));
#endif
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Op {
    Lz,
    Level,
    Grad,
    Load,
    Gather,
}

const OPS: [Op; 5] = [Op::Lz, Op::Level, Op::Grad, Op::Load, Op::Gather];

impl Op {
    fn name(self) -> &'static str {
        match self {
            Op::Lz => "sample_lz",
            Op::Level => "sample_l",
            Op::Grad => "sample_d",
            Op::Load => "load_mip",
            Op::Gather => "gather4",
        }
    }
    /// Whether the sampler's filter matters (else one sampler is enough).
    fn filtered(self) -> bool {
        matches!(self, Op::Lz | Op::Level | Op::Grad)
    }
    fn needs(self) -> D3D12_FORMAT_SUPPORT1 {
        match self {
            Op::Lz | Op::Level | Op::Grad => D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE,
            Op::Load => D3D12_FORMAT_SUPPORT1_SHADER_LOAD,
            Op::Gather => D3D12_FORMAT_SUPPORT1_SHADER_GATHER,
        }
    }
}

/// A sampler the probe uses: name, filter, max anisotropy, address mode, LOD bias.
struct Sampler(&'static str, D3D12_FILTER, u32, D3D12_TEXTURE_ADDRESS_MODE, f32);

const SAMPLERS: [Sampler; 7] = [
    Sampler("point-wrap", D3D12_FILTER_MIN_MAG_MIP_POINT, 1, D3D12_TEXTURE_ADDRESS_MODE_WRAP, 0.0),
    Sampler("linear-mip-point", D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT, 1, D3D12_TEXTURE_ADDRESS_MODE_WRAP, 0.0),
    Sampler("min-linear-mag-point", D3D12_FILTER_MIN_LINEAR_MAG_MIP_POINT, 1, D3D12_TEXTURE_ADDRESS_MODE_MIRROR, 0.0),
    Sampler("trilinear-wrap", D3D12_FILTER_MIN_MAG_MIP_LINEAR, 1, D3D12_TEXTURE_ADDRESS_MODE_WRAP, 0.0),
    Sampler("trilinear-clamp-bias", D3D12_FILTER_MIN_MAG_MIP_LINEAR, 1, D3D12_TEXTURE_ADDRESS_MODE_CLAMP, 0.625),
    Sampler("aniso4-wrap", D3D12_FILTER_ANISOTROPIC, 4, D3D12_TEXTURE_ADDRESS_MODE_WRAP, 0.0),
    Sampler("aniso16-clamp", D3D12_FILTER_ANISOTROPIC, 16, D3D12_TEXTURE_ADDRESS_MODE_CLAMP, 0.0),
];

/// How a format's finite data set is made from random bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Finite {
    /// Every bit pattern is a finite value already (unorm, snorm, shared exponent, BC1-5, BC7).
    Always,
    /// 16-bit halves: exponent 31 becomes 30.
    Half,
    /// 32-bit floats: the exponent held to 96..158 (no infinity, NaN or denormal).
    Single,
    /// R11G11B10: each field's exponent 31 becomes 30.
    Packed,
    /// BC6H: blocks decode to what the mode says; random blocks are the only set.
    Bc6,
}

const FORMATS: [(DXGI_FORMAT, &str, Finite); 41] = [
    (DXGI_FORMAT_R8_UNORM, "R8_UNORM", Finite::Always),
    (DXGI_FORMAT_A8_UNORM, "A8_UNORM", Finite::Always),
    (DXGI_FORMAT_R8G8_UNORM, "R8G8_UNORM", Finite::Always),
    (DXGI_FORMAT_R8G8B8A8_UNORM, "R8G8B8A8_UNORM", Finite::Always),
    (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, "R8G8B8A8_UNORM_SRGB", Finite::Always),
    (DXGI_FORMAT_B8G8R8A8_UNORM, "B8G8R8A8_UNORM", Finite::Always),
    (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, "B8G8R8A8_UNORM_SRGB", Finite::Always),
    (DXGI_FORMAT_R8_SNORM, "R8_SNORM", Finite::Always),
    (DXGI_FORMAT_R8G8_SNORM, "R8G8_SNORM", Finite::Always),
    (DXGI_FORMAT_R8G8B8A8_SNORM, "R8G8B8A8_SNORM", Finite::Always),
    (DXGI_FORMAT_R16_UNORM, "R16_UNORM", Finite::Always),
    (DXGI_FORMAT_R16G16_UNORM, "R16G16_UNORM", Finite::Always),
    (DXGI_FORMAT_R16G16B16A16_UNORM, "R16G16B16A16_UNORM", Finite::Always),
    (DXGI_FORMAT_R16_SNORM, "R16_SNORM", Finite::Always),
    (DXGI_FORMAT_R16G16_SNORM, "R16G16_SNORM", Finite::Always),
    (DXGI_FORMAT_R16G16B16A16_SNORM, "R16G16B16A16_SNORM", Finite::Always),
    (DXGI_FORMAT_R16_FLOAT, "R16_FLOAT", Finite::Half),
    (DXGI_FORMAT_R16G16_FLOAT, "R16G16_FLOAT", Finite::Half),
    (DXGI_FORMAT_R16G16B16A16_FLOAT, "R16G16B16A16_FLOAT", Finite::Half),
    (DXGI_FORMAT_R32_FLOAT, "R32_FLOAT", Finite::Single),
    (DXGI_FORMAT_R32G32_FLOAT, "R32G32_FLOAT", Finite::Single),
    (DXGI_FORMAT_R32G32B32A32_FLOAT, "R32G32B32A32_FLOAT", Finite::Single),
    (DXGI_FORMAT_R11G11B10_FLOAT, "R11G11B10_FLOAT", Finite::Packed),
    (DXGI_FORMAT_R10G10B10A2_UNORM, "R10G10B10A2_UNORM", Finite::Always),
    (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, "R9G9B9E5_SHAREDEXP", Finite::Always),
    (DXGI_FORMAT_B5G6R5_UNORM, "B5G6R5_UNORM", Finite::Always),
    (DXGI_FORMAT_B5G5R5A1_UNORM, "B5G5R5A1_UNORM", Finite::Always),
    (DXGI_FORMAT_B4G4R4A4_UNORM, "B4G4R4A4_UNORM", Finite::Always),
    (DXGI_FORMAT_BC1_UNORM, "BC1_UNORM", Finite::Always),
    (DXGI_FORMAT_BC1_UNORM_SRGB, "BC1_UNORM_SRGB", Finite::Always),
    (DXGI_FORMAT_BC2_UNORM, "BC2_UNORM", Finite::Always),
    (DXGI_FORMAT_BC3_UNORM, "BC3_UNORM", Finite::Always),
    (DXGI_FORMAT_BC3_UNORM_SRGB, "BC3_UNORM_SRGB", Finite::Always),
    (DXGI_FORMAT_BC4_UNORM, "BC4_UNORM", Finite::Always),
    (DXGI_FORMAT_BC4_SNORM, "BC4_SNORM", Finite::Always),
    (DXGI_FORMAT_BC5_UNORM, "BC5_UNORM", Finite::Always),
    (DXGI_FORMAT_BC5_SNORM, "BC5_SNORM", Finite::Always),
    (DXGI_FORMAT_BC6H_UF16, "BC6H_UF16", Finite::Bc6),
    (DXGI_FORMAT_BC6H_SF16, "BC6H_SF16", Finite::Bc6),
    (DXGI_FORMAT_BC7_UNORM, "BC7_UNORM", Finite::Always),
    (DXGI_FORMAT_BC7_UNORM_SRGB, "BC7_UNORM_SRGB", Finite::Always),
];

/// Today's narrowing of a d16 channel: `f16_short(x, rtz = false, exact = false)`, the same
/// integer steps `lower.rs` emits (its model is `f16native::model::short`, tested there against
/// the older emulation).
fn today(x: u32) -> u32 {
    let sign = (x >> 16) & 0x8000;
    let a = x & 0x7FFF_FFFF;
    let rebased = a.wrapping_sub(0x3800_0000);
    let lsb = (rebased >> 13) & 1;
    let normal = rebased.wrapping_add(0xFFF).wrapping_add(lsb) >> 13;
    let normal = if normal >= 0x7C00 { 0x7C00 } else { normal };
    let den = f32::from_bits(a.wrapping_add(0x0C00_0000)).round_ties_even() as u32;
    let r = if a < 0x3880_0000 { den } else { normal };
    let r = if a > 0x7F80_0000 { ((a >> 13) & 0x3FF) | 0x7E00 } else { r };
    r | sign
}

/// A half's place in order (negative below positive), for a distance in units of the last place.
fn ordered(h: u32) -> i32 {
    if h & 0x8000 != 0 { -((h & 0x7FFF) as i32) } else { h as i32 }
}

fn is_nan16(h: u32) -> bool {
    h & 0x7C00 == 0x7C00 && h & 0x3FF != 0
}

/// What one case's comparison found.
#[derive(Default, Clone)]
struct Tally {
    channels: u64,
    differ: u64,
    /// Both NaN, payloads differ.
    nan_payload: u64,
    /// Got one place above / below today's, and more than one apart (or a NaN against a number).
    up: u64,
    down: u64,
    far: u64,
    /// Differences where today's narrowing rounded (the f32 was not a half) / was exact.
    rounded: u64,
    exact: u64,
    /// Up to three examples: (f32 bits, today's half, the native half).
    examples: Vec<(u32, u32, u32)>,
}

impl Tally {
    fn add(&mut self, f: u32, got: u32) {
        self.channels += 1;
        let want = today(f);
        if got == want {
            return;
        }
        self.differ += 1;
        if is_nan16(got) && is_nan16(want) {
            self.nan_payload += 1;
        } else if is_nan16(got) || is_nan16(want) {
            self.far += 1;
        } else {
            match ordered(got) - ordered(want) {
                1 => self.up += 1,
                -1 => self.down += 1,
                _ => self.far += 1,
            }
        }
        // `f` is a half exactly when widening today's half gives `f` back.
        if f32::from_bits(f).is_nan() || half_to_f32(want) != f {
            self.rounded += 1;
        } else {
            self.exact += 1;
        }
        if self.examples.len() < 3 {
            self.examples.push((f, want, got));
        }
    }
    fn merge(&mut self, o: &Tally) {
        self.channels += o.channels;
        self.differ += o.differ;
        self.nan_payload += o.nan_payload;
        self.up += o.up;
        self.down += o.down;
        self.far += o.far;
        self.rounded += o.rounded;
        self.exact += o.exact;
        for e in &o.examples {
            if self.examples.len() < 3 {
                self.examples.push(*e);
            }
        }
    }
    fn line(&self) -> String {
        let ex: Vec<String> =
            self.examples.iter().map(|(f, w, g)| format!("f32 {f:08x} ({}) today {w:04x} native {g:04x}", f32::from_bits(*f))).collect();
        format!(
            "channels {}, differ {} (nan payload {}, +1 place {}, -1 place {}, farther {}; where today rounded {}, where exact {}){}{}",
            self.channels,
            self.differ,
            self.nan_payload,
            self.up,
            self.down,
            self.far,
            self.rounded,
            self.exact,
            if ex.is_empty() { "" } else { "; e.g. " },
            ex.join(", ")
        )
    }
}

/// The f32 bits of half `h`, exactly (a NaN keeps its payload's top).
fn half_to_f32(h: u32) -> u32 {
    let sign = (h & 0x8000) << 16;
    let e = (h >> 10) & 0x1F;
    let m = h & 0x3FF;
    if e == 0x1F {
        return sign | 0x7F80_0000 | m << 13;
    }
    if e == 0 {
        let v = m as f32 * f32::from_bits(0x3380_0000); // 2^-24
        return sign | v.to_bits();
    }
    sign | ((e + 112) << 23) | m << 13
}

/// xorshift64*: the probe's numbers (fixed seeds, so a rerun is the same probe).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in `[lo, hi)`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }
}

/// The lanes' inputs: `LANES` of (u, v, lod, mip) then `LANES` of (du/dx, dv/dx, du/dy, dv/dy).
fn inputs() -> Vec<f32> {
    let mut rng = Rng(0x59B1_BA49_4F18_C894);
    let mut q = Vec::with_capacity(LANES as usize * 8);
    for i in 0..LANES {
        let (u, v) = if i % 4 == 0 {
            // a texel centre of mip 0: point and linear agree with the texel there
            ((((rng.next() >> 32) % u64::from(SIDE)) as f32 + 0.5) / SIDE as f32, (((rng.next() >> 32) % u64::from(SIDE)) as f32 + 0.5) / SIDE as f32)
        } else {
            (rng.range(-0.25, 1.25), rng.range(-0.25, 1.25))
        };
        let lod = if i % 8 == 1 { (rng.next() % u64::from(MIPS)) as f32 } else { rng.range(-1.0, 7.5) };
        q.extend([u, v, lod, (rng.next() % u64::from(MIPS)) as f32]);
    }
    for _ in 0..LANES {
        let m = rng.range(-9.0, 2.0).exp2();
        let ratio = rng.range(-4.0, 0.0).exp2();
        let a = rng.range(0.0, std::f32::consts::TAU);
        let (s, c) = a.sin_cos();
        q.extend([m * c, m * s, -m * ratio * s, m * ratio * c]);
    }
    q
}

/// The finite set's bytes from the random set's, for `kind`.
fn make_finite(kind: Finite, row: &mut [u8]) {
    match kind {
        Finite::Always | Finite::Bc6 => {}
        Finite::Half => {
            for h in row.chunks_exact_mut(2) {
                let v = u16::from_le_bytes([h[0], h[1]]);
                let v = if v & 0x7C00 == 0x7C00 { v & !0x0400 } else { v };
                h.copy_from_slice(&v.to_le_bytes());
            }
        }
        Finite::Single => {
            for w in row.chunks_exact_mut(4) {
                let v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                let e = ((v >> 23) & 0xFF).clamp(96, 158);
                let v = (v & 0x807F_FFFF) | e << 23;
                w.copy_from_slice(&v.to_le_bytes());
            }
        }
        Finite::Packed => {
            for w in row.chunks_exact_mut(4) {
                let mut v = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                // exponents: R bits 6-10, G 17-21, B 27-31
                for shift in [6, 17, 27] {
                    if (v >> shift) & 0x1F == 0x1F {
                        v &= !(1 << shift);
                    }
                }
                w.copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// The dxc to run: the one `DXC` names, else the newest Windows Kits x64 one, else `dxc`.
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

/// The program as DXIL (`cs_6_2`, 16-bit types on) for `form` and `op`.
fn compile(form: u32, op: Op) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("cmac-d16-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let k = OPS.iter().position(|&o| o == op).unwrap();
    let input = dir.join("probe.hlsl");
    let output = dir.join(format!("probe-{form}-{k}.dxil"));
    std::fs::write(&input, PROGRAM).unwrap();
    let ran = std::process::Command::new(dxc())
        .args(["-nologo", "-O3", "-T", "cs_6_2", "-E", "cs", "-enable-16bit-types"])
        .arg("-D")
        .arg(format!("FORM={form}"))
        .arg("-D")
        .arg(format!("OP={k}"))
        .arg("-Fo")
        .arg(&output)
        .arg(&input)
        .output()
        .expect("dxc did not start: name it in DXC");
    assert!(ran.status.success(), "dxc form {form} {}: {}", op.name(), String::from_utf8_lossy(&ran.stderr));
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

struct Probe {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    root: ID3D12RootSignature,
    /// `[form][op]`.
    psos: Vec<Vec<ID3D12PipelineState>>,
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    input: ID3D12Resource,
    out: ID3D12Resource,
    back: ID3D12Resource,
    fence: ID3D12Fence,
    fenced: std::cell::Cell<u64>,
}

/// One case: an operation, the sampler it uses, and where its two results go.
struct Case {
    op: Op,
    sampler: usize,
}

impl Probe {
    fn new() -> Option<Probe> {
        // SAFETY: plain DXGI enumeration; the adapters live through the loop.
        let adapters: Vec<IDXGIAdapter1> = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect()
        };
        // SAFETY: a live adapter.
        let vendors: Vec<u32> = adapters.iter().map(|a| unsafe { a.GetDesc1() }.map_or(0, |d| d.VendorId)).collect();
        let Some(at) = vendors.iter().position(|&v| v == AMD) else {
            eprintln!("d16 probe: skipped, no AMD adapter (vendors {vendors:x?})");
            return None;
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live adapter; the out pointer lives through the call.
        if unsafe { D3D12CreateDevice(&adapters[at], D3D_FEATURE_LEVEL_12_0, &mut device) }.is_err() {
            eprintln!("d16 probe: skipped, no D3D12 device on the AMD adapter");
            return None;
        }
        let d = device?;
        let mut o4 = D3D12_FEATURE_DATA_D3D12_OPTIONS4::default();
        // SAFETY: the out structure is the feature's.
        let ok = unsafe { d.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS4, (&raw mut o4).cast(), size_of_val(&o4) as u32) }.is_ok();
        if !ok || !o4.Native16BitShaderOpsSupported.as_bool() {
            eprintln!("d16 probe: skipped, no native 16-bit shader operations");
            return None;
        }
        // SAFETY: initialized descriptions throughout; every pointer lives through its call.
        unsafe {
            let queue: ID3D12CommandQueue =
                d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let range = |kind| D3D12_DESCRIPTOR_RANGE {
                RangeType: kind,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            };
            let srv_range = range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV);
            let smp_range = range(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER);
            let table = |r: &D3D12_DESCRIPTOR_RANGE| D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: r },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            };
            use crate::host::{root_param_constants, root_param_descriptor};
            let root = crate::host::root_signature_from_params(
                &d,
                &[
                    table(&srv_range),
                    table(&smp_range),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
                    root_param_constants(0, 4),
                ],
            )
            .ok()?;
            let mut psos = Vec::new();
            for form in 0..2 {
                let mut row = Vec::new();
                for op in OPS {
                    let cs = compile(form, op);
                    let pso: ID3D12PipelineState = d
                        .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                            pRootSignature: std::mem::transmute_copy(&root),
                            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
                            ..Default::default()
                        })
                        .ok()?;
                    row.push(pso);
                }
                psos.push(row);
            }
            let views: ID3D12DescriptorHeap = d
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            let samplers: ID3D12DescriptorHeap = d
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                    NumDescriptors: SAMPLERS.len() as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) as usize;
            let start = samplers.GetCPUDescriptorHandleForHeapStart();
            for (k, Sampler(_, filter, aniso, address, bias)) in SAMPLERS.iter().enumerate() {
                d.CreateSampler(
                    &D3D12_SAMPLER_DESC {
                        Filter: *filter,
                        AddressU: *address,
                        AddressV: *address,
                        AddressW: *address,
                        MipLODBias: *bias,
                        MaxAnisotropy: *aniso,
                        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
                        BorderColor: [0.0; 4],
                        MinLOD: 0.0,
                        MaxLOD: f32::MAX,
                    },
                    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + k * step },
                );
            }
            let q = inputs();
            let input = buffer(&d, (q.len() * 4) as u64, D3D12_HEAP_TYPE_UPLOAD, false, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut mapped = std::ptr::null_mut();
            input.Map(0, None, Some(&mut mapped)).ok()?;
            std::ptr::copy_nonoverlapping(q.as_ptr(), mapped.cast::<f32>(), q.len());
            input.Unmap(0, None);
            let most = Self::cases().len() as u64 * 2 * CASE_BYTES;
            let out = buffer(&d, most, D3D12_HEAP_TYPE_DEFAULT, true, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let back = buffer(&d, most, D3D12_HEAP_TYPE_READBACK, false, D3D12_RESOURCE_STATE_COPY_DEST);
            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            Some(Probe { device: d, queue, root, psos, views, samplers, input, out, back, fence, fenced: std::cell::Cell::new(0) })
        }
    }

    /// Every case: the filtered operations with every sampler, `Load` and `GatherRed` once.
    fn cases() -> Vec<Case> {
        let mut v = Vec::new();
        for op in OPS {
            if op.filtered() {
                v.extend((0..SAMPLERS.len()).map(|sampler| Case { op, sampler }));
            } else {
                v.push(Case { op, sampler: 0 });
            }
        }
        v
    }

    /// The format's support bits, or none if it cannot be a mipped 2D texture.
    fn support(&self, format: DXGI_FORMAT) -> Option<D3D12_FORMAT_SUPPORT1> {
        let mut s = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
        // SAFETY: the out structure is the feature's.
        unsafe { self.device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut s).cast(), size_of_val(&s) as u32) }.ok()?;
        let need = D3D12_FORMAT_SUPPORT1_TEXTURE2D | D3D12_FORMAT_SUPPORT1_MIP;
        (s.Support1 & need == need).then_some(s.Support1)
    }

    /// Runs every case `support` allows on a fresh texture of `format` with `finite` data (or
    /// random bytes), and returns each case's tally (none for a case the format cannot do).
    fn run(&self, format: DXGI_FORMAT, kind: Finite, finite: bool, support: D3D12_FORMAT_SUPPORT1, seed: u64) -> Vec<Option<Tally>> {
        use crate::host::transition;
        let cases = Self::cases();
        // SAFETY: an open list; every resource lives past the wait at the end.
        unsafe {
            let d = &self.device;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(SIDE),
                Height: SIDE,
                DepthOrArraySize: 1,
                MipLevels: MIPS,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            d.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).unwrap();
            let tex = made.unwrap();
            let n = usize::from(MIPS);
            let mut layouts = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n];
            let mut rows = vec![0u32; n];
            let mut row_bytes = vec![0u64; n];
            let mut total = 0u64;
            d.GetCopyableFootprints(
                &desc,
                0,
                u32::from(MIPS),
                0,
                Some(layouts.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                Some(row_bytes.as_mut_ptr()),
                Some(&mut total),
            );
            let staging = buffer(d, total, D3D12_HEAP_TYPE_UPLOAD, false, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut mapped = std::ptr::null_mut();
            staging.Map(0, None, Some(&mut mapped)).unwrap();
            let bytes = std::slice::from_raw_parts_mut(mapped.cast::<u8>(), total as usize);
            let mut rng = Rng(seed);
            for m in 0..n {
                for r in 0..rows[m] as usize {
                    let at = layouts[m].Offset as usize + r * layouts[m].Footprint.RowPitch as usize;
                    let row = &mut bytes[at..at + row_bytes[m] as usize];
                    for b in row.iter_mut() {
                        *b = (rng.next() >> 56) as u8;
                    }
                    if finite {
                        make_finite(kind, row);
                    }
                }
            }
            staging.Unmap(0, None);
            let allocator: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            for (m, layout) in layouts.iter().enumerate() {
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&tex),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: m as u32 },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&staging),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *layout },
                };
                list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            }
            list.ResourceBarrier(&[transition(&tex, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            d.CreateShaderResourceView(&tex, None, self.views.GetCPUDescriptorHandleForHeapStart());
            list.SetDescriptorHeaps(&[Some(self.views.clone()), Some(self.samplers.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetComputeRootDescriptorTable(0, self.views.GetGPUDescriptorHandleForHeapStart());
            list.SetComputeRootShaderResourceView(3, self.input.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(2, self.out.GetGPUVirtualAddress());
            let step = d.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) as u64;
            let smp0 = self.samplers.GetGPUDescriptorHandleForHeapStart();
            let mut ran = vec![false; cases.len()];
            for (k, case) in cases.iter().enumerate() {
                if support & case.op.needs() != case.op.needs() {
                    continue;
                }
                ran[k] = true;
                let op = OPS.iter().position(|&o| o == case.op).unwrap();
                list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: smp0.ptr + case.sampler as u64 * step });
                for form in 0..2 {
                    let base = (k as u64 * 2 + form as u64) * CASE_BYTES;
                    let c: [u32; 4] = [LANES, u32::from(MIPS), SIDE, base as u32];
                    list.SetPipelineState(&self.psos[form][op]);
                    list.SetComputeRoot32BitConstants(4, 4, c.as_ptr().cast(), 0);
                    list.Dispatch(LANES.div_ceil(64), 1, 1);
                }
            }
            let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            list.ResourceBarrier(&[transition(&self.out, ua, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let len = cases.len() as u64 * 2 * CASE_BYTES;
            list.CopyBufferRegion(&self.back, 0, &self.out, 0, len);
            list.ResourceBarrier(&[transition(&self.out, D3D12_RESOURCE_STATE_COPY_SOURCE, ua)]);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let f = self.fenced.get() + 1;
            self.fenced.set(f);
            self.queue.Signal(&self.fence, f).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            self.fence.SetEventOnCompletion(f, event).unwrap();
            assert_eq!(WaitForSingleObject(event, 20_000), WAIT_OBJECT_0, "the probe's list did not finish");
            CloseHandle(event).unwrap();
            let mut mapped = std::ptr::null_mut();
            self.back.Map(0, None, Some(&mut mapped)).unwrap();
            let words = std::slice::from_raw_parts(mapped.cast::<u32>(), (len / 4) as usize).to_vec();
            self.back.Unmap(0, None);
            let lanes = LANES as usize;
            cases
                .iter()
                .enumerate()
                .map(|(k, _)| {
                    if !ran[k] {
                        return None;
                    }
                    let f32s = &words[k * 2 * (CASE_BYTES as usize / 4)..];
                    let halves = &words[(k * 2 + 1) * (CASE_BYTES as usize / 4)..];
                    let mut t = Tally::default();
                    for i in 0..lanes {
                        for ch in 0..4 {
                            let f = f32s[i * 4 + ch];
                            let h = (halves[i * 4 + ch / 2] >> (16 * (ch % 2))) & 0xFFFF;
                            t.add(f, h);
                        }
                    }
                    Some(t)
                })
                .collect()
        }
    }
}

/// The probe itself (uses the card: by hand, see the module's text).
#[test]
#[ignore = "uses an AMD card (o66 C4, T03-P1): run by hand on a quiet PC, no flight up"]
fn d16_probe_rdna3() {
    let Some(probe) = Probe::new() else { return };
    let cases = Probe::cases();
    let mut all = Tally::default();
    let mut differing_formats = Vec::new();
    let mut skipped = Vec::new();
    let mut cases_run = 0usize;
    for (f, &(format, name, kind)) in FORMATS.iter().enumerate() {
        let Some(support) = probe.support(format) else {
            skipped.push(name);
            continue;
        };
        let mut per_format = Tally::default();
        let sets: &[bool] = if kind == Finite::Always || kind == Finite::Bc6 { &[false] } else { &[false, true] };
        for &finite in sets {
            let tallies = probe.run(format, kind, finite, support, 0x0D16_0000 + f as u64 * 2 + u64::from(finite));
            for (case, t) in cases.iter().zip(&tallies) {
                let Some(t) = t else { continue };
                cases_run += 1;
                if t.differ != 0 {
                    println!(
                        "d16 probe: {name} {} {} {}: {}",
                        if finite { "finite" } else { "random" },
                        case.op.name(),
                        if case.op.filtered() { SAMPLERS[case.sampler].0 } else { "-" },
                        t.line()
                    );
                }
                per_format.merge(t);
            }
        }
        println!("d16 probe: {name}: {}", per_format.line());
        if per_format.differ != 0 {
            differing_formats.push(name);
        }
        all.merge(&per_format);
    }
    if !skipped.is_empty() {
        println!("d16 probe: not a mipped 2D texture here, skipped: {}", skipped.join(", "));
    }
    if all.differ == 0 {
        println!("d16 probe verdict: bit-identical over {cases_run} cases ({} channels): the native d16 form is exact", all.channels);
    } else {
        println!(
            "d16 probe verdict: NOT bit-identical: {} formats differ ({}); over {cases_run} cases {}",
            differing_formats.len(),
            differing_formats.join(", "),
            all.line()
        );
    }
}

#[test]
fn todays_narrowing_rounds_to_nearest_even() {
    assert_eq!(today(1.0f32.to_bits()), 0x3C00);
    assert_eq!(today((-2.0f32).to_bits()), 0xC000);
    // 1 + 2^-11 is a tie between 1 and 1 + 2^-10: to even (1).
    assert_eq!(today(0x3F80_1000), 0x3C00);
    // 1 + 3 * 2^-11 ties to 1 + 2^-9 (even).
    assert_eq!(today(0x3F80_3000), 0x3C02);
    assert_eq!(today(65520.0f32.to_bits()), 0x7C00);
    assert_eq!(today(f32::INFINITY.to_bits()), 0x7C00);
    assert_eq!(today(2f32.powi(-24).to_bits()), 0x0001);
    assert_eq!(today(2f32.powi(-26).to_bits()), 0x0000);
    assert_eq!(today(0x7FC0_0000), 0x7E00);
}

#[test]
fn widening_a_half_is_exact() {
    for h in 0u32..0x10000 {
        let f = half_to_f32(h);
        if is_nan16(h) {
            assert!(f32::from_bits(f).is_nan());
        } else {
            assert_eq!(today(f), h, "{h:04x}");
        }
    }
}

#[test]
fn the_tally_sorts_differences() {
    let mut t = Tally::default();
    t.add(1.0f32.to_bits(), 0x3C00);
    t.add(1.0f32.to_bits(), 0x3C01);
    t.add(0x3F80_1000, 0x3BFF);
    t.add(0x7FC0_0000, 0x7E01);
    assert_eq!((t.channels, t.differ, t.up, t.down, t.nan_payload), (4, 3, 1, 1, 1));
    assert_eq!((t.exact, t.rounded), (1, 2));
}

#[test]
fn the_finite_sets_hold_no_specials() {
    let mut h = [0xFFu8, 0x7F, 0x00, 0x7C];
    make_finite(Finite::Half, &mut h);
    for p in h.chunks_exact(2) {
        assert_ne!(u16::from_le_bytes([p[0], p[1]]) & 0x7C00, 0x7C00);
    }
    let mut s = 0x7F80_0001u32.to_le_bytes();
    make_finite(Finite::Single, &mut s);
    assert!(f32::from_le_bytes(s).is_finite());
    let mut p = u32::MAX.to_le_bytes();
    make_finite(Finite::Packed, &mut p);
    let v = u32::from_le_bytes(p);
    for shift in [6, 17, 27] {
        assert_ne!((v >> shift) & 0x1F, 0x1F);
    }
}
