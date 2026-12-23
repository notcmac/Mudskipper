//! What the launcher's window chooses, and the settings a run gets for it:
//! those of `scripts/play.ps1` (a test holds the two to each other).

use std::collections::BTreeMap;

pub(super) use mudskipper_hle::maker::CpuMaker;

pub(super) type Set = &'static [(&'static str, &'static str)];

const BASE: Set = &[
    ("MUD_TEXTURE_NO_WAIT", "1"),
    ("MUD_RELAY", "2"),
    ("MUD_WIDE_BACK", "1"),
    ("MUD_CARD_REHASH_RUNS", "1"),
    ("MUD_JOIN_COPIES", "1"),
    ("MUD_INDIRECT_WINDOW", "1"),
    ("MUD_RELAY_COPY", "1"),
    ("MUD_CARD_STEPS", "2"),
    ("MUD_INDIRECT_BATCH", "2"),
    ("MUD_MAP_THREADS", "1"),
    ("MUD_TITLE_PRIORITIES", "0"),
    // (`MUD_CARD_AWAKE=1` was here until 2026-12-02: on an RX 7900 XTX
    // the card stood 99.9 % busy with it off, and the frame rate was the
    // same on and off in one recording (28.3 against 28.4 fps in heavy
    // scenes). It kept the card at 100 % in menus. Live in F1, or the box.)
    ("MUD_SHOW_AFTER", "1"),
    // The lighting stand-in's estimate in full, with a floor of 0.2 indoors
    // (2026-11-30 on an RX 7900 XTX: interiors no longer black, out of doors
    // as the game lights it; 0.6-0.9 ms a frame). `MUD_AMBIENT=0` in the
    // box: the game's own light alone, as for a while that day.
    ("MUD_AMBIENT", "1.0"),
    ("MUD_AMBIENT_FLOOR", "0.2"),
    ("MUD_TABLE_TEMPLATES", "0"),
    // Faster shader math on every PC (GPU busy 29.66 -> 28.20 ms on an
    // RX 7900 XTX) and streamed textures kept decoded across runs (the second
    // start found 98 % of them; up to 32 GB on disk, `MUD_DSTORAGE_STORE_GB`):
    // Mudskipper(1)'s, out from the 2026-12-06 evening merge (plan rule 1),
    // back by the user's word, 2026-12-07: keep the previous build's switch settings on both engines. `=0` in the box turns either off.
    ("MUD_LEGACY_MUL", "data"),
    ("MUD_DSTORAGE_STORE", "1"),

    ("MUD_FRAME_INTERVAL_MS", "33.333"),
];
const SAFE: Set = &[("MUD_UNDER_WIDE", "0"), ("MUD_LAND_ECHO", "0")];
const NOT_SAFE: Set = &[("MUD_THIN", "1"), ("MUD_JOIN_PARTS", "8"), ("MUD_UPLOAD_AHEAD", "1")];
// Ray tracing on: on an AMD card the title's structures built on the card
// through DXR and traced by the replacement shaders (`MUD_RT_HOST`,
// `mudskipper_gpu::rt`; the title's own builder, `MUD_BVH_BUILDER`, where
// host ray tracing cannot run). 2026-12-10: run P1 at 45 fps native 1440p,
// the picture clean in R28.
const RAY_TRACING: Set = &[("MUD_RT_HOST", "1"), ("MUD_BVH_BUILDER", "1")];
const BORDERLESS: Set = &[("MUD_BORDERLESS", "1")];
const FRAMEGEN: Set = &[("MUD_FSR_FRAMEGEN", "1")];
const FAST: Set = &[
    ("MUD_PORT_GUARD", "1"),
    ("MUD_PORT_JOURNAL", "1"),
    ("MUD_PORT_DESCRIPTORS", "1"),
    ("MUD_PORT_CONSTANTS", "1"),
    ("MUD_CARD_BUFFERS_MIN_MB", "1"),
    // The changed ranges go up on the drawing queue, not on a copy queue of
    // their own: 2026-11-30 on an RX 7900 XTX, in streets of 5,000-7,500
    // draws, the drawing queue stood 6-12 ms a frame at the copy queue's
    // wait (1.5-3.4 ms without); with the medium graphics, 33 to 33-40 fps.
    ("MUD_UP_QUEUE", "0"),
    ("MUD_JOIN_BARRIERS", "1"),
    ("MUD_WIDE_SPIN", "200"),
    // 16 translator threads (were 12; 2026-11-30 on an i9-14900KF the user
    // chose 16: GPU busy 94 -> 100%, though as many lists came late).
    // Mudskipper(1)'s `auto`: half the logical processors, 4 to 16 (the same
    // 16 on a 32-thread CPU). At 16 from the 2026-12-06 evening merge, `auto`
    // again by the user's word, 2026-12-07: keep the previous build's switch settings on both engines.
    ("MUD_THIN_THREADS", "auto"),
    ("MUD_PLACED_ORDER", "1"),
    ("MUD_GPU_ONLY", "1"),
    ("MUD_ASYNC_ALIAS", "1"),
    ("MUD_PIPELINE_WAIT_MS", "50"),
    ("MUD_PIPELINE_BOOK", "1"),
    ("MUD_DSTORAGE_PRIORITY", "below"),
    ("MUD_PICKED_WRITES", "2"),
    ("MUD_PRECISE_BARRIERS", "1"),
    ("MUD_TITLE_CBV_ALIGN", "256"),
    // The title's graphics heap on a twin in the card's own memory
    // (`mudskipper-gpu`'s `port::twin`), as an NVIDIA card has it: on the
    // RX 7900 XTX with the rest of Fast, 40.0 fps against 36.5, the card
    // 23.9 ms a frame against 27.4, 1% low 25.6 against 23.7, nothing torn
    // (2026-12-07, recordings 165113 against 164236; plan P0.2).
    ("MUD_PORT_TWIN", "1"),
    ("MUD_TITLE_RING_PAGES", "64"),
    ("MUD_TITLE_PUMP_RETIRE", "1"),
    ("MUD_TITLE_PUMP_POLL", "1"),
    ("MUD_TITLE_PUMP_WAIT_US", "1500"),
    ("MUD_TITLE_POLL_MID", "1"),
    ("MUD_SEND_STAGE", "1"),
    ("MUD_TITLE_SUBMIT_MERGE", "1"),
    // Barriers joined (were in the extra set; 2026-11-30 on an RX 7900 XTX with
    // the game's threads on the E-cores: about 30 fps before, 30-40 with them).
    ("MUD_JOIN_BARRIERS_MORE", "1"),
    ("MUD_JOIN_CLAMP_BARRIERS", "1"),
    ("MUD_TARGET_BARRIERS", "1"),
    // Mesh shaders given the game's own vertex and primitive counts
    // (2026-11-30 on an RX 7900 XTX, the same street at FSR Balanced: 29 fps,
    // 90th percentile 36 ms, worst 38 ms, steady, against 26 fps, 52 and 56 ms
    // in a sawtooth without). The box's `MUD_MESH_REAL_COUNTS=0` turns it
    // off.
    ("MUD_MESH_REAL_COUNTS", "1"),
    // Mudskipper(1)'s four, out from the 2026-12-06 evening merge (plan rule
    // 1), back by the user's word, 2026-12-07: keep the previous build's switch settings on both engines. Each measured on an RX 7900 XTX; `=0` in the box
    // turns one off:
    // - `MUD_TABLE_FILL=1` (needs `MUD_PORT_DESCRIPTORS` above) and
    //   `MUD_READBACK_EVENTS=1`: 34.0 against 32.9 fps, 1% low 22.9 against
    //   20.1, 2 hitches a minute against 9, the submitting thread 1.8 ms
    //   lighter; readback events alone 33.5 fps, 1% low 21.0, 2.0 ms
    //   lighter; no picture change in either;
    // - `MUD_FILL_CLOSE=1` (live in F1): against the mean of three runs with
    //   the two above, 35.0 against 33.7 fps, 1% low 25.3 against 22.2, the
    //   submitting thread 19.7 against 23.9 ms, half the hitches;
    // - `MUD_RECORD_THREADS=auto` (eight of the game's recording threads from
    //   20 logical processors on, with an i9-14900KF): 35.4 against 33.7 fps,
    //   1% low 24.8 against 22.2, the submitting thread 18.1 against 23.9 ms.
    ("MUD_TABLE_FILL", "1"),
    ("MUD_READBACK_EVENTS", "1"),
    ("MUD_FILL_CLOSE", "1"),
    ("MUD_RECORD_THREADS", "auto"),
];
/// What an NVIDIA RTX card leaves out of [`FAST`] (`MUD_NV_FAST`)
/// ([`nv_fast`]): those [`Choices::settings`]'s test
/// `an_nvidia_card_draws_whole_by_default` names as having made the twin's
/// pictures shards (`mudskipper_gpu::maker::NVIDIA`; `MUD_MESH_REAL_COUNTS`
/// alone shattered houses, trees, the player and the road).
const NOT_ON_NVIDIA: [&str; 5] =
    ["MUD_MESH_REAL_COUNTS", "MUD_PICKED_WRITES", "MUD_TITLE_RING_PAGES", "MUD_TITLE_SUBMIT_MERGE", "MUD_SEND_STAGE"];

/// Whether an NVIDIA RTX card with the Fast choice gets [`FAST`] but
/// [`NOT_ON_NVIDIA`] (`MUD_NV_FAST`, in the launcher's environment; on by
/// default since 2026-12-06, `0`: none of it, as before). Measured 14-15 fps against 12-13 without
/// (run nv-fastrest). Only for Mudskipper's own engine on the card
/// (`MUD_NV_ENGINE=mudskipper`). Read once.
fn nv_fast() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("MUD_NV_FAST").map_or(true, |v| !matches!(v.trim(), "0" | "off")))
}

/// Buffers' copies in the card's memory from 256 KiB at most: a 24 GB
/// card's 64 KiB stays (`mudskipper-gpu`'s `card_min_bytes`). (The faster
/// shader math is in [`BASE`] again, as in Mudskipper(1), by the user's word, 2026-12-07: keep the previous build's switch settings on both engines.)
const GPU_OPT: Set = &[("MUD_CARD_BUFFERS_MIN_KB_AT_MOST", "256")];
/// The title's threads on the slow cores where the processor has two kinds,
/// its main, render and submission threads as it named them
/// (`mudskipper-gpu`'s `cores::title_slow`).
const SLOW_CORES: Set = &[("MUD_TITLE_SLOW_CORES", "2")];
/// The game's own graphics levels at medium where the console build has them
/// higher: those at 2, and volumetrics and water at 4, to 1 (the user's
/// choice, 2026-11-30: volumetrics weigh on an RX 7900 XTX); those at 0 and 1
/// as they are (`mudskipper-loader`'s `title_quality`, for this build of the game
/// only). They start there; the in-game menu (F1) can change them while the
/// game runs.
const MEDIUM_GRAPHICS: Set = &[("MUD_TITLE_QUALITY", "directionalShadowQuality=1,localShadowQuality=1,hairQuality=1,mirrorQuality=1,tessellation=1,textureQuality=1,volumetricsQuality=1,waterQuality=1,decalQuality=1,particleLightingQuality=1,waterLightingQuality=1,waterSimulationQuality=1")];
/// The same levels at their lowest: 0, but the sun's shadows at 1 (its
/// levels go 1536, 1280, 2048, 4096 a cascade: 1 is the smallest).
const LOW_GRAPHICS: Set = &[("MUD_TITLE_QUALITY", "directionalShadowQuality=1,localShadowQuality=0,hairQuality=0,mirrorQuality=0,tessellation=0,textureQuality=0,volumetricsQuality=0,waterQuality=0,decalQuality=0,particleLightingQuality=0,waterLightingQuality=0,waterSimulationQuality=0")];
/// Above the console: the levels it has at 2 to 3, but the sun's shadows,
/// the local lights' shadows and the textures at the console's own 2;
/// volumetrics and water as the console has them (4). Heavier for the
/// graphics card.
///
/// Those three stay at 2 because the game's buffers for them come out of
/// its fixed console heap ("Game Physical", 2,199 MiB, the same on every
/// PC: the game sizes it, not the PC's memory). At 3 (sun shadows 4096 a
/// cascade, local atlas tiles 1024) the heap filled within seconds of play
/// and the game stopped itself at its allocator's failure (int3 at
/// game+0x2219650 from +0x4fac413; its crash note: Game Physical
/// 2276479040/2305818624), on an RX 7900 XTX and an RTX 5070 Ti alike
/// (2026-12-06). F1 can still raise them; the same heap then limits them.
/// (Mudskipper(1) had the three at 3 again, its copy of this line being the
/// 2026-12-05 one from before that crash; put back at the 2026-12-06 evening
/// merge, with `scripts/play.ps1`'s `-HighGraphics`.)
const HIGH_GRAPHICS: Set = &[("MUD_TITLE_QUALITY", "directionalShadowQuality=2,localShadowQuality=2,hairQuality=3,mirrorQuality=3,tessellation=3,textureQuality=2,decalQuality=3,particleLightingQuality=3,waterLightingQuality=3,waterSimulationQuality=3")];
/// The game's graphics presets: saved name, label, and its levels (the
/// console's own: none set). The last five are LARP More Better's
/// (2026-12-22, `mudskipper_menu::lmb_presets`): cmac's alone, so they have no
/// levels for Mudskipper's engine, and more than levels ([`super::more_better`]).
pub(super) const GRAPHICS: [(&str, &str, Set); 9] = [
    ("low", "Low", LOW_GRAPHICS),
    ("medium", "Medium", MEDIUM_GRAPHICS),
    ("console", "Console (Series X)", &[]),
    ("high", "High", HIGH_GRAPHICS),
    (MORE_BETTER[0].key, MORE_BETTER[0].name, &[]),
    (MORE_BETTER[1].key, MORE_BETTER[1].name, &[]),
    (MORE_BETTER[2].key, MORE_BETTER[2].name, &[]),
    (MORE_BETTER[3].key, MORE_BETTER[3].name, &[]),
    (MORE_BETTER[4].key, MORE_BETTER[4].name, &[]),
];
const MORE_BETTER: [mudskipper_menu::lmb_presets::Preset; 5] = mudskipper_menu::lmb_presets::ALL;
/// The preset that is the console's own levels ([`GRAPHICS`]).
pub(super) const CONSOLE_GRAPHICS: usize = 2;

/// The defaults the launcher's file was saved under, kept in it as
/// `defaults` (since 2026-12-10; a file without it was saved under the
/// defaults before), which [`graphics_moved_once`] reads. Dates compare as
/// text.
const DEFAULTS_OF: &str = "2026-12-12";

/// Whether a saved file's graphics move to the game's own levels (the
/// Series X ones) on reading: held at the old default, medium, and saved
/// under the defaults before the game's own became the default. Where cmac
/// plays that was 2026-12-10; where Mudskipper plays 2026-12-12 (the user:
/// "make series x setting default"; Mud's change, merged 2026-12-12).
fn graphics_moved_once(c: &Choices, saved: Option<&str>, defaults: Option<&str>) -> bool {
    let since = if c.plays_mudskipper() { "2026-12-12" } else { "2026-12-10" };
    saved == Some(GRAPHICS[1].0) && defaults.is_none_or(|d| d < since)
}
/// How far the game draws its detail where the NVIDIA engine plays (`nv_draw`;
/// 2026-12-19, players on RTX 40 cards: trees, grass, cars and props popping
/// in, and their shadows with them). Console is the game's own distances;
/// High and Ultra push them out ([`super::cmac::draw_settings`]). High by
/// default.
pub(super) const DRAW: [(&str, &str); 3] = [("console", "Console"), ("high", "High"), ("ultra", "Ultra")];

/// DLSS 5 neural rendering where the NVIDIA engine plays on an RTX card
/// (`nv_neural`; 2026-12-19, ported from vodka 0.7.7): off, or on with the
/// model at this part of each side. F1's `neural_rendering` and
/// `neural_rendering_scale` rows by the same words.
pub(super) const NEURAL: [(&str, &str); 5] = [("off", "Off"), ("100%", "On, full size"), ("75%", "On, 75%"), ("50%", "On, 50%"), ("25%", "On, 25%")];

/// One of DLSS 5's eight live controls beside [`NEURAL`] (2026-12-22, the
/// add-ons plan; from vodka, skuza-oss/vodka, GPL-3.0-or-later, 10616aa):
/// its key in the launcher's file, F1's row it is handed to, and that row's
/// values by F1's own words (`cmac-game` `settings.rs`), the default first
/// as vodka's launcher has them.
pub(super) struct NeuralRow {
    pub own: &'static str,
    pub menu: &'static str,
    pub values: &'static [&'static str],
}

/// DLSS 5's eight controls, in F1's order ([`Choices::neural_more`]).
pub(super) const NEURAL_ROWS: [NeuralRow; 8] = [
    NeuralRow { own: "nv_neural_passes", menu: "neural_rendering_passes", values: &["1x", "2x", "3x"] },
    NeuralRow { own: "nv_neural_style", menu: "neural_rendering_style", values: &["natural", "standard", "cinematic"] },
    NeuralRow { own: "nv_neural_strength", menu: "neural_rendering_strength", values: &["100%", "80%", "60%", "40%", "20%"] },
    NeuralRow { own: "nv_neural_detail", menu: "neural_rendering_detail", values: &["100%", "75%", "50%", "25%", "0%"] },
    NeuralRow { own: "nv_neural_local_tone", menu: "neural_rendering_local_tone", values: &["0%", "25%", "50%", "75%", "100%"] },
    NeuralRow { own: "nv_neural_skin_detail", menu: "neural_rendering_skin_detail", values: &["auto", "0%", "25%", "50%", "75%", "100%"] },
    NeuralRow { own: "nv_neural_auto_mask", menu: "neural_rendering_auto_mask", values: &["on", "off"] },
    NeuralRow { own: "nv_neural_preset", menu: "neural_rendering_preset", values: &["auto", "A", "B"] },
];

/// Intel XeSS frame generation where the NVIDIA engine plays (`nv_xess_fg`;
/// 2026-12-19, the components audit): off, or 2x to 4x, with the XeSS
/// component from Ready Check. F1's `xess_fg` start row by the same words.
pub(super) const XESS_FG: [(&str, &str); 4] = [("0", "Off"), ("2", "2x"), ("3", "3x"), ("4", "4x")];

/// Who presents DLSS frame generation's frames on an RTX card
/// (`nv_fg_backend`; 2026-12-19): CMAC's own pacer, or NVIDIA Streamline
/// with the Streamline component from Ready Check. F1's `fg_backend` start
/// row by the same words.
pub(super) const FG_BACKEND: [(&str, &str); 2] = [("ngx", "CMAC"), ("streamline", "Streamline")];

/// DLSS INT8 acceleration on an RTX 20 or 30 card (`nv_dlss_int8`;
/// 2026-12-19, ported from vodka 0.7.7's `dlssInt8`): off, or the model and
/// the precision the INT8 runtime runs DLSS with. F1's `dlss_int8` start row
/// and `CMAC_DLSS_INT8` by the same words.
pub(super) const INT8: [(&str, &str); 7] = [
    ("off", "Off"),
    ("auto-precision", "Auto, precision"),
    ("auto-performance", "Auto, performance"),
    ("m-int8", "Preset M, precision"),
    ("m-perf", "Preset M, performance"),
    ("l-int8", "Preset L, precision"),
    ("l-perf", "Preset L, performance"),
];

/// Sharpening of the upscaled picture where the NVIDIA engine (cmac) plays
/// (its `upscaler_sharpening`, kept in the launcher's own file as
/// `nv_sharpen`): the value, then its name. Off by default, as the game.
/// (Mudskipper's own engine has none: `MUD_SHARPEN` was removed at the
/// user's word, 2026-12-13; a line of it an earlier launcher left in the
/// menu's file is ignored.)
pub(super) const SHARPEN: [(&str, &str); 11] = [
    ("0", "Off"),
    ("0.1", "0.1"),
    ("0.2", "0.2"),
    ("0.3", "0.3"),
    ("0.4", "0.4"),
    ("0.5", "0.5"),
    ("0.6", "0.6"),
    ("0.7", "0.7"),
    ("0.8", "0.8"),
    ("0.9", "0.9"),
    ("1", "1"),
];
const FAST_SOFT: Set =
    &[("MUD_INDIRECT_BATCH_WIDE", "1"), ("MUD_CLAMP_SCAN", "1"), ("MUD_JOIN_SEND", "1")];
/// The script's `-Cbv` and `-Memory`, which the launcher does not offer.
#[cfg(test)]
const CBV: Set = &[("MUD_PORT_CBV", "1")];
const STREAM: Set = &[("MUD_TITLE_STREAM_RING", "32"), ("MUD_TITLE_TEX_JOB_CAPS", "2")];
const SOFT: Set =
    &[("MUD_SOFT_PAGES", "1"), ("MUD_SOFT_TITLE_MAPS", "2"), ("MUD_SOFT_WRITE_PAGES", "1")];
#[cfg(test)]
const MEMORY: Set = &[("MUD_POOL_BLOCK_MB", "32"), ("MUD_POOL_EVACUATE", "1")];
/// Of a diagnostics build, with and without the fast set.
const DRED: &str = "MUD_D3D12_DRED";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Choices {
    pub exe: String,
    /// An index of [`PROFILES`].
    pub fsr: usize,
    pub fsr4: bool,
    /// NVIDIA DLSS in place of FSR's upscaling (`MUD_DLSS`), on an NVIDIA
    /// RTX card only; FSR 3.1 stays where DLSS cannot (its files missing).
    pub dlss: bool,
    /// Intel XeSS upscaling in place of DLSS or FSR where cmac plays
    /// (`nv_xess_sr`, `CMAC_UPSCALER=xess`; vodka 0.8.1's XeSS upscaler,
    /// 2026-12-19), with the XeSS component from Ready Check.
    pub xess_sr: bool,
    /// The maker of the PC's card ([`Maker::of_this_pc`]; not saved): which
    /// upscalers are offered.
    pub maker: Maker,
    // (No Engine choice on an AMD card since 2026-12-11: CMAC for AMD is
    // removed, the user: "for amd, remove cmac+, all engine details
    // everything, keep mudskipper and all engine details". An AMD card plays
    // Mudskipper's engine alone; an `amd_engine` saved before is ignored.)
    /// The maker of the PC's processor (`mudskipper_gpu::maker::this_cpu`;
    /// not saved): on an AMD processor the game's threads are never put on
    /// E-cores, whatever [`Choices::slow_cores`] says.
    pub cpu: CpuMaker,
    /// Frame generation: in-between frames from the game's own motion
    /// vectors (`MUD_FRAMEGEN_VECTORS`, with its depth, motion and edge light
    /// checks as they default), paced by FSR's swap chain. FSR's own
    /// in-between frames and the Playstation Window's motion search are no
    /// longer offered (the user, 2026-12-04: ours is better).
    pub framegen: bool,
    /// With frame generation: the frames shown for each of the game's, 2 to
    /// 4 where Mudskipper's engine plays (`MUD_FRAMEGEN_TIMES`), 2 to 6 where
    /// the NVIDIA engine does (`CMAC_FRAME_GENERATION`; 5x and 6x since
    /// 2026-12-22). Read through [`Choices::framegen_times_in_effect`].
    pub framegen_times: u8,
    /// With frame generation: the frame rate shown, the game's held at that
    /// share of it (a half with 2 frames for one, a third with 3); empty:
    /// the frame cap's.
    pub target_fps: String,
    /// An index of [`OUTPUTS`]: the game's output size.
    pub output: usize,
    /// An index of [`SHARPEN`]: the upscaled picture's sharpening where cmac
    /// plays, handed to its F1 menu (Picture: Upscaler sharpening).
    pub sharpen: usize,
    /// DLSS 5 neural rendering ([`NEURAL`]): 0 off.
    pub neural: usize,
    /// DLSS 5's eight controls ([`NEURAL_ROWS`], 2026-12-22): each an index
    /// of its row's values, 0 the default.
    pub neural_more: [usize; 8],
    /// XeSS frame generation ([`XESS_FG`]): 0 off.
    pub xess_fg: usize,
    /// DLSS frame generation's presenter ([`FG_BACKEND`]): 0 CMAC's own.
    pub fg_backend: usize,
    /// The third-party MFG Unlocker with Streamline's frame generation.
    pub mfg_unlocker: bool,
    /// DLSS INT8 acceleration ([`INT8`]): 0 off.
    pub int8: usize,
    /// The paid extras the player owns ([`OWNED`], in its order): both off
    /// until the player says so on Home (2026-12-21).
    pub owned: [bool; 2],
    /// Draw distance ([`DRAW`]): 1, High, by default.
    pub draw: usize,
    /// Milliseconds, as `MUD_FRAME_INTERVAL_MS` takes them.
    pub cap: String,
    pub series_s: bool,
    pub borderless: bool,
    // (HDR is no choice since 2026-12-07, Round 5 R5-5: both engines show
    // SDR; the menu file's `MUD_HDR` lines are dropped, [`Choices::menu`].)
    pub ray_tracing: bool,
    /// An index of [`RT_LEVELS`]; on cmac's cards the launcher's ray
    /// tracing choice ([`Choices::ray_tracing`] is whether it is above Off).
    /// 2026-12-06.
    pub rt_level: usize,
    /// Where Mudskipper plays (an AMD card), the sort of ray tracing with it
    /// on: the F1 menu's kept `rt_parts` value as it is (one of
    /// [`RT_PARTS`]'s, or another F1 or a hand left there, shown as its
    /// nearest). 2026-12-13.
    pub rt_parts: String,
    pub fast: bool,
    pub stream: bool,
    pub soft: bool,
    pub gpu_opt: bool,
    /// The game's threads on the E-cores ([`SLOW_CORES`]); off by default since
    /// 2026-12-14 (two drives, the same heavy route: left where the game puts
    /// them, 50 ms frames 39 -> 12, 1% lows 17.8 -> 18.7, the game's processor
    /// time 206 -> 161 ms a frame, the same mean fps; the user: "what do you
    /// think", the recommendation taken). It changes nothing where all cores
    /// are of one kind. Saved as `title_e_cores` since then, so a saved
    /// `slow_cores=1` of before falls back to the new default once.
    pub slow_cores: bool,
    /// The game's graphics levels: an index of [`GRAPHICS`] (the console's
    /// own by default; Mudskipper(1)'s medium for every PC is not taken
    /// until its A/B, plan rule 1, 2026-12-06 evening).
    pub graphics: usize,
    pub log: bool,
    /// Shaders translated and used pipelines warmed before each start.
    pub prepare: bool,
    /// Every pipeline still to be made compiled before each start without
    /// asking: the plan's compile-before-play question (S2.2) answered
    /// "Always do this" (Settings > Game & tools since 2026-12-10: "Always
    /// compile pipelines before playing"). Off by default: Play asks when
    /// many are to be made (`super::compile`). Added 2026-12-06 evening,
    /// both engines.
    pub compile_first: bool,
    /// 2026-12-17. Full (0), Balanced (1) or Fast (2) preparation. Keep the
    /// player's compile-first decision independent from what work is prepared.
    pub prepare_mode: u8,
    /// 2026-12-17. Defer unused graphics pipelines during Play only on request.
    pub lazy_pipelines: bool,
    /// The launcher's opening tune when it opens, the fish's glow following
    /// it (2026-12-12, the user: "when you open it it opens and the tune
    /// plays along side it"; `super::music::theme`). On by default at the
    /// user's word; Settings > Game & tools > Sound turns it off.
    pub theme_tune: bool,
    /// The saves the next Play starts with (2026-12-12, the to-do list: "have
    /// an option to pick your save in settings before you play - make it a
    /// check that you click (one for fresh game) or one for (import game)";
    /// `super::saves`): a fresh game (the saves moved out first), or the saves
    /// in `import_from` copied in. One at a time, each for the next Play only:
    /// the launcher turns them off as that Play starts. Off by default.
    pub fresh_game: bool,
    pub import_save: bool,
    /// The folder "Import a save" copies from (picked as it is turned on).
    pub import_from: String,
    /// NVIDIA Reflex where cmac plays: an index of [`REFLEX`] (Off, On, On +
    /// Boost). On by default, as the launcher always set it on an RTX card;
    /// a row of its own since 2026-12-08 (the user: "anything else we can
    /// put in performace from the nvidia side").
    pub reflex: usize,
    /// AMD Anti-Lag 2 on an AMD card (2026-12-10), in Reflex's place: cmac's
    /// `CMAC_ANTILAG2` where cmac plays, Mudskipper's `MUD_ANTILAG` where it
    /// does. On by default, as Mudskipper's engine has had it (cmac's AMD
    /// releases start it off); cmac's stands aside while frame generation runs.
    pub antilag: bool,
    /// Cmac's performance panel shown from the start: an index of
    /// [`PERF_OVERLAY`] (Off, Small, Full, Large since 2026-12-22). Off by default (a new choice
    /// starts off); F3 or F9 still shows it in the game. 2026-12-08, as
    /// `reflex`.
    pub perf_overlay: usize,
    /// `NAME=value` settings with `;` between them, over all others.
    pub extra: String,
    /// What the rows held before one of LARP More Better's presets was chosen,
    /// and before its one-click Beer RR ([`super::more_better`]); empty: none
    /// kept. 2026-12-22.
    pub before_preset: String,
    pub before_beer: String,
}


/// NVIDIA Reflex's levels where cmac plays: cmac's own word (saved as it
/// is) and the shown name. 2026-12-08.
pub(super) const REFLEX: [(&str, &str); 3] = [("off", "Off"), ("on", "On"), ("boost", "On + Boost")];

/// Cmac's performance panel at the start: the saved word, cmac's own word
/// (`perf_overlay` in its menu file) and the shown name. 2026-12-08.
/// AMD Anti-Lag 2's levels where cmac plays on an AMD card: cmac's own
/// word for `antilag2` in its settings file (as upstream LarpCity's AMD releases
/// write it) and the shown name. 2026-12-10.
pub(super) const ANTILAG: [(&str, &str); 2] = [("off", "Off"), ("on", "On")];

pub(super) const PERF_OVERLAY: [(&str, &str, &str); 4] =
    [("off", "0", "Off"), ("small", "mini", "Small"), ("full", "1", "Full"), ("large", "large", "Large")];

/// The maker of the PC's graphics card, as far as the upscalers go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Maker {
    /// FSR 4 where the card has it, or FSR 3.1.
    Amd,
    /// An NVIDIA RTX card: DLSS, or FSR 3.1.
    NvidiaRtx,
    /// Any other (an older NVIDIA card, Intel's, one not known): FSR 3.1.
    Other,
}

impl Maker {
    /// Of a card's PCI vendor id and name.
    pub(super) fn of(vendor: u32, name: &str) -> Maker {
        match vendor {
            0x1002 => Maker::Amd,
            0x10de if name.to_ascii_uppercase().contains("RTX") => Maker::NvidiaRtx,
            _ => Maker::Other,
        }
    }

    /// Of the card the game runs on: the first in the system's
    /// high-performance order, as a run picks it (`mudskipper_gpu::maker::
    /// run_card`). Before 2026-12-06 it was the card of the most memory, and
    /// AMD where none was found: a PC with an RTX 4070 was put on the AMD
    /// side (a Ryzen's own Radeon graphics can report more memory than the
    /// card). [`Maker::Other`] where none is found: only an AMD card plays
    /// Mudskipper ([`Maker::plays_mudskipper`]).
    pub(super) fn of_this_pc() -> Maker {
        static MAKER: std::sync::OnceLock<Maker> = std::sync::OnceLock::new();
        *MAKER.get_or_init(|| {
            mudskipper_hle::maker::pc().card.as_ref().map_or(Maker::Other, |(vendor, name, _)| Maker::of(*vendor, name))
        })
    }

    /// Whether a card of this maker plays Mudskipper's own engine: an AMD
    /// card's alone. Every other card, NVIDIA's (RTX or not), Intel's, one
    /// not known or none found, plays cmac's (the user, 2026-12-06: "the
    /// only reason we put people on AMD is an AMD GPU").
    pub(super) fn plays_mudskipper(self) -> bool {
        self == Maker::Amd
    }
}

/// The upscalers: saved name and label (shown with the render size for the
/// chosen output: [`fsr_label`]). (Saved by name; the last added last.)
/// (FSR Ultra Quality, 3/4 a side, 1620p at 4K, crashed the game on the
/// AMD engine: taken out on 2026-12-07, the user's word. Back the same
/// evening where cmac plays, the last of the list ([`profiles_for`]), at the
/// user's word: "it doesnt crash nvidia, keep it there". On an AMD card a
/// saved one reads as the game's own.)
/// (Native AA and Ultra Performance since 2026-12-08, where cmac plays
/// alone: its own `upscaler_mode` has them, and the user asked for the
/// upscaler's list to read from native down, "1 is naitive, 2 is
/// performace 3 is balanced etc etc"; [`NV_LADDER`].)
pub(super) const PROFILES: [(&str, &str); 7] = [
    ("off", "Game's own upscaler"),
    ("quality", "FSR Quality"),
    ("balanced", "FSR Balanced"),
    ("performance", "FSR Performance"),
    ("ultra_quality", "FSR Ultra Quality"),
    ("native", "FSR Native AA"),
    ("ultra_performance", "FSR Ultra Performance"),
];

/// Each profile's share of the output a side (FSR's render size), in
/// [`PROFILES`] order (0: the game's own; Ultra Quality cmac's 0.77;
/// Native AA the whole output, Ultra Performance a third, as cmac's).
pub(super) const PROFILE_SCALES: [f64; 7] = [0.0, 2.0 / 3.0, 1.0 / 1.7, 0.5, 0.77, 1.0, 1.0 / 3.0];

/// The profiles where cmac plays, in the order its row goes through them:
/// from native down to the most performance, then the game's own
/// (2026-12-08, the user's "1 is naitive, 2 is performace 3 is balanced etc
/// etc"). Indexes of [`PROFILES`]; an AMD card keeps their saved order.
pub(super) const NV_LADDER: [usize; 7] = [5, 4, 1, 2, 3, 6, 0];

/// How many of [`PROFILES`] the choices `c` are offered: all where cmac
/// plays (an AMD card that chose cmac too, 2026-12-10); where Mudskipper's
/// engine plays on an AMD card the first four, the game's own to
/// Performance: not Ultra Quality, which crashed the game there (2026-12-07,
/// the user's word), nor cmac's Native AA and Ultra Performance
/// (2026-12-08).
pub(super) fn profiles_for(c: &Choices) -> usize {
    if c.plays_mudskipper() { 4 } else { PROFILES.len() }
}


/// The label of profile `at` with the size it renders at for output `output`
/// (an index of [`OUTPUTS`]; the game's own is 4K): "FSR Quality (1440p to
/// 4K)"; "DLSS Quality ..." where DLSS upscales (`dlss`, [`Choices::uses_dlss`]:
/// the user, 2026-12-07, "why is it called fsr if im on nvidia engine").
pub(super) fn fsr_label(at: usize, output: usize, dlss: bool) -> String {
    let (key, name) = PROFILES[at.min(PROFILES.len() - 1)];
    if key == "off" {
        return shown(name).to_owned();
    }
    let height = OUTPUTS
        .get(output)
        .and_then(|(size, _)| size.split_once('x'))
        .and_then(|(_, h)| h.parse::<u32>().ok())
        .unwrap_or(2160);
    let out = if height == 2160 { "4K".to_owned() } else { format!("{height}p") };
    let render = (f64::from(height) * PROFILE_SCALES[at.min(PROFILE_SCALES.len() - 1)]) as u32;
    let name = if dlss { shown(name).replacen("FSR", "DLSS", 1) } else { shown(name).to_owned() };
    // Native AA renders at the output itself: its size once (2026-12-08).
    if key == "native" {
        return format!("{name} ({out})");
    }
    mudskipper_core::i18n::format("launcher.profile.sizes", &[&name, &render, &out])
}

/// A choice's name in the display language (`mudskipper_core::i18n`): the
/// tables here hold the English names, which `launcher.txt` and the NVIDIA
/// engine's settings never see; numbers and sizes stay as they are.
pub(super) fn shown(name: &'static str) -> &'static str {
    use mudskipper_core::i18n::text as t;
    match name {
        "Game's own upscaler" => t("launcher.profile.off"),
        "FSR Quality" => t("launcher.profile.quality"),
        "FSR Balanced" => t("launcher.profile.balanced"),
        "FSR Performance" => t("launcher.profile.performance"),
        "FSR Ultra Quality" => t("launcher.profile.ultra_quality"),
        // Cmac's two more profiles, Reflex's and the performance panel's
        // levels, and "On" (shown in English before), 2026-12-08.
        "FSR Native AA" => t("launcher.profile.native"),
        "FSR Ultra Performance" => t("launcher.profile.ultra_performance"),
        "On" => t("launcher.value.on"),
        "On + Boost" => t("launcher.value.on_boost"),
        "Small" => t("launcher.value.small"),
        "Full" => t("launcher.value.full"),
        "Large" => t("launcher.value.large"),
        "Low" => t("launcher.graphics.low"),
        "Medium" => t("launcher.graphics.medium"),
        "Console (Series X)" => t("launcher.graphics.console"),
        // The sorts of ray tracing (2026-12-13, [`RT_PARTS`]).
        "Ray-traced reflections" => t("launcher.rt_parts.reflect"),
        "Ray-traced shadows and reflections" => t("launcher.rt_parts.default"),
        "Full ray tracing" => t("launcher.rt_parts.all"),
        "High" => t("launcher.graphics.high"),
        "Off" => t("launcher.value.off"),
        "Game default" => t("launcher.output.default"),
        "Uncapped" => t("launcher.cap.uncapped"),
        other => other,
    }
}

// (The card-memory tiers, T6 to T20, that FIT MY CARD set, 2026-12-07,
// plan S3.1 / UI-11: taken out 2026-12-08 at the user's word, "remove the
// card safety feature and the tier system, looks like it might starve game
// and ruin textures". Every card is given the same choices.)

/// Output sizes (`MUD_OUTPUT`; the first: the game's own, 4K on a
/// Series X).
/// (Saved by size; a saved size not listed here is the game default. Only
/// the game's own modes: 3200x1800 left its picture black.)
/// Ray tracing levels (saved name, shown name), 2026-12-06 (the user: "rt
/// profiles so like low medium high"). Cmac sets the game's own ray tracing
/// settings by them (`cmac::rt_settings`); Mudskipper (an AMD card) has
/// ray tracing on or off, any level above Off being on, as before.
pub(super) const RT_LEVELS: [(&str, &str); 4] = [("off", "Off"), ("low", "Low"), ("medium", "Medium"), ("high", "High")];

/// What sort of ray tracing Mudskipper's engine (an AMD card) does with
/// Ray tracing on (2026-12-13, the user: "when the Ray tracing toggle is on,
/// show 3 more options ... Ray-traced reflections; Ray-traced shadows and
/// reflections; Full ray tracing"): the value kept, then the shown name.
/// The value is the F1 menu's `rt_parts` (its Ray-traced effects row,
/// `MUD_RT_PARTS` at the next start), kept in the menu's file, so the
/// launcher and F1 hold one choice. F1 has a fourth, shadows alone, which
/// the launcher shows as its nearest ([`Choices::rt_parts_shown`]) and keeps
/// as it is until another is picked here. Where cmac plays there is no such
/// choice: its game settings set only the shadows' levels (Ray tracing's
/// Low, Medium, High), none turns the reflections or the traced light on
/// or off by themselves, and cmac traces every family.
pub(super) const RT_PARTS: [(&str, &str); 3] =
    [("reflect", "Ray-traced reflections"), ("reflect,shadow", "Ray-traced shadows and reflections"), ("all", "Full ray tracing")];
/// The one of [`RT_PARTS`] with nothing kept: the engine's own default
/// (`MUD_RT_PARTS` unset), reflections and shadows.
pub(super) const RT_PARTS_DEFAULT: usize = 1;

/// The one of [`RT_PARTS`] nearest to the `MUD_RT_PARTS` value `kept`
/// (2026-12-13; read as `mudskipper_gpu::rt::parts` reads it: words parted
/// by commas, spaces, semicolons or `+`). The traced light (`light`, or
/// `all`) is Full ray tracing; else shadows are Shadows and reflections
/// (F1's shadows alone among them); else Reflections (with `none`).
/// Empty: the engine's default.
pub(super) fn rt_parts_nearest(kept: &str) -> usize {
    let words: Vec<String> = kept.split([',', ' ', ';', '+']).map(|w| w.trim().to_ascii_lowercase()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return RT_PARTS_DEFAULT;
    }
    let has = |names: &[&str]| words.iter().any(|w| names.contains(&w.as_str()));
    if has(&["all", "1", "on", "light", "gi"]) {
        2
    } else if has(&["shadow", "shadows"]) {
        1
    } else {
        0
    }
}

/// (The sizes past the fourth play on cmac only, `outputs.rs`; their places are
/// kept in profiles: new ones go at the end. 2026-12-22.)
pub(super) const OUTPUTS: [(&str, &str); 26] = [
    ("", "Game default"),
    ("1920x1080", "1920 \u{d7} 1080"),
    ("2560x1440", "2560 \u{d7} 1440"),
    ("3840x2160", "3840 \u{d7} 2160"),
    ("5120x2160", "5120 \u{d7} 2160"),
    ("5120x1440", "5120 \u{d7} 1440"),
    ("3840x2400", "3840 \u{d7} 2400"),
    ("3840x1600", "3840 \u{d7} 1600"),
    ("3840x1200", "3840 \u{d7} 1200"),
    ("3840x1080", "3840 \u{d7} 1080"),
    ("3440x1440", "3440 \u{d7} 1440"),
    ("2880x1920", "2880 \u{d7} 1920"),
    ("2880x1800", "2880 \u{d7} 1800"),
    ("2560x1600", "2560 \u{d7} 1600"),
    ("2560x1080", "2560 \u{d7} 1080"),
    ("2160x1440", "2160 \u{d7} 1440"),
    ("1920x1200", "1920 \u{d7} 1200"),
    ("1680x1050", "1680 \u{d7} 1050"),
    ("1664x936", "1664 \u{d7} 936"),
    ("1600x1200", "1600 \u{d7} 1200"),
    ("1600x900", "1600 \u{d7} 900"),
    ("1440x1080", "1440 \u{d7} 1080"),
    ("1440x900", "1440 \u{d7} 900"),
    ("1280x960", "1280 \u{d7} 960"),
    ("1280x800", "1280 \u{d7} 800"),
    ("1280x720", "1280 \u{d7} 720"),
];

/// The game's frame time in milliseconds for `target` frames a second shown
/// with one in-between frame each (`None`: not a frame rate).
pub(super) fn share_rate_ms(target: &str, times: u32) -> Option<String> {
    let fps: f64 = target.trim().trim_end_matches("fps").trim().parse().ok()?;
    (fps.is_finite() && (10.0..=480.0).contains(&fps)).then(|| format!("{:.3}", 1000.0 * f64::from(times) / fps))
}

/// The frame caps offered. 90, 120 and 144 since 2026-12-08: cmac's own
/// menu had them, and with frame generation the cap counts the frames shown
/// (60 with 2x renders 30), so a higher cap is what keeps the game's own
/// rate up then. Uncapped stays last (the default where cmac plays).
pub(super) const CAPS: [(&str, &str); 7] = [
    ("33.333", "30 fps"),
    ("25.000", "40 fps"),
    ("16.667", "60 fps"),
    ("11.111", "90 fps"),
    ("8.333", "120 fps"),
    ("6.944", "144 fps"),
    (UNCAPPED, "Uncapped"),
];
/// No frame cap: cmac's default (every card but AMD's), 2026-12-06.
pub(super) const UNCAPPED: &str = "0.000";

/// The game's paid extras a player can say they own: the choice's key in the
/// launcher's file and the store's id (vodka's `owned` list in
/// `process/environment.rs`, skuza-oss/vodka, GPL-3.0-or-later; 2026-12-21).
/// The Ultimate Edition, then the Vice City Pack.
pub(super) const OWNED: [(&str, &str); 2] = [("owned_ultimate", "9PN4LLBR8RCH"), ("owned_vice_city", "9PLVSSH8849X")];

/// The CMAC profile's typed settings: the launcher's default Extra settings and the CMAC
/// preset's (`window::profiles`). From 2026-12-20 the owner's of that evening, with ten of
/// the game's levels below the console's for the frame rate; since 2026-12-23 the picture of
/// LARP More Better's presets (the owner: "best like settings or whatever with best fps no
/// frame gen so that i can get the larp more better like quality"):
/// - Ray Reconstruction with Crisp ray tracing, and by them raw reflections (on by
///   themselves, `CMAC_RR_RAW`): traced at full size and held at Ultra by the engine;
/// - long shadows, as both of its presets with Ray Reconstruction have them;
/// - each level that was cut back at the console's own, written out, so that what an older
///   profile left in F1's file goes;
/// - the console's detail distances (Draw distance: Console, no scale), as its presets, which
///   pays for part of the above; the far trees' stand-ins and the textures' sharpening at the
///   levels of the longer distances, which add nothing to draw.
///
/// Ray-traced moving shadows stay off: they shimmered (the AMD engine's
/// MUD_RT_UNTRACED_SHADOWS took the same flicker out). Crowds and traffic stay at 85%.
/// Where a card has no Ray Reconstruction, its two lines do nothing.
pub(super) const CMAC_EXTRA: &str = "CMAC_WEATHER_FIX=1; ini.sync_interval=1; ini.ray_reconstruction=on; CMAC_RT_QUALITY=crisp; ini.mirror_quality=high; ini.water_simulation_quality=high; ini.water_surface_wave_sim_quality=high; ini.particle_lighting_quality=high; ini.deepsurface_quality=high; ini.hair_simulation_quality=high; ini.lens_flares_screen_res_div_exponent=2; ini.shadow_particle_shadows=on; ini.shadow_grass_shadows=medium; ini.shadow_alpha_tinted_shadows=on; ini.shadow_long_shadows=on; ini.rt_dynamic_shadows=off; ini.imposter_quality=ultra; ini.texture_streaming_quality=high; ini.texture_upgrades_a_frame=20; CMAC_CROWD_DENSITY=0.85; CMAC_TRAFFIC_DENSITY=0.85; CMAC_DLSS_PRESET=auto";

/// The game's levels below the console's that the CMAC profile had until 2026-12-23: those
/// of the presets Max FPS and Performance (`window::profiles`).
pub(super) const LIGHTER: [(&str, &str); 11] = [
    ("ini.shadow_particle_shadows", "off"),
    ("ini.shadow_grass_shadows", "low"),
    ("ini.lens_flares_screen_res_div_exponent", "3"),
    ("ini.rt_dynamic_shadows", "off"),
    ("ini.hair_simulation_quality", "medium"),
    ("ini.water_simulation_quality", "medium"),
    ("ini.water_surface_wave_sim_quality", "medium"),
    ("ini.particle_lighting_quality", "medium"),
    ("ini.deepsurface_quality", "medium"),
    ("ini.mirror_quality", "medium"),
    ("ini.shadow_alpha_tinted_shadows", "off"),
];
/// The draw distance's scale beside them in the CMAC profile of then, and in no other.
const OLD_SCALE: (&str, &str) = ("CMAC_DRAW_SCALE", "0.9");
/// The line of the launcher's file that says its CMAC profile is the one of this day: a file
/// without it is brought there once ([`look_once`]).
const LOOK_OF: (&str, &str) = ("look", "2026-12-23");

/// A file saved with the CMAC profile as it was before [`LOOK_OF`], every one of its
/// [`LIGHTER`] levels and its scale still there: the profile as it is now. What else is typed
/// stays, a DLSS preset or a density of the player's own too; a level the player had raised
/// means the profile was theirs by then, and nothing is changed.
fn look_once(c: &mut Choices) {
    let typed = |extra: &str, key: &str| {
        extra.split([';', '\n']).filter_map(|p| p.split_once('=')).rfind(|(k, _)| k.trim().eq_ignore_ascii_case(key)).map(|(_, v)| v.trim().to_owned())
    };
    if !LIGHTER.iter().chain([&OLD_SCALE]).all(|(k, v)| typed(&c.extra, k).as_deref() == Some(*v)) {
        return;
    }
    let mut extra = super::recommend::with_typed(&c.extra, OLD_SCALE.0, None);
    let rays = super::recommend::ray_reconstruction_suits();
    for (key, value) in CMAC_EXTRA.split("; ").filter_map(|p| p.split_once('=')) {
        let old = LIGHTER.iter().any(|(k, _)| *k == key);
        if (old || typed(&extra, key).is_none()) && (rays || !super::more_better::is_ray_reconstructions(key)) {
            extra = super::recommend::with_typed(&extra, key, Some(value));
        }
    }
    c.extra = extra;
    // (High, given by Ready Check's recommendation beside a scale of 0.9.)
    if c.draw == 1 {
        c.draw = 0;
    }
}

/// The levels that joined the CMAC profile on 2026-12-21 and left it on 2026-12-23 (the
/// owner: "if they won't have any major impact on graphic fidelity, but they will have an
/// impact on FPS, do that for me and make that like an auto thing"): each one step down
/// from the game's own.
const CUTS: [(&str, &str); 6] = [
    ("ini.water_simulation_quality", "medium"),
    ("ini.water_surface_wave_sim_quality", "medium"),
    ("ini.particle_lighting_quality", "medium"),
    ("ini.deepsurface_quality", "medium"),
    ("ini.mirror_quality", "medium"),
    ("ini.shadow_alpha_tinted_shadows", "off"),
];
/// The line of the launcher's file that says [`CUTS`] were given to it: once
/// only, so that one set back by the player stays so.
const CUTS_OF: (&str, &str) = ("cuts", "2026-12-21");

/// A file saved before [`CUTS`]: each added where nothing is chosen for it.
fn cuts_once(extra: &str) -> String {
    let has = |key: &str| extra.split([';', '\n']).filter_map(|p| p.split_once('=')).any(|(k, _)| k.trim().eq_ignore_ascii_case(key));
    let mut out = extra.trim().trim_end_matches(';').to_owned();
    for (key, value) in CUTS.into_iter().filter(|(key, _)| !has(key)) {
        if !out.is_empty() {
            out.push_str("; ");
        }
        out.push_str(&format!("{key}={value}"));
    }
    out
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            exe: String::new(),
            // FSR Balanced with frame generation from the game's motion
            // vectors and the console's own graphics levels: the user's
            // choice as the defaults, 2026-12-04. Uncapped and the game's
            // graphics at medium, as Mudskipper(1) made them for every PC:
            // the 30 fps cap and the console's levels from the 2026-12-06
            // evening merge (plan rule 1) are undone by the user's word,
            // 2026-12-07: keep the previous build's switch settings on both
            // engines. (HDR, on there too, is no choice since Round 5's R5-5,
            // 2026-12-07.)
            fsr: 1,
            fsr4: true,
            dlss: false,
            maker: Maker::Amd,
            cpu: CpuMaker::Other,
            // Off by default since 2026-12-18 (the launcher revamp's
            // defaults: the player turns it on).
            framegen: false,
            framegen_times: 2,
            target_fps: String::new(),
            output: 0,
            sharpen: 0,
            neural: 0,
            neural_more: [0; 8],
            xess_fg: 0,
            xess_sr: false,
            fg_backend: 0,
            mfg_unlocker: false,
            owned: [false; 2],
            int8: 0,
            // 2026-12-20 (the owner: "reflex off, all settings for graphics just console"):
            draw: 0,
            // (By name since [`CAPS`] grew past four, 2026-12-08: it was
            // `CAPS[3]`, which is now 90 fps.)
            cap: UNCAPPED.into(),
            // Reflex on, as the launcher always set it on an RTX card; the
            // performance panel off at the start (2026-12-08).
            reflex: 1,
            // AMD Anti-Lag 2 on, as Mudskipper's engine has had it since
            // 2026-12-06 (LarpCity's AMD releases start it off; the row drives
            // both engines, 2026-12-10).
            antilag: true,
            perf_overlay: 0,
            series_s: false,
            // Borderless full screen and ray tracing at Medium by default
            // since 2026-12-18 (the launcher revamp's defaults). Medium is
            // a level of cmac's; Mudskipper's engine (an AMD card) has ray
            // tracing on or off, so it is On there ([RT_PARTS_DEFAULT]).
            borderless: true,
            ray_tracing: true,
            rt_level: 2,
            // Reflections and shadows, the engine's default (2026-12-13).
            rt_parts: RT_PARTS[RT_PARTS_DEFAULT].0.into(),
            fast: true,
            stream: true,
            soft: true,
            gpu_opt: false,
            slow_cores: false,
            // The game's own levels, the Series X ones (the user,
            // 2026-12-12: "make series x setting default"); medium until then.
            graphics: CONSOLE_GRAPHICS,
            log: true,
            prepare: false,
            compile_first: false,
            // 2026-12-17. Existing profiles keep full preparation and eager replay.
            prepare_mode: 0,
            lazy_pipelines: false,
            theme_tune: true,
            // The saves choice, off (2026-12-12).
            fresh_game: false,
            import_save: false,
            import_from: String::new(),
            extra: CMAC_EXTRA.into(),
            before_preset: String::new(),
            before_beer: String::new(),
        }
    }
}

impl Choices {
    pub(super) fn for_this_pc() -> Choices {
        static LIKE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let like = *LIKE.get_or_init(mudskipper_hle::pc_like_the_tuned_one);
        let c = Choices { cpu: mudskipper_hle::maker::this_cpu().0, ..Choices::for_pc(like, Maker::of_this_pc()) };
        // The output the screen has (2026-12-18, the launcher revamp's
        // defaults): where cmac plays the game's own already follows the
        // screen ([output_on]); Mudskipper's engine is given the game's
        // mode at or under the screen's height.
        let output = if c.plays_mudskipper() { output_on(false, 0, screen_height()) } else { c.output };
        Choices { output, ..c }
    }

    /// Whether the game's threads go on the E-cores in a run: chosen, and
    /// not an AMD processor.
    pub(super) fn e_cores_in_effect(&self) -> bool {
        self.slow_cores && self.cpu.may_use_e_cores()
    }

    /// The defaults for a PC like the one Mudskipper is tuned on (`like`: a
    /// card of 20 GB or more, 48 GB of RAM or more:
    /// `mudskipper_gpu::pc_like_the_tuned_one`), that PC's own choices
    /// ([`Choices::tuned`], measured on an RX 7900 XTX alone; an NVIDIA card
    /// of 20 GB or more gets them too, as the user asked on 2026-12-05); else
    /// [`Choices::default`]. The upscaler follows the card's maker
    /// ([`Choices::for_maker`]).
    ///
    /// (A card of 10 GB or less had choices of its own until 2026-12-08: the
    /// game as on a Series S, its graphics low, its own upscaler, and on
    /// NVIDIA DLSS Quality with frame generation. Taken out with the tier
    /// system at the user's word: "remove the card safety feature and the
    /// tier system, looks like it might starve game and ruin textures".)
    pub(super) fn for_pc(like: bool, maker: Maker) -> Choices {
        // Any maker's card, as in Mudskipper(1) (the user's word, 2026-12-07: keep the previous build's switch settings on both engines).
        let c = if like { Choices::tuned() } else { Choices::default() };
        c.for_maker(maker)
    }

    /// These choices on a card of `maker`: DLSS on an NVIDIA RTX card, FSR
    /// 3.1 on any but AMD's (FSR 4 runs on AMD's alone); no frame cap where
    /// cmac plays (2026-12-06: the user's "no frame cap on NVIDIA").
    pub(super) fn for_maker(self, maker: Maker) -> Choices {
        let c = Choices { maker, dlss: maker == Maker::NvidiaRtx, fsr4: self.fsr4 && maker == Maker::Amd, ..self };
        let cap = if c.plays_mudskipper() { c.cap.clone() } else { UNCAPPED.into() };
        // Ultra Quality only where cmac plays ([`profiles_for`], 2026-12-07).
        let fsr = if c.fsr >= profiles_for(&c) { 0 } else { c.fsr };
        // The game's own graphics levels where cmac plays (2026-12-10, the
        // user: "keep that game default like series x or s"; LarpCity sets
        // no preset, and the day's audit found Medium's smaller sun shadows
        // among what made ours look worse). Mudskipper's default is the same
        // since 2026-12-12; a level chosen there stands.
        // (Never one of LARP More Better's there, which are cmac's: 2026-12-22.)
        let graphics = if c.plays_mudskipper() && c.graphics < GRAPHICS.len() - MORE_BETTER.len() { c.graphics } else { CONSOLE_GRAPHICS };
        Choices { cap, fsr, graphics, ..c }
    }

    /// Whether a run with these choices plays Mudskipper's own engine as
    /// the launcher's rows go: on an AMD card, always since 2026-12-11 (CMAC
    /// for AMD removed with Home's Engine choice, the user: "for amd, remove
    /// cmac+ ... keep mudskipper"). Every other card plays cmac's
    /// (`cmac::chosen` also reads `MUD_ENGINE` and `MUD_NV_ENGINE`).
    pub(super) fn plays_mudskipper(&self) -> bool {
        // (Merging Mud's branch, 2026-12-12: his base still had Larp+ for
        // AMD and its Engine choice; both stay removed here, 5428f6e.)
        self.maker.plays_mudskipper()
    }

    /// The choices on the PC Mudskipper is tuned on (RX 7900 XTX 24 GB,
    /// 64 GB of RAM), as saved there on 2026-12-05: FSR 3.1 Performance
    /// with frame generation (the user's word, 2026-12-05), uncapped, borderless, the extra GPU
    /// optimizations; the game's graphics its own, the Series X levels
    /// (medium until 2026-12-12).
    pub(super) fn tuned() -> Choices {
        Choices {
            // (FSR Balanced and no frame generation since 2026-12-18: the
            // launcher revamp's defaults, on this PC too.)
            fsr: 2,
            fsr4: false,
            framegen: false,
            cap: UNCAPPED.into(),
            borderless: true,
            gpu_opt: true,
            graphics: CONSOLE_GRAPHICS,
            ..Choices::default()
        }
    }
}

/// Whether this PC's card has 10 GB or less (`mudskipper_gpu::pc_card_is_small`);
/// never in the tests, which read against the plain defaults.
fn small_card() -> bool {
    static SMALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !cfg!(test) && *SMALL.get_or_init(mudskipper_hle::pc_card_is_small)
}

// (`SMALL_CARD`, what a card of 10 GB or less ran Mudskipper with besides
// its choices, a 2 GB texture level pool, no windows' copies in card memory
// the CPU writes, at most 512 MB of them on the card, four pipeline workers;
// and the RAM tier, `MUD_RAM_TIER=1` on 16 GB of memory or less, a 4 GB
// pool and four DirectStorage workers: taken out 2026-12-08 with the card
// safety feature and the tier system, at the user's word. Typed in Extra,
// those settings still go.)

/// Whether the game is sent straight to loading (`-skipToIIS`), its start
/// screen and intro video left out: `MUD_SKIP_INTRO=1` in Extra settings or
/// the environment, on both engines. Off (2026-12-07, the user's word: "keep
/// it as intended so when you click x on ps5 controller it loads the video
/// instead of cutting straight to loading"): the game starts at its start
/// screen, X (PlayStation), A (Xbox) or Enter plays the intro video, then it
/// loads. Read from Extra itself.
pub(super) fn skip_intro(c: &Choices) -> bool {
    extra(&c.extra).get("MUD_SKIP_INTRO").cloned().or_else(|| std::env::var("MUD_SKIP_INTRO").ok()).is_some_and(|v| v.trim() == "1")
}

/// The same for Mudskipper's own engine, where skipping is the default since
/// 2026-12-10 (the user's word: "make this default MUD_SKIP_INTRO=1"):
/// straight to loading unless `MUD_SKIP_INTRO=0` (or `off`) is in Extra
/// settings or the environment. cmac keeps [`skip_intro`] as it was.
pub(super) fn skip_intro_mudskipper(c: &Choices) -> bool {
    extra(&c.extra)
        .get("MUD_SKIP_INTRO")
        .cloned()
        .or_else(|| std::env::var("MUD_SKIP_INTRO").ok())
        .is_none_or(|v| !matches!(v.trim(), "0" | "off"))
}

/// Whether this PC's card has 20 GB or more, whatever its RAM
/// (`mudskipper_gpu::pc_card_is_full`; until 2026-12-06 it also took 48 GB
/// of RAM, which has nothing to do with the card's room); never in the
/// tests, which read against the plain defaults.
fn full_card() -> bool {
    static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !cfg!(test) && *FULL.get_or_init(mudskipper_hle::pc_card_is_full)
}

/// What a card of 20 GB or more runs with besides its choices
/// ([`full_card`]): the title's memory outside buffers (the windows)
/// placed on the card up to 85 % of its budget, not 80 (the user's word,
/// 2026-12-05). At 80 runs at 1080p and 1440p render left 1.1 to 2.2 GB of
/// windows in the PC's memory, read across the bus by every draw, with no
/// texture turned away for want of room (recordings 17:09, 17:12). Smaller
/// cards keep 80. Settings named in Extra win.
const LIKE_THE_TUNED_PC: Set = &[("MUD_WINDOWS_ROOM_PERCENT", "85")];

/// The game's levels `quality` with its textures at the console's own 2 where
/// the medium preset has 1, on any card but a small one (until 2026-12-06 a
/// PC like the tuned one alone, when the others started at the console's own
/// levels, textures 2 included): the game's texture
/// level sets its streaming mip bias, and at 1 its surfaces read as blurred on
/// a card with gigabytes to spare (the user, 2026-12-05). A level more takes
/// more of the card's memory, little of its time. Low and High stand as they
/// are; Textures in F1, or `MUD_TITLE_QUALITY` in Extra, still sets any level.
fn console_textures(quality: &str) -> String {
    quality
        .split(',')
        .map(|knob| match knob.split_once('=') {
            Some(("textureQuality", "1")) => "textureQuality=2".to_owned(),
            _ => knob.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `key=value` lines.
pub(super) fn lines(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// The menu file's lines HDR left (Round 5 R5-5, 2026-12-07): dropped when
/// the launcher writes the file ([`Choices::menu`]).
pub(super) const HDR_KEYS: [&str; 2] = ["MUD_HDR", "MUD_HDR_PAPER_WHITE"];

/// `text` without `key`'s lines, its other lines as they are (R5-5,
/// 2026-12-07).
pub(super) fn without_line(text: &str, key: &str) -> String {
    let out: Vec<&str> = text.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).collect();
    if out.is_empty() { String::new() } else { out.join("\n") + "\n" }
}

/// `text` with `key` set to `value`, its other lines as they are.
pub(super) fn with_line(text: &str, key: &str, value: &str) -> String {
    let mut out: Vec<&str> =
        text.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).collect();
    let line = format!("{key}={value}");
    out.push(&line);
    out.join("\n") + "\n"
}

impl Choices {
    /// From the launcher's own file and the in-game menu's (`overlay.txt`),
    /// which holds what both can change.
    pub(super) fn read(own: &str, menu: &str) -> Choices {
        let (own, menu) = (lines(own), lines(menu));
        // (The tests read against the plain defaults, whatever PC runs them.)
        let mut c = if cfg!(test) { Choices::default() } else { Choices::for_this_pc() };
        // (Neither 1 nor 0, 2026-12-22: a damaged or hand-made line, so the
        // default stands; it was read as off. vodka v0.9.0's 67ab19f.)
        let on = |key: &str, unset: bool| match own.get(key).map(String::as_str) {
            Some("1") => true,
            Some("0") => false,
            _ => unset,
        };
        c.exe = own.get("exe").cloned().unwrap_or_default();
        c.extra = own.get("extra").cloned().unwrap_or_else(|| c.extra.clone());
        // (`amd_engine`, Home's Engine choice on an AMD card, is no longer
        // read: CMAC for AMD removed 2026-12-11.)
        // (5 and 6: the NVIDIA engine's 5x and 6x, 2026-12-22. Mudskipper's
        // engine takes at most 4: `framegen_times_in_effect`.)
        c.framegen_times = match own.get("framegen_times").map(String::as_str) {
            Some("3") => 3,
            Some("4") => 4,
            Some("5") => 5,
            Some("6") => 6,
            _ => 2,
        };
        c.target_fps = own.get("target_fps").cloned().unwrap_or_default();
        // (Unsaved: the default's, the screen's own size, 2026-12-18.)
        c.output = own.get("output").and_then(|o| OUTPUTS.iter().position(|(k, _)| k == o)).unwrap_or(c.output);
        c.series_s = on("series_s", c.series_s);
        c.borderless = on("borderless", c.borderless);
        c.ray_tracing = on("ray_tracing", c.ray_tracing);
        c.fast = on("fast", c.fast);
        c.stream = on("stream", c.stream);
        c.soft = on("soft", c.soft);
        c.gpu_opt = on("gpu_opt", c.gpu_opt);
        // (`slow_cores` before 2026-12-14, read no more: see [`Choices::slow_cores`].)
        c.slow_cores = on("title_e_cores", c.slow_cores);
        // (Saved by name; before the presets, medium on or off.)
        c.graphics = match own.get("graphics").and_then(|g| GRAPHICS.iter().position(|(k, ..)| k == g)) {
            Some(at) => at,
            None if own.get("medium_graphics").is_some_and(|v| v == "0") => CONSOLE_GRAPHICS,
            None if own.get("medium_graphics").is_some_and(|v| v == "1") => 1,
            None => c.graphics,
        };
        // (LARP More Better's are cmac's alone: a file from another card, 2026-12-22.)
        if c.plays_mudskipper() && c.graphics >= GRAPHICS.len() - MORE_BETTER.len() {
            c.graphics = CONSOLE_GRAPHICS;
        }
        c.before_preset = own.get("before_preset").cloned().unwrap_or_default();
        c.before_beer = own.get("before_beer").cloned().unwrap_or_default();
        c.log = on("log", c.log);
        c.prepare = on("prepare", c.prepare);
        // The compile-before-play question's "Always do this" (2026-12-06).
        c.compile_first = on("compile_first", c.compile_first);
        // 2026-12-17. Unknown modes fall back to the original full pass.
        c.prepare_mode = match own.get("prepare_mode").map(String::as_str) {
            Some("balanced") => 1,
            Some("fast") => 2,
            _ => 0,
        };
        c.lazy_pipelines = on("lazy_pipelines", false);
        // The opening tune (2026-12-12).
        c.theme_tune = on("theme_tune", c.theme_tune);
        // The saves choice for the next Play (2026-12-12): import only with
        // its folder.
        c.fresh_game = on("fresh_game", c.fresh_game);
        c.import_from = own.get("import_from").cloned().unwrap_or_default();
        c.import_save = on("import_save", c.import_save) && !c.import_from.trim().is_empty() && !c.fresh_game;
        c.dlss = on("dlss", c.dlss);
        // Reflex and the performance panel at the start where cmac plays
        // (2026-12-08); unsaved, their defaults.
        c.reflex = own.get("nv_reflex").and_then(|v| REFLEX.iter().position(|(k, _)| k == v)).unwrap_or(c.reflex);
        // Cmac's sharpening (2026-12-13: in the menu's file before, as the
        // AMD engine's, which has none since).
        c.draw = own.get("nv_draw").and_then(|v| DRAW.iter().position(|(k, _)| k == v)).unwrap_or(c.draw);
        c.neural = own.get("nv_neural").and_then(|v| NEURAL.iter().position(|(k, _)| k == v)).unwrap_or(c.neural);
        // DLSS 5's eight controls (2026-12-22); unsaved, their defaults.
        for (n, row) in NEURAL_ROWS.iter().enumerate() {
            c.neural_more[n] = own.get(row.own).and_then(|v| row.values.iter().position(|k| k == v)).unwrap_or(c.neural_more[n]);
        }
        // The optional components' rows (2026-12-19, the components audit).
        c.xess_fg = own.get("nv_xess_fg").and_then(|v| XESS_FG.iter().position(|(k, _)| k == v)).unwrap_or(c.xess_fg);
        c.fg_backend = own.get("nv_fg_backend").and_then(|v| FG_BACKEND.iter().position(|(k, _)| k == v)).unwrap_or(c.fg_backend);
        c.mfg_unlocker = on("nv_mfg_unlocker", c.mfg_unlocker);
        for (n, (key, _)) in OWNED.iter().enumerate() {
            c.owned[n] = on(key, c.owned[n]);
        }
        c.xess_sr = on("nv_xess_sr", c.xess_sr);
        c.int8 = own.get("nv_dlss_int8").and_then(|v| INT8.iter().position(|(k, _)| k == v)).unwrap_or(c.int8);
        c.sharpen = own.get("nv_sharpen").and_then(|v| SHARPEN.iter().position(|(k, _)| k == v)).unwrap_or(c.sharpen);
        c.antilag = own.get("amd_antilag").map_or(c.antilag, |v| v.trim() == ANTILAG[1].0);
        c.perf_overlay = own.get("nv_perf_overlay").and_then(|v| PERF_OVERLAY.iter().position(|(k, ..)| k == v)).unwrap_or(c.perf_overlay);
        if let Some(profile) = menu.get("fsr_profile") {
            c.fsr = PROFILES.iter().position(|(k, _)| k == profile).unwrap_or(0);
            // (Ultra Quality is not one of an AMD card's: the game's own
            // there, [`profiles_for`], 2026-12-07. Cmac's are, where an
            // AMD card chose cmac, 2026-12-10.)
            if c.fsr >= profiles_for(&c) {
                c.fsr = 0;
            }
        }
        c.fsr4 = menu.get("fsr_version").map_or(c.fsr4, |v| v == "4");
        c.framegen = match menu.get("fsr_framegen").map(String::as_str) {
            Some("1") => true,
            Some("0") => false,
            _ => c.framegen,
        };
        // (`MUD_HDR` is no longer read: R5-5, 2026-12-07.)
        // (A number of milliseconds, 2026-12-22: "NaN", "inf" and one below
        // nothing were taken too, and handed to the engine.)
        if let Some(cap) = menu.get("frame_interval_ms").filter(|v| v.parse::<f64>().is_ok_and(|ms| (0.0..=1000.0).contains(&ms))) {
            c.cap = cap.clone();
        }
        // The in-game F1 menu's next-start rows where Mudskipper plays
        // (2026-12-11, the user's request to bring cmac's F1 menu to the
        // AMD build): the output, the graphics preset, ray tracing, Anti-Lag
        // 2 and the frames per game frame it keeps under these names go
        // before this file's own. [`Choices::menu`] writes them back on every
        // save, so the two files agree unless F1 changed one since.
        if c.plays_mudskipper() {
            if let Some(at) = menu.get("output").and_then(|o| OUTPUTS.iter().position(|(k, _)| k == o)) {
                c.output = at;
            }
            if let Some(at) = menu.get("graphics").and_then(|g| GRAPHICS.iter().position(|(k, ..)| k == g)) {
                c.graphics = at;
            }
            if let Some(v) = menu.get("ray_tracing") {
                c.ray_tracing = v.trim() == "1";
            }
            // The sort of ray tracing (2026-12-13): F1's own value, kept as
            // it is (shadows alone too), so saving here leaves it alone.
            if let Some(v) = menu.get("rt_parts").map(|v| v.trim()).filter(|v| !v.is_empty()) {
                c.rt_parts = v.to_owned();
            }
            if let Some(v) = menu.get("amd_antilag") {
                c.antilag = v.trim() == ANTILAG[1].0;
            }
            if let Some(n) = menu.get("framegen_times").and_then(|v| v.trim().parse::<u8>().ok()).filter(|n| (2..=4).contains(n)) {
                c.framegen_times = n;
            }
        }
        // Once, where cmac plays: the lighter levels of 2026-12-21 ([`CUTS`]).
        if !c.plays_mudskipper() && own.contains_key("extra") && !own.contains_key(CUTS_OF.0) {
            c.extra = cuts_once(&c.extra);
        }
        // Once, where cmac plays: the CMAC profile of 2026-12-23 ([`look_once`]).
        if !c.plays_mudskipper() && own.contains_key("extra") && !own.contains_key(LOOK_OF.0) {
            look_once(&mut c);
        }
        // Nothing saved yet on a card too slow for Ray Reconstruction: the profile without it.
        if !c.plays_mudskipper() && !own.contains_key("extra") && !super::recommend::ray_reconstruction_suits() {
            super::more_better::set_ray_reconstruction_whole(&mut c, false);
        }
        // A file saved under older defaults holds medium because it was the
        // default then: moved once to the game's own levels, the default
        // since ([`graphics_moved_once`]; where Mudskipper plays, F1's
        // next-start row above counts as what was saved). A file saved since
        // says so ([`DEFAULTS_OF`]), and what it holds stands. (Mud's change,
        // merged 2026-12-12; where cmac plays it reads as before.)
        let saved = menu.get("graphics").filter(|_| c.plays_mudskipper()).or(own.get("graphics"));
        if graphics_moved_once(&c, saved.map(String::as_str), own.get("defaults").map(String::as_str)) {
            c.graphics = CONSOLE_GRAPHICS;
        }
        // Every card but AMD's (cmac plays): its own frame cap, saved by the
        // launcher; none (Uncapped) until one is picked. The AMD engine's
        // menu file keeps 30 fps from its runs, which cmac never read: the
        // user asked for no frame cap on NVIDIA and then for it to be an
        // option (2026-12-06). An AMD card that chose cmac: the same
        // (2026-12-10).
        // (Any cap of 1 ms to 1 s is kept too since 2026-12-11: the launcher
        // follows cmac's F1 frame cap, `cmac::follow_menu`, and its 20 fps
        // is not one of [`CAPS`]; the cap row shows such a one by its rate.)
        if !c.plays_mudskipper() {
            let any = |v: &String| v.parse::<f64>().is_ok_and(|ms| ms.is_finite() && (1.0..=1000.0).contains(&ms));
            c.cap = own.get("nv_cap").filter(|v| CAPS.iter().any(|(k, _)| k == *v) || any(v)).cloned().unwrap_or_else(|| UNCAPPED.into());
        }
        // Ray tracing's level (2026-12-06). Cmac's cards: saved as `nv_rt`;
        // unsaved, High on a card of 10.5 GB or more (cmac traced rays there
        // whatever the old switch showed, so nothing is lost) and Off on a
        // smaller one (as the launcher has set it there since the RTX 4060's
        // case). An AMD card keeps its on/off switch: High stands for on;
        // one that chose cmac has cmac's levels (2026-12-10).
        if c.plays_mudskipper() {
            // (A level kept where it is on: the defaults' Medium stands for
            // on as High does, 2026-12-18.)
            let kept = own.get("nv_rt").and_then(|v| RT_LEVELS.iter().position(|(k, _)| k == v)).filter(|&n| n > 0);
            c.rt_level = if c.ray_tracing { kept.unwrap_or(2) } else { 0 };
        } else {
            let small = !cfg!(test)
                && mudskipper_hle::maker::pc().card.as_ref().is_some_and(|&(_, _, bytes)| bytes >> 20 < 10_752);
            c.rt_level = own
                .get("nv_rt")
                .and_then(|v| RT_LEVELS.iter().position(|(k, _)| k == v))
                // (Medium since 2026-12-18, the launcher revamp's default;
                // High before. Off below 10.5 GB stays.)
                .unwrap_or(if small { 0 } else { 2 });
            c.ray_tracing = c.rt_level > 0;
        }
        c
    }

    /// F1's word for DLSS 5's control `n` of [`NEURAL_ROWS`] as chosen
    /// (2026-12-22): kept in the launcher's file and handed to F1 by it.
    pub(super) fn neural_word(&self, n: usize) -> &'static str {
        let n = n.min(NEURAL_ROWS.len() - 1);
        let values = NEURAL_ROWS[n].values;
        values[self.neural_more[n].min(values.len() - 1)]
    }

    /// The launcher's own file.
    pub(super) fn own(&self) -> String {
        let bit = |b: bool| if b { "1" } else { "0" };
        let all = [
            ("exe", self.exe.as_str()),

            ("framegen_times", match self.framegen_times { 6.. => "6", 5 => "5", 4 => "4", 3 => "3", _ => "2" }),
            ("target_fps", self.target_fps.as_str()),
            ("output", OUTPUTS[self.output.min(OUTPUTS.len() - 1)].0),
            ("series_s", bit(self.series_s)),
            ("borderless", bit(self.borderless)),
            ("ray_tracing", bit(self.ray_tracing)),
            ("fast", bit(self.fast)),
            ("stream", bit(self.stream)),
            ("soft", bit(self.soft)),
            ("gpu_opt", bit(self.gpu_opt)),
            ("title_e_cores", bit(self.slow_cores)),
            ("graphics", GRAPHICS[self.graphics.min(GRAPHICS.len() - 1)].0),
            ("log", bit(self.log)),
            ("prepare", bit(self.prepare)),
            // The compile-before-play question's "Always do this" (2026-12-06).
            ("compile_first", bit(self.compile_first)),
            // 2026-12-17. These are launcher choices, separate from in-game settings.
            ("prepare_mode", match self.prepare_mode { 1 => "balanced", 2 => "fast", _ => "full" }),
            ("lazy_pipelines", bit(self.lazy_pipelines)),
            // The opening tune (2026-12-12).
            ("theme_tune", bit(self.theme_tune)),
            // The saves choice for the next Play (2026-12-12).
            ("fresh_game", bit(self.fresh_game)),
            ("import_save", bit(self.import_save)),
            ("import_from", self.import_from.as_str()),
            ("dlss", bit(self.dlss)),
            // The frame cap cmac plays with (every card but AMD's), its own:
            // read back in place of the AMD engine's menu file (2026-12-06).
            ("nv_cap", self.cap.as_str()),
            // Ray tracing's level where cmac plays (2026-12-06).
            ("nv_rt", RT_LEVELS[self.rt_level.min(RT_LEVELS.len() - 1)].0),
            // Reflex and the performance panel at the start where cmac
            // plays (2026-12-08).
            ("nv_reflex", REFLEX[self.reflex.min(REFLEX.len() - 1)].0),
            // Cmac's sharpening (2026-12-13).
            ("nv_sharpen", SHARPEN[self.sharpen.min(SHARPEN.len() - 1)].0),
            ("nv_neural", NEURAL[self.neural.min(NEURAL.len() - 1)].0),
            // DLSS 5's eight controls (2026-12-22, [`NEURAL_ROWS`]).
            (NEURAL_ROWS[0].own, self.neural_word(0)),
            (NEURAL_ROWS[1].own, self.neural_word(1)),
            (NEURAL_ROWS[2].own, self.neural_word(2)),
            (NEURAL_ROWS[3].own, self.neural_word(3)),
            (NEURAL_ROWS[4].own, self.neural_word(4)),
            (NEURAL_ROWS[5].own, self.neural_word(5)),
            (NEURAL_ROWS[6].own, self.neural_word(6)),
            (NEURAL_ROWS[7].own, self.neural_word(7)),
            // The optional components' rows (2026-12-19).
            ("nv_xess_fg", XESS_FG[self.xess_fg.min(XESS_FG.len() - 1)].0),
            ("nv_fg_backend", FG_BACKEND[self.fg_backend.min(FG_BACKEND.len() - 1)].0),
            ("nv_mfg_unlocker", bit(self.mfg_unlocker)),
            (OWNED[0].0, bit(self.owned[0])),
            (OWNED[1].0, bit(self.owned[1])),
            ("nv_xess_sr", bit(self.xess_sr)),
            ("nv_dlss_int8", INT8[self.int8.min(INT8.len() - 1)].0),
            ("nv_draw", DRAW[self.draw.min(DRAW.len() - 1)].0),
            // AMD Anti-Lag 2 where cmac plays on an AMD card (2026-12-10).
            ("amd_antilag", ANTILAG[usize::from(self.antilag)].0),
            ("nv_perf_overlay", PERF_OVERLAY[self.perf_overlay.min(PERF_OVERLAY.len() - 1)].0),
            ("extra", self.extra.as_str()),
            // What was there before a preset or the one click of LARP More
            // Better's (2026-12-22, `more_better`).
            ("before_preset", self.before_preset.as_str()),
            ("before_beer", self.before_beer.as_str()),
            // The defaults this file was saved under (2026-12-10).
            ("defaults", DEFAULTS_OF),
            CUTS_OF,
            LOOK_OF,
        ];
        all.iter().map(|(k, v)| format!("{k}={}\n", v.replace(['\r', '\n'], " "))).collect()
    }

    /// The menu's file with what both can change.
    pub(super) fn menu(&self, old: &str) -> String {
        let mut text = with_line(old, "fsr_profile", PROFILES[self.fsr].0);
        text = with_line(&text, "fsr_version", if self.fsr4 { "4" } else { "3" });
        text = with_line(&text, "fsr_framegen", if self.framegen { "1" } else { "0" });
        // HDR removed as an option (Round 5 R5-5, 2026-12-07): the lines an
        // earlier launcher or F1 kept are dropped, so the next start is SDR.
        for gone in HDR_KEYS {
            text = without_line(&text, gone);
        }
        // The F1 menu's next-start rows, as this launcher has them (2026-12-11,
        // the user's request to bring cmac's F1 menu to the AMD build): F1
        // shows and changes these, [`Choices::read`] takes them back where
        // Mudskipper plays. Written on every save, so none is left stale.
        // Only where Mudskipper plays (2026-12-11, at the merge): cmac's own F1
        // keeps its next-start ray tracing under the same `ray_tracing` name in
        // this file, and the user keeps both cmac builds as they are for v1.4
        // ("do not touch nvidia or cmac amd"), so the launcher leaves it alone.
        if self.plays_mudskipper() {
            let bit = |b: bool| if b { "1" } else { "0" };
            text = with_line(&text, "output", OUTPUTS[self.output.min(OUTPUTS.len() - 1)].0);
            text = with_line(&text, "graphics", GRAPHICS[self.graphics.min(GRAPHICS.len() - 1)].0);
            text = with_line(&text, "ray_tracing", bit(self.ray_tracing));
            // The sort of ray tracing under F1's own name (2026-12-13): the
            // run takes it as `MUD_RT_PARTS` from this file
            // (`mudskipper_gpu::overlay::export_start_rows`), as it takes
            // F1's choice. Written with ray tracing off too, so it waits.
            text = with_line(&text, "rt_parts", &self.rt_parts);
            text = with_line(&text, "amd_antilag", ANTILAG[usize::from(self.antilag)].0);
            text = with_line(&text, "framegen_times", &self.framegen_times.clamp(2, 4).to_string());
        }
        with_line(&text, "frame_interval_ms", &self.cap)
    }

    /// The one of [`RT_PARTS`] the launcher's row shows for the kept
    /// [`Choices::rt_parts`] (2026-12-13; F1's shadows alone as Shadows and
    /// reflections, [`rt_parts_nearest`]).
    pub(super) fn rt_parts_shown(&self) -> usize {
        rt_parts_nearest(&self.rt_parts)
    }

    /// The frames shown for each of the game's as the engine that plays takes
    /// them: 2 to 6 where the NVIDIA engine plays (5x and 6x as LARP More
    /// Better v0.8.1 offers them, 2026-12-22; the engine holds what is
    /// generated to what the card and its driver give), 2 to 4 where
    /// Mudskipper's own does, as before.
    pub(super) fn framegen_times_in_effect(&self) -> u8 {
        self.framegen_times.clamp(2, if self.plays_mudskipper() { 4 } else { 6 })
    }

    /// Whether DLSS is chosen and the card has it.
    pub(super) fn uses_dlss(&self) -> bool {
        self.dlss && self.maker == Maker::NvidiaRtx
    }

    /// The settings of a run (as `play.ps1` sets them for the same choices).
    pub(super) fn settings(&self, diagnostics: bool) -> BTreeMap<String, String> {
        self.settings_with(diagnostics, nv_fast())
    }

    /// [`Choices::settings`] with `MUD_NV_FAST` as `nv_fast` ([`nv_fast`]).
    fn settings_with(&self, diagnostics: bool, nv_fast: bool) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let mut put = |set: &[(&str, &str)]| out.extend(set.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())));
        put(BASE);
        // (The safe mode of play.ps1 is all three of these off.)
        put(if self.safe() { SAFE } else { NOT_SAFE });
        if self.ray_tracing {
            put(RAY_TRACING);
        }
        if self.borderless {
            put(BORDERLESS);
        }
        if self.fast_in_effect() {
            put(FAST);
            if self.soft {
                put(FAST_SOFT);
            }
        } else if nv_fast && self.fast && self.maker == Maker::NvidiaRtx {
            put(&FAST.iter().copied().filter(|(k, _)| !NOT_ON_NVIDIA.contains(k)).collect::<Vec<_>>());
        }
        if self.stream {
            put(STREAM);
        }
        if self.soft {
            put(SOFT);
        }
        if self.gpu_opt {
            put(GPU_OPT);
        }
        // (Never on an AMD processor.)
        if self.e_cores_in_effect() {
            put(SLOW_CORES);
        }
        put(GRAPHICS[self.graphics.min(GRAPHICS.len() - 1)].2);
        let fsr_on = self.fsr != 0 && !self.series_s;
        if self.framegen && fsr_on {
            put(FRAMEGEN);
        }
        if self.gpu_opt {
            out.remove("MUD_CARD_BUFFERS_MIN_MB");
        }
        let mut set = |k: &str, v: &str| out.insert(k.to_owned(), v.to_owned());
        // A diagnostics build's breadcrumbs, with Fast too (2026-12-12: the
        // device-removed crash of play-1797080240 came with "faults" alone,
        // which names no list and no command). `MUD_D3D12_DRED=faults` in
        // Extra goes back to the address alone.
        if diagnostics {
            set(DRED, "light");
        }
        if let Some(ids) = self.owned_ids() {
            set("MUD_OWNED", &ids);
        }
        // (Named always, so what the menu saved for a next start does not
        // go before what is chosen here. FSR 4K is Series X only.)
        set("MUD_FSR_4K", if fsr_on { PROFILES[self.fsr].0 } else { "0" });
        // DLSS takes FSR's upscalings on an NVIDIA RTX card, FSR 3.1 behind
        // it; FSR 4 on AMD's cards alone.
        let dlss = self.uses_dlss() && fsr_on;
        set("MUD_DLSS", if dlss { "1" } else { "0" });
        // AMD Anti-Lag 2 as the launcher's row says, where Mudskipper plays on
        // an AMD card (2026-12-10: the row reached cmac alone, and Mudskipper
        // kept its own default whatever it showed).
        if self.plays_mudskipper() {
            set("MUD_ANTILAG", if self.antilag { "1" } else { "0" });
        }
        set("MUD_FSR_VERSION", if self.fsr4 && self.maker == Maker::Amd && !dlss { "4" } else { "3" });
        if !(self.framegen && fsr_on) {
            set("MUD_FSR_FRAMEGEN", "0");
        }
        let framegen = self.framegen && fsr_on;
        let times = u32::from(self.framegen_times.clamp(2, 4));
        if framegen {
            set("MUD_FRAMEGEN_VECTORS", "1");
            set("MUD_FRAMEGEN_TIMES", &times.to_string());
        }
        // With frame generation, a target frame rate holds the game at a
        // half, a third or a quarter of it; otherwise the frame cap, which
        // counts the frames shown since 2026-12-08, as cmac's does (the
        // user: "if the cap is 60 and frame gen is on 2x then we can only
        // get 30 real and rest fake, same for 3x and 4x"): 60 with 2x holds
        // the game at 30. Uncapped stays uncapped.
        let cap = self
            .cap
            .parse::<f64>()
            .ok()
            .filter(|ms| framegen && ms.is_finite() && *ms > 0.0)
            .map_or_else(|| self.cap.clone(), |ms| format!("{:.3}", (ms * f64::from(times)).min(1000.0)));
        let interval = share_rate_ms(&self.target_fps, times).filter(|_| framegen).unwrap_or(cap);
        set("MUD_FRAME_INTERVAL_MS", &interval);
        if let Some(&(size, _)) = OUTPUTS.get(self.output_in_effect()).filter(|o| !o.0.is_empty()) {
            set("MUD_OUTPUT", size);
        }
        // What an NVIDIA card runs with besides its choices
        // (`mudskipper_gpu::maker`; a run started without the launcher
        // chooses the same for itself). Nothing on an AMD card or any other.
        if self.maker == Maker::NvidiaRtx {
            out.extend(nvidia_card().iter().map(|&(k, v)| (k.to_owned(), v.to_owned())));
        }
        if full_card() {
            out.extend(LIKE_THE_TUNED_PC.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())));
        }
        // The console's textures on every card since 2026-12-08 (a card of
        // 10 GB or less kept the lower ones: the tier system, taken out at
        // the user's word).
        if let Some(quality) = out.get_mut("MUD_TITLE_QUALITY") {
            *quality = console_textures(quality);
        }
        // (The RAM tier's and the small card's settings went here until
        // 2026-12-08; see `skip_intro`'s neighbours.)
        if small_card() {
            // The game's own output is 4K: the title was told 3840 x 2160 on
            // the RTX 3070 of 2026-12-05 with the output left at its default.
            // A size chosen in the launcher stands.
            if self.output == 0 {
                out.insert("MUD_OUTPUT".to_owned(), OUTPUTS[1].0.to_owned());
            }
        }
        out.extend(extra(&self.extra));
        out
    }

    /// The store ids of the extras the player says they own, as both engines'
    /// `MUD_OWNED` and `CMAC_OWNED` take them; none where none is on.
    pub(super) fn owned_ids(&self) -> Option<String> {
        let ids: Vec<&str> = OWNED.iter().zip(self.owned).filter_map(|((_, id), on)| on.then_some(*id)).collect();
        (!ids.is_empty()).then(|| ids.join(","))
    }

    pub(super) fn safe(&self) -> bool {
        !self.fast && !self.stream && !self.soft && !self.gpu_opt
    }

    /// Whether a run gets the Fast choice's settings: chosen, and not an
    /// NVIDIA RTX card. An NVIDIA card runs the title's graphics memory on
    /// its twin in the card's memory (`mudskipper_gpu::maker::NVIDIA`), and
    /// with the Fast settings the twin's pictures were in shards on an RTX
    /// 5070 Ti; without them, whole and three times the frame rate of that
    /// memory in place (2026-12-05, runs twin-fast-a1 against twin-nofast,
    /// docs/nvidia-port-runlog.md). An AMD card and any other: as chosen, as
    /// before.
    pub(super) fn fast_in_effect(&self) -> bool {
        self.fast && self.maker != Maker::NvidiaRtx
    }

    /// The output a run gets (an index of [`OUTPUTS`]): the one chosen; on
    /// an NVIDIA card, with the game's own chosen and a screen smaller than
    /// its 4K, the screen's ([`output_on`]). As chosen on an AMD card or any
    /// other.
    pub(super) fn output_in_effect(&self) -> usize {
        // Auto with Ultrawide on, where cmac plays, on a screen wider than
        // 16:9: no size is handed over, so the edits size the picture to the
        // screen itself (3440x1440, 3840x1600, 5120x2160 ...). Before, the
        // screen's height chose 1080p or 1440p below and an ultrawide screen
        // played at 2560x1440. (vodka 0.8.1's fix of the same clamp,
        // skuza-oss/vodka, GPL-3.0-or-later.)
        if self.output == 0 && !self.plays_mudskipper() && self.ultrawide_asked() && screen().is_some_and(|(w, h, _)| native_wide(w, h)) {
            return 0;
        }
        // The game's own output is 4K: on a card of 10 GB or less, 1080p, as
        // Mudskipper's runs already have it (`settings`), for cmac's too. An
        // RTX 4060 at 4K used 6.3 GB against a budget of 5.1 GB and ran at
        // 3 frames a second (2026-12-06).
        if self.output == 0 && small_card() {
            return 1;
        }
        // (A size only cmac plays: the game's own inside it on Mudskipper's engine.)
        let chosen = if self.plays_mudskipper() { super::outputs::for_every_engine(self.output) } else { self.output };
        output_on(self.plays_mudskipper(), chosen, screen_height())
    }

    /// Whether Ultrawide is asked for in the Extra settings
    /// (`CMAC_ULTRAWIDE=1` or `on`, the last one typed).
    pub(super) fn ultrawide_asked(&self) -> bool {
        self.extra
            .split([';', '\n'])
            .filter_map(|part| part.split_once('='))
            .rfind(|(k, _)| k.trim().eq_ignore_ascii_case("CMAC_ULTRAWIDE"))
            .is_some_and(|(_, v)| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on"))
    }
}

/// A screen the ultrawide edits size the picture for themselves: within
/// 640-7680 by 360-4320 and wider than 16:9.
pub(super) fn native_wide(w: u32, h: u32) -> bool {
    (640..=7680).contains(&w) && (360..=4320).contains(&h) && u64::from(w) * 9 > u64::from(h) * 16
}

/// What an NVIDIA card is given (`mudskipper_gpu::maker::NVIDIA`).
fn nvidia_card() -> Set {
    mudskipper_hle::maker::settings(mudskipper_hle::maker::NVIDIA_VENDOR)
}

/// [`Choices::output_in_effect`] where Mudskipper's engine plays on an AMD
/// card (`mudskipper`, [`Choices::plays_mudskipper`]) or not, the output
/// `chosen` (an index of [`OUTPUTS`]) and a screen `screen` lines high
/// (`None`: not known).
///
/// The game's own output is 4K. On a smaller screen that is rendered for,
/// upscaled to and frames generated at, then scaled down to fit: the title
/// was told 3840 x 2160 on a 2560 x 1440 screen on the RTX 5070 Ti of
/// 2026-12-05. So on an NVIDIA card the game's own output on a screen under
/// 2160 lines is the game's mode at or under the screen's height. A size
/// chosen in the launcher stands, and an AMD card's output is as chosen, as
/// before.
pub(super) fn output_on(mudskipper: bool, chosen: usize, screen: Option<u32>) -> usize {
    // Cmac's side (every card but AMD's, and an AMD card that chose cmac,
    // 2026-12-10) plays at the screen's size.
    match (mudskipper, chosen, screen) {
        (false, 0, Some(1440..=2159)) => 2,
        (false, 0, Some(..=1439)) => 1,
        _ => chosen,
    }
}

/// The primary screen as its display mode has it (whatever scaling Windows
/// applies to this process): its width and height in pixels and its refresh
/// rate in Hz (0: not said); never in the tests, which read against the
/// plain defaults.
pub(super) fn screen() -> Option<(u32, u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    if cfg!(test) {
        return None;
    }
    // SAFETY: plain data, filled in by the call below.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: a null device name is the primary display; `mode` is ours and
    // says its own size.
    let found = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    (found != 0 && mode.dmPelsHeight > 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency))
}

/// [`screen`]'s height.
fn screen_height() -> Option<u32> {
    screen().map(|(_, height, _)| height)
}

/// The settings typed in: `MUD_` names only (an old `VICTORY_` name is taken
/// as its `MUD_` one), the rest is left out.
pub(super) fn extra(text: &str) -> BTreeMap<String, String> {
    let prefix = mudskipper_core::names::PREFIX;
    text.split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .filter_map(|(k, v)| Some((mudskipper_core::names::setting(k.trim())?, v.trim().to_owned())))
        .filter(|(k, _)| k[prefix.len()..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultrawide_auto_keeps_the_screens_own_size() {
        assert!(native_wide(3440, 1440) && native_wide(3840, 1600) && native_wide(5120, 2160) && native_wide(5120, 1440));
        assert!(!native_wide(2560, 1440) && !native_wide(1920, 1200) && !native_wide(10_000, 1440));
        let mut c = Choices { extra: "CMAC_VSYNC=1; CMAC_ULTRAWIDE = 1".into(), ..Choices::default() };
        assert!(c.ultrawide_asked());
        c.extra = "CMAC_ULTRAWIDE=1; CMAC_ULTRAWIDE=0".into();
        assert!(!c.ultrawide_asked());
        c.extra = "cmac_ultrawide=on".into();
        assert!(c.ultrawide_asked());
        c.extra = String::new();
        assert!(!c.ultrawide_asked());
    }

    /// Every `MUD_NAME = 'value'` of play.ps1's code.
    fn script() -> std::collections::BTreeSet<(String, String)> {
        let text = include_str!("../../../../scripts/play.ps1");
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with('#')).map(|l| format!("{l}\n")).collect();
        let mut out = std::collections::BTreeSet::new();
        for part in code.split("MUD_").skip(1) {
            let name: String = part.chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
            let rest = part[name.len()..].trim_start();
            if let Some(value) = rest.strip_prefix('=').map(str::trim_start).and_then(|r| r.strip_prefix('\'')) {
                let value = value.split('\'').next().unwrap_or("");
                out.insert((format!("MUD_{name}"), value.to_owned()));
            }
        }
        out
    }

    /// Frame generation is by the game's motion vectors alone: only with
    /// frame generation on, two or three frames for one, kept between runs.
    #[test]
    fn frame_generation_by_the_games_motion_vectors() {
        let c = Choices { fsr: 3, framegen: true, ..Choices::default() };
        let s = c.settings(false);
        assert_eq!((s["MUD_FSR_FRAMEGEN"].as_str(), s["MUD_FRAMEGEN_VECTORS"].as_str()), ("1", "1"));
        assert_eq!(s["MUD_FRAMEGEN_TIMES"], "2");
        assert!(!s.contains_key("MUD_FRAMEGEN_VERSION"));
        let off = Choices { framegen: false, ..c.clone() }.settings(false);
        assert!(!off.contains_key("MUD_FRAMEGEN_VECTORS") && !off.contains_key("MUD_FRAMEGEN_TIMES"));
        let no_fsr = Choices { fsr: 0, ..c.clone() }.settings(false);
        assert!(!no_fsr.contains_key("MUD_FRAMEGEN_VECTORS"));
        let three = Choices { framegen_times: 3, ..c.clone() };
        assert_eq!(three.settings(false)["MUD_FRAMEGEN_TIMES"], "3");
        assert_eq!(Choices::read(&three.own(), &three.menu("")).framegen_times, 3);
        let four = Choices { framegen_times: 4, ..c.clone() };
        assert_eq!(four.settings(false)["MUD_FRAMEGEN_TIMES"], "4");
        assert_eq!(Choices::read(&four.own(), &four.menu("")).framegen_times, 4);
        // 5x and 6x (2026-12-22, the NVIDIA engine's row): kept in the
        // launcher's own file; Mudskipper's engine still gets 4 at the most,
        // in its switch, in F1's file and in what the rows show.
        for times in [5u8, 6] {
            let more = Choices { framegen_times: times, ..c.clone() };
            assert_eq!(Choices::read(&more.own(), "").framegen_times, times);
            assert_eq!(more.settings(false)["MUD_FRAMEGEN_TIMES"], "4");
            assert_eq!(Choices::read(&more.own(), &more.menu("")).framegen_times, 4);
            assert_eq!(more.framegen_times_in_effect(), 4);
            assert_eq!(Choices { maker: Maker::NvidiaRtx, ..more.clone() }.framegen_times_in_effect(), times);
        }
        // Out of range either way: the nearest the engine takes.
        assert_eq!(Choices { maker: Maker::NvidiaRtx, framegen_times: 9, ..c.clone() }.framegen_times_in_effect(), 6);
        assert_eq!(Choices { maker: Maker::NvidiaRtx, framegen_times: 0, ..c.clone() }.framegen_times_in_effect(), 2);
        // Files from before: the methods' keys are let go.
        let old = Choices::read("framegen_motion=1\nframegen_3=1\n", "");
        // (Extra aside: no `extra` line reads it empty, 2026-12-20.)
        assert_eq!(Choices { extra: Choices::default().extra, ..old }, Choices::default());
    }

    #[test]
    fn frame_generation_with_a_target_and_an_output() {
        let c = Choices {
            fsr: 1,
            framegen: true,
            target_fps: " 60 ".into(),
            output: 2,
            ..Choices::default()
        };
        let s = c.settings(false);
        assert_eq!(s["MUD_FRAME_INTERVAL_MS"], "33.333");
        assert_eq!(s["MUD_OUTPUT"], "2560x1440");
        // Three for one: the game at a third of the target.
        let three = Choices { framegen_times: 3, target_fps: "90".into(), ..c.clone() }.settings(false);
        assert_eq!(three["MUD_FRAME_INTERVAL_MS"], "33.333");
        // Without frame generation: the frame cap; the output stays.
        let off = Choices { framegen: false, ..c.clone() }.settings(false);
        assert_eq!(off["MUD_FRAME_INTERVAL_MS"], c.cap);
        assert_eq!(off["MUD_OUTPUT"], "2560x1440");
        // Not a rate: the cap. The game's own output: nothing set.
        let bad = Choices { target_fps: "fast".into(), output: 0, ..c.clone() }.settings(false);
        assert_eq!(bad["MUD_FRAME_INTERVAL_MS"], c.cap);
        assert!(!bad.contains_key("MUD_OUTPUT"));
        assert_eq!(share_rate_ms("120 fps", 2).as_deref(), Some("16.667"));
        assert_eq!(share_rate_ms("5", 2), None);
        // Kept between runs.
        let back = Choices::read(&c.own(), &c.menu(""));
        assert_eq!((back.target_fps.as_str(), back.output), ("60", 2));
        // No target: the cap counts the frames shown (2026-12-08, as cmac's
        // `frame::cap`): 60 with 2x holds the game at 30, with 4x at 15;
        // uncapped stays uncapped; without frame generation, the cap as is.
        let capped = Choices { target_fps: String::new(), cap: "16.667".into(), ..c.clone() };
        assert_eq!(capped.settings(false)["MUD_FRAME_INTERVAL_MS"], "33.334");
        assert_eq!(Choices { framegen_times: 4, ..capped.clone() }.settings(false)["MUD_FRAME_INTERVAL_MS"], "66.668");
        assert_eq!(Choices { cap: UNCAPPED.into(), ..capped.clone() }.settings(false)["MUD_FRAME_INTERVAL_MS"], UNCAPPED);
        assert_eq!(Choices { framegen: false, ..capped.clone() }.settings(false)["MUD_FRAME_INTERVAL_MS"], "16.667");
        // What is kept is the cap chosen, not the stretched interval.
        assert_eq!(Choices::read(&capped.own(), &capped.menu("")).cap, "16.667");
    }

    /// The Anti-Lag 2 row reaches Mudskipper's engine on an AMD card (on by
    /// default, as the engine had it), cmac's through its menu file, and
    /// nothing on any other card (2026-12-10).
    #[test]
    fn anti_lag_reaches_mudskipper_on_an_amd_card() {
        let c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(c.antilag);
        assert_eq!(c.settings(false).get("MUD_ANTILAG").map(String::as_str), Some("1"));
        let off = Choices { antilag: false, ..c.clone() };
        assert_eq!(off.settings(false).get("MUD_ANTILAG").map(String::as_str), Some("0"));
        let nvidia = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert!(!nvidia.settings(false).contains_key("MUD_ANTILAG"));
    }

    /// The game's own graphics levels (the Series X ones) by default on every
    /// engine, and a file saved under older defaults at the old default,
    /// medium, moved to them once: where cmac plays before 2026-12-10, where
    /// Mudskipper plays before 2026-12-12 (Mud's change, merged 2026-12-12).
    #[test]
    fn the_games_own_graphics_levels_by_default() {
        for maker in [Maker::NvidiaRtx, Maker::Other, Maker::Amd] {
            assert_eq!(Choices::default().for_maker(maker).graphics, CONSOLE_GRAPHICS, "{maker:?}");
            assert_eq!(Choices::for_pc(true, maker).graphics, CONSOLE_GRAPHICS, "{maker:?}, the tuned PC's");
        }
        let nvidia = Choices::default().for_maker(Maker::NvidiaRtx);
        assert!(graphics_moved_once(&nvidia, Some("medium"), None));
        assert!(!graphics_moved_once(&nvidia, Some("medium"), Some("2026-12-10")), "saved since: stands");
        assert!(!graphics_moved_once(&nvidia, Some("low"), None), "chosen: stands");
        let ours = Choices::default().for_maker(Maker::Amd);
        assert!(ours.plays_mudskipper());
        assert!(graphics_moved_once(&ours, Some("medium"), None));
        assert!(graphics_moved_once(&ours, Some("medium"), Some("2026-12-10")), "Mudskipper's medium of before");
        assert!(!graphics_moved_once(&ours, Some("medium"), Some(DEFAULTS_OF)), "saved since: stands");
        assert!(!graphics_moved_once(&ours, Some("high"), Some("2026-12-10")), "chosen: stands");
        assert!(nvidia.own().contains("\ndefaults=2026-12-12\n"));
        // (Mud's Larp-on-AMD case left out: that choice is gone since
        // 2026-12-11, 5428f6e.)
        // Read back where Mudskipper plays: the launcher's file or F1's
        // next-start row at medium under older defaults moves once; saved
        // since, it stands.
        assert_eq!(Choices::read("graphics=medium\ndefaults=2026-12-10\n", "").graphics, CONSOLE_GRAPHICS);
        // The lighter levels of 2026-12-21: each once, none over a choice.
        let old = cuts_once("CMAC_VSYNC=1; ini.mirror_quality=ultra;");
        assert!(old.starts_with("CMAC_VSYNC=1; ini.mirror_quality=ultra; ini.water_simulation_quality=medium; "), "{old}");
        assert_eq!(old.matches("mirror_quality").count(), 1);
        assert_eq!(cuts_once(&old), old);
        assert_eq!(cuts_once(CMAC_EXTRA), CMAC_EXTRA, "each of them is in the profile, at the console's level");
        assert!(ours.own().contains("\ncuts=2026-12-21\n"), "said in the file: not given twice");
        the_old_profile_becomes_the_new_one_once();
        assert_eq!(Choices::read("graphics=console\ndefaults=2026-12-10\n", "graphics=medium\n").graphics, CONSOLE_GRAPHICS);
        assert_eq!(Choices::read("graphics=medium\ndefaults=2026-12-12\n", "graphics=medium\n").graphics, 1);
        assert_eq!(Choices::read("graphics=high\ndefaults=2026-12-10\n", "graphics=high\n").graphics, 3);
        assert_eq!(Choices::read(&ours.own(), &ours.menu("")).graphics, CONSOLE_GRAPHICS, "a round trip");
        let medium = Choices { graphics: 1, ..ours.clone() };
        assert_eq!(Choices::read(&medium.own(), &medium.menu("")).graphics, 1, "medium chosen and saved: stands");
    }

    /// The CMAC profile as 2.1.3 saved it is brought to 2026-12-23's, the player's own
    /// beside it kept; one changed since, and a file saved since, are left alone.
    fn the_old_profile_becomes_the_new_one_once() {
        let nvidia = |extra: &str, more: &str| Choices::read(&format!("extra={extra}\nnv_draw=high\ncuts=2026-12-21\n{more}"), "");
        if nvidia("", "").plays_mudskipper() {
            return; // (Read as the card of the PC the tests run on.)
        }
        let old: String = LIGHTER.iter().chain([&OLD_SCALE]).map(|(k, v)| format!("{k}={v}; ")).collect();
        let c = nvidia(&format!("{old}CMAC_CROWD_DENSITY=1; CMAC_DLSS_PRESET=K; CMAC_PROMPTS=playstation"), "");
        for part in CMAC_EXTRA.split("; ").filter(|p| !p.starts_with("CMAC_CROWD") && !p.starts_with("CMAC_DLSS_PRESET")) {
            assert_eq!(c.extra.split("; ").filter(|p| *p == part).count(), 1, "{part} in {}", c.extra);
        }
        for own in ["CMAC_CROWD_DENSITY=1", "CMAC_DLSS_PRESET=K", "CMAC_PROMPTS=playstation"] {
            assert!(c.extra.split("; ").any(|p| p == own), "{own} in {}", c.extra);
        }
        assert!(!c.extra.contains(OLD_SCALE.0) && c.draw == 0, "{}", c.extra);
        // Saved: said in the file, and a level then set back stays so.
        assert!(c.own().contains("\nlook=2026-12-23\n"));
        assert_eq!(nvidia(&old, "look=2026-12-23\n").extra.trim_end_matches([';', ' ']), old.trim_end_matches([';', ' ']));
        // One level of the player's own: their profile, left as it is.
        let theirs = old.replace("mirror_quality=medium", "mirror_quality=high");
        let c = nvidia(&theirs, "");
        assert!(!c.extra.contains("ray_reconstruction") && c.draw == 1, "{}", c.extra);
    }

    #[test]
    fn the_settings_are_those_of_the_script() {
        let mut ours: std::collections::BTreeSet<(String, String)> = [
            BASE,
            SAFE,
            NOT_SAFE,
            RAY_TRACING,
            BORDERLESS,
            FRAMEGEN,
            FAST,
            FAST_SOFT,
            GPU_OPT,
            SLOW_CORES,
            MEDIUM_GRAPHICS,
            LOW_GRAPHICS,
            HIGH_GRAPHICS,
            CBV,
            STREAM,
            SOFT,
            MEMORY,
        ]
        .iter()
        .flat_map(|set| set.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())))
        .collect();
        ours.insert((DRED.into(), "light".into()));
        assert_eq!(ours, script());
    }

    /// The labels give the render size for the chosen output.
    #[test]
    fn fsr_labels_follow_the_output() {
        assert_eq!(fsr_label(0, 0, false), "Game's own upscaler");
        assert_eq!(fsr_label(1, 0, false), "FSR Quality (1440p to 4K)");
        assert_eq!(fsr_label(2, 0, false), "FSR Balanced (1270p to 4K)");
        assert_eq!(fsr_label(3, 0, false), "FSR Performance (1080p to 4K)");
        // 2560x1440 out.
        assert_eq!(fsr_label(1, 2, false), "FSR Quality (960p to 1440p)");
        assert_eq!(fsr_label(3, 2, false), "FSR Performance (720p to 1440p)");
        assert_eq!(PROFILES.len(), PROFILE_SCALES.len());
        // DLSS's names where DLSS upscales, and its Ultra Quality (2026-12-07).
        assert_eq!(fsr_label(0, 2, true), "Game's own upscaler");
        assert_eq!(fsr_label(1, 2, true), "DLSS Quality (960p to 1440p)");
        assert_eq!(fsr_label(4, 2, true), "DLSS Ultra Quality (1108p to 1440p)");
        // Its name goes to MUD_FSR_4K.
        let c = Choices { fsr: 3, ..Choices::default() };
        assert_eq!(c.settings(false)["MUD_FSR_4K"], "performance");
        // Ultra Quality (1620p at 4K crashed the game on the AMD engine) is
        // offered where cmac plays alone; an AMD card's saved one is the
        // game's own (the user, 2026-12-07: "it doesnt crash nvidia").
        assert_eq!(PROFILES[4].0, "ultra_quality");
        let on = |maker| Choices { maker, ..Choices::default() };
        assert_eq!(profiles_for(&on(Maker::Amd)), 4);
        // Cmac's Native AA and Ultra Performance too (2026-12-08), in the
        // order of its row, native first and the game's own last.
        assert_eq!(profiles_for(&on(Maker::NvidiaRtx)), 7);
        assert_eq!(profiles_for(&on(Maker::Other)), 7);
        assert_eq!(fsr_label(5, 2, true), "DLSS Native AA (1440p)");
        assert_eq!(fsr_label(6, 0, true), "DLSS Ultra Performance (720p to 4K)");
        assert_eq!(NV_LADDER.map(|p| PROFILES[p].0), ["native", "ultra_quality", "quality", "balanced", "performance", "ultra_performance", "off"]);
        assert_eq!(Choices { fsr: 5, ..Choices::default() }.for_maker(Maker::Amd).fsr, 0);
        assert_eq!(Choices { fsr: 4, ..Choices::default() }.for_maker(Maker::Amd).fsr, 0);
        assert_eq!(Choices { fsr: 4, ..Choices::default() }.for_maker(Maker::NvidiaRtx).fsr, 4);
    }

    #[test]
    fn the_upscaler_follows_the_cards_maker() {
        assert_eq!(Maker::of(0x1002, "AMD Radeon RX 7900 XTX"), Maker::Amd);
        assert_eq!(Maker::of(0x10de, "NVIDIA GeForce RTX 3070"), Maker::NvidiaRtx);
        assert_eq!(Maker::of(0x10de, "NVIDIA GeForce GTX 1080"), Maker::Other);
        assert_eq!(Maker::of(0x8086, "Intel(R) Arc(TM) A770 Graphics"), Maker::Other);
        let get = |c: &Choices, k: &str| c.settings(false)[k].clone();
        // AMD: FSR 4 as chosen, no DLSS.
        let amd = Choices::default().for_maker(Maker::Amd);
        assert_eq!((get(&amd, "MUD_DLSS").as_str(), get(&amd, "MUD_FSR_VERSION").as_str()), ("0", "4"));
        // NVIDIA RTX: DLSS, FSR 3.1 behind it; FSR 3.1 alone if DLSS is
        // turned down.
        let rtx = Choices::default().for_maker(Maker::NvidiaRtx);
        assert_eq!((get(&rtx, "MUD_DLSS").as_str(), get(&rtx, "MUD_FSR_VERSION").as_str()), ("1", "3"));
        let rtx_fsr = Choices { dlss: false, ..rtx.clone() };
        assert_eq!((get(&rtx_fsr, "MUD_DLSS").as_str(), get(&rtx_fsr, "MUD_FSR_VERSION").as_str()), ("0", "3"));
        // Anything else: FSR 3.1, even with FSR 4 or DLSS saved.
        let other = Choices { fsr4: true, dlss: true, ..Choices::default().for_maker(Maker::Other) };
        assert_eq!((get(&other, "MUD_DLSS").as_str(), get(&other, "MUD_FSR_VERSION").as_str()), ("0", "3"));
        // The game's own upscaler: neither.
        let native = Choices { fsr: 0, ..rtx };
        assert_eq!(get(&native, "MUD_DLSS"), "0");
    }

    /// An NVIDIA card gets its maker's settings on top; an AMD card and any
    /// other get exactly what they got before there were any.
    #[test]
    fn only_an_nvidia_card_gets_its_makers_settings() {
        // With `MUD_NV_FAST=0` (its own test has it on).
        let s = |maker| Choices::default().for_maker(maker).settings_with(false, false);
        let (amd, rtx, other) = (s(Maker::Amd), s(Maker::NvidiaRtx), s(Maker::Other));
        assert!(!nvidia_card().is_empty());
        for &(name, value) in nvidia_card() {
            assert_eq!(rtx[name], value);
            // Never on an AMD card or any other but as their own choices
            // give it (renderer port 1 is the Fast choice's there).
            for m in [&amd, &other] {
                assert!(!m.contains_key(name) || FAST.contains(&(name, m[name].as_str())), "{name}");
            }
        }
        // Nothing else differs between the two but the upscaler, the Fast
        // choice's settings, which an NVIDIA card leaves out, the frame
        // cap (none by default where cmac plays, 2026-12-06), the game's
        // graphics levels (its own where cmac plays, 2026-12-10) and AMD
        // Anti-Lag 2, sent where Mudskipper plays (2026-12-10).
        assert_eq!(amd["MUD_ANTILAG"], "1");
        assert!(!rtx.contains_key("MUD_ANTILAG"));
        assert_eq!(rtx["MUD_FRAME_INTERVAL_MS"], UNCAPPED);
        let card = |k: &str| nvidia_card().iter().any(|(n, _)| *n == k);
        let fast = |k: &str| FAST.iter().chain(FAST_SOFT).any(|(n, _)| *n == k);
        let rest = |m: &BTreeMap<String, String>| -> BTreeMap<String, String> {
            m.iter()
                .filter(|(k, _)| {
                    !card(k)
                        && !fast(k)
                        && !matches!(
                            k.as_str(),
                            "MUD_DLSS" | "MUD_FSR_VERSION" | "MUD_FRAME_INTERVAL_MS" | "MUD_TITLE_QUALITY" | "MUD_ANTILAG"
                        )
                })
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        assert_eq!(rest(&rtx), rest(&amd));
        assert!(rtx.keys().filter(|k| fast(k)).all(|k| card(k)));
        // An AMD card and any other: every one of them, as chosen.
        for m in [&amd, &other] {
            for &(name, value) in FAST.iter().chain(FAST_SOFT) {
                assert_eq!(m.get(name).map(String::as_str), Some(value), "{name}");
            }
        }
        // What is typed in wins over the card's.
        let typed = Choices { extra: "MUD_FAULT_NOTES_LATE=1".into(), ..Choices::default().for_maker(Maker::NvidiaRtx) };
        assert_eq!(typed.settings(false)["MUD_FAULT_NOTES_LATE"], "1");
    }

    /// An NVIDIA card's picture whole by default (RTX 5070 Ti, driver
    /// 616.92, 2026-12-05): the title's 32-bit graphics memory read by the
    /// card (renderer port 1; on copies, characters and vehicles came out
    /// torn) on its twin in the card's memory, with the constant buffers on
    /// 256 bytes (in place: whole at 4-5 fps; on the twin, whole at 13-14),
    /// a mesh program's quads as lane reads (with the host's quad reads, in
    /// shards), and none of the Fast choice's settings (with them the twin
    /// was in shards: runs twin-fast-a, twin-fast-a1 against twin-nofast,
    /// docs/nvidia-port-runlog.md).
    #[test]
    fn an_nvidia_card_draws_whole_by_default() {
        let rtx = Choices::default().for_maker(Maker::NvidiaRtx).settings(false);
        assert_eq!(rtx["MUD_PORT_CONSTANTS"], "1");
        assert_eq!(rtx["MUD_PORT_TWIN"], "1");
        assert_eq!(rtx["MUD_TITLE_CBV_ALIGN"], "256");
        assert_eq!(rtx["MUD_MESH_QUAD_OPS"], "0");
        assert!(rtx.keys().all(|k| !k.starts_with("MUD_PORT_TWIN_")));
        // The settings that made the twin's pictures shards.
        for name in ["MUD_PICKED_WRITES", "MUD_TITLE_RING_PAGES", "MUD_TITLE_SUBMIT_MERGE", "MUD_SEND_STAGE", "MUD_MESH_REAL_COUNTS"] {
            assert!(!rtx.contains_key(name), "{name}");
        }
        // As the twin-nofast run had them: the rest of the choices stand.
        for &(name, value) in NOT_SAFE.iter().chain(STREAM).chain(SOFT) {
            assert_eq!(rtx[name], value, "{name}");
        }
        // Whatever the Fast and Safe choices: without Fast, the memory on
        // copies tore the same characters (runs quad-off-constants-copied).
        for c in [
            Choices { fast: false, ..Choices::default() },
            Choices { fast: false, stream: false, soft: false, gpu_opt: false, ..Choices::default() },
        ] {
            let rtx = c.clone().for_maker(Maker::NvidiaRtx).settings(false);
            assert_eq!((rtx["MUD_PORT_CONSTANTS"].as_str(), rtx["MUD_PORT_TWIN"].as_str()), ("1", "1"));
            // An AMD card's as before: port 1 only with Fast, never the twin.
            let amd = c.for_maker(Maker::Amd).settings(false);
            assert!(!amd.contains_key("MUD_PORT_CONSTANTS"));
            assert!(amd.keys().all(|k| !k.starts_with("MUD_PORT_TWIN")));
        }
        // With diagnostics, the device's breadcrumbs, with Fast too (2026-12-12).
        assert_eq!(Choices::default().for_maker(Maker::NvidiaRtx).settings(true)[DRED], "light");
        assert_eq!(Choices::default().for_maker(Maker::Amd).settings(true)[DRED], "light");
    }

    /// `MUD_NV_FAST` (on by default): an NVIDIA RTX card with Fast chosen gets
    /// the Fast settings but those that made the twin's pictures shards, the
    /// card's own over them; `0`, every maker's settings as before.
    #[test]
    fn nv_fast_gives_an_nvidia_card_the_fast_set_but_what_shatters() {
        let c = Choices::default();
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            for diagnostics in [false, true] {
                let m = c.clone().for_maker(maker);
                assert_eq!(m.settings_with(diagnostics, true), m.settings(diagnostics));
                // An AMD card and any other: the same with it on.
                if maker != Maker::NvidiaRtx {
                    assert_eq!(m.settings_with(diagnostics, true), m.settings_with(diagnostics, false));
                }
            }
        }
        let rtx = c.clone().for_maker(Maker::NvidiaRtx);
        let (off, on) = (rtx.settings_with(false, false), rtx.settings_with(false, true));
        let card = |k: &str| nvidia_card().iter().find(|(n, _)| *n == k).map(|&(_, v)| v);
        for &(name, value) in FAST {
            if NOT_ON_NVIDIA.contains(&name) {
                assert!(!on.contains_key(name), "{name}");
            } else {
                assert_eq!(on[name], card(name).unwrap_or(value), "{name}");
            }
        }
        assert!(FAST_SOFT.iter().all(|(k, _)| !on.contains_key(*k)));
        // The twin and its settings stand.
        for &(name, value) in nvidia_card() {
            assert_eq!(on[name], value, "{name}");
        }
        // Nothing else differs.
        let fast = |k: &str| FAST.iter().any(|(n, _)| *n == k);
        let rest = |m: &BTreeMap<String, String>| -> Vec<(String, String)> {
            m.iter().filter(|(k, _)| !fast(k)).map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        assert_eq!(rest(&on), rest(&off));
        // Without the Fast choice: none of it.
        let slow = Choices { fast: false, ..c }.for_maker(Maker::NvidiaRtx);
        assert_eq!(slow.settings_with(false, true), slow.settings_with(false, false));
    }

    #[test]
    fn an_nvidia_cards_own_output_is_the_screens() {
        // Where cmac plays: the choices of a card of `maker` (an AMD card's
        // CMAC choice removed 2026-12-11).
        let on = |maker: Maker, chosen: usize, screen: Option<u32>| output_on(Choices { maker, ..Choices::default() }.plays_mudskipper(), chosen, screen);
        let nv = |chosen, screen| on(Maker::NvidiaRtx, chosen, screen);
        // The game's own output on a smaller screen: the mode at or under it.
        assert_eq!(nv(0, Some(1440)), 2);
        assert_eq!(nv(0, Some(1600)), 2);
        assert_eq!(nv(0, Some(1080)), 1);
        assert_eq!(nv(0, Some(768)), 1);
        // A 4K screen, a screen not known, a size chosen: as chosen.
        assert_eq!(nv(0, Some(2160)), 0);
        assert_eq!(nv(0, None), 0);
        assert_eq!(nv(3, Some(1440)), 3);
        assert_eq!(nv(1, Some(1440)), 1);
        // An AMD card on Mudskipper's engine: always as chosen (unchanged).
        for chosen in 0..super::super::outputs::EVERY_ENGINE {
            for screen in [None, Some(768), Some(1080), Some(1440), Some(2160)] {
                assert_eq!(on(Maker::Amd, chosen, screen), chosen);
            }
        }
        // Any other card plays cmac since 2026-12-06: fitted to the screen as
        // NVIDIA RTX's is.
        for screen in [None, Some(768), Some(1080), Some(1440), Some(2160)] {
            assert_eq!(on(Maker::Other, 0, screen), nv(0, screen));
        }
        assert_eq!(on(Maker::Other, 3, Some(1440)), 3);
        assert_eq!((OUTPUTS[1].0, OUTPUTS[2].0), ("1920x1080", "2560x1440"));
        // (The tests read no screen: the output is as chosen.)
        assert_eq!(Choices::default().for_maker(Maker::NvidiaRtx).output_in_effect(), 0);
    }

    #[test]
    fn a_pc_like_the_tuned_one_keeps_the_consoles_textures_at_medium() {
        let medium = MEDIUM_GRAPHICS[0].1;
        let kept = console_textures(medium);
        assert!(kept.contains("textureQuality=2") && !kept.contains("textureQuality=1"));
        assert_eq!(kept.replace("textureQuality=2", "textureQuality=1"), medium, "the other levels stand");
        assert_eq!(console_textures(LOW_GRAPHICS[0].1), LOW_GRAPHICS[0].1);
        assert_eq!(console_textures(HIGH_GRAPHICS[0].1), HIGH_GRAPHICS[0].1);
    }

    /// No choice lowers the game's texture level pool (the decompile plan's
    /// R2.3, 2026-12-11): its quality governor picks levels from the pool's
    /// limit less its use (title +0x3e44840), so `MUD_TITLE_TEX_POOL_MB` under
    /// the Series X's 6,236 MB makes it pick fewer levels than the console.
    /// The small card's 2,048 and the RAM tier's 4,096 went on 2026-12-08;
    /// this keeps them gone. Typed in Extra, it still goes.
    #[test]
    fn no_choice_lowers_the_games_texture_pool() {
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            for like in [false, true] {
                let base = Choices::for_pc(like, maker);
                for graphics in 0..GRAPHICS.len() {
                    for output in 0..OUTPUTS.len() {
                        for (fast, stream, soft, gpu_opt, series_s) in
                            [(true, true, true, true, false), (false, false, false, false, false), (true, true, true, false, true)]
                        {
                            let c = Choices { graphics, output, fast, stream, soft, gpu_opt, series_s, ..base.clone() };
                            for diagnostics in [false, true] {
                                let s = c.settings(diagnostics);
                                assert!(!s.contains_key("MUD_TITLE_TEX_POOL_MB"), "{maker:?} {graphics} {output}");
                            }
                        }
                    }
                }
            }
        }
        let typed = Choices { extra: "MUD_TITLE_TEX_POOL_MB=4096".into(), ..Choices::default() };
        assert_eq!(typed.settings(false).get("MUD_TITLE_TEX_POOL_MB").map(String::as_str), Some("4096"));
    }

    // Mudskipper(1)'s test again (the user's word, 2026-12-07: keep the previous build's switch settings on both engines).
    #[test]
    fn every_makers_card_gets_the_tuned_pcs_choices() {
        let s = |c: Choices| c.settings(false);
        // Like the tuned PC (20 GB+, 48 GB+ of RAM), whoever made the card: its choices.
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            assert_eq!(s(Choices::for_pc(true, maker)), s(Choices::tuned().for_maker(maker)));
        }
        // Every other PC, small card or not (no tier since 2026-12-08): the defaults.
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            assert_eq!(s(Choices::for_pc(false, maker)), s(Choices::default().for_maker(maker)));
        }
    }

    /// Neither extra is claimed until the player turns it on (2026-12-21).
    #[test]
    fn only_the_extras_turned_on_are_handed_over() {
        let ids = |owned| Choices { owned, ..Choices::default() }.settings(false).get("MUD_OWNED").cloned();
        assert_eq!(Choices::default().owned, [false; 2]);
        assert_eq!(ids([false, false]), None);
        assert_eq!(ids([true, false]).as_deref(), Some("9PN4LLBR8RCH"));
        assert_eq!(ids([false, true]).as_deref(), Some("9PLVSSH8849X"));
        assert_eq!(ids([true, true]).as_deref(), Some("9PN4LLBR8RCH,9PLVSSH8849X"));
    }

    /// 2026-12-22 (vodka v0.9.0, 67ab19f): a saved value that is none of a
    /// setting's gives that setting its default, and no other one.
    #[test]
    fn a_saved_value_that_is_none_is_the_default_alone() {
        let d = Choices::default();
        let good = Choices { log: !d.log, framegen: !d.framegen, dlss: !d.dlss, ..d.clone() };
        let damaged = |text: String, key: &str, value: &str| with_line(&text, key, value);
        let own = damaged(damaged(damaged(good.own(), "log", "ye\u{fffd}"), "borderless", ""), "nv_rt", "9");
        let menu = damaged(good.menu(""), "fsr_framegen", "maybe");
        let c = Choices::read(&own, &menu);
        assert_eq!((c.log, c.borderless, c.framegen), (d.log, d.borderless, d.framegen), "the damaged ones");
        assert_eq!(c.dlss, good.dlss, "the others as saved");
        for cap in ["NaN", "inf", "-16", "1e9", "fast"] {
            let c = Choices::read("", &with_line(&good.menu(""), "frame_interval_ms", cap));
            assert_eq!(c.cap, d.cap, "{cap}");
        }
        // A file cut short is read as far as it goes.
        let short = &good.own()[..good.own().find("\nlog=").unwrap() + 4];
        assert_eq!(Choices::read(short, "").log, d.log);
    }

    #[test]
    fn what_is_chosen_is_kept() {
        let c = Choices {
            exe: r"C:\a b\game.exe".into(),
            fsr: 2,
            fsr4: false,
            dlss: true,
            maker: Maker::Amd,
            cpu: CpuMaker::Other,
            framegen: true,
            framegen_times: 3,
            target_fps: "72".into(),
            output: 3,
            sharpen: 3,
            neural: 0,
            // DLSS 5's eight controls, each off its default, kept (2026-12-22).
            neural_more: [2, 1, 3, 4, 2, 5, 1, 2],
            xess_fg: 2,
            xess_sr: true,
            fg_backend: 1,
            mfg_unlocker: true,
            owned: [true, false],
            int8: 3,
            draw: 1,
            cap: "16.667".into(),
            series_s: true,
            borderless: true,
            ray_tracing: true,
            rt_level: 3,
            // Full ray tracing, kept in the menu's file (2026-12-13).
            rt_parts: "all".into(),
            fast: false,
            stream: false,
            soft: false,
            gpu_opt: true,
            slow_cores: false,
            graphics: 3,
            log: false,
            prepare: true,
            compile_first: true,
            // 2026-12-17. Check nondefault preparation and Play decisions together.
            prepare_mode: 1,
            lazy_pipelines: true,
            // The opening tune turned off, kept (2026-12-12).
            theme_tune: false,
            // An import chosen for the next Play, kept with its folder (2026-12-12).
            fresh_game: false,
            import_save: true,
            import_from: r"D:\Saves\7952987A".into(),
            // Cmac's Reflex and performance panel at the start, kept (2026-12-08).
            reflex: 2,
            // AMD Anti-Lag 2, kept (2026-12-10).
            antilag: true,
            perf_overlay: 1,
            extra: "MUD_A=1; MUD_B=2=3".into(),
            // What was there before a preset or the one click of LARP More Better's
            // (2026-12-22).
            before_preset: "fsr:3|CMAC_RT_QUALITY:crisp".into(),
            before_beer: "fsr:2|ray_tracing:1".into(),
        };
        let menu = c.menu("cheats=1\nfsr_profile=quality\n");
        assert!(menu.contains("cheats=1\n"), "the menu's other settings stay: {menu}");
        assert_eq!(Choices::read(&c.own(), &menu), c);
        // (Extra aside: a file with no `extra` line reads it empty, not the CMAC
        // profile's default, 2026-12-20.)
        assert_eq!(Choices { extra: Choices::default().extra, ..Choices::read("", "") }, Choices::default());
        // No engine choice is saved any more (CMAC for AMD removed, 2026-12-11).
        assert!(!c.own().contains("amd_engine="));
    }

    /// The in-game F1 menu's next-start rows (2026-12-11, the user's request
    /// to bring cmac's F1 menu to the AMD build): written into the menu's
    /// file under the launcher's names, and what F1 changed there since goes
    /// before the launcher's own file where Mudskipper plays.
    #[test]
    fn the_menus_next_start_rows_are_the_launchers() {
        let c = Choices {
            output: 2,
            graphics: 3,
            ray_tracing: true,
            rt_level: RT_LEVELS.len() - 1,
            antilag: false,
            framegen_times: 3,
            ..Choices::default()
        };
        assert!(c.plays_mudskipper());
        let menu = c.menu("");
        for line in ["output=2560x1440\n", "graphics=high\n", "ray_tracing=1\n", "amd_antilag=off\n", "framegen_times=3\n"] {
            assert!(menu.contains(line), "{line} in {menu}");
        }
        assert_eq!(Choices::read(&c.own(), &menu), c);
        // F1 changed them since the launcher saved.
        let mut f1 = menu.clone();
        for (key, value) in [("output", "3840x2160"), ("graphics", "low"), ("ray_tracing", "0"), ("amd_antilag", "on"), ("framegen_times", "4")] {
            f1 = with_line(&f1, key, value);
        }
        let read = Choices::read(&c.own(), &f1);
        assert_eq!((read.output, read.graphics, read.ray_tracing, read.antilag, read.framegen_times), (3, 0, false, true, 4));
        assert_eq!(read.rt_level, 0);
    }

    /// The sort of ray tracing (2026-12-13, the user: Ray-traced
    /// reflections, Ray-traced shadows and reflections, Full ray tracing):
    /// the F1 menu's `rt_parts` values, one value kept in the menu's file
    /// that both read and write; with nothing kept, the engine's default.
    #[test]
    fn the_sort_of_ray_tracing_is_the_menus_rt_parts() {
        // The three, by F1's (and `MUD_RT_PARTS`'s) values.
        assert_eq!(RT_PARTS.map(|(v, _)| v), ["reflect", "reflect,shadow", "all"]);
        assert_eq!(RT_PARTS[RT_PARTS_DEFAULT].0, "reflect,shadow");
        // Nothing kept: shadows and reflections, today's default.
        let c = Choices::read("", "");
        assert_eq!((c.rt_parts.as_str(), c.rt_parts_shown()), ("reflect,shadow", 1));
        assert_eq!(Choices::default().rt_parts_shown(), RT_PARTS_DEFAULT);
        // Each written under F1's name and read back as it was; with ray
        // tracing off too, so it waits for it.
        for (at, (value, _)) in RT_PARTS.iter().enumerate() {
            for ray_tracing in [true, false] {
                let rt_level = if ray_tracing { RT_LEVELS.len() - 1 } else { 0 };
                let c = Choices { ray_tracing, rt_level, rt_parts: (*value).into(), ..Choices::default() };
                let menu = c.menu("cheats=1\n");
                assert!(menu.contains(&format!("\nrt_parts={value}\n")), "{menu}");
                let read = Choices::read(&c.own(), &menu);
                assert_eq!(read, c);
                assert_eq!(read.rt_parts_shown(), at);
            }
        }
        // F1 chose one since: it goes before the launcher's own.
        let c = Choices { ray_tracing: true, ..Choices::default() };
        let f1 = with_line(&c.menu(""), "rt_parts", "all");
        assert_eq!(Choices::read(&c.own(), &f1).rt_parts_shown(), 2);
        // F1's fourth, shadows alone: shown as the nearest of the three and
        // kept as it is when the launcher saves (not overwritten silently).
        let read = Choices::read(&c.own(), "rt_parts=shadow\n");
        assert_eq!(read.rt_parts_shown(), 1);
        assert!(read.menu("rt_parts=shadow\n").contains("rt_parts=shadow\n"));
        // The nearest of other values as the engine reads them.
        for (kept, at) in [
            ("reflect", 0),
            ("Reflections", 0),
            ("none", 0),
            ("shadow,reflect", 1),
            ("shadows", 1),
            ("reflect+shadow+other", 1),
            ("all", 2),
            ("reflect,light", 2),
            ("gi", 2),
            ("  ", 1),
        ] {
            assert_eq!(rt_parts_nearest(kept), at, "{kept}");
        }
        // Where cmac plays the menu's file is left alone (cmac has no such
        // choice; its own ray tracing levels stand).
        let nv = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert!(!nv.menu("").contains("rt_parts="));
        // No switch of its own: the run takes it from the menu's file, as
        // F1's choice (so the launcher's settings name none).
        assert!(!Choices { ray_tracing: true, rt_parts: "all".into(), ..Choices::default() }.settings(false).contains_key("MUD_RT_PARTS"));
    }

    /// An AMD card plays Mudskipper's engine alone since 2026-12-11 (CMAC for
    /// AMD removed with Home's Engine choice, the user: "for amd, remove
    /// cmac+ ... keep mudskipper"): a file saved with the old choice at CMAC
    /// reads back as Mudskipper's, with Mudskipper's frame cap from its menu.
    #[test]
    fn an_amd_card_plays_mudskipper_alone() {
        let amd = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(amd.plays_mudskipper());
        assert!(!amd.own().contains("amd_engine="));
        // The game's own levels by default on an AMD card too (Mud's change,
        // merged 2026-12-12; his engine-choice cases stay out, the choice is
        // gone).
        assert_eq!(amd.graphics, CONSOLE_GRAPHICS);
        let read = Choices::read("amd_engine=cmac\n", "frame_interval_ms=33.333\n");
        assert!(read.plays_mudskipper());
        assert_eq!(read.cap, "33.333");
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            assert!(!Choices { maker, ..Choices::default() }.plays_mudskipper(), "{maker:?}");
        }
    }

    #[test]
    fn what_a_run_gets() {
        let c = Choices { fsr: 1, framegen: true, ..Choices::default() };
        let s = c.settings(false);
        assert_eq!(s["MUD_FSR_4K"], "quality");
        // (Frame generation off by default since 2026-12-18; Quality the default
        // since the CMAC profile, 2026-12-20.)
        let d = Choices::default().settings(false);
        assert_eq!((d["MUD_FSR_4K"].as_str(), d.get("MUD_FSR_FRAMEGEN").map(String::as_str), d.get("MUD_FRAMEGEN_VECTORS")), ("quality", Some("0"), None));
        let d = Choices { framegen: true, ..Choices::default() }.settings(false);
        assert_eq!(
            (d["MUD_FSR_4K"].as_str(), d["MUD_FSR_FRAMEGEN"].as_str(), d["MUD_FRAMEGEN_VECTORS"].as_str()),
            ("quality", "1", "1")
        );
        assert_eq!(s["MUD_FSR_VERSION"], "4");
        assert_eq!(s["MUD_FSR_FRAMEGEN"], "1");
        assert_eq!(s["MUD_JOIN_SEND"], "1");
        assert_eq!(s["MUD_CARD_BUFFERS_MIN_MB"], "1");
        assert!(!s.contains_key("MUD_CARD_BUFFERS_MIN_KB"));
        // Mudskipper(1)'s defaults again (the user's word, 2026-12-07: keep the previous build's switch settings on both engines): faster shader math and the
        // decoded-texture store on every run, the Fast choice's four, and
        // `auto` translator threads.
        assert_eq!(s["MUD_LEGACY_MUL"], "data");
        assert_eq!(s["MUD_DSTORAGE_STORE"], "1");
        for name in ["MUD_TABLE_FILL", "MUD_READBACK_EVENTS", "MUD_FILL_CLOSE"] {
            assert_eq!(s[name], "1", "{name}");
        }
        assert_eq!(s["MUD_RECORD_THREADS"], "auto");
        assert_eq!(s["MUD_THIN_THREADS"], "auto");
        // The barriers joined come with the fast renderer.
        assert_eq!(s["MUD_TARGET_BARRIERS"], "1");
        assert_eq!(s["MUD_JOIN_BARRIERS_MORE"], "1");
        assert_eq!(s["MUD_JOIN_CLAMP_BARRIERS"], "1");
        // So do the mesh shaders' own counts; the box turns them off.
        assert_eq!(s["MUD_MESH_REAL_COUNTS"], "1");
        let maxima = Choices { extra: "MUD_MESH_REAL_COUNTS=0".into(), ..Choices::default() }.settings(false);
        assert_eq!(maxima["MUD_MESH_REAL_COUNTS"], "0");
        let slow = Choices { fast: false, ..Choices::default() }.settings(false);
        assert!(!slow.contains_key("MUD_JOIN_BARRIERS_MORE"));
        assert!(!slow.contains_key("MUD_MESH_REAL_COUNTS"));
        assert!(!s.contains_key(DRED));
        // The game's threads left where it puts them by default since
        // 2026-12-14; on the E-cores when turned on.
        assert!(!s.contains_key("MUD_TITLE_SLOW_CORES"));
        // The lighting stand-in's estimate with its floor by default; the box
        // turns it off or sets another share.
        assert_eq!((s["MUD_AMBIENT"].as_str(), s["MUD_AMBIENT_FLOOR"].as_str()), ("1.0", "0.2"));
        let dark = Choices { extra: "MUD_AMBIENT=0".into(), ..Choices::default() }.settings(false);
        assert_eq!(dark["MUD_AMBIENT"], "0");
        let e_cores = Choices { slow_cores: true, ..Choices::default() }.settings(false);
        assert_eq!(e_cores["MUD_TITLE_SLOW_CORES"], "2");
        // Never on an AMD processor, even turned on; on an Intel one as chosen.
        let amd = Choices { cpu: CpuMaker::Amd, slow_cores: true, ..Choices::default() };
        assert!(amd.slow_cores && !amd.e_cores_in_effect());
        assert!(!amd.settings(false).contains_key("MUD_TITLE_SLOW_CORES"));
        let intel = Choices { cpu: CpuMaker::Intel, slow_cores: true, ..Choices::default() };
        assert_eq!(intel.settings(false)["MUD_TITLE_SLOW_CORES"], "2");
        assert!(!Choices { cpu: CpuMaker::Intel, ..Choices::default() }.settings(false).contains_key("MUD_TITLE_SLOW_CORES"));
        // The upload queue off with the fast renderer.
        assert_eq!(s["MUD_UP_QUEUE"], "0");
        // Typed in Extra it wins over the Fast set (for its A/B in the world,
        // 2026-12-14).
        let up = Choices { extra: "MUD_UP_QUEUE=1".into(), ..Choices::default() }.settings(false);
        assert_eq!(up["MUD_UP_QUEUE"], "1");
        // The game's own levels (Series X) by default since 2026-12-12 (medium
        // until then), so no levels held; uncapped, as in Mudskipper(1) (the
        // user's word, 2026-12-07).
        let d = Choices::default().settings(false);
        assert!(!d.contains_key("MUD_TITLE_QUALITY"));
        assert_eq!(Choices::default().cap, UNCAPPED);
        // HDR is no option (Round 5 R5-5, 2026-12-07): never passed, and the
        // menu file's HDR lines go when the launcher writes it.
        assert!(!d.keys().any(|k| k.starts_with("MUD_HDR")));
        let menu = Choices::default().menu("MUD_HDR=1\nMUD_EXPOSURE=0.5\nMUD_HDR_PAPER_WHITE=300\n");
        assert!(!menu.contains("MUD_HDR"), "{menu}");
        assert!(menu.contains("MUD_EXPOSURE=0.5"), "{menu}");
        assert_eq!(without_line("MUD_HDR=1\n", "MUD_HDR"), "");
        let console = Choices { graphics: CONSOLE_GRAPHICS, ..Choices::default() }.settings(false);
        assert!(!console.contains_key("MUD_TITLE_QUALITY"));
        let medium = Choices { graphics: 1, ..Choices::default() }.settings(false);
        let medium = mudskipper_loader::title_quality::parse(&medium["MUD_TITLE_QUALITY"]).expect("levels the loader takes");
        assert_eq!(medium.len(), 12);
        // Low and high: levels the loader takes, each in the knobs' range.
        for (at, n) in [(0, 12), (3, 10)] {
            let s = Choices { graphics: at, ..Choices::default() }.settings(false);
            let levels = mudskipper_loader::title_quality::parse(&s["MUD_TITLE_QUALITY"]).expect("levels the loader takes");
            assert_eq!(levels.len(), n, "{}", GRAPHICS[at].0);
        }
        // A file from before the presets: medium off is the console's levels.
        assert_eq!(Choices::read("medium_graphics=0\n", "").graphics, CONSOLE_GRAPHICS);
        assert_eq!(Choices::read("medium_graphics=1\n", "").graphics, 1);
        assert_eq!(Choices::read("graphics=high\n", "").graphics, 3);
        // Extra GPU optimizations toggle replaces MIN_MB with "at most 256 KiB" and brings the shader math.
        let opt = Choices { gpu_opt: true, ..Choices::default() }.settings(false);
        assert_eq!(opt["MUD_JOIN_BARRIERS_MORE"], "1");
        assert_eq!(opt["MUD_JOIN_CLAMP_BARRIERS"], "1");
        assert_eq!(opt["MUD_TARGET_BARRIERS"], "1");
        assert_eq!(opt["MUD_CARD_BUFFERS_MIN_KB_AT_MOST"], "256");
        // (Not a KiB setting, which would win over a 24 GB card's 64.)
        assert!(!opt.contains_key("MUD_CARD_BUFFERS_MIN_KB"));
        assert_eq!(opt["MUD_LEGACY_MUL"], "data");
        assert!(!opt.contains_key("MUD_CARD_BUFFERS_MIN_MB"));
        // Series S mode forces FSR 4K and frame generation off (FSR 4K is Series X only).
        let ss = Choices { series_s: true, fsr: 1, framegen: true, ..Choices::default() }.settings(false);
        assert_eq!((ss["MUD_FSR_4K"].as_str(), ss["MUD_FSR_FRAMEGEN"].as_str()), ("0", "0"));
        // Frame generation needs the upscaler.
        let s = Choices { fsr: 0, framegen: true, ..Choices::default() }.settings(true);
        assert_eq!((s["MUD_FSR_4K"].as_str(), s["MUD_FSR_FRAMEGEN"].as_str()), ("0", "0"));
        assert_eq!(s[DRED], "light");
        let safe = Choices { fast: false, stream: false, soft: false, ..Choices::default() }.settings(false);
        assert_eq!(safe["MUD_LAND_ECHO"], "0");
        assert!(!safe.contains_key("MUD_THIN"));
        // What is typed in goes over the rest; only our settings.
        let typed = Choices { extra: "mud_relay = 1; PATH=x; MUD_=2; MUD_A B=1".into(), ..Choices::default() };
        let s = typed.settings(false);
        assert_eq!(s["MUD_RELAY"], "1");
        assert!(s.keys().all(|k| k.starts_with("MUD_")));
        assert_eq!(extra(&typed.extra).len(), 1);
        // Saved under the old names (until 2026-12-03): taken as the new ones,
        // over the defaults.
        let old = Choices { extra: "VICTORY_AMBIENT=0; victory_relay = 1; VICTORY_=2".into(), ..Choices::default() };
        let s = old.settings(false);
        assert_eq!((s["MUD_AMBIENT"].as_str(), s["MUD_RELAY"].as_str()), ("0", "1"));
        assert!(s.keys().all(|k| k.starts_with("MUD_")));
        assert_eq!(extra(&old.extra).len(), 2);
    }

    /// The game starts at its start screen and plays its intro video unless
    /// `MUD_SKIP_INTRO=1` is typed in Extra (2026-12-07, the user's word).
    /// (The environment is not set by the tests, so only Extra is checked.)
    #[test]
    fn the_intro_is_skipped_only_when_asked() {
        if std::env::var_os("MUD_SKIP_INTRO").is_some() {
            return;
        }
        assert!(!skip_intro(&Choices::default()));
        assert!(skip_intro(&Choices { extra: "mud_skip_intro = 1".into(), ..Choices::default() }));
        assert!(!skip_intro(&Choices { extra: "MUD_SKIP_INTRO=0".into(), ..Choices::default() }));
    }

    /// Mudskipper's own engine skips the start screen and intro video unless
    /// `MUD_SKIP_INTRO=0` is typed in Extra (2026-12-10, the user's word).
    #[test]
    fn mudskippers_engine_skips_the_intro_unless_told_not_to() {
        if std::env::var_os("MUD_SKIP_INTRO").is_some() {
            return;
        }
        assert!(skip_intro_mudskipper(&Choices::default()));
        assert!(skip_intro_mudskipper(&Choices { extra: "MUD_SKIP_INTRO=1".into(), ..Choices::default() }));
        assert!(!skip_intro_mudskipper(&Choices { extra: "MUD_SKIP_INTRO=0".into(), ..Choices::default() }));
        assert!(!skip_intro_mudskipper(&Choices { extra: "mud_skip_intro = off".into(), ..Choices::default() }));
    }
}
