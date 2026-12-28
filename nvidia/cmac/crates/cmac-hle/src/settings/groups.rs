//! What is new in the engine (2026-12-22), in four groups, each with one switch that
//! turns all of it off, to find which piece a fault comes from. All four are on.
//! (They were rows in F1 and the launcher until 2026-12-23, the owner: (words left out)
//!. A `new_speed_work = 0` that an older
//! version left in the menu's file says nothing any more.)
//!
//! [`TABLE`] is the one place that says what belongs to which group: the
//! group, the switch, and the value that turns it off (what the build before
//! had). **A new switch is one line there.**
//!
//! When it is applied, and why that is early enough: `cmac run` calls
//! [`apply`] in `run::menu_choices`, directly after the rows of the menu's own
//! file became variables and before anything else of the run: the run guard,
//! the advisor, the mods, the title's image, the card and every thread come
//! after it. What `main` does before (the speed pack, the allocator, the
//! Direct3D runtime's place, the log, the process's name and icon, the
//! driver's shader heap) reads no switch of the table. The launcher's
//! preparation passes come by the same way, so they and the game agree.
//!
//! Who wins: the environment, then a row the player set by hand (it is in the
//! menu's file, so it is a variable by then), then the group, then the
//! engine's own default.

use std::path::Path;

/// One of the four groups.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// New, and only about speed.
    Speed,
    /// New, and changes the picture.
    Picture,
    /// New in how the world is read and kept.
    Streaming,
    /// The last pieces that went into the build.
    Newest,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::Speed, Group::Picture, Group::Streaming, Group::Newest];

    /// Its switch (`0` turns the group off).
    pub const fn switch(self) -> &'static str {
        match self {
            Group::Speed => "CMAC_NEW_SPEED_WORK",
            Group::Picture => "CMAC_NEW_PICTURE_WORK",
            Group::Streaming => "CMAC_NEW_STREAMING_WORK",
            Group::Newest => "CMAC_NEWEST_SPEED_WORK",
        }
    }

    /// Whether it is off in this run, once [`apply`] has been here.
    pub fn is_off(self) -> bool {
        std::env::var(self.switch()).is_ok_and(|v| off_word(&v))
    }
}

use Group::{Newest, Picture, Speed, Streaming};

/// What each group turns off: the group, the switch, its off value.
/// (Not here on purpose: guards against crashes, saves, input repairs, tidying
/// up and the log: `CMAC_HEAP_PASS_SETTLE` and `CMAC_COMMIT_GIVE_BACK` are such
/// guards. Nor what stays off: `CMAC_FEED_MERGE`, `CMAC_ASYNC_PRELUDE_SPLIT`,
/// `CMAC_RT_COMPACT_PREBUILT`, `CMAC_INLINE_GRAPHICS_BIND`, `CMAC_INLINE_COMPUTE_BIND`,
/// `CMAC_DRIVER_CACHE_WARM=auto`, the second shader translator and Frame Warp itself.
/// Varied weather is an option of the settings file: its
/// default follows the picture group by itself, `crate::weather::varied`.)
pub const TABLE: &[(Group, &str, &str)] = &[
    // ---- Speed. From LARP More Better v0.8.1 (`title_opt.rs`, `spinfix.rs`, `joinwake.rs`).
    (Speed, "CMAC_PSO_CACHE", "0"),
    (Speed, "CMAC_CAS_TO_LOCK_ADD", "0"),
    (Speed, "CMAC_DIV4_PATCH", "0"),
    (Speed, "CMAC_FAST_TANF", "0"),
    (Speed, "CMAC_FAST_SCAN_4DA9EC0", "0"),
    (Speed, "CMAC_TTAS_SPINFIX", "0"),
    (Speed, "CMAC_JOIN_WAKE", "0"),
    (Speed, "CMAC_JOINWAKE_5DF640", "0"),
    (Speed, "CMAC_MAIN_PRIO", "0"),
    (Speed, "CMAC_WIDE_SMALL", "0"),
    (Speed, "CMAC_DSP_SILENCE_SKIP", "0"),
    (Speed, "CMAC_THREAD_ROLES", "0"),
    // From vodka v0.9.0: what is let go and made, on threads of its own and with short locks.
    (Speed, "CMAC_RELEASE_LATER", "0"),
    (Speed, "CMAC_HEAP_SHORT_LOCKS", "0"),
    (Speed, "CMAC_READBACK_COMMON", "0"),
    (Speed, "CMAC_CARD_PRELUDE", "0"),
    (Speed, "CMAC_LAYOUT_JOIN", "0"),
    (Speed, "CMAC_ALIAS_FEWEST_APART", "0"),
    // From vodka v0.9.0: the frame's clock, its presents and Reflex.
    (Speed, "CMAC_FRAME_PACING", "0"),
    (Speed, "CMAC_FRAME_CLOCK_KEEP", "0"),
    (Speed, "CMAC_FLIP_REBASE", "0"),
    (Speed, "CMAC_VSYNC_CAPS", "0"),
    (Speed, "CMAC_REFLEX_SIM_END", "0"),
    (Speed, "CMAC_TICK_PACE", "0"),
    (Speed, "CMAC_SL_SWAP_CHAIN", "always"),
    // From tequila v0.6.0: the card's clocks stay up behind menus.
    (Speed, "CMAC_CARD_AWAKE", "0"),
    (Speed, "CMAC_SL_REARM", "0"),
    (Speed, "CMAC_SL_REFLEX_SLEEP", "1"),
    (Speed, "CMAC_PRESENT_MAX_INFLIGHT", "0"),
    (Speed, "CMAC_SWAP_BUFFERS", "2"),
    // From vodka v0.9.0: the translation of the draw lists and the copies of title memory.
    (Speed, "CMAC_THIN_SCHEDULER", "cmac"),
    (Speed, "CMAC_SUBRENDER_DEFER_WAKE", "0"),
    (Speed, "CMAC_UNLOCK_COPY_OFFLOCK", "0"),
    (Speed, "CMAC_READ_SLOTS", "0"),
    (Speed, "CMAC_OWNED_MEMO", "0"),
    (Speed, "CMAC_FED_DIRECT_PACK", "0"),
    (Speed, "CMAC_GEOMETRY_HEAPS", "0"),
    (Speed, "CMAC_PIECES_READ_IN_PLACE", "0"),
    (Speed, "CMAC_GEOMETRY_FULLEST_FIRST", "0"),
    // From LARP More Better v0.8.1: the occlusion test, what is made ahead, thread-local reads.
    (Speed, "CMAC_OCCLUSION_AVX512", "0"),
    (Speed, "CMAC_COPY_SLABS", "0"),
    (Speed, "CMAC_ONE_MAKER", "0"),
    (Speed, "CMAC_BUFFER_AHEAD", "0"),
    (Speed, "CMAC_CARD_POOL", "0"),
    (Speed, "CMAC_NEXT_HEAP_AHEAD", "0"),
    (Speed, "CMAC_TLS_DIRECT", "0"),
    // 2026-12-23. An AMD card's wave votes on conditions alike in every lane, folded (part of the
    // shaders' key while on; never on NVIDIA, `cmac_shader::emit::vote_fold`).
    (Speed, "CMAC_VOTE_FOLD", "0"),
    // From vodka v0.9.0: the process and its audio threads.
    (Speed, "CMAC_DISABLE_ECOQOS", "0"),
    (Speed, "CMAC_AUDIO_CORES", "all"),
    // ---- Picture.
    (Picture, "CMAC_SECONDARY_MIP_BIAS", "off"),
    (Picture, "CMAC_ANISO", "0"),
    (Picture, "CMAC_RR_RAW", "0"),
    (Picture, "CMAC_SHARPEN_BRIGHT_LIGHT", "0"),
    (Picture, "CMAC_HAIR_TILE_SHADOWS", "0"),
    (Picture, "CMAC_TREE_QUALITY_HOOK", "0"),
    (Picture, "CMAC_WATER_DISTURBER_ORDER", "0"),
    (Picture, "CMAC_RT_ULTRA_FIXES", "0"),
    (Picture, "CMAC_RR_WATER", "0"),
    (Picture, "CMAC_RR_AUTO_EXPOSURE", "1"),
    (Picture, "CMAC_LIGHT_62EB", "0"),
    (Picture, "CMAC_LIGHT_SMOKE_CLEAN", "0"),
    // Pictures of another size than 2560x1440.
    (Picture, "CMAC_OUTPUT_SIZES", "0"),
    // Streamline's frame generation without its picture without the interface.
    (Picture, "CMAC_SL_HUDLESS", "0"),
    // DLSS and Ray Reconstruction, from vodka v0.9.0.
    (Picture, "CMAC_DLSS_PRESET_AUTO", "0"),
    (Picture, "CMAC_RR_PREWARM_SR", "0"),
    (Picture, "CMAC_DLSS_KEEP_SR", "1"),
    (Picture, "CMAC_RR_HOLD_FRAMES", "0"),
    (Picture, "CMAC_RR_MENU_PLAIN", "0"),
    (Picture, "CMAC_RR_FREE_GUIDES", "0"),
    (Picture, "CMAC_SHARPEN_TRIM", "0"),
    (Picture, "CMAC_SHARPEN_DIRECT", "0"),
    // Frame Warp by depth, and More Better's own warp where NVIDIA's cannot run.
    (Picture, "CMAC_FRAME_WARP_PARALLAX", "0"),
    (Picture, "CMAC_FRAME_WARP_BACKEND", "ngx"),
    // (These two are part of the shaders' key: the preparation makes 37 programs again.)
    (Picture, "CMAC_LOCAL_WAVE_BODY", "0"),
    (Picture, "CMAC_WIDE_TILES", "0"),
    // ---- Streaming. Reading from the disk.
    (Streaming, "CMAC_DSTORAGE_LOW_IO_PRIO", "0"),
    (Streaming, "CMAC_DSTORAGE_FAST_EMPTY_PROBE", "0"),
    (Streaming, "CMAC_DSTORAGE_STORE_ZLIB", "1"),
    (Streaming, "CMAC_DSTORAGE_BARRIER_PRIO", "0"),
    (Streaming, "CMAC_DSTORAGE_LAND_PROTECT", "0"),
    (Streaming, "CMAC_DSTORAGE_OWN_LOCK", "0"),
    (Streaming, "CMAC_DSTORAGE_SPARES", "0"),
    (Streaming, "CMAC_DSTORAGE_STORE_YIELD", "0"),
    (Streaming, "CMAC_DSTORAGE_ZLIB_RECLAIM", "0"),
    // Streamed textures and the memory they are kept in.
    (Streaming, "CMAC_MIPS_PRECREATE", "0"),
    (Streaming, "CMAC_STREAM_KEEP_COMMIT", "0"),
    (Streaming, "CMAC_STREAM_AUTO_HALF", "0"),
    (Streaming, "CMAC_PLACED_UNMAP_EVICT", "0"),
    (Streaming, "CMAC_PLACED_DROP_EVICT", "0"),
    (Streaming, "CMAC_LINGER_TWO_PHASE", "0"),
    (Streaming, "CMAC_BUFFER_SEQ_ISOLATE", "0"),
    (Streaming, "CMAC_TEXEVENTS_DEFER_BLOCKED", "0"),
    (Streaming, "CMAC_WARM_MANIFEST_WAITS", "0"),
    // ---- The last pieces that went in.
    // The title's job workers and the buffers a thread remembers.
    (Newest, "CMAC_JOB_FUTEX", "0"),
    (Newest, "CMAC_PHASE_AWARE_SPIN", "0"),
    (Newest, "CMAC_SYSDEP_QUEUE_WAKE", "0"),
    (Newest, "CMAC_LOCK_SHARD", "0"),
    // vodka v0.9.0's draw path.
    (Newest, "CMAC_TRANSIENT_KEEP_ON_STREAM", "0"),
    (Newest, "CMAC_CARRY_STREAM_ISOLATE", "0"),
    (Newest, "CMAC_STAND_PREFETCH", "0"),
    (Newest, "CMAC_DEPTH_READ_STICKY", "0"),
    (Newest, "CMAC_DESCRIPTOR_COARSE_STRIPES", "0"),
    (Newest, "CMAC_DESC_READ_YIELD", "0"),
    (Newest, "CMAC_DESCRIPTOR_SINGLE_PASS", "0"),
    (Newest, "CMAC_COPY_SIMPLE_FAST_WRITE", "0"),
    (Newest, "CMAC_VIEW_CACHE_HOST_KEY", "0"),
    (Newest, "CMAC_BIND_UNIFIED", "0"),
    (Newest, "CMAC_PROMOTED_CONTENT_REPLAY", "0"),
    (Newest, "CMAC_STAGE_QUICK_META", "0"),
    (Newest, "CMAC_PIPELINE_FLAGS", "0"),
    // Several title lists of one submission in one host list, vodka v0.9.0's carriers.
    (Newest, "CMAC_CARRIERS", "0"),
    // Ours: binds that write no memory the other recording threads write.
    (Newest, "CMAC_LEAN_BINDS", "0"),
    (Newest, "CMAC_TABLES_AT_FILL", "0"),
    // LARP More Better v0.8.1's small savings in a draw.
    (Newest, "CMAC_HELD_LATELY_64", "0"),
    (Newest, "CMAC_DRAW_BORROW_FED", "0"),
    (Newest, "CMAC_CONSTANTS_ONCE", "0"),
    (Newest, "CMAC_FEED_KEEP_UPLOAD", "0"),
    (Newest, "CMAC_HEAPFEED_FAST_COPY", "0"),
    (Newest, "CMAC_STAGE_ELIDE", "0"),
    (Newest, "CMAC_OWN_TABLE_CACHE", "0"),
    (Newest, "CMAC_MIPS_READ_POOL", "0"),
    (Newest, "CMAC_TWIN_ASKED_GATE", "0"),
    (Newest, "CMAC_PLACED_SRV_CACHE", "0"),
    (Newest, "CMAC_ENTRY_BUSY_DIRECT", "0"),
    (Newest, "CMAC_STAGE_FAST", "0"),
    (Newest, "CMAC_DESC_SHAPE_FAST", "0"),
    (Newest, "CMAC_DESCRIPTOR_STRIPES", "0"),
    (Newest, "CMAC_WATCH_BUCKETS", "0"),
    (Newest, "CMAC_ALLOCATOR_TRIM", "0"),
    // The title's graphics heap and larger buffers written straight into card memory.
    (Newest, "CMAC_REBAR_FED_HEAP", "0"),
    (Newest, "CMAC_HEAPFEED_COALESCE", "0"),
    (Newest, "CMAC_HEAPFEED_SHARD_INFLIGHT", "0"),
    (Newest, "CMAC_HEAPFEED_FAST", "0"),
    (Newest, "CMAC_HEAP_SAME", "0"),
    (Newest, "CMAC_OBJECT_DIRECT", "0"),
    (Newest, "CMAC_UNLOCK_SKIP_UNCHANGED", "0"),
    (Newest, "CMAC_OBJECT_SAME", "0"),
    // Ray tracing: recording the builds, and the triangles from NVIDIA's driver.
    (Newest, "CMAC_OPT_RT_PREBUILD_MEMO", "0"),
    (Newest, "CMAC_OPT_RT_KEPT_PLACE", "0"),
    (Newest, "CMAC_OPT_RT_ONE_READ", "0"),
    (Newest, "CMAC_OPT_RT_SAID_LOCAL", "0"),
    (Newest, "CMAC_RT_NVAPI_NATIVE", "0"),
    (Newest, "CMAC_RT_NVAPI_ELIDE_COPIES", "0"),
    (Newest, "CMAC_RT_SCOPED_BARRIERS", "0"),
    // Pipelines, barriers, indirect dispatches, copies, Reflex's markers and presents.
    (Newest, "CMAC_INLINE_COMPUTE_V2", "0"),
    (Newest, "CMAC_CANON_ROOT", "0"),
    (Newest, "CMAC_COPYBACK_GROUPS", "0"),
    (Newest, "CMAC_CLAMP_SCOPED", "0"),
    (Newest, "CMAC_DEEP_BARRIERS", "0"),
    (Newest, "CMAC_COPY_BATCH_BARRIERS", "0"),
    (Newest, "CMAC_SAFECOPY_SSE2_CUTOFF", "0"),
    (Newest, "CMAC_INDIRECT_ADAPTIVE_SPLIT", "0"),
    (Newest, "CMAC_CLAMP_HOIST", "0"),
    (Newest, "CMAC_SPLIT_REFLECTIONS", "0"),
    (Newest, "CMAC_REFLEX_PAIRED_MARKS", "0"),
    (Newest, "CMAC_PRESENT_QUEUE", "0"),
    // What vodka v0.9.0 and LARP More Better have off and this build turned on last (2026-12-22).
    (Newest, "CMAC_THIN_ADAPTIVE_SHED", "0"),
    (Newest, "CMAC_QUEUE_COALESCE", "0"),
    (Newest, "CMAC_PRELUDE_UPLOADS", "0"),
    (Newest, "CMAC_TEXTURE_ASYNC_UPLOAD", "0"),
    (Newest, "CMAC_POOL_PACK", "0"),
    (Newest, "CMAC_SAFECOPY_COMPACT", "0"),
    (Newest, "CMAC_TRANSIENT_SKIP_RETIRED", "0"),
    (Newest, "CMAC_SUBRENDER_SKIP_YIELD", "0"),
    (Newest, "CMAC_SUBRENDER_TARGETED_WAKE", "0"),
    (Newest, "CMAC_SUBRENDER_LATE_PRODUCER", "0"),
    (Newest, "CMAC_SUBRENDER_WAVE_BOOST", "0"),
    (Newest, "CMAC_REFLEX_TIGHT_PRESENT", "0"),
    (Newest, "CMAC_JOIN_WAKE_LEAN", "0"),
    // The card's memory.
    (Newest, "CMAC_BUDGET_ZERO_UNKNOWN", "0"),
    (Newest, "CMAC_FG_HEADROOM", "0"),
    (Newest, "CMAC_FEATURE_RESERVE", "0"),
    (Newest, "CMAC_KEPT_FOLLOW", "0"),
    (Newest, "CMAC_KEPT_HOLES", "auto"),
    (Newest, "CMAC_COMPACT_TEXTURES", "0"),
    (Newest, "CMAC_RESIDENCY_AS_WINDOWS", "0"),
    (Newest, "CMAC_VRAM_TRIM", "0"),
    (Newest, "CMAC_STREAM_POOL_RAISE", "0"),
    (Newest, "CMAC_STREAM_POOL_HOLD", "0"),
    // (The AMD speed plan's p17-a4: off with the rest of the card-memory pieces; AMD only already.)
    (Newest, "CMAC_AMD_KEPT_MIPS_DEFAULT", "0"),
    // ---- 2026-12-23. The learning library and the self-tuning shaders (the learning plan's §0b,
    // §2.2), each one switch on every card (`cmac_gpu::new_work`). Held in both lists below until
    // their gates pass; `apply` writes none of them: `new_work` reads the lists and the group.
    (Streaming, "CMAC_LIBRARY", "0"),
    (Speed, "CMAC_TUNE", "0"),
    (Speed, "CMAC_CONST_LEARN", "0"),
    (Speed, "CMAC_LDS_AUTO_TRIM", "0"),
    // The tuning's pixel programs (§5b): nothing without `CMAC_TUNE`; no row of its own in the
    // launcher ("Tune my PC" takes draws while it is on). Folded into `CMAC_TUNE` (removed) once
    // it is on by default on both makers.
    (Speed, "CMAC_TUNE_DRAWS", "0"),
];

/// The switches of [`TABLE`] that stay at their off value on an AMD card
/// until they were tried on one (2026-12-23). One engine plays on every card
/// since that day, and the AMD side was tested in game without any of the four
/// groups. What only saves the processor work, reads from the disk or changes
/// the game's own code is the same on both makers and stays on. These change
/// what the card is told: how many barriers it waits at and for what, which
/// lists go to it together, where its memory lies, and shader code written for
/// waves of 32 lanes. A fault in one is a flicker or a lost device, and one
/// maker's driver forgives what another's does not.
/// `CMAC_AMD_NEW_WORK=1` puts all of them on, as on NVIDIA; a switch given by
/// itself wins over this list, so each can be tried alone.
/// (`CMAC_CANON_ROOT` has the same rule of its own, `cmac_gpu::pipeline`.)
pub const NOT_YET_ON_AMD: &[&str] = &[
    // Fewer or narrower barriers.
    "CMAC_CLAMP_SCOPED",
    "CMAC_CLAMP_HOIST",
    "CMAC_INDIRECT_ADAPTIVE_SPLIT",
    "CMAC_DEEP_BARRIERS",
    "CMAC_COPY_BATCH_BARRIERS",
    "CMAC_COPYBACK_GROUPS",
    "CMAC_DEPTH_READ_STICKY",
    "CMAC_RT_SCOPED_BARRIERS",
    // What goes to the card together, and on which queue. (CMAC_CARRIERS left this list
    // 2026-12-25, the cut plan: with CMAC_DEFER_LISTS, CMAC_CONTAINER_INDEX and
    // CMAC_LIGHT_ROLE_AT_MAKE, six Benchmark flights on an RX 7900 XTX, +0.3-0.7 fps and a 0.1%
    // low of 30.4-32.5 against 26.6-27.4, pictures the same within noise.)
    "CMAC_QUEUE_COALESCE",
    "CMAC_PRELUDE_UPLOADS",
    "CMAC_TEXTURE_ASYNC_UPLOAD",
    "CMAC_CARD_PRELUDE",
    "CMAC_PRESENT_QUEUE",
    // Where things lie in the card's memory.
    "CMAC_REBAR_FED_HEAP",
    "CMAC_OBJECT_DIRECT",
    "CMAC_POOL_PACK",
    "CMAC_ALIAS_FEWEST_APART",
    "CMAC_CARD_POOL",
    // Shader code and what it binds.
    "CMAC_INLINE_COMPUTE_V2",
    "CMAC_LOCAL_WAVE_BODY",
    "CMAC_LIGHT_62EB",
    // 2026-12-23 (lighting fix #4): until the RGA gate on 39f0e9aeb156a61c and one off/on drive.
    "CMAC_VOTE_FOLD",
    // The learning library and the self-tuning shaders (2026-12-23): each until its gate
    // passes (the learning plan's Gates 0, A, B and C); a gate passed is one line deleted here.
    // The trim came back 2026-12-23: a user drive with it on lost the card (cause not found).
    // The library left 2026-12-24 (the owner: on by default on AMD), its 15-minute drive not
    // run: the Gate A hang was never pinned on it, and two clean drives ran without it.
    "CMAC_LDS_AUTO_TRIM",
    "CMAC_CONST_LEARN",
    "CMAC_TUNE",
    // The tuning's pixel programs: until Gate B-px. (Held in play only: a "Tune my PC" session,
    // `CMAC_TUNE=session`, takes them on an AMD card, `cmac_gpu::new_work`, 2026-12-24.)
    "CMAC_TUNE_DRAWS",
];

/// The switch that puts [`NOT_YET_ON_AMD`] on.
pub const AMD_ALL: &str = cmac_gpu::new_work::AMD_ALL;

/// The switches of [`TABLE`] that stay at their off value on every card that is
/// not AMD's (NVIDIA's, Intel's, an unknown one) until a tester tried them there
/// (2026-12-23, the learning plan's §0b). The mirror of [`NOT_YET_ON_AMD`]:
/// `CMAC_NVIDIA_NEW_WORK=1` puts all of them on; a switch given by itself wins.
/// To make one the NVIDIA default: delete its line here, with a release note.
/// The list and [`NVIDIA_ALL`] are removed when the last line goes. Its switches
/// are the learning parts only, which `apply` never writes: `cmac_gpu::new_work`
/// reads this list itself, so another card's environment stays as before.
pub const NOT_YET_ON_NVIDIA: &[&str] = &[
    "CMAC_LDS_AUTO_TRIM", // C2
    "CMAC_LIBRARY",       // A
    "CMAC_CONST_LEARN",   // C1
    "CMAC_TUNE",          // B
    "CMAC_TUNE_DRAWS",    // B's pixel programs (§5b)
];

/// The switch that puts [`NOT_YET_ON_NVIDIA`] on (ignored on an AMD card).
pub const NVIDIA_ALL: &str = cmac_gpu::new_work::NVIDIA_ALL;

/// The launcher's master toggle "Adaptive Engine" (2026-12-23): `0` holds every learning part
/// off on every card, `1` on a card that is not AMD's is [`NVIDIA_ALL`] (`cmac_gpu::new_work`).
pub const ADAPTIVE: &str = cmac_gpu::new_work::ADAPTIVE;

/// Which held-back list applies on this card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Holds {
    /// [`NOT_YET_ON_AMD`].
    Amd,
    /// [`NOT_YET_ON_NVIDIA`]: every card that is not AMD's.
    NotAmd,
}

impl Holds {
    fn list(self) -> &'static [&'static str] {
        match self {
            Holds::Amd => NOT_YET_ON_AMD,
            Holds::NotAmd => NOT_YET_ON_NVIDIA,
        }
    }

    fn all_switch(self) -> &'static str {
        match self {
            Holds::Amd => AMD_ALL,
            Holds::NotAmd => NVIDIA_ALL,
        }
    }
}

/// The list that holds in this run: the card's maker's, unless its "all"
/// switch is on. `all`: reads that switch's value.
/// (On a card that is not AMD's, the launcher's "Adaptive Engine" on, [`ADAPTIVE`]`=1`, is that
/// card's "all" switch too.)
fn holds_back(amd: impl FnOnce() -> bool, all: impl Fn(&str) -> Option<String>) -> Option<Holds> {
    let holds = if amd() { Holds::Amd } else { Holds::NotAmd };
    // (An on word only, as `cmac_gpu::new_work` reads these: any other word counts as unset there.)
    let on = |name: &str| all(name).is_some_and(|v| on_word(&v));
    let all_on = on(holds.all_switch()) || (holds == Holds::NotAmd && on(ADAPTIVE));
    (!all_on).then_some(holds)
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The value the switch `first` of a start row has on this card where nothing
/// else says ([`NOT_YET_ON_AMD`], [`NOT_YET_ON_NVIDIA`]); `None`: the row's own
/// first value. A switch in neither list never asks the card.
pub(super) fn held_back(first: Option<&str>) -> Option<&'static str> {
    let switch = first.filter(|s| NOT_YET_ON_AMD.contains(s) || NOT_YET_ON_NVIDIA.contains(s))?;
    let off = TABLE.iter().find(|(_, s, _)| *s == switch).map(|t| t.2)?;
    // (A learning part with the launcher's "Adaptive Engine" off: off, whatever the card.)
    if cmac_gpu::new_work::Part::of_switch(switch).is_some() && env_value(ADAPTIVE).is_some_and(|v| off_word(&v)) {
        return Some(off);
    }
    let held = holds_back(cmac_gpu::hwinfo::amd_card, env_value).filter(|h| h.list().contains(&switch))?;
    // 2026-12-28 (to-do item 10): the tuning held on an AMD card runs as `saved` where the AMD
    // default says so (`cmac_gpu::new_work`'s rule, `mudskipper_menu::amd_defaults`): shown so.
    if held == Holds::Amd && switch == "CMAC_TUNE" && saved_tuning_shown(env_value) {
        return Some("saved");
    }
    Some(off)
}

/// Whether the AMD default puts saved tuning in play (its switch, else its one default line).
fn saved_tuning_shown(env: impl Fn(&str) -> Option<String>) -> bool {
    use mudskipper_menu::amd_defaults::{TUNE_SAVED_SWITCH, tune_saved_in_play};
    tune_saved_in_play(env(TUNE_SAVED_SWITCH).as_deref())
}

/// Hands the held-back lists and the groups that are off to `cmac_gpu::new_work`,
/// which decides the learning parts by them (and writes nothing into the
/// environment for them). `off`: whether a group is off.
fn publish_with(off: impl Fn(Group) -> bool) {
    cmac_gpu::new_work::use_lists(NOT_YET_ON_AMD, NOT_YET_ON_NVIDIA, |switch| in_a_group_off(&off, switch));
}

/// Whether `switch` belongs to a group that is off.
fn in_a_group_off(off: impl Fn(Group) -> bool, switch: &str) -> bool {
    TABLE.iter().any(|&(g, s, _)| s == switch && off(g))
}

/// [`publish_with`] for a run without the menu's file (the command line's
/// translation): a group is off by its variable alone.
pub fn publish() {
    publish_with(Group::is_off);
}

/// The rows of a single switch that a group turns off too: the row's key, the
/// group, and the row's value then. While the group is off and the row was not
/// set by hand, the row shows this value: what the game does.
/// (The launcher's twin: `launcher::cmac::test_build` `ROWS`.)
pub const ROWS: &[(&str, Group, &str)] = &[
    ("texture_sharpness", Picture, "off"),
    ("aniso16", Picture, "0"),
    ("hair_tile_shadows", Picture, "0"),
    ("rr_raw", Picture, "0"),
    ("thread_roles", Speed, "0"),
    ("frame_pacing", Speed, "0"),
    ("thin_scheduler", Speed, "cmac"),
    ("occlusion_avx512", Speed, "0"),
    ("next_heap_ahead", Speed, "0"),
    ("tls_direct", Speed, "0"),
    ("job_futex", Newest, "0"),
    ("sysdep_queue_wake", Newest, "0"),
    ("lock_shard", Newest, "0"),
    ("rt_nvapi_native", Newest, "0"),
    ("inline_compute_v2", Newest, "0"),
    // (The learning parts, as `cmac_gpu::new_work` turns them off with their group; the loading
    // ahead has no group of its own: it rests at the library's value, `extra::resting`.)
    ("library", Streaming, "0"),
    ("shader_tuning", Speed, "0"),
    ("const_learn", Speed, "0"),
    ("lds_auto_trim", Speed, "0"),
];

/// The group that turns the row `key` off too, and the row's value then.
pub(super) fn of_row(key: &str) -> Option<(Group, &'static str)> {
    ROWS.iter().find(|(row, ..)| *row == key).map(|&(_, group, value)| (group, value))
}

/// Whether `value` turns a group off (every other value leaves it on).
pub(super) fn off_word(value: &str) -> bool {
    ["0", "off", "false", "no"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// Whether `value` is an on word (`1`, `on`, `true`, `yes`): the all switches and the
/// launcher's "Adaptive Engine" are on by these only (`cmac_gpu::new_work`).
fn on_word(value: &str) -> bool {
    ["1", "on", "true", "yes"].iter().any(|w| value.trim().eq_ignore_ascii_case(w))
}

/// What the groups that are off set: every switch of theirs that is not given;
/// and with `held` those of its list in the groups that are on. Never a learning
/// part's switch (`cmac_gpu::new_work::Part`): those read the lists and the
/// groups themselves.
fn sets(off: impl Fn(Group) -> bool, held: Option<Holds>, given: impl Fn(&str) -> bool) -> Vec<(Group, &'static str, &'static str)> {
    let goes = |group, switch| off(group) || held.is_some_and(|h| h.list().contains(&switch));
    let learning = |switch| cmac_gpu::new_work::Part::of_switch(switch).is_some();
    TABLE.iter().copied().filter(|&(group, switch, _)| goes(group, switch) && !given(switch) && !learning(switch)).collect()
}

/// Puts the groups that are off into the environment (see the head of this
/// file for when). `menu`: the title's settings file, beside which the menu's
/// own file lies.
pub fn apply(menu: &Path) {
    let off = Group::ALL.map(Group::is_off);
    // Given: in the environment, or by a row of its own that the menu's file has.
    let given = |name: &str| {
        super::env_chooses(std::env::var_os(name).as_deref())
            || ROWS.iter().any(|(key, ..)| {
                super::extra::start(key).is_some_and(|i| super::extra::STARTS[i].first == Some(name))
                    && super::menu_value(menu, key).is_some_and(|v| !v.trim().is_empty())
            })
    };
    publish_with(|g| off[g as usize]);
    let held = holds_back(cmac_gpu::hwinfo::amd_card, env_value);
    let set = sets(|g| off[g as usize], held, given);
    for &(_, switch, value) in &set {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var(switch, value) };
        super::set_by_menu(switch);
    }
    for group in Group::ALL.into_iter().filter(|g| off[*g as usize]) {
        let names: Vec<String> = set.iter().filter(|(g, ..)| *g == group).map(|(_, s, v)| format!("{s}={v}")).collect();
        println!("settings       new engine features: {}=0: {}", group.switch(), names.join(" "));
    }
    let later: Vec<&str> = set.iter().filter(|(g, ..)| !off[*g as usize]).map(|(_, s, _)| *s).collect();
    if held == Some(Holds::Amd) && !later.is_empty() {
        println!("settings       new engine features: not yet on for AMD cards ({AMD_ALL}=1 for all, or one by its own name): {}", later.join(" "));
    }
    // The learning parts held on this card (`cmac_gpu::new_work` decides at the device; nothing written).
    let learning: Vec<&str> = held.map_or(&[][..], Holds::list).iter().copied().filter(|s| cmac_gpu::new_work::Part::of_switch(s).is_some() && !given(s)).collect();
    if let (Some(h), false) = (held, learning.is_empty()) {
        let (maker, all) = if h == Holds::Amd { ("AMD cards, until their gates", AMD_ALL) } else { ("NVIDIA cards, until tried there", NVIDIA_ALL) };
        println!("settings       learning parts: not yet on for {maker} ({all}=1 for all, or one by its own name): {}", learning.join(" "));
    }
}

#[cfg(test)]
mod tests {
    use super::super::extra;
    use super::*;

    /// Every switch of the table is read somewhere in this engine: a name that
    /// was dropped, renamed or misspelt fails here.
    #[test]
    fn every_switch_of_the_table_is_in_the_tree() {
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut text = String::new();
        let mut dirs = vec![engine.join("crates"), engine.join("apps")];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).expect("the engine's folders").flatten() {
                let path = entry.path(); // (compared by its last parts below)
                let name = entry.file_name();
                if path.is_dir() {
                    if name != "target" && name != "tests" {
                        dirs.push(path);
                    }
                } else if path.extension().is_some_and(|x| x == "rs") && !path.ends_with("settings/groups.rs") {
                    let source = std::fs::read_to_string(&path).unwrap_or_default();
                    // (The pipelines' manifest lists names it does not read.)
                    let read = |line: &&str| name != "manifest.rs" || line.contains("env::var");
                    source.lines().filter(read).for_each(|line| text.push_str(line));
                }
            }
        }
        for (group, switch, value) in TABLE {
            assert!(text.contains(&format!("\"{switch}\"")), "{group:?}: no source file reads {switch}");
            assert!(!value.trim().is_empty(), "{switch} has no off value");
        }
    }

    /// One switch, one group; and a row that a group turns off too is a start row
    /// with that value.
    #[test]
    fn a_switch_is_in_one_group_and_the_rows_are_rows() {
        for (n, (_, switch, _)) in TABLE.iter().enumerate() {
            assert!(!TABLE[..n].iter().any(|(_, s, _)| s == switch), "{switch} twice");
        }
        for (key, group, value) in ROWS {
            let row = &extra::STARTS[extra::start(key).unwrap_or_else(|| panic!("{key} is no row"))];
            assert!(row.values.iter().any(|v| v.0 == *value), "{key} has no {value}");
            let switch = row.first.expect("a row of a switch");
            assert!(TABLE.iter().any(|(g, s, v)| g == group && *s == switch && v == value), "{key}: {switch}={value} is not in {group:?}");
        }
        // The groups themselves are no rows (2026-12-23): their switches alone turn them off.
        for group in Group::ALL {
            assert_eq!(Group::ALL[group as usize], group);
            assert!(!extra::STARTS.iter().any(|row| row.first == Some(group.switch())), "{group:?} has a row");
        }
    }

    /// On unless an off word; and what is given stays as it is.
    #[test]
    fn a_group_is_on_until_it_is_turned_off_and_what_is_given_wins() {
        assert!(off_word("0") && off_word(" Off ") && !off_word("1") && !off_word(" "));
        assert!(sets(|_| false, None, |_| false).is_empty());
        let speed = sets(|g| g == Speed, None, |s| s == "CMAC_MAIN_PRIO");
        assert!(speed.iter().all(|(g, ..)| *g == Speed));
        assert!(!speed.iter().any(|(_, s, _)| *s == "CMAC_MAIN_PRIO"), "a switch that is given keeps its value");
        let learning = |s: &str| cmac_gpu::new_work::Part::of_switch(s).is_some();
        assert_eq!(speed.len() + 1, TABLE.iter().filter(|(g, s, _)| *g == Speed && !learning(s)).count());
    }

    /// An AMD card (2026-12-23): what was not tried on one keeps its off value,
    /// unless it is given by itself; every other card has none of it.
    #[test]
    fn what_was_not_tried_on_amd_is_off_there_and_only_there() {
        for (n, switch) in NOT_YET_ON_AMD.iter().enumerate() {
            assert!(TABLE.iter().any(|(_, s, _)| s == switch), "{switch} is in no group");
            assert!(!NOT_YET_ON_AMD[..n].contains(switch), "{switch} twice");
        }
        let learning = |s: &str| cmac_gpu::new_work::Part::of_switch(s).is_some();
        let amd = sets(|_| false, Some(Holds::Amd), |s| s == "CMAC_QUEUE_COALESCE");
        assert_eq!(amd.len() + 1, NOT_YET_ON_AMD.iter().filter(|s| !learning(s)).count());
        assert!(amd.iter().all(|(_, s, _)| NOT_YET_ON_AMD.contains(s) && *s != "CMAC_QUEUE_COALESCE"));
        // 2026-12-25: carriers are no longer held back on an AMD card.
        assert!(!NOT_YET_ON_AMD.contains(&"CMAC_CARRIERS"));
        assert!(!sets(|_| false, Some(Holds::Amd), |_| false).iter().any(|(_, s, _)| *s == "CMAC_CARRIERS"));
        assert!(amd.contains(&(Newest, "CMAC_DEEP_BARRIERS", "0")));
        // A group that is off takes its own as before, each once.
        let both = sets(|g| g == Newest, Some(Holds::Amd), |_| false);
        assert!((0..both.len()).all(|n| !both[..n].iter().any(|b| b.1 == both[n].1)));
        assert!(both.iter().any(|(_, s, _)| *s == "CMAC_CARD_PRELUDE") && both.iter().any(|(_, s, _)| *s == "CMAC_JOB_FUTEX"));
        assert_eq!(holds_back(|| true, |_| None), Some(Holds::Amd));
        assert_eq!(holds_back(|| true, |s| (s == AMD_ALL).then(|| "1".to_owned())), None, "all of it asked for");
        assert_eq!(holds_back(|| true, |s| (s == NVIDIA_ALL).then(|| "1".to_owned())), Some(Holds::Amd), "the other maker's switch");
        assert_eq!(holds_back(|| true, |_| Some(" 0 ".to_owned())), Some(Holds::Amd), "an off word holds");
    }

    /// T8 (2026-12-23): another card than AMD's holds the learning parts only, and
    /// `apply` writes none of them on any card: `cmac_gpu::new_work` reads the
    /// lists. The two lists' learning parts are the four parts.
    #[test]
    fn what_was_not_tried_on_nvidia_is_off_there_and_only_there() {
        for (n, switch) in NOT_YET_ON_NVIDIA.iter().enumerate() {
            assert_eq!(TABLE.iter().filter(|(_, s, _)| s == switch).count(), 1, "{switch} once in the table");
            assert!(!NOT_YET_ON_NVIDIA[..n].contains(switch), "{switch} twice");
            assert!(cmac_gpu::new_work::Part::of_switch(switch).is_some(), "{switch}: only the learning parts are held there");
        }
        for part in cmac_gpu::new_work::Part::ALL {
            let switch = part.switch();
            assert!(NOT_YET_ON_NVIDIA.contains(&switch), "{switch} is not held on NVIDIA");
            // A part whose gate passed on AMD (its line deleted from NOT_YET_ON_AMD) goes here:
            const GATE_PASSED_ON_AMD: &[&str] = &["CMAC_LIBRARY"];
            assert_eq!(NOT_YET_ON_AMD.contains(&switch), !GATE_PASSED_ON_AMD.contains(&switch), "{switch}: held on AMD until its gate, and only then");
            assert!(TABLE.iter().any(|&(_, s, v)| s == switch && v == "0"), "{switch} has a row with 0");
        }
        assert_eq!(holds_back(|| false, |_| None), Some(Holds::NotAmd));
        assert_eq!(holds_back(|| false, |s| (s == NVIDIA_ALL).then(|| "1".to_owned())), None);
        assert_eq!(holds_back(|| false, |s| (s == AMD_ALL).then(|| "1".to_owned())), Some(Holds::NotAmd), "the other maker's switch");
        // The launcher's "Adaptive Engine" on (2026-12-23): another card's "all"; not AMD's.
        assert_eq!(holds_back(|| false, |s| (s == ADAPTIVE).then(|| "1".to_owned())), None);
        assert_eq!(holds_back(|| true, |s| (s == ADAPTIVE).then(|| "1".to_owned())), Some(Holds::Amd));
        assert_eq!(holds_back(|| false, |s| (s == ADAPTIVE).then(|| "0".to_owned())), Some(Holds::NotAmd));
        // Review waves 0-2 (test_build.rs:268): a word that is neither on nor off is unset, as
        // the engine reads it; an on word with spaces and any case is on.
        for junk in ["maybe", "2", "enabled", "yes2"] {
            for name in [ADAPTIVE, NVIDIA_ALL] {
                assert_eq!(holds_back(|| false, |s| (s == name).then(|| junk.to_owned())), Some(Holds::NotAmd), "{name}={junk}");
            }
            assert_eq!(holds_back(|| true, |s| (s == AMD_ALL).then(|| junk.to_owned())), Some(Holds::Amd), "{junk}");
        }
        assert_eq!(holds_back(|| false, |s| (s == ADAPTIVE).then(|| " On ".to_owned())), None);
        // Nothing written, held or by a group that is off, on either card.
        for held in [None, Some(Holds::Amd), Some(Holds::NotAmd)] {
            assert!(sets(|_| true, held, |_| false).iter().all(|(_, s, _)| !NOT_YET_ON_NVIDIA.contains(s)), "{held:?}");
        }
        assert!(sets(|_| false, Some(Holds::NotAmd), |_| false).is_empty(), "another card's environment as before");
    }

    /// A group that is off turns its learning parts off in `cmac_gpu::new_work`
    /// (handed over, not written), and only its own.
    #[test]
    fn a_group_that_is_off_reaches_its_learning_parts() {
        let speed_off = |g| g == Speed;
        assert!(in_a_group_off(speed_off, "CMAC_TUNE") && in_a_group_off(speed_off, "CMAC_LDS_AUTO_TRIM"));
        assert!(in_a_group_off(speed_off, "CMAC_TUNE_DRAWS"), "the pixel tuning goes with the tuning's group");
        assert!(!in_a_group_off(speed_off, "CMAC_LIBRARY"), "the library is the streaming group's");
        assert!(in_a_group_off(|g| g == Streaming, "CMAC_LIBRARY"));
        assert!(!in_a_group_off(|_| true, "CMAC_NOT_IN_THE_TABLE"));
    }
}
