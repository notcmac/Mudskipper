//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)
//!
//! The upscaler's bias the title asks for ([`UpscalerBias`]), 16x anisotropic
//! filtering by default and the one-tap point sampler, with their tests, are
//! from vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later),
//! `crates/larp-gpu/src/sampler.rs` and `mip_bias.rs`, commits 951d032 and
//! e4cf540 (2026-12-22).

use std::sync::OnceLock;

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
        // Anisotropic point with one tap reads one texel: a point sampler. As
        // an anisotropic one the host would smooth it. (vodka 951d032, there
        // from larp-more-better; 2026-12-22.)
        let one_tap = self.mag == 2 && self.min == 2 && self.anisotropy <= 1;
        let aniso = !one_tap && (self.mag >= 2 || self.min >= 2);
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

/// What becomes of the bias the title sets for its upscaler: the second LOD
/// bias word of its samplers (word 12), chosen with `CMAC_SECONDARY_MIP_BIAS`
/// (the option "Texture sharpness").
///
/// The title leaves the primary bias (word 11) at 0 and writes
/// `log2(render / output) - 1` into word 12 of its numbered material
/// samplers. That is NVIDIA's recommended bias for DLSS, and the title uses it
/// with every upscaler, its own included. The samplers its code makes for
/// post-processing carry 0. A `manual_mip_bias` other than 0 takes the place
/// of the formula, in the same word. So word 12 does not stack on another
/// bias: without it, materials are sampled for the render size and look
/// blurry once upscaled.
///
/// When the render scale changes, the title makes these samplers again with
/// the new value, so nothing here has to rewrite descriptors.
///
/// Off here from 2026-12-21 to 22, as in vodka's 0.9.0 pre-releases (a08bdd9,
/// #3853); vodka 0.9.0 took that back, because clothing, lettering, tires and
/// roads looked blurry, and so does this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpscalerBias {
    /// Word 12 as the title gives it: textures one level sharper than the
    /// output size alone calls for.
    Sharp,
    /// One level softer and never above 0, which is `log2(render / output)`:
    /// the level the output size calls for. Fine repeating textures (metal
    /// grating, woven fabric) shimmer less (vodka #3849, #3960).
    Soft,
    /// Word 12 ignored, as in vodka's 0.9.0 pre-releases and before its 0.7.7.
    Off,
}

/// The mode unless another is asked for.
const DEFAULT_UPSCALER_BIAS: UpscalerBias = UpscalerBias::Sharp;

impl UpscalerBias {
    /// The mode a value names, with the words the switch took when it was on
    /// or off only. `None`: a value that names no mode.
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sharp" | "1" | "on" | "true" | "yes" => Some(Self::Sharp),
            "soft" => Some(Self::Soft),
            "off" | "0" | "false" | "no" => Some(Self::Off),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Sharp => "sharp",
            Self::Soft => "soft",
            Self::Off => "off",
        }
    }

    /// The mode of a run: the switch's word where it names one, else the
    /// default. None of the title's bias with a number in `CMAC_MIP_BIAS`
    /// (`number`, 0: none): that number takes its place, so that the two
    /// never add up. (Ours: in vodka a number is added to it, and only
    /// `auto` and `auto-soft` keep clear of it, [`auto_beside`].)
    fn chosen(switch: Option<&str>, number: f32) -> Self {
        if number != 0.0 {
            return Self::Off;
        }
        switch.and_then(Self::parse).unwrap_or(DEFAULT_UPSCALER_BIAS)
    }

    /// What this mode makes of word 12, within the console field's signed 1.4
    /// range. Only a negative value is the upscaler's: a positive one (none
    /// was seen) is a sampler's own blur and is added whole unless off.
    fn of(self, secondary: f32) -> f32 {
        let given = if secondary.is_finite() { secondary } else { 0.0 };
        let taken = match self {
            Self::Off => return 0.0,
            // Before the clamp, so that Ultra Performance (-2.585) gives
            // log2(1/3) and not -1.
            Self::Soft if given < 0.0 => (given + 1.0).min(0.0),
            Self::Sharp | Self::Soft => given,
        };
        taken.clamp(-2.0, 31.0 / 16.0)
    }

    /// Whether this mode takes an upscaler bias from `words`.
    fn takes(self, words: &[u32; 27]) -> bool {
        let secondary = f32::from_bits(words[12]);
        self != Self::Off && secondary.is_finite() && secondary < 0.0
    }
}

/// The mode for this run, logged once, when the first sampler is made.
fn upscaler_bias() -> UpscalerBias {
    static MODE: OnceLock<UpscalerBias> = OnceLock::new();
    *MODE.get_or_init(|| {
        let switch = std::env::var("CMAC_SECONDARY_MIP_BIAS").ok();
        let number = sharpen().bias;
        let mode = UpscalerBias::chosen(switch.as_deref(), number);
        tracing::info!(
            mode = mode.name(),
            mip_bias = number,
            "sampler: the title's upscaler LOD bias (Texture sharpness, CMAC_SECONDARY_MIP_BIAS=sharp|soft|off; a number in CMAC_MIP_BIAS takes its place)"
        );
        mode
    })
}

/// The most distinct values of word 12 logged by [`note_secondary`].
const SEEN_MOST: usize = 32;

/// Logs each distinct word 12 the title asks for once, with the primary bias
/// it came with and the result. A change of the render scale brings a new one.
fn note_secondary(primary: f32, secondary: f32, mode: UpscalerBias) {
    static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    if secondary == 0.0 {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let bits = secondary.to_bits();
    if seen.len() >= SEEN_MOST || seen.contains(&bits) {
        return;
    }
    seen.push(bits);
    tracing::info!(
        primary,
        secondary,
        mode = mode.name(),
        result = level_bias(primary, secondary, mode),
        "sampler: the title gave a secondary LOD bias (word 12)"
    );
}

/// The title's two fields combined before the shared host policy runs, a lone
/// primary (-0 too) kept as is.
fn level_bias(primary: f32, secondary: f32, mode: UpscalerBias) -> f32 {
    let primary = if primary.is_finite() { primary } else { 0.0 };
    let secondary = mode.of(secondary);
    let sum = if secondary == 0.0 { primary } else { primary + secondary };
    sum.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words. `mode`: what
/// becomes of the upscaler's bias in it.
fn console_with(words: &[u32; 27], mode: UpscalerBias) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: level_bias(f(11), f(12), mode),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

/// The least anisotropy unless `CMAC_ANISO` names another.
const DEFAULT_ANISO: u32 = 16;

/// Sharper textures than the game asks for (read at launch). From Mudskipper's
/// `MUD_ANISO` / `MUD_MIP_BIAS` (`mudskipper-gpu` `sampler.rs`,
/// GPL-3.0-or-later).
///
/// - `CMAC_ANISO=<2-16>` (`1` or `on`: 16; `0` or `off`: the game's own;
///   unset: [`DEFAULT_ANISO`]; the option "16x anisotropic filtering"):
///   at least that much for every sampler the game made anisotropic (its
///   surfaces' textures): surfaces seen at a slant, such as the road just
///   ahead, keep their sharper mips farther out. Every other sampler
///   (bilinear, trilinear, the nearest texel, comparison, minimum or maximum)
///   is left as the game made it: the game reads data through bilinear and
///   trilinear ones too, at a level it names (a depth pyramid's, for what
///   hides what), and changed they left things unseen or seen through. It
///   costs some texture reads. 16 by default since 2026-12-22, as in vodka
///   v0.9.0 (951d032, its `LARP_ANISO_16`, which raises the same samplers).
/// - `CMAC_MIP_BIAS=<-2 to 2>`: added to the mip bias of the same samplers
///   (those with mips): below 0, a sharper mip at every distance. Too far
///   below 0 fine detail can shimmer. Off by default, and in place of the
///   bias the title sets for its upscaler, never on top ([`UpscalerBias`]).
///
/// Both reach the samplers in descriptor heaps and the translated
/// programs' static samplers (part of their root signatures: a new value
/// makes new pipelines, compiled once, in the preparation: both switches are
/// in the identity of the warm manifest, `crate::pipeline::manifest`, and what
/// they make of the title's samplers in the list of those made first,
/// `crate::pipeline::samplers`).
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
///   A sampler that has the title's own curve ([`UpscalerBias`]) gets nothing
///   more from them (vodka 951d032, 2026-12-22).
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

/// [`auto_offset`] for one sampler. `biased`: it already has the title's
/// upscaler bias, which `auto` and `auto-soft` would add a second time. (vodka
/// 951d032 `mip_bias::offset_beside`, 2026-12-22.)
fn auto_beside(auto: AutoBias, ratio: Option<f32>, biased: bool) -> f32 {
    if biased { 0.0 } else { auto_offset(auto, ratio) }
}

/// `CMAC_ANISO`: 2 to 16; `1` or `on` 16; `0` or `off` none (0); unset, empty
/// or anything else [`DEFAULT_ANISO`].
fn parse_aniso(value: Option<&str>) -> u32 {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "on" | "true" | "yes") => 16,
        Some("0" | "off" | "false" | "no") => 0,
        v => v.and_then(|v| v.parse::<u32>().ok()).filter(|n| (2..=16).contains(n)).unwrap_or(DEFAULT_ANISO),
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
        tracing::info!(
            aniso = s.aniso,
            mip_bias = s.bias,
            auto = ?s.auto,
            "sampler: anisotropic filtering of at least this much where the title filters anisotropically (CMAC_ANISO; 0: the title's own), \
             and an extra mip bias (CMAC_MIP_BIAS; 0: none)"
        );
        s
    })
}

impl Sharpen {
    /// A static sampler's filter (a `D3D12_FILTER` value), anisotropy and bias
    /// after the overrides; `mips`: it may sample more than one level. Only
    /// samplers the game made anisotropic are sharpened, their filter kept.
    /// The anisotropy of one with a single tap stays: a point sampler and a
    /// linear one look the same here (`StaticSampler::from_words`), and a
    /// point sampler must not get more. (vodka 951d032 `samplers::raised`,
    /// 2026-12-22.)
    pub(crate) fn apply(self, filter: u32, anisotropy: u32, bias: f32, mips: bool) -> (u32, u32, f32) {
        let (filter, raised, bias) = self.sharpened(filter, anisotropy, bias, mips);
        (filter, if anisotropy > 1 { raised } else { anisotropy }, bias)
    }

    /// [`Self::apply`] for a sampler of a descriptor heap, where a point
    /// sampler was told apart when it was described ([`Fields::host`]): an
    /// anisotropic one is raised however little the game asked for.
    fn sharpened(self, filter: u32, anisotropy: u32, bias: f32, mips: bool) -> (u32, u32, f32) {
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

    /// The overrides on a whole description (a sampler of a descriptor heap),
    /// and with `CMAC_MIP_BIAS=auto` or `auto-soft` the upscaler's offset at
    /// the moment ([`Self::with_auto`]; 2026-12-11).
    pub(crate) fn desc(self, d: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
        self.with_auto(d, render_ratio(), false)
    }

    /// The console's sampler description ([`console_with`]) as the host is
    /// given it: with the title's upscaler bias as asked ([`upscaler_bias`])
    /// and the overrides ([`Self::desc`]), the two never added up (vodka
    /// 951d032 `mip_bias::adjust_console`, 2026-12-22).
    pub(crate) fn console(self, words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
        let mode = upscaler_bias();
        note_secondary(f32::from_bits(words[11]), f32::from_bits(words[12]), mode);
        self.console_at(words, mode, render_ratio())
    }

    /// [`Self::console`] with the upscaler bias mode and the ratio given, so
    /// tests don't depend on the environment they run in.
    fn console_at(self, words: &[u32; 27], mode: UpscalerBias, ratio: Option<f32>) -> D3D12_SAMPLER_DESC {
        self.with_auto(console_with(words, mode), ratio, mode.takes(words))
    }

    /// Anisotropic filtering of at least `aniso` and `bias`, for the tests of
    /// `crate::pipeline::samplers`.
    #[cfg(test)]
    pub(crate) fn of(aniso: u32, bias: f32) -> Self {
        Sharpen { aniso, bias, ..Sharpen::default() }
    }

    /// [`Self::desc`] at `ratio`: the auto offset reaches the samplers [`Self::apply`] would bias (anisotropic,
    /// not comparison, minimum or maximum, with mips) and is added after it (vodka `mip_bias::apply`, on
    /// this file's rule; 2026-12-11). None of it where `d` already has the title's own (`biased`,
    /// [`auto_beside`]).
    fn with_auto(self, mut d: D3D12_SAMPLER_DESC, ratio: Option<f32>, biased: bool) -> D3D12_SAMPLER_DESC {
        let (filter, anisotropy, mut bias) =
            self.sharpened(d.Filter.0 as u32, d.MaxAnisotropy, d.MipLODBias, d.MaxLOD > d.MinLOD);
        const ANISOTROPIC: u32 = 0x40;
        let offset = auto_beside(self.auto, ratio, biased);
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

    const MODES: [UpscalerBias; 3] = [UpscalerBias::Sharp, UpscalerBias::Soft, UpscalerBias::Off];

    /// Sharp takes both words before the shared host policy, off keeps the
    /// primary bias alone. (This and the next six are vodka's, 951d032.)
    #[test]
    fn combine_bias_words_before_host_policy() {
        let mut words = [0; 27];
        for (primary, secondary, sharp, soft, off) in [
            (0.0f32, -1.5f32, -1.5f32, -0.5f32, 0.0f32),
            (-0.25, -2.0, -2.25, -1.25, -0.25),
            (-0.0, -0.0, -0.0, -0.0, -0.0),
            (-0.0, -1.0, -1.0, -0.0, -0.0),
            // A positive secondary bias is not the upscaler's.
            (1.0, 31.0 / 16.0, 2.9375, 2.9375, 1.0),
            (1.0, 3.0, 2.9375, 2.9375, 1.0),
            (f32::NAN, -4.0, -2.0, -2.0, 0.0),
            (0.5, f32::INFINITY, 0.5, 0.5, 0.5),
            (0.5, f32::NEG_INFINITY, 0.5, 0.5, 0.5),
            (f32::NEG_INFINITY, f32::NAN, 0.0, 0.0, 0.0),
            (15.0, 1.0, D3D12_MIP_LOD_BIAS_MAX, D3D12_MIP_LOD_BIAS_MAX, 15.0),
            (-15.0, -2.0, D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MIN, -15.0),
            (f32::MAX, 0.0, D3D12_MIP_LOD_BIAS_MAX, D3D12_MIP_LOD_BIAS_MAX, D3D12_MIP_LOD_BIAS_MAX),
        ] {
            words[11] = primary.to_bits();
            words[12] = secondary.to_bits();
            for (mode, expected) in MODES.into_iter().zip([sharp, soft, off]) {
                assert_eq!(
                    console_with(&words, mode).MipLODBias.to_bits(),
                    expected.to_bits(),
                    "{mode:?} {primary} {secondary}"
                );
            }
        }
    }

    /// The bias of each mode at each DLSS mode, from the word 12 the title
    /// writes there.
    #[test]
    fn each_mode_follows_the_render_scale() {
        for (scale, sharp, soft) in [
            (1.0f32, -1.0f32, 0.0f32),    // DLAA
            (2.0 / 3.0, -1.585, -0.585),  // Quality
            (0.58, -1.786, -0.786),       // Balanced
            (0.5, -2.0, -1.0),            // Performance
            (1.0 / 3.0, -2.0, -1.585),    // Ultra Performance, at the field's end
        ] {
            let title = scale.log2() - 1.0;
            for (mode, expected) in MODES.into_iter().zip([sharp, soft, 0.0]) {
                let bias = level_bias(0.0, title, mode);
                assert!((bias - expected).abs() < 1e-3, "{mode:?} at {scale}: {bias}");
            }
            assert!((level_bias(0.0, title, UpscalerBias::Soft) - scale.log2()).abs() < 1e-3);
        }
    }

    #[test]
    fn the_switch_takes_its_modes_and_the_old_words() {
        for (words, mode) in [
            (&["sharp", "1", "on", "true", "yes", " Sharp ", "1 ", "Yes\r\n"][..], Some(UpscalerBias::Sharp)),
            (&["soft", "SOFT", " soft\t"][..], Some(UpscalerBias::Soft)),
            (&["off", "0", "false", "no", "OFF", " 0 "][..], Some(UpscalerBias::Off)),
            (&["", "  ", "2", "-0.5", "auto", "softer"][..], None),
        ] {
            for word in words {
                assert_eq!(UpscalerBias::parse(word), mode, "{word:?}");
            }
        }
        for mode in MODES {
            assert_eq!(UpscalerBias::parse(mode.name()), Some(mode));
        }
    }

    #[test]
    fn textures_are_sharp_unless_asked() {
        for (switch, mode) in [
            (None, UpscalerBias::Sharp),
            (Some(""), UpscalerBias::Sharp),
            (Some("-0.5"), UpscalerBias::Sharp),
            (Some("soft"), UpscalerBias::Soft),
            (Some("off"), UpscalerBias::Off),
        ] {
            assert_eq!(UpscalerBias::chosen(switch, 0.0), mode, "{switch:?}");
        }
    }
    #[test]
    fn only_a_negative_word_12_in_use_is_the_upscalers() {
        let mut words = [0; 27];
        for (secondary, upscaler) in [
            (-1.5f32, true),
            (-4.0, true),
            (0.0, false),
            (-0.0, false),
            (0.5, false),
            (f32::NAN, false),
            (f32::NEG_INFINITY, false),
        ] {
            words[12] = secondary.to_bits();
            for mode in MODES {
                assert_eq!(mode.takes(&words), upscaler && mode != UpscalerBias::Off, "{mode:?} {secondary}");
            }
        }
    }

    #[test]
    fn console_passes_title_bias_to_the_shared_policy_unchanged() {
        let mut words = [0; 27];
        words[10] = 8.0f32.to_bits();
        for filters in [[1, 1, 2], [3, 3, 2], [0, 0, 1], [1, 1, 0]] {
            words[1..=3].copy_from_slice(&filters);
            for bias in [-1.5f32, -0.0, 0.5] {
                words[11] = bias.to_bits();
                for mode in MODES {
                    assert_eq!(console_with(&words, mode).MipLODBias.to_bits(), words[11]);
                }
            }
        }
    }

    /// The words of a sampler with mips, magnified and minified as given.
    fn words_of(mag: u32, min: u32, anisotropy: u32, change: impl FnOnce(&mut [u32; 27])) -> [u32; 27] {
        let mut words = [0; 27];
        (words[1], words[2], words[3], words[13]) = (mag, min, 2, anisotropy);
        words[10] = 12.0f32.to_bits();
        change(&mut words);
        words
    }

    fn sampler(mag: u32, min: u32, anisotropy: u32, change: impl FnOnce(&mut [u32; 27])) -> D3D12_SAMPLER_DESC {
        console_with(&words_of(mag, min, anisotropy, change), UpscalerBias::Sharp)
    }

    #[test]
    fn aniso16_raises_what_the_title_filters_anisotropically_and_nothing_else() {
        let ratios = |desc: D3D12_SAMPLER_DESC| {
            [Sharpen::default(), Sharpen::of(16, 0.0)].map(|s| s.with_auto(desc, None, false).MaxAnisotropy)
        };
        for (mag, min) in [(3, 3), (1, 3), (3, 1), (2, 3), (2, 1)] {
            for own in [1, 2, 4, 8, 16] {
                assert_eq!(ratios(sampler(mag, min, own, |_| ())), [own, 16], "{mag} {min} {own}");
            }
        }
        // Clamped ones too.
        assert_eq!(ratios(sampler(3, 3, 4, |w| w[6..9].fill(3))), [4, 16]);
        for (what, desc) in [
            ("trilinear", sampler(1, 1, 4, |_| ())),
            ("point", sampler(0, 0, 4, |_| ())),
        ] {
            assert_eq!(ratios(desc), [1, 1], "{what}");
        }
        for (what, desc) in [
            ("comparison", sampler(3, 3, 4, |w| w[16] = 4)),
            ("minimum", sampler(3, 3, 4, |w| w[5] = 1)),
            ("maximum", sampler(3, 3, 4, |w| w[5] = 2)),
        ] {
            assert_eq!(ratios(desc), [4, 4], "{what}");
        }
    }

    #[test]
    fn an_anisotropic_point_sampler_with_one_tap_is_a_point_sampler() {
        for own in [0, 1] {
            for (mip, filter) in [(1, D3D12_FILTER_MIN_MAG_MIP_POINT), (2, D3D12_FILTER_MIN_MAG_POINT_MIP_LINEAR)] {
                let desc = sampler(2, 2, own, |w| w[3] = mip);
                assert_eq!((desc.Filter, desc.MaxAnisotropy), (filter, 1));
                assert_eq!(Sharpen::of(16, 0.0).with_auto(desc, None, false).MaxAnisotropy, 1);
            }
        }
        // Without a mip filter it reads its first mip, as every sampler does.
        let flat = sampler(2, 2, 1, |w| (w[3], w[9], w[10]) = (0, 2.0f32.to_bits(), 9.0f32.to_bits()));
        assert_eq!((flat.Filter, flat.MinLOD, flat.MaxLOD), (D3D12_FILTER_MIN_MAG_MIP_POINT, 2.0, 2.0));
        // The rest of it stays, its bias too.
        let own = sampler(2, 2, 1, |w| (w[9], w[10], w[11]) = (1.0f32.to_bits(), 9.0f32.to_bits(), (-0.5f32).to_bits()));
        assert_eq!((own.MinLOD, own.MaxLOD, own.MipLODBias), (1.0, 9.0, -0.5));
        let more = sampler(2, 2, 2, |_| ());
        assert_eq!((more.Filter, more.MaxAnisotropy), (D3D12_FILTER_ANISOTROPIC, 2));
    }

    /// vodka's `the_curve_is_not_added_to_the_titles_own_and_a_number_is`
    /// (951d032), and further than it: a number is not added to the title's
    /// own either, it takes its place.
    #[test]
    fn no_other_bias_is_added_to_the_titles_upscaler_bias() {
        let ratio = Some(0.5);
        for auto in [AutoBias::Auto, AutoBias::Soft] {
            assert_eq!(auto_beside(auto, ratio, true), 0.0, "{auto:?}");
            assert_eq!(auto_beside(auto, ratio, false), auto_offset(auto, ratio), "{auto:?}");
        }
        // A material's sampler at Performance: the title asks for -2.
        let material = words_of(3, 3, 8, |w| w[12] = (-2.0f32).to_bits());
        let bias = |s: Sharpen, mode| s.console_at(&material, mode, ratio).MipLODBias;
        let auto = |auto| Sharpen { auto, ..Sharpen::default() };
        for (mode, own) in [(UpscalerBias::Sharp, -2.0), (UpscalerBias::Soft, -1.0)] {
            for with in [AutoBias::Off, AutoBias::Auto, AutoBias::Soft] {
                assert_eq!(bias(auto(with), mode), own, "{mode:?} {with:?}");
            }
        }
        // Without the title's own the curve is `CMAC_MIP_BIAS`'s to give.
        assert_eq!(bias(auto(AutoBias::Auto), UpscalerBias::Off), -2.0);
        assert_eq!(bias(auto(AutoBias::Soft), UpscalerBias::Off), -1.0);
        // As it is for a sampler the title gave no upscaler bias.
        let plain = words_of(3, 3, 8, |_| ());
        assert_eq!(auto(AutoBias::Soft).console_at(&plain, UpscalerBias::Sharp, ratio).MipLODBias, -1.0);
        // A number: whatever was chosen, the title's own is left out and the
        // number alone is what the sampler gets.
        for number in [-0.5f32, 0.5] {
            for switch in [None, Some("sharp"), Some("soft")] {
                let mode = UpscalerBias::chosen(switch, number);
                assert_eq!(mode, UpscalerBias::Off, "{switch:?} {number}");
                assert_eq!(bias(Sharpen::of(0, number), mode), number);
            }
        }
    }

    /// vodka e4cf540 (#4160, from its `mip_bias.rs`): the filter says whether
    /// a sampler compares, a comparison function it does not use says nothing.
    #[test]
    fn normal_filters_ignore_unused_comparison_functions() {
        let how = Sharpen::of(16, -0.5);
        // CreateSamplerX maps ALWAYS to an ordinary filter. CreateSampler can
        // also carry an unused comparison function on a plain filter.
        let plain = sampler(3, 3, 4, |w| w[16] = 8);
        assert_eq!((plain.Filter, plain.ComparisonFunc), (D3D12_FILTER_ANISOTROPIC, D3D12_COMPARISON_FUNC_ALWAYS));
        for func in 0..=8 {
            let given = D3D12_SAMPLER_DESC { ComparisonFunc: D3D12_COMPARISON_FUNC(func), ..plain };
            let changed = D3D12_SAMPLER_DESC { MaxAnisotropy: 16, MipLODBias: -0.5, ..given };
            assert_eq!(how.desc(given), changed, "{func}");
        }
        for mode in 0..=2 {
            let kept = sampler(3, 3, 4, |w| (w[5], w[11], w[16]) = (mode, 0.25f32.to_bits(), 4));
            for func in 1..=8 {
                let given = D3D12_SAMPLER_DESC { ComparisonFunc: D3D12_COMPARISON_FUNC(func), ..kept };
                assert_eq!(how.desc(given), given, "mode {mode}, function {func}");
            }
        }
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
        // (vodka 951d032: a static sampler of one tap may be a point sampler.)
        assert_eq!(both.apply(0x55, 1, 0.0, true), (0x55, 1, -0.5));
        let far = Sharpen { aniso: 0, bias: -2.0, ..Sharpen::default() };
        assert_eq!(far.apply(0x55, 4, -15.5, true), (0x55, 4, D3D12_MIP_LOD_BIAS_MIN));
    }

    #[test]
    fn the_switches_name_a_value_or_take_the_default() {
        for (value, aniso) in [("16", 16), (" 8 ", 8), ("1", 16), ("on", 16), ("Yes\r\n", 16), ("0", 0), ("OFF", 0), (" 0 ", 0)] {
            assert_eq!(parse_aniso(Some(value)), aniso, "{value:?}");
        }
        // (No value: 16 since 2026-12-22.)
        for none in [None, Some(""), Some("32"), Some("x"), Some("-1")] {
            assert_eq!(parse_aniso(none), 16, "{none:?}");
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
        assert!(close(auto.with_auto(sampler(0x55, 0.25, 12.0), r(1.0, 2.0), false).MipLODBias, -0.75));
        // Without an upscaler, trilinear, comparison, one level only: as the title made it.
        assert_eq!(auto.with_auto(sampler(0x55, 0.25, 12.0), None, false).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0x15, 0.25, 12.0), r(1.0, 2.0), false).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0xD5, 0.25, 12.0), r(1.0, 2.0), false).MipLODBias, 0.25);
        assert_eq!(auto.with_auto(sampler(0x55, 0.25, 0.0), r(1.0, 2.0), false).MipLODBias, 0.25);
        // Off (the default): nothing at any ratio.
        assert_eq!(Sharpen::default().with_auto(sampler(0x55, 0.25, 12.0), r(1.0, 2.0), false).MipLODBias, 0.25);
        // The noted ratio: set, and cleared by an unusable one.
        set_render_ratio(Some(0.5));
        assert_eq!(render_ratio(), Some(0.5));
        set_render_ratio(Some(f32::NAN));
        assert_eq!(render_ratio(), None);
        set_render_ratio(None);
        assert_eq!(render_ratio(), None);
    }
}
