//! The warm manifest: for each title pipeline made in an earlier run of the
//! same build, the name of its blob on disk (`super::blobs::name`), so that a
//! start after the first passes over a pipeline made only for its blob
//! (`super::make`, `Pending::make`) without translating its shaders or
//! describing its host pipeline (`HostPipeline::new`) to learn that name.
//!
//! A blob's name is a hash of the host description, which follows from the
//! title pipeline's key only for one build of everything between them: the
//! executable (translator, root signatures, the host's description of the
//! state), the translation's settings ([`translation_settings`]), the
//! shader replacements, the driver, the static samplers' places
//! (`super::samplers`), the host's D3D12 runtime and the environment's
//! switches. The file holds a hash of all of them ([`Parts`]); a file of
//! another identity is not read, and the next save writes it anew. A name
//! with this run's own sampler places is never kept ([`note`]). A pipeline
//! passed over by the manifest still has its blob checked on disk
//! (`super::blobs::on_disk`), so a missing or deleted blob is made as before.
//!
//! The file, `warm-manifest-v1.bin` beside the blobs: [`MAGIC`], the
//! identity (32 bytes), then records of 32 bytes: the title pipeline's key
//! and its blob's name, 16 bytes each (both are 32 hex digits). A torn last
//! record is ignored, and so is one of zeros only; of two records of one key
//! the later wins. It is written
//! whole, to a temporary name renamed over it, by whoever saves the list of
//! creations (`super::blobs::save_created`), when something changed. While
//! the world is on screen only the new records are written, behind the
//! file's ([`InPlay`], [`append_records`]; 2026-12-22): the file ended at any
//! byte of that is the file before it and the whole records that went in.
//!
//! `CMAC_WARM_MANIFEST` (read as `cmac_core::switch::word_in` reads a word):
//! unset, empty, `1`, `on`, `true` or `yes` on; `0`, `off`, `false` or `no`
//! off; `verify` makes each pipeline the manifest would pass over anyway and
//! warns of an entry whose name differs. Any other value warns and is on. Off
//! with the blobs off (`CMAC_PIPELINE_BLOBS=0`) or kept in process.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

/// The manifests of other identities, kept beside this one (`CMAC_KEEP_MANIFESTS`; 2026-12-22).
mod kept;

const FILE: &str = "warm-manifest-v1.bin";
const MAGIC: &[u8; 8] = b"VICMAN01";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
const VERSION: &[u8] = b"warm-manifest-v1";
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;
/// [`load`]'s word for a manifest of this run's identity.
const OURS: &str = "this build's";
/// [`load`]'s word for a manifest of another identity.
const STALE: &str = "another build's, replaced at the next save";

/// Variables of these names change nothing a blob's name follows from:
/// runtime knobs, scripted input (a path that a test harness gives each
/// run), logging, stall and crash diagnostics, and this switch itself.
const RUNTIME_ONLY: [&str; 63] = [
    // 2026-12-17. Scheduling changes cannot invalidate an identical PSO.
    "CMAC_LAZY_PIPELINES",
    // 2026-12-19. Whether the texture heaps' holes count as free when kept mip levels are
    // dropped over budget (crate::mips; larp-more-better v0.7.0 via recompdev/tequila f4227ff):
    // how much memory is kept, nothing a pipeline is described by.
    "CMAC_KEPT_HOLES",
    // 2026-12-19. Whether a draw of depth-tested colour geometry waits for its pipeline or goes
    // without it while a worker makes it (vodka v0.8.1's `LARP_WAIT_PIPELINES`): when a pipeline
    // is used, nothing it is described by.
    "CMAC_WAIT_PIPELINES",
    // 2026-12-19. Whether streamed geometry's buffers are whole or tile-mapped (crate::sparse):
    // where their memory comes from, nothing a pipeline is described by.
    "CMAC_GEOMETRY_WHOLE",
    // 2026-12-19. Whether the alias pool's copies are placed or reserved in tiles (crate::poolheap):
    // where their memory lies, nothing a pipeline is described by.
    "CMAC_ALIAS_TILED",
    // 2026-12-19. Where bundles of promoted views are copied from (crate::descriptor::stage), and a
    // log of every present interval: neither is part of a pipeline's description.
    "CMAC_STAGED_MIRROR",
    "CMAC_PRESENT_TIMES",
    // The launcher passes the optional menu path only during actual Play.
    // The first settings file may also need a motion blur field seeded.
    "CMAC_VISE_DIR",
    "CMAC_MOTION_BLUR",
    "CMAC_PRELOAD",
    "CMAC_KEEP_GRAPHICS_PIPELINES",
    "CMAC_KEEP_DRAWN_PIPELINES",
    "CMAC_KEEP_WORLD_LOAD",
    "CMAC_QUAD_PREWARM",
    "CMAC_QUAD_VARIANT_WAIT",
    "CMAC_PIPELINE_WAIT_MS",
    "CMAC_PIPELINE_HOLD_PRIORITY",
    "CMAC_PIPELINE_BLOBS_MEMORY_MB",
    "CMAC_WORKER_STACK_MB",
    "CMAC_LOG",
    "CMAC_CARD_TIMES",
    "CMAC_TRACY_FINE",
    "CMAC_TRACY_WAIT",
    "CMAC_INPUT_SCRIPT",
    "CMAC_WARM_MANIFEST",
    "CMAC_STALL_S",
    "CMAC_STACKS",
    "CMAC_STACKS_AT_KILL",
    "CMAC_TITLE_WATCHDOG",
    // The CPU convolution reverb's bypass (`cmac_hle` `dsp`) and the title's
    // recording-thread count (`apps/cmac` `subrender`): neither reaches a
    // pipeline's description, so live A/B of either keeps the manifest.
    "CMAC_DSP_REVERB",
    "CMAC_SUBRENDER_WORKERS",
    // 2026-12-20: the subrender scheduler's rollbacks (vodka 0.8.1's
    // LARP_LIGHTING_SPLIT, LARP_P11_SPLIT, LARP_SUBRENDER_FAST_POP; runtime there too).
    "CMAC_LIGHTING_SPLIT",
    "CMAC_P11_SPLIT",
    "CMAC_SUBRENDER_FAST_POP",
    // 2026-12-20: vodka 0.8.1's LARP_FLIP_REBASE (frame.rs), a pacing knob.
    "CMAC_FLIP_REBASE",
    "CMAC_FRAME_CATCH_UP",
    "CMAC_REFLEX_CPU_SLEEP",
    // Ours, 2026-12-10: the launcher sets `CMAC_PLAY_COMPILE=1` for play but
    // not for its preload passes, so each threw away the other's manifest
    // and every listed pipeline was translated again in the game. The wait
    // bound and the storage order (on by default here the same day) are
    // runtime knobs too, so an A/B of either keeps the manifest.
    "CMAC_PLAY_COMPILE",
    "CMAC_PIPELINE_WAIT_MOST_S",
    "CMAC_DSTORAGE_ORDER",
    // The run-time switches of the larp-amd ports (2026-12-10): queue order, a budget's
    // reservation, how lists are grouped into calls, read limits, XeSS frame generation and the
    // swap chain's buffers; and the compiler fault frame (`CMAC_COMPILER_SEH`, our own since
    // 2026-12-28). None reaches a pipeline's description, so setting one for play and not for a
    // preload pass keeps the manifest.
    // (`CMAC_AMD_SPLIT_JOINS`, `CMAC_HEAP_NONUNIFORM` and `CMAC_AMD_LEAVE_OUT` do change what
    // is made, and stay in the identity.)
    "CMAC_TILES_AFTER_COPIES",
    "CMAC_PLACE_RESERVE",
    "CMAC_COMPARE_OWN_CALL",
    "CMAC_COMPILER_SEH",
    "CMAC_DSTORAGE_FILE_READS",
    "CMAC_XESS_FG",
    "CMAC_SWAP_BUFFERS",
    // (The slots of released render targets made null, `crate::descriptor::released`.)
    "CMAC_RELEASED_SLOTS",
    // (The small streamed categories keep their budget, `crate::pager`.)
    "CMAC_STREAM_SMALL_KEEP",
    // Ours, 2026-12-10 (with the port of upstream's open #3732): how a late
    // texture read's upload bytes are counted, nothing a pipeline's name
    // follows from.
    "CMAC_LATE_READ_UNDO",
    // Ours, 2026-12-10 (with two more ports of open upstream work): the heap
    // pass's log sizes, and the units of the jitter DLSS frame generation is
    // given. Neither reaches a pipeline's description.
    "CMAC_CHANGE_LOG_LONG",
    "CMAC_DLSSG_JITTER_PIXELS",
    // (And how a skipped looping movie's waits are answered.)
    "CMAC_BINK_SKIP_PACED",
    // Ours, 2026-12-11 (with the MiniXS round 3 ports and their AMD hang fixes): whether ray
    // queries run on the empty top level with rays off, how copy runs are sent, a slot's shift
    // when it is made null, null views past 4 GiB, and the FOV hook's fast path. None reaches
    // a pipeline's description. (`CMAC_PRELOAD_RDNA4_CAP` is a `CMAC_PRELOAD_` name.)
    "CMAC_EMPTY_TLAS_FALLBACK",
    "CMAC_COPY_ENHANCED_BARRIER",
    "CMAC_UNMAKE_SHIFT_RESET",
    "CMAC_BIG_VIEW_NULL",
    "CMAC_FOV_FAST",
    // (2026-12-11, round 3 upstream sync: upstream #5890, Yahia Kemari,
    // ec83def5, below; merged into the main tree beside the MiniXS round 3
    // entries above, so the list's length is both sides' five added to 38.)
    // The input mapping and button prompts, and the mouse and driving knobs
    // with them: the play launchers set different values of the first four
    // (mnk/pad, keys/xbox/playstation) and of the last two between them, and
    // all of them are read in `cmac_hle`'s input module (`gameinput`) or in
    // the host's window - none reaches a pipeline's description or a
    // translation's settings. Leaving them in the identity threw the warm
    // manifest away every time a run switched between launchers (say
    // keyboard/mouse to a pad), and the whole description of the drawn
    // pipelines was then made again: a minute or more of worker time, on
    // every change of controller.
    "CMAC_CONTROLS",
    "CMAC_PROMPTS",
    "CMAC_MOUSE_CAMERA",
    "CMAC_KEYBOARD_DRIVING",
    "CMAC_VEHICLE_AUTO_CENTER",
];
/// Nor do these, the run-time switches of the vodka v0.5.3 to v0.5.5 ports (2026-12-11; skuza-oss/vodka,
/// GPL-3.0-or-later, 79a6612, 901ec6c and 8c65543), kept apart from [`RUNTIME_ONLY`] so that list merges as
/// it is. From vodka's own list (8c65543's `manifest.rs`): the present's sync interval, the weather fix, the
/// kept mips' budget, the game's language, the banner and the raw mouse thread. Ours: the turn-rate patch,
/// Reflex beside XeSS frame generation, the compile RAM guard, the alias-overlap limit (where heaps are
/// placed, not what a pipeline is), the composed borderless window, the streaming workers' priority and the
/// slab for oversized ray tracing bottom levels. None
/// reaches a pipeline's description, so setting one for play and not for a preload pass keeps the manifest.
const RUNTIME_ONLY_VODKA_ROUND3: [&str; 16] = [
    "CMAC_VSYNC",
    "CMAC_WEATHER_FIX",
    "CMAC_KEPT_MIPS_MB",
    "CMAC_GAME_LANGUAGE",
    "CMAC_HIDE_PIPELINE_BANNER",
    // (Ours, 2026-12-26: the picture over the black screen before the world.)
    "CMAC_LOADING_PICTURE",
    // (Ours, 2026-12-28: an AMD scene-tool flight, for the loading picture's watch, and its switch.)
    "CMAC_AMD_SCENE_FLIGHT",
    "CMAC_AMD_LOADING_FLIGHT_END",
    "CMAC_MOUSE_RAW_THREAD",
    "CMAC_TURN_LIMIT",
    "CMAC_REFLEX_WITH_XEFG",
    "CMAC_COMPILE_RAM_GUARD",
    "CMAC_ALIAS_OVERLAP_LIMIT",
    "CMAC_BORDERLESS_COMPOSED",
    "CMAC_DSTORAGE_PRIORITY",
    "CMAC_BLAS_SLAB",
];
/// Nor do these, where the threads run: `CMAC_CORES` and `CMAC_CORES_BG` (`cmac-hle` `placement`). From
/// MiniXS (Androtim/MiniXS, GPL-3.0-or-later) c057e8c's runtime-only list (v2.1.3-rc.1), 2026-12-11; kept
/// apart from [`RUNTIME_ONLY`] so that list merges as it is. (Its other two names, `CMAC_INPUT_SCRIPT`
/// from larpcity/larp #5011 and `CMAC_MOUSE_RAW_THREAD`, are in the lists above already.)
const RUNTIME_ONLY_MINIXS_213: [&str; 2] = ["CMAC_CORES", "CMAC_CORES_BG"];
/// Nor does this one, the bound on the blob writer's queue (`super::blobs`, from vodka 9ce1d88): it says
/// how many bytes of finished blobs may wait for the disk, never what a pipeline is described as. Ours,
/// 2026-12-11 (round 5, speed against LarpCity's main build): the Mudskipper launcher sets it to 0 for its
/// preload passes only (`apps/mudskipper` `launcher/cmac.rs`, v1.3.1), so the pass and the game each threw
/// the other's manifest away ("made under another build, driver or another setting"): the user's runs with
/// that launcher skipped no description (`manifest_skipped=0`, 92 to 115 s translating) where the runs
/// before skipped some 81,900. Kept apart from [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_ROUND5: [&str; 1] = ["CMAC_PIPELINE_BLOB_QUEUE_MB"];
/// Nor do these, the vodka speed-gap round's (2026-12-11, round 5; skuza-oss/vodka, GPL-3.0-or-later): who
/// translates the title's lists (`CMAC_DEFER_LISTS`, now on by default on NVIDIA, and its thread count) and
/// how many pipeline workers take work in play. Kept apart so the lists above merge as they are; trying
/// `CMAC_DEFER_LISTS=0` for a run keeps the manifest.
const RUNTIME_ONLY_VODKA_ROUND5: [&str; 3] = ["CMAC_DEFER_LISTS", "CMAC_THIN_THREADS", "CMAC_IN_WORLD_PIPELINE_WORKERS"];
/// Nor do these, the round-5 picture ports from vodka (skuza-oss/vodka, GPL-3.0-or-later, 2026-12-11): the
/// reactive mask DLSS is given (accc12a) and the filter that sharpens DLSS's picture (69079db). Both act on
/// the layer's own passes after the title's, never on a pipeline of the title's; kept apart from
/// [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_ROUND5_PICTURE: [&str; 2] = ["CMAC_DLSS_REACTIVE", "CMAC_SHARPENER"];
/// Nor do the switches of what else came from LARP More Better v0.8.1's `rtultra.rs` (2026-12-22): the
/// Ultra GI layer with its probes and atlas, the experimental layer, the reflection denoiser that follows
/// Ray Reconstruction and the hold of ultra at high; nor vodka v0.9.0's full-detail reflections (runtime-
/// only there too) and its fixes for ultra. Values, entry hooks and seven code bytes in the title's own
/// memory (`cmac_hle::rtguards`) and one held setting (`cmac_hle::settings`), no shader and no pipeline.
/// Kept apart from [`RUNTIME_ONLY`] so that list merges as it is; choosing one in F1 or the launcher keeps
/// the manifest.
const RUNTIME_ONLY_RT_LAYERS: [&str; 8] = [
    "CMAC_RT_GI_ULTRA",
    "CMAC_RT_EXPERIMENTAL",
    "CMAC_RT_Q3_PROBES",
    "CMAC_RT_PROBE_ATLAS_32",
    "CMAC_RR_DENOISER",
    "CMAC_RT_GI_ULTRA_HOLD",
    "CMAC_FULL_REFLECTIONS",
    "CMAC_RT_ULTRA_FIXES",
];
/// Nor does the black bars' switch (vodka a5c12d3, where it is runtime-only too; 2026-12-22): a patch
/// of the title's own code for its letterbox height (`apps/cmac` `hooks::letterbox`), no shader and
/// no pipeline. Kept apart from [`RUNTIME_ONLY`] so that list merges as it is; turning the bars off
/// in the launcher keeps the manifest.
const RUNTIME_ONLY_LETTERBOX: [&str; 1] = ["CMAC_NO_LETTERBOX"];
/// Nor do the ray tracing guards' switch and the ray tracing quality row's (from LARP More Better
/// v0.8.1's `rtultra.rs`; 2026-12-22): values and two entry hooks in the title's own memory
/// (`cmac_hle::rtguards`), no shader and no pipeline. Kept apart from [`RUNTIME_ONLY`] so that list
/// merges as it is; choosing Crisp in F1 or the launcher keeps the manifest.
const RUNTIME_ONLY_RT_TUNING: [&str; 2] = ["CMAC_RT_GUARDS", "CMAC_RT_QUALITY"];
/// Nor do varied weather's switch and its two for development (from LARP More Better v0.8.1's
/// `larp-weather`; 2026-12-22): one hook in the title's own code and calls of its script commands
/// (`cmac_hle::weather::varied`), no shader and no pipeline. Kept apart from [`RUNTIME_ONLY`] so that
/// list merges as it is; choosing a strength in F1 or the launcher keeps the manifest.
const RUNTIME_ONLY_VARIED_WEATHER: [&str; 3] = ["CMAC_VARIED_WEATHER", "CMAC_WEATHER_DEV", "CMAC_WEATHER_FORCE"];
/// Nor do these, ported from LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later; 2026-12-22): two
/// patches of the title's own code (`cmac_hle::hairshadow`, `cmac_hle::water_order`), the camera frame
/// generation is given (`crate::dlssfg`), the frame rate behind another window (`crate::frame`) and the
/// small patches of the title's processor work (`apps/cmac` `title_opt`; the pipeline cache among them
/// hands back the title's own objects), and two guards against crashes of the title's own
/// (`cmac_hle::crashguard`, `cmac_hle::recguard`). None reaches a shader or a pipeline's description.
/// (`CMAC_ANISO` is not here: it is in the static samplers.) With them (2026-12-26) the AMD speed
/// plan's frame heap start-up guard (`apps/cmac` `spinfix`), a wait in the title's allocator.
const RUNTIME_ONLY_MORE_BETTER: [&str; 28] = [
    "CMAC_HAIR_TILE_SHADOWS",
    "CMAC_WATER_DISTURBER_ORDER",
    "CMAC_FG_CAMERA",
    "CMAC_UNFOCUSED_FPS",
    "CMAC_PSO_CACHE",
    "CMAC_PSO_CACHE_VERIFY",
    "CMAC_CAS_TO_LOCK_ADD",
    "CMAC_DIV4_PATCH",
    "CMAC_FAST_TANF",
    "CMAC_FAST_SCAN_4DA9EC0",
    "CMAC_CHILD_GUARD",
    "CMAC_RECSET_GUARD",
    "CMAC_TTAS_SPINFIX",
    "CMAC_AMD_FRAMEHEAP_WAIT",
    "CMAC_TTAS_SPIN_CAP",
    "CMAC_WIDE_SMALL",
    "CMAC_MIPS_PRECREATE",
    "CMAC_JOIN_WAKE",
    "CMAC_JOIN_WAKE_LEAN",
    "CMAC_JOIN_WAKE_MS",
    "CMAC_JOINWAKE_5DF640",
    "CMAC_MAIN_PRIO",
    "CMAC_DSTORAGE_FAST_EMPTY_PROBE",
    "CMAC_DSP_SILENCE_SKIP",
    "CMAC_TREE_QUALITY_HOOK",
    "CMAC_THREAD_ROLES",
    "CMAC_JOB_PRIO",
    "CMAC_DSTORAGE_LOW_IO_PRIO",
];

/// 2026-12-22, Beer RR (Raw Reflections) from LARP More Better v0.8.1 (82a3657, GPL-3.0-or-later): its
/// ten switches. They change no shader and no pipeline that is kept: the five programs it needs in a
/// second form are extra entries under keys of their own (`cmac_shader::emit::RrRaw`, whose key holds
/// `CMAC_RR_RAW_KEEP`'s mask), made beside the stock ones, which stay as they are. Turning it on or off
/// keeps the manifest of a warm cache. Kept apart from [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_BEER_RR: [&str; 12] = [
    "CMAC_RR_RAW",
    "CMAC_RR_RAW_TITLE",
    "CMAC_RR_RAW_PROBE",
    "CMAC_RR_RAW_KEEP",
    "CMAC_RR_RAW_GUIDES",
    "CMAC_RR_RAW_SPECMV",
    "CMAC_RR_RAW_WORDS",
    "CMAC_RR_RAW_STOCK_ONLY",
    "CMAC_RR_RAW_FAULT",
    "CMAC_RR_RAW_GLASS_ALBEDO",
    // (Ours, 2026-12-26: how Beer RR's own pass weighs a strong pure colour. No program of the title's.)
    "CMAC_RR_RAW_COLOUR",
    // (Ours, 2026-12-26: how far a lone bright ray on water is held down, in Beer RR's own pass.)
    "CMAC_RR_RAW_WATER_HOLD",
];
/// Nor do these, the round-6 upstream sync's two switches (ours, 2026-12-11): how the layer copies title
/// memory it reads in place (`CMAC_SAFECOPY_SMALL`, beside LarpCity #4774, 8c61cff6) and whether the title's
/// achievement progress is kept (`CMAC_ACHIEVEMENTS`, beside LarpCity #3313, 2566fff2). Neither touches a
/// pipeline; kept apart from [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_ROUND6: [&str; 2] = ["CMAC_SAFECOPY_SMALL", "CMAC_ACHIEVEMENTS"];
/// Nor do these, round 6's memory and heap ports from vodka v0.6.0 (skuza-oss/vodka, GPL-3.0-or-later,
/// 2026-12-11): where ray tracing's fixed tiles lie (ec760fe, LarpCity #5692), how a `Barrier` call's
/// global barriers are merged (505b2e6, vodka lists it runtime-only too) and the texture heaps' size
/// (88d765f). None is part of a pipeline's description; kept apart so the lists above merge as they are.
const RUNTIME_ONLY_VODKA6_MEM: [&str; 3] = ["CMAC_FIXED_TILE_HEAPS", "CMAC_BARRIER_MERGE", "CMAC_TEX_BLOCK_STREAMING"];
/// Nor do these, the round-6 ports of vodka v0.6.0's submission and texture work (skuza-oss/vodka,
/// GPL-3.0-or-later, 2026-12-11), each in vodka's own list: `CMAC_SUBMIT_AHEAD` (c0014e1, which thread sends
/// the title's submissions) and `CMAC_GPU_DETILE` (682ed12, whether streamed levels are detiled by the layer's
/// own compute pass, an internal helper and no title pipeline). Kept apart from [`RUNTIME_ONLY`] so that list
/// merges as it is. With wave 7 (f66e98a): `CMAC_MMCSS_RELAY` (in vodka's list; threads' priority) and ours,
/// `CMAC_FEED_WAIT_SLEEP` (how the fed heap waits for title writers) and `CMAC_ALIAS_FLOAT_APART` (where two
/// alias-pool textures are placed in a heap, not what a pipeline is). With 360e65a's scheduling and hitch
/// diagnostics, in vodka's list: `CMAC_HITCH_MS`, `CMAC_THIN_PRIORITY` and `CMAC_THIN_CORES` (a log line and
/// threads' priority and processors).
// 2026-12-15: host scheduling, scratch selection and observation do not
// change any pipeline description. Keep the same disk cache across trials.
// 2026-12-15: queue, notification and barrier policies never change shader or pipeline identity.
const RUNTIME_ONLY_VODKA6_GPU: [&str; 17] = [
    // 2026-12-15. Rev 5 changes timing, tracing and scheduling only.
    "CMAC_REV5",
    "CMAC_ADAPTIVE_SUBMIT",
    "CMAC_THIN_EARLY_WAKE",
    "CMAC_RT_SCOPED",
    "CMAC_DESCRIPTOR_PARK",
    "CMAC_TRACE_PIPELINES",
    "CMAC_TRACE_WORK",
    "CMAC_THIN_LARGEST",
    "CMAC_DETILE_DRAIN",
    "CMAC_SUBMIT_AHEAD",
    "CMAC_GPU_DETILE",
    "CMAC_MMCSS_RELAY",
    "CMAC_FEED_WAIT_SLEEP",
    "CMAC_ALIAS_FLOAT_APART",
    "CMAC_HITCH_MS",
    "CMAC_THIN_PRIORITY",
    "CMAC_THIN_CORES",
];
/// Nor do these, round 7's ports of vodka v0.6.1 to v0.6.3 (skuza-oss/vodka, GPL-3.0-or-later, 2026-12-12):
/// the texture events' shared upload arenas (a3afc7a; vodka lists both runtime-only) and the storage
/// emulation's decoded zlib working set (bc10254, how many bytes it keeps and its log line), and whether the
/// menu gets its input during the startup compile (b419376). None is part of a pipeline's description; kept
/// apart from [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_VODKA7: [&str; 5] = [
    "CMAC_UPLOAD_ARENA_SHARED",
    "CMAC_UPLOAD_ARENA_AHEAD",
    "CMAC_INFLATE_CACHE_MB",
    "CMAC_INFLATE_STATS",
    "CMAC_STARTUP_INPUT",
];
/// Nor do these, from MiniXS (Androtim/MiniXS, GPL-3.0-or-later) d690c55b, v2.2.0-rc.1 (its #626, by
/// PEVsufferer), 2026-12-12, round 7: the DualSense's haptics, light bar and adaptive triggers and the
/// haptics' gain (`cmac_hle` `gameinput`), the FidelityFX upscaler's version (`crate::fsr`; LarpCity
/// c092ebec8 lists it too) and tight alignment for placed textures (`d3d12ma/shim.cpp`, where heaps are
/// placed). None reaches a pipeline's description; in the identity, changing one (the launcher's pad
/// settings, or `CMAC_TIGHT_ALIGNMENT` from the CMAC speed pack) threw the whole manifest away and the
/// next start described every drawn pipeline again. MiniXS's `CMAC_KEYBOARD_LAYOUT` is not read in this
/// tree and its `CMAC_MFG_UNLOCKER` is a mod loader's switch, so neither is listed. Kept apart from
/// [`RUNTIME_ONLY`] so that list merges as it is.
const RUNTIME_ONLY_MINIXS_220: [&str; 7] = [
    "CMAC_DS_HAPTICS",
    "CMAC_DS_LIGHTBAR",
    "CMAC_DS_TRIGGERS",
    "CMAC_DS_TRIGGER_STRENGTH",
    "CMAC_HAPTICS_GAIN_DB",
    "CMAC_FSR_VERSION",
    "CMAC_TIGHT_ALIGNMENT",
];
/// Nor do these, round 8's ports of vodka's open pull requests (skuza-oss/vodka, GPL-3.0-or-later,
/// 2026-12-12): zlib blocks cut inside their checksum trailer (#856), a lost or closed window ending the
/// title through its suspend (#385), a panic while a pipeline is made kept as not made (#857), the
/// compile's critical free-memory band (#402) and the fed heap's submissions woken by their last writer
/// (#804). None reaches a pipeline's description; kept apart from [`RUNTIME_ONLY`] so that list merges as
/// it is.
const RUNTIME_ONLY_FORKS8: [&str; 5] = [
    "CMAC_ZLIB_CUT_TRAILER",
    "CMAC_WINDOW_GONE_SUSPEND",
    "CMAC_PIPELINE_CATCH_PANIC",
    "CMAC_COMPILE_RAM_CRITICAL",
    "CMAC_FEED_WAIT_WAKE",
];
/// Nor do these, the round-7 ports of LarpCity's open pull requests (larpcity/larp, GPL-3.0-or-later; ours,
/// 2026-12-12): how a refused command allocator is tried again (#5124), how unsent mip levels are read
/// (#4969), which slots the heap pass names for the next pass (#2839) and how it finds them (#2252), how
/// often SDL's pads are listed (#5349), where copy staging buffers are placed (#5404) and the recording
/// threads' priority (#3751). None reaches a pipeline's description; kept apart from [`RUNTIME_ONLY`] so
/// that list merges as it is.
const RUNTIME_ONLY_ROUND7_PRS: [&str; 7] = [
    "CMAC_OOM_RETRY",
    "CMAC_UPLOAD_READ_STREAM",
    "CMAC_HEAP_PASS_OWN_SLOTS",
    "CMAC_WATCH_BUCKETS",
    "CMAC_SDL_PLUG_SCAN",
    "CMAC_COPY_STAGING_PLACED",
    "CMAC_OPT_RECORD_PRIORITY",
];
/// Nor do these, the round-7 LarpCity sync's (ours, 2026-12-12): the memory dump of a crash (`CMAC_CRASH_DUMP`,
/// LarpCity #6188, 83dd1af61) and the render size held within the title's lit tiles (`CMAC_RENDER_LIT_CAP`, ours
/// beside LarpCity #6127, b6326a02c). Neither touches a pipeline; kept apart so the lists above merge as they are.
const RUNTIME_ONLY_UP7: [&str; 2] = ["CMAC_CRASH_DUMP", "CMAC_RENDER_LIT_CAP"];
/// Nor do the CMAC speed pack's (ours, 2026-12-12): the pack's own switch, the title's render-context clear done
/// natively (a CPU detour) and copies moved back to the card's memory (where they live). `CMAC_TIGHT_ALIGNMENT`,
/// the pack's third, is listed with MiniXS's above. Before, turning the pack on threw the warm manifest away and
/// the next start described every drawn pipeline again, which cost the first-run time the user asked to lower
/// ((words left out)).
// (`CMAC_CLWB_SKIP` too since 2026-12-12: the title's cache write-backs, which make no pipeline.)
const RUNTIME_ONLY_SPEED_PACK: [&str; 4] = ["CMAC_SPEED_PACK", "CMAC_CLEAR_NATIVE", "CMAC_PLACE_MOVE", "CMAC_CLWB_SKIP"];
/// Nor do these, the round-8 ports of LarpCity's open pull requests (larpcity/larp, GPL-3.0; ours, 2026-12-12):
/// how the texture heaps' allocator searches a heap with no room (#3700), whether its failed make is tried again
/// (#4950), and the residency priority of the placed target heaps and owned-copy slabs (#3288). None reaches a
/// pipeline's description; kept apart so the lists above merge as they are.
const RUNTIME_ONLY_ROUND8_PRS: [&str; 3] = ["CMAC_TLSF_FAST_FAIL", "CMAC_TEXHEAP_RETRY", "CMAC_RESIDENCY_PLACED_HEAPS"];
/// Nor do the round-8 LarpCity sync's (2026-12-12): the alias pool's sharing (`CMAC_ALIAS_SHARE`, which picks
/// the memory resources lie in, never a pipeline's description; LarpCity #6192 47cffcc37, mihalij), render
/// targets placed in heaps for a test (`CMAC_COMMITTED_RT_PLACED_TEST`, #3285), the early heap feed
/// (`CMAC_HEAP_FEED_EARLY`, #6200), zeros for discarded pooled textures (`CMAC_DISCARD_ZEROS`, #6271), a replaced
/// alias pool let go (`CMAC_POOL_LET_GO`, #6271) and a present's release kept to its own queue
/// (`CMAC_PRESENT_RELEASE_SCOPED`, #6286). Kept apart so the lists above merge as they are.
const RUNTIME_ONLY_UP8: [&str; 7] = [
    "CMAC_ALIAS_SHARE",
    "CMAC_COMMITTED_RT_PLACED_TEST",
    "CMAC_HEAP_FEED_EARLY",
    "CMAC_DISCARD_ZEROS",
    "CMAC_POOL_LET_GO",
    "CMAC_PRESENT_RELEASE_SCOPED",
    // (Ours, 2026-12-26: how long a present waits for its queue's own waits.)
    "CMAC_PRESENT_WAIT_MS",
];
/// Nor do Kelvaroq's round-8 findings (iamdarshg/kelvaroq, GPL-3.0; ours, 2026-12-12): a card copy's room asked
/// alone (`CMAC_CARD_ROOM_SPLIT`), a page-pool mapping committed in pieces (`CMAC_COMMIT_PIECES`) and placed
/// textures aged in time (`CMAC_PLACED_AGE_IN_TIME`). Memory only, never a pipeline's description; listed so that
/// trying one keeps the manifest (before, it threw it away and the next start prepared every pipeline again).
const RUNTIME_ONLY_KEL8: [&str; 3] = ["CMAC_CARD_ROOM_SPLIT", "CMAC_COMMIT_PIECES", "CMAC_PLACED_AGE_IN_TIME"];
/// Nor do the host's measurements and upload cuts of 2026-12-18 (ours): the count of bytes sent to the copy
/// queue again unchanged (`CMAC_SAME_COUNT`, `crate::sameness`), the per-present trace and its file
/// (`CMAC_FRAME_TRACE`, `crate::frametrace`), a buffer object's upload cut to what changed
/// (`CMAC_OBJECT_SPANS`, `crate::shadow`), the report of a frame that waited for list translation
/// (`CMAC_THIN_HITCH_MS`, `CMAC_THIN_HITCH_STACKS`, `crate::thinhitch`) and when the fed heap's copies go
/// early (`CMAC_FEED_EARLY_LIVE`, `CMAC_FEED_EARLY_KB`, `crate::host::heap_early`). What goes to the copy
/// queue, when, and what is logged, never a pipeline's description; listed so that a timing run with one set
/// keeps the manifest.
const RUNTIME_ONLY_HOST18: [&str; 18] = [
    // (2026-12-18: where `CMAC_CARD_TIMES` writes every kind of work, `crate::cardzones`.)
    "CMAC_CARD_TIMES_FILE",
    // (2026-12-18, build 13d: the file the pipeline bound last is written to, `crate::draw`.
    // A path, so a run with its own file had its own identity: on the rig every start threw
    // the last one's manifest away and described all the pipelines again.)
    "CMAC_LAST_PIPELINE",
    // (2026-12-18: the report of a late game tick, `crate::thinhitch`.)
    "CMAC_TICK_HITCH_MS",
    "CMAC_TICK_HITCH_STACKS",
    "CMAC_PACE_EVEN",
    "CMAC_PACE_EVEN_PCT",
    "CMAC_PREP_SPLIT_MS",
    "CMAC_PSO_PREBIND",
    "CMAC_CONTAINER_INDEX",
    "CMAC_THIN_WRITER_PRIORITY",
    "CMAC_SAME_COUNT",
    // (Its check on the card: `crate::same`, 2026-12-25.)
    "CMAC_SAME_CHECK",
    "CMAC_FRAME_TRACE",
    "CMAC_OBJECT_SPANS",
    "CMAC_THIN_HITCH_MS",
    "CMAC_THIN_HITCH_STACKS",
    "CMAC_FEED_EARLY_LIVE",
    "CMAC_FEED_EARLY_KB",
];
/// Nor do these (ours, 2026-12-19): the file trace (`CMAC_TRACE_FILES`, `cmac_hle` `filetrace`) and add-on
/// data packs turned off (`CMAC_NO_ADDONS`, `cmac_hle` `addon_data`). Which files the title reads and what is
/// logged, never a pipeline's description; listed so that a test run with one set keeps the manifest.
const RUNTIME_ONLY_ADDON_DATA: [&str; 2] = ["CMAC_TRACE_FILES", "CMAC_NO_ADDONS"];
/// Nor do these, the vodka 0.8.0 ports (skuza-oss/vodka, GPL-3.0-or-later, 2026-12-19): the
/// oversized dispatches run in parts (`CMAC_SPLIT_MORE`, 9eaebdc, #4224) and the window the swap
/// chain shows in (`CMAC_TITLE_WINDOW`, 9d732b4, #3996), the driver cache's early looks
/// (`CMAC_DRIVER_CACHE_EARLY_MB`), the
/// texture layout cache (`CMAC_LAYOUT_CACHE`, a389ba2) and the refreshes' reused lists (`CMAC_REFRESH_SCRATCH`,
/// b867175), and the 256-byte AVX2 read of title memory (`CMAC_SAFECOPY_AVX2_256`, 7ce22e1)
/// and the streamed allocator's resting slots (`CMAC_PAGER_SLOT_REST`, c21b51c). How work
/// is recorded, where memory lies and where the picture is shown, never a pipeline's description.
const RUNTIME_ONLY_VODKA081: [&str; 14] = [
    // 2026-12-21. The add-ons the player owns (cmac-hle xstore.rs, vodka's LARP_OWNED): what the store
    // answers, never a pipeline's description.
    "CMAC_OWNED",
    // 2026-12-21. When the constants a table names in the fed heap are taken (vodka c29e142 and
    // 85f9322), and one thread at a time for a pipeline's first set (vodka 42d8d12).
    "CMAC_FRAME_FILLS_AT_CLOSE",
    "CMAC_PSO_FIRST_BIND_LOCK",
    // 2026-12-19. The alias pool's exact-page tiles (`CMAC_ALIAS_EXACT_PAGES`) and its copies'
    // barriers (`CMAC_ALIAS_BARRIERS`, both vodka 0.8.0 613d1d9): where memory lies and how copies
    // are fenced, never a pipeline's description.
    "CMAC_ALIAS_EXACT_PAGES",
    "CMAC_ALIAS_BARRIERS",
    // 2026-12-19. When the driver's mapped shader cache leaves the working set (crate::drivercache,
    // after vodka 0.8.1): the PC's memory, nothing a pipeline is described by.
    "CMAC_DRIVER_CACHE_EARLY_MB",
    "CMAC_SPLIT_MORE",
    // 2026-12-25. The same for the reflections' programs (Darner 299129fc, 8a09eb4d): how a dispatch is executed.
    "CMAC_SPLIT_REFLECTIONS",
    "CMAC_TITLE_WINDOW",
    "CMAC_LAYOUT_CACHE",
    "CMAC_REFRESH_SCRATCH",
    "CMAC_SAFECOPY_AVX2_256",
    "CMAC_PAGER_SLOT_REST",
    // 2026-12-20. Whether compacted ray tracing copies and builds take slabs of their own kind
    // (crate::rt, vodka 0.8.1's LARP_RT_COMPACT_SEGREGATE): where memory lies, nothing a pipeline
    // is described by.
    "CMAC_RT_COMPACT_SEGREGATE",
];
/// Nor does this (vodka 0.8.1's XeSS upscaler, 2026-12-19): the jitter's sign handed to Intel's
/// runtime (`CMAC_XESS_JITTER=negate`, `crate::xess`), a value at each dispatch, never a pipeline's description.
const RUNTIME_ONLY_XESS_SR: [&str; 1] = ["CMAC_XESS_JITTER"];
/// Nor do DLSS Ray Reconstruction's (`crate::rr`, vodka 0.8.1, 2026-12-19; vodka lists its own as
/// runtime-only too): the switch, the runtime's folder, the G-buffer map and probe, the preset and the
/// guides' parts. They choose the upscaler's feature and its own compute pass, never a title pipeline.
const RUNTIME_ONLY_RR: [&str; 13] = [
    "CMAC_RR",
    "CMAC_RR_PATH",
    "CMAC_RR_GBUFFER",
    "CMAC_RR_PROBE",
    "CMAC_RR_PROBE_DIR",
    "CMAC_RR_PRESET",
    "CMAC_RR_FRESH_FRAMES",
    "CMAC_RR_CAMERA",
    "CMAC_RR_TRANSLATION",
    "CMAC_RR_HIT",
    "CMAC_RR_WATER",
    "CMAC_RR_TEST",
    // (A flag of NGX's own feature, 2026-12-22.)
    "CMAC_RR_AUTO_EXPOSURE",
];
/// Nor do DLSS 5 neural rendering's runtime folders (`crate::dlss::nr`, 2026-12-19): where NGX looks
/// for its signed runtime and the openNR one, never a title pipeline. The launcher passes them on
/// every RTX card where they are installed, chosen or not, so F1 can turn DLSS 5 on mid-game.
const RUNTIME_ONLY_NR: [&str; 2] = ["CMAC_NR_PATH", "CMAC_NR_COMPAT_PATH"];
/// Nor do the DirectStorage store's plain zlib switches (vodka 0.8.1's streaming ports, 2026-12-20):
/// what the decoded-result store keeps, never a pipeline; the descriptor heap samplers' secondary bias; how many texture threads read uploads; idle lists' indirect buffers' cap; the tight-card copy reserve; the copy slabs' reuse, bins and budget gate; depth plane twins made at first use.
const RUNTIME_ONLY_STREAM081: [&str; 12] = ["CMAC_FED_DIRECT", "CMAC_RT_TRANSIENT_POOL", "CMAC_LAZY_DEPTH_TWINS", "CMAC_COPY_SLAB_REUSE", "CMAC_COPY_SLAB_BINS", "CMAC_COPY_SLAB_BUDGET", "CMAC_DSTORAGE_STORE_ZLIB", "CMAC_DSTORAGE_ZLIB_CAP_MB", "CMAC_SECONDARY_MIP_BIAS", "CMAC_TEXTURE_THREADS", "CMAC_IDLE_INDIRECT_CAP_MB", "CMAC_COPY_ADMIT_RESERVE_MB"];
/// Nor do the streamed textures' two switches of 2026-12-22 (`crate::mips` `read_levels`, vodka 65c272d;
/// `crate::cardmem` `lower_frames`, vodka 82200c5 and larp-more-better v0.8.1): which levels of a read
/// are detiled, and how many calm frames the streaming pressure waits. Bytes of textures and a count of
/// frames, no shader and nothing a pipeline is described by. Kept apart so the other lists merge as they are.
/// (And which levels are asked for at speed and under an upscaler, `crate::finer`, 2026-12-26.)
const RUNTIME_ONLY_TEX_DETAIL: [&str; 4] = ["CMAC_FULL_READ_REPAIR", "CMAC_STREAM_PRESSURE_CALM", "CMAC_TEXTURES_AT_SPEED", "CMAC_TEXTURES_FOR_SCREEN"];
/// Nor do vodka 0.8.1's CPU hot-path switches (2026-12-20): how a recorder keeps its transient
/// tables (bd4b7c7's `LARP_COMPACT_TRANSIENT_CACHE`, runtime-only there too), never a pipeline.
const RUNTIME_ONLY_CPU081: [&str; 1] = ["CMAC_COMPACT_TRANSIENT_CACHE"];
/// Nor do a DualSense's two trigger switches that F1 and the launcher set since 2026-12-22
/// (`cmac_hle` `gameinput/playstation.rs`): the engine's own pull curve (`CMAC_DS_TRIGGER_PULL`) and how
/// the title's trigger rumble is played (`CMAC_DS_TRIGGER_RUMBLE`, whose `off` is LARP More Better
/// v0.8.1's, 82a3657, GPL-3.0-or-later). What a pad is sent, never a pipeline's description; without
/// this, switching either threw the warm manifest away. Kept apart so the lists above merge as they are.
const RUNTIME_ONLY_PAD_TRIGGERS: [&str; 2] = ["CMAC_DS_TRIGGER_PULL", "CMAC_DS_TRIGGER_RUMBLE"];
/// Nor does this (ours, 2026-12-22, the stutter at the start of play): how long the render phases' fence waits
/// for the pipelines the memory guard kept back (`CMAC_KEPT_BACK_WAIT_S`, `make::kept_back_wait`). When
/// pipelines are made, never how one is described. Nor does the warm-map of the driver's shader cache at
/// that fence (`CMAC_DRIVER_CACHE_WARM`, `crate::drivercache::warm_at_startup`; vodka v0.8.1's
/// `LARP_DRIVER_CACHE_WARM`): a throwaway pipeline of our own, none of the title's.
const RUNTIME_ONLY_START22: [&str; 2] = ["CMAC_KEPT_BACK_WAIT_S", "CMAC_DRIVER_CACHE_WARM"];
/// Nor do the card's time by pass and its file (ours, 2026-12-22; `crate::cardzones::pass`):
/// timestamps on the layer's own lists and a line in the log, never a pipeline's description.
/// Listed so that a measuring run with them set keeps the warm manifest. Kept apart so the lists
/// above merge as they are. With them `CMAC_SHARPEN_DIRECT` (`crate::sharpen`, vodka 94e8ede,
/// 2026-12-22): which texture DLSS writes ahead of the layer's own sharpening pass, a pipeline of
/// the layer's and none of the title's.
const RUNTIME_ONLY_CARD_PASS: [&str; 3] = ["CMAC_CARD_PASS_TIMES", "CMAC_CARD_PASS_TIMES_FILE", "CMAC_SHARPEN_DIRECT"];
/// Nor do the mouse, map key and pad fixes from vodka v0.9.0 (2026-12-22; `cmac_hle`
/// `gameinput/switches.rs`): what the title reads of its input devices, never a pipeline.
const RUNTIME_ONLY_INPUT090: [&str; 5] = [
    "CMAC_MOUSE_RECLAIM",
    "CMAC_WHEEL_REVERSE_DROP",
    "CMAC_MAP_KEY_TAKEBACK",
    "CMAC_DS_STICK_CENTRE",
    "CMAC_DS_RELEASE_RETRY",
];
/// Nor do these, the ports of vodka v0.9.0's small safety changes (skuza-oss/vodka, GPL-3.0-or-later,
/// 2026-12-22): the driver's background work and the line about RTSS (`crate::driverwork`; vodka lists the
/// first runtime-only too), whether Streamline is started with frame generation off (`crate::streamline`,
/// in vodka's list), how many manifests are kept beside this one ([`kept`]) and the clean-up of old files on
/// request (`crate::cache_gc`). None reaches a pipeline's description. Kept apart so the lists above merge.
/// (Ours, 2026-12-26: which cores the driver's background threads run on, `crate::aside`, and which of the
/// title's two programs for the sun's shadows runs, `super::full_sun`: both are made whatever it says; and what
/// takes turns within a run, `crate::turns`.)
const RUNTIME_ONLY_VODKA090_KEEPING: [&str; 12] = [
    "CMAC_ALIAS_SHARE_APART",
    "CMAC_POOL_LIST",
    "CMAC_TURNS",
    "CMAC_TURNS_BLOCK",
    "CMAC_FULL_SUN_SHADOWS",
    "CMAC_D3D12_BG_MODE",
    "CMAC_DRIVER_THREADS_ASIDE",
    "CMAC_RTSS_HINT",
    "CMAC_SL_PRELOAD",
    "CMAC_KEEP_MANIFESTS",
    "CMAC_CACHE_GC",
    "CMAC_CACHE_GC_GRACE_DAYS",
];
/// Nor does the curve of the layer's own sharpening pass (`crate::sharpen`; vodka v0.9.0 34dcd53, 2026-12-22):
/// a pipeline of ours behind the title's upscaler, none of the title's. Kept apart so the lists above merge as
/// they are. (`CMAC_ANISO` and a number in `CMAC_MIP_BIAS` are not here: they are in the static samplers.)
const RUNTIME_ONLY_SHARPEN_PASS: [&str; 1] = ["CMAC_SHARPEN_BRIGHT_LIGHT"];
/// Nor do these (vodka v0.9.0's streamed memory, placed textures and texture reads, 2026-12-22): how much
/// streamed memory stays committed and which stream budget is asked for, when a released texture leaves its
/// address and its slots, and in which order the texture threads read. Memory and when, no pipeline's
/// description. `CMAC_ARENA_KEEP` was missing from these lists.
const RUNTIME_ONLY_PAGER090: [&str; 9] = [
    "CMAC_ARENA_KEEP",
    "CMAC_STREAM_KEEP_COMMIT",
    "CMAC_STREAM_AUTO_HALF",
    "CMAC_PLACED_UNMAP_EVICT",
    "CMAC_PLACED_DROP_EVICT",
    "CMAC_LINGER_TWO_PHASE",
    "CMAC_BUFFER_SEQ_ISOLATE",
    "CMAC_TEXEVENTS_DEFER_BLOCKED",
    "CMAC_TEXEVENTS_WAIT_LOG",
];
/// Nor do DirectStorage's (vodka v0.9.0's streaming ports and ours, `cmac_hle` `modules/dstorage.rs`, 2026-12-22):
/// which read goes next, who holds which lock, which buffers are used again and when the decoded-result
/// store writes, nor when this manifest itself is written ([`InPlay`]). The last four are older and
/// were not in a list, so that a run with one of them threw the warm manifest away.
const RUNTIME_ONLY_DSTORAGE22: [&str; 10] = ["CMAC_WARM_MANIFEST_WAITS", "CMAC_DSTORAGE_BARRIER_PRIO", "CMAC_DSTORAGE_LAND_PROTECT", "CMAC_DSTORAGE_OWN_LOCK", "CMAC_DSTORAGE_SPARES", "CMAC_DSTORAGE_STORE_YIELD", "CMAC_DSTORAGE_STAGING_MB", "CMAC_DSTORAGE_STARVATION_GUARD", "CMAC_DSTORAGE_WAKE", "CMAC_DSTORAGE_WORKERS"];
/// Nor do the engine fixes and guards of vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later; 2026-12-22): how the
/// process and its threads are scheduled (`cmac_hle` `runtime`, `modules/placement.rs`), what a crash report says
/// (`cmac_loader` `crash.rs`), the frame batches' room and recovery, the guards of the title's own code
/// (`apps/cmac` `title_guards.rs`), which uploads of transient pages are left out, how many workers read and
/// when their decoded blocks go back (`cmac_hle` `modules/dstorage/topology.rs`, `reclaim.rs`). Vodka lists ten
/// of these under its own names (review, 2026-12-22: not `LARP_PARACHUTE_GUARD` and `LARP_TITLE_DENOISERS`, and
/// `CMAC_CRASH_DETAIL` is ours). Those three are here for what they do: each changes the title's own code or a
/// report's text, and neither a shader's bytes nor how a pipeline is described, so setting one makes no pipeline
/// again. (The driver's background work, `CMAC_D3D12_BG_MODE`, was in this list too: at the merge it is one
/// switch with one implementation, `crate::driverwork`, and stands in [`RUNTIME_ONLY_VODKA090_KEEPING`] alone.)
const RUNTIME_ONLY_VODKA9_ENGINE: [&str; 12] = [
    "CMAC_DISABLE_ECOQOS",
    "CMAC_PRIORITY_BOOST",
    "CMAC_AUDIO_CORES",
    "CMAC_CRASH_DETAIL",
    "CMAC_FRAME_BATCH_POOL",
    "CMAC_FRAME_BATCH_RECOVERY",
    "CMAC_PARACHUTE_GUARD",
    "CMAC_INSTANCE_LIST_GUARD",
    "CMAC_TITLE_DENOISERS",
    "CMAC_TRANSIENT_SKIP_RETIRED",
    "CMAC_DSTORAGE_TOPOLOGY_V2",
    "CMAC_DSTORAGE_ZLIB_RECLAIM",
];
/// Nor do the guards for five crashes of the title's own code and the places for its sound (`apps/cmac`
/// `title_guards.rs`), and the time a crash gets before the process ends (`cmac_loader` `crash_exit.rs`):
/// none touches a shader's bytes nor how a pipeline is described.
const RUNTIME_ONLY_TITLE_CRASHES: [&str; 12] = [
    "CMAC_TITLE_CRASH_GUARDS",
    "CMAC_SOUND_PLACES",
    "CMAC_CRASH_EXIT_S",
    // (What the title uses although it is gone, and the way of a thing just made: 2026-12-27.)
    "CMAC_GONE_THINGS",
    "CMAC_SCRIPT_NULL",
    "CMAC_STILL_THINGS",
    // (Which of its own ways the title takes without rays; its programs are the same.)
    "CMAC_RT_OFF_SKIP",
    "CMAC_BUFFER_PATIENCE",
    "CMAC_STEADY_CORNERS",
    "CMAC_PHONE_LIGHT",
    // (What the driver is told in play, and which views a bind gives an end.)
    "CMAC_DRIVER_WORK",
    "CMAC_HIT_RECORD_ENDS",
];
/// Nor do the performance panel at the start and the FPS counter (ours, 2026-12-22, `crate::overlay`):
/// painted and drawn by the layer's own programs over the title's picture. With their prefix below, the
/// `CMAC_PANEL_` ones (size, corner, colour, motion): F1 and the launcher set them, and choosing another
/// size of F3's card for the next start threw the warm manifest away. Kept apart so the lists above
/// merge as they are.
const RUNTIME_ONLY_PANELS: [&str; 2] = ["CMAC_PERF_OVERLAY", "CMAC_FPS_COUNTER"];
/// Nor do these (LARP More Better v0.8.1, GPL-3.0-or-later, 82a3657, its small savings in the path
/// of a draw; 2026-12-22): where a list notes the copies it holds (`crate::host` `heldlately`),
/// whether the bind path counts the fed heap's copy it reads (`crate::draw` `held`), and whether a
/// table's constant view asked twice by a list is filled twice (`crate::draw` `constants_once`);
/// how the fed heap's bytes reach their upload memory and which upload memory it is
/// (`crate::heapfeed` `keep`, `fastcopy`); which kept tables and views are found without asking
/// again (`crate::draw` `elide`, `crate::descriptor::stage` `savings`), when a list closes
/// (`crate::draw` `settle`), where a submission's signals stand (`crate::host` `preludesplit`), which textures' second copies are followed (`crate::twingate`) and
/// which memory a texture is read into (`crate::mips` `readpool`); how a view's shape is hashed
/// (`crate::lmbsmall`). The same views of the same bytes; no shader's code and no pipeline's description.
const RUNTIME_ONLY_LMB_DRAW_SMALL: [&str; 25] = [
    // (Ours, 2026-12-28: which of the title's work on a draw the layer does itself,
    // `crate::nativefill`, and how long a buffer's copy is known, `crate::nativefind`.)
    "CMAC_NATIVE",
    "CMAC_NATIVE_TABLES",
    "CMAC_NATIVE_FINDS",
    // (Ours, 2026-12-26: which memory the recording threads share, `crate::lean`.)
    "CMAC_LEAN_BINDS",
    "CMAC_TABLES_AT_FILL",
    "CMAC_TABLES_AT_FILL_CHECK",
    "CMAC_HELD_LATELY_64",
    "CMAC_DRAW_BORROW_FED",
    "CMAC_CONSTANTS_ONCE",
    "CMAC_FEED_KEEP_UPLOAD",
    "CMAC_FEED_MERGE",
    "CMAC_HEAPFEED_FAST_COPY",
    "CMAC_HEAPFEED_FAST_COPY_MIN",
    "CMAC_HEAPFEED_FAST_COPY_THREADS",
    "CMAC_HEAPFEED_FAST_COPY_SPIN_US",
    "CMAC_STAGE_ELIDE",
    "CMAC_OWN_TABLE_CACHE",
    "CMAC_MIPS_READ_POOL",
    "CMAC_TWIN_ASKED_GATE",
    "CMAC_HEAP_PASS_SETTLE",
    "CMAC_PLACED_SRV_CACHE",
    "CMAC_ENTRY_BUSY_DIRECT",
    "CMAC_STAGE_FAST",
    "CMAC_ASYNC_PRELUDE_SPLIT",
    "CMAC_DESC_SHAPE_FAST",
];
/// Nor do those of 2026-12-22 of vodka v0.9.0's draw path (skuza-oss/vodka, GPL-3.0-or-later; crate::draw's
/// `stream.rs`, `hostviews.rs` and `replay.rs`, `crate::descriptor`'s `stripes.rs`): how long the tables' lists and
/// the notes of what a list made readable are kept, how a view's record is read and copied, and which of a list's
/// own views and root arguments are found again; what a look at a staged view's entry gives (`stage/quickmeta.rs`) and
/// where an indirect execution finds what it asks of a pipeline's programs (`crate::indirect`'s `flags.rs`). Vodka
/// lists its own names here too.
const RUNTIME_ONLY_VODKA9_DRAW: [&str; 13] = [
    "CMAC_TRANSIENT_KEEP_ON_STREAM",
    "CMAC_CARRY_STREAM_ISOLATE",
    "CMAC_STAND_PREFETCH",
    "CMAC_DEPTH_READ_STICKY",
    "CMAC_DESCRIPTOR_COARSE_STRIPES",
    "CMAC_DESC_READ_YIELD",
    "CMAC_DESCRIPTOR_SINGLE_PASS",
    "CMAC_COPY_SIMPLE_FAST_WRITE",
    "CMAC_VIEW_CACHE_HOST_KEY",
    "CMAC_BIND_UNIFIED",
    "CMAC_PROMOTED_CONTENT_REPLAY",
    "CMAC_STAGE_QUICK_META",
    "CMAC_PIPELINE_FLAGS",
];
/// Nor do what vodka v0.9.0 has as opt-in experiments (2026-12-22; skuza-oss/vodka `e71f45a`, GPL-3.0-or-later),
/// on here unless `0`, none of them in a pipeline's description: from which length a read of title memory in place
/// goes by the AVX2 routine (`crate::safecopy` `sse2_cutoff`); in how many parts an indirect dispatch in parts runs
/// and whether such dispatches share an argument clamp (`crate::indirect` `adaptive` and `hoist`); what a frame
/// compacts of the prebuilt ray tracing structures and the barriers around their builds (`crate::rt` `compactlimits`
/// and `scoped`); Reflex's markers in pairs (`crate::reflex` `activation`); how a buffer object's bytes reach its
/// copy and which closes send nothing (`crate::shadow` `objdirect` and `unchanged`). Vodka lists its own names in
/// `RUNTIME_ONLY` too.
const RUNTIME_ONLY_VODKA090_EXPERIMENTS: [&str; 8] = [
    "CMAC_SAFECOPY_SSE2_CUTOFF",
    "CMAC_INDIRECT_ADAPTIVE_SPLIT",
    "CMAC_CLAMP_HOIST",
    "CMAC_RT_COMPACT_MOST",
    "CMAC_RT_SCOPED_BARRIERS",
    "CMAC_REFLEX_PAIRED_MARKS",
    "CMAC_OBJECT_DIRECT",
    "CMAC_UNLOCK_SKIP_UNCHANGED",
];
/// The four rows of the third test build (`cmac-hle` `settings::groups`; 2026-12-22): each sets other switches,
/// which count or do not count by their own names.
const RUNTIME_ONLY_TEST_BUILD: [&str; 4] =
    ["CMAC_NEW_SPEED_WORK", "CMAC_NEW_PICTURE_WORK", "CMAC_NEW_STREAMING_WORK", "CMAC_NEWEST_SPEED_WORK"];
/// The title's job workers' sleep and wake, and how many answers a thread keeps (`apps/cmac` `jobsleep`,
/// `crate::shadow`; LARP More Better v0.8.1; 2026-12-22): threads and look-ups, no pipeline's description.
const RUNTIME_ONLY_LMB_JOBS: [&str; 9] = [
    "CMAC_JOB_FUTEX",
    "CMAC_SYSDEP_WAIT_MODE",
    "CMAC_SYSDEP_SPIN_ITERS",
    "CMAC_PHASE_AWARE_SPIN",
    "CMAC_SYSDEP_EXACT_WAKE",
    "CMAC_SYSDEP_LINKED_RECHECK",
    "CMAC_SYSDEP_QUEUE_WAKE",
    "CMAC_SYSDEP_RENDER_PARK",
    "CMAC_LOCK_SHARD",
];
/// Nor do More Better's barriers in fewer calls (v0.8.1; `crate::barriers::groups`, 2026-12-22).
const RUNTIME_ONLY_LMB_BARRIERS: [&str; 4] =
    ["CMAC_COPYBACK_GROUPS", "CMAC_CLAMP_SCOPED", "CMAC_DEEP_BARRIERS", "CMAC_COPY_BATCH_BARRIERS"];
/// Nor does vodka v0.9.0's inline binding (`super::inline_v2`, 2026-12-22). It does make code and pipelines,
/// but none in the place of a pipeline described here: each inline form is a sibling beside the title's own
/// pipeline, which is made as without the switch, under the name it had; the form's code has a folder of its
/// own and its pipeline a blob under its own name. (In vodka the switch is in the identity, because there the
/// inline form replaces the stage's translation.)
const RUNTIME_ONLY_INLINE_BIND: [&str; 3] = ["CMAC_INLINE_COMPUTE_V2", "CMAC_INLINE_GRAPHICS_BIND", "CMAC_INLINE_COMPUTE_BIND"];
/// Nor does the self-tuning (`CMAC_TUNE`, `crate::tune`, 2026-12-23; the learning plan's B5): its siblings are made
/// beside the title's pipelines from published stock ones, under names of their own, and every pipeline described
/// here is made as without it. Its saved choices are never an identity input either (design-b2 §4.12: each new
/// choice would throw the manifest away). Not `CMAC_NVIDIA_NEW_WORK`, which changes stock translations (C2).
/// `CMAC_TUNE_DRAWS` (its pixel programs, §5b): graphics siblings beside the title's, as its compute ones.
const RUNTIME_ONLY_TUNE: [&str; 2] = ["CMAC_TUNE", "CMAC_TUNE_DRAWS"];
/// Nor do those of vodka v0.9.0's Super Resolution beside Ray Reconstruction and of the film on wet roads
/// (2026-12-22): what a frame's upscale records, which DLSS features are held, which textures are let go.
/// Nor the clean-up of purple smoke (`crate::light` `smoke.rs`, 2026-12-25): a pass of ours after the title's own.
const RUNTIME_ONLY_RR_GAPS: [&str; 9] = [
    "CMAC_RR_HOLD_FRAMES",
    "CMAC_RR_MENU_PLAIN",
    "CMAC_DLSS_KEEP_SR",
    "CMAC_RR_PREWARM_SR",
    "CMAC_RR_FREE_GUIDES",
    "CMAC_RR_WET_ROADS",
    "CMAC_DLSS_PRESET_AUTO",
    "CMAC_SHARPEN_TRIM",
    "CMAC_LIGHT_SMOKE_CLEAN",
];
/// Nor do the card memory budget's (vodka v0.9.0's and LARP More Better v0.8.1's card memory as one design,
/// `crate::cardmem`, `crate::mips`; card-memory, 2026-12-22): what a budget of zero means, how much room the
/// target and the copies leave for frame generation and the DLSS features, which look the kept textures go by,
/// whether idle memory is trimmed by age, whether a refused allocation is tried again and whether the title's
/// streaming pool grows. How much memory and when, no pipeline's description.
/// Nor whether nearly empty texture heaps are packed (Darner bfa34126, `crate::mips` `compact.rs`, 2026-12-25):
/// where a texture lies.
const RUNTIME_ONLY_CARD_MEMORY: [&str; 10] = [
    "CMAC_COMPACT_TEXTURES",
    "CMAC_RESIDENCY_AS_WINDOWS",
    "CMAC_BUDGET_ZERO_UNKNOWN",
    "CMAC_FG_HEADROOM",
    "CMAC_FEATURE_RESERVE",
    "CMAC_KEPT_FOLLOW",
    "CMAC_VRAM_TRIM",
    "CMAC_COMMIT_GIVE_BACK",
    "CMAC_STREAM_POOL_RAISE",
    "CMAC_STREAM_POOL_HOLD",
];
/// Nor do the savings in recording the title's ray tracing structure builds (LARP More Better v0.8.1, commit
/// 82a3657, GPL-3.0-or-later, `crates/larp-gpu/src/rt/opt.rs`; `crate::rt` `opt`, 2026-12-22): whether the driver
/// is asked a structure's sizes a second time, where a rebuilt structure's place is looked up, how its
/// description is read from title memory and who remembers that a warning was said. No pipeline's description.
/// Nor whether the positions are still copied beside the native triangles (`rt/native.rs`); those themselves,
/// `CMAC_RT_NVAPI_NATIVE`, are six other pipelines and count.
const RUNTIME_ONLY_RT_NATIVE: [&str; 5] = [
    "CMAC_OPT_RT_PREBUILD_MEMO",
    "CMAC_OPT_RT_KEPT_PLACE",
    "CMAC_OPT_RT_ONE_READ",
    "CMAC_OPT_RT_SAID_LOCAL",
    "CMAC_RT_NVAPI_ELIDE_COPIES",
];
/// Nor do the present's of 2026-12-22 (vodka v0.9.0, `crate::slfg`, `crate::reflex`, `crate::frame`): what
/// Streamline's frame generation is told of a picture, when it is switched off and on again, and when a frame
/// is begun and shown. The title's pictures and their times, never a pipeline's description.
/// (`CMAC_FG_HUDLESS`, the older switch of `crate::hudless`, added in review the same day: since then it also
/// decides a copy for Streamline's frame generation, and is the one to set if that copy is at fault. It was in
/// no list, so setting it changed the identity the prepared pipelines are kept under.)
const RUNTIME_ONLY_PRESENT22: [&str; 13] = [
    "CMAC_FG_HUDLESS",
    "CMAC_SL_HUDLESS",
    "CMAC_SL_PANEL_LAYER",
    "CMAC_SL_REARM",
    "CMAC_REFLEX_SIM_END",
    "CMAC_REFLEX_TIGHT_PRESENT",
    "CMAC_SL_REFLEX_SLEEP",
    "CMAC_SL_REFLEX_LIMIT",
    "CMAC_FRAME_PACING",
    "CMAC_FRAME_CLOCK_KEEP",
    "CMAC_VSYNC_CAPS",
    "CMAC_PRESENT_MAX_INFLIGHT",
    "CMAC_COLOR_FILTER",
];
/// Our own low latency wait before a game tick (`crate::reflex` `own`; 2026-12-24): when a frame is begun.
const RUNTIME_ONLY_TICK_PACE: [&str; 1] = ["CMAC_TICK_PACE"];
/// Whether the swap chain is Streamline's with frame generation off too (`crate::slfg`; 2026-12-24).
const RUNTIME_ONLY_SL_CHAIN: [&str; 1] = ["CMAC_SL_SWAP_CHAIN"];
/// Where the memory lies that the CPU writes and the card copies from (`crate::staging`; 2026-12-24).
const RUNTIME_ONLY_STAGING: [&str; 1] = ["CMAC_STAGING_BAR"];
/// The card's clocks behind menus and black screens (`crate::cardawake`) and a guard of the title's
/// own code (`apps/cmac` `title_guards/node_lock.rs`), both recompdev/tequila's; 2026-12-24.
const RUNTIME_ONLY_TEQUILA06: [&str; 2] = ["CMAC_CARD_AWAKE", "CMAC_NODE_LOCK_PAIR"];
/// 2026-12-24. A smaller card tried on a large one: the rules for memory only. And one whose
/// memory the processor does not map (2026-12-25).
const RUNTIME_ONLY_CARD_LIKE: [&str; 2] = ["CMAC_CARD_LIKE_MB", "CMAC_CARD_NO_BAR"];
/// The switches of the split lighting phase and the recording workers (`apps/cmac`
/// `subrender/schedule.rs`, 2026-12-22): which part of the recording waits for which and when a
/// worker wakes, and no pipeline. The last (ours, the review of the same day): whether a part of
/// the split lighting phase waits for an earlier one to set a shared block.
const RUNTIME_ONLY_LIGHTSPLIT090: [&str; 7] = [
    "CMAC_LIGHT_62EB",
    "CMAC_SUBRENDER_DEFER_WAKE",
    "CMAC_SUBRENDER_SKIP_YIELD",
    "CMAC_SUBRENDER_TARGETED_WAKE",
    "CMAC_SUBRENDER_LATE_PRODUCER",
    "CMAC_SUBRENDER_WAVE_BOOST",
    "CMAC_LIGHT_BLOCK_ORDER",
];
/// Nor do these (vodka v0.9.0, 2026-12-22): on which thread and when card memory no longer used is let go
/// (`crate::releases`), and how title memory's bytes reach the card's copies of them (`crate::heapfeed`,
/// `crate::safecopy`); in which list the copies and barriers go (`host::ahead`, `crate::barriers`); where a
/// pool's textures and buffers lie in its heaps (`crate::poolheap`) and what the card is told to keep
/// (`resource::idle`). Where bytes are and when they move, never how a pipeline is described.
const RUNTIME_ONLY_VODKA090_MEM: &[&str] = &[
    "CMAC_RELEASE_LATER",
    "CMAC_RELEASE_GATE",
    "CMAC_HEAP_SHORT_LOCKS",
    "CMAC_SAFECOPY_COMPACT",
    "CMAC_PRELUDE_UPLOADS",
    "CMAC_COPY_QUEUE_PARALLEL",
    "CMAC_READBACK_COMMON",
    "CMAC_HEAP_SCATTER",
    "CMAC_HEAP_DIRECT",
    // (LARP More Better v0.8.1's, over the one above: `heapfeed::direct::rebar`.)
    "CMAC_REBAR_FED_HEAP",
    "CMAC_HEAPFEED_COALESCE",
    "CMAC_HEAPFEED_SHARD_INFLIGHT",
    "CMAC_HEAPFEED_FAST",
    // (Ours, over that one, and for objects and taken buffers: `crate::same`, 2026-12-25.)
    "CMAC_HEAP_MARK_KIB",
    "CMAC_HEAP_SAME",
    "CMAC_HEAP_SAME_JOIN",
    "CMAC_OBJECT_SAME",
    "CMAC_CARD_PRELUDE",
    "CMAC_TEXTURE_ASYNC_UPLOAD",
    "CMAC_SCOPED_BARRIERS",
    "CMAC_LAYOUT_JOIN",
    "CMAC_ALIAS_FEWEST_APART",
    "CMAC_POOL_PACK",
    "CMAC_UHD_PACK",
    "CMAC_RESIDENCY_IDLE_LOW",
];
/// Nor do vodka 0.9.0's copies outside the shared locks, its write watch and its memory for geometry and
/// small copies (2026-12-22): which lock a copy of bytes is made under (`crate::shadow`, `crate::pieces`),
/// where a guarded read is noted (`crate::watch`), and which heap or slab bytes lie in (`crate::pieces`,
/// `crate::heaps`, `crate::directslab`, `crate::regions`). No shader and no pipeline's description. Kept
/// apart so the lists above merge as they are.
const RUNTIME_ONLY_COPIES090: [&str; 8] = [
    "CMAC_UNLOCK_COPY_OFFLOCK",
    "CMAC_PIECES_READ_IN_PLACE",
    "CMAC_READ_SLOTS",
    "CMAC_FED_DIRECT_PACK",
    "CMAC_GEOMETRY_HEAPS",
    "CMAC_GEOMETRY_CHUNK_MB",
    "CMAC_GEOMETRY_FULLEST_FIRST",
    "CMAC_OWNED_MEMO",
];
/// Nor do these (LARP More Better v0.8.1, GPL-3.0-or-later, 82a3657, its package of host buffers
/// made ahead of need; 2026-12-22): where the host copies of title buffers and two small card
/// buffers get their memory from and when they are made (`crate::copyslab`, `crate::bufahead`,
/// `crate::card_pool`). The same buffers with the same bytes; no shader's code and no pipeline's
/// description.
const RUNTIME_ONLY_MADE_AHEAD: [&str; 11] = [
    "CMAC_COPY_SLABS",
    "CMAC_COPY_SLABS_MB",
    "CMAC_ONE_MAKER",
    "CMAC_BUFFER_AHEAD",
    "CMAC_BUFFER_AHEAD_LEAD_MS",
    "CMAC_BUFFER_AHEAD_FRAME_MB",
    "CMAC_BUFFER_AHEAD_FRAME_N",
    "CMAC_BUFFER_AHEAD_IDLE_MB",
    "CMAC_CARD_POOL",
    "CMAC_BUFFER_AHEAD_TOTAL_MB",
    "CMAC_NEXT_HEAP_AHEAD",
];
/// Nor do the three switches of the guard of the title's vehicle buffer pool (`apps/cmac` `vehfree.rs` and
/// `vehlock.rs`; from LARP More Better v0.8.1, 82a3657, GPL-3.0-or-later; 2026-12-22): three detours of the
/// title's own list code and a lock of ours, no shader and no pipeline. Kept apart so the lists above merge
/// as they are.
const RUNTIME_ONLY_VEH_POOL: [&str; 3] = ["CMAC_VEH_FREELIST_GUARD", "CMAC_VEH_REALLOC_FREE", "CMAC_VEH_LOCK"];
/// Nor do the six switches of a DualSense's PS5 feel, speaker, police radio, rumble hum and Bluetooth
/// haptics (`cmac_hle` `gameinput/haptics/more.rs`; from LARP More Better v0.8.1, 82a3657,
/// GPL-3.0-or-later; 2026-12-22): detours in the title's sound code and what a pad is sent, no shader and
/// no pipeline. Kept apart so the lists above merge as they are.
const RUNTIME_ONLY_PAD_MORE: [&str; 6] = [
    "CMAC_DS_PS5_FEEL",
    "CMAC_DS_SPEAKER",
    "CMAC_DS_SPEAKER_GAIN_DB",
    "CMAC_DS_POLICE_RADIO",
    "CMAC_DS_RUMBLE_HUM",
    "CMAC_DS_BT_HAPTICS",
];
/// Nor does this (2026-12-22): which code runs the title's software occlusion test on the processor, the
/// title's own or ours with AVX-512 (`CMAC_OCCLUSION_AVX512`, `apps/cmac` `recomp.rs`; LARP More Better
/// v0.8.1's `LARP_OCCLUSION_AVX512`, 82a3657, GPL-3.0-or-later). Routines of the title on the processor: no
/// shader and nothing a pipeline is described by. Kept apart so the lists above merge as they are.
const RUNTIME_ONLY_OCCLUSION: [&str; 1] = ["CMAC_OCCLUSION_AVX512"];
/// Nor do the cache packs' two files (ours, 2026-12-22, `crate::cachepack`; the pack's layout from LARP More
/// Better v0.8.1): where the cache is written to as one file when the game ends, and which file a preparation
/// stage reads into the cache. Files beside the cache, no pipeline's description.
const RUNTIME_ONLY_CACHE_PACK: [&str; 2] = ["CMAC_CACHE_PACK_WRITE", "CMAC_CACHE_PACK_READ"];
/// Nor do the three switches of the title's thread-local reads without a call (`cmac_loader`
/// `tls/direct.rs`, LARP More Better v0.8.1, 82a3657, GPL-3.0-or-later; 2026-12-22): which of the title's
/// own instructions read its thread-local block through a call. No pipeline's description.
const RUNTIME_ONLY_TLS_DIRECT: [&str; 3] = ["CMAC_TLS_DIRECT", "CMAC_TLS_ELIDE", "CMAC_TLS_LEGACY_47118ED"];
/// Nor do the list translators' scheduling switches of vodka v0.9.0 (`crate::list`'s `thin` and its
/// `send`, `boost`, `stream`, `demand`, `reserve` and `spin`; 2026-12-22): which thread translates a
/// list when, and when the card is given it, never what a pipeline is made from.
const RUNTIME_ONLY_THIN22: [&str; 15] = [
    "CMAC_THIN_FIRST_GAP",
    "CMAC_THIN_STEAL_SMALLEST",
    "CMAC_THIN_PREFIX_FLUSH",
    "CMAC_THIN_DONATE",
    "CMAC_THIN_PRIORITY_HOLD",
    "CMAC_THIN_TAIL_BOOST",
    "CMAC_THIN_BOOST_CAP_STREAMING",
    "CMAC_THIN_EARLY_LARGE",
    "CMAC_THIN_HYBRID",
    "CMAC_THIN_CAP_16T",
    "CMAC_THIN_ADAPTIVE_SHED",
    "CMAC_THIN_BACKGROUND_MAX",
    "CMAC_THIN_BACKGROUND_PHASE",
    "CMAC_THIN_SPIN_US",
    // (Whose rules they go by, vodka's or ours of 2026-12-20: the review of the port, 2026-12-22.)
    "CMAC_THIN_SCHEDULER",
];
/// Nor do vodka v0.9.0's two of the submission's own (`crate::queue`; 2026-12-22): which thread waits for
/// a submission's lists, and how many submissions go to the card in one call.
const RUNTIME_ONLY_SUBMIT22: [&str; 2] = ["CMAC_SUBMIT_AHEAD_TRANSLATE", "CMAC_QUEUE_COALESCE"];
/// Nor does the queue the swap chain is made on (`CMAC_PRESENT_QUEUE`, `crate::present_queue`; LARP More Better
/// v0.8.1, 82a3657; 2026-12-22): where the pictures of the layer's own frame generation are presented, never a
/// pipeline's description. Kept apart so the lists above merge as they are.
const RUNTIME_ONLY_PRESENT_QUEUE: [&str; 1] = ["CMAC_PRESENT_QUEUE"];
/// Nor does this (2026-12-22): whether the title's ending waits for a save that is still being written
/// (`CMAC_SAVE_DRAIN`, `cmac_hle` `xgamesave.rs`; vodka v0.9.0's `drain_saves`, GPL-3.0-or-later),
/// and whether saves kept under title 00000000 are copied to the title's own folder
/// (`CMAC_ZERO_SAVES`, apps/cmac `run/zero_saves.rs`; vodka v0.9.0, 14ba971 and 76573e1).
const RUNTIME_ONLY_SAVES090: [&str; 2] = ["CMAC_SAVE_DRAIN", "CMAC_ZERO_SAVES"];
/// Nor does this (2026-12-22): room for any output size in the title's back buffer pool
/// (`CMAC_OUTPUT_SIZES`, apps/cmac `output_budget.rs`; vodka v0.9.0, GPL-3.0-or-later).
const RUNTIME_ONLY_OUTPUT_SIZES: [&str; 1] = ["CMAC_OUTPUT_SIZES"];
/// Nor do these (2026-12-22): the Benchmark page's measuring (`crate::overlay` `bench.rs`) and the
/// mods folder of a benchmark run (apps/cmac `mods.rs`; vodka v0.9.0, GPL-3.0-or-later).
const RUNTIME_ONLY_BENCH: [&str; 4] = ["CMAC_BENCH", "CMAC_BENCH_OUT", "CMAC_MODS_DIR", "CMAC_MODS_DIR_ONLY"];
/// Nor do these (2026-12-23): choices of the launcher and F1 that set a number of the title's own
/// (how many people and cars, how far detail is kept, the textures' first mip), a library or its
/// model (DLSS's preset and INT8 file, which frame generation, its unlocker), the window, the pad,
/// the intro or a log's pictures. Each counted here until today, so a change of preset, which moves
/// the first three, had all 88,000 listed pipelines described again and none made: 28 to 86 s, five
/// of six starts on 2026-12-23. (The three screen effects left out of their programs, `CMAC_RT`,
/// the native ray tracing and `CMAC_HDR` stay in: a program or a format follows from them.)
const RUNTIME_ONLY_CHOICES: [&str; 19] = [
    "CMAC_CROWD_DENSITY",
    "CMAC_TRAFFIC_DENSITY",
    "CMAC_DRAW_SCALE",
    "CMAC_TEXTURE_DETAIL",
    "CMAC_AIM_VIGNETTE",
    "CMAC_DLSS_PRESET",
    "CMAC_DLSS_INT8",
    "CMAC_FG_BACKEND",
    "CMAC_MFG_UNLOCKER",
    "CMAC_DISPLAY_MODE",
    "CMAC_NO_TEARING",
    "CMAC_STRETCH",
    "CMAC_ULTRAWIDE",
    "CMAC_ULTRAWIDE_HUD",
    "CMAC_DUALSENSE",
    "CMAC_SKIP_INTRO",
    "CMAC_DSTORAGE_CACHE_GB",
    "CMAC_NO_ADVISOR",
    "CMAC_REC_PICTURES",
];
/// Nor do the shared host lists (`CMAC_CARRIERS`, `crate::host`'s `carrying`; vodka v0.9.0's `LARP_CARRIERS`;
/// 2026-12-22): which host list a title recording goes into, never a pipeline's description.
const RUNTIME_ONLY_CARRIERS: [&str; 5] = [
    "CMAC_CARRIERS",
    "CMAC_CARRIER_SMALL_WORDS",
    "CMAC_CARRIER_MAX_WORDS",
    "CMAC_CARRIER_MAX_SEGMENTS",
    "CMAC_CARRIER_RUN_WORDS",
];
/// Nor do the input port's switches (lane inputa, 2026-12-22, from larp-more-better v0.8.1): the mouse
/// camera's feel and mixed input, read in `cmac_hle`'s input module, never a pipeline.
const RUNTIME_ONLY_INPUT_PORT: [&str; 3] = ["CMAC_MOUSE_PORT", "CMAC_MOUSE_CAMERA_SMOOTH", "CMAC_MIXED_INPUT"];
/// Nor does the switch for the ray tracing build calls' trailing barrier (lane idle-barriers,
/// 2026-12-23; `crate::rt`'s `fold`): which barriers a list records, never a pipeline's description.
/// Its A/B runs (`0`, `named`) keep the warm manifest.
const RUNTIME_ONLY_IDLE_BARRIERS: [&str; 1] = ["CMAC_RT_BARRIER_FOLD"];
/// Nor do the copy boundary's switches (lane idle2-copy, 2026-12-23; `crate::host`'s `copylane`):
/// when the submitting thread polls the copy fence, the order of the copies back, a list's budget
/// copy back, and a measurement. Their off/on runs keep the warm manifest.
const RUNTIME_ONLY_IDLE_COPY: [&str; 4] =
    ["CMAC_AMD_COPY_POLL", "CMAC_AMD_COPYBACK_ORDER", "CMAC_AMD_BUDGET_QUIET", "CMAC_COPY_LATENCY"];
/// Nor do lane idle2-rtbar's (2026-12-23; `crate::rt`'s `join`, `crate::rev4`, `crate::barriers::held`):
/// which barriers a list records around the layer's ray tracing builds and the game's copies on the card,
/// never a pipeline's description. Their off/on pairs keep the warm manifest.
const RUNTIME_ONLY_IDLE2_RTBAR: [&str; 3] = ["CMAC_AMD_RT_JOIN_CALLS", "CMAC_AMD_RT_SCOPED", "CMAC_AMD_COPY_RUNS"];
/// Nor do the idle-2 round's measurements and the device-removed data's mode (merge of the idle-2
/// lanes, 2026-12-23): the submit path's place timer (lane pacing), the extra lists' copy (lane
/// lists), the extra lists themselves, and `CMAC_D3D12_DRED` (a list's markers, the runtime's
/// breadcrumbs and objects' names, never a pipeline's description; the AMD launcher's `hw` and an
/// Extra box's `1` keep the warm manifest). Their off/on pairs keep the warm manifest.
const RUNTIME_ONLY_IDLE2_MEASURE: [&str; 4] =
    ["CMAC_PREP_PLACES", "CMAC_DEBUG_EXTRA_LISTS", "CMAC_DEBUG_EXTRA_LISTS_COPY", "CMAC_D3D12_DRED"];
/// Nor do the cut plan's measurement switches (2026-12-25; `crate::cutdiag`, `crate::twinreaders`): counters and logs, never a
/// pipeline's description. Its diagnostics flight keeps the warm manifest.
const RUNTIME_ONLY_CUT_DIAG: [&str; 2] = ["CMAC_CUT_DIAG", "CMAC_TWIN_READERS"];
/// Nor does the sums' marks by name (cut plan T2 for `CMAC_CARD_TIMES`, 2026-12-25;
/// `crate::cardzones::marks_by_name`): fewer timestamps, never a pipeline's description.
const RUNTIME_ONLY_CUT_TIMER: [&str; 1] = ["CMAC_CARD_TIMES_BY_NAME"];
/// Nor do those with these prefixes.
// Reflex 2 Frame Warp's tuning and its DLL's folder (vodka 0.8.1's `LARP_FRAME_WARP` prefix;
// 2026-12-19): read at the present, no pipeline's description.
const RUNTIME_ONLY_PREFIXES: [&str; 5] = ["CMAC_PRELOAD_", "CMAC_LOG_", "CMAC_FRAME_WARP_", "CMAC_LATEWARP_PATH", "CMAC_PANEL_"];
/// Nor do these folders and files, which say where cmac keeps or finds
/// things outside the title's pipelines: its data, the blobs' folder (which
/// is in the identity as the folder itself), captures, the input script,
/// controls, and the upscaler, frame generation and pad libraries. Moving
/// one, or only quoting it differently, changed the hash and kept no
/// manifest before (the paths themselves are still read by their own code,
/// with its own rules). Not
/// `CMAC_SHADER_REPLACE`, whose replacements a description is made from, nor
/// `CMAC_GAME_DIR`, the title itself.
const PLACES: [&str; 12] = [
    // (Intel's XeSS frame generation DLLs' folder, `crate::xefg`; larp-amd port, 2026-12-10.)
    "CMAC_XESS_PATH",
    "CMAC_DATA_DIR",
    "CMAC_CACHE_DIR",
    "CMAC_CAPTURE",
    "CMAC_INPUT_SCRIPT",
    "CMAC_CONTROLS_INI",
    "CMAC_DLSS_PATH",
    "CMAC_FSR_PATH",
    "CMAC_DITTOSR_PATH",
    "CMAC_STREAMLINE_DIR",
    "CMAC_SDL_PATH",
    "CMAC_MFG_UNLOCKER_DLL",
];

/// `CMAC_WARM_MANIFEST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Verify,
}

/// The words `CMAC_WARM_MANIFEST` takes.
const WORDS: [&str; 9] = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];

/// `CMAC_WARM_MANIFEST`'s mode: on unless an off word or `verify`; a value
/// that is none of [`WORDS`] warns (`cmac_core::switch::word_in`) and is on.
fn parse_mode(value: Option<&OsStr>) -> Mode {
    match cmac_core::switch::word_in("CMAC_WARM_MANIFEST", value, &WORDS) {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("verify") => Mode::Verify,
        _ => Mode::On,
    }
}

/// What `Pending::make` does with a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warm {
    /// Describes and makes it as without a manifest (`blobs::unless_on_disk`).
    Normal,
    /// Passes it over: its blob is on disk under the name the manifest has.
    Skip,
    /// Describes it as without a manifest and checks the name against it.
    Verify,
}

/// What `Pending::make` does with a pipeline made only for its blob
/// (`warming`), given whether the manifest has a name for it (`listed`) and
/// whether a blob of that name is on disk.
pub(crate) fn warm_decision(mode: Mode, warming: bool, listed: bool, on_disk: bool) -> Warm {
    if !warming || !listed || !on_disk {
        return Warm::Normal;
    }
    match mode {
        Mode::Off => Warm::Normal,
        Mode::On => Warm::Skip,
        Mode::Verify => Warm::Verify,
    }
}

/// Pipelines passed over by the manifest, and entries `verify` found wrong.
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static MISMATCHED: AtomicU64 = AtomicU64::new(0);

type Entries = HashMap<[u8; 16], [u8; 16]>;

struct Loaded {
    mode: Mode,
    path: PathBuf,
    identity: [u8; IDENTITY],
    state: Mutex<State>,
}

/// A record of the file: the title pipeline's key and its blob's name.
type Record = ([u8; 16], [u8; 16]);

struct State {
    entries: Entries,
    /// An entry the file has no longer holds (dropped, or under another
    /// name), or a whole write failed: the next save writes the whole file.
    dirty: bool,
    /// The keys of the entries the file lacks, and no other change: in play
    /// they go behind the file's records, or wait ([`InPlay`]).
    added: Vec<[u8; 16]>,
    /// Records went behind the file's since it was written whole: the next
    /// save out of play writes it whole again, in its sorted order.
    tail: bool,
    /// When the last write failed, until one went through. It is tried again
    /// at the next save, but for [`RETRY_AFTER`] no save is asked for on its
    /// account ([`unsaved`]): a folder that cannot be written is not tried
    /// every 20 s for a whole run.
    failed: Option<Instant>,
}

/// How long after a failed write the manifest asks for no save by itself.
const RETRY_AFTER: Duration = Duration::from_secs(300);

/// What a save writes ([`State::take_changes`]).
#[cfg_attr(test, derive(Debug, PartialEq))]
enum Save {
    /// The whole file, of these entries.
    Whole(Vec<Record>),
    /// These records, behind the file's.
    Append(Vec<Record>),
}

impl State {
    fn new(entries: Entries) -> Self {
        Self { entries, dirty: false, added: Vec::new(), tail: false, failed: None }
    }

    /// What was noted changed the entry of `key`: whether it is `added` (the
    /// key had none), or an entry of the file is wrong now.
    fn changed(&mut self, key: [u8; 16], added: bool) {
        if added {
            self.added.push(key);
        } else {
            self.dirty = true;
        }
    }

    /// Every entry for a whole file, which then is as the entries are.
    fn take_whole(&mut self) -> Vec<Record> {
        self.dirty = false;
        self.added = Vec::new();
        self.entries.iter().map(|(k, v)| (*k, *v)).collect()
    }

    /// What to write now, if anything; `in_play` while the world is on
    /// screen, `None` before it and at the end. An entry that no longer holds
    /// has the whole file written whenever it is, as the pipeline would be
    /// passed over for it. New entries alone do so only out of play, or with
    /// [`InPlay::Whole`]; in play they are appended ([`InPlay::Append`]) or
    /// stay ([`InPlay::Wait`]).
    fn take_changes(&mut self, in_play: Option<InPlay>) -> Option<Save> {
        let whole = self.dirty
            || match in_play {
                None => !self.added.is_empty() || self.tail,
                Some(InPlay::Whole) => !self.added.is_empty(),
                Some(InPlay::Append | InPlay::Wait) => false,
            };
        if whole {
            return Some(Save::Whole(self.take_whole()));
        }
        if in_play != Some(InPlay::Append) || self.added.is_empty() {
            return None;
        }
        // Without `dirty` every key noted as new still has the entry it was
        // noted with.
        let keys = std::mem::take(&mut self.added);
        Some(Save::Append(keys.iter().filter_map(|key| self.entries.get(key).map(|name| (*key, *name))).collect()))
    }

    /// A save went through: records behind the file's (`tail`), or the whole
    /// file.
    fn wrote(&mut self, tail: bool) {
        self.tail = tail;
        self.failed = None;
    }

    /// Whether something waits at `now` that no other reason for a save
    /// tells of ([`unsaved`]).
    fn unsaved(&self, now: Instant) -> bool {
        (self.dirty || !self.added.is_empty())
            && self.failed.is_none_or(|at| now.saturating_duration_since(at) >= RETRY_AFTER)
    }
}

/// `CMAC_WARM_MANIFEST_WAITS` (ours, 2026-12-22): what a save does with the
/// manifest's new entries while the world is on screen. Before, each such
/// save wrote the whole file and had the disk flush it (2.7 MB for 84,800
/// pipelines), for one pipeline or two, on the disk the title's reads come
/// from (thirteen times in a drive of fifteen minutes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InPlay {
    /// `0`, `off`, `false` or `no`: the whole file at every save, as before.
    Whole,
    /// Unset or anything else: the new records alone go behind the file's
    /// ([`append_records`]), 32 bytes each and not flushed, at most every
    /// 20 s (`super::blobs::save_soon`, which a new entry alone now asks
    /// for). A run that is ended at any moment, by whatever, keeps the file
    /// and every entry that was written; only the entries of its last 20 s
    /// can be missing. Out of play the file is written whole as before: at
    /// the start screen (so that a run which began without this build's file
    /// has it before the world appears) and at the end.
    Append,
    /// `end`: they wait for the end of play, as this switch was first handed
    /// in on 2026-12-22. Then a run that does not end by `end_title` (a
    /// crash, a kill, Windows shutting down, a power cut) leaves none of its
    /// new entries, and one that began without this build's file leaves no
    /// file: each of those pipelines is described again at every start
    /// (found on disk by its name, [`warm_decision`]; not compiled) until a
    /// run ends in the ordinary way.
    Wait,
}

fn in_play() -> InPlay {
    static MODE: OnceLock<InPlay> = OnceLock::new();
    *MODE.get_or_init(|| in_play_for(std::env::var("CMAC_WARM_MANIFEST_WAITS").ok().as_deref()))
}

fn in_play_for(value: Option<&str>) -> InPlay {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => InPlay::Whole,
        Some("end") => InPlay::Wait,
        _ => InPlay::Append,
    }
}

static MANIFEST: OnceLock<Loaded> = OnceLock::new();
/// One save at a time, in the order their contents were taken.
static FLUSHING: Mutex<()> = Mutex::new(());

fn state(loaded: &Loaded) -> std::sync::MutexGuard<'_, State> {
    loaded.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the manifest of this build, if it is on (`make::listed`, before
/// the listed pipelines are queued; until then every pipeline is made as
/// without one). Hashes the executable, on the calling thread.
pub(crate) fn load() {
    if MANIFEST.get().is_some() {
        return;
    }
    let mode = parse_mode(std::env::var_os("CMAC_WARM_MANIFEST").as_deref());
    if mode == Mode::Off {
        tracing::info!("pipeline warm manifest: off (CMAC_WARM_MANIFEST)");
        return;
    }
    let Some(dir) = super::blobs::entries_dir() else {
        tracing::debug!("pipeline warm manifest: off, the pipelines' blobs are not kept on disk");
        return;
    };
    let began = std::time::Instant::now();
    let Some(identity) = identity_now(dir) else { return };
    let path = dir.join(FILE);
    let read = std::fs::read(&path);
    let (entries, found) = match &read {
        Ok(bytes) => match decode(bytes, &identity) {
            Some(entries) => (entries, OURS),
            None => (Entries::new(), STALE),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Entries::new(), "none"),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
            (Entries::new(), "unreadable")
        }
    };
    // 2026-12-22. Another's manifest is kept before it is written over, and this identity's own is
    // taken back if it was kept ([`kept`]); the next save writes it under the name the launcher reads.
    let most = kept::most_for(std::env::var("CMAC_KEEP_MANIFESTS").ok().as_deref());
    let back = if found == OURS { None } else { kept::exchange(dir, read.as_deref().ok(), &identity, most) };
    drop(read);
    let dirty = back.is_some();
    let entries = back.unwrap_or(entries);
    tracing::info!(CMAC_KEEP_MANIFESTS = most, taken_back = dirty, file = found, "pipeline warm manifest: kept ones");
    tracing::info!(
        in_play = ?in_play(),
        "pipeline warm manifest: new entries while the world is on screen (CMAC_WARM_MANIFEST_WAITS: unset appended \
         behind the file's, 0 the whole file at every save, end kept back until the end of play)"
    );
    let count = entries.len();
    // (Merged 2026-12-22. A manifest taken back is a change of the file under its name, not an addition
    // alone: it is written whole at the next save, in play too.)
    let loaded = Loaded { mode, path, identity, state: Mutex::new(State { dirty, ..State::new(entries) }) };
    if MANIFEST.set(loaded).is_err() {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    if count > 0 {
        tracing::info!(entries = count, ?mode, ms, "pipeline warm manifest: loaded, pipelines with a blob on disk are passed over undescribed");
    } else if found == STALE {
        // Every pipeline is then described again (a minute or more): say
        // so where a release build's log shows it.
        tracing::info!(
            ?mode,
            ms,
            "pipeline warm manifest: made under another build, driver or another setting a pipeline depends on; not used, written anew"
        );
    } else {
        tracing::debug!(file = found, ?mode, ms, "pipeline warm manifest: no entries");
    }
}

/// The mode of a loaded manifest; [`Mode::Off`] without one.
pub(crate) fn mode() -> Mode {
    MANIFEST.get().map_or(Mode::Off, |loaded| loaded.mode)
}

/// The blob's name the manifest has for the title pipeline with `key`.
pub(crate) fn expected(key: super::PipelineKey) -> Option<String> {
    let loaded = MANIFEST.get()?;
    let name = *state(loaded).entries.get(&key.0)?;
    Some(to_hex(&name))
}

/// The title pipeline with `key` was made, loaded or passed over under the
/// blob's name `name` (`blobs::take_last_name`). A key or name that is not
/// 32 lower-case hex digits is not kept. A name that holds this run's own
/// static sampler places (`run_own`, `super::samplers::take_run_own`) is not
/// kept either, and drops the key's entry: a later run never reads that blob,
/// and would pass the pipeline over for an older one of another name.
pub(crate) fn note(key: super::PipelineKey, name: Option<String>, run_own: bool) {
    // 2026-12-15: identify entries deliberately excluded from the next load.
    if crate::rev3::trace() {
        tracing::info!(pipeline = %key, blob = name.as_deref().unwrap_or("-"), run_own,
            "pipeline cache event: described");
    }
    let Some(loaded) = MANIFEST.get() else { return };
    note_in(loaded, key.0, name.as_deref(), run_own);
}

/// [`note`] in `loaded`.
fn note_in(loaded: &Loaded, key: [u8; 16], name: Option<&str>, run_own: bool) {
    let mut state = state(loaded);
    let added = !state.entries.contains_key(&key);
    if described_into_bytes(&mut state.entries, key, name, run_own) {
        state.changed(key, added);
    }
}

/// [`note`] in `entries`; whether that changed them.
#[cfg_attr(not(test), allow(dead_code))]
fn described_into(entries: &mut Entries, key: &str, name: Option<&str>, run_own: bool) -> bool {
    let Some(key) = hex16(key) else { return false };
    described_into_bytes(entries, key, name, run_own)
}

fn described_into_bytes(entries: &mut Entries, key: [u8; 16], name: Option<&str>, run_own: bool) -> bool {
    if run_own {
        return entries.remove(&key).is_some();
    }
    let Some(name) = name.and_then(hex16) else { return false };
    entries.insert(key, name) != Some(name)
}

/// Puts `key`'s `name` in `entries`; whether that changed them.
#[cfg(test)]
fn note_into(entries: &mut Entries, key: &str, name: &str) -> bool {
    let (Some(key), Some(name)) = (hex16(key), hex16(name)) else { return false };
    entries.insert(key, name) != Some(name)
}

/// Drops the entry of the title pipeline with `key`.
pub(crate) fn forget(key: super::PipelineKey) {
    let Some(loaded) = MANIFEST.get() else { return };
    let mut state = state(loaded);
    if state.entries.remove(&key.0).is_some() {
        state.dirty = true;
    }
}

/// `verify`: whether the name the pipeline with `key` was described under
/// (`actual`) is the one the manifest has; a mismatch is counted and said.
pub(crate) fn verified(key: super::PipelineKey, expected: &str, actual: Option<&str>) -> bool {
    if actual == Some(expected) {
        return true;
    }
    let n = MISMATCHED.fetch_add(1, Ordering::Relaxed);
    if n < 16 {
        tracing::warn!(
            pipeline = %key,
            expected,
            actual = actual.unwrap_or("none"),
            "pipeline warm manifest: an entry names another blob than the pipeline's (CMAC_WARM_MANIFEST=verify), it is replaced"
        );
    }
    false
}

/// What a save wrote ([`flush`]): how many entries the manifest holds, and
/// how many of them went behind the file's records (`None`: the whole file).
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(crate) struct Saved {
    pub(crate) entries: usize,
    pub(crate) appended: Option<usize>,
}

/// Writes the manifest if it changed (`blobs::save_created`): what was
/// written, `None` without a manifest or a change. A failed write
/// is tried again at the next save. `playing`: a save while the world is on
/// screen, when new entries are not worth the whole file ([`InPlay`]).
pub(crate) fn flush(playing: bool) -> Option<io::Result<Saved>> {
    let loaded = MANIFEST.get()?;
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    save(loaded, playing.then(in_play))
}

/// Whether the manifest has something to write that nothing else asks a save
/// for (`blobs::save_soon`, once a second from the host's sweep, so the
/// entries are not waited for: a save that holds them is under way). Only
/// with [`InPlay::Append`]: the other two save when they did before.
/// A pipeline loaded from its blob in play is such an entry (nothing is
/// compiled, written or listed for it), and so is every entry of a run that
/// began without this build's file and found all its blobs on disk.
pub(crate) fn unsaved() -> bool {
    let Some(loaded) = MANIFEST.get() else { return false };
    if in_play() != InPlay::Append {
        return false;
    }
    let now = Instant::now();
    match loaded.state.try_lock() {
        Ok(state) => state.unsaved(now),
        Err(TryLockError::Poisoned(e)) => e.into_inner().unsaved(now),
        Err(TryLockError::WouldBlock) => false,
    }
}

/// [`flush`] of `loaded` (one at a time, [`FLUSHING`]); `in_play` as
/// [`State::take_changes`] takes it.
fn save(loaded: &Loaded, in_play: Option<InPlay>) -> Option<io::Result<Saved>> {
    let (change, entries) = {
        let mut state = state(loaded);
        let change = state.take_changes(in_play)?;
        (change, state.entries.len())
    };
    let whole = match change {
        Save::Whole(whole) => whole,
        Save::Append(records) => match append_records(&loaded.path, &loaded.identity, &records) {
            Ok(true) => {
                state(loaded).wrote(true);
                tracing::debug!(entries, appended = records.len(), "pipeline warm manifest: new entries appended");
                return Some(Ok(Saved { entries, appended: Some(records.len()) }));
            }
            // No file of this build's to go behind (none yet, another
            // build's, or taken away since): the whole one, this once, after
            // which there is one. A run that began without the file has it
            // written at the start screen, unless the world came before the
            // first save there.
            Ok(false) => state(loaded).take_whole(),
            Err(e) => {
                // What went in of them, if anything, is written again behind
                // it: a second record of a key is the same entry.
                let mut state = state(loaded);
                state.added.extend(records.iter().map(|(key, _)| *key));
                state.failed = Some(Instant::now());
                return Some(Err(e));
            }
        },
    };
    let entries = whole.len();
    let bytes = encode(&loaded.identity, whole);
    match write_whole(&loaded.path, &bytes) {
        Ok(()) => {
            state(loaded).wrote(false);
            tracing::debug!(
                entries,
                skipped = SKIPPED.load(Ordering::Relaxed),
                mismatched = MISMATCHED.load(Ordering::Relaxed),
                "pipeline warm manifest: written"
            );
            Some(Ok(Saved { entries, appended: None }))
        }
        Err(e) => {
            let mut state = state(loaded);
            state.dirty = true;
            state.failed = Some(Instant::now());
            Some(Err(e))
        }
    }
}

/// What this manifest and the kept ones know of the pipelines' files, for a
/// clean-up at the end of a preparation (`crate::cache_gc`; 2026-12-22).
pub(crate) fn known() -> Result<crate::cache_gc::Known, &'static str> {
    let loaded = MANIFEST.get().ok_or("this run has no warm manifest")?;
    let dir = loaded.path.parent().ok_or("the warm manifest has no folder")?;
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let current = state(loaded).entries.values().copied().collect();
    kept::known(dir, current)
}

/// The clean-up went through `known` and `left` those of its names with a file.
pub(crate) fn cleaned(known: &crate::cache_gc::Known, left: &[crate::cache_gc::Name]) {
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    if let Err(why) = kept::cleaned(known, left) {
        tracing::warn!("pipeline warm manifest: the names of old pipelines are not written, {why}");
    }
}

/// The file's entries, if it is a manifest of `identity`.
fn decode(bytes: &[u8], identity: &[u8; IDENTITY]) -> Option<Entries> {
    if bytes.len() < HEADER || &bytes[..MAGIC.len()] != MAGIC || bytes[MAGIC.len()..HEADER] != identity[..] {
        return None;
    }
    let mut entries = Entries::new();
    // `chunks_exact` leaves a torn last record out.
    for record in bytes[HEADER..].chunks_exact(RECORD) {
        // Zeros are what a power cut can leave where records were appended
        // and the disk never had them ([`append_records`]): no entry.
        if record == [0; RECORD] {
            continue;
        }
        let (key, name) = record.split_at(16);
        if let (Ok(key), Ok(name)) = (key.try_into(), name.try_into()) {
            entries.insert(key, name);
        }
    }
    Some(entries)
}

/// Puts `records` behind those of the manifest at `path`, in one write;
/// `false`, and nothing written, if that is no manifest of `identity` (no
/// file, a shorter one, another build's). The file is opened by its name
/// each time, so that one written whole since ([`write_whole`]'s rename) is
/// the one that grows.
///
/// A torn last record, which a run ended in the middle of this leaves, is cut
/// off first: the records behind it would otherwise all be read out of step.
/// Ended at any byte, the file is therefore the one before and the whole
/// records that went in ([`decode`] leaves the torn one out), which is what
/// makes this safe without the temporary name. Not flushed to the disk: that
/// is the cost this is here to avoid, and what the system holds of a file is
/// not lost with the process, only with the power; then the records are
/// missing, torn, or zeros, and [`decode`] reads the file without them.
fn append_records(path: &Path, identity: &[u8; IDENTITY], records: &[Record]) -> io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match std::fs::OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut head = [0u8; HEADER];
    match file.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(e),
    }
    if &head[..MAGIC.len()] != MAGIC || head[MAGIC.len()..] != identity[..] {
        return Ok(false);
    }
    let len = file.metadata()?.len();
    // (Shorter than the header it was just read with: cut by somebody else.)
    let Some(records_len) = len.checked_sub(HEADER as u64) else { return Ok(false) };
    let whole = len - records_len % RECORD as u64;
    if whole != len {
        file.set_len(whole)?;
    }
    file.seek(SeekFrom::Start(whole))?;
    let mut bytes = Vec::with_capacity(records.len() * RECORD);
    for (key, name) in records {
        bytes.extend_from_slice(key);
        bytes.extend_from_slice(name);
    }
    file.write_all(&bytes)?;
    Ok(true)
}

/// The file of `entries` (in sorted order, so that one content is one file).
fn encode(identity: &[u8; IDENTITY], mut entries: Vec<([u8; 16], [u8; 16])>) -> Vec<u8> {
    entries.sort_unstable();
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * RECORD);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(identity);
    for (key, name) in entries {
        bytes.extend_from_slice(&key);
        bytes.extend_from_slice(&name);
    }
    bytes
}

/// Writes `bytes` to a temporary name beside `path`, renamed over it when
/// whole: the file under `path` is always a whole one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_file_name(format!("warm-manifest-v1.{}.tmp", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_data()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// 32 lower-case hex digits as 16 bytes; `None` for anything else.
fn hex16(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

fn to_hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// What a blob's name follows from, beyond the title pipeline's key.
#[derive(Clone)]
struct Parts {
    /// The blobs' folder (adapter, driver and PIX mode, or vkd3d-proton's host).
    dir: Vec<u8>,
    /// The executable's hash: the translator, the host's description of a
    /// pipeline and every other compiled part.
    exe: [u8; 32],
    /// The translation's settings ([`translation_settings`]); its sources
    /// are in [`Parts::exe`].
    translation: [u8; 32],
    diagnostics: bool,
    /// The shader replacements (`crate::shader_replace::identity`).
    replacements: [u8; 32],
    /// The NVIDIA driver's version and whether the GPU is a Blackwell
    /// (they choose a replacement's variant).
    driver: Option<u32>,
    blackwell: bool,
    /// What the static samplers' places in a name are this run
    /// (`super::samplers::identity`): the list's, as many of them as were
    /// placed, or unordered.
    samplers: Vec<u8>,
    /// The loaded D3D12 runtime's modules: path, size and time.
    modules: [Vec<u8>; 2],
    /// The `CMAC_` and `VKD3D_` variables that may change a description.
    env: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Parts {
    fn identity(&self) -> [u8; IDENTITY] {
        let mut hash = blake3::Hasher::new();
        let mut part = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(VERSION);
        part(&self.dir);
        part(&self.exe);
        part(&self.translation);
        part(&[u8::from(self.diagnostics)]);
        part(&self.replacements);
        let mut driver = vec![u8::from(self.driver.is_some())];
        driver.extend_from_slice(&self.driver.unwrap_or(0).to_le_bytes());
        driver.push(u8::from(self.blackwell));
        part(&driver);
        part(&self.samplers);
        for module in &self.modules {
            part(module);
        }
        part(&(self.env.len() as u64).to_le_bytes());
        for (key, value) in &self.env {
            part(key);
            part(value);
        }
        *hash.finalize().as_bytes()
    }
}

/// This run's identity, `None` (no manifest) if the executable cannot be read.
fn identity_now(dir: &Path) -> Option<[u8; IDENTITY]> {
    let exe = match exe_hash() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::warn!(error = %e, "pipeline warm manifest: off, the executable cannot be read");
            return None;
        }
    };
    let host = crate::host::host();
    let parts = Parts {
        dir: dir.as_os_str().as_encoded_bytes().to_vec(),
        exe,
        translation: translation_settings(),
        diagnostics: cfg!(feature = "diagnostics"),
        // (2026-12-22: and whether the native ray tracing triangles run, `crate::rt::native`.)
        replacements: crate::rt::native::marked(crate::shader_replace::identity()),
        driver: host.and_then(|h| h.nvidia_driver_version()),
        blackwell: host.is_some_and(|h| h.is_nvidia_blackwell()),
        // After the host is made: its device primes the samplers.
        samplers: super::samplers::identity(),
        modules: [module("d3d12.dll"), module("D3D12Core.dll")],
        env: blob_env(std::env::vars_os()),
    };
    Some(parts.identity())
}

/// The settings a translation runs with, as the shader cache's identity
/// takes them in: `build` in `crate::shader_cache` hashes the translator's
/// sources (`cmac_shader::sources`), its own source,
/// the loop limit (`cmac_shader::emit::loop_limit`), the view heap's null
/// slot (`view_heap_limit`) and the end of the title's slots there
/// (`view_title_limit`), whether the host runs waves of 32
/// (`host_uses_wave32`), the host's float lowering mode
/// (`host_float_bits`), whether the host is NVIDIA's (`host_nvidia`),
/// every switch a translation reads
/// (`cmac_shader::SWITCHES`) and the clean-up passes (`shader_opt`). This
/// hashes the same settings, by the same accessors, the switches by name
/// whatever their prefix, so none is left to [`blob_env`]; the sources, that
/// file are in the executable's hash
/// ([`Parts::exe`]). Not `build`'s hash itself: that file is left as it is.
/// An input added to `build` is to be added here.
fn translation_settings() -> [u8; 32] {
    translation_settings_for(cmac_shader::emit::host_float_bits())
}

/// [`translation_settings`], with the host's float bits given so a test can
/// prove they change the identity.
fn translation_settings_for(float_bits: u32) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&cmac_shader::emit::loop_limit().to_le_bytes());
    // The view heap's limits follow from the host's regions, known once
    // they are probed (as the shader cache's identity probes them).
    crate::descriptor::host::probe_view_limit();
    hash.update(&cmac_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&cmac_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(cmac_shader::emit::host_uses_wave32())]);
    // `CMAC_HOST_FLOAT`: the shader cache hashes it, so a warm entry made
    // under another mode must not be reused.
    hash.update(&float_bits.to_le_bytes());
    hash.update(&[u8::from(cmac_shader::emit::host_nvidia())]);
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #5437 (2de369b2, Imontlaji): console pixel-shader waterfall loops kept on Windows AMD RDNA 1 (2026-12-11, round 5 upstream sync).
    if cmac_shader::emit::ps_keep_waterfall_enabled() {
        hash.update(b"ps_keep_waterfall");
    }
    hash.update(&cmac_shader::emit::shader_opt().to_le_bytes());
    // 2026-12-23. The split joins as this host takes them: their default follows the AMD card's
    // family, not only `CMAC_AMD_SPLIT_JOINS` (hashed below). Nothing where they are off, so an
    // NVIDIA host's identity does not move for it.
    if cmac_shader::emit::amd_split_joins_enabled() {
        hash.update(b"amd_split_joins");
    }
    hash.update(&(cmac_shader::SWITCHES.len() as u64).to_le_bytes());
    for name in cmac_shader::SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match std::env::var_os(name) {
            Some(value) => {
                let value = value.as_encoded_bytes();
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    // 2026-12-18. And the other translator while `CMAC_SHADER_TRANSLATOR` names it, as
    // `build` takes it in (`crate::vodka077::key`: its sources and its settings as it runs,
    // its own `LARP_*` switches among them, which [`blob_env`] does not see). Nothing while
    // it does not: the identity is then the one it was.
    if crate::vodka077::on() {
        hash.update(b"translator vodka077");
        hash.update(&crate::vodka077::key());
    }
    // 2026-12-22. And the four programs' form for reflections at the screen's resolution while it
    // is asked for (`crate::shader_cache::ask_full_res_reflections`): the shader cache has it in
    // those programs' own keys. Nothing while it is not, and nothing where it changes no
    // translation of this run ([`full_res_in_identity`]).
    if full_res_in_identity() {
        hash.update(b"full-resolution reflections");
    }
    // 2026-12-22. And LMB's, likewise (`crate::lmb081::key`).
    if crate::lmb081::on() {
        hash.update(b"translator lmb081");
        hash.update(crate::lmb081::key());
        // 2026-12-24. And which programs are its own beside vodka 0.7.7's.
        if let Some(list) = crate::lmb081::list_digest() {
            hash.update(b"these programs alone");
            hash.update(&list);
        }
    }
    // 2026-12-22. And an AMD card's second try with 32-lane forms while it is armed
    // (`CMAC_WAVE32_RETRY`), as `build` takes it in. Nothing where it is not (every NVIDIA card).
    if let Some(retry) = cmac_shader::emit::wave32_retry_key() {
        hash.update(b"wave32_retry:");
        hash.update(&retry);
    }
    // 2026-12-23. And the translator's code that only an AMD host runs, likewise.
    if let Some(amd) = cmac_shader::emit::amd_code_key() {
        hash.update(b"amd host code:");
        hash.update(amd);
    }
    // cmac-key:sibling-begin
    // cmac-key:new-work-begin lds-trim
    // 2026-12-23. And the learning work's all-program part on another card while it is on, as
    // `build` takes it in. Nothing while it is off (every NVIDIA card until a tester turns it on).
    if let Some(nv) = cmac_shader::emit::nv_new_work_key() {
        hash.update(b"nv new work:");
        hash.update(&nv);
    }
    // cmac-key:new-work-end
    // cmac-key:new-work-begin vote-fold
    // 2026-12-23. And an AMD card's wave-vote fold while it is armed (`CMAC_VOTE_FOLD`), as
    // `build` takes it in. Nothing where it is not (every NVIDIA card, and AMD with it off).
    if let Some(fold) = cmac_shader::emit::vote_fold_key() {
        hash.update(b"vote fold:");
        hash.update(&fold);
    }
    // cmac-key:new-work-end
    // cmac-key:sibling-end
    *hash.finalize().as_bytes()
}

/// Whether the form asked for with `crate::shader_cache::ask_full_res_reflections` is part of
/// the identity (review, 2026-12-22): only where it changes a translation of this run. Under
/// vodka 0.7.7's translator it changes none: that translator has the four programs fitted always
/// and reads no such flag. One of the four that has a replacement is translated by this tree's
/// own translator again (`crate::vodka077::translates`), and then it counts. Before this, the
/// first start with Beer RR on, which asks, read no warm manifest under that translator and
/// described every pipeline again, though not one blob had another name.
fn full_res_in_identity() -> bool {
    full_res_changes_a_translation(cmac_shader::emit::full_res_reflections(), crate::vodka077::on(), |program| {
        let hash = format!("{program:016x}");
        ["vertex", "pixel", "compute", "mesh"].iter().any(|stage| crate::shader_replace::has(&hash, stage))
    })
}

/// [`full_res_in_identity`]'s rule: `asked`, and this tree's translator has one of the four
/// programs (all of them without `vodka`, else those `replaced`).
fn full_res_changes_a_translation(asked: bool, vodka: bool, replaced: impl Fn(u64) -> bool) -> bool {
    asked && (!vodka || cmac_shader::emit::FULL_RES.iter().any(|&program| replaced(program)))
}

fn exe_hash() -> io::Result<[u8; 32]> {
    let file = File::open(std::env::current_exe()?)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(*hash.finalize().as_bytes())
}

/// The loaded module `name`: its path and the bytes of its file, or that it
/// is not loaded.
fn module(name: &str) -> Vec<u8> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    const ROOM: usize = 32_768;
    let mut out = name.as_bytes().to_vec();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        out.extend_from_slice(b": not loaded");
        return out;
    }
    let mut path = vec![0u16; ROOM];
    // SAFETY: a module's handle and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(handle, path.as_mut_ptr(), ROOM as u32) } as usize;
    // The whole buffer: a path cut short.
    let Some(path) = path.get(..length).filter(|p| !p.is_empty() && p.len() < ROOM) else {
        out.extend_from_slice(b": no path");
        return out;
    };
    let path = PathBuf::from(OsString::from_wide(path));
    out.extend_from_slice(b": ");
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    match module_bytes(&path) {
        Ok(identity) => {
            out.push(1);
            out.extend_from_slice(&identity);
        }
        Err(e) => {
            out.push(0);
            out.extend_from_slice(format!(" unreadable {:?}", e.kind()).as_bytes());
        }
    }
    out
}

/// The bytes of the file at `path`, hashed: a replaced module changes this
/// even when its size and modification time are put back.
fn module_bytes(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(&mut file)?;
    Ok(*hash.finalize().as_bytes())
}

/// Whether the variable `key` may change what a pipeline is described as.
fn affects_blobs(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    (key.starts_with("CMAC_") || key.starts_with("VKD3D_"))
        && !RUNTIME_ONLY.contains(&key.as_str())
        // (The vodka round-3 switches, 2026-12-11.)
        && !RUNTIME_ONLY_VODKA_ROUND3.contains(&key.as_str())
        // (Where threads run, MiniXS c057e8c, 2026-12-11.)
        && !RUNTIME_ONLY_MINIXS_213.contains(&key.as_str())
        // (The blob writer's queue bound, which the launcher's preload passes set; round 5, 2026-12-11.)
        && !RUNTIME_ONLY_ROUND5.contains(&key.as_str())
        // (The vodka round-5 switches, 2026-12-11.)
        && !RUNTIME_ONLY_VODKA_ROUND5.contains(&key.as_str())
        // (The round-5 picture switches from vodka, 2026-12-11.)
        && !RUNTIME_ONLY_ROUND5_PICTURE.contains(&key.as_str())
        // (The Ultra GI and experimental layers' and the denoiser's switches, 2026-12-22.)
        && !RUNTIME_ONLY_RT_LAYERS.contains(&key.as_str())
        // (The black bars' switch, 2026-12-22.)
        && !RUNTIME_ONLY_LETTERBOX.contains(&key.as_str())
        // (The ray tracing guards' and quality switches, 2026-12-22.)
        && !RUNTIME_ONLY_RT_TUNING.contains(&key.as_str())
        // (Varied weather's switches, 2026-12-22.)
        && !RUNTIME_ONLY_VARIED_WEATHER.contains(&key.as_str())
        && !RUNTIME_ONLY_MORE_BETTER.contains(&key.as_str())
        // (Beer RR's ten, 2026-12-22.)
        && !RUNTIME_ONLY_BEER_RR.contains(&key.as_str())
        // (The round-6 upstream sync's switches, 2026-12-11.)
        && !RUNTIME_ONLY_ROUND6.contains(&key.as_str())
        // (Round 6's memory and heap switches from vodka v0.6.0, 2026-12-11.)
        && !RUNTIME_ONLY_VODKA6_MEM.contains(&key.as_str())
        // (The round-6 vodka v0.6.0 submission and texture switches, 2026-12-11.)
        && !RUNTIME_ONLY_VODKA6_GPU.contains(&key.as_str())
        // (Round 7's vodka v0.6.1 to v0.6.3 switches, 2026-12-12.)
        && !RUNTIME_ONLY_VODKA7.contains(&key.as_str())
        // (Pad feedback, the upscaler's version and texture placement, MiniXS d690c55b, 2026-12-12.)
        && !RUNTIME_ONLY_MINIXS_220.contains(&key.as_str())
        // (Round 8's vodka open pull request switches, 2026-12-12.)
        && !RUNTIME_ONLY_FORKS8.contains(&key.as_str())
        // (The round-7 switches of LarpCity's open pull requests, 2026-12-12.)
        && !RUNTIME_ONLY_ROUND7_PRS.contains(&key.as_str())
        // (The round-7 LarpCity sync's switches, 2026-12-12.)
        && !RUNTIME_ONLY_UP7.contains(&key.as_str())
        // (The CMAC speed pack's switches, 2026-12-12.)
        && !RUNTIME_ONLY_SPEED_PACK.contains(&key.as_str())
        // (The round-8 switches of LarpCity's open pull requests, 2026-12-12.)
        && !RUNTIME_ONLY_ROUND8_PRS.contains(&key.as_str())
        // (The round-8 LarpCity sync's switches, 2026-12-12.)
        && !RUNTIME_ONLY_UP8.contains(&key.as_str())
        // (Kelvaroq's round-8 findings, 2026-12-12.)
        && !RUNTIME_ONLY_KEL8.contains(&key.as_str())
        // (The host's measurements and upload cuts, 2026-12-18.)
        && !RUNTIME_ONLY_HOST18.contains(&key.as_str())
        // (The file trace and add-on data packs, 2026-12-19.)
        && !RUNTIME_ONLY_ADDON_DATA.contains(&key.as_str())
        // (The vodka 0.8.0 ports, 2026-12-19.)
        && !RUNTIME_ONLY_VODKA081.contains(&key.as_str())
        && !RUNTIME_ONLY_XESS_SR.contains(&key.as_str())
        // (DLSS Ray Reconstruction's, 2026-12-19.)
        && !RUNTIME_ONLY_RR.contains(&key.as_str())
        // (DLSS 5's runtime folders, 2026-12-19.)
        && !RUNTIME_ONLY_NR.contains(&key.as_str())
        // (vodka 0.8.1's streaming ports, 2026-12-20.)
        && !RUNTIME_ONLY_STREAM081.contains(&key.as_str())
        // (The streamed textures' repair and calm switches, 2026-12-22.)
        && !RUNTIME_ONLY_TEX_DETAIL.contains(&key.as_str())
        // (vodka 0.8.1's CPU hot-path switches, 2026-12-20.)
        && !RUNTIME_ONLY_CPU081.contains(&key.as_str())
        // (A DualSense's pull curve and trigger rumble, 2026-12-22.)
        && !RUNTIME_ONLY_PAD_TRIGGERS.contains(&key.as_str())
        // (The start of play, 2026-12-22.)
        && !RUNTIME_ONLY_START22.contains(&key.as_str())
        // (The card's time by pass, 2026-12-22.)
        && !RUNTIME_ONLY_CARD_PASS.contains(&key.as_str())
        // (vodka v0.9.0's mouse and pad fixes, 2026-12-22.)
        && !RUNTIME_ONLY_INPUT090.contains(&key.as_str())
        // (vodka v0.9.0's small safety changes, 2026-12-22.)
        && !RUNTIME_ONLY_VODKA090_KEEPING.contains(&key.as_str())
        && !RUNTIME_ONLY_SHARPEN_PASS.contains(&key.as_str())
        // (Streamed memory, placed textures, texture reads: vodka v0.9.0, 2026-12-22.)
        && !RUNTIME_ONLY_PAGER090.contains(&key.as_str())
        // (DirectStorage's order, locks and buffers, 2026-12-22.)
        && !RUNTIME_ONLY_DSTORAGE22.contains(&key.as_str())
        // (Vodka v0.9.0's engine fixes and guards, 2026-12-22.)
        && !RUNTIME_ONLY_VODKA9_ENGINE.contains(&key.as_str())
        // (The guards for crashes of the title's own code and the end of a crash, 2026-12-26.)
        && !RUNTIME_ONLY_TITLE_CRASHES.contains(&key.as_str())
        && !RUNTIME_ONLY_PANELS.contains(&key.as_str())
        // (The savings in recording ray tracing builds: LARP More Better v0.8.1, 2026-12-22.)
        && !RUNTIME_ONLY_RT_NATIVE.contains(&key.as_str())
        // (More Better's small savings in the path of a draw, 2026-12-22.)
        && !RUNTIME_ONLY_LMB_DRAW_SMALL.contains(&key.as_str())
        // (Vodka v0.9.0's draw path, 2026-12-22.)
        && !RUNTIME_ONLY_VODKA9_DRAW.contains(&key.as_str())
        // (Vodka v0.9.0's opt-in experiments, 2026-12-22.)
        && !RUNTIME_ONLY_VODKA090_EXPERIMENTS.contains(&key.as_str())
        && !RUNTIME_ONLY_TEST_BUILD.contains(&key.as_str())
        // (The job workers' sleep and wake, 2026-12-22.)
        && !RUNTIME_ONLY_LMB_JOBS.contains(&key.as_str())
        // (More Better's grouped barriers, 2026-12-22.)
        && !RUNTIME_ONLY_LMB_BARRIERS.contains(&key.as_str())
        // (Vodka v0.9.0's inline binding: siblings beside the pipelines described, 2026-12-22.)
        && !RUNTIME_ONLY_INLINE_BIND.contains(&key.as_str())
        // (The self-tuning's siblings beside the pipelines described, 2026-12-23.)
        && !RUNTIME_ONLY_TUNE.contains(&key.as_str())
        // (Super Resolution beside Ray Reconstruction and wet roads, 2026-12-22.)
        && !RUNTIME_ONLY_RR_GAPS.contains(&key.as_str())
        // (The card memory budget's, 2026-12-22.)
        && !RUNTIME_ONLY_CARD_MEMORY.contains(&key.as_str())
        // (2026-12-22: the present's.)
        && !RUNTIME_ONLY_PRESENT22.contains(&key.as_str())
        && !RUNTIME_ONLY_TICK_PACE.contains(&key.as_str())
        && !RUNTIME_ONLY_SL_CHAIN.contains(&key.as_str())
        && !RUNTIME_ONLY_STAGING.contains(&key.as_str())
        && !RUNTIME_ONLY_TEQUILA06.contains(&key.as_str())
        && !RUNTIME_ONLY_CARD_LIKE.contains(&key.as_str())
        && !RUNTIME_ONLY_LIGHTSPLIT090.contains(&key.as_str())
        // (vodka v0.9.0's card memory and uploads, 2026-12-22.)
        && !RUNTIME_ONLY_VODKA090_MEM.contains(&key.as_str())
        // (vodka 0.9.0's copies, write watch and geometry memory, 2026-12-22.)
        && !RUNTIME_ONLY_COPIES090.contains(&key.as_str())
        // (Host buffers made ahead of need, More Better's package 3, 2026-12-22.)
        && !RUNTIME_ONLY_MADE_AHEAD.contains(&key.as_str())
        // (The vehicle buffer pool's guard, 2026-12-22.)
        && !RUNTIME_ONLY_VEH_POOL.contains(&key.as_str())
        // (A DualSense's PS5 feel, speaker, police radio, rumble hum and Bluetooth haptics, 2026-12-22.)
        && !RUNTIME_ONLY_PAD_MORE.contains(&key.as_str())
        // (The occlusion test's routines on the processor, 2026-12-22.)
        && !RUNTIME_ONLY_OCCLUSION.contains(&key.as_str())
        // (The cache packs' files, 2026-12-22.)
        && !RUNTIME_ONLY_CACHE_PACK.contains(&key.as_str())
        // (The title's thread-local reads without a call, 2026-12-22.)
        && !RUNTIME_ONLY_TLS_DIRECT.contains(&key.as_str())
        // (The list translators' scheduling, vodka v0.9.0, 2026-12-22.)
        && !RUNTIME_ONLY_THIN22.contains(&key.as_str())
        && !RUNTIME_ONLY_SUBMIT22.contains(&key.as_str())
        // (2026-12-22: the queue presents are made on.)
        && !RUNTIME_ONLY_PRESENT_QUEUE.contains(&key.as_str())
        && !RUNTIME_ONLY_SAVES090.contains(&key.as_str())
        && !RUNTIME_ONLY_OUTPUT_SIZES.contains(&key.as_str())
        && !RUNTIME_ONLY_BENCH.contains(&key.as_str())
        // (What the launcher's presets and F1 change without a pipeline to it, 2026-12-23.)
        && !RUNTIME_ONLY_CHOICES.contains(&key.as_str())
        // (2026-12-22: which host list a title recording goes into.)
        && !RUNTIME_ONLY_CARRIERS.contains(&key.as_str())
        // (The input port's, lane inputa, 2026-12-22.)
        && !RUNTIME_ONLY_INPUT_PORT.contains(&key.as_str())
        // (The ray tracing build calls' trailing barrier, lane idle-barriers, 2026-12-23.)
        && !RUNTIME_ONLY_IDLE_BARRIERS.contains(&key.as_str())
        // (The copy boundary's, lane idle2-copy, 2026-12-23.)
        && !RUNTIME_ONLY_IDLE_COPY.contains(&key.as_str())
        // (Lane idle2-rtbar's barriers, 2026-12-23.)
        && !RUNTIME_ONLY_IDLE2_RTBAR.contains(&key.as_str())
        // (The idle-2 measurements and the device-removed data, 2026-12-23.)
        && !RUNTIME_ONLY_IDLE2_MEASURE.contains(&key.as_str())
        // (The cut plan's measurement, 2026-12-25.)
        && !RUNTIME_ONLY_CUT_DIAG.contains(&key.as_str())
        // (The sums' marks by name, cut plan T2, 2026-12-25.)
        && !RUNTIME_ONLY_CUT_TIMER.contains(&key.as_str())
        && !PLACES.contains(&key.as_str())
        && !RUNTIME_ONLY_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// Those of `vars` that [`affects_blobs`], sorted by name and value.
fn blob_env(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| affects_blobs(key))
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    env
}

/// What [`identity_now`] follows from that is known before the host's device
/// is made, as one hash (2026-12-22): the cache's folder, the executable, the
/// shader replacements and the variables a description or a translation may
/// follow from. For the launcher, which asks before a preload pass
/// (`CMAC_PRELOAD_STAGE=inputs`, `apps/cmac`'s `run/prepare.rs`): it names a
/// graphics profile by every setting, the picture's and the pacing's too, and
/// ran a pass whenever the profile was another. Four of ten starts on
/// 2026-12-21 and 22 ran one of 37 to 60 s that loaded this manifest as it was
/// and made nothing (sharpening and frame generation had changed). The same
/// answer as at the pass that wrote the manifest, with the same driver and
/// runtime, is the same identity. The host is not asked here
/// (`crate::host::host` would make the device, most of such a pass's time):
/// what follows from it is in the launcher's mark, the driver's library and
/// the Direct3D 12 runtime. `None` without a cache folder or where the
/// executable cannot be read.
pub(crate) fn inputs_now() -> Option<[u8; IDENTITY]> {
    let exe = exe_hash().ok()?;
    let dir = super::blobs::dir()?;
    Some(inputs(dir.as_os_str().as_encoded_bytes(), &exe, &crate::shader_replace::identity(), std::env::vars_os()))
}

/// [`inputs_now`] of its parts. Of `vars`, those that [`affects_blobs`], the
/// translator's switches by name (`cmac_shader::SWITCHES`, as
/// [`translation_settings`] reads them whatever [`affects_blobs`] says) and
/// the other translator's `LARP_` switches (`crate::vodka077::key`).
fn inputs(
    dir: &[u8],
    exe: &[u8; 32],
    replacements: &[u8; 32],
    vars: impl Iterator<Item = (OsString, OsString)>,
) -> [u8; IDENTITY] {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| {
            let name = key.to_string_lossy().to_ascii_uppercase();
            affects_blobs(key) || cmac_shader::SWITCHES.contains(&name.as_str()) || name.starts_with("LARP_")
        })
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    let mut hash = blake3::Hasher::new();
    let mut part = |bytes: &[u8]| {
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    part(b"warm-manifest-inputs-v1");
    part(dir);
    part(exe);
    part(replacements);
    part(&(env.len() as u64).to_le_bytes());
    for (key, value) in &env {
        part(key);
        part(value);
    }
    *hash.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> Parts {
        Parts {
            dir: b"C:/cache/pipelines/blobs-windows-v1-x".to_vec(),
            exe: [1; 32],
            translation: [2; 32],
            diagnostics: false,
            replacements: [3; 32],
            driver: Some(61664),
            blackwell: false,
            samplers: b"title places".to_vec(),
            modules: [b"d3d12.dll: C:/w/d3d12.dll".to_vec(), b"D3D12Core.dll: not loaded".to_vec()],
            env: vec![(b"CMAC_X".to_vec(), b"1".to_vec())],
        }
    }

    #[test]
    fn a_host_float_mode_changes_the_translation_identity() {
        // `shader_cache::build` hashes the same bits; a warm entry made under
        // one mode must not be reused under another.
        assert_ne!(translation_settings_for(0), translation_settings_for(1));
        assert_ne!(translation_settings_for(1), translation_settings_for(0b111));
        assert_eq!(translation_settings_for(0b101), translation_settings_for(0b101));
    }

    #[test]
    fn the_full_resolution_reflections_form_changes_the_translation_identity_only_while_asked() {
        use cmac_shader::emit::with_full_res_reflections as asked;
        let settings = |on| asked(on, || translation_settings_for(0));
        assert_eq!(settings(false), translation_settings_for(0));
        assert_ne!(settings(true), settings(false));
    }

    /// (Review, 2026-12-22.) Under vodka 0.7.7's translator, which has the four programs fitted
    /// always, asking for the form changes no translation and so is no part of the identity:
    /// turning Beer RR on, which asks, keeps the warm manifest. One of the four with a replacement
    /// is translated by this tree's translator again, and counts.
    #[test]
    fn the_full_resolution_form_is_in_the_identity_only_where_it_changes_a_translation() {
        let none = |_| false;
        assert!(!full_res_changes_a_translation(false, false, none));
        assert!(full_res_changes_a_translation(true, false, none), "this tree's translator fits them only when asked");
        assert!(!full_res_changes_a_translation(true, true, none), "vodka's has them fitted always");
        for program in cmac_shader::emit::FULL_RES {
            assert!(full_res_changes_a_translation(true, true, |replaced| replaced == program), "{program:016x}");
        }
        let other = 0xf0c9_1b4d_2578_f5bf;
        assert!(!full_res_changes_a_translation(true, true, |replaced| replaced == other), "another program's replacement");
        assert!(!full_res_changes_a_translation(false, true, |_| true), "not asked");
    }

    #[test]
    fn a_module_is_identified_by_its_bytes() {
        // A replaced module with the same size and time must change this.
        let dir = std::env::temp_dir().join(format!("cmac-module-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("module.dll");
        std::fs::write(&path, b"abcd").unwrap();
        let first = module_bytes(&path).unwrap();
        let before = std::fs::metadata(&path).unwrap();
        std::fs::write(&path, b"abce").unwrap();
        // The point of the test: the bytes change, the size and the time do
        // not, so the old path/size/mtime identity would not see it.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(before.modified().unwrap())
            .unwrap();
        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        let second = module_bytes(&path).unwrap();
        assert_ne!(first, second);
        std::fs::write(&path, b"abcd").unwrap();
        assert_eq!(first, module_bytes(&path).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_part_changes_the_identity() {
        type Flip = fn(&mut Parts);
        let flips: [(&str, Flip); 15] = [
            ("dir", |p| p.dir.push(b'2')),
            ("exe", |p| p.exe[31] ^= 1),
            ("translation settings", |p| p.translation[0] ^= 1),
            ("diagnostics", |p| p.diagnostics = true),
            ("replacements", |p| p.replacements[5] ^= 1),
            ("driver version", |p| p.driver = Some(61665)),
            ("driver unknown", |p| p.driver = None),
            ("blackwell", |p| p.blackwell = true),
            // The static samplers' places: part of the list, or no order kept.
            ("samplers in part", |p| {
                p.samplers.extend(25u32.to_le_bytes())
            }),
            ("samplers unordered", |p| p.samplers = b"unordered".to_vec()),
            ("d3d12", |p| p.modules[0].push(b'!')),
            ("d3d12core", |p| p.modules[1] = b"D3D12Core.dll: C:/w/D3D12Core.dll".to_vec()),
            ("env value", |p| p.env[0].1 = b"2".to_vec()),
            ("env added", |p| p.env.push((b"VKD3D_CONFIG".to_vec(), b"fault".to_vec()))),
            // Length prefixes: moving a byte between parts is a change.
            ("env split", |p| p.env[0] = (b"CMAC_X1".to_vec(), Vec::new())),
        ];
        let base = parts().identity();
        assert_eq!(base, parts().identity(), "deterministic");
        let mut seen = std::collections::HashSet::from([base]);
        for (name, flip) in flips {
            let mut p = parts();
            flip(&mut p);
            assert!(seen.insert(p.identity()), "{name} did not change the identity");
        }
    }

    #[test]
    fn the_inputs_before_the_device_follow_what_a_pipeline_follows_from() {
        // 2026-12-22. The launcher's question before a preload pass (`inputs_now`).
        fn ask(dir: &[u8], exe: u8, replacements: u8, vars: &[(&str, &str)]) -> [u8; IDENTITY] {
            inputs(dir, &[exe; 32], &[replacements; 32], vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))))
        }
        let dir = &b"C:/cache/pipelines"[..];
        let vars = [("CMAC_SHADER_REPLACE", "C:/r"), ("VKD3D_CONFIG", "fault"), ("PATH", "C:/w")];
        let base = ask(dir, 1, 3, &vars);
        assert_eq!(base, ask(dir, 1, 3, &[vars[2], vars[1], vars[0]]), "the variables' order is not part of it");
        // What no pipeline follows from leaves the answer as it was: the
        // sharpening, the pass's own switches, where the menu is, the shell's.
        for same in [
            ("CMAC_SHARPENER", "0.4"),
            ("CMAC_SHARPEN_BRIGHT_LIGHT", "0"),
            ("CMAC_SECONDARY_MIP_BIAS", "soft"),
            ("CMAC_PRELOAD", "1"),
            ("CMAC_PRELOAD_STAGE", "inputs"),
            ("CMAC_PIPELINE_BLOB_QUEUE_MB", "0"),
            ("CMAC_VISE_DIR", "C:/v"),
            ("TEMP", "C:/t"),
            // (What a change of preset moves, 2026-12-23.)
            ("CMAC_CROWD_DENSITY", "0.75"),
            ("CMAC_TRAFFIC_DENSITY", "0.75"),
            ("CMAC_DRAW_SCALE", "0.8"),
            ("CMAC_TEXTURE_DETAIL", "1"),
            ("CMAC_DLSS_PRESET", "auto"),
            ("CMAC_DISPLAY_MODE", "borderless"),
        ] {
            assert_eq!(base, ask(dir, 1, 3, &[vars[0], vars[1], vars[2], same]), "{} changed the answer", same.0);
        }
        // What one does follow from changes it, each to an answer of its own.
        let mut seen = std::collections::HashSet::from([base]);
        let changed = [
            ("the cache's folder", ask(b"C:/cache/pipelines2", 1, 3, &vars)),
            ("the executable", ask(dir, 2, 3, &vars)),
            ("the replacements", ask(dir, 1, 4, &vars)),
            ("a variable's value", ask(dir, 1, 3, &[("CMAC_SHADER_REPLACE", "C:/r2"), vars[1], vars[2]])),
            ("a variable less", ask(dir, 1, 3, &[vars[0], vars[2]])),
            ("a variable more", ask(dir, 1, 3, &[vars[0], vars[1], ("CMAC_SHADER_TRANSLATOR", "vodka077")])),
            ("a translator's switch", ask(dir, 1, 3, &[vars[0], vars[1], ("CMAC_SHADER_OPT", "0")])),
            ("the other translator's switch", ask(dir, 1, 3, &[vars[0], vars[1], ("LARP_JOIN_EDGES", "1")])),
            // (The static samplers', 2026-12-22.)
            ("16x filtering off", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_ANISO", "0")])),
            ("a mip bias", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_MIP_BIAS", "-0.5")])),
            // (The screen effects a program is made without, and ray tracing, 2026-12-23.)
            ("depth of field off", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_DEPTH_OF_FIELD", "0")])),
            ("dark edges off", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_DARK_EDGES", "0")])),
            ("heat haze off", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_HEAT_HAZE", "0")])),
            ("ray tracing off", ask(dir, 1, 3, &[vars[0], vars[1], vars[2], ("CMAC_RT", "off")])),
        ];
        for (name, answer) in changed {
            assert!(seen.insert(answer), "{name} did not change the answer");
        }
    }

    #[test]
    fn the_environment_leaves_out_runtime_knobs() {
        let vars = [
            "CMAC_PRELOAD", "CMAC_PRELOAD_FLUSH_S", "CMAC_PRELOAD_STAGE", "CMAC_LAZY_PIPELINES", "CMAC_VISE_DIR",
            "CMAC_MOTION_BLUR", "CMAC_KEEP_GRAPHICS_PIPELINES", "CMAC_KEEP_DRAWN_PIPELINES",
            "CMAC_KEEP_WORLD_LOAD", "CMAC_QUAD_PREWARM", "CMAC_QUAD_VARIANT_WAIT", "CMAC_PIPELINE_BLOBS_MEMORY_MB",
            "CMAC_PIPELINE_WAIT_MS", "CMAC_PIPELINE_HOLD_PRIORITY", "CMAC_WORKER_STACK_MB", "CMAC_LOG",
            "CMAC_LOG_FILE", "CMAC_CARD_TIMES", "CMAC_INPUT_SCRIPT", "CMAC_WARM_MANIFEST", "CMAC_DSP_REVERB",
            "CMAC_SUBRENDER_WORKERS", "cmac_log", "PATH", "CMACX",
            "CMAC_SHADER_REPLACE", "VKD3D_CONFIG", "CMAC_PRELOADX", "Cmac_Pipeline_Blobs",
        ];
        let env = blob_env(vars.iter().rev().map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<&[u8]> = env.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(names, [&b"CMAC_PRELOADX"[..], b"CMAC_SHADER_REPLACE", b"Cmac_Pipeline_Blobs", b"VKD3D_CONFIG"]);
    }

    #[test]
    fn changing_runtime_knobs_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("CMAC_TRACY_FINE", "1"),
            ("CMAC_TRACY_WAIT", "10"),
            ("CMAC_DSP_REVERB", "0"),
            ("CMAC_SUBRENDER_WORKERS", "6"),
            // From LarpCity (larpcity/larp, GPL-3.0) #6192 47cffcc37 (mihalij), and this round's other switches
            // (2026-12-12, round 8).
            ("CMAC_ALIAS_SHARE", "0"),
            ("CMAC_ALIAS_SHARE", "1"),
            ("CMAC_COMMITTED_RT_PLACED_TEST", "1"),
            ("CMAC_HEAP_FEED_EARLY", "1"),
            ("CMAC_DISCARD_ZEROS", "1"),
            ("CMAC_POOL_LET_GO", "0"),
            ("CMAC_PRESENT_RELEASE_SCOPED", "0"),
            ("CMAC_PRESENT_WAIT_MS", "0"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    /// The launchers' input mapping and button prompts (and the mouse and
    /// driving knobs they also set) are read only by `cmac_hle`'s input
    /// module and the host's window, so switching launcher - keyboard/mouse
    /// to a pad, keys to xbox prompts - keeps the warm manifest, where it
    /// used to throw it away and describe every drawn pipeline again.
    #[test]
    fn input_mapping_and_prompts_keep_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("CMAC_CONTROLS", "mnk"),
            ("CMAC_CONTROLS", "pad"),
            ("CMAC_PROMPTS", "keys"),
            ("CMAC_PROMPTS", "xbox"),
            ("CMAC_PROMPTS", "playstation"),
            ("CMAC_MOUSE_CAMERA", "direct"),
            ("CMAC_KEYBOARD_DRIVING", "1"),
            ("CMAC_VEHICLE_AUTO_CENTER", "0"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
        // A description input still changes the identity.
        let mut changed = base.clone();
        changed.env.extend(blob_env(
            [("CMAC_SHADER_REPLACE", "1")].into_iter().map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        assert!(decode(&bytes, &changed.identity()).is_none());
    }

    /// The Mudskipper launcher's preload pass and the game it starts after it share one manifest: the pass's
    /// own switches (its preload mode, its threads and the blob queue's bound) are left out of the identity,
    /// so neither throws the other's away. Round 5, 2026-12-11: `CMAC_PIPELINE_BLOB_QUEUE_MB=0`, set for the
    /// pass only, had done so on every start since v1.3.1.
    #[test]
    fn the_launchers_preload_pass_and_its_game_share_the_manifest() {
        let with = |extra: &[(&str, &str)]| {
            let mut p = parts();
            let game = [("CMAC_SHADER_REPLACE", "C:\\r"), ("CMAC_LIGHT_AMBIENT_CHROMA_SCRUB", "1")];
            p.env = blob_env(game.iter().chain(extra).map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let game = with(&[]);
        let pass = with(&[("CMAC_PRELOAD", "1"), ("CMAC_PRELOAD_THREADS", "max"), ("CMAC_PIPELINE_BLOB_QUEUE_MB", "0")]);
        assert_eq!(pass, game, "the preload pass's switches changed the identity");
        assert_eq!(with(&[("CMAC_PIPELINE_BLOB_QUEUE_MB", "512")]), game);
        // 2026-12-15. A diagnostic replay must use the same warm manifest.
        assert_eq!(with(&[("CMAC_REV5", "trace,pso")]), game);
        // A longer name that starts with it still counts (made here, so the tree names no new switch).
        let longer = [RUNTIME_ONLY_ROUND5[0], "X"].concat();
        assert_ne!(with(&[(longer.as_str(), "0")]), game);
    }

    /// The stall, stack-dump and watchdog switches only change what a run
    /// reports or whether the title's watchdog may end it, so turning one on
    /// for a diagnostic run keeps the normal run's manifest, and the other
    /// way round. A description input still changes the identity.
    #[test]
    fn diagnostic_switches_keep_the_warm_manifest() {
        let with = |extra: Option<(&str, &str)>| {
            let mut p = parts();
            let vars = [("CMAC_SHADER_REPLACE", "1")].into_iter().chain(extra);
            p.env = blob_env(vars.map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let base = with(None);
        for (key, value) in [
            ("CMAC_STALL_S", "20"),
            ("CMAC_STALL_S", "0"),
            ("CMAC_STACKS", "10,60"),
            ("CMAC_STACKS_AT_KILL", "1"),
            ("CMAC_TITLE_WATCHDOG", "0"),
            // (Vodka v0.9.0's guards and reports, 2026-12-22.)
            ("CMAC_TITLE_WATCHDOG", "table-probe"),
            ("CMAC_CRASH_DETAIL", "0"),
            ("CMAC_D3D12_BG_MODE", "no-work"),
            ("CMAC_DRIVER_THREADS_ASIDE", "0"),
            ("CMAC_FULL_SUN_SHADOWS", "0"),
            ("CMAC_TURNS", "nothing"),
            ("CMAC_TURNS_BLOCK", "300"),
            ("CMAC_ALIAS_SHARE_APART", "0"),
            ("CMAC_POOL_LIST", "1"),
            ("CMAC_DISABLE_ECOQOS", "0"),
            ("CMAC_FRAME_BATCH_POOL", "8"),
            ("CMAC_PARACHUTE_GUARD", "1"),
            // (The title's crashes, 2026-12-26.)
            ("CMAC_TITLE_CRASH_GUARDS", "0"),
            ("CMAC_SOUND_PLACES", "0"),
            ("CMAC_GONE_THINGS", "0"),
            ("CMAC_SCRIPT_NULL", "0"),
            ("CMAC_STILL_THINGS", "0"),
            ("CMAC_RT_OFF_SKIP", "0"),
            ("CMAC_BUFFER_PATIENCE", "0"),
            ("CMAC_STEADY_CORNERS", "0"),
            ("CMAC_PHONE_LIGHT", "0"),
            ("CMAC_DRIVER_WORK", "0"),
            ("CMAC_HIT_RECORD_ENDS", "0"),
            ("CMAC_CRASH_EXIT_S", "0"),
        ] {
            assert_eq!(with(Some((key, value))), base, "{key}={value} changed the identity");
        }
        assert_ne!(with(Some(("CMAC_RESOLUTION", "3840x2160"))), base);
    }

    /// A test harness gives each run its own script file; the path is no input
    /// of a blob's name, so a run with another path still reads the manifest.
    /// Only that name is left out: a longer one still changes the identity.
    #[test]
    fn changing_the_input_script_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for key in ["CMAC_INPUT_SCRIPT", "Cmac_Input_Script"] {
            for path in ["C:/runs/a/input.route", "C:/runs/b/input.route", ""] {
                let mut scripted = base.clone();
                scripted.env.extend(blob_env([(OsString::from(key), OsString::from(path))].into_iter()));
                let entries = decode(&bytes, &scripted.identity())
                    .unwrap_or_else(|| panic!("{key}={path:?} invalidated the manifest"));
                assert_eq!(entries.get(&name(1)), Some(&name(2)));
            }
        }
        let mut longer = base.clone();
        longer
            .env
            .extend(blob_env([(OsString::from("CMAC_INPUT_SCRIPT_2"), OsString::from("x"))].into_iter()));
        assert!(decode(&bytes, &longer.identity()).is_none(), "a longer name changes the identity");
    }

    /// Switching controller, prompts, pad feedback, an upscaler or frame-generation library's folder or
    /// version, or texture placement keeps the warm manifest. From MiniXS (Androtim/MiniXS,
    /// GPL-3.0-or-later) d690c55b, v2.2.0-rc.1 (its #626, by PEVsufferer), over this tree's lists, with
    /// `CMAC_FSR_VERSION` added and MiniXS's `CMAC_KEYBOARD_LAYOUT` and `CMAC_MFG_UNLOCKER` left out (not
    /// listed here); 2026-12-12, round 7.
    #[test]
    fn changing_controls_places_or_texture_placement_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("CMAC_CONTROLS", "pad"),
            ("CMAC_PROMPTS", "playstation"),
            ("CMAC_MOUSE_CAMERA", "0"),
            ("CMAC_KEYBOARD_DRIVING", "1"),
            ("CMAC_DS_HAPTICS", "1"),
            ("CMAC_DS_LIGHTBAR", "ff0000"),
            ("CMAC_DS_TRIGGERS", "0"),
            ("CMAC_DS_TRIGGER_STRENGTH", "weak"),
            // (The pull curve's and trigger rumble's switches, 2026-12-22.)
            ("CMAC_DS_TRIGGER_PULL", "0"),
            ("CMAC_DS_TRIGGER_PULL", "1"),
            ("CMAC_DS_TRIGGER_RUMBLE", "0"),
            ("CMAC_DS_TRIGGER_RUMBLE", "wall"),
            ("CMAC_HAPTICS_GAIN_DB", "-6"),
            ("CMAC_FSR_VERSION", "3.1"),
            // (The black bars' switch, 2026-12-22.)
            ("CMAC_NO_LETTERBOX", "1"),
            // (The Ultra GI and experimental layers' and the denoiser's, 2026-12-22.)
            ("CMAC_RT_GI_ULTRA", "1"),
            ("CMAC_RT_EXPERIMENTAL", "1"),
            ("CMAC_RT_Q3_PROBES", "16"),
            ("CMAC_RT_PROBE_ATLAS_32", "1"),
            ("CMAC_RR_DENOISER", "light"),
            ("CMAC_RT_GI_ULTRA_HOLD", "1"),
            ("CMAC_FULL_REFLECTIONS", "1"),
            ("CMAC_RT_ULTRA_FIXES", "0"),
            // (The ray tracing guards' and quality switches, 2026-12-22.)
            ("CMAC_RT_GUARDS", "0"),
            ("CMAC_RT_QUALITY", "crisp"),
            // (Varied weather's switch, 2026-12-22.)
            ("CMAC_VARIED_WEATHER", "high"),
            // (LARP More Better's, 2026-12-22.)
            ("CMAC_HAIR_TILE_SHADOWS", "0"),
            ("CMAC_WATER_DISTURBER_ORDER", "0"),
            ("CMAC_FG_CAMERA", "projection"),
            ("CMAC_UNFOCUSED_FPS", "30"),
            ("CMAC_PSO_CACHE", "0"),
            ("CMAC_CAS_TO_LOCK_ADD", "0"),
            ("CMAC_DIV4_PATCH", "0"),
            ("CMAC_FAST_TANF", "0"),
            ("CMAC_FAST_SCAN_4DA9EC0", "0"),
            ("CMAC_CHILD_GUARD", "0"),
            ("CMAC_RECSET_GUARD", "report"),
            ("CMAC_TTAS_SPINFIX", "0"),
            ("CMAC_AMD_FRAMEHEAP_WAIT", "0"),
            ("CMAC_TTAS_SPIN_CAP", "256"),
            ("CMAC_WIDE_SMALL", "0"),
            ("CMAC_MIPS_PRECREATE", "0"),
            ("CMAC_JOIN_WAKE", "0"),
            ("CMAC_JOIN_WAKE_LEAN", "1"),
            ("CMAC_JOIN_WAKE_MS", "20"),
            ("CMAC_JOINWAKE_5DF640", "0"),
            ("CMAC_MAIN_PRIO", "0"),
            ("CMAC_DSTORAGE_FAST_EMPTY_PROBE", "0"),
            ("CMAC_DSP_SILENCE_SKIP", "0"),
            ("CMAC_TREE_QUALITY_HOOK", "0"),
            ("CMAC_THREAD_ROLES", "1"),
            ("CMAC_JOB_PRIO", "1"),
            ("CMAC_DSTORAGE_LOW_IO_PRIO", "0"),
            ("CMAC_RR_RAW", "1"),
            ("CMAC_RR_RAW_TITLE", "beer"),
            ("CMAC_RR_RAW_KEEP", "444"),
            ("CMAC_RR_RAW_GUIDES", "off"),
            // (The vehicle buffer pool's guard, 2026-12-22.)
            ("CMAC_VEH_FREELIST_GUARD", "0"),
            ("CMAC_VEH_REALLOC_FREE", "0"),
            ("CMAC_VEH_LOCK", "0"),
            // (A DualSense's PS5 feel, speaker, police radio, rumble hum and Bluetooth haptics, 2026-12-22.)
            ("CMAC_DS_PS5_FEEL", "0"),
            ("CMAC_DS_PS5_FEEL", "on"),
            ("CMAC_DS_SPEAKER", "0"),
            ("CMAC_DS_SPEAKER_GAIN_DB", "-6"),
            ("CMAC_DS_POLICE_RADIO", "0"),
            ("CMAC_DS_RUMBLE_HUM", "0"),
            ("CMAC_DS_BT_HAPTICS", "0"),
            // (The occlusion test's switch, 2026-12-22: off, on and its second form.)
            ("CMAC_OCCLUSION_AVX512", "0"),
            ("CMAC_OCCLUSION_AVX512", "1"),
            ("CMAC_OCCLUSION_AVX512", "avx2"),
            ("CMAC_DATA_DIR", "D:\\Cmac\\data"),
            ("CMAC_CACHE_DIR", "D:\\Cmac\\cache"),
            ("CMAC_DLSS_PATH", "D:\\Dlss\\310.2"),
            ("CMAC_FSR_PATH", "D:\\Fsr"),
            ("CMAC_XESS_PATH", "D:\\Xess"),
            ("CMAC_STREAMLINE_DIR", "D:\\Streamline"),
            ("CMAC_TIGHT_ALIGNMENT", "1"),
            ("CMAC_TIGHT_ALIGNMENT", "0"),
        ] {
            let mut run = base.clone();
            run.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries =
                decode(&bytes, &run.identity()).unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    /// LARP More Better's 27 run-time switches by the list itself, not by a copy of it (the copy
    /// above lacked `CMAC_PSO_CACHE_VERIFY`), at two values each: none is in the identity, so none
    /// throws the warm manifest away. The control: 16x filtering, which is a compiler input and is
    /// not in the list, does. Each name was followed to where it is read: a patch of the title's
    /// code, a thread priority, a wake, a frame-rate cap or a guard, none of them a shader's bytes
    /// or a pipeline's description (review, 2026-12-22).
    /// The self-tuning's switch keeps the warm manifest at every word; the learning parts' NVIDIA switch, which
    /// changes stock translations (C2), still throws it away (review B §6.9; 2026-12-23).
    #[test]
    fn the_tuning_switch_keeps_the_manifest_and_the_nvidia_parts_do_not() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let with = |key: &str, value: &str| {
            let mut run = base.clone();
            run.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            decode(&bytes, &run.identity())
        };
        for value in ["0", "saved", "1", "session"] {
            assert!(with("CMAC_TUNE", value).is_some(), "CMAC_TUNE={value} invalidated the manifest");
        }
        assert!(!affects_blobs(OsStr::new("CMAC_TUNE")));
        assert!(with("CMAC_TUNE_DRAWS", "1").is_some() && !affects_blobs(OsStr::new("CMAC_TUNE_DRAWS")), "the pixel tuning keeps it too");
        assert!(affects_blobs(OsStr::new(crate::new_work::NVIDIA_ALL)));
        assert!(!RUNTIME_ONLY_TUNE.contains(&crate::new_work::NVIDIA_ALL));
    }

    #[test]
    fn none_of_the_more_better_switches_is_in_the_identity() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let with = |key: &str, value: &str| {
            let mut run = base.clone();
            run.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            decode(&bytes, &run.identity())
        };
        for key in RUNTIME_ONLY_MORE_BETTER {
            assert!(!affects_blobs(OsStr::new(key)), "{key}");
            assert!(!affects_blobs(OsStr::new(&key.to_ascii_lowercase())), "{key} in lower case");
            for value in ["0", "1"] {
                let entries = with(key, value).unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
                assert_eq!(entries.get(&name(1)), Some(&name(2)));
            }
        }
        assert!(!RUNTIME_ONLY_MORE_BETTER.contains(&"CMAC_ANISO"));
        assert!(with("CMAC_ANISO", "16").is_none(), "16x filtering is a compiler input");
    }

    /// No runtime knob, by name or prefix, leaves out of the identity a
    /// variable a blob's name follows from: the translator's switches, the
    /// shader replacements, or the blobs' own switch.
    #[test]
    fn runtime_knobs_never_name_a_description_input() {
        let inputs = cmac_shader::SWITCHES.iter().copied().chain(["CMAC_SHADER_REPLACE", "CMAC_PIPELINE_BLOBS"]);
        for input in inputs {
            assert!(affects_blobs(OsStr::new(input)), "{input} is left out of the identity");
            assert!(!RUNTIME_ONLY.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: and not among the vodka round-3 switches.)
            assert!(!RUNTIME_ONLY_VODKA_ROUND3.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: nor among MiniXS c057e8c's.)
            assert!(!RUNTIME_ONLY_MINIXS_213.contains(&input), "{input} is listed as runtime-only");
            // (Round 5, 2026-12-11: nor as the blob queue's bound.)
            assert!(!RUNTIME_ONLY_ROUND5.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: nor among the vodka round-5 switches.)
            assert!(!RUNTIME_ONLY_VODKA_ROUND5.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: nor among the round-5 picture switches.)
            assert!(!RUNTIME_ONLY_ROUND5_PICTURE.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-22: nor among the Ultra GI and experimental layers' and the denoiser's.)
            assert!(!RUNTIME_ONLY_RT_LAYERS.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-22: nor as the black bars' switch.)
            assert!(!RUNTIME_ONLY_LETTERBOX.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-22: nor among the ray tracing guards' and quality switches.)
            assert!(!RUNTIME_ONLY_RT_TUNING.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-22: nor among varied weather's switches.)
            assert!(!RUNTIME_ONLY_VARIED_WEATHER.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-22: nor among LARP More Better's.)
            assert!(!RUNTIME_ONLY_MORE_BETTER.contains(&input), "{input} is listed as runtime-only");
            assert!(!RUNTIME_ONLY_BEER_RR.contains(&input), "{input} is listed as runtime-only");
            // (Round 6, 2026-12-11: nor among the upstream sync's switches.)
            assert!(!RUNTIME_ONLY_ROUND6.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: nor among round 6's memory and heap switches.)
            assert!(!RUNTIME_ONLY_VODKA6_MEM.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-11: nor among the round-6 vodka v0.6.0 submission and texture switches.)
            assert!(!RUNTIME_ONLY_VODKA6_GPU.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among round 7's vodka v0.6.1 to v0.6.3 switches.)
            assert!(!RUNTIME_ONLY_VODKA7.contains(&input), "{input} is listed as runtime-only");
            // (MiniXS d690c55b, 2026-12-12: nor among its pad, upscaler and placement switches.)
            assert!(!RUNTIME_ONLY_MINIXS_220.contains(&input), "{input} is listed as runtime-only");
            // (Round 8, 2026-12-12: nor among the vodka open pull request switches.)
            assert!(!RUNTIME_ONLY_FORKS8.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among the round-7 switches of LarpCity's open pull requests.)
            assert!(!RUNTIME_ONLY_ROUND7_PRS.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among the round-7 LarpCity sync's switches.)
            assert!(!RUNTIME_ONLY_UP7.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among the CMAC speed pack's.)
            assert!(!RUNTIME_ONLY_SPEED_PACK.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among the round-8 switches of LarpCity's open pull requests.)
            assert!(!RUNTIME_ONLY_ROUND8_PRS.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among the round-8 LarpCity sync's.)
            assert!(!RUNTIME_ONLY_UP8.contains(&input), "{input} is listed as runtime-only");
            // (2026-12-12: nor among Kelvaroq's round-8 findings.)
            assert!(!RUNTIME_ONLY_KEL8.contains(&input), "{input} is listed as runtime-only");
            assert!(!RUNTIME_ONLY_LIGHTSPLIT090.contains(&input), "{input} is listed as runtime-only");
        }
        for knob in RUNTIME_ONLY
            .into_iter()
            .chain(RUNTIME_ONLY_VODKA_ROUND3)
            .chain(RUNTIME_ONLY_MINIXS_213)
            .chain(RUNTIME_ONLY_ROUND5)
            .chain(RUNTIME_ONLY_VODKA_ROUND5)
            .chain(RUNTIME_ONLY_ROUND5_PICTURE)
            .chain(RUNTIME_ONLY_RT_LAYERS)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_LETTERBOX)
            .chain(RUNTIME_ONLY_RT_TUNING)
            .chain(RUNTIME_ONLY_MORE_BETTER)
            .chain(RUNTIME_ONLY_BEER_RR)
            .chain(RUNTIME_ONLY_ROUND6)
            .chain(RUNTIME_ONLY_VODKA6_MEM)
            .chain(RUNTIME_ONLY_VODKA6_GPU)
            .chain(RUNTIME_ONLY_VODKA7)
            .chain(RUNTIME_ONLY_MINIXS_220)
            // (Round 8, 2026-12-12.)
            .chain(RUNTIME_ONLY_FORKS8)
            // (2026-12-12.)
            .chain(RUNTIME_ONLY_ROUND7_PRS)
            .chain(RUNTIME_ONLY_UP7)
            // (2026-12-12.)
            .chain(RUNTIME_ONLY_SPEED_PACK)
            // (Round 8, 2026-12-12.)
            .chain(RUNTIME_ONLY_ROUND8_PRS)
            .chain(RUNTIME_ONLY_UP8)
            .chain(RUNTIME_ONLY_KEL8)
            // (2026-12-18.)
            .chain(RUNTIME_ONLY_HOST18)
            // (2026-12-19.)
            .chain(RUNTIME_ONLY_ADDON_DATA)
            .chain(RUNTIME_ONLY_VODKA081)
            .chain(RUNTIME_ONLY_XESS_SR)
            .chain(RUNTIME_ONLY_RR)
            .chain(RUNTIME_ONLY_NR)
            .chain(RUNTIME_ONLY_STREAM081)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_TEX_DETAIL)
            .chain(RUNTIME_ONLY_CPU081)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_PAD_TRIGGERS)
            .chain(RUNTIME_ONLY_START22)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_CARD_PASS)
            .chain(RUNTIME_ONLY_INPUT090)
            .chain(RUNTIME_ONLY_VODKA090_KEEPING)
            .chain(RUNTIME_ONLY_SHARPEN_PASS)
            .chain(RUNTIME_ONLY_PAGER090)
            .chain(RUNTIME_ONLY_DSTORAGE22)
            .chain(RUNTIME_ONLY_VODKA9_ENGINE)
            // (2026-12-26.)
            .chain(RUNTIME_ONLY_TITLE_CRASHES)
            .chain(RUNTIME_ONLY_PANELS)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_RT_NATIVE)
            .chain(RUNTIME_ONLY_LMB_DRAW_SMALL)
            .chain(RUNTIME_ONLY_VODKA9_DRAW)
            .chain(RUNTIME_ONLY_VODKA090_EXPERIMENTS)
            .chain(RUNTIME_ONLY_TEST_BUILD)
            .chain(RUNTIME_ONLY_LMB_JOBS)
            .chain(RUNTIME_ONLY_LMB_BARRIERS)
            .chain(RUNTIME_ONLY_INLINE_BIND)
            .chain(RUNTIME_ONLY_TUNE)
            .chain(RUNTIME_ONLY_RR_GAPS)
            .chain(RUNTIME_ONLY_CARD_MEMORY)
            .chain(RUNTIME_ONLY_PRESENT22)
            .chain(RUNTIME_ONLY_TICK_PACE)
            .chain(RUNTIME_ONLY_SL_CHAIN)
            .chain(RUNTIME_ONLY_STAGING)
            .chain(RUNTIME_ONLY_TEQUILA06)
            .chain(RUNTIME_ONLY_CARD_LIKE)
            .chain(RUNTIME_ONLY_LIGHTSPLIT090)
            .chain(RUNTIME_ONLY_VODKA090_MEM.iter().copied())
            .chain(RUNTIME_ONLY_COPIES090)
            .chain(RUNTIME_ONLY_MADE_AHEAD)
            .chain(RUNTIME_ONLY_VEH_POOL)
            .chain(RUNTIME_ONLY_PAD_MORE)
            // (2026-12-22.)
            .chain(RUNTIME_ONLY_OCCLUSION)
            .chain(RUNTIME_ONLY_TLS_DIRECT)
            .chain(RUNTIME_ONLY_THIN22)
            .chain(RUNTIME_ONLY_SUBMIT22)
            .chain(RUNTIME_ONLY_PRESENT_QUEUE)
            .chain(RUNTIME_ONLY_SAVES090)
            .chain(RUNTIME_ONLY_OUTPUT_SIZES)
            .chain(RUNTIME_ONLY_BENCH)
            .chain(RUNTIME_ONLY_CARRIERS)
            // (2026-12-23.)
            .chain(RUNTIME_ONLY_IDLE_BARRIERS)
            .chain(RUNTIME_ONLY_IDLE_COPY)
            .chain(RUNTIME_ONLY_IDLE2_RTBAR)
            .chain(RUNTIME_ONLY_IDLE2_MEASURE)
            .chain(RUNTIME_ONLY_CUT_DIAG)
            .chain(RUNTIME_ONLY_CUT_TIMER)
        {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
        for place in PLACES {
            assert!(!affects_blobs(OsStr::new(place)), "{place}");
        }
        // Whole names only: a longer name that starts with one still counts.
        assert!(affects_blobs(OsStr::new("CMAC_INPUT_SCRIPT_2")));
        assert!(affects_blobs(OsStr::new("CMAC_CAPTURE_WORLD")));
        // (MiniXS c057e8c, 2026-12-11: and one longer than `CMAC_CORES`.)
        assert!(affects_blobs(OsStr::new("CMAC_CORESX")));
        // (2026-12-22, when 16x filtering became the default: what the title's static samplers are
        // given is part of their pipelines' root signatures, so a change of either is another
        // manifest, and the preparation finds the pipelines to make.)
        assert!(affects_blobs(OsStr::new("CMAC_ANISO")));
        assert!(affects_blobs(OsStr::new("CMAC_MIP_BIAS")));
    }

    /// A run with its data, captures and input script somewhere else (as a
    /// test harness or a second install does) keeps the manifest.
    #[test]
    fn moving_cmacs_own_folders_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let mut moved = base.clone();
        moved.env.extend(blob_env(
            [
                ("CMAC_DATA_DIR", "D:\\runs\\a\\data"),
                ("CMAC_CAPTURE", "\"D:\\runs\\a\\cap\""),
                ("CMAC_INPUT_SCRIPT", "0:A;3:A"),
                ("CMAC_DLSS_PATH", "D:\\dlss"),
            ]
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        let entries = decode(&bytes, &moved.identity()).expect("a folder invalidated the manifest");
        assert_eq!(entries.get(&name(1)), Some(&name(2)));
        // A shader replacement folder still does.
        let mut replaced = base.clone();
        replaced.env.extend(blob_env([(OsString::from("CMAC_SHADER_REPLACE"), OsString::from("D:\\r"))].into_iter()));
        assert!(decode(&bytes, &replaced.identity()).is_none());
    }

    fn name(n: u8) -> [u8; 16] {
        [n; 16]
    }

    #[test]
    fn the_file_round_trips_and_reads_safely() {
        let identity = [7u8; IDENTITY];
        let entries = vec![(name(1), name(2)), (name(3), name(4)), (name(5), name(6))];
        let bytes = encode(&identity, entries.clone());
        assert_eq!(bytes.len(), HEADER + 3 * RECORD);
        let expected: Entries = entries.iter().copied().collect();
        assert_eq!(decode(&bytes, &identity), Some(expected.clone()));
        // Sorted: one content is one file.
        assert_eq!(bytes, encode(&identity, entries.iter().rev().copied().collect()));

        // A torn last record is left out.
        let mut torn = bytes.clone();
        torn.extend_from_slice(&[9; RECORD - 1]);
        assert_eq!(decode(&torn, &identity), Some(expected.clone()));

        // Another build's, another format's, or no manifest at all.
        assert_eq!(decode(&bytes, &[8u8; IDENTITY]), None);
        let mut magic = bytes.clone();
        magic[0] ^= 1;
        assert_eq!(decode(&magic, &identity), None);
        assert_eq!(decode(&bytes[..HEADER - 1], &identity), None);
        assert_eq!(decode(&bytes[..HEADER], &identity), Some(Entries::new()));

        // Of two records of one key, the later wins.
        let mut twice = bytes.clone();
        twice.extend_from_slice(&name(3));
        twice.extend_from_slice(&name(9));
        assert_eq!(decode(&twice, &identity).unwrap().get(&name(3)), Some(&name(9)));

        // A record of zeros is none (2026-12-22).
        let mut zeros = bytes.clone();
        zeros.extend_from_slice(&[0; RECORD]);
        assert_eq!(decode(&zeros, &identity), Some(expected.clone()));

        // Written whole and read back.
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("cmac-manifest-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        write_whole(&path, &bytes).unwrap();
        write_whole(&path, &twice).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), twice);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `CMAC_WARM_MANIFEST_WAITS`: in play a new entry is appended, written
    /// with the whole file (`0`) or kept back (`end`); an entry that no
    /// longer holds has the whole file written whichever it is.
    #[test]
    fn in_play_new_entries_are_appended_written_whole_or_kept_back_and_wrong_ones_never_wait() {
        assert_eq!(in_play_for(None), InPlay::Append);
        assert_eq!(in_play_for(Some("1")), InPlay::Append);
        for off in ["0", " OFF ", "false", "no"] {
            assert_eq!(in_play_for(Some(off)), InPlay::Whole, "{off}");
        }
        assert_eq!(in_play_for(Some(" End ")), InPlay::Wait);

        let modes = [None, Some(InPlay::Whole), Some(InPlay::Append), Some(InPlay::Wait)];
        let record = (name(1), name(2));
        let added = || {
            let mut state = State::new(Entries::new());
            state.entries.insert(record.0, record.1);
            state.changed(record.0, true);
            state
        };
        for in_play in modes {
            assert_eq!(State::new(Entries::new()).take_changes(in_play), None, "{in_play:?}: nothing changed");
        }
        assert_eq!(added().take_changes(Some(InPlay::Append)), Some(Save::Append(vec![record])));
        assert_eq!(added().take_changes(Some(InPlay::Whole)), Some(Save::Whole(vec![record])));
        assert_eq!(added().take_changes(Some(InPlay::Wait)), None);
        assert_eq!(added().take_changes(None), Some(Save::Whole(vec![record])));
        // Appended once.
        let mut once = added();
        assert!(once.take_changes(Some(InPlay::Append)).is_some());
        assert_eq!(once.take_changes(Some(InPlay::Append)), None);
        assert_eq!(once.take_changes(None), None, "the file has it");
        // After an append the end writes the file in its sorted order.
        once.tail = true;
        assert_eq!(once.take_changes(Some(InPlay::Append)), None);
        assert_eq!(once.take_changes(None), Some(Save::Whole(vec![record])));
        // `end`: as first handed in. What waited is written at the end.
        let mut waits = added();
        assert_eq!(waits.take_changes(Some(InPlay::Wait)), None);
        assert_eq!(waits.take_changes(Some(InPlay::Wait)), None, "still waits");
        assert_eq!(waits.take_changes(None), Some(Save::Whole(vec![record])));
        assert_eq!(waits.take_changes(None), None, "written");
        // An entry that no longer holds, and the new ones go with it.
        for in_play in modes {
            let mut wrong = added();
            wrong.changed(record.0, false);
            assert_eq!(wrong.take_changes(in_play), Some(Save::Whole(vec![record])), "{in_play:?}");
            assert_eq!(wrong.take_changes(None), None, "{in_play:?}: the new ones went with it");
        }
        // What asks for a save by itself: a change, but not for five minutes
        // after a failed write.
        let now = Instant::now();
        assert!(!State::new(Entries::new()).unsaved(now));
        assert!(added().unsaved(now));
        let mut wrong = State::new(Entries::new());
        wrong.changed(record.0, false);
        assert!(wrong.unsaved(now));
        let mut failed = added();
        failed.failed = Some(now);
        assert!(!failed.unsaved(now) && !failed.unsaved(now + RETRY_AFTER - Duration::from_secs(1)));
        assert!(failed.unsaved(now + RETRY_AFTER));
        failed.wrote(true);
        assert!(failed.unsaved(now), "a write went through");
        // What the next run does for a pipeline the file lacks: as without a manifest.
        assert_eq!(warm_decision(Mode::On, true, false, true), Warm::Normal);
        assert_eq!(warm_decision(Mode::Verify, true, false, true), Warm::Normal);
    }

    /// A manifest as [`load`] leaves it, in a folder of its own: with the
    /// file `found` there, if any. The folder is the caller's to remove.
    fn loaded_in(tag: &str, found: Option<&[u8]>) -> (Loaded, PathBuf) {
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("cmac-manifest-{tag}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let identity = [7u8; IDENTITY];
        let entries = match found {
            Some(bytes) => {
                std::fs::write(&path, bytes).unwrap();
                decode(bytes, &identity).unwrap_or_default()
            }
            None => Entries::new(),
        };
        (Loaded { mode: Mode::On, path, identity, state: Mutex::new(State::new(entries)) }, dir)
    }

    /// The pipeline `n` was described under the blob's name `n + 100`.
    fn described(loaded: &Loaded, n: u8) -> Record {
        let record = (name(n), name(n + 100));
        note_in(loaded, record.0, Some(&to_hex(&record.1)), false);
        record
    }

    fn saved(result: Option<io::Result<Saved>>) -> Option<Saved> {
        result.map(|result| result.expect("the save failed"))
    }

    /// The file as a run that is ended now leaves it.
    fn on_disk(loaded: &Loaded) -> Option<Entries> {
        decode(&std::fs::read(&loaded.path).ok()?, &loaded.identity)
    }

    /// A file ended at any byte of what was appended is the file before it
    /// and the whole records that went in.
    #[test]
    fn cut_at_any_byte_of_an_append_the_file_reads_as_the_one_before_and_the_whole_records() {
        let identity = [7u8; IDENTITY];
        let base: Vec<Record> = (1..=5).map(|n| (name(n), name(n + 100))).collect();
        let new: Vec<Record> = (6..=9).map(|n| (name(n), name(n + 100))).collect();
        let mut bytes = encode(&identity, base.clone());
        let whole = bytes.len();
        for (key, blob) in &new {
            bytes.extend_from_slice(key);
            bytes.extend_from_slice(blob);
        }
        for cut in whole..=bytes.len() {
            let kept = (cut - whole) / RECORD;
            let expected: Entries = base.iter().chain(&new[..kept]).copied().collect();
            assert_eq!(decode(&bytes[..cut], &identity), Some(expected), "cut at {cut}");
        }
        // Zeros where records were to be (a power cut): no entries, and the
        // records behind them are read.
        let mut zeros = encode(&identity, base.clone());
        zeros.extend_from_slice(&[0; 2 * RECORD]);
        zeros.extend_from_slice(&new[0].0);
        zeros.extend_from_slice(&new[0].1);
        let expected: Entries = base.iter().chain(&new[..1]).copied().collect();
        assert_eq!(decode(&zeros, &identity), Some(expected));
    }

    /// The saves of a run, as the blobs' writer makes them: whole at the
    /// start screen, appended in the world, whole at the end. Ended between
    /// any two writes, or at any byte of an append, the run leaves the file
    /// and every entry of the saves before; only the entries of the save
    /// that was being written can be missing.
    #[test]
    fn a_run_ended_at_any_moment_leaves_the_file_and_all_but_the_last_entries() {
        let (loaded, dir) = loaded_in("ended", None);
        let mut expected = Entries::new();
        assert_eq!(on_disk(&loaded), None, "a first run: no file yet");
        // At the start screen: the whole file.
        for n in 1..=40 {
            let (key, blob) = described(&loaded, n);
            expected.insert(key, blob);
        }
        assert_eq!(saved(save(&loaded, None)), Some(Saved { entries: 40, appended: None }));
        assert_eq!(on_disk(&loaded), Some(expected.clone()));
        assert_eq!(saved(save(&loaded, None)), None, "nothing new");
        assert_eq!(saved(save(&loaded, Some(InPlay::Append))), None, "nothing new");
        // In the world: each save puts its new entries behind the file's.
        let mut n = 40;
        for round in 0..9 {
            let before = std::fs::read(&loaded.path).unwrap();
            let earlier = expected.clone();
            let new = 1 + round % 4;
            for _ in 0..new {
                n += 1;
                let (key, blob) = described(&loaded, n);
                expected.insert(key, blob);
                // Ended before the save: the file of the save before.
                assert_eq!(on_disk(&loaded), Some(earlier.clone()));
            }
            assert_eq!(
                saved(save(&loaded, Some(InPlay::Append))),
                Some(Saved { entries: expected.len(), appended: Some(new) })
            );
            let after = std::fs::read(&loaded.path).unwrap();
            assert_eq!(after.len(), before.len() + new * RECORD);
            assert_eq!(after[..before.len()], before[..], "what the file had is not written again");
            assert_eq!(decode(&after, &loaded.identity), Some(expected.clone()));
            // Ended at any byte of this save.
            for cut in before.len()..after.len() {
                let left = decode(&after[..cut], &loaded.identity).expect("the file is lost");
                let whole = (cut - before.len()) / RECORD;
                assert_eq!(left.len(), earlier.len() + whole, "round {round}, cut at {cut}");
                assert!(earlier.iter().all(|(key, blob)| left.get(key) == Some(blob)), "an earlier entry is lost");
                assert!(left.iter().all(|(key, blob)| expected.get(key) == Some(blob)), "an entry never noted");
            }
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "appended to the file itself, no other");
        // The end: the whole file again, in its sorted order, once.
        assert_eq!(saved(save(&loaded, None)), Some(Saved { entries: expected.len(), appended: None }));
        let all: Vec<Record> = expected.iter().map(|(key, blob)| (*key, *blob)).collect();
        assert_eq!(std::fs::read(&loaded.path).unwrap(), encode(&loaded.identity, all));
        assert_eq!(saved(save(&loaded, None)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The run after one that was ended in the middle of an append: the torn
    /// record is cut off before more go behind it, so that none is read out
    /// of step.
    #[test]
    fn records_go_behind_a_torn_one_in_step() {
        let identity = [7u8; IDENTITY];
        let base: Vec<Record> = (1..=3).map(|n| (name(n), name(n + 100))).collect();
        let torn: Vec<Record> = (4..=6).map(|n| (name(n), name(n + 100))).collect();
        let later = (name(7), name(107));
        let whole = encode(&identity, base.clone());
        let mut bytes = whole.clone();
        for (key, blob) in &torn {
            bytes.extend_from_slice(key);
            bytes.extend_from_slice(blob);
        }
        let (loaded, dir) = loaded_in("torn", None);
        for cut in whole.len()..=bytes.len() {
            std::fs::write(&loaded.path, &bytes[..cut]).unwrap();
            assert!(append_records(&loaded.path, &identity, &[later]).unwrap());
            let kept = (cut - whole.len()) / RECORD;
            let expected: Entries = base.iter().chain(&torn[..kept]).chain([&later]).copied().collect();
            let file = std::fs::read(&loaded.path).unwrap();
            assert_eq!(file.len(), HEADER + (base.len() + kept + 1) * RECORD, "cut at {cut}");
            assert_eq!(decode(&file, &identity), Some(expected), "cut at {cut}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nothing is appended to what is no manifest of this build: the whole
    /// file is written instead, once, and appended to from then on.
    #[test]
    fn without_this_builds_file_the_first_save_in_play_writes_the_whole_one() {
        let other = encode(&[8u8; IDENTITY], vec![(name(50), name(51))]);
        let short = &other[..HEADER - 1];
        for (tag, found) in [("none", None), ("other", Some(&other[..])), ("short", Some(short))] {
            let (loaded, dir) = loaded_in(tag, found);
            assert!(!append_records(&loaded.path, &loaded.identity, &[(name(9), name(109))]).unwrap(), "{tag}");
            assert_eq!(found.map(<[u8]>::to_vec), std::fs::read(&loaded.path).ok(), "{tag}: left as it was");
            let first = described(&loaded, 1);
            assert_eq!(
                saved(save(&loaded, Some(InPlay::Append))),
                Some(Saved { entries: 1, appended: None }),
                "{tag}"
            );
            assert_eq!(std::fs::read(&loaded.path).unwrap(), encode(&loaded.identity, vec![first]), "{tag}");
            let second = described(&loaded, 2);
            assert_eq!(
                saved(save(&loaded, Some(InPlay::Append))),
                Some(Saved { entries: 2, appended: Some(1) }),
                "{tag}"
            );
            assert_eq!(on_disk(&loaded), Some([first, second].into_iter().collect()), "{tag}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// `CMAC_WARM_MANIFEST_WAITS=0` and `=end`, the two ways back: the whole
    /// file at every save in play, and none of the new entries before the end.
    #[test]
    fn switched_back_a_save_in_play_writes_the_whole_file_or_keeps_new_entries_back() {
        let base = encode(&[7u8; IDENTITY], vec![(name(1), name(101))]);
        for in_play in [InPlay::Whole, InPlay::Wait] {
            let (loaded, dir) = loaded_in("back", Some(&base));
            // Behind an appended record of another run, which the whole file sorts in.
            assert!(append_records(&loaded.path, &loaded.identity, &[(name(9), name(109))]).unwrap());
            state(&loaded).entries.insert(name(9), name(109));
            let unsorted = std::fs::read(&loaded.path).unwrap();
            let new = described(&loaded, 5);
            let all = encode(&loaded.identity, vec![(name(1), name(101)), new, (name(9), name(109))]);
            let in_the_world = saved(save(&loaded, Some(in_play)));
            let then = std::fs::read(&loaded.path).unwrap();
            match in_play {
                InPlay::Whole => {
                    assert_eq!(in_the_world, Some(Saved { entries: 3, appended: None }));
                    assert_eq!(then, all);
                    assert_eq!(saved(save(&loaded, None)), None, "written already");
                }
                _ => {
                    assert_eq!(in_the_world, None);
                    assert_eq!(then, unsorted, "not touched in play");
                    assert_eq!(saved(save(&loaded, None)), Some(Saved { entries: 3, appended: None }));
                    assert_eq!(std::fs::read(&loaded.path).unwrap(), all);
                }
            }
            // An entry that no longer holds is written in play by both.
            note_in(&loaded, name(5), Some(&to_hex(&name(77))), false);
            assert_eq!(saved(save(&loaded, Some(in_play))), Some(Saved { entries: 3, appended: None }));
            assert_eq!(on_disk(&loaded).unwrap().get(&name(5)), Some(&name(77)));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A save that fails keeps its entries for the next one, and asks for
    /// none by itself meanwhile.
    #[test]
    fn a_failed_append_keeps_its_entries_and_is_not_asked_for_again_by_itself() {
        let base = encode(&[7u8; IDENTITY], vec![(name(1), name(101))]);
        let (loaded, dir) = loaded_in("failed", Some(&base));
        // A folder where the file was: it opens as no file, and not as none.
        std::fs::remove_file(&loaded.path).unwrap();
        std::fs::create_dir(&loaded.path).unwrap();
        let new = described(&loaded, 2);
        assert!(state(&loaded).unsaved(Instant::now()));
        assert!(matches!(save(&loaded, Some(InPlay::Append)), Some(Err(_))));
        assert_eq!(state(&loaded).added, [new.0]);
        assert!(!state(&loaded).unsaved(Instant::now()));
        // The whole file fails there too, and keeps everything for the next.
        assert!(matches!(save(&loaded, None), Some(Err(_))));
        {
            let state = state(&loaded);
            assert!(state.dirty && !state.unsaved(Instant::now()));
        }
        std::fs::remove_dir(&loaded.path).unwrap();
        assert_eq!(saved(save(&loaded, Some(InPlay::Append))), Some(Saved { entries: 2, appended: None }));
        assert_eq!(on_disk(&loaded), Some([(name(1), name(101)), new].into_iter().collect()));
        // One went through: a new entry asks for its save again.
        described(&loaded, 3);
        assert!(state(&loaded).unsaved(Instant::now()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A whole write that was ended before its rename leaves the file as it
    /// was, beside a temporary one that the next whole write is not stopped by.
    #[test]
    fn a_whole_write_ended_before_its_rename_leaves_the_file_as_it_was() {
        let identity = [7u8; IDENTITY];
        let old = encode(&identity, vec![(name(1), name(101))]);
        let new = encode(&identity, vec![(name(1), name(101)), (name(2), name(102))]);
        let (loaded, dir) = loaded_in("renamed", Some(&old));
        // This process's own temporary name, and one of a process long gone.
        let own = loaded.path.with_file_name(format!("warm-manifest-v1.{}.tmp", std::process::id()));
        let gone = loaded.path.with_file_name("warm-manifest-v1.1.tmp");
        for cut in [0, 1, HEADER, new.len() - 1] {
            std::fs::write(&own, &new[..cut]).unwrap();
            std::fs::write(&gone, &new[..cut]).unwrap();
            assert_eq!(std::fs::read(&loaded.path).unwrap(), old, "cut at {cut}");
        }
        write_whole(&loaded.path, &new).unwrap();
        assert_eq!(std::fs::read(&loaded.path).unwrap(), new);
        assert!(!own.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_32_hex_digit_keys_and_names_are_kept() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        assert_eq!(hex16(key).map(|b| to_hex(&b)).as_deref(), Some(key));
        let mut entries = Entries::new();
        assert!(note_into(&mut entries, key, name));
        assert!(!note_into(&mut entries, key, name), "the same entry is no change");
        for bad in [
            "",
            "abc",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdé",
        ] {
            assert_eq!(hex16(bad), None, "{bad:?}");
            assert!(!note_into(&mut entries, bad, name));
            assert!(!note_into(&mut entries, key, bad));
        }
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
    }

    /// A name with this run's own static sampler places (`super::samplers`)
    /// is never kept: the next run would find this run's blob on disk under
    /// it and pass over a pipeline whose name by then is another.
    #[test]
    fn a_name_of_this_runs_own_is_never_kept_and_drops_the_entry() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        let later = "00112233445566778899aabbccddeeff";
        let mut entries = Entries::new();
        assert!(!described_into(&mut entries, key, Some(name), true), "nothing to drop");
        assert!(entries.is_empty());
        assert!(described_into(&mut entries, key, Some(name), false));
        assert!(!described_into(&mut entries, key, None, false), "no name leaves the entry");
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
        // Described again under this run's own name: the older entry goes.
        assert!(described_into(&mut entries, key, Some(later), true));
        assert!(entries.is_empty());
        assert!(!described_into(&mut entries, key, None, true));
        assert!(!described_into(&mut entries, "not a key", Some(name), true));
    }

    #[test]
    fn the_decision_passes_over_only_a_listed_blob_only_pipeline_on_disk() {
        for mode in [Mode::Off, Mode::On, Mode::Verify] {
            for warming in [false, true] {
                for listed in [false, true] {
                    for on_disk in [false, true] {
                        let expected = match (mode, warming && listed && on_disk) {
                            (Mode::On, true) => Warm::Skip,
                            (Mode::Verify, true) => Warm::Verify,
                            _ => Warm::Normal,
                        };
                        assert_eq!(
                            warm_decision(mode, warming, listed, on_disk),
                            expected,
                            "{mode:?} warming={warming} listed={listed} on_disk={on_disk}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_switch_reads_off_verify_and_on() {
        let mode = |value: Option<&str>| parse_mode(value.map(OsStr::new));
        for off in ["0", "off", "OFF", " false ", "no", "No", "0\r"] {
            assert_eq!(mode(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode(Some("verify")), Mode::Verify);
        assert_eq!(mode(Some(" Verify")), Mode::Verify);
        for on in [None, Some("1"), Some(""), Some(" "), Some("on"), Some("TRUE"), Some("yes")] {
            assert_eq!(mode(on), Mode::On, "{on:?}");
        }
        // Not one of the words: warned of, and on.
        for bogus in ["2", "disabled", "verify-all", "\"0\""] {
            assert_eq!(mode(Some(bogus)), Mode::On, "{bogus:?}");
        }
    }

    /// The cache packs' switches (`crate::cachepack`, 2026-12-22) name files beside the cache:
    /// setting either must not give the warm manifest another identity.
    #[test]
    fn the_cache_pack_switches_keep_the_manifest() {
        for name in [crate::cachepack::WRITE_ENV, crate::cachepack::READ_ENV, "cmac_cache_pack_read"] {
            assert!(!affects_blobs(OsStr::new(name)), "{name}");
        }
        // The stage that reads and writes them is a `CMAC_PRELOAD_` variable, as before.
        assert!(!affects_blobs(OsStr::new("CMAC_PRELOAD_STAGE")));
        // A name beside them is still part of the identity.
        assert!(affects_blobs(OsStr::new(&format!("{}_ELSE", crate::cachepack::WRITE_ENV))));
    }
}
