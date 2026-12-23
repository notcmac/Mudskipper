//! Sharpening of the upscaled picture, one strength for whichever upscaler
//! answers the title's (the layer's settings, [`ask`]): FSR sharpens with
//! its own RCAS, given the strength in its dispatch (`crate::fsr`), unless
//! NVIDIA Image Scaling was chosen (below, "Bright light and FSR"); DLSS
//! has no sharpening of its own, so a pass of ours (NVIDIA Image Scaling in
//! its sharpen-only mode, or AMD's RCAS or CAS) runs on DLSS's output, in the
//! title's list where the dispatch stands. With the title's own upscaler
//! nothing is sharpened.
//!
//! The title sharpens neither: its FidelityFX dispatch asks for none (the
//! FSR object's sharpness, 0 from its constructor), and its own sharpening
//! pass runs only below upscaler mode 2, so never with TAA2 (6) or
//! FidelityFX (7). Off
//! by default, as on the console.
//!
//! # The pass ([`record`])
//!
//! NVIDIA's sources (Image Scaling SDK 1.0.3, MIT: `nis/LICENSE.txt`),
//! unchanged, `NVSharpen` with the options NVIDIA's `NISOptimizer` gives
//! sharpening alone on its own cards (DLSS runs on no other), compiled by
//! `D3DCompile` at the first pass (`crate::host::compile`, cs_5_1; NIS's
//! HLSL 5 path takes both compilers it may be, Microsoft's and Wine's
//! vkd3d-shader). NIS reads one texture and writes another; DLSS wrote the
//! title's output, so the output's first subresource is copied into a
//! texture of ours (made for its size and format, again when they change)
//! and NIS writes from that back into the output. The output stands in the
//! unordered access layout the title hands it in (`crate::dlss` `output`):
//! it is taken to the copy's layout and back around the copy, and NIS
//! writes it there. Our texture rests in the common layout, which holds
//! the shader's read, and is taken to the copy's layout and back around
//! the copy; those barriers order the copy after the previous pass's read
//! and before this one's. Root
//! signature, pipeline and the shader-visible heap of the two views are
//! ours; the title's next draw or dispatch sets its own again
//! (`crate::draw::State::after_foreign`, as after NGX).
//!
//! The mode follows the context's FFX_HDR. With it the upscaler's output
//! is linear and scene-referred (the title's tone mapping comes after it):
//! NIS's linear HDR mode, which sharpens the square root of the luminance
//! and scales the colour by the change, never below 0, and with no clamp
//! (its clamp, at 12.5, would cut the highlights the tone mapping has yet
//! to compress). Without it the input is in [0, 1], as FSR takes it: the
//! SDR mode, which adds the change to each channel, clamped to [0, 1].
//! Not known: where the title's unexposed values lie against the scale
//! NIS's linear mode is tuned for (1.0 is 80 nits, 12.5 is 1000); its edge
//! threshold and its luminance ramp are absolute, its correction relative.
//!
//! A failure (the compiler, the host's objects, a format the host cannot
//! sample or store) is said once and gives the pass up for the run: the
//! picture stays as DLSS made it.
//!
//! # The filter ([`filter`], `CMAC_SHARPENER`)
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 69079db (skuza-oss,
//! "replace NIS with HDR-safe AMD RCAS ... and CAS sharpening"), 2026-12-11:
//! the pass may run AMD FidelityFX RCAS (vodka's default: a five-tap cross
//! with anti-ringing bounds and single-pixel noise damping) or AMD
//! FidelityFX CAS (contrast-adaptive, 3 by 3) in place of NIS. In linear HDR
//! both work on a hue-keeping curve (below, "Bright light and FSR") and go
//! back to linear with a ceiling taken from the neighbours, so bright edges get no dark rings and highlights do not
//! spike; that answers the "not known" of NIS's absolute HDR scale above.
//! vodka's shader is taken as it is; vodka's zero-copy target (DLSS writing
//! into a texture of vodka's) is not: here the pass keeps this file's copy
//! of the output, so the DLSS call and its barriers stay as they are, and
//! only the shader, its constants and its group size change with the filter.
//! Unset, RCAS on an NVIDIA card (DLSS runs on no other), NIS on an AMD
//! one; `nis`, `rcas` or `cas` asks for one. The strength is the menu's, as
//! before (off by default).
//!
//! # Without the copy ([`prepare_dlss_target`], [`record_from`], `CMAC_SHARPEN_DIRECT`)
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 94e8ede ("sprint6(gpu): ...
//! zero-copy NIS sharpen", in 0.7.7), as it stands in v0.9.0
//! `crates/larp-gpu/src/sharpen.rs` (`prepare_dlss_target`, `record_from`),
//! 2026-12-22: unless `CMAC_SHARPEN_DIRECT=0` DLSS is given a texture of ours
//! as its output (the output's size and format, in the unordered access
//! layout the title's output stands in), and the pass reads that and writes
//! the title's output. What the pass reads is what DLSS wrote and what it
//! writes is the output, as with the copy; the copy of the whole output
//! (2560 by 1440 16-bit float texels at the owner's settings, each rendered
//! frame) and the four barriers around it are not recorded. With `0`
//! [`record`] and the copy stay as they were. Not vodka's: the switch; the
//! copy kept beside it (vodka has the one way); the extent DLSS writes must
//! be the whole texture (`whole`: else the pass would write what an
//! earlier frame left in our texture outside it); a texture that cannot be
//! made refuses the way for the run and the copy goes on (`refuse`), where
//! vodka gives the sharpening up. The DLSS call (`crate::dlss` `dispatch`)
//! hands its output over since the merge of 2026-12-22; a caller that does
//! not leaves the switch without effect, and that is said once.
//!
//! # Bright light and FSR
//!
//! From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), 34dcd53,
//! `crates/larp-gpu/src/sharpen.rs` and `fsr.rs`; 2026-12-22.
//!
//! - RCAS's and CAS's curve was `sqrt(m / (1 + m))`, whose way back was cut
//!   at 0.9999: every light over about 5,000 (the picture is linear light
//!   before the title's tone mapping) came out of the sharpening as 5,000, and
//!   so did what is made of it after, such as bloom. Now it is
//!   `sqrt(log2(1 + m) / 16)`, which holds the whole range of the texture
//!   (65,504) and goes back to the value it came from.
//!   `CMAC_SHARPEN_BRIGHT_LIGHT=0`: the curve before.
//! - With FSR: where NVIDIA Image Scaling was chosen by name, FSR is given no
//!   strength and the pass runs on its picture ([`record_behind_fsr`]), so it
//!   is sharpened once, with the filter chosen. Where the pass cannot run
//!   ([`behind_fsr`], asked before FSR's dispatch) FSR sharpens as before.
//!   vodka has FSR write into its texture and sharpens from there; here the
//!   pass keeps this file's copy of the output, as with DLSS.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{AcqRel, Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::barriers::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_SHADER_RESOURCE, LAYOUT_COMMON, LAYOUT_UNORDERED_ACCESS};
use crate::host::HostList;

/// The strength asked for, 0 (off) to 1, as an `f32`'s bits.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// Asks for a strength, 0 (off) to 1; taken at the next dispatch.
pub fn ask(strength: f64) {
    // (Off has zero bits whatever asked for it, negative zero too: `take_disabled` compares them.)
    let s = if strength.is_finite() && strength > 0.0 { strength.min(1.0) as f32 } else { 0.0 };
    if ASKED.swap(s.to_bits(), AcqRel) != 0 && s == 0.0 {
        TRIM_DISABLED.store(true, Release);
    }
}

// From vodka (skuza-oss/vodka), v0.9.0, commit 15449c1, `crates/larp-gpu/src/sharpen.rs` (`ask`, `trim_disabled`,
// `take_disabled_copy`; its PR #3741 by @NebulaeTUT), GPL-3.0-or-later; 2026-12-22. `CMAC_SHARPEN_TRIM=0`: the
// textures stay for the run, as before.
/// Sharpening was turned off and its textures are still to be let go.
static TRIM_DISABLED: AtomicBool = AtomicBool::new(false);

/// Lets the pass's textures go once sharpening is turned off, at a present: no driver work inside a settings
/// callback. Lists on their way hold the ones they read.
pub(crate) fn trim_disabled() {
    static ON: OnceLock<bool> = OnceLock::new();
    if TRIM_DISABLED.load(Relaxed)
        && TRIM_DISABLED.swap(false, AcqRel)
        && crate::perf_flags::env_bool(&ON, "CMAC_SHARPEN_TRIM", "sharpening's textures let go when it is turned off")
        && let Some(Some(pass)) = PASS.get()
    {
        drop((take_disabled(&ASKED, &pass.copy), take_disabled(&ASKED, &pass.target)));
    }
}

fn take_disabled<T>(asked: &AtomicU32, texture: &Mutex<Option<T>>) -> Option<T> {
    let mut texture = texture.lock().unwrap_or_else(|e| e.into_inner());
    // Sharpening may have been turned on again since.
    if asked.load(Acquire) == 0 { texture.take() } else { None }
}

/// The strength asked for, 0 (off) to 1.
pub fn strength() -> f32 {
    f32::from_bits(ASKED.load(Relaxed))
}

/// Which filter sharpens DLSS's picture (module comment, "The filter"). From vodka 69079db's `Mode`, with
/// this file's NIS kept as a third (2026-12-11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Filter {
    /// NVIDIA Image Scaling's sharpen-only mode, as before.
    Nis,
    /// AMD FidelityFX RCAS (vodka's default).
    Rcas,
    /// AMD FidelityFX CAS.
    Cas,
}

impl Filter {
    /// Its name in the menu's status, the log and the card zones (product names, not translated).
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Filter::Nis => "NVIDIA Image Scaling",
            Filter::Rcas => "AMD RCAS",
            Filter::Cas => "AMD CAS",
        }
    }

    /// Its pipelines' place: two each, SDR then linear HDR.
    const fn index(self, hdr: bool) -> usize {
        (self as usize) * 2 + hdr as usize
    }
}

/// `CMAC_SHARPENER`'s value: `nis`, `rcas` or `cas` (any case); anything else, or unset, `None` (the
/// card's default) (2026-12-11).
fn parse_filter(value: Option<&str>) -> Option<Filter> {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("nis") => Some(Filter::Nis),
        Some(v) if v.eq_ignore_ascii_case("rcas") => Some(Filter::Rcas),
        Some(v) if v.eq_ignore_ascii_case("cas") => Some(Filter::Cas),
        _ => None,
    }
}

/// The filter `CMAC_SHARPENER` names, read once. (Apart from [`filter`] since 2026-12-22: FSR's own
/// sharpening gives way to NIS only where NIS was chosen, not where it is an AMD card's default.)
fn chosen() -> Option<Filter> {
    static CHOSEN: OnceLock<Option<Filter>> = OnceLock::new();
    *CHOSEN.get_or_init(|| {
        let value = std::env::var("CMAC_SHARPENER").ok();
        let asked = parse_filter(value.as_deref());
        if let (Some(v), None) = (value.as_deref(), asked)
            && !v.trim().is_empty()
        {
            tracing::warn!("CMAC_SHARPENER=\"{v}\" is none of nis, rcas, cas: the card's default is used");
        }
        asked
    })
}

/// The filter of the run, read once: `CMAC_SHARPENER`, else RCAS (vodka's default) unless the card is an
/// AMD one, where NIS stays (round 3's pattern; DLSS does not run there) (2026-12-11).
pub(crate) fn filter() -> Filter {
    static FILTER: OnceLock<Filter> = OnceLock::new();
    *FILTER.get_or_init(|| {
        let asked = chosen();
        let filter = asked.unwrap_or_else(|| if crate::hwinfo::amd_card() { Filter::Nis } else { Filter::Rcas });
        tracing::info!(filter = filter.label(), set = asked.is_some(), "CMAC_SHARPENER: the filter that sharpens DLSS's picture");
        filter
    })
}

const NIS_MAIN: &str = include_str!("nis/NIS_Main.hlsl");
const NIS_SCALER: &str = include_str!("nis/NIS_Scaler.h");

/// `NISOptimizer` (`NIS_Config.h`) for sharpening alone on NVIDIA's cards:
/// 32 by 32 pixels to a group of 128 threads.
const BLOCK: u32 = 32;
const THREADS: u32 = 128;

/// Views in our heap, used as a ring: a pass writes two (our texture's
/// shader view, the output's unordered access view), which last until its
/// list has run.
const VIEWS: u32 = 64;

/// The first subresource, as a barrier's range.
const FIRST: [u32; 6] = [0; 6];

/// Why the pass was given up for the run.
static GIVEN_UP: OnceLock<String> = OnceLock::new();
/// The frame of the last DLSS evaluation ([`record`]; 0: none yet) and
/// whether it was HDR.
static LAST_DLSS: AtomicU64 = AtomicU64::new(0);
static HDR: AtomicBool = AtomicBool::new(false);
/// The pass has run behind FSR ([`record_behind_fsr`]).
static BEHIND_FSR: AtomicBool = AtomicBool::new(false);
/// Passes recorded since the last report; copies of the output made since
/// the start.
static PASSES: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);

fn give_up(why: String) {
    if GIVEN_UP.set(why.clone()).is_ok() {
        // (The filter named: vodka 69079db, 2026-12-11.)
        tracing::warn!(
            "sharpening: {} given up for the run; DLSS's picture is not sharpened, FSR sharpens its own: {why}",
            filter().label()
        );
    }
}

/// `NISConfig` (`NIS_Config.h`), the shader's constants in their order
/// (read by the shader alone, from the bytes).
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Config {
    detect_ratio: f32,
    detect_thres: f32,
    min_contrast_ratio: f32,
    ratio_norm: f32,
    contrast_boost: f32,
    eps: f32,
    sharp_start_y: f32,
    sharp_scale_y: f32,
    sharp_strength_min: f32,
    sharp_strength_scale: f32,
    sharp_limit_min: f32,
    sharp_limit_scale: f32,
    scale: [f32; 2],
    dst_norm: [f32; 2],
    src_norm: [f32; 2],
    input_viewport: [u32; 4],
    output_viewport: [u32; 4],
    reserved: [f32; 2],
}

/// The constants' 32-bit values.
const CONSTANTS: u32 = (size_of::<Config>() / 4) as u32;
const _: () = assert!(CONSTANTS == 28);

/// `NVSharpenUpdateConfig` (`NIS_Config.h`) for the whole of a `width` x
/// `height` texture, sharpness `sharpness`, linear HDR (`hdr`) or SDR.
fn config(sharpness: f32, width: u32, height: u32, hdr: bool) -> Config {
    let slider = sharpness.clamp(0.0, 1.0) - 0.5;
    // Different scales below and above the middle: 0 sharpens nothing, 1
    // not too much.
    let (max_scale, min_scale, limit_scale) = if slider >= 0.0 { (1.25, 1.25, 1.25) } else { (1.75, 1.0, 1.0) };
    let (detect_thres, min_contrast, max_contrast, start_y, end_y) =
        if hdr { (32.0 / 1024.0, 1.5, 5.0, 0.3, 0.5) } else { (64.0 / 1024.0, 2.0, 10.0, 0.45, 0.9) };
    let (strength_min, strength_max, limit_min, limit_max) = if hdr {
        (
            (0.4 + slider * min_scale * 1.1f32).max(0.0),
            2.2 + slider * max_scale * 1.8,
            (0.10 + slider * limit_scale * 0.28f32).max(0.06),
            0.6 + slider * limit_scale * 0.6,
        )
    } else {
        (
            (0.4 + slider * min_scale * 1.2f32).max(0.0),
            1.6 + slider * max_scale * 1.8,
            (0.14 + slider * limit_scale * 0.32f32).max(0.1),
            0.5 + slider * limit_scale * 0.6,
        )
    };
    let norm = [1.0 / width as f32, 1.0 / height as f32];
    Config {
        detect_ratio: 2.0 * 1127.0 / 1024.0,
        detect_thres,
        min_contrast_ratio: min_contrast,
        ratio_norm: 1.0 / (max_contrast - min_contrast),
        contrast_boost: 1.0,
        eps: 1.0 / 255.0,
        sharp_start_y: start_y,
        sharp_scale_y: 1.0 / (end_y - start_y),
        sharp_strength_min: strength_min,
        sharp_strength_scale: strength_max - strength_min,
        sharp_limit_min: limit_min,
        sharp_limit_scale: limit_max - limit_min,
        scale: [1.0, 1.0],
        dst_norm: norm,
        src_norm: norm,
        input_viewport: [0, 0, width, height],
        output_viewport: [0, 0, width, height],
        reserved: [0.0; 2],
    }
}

/// The shader's source: NIS's options ahead of its main file, its header
/// in the place the main file includes it.
fn source(hdr: bool) -> String {
    let options = format!(
        "#define NIS_SCALER 0\n#define NIS_HDR_MODE {}\n#define NIS_CLAMP_OUTPUT {}\n#define NIS_BLOCK_WIDTH {BLOCK}\n\
         #define NIS_BLOCK_HEIGHT {BLOCK}\n#define NIS_THREAD_GROUP_SIZE {THREADS}\n",
        u8::from(hdr),
        u8::from(!hdr)
    );
    options + &NIS_MAIN.replacen("#include \"NIS_Scaler.h\"", NIS_SCALER, 1)
}

/// RCAS's and CAS's constants (vodka 69079db's `Params`), the first four of the root signature's 28
/// (2026-12-11).
#[repr(C)]
#[derive(Clone, Copy)]
struct AmdParams {
    width: u32,
    height: u32,
    strength: f32,
    _pad: u32,
}

/// Their 32-bit values.
const AMD_CONSTANTS: u32 = (size_of::<AmdParams>() / 4) as u32;
const _: () = assert!(AMD_CONSTANTS == 4 && AMD_CONSTANTS <= CONSTANTS);

/// RCAS's and CAS's thread groups: 8 by 8 pixels.
const AMD_GROUP: u32 = 8;

/// Whether RCAS and CAS keep light over about 5,000 (module comment, "Bright light and FSR"): on unless
/// `CMAC_SHARPEN_BRIGHT_LIGHT` is 0 or off. Read once, at the first sharpened picture, with a line in the log.
fn bright_light() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_SHARPEN_BRIGHT_LIGHT", "sharpening keeps light over 5,000 (RCAS and CAS)")
}

/// RCAS and CAS, HDR-safe: vodka 69079db's shader (skuza-oss, written after AMD FidelityFX's RCAS and CAS
/// algorithms), as vodka has it at v0.5.5 (2026-12-11), with the curve and the bounds of v0.9.0 (34dcd53,
/// 2026-12-22; `SHARPEN_BRIGHT` 0: the curve before). It reads `t0` (this file's copy of the output) and writes `u0` (the
/// output); the root signature's sampler is not read.
const AMD_BODY: &str = r#"
cbuffer Params : register(b0) {
    uint g_width;
    uint g_height;
    float g_strength;
    uint g_pad;
};

Texture2D<float4> g_src : register(t0);
RWTexture2D<float4> g_dst : register(u0);

float3 sanitize(float3 c) {
    return float3(
        (c.r > 0.0) ? min(c.r, 65504.0) : 0.0,
        (c.g > 0.0) ? min(c.g, 65504.0) : 0.0,
        (c.b > 0.0) ? min(c.b, 65504.0) : 0.0
    );
}

float4 load_clamped(int2 p) {
    int2 q = clamp(p, int2(0, 0), int2((int)g_width - 1, (int)g_height - 1));
    return g_src.Load(int3(q, 0));
}

float3 to_work(float3 c) {
    c = sanitize(c);
#if SHARPEN_HDR && SHARPEN_BRIGHT
    // Map the full finite FP16 range into [0, 1] without losing highlight
    // headroom to an inverse asymptote, the hue kept.
    float m = max(c.r, max(c.g, c.b));
    float tm = sqrt(log2(1.0 + m) * (1.0 / 16.0));
    return (m > 0.0) ? c * (tm / m) : float3(0.0, 0.0, 0.0);
#elif SHARPEN_HDR
    // Hue-preserving perceptual Reinhard: maps linear [0, +inf) -> [0, 1)
    // with ~gamma-2 perceptual spacing in shadows/midtones and smooth roll-off
    // on bright specular highlights.
    float m = max(c.r, max(c.g, c.b));
    float tm = sqrt(m / (1.0 + m));
    return (m > 1e-6) ? c * (tm / m) : float3(0.0, 0.0, 0.0);
#else
    return saturate(c);
#endif
}

float3 from_work(float3 t, float max_linear) {
#if SHARPEN_HDR && SHARPEN_BRIGHT
    t = max(t, 0.0);
    float tm = max(t.r, max(t.g, t.b));
    if (tm <= 1e-7) {
        return float3(0.0, 0.0, 0.0);
    }
    float u = min(tm, 1.0);
    float m = exp2(u * u * 16.0) - 1.0;
    // Limit overshoot both locally and at the FP16 storage boundary.
    m = min(m, max_linear * 1.25 + 0.25);
    m = min(m, 65504.0);
    return t * (m / tm);
#elif SHARPEN_HDR
    t = max(t, 0.0);
    float tm = max(t.r, max(t.g, t.b));
    if (tm <= 1e-6) {
        return float3(0.0, 0.0, 0.0);
    }
    float u = min(tm, 0.9999);
    float u2 = u * u;
    float m = u2 / max(1.0 - u2, 1e-4);
    // Bound linear peak relative to local neighborhood so highlights never
    // spike near the Reinhard asymptote into bloom blowups or fireflies.
    m = min(m, max_linear * 1.25 + 0.25);
    return t * (m / tm);
#else
    return saturate(t);
#endif
}

float fast_luma(float3 c) {
    return 0.25 * c.r + 0.5 * c.g + 0.25 * c.b;
}

float max3(float3 v) {
    return max(v.r, max(v.g, v.b));
}

[numthreads(8, 8, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= g_width || tid.y >= g_height) {
        return;
    }
    int2 pos = int2(tid.xy);
    float4 center = load_clamped(pos);
    float3 b_lin = sanitize(load_clamped(pos + int2( 0, -1)).rgb);
    float3 d_lin = sanitize(load_clamped(pos + int2(-1,  0)).rgb);
    float3 e_lin = sanitize(center.rgb);
    float3 f_lin = sanitize(load_clamped(pos + int2( 1,  0)).rgb);
    float3 h_lin = sanitize(load_clamped(pos + int2( 0,  1)).rgb);

    float3 b = to_work(b_lin);
    float3 d = to_work(d_lin);
    float3 e = to_work(e_lin);
    float3 f = to_work(f_lin);
    float3 h = to_work(h_lin);

    float max_lin = max(max(max(max3(b_lin), max3(d_lin)), max(max3(f_lin), max3(h_lin))), max3(e_lin));
    float s = saturate(g_strength);

#if SHARPEN_CAS
    // AMD FidelityFX CAS (Contrast Adaptive Sharpening) with 3x3 soft min/max.
    float3 a_lin = sanitize(load_clamped(pos + int2(-1, -1)).rgb);
    float3 c_lin = sanitize(load_clamped(pos + int2( 1, -1)).rgb);
    float3 g_lin = sanitize(load_clamped(pos + int2(-1,  1)).rgb);
    float3 i_lin = sanitize(load_clamped(pos + int2( 1,  1)).rgb);
    float3 a = to_work(a_lin);
    float3 c = to_work(c_lin);
    float3 g = to_work(g_lin);
    float3 i = to_work(i_lin);
    max_lin = max(max_lin, max(max(max3(a_lin), max3(c_lin)), max(max3(g_lin), max3(i_lin))));

    float3 mnRGB = min(min(min(d, e), min(f, b)), h);
    float3 mnRGB2 = min(mnRGB, min(min(a, c), min(g, i)));
    mnRGB += mnRGB2;

    float3 mxRGB = max(max(max(d, e), max(f, b)), h);
    float3 mxRGB2 = max(mxRGB, max(max(a, c), max(g, i)));
    mxRGB += mxRGB2;

    float3 rcpMRGB = rcp(max(mxRGB, 1e-5));
    float3 ampRGB = sqrt(saturate(min(mnRGB, 2.0 - mxRGB) * rcpMRGB));

    // Scale linearly from 0.0 (off) to 1.0 (full official CAS peak -1/5) so
    // low values (0.1..0.3) are genuinely subtle instead of jumping straight
    // to -1/8.
    float3 wRGB = ampRGB * (-0.2 * s);
    float3 rcpWeightRGB = rcp(1.0 + 4.0 * wRGB);
    float3 outRGB = (b * wRGB + d * wRGB + f * wRGB + h * wRGB + e) * rcpWeightRGB;
#else
    // AMD FidelityFX RCAS (Robust Contrast Adaptive Sharpening) with single-
    // pixel denoise damping and analytical anti-ringing lobe bounds.
    float bL = fast_luma(b);
    float dL = fast_luma(d);
    float eL = fast_luma(e);
    float fL = fast_luma(f);
    float hL = fast_luma(h);

    float nz = 0.25 * (bL + dL + fL + hL) - eL;
    float maxL = max(max(max(bL, dL), max(fL, hL)), eL);
    float minL = min(min(min(bL, dL), min(fL, hL)), eL);
    nz = saturate(abs(nz) * rcp(max(maxL - minL, 1e-5)));
    nz = -0.5 * nz + 1.0;

    float3 mn4 = min(min(b, d), min(f, h));
    float3 mx4 = max(max(b, d), max(f, h));

    float3 hitMin = min(mn4, e) * rcp(max(4.0 * mx4, 1e-5));
    float3 hitMax = (1.0 - max(mx4, e)) * rcp(min(4.0 * mn4 - 4.0, -1e-5));
    float3 lobeRGB = max(-hitMin, hitMax);

    // RCAS limit: 0.25 - 1/16 = 0.1875.
    float lobe = max(-0.1875, min(max3(lobeRGB), 0.0)) * s * nz;
    float3 outRGB = (lobe * (b + d + f + h) + e) * rcp(4.0 * lobe + 1.0);
#endif

    g_dst[pos] = float4(from_work(outRGB, max_lin), center.a);
}
"#;

/// The shader's source for `filter` and `hdr`: NIS's ([`source`]), or vodka 69079db's RCAS or CAS with
/// its two defines (2026-12-11) and the one of their curve (`bright`, [`bright_light`]).
fn filter_source(filter: Filter, hdr: bool, bright: bool) -> String {
    match filter {
        Filter::Nis => source(hdr),
        Filter::Rcas | Filter::Cas => format!(
            "#define SHARPEN_HDR {}\n#define SHARPEN_CAS {}\n#define SHARPEN_BRIGHT {}\n{AMD_BODY}",
            u8::from(hdr),
            u8::from(filter == Filter::Cas),
            u8::from(bright)
        ),
    }
}

/// What the pass records with: the heap of its views, the root signature,
/// a pipeline for each mode (SDR, linear HDR; made at its first pass, None
/// if it could not be), and our texture.
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    // (Two for each filter, SDR then linear HDR: `Filter::index`; vodka 69079db, 2026-12-11.)
    pipelines: [OnceLock<Option<ID3D12PipelineState>>; 6],
    copy: Mutex<Option<ID3D12Resource>>,
    /// Our texture that DLSS writes in place of the output (`CMAC_SHARPEN_DIRECT`, [`Pass::target`]).
    target: Mutex<Option<ID3D12Resource>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// (Outside [`pass`] since 2026-12-22, for what asks without making it.)
static PASS: OnceLock<Option<Pass>> = OnceLock::new();

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    PASS.get_or_init(|| Pass::new(device).map_err(|e| give_up(format!("its heap or root signature ({e})"))).ok())
        .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        // t0, then u0.
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1)];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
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
        // s0: NIS's `samplerLinearClamp`.
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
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
        // SAFETY: the description points at the live parameters, ranges and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                pipelines: [const { OnceLock::new() }; 6],
                copy: Mutex::new(None),
                target: Mutex::new(None),
            })
        }
    }

    /// The pipeline of `filter` in the linear HDR mode (`hdr`) or the SDR one (the filter: vodka 69079db,
    /// 2026-12-11).
    fn pipeline(&self, device: &ID3D12Device, filter: Filter, hdr: bool) -> Option<&ID3D12PipelineState> {
        self.pipelines[filter.index(hdr)]
            .get_or_init(|| {
                let made = self.make(device, filter, hdr);
                made.map_err(|e| give_up(format!("its {} pipeline, HDR {hdr} ({e})", filter.label()))).ok()
            })
            .as_ref()
    }

    fn make(&self, device: &ID3D12Device, filter: Filter, hdr: bool) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        // (Asked for a filter that has a curve only, so its line is in the log of a run it matters to.)
        let bright = filter != Filter::Nis && bright_light();
        let code = crate::host::compile(&filter_source(filter, hdr, bright), s!("main"), s!("cs_5_1"))?;
        // SAFETY: the description points at the live code and root
        // signature through the call.
        unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
        }
    }

    /// Our texture for an output of `desc`: the one there is if it has the
    /// output's size and format, else a new one in the common layout.
    fn copy(&self, device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, hdr: bool) -> Option<ID3D12Resource> {
        let mut copy = self.copy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = copy.as_ref() {
            // SAFETY: a live resource.
            let d = unsafe { c.GetDesc() };
            if (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format) {
                return Some(c.clone());
            }
        }
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
            give_up(format!("the output is no plain 2D texture ({desc:?})"));
            return None;
        }
        if !usable(device, desc.Format) {
            give_up(format!("the output's format {} cannot be sampled and stored by shaders on this host", desc.Format.0));
            return None;
        }
        let made_desc = D3D12_RESOURCE_DESC {
            MipLevels: 1,
            Alignment: 0,
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..*desc
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture; the common state is the
        // common layout.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &made_desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut made,
            )
        };
        let made = match (result, made) {
            (Ok(()), Some(t)) => t,
            (result, _) => {
                give_up(format!("a copy of the output ({}x{}, format {}: {result:?})", desc.Width, desc.Height, desc.Format.0));
                return None;
            }
        };
        crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
        crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
        MADE.fetch_add(1, Relaxed);
        tracing::info!(
            size = format_args!("{}x{}", desc.Width, desc.Height),
            format = desc.Format.0,
            mode = if hdr { "linear HDR" } else { "SDR" },
            strength = strength(),
            // (The filter named: vodka 69079db, 2026-12-11.)
            "sharpening: {} on the upscaled picture; a copy of the output made for its size and format",
            filter().label()
        );
        *copy = Some(made.clone());
        Some(made)
    }

    /// Our texture for DLSS to write in place of an output of `desc` (`CMAC_SHARPEN_DIRECT`, module
    /// comment; vodka 94e8ede's scratch target): the one there is if it has the output's size and
    /// format, else a new one that takes unordered access and stands in that layout, as the title's
    /// output does when DLSS writes it. None, said once, refuses the way for the run ([`refuse`]): the
    /// copy goes on.
    fn target(&self, device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, hdr: bool) -> Option<ID3D12Resource> {
        let mut target = self.target.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = target.as_ref() {
            // SAFETY: a live resource.
            let d = unsafe { t.GetDesc() };
            if (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format) {
                return Some(t.clone());
            }
        }
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
            refuse(format!("the output is no plain 2D texture ({desc:?})"));
            return None;
        }
        if !usable(device, desc.Format) {
            refuse(format!("the output's format {} cannot be sampled and stored by shaders on this host", desc.Format.0));
            return None;
        }
        let made_desc = target_desc(desc);
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture; the unordered access state is
        // the unordered access layout.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &made_desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut made,
            )
        };
        let made = match (result, made) {
            (Ok(()), Some(t)) => t,
            (result, _) => {
                refuse(format!("a texture for DLSS to write ({}x{}, format {}: {result:?})", desc.Width, desc.Height, desc.Format.0));
                return None;
            }
        };
        crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
        crate::residency::set_resource(device, &made, crate::residency::Priority::Critical);
        MADE.fetch_add(1, Relaxed);
        tracing::info!(
            size = format_args!("{}x{}", desc.Width, desc.Height),
            format = desc.Format.0,
            mode = if hdr { "linear HDR" } else { "SDR" },
            strength = strength(),
            "sharpening: {} on DLSS's picture; a texture of the output's size and format made for DLSS to write, \
             no copy of the output (CMAC_SHARPEN_DIRECT)",
            filter().label()
        );
        *target = Some(made.clone());
        Some(made)
    }
}

/// The description of our texture that DLSS writes in place of an output of `desc`
/// ([`Pass::target`]): the output's size and format, one mip, and unordered access, which DLSS's
/// write needs and the pass's read does not mind.
fn target_desc(desc: &D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        MipLevels: 1,
        Alignment: 0,
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..*desc
    }
}

/// Whether shaders on the host can sample `format` and store to it through
/// a typed unordered access view.
fn usable(device: &ID3D12Device, format: DXGI_FORMAT) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
    };
    asked.is_ok()
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0 != 0
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
}

/// A DLSS evaluation was recorded into `list` (`crate::dlss` `dispatch`),
/// writing `output` (the host texture of the title's output) in linear HDR
/// (`hdr`, the context's FFX_HDR) or not: where a strength is asked, the
/// pass is recorded behind it (module comment), and the title's state is
/// set again by its next draw or dispatch.
pub(crate) fn record(list: &HostList, state: &mut crate::draw::State, output: *mut c_void, hdr: bool) {
    LAST_DLSS.store(crate::frame::current().max(1), Relaxed);
    HDR.store(hdr, Relaxed);
    // `CMAC_SHARPEN_DIRECT` asked, and the DLSS call does not hand its
    // output over ([`prepare_dlss_target`]): said once; the copy goes on.
    if direct() && !HANDED.load(Relaxed) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                "sharpening: CMAC_SHARPEN_DIRECT changes nothing in this build, the DLSS call does not hand its output \
                 over; DLSS's output is copied as before (said once)"
            );
        });
    }
    // (Merged 2026-12-22: the strength and the given-up pass are asked below and in `record_with`,
    // where vodka-picture's port moved them.)
    // SAFETY: the host texture of the title's output, alive while the
    // title's resource is, through this call.
    let Some(output) = (unsafe { ID3D12Resource::from_raw_borrowed(&output) }) else { return };
    let strength = strength();
    if strength <= 0.0 {
        return;
    }
    // (The run's filter: NIS, RCAS or CAS; vodka 69079db, 2026-12-11.)
    record_with(list, state, output, hdr, filter(), strength, false);
}

/// The strength FSR is given for its own sharpening, and whether the pass runs behind it instead: with NIS
/// chosen by name and ready, never both. `ready` is asked only then. (vodka 34dcd53's `fsr_sharpening`:
/// FSR keeps its own where another filter or none was chosen, and where NIS cannot run.)
fn with_fsr(strength: f32, chosen: Option<Filter>, ready: impl FnOnce() -> bool) -> (f32, bool) {
    if chosen == Some(Filter::Nis) && strength > 0.0 && ready() { (0.0, true) } else { (strength, false) }
}

/// [`with_fsr`] for the picture FSR is about to write into `output` (the host texture of the title's
/// output) in linear HDR (`hdr`) or not: ready is all that the pass needs, made now if it was not there.
pub(crate) fn behind_fsr(output: &ID3D12Resource, hdr: bool, strength: f32) -> (f32, bool) {
    with_fsr(strength, chosen(), || {
        if GIVEN_UP.get().is_some() {
            return false;
        }
        let Some(host) = crate::host::host() else { return false };
        let Some(pass) = pass(&host.device) else { return false };
        // SAFETY: a live resource.
        let desc = unsafe { output.GetDesc() };
        pass.pipeline(&host.device, Filter::Nis, hdr).is_some() && pass.copy(&host.device, &desc, hdr).is_some()
    })
}

/// As [`record`], behind an FSR dispatch that was given no strength ([`behind_fsr`]), with `output` still in
/// the unordered access layout FSR wrote it in.
pub(crate) fn record_behind_fsr(
    list: &HostList,
    state: &mut crate::draw::State,
    output: &ID3D12Resource,
    hdr: bool,
    strength: f32,
) {
    if !BEHIND_FSR.swap(true, Relaxed) {
        tracing::info!(strength, hdr, "sharpening: {} on FSR's picture, in place of FSR's own", Filter::Nis.label());
    }
    record_with(list, state, output, hdr, Filter::Nis, strength, true);
}

/// The pass itself, for [`record`] and [`record_behind_fsr`] (`fsr`).
fn record_with(
    list: &HostList,
    state: &mut crate::draw::State,
    output: &ID3D12Resource,
    hdr: bool,
    filter: Filter,
    strength: f32,
    fsr: bool,
) {
    if GIVEN_UP.get().is_some() {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let Some(pass) = pass(&host.device) else { return };
    let Some(pipeline) = pass.pipeline(&host.device, filter, hdr) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    let Some(copy) = pass.copy(&host.device, &desc, hdr) else { return };
    let (width, height) = (desc.Width as u32, desc.Height);
    let constants = config(strength, width, height, hdr);
    // RCAS's and CAS's four constants and 8 by 8 groups, NIS's 28 and its blocks (2026-12-11).
    let amd = AmdParams { width, height, strength, _pad: 0 };
    let (count, values, group) = match filter {
        Filter::Nis => (CONSTANTS, (&raw const constants).cast::<c_void>(), BLOCK),
        Filter::Rcas | Filter::Cas => (AMD_CONSTANTS, (&raw const amd).cast::<c_void>(), AMD_GROUP),
    };
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let location = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let [output_there, output_back] = crate::barriers::around(output, FIRST, LAYOUT_UNORDERED_ACCESS, ACCESS_COPY_SOURCE);
    let [copy_there, copy_back] = crate::barriers::around(&copy, FIRST, LAYOUT_COMMON, ACCESS_COPY_DEST);
    // (One zone per filter, as vodka 69079db names them; 2026-12-11.)
    crate::cardzones::own(
        list,
        match filter {
            _ if fsr => "layer: NIS sharpening of FSR's picture",
            Filter::Nis => "layer: NIS sharpening of DLSS's picture",
            Filter::Rcas => "layer: AMD RCAS sharpening of DLSS's picture",
            Filter::Cas => "layer: AMD CAS sharpening of DLSS's picture",
        },
    );
    #[cfg(feature = "diagnostics")]
    list.note_op(|| format!("{} sharpening (ours): the upscaler's output copied, sharpened back into it", filter.label()));
    let l = &list.list;
    // SAFETY: an open list; slots of our heap; the output, live, and our
    // texture, which the list keeps; our heap, root signature and pipeline,
    // live as long as the process; constants of the root signature's count.
    unsafe {
        host.device.CreateShaderResourceView(&copy, Some(&read), cpu(0));
        // (The sharpener's, whichever filter it is: 2026-12-11.)
        crate::shows::wrote(cpu(0), Some(&copy), "as the sharpener's view of its copy of the upscaled picture");
        host.device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write), cpu(1));
        crate::shows::wrote(cpu(1), Some(output), "as the sharpener's view of the upscaled picture");
        crate::barriers::record_textures(l, &[output_there, copy_there]);
        l.CopyTextureRegion(&location(&copy), 0, 0, 0, &location(output), None);
        crate::barriers::record_textures(l, &[output_back, copy_back]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(pipeline);
        l.SetComputeRoot32BitConstants(0, count, values, 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(width.div_ceil(group), height.div_ceil(group), 1);
    }
    list.keep(&copy);
    state.after_foreign(list);
    PASSES.fetch_add(1, Relaxed);
}

// ---- The plain upscale ----
//
// From vodka (skuza-oss/vodka), v0.9.0, commit e71f45a, `crates/larp-gpu/src/sharpen.rs` (`UPSCALE_SOURCE`,
// `plain_upscale`; there since 167cc7d, "Use a bilinear menu pass for brief gaps in Ray Reconstruction guides"),
// GPL-3.0-or-later; 2026-12-22. A frame Ray Reconstruction cannot take because the world's G-buffer is not drawn
// (a menu), while no Super Resolution feature is held, is upscaled by this pass and not by a Super Resolution
// feature made for it (`crate::dlss` `keep.rs`). It records with the sharpening pass's root signature, of which
// it sets four constants, and its view ring.
//
// Not vodka's: the pipeline is made by [`prepare_plain`] when the title makes its upscaler's context, on a thread
// of its own, and [`plain_upscale`] never makes it (the owner's rule of 2026-12-22: no pipeline work while
// playing); vodka makes it at the first such frame. Until it is there, and if it could not be made, such a frame
// is Super Resolution's, as before.

/// Bilinear menu upscale using the sharpening pass's root signature and view ring.
const UPSCALE_SOURCE: &str = r#"
cbuffer Params : register(b0) {
    uint g_width;
    uint g_height;
    uint g_src_width;
    uint g_src_height;
};

Texture2D<float4> g_src : register(t0);
RWTexture2D<float4> g_dst : register(u0);

float4 at(int2 p) {
    int2 q = clamp(p, int2(0, 0), int2((int)g_src_width - 1, (int)g_src_height - 1));
    float4 c = g_src.Load(int3(q, 0));
    // A NaN or infinity stays out of the picture.
    return float4(
        (c.r > 0.0) ? min(c.r, 65000.0) : 0.0,
        (c.g > 0.0) ? min(c.g, 65000.0) : 0.0,
        (c.b > 0.0) ? min(c.b, 65000.0) : 0.0,
        saturate(c.a));
}

[numthreads(8, 8, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= g_width || tid.y >= g_height) {
        return;
    }
    float2 p = (float2(tid.xy) + 0.5) * float2(g_src_width, g_src_height) / float2(g_width, g_height) - 0.5;
    int2 i = int2(floor(p));
    float2 f = p - float2(i);
    float4 top = lerp(at(i), at(i + int2(1, 0)), f.x);
    float4 bottom = lerp(at(i + int2(0, 1)), at(i + int2(1, 1)), f.x);
    g_dst[tid.xy] = lerp(top, bottom, f.y);
}
"#;

/// The plain upscale's constants and its groups' side (`UPSCALE_SOURCE`).
const PLAIN_CONSTANTS: u32 = 4;
const _: () = assert!(PLAIN_CONSTANTS <= CONSTANTS);
const PLAIN_GROUP: u32 = 8;

/// The plain upscale's pipeline; `None` inside: it could not be made. Set by [`prepare_plain`] alone.
static PLAIN: OnceLock<Option<ID3D12PipelineState>> = OnceLock::new();
/// Frames the plain upscale drew, since the start.
static PLAIN_PASSES: AtomicU64 = AtomicU64::new(0);

/// Makes the plain upscale's pipeline (and the pass's heap and root signature, if they are not there), once, on
/// a thread of its own with the pipeline workers' stack. Asked for when the title makes its upscaler's context,
/// long before the world shows; the first call starts it and no call waits for it.
pub(crate) fn prepare_plain() {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if ASKED.swap(true, Relaxed) {
        return;
    }
    let mut thread = std::thread::Builder::new().name("cmac-plain-upscale".into());
    if let Some(stack) = crate::pipeline::worker_stack_size() {
        thread = thread.stack_size(stack);
    }
    let spawned = thread.spawn(|| {
        let began = std::time::Instant::now();
        let made = std::panic::catch_unwind(make_plain).unwrap_or_else(|_| Err("panicked while being made".to_owned()));
        let ms = began.elapsed().as_secs_f64() * 1e3;
        match &made {
            Ok(_) => tracing::info!(ms = format_args!("{ms:.1}"), "plain upscale: its pipeline is made, before the world shows"),
            Err(why) => tracing::warn!("plain upscale: no pipeline ({why}); DLSS SR upscales the frames it would have drawn"),
        }
        let _ = PLAIN.set(made.ok());
    });
    if let Err(e) = spawned {
        tracing::warn!("plain upscale: no thread to make its pipeline on ({e}); DLSS SR upscales the frames it would have drawn");
        let _ = PLAIN.set(None);
    }
}

fn make_plain() -> Result<ID3D12PipelineState, String> {
    use windows::core::s;
    let host = crate::host::host().ok_or("no host device")?;
    let pass = pass(&host.device).ok_or("the sharpening pass's heap or root signature could not be made")?;
    let code = crate::host::compile(UPSCALE_SOURCE, s!("main"), s!("cs_5_1")).map_err(|e| format!("its shader: {e}"))?;
    // SAFETY: the description points at the live code and root signature through the call.
    unsafe {
        host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&pass.root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })
    }
    .map_err(|e| format!("its pipeline: {e}"))
}

/// Whether a texture of `desc` is a plain 2D one that holds a corner of `size`.
fn holds_corner(desc: &D3D12_RESOURCE_DESC, size: [u32; 2]) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.Width >= u64::from(size[0])
        && desc.Height >= size[1]
}

/// Records [`UPSCALE_SOURCE`] from `color`'s `render` corner (viewed as
/// `color_format`) into `output`'s `upscale` corner. Whether it was
/// recorded; the caller restores the title's bindings after it.
///
/// `color` stands in a layout shaders read and `output` in the unordered
/// access layout, as the upscalers take them (`crate::dlss` `input_resource`,
/// `output`). Nothing is made here: without the pipeline of [`prepare_plain`]
/// it records nothing.
pub(crate) fn plain_upscale(
    list: &HostList,
    color: &ID3D12Resource,
    color_format: DXGI_FORMAT,
    output: *mut c_void,
    render: [u32; 2],
    upscale: [u32; 2],
) -> bool {
    if render.contains(&0) || upscale.contains(&0) {
        return false;
    }
    let (Some(Some(pipeline)), Some(Some(pass))) = (PLAIN.get(), PASS.get()) else { return false };
    // SAFETY: the host texture of the title's output, alive through this call.
    let Some(output) = (unsafe { ID3D12Resource::from_raw_borrowed(&output) }) else { return false };
    let Some(host) = crate::host::host() else { return false };
    // SAFETY: live resources.
    let (src, dst) = unsafe { (color.GetDesc(), output.GetDesc()) };
    let out_format = dst.Format;
    if !holds_corner(&src, render)
        || !holds_corner(&dst, upscale)
        || src.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        || !dst.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        || crate::rr::typeless(out_format.0 as u32)
        || crate::rr::typeless(color_format.0 as u32)
        || !usable(&host.device, out_format)
        || !usable(&host.device, color_format)
    {
        return false;
    }
    let params: [u32; PLAIN_CONSTANTS as usize] = [upscale[0], upscale[1], render[0], render[1]];
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: color_format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: out_format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    crate::cardzones::own(list, "layer: plain upscale of a frame Ray Reconstruction cannot take");
    #[cfg(feature = "diagnostics")]
    list.note_op(|| "plain upscale (ours): the title's colour drawn into the upscaler's output, bilinear".to_owned());
    let l = &list.list;
    // SAFETY: an open list; slots of our heap; the title's colour and output
    // live through the list, in the states the upscalers read and write them
    // in; our heap, root signature and pipeline live for the process.
    unsafe {
        host.device.CreateShaderResourceView(color, Some(&read), cpu(0));
        crate::shows::wrote(cpu(0), Some(color), "as the plain upscale's view of the colour");
        host.device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write), cpu(1));
        crate::shows::wrote(cpu(1), Some(output), "as the plain upscale's view of the upscaled picture");
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(pipeline);
        l.SetComputeRoot32BitConstants(0, PLAIN_CONSTANTS, params.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(upscale[0].div_ceil(PLAIN_GROUP), upscale[1].div_ceil(PLAIN_GROUP), 1);
    }
    PLAIN_PASSES.fetch_add(1, Relaxed);
    true
}

/// `CMAC_SHARPEN_DIRECT`: whether the DLSS call ever handed its output over
/// ([`prepare_dlss_target`]), and why the way was refused for the run ([`refuse`]).
static HANDED: AtomicBool = AtomicBool::new(false);
static REFUSED: OnceLock<String> = OnceLock::new();

/// `CMAC_SHARPEN_DIRECT` (on unless `0`; read once and said once, at the first DLSS dispatch):
/// DLSS writes a texture of ours and the pass sharpens from it into the output, with no copy of the
/// output (module comment, "Without the copy").
pub(crate) fn direct() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_SHARPEN_DIRECT");
        tracing::info!(
            "CMAC_SHARPEN_DIRECT is {}",
            if on {
                "on: DLSS writes a texture of the layer's and the sharpening reads that, with no copy of the output"
            } else {
                "off: the sharpening copies DLSS's output and writes back into it, as before"
            }
        );
        on
    })
}

/// `CMAC_SHARPEN_DIRECT` cannot be had in this run (said once): the copy goes on.
fn refuse(why: String) {
    if REFUSED.set(why.clone()).is_ok() {
        tracing::warn!("sharpening: CMAC_SHARPEN_DIRECT refused for the run, DLSS's output is copied as before: {why}");
    }
}

/// Whether an evaluation that writes `extent` (width, height) from the corner writes the whole of
/// a texture of `width` by `height`. Only then may DLSS write our texture in place of the output
/// ([`prepare_dlss_target`]): the pass writes the whole output from the whole of what it reads, and
/// outside a smaller extent our texture holds an earlier frame's picture, where the copy held what
/// the output held.
fn whole(extent: [u32; 2], width: u64, height: u32) -> bool {
    extent[0] != 0 && u64::from(extent[0]) == width && extent[1] == height
}

/// What [`prepare_dlss_target`] hands the DLSS call and [`record_from`] takes back: our texture,
/// with the strength and the filter the pass was found ready for.
pub(crate) struct Direct {
    texture: ID3D12Resource,
    strength: f32,
    filter: Filter,
}

impl Direct {
    /// Our texture, for the evaluation's `Output`.
    pub(crate) fn output(&self) -> *mut c_void {
        self.texture.as_raw()
    }
}

/// Ahead of a DLSS evaluation recorded into `list` that writes `extent` (width, height) of
/// `output`, the host texture of the title's output, in linear HDR (`hdr`) or not: with
/// `CMAC_SHARPEN_DIRECT` and a strength asked, our texture for the evaluation to write in place of
/// the output ([`Direct::output`]), kept by the list; the caller then records [`record_from`]
/// behind the evaluation in place of [`record`]. None (the switch off, no strength, the pass given
/// up or not ready, a smaller extent, no texture): the evaluation writes the output and [`record`]
/// follows, as before. From vodka 94e8ede's `prepare_dlss_target` (v0.9.0 `sharpen.rs`); the
/// switch, the extent and the list's hold are not vodka's.
pub(crate) fn prepare_dlss_target(list: &HostList, output: *mut c_void, hdr: bool, extent: [u32; 2]) -> Option<Direct> {
    HANDED.store(true, Relaxed);
    if !direct() || REFUSED.get().is_some() {
        return None;
    }
    let strength = strength();
    if strength <= 0.0 || GIVEN_UP.get().is_some() {
        return None;
    }
    // SAFETY: the host texture of the title's output, alive while the
    // title's resource is, through this call.
    let output = unsafe { ID3D12Resource::from_raw_borrowed(&output) }?;
    let host = crate::host::host()?;
    let pass = pass(&host.device)?;
    let filter = filter();
    // The pass is ready before DLSS is sent elsewhere: its pipeline is made
    // (or was given up) here, and [`record_from`] finds the same one.
    pass.pipeline(&host.device, filter, hdr)?;
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    if !whole(extent, desc.Width, desc.Height) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                wrote = format_args!("{}x{}", extent[0], extent[1]),
                output = format_args!("{}x{}", desc.Width, desc.Height),
                "sharpening: CMAC_SHARPEN_DIRECT not taken where DLSS writes a part of the output; that dispatch's \
                 output is copied as before (said once)"
            );
        });
        return None;
    }
    let texture = pass.target(&host.device, &desc, hdr)?;
    // The evaluation names it from here, whether or not the pass follows.
    list.keep(&texture);
    Some(Direct { texture, strength, filter })
}

/// A DLSS evaluation was recorded into `list` that wrote `from`'s texture in place of `output`
/// ([`prepare_dlss_target`]): the pass is recorded behind it, reading our texture and writing the
/// output, with no copy. Our texture is taken from the unordered access layout DLSS wrote it in to
/// the shaders' read layout and back around the pass; the output stands in the unordered access
/// layout the title hands it in, as in [`record`]. The shader, its constants and its groups are
/// [`record`]'s. From vodka 94e8ede's `record_from` (v0.9.0 `sharpen.rs`).
pub(crate) fn record_from(list: &HostList, state: &mut crate::draw::State, from: Direct, output: *mut c_void, hdr: bool) {
    LAST_DLSS.store(crate::frame::current().max(1), Relaxed);
    HDR.store(hdr, Relaxed);
    let Direct { texture: src, strength, filter } = from;
    // SAFETY: the host texture of the title's output, alive while the
    // title's resource is, through this call.
    let Some(output) = (unsafe { ID3D12Resource::from_raw_borrowed(&output) }) else { return };
    let Some(host) = crate::host::host() else { return };
    // (Both were there in `prepare_dlss_target`, and neither is ever taken away.)
    let Some(pass) = pass(&host.device) else { return };
    let Some(pipeline) = pass.pipeline(&host.device, filter, hdr) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    let (width, height) = (desc.Width as u32, desc.Height);
    let constants = config(strength, width, height, hdr);
    let amd = AmdParams { width, height, strength, _pad: 0 };
    let (count, values, group) = match filter {
        Filter::Nis => (CONSTANTS, (&raw const constants).cast::<c_void>(), BLOCK),
        Filter::Rcas | Filter::Cas => (AMD_CONSTANTS, (&raw const amd).cast::<c_void>(), AMD_GROUP),
    };
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let [src_there, src_back] = crate::barriers::around(&src, FIRST, LAYOUT_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE);
    // (The zones' names are `record`'s: the card's time by pass tells the two ways apart by their time alone.)
    crate::cardzones::own(
        list,
        match filter {
            Filter::Nis => "layer: NIS sharpening of DLSS's picture",
            Filter::Rcas => "layer: AMD RCAS sharpening of DLSS's picture",
            Filter::Cas => "layer: AMD CAS sharpening of DLSS's picture",
        },
    );
    #[cfg(feature = "diagnostics")]
    list.note_op(|| format!("{} sharpening (ours): DLSS wrote our texture, sharpened from it into the output (no copy)", filter.label()));
    let l = &list.list;
    // SAFETY: an open list; slots of our heap; the output, live, and our
    // texture, which the list keeps; our heap, root signature and pipeline,
    // live as long as the process; constants of the root signature's count.
    unsafe {
        host.device.CreateShaderResourceView(&src, Some(&read), cpu(0));
        crate::shows::wrote(cpu(0), Some(&src), "as the sharpener's view of the picture DLSS wrote into its texture");
        host.device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write), cpu(1));
        crate::shows::wrote(cpu(1), Some(output), "as the sharpener's view of the upscaled picture");
        crate::barriers::record_textures(l, &[src_there]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(pipeline);
        l.SetComputeRoot32BitConstants(0, count, values, 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(width.div_ceil(group), height.div_ceil(group), 1);
        crate::barriers::record_textures(l, &[src_back]);
    }
    list.keep(&src);
    state.after_foreign(list);
    PASSES.fetch_add(1, Relaxed);
}

/// For the settings menu: which sharpener runs, or why none.
pub fn status() -> String {
    if strength() <= 0.0 {
        return cmac_core::i18n::text("status.sharpen_off").to_owned();
    }
    // (The run's filter named in each line: NIS, AMD RCAS or AMD CAS; vodka 69079db, 2026-12-11.)
    let filter = filter().label();
    if let Some(why) = GIVEN_UP.get() {
        return cmac_core::i18n::format("status.sharpen_filter_failed", &[&filter, why]);
    }
    match crate::dlss::upscaler() {
        crate::dlss::DLSS if LAST_DLSS.load(Relaxed) != 0 => {
            let mode = if HDR.load(Relaxed) {
                cmac_core::i18n::text("status.sharpen_mode_hdr")
            } else {
                "SDR"
            };
            cmac_core::i18n::format("status.sharpen_filter_mode", &[&filter, &mode])
        }
        crate::dlss::DLSS => cmac_core::i18n::format("status.sharpen_filter", &[&filter]),
        // (NIS in place of FSR's own, 2026-12-22.)
        crate::dlss::FSR if BEHIND_FSR.load(Relaxed) => cmac_core::i18n::format("status.sharpen_filter", &[&filter]),
        crate::dlss::FSR => cmac_core::i18n::text("status.sharpen_fsr").to_owned(),
        _ => cmac_core::i18n::text("status.sharpen_title_unsupported").to_owned(),
    }
}

/// The report's line (diagnostics builds), once DLSS has evaluated.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if LAST_DLSS.load(Relaxed) == 0 && !BEHIND_FSR.load(Relaxed) {
        return;
    }
    // (The filter named: vodka 69079db, 2026-12-11.)
    tracing::debug!(
        "  sharpening ({} on the upscaled picture) per frame: {:.2} passes; strength {:.2}; since the start {} copies of the \
         output made{}",
        filter().label(),
        PASSES.swap(0, Relaxed) as f64 / frames,
        strength(),
        MADE.load(Relaxed),
        GIVEN_UP.get().map_or(String::new(), |why| format!("; given up: {why}")),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From vodka 69079db's `all_rcas_and_cas_shader_variants_compile_cleanly`, with NIS's two kept beside
    /// them (2026-12-11): every filter's source compiles for both modes.
    #[test]
    fn every_filter_compiles_for_sdr_and_linear_hdr() {
        use windows::core::s;
        for filter in [Filter::Nis, Filter::Rcas, Filter::Cas] {
            for (hdr, bright) in [(false, true), (true, true), (false, false), (true, false)] {
                let code = crate::host::compile(&filter_source(filter, hdr, bright), s!("main"), s!("cs_5_1"))
                    .unwrap_or_else(|e| panic!("{} (HDR {hdr}, {bright}) did not compile: {e}", filter.label()));
                assert!(code.len() > 64, "{} (HDR {hdr}, {bright}): too little code", filter.label());
            }
        }
    }

    /// vodka v0.9.0's two tests of it, `disabling_drops_only_the_cached_scratch_owner` and
    /// `rapid_off_on_keeps_the_validated_scratch_until_the_next_off`.
    #[test]
    fn turning_it_off_lets_go_of_the_kept_texture_alone_and_on_again_keeps_it() {
        use std::sync::Arc;
        let asked = AtomicU32::new(0.2f32.to_bits());
        let recorded = Arc::new(1);
        let weak = Arc::downgrade(&recorded);
        let kept = Mutex::new(Some(recorded.clone()));
        assert!(take_disabled(&asked, &kept).is_none());
        // Off and on again before the present: kept.
        asked.store(0, Relaxed);
        asked.store(0.7f32.to_bits(), Relaxed);
        assert!(take_disabled(&asked, &kept).is_none());
        asked.store(0, Relaxed);
        drop(take_disabled(&asked, &kept));
        assert!(kept.lock().unwrap().is_none());
        assert!(weak.upgrade().is_some(), "a list on its way holds its own");
        drop(recorded);
        assert!(weak.upgrade().is_none());
    }

    /// From vodka v0.9.0's test of the same name; here the pass's root signature has more constants than the
    /// four the plain upscale sets.
    #[test]
    fn the_plain_upscale_shader_compiles_and_reads_four_constants() {
        use windows::core::s;
        let bytecode = crate::host::compile(UPSCALE_SOURCE, s!("main"), s!("cs_5_1"))
            .unwrap_or_else(|e| panic!("plain upscale failed to compile: {e}"));
        assert!(bytecode.len() > 64);
        assert_eq!(PLAIN_CONSTANTS, 4, "the plain upscale passes four u32 constants");
        assert_eq!(UPSCALE_SOURCE.matches("uint g_").count(), PLAIN_CONSTANTS as usize);
        assert!(UPSCALE_SOURCE.contains("[numthreads(8, 8, 1)]") && PLAIN_GROUP == 8);
    }

    /// CMAC's own: what the plain upscale reads and writes must be plain 2D textures that hold the corner asked.
    #[test]
    fn the_plain_upscale_takes_plain_2d_textures_that_hold_the_corner() {
        let texture = |width, height| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        // The owner's sizes: the colour is made for the output's size and rendered into a corner of it.
        assert!(holds_corner(&texture(2560, 1440), [1712, 960]));
        assert!(holds_corner(&texture(2560, 1440), [2560, 1440]));
        assert!(!holds_corner(&texture(1712, 960), [2560, 1440]));
        assert!(!holds_corner(&texture(2560, 959), [1712, 960]));
        assert!(!holds_corner(&D3D12_RESOURCE_DESC { DepthOrArraySize: 6, ..texture(2560, 1440) }, [1712, 960]));
        let multisampled = D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..texture(2560, 1440) };
        assert!(!holds_corner(&multisampled, [1712, 960]));
        assert!(!holds_corner(&D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, ..texture(2560, 1440) }, [1, 1]));
        // Nothing but `prepare_plain` sets the pipeline, and no test calls that: the pass records nothing here.
        assert!(PLAIN.get().is_none());
    }

    /// `CMAC_SHARPENER`'s words, and each filter's pipelines in a place of their own (2026-12-11).
    #[test]
    fn the_sharpener_switch_names_a_filter_else_the_cards_default() {
        assert_eq!(parse_filter(Some("nis")), Some(Filter::Nis));
        assert_eq!(parse_filter(Some(" RCAS ")), Some(Filter::Rcas));
        assert_eq!(parse_filter(Some("Cas")), Some(Filter::Cas));
        for none in [None, Some(""), Some("0"), Some("fsr"), Some("rcas2")] {
            assert_eq!(parse_filter(none), None, "{none:?}");
        }
        let mut places: Vec<usize> =
            [Filter::Nis, Filter::Rcas, Filter::Cas].iter().flat_map(|f| [f.index(false), f.index(true)]).collect();
        places.sort_unstable();
        assert_eq!(places, [0, 1, 2, 3, 4, 5]);
        // The RCAS and CAS sources are told their mode and their filter.
        assert!(filter_source(Filter::Rcas, true, true).starts_with("#define SHARPEN_HDR 1\n#define SHARPEN_CAS 0\n"));
        assert!(filter_source(Filter::Cas, false, true).starts_with("#define SHARPEN_HDR 0\n#define SHARPEN_CAS 1\n"));
        assert!(filter_source(Filter::Nis, false, true).starts_with("#define NIS_SCALER 0\n"));
        // And their curve, which NIS has none of.
        assert!(filter_source(Filter::Rcas, true, true).contains("\n#define SHARPEN_BRIGHT 1\n"));
        assert!(filter_source(Filter::Rcas, true, false).contains("\n#define SHARPEN_BRIGHT 0\n"));
        assert_eq!(filter_source(Filter::Nis, true, true), filter_source(Filter::Nis, true, false));
    }

    /// vodka 34dcd53's `fsr_sharpening_redirects_only_ready_nis_and_never_double_sharpens`, on this file's
    /// filters: the picture is sharpened once, by FSR or by the pass.
    #[test]
    fn fsr_gives_way_only_to_a_chosen_ready_nis_and_never_sharpens_twice() {
        for other in [None, Some(Filter::Rcas), Some(Filter::Cas)] {
            assert_eq!(with_fsr(0.5, other, || panic!("asked")), (0.5, false), "{other:?}");
        }
        assert_eq!(with_fsr(0.0, Some(Filter::Nis), || panic!("asked")), (0.0, false));
        assert_eq!(with_fsr(0.5, Some(Filter::Nis), || false), (0.5, false));
        assert_eq!(with_fsr(0.5, Some(Filter::Nis), || true), (0.0, true));
    }

    // The curve in Rust, line by line as in [`AMD_BODY`] (vodka 34dcd53's tests; `bright` false: the one
    // before).
    fn sanitize(c: [f32; 3]) -> [f32; 3] {
        c.map(|v| if v > 0.0 { v.min(65504.0) } else { 0.0 })
    }

    fn max3(v: [f32; 3]) -> f32 {
        v[0].max(v[1].max(v[2]))
    }

    fn to_work(raw: [f32; 3], bright: bool) -> [f32; 3] {
        let c = sanitize(raw);
        let m = max3(c);
        let (tm, least) = if bright { (((1.0 + m).log2() * (1.0 / 16.0)).sqrt(), 0.0) } else { ((m / (1.0 + m)).sqrt(), 1e-6) };
        if m > least { c.map(|v| v * (tm / m)) } else { [0.0; 3] }
    }

    fn from_work(t: [f32; 3], max_linear: f32, bright: bool) -> [f32; 3] {
        let t = t.map(|v| v.max(0.0));
        let tm = max3(t);
        if tm <= if bright { 1e-7 } else { 1e-6 } {
            return [0.0; 3];
        }
        let m = if bright {
            let u = tm.min(1.0);
            ((u * u * 16.0).exp2() - 1.0).min(max_linear * 1.25 + 0.25).min(65504.0)
        } else {
            let u = tm.min(0.9999);
            (u * u / (1.0 - u * u).max(1e-4)).min(max_linear * 1.25 + 0.25)
        };
        t.map(|v| v * (m / tm))
    }

    #[test]
    fn hdr_work_space_preserves_shadow_and_midtone_response() {
        let shadow = to_work([1e-5; 3], true)[0];
        assert!((9.4e-4..9.6e-4).contains(&shadow));
        assert_eq!(to_work([1.0; 3], true)[0], 0.25);
    }

    #[test]
    fn hdr_roundtrip_preserves_shadows_midtones_and_fp16_highlights() {
        for peak in [0.0, 1e-5, 1e-4, 0.18, 1.0, 10.0, 5000.0, 20000.0, 65000.0, 65504.0] {
            for rgb in [[peak; 3], [peak, peak * 0.5, peak * 0.125]] {
                let work = to_work(rgb, true);
                assert!((0.0..=1.0).contains(&work[0]));
                let restored = from_work(work, max3(rgb), true);
                for (actual, expected) in restored.into_iter().zip(rgb) {
                    assert!(actual.is_finite() && (0.0..=65504.0).contains(&actual));
                    // Near black, adding 1.0 before log2 rounds to the precision of 1.0.
                    let tolerance = f32::EPSILON.max(1e-5 * expected);
                    assert!((actual - expected).abs() <= tolerance, "{rgb:?} -> {restored:?}");
                }
            }
        }
    }

    /// What the curve before made of bright light: all of it about 5,000 (`CMAC_SHARPEN_BRIGHT_LIGHT=0`).
    #[test]
    fn the_curve_before_cut_every_light_over_five_thousand() {
        for peak in [6000.0f32, 20000.0, 65000.0] {
            let cut = from_work(to_work([peak; 3], false), peak, false)[0];
            assert!((4900.0..5001.0).contains(&cut), "{peak} came back as {cut}");
        }
        let kept = from_work(to_work([1000.0; 3], false), 1000.0, false)[0];
        assert!((kept - 1000.0).abs() < 1.0, "{kept}");
    }

    #[test]
    fn hdr_spikes_stay_within_local_and_fp16_bounds() {
        assert_eq!(to_work([f32::NAN, -1.0, f32::NEG_INFINITY], true), [0.0; 3]);
        assert_eq!(from_work([2.0, -1.0, 1.0], 1.0, true), [1.5, 0.0, 0.75]);
        assert_eq!(from_work([1.0; 3], 65504.0, true), [65504.0; 3]);
    }

    /// `CMAC_SHARPEN_DIRECT` (vodka 94e8ede's zero-copy target, 2026-12-22): DLSS is sent to our
    /// texture only where it writes the whole output, since the pass then reads the whole of ours.
    #[test]
    fn dlss_writes_our_texture_only_where_it_writes_the_whole_output() {
        assert!(whole([2560, 1440], 2560, 1440));
        assert!(whole([1, 1], 1, 1));
        for part in [[1712, 960], [2560, 1439], [2559, 1440], [2561, 1440], [0, 0], [0, 1440], [2560, 0]] {
            assert!(!whole(part, 2560, 1440), "{part:?}");
        }
        // No extent is the whole of an empty texture, and a width past 32 bits is no extent's.
        assert!(!whole([0, 0], 0, 0));
        assert!(!whole([2560, 1440], (1 << 32) + 2560, 1440));
    }

    /// Our texture for DLSS to write: the output's size and format, so that the pass reads what the
    /// copy would have held; one mip of our own making, and unordered access for DLSS's write, whatever
    /// the output was made with.
    #[test]
    fn our_texture_for_dlss_has_the_outputs_size_and_format_and_takes_unordered_access() {
        let output = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 65536,
            Width: 2560,
            Height: 1440,
            DepthOrArraySize: 1,
            MipLevels: 3,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        };
        let made = target_desc(&output);
        assert_eq!((made.Width, made.Height, made.Format), (output.Width, output.Height, output.Format));
        assert_eq!((made.Dimension, made.DepthOrArraySize, made.SampleDesc.Count), (output.Dimension, 1, 1));
        assert_eq!((made.MipLevels, made.Alignment), (1, 0));
        assert_eq!(made.Layout, D3D12_TEXTURE_LAYOUT_UNKNOWN);
        assert_eq!(made.Flags, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        // The copy's texture, which only shaders read, keeps no flag: the two are never one texture.
        assert_ne!(made.Flags, D3D12_RESOURCE_FLAG_NONE);
    }
}