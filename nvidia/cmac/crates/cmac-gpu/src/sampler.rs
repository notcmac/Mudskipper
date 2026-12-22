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

/// `CMAC_SECONDARY_MIP_BIAS`: the console's secondary sampler LOD bias (word
/// 12) is added to the primary when host samplers are made. Off unless set to
/// `1`, `on`, `true` or `yes` since 2026-12-21, as vodka has it since a08bdd9
/// (#3853): added to the title's own (already negative) bias it made fine
/// repeating textures shimmer in motion. From vodka 0.8.1 (skuza-oss/vodka,
/// GPL-3.0-or-later), f5377c8 (#1099 by @ilovetoscam).
fn secondary_bias_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var("CMAC_SECONDARY_MIP_BIAS").unwrap_or_default().trim().to_ascii_lowercase();
        let on = matches!(value.as_str(), "1" | "on" | "true" | "yes");
        tracing::info!(on, "secondary sampler mip bias (CMAC_SECONDARY_MIP_BIAS)");
        on
    })
}

/// The secondary bias is signed 1.4. The title's two fields are combined
/// before the shared host policy runs, a lone primary (-0 too) kept as is.
fn level_bias(primary: f32, secondary: f32, use_secondary: bool) -> f32 {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    let primary = finite(primary);
    let secondary = if use_secondary { finite(secondary).clamp(-2.0, 31.0 / 16.0) } else { 0.0 };
    let sum = if secondary == 0.0 { primary } else { primary + secondary };
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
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
        bias: level_bias(f(11), f(12), secondary_bias_enabled()),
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
/// - `CMAC_ANISO=<2-16>` (`1` or `on`: 16; unset, `0` or `off`: the game's
///   own): anisotropic filtering of at least that much for every sampler the
///   game made anisotropic (its surfaces' textures): surfaces seen at a
///   slant, such as the road just ahead, keep their sharper mips farther
///   out. Every other sampler (bilinear, trilinear, the nearest texel,
///   comparison, minimum or maximum) is left as the game made it: the game
///   reads data through bilinear and trilinear ones too, at a level it names
///   (a depth pyramid's, for what hides what), and changed they left things
///   unseen or seen through. It costs some texture reads.
/// - `CMAC_MIP_BIAS=<-2 to 2>`: added to the mip bias of the same samplers
///   (those with mips): below 0, a sharper mip at every distance. Too far
///   below 0 fine detail can shimmer.
///
/// Both reach the samplers in descriptor heaps and the translated
/// programs' static samplers (part of their root signatures: a new value
/// makes new pipelines, compiled once).
///
/// - `CMAC_MIP_BIAS=auto` or `auto-soft` (2026-12-11, from vodka,
///   skuza-oss/vodka, GPL-3.0-or-later, `mip_bias.rs` at v0.5.5, after its
///   7bb2154 for larpcity/larp #2018): the bias follows the upscaler's
///   render size, as NVIDIA's DLSS programming guide advises, while DLSS
///   or FSR upscales (nothing otherwise): `auto` adds
///   `log2(render width / output width) - 1` (-1.585 at 1080p from 720p,
///   -2.585 at 4K from 720p), `auto-soft` only the `log2` (the guide's
///   bound where `auto` shimmers; FSR's and XeSS's own advice). Only to the
///   samplers in descriptor heaps, at their making: a static sampler is
///   part of a pipeline and is left as the game made it (vodka leaves them
///   too). Ours keeps this file's rule of anisotropic samplers with mips
///   only, where vodka biases every linear one. Off unless set, as in vodka.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sharpen {
    /// The least anisotropy (0: the game's).
    aniso: u32,
    /// Added to the game's bias (0: the game's).
    bias: f32,
    /// `CMAC_MIP_BIAS=auto` or `auto-soft` (vodka's, 2026-12-11).
    auto: AutoBias,
}

/// The two words of `CMAC_MIP_BIAS` that follow the upscaler's render size (vodka `mip_bias.rs` `Mode`,
/// 2026-12-11).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum AutoBias {
    /// A number or nothing.
    #[default]
    Off,
    /// `log2(render / output) - 1`.
    Auto,
    /// `log2(render / output)`.
    Soft,
}

/// `CMAC_MIP_BIAS`'s word, if it is one (any case) (2026-12-11).
fn parse_auto(value: Option<&str>) -> AutoBias {
    match value.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("auto") => AutoBias::Auto,
        Some(v) if v.eq_ignore_ascii_case("auto-soft") => AutoBias::Soft,
        _ => AutoBias::Off,
    }
}

/// The upscaler's render width over its output width while DLSS or FSR upscales, as an `f32`'s bits (0:
/// none). Set by `crate::dlss` (its frame reset and each dispatch), as vodka's `mip_bias::set_scale` is
/// (2026-12-11).
static RENDER_RATIO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Notes the render-to-output width ratio (`None`: no upscaler of the layer's) for `CMAC_MIP_BIAS=auto`
/// (vodka `mip_bias::set_scale`, 2026-12-11).
pub(crate) fn set_render_ratio(ratio: Option<f32>) {
    let bits = ratio.filter(|r| r.is_finite() && *r > 0.0).map_or(0, f32::to_bits);
    RENDER_RATIO.store(bits, std::sync::atomic::Ordering::Relaxed);
}

/// The ratio noted, if any.
fn render_ratio() -> Option<f32> {
    let bits = RENDER_RATIO.load(std::sync::atomic::Ordering::Relaxed);
    (bits != 0).then(|| f32::from_bits(bits))
}

/// The offset `auto` adds at `ratio` (vodka `mip_bias::offset`): finite, at most 16 either way, 0 without
/// a usable ratio (2026-12-11).
fn auto_offset(auto: AutoBias, ratio: Option<f32>) -> f32 {
    let Some(log) = ratio.filter(|r| r.is_finite() && *r > 0.0).map(f32::log2) else { return 0.0 };
    let v = match auto {
        AutoBias::Off => 0.0,
        AutoBias::Auto => log - 1.0,
        AutoBias::Soft => log,
    };
    if v.is_finite() { v.clamp(-16.0, 16.0) } else { 0.0 }
}

/// `CMAC_ANISO`: 2 to 16; `1` or `on` 16; anything else none.
fn parse_aniso(value: Option<&str>) -> u32 {
    match value.map(str::trim) {
        Some("1" | "on") => 16,
        v => v.and_then(|v| v.parse::<u32>().ok()).filter(|n| (2..=16).contains(n)).unwrap_or(0),
    }
}

/// `CMAC_MIP_BIAS`: a number, at most 2 either way; else none.
fn parse_bias(value: Option<&str>) -> f32 {
    value.and_then(|v| v.trim().parse::<f32>().ok()).filter(|b| b.is_finite()).map_or(0.0, |b| b.clamp(-2.0, 2.0))
}

/// The overrides as set at launch.
pub(crate) fn sharpen() -> Sharpen {
    static SHARPEN: std::sync::OnceLock<Sharpen> = std::sync::OnceLock::new();
    *SHARPEN.get_or_init(|| {
        let mip_bias = std::env::var("CMAC_MIP_BIAS").ok();
        let s = Sharpen {
            aniso: parse_aniso(std::env::var("CMAC_ANISO").ok().as_deref()),
            bias: parse_bias(mip_bias.as_deref()),
            // (`auto` / `auto-soft`, vodka's; a word parses as no number, so `bias` stays 0: 2026-12-11.)
            auto: parse_auto(mip_bias.as_deref()),
        };
        if s != Sharpen::default() {
            tracing::info!(aniso = s.aniso, mip_bias = s.bias, auto = ?s.auto, "textures sharpened (CMAC_ANISO, CMAC_MIP_BIAS)");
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

    /// [`Self::apply`] to a whole description (a sampler of a descriptor
    /// heap), and with `CMAC_MIP_BIAS=auto` or `auto-soft` the upscaler's
    /// offset at the moment ([`Self::with_auto`]; 2026-12-11).
    pub(crate) fn desc(self, d: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
        self.with_auto(d, render_ratio())
    }

    /// [`Self::desc`] at `ratio`: the auto offset reaches the samplers [`Self::apply`] would bias (anisotropic,
    /// not comparison, minimum or maximum, with mips) and is added after it (vodka `mip_bias::apply`, on
    /// this file's rule; 2026-12-11).
    fn with_auto(self, mut d: D3D12_SAMPLER_DESC, ratio: Option<f32>) -> D3D12_SAMPLER_DESC {
        let (filter, anisotropy, mut bias) = self.apply(d.Filter.0 as u32, d.MaxAnisotropy, d.MipLODBias, d.MaxLOD > d.MinLOD);
        const ANISOTROPIC: u32 = 0x40;
        let offset = auto_offset(self.auto, ratio);
        if offset != 0.0 && filter >> 7 & 3 == 0 && filter & ANISOTROPIC != 0 && d.MaxLOD > d.MinLOD {
            let own = if bias.is_nan() { 0.0 } else { bias };
            bias = (own + offset).clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX);
        }
        (d.Filter, d.MaxAnisotropy, d.MipLODBias) = (D3D12_FILTER(filter as i32), anisotropy, bias);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// vodka 0.8.1 (#1099): the secondary bias joins the primary, clamped.
    #[test]
    fn secondary_bias_joins_the_primary_before_the_host_policy() {
        for (primary, secondary, expected) in [
            (0.0f32, -1.5f32, -1.5f32),
            (-0.25, -2.0, -2.25),
            (-0.0, -0.0, -0.0),
            (1.0, 31.0 / 16.0, 2.9375),
            (1.0, 3.0, 2.9375),
            (f32::NAN, -4.0, -2.0),
            (0.5, f32::INFINITY, 0.5),
            (15.0, 1.0, D3D12_MIP_LOD_BIAS_MAX),
            (-15.0, -2.0, D3D12_MIP_LOD_BIAS_MIN),
        ] {
            assert_eq!(level_bias(primary, secondary, true).to_bits(), expected.to_bits());
        }
        assert_eq!(level_bias(-0.0, -1.5, false).to_bits(), (-0.0f32).to_bits());
        assert_eq!(level_bias(-0.25, -2.0, false).to_bits(), (-0.25f32).to_bits());
    }

    #[test]
    fn sharpening_reaches_anisotropic_samplers_only() {
        let both = Sharpen { aniso: 16, bias: -0.5, ..Sharpen::default() };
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
        let far = Sharpen { aniso: 0, bias: -2.0, ..Sharpen::default() };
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
        // (2026-12-11, vodka's words: no number, so no fixed bias.)
        assert_eq!(parse_auto(Some(" AUTO ")), AutoBias::Auto);
        assert_eq!(parse_auto(Some("auto-soft")), AutoBias::Soft);
        for off in [None, Some(""), Some("-0.5"), Some("autosoft")] {
            assert_eq!(parse_auto(off), AutoBias::Off, "{off:?}");
        }
        assert_eq!(parse_bias(Some("auto")), 0.0);
    }

    /// From vodka `mip_bias.rs` `the_offsets_follow_the_guide`, on this file's rule of anisotropic samplers
    /// with mips (2026-12-11).
    #[test]
    fn auto_bias_follows_the_render_size_and_reaches_anisotropic_heap_samplers_only() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let r = |render: f32, output: f32| Some(render / output);
        assert!(close(auto_offset(AutoBias::Auto, r(720.0, 1080.0)), -1.585));
        assert!(close(auto_offset(AutoBias::Auto, r(720.0, 1440.0)), -2.0));
        assert!(close(auto_offset(AutoBias::Auto, r(720.0, 2160.0)), -2.585));
        assert!(close(auto_offset(AutoBias::Soft, r(720.0, 1080.0)), -0.585));
        assert!(close(auto_offset(AutoBias::Soft, r(720.0, 2160.0)), -1.585));
        for ratio in [None, Some(0.0), Some(-1.0), Some(f32::NAN), Some(f32::INFINITY)] {
            assert_eq!(auto_offset(AutoBias::Auto, ratio), 0.0, "{ratio:?}");
        }
        assert_eq!(auto_offset(AutoBias::Off, r(720.0, 1080.0)), 0.0);
        let auto = Sharpen { auto: AutoBias::Soft, ..Sharpen::default() };
        let sampler = |filter: i32, bias: f32, max_lod: f32| D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER(filter),
            MaxAnisotropy: 8,
            MipLODBias: bias,
            MaxLOD: max_lod,
            ..Default::default()
        };
        // Anisotropic with mips: the title's bias plus the offset.
        assert!(close(auto.with_auto(sampler(0x55, 0.25, 12.0), r(1.0, 2.0)).MipLODBias, -0.75));
        // Without an upscaler, trilinear, comparison, one level only: as the title made it.
        assert_eq!(auto.with_auto(sampler(0x55, 0.25, 12.0), None).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0x15, 0.25, 12.0), r(1.0, 2.0)).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0xD5, 0.25, 12.0), r(1.0, 2.0)).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0x55, 0.25, 0.0), r(1.0, 2.0)).MipLODBias, 0.25);
        // Off (the default): nothing at any ratio.
        assert_eq!(Sharpen::default().with_auto(sampler(0x55, 0.25, 12.0), r(1.0, 2.0)).MipLODBias, 0.25);
        // The noted ratio: set, and cleared by an unusable one.
        set_render_ratio(Some(0.5));
        assert_eq!(render_ratio(), Some(0.5));
        set_render_ratio(Some(f32::NAN));
        assert_eq!(render_ratio(), None);
        set_render_ratio(None);
        assert_eq!(render_ratio(), None);
    }
}
