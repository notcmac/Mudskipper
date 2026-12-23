//! Guards for the title's ray tracing, on unless `CMAC_RT_GUARDS=0`, fixes for
//! its ultra global illumination, on unless `CMAC_RT_ULTRA_FIXES=0`, and five
//! optional changes of it, each off unless asked: the "Ray tracing quality"
//! presets (`CMAC_RT_QUALITY`), the Ultra GI layer (`CMAC_RT_GI_ULTRA`), the
//! experimental layer (`CMAC_RT_EXPERIMENTAL`), full-detail reflections
//! (`CMAC_FULL_REFLECTIONS`) and the denoiser that follows DLSS Ray
//! Reconstruction (`CMAC_RR_DENOISER`). Build 1.0.2.1 only.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657,
//! GPL-3.0-or-later), `crates/larp-hle/src/rtultra.rs` ("RT Ultra: native
//! tuning and correctness guards for the title's ray-traced reflections,
//! global illumination, and local shadows", verified there against this
//! retail build), with its tests, and the hold of an ultra choice at high from
//! its `crates/larp-hle/src/settings.rs` (`clamp_gi_ultra`). That file names no
//! source of its own. The instructions that name the preset table and the
//! level in use were read from the title's code for this repository's
//! `mudskipper-loader` `rt_gi_gate.rs` (2026-12-11); they are compared here,
//! which the source does not do. The guards and Crisp were ported on
//! 2026-12-22, the rest later that day.
//!
//! The fixes for ultra and full-detail reflections are from vodka v0.9.0
//! (skuza-oss/vodka, GPL-3.0-or-later): `apps/larp/src/gi_ultra.rs` (951d032;
//! the ranges after aqu1nex, Nerr/larp-nerr f73e22b and sov87's larp-rt-ultra,
//! the grid switches found by Beer, by way of larp-more-better and
//! @freyandere) and `apps/larp/src/hooks.rs` `reflection_tiles` with
//! `crates/larp-game/src/lib.rs` `level_leftovers` (f00685b, @man4red). "The
//! source" below is LARP More Better; vodka is named. Both change the same
//! table, function and pointers, so they are one module here.
//!
//! # The guards (`CMAC_RT_GUARDS`)
//!
//! On in the source whatever its settings say ("bug fixes, never disabled").
//! Here they are on unless `CMAC_RT_GUARDS=0`; a list of names (`vectors`,
//! `upscale`, `tiles`) places those alone.
//!
//! 1. `vectors`. The ultra row of the title's global illumination presets
//!    holds five roughness and remap vectors of `[1, 1, 1, 1]`. The title
//!    divides by the difference of a vector's first two numbers
//!    (`1 / (e1 - e0)`), which for these is a division by zero: not a
//!    number, in everything computed from it. The five are written once,
//!    before the title runs, as `[1, 2, 1, 1]` (roughness) and
//!    `[0, 0.25, 0, 0]` (remap). The six vectors of the same kind the title
//!    keeps while it runs are looked at every frame and at the entry of the
//!    reflections' reset; one that is not finite, or whose first two numbers
//!    are equal and above 0.5, is written the same way.
//! 2. `upscale`. The byte that tells the reflections they are upscaled is 1
//!    in the build. While the global illumination level is below ultra it is
//!    held at 1 (written only where it differs). At ultra it is 0 with the
//!    Ultra GI layer in, as in the source, which says this removes "the 8x8
//!    blue/purple dot grid on cars/metal". Without that layer it is left as
//!    the title has it at ultra, and a line in the log says so once: the
//!    source never lets the title reach ultra without the layer, so it says
//!    nothing of what the byte should be there. While the title's reflections
//!    are in a raw mode (`crate::rrtitle::armed`) the byte is the title's
//!    patched code's and is never written.
//! 3. `tiles`. At the entry of the reflections' teardown, a tile list
//!    pointer held in two places is cleared in the first, so the teardown
//!    frees it once (the source: "to prevent double-free crashes").
//!
//! # The fixes for ultra (`CMAC_RT_ULTRA_FIXES`)
//!
//! Vodka's, on there too. They need all three guards. For a player who never
//! has the level at ultra they change nothing the title computes.
//!
//! 1. The ranges. The ultra row's three remap vectors are written as the
//!    build's own at medium (`[0.75, 1, 0.75, 0.75]`) in place of the guard's
//!    `[0, 0.25, 0, 0]` (the build's at high). `[1, 1, ...]` is a step at 1:
//!    the title's code turns it into one for the roughness vectors (it lowers
//!    the first number by 0.00001 where the two are equal) and has no such
//!    step for these three. Medium's are 0 below 0.75, high's are 1 above 0.25.
//!    With the Ultra GI layer in, whose row is high's values on the full grid,
//!    they stay high's, as in the source, which never runs ultra without it.
//! 2. The tile lists. On the full grid the reset gives the A lists' slots the
//!    B lists' objects and loses sight of their own; back on half the grid it
//!    makes both out of B's, one buffer for two lists, and the reflections
//!    break into squares. At the entry of each reset the A slots get their own
//!    objects back first; at the teardown too, which then frees each object
//!    once (the guard alone clears the slot, and the object is lost).
//! 3. The probe buffers. The title sizes them for the closest probe spacing of
//!    any level since the start (8 pixels at ultra, 32 below it) and filters
//!    all of them; seven bytes of its code make it the level's in use.
//!
//! # Full-detail reflections (`CMAC_FULL_REFLECTIONS=1`)
//!
//! Vodka's. The title traces the reflections of three kinds of surface on half
//! the grid at low, medium and high, and for every pixel at ultra. Here every
//! level has ultra's grid, and nothing else of ultra. The rows are written at
//! each reset, before it reads them, unless the title's reflections are raw
//! (`crate::rrtitle` patches the same bytes). Beside the grid the upscale byte
//! is 0, as the source has it wherever it has this grid; vodka leaves it at 1,
//! so the title upscales what is already full size: `CMAC_FULL_REFLECTIONS=grid`
//! is that form. [`full_grid_asked`] is for the translator, whose fixes for the
//! title's full-grid shaders are needed with it.
//!
//! # Ray tracing quality (`CMAC_RT_QUALITY`)
//!
//! The source's `LARP_RT_ULTRA`, its values and their meaning: `crisp` (the
//! reflection denoiser on with two spatial passes, reflections traced 1.5
//! times as far, a faster response of the global illumination), `auto` (the
//! same as `crisp`), `max` (its older, stronger tuning: 3 times as far, one
//! spatial pass, three passes of the radiance cache), `raw` and `rr` (the
//! title's reflection denoisers off: the noise is left to DLSS Ray
//! Reconstruction). Eighteen of the title's own tuning values are written
//! every frame (only where they differ). Unlike the source, `crisp` and `auto`
//! are written only while DLSS Ray Reconstruction cleans the picture, and the
//! title's own values are put back when it does not (2026-12-23): they take two
//! of the title's four cleaning passes away, which leaves its reflections
//! grainier where nothing else cleans them. The source's presets have the two
//! together or neither. `off`, the default, writes nothing;
//! `stock` and `keep` are off too and also keep `CMAC_RR_DENOISER` out.
//! Read once at the start.
//!
//! # `CMAC_RR_DENOISER`
//!
//! With no preset asked, `light` or `raw` tunes the reflections only while
//! DLSS Ray Reconstruction cleans the picture, and puts the title's own values
//! back when it does not (a run of frames upscaled by DLSS alone). `stock`, the
//! default, changes nothing.
//!
//! # The Ultra GI layer (`CMAC_RT_GI_ULTRA=1`)
//!
//! For a player who has the title's global illumination at ultra: the ultra
//! row's screen probes go from every 8 pixels to every 32
//! (`CMAC_RT_Q3_PROBES=32`, `16` or `8`), its three reflection caps from 16 to
//! 2 (1, 1 and 0 where the reflection denoiser is off), its radiance probe
//! atlas from 32 to 16 (`CMAC_RT_PROBE_ATLAS_32=1` leaves 32, which the source
//! warns "breaks interior mirror reflections (render phase 43 neon pink/blue
//! blowout)"), the probe clamp follows the spacing, and the upscale byte is 0
//! at ultra. The row is written once and again at each reset of the
//! reflections. The byte is also written at the entry of the reflections'
//! frame update, as the title's time of day update sets it back to 1 in
//! between. The layer does not raise the level: that is the title's own
//! setting. It needs all three guards.
//!
//! # The experimental layer (`CMAC_RT_EXPERIMENTAL=1`)
//!
//! The high row's reflection steps from 24 to 32 (and with
//! `CMAC_RT_PROBE_ATLAS_32=1` its probe atlas from 16 to 32), and the Ultra GI
//! layer as well.
//!
//! # The hold of ultra at high (`CMAC_RT_GI_ULTRA_HOLD=1`)
//!
//! The source's settings hold an ultra choice of the global illumination at
//! high unless its Ultra GI layer is asked for by its own switch and is in.
//! Here that is off unless asked (`gi_ultra_held` in `crate::settings`, which
//! asks [`gi_ultra_requested`] and [`q3_ready`]): a level the player chose is
//! not lowered by itself.
//!
//! # What is read and written, and when
//!
//! Everything is title memory inside its image; nothing here makes a shader
//! or a pipeline, and no file is written.
//!
//! - Once, before any title thread runs: the checks below (reads only), the
//!   jumps at the entries of the reset and the teardown, the five vectors of
//!   the ultra row; with the fixes for ultra three of those again and seven
//!   bytes of code; with the Ultra GI layer the jump at the frame update's
//!   entry and the ultra row (that jump with full-detail reflections too);
//!   with the experimental one the high row.
//! - Every frame, on the title's update thread (`crate::settings::asking`;
//!   a thread of ours four times a second where that is not hooked): the six
//!   live vectors (and the five of the row, where its page can be written),
//!   the level and the upscale byte, and a preset's eighteen values.
//! - On the title's thread that resets, updates or tears down its
//!   reflections: the same vectors and byte (and the ultra row, the grid of
//!   the three rows below it, the six tile pointers) at the reset, the byte at
//!   the frame update, the six tile pointers at the teardown.
//!
//! # The checks
//!
//! As `crate::weather` does. The exe's BLAKE3 must be the retail build's;
//! on another build nothing is read. Then, before anything is written:
//!
//! - the preset table and the level are compared with the operands of the
//!   title's instructions that use them (the preset getter, the reflection
//!   pass and its barriers), the getter with its first bytes, and the high
//!   and ultra rows with their feature bytes;
//! - the five vectors of the ultra row must be `[1, 1, 1, 1]` to the bit;
//! - the hooked functions must start with the source's bytes;
//! - the tuning values around the upscale byte and the live roughness
//!   vectors must be the build's (the values the source compares before it
//!   tunes), the byte 1 and the level 0 to 3;
//! - the six live vectors must hold ordinary numbers, the twelve tile
//!   pointers nothing yet, and every place written later must be writable;
//! - for a preset, the experimental layer and `CMAC_RR_DENOISER`, every value
//!   the source compares, and the six it writes without comparing them: the
//!   last two trace distances, the denoiser's switch, the spatial passes and
//!   the two caps (their build values are from a start of 2026-12-22, whose
//!   log line said them: 1, 4, 16 and 16);
//! - for the Ultra GI layer, every value of the ultra row it replaces, and
//!   the upscale byte's address against the title's own store of it;
//! - for the fixes for ultra, the tile pointers against the reset's own
//!   instructions that share them, the probe clamp against its read, the
//!   seven bytes, and medium's vectors;
//! - for full-detail reflections, the grid of all four rows, and the upscale
//!   byte as for the layer.
//!
//! One difference places nothing of what was asked: one line in the log
//! either way. The guards and the layer compare no instruction for the six
//! live vectors, the tile pointers, the ultra row's probe and cap fields and
//! the probe clamp: there the address stands on the source and the value found
//! there. (Read in the build's image on 2026-12-22, all of them are what the
//! source says: the reset, 0x1eed68d to 0x1eed73e, copies the row to them.)
//!
//! # Raw reflections
//!
//! [`SPATIAL`], [`title_decision`], [`title_switches_armed`] and
//! [`spatial_stub`] serve `crate::rrtitle` (the source's "Beer RR"): the
//! reflections' spatial pass count has two writers there, the title's reset
//! and this module's presets, and one lock between them. While that is not
//! armed no lock is taken and none of it is touched.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize,Ordering::{Acquire, Relaxed, Release, SeqCst}};
use std::time::Duration;

use cmac_loader::callhook::{self, Regs};

/// The retail build these offsets are for (1.0.2.1, the BLAKE3 of the exe).
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// The global illumination presets: four rows of 0x100 bytes, low to ultra.
const TABLE: usize = 0x6b4_d760;
const ROW: usize = 0x100;
/// The high and the ultra row (the source's `Q2` and `Q3`).
const Q2: usize = TABLE + 2 * ROW;
const Q3: usize = TABLE + 3 * ROW;
/// Bytes +0xbc..+0xc2 of the high and of the ultra row, as the build has them
/// (`rt_gi_gate.rs`: three feature bytes, the views' mask, the vehicles' byte).
const ROW_FEATURES: usize = 0xbc;
const ROW_FEATURE_BYTES: [u8; 7] = [1, 1, 1, 1, 1, 0, 1];
/// The ultra row's roughness and remap vectors (`[f32; 4]`): `[1, 1, 1, 1]`
/// each in the build.
const Q3_ROUGH: [usize; 2] = [Q3 + 0x60, Q3 + 0x70];
const Q3_REMAP: [usize; 3] = [Q3 + 0x80, Q3 + 0x90, Q3 + 0xa0];
/// The vectors of the same kind the title keeps while it runs.
const LIVE_ROUGH: [usize; 3] = [0x6b4_df70, 0x6b4_df80, 0x6b4_df90];
const LIVE_REMAP: [usize; 3] = [0x876_e160, 0x876_e170, 0x876_e180];
/// The global illumination level in use (`i32`; the getter takes it as 0 to 3).
const GI_TIER: usize = 0x6b4_def4;
/// A byte: the reflections are upscaled (1 in the build).
const SR_UPSCALE: usize = 0x6b4_df58;
/// The title's own store of that byte, `seta [SR_UPSCALE]` (the source's
/// `rrtitle.rs`, its site `upscale_store`).
const UPSCALE_STORE: Use = (0x15e_b674, 7, 3, &[0x0f, 0x97, 0x05], SR_UPSCALE, "the title's store of the upscale switch");
// What the Ultra GI layer changes of the ultra row, as the source names it:
// the screen probes' spacing in pixels, multiplier and scale, the three
// reflection caps; and what a probe's spacing is clamped to.
const Q3_PROBE_SPACING: usize = Q3;
const Q3_PROBE_MULT: usize = Q3 + 0x04;
const Q3_PROBE_SCALE: usize = Q3 + 0x0c;
const Q3_CAPS: [usize; 3] = [Q3 + 0x2c, Q3 + 0x30, Q3 + 0x38];
const PROBE_CLAMP: usize = 0x6b4_dc88;
/// In a row: for each of the title's three kinds of reflecting surface, by how
/// many halvings of the screen its reflections are traced (`i32`): 1 each at
/// low, medium and high, 0 at ultra.
const ROW_GRID: usize = 0x20;
type Grid = [i32; 3];
const HALF_GRID: Grid = [1; 3];
const FULL_GRID: Grid = [0; 3];
/// In a row: the reflections' screen space steps, and the radiance probe atlas.
const ROW_STEPS: usize = 0x40;
const ROW_ATLAS: usize = 0xf0;
/// The reflections' tile lists: three pointers each, kept twice (A and B).
/// The reset makes B's always, and A's only on half the grid; on the full
/// grid it writes B's pointers over A's.
const TILE_BUF_A: usize = 0x876_e640;
const TILE_VIEW_A: usize = 0x876_e660;
const TILE_BUF_B: usize = 0x876_e680;
const TILE_VIEW_B: usize = 0x876_e6a0;
const TILE_PAIRS: [(usize, usize); 2] = [(TILE_BUF_A, TILE_BUF_B), (TILE_VIEW_A, TILE_VIEW_B)];
const TILE_SLOTS: usize = 3;
/// The reset's own instructions that write B's pointers over A's.
const SHARE_USES: [Use; 4] = [
    (0x1ee_ce61, 7, 3, &[0x48, 0x8d, 0x05], TILE_BUF_B, "the reset's sharing of the tile lists"),
    (0x1ee_ce68, 7, 3, &[0x48, 0x8d, 0x0d], TILE_BUF_A, "the reset's sharing of the tile lists"),
    (0x1ee_ce6f, 7, 3, &[0x48, 0x8d, 0x35], TILE_VIEW_A, "the reset's sharing of the tile views"),
    (0x1ee_ce8a, 7, 3, &[0x48, 0x8d, 0x05], TILE_VIEW_B, "the reset's sharing of the tile views"),
];
/// The title sizes its screen probes' buffers for the smaller of the level's
/// spacing and [`PROBE_CLAMP`], and keeps that as the new clamp: `cmp r15d,
/// esi ; cmovae r15d, esi`. Vodka's patch: `mov r15d, esi`, the level's alone.
const PROBE_SIZE: usize = 0x1ee_805e;
const PROBE_SIZE_CODE: [u8; 7] = [0x41, 0x39, 0xf7, 0x44, 0x0f, 0x43, 0xfe];
const PROBE_SIZE_PATCH: [u8; 7] = [0x41, 0x89, 0xf7, 0x0f, 0x1f, 0x40, 0x00];
const PROBE_CLAMP_USE: Use = (0x1ee_803f, 7, 3, &[0x44, 0x8b, 0x3d], PROBE_CLAMP, "the probe buffers' read of the clamp");

/// The reflections' reset: push rbp ; push r15 ; push r14 ; push r13.
const SR_RESET: usize = 0x1ee_a9e0;
const SR_RESET_ENTRY: [u8; 7] = [0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// The reflections' teardown: push r15 ; push r14 ; push r13 ; push r12 ;
/// push rsi ; push rdi ; push rbp ; push rbx ; sub rsp, 0x28.
const SR_DESTROY: usize = 0x358_d170;
const SR_DESTROY_ENTRY: [u8; 16] =
    [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28];
/// The reflections' frame update: push rsi ; push rbx ; sub rsp, 0x28.
const SR_FRAME_UPDATE: usize = 0x22_aee0;
const SR_FRAME_UPDATE_ENTRY: [u8; 6] = [0x56, 0x53, 0x48, 0x83, 0xec, 0x28];
/// The preset getter: cmp ecx, 3 ; mov eax, 3 ; cmovl eax, ecx ; mov ecx, eax ;
/// sar ecx, 1fh ; andn ecx, ecx, eax ; then lea rax, [the table].
const GETTER: usize = 0x545_1e10;
const GETTER_ENTRY: [u8; 21] = [
    0x83, 0xf9, 0x03, 0xb8, 0x03, 0x00, 0x00, 0x00, 0x0f, 0x4c, 0xc1, 0x89, 0xc1, 0xc1, 0xf9, 0x1f, 0xc4, 0xe2, 0x70, 0xf2,
    0xc8,
];

// The reflections' tuning values (the source's names).
const SR_MIN_ALPHA2: usize = 0x6b4_df00;
const SR_CAP1: usize = 0x6b4_df18;
const SR_CAP2: usize = 0x6b4_df1c;
const SR_DENOISE: usize = 0x6b4_df28;
const SR_MIN_BLEND: usize = 0x6b4_df40;
const SR_RAMP: usize = 0x6b4_df48;
const SR_TRACE4: usize = 0x6b4_e010;
const SR_SPATIAL: usize = 0x6b4_e030;
// The global illumination's.
const GI_SCREEN_WEIGHT: usize = 0x6b4_dc94;
const GI_SCREEN_HYST: usize = 0x6b4_dc98;
const GI_HYST1: usize = 0x6b4_dd94;
const GI_HYST2: usize = 0x6b4_dd9c;
const GI_ITERS: usize = 0x6b4_de20;
const GI_BATCH: usize = 0x6b4_de24;
const GI_HYST3: usize = 0x6b4_de28;
// The local shadows'.
const LS_BLEND: usize = 0x6b5_31dc;
const LS_BASE1: usize = 0x6b5_321c;
const LS_BASE2: usize = 0x6b5_3224;

const STOCK_MIN_ALPHA2: [f32; 2] = [0.025, 0.05];
const STOCK_TRACE4: [f32; 4] = [75.0, 150.0, 75.0, 75.0];
const STOCK_LS: [f32; 3] = [1.0, 0.25, 0.75];
/// What a degenerate roughness and a degenerate remap vector are written as.
const SAFE_ROUGH: [f32; 4] = [1.0, 2.0, 1.0, 1.0];
const SAFE_REMAP: [f32; 4] = [0.0, 0.25, 0.0, 0.0];
/// Vodka's for the ultra row's remap vectors: the build's own at medium.
const MEDIUM_REMAP: [f32; 4] = [0.75, 1.0, 0.75, 0.75];

/// The source's tuning values of a preset.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tune {
    denoise: bool,
    spatial: i32,
    cap: i32,
    ramp: f32,
    min_blend: f32,
    min_alpha_scale: f32,
    trace_scale: f32,
    screen_hyst: f32,
    screen_weight: f32,
    hyst: [f32; 3],
    iters: i32,
    batch: u32,
    ls: [f32; 3],
}

/// The source's `CRISP` ("2-pass reflection denoiser, 1.5x trace distance,
/// faster GI response").
const CRISP: Tune = Tune {
    denoise: true,
    spatial: 2,
    cap: 2,
    ramp: 3.0,
    min_blend: 0.15,
    min_alpha_scale: 2.0,
    trace_scale: 1.5,
    screen_hyst: 0.94,
    screen_weight: 5.0,
    hyst: [0.94, 0.90, 0.90],
    iters: 1,
    batch: 12,
    ls: STOCK_LS,
};

/// The source's `MAX` ("1.x aggressive tuning preset").
const MAX: Tune = Tune {
    denoise: true,
    spatial: 1,
    cap: 1,
    ramp: 2.0,
    min_blend: 0.25,
    min_alpha_scale: 3.0,
    trace_scale: 3.0,
    screen_hyst: 0.86,
    screen_weight: 3.5,
    hyst: [0.90, 0.82, 0.85],
    iters: 3,
    batch: 24,
    ls: [0.88, 0.35, 0.82],
};

/// The source's `RAW` ("reflection denoisers disabled, 1 sample straight to
/// upscaler/RR").
const RAW: Tune = Tune {
    denoise: false,
    spatial: 0,
    cap: 1,
    ramp: 1.5,
    min_blend: 0.30,
    min_alpha_scale: 4.0,
    trace_scale: 1.5,
    screen_hyst: 0.94,
    screen_weight: 5.0,
    hyst: [0.94, 0.90, 0.90],
    iters: 1,
    batch: 12,
    ls: STOCK_LS,
};

/// The source's `RR_LIGHT`: a short reflection history over the build's own
/// global illumination and local shadows (`CMAC_RR_DENOISER=light`).
const RR_LIGHT: Tune = Tune {
    denoise: true,
    spatial: 1,
    cap: 1,
    ramp: 2.0,
    min_blend: 0.25,
    min_alpha_scale: 3.0,
    trace_scale: 1.0,
    screen_hyst: 0.995,
    screen_weight: 8.0,
    hyst: [0.995, 0.95, 0.95],
    iters: 1,
    batch: 8,
    ls: STOCK_LS,
};

/// The preset `CMAC_RT_QUALITY` asks for (the source's modes 0 to 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Preset {
    #[default]
    Off,
    Crisp,
    Max,
    /// `raw` and `rr`: one preset in the source too.
    Raw,
    /// The source's `auto`: Crisp.
    Auto,
}

/// The tuning written now, in the numbers [`WROTE`] keeps (0: none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Which {
    Crisp = 1,
    Max = 2,
    Raw = 3,
    RrLight = 4,
}

impl Preset {
    const ALL: [Preset; 5] = [Preset::Off, Preset::Crisp, Preset::Max, Preset::Raw, Preset::Auto];

    fn tune(self) -> Option<(Which, Tune)> {
        match self {
            Preset::Off => None,
            Preset::Crisp | Preset::Auto => Some((Which::Crisp, CRISP)),
            Preset::Max => Some((Which::Max, MAX)),
            Preset::Raw => Some((Which::Raw, RAW)),
        }
    }
}

/// What `CMAC_RR_DENOISER` asks for while DLSS Ray Reconstruction denoises
/// and no preset is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum RrDenoiser {
    #[default]
    Stock,
    Light,
    Raw,
}

/// The ultra row's screen probes in the Ultra GI layer: every so many pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Probes {
    /// The source's default.
    #[default]
    Every32,
    Every16,
    /// The build's own spacing.
    Every8,
}

impl Probes {
    /// Their spacing, multiplier and scale (the source's `q3_probes`).
    fn row(self) -> (i32, i32, f32) {
        match self {
            Probes::Every32 => (32, 4, 2.0),
            Probes::Every16 => (16, 2, 2.0),
            Probes::Every8 => (8, 1, 4.0),
        }
    }
}

/// What `CMAC_FULL_REFLECTIONS` asks for at every global illumination level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum FullGrid {
    #[default]
    Off,
    /// The full grid, and the upscale byte 0 with it.
    On,
    /// `grid`: the full grid alone, as vodka has it.
    GridOnly,
}

/// Everything asked beside the guards, read once at the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Asked {
    preset: Preset,
    /// `CMAC_RT_QUALITY` says something other than off: also `stock` or `keep`,
    /// which ask for no preset and keep [`RrDenoiser`] out.
    explicit: bool,
    rr: RrDenoiser,
    gi_ultra: bool,
    experimental: bool,
    probes: Probes,
    atlas_32: bool,
    full: FullGrid,
}

/// The guards `CMAC_RT_GUARDS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Guards {
    vectors: bool,
    upscale: bool,
    tiles: bool,
}

impl Guards {
    const ALL: Guards = Guards { vectors: true, upscale: true, tiles: true };
    const NONE: Guards = Guards { vectors: false, upscale: false, tiles: false };

    fn any(self) -> bool {
        self.vectors || self.upscale || self.tiles
    }
}

/// `CMAC_RT_GUARDS`: unset, blank, `1`, `on` or `all` is all three; `0`,
/// `off`, `false`, `no` or `none` is none; a list of `vectors`, `upscale`
/// and `tiles` (parted by commas, spaces or `+`) is those alone. The words
/// that are none of these come back to be said; a value with no guard's
/// name in it leaves all three on.
fn guards_asked(value: Option<&str>) -> (Guards, Vec<String>) {
    let value = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    match value.as_str() {
        "" | "1" | "on" | "true" | "yes" | "all" => return (Guards::ALL, Vec::new()),
        "0" | "off" | "false" | "no" | "none" => return (Guards::NONE, Vec::new()),
        _ => {}
    }
    let mut asked = Guards::NONE;
    let mut unknown = Vec::new();
    for word in value.split([',', ' ', '+', ';']).filter(|w| !w.is_empty()) {
        match word {
            "vectors" => asked.vectors = true,
            "upscale" => asked.upscale = true,
            "tiles" => asked.tiles = true,
            other => unknown.push(other.to_owned()),
        }
    }
    (if asked.any() { asked } else { Guards::ALL }, unknown)
}

/// A switch's words: `1`, `on`, `true` or `yes` is on; unset, blank, `0`,
/// `off`, `false`, `no`, and the source's `default` and `auto`, is off;
/// anything else is off too and comes back to be said.
fn switch_asked(value: Option<&str>) -> Result<bool, String> {
    let value = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    match value.as_str() {
        "1" | "on" | "true" | "yes" => Ok(true),
        "" | "0" | "off" | "false" | "no" | "default" | "auto" => Ok(false),
        other => Err(other.to_owned()),
    }
}

/// `CMAC_RT_QUALITY`: the preset, and whether the switch says something other
/// than off ([`Asked::explicit`]; the source's `parse_mode` and
/// `explicit_env_set`). A word that is none of these comes back to be said.
fn quality_asked(value: Option<&str>) -> Result<(Preset, bool), String> {
    let value = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    match value.as_str() {
        "" | "off" | "0" | "false" | "no" => Ok((Preset::Off, false)),
        "stock" | "keep" => Ok((Preset::Off, true)),
        "auto" => Ok((Preset::Auto, true)),
        "crisp" => Ok((Preset::Crisp, true)),
        "max" => Ok((Preset::Max, true)),
        "raw" | "rr" => Ok((Preset::Raw, true)),
        other => Err(other.to_owned()),
    }
}

/// `CMAC_RR_DENOISER`: `light` or `raw`; anything else is `stock` (the
/// source's `parse_rr_denoiser`), and a word that is none of the three comes
/// back to be said.
fn rr_denoiser_asked(value: Option<&str>) -> Result<RrDenoiser, String> {
    let value = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    match value.as_str() {
        "light" => Ok(RrDenoiser::Light),
        "raw" => Ok(RrDenoiser::Raw),
        "" | "stock" | "off" | "0" => Ok(RrDenoiser::Stock),
        other => Err(other.to_owned()),
    }
}

/// `CMAC_RT_Q3_PROBES`: `32` (also unset), `16` or `8`.
fn probes_asked(value: Option<&str>) -> Result<Probes, String> {
    match value.map(str::trim).unwrap_or_default() {
        "" | "32" => Ok(Probes::Every32),
        "16" => Ok(Probes::Every16),
        "8" => Ok(Probes::Every8),
        other => Err(other.to_owned()),
    }
}

/// `CMAC_FULL_REFLECTIONS`: a switch's words, or `grid`.
fn full_asked(value: Option<&str>) -> Result<FullGrid, String> {
    if value.is_some_and(|v| v.trim().eq_ignore_ascii_case("grid")) {
        return Ok(FullGrid::GridOnly);
    }
    switch_asked(value).map(|on| if on { FullGrid::On } else { FullGrid::Off })
}

/// `CMAC_RT_ULTRA_FIXES`: on unless `0`, `off`, `false`, `no` or `none`; a
/// word that is no switch's leaves them on and comes back to be said.
fn fixes_asked(value: Option<&str>) -> (bool, Option<String>) {
    match value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default().as_str() {
        "" | "1" | "on" | "true" | "yes" | "all" => (true, None),
        "0" | "off" | "false" | "no" | "none" => (false, None),
        other => (true, Some(other.to_owned())),
    }
}

impl Asked {
    /// Reads the switches by `var`; each word not understood goes to `say`
    /// with its switch, what that expects and what it is left at.
    fn read(var: impl Fn(&str) -> Option<String>, mut say: impl FnMut(String)) -> Asked {
        let mut told = |name: &str, word: String, expected: &str| say(format!("{name}={word}: expected {expected}"));
        let mut asked = Asked::default();
        match quality_asked(var("CMAC_RT_QUALITY").as_deref()) {
            Ok((preset, explicit)) => (asked.preset, asked.explicit) = (preset, explicit),
            Err(word) => {
                // As in the source: a word that is none is no preset, and is a word
                // other than off, so it keeps `CMAC_RR_DENOISER` out.
                asked.explicit = true;
                told("CMAC_RT_QUALITY", word, "auto, crisp, max, raw, rr, stock, keep or off; left off");
            }
        }
        asked.rr = rr_denoiser_asked(var("CMAC_RR_DENOISER").as_deref()).unwrap_or_else(|word| {
            told("CMAC_RR_DENOISER", word, "stock, light or raw; left at stock");
            RrDenoiser::Stock
        });
        asked.probes = probes_asked(var("CMAC_RT_Q3_PROBES").as_deref()).unwrap_or_else(|word| {
            told("CMAC_RT_Q3_PROBES", word, "32, 16 or 8; left at 32");
            Probes::Every32
        });
        asked.full = full_asked(var("CMAC_FULL_REFLECTIONS").as_deref()).unwrap_or_else(|word| {
            told("CMAC_FULL_REFLECTIONS", word, "1, grid or 0; left off");
            FullGrid::Off
        });
        for (name, flag) in [
            ("CMAC_RT_GI_ULTRA", &mut asked.gi_ultra),
            ("CMAC_RT_EXPERIMENTAL", &mut asked.experimental),
            ("CMAC_RT_PROBE_ATLAS_32", &mut asked.atlas_32),
        ] {
            *flag = switch_asked(var(name).as_deref()).unwrap_or_else(|word| {
                told(name, word, "1 or 0; left off");
                false
            });
        }
        asked
    }

    /// The tuning to write now (the source's `effective_tune`): a preset
    /// whenever one is asked, Crisp only while Ray Reconstruction denoises (ours,
    /// 2026-12-23, the module's notes); with none and nothing said against it, what
    /// `CMAC_RR_DENOISER` asks for while Ray Reconstruction denoises.
    fn tune(self, rr_denoising: bool) -> Option<(Which, Tune)> {
        match self.preset {
            Preset::Off => {}
            Preset::Crisp | Preset::Auto if !rr_denoising => return None,
            preset => return preset.tune(),
        }
        if self.explicit || !rr_denoising {
            return None;
        }
        match self.rr {
            RrDenoiser::Stock => None,
            RrDenoiser::Light => Some((Which::RrLight, RR_LIGHT)),
            RrDenoiser::Raw => Some((Which::Raw, RAW)),
        }
    }

    /// Whether anything asked can ever write a tuning value.
    fn tunes(self) -> bool {
        self.preset != Preset::Off || (!self.explicit && self.rr != RrDenoiser::Stock)
    }

    /// Whether the title's reflection denoiser runs with what is written now
    /// (the source's `denoise_tuned`).
    fn denoises(self, rr_denoising: bool) -> bool {
        self.tune(rr_denoising).is_none_or(|(_, t)| t.denoise)
    }

    /// For the hooks, which take nothing: as one number ([`ASKED`]).
    fn bits(self) -> u32 {
        let preset = Preset::ALL.iter().position(|p| *p == self.preset).unwrap_or(0) as u32;
        preset
            | u32::from(self.explicit) << 3
            | (self.rr as u32) << 4
            | (self.probes as u32) << 6
            | u32::from(self.atlas_32) << 8
            | u32::from(self.gi_ultra) << 9
            | u32::from(self.experimental) << 10
            | (self.full as u32) << 11
    }

    fn of(bits: u32) -> Asked {
        Asked {
            preset: Preset::ALL.get((bits & 7) as usize).copied().unwrap_or_default(),
            explicit: bits & 1 << 3 != 0,
            rr: [RrDenoiser::Stock, RrDenoiser::Light, RrDenoiser::Raw, RrDenoiser::Stock][(bits >> 4 & 3) as usize],
            probes: [Probes::Every32, Probes::Every16, Probes::Every8, Probes::Every32][(bits >> 6 & 3) as usize],
            atlas_32: bits & 1 << 8 != 0,
            gi_ultra: bits & 1 << 9 != 0,
            experimental: bits & 1 << 10 != 0,
            full: [FullGrid::Off, FullGrid::On, FullGrid::GridOnly, FullGrid::Off][(bits >> 11 & 3) as usize],
        }
    }
}

fn at<T>(base: usize, rva: usize) -> *mut T {
    (base + rva) as *mut T
}

/// # Safety
/// `base` is the title's image and `rva` a value of `T` in it.
unsafe fn read<T: Copy>(base: usize, rva: usize) -> T {
    // SAFETY: the caller's.
    unsafe { at::<T>(base, rva).read_volatile() }
}

/// Writes `v` where the value there differs; whether it wrote.
///
/// # Safety
/// As [`read`], and the value may be written.
unsafe fn write<T: Copy + PartialEq>(base: usize, rva: usize, v: T) -> bool {
    // SAFETY: the caller's.
    unsafe {
        let p = at::<T>(base, rva);
        if p.read_volatile() != v {
            p.write_volatile(v);
            true
        } else {
            false
        }
    }
}

/// The source's test of a vector: a number that is not finite, or the first
/// two equal (the division by their difference) and above 0.5.
fn degenerate(v: [f32; 4]) -> bool {
    v.iter().any(|value| !value.is_finite()) || ((v[1] - v[0]).abs() < 1e-4 && v[0] > 0.5)
}

/// A number a tuning vector may hold before the title runs: zero, or one
/// that is finite and neither tiny nor huge. Whole numbers and pointers
/// read as `f32` are tiny or not numbers at all.
fn ordinary(x: f32) -> bool {
    x == 0.0 || (x.is_finite() && (1e-6..=1e6).contains(&x.abs()))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

fn vector_bytes(v: [f32; 4]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, x) in v.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_le_bytes());
    }
    out
}

/// The image the checks read: `size` bytes at `base`.
#[derive(Clone, Copy)]
struct Image {
    base: usize,
    size: usize,
}

impl Image {
    /// A value of the image; an error past its end.
    ///
    /// # Safety
    /// The image is mapped and readable at `rva`.
    unsafe fn get<T: Copy>(self, rva: usize) -> Result<T, String> {
        match rva.checked_add(size_of::<T>()) {
            // SAFETY: inside the mapped image (checked against its size).
            Some(end) if end <= self.size => Ok(unsafe { at::<T>(self.base, rva).read_unaligned() }),
            _ => Err(format!("title+{rva:#x} is past the image's end")),
        }
    }

    /// `len` bytes of the image; `None` past its end.
    ///
    /// # Safety
    /// As [`Image::get`]; the slice is not kept past the check that asks.
    unsafe fn bytes<'a>(self, rva: usize, len: usize) -> Option<&'a [u8]> {
        // SAFETY: inside the mapped image (checked against its size).
        (rva.checked_add(len)? <= self.size).then(|| unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) })
    }

    /// Whether `len` bytes at `rva` may be written as the kernel answers now.
    ///
    /// # Safety
    /// As [`Image::get`].
    unsafe fn writable(self, rva: usize, len: usize, what: &str) -> Result<(), String> {
        // SAFETY: the title's image, which stays mapped; asked before the title runs.
        if rva.checked_add(len).is_some_and(|end| end <= self.size) && unsafe { crate::memcheck::writable(self.base + rva, len) } {
            Ok(())
        } else {
            Err(format!("{what} at title+{rva:#x} cannot be written"))
        }
    }
}

/// An instruction of the title that uses one of the addresses above: where
/// it is, its length, where its 32-bit displacement starts, its first
/// bytes, what the displacement must reach, and what it is.
type Use = (usize, usize, usize, &'static [u8], usize, &'static str);

const USES: [Use; 5] = [
    (GETTER + 21, 7, 3, &[0x48, 0x8d, 0x05], TABLE, "the preset getter's table"),
    (0x359_9017, 6, 2, &[0x8b, 0x0d], GI_TIER, "the reflection pass's level read"),
    (0x359_901d, 5, 1, &[0xe8], GETTER, "the reflection pass's preset call"),
    (0xa5_2dbf, 6, 2, &[0x8b, 0x0d], GI_TIER, "the pass barriers' level read"),
    (0xa5_2dc5, 5, 1, &[0xe8], GETTER, "the pass barriers' preset call"),
];

/// One instruction of the title that uses an address reaches that address.
///
/// # Safety
/// `img` is the mapped title image.
unsafe fn use_check(img: Image, &(at, len, disp, op, want, what): &Use) -> Result<(), String> {
    // SAFETY: the caller's image.
    let got = unsafe { img.bytes(at, len) }.filter(|b| b.starts_with(op)).map(|b| {
        let d = i32::from_le_bytes([b[disp], b[disp + 1], b[disp + 2], b[disp + 3]]);
        (at as i64 + len as i64 + i64::from(d)) as usize
    });
    if got == Some(want) {
        Ok(())
    } else {
        Err(format!("{what} at title+{at:#x} does not reach title+{want:#x} ({got:x?})"))
    }
}

/// The preset table and the level, checked against the instructions of the
/// title that use them, the getter against its first bytes, and the high
/// and ultra rows against their feature bytes.
///
/// # Safety
/// `img` is the mapped title image.
unsafe fn table_checks(img: Image) -> Result<(), String> {
    for site in &USES {
        // SAFETY: the caller's image.
        unsafe { use_check(img, site) }?;
    }
    // SAFETY: the caller's image.
    if unsafe { img.bytes(GETTER, GETTER_ENTRY.len()) } != Some(&GETTER_ENTRY[..]) {
        return Err(format!("the preset getter at title+{GETTER:#x} does not start as expected"));
    }
    for (row, name) in [(Q2, "high"), (Q3, "ultra")] {
        let at = row + ROW_FEATURES;
        // SAFETY: the caller's image.
        let got = unsafe { img.bytes(at, ROW_FEATURE_BYTES.len()) };
        if got != Some(&ROW_FEATURE_BYTES[..]) {
            return Err(format!("the {name} preset's bytes at title+{at:#x} are {got:02x?}, not the build's {ROW_FEATURE_BYTES:02x?}"));
        }
    }
    Ok(())
}

/// A value the build has at an address.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Want {
    F(f32),
    I(i32),
}

/// The tuning values around the upscale byte and the live roughness
/// vectors, as the build has them (the source's `stock_mismatches`).
const SR_BLOCK: [(usize, Want, &str); 4] = [
    (SR_MIN_ALPHA2, Want::F(STOCK_MIN_ALPHA2[0]), "the reflections' least alpha"),
    (SR_MIN_ALPHA2 + 4, Want::F(STOCK_MIN_ALPHA2[1]), "the reflections' second least alpha"),
    (SR_MIN_BLEND, Want::F(0.05), "the reflections' least blend"),
    (SR_RAMP, Want::F(8.0), "the reflections' ramp"),
];

/// The rest of what a preset or the experimental layer writes over or scales,
/// as the build has it: the source's `stock_mismatches`, and what the source
/// writes without comparing it: the last two trace distances (its own
/// constants), and the spatial passes and the two caps, whose values a start
/// of 2026-12-22 said in its log line. The denoiser's switch, a byte, is
/// compared in [`tune_checks`].
const TUNE_STOCK: [(usize, Want, &str); 21] = [
    (Q2 + 0x40, Want::I(24), "the high preset's reflection steps"),
    (Q2 + 0xf0, Want::I(16), "the high preset's probe atlas"),
    (Q2 + 0x70, Want::F(0.5), "the high preset's roughness"),
    (Q2 + 0x74, Want::F(0.75), "the high preset's second roughness"),
    (SR_TRACE4, Want::F(STOCK_TRACE4[0]), "the reflections' trace distance"),
    (SR_TRACE4 + 4, Want::F(STOCK_TRACE4[1]), "the reflections' second trace distance"),
    (SR_TRACE4 + 8, Want::F(STOCK_TRACE4[2]), "the reflections' third trace distance"),
    (SR_TRACE4 + 12, Want::F(STOCK_TRACE4[3]), "the reflections' fourth trace distance"),
    (SR_SPATIAL, Want::I(4), "the reflections' spatial passes"),
    (SR_CAP1, Want::I(16), "the reflections' cap"),
    (SR_CAP2, Want::I(16), "the reflections' second cap"),
    (GI_SCREEN_HYST, Want::F(0.995), "the screen probes' hysteresis"),
    (GI_SCREEN_WEIGHT, Want::F(8.0), "the screen probes' weight"),
    (GI_HYST1, Want::F(0.995), "the radiance cache's hysteresis"),
    (GI_HYST2, Want::F(0.95), "the radiance cache's second hysteresis"),
    (GI_HYST3, Want::F(0.95), "the radiance cache's third hysteresis"),
    (GI_ITERS, Want::I(1), "the radiance cache's passes"),
    (GI_BATCH, Want::I(8), "the radiance cache's batch"),
    (LS_BLEND, Want::F(STOCK_LS[0]), "the local shadows' blend"),
    (LS_BASE1, Want::F(STOCK_LS[1]), "the local shadows' base"),
    (LS_BASE2, Want::F(STOCK_LS[2]), "the local shadows' second base"),
];

/// Each of `values` is what the build has.
///
/// # Safety
/// `img` is the mapped title image.
unsafe fn stock_checks(img: Image, values: &[(usize, Want, &str)]) -> Result<(), String> {
    for &(at, want, what) in values {
        match want {
            Want::F(w) => {
                // SAFETY: the caller's image.
                let got: f32 = unsafe { img.get(at) }?;
                if !near(got, w) {
                    return Err(format!("{what} at title+{at:#x} is {got}, not the build's {w}"));
                }
            }
            Want::I(w) => {
                // SAFETY: the caller's image.
                let got: i32 = unsafe { img.get(at) }?;
                if got != w {
                    return Err(format!("{what} at title+{at:#x} is {got}, not the build's {w}"));
                }
            }
        }
    }
    Ok(())
}

/// The first bytes of a function to hook.
///
/// # Safety
/// `img` is the mapped title image.
unsafe fn entry_check(img: Image, at: usize, entry: &[u8], what: &str) -> Result<(), String> {
    // SAFETY: the caller's image.
    if unsafe { img.bytes(at, entry.len()) } == Some(entry) {
        Ok(())
    } else {
        Err(format!("{what} at title+{at:#x} does not start as expected"))
    }
}

/// Everything the asked guards stand on, before anything is written.
///
/// # Safety
/// `img` is the mapped title image; no title thread runs yet.
unsafe fn guard_checks(img: Image, asked: Guards) -> Result<(), String> {
    // SAFETY (every block below): the caller's image.
    if asked.vectors || asked.upscale {
        unsafe { table_checks(img) }?;
        unsafe { stock_checks(img, &SR_BLOCK) }?;
        unsafe { entry_check(img, SR_RESET, &SR_RESET_ENTRY, "the reflections' reset") }?;
    }
    if asked.vectors {
        for &at in Q3_ROUGH.iter().chain(&Q3_REMAP) {
            let v: [f32; 4] = unsafe { img.get(at) }?;
            if vector_bytes(v) != vector_bytes([1.0; 4]) {
                return Err(format!("the ultra preset's vector at title+{at:#x} is {v:?}, not the build's [1, 1, 1, 1]"));
            }
        }
        for &at in LIVE_ROUGH.iter().chain(&LIVE_REMAP) {
            let v: [f32; 4] = unsafe { img.get(at) }?;
            if !v.iter().all(|x| ordinary(*x)) {
                let bits = v.map(f32::to_bits);
                return Err(format!("the live reflection vector at title+{at:#x} holds {bits:08x?}, not ordinary numbers"));
            }
            unsafe { img.writable(at, 16, "the live reflection vector") }?;
        }
    }
    if asked.upscale {
        let upscale: u8 = unsafe { img.get(SR_UPSCALE) }?;
        if upscale != 1 {
            return Err(format!("the reflection upscale switch at title+{SR_UPSCALE:#x} is {upscale}, not the build's 1"));
        }
        let tier: i32 = unsafe { img.get(GI_TIER) }?;
        if !(0..=3).contains(&tier) {
            return Err(format!("the global illumination level at title+{GI_TIER:#x} is {tier}, not 0 to 3"));
        }
        unsafe { img.writable(SR_UPSCALE, 1, "the reflection upscale switch") }?;
    }
    if asked.tiles {
        unsafe { entry_check(img, SR_DESTROY, &SR_DESTROY_ENTRY, "the reflections' teardown") }?;
        for (a, b) in TILE_PAIRS {
            for at in [a, b] {
                for k in 0..TILE_SLOTS {
                    let slot = at + k * 8;
                    let x: u64 = unsafe { img.get(slot) }?;
                    if x != 0 {
                        return Err(format!("the tile pointer at title+{slot:#x} is {x:#x} before the game runs, not empty"));
                    }
                }
            }
            unsafe { img.writable(a, TILE_SLOTS * 8, "the tile pointers") }?;
        }
    }
    Ok(())
}

/// The reflection denoiser's switch, as the build has it (a byte; from the
/// same start's log line).
const STOCK_DENOISE: u8 = 1;
/// The places a preset writes: where, and how many bytes.
const TUNE_WRITES: [(usize, usize); 14] = [
    (SR_DENOISE, 1),
    (SR_SPATIAL, 4),
    (SR_CAP1, 8),
    (SR_RAMP, 4),
    (SR_MIN_BLEND, 4),
    (SR_MIN_ALPHA2, 8),
    (SR_TRACE4, 16),
    (GI_SCREEN_WEIGHT, 8),
    (GI_HYST1, 4),
    (GI_HYST2, 4),
    (GI_ITERS, 12),
    (LS_BLEND, 4),
    (LS_BASE1, 4),
    (LS_BASE2, 4),
];

/// Everything a preset and the experimental layer stand on, before either is
/// turned on.
///
/// # Safety
/// `img` is the mapped title image; no title thread runs yet.
unsafe fn tune_checks(img: Image) -> Result<(), String> {
    // SAFETY (every block below): the caller's image.
    unsafe { table_checks(img) }?;
    unsafe { stock_checks(img, &SR_BLOCK) }?;
    unsafe { stock_checks(img, &TUNE_STOCK) }?;
    let denoise: u8 = unsafe { img.get(SR_DENOISE) }?;
    if denoise != STOCK_DENOISE {
        return Err(format!("the reflection denoiser's switch at title+{SR_DENOISE:#x} is {denoise}, not the build's {STOCK_DENOISE}"));
    }
    for (at, len) in TUNE_WRITES {
        unsafe { img.writable(at, len, "a tuning value") }?;
    }
    Ok(())
}

/// What the Ultra GI layer writes over in the ultra row, and the clamp, as
/// the build has them (the source's `q3_mismatches`).
const LAYER_STOCK: [(usize, Want, &str); 7] = [
    (Q3_PROBE_SPACING, Want::I(8), "the ultra preset's probe spacing"),
    (Q3_PROBE_MULT, Want::I(1), "the ultra preset's probe multiplier"),
    (Q3_PROBE_SCALE, Want::F(4.0), "the ultra preset's probe scale"),
    (Q3_CAPS[0], Want::I(16), "the ultra preset's reflection cap"),
    (Q3_CAPS[1], Want::I(16), "the ultra preset's second reflection cap"),
    (Q3_CAPS[2], Want::I(16), "the ultra preset's third reflection cap"),
    (PROBE_CLAMP, Want::I(32), "the probe clamp"),
];

/// The places the Ultra GI layer writes: where, and how many bytes.
const LAYER_WRITES: [(usize, usize); 6] =
    [(Q3_PROBE_SPACING, 8), (Q3_PROBE_SCALE, 4), (Q3_CAPS[0], 8), (Q3_CAPS[2], 4), (Q3 + ROW_ATLAS, 4), (PROBE_CLAMP, 4)];

/// Everything the Ultra GI layer stands on, before anything of it is written:
/// `guards` are the ones that are in.
///
/// # Safety
/// `img` is the mapped title image; no title thread runs yet.
unsafe fn layer_checks(img: Image, guards: Guards) -> Result<(), String> {
    if guards != Guards::ALL {
        return Err("it needs the three ray tracing guards in (CMAC_RT_GUARDS)".to_owned());
    }
    // SAFETY (every block below): the caller's image.
    unsafe { use_check(img, &UPSCALE_STORE) }?;
    unsafe { entry_check(img, SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY, "the reflections' frame update") }?;
    unsafe { stock_checks(img, &LAYER_STOCK) }?;
    // The source writes this one without comparing it, and names both numbers.
    let atlas: i32 = unsafe { img.get(Q3 + ROW_ATLAS) }?;
    if atlas != 32 && atlas != 16 {
        return Err(format!("the ultra preset's probe atlas at title+{:#x} is {atlas}, not the build's 32", Q3 + ROW_ATLAS));
    }
    for (at, len) in LAYER_WRITES {
        unsafe { img.writable(at, len, "a value of the ultra preset") }?;
    }
    Ok(())
}

/// The vectors that are degenerate now, written as their safe ones: the six
/// live ones, and with `row` the five of the ultra row; how many.
///
/// # Safety
/// `base` is the title's image, checked by [`guard_checks`]; with `row` the
/// ultra row's page can be written.
unsafe fn fix_vectors(base: usize, row: bool) -> u32 {
    let mut n = 0;
    let row_sites: [(&[usize], [f32; 4]); 2] = [(&Q3_ROUGH, SAFE_ROUGH), (&Q3_REMAP, SAFE_REMAP)];
    let live_sites: [(&[usize], [f32; 4]); 2] = [(&LIVE_ROUGH, SAFE_ROUGH), (&LIVE_REMAP, SAFE_REMAP)];
    for (sites, safe) in row_sites.into_iter().filter(|_| row).chain(live_sites) {
        for &rva in sites {
            // SAFETY: the caller's.
            unsafe {
                if degenerate(read(base, rva)) {
                    write(base, rva, safe);
                    n += 1;
                }
            }
        }
    }
    n
}

/// The grid of the row in use (the getter takes a level below 0 as low and
/// one above 3 as ultra).
///
/// # Safety
/// `base` is the title's image, its level and rows checked by [`table_checks`].
unsafe fn grid_in_use(base: usize) -> Grid {
    // SAFETY: the caller's.
    unsafe {
        let level = read::<i32>(base, GI_TIER).clamp(0, 3) as usize;
        read(base, TABLE + level * ROW + ROW_GRID)
    }
}

/// The full grid in the low, medium and high rows, as the ultra row has it;
/// how many rows changed. `None`, and nothing written, where one of them
/// holds neither grid of the build's.
///
/// # Safety
/// `base` is the title's image, checked by [`full_checks`].
unsafe fn write_full_grid(base: usize) -> Option<u32> {
    let rows = [0, 1, 2].map(|row| TABLE + row * ROW + ROW_GRID);
    // SAFETY: the caller's.
    unsafe {
        let known = |at: &usize| matches!(read::<Grid>(base, *at), HALF_GRID | FULL_GRID);
        rows.iter().all(known).then(|| rows.iter().filter(|at| write(base, **at, FULL_GRID)).count() as u32)
    }
}

/// What [`hold_upscale`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// Below ultra and 1 already.
    Kept,
    /// Below ultra and it was this: written back to 1.
    SetBack(u8),
    /// At ultra without the Ultra GI layer: left as the title has it.
    Ultra,
    /// At ultra with the layer, or on the full grid that was asked for, and 0
    /// already: reflections at full resolution.
    Full,
    /// The same, and it was this: written 0.
    MadeFull(u8),
}

impl Held {
    /// Whether the title's reflections are at the render resolution by our doing.
    fn full(self) -> bool {
        matches!(self, Held::Full | Held::MadeFull(_))
    }
}

/// The upscale byte: held at the build's 1 while the level is below ultra; at
/// ultra 0 with the Ultra GI layer in (`layer`), the title's own without it.
/// The getter takes a level of 3 or more as ultra. (The source's
/// `sync_upscale`, but for the last case: it writes 1 there and never lets
/// the title get to it.) With `full` it is 0 at every level whose row has the
/// full grid: the source has the byte 0 wherever it has that grid.
///
/// # Safety
/// `base` is the title's image, checked by [`guard_checks`].
unsafe fn hold_upscale(base: usize, layer: bool, full: bool) -> Held {
    // SAFETY: the caller's.
    unsafe {
        let ultra = read::<i32>(base, GI_TIER) >= 3;
        let full = (ultra && layer) || (full && grid_in_use(base) == FULL_GRID);
        if ultra && !full {
            return Held::Ultra;
        }
        let was: u8 = read(base, SR_UPSCALE);
        match (full, write(base, SR_UPSCALE, u8::from(!full))) {
            (false, false) => Held::Kept,
            (false, true) => Held::SetBack(was),
            (true, false) => Held::Full,
            (true, true) => Held::MadeFull(was),
        }
    }
}

/// Says to the renderer whether the title's reflections are at the render
/// resolution: always while they are raw (`crate::rrtitle::armed`), else
/// where the upscale byte is `held` at 0 or the row in use has the `full`
/// grid.
fn publish_grid(held: Option<Held>, full: bool) {
    let full = crate::rrtitle::armed() || full || held.is_some_and(Held::full);
    cmac_gpu::rrhit::set_full_res_reflections(full);
    // (Merged 2026-12-22: the stock guides' copy of the reflections' hit distance is told the same, `cmac_gpu::rr`.
    // It takes the size from the resolve's own constants and asks this only where they cannot be read; told
    // nothing it would take half of a full grid.)
    cmac_gpu::rr::reflections_full_size(full);
}

/// The ultra row of the Ultra GI layer (the source's `write_q3_row`), each
/// value where it differs: the probes, the caps by whether the title's
/// reflection denoiser runs (`denoises`), the probe atlas, and with
/// `reset_clamp` the probe clamp. How many places changed.
///
/// # Safety
/// `base` is the title's image, checked by [`layer_checks`].
unsafe fn write_q3_row(base: usize, asked: Asked, denoises: bool, reset_clamp: bool) -> u32 {
    let (spacing, mult, scale) = asked.probes.row();
    let (cap, passes) = if denoises { (2, 2) } else { (1, 0) };
    // SAFETY: the caller's.
    let wrote = unsafe {
        [
            write(base, Q3_PROBE_SPACING, spacing),
            write(base, Q3_PROBE_MULT, mult),
            write(base, Q3_PROBE_SCALE, scale),
            write(base, Q3_CAPS[0], cap),
            write(base, Q3_CAPS[1], cap),
            write(base, Q3_CAPS[2], passes),
            !asked.atlas_32 && write(base, Q3 + ROW_ATLAS, 16i32),
            reset_clamp && write(base, PROBE_CLAMP, spacing.max(8)),
        ]
    };
    wrote.iter().filter(|w| **w).count() as u32
}

/// Whether the title's reflection denoiser runs now (the source's
/// `denoise_active_now`): by what is written, and always counted as running in
/// a frame whose reflections are raw.
fn denoises_now(asked: Asked, rr_denoising: bool) -> bool {
    (crate::rrtitle::armed() && crate::rrtitle::asked()) || asked.denoises(rr_denoising)
}

/// The lowest and the highest address a pointer of the title's can be.
const LOWEST_POINTER: u64 = 0x1_0000;
const HIGHEST_POINTER: u64 = 0x7fff_ffff_ffff;

/// The objects of the A lists' own, each as its slot held it when the last
/// reset began (0: none).
type OwnTiles = [[AtomicU64; TILE_SLOTS]; 2];

/// A tile pointer held in both places is taken out of the first: its own
/// object goes back in where `own` has one, else nothing (the source's
/// `on_sr_destroy`, which always clears it). Only a value that can be a
/// pointer. How many.
///
/// The object is still there: a reset that writes B's pointer over A's does
/// not hand A's to anything, so the title has only lost sight of it.
///
/// # Safety
/// `base` is the title's image, checked by [`guard_checks`].
unsafe fn part_tiles(base: usize, own: Option<&OwnTiles>) -> u32 {
    let mut parted = 0;
    for (i, (a, b)) in TILE_PAIRS.into_iter().enumerate() {
        for k in 0..TILE_SLOTS {
            // SAFETY: the caller's.
            unsafe {
                let x: u64 = read(base, a + k * 8);
                if (LOWEST_POINTER..=HIGHEST_POINTER).contains(&x) && x == read::<u64>(base, b + k * 8) {
                    write(base, a + k * 8, own.map_or(0, |own| own[i][k].load(Relaxed)));
                    parted += 1;
                }
            }
        }
    }
    parted
}

/// At the entry of the reset: the tile lists are parted (vodka's
/// `with_own_tiles`, which wraps the reset; here all of it is done before the
/// reset runs, by what the last one left), and what each A slot now holds is
/// noted. The reset makes each list out of the object its slot holds; a slot
/// that still held B's would give both lists one buffer, or free B's under
/// it. How many were parted.
///
/// # Safety
/// As [`part_tiles`].
unsafe fn part_tiles_at_reset(base: usize, own: &OwnTiles) -> u32 {
    // SAFETY: the caller's.
    let parted = unsafe { part_tiles(base, Some(own)) };
    for (i, (a, _)) in TILE_PAIRS.into_iter().enumerate() {
        for (k, slot) in own[i].iter().enumerate() {
            // SAFETY: the caller's.
            slot.store(unsafe { read::<u64>(base, a + k * 8) }, Relaxed);
        }
    }
    parted
}

/// At the entry of the teardown, which frees what every slot holds: the
/// lists are parted, and nothing is kept of them. How many were parted.
///
/// # Safety
/// As [`part_tiles`].
unsafe fn part_tiles_at_teardown(base: usize, own: Option<&OwnTiles>) -> u32 {
    // SAFETY: the caller's.
    let parted = unsafe { part_tiles(base, own) };
    if let Some(own) = own {
        own.iter().flatten().for_each(|slot| slot.store(0, Relaxed));
    }
    parted
}

/// A preset's reflection values written where they differ (the source's
/// `tune_reflections`); how many places changed.
///
/// # Safety
/// `base` is the title's image, checked by [`tune_checks`].
unsafe fn tune_reflections(base: usize, t: Tune) -> u32 {
    let alpha = STOCK_MIN_ALPHA2.map(|a| (a * t.min_alpha_scale).clamp(0.005, 0.5));
    let trace = STOCK_TRACE4.map(|d| (d * t.trace_scale).clamp(50.0, 600.0));
    // SAFETY: the caller's.
    let wrote = unsafe {
        [
            write(base, SR_DENOISE, u8::from(t.denoise)),
            write(base, SR_SPATIAL, if t.denoise { t.spatial } else { 0 }),
            write(base, SR_CAP1, t.cap),
            write(base, SR_CAP2, t.cap),
            write(base, SR_RAMP, t.ramp),
            write(base, SR_MIN_BLEND, t.min_blend),
            write(base, SR_MIN_ALPHA2, alpha),
            write(base, SR_TRACE4, trace),
        ]
    };
    wrote.iter().filter(|w| **w).count() as u32
}

/// A preset's global illumination and local shadow values written where they
/// differ (the source's `tune_gi`); how many places changed.
///
/// # Safety
/// As [`tune_reflections`].
unsafe fn tune_gi(base: usize, t: Tune) -> u32 {
    // SAFETY: the caller's.
    let wrote = unsafe {
        [
            write(base, GI_SCREEN_HYST, t.screen_hyst),
            write(base, GI_SCREEN_WEIGHT, t.screen_weight),
            write(base, GI_HYST1, t.hyst[0]),
            write(base, GI_HYST2, t.hyst[1]),
            write(base, GI_HYST3, t.hyst[2]),
            write(base, GI_ITERS, t.iters),
            write(base, GI_BATCH, t.batch),
            write(base, LS_BLEND, t.ls[0]),
            write(base, LS_BASE1, t.ls[1]),
            write(base, LS_BASE2, t.ls[2]),
        ]
    };
    wrote.iter().filter(|w| **w).count() as u32
}

/// A preset's eighteen values (the source's `apply_tune`); how many places
/// changed. While the title's reflections may be raw the reflection values go
/// under [`SPATIAL`]'s lock, and are left out of a frame that is raw.
///
/// # Safety
/// As [`tune_reflections`].
unsafe fn apply_tune(base: usize, t: Tune) -> u32 {
    if crate::rrtitle::armed() {
        // SAFETY: the caller's.
        return unsafe { apply_tune_armed(base, t, crate::rrtitle::asked) };
    }
    // SAFETY: the caller's.
    unsafe { tune_reflections(base, t) + tune_gi(base, t) }
}

/// # Safety
/// As [`tune_reflections`].
unsafe fn apply_tune_armed(base: usize, t: Tune, asked: impl FnOnce() -> bool) -> u32 {
    // SAFETY (both): the caller's.
    let reflections = SPATIAL.locked(|| if asked() { 0 } else { unsafe { tune_reflections(base, t) } });
    reflections + unsafe { tune_gi(base, t) }
}

/// The eighteen values a preset writes, as the title had them (the source's
/// `StockGlobals`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Globals {
    denoise: u8,
    spatial: i32,
    cap1: i32,
    cap2: i32,
    ramp: f32,
    min_blend: f32,
    min_alpha2: [f32; 2],
    trace4: [f32; 4],
    screen_hyst: f32,
    screen_weight: f32,
    hyst: [f32; 3],
    iters: i32,
    batch: u32,
    ls: [f32; 3],
}

/// The title's own values as they are now (the source's `read_stock_globals`).
///
/// # Safety
/// As [`tune_reflections`].
unsafe fn read_globals(base: usize) -> Globals {
    // SAFETY: the caller's.
    unsafe {
        Globals {
            denoise: read(base, SR_DENOISE),
            spatial: read(base, SR_SPATIAL),
            cap1: read(base, SR_CAP1),
            cap2: read(base, SR_CAP2),
            ramp: read(base, SR_RAMP),
            min_blend: read(base, SR_MIN_BLEND),
            min_alpha2: read(base, SR_MIN_ALPHA2),
            trace4: read(base, SR_TRACE4),
            screen_hyst: read(base, GI_SCREEN_HYST),
            screen_weight: read(base, GI_SCREEN_WEIGHT),
            hyst: [read(base, GI_HYST1), read(base, GI_HYST2), read(base, GI_HYST3)],
            iters: read(base, GI_ITERS),
            batch: read(base, GI_BATCH),
            ls: [read(base, LS_BLEND), read(base, LS_BASE1), read(base, LS_BASE2)],
        }
    }
}

/// Puts the title's own values back (the source's `restore_stock_globals`);
/// how many places changed. While the title's reflections may be raw it holds
/// [`SPATIAL`]'s lock, and a raw frame keeps its spatial passes.
///
/// # Safety
/// As [`tune_reflections`].
unsafe fn restore_globals(base: usize, own: &Globals) -> u32 {
    if crate::rrtitle::armed() {
        // SAFETY: the caller's.
        return unsafe { restore_globals_armed(base, own, crate::rrtitle::asked) };
    }
    // SAFETY: the caller's.
    unsafe { restore_reflections(base, own, true) + restore_gi(base, own) }
}

/// # Safety
/// As [`tune_reflections`].
unsafe fn restore_globals_armed(base: usize, own: &Globals, asked: impl FnOnce() -> bool) -> u32 {
    // SAFETY (both): the caller's.
    let reflections = SPATIAL.locked(|| {
        let raw = asked();
        unsafe { restore_reflections(base, own, !raw) }
    });
    reflections + unsafe { restore_gi(base, own) }
}

/// # Safety
/// As [`tune_reflections`].
unsafe fn restore_reflections(base: usize, own: &Globals, spatial: bool) -> u32 {
    // SAFETY: the caller's.
    let wrote = unsafe {
        [
            write(base, SR_DENOISE, own.denoise),
            spatial && write(base, SR_SPATIAL, own.spatial),
            write(base, SR_CAP1, own.cap1),
            write(base, SR_CAP2, own.cap2),
            write(base, SR_RAMP, own.ramp),
            write(base, SR_MIN_BLEND, own.min_blend),
            write(base, SR_MIN_ALPHA2, own.min_alpha2),
            write(base, SR_TRACE4, own.trace4),
        ]
    };
    wrote.iter().filter(|w| **w).count() as u32
}

/// # Safety
/// As [`tune_reflections`].
unsafe fn restore_gi(base: usize, own: &Globals) -> u32 {
    // SAFETY: the caller's.
    let wrote = unsafe {
        [
            write(base, GI_SCREEN_HYST, own.screen_hyst),
            write(base, GI_SCREEN_WEIGHT, own.screen_weight),
            write(base, GI_HYST1, own.hyst[0]),
            write(base, GI_HYST2, own.hyst[1]),
            write(base, GI_HYST3, own.hyst[2]),
            write(base, GI_ITERS, own.iters),
            write(base, GI_BATCH, own.batch),
            write(base, LS_BLEND, own.ls[0]),
            write(base, LS_BASE1, own.ls[1]),
            write(base, LS_BASE2, own.ls[2]),
        ]
    };
    wrote.iter().filter(|w| **w).count() as u32
}

/// What `crate::rrtitle` and this module share about the reflections' spatial
/// pass count while the title's reflections may be raw (the source's
/// `SpatialCells`): the lock both write it under, the last count the title's
/// own reset wanted, and how many resets there were. [`spatial_stub`]'s code
/// holds the addresses of the first three.
#[repr(C)]
pub(crate) struct SpatialCells {
    pub(crate) lock: AtomicU8,
    pub(crate) fresh: AtomicI32,
    pub(crate) resets: AtomicU32,
    #[cfg(test)]
    pub(crate) taken: AtomicU32,
}

impl SpatialCells {
    pub(crate) const fn new() -> Self {
        SpatialCells {
            lock: AtomicU8::new(0),
            fresh: AtomicI32::new(0),
            resets: AtomicU32::new(0),
            #[cfg(test)]
            taken: AtomicU32::new(0),
        }
    }

    fn locked<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(test)]
        self.taken.fetch_add(1, Relaxed);
        while self.lock.swap(1, Acquire) != 0 {
            std::hint::spin_loop();
        }
        let r = f();
        self.lock.store(0, Release);
        r
    }
}

pub(crate) static SPATIAL: SpatialCells = SpatialCells::new();

/// The title's switches are about to be placed: its spatial pass count as it
/// is, kept for the first frame that is not raw.
///
/// # Safety
/// `base` is the title's image and [`SR_SPATIAL`] can be read in it.
pub(crate) unsafe fn title_switches_armed(cells: &SpatialCells, base: usize) {
    // SAFETY: the caller's.
    cells.fresh.store(unsafe { read(base, SR_SPATIAL) }, Relaxed);
}

/// A frame's decision, raw (`asked`) or not, kept in `flag`, and the spatial
/// passes that go with it: none while raw, the title's own count again after.
///
/// # Safety
/// As [`title_switches_armed`], and the value may be written.
pub(crate) unsafe fn title_decision(cells: &SpatialCells, base: usize, flag: &AtomicU8, asked: bool) {
    cells.locked(|| {
        let was_asked = flag.swap(u8::from(asked), SeqCst) != 0;
        if asked || was_asked {
            // SAFETY: the caller's.
            unsafe { write(base, SR_SPATIAL, if asked { 0 } else { cells.fresh.load(Relaxed) }) };
        }
    })
}

/// The code the title's reset calls in place of its store of the spatial
/// passes (`ecx`): under the lock it keeps the count, counts the reset, and
/// stores the count, or 0 and `ecx` = 0 while the byte at `asked` is set.
/// Every register but `ecx`, and the flags, are as before where it is not
/// raw. (The source's `spatial_stub`, byte for byte.)
pub(crate) fn spatial_stub(base: usize, cells: &SpatialCells, asked: usize) -> Vec<u8> {
    let imm = |code: &mut Vec<u8>, op: [u8; 2], v: usize| {
        code.extend(op);
        code.extend((v as u64).to_le_bytes());
    };
    // pushfq ; push rax ; push rdx ; mov rdx, lock
    let mut code = vec![0x9c, 0x50, 0x52];
    imm(&mut code, [0x48, 0xba], cells.lock.as_ptr() as usize);
    // take: mov al, 1 ; xchg [rdx], al ; test al, al ; je taken ; pause ; jmp take
    code.extend([0xb0, 0x01, 0x86, 0x02, 0x84, 0xc0, 0x74, 0x04, 0xf3, 0x90, 0xeb, 0xf4]);
    // taken: mov rax, fresh ; mov [rax], ecx ; mov rax, resets ; inc dword [rax]
    imm(&mut code, [0x48, 0xb8], cells.fresh.as_ptr() as usize);
    code.extend([0x89, 0x08]);
    imm(&mut code, [0x48, 0xb8], cells.resets.as_ptr() as usize);
    code.extend([0xff, 0x00]);
    // mov rax, asked ; cmp byte [rax], 0 ; mov rax, the title's count
    imm(&mut code, [0x48, 0xb8], asked);
    code.extend([0x80, 0x38, 0x00]);
    imm(&mut code, [0x48, 0xb8], base + SR_SPATIAL);
    // jne raw ; mov [rax], ecx ; mov byte [rdx], 0 ; pop rdx ; pop rax ; popfq ; ret
    code.extend([0x75, 0x09, 0x89, 0x08, 0xc6, 0x02, 0x00, 0x5a, 0x58, 0x9d, 0xc3]);
    // raw: mov dword [rax], 0 ; mov byte [rdx], 0 ; pop rdx ; pop rax ; popfq ; xor ecx, ecx ; ret
    code.extend([0xc7, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc6, 0x02, 0x00, 0x5a, 0x58, 0x9d, 0x31, 0xc9, 0xc3]);
    code
}

/// For `crate::rrtitle`'s tests (the source's module of this name).
#[cfg(test)]
pub(crate) mod live_tune {
    use super::*;

    const REFLECTION: [(usize, usize); 7] =
        [(SR_DENOISE, 1), (SR_CAP1, 4), (SR_CAP2, 4), (SR_RAMP, 4), (SR_MIN_BLEND, 4), (SR_MIN_ALPHA2, 8), (SR_TRACE4, 16)];

    pub(crate) struct Stock(Globals);

    pub(crate) unsafe fn stock(base: usize) -> Stock {
        // SAFETY: the test's image.
        Stock(unsafe { read_globals(base) })
    }

    pub(crate) unsafe fn tune(base: usize) {
        // SAFETY: the test's image.
        unsafe { apply_tune(base, CRISP) };
    }

    pub(crate) unsafe fn restore(base: usize, stock: &Stock) {
        // SAFETY: the test's image.
        unsafe { restore_globals(base, &stock.0) };
    }

    pub(crate) fn reflection(base: usize) -> Vec<u8> {
        REFLECTION
            .iter()
            // SAFETY: the test's image.
            .flat_map(|&(rva, len)| (0..len).map(move |i| unsafe { read::<u8>(base, rva + i) }))
            .collect()
    }

    pub(crate) fn seed_reflection(base: usize) {
        for (n, &(rva, len)) in REFLECTION.iter().enumerate() {
            // SAFETY: the test's image.
            unsafe { std::ptr::write_bytes((base + rva) as *mut u8, 0x11 * (n as u8 + 1), len) };
        }
    }
}

/// What the guards wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Placed {
    guards: Guards,
    /// The live vectors made finite at the placing.
    live_fixed: u32,
    /// The ultra row's page can be written while the title runs: its five
    /// vectors are looked at every frame too, as the source does.
    row_writable: bool,
}

/// How the guards stand.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    /// `CMAC_RT_GUARDS` asked for none.
    Off,
    OtherBuild,
    /// A check failed, or a write did and the ones before it were taken back.
    LeftOut(String),
    /// A write failed and one before it could not be taken back.
    Partial(String),
    On(Placed),
}

/// One place written at the placing: where, and what was there.
type Written = (usize, Vec<u8>);

/// The jump at a function's entry, noted in `done`.
///
/// # Safety
/// `base` is the title's image, the entry's bytes compared by
/// [`guard_checks`] (whole instructions, position independent); no title
/// thread runs yet.
unsafe fn hook(base: usize, at: usize, entry: &[u8], before: callhook::Before, done: &mut Vec<Written>) -> Result<(), String> {
    // SAFETY: the caller's.
    unsafe { callhook::hook_entry(base + at, entry, before) }.map_err(|e| e.to_string())?;
    done.push((at, entry.to_vec()));
    Ok(())
}

/// The asked guards' writes, each noted in `done` as it is made.
///
/// # Safety
/// `img` is the title's image, checked by [`guard_checks`] for `asked`; no
/// title thread runs yet.
unsafe fn write_guards(img: Image, asked: Guards, done: &mut Vec<Written>) -> Result<Placed, String> {
    let base = img.base;
    if asked.tiles {
        // SAFETY: the caller's.
        unsafe { hook(base, SR_DESTROY, &SR_DESTROY_ENTRY, on_sr_destroy, done) }
            .map_err(|e| format!("the reflections' teardown at title+{SR_DESTROY:#x} not hooked: {e}"))?;
    }
    if asked.vectors || asked.upscale {
        // SAFETY: the caller's.
        unsafe { hook(base, SR_RESET, &SR_RESET_ENTRY, on_sr_reset, done) }
            .map_err(|e| format!("the reflections' reset at title+{SR_RESET:#x} not hooked: {e}"))?;
    }
    let mut placed = Placed { guards: asked, ..Placed::default() };
    if asked.vectors {
        let stock = vector_bytes([1.0; 4]);
        for (sites, safe) in [(&Q3_ROUGH[..], SAFE_ROUGH), (&Q3_REMAP[..], SAFE_REMAP)] {
            for &rva in sites {
                // SAFETY: the caller's image; the bytes are compared again by the write.
                unsafe { callhook::patch_bytes(base + rva, &stock, &vector_bytes(safe)) }
                    .map_err(|e| format!("the ultra preset's vector at title+{rva:#x} not written: {e}"))?;
                done.push((rva, stock.to_vec()));
            }
        }
        // SAFETY: the caller's image.
        placed.row_writable = unsafe { img.writable(Q3_ROUGH[0], 0x50, "the ultra preset's vectors") }.is_ok();
        // SAFETY: checked by `guard_checks`.
        placed.live_fixed = unsafe { fix_vectors(base, false) };
    }
    Ok(placed)
}

/// Puts back what [`write_guards`] noted, the latest first; whether all of it.
///
/// # Safety
/// As [`write_guards`].
unsafe fn take_back(base: usize, done: &[Written]) -> bool {
    let mut all = true;
    for (at, was) in done.iter().rev() {
        // SAFETY: the caller's image; these bytes were written a moment ago.
        let now = unsafe { std::slice::from_raw_parts((base + at) as *const u8, was.len()) }.to_vec();
        // SAFETY: as above.
        all &= unsafe { callhook::patch_bytes(base + at, &now, was) }.is_ok();
    }
    all
}

/// Places the asked guards in the image (BLAKE3 `blake3_hex`, `size` bytes
/// at `base`) when it is the retail build with every checked byte as
/// expected. On another build nothing is read or written.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes; no title thread runs
/// yet.
unsafe fn place_guards(asked: Guards, blake3_hex: &str, base: usize, size: usize) -> Outcome {
    if !asked.any() {
        return Outcome::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Outcome::OtherBuild;
    }
    let img = Image { base, size };
    // SAFETY: the caller's image.
    if let Err(why) = unsafe { guard_checks(img, asked) } {
        return Outcome::LeftOut(why);
    }
    let mut done = Vec::new();
    // SAFETY: the caller's image, checked above.
    match unsafe { write_guards(img, asked, &mut done) } {
        Ok(placed) => Outcome::On(placed),
        // SAFETY: the caller's image.
        Err(why) if unsafe { take_back(base, &done) } => Outcome::LeftOut(why),
        Err(why) => Outcome::Partial(why),
    }
}

/// The guards' one line in the log.
fn guards_line(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Off => "ray tracing guards: off (CMAC_RT_GUARDS=0), nothing placed".to_owned(),
        Outcome::OtherBuild => "ray tracing guards: not for this game build (1.0.2.1 only), nothing placed".to_owned(),
        Outcome::LeftOut(why) => format!("ray tracing guards: left out, nothing placed: {why}"),
        Outcome::Partial(why) => {
            format!("ray tracing guards: left out and off, but a write made before this could not be taken back: {why}")
        }
        Outcome::On(p) => {
            let mut parts = Vec::new();
            if p.guards.vectors {
                let now = if p.live_fixed > 0 { format!(", {} of them made finite now", p.live_fixed) } else { String::new() };
                let row = if p.row_writable { "" } else { " (the preset cannot be written later: written once)" };
                parts.push(format!(
                    "the ultra preset's 5 degenerate reflection vectors made finite{row}, the 6 live ones watched every frame and at the reflections' reset{now}"
                ));
            }
            if p.guards.upscale {
                parts.push("the reflection upscale switch held at the build's 1 below ultra global illumination".to_owned());
            }
            if p.guards.tiles {
                parts.push("tile pointers held twice cleared before the reflections' teardown".to_owned());
            }
            format!("ray tracing guards: on for build 1.0.2.1: {}; CMAC_RT_GUARDS=0 turns them off", parts.join("; "))
        }
    }
}

/// How what tunes the title's values stands: a preset, `CMAC_RR_DENOISER`,
/// the experimental layer's high row.
#[derive(Clone, Debug, PartialEq)]
enum Quality {
    Off,
    OtherBuild,
    LeftOut(String),
    On,
}

/// Checks the image for what is asked of it beside the guards and the Ultra
/// GI layer; nothing is written here (a preset is written every frame,
/// [`frame`], the high row by [`write_high_row`]).
///
/// # Safety
/// As [`place_guards`].
unsafe fn place_quality(asked: Asked, blake3_hex: &str, base: usize, size: usize) -> Quality {
    if !asked.tunes() && !asked.experimental {
        return Quality::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Quality::OtherBuild;
    }
    // SAFETY: the caller's image.
    match unsafe { tune_checks(Image { base, size }) } {
        Ok(()) => Quality::On,
        Err(why) => Quality::LeftOut(why),
    }
}

/// What [`Quality`] is about, by name.
fn tuned_names(asked: Asked) -> String {
    let mut names = Vec::new();
    match asked.preset {
        Preset::Off if asked.tunes() => {
            names.push(if asked.rr == RrDenoiser::Raw { "CMAC_RR_DENOISER=raw" } else { "CMAC_RR_DENOISER=light" });
        }
        Preset::Off => {}
        Preset::Crisp => names.push("Crisp"),
        Preset::Max => names.push("Max"),
        Preset::Raw => names.push("Raw"),
        Preset::Auto => names.push("Auto (Crisp)"),
    }
    if asked.experimental {
        names.push("the experimental layer");
    }
    names.join(" and ")
}

/// The preset's one line in the log.
fn quality_line(asked: Asked, quality: &Quality) -> String {
    let what = tuned_names(asked);
    match quality {
        Quality::Off => {
            "ray tracing quality: off (the Ray tracing quality row or CMAC_RT_QUALITY sets a preset), nothing written".to_owned()
        }
        Quality::OtherBuild => format!("ray tracing quality: {what}: not for this game build (1.0.2.1 only), nothing written"),
        Quality::LeftOut(why) => format!("ray tracing quality: {what} left out, nothing written: {why}"),
        Quality::On => {
            let does = match (asked.preset, asked.rr) {
                (Preset::Crisp | Preset::Auto, _) => {
                    "while DLSS Ray Reconstruction cleans the picture, reflections traced 1.5 times as far and cleaned in 2 passes, \
                     global illumination reacts faster, written every frame; it costs frame rate. The game's own values otherwise"
                }
                (Preset::Max, _) => {
                    "reflections traced 3 times as far and cleaned in 1 pass, global illumination reacts faster still, in 3 passes, \
                     written every frame; it costs frame rate"
                }
                (Preset::Raw, _) => {
                    "the game's own reflection denoiser off, reflections traced 1.5 times as far, written every frame; without DLSS Ray \
                     Reconstruction the reflections are grainy"
                }
                (Preset::Off, RrDenoiser::Light) if asked.tunes() => {
                    "a short reflection history while DLSS Ray Reconstruction cleans the picture, the game's own values otherwise"
                }
                (Preset::Off, RrDenoiser::Raw) if asked.tunes() => {
                    "the game's own reflection denoiser off while DLSS Ray Reconstruction cleans the picture, the game's own values \
                     otherwise"
                }
                (Preset::Off, _) => "every value it stands on is the build's",
            };
            format!("ray tracing quality: {what} on for build 1.0.2.1: {does}")
        }
    }
}

/// The high row of the experimental layer (the source's `apply_q2_plus_row`):
/// its reflection steps from 24 to 32, and with `CMAC_RT_PROBE_ATLAS_32=1` its
/// probe atlas from 16 to 32. Written once, or not at all.
///
/// # Safety
/// `base` is the title's image, checked by [`tune_checks`]; no title thread
/// runs yet.
unsafe fn write_high_row(base: usize, atlas_32: bool) -> Result<(), String> {
    let mut done: Vec<Written> = Vec::new();
    for (at, was, now) in [(Q2 + ROW_STEPS, 24i32, 32i32), (Q2 + ROW_ATLAS, 16, 32)].into_iter().take(1 + usize::from(atlas_32)) {
        // SAFETY: the caller's image; the bytes are compared again by the write.
        if let Err(e) = unsafe { callhook::patch_bytes(base + at, &was.to_le_bytes(), &now.to_le_bytes()) } {
            // SAFETY: the caller's image.
            let back = unsafe { take_back(base, &done) };
            let kept = if back { "" } else { "; a write made before this could not be taken back" };
            return Err(format!("the high preset's value at title+{at:#x} not written: {e}{kept}"));
        }
        done.push((at, was.to_le_bytes().to_vec()));
    }
    Ok(())
}

/// The experimental layer's one line in the log.
fn high_row_line(asked: Asked, written: &Result<(), String>, layer: bool) -> String {
    match written {
        Ok(()) => format!(
            "ray tracing, experimental: on for build 1.0.2.1: at high, reflections take 32 steps across the screen instead of 24{}; {}",
            if asked.atlas_32 { " and the probe atlas is 32 instead of 16 (interior mirrors can break)" } else { "" },
            if layer { "with the ultra global illumination layer" } else { "the ultra global illumination layer is not in" }
        ),
        Err(why) => format!("ray tracing, experimental: left out: {why}"),
    }
}

/// How a part that stands on the guards does: the Ultra GI layer, the fixes
/// for ultra, the full grid.
#[derive(Clone, Debug, PartialEq)]
enum Layer {
    /// No switch asks for it.
    Off,
    OtherBuild,
    LeftOut(String),
    On,
}

/// Places the Ultra GI layer (the source's `install_q3`) when it is asked and
/// every place it needs is as expected: the jump at the frame update's entry,
/// then the ultra row. `guards` are the ones that are in, `denoises` whether
/// the title's reflection denoiser runs, `fixes` whether those for ultra are
/// in: the title then keeps the probe clamp right itself, and the row's remap
/// vectors, medium's by the fixes, are the source's again. (The layer's row is
/// the high one's values on the full grid, and so are its vectors.)
///
/// # Safety
/// As [`place_guards`], after it and [`place_fixes`].
unsafe fn place_layer(asked: Asked, guards: Guards, denoises: bool, fixes: bool, blake3_hex: &str, base: usize, size: usize) -> Layer {
    if !asked.gi_ultra && !asked.experimental {
        return Layer::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Layer::OtherBuild;
    }
    // SAFETY: the caller's image.
    if let Err(why) = unsafe { layer_checks(Image { base, size }, guards) } {
        return Layer::LeftOut(why);
    }
    // The only step that can still fail comes first, so that a failure leaves nothing.
    // SAFETY: the caller's image, the entry compared above.
    if let Err(e) = unsafe { hook(base, SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY, on_sr_frame_update, &mut Vec::new()) } {
        return Layer::LeftOut(format!("the reflections' frame update at title+{SR_FRAME_UPDATE:#x} not hooked: {e}"));
    }
    // SAFETY: the caller's image, checked above.
    unsafe {
        write_q3_row(base, asked, denoises, !fixes);
        for rva in Q3_REMAP {
            write(base, rva, SAFE_REMAP);
        }
    }
    Layer::On
}

/// Everything the fixes for ultra stand on, before anything of them is
/// written: `guards` are the ones that are in, whose hooks part the lists.
///
/// # Safety
/// `img` is the mapped title image; no title thread runs yet.
unsafe fn fixes_checks(img: Image, guards: Guards) -> Result<(), String> {
    if guards != Guards::ALL {
        return Err("they need the three ray tracing guards in (CMAC_RT_GUARDS)".to_owned());
    }
    // SAFETY (every block below): the caller's image.
    for site in SHARE_USES.iter().chain([&PROBE_CLAMP_USE]) {
        unsafe { use_check(img, site) }?;
    }
    if unsafe { img.bytes(PROBE_SIZE, PROBE_SIZE_CODE.len()) } != Some(&PROBE_SIZE_CODE[..]) {
        return Err(format!("the size of the probe buffers at title+{PROBE_SIZE:#x} is not taken as expected"));
    }
    for (at, want, what) in Q3_REMAP.into_iter().flat_map(|at| {
        [(at, SAFE_REMAP, "ultra preset's vector"), (at - 2 * ROW, MEDIUM_REMAP, "medium preset's vector")]
    }) {
        let v: [f32; 4] = unsafe { img.get(at) }?;
        if vector_bytes(v) != vector_bytes(want) {
            return Err(format!("the {what} at title+{at:#x} is {v:?}, not {want:?}"));
        }
    }
    Ok(())
}

/// Places the fixes for the title's ultra global illumination: the ultra
/// row's remap vectors as medium's, the probe buffers sized for the level in
/// use. The third, the tile lists parted at each reset, is the hook's
/// ([`on_sr_reset`]) and writes nothing here.
///
/// # Safety
/// As [`place_guards`], after it.
unsafe fn place_fixes(asked: bool, guards: Guards, blake3_hex: &str, base: usize, size: usize) -> Layer {
    if !asked {
        return Layer::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Layer::OtherBuild;
    }
    // SAFETY: the caller's image.
    if let Err(why) = unsafe { fixes_checks(Image { base, size }, guards) } {
        return Layer::LeftOut(why);
    }
    let (from, to) = (vector_bytes(SAFE_REMAP), vector_bytes(MEDIUM_REMAP));
    let mut writes: Vec<(usize, &[u8], &[u8])> = Q3_REMAP.iter().map(|at| (*at, &from[..], &to[..])).collect();
    writes.push((PROBE_SIZE, &PROBE_SIZE_CODE, &PROBE_SIZE_PATCH));
    let mut done: Vec<Written> = Vec::new();
    for (at, was, now) in writes {
        // SAFETY: the caller's image; the bytes are compared again by the write.
        if let Err(e) = unsafe { callhook::patch_bytes(base + at, was, now) } {
            // SAFETY: the caller's image.
            let back = unsafe { take_back(base, &done) };
            let kept = if back { "" } else { "; a write made before this could not be taken back" };
            return Layer::LeftOut(format!("title+{at:#x} not written: {e}{kept}"));
        }
        done.push((at, was.to_vec()));
    }
    Layer::On
}

/// The fixes' one line in the log.
fn fixes_line(fixes: &Layer) -> String {
    match fixes {
        Layer::Off => "ultra global illumination fixes: off (CMAC_RT_ULTRA_FIXES=0), nothing written".to_owned(),
        Layer::OtherBuild => "ultra global illumination fixes: not for this game build (1.0.2.1 only), nothing written".to_owned(),
        Layer::LeftOut(why) => format!("ultra global illumination fixes: left out, nothing written: {why}"),
        Layer::On => "ultra global illumination fixes: on for build 1.0.2.1: at ultra, medium's reflection ranges in place of empty ones; \
                      after ultra, the reflections' tile lists parted again and the probe buffers sized for the level in use; \
                      CMAC_RT_ULTRA_FIXES=0 turns them off"
            .to_owned(),
    }
}

/// Everything the full grid stands on: `guards` are the ones that are in.
///
/// # Safety
/// `img` is the mapped title image; no title thread runs yet.
unsafe fn full_checks(img: Image, guards: Guards) -> Result<(), String> {
    if guards != Guards::ALL {
        return Err("they need the three ray tracing guards in (CMAC_RT_GUARDS)".to_owned());
    }
    // SAFETY (every block below): the caller's image.
    unsafe { use_check(img, &UPSCALE_STORE) }?;
    for (row, name, want) in [(0, "low", HALF_GRID), (1, "medium", HALF_GRID), (2, "high", HALF_GRID), (3, "ultra", FULL_GRID)] {
        let at = TABLE + row * ROW + ROW_GRID;
        let grid: Grid = unsafe { img.get(at) }?;
        if grid != want {
            return Err(format!("the {name} preset's reflection grid at title+{at:#x} is {grid:?}, not the build's {want:?}"));
        }
        unsafe { img.writable(at, size_of::<Grid>(), "the reflection grid") }?;
    }
    Ok(())
}

/// Checks the image for the full grid at every level (vodka's
/// `full_reflections`), and hooks the reflections' frame update for the
/// upscale byte unless the Ultra GI layer has (`hooked`). The rows are
/// written at each reset instead of here, so that `crate::rrtitle`, which
/// patches the same twelve bytes of three rows, finds them as the build has
/// them, and so that they are full again once it stands down.
///
/// # Safety
/// As [`place_guards`], after it.
unsafe fn place_full(asked: FullGrid, guards: Guards, hooked: bool, blake3_hex: &str, base: usize, size: usize) -> Layer {
    if asked == FullGrid::Off {
        return Layer::Off;
    }
    if !blake3_hex.eq_ignore_ascii_case(RETAIL_BUILD) {
        return Layer::OtherBuild;
    }
    let img = Image { base, size };
    // SAFETY: the caller's image.
    if let Err(why) = unsafe { full_checks(img, guards) } {
        return Layer::LeftOut(why);
    }
    if asked == FullGrid::On && !hooked {
        // SAFETY: the caller's image, the entry compared here.
        let placed = unsafe {
            entry_check(img, SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY, "the reflections' frame update")
                .and_then(|()| hook(base, SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY, on_sr_frame_update, &mut Vec::new()))
        };
        if let Err(why) = placed {
            return Layer::LeftOut(format!("the reflections' frame update at title+{SR_FRAME_UPDATE:#x} not hooked: {why}"));
        }
    }
    Layer::On
}

/// The full grid's one line in the log.
fn full_line(asked: FullGrid, full: &Layer) -> String {
    match full {
        Layer::Off => "full-detail reflections: off (CMAC_FULL_REFLECTIONS=1 turns them on), nothing written".to_owned(),
        Layer::OtherBuild => "full-detail reflections: not for this game build (1.0.2.1 only), nothing written".to_owned(),
        Layer::LeftOut(why) => format!("full-detail reflections: left out, nothing written: {why}"),
        Layer::On => format!(
            "full-detail reflections: on for build 1.0.2.1: from the first reset of the reflections on, traced for every pixel at every \
             global illumination level, as the game does at ultra{}; it costs frame rate",
            if asked == FullGrid::On { ", and not upscaled" } else { "; the upscale switch stays the game's (CMAC_FULL_REFLECTIONS=grid)" }
        ),
    }
}

/// The Ultra GI layer's one line in the log.
fn layer_line(asked: Asked, layer: &Layer) -> String {
    match layer {
        Layer::Off => "ultra global illumination layer: off (CMAC_RT_GI_ULTRA=1 turns it on), nothing written".to_owned(),
        Layer::OtherBuild => "ultra global illumination layer: not for this game build (1.0.2.1 only), nothing written".to_owned(),
        Layer::LeftOut(why) => format!("ultra global illumination layer: left out, nothing written: {why}"),
        Layer::On => format!(
            "ultra global illumination layer: on for build 1.0.2.1: with the game's global illumination at ultra, screen probes every {} \
             pixels, reflections at the full render resolution, probe atlas {}; it does not raise the level itself",
            asked.probes.row().0,
            if asked.atlas_32 { "32 (interior mirrors can break)" } else { "16" }
        ),
    }
}

/// The image, once something of this module is on (0 before).
static BASE: AtomicUsize = AtomicUsize::new(0);
static VECTORS: AtomicBool = AtomicBool::new(false);
static ROW_WATCHED: AtomicBool = AtomicBool::new(false);
static UPSCALE: AtomicBool = AtomicBool::new(false);
static TILES: AtomicBool = AtomicBool::new(false);
/// What is asked beside the guards ([`Asked::bits`]).
static ASKED: AtomicU32 = AtomicU32::new(0);
/// A preset's values may be written: their places are checked.
static TUNING: AtomicBool = AtomicBool::new(false);
/// The Ultra GI layer is in.
static Q3_READY: AtomicBool = AtomicBool::new(false);
/// The experimental layer's high row is in.
static EXPERIMENTAL: AtomicBool = AtomicBool::new(false);
/// The fixes for ultra are in.
static FIXES: AtomicBool = AtomicBool::new(false);
/// The A tile lists' own objects ([`part_tiles_at_reset`]).
static OWN_TILES: OwnTiles = [const { [const { AtomicU64::new(0) }; TILE_SLOTS] }; 2];
/// The tuning the title's values hold now, a [`Which`] as its number (0: the
/// title's own).
static WROTE: AtomicU32 = AtomicU32::new(0);
/// The title's own values, from just before a tuning was first written over
/// them. (The source keeps the ones from before the title ran; the title sets
/// some of them itself later, by its reflection quality.)
static OWN: Mutex<Option<Globals>> = Mutex::new(None);
/// How often each guard has written, for its lines in the log.
static VECTOR_FIXES: AtomicU32 = AtomicU32::new(0);
static UPSCALE_FIXES: AtomicU32 = AtomicU32::new(0);
static UPSCALE_FULL: AtomicU32 = AtomicU32::new(0);
static TILE_CLEARS: AtomicU32 = AtomicU32::new(0);
static TILE_PARTINGS: AtomicU32 = AtomicU32::new(0);
static GRID_WRITES: AtomicU32 = AtomicU32::new(0);
static GRID_UNKNOWN_SAID: AtomicBool = AtomicBool::new(false);
static TUNE_CHANGES: AtomicU32 = AtomicU32::new(0);
static ULTRA_SAID: AtomicBool = AtomicBool::new(false);

/// Whether the Ultra GI layer is in: the title's reflections are safe at
/// ultra global illumination and at the full render resolution there.
pub fn q3_ready() -> bool {
    Q3_READY.load(Acquire)
}

/// Whether the experimental layer's high row is in.
pub fn experimental() -> bool {
    EXPERIMENTAL.load(Relaxed)
}

/// Whether `CMAC_RT_GI_ULTRA` asks for the Ultra GI layer (the experimental
/// layer puts it in without that): the hold of ultra at high asks both.
pub fn gi_ultra_requested() -> bool {
    static REQUESTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REQUESTED.get_or_init(|| switch_asked(std::env::var("CMAC_RT_GI_ULTRA").ok().as_deref()).unwrap_or(false))
}

/// Whether a switch asks for reflections on the full grid: the Ultra GI layer,
/// the experimental one (with it), or `CMAC_FULL_REFLECTIONS`. The translator's
/// fixes for the title's full-grid reflection shaders are needed then; asked
/// before anything is placed, so also where a check leaves all of it out.
pub fn full_grid_asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let asked = Asked::read(|name| std::env::var(name).ok(), |_| {});
        asked.gi_ultra || asked.experimental || asked.full != FullGrid::Off
    })
}

/// What is asked beside the guards.
fn asked_now() -> Asked {
    Asked::of(ASKED.load(Relaxed))
}

/// Whether the write numbered `n` (from 0) gets a line: the first four, as
/// in the source, then each time the count doubles, so a long session's log
/// shows whether a guard keeps writing without filling with it.
fn worth_a_line(n: u32) -> bool {
    n < 4 || n.checked_add(1).is_some_and(u32::is_power_of_two)
}

/// What one look of the guards did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Did {
    vectors: u32,
    held: Option<Held>,
}

/// The vectors and the upscale byte, looked at once.
///
/// # Safety
/// `base` is the title's image, checked by [`guard_checks`] for `on`.
unsafe fn guards_now(base: usize, on: Guards, row: bool, layer: bool, full: bool) -> Did {
    // SAFETY: the caller's.
    unsafe {
        Did { vectors: if on.vectors { fix_vectors(base, row) } else { 0 }, held: on.upscale.then(|| hold_upscale(base, layer, full)) }
    }
}

/// The guards of `which` that are on, looked at once, with their lines in the
/// log. While the title's reflections are raw the upscale byte is not ours.
fn look(base: usize, which: Guards) {
    let on = Guards {
        vectors: which.vectors && VECTORS.load(Relaxed),
        upscale: which.upscale && UPSCALE.load(Relaxed) && !crate::rrtitle::armed(),
        tiles: false,
    };
    let full = asked_now().full == FullGrid::On;
    // SAFETY: `base` is the image `install` checked for these guards.
    let did = unsafe { guards_now(base, on, ROW_WATCHED.load(Relaxed), q3_ready(), full) };
    // SAFETY: as above; the level and the rows are checked with the byte.
    publish_grid(did.held, UPSCALE.load(Relaxed) && unsafe { grid_in_use(base) } == FULL_GRID);
    if did.vectors > 0 {
        let n = VECTOR_FIXES.fetch_add(1, Relaxed);
        if worth_a_line(n) {
            tracing::info!("ray tracing guards: {} degenerate reflection vector(s) made finite (time {})", did.vectors, n + 1);
        }
    }
    match did.held {
        Some(Held::SetBack(was)) => {
            let n = UPSCALE_FIXES.fetch_add(1, Relaxed);
            if worth_a_line(n) {
                tracing::info!("ray tracing guards: the reflection upscale switch was {was}, set back to the build's 1 (time {})", n + 1);
            }
        }
        Some(Held::MadeFull(was)) => {
            let n = UPSCALE_FULL.fetch_add(1, Relaxed);
            if worth_a_line(n) {
                let whose = if full { "full-detail reflections" } else { "ultra global illumination layer" };
                let level = if full { "" } else { " at ultra" };
                tracing::info!(
                    "{whose}: the reflection upscale switch was {was}, written 0{level}: reflections at the full render resolution (time {})",
                    n + 1
                );
            }
        }
        Some(Held::Ultra) if !ULTRA_SAID.swap(true, Relaxed) => tracing::info!(
            "ray tracing guards: global illumination is at ultra without the ultra global illumination layer (CMAC_RT_GI_ULTRA=1); the \
             reflection upscale switch is left as the game has it there"
        ),
        _ => {}
    }
}

/// At the entry of the reflections' reset, before it reads the vectors, the
/// grid and the tile lists.
unsafe extern "C" fn on_sr_reset(_regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return;
    }
    let (asked, fixes) = (asked_now(), FIXES.load(Relaxed));
    if fixes {
        // SAFETY: `base` is the image `install` checked for the guards, which the fixes need.
        let parted = unsafe { part_tiles_at_reset(base, &OWN_TILES) };
        if parted > 0 {
            let n = TILE_PARTINGS.fetch_add(1, Relaxed);
            if worth_a_line(n) {
                tracing::info!("ultra global illumination fixes: {parted} shared tile pointer(s) parted at the reflections' reset (time {})", n + 1);
            }
        }
    }
    if q3_ready() {
        // SAFETY: `base` is the image `install` checked for the layer.
        unsafe { write_q3_row(base, asked, denoises_now(asked, cmac_gpu::dlss::rr_denoising()), !fixes) };
    }
    if crate::rrtitle::armed() {
        // SAFETY: `base` is the title's image, armed by `crate::rrtitle`.
        unsafe { crate::rrtitle::on_reset(base) };
    } else if asked.full != FullGrid::Off {
        full_grid_at_reset(base);
    }
    look(base, Guards::ALL);
}

/// The full grid written for the reset that is about to read it, with its
/// line in the log.
fn full_grid_at_reset(base: usize) {
    // SAFETY: `base` is the image `install` checked for the full grid.
    match unsafe { write_full_grid(base) } {
        Some(0) => {}
        Some(rows) => {
            let n = GRID_WRITES.fetch_add(1, Relaxed);
            if worth_a_line(n) {
                tracing::info!("full-detail reflections: the full grid written for {rows} global illumination level(s) (time {})", n + 1);
            }
        }
        None if !GRID_UNKNOWN_SAID.swap(true, Relaxed) => {
            tracing::warn!("full-detail reflections: the presets' reflection grid is neither of the build's now, left as it is");
        }
        None => {}
    }
}

/// At the entry of the reflections' frame update, hooked only with the Ultra
/// GI layer or full-detail reflections: the upscale byte, which the title's
/// time of day update has set back since the last frame's look (the source's
/// `on_sr_frame_update`).
unsafe extern "C" fn on_sr_frame_update(_regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    if base != 0 {
        look(base, Guards { upscale: true, ..Guards::NONE });
    }
}

/// At the entry of the reflections' teardown, before it frees the tile lists.
unsafe extern "C" fn on_sr_destroy(_regs: *mut Regs) {
    let base = BASE.load(Relaxed);
    if base == 0 || !TILES.load(Relaxed) {
        return;
    }
    let own = FIXES.load(Relaxed).then_some(&OWN_TILES);
    // SAFETY: `base` is the image `install` checked for this guard.
    let cleared = unsafe { part_tiles_at_teardown(base, own) };
    if cleared > 0 {
        let n = TILE_CLEARS.fetch_add(1, Relaxed);
        if worth_a_line(n) {
            let how = if own.is_some() { "parted" } else { "cleared" };
            tracing::info!(
                "ray tracing guards: {cleared} tile pointer(s) held twice {how} before the reflections' teardown (time {})",
                n + 1
            );
        }
    }
}

/// The name of a tuning in the log.
fn tuning_name(which: Which, asked: Asked) -> &'static str {
    match which {
        Which::Crisp => "Crisp",
        Which::Max => "Max",
        Which::Raw if asked.preset == Preset::Off => "CMAC_RR_DENOISER=raw",
        Which::Raw => "Raw",
        Which::RrLight => "CMAC_RR_DENOISER=light",
    }
}

/// A preset's values written, or the title's own put back when nothing asks
/// for one now (`rr_denoising`: DLSS Ray Reconstruction cleans the picture),
/// with a line in the log at each change.
fn tune_now(base: usize, asked: Asked, rr_denoising: bool) {
    let line = |text: String| {
        let n = TUNE_CHANGES.fetch_add(1, Relaxed);
        if worth_a_line(n) {
            tracing::info!("{text}");
        }
    };
    let layer_row = || {
        if q3_ready() {
            // SAFETY: `base` is the image `install` checked for the layer.
            unsafe { write_q3_row(base, asked, denoises_now(asked, rr_denoising), false) };
        }
    };
    let was = WROTE.load(Relaxed);
    match asked.tune(rr_denoising) {
        Some((which, tune)) => {
            if was == 0 {
                // SAFETY: `base` is the image `install` checked for the tuning.
                let mut own = unsafe { read_globals(base) };
                if crate::rrtitle::armed() {
                    // A raw frame holds the count at 0: the title's own is kept beside it.
                    own.spatial = SPATIAL.fresh.load(Relaxed);
                }
                *OWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(own);
            }
            // SAFETY: as above.
            let wrote = unsafe { apply_tune(base, tune) };
            if WROTE.swap(which as u32, Relaxed) != which as u32 {
                layer_row();
                line(format!("ray tracing quality: {}'s values written ({wrote} of 18 differed)", tuning_name(which, asked)));
            }
        }
        None if was != 0 => {
            WROTE.store(0, Relaxed);
            let own = *OWN.lock().unwrap_or_else(|e| e.into_inner());
            // SAFETY: as above.
            let put_back = own.map_or(0, |own| unsafe { restore_globals(base, &own) });
            layer_row();
            line(format!(
                "ray tracing quality: the game's own values put back ({put_back} of 18 differed): DLSS Ray Reconstruction does not \
                 clean the picture now"
            ));
        }
        None => {}
    }
}

/// Every frame, on the title's update thread (`crate::settings::asking`), or
/// from this module's own thread where that is not hooked: the guards'
/// look, and a preset's values.
pub fn frame() {
    let base = BASE.load(Relaxed);
    if base == 0 {
        // Nothing of this module is on; the title's reflections may still be raw.
        publish_grid(None, false);
        return;
    }
    look(base, Guards::ALL);
    if TUNING.load(Relaxed) {
        tune_now(base, asked_now(), cmac_gpu::dlss::rr_denoising());
    }
}

/// Reads this module's switches and places what they ask in the image (BLAKE3
/// `blake3_hex`, `size` bytes at `base`): see the module. One line in the log
/// for the guards, the fixes for ultra and full-detail reflections, and one
/// for each other part that is asked, whatever is done. Whether the entry of the reflections' reset is hooked, which
/// `crate::rrtitle` asks. Call before the title runs, after `settings` is
/// hooked.
///
/// # Safety
/// `base` is the mapped title image of `size` bytes; no title thread runs
/// yet.
pub unsafe fn install(blake3_hex: &str, base: usize, size: usize) -> bool {
    let (guards_wanted, unknown) = guards_asked(std::env::var("CMAC_RT_GUARDS").ok().as_deref());
    if !unknown.is_empty() {
        tracing::warn!("CMAC_RT_GUARDS: {} not understood (0, 1, or a list of vectors, upscale, tiles)", unknown.join(", "));
    }
    // SAFETY: the caller's promise.
    let guards = unsafe { place_guards(guards_wanted, blake3_hex, base, size) };
    match &guards {
        Outcome::LeftOut(_) | Outcome::Partial(_) => tracing::warn!("{}", guards_line(&guards)),
        _ => tracing::info!("{}", guards_line(&guards)),
    }
    let on = match guards {
        Outcome::On(placed) => placed,
        _ => Placed::default(),
    };

    let (fixes_wanted, unknown) = fixes_asked(std::env::var("CMAC_RT_ULTRA_FIXES").ok().as_deref());
    if let Some(word) = unknown {
        tracing::warn!("CMAC_RT_ULTRA_FIXES={word}: expected 1 or 0; left on");
    }
    // SAFETY: the caller's promise.
    let fixes = unsafe { place_fixes(fixes_wanted, on.guards, blake3_hex, base, size) };
    match &fixes {
        // With guards that are not all in their own line has said why.
        Layer::LeftOut(_) if on.guards == Guards::ALL => tracing::warn!("{}", fixes_line(&fixes)),
        _ => tracing::info!("{}", fixes_line(&fixes)),
    }
    let fixes = fixes == Layer::On;

    let mut asked = Asked::read(|name| std::env::var(name).ok(), |why| tracing::warn!("{why}"));
    // Before the experimental layer writes one of the values this compares.
    // SAFETY: the caller's promise.
    let quality = unsafe { place_quality(asked, blake3_hex, base, size) };
    match &quality {
        Quality::Off => tracing::debug!("{}", quality_line(asked, &quality)),
        Quality::LeftOut(_) => tracing::warn!("{}", quality_line(asked, &quality)),
        _ => tracing::info!("{}", quality_line(asked, &quality)),
    }
    let tuning = quality == Quality::On && asked.tunes();
    if quality != Quality::On {
        // What is left out is not written, so the ultra row is not to follow it.
        (asked.preset, asked.rr) = (Preset::Off, RrDenoiser::Stock);
    }
    // SAFETY: the caller's promise.
    let layer = unsafe { place_layer(asked, on.guards, asked.denoises(false), fixes, blake3_hex, base, size) };
    match &layer {
        Layer::Off => tracing::debug!("{}", layer_line(asked, &layer)),
        Layer::LeftOut(_) => tracing::warn!("{}", layer_line(asked, &layer)),
        _ => tracing::info!("{}", layer_line(asked, &layer)),
    }
    // SAFETY: the caller's promise.
    let full = unsafe { place_full(asked.full, on.guards, layer == Layer::On, blake3_hex, base, size) };
    match &full {
        Layer::LeftOut(_) => tracing::warn!("{}", full_line(asked.full, &full)),
        _ => tracing::info!("{}", full_line(asked.full, &full)),
    }
    if full != Layer::On {
        asked.full = FullGrid::Off;
    }
    if asked.experimental && quality == Quality::On {
        // SAFETY: the caller's promise, checked by `place_quality`.
        let written = unsafe { write_high_row(base, asked.atlas_32) };
        match &written {
            Ok(()) => tracing::info!("{}", high_row_line(asked, &written, layer == Layer::On)),
            Err(_) => tracing::warn!("{}", high_row_line(asked, &written, layer == Layer::On)),
        }
        EXPERIMENTAL.store(written.is_ok(), Relaxed);
    }

    let reset_hooked = on.guards.vectors || on.guards.upscale;
    if !on.guards.any() && !tuning {
        return reset_hooked;
    }
    VECTORS.store(on.guards.vectors, Relaxed);
    ROW_WATCHED.store(on.row_writable, Relaxed);
    UPSCALE.store(on.guards.upscale, Relaxed);
    TILES.store(on.guards.tiles, Relaxed);
    ASKED.store(asked.bits(), Relaxed);
    TUNING.store(tuning, Relaxed);
    FIXES.store(fixes, Relaxed);
    Q3_READY.store(layer == Layer::On, Release);
    BASE.store(base, Relaxed);
    if layer == Layer::On {
        look(base, Guards { upscale: true, ..Guards::NONE });
    }
    if !(reset_hooked || tuning) || crate::settings::live() {
        return reset_hooked;
    }
    tracing::info!("ray tracing guards: the settings update is not watched: looked at by a thread, four times a second");
    let started = std::thread::Builder::new().name("cmac-rt-guards".to_owned()).spawn(|| {
        loop {
            frame();
            std::thread::sleep(Duration::from_millis(250));
        }
    });
    if let Err(error) = started {
        tracing::warn!("ray tracing guards: not looked at while the game runs, their thread did not start: {error}");
    }
    reset_hooked
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
    };

    /// The image's size: past the last address used.
    const IMAGE: usize = 0x877_0000;
    const PAGE: usize = 0x1000;
    const OTHER_BUILD: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    /// No byte changed.
    const NONE: [(usize, usize); 0] = [];

    /// The title's code as the build has it (this repository's
    /// `mudskipper-loader` `rt_gi_gate.rs`): the preset getter whole, and the
    /// level read and preset call of the reflection pass and of its barriers.
    const GETTER_CODE: [u8; 28] = [
        0x83, 0xf9, 0x03, 0xb8, 0x03, 0x00, 0x00, 0x00, 0x0f, 0x4c, 0xc1, 0x89, 0xc1, 0xc1, 0xf9, 0x1f, 0xc4, 0xe2, 0x70, 0xf2,
        0xc8, 0x48, 0x8d, 0x05, 0x34, 0xb9, 0x6f, 0x01,
    ];
    const PASS_GATE: usize = 0x359_9017;
    const PASS_GATE_CODE: [u8; 11] = [0x8b, 0x0d, 0xd7, 0x4e, 0x5b, 0x03, 0xe8, 0xee, 0x8d, 0xeb, 0x01];
    const BARRIER_GATE: usize = 0xa5_2dbf;
    const BARRIER_GATE_CODE: [u8; 11] = [0x8b, 0x0d, 0x2f, 0xb1, 0x0f, 0x06, 0xe8, 0x46, 0xf0, 0x9f, 0x04];

    /// The title's own store of the upscale byte (the source's site `upscale_store`).
    const UPSCALE_STORE_CODE: [u8; 7] = [0x0f, 0x97, 0x05, 0xdd, 0x28, 0x56, 0x05];

    /// The reset's sharing of the tile lists, and the size of the probe
    /// buffers with the read of the clamp before it (read in the build's image).
    const SHARE_CODE: [(usize, [u8; 7]); 4] = [
        (0x1ee_ce61, [0x48, 0x8d, 0x05, 0x18, 0x18, 0x88, 0x06]),
        (0x1ee_ce68, [0x48, 0x8d, 0x0d, 0xd1, 0x17, 0x88, 0x06]),
        (0x1ee_ce6f, [0x48, 0x8d, 0x35, 0xea, 0x17, 0x88, 0x06]),
        (0x1ee_ce8a, [0x48, 0x8d, 0x05, 0x0f, 0x18, 0x88, 0x06]),
    ];
    const PROBE_CLAMP_CODE: [u8; 7] = [0x44, 0x8b, 0x3d, 0x42, 0x5c, 0xc6, 0x04];

    const LIVE_ROUGH_MADE_UP: [f32; 4] = [0.5, 0.75, 0.0, 0.0];

    /// A made-up title image: its whole range reserved, and only the pages
    /// this module may touch made real, so a read or a write anywhere else
    /// ends the test with a fault. It holds the build's bytes at every
    /// checked place.
    struct Fake {
        base: usize,
        pages: Vec<usize>,
    }

    impl Fake {
        fn new() -> Fake {
            // SAFETY: a fresh reservation of ours.
            let base = unsafe { VirtualAlloc(std::ptr::null(), IMAGE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
            assert_ne!(base, 0, "no room for a made-up image");
            let mut f = Fake { base, pages: Vec::new() };
            let code: [(usize, &[u8]); 7] = [
                (GETTER, &GETTER_CODE),
                (PASS_GATE, &PASS_GATE_CODE),
                (BARRIER_GATE, &BARRIER_GATE_CODE),
                (SR_RESET, &SR_RESET_ENTRY),
                (SR_DESTROY, &SR_DESTROY_ENTRY),
                (SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY),
                (UPSCALE_STORE.0, &UPSCALE_STORE_CODE),
            ];
            for (at, bytes) in code {
                f.commit(at, bytes.len());
                f.put_bytes(at, bytes);
            }
            for (at, bytes) in SHARE_CODE.into_iter().chain([(PROBE_CLAMP_USE.0, PROBE_CLAMP_CODE), (PROBE_SIZE, PROBE_SIZE_CODE)]) {
                f.commit(at, bytes.len());
                f.put_bytes(at, &bytes);
            }
            // The presets, the tuning values after them, the local shadows',
            // the reflections' own state.
            f.commit(TABLE, 4 * ROW);
            f.commit(GI_SCREEN_WEIGHT, SR_SPATIAL + 4 - GI_SCREEN_WEIGHT);
            f.commit(LS_BLEND, LS_BASE2 + 4 - LS_BLEND);
            f.commit(LIVE_REMAP[0], 0x30);
            f.commit(TILE_BUF_A, TILE_VIEW_B + TILE_SLOTS * 8 - TILE_BUF_A);
            for row in [Q2, Q3] {
                f.put_bytes(row + ROW_FEATURES, &ROW_FEATURE_BYTES);
            }
            for at in Q3_ROUGH.into_iter().chain(Q3_REMAP) {
                f.put(at, [1.0f32; 4]);
            }
            for row in 0..4 {
                f.put(TABLE + row * ROW + ROW_GRID, if row < 3 { HALF_GRID } else { FULL_GRID });
            }
            for at in Q3_REMAP {
                f.put(at - 2 * ROW, MEDIUM_REMAP);
            }
            for at in LIVE_ROUGH {
                f.put(at, LIVE_ROUGH_MADE_UP);
            }
            for (at, want, _) in SR_BLOCK.into_iter().chain(TUNE_STOCK).chain(LAYER_STOCK) {
                match want {
                    Want::F(v) => f.put(at, v),
                    Want::I(v) => f.put(at, v),
                }
            }
            f.put(SR_UPSCALE, 1u8);
            f.put(GI_TIER, 2i32);
            f.put(SR_DENOISE, STOCK_DENOISE);
            f.put(Q3 + ROW_ATLAS, 32i32);
            f
        }

        /// Makes the pages of `[rva, rva + len)` real.
        fn commit(&mut self, rva: usize, len: usize) {
            let mut page = rva & !(PAGE - 1);
            while page < rva + len {
                if !self.pages.contains(&page) {
                    // SAFETY: a page of our own reservation.
                    let got = unsafe { VirtualAlloc((self.base + page) as *const _, PAGE, MEM_COMMIT, PAGE_READWRITE) };
                    assert!(!got.is_null(), "page {page:#x} not made");
                    self.pages.push(page);
                    self.pages.sort_unstable();
                }
                page += PAGE;
            }
        }

        /// Lets the page of `rva` be run as code.
        fn executable(&self, rva: usize) {
            let mut old = 0;
            // SAFETY: a page of ours, made real above.
            let done = unsafe { VirtualProtect((self.base + (rva & !(PAGE - 1))) as *const _, PAGE, PAGE_EXECUTE_READWRITE, &mut old) };
            assert_ne!(done, 0, "page of {rva:#x} not made executable");
        }

        fn put<T: Copy>(&self, rva: usize, v: T) {
            // SAFETY: a page made real above (a fault otherwise).
            unsafe { at::<T>(self.base, rva).write_unaligned(v) };
        }

        fn put_bytes(&self, rva: usize, bytes: &[u8]) {
            // SAFETY: as `put`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + rva) as *mut u8, bytes.len()) };
        }

        fn get<T: Copy>(&self, rva: usize) -> T {
            // SAFETY: as `put`.
            unsafe { at::<T>(self.base, rva).read_unaligned() }
        }

        fn bytes(&self, rva: usize, len: usize) -> Vec<u8> {
            // SAFETY: as `put`.
            unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) }.to_vec()
        }

        /// Every real page's bytes, in the order of the pages.
        fn all(&self) -> Vec<u8> {
            self.pages.iter().flat_map(|page| self.bytes(*page, PAGE)).collect()
        }

        /// The runs of bytes that differ from `before` (a [`Fake::all`]):
        /// where each starts and how long it is.
        fn changed(&self, before: &[u8]) -> Vec<(usize, usize)> {
            let now = self.all();
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for (i, page) in self.pages.iter().enumerate() {
                for k in 0..PAGE {
                    if now[i * PAGE + k] != before[i * PAGE + k] {
                        let at = page + k;
                        match runs.last_mut() {
                            Some((start, len)) if *start + *len == at => *len += 1,
                            _ => runs.push((at, 1)),
                        }
                    }
                }
            }
            runs
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            // SAFETY: our own reservation.
            unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
        }
    }

    /// Every run lies inside one of `allowed` (where, how many bytes).
    fn inside(runs: &[(usize, usize)], allowed: &[(usize, usize)]) -> bool {
        runs.iter().all(|(at, len)| allowed.iter().any(|(a, l)| a <= at && at + len <= a + l))
    }

    const ROW_VECTORS: (usize, usize) = (Q3 + 0x60, 0x50);
    const RESET_JUMP: (usize, usize) = (SR_RESET, SR_RESET_ENTRY.len());
    const DESTROY_JUMP: (usize, usize) = (SR_DESTROY, SR_DESTROY_ENTRY.len());
    const FRAME_JUMP: (usize, usize) = (SR_FRAME_UPDATE, SR_FRAME_UPDATE_ENTRY.len());

    /// A jump to a thunk, then no-ops to the end of the bytes it replaced.
    fn is_jump(f: &Fake, at: usize, len: usize) -> bool {
        let b = f.bytes(at, len);
        b[0] == 0xe9 && b[5..].iter().all(|x| *x == 0x90)
    }

    fn only(vectors: bool, upscale: bool, tiles: bool) -> Guards {
        Guards { vectors, upscale, tiles }
    }

    /// What `CMAC_RT_QUALITY` alone asks for.
    fn preset(value: &str) -> Asked {
        let (preset, explicit) = quality_asked(Some(value)).unwrap();
        Asked { preset, explicit, ..Asked::default() }
    }

    /// What a start reads from these switches, with what it says about them.
    fn read_from(switches: &[(&str, &str)]) -> (Asked, Vec<String>) {
        let mut said = Vec::new();
        let value = |name: &str| switches.iter().find(|(n, _)| *n == name).map(|(_, v)| (*v).to_owned());
        (Asked::read(value, |line| said.push(line)), said)
    }

    /// The layer placed on a made-up image whose guards are in.
    fn place_the_layer(f: &Fake, asked: Asked) -> Layer {
        // SAFETY: the made-up image.
        unsafe {
            assert!(matches!(place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE), Outcome::On(_)));
            place_layer(asked, Guards::ALL, asked.denoises(false), false, RETAIL_BUILD, f.base, IMAGE)
        }
    }

    /// The probes and the caps of the ultra row, its atlas, and the clamp.
    fn ultra_row(f: &Fake) -> (i32, i32, f32, [i32; 3], i32, i32) {
        (
            f.get(Q3_PROBE_SPACING),
            f.get(Q3_PROBE_MULT),
            f.get(Q3_PROBE_SCALE),
            Q3_CAPS.map(|at| f.get(at)),
            f.get(Q3 + ROW_ATLAS),
            f.get(PROBE_CLAMP),
        )
    }

    /// The row as the build has it.
    const ULTRA_ROW: (i32, i32, f32, [i32; 3], i32, i32) = (8, 1, 4.0, [16; 3], 32, 32);

    // ------------------------------------------------ the source's tests

    /// The source's `the_presets_keep_the_values_in_range`.
    #[test]
    fn the_presets_keep_their_values_in_range() {
        for t in [CRISP, MAX, RAW] {
            assert!(t.ramp >= 1.0 && t.min_blend <= 0.5 && t.trace_scale <= 3.0);
            assert!(t.hyst.iter().all(|h| (0.5..1.0).contains(h)));
        }
        assert!(!RAW.denoise && RAW.spatial == 0);
        assert_eq!((CRISP.spatial, CRISP.trace_scale, CRISP.screen_hyst), (2, 1.5, 0.94));
        assert!(CRISP.denoise && MAX.denoise);
        assert_eq!(CRISP.ls, STOCK_LS, "the local shadows are held at the build's");
    }

    /// The source's
    /// `rr_light_keeps_the_reflection_resolve_running_over_stock_gi_and_local_shadows`.
    #[test]
    fn rr_light_keeps_the_reflection_denoiser_over_the_builds_own_light() {
        const { assert!(RR_LIGHT.denoise && RR_LIGHT.spatial > 0) };
        let own = |at: usize| TUNE_STOCK.iter().find(|(a, ..)| *a == at).map(|(_, want, _)| *want);
        assert_eq!(own(GI_SCREEN_HYST), Some(Want::F(RR_LIGHT.screen_hyst)));
        assert_eq!(own(GI_SCREEN_WEIGHT), Some(Want::F(RR_LIGHT.screen_weight)));
        assert_eq!([GI_HYST1, GI_HYST2, GI_HYST3].map(own), RR_LIGHT.hyst.map(|h| Some(Want::F(h))));
        assert_eq!((own(GI_ITERS), own(GI_BATCH)), (Some(Want::I(RR_LIGHT.iters)), Some(Want::I(RR_LIGHT.batch as i32))));
        assert_eq!((RR_LIGHT.trace_scale, RR_LIGHT.ls), (1.0, STOCK_LS));
    }
    /// The source's `the_safe_vectors_are_finite_and_the_stock_one_is_not`.
    #[test]
    fn the_safe_vectors_are_finite_and_the_stock_one_is_not() {
        assert!(degenerate([1.0; 4]));
        for v in [SAFE_ROUGH, SAFE_REMAP] {
            assert!(!degenerate(v));
            assert!((1.0 / (v[1] - v[0])).is_finite());
        }
        assert!(degenerate([f32::NAN, 1.0, 1.0, 1.0]) && degenerate([0.0, f32::INFINITY, 0.0, 0.0]));
        assert!(!degenerate([0.0; 4]) && !degenerate(LIVE_ROUGH_MADE_UP));
    }

    /// The source's `writes_only_what_differs_and_reads_back`.
    #[test]
    fn writes_only_what_differs_and_reads_back() {
        let mut mem = vec![0u128; 4];
        let base = mem.as_mut_ptr() as usize;
        // SAFETY: our own vector, 64 bytes, aligned for every type written.
        unsafe {
            assert!(write(base, 16, [1.0f32; 4]));
            assert_eq!(read::<[f32; 4]>(base, 16), [1.0; 4]);
            assert!(!write(base, 16, [1.0f32; 4]), "the same value is not written again");
            assert!(write(base, 16, SAFE_ROUGH));
            assert_eq!(read::<[f32; 4]>(base, 16), SAFE_ROUGH);
        }
        assert_eq!((mem[0], mem[2], mem[3]), (0, 0, 0));
    }

    /// After the source's `mode_selection_defaults_off_and_supports_all_modes`:
    /// the tuning is off unless asked, every value of the source's row has the
    /// source's meaning, and the guards are on unless turned off.
    #[test]
    fn the_switches_are_read() {
        for off in [None, Some(""), Some("  "), Some("off"), Some("OFF"), Some("0"), Some("false"), Some("no")] {
            assert_eq!(quality_asked(off), Ok((Preset::Off, false)), "{off:?}");
        }
        for (value, preset, tune) in [
            ("crisp", Preset::Crisp, (Which::Crisp, CRISP)),
            (" Crisp ", Preset::Crisp, (Which::Crisp, CRISP)),
            ("auto", Preset::Auto, (Which::Crisp, CRISP)),
            ("max", Preset::Max, (Which::Max, MAX)),
            ("RAW", Preset::Raw, (Which::Raw, RAW)),
            ("rr", Preset::Raw, (Which::Raw, RAW)),
        ] {
            assert_eq!(quality_asked(Some(value)), Ok((preset, true)), "{value}");
            assert_eq!(preset.tune(), Some(tune), "{value}");
        }
        for keep in ["stock", "STOCK", "keep"] {
            assert_eq!(quality_asked(Some(keep)), Ok((Preset::Off, true)), "{keep}");
        }
        assert_eq!(Preset::Off.tune(), None);
        for other in ["1", "on", "unknown"] {
            assert_eq!(quality_asked(Some(other)), Err(other.to_owned()), "{other}");
        }        for all in [None, Some(""), Some(" "), Some("1"), Some("on"), Some("ALL"), Some("true")] {
            assert_eq!(guards_asked(all), (Guards::ALL, Vec::new()), "{all:?}");
        }
        for none in ["0", "off", " OFF ", "false", "no", "none"] {
            assert_eq!(guards_asked(Some(none)), (Guards::NONE, Vec::new()), "{none}");
        }
        assert_eq!(guards_asked(Some("vectors")), (only(true, false, false), Vec::new()));
        assert_eq!(guards_asked(Some("Tiles, upscale")), (only(false, true, true), Vec::new()));
        assert_eq!(guards_asked(Some("vectors+tiles")), (only(true, false, true), Vec::new()));
        assert_eq!(guards_asked(Some("vectors,tyles")), (only(true, false, false), vec!["tyles".to_owned()]));
        // No guard named: all stay on, and the word is said.
        assert_eq!(guards_asked(Some("of")), (Guards::ALL, vec!["of".to_owned()]));
    }

    /// With none of the switches set nothing beside the guards is asked, and
    /// nothing is said; the source's defaults, each.
    #[test]
    fn everything_but_the_guards_is_off_unless_asked() {
        let (asked, said) = read_from(&[]);
        assert_eq!(asked, Asked::default());
        assert!(said.is_empty(), "{said:?}");
        assert_eq!((asked.preset, asked.explicit, asked.rr), (Preset::Off, false, RrDenoiser::Stock));
        assert_eq!((asked.gi_ultra, asked.experimental, asked.probes, asked.atlas_32), (false, false, Probes::Every32, false));
        assert!(!asked.tunes() && asked.denoises(true) && asked.denoises(false));
        assert_eq!((asked.tune(false), asked.tune(true)), (None, None));
        // The source's `experimental_rt_defaults_off_unless_explicitly_opted_in` and
        // `probe_atlas_32_defaults_off_to_protect_interior_mirrors`.
        for name in ["CMAC_RT_EXPERIMENTAL", "CMAC_RT_GI_ULTRA", "CMAC_RT_PROBE_ATLAS_32"] {
            let on = |value: &str| {
                let (asked, _) = read_from(&[(name, value)]);
                [asked.experimental, asked.gi_ultra, asked.atlas_32].iter().filter(|x| **x).count()
            };
            for off in ["", "default", "auto", "off", "0", "false", "typo", "16"] {
                assert_eq!(on(off), 0, "{name}={off}");
            }
            for yes in ["1", "on", "true", " ON "] {
                assert_eq!(on(yes), 1, "{name}={yes}");
            }
        }
        // The source's `rr_denoiser_defaults_to_stock_and_parses_light_and_raw`.
        for stock in ["", "stock", "off", "1", "bogus"] {
            assert_eq!(read_from(&[("CMAC_RR_DENOISER", stock)]).0.rr, RrDenoiser::Stock, "{stock}");
        }
        assert_eq!(read_from(&[("CMAC_RR_DENOISER", " Light ")]).0.rr, RrDenoiser::Light);
        assert_eq!(read_from(&[("CMAC_RR_DENOISER", "RAW")]).0.rr, RrDenoiser::Raw);
        // The source's `q3_probes`.
        for (value, row) in [("32", (32, 4, 2.0)), ("16", (16, 2, 2.0)), ("8", (8, 1, 4.0)), ("4", (32, 4, 2.0))] {
            assert_eq!(read_from(&[("CMAC_RT_Q3_PROBES", value)]).0.probes.row(), row, "{value}");
        }
    }

    /// A word not understood is said with its switch, and what it is left at.
    #[test]
    fn a_word_not_understood_is_said() {
        let names = [
            "CMAC_RT_QUALITY",
            "CMAC_RR_DENOISER",
            "CMAC_RT_Q3_PROBES",
            "CMAC_RT_GI_ULTRA",
            "CMAC_RT_EXPERIMENTAL",
            "CMAC_RT_PROBE_ATLAS_32",
            "CMAC_FULL_REFLECTIONS",
        ];
        for name in names {
            let (asked, said) = read_from(&[(name, "typo")]);
            assert_eq!(said.len(), 1, "{name}: {said:?}");
            assert!(said[0].starts_with(&format!("{name}=typo: expected ")) && said[0].contains("; left "), "{said:?}");
            assert_eq!(asked, Asked { explicit: name == "CMAC_RT_QUALITY", ..Asked::default() }, "{name}");
        }
    }

    /// What the hooks read is what was asked, for every mix of it.
    #[test]
    fn what_is_asked_goes_through_one_number() {
        for preset in Preset::ALL {
            for rr in [RrDenoiser::Stock, RrDenoiser::Light, RrDenoiser::Raw] {
                for probes in [Probes::Every32, Probes::Every16, Probes::Every8] {
                    for flags in 0..16u32 {
                        let [explicit, gi_ultra, experimental, atlas_32] = [1, 2, 4, 8].map(|bit| flags & bit != 0);
                        for full in [FullGrid::Off, FullGrid::On, FullGrid::GridOnly] {
                            let asked = Asked { preset, explicit, rr, gi_ultra, experimental, probes, atlas_32, full };
                            assert_eq!(Asked::of(asked.bits()), asked);
                        }
                    }
                }
            }
        }
        assert_eq!(Asked::default().bits(), 0);
    }

    /// The source's
    /// `rr_keeps_the_stock_reflection_denoiser_unless_an_rr_denoiser_or_preset_is_asked`.
    #[test]
    fn ray_reconstruction_keeps_the_titles_denoiser_unless_another_is_asked() {
        let asked = |quality: &str, rr: RrDenoiser| Asked { rr, ..preset(quality) };
        for off in ["", "   ", "off", "OFF", "0", "false"] {
            for rr in [RrDenoiser::Stock, RrDenoiser::Light, RrDenoiser::Raw] {
                assert_eq!(asked(off, rr).tune(false), None, "{off:?} {rr:?}");
                assert_eq!(asked(off, rr).tunes(), rr != RrDenoiser::Stock);
            }
            assert_eq!(asked(off, RrDenoiser::Stock).tune(true), None);
            assert_eq!(asked(off, RrDenoiser::Light).tune(true), Some((Which::RrLight, RR_LIGHT)));
            assert_eq!(asked(off, RrDenoiser::Raw).tune(true), Some((Which::Raw, RAW)));
        }
        for keep in ["stock", "STOCK", "keep"] {
            for rr in [RrDenoiser::Stock, RrDenoiser::Light, RrDenoiser::Raw] {
                assert_eq!(asked(keep, rr).tune(true), None, "{keep:?} {rr:?}");
                assert!(!asked(keep, rr).tunes());
            }
        }
        for rr in [RrDenoiser::Stock, RrDenoiser::Light, RrDenoiser::Raw] {
            for denoising in [false, true] {
                // Crisp cleans less than the title does: only where Ray Reconstruction does the rest.
                for crisp in ["crisp", "auto"] {
                    assert_eq!(asked(crisp, rr).tune(denoising), denoising.then_some((Which::Crisp, CRISP)), "{crisp}");
                    assert!(asked(crisp, rr).tunes() && asked(crisp, rr).denoises(denoising));
                }
                assert_eq!(asked("max", rr).tune(denoising), Some((Which::Max, MAX)));
                assert_eq!(asked("raw", rr).tune(denoising), Some((Which::Raw, RAW)));
            }
        }
        assert!(!asked("raw", RrDenoiser::Stock).denoises(false) && !asked("", RrDenoiser::Raw).denoises(true));
        assert!(asked("", RrDenoiser::Raw).denoises(false) && asked("", RrDenoiser::Light).denoises(true));
    }

    // ------------------------------------------------ the addresses

    /// The title's own instructions, as the build has them, name the preset
    /// table, the level and the getter this module uses (after
    /// `rt_gi_gate.rs`'s `the_code_names_the_table_and_the_level`), and the
    /// rows and vectors are the source's.
    #[test]
    fn the_code_names_the_table_and_the_level() {
        let f = Fake::new();
        // SAFETY: the made-up image; every place read is real.
        assert_eq!(unsafe { table_checks(Image { base: f.base, size: IMAGE }) }, Ok(()));
        assert_eq!(GETTER_CODE[..21], GETTER_ENTRY);
        assert_eq!((Q2, Q3), (0x6b4_d960, 0x6b4_da60), "the source's Q2 and Q3");
        assert_eq!(Q3_ROUGH, [0x6b4_dac0, 0x6b4_dad0]);
        assert_eq!(Q3_REMAP, [0x6b4_dae0, 0x6b4_daf0, 0x6b4_db00]);
        // The vectors end before the row's feature bytes begin.
        assert!(Q3_REMAP[2] + 16 <= Q3 + ROW_FEATURES);
    }

    /// As `crate::weather`'s `the_checked_sites_are_consistent`: the places
    /// are apart, inside the image and aligned for what is read there.
    #[test]
    fn the_checked_sites_are_consistent() {
        let mut sites: Vec<(usize, usize)> = USES.iter().map(|u| (u.0, u.1)).collect();
        sites.extend([(GETTER, GETTER_ENTRY.len()), RESET_JUMP, DESTROY_JUMP]);
        sites.extend([(Q2 + ROW_FEATURES, 7), (Q3 + ROW_FEATURES, 7), ROW_VECTORS]);
        sites.extend(LIVE_ROUGH.iter().chain(&LIVE_REMAP).map(|at| (*at, 16)));
        sites.extend([(GI_TIER, 4), (SR_UPSCALE, 1)]);
        sites.extend(TILE_PAIRS.iter().flat_map(|(a, b)| [(*a, TILE_SLOTS * 8), (*b, TILE_SLOTS * 8)]));
        sites.extend(TUNE_WRITES);
        sites.extend([(Q2 + ROW_STEPS, 4), (Q2 + 0x70, 8), (Q2 + ROW_ATLAS, 4)]);
        sites.extend(LAYER_WRITES);
        sites.extend([(UPSCALE_STORE.0, UPSCALE_STORE.1), FRAME_JUMP]);
        sites.extend(SHARE_USES.iter().chain([&PROBE_CLAMP_USE]).map(|u| (u.0, u.1)));
        sites.push((PROBE_SIZE, PROBE_SIZE_CODE.len()));
        sites.extend((0..4).map(|row| (TABLE + row * ROW + ROW_GRID, size_of::<Grid>())));
        sites.extend(Q3_REMAP.iter().map(|at| (at - 2 * ROW, 16)));
        sites.sort_unstable();
        for pair in sites.windows(2) {
            assert!(pair[0].0 + pair[0].1 <= pair[1].0, "{:#x?} and {:#x?} overlap", pair[0], pair[1]);
        }
        assert!(sites.iter().all(|(at, len)| at + len <= IMAGE));
        for (at, want, what) in SR_BLOCK.iter().chain(&TUNE_STOCK).chain(&LAYER_STOCK) {
            assert_eq!(at % 4, 0, "{what}");
            let written = TUNE_WRITES.iter().chain(&LAYER_WRITES).any(|(a, l)| *a <= *at && *at + 4 <= *a + *l);
            assert!(written || (Q2..Q2 + ROW).contains(at), "{what}: {want:?}");
        }
        for at in Q3_ROUGH.iter().chain(&Q3_REMAP).chain(&LIVE_ROUGH).chain(&LIVE_REMAP) {
            assert_eq!(at % 4, 0, "{at:#x}");
        }
        for (a, b) in TILE_PAIRS {
            assert_eq!((a % 8, b % 8), (0, 0));
        }
        // Whole instructions, as the hook needs them (at least a jump's five bytes).
        assert!(SR_RESET_ENTRY.len() >= 5 && SR_DESTROY_ENTRY.len() >= 5 && SR_FRAME_UPDATE_ENTRY.len() >= 5);
        // The source's `the_frame_update_entry_is_three_whole_instructions_of_the_retail_build`.
        assert_eq!((SR_FRAME_UPDATE, SR_FRAME_UPDATE_ENTRY), (0x22_aee0, [0x56, 0x53, 0x48, 0x83, 0xec, 0x28]));
        // The source's numbers for the ultra row and the clamp.
        assert_eq!((Q3_CAPS, PROBE_CLAMP), ([0x6b4_da8c, 0x6b4_da90, 0x6b4_da98], 0x6b4_dc88));
        assert_eq!(RETAIL_BUILD, cmac_game::KNOWN_BUILDS[0].blake3);
    }

    // ------------------------------------------------ nothing placed

    /// On another build nothing is read (no page of the image is even
    /// there) and nothing is written.
    #[test]
    fn another_build_places_nothing() {
        // SAFETY: a reservation with no page made real: any read faults.
        let base = unsafe { VirtualAlloc(std::ptr::null(), IMAGE, MEM_RESERVE, PAGE_NOACCESS) } as usize;
        assert_ne!(base, 0);
        // SAFETY: nothing is read on another build.
        unsafe {
            assert_eq!(place_guards(Guards::ALL, OTHER_BUILD, base, IMAGE), Outcome::OtherBuild);
            assert_eq!(place_quality(preset("crisp"), OTHER_BUILD, base, IMAGE), Quality::OtherBuild);
            let layer = Asked { gi_ultra: true, ..Asked::default() };
            assert_eq!(place_layer(layer, Guards::ALL, true, true, OTHER_BUILD, base, IMAGE), Layer::OtherBuild);
            assert!(layer_line(layer, &Layer::OtherBuild).ends_with("nothing written"));
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
        assert!(guards_line(&Outcome::OtherBuild).ends_with("nothing placed"));
        assert!(quality_line(preset("max"), &Quality::OtherBuild).ends_with("nothing written"));
        // The build's own hash, in either case, is taken.
        let f = Fake::new();
        // SAFETY: the made-up image.
        let on = unsafe { place_guards(only(false, true, false), &RETAIL_BUILD.to_ascii_uppercase(), f.base, IMAGE) };
        assert!(matches!(on, Outcome::On(_)), "{on:?}");
    }

    /// With the switch off nothing is read or written, whatever the build.
    #[test]
    fn the_off_switch_places_nothing() {
        let (asked, _) = guards_asked(Some("0"));
        // SAFETY: a null image is never read with nothing asked.
        unsafe {
            assert_eq!(place_guards(asked, RETAIL_BUILD, 0, 0), Outcome::Off);
            assert_eq!(place_quality(Asked::default(), RETAIL_BUILD, 0, 0), Quality::Off);
            assert_eq!(place_quality(preset("keep"), RETAIL_BUILD, 0, 0), Quality::Off);
            assert_eq!(place_layer(Asked::default(), Guards::ALL, true, true, RETAIL_BUILD, 0, 0), Layer::Off);
        }
        // The build's image with the guards off and Crisp not asked: untouched.
        let f = Fake::new();
        let before = f.all();
        // SAFETY: the made-up image.
        unsafe {
            assert_eq!(place_guards(asked, RETAIL_BUILD, f.base, IMAGE), Outcome::Off);
            assert_eq!(place_quality(preset(""), RETAIL_BUILD, f.base, IMAGE), Quality::Off);
        }
        assert_eq!(f.changed(&before), NONE);
        assert_eq!(guards_line(&Outcome::Off), "ray tracing guards: off (CMAC_RT_GUARDS=0), nothing placed");
    }

    /// One byte that is not the build's, at any checked place, places
    /// nothing of the guards and leaves every byte as it was.
    #[test]
    fn one_byte_off_places_nothing_of_the_guards() {
        let f = Fake::new();
        let mut places: Vec<(usize, &str)> = Vec::new();
        // The instructions' first bytes and their displacements, the getter, both rows' bytes.
        for (at, len, ..) in USES {
            places.extend([(at, "an instruction's first byte"), (at + len - 1, "an instruction's displacement")]);
        }
        places.extend([(GETTER, "the getter's first byte"), (GETTER + 20, "the getter's last checked byte")]);
        places.extend([(Q2 + ROW_FEATURES, "the high row's bytes"), (Q3 + ROW_FEATURES + 6, "the ultra row's bytes")]);
        // The hooked functions, first and last byte.
        places.extend([(SR_RESET, "the reset"), (SR_RESET + 6, "the reset"), (SR_DESTROY, "the teardown"), (SR_DESTROY + 15, "the teardown")]);
        // Each vector of the ultra row, a byte of each of its numbers.
        for at in Q3_ROUGH.into_iter().chain(Q3_REMAP) {
            places.extend([(at + 3, "a row vector"), (at + 7, "a row vector"), (at + 11, "a row vector"), (at + 15, "a row vector")]);
        }
        // The build's tuning values beside the byte and the live vectors (the exponent's byte).
        places.extend(SR_BLOCK.iter().map(|(at, ..)| (at + 3, "a tuning value")));
        places.extend([(SR_UPSCALE, "the upscale switch")]);
        // A tile pointer that is not empty.
        for (a, b) in TILE_PAIRS {
            places.extend([(a, "a tile pointer"), (a + 16, "a tile pointer"), (b + 8, "a tile pointer"), (b + 23, "a tile pointer")]);
        }
        let before = f.all();
        for (at, what) in places {
            let was: u8 = f.get(at);
            f.put(at, was ^ 0x41);
            // SAFETY: the made-up image.
            let outcome = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
            assert!(matches!(outcome, Outcome::LeftOut(_)), "{what} at {at:#x}: {outcome:?}");
            assert!(guards_line(&outcome).starts_with("ray tracing guards: left out, nothing placed: "), "{what}");
            f.put(at, was);
            assert_eq!(f.changed(&before), NONE, "{what} at {at:#x}");
        }
        // What is not a number, or not an ordinary one, in a live vector; a level that is none.
        for at in LIVE_ROUGH.into_iter().chain(LIVE_REMAP) {
            for bad in [f32::NAN, f32::INFINITY, f32::from_bits(1), f32::from_bits(0x7ff6), 1e9] {
                let was: [f32; 4] = f.get(at);
                f.put(at + 8, bad);
                // SAFETY: the made-up image.
                let outcome = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
                assert!(matches!(outcome, Outcome::LeftOut(_)), "{bad} at {at:#x}: {outcome:?}");
                f.put(at, was);
                assert_eq!(f.changed(&before), NONE);
            }
        }
        for tier in [-1i32, 4, 0x3f80_0000] {
            f.put(GI_TIER, tier);
            // SAFETY: the made-up image.
            let outcome = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
            assert!(matches!(outcome, Outcome::LeftOut(_)), "level {tier}: {outcome:?}");
            f.put(GI_TIER, 2i32);
            assert_eq!(f.changed(&before), NONE);
        }
        // The image cut short of a place: nothing read past its end, nothing placed.
        // SAFETY: the made-up image, taken as shorter than it is.
        let short = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, TILE_VIEW_B) };
        assert!(matches!(short, Outcome::LeftOut(_)), "{short:?}");
        assert_eq!(f.changed(&before), NONE);
        // And with every byte the build's again, all three are placed.
        // SAFETY: the made-up image.
        let on = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(on, Outcome::On(Placed { guards: Guards::ALL, live_fixed: 0, row_writable: true }));
    }

    /// A guard not asked for is not checked: its places may differ.
    #[test]
    fn a_guard_left_out_by_the_switch_is_not_checked_or_written() {
        let f = Fake::new();
        f.put(TILE_BUF_B, 0x1234_5678u64);
        f.put(SR_DESTROY, 0xccu8);
        let before = f.all();
        let (asked, unknown) = guards_asked(Some("vectors,upscale"));
        assert!(unknown.is_empty());
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(asked, RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(outcome, Outcome::On(p) if p.guards == only(true, true, false)), "{outcome:?}");
        assert!(inside(&f.changed(&before), &[ROW_VECTORS, RESET_JUMP]));
        assert_eq!(f.bytes(SR_DESTROY + 1, 15), SR_DESTROY_ENTRY[1..]);
        assert!(!guards_line(&outcome).contains("tile"));
    }

    // ------------------------------------------------ each guard's bytes

    /// The vectors' guard: the reset's jump and the ultra row's five
    /// vectors at the placing, nothing else; then a live vector that is
    /// degenerate, and only that.
    #[test]
    fn the_vectors_guard_writes_exactly_its_bytes() {
        let f = Fake::new();
        let before = f.all();
        let on = only(true, false, false);
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(on, RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(outcome, Outcome::On(Placed { guards: on, live_fixed: 0, row_writable: true }));
        let changed = f.changed(&before);
        assert!(inside(&changed, &[ROW_VECTORS, RESET_JUMP]), "{changed:#x?}");
        assert!(is_jump(&f, SR_RESET, SR_RESET_ENTRY.len()));
        assert_eq!(f.bytes(SR_DESTROY, 16), SR_DESTROY_ENTRY, "the teardown is another guard's");
        for at in Q3_ROUGH {
            assert_eq!(f.get::<[f32; 4]>(at), SAFE_ROUGH, "{at:#x}");
        }
        for at in Q3_REMAP {
            assert_eq!(f.get::<[f32; 4]>(at), SAFE_REMAP, "{at:#x}");
        }
        // Of a roughness vector only the second number changes (its two high bytes).
        assert!(changed.contains(&(Q3_ROUGH[0] + 6, 2)) && changed.contains(&(Q3_ROUGH[1] + 6, 2)), "{changed:#x?}");
        let line = guards_line(&outcome);
        assert!(line.starts_with("ray tracing guards: on for build 1.0.2.1: the ultra preset's 5 degenerate"), "{line}");
        assert!(line.ends_with("CMAC_RT_GUARDS=0 turns them off") && !line.contains("upscale") && !line.contains("tile"), "{line}");

        // A frame with nothing degenerate writes nothing.
        let placed = f.all();
        // SAFETY: the made-up image, checked by the placing.
        assert_eq!(unsafe { guards_now(f.base, on, true, false, false) }, Did { vectors: 0, held: None });
        assert_eq!(f.changed(&placed), NONE);
        // The source's cases: a live remap vector with a number that is none, a
        // live roughness vector of ones, and the row's own vector made
        // degenerate again by something else.
        f.put(LIVE_REMAP[0], [f32::NAN, 1.0, 1.0, 1.0]);
        f.put(LIVE_ROUGH[2], [1.0f32; 4]);
        f.put(Q3_ROUGH[0], [1.0f32; 4]);
        // SAFETY: as above.
        assert_eq!(unsafe { guards_now(f.base, on, true, false, false) }.vectors, 3);
        assert_eq!(f.get::<[f32; 4]>(LIVE_REMAP[0]), SAFE_REMAP);
        assert_eq!(f.get::<[f32; 4]>(LIVE_ROUGH[2]), SAFE_ROUGH);
        assert_eq!(f.get::<[f32; 4]>(Q3_ROUGH[0]), SAFE_ROUGH);
        let after = f.changed(&placed);
        assert!(inside(&after, &[(LIVE_REMAP[0], 16), (LIVE_ROUGH[2], 16)]), "{after:#x?}");
        // A vector that is fine is left as it is, also one above 0.5 whose numbers differ.
        assert_eq!(f.get::<[f32; 4]>(LIVE_ROUGH[0]), LIVE_ROUGH_MADE_UP);
        f.put(LIVE_ROUGH[1], [0.75f32, 1.0, 0.0, 0.0]);
        // SAFETY: as above.
        assert_eq!(unsafe { guards_now(f.base, on, true, false, false) }.vectors, 0);
        assert_eq!(f.get::<[f32; 4]>(LIVE_ROUGH[1]), [0.75, 1.0, 0.0, 0.0]);
        // Where the row cannot be written later, it is not looked at again.
        f.put(Q3_REMAP[1], [1.0f32; 4]);
        // SAFETY: as above.
        assert_eq!(unsafe { guards_now(f.base, on, false, false, false) }.vectors, 0);
        assert_eq!(f.get::<[f32; 4]>(Q3_REMAP[1]), [1.0; 4]);
    }

    /// A live vector that is degenerate before the title runs is made
    /// finite at the placing, and the line says so.
    #[test]
    fn a_live_vector_of_ones_is_made_finite_at_the_placing() {
        let f = Fake::new();
        f.put(LIVE_ROUGH[1], [1.0f32; 4]);
        let before = f.all();
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(only(true, false, false), RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(outcome, Outcome::On(p) if p.live_fixed == 1), "{outcome:?}");
        assert_eq!(f.get::<[f32; 4]>(LIVE_ROUGH[1]), SAFE_ROUGH);
        assert!(inside(&f.changed(&before), &[ROW_VECTORS, RESET_JUMP, (LIVE_ROUGH[1], 16)]));
        assert!(guards_line(&outcome).contains("1 of them made finite now"));
    }

    /// The upscale guard: the reset's jump at the placing and nothing else;
    /// then the byte, written back to 1 below ultra and left alone at ultra.
    #[test]
    fn the_upscale_guard_holds_the_switch_below_ultra_and_leaves_it_at_ultra() {
        let f = Fake::new();
        let before = f.all();
        let on = only(false, true, false);
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(on, RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(outcome, Outcome::On(Placed { guards: on, live_fixed: 0, row_writable: false }));
        let changed = f.changed(&before);
        assert!(inside(&changed, &[RESET_JUMP]) && is_jump(&f, SR_RESET, SR_RESET_ENTRY.len()), "{changed:#x?}");
        assert_eq!(f.get::<[f32; 4]>(Q3_ROUGH[0]), [1.0; 4], "the vectors are another guard's");
        let placed = f.all();
        for tier in [0i32, 1, 2, -5] {
            f.put(GI_TIER, tier);
            // SAFETY: the made-up image, checked by the placing.
            assert_eq!(unsafe { guards_now(f.base, on, false, false, false) }, Did { vectors: 0, held: Some(Held::Kept) }, "level {tier}");
            f.put(SR_UPSCALE, 0u8);
            // SAFETY: as above.
            assert_eq!(unsafe { guards_now(f.base, on, false, false, false) }.held, Some(Held::SetBack(0)), "level {tier}");
            assert_eq!(f.get::<u8>(SR_UPSCALE), 1, "level {tier}");
        }
        f.put(GI_TIER, 2i32);
        assert_eq!(f.changed(&placed), NONE, "only the byte was written, back to what it was");
        // At ultra (3, or more: the getter takes it as 3) the byte is the title's.
        for tier in [3i32, 7] {
            f.put(GI_TIER, tier);
            for byte in [1u8, 0] {
                f.put(SR_UPSCALE, byte);
                // SAFETY: as above.
                assert_eq!(unsafe { guards_now(f.base, on, false, false, false) }.held, Some(Held::Ultra), "level {tier}");
                assert_eq!(f.get::<u8>(SR_UPSCALE), byte, "level {tier}");
            }
        }
        // Back below ultra, it is held again.
        f.put(GI_TIER, 2i32);
        // SAFETY: as above.
        assert_eq!(unsafe { guards_now(f.base, on, false, false, false) }.held, Some(Held::SetBack(0)));
        assert_eq!(f.changed(&placed), NONE);
        assert!(guards_line(&outcome).contains("the reflection upscale switch held at the build's 1 below ultra"));
    }

    /// The tiles' guard: the teardown's jump at the placing and nothing
    /// else; then only a pointer held in both places is cleared, in the first.
    #[test]
    fn the_tiles_guard_clears_only_pointers_held_twice() {
        let f = Fake::new();
        let before = f.all();
        let on = only(false, false, true);
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(on, RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(outcome, Outcome::On(Placed { guards: on, live_fixed: 0, row_writable: false }));
        let changed = f.changed(&before);
        assert!(inside(&changed, &[DESTROY_JUMP]) && is_jump(&f, SR_DESTROY, SR_DESTROY_ENTRY.len()), "{changed:#x?}");
        assert_eq!(f.bytes(SR_RESET, 7), SR_RESET_ENTRY, "the reset is the other guards'");
        // Nothing held: nothing cleared.
        // SAFETY: the made-up image, checked by the placing.
        assert_eq!(unsafe { part_tiles_at_teardown(f.base, None) }, 0);
        let (p, q, r) = (0x0000_0213_4567_89a0u64, 0x0000_0213_4567_9000u64, 0x0000_7ff6_1234_5678u64);
        // Held twice (slot 0 of the buffers, slot 2 of the views); held once
        // each side (slots 1 and 2 of the buffers); two different ones (slot 0 of the views).
        f.put(TILE_BUF_A, p);
        f.put(TILE_BUF_B, p);
        f.put(TILE_BUF_A + 8, q);
        f.put(TILE_BUF_B + 16, q);
        f.put(TILE_VIEW_A, q);
        f.put(TILE_VIEW_B, r);
        f.put(TILE_VIEW_A + 16, r);
        f.put(TILE_VIEW_B + 16, r);
        let held = f.all();
        // SAFETY: as above.
        assert_eq!(unsafe { part_tiles_at_teardown(f.base, None) }, 2);
        assert_eq!(f.changed(&held).iter().map(|(at, _)| *at & !7).collect::<Vec<_>>(), [TILE_BUF_A, TILE_VIEW_A + 16]);
        assert_eq!((f.get::<u64>(TILE_BUF_A), f.get::<u64>(TILE_BUF_B)), (0, p), "the second place keeps it, to be freed once");
        assert_eq!((f.get::<u64>(TILE_VIEW_A + 16), f.get::<u64>(TILE_VIEW_B + 16)), (0, r));
        assert_eq!((f.get::<u64>(TILE_BUF_A + 8), f.get::<u64>(TILE_BUF_B + 16)), (q, q));
        assert_eq!((f.get::<u64>(TILE_VIEW_A), f.get::<u64>(TILE_VIEW_B)), (q, r));
        // A second look finds nothing more.
        // SAFETY: as above.
        assert_eq!(unsafe { part_tiles_at_teardown(f.base, None) }, 0);
        // Equal values that cannot be pointers are not touched.
        for not_a_pointer in [1u64, 0xffff, 0x8000_0000_0000_0000, u64::MAX] {
            f.put(TILE_BUF_A + 16, not_a_pointer);
            f.put(TILE_BUF_B + 16, not_a_pointer);
            // SAFETY: as above.
            assert_eq!(unsafe { part_tiles_at_teardown(f.base, None) }, 0, "{not_a_pointer:#x}");
            assert_eq!(f.get::<u64>(TILE_BUF_A + 16), not_a_pointer);
        }
        assert!(guards_line(&outcome).contains("tile pointers held twice cleared before the reflections' teardown"));
    }

    /// All three, as they are by default: both jumps and the five vectors,
    /// and the one line names each.
    #[test]
    fn all_three_guards_are_placed_by_default() {
        let f = Fake::new();
        let before = f.all();
        let (asked, _) = guards_asked(None);
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(asked, RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(outcome, Outcome::On(Placed { guards: Guards::ALL, live_fixed: 0, row_writable: true }));
        let changed = f.changed(&before);
        assert!(inside(&changed, &[ROW_VECTORS, RESET_JUMP, DESTROY_JUMP]), "{changed:#x?}");
        assert!(is_jump(&f, SR_RESET, 7) && is_jump(&f, SR_DESTROY, 16));
        let line = guards_line(&outcome);
        for part in ["5 degenerate reflection vectors made finite", "upscale switch held", "tile pointers held twice"] {
            assert!(line.contains(part), "{line}");
        }
        // Placed once: a second placing finds the bytes changed and places nothing more.
        let placed = f.all();
        // SAFETY: the made-up image.
        let again = unsafe { place_guards(asked, RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(again, Outcome::LeftOut(_)), "{again:?}");
        assert_eq!(f.changed(&placed), NONE);
    }

    /// The hooked functions still run. Each is made here of its own start as
    /// the build has it and code that undoes that start and answers; with the
    /// jump in, the guard's look comes first, then the function's start (moved
    /// out of the jump's way) and the rest of it.
    #[test]
    fn the_hooked_reset_and_teardown_run_the_guards_and_then_themselves() {
        // pop r13 ; pop r14 ; pop r15 ; pop rbp ; mov eax, 1234h ; ret
        const RESET_REST: [u8; 13] = [0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0x5d, 0xb8, 0x34, 0x12, 0x00, 0x00, 0xc3];
        // add rsp, 28h ; pop rbx ; pop rbp ; pop rdi ; pop rsi ; pop r12 ; pop r13 ; pop r14 ; pop r15 ; mov eax, 5678h ; ret
        const DESTROY_REST: [u8; 22] = [
            0x48, 0x83, 0xc4, 0x28, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0xb8, 0x78, 0x56, 0x00,
            0x00, 0xc3,
        ];
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        f.put_bytes(SR_RESET + SR_RESET_ENTRY.len(), &RESET_REST);
        f.put_bytes(SR_DESTROY + SR_DESTROY_ENTRY.len(), &DESTROY_REST);
        f.executable(SR_RESET);
        f.executable(SR_DESTROY);
        // SAFETY: the two functions made above, which take nothing and answer in eax.
        let (reset, destroy) = unsafe {
            (
                std::mem::transmute::<*const (), extern "C" fn() -> u32>((f.base + SR_RESET) as *const ()),
                std::mem::transmute::<*const (), extern "C" fn() -> u32>((f.base + SR_DESTROY) as *const ()),
            )
        };
        assert_eq!((reset(), destroy()), (0x1234, 0x5678), "as made, before any jump");
        // SAFETY: the made-up image.
        let outcome = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(outcome, Outcome::On(_)), "{outcome:?}");
        // What `install` keeps for the hooks.
        VECTORS.store(true, Relaxed);
        ROW_WATCHED.store(true, Relaxed);
        UPSCALE.store(true, Relaxed);
        TILES.store(true, Relaxed);
        BASE.store(f.base, Relaxed);
        let p = 0x0000_0213_4567_89a0u64;
        f.put(LIVE_REMAP[1], [f32::NAN, 1.0, 1.0, 1.0]);
        f.put(SR_UPSCALE, 0u8);
        f.put(TILE_BUF_A + 8, p);
        f.put(TILE_BUF_B + 8, p);
        // The reset: the vector and the byte are put right, the tile pointers are not its business.
        let answered = reset();
        let after_reset = (f.get::<[f32; 4]>(LIVE_REMAP[1]), f.get::<u8>(SR_UPSCALE), f.get::<u64>(TILE_BUF_A + 8));
        // The teardown: the pointer held twice is cleared in the first place.
        let torn_down = destroy();
        let after_destroy = (f.get::<u64>(TILE_BUF_A + 8), f.get::<u64>(TILE_BUF_B + 8));
        BASE.store(0, Relaxed);
        for flag in [&VECTORS, &ROW_WATCHED, &UPSCALE, &TILES] {
            flag.store(false, Relaxed);
        }
        assert_eq!((answered, torn_down), (0x1234, 0x5678), "each function still runs to its end");
        assert_eq!(after_reset, (SAFE_REMAP, 1, p));
        assert_eq!(after_destroy, (0, p));
        // With nothing kept (as before `install`, or with the guards off) a hooked function only runs itself.
        f.put(TILE_BUF_A + 8, p);
        assert_eq!((reset(), destroy()), (0x1234, 0x5678));
        assert_eq!(f.get::<u64>(TILE_BUF_A + 8), p);
    }

    /// What a placing wrote can be taken back (as is done when one of its
    /// writes fails): every byte as before it.
    #[test]
    fn what_a_placing_wrote_is_taken_back() {
        let f = Fake::new();
        let before = f.all();
        let mut done = Vec::new();
        // SAFETY: the made-up image.
        let placed = unsafe { write_guards(Image { base: f.base, size: IMAGE }, Guards::ALL, &mut done) };
        assert!(placed.is_ok(), "{placed:?}");
        assert_eq!(done.len(), 7, "two jumps and five vectors");
        assert!(!f.changed(&before).is_empty());
        // SAFETY: the made-up image.
        assert!(unsafe { take_back(f.base, &done) });
        assert_eq!(f.changed(&before), NONE);
        assert!(guards_line(&Outcome::Partial("x".to_owned())).contains("could not be taken back"));
    }

    // ------------------------------------------------ the presets

    /// The eighteen values a preset leaves, in one row to compare.
    fn tuned(f: &Fake) -> Globals {
        // SAFETY: the made-up image.
        unsafe { read_globals(f.base) }
    }

    /// The build's own, as the made-up image starts.
    const OWN_VALUES: Globals = Globals {
        denoise: 1,
        spatial: 4,
        cap1: 16,
        cap2: 16,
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
    };

    /// Crisp is off unless asked; asked, the placing writes nothing, and a
    /// frame writes exactly its values, once.
    #[test]
    fn crisp_writes_exactly_its_values() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        let before = f.all();
        assert_eq!(tuned(&f), OWN_VALUES);
        // SAFETY: the made-up image.
        let quality = unsafe { place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE) };
        assert_eq!(quality, Quality::On);
        assert_eq!(f.changed(&before), NONE, "the placing only looks");
        let line = quality_line(preset("crisp"), &quality);
        assert!(line.contains("it costs frame rate") && line.contains("1.5 times as far"), "{line}");
        assert!(line.starts_with("ray tracing quality: Crisp on for build 1.0.2.1: "), "{line}");
        // SAFETY: the made-up image, checked by the placing.
        let wrote = unsafe { apply_tune(f.base, CRISP) };
        // The denoiser is on, the radiance cache at one pass and the local
        // shadows as the build has them: 13 of the 18 differ.
        assert_eq!(wrote, 13);
        let changed = f.changed(&before);
        assert!(inside(&changed, &TUNE_WRITES), "{changed:#x?}");
        let crisp = Globals {
            denoise: 1,
            spatial: 2,
            cap1: 2,
            cap2: 2,
            ramp: 3.0,
            min_blend: 0.15,
            min_alpha2: [0.05, 0.1],
            trace4: [112.5, 225.0, 112.5, 112.5],
            screen_hyst: 0.94,
            screen_weight: 5.0,
            hyst: [0.94, 0.90, 0.90],
            iters: 1,
            batch: 12,
            ls: STOCK_LS,
        };
        assert_eq!(tuned(&f), crisp);
        // Nothing of the guards', and no code.
        assert_eq!(f.get::<u8>(SR_UPSCALE), 1);
        assert_eq!(f.get::<[f32; 4]>(Q3_ROUGH[0]), [1.0; 4]);
        assert_eq!((f.bytes(SR_RESET, 7), f.bytes(SR_DESTROY, 16)), (SR_RESET_ENTRY.to_vec(), SR_DESTROY_ENTRY.to_vec()));
        // The next frame finds them written and writes nothing.
        let written = f.all();
        // SAFETY: as above.
        assert_eq!(unsafe { apply_tune(f.base, CRISP) }, 0);
        assert_eq!(f.changed(&written), NONE);
        // A value the title puts back is written again, alone.
        f.put(SR_RAMP, 8.0f32);
        // SAFETY: as above.
        assert_eq!(unsafe { apply_tune(f.base, CRISP) }, 1);
        assert_eq!(f.changed(&written), NONE);
    }

    /// The other presets write exactly the source's values too, and the
    /// title's own can be put back over each, to the bit.
    #[test]
    fn every_preset_writes_the_sources_values_and_is_put_back() {
        let _serial = crate::rrtitle::title_guard::serial();
        let max = Globals {
            denoise: 1,
            spatial: 1,
            cap1: 1,
            cap2: 1,
            ramp: 2.0,
            min_blend: 0.25,
            min_alpha2: [0.075, 0.15],
            trace4: [225.0, 450.0, 225.0, 225.0],
            screen_hyst: 0.86,
            screen_weight: 3.5,
            hyst: [0.90, 0.82, 0.85],
            iters: 3,
            batch: 24,
            ls: [0.88, 0.35, 0.82],
        };
        let raw = Globals {
            denoise: 0,
            spatial: 0,
            cap1: 1,
            cap2: 1,
            ramp: 1.5,
            min_blend: 0.30,
            min_alpha2: [0.1, 0.2],
            trace4: [112.5, 225.0, 112.5, 112.5],
            screen_hyst: 0.94,
            screen_weight: 5.0,
            hyst: [0.94, 0.90, 0.90],
            iters: 1,
            batch: 12,
            ls: STOCK_LS,
        };
        let light = Globals {
            spatial: 1,
            cap1: 1,
            cap2: 1,
            ramp: 2.0,
            min_blend: 0.25,
            min_alpha2: [0.075, 0.15],
            ..OWN_VALUES
        };
        let close = |a: Globals, b: Globals| {
            let flat = |g: Globals| {
                let mut v = vec![g.ramp, g.min_blend, g.screen_hyst, g.screen_weight];
                v.extend(g.min_alpha2.iter().chain(&g.trace4).chain(&g.hyst).chain(&g.ls));
                v
            };
            (a.denoise, a.spatial, a.cap1, a.cap2, a.iters, a.batch) == (b.denoise, b.spatial, b.cap1, b.cap2, b.iters, b.batch)
                && flat(a).iter().zip(flat(b)).all(|(x, y)| near(*x, y))
        };
        for (tune, want, differ) in [(MAX, max, 17), (RAW, raw, 14), (RR_LIGHT, light, 6)] {
            let f = Fake::new();
            let before = f.all();
            let own = tuned(&f);
            // SAFETY: the made-up image, its values the build's.
            unsafe {
                assert_eq!(tune_checks(Image { base: f.base, size: IMAGE }), Ok(()));
                assert_eq!(apply_tune(f.base, tune), differ, "{tune:?}");
                assert!(close(tuned(&f), want), "{:?} for {tune:?}", tuned(&f));
                assert!(inside(&f.changed(&before), &TUNE_WRITES));
                assert_eq!(apply_tune(f.base, tune), 0);
                assert_eq!(restore_globals(f.base, &own), differ);
            }
            assert_eq!(f.changed(&before), NONE, "every byte as the title had it");
        }
    }

    /// One value that is not the build's leaves every preset and the
    /// experimental layer out, with nothing written.
    #[test]
    fn one_value_off_leaves_the_tuning_out() {
        let f = Fake::new();
        let before = f.all();
        let mut places: Vec<usize> = SR_BLOCK.iter().chain(&TUNE_STOCK).map(|(at, ..)| at + 3).collect();
        places.extend(USES.iter().map(|u| u.0));
        places.extend([GETTER + 4, Q2 + ROW_FEATURES + 3, Q3 + ROW_FEATURES]);
        let experimental = Asked { experimental: true, ..Asked::default() };
        let denoiser = Asked { rr: RrDenoiser::Light, ..Asked::default() };
        for at in places {
            let was: u8 = f.get(at);
            f.put(at, was ^ 0x41);
            for asked in [preset("crisp"), preset("max"), preset("raw"), experimental, denoiser] {
                // SAFETY: the made-up image.
                let quality = unsafe { place_quality(asked, RETAIL_BUILD, f.base, IMAGE) };
                assert!(matches!(quality, Quality::LeftOut(_)), "{at:#x}: {quality:?}");
                let line = quality_line(asked, &quality);
                assert!(line.contains(" left out, nothing written: "), "{line}");
            }
            f.put(at, was);
            assert_eq!(f.changed(&before), NONE, "{at:#x}");
        }
        // The source compares only the first two trace distances; here all four.
        f.put(SR_TRACE4 + 12, 80.0f32);
        // SAFETY: the made-up image.
        assert!(matches!(unsafe { place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE) }, Quality::LeftOut(_)));
        f.put(SR_TRACE4 + 12, 75.0f32);
        // The four the source does not compare, one step off each.
        for (at, bad) in [(SR_SPATIAL, 3i32), (SR_SPATIAL, 5), (SR_CAP1, 15), (SR_CAP1, 4), (SR_CAP2, 17), (SR_CAP2, i32::MIN)] {
            let was: i32 = f.get(at);
            f.put(at, bad);
            // SAFETY: the made-up image.
            let quality = unsafe { place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE) };
            assert!(matches!(quality, Quality::LeftOut(_)), "{at:#x} = {bad}: {quality:?}");
            f.put(at, was);
        }
        for bad in [0u8, 2, 0xff] {
            f.put(SR_DENOISE, bad);
            // SAFETY: the made-up image.
            assert!(matches!(unsafe { place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE) }, Quality::LeftOut(_)), "{bad}");
        }
        f.put(SR_DENOISE, STOCK_DENOISE);
        assert_eq!(f.changed(&before), NONE);
        // SAFETY: the made-up image.
        assert_eq!(unsafe { place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE) }, Quality::On);
    }

    /// Crisp and the guards do not need each other, and together they
    /// write only their own places.
    #[test]
    fn crisp_and_the_guards_stand_apart() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        let before = f.all();
        // SAFETY: the made-up image.
        unsafe {
            assert!(matches!(place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE), Outcome::On(_)));
            // The guards' own writes (the ultra row, the jumps) are not among Crisp's checks.
            assert_eq!(place_quality(preset("crisp"), RETAIL_BUILD, f.base, IMAGE), Quality::On);
            apply_tune(f.base, CRISP);
            assert_eq!(guards_now(f.base, Guards::ALL, true, false, false), Did { vectors: 0, held: Some(Held::Kept) });
        }
        let mut allowed = vec![ROW_VECTORS, RESET_JUMP, DESTROY_JUMP];
        allowed.extend(TUNE_WRITES);
        let changed = f.changed(&before);
        assert!(inside(&changed, &allowed), "{changed:#x?}");
    }

    /// The lines that name what is on.
    #[test]
    fn the_lines_name_what_is_on() {
        let on = |asked: Asked| quality_line(asked, &Quality::On);
        assert!(on(preset("max")).contains(": Max on for build 1.0.2.1: reflections traced 3 times as far"));
        assert!(on(preset("raw")).contains(": Raw on ") && on(preset("raw")).contains("grainy"));
        assert!(on(preset("auto")).contains(": Auto (Crisp) on "));
        let light = Asked { rr: RrDenoiser::Light, ..Asked::default() };
        assert!(on(light).contains(": CMAC_RR_DENOISER=light on ") && on(light).contains("while DLSS Ray Reconstruction cleans"));
        let both = Asked { experimental: true, ..preset("crisp") };
        assert!(on(both).contains(": Crisp and the experimental layer on "));
        assert!(on(Asked { experimental: true, ..Asked::default() }).contains(": the experimental layer on "));
        assert!(quality_line(Asked::default(), &Quality::Off).starts_with("ray tracing quality: off"));
        // With a preset asked, the denoiser that follows Ray Reconstruction has no say and no mention.
        assert!(!on(Asked { rr: RrDenoiser::Raw, ..preset("crisp") }).contains("CMAC_RR_DENOISER"));
    }

    // ------------------------------------------------ the Ultra GI layer

    /// The layer writes the frame update's jump and exactly the ultra row's
    /// values and the clamp, for each probe choice, with the denoiser on or
    /// off, and leaves the atlas at 32 only when asked.
    #[test]
    fn the_ultra_layer_writes_exactly_its_bytes() {
        let _serial = crate::rrtitle::title_guard::serial();
        for (probes, (spacing, mult, scale)) in
            [(Probes::Every32, (32, 4, 2.0f32)), (Probes::Every16, (16, 2, 2.0)), (Probes::Every8, (8, 1, 4.0))]
        {
            for (quality, caps) in [("off", [2, 2, 2]), ("crisp", [2, 2, 2]), ("max", [2, 2, 2]), ("raw", [1, 1, 0])] {
                for atlas_32 in [false, true] {
                    let asked = Asked { gi_ultra: true, probes, atlas_32, ..preset(quality) };
                    let f = Fake::new();
                    assert_eq!(ultra_row(&f), ULTRA_ROW);
                    let before = f.all();
                    let layer = place_the_layer(&f, asked);
                    assert_eq!(layer, Layer::On);
                    let atlas = if atlas_32 { 32 } else { 16 };
                    assert_eq!(ultra_row(&f), (spacing, mult, scale, caps, atlas, spacing), "{asked:?}");
                    let mut allowed = vec![ROW_VECTORS, RESET_JUMP, DESTROY_JUMP, FRAME_JUMP];
                    allowed.extend(LAYER_WRITES);
                    let changed = f.changed(&before);
                    assert!(inside(&changed, &allowed), "{changed:#x?}");
                    assert!(is_jump(&f, SR_FRAME_UPDATE, SR_FRAME_UPDATE_ENTRY.len()));
                    // The high row is the experimental layer's.
                    assert_eq!((f.get::<i32>(Q2 + ROW_STEPS), f.get::<i32>(Q2 + ROW_ATLAS)), (24, 16));
                    // Written again it writes nothing; without the reset, the clamp is left alone.
                    let written = f.all();
                    // SAFETY: the made-up image, checked by the placing.
                    unsafe {
                        assert_eq!(write_q3_row(f.base, asked, asked.denoises(false), true), 0);
                        f.put(PROBE_CLAMP, 77i32);
                        assert_eq!(write_q3_row(f.base, asked, asked.denoises(false), false), 0);
                        assert_eq!(f.get::<i32>(PROBE_CLAMP), 77);
                        assert_eq!(write_q3_row(f.base, asked, asked.denoises(false), true), 1);
                    }
                    assert_eq!(f.changed(&written), NONE);
                    let line = layer_line(asked, &layer);
                    assert!(line.contains(&format!("every {spacing} pixels")) && line.contains(&format!("atlas {atlas}")), "{line}");
                    assert_eq!(line.contains("interior mirrors can break"), atlas_32);
                }
            }
        }
    }

    /// The upscale byte with the layer in (the source's `sync_upscale`): 0 at
    /// ultra, 1 below it, whatever the title made of it.
    #[test]
    fn with_the_ultra_layer_the_switch_is_0_at_ultra_and_1_below() {
        let f = Fake::new();
        let on = only(false, true, false);
        let before = f.all();
        for (tier, want) in [(0i32, 1u8), (1, 1), (2, 1), (3, 0), (7, 0), (2, 1), (3, 0)] {
            f.put(GI_TIER, tier);
            for was in [0u8, 1] {
                f.put(SR_UPSCALE, was);
                // SAFETY: the made-up image.
                let held = unsafe { guards_now(f.base, on, false, true, false) }.held.unwrap();
                assert_eq!(f.get::<u8>(SR_UPSCALE), want, "level {tier}, was {was}");
                let expected = match (want, was) {
                    (0, 0) => Held::Full,
                    (0, _) => Held::MadeFull(was),
                    (_, 1) => Held::Kept,
                    _ => Held::SetBack(was),
                };
                assert_eq!((held, held.full()), (expected, want == 0), "level {tier}, was {was}");
            }
        }
        f.put(GI_TIER, 2i32);
        f.put(SR_UPSCALE, 1u8);
        assert_eq!(f.changed(&before), NONE);
        assert!(!Held::Ultra.full() && !Held::Kept.full() && !Held::SetBack(0).full());
    }

    /// One byte off at any place the layer stands on, or a guard that is not
    /// in, and nothing of the layer is written; the guards stay.
    #[test]
    fn one_byte_off_places_nothing_of_the_ultra_layer() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        let asked = Asked { gi_ultra: true, ..Asked::default() };
        // SAFETY: the made-up image.
        let guards = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(guards, Outcome::On(_)));
        let before = f.all();
        let place = |guards: Guards| unsafe { place_layer(asked, guards, true, false, RETAIL_BUILD, f.base, IMAGE) };
        let mut places: Vec<usize> = LAYER_STOCK.iter().map(|(at, ..)| *at).collect();
        places.extend([Q3 + ROW_ATLAS, UPSCALE_STORE.0, UPSCALE_STORE.0 + 2, UPSCALE_STORE.0 + 6]);
        places.extend([SR_FRAME_UPDATE, SR_FRAME_UPDATE + 5]);
        for at in places {
            let was: u8 = f.get(at);
            f.put(at, was ^ 0x41);
            let layer = place(Guards::ALL);
            // The lowest byte of a float is within what counts as equal.
            if at == Q3_PROBE_SCALE {
                f.put(at, was);
                f.put(at + 3, 0x41u8);
                assert!(matches!(place(Guards::ALL), Layer::LeftOut(_)));
                f.put(at, 4.0f32);
                assert_eq!(layer, Layer::On);
                // SAFETY: the made-up image: what this placing wrote, put back by hand.
                unsafe {
                    f.put_bytes(SR_FRAME_UPDATE, &SR_FRAME_UPDATE_ENTRY);
                    for (at, want, _) in LAYER_STOCK {
                        match want {
                            Want::F(v) => write(f.base, at, v),
                            Want::I(v) => write(f.base, at, v),
                        };
                    }
                    write(f.base, Q3 + ROW_ATLAS, 32i32);
                }
                assert_eq!(f.changed(&before), NONE);
                continue;
            }
            assert!(matches!(layer, Layer::LeftOut(_)), "{at:#x}: {layer:?}");
            assert!(layer_line(asked, &layer).contains("left out, nothing written: "));
            f.put(at, was);
            assert_eq!(f.changed(&before), NONE, "{at:#x}");
        }
        // The source's case: a probe scale that is not a number.
        f.put(Q3_PROBE_SCALE, f32::NAN);
        assert!(matches!(place(Guards::ALL), Layer::LeftOut(_)));
        f.put(Q3_PROBE_SCALE, 4.0f32);
        for missing in [only(false, true, true), only(true, false, true), only(true, true, false), Guards::NONE] {
            assert!(matches!(place(missing), Layer::LeftOut(why) if why.contains("CMAC_RT_GUARDS")), "{missing:?}");
        }
        assert_eq!(f.changed(&before), NONE);
        assert_eq!(place(Guards::ALL), Layer::On);
    }

    // ------------------------------------------------ the experimental layer

    /// The source's
    /// `experimental_q2_and_q3_keep_probe_atlas_16_by_default_and_preserve_32_ssr_steps`,
    /// on the made-up image: the high row's steps, its atlas only when asked,
    /// and nothing else; one of the two not the build's, and neither is written.
    #[test]
    fn the_experimental_layer_writes_the_high_row_and_nothing_else() {
        for atlas_32 in [false, true] {
            let f = Fake::new();
            let before = f.all();
            // SAFETY: the made-up image.
            assert_eq!(unsafe { write_high_row(f.base, atlas_32) }, Ok(()));
            assert_eq!(f.get::<i32>(Q2 + ROW_STEPS), 32);
            assert_eq!(f.get::<i32>(Q2 + ROW_ATLAS), if atlas_32 { 32 } else { 16 });
            let changed = f.changed(&before);
            assert!(inside(&changed, &[(Q2 + ROW_STEPS, 4), (Q2 + ROW_ATLAS, 4)]), "{changed:#x?}");
            let asked = Asked { experimental: true, atlas_32, ..Asked::default() };
            let line = high_row_line(asked, &Ok(()), true);
            assert!(line.contains("32 steps") && line.contains("with the ultra global illumination layer"), "{line}");
            assert_eq!(line.contains("interior mirrors can break"), atlas_32);
        }
        let f = Fake::new();
        f.put(Q2 + ROW_ATLAS, 8i32);
        let before = f.all();
        // SAFETY: the made-up image.
        let refused = unsafe { write_high_row(f.base, true) };
        assert!(refused.is_err());
        assert_eq!(f.changed(&before), NONE, "the first write is taken back");
        assert!(high_row_line(Asked::default(), &refused, false).starts_with("ray tracing, experimental: left out: "));
    }

    // ------------------------------------------------ raw reflections

    /// The source's
    /// `an_asked_frame_skips_the_reflection_tune_and_a_stood_down_one_tunes_and_restores_them`.
    #[test]
    fn a_raw_frame_skips_the_reflection_values_and_the_next_one_writes_them() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        let own = tuned(&f);
        let reflections = |g: Globals| (g.denoise, g.spatial, g.cap1, g.cap2, g.ramp, g.min_blend, g.min_alpha2, g.trace4);
        // SAFETY (each): the made-up image.
        assert_eq!(unsafe { apply_tune_armed(f.base, RAW, || true) }, 6, "the global illumination's only");
        assert_eq!(reflections(tuned(&f)), reflections(own));
        assert_eq!(tuned(&f).screen_hyst, RAW.screen_hyst);
        unsafe { apply_tune_armed(f.base, RAW, || false) };
        assert_eq!((tuned(&f).denoise, tuned(&f).spatial), (0, 0));
        unsafe { restore_globals_armed(f.base, &Globals { denoise: 7, spatial: 7, ..own }, || false) };
        assert_eq!((tuned(&f).denoise, tuned(&f).spatial), (7, 7));
        // While raw the spatial passes stay as the title's patched code has them.
        f.put(SR_SPATIAL, 0i32);
        unsafe { restore_globals_armed(f.base, &own, || true) };
        assert_eq!(tuned(&f), Globals { spatial: 0, ..own });
    }

    /// The source's
    /// `the_tune_and_the_restore_each_act_on_one_reading_of_the_decision_under_the_spatial_lock`.
    #[test]
    fn a_tune_and_a_restore_ask_once_and_under_the_lock() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        let own = Globals { denoise: 0, spatial: 9, cap1: 0, ..tuned(&f) };
        let reads = std::cell::Cell::new(0u32);
        let flipping = || {
            assert_eq!(SPATIAL.lock.load(Relaxed), 1, "read {}", reads.get());
            reads.set(reads.get() + 1);
            reads.get() % 2 == 0
        };
        let fields = || (f.get::<u8>(SR_DENOISE), f.get::<i32>(SR_SPATIAL), f.get::<i32>(SR_CAP1));
        // SAFETY (each): the made-up image.
        unsafe { apply_tune_armed(f.base, CRISP, &flipping) };
        assert_eq!((reads.get(), fields()), (1, (1, CRISP.spatial, CRISP.cap)));
        unsafe { restore_globals_armed(f.base, &own, &flipping) };
        assert_eq!((reads.get(), fields().1), (2, CRISP.spatial));
        unsafe { restore_globals_armed(f.base, &own, &flipping) };
        assert_eq!((reads.get(), fields().1), (3, 9));
        unsafe { apply_tune_armed(f.base, CRISP, &flipping) };
        assert_eq!((reads.get(), fields()), (4, (0, 9, 0)));
        assert_eq!(SPATIAL.lock.load(Relaxed), 0);
    }

    /// The two halves `crate::rrtitle` uses: the title's own count is kept,
    /// a raw frame holds 0, the frame after gets the last count the title's
    /// reset wanted, and the stub at that reset does the same (its code run
    /// here: `mov ecx, edx`-less, by a small entry of ours).
    #[test]
    fn the_spatial_count_is_the_titles_again_after_a_raw_frame() {
        let f = Fake::new();
        let cells = SpatialCells::new();
        let flag = AtomicU8::new(0);
        // SAFETY (each): the made-up image.
        unsafe { title_switches_armed(&cells, f.base) };
        assert_eq!(cells.fresh.load(Relaxed), 4);
        f.put(SR_SPATIAL, 2i32);
        unsafe { title_decision(&cells, f.base, &flag, false) };
        assert_eq!(f.get::<i32>(SR_SPATIAL), 2, "never raw: nothing written");
        unsafe { title_decision(&cells, f.base, &flag, true) };
        assert_eq!((f.get::<i32>(SR_SPATIAL), flag.load(Relaxed)), (0, 1));
        // The stub, as the title's reset would call it with 9 passes.
        let stub = spatial_stub(f.base, &cells, flag.as_ptr() as usize);
        // SAFETY: a page of ours, freed below; the entry keeps the stack aligned and answers ecx.
        let (raw, stock) = unsafe {
            let page = VirtualAlloc(std::ptr::null(), PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) as usize;
            assert_ne!(page, 0);
            std::ptr::copy_nonoverlapping(stub.as_ptr(), (page + 0x100) as *mut u8, stub.len());
            // sub rsp, 28h ; call page+100h ; mov eax, ecx ; add rsp, 28h ; ret
            let entry = [0x48u8, 0x83, 0xec, 0x28, 0xe8, 0xf7, 0x00, 0x00, 0x00, 0x89, 0xc8, 0x48, 0x83, 0xc4, 0x28, 0xc3];
            std::ptr::copy_nonoverlapping(entry.as_ptr(), page as *mut u8, entry.len());
            let run = std::mem::transmute::<*const (), extern "C" fn(i32) -> i32>(page as *const ());
            let raw = (run(9), f.get::<i32>(SR_SPATIAL));
            title_decision(&cells, f.base, &flag, false);
            let after = f.get::<i32>(SR_SPATIAL);
            let stock = (after, run(5), f.get::<i32>(SR_SPATIAL));
            VirtualFree(page as *mut _, 0, MEM_RELEASE);
            (raw, stock)
        };
        assert_eq!(raw, (0, 0), "a raw frame's reset stores 0 passes");
        assert_eq!(stock, (9, 5, 5), "then the count that reset wanted, and a stock reset's own");
        assert_eq!((cells.fresh.load(Relaxed), cells.resets.load(Relaxed), cells.lock.load(Relaxed)), (5, 2, 0));
        assert_eq!(cells.taken.load(Relaxed), 3);
    }

    /// The source's `an_armed_boot_leaves_the_upscale_switch_to_the_title`
    /// (what `on_reset` does to the grid is `crate::rrtitle`'s own test).
    #[test]
    fn while_the_reflections_are_raw_the_switch_is_the_titles() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        UPSCALE.store(true, Relaxed);
        for mode in [crate::rrtitle::TitleMode::Hooks, crate::rrtitle::TitleMode::Beer] {
            let armed = crate::rrtitle::title_guard::ArmedAs::new(mode);
            for tier in [0i32, 3] {
                for layer in [false, true] {
                    for byte in [0u8, 1] {
                        Q3_READY.store(layer, Relaxed);
                        f.put(GI_TIER, tier);
                        f.put(SR_UPSCALE, byte);
                        cmac_gpu::rrhit::set_full_res_reflections(false);
                        look(f.base, Guards::ALL);
                        assert_eq!(f.get::<u8>(SR_UPSCALE), byte, "level {tier}");
                        assert!(cmac_gpu::rrhit::full_res_reflections(), "level {tier}: the full grid is said");
                    }
                }
            }
            drop(armed);
        }
        Q3_READY.store(false, Relaxed);
        // Not raw any more: the guard's again, and the full grid is not said below ultra.
        f.put(GI_TIER, 2i32);
        f.put(SR_UPSCALE, 0u8);
        look(f.base, Guards::ALL);
        assert_eq!(f.get::<u8>(SR_UPSCALE), 1);
        assert!(!cmac_gpu::rrhit::full_res_reflections());
        UPSCALE.store(false, Relaxed);
    }

    // ------------------------------------------------ the frame update's hook

    /// The source's
    /// `the_frame_update_hook_puts_the_resolve_back_after_the_time_of_day_update_flips_it`
    /// and `the_frame_update_hook_is_refused_on_code_that_is_not_the_retail_entry`,
    /// with the hooked function run: it does its own work after ours.
    #[test]
    fn the_frame_update_hook_sets_the_switch_again_and_runs_the_function() {
        // add rsp, 28h ; pop rbx ; pop rsi ; mov eax, 9abch ; ret
        const REST: [u8; 12] = [0x48, 0x83, 0xc4, 0x28, 0x5b, 0x5e, 0xb8, 0xbc, 0x9a, 0x00, 0x00, 0xc3];
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        f.put_bytes(SR_FRAME_UPDATE + SR_FRAME_UPDATE_ENTRY.len(), &REST);
        f.executable(SR_FRAME_UPDATE);
        assert_eq!(place_the_layer(&f, Asked { gi_ultra: true, ..Asked::default() }), Layer::On);
        // SAFETY: the function made above, which takes nothing and answers in eax.
        let update = unsafe { std::mem::transmute::<*const (), extern "C" fn() -> u32>((f.base + SR_FRAME_UPDATE) as *const ()) };
        UPSCALE.store(true, Relaxed);
        VECTORS.store(true, Relaxed);
        Q3_READY.store(true, Relaxed);
        BASE.store(f.base, Relaxed);
        let mut seen = Vec::new();
        for tier in [3i32, 2, 0] {
            f.put(GI_TIER, tier);
            // The title's time of day update sets it.
            f.put(SR_UPSCALE, 1u8);
            // Only the switch is this hook's: a vector waits for the frame's look.
            f.put(LIVE_ROUGH[0], [1.0f32; 4]);
            seen.push((update(), f.get::<u8>(SR_UPSCALE), f.get::<[f32; 4]>(LIVE_ROUGH[0]) == [1.0; 4]));
        }
        // Without the guard (its byte not the build's at the start) nothing is written.
        UPSCALE.store(false, Relaxed);
        f.put(GI_TIER, 3i32);
        f.put(SR_UPSCALE, 1u8);
        let without = (update(), f.get::<u8>(SR_UPSCALE));
        BASE.store(0, Relaxed);
        let off = update();
        VECTORS.store(false, Relaxed);
        Q3_READY.store(false, Relaxed);
        cmac_gpu::rrhit::set_full_res_reflections(false);
        assert_eq!(seen, [(0x9abc, 0, true), (0x9abc, 1, true), (0x9abc, 1, true)]);
        assert_eq!((without, off), ((0x9abc, 1), 0x9abc));
    }

    // ------------------------------------------------ the fixes for ultra, and the full grid

    fn vectors_of(f: &Fake, row: usize) -> [[f32; 4]; 3] {
        Q3_REMAP.map(|at| f.get(at - 3 * ROW + row * ROW))
    }

    fn grids(f: &Fake) -> [Grid; 4] {
        [0, 1, 2, 3].map(|row| f.get(TABLE + row * ROW + ROW_GRID))
    }

    /// The fixes write the ultra row's three remap vectors, to what the build
    /// has at medium, and the seven bytes that size the probe buffers; with the
    /// Ultra GI layer after them the vectors are the source's again and the
    /// clamp is left to the title.
    #[test]
    fn the_fixes_for_ultra_write_exactly_their_bytes() {
        let _serial = crate::rrtitle::title_guard::serial();
        let f = Fake::new();
        // SAFETY (the whole test): the made-up image.
        let guards = unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) };
        assert!(matches!(guards, Outcome::On(_)));
        assert_eq!(vectors_of(&f, 3), [SAFE_REMAP; 3]);
        let before = f.all();
        let place = |asked: bool, blake3: &str| unsafe { place_fixes(asked, Guards::ALL, blake3, f.base, IMAGE) };
        assert_eq!((place(false, RETAIL_BUILD), place(true, OTHER_BUILD)), (Layer::Off, Layer::OtherBuild));
        assert_eq!(f.changed(&before), NONE);
        assert_eq!(place(true, RETAIL_BUILD), Layer::On);
        let changed = f.changed(&before);
        assert!(inside(&changed, &[(Q3_REMAP[0], 48), (PROBE_SIZE, 7)]), "{changed:#x?}");
        assert_eq!((vectors_of(&f, 3), vectors_of(&f, 1)), ([MEDIUM_REMAP; 3], [MEDIUM_REMAP; 3]));
        assert_eq!(1.0 / (MEDIUM_REMAP[1] - MEDIUM_REMAP[0]), 4.0);
        // mov r15d, esi ; a no-op of four bytes.
        assert_eq!(f.bytes(PROBE_SIZE, 7), [0x41, 0x89, 0xf7, 0x0f, 0x1f, 0x40, 0x00]);
        assert_eq!(PROBE_SIZE_CODE.len(), PROBE_SIZE_PATCH.len());
        // A second placing finds the bytes changed.
        let placed = f.all();
        assert!(matches!(place(true, RETAIL_BUILD), Layer::LeftOut(_)));
        // The vectors are fine as they are: the guard's look writes nothing.
        let on = only(true, false, false);
        assert_eq!(unsafe { guards_now(f.base, on, true, false, false) }.vectors, 0);
        assert_eq!(f.changed(&placed), NONE);
        let asked = Asked { gi_ultra: true, probes: Probes::Every16, ..Asked::default() };
        assert_eq!(unsafe { place_layer(asked, Guards::ALL, true, true, RETAIL_BUILD, f.base, IMAGE) }, Layer::On);
        assert_eq!(vectors_of(&f, 3), [SAFE_REMAP; 3]);
        assert_eq!(ultra_row(&f), (16, 2, 2.0, [2, 2, 2], 16, 32), "the clamp is the title's");
        for (state, word) in [(Layer::Off, "off ("), (Layer::On, "on for build"), (Layer::LeftOut("x".to_owned()), "written: x")] {
            assert!(fixes_line(&state).starts_with("ultra global illumination fixes: ") && fixes_line(&state).contains(word));
        }
    }

    /// One byte off at any place the fixes stand on, or a guard that is not
    /// in, and nothing of them is written.
    #[test]
    fn one_byte_off_places_nothing_of_the_fixes_for_ultra() {
        let f = Fake::new();
        // SAFETY (the whole test): the made-up image.
        assert!(matches!(unsafe { place_guards(Guards::ALL, RETAIL_BUILD, f.base, IMAGE) }, Outcome::On(_)));
        let before = f.all();
        let place = |guards: Guards| unsafe { place_fixes(true, guards, RETAIL_BUILD, f.base, IMAGE) };
        let mut places: Vec<usize> = SHARE_USES.iter().chain([&PROBE_CLAMP_USE]).flat_map(|u| [u.0, u.0 + 2, u.0 + 6]).collect();
        places.extend(PROBE_SIZE..PROBE_SIZE + 7);
        places.extend(Q3_REMAP.iter().flat_map(|at| [*at, at + 7, at + 15, at - 2 * ROW, at - 2 * ROW + 15]));
        for at in places {
            let was: u8 = f.get(at);
            f.put(at, was ^ 0x41);
            let fixes = place(Guards::ALL);
            assert!(matches!(fixes, Layer::LeftOut(_)), "{at:#x}: {fixes:?}");
            f.put(at, was);
            assert_eq!(f.changed(&before), NONE, "{at:#x}");
        }
        for missing in [only(false, true, true), only(true, false, true), only(true, true, false), Guards::NONE] {
            assert!(matches!(place(missing), Layer::LeftOut(why) if why.contains("CMAC_RT_GUARDS")), "{missing:?}");
        }
        assert_eq!(f.changed(&before), NONE);
        assert_eq!(place(Guards::ALL), Layer::On);
    }

    /// What the title's reset does with the tile lists: each made out of the
    /// object its slot holds, or a new one; on the full grid A's slots are
    /// given B's instead.
    fn titles_reset(f: &Fake, full: bool, next: &mut u64) {
        let mut made = |slot: usize| {
            if f.get::<u64>(slot) == 0 {
                f.put(slot, *next);
                *next += 0x10;
            }
        };
        for (a, b) in TILE_PAIRS {
            for k in (0..TILE_SLOTS * 8).step_by(8) {
                made(b + k);
                if full { f.put(a + k, f.get::<u64>(b + k)) } else { made(a + k) }
            }
        }
    }

    fn tile_slots(f: &Fake) -> ([u64; 6], [u64; 6]) {
        let of = |[x, y]: [usize; 2]| std::array::from_fn(|i| f.get(if i < 3 { x + i * 8 } else { y + (i - 3) * 8 }));
        (of([TILE_BUF_A, TILE_VIEW_A]), of([TILE_BUF_B, TILE_VIEW_B]))
    }

    fn no_own_tiles() -> OwnTiles {
        [const { [const { AtomicU64::new(0) }; TILE_SLOTS] }; 2]
    }

    /// Vodka's `the_second_list_keeps_its_own_objects_over_a_level_that_shares`
    /// and `a_start_at_the_level_that_shares_gets_a_second_list_after_it`, with
    /// all of it done before the reset; and the teardown, which vodka leaves:
    /// it frees each object once and none is lost.
    #[test]
    fn the_a_lists_keep_their_own_objects_over_a_level_that_shares() {
        const FIRST: u64 = LOWEST_POINTER;
        let (f, own) = (Fake::new(), no_own_tiles());
        let mut next = FIRST;
        // SAFETY (the whole test): the made-up image.
        let mut run = |full: bool| {
            let parted = unsafe { part_tiles_at_reset(f.base, &own) };
            titles_reset(&f, full, &mut next);
            parted
        };
        assert_eq!(run(false), 0);
        let (a, b) = tile_slots(&f);
        assert!(a.iter().all(|x| !b.contains(x)));
        for _ in 0..3 {
            assert_eq!(run(true), 0);
            assert_eq!(tile_slots(&f), (b, b));
            // Another reset at the same level.
            assert_eq!(run(true), 6);
            assert_eq!(tile_slots(&f), (b, b));
            assert_eq!(run(false), 6);
            assert_eq!(tile_slots(&f), (a, b));
            assert_eq!(run(false), 0);
        }
        // A reset that finds the reflections off returns at once and leaves the slots.
        run(true);
        assert_eq!(unsafe { part_tiles_at_reset(f.base, &own) }, 6);
        assert_eq!(tile_slots(&f), (a, b));
        assert_eq!(run(true), 0);
        // The teardown finds what it finds at a level that does not share.
        assert_eq!(unsafe { part_tiles_at_teardown(f.base, Some(&own)) }, 6);
        assert_eq!(tile_slots(&f), (a, b), "each freed once");
        assert!(own.iter().flatten().all(|slot| slot.load(Relaxed) == 0), "nothing is kept of what it frees");
        // It empties the slots; the next start may share at once.
        for (x, y) in TILE_PAIRS {
            f.put(x, [0u64; TILE_SLOTS]);
            f.put(y, [0u64; TILE_SLOTS]);
        }
        assert_eq!((run(true), run(false)), (0, 6));
        let (again_a, again_b) = tile_slots(&f);
        assert!(again_a.iter().all(|x| *x != 0 && !again_b.contains(x) && !a.contains(x)));
        assert_eq!(next, FIRST + 4 * 6 * 0x10, "no object made or lost on the way");
        // Without the fixes the teardown clears, as the source's does.
        titles_reset(&f, true, &mut next);
        assert_eq!(unsafe { part_tiles_at_teardown(f.base, None) }, 6);
        assert_eq!(tile_slots(&f), ([0; 6], again_b));
    }

    /// Vodka's `full_detail_changes_only_the_half_grids_below_ultra`, on the
    /// made-up image: nothing but the frame update's jump at the placing (none
    /// for the grid alone); then the three rows, and nothing where one of them
    /// is neither grid.
    #[test]
    fn full_detail_changes_only_the_grids_below_ultra() {
        for (asked, hooked, jump) in [(FullGrid::On, false, true), (FullGrid::On, true, false), (FullGrid::GridOnly, false, false)] {
            let f = Fake::new();
            let before = f.all();
            let place = |guards: Guards| unsafe { place_full(asked, guards, hooked, RETAIL_BUILD, f.base, IMAGE) };
            let mut places: Vec<usize> = (0..4).flat_map(|row| [0, 4, 8].map(|i| TABLE + row * ROW + ROW_GRID + i)).collect();
            places.extend([UPSCALE_STORE.0, UPSCALE_STORE.0 + 6]);
            if jump {
                places.extend([SR_FRAME_UPDATE, SR_FRAME_UPDATE + 5]);
            }
            for at in places {
                let was: u8 = f.get(at);
                f.put(at, was ^ 0x40);
                assert!(matches!(place(Guards::ALL), Layer::LeftOut(_)), "{at:#x}");
                f.put(at, was);
            }
            assert!(matches!(place(only(true, true, false)), Layer::LeftOut(why) if why.contains("CMAC_RT_GUARDS")));
            assert_eq!(f.changed(&before), NONE);
            let full = place(Guards::ALL);
            assert_eq!(full, Layer::On);
            assert_eq!(is_jump(&f, SR_FRAME_UPDATE, 6), jump);
            assert!(inside(&f.changed(&before), &[FRAME_JUMP]));
            assert_eq!(full_line(asked, &full).contains("not upscaled"), asked == FullGrid::On);
            let placed = f.all();
            // SAFETY: the made-up image, checked by the placing.
            unsafe {
                assert_eq!(write_full_grid(f.base), Some(3));
                assert_eq!(grids(&f), [FULL_GRID; 4]);
                assert!(inside(&f.changed(&placed), &[0, 1, 2].map(|row| (TABLE + row * ROW + ROW_GRID, 12))));
                assert_eq!(write_full_grid(f.base), Some(0));
                f.put(TABLE + ROW + ROW_GRID, [1i32, 0, 1]);
                f.put(TABLE + ROW_GRID, HALF_GRID);
                assert_eq!(write_full_grid(f.base), None);
                assert_eq!(grids(&f), [HALF_GRID, [1, 0, 1], FULL_GRID, FULL_GRID]);
            }
        }
        // SAFETY: nothing is read.
        unsafe {
            assert_eq!(place_full(FullGrid::Off, Guards::ALL, false, RETAIL_BUILD, 0, 0), Layer::Off);
            assert_eq!(place_full(FullGrid::On, Guards::ALL, false, OTHER_BUILD, 0, 0), Layer::OtherBuild);
        }
    }

    /// The upscale byte with the full grid asked for: 0 at every level whose
    /// row has it, and the build's 1 while the row in use is still half.
    #[test]
    fn with_the_full_grid_the_switch_follows_the_row_in_use() {
        let f = Fake::new();
        let on = only(false, true, false);
        for full_rows in [false, true] {
            if full_rows {
                // SAFETY: the made-up image.
                assert_eq!(unsafe { write_full_grid(f.base) }, Some(3));
            }
            for tier in [-1i32, 0, 1, 2, 3, 9] {
                for was in [0u8, 1] {
                    f.put(GI_TIER, tier);
                    f.put(SR_UPSCALE, was);
                    // SAFETY: as above.
                    let held = unsafe { guards_now(f.base, on, false, false, true) }.held.unwrap();
                    let full = full_rows || tier >= 3;
                    assert_eq!(f.get::<u8>(SR_UPSCALE), u8::from(!full), "level {tier}");
                    assert_eq!(held.full(), full, "level {tier}");
                }
            }
        }
    }

    #[test]
    fn the_two_switches_from_vodka_are_read() {
        for on in [None, Some(""), Some(" 1 "), Some("ON"), Some("true"), Some("yes"), Some("all")] {
            assert_eq!(fixes_asked(on), (true, None), "{on:?}");
        }
        for off in ["0", "off", " No ", "false", "none"] {
            assert_eq!(fixes_asked(Some(off)), (false, None), "{off}");
        }
        assert_eq!(fixes_asked(Some("typo")), (true, Some("typo".to_owned())));
        for (value, full) in [("", FullGrid::Off), ("0", FullGrid::Off), ("off", FullGrid::Off), ("1", FullGrid::On), ("on", FullGrid::On)] {
            assert_eq!(read_from(&[("CMAC_FULL_REFLECTIONS", value)]), (Asked { full, ..Asked::default() }, Vec::new()), "{value}");
        }
        assert_eq!(full_asked(Some(" Grid ")), Ok(FullGrid::GridOnly));
    }

    // ------------------------------------------------ a whole start

    /// With no switch set at all: test build 2's bytes, and beside them the
    /// ultra row's three remap vectors and the seven bytes of the probe
    /// buffers' size. Below ultra every frame and every reset writes what test
    /// build 2 did (nothing, once the byte is right), and a level that shares
    /// the tile lists leaves none of it behind.
    #[test]
    fn an_unset_start_has_the_fixes_for_ultra_and_nothing_else_new() {
        if !in_its_own_process("defaults", &[]) {
            return;
        }
        let (f, plain) = (kept(), Fake::new());
        // SAFETY (the whole test): the made-up images.
        assert!(matches!(unsafe { place_guards(Guards::ALL, RETAIL_BUILD, plain.base, IMAGE) }, Outcome::On(_)));
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(FIXES.load(Relaxed) && !q3_ready() && !experimental() && !TUNING.load(Relaxed) && !full_grid_asked());
        assert_eq!(asked_now(), Asked::default());
        // The jumps' own four address bytes differ from image to image.
        let own = [(Q3_REMAP[0], 48), (PROBE_SIZE, 7), (SR_RESET + 1, 4), (SR_DESTROY + 1, 4)];
        let differ = f.changed(&plain.all());
        assert!(inside(&differ, &own), "{differ:#x?}");
        assert_eq!((vectors_of(f, 3), grids(f)), ([MEDIUM_REMAP; 3], [HALF_GRID, HALF_GRID, HALF_GRID, FULL_GRID]));
        assert_eq!(f.bytes(SR_FRAME_UPDATE, 6), SR_FRAME_UPDATE_ENTRY, "not hooked");
        let mut next = LOWEST_POINTER;
        let mut reset = |full: bool| {
            unsafe { on_sr_reset(std::ptr::null_mut()) };
            titles_reset(f, full, &mut next);
        };
        reset(false);
        let placed = f.all();
        for level in [0i32, 1, 2, 1, 2] {
            f.put(GI_TIER, level);
            reset(false);
            frame();
            assert!(!cmac_gpu::rrhit::full_res_reflections());
        }
        assert_eq!(f.changed(&placed), NONE, "nothing written below ultra");
        // To ultra, twice, and back.
        let lists = tile_slots(f);
        f.put(GI_TIER, 3i32);
        reset(true);
        reset(true);
        frame();
        assert_eq!((tile_slots(f), f.get::<u8>(SR_UPSCALE)), ((lists.1, lists.1), 1));
        assert!(cmac_gpu::rrhit::full_res_reflections(), "the title's own ultra has the full grid");
        f.put(GI_TIER, 2i32);
        reset(false);
        frame();
        assert_eq!(f.changed(&placed), NONE, "as if ultra had never been chosen");
        // The teardown at ultra gives the A lists their own back too.
        reset(true);
        TILES.store(true, Relaxed);
        unsafe { on_sr_destroy(std::ptr::null_mut()) };
        assert_eq!(tile_slots(f), lists);
    }

    /// `CMAC_FULL_REFLECTIONS=1`: nothing but the frame update's jump at the
    /// start; the grid at the first reset, the byte with it. While Beer RR has
    /// the title's reflections raw the rows and the byte are its own; once it
    /// has stood down, with the rows half again, the next reset fills them.
    #[test]
    fn a_full_detail_start_fills_the_grid_at_the_reset() {
        if !in_its_own_process("full", &[("CMAC_FULL_REFLECTIONS", "1")]) {
            return;
        }
        let f = kept();
        let before = f.all();
        // SAFETY (the whole test): the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(asked_now().full == FullGrid::On && full_grid_asked() && !q3_ready());
        let start = [ROW_VECTORS, RESET_JUMP, DESTROY_JUMP, FRAME_JUMP, (PROBE_SIZE, 7)];
        assert!(inside(&f.changed(&before), &start) && is_jump(f, SR_FRAME_UPDATE, 6));
        frame();
        assert_eq!((f.get::<u8>(SR_UPSCALE), cmac_gpu::rrhit::full_res_reflections()), (1, false), "still half: not before a reset");
        let reset = || unsafe { on_sr_reset(std::ptr::null_mut()) };
        reset();
        assert_eq!((grids(f), f.get::<u8>(SR_UPSCALE)), ([FULL_GRID; 4], 0));
        assert!(cmac_gpu::rrhit::full_res_reflections());
        for tier in [0i32, 1, 2, 3] {
            f.put(GI_TIER, tier);
            // The title's time of day update sets it.
            f.put(SR_UPSCALE, 1u8);
            unsafe { on_sr_frame_update(std::ptr::null_mut()) };
            assert_eq!(f.get::<u8>(SR_UPSCALE), 0, "level {tier}");
        }
        assert_eq!(ultra_row(f), ULTRA_ROW, "no other value of the row");
        // Raw reflections, and their end.
        f.put(GI_TIER, 1i32);
        for row in 0..3 {
            f.put(TABLE + row * ROW + ROW_GRID, HALF_GRID);
        }
        f.put(SR_UPSCALE, 1u8);
        let armed = crate::rrtitle::title_guard::ArmedAs::new(crate::rrtitle::TitleMode::Beer);
        let ours = GRID_WRITES.load(Relaxed);
        frame();
        reset();
        // (`crate::rrtitle` may write the rows at that reset, this module does not.)
        assert_eq!((GRID_WRITES.load(Relaxed), f.get::<u8>(SR_UPSCALE)), (ours, 1));
        drop(armed);
        for row in 0..3 {
            f.put(TABLE + row * ROW + ROW_GRID, HALF_GRID);
        }
        reset();
        assert_eq!((grids(f), f.get::<u8>(SR_UPSCALE)), ([FULL_GRID; 4], 0));
        assert_eq!(GRID_WRITES.load(Relaxed), ours + 1);
    }

    /// `CMAC_FULL_REFLECTIONS=grid`, vodka's own form: the byte stays the
    /// build's below ultra, and the frame update is not hooked.
    #[test]
    fn a_grid_alone_start_leaves_the_switch() {
        if !in_its_own_process("grid", &[("CMAC_FULL_REFLECTIONS", "grid"), ("CMAC_RT_ULTRA_FIXES", "0")]) {
            return;
        }
        let f = kept();
        // SAFETY (the whole test): the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        unsafe { on_sr_reset(std::ptr::null_mut()) };
        assert_eq!((grids(f), f.get::<u8>(SR_UPSCALE)), ([FULL_GRID; 4], 1));
        assert!(cmac_gpu::rrhit::full_res_reflections());
        assert_eq!(f.bytes(SR_FRAME_UPDATE, 6), SR_FRAME_UPDATE_ENTRY);
        assert_eq!((vectors_of(f, 3), f.bytes(PROBE_SIZE, 7)), ([SAFE_REMAP; 3], PROBE_SIZE_CODE.to_vec()));
    }

    /// Runs `test` alone in a process of its own with these switches, as
    /// `install` reads the environment and keeps what it placed. True in
    /// that process, false in the one that waited for it.
    fn in_its_own_process(mark: &str, switches: &[(&str, &str)]) -> bool {
        if std::env::var_os("CMAC_TEST_RT_START").is_some_and(|m| m == mark) {
            return true;
        }
        let thread = std::thread::current();
        let mut run = std::process::Command::new(std::env::current_exe().unwrap());
        run.args(["--exact", thread.name().unwrap(), "--nocapture"]).env("CMAC_TEST_RT_START", mark);
        for name in [
            "CMAC_RT_GUARDS",
            "CMAC_RT_QUALITY",
            "CMAC_RT_GI_ULTRA",
            "CMAC_RT_EXPERIMENTAL",
            "CMAC_RT_Q3_PROBES",
            "CMAC_RT_PROBE_ATLAS_32",
            "CMAC_RR_DENOISER",
            "CMAC_FULL_REFLECTIONS",
            "CMAC_RT_ULTRA_FIXES",
        ] {
            run.env_remove(name);
        }
        let out = run.envs(switches.iter().copied()).output().unwrap();
        assert!(out.status.success(), "{mark}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        false
    }

    /// A made-up image that stays for the process: `install`'s own thread
    /// looks at it from here on.
    fn kept() -> &'static Fake {
        Box::leak(Box::new(Fake::new()))
    }

    /// With none of the new switches set, and the fixes for ultra off, a start
    /// writes what test build 2 wrote and nothing else: the reset's and the
    /// teardown's jumps and the
    /// ultra row's five vectors at the start, then below ultra the upscale
    /// byte back to 1 and at ultra nothing at all. The frame update is not
    /// hooked, and no other value of a preset row is touched.
    #[test]
    fn an_unset_start_writes_what_test_build_2_wrote() {
        if !in_its_own_process("unset", &[("CMAC_RT_ULTRA_FIXES", "0")]) {
            return;
        }
        let f = kept();
        let before = f.all();
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) }, "the reset is hooked");
        assert!(!q3_ready() && !experimental() && !TUNING.load(Relaxed));
        // Exactly the bytes that differ: [1, 1, 1, 1] to [1, 2, 1, 1] is the high half of the
        // second number; to [0, 0.25, 0, 0] the high halves of the first, third and fourth and
        // the highest byte of the second and the one below it.
        let vectors = |runs: Vec<(usize, usize)>| -> Vec<(usize, usize)> {
            runs.into_iter().filter(|(at, _)| (ROW_VECTORS.0..ROW_VECTORS.0 + ROW_VECTORS.1).contains(at)).collect()
        };
        let changed = f.changed(&before);
        assert!(inside(&changed, &[ROW_VECTORS, RESET_JUMP, DESTROY_JUMP]), "{changed:#x?}");
        let mut expected: Vec<(usize, usize)> = Q3_ROUGH.iter().map(|at| (at + 6, 2)).collect();
        for at in Q3_REMAP {
            for k in 0..4usize {
                let now: [u8; 4] = SAFE_REMAP[k].to_le_bytes();
                let was: [u8; 4] = 1.0f32.to_le_bytes();
                expected.extend((0..4).filter(|b| now[*b] != was[*b]).map(|b| (at + k * 4 + b, 1)));
            }
        }
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (at, len) in expected {
            match merged.last_mut() {
                Some((start, l)) if *start + *l == at => *l += len,
                _ => merged.push((at, len)),
            }
        }
        assert_eq!(vectors(changed), merged);
        assert!(is_jump(f, SR_RESET, 7) && is_jump(f, SR_DESTROY, 16));
        assert_eq!(f.bytes(SR_FRAME_UPDATE, 6), SR_FRAME_UPDATE_ENTRY, "not hooked");
        assert_eq!(ultra_row(f), ULTRA_ROW);
        assert_eq!((f.get::<i32>(Q2 + ROW_STEPS), f.get::<i32>(Q2 + ROW_ATLAS)), (24, 16));
        // Frames: below ultra the byte is held at 1, at ultra it is whatever the title has.
        let placed = f.all();
        for (tier, was, want) in [(2i32, 0u8, 1u8), (2, 1, 1), (0, 0, 1), (3, 0, 0), (3, 1, 1), (2, 1, 1)] {
            f.put(GI_TIER, tier);
            f.put(SR_UPSCALE, was);
            frame();
            assert_eq!(f.get::<u8>(SR_UPSCALE), want, "level {tier}, was {was}");
        }
        assert_eq!(f.changed(&placed), NONE);
        assert_eq!(tuned(f), OWN_VALUES);
        assert_eq!(SPATIAL.taken.load(Relaxed), 0, "no lock taken");
    }

    /// Crisp, as test build 2's row asks for it: the eighteen values and nothing beside
    /// them while Ray Reconstruction denoises, and nothing at all while it does not
    /// (2026-12-23: test build 3 ran without it, and Crisp alone left the reflections
    /// grainier than the title's own).
    #[test]
    fn a_crisp_start_writes_what_test_build_2_wrote() {
        if !in_its_own_process("crisp", &[("CMAC_RT_QUALITY", "crisp"), ("CMAC_RT_ULTRA_FIXES", "0")]) {
            return;
        }
        let f = kept();
        let before = f.all();
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        for _ in 0..3 {
            frame();
        }
        assert_eq!((tuned(f), WROTE.load(Relaxed)), (OWN_VALUES, 0), "no Ray Reconstruction here: the title's own");
        // (The module's own thread, which sees none either, keeps out meanwhile.)
        TUNING.store(false, Relaxed);
        for _ in 0..3 {
            tune_now(f.base, asked_now(), true);
        }
        let mut allowed = vec![ROW_VECTORS, RESET_JUMP, DESTROY_JUMP];
        allowed.extend(TUNE_WRITES);
        assert!(inside(&f.changed(&before), &allowed));
        assert_eq!((tuned(f).spatial, tuned(f).cap1, tuned(f).trace4), (2, 2, [112.5, 225.0, 112.5, 112.5]));
        assert_eq!(WROTE.load(Relaxed), Which::Crisp as u32);
        assert_eq!(ultra_row(f), ULTRA_ROW);
        assert_eq!(f.bytes(SR_FRAME_UPDATE, 6), SR_FRAME_UPDATE_ENTRY);
        tune_now(f.base, asked_now(), false);
        assert_eq!((tuned(f), WROTE.load(Relaxed)), (OWN_VALUES, 0), "put back when it stops");
    }

    /// The source's
    /// `ultra_gi_opt_in_installs_q3_safety_clamps_without_experimental_rt`, as a
    /// whole start, without the fixes for ultra, which the source has not.
    #[test]
    fn an_ultra_layer_start_changes_ultra_and_not_the_high_row() {
        if !in_its_own_process("ultra", &[("CMAC_RT_GI_ULTRA", "1"), ("CMAC_RT_Q3_PROBES", "16"), ("CMAC_RT_ULTRA_FIXES", "0")]) {
            return;
        }
        let f = kept();
        f.put(GI_TIER, 3i32);
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(q3_ready() && !experimental());
        assert_eq!(ultra_row(f), (16, 2, 2.0, [2, 2, 2], 16, 16));
        assert_eq!((f.get::<i32>(Q2 + ROW_STEPS), f.get::<i32>(Q2 + ROW_ATLAS)), (24, 16));
        assert_eq!(f.get::<u8>(SR_UPSCALE), 0, "written at once, as in the source");
        assert!(cmac_gpu::rrhit::full_res_reflections());
        assert_eq!(f.get::<[f32; 4]>(Q3_ROUGH[0]), SAFE_ROUGH);
        // Back below ultra.
        f.put(GI_TIER, 2i32);
        frame();
        assert_eq!(f.get::<u8>(SR_UPSCALE), 1);
        assert!(!cmac_gpu::rrhit::full_res_reflections());
        // The reset writes the row again, with the clamp.
        f.put(PROBE_CLAMP, 32i32);
        f.put(Q3_CAPS[2], 16i32);
        // SAFETY: the hook as the title's reset calls it; it takes nothing.
        unsafe { on_sr_reset(std::ptr::null_mut()) };
        assert_eq!(ultra_row(f), (16, 2, 2.0, [2, 2, 2], 16, 16));
        assert_eq!(tuned(f), OWN_VALUES);
    }

    /// The experimental layer's start: the high row's steps and the Ultra GI
    /// layer; and with the raw preset the ultra row's caps follow it.
    #[test]
    fn an_experimental_start_has_both_layers() {
        if !in_its_own_process("experimental", &[("CMAC_RT_EXPERIMENTAL", "on"), ("CMAC_RT_QUALITY", "raw")]) {
            return;
        }
        let f = kept();
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(q3_ready() && experimental());
        assert_eq!((f.get::<i32>(Q2 + ROW_STEPS), f.get::<i32>(Q2 + ROW_ATLAS)), (32, 16));
        assert_eq!(ultra_row(f), (32, 4, 2.0, [1, 1, 0], 16, 32));
        frame();
        assert_eq!((tuned(f).denoise, tuned(f).spatial), (0, 0));
    }

    /// A preset whose places are not the build's is left out, and the ultra
    /// layer does not follow it: the title's denoiser runs, so its caps do.
    #[test]
    fn a_tuning_left_out_does_not_reach_the_ultra_row() {
        if !in_its_own_process("left-out", &[("CMAC_RT_GI_ULTRA", "1"), ("CMAC_RT_QUALITY", "raw"), ("CMAC_RT_EXPERIMENTAL", "1")]) {
            return;
        }
        let f = kept();
        f.put(SR_CAP1, 15i32);
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(q3_ready() && !experimental() && !TUNING.load(Relaxed));
        assert_eq!(ultra_row(f), (32, 4, 2.0, [2, 2, 2], 16, 32));
        assert_eq!(f.get::<i32>(Q2 + ROW_STEPS), 24);
        frame();
        assert_eq!(tuned(f), Globals { cap1: 15, ..OWN_VALUES });
    }

    /// With the guards off nothing is hooked, the ultra layer is left out, and
    /// the caller is told that the reset is not hooked; a preset still stands.
    #[test]
    fn a_start_without_the_guards_says_the_reset_is_not_hooked() {
        let switches = [("CMAC_RT_GUARDS", "0"), ("CMAC_RT_GI_ULTRA", "1"), ("CMAC_RT_QUALITY", "max")];
        if !in_its_own_process("no-guards", &switches) {
            return;
        }
        let f = kept();
        let before = f.all();
        // SAFETY: the made-up image.
        assert!(!unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        assert!(!q3_ready());
        // (The module's own thread may have looked by now: the preset's values and nothing else.)
        assert!(inside(&f.changed(&before), &TUNE_WRITES));
        frame();
        assert!(inside(&f.changed(&before), &TUNE_WRITES));
        assert_eq!(tuned(f).iters, 3);
        // Another build: nothing at all.
        // SAFETY: nothing is read on another build.
        assert!(!unsafe { install(OTHER_BUILD, 0, 0) });
    }

    /// `CMAC_RR_DENOISER`: written while Ray Reconstruction denoises, and the
    /// title's own values, as they were just before, put back when it does
    /// not; the ultra row's caps follow.
    #[test]
    fn the_denoiser_that_follows_ray_reconstruction_comes_and_goes() {
        if !in_its_own_process("rr-raw", &[("CMAC_RR_DENOISER", "raw"), ("CMAC_RT_GI_ULTRA", "1")]) {
            return;
        }
        let f = kept();
        // SAFETY: the made-up image.
        assert!(unsafe { install(RETAIL_BUILD, f.base, IMAGE) });
        let asked = asked_now();
        assert!(TUNING.load(Relaxed) && asked.rr == RrDenoiser::Raw);
        // By now the title has set some values itself, by its reflection quality.
        f.put(SR_CAP1, 2i32);
        f.put(SR_CAP2, 2i32);
        let own = tuned(f);
        let titles = f.all();
        tune_now(f.base, asked, false);
        assert_eq!(f.changed(&titles), NONE, "Ray Reconstruction off: nothing written");
        for _ in 0..3 {
            tune_now(f.base, asked, true);
            assert_eq!((tuned(f).denoise, tuned(f).spatial, tuned(f).cap1), (0, 0, 1));
            assert_eq!(ultra_row(f).3, [1, 1, 0], "the ultra row follows");
        }
        assert_eq!(WROTE.load(Relaxed), Which::Raw as u32);
        tune_now(f.base, asked, false);
        assert_eq!(tuned(f), own, "the title's own of just before, not the build's");
        assert_eq!(WROTE.load(Relaxed), 0);
        assert_eq!(ultra_row(f).3, [2, 2, 2]);
    }
    #[test]
    fn a_line_is_said_for_the_first_four_writes_and_then_as_the_count_doubles() {
        let said: Vec<u32> = (0..40).filter(|n| worth_a_line(*n)).collect();
        assert_eq!(said, [0, 1, 2, 3, 7, 15, 31]);
        assert!(worth_a_line(1023) && !worth_a_line(1024) && !worth_a_line(u32::MAX));
    }
}
