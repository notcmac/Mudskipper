//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        let filter = if aniso {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        let min_lod = finite_lod(self.min_lod, 0.0);
        // Without a mip filter the console clamps sampling to `min_lod`.
        let max_lod = if self.mip == 0 {
            min_lod
        } else {
            finite_lod(self.max_lod, min_lod).max(min_lod)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: address_mode(self.address[0]),
            AddressV: address_mode(self.address[1]),
            AddressW: address_mode(self.address[2]),
            MipLODBias: if self.bias.is_nan() {
                0.0
            } else {
                self.bias
                    .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
            },
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: if reduction == 1 {
                D3D12_COMPARISON_FUNC(self.compare as i32)
            } else {
                D3D12_COMPARISON_FUNC_NEVER
            },
            BorderColor: self.border,
            MinLOD: min_lod,
            MaxLOD: max_lod,
        }
    }
}

/// Maps a console address mode to host D3D12. 1 to 5 are the host's own.
/// The gen9 header adds three border variants (`d3d12_xs.h`,
/// `D3D12_TEXTURE_ADDRESS_MODE`): 6 half border, 7 mirror once then border,
/// 8 mirror once then half border. The host has none of them; each becomes
/// its nearest as the shader translator decodes the same hardware modes in
/// immediate samplers (`mudskipper_shader`'s `StaticSampler::from_words`):
/// half border clamps, the mirror-once ones mirror once. Anything else
/// clamps.
fn address_mode(mode: u32) -> D3D12_TEXTURE_ADDRESS_MODE {
    const MIRROR_ONCE_BORDER: u32 = 7;
    const MIRROR_ONCE_HALF_BORDER: u32 = 8;
    match mode {
        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),
        MIRROR_ONCE_BORDER | MIRROR_ONCE_HALF_BORDER => D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
        // Half border (6) among them.
        _ => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    }
}

/// Sanitizes an LOD bound for D3D12, substituting `fallback` for `NaN` and clamping infinities.
fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(-D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX)
    }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: f(11),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

/// Sharper textures than the game asks for, on our side (read at launch;
/// off by default, as Larp: without `MUD_ANISO` and `MUD_MIP_BIAS` every
/// sampler is the game's own):
///
/// - `MUD_ANISO=<2-16>` (`1` or `on`: 16; unset, `0` or `off`: the game's own):
///   anisotropic filtering of at least that much for
///   every sampler the game made anisotropic (its surfaces' textures):
///   surfaces seen at a slant, such as the road and the ground just ahead,
///   keep their sharper mips farther out. Every other sampler (bilinear,
///   trilinear, the nearest texel, comparison, minimum or maximum) is left
///   as the game made it: the game reads data through bilinear and
///   trilinear ones too, at a level it names (a depth pyramid's, for what
///   hides what), and changed they left things unseen or seen through.
///   Sharper only; it costs some texture reads.
/// - `MUD_MIP_BIAS=<-2 to 2>`: added to the mip bias of the same samplers
///   (those with mips): below 0, a sharper mip at every distance. Too far
///   below 0 fine detail can shimmer or sparkle.
///
/// Both reach the game's samplers wherever they are made: in descriptor
/// heaps ([`console`] and the host form) and in the translated programs'
/// static samplers (part of their root signatures, so a new value makes
/// new pipelines, compiled once; the translations stay as they were).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sharpen {
    /// The least anisotropy (0: the game's).
    aniso: u32,
    /// Added to the game's bias (0: the game's).
    bias: f32,
}

/// `MUD_ANISO`: 2 to 16; `1` or `on` 16; unset or anything else none (the
/// game's own, as Larp).
fn parse_aniso(value: Option<&str>) -> u32 {
    match value.map(str::trim) {
        Some("1" | "on") => 16,
        v => v.and_then(|v| v.parse::<u32>().ok()).filter(|n| (2..=16).contains(n)).unwrap_or(0),
    }
}

/// `MUD_MIP_BIAS`: a number, at most 2 either way; else none.
fn parse_bias(value: Option<&str>) -> f32 {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|b| b.is_finite()).map_or(0.0, |b| b.clamp(-2.0, 2.0))
}

/// The overrides as set at launch.
pub(crate) fn sharpen() -> Sharpen {
    static SHARPEN: std::sync::OnceLock<Sharpen> = std::sync::OnceLock::new();
    *SHARPEN.get_or_init(|| {
        let s = Sharpen {
            aniso: parse_aniso(std::env::var("MUD_ANISO").ok().as_deref()),
            bias: parse_bias(std::env::var("MUD_MIP_BIAS").ok().as_deref()),
        };
        if s != Sharpen::default() {
            tracing::info!(aniso = s.aniso, mip_bias = s.bias, "textures sharpened (MUD_ANISO, MUD_MIP_BIAS)");
        }
        s
    })
}

impl Sharpen {
    /// A sampler's filter (a `D3D12_FILTER` value), anisotropy and bias
    /// after the overrides; `mips`: it may sample more than one level.
    ///
    /// Only samplers the game made anisotropic (its surfaces' textures) are
    /// sharpened, their filter kept. Bilinear and trilinear ones are left
    /// alone: the game also reads data through them at a level it names
    /// (a depth pyramid's, for what hides what), where the bias, or mips
    /// blended in place of the nearest, would read another level's values
    /// and leave things unseen or seen through.
    pub(crate) fn apply(self, filter: u32, anisotropy: u32, bias: f32, mips: bool) -> (u32, u32, f32) {
        const ANISOTROPIC: u32 = 0x40;
        // (Comparison, minimum and maximum samplers: left alone.)
        if filter >> 7 & 3 != 0 || filter & ANISOTROPIC == 0 {
            return (filter, anisotropy, bias);
        }
        let (mut anisotropy, mut bias) = (anisotropy, bias);
        if self.aniso >= 2 {
            anisotropy = anisotropy.max(self.aniso).min(16);
        }
        if self.bias != 0.0 && mips {
            bias = (bias + self.bias).clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX);
        }
        (filter, anisotropy, bias)
    }

    /// [`Self::apply`] to a whole description.
    pub(crate) fn desc(self, mut d: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
        let (filter, anisotropy, bias) = self.apply(d.Filter.0 as u32, d.MaxAnisotropy, d.MipLODBias, d.MaxLOD > d.MinLOD);
        (d.Filter, d.MaxAnisotropy, d.MipLODBias) = (D3D12_FILTER(filter as i32), anisotropy, bias);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharpening_reaches_anisotropic_samplers_only() {
        let both = Sharpen { aniso: 16, bias: -0.5 };
        // Anisotropic: at least 16, sharper, its mip filter kept.
        assert_eq!(both.apply(0x55, 4, 0.25, true), (0x55, 16, -0.25));
        assert_eq!(both.apply(0x54, 8, 0.0, true), (0x54, 16, -0.5));
        // Trilinear and bilinear (the game's data reads too) and the nearest
        // texel: as made.
        for filter in [0x0, 0x1, 0x4, 0x5, 0x10, 0x11, 0x14, 0x15] {
            assert_eq!(both.apply(filter, 1, 0.0, true), (filter, 1, 0.0), "{filter:#x}");
        }
        // Comparison (shadows), minimum, maximum: as made.
        for filter in [0x95, 0xD5, 0x115, 0x155, 0x195] {
            assert_eq!(both.apply(filter, 2, 0.0, true), (filter, 2, 0.0), "{filter:#x}");
        }
        // One level only: anisotropy, no bias.
        assert_eq!(both.apply(0x55, 2, 0.0, false), (0x55, 16, 0.0));
        // Neither set: the game's own.
        assert_eq!(Sharpen::default().apply(0x55, 4, 0.5, true), (0x55, 4, 0.5));
        // The bias stays in the host's range.
        let far = Sharpen { aniso: 0, bias: -2.0 };
        assert_eq!(far.apply(0x55, 4, -15.5, true), (0x55, 4, D3D12_MIP_LOD_BIAS_MIN));
    }

    #[test]
    fn the_switches_read_as_meant() {
        assert_eq!(parse_aniso(Some("16")), 16);
        assert_eq!(parse_aniso(Some(" 8 ")), 8);
        for on in [Some("1"), Some(" on ")] {
            assert_eq!(parse_aniso(on), 16, "{on:?}");
        }
        for off in [None, Some(""), Some("0"), Some(" off "), Some("32"), Some("x")] {
            assert_eq!(parse_aniso(off), 0, "{off:?}");
        }
        assert_eq!(parse_bias(Some("-0.5")), -0.5);
        assert_eq!(parse_bias(Some("-9")), -2.0);
        for off in [None, Some(""), Some("0"), Some("NaN"), Some("inf"), Some("x")] {
            assert_eq!(parse_bias(off), 0.0, "{off:?}");
        }
    }

    #[test]
    fn console_descriptions_decode() {
        let mut w = [0u32; 27];
        w[1] = 1; // bilinear magnification
        w[2] = 0; // point minification
        w[3] = 2; // linear mips
        w[6..9].copy_from_slice(&[3, 3, 3]);
        w[10] = 1000.0f32.to_bits();
        let d = console(&w);
        assert_eq!(d.Filter.0, 0x5, "min point, mag and mip linear");
        assert_eq!(d.AddressW, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!(d.MaxLOD, 1000.0);
        // A less-or-equal test makes a comparison sampler; never does not.
        w[16] = 4;
        assert_eq!(console(&w).Filter.0, 0x85);
        assert_eq!(console(&w).ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
        w[16] = 1;
        assert_eq!(console(&w).Filter.0, 0x5);
    }

    #[test]
    fn mip_none_clamps_to_min_lod_and_inverted_lod_range_clamps() {
        let mut w = [0u32; 27];
        w[3] = 0; // mip none
        w[9] = 3.0f32.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (3.0, 3.0));

        w[9] = f32::NAN.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, 0.0));

        w[9] = f32::INFINITY.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX));

        w[3] = 2; // linear mips
        w[9] = 4.0f32.to_bits();
        w[10] = 1.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (4.0, 4.0));

        w[9] = f32::NAN.to_bits();
        w[10] = f32::INFINITY.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, D3D12_FLOAT32_MAX));

        w[9] = 2.5f32.to_bits();
        w[10] = f32::NAN.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (2.5, 2.5));

        w[9] = f32::NEG_INFINITY.to_bits();
        w[10] = f32::NEG_INFINITY.to_bits();
        let d = console(&w);
        assert_eq!(
            (d.MinLOD, d.MaxLOD),
            (-D3D12_FLOAT32_MAX, -D3D12_FLOAT32_MAX)
        );
    }

    #[test]
    fn bias_address_and_comparison_stay_in_host_bounds() {
        let mut w = [0u32; 27];
        w[6..9].copy_from_slice(&[0, 6, 3]);
        w[11] = 24.0f32.to_bits();
        w[16] = 99;
        let d = console(&w);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [D3D12_TEXTURE_ADDRESS_MODE_CLAMP; 3]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = (-24.0f32).to_bits();
        w[5] = 1; // minimum reduction
        w[16] = 4; // less-or-equal, ignored when reduction != 1
        let d = console(&w);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = f32::NAN.to_bits();
        w[5] = 0; // plain mode, reduction == 1 from compare == 4
        w[6..9].copy_from_slice(&[1, 4, 5]);
        w[16] = 4;
        let d = console(&w);
        assert_eq!(d.MipLODBias, 0.0);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [
                D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                D3D12_TEXTURE_ADDRESS_MODE_BORDER,
                D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
            ]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
    }

    /// The console's own border modes (6 to 8) become what immediate
    /// samplers of the same hardware modes become; unknown ones clamp.
    #[test]
    fn console_border_modes_take_their_nearest() {
        let mut w = [0u32; 27];
        w[6..9].copy_from_slice(&[7, 8, 9]);
        let d = console(&w);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [
                D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
                D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
                D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ]
        );
        w[6] = 6;
        assert_eq!(console(&w).AddressU, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
    }
}
