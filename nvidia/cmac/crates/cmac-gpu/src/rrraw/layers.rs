//! Beer RR's layer passes: the title's un-denoised water and glass ("alpha") reflection
//! samples, each weighed by the rate at which its ray was kept, written into the title's
//! output of that layer as packed light.
//!
//! Ported from larp-more-better v0.8.1 (commit 82a3657, `crates/larp-gpu/src/rrraw/layers.rs`,
//! GPL-3.0-or-later) on 2026-12-22. Beer RR by Beer, as credited by larp-more-better. The
//! HLSL is theirs but for one line.
//!
//! Ours (2026-12-25): a sample brighter than 48 was thrown away and came out black. Where a bright
//! overcast sky passes that, windows and water showed black patches with torn edges in it (a
//! player's picture, and the porch window of the house by the water at noon). It keeps its colour
//! now and is held at 256; the opaque layer's pass never had such a bound.
//!
//! Ours (2026-12-26): on water a ray far brighter than the rays around it is held down to
//! [`HOLD`] times their mean. The opaque pass weighs such a ray against its neighbours
//! (`super::energy`); these layers took it as it was, and where one met a small distant lamp the
//! water under a lit shore flashed white for a single frame (a player's report, seen at night from
//! the high bridge). An evenly bright patch, a sky or a near lamp's own reflection, stays as it is.
//! `CMAC_RR_RAW_WATER_HOLD=0`: every ray as it is, as in larp-more-better.
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_SHADER_RESOURCE_VIEW_DESC, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::*;

use super::energy::{
    OutputState, PACKING, PackedTarget, PassSlot, Prepared, ReadView, WriteView, cached_pass,
    check_extent, check_texture, groups, made_pass, packed_outputs, tint_flags, title_view,
};

#[derive(Clone, Copy)]
pub(crate) enum Layer {
    Water,
    Alpha,
}

pub(crate) struct Inputs<'a> {
    pub samples: &'a ID3D12Resource,
    pub sample_format: DXGI_FORMAT,
    pub sample_srv: Option<D3D12_SHADER_RESOURCE_VIEW_DESC>,
    pub owners: &'a ID3D12Resource,
    pub owner_srv: Option<D3D12_SHADER_RESOURCE_VIEW_DESC>,
}

const ROOT: &str = "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0, numDescriptors=2), UAV(u0, numDescriptors=2))";
static PASS: PassSlot = OnceLock::new();

/// Makes the one pass both layers use. To be called while the title prepares
/// (super::energy::seal).
pub(crate) fn prepare() -> Result<(), &'static str> {
    let helpers = held_for(std::env::var("CMAC_RR_RAW_WATER_HOLD").ok().as_deref());
    cached_pass(&PASS, ROOT, &helpers, SOURCE).map(|_| ())
}

/// How many times the mean of the rays around it a ray on water may be as bright. Seen from the high
/// bridge at night (one flight each, 24 frames): 3,314 pixels flashed for one frame without it, 973
/// at 4, 723 at 2, with the water as bright in all three.
const HOLD: f32 = 2.0;

/// What goes before [`SOURCE`] for `CMAC_RR_RAW_WATER_HOLD` as given: a number from 1 to 64, or 0
/// for none; [`HOLD`] for anything else.
fn held_for(asked: Option<&str>) -> String {
    let number = asked.and_then(|v| v.trim().parse::<f32>().ok()).filter(|n| (1.0..=64.0).contains(n));
    if number.is_none() && asked.and_then(super::state::parse_switch) == Some(false) {
        return PACKING.to_owned();
    }
    format!("#define RR_HOLD_LONE {:?}\n{PACKING}", number.unwrap_or(HOLD))
}

/// Inputs must be compute-readable and both output bindings must be in unordered-access state.
pub(crate) fn plan<'a>(
    layer: Layer,
    inputs: Inputs<'a>,
    targets: [PackedTarget<'a>; 2],
    extent: [u32; 2],
    keep_mask: u16,
    tint: f32,
) -> Result<Prepared<'a, 2, 2, 4>, &'static str> {
    let (reads, writes, words) = bindings(layer, inputs, targets, extent, keep_mask, tint)?;
    made_pass(&PASS)?.plan(reads, writes, words, groups(extent, 8), OutputState::Uav)
}

fn bindings<'a>(
    layer: Layer,
    inputs: Inputs<'a>,
    targets: [PackedTarget<'a>; 2],
    extent: [u32; 2],
    keep_mask: u16,
    tint: f32,
) -> Result<([ReadView<'a>; 2], [WriteView<'a>; 2], [u32; 4]), &'static str> {
    let tint = tint_flags(tint, 1)?;
    check_extent(extent)?;
    if !matches!(
        inputs.sample_format,
        DXGI_FORMAT_R11G11B10_FLOAT
            | DXGI_FORMAT_R16G16B16A16_FLOAT
            | DXGI_FORMAT_R32G32B32A32_FLOAT
    ) {
        return Err("raw reflection layer sample format is invalid");
    }
    if inputs.sample_srv.is_none() {
        check_texture(inputs.samples, extent, inputs.sample_format)?;
    }
    let sample_srv = inputs.sample_srv.map(|mut view| {
        view.Format = inputs.sample_format;
        view
    });
    check_texture(inputs.owners, extent, DXGI_FORMAT_R32_UINT)?;
    let owner_srv = inputs.owner_srv.map(|mut view| {
        view.Format = DXGI_FORMAT_R32_UINT;
        view
    });
    let shift = match layer {
        Layer::Water => 8,
        Layer::Alpha => 4,
    };
    let flags = u32::from(matches!(layer, Layer::Water))
        | tint
        | (u32::from(targets[0].resource != targets[1].resource) << 2);
    let reads = [
        title_view(inputs.samples, extent, sample_srv)?,
        if owner_srv.is_some() {
            title_view(inputs.owners, extent, owner_srv)?
        } else {
            ReadView::texture(inputs.owners, DXGI_FORMAT_R32_UINT)
        },
    ];
    let writes = packed_outputs(targets, extent)?;
    Ok((
        reads,
        writes,
        [
            extent[0],
            extent[1],
            u32::from((keep_mask >> shift) & 7),
            flags,
        ],
    ))
}

const SOURCE: &str = r#"
cbuffer Set : register(b0) {
    uint2 extent;
    uint count;
    uint flags;
};
Texture2D<float4> samples : register(t0);
Texture2D<uint> owners : register(t1);
RWTexture2D<uint> lit : register(u0);
RWTexture2D<uint> second_lit : register(u1);

[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (any(id.xy >= extent)) return;

    uint word = owners[id.xy];
    bool filled = (word & (1u << 29u)) != 0u;
    if (word == 0xffffffffu || (filled && count == 0u && (flags & 1u) != 0u)) return;

    float3 color = samples[id.xy].rgb;
    // No number and below nothing: black. Too bright, or past what the format holds: held, not black.
    color = float3(color.r > 0.0 ? min(color.r, 65000.0) : 0.0,
                   color.g > 0.0 ? min(color.g, 65000.0) : 0.0,
                   color.b > 0.0 ? min(color.b, 65000.0) : 0.0);
    float bright = max(color.r, max(color.g, color.b));
    if (bright > 256.0) color *= 256.0 / bright;
#ifdef RR_HOLD_LONE
    // Water: no ray is much brighter than those around it. Fewer than eight of them tell nothing.
    if ((flags & 1u) != 0u && bright > 0.0) {
        bright = min(bright, 256.0);
        float around = 0.0;
        float rays = 0.0;
        for (int dy = -2; dy <= 2; ++dy) {
            for (int dx = -2; dx <= 2; ++dx) {
                int2 at = int2(id.xy) + int2(dx, dy);
                if ((dx != 0 || dy != 0) && all(at >= 0) && all(at < int2(extent))
                    && (owners[uint2(at)] & (1u << 29u)) == 0u) {
                    float3 other = samples[uint2(at)].rgb;
                    float peak_there = max(other.r, max(other.g, other.b));
                    around += peak_there > 0.0 ? min(peak_there, 256.0) : 0.0;
                    rays += 1.0;
                }
            }
        }
        float most = RR_HOLD_LONE * around / max(rays, 1.0);
        if (rays >= 8.0 && bright > most) color *= most / bright;
    }
#endif
    float scale = 1.0;
    if ((word & (1u << 31u)) != 0u) {
        uint tag = (word >> 24u) & 3u;
        if (filled && count != 0u && count != 4u) {
            scale = 0.0;
        } else if (count == 7u) {
            scale = 4.0 / float(tag + 1u);
        } else if (count >= 5u) {
            scale = exp2(float(4u - tag));
        } else if (count != 0u) {
            scale = 4.0 / float(count);
        }
    }
    color *= scale;
    float peak = max(color.r, max(color.g, color.b));
    if (scale > 1.0 && peak > 24.0) color *= 24.0 / peak;
    color.r = (flags & 2u) != 0u ? color.r * tint_scale(flags) : color.r;

    uint packed = pack_title_rgb9e5(color);
    lit[id.xy] = packed;
    if ((flags & 4u) != 0u) second_lit[id.xy] = packed;
}
"#;

/// The brightest a sample's strongest colour comes out, its hue kept: far over a bright sky, low
/// enough that one ray at the sun's own disc is no spark (the source's bound was 48, and black over
/// it). The same number stands in [`SOURCE`].
#[cfg(test)]
const BRIGHTEST: f32 = 256.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rrraw::energy::ComputePass;
    use crate::rrraw::energy::tests::{
        Fixture, READ, bytes_u32, card_ms, packed, r11g11b10_power, red,
    };
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_UNORDERED_ACCESS as UAV;

    #[test]
    fn rrraw_layers_own_sample_masks_bounds_and_second_output() {
        let alloc = [5, 1];
        let extent = [4, 1];
        let sentinel = 0xdeadbeef;
        let mut f = Fixture::new();
        let pass = f.pass(ROOT, PACKING, SOURCE);
        let unguarded = f.pass(
            ROOT,
            PACKING,
            &SOURCE.replace("    if (any(id.xy >= extent)) return;", ""),
        );
        let color = f.texture(
            alloc,
            DXGI_FORMAT_R11G11B10_FLOAT,
            4,
            &bytes_u32([r11g11b10_power(0); 5]),
            READ,
            false,
        );
        let owner = f.texture(
            alloc,
            DXGI_FORMAT_R32_UINT,
            4,
            &bytes_u32([u32::MAX, 0x80000000, 0xa0000000, 0x40000000, 0x80000000]),
            READ,
            false,
        );
        let make_outputs = |f: &mut Fixture| {
            std::array::from_fn(|_| {
                f.texture(
                    alloc,
                    DXGI_FORMAT_R32_UINT,
                    4,
                    &bytes_u32([sentinel; 5]),
                    UAV,
                    true,
                )
            })
        };
        let dispatch =
            |f: &mut Fixture, pass: &ComputePass, layer, targets: &[ID3D12Resource; 2], mask| {
                let input = Inputs {
                    samples: &color,
                    sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
                    sample_srv: None,
                    owners: &owner,
                    owner_srv: None,
                };
                let (reads, writes, words) = bindings(
                    layer,
                    input,
                    targets.each_ref().map(packed),
                    extent,
                    mask,
                    1.0,
                )
                .unwrap();
                f.dispatch(
                    pass,
                    &reads,
                    &writes,
                    &words,
                    groups(extent, 8),
                    OutputState::Uav,
                );
            };
        let water = make_outputs(&mut f);
        dispatch(&mut f, &pass, Layer::Water, &water, 0x010);
        let alpha = make_outputs(&mut f);
        dispatch(&mut f, &pass, Layer::Alpha, &alpha, 0x010);
        let control = make_outputs(&mut f);
        dispatch(&mut f, &unguarded, Layer::Alpha, &control, 0x010);
        let read =
            |targets: &[ID3D12Resource; 2]| targets.each_ref().map(|out| f.read(out, 4, UAV));
        let (water, alpha, control) = (read(&water), read(&alpha), read(&control));
        f.run();
        let own = 0x84020100;
        let four_times_own = 0x94020100;
        for (water, alpha, control) in water
            .into_iter()
            .zip(alpha)
            .zip(control)
            .map(|((w, a), c)| (w, a, c))
        {
            assert_eq!(water.u32_words(), [sentinel, own, sentinel, own, sentinel]);
            assert_eq!(
                alpha.u32_words(),
                [sentinel, four_times_own, 0, own, sentinel]
            );
            assert_eq!(control.u32_words()[4], four_times_own);
        }
    }

    /// The pass compiles, its root signature with it: no device is asked.
    #[test]
    fn rrraw_layers_compile_without_a_card() {
        let text = format!("#define RS \"{ROOT}\"\n{PACKING}\n{SOURCE}");
        let code = crate::host::compile(
            &text,
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
        );
        assert!(!code.expect("compiled").is_empty());
    }

    /// The keep mask on the card's side: each layer reads its own three bits; 1 to 3 keep that
    /// many quarters of the rays, 4 all, 5 to 7 leave the rate to the ray word's tag.
    #[test]
    fn rrraw_layers_weigh_a_kept_ray_by_their_own_bits_of_the_mask() {
        let size = [4, 1];
        let mut f = Fixture::new();
        let pass = f.pass(ROOT, PACKING, SOURCE);
        let one = bytes_u32([r11g11b10_power(0); 4]);
        let samples = f.texture(size, DXGI_FORMAT_R11G11B10_FLOAT, 4, &one, READ, false);
        // A traced ray with each of the four tags.
        let words = bytes_u32([0x80000000, 0x81000000, 0x82000000, 0x83000000]);
        let owners = f.texture(size, DXGI_FORMAT_R32_UINT, 4, &words, READ, false);
        let mut results = Vec::new();
        for (layer, shift) in [(Layer::Water, 8), (Layer::Alpha, 4)] {
            for (code, expected) in [
                (0, [1.0; 4]),
                (1, [4.0; 4]),
                (2, [2.0; 4]),
                (3, [4.0 / 3.0; 4]),
                (4, [1.0; 4]),
                (5, [16.0, 8.0, 4.0, 2.0]),
                (6, [16.0, 8.0, 4.0, 2.0]),
                (7, [4.0, 2.0, 4.0 / 3.0, 1.0]),
            ] {
                let targets: [ID3D12Resource; 2] = std::array::from_fn(|_| {
                    f.texture(size, DXGI_FORMAT_R32_UINT, 4, &bytes_u32([0; 4]), UAV, true)
                });
                let inputs = Inputs {
                    samples: &samples,
                    sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
                    sample_srv: None,
                    owners: &owners,
                    owner_srv: None,
                };
                // Other bits in the other layers' places: they must not matter.
                let mask = (0x222 & !(7 << shift)) | (code << shift);
                let views = targets.each_ref().map(packed);
                let (reads, writes, words) =
                    bindings(layer, inputs, views, size, mask, 1.0).unwrap();
                f.dispatch(&pass, &reads, &writes, &words, [1, 1], OutputState::Uav);
                let reads = targets.each_ref().map(|out| f.read(out, 4, UAV));
                // (The list holds no reference: the targets live until it has run.)
                results.push((code, targets, reads, expected));
            }
        }
        f.run();
        for (code, _targets, reads, expected) in results {
            for read in reads {
                let got: Vec<f32> = read.u32_words().into_iter().map(red).collect();
                assert!(
                    got.iter()
                        .zip(expected)
                        .all(|(g, e)| (g - e).abs() <= e / 256.0),
                    "code {code}: {got:?}"
                );
            }
        }
    }

    /// A bright sky in a window or in water stays what it is and is no black hole; what is brighter
    /// than any sky is held, and what is no number is black (2026-12-25).
    #[test]
    fn rrraw_layers_keep_a_bright_sky() {
        let size = [8, 1];
        let mut f = Fixture::new();
        let pass = f.pass(ROOT, PACKING, SOURCE);
        // 2^5, 2^6 and 2^7 (the source's bound was 48); 2^8, the bound; 2^12; past what the format
        // holds; no number; nothing.
        let samples = [
            r11g11b10_power(5),
            r11g11b10_power(6),
            r11g11b10_power(7),
            r11g11b10_power(8),
            r11g11b10_power(12),
            r11g11b10_power(16),
            u32::MAX,
            0,
        ];
        let expected = [32.0, 64.0, 128.0, BRIGHTEST, BRIGHTEST, BRIGHTEST, 0.0, 0.0];
        let samples = f.texture(size, DXGI_FORMAT_R11G11B10_FLOAT, 4, &bytes_u32(samples), READ, false);
        let owners = f.texture(size, DXGI_FORMAT_R32_UINT, 4, &bytes_u32([0x80000000; 8]), READ, false);
        let mut results = Vec::new();
        for layer in [Layer::Water, Layer::Alpha] {
            let targets: [ID3D12Resource; 2] =
                std::array::from_fn(|_| f.texture(size, DXGI_FORMAT_R32_UINT, 4, &bytes_u32([7; 8]), UAV, true));
            let inputs = Inputs {
                samples: &samples,
                sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
                sample_srv: None,
                owners: &owners,
                owner_srv: None,
            };
            let views = targets.each_ref().map(packed);
            let (reads, writes, words) = bindings(layer, inputs, views, size, 0x444, 1.0).unwrap();
            f.dispatch(&pass, &reads, &writes, &words, [1, 1], OutputState::Uav);
            let reads = targets.each_ref().map(|out| f.read(out, 4, UAV));
            // (The list holds no reference: the targets live until it has run.)
            results.push((targets, reads));
        }
        f.run();
        for (_targets, reads) in results {
            for read in reads {
                let got: Vec<f32> = read.u32_words().into_iter().map(red).collect();
                assert!(got.iter().zip(expected).all(|(g, e)| (g - e).abs() <= e / 256.0), "{got:?}");
            }
        }
    }

    /// A lone bright ray on water is held to the rays around it, on glass it is not; an evenly
    /// bright patch stays as it is, and so does everything with the switch at 0 (2026-12-26).
    #[test]
    fn rrraw_layers_hold_a_lone_bright_ray_on_water() {
        let size = [16, 8];
        let at = |x: usize, y: usize| y * 16 + x;
        // Left: rays of 1 with one of 2^7 among them. Right: an even patch of 2^5.
        let mut samples = [r11g11b10_power(0); 128];
        for y in 0..8 {
            for x in 8..16 {
                samples[at(x, y)] = r11g11b10_power(5);
            }
        }
        samples[at(3, 3)] = r11g11b10_power(7);
        for (asked, layer, lone) in [
            (None, Layer::Water, HOLD),
            (Some("4"), Layer::Water, 4.0),
            (Some("0"), Layer::Water, 128.0),
            (None, Layer::Alpha, 128.0),
        ] {
            let mut f = Fixture::new();
            let pass = f.pass(ROOT, &held_for(asked), SOURCE);
            let rays = f.texture(size, DXGI_FORMAT_R11G11B10_FLOAT, 4, &bytes_u32(samples), READ, false);
            let owners = f.texture(size, DXGI_FORMAT_R32_UINT, 4, &bytes_u32([0x80000000; 128]), READ, false);
            let targets: [ID3D12Resource; 2] =
                std::array::from_fn(|_| f.texture(size, DXGI_FORMAT_R32_UINT, 4, &bytes_u32([7; 128]), UAV, true));
            let inputs = Inputs {
                samples: &rays,
                sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
                sample_srv: None,
                owners: &owners,
                owner_srv: None,
            };
            let (reads, writes, words) = bindings(layer, inputs, targets.each_ref().map(packed), size, 0x444, 1.0).unwrap();
            f.dispatch(&pass, &reads, &writes, &words, [2, 1], OutputState::Uav);
            let read = f.read(&targets[0], 4, UAV);
            f.run();
            let got: Vec<f32> = read.u32_words().into_iter().map(red).collect();
            let near = |i: usize, want: f32| (got[i] - want).abs() <= want / 64.0;
            assert!(near(at(3, 3), lone), "{asked:?}: {} for {lone}", got[at(3, 3)]);
            assert!(near(at(0, 7), 1.0) && near(at(12, 4), 32.0), "{asked:?}: the even patches");
        }
        assert_eq!(held_for(Some("0")), PACKING);
        assert_eq!(held_for(Some("nonsense")), held_for(None));
    }

    /// What one layer pass takes on the card, every ray traced (made-up inputs).
    #[test]
    #[ignore = "measures the card: run alone, with no game running"]
    fn rrraw_layers_time_on_the_card() {
        for (size, asked) in [([1707, 960], "0"), ([1707, 960], "4"), ([2560, 1440], "0"), ([2560, 1440], "4")] {
            let (mut f, card) = Fixture::on_the_card();
            let pass = f.pass(ROOT, &held_for(Some(asked)), SOURCE);
            let mut fill = |format, value: u32, state, writable| {
                let data = bytes_u32(std::iter::repeat_n(value, (size[0] * size[1]) as usize));
                f.texture(size, format, 4, &data, state, writable)
            };
            let samples = fill(DXGI_FORMAT_R11G11B10_FLOAT, r11g11b10_power(0), READ, false);
            let owners = fill(DXGI_FORMAT_R32_UINT, 0x80000000, READ, false);
            let targets = [(); 2].map(|()| fill(DXGI_FORMAT_R32_UINT, 0, UAV, true));
            let ms = card_ms(&mut f, 40, |f| {
                let inputs = Inputs {
                    samples: &samples,
                    sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
                    sample_srv: None,
                    owners: &owners,
                    owner_srv: None,
                };
                let views = targets.each_ref().map(packed);
                let (reads, writes, words) =
                    bindings(Layer::Water, inputs, views, size, 0x444, 1.0).unwrap();
                f.dispatch(
                    &pass,
                    &reads,
                    &writes,
                    &words,
                    groups(size, 8),
                    OutputState::Uav,
                );
            });
            println!("{card}: water {}x{}, rays held to {asked}: {ms:.3} ms", size[0], size[1]);
        }
    }

    #[test]
    fn rrraw_layers_tint_red_at_the_requested_scale() {
        let size = [1, 1];
        let mut f = Fixture::new();
        let pass = f.pass(ROOT, PACKING, SOURCE);
        let legacy_source = SOURCE.replace("color.r * tint_scale(flags)", "color.r * 1.3");
        assert_ne!(SOURCE, legacy_source);
        let legacy = f.pass(ROOT, PACKING, &legacy_source);
        let samples = f.texture(
            size,
            DXGI_FORMAT_R11G11B10_FLOAT,
            4,
            &bytes_u32([r11g11b10_power(0)]),
            READ,
            false,
        );
        let owners = f.texture(
            size,
            DXGI_FORMAT_R32_UINT,
            4,
            &bytes_u32([0x80000000]),
            READ,
            false,
        );
        let targets = std::array::from_fn(|_| {
            f.texture(
                size,
                DXGI_FORMAT_R32_UINT,
                4,
                &bytes_u32([u32::MAX]),
                UAV,
                true,
            )
        });
        let inputs = || Inputs {
            samples: &samples,
            sample_format: DXGI_FORMAT_R11G11B10_FLOAT,
            sample_srv: None,
            owners: &owners,
            owner_srv: None,
        };
        assert_eq!(
            plan(
                Layer::Alpha,
                inputs(),
                targets.each_ref().map(packed),
                size,
                0x444,
                2.0
            )
            .err(),
            Some("raw reflection tint must be finite and in 1.0..=1.3"),
        );
        let mut results = Vec::new();
        for layer in [Layer::Water, Layer::Alpha] {
            for (pass, scale, expected) in [
                (&pass, 1.0, 0x84020100),
                (&pass, 1.125, 0x84020120),
                (&pass, 1.3, 0x8402014d),
                (&legacy, 1.0, 0x84020100),
                (&legacy, 1.125, 0x8402014d),
            ] {
                let (reads, writes, words) = bindings(
                    layer,
                    inputs(),
                    targets.each_ref().map(packed),
                    size,
                    0x444,
                    scale,
                )
                .unwrap();
                f.dispatch(pass, &reads, &writes, &words, [1, 1], OutputState::Uav);
                results.push((targets.each_ref().map(|out| f.read(out, 4, UAV)), expected));
            }
        }
        f.run();
        for (reads, expected) in results {
            assert!(reads.iter().all(|read| read.u32_words() == [expected]));
        }
    }
}
