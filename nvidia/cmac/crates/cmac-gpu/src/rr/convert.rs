//! Compute pass that converts the title's G-buffer targets into the linear guides
//! expected by DLSS Ray Reconstruction (`NVSDK_NGX_Feature_SuperSamplingDenoising`):
//! - Diffuse albedo (`RGBA16F`, linearized via sRGB SRV when the backing is typeless)
//! - Specular albedo (`RGBA16F`, integrated with `EnvBRDFApprox2` from F0 and N·V)
//! - Normals + packed roughness (`RGBA16F`, `oct24` decoded + normalized, `1 - gloss`)
//! - Optional hit distance (`R16F`, metres, from the title's signed reflection hit distance)
//! - Optional bias mask (`R8`) and cleaned colour (the colour's own format)
//!
//! From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, `crates/larp-gpu/src/rr/convert.rs`),
//! 2026-12-19.
//!
//! 2026-12-22, for the shimmer on wet and reflecting surfaces ("All surfaces with water, and
//! that has a reflection"):
//! - The water's surface in the guides (`water`, `keep_water`, [`Table`], [`Water`], [`TURNS`]):
//!   from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, commits a7faaf5 and f00685b,
//!   `crates/larp-gpu/src/rr/convert.rs`).
//! - The hit distance decoded and filtered (`hit_distance`, `linear_depth`), the sky told by the
//!   depth: from larp-more-better v0.8.1 (commit 82a3657, GPL-3.0-or-later,
//!   `crates/larp-gpu/src/rrdecode.rs`). Before it the title's value went to DLSS as it is: a
//!   distance with a sign that means something else, and 10000 for a ray that met only sky.
//! - The bias mask's guard (`firefly`) and the cleaned colour (`color_out`): from
//!   larp-more-better v0.8.1 (as above, `crates/larp-gpu/src/dlss/mask_combine.rs`), here in
//!   this pass and not one of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::{Map, Normals, Roughness, Specular};
use crate::barriers::{Texture, record_textures, srv_to_uav_around};
use crate::host::HostList;

pub(super) const NOV: f32 = 0.5;
pub(super) const UNWRITTEN: f32 = 0.5;
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const HIT_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R16_FLOAT;
const REACTIVE_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8_UNORM;
const GROUP: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Kinds {
    pub oct24: bool,
    pub rough_channel: u32,
    pub gloss: bool,
    pub specular: u32,
}

impl Kinds {
    pub(super) fn of(map: &Map) -> Kinds {
        Kinds {
            oct24: map.normals_kind == Normals::Oct24,
            rough_channel: if map.roughness == Roughness::Packed { 3 } else { 0 },
            gloss: matches!(map.roughness, Roughness::Gloss(_)),
            specular: match map.specular_kind {
                Specular::Albedo => 0,
                Specular::F0 => 1,
                Specular::F0Squared => 2,
            },
        }
    }

    fn defines(&self) -> String {
        format!(
            "#define OCT24 {}\n#define ROUGH_CHANNEL {}\n#define GLOSS {}\n#define SPECULAR {}\n#define UNWRITTEN {:?}\n",
            u32::from(self.oct24),
            self.rough_channel,
            u32::from(self.gloss),
            self.specular,
            UNWRITTEN
        )
    }
}

// The root signature is made in code ([`root_signature`]), not embedded with
// `[RootSignature(...)]`: Wine's `vkd3d-shader` compiler drops that
// attribute, and `CreateRootSignature` on its blob fails.
const SOURCE: &str = r#"
cbuffer Constants : register(b0) {
    uint width;
    uint height;
    float nov;
    uint camera;
    float3 right;
    float scale_x;
    float3 up;
    float scale_y;
    float3 back;
    uint flags;
    float near_plane;
    float far_plane;
    // 1 the hit distance is decoded, 2 the larger depth is the nearer, 4 the scene's depth is
    // bound, 8 the bias mask has the guard, 16 the cleaned colour is written, 32 the film on wet
    // surfaces is laid over them, 64 whole or not at all.
    uint more;
    uint spare;
};
Texture2D<float4> albedo_in : register(t0);
Texture2D<float4> normals_in : register(t1);
Texture2D<float4> rough_in : register(t2);
Texture2D<float4> specular_in : register(t3);
Texture2D<float> hit_in : register(t4);
Texture2D<float4> color_in : register(t5);
Texture2D<float> reactive_in : register(t6);
Texture2D<float> transparency_in : register(t7);
// The kept water; for keep_water the title's.
Texture2D<float4> water_in : register(t8);
Texture2D<float> water_depth_in : register(t9);
Texture2D<float> depth_in : register(t10);
Texture2D<float4> wet_in : register(t11);
RWTexture2D<float4> albedo_out : register(u0);
RWTexture2D<float4> specular_out : register(u1);
RWTexture2D<float4> normals_out : register(u2);
RWTexture2D<float> hit_out : register(u3);
RWTexture2D<unorm float> reactive_out : register(u4);
// For keep_water alone.
RWTexture2D<float> water_depth_out : register(u5);
RWTexture2D<unorm float4> water_out : register(u6);
RWTexture2D<float4> color_out : register(u7);

float3 oct24(float3 gba) {
    uint3 b = (uint3)round(saturate(gba) * 255.0);
    uint p = b.x | (b.y << 8) | (b.z << 16);
    float2 e = float2((float)(p & 0xfff), (float)((p >> 12) & 0xfff)) / 2047.5 - 1.0;
    float3 n = float3(e, 1.0 - abs(e.x) - abs(e.y));
    float t = saturate(-n.z);
    n.x -= n.x >= 0.0 ? t : -t;
    n.y -= n.y >= 0.0 ? t : -t;
    return n;
}

float3 EnvBRDFApprox2(float3 SpecularColor, float alpha, float NoV) {
    NoV = saturate(abs(NoV));
    float4 X;
    X.x = 1.f;
    X.y = NoV;
    X.z = NoV * NoV;
    X.w = NoV * X.z;
    float4 Y;
    Y.x = 1.f;
    Y.y = alpha;
    Y.z = alpha * alpha;
    Y.w = alpha * Y.z;
    float2x2 M1 = float2x2(0.99044f, -1.28514f, 1.29678f, -0.755907f);
    float3x3 M2 = float3x3(1.f, 2.92338f, 59.4188f, 20.3225f, -27.0302f, 222.592f, 121.563f, 626.13f, 316.627f);
    float2x2 M3 = float2x2(0.0365463f, 3.32707f, 9.0632f, -9.04756f);
    float3x3 M4 = float3x3(1.f, 3.59685f, -1.36772f, 9.04401f, -16.3174f, 9.22949f, 5.56589f, 19.7886f, -20.2123f);
    float bias = dot(mul(M1, X.xy), Y.xy) * rcp(dot(mul(M2, X.xyw), Y.xyw));
    float scale = dot(mul(M3, X.xy), Y.xy) * rcp(dot(mul(M4, X.xzw), Y.xyw));
    bias *= saturate(SpecularColor.g * 50);
    return mad(SpecularColor, max(0, scale), max(0, bias));
}

float3 view_ray(uint2 pixel) {
    float2 ndc = float2(((float)pixel.x + 0.5) / width * 2.0 - 1.0, 1.0 - ((float)pixel.y + 0.5) / height * 2.0);
    return normalize(ndc.x / scale_x * right + ndc.y / scale_y * up - back);
}

float3 unit(float3 v) {
    float length_squared = dot(v, v);
    return length_squared > 1e-12 ? v * rsqrt(length_squared) : float3(0.0, 0.0, 1.0);
}

// The G-buffer's normal texel as a unit vector.
float3 normal_of(float4 texel) {
#if OCT24
    float3 n = oct24(texel.gba);
#else
    float3 n = texel.rgb;
#endif
    return unit(n);
}

// Lays the film of water on a wet surface over its normal and roughness, as the title does before it
// sends the reflections' rays (its f0c91b4d2578f5bf): the film's own normal, and the smoother the
// wetter, a mirror from about half its scale on. Where the film is thin the title picks film or
// surface by chance, another each frame; here it is the mean of the two. Leaves and hair (6), eyes (21,
// 22) and car paint (29) have rules of their own there and are left alone. How much of the film there
// is, 0 to 1.
float wet_film(uint2 pixel, inout float3 n, inout float roughness) {
    float4 film = wet_in[pixel];
    uint material = (uint)round(saturate(albedo_in[pixel].a) * 255.0) & 31u;
    if (!any(film.rgb) || material == 6u || material == 21u || material == 22u || material == 29u) {
        return 0.0;
    }
    float wet = saturate((1.0 - film.a) / 0.503921568);
    float share = saturate(5.0 * wet);
    // With raw reflections the title's program takes the film from there on and the surface below,
    // and never by chance: the ray that was traced is of the one or the other, not of their mean.
    if ((more & 64u) != 0u) {
        share = share >= 1.0 ? 1.0 : 0.0;
    }
    n = unit(lerp(n, unit(oct24(film.rgb)), share));
    roughness *= 1.0 - share * wet * wet;
    return share;
}

// The scene's depth with 0 the farthest, whichever way the title has it.
float reversed_depth(uint2 pixel) {
    float d = depth_in[pixel];
    return (more & 2u) != 0u ? d : 1.0 - d;
}

// A reversed depth in metres in front of the camera; 0 for the sky or what is no depth.
float linear_depth(float rz) {
    if (!(rz > 1e-6) || !isfinite(rz)) {
        return 0.0;
    }
    return (near_plane * far_plane) / (near_plane + rz * (far_plane - near_plane));
}

// How far the reflected ray of `pixel` went, in metres; 0: not known. The title's value is signed
// (the sign tells something else) and +-10000 where the ray met only sky. The mean of the 3x3
// around it, of the same surface alone: the depth within 4% (8 cm at least), the normal within
// 26 degrees. A miss is the farthest distance, and never in a mean with real hits.
float hit_distance(uint2 pixel, float3 normal, float rough) {
    uint2 hit_size;
    hit_in.GetDimensions(hit_size.x, hit_size.y);
    if (!(rough < 0.85) || hit_size.x == 0u || hit_size.y == 0u) {
        return 0.0;
    }
    float max_hit = (isfinite(far_plane) && far_plane > 1.0) ? min(far_plane, 1000.0) : 1000.0;
    int2 hit_max = int2(hit_size) - 1;
    int2 full_max = int2(int(width), int(height)) - 1;
    float2 uv = (float2(pixel) + 0.5) / float2(width, height);
    int2 hc = clamp(int2(floor(uv * float2(hit_size))), int2(0, 0), hit_max);
    bool has_depth = (more & 4u) != 0u;
    float zc = has_depth ? linear_depth(reversed_depth(pixel)) : 0.0;
    float eps = zc > 0.0 ? max(zc * 0.04, 0.08) : 1e9;
    float d_sum = 0.0;
    float w_sum = 0.0;
    bool center_miss = false;
    uint miss_count = 0u;
    [unroll] for (int dy = -1; dy <= 1; ++dy) {
        [unroll] for (int dx = -1; dx <= 1; ++dx) {
            int2 q = hc + int2(dx, dy);
            if (q.x < 0 || q.y < 0 || q.x > hit_max.x || q.y > hit_max.y) {
                continue;
            }
            float raw = hit_in.Load(int3(q, 0));
            float d = abs(raw);
            if (!isfinite(raw) || !(d > 0.001)) {
                continue;
            }
            if (dx != 0 || dy != 0) {
                int2 dq = clamp(int2(((2u * uint2(q) + 1u) * uint2(width, height) - 1u) / (2u * hit_size)), int2(0, 0), full_max);
                if (has_depth && zc > 0.0) {
                    float zq = linear_depth(reversed_depth(uint2(dq)));
                    if (!(zq > 0.0) || abs(zq - zc) > eps) {
                        continue;
                    }
                }
                float4 tq = normals_in.Load(int3(dq, 0));
                if (!any(tq) && !any(albedo_in.Load(int3(dq, 0)).rgb) && !any(specular_in.Load(int3(dq, 0)).rgb)) {
                    continue;
                }
                if (dot(normal, normal_of(tq)) < 0.90) {
                    continue;
                }
            }
            if (d >= 9999.0) {
                if (dx == 0 && dy == 0) {
                    center_miss = true;
                }
                miss_count += 1u;
                continue;
            }
            float w = (dx == 0 && dy == 0) ? 4.0 : ((dx == 0 || dy == 0) ? 2.0 : 1.0);
            d_sum += w * clamp(d, 0.05, max_hit);
            w_sum += w;
        }
    }
    if (center_miss) {
        return max_hit;
    }
    if (w_sum > 0.0) {
        return clamp(d_sum / w_sum, 0.05, max_hit);
    }
    return miss_count > 0u ? max_hit : 0.0;
}

float clean(float v) {
    return (isfinite(v) && v > 0.0) ? min(v, 65000.0) : 0.0;
}

float3 clean_color(float3 c) {
    return float3(clean(c.x), clean(c.y), clean(c.z));
}

float luminance(float3 c) {
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

// How much a bright pixel stands out from its eight neighbours: a lone glint is not to be held
// from frames before, a bright area (a sunlit wall, the sun in a wet road) is not to lose them.
float firefly(uint2 pixel, float luma) {
    if (!(luma > 4.0)) {
        return 0.0;
    }
    uint2 size;
    color_in.GetDimensions(size.x, size.y);
    int2 last = int2(min(size, uint2(width, height))) - 1;
    float sum = 0.0;
    uint count = 0u;
    [unroll] for (int dy = -1; dy <= 1; ++dy) {
        [unroll] for (int dx = -1; dx <= 1; ++dx) {
            int2 q = int2(pixel) + int2(dx, dy);
            if ((dx == 0 && dy == 0) || q.x < 0 || q.y < 0 || q.x > last.x || q.y > last.y) {
                continue;
            }
            sum += luminance(clean_color(color_in.Load(int3(q, 0)).rgb));
            count += 1u;
        }
    }
    if (count == 0u) {
        return 0.0;
    }
    float mean = sum / (float)count;
    if (!(luma > max(mean * 2.5, 2.0))) {
        return 0.0;
    }
    float contrast = saturate((luma / max(mean, 0.25) - 2.5) / 1.5);
    return saturate((luma - 4.0) / 12.0) * 0.85 * contrast;
}

void scene(uint3 id) {
    if ((flags & 2u) != 0u) {
        float4 c = color_in[id.xy];
        float3 safe = clean_color(c.rgb);
        float bias = 0.0;
        if ((flags & 4u) != 0u) {
            bias = saturate(reactive_in[id.xy]);
        } else if ((more & 8u) == 0u) {
            float3 old = all(isfinite(c.rgb)) ? max(c.rgb, 0.0) : float3(0.0, 0.0, 0.0);
            bias = saturate((luminance(old) - 4.0) / 12.0) * 0.85;
        }
        if ((flags & 8u) != 0u) {
            bias = max(bias, saturate(transparency_in[id.xy]));
        }
        if ((more & 8u) != 0u) {
            bias = max(bias, firefly(id.xy, luminance(safe)));
        }
        reactive_out[id.xy] = bias;
        if ((more & 16u) != 0u) {
            color_out[id.xy] = float4(safe, isfinite(c.a) ? saturate(c.a) : 1.0);
        }
    }
    float4 normal_texel = normals_in[id.xy];
    float3 albedo = albedo_in[id.xy].rgb;
    float3 specular = specular_in[id.xy].rgb;
    // The sky, also where the G-buffer still holds an earlier frame's texel there.
    bool sky = (more & 4u) != 0u && !(reversed_depth(id.xy) > 0.0);
    bool unwritten = sky || (!any(normal_texel.rgb) && !any(albedo) && !any(specular));
    float3 surface = normal_of(normal_texel);
    float3 n = surface;
    float roughness = saturate(rough_in[id.xy][ROUGH_CHANNEL]);
#if GLOSS
    roughness = 1.0 - roughness;
#endif
    float film = 0.0;
    if ((more & 32u) != 0u && !unwritten) {
        film = wet_film(id.xy, n, roughness);
    }
    if ((flags & 1u) != 0u) {
        float hit;
        if ((more & 1u) == 0u) {
            uint2 hit_size;
            hit_in.GetDimensions(hit_size.x, hit_size.y);
            hit = hit_in[min(id.xy * hit_size / uint2(width, height), hit_size - 1)];
        } else if (sky) {
            hit = 65504.0;
        } else if (unwritten) {
            hit = 0.0;
        } else {
            // (Neighbours are told by the surface's own normals.)
            hit = hit_distance(id.xy, surface, roughness);
        }
        hit_out[id.xy] = hit;
    }
    if (unwritten) {
        albedo_out[id.xy] = float4(UNWRITTEN, UNWRITTEN, UNWRITTEN, 1.0);
        specular_out[id.xy] = float4(0.0, 0.0, 0.0, 1.0);
        normals_out[id.xy] = float4(0.0, 0.0, 0.0, 0.0);
        return;
    }
#if SPECULAR == 2
    // Match the title's material mask F0 decode: x^2 * (2 - x^2).
    float3 x2 = specular * specular;
    specular = x2 * (2.0 - x2);
#endif
#if SPECULAR != 0
    // Water's reflection straight on, as the title has a film's.
    specular = max(specular, 0.04 * film);
#endif
    float n_dot_v = nov;
    if (camera != 0) {
        n_dot_v = dot(n, -view_ray(id.xy));
    }
#if SPECULAR != 0
    specular = EnvBRDFApprox2(specular, roughness * roughness, n_dot_v);
#endif
    albedo_out[id.xy] = float4(albedo, 1.0);
    specular_out[id.xy] = float4(specular, 1.0);
    normals_out[id.xy] = float4(n, roughness);
}

// Where water is in front of what the G-buffer holds, its own surface goes to the guides: Ray
// Reconstruction then takes what it reflects for a reflection and cleans it. Water has no colour
// of its own here: all of its light is reflected or comes from below. The larger depth is the
// nearer. Flags from bit 6 on are the turn this frame's water was kept in: another turn's is left.
void water(uint2 pixel) {
    float4 texel = water_in[pixel];
    uint bits = (uint)round(saturate(texel.a) * 255.0);
    uint gloss = bits & 63u;
    float depth = water_depth_in[pixel];
    float behind = depth_in[pixel];
    bool there = bits >> 6 == flags >> 6 && any(texel.rgb) && gloss != 0u && depth > 0.0 && depth <= 1.0;
    if (!there || !(behind >= 0.0 && depth >= behind * 0.999)) {
        return;
    }
    float3 n = normalize(oct24(texel.rgb));
    float roughness = (float)gloss / 63.0;
    float n_dot_v = camera != 0 ? saturate(dot(n, -view_ray(pixel))) : nov;
    albedo_out[pixel] = float4(0.0, 0.0, 0.0, 1.0);
    specular_out[pixel] = float4(EnvBRDFApprox2(float3(0.02, 0.02, 0.02), roughness * roughness, n_dot_v), 1.0);
    normals_out[pixel] = float4(n, roughness);
    if ((flags & 1u) != 0u) {
        // That of the ground's reflections, not of these.
        hit_out[pixel] = 0.0;
    }
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= width || id.y >= height) {
        return;
    }
    scene(id);
    if ((flags & 16u) != 0u) {
        water(id.xy);
    }
}

[numthreads(8, 8, 1)]
void keep_water(uint3 id : SV_DispatchThreadID) {
    if (id.x < width && id.y < height) {
        float4 texel = water_in[id.xy];
        uint gloss = (uint)round(saturate(texel.a) * 255.0) & 63u;
        water_out[id.xy] = float4(texel.rgb, (float)((flags & 192u) | gloss) / 255.0);
        water_depth_out[id.xy] = water_depth_in[id.xy];
    }
}
"#;

/// The 32-bit root constants at `b0`.
const CONSTANTS: u32 = 20;
/// The table's shader resource views, `t0..t11`, from its start. `t6` and `t7`
/// are the title's reactive mask and its transparency mask, joined into
/// the bias mask where the title gives them (vodka 2d46a58 and 72a165b,
/// skuza-oss/vodka, GPL-3.0-or-later; 2026-12-22): car glass and other
/// see-through surfaces trust the new frame over history. From `t8` the kept
/// water's surface and depth ([`super::water`]), the scene's depth and the film on wet surfaces
/// ([`super::wet`]).
const SRVS: u32 = 12;
/// The table's unordered access views, `u0..u7`, after the SRVs: the [`GUIDES`],
/// the kept water's depth and surface, and the cleaned colour.
const UAVS: u32 = 8;
/// The cleaned colour's place among them.
const COLOR_OUT: u32 = 7;

/// The root table's ranges, as [`Table`] fills a slot.
fn ranges() -> [D3D12_DESCRIPTOR_RANGE; 2] {
    let range = |kind, count, at| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: at,
    };
    [
        range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SRVS, 0),
        range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, UAVS, SRVS),
    ]
}

/// Root parameter 0: the constants; 1: the table over `ranges`.
fn params(ranges: &[D3D12_DESCRIPTOR_RANGE; 2]) -> [D3D12_ROOT_PARAMETER; 2] {
    [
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
    ]
}

fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    let ranges = ranges();
    crate::host::root_signature_from_params(device, &params(&ranges))
}

pub(super) struct Made {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// The shader's `keep_water`, or why there is none: the guides do without the water then.
    keep: Result<ID3D12PipelineState, String>,
}

unsafe impl Send for Made {}
unsafe impl Sync for Made {}

impl Made {
    fn new(device: &ID3D12Device, kinds: Kinds) -> Result<Made, String> {
        let source = format!("{}{SOURCE}", kinds.defines());
        let root = root_signature(device).map_err(|e| format!("root signature: {e}"))?;
        let pipeline = |entry| -> Result<ID3D12PipelineState, String> {
            let code = crate::host::compile(&source, entry, windows::core::s!("cs_5_1")).map_err(|e| format!("HLSL compile: {e}"))?;
            // SAFETY: valid compiled DXBC blob; the root signature is live.
            unsafe {
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
            }
            .map_err(|e| format!("CreateComputePipelineState: {e}"))
        };
        let (pso, keep) = (pipeline(windows::core::s!("main"))?, pipeline(windows::core::s!("keep_water")));
        Ok(Made { root, pso, keep })
    }
}

/// Something made once on a thread of its own, for callers that must not
/// wait for it. The conversion pass is first asked for on one of the title's
/// threads, and the driver can take longer to make its pipeline than the
/// title's watchdog (30 s) allows.
struct Behind<T> {
    asked: AtomicBool,
    made: OnceLock<Result<T, String>>,
}

impl<T: Send + Sync + 'static> Behind<T> {
    const fn new() -> Behind<T> {
        Behind { asked: AtomicBool::new(false), made: OnceLock::new() }
    }

    /// What `make` made, or why it failed (a panic is a failure too); `None`
    /// until it is done. The first call starts it, and no call waits for it.
    fn get(&'static self, make: impl FnOnce() -> Result<T, String> + Send + 'static) -> Option<&'static Result<T, String>> {
        if let Some(made) = self.made.get() {
            return Some(made);
        }
        if !self.asked.swap(true, Ordering::Relaxed) {
            // The stack of the pipeline workers (vodka 6e0cddb,
            // skuza-oss/vodka, GPL-3.0-or-later, has its `worker_builder`
            // here; 2026-12-22): a driver's pipeline making can need more
            // than a thread's default.
            let mut thread = std::thread::Builder::new().name("cmac-rr-convert".into());
            if let Some(stack) = crate::pipeline::worker_stack_size() {
                thread = thread.stack_size(stack);
            }
            if let Err(e) = thread.spawn(move || {
                let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(make));
                _ = self.made.set(made.unwrap_or_else(|_| Err("panicked while being made".to_owned())));
            }) {
                _ = self.made.set(Err(format!("no thread to make it on: {e}")));
            }
        }
        None
    }
}

static MADE: Behind<(Kinds, Made)> = Behind::new();

/// What [`made`] says while the pass is on its way.
const STILL_BEING_MADE: &str = "G-buffer conversion pass still being made";

/// The pass for `kinds`, started now if it was not yet ([`super::prepare`]
/// alone asks for that, before the world shows).
fn begin(device: &ID3D12Device, kinds: Kinds) -> Option<&'static Result<(Kinds, Made), String>> {
    let device = device.clone();
    MADE.get(move || {
        let began = std::time::Instant::now();
        let res = Made::new(&device, kinds).map(|m| (kinds, m));
        let ms = began.elapsed().as_millis() as u64;
        match &res {
            Ok((_, m)) => {
                tracing::info!(?kinds, ms, "Ray Reconstruction: G-buffer conversion pass ready");
                if let Err(why) = &m.keep {
                    tracing::warn!("Ray Reconstruction: the water's pass failed, the guides do without the water: {why}");
                }
            }
            Err(why) => tracing::warn!("Ray Reconstruction: conversion pass failed: {why}"),
        }
        res
    })
}

/// The pass for `kinds`. An error where it is not made, so DLSS SR upscales
/// ([`super::gather`]): no frame makes it. Before 2026-12-22 the first frame
/// of the world asked for it, which went to DLSS SR meanwhile.
fn made(kinds: Kinds) -> Result<&'static Made, String> {
    match MADE.made.get() {
        None if MADE.asked.load(Ordering::Relaxed) => Err(STILL_BEING_MADE.to_owned()),
        None => Err("G-buffer conversion pass was not made before the world".to_owned()),
        Some(Ok((k, m))) if *k == kinds => Ok(m),
        Some(Ok((k, _))) => Err(format!("compiled for {k:?}, asked for {kinds:?}")),
        Some(Err(why)) => Err(why.clone()),
    }
}

/// Starts the pass for the G-buffer the run is set to, on a thread of its
/// own; whether it is done, made or failed (a G-buffer not converted needs
/// none). Asked for before the world shows, again and again until then.
pub(super) fn prepare(device: &ID3D12Device) -> bool {
    match super::map() {
        Some(Ok(map)) if map.converts() => begin(device, Kinds::of(map)).is_some(),
        _ => true,
    }
}

/// As [`made`], for the G-buffer the run is set to.
pub(super) fn made_for_map() -> Result<&'static Made, String> {
    match super::map() {
        Some(Ok(map)) if map.converts() => made(Kinds::of(map)),
        _ => Err("the G-buffer is not converted".to_owned()),
    }
}

pub(super) struct Input<'a> {
    pub texture: &'a ID3D12Resource,
    pub view_format: u32,
}

/// The turns of kept water the shader tells apart: the two bits of alpha the roughness leaves.
pub(super) const TURNS: u32 = 4;

/// The kept water ([`super::water`]), as the pass reads it.
pub(super) struct Water {
    pub surface: ID3D12Resource,
    pub depth: ID3D12Resource,
    /// The turn they were kept in, below [`TURNS`].
    pub turn: u32,
}

/// The scene's depth as the title gives it to its upscaler.
pub(super) struct Depth {
    pub texture: ID3D12Resource,
    /// The format to read it with ([`super::water::depth_view`]).
    pub view: DXGI_FORMAT,
    /// Whether the larger is the nearer.
    pub inverted: bool,
    /// The camera's two planes in metres, in either order.
    pub planes: [f32; 2],
}

/// What a conversion has besides the G-buffer, each only where the frame has it.
#[derive(Default)]
pub(super) struct Asked<'a> {
    /// The title's hit distance, in the first channel, over the whole texture.
    pub hit: Option<&'a ID3D12Resource>,
    /// Whether it goes to DLSS decoded; else as it is (the F1 row "Reflection test").
    pub hit_as_it_is: bool,
    pub color: Option<&'a ID3D12Resource>,
    /// The bias mask without its guard, as before 2026-12-22 (the same row).
    pub no_guard: bool,
    pub view: Option<super::View>,
    pub masks: super::Masks,
    /// Read only with a `depth` whose larger value is the nearer.
    pub water: Option<Water>,
    pub depth: Option<Depth>,
    /// The film on wet surfaces ([`super::wet`]), of the render size.
    pub wet: Option<ID3D12Resource>,
    /// Whether a wet pixel is the film's or the surface's and never their mean: for raw reflections
    /// (`crate::rrraw`), whose material program picks one of them by the wetness alone.
    pub wet_whole: bool,
}

pub(super) fn view_format(input: &Input<'_>) -> DXGI_FORMAT {
    // SAFETY: live D3D12 resource.
    let own = unsafe { input.texture.GetDesc() }.Format;
    if super::typeless(own.0 as u32) { DXGI_FORMAT(input.view_format as i32) } else { own }
}

/// A ring slot holds the entire descriptor table.
const VIEWS: u32 = SRVS + UAVS;
/// The slots of views the ring starts with: a slot is taken each
/// conversion and free again once the list that named it has run, so a
/// slot per frame the card may still be on, with room to spare.
const RING_SLOTS: usize = 6;
/// The most slots a ring grows to; past it a conversion's views take a
/// heap of their own, as each frame's did before the ring.
const RING_MOST: usize = 48;

/// A shader-visible heap of views kept for the run, in slots of [`VIEWS`]:
/// a slot's token is held by the list that names its views
/// ([`HostList::hold`]) until the list has run and is reset, so a slot whose
/// token the ring alone holds is read by nothing on the card and may be
/// written again.
struct Ring<H> {
    heap: H,
    tokens: Vec<Arc<()>>,
    next: usize,
}

impl<H> Ring<H> {
    fn new(heap: H, slots: usize) -> Ring<H> {
        Ring { heap, tokens: (0..slots).map(|_| Arc::new(())).collect(), next: 0 }
    }

    /// The next slot no list holds, in turn from the one after the last
    /// taken, with its token.
    fn take(&mut self) -> Option<(usize, Arc<()>)> {
        let len = self.tokens.len();
        let slot = (0..len).map(|i| (self.next + i) % len).find(|&s| Arc::strong_count(&self.tokens[s]) == 1)?;
        // The list's release of the token (after its run) before our
        // writes to the slot's views.
        std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
        self.next = (slot + 1) % len;
        Some((slot, self.tokens[slot].clone()))
    }
}

/// The descriptors of a ring of `slots` slots.
fn ring_descriptors(slots: usize) -> u32 {
    VIEWS * slots as u32
}

/// Where slot `slot`'s views start in the heap, for descriptors `step`
/// bytes apart.
fn slot_offset(slot: usize, step: usize) -> usize {
    slot * VIEWS as usize * step
}

/// A slot of `ring`: its heap, its index and its token. With every slot
/// held the ring grows to twice its slots in a new heap made by `make`
/// (the lists holding the old heap's slots keep that heap alive); `None`
/// past [`RING_MOST`].
fn ring_slot<H: Clone, E>(
    ring: &mut Option<Ring<H>>,
    make: impl FnOnce(usize) -> Result<H, E>,
) -> Result<Option<(H, usize, Arc<()>)>, E> {
    if let Some(r) = ring.as_mut()
        && let Some((slot, token)) = r.take()
    {
        return Ok(Some((r.heap.clone(), slot, token)));
    }
    let slots = ring.as_ref().map_or(RING_SLOTS, |r| r.tokens.len() * 2);
    if slots > RING_MOST {
        return Ok(None);
    }
    let r = ring.insert(Ring::new(make(slots)?, slots));
    Ok(r.take().map(|(slot, token)| (r.heap.clone(), slot, token)))
}

struct HeldRing(Option<Ring<ID3D12DescriptorHeap>>);
// SAFETY: a D3D12 descriptor heap is free-threaded; reached under `RING`'s lock.
unsafe impl Send for HeldRing {}
static RING: Mutex<HeldRing> = Mutex::new(HeldRing(None));

fn view_heap(device: &ID3D12Device, descriptors: u32) -> windows::core::Result<ID3D12DescriptorHeap> {
    // SAFETY: plain creation of a shader-visible heap.
    unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: descriptors,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            ..Default::default()
        })
    }
}

/// The heap and slot this conversion writes its views to: a slot of the
/// ring, held by `list` until it has run.
fn views_slot(list: &HostList, device: &ID3D12Device) -> windows::core::Result<(ID3D12DescriptorHeap, usize)> {
    let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    let mut grown = None;
    let taken = ring_slot(&mut ring.0, |slots| {
        grown = Some(slots);
        view_heap(device, ring_descriptors(slots))
    })?;
    if let Some(slots) = grown {
        tracing::info!(slots, "Ray Reconstruction: a ring of {} guide views made", ring_descriptors(slots));
    }
    if let Some((heap, slot, token)) = taken {
        list.hold(Box::new(token));
        return Ok((heap, slot));
    }
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!("Ray Reconstruction: all {RING_MOST} guide view slots are held by lists; a heap of their own (said once)");
    }
    Ok((view_heap(device, VIEWS)?, 0))
}

/// The conversion's outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guide {
    Albedo,
    Specular,
    Normals,
    Hit,
    Reactive,
    /// Of the title's colour's format.
    Color(DXGI_FORMAT),
}

impl Guide {
    fn format(self) -> DXGI_FORMAT {
        match self {
            Guide::Albedo | Guide::Specular | Guide::Normals => FORMAT,
            Guide::Hit => HIT_FORMAT,
            Guide::Reactive => REACTIVE_FORMAT,
            Guide::Color(format) => format,
        }
    }
}

/// The targets made for one render size: the three guides always, the hit
/// distance, the reactive mask and the cleaned colour from the first frame
/// that has their input, then kept while the size holds (an input that comes
/// and goes makes nothing again).
struct Targets<T> {
    size: [u32; 2],
    guides: [T; 3],
    hit: Option<T>,
    reactive: Option<T>,
    /// With its format: the title's colour's.
    color: Option<(DXGI_FORMAT, T)>,
}

/// A conversion's outputs: the hit distance, the reactive mask and the
/// cleaned colour only where their input is.
pub(super) struct Outputs<T = ID3D12Resource> {
    pub albedo: T,
    pub specular: T,
    pub normals: T,
    pub hit: Option<T>,
    pub reactive: Option<T>,
    pub color: Option<T>,
}

/// The optional outputs a frame has the input of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Want {
    hit: bool,
    reactive: bool,
    color: Option<DXGI_FORMAT>,
}

impl Want {
    /// What a frame that `asked` this has the input of. The cleaned colour goes with the guard:
    /// without it (the reflection test's "old highlights" and "all old") DLSS gets the title's own
    /// colour, as before 2026-12-22.
    fn of(asked: &Asked<'_>) -> Want {
        // SAFETY: a live resource.
        let color = asked.color.filter(|_| !asked.no_guard).and_then(|c| cleaned_format(unsafe { c.GetDesc() }.Format));
        Want { hit: asked.hit.is_some(), reactive: asked.color.is_some(), color }
    }
}

/// The format of the cleaned copy of a colour of `format`, where one can be
/// written: the same, typed. None: DLSS gets the title's own.
fn cleaned_format(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        DXGI_FORMAT_R11G11B10_FLOAT => Some(format),
        DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32B32A32_TYPELESS => Some(DXGI_FORMAT_R32G32B32A32_FLOAT),
        _ => None,
    }
}

/// This frame's targets from `held`, made with `make` where the size
/// changed or an output `want`ed (hit distance, reactive mask) has none.
fn fill<T: Clone, E>(
    held: &mut Option<Targets<T>>,
    size: [u32; 2],
    want: Want,
    mut make: impl FnMut(Guide) -> Result<T, E>,
) -> Result<Outputs<T>, E> {
    // The old size's go first: the card need not hold both sizes at once.
    let t = match held.take().filter(|t| t.size == size) {
        Some(t) => held.insert(t),
        None => {
            let guides = [make(Guide::Albedo)?, make(Guide::Specular)?, make(Guide::Normals)?];
            held.insert(Targets { size, guides, hit: None, reactive: None, color: None })
        }
    };
    if want.hit && t.hit.is_none() {
        t.hit = Some(make(Guide::Hit)?);
    }
    if want.reactive && t.reactive.is_none() {
        t.reactive = Some(make(Guide::Reactive)?);
    }
    if let Some(format) = want.color
        && t.color.as_ref().is_none_or(|(held, _)| *held != format)
    {
        t.color = None;
        t.color = Some((format, make(Guide::Color(format))?));
    }
    let [albedo, specular, normals] = t.guides.clone();
    Ok(Outputs {
        albedo,
        specular,
        normals,
        hit: t.hit.clone().filter(|_| want.hit),
        reactive: t.reactive.clone().filter(|_| want.reactive),
        color: t.color.as_ref().filter(|_| want.color.is_some()).map(|(_, texture)| texture.clone()),
    })
}

struct HeldTargets(Option<Targets<ID3D12Resource>>);
// SAFETY: D3D12 resources are free-threaded; reached under `TARGETS`' lock.
unsafe impl Send for HeldTargets {}
static TARGETS: Mutex<HeldTargets> = Mutex::new(HeldTargets(None));

pub(super) fn release_targets() {
    let targets = TARGETS.lock().unwrap_or_else(|e| e.into_inner()).0.take();
    drop(targets);
    // Lists that still name the ring's heap keep it.
    let ring = RING.lock().unwrap_or_else(|e| e.into_inner()).0.take();
    drop(ring);
}

const DEFAULT_HEAP: D3D12_HEAP_PROPERTIES = D3D12_HEAP_PROPERTIES {
    Type: D3D12_HEAP_TYPE_DEFAULT,
    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
    MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
    CreationNodeMask: 0,
    VisibleNodeMask: 0,
};

/// A texture of the guides' or for them, counted in the memory account until it is destroyed.
/// Made in the layout it rests in: the barriers that move it are the enhanced ones, and D3D12
/// takes a texture made in one of the older states from none but the common one (2026-12-22, seen
/// by the Beer RR port in the debug layer's messages; it was made in ALL_SHADER_RESOURCE).
pub(super) fn create_texture(device: &ID3D12Device, size: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<ID3D12Resource> {
    use windows::core::Interface;
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: a plain creation into our own out value.
    unsafe {
        device.cast::<ID3D12Device10>()?.CreateCommittedResource3(
            &DEFAULT_HEAP,
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC1 {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(size[0]),
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            },
            D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
            None,
            None::<&ID3D12ProtectedResourceSession>,
            None,
            &mut texture,
        )?;
    }
    let texture = texture.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    // (Counted with the upscaler's other own textures, the sharpening copy's.)
    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &DEFAULT_HEAP, &texture);
    Ok(texture)
}

fn targets(device: &ID3D12Device, size: [u32; 2], want: Want) -> Result<Outputs, String> {
    let mut held = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    fill(&mut held.0, size, want, |guide| {
        let made = create_texture(device, size, guide.format());
        if made.is_ok() {
            tracing::info!(?size, ?guide, "Ray Reconstruction: guide texture made");
        }
        made
    })
    .map_err(|e| format!("failed creating {}x{} RR guide textures: {e}", size[0], size[1]))
}

/// The hit distance target of the size the last conversion was made for,
/// where Beer RR's own pass writes it and no title texture is copied
/// (`super::gather_raw`; 2026-12-22): the same texture a copied hit distance
/// has, made on the first such frame and kept with the others.
pub(super) fn hit_target(size: [u32; 2]) -> Result<ID3D12Resource, String> {
    let Some(host) = crate::host::host() else {
        return Err("host device unavailable".to_owned());
    };
    // (Merged 2026-12-22: the hit distance alone is asked; what the frame's conversion made stays held.)
    let want = Want { hit: true, ..Default::default() };
    targets(&host.device, size, want)?.hit.ok_or_else(|| "the hit distance target was not made".to_owned())
}

/// A slot of views to fill, in the order of the root table (vodka v0.9.0).
pub(super) struct Table {
    device: ID3D12Device,
    heap: ID3D12DescriptorHeap,
    start: usize,
    step: usize,
    gpu: D3D12_GPU_DESCRIPTOR_HANDLE,
}

impl Table {
    pub(super) fn new(list: &HostList, device: &ID3D12Device) -> windows::core::Result<Table> {
        let (heap, slot) = views_slot(list, device)?;
        Ok(Table::at_slot(device, heap, slot))
    }

    /// Slot `slot` of `heap`, which nothing on the card reads.
    fn at_slot(device: &ID3D12Device, heap: ID3D12DescriptorHeap, slot: usize) -> Table {
        // SAFETY: plain reads of a live heap's places.
        let (step, cpu, gpu) = unsafe {
            (
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize,
                heap.GetCPUDescriptorHandleForHeapStart().ptr,
                heap.GetGPUDescriptorHandleForHeapStart().ptr,
            )
        };
        let offset = slot_offset(slot, step);
        Table { device: device.clone(), heap, start: cpu + offset, step, gpu: D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu + offset as u64 } }
    }

    fn at(&self, view: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        debug_assert!(view < VIEWS);
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.start + view as usize * self.step }
    }

    /// `t<register>`, a null view for no texture.
    fn srv(&self, register: u32, texture: Option<&ID3D12Resource>, format: DXGI_FORMAT) {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        // SAFETY: a view of a live resource into a slot no list on the card names ([`Ring`]).
        unsafe { self.device.CreateShaderResourceView(texture, Some(&desc), self.at(register)) };
    }

    /// `u<register>`, a null view for no texture (the shader's writes to it go nowhere).
    fn uav(&self, register: u32, texture: Option<&ID3D12Resource>, format: DXGI_FORMAT) {
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
        };
        // SAFETY: as in `srv`.
        unsafe { self.device.CreateUnorderedAccessView(texture, None, Some(&desc), self.at(SRVS + register)) };
    }
}

/// Fills the conversion's views, a null one for each input and output this frame has not.
fn make_views(table: &Table, inputs: &[Input<'_>; 4], asked: &Asked<'_>, outputs: &Outputs) {
    // SAFETY: live resources.
    let own = |t: Option<&ID3D12Resource>, or| t.map_or(or, |t| unsafe { t.GetDesc() }.Format);
    for (i, input) in (0..).zip(inputs) {
        table.srv(i, Some(input.texture), view_format(input));
    }
    table.srv(4, asked.hit, own(asked.hit, DXGI_FORMAT_R32_FLOAT));
    let color = own(asked.color, FORMAT);
    table.srv(5, asked.color, cleaned_format(color).unwrap_or(color));
    // The title's two masks, a null view for one it gave none of: read
    // only under its flag ([`Has::flags`]).
    for (i, mask) in (6..).zip(&asked.masks) {
        let (resource, format) = mask.as_ref().map_or((None, REACTIVE_FORMAT), |(r, f)| (Some(r), *f));
        table.srv(i, resource, format);
    }
    table.srv(8, asked.water.as_ref().map(|w| &w.surface), super::water::SURFACE);
    table.srv(9, asked.water.as_ref().map(|w| &w.depth), super::water::DEPTH);
    table.srv(10, asked.depth.as_ref().map(|d| &d.texture), asked.depth.as_ref().map_or(super::water::DEPTH, |d| d.view));
    table.srv(11, asked.wet.as_ref(), super::water::SURFACE);
    for (i, (output, guide)) in (0..).zip(outputs.guides().into_iter().zip(GUIDES)) {
        table.uav(i, output, guide.format());
    }
    table.uav(5, None, super::water::DEPTH);
    table.uav(6, None, super::water::SURFACE);
    table.uav(COLOR_OUT, outputs.color.as_ref(), own(outputs.color.as_ref(), FORMAT));
}

/// The outputs in the order of the shader's `u0..u4`.
const GUIDES: [Guide; 5] = [Guide::Albedo, Guide::Specular, Guide::Normals, Guide::Hit, Guide::Reactive];

impl Outputs {
    /// As [`GUIDES`], those this frame has.
    fn guides(&self) -> [Option<&ID3D12Resource>; 5] {
        [Some(&self.albedo), Some(&self.specular), Some(&self.normals), self.hit.as_ref(), self.reactive.as_ref()]
    }
}

/// What a conversion has besides the G-buffer, for its constants.
/// (Seen from `super` since the merge of 2026-12-22, with [`constants`]: a test there compares the
/// camera's words with Beer RR's raw layers'.)
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Has {
    hit: bool,
    reactive: bool,
    masks: [bool; 2],
    /// The turn the water was kept in.
    water: Option<u32>,
    decoded: bool,
    /// The scene's depth: whether the larger is the nearer, and the two planes.
    depth: Option<(bool, [f32; 2])>,
    guard: bool,
    cleaned: bool,
    /// The film on wet surfaces, and whether whole or not at all.
    wet: bool,
    wet_whole: bool,
}

impl Has {
    fn of(asked: &Asked<'_>, outputs: &Outputs) -> Has {
        Has {
            hit: asked.hit.is_some(),
            reactive: asked.color.is_some(),
            masks: asked.masks.each_ref().map(Option::is_some),
            water: asked.water.as_ref().filter(|_| asked.depth.as_ref().is_some_and(|d| d.inverted)).map(|w| w.turn),
            decoded: !asked.hit_as_it_is,
            depth: asked.depth.as_ref().map(|d| (d.inverted, d.planes)),
            guard: !asked.no_guard,
            cleaned: outputs.color.is_some(),
            wet: asked.wet.is_some(),
            wet_whole: asked.wet_whole,
        }
    }

    /// The shader's `flags`: 1 the hit distance is written, 2 the bias
    /// mask is written, and with it 4 the title's reactive mask joined,
    /// 8 its transparency mask (vodka 2d46a58 and 72a165b), 16 the kept
    /// water, whose turn is in bits 6 and 7.
    fn flags(self) -> u32 {
        let Has { hit, reactive, masks, water, .. } = self;
        // Bit 5 is free.
        [hit, reactive, reactive && masks[0], reactive && masks[1], water.is_some(), false]
            .into_iter()
            .rev()
            .fold(water.unwrap_or(0), |flags, bit| flags << 1 | u32::from(bit))
    }

    /// The shader's `more`.
    fn more(self) -> u32 {
        let bits = [
            self.hit && self.decoded,
            self.depth.is_some_and(|(inverted, _)| inverted),
            self.depth.is_some(),
            self.reactive && self.guard,
            self.reactive && self.cleaned,
            self.wet,
            self.wet && self.wet_whole,
        ];
        bits.into_iter().rev().fold(0, |more, bit| more << 1 | u32::from(bit))
    }

    /// The camera's near and far plane as the shader takes them: a far
    /// plane without end as one far past any distance it keeps.
    fn planes(self) -> [f32; 2] {
        const ENDLESS: f32 = 1e9;
        let Some((_, [a, b])) = self.depth else { return [0.0; 2] };
        if a.is_nan() || b.is_nan() {
            return [0.0; 2];
        }
        [a.min(b).clamp(0.0, ENDLESS), a.max(b).clamp(0.0, ENDLESS)]
    }
}

pub(super) fn constants(render: [u32; 2], view: Option<super::View>, has: Has) -> [u32; CONSTANTS as usize] {
    let camera = view.filter(|v| v.scale[0] > 0.0 && v.scale[1] > 0.0);
    let [near, far] = has.planes().map(f32::to_bits);
    let camera_is = u32::from(camera.is_some());
    let mut words = [render[0], render[1], NOV.to_bits(), camera_is, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, has.flags(), near, far, has.more(), 0];
    if let Some(v) = camera {
        for (row, axis) in v.view_to_world.iter().take(3).enumerate() {
            words[4 + row * 4..7 + row * 4].copy_from_slice(&[axis[0], axis[1], axis[2]].map(f32::to_bits));
        }
        (words[7], words[11]) = (v.scale[0].to_bits(), v.scale[1].to_bits());
    }
    words
}

/// Records `pso` over `size` pixels with `table`, the textures of ours it `writes` made writable
/// for it and readable again after.
fn run(
    list: &HostList,
    (root, pso): (&ID3D12RootSignature, &ID3D12PipelineState),
    table: &Table,
    words: &[u32; CONSTANTS as usize],
    writes: &[&ID3D12Resource],
) {
    for texture in writes {
        list.keep(*texture);
    }
    list.keep(&table.heap);
    let (to_uav, to_srv): (Vec<Texture>, Vec<Texture>) =
        writes.iter().map(|t| srv_to_uav_around(t)).map(|[to_uav, to_srv]| (to_uav, to_srv)).unzip();
    // (The title's barriers are in the list already: `crate::list` records
    // each as it comes, where vodka has some to flush here.)
    record_textures(&list.list, &to_uav);
    dispatch(&list.list, (root, pso), table, words);
    record_textures(&list.list, &to_srv);
}

/// The dispatch itself, with every texture where the shader has it.
fn dispatch(
    list: &ID3D12GraphicsCommandList,
    (root, pso): (&ID3D12RootSignature, &ID3D12PipelineState),
    table: &Table,
    words: &[u32; CONSTANTS as usize],
) {
    // SAFETY: open command list, the ring's shader-visible heap & compiled root signature/PSO.
    unsafe {
        list.SetDescriptorHeaps(&[Some(table.heap.clone())]);
        list.SetComputeRootSignature(root);
        list.SetPipelineState(pso);
        list.SetComputeRoot32BitConstants(0, CONSTANTS, words.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, table.gpu);
        list.Dispatch(words[0].div_ceil(GROUP), words[1].div_ceil(GROUP), 1);
    }
}

/// Copies the title's water surface and depth to ours ([`super::water`]), both of `size`, marked
/// as of `turn`.
pub(super) fn record_keep(
    list: &HostList,
    device: &ID3D12Device,
    made: &Made,
    size: [u32; 2],
    turn: u32,
    from: [(&ID3D12Resource, DXGI_FORMAT); 2],
    [surface, depth]: [&ID3D12Resource; 2],
) -> Result<(), String> {
    let pso = made.keep.as_ref().map_err(String::clone)?;
    let table = Table::new(list, device).map_err(|e| format!("no views for it: {e}"))?;
    for (texture, _) in from {
        list.keep(texture);
    }
    let words = keep_views(&table, size, turn, from, [surface, depth]);
    run(list, (&made.root, pso), &table, &words, &[depth, surface]);
    Ok(())
}

/// The views of [`record_keep`], and its constants.
fn keep_views(
    table: &Table,
    size: [u32; 2],
    turn: u32,
    from: [(&ID3D12Resource, DXGI_FORMAT); 2],
    [surface, depth]: [&ID3D12Resource; 2],
) -> [u32; CONSTANTS as usize] {
    for (register, (texture, view)) in (8..).zip(from) {
        table.srv(register, Some(texture), view);
    }
    table.uav(5, Some(depth), super::water::DEPTH);
    table.uav(6, Some(surface), super::water::SURFACE);
    constants(size, None, Has { water: Some(turn), ..Has::default() })
}

pub(super) fn record(
    list: &HostList,
    render: [u32; 2],
    kinds: Kinds,
    inputs: &[Input<'_>; 4],
    asked: &Asked<'_>,
) -> Result<Outputs, String> {
    if crate::host::host().is_none() {
        return Err("host device unavailable".to_owned());
    }
    record_with(list, render, made(kinds)?, inputs, asked)
}

/// [`record`] with the pass handed in.
fn record_with(
    list: &HostList,
    render: [u32; 2],
    made: &Made,
    inputs: &[Input<'_>; 4],
    asked: &Asked<'_>,
) -> Result<Outputs, String> {
    let Some(host) = crate::host::host() else {
        return Err("host device unavailable".to_owned());
    };
    let outputs = targets(&host.device, render, Want::of(asked))?;
    let table = Table::new(list, &host.device).map_err(|e| format!("failed creating RR guide descriptor heap: {e}"))?;
    make_views(&table, inputs, asked, &outputs);
    for (texture, _) in asked.masks.iter().flatten() {
        list.keep(texture);
    }
    for texture in asked.water.iter().flat_map(|w| [&w.surface, &w.depth]).chain(asked.depth.iter().map(|d| &d.texture)).chain(asked.hit).chain(&asked.wet) {
        list.keep(texture);
    }
    let writes: Vec<&ID3D12Resource> = outputs.guides().into_iter().flatten().chain(&outputs.color).collect();
    run(list, (&made.root, &made.pso), &table, &constants(render, asked.view, Has::of(asked, &outputs)), &writes);
    drop(writes);
    Ok(outputs)
}

/// [`record`] for a test of another module (Beer RR's layers, `crate::rrraw::guides`), which has no run that
/// prepares the pass before a world: with a pass of the test program's own, made at the first call and waited
/// for. (Merged 2026-12-22: until the reflection work the first frame that asked started the run's pass, and that
/// test waited for it. No frame starts it any more, and [`tests::a_frame_never_starts_the_pass`] counts on no test
/// preparing the run's own, so this one is apart from [`MADE`].)
#[cfg(test)]
pub(super) fn record_for_test(
    list: &HostList,
    render: [u32; 2],
    kinds: Kinds,
    inputs: &[Input<'_>; 4],
    asked: &Asked<'_>,
) -> Result<Outputs, String> {
    static OWN: std::sync::OnceLock<Result<(Kinds, Made), String>> = std::sync::OnceLock::new();
    let host = crate::host::host().ok_or("host device unavailable")?;
    match OWN.get_or_init(|| Made::new(&host.device, kinds).map(|made| (kinds, made))) {
        Ok((k, made)) if *k == kinds => record_with(list, render, made, inputs, asked),
        Ok((k, _)) => Err(format!("compiled for {k:?}, asked for {kinds:?}")),
        Err(why) => Err(why.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_conversion_pass_is_made_behind_and_never_waited_for() {
        use std::sync::mpsc;
        use std::time::Duration;
        static SLOT: Behind<u32> = Behind::new();
        let (release, held) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        // A driver that answers only once the caller has gone on: a caller
        // that waited for it would time out here.
        let first = SLOT.get(move || {
            done.send(held.recv_timeout(Duration::from_secs(5)).is_ok()).unwrap();
            Ok(7)
        });
        assert!(first.is_none(), "nothing is made yet");
        // Asked again meanwhile: not made twice, not waited for.
        assert!(SLOT.get(|| panic!("made twice")).is_none());
        release.send(()).unwrap();
        assert!(finished.recv().unwrap(), "the first caller waited for the pass");
        assert_eq!(SLOT.made.wait(), &Ok(7));
        assert_eq!(SLOT.get(|| panic!("made twice")), Some(&Ok(7)));

        // A failure is kept, not tried again every frame.
        static FAILED: Behind<u32> = Behind::new();
        assert!(FAILED.get(|| Err("refused".to_owned())).is_none());
        assert_eq!(FAILED.made.wait(), &Err("refused".to_owned()));
        assert_eq!(FAILED.get(|| panic!("made twice")), Some(&Err("refused".to_owned())));

        // A panic is told like a failure, not left "still being made".
        static PANICKED: Behind<u32> = Behind::new();
        assert!(PANICKED.get(|| panic!("on purpose")).is_none());
        assert_eq!(PANICKED.made.wait(), &Err("panicked while being made".to_owned()));
    }

    #[test]
    fn convert_hlsl_compiles_for_default_kinds() {
        let map = Map::parse(super::super::BUILT_IN).unwrap();
        let source = format!("{}{SOURCE}", Kinds::of(&map).defines());
        for entry in [windows::core::s!("main"), windows::core::s!("keep_water")] {
            let code = crate::host::compile(&source, entry, windows::core::s!("cs_5_1"))
                .expect("RR convert HLSL must compile under FXC cs_5_1");
            assert!(!code.is_empty());
        }
    }

    /// The owner's rule (2026-12-22): no pipeline is made while the world is played. A frame that
    /// asks for the pass starts nothing: only [`prepare`] does, before the world.
    #[test]
    fn a_frame_never_starts_the_pass() {
        assert!(!MADE.asked.load(Ordering::Relaxed), "no other test here prepares the run's own pass");
        let why = made_for_map().err().expect("nothing prepared it");
        assert_eq!(why, "G-buffer conversion pass was not made before the world");
        assert!(!MADE.asked.load(Ordering::Relaxed) && MADE.made.get().is_none(), "asking started nothing");
    }

    #[test]
    fn root_signature_is_made_in_code_and_matches_the_shader() {
        // Wine's vkd3d-shader compiler drops an embedded root signature, so
        // the shader must not depend on one.
        assert!(!SOURCE.contains("RootSignature"));
        for t in 0..SRVS {
            assert_eq!(SOURCE.matches(&format!("register(t{t})")).count(), 1, "t{t}");
        }
        assert!(!SOURCE.contains(&format!("register(t{SRVS})")));
        for u in 0..UAVS {
            assert_eq!(SOURCE.matches(&format!("register(u{u})")).count(), 1, "u{u}");
        }
        assert!(!SOURCE.contains(&format!("register(u{UAVS})")));
        assert_eq!(GUIDES.len() + 3, UAVS as usize, "the guides, the kept water's depth and surface, the cleaned colour");
        assert!(SOURCE.contains(&format!("color_out : register(u{COLOR_OUT})")));

        // The table as `Table` fills a slot: the SRVs, then the UAVs.
        let ranges = ranges();
        let laid = |r: &D3D12_DESCRIPTOR_RANGE| (r.RangeType, r.NumDescriptors, r.OffsetInDescriptorsFromTableStart);
        assert_eq!(laid(&ranges[0]), (D3D12_DESCRIPTOR_RANGE_TYPE_SRV, SRVS, 0));
        assert_eq!(laid(&ranges[1]), (D3D12_DESCRIPTOR_RANGE_TYPE_UAV, UAVS, SRVS));
        assert!(ranges.iter().all(|r| r.BaseShaderRegister == 0 && r.RegisterSpace == 0));

        let params = params(&ranges);
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            ..Default::default()
        };
        let mut blob = None;
        // SAFETY: `desc` points at the live `params` and `ranges`.
        unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }
            .expect("the RR convert root signature serializes");
        assert!(blob.is_some());
    }

    /// The body of the first block in [`SOURCE`] opened by `header`, braces matched.
    fn block_after(header: &str) -> &'static str {
        let start = SOURCE.find(header).unwrap_or_else(|| panic!("no `{header}` in the shader")) + header.len();
        let mut depth = 1;
        for (i, c) in SOURCE[start..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' if depth == 1 => return &SOURCE[start..start + i],
                '}' => depth -= 1,
                _ => {}
            }
        }
        panic!("`{header}` block never closes")
    }

    #[test]
    fn optional_guides_are_written_only_when_their_input_is_there() {
        // A frame without the input binds a null view for the optional target:
        // the shader writes it only under its flag.
        for (flag, write) in [("if ((flags & 1u) != 0u) {", "hit_out[id.xy] ="), ("if ((flags & 2u) != 0u) {", "reactive_out[id.xy] =")] {
            assert_eq!(SOURCE.matches(write).count(), 1, "`{write}` once in the shader");
            assert!(block_after(flag).contains(write), "`{write}` sits under `{flag}`");
        }
    }

    // vodka 2d46a58's test (GPL-3.0-or-later), with the water of its v0.9.0.
    #[test]
    fn mask_combine_uses_independent_inputs_only_with_a_reactive_output() {
        for (masks, flags) in [([false, false], 2), ([true, false], 6), ([false, true], 10), ([true, true], 14)] {
            let flags_of = |has| constants([1280, 720], None, has)[15];
            assert_eq!(flags_of(Has { reactive: true, masks, ..Has::default() }), flags);
            assert_eq!(flags_of(Has { hit: true, masks, ..Has::default() }), 1);
            assert_eq!(flags_of(Has { hit: true, reactive: true, masks, water: Some(2), ..Has::default() }), flags + 17 + (2 << 6));
        }
        assert_eq!(Has { water: Some(0), ..Has::default() }.flags(), 16);
    }

    #[test]
    fn the_second_flags_ask_only_for_what_the_frame_has() {
        assert_eq!(Has::default().more(), 0);
        let all = Has { hit: true, reactive: true, decoded: true, depth: Some((true, [0.1, 1000.0])), guard: true, cleaned: true, ..Has::default() };
        assert_eq!(all.more(), 31);
        assert_eq!(Has { wet: true, ..all }.more(), 63);
        assert_eq!(Has { wet: true, ..Has::default() }.more(), 32);
        assert_eq!(Has { wet: true, wet_whole: true, ..Has::default() }.more(), 96);
        assert_eq!(Has { wet_whole: true, ..Has::default() }.more(), 0, "a raw frame without a film");
        // Without the hit distance or the colour their parts are not asked for.
        assert_eq!(Has { hit: false, reactive: false, ..all }.more(), 6);
        assert_eq!(Has { depth: Some((false, [0.1, 1000.0])), ..all }.more(), 29, "the smaller depth is the nearer");
        assert_eq!(Has { depth: None, ..all }.more(), 25);
        let words = constants([1712, 960], None, all);
        assert_eq!((words[16], words[17], words[18]), (0.1f32.to_bits(), 1000f32.to_bits(), 31));
    }

    #[test]
    fn the_planes_are_taken_in_either_order_and_never_without_end() {
        let planes = |planes| Has { depth: Some((true, planes)), ..Has::default() }.planes();
        assert_eq!(planes([0.1, 1000.0]), [0.1, 1000.0]);
        assert_eq!(planes([1000.0, 0.1]), [0.1, 1000.0], "FidelityFX may have them turned round");
        assert_eq!(planes([0.1, f32::INFINITY]), [0.1, 1e9]);
        assert_eq!(planes([f32::MAX, 0.1]), [0.1, 1e9]);
        assert_eq!(planes([f32::NAN, 0.1]), [0.0, 0.0]);
        assert_eq!(Has::default().planes(), [0.0, 0.0]);
    }

    // vodka v0.9.0's test (GPL-3.0-or-later).
    #[test]
    fn water_replaces_the_guides_only_where_it_is_in_front() {
        let water = block_after("void water(uint2 pixel) {");
        let (before, after) = water.split_once("return;").unwrap();
        assert!(before.contains("bits >> 6 == flags >> 6"), "only the water kept for this frame");
        assert!(!before.contains("_out["), "no guide is written before the test");
        assert_eq!(after.matches("_out[pixel] =").count(), 4);
        assert!(block_after("if ((flags & 16u) != 0u) {").contains("water(id.xy);"));
    }

    // vodka 02b49c4's test (GPL-3.0-or-later): the decode 2d46a58 changed
    // and 02b49c4 put back, which this tree had throughout.
    #[test]
    fn specular_decode_matches_material_masks() {
        assert!(SOURCE.contains("float3 x2 = specular * specular;"));
        assert!(SOURCE.contains("specular = x2 * (2.0 - x2);"));
    }

    // vodka 72a165b's test (GPL-3.0-or-later).
    #[test]
    fn mask_combine_uses_luminance_only_without_a_title_mask() {
        let title = block_after("if ((flags & 4u) != 0u) {");
        assert_eq!(title.trim(), "bias = saturate(reactive_in[id.xy]);");
        // Without the guard as before it, to the bit: a pixel with any channel that is no number
        // has no luminance (the cleaned colour keeps its other channels).
        let fallback = block_after("} else if ((more & 8u) == 0u) {");
        assert!(fallback.contains("float3 old = all(isfinite(c.rgb)) ? max(c.rgb, 0.0) : float3(0.0, 0.0, 0.0);"));
        assert!(fallback.contains("bias = saturate((luminance(old) - 4.0) / 12.0) * 0.85;"));
        let glass = block_after("if ((flags & 8u) != 0u) {");
        assert_eq!(glass.trim(), "bias = max(bias, saturate(transparency_in[id.xy]));");
    }

    #[test]
    fn oct24_extracts_x_from_low_12_bits_and_y_from_high_12_bits() {
        assert!(SOURCE.contains("float2((float)(p & 0xfff), (float)((p >> 12) & 0xfff))"));
        let decode = |gba: [u8; 3]| -> [f32; 3] {
            let p = u32::from(gba[0]) | (u32::from(gba[1]) << 8) | (u32::from(gba[2]) << 16);
            let ex = (p & 0xfff) as f32 / 2047.5 - 1.0;
            let ey = ((p >> 12) & 0xfff) as f32 / 2047.5 - 1.0;
            let mut n = [ex, ey, 1.0 - ex.abs() - ey.abs()];
            let t = (-n[2]).clamp(0.0, 1.0);
            n[0] -= if n[0] >= 0.0 { t } else { -t };
            n[1] -= if n[1] >= 0.0 { t } else { -t };
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            [n[0] / len, n[1] / len, n[2] / len]
        };
        let xq = 3071u32; // ~+0.5 in [0, 4095]
        let yq = 1024u32; // ~-0.5 in [0, 4095]
        let p = xq | (yq << 12);
        let gba = [(p & 0xff) as u8, ((p >> 8) & 0xff) as u8, ((p >> 16) & 0xff) as u8];
        let n = decode(gba);
        assert!(n[0] > 0.4 && n[1] < -0.4 && n[2] < 0.1);
    }

    /// A ring slot from `ring`, its heap a count of the heaps `made` so far
    /// with the slots it was made for.
    fn slot(ring: &mut Option<Ring<(u32, usize)>>, made: &mut u32) -> Option<((u32, usize), usize, Arc<()>)> {
        ring_slot(ring, |slots| {
            *made += 1;
            Ok::<_, ()>((*made, slots))
        })
        .unwrap()
    }

    #[test]
    fn ring_holds_twenty_views_a_slot() {
        assert_eq!(VIEWS, 20);
        assert_eq!(ring_descriptors(RING_SLOTS), 20 * RING_SLOTS as u32);
        assert_eq!(ring_descriptors(2 * RING_SLOTS), 40 * RING_SLOTS as u32);
    }

    #[test]
    fn a_slot_starts_a_whole_slot_of_views_after_the_one_before() {
        let step = 32;
        assert_eq!(slot_offset(0, step), 0);
        assert_eq!(slot_offset(1, step), 20 * 32);
        assert_eq!(slot_offset(RING_SLOTS - 1, step), (RING_SLOTS - 1) * 20 * 32);
    }

    #[test]
    fn one_heap_serves_every_frame_once_each_list_has_run() {
        let (mut ring, mut made) = (None, 0);
        let mut slots = Vec::new();
        for _ in 0..40 {
            let (heap, at, token) = slot(&mut ring, &mut made).expect("a slot");
            assert_eq!(heap, (1, RING_SLOTS), "the ring's one heap, never another");
            slots.push(at);
            // The list ran and was reset: its hold on the slot goes.
            drop(token);
        }
        assert_eq!(made, 1);
        let walk: Vec<usize> = (0..40).map(|i| i % RING_SLOTS).collect();
        assert_eq!(slots, walk, "slots taken in turn, wrapping past the last");
    }

    #[test]
    fn a_slot_a_list_still_holds_is_never_handed_out() {
        let (mut ring, mut made) = (None, 0);
        let mut flying: Vec<(usize, Arc<()>)> = Vec::new();
        for _ in 0..RING_SLOTS * 4 {
            let (_, at, token) = slot(&mut ring, &mut made).expect("a slot");
            assert!(flying.iter().all(|(s, _)| *s != at), "slot {at} handed out while a list holds it");
            flying.push((at, token));
            // Three lists in flight: the oldest finishes as the next records.
            if flying.len() > 3 {
                flying.remove(0);
            }
        }
        assert_eq!(made, 1);
    }

    #[test]
    fn every_slot_held_grows_the_ring_into_a_new_heap() {
        let (mut ring, mut made) = (None, 0);
        let held: Vec<_> = (0..RING_SLOTS).map(|_| slot(&mut ring, &mut made).expect("a slot")).collect();
        assert!(held.iter().all(|(heap, _, _)| *heap == (1, RING_SLOTS)));
        let (heap, at, _token) = slot(&mut ring, &mut made).expect("a slot of a grown ring");
        assert_eq!(heap, (2, 2 * RING_SLOTS));
        assert_eq!(at, 0);
        // The old heap's slots stay held by their lists, untouched.
        assert!(held.iter().all(|(_, _, token)| Arc::strong_count(token) == 1));
    }

    #[test]
    fn the_ring_stops_growing_at_its_most() {
        let (mut ring, mut made) = (None, 0);
        let mut held = Vec::new();
        while let Some(taken) = slot(&mut ring, &mut made) {
            held.push(taken);
            assert!(held.len() <= 2 * RING_MOST, "the ring grows without end");
        }
        let largest = held.iter().map(|((_, slots), _, _)| *slots).max();
        assert_eq!(largest, Some(RING_MOST));
    }

    fn fill_counted(
        held: &mut Option<Targets<(Guide, u32)>>,
        size: [u32; 2],
        [hit, reactive]: [bool; 2],
        made: &mut Vec<Guide>,
    ) -> Outputs<(Guide, u32)> {
        fill(held, size, Want { hit, reactive, color: None }, |g| {
            made.push(g);
            Ok::<_, ()>((g, made.len() as u32))
        })
        .unwrap()
    }

    #[test]
    fn no_hit_distance_or_colour_makes_only_the_three_guides() {
        let (mut held, mut made) = (None, Vec::new());
        let out = fill_counted(&mut held, [1920, 1080], [false, false], &mut made);
        assert_eq!(made, [Guide::Albedo, Guide::Specular, Guide::Normals]);
        assert!(out.hit.is_none() && out.reactive.is_none());
    }

    #[test]
    fn an_optional_target_is_made_when_first_asked_and_kept_while_unasked() {
        let (mut held, mut made) = (None, Vec::new());
        fill_counted(&mut held, [1920, 1080], [false, false], &mut made);
        let asked = fill_counted(&mut held, [1920, 1080], [true, true], &mut made);
        assert_eq!(made[3..], [Guide::Hit, Guide::Reactive]);
        let unasked = fill_counted(&mut held, [1920, 1080], [false, false], &mut made);
        assert!(unasked.hit.is_none() && unasked.reactive.is_none(), "not bound when its input is absent");
        let again = fill_counted(&mut held, [1920, 1080], [true, false], &mut made);
        assert_eq!(made.len(), 5, "nothing made again for a hit distance that comes back");
        assert_eq!(again.hit, asked.hit);
        assert!(again.reactive.is_none());
    }

    #[test]
    fn a_raw_hit_target_joins_the_frames_set_and_makes_nothing_else_again() {
        // `hit_target` after a conversion that copied none: the frame's three
        // guides and its bias mask stay the ones the conversion wrote.
        let (mut held, mut made) = (None, Vec::new());
        let frame = fill_counted(&mut held, [1707, 960], [false, true], &mut made);
        let raw = fill_counted(&mut held, [1707, 960], [true, false], &mut made);
        assert_eq!(made[4..], [Guide::Hit]);
        assert_eq!((frame.albedo, frame.specular, frame.normals), (raw.albedo, raw.specular, raw.normals));
        let next = fill_counted(&mut held, [1707, 960], [false, true], &mut made);
        assert_eq!((made.len(), next.reactive), (5, frame.reactive));
        assert!(next.hit.is_none(), "a stock frame after a raw one is given no hit distance");
    }

    #[test]
    fn a_new_render_size_makes_the_targets_again() {
        let (mut held, mut made) = (None, Vec::new());
        let first = fill_counted(&mut held, [1920, 1080], [true, false], &mut made);
        let second = fill_counted(&mut held, [2560, 1440], [false, false], &mut made);
        assert_eq!(made[4..], [Guide::Albedo, Guide::Specular, Guide::Normals]);
        assert_ne!(first.albedo, second.albedo);
        let third = fill_counted(&mut held, [2560, 1440], [true, false], &mut made);
        assert_eq!(made.last(), Some(&Guide::Hit), "the hit target of the old size went with it");
        assert_ne!(third.hit, first.hit);
    }

    #[test]
    fn the_cleaned_colour_has_the_colours_format_and_is_made_again_for_another() {
        let rgba16 = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let (mut held, mut count) = (None, 0u32);
        let mut made = |want| {
            fill(&mut held, [1712, 960], want, |g| {
                count += 1;
                Ok::<_, ()>((g, count))
            })
            .unwrap()
            .color
        };
        let want = |color| Want { reactive: true, color, ..Want::default() };
        assert_eq!(made(want(None)), None);
        let first = made(want(Some(rgba16))).unwrap();
        assert_eq!(first.0, Guide::Color(rgba16));
        assert_eq!(made(want(None)), None, "not bound when the frame's colour cannot be cleaned");
        assert_eq!(made(want(Some(rgba16))), Some(first));
        let other = made(want(Some(DXGI_FORMAT_R11G11B10_FLOAT))).unwrap();
        assert_eq!((other.0, other.1 > first.1), (Guide::Color(DXGI_FORMAT_R11G11B10_FLOAT), true));
        assert_eq!(cleaned_format(DXGI_FORMAT_R16G16B16A16_TYPELESS), Some(rgba16));
        assert_eq!(cleaned_format(DXGI_FORMAT_R8G8B8A8_UNORM), None, "no HDR colour: DLSS gets the title's own");
    }
}

/// The pass itself on Windows' software adapter, a row of eight pixels, no
/// title and no graphics card.
#[cfg(test)]
mod pass_tests {
    use super::*;
    use crate::barriers::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, LAYOUT_SHADER_RESOURCE, WHOLE, around};
    use windows::core::Interface;

    const ROW: usize = 8;
    const SIZE: [u32; 2] = [ROW as u32, 1];
    const NEAR: f32 = 0.1;
    const FAR: f32 = 1000.0;

    /// One test at a time: the software adapter crashes now and then with several devices at work
    /// (found by the Beer RR port, 4 of its 20 runs). The crate's one lock ([`crate::WARP_ALONE`]):
    /// a lock of this module's own still let `rrraw`'s software devices work beside this one's.
    use crate::WARP_ALONE as ALONE;

    /// (The lock is let go last.)
    struct Card {
        device: ID3D12Device,
        queue: ID3D12CommandQueue,
        _allocator: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList,
        held: std::cell::RefCell<Vec<ID3D12Resource>>,
        /// The heaps of views the list names.
        heaps: std::cell::RefCell<Vec<ID3D12DescriptorHeap>>,
        made: Made,
        _alone: std::sync::MutexGuard<'static, ()>,
    }

    fn location(texture: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: borrowed for the one call the location is made for.
            pResource: unsafe { std::mem::transmute_copy(texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        }
    }

    impl Card {
        fn new() -> Card {
            use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
            let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: plain creations.
            unsafe {
                let warp: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter().unwrap();
                D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
                let device = device.unwrap();
                let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
                let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let list = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
                let made = Made::new(&device, Kinds::of(&Map::parse(super::super::BUILT_IN).unwrap())).unwrap();
                Card { device, queue, _allocator: allocator, list, held: Default::default(), heaps: Default::default(), made, _alone: alone }
            }
        }

        /// Records `work` with `texture` ready for `access`, from and back to its rest.
        fn used(&self, texture: &ID3D12Resource, access: u32, work: impl FnOnce()) {
            let [there, back] = around(texture, WHOLE, LAYOUT_SHADER_RESOURCE, access);
            record_textures(&self.list, &[there]);
            work();
            record_textures(&self.list, &[back]);
            self.held.borrow_mut().push(texture.clone());
        }

        fn buffer(&self, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
            let mut buffer: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation.
            unsafe {
                self.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: 256,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        state,
                        None,
                        &mut buffer,
                    )
                    .unwrap();
            }
            let buffer = buffer.unwrap();
            self.held.borrow_mut().push(buffer.clone());
            buffer
        }

        fn placed(&self, texture: &ID3D12Resource, buffer: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
            let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            // SAFETY: a live texture's description and our own out value.
            unsafe { self.device.GetCopyableFootprints(&texture.GetDesc(), 0, 1, 0, Some(&mut placed), None, None, None) };
            D3D12_TEXTURE_COPY_LOCATION {
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: placed },
                ..location(buffer)
            }
        }

        /// A texture of one row, `pixels` its bytes.
        fn texture(&self, size: [u32; 2], format: DXGI_FORMAT, pixels: &[u8]) -> ID3D12Resource {
            let texture = create_texture(&self.device, size, format).unwrap();
            let buffer = self.buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            assert!(pixels.len() <= 256);
            // SAFETY: a mapped buffer of 256 bytes and one row of a live texture.
            unsafe {
                let mut at = std::ptr::null_mut();
                buffer.Map(0, None, Some(&mut at)).unwrap();
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), at.cast(), pixels.len());
                buffer.Unmap(0, None);
                self.used(&texture, ACCESS_COPY_DEST, || {
                    self.list.CopyTextureRegion(&location(&texture), 0, 0, 0, &self.placed(&texture, &buffer), None);
                });
            }
            texture
        }

        fn floats<const N: usize>(&self, values: [f32; N]) -> ID3D12Resource {
            self.texture([N as u32, 1], DXGI_FORMAT_R32_FLOAT, &values.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>())
        }

        fn table(&self) -> Table {
            let heap = view_heap(&self.device, VIEWS).unwrap();
            self.heaps.borrow_mut().push(heap.clone());
            Table::at_slot(&self.device, heap, 0)
        }

        fn dispatch(&self, pso: &ID3D12PipelineState, table: &Table, words: &[u32; CONSTANTS as usize], writes: &[&ID3D12Resource]) {
            let moves: Vec<_> = writes.iter().map(|texture| srv_to_uav_around(texture)).collect();
            record_textures(&self.list, &moves.iter().map(|[there, _]| *there).collect::<Vec<_>>());
            dispatch(&self.list, (&self.made.root, pso), table, words);
            record_textures(&self.list, &moves.iter().map(|[_, back]| *back).collect::<Vec<_>>());
            self.held.borrow_mut().extend(writes.iter().map(|texture| (*texture).clone()));
        }

        /// One conversion of `scene`: its outputs' bytes, once [`Card::run`] ran.
        fn convert(&self, scene: &[ID3D12Resource; 3], asked: &Asked<'_>) -> [ID3D12Resource; 6] {
            let [albedo, normals, specular] = scene;
            let inputs = [albedo, normals, normals, specular].map(|texture| Input { texture, view_format: 0 });
            let mut held = None;
            let made = fill(&mut held, SIZE, Want::of(asked), |guide| create_texture(&self.device, SIZE, guide.format())).unwrap();
            let table = self.table();
            make_views(&table, &inputs, asked, &made);
            let writes: Vec<_> = made.guides().into_iter().flatten().chain(&made.color).collect();
            self.dispatch(&self.made.pso, &table, &constants(SIZE, asked.view, Has::of(asked, &made)), &writes);
            let empty = self.buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let read = |texture: Option<&ID3D12Resource>| {
                let Some(texture) = texture else { return empty.clone() };
                let buffer = self.buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
                self.used(texture, ACCESS_COPY_SOURCE, || {
                    // SAFETY: one row of a live texture into a buffer that holds it.
                    unsafe { self.list.CopyTextureRegion(&self.placed(texture, &buffer), 0, 0, 0, &location(texture), None) };
                });
                buffer
            };
            let [albedo, specular, normals, hit, reactive] = made.guides().map(&read);
            [albedo, specular, normals, hit, reactive, read(made.color.as_ref())]
        }

        /// Runs what was recorded.
        fn run(&self) {
            // SAFETY: a queue of the test's own; the fence is waited for.
            unsafe {
                self.list.Close().unwrap();
                self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
                let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
                self.queue.Signal(&fence, 1).unwrap();
                // No event: the call returns when the fence is there.
                fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
                self.device.GetDeviceRemovedReason().unwrap();
            }
        }
    }

    /// A finite half float.
    fn half(bits: u16) -> f32 {
        let (exponent, fraction) = (i32::from(bits >> 10 & 31), f32::from(bits & 1023));
        let size = if exponent == 0 { fraction * 2f32.powi(-24) } else { (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15) };
        if bits >> 15 == 0 { size } else { -size }
    }

    /// `N` bytes at every `step`th of a read-back row.
    fn row<const N: usize>(buffer: &ID3D12Resource, step: usize) -> [[u8; N]; ROW] {
        let mut at = std::ptr::null_mut();
        // SAFETY: a read-back buffer that holds a row of eight pixels of `step` bytes.
        unsafe {
            buffer.Map(0, None, Some(&mut at)).unwrap();
            std::array::from_fn(|x| at.cast::<u8>().add(x * step).cast::<[u8; N]>().read_unaligned())
        }
    }

    fn halves(buffer: &ID3D12Resource, step: usize) -> [f32; ROW] {
        row::<2>(buffer, step).map(|b| half(u16::from_le_bytes(b)))
    }

    /// The reversed depth of a point `metres` in front of the camera.
    fn at(metres: f32) -> f32 {
        (NEAR * FAR / metres - NEAR) / (FAR - NEAR)
    }

    /// The title's normal texel: smoothness, then two 12-bit octahedral coordinates of a normal
    /// along an axis (0 x, 1 y, 2 z).
    fn texel(roughness: f32, axis: usize) -> [u8; 4] {
        let (x, y) = [(4095u32, 2048u32), (2048, 4095), (2048, 2048)][axis];
        let p = x | (y << 12);
        [((1.0 - roughness) * 255.0).round() as u8, p as u8, (p >> 8) as u8, (p >> 16) as u8]
    }

    const RGBA8: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

    /// Albedo, normals and specular of a row of surfaces of these normals; none: nothing drawn.
    fn scene(card: &Card, normals: [Option<[u8; 4]>; ROW]) -> [ID3D12Resource; 3] {
        let painted: Vec<u8> = normals.iter().flat_map(|n| if n.is_some() { [128, 128, 128, 255] } else { [0; 4] }).collect();
        let normals: Vec<u8> = normals.into_iter().flat_map(|n| n.unwrap_or_default()).collect();
        [card.texture(SIZE, RGBA8, &painted), card.texture(SIZE, RGBA8, &normals), card.texture(SIZE, RGBA8, &painted)]
    }

    fn depth(card: &Card, metres: [Option<f32>; ROW]) -> Depth {
        let texture = card.floats(metres.map(|m| m.map_or(0.0, at)));
        Depth { texture, view: DXGI_FORMAT_R32_FLOAT, inverted: true, planes: [NEAR, FAR] }
    }

    fn near(got: f32, expected: f32) -> bool {
        (got - expected).abs() <= expected.abs() * 0.01 + 0.01
    }

    /// The cases of larp-more-better's two tests of its decode, and the title's as they were given
    /// to DLSS until now.
    #[test]
    fn a_signed_distance_and_a_ray_into_the_sky_become_a_distance() {
        let card = Card::new();
        let [x, y, z] = [0, 1, 2].map(|axis| Some(texel(0.05, axis)));
        // Sky; 12 m; 200 m; a miss; -12 m beside a miss of the same wall; that miss; a ray that
        // was not sent beside one of 30 m.
        let scene = scene(&card, [None, z, x, y, z, z, x, x]);
        let ten = Some(10.0);
        let depths = [None, ten, ten, ten, ten, ten, ten, ten];
        let hits = card.floats([10000.0, 12.0, 200.0, -10000.0, -12.0, 10000.0, 0.0, 30.0]);
        let asked = |hit_as_it_is| Asked { hit: Some(&hits), hit_as_it_is, depth: Some(depth(&card, depths)), ..Asked::default() };
        let (decoded, before) = (card.convert(&scene, &asked(false)), card.convert(&scene, &asked(true)));
        card.run();
        let got = halves(&decoded[3], 2);
        for (pixel, expected) in [65504.0, 12.0, 200.0, 1000.0, 12.0, 1000.0, 30.0, 30.0].into_iter().enumerate() {
            assert!(near(got[pixel], expected), "pixel {pixel}: {expected} expected, all {got:?}");
        }
        // As test build 2 had it: DLSS got minus ten kilometres on one pixel, twelve metres on the next.
        assert_eq!(halves(&before[3], 2), [10000.0, 12.0, 200.0, -10000.0, -12.0, 10000.0, 0.0, 30.0]);
    }

    #[test]
    fn the_hit_distance_is_a_mean_over_the_same_surface_alone() {
        let card = Card::new();
        let (z, rough) = (Some(texel(0.05, 2)), Some(texel(0.9, 2)));
        let scene = scene(&card, [z, z, z, z, rough, z, z, z]);
        // Two walls, one behind the other; a rough one; then a wall with a broken value.
        let metres = [10.0, 10.0, 20.0, 20.0, 40.0, 60.0, 60.0, 60.0].map(Some);
        let hits = card.floats([4.0, 8.0, 100.0, 100.0, 5.0, 9.0, f32::NAN, 9.0]);
        let made = card.convert(&scene, &Asked { hit: Some(&hits), depth: Some(depth(&card, metres)), ..Asked::default() });
        card.run();
        let got = halves(&made[3], 2);
        // The middle weighs four, a neighbour two.
        let first = (4.0 * 4.0 + 2.0 * 8.0) / 6.0;
        let second = (4.0 * 8.0 + 2.0 * 4.0) / 6.0;
        for (pixel, expected) in [first, second, 100.0, 100.0, 0.0, 9.0, 9.0, 9.0].into_iter().enumerate() {
            assert!(near(got[pixel], expected), "pixel {pixel}: {expected} expected, all {got:?}");
        }
    }

    #[test]
    fn a_hit_distance_of_half_the_size_is_read_at_the_pixels_own_place() {
        let card = Card::new();
        let scene = scene(&card, [Some(texel(0.05, 2)); ROW]);
        let metres = [10.0, 10.0, 20.0, 20.0, 40.0, 40.0, 80.0, 80.0].map(Some);
        let hits = card.floats([1.0, 2.0, 3.0, 4.0]);
        let made = card.convert(&scene, &Asked { hit: Some(&hits), depth: Some(depth(&card, metres)), ..Asked::default() });
        card.run();
        let got = halves(&made[3], 2);
        for (pixel, value) in got.into_iter().enumerate() {
            assert!(near(value, (pixel / 2 + 1) as f32), "pixel {pixel} of {got:?}");
        }
    }

    /// The pick "wet roads": what the title traces for a wet surface goes to the guides, and nothing of
    /// a dry one changes.
    #[test]
    fn a_wet_road_is_told_as_the_film_on_it_and_a_dry_one_as_it_is() {
        let card = Card::new();
        let asphalt = texel(0.9, 2);
        let [_, normals, specular] = scene(&card, [Some(asphalt); ROW]);
        // The sixth is a leaf's material, which has a rule of its own.
        let painted: Vec<u8> = (0..ROW).flat_map(|x| [128, 128, 128, if x == 5 { 6 } else { 255 }]).collect();
        let scene = [card.texture(SIZE, RGBA8, &painted), normals, specular];
        // Dry, a puddle's edge, a puddle, damp, no film there at all, the leaf's, and two puddles.
        let [_, x, y, z] = texel(0.0, 0);
        let film = card.texture(SIZE, RGBA8, &[255, 127, 0, 242, 0, 0, 0, 0].into_iter().enumerate().flat_map(|(at, dry)| if at == 4 { [0; 4] } else { [x, y, z, dry] }).collect::<Vec<_>>());
        let hits = card.floats([7.0; ROW]);
        let asked = |wet| Asked { hit: Some(&hits), depth: Some(depth(&card, [Some(10.0); ROW])), wet, ..Asked::default() };
        let (wet, before) = (card.convert(&scene, &asked(Some(film))), card.convert(&scene, &asked(None)));
        card.run();
        let of = |made: &[ID3D12Resource; 6]| {
            let texels = row::<8>(&made[2], 8).map(|p| [0, 2, 4, 6].map(|at| half(u16::from_le_bytes([p[at], p[at + 1]]))));
            (texels.map(|t| t[3]), texels.map(|t| t[0]), halves(&made[3], 2), halves(&made[1], 8))
        };
        let (dry_rough, dry_x, dry_hit, dry_specular) = of(&before);
        let (rough, along_x, hit, specular) = of(&wet);
        let dry = 0.9;
        // Wetness 0.1012 for the damp one: half film, half surface.
        for (pixel, expected) in [dry, 0.007, 0.0, dry * (1.0 - 0.506 * 0.1012 * 0.1012), dry, dry, 0.0, 0.0].into_iter().enumerate() {
            assert!(near(rough[pixel], expected), "roughness of pixel {pixel}: {expected} expected, all {rough:?}");
        }
        assert!(dry_rough.into_iter().all(|r| near(r, dry)) && dry_x.into_iter().all(|x| x.abs() < 0.01));
        for (pixel, wetness) in [0.0, 1.0, 1.0, 0.71, 0.0, 0.0, 1.0, 1.0].into_iter().enumerate() {
            assert!((along_x[pixel] - wetness).abs() < 0.03, "normal of pixel {pixel}: {wetness} expected, all {along_x:?}");
        }
        // Rough asphalt has no distance of its own (its reflection comes from everywhere); a puddle has.
        assert_eq!(dry_hit, [0.0; ROW]);
        assert_eq!(hit, [0.0, 7.0, 7.0, 0.0, 0.0, 0.0, 7.0, 7.0]);
        for pixel in [0, 4, 5] {
            assert_eq!(specular[pixel], dry_specular[pixel], "pixel {pixel} is not wet");
        }
        assert!(specular[2] != dry_specular[2]);
    }

    /// The sky by the depth, also where the G-buffer still holds a surface there.
    #[test]
    fn a_pixel_of_sky_has_no_surface_whatever_the_g_buffer_holds() {
        let card = Card::new();
        let scene = scene(&card, [Some(texel(0.5, 2)); ROW]);
        let depths = [Some(10.0), None, Some(10.0), None, None, Some(10.0), Some(10.0), None];
        let made = card.convert(&scene, &Asked { depth: Some(depth(&card, depths)), ..Asked::default() });
        let without = card.convert(&scene, &Asked::default());
        card.run();
        let surface = halves(&made[1], 8).map(|specular| specular > 0.0);
        assert_eq!(surface, depths.map(|d| d.is_some()));
        assert!(halves(&without[1], 8).into_iter().all(|specular| specular > 0.0), "no depth: by the G-buffer alone");
    }

    #[test]
    fn a_lone_glint_leaves_its_history_and_a_bright_area_keeps_it() {
        let card = Card::new();
        let scene = scene(&card, [Some(texel(0.5, 2)); ROW]);
        let grey = |values: [f32; ROW]| {
            let bytes: Vec<u8> = values.into_iter().flat_map(|v| [v, v, v, 0.5].map(f32::to_le_bytes)).flatten().collect();
            card.texture(SIZE, DXGI_FORMAT_R32G32B32A32_FLOAT, &bytes)
        };
        // A bright wall, then one glint in the dark; and what is no colour at all.
        let wall = grey([20.0, 20.0, 20.0, 20.0, 0.1, 0.1, 40.0, 0.1]);
        let broken = grey([f32::NAN, -5.0, f32::INFINITY, 70000.0, 1.0, 2.0, 0.0, 3.0]);
        let title = card.texture(SIZE, REACTIVE_FORMAT, &[0, 255, 0, 0, 0, 0, 0, 51]);
        let asked = |no_guard, color, mask: bool| Asked {
            color: Some(color),
            no_guard,
            masks: [mask.then(|| (title.clone(), REACTIVE_FORMAT)), None],
            ..Asked::default()
        };
        let made = [asked(false, &wall, false), asked(true, &wall, false), asked(false, &wall, true)].map(|a| card.convert(&scene, &a));
        let cleaned = card.convert(&scene, &asked(false, &broken, false));
        // A bright pixel with one channel that is no number, beside dark ones: before the guard it
        // had no luminance at all.
        let dark = [0.1f32, 0.1, 0.1, 0.5];
        let half: Vec<u8> = [[f32::NAN, 30.0, 30.0, 0.5], dark, dark, dark, dark, dark, dark, dark]
            .into_iter()
            .flat_map(|pixel| pixel.map(f32::to_le_bytes))
            .flatten()
            .collect();
        let half = card.texture(SIZE, DXGI_FORMAT_R32G32B32A32_FLOAT, &half);
        let old = [asked(true, &broken, false), asked(true, &half, false)].map(|a| card.convert(&scene, &a));
        let guarded = card.convert(&scene, &asked(false, &half, false));
        card.run();
        let bias = |made: &[ID3D12Resource; 6]| row::<1>(&made[4], 1).map(|[b]| b);
        let glint = (0.85f32 * 255.0).round() as u8;
        // (The wall's last pixel has a dark side and a bright one: no glint.)
        assert_eq!(bias(&made[0]), [0, 0, 0, 0, 0, 0, glint, 0]);
        assert_eq!(bias(&made[1]), [glint, glint, glint, glint, 0, 0, glint, 0], "as before: the whole wall");
        assert_eq!(bias(&made[2]), [0, 255, 0, 0, 0, 0, glint, 51], "joined with the title's own mask");
        let color = row::<16>(&cleaned[5], 16).map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]));
        assert_eq!(color, [0.0, 0.0, 0.0, 65000.0, 1.0, 2.0, 0.0, 3.0]);
        let alpha = row::<16>(&cleaned[5], 16).map(|p| f32::from_le_bytes([p[12], p[13], p[14], p[15]]));
        assert_eq!(alpha, [0.5; ROW]);
        // Without the guard ("old highlights", "all old") the mask is the one of before, to the
        // pixel, and no colour is cleaned: DLSS gets the title's own.
        assert_eq!(bias(&old[0]), [0, 0, 0, glint, 0, 0, 0, 0], "what is no number or below none has no luminance");
        assert_eq!(bias(&old[1]), [0; ROW], "one channel that is no number: none, as before");
        assert_eq!(bias(&guarded), [glint, 0, 0, 0, 0, 0, 0, 0], "with the guard its other channels count");
        for no_colour in &old {
            let red = row::<16>(&no_colour[5], 16).map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]));
            assert_eq!(red, [0.0; ROW], "no cleaned colour was written");
        }
    }

    /// vodka v0.9.0's `kept_water_replaces_the_guides_where_it_is_in_front_and_only_in_its_turn`
    /// (GPL-3.0-or-later), here with no list of the layer's.
    #[test]
    fn kept_water_replaces_the_guides_where_it_is_in_front_and_only_in_its_turn() {
        use super::super::water::{DEPTH, SURFACE};
        let card = Card::new();
        let scene = scene(&card, [Some(texel(0.5, 2)); ROW]);
        // In front, behind, level, just behind, no surface, no roughness, and two that are no depth.
        let depths = [0.5, 0.1, 0.2, 0.1997, 0.5, 0.5, f32::NAN, f32::INFINITY];
        let is_water = [true, false, true, false, false, false, false, false];
        let water_texel = |x: usize| if x == 4 { [0, 0, 0, 20] } else { [90, 91, 92, if x == 5 { 0xc0 } else { 20 }] };
        let title_surface = card.texture(SIZE, SURFACE, &(0..ROW).flat_map(water_texel).collect::<Vec<_>>());
        let title_depth = card.floats(depths);
        let scene_depth = card.floats([0.2; ROW]);
        let hits = card.floats([7.0; ROW]);
        let [surface, depth] = [SURFACE, DEPTH].map(|format| create_texture(&card.device, SIZE, format).unwrap());
        let keep = card.made.keep.as_ref().unwrap();
        let mut seen = Vec::new();
        for turn in 0..TURNS {
            let table = card.table();
            let words = keep_views(&table, SIZE, turn, [(&title_surface, SURFACE), (&title_depth, DEPTH)], [&surface, &depth]);
            card.dispatch(keep, &table, &words, &[&depth, &surface]);
            // The second time for the water of another frame than was kept last.
            for wet in [true, false] {
                let turn = if wet { turn } else { (turn + 1) % TURNS };
                let asked = Asked {
                    hit: Some(&hits),
                    water: Some(Water { surface: surface.clone(), depth: depth.clone(), turn }),
                    depth: Some(Depth { texture: scene_depth.clone(), view: DEPTH, inverted: true, planes: [NEAR, FAR] }),
                    ..Asked::default()
                };
                seen.push((wet, card.convert(&scene, &asked)));
            }
        }
        card.run();
        for (wet, made) in seen {
            let water = halves(&made[0], 8).map(|red| red == 0.0);
            assert_eq!(water, if wet { is_water } else { [false; ROW] }, "wet {wet}");
            assert_eq!(halves(&made[3], 2), water.map(|w| if w { 0.0 } else { 7.0 }), "wet {wet}");
            // The water's own roughness, 20 of 63, in place of the ground's.
            let rough = row::<8>(&made[2], 8).map(|p| half(u16::from_le_bytes([p[6], p[7]])));
            for (x, rough) in rough.into_iter().enumerate() {
                assert!(near(rough, if water[x] { 20.0 / 63.0 } else { 0.5 }), "pixel {x}: {rough}");
            }
        }
    }
}