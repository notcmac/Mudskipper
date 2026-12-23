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
//! record is ignored; of two records of one key the later wins. It is written
//! whole, to a temporary name renamed over it, by whoever saves the list of
//! creations (`super::blobs::save_created`), when something changed.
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
use std::sync::{Mutex, OnceLock};

const FILE: &str = "warm-manifest-v1.bin";
const MAGIC: &[u8; 8] = b"VICMAN01";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
const VERSION: &[u8] = b"warm-manifest-v1";
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;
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
    // reservation, how lists are grouped into calls, the compiler fault guard, read limits,
    // XeSS frame generation and the swap chain's buffers. None reaches a pipeline's
    // description, so setting one for play and not for a preload pass keeps the manifest.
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
const RUNTIME_ONLY_VODKA_ROUND3: [&str; 13] = [
    "CMAC_VSYNC",
    "CMAC_WEATHER_FIX",
    "CMAC_KEPT_MIPS_MB",
    "CMAC_GAME_LANGUAGE",
    "CMAC_HIDE_PIPELINE_BANNER",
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
/// ("it takes 20mins plus to do all the pipeline shit before you play for the first time").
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
const RUNTIME_ONLY_UP8: [&str; 6] = [
    "CMAC_ALIAS_SHARE",
    "CMAC_COMMITTED_RT_PLACED_TEST",
    "CMAC_HEAP_FEED_EARLY",
    "CMAC_DISCARD_ZEROS",
    "CMAC_POOL_LET_GO",
    "CMAC_PRESENT_RELEASE_SCOPED",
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
const RUNTIME_ONLY_HOST18: [&str; 17] = [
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
const RUNTIME_ONLY_VODKA081: [&str; 13] = [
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
const RUNTIME_ONLY_RR: [&str; 10] = [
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
];
/// Nor do DLSS 5 neural rendering's runtime folders (`crate::dlss::nr`, 2026-12-19): where NGX looks
/// for its signed runtime and the openNR one, never a title pipeline. The launcher passes them on
/// every RTX card where they are installed, chosen or not, so F1 can turn DLSS 5 on mid-game.
const RUNTIME_ONLY_NR: [&str; 2] = ["CMAC_NR_PATH", "CMAC_NR_COMPAT_PATH"];
/// Nor do the DirectStorage store's plain zlib switches (vodka 0.8.1's streaming ports, 2026-12-20):
/// what the decoded-result store keeps, never a pipeline; the descriptor heap samplers' secondary bias; how many texture threads read uploads; idle lists' indirect buffers' cap; the tight-card copy reserve; the copy slabs' reuse, bins and budget gate; depth plane twins made at first use.
const RUNTIME_ONLY_STREAM081: [&str; 12] = ["CMAC_FED_DIRECT", "CMAC_RT_TRANSIENT_POOL", "CMAC_LAZY_DEPTH_TWINS", "CMAC_COPY_SLAB_REUSE", "CMAC_COPY_SLAB_BINS", "CMAC_COPY_SLAB_BUDGET", "CMAC_DSTORAGE_STORE_ZLIB", "CMAC_DSTORAGE_ZLIB_CAP_MB", "CMAC_SECONDARY_MIP_BIAS", "CMAC_TEXTURE_THREADS", "CMAC_IDLE_INDIRECT_CAP_MB", "CMAC_COPY_ADMIT_RESERVE_MB"];
/// Nor do vodka 0.8.1's CPU hot-path switches (2026-12-20): how a recorder keeps its transient
/// tables (bd4b7c7's `LARP_COMPACT_TRANSIENT_CACHE`, runtime-only there too), never a pipeline.
const RUNTIME_ONLY_CPU081: [&str; 1] = ["CMAC_COMPACT_TRANSIENT_CACHE"];
/// Nor do the input port's switches (lane inputa, 2026-12-22, from larp-more-better v0.8.1): the mouse
/// camera's feel and mixed input, read in `cmac_hle`'s input module, never a pipeline.
const RUNTIME_ONLY_INPUT_PORT: [&str; 3] = ["CMAC_MOUSE_PORT", "CMAC_MOUSE_CAMERA_SMOOTH", "CMAC_MIXED_INPUT"];
/// Nor do those with these prefixes.
// Reflex 2 Frame Warp's tuning and its DLL's folder (vodka 0.8.1's `LARP_FRAME_WARP` prefix;
// 2026-12-19): read at the present, no pipeline's description.
const RUNTIME_ONLY_PREFIXES: [&str; 4] = ["CMAC_PRELOAD_", "CMAC_LOG_", "CMAC_FRAME_WARP_", "CMAC_LATEWARP_PATH"];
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

struct State {
    entries: Entries,
    /// Changed since the file was read or written.
    dirty: bool,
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
    let (entries, found) = match std::fs::read(&path) {
        Ok(bytes) => match decode(&bytes, &identity) {
            Some(entries) => (entries, "this build's"),
            None => (Entries::new(), STALE),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Entries::new(), "none"),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
            (Entries::new(), "unreadable")
        }
    };
    let count = entries.len();
    let loaded = Loaded { mode, path, identity, state: Mutex::new(State { entries, dirty: false }) };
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
    let mut state = state(loaded);
    if described_into_bytes(&mut state.entries, key.0, name.as_deref(), run_own) {
        state.dirty = true;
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

/// Writes the manifest if it changed (`blobs::save_created`): the number of
/// entries written, `None` without a manifest or a change. A failed write
/// is tried again at the next save.
pub(crate) fn flush() -> Option<io::Result<usize>> {
    let loaded = MANIFEST.get()?;
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let entries: Vec<([u8; 16], [u8; 16])> = {
        let mut state = state(loaded);
        if !state.dirty {
            return None;
        }
        state.dirty = false;
        state.entries.iter().map(|(k, v)| (*k, *v)).collect()
    };
    let count = entries.len();
    let bytes = encode(&loaded.identity, entries);
    match write_whole(&loaded.path, &bytes) {
        Ok(()) => {
            tracing::debug!(
                entries = count,
                skipped = SKIPPED.load(Ordering::Relaxed),
                mismatched = MISMATCHED.load(Ordering::Relaxed),
                "pipeline warm manifest: written"
            );
            Some(Ok(count))
        }
        Err(e) => {
            state(loaded).dirty = true;
            Some(Err(e))
        }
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
        let (key, name) = record.split_at(16);
        if let (Ok(key), Ok(name)) = (key.try_into(), name.try_into()) {
            entries.insert(key, name);
        }
    }
    Some(entries)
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
        replacements: crate::shader_replace::identity(),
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
    // 2026-12-22. And an AMD card's second try with 32-lane forms while it is armed
    // (`CMAC_WAVE32_RETRY`), as `build` takes it in. Nothing where it is not (every NVIDIA card).
    if let Some(retry) = cmac_shader::emit::wave32_retry_key() {
        hash.update(b"wave32_retry:");
        hash.update(&retry);
    }
    *hash.finalize().as_bytes()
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
        // (vodka 0.8.1's CPU hot-path switches, 2026-12-20.)
        && !RUNTIME_ONLY_CPU081.contains(&key.as_str())
        // (The input port's, lane inputa, 2026-12-22.)
        && !RUNTIME_ONLY_INPUT_PORT.contains(&key.as_str())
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
            ("CMAC_HAPTICS_GAIN_DB", "-6"),
            ("CMAC_FSR_VERSION", "3.1"),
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
        }
        for knob in RUNTIME_ONLY
            .into_iter()
            .chain(RUNTIME_ONLY_VODKA_ROUND3)
            .chain(RUNTIME_ONLY_MINIXS_213)
            .chain(RUNTIME_ONLY_ROUND5)
            .chain(RUNTIME_ONLY_VODKA_ROUND5)
            .chain(RUNTIME_ONLY_ROUND5_PICTURE)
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
            .chain(RUNTIME_ONLY_CPU081)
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
}
