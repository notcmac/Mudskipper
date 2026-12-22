//! Lane r-tools (2026-12-22): the payloads of the measurement events 625-631
//! and what they mean, shared by the writers (the app's build stamp, the HLE
//! crate's picture-state reader, the pager's mip counters) and the detectors
//! (`detect/rtools.rs`). Pure.
//!
//! - `build_stamp` (625): the exe's CPU level, LTO, profile, PGO and commit
//!   (the idea of the reference's `RequiredIsa::compiled`, larp-more-better
//!   v0.8.1 (GPL-3.0) `cpu_guard.rs`), and the system's VBS, HVCI and Power
//!   Saver state (its launcher's `preflight.rs` / `discover.rs`).
//! - `rt_state` (626) and `rt_tuning` (627): the title's RT levels in force,
//!   the live RT tuning globals with the reference's stock check
//!   (`rtultra.rs` `stock_mismatches`, `read_stock_globals`), the RT
//!   replacement set; verdict stock / tuned / raised.
//! - `texture_levels` (628) and `time_to_sharp` (629): the title's streaming
//!   levels in force, how long textures take to be shown whole.
//! - `mip_handouts` (630) and `mip_top` (631): the pager's mip ranges handed
//!   out and given back a second, by site, and the texinfos handed out most.

use crate::payload::{NONE16, pack_u16x4, unpack_u16x4};

// ---------------------------------------------------------------- 625

/// Event 625's `flags` bits.
pub mod build {
    /// AVX2, FMA and BMI2 all compiled in: x86-64-v3 (or above).
    pub const V3: u64 = 1;
    pub const AVX2: u64 = 2;
    pub const FMA: u64 = 4;
    pub const BMI2: u64 = 8;
    pub const LTO_FAT: u64 = 16;
    pub const LTO_THIN: u64 = 32;
    /// Built with `-Cprofile-use` (PGO).
    pub const PGO_USE: u64 = 64;
    /// Built with `-Cprofile-generate` (PGO's instrumented stage).
    pub const PGO_GENERATE: u64 = 128;
    /// `debug_assertions` on.
    pub const DEBUG: u64 = 256;
}

/// The LTO bits of a profile's `lto` value as the build script read it
/// (`fat`, `thin`, `off`; `true` is fat).
pub fn lto_bits(lto: &str) -> u64 {
    match lto.trim().trim_matches('"').to_ascii_lowercase().as_str() {
        "fat" | "true" => build::LTO_FAT,
        "thin" => build::LTO_THIN,
        _ => 0,
    }
}

/// The CPU level the flags say, as the log and the report name it.
pub fn cpu_level(flags: u64) -> &'static str {
    if flags & build::V3 != 0 { "x86-64-v3" } else { "x86-64 (plain)" }
}

/// The LTO the flags say.
pub fn lto_name(flags: u64) -> &'static str {
    if flags & build::LTO_FAT != 0 {
        "fat LTO"
    } else if flags & build::LTO_THIN != 0 {
        "thin LTO"
    } else {
        "no LTO"
    }
}

/// The PGO the flags say.
pub fn pgo_name(flags: u64) -> &'static str {
    if flags & build::PGO_USE != 0 {
        "PGO yes"
    } else if flags & build::PGO_GENERATE != 0 {
        "PGO instrumented"
    } else {
        "PGO no"
    }
}

/// A commit's first 12 hex digits as a number (0: unknown or not hex).
pub fn commit_word(commit: &str) -> u64 {
    let c = commit.trim();
    c.get(..12.min(c.len())).filter(|h| !h.is_empty()).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0)
}

/// [`commit_word`] back as text (`unknown` for 0).
pub fn commit_text(word: u64) -> String {
    if word == 0 { "unknown".into() } else { format!("{word:012x}") }
}

/// A yes/no the system may not tell, in two bits: 0 unknown, 1 off, 2 on.
pub fn tri(v: Option<bool>) -> u64 {
    match v {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

/// [`tri`] back.
pub fn untri(bits: u64) -> Option<bool> {
    match bits & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Event 625's `system` word: VBS, HVCI and the Power Saver plan.
pub fn system_word(vbs: Option<bool>, hvci: Option<bool>, power_saver: Option<bool>) -> u64 {
    tri(vbs) | tri(hvci) << 2 | tri(power_saver) << 4
}

/// [`system_word`] back: (VBS, HVCI, Power Saver).
pub fn system_of(word: u64) -> (Option<bool>, Option<bool>, Option<bool>) {
    (untri(word), untri(word >> 2), untri(word >> 4))
}

/// `on`, `off` or `unknown`.
pub fn on_off(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "unknown",
    }
}

/// Event 625's payload: `[flags, commit, system, pack_u16x4(major, minor,
/// patch, 0)]`.
pub fn build_payload(flags: u64, commit: u64, system: u64, version: [u64; 3]) -> [u64; 4] {
    [flags, commit, system, pack_u16x4(version[0], version[1], version[2], 0)]
}

/// The log line of a stamp (also the event's note).
pub fn build_line(flags: u64, profile: &str, commit: u64, version: &str, system: u64) -> String {
    let (vbs, hvci, saver) = system_of(system);
    format!(
        "build stamp: mudskipper {version}, {}, {}, profile {profile}, {}, commit {}{}; system: VBS {}, HVCI {}, power plan {}",
        cpu_level(flags),
        lto_name(flags),
        pgo_name(flags),
        commit_text(commit),
        if flags & build::DEBUG != 0 { ", debug assertions on" } else { "" },
        on_off(vbs),
        on_off(hvci),
        match saver {
            Some(true) => "Power Saver",
            Some(false) => "not Power Saver",
            None => "unknown",
        }
    )
}

// ---------------------------------------------------------------- 626, 627

/// The title's RT levels the event carries, in its byte order.
pub const RT_LEVELS: [&str; 8] = [
    "globalIlluminationQuality",
    "reflectionQuality",
    "bvhQuality",
    "rtDirectionalShadows",
    "rtLocalShadows",
    "rtLodLightShadows",
    "rtDynamicShadows",
    "mirrorQuality",
];

/// The console's levels (the run's log line of the title's live levels
/// without `MUD_TITLE_QUALITY`); 0xFF: not compared (not known).
pub const RT_CONSOLE: [u8; 8] = [1, 0, 0xFF, 0, 0, 0, 1, 2];

/// A level not read.
pub const UNKNOWN8: u8 = 0xFF;

/// Eight bytes in one word, the first lowest.
pub fn pack_u8x8(b: [u8; 8]) -> u64 {
    u64::from_le_bytes(b)
}

/// [`pack_u8x8`] back.
pub fn unpack_u8x8(w: u64) -> [u8; 8] {
    w.to_le_bytes()
}

/// Whether any level known on both sides is above the console's.
pub fn rt_levels_raised(levels: [u8; 8]) -> bool {
    levels.iter().zip(RT_CONSOLE).any(|(&l, c)| l != UNKNOWN8 && c != UNKNOWN8 && l > c)
}

/// The levels as `name=value` (`?` not read).
pub fn rt_levels_text(levels: [u8; 8]) -> String {
    RT_LEVELS
        .iter()
        .zip(levels)
        .map(|(n, l)| if l == UNKNOWN8 { format!("{n}=?") } else { format!("{n}={l}") })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The live RT tuning globals as the title holds them (the reference's
/// `StockGlobals`, with the High row's values its stock check reads).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RtGlobals {
    pub denoise: u8,
    pub spatial: i32,
    pub cap1: i32,
    pub cap2: i32,
    pub ramp: f32,
    pub min_blend: f32,
    pub min_alpha2: [f32; 2],
    pub trace4: [f32; 4],
    pub screen_hyst: f32,
    pub screen_weight: f32,
    pub hyst: [f32; 3],
    pub iters: i32,
    pub batch: u32,
    pub ls: [f32; 3],
    /// The High (Q2) row: SSR steps, probe atlas, roughness pair.
    pub q2_ssr_steps: i32,
    pub q2_atlas: i32,
    pub q2_rough: [f32; 2],
}

/// The stock check's groups, by bit ([`RtGlobals::mismatches`]).
pub const RT_GROUPS: [&str; 11] = [
    "Q2 SSR steps",
    "Q2 probe atlas",
    "Q2 roughness",
    "SR ramp",
    "SR min blend",
    "SR min alpha",
    "SR trace distance",
    "screen probes",
    "radiance cache",
    "radiance cache rate",
    "local shadows",
];

/// The groups of the High row (a raised row, not a tuning).
pub const RT_GROUPS_ROW: u32 = 0b111;

/// The console's values, as the reference's stock check wants them.
pub const RT_STOCK: RtGlobals = RtGlobals {
    denoise: 0,
    spatial: 0,
    cap1: 0,
    cap2: 0,
    ramp: 8.0,
    min_blend: 0.05,
    min_alpha2: [0.025, 0.05],
    trace4: [75.0, 150.0, 75.0, 75.0],
    screen_hyst: 0.995,
    screen_weight: 8.0,
    hyst: [0.995, 0.95, 0.95],
    iters: 1,
    batch: 8,
    ls: [1.0, 0.25, 0.75],
    q2_ssr_steps: 24,
    q2_atlas: 16,
    q2_rough: [0.5, 0.75],
};

impl RtGlobals {
    /// The groups that differ from stock, a bit each ([`RT_GROUPS`]): the
    /// reference's `stock_mismatches` (`rtultra.rs:319-337`) test for test.
    pub fn mismatches(&self) -> u32 {
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let mut bad = 0u32;
        let mut set = |i: u32, differs: bool| {
            if differs {
                bad |= 1 << i;
            }
        };
        set(0, self.q2_ssr_steps != 24);
        set(1, self.q2_atlas != 16);
        set(2, !near(self.q2_rough[0], 0.5) || !near(self.q2_rough[1], 0.75));
        set(3, !near(self.ramp, 8.0));
        set(4, !near(self.min_blend, 0.05));
        set(5, !near(self.min_alpha2[0], 0.025) || !near(self.min_alpha2[1], 0.05));
        set(6, !near(self.trace4[0], 75.0) || !near(self.trace4[1], 150.0));
        set(7, !near(self.screen_hyst, 0.995) || !near(self.screen_weight, 8.0));
        set(8, !near(self.hyst[0], 0.995) || !near(self.hyst[1], 0.95) || !near(self.hyst[2], 0.95));
        set(9, self.iters != 1 || self.batch != 8);
        set(10, !near(self.ls[0], 1.0) || !near(self.ls[1], 0.25) || !near(self.ls[2], 0.75));
        bad
    }
}

/// The names of the groups set in `bits`.
pub fn rt_groups_text(bits: u32) -> String {
    let names: Vec<&str> = RT_GROUPS.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, n)| *n).collect();
    if names.is_empty() { "none".into() } else { names.join(", ") }
}

/// Event 626's verdict bits (its `verdict` word's low byte).
pub mod rt {
    /// The tuning globals were read.
    pub const READ: u64 = 1;
    /// Tuning globals differ from stock (outside the High row).
    pub const TUNED: u64 = 2;
    /// Levels above the console's, or the High row changed.
    pub const RAISED: u64 = 4;
    /// The title's levels were read.
    pub const LEVELS: u64 = 8;
    /// Why the event: the first look, a change.
    pub const WHY_FIRST: u64 = 1;
    pub const WHY_CHANGE: u64 = 2;
}

/// Event 626's `verdict` word: the verdict bits, the stock check's groups
/// that differ, the live GI tier, `SR_UPSCALE`'s byte and why the event.
pub fn rt_verdict_word(read: bool, levels: Option<[u8; 8]>, mismatches: u32, gi_tier: u8, upscale: u8, why: u64) -> u64 {
    let mut bits = 0u64;
    if read {
        bits |= rt::READ;
        if mismatches & !RT_GROUPS_ROW != 0 {
            bits |= rt::TUNED;
        }
        if mismatches & RT_GROUPS_ROW != 0 {
            bits |= rt::RAISED;
        }
    }
    if let Some(l) = levels {
        bits |= rt::LEVELS;
        if rt_levels_raised(l) {
            bits |= rt::RAISED;
        }
    }
    bits | u64::from(mismatches & 0xFFFF) << 8 | u64::from(gi_tier) << 32 | u64::from(upscale) << 40 | (why & 0xFF) << 48
}

/// [`rt_verdict_word`] back: (bits, mismatches, GI tier, SR_UPSCALE, why).
pub fn rt_verdict_of(w: u64) -> (u64, u32, u8, u8, u64) {
    (w & 0xFF, (w >> 8 & 0xFFFF) as u32, (w >> 32) as u8, (w >> 40) as u8, w >> 48 & 0xFF)
}

/// The verdict's word: stock, tuned, raised, tuned and raised, unread.
pub fn rt_verdict_name(bits: u64) -> &'static str {
    match (bits & (rt::READ | rt::LEVELS) != 0, bits & rt::TUNED != 0, bits & rt::RAISED != 0) {
        (false, _, _) => "not read",
        (true, false, false) => "stock",
        (true, true, false) => "tuned",
        (true, false, true) => "raised",
        (true, true, true) => "tuned and raised",
    }
}

/// `v * scale` rounded into 16 bits; [`NONE16`] where not finite.
pub fn fixed16(v: f32, scale: f32) -> u64 {
    if !v.is_finite() {
        return NONE16;
    }
    (v * scale).round().clamp(0.0, 65534.0) as u64
}

/// [`fixed16`] back (NaN for [`NONE16`]).
pub fn unfixed16(w: u64, scale: f32) -> f32 {
    if w & 0xFFFF == NONE16 { f32::NAN } else { (w & 0xFFFF) as f32 / scale }
}

fn small8(v: i64) -> u64 {
    v.clamp(0, 255) as u64
}

/// Event 626's payload: `[levels (a byte each, RT_LEVELS' order),
/// verdict, reflect, trace]`. `reflect`: bytes denoise, spatial, cap 1,
/// cap 2, then ramp x100 and min blend x10000 (16 bits each); `trace`:
/// the four trace distances in decimetres (16 bits each).
pub fn rt_state_payload(levels: [u8; 8], verdict: u64, g: &RtGlobals) -> [u64; 4] {
    let reflect = u64::from(g.denoise)
        | small8(i64::from(g.spatial)) << 8
        | small8(i64::from(g.cap1)) << 16
        | small8(i64::from(g.cap2)) << 24
        | fixed16(g.ramp, 100.0) << 32
        | fixed16(g.min_blend, 10_000.0) << 48;
    let t = g.trace4;
    [pack_u8x8(levels), verdict, reflect, pack_u16x4(fixed16(t[0], 10.0), fixed16(t[1], 10.0), fixed16(t[2], 10.0), fixed16(t[3], 10.0))]
}

/// Event 627's payload: `[screen pack_u16x4(screen hysteresis x10000,
/// screen weight x100, iterations, batch), cache pack_u16x4(cache
/// hysteresis x10000 three times, 0), alpha pack_u16x4(min alpha x10000
/// twice, High row SSR steps, High row probe atlas), ls pack_u16x4(local
/// shadows x10000 three times, 0)]`.
pub fn rt_tuning_payload(g: &RtGlobals) -> [u64; 4] {
    let h = g.hyst;
    [
        pack_u16x4(fixed16(g.screen_hyst, 10_000.0), fixed16(g.screen_weight, 100.0), g.iters.max(0) as u64, u64::from(g.batch)),
        pack_u16x4(fixed16(h[0], 10_000.0), fixed16(h[1], 10_000.0), fixed16(h[2], 10_000.0), 0),
        pack_u16x4(
            fixed16(g.min_alpha2[0], 10_000.0),
            fixed16(g.min_alpha2[1], 10_000.0),
            g.q2_ssr_steps.max(0) as u64,
            g.q2_atlas.max(0) as u64,
        ),
        pack_u16x4(fixed16(g.ls[0], 10_000.0), fixed16(g.ls[1], 10_000.0), fixed16(g.ls[2], 10_000.0), 0),
    ]
}

/// The globals back from events 626 and 627 (to the precision they carry;
/// the High row's roughness is not carried).
pub fn rt_globals_of(state: &[u64; 4], tuning: Option<&[u64; 4]>) -> RtGlobals {
    let r = state[2];
    let t = unpack_u16x4(state[3]);
    let mut g = RtGlobals {
        denoise: r as u8,
        spatial: i32::from((r >> 8) as u8),
        cap1: i32::from((r >> 16) as u8),
        cap2: i32::from((r >> 24) as u8),
        ramp: unfixed16(r >> 32, 100.0),
        min_blend: unfixed16(r >> 48, 10_000.0),
        trace4: [unfixed16(t[0], 10.0), unfixed16(t[1], 10.0), unfixed16(t[2], 10.0), unfixed16(t[3], 10.0)],
        ..RtGlobals::default()
    };
    if let Some(p) = tuning {
        let s = unpack_u16x4(p[0]);
        let c = unpack_u16x4(p[1]);
        let a = unpack_u16x4(p[2]);
        let l = unpack_u16x4(p[3]);
        g.screen_hyst = unfixed16(s[0], 10_000.0);
        g.screen_weight = unfixed16(s[1], 100.0);
        g.iters = s[2] as i32;
        g.batch = s[3] as u32;
        g.hyst = [unfixed16(c[0], 10_000.0), unfixed16(c[1], 10_000.0), unfixed16(c[2], 10_000.0)];
        g.min_alpha2 = [unfixed16(a[0], 10_000.0), unfixed16(a[1], 10_000.0)];
        g.q2_ssr_steps = a[2] as i32;
        g.q2_atlas = a[3] as i32;
        g.ls = [unfixed16(l[0], 10_000.0), unfixed16(l[1], 10_000.0), unfixed16(l[2], 10_000.0)];
    }
    g
}

/// The tuning as one line of text.
pub fn rt_globals_text(g: &RtGlobals) -> String {
    let t = g.trace4;
    format!(
        "reflections: denoise {}, spatial passes {}, caps {}/{}, ramp {}, min blend {}, min alpha {}/{}, trace distance {}/{}/{}/{} m; \
         GI: screen hysteresis {}, screen weight {}, cache hysteresis {}/{}/{}, iterations {}, batch {}; local shadows {}/{}/{}",
        g.denoise,
        g.spatial,
        g.cap1,
        g.cap2,
        g.ramp,
        g.min_blend,
        g.min_alpha2[0],
        g.min_alpha2[1],
        t[0],
        t[1],
        t[2],
        t[3],
        g.screen_hyst,
        g.screen_weight,
        g.hyst[0],
        g.hyst[1],
        g.hyst[2],
        g.iters,
        g.batch,
        g.ls[0],
        g.ls[1],
        g.ls[2],
    )
}

// ---------------------------------------------------------------- 628, 629

/// The title's streaming levels event 628 carries a byte each of, in order.
pub const TEX_LEVELS: [&str; 8] = [
    "textureQuality",
    "textureStreamingQuality",
    "maxTexUpgradesPerFrame",
    "pedMaxTextureQuality",
    "pedPropMaxTextureQuality",
    "vehicleMaxTextureQuality",
    "weaponMaxTextureQuality",
    "decorationResolutionShift",
];

/// Two f32 in one word, `a` low (NaN for "not read").
pub fn pack_f32x2(a: f32, b: f32) -> u64 {
    u64::from(a.to_bits()) | u64::from(b.to_bits()) << 32
}

/// [`pack_f32x2`] back.
pub fn unpack_f32x2(w: u64) -> [f32; 2] {
    [f32::from_bits(w as u32), f32::from_bits((w >> 32) as u32)]
}

/// Event 628's payload: `[levels (a byte each, TEX_LEVELS' order),
/// scales pack_f32x2(texLodScaleGlobal, manualMipBias), bias
/// pack_f32x2(the samplers' global mip bias the title holds, its distance
/// scale against 3840x2160), pool pack_u32x2(the level pool's limit in MB,
/// the streaming viewport's width)]`.
pub fn texture_levels_payload(levels: [u8; 8], lod_global: f32, manual_bias: f32, mip_bias: f32, distance: f32, limit_mb: u64, width: u64) -> [u64; 4] {
    [
        pack_u8x8(levels),
        pack_f32x2(lod_global, manual_bias),
        pack_f32x2(mip_bias, distance),
        crate::payload::pack_u32x2(limit_mb, width),
    ]
}

/// A bucket bound in ms in 16 bits: 0 none, [`NONE16`] the open bucket
/// (over 32 s).
pub fn bound16(ms: Option<u64>) -> u64 {
    match ms {
        None => 0,
        Some(u64::MAX) => NONE16,
        Some(b) => b.min(65_534),
    }
}

/// [`bound16`] as text.
pub fn bound_text(w: u64) -> String {
    match w & 0xFFFF {
        0 => "-".into(),
        NONE16 => ">32 s".into(),
        b => format!("<{b} ms"),
    }
}

/// The time-to-sharp numbers the GPU crate's `texlate` gives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sharp {
    /// First viewed in part to shown whole: count since the start, the
    /// bucket bounds of half, 90 % and 99 % (ms; `u64::MAX` the open
    /// bucket), of them over 5 s.
    pub full: (u64, [Option<u64>; 3], u64),
    /// Upload to a sharper level shown: the same.
    pub sharper: (u64, [Option<u64>; 3], u64),
    /// Textures shown in part now, of them for more than 5 s.
    pub partly: (u64, u64),
}

/// Event 629's payload: `[full pack_u16x4(half, 90 %, 99 % bounds,
/// over 5 s), sharper the same, counts pack_u32x2(full, sharper since the
/// start), partly pack_u32x2(shown in part now, of them for more than
/// 5 s)]`.
pub fn sharp_payload(s: &Sharp) -> [u64; 4] {
    let w = |(_, b, over): (u64, [Option<u64>; 3], u64)| pack_u16x4(bound16(b[0]), bound16(b[1]), bound16(b[2]), over);
    [
        w(s.full),
        w(s.sharper),
        crate::payload::pack_u32x2(s.full.0, s.sharper.0),
        crate::payload::pack_u32x2(s.partly.0, s.partly.1),
    ]
}

// ---------------------------------------------------------------- 630, 631

/// The pager's mip hand-out sites, in event 630's order (the title's
/// residency update's branches).
pub const MIP_SITES: [&str; 5] = [
    "drop to a coarser whole set",
    "first residency, whole",
    "first residency, in place",
    "whole to whole",
    "whole to in place",
];

/// Whether a hand-out site makes a whole range (else in place).
pub const MIP_SITE_WHOLE: [bool; 5] = [true, true, false, true, false];

/// The give-back sites, in event 630's order.
pub const MIP_GIVES: [&str; 3] = ["a drop", "the old range after a swap", "a slot freed"];

/// A second of the pager's mip counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MipSecond {
    pub handed: [u64; 5],
    pub given: [u64; 3],
    /// Given back never swapped in (never the slot texture's levels).
    pub never_swapped: u64,
    /// Given back within 1 s of their hand-out, within 5 s.
    pub within_1s: u64,
    pub within_5s: u64,
    /// Ranges live now.
    pub live: u64,
}

impl MipSecond {
    pub fn handed_all(&self) -> u64 {
        self.handed.iter().sum()
    }
    pub fn given_all(&self) -> u64 {
        self.given.iter().sum()
    }
    pub fn whole(&self) -> u64 {
        self.handed.iter().zip(MIP_SITE_WHOLE).filter(|(_, w)| *w).map(|(n, _)| n).sum()
    }
}

/// Event 630's payload: `[handed pack_u16x4(sites 0-3), more
/// pack_u16x4(site 4, given by a drop, after a swap, at a slot's free),
/// fate pack_u16x4(given back never swapped in, within 1 s, within 5 s,
/// ranges live now), 0]`.
pub fn mip_payload(s: &MipSecond) -> [u64; 4] {
    let h = s.handed;
    [
        pack_u16x4(h[0], h[1], h[2], h[3]),
        pack_u16x4(h[4], s.given[0], s.given[1], s.given[2]),
        pack_u16x4(s.never_swapped, s.within_1s, s.within_5s, s.live),
        0,
    ]
}

/// [`mip_payload`] back.
pub fn mip_of(p: &[u64; 4]) -> MipSecond {
    let a = unpack_u16x4(p[0]);
    let b = unpack_u16x4(p[1]);
    let c = unpack_u16x4(p[2]);
    MipSecond { handed: [a[0], a[1], a[2], a[3], b[0]], given: [b[1], b[2], b[3]], never_swapped: c[0], within_1s: c[1], within_5s: c[2], live: c[3] }
}

/// Event 631's payload, one of a window's most handed-out texinfos:
/// `[texinfo, counts pack_u32x2(hand-outs, give-backs in the window),
/// class pack_u16x4(class key's low 16 bits, rank from 1, whole hand-outs,
/// of its give-backs never swapped in), seconds the window]`.
#[allow(clippy::too_many_arguments)]
pub fn mip_top_payload(texinfo: u64, handed: u64, given: u64, key: u64, rank: u64, whole: u64, never: u64, seconds: u64) -> [u64; 4] {
    [texinfo, crate::payload::pack_u32x2(handed, given), pack_u16x4(key & 0xFFFF, rank, whole, never), seconds]
}

// ---------------------------------------------------------------- 694-699

/// Swarm 6 D10 (2026-12-22): the Phase 5 visual options' ids and bits,
/// shared by the writers (hle `rt_tune` / `vis_options` / `heap_headroom`,
/// the app's `pool_raise`, the loader's `vis_presets`) and the detectors
/// (`detect/visopts.rs`). Every option is off by default.
pub mod vis {
    /// `MUD_RT_TUNE` modes (event 695's `mode` low byte, 694's `picks` b).
    pub const RT_STOCK: u64 = 0;
    pub const RT_REACH: u64 = 1;
    pub const RT_REFL: u64 = 2;
    pub const RT_GI: u64 = 3;
    pub const RT_CRISP: u64 = 4;
    pub const RT_NAMES: [&str; 5] = ["stock", "reach", "refl", "gi", "crisp"];

    /// `MUD_VIS_PRESET` ids (event 699's `preset`, 694's `picks` a).
    pub const PRESET_CONSOLE: u64 = 0;
    pub const PRESET_PRO: u64 = 1;
    pub const PRESET_HIGH_END: u64 = 2;
    pub const PRESET_NAMES: [&str; 3] = ["console", "pro", "high-end"];

    /// Event 694's `asked` bits.
    pub const ASK_FSR4: u64 = 1;
    pub const ASK_CAP_HEAP: u64 = 2;
    pub const ASK_CAP_BOTH: u64 = 4;
    pub const ASK_POOL_RAISE: u64 = 8;
    pub const ASK_RT_ON: u64 = 16;
    pub const ASK_PRESET: u64 = 32;

    /// Event 696's `reason`.
    pub const REFUSED_BYTES: u64 = 1;
    pub const REFUSED_NOT_STOCK: u64 = 2;
    pub const REFUSED_UNREADABLE: u64 = 3;

    /// Event 698's `clamp`.
    pub const CLAMP_NOT_ASKED: u64 = 0;
    pub const CLAMP_PLACED: u64 = 1;
    pub const CLAMP_BYTES_DIFFER: u64 = 2;
    pub const CLAMP_DETOUR_FAILED: u64 = 3;
    pub const CLAMP_REFUSED: u64 = 4;
    pub const CLAMP_NOT_OWN: u64 = 5;
    pub const CLAMP_NO_PAGER: u64 = 6;

    /// The write-combined heap sizes the title's allocator may hold (the
    /// console's two and `MUD_TITLE_CAPACITY`'s).
    pub const HEAP_SIZES: [u64; 3] = [0x8970_0000, 0x4FD0_0000, 0xF000_0000];

    /// A mode's name (`?` past the table).
    pub fn rt_name(mode: u64) -> &'static str {
        RT_NAMES.get(mode as usize).copied().unwrap_or("?")
    }

    /// A preset's name (`?` past the table).
    pub fn preset_name(id: u64) -> &'static str {
        PRESET_NAMES.get(id as usize).copied().unwrap_or("?")
    }

    /// `MUD_RT_TUNE`'s value as a mode: case-insensitive; `0`/`off`/`stock`
    /// and unknown words are stock (`None` for an unknown word, so the
    /// writer can warn).
    pub fn rt_parse(text: &str) -> Option<u64> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "0" | "off" | "stock" => Some(RT_STOCK),
            "reach" => Some(RT_REACH),
            "refl" => Some(RT_REFL),
            "gi" => Some(RT_GI),
            "crisp" => Some(RT_CRISP),
            _ => None,
        }
    }

    /// `MUD_VIS_PRESET`'s value as an id (`None`: unset or unknown).
    pub fn preset_parse(text: &str) -> Option<u64> {
        match text.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "pro" => Some(PRESET_PRO),
            "high-end" | "highend" | "high" => Some(PRESET_HIGH_END),
            _ => None,
        }
    }

    /// Event 698's `clamp` in words.
    pub fn clamp_text(clamp: u64) -> &'static str {
        match clamp {
            CLAMP_NOT_ASKED => "not asked",
            CLAMP_PLACED => "the 0x20CF700 clamp placed",
            CLAMP_BYTES_DIFFER => "left out: the clamp's bytes differ",
            CLAMP_DETOUR_FAILED => "the clamp's detour failed",
            CLAMP_REFUSED => "the raise refused (arena or RAM room)",
            CLAMP_NOT_OWN => "the pool global was not the title's own",
            CLAMP_NO_PAGER => "no pager replacement (MUD_PAGER=0)",
            _ => "unknown",
        }
    }

    /// Event 696's `reason` in words.
    pub fn refused_text(reason: u64) -> &'static str {
        match reason {
            REFUSED_BYTES => "the GI getter's bytes differ (another build)",
            REFUSED_NOT_STOCK => "the RT globals were not stock at the first read",
            REFUSED_UNREADABLE => "the RT globals could not be read",
            _ => "unknown",
        }
    }
}

/// Event 694's fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VisOptions {
    /// [`vis`]`::ASK_*` bits.
    pub asked: u64,
    /// The asked FSR version `pack_u16x4(major, minor, patch, 1)` (0: the default).
    pub fsr: u64,
    pub pool_asked_mb: u64,
    pub pool_applied_mb: u64,
    pub preset: u64,
    pub rt_mode: u64,
    pub ab_phase: u64,
}

/// Event 694's payload.
pub fn vis_options_payload(o: &VisOptions) -> [u64; 4] {
    [o.asked, o.fsr, crate::payload::pack_u32x2(o.pool_asked_mb, o.pool_applied_mb), pack_u16x4(o.preset, o.rt_mode, o.ab_phase, 0)]
}

/// [`vis_options_payload`] back.
pub fn vis_options_of(p: &[u64; 4]) -> VisOptions {
    let [pool_asked_mb, pool_applied_mb] = crate::payload::unpack_u32x2(p[2]);
    let [preset, rt_mode, ab_phase, _] = unpack_u16x4(p[3]);
    VisOptions { asked: p[0], fsr: p[1], pool_asked_mb, pool_applied_mb, preset, rt_mode, ab_phase }
}

/// Event 695's payload: `[mode + (on << 8), written, rewrites, restores]`.
pub fn rt_tune_payload(mode: u64, on: bool, written: u64, rewrites: u64, restores: u64) -> [u64; 4] {
    [(mode & 0xFF) | u64::from(on) << 8, written, rewrites, restores]
}

/// Event 695's `mode` word back: (mode, on).
pub fn rt_tune_mode_of(word: u64) -> (u64, bool) {
    (word & 0xFF, word >> 8 & 1 != 0)
}

/// Event 696's payload.
pub fn rt_tune_refused_payload(reason: u64, mismatches: u32, tier: u8, mode: u64) -> [u64; 4] {
    [reason, u64::from(mismatches), u64::from(tier), mode]
}

/// Event 697's payload (bytes).
pub fn heap_headroom_payload(size: u64, handed: u64, largest: u64, peak: u64) -> [u64; 4] {
    [size, handed, largest, peak.max(handed)]
}

/// Event 698's payload.
pub fn pool_raise_payload(own_mb: u64, target_mb: u64, clamp: u64, hits: u64, largest_pages: u64) -> [u64; 4] {
    [own_mb, target_mb, clamp, crate::payload::pack_u32x2(hits, largest_pages)]
}

/// Event 699's payload.
pub fn vis_preset_payload(preset: u64, fields: u64, overridden: u64, heap_level: u64) -> [u64; 4] {
    [preset, fields, overridden, heap_level]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_option_payloads_round_trip() {
        let o = VisOptions {
            asked: vis::ASK_FSR4 | vis::ASK_RT_ON,
            fsr: pack_u16x4(4, 1, 2, 1),
            pool_asked_mb: 12_288,
            pool_applied_mb: 6_236,
            preset: vis::PRESET_HIGH_END,
            rt_mode: vis::RT_CRISP,
            ab_phase: 0,
        };
        assert_eq!(vis_options_of(&vis_options_payload(&o)), o);
        let p = rt_tune_payload(vis::RT_REFL, true, 9, 3, 1);
        assert_eq!(rt_tune_mode_of(p[0]), (vis::RT_REFL, true));
        assert_eq!(&p[1..], &[9, 3, 1]);
        assert_eq!(rt_tune_mode_of(rt_tune_payload(vis::RT_GI, false, 0, 0, 0)[0]), (vis::RT_GI, false));
        assert_eq!(rt_tune_refused_payload(2, 0x30, 1, vis::RT_CRISP), [2, 0x30, 1, 4]);
        assert_eq!(heap_headroom_payload(0xF000_0000, 10, 4, 5)[3], 10, "the peak is never below handed");
        let p = pool_raise_payload(6_236, 12_288, vis::CLAMP_PLACED, 7, 0x7FFF);
        assert_eq!(crate::payload::unpack_u32x2(p[3]), [7, 0x7FFF]);
        assert_eq!(vis_preset_payload(1, 44, 2, 2), [1, 44, 2, 2]);
        for (w, m) in [("Crisp", Some(vis::RT_CRISP)), ("off", Some(0)), ("0", Some(0)), ("reach", Some(1)), ("GI", Some(3)), ("nope", None)] {
            assert_eq!(vis::rt_parse(w), m, "{w}");
        }
        assert_eq!(vis::preset_parse("High_End"), Some(vis::PRESET_HIGH_END));
        assert_eq!(vis::preset_parse("console"), None);
        assert_eq!((vis::rt_name(4), vis::rt_name(9), vis::preset_name(1)), ("crisp", "?", "pro"));
        assert!(vis::clamp_text(vis::CLAMP_NO_PAGER).contains("MUD_PAGER"));
    }

    #[test]
    fn a_build_stamp_round_trips() {
        let flags = build::V3 | build::AVX2 | build::FMA | build::BMI2 | lto_bits("\"fat\"");
        assert_eq!(cpu_level(flags), "x86-64-v3");
        assert_eq!(lto_name(flags), "fat LTO");
        assert_eq!(pgo_name(flags), "PGO no");
        assert_eq!(cpu_level(0), "x86-64 (plain)");
        assert_eq!(lto_bits("thin"), build::LTO_THIN);
        assert_eq!(lto_bits("false"), 0);
        let c = commit_word("15ae877e1234abcd");
        assert_eq!(commit_text(c), "15ae877e1234");
        assert_eq!(commit_word("nothex"), 0);
        assert_eq!(commit_text(0), "unknown");
        let s = system_word(Some(true), Some(true), Some(false));
        assert_eq!(system_of(s), (Some(true), Some(true), Some(false)));
        assert_eq!(system_of(system_word(None, None, None)), (None, None, None));
        let line = build_line(flags, "release", c, "0.9.0", s);
        for part in ["x86-64-v3", "fat LTO", "profile release", "PGO no", "commit 15ae877e1234", "VBS on", "HVCI on", "not Power Saver"] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }

    #[test]
    fn the_stock_check_is_the_references() {
        assert_eq!(RT_STOCK.mismatches(), 0);
        // The reference's crisp tuning: ramp, blend, alpha, trace, screen,
        // cache and rate differ; the High row and local shadows stay.
        let crisp = RtGlobals {
            ramp: 3.0,
            min_blend: 0.15,
            min_alpha2: [0.05, 0.1],
            trace4: [112.5, 225.0, 112.5, 112.5],
            screen_hyst: 0.94,
            screen_weight: 5.0,
            hyst: [0.94, 0.90, 0.90],
            batch: 12,
            ..RT_STOCK
        };
        let bad = crisp.mismatches();
        assert_eq!(rt_groups_text(bad), "SR ramp, SR min blend, SR min alpha, SR trace distance, screen probes, radiance cache, radiance cache rate");
        let w = rt_verdict_word(true, Some(RT_CONSOLE.map(|c| if c == UNKNOWN8 { 1 } else { c })), bad, 1, 1, rt::WHY_FIRST);
        let (bits, m, tier, up, why) = rt_verdict_of(w);
        assert_eq!((m, tier, up, why), (bad, 1, 1, rt::WHY_FIRST));
        assert_eq!(rt_verdict_name(bits), "tuned");
        // Stock globals at the console's levels: stock.
        let w = rt_verdict_word(true, Some([1, 0, 3, 0, 0, 0, 1, 2]), 0, 1, 1, rt::WHY_FIRST);
        assert_eq!(rt_verdict_name(rt_verdict_of(w).0), "stock");
        // Reflections raised to 3: raised.
        let w = rt_verdict_word(true, Some([1, 3, 3, 0, 0, 0, 1, 2]), 0, 1, 1, rt::WHY_CHANGE);
        assert_eq!(rt_verdict_name(rt_verdict_of(w).0), "raised");
        // The High row changed: raised, not tuned.
        let w = rt_verdict_word(true, None, 1, 1, 1, rt::WHY_CHANGE);
        assert_eq!(rt_verdict_name(rt_verdict_of(w).0), "raised");
        assert_eq!(rt_verdict_name(0), "not read");
    }

    #[test]
    fn rt_globals_survive_the_payload() {
        let g = RtGlobals { denoise: 1, spatial: 1, cap1: 4, cap2: 4, ..RT_STOCK };
        let state = rt_state_payload([1, 0, 3, 0, 0, 0, 1, 2], 0, &g);
        let tuning = rt_tuning_payload(&g);
        let back = rt_globals_of(&state, Some(&tuning));
        assert_eq!(back.mismatches() & !RT_GROUPS_ROW & !(1 << 2), 0, "{back:?}");
        assert_eq!((back.denoise, back.spatial, back.cap1, back.cap2, back.iters, back.batch), (1, 1, 4, 4, 1, 8));
        assert_eq!(back.trace4, [75.0, 150.0, 75.0, 75.0]);
        assert_eq!(unpack_u8x8(state[0]), [1, 0, 3, 0, 0, 0, 1, 2]);
        assert!(rt_globals_text(&back).contains("trace distance 75/150/75/75 m"));
        assert!(unfixed16(fixed16(f32::NAN, 1.0), 1.0).is_nan());
        assert!(rt_levels_text([1, UNKNOWN8, 0, 0, 0, 0, 1, 2]).contains("reflectionQuality=?"));
    }

    #[test]
    fn sharp_and_mip_payloads() {
        let s = Sharp { full: (40, [Some(100), Some(4000), Some(u64::MAX)], 3), sharper: (9, [None; 3], 0), partly: (12, 2) };
        let p = sharp_payload(&s);
        let f = unpack_u16x4(p[0]);
        assert_eq!((bound_text(f[0]), bound_text(f[1]), bound_text(f[2]), f[3]), ("<100 ms".into(), "<4000 ms".into(), ">32 s".into(), 3));
        assert_eq!(bound_text(unpack_u16x4(p[1])[0]), "-");
        let m = MipSecond { handed: [1, 2, 3, 4, 5], given: [6, 7, 8], never_swapped: 9, within_1s: 10, within_5s: 11, live: 12 };
        assert_eq!(mip_of(&mip_payload(&m)), m);
        assert_eq!((m.handed_all(), m.given_all(), m.whole()), (15, 21, 1 + 2 + 4));
        let [a, b] = unpack_f32x2(pack_f32x2(1.5, -0.25));
        assert_eq!((a, b), (1.5, -0.25));
    }
}
