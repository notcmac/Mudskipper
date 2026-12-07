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
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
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

/// Sharper textures than the game asks for (read at launch; off by default:
/// every sampler is the game's own). From Mudskipper's `MUD_ANISO` /
/// `MUD_MIP_BIAS` (`mudskipper-gpu` `sampler.rs`, GPL-3.0-or-later).
///
/// - `LARP_ANISO=<2-16>` (`1` or `on`: 16; unset, `0` or `off`: the game's
///   own): anisotropic filtering of at least that much for every sampler the
///   game made anisotropic (its surfaces' textures): surfaces seen at a
///   slant, such as the road just ahead, keep their sharper mips farther
///   out. Every other sampler (bilinear, trilinear, the nearest texel,
///   comparison, minimum or maximum) is left as the game made it: the game
///   reads data through bilinear and trilinear ones too, at a level it names
///   (a depth pyramid's, for what hides what), and changed they left things
///   unseen or seen through. It costs some texture reads.
/// - `LARP_MIP_BIAS=<-2 to 2>`: added to the mip bias of the same samplers
///   (those with mips): below 0, a sharper mip at every distance. Too far
///   below 0 fine detail can shimmer.
///
/// Both reach the samplers in descriptor heaps and the translated
/// programs' static samplers (part of their root signatures: a new value
/// makes new pipelines, compiled once).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sharpen {
    /// The least anisotropy (0: the game's).
    aniso: u32,
    /// Added to the game's bias (0: the game's).
    bias: f32,
}

/// `LARP_ANISO`: 2 to 16; `1` or `on` 16; anything else none.
fn parse_aniso(value: Option<&str>) -> u32 {
    match value.map(str::trim) {
        Some("1" | "on") => 16,
        v => v.and_then(|v| v.parse::<u32>().ok()).filter(|n| (2..=16).contains(n)).unwrap_or(0),
    }
}

/// `LARP_MIP_BIAS`: a number, at most 2 either way; else none.
fn parse_bias(value: Option<&str>) -> f32 {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|b| b.is_finite()).map_or(0.0, |b| b.clamp(-2.0, 2.0))
}

/// The overrides as set at launch.
pub(crate) fn sharpen() -> Sharpen {
    static SHARPEN: std::sync::OnceLock<Sharpen> = std::sync::OnceLock::new();
    *SHARPEN.get_or_init(|| {
        let s = Sharpen {
            aniso: parse_aniso(std::env::var("LARP_ANISO").ok().as_deref()),
            bias: parse_bias(std::env::var("LARP_MIP_BIAS").ok().as_deref()),
        };
        if s != Sharpen::default() {
            tracing::info!(aniso = s.aniso, mip_bias = s.bias, "textures sharpened (LARP_ANISO, LARP_MIP_BIAS)");
        }
        s
    })
}

impl Sharpen {
    /// A sampler's filter (a `D3D12_FILTER` value), anisotropy and bias
    /// after the overrides; `mips`: it may sample more than one level. Only
    /// samplers the game made anisotropic are sharpened, their filter kept.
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
        assert_eq!(both.apply(0x55, 4, 0.25, true), (0x55, 16, -0.25));
        assert_eq!(both.apply(0x54, 8, 0.0, true), (0x54, 16, -0.5));
        for filter in [0x0, 0x1, 0x4, 0x5, 0x10, 0x11, 0x14, 0x15] {
            assert_eq!(both.apply(filter, 1, 0.0, true), (filter, 1, 0.0), "{filter:#x}");
        }
        for filter in [0x95, 0xD5, 0x115, 0x155, 0x195] {
            assert_eq!(both.apply(filter, 2, 0.0, true), (filter, 2, 0.0), "{filter:#x}");
        }
        assert_eq!(both.apply(0x55, 2, 0.0, false), (0x55, 16, 0.0));
        assert_eq!(Sharpen::default().apply(0x55, 4, 0.5, true), (0x55, 4, 0.5));
        let far = Sharpen { aniso: 0, bias: -2.0 };
        assert_eq!(far.apply(0x55, 4, -15.5, true), (0x55, 4, D3D12_MIP_LOD_BIAS_MIN));
    }

    #[test]
    fn the_switches_are_off_unless_set() {
        assert_eq!(parse_aniso(Some("16")), 16);
        assert_eq!(parse_aniso(Some(" 8 ")), 8);
        assert_eq!(parse_aniso(Some("1")), 16);
        assert_eq!(parse_aniso(Some("on")), 16);
        for off in [None, Some(""), Some("0"), Some("off"), Some("32"), Some("x")] {
            assert_eq!(parse_aniso(off), 0, "{off:?}");
        }
        assert_eq!(parse_bias(Some("-0.5")), -0.5);
        assert_eq!(parse_bias(Some("-9")), -2.0);
        for off in [None, Some(""), Some("0"), Some("NaN"), Some("x")] {
            assert_eq!(parse_bias(off), 0.0, "{off:?}");
        }
    }
}
