//! What the black box records (2026-12-18): the frame record's counter
//! columns, the event kinds and the fixed 64-byte event record.
//!
//! Every session file carries this table (column names, units, kinds; event
//! codes and names) in its header, so a reader of a newer build maps old files
//! by name. Add columns and event kinds only at the end; never reuse a code.

/// The format's version, in every session file's header. 1: the first.
/// 2 (2026-12-18): columns `presents` and `rt_*` appended; events
/// SlotTally and ReadTooEarly; StandInBegin's `p3` carries the view's format
/// and dimension above the reason.
/// 3 (2026-12-18): the record grew past 64 columns: memory by owner,
/// `ram_commit_less_card`, card time by family, RT skips by reason,
/// stand-ins that ran, reserved blocks by lane ([`RESERVED_COLS`],
/// [`reserved_events`]); `vram_ours` is the system's count less
/// `vram_unknown` (was textures, tiles and targets only); event GpuProcs.
/// Still 3 after the Stage 2 merge (2026-12-18): lanes renamed their
/// reserved columns, 8 lane columns appended at the end and the lanes'
/// event codes named; readers map by name, so nothing older misreads.
pub const SCHEMA_VERSION: u32 = 3;

/// The first 8 bytes of every session file.
pub const MAGIC: [u8; 8] = *b"MUDBBOX1";

/// What a column's number is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A plain number of things.
    Count,
    /// Microseconds.
    Us,
    /// Bytes.
    Bytes,
    /// A set of bit flags (see [`flags`]).
    Bits,
}

impl Unit {
    pub fn name(self) -> &'static str {
        match self {
            Unit::Count => "count",
            Unit::Us => "us",
            Unit::Bytes => "bytes",
            Unit::Bits => "bits",
        }
    }

    pub fn from_name(s: &str) -> Option<Unit> {
        Some(match s {
            "count" => Unit::Count,
            "us" => Unit::Us,
            "bytes" => Unit::Bytes,
            "bits" => Unit::Bits,
            _ => return None,
        })
    }
}

/// How a column's values add up over a window of frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A level or a measure of the frame (VRAM in use, frame time): a window
    /// takes its mean, peak or percentiles, never its sum.
    Gauge,
    /// The amount that happened during this frame (uploads, microseconds
    /// waited): a window takes its sum (a rate per second).
    Delta,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Gauge => "gauge",
            Kind::Delta => "delta",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Some(match s {
            "gauge" => Kind::Gauge,
            "delta" => Kind::Delta,
            _ => return None,
        })
    }
}

/// One counter column of the frame record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterDef {
    /// Its name in files and reports (snake case, never renamed).
    pub name: &'static str,
    pub unit: Unit,
    pub kind: Kind,
    /// What it is, in a line.
    pub help: &'static str,
}

macro_rules! columns {
    ($( $(#[doc = $doc:literal])* $id:ident = $name:literal, $unit:ident, $kind:ident; )*) => {
        /// A column of the frame record ([`FrameRec`]), by its place.
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Col { $( $(#[doc = $doc])* $id, )* }

        /// Every column, in the record's order (the static counter table).
        pub const COUNTERS: &[CounterDef] = &[
            $( CounterDef { name: $name, unit: Unit::$unit, kind: Kind::$kind, help: concat!($($doc),*) }, )*
        ];

        /// Every column, by its place.
        pub const ALL_COLS: [Col; COLS] = [ $( Col::$id, )* ];
    };
}

columns! {
    /// Frame number (the presents counted since the start).
    Frame = "frame", Count, Gauge;
    /// Microseconds since the session started, at the frame's end (filled by the black box when 0).
    TimeUs = "time_us", Us, Gauge;
    /// Frame time, present to present.
    FrameUs = "frame_us", Us, Gauge;
    /// The card's time for the frame's work.
    CardUs = "card_us", Us, Gauge;
    /// CPU time submitting the frame's work.
    SubmitUs = "submit_us", Us, Gauge;
    /// Time inside the present call.
    PresentCallUs = "present_call_us", Us, Gauge;
    /// How late the title asked for the present against the pace.
    PresentLateUs = "present_late_us", Us, Gauge;
    /// Draws run.
    Draws = "draws", Count, Delta;
    /// Dispatches run.
    Dispatches = "dispatches", Count, Delta;
    /// Our command line's working time.
    LineWorkUs = "line_work_us", Us, Delta;
    /// Our line waiting for a fence.
    WaitFenceUs = "wait_fence_us", Us, Delta;
    /// Our line waiting for a lock.
    WaitLockUs = "wait_lock_us", Us, Delta;
    /// The title held at its presents for room in our line (the name is
    /// older: not our line waiting for queue room).
    WaitQueueUs = "wait_queue_us", Us, Delta;
    /// Our line waiting for the title.
    WaitTitleUs = "wait_title_us", Us, Delta;
    /// Our line waiting for the memory sweep.
    WaitMemoryUs = "wait_memory_us", Us, Delta;
    /// Our line waiting for anything else.
    WaitOtherUs = "wait_other_us", Us, Delta;
    /// Textures uploaded.
    Uploads = "uploads", Count, Delta;
    /// Bytes of textures uploaded.
    UploadBytes = "upload_bytes", Bytes, Delta;
    /// Pipelines made.
    ShadersMade = "shaders_made", Count, Delta;
    /// Pipelines compiled anew (fresh or recompiled).
    ShadersCompiled = "shaders_compiled", Count, Delta;
    /// Microseconds of compiling.
    CompileUs = "compile_us", Us, Delta;
    /// Draws skipped: ray-tracing structure builder off.
    SkipBuilderOff = "skip_builder_off", Count, Delta;
    /// Draws skipped: pipeline being made.
    SkipBeingMade = "skip_being_made", Count, Delta;
    /// Draws skipped: refused.
    SkipRefused = "skip_refused", Count, Delta;
    /// Draws skipped: something unbound.
    SkipUnbound = "skip_unbound", Count, Delta;
    /// Draws skipped: other reasons.
    SkipOther = "skip_other", Count, Delta;
    /// Slots made gray.
    SlotsGray = "slots_gray", Count, Delta;
    /// Slots made black (blanked).
    SlotsBlanked = "slots_blanked", Count, Delta;
    /// Slots that held their old texture while a new one waited.
    SlotsHeld = "slots_held", Count, Delta;
    /// The card's VRAM budget for the process.
    VramBudget = "vram_budget", Bytes, Gauge;
    /// VRAM in use by the process.
    VramInUse = "vram_in_use", Bytes, Gauge;
    /// VRAM of ours: the system's count less what nothing of ours notes
    /// (`vram_unknown`). Schema 2 sessions recorded live held textures,
    /// tiles and targets only (about 7 GB short at the peak).
    VramOurs = "vram_ours", Bytes, Gauge;
    /// Our VRAM blocks.
    VramBlocks = "vram_blocks", Count, Gauge;
    /// Bytes of holes in our VRAM pools.
    VramHoles = "vram_holes", Bytes, Gauge;
    /// Title memory windows moved out to the bus (system memory).
    VramOnBus = "vram_on_bus", Count, Gauge;
    /// The process's private working set (RAM, as Task Manager shows it; not
    /// commit, which on this driver holds the card's own memory too).
    RamPrivate = "ram_private", Bytes, Gauge;
    /// DirectStorage requests queued, not yet served.
    DsQueued = "ds_queued", Count, Gauge;
    /// DirectStorage requests served.
    DsServed = "ds_served", Count, Delta;
    /// DirectStorage bytes served.
    DsBytes = "ds_bytes", Bytes, Delta;
    /// Pager commits.
    PagerCommits = "pager_commits", Count, Delta;
    /// The title's storage requests that went wrong.
    StorageFaults = "storage_faults", Count, Delta;
    /// Ray-tracing structure builds.
    RtBuilds = "rt_builds", Count, Delta;
    /// Bytes of ray-tracing structures built.
    RtBuildBytes = "rt_build_bytes", Bytes, Delta;
    /// The title's main thread on CPU.
    TitleMainCpuUs = "title_main_cpu_us", Us, Delta;
    /// The title's render thread on CPU.
    TitleRenderCpuUs = "title_render_cpu_us", Us, Delta;
    /// The title's main, wait and render threads ready but given no
    /// processor (sampled every millisecond; schema 3; was never filled).
    TitleOffCpuUs = "title_off_cpu_us", Us, Delta;
    /// The title's time inside our calls.
    TitleCallUs = "title_call_us", Us, Delta;
    /// Late finds (textures found changed after their upload).
    LateFinds = "late_finds", Count, Delta;
    /// Marked finds.
    MarkedFinds = "marked_finds", Count, Delta;
    /// Textures uploaded again.
    Reuploads = "reuploads", Count, Delta;
    /// Re-uploads found still changing afterwards (settled, differs).
    ReuploadsDiffer = "reuploads_differ", Count, Delta;
    /// Slots showing a stand-in now.
    StandIns = "stand_ins", Count, Gauge;
    /// Stand-ins begun.
    StandInBegins = "stand_in_begins", Count, Delta;
    /// The longest lock hold seen during the frame.
    LockHoldMaxUs = "lock_hold_max_us", Us, Gauge;
    /// Process stall time (no thread of ours ran).
    StallUs = "stall_us", Us, Delta;
    /// Events recorded since the previous frame record (filled by the black box).
    Events = "events", Count, Delta;
    /// Frame flags ([`flags`]).
    Flags = "flags", Bits, Gauge;
    // (Schema 2, 2026-12-18: appended.)
    /// Presents shown since the previous record: this real frame plus the
    /// frames generated and gap frames shown before it (only real frames
    /// make records; the presented rate is the sum over time).
    Presents = "presents", Count, Delta;
    /// Ray tracing's parts on this frame (the GPU crate's `rt` part bits; 0: off).
    RtParts = "rt_parts", Bits, Gauge;
    /// Bottom-level structures updated (refit) during the frame.
    RtBlasUpdates = "rt_blas_updates", Count, Delta;
    /// Bottom-level structures built or rebuilt during the frame.
    RtBlasRebuilds = "rt_blas_rebuilds", Count, Delta;
    /// The title's ray-tracing dispatches replaced by ours and run.
    RtDispatchRun = "rt_dispatch_run", Count, Delta;
    /// The title's ray-tracing dispatches replaced by ours and skipped.
    RtDispatchSkipped = "rt_dispatch_skipped", Count, Delta;
    // (Schema 3, 2026-12-18: appended. The record grew past 64 columns.)
    // -- The card's memory by owner, as the VRAM ledger notes it (once a
    // second). vram_ours = vram_in_use less vram_unknown. --
    /// VRAM: blocks of textures (live, resting, holes, kept empty).
    VramOwnBlocks = "vram_own_blocks", Bytes, Gauge;
    /// VRAM: tiles for levels on demand.
    VramOwnTiles = "vram_own_tiles", Bytes, Gauge;
    /// VRAM: textures the title fills with memory of their own.
    VramOwnTitleTextures = "vram_own_title_textures", Bytes, Gauge;
    /// VRAM: render targets and depth with memory of their own.
    VramOwnTargets = "vram_own_targets", Bytes, Gauge;
    /// VRAM: the alias pool's heaps.
    VramOwnAlias = "vram_own_alias", Bytes, Gauge;
    /// VRAM: textures shaders write.
    VramOwnShaderWritten = "vram_own_shader_written", Bytes, Gauge;
    /// VRAM: copies in the card's memory (title buffers' card sides, windows' card sides, by address).
    VramOwnCopies = "vram_own_copies", Bytes, Gauge;
    /// VRAM: the compare's hash buffers.
    VramOwnHashes = "vram_own_hashes", Bytes, Gauge;
    /// VRAM: windows the CPU writes through the bus.
    VramOwnWindows = "vram_own_windows", Bytes, Gauge;
    /// VRAM: the 32-bit graphics heap's twin.
    VramOwnTwin = "vram_own_twin", Bytes, Gauge;
    /// VRAM: other buffers the CPU writes on the card (rings, sends, uploads).
    VramOwnCpuWritten = "vram_own_cpu_written", Bytes, Gauge;
    /// VRAM: descriptor heaps.
    VramOwnDescriptors = "vram_own_descriptors", Bytes, Gauge;
    /// VRAM: ray-tracing structures (the host's builds).
    VramOwnRt = "vram_own_rt", Bytes, Gauge;
    /// VRAM: other objects of ours the ledger notes.
    VramOwnOther = "vram_own_other", Bytes, Gauge;
    /// VRAM: swap chain and upscaler, measured around their making.
    VramOwnSwap = "vram_own_swap", Bytes, Gauge;
    /// VRAM the system counts for us that nothing of ours notes (the driver, pipelines, command memory).
    VramUnknown = "vram_unknown", Bytes, Gauge;
    /// The PC's memory shared with the card in use by the process (the system's count).
    VramPcShared = "vram_pc_shared", Bytes, Gauge;
    /// Other programs' use of the card's own memory (`\GPU Process Memory(*)\Dedicated Usage`, MUD_BB_GPU_PROCS; 0: not sampled).
    VramOthers = "vram_others", Bytes, Gauge;
    /// RAM as the goal counts it: the process's private commit less the card's own memory in use.
    RamCommitLessCard = "ram_commit_less_card", Bytes, Gauge;
    /// The process's private commit (holds the card's own memory on this driver).
    RamCommit = "ram_commit", Bytes, Gauge;
    /// Empty texture blocks given back to the system (counted once a second).
    BlocksReturned = "blocks_returned", Count, Delta;
    /// Bytes of room asked for windows left in the PC's memory (`vram::windows_room`).
    RoomAskedBytes = "room_asked_bytes", Bytes, Delta;
    /// Bytes of textures let go to make that room.
    RoomGotBytes = "room_got_bytes", Bytes, Delta;
    /// Bytes the card read across the bus from windows in the PC's memory (reserved: no source yet).
    BusWindowReadBytes = "bus_window_read_bytes", Bytes, Delta;
    /// Texture copies made with fewer levels than their view shows (detail cuts for memory).
    LevelsCut = "levels_cut", Count, Delta;
    /// Levels short of what the views ask, weighted by screen use (reserved: no source yet).
    LevelsShort = "levels_short", Count, Gauge;
    // -- The card's time by family (MUD_SHADER_COSTS, the window's mean a frame; 0 while not measured). --
    /// Card µs of every timed command a frame.
    CardTimedUs = "card_timed_us", Us, Gauge;
    /// Card µs a frame: indirect light (screen probes, cache, misses, binning).
    CardIndirectUs = "card_indirect_us", Us, Gauge;
    /// Card µs a frame: final gather and raymarched local lights.
    CardGatherUs = "card_gather_us", Us, Gauge;
    /// Card µs a frame: reflections (rays, resolve, filters).
    CardReflectUs = "card_reflect_us", Us, Gauge;
    /// Card µs a frame: the title's traces.
    CardTracesUs = "card_traces_us", Us, Gauge;
    /// Card µs a frame: the host's ray-tracing structure builds (`work::timed`).
    CardRtBuildUs = "card_rt_build_us", Us, Gauge;
    /// Card µs a frame: all work of ours (stand-ins, builds, copies, upscaler).
    CardOursUs = "card_ours_us", Us, Gauge;
    /// Card µs a frame between lists (idle within the frame).
    CardBetweenListsUs = "card_between_lists_us", Us, Gauge;
    /// Card µs a frame: G-buffer passes (the GPU crate's `costs::PASSES`, lane speed-8a).
    CardGbufferUs = "card_gbuffer_us", Us, Gauge;
    /// Card µs a frame: post passes (TAA, tonemap, bloom...: `costs::PASSES`, lane speed-8a).
    CardPostUs = "card_post_us", Us, Gauge;
    // -- Ray tracing and its stand-ins. --
    /// Stand-ins that ran this frame ([`standin_ran`] bits; 0 none).
    StandInRan = "stand_in_ran", Bits, Gauge;
    /// Replaced RT dispatches skipped: no replacement for the program.
    RtSkipUnreplaced = "rt_skip_unreplaced", Count, Delta;
    /// Replaced RT dispatches skipped: the builds do not answer the title's builder.
    RtSkipNoBuilds = "rt_skip_no_builds", Count, Delta;
    /// Replaced RT dispatches skipped: every structure it traces unbuilt (MUD_RT_SKIP_UNTIL_BUILT).
    RtSkipUnbuilt = "rt_skip_unbuilt", Count, Delta;
    /// Replaced RT dispatches skipped: asked (MUD_RT_DISPATCH_SKIP).
    RtSkipAsked = "rt_skip_asked", Count, Delta;
    /// Replaced RT dispatches skipped: a top level not built yet (MUD_RT_DROP_UNBUILT).
    RtSkipPending = "rt_skip_pending", Count, Delta;
    /// Replaced RT dispatches skipped: no pool, no lists, no buffers, heap layout.
    RtSkipOther = "rt_skip_other", Count, Delta;
    /// NaN or Inf texels found in ray-tracing outputs (reserved: no source yet).
    NanRtOutputs = "nan_rt_outputs", Count, Delta;
    /// NaN or Inf texels found in history targets (reserved: no source yet).
    NanHistory = "nan_history", Count, Delta;
    // -- Reads of GPU-written data (`host::shared_writes::plan`). --
    /// Shader writes the forward planned nothing for: no holder of the bytes.
    SharedSkipNoHolder = "shared_skip_no_holder", Count, Delta;
    /// Shader writes the forward planned nothing for: the holder is the writer.
    SharedSkipHolderWriter = "shared_skip_holder_writer", Count, Delta;
    /// Shader writes the forward planned a copy for.
    SharedPlanned = "shared_planned", Count, Delta;
    // -- The CPU. --
    /// The title's worker threads ready but given no processor (reserved: the CPU lane).
    TitleWorkersReadyUs = "title_workers_ready_us", Us, Delta;
    // -- Reserved blocks, one a later lane (2026-12-18). A lane writes its
    // block's columns from its own code (`rec.set(Col::CarsC0, n)`) and
    // gives the black box's owner their meaning; the owner may rename a
    // reserved column once (files before the rename hold zeros there). --
    /// Cars / stale data lane: shader writes forwarded on the card into another host copy (MUD_SHADER_WRITES_SHARED).
    SharedForwards = "shared_forwards", Count, Delta;
    /// Cars lane: forwards planned into a holder that is not the innermost title buffer (what MUD_SHADER_WRITES_SHARED=2 adds).
    SharedForwardsOuter = "shared_forwards_outer", Count, Delta;
    /// Cars lane: writes left for another why (both copies written in one list, in place, one buffer, outside, too much).
    SharedLeftOther = "shared_left_other", Count, Delta;
    /// Cars lane: holders the forward's lookups found (write, holder pairs).
    SharedHolders = "shared_holders", Count, Delta;
    /// Cars lane: forwards remembered (their declared ranges; at most 8192).
    SharedForwardsKept = "shared_forwards_kept", Count, Gauge;
    /// Cars lane: the most holders one write had since the last frame.
    SharedMostHolders = "shared_most_holders", Count, Gauge;
    /// Cars lane: bytes forwarded on the card.
    SharedForwardBytes = "shared_forward_bytes", Bytes, Delta;
    /// Cars lane: time in the forward's holder lookups at list closes.
    SharedLookupUs = "shared_lookup_us", Us, Delta;
    /// Compaction lane (2026-12-18): the title's compacted-size posts about
    /// ray-tracing levels whose compaction bit the host added, told the full
    /// size instead (`MUD_RT_COMPACT_HIDDEN`), a frame.
    CompactC0 = "rt_hidden_posts", Count, Delta;
    /// Compaction lane: the title's compacting copies of such levels made
    /// clones (`MUD_RT_COMPACT_HIDDEN`), a frame.
    CompactC1 = "rt_hidden_copies", Count, Delta;
    /// Compaction lane: bottom levels compacted on the host
    /// (`MUD_RT_HOST_COMPACT`), a frame.
    CompactC2 = "rt_host_compactions", Count, Delta;
    /// Reserved: compaction lane, count a frame 3.
    CompactC3 = "lane_compact_c3", Count, Delta;
    /// Reserved: compaction lane, level 0.
    CompactG0 = "lane_compact_g0", Count, Gauge;
    /// Compaction lane: bytes host compaction has saved since the start
    /// (before less after; not what is still alive).
    CompactB0 = "rt_compaction_saved_bytes", Bytes, Gauge;
    /// Reserved: compaction lane, bytes level 1.
    CompactB1 = "lane_compact_b1", Bytes, Gauge;
    /// Reserved: compaction lane, µs a frame.
    CompactU0 = "lane_compact_u0", Us, Delta;
    /// Memory lane (stage 4a P1): sweeps with the hole reclaim running (MUD_HOLE_RECLAIM).
    MemC0 = "mem_reclaim_looks", Count, Delta;
    /// Memory lane: descriptor slots re-pointed from an old copy to the current copy (MUD_UNPIN_OLD_COPIES).
    MemC1 = "mem_slots_repointed", Count, Delta;
    /// Memory lane: texture blocks the repacking moved or sent every copy of (emptied).
    MemC2 = "mem_blocks_emptied", Count, Delta;
    /// Memory lane: bytes of texture copies the repacking moved.
    MemD0 = "mem_repacked_bytes", Bytes, Delta;
    /// Memory lane: bytes of copies let go to empty whole blocks (the evacuation, with or without the reclaim).
    MemD1 = "mem_evacuated_bytes", Bytes, Delta;
    /// Memory lane: the holes' line of the reclaim, 512 MB or 12 % of the blocks (0: MUD_HOLE_RECLAIM off).
    MemB0 = "mem_reclaim_line", Bytes, Gauge;
    /// Memory lane: the fixed VRAM line, min(aim, 3/4 of the lowest budget of 60 s) (0: MUD_VRAM_FIXED_AIM off).
    MemB1 = "mem_fixed_line", Bytes, Gauge;
    /// Lane mem-4a6 (the memory block's reserved column, renamed): blocks of windows `MUD_WINDOW_PACK` empties now.
    MemWinBlocksPacking = "lane_mem_win_blocks_packing", Count, Gauge;
    /// RT accuracy lane: the distant shadow's P hits (MUD_RT_DISTANT_PROBE; event 160), a frame.
    RtAccC0 = "rtacc_distant_hits", Count, Delta;
    /// RT accuracy lane: of them on front faces, a frame.
    RtAccC1 = "rtacc_distant_front_hits", Count, Delta;
    /// RT accuracy lane: GI candidate hits on front faces (MUD_RT_FACING_COUNT; event 161), a frame.
    RtAccC2 = "rtacc_gi_front_hits", Count, Delta;
    /// RT accuracy lane: GI candidate hits on back faces, a frame.
    RtAccC3 = "rtacc_gi_back_hits", Count, Delta;
    /// RT accuracy lane: the distant shadow's cb[13].x (one pixel's angle) in nano-units, a level.
    RtAccG0 = "rtacc_distant_cb13_nano", Count, Gauge;
    /// RT accuracy lane: 1 distant probe, 2 margin build, 4 facing counts, 8 f22a kept (2+8: wide-tmin3-keep-margin, the default), 16 distant shadow turned over, 32 self-hit probe, 64 ulp TMin.
    RtAccBits = "rtacc_bits", Bits, Gauge;
    /// Reserved: RT accuracy lane, µs a frame 0.
    RtAccU0 = "lane_rtacc_u0", Us, Gauge;
    /// Reserved: RT accuracy lane, µs a frame 1.
    RtAccU1 = "lane_rtacc_u1", Us, Gauge;
    /// CPU lane (stage 7, cpu-7a): presents whose list our line no longer waited for on the card (`MUD_PRESENT_NO_WAIT`; event 180 at the first).
    CpuC0 = "present_waits_left_out", Count, Delta;
    /// CPU lane: presents the title queued in our line (2 or more in a record: two title frames reached one of our presents).
    CpuC1 = "title_presents", Count, Delta;
    /// CPU lane: presents without the upscaler handed off the line (`MUD_PRESENT_OFF_NATIVE`).
    CpuC2 = "presents_off_native", Count, Delta;
    /// CPU lane: our line's (or the present thread's) CPU wait for a present's list on the card (no frame generation: the whole frame).
    CpuU0 = "present_wait_us", Us, Delta;
    /// CPU lane: the line's preparing, asking the write watch (with gathering what to ask; `host::phases_so_far` 0).
    CpuU1 = "line_asking_us", Us, Delta;
    /// CPU lane: the line's preparing, the lists' steps (phase 2).
    CpuU2 = "line_steps_us", Us, Delta;
    /// CPU lane: of the lists' steps, the refreshes made ahead of the lists (phase 16).
    CpuU3 = "line_refresh_ahead_us", Us, Delta;
    /// CPU lane: the longest a title present stood in our line, from the title's call to the line taking it, since the record before (event 181 at 50 ms or more).
    CpuG0 = "present_age_max_us", Us, Gauge;
    /// Lane speed-8a: presents let overlap the next frame (`MUD_PRESENT_OVERLAP`), a frame.
    SpeedPresentOverlapped = "lane_speed_present_overlapped", Count, Delta;
    /// Lane speed-8d: state lists of ours not made, their moves recorded at the end of the game's list before (`MUD_TAIL_MOVES`), a frame.
    SpeedTailMoves = "lane_speed_tail_moves", Count, Delta;
    /// Lane speed-8d: µs a frame the line spent closing the game's lists at their submission (`MUD_TAIL_MOVES`).
    SpeedLateCloseUs = "lane_speed_late_close_us", Us, Delta;
    /// Lane speed-8a: µs a frame the line waited for presents' lists on the presents' queue.
    SpeedPresentWaitUs = "lane_speed_present_wait_us", Us, Delta;
    // -- Appended at the Stage 2 merge (2026-12-18): lanes whose reserved
    // block another lane of the same block had filled. Readers map columns
    // by name, so files before these hold zeros there. --
    /// Lane cars-2b: fill-complete holds released at their cap by the sweep, no look having come (`MUD_FILL_HOLD_CAP_RELEASE`).
    CarsHoldSwept = "lane_cars_hold_swept", Count, Delta;
    /// Lane cars-2b: long gray slots that waited for nothing put back in the queue (`MUD_GRAY_REQUEUE=1`).
    CarsHoldGrayRequeued = "lane_cars_hold_gray_requeued", Count, Delta;
    /// Lane cars-2b: the oldest fill-complete hold open at the last sweep, frames.
    CarsHoldOldestFrames = "lane_cars_hold_oldest_frames", Count, Gauge;
    /// Memory lane (stage 4a P3, `rt::builds::press`): host ray tracing's
    /// structure memory over its live structures plus work buffers, in %
    /// (0 before the builds' first line).
    MemSlabRatioPct = "lane_mem_slab_ratio_pct", Count, Gauge;
    /// Memory lane (stage 4a P3): that structure memory less live and work (bytes).
    MemSlabSlack = "lane_mem_slab_slack", Bytes, Gauge;
    /// Memory lane, windows (stage 4a P2): reads of hot windows (read in 16 of the last 32 frames) standing in the PC's memory, a window a frame each (goal 0).
    MemWinHotBusReads = "lane_mem_win_hot_bus_reads", Count, Delta;
    /// Memory lane, windows: bytes of windows moved back from the PC's memory onto the card.
    MemWinBackBytes = "lane_mem_win_back_bytes", Bytes, Delta;
    /// Memory lane, windows: bytes of windows let go waiting out their quarantine (MUD_WINDOWS_QUARANTINE_S).
    MemWinQuarantineBytes = "lane_mem_win_quarantine_bytes", Bytes, Gauge;
    // -- Appended by lane cars-2c (2026-12-18; schema stays 3, readers map by name). --
    /// Lane cars-2c: shader writes forwarded on the card into a loose window (MUD_SHADER_WRITES_SHARED=3).
    CarsWindowForwards = "lane_cars_window_forwards", Count, Delta;
    /// Lane cars-2c: bytes forwarded into loose windows.
    CarsWindowForwardBytes = "lane_cars_window_forward_bytes", Bytes, Delta;
    /// Lane cars-2c: reads too early through a loose window left stale (MUD_EARLY_READS=2; under =3: a window made after the writer's list closed, or left with a why).
    CarsWindowReadsLeft = "lane_cars_window_reads_left", Count, Delta;
    /// Lane cars-2c: reads too early through a loose window that found a forward's bytes (handled).
    CarsWindowReadsHandled = "lane_cars_window_reads_handled", Count, Delta;
    // -- Appended by lane cars-2d (2026-12-18): mode 3 held windows instead of declaring them written. --
    /// Lane cars-2d: forwards' holds on loose windows open now (refreshes leave the range alone until the writer lands it).
    CarsWindowHolds = "lane_cars_window_holds", Count, Gauge;
    /// Lane cars-2d: holds let go at their writer's landing.
    CarsWindowHoldsLanded = "lane_cars_window_holds_landed", Count, Delta;
    /// Lane cars-2d: holds let go after 16 frames with no landing of their writer (goal 0).
    CarsWindowHoldsExpired = "lane_cars_window_holds_expired", Count, Delta;
    /// Lane cars-2d: bytes of loose windows snapshotted for the compare of shader writes, read on the CPU across the bus at the landing (mode 3 before cars-2d: 2.4 MB a frame, 250 ms).
    CarsWindowSnapBytes = "lane_cars_window_snap_bytes", Bytes, Delta;
    /// Lane cars-2d: µs the landing spent looking on the CPU for what shaders wrote in copies in the PC's memory (`crate::land` SCAN_BESIDE + SCAN).
    CarsLandScanUs = "lane_cars_land_scan_us", Us, Delta;
    // -- Appended by lane mem-4a4 (2026-12-18; schema stays 3, readers map by
    // name): the policy line's "rest" and the buffers' copies split further. --
    /// Lane mem-4a4: windows' buffers outside the blocks of windows (made ahead or on their asking thread); in `vram_own_windows`.
    MemVramWindowsLoose = "lane_mem_vram_windows_loose", Bytes, Gauge;
    /// Lane mem-4a4: blocks of card sides and of windows less the buffers in them (their slack).
    MemVramBufferBlockSlack = "lane_mem_vram_buffer_block_slack", Bytes, Gauge;
    /// Lane mem-4a4: of that slack, whole empty blocks kept ahead (`MUD_BUFFER_BLOCKS_AHEAD`, 1 by default since 2026-12-18, 4 before).
    MemVramBufferBlocksEmpty = "lane_mem_vram_buffer_blocks_empty", Bytes, Gauge;
    /// Lane mem-4a4: upload and send rings in the card's memory (texture uploads' copy queue, submissions' sends, card scratch).
    MemVramUploadRings = "lane_mem_vram_upload_rings", Bytes, Gauge;
    /// Lane mem-4a4: depth twins (colour copies of depth textures shaders write); in `vram_own_targets`.
    MemVramDepthTwins = "lane_mem_vram_depth_twins", Bytes, Gauge;
    /// Lane mem-4a4: bytes of the texture uploads' card buffers let go unused 10 s (`MUD_UP_COPY_TRIM`), a frame.
    MemUpCopyTrimmed = "lane_mem_up_copy_trimmed", Bytes, Delta;
    // -- Appended by lane ram-4b (2026-12-18; schema stays 3, readers map by
    // name): the process's RAM by owner as the `RAM by owner` line found it
    // (every 10 s; levels, 0 before the first line or without its walk). --
    /// Lane ram-4b: the title's texture pool's CPU window (the pager's arena), committed private.
    RamTitleTexPool = "lane_ram_title_texpool", Bytes, Gauge;
    /// Lane ram-4b: the title's other committed private memory (its GPU reaches, write-combined or not; its CPU's alone) and its views of physical pages.
    RamTitleOther = "lane_ram_title_other", Bytes, Gauge;
    /// Lane ram-4b: images (the executable and its libraries).
    RamImages = "lane_ram_images", Bytes, Gauge;
    /// Lane ram-4b: mimalloc's committed memory (Rust's blocks under 1 MiB, the title's XMemAlloc among them).
    RamMimalloc = "lane_ram_mimalloc", Bytes, Gauge;
    /// Lane ram-4b: Rust's big blocks of 1 MiB and more (DirectStorage's read buffers, translations' maps), those kept for reuse among them.
    RamBigBlocks = "lane_ram_big_blocks", Bytes, Gauge;
    /// Lane ram-4b: of them kept for reuse.
    RamBigKept = "lane_ram_big_kept", Bytes, Gauge;
    /// Lane ram-4b: our D3D12 buffers in the PC's memory (upload, shared, read-back).
    RamD3d12Pc = "lane_ram_d3d12_pc", Bytes, Gauge;
    /// Lane ram-4b: command memory, at least 1 MiB an allocator alive.
    RamCommand = "lane_ram_command", Bytes, Gauge;
    /// Lane ram-4b: the staging blocks of textures.
    RamStaging = "lane_ram_staging", Bytes, Gauge;
    /// Lane ram-4b: the card's memory the CPU maps (resizable BAR): in the private commit, never in the working set.
    RamCardMapped = "lane_ram_card_mapped", Bytes, Gauge;
    /// Lane ram-4b: the private rest nothing above explains, less the card's own memory in use (the heaps of the title, the runtimes and the driver; thread stacks).
    RamUnknown = "lane_ram_unknown", Bytes, Gauge;
    /// Lane ram-4b: streamed GPU pages of the title whose RAM copy is let go now (`MUD_TEX_RAM_RELEASE`).
    RamTexReleased = "lane_ram_tex_released", Bytes, Gauge;
    /// Lane ram-4b: such pages filled again (from their file) during the frame.
    RamTexRefills = "lane_ram_tex_refills", Count, Delta;
    /// Lane ram-4b: bytes given back by the RAM trim under the aim (`MUD_RAM_TRIM`: kept big blocks), during the frame.
    RamTrimmed = "lane_ram_trimmed", Bytes, Delta;
    // -- Appended by lane ram-4c (2026-12-18): the title's own streaming, to
    // tell its growth of the texture pool window from ours. --
    /// Lane ram-4c: the title's texture level pool in use, by its own counter (the pager's line, every 10 s).
    RamTitlePoolUsed = "lane_ram_title_pool_used", Bytes, Gauge;
    /// Lane ram-4c: the pager's arena committed (the texture pool window as we hold it; the pager's line).
    RamArenaCommitted = "lane_ram_arena_committed", Bytes, Gauge;
    /// Lane ram-4c: the title's streaming batches begun (the title streaming probe's line, every 5 s), a frame.
    RamTitleBatches = "lane_ram_title_batches", Count, Delta;
    // -- Appended by lane rtacc-5c (2026-12-18; schema stays 3, readers map by name). --
    /// Lane rtacc-5c: GI rays traced by b58e, 3592 and f22a (MUD_RT_SELFHIT_PROBE; event 162), a frame.
    RtAccGiRays = "lane_rtacc_gi_rays", Count, Delta;
    /// Lane rtacc-5c: GI hits (candidates and committed) under 16 float steps of the ray's origin: self-hits, a frame.
    RtAccGiNearHits = "lane_rtacc_gi_near_hits", Count, Delta;
    /// Lane rtacc-5c: GI rays with a NaN or infinite part in their origin, direction or t min, a frame (goal 0).
    RtAccGiBadRays = "lane_rtacc_gi_bad_rays", Count, Delta;
    /// Lane rtacc-5c: the distant shadow's P rays traced with no length (t max <= t min; MUD_RT_DISTANT_PROBE), a frame.
    RtAccDistantNoLength = "lane_rtacc_distant_no_length", Count, Delta;
    /// Lane rtacc-5c: host top levels bound before the list that built them had run (MUD_RT_BIND_RAN's case, counted with it on or off), a frame.
    RtAccBoundUnran = "lane_rtacc_bound_unran", Count, Delta;
    // -- Appended by lane speed-8b (2026-12-18; schema stays 3, readers map by name): the
    // card's timed time outside the lighting families by pass (the GPU crate's
    // `costs::PASSES`), and its untimed busy time split (MUD_SHADER_COSTS; 0 while not measured). --
    /// Lane speed-8b: card µs a frame, culling and depth passes (meshlet culling, depth pyramid, prepasses).
    SpeedCardCullUs = "lane_speed_card_cull_depth_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, shadow maps and cascades (rasterized).
    SpeedCardShadowsUs = "lane_speed_card_shadows_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, tiled lighting.
    SpeedCardTiledUs = "lane_speed_card_tiled_light_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, skinning and deformation.
    SpeedCardSkinUs = "lane_speed_card_skin_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, effects (particles, decals, trails, glass).
    SpeedCardEffectsUs = "lane_speed_card_effects_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, water.
    SpeedCardWaterUs = "lane_speed_card_water_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, sky, weather, fog and volumetrics.
    SpeedCardSkyUs = "lane_speed_card_sky_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, the HUD and screen-space draws.
    SpeedCardHudUs = "lane_speed_card_hud_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame, the title's own copies, mips and blits (shaders).
    SpeedCardCopiesUs = "lane_speed_card_title_copies_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame of the title's timed commands in no family and no pass (the log's "card by pass" line names the costliest).
    SpeedCardRestUs = "lane_speed_card_rest_us", Us, Gauge;
    /// Lane speed-8b: of that rest, programs whose container carries no name.
    SpeedCardUnnamedUs = "lane_speed_card_unnamed_us", Us, Gauge;
    /// Lane speed-8b: card µs a frame between timed commands of a list, after the title's barriers.
    SpeedGapBarriersUs = "lane_speed_gap_barriers_us", Us, Gauge;
    /// Lane speed-8b: the same after copies and clears (not timed themselves).
    SpeedGapCopiesUs = "lane_speed_gap_copies_clears_us", Us, Gauge;
    /// Lane speed-8b: the same at lists' ends, from the last timed command to our closing work, nothing of the title's between.
    SpeedGapListEndsUs = "lane_speed_gap_list_ends_us", Us, Gauge;
    /// Lane speed-8b: the same with nothing recorded between, or our state changes.
    SpeedGapOtherUs = "lane_speed_gap_other_us", Us, Gauge;
    /// Lane speed-8b: between lists, the card waiting for a title list whose call was not made yet: before the title called.
    SpeedBetweenTitleUs = "lane_speed_between_title_us", Us, Gauge;
    /// Lane speed-8b: the same after the title called: our line taking it up and preparing it.
    SpeedBetweenLineUs = "lane_speed_between_line_us", Us, Gauge;
    /// Lane speed-8b: between lists, before title lists whose call was made already (the change of list, waits on the queue).
    SpeedBetweenInHandUs = "lane_speed_between_in_hand_us", Us, Gauge;
    /// Lane speed-8b: between lists, the measuring's own: each list's timestamps copied out at its end.
    SpeedBetweenStampsUs = "lane_speed_between_stamps_us", Us, Gauge;
    // -- Appended by lane cpu-7b (2026-12-18; schema stays 3, readers map by name): the
    // CPU block's second part, MUD_PREPARE_SLIM and the refreshes ahead span by span. --
    /// CPU lane (cpu-7b): draws whose direct table entries were left whole (`MUD_PREPARE_SLIM`; with =2 checked hits too), a frame.
    CpuSlimDraws = "lane_cpu_slim_draws", Count, Delta;
    /// CPU lane: table entries so left, a frame.
    CpuSlimEntries = "lane_cpu_slim_entries", Count, Delta;
    /// CPU lane: draws whose kept plan no longer held (a record rewritten, a slot made anew, the list's stamp moved), a frame.
    CpuSlimMissed = "lane_cpu_slim_missed", Count, Delta;
    /// CPU lane: `MUD_PREPARE_SLIM=2` hits whose entries went otherwise through the full way (the slim way would have been wrong; must be 0; event 182 at the first).
    CpuSlimStale = "lane_cpu_slim_stale", Count, Delta;
    /// CPU lane: spans refreshed ahead of the lists, a frame.
    CpuAheadSpans = "lane_cpu_ahead_spans", Count, Delta;
    /// CPU lane: of them, those not said unchanged at once (walked or copied).
    CpuAheadWorked = "lane_cpu_ahead_worked", Count, Delta;
    /// CPU lane: the threads' summed µs on those spans, a frame (against `line_refresh_ahead_us`, the wall).
    CpuAheadSumUs = "lane_cpu_ahead_sum_us", Us, Delta;
    /// CPU lane: the longest single span's µs since the record before (`MUD_AHEAD_LONGEST_FIRST` puts it first).
    CpuAheadLongestUs = "lane_cpu_ahead_longest_us", Us, Gauge;
    // -- Appended by lane speed-8c (2026-12-18; schema stays 3, readers map by name). --
    /// Lane speed-8c: host top levels built again on their list before a replaced program or a copy there could read them (dead top-level builds), a frame.
    SpeedRtDeadTops = "lane_speed_rt_dead_tops", Count, Delta;
    /// Lane speed-8c: of the top levels built again in the same builder call, left out (`MUD_RT_SKIP_DEAD_TOPS=1`), a frame.
    SpeedRtDeadTopsSkipped = "lane_speed_rt_dead_tops_skipped", Count, Delta;
    /// Lane speed-8c: host pipelines made after the world's first frame (PipelineCompile events after it), a frame.
    SpeedPipelinesInWorld = "lane_speed_pipelines_in_world", Count, Delta;
    /// Lane speed-8c: of them compiled fresh (neither our library nor the driver's cache had them), a frame.
    SpeedPipelinesFreshInWorld = "lane_speed_pipelines_fresh_in_world", Count, Delta;
    // -- Appended by lane bb-ab (2026-12-18; schema stays 3, readers map by name). --
    /// `MUD_AB`'s phase when the frame was recorded (the GPU crate's
    /// `ab::phase_word`): 0 without `MUD_AB`, else `(phase number + 1) << 8 |
    /// the phase's bits` (switch n of `MUD_AB` on where bit n is set; at most
    /// 8 switches). [`ab_phase`] splits it; the report's A/B section reads it.
    AbPhase = "ab_phase", Bits, Gauge;
    // -- Appended by lane tex-late (2026-12-18; schema stays 3, readers map by name). --
    /// Lane tex-late: textures found changed past the fill hold's window while a streaming read (DirectStorage, a file, the pager) was landing in their memory, a frame (held or not; uploaded then they show the blocks not landed yet: black).
    TexMidfillFound = "lane_tex_midfill_found", Count, Delta;
    /// Lane tex-late: of them held until their bytes settled (`MUD_FILL_HOLD_STREAMING`), a frame.
    TexMidfillHeld = "lane_tex_midfill_held", Count, Delta;
    /// Lane tex-late: of them uploaded part filled all the same (the switch off, or that upload's hold capped already), a frame.
    TexMidfillUploaded = "lane_tex_midfill_uploaded", Count, Delta;
    // -- Appended by lane mem-4a5 (2026-12-19; schema stays 3, readers map by
    // name): the texture blocks per second, what pins them, MUD_VRAM_STEADY. --
    /// Lane mem-4a5: blocks of textures made (32 MB each), a frame.
    MemBlocksMade = "lane_mem_blocks_made", Count, Delta;
    /// Lane mem-4a5: bytes of texture pieces placed in blocks (the streaming's rate), a frame.
    MemPlacedBytes = "lane_mem_placed_bytes", Bytes, Delta;
    /// Lane mem-4a5: presses of `MUD_VRAM_STEADY` begun (the budget falling, ours past 72 % of the lowest budget, a window left out; event 144), a frame.
    MemSteadyPresses = "lane_mem_steady_presses", Count, Delta;
    /// Lane mem-4a5: blocks of textures kept from new pieces now (the hole reclaim's 10 s marks; 0 with `MUD_VRAM_STEADY`).
    MemBlocksDraining = "lane_mem_blocks_draining", Count, Gauge;
    /// Lane mem-4a5: blocks under half full holding bytes no current copy nor known owner holds (the repacking cannot empty them), at its last look.
    MemPinnedBlocks = "lane_mem_pinned_blocks", Count, Gauge;
    /// Lane mem-4a5: those bytes.
    MemPinnerBytes = "lane_mem_pinner_bytes", Bytes, Gauge;
    /// Lane mem-4a5: why `MUD_VRAM_STEADY` is pressed now: 1 the budget fell, 2 ours past the pre-line, 4 a window left in the PC's memory (0: not).
    MemSteadyPressed = "lane_mem_steady_pressed", Bits, Gauge;
    // -- Appended by lane tex-d5 (2026-12-19; schema stays 3, readers map by
    // name): fill holds apart from late finds; textures the title's
    // processor writes uploaded at each submission (MUD_TEX_SUBMIT_WATCH). --
    /// Lane tex-d5: fill holds released that news of the memory began (the change found as it came; no late find), a frame.
    TexHoldNewsReleased = "lane_tex_hold_news_released", Count, Delta;
    /// Lane tex-d5: fill holds released that a look of the schedule began (a late find only if that look was late), a frame.
    TexHoldScheduleReleased = "lane_tex_hold_schedule_released", Count, Delta;
    /// Lane tex-d5: frames the released holds' slots showed their last whole upload (by design), a frame.
    TexHoldFrames = "lane_tex_hold_frames", Count, Delta;
    /// Lane tex-d5: textures of 64 KiB or less found changed past the window while a read landed, uploaded at once whole (`MUD_FILL_HOLD_SMALL_AT_ONCE`), a frame.
    TexHoldSmallAtOnce = "lane_tex_hold_small_at_once", Count, Delta;
    /// Lane tex-d5: textures the title's processor writes, uploaded at each submission when changed (`MUD_TEX_SUBMIT_WATCH`), now.
    TexWatchSlots = "lane_tex_watch_slots", Count, Gauge;
    /// Lane tex-d5: of them taken in, a frame.
    TexWatchAdded = "lane_tex_watch_added", Count, Delta;
    /// Lane tex-d5: their uses by lists (each checked at that list's submission), a frame.
    TexWatchListUses = "lane_tex_watch_list_uses", Count, Delta;
    /// Lane tex-d5: looks of the pass at them that found their memory changed since its own last look (kept up to date by the submissions instead; no late find), a frame.
    TexWatchLooks = "lane_tex_watch_looks", Count, Delta;
    // -- Appended by lane mem-4a6 (2026-12-19; schema stays 3, readers map by
    // name): windows' memory held for nothing, MUD_WINDOW_RECYCLE and MUD_WINDOW_PACK. --
    /// Lane mem-4a6: bytes of windows given a quarantined window's buffer instead of new memory (`MUD_WINDOW_RECYCLE`; 4 MiB each on the default grid), a frame.
    MemWinRecycledBytes = "lane_mem_win_recycled_bytes", Bytes, Delta;
    /// Lane mem-4a6: bytes of windows moved out of sparse blocks of windows into the others' holes (`MUD_WINDOW_PACK`), a frame.
    MemWinPackedBytes = "lane_mem_win_packed_bytes", Bytes, Delta;
    /// Lane mem-4a6: bytes the quarantine would hold now but for the recycling (recycled within the last quarantine time).
    MemWinSavedBytes = "lane_mem_win_saved_bytes", Bytes, Gauge;
}

/// The card's time a frame in parts finer than the families (lane
/// rw-cardrest, 2026-12-20): the title's timed time in no family and no pass
/// (`lane_speed_card_rest_us`, "rest") by what its programs are, and our own
/// work on the card ("ours", `card_ours_us`) by what it is. Event
/// `card_part` (305) carries one part per costs window, `aux` its place
/// here; the bench report adds them to its passes by [`NAMES`].
pub mod card_parts {
    /// The parts' short names (the bench's passes, the detector's text).
    pub const NAMES: [&str; 20] = [
        "rest_vegetation",
        "rest_position_only",
        "rest_material",
        "rest_luminance",
        "rest_ao_depth",
        "rest_vbuffer",
        "rest_unnamed",
        "rest_mesh_other",
        "rest_draw_other",
        "rest_compute_other",
        "ours_upscaler",
        "ours_framegen",
        "ours_rt",
        "ours_present",
        "ours_list_ends",
        "ours_stamps_out",
        "ours_card_copies",
        "ours_uploads",
        "ours_lighting",
        "ours_other",
    ];
    /// What each part is, for the report.
    pub const LABELS: [&str; 20] = [
        "vegetation, trees and impostors (Octa, SLOD, Tree, Grass, Wind)",
        "position-only mesh draws (depth or shadow casters, `PositionOnly`)",
        "material masks and tiles",
        "luminance and exposure (bilateral grid, histograms)",
        "ambient occlusion and depth processing (HBO, SSAO)",
        "visibility buffers for rays (`VBuffer`)",
        "programs with no name",
        "other named mesh draws",
        "other named draws",
        "other named dispatches",
        "the FidelityFX upscaler",
        "frame generation (its prepare pass, our in-between frames)",
        "host ray tracing's builds",
        "the present: the picture copied out, the overlay",
        "our closing work at lists' ends",
        "lists' timestamps copied out (the measuring's own)",
        "card copies: sent up, hashed, compared",
        "texture uploads and copies ahead of lists",
        "our lighting stand-ins",
        "other work of ours (argument clamps, zeroing)",
    ];
    /// The first part of ours; those before it split the rest.
    pub const OURS_FIRST: usize = 10;
}

/// [`Col::AbPhase`]'s word (lane bb-ab, 2026-12-18).
pub mod ab_phase {
    /// The word of phase `number` whose switches are `bits`.
    pub fn pack(number: u64, bits: u32) -> u64 {
        (number + 1) << 8 | u64::from(bits & 0xff)
    }

    /// (phase number, bits) of a word; `None` for 0 (no `MUD_AB`).
    pub fn unpack(word: u64) -> Option<(u64, u32)> {
        (word != 0).then(|| ((word >> 8).saturating_sub(1), (word & 0xff) as u32))
    }
}

/// The reserved column blocks of schema 3, by lane: (lane, first, last).
pub const RESERVED_COLS: &[(&str, Col, Col)] = &[
    ("cars / stale data", Col::SharedForwards, Col::SharedLookupUs),
    ("compaction", Col::CompactC0, Col::CompactU0),
    ("memory", Col::MemC0, Col::MemWinBlocksPacking),
    ("RT accuracy", Col::RtAccC0, Col::RtAccU1),
    ("CPU / submission", Col::CpuC0, Col::CpuG0),
    ("speed (lanes speed-8a, speed-8d)", Col::SpeedPresentOverlapped, Col::SpeedPresentWaitUs),
    // Appended after the blocks at the Stage 2 merge.
    ("cars / stale data: holds", Col::CarsHoldSwept, Col::CarsHoldOldestFrames),
    ("memory: RT slabs, windows", Col::MemSlabRatioPct, Col::MemWinQuarantineBytes),
    ("cars / stale data: windows", Col::CarsWindowForwards, Col::CarsLandScanUs),
    ("memory: the rest split", Col::MemVramWindowsLoose, Col::MemUpCopyTrimmed),
    ("memory: RAM by owner (ram-4b)", Col::RamTitleTexPool, Col::RamTrimmed),
    ("memory: the title's streaming (ram-4c)", Col::RamTitlePoolUsed, Col::RamTitleBatches),
    ("RT accuracy: self-hits, rays with no length, unran binds", Col::RtAccGiRays, Col::RtAccBoundUnran),
    ("speed: the card by pass, its untimed time (speed-8b)", Col::SpeedCardCullUs, Col::SpeedBetweenStampsUs),
    ("CPU / submission: prepare slim, refreshes ahead (cpu-7b)", Col::CpuSlimDraws, Col::CpuAheadLongestUs),
    ("speed: dead top levels, pipelines made in the world (speed-8c)", Col::SpeedRtDeadTops, Col::SpeedPipelinesFreshInWorld),
    ("textures: found changed while reads land (tex-late)", Col::TexMidfillFound, Col::TexMidfillUploaded),
    ("memory: texture blocks per second, pins, MUD_VRAM_STEADY (mem-4a5)", Col::MemBlocksMade, Col::MemSteadyPressed),
    ("textures: fill holds apart from late finds, submission watch (tex-d5)", Col::TexHoldNewsReleased, Col::TexWatchLooks),
    ("memory: windows held for nothing, recycle and pack (mem-4a6)", Col::MemWinRecycledBytes, Col::MemWinSavedBytes),
];

/// Columns of schema 3 kept for a source that does not exist yet (0 until a
/// lane wires one; the report says so).
pub const RESERVED_SOURCES: &[Col] =
    &[Col::LevelsShort, Col::NanRtOutputs, Col::NanHistory, Col::TitleWorkersReadyUs];

/// Event codes reserved by lane (schema 3): a lane records its own kinds
/// with [`crate::event_raw`] and a code of its range, and gives the black
/// box's owner their names and fields to add to [`EventKind`] (codes keep
/// their meaning; the report shows unknown codes by number until then).
pub mod reserved_events {
    use std::ops::Range;
    pub const CARS: Range<u16> = 100..120;
    pub const COMPACTION: Range<u16> = 120..140;
    pub const MEMORY: Range<u16> = 140..160;
    pub const RT_ACCURACY: Range<u16> = 160..180;
    pub const CPU: Range<u16> = 180..200;
    pub const BLACK_BOX: Range<u16> = 200..220;
    pub const SPEED: Range<u16> = 220..240;
    /// The learning plan's shader tuning (Systems B and C), 2026-12-23:
    /// 862-869 named in [`super::EventKind`].
    pub const TUNING: Range<u16> = 862..870;
    /// The shader tuning's own kinds (B1-B4), 875-881, all named. 883 is
    /// held, outside it, for `tuning_switch_arm` (put off with the switch
    /// duel): no kind may take it.
    pub const TUNING_MORE: Range<u16> = 875..882;
    /// The code held for the switch duel's arm (not a kind yet).
    pub const TUNING_SWITCH_ARM: u16 = 883;
    /// The learning plan's streaming library (Phase 0 and System A),
    /// 2026-12-23: 897-906 named; 907-909 kept for A4's optional
    /// texture-ahead step.
    pub const LIBRARY: Range<u16> = 897..910;
    /// Mud-Vision (the CMAC engine's AMD-only frame generator, `CMAC_AMD_MUDVISION`, 2026-12-29;
    /// `cmac-gpu`'s `gdfg::mudvision::events`): 1002-1023 named in [`super::EventKind`], none
    /// spare. Also in [`SPEED_PLAN`] as `"speed plan: mud-vision"`, so `amd_speed::event` accepts
    /// its codes.
    pub const MUDVISION: Range<u16> = 1002..1024;

    /// The AMD speed plan's coding lanes (registry step 0, 2026-12-26): each records its own
    /// kinds with codes of its ranges alone (`cmac-gpu`'s `amd_speed::event`),
    /// and the registry names them in [`super::EventKind`] at the end (named at
    /// the hook pass, 2026-12-26: every code a lane used, 704-978). The
    /// registry's spares are given out on request: 712-713 the registry's own,
    /// 714 pieces-host, 715-719 and 737 mips, 738 shader-replace's p05-s3 twin, 939 the frame heap
    /// start-up guard (2026-12-26), 739 twin-frame p04-s3's slots (2026-12-27), 758 mips' kept
    /// ceiling live by the card's room (np-keptlive, 2026-12-27), 759 the host lists that did not
    /// close (np-narrow, 2026-12-27), 933 and 938 the next plan's translator overhaul (np-n1harness,
    /// scale-7, 2026-12-27); 934-937 the order 66 measurement build (o66-measure, 2026-12-28).
    pub const SPEED_PLAN: &[(Range<u16>, &str)] = &[
        (970..975, "speed plan: registry"),
        (976..979, "speed plan: registry"),
        (712..720, "speed plan: registry (spare)"),
        (737..740, "speed plan: registry (spare)"),
        (758..760, "speed plan: registry (spare)"),
        (933..940, "speed plan: registry (spare)"),
        (785..793, "speed plan: twin-frame"),
        (923..930, "speed plan: twin-frame"),
        (793..801, "speed plan: barrier-tally"),
        (801..809, "speed plan: submission"),
        (851..859, "speed plan: submission"),
        (809..817, "speed plan: draw-indirect"),
        (817..825, "speed plan: mips"),
        (825..833, "speed plan: memory-shadow"),
        (833..841, "speed plan: texture-upload"),
        (841..849, "speed plan: descriptors"),
        (764..772, "speed plan: pieces-host"),
        (772..780, "speed plan: shader-replace"),
        // (2026-12-28, translator plan phase 3: the hand programs, their twin and the replacements left
        // out by name; 733-736.)
        (733..737, "speed plan: shader-replace"),
        (742..750, "speed plan: cache-async"),
        (750..758, "speed plan: loader-title"),
        (721..729, "speed plan: translator-tune"),
        (704..712, "speed plan: translator-pipeline"),
        // (2026-12-29, waste hunt #11, `CMAC_AMD_XR3_60AA`: 913 used, 914 held.)
        (913..915, "speed plan: waste hunt"),
        // (2026-12-29, waste hunt #1, `CMAC_AMD_HEAP_SAME`: 918-919.)
        (918..920, "speed plan: waste hunt"),
        // (2026-12-29, Mud-Vision, the AMD-only frame generator: [`MUDVISION`], 1002-1023.)
        (1002..1024, "speed plan: mud-vision"),
    ];

    /// The speed plan's lane a code belongs to, if one of [`SPEED_PLAN`]'s.
    pub fn speed_plan_lane(code: u16) -> Option<&'static str> {
        SPEED_PLAN.iter().find(|(r, _)| r.contains(&code)).map(|(_, n)| *n)
    }

    /// The lane a code belongs to, if reserved.
    pub fn lane_of(code: u16) -> Option<&'static str> {
        if code == TUNING_SWITCH_ARM {
            return Some("learning: shaders");
        }
        if let Some(lane) = speed_plan_lane(code) {
            return Some(lane);
        }
        [
            (CARS, "cars / stale data"),
            (COMPACTION, "compaction"),
            (MEMORY, "memory"),
            (RT_ACCURACY, "RT accuracy"),
            (CPU, "CPU / submission"),
            (BLACK_BOX, "black box"),
            (SPEED, "speed"),
            (TUNING, "learning: shaders"),
            (TUNING_MORE, "learning: shaders"),
            (LIBRARY, "learning: library"),
        ]
        .into_iter()
        .find(|(r, _)| r.contains(&code))
        .map(|(_, n)| n)
    }
}

/// Detector ids claimed by the learning plan (2026-12-23) before their
/// detectors exist, so the lanes that write them never collide: a lane adds
/// its [`crate::detect::Detector`] with exactly this id and name. Verdict
/// events keep the id, so an id is never reused.
pub mod reserved_detectors {
    /// `(id, name, what it covers)`.
    pub const LEARNING: &[(u16, &str, &str)] = &[
        (862, "tuning_state", "choices, rejects, the whole-frame result, the C2 line (events 862-869)"),
        (865, "lds_auto_trim", "the automatic group-memory trim, C2 (event 865)"),
        (866, "new_work_maker", "which learning parts are on per card maker and why (event 860)"),
        (867, "tuning_exact", "a choice without a proof (events 862, 863, 867)"),
        (868, "const_guard_cost", "learned constants' guard cost, C1 (event 868)"),
        (879, "tuning_duels", "the timing duels, B4 (events 879-881)"),
        (897, "stream_at_hitch", "streaming at hitches, Phase 0 (events 897, 903)"),
        (898, "library_learning", "the library's verdicts and hit rate run by run, A1/A2/A4 (898, 900-906)"),
        (899, "area_map", "the area map, A3 (event 899)"),
        (907, "learning_settings", "the launcher's learning settings and resets, A5"),
    ];

    /// The name claimed for detector `id`, if the learning plan claimed it.
    pub fn name_of(id: u16) -> Option<&'static str> {
        LEARNING.iter().find(|(i, _, _)| *i == id).map(|(_, n, _)| *n)
    }
}

/// The bits of [`Col::StandInRan`]: which stand-ins for ray-traced light ran
/// during the frame (the GPU crate's `ambient::after`).
pub mod standin_ran {
    /// The stand-in indirect light (MUD_AMBIENT).
    pub const LIGHT: u64 = 1 << 0;
    /// The reflections' stand-ins (MUD_REFLECT_STANDIN and kin).
    pub const REFLECT: u64 = 1 << 1;
    /// Interior light on an AMD card.
    pub const LARP: u64 = 1 << 2;
    /// The laser / particle depth march.
    pub const MARCH: u64 = 1 << 3;
    /// The traced light kept for the builder's rest frames.
    pub const KEPT: u64 = 1 << 4;
}

pub mod yield_bits {
    /// The title's front end (start screens, loading) is up.
    pub const FRONTEND: u64 = 1 << 0;
    /// The player paused the title.
    pub const USER_PAUSE: u64 = 1 << 1;
    /// A menu paused the title.
    pub const MENU_PAUSE: u64 = 1 << 2;
    /// The system paused the title.
    pub const SYS_PAUSE: u64 = 1 << 3;
    /// No local player (loading).
    pub const NO_PLAYER: u64 = 1 << 4;
    /// The pause menu's HUD component is shown.
    pub const PAUSE_MENU: u64 = 1 << 5;
    /// The shop menu's HUD component is shown.
    pub const SHOP_MENU: u64 = 1 << 6;
    /// The weapon / equipment / radio wheel is open.
    pub const RADIAL: u64 = 1 << 7;
    /// The title turned its look off on the look block (a minigame).
    pub const LOOK_LOCKED: u64 = 1 << 8;
    /// The mouse steers a stick (Alt held, a drag, aircraft).
    pub const MOUSE_ON_STICK: u64 = 1 << 9;
    /// The mouse is not captured, or keyboard and mouse are off.
    pub const NOT_CAPTURED: u64 = 1 << 10;
    /// The title has not asked for the camera lately (the map, a cutscene).
    pub const NOT_ASKED: u64 = 1 << 11;

    /// The reasons in words, for the report.
    pub fn words(bits: u64) -> String {
        let names = [
            (FRONTEND, "front end"),
            (USER_PAUSE, "paused"),
            (MENU_PAUSE, "menu pause"),
            (SYS_PAUSE, "system pause"),
            (NO_PLAYER, "no player"),
            (PAUSE_MENU, "pause menu"),
            (SHOP_MENU, "shop menu"),
            (RADIAL, "weapon wheel"),
            (LOOK_LOCKED, "look off (minigame)"),
            (MOUSE_ON_STICK, "mouse on a stick"),
            (NOT_CAPTURED, "not captured"),
            (NOT_ASKED, "camera not asked"),
        ];
        let said: Vec<&str> = names.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| *n).collect();
        if said.is_empty() { "none".into() } else { said.join(", ") }
    }
}

/// Columns in the frame record.
pub const COLS: usize = COUNTERS.len();

/// The bits of [`Col::Flags`].
pub mod flags {
    /// The producer saw a hitch on this frame.
    pub const HITCH: u64 = 1 << 0;
    /// A mark was made during this frame.
    pub const MARK: u64 = 1 << 1;
    /// The F2 recording was on.
    pub const RECORDING: u64 = 1 << 2;
    /// A generated (frame generation) frame.
    pub const GENERATED: u64 = 1 << 3;
    /// A loading screen was up (or a screen of the title's UI only: boot
    /// screens, menus, the map; [`super::ui_only`]).
    pub const LOADING: u64 = 1 << 4;
    /// Our own menu (F1 or F11) was open (lane rw-lows-card, 2026-12-21): its
    /// pictures sent up made the card's worst spikes of drives 9 and 10.
    pub const OUR_MENU: u64 = 1 << 5;
}

/// Screens of the title's UI only (2026-12-18): loading and boot screens,
/// menus, the map. Told by their few draws: over the last [`ui_only::WINDOW`]
/// frames, fewer than [`ui_only::MAX_DRAWS`] draws and
/// [`ui_only::MAX_DISPATCHES`] dispatches a frame on average (the world:
/// 3,000 to 19,000 draws and 1,500 to 5,000 dispatches; the boot and loading
/// screens of session-1797564062: 0 to 22 draws; its pause menu 92 draws and
/// 228 dispatches at 8 ms). Such frames are flagged [`flags::LOADING`] (by the
/// engine as it records them, and by the reader for older sessions), so the
/// frame rate, lows, hitches and image checks count the game's frames only.
pub mod ui_only {
    use super::{Col, FrameRec, flags};

    pub const WINDOW: usize = 32;
    pub const MAX_DRAWS: u64 = 400;
    pub const MAX_DISPATCHES: u64 = 800;
    /// A session whose frames never reach this many draws has no draw
    /// counts to go by (tests, imports): nothing is flagged.
    pub const WORLD_DRAWS: u64 = 2_000;

    /// The rolling window.
    #[derive(Clone, Debug)]
    pub struct Tracker {
        draws: [u64; WINDOW],
        dispatches: [u64; WINDOW],
        at: usize,
        n: usize,
        sum: (u64, u64),
    }

    impl Default for Tracker {
        fn default() -> Self {
            Tracker { draws: [0; WINDOW], dispatches: [0; WINDOW], at: 0, n: 0, sum: (0, 0) }
        }
    }

    impl Tracker {
        /// One frame's counts in; whether the window looks like UI only.
        pub fn push(&mut self, draws: u64, dispatches: u64) -> bool {
            self.sum.0 = self.sum.0 - self.draws[self.at] + draws;
            self.sum.1 = self.sum.1 - self.dispatches[self.at] + dispatches;
            self.draws[self.at] = draws;
            self.dispatches[self.at] = dispatches;
            self.at = (self.at + 1) % WINDOW;
            self.n = (self.n + 1).min(WINDOW);
            let n = self.n as u64;
            self.sum.0 < MAX_DRAWS * n && self.sum.1 < MAX_DISPATCHES * n
        }

        /// Whether the window draws as the world does: [`WORLD_DRAWS`] a
        /// frame on average (lane bb-ab, 2026-12-18: the title's loading
        /// state read 1 under 8,000-draw world frames, 70-90% of some 20 s
        /// phases of session-1797635181; such frames are the game's).
        pub fn world(&self) -> bool {
            self.n > 0 && self.sum.0 >= WORLD_DRAWS * self.n as u64
        }
    }

    /// The frames of `frames` (in time order) whose window ([`WINDOW`]
    /// frames up to them) draws as the world does ([`Tracker::world`]),
    /// whatever their flags (lane bb-ab).
    pub fn world_frames(frames: &[FrameRec]) -> Vec<bool> {
        let mut t = Tracker::default();
        frames
            .iter()
            .map(|f| {
                t.push(f.get(Col::Draws), f.get(Col::Dispatches));
                t.world()
            })
            .collect()
    }

    /// Flags the UI-only frames of `frames` (in time order) [`flags::LOADING`];
    /// how many were flagged now. Nothing when no frame reaches
    /// [`WORLD_DRAWS`].
    pub fn mark(frames: &mut [FrameRec]) -> usize {
        if !frames.iter().any(|f| f.get(Col::Draws) >= WORLD_DRAWS) {
            return 0;
        }
        let mut t = Tracker::default();
        let mut n = 0;
        for f in frames.iter_mut() {
            if t.push(f.get(Col::Draws), f.get(Col::Dispatches)) && f.get(Col::Flags) & flags::LOADING == 0 {
                f.set(Col::Flags, f.get(Col::Flags) | flags::LOADING);
                n += 1;
            }
        }
        n
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn f(draws: u64, dispatches: u64) -> FrameRec {
            let mut r = FrameRec::ZERO;
            r.set(Col::Draws, draws);
            r.set(Col::Dispatches, dispatches);
            r
        }

        #[test]
        fn menus_and_loading_are_flagged_the_world_is_not() {
            let mut v: Vec<FrameRec> = (0..100).map(|_| f(11, 1)).collect();
            v.extend((0..200).map(|i| f(if i % 7 == 0 { 0 } else { 6000 }, 2400)));
            v.extend((0..100).map(|_| f(92, 228)));
            mark(&mut v);
            let loading = |r: &FrameRec| r.get(Col::Flags) & flags::LOADING != 0;
            assert!(v[..100].iter().all(loading), "boot screens");
            assert!(v[140..300].iter().all(|r| !loading(r)), "the world, a frame of 0 draws among it too");
            assert!(v[340..].iter().all(loading), "the menu");
        }

        #[test]
        fn sessions_without_draw_counts_are_left_alone() {
            let mut v: Vec<FrameRec> = (0..100).map(|_| f(0, 0)).collect();
            assert_eq!(mark(&mut v), 0);
        }
    }
}

impl Col {
    /// Its place in [`FrameRec::v`].
    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn def(self) -> &'static CounterDef {
        &COUNTERS[self as usize]
    }

    pub fn name(self) -> &'static str {
        self.def().name
    }

    pub fn from_index(i: usize) -> Option<Col> {
        ALL_COLS.get(i).copied()
    }

    pub fn from_name(name: &str) -> Option<Col> {
        ALL_COLS.iter().copied().find(|c| c.name() == name)
    }
}

/// One frame's counters (fixed columns, [`COLS`] × 8 bytes). Producers fill
/// it with [`FrameRec::set`] and hand it to [`crate::frame`].
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FrameRec {
    pub v: [u64; COLS],
}

impl FrameRec {
    pub const ZERO: FrameRec = FrameRec { v: [0; COLS] };

    #[inline]
    pub fn get(&self, c: Col) -> u64 {
        self.v[c as usize]
    }

    #[inline]
    pub fn set(&mut self, c: Col, value: u64) {
        self.v[c as usize] = value;
    }

    #[inline]
    pub fn add(&mut self, c: Col, value: u64) {
        let slot = &mut self.v[c as usize];
        *slot = slot.wrapping_add(value);
    }

    /// A microseconds column in milliseconds.
    pub fn ms(&self, c: Col) -> f64 {
        self.get(c) as f64 / 1000.0
    }

    pub fn frame(&self) -> u64 {
        self.get(Col::Frame)
    }

    pub fn time_us(&self) -> u64 {
        self.get(Col::TimeUs)
    }
}

impl Default for FrameRec {
    fn default() -> Self {
        FrameRec::ZERO
    }
}

impl std::fmt::Debug for FrameRec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut m = f.debug_map();
        for (c, v) in ALL_COLS.iter().zip(self.v) {
            if v != 0 {
                m.entry(&c.name(), &v);
            }
        }
        m.finish()
    }
}

impl std::ops::Index<Col> for FrameRec {
    type Output = u64;
    fn index(&self, c: Col) -> &u64 {
        &self.v[c as usize]
    }
}

impl std::ops::IndexMut<Col> for FrameRec {
    fn index_mut(&mut self, c: Col) -> &mut u64 {
        &mut self.v[c as usize]
    }
}

macro_rules! event_kinds {
    ($( $(#[doc = $doc:literal])* $id:ident = $code:literal, $name:literal, [$f0:literal, $f1:literal, $f2:literal, $f3:literal]; )*) => {
        /// What an event is. The code is stored in [`EventRec::kind`]; codes
        /// up to 999 are this table's (append new kinds), 1000 and above are
        /// free for experiments ([`EventRec::kind_code`] keeps any code).
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum EventKind { $( $(#[doc = $doc])* $id = $code, )* }

        impl EventKind {
            /// Every kind, in code order.
            pub const ALL: &'static [EventKind] = &[ $( EventKind::$id, )* ];

            pub fn from_code(code: u16) -> Option<EventKind> {
                match code { $( $code => Some(EventKind::$id), )* _ => None }
            }

            /// Its name in files and reports (never renamed).
            pub fn name(self) -> &'static str {
                match self { $( EventKind::$id => $name, )* }
            }

            /// What `p[0..4]` hold ("" = unused).
            pub fn fields(self) -> [&'static str; 4] {
                match self { $( EventKind::$id => [$f0, $f1, $f2, $f3], )* }
            }

            pub fn help(self) -> &'static str {
                match self { $( EventKind::$id => concat!($($doc),*), )* }
            }
        }
    };
}

event_kinds! {
    /// A texture found changed after its upload (draw/late_find.rs LATE FIND).
    /// `frames`: [`crate::payload::pack_u16x4`] of (frames after the upload,
    /// stale least, stale most, frames since its last writer or 0xFFFF);
    /// `aux`: [`crate::payload::late_aux`] (2026-12-18).
    LateFind = 1, "late_find", ["slot", "address", "frames", "fmt_w_h"];
    /// A texture found changed on a marked look (MARKED FIND). `frames`:
    /// (frames after the upload, frames since its last writer, 0, 0);
    /// `aux`: [`crate::payload::marked_aux`].
    MarkedFind = 2, "marked_find", ["slot", "address", "frames", "fmt_w_h"];
    /// A texture uploaded again. `fmt_w_h`: [`pack_fmt_w_h`].
    Reupload = 3, "reupload", ["slot", "address", "bytes", "fmt_w_h"];
    /// A re-upload looked at again N frames later; `differs` 1 = changed since.
    ReuploadSettled = 4, "reupload_settled", ["slot", "address", "differs", "frames_after"];
    /// A slot showed another texture than the one asked for.
    /// `kin`: [`crate::payload::kin`].
    SlotShownOther = 5, "slot_shown_other", ["slot", "asked_address", "shown_address", "kin"];
    /// A slot began showing a stand-in (`reason`: the producer's code).
    StandInBegin = 6, "stand_in_begin", ["slot", "address", "stand_in", "reason"];
    /// A slot stopped showing a stand-in.
    StandInEnd = 7, "stand_in_end", ["slot", "address", "held_frames", "held_us"];
    /// The VRAM budget changed.
    BudgetChange = 8, "budget_change", ["old_bytes", "new_bytes", "in_use_bytes", "segment"];
    /// The process stalled (no thread of ours ran) for `gap_us`.
    /// `class`: 1 over 30 ms, 2 over 100 ms.
    Stall = 9, "stall", ["gap_us", "threads", "class", ""];
    /// A lock held long; the lock's name in `text`. `kind`:
    /// [`crate::payload::lock`]; `top_cause`: [`crate::payload::pack_u32x2`]
    /// of (the biggest cause's index + 1, its µs).
    LockHold = 10, "lock_hold", ["held_us", "waiters", "kind", "top_cause"];
    /// A pipeline compiled.
    PipelineCompile = 11, "pipeline_compile", ["hash", "us", "kind", "fresh"];
    /// Draws waited for (or skipped for) a pipeline being made.
    PipelineWait = 12, "pipeline_wait", ["hash", "us", "draws_skipped", "screen"];
    /// A DirectStorage request that went oddly (`what`: the producer's code).
    DsAnomaly = 13, "ds_anomaly", ["request", "bytes", "us", "what"];
    /// What was going on when the device was lost.
    DeviceLostContext = 14, "device_lost_context", ["reason", "last_fence", "completed_fence", "frame"];
    /// A mark (F4, a hotkey, a test script); its label in the note.
    Mark = 15, "mark", ["n", "source", "", ""];
    /// A setting changed: its name in `text`, its value in the note.
    Setting = 16, "setting", ["value", "", "", ""];
    /// A hitch frame with its likely cause (`cause`: detectors' code; `confidence` in percent).
    Hitch = 17, "hitch", ["frame_us", "baseline_us", "cause", "confidence"];
    /// A detector's verdict: title in the note.
    Verdict = 18, "verdict", ["detector", "severity", "confidence", "first_frame"];
    /// A log line (WARN/ERROR or a chosen target): target in `text`, message in the note.
    LogEvent = 19, "log_event", ["level", "shape", "", ""];
    /// A window of title memory left in the PC's memory, read over the bus
    /// (`why`: [`crate::payload::window`]; 2026-12-18).
    WindowToBus = 20, "window_to_bus", ["bytes", "why", "in_use_bytes", "budget_bytes"];
    /// A window moved from the PC's memory back onto the card (`with_slots`
    /// 1: one descriptor slots view, moved with them).
    WindowBack = 21, "window_back", ["start", "bytes", "with_slots", ""];
    /// Something wrong seen on the presented picture's thumbnail
    /// ([`crate::detect::image`]; 2026-12-18). `what`: kind (bits 0..7,
    /// [`crate::detect::image::Kind`]), frames it lasted (bits 8..15), grid
    /// cells (bits 16..23), the picture's frame number (bits 32..63); `cell`:
    /// `pack_u16x4(x, y, w, h)` in thumbnail pixels; `colour`: 0xRRGGBB;
    /// `score`: thousandths (bits 0..15), the picture's µs (bits 16..63).
    /// [`crate::detect::image::Anomaly::payload`] / `from_event`.
    ImageAnomaly = 22, "image_anomaly", ["what", "cell", "colour", "score"];
    /// A part of an armed frame's draw table (F4 / Ctrl+F4, the GPU crate's
    /// `bbattr`; 2026-12-18): the note holds CSV lines
    /// ([`crate::report::attr`]; part 0 starts with the header). `frame`:
    /// the armed frame; `part`: 0, 1, …; `lines`: CSV lines in this part;
    /// `draws`: rows (draws and dispatches) in the whole table. `aux` bit 0:
    /// the table was cut to fit (the CSV file beside the session has it all).
    DrawTable = 23, "draw_table", ["frame", "part", "lines", "draws"];
    /// The exposure F2's pictures are made 8-bit with, once a second of the
    /// recording (the GPU crate's `overlay::pictures`; 2026-12-18).
    /// `exposure`: its f32 bits; `source`: 0 not floats (shown as given),
    /// 1 the game's, 2 ours (asked: `MUD_REC_PICTURES_LOOK=ours`), 3 ours
    /// (the game's not read yet); `game`: `pack_u32x2(f32 bits of the
    /// game's exposure, of its log)` from its exposure program's 1x1
    /// target, 0 if not read; `pre_exposure`: f32 bits of the upscaler's
    /// pre-exposure (0: not told).
    PictureExposure = 24, "picture_exposure", ["exposure", "source", "game", "pre_exposure"];
    /// The per-slot texture events of one second, counted ([`crate::slots`];
    /// 2026-12-18): each word `pack_u32x2(seen, recorded)` of stand-ins
    /// begun, ended and slots shown another texture; `repeats_capped`:
    /// `pack_u32x2(given again while open or shown again within the
    /// minute, held back by the caps)`. [`crate::slots::Tally`].
    SlotTally = 25, "slot_tally", ["begins", "ends", "shown_other", "repeats_capped"];
    /// A draw read memory before its writer's work was done (the GPU
    /// crate's `host::early`; 2026-12-18): `reader` / `writer` the read and
    /// the written memory's title addresses, `sizes` `pack_u32x2(read
    /// bytes, written bytes)` (saturating), `program`: the reading draw's
    /// program name hash (`payload::fnv64`); text = the program's name.
    ReadTooEarly = 26, "read_too_early", ["reader", "writer", "sizes", "program"];
    /// Data-format slots that waited for their texture (the GPU crate's
    /// `descriptor::host::data_stand`, `MUD_DATA_STAND`; 2026-12-18), at
    /// most one a second, counts since the last: given a stand-in of their
    /// own format, kept their previous view of another data format of the
    /// same dimension and kind of number, left null (zeros, black);
    /// `last_null` = host format | dimension << 16 of the last left null.
    /// `aux`: [`crate::payload::data_stand`] bits of why nulls were left.
    DataStand = 27, "data_stand", ["stand_ins", "kept", "nulls", "last_null"];
    /// Reads too early and what `MUD_SHADER_WRITES_SHARED` did about them,
    /// at most one a second, counts since the last (the GPU crate's
    /// `host::shared_writes`; 2026-12-18; the frame record has no room left
    /// for columns): reads of GPU-written data left stale and handled by a
    /// forward (`MUD_EARLY_READS=2` counts them), forwards made and their
    /// bytes. `aux` bit 0: the switch is on.
    EarlyTally = 28, "early_tally", ["stale", "handled", "forwards", "bytes"];
    /// The device-removed data's summary when the device was lost (the GPU
    /// crate's `bbevents::device_lost_dred`, from `MUD_D3D12_DRED`'s
    /// report; 2026-12-18): `program` the first unfinished command's
    /// program hash (its 16 hex digits as a number; 0 not known),
    /// `page_fault_va` the faulting address (0 none), `command` that
    /// command's index in its list, `lists_stopped` how many lists stopped
    /// unfinished; text = the program's hash, note = the summary line.
    DeviceLostDred = 29, "device_lost_dred", ["program", "page_fault_va", "command", "lists_stopped"];
    /// Host compaction of ray-tracing bottom levels (the GPU crate's
    /// `rt::builds::fit`, `MUD_RT_HOST_COMPACT`; 2026-12-18), counts since
    /// the last, one a recorder line (1-5 s) when any moved: `allowed`
    /// `pack_u32x2(levels built with compaction allowed by the host, title
    /// compacted-size posts hidden)`, `dropped` `pack_u32x2(built as the
    /// title asked because the compaction-allowed build was larger than the
    /// range the title gave it, title compacting copies made clones)` (the
    /// high halves since 2026-12-18, `MUD_RT_COMPACT_HIDDEN`; 0 before),
    /// `over_range` `pack_u32x2(rehydrated, built)` levels still larger
    /// than the size the title was told, `compacted` `pack_u32x2(levels
    /// compacted, KB saved)`. `aux` bit 0: host compaction on; bit 1:
    /// `MUD_RT_COMPACT_LONG` on; bit 2: `MUD_RT_COMPACT_HIDDEN` on.
    RtCompaction = 30, "rt_compaction", ["allowed", "dropped", "over_range", "compacted"];
    /// A title descriptor slot of a per-draw table rewritten between the
    /// list's submit and its translation (the GPU crate's
    /// `draw::srv_snap`, `MUD_SNAPSHOT_SRV_TABLES`; 2026-12-18), at most 8
    /// a second: `slot` the title slot (u64::MAX: not known), `old_key` /
    /// `new_key` the record's view key at the submit / now (generation << 32
    /// | index; 0 no view), `program` fnv64 of the reading program's name;
    /// text = that name; `aux` = the entry's byte offset in its table.
    SlotRewritten = 31, "slot_rewritten", ["slot", "old_key", "new_key", "program"];
    /// `MUD_SNAPSHOT_SRV_TABLES`' counts since the last, at most one a
    /// second while records changed (2026-12-18): `made` tables made from
    /// the records as submitted (made or found made in the list),
    /// `differed` records changed since the submit, `compared`
    /// `pack_u32x2(tables compared, lists snapshotted)`, `uncovered`
    /// `pack_u32x2(changed tables not covered: unordered views, picked by
    /// index, too wide; sampled constant-buffer tables changed, 1 in 32)`.
    /// `aux` bit 0: the switch is on.
    SnapTally = 32, "snap_tally", ["made", "differed", "compared", "uncovered"];
    /// Other programs' use of the card's own memory (schema 3; the GPU
    /// crate's `others`, `MUD_BB_GPU_PROCS`): `others` bytes of every
    /// other program on our adapter, `first`..`third` the three largest's
    /// bytes; note = up to five `name MB` of the largest; `aux` bit 0: the
    /// sample followed a budget change.
    GpuProcs = 33, "gpu_procs", ["others", "first", "second", "third"];
    // -- Lane kinds in their reserved ranges ([`reserved_events`]), named at
    // the Stage 2 merge (2026-12-18); the codes are the lanes' own. --
    /// Cars lane: a holder's forwards over a log line (the GPU crate's
    /// `host::shared_writes`, `MUD_SHADER_WRITES_SHARED`, about once a
    /// second, the 8 holders with most): `start` / `length` the holder's
    /// title range; `aux` the mode.
    SharedHolderTally = 100, "shared_holder_tally", ["start", "length", "forwards", "bytes"];
    /// Cars lane: a shader write left with no holder or held only by its
    /// writer, at most 20 a second: `why` 5 no holder, 6 the holder is the
    /// writer; `writer_start` the writer copy's title start; `aux` the mode.
    SharedSkippedWrite = 101, "shared_skipped_write", ["start", "length", "why", "writer_start"];
    /// Cars lane (cars-2b): the gray stand-ins' census saw a slot still gray
    /// past 2 s, once a stand-in: `wait` an index of
    /// [`crate::payload::stand_in::WAITS`], `address` its memory (0 none).
    GrayWait = 110, "gray_wait", ["slot", "wait", "address", "age_ms"];
    /// Memory lane (4a P1, the GPU crate's `vram::floor`,
    /// `MUD_VRAM_FIXED_AIM`): the policy's latch under the fixed line
    /// changed; `aux` 1 latched, 0 let go. `ours` ours with what is kept,
    /// `line` the fixed line, `low_budget` the lowest budget of 60 s,
    /// `target` the drain's target while latched.
    VramFixedLatch = 140, "vram_fixed_latch", ["ours", "line", "low_budget", "target"];
    /// Memory lane (4a P1, `resource::memfix`, `MUD_HOLE_RECLAIM`): the hole
    /// reclaim started (`aux` 1) or ended (0): `holes` bytes of holes, their
    /// `line`, `blocks` the blocks of textures' bytes.
    HoleReclaim = 141, "hole_reclaim", ["holes", "line", "blocks", ""];
    /// Memory lane (4a7, `shadow::windowing`, `MUD_PC_WINDOW_BLOCKS`): a
    /// window left in the PC's memory (with event 20): what making its
    /// buffer cost the asking thread in µs, `placed` 1 in a block of the
    /// PC's memory made resident once, `switch` 1 the switch on.
    WindowMoveCost = 142, "window_move_cost", ["bytes", "us", "placed", "switch"];
    /// Memory lane (4a7, `vram::glide`, `MUD_BUDGET_GLIDE`): the budget floor
    /// fell and the lines' budget glides down to it: the budget given
    /// `before`, the `floor`, the budget `given` at once, the rate in bytes
    /// a second.
    BudgetGlide = 143, "budget_glide", ["before", "floor", "given", "rate"];
    /// Memory lane (Phase G1, the GPU crate's `vram::order`,
    /// `MUD_RESIDENCY_ORDER`): a drain of the residency order let go of
    /// `count` texture copies of `bytes`, coldest first; `hottest_idle` the
    /// least time any of them went unused (tenths of a second), `line` the
    /// order's line; `aux` bits 0-3 the classes let go (unmapped by the
    /// title, stale, levels let go, idle), bit 4 pressed.
    OrderDrain = 145, "order_drain", ["count", "bytes", "hottest_idle", "line"];
    /// Memory lane (Phase G1): a window kept on the card that the windows'
    /// line of before (`old_line`) would have left in the PC's memory;
    /// `aux` 1 placed as hot.
    OrderWindowKept = 146, "order_window_kept", ["bytes", "used", "old_line", "line"];
    /// Memory lane (Phase G1): the order's lines moved by 256 MB or more:
    /// the drain's `line`, new textures' `admit`, the `windows`' line, the
    /// lowest budget of the last minute.
    OrderLines = 147, "order_lines", ["line", "admit", "windows", "floor"];
    /// Memory lane (plan Phase G item 3, the GPU crate's `pool`,
    /// `MUD_POOL_LIFETIMES`), every 5 s: the blocks of textures by lifetime;
    /// `blocks` short-lived | long-lived << 32, the holes of each, `moved`
    /// moved copies placed among the long-lived | refused << 32 in the
    /// stretch; `aux` long-lived blocks started; note = the line.
    PoolLifetimes = 148, "pool_lifetimes", ["blocks", "short_holes", "long_holes", "moved"];
    /// Memory lane (plan Phase G item 4, `mudskipper_hle`'s dstorage
    /// `release`, `MUD_TEX_RAM_RELEASE`), every 10 s: the RAM copies of
    /// streamed GPU pages let go: bytes let go now, pages let go | filled
    /// again << 32 since the start, filled again by our reads | by our looks
    /// << 32, level 3's pages kept for want of a card copy | for our reads
    /// not done << 32 in the stretch; `aux` brakes; note = the line.
    TexRamRelease = 149, "tex_ram_release", ["released", "let_go_filled", "ours_looks", "waits"];
    /// Memory lane (4a P3, `rt::builds::press`, `MUD_RT_SLAB_PRESS_WASTE`):
    /// the slab press by waste turned on (`aux` 1) or off (0): RT structure
    /// memory as a % of live plus work, and the three in bytes; note = the
    /// log line.
    RtSlabWaste = 150, "rt_slab_waste", ["ratio_pct", "memory", "live", "work"];
    /// Memory lane (4a P2, `shadow::windowing`, `MUD_WINDOWS_HOT_GUARD`): a
    /// window of title memory left in the PC's memory, with its heat (frames
    /// of the last 32 a list read it in); `guard` 1 the guard was on.
    WindowToBusHeat = 152, "window_to_bus_heat", ["start", "bytes", "heat", "guard"];
    /// Memory lane (4a P2, `MUD_WINDOWS_HOT_BACK`): a window moved back onto
    /// the card, with its heat; `as_hot` 1 moved as a hot window.
    WindowBackHeat = 153, "window_back_heat", ["start", "bytes", "heat", "as_hot"];
    /// Lane vis-d2 (the GPU crate's `rt::builds::replaced`, `MUD_RT_HOLD_REPLACED`),
    /// once a second at most: structures replaced by a build at their name;
    /// `aux` 1 held until the replacement ran, 0 let go at the record.
    RtReplacedHeld = 154, "rt_replaced_held", ["tops", "tops_after_move", "bottoms", "moves_settled"];
    /// Memory lane (plan Phase G item 2, the GPU crate's `shadow::census`,
    /// `MUD_WINDOW_CENSUS`), every 10 s: the windows of title memory over the
    /// texture pool's page windows (`aux` their count, at most 32,767), their
    /// bytes, the bytes card texture copies with a known upload hold too, the
    /// bytes of windows 95 % or more so duplicated, of those the bytes of
    /// windows only views and copies read; note = the census's line.
    WindowCensus = 155, "window_census", ["bytes", "duplicated", "whole", "whole_served"];
    /// Memory lane (plan Phase G item 5, the GPU crate's `rt::sparse`,
    /// `MUD_RT_POSITIONS_GROW`): the positions' pool's limit moved (`aux` 1
    /// raised, 0 lowered): the limit, the bytes in use, the highest range's
    /// end, the chunks' memory; note = the log line.
    RtPositionsLimit = 156, "rt_positions_limit", ["limit", "used", "top", "held"];
    /// Memory lane (plan Phase G item 5, the GPU crate's `rt::work`,
    /// `MUD_RT_WORK_CAP_MB`), at the builds' recorder line when any: work
    /// buffers made outside the pool over its cap since the last (`aux` the
    /// larger idle buffers taken instead): the pool's bytes, buffers made,
    /// their bytes, the cap.
    RtWorkOverCap = 157, "rt_work_over_cap", ["pooled", "made", "bytes", "cap"];
    /// RT accuracy lane (5a, the GPU crate's `rt::bind`,
    /// `MUD_RT_DISTANT_PROBE`): the distant shadow's probe, each host traced
    /// line with counts: `hits` P hits, `front` of them on front faces,
    /// `margins` `40-60 m hits at 0.5-4 margin units << 32 | at 8+`,
    /// `near_cb13` `40-60 m hits << 32 | cb[13].x bits`; note = the line.
    RtaccDistantProbe = 160, "rtacc_distant_probe", ["hits", "front", "margins", "near_cb13"];
    /// RT accuracy lane (`MUD_RT_FACING_COUNT`): the GI programs' candidate
    /// hits on front / back faces; `b58e` and `p3592` `front << 32 | back`
    /// of those two programs; note = the line.
    RtaccGiFacing = 161, "rtacc_gi_facing", ["front", "back", "b58e", "p3592"];
    /// RT accuracy lane (5c, the GPU crate's `rt::bind`,
    /// `MUD_RT_SELFHIT_PROBE`): the GI programs' self-hit probe, each host
    /// traced line with counts: `rays` traced, `hits`, `near` hits within 16
    /// float steps of the origin, `bad_origin` `bad rays << 32 | the origin's
    /// largest coordinate's bits`; note = the line (the 9×8 buckets).
    RtaccGiSelfhit = 162, "rtacc_gi_selfhit", ["rays", "hits", "near", "bad_origin"];
    /// Lane rt-d5 (the GPU crate's `blackbox::image`, `detect::rt_shade`):
    /// once a second, the presented pictures' share of near-black pixels in
    /// their lower three quarters, per mille: the mean, the most, the
    /// pictures, the frame of the most.
    RtShadeDark = 163, "rt_shade_dark", ["mean_permille", "most_permille", "pictures", "most_frame"];
    /// Lane rt-distant (to-do item 4, the GPU crate's `amd_speed::rt_drop_reads`,
    /// `CMAC_AMD_RT_DROP_READS`, AMD only): each 5 s window, one per program
    /// dropped at a top level not built (`aux` its rank, text its hash):
    /// `drops`; `armed_none` textures it would have written armed << 32 |
    /// drops with none seen; `fresh_after` reads before another write << 32 |
    /// reads after one; `dropped_over` uses by dropped programs << 32 |
    /// overwrites by others.
    RtaccUnbuiltReads = 164, "rtacc_unbuilt_reads", ["drops", "armed_none", "fresh_after", "dropped_over"];
    /// RT drop bug (2026-12-29, the GPU crate's `amd_speed::rt_unbuilt_view`,
    /// `CMAC_AMD_RT_UNBUILT_VIEW_EMPTY`, AMD only, an AMD default since 2026-12-29): once per leak-plug
    /// distant-shadow program, the first time its never-built structure view
    /// is bound to the empty top level instead of its dispatch being dropped
    /// (text its hash): `program` its hash; `title` the view's title address;
    /// `frame` the frame; `view` the view's slot.
    RtaccUnbuiltViewEmpty = 165, "rtacc_unbuilt_view_empty", ["program", "title", "frame", "view"];
    /// RT drop bug measure (2026-12-29, `amd_speed::rt_unbuilt_view`,
    /// `CMAC_AMD_RT_UNBUILT_WHERE`, AMD only, log only): once per program
    /// whose structure view names a top level not built, where the title
    /// address lies (text the hash; `aux` bits: 1 in a structure block of the
    /// title's, 2 in a block the title made itself, 4 in a shadowed title
    /// buffer, 8 its first 64 bytes read, 16 all of them zero): `program`;
    /// `title` the address; `first` its first 8 bytes; `views` the first 8
    /// bytes of the console view at table +0xA0.
    RtaccUnbuiltWhere = 166, "rtacc_unbuilt_where", ["program", "title", "first", "views"];
    /// CPU lane (7a, the GPU crate's `host::present_wait`,
    /// `MUD_PRESENT_NO_WAIT`): the first present whose list on the queue of
    /// ours was not waited for on the CPU, at `frame`.
    PresentWaitLeftOut = 180, "present_wait_left_out", ["frame", "", "", ""];
    /// CPU lane (7a, the GPU crate's `queue::behind`): a title present that
    /// stood 50 ms or more in our line (at most one a second): `age_us`,
    /// presents still behind it, the title's presents so far, entries queued.
    PresentLongAge = 181, "present_long_age", ["age_us", "left", "title_presents", "queued"];
    /// CPU lane (7b, the GPU crate's `draw::prepare::slim`,
    /// `MUD_PREPARE_SLIM=2`): the first draw whose kept table entries went
    /// otherwise through the full way (the slim way would have been wrong).
    PrepareSlimStale = 182, "prepare_slim_stale", ["", "", "", ""];
    /// CPU lane (7c, the GPU crate's `blackbox::cpu_7c`): on a frame of
    /// 50 ms or more, or whose line stood 8 ms or more at lists not
    /// translated, the line's wait for the title split: at lists the title
    /// submitted that our translators had not finished, with nothing
    /// submitted; the frame; split points by the draws (`MUD_THIN_SPLIT_DRAWS`).
    LineWaitSplit = 183, "line_wait_split", ["untranslated_us", "nothing_us", "frame_us", "split_by_draws"];
    /// CPU lane (7c, the GPU crate's `blackbox::cpu_7c`): a frame whose
    /// longest job on our line took 8 ms or more: its time, its kind (0 a
    /// submission, 1 submissions joined, 2 a present, 3 another), the jobs of
    /// 8 ms or more in the frame and their sum.
    LineLongJob = 184, "line_long_job", ["longest_us", "kind", "jobs_over", "over_us"];
    /// CPU lane (7d, the GPU crate's `blackbox::cpu_7d`,
    /// `MUD_THIN_HEAVY_FAST`): on a frame where translators took lists as
    /// submitted before the title submitted them: lists so taken by their
    /// draws, by their title list (foreseen), the stretches' microseconds,
    /// and of those begun or ended on a slow core.
    HeavyFast = 185, "heavy_fast", ["by_draws", "by_title_list", "stretch_us", "slow_us"];
    /// Black box (lane bb-ab, the GPU crate's `ab::presented`, `MUD_AB`): a
    /// phase of `MUD_AB` began at a present (phase 0 at the first present):
    /// `phase` its number (time since the first present / `period_ms`),
    /// `was_bits` / `bits` the switches before and now (bit n: switch n of
    /// `MUD_AB`), `period_ms` the phase length; note = the switches now
    /// (`MUD_X 1 MUD_Y 0`).
    AbPhase = 200, "ab_phase", ["phase", "was_bits", "bits", "period_ms"];
    /// Black box (the GPU crate's `ab::phase_ended`, `MUD_AB`, 2026-12-19): a
    /// phase ended, over its frames of the world with its first second left
    /// out: `phase` its number, `bits` its switches (a group token is one
    /// bit), `frames` those counted, `mean_us` their mean; note =
    /// `median_ms <ms> p99_ms <ms> low1_fps <fps> left_out <frames>`.
    AbPhaseEnd = 201, "ab_phase_end", ["phase", "bits", "frames", "mean_us"];
    /// Lane speed-8f (the GPU crate's `host::tailbars`, `MUD_TAIL_BARRIERS`),
    /// about once a second while the game's lists of barriers alone are
    /// folded, counts since the last: `tailed` their barriers went at the
    /// end of the list before (no list sent), `joined` a state list made
    /// anyway took them, `no_place` a state list was made for them at their
    /// place (fallback), `resent` `pack_u32x2(lists submitted again without a
    /// reset, their barriers recorded again (fallback); lists holding others'
    /// barriers submitted again (hazards, 0 expected))`. `aux`: frames since the last.
    TailBarriers = 220, "tail_barriers", ["tailed", "joined", "no_place", "resent"];
    /// Lane speed-8f (`host::tailpre`, `MUD_TAIL_PRELUDES`), about once a
    /// second while state lists of ours are recorded whole at the end of the
    /// game's list before, counts since the last: `lists` so recorded, of
    /// them with `uploads`, with depth twins' `copies`, with `moves`. `aux`:
    /// frames since the last.
    TailPreludes = 221, "tail_preludes", ["lists", "uploads", "copies", "moves"];
    /// Lane idle-gaps (the GPU crate's `host::upload_pool`,
    /// `MUD_UPLOAD_POOL`), about once a second while the lists' upload
    /// buffers come from the pool, counts since the last: `reused` uploads
    /// given a kept buffer, `made` given a new one (each new allocation a
    /// wait of every queue for the system's paging), `let_go` buffers freed
    /// with the pool full; `kept_kb` the pool's bytes now. `aux`: frames
    /// since the last.
    UploadPool = 230, "upload_pool", ["reused", "made", "let_go", "kept_kb"];
    /// Lane idle-gaps (the GPU crate's `ledger::bb_tally`), about once a
    /// second when anything was made: the buffers, blocks and committed
    /// textures the ledger saw made since the last (`made`), the maker of
    /// the most of them (`text`: its name and memory) with `top_made` and its
    /// `slot`. Each new allocation is mapped by the system's paging queue and
    /// every queue's next submission waits for it (the Radeon GPU Profiler,
    /// 2026-12-19: 1.5-35 ms of the card standing each). `second` (since
    /// 2026-12-20, rewrite Phase E S1; 0 before) the maker of the next most:
    /// `pack_u32x2(slot + 1, made)` (0: no other maker). `aux`: frames since
    /// the last.
    NewMemory = 231, "new_memory", ["made", "top_made", "slot", "second"];
    /// Rewrite Phase E step S1 (the GPU crate's `host::small_pool`,
    /// `MUD_SMALL_POOL`; the timestamps whatever the switch), about once a
    /// second while anything went through it, counts since the last, each
    /// `pack_u32x2(taken again, made)` by maker: `budgets` the lists'
    /// indirect-work budget words, `indirect` their clamped indirect
    /// argument buffers, `stamps` their timestamps (timed runs); `let_go` =
    /// `pack_u32x2(those freed with the pool full, indirect argument buffers
    /// a bigger one replaced mid-list, given back at the reset; the high half
    /// since rewrite small gains 3, 0 before)`. Each made is a wait of every
    /// queue for the system's paging. `aux`: frames since the last.
    SmallPool = 236, "small_pool", ["budgets", "indirect", "stamps", "let_go"];
    /// Rewrite Phase E step S2 (the GPU crate's `host::upwait`,
    /// `MUD_WAIT_IF_NEEDED`), about once a second while the drawing queue's
    /// waits for our copy queues were held for its next call of our lists,
    /// counts since the last: `held` waits held at the copy's send,
    /// `skipped` held waits found done at the call (no `Wait` on the queue),
    /// `issued` waited for on the queue there, `upq` of the held those of
    /// `MUD_UP_QUEUE` (the rest the texture uploads', `MUD_UP_COPY_QUEUE`).
    /// `aux`: frames since the last.
    WaitIfNeeded = 237, "wait_if_needed", ["held", "skipped", "issued", "upq"];
    /// Rewrite small gains 3 (the GPU crate's `shadow::side_blocks`,
    /// `MUD_CPU_SIDE_BLOCKS`), about once a second while copies' CPU sides
    /// were made with the switch on, counts since the last: `placed` =
    /// `pack_u32x2(placed in a block of the PC's memory, of them zeroed)`,
    /// `made` = `pack_u16x4(made on their own, of those placed: CPU sides
    /// made later, ready windows, ray tracing pages)` (small gains 4; the
    /// made alone before; each made one a wait of every queue for the
    /// system's paging), and the µs each kind took its asking threads.
    /// `aux`: frames since the last.
    CpuSideBlocks = 238, "cpu_side_blocks", ["placed", "made", "placed_us", "made_us"];
    /// Rewrite small gains 3 (the GPU crate's `resource::unpin`,
    /// `MUD_UNPIN_QUICK`), about once a second while the old copies' pass
    /// ran on its own cadence, since the last: `passes`, `us` they took in
    /// all, `most_us` the longest, `slots` = `pack_u32x2(slots made to show
    /// the current copy or null, slots made due)`. `aux`: frames since the
    /// last.
    UnpinCadence = 239, "unpin_cadence", ["passes", "us", "most_us", "slots"];
    /// Lane idle-gaps (the GPU crate's `host::costs`, with `MUD_SHADER_COSTS`),
    /// each costs window, a frame: `held_us` the card held sent lists at queue
    /// waits (gaps of 200 µs or more whose list was called before the list
    /// ahead ended: the system's paging fence, another queue), `held_x100`
    /// such gaps ×100, `between_us` the time between lists, `in_hand_us` of it
    /// with the list in hand. `aux`: the window's frames.
    CardHeld = 232, "card_held", ["held_us", "held_x100", "between_us", "in_hand_us"];
    /// Lane submit-gaps (the GPU crate's `host::compare_tail`, with
    /// `MUD_SHADER_COSTS`), each costs window, ×10 a frame: `calls_x10` the
    /// `ExecuteCommandLists` calls of submissions on the drawing queue,
    /// `lists_x10` the lists in them, `tailed_x10` compares after the lists
    /// recorded at the end of the game's last list (`MUD_COMPARE_TAIL`),
    /// `own_x10` compares in a list of their own while it was on (the
    /// fallback). `aux`: the window's frames.
    SubmitMap = 233, "submit_map", ["calls_x10", "lists_x10", "tailed_x10", "own_x10"];
    /// Rewrite step A7 (the GPU crate's `host::costs`, `MUD_CARD_TIMING` /
    /// `MUD_SHADER_COSTS`), each costs window: `level` the card timing
    /// level (1 per pass, 2 per draw and program), `stamps_x10` timestamps
    /// written ×10 a frame, `resolves_x10` copies out ×10 a frame,
    /// `overhead_us` the measuring's own card µs a frame (timestamps
    /// estimated at ~20 ns each, plus the list-end copies measured at level
    /// 2). `aux`: the window's frames.
    CardTiming = 234, "card_timing", ["level", "stamps_x10", "resolves_x10", "overhead_us"];
    /// Lane cpu-line (the GPU crate's `host::lineparts`), with each
    /// frame-rate line: the submitting thread's preparing by part over the
    /// stretch, microseconds as pairs (`pack_u32x2`): `before_asking`
    /// (before the preparing's clock: steps on the card planned, flights
    /// waited for, the heaps' records begun; the write watch's asking),
    /// `steps_after` (the lists' steps; snapshots, copies in the card's
    /// memory, the heaps' records waited for, sending), `flush` (refresh
    /// flushes' wall time; the refreshes' own time on all threads), `pool`
    /// (others' jobs the line ran while waiting for its helpers; its wait for
    /// them, `MUD_LINE_POOL`). `aux`: frames.
    LineParts = 240, "line_parts", ["before_asking", "steps_after", "flush", "pool"];
    /// Lane drains (the GPU crate's `queue::behind::hold`, `MUD_JOIN_HOLD`),
    /// with each frame-rate line while the switch is set or named in
    /// `MUD_AB`, a frame: `holds_x10` the line's holds of a submission for
    /// more parts ×10, `held_us` µs held, `gained_x10` parts taken along
    /// after a hold ×10 (each one submission end fewer on the card),
    /// `timeouts_x10` holds that ran to the budget ×10. `aux`: frames.
    JoinHold = 245, "join_hold", ["holds_x10", "held_us", "gained_x10", "timeouts_x10"];
    /// Rewrite step A8, plan item W1 (the GPU crate's `watchranges`,
    /// `MUD_WATCH_RANGES=1`), with each frame-rate line, one for each of the
    /// 8 costliest ranges over the stretch: `base` and `len` the title's
    /// reservation (0 and 0: outside them; the private graphics heap as
    /// itself), `ask` `pack_u32x2(µs the kernel's write watch was asked
    /// there, 4 KiB pages found written)`, `refresh` `pack_u32x2(µs of
    /// refreshes of copies there on any thread, KiB they read)`; `text`
    /// what the range is. `aux`: frames.
    WatchRange = 246, "watch_range", ["base", "len", "ask", "refresh"];
    /// Rewrite plan W2, lane rw-writewatch (the GPU crate's `watch::round`,
    /// 2026-12-20), with each frame-rate line, a frame over the stretch:
    /// `kernel` `pack_u32x2(the submissions' kernel askings ×10, MB they
    /// walked)`, `found` `pack_u32x2(4 KiB pages found written, µs of those
    /// askings on all threads)`, `parts` `pack_u32x2(µs of the line before its
    /// asking (the folds, the holds on the copies), the asking's wall µs)`;
    /// `check` `pack_u32x2(rounds checked against the old way, mismatches)`
    /// over the stretch. `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with
    /// `MUD_ASK_ROUND` on.
    AskRound = 266, "ask_round", ["kernel", "found", "parts", "check"];
    /// Rewrite plan W2 follow-up, lane rw-preask (the GPU crate's
    /// `host::closefold`, 2026-12-20), with each frame-rate line, a frame
    /// over the stretch: the line's part before its write-watch asking by
    /// piece. `folds` `pack_u32x2(µs waiting for the folds made beside, µs
    /// folding on the line)`, `rest` `pack_u32x2(µs joining the folds and
    /// picking the ranges, µs of the rest: holds on the copies, the planning
    /// beside)`, `closed` `pack_u32x2(folds taken from the lists' close ×10
    /// in the low 16 bits | stale ones ×10 in the high 16, µs of the folds at
    /// close on the recording threads)`; `check` `pack_u32x2(folds from the
    /// close checked, mismatches)` over the stretch. `aux`: frames, 0x4000
    /// with `MUD_FOLD_AT_CLOSE` on.
    PreAsk = 267, "pre_ask", ["folds", "rest", "closed", "check"];
    /// Lane rw-devlost (the GPU crate's `host::loss`, 2026-12-20), once when
    /// the host device is lost, beside `device_lost_context`: what the
    /// submission calls not seen finished carried. `in_air` those calls,
    /// `recorded` `pack_u32x2(structures recorded, top levels left out by
    /// MUD_RT_SKIP_DEAD_TOPS)`, `maps` `pack_u32x2(structure chunks mapped,
    /// chunks mapped to NULL)`, `narrowed` `pack_u32x2(barriers narrowed by
    /// MUD_BARRIER_COMPUTE_SCOPE, ms from host ray tracing's first structure
    /// memory mapping to the loss, u32::MAX for none)`. `aux`: 0.
    DeviceLostFlights = 275, "device_lost_flights", ["in_air", "recorded", "maps", "narrowed"];
    /// Lane rw-coldon (the GPU crate's `watch::cold`, `MUD_ASK_COLD`,
    /// 2026-12-20): a run of 64 KiB blocks of title memory made read-only
    /// for being quiet (cold) or opened again, sent by the next submission's
    /// asking. `address` the first block's, `blocks` how many (0 with `aux`
    /// 5: all), `frame` the black box frame of the change, `dropped` crumbs
    /// dropped so far this run (at most 128 wait between askings). `aux`:
    /// 0 made cold, 1 opened by a write fault, 2 opened for the kernel's or
    /// our write, 3 opened as title memory changed (freed, mapped,
    /// committed), 4 opened after a failed asking, 5 every block opened (the
    /// switch went off).
    ColdBlocks = 280, "cold_blocks", ["address", "blocks", "frame", "dropped"];
    /// Lane rw-stuckslot (the GPU crate's `draw::found_fate`, 2026-12-20): a
    /// texture picked by index found changed since its whole upload `finds`
    /// times in a row with no re-upload, at the 1st, 2nd, 4th, 8th, ... such
    /// find. `fate` (also `aux`): what the last look did instead
    /// (`found_fate::Fate`: 3 memory away, 4 levels not all there, 5 partly
    /// uploaded and no more there, 6 no room, 7 pass ended first, 8 held,
    /// 9 other; lane rw-stuck2: 10 no texture view there any more, 11 the
    /// host's own texture (or no host copy), 12 host slot not made).
    FoundDropped = 285, "found_dropped", ["slot", "address", "finds", "fate"];
    /// Lane rw-stuckslot, once a second when any changed: looks that found a
    /// texture changed since its whole upload, since the last: `acted`
    /// (uploaded, same bytes, handed to the lists), `dropped` (left as they
    /// showed), `asks` `pack_u32x2(kernel asks that found the memory all
    /// there, asks that did not)` (`MUD_FOUND_MAPPED_ASK`), `top` the finds
    /// since the start of the fate not acted on with the most (`aux`).
    FoundFateTally = 286, "found_fate_tally", ["acted", "dropped", "asks", "top"];
    /// Lane rw-stalegpu (the GPU crate's `host::early`, 2026-12-20): with a
    /// [`EventKind::ReadTooEarly`] event (`event` its id; none where those
    /// were capped), the resources: `read_copy` / `written_copy` the start
    /// of the host copy read and written through (a buffer, a view's bytes,
    /// a loose window), `sizes` `pack_u32x2(read copy's bytes, written
    /// copy's bytes)`. `aux` as the read's (low byte the kind, bit 8
    /// handled, bit 9 a loose window read) and bit 10
    /// (`detect::early::PLACED`): the writer was a copy at its place (the
    /// title's copy command). Text = the reading program's name (empty: not
    /// named; `MUD_EARLY_NAMES` names the next ones). Bit 11
    /// (`detect::early::NAMED_EARLIER`, lane rw-moves2): the read had no
    /// name; the text is the one learned for the same pair of host copies
    /// while programs were noted.
    ReadTooEarlyOf = 290, "read_too_early_of", ["read_copy", "written_copy", "sizes", "event"];
    /// Lane rw-stalegpu, with the frame-rate line when any, since the last:
    /// reads elsewhere of what a copy at its place in a flight put, moved on
    /// the card with nothing waiting (`MUD_PLACED_MOVES`), their bytes,
    /// those the card could not take (left as before: read stale), and the
    /// stretches of naming programs on demand (`MUD_EARLY_NAMES`). `aux`
    /// bit 0: `MUD_PLACED_MOVES` on. Lane rw-moves2: `aux` bits 1-14 the
    /// frames since the last; `named_stretches` `pack_u32x2(stretches,
    /// microseconds of the line spent on the moves)`; the note "reason: n;
    /// ..." why moves were left. Lane rw-moves3: `bytes` = `pack_u32x2(bytes,
    /// moves held on their window instead of declared written)`.
    StaleMoveTally = 291, "stale_move_tally", ["moved", "bytes", "left", "named_stretches"];
    /// Rewrite small gains 5 (the GPU crate's `host::end_merge`,
    /// `MUD_READBACKS_IN_COMPARE`), about once a second while readback
    /// objects' copies went behind submissions, since the last: `merged` =
    /// `pack_u32x2(copies recorded at the end of the compare's list, at the
    /// end of the game's last list (`MUD_COMPARE_TAIL`))` (each a list of
    /// ours fewer at a submission's end), `own` lists of their own still
    /// made, `saved_milli` the lists saved a frame ×1000, `on` 1 with the
    /// switch on. `aux`: frames since the last.
    ReadbacksMerged = 295, "readbacks_merged", ["merged", "own", "saved_milli", "on"];
    /// Rewrite small gains 5 (the GPU crate's `host::costs`, slabs of the
    /// timed lists' timestamps), about once a second while timed lists were
    /// given places, since the last: `placed` lists given a place in a slab,
    /// `slabs` slabs made (each one allocation of a query heap and a
    /// read-back buffer for 32 lists, a wait of every queue for the system's
    /// paging), `bytes` their read-back bytes, `saved` allocations not made
    /// (`placed - slabs`; each list made its own before). `aux`: frames.
    StampSlabs = 296, "stamp_slabs", ["placed", "slabs", "bytes", "saved"];
    /// Rewrite small gains 5 (the GPU crate's `host::closefold`,
    /// `MUD_FOLD_AT_CLOSE`), with each frame-rate line while folds from the
    /// lists' close were cloned or missed: ×10 a frame, `cloned` folds cloned
    /// and left for a list's next submission (named again later in the
    /// submission, or marked as submitted again), `again` folds served to a
    /// submission after one before (from a kept clone: not folded on the line),
    /// `missed` submissions that found their list's fold taken (folded on the
    /// line); `marked` lists marked as submitted again since the last.
    /// `aux`: frames.
    FoldClone = 297, "fold_clone", ["cloned", "again", "missed", "marked"];
    /// Rewrite small gains 5 (the GPU crate's `host::joinahead`,
    /// `MUD_JOIN_AHEAD`), with each frame-rate line while plans joined their
    /// folds beside or fell back: `used` plans whose join beside the line
    /// took ×10 a frame, `fell_back` plans the line joined as before ×10 a
    /// frame, `check` `pack_u32x2(checks against the line's join, mismatches)`,
    /// `beside_us` µs of joining beside a frame. `aux`: frames, 0x4000 with
    /// the switch on.
    JoinAhead = 298, "join_ahead", ["used", "fell_back", "check", "beside_us"];
    /// Rewrite small gains 5 (the GPU crate's `ab`), about once a second in
    /// A/B runs (`MUD_AB`) while switches were searched by name: `searches`
    /// calls of `ab::pick` since the last (each a search of `MUD_AB`'s
    /// switches by name), `sites` sites of `ab_pick!` that looked their bit
    /// up once, `per_frame_milli` searches a frame ×1000, `switches` the
    /// switches `MUD_AB` names. `aux`: frames since the last.
    AbPicks = 299, "ab_picks", ["searches", "sites", "per_frame_milli", "switches"];
    /// Lane rw-stuck2 (the GPU crate's `draw::found_fate`, 2026-12-20), once
    /// a second when any changed, since the last: `forgot_whole` whole-upload
    /// records dropped at a part upload (`MUD_PARTLY_FORGETS_WHOLE`),
    /// `forgot_gone` slots holding no texture view the texture cleaner
    /// forgot (`MUD_FOUND_GONE_FORGETS`), `stale` looks that found a change
    /// against a whole record a part upload outlived (none with the first
    /// switch on); `no_view` the finds since the start whose slot held no
    /// texture view. `aux`: bit 0 `MUD_PARTLY_FORGETS_WHOLE`, bit 1
    /// `MUD_FOUND_GONE_FORGETS`.
    FoundFixTally = 300, "found_fix_tally", ["forgot_whole", "forgot_gone", "stale", "no_view"];
    /// Rewrite step A9, plan item D6 (the GPU crate's
    /// `descriptor::host::high_water`), with a frame-rate line when a mark
    /// rose (at most every 10 s): our shader-visible heap's high-water marks,
    /// each `pack_u32x2(mark, room)`: `title` the title's slots (the highest
    /// written + 1), `twins` the raw twins, `dynamic` the most dynamic slots
    /// in use at once; `step` the descriptor size in bytes. `aux`: 0 the view
    /// heap, 1 the sampler heap.
    HeapHighWater = 247, "heap_high_water", ["title", "twins", "dynamic", "step"];
    /// Rewrite step A9, plan item F6 (the GPU crate's `host::fencelate`),
    /// with each frame-rate line, over the stretch: `signals` the game's
    /// fences set by our landings (the thread that lands flights, or a
    /// settle), `told_us` their µs from the landing's start (the host fence
    /// seen passed) summed, `most_us` the longest, `found_done` landings
    /// that found the card already done (the real lag longer there). `aux`:
    /// frames. (The frame record has no room left for columns.)
    FenceTold = 248, "fence_told", ["signals", "told_us", "most_us", "found_done"];
    /// The fast set (the GPU crate's `rt::bind`, `MUD_REPLACE_FAST`,
    /// 2026-12-19): a fast program's first bind, `hash` its hash's first 16
    /// hex digits as a number, `lists` 1 it reads its views through the table
    /// lists (`t252`, CPU-written: a slot there may name a raw twin or lag the
    /// heap; the material masks' black tiles came from that), `shifts` 1 it
    /// reads the shifts (`t253`); note = the hash. The fast set no longer
    /// reads them (2026-12-19): `lists` 1 says a program does again.
    FastBound = 241, "fast_bound", ["hash", "lists", "shifts", ""];
    /// Plan G1, the `off` reading (2026-12-19): an on/off switch set at the
    /// run's start to a value read differently since the fix (`off`,
    /// `false`, `no`, an empty value and the like now off, where its reader
    /// took them as on before). Its name in `text`, its value in the note;
    /// `was` how it was read before (the GPU crate's `switch::Was` code:
    /// 1 any value on, 2 any value but empty on, 3 any value but `0` on,
    /// 4 the same with spaces trimmed, 5 any value but `0` or `off` on,
    /// 6 the same untrimmed).
    SwitchMeaning = 250, "switch_meaning", ["was", "", "", ""];
    /// Rewrite plan item Q6 (the GPU crate's `list::groups::widened`,
    /// `MUD_BARRIER_WIDENED=1`), with each frame-rate line, over the stretch:
    /// `calls_narrowed` = `pack_u32x2(the game's barrier calls made global
    /// barriers, of them narrowed to compute by MUD_BARRIER_COMPUTE_SCOPE)`,
    /// `stages` those with drawing stages on a side where the game asked
    /// only compute, copy or indirect stages (our widening; high half: calls
    /// asking copy or resolve stages kept to them, MUD_BARRIER_COPY_OWN), `context`
    /// those waiting for drawing stages before where the list did only
    /// compute since a barrier that waited for them (compute-only would do;
    /// high half: copies and compute-only uses of a list that kept its covers,
    /// MUD_BARRIER_COVERS_KEPT),
    /// `drains` = `pack_u32x2(calls of buffer barriers alone drained, calls
    /// drained with a texture barrier that changes no layout)`. `aux`: frames.
    BarrierWidened = 252, "barrier_widened", ["calls_narrowed", "stages", "context", "drains"];
    /// Rewrite plan item Q3 (the GPU crate's `host::rec::buffers`,
    /// `MUD_BUFFER_ENHANCED=1`), with each frame-rate line while any
    /// recording moved our own buffers (indirect scratch, clamp batches,
    /// the card's budget) with enhanced barriers, over the stretch:
    /// `barriers` enhanced buffer barriers made, `common_left_out` moves
    /// back to the common state left out (each a legacy barrier before,
    /// most at a list's close), `recordings` recordings that did, `legacy`
    /// legacy moves kept for a state not mapped (expected 0). `aux`: frames.
    BufferBarriers = 253, "buffer_barriers", ["barriers", "common_left_out", "recordings", "legacy"];
    /// The GPU crate's `host::place::barriers` (`MUD_PLACED_BARRIERS=1`),
    /// with each frame-rate line while anything was counted, over the
    /// stretch: `copies` title buffer copies at their place recorded
    /// between enhanced buffer barriers instead of two full waits, `sources`
    /// texture sources copied out of what shaders wrote the same way,
    /// `barriers` buffer barriers recorded, `kept` copies that kept their
    /// full waits while asked (one buffer, memory in place, or no enhanced
    /// barriers). `aux`: frames.
    PlacedBarriers = 254, "placed_barriers", ["copies", "sources", "barriers", "kept"];
    /// Rewrite step S3 (the GPU crate's `host::onebatch`, `MUD_ONE_BATCH=1`),
    /// with each frame-rate line while the switch is on or named in
    /// `MUD_AB`, a frame ×10: `saved_x10` = `pack_u32x2(barrier calls saved by merging
    /// the batches at a boundary (moves, folded barriers, the next list's
    /// leading barriers), lists' leading barriers given to a submission again
    /// without a copy)` (small gains 4; the high half 0 before), `chained_x10` = `pack_u32x2(changes of one resource chained into
    /// one ×10, global barriers folded into the one right before them ×10)`
    /// (small gains 4; the high half 0 before), `tailed` = `pack_u32x2(lists' leading barriers placed at the end
    /// of the list before ×10, placed in the joint before their part ×10)`
    /// (`MUD_JOIN_SEND`; no change of list more; the high half 0 in
    /// recordings before it), `placed` = `pack_u32x2(in a state list made
    /// anyway ×10, in a state list made for them ×10)` (each of those one
    /// change of list more on the card). `aux`: frames.
    OneBatch = 258, "one_batch", ["saved_x10", "chained_x10", "tailed", "placed"];
    /// Rewrite step S5 (the GPU crate's `queue::behind::hold`,
    /// `MUD_JOIN_HOLD_FED=1`), with each frame-rate line while the switch is
    /// on or named in `MUD_AB`, a frame: `calls_x10` our calls to the
    /// drawing queue ×10 (`ExecuteCommandLists`, each followed by the
    /// clock's signal), `dry_x10` holds ended because the card had nothing
    /// of ours queued ×10 (the guard: sent at once), `dry_us` µs the card
    /// had nothing of ours queued (the card clock; starvation), `holds_x10`
    /// holds ×10. `aux`: frames.
    HoldFed = 259, "hold_fed", ["calls_x10", "dry_x10", "dry_us", "holds_x10"];
    /// Rewrite step S4's counter (the GPU crate's `host::compare_tail`,
    /// `MUD_SHADER_COSTS`), each costs window, ×10 a frame, of the compares
    /// after a submission's lists (classed at the next compare):
    /// `compares_x10` classed, `landed_x10` whose twins' results a landing
    /// of the relay's read before the next compare, `waited_x10` a copy-back
    /// the submitting thread waited for did (the title's CPU reads behind
    /// it), `next_first_x10` nothing did (the next compare came first: the
    /// room for one compare and its barrier fewer, had its landing waited
    /// for the next one). `aux`: the window's frames.
    CompareNeed = 262, "compare_need", ["compares_x10", "landed_x10", "waited_x10", "next_first_x10"];
    /// Lane rw-gaps (the GPU crate's `host::costs`, `MUD_SHADER_COSTS`),
    /// each costs window, a frame, each field `pack_u32x2(gaps ×10, µs)`:
    /// `game_short` the gaps before the game's lists under 50 µs (a change
    /// of list and its barriers), `game_long` those of 50 µs or more (a
    /// call's start, a hold at a queue wait), `ends` the gaps before our
    /// compare after the lists (a submission's end), `ends_long` of those
    /// the ones of 200 µs or more. `aux`: the window's frames.
    ListBoundaries = 270, "list_boundaries", ["game_short", "game_long", "ends", "ends_long"];
    /// Lane rw-gaps (the GPU crate's `rt::sparse`), with the builds' line:
    /// host ray tracing's whole buffers made since the last (each a new
    /// allocation: every queue's next submission waits for the system's
    /// paging), ×10 a frame, by class: `made_a` `pack_u32x2(positions,
    /// structures)`, `made_b` `pack_u32x2(prebuilt, work)`; `reused`
    /// `pack_u32x2(taken from the recycle bin ×10, put in it ×10)`
    /// (`MUD_RT_RECYCLE`); `bin` `pack_u32x2(KB in the bin now, let go from
    /// it past its cap or age ×10)`. `aux`: frames, 0x4000 with the switch
    /// on.
    RtRecycle = 271, "rt_recycle", ["made_a", "made_b", "reused", "bin"];
    /// Lane rw-cardrest (the GPU crate's `host::costs`, 2026-12-20), every
    /// costs window (about 2 s) while `MUD_SHADER_COSTS` measures, one per
    /// part with any time: `aux` the part's place in [`card_parts::NAMES`]
    /// (the title's rest by what its programs are, ours by what it is),
    /// `us` µs a frame, `commands_x10` its commands (or our timed pairs) ×10
    /// a frame, `programs` the programs (or kinds of our work) in it,
    /// `frames` the window's frames.
    CardPart = 305, "card_part", ["us", "commands_x10", "programs", "frames"];
    /// Lane rw-cardrest, every costs window at timing level 2: the costliest
    /// programs of the title's rest (16 at most), `text` the program's name,
    /// `aux` its rank (0 the costliest), `us` µs a frame, `commands_x10` its
    /// commands ×10 a frame, `part` its place in [`card_parts::NAMES`],
    /// `frames` the window's frames.
    CardRestProgram = 306, "card_rest_program", ["us", "commands_x10", "part", "frames"];
    /// Lane rw-paging (the GPU crate's `host::paging_kept`, 2026-12-20),
    /// about once a second while the lists' read-back buffers or the
    /// overlay's uploads went through their pools, counts since the last:
    /// `read_backs` = `pack_u32x2(taken again, made)`, `turnover` =
    /// `pack_u32x2(let go to make room, MUD_READ_BACK_TURNOVER; given back
    /// to a full pool)`, `overlay` = `pack_u32x2(from the upload pool,
    /// made)`, `on` the switches (bit 0 `MUD_READ_BACK_TURNOVER`, bit 1
    /// `MUD_OVERLAY_UPLOAD_POOL`). `aux`: frames since the last.
    PagingKept = 307, "paging_kept", ["read_backs", "turnover", "overlay", "on"];
    /// Lane rw-paging (the GPU crate's `ledger::bb_tally`, with each
    /// `new_memory`): one per maker of the four that made the most since
    /// the last tally, `text` the maker's name, `made` how many it made,
    /// `slot` its ledger slot, `rank` 0 the busiest, `all` the tally's
    /// count of all makers. `aux`: frames since the last.
    NewMemoryOwner = 308, "new_memory_owner", ["made", "slot", "rank", "all"];
    /// Lane rw-resident (the GPU crate's `host::resident_bb`, 2026-12-20),
    /// after each frame record in which new memory was made resident (its
    /// frame is the record's): each field `pack_u32x2(calls, µs)`. `list`
    /// `MakeResident` waited for on threads that record lists (ours that
    /// translate, the title's own), `submit` on the submitting thread and
    /// its helpers, `other` on any other thread (the ripener, the ready
    /// pools, the texture pass), `enqueued` handed to
    /// `EnqueueMakeResident` (`MUD_RESIDENT_ENQUEUE`; the µs of the call,
    /// the wait is the mapping's). `aux`: bit 0 `MUD_RESIDENT_ENQUEUE` on.
    ResidentFrame = 309, "resident_frame", ["list", "submit", "other", "enqueued"];
    /// Lane rw-resident, about once a second while memory went and came
    /// back: what was let go and asked for again soon after (thrash), counts
    /// since the last. `sweep_soon` `pack_u32x2(host copies of textures the
    /// sweep or the residency order's drain let go made again within 5 s,
    /// KB)`, `stale_soon` the same for the stale-copy look
    /// (`MUD_DEDUPE_STALE`), `blocks_soon` `pack_u32x2(blocks of textures,
    /// staging blocks)` made within 5 s of one of their pool let go,
    /// `shelf` `pack_u32x2(blocks of textures taken back from the shelf,
    /// put on it)` (`MUD_POOL_SHELF`). `aux`: bit 0 `MUD_POOL_SHELF` on,
    /// bit 1 `MUD_SWEEP_KEEP_RECENT` on, bit 2 `MUD_STAGE_SHELF` on.
    ResidentThrash = 310, "resident_thrash", ["sweep_soon", "stale_soon", "blocks_soon", "shelf"];
    /// Lane rw-late (the GPU crate's `hitchcause`, 2026-12-20), at each
    /// hitch of the F2 recording (its frame is the hitch's): the cause the
    /// recording's line gives in `aux` (0 the card, 1 our line, 2 the title
    /// held at its present by our line, 3 the title in our calls and the
    /// pager, 4 the title waiting on an object no title thread set, 5 on
    /// GPU fences, 6 the title's own work, 7 other) and its measures, each
    /// `pack_u32x2` of µs: `late_held` (how long after its last present the
    /// title asked, held at its presents), `title_on` (the title's threads
    /// on the processor in all, the busiest), `own_ours` (the busiest's
    /// waits on its own threads' objects, on objects no title thread set),
    /// `fences_calls` (the busiest at GPU fences, the title in our calls
    /// and the pager).
    HitchCause = 313, "hitch_cause", ["late_held", "title_on", "own_ours", "fences_calls"];
    /// Lane rw-late, the hard ceiling (`MUD_VRAM_CEILING_MB`), about once a
    /// second while it is set (`vram::order`): `peak` the second's most of
    /// ours in use (bytes, the system's count), `ceiling` (bytes),
    /// `refused` `pack_u32x2(new textures, windows)` turned away by the
    /// ceiling since the last (where the lines without it would have taken
    /// them: the textures shown from what they had, the windows in the PC's
    /// memory), `drained` bytes the residency order's drain let go since the
    /// last. `aux`: bit 0 the peak over the ceiling, bit 1 the order pressed.
    VramCeiling = 314, "vram_ceiling", ["peak", "ceiling", "refused", "drained"];
    /// Lane rw-gaps2 (the GPU crate's `host::costs`, `MUD_SHADER_COSTS`),
    /// each costs window, a frame, each field `pack_u32x2(gaps ×10, µs)`:
    /// the gaps before the game's lists inside a call by what opens the
    /// list: `barriers` the game's barriers first (their drain in the gap),
    /// `bare` the game's work or ours at once (a bare change of list),
    /// `other` copies, clears, our state changes or nothing timed; and
    /// `call_starts` every gap before a call's first game list. `aux`:
    /// the window's frames.
    ListGapOpens = 311, "list_gap_opens", ["barriers", "bare", "other", "call_starts"];
    /// Lane rw-gaps2 (the GPU crate's `host::costs`, `MUD_SHADER_COSTS`),
    /// each costs window, one per place of the four that first gave work
    /// to the most game lists sent with nothing timed or recorded in them
    /// (`Rec::first_work`): `text` the place (`file:line`), `lists_x10` such
    /// lists a frame ×10, `rank` 0 the most, `frames` the window's frames.
    /// `aux`: the rank.
    SentEmpty = 312, "sent_empty", ["lists_x10", "rank", "frames", "spare"];
    /// Lane rw-lean (the GPU crate's `host::mix`, 2026-12-20): once per stage of each of
    /// the costliest programs when its translation is counted (the recording's DXIL
    /// line), `text` the program's name, `aux` the stage (1 vertex, 2 pixel, 3 compute,
    /// 4 mesh, 5 geometry, 0 other); `tight` the `MUD_SHADER_TIGHT` bits it was
    /// translated with, `untight` its DXIL instructions translated without them (0: no
    /// bits, not counted), `total` with them, `legacy_min` its legacy products whose test
    /// of both factors is one minimum (bit 65536).
    ShaderLean = 315, "shader_lean", ["tight", "untight", "total", "legacy_min"];
    /// Lane rw-pager (the HLE crate's `xmem::pager`, `MUD_PAGER`), once a
    /// second from the pager's thread, each field `pack_u32x2`: `game_us`
    /// (µs of commits with rewarms, µs of decommits with keeps) on the
    /// game's threads; `background_us` (µs of the changes made by our
    /// thread, the longest one change on a game thread in µs); `queue`
    /// (blocks queued now, pages queued now, 64 KiB each); `deferred` (runs
    /// given to our thread, blocks whose changes were made at once for
    /// want of room in its queue or its lock busy). `aux`: bit 0
    /// `MUD_PAGER_DEFER` on now, bit 1 `MUD_PAGER_KEEP_BG` on now, bit 2 the
    /// warm pool (`MUD_PAGER_KEEP_MB`) on.
    PagerThreads = 316, "pager_threads", ["game_us", "background_us", "queue", "deferred"];
    /// Lane rw-cores (the GPU crate's `corecpu`, 2026-12-20), about once a
    /// second: one per kind of thread of ours that ran (`text` the kind's
    /// name, `corecpu::KINDS`). `us` processor µs in the window (all its
    /// threads), `p_us` of it on the fast cores and `e_us` on the slow ones
    /// as far as known (threads held to one class; the translators by their
    /// stretches' class; the rest of `us` ran where the system put it),
    /// `threads` `pack_u32x2(threads, frames in the window)`. `aux`: bit 0
    /// the kind is on the frame's critical path (the submitting line needs
    /// it now), bits 1-2 where its threads are held (0 any, 1 fast cores, 2
    /// slow cores, 3 some of each).
    CpuKind = 318, "cpu_kind", ["us", "p_us", "e_us", "threads"];
    /// Lane rw-cores, with each second's [`EventKind::CpuKind`]s: ours and
    /// the title's. `ours` `pack_u32x2(our threads' µs, of it on the fast
    /// cores as known)`, `workers` `pack_u32x2(the title's job workers' µs,
    /// of it on the fast cores by where they are held)`, `title_other`
    /// `pack_u32x2(the title's other threads' µs, job workers seen)`,
    /// `busy` `pack_u32x2(the fast cores' busy share, the slow cores'; per
    /// mille, the whole system's)`. `aux`: frames in the window.
    CpuCores = 319, "cpu_cores", ["ours", "workers", "title_other", "busy"];
    /// Lane rw-cores, with each second's [`EventKind::CpuCores`]: what the
    /// placement did. `moves` `pack_u32x2(the translators' processor-set
    /// calls, priority calls)`, `urgent` `pack_u32x2(stretches of submitted
    /// lists on the fast cores, kept off them by MUD_THIN_FAST_MAX)`,
    /// `spare` `pack_u32x2(fast processors our helpers keep, fast
    /// processors the title's job workers hold)`, `settles`
    /// `pack_u32x2(our threads placed again, frames)`. `aux`: bit 0
    /// `MUD_CORES_SPARE_WORKERS` on, bit 1 it takes the line too (`2`), bit 2
    /// `MUD_CORES_AHEAD_SLOW` on, bit 3 `MUD_THIN_FAST_MAX` set.
    CoreMoves = 320, "core_moves", ["moves", "urgent", "spare", "settles"];
    /// Lane rw-pack (the GPU crate's `resource::compact`,
    /// `MUD_POOL_COMPACT`, 2026-12-20), every second while the switch is on:
    /// the blocks of textures packed by copies on the card. `blocks`
    /// `pack_u32x2(blocks now, blocks given back to the system in the
    /// second)`, `holes` the holes now (bytes), `moved` bytes the repacking
    /// moved in the second, `moves` `pack_u32x2(moves on the card put in use
    /// in the second, moves dropped as an upload into the old copy was told
    /// meanwhile)`. `aux`: bit 0 running (the holes over its line), bit 1 on.
    PoolCompact = 321, "pool_compact", ["blocks", "holes", "moved", "moves"];
    /// Lane rw-pack (2026-12-20), every second: who holds the bytes that pin
    /// blocks of textures under half full and are neither a current copy nor
    /// of a known owner (old copies slots keep, copies replaced, copies on
    /// their way). `bytes` all such bytes, `retiring` of them let go and
    /// waiting out their submissions (a copy, or what a slot or a list's
    /// slots showed), `card` `pack_u32x2(KiB kept by the card cache, KiB it
    /// dropped that a slot still names)`, `moves_new` new copies of moves not
    /// put in use yet; the rest has no owner named. `aux` the blocks so held
    /// (at most 65,535).
    PoolPinners = 322, "pool_pinners", ["bytes", "retiring", "card", "moves_new"];
    /// Lane rw-spill (the GPU crate's `host::mix`, 2026-12-20): beside `shader_lean`, once
    /// per stage of each of the costliest programs when its translation is counted, `text`
    /// the program's name, `aux` the stage (as `shader_lean`'s); `tight` the
    /// `MUD_SHADER_TIGHT` bits, `guard_select` the selects that keep a VGPR's old value in
    /// the lanes outside a guard (the console's EXEC masking: each keeps both values live,
    /// which bits 32 and 131072 take out where no lane outside reads the new one),
    /// `loop_counter` the iteration counters left (bit 32 takes the waterfall loops'),
    /// `total` the DXIL instructions.
    ShaderGuards = 325, "shader_guards", ["tight", "guard_select", "loop_counter", "total"];
    /// Lane rw-churn (the GPU crate's `resource::churn`, 2026-12-20), every
    /// second: the churn of the blocks of textures. `placed` bytes of texture
    /// pieces placed in the second, `moved_taken` `pack_u32x2(KiB of them placed
    /// by the repacking's moves, KiB the card cache took back for the same
    /// levels at another address: pieces not placed again)`, `cache`
    /// `pack_u32x2(KiB of copies the pager gave the card cache, KiB it dropped)`,
    /// `bounce` `pack_u32x2(KiB of copies filled again with the levels a copy
    /// the card cache dropped held (within 120 s), KiB of other copies made again
    /// soon after their let-go: replaced at their address within 10 s, the
    /// sweep's and the stale-copy look's within 30 s, follow's)`. `aux` blocks of
    /// textures made in the second.
    TextureChurn = 330, "texture_churn", ["placed", "moved_taken", "cache", "bounce"];
    /// Lane rw-churn (2026-12-20), every second while `MUD_DRAIN_YIELD` or
    /// `MUD_CARD_CACHE_UNPIN` is on: `yielded` blocks being emptied that a new
    /// piece was cut from before a block was made (they take new pieces
    /// again), `yield_bytes` the bytes of such pieces, `held_off` blocks the
    /// emptying did not keep from new pieces in a burst, `unpinned`
    /// `pack_u32x2(copies the card cache dropped noted as old copies, their
    /// KiB)`; all in the second. `aux` bit 0 `MUD_DRAIN_YIELD` on, bit 1
    /// `MUD_CARD_CACHE_UNPIN` on.
    ChurnFixes = 331, "churn_fixes", ["yielded", "yield_bytes", "held_off", "unpinned"];
    /// Lane rw-threads (the GPU crate's `shadow::flushwake`), with each
    /// frame-rate line, every build, a frame: `flushes_x10` the line's timed
    /// flushes of refreshes ×10, `start_x10_us` the kept threads' mean start
    /// after a flush began (µs ×10), `latest_x10_us` the latest start per
    /// flush (µs ×10), `prewake` `pack_u32x2(µs the threads stayed awake for
    /// the flush, prewakes whose flush came ×10)` (`MUD_FLUSH_PREWAKE`).
    /// `aux`: frames.
    FlushWake = 360, "flush_wake", ["flushes_x10", "start_x10_us", "latest_x10_us", "prewake"];
    /// Lane rw-threads (the GPU crate's `host::present_off`), every 5 s
    /// while presents go off the line: the line's order marks, `mark_us`
    /// their µs, `lock_us` the submission lock's µs within them, `settle_us`
    /// settles waited within them, `most_us` the longest mark. `aux`: the
    /// presents handed over.
    PresentMark = 361, "present_mark", ["mark_us", "lock_us", "settle_us", "most_us"];
    /// Lane rw-slab (the GPU crate's `rt::builds::press`, 2026-12-20), about
    /// once a second while `MUD_RT_SLAB_PRESS_CEIL` is on and the hard ceiling
    /// set: the RT slabs' moves pressed from the ceiling's drain line. `used`
    /// ours in use (the system's count), `ceiling` the ceiling (bytes),
    /// `slabs` `pack_u32x2(KiB the shared slabs hold free, KiB of all slabs)`,
    /// `rounds` `pack_u32x2(rounds of moves pressed by the ceiling in the
    /// second, KiB of RT structure memory)`. `aux` bit 0 pressed now, bit 1 the
    /// press began in the second.
    RtSlabCeil = 365, "rt_slab_ceil", ["used", "ceiling", "slabs", "rounds"];
    /// Lane rw-slab (the GPU crate's `cardcache`, 2026-12-20), about once a
    /// second while `MUD_CARD_CACHE_CEIL` is on and the hard ceiling set: the
    /// card cache's kept copies dropped from the ceiling's drain line. `used`
    /// ours in use, `ceiling` the ceiling (bytes), `kept` the kept copies'
    /// bytes now, `dropped` bytes dropped for the ceiling alone (past what the
    /// budget asked) in the second. `aux` bit 0 ours over the drain line.
    CardCacheCeil = 366, "card_cache_ceil", ["used", "ceiling", "kept", "dropped"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane rw-slab (the GPU crate's `cardcache`), about once a
    /// second while `MUD_CARD_CACHE_HOT` was on: the card cache's copies whose
    /// levels came back before, kept hot (dropped after every other). `hot`
    /// bytes kept hot now, `cold` the other kept copies' bytes, `taken`
    /// `pack_u32x2(KiB taken back in the second of copies kept hot, KiB of the
    /// others)`, `known` hot digests remembered. `aux` copies kept hot now (at
    /// most 65,535).
    CardCacheHot = 367, "card_cache_hot", ["hot", "cold", "taken", "known"];
    /// Lane rw-big (the GPU crate's `cardcache`, 2026-12-21), about once a
    /// second while `MUD_CARD_CACHE_BIG` is on: the card cache sized from the
    /// big card's budget. `kept` the kept copies' bytes now, `share` the most
    /// it may keep now (from the floor's budget), `headroom` bytes under the
    /// keepers' line (`crate::vram::big`: the policy's line less a point) with
    /// ours now, `moved` `pack_u32x2(KiB taken back in the second, KiB dropped
    /// for the line in the second)`. `aux` bit 0 at or over the line (the store
    /// keeps nothing), bit 1 a big card (budget 16 GiB or more).
    CardCacheBig = 385, "card_cache_big", ["kept", "share", "headroom", "moved"];
    /// Lane rw-big (the GPU crate's `rt::sparse`, 2026-12-21), with the RT
    /// builds' line (about once a second) while `MUD_RT_RECYCLE_BIG` is on:
    /// the big recycle bin of host ray tracing's whole buffers. `held` the
    /// bin's bytes now, `cap` its cap as set, `taken_made` `pack_u32x2(whole
    /// buffers taken from the bin since the last line, made new)`,
    /// `pressed_kib` KiB let go from it for the card's line since the start.
    /// `aux` bit 0 at or over the keepers' line (the bin's cap 0).
    RtRecycleBig = 386, "rt_recycle_big", ["held", "cap", "taken_made", "pressed_kib"];
    /// Lane rw-big (the layer's pager, 2026-12-21), every second while
    /// `MUD_PAGER_KEEP_BIG` is configured: the warm pool sized for a PC with
    /// RAM to spare. `warm` bytes kept warm now, `cap` the pool's cap now (0
    /// off in this phase or with the PC's memory short), `changes`
    /// `pack_u32x2(runs handed out again warm, runs committed cold)` in the
    /// second, `avail_mb` the PC's physical memory available (MB). `aux` bit 0
    /// on now, bit 1 the PC's memory short, bit 2 warm pages given back to the
    /// system in the second for it.
    PagerKeepBig = 387, "pager_keep_big", ["warm", "cap", "changes", "avail_mb"];
    /// Lane rw-big (the GPU crate's `resource::keep_recent`, 2026-12-21),
    /// with the ledger's line while `MUD_KEEP_RECENT_BIG` is on: copies made
    /// again soon after a let-go, kept with the big card's sizes. `marked`
    /// bytes marked now, `most` the most marked now (by the headroom),
    /// `stale` `pack_u32x2(MiB of uploads saved, MiB made again within 5 s
    /// after the stale-copy look's let-go)` since the start, `sweep`
    /// `pack_u32x2(copies used again while kept, MiB made again within 5 s
    /// after the sweep's let-go)` since the start. `aux` bit 0 pressed now
    /// (nothing kept).
    KeepRecentBig = 388, "keep_recent_big", ["marked", "most", "stale", "sweep"];
    /// Lane rw-big (the GPU crate's `pool`, 2026-12-21), once a second while
    /// `MUD_POOL_SHELF_BIG` is on: the textures' shelf of empty blocks sized
    /// for the big card. `held` bytes of blocks on the shelf now, `most` the
    /// most it may hold now, `block` a block's bytes, `headroom` bytes under
    /// the keepers' line. `aux` bit 0 pressed (the 128 MB rule, or nothing).
    PoolShelfBig = 389, "pool_shelf_big", ["held", "most", "block", "headroom"];
    /// Step 2, lane rw-ask (the GPU crate's `watch::rest`, 2026-12-20), with
    /// each frame-rate line, a frame over the stretch: `found`
    /// `pack_u32x2(4 KiB pages the kernel found written, findings of a page
    /// found before in the same frame)`, `units` `pack_u32x2(reset units ×10
    /// (an asking's 2 MiB pieces with pages reset, per-run reset calls: the
    /// flushes), pages resting now)`, `rest` `pack_u32x2(pages answered written
    /// for resting, kernel calls more for cutting askings around them ×10)`;
    /// `other` `pack_u32x2(rests begun, askings walked whole with pages resting
    /// there or a run refused after a reset)` over the stretch. `aux`: frames,
    /// 0x4000 ([`AUX_SWITCH`]) with `MUD_ASK_REST` on.
    AskRest = 355, "ask_rest", ["found", "units", "rest", "other"];
    /// Lane rw-drawcpu (the GPU crate's `draw::prepare::targets`,
    /// `MUD_TARGET_MEMO=2`): the first draw whose kept target states the
    /// full way found otherwise (a move recorded, another twin, the epoch
    /// moved: the memo would have been wrong).
    TargetMemoStale = 350, "target_memo_stale", ["", "", "", ""];
    /// Lane rw-drawcpu (`draw::prepare::targets`, `MUD_TARGET_MEMO`; an
    /// event, not columns, as the frame record is full): about once a second
    /// while the switch is on, the draws since the last whose targets were
    /// left in their states (`kept`), that went the full way (`full`), and
    /// the checked hits the full way found otherwise (`stale`, must be 0).
    /// `aux` the level (1 on, 2 checked).
    TargetMemo = 351, "target_memo", ["kept", "full", "stale", ""];
    /// Lane rw-draws (the GPU crate's `draw::prepare::same_pso`,
    /// `MUD_PSO_SAME_SKIP`; an event, not columns, as the frame record is
    /// full): about once a second, the changes of pipeline object at binds
    /// since the last (`changes`), those to a pipeline made the same as the
    /// one the list had (`same`: root signature, code and state), and those
    /// left unset (`left`, 0 with the switch off). Sent with the switch on
    /// or off. `aux` 1 with the switch on.
    PsoSame = 380, "pso_same", ["changes", "same", "left", ""];
    /// Lane rw-early (the GPU crate's `queue::behind::early`,
    /// `MUD_PRESENT_EARLY_GATE`, 2026-12-21): about once a second while the
    /// early present's guard or gate did anything, switch on or off:
    /// `released` `pack_u32x2(releases the gate let go past the flip-rule
    /// guard, releases the guard held)`, `gates` `pack_u32x2(gates passed at
    /// once, gates the line waited at)`, `waited_us` the microseconds the
    /// line waited at gates, `broken` `pack_u32x2(gates timed out: the next
    /// frame's submission went before the card had run the frame before,
    /// gates not known)`. `aux` bit 0 the gate on, bit 1 stopped for the run.
    EarlyGate = 420, "early_gate", ["released", "gates", "waited_us", "broken"];
    /// Lane rw-loose (the GPU crate's `shadow::blocks_first`, 2026-12-21),
    /// once a second while the blocks of windows are on (either phase of
    /// `MUD_WINDOW_BLOCKS_FIRST`): `placed` bytes of windows placed in blocks
    /// first in the second, `counts` `pack_u32x2(windows placed so, windows
    /// made as buffers of their own with the switch on)`, `fell` `pack_u32x2(KiB
    /// of the latter, buffers made ahead let go unused)`, both in the second,
    /// `now` `pack_u32x2(KiB of windows in buffers of their own now, KiB of the
    /// blocks of windows now)`. `aux` bit 0 the switch on, bit 1 the blocks of
    /// windows on.
    WindowBlocksFirst = 370, "window_blocks_first", ["placed", "counts", "fell", "now"];
    /// Lane rw-exact (the GPU crate's `host::mix`, 2026-12-21): beside each `shader_lean`,
    /// once per stage of each of the costliest programs when its translation is counted,
    /// `text` the program's name, `aux` the stage (as `shader_lean`'s); `tight` the
    /// `MUD_SHADER_TIGHT` bits, `tested` its legacy products' zero tests left, `used` those
    /// that went because every use takes a NaN as 0 (`MUD_LEGACY_USES`, bit 4194304),
    /// `minned` the tests left as one minimum of both factors (bit 65536).
    ShaderUses = 345, "shader_uses", ["tight", "tested", "used", "minned"];
    /// Lane rw-lows-line (the GPU crate's `host::line_marks`, 2026-12-21),
    /// every 5 s while presents go off the line: the order marks' µs waiting
    /// at their end for the send stage (`drain_us`), syncing the copies in
    /// the card's memory (`card_us`), the rest (`rest_us`), and `longs`
    /// `pack_u32x2(marks of 8 ms or more, switch bits: 1 MUD_MARK_NO_DRAIN,
    /// 2 MUD_MARK_NO_CARD_SYNC)`. `aux`: the marks.
    MarkParts = 395, "mark_parts", ["drain_us", "card_us", "rest_us", "longs"];
    /// Lane rw-lows-line: one order mark of 8 ms or more: its µs (`us`), of
    /// them the end drain (`drain_us`) and the card sync (`card_us`), and
    /// `phase` the send stage's when the end drain began (`phase << 56 | µs
    /// in it`: 0 idle, 1 waiting for the heaps' records, 2 making slots for
    /// new textures, 3 sending, 4 landing, 5 holding a job). `aux`: the
    /// switch bits (as `mark_parts`').
    MarkLong = 396, "mark_long", ["us", "drain_us", "card_us", "phase"];
    /// Lane rw-lows-line (`host::send_stage`): a send-stage job of 8 ms or
    /// more: µs waiting for the heaps' records (`heaps_us`), making slots
    /// for new textures (`making_us`), sending the lists and the signal
    /// (`sending_us`), and its fence `value`. `aux`: jobs (2: joined).
    SendSlow = 397, "send_slow", ["heaps_us", "making_us", "sending_us", "value"];
    /// Lane rw-lows-line (`host::send_stage::drain_at`): the line (or
    /// another thread) waited 4 ms or more for the send stage: `us`, `at`
    /// where (0 other, 1 the order mark's end, 2 the card sync, 3 a settle,
    /// 4 the sweep, 5 a heap write waiting for the heaps' records' round), `phase` the stage's when it began (as `mark_long`'s),
    /// `pending` jobs not done then. `aux`: 1 within an order mark.
    LineDrainLong = 398, "line_drain_long", ["us", "at", "phase", "pending"];
    /// Lane rw-title (the GPU crate's `titlewaits`, 2026-12-21), while F2
    /// records: at each hitch (its frame is the hitch's) and once a second,
    /// the title's wakes: its threads' waits ended by a title thread's set
    /// and the time from the set to the waiter's return (ready but given no
    /// processor shows here). `wakes` `pack_u32x2(waits ended by a set,
    /// those 1 ms or more after it)`, `delay_us` `pack_u32x2(µs from the
    /// sets in all, the longest)`, `chain` `pack_u32x2(µs of it on the
    /// threads of the chain of waits from the present, the chain's threads)`,
    /// `frames` `pack_u32x2(frames covered, the title's lateness in µs: a
    /// hitch's, else 0)`. `aux`: bit 0 a hitch's, bit 1 `MUD_TITLE_BOOST`
    /// on, bits 4-7 the hitch's cause (as `hitch_cause`'s `aux`).
    TitleWakes = 390, "title_wakes", ["wakes", "delay_us", "chain", "frames"];
    /// Lane rw-async (the GPU crate's `host::asyncpass`, `MUD_ASYNC_PASSES`,
    /// 2026-12-21; step 3 item 1 prepared early): about once a second while
    /// the survey is on, one per lighting family (`aux` bits 12-13: 0
    /// indirect light, 1 final gather, 2 reflections; bits 0-11 the frames
    /// analysed), ×10 a frame: `runs` `pack_u32x2(the family's runs, their
    /// commands)`; `before` `pack_u32x2(commands, draws)` between where a
    /// run's inputs are ready and its start; `after` the same between its
    /// end and the first use of its outputs (the room a compute queue could
    /// run it beside, same results; wild copies stop it); `bounds`
    /// `pack_u32x2(submissions' starts inside the windows, runs with no room
    /// at all)`.
    AsyncRoom = 410, "async_room", ["runs", "before", "after", "bounds"];
    /// Lane rw-async: with each set of `async_room`, the survey itself, a
    /// frame: `runs_x10` runs noted ×10, `uses` uses noted, `lists`
    /// `pack_u32x2(title lists sent with notes ×10, without ×10)`, `cost_us`
    /// the analysis µs on the line. `aux`: frames analysed.
    AsyncSurvey = 411, "async_survey", ["runs_x10", "uses", "lists", "cost_us"];
    /// Lane rw-async: beside each `async_room`, the same `aux`, ×10 a frame:
    /// `next` `pack_u32x2(commands, draws)` of the after room that lies in
    /// the next frame (past its present: under its draws, if the run's
    /// outputs may wait that long), `crossed` the runs whose window reached
    /// it, `loose` the room (commands) where wild copies do not stop a
    /// window.
    AsyncNext = 412, "async_next", ["next", "crossed", "loose", ""];
    /// Lane rw-rtcost (the GPU crate's `rt::builds::same`, 2026-12-21), once a second while
    /// `MUD_RT_SKIP_SAME_TOPS` watches (on, `count`, or named by `MUD_AB`): host top levels
    /// built again exactly as they stand. `looked` full builds of small top levels looked at
    /// in the second, `left` `pack_u32x2(left out, built as something changed)`, `built`
    /// `pack_u32x2(built the same as their last build's list had not run, built the same but
    /// the name not yet trusted or counting only)`, `late` `pack_u32x2(instance lists changed
    /// between the build call and the list's submission, of them of builds left out)`. `aux`
    /// bit 0 leaving out now, bit 1 counting only.
    RtSameTops = 415, "rt_same_tops", ["looked", "left", "built", "late"];
    /// Lane rw-lows-card (the GPU crate's `host::costs::spikes`, 2026-12-21): a
    /// frame of the world whose card time was 40 ms or more and twice the
    /// usual (a running mean): `card_us`, `frame_us`, `new_memory` =
    /// `pack_u32x2(times new memory was made resident in the frame, its µs)`,
    /// `menu` = `pack_u32x2(bits: 0 our menu open, 1 `MUD_MENU_PARTIAL`, 2
    /// `MUD_OVERLAY_UPLOAD_POOL`, 3 the card timed; KiB the overlay sent up in
    /// the frame)`. `aux`: the title's presents in the frame.
    CardSpike = 400, "card_spike", ["card_us", "frame_us", "new_memory", "menu"];
    /// Lane rw-lows-card: while the card is timed (`MUD_CARD_TIMING` 1 or 2),
    /// per spike (event 400) and per category with time in it (`aux` its
    /// index, `text` its name: the lighting families, the passes, the title's
    /// rest, ours, untimed in lists, outside lists): `us` its card time in the
    /// spike's frame, `usual_us` its time over the second before scaled to a
    /// frame of that length (0 for outside lists), `card_us` the frame's card
    /// time, `spike` the spike's frame.
    CardSpikePass = 401, "card_spike_pass", ["us", "usual_us", "card_us", "spike"];
    /// Lane rw-lows-worst (the GPU crate's `worstframe`, 2026-12-21), after
    /// each game frame of 80 ms or more, every build: `frame_card`
    /// `pack_u32x2(frame µs, card µs)`, `gap_held` `pack_u32x2(µs after its
    /// last present the title asked for this one, µs it was held at its
    /// presents for room in our line)`, `line_resident` `pack_u32x2(our
    /// line's working µs, µs of MakeResident of new memory in the frame on
    /// every thread)`, `menu_pager` `pack_u32x2(KiB of our menus' pictures
    /// sent to the card in the frame, the pager's commits)`. `aux` bit 0 our
    /// menu (F1 or F11) open, bit 1 `MUD_MENU_PARTIAL` on, bits 8-14 the
    /// cause (`detect::worst::Cause`).
    WorstFrame = 405, "worst_frame", ["frame_card", "gap_held", "line_resident", "menu_pager"];
    /// Lane rw-lows-worst (the GPU crate's `overlay::menu_tex`, 2026-12-21),
    /// about once a second while our menus' pictures were painted: `painted`
    /// `pack_u32x2(pictures painted again, of them sent whole)`, `kib`
    /// `pack_u32x2(KiB sent whole, KiB sent as their changed rectangle)`,
    /// `unchanged` pictures painted again that changed no pixel (not sent),
    /// `made` new upload buffers made for them (each a wait of every queue
    /// for the system's paging). `aux` bit 0 `MUD_MENU_PARTIAL` on.
    MenuRepaint = 406, "menu_repaint", ["painted", "kib", "unchanged", "made"];
    /// Lows team, lane rw-guardlock (the GPU crate's `watch::guardlock`,
    /// 2026-12-21), with each frame-rate line, a frame over the stretch: the
    /// guards' lock. `alone` `pack_u32x2(takings alone ×10, µs held alone)`,
    /// `faults` `pack_u32x2(µs the title's write faults waited for it, µs the
    /// view ranges waited)`, `most` `pack_u32x2(the stretch's longest wait µs,
    /// its longest hold alone µs)`, `by` `pack_u16x4(takings alone ×10 by
    /// DirectStorage's written pages, by commits and mappings told, by
    /// unmappings and decommits, by all others)`. `aux`: frames (low 11 bits),
    /// 0x0800 `MUD_GUARD_UNMAP_SHARED` (retired 2026-12-21), 0x1000 `MUD_GUARD_WRITTEN_SHARED`,
    /// 0x2000 `MUD_GUARD_COMMIT_SHARED`,
    /// 0x4000 `MUD_GUARD_VIEW_HOLD` on (bit 15 is the note bit).
    GuardLock = 425, "guard_lock", ["alone", "faults", "most", "by"];
    /// The same lane, with 425, a frame: the switches' paths. `written`
    /// `pack_u32x2(written pages told ×10, of them with no lock ×10)`,
    /// `commits` `pack_u32x2(commits told with the lock shared ×10, of them
    /// that took it alone after all ×10)`, `hold` `pack_u32x2(view ranges asked
    /// under a kept hold ×10, holds let go to a waiting writer ×10)`, `waiting`
    /// `pack_u32x2(faults waiting for the lock at once at most over the
    /// stretch, µs all waits)`. `aux` as 425's.
    GuardLockPaths = 426, "guard_lock_paths", ["written", "commits", "hold", "waiting"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane rw-guardlock2 (the GPU crate's `watch::guardlock`, 2026-12-21),
    /// with 425, a frame: unmappings and decommits told
    /// (`MUD_GUARD_UNMAP_SHARED`). `unmaps` `pack_u32x2(unmappings told with
    /// the lock shared ×10, of them that took it alone after all ×10)`, `ends`
    /// changes of mapping ended with no lock of the guards' ×10, `marked`
    /// blocks in a change of mapping at the line, `alone` the lock's takings
    /// alone by unmappings ×10. `aux` as 425's.
    GuardLockUnmaps = 427, "guard_lock_unmaps", ["unmaps", "ends", "marked", "alone"];
    /// Lane rw-vram (the GPU crate's `vram::hold`, 2026-12-21), while
    /// `MUD_VRAM_HOLD` is on, at its first look and each time its line moves
    /// by 256 MB or more: the line from which what costs no picture gives way
    /// (the residency order pressed, the keepers empty, the card cache's drops
    /// and the RT slabs' press). `line` the line (bytes), `floor` the floor's
    /// budget (the lowest of the last minute), `top` the highest budget seen
    /// in the run, `used` ours in use. `aux` bit 0 the line is the highest
    /// budget's share (the second number), not the floor's.
    VramHold = 430, "vram_hold", ["line", "floor", "top", "used"];
    /// Step 2, lane rw-ask2 (the GPU crate's `watch::one`, 2026-12-21), with
    /// each frame-rate line, a frame over the stretch: `wall`
    /// `pack_u32x2(the write-watch rounds' wall µs, the kernel's askings' µs on
    /// all threads)`, `one` `pack_u32x2(the kernel askings made as one job on
    /// one thread µs (0 with the switch off), the guards' view ranges' µs on
    /// all threads)`, `rounds` `pack_u32x2(rounds ×10, rounds whose kernel
    /// askings went as one job ×10)`, `calls` `pack_u32x2(kernel calls ×10,
    /// 0)`. `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_ASK_ONE` on.
    AskOne = 440, "ask_one", ["wall", "one", "rounds", "calls"];
    /// Lane rw-lines2 (the GPU crate's `linelift`, 2026-12-21): a list the
    /// title had submitted ended 20 ms or more after the submit (`late_us`,
    /// with the making of its submission's parts on the same thread), its
    /// translation's processor µs since the submit (`running_us`), the µs
    /// after its translation ended on that thread (`after_us`: the parts'
    /// making, `MUD_UNFOLD_EARLY`), `calls_flags` `pack_u32x2(calls, bits:
    /// 1 on a slow core at its end, 2 lifted by our line (`MUD_LINE_LIFT`),
    /// 4 its translator below its own priority at the submit)`. `aux`: the
    /// translator lane. At most 20 a second.
    ListLate = 435, "list_late", ["late_us", "running_us", "after_us", "calls_flags"];
    /// Lane rw-lines2: our line waited 4 ms or more at a submission's turn
    /// for its parts, which a translator was making (`MUD_UNFOLD_EARLY`):
    /// `wait_us`, the making's wall `make_us` and processor `running_us`,
    /// `lifted` 1 if the line lifted the maker. `aux`: the maker's lane.
    UnfoldWait = 436, "unfold_wait", ["wait_us", "make_us", "running_us", "lifted"];
    /// Lane rw-lines2: every 5 s while `MUD_LINE_LIFT` is set or A/B'd:
    /// translator lanes lifted by our line for lists it stood at
    /// (`lists`), for parts being made (`unfolds`), the line's stands at
    /// lists that lasted the switch's time (`stands`) and their µs
    /// (`stood_us`). `aux`: 1 lifting in this phase.
    LineLift = 437, "line_lift", ["lists", "unfolds", "stands", "stood_us"];
    /// Lane rw-geom (the GPU crate's `draw::mesh_runs`, 2026-12-21), every second:
    /// how the title's one-record mesh executions could be called together, a
    /// frame. `calls` the one-record mesh executions, `run` those after one of
    /// the same host pipeline with nothing recorded between, `constants` of
    /// those the ones with at most root constants changed, `same` `pack_u32x2(
    /// of those the ones with nothing changed, of those the ones whose record
    /// lies a fixed step after the one before in the same title buffer)`.
    /// `aux` the longest run in the second (at most 65,535). A card bench
    /// (`indirect::meshlet_cost`) put a one-record execution at 0.50 µs
    /// against 0.074 for a direct call.
    MeshRuns = 375, "mesh_runs", ["calls", "run", "constants", "same"];
    /// (`MUD_MESH_MERGE`, lane rw-geom) Every second while mesh executions
    /// are counted: a frame, `held` the one-record mesh executions held,
    /// `joined` of them those joined to a run (executions left out), `runs`
    /// the runs of two or more recorded as one execution, `longest` the
    /// longest in the second. `aux` bit 0 the switch now.
    MeshMerge = 376, "mesh_merge", ["held", "joined", "runs", "longest"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). (`MUD_MESH_GATHER`, lane rw-geom) Every second while mesh executions
    /// are counted, a frame: `tried` `pack_u32x2(draws offered to a gathered
    /// run, of them joined to one)`, `began` `pack_u32x2(of them beginning
    /// one, runs of two or more recorded)`, `missed` `pack_u32x2(no gather for
    /// the batch, no signature)`, `refused` `pack_u32x2(refused by the
    /// gather, the longest run)`. `aux` bit 0 the switch now.
    MeshGatherRuns = 377, "mesh_gather_runs", ["tried", "began", "missed", "refused"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). (`MUD_MESH_GATHER`, lane rw-geom3) Once, the first second the switch
    /// is on: the gather's pass compiled and its chunks made ahead on a
    /// thread of their own. `made` chunks of `wanted`, `pass_ms` the pass's
    /// compile, `ms` all of it. `aux` 1 when the pass was made.
    MeshGatherEarly = 378, "mesh_gather_early", ["made", "wanted", "pass_ms", "ms"];
    /// Lane rw-late2 (the GPU crate's `resource::hosted`, 2026-12-21), every
    /// ten seconds on the texture census's thread: `table` the title's
    /// texture objects alive (the table every walk over textures goes over),
    /// `index` those kept apart with a host copy (`MUD_TEX_HOSTED_INDEX`; 0
    /// when not kept), `walks_us` the walks over copies since the last (the
    /// sweep's drains and looks, the census, the dedupe's stale look),
    /// `waited_us` the table's lock waited for since the last (the title's
    /// threads making and releasing textures). `aux` bit 0 the index is
    /// kept, bit 1 the walks go over it now.
    HostedWalks = 445, "hosted_walks", ["table", "index", "walks_us", "waited_us"];
    /// Retired (2026-12-21, with `MUD_MESH_GATHER`; kept so old recordings
    /// decode). Lane rw-gather (the GPU crate's `indirect::gather`, 2026-12-21), every
    /// second while mesh gathers ran: a frame, `runs` `pack_u32x2(executions of
    /// many records the gather built, gather passes dispatched)`, `records` the
    /// records built, `bytes` their bytes, `refused` `pack_u32x2(records
    /// refused and run alone, chunks made in the run)`. `aux` the most chunks
    /// held at once in the second (the ring's measured use).
    MeshGather = 450, "mesh_gather", ["runs", "records", "bytes", "refused"];
    /// Lane rw-barrier (the GPU crate's `list::groups::widened`, 2026-12-21),
    /// with each frame-rate line while `MUD_BARRIER_COMPUTE_SCOPE` narrows,
    /// over the stretch: `seen_narrowed` = `pack_u32x2(global barriers made
    /// for the game's, of them narrowed to compute before)`,
    /// `narrowable_kept` = `pack_u32x2(narrowable by the in-list proof, kept
    /// wide by MUD_BARRIER_SCOPE_STRICT's: work after outside the shader
    /// cores)`, `lead` covers left out by the strict proof (held for a
    /// list's start), `flags` bit 0 narrowing, bit 1 strict. `aux`: frames.
    /// Since lane fx-fix2 (2026-12-22, design C5 3.2) also while
    /// `MUD_BARRIER_SCOPE_DRY` counts with the narrowing off: `flags` bit 2
    /// set and bit 0 clear, nothing narrowed, and `narrowable - kept wide`
    /// is what a narrowing run would have narrowed.
    BarrierScope = 455, "barrier_scope", ["seen_narrowed", "narrowable_kept", "lead", "flags"];
    /// Lane fx-fix2 (the GPU crate's `list::groups::widened`, 2026-12-22,
    /// design C5 3.3), once a launch, with the first frame-rate line a
    /// second after host ray tracing's first structure memory mapping: what
    /// the barrier narrowing did in that second (every lost device of
    /// 2026-12-19..21 came within 150 ms of the mapping, so a launch tests
    /// the narrowing only if it narrowed there). `narrowed`
    /// `pack_u32x2(barriers narrowed to compute before, narrowable by the
    /// in-list proof)`, `kept_wide` `pack_u32x2(kept wide by the strict
    /// proof, covers left out as held for a list's start)`, `modes`
    /// `pack_u32x2(MUD_INDIRECT_PLACE_SYNC's level, MUD_RT_COUNTS on)`,
    /// `flags` bit 0 narrowing, 1 strict, 2 counted dry (nothing narrowed),
    /// 3 `MUD_BARRIER_COVERS_KEPT`. `aux`: the window, ms.
    BarrierScopeRtStart = 593, "barrier_scope_rt_start", ["narrowed", "kept_wide", "modes", "flags"];
    /// Lane rw-winref (the GPU crate's `shadow::refresh`, 2026-12-21), every
    /// ten seconds with the W7 line: of the refreshes of windows outside
    /// buffers since the last, `windows` how many, `bytes` copied,
    /// `taking_us` taking the stale pages (threads' sum), `frames` the
    /// frames. `aux` 0 (bit 0 and bit 1 were the retired mirrors' kept / on).
    WindowRefresh = 460, "window_refresh", ["windows", "bytes", "taking_us", "frames"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode): with 460 while the windows' mirrors were kept, bytes
    /// `compared` with title memory, `sent` of them across the bus, `whole`
    /// bytes sent whole, `unlike` parts read back unlike the mirror.
    WindowMirror = 461, "window_mirror", ["compared", "sent", "whole", "unlike"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane rw-vram2 (the GPU crate's `vram::hold_bin`, 2026-12-21), with
    /// `MUD_VRAM_HOLD_BIN` on, each time host ray tracing's recycle bin's
    /// press begins or ends (ours at or over the budget hold's line, or the
    /// keepers' line): `held` the bin's bytes then, `used` ours in use,
    /// `cap` the bin's cap while pressed (bytes), `went_made`
    /// `pack_u32x2(MiB let go from the bin while pressed since the start,
    /// whole buffers made anew while pressed since the start)`. `aux` 1
    /// pressed, 0 let go.
    VramHoldBin = 465, "vram_hold_bin", ["held", "used", "cap", "went_made"];
    /// Lane rw-vram2 (the GPU crate's `rt::builds` recorder line, about every
    /// 5 s, each second at the peaks), host ray tracing's card memory split,
    /// each in KiB: `live_pos` `pack_u32x2(the structures in the store,
    /// the positions' pool in use)`, `leased_slabs` `pack_u32x2(slab
    /// leases, slabs' bytes)`, `bin_work` `pack_u32x2(the recycle bin,
    /// the work buffers pooled)`, `heaps` `pack_u32x2(the heaps' bytes, of
    /// them given out)`. Leases less the structures alive are leases of no
    /// level (replaced or ended structures still held); `aux` 0.
    RtMemSplit = 466, "rt_mem_split", ["live_pos", "leased_slabs", "bin_work", "heaps"];
    /// Lane s3-stream (the layer's `dstorage::inflate_cache`, 2026-12-21),
    /// every 10 s while the decoded-reads cache is on: `reads`
    /// `pack_u32x2(hits, misses)`, `ghosts` `pack_u32x2(misses on a key
    /// evicted or not kept: reads a larger cache would have served, misses
    /// not kept for the RAM aim or the PC's room)`, `mb` `pack_u32x2(MB
    /// served, MB held now)`, `ms` `pack_u32x2(worker ms saved, ms a larger
    /// cache would have saved)` (at the misses' measured cost a byte).
    /// `aux` bit 0 `MUD_INFLATE_CACHE_BIG` on, bit 1 nothing new kept now.
    /// The CMAC engine fills it too (the learning plan's Phase 0, 2026-12-23;
    /// [`crate::payload::learning::InflateCache`]).
    InflateCache = 480, "inflate_cache", ["reads", "ghosts", "mb", "ms"];
    /// Lane s3-stream (the GPU crate's `cardcache::take`, 2026-12-21), about
    /// once a second while the card cache looked: `looks` `pack_u32x2(new
    /// copies whose description had kept copies, of them taken back)`,
    /// `bytes` title memory read for the digests, `ns` the looks' time on
    /// the threads making copies, `digests` `pack_u32x2(digests made, kept
    /// copies that held other bytes)`.
    CardCacheLooks = 481, "card_cache_looks", ["looks", "bytes", "ns", "digests"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Step 3 lane s3-shaders (the GPU crate's `tuned`, `MUD_SHADER_TUNED`,
    /// 2026-12-21): a tuned program's fate, once a program: `hash` its
    /// hash's 16 hex digits as a number, `kind` 1 translated with its own
    /// `MUD_SHADER_TIGHT` bits (`value` the bits, `before` the run's), 2 its
    /// host code from a hand-made version (`value` its bytes, `before` the
    /// translation's), 3 it keeps its translation (its entry stale or its
    /// file missing). Note: the hash.
    ShaderTuned = 470, "shader_tuned", ["hash", "kind", "value", "before"];
    /// Retired (2026-12-21, with `MUD_SHADER_TUNED`; kept so old recordings
    /// decode). Step 3 lane s3-shaders (the GPU crate's `host::costs`, with
    /// `MUD_SHADER_COSTS`), each costs window (two seconds) while a tuned
    /// program ran: `programs` the tuned programs that ran, `us_milli` their
    /// card time a frame in µs ×1000 summed, `commands_milli` their commands
    /// a frame ×1000, `costliest_us_milli` the costliest one's µs ×1000.
    /// `aux`: frames. Note: each `<name> <ms>`, `; ` between.
    TunedCost = 471, "tuned_cost", ["programs", "us_milli", "commands_milli", "costliest_us_milli"];
    /// Lane s3-line (the GPU crate's `shadow::linewide`), with each
    /// frame-rate line while `MUD_LINE_WIDE` is named: the line's flushes of
    /// refreshes by the switch's phase, `flushes` = `pack_u32x2(on, off)`,
    /// `wall_us` = `pack_u32x2(their wall µs on, off)`, `own_us` =
    /// `pack_u32x2(the refreshes' own µs on all threads on, off)`, `helpers`
    /// = `pack_u32x2(kept threads on, the usual count)`. `aux`: frames.
    LineWide = 475, "line_wide", ["flushes", "wall_us", "own_us", "helpers"];
    /// Lane s3-line (the GPU crate's `host::closebeside`), with each
    /// frame-rate line while lists are closed beside (`MUD_CLOSE_BESIDE`):
    /// `closed` lists, `threads_us` their µs on the kept threads,
    /// `line_us` = `pack_u32x2(the line's µs marking them, its µs waiting
    /// for them after its last fills)`, `submissions` with closes beside.
    /// `aux`: frames.
    CloseBeside = 476, "close_beside", ["closed", "threads_us", "line_us", "submissions"];
    /// Lane s3-pair (the GPU crate's `pairs`, 2026-12-21): a frame of the
    /// world (not loading, not with our menu open) in which the title
    /// presented twice or more: `frame_card` `pack_u32x2(frame µs, card µs)`,
    /// `job` `pack_u32x2(the frame's longest job on our line µs, of it on the
    /// processor µs)`, `lead_age` `pack_u32x2(the most a present was let go
    /// before it was sent in the frame µs (MUD_PRESENT_EARLY), the longest a
    /// title present stood in our line µs)`, `waits` with MUD_LINE_WAITS
    /// `pack_u16x4(the line's work in the frame in 0.1 ms: ready to run but
    /// not running, waiting for our helpers / locks / events, in D3D12's
    /// kernel calls, in the address space's calls / kernel locks / page
    /// faults)` (0 without). `aux`: the title's presents in the frame.
    PairFrame = 490, "pair_frame", ["frame_card", "job", "lead_age", "waits"];
    /// Lane s3-pair: about once a second where `MUD_PAIR_FEED` may be on:
    /// parts the feed looked at, those sent without the parts behind them
    /// (the card had fewer than 2 submissions of ours queued), of them with
    /// nothing of ours queued, frames. `aux` 1 while on.
    PairFeed = 491, "pair_feed", ["looked", "cuts", "dry", "frames"];
    /// Lane s3-line (the GPU crate's `host::addmemo`), with each frame-rate
    /// line while `MUD_ADD_MEMO` is on: `adds` refresh steps the line added,
    /// `ahead_hits` of them answered by the memo of the range done in front,
    /// `covered` passed over as done in front, `index_hits` answered by the
    /// memo of their pending refresh's place. `aux`: frames.
    AddMemo = 477, "add_memo", ["adds", "ahead_hits", "covered", "index_hits"];
    /// Lane s3-line (the GPU crate's `host::frontlap`), with each frame-rate
    /// line while flushes in front go beside the line (`MUD_FRONT_OVERLAP`):
    /// `fronts` flushes handed over, `line_us` = `pack_u32x2(the line's µs
    /// beside them, its µs waiting at the join)`, `at_steps` =
    /// `pack_u32x2(joins at a title step, at shaders' writes or textures)`,
    /// `doors_passed` = `pack_u32x2(joins at the batch's fills, flushes or end,
    /// refresh steps passed beside)`. `aux`: frames.
    FrontOverlap = 478, "front_overlap", ["fronts", "line_us", "at_steps", "doors_passed"];
    /// Lane bug-rthang (the GPU crate's `indirect::rt_counts`, `MUD_RT_COUNTS`,
    /// with host ray tracing, 2026-12-21): the group counts one of the first 14
    /// indirect dispatches of a replaced program asked for, as the clamp read
    /// them on the card. `hash` the program's 16 hex digits as a number, `xy`
    /// `pack_u32x2(x, y)`, `z_nth` `pack_u32x2(z, the dispatch: 1 on)`, `read`
    /// its records read so far. Note: the hash.
    RtCounts = 495, "rt_counts", ["hash", "xy", "z_nth", "read"];
    /// The same lane (`MUD_RT_DISPATCH_CAP`), each second some were: a
    /// replaced program's records run empty for asking more groups than the
    /// cap. `xy`, `z_cap` `pack_u32x2(z, the switch's groups; 0 the screen's
    /// bound)` of the last; `capped` its records capped so far. Note: the hash.
    RtDispatchCap = 496, "rt_dispatch_cap", ["hash", "xy", "z_cap", "capped"];
    /// The same lane, at the loss of the card, a program: the last counts its
    /// clamp read (the dispatch that hung among them). `z_read`
    /// `pack_u32x2(z, its records read)`, `capped` its records capped. Note:
    /// the hash.
    RtCountsLost = 497, "rt_counts_lost", ["hash", "xy", "z_read", "capped"];
    /// Lane bug-rthang2 (the GPU crate's `indirect::place_sync`), with each
    /// frame-rate line while in-place records waited for the argument fetch
    /// (`MUD_INDIRECT_PLACE_SYNC`) or replaced RT programs' dispatches were
    /// clamped (`MUD_RT_COUNTS`): `syncs` `pack_u32x2(waits made, records
    /// clamped instead for want of enhanced barriers)`, `passes`
    /// `pack_u32x2(clamp passes opened by the replaced programs, all clamp
    /// passes opened)`, `rt_jobs` the replaced programs' clamp jobs. `aux`:
    /// frames.
    IndirectPlace = 498, "indirect_place", ["syncs", "passes", "rt_jobs", "saved_why"];
    /// Lane r-placesync (the GPU crate's `indirect::place_sync`,
    /// `MUD_INDIRECT_PLACE_SYNC=4`, 2026-12-22), with `indirect_place` (498)
    /// when any of these moved: `starts` `pack_u32x2(waits for the argument
    /// fetch placed where a list starts at its submission, left out there
    /// because nothing run since the last could have written its records)`,
    /// `in_list` `pack_u32x2(waits in lists for the stages that wrote alone,
    /// waits in lists for every stage)`, `widened` `pack_u32x2(fetch waits
    /// merged into the global barrier before that widened its stages before,
    /// of them into a drain of every shading stage; at every level)`,
    /// `parts` parts of submissions begun unsure. `aux`: frames (14 bits);
    /// bit 14: `=4`.
    IndirectPlaceExact = 656, "indirect_place_exact", ["starts", "in_list", "widened", "parts"];
    /// D07 (the GPU crate's `indirect::title_wait`,
    /// `MUD_PLACE_TITLE_WAIT`, 2026-12-22), with each frame-rate line when
    /// any counter moved: `counted` `pack_u32x2(title barriers counted as the
    /// argument-fetch wait (`1`) or marked (`dry`), title barriers that held
    /// the parser but did not cover the pending stores)`, `saved`
    /// `pack_u32x2(in-list place waits not made because a counted title
    /// barrier stood since the last store (`1`), place waits made that a
    /// marked title barrier would have saved (`dry`))`, `idle`
    /// `pack_u32x2(parser-holding title barriers with nothing pending, title
    /// barrier calls not recorded as a global (drain, compute list, UAV plan,
    /// no list7))`, `after` `pack_u32x2(in-list place waits made in the
    /// window, place waits made while a counted title wait stood and nothing
    /// was stored since (`1`; must be 0))`. `aux`: frames (14 bits); bit 14
    /// `dry`; bit 15 `1`.
    PlaceTitleWait = 684, "place_title_wait", ["counted", "saved", "idle", "after"];
    /// D07, at most 16 a launch: a title global barrier that held the
    /// parser but did not cover the pending stores. `scopes`
    /// `pack_u32x2(sync_before, sync_after)` as recorded, `access`
    /// `pack_u32x2(access_before, access_after)` as recorded, `pending`
    /// `pack_u32x2(the pending stores' sync, access)`, `modes`
    /// `pack_u32x2(MUD_INDIRECT_PLACE_SYNC level, flags: bit 0 strict scope,
    /// bit 1 MUD_GLOBAL_MERGE, bit 2 dry, bit 3 untold store pending)`.
    /// `aux`: why: 1 sync short, 2 access short, 3 SyncBefore NONE or
    /// AccessBefore NO_ACCESS.
    PlaceTitleReject = 685, "place_title_reject", ["scopes", "access", "pending", "modes"];
    /// Lane s3-line2 (the GPU crate's `host::frontcopy`), with each frame-rate
    /// line while the line waits for the refreshes in front by copy
    /// (`MUD_FRONT_BY_COPY`): `waits` = `pack_u32x2(waits for a copy's refresh,
    /// for a staging buffer's)`, `none` = `pack_u32x2(steps with none of theirs
    /// in front: copies, staging buffers)`, `wait_us` = `pack_u32x2(µs waited,
    /// µs of pieces the line did itself)`, `pending_joins` whole joins at
    /// shaders' writes with a refresh of the copy pending. `aux`: frames.
    FrontByCopy = 479, "front_by_copy", ["waits", "none", "wait_us", "pending_joins"];
    /// Step 3 lane s3-shaders (the GPU crate's `pipeline`, `MUD_SHADER_PHI_TABLE`,
    /// 2026-12-21): a translation made in this run (not a cache hit) folded
    /// chains of equality tests into one join into compares and selects:
    /// `hash` the program's hash as a number, `chains` how many, `stage` 1
    /// compute, 2 pixel, 3 vertex, 4 mesh, 0 other. Note: the hash.
    PhiTable = 472, "phi_table", ["hash", "chains", "stage", ""];
    /// Step 3 lane s3-shaders (the GPU crate's `pipeline`, `MUD_SHADER_JOIN_TREE`,
    /// 2026-12-21): a translation made in this run (not a cache hit) split joins of more
    /// than `MUD_SHADER_JOIN_TREE_MIN` ways in into trees of two-way joins: `hash` the
    /// program's hash as a number, `joins` how many, `widest` the most ways into one,
    /// `stage` 1 compute, 2 pixel, 3 vertex, 4 mesh, 0 other. Note: the hash.
    JoinTree = 500, "join_tree", ["hash", "joins", "widest", "stage"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-title (the GPU crate's `cores::alone`,
    /// `MUD_CORES_WORKERS_ALONE`), about once a second with `cpu_cores` (319): `busy`
    /// `pack_u32x2(the busy share of the fast processors the title's job
    /// workers are held to, of the other fast processors; per mille, the whole
    /// system's)`, `late` `pack_u32x2(the game's frames the title asked to
    /// present 40 ms or more after its last, for 60 % of the frame or more, the
    /// card under 85 % of it; the game's frames)` in the window, `placed`
    /// `pack_u32x2(our threads held off the job workers' processors at the
    /// last placing, the job workers' processors)`, `late_us` those frames'
    /// lateness in all (µs). `aux`: bit 0 the switch on now, bit 1 applied (a
    /// processor with two kinds of cores, the workers' processors known).
    WorkersAlone = 501, "workers_alone", ["busy", "late", "placed", "late_us"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-title (`MUD_CORES_WORKERS_SPREAD`), with each
    /// [`EventKind::WorkersAlone`], the same window: `busy`, `late` and
    /// `late_us` as there, `cores` `pack_u32x2(the fast cores the title's job
    /// workers' processors span, those processors)`. `aux`: bit 0 the switch on
    /// now, bit 1 it can apply (a processor with two kinds of cores, two
    /// threads to each fast core).
    WorkersSpread = 502, "workers_spread", ["busy", "late", "cores", "late_us"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-held (the GPU crate's `queue::behind::at_once`,
    /// `MUD_PRESENT_AT_ONCE`, 2026-12-21), about once a second from the
    /// title's present: `presents` `pack_u32x2(the title's presents, those let
    /// go before their frame was sent)`, `far` `pack_u32x2(releases sent more
    /// than 8 ms (the early budget's most) after the title was let go, presents
    /// made while a frame let go early was still in our line)`, `far_us` the
    /// µs of those releases beyond 8 ms, `held_us` the µs the title stood at its
    /// presents. `aux`: bit 0 the switch on now, bit 1 `MUD_PRESENT_EARLY` armed.
    PresentAtOnce = 503, "present_at_once", ["presents", "far", "far_us", "held_us"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-lock (the GPU crate's `watch::maplock`, `MUD_REMAP_RANGE_LOCK`,
    /// 2026-12-21), about once a second from a change of title memory's mapping,
    /// one for each mode of the mapping lock that had changes in the window:
    /// `changes` `pack_u32x2(changes of mapping that took the lock in that mode,
    /// hand-overs of the lock to the mode on now)`, `wait_us`
    /// `pack_u32x2(their wait for the lock in all, the longest; µs)`, `waits_lo`
    /// and `waits_hi` `pack_u16x4` of their waits by
    /// the retired detector's edges (under 16 µs, 128 µs, 1 ms, 2 ms;
    /// 4 ms, 8 ms, 16 ms, longer). `aux`: bit 0 range mode (the switch on), bit
    /// 1 `MUD_AB` names the switch.
    RemapLock = 504, "remap_lock", ["changes", "wait_us", "waits_lo", "waits_hi"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-ask (the GPU crate's `watch::holes`, `MUD_ARENA_HOLES`,
    /// 2026-12-21), with each frame-rate line, a frame over the stretch:
    /// `asked` `pack_u32x2(holes of guarded view ranges asked of Windows ×10,
    /// their µs ×10)`, `bits` `pack_u32x2(holes answered by the pager's
    /// arena's bits ×10, 0)`, `round` `pack_u32x2(the write-watch rounds' wall
    /// µs, the view ranges' µs on all threads)`, `zero` 0. `aux`: frames,
    /// 0x4000 ([`AUX_SWITCH`]) with `MUD_ARENA_HOLES` on.
    ArenaHoles = 505, "arena_holes", ["asked", "bits", "round", "zero"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-xlate (the GPU crate's `linexlate`, `MUD_LINE_TRANSLATES`,
    /// 2026-12-21), with each frame-rate line, a frame over the stretch: the
    /// line's stands at lists being translated by what they waited for when
    /// they began. `stands` `pack_u32x2(stands ×10, of them at a list no
    /// translator of ours had begun ×10)`, `stood` `pack_u32x2(µs stood at a
    /// list not begun, µs stood at lists all held by translators)`, `taken`
    /// `pack_u32x2(lists the line translated itself ×10, their µs)`,
    /// `longest` `pack_u32x2(the stretch's longest stand µs, 0)`. `aux`:
    /// frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_LINE_TRANSLATES` on.
    LineTranslates = 506, "line_translates", ["stands", "stood", "taken", "longest"];
    /// Lane s3-freeze (the GPU crate's `rt::bin_fit`, `MUD_RT_BIN_FIT`,
    /// 2026-12-21), with the RT builds' line (about once a second) while
    /// whole buffers were made or taken: counts since the last. `made`
    /// `pack_u32x2(whole buffers made anew, of them with ours within 4 GiB of
    /// the budget's floor)`, `taken` `pack_u32x2(taken from the recycle bin,
    /// of them wider than a quarter more than asked)`, `misses`
    /// `pack_u32x2(made anew as the one fitting still ran, as every one ready
    /// was narrower)`, `wider` `pack_u32x2(made anew while one ready was
    /// wider than the rule in force, KiB more than asked of the wide takes)`.
    /// `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_RT_BIN_FIT` on.
    RtBinFit = 507, "rt_bin_fit", ["made", "taken", "misses", "wider"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-vrt (the GPU crate's `rt::arena`, `MUD_RT_ARENA`,
    /// 2026-12-21), with the RT builds' line (about once a second) while
    /// the switch is on or the arena holds heaps or committed whole buffers
    /// were made: counts since the last. `placed` `pack_u32x2(whole buffers
    /// placed in the arena's heaps, committed whole buffers made anew)`,
    /// `heaps` `pack_u32x2(arena heaps made (64 MiB each) | buffers placed
    /// over another alive << 16, of them with ours within 4 GiB of the
    /// budget's floor | card addresses off their heap's base << 16)` (16 bits
    /// each, lane s3-arenafix2's self-checks), `gone` `pack_u32x2(heaps let go
    /// after 3 s empty | of them still held by something << 16, placements
    /// or heaps failed and committed instead | ranges held back past their
    /// retirement as a list or slot still held the buffer << 16)` (16 bits
    /// each, lane s3-arenafix), `bytes`
    /// `pack_u32x2(KiB of the arena's heaps now, KiB its buffers hold)`.
    /// `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_RT_ARENA` on.
    RtArena = 508, "rt_arena", ["placed", "heaps", "gone", "bytes"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-vwin (the GPU crate's `shadow::quarantine_room`,
    /// `MUD_WINDOW_QUARANTINE_ROOM`, 2026-12-21), once a second at most
    /// from the windows' sweep while ours stands within 4 GiB of the
    /// budget's floor or windows left the quarantine early: `went`
    /// `pack_u32x2(windows let go early since the last, their KiB)`, `held`
    /// `pack_u32x2(the quarantine's KiB now, the room under the budget's
    /// floor in MiB)`, `would` `pack_u32x2(KiB that would go now with the
    /// wait, KiB that may not go early)`, `looks` the looks near the budget
    /// since the last. `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with
    /// `MUD_WINDOW_QUARANTINE_ROOM` on.
    WindowQuarantineRoom = 509, "window_quarantine_room", ["went", "held", "would", "looks"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-vtex (the GPU crate's `resource::unpin_room`,
    /// `MUD_UNPIN_ROOM`, 2026-12-21), once a second at most from the old
    /// copies' pass (`MUD_UNPIN_OLD_COPIES`), every build: `noted`
    /// `pack_u32x2(KiB of old copies noted now, KiB of them in blocks of
    /// textures under half full)`, `aged` `pack_u32x2(KiB of replaced copies
    /// noted between the switch's wait (1 s unset) and 5 s ago, KiB of old
    /// copies noted 5 s ago or more)`, `slots` `pack_u32x2(slots made to show
    /// the current copy or null since the last, slots made due since the
    /// last)`, `room` `pack_u32x2(MiB under the budget's floor, 1 within 4 GiB
    /// of it)`. `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_UNPIN_ROOM`
    /// on.
    UnpinRoom = 511, "unpin_room", ["noted", "aged", "slots", "room"];
    /// Retired (2026-12-21, its switch removed; kept so old recordings
    /// decode). Lane s3-tiled (the GPU crate's `shadow::tiled`, `MUD_WINDOW_TILED`,
    /// 2026-12-21; layout of lane s3-tiled2), once a second at most from the
    /// windows' sweep while heaps of tiled windows exist or a mapping
    /// failed: `heaps` `pack_u16x4(the heaps' MiB, MiB of tiles taken, MiB
    /// of the ready reserve, MiB of tiles let go waiting to be unmapped or
    /// freed)`, `maps` `pack_u16x4(tiles mapped since the last, tiles mapped
    /// to nothing since the last, asks served from the reserve since the
    /// last, asks that took the path of before for want of a ready run since
    /// the last)`, `made` `pack_u16x4(heaps made since the last | of them
    /// with ours within 4 GiB of the budget's floor << 8 (each at most 255),
    /// heaps let go, mappings or makings failed, 0.1 ms the asks over 1 ms
    /// took on their threads since the last)`, `saved` `pack_u16x4(MiB of
    /// windows hollowed in quarantine since the last, MiB hollowed and
    /// waiting now: what the quarantine of before would hold, asks over 1 ms
    /// on their threads since the last, the longest ask since the last in
    /// 0.1 ms)`. `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with
    /// `MUD_WINDOW_TILED` on and its probe passed.
    WindowTiled = 510, "window_tiled", ["heaps", "maps", "made", "saved"];
    /// Retired (2026-12-21, its switches removed; kept so old recordings
    /// decode). Lane s3-budget (the GPU crate's `vram::real`, `MUD_VRAM_CHANGE_MIN_MS`
    /// and `MUD_VRAM_REAL_BUDGET`, 2026-12-21), once a second from the
    /// sweep's caller, every build: `notices` `pack_u32x2(budget-change
    /// notices since the last, of them coalesced)`, `sweeps`
    /// `pack_u32x2(sweeps begun since the last, of them by a notice)`,
    /// `budgets` `pack_u16x4(Windows' budget MiB, the planned ceiling MiB,
    /// the budget planned by MiB, ours in use MiB)` at the last look,
    /// `sweep_us` `pack_u32x2(µs the sweep held the submitting thread, µs of
    /// its work wherever it ran)` since the last. `aux`: frames (under
    /// 0x2000), 0x2000 with `MUD_VRAM_REAL_BUDGET` in force, 0x4000
    /// ([`AUX_SWITCH`]) with `MUD_VRAM_CHANGE_MIN_MS` on.
    VramBudgetNotice = 512, "vram_budget_notice", ["notices", "sweeps", "budgets", "sweep_us"];
    /// Lane s3-rtlease (the GPU crate's `rt::builds::fence`,
    /// `MUD_RT_LEASE_FENCE`, 2026-12-21), once a second at a builder call in
    /// every build since lane m-rt (2026-12-22; before: with the RT builds'
    /// line while the switch was on, `MUD_AB` named it or
    /// `MUD_RT_STRUCT_USAGE` was on): who held the
    /// leases of structures gone at the look before. `gone`
    /// `pack_u16x4(MiB of slab leases of no structure alive, MiB of them the
    /// top levels' tables hold, MiB the view heap slots hold, MiB binds
    /// waiting for their list's fence hold)`, `held` `pack_u16x4(MiB the slab
    /// moves hold, MiB the rest (lists' holds: binds until their reset after
    /// the bury lag, builds and copies until run), lists' holds waiting for
    /// their fence now, the bury lag in submissions)`, `freed`
    /// `pack_u32x2(KiB of leases freed at their list's fence since the last,
    /// KiB freed otherwise since the last)`, `lag` `pack_u32x2(binds' holds
    /// let go at their fence since the last, their average lag in tenths of
    /// a submission | the longest lag in submissions << 16)` (16 bits each).
    /// `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with `MUD_RT_LEASE_FENCE` on.
    RtLeaseFence = 513, "rt_lease_fence", ["gone", "held", "freed", "lag"];
    /// Lane s3-asplaced (the GPU crate's `rt::sparse::slab_way_tick`,
    /// `MUD_RT_SLAB_RESERVED`, 2026-12-21), with the builds' line while the
    /// prebuilt structures' slabs are reserved buffers mapped onto the
    /// structure heaps: `made` `pack_u32x2(slabs made reserved since the
    /// last, slabs made whole instead)`, `refused` `pack_u32x2(leases refused
    /// for want of memory since the last, the way: 1 mapped whole, 2 mapped
    /// under leases)`, `chunks` `pack_u32x2(KiB of chunks under the reserved
    /// slabs now, KiB of their reserved widths)`, `leases` `pack_u32x2(KiB
    /// leased now, KiB of the slabs' widths now)`. `aux`: frames, 0x4000
    /// ([`AUX_SWITCH`]).
    RtSlabReserved = 514, "rt_slab_reserved", ["made", "refused", "chunks", "leases"];
    /// Lane m-report (the GPU crate's `overlay::set_menu`, 2026-12-22): our
    /// menu (F1 / F11) opened (`open` 1) or closed (`open` 0); `held_us` on a
    /// close: how long it was open. Its frames carry [`flags::OUR_MENU`] and
    /// are left out of the rates, lows, hitches and verdicts (detector
    /// `our_menu` lists them).
    OurMenu = 520, "our_menu", ["open", "held_us", "", ""];
    /// Lane m-report (the GPU crate's `sysload`, 2026-12-22), about once a
    /// second: the run's conditions. `pcore_mhz` `pack_u32x2(a fast
    /// processor's measured clock in MHz this second (0: no sample), the best
    /// fast sample of the session so far)`, `cores` `pack_u32x2(that fast
    /// processor's number + 1, a slow processor's measured clock in MHz (0:
    /// none this second; one every fourth))`, `others` `pack_u32x2(per mille
    /// of all processors busy for other processes and the system's own work,
    /// per mille busy for ours)`, `span` `pack_u32x2(per mille of all busy, ms
    /// since the last)`. `aux` 1: the clock is measured (lane fx-report: a
    /// chain of dependent adds timed with the time-stamp counter on a thread
    /// of the lowest priority pinned to the processor). `aux` 0 (sessions of
    /// the first version): `pcore_mhz` and `cores` held the system's reported
    /// state (current and most MHz, the MHz limit, the slow cores' MHz), which
    /// is the rated base clock on processors that pick their own speed; the
    /// report does not read clocks from those.
    SysLoad = 521, "sys_load", ["pcore_mhz", "cores", "others", "span"];
    /// Lane fx-report (the GPU crate's `sysload::scene`, design C12 B1,
    /// 2026-12-22), about once a second: the scene's conditions a run must
    /// share with another for their frame rates to be compared. `clock`
    /// `pack_u32x2(the game's clock as hh * 100 + mm + 1 (0: not read), its
    /// lock: 0 not asked, 1 asked and not held yet, 2 held)`, `timing`
    /// `pack_u32x2(the card timing level in force, the level asked)`,
    /// `ram_aim` `pack_u32x2(the RAM aim's level now (0: under it), the aim in
    /// MB (0: off))`, `ram` `pack_u32x2(the aim's last measure in MB, 0)`. The
    /// draws a frame are the frames' own column.
    RunScene = 522, "run_scene", ["clock", "timing", "ram_aim", "ram"];
    /// Lane m-mem (the GPU crate's `memwatch`, 2026-12-22), once a second
    /// while the black box runs: the RAM side of stalls over the second
    /// before. `faults` `pack_u32x2(the process's page faults of every kind,
    /// of them hard faults: read from disk)`, `big` `pack_u32x2(big blocks
    /// (1 MiB and more) made by the system, given back to it)`, `huge`
    /// `pack_u32x2(blocks of 16 MiB and more asked for, MiB of them)`,
    /// `mimalloc` `pack_u16x4(MiB mimalloc committed, its commit calls, MiB
    /// it purged, its purge calls)` (each capped at 65,535). `aux`: the
    /// sample's own µs (at most 0x3fff). Since 2026-12-22 (lane fx-mem) the
    /// hard faults come only in the seconds the kernel's list of every
    /// process was read (some 2 ms): once the whole system read pages from
    /// disk 8 times and more since the last read; fewer than 8 of ours can
    /// so be told a later second (none is lost).
    RamStalls = 570, "ram_stalls", ["faults", "big", "huge", "mimalloc"];
    /// Lane m-mem, once a second while blocks of 16 MiB and more were asked
    /// for: `blocks` and `bytes` in the second, `seen` the blocks whose caller
    /// was captured, `lost` those the capture ring dropped. The note names
    /// the callers: `thread|blocks|MiB|site;...` (`site`: up to 10 return
    /// addresses from the innermost out as `module+0xRVA` joined by `<`,
    /// resolved offline with the build's symbols; the allocator's and the
    /// collections' own frames lead it, none is skipped since 2026-12-22).
    BigBlockCallers = 571, "big_block_callers", ["blocks", "bytes", "seen", "lost"];
    /// Lane m-mem, once a second while the black box runs: the card's memory
    /// of ours by who the system and the ledger say holds it, for the
    /// ledger's "unknown". `dxgi` `pack_u16x4(MiB in use of the card's own
    /// (DXGI local), MiB of the PC's shared with the card (non-local), MiB the
    /// ledger notes on the card (with what was measured around its making),
    /// MiB unknown: DXGI local less the ledger)`, `kernel`
    /// `pack_u16x4(MiB of ours the kernel counts in the card's memory
    /// segments, MiB in its aperture segments, MiB of the driver's system
    /// memory for us, MiB of host pipelines' cached blobs (MUD_PSO_SIZES))`,
    /// `objects` `pack_u32x2(objects the ledger notes alive on the card,
    /// allocations of ours the kernel counts in the card's memory segments)`,
    /// `makers` `pack_u16x4(host pipelines made, host list allocators made
    /// new, allocators let go, MiB of descriptor heaps the ledger notes)`.
    VramDriverSplit = 572, "vram_driver_split", ["dxgi", "kernel", "objects", "makers"];
    /// Lane m-mem, once a second while the black box runs: other programs'
    /// use of the card, read cheaply from the kernel's segment counts:
    /// `adapter` the bytes committed in the card's memory segments for every
    /// program (until 2026-12-22, lane fx-mem: the bytes resident, another
    /// count, some 745 MB more where measured), `ours` the bytes of ours
    /// committed there, `others` the difference, `card` `pack_u32x2(the
    /// card's MiB, the sample's µs)`. `aux`: the MiB resident there past the
    /// committed (at most 0x3fff). At the first second and every tenth
    /// after, a note names who holds it, from one query a process: `walk
    /// µs|programs asked|MiB they hold|name MiB;name MiB;name MiB`.
    CardOthers = 573, "card_others", ["adapter", "ours", "others", "card"];
    /// Lane fx-mem (the GPU crate's `memwatch`, design F4's measurement,
    /// 2026-12-22), once a second while the black box runs and the lines
    /// have read the budget: `budgets` `pack_u16x4(MiB of the budget read,
    /// of the floor the lines go by, of the highest budget read, of ours in
    /// use)`, `aim` `pack_u32x2(the aim's MB (MUD_VRAM_AIM_MB; 0: none), the
    /// aim's sweeps in the second)`, `let_go` `pack_u32x2(textures those
    /// sweeps let go, their MiB)`, `again` `pack_u32x2(host copies made
    /// again after a let-go, their MiB)`.
    VramRoom = 574, "vram_room", ["budgets", "aim", "let_go", "again"];
    /// Lane m-rt (the GPU crate's `rt::builds::fence::look`, 2026-12-22),
    /// once a second at a builder call (looked at on the later thread): the
    /// slab leases of structures gone (no structure alive in the store names
    /// them) by holder and age since their structure left the store, MiB in
    /// the bands <1 s, 1-5 s, 5-30 s, 30 s+: `tables` `pack_u16x4` those the
    /// top levels' tables hold, `slots` the view heap slots', `rest` the
    /// rest's (lists' holds: binds until their reset after the bury lag,
    /// builds and copies until run), `other` `pack_u16x4(MiB binds waiting
    /// for their list's fence hold, MiB the slab moves hold, MiB gone with no
    /// end noted (no age), MiB gone in all)`. `aux`: 0. Lane fx-rt: the look
    /// runs with `MUD_LATER` on (or as before lane m-rt), not while one is
    /// queued or running, and less often than once a second where it is
    /// dear ([`EventKind::RtSlotRefresh`]'s `look`).
    RtLeaseAges = 550, "rt_lease_ages", ["tables", "slots", "rest", "other"];
    /// Lane m-rt (the GPU crate's `rt::sparse::bin_classes_tick`), with
    /// [`EventKind::RtLeaseAges`]: the RT recycle bin by what its buffers
    /// were for: `roles` `pack_u16x4(MiB scratch, MiB structures built
    /// (title blocks, slabs made for a build), MiB slabs made for a
    /// compacted copy, MiB rewritten instances)`, `more` `pack_u16x4(MiB
    /// decoded inputs, MiB other, MiB whose last user has run (takeable),
    /// MiB in the bin a second or more)`, `count` `pack_u32x2(entries, KiB in
    /// all)`, `room` `pack_u16x4(the bin's cap MiB (0 off), entries
    /// takeable, MiB of the shared slabs' free room, 0)`. `aux`: 0.
    RtBinClasses = 551, "rt_bin_classes", ["roles", "more", "count", "room"];
    /// Lane m-rt (the GPU crate's `rt::calls::tick`), once a second at a
    /// builder call: the builder's calls on the title's threads since the
    /// last, split into exclusive parts: `total` `pack_u32x2(µs of the calls,
    /// µs recording less the parts inside)`, `parts` `pack_u16x4(waiting for
    /// the list's translation, reading descriptions and sources, the driver's
    /// sizes, buffers made)` in 10 µs, `more` `pack_u16x4(heaps made, waits
    /// for the store's lock, the builds' line, in 10 µs; calls of 4 ms or
    /// more)`, `counts` `pack_u16x4(calls, buffers made, heaps made, lock
    /// waits)`. The rest of `total` is the calls' other time. `aux`: frames.
    /// Lane fx-rt (2026-12-22): "buffers made" in `parts` is the time of
    /// committed and reserved creation, tile mappings sent inside a call
    /// and the residency priority together, each system call alone
    /// ([`EventKind::RtMadeSplit`] splits it); "heaps made" in `more` is
    /// `CreateHeap` alone; "buffers made" in `counts` counts committed
    /// buffers only (reserved ones in the split) and "heaps made" only
    /// heaps made, not refused; reading descriptions includes those kept
    /// for the stream; every builder call ticks (not only build, rehydrate
    /// and copy) and `aux`'s frames are those from the first call to the
    /// last since the event before, a stretch with no calls left out.
    RtTitleCalls = 552, "rt_title_calls", ["total", "parts", "more", "counts"];
    /// Lane m-rt, beside [`EventKind::RtTitleCalls`]: `calls`
    /// `pack_u16x4(prebuild, build, rehydrate, copy calls)`, `more`
    /// `pack_u16x4(block calls, freed calls, structures asked, structures
    /// recorded)`, `time` `pack_u16x4(build, rehydrate, copy, prebuild +
    /// block + freed)` in 10 µs, `made` `pack_u32x2(KiB of buffers made, the
    /// longest call µs)`. `aux`: frames. Lane fx-rt: the KiB are committed
    /// buffers' (memory); reserved buffers' address space is in
    /// [`EventKind::RtMadeSplit`].
    RtCallKinds = 553, "rt_call_kinds", ["calls", "more", "time", "made"];
    /// Lane m-rt, with [`EventKind::RtTitleCalls`]: one builder call of 4 ms
    /// or more (the 16 longest a second): `what` `pack_u16x4(kind: 0
    /// prebuild, 1 build, 2 rehydrate, 3 copy, 4 block, 5 freed; structures
    /// asked, buffers made, heaps made)`, `ms` `pack_u16x4(the call, waiting
    /// for the translation, recording, reading descriptions)` in 10 µs,
    /// `more` `pack_u16x4(sizes, buffers made, heaps made, the store's lock)`
    /// in 10 µs, `done` `pack_u16x4(the builds' line in 10 µs, bottom levels
    /// recorded, top levels recorded, MiB of buffers made)`; a note says it in
    /// words. `aux`: 0 (the note bit). Lane fx-rt: `aux` bit 0 set for a
    /// call recorded on one of our translation threads
    /// (`MUD_RT_BUILDS_IN_STREAM`); buffers made and MiB are committed
    /// buffers only, the buffers-made time as in
    /// [`EventKind::RtTitleCalls`]; [`EventKind::RtSlowMade`] follows each.
    RtSlowCall = 554, "rt_slow_call", ["what", "ms", "more", "done"];
    /// Lane fx-rt (the GPU crate's `rt::calls::tick`, 2026-12-22), beside
    /// [`EventKind::RtTitleCalls`]: the memory the builder's calls made on
    /// the title's threads, by system call, each timed alone: `ms`
    /// `pack_u16x4(CreateCommittedResource, CreateReservedResource,
    /// UpdateTileMappings sent inside a call, SetResidencyPriority)` in
    /// 10 µs, `longest` `pack_u16x4(the longest single committed creation,
    /// reserved creation, send of mappings, CreateHeap)` in 10 µs, `counts`
    /// `pack_u16x4(committed buffers made, reserved buffers made, sends of
    /// mappings, buffers taken from the recycle bin instead)`, `bytes`
    /// `pack_u32x2(KiB of committed buffers (memory), KiB of reserved
    /// buffers (address space, no memory))`. `aux`: frames.
    RtMadeSplit = 555, "rt_made_split", ["ms", "longest", "counts", "bytes"];
    /// Lane fx-rt, after each [`EventKind::RtSlowCall`]: that one call's
    /// memory made by system call, as [`EventKind::RtMadeSplit`]. `aux`:
    /// bit 0 as the slow call's.
    RtSlowMade = 556, "rt_slow_made", ["ms", "longest", "counts", "bytes"];
    /// Lane fx-rt, with [`EventKind::RtTitleCalls`]: the builder's calls
    /// recorded on our translation threads (`MUD_RT_BUILDS_IN_STREAM`: put
    /// in the title list's stream, recorded when the list is translated),
    /// timed there and summed apart, as [`EventKind::RtTitleCalls`]. `aux`:
    /// frames.
    RtStreamCalls = 557, "rt_stream_calls", ["total", "parts", "more", "counts"];
    /// Lane fx-rt, beside [`EventKind::RtStreamCalls`]: the memory those
    /// calls made by system call, as [`EventKind::RtMadeSplit`]. `aux`:
    /// frames.
    RtStreamMade = 558, "rt_stream_made", ["ms", "longest", "counts", "bytes"];
    /// Lane fx-rt (design F2 part 3.1; the GPU crate's
    /// `rt::builds::fence::look`, last of the look after
    /// [`EventKind::RtLeaseAges`] and [`EventKind::RtBinClasses`]): why view
    /// heap slots hold top levels gone. `binds` `pack_u32x2(binds of
    /// programs that read the view heap since the last look (each
    /// refreshes every slot's hold), the longest gap between two of them in
    /// ms, the gap still open counted)`, `slots` `pack_u16x4(slots noted,
    /// slots holding a top level that is not the one alive at its name, of
    /// them those so for 500 ms or more (seen so at an earlier look), MiB
    /// of leases of structures gone those are the first holder of: what
    /// letting them go could free at most)`, `refused` `pack_u32x2(such
    /// binds refused before the slots were looked at (nothing built, a top
    /// level not built yet), holds kept for slots made again meanwhile)`,
    /// `look` `pack_u32x2(the look's time on the later thread in µs, of it
    /// µs taking and holding the store's and the slots' locks)`. `aux`: 0.
    RtSlotRefresh = 559, "rt_slot_refresh", ["binds", "slots", "refused", "look"];
    /// Lane m-card (the GPU crate's `host::costs`, plan item M-3,
    /// 2026-12-22), about once a second while any slab of timed lists'
    /// timestamps is alive (`MUD_CARD_TIMING` 1 or 2, `MUD_SHADER_COSTS`):
    /// `slabs` `pack_u32x2(slabs alive, pairs a list's place holds at the
    /// level asked)`, `kib` KiB all slabs take (query heaps on the card and
    /// read-back buffers in memory), `places` `pack_u32x2(places held by
    /// lists now, the most held since the last)`, `refused` lists refused a
    /// place since the last (past the slabs' cap: not timed). `aux`: frames.
    StampSlabMemory = 530, "stamp_slab_memory", ["slabs", "kib", "places", "refused"];
    /// Lane m-card (the GPU crate's `host::costs::outside`, plan items M-1,
    /// A9-3, M2-6, 2026-12-22), every costs window (two seconds) while the
    /// card is timed: the card's time outside the title's lists by cause, µs
    /// a frame, each field `pack_u32x2` of two causes: `boundary_title`
    /// (list boundaries under 50 µs, empty queue: the title had not called),
    /// `line_unknown` (empty queue: our line taking up and preparing the
    /// list, empty queue: a late call of unknown origin), `wait_resident`
    /// (list in hand: a queue wait of ours, list in hand: new memory made
    /// resident, the paging fence), `unnamed_unnoted` (list in hand: not
    /// named, call not noted). `aux`: frames (bits 0-13), bit 14: our menu
    /// was open in the window.
    ///
    /// Lane fx-card (the same day, after the lane's review) changed what
    /// the fields mean: a wait of ours or the paging fence counts only when
    /// its fence was given between the two lists' calls (call order) and
    /// seen still pending after the list before had ended (before: any wait
    /// enqueued, and any memory made resident within 5 ms on the card's
    /// clock); a late call with only our line's take-up known is split at
    /// it (before the take-up "unknown origin", after it "our line"); gaps
    /// in which a timed list ran that was read in another window, and gaps
    /// of 5 ms or more before a list whose call was not noted, are no
    /// longer in any field (`card_outside_parts` has them); at level 2 the
    /// gap before a list's "copied out" pair is the probe's own and in no
    /// field either; the frames are the timed ones (not those `MUD_AB` ran
    /// at level 0).
    CardOutside = 531, "card_outside", ["boundary_title", "line_unknown", "wait_resident", "unnamed_unnoted"];
    /// Lane m-card, with `card_outside` (531): `long_us` µs a frame of it in
    /// gaps of 5 ms or more (kept with their cause; before they were left
    /// out), `long_x100` such gaps ×100 a frame, `boundaries_x10` list
    /// boundaries ×10 a frame, `level` the timing level (1 per pass, 2 per
    /// draw). `aux`: frames (bits 0-13), bit 14: our menu was open.
    CardOutsideMore = 532, "card_outside_more", ["long_us", "long_x100", "boundaries_x10", "level"];
    /// Lane fx-card (2026-12-22), with `card_outside` (531), what a window
    /// knows beside its eight causes, a frame: `untimed_holes`
    /// `pack_u32x2(µs with the list in hand where only untimed lists ran:
    /// ours at level 1, the title's with no timed pass, a ninth cause; µs
    /// in gaps not counted: a timed list read in another window ran there,
    /// or a gap of 5 ms or more that could not be checked)`, `probe`
    /// `pack_u32x2(µs of the probe's own, the lists' end copies of their
    /// timestamps, ResolveQueryData; such copies ×10)`, `resolve`
    /// `pack_u32x2(a copy's mean in ns, copies measured in the window)`,
    /// `refused_flags` `pack_u32x2(lists refused a place for their
    /// timestamps in the window, so not timed; flags | gaps not counted
    /// ×100 << 8)`. Flags: bit 0 the probe's own is among the causes (level
    /// 1: estimated from one list in 16 measured; clear at level 2: measured
    /// at every list and in no cause), bit 1 our menu was open. `aux` as
    /// `card_outside`.
    CardOutsideParts = 533, "card_outside_parts", ["untimed_holes", "probe", "resolve", "refused_flags"];
    /// Lane fx-card, with `card_outside` (531), µs a frame: `title` the
    /// title's timed card time, `ours` ours timed, `in_lists` the untimed
    /// time inside lists (between their timed commands), `outside` the
    /// time outside the lists (the sum of its causes). On one queue these
    /// lie end to end: with what was not counted they add up to the frame.
    /// `aux` as `card_outside`.
    CardOutsideSum = 534, "card_outside_sum", ["title", "ours", "in_lists", "outside"];
    /// Lane fx-card (design C12, B2), when `MUD_AB` flips `MUD_CARD_TIMING`
    /// at a present: `level` the level from here on (0 or 1), `was` the
    /// level before, `phase` the A/B's phase word, `frame` the frame.
    /// `aux`: 0.
    CardTimingLevel = 535, "card_timing_level", ["level", "was", "phase", "frame"];
    /// Lane b-fix2 (the GPU crate's `bbfix2`, 2026-12-22), about once a
    /// second when packed index buffers (format 53) were sized for host ray
    /// tracing (`rt::inputs::packed_len`, which now reads all their block
    /// records and sizes an empty one as empty): `last`
    /// `pack_u32x2(sized since the last, of them with no records and no
    /// triangles)`, `last_big` `pack_u32x2(of them with more than 4096
    /// records, whose records could not be read)`, `total`
    /// `pack_u32x2(sized since the start, more than 4096 records)`,
    /// `total_odd` `pack_u32x2(empty since the start, unreadable)`. `aux`:
    /// frames. Since lane fx-fix2 (2026-12-22) a buffer is counted when
    /// its records are read of title memory, once a build: with
    /// `MUD_RT_BUILDS_IN_STREAM` the recording is answered from the call's
    /// snapshot and no longer counts it again (every count was doubled).
    PackedLenRecords = 590, "packed_len_records", ["last", "last_big", "total", "total_odd"];
    /// Lane b-fix2 (the GPU crate's `bbfix2`, from
    /// `mudskipper_pipeline::stats`, 2026-12-22), about once a second when
    /// the disk shader cache was used: `last` `pack_u32x2(hits, misses
    /// (translations))` since the last, `last_fix` `pack_u32x2(repairs
    /// (empty or truncated entries translated again and rewritten), misses
    /// served by waiting for another thread's translation of the key)`
    /// since the last, `total` and `total_fix` the same since the start.
    /// `aux`: frames. Since lane fx-fix2 (2026-12-22) hits are the lookups
    /// served at their first read only: the waited ones are no longer in
    /// them too (lookups = hits + misses + waited).
    ShaderCacheDisk = 591, "shader_cache_disk", ["last", "last_fix", "total", "total_fix"];
    /// Lane fx-fix2 (the GPU crate's `bbfix2`, from
    /// `mudskipper_pipeline::stats`, 2026-12-22), about once a second when
    /// the disk shader cache published or failed to: `last`
    /// `pack_u32x2(entries flushed to the disk on the cache's flushing
    /// thread, the µs those flushes took there)` since the last, `last_odd`
    /// `pack_u32x2(translations served from memory because their entry
    /// could not be written or published, entries of an earlier translator
    /// replaced under the key's lock)` since the last, `total` and
    /// `total_odd` the same since the start. `aux`: frames.
    ShaderCachePublish = 595, "shader_cache_publish", ["last", "last_odd", "total", "total_odd"];
    /// Lane b-fix2 (the GPU crate's `bbfix2` and `range_lock`,
    /// `MUD_RANGE_LOCK`, 2026-12-22), about once a second when the title's
    /// range allocator's slot ensure ran under its lock, and once when the
    /// fix was placed: `last` `pack_u32x2(slot ensures, of them that met
    /// another inside: the race the lock closes)` since the last, `total`
    /// the same since the start, `placed` bits (1 the slot ensure's detour,
    /// 2 the free-node check's patch, 4 the runner looked), `geometry`
    /// `pack_u16x4(the node capacity's low 16 bits, the watermark, head A,
    /// head B)` as read at the first slot ensure. `aux`: frames.
    RangeLock = 592, "range_lock", ["last", "total", "placed", "geometry"];
    /// Lane fx-fix2 (design F3's measurement part, the GPU crate's
    /// `host::churn`, 2026-12-22), about once a second while host lists,
    /// their command allocators or their budget words were made, reset or
    /// let go; counts since the last: `cycles` `pack_u32x2(allocators given
    /// back to the pool (reset then), taken from it)`, `resets`
    /// `pack_u32x2(resets at the take of an allocator just taken or made:
    /// its second with nothing recorded between; of one the list already
    /// held)`, `made` `pack_u16x4(allocators made (at a take and with a new
    /// host list), let go past the pool's cap, host lists made, budget
    /// words made)`, `dropped` `pack_u16x4(landed host lists dropped
    /// because they did not run, because the idle pool held its most
    /// lists, its most bytes; budget words freed with their list)`. `aux`:
    /// game frames.
    AllocChurn = 594, "alloc_churn", ["cycles", "resets", "made", "dropped"];
    /// Lane fx-fix2, with `alloc_churn` (594): the link to the card's
    /// spikes (event 400), game frames since the last: `with`
    /// `pack_u32x2(frames with a host list, allocator or budget buffer
    /// newly made in them or the three before, of them card spikes)`,
    /// `without` `pack_u32x2(frames without, of them card spikes)`,
    /// `made_in` `pack_u32x2(made in the spike frames' four-frame windows,
    /// in all frames')`. `aux`: game frames.
    AllocChurnLink = 596, "alloc_churn_link", ["with", "without", "made_in", "spare"];
    /// Lane r-rtheap (the GPU crate's `rt::heap_pieces::tick`, with the
    /// builder calls' tick, 2026-12-22), about once a second where anything
    /// moved or `MUD_RT_HEAP_PIECES` is on; since the last: `calls`
    /// `pack_u32x2(builder calls on the title's threads that made a kernel
    /// allocation (a committed buffer or a heap), of them 4 ms or more)`,
    /// `slow` `pack_u32x2(all builder calls of 4 ms or more there, whole
    /// buffers placed in heaps that stay inside them)`, `pieces`
    /// `pack_u32x2(pieces taken, given back)`, `heaps` `pack_u16x4(MiB of
    /// the structures' heaps alive, MiB of the other heaps', MiB of pieces
    /// taken now, heaps made * 256 + heaps let go)`. `aux`: frames | 0x4000
    /// with the switch on.
    RtHeapPieces = 621, "rt_heap_pieces", ["calls", "slow", "pieces", "heaps"];
    /// Lane r-rtheap, with `rt_heap_pieces` (621): since the start,
    /// `pieces` `pack_u32x2(taken, given back)`, `committed`
    /// `pack_u32x2(asked past 32 MiB, not placed (no heap, placing
    /// failed))`, `heaps` `pack_u32x2(made, let go)`, `place`
    /// `pack_u32x2(µs of CreatePlacedResource since the last, 0)`. `aux`: as
    /// 621.
    RtHeapPiecesRun = 622, "rt_heap_pieces_run", ["pieces", "committed", "heaps", "place"];
    /// Lane r-rtheap (the GPU crate's `rt::memo::tick`, 2026-12-22), about
    /// once a second where the driver's structure sizes were asked: `last`
    /// `pack_u32x2(answered from the memo, asked of the driver)` since the
    /// last, `total` the same since the start, `held`
    /// `pack_u32x2(shapes kept, evicted since the start)`, `time`
    /// `pack_u32x2(µs of the driver's answers since the last, inputs that
    /// could not be keyed since the start)`. With `MUD_RT_PREBUILD_MEMO`
    /// off nothing is answered from the memo and nothing counted. `aux`:
    /// frames | 0x4000 with the switch on.
    RtPrebuildMemo = 623, "rt_prebuild_memo", ["last", "total", "held", "time"];
    /// Lane r-gpu (the GPU crate's `bbrgpu` from `sampler::census`,
    /// 2026-12-22), about once a second when samplers were made: `console`
    /// `pack_u32x2(console samplers made from their descriptions, of them
    /// one-tap anisotropic point: both filters anisotropic point, anisotropy
    /// 1, which MUD_SAMPLER_POINT_1X keeps point)`, `statics`
    /// `pack_u32x2(static samplers of pipelines made, of them filter 0x54)`,
    /// `filters` `pack_u16x4(point, linear, anisotropic, comparison/minimum/
    /// maximum)` per mille of the console samplers, `bias`
    /// `pack_u16x4(bias below 0, above 0 per mille, the most anisotropy
    /// given, 0)`. Totals since the start. `aux`: 1 MUD_SAMPLER_POINT_1X on.
    SamplerCensus = 612, "sampler_census", ["console", "statics", "filters", "bias"];
    /// Lane r-gpu (`bbrgpu`, MUD_D16_BIAS), at the first look of the run
    /// and when more were scaled: `scaled` title pipelines whose depth bias
    /// was scaled x256 for 16-bit depth hosted as 24-bit, since the start
    /// (made or taken from the known record); `since` since the last.
    /// `aux`: 1 MUD_D16_BIAS on.
    D16Bias = 613, "d16_bias", ["scaled", "since", "spare", "spare2"];
    /// Lane r-gpu (`bbrgpu`), once a run: device-removed data as
    /// MUD_D3D12_DRED asked (now in every build): `mode` 0 off, 1 faults, 2
    /// light (breadcrumbs, no markers), 3 full (markers, diagnostics
    /// builds); `diagnostics` 1 a diagnostics build; `pipelines` 1 the lists
    /// keep the names of the pipelines they bind. `aux`: the mode.
    DredMode = 614, "dred_mode", ["mode", "diagnostics", "pipelines", "spare"];
    /// Lane r-gpu (`vram::giveback`, MUD_COMMIT_GIVE_BACK), at each heap or
    /// buffer the system refused for want of memory: `asked` its bytes,
    /// `given` bytes the give-back pass let go, `made` 1 made at the one
    /// retry, `on` 1 the switch on (off: no pass, no retry). `aux`: the
    /// maker (1 texture block, 2 buffer block, 3 upload, 4 read-back, 5
    /// shared, 6 card memory the CPU maps, 7 card memory shaders write).
    CommitGiveBack = 615, "commit_give_back", ["asked", "given", "made", "on"];
    /// Lane r-gpu (`bbrgpu`), at the first look of the run and when the
    /// give-back's refusals change: `switches` bits (1
    /// MUD_SAMPLER_POINT_1X, 2 MUD_D16_BIAS, 4 MUD_COMMIT_GIVE_BACK),
    /// `dred` the device-removed data's mode, `give_back`
    /// `pack_u32x2(refused, made at the retry)`, `again`
    /// `pack_u32x2(refused again, MB given back)` since the start. `aux`: 0.
    RGpuState = 616, "r_gpu_state", ["switches", "dred", "give_back", "again"];
    /// Lane r-xlate (the GPU crate's `bbxlate`, from
    /// `mudskipper_shader::emit::program_rule_counts`, 2026-12-22): the
    /// translator's per-program rules, once at the run's first frame and
    /// again whenever one of their programs is first used: `on` the rules'
    /// switches (bit 0 `MUD_SWIZZLE_EXEC`, 1 `MUD_WATER_RESOLVE_RAYID`, 2
    /// `MUD_DECAL_FINITE`, 3 `MUD_WATER_TV_SEED`, 4
    /// `MUD_TILE_BALANCE_CLAMP`) with the translator's version in bits
    /// 32-63, `seen` `pack_u16x4(programs of rules 0..3 used this run,
    /// translated or served from the cache)`, `seen_more` `pack_u16x4(of rule
    /// 4, 0, 0, 0)`, `owned` `pack_u16x4(the programs each of rules 0..3
    /// has: 1, 1, 2, 3)`. `aux`: frames.
    XlateRules = 600, "xlate_rules", ["on", "seen", "seen_more", "owned"];
    /// Lane r-xlate (`bbxlate`), about once a second when translations of a
    /// rule's programs were made with the rule on (since the start; a warm
    /// shader cache makes none): `translated` `pack_u16x4(per rule 0..3)`,
    /// `changed` `pack_u16x4(of them the ones the rule changed, per rule
    /// 0..3)`, `sites` `pack_u16x4(code places changed, per rule 0..3)`,
    /// `tile` `pack_u16x4(rule 4: translated, changed, places, 0)`. `aux`:
    /// frames.
    XlateRulesMade = 601, "xlate_rules_made", ["translated", "changed", "sites", "tile"];
    /// Lane r-xlate (`bbxlate`), when the water resolve's ray-id guard
    /// (`MUD_WATER_RESOLVE_RAYID`) ran in a translation: `kept`
    /// `pack_u32x2(translations with all ten fallback loads guarded,
    /// translations where it found other than ten and refused itself (the
    /// program translated again without it))`, `found` the loads the last
    /// translation found, `expected` 10. `aux`: frames.
    XlateWaterRayid = 602, "xlate_water_rayid", ["kept", "found", "expected", "spare"];
    /// Lane m-title (the GPU crate's `titlecrit`, 2026-12-22; always on
    /// where the build's table knows the render phases' call): the title's
    /// render phases, timed at the call its workers run each through, a
    /// second at a time (`aux`: frames that ran phases) and at each hitch of
    /// the F2 recording (`aux` 0x2000 | the hitch's cause). Each frame the
    /// thread longest ON THE PROCESSOR in phases is the critical one.
    /// `runs` `pack_u32x2(phases run, µs of all threads in phases)`, `crit`
    /// `pack_u32x2(µs of the critical threads in phases, µs of the worst
    /// frame's)`, `top` `pack_u16x4(id, 10 µs a frame on the critical
    /// thread, id, 10 µs)` of its two longest phases (id 0xFFFF: none),
    /// `more` `pack_u16x4(the third's id, its 10 µs, the worst frame's
    /// longest phase's id, its 10 µs)`. Phase ids from 127 up are counted
    /// as 127.
    ///
    /// Lane fx-title (2026-12-22), where an event 544 follows it: every time
    /// here is time on the processor (the thread's cycles), not by the
    /// clock, and the phases the render thread runs itself (inline) are in
    /// it. `aux` bit 0x4000 (events 540-545): the second had a frame of
    /// loading or of our menu, or the hitch was in one; the detectors leave
    /// those out.
    TitlePhases = 540, "title_phases", ["runs", "crit", "top", "more"];
    /// Lane m-title (`titlecrit`, while F2 records): the busiest title
    /// thread's time on the processor by whose code it ran, a second's sums
    /// (`aux`: frames) or a hitch's frame (`aux` 0x2000 | cause). `on`
    /// `pack_u32x2(µs on the processor, µs of it in render phases)`, `ours`
    /// `pack_u32x2(µs in our calls but the waits, µs in the pager's
    /// hand-outs and give-backs)`, `faults` `pack_u32x2(µs in our guards'
    /// handler on the title's faults, µs spinning at its fences)`, `kernel`
    /// `pack_u32x2(µs in the kernel, µs on the processor of the frames whose
    /// kernel time was read)`. Our parts are wall time.
    ///
    /// Lane fx-title (2026-12-22), where an event 545 follows it: the parts
    /// are time ON THE PROCESSOR (the thread's cycles inside each call,
    /// pager call and fault: a wait inside one is not in it); `ours`' first
    /// half is all our counted calls, the waits among them (the present,
    /// frame events, asynchronous work) by their time on the processor too.
    /// The kernel's µs overlap the other parts: never take them off again.
    TitleSplit = 541, "title_split", ["on", "ours", "faults", "kernel"];
    /// Lane m-title (`titlecrit`, always): Anti-Lag 2's per-frame hold of
    /// the title's input thread and our holds there (`MUD_FRAME_LATENCY`,
    /// `MUD_INPUT_LATE`, `MUD_INPUT_SLACK`), a second's (`aux`: frames) or a
    /// hitch's frame (`aux` 0x2000 | cause). `holds` `pack_u32x2(holds, µs
    /// held)`, `most` `pack_u32x2(µs of the longest, holds of 1 ms or
    /// more)`, `ours` `pack_u32x2(µs of our holds, µs of the longest)`,
    /// `paused` `pack_u32x2(frames paused for frame generation, 1 with Anti-Lag
    /// 2 on)`.
    Al2Hold = 542, "al2_hold", ["holds", "most", "ours", "paused"];
    /// Lane m-title (`titlecrit`, always): the HLE pager's locks, a second's
    /// (`aux`: frames) or a hitch's frame (`aux` 0x2000 | cause). `takes`
    /// `pack_u32x2(takes of the title's pager lock, µs waited for it)`,
    /// `held` `pack_u32x2(µs held, µs of the longest hold)`, `state`
    /// `pack_u32x2(µs of the longest wait for the title's lock, µs waited for
    /// the pager's state lock)`, `map` `pack_u32x2(µs waited for the
    /// mapping's write lock in commits and decommits, µs of the longest such
    /// or state wait)`.
    PagerLock = 543, "pager_lock", ["takes", "held", "state", "map"];
    /// Lane fx-title (`titlecrit`, 2026-12-22): event 540's second half,
    /// sent right after it in the same frame with the same `aux`. `wall`
    /// `pack_u32x2(µs by the clock of the critical threads in phases, of all
    /// threads)`: over 540's µs on the processor it is time waiting inside
    /// phases or put aside. `inline` `pack_u32x2(µs on the processor of the
    /// phases the render thread ran itself, how many)`. `chain`
    /// `pack_u32x2(µs of the render thread's chain: its inline phases, then
    /// the longest worker's phases; µs of the worst frame's)`: a lower bound
    /// of its frame in the phases' runner. `crit` `pack_u32x2(frames whose
    /// critical thread ran phases inline: the render thread, 0)`.
    TitlePhasesMore = 544, "title_phases_more", ["wall", "inline", "chain", "crit"];
    /// Lane fx-title (`titlecrit`, while F2 records; design E5): event 541's
    /// second half, sent right after it in the same frame with the same
    /// `aux`. `fence` `pack_u32x2(µs on the processor inside the busiest's
    /// GPU fence waits: sleeps shorter than 5 µs and what our own wait spun;
    /// how many)`: with 541's spin, slack: the thread waiting for the card,
    /// neither our work nor the title's own. `counts` `pack_u32x2(our
    /// counted calls but the waits, faults of the title's code)`, `pager`
    /// `pack_u32x2(pager calls, µs of the title's own work in the frame that
    /// had the most)`, `blocked` `pack_u32x2(µs by the clock inside our
    /// calls but the waits, the pager and the faults, less on the processor
    /// there: blocked, not taken from the title; µs on the processor of the
    /// calls that are waits, which 541's calls include)`. The title's own =
    /// on - calls - pager - faults - spin - the fence's µs here.
    TitleSplitMore = 545, "title_split_more", ["fence", "counts", "pager", "blocked"];
    /// Lane m-line (the GPU crate's `linesites`, 2026-12-22), about once a
    /// second: one of the (at most 8) places our line's thread waited
    /// longest at in the window, named: a lock (its name and where it was
    /// taken) or its helpers (what it waited for and where). `waits`
    /// `pack_u32x2(waits, kind: 1 a lock, 2 helpers)`, `us` µs waited there
    /// in all, `longest_us` the longest wait, `spike_us` µs of them in game
    /// frames of 25 ms or more. Lane fx-line: only the waits of game frames
    /// (not loading, our menu shut), and only where the line really waited.
    /// `aux`: frames. Text: the place.
    LineWaitSite = 560, "line_wait_site", ["waits", "us", "longest_us", "spike_us"];
    /// Lane m-line (`linesites`): a game frame of 25 ms or more (at most 8 a
    /// second), the line's work in it by part: `frame_line`
    /// `pack_u32x2(frame µs, the line's work µs)`, `before_asking`
    /// `pack_u32x2(µs before the preparing's clock: steps on the card
    /// planned, flights waited for, the heaps' records begun; µs asking the
    /// write watch)`, `steps_after` `pack_u32x2(µs of the lists' steps, µs
    /// after them: snapshots, copies in the card's memory, the heaps'
    /// records waited for, sending)`, `waits` `pack_u16x4(refresh flushes'
    /// wall, waits at named locks, waits for named helpers, the frame's
    /// longest-waited place; each in 0.1 ms)`. Text: that place.
    LineSpikeSplit = 561, "line_spike_split", ["frame_line", "before_asking", "steps_after", "waits"];
    /// Lane m-line (`linesites`), about once a second, waits or none (lane
    /// fx-line: its frames are what the report's "a frame" divides by):
    /// `named_us` `pack_u32x2(µs at named locks, µs for named helpers)`
    /// timed on the line in game frames, `sampled_us` `pack_u32x2(µs the
    /// sampler (MUD_LINE_WAITS) found the line waiting for locks, for
    /// helpers)` (0 without it), `sampled_named_us` the same `pack_u32x2`
    /// of those looks made while the line stood at a named place, `spikes`
    /// `pack_u16x4(game frames of 25 ms or more, of them sent as
    /// line_spike_split, the window's game frames, 1)` (before fx-line:
    /// `pack_u32x2(spikes, sent)`, the top 16 bits 0). A game frame: not
    /// loading, our menu shut. `aux`: the window's frames, all of them.
    LineWaitNamed = 562, "line_wait_named", ["named_us", "sampled_us", "sampled_named_us", "spikes"];
    /// Lane m-line (the GPU crate's `cardcache`), about once a second with
    /// the card cache's looks or returns: `looks_us`
    /// `pack_u16x4(looks' time on the line, on the kept threads, on other
    /// threads, the returns' first fills' time; each in 10 µs)`, `calls`
    /// `pack_u16x4(looks on the line, on the kept threads, on other
    /// threads, returns)`, `kib` `pack_u32x2(KiB the looks read on the line,
    /// elsewhere)`, `returns` `pack_u32x2(KiB of the returns, returns whose
    /// first fill was on the line)`. A return: a new copy first filled with
    /// the levels a copy the store dropped held; its first fill's time is
    /// that of the first refresh that read, by phase (read, digests,
    /// detile), without its waits (lane fx-line). `aux`: frames.
    CardCacheThreads = 563, "card_cache_threads", ["looks_us", "calls", "kib", "returns"];
    /// Lane m-line (`cardcache`, `MUD_CACHE_PROBE`), about once a second
    /// with probes made: `probes` `pack_u32x2(probe digests made, kept
    /// copies they ruled out)`, `probe_bytes` the bytes they read,
    /// `skipped_bytes` the bytes the whole reads they spared would have
    /// read, `us_full` `pack_u32x2(their µs, whole digests still made)`.
    /// `aux`: frames, 0x4000 ([`AUX_SWITCH`]) with the switch on.
    CardCacheProbe = 564, "card_cache_probe", ["probes", "probe_bytes", "skipped_bytes", "us_full"];
    /// Lane m-line (the GPU crate's `texture` refreshes), about once a
    /// second, one for each kind of thread and memory with refreshes: their
    /// time by phase. `refreshes` `pack_u32x2(refreshes that read, their
    /// wall µs)`, `read_us` reading title memory, `hash_us` digests,
    /// `detile_us` detiling (with the digests taken beside it). The rest of
    /// the wall is waits (the texture's lock, the write watch, title memory
    /// held still) and bookkeeping. `aux`: bits 0-1 the threads (0 the line,
    /// 1 the kept threads, 2 others), bit 2 the arena's memory, bits 3-13
    /// frames.
    RefreshSplit = 565, "refresh_split", ["refreshes", "read_us", "hash_us", "detile_us"];
    /// Lane fx-line (the GPU crate's `queue::behind`'s `joinjob`,
    /// 2026-12-22): a joined job of our line of 8 ms or more (at most 8 a
    /// second). `wall_cpu` `pack_u32x2(its µs, µs of them on the
    /// processor)`, `parts_lists_depth` `pack_u16x4(parts joined, lists,
    /// submissions of ours on the card at its start, at its end)`,
    /// `weight_shadow` `pack_u32x2(its weight, whole: steps' copies and
    /// their bytes in 64 KiB; the shadow caps' mask: bit 0, 1, 2 where a
    /// cap at weight 512, 1024, 2048 would have cut it before a later
    /// part)`, `split` `pack_u16x4(the write watch's asking, the lists'
    /// steps, the line's named waits in it; each in 10 µs; 0)`.
    JoinJobLong = 566, "join_job_long", ["wall_cpu", "parts_lists_depth", "weight_shadow", "split"];
    /// Lane fx-line (the GPU crate's `host::linebudget`), with each
    /// frame-rate line: our line's budget over the stretch, microseconds
    /// as pairs (`pack_u32x2`). `work_prepared` (the submissions' work on
    /// the line's thread; the submitting clock's part of it),
    /// `choosing_settles` (the thread choosing its next entry; the
    /// settles' waits for the card), `card_idle` (the card with nothing of
    /// ours queued; of that while the submitting thread worked: idle
    /// behind us), `stands_gap` (the thread's stands at lists being
    /// translated; the mean µs from a submission ready to its turn).
    /// `aux`: frames, 0x4000 ([`AUX_SWITCH`]) while a switch of `MUD_AB`
    /// is on.
    LineBudget = 567, "line_budget", ["work_prepared", "choosing_settles", "card_idle", "stands_gap"];
    /// Lane fx-line (`host::linebudget`), with the early preparing's log
    /// line while `MUD_SUBMIT_PREP` is on or named in `MUD_AB`: its
    /// counters over the stretch as pairs (`pack_u32x2`): `queued_done`,
    /// `copies_held` (early copies made; copies held for a flight),
    /// `check_pages_diffs` (the check's pages; its differences),
    /// `reads_changed_compared` (read ranges whose bytes changed after the
    /// early asking; ranges compared). `aux`: bits 0-11 frames, bits 12-14
    /// the mode (0 off, 1 plan, 2 check, 3 ask, 4 full).
    SubmitPrep = 568, "submit_prep", ["queued_done", "copies_held", "check_pages_diffs", "reads_changed_compared"];
    /// Lane b-fix1 (the GPU crate's `frame::wakes::tick`, 2026-12-22), with
    /// the host's stats line, about once a second while the title's frame
    /// waits sleep (the frame cap, `MUD_FRAME_INTERVAL_MS`): what the sleeps
    /// to the clock's tick really took against what they wanted. `waits`
    /// `pack_u32x2(sleeping waits since the last, of them woken 0.5 ms late or
    /// more)`, `slept` `pack_u32x2(microseconds wanted, microseconds really
    /// slept)`, `late` `pack_u32x2(microseconds late summed, waits woken 1 ms
    /// late or more)`, `most` `pack_u32x2(the latest wake in microseconds,
    /// the clock's interval in microseconds)`. `aux`: frames (at most 0x1fff), 0x4000
    /// ([`AUX_SWITCH`]) with the spin at the end (`MUD_FRAME_TIMER=1`) as
    /// it stood for each of the waits summed, 0x2000 for the waits that are
    /// not the frame cap's (for another frame event than the origin, or
    /// slept to their own time-out: polls), which have events of their own
    /// since the review of 2026-12-22 (one event a second for each of the
    /// four ways with waits; summed together before).
    FrameWakes = 580, "frame_wakes", ["waits", "slept", "late", "most"];
    /// Lane b-fix1 (the GPU crate's `bbevents::class_short`, 2026-12-22): a
    /// translation made in this run lowered `v_cmp_class` tests (cache hits
    /// make none). `hash` the program's hash (its first 16 hex digits),
    /// `short` the tests of a constant mask lowered to one to three integer
    /// operations, `generic` `(tests of a constant mask left to the generic
    /// classifier) | (tests of a mask in a register) << 32`, `stage` 1
    /// compute, 2 pixel, 3 vertex, 4 mesh, 0 other. The note: the full hash.
    ClassShort = 581, "class_short", ["hash", "short", "generic", "stage"];
    /// Lane fx-fix1 (the GPU crate's `commit::churn::tick`, 2026-12-22, for
    /// the lift of the RAM aim, `MUD_RAM_AIM_MB`), once a second on the
    /// sweep's thread, under the aim and with it off too: `measure`
    /// `pack_u32x2(the measure in MB: the private commit less the card's own
    /// memory and F2's pictures, the aim in MB or 0 with it off)`, `room`
    /// `pack_u32x2(the PC's free physical memory MB, the commit left MB)`,
    /// `shared` `pack_u32x2(MB of the PC's memory shared with the card in
    /// use by us, the system's budget for it MB)`, `collects`
    /// `pack_u32x2(microseconds of mimalloc's collects by the aim since the
    /// last, KB they gave back)`. An unknown is 0xFFFF_FFFF. `aux`: the
    /// aim's level 0-3 (0 under it), 4 with the aim on; the three events
    /// below carry the same `aux`.
    RamAim = 582, "ram_aim", ["measure", "room", "shared", "collects"];
    /// The same lane and tick (`shadow::bounce`), in a second with windows
    /// of title memory let go, by why: `ram_aim` `pack_u32x2(windows the RAM
    /// aim alone let go, their KB)` (idle for less than the windows' rule's
    /// time and than free memory asks, or over the PC's cap only as the aim
    /// lowers it), `vram_aim` `pack_u32x2(windows the rule let go while the
    /// card was over its aim, their KB)` (no pause, more a turn), `others`
    /// `pack_u32x2(the others, their KB)` (the rule, the PC's cap, the sweep
    /// by free memory, the title's unmapping).
    WindowsLetGo = 583, "windows_let_go", ["ram_aim", "vram_aim", "others", ""];
    /// The same lane and tick, in a second with windows made again within
    /// 10 s of their going: `made` `pack_u32x2(windows made again, their
    /// KB)`, `us` `pack_u32x2(microseconds their making took on the asking
    /// threads, the longest)`, `aims` `pack_u32x2(of them gone for the RAM
    /// aim, for the card's aim)`, `others` those gone for another cause.
    WindowBounce = 584, "window_bounce", ["made", "us", "aims", "others"];
    /// The same lane and tick (`pool`'s staging blocks), in a second with
    /// staging blocks made or the staging held (over the RAM aim and its
    /// cap: 2 ready blocks kept instead of 8, the rest let go and made
    /// again): `made` `pack_u32x2(blocks made by the stage ripener on its
    /// own thread, by takers on theirs)`, `taker_us` the microseconds the
    /// takers' took (only these are on a frame's threads), `held`
    /// `pack_u32x2(1 while held, MB of staging blocks now)`.
    StagingMade = 585, "staging_made", ["made", "taker_us", "held", ""];
    /// `state` 0 not asked, 1 placed, 2 left out (bytes differ), 3 failed; `at` the image
    /// offset, `compared` and `written` its byte counts. `aux`: frames.
    HairTileShadows = 603, "hair_tile_shadows", ["state", "at", "compared", "written"];
    /// Lane r-title (`titleguards`): the title's parallel-for batch pool
    /// (`MUD_JOBPOOL_SCALE`), read once a frame, told when it changed, at
    /// any frame with every context taken, else every ten seconds.
    /// `counts` `pack_u32x2(the count the title's config gives, the count
    /// made)`, `now` `pack_u32x2(peak in use, frames with every context
    /// taken)` since the last, `total` the same since the start, `state` 1
    /// scaled, 2 left out, 3 off, 4 failed, `| scale << 8`. `aux`: frames.
    JobPool = 604, "job_pool", ["counts", "now", "total", "state"];
    /// Lane r-title (`titleguards`), when it changed: the record pools
    /// grown at boot (`MUD_RECORD_POOL`). `placed` bits (1 detours placed,
    /// 2 slabs grown, 4 48-byte pool grown, 8 32-byte pool grown, 16 left
    /// out, 32 off, 64 a detour failed (all taken back), 128 the grown
    /// slabs could not be allocated (the title's sizes again)), `record48`
    /// and `record32` `pack_u32x2(count before, after)`, `slabs_mib`
    /// `pack_u16x4(R3 before, after, R4 before, after)`. `aux`: frames.
    RecordPools = 605, "record_pools", ["placed", "record48", "record32", "slabs_mib"];
    /// Lane r-title (`titleguards`), when it changed: a full pool's take
    /// returning empty instead of trapping (`MUD_POOL_FULL_RETURN`).
    /// `state` 1 the trap turned and the take counted, 2 the trap turned
    /// only, 3 left out, 4 off; `empty` `pack_u32x2(empty takes since the
    /// last, since the start)`, `why` `pack_u32x2(of a full pool, of one
    /// never made)` since the start, `last` `pack_u32x2(the pool's count,
    /// in use)` at the last. Each empty take is a trap (a crash) the guard
    /// kept away. `aux`: frames.
    PoolFull = 606, "pool_full", ["state", "empty", "why", "last"];
    /// Lane r-title (`titleguards`), once a run: the write-combined heap's
    /// size and the alias pool's pages given to the title
    /// (`MUD_TITLE_CAPACITY=1`). `placed` bits (1 the heap, 2 the alias
    /// pool, 16 left out in part or whole, 32 off), `wc` `pack_u32x2(rows
    /// placed, rows)`, `alias` `pack_u16x4(counts placed, counts, page
    /// table uses moved, uses)`, `sizes` `pack_u32x2(heap MiB, alias
    /// pages)`. `aux`: frames.
    TitleCapacities = 607, "title_capacities", ["placed", "wc", "alias", "sizes"];
    /// Lane r-tools (the app's build stamp, once at the start, 2026-12-22):
    /// `flags` the CPU level and build bits (`stamps::build`: 1
    /// x86-64-v3, 2 AVX2, 4 FMA, 8 BMI2, 16 fat LTO, 32 thin LTO, 64 PGO,
    /// 128 PGO instrumented, 256 debug assertions), `commit` the commit's
    /// first 12 hex digits as a number (0 unknown), `system`
    /// `stamps::system_word` (VBS, HVCI, Power Saver: 0 unknown, 1 off, 2
    /// on, two bits each), `version` `pack_u16x4(major, minor, patch, 0)`.
    /// Text: the Cargo profile. Note: the log line.
    BuildStamp = 625, "build_stamp", ["flags", "commit", "system", "version"];
    /// Lane r-tools (the HLE crate's `picture_state`, at the first look and
    /// on every change, looks every 2 s): the title's RT picture state.
    /// `levels` a byte each (`stamps::RT_LEVELS`, 0xFF not read),
    /// `verdict` `stamps::rt_verdict_word` (bits 1 read, 2 tuned, 4
    /// raised, 8 levels read; the stock check's groups that differ at bit
    /// 8; GI tier at bit 32, SR_UPSCALE at 40, why at 48: 1 first, 2
    /// change), `reflect` denoise, spatial passes, caps (a byte each), ramp
    /// x100, min blend x10000 (16 bits each), `trace` the four trace
    /// distances in decimetres. Text: the RT replacement set. Note: the
    /// line.
    RtState = 626, "rt_state", ["levels", "verdict", "reflect", "trace"];
    /// Lane r-tools, with each `rt_state` (626): the GI and local-shadow
    /// tuning globals (`stamps::rt_tuning_payload`): `screen`
    /// `pack_u16x4(screen hysteresis x10000, screen weight x100,
    /// iterations, batch)`, `cache` the cache hysteresis x10000 three
    /// times, `alpha` `pack_u16x4(min alpha x10000 twice, High row SSR
    /// steps, High row probe atlas)`, `ls` the local shadows x10000 three
    /// times.
    RtTuning = 627, "rt_tuning", ["screen", "cache", "alpha", "ls"];
    /// Lane r-tools (`picture_state`, at the first look and on change):
    /// the title's texture streaming levels in force. `levels` a byte each
    /// (`stamps::TEX_LEVELS`, 0xFF not read), `scales`
    /// `pack_f32x2(texLodScaleGlobal, manualMipBias)`, `bias`
    /// `pack_f32x2(the samplers' global mip bias the title holds, its
    /// distance scale against 3840x2160)`, `pool` `pack_u32x2(the level
    /// pool's limit in MB, the streaming viewport's width)`. Note: every
    /// texture level and scale.
    TextureLevels = 628, "texture_levels", ["levels", "scales", "bias", "pool"];
    /// Lane r-tools (`picture_state` from the GPU crate's `texlate`, every
    /// 5 s while it changed): time to sharp since the start. `full`
    /// `pack_u16x4(half, 90 %, 99 % bucket bounds in ms (0xFFFF over 32 s,
    /// 0 none), shown whole after more than 5 s)` of "first viewed in part
    /// to shown whole", `sharper` the same of "upload to a sharper level
    /// shown", `counts` `pack_u32x2(full, sharper)`, `partly`
    /// `pack_u32x2(textures shown in part now, of them for more than 5 s)`.
    TimeToSharp = 629, "time_to_sharp", ["full", "sharper", "counts", "partly"];
    /// Lane r-tools (the app's `pager_mips`, a second at a time while any
    /// ran, `MUD_PAGER`): the title's mip ranges handed out and given
    /// back (`stamps::mip_payload`): `handed` `pack_u16x4` of sites 0-3
    /// (`stamps::MIP_SITES`), `more` `pack_u16x4(site 4, given back at a
    /// drop, as the old range after a swap, at a slot's free)`, `fate`
    /// `pack_u16x4(given back never swapped in, within 1 s of the
    /// hand-out, within 5 s, ranges live now)`. `aux`: seconds.
    MipHandouts = 630, "mip_handouts", ["handed", "more", "fate", "spare"];
    /// Lane r-tools (`pager_mips`, every 10 s, up to 20): the texinfos
    /// handed out most in the window. `texinfo` its address, `counts`
    /// `pack_u32x2(hand-outs, give-backs)`, `class` `pack_u16x4(class
    /// key's low 16 bits, rank from 1, whole hand-outs, give-backs never
    /// swapped in)`, `seconds` the window.
    MipTop = 631, "mip_top", ["texinfo", "counts", "class", "seconds"];
    /// Lane r-guard (the HLE crate's `recguard`, `crashguard`,
    /// `water_order`, 2026-12-22): once a run per guard, at its install
    /// before the title runs. `guard` 1 the record-set overflow guard
    /// (`MUD_RECSET_GUARD`), 2 the vanished child entity guard
    /// (`MUD_CHILD_GUARD`), 3 the water disturber order probe
    /// (`MUD_WATER_ORDER`), 4 the rain fog height fix (`MUD_RAIN_FOG_FIX`,
    /// mode 2 when placed), 5 the rain fix at its first look (`state` 1 on, 2
    /// off; `mode` 1 by `MUD_RAIN_FIX`, 2 by the F1 row); `state` 1 placed, 2 left out: switched off, 3
    /// left out: another build of the title, 4 left out: the title's bytes
    /// differ, 5 left out: a hook could not be placed; `mode` 0 off, 1
    /// report / probe (counts only), 2 acting; `checks` the byte checks or
    /// sites compared before anything was written.
    GuardPlaced = 608, "guard_placed", ["guard", "state", "mode", "checks"];
    /// Lane r-guard (`recguard`, `MUD_RECSET_GUARD`), every 5 s when a count
    /// changed, totals since the start: `pushes` the title's type-0x1a
    /// record pushes seen, `near_would` `pack_u32x2(pushes that found a set
    /// within 0x30 bytes of its 16-bit limit, of them the report mode's
    /// "would have refused")`, `refused_dropped` `pack_u32x2(overflows
    /// prevented (act mode), oldest records dropped for them)`, `most`
    /// `pack_u16x4(the largest live bytes seen in a set, the most records,
    /// set walks that did not add up (nothing done), resets of a tracked
    /// set)`. `aux`: 1 report mode, 2 act mode.
    RecsetGuard = 609, "recset_guard", ["pushes", "near_would", "refused_dropped", "most"];
    /// Lane r-guard (`crashguard`, `MUD_CHILD_GUARD`), every 5 s when a
    /// count changed: children with no vtable skipped (each a fault of the
    /// title avoided), totals since the start and since the last: `pass_on`
    /// at the state pass-on call, `ask` at the type question, `last_pass_on`,
    /// `last_ask`.
    ChildGuard = 610, "child_guard", ["pass_on", "ask", "last_pass_on", "last_ask"];
    /// Lane r-guard (`water_order` probe, `MUD_WATER_ORDER`), every 150
    /// frame swaps when a count changed, totals since the start (changes
    /// nothing in the title): `passes` `pack_u32x2(water passes, of them
    /// with a rotation inside)`, `order` `pack_u32x2(passes after their
    /// frame's rotation, before it)`, `generations` `pack_u32x2(generations
    /// closed one swap apart, of them with no pass or more than one: the
    /// race's dropped or doubled foam)`, `reads` `pack_u32x2(unlocked count
    /// reads after the locked one in a pass, of them that found another
    /// count: the race's torn reads)`. `aux`: probe events skipped on a
    /// contended ledger (15 bits).
    WaterOrderProbe = 611, "water_order_probe", ["passes", "order", "generations", "reads"];
    /// Lane r-fsr (the HLE's `fidelityfx`, 2026-12-22), once per upscaler
    /// context the title made on the PC FidelityFX: which FSR version runs.
    /// Versions are `pack_u16x4(major, minor, patch, 1)` (0: the runtime's
    /// own pick, or not known). `asked` the version asked for first
    /// (`MUD_FSR_VERSION`'s), `running` the version the made context runs,
    /// `attempts` `pack_u32x2(versions tried, of them refused)`, `sizes`
    /// `pack_u16x4(largest render width, height, output width, height)`.
    /// `aux`: 1 when a version after the first was taken (the fallback,
    /// `MUD_FSR_FALLBACK`). The note: asked, running and offered by name.
    UpscalerContext = 637, "upscaler_context", ["asked", "running", "attempts", "sizes"];
    /// Lane r-fsr, each time the FidelityFX runtime refused an upscaler
    /// version: `version` as in 637, `code` the runtime's result, `attempt`
    /// its place in the order tried (0 first), `last` 1 when no version was
    /// left to try (the title got the error: no upscaling). `aux`: 1 for the
    /// menu's live version change (the context before stays).
    UpscalerRefused = 638, "upscaler_refused", ["version", "code", "attempt", "last"];
    /// Lane r-fsr, about once a second while the title upscaled: `last`
    /// `pack_u16x4(upscalings dispatched, failed in the runtime, skipped
    /// before it (no context, texture, state or size), dispatched with a
    /// jitter of 0,0)` since the last, `total` `pack_u32x2(dispatched,
    /// failed)` and `total_more` `pack_u32x2(skipped, jitter 0,0)` since the
    /// start, `running` the version that ran last, as in 637. `aux`: the
    /// runtime's messages so far (the log has their text).
    UpscalerCounters = 639, "upscaler_counters", ["last", "total", "total_more", "running"];
    /// Lane jitter (the HLE's `fidelityfx/jitter.rs`, D03,
    /// 2026-12-22), with `MUD_FSR_JITTER_COUNTERS` (or a fix or the trace),
    /// about once a second while the title upscaled: the jitter it fed.
    /// `counts` `pack_u16x4(dispatched, jitter 0,0 (-0.0 too), the same value
    /// as the dispatch before, distinct values among the last 64
    /// dispatches)`, `range` `pack_u16x4(min x, max x, min y, max y)` each
    /// `round(v * 50000) + 32768` (0: no finite value), `path`
    /// `pack_u16x4(fed as one of the last 2 offset-query answers (either
    /// sign), out of range (non-finite or past 0.5 px), resets sent, the
    /// phase count last seen (0: none))`, `last` `pack_u32x2(f32 bits x, y)`
    /// of the last dispatch. `aux`: bit 0 no offset query in the window (the
    /// title's own sequence), bit 1 the first window after a context.
    UpscalerJitter = 670, "upscaler_jitter", ["counts", "range", "path", "last"];
    /// Lane jitter, at the first jitter-offset query (`0x10005`), then with
    /// each 670 when queries came: `counts` `pack_u16x4(offset queries,
    /// refused by the runtime, answered by us (MUD_FSR_JITTER_FIX),
    /// phase-count queries)`, `asked` `pack_u32x2(last index, last count)`,
    /// `answer` `pack_u32x2(f32 bits x, y)` the title holds, `code` the
    /// runtime's last code (`u64::MAX`: not asked, `own`). `aux`: the fix
    /// (0 off, 1 auto, 2 clean, 3 own).
    UpscalerJitterQuery = 671, "upscaler_jitter_query", ["counts", "asked", "answer", "code"];
    /// Lane jitter, bursts of 64 dispatches (16 events) from the 32nd
    /// dispatch after a context, then every 60 s (every dispatch with
    /// `MUD_FSR_JITTER_TRACE`): four consecutive samples, each
    /// `pack_u16x4(x, y as in 670's range, the index of the query whose
    /// answer it is (else the last query's; 0xffff none), frame & 0xffff)`.
    /// `aux`: the burst's number (15 bits).
    UpscalerJitterSample = 672, "upscaler_jitter_sample", ["s0", "s1", "s2", "s3"];
    /// Lane r-finals (the GPU crate's `bbfinals`, from `wcheap::take_mode`,
    /// 2026-12-22), with `MUD_FINALS`: at the first second and whenever
    /// the counts changed. `take` 1 when `MUD_FINALS` takes buffers the GPU
    /// writes (the take's rule), 0 when it leaves them to the
    /// `MUD_HOME_GPU` claim (`MUD_FINALS_TAKE`); `how` 0 the default with
    /// `MUD_HOME_GPU`, 1 the default without it, 2 the variable or
    /// `MUD_AB`; `taken` buffers the rule held for that were taken since
    /// the start, `left` those left to the claim. `aux`: frames.
    FinalsTakeMode = 650, "finals_take_mode", ["take", "how", "taken", "left"];
    /// Lane r-finals (`bbfinals`, from `finals::remapped`), about once a second when a
    /// remap of title memory met final ranges: `last` `pack_u32x2(ranges of the heap and
    /// title blocks, streamed chunks)` since the last, `last_kb` `pack_u32x2(their KB in
    /// the remaps, the chunks')`, `total` and `total_kb` the same since the start. `aux`:
    /// frames.
    FinalsRemaps = 651, "finals_remaps", ["last", "last_kb", "total", "total_kb"];
    /// Lane r-finals (`bbfinals`, from `shadow::window_class_counts`, probe
    /// P0 of the pieces port), about once a second while windows were
    /// refreshed, since the last: `us` `pack_u32x2(µs refreshing windows
    /// over the arena's GPU chunks, over other arena memory)`, `us_more`
    /// `pack_u32x2(µs outside the arena, in the arena unclassed (the pager
    /// busy))`, all threads' sum; `windows` `pack_u16x4(refreshes of the
    /// four)`; `kb` `pack_u32x2(KB copied by the GPU chunks' windows, by
    /// all)`. `aux`: frames.
    WindowRefreshSplit = 652, "window_refresh_split", ["us", "us_more", "windows", "kb"];
    /// Lane r-finals (`bbfinals`, from `host::cmdpool::alloc_state`, A0 of
    /// the shared allocators' port), about once a second while allocators
    /// were taken: `alive` `pack_u32x2(command allocators held by host
    /// lists or waiting in the pool, waiting)`, `peaks`
    /// `pack_u32x2(the most one thread took in a frame (each held to its
    /// list's submission), the most held at once in a frame)`, `takes`
    /// `pack_u32x2(takes, frames)` since the last, `bytes` at least this
    /// much command memory (1 MiB an allocator). `aux`: frames.
    CmdAllocState = 653, "cmd_alloc_state", ["alive", "peaks", "takes", "bytes"];
    /// Lane r-gate (the GPU crate's `bbgate` from `list::stated`,
    /// `MUD_STATED_LAYOUTS=1`, 2026-12-22; port list G3-10, the gate of the
    /// barrier pass-through G3-19), about twice a second while host uses of
    /// title textures were judged at their list's submission against the
    /// layouts the title's own barriers stated; counts since the last:
    /// `uses` `pack_u32x2(uses checked, of them held by the stated layout)`,
    /// `held` `pack_u32x2(held by a layout stated in the same list, by one a
    /// list submitted before stated)`, `missed` `pack_u32x2(a stated layout
    /// that does not hold the state asked, never stated)`, `other`
    /// `pack_u32x2(last stated for a range of subresources only, uses at our
    /// own work: uploads, frame generation, pictures, the external hook)`.
    /// `aux`: frames.
    StatedLayoutUse = 617, "stated_layout_use", ["uses", "held", "missed", "other"];
    /// Lane r-gate, with `stated_layout_use` (617): `moves`
    /// `pack_u32x2(state moves we issued for the uses, in the list or at its
    /// submission, of them already covered by the layout the title stated)`,
    /// then each `pack_u16x4(plain colour, depth, depth with a colour twin,
    /// alias pool)`: `uses` checked, `missed` mismatches (not held, range
    /// only, never), `at_title` of them where we copy a title command (the
    /// pass-through's stages), since the last. `aux`: frames.
    StatedLayoutMoves = 618, "stated_layout_moves", ["moves", "uses", "missed", "at_title"];
    /// Lane r-gate (the GPU crate's `bbgate` from `query::census`, port list
    /// G4-03), about twice a second while the title began occlusion queries;
    /// counts since the last: `begun` `pack_u32x2(the title's occlusion and
    /// binary occlusion queries begun, of them begun on the card by the
    /// census)`, `answered` `pack_u32x2(answered by the card where the title
    /// ended its query, of them 0: hidden on the console, shown here)`,
    /// `missed` `pack_u32x2(not measured: another open in the list, a
    /// compute list; ended at their list's close, a part only)`, `flags`
    /// `pack_u32x2(slots lost: taken again unread or reset, 1 when the census
    /// runs on the card: MUD_QUERY_CENSUS=1, 2 when translated lists replay
    /// the queries among the draws: MUD_QUERY_REPLAY=1 or the census)`. The title's answers do not
    /// change. `aux`: frames.
    OcclusionCensus = 619, "occlusion_census", ["begun", "answered", "missed", "flags"];
    /// Lane r-gate, with `stated_layout_use` (617), about every 10 seconds:
    /// totals since the start, `uses` `pack_u32x2(checked, held)`, `mirrored`
    /// `pack_u32x2(mismatches (not held, range only, never) at mirrored title
    /// commands, uses at our own work)`, `moves` `pack_u32x2(moves issued,
    /// covered)`, `lists` `pack_u32x2(lists judged, moves at a submission)`.
    /// The note: the ten places of most mismatches and the pairs (stated
    /// layout, state asked) that most often did not hold.
    StatedLayoutSites = 620, "stated_layout_sites", ["uses", "mirrored", "moves", "lists"];
    /// Lane r-feed (the GPU crate's `heapfeed::bb`, 2026-12-22), about once
    /// a second while the graphics heap is fed (`MUD_HEAP_FEED`, all its
    /// hooks in) and announcements came, or when the switches in effect
    /// changed: `last` `pack_u32x2(the title's announcements on the
    /// lock-free path (MUD_HEAP_FEED_FAST), on the lock path)` since the
    /// last, `bytes` `pack_u32x2(KiB those put in the twins, lock-free,
    /// locked)` since the last, `total` `pack_u32x2(lock-free, locked)` since
    /// the start, `mode` bits (1 fed, 2 MUD_HEAP_FEED_FAST, 4
    /// MUD_HEAP_FEED_BATCH, 8 MUD_HEAP_FEED_CHECK). `aux`: frames.
    HeapfeedAsks = 646, "heapfeed_asks", ["last", "bytes", "total", "mode"];
    /// Lane r-feed, with `heapfeed_asks` (646), when pieces were batched or
    /// copied: `last` `pack_u32x2(pieces under 256 B put in a thread's
    /// ring, their bytes)` since the last, `flushes` `pack_u32x2(rings
    /// flushed into the twins, pieces copied at once)` since the last,
    /// `total` `pack_u32x2(batched, flushes)` since the start, `odd`
    /// `pack_u32x2(flushes because a ring was full, pieces with no ring
    /// left)` since the start. `aux`: frames.
    HeapfeedBatch = 647, "heapfeed_batch", ["last", "flushes", "total", "odd"];
    /// Lane r-feed, with `heapfeed_asks` (646), when submissions looked for
    /// announcements still being copied (the in-flight wait): `last`
    /// `pack_u32x2(submissions that looked, those that waited)` since the
    /// last, `us` `pack_u32x2(µs waited, waits over 0.2 ms)` since the last,
    /// `total` `pack_u32x2(waited, over 0.2 ms)` since the start, `most` the
    /// longest wait's µs since the last. `aux`: frames.
    HeapfeedWait = 648, "heapfeed_wait", ["last", "us", "total", "most"];
    /// Lane r-feed, diagnostics builds with `MUD_HEAP_FEED_CHECK=1`, when
    /// flips were checked: `last` `pack_u32x2(flips checked, of them where
    /// title memory held bytes no announcement carried)` since the last,
    /// `bytes` those bytes since the last, `total` `pack_u32x2(checked,
    /// differing)` since the start, `total_bytes` the bytes since the
    /// start. `aux`: frames.
    HeapfeedCheck = 649, "heapfeed_check", ["last", "bytes", "total", "total_bytes"];
    /// Lane d09-route (the HLE crate's `route`, plan v3 Phase 2, 2026-12-22):
    /// the scripted city route's state, at each state change, zone end and
    /// error (`MUD_ROUTE`). `state` `pack_u16x4(state: 0 load, 1 wait for
    /// the world, 2 settle, 3 fly, 4 zone end, 5 done, 6 error; zone; lap
    /// from 1; flags: bit 0 the body carried, bit 1 the clock set, bit 2 the
    /// weather set)`, `time` `pack_u32x2(route ms, frames in the zone)`,
    /// `score` `pack_u32x2(adherence ‰, missed frames)`, `off`
    /// `pack_u32x2(cm from the rendered camera to the target, cm from the
    /// body read to the body held)` (at a zone end: the zone's 99th
    /// percentile). A state 3 is sent at every zone's start. Text (interned
    /// or the note): the zone's name, the error, `source <text>` at load,
    /// `fov: rendered <deg> route <deg>` or `fov: unknown` once in Fly.
    RouteState = 690, "route_state", ["state", "time", "score", "off"];
    /// Lane d09-route (`route`), once a second while the route flies, so
    /// every frame can be placed on it: `t` `pack_u32x2(route ms, zone << 16
    /// | lap)`, `xy` `pack_u32x2(x f32 bits, y f32 bits)` and `zy`
    /// `pack_u32x2(z f32 bits, yaw x100 as i32)` of the target camera,
    /// `speed` `pack_u32x2(cm/s, adherence ‰ so far)`.
    RouteTick = 691, "route_tick", ["t", "xy", "zy", "speed"];
    /// Lane d09-route (`route::record`, `MUD_ROUTE_RECORD`), once a second
    /// while recording: `n` `pack_u32x2(points, body lines)`, `m`
    /// `pack_u32x2(metres travelled, 1 in a vehicle)`, `speed`
    /// `pack_u32x2(cm/s, 1 the camera read)`, `file` `pack_u32x2(bytes
    /// written, flushes)`.
    RouteRecord = 692, "route_record", ["n", "m", "speed", "file"];
    /// Lane d09-route (the GPU crate's `titlecrit`), right after each event
    /// 541 (same frame, same `aux`): the busiest title thread's RT builder
    /// calls and card-cache takes, which no counted call covers. `rt`
    /// `pack_u32x2(µs on the processor in RT builder calls, calls)`, `cache`
    /// `pack_u32x2(µs on the processor in card-cache takes, takes)`,
    /// `rt_wall` `pack_u32x2(µs by the clock of those RT calls, of the
    /// takes)`, `flags` `pack_u32x2(1 armed by MUD_ROUTE_SPLIT, 1 F2
    /// recording)`. The title's own = 541 on - ours - pager - faults - spin
    /// - 545 fence - 693 rt - 693 cache.
    TitleSplitRt = 693, "title_split_rt", ["rt", "cache", "rt_wall", "flags"];
    /// Lane D01 mouse port (the system layer's `mousehook`, 2026-12-22),
    /// once, at the first window message the hook sees: how the mouse turns
    /// the camera. `state` 0 the stick (by switch, the default), 1 the
    /// direct 1:1 camera hook installed, 2 the title's code differs (no
    /// hook), 3 the return stub failed, 4 the hook's entry failed, 5 PC keys
    /// off (`MUD_KBM_PC`); `smooth` 0 off, 1 auto, 2 a fixed carry (x1000 in
    /// bits 8-23, `MUD_MOUSE_CAMERA_SMOOTH`); `sens` `pack_u32x2(radians a
    /// count as f32 bits, MUD_MOUSE_SENS as f32 bits)`; `source` bit 0
    /// `MUD_MOUSE_PORT`, bit 1 `MUD_MOUSE_CAMERA` set, bit 2 the old
    /// `MUD_MOUSE_RAW` alias.
    MouseCamera = 660, "mouse_camera", ["state", "smooth", "sens", "source"];
    /// Lane D01 mouse port (`mousehook::raw_thread`), at each change of
    /// where Raw Input goes (at most three a run): `state` 1 its own thread
    /// took the mouse, 2 the thread failed (the title's window instead), 3
    /// no answer within 500 ms (the title's window), 4 off by switch
    /// (`MUD_MOUSE_RAW_THREAD`, the title's window), 5 the title's window
    /// registered, 6 the title's window's registration failed; `priority` 2
    /// HIGHEST, 1 ABOVE_NORMAL, 0 none; `tids` `pack_u32x2(the raw thread's
    /// id, the title window's thread id)`; `start_us` spawn to registered.
    /// Note: the Windows error text on a failure.
    MouseRawThread = 661, "mouse_raw_thread", ["state", "priority", "tids", "start_us"];
    /// Lane D01 mouse port (`mousehook::stats`), every 2 s of look calls
    /// while the direct camera is in: `pkts_calls` `pack_u32x2(raw packets,
    /// look calls)`, `blend_lag` `pack_u32x2(calls given the same engine
    /// tick's delta (the second camera), primary calls that got no counts
    /// while a packet came in the last 20 ms)`, `intervals`
    /// `pack_u16x4(min, average, max look interval in 0.1 ms (saturating),
    /// the largest |dx| of one call)`, `tid_smooth` `pack_u32x2(the look
    /// thread's id, calls the smoother carried part of)`. `aux`: bit 0 the
    /// raw thread up, bits 1-2 the smooth mode (0 off, 1 auto, 2 fixed).
    MouseLook = 662, "mouse_look", ["pkts_calls", "blend_lag", "intervals", "tid_smooth"];
    /// Lane D01 mouse port (`gameinput::poll_rate`), every 2 s, always:
    /// `set_us` the poll interval asked (µs, `MUD_INPUT_POLL_MS`, 8 ms by
    /// default); `measured` `pack_u32x2(average interval µs, the longest)`;
    /// `busy` `pack_u32x2(polls, µs of polling summed)`; `late`
    /// `pack_u32x2(polls later than twice the interval, window ms)`. `aux`:
    /// 1 when the interval came from `MUD_MOUSE_PORT`.
    InputPoll = 663, "input_poll", ["set_us", "measured", "busy", "late"];
    /// Lane D01 mouse port (`mousehook::stats`), at most once per 2 s and
    /// only when mouse counts were dropped: `stale` `pack_u32x2(stale
    /// hand-outs (a look gap of 350 ms or more), counts they dropped)`,
    /// `unlock` `pack_u32x2(clears at unlock / focus loss / F1, counts
    /// dropped)`, `wheel` `pack_u32x2(clears while the weapon wheel was open,
    /// counts dropped)`, `gap_us` the longest look gap that dropped counts.
    MouseDrops = 664, "mouse_drops", ["stale", "unlock", "wheel", "gap_us"];
    /// `state` 1 gave way, 0 back to the camera; `reasons` the bits why
    /// ([`yield_bits`](crate::schema::yield_bits)); `held_us` how long the state before lasted;
    /// `counts` the mouse counts dropped at the change. `aux`: 1 with `CMAC_MOUSE_PORT` (the title's UI
    /// read every poll).
    MouseYield = 665, "mouse_yield", ["state", "reasons", "held_us", "counts"];
    /// `mode` `pack_u32x2(1 mixed input on, the controls mode: 0 auto, 1 keyboard and
    /// mouse, 2 pad)`; `source` `pack_u32x2(the device now, the one before)` (1 keyboard
    /// and mouse, 2 pad, 3 PlayStation pad, 4 Nintendo pad, 0 none); `changes` changes so
    /// far; `mapped` `pack_u32x2(1 the keyboard drives the pad now, hand-offs of the
    /// keyboard mapping so far)`. At most 10 a second (the counts stay whole).
    InputMix = 666, "input_mix", ["mode", "source", "changes", "mapped"];
    /// Lane d02-input (2026-12-22), with `MUD_INPUT_COUNTERS`
    /// (system layer's `input_counters::tick`, from the input poll): once a
    /// second while a keyboard counter moved. `strip` `pack_u32x2(keys taken
    /// out of the title's keyboard reading by MUD_KBM_STRIP, the title's
    /// keyboard readings (`key_count`/`key_state`))` this second; `side`
    /// `pack_u32x2(Mouse4 presses, Mouse5 presses)` this second; `actions`
    /// `pack_u16x4(polls with Walk held, polls with HalfTrigger held, Focus
    /// presses, sprint-toggle flips)` this second; `totals`
    /// `pack_u32x2(keys taken out, keyboard readings)` since the start.
    /// `aux`: bit 0 MUD_KBM_STRIP on now (the `MUD_AB` side), bit 1
    /// MUD_KBM_ROUND, bit 2 MUD_KBM_SIDE_BUTTONS, bit 3 MUD_KBM_EXTRA, bits
    /// 4-14 polls with keys held while the strip ran (saturating 2047).
    KbmCounts = 667, "kbm_counts", ["strip", "side", "actions", "totals"];
    /// Note: the file's path and the first three problem lines.
    ControlsReloaded = 668, "controls_reloaded", ["binds", "problems", "profile", "source"];
    /// Lane d02-input (2026-12-22), each `MUD_CONTROLS_IMPORT`
    /// import: `lines` lines read, `binds` binds taken, `skipped` lines not
    /// mapped, `format` 1 bindings.ini (pad names), 2 INPUT_* names, 3 the
    /// other format's controls.ini. Note: the source file's name and where
    /// the result was written (or "in memory only").
    ControlsImported = 669, "controls_imported", ["lines", "binds", "skipped", "format"];
    /// D04 lows toolkit (the GPU crate's `lows`, 2026-12-22): slow frames in
    /// the second (`MUD_LOWS_TOOLKIT=1`). `aux`: the second's longest frame,
    /// 0.1 ms.
    LowsSecond = 673, "lows_second", ["frames", "over_18_2", "over_20", "over_50"];
    /// D04: a spike-triggered capture taken. `kinds` bits: 1 pass dump
    /// forced, 2 RGP hotkey sent. `aux`: its ordinal.
    SlowCapture = 674, "slow_capture", ["frame", "frame_us", "card_us", "kinds"];
    /// D04: a capture not taken (rate-limited: one per reason per 10 s).
    /// `reason` 1 cooldown, 2 limit reached, 3 no streak, 4 card not timed
    /// (taken without the pass dump).
    SlowCaptureSkip = 675, "slow_capture_skip", ["frame", "frame_us", "reason", "taken"];
    /// D04: the RGP hotkey sent. `ok` = inputs SendInput accepted, `vk` the
    /// key, `mods` bits 1 ctrl 2 shift 4 alt, `err` GetLastError or 0.
    RgpTrigger = 676, "rgp_trigger", ["ok", "vk", "mods", "err"];
    /// D04: the toolkit's setting, once at the first world frame. `bits`: 1
    /// toolkit, 2 card timed, 4 RGP.
    LowsConfig = 677, "lows_config", ["slow_us", "fallback_us", "capture_max", "bits"];
    /// D04: a streak of slow frames ended: opened at 3 of the last 8 frames
    /// over 18.2 ms, closed at 8 clean frames, written if it lasted 8 frames
    /// or more.
    SlowStreak = 678, "slow_streak", ["first_frame", "frames", "over_18_2", "worst_us"];
    /// Lane P4-root-c (design D05, the GPU crate's `bbrootbind`,
    /// 2026-12-22), about once a second while `MUD_ROOT_BIND` is set (and
    /// at the first look): `binds` `pack_u32x2(draws that set promoted
    /// bindings, bindings set)` since the last, `sources` `pack_u16x4(in
    /// place, copied at submission, padded + zeros, as one-view tables)` per
    /// mille of those bindings, `pipelines` `pack_u16x4(pipelines made with
    /// them, tabled past 64 dwords, still past 64 (refused), translations
    /// kept unpromoted by MUD_ROOT_BIND_SKIP)` since the start (saturating),
    /// `drops` `pack_u32x2(draws dropped, translations that promoted
    /// anything)` since the start. `aux`: bit 0 MUD_ROOT_BIND set, bit 1
    /// promotion live (raw views present; clear with bit 0 set is the
    /// MUD_RT_HEAP_1M no-op), bit 2 skip list non-empty, bit 3
    /// MUD_ROOT_CONSTANTS_FIRST active.
    RootBind = 679, "root_bind", ["binds", "sources", "pipelines", "drops"];
    /// Lane P4-root-c (design D05, the GPU crate's `bbrootbind` from
    /// `pipeline::rootorder`), at the first look and when the counts change,
    /// at most once a second, switch or not: `graphics` `pack_u32x2(graphics
    /// pipelines made, of them with every stage's constants ahead of every
    /// root view)`, `most` `pack_u32x2(the most root dwords a graphics stage
    /// saw (ALL plus the largest of VS/MS/PS), graphics pipelines over 13)`,
    /// `compute` `pack_u32x2(compute pipelines made, of them over 13
    /// dwords)`, `spare` 0. `aux`: bit 0 MUD_ROOT_CONSTANTS_FIRST on, bit 1
    /// an AMD card.
    RootLayout = 680, "root_layout", ["graphics", "most", "compute", "spare"];
    /// Lane p4-lay-l3 (the GPU crate's `bblayouts`, D06, 2026-12-22), once
    /// a second while the title's texture layouts are passed through
    /// (`MUD_TITLE_LAYOUTS` dry or 1-3, off by default), counts since the
    /// last: `entries` `pack_u32x2(title texture entries passed, dropped:
    /// read after read, sync NONE)`, `borrows` `pack_u16x4(borrows made,
    /// closed by a title entry, by a later use, at the list's close)`,
    /// `assumptions` `pack_u32x2(start layouts assumed, wrong at
    /// submission)`, `mode` `pack_u16x4(mode: 1 dry, 2 recording; stage
    /// 1-3; DISCARD flags added to pool members; bridges: moves where the
    /// title's chain disagreed with itself)`. `aux`: frames.
    TitleLayouts = 681, "title_layouts", ["entries", "borrows", "assumptions", "mode"];
    /// Lane p4-lay-l3, with `title_layouts` (681): `lists`
    /// `pack_u32x2(lists closed when translation ended, closed at their
    /// submission)`, `preludes` `pack_u16x4(prelude lists made for uploads,
    /// twin copies, assumption fix-ups, tracked moves)`, `legacy`
    /// `pack_u32x2(legacy moves left on tracked textures, legacy moves that
    /// hit a stated texture: the guard)` since the last, `textures`
    /// `pack_u16x4(stated textures alive, tracked alive, the submitting
    /// line's prelude time in 10 µs units since the last, 0)`. `aux`: frames.
    TitleLayoutsLists = 682, "title_layouts_lists", ["lists", "preludes", "legacy", "textures"];
    /// Lane p4-lay-l3, each fault of the pass-through (in dry: would be),
    /// at most 64 a second: `kind` `pack_u32x2(1 chain broken, 2 legacy
    /// barrier on a stated texture, 3 pool member from UNDEFINED with no
    /// DISCARD, 0 faults over the cap this second (then `texture` is their
    /// number); mode: 1 dry, 2 recording)`, `texture` the host texture's
    /// id, `layouts` `pack_u32x2(expected, found)`, `site` the call site's
    /// hash. The note: the call site (file:line). `aux`: frames.
    TitleLayoutsFault = 683, "title_layouts_fault", ["kind", "texture", "layouts", "site"];
    /// Lane D08-A (the GPU crate's `bbcpu`, from `fence::wait`'s totals,
    /// 2026-12-22), about once a second when the title's GPU fence wait
    /// called ours (`MUD_FENCE_WAIT`): `calls` `pack_u32x2(calls, of them
    /// the value already reached)`, `slept` `pack_u32x2(ended in the spin,
    /// slept and woken)`, `missed` `pack_u32x2(slept and timed out, timed
    /// out with the value moved: a store that woke nobody)`, `asleep`
    /// `pack_u32x2(µs asleep, the stores' wakes)`, all since the last.
    /// `aux`: bit 0 on now, bit 1 placed, bit 2 named by `MUD_AB`, bits 3-15
    /// the calls that slept as the title's (at most 8191).
    FenceWait = 686, "fence_wait", ["calls", "slept", "missed", "asleep"];
    /// Lane D08-A (`bbcpu`, from the loader's `at_load` counts and the heap
    /// feed's write-back hook), about once a second when they moved, and
    /// once at the first look where the loader placed or left anything:
    /// `clwb` `pack_u32x2(write-back calls skipped at +0x4e4b670, by the
    /// loader's stub or the heap feed's hook; skipped at the other three)`,
    /// `clwb_bytes` the bytes skipped at +0x4e4b670, `clear`
    /// `pack_u32x2(context clears done by ours (MUD_CLZERO_FAST), 0)`, all
    /// since the last; `placed` `pack_u16x4(routines placed at load, bits
    /// 0-3; owners, 1 the heap feed's hook, 2 the pager's; the clear's
    /// variant placed, 0 none; routines asked but not placed, bits 0-3)`.
    /// `aux`: frames.
    TitleCpuSkips = 687, "title_cpu_skips", ["clwb", "clwb_bytes", "clear", "placed"];
    /// Lane D08 (part B, the RT phase's priority raise, `MUD_PHASE_BOOST`;
    /// not sent until part B is built), about once a second when moved:
    /// `raised` `pack_u32x2(RT phase runs raised, RT phase runs seen)`,
    /// `failed` `pack_u32x2(SetThreadPriority failures, restores left
    /// because the title changed the priority meanwhile)`, `held` µs run
    /// raised, all since the last; `record` `pack_u32x2(recording threads
    /// raised, put back)` since the start. `aux`: the level (0 off, 1
    /// above, 2 highest, 3 record) | 0x100 on now.
    PhaseBoost = 688, "phase_boost", ["raised", "failed", "held", "record"];
    /// Lane D08-A (`bbcpu`), at the first frame, at every `MUD_AB` phase
    /// change and when a state moved: the CPU switches. `on` bits now (0
    /// MUD_FENCE_WAIT, 1 MUD_CLWB_SKIP, 2 MUD_CLWB_SKIP_ALL, 3
    /// MUD_CLZERO_FAST, 4 MUD_PHASE_ORDER, 5 MUD_PHASE_BOOST, 6
    /// MUD_LANE_CRITICAL, 7 MUD_LIST_PRIORITY, 8 MUD_TITLE_BOOST, 9
    /// MUD_LANE_PRIORITY, 10 the heap feed on), `placed` the same bits:
    /// placed or named by `MUD_AB`, `levels` `pack_u16x4(the clear's
    /// variant, the phase raise's level, the fence spin's µs, the fence
    /// sleep's most ms)`, `spare` 0. `aux`: `MUD_AB`'s bits on now (low 16).
    /// The frames from one to the next carry its `on` bits (the detectors'
    /// sides).
    CpuSwitches = 689, "cpu_switches", ["on", "placed", "levels", "spare"];
    /// Lane p4-mem (D11 Stage A, the GPU crate's `memstream_bb`,
    /// `MUD_MEMSTREAM_BB=1`, 2026-12-22): a slow game frame (18.2 ms or more,
    /// `MUD_MEMSTREAM_SLOW_US`), every one of 50 ms or more and one in 20 of
    /// the others: `frame` `pack_u32x2(frame µs, excess µs over max(the
    /// mark, the last 120 game frames' median))`, `resident_window`
    /// `pack_u32x2(µs of new memory made resident on a list's or the
    /// submitting thread, this frame and the 3 before; wall µs of the
    /// submitting thread's window refreshes this frame)`, `storage_wait`
    /// `pack_u32x2(estimated storage µs: pager commits × 300 + storage
    /// faults × 5,000; our line's wait for the memory sweep µs)`, `churn`
    /// `pack_u16x4(page faults / 16, host copies made again, upload MiB,
    /// DirectStorage requests served)`. `aux`: bits 0-2 the leading class
    /// (0 none, 1 resident, 2 window, 3 storage, 4 memory wait, 5 churn),
    /// bit 3 sampled (one in 20), bit 4 over 20.0 ms, bit 5 a city frame,
    /// bit 6 memory-led, bit 7 at or under the median (excess 0).
    MemSlowFrame = 700, "mem_slow_frame", ["frame", "resident_window", "storage_wait", "churn"];
    /// Lane p4-mem (`memstream_bb`), about once a second with game frames:
    /// `slow` `pack_u32x2(game frames at the mark or over, of them
    /// memory-led)`, `slow20` the same at 20.0 ms, `memory`
    /// `pack_u16x4(VRAM in use MiB, VRAM budget MiB, private RAM MiB, window
    /// MiB taken this second)`, `churn` `pack_u16x4(page faults / 256, host
    /// copies made again, mip ranges handed out (0: not reachable from the
    /// GPU crate), DirectStorage requests served / 16)`. `aux`: slow frames
    /// under 50 ms not sent as event 700.
    MemStreamSecond = 701, "mem_stream_second", ["slow", "slow20", "memory", "churn"];
    /// D11 Stage B (gated, not built): once a second while
    /// `MUD_MIP_HANDLES` or `MUD_GEO_PIECES` is on: `handles`
    /// `pack_u32x2(live, released this second)`, `store` `pack_u32x2(hits,
    /// misses)`, `faults` `pack_u32x2(views of a handle with no complete
    /// texture, handles used after release)`, `pieces` `pack_u32x2(MiB of
    /// live pieces, pieces made this second)`. `aux` bit 0 mips on, bit 1
    /// pieces on. Declared now so the number is held.
    MipPieceState = 702, "mip_piece_state", ["handles", "store", "faults", "pieces"];
    /// Lane gpu-clocks (the GPU crate's `card_clocks`, `MUD_CARD_CLOCKS`,
    /// off unless set, 2026-12-22), once a second from the kernel's
    /// counters on a thread of its own: `core` `pack_u32x2(the 3D engine's
    /// clock MHz, its maximum MHz)`, `memory` `pack_u32x2(the memory clock
    /// MHz, its maximum MHz)` (0: not read), `busy` `pack_u16x4(the 3D
    /// engine busy ‰ of every program, ours ‰, power ‰ of the limit,
    /// temperature in tenths of a °C)` (each 0xFFFF when not read), `world`
    /// `pack_u32x2(seconds in the world (0xFFFF_FFFF before it), the 3D
    /// engine's mV)`. `aux`: the read's µs.
    CardClocks = 703, "card_clocks", ["core", "memory", "busy", "world"];
    /// D10 (Phase 5 visual options, lane L2 `vis_options`,
    /// 2026-12-22), only when one of its switches is set: at 2 s, then every
    /// 2 s when it changed, so `MUD_AB` phases show. `asked` bits
    /// (`stamps::vis`: 1 FSR 4, 2 capacity heap only, 4 capacity heap and
    /// alias pool, 8 pool raise asked, 16 RT tune on now, 32 a preset),
    /// `fsr` the asked version `pack_u16x4(major, minor, patch, 1)` as in
    /// 637, `pool` `pack_u32x2(asked MB, applied MB)`, `picks`
    /// `pack_u16x4(preset id 0 console 1 pro 2 high-end, RT mode 0-4, ab
    /// phase (0: no public getter), 0)`. `aux`: 0 the first, 1 a change.
    VisOptions = 694, "vis_options", ["asked", "fsr", "pool", "picks"];
    /// D10 (lane L2 `rt_tune`, `MUD_RT_TUNE`), at each mode or on/off
    /// change and every 10 s while `rewrites` rose: `mode` the mode id
    /// (`stamps::vis::RT_*`) + (on << 8), `written` globals written at the
    /// last apply, `rewrites` ticks where the title had put a value back
    /// since the start, `restores` restores to stock since the start.
    RtTune = 695, "rt_tune", ["mode", "written", "rewrites", "restores"];
    /// D10 (lane L2 `rt_tune`), once, when the tune was refused:
    /// `reason` 1 the GI getter's bytes differ (another build), 2 not stock at
    /// the first read, 3 the globals unreadable; `mismatches`
    /// `RtGlobals::mismatches()`, `tier` the GI tier, `mode` the mode asked.
    RtTuneRefused = 696, "rt_tune_refused", ["reason", "mismatches", "tier", "mode"];
    /// D10 (lane L3 `heap_headroom`, `MUD_HEAP_HEADROOM`, off unless
    /// set): the title's write-combined heap allocator, at the first read
    /// then every 10 s while it changed. Bytes: `size` (+48), `handed`
    /// (+88), `largest` the largest allocation (+128), `peak` the highest
    /// `handed` so far.
    HeapHeadroom = 697, "heap_headroom", ["size", "handed", "largest", "peak"];
    /// D10 (lane L4 `pool_raise`, `MUD_TITLE_TEX_POOL_MB` above
    /// 6,236): at the raise or its refusal, then every 10 s while the hits
    /// change. `own` and `target` MB, `clamp` (`stamps::vis::CLAMP_*`: 0 not
    /// asked, 1 placed, 2 bytes differ, 3 detour failed, 4 raise refused
    /// (arena or RAM), 5 the global was not the title's own, 6 no pager
    /// replacement), `hits` `pack_u32x2(clamped calls, the largest page
    /// count asked before the clamp)`.
    PoolRaise = 698, "pool_raise", ["own", "target", "clamp", "hits"];
    /// D10 (lane L5 `vis_presets` via L2 `vis_options`,
    /// `MUD_VIS_PRESET`), once: `preset` id (1 pro, 2 high-end), `fields`
    /// written, `overridden` fields the user's own `MUD_TITLE_QUALITY`
    /// overrode, `heap` the three heap fields' level (3 with the heap
    /// raised, else 2).
    VisPreset = 699, "vis_preset", ["preset", "fields", "overridden", "heap"];
    /// Lane line-aside (2026-12-22; the GPU crate's `host::aside`),
    /// about once a second when the heap's buffer-view pass was begun or
    /// waited for: `mode` `pack_u16x4(MUD_ASIDE_HEAP now: 0 off, 1 early,
    /// 2 inline; early looks begun; top-ups begun; top-ups whose early look
    /// had ended)`, `turns` `pack_u32x2(waits for a pass that found it
    /// ended, waits that waited)` (our line at a list's turn, `aside.rs`
    /// `Coming::wait`), `waited` `pack_u32x2(µs those waits waited, µs
    /// top-ups waited for an early look still at the kept ranges)`,
    /// `looked` `pack_u32x2(slots looked at by early looks, by the other
    /// passes)`. `aux`: frames.
    HeapPassMode = 720, "heap_pass_mode", ["mode", "turns", "waited", "looked"];
    /// Lane rt-commit (2026-12-22), once a second with host ray tracing on
    /// (`rt/sparse.rs` `mark_tick`): the structure memory's
    /// `UpdateTileMappings` calls on the drawing queue. `calls`
    /// `pack_u32x2(UpdateTileMappings calls, submission calls that sent
    /// any)`, `cpu_us` `pack_u32x2(their CPU µs, the longest send µs)`,
    /// `chunks` `pack_u32x2(chunks mapped, chunks mapped to NULL)`,
    /// `tex_calls` `pack_u32x2(texture levels' mapping calls, their µs)`.
    /// `aux`: frames in the second (bits 0-14), bit 15
    /// `MUD_RT_COMMIT_WHOLE` on (and taken by the card).
    RtTileMaps = 740, "rt_tile_maps", ["calls", "cpu_us", "chunks", "tex_calls"];
    /// Lane rt-commit (2026-12-22), with event 740 once a second, both
    /// sides of `MUD_RT_COMMIT_WHOLE`: host ray tracing's structure memory.
    /// `mapped_mb` `pack_u32x2(MiB of mapped chunks of the positions' pool,
    /// structure blocks and slabs, MiB reserved)`, `whole_mb`
    /// `pack_u32x2(MiB whole of the positions' pool and the structure
    /// blocks, the most MiB at once)`, `made` `pack_u32x2(buffers committed
    /// whole by the switch since the start, kept tile-mapped for the
    /// budget's line)`, `card` `pack_u32x2(the card's MiB, MiB committed
    /// whole by the switch since the start)`. `aux` bit 0 the switch on,
    /// bit 1 a card of 14 GiB or more.
    RtCommitWhole = 741, "rt_commit_whole", ["mapped_mb", "whole_mb", "made", "card"];
    /// Lane name-stalls (the GPU crate's `host::stallname`, 2026-12-22,
    /// every build), per stall: a game frame whose card time is 30 ms or
    /// more over its usual (a running mean of the frames that are no
    /// stalls; the CPU-side stand-in for the card idle inside the frame),
    /// 8 a second at most. `card` `pack_u32x2(card µs, usual µs)`, `copy`
    /// `pack_u32x2(µs the drawing queue stood at waits for our copy queues,
    /// for the compute queue)`, `paging` `pack_u32x2(µs at the paging fence
    /// (EnqueueMakeResident), at another queue of ours (the join))`, all at
    /// most and over the frame and the one before, `maps` `pack_u32x2(the
    /// structure memory's UpdateTileMappings calls, µs of MakeResident on
    /// the CPU)` in the two frames. `aux` bits 0-3 the cause named
    /// (`detect::stalls::CAUSES`), bits 4-15 the line's fence wait, ms.
    CardStall = 780, "card_stall", ["card", "copy", "paging", "maps"];
    /// Lane name-stalls, once a second: the waits given to the drawing
    /// queue while their fence was pending, by cause, each
    /// `pack_u32x2(waits, µs the queue stood at them at most)`. `aux` the
    /// frames.
    StallWaits = 781, "stall_waits", ["copy", "compute", "paging", "other"];
    /// Lane name-stalls, with event 781: `given` `pack_u32x2(waits given
    /// pending, given already passed)`, `longest` `pack_u32x2(the longest
    /// stand µs, its cause)`, `stalls` `pack_u32x2(stall frames, of them
    /// named)`, `watch` `pack_u32x2(the watcher's looks, fences dropped
    /// unwatched for room)`. `aux` the frames.
    StallWaitsMore = 782, "stall_waits_more", ["given", "longest", "stalls", "watch"];
    // (The CMAC Engine, 2026-12-22, lane bb2: 781 and 782 once per hitch
    // frame with the text "cmac named waits", its named-wait groups in
    // 781's four fields; `detect::stalls::cmac_named_waits` reads them.)
    /// Lane name-stalls (the GPU crate's `asknames`, every build), about
    /// once a second when any thread waited at the write-watch asking's
    /// places: `ranges` `pack_u32x2(waits for pages another thread asks
    /// about, their µs)`, `lock_read` `pack_u32x2(µs at the ranges' lock,
    /// at the journal to read)`, `write_guards` `pack_u32x2(µs at the
    /// journal to note in, at the guards alone)`, `line` `pack_u32x2(the
    /// line's µs at all of them, the longest wait µs)`. `aux` bits 0-3 the
    /// longest's holder class (0 the line, 1 a kept thread, 2 other, 3 not
    /// known), bits 4-7 its place, bits 8-15 the waits (at most 255).
    AskWaits = 783, "ask_waits", ["ranges", "lock_read", "write_guards", "line"];
    /// Lane name-stalls, per wait of 8 ms or more at those places (8 a
    /// second at most): `us` `pack_u32x2(the wait µs, µs its holder had
    /// held it as the wait began)`, `holder` `pack_u32x2(the holder's
    /// thread id, its class)`, `place` the place (0 the pages asked about,
    /// 1 the ranges' lock, 2 the journal to read, 3 the journal to note
    /// in, 4 the guards alone), `waiter` the waiting thread's class. `aux`
    /// bits 0-3 the place, 4-7 the holder's class. `text`: the place, the
    /// holder's thread name and where it took it, where it was waited for.
    AskWaitLong = 784, "ask_wait_long", ["us", "holder", "place", "waiter"];
    /// Lane start-loss (2026-12-22; the GPU crate's `rt::setup`), once a
    /// launch, always: host ray tracing's one-time builder setup began (its
    /// passes, the empty top level's build and wait). `queue` where the
    /// empty top level is built (0 a queue of its own made and dropped for
    /// it, 1 the drawing queue, `MUD_RT_SETUP_QUEUE`), `early` 1 when set up
    /// before the swap chain is made (`MUD_RT_SETUP_QUEUE=early`), `presents`
    /// the swap chain's presents so far, `since_present_us` µs since the
    /// last one (`u64::MAX`: none yet).
    RtSetupBegin = 760, "rt_setup_begin", ["queue", "early", "presents", "since_present_us"];
    /// Lane start-loss: the setup's end. `outcome` 0 built, 1 failed (a call
    /// refused), 2 the device was lost during it (a lost device's fence
    /// reads `u64::MAX`, which the old check took as built), 3 the wait
    /// timed out (10 s), 4 not reached (no DXR interface, a pass not
    /// compiled, a buffer not made); `took_us`, `removed_reason` the
    /// device's removed reason as a u32 HRESULT (0: none), `queue` as 760.
    RtSetupEnd = 761, "rt_setup_end", ["outcome", "took_us", "removed_reason", "queue"];
    /// Lane start-loss, once, when the host device is lost (beside
    /// `device_lost_context`): `since_present_us` µs since the last
    /// Present call (`u64::MAX`: none), `status` that call's HRESULT as a
    /// u32 and the presents so far `pack_u32x2(status, presents)`,
    /// `present_fence` the present queue's fence `pack_u32x2(signalled,
    /// completed as last seen)` (0, 0 without `MUD_PRESENT_QUEUE`),
    /// `since_rt_setup_us` µs since host ray tracing's builder setup ended
    /// (`u64::MAX`: never set up). `aux` bit 0: the setup had begun and not
    /// ended; bit 1: the last Present that did not fail.
    DevicePresentLoss = 762, "device_present_loss", ["since_present_us", "status", "present_fence", "since_rt_setup_us"];
    /// Lane start-loss (`host::present`), each time (the first 64) a
    /// present's list could not be run on the swap chain's own queue
    /// (`MUD_PRESENT_QUEUE`'s submit refused): `count` so far, `frame`,
    /// `dropped` 1 when the frame's copy and Present were left out
    /// (`MUD_PRESENT_FALLBACK_GUARD`, on), 0 when the copy ran on the
    /// drawing queue (the guard off: the known device-loss recipe),
    /// `slot` the presenter's list slot (`u64::MAX`: none).
    PresentFallback = 763, "present_fallback", ["count", "frame", "dropped", "slot"];
    /// Lane gdfgcam (2026-12-22; the CMAC engine's `fgcamera`, ported from
    /// the AMD engine, which kept no such counts): frame generation's camera
    /// from the title's velocity pass (`MUD_FRAMEGEN_CAMERA`), the first read
    /// at once, then at most once a second, all counts so far: `read`
    /// velocity passes whose constants made a camera, `refused` those that
    /// did not (wrong size, unreadable, in a buffer the card owns, not the
    /// layout), `taken` upscaler dispatches that took a matching camera,
    /// `missed` dispatches that found none. `aux` bit 0 an AMD card, bit 1
    /// the first read.
    FgCamera = 850, "fg_camera", ["read", "refused", "taken", "missed"];
    /// Lane bb3 (2026-12-22, one engine for both makers; the CMAC engine's
    /// `blackbox::shape`): the submission shape, at the first present and
    /// again whenever it changes, and once more when the card is lost. Each
    /// port's state as the engine resolved it (its own reader, not the
    /// variable): `live` bit i set when port i of
    /// [`crate::detect::submit_shape::PORTS`] is in effect (the audit's
    /// order: send as prepared, fold sends, early heap feed, GPU detile,
    /// barrier merge, mip waves, reused marks, scoped present release,
    /// submit scopes, MMCSS relay), bit [`crate::detect::submit_shape::BIT_RT_HOST`]
    /// host ray tracing on (`CMAC_RT` not off), bit
    /// [`crate::detect::submit_shape::BIT_AMD_RT_REPLACE`] the seven
    /// ray-walking replacements in use; `known` the same bits for the states
    /// read (a later port's reader not yet reached, or not in the build,
    /// leaves its bit 0); `shader_opt` the translator's effective
    /// `CMAC_SHADER_OPT` passes (low 32 bits; bit 32: the switch was set;
    /// bit 33: split joins on, `CMAC_AMD_SPLIT_JOINS` as resolved; bits 34-36
    /// why, [`crate::detect::submit_shape::split_joins_why`], 0 not read; bit
    /// 37 the local shadow traces' LDS-trimmed builds taken,
    /// `CMAC_AMD_LDS_TRIM` as resolved, bits 38-40 why,
    /// [`crate::detect::submit_shape::amd_lds_trim_why`], 0 not read);
    /// `detail` `pack_u32x2(send as prepared's mode: 0 off, 1 report, 2
    /// live; the relay's priority: 0 MMCSS, 1 above normal, 2 unchanged)`.
    /// `aux` bit 0 an AMD card, bit 1 the card was lost (the last, from the
    /// loss). Note: the states as `NAME=on|off` lines.
    SubmitShape = 860, "submit_shape", ["live", "known", "shader_opt", "detail"];
    /// Lane bb3: the submission counts, once a second on `mud-bb` and once
    /// when the card is lost (counted where the host calls the queues):
    /// `per_frame_x10` `pack_u32x2(ExecuteCommandLists calls ×10 a frame,
    /// fence signals ×10 a frame)`, `calls` `pack_u32x2(the drawing queue's
    /// calls, the copy queue's)` in the window, `fences` `pack_u32x2(the
    /// drawing queue's last signalled value, the compute queue's)` (low 32
    /// bits), `copy` `pack_u32x2(the copy queue's last signalled value, the
    /// compute queue's calls)`. `aux` the window's frames (at most 0x3fff).
    SubmitCounts = 861, "submit_counts", ["per_frame_x10", "calls", "fences", "copy"];
    /// Lane gdfg2 (2026-12-22; the CMAC engine's GDFG side, ported from the
    /// AMD engine's `host::multi` gap frames): gap frames (`CMAC_GDFG_GAPS`
    /// or `MUD_FG_GAP_FILL`) over a window of about five seconds: `shown`
    /// gap frames shown (not counted as frame generation), `came_first` the
    /// title's next frame ready while one was made, `not_made` the passes
    /// declined (no stash of the game's motion, a format the card cannot
    /// store), `without` real frames shown without what one is made from (no
    /// HUD-less picture, a reset). `aux` the late line ×100 (1.25: 125).
    GdfgGaps = 870, "gdfg_gaps", ["shown", "came_first", "not_made", "without"];
    /// Lane gdfg2: GDFG's frame pacing over a window of about five seconds,
    /// as the AMD engine's `Spacing` line: `shown` pictures shown by the
    /// pacer, how far each step was off its due step in µs (`off_mean_us`,
    /// `off_p95_us`, `off_max_us`). `aux` bit 0 the AMD engine's pacing
    /// (`CMAC_GDFG_PACE`, ready first), bit 1 made on the compute lane
    /// (`CMAC_GDFG_ASYNC`).
    GdfgPace = 871, "gdfg_pace", ["shown", "off_mean_us", "off_p95_us", "off_max_us"];
    /// Lane gdfg2: GDFG's in-between frames on a compute queue of their own
    /// (`CMAC_GDFG_ASYNC` / `MUD_FRAMEGEN_ASYNC`), over a window of about
    /// five seconds: `jobs` made there, `late` not made within two title
    /// frames (shown without them), how long after the title's present they
    /// were made, the median and the most (`made_p50_us`, `made_max_us`).
    /// `aux` the queue's type (2 compute; 0 a direct queue, when the card
    /// would give no compute queue).
    GdfgLane = 872, "gdfg_lane", ["jobs", "late", "made_p50_us", "made_max_us"];
    /// Lane gdfg2: Anti-Lag 2's frame generation marks with GDFG
    /// (`CMAC_GDFG_ANTILAG_MARKS` / `MUD_ANTILAG_FG_MARKS`), counts over a
    /// window of about five seconds: `ends` end-of-frame marks, `generated`
    /// and `real` frame types, `refused` marks the driver refused.
    GdfgMarks = 873, "gdfg_marks", ["ends", "generated", "real", "refused"];
    /// Lane gdfgfix: what GDFG's presenting side put on the screen over a
    /// window of about five seconds: `generated` in-between pictures shown,
    /// `kept` the title's own pictures shown, `let_go` in-between pictures
    /// made for a frame but let go unshown (the title's next frame came first,
    /// or a true hitch), `frames` the title's frames generated for. `aux` bit
    /// 0 the AMD engine's pacing (`CMAC_GDFG_PACE`). With frames generated
    /// for and no in-between picture shown, frame generation shows nothing
    /// of its own (the first run's bug: about 30 shown a second of 30).
    GdfgShown = 874, "gdfg_shown", ["generated", "kept", "let_go", "frames"];
    /// Lane lightzones (the GPU crate's `cardzones::report`, 2026-12-23),
    /// each card-times window (about 5 s) while `CMAC_CARD_TIMES` measures,
    /// for each render phase of 1 ms a frame or more and any lighting phase:
    /// its heaviest kinds of work (8 at most), `text` "<phase> | <kind>"
    /// ([`crate::PHASE_PROGRAM_SEP`]; the kind a pipeline's programs by
    /// hash, the layer's own work, or the time between lists inside the
    /// phase), `aux` its rank in the phase (0 the heaviest), `us` µs a frame,
    /// `stretches_x10` its stretches ×10 a frame, `calls_x10` its draws and
    /// dispatches ×10 a frame, `frames` the window's frames.
    PhaseProgram = 890, "phase_program", ["us", "stretches_x10", "calls_x10", "frames"];
    /// Lane rtstate (the GPU crate's `rtstate::report`, 2026-12-23), with
    /// `CMAC_RT_STATE_LOG` only, once a texture: a texture the post effects
    /// or water render phases read (a title barrier entry to a shader-read
    /// layout) or draw to. `text` its log line, `aux` bits (1 typeless, 2
    /// its read entry widened on the host, 4 drawn to in the phase, 8 the
    /// layer copies from it, 16 into it, 32 castable list not empty, 64 the
    /// layer's shaders read it, 128 a read entry seen), `format` the host
    /// DXGI format, `flags` the host resource flags, `layouts` the title's
    /// read layout << 32 | the host's, `access` the same of the access
    /// (both `u64::MAX` with no read entry).
    RtStateTexture = 895, "rt_state_texture", ["format", "flags", "layouts", "access"];
    /// Lane rtstate, each window (about 5 s) with `CMAC_RT_STATE_LOG`: title
    /// texture entries to a shader-read layout the host was given another
    /// layout or access for (the widening to GENERIC_READ with COPY_SOURCE),
    /// ×10 a frame; of them on render-target or depth textures; of them in
    /// the post effects and water phases; the window's frames.
    RtStateWidened = 896, "rt_state_widened", ["widened_x10", "on_targets_x10", "in_post_water_x10", "frames"];
    // -- The learning plan (2026-12-23): the shader tuning (Systems B and C,
    // codes 862-869 and 875-881) and the streaming library (Phase 0 and
    // System A, 897-906). Every layout is a pure struct of
    // `crate::payload::learning` (`event()` packs, `of()` unpacks); the engine
    // and the detectors use those, never their own shifts. --
    /// Self-tuning (B5): a program's variant chosen, and at start one per
    /// choice loaded from the saved choices or a starting pack. `text` the
    /// program's hash (then ` | ` and the variant's knobs as words);
    /// `program` its [`crate::payload::hex_key`]; `us_x10` the original's
    /// and the chosen one's median µs ×10 a frame; `proof` compares passed,
    /// scenes, runs and duel frames a side; `spread` the variant's MAD µs ×10
    /// and the margin over the spread ×10. `aux` the knob kind and value, a
    /// starting pack, loaded, whole-frame checked, an NVIDIA card
    /// ([`crate::payload::learning::TuningChoice`]).
    TuningChoice = 862, "tuning_choice", ["program", "us_x10", "proof", "spread"];
    /// Self-tuning (B5): a variant dropped. `offset` the first differing
    /// byte (`u64::MAX` none), `where` the output that differed and the
    /// compares passed before it, `us_x10` the original's and the variant's
    /// µs ×10. `aux` the knob, the reason, in use when dropped
    /// ([`crate::payload::learning::TuningReject`]).
    TuningReject = 863, "tuning_reject", ["program", "offset", "where", "us_x10"];
    /// Learned constants (C1): a specialized version adopted or dropped.
    /// Counts only, never a learned value: fields and bytes written in, the
    /// instruction count before and after, the original's and the
    /// specialized µs ×10 ([`crate::payload::learning::ConstSpecialize`]).
    ConstSpecialize = 864, "const_specialize", ["program", "fields", "instructions", "us_x10"];
    /// The automatic group-memory trim (C2), at the end of the preparation
    /// before the world and at exit, fresh translations only: programs
    /// trimmed and looked at, KiB saved and programs kept whole, the top two
    /// programs' groups a unit before and after, the top program's key
    /// ([`crate::payload::learning::LdsAutoTrim`]).
    LdsAutoTrim = 865, "lds_auto_trim", ["programs", "kib", "groups", "top"];
    /// A tuning session's start and end (B5/B6): hot list, chosen, rejected,
    /// waiting; the program under test; shadow checks and their card ms; the
    /// session's frames. `aux` the kind, the end and why, the tune mode
    /// ([`crate::payload::learning::TuningSession`]).
    TuningSession = 866, "tuning_session", ["programs", "now", "checks", "frames"];
    /// The exactness check's progress on the card (B3), every 10 s for the
    /// program under test and at each verdict: compares matched and
    /// differed, a check's and a restore's µs, scenes, runs and the
    /// program's places covered and seen
    /// ([`crate::payload::learning::TuningCheck`]).
    TuningCheck = 867, "tuning_check", ["program", "compares", "cost_us", "cover"];
    /// Learned constants' guard (C1), each minute while a specialized
    /// version is in use: checks and misses (counted at submission), the
    /// doubles (guarded dispatches recorded both ways, on the recording
    /// threads), frames and guard µs. Counts only
    /// ([`crate::payload::learning::ConstGuard`]).
    ConstGuard = 868, "const_guard", ["checks", "misses", "doubles", "frames"];
    /// Tuning's crash watch and saved-choice file (B8), at start and on each
    /// action: the marked program, choices kept and dropped, bad marks kept
    /// and dropped, the identity's hash. `aux` what, the last end, unclean
    /// ends in a row ([`crate::payload::learning::TuningSafety`]).
    TuningSafety = 869, "tuning_safety", ["program", "choices", "bad_marks", "identity"];
    /// One tuned translation made (B1, not a cache hit): the knob vector as
    /// B1 packs it, what the translator did with each knob and a refusal,
    /// group memory before and after
    /// ([`crate::payload::learning::TuneTranslate`]).
    TuneTranslate = 875, "tune_translate", ["program", "knobs", "outcome", "lds"];
    /// The variants made at the end of the preparation (B2): programs in
    /// the table, pipelines made, made late, refusals by reason (8 × 8 bits)
    /// ([`crate::payload::learning::TuneSiblings`]).
    TuneSiblings = 876, "tune_siblings", ["programs", "made", "late", "refused"];
    /// A program's slot changed (B2): from and to, the frame, the reason
    /// ([`crate::payload::learning::TuneSlot`]).
    TuneSlot = 877, "tune_slot", ["program", "slots", "frame", "reason"];
    /// The exactness check's cost (B3), each minute while checking: checks
    /// and copies, refusals (layout, too big for the root or the table, the
    /// arena), MiB copied, checks lost
    /// ([`crate::payload::learning::TuningCheckCost`]).
    TuningCheckCost = 878, "tuning_check_cost", ["checks", "refused", "mib_copied", "lost"];
    /// A timing duel's verdict (B4): the arms' median ns, the ratio and its
    /// spread, the quads and frames an arm. `aux` the result and the variant
    /// ([`crate::payload::learning::TuningDuel`]).
    TuningDuel = 879, "tuning_duel", ["program", "ns", "spread", "quads"];
    /// A timing duel's dropped samples (B4): incomplete, spoiled, repeated,
    /// overflowed; mixed and queues seen; the MAD ×1e5
    /// ([`crate::payload::learning::TuningDuelDrops`]).
    TuningDuelDrops = 880, "tuning_duel_drops", ["program", "drops", "mixed", "mad_x1e5"];
    /// The whole-frame confirmation (B4): the frame's median µs ×10 without
    /// and with the winners, the ratio and quads, programs kept and dropped
    /// ([`crate::payload::learning::TuningConfirm`]).
    TuningConfirm = 881, "tuning_confirm", ["without_us_x10", "with_us_x10", "ratio", "programs"];
    /// Phase 0: streaming at a hitch, a slow frame or a control frame,
    /// recorded just after its frame's record (match it by `frame`, not by
    /// time): late reads, the oldest waiting read and the longest finished,
    /// unpacking and rearranging µs, how reads were served
    /// ([`crate::payload::learning::StreamAtHitch`]).
    StreamAtHitch = 897, "stream_at_hitch", ["reads", "longest_us", "work_us", "served"];
    /// The library each minute and at the stop (AMD, or NVIDIA with its part
    /// on): store hits and misses, entries and MiB, PC-layout hits, the hit
    /// rate this run and the last runs
    /// ([`crate::payload::learning::LibraryMinute`]).
    LibraryMinute = 898, "library_minute", ["lookups", "size", "pc_layout", "runs"];
    /// The area map (A3) at each fold and at the end: counts only, never a
    /// position, a cell id or a key
    /// ([`crate::payload::learning::AreaLearned`]).
    AreaLearned = 899, "area_learned", ["cells", "keys", "file_kib", "run"];
    /// Loading ahead (A4) each minute: warm hits, store hits not warm, MiB
    /// read ahead, MiB never used ([`crate::payload::learning::PrefetchMinute`]).
    PrefetchMinute = 900, "prefetch_minute", ["warm_hits", "store_not_warm", "mib_read", "mib_waste"];
    /// The library's upkeep (A1): each eviction batch, compaction, torn tail,
    /// reset or cap change ([`crate::payload::learning::LibraryUpkeep`]).
    LibraryUpkeep = 901, "library_upkeep", ["entries", "mib", "coldest", "ms"];
    /// Loading ahead (A4), with each 900: raced and bad records, pauses by
    /// reason, the warm set and its budget, ticks
    /// ([`crate::payload::learning::PrefetchMore`]).
    PrefetchMore = 902, "prefetch_more", ["raced", "pauses", "set", "ticks"];
    /// Phase 0's streaming cost each minute: reads and late reads, where the
    /// late reads' time went (‰), submit-to-done p50 and p99, rearranging on
    /// the CPU ([`crate::payload::learning::StreamCostMinute`]).
    StreamCostMinute = 903, "stream_cost_minute", ["reads", "late_split", "latency_us", "detile"];
    /// The PC-layout copy (A2) turned itself off, once: the reason, the
    /// first differing offset, the subresource, the format
    /// ([`crate::payload::learning::LibraryDetiledOff`]).
    LibraryDetiledOff = 904, "library_detiled_off", ["reason", "offset", "subresource", "format"];
    /// A reset of the learning at start (A1 reads A5's marker): what, MiB,
    /// its age in days, by whom ([`crate::payload::learning::LearningReset`]).
    LearningReset = 905, "learning_reset", ["what", "mib", "age_days", "by"];
    /// Loading ahead (A4) at start and on a change: on or why off, the
    /// budget, the last runs' hit rates, this run's number
    /// ([`crate::payload::learning::PrefetchState`]).
    PrefetchState = 906, "prefetch_state", ["why", "budget_mib", "runs", "run"];
    /// Lane idle-host (the GPU crate's `host::copy_line`, 2026-12-23), each
    /// frame line (about 5 s), always: how host submissions stood against the
    /// copy queue. `waits` `pack_u32x2(placed ×10 a frame, not reached ×10 a
    /// frame)`: submissions put behind copies they were not behind yet, and of
    /// them those whose copies the copy queue had not finished (a wait went on
    /// the queue); `skips` `pack_u32x2(busy ×10, live ×10)` a frame: the fed
    /// heap's early sends left out (the submission lock taken; earlier
    /// submissions still on the card); `card_us` `pack_u32x2(µs a frame, of it
    /// µs behind the present)` the graphics queue stood sent and not begun
    /// behind a wait for the copy queue, from the last `CMAC_CARD_TIMES`
    /// window (0 0 without it); `frames` the window's frames. `aux` bit 0
    /// `CMAC_CARD_TIMES` on, bit 1 `CMAC_FEED_EARLY_LIVE` on, bit 2 an AMD card.
    CopyWaits = 920, "copy_waits", ["waits", "skips", "card_us", "frames"];
    /// Lane idle-host (the GPU crate's `host::present_block`, 2026-12-23): a
    /// swap chain Present call that took 8 ms or more. `present_us` the whole
    /// call, `lock_us` of it the wait for the graphics queue's lock before the
    /// call, `buffers` the swap chain's back buffers, `sync` `pack_u32x2(sync
    /// interval, present flags)`. `aux` bit 0 made under the graphics queue's
    /// lock, bit 1 on a present queue of its own, bit 2 frame generation's
    /// present (`crate::dlssfg`), bit 3 an AMD card. The mouse's state is the
    /// last `mouse_yield` (665) before it.
    PresentBlock = 921, "present_block", ["present_us", "lock_us", "buffers", "sync"];
    /// Lane idle-timing (the GPU crate's `rec::line`, 2026-12-23, idle-gap
    /// plan M2), every run, each window of about 5 s: the title's host lists
    /// a frame. `submitted_x10` those submissions had ×10; `left_x10` those
    /// left out with nothing but state recorded ×10 (low half) and the empty
    /// lists `CMAC_DEBUG_EXTRA_LISTS` added ×10 (high half); `barriers_x10`
    /// those sent with barriers alone ×10; `runs` the runs of 2 or more of
    /// those next to each other among a submission's title lists ×10 (low
    /// half) and the longest run (high half). `aux` the window's frames
    /// ([`AUX_FRAMES`]), with [`AUX_SWITCH`] where the extra lists were on.
    HostLists = 922, "host_lists", ["submitted_x10", "left_x10", "barriers_x10", "runs"];
    /// Lane idle-barriers (the CMAC engine's `barriers::tally`, 2026-12-23), each window (about
    /// 5 s), every build: the layer's own waits around its copies on the card, a frame ×10, two to
    /// a word (high 32 bits, low 32 bits): recorded naming every stage on a side (full) and
    /// narrower; recorded as buffer barriers (`CMAC_SCOPED_BARRIERS`) and pairs made one
    /// (`CMAC_COPY_BATCH_BARRIERS`); asked for at copies of buffers (and elsewhere) and into
    /// textures; at copies of textures into buffers and into readback blocks.
    CopyWaitsOurs = 930, "copy_waits_ours", ["full_narrow_x10", "scoped_paired_x10", "buffers_into_textures_x10", "textures_blocks_x10"];
    /// Lane idle-barriers, each window: the title's texture barrier entries passed ×10 a frame,
    /// those given COPY on the host ×10, of them those whose sync named graphics stages alone ×10,
    /// the window's frames.
    ReadWidenedOurs = 931, "read_widened_ours", ["entries_x10", "widened_x10", "graphics_only_x10", "frames"];
    /// Lane idle-barriers, each window: the ray-tracing structure build calls and their builds ×10
    /// a frame (high, low 32 bits); their barrier calls and the global unordered access barriers
    /// among them ×10 (high, low); the trailing barriers `CMAC_RT_BARRIER_FOLD` left out ×10; the
    /// window's frames.
    RtBuildBarriers = 932, "rt_build_barriers", ["calls_builds_x10", "barriers_globals_x10", "folded_x10", "frames"];
    /// Lane idle2-copy (the CMAC engine's `cardzones::report`, 2026-12-23, idle-2 plan 2c), each
    /// `CMAC_CARD_TIMES` window: the graphics queue's time between lists in eight parts, each as
    /// µs a frame and stretches ×10 a frame, two parts to a word (`pack_u16x4(µs, ×10, µs, ×10)`):
    /// `copyback_wait` after the copies back at a submission behind a wait for the copy queue,
    /// and at one with no wait; `copyback_inside` after the copies back inside their submission,
    /// and after the read-backs of the timestamps at a submission; `other` after any other list
    /// at a submission, and after the present's copy; `calls` inside a submission at a call after
    /// its first, and inside one call. `aux` the window's frames.
    CopyBoundary = 940, "copy_boundary", ["copyback_wait", "copyback_inside", "other", "calls"];
    /// Lane idle2-copy (the CMAC engine's `host::copylane`, idle-2 plan M0), each window with
    /// `CMAC_CARD_TIMES` or `CMAC_COPY_LATENCY`: when the copy queue finished what a host
    /// submission was put behind, timed from the wait placed on the graphics queue, ×10 a frame
    /// `pack_u16x4(<100 µs, <250, <500, <1000)`; `late` `pack_u16x4(1 ms or more, reached when the
    /// wait would have been placed (no wait), not seen in 1 s, 0)` ×10 a frame; `lead`
    /// `pack_u32x2(mean µs from the copy fence's signal to the wait, p90 µs from the signal to
    /// done)`; `sends` `pack_u32x2(mean KB a fence signal, largest KB)`. `aux` the window's frames.
    CopyLatency = 941, "copy_latency", ["after_wait_x10", "late_x10", "lead", "sends"];
    /// Lane idle2-copy (`host::copylane`), each window, every build: the host submissions put
    /// behind the copy queue ×10 a frame by where (`placed` `pack_u16x4(the title's submission, the
    /// card copies' compare, tile mappings, tile unmaps)`, `placed2` `pack_u16x4(the present's
    /// copy, a submission waited for at once, CMAC_AMD_COPY_POLL hits, misses)`), and of them
    /// those the copy queue had not reached (a wait on the queue): `waited` as `placed`, `waited2`
    /// `pack_u16x4(the present's, waited for at once, polls skipped by a guard, µs spun a frame)`.
    /// `aux` the window's frames.
    CopyWaitSites = 942, "copy_wait_sites", ["placed", "placed2", "waited", "waited2"];
    /// Lane idle2-copy (`copyback`, idle-2 plan K1), each window, every build: the copies back
    /// behind submissions a frame: `lists` `pack_u32x2(lists ×10, texture copies ×10)`,
    /// `texture_bytes` bytes a frame, `objects` `pack_u32x2(readback object copies ×10, their
    /// ranges ×10)`, `object_bytes` bytes a frame. `aux` the window's frames (low 12 bits) and
    /// bit 12 CMAC_AMD_COPYBACK_ORDER on, bit 13 CMAC_AMD_COPY_POLL on, bit 14
    /// CMAC_AMD_BUDGET_QUIET on, bit 15 an AMD card.
    CopybackBytes = 943, "copyback_bytes", ["lists", "texture_bytes", "objects", "object_bytes"];
    /// Lane idle2-copy (`host::HostList::card_budget_out`, idle-2 plan B-M3), each window, every
    /// build: lists closed with a clamped indirect budget ×10 a frame, of them those whose
    /// 40-byte copy back of the budget's notes was left out (`CMAC_AMD_BUDGET_QUIET`) ×10, the
    /// window's frames, 0. `aux` as `copyback_bytes`'.
    BudgetQuiet = 944, "budget_quiet", ["closes_x10", "quiet_x10", "frames", "spare"];
    /// Lane idle2-lists (the CMAC engine's `host::carrying::line`, 2026-12-23), once a run:
    /// whether the title recordings of a submission share host lists (`CMAC_CARRIERS`).
    /// `aux` bit 0 asked for, bit 1 on, bit 2 an AMD card; `text` why it was refused (none
    /// where it was not); `refusal` the reason's code (0 none, 1 a diagnostics build, 2
    /// `CMAC_GPU_TIMING`, 3 `CMAC_D3D12_DRED`); `dred` `CMAC_D3D12_DRED`'s mode (0 off, 1 the
    /// layer's per-draw notes, 2 `hw`, the runtime's data alone).
    CarriersState = 945, "carriers_state", ["refusal", "dred", "", ""];
    /// Lane idle2-lists, each carriers line with carriers on: title recordings ×10 a frame, host
    /// lists that took them ×10, small ones held for their submission ×10 (low half) and those
    /// that joined a list begun before them ×10 (high half), those parted at a wait or a write
    /// ×10 (low) and lists left open closed with nothing after them ×10 (high). `aux` the
    /// window's frames ([`AUX_FRAMES`]).
    CarriersWindow = 946, "carriers_window", ["recordings_x10", "lists_x10", "held_joined_x10", "parted_unused_x10"];
    /// Lane idle2-lists (the CMAC engine's `rec::line`, every run, the window of `host_lists`,
    /// 905): what the title's host lists sent hold, a frame ×10: all sent, those with a title draw
    /// or dispatch, those with commands but no title draw (copies, clears, resolves, and the
    /// layer's own ray tracing builds, their dispatches and detiling), those with barriers
    /// alone (low half) and what `CMAC_DEBUG_EXTRA_LISTS`' lists held (high half: 0 none, 1
    /// nothing, 2 one 4-byte copy, `CMAC_DEBUG_EXTRA_LISTS_COPY`). `aux` as in 905.
    ListShapes = 947, "list_shapes", ["sent_x10", "drawn_x10", "commands_x10", "barriers_extra"];
    /// Lane idle2-rtbar (the CMAC engine's `barriers::tally`, 2026-12-23), each window (about 5 s),
    /// AMD cards alone: the ray-tracing build calls a frame ×10, four 16-bit fields to a word
    /// (highest first). `adjacent` right behind another call's builds, of them joinable, joined
    /// (`CMAC_AMD_RT_JOIN_CALLS`), and calls building bottom and top levels together; `by_a` and
    /// `by_b` what came between the call before and the call (a command, a barrier, a title barrier,
    /// a title dispatch; a copy wait, the call's own uploads), then the calls first on their list
    /// and the held barriers recorded at the next command; `frames` the window's frames (low 32
    /// bits) and the switches (high 32: bit 0 join, bit 1 `CMAC_RT_SCOPED` in force, bit 2
    /// `CMAC_AMD_COPY_RUNS`).
    RtJoin = 950, "rt_join", ["adjacent_joinable_joined_mixed", "by_a", "by_b_fresh_recorded", "frames"];
    /// Lane idle2-rtbar, each window, AMD cards alone, a frame ×10, 16-bit fields: why adjacent
    /// calls were not joinable (top level, decode, compacted size, layer scratch; ranges met,
    /// barrier shape), then the build calls and the title's build calls; the title's rehydrate and
    /// copy calls, the trailing barriers left out (`CMAC_RT_BARRIER_FOLD`), the builds; `frames` as
    /// in `rt_join`.
    RtJoinWhy = 951, "rt_join_why", ["top_decode_post_scratch", "overlap_shape_calls_titlebuilds", "rehydrates_copies_folded_builds", "frames"];
    /// Lane idle2-rtbar, each window, AMD cards alone, a frame ×10: the counted `Barrier` calls and
    /// those right after another with no command between (32-bit halves); the title's legacy
    /// barrier calls, their transitions, those with 2 or more, the split first halves dropped
    /// (16-bit fields); copies on the card alone, right after another, of those touching no byte of
    /// the run's, runs of 2 or more (16-bit fields); the window's longest run ×10 (bits 48-63), the
    /// pairs of waits `CMAC_AMD_COPY_RUNS` left out (bits 32-47) and the frames (low 32 bits).
    BarrierRuns = 952, "barrier_runs", ["calls_back_to_back_x10", "legacy_calls_transitions_multi_begin", "copies_pairs_free_runs", "longest_dropped_frames"];
    /// Lane idle2-pacing (the GPU crate's `antilag`, 2026-12-23), each window of about 5 s while
    /// Anti-Lag 2 is given to the driver (AMD cards only: the driver's extension): `calls` the
    /// driver's `Update` calls (the game ticks' and frame generation's marks), `update_us` the µs
    /// spent inside them (the driver's sleep before the tick), `longest_us` the longest call,
    /// `over_1ms` the calls of 1 ms or more. `aux` bit 0 the last mode given was on, bit 1 GDFG's
    /// marks among the calls, bits 2.. the window's seconds.
    AntiLagUpdate = 955, "antilag_update", ["calls", "update_us", "longest_us", "over_1ms"];
    /// Lane idle2-pacing (the GPU crate's `submitzones`, 2026-12-23; AMD cards only,
    /// `CMAC_PREP_PLACES`): a frame of the hitch threshold (`CMAC_HITCH_MS`, 65 ms) or more, outside
    /// the startup compile, with where its submissions' preparing went: `frame`
    /// `pack_u32x2(the frame's interval µs, its preparing µs)`, `top1` and `top2`
    /// `pack_u32x2(place, µs)` the two heaviest preparing stages, `other` `pack_u32x2(place, µs)`
    /// the heaviest place outside preparing (waits, the title's calls). Places are the indices of
    /// [`crate::detect::pacing::PLACES`]. Self time on the submitting threads, summed over threads.
    /// `aux` the frame's submissions (at most 0x7fff).
    PrepPlaces = 956, "prep_places", ["frame", "top1", "top2", "other"];
    /// Cut plan T7 (the CMAC engine's `queues::handoffs_report`, 2026-12-25), each window of
    /// `CMAC_CARD_TIMES`' report (about 5 s), any build: the hand-offs between the two host queues
    /// a frame ×10, four 16-bit fields to a word (`payload::pack_u16x4`, saturating). `queued_x10`
    /// graphics submissions prepared, graphics sent, compute prepared, compute sent;
    /// `graphics_waits_x10` the graphics queue's waits for compute flights by reason: the title's
    /// value waits, a texture or range both touch, a send, could not tell; `compute_waits_x10` the
    /// compute queue's waits for the graphics queue by the same four; `more_x10` waits for a title
    /// list's wait for earlier work on graphics and on compute, compute's waits for the relay's
    /// fetch, settles with compute flights in the air. `aux` the window's frames ([`AUX_FRAMES`]).
    QueueHandoffs = 959, "queue_handoffs", ["queued_x10", "graphics_waits_x10", "compute_waits_x10", "more_x10"];
    /// The cut plan's tooling (the CMAC engine's `cutdiag::reuse`, 2026-12-25; AMD cards with
    /// `CMAC_CUT_DIAG`), each window (about 5 s), G-K4: title memory the phase-78 ray-tracing builds
    /// read, build into or use as scratch, met by the title's work in the watched phases (23-26, 40,
    /// 74-77, 79-82; bit i of a mask is the i-th of them). `frames_builds_calls`: the frames met, of
    /// them with builds, build calls ×10 a frame in phase 78 and elsewhere (16 bits each, highest
    /// first); `phase_masks`: the phases whose writes met the builds' inputs, whose uses met their
    /// structures or scratch, whose reads met what phase 78's title work wrote, whose writes met
    /// what it used (16 bits each); `frames_meeting`: frames met so by any phase, the same four;
    /// `touches_x10`: buffer ranges seen ×10 a frame in the watched phases (high 32) and in phase
    /// 78's title work (low 32). Buffers alone; a lower bound.
    CutReuse = 960, "cut_reuse", ["frames_builds_calls", "phase_masks", "frames_meeting", "touches_x10"];
    /// The cut plan's tooling (`cutdiag`, AMD cards with `CMAC_CUT_DIAG`), each window, G-K8: ray
    /// tracing build calls kept apart by their index or position decode ×10 a frame; of them right
    /// behind another call's builds with the decode alone in the way ×10; of those, the ones that
    /// would pass the join's other checks and its range check ×10; the window's frames.
    CutRtDecode = 961, "cut_rt_decode", ["decode_calls_x10", "adjacent_x10", "would_fit_x10", "frames"];
    /// The cut plan's tooling (`cutdiag::indirect`, AMD cards with `CMAC_CUT_DIAG`), each window, one
    /// per render phase with indirect mesh executions (`aux` the phase, 255 none named), G-K6 step 1:
    /// executions ×10 a frame (high 32) and those whose records follow the execution before ×10
    /// (low 32); of the pipeline before ×10, runs of one pipeline ×10, the longest run, record
    /// count 0 ×10 (16 bits each); sent nothing at the graphics bind point since the execution
    /// before ×10, root constants ×10, root views ×10, tables ×10 (16 bits each); arguments in the
    /// PC's memory (`pcb`/`pcw`) ×10 (high 32) and the window's frames (low 32).
    CutIndirect = 962, "cut_indirect", ["calls_adjacent_x10", "runs_x10", "sent_x10", "pc_args_frames"];
    /// The cut plan's tooling (`cutdiag::twins`, AMD cards with `CMAC_CUT_DIAG`), each window, one per
    /// depth texture with a twin seen (`aux` its number in the run), L-K6 and PO-M1: copies out of
    /// the twin, into it and left out idle ×10 a frame, and the out/in pairs (16 bits each);
    /// writable DSV binds, read-only DSV binds and clears between an out and its in (summed over
    /// the pairs) and the frames (16 bits each); ins whose stencil checksum was compared with the
    /// out before (high 32) and of them the same bytes (low 32); width, height, host format, flags
    /// (bit 0 a stencil twin, bit 1 a depth-plane twin; 16 bits each).
    CutTwin = 963, "cut_twin", ["outs_ins_idle_pairs", "between_frames", "compared_same", "shape"];
    /// The cut plan's tooling, once a run with `CMAC_CUT_DIAG` (AMD): `stencil_ref` 1 where the card
    /// takes SV_StencilRef from a pixel shader (`PSSpecifiedStencilRefSupported`), L-K6.
    CutCaps = 964, "cut_caps", ["stencil_ref", "", "", ""];
    /// The cut plan's tooling (`cutdiag::bake`, AMD cards with `CMAC_CUT_DIAG`), each window, one per
    /// watched program dispatched (the ACES LUT bake c381deaed1adb29e), PO-K3: the program; its
    /// dispatches (high 32) and the frames with one (low 32); those with the inputs of the dispatch
    /// before (high 32) and the distinct inputs (low 32); the last inputs' checksum (root
    /// arguments, the title memory at root views and tables, the group counts).
    CutBake = 965, "cut_bake", ["program", "dispatches_frames", "same_distinct", "inputs_sum"];
    /// The cut plan's tooling (`cutdiag::groups`, AMD cards with `CMAC_CUT_DIAG`), each window, one per
    /// program whose indirect dispatch records were read back from the card (phase 11's, and
    /// HeatHaze 731a anywhere; `aux` its phase), T8 / P11-N1: the program; frames read back (high
    /// 32) and groups a frame (low 32); the largest frame's groups (high 32) and the largest x of a
    /// record (low 32); frames over twice the mean (high 32) and records a frame (low 32).
    CutGroups = 966, "cut_groups", ["program", "frames_groups", "largest_x", "over_records"];
    /// The cut plan's tooling (`cutdiag::groups`, with `CMAC_CARD_TIMES` and `CMAC_CUT_DIAG`, AMD): a card
    /// stretch of 2 ms or more whose mark names a program, T8 / P11-N1: the program, the stretch in
    /// µs, the program's groups in the latest frame read back, the frame the stretch landed in.
    CutStretch = 967, "cut_stretch", ["program", "us", "groups", "frame"];
    /// The cut plan's tooling (`cutdiag::quads`, AMD cards with `CMAC_CUT_DIAG`), each window, one per pixel
    /// program listed whose draws had a quad sample mask leaving out pixels, G-P7-I2: the program;
    /// draws with the variant, whole, hidden while it is made ×10 a frame and the frames (16 bits
    /// each, highest first); draws by pixels enabled 1 to 4 ×10 a frame (16 bits each); by none.
    CutQuads = 968, "cut_quads", ["program", "drawn_frames", "by_pixels", "no_pixel_x10"];
    /// The cut plan's tooling (`cutdiag::present`, AMD cards with `CMAC_CUT_DIAG`), each window, PO-M8:
    /// the most taken present path's bits (whole 1, panel 2, apart 4, warped 8, planes over from
    /// bit 4; high 32) and its presents (low 32); the second's the same; the paths seen (high 32)
    /// and the frames (low 32); all presents.
    CutPresent = 969, "cut_present", ["first_path", "second_path", "paths_frames", "presents"];
    /// L-K6 of the cut plan (the CMAC engine's `twinfast`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_TWIN_CLEAN` or `CMAC_AMD_TWIN_STENCILREF`), each window (about 5 s): copies into a
    /// stencil twin left out because the twin held the bytes (high 32) and kept (low 32); kept for
    /// no copy out in the list, a layout that can write the depth texture, a command writing either
    /// side, a depth bind (16 bits each, highest first); kept for an alias pool member taken into
    /// use, a range; copies out drawn by SV_StencilRef, left to the buffer copies (16 bits each);
    /// the frames (high 32) and the switches (bit 0 the clean flag, bit 1 SV_StencilRef).
    TwinCut = 975, "twin_cut", ["skipped_kept", "kept_why", "alias_range_drawn_copied", "frames_switches"];
    /// Cut plan G-K4 / X10 (the CMAC engine's `rtq::line`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_RT_BUILD_QUEUE`), each host lists' window: the phase-78 structure builds moved to
    /// the second host queue a frame ×10, four 16-bit fields to a word (`payload::pack_u16x4`,
    /// saturating). `calls_x10` build calls recorded on a side list, kept inline, side lists sent to
    /// the second queue, run inline at their submission; `kept_x10` kept for another phase, a
    /// rehydrate, a compute list, a path not covered; `kept_more_x10` kept for no scratch of the
    /// title's, memory the reuse counter cannot see, no host list or one a carrier shares (one field), then
    /// the graphics lists run beside
    /// the builds before the wait; `waits_x10` the graphics queue's waits for the builds placed
    /// before a list reading or writing structures, one of another phase, a side list kept, and
    /// their sum. `aux` the window's frames ([`AUX_FRAMES`]).
    RtBuildQueue = 979, "rt_build_queue", ["calls_x10", "kept_x10", "kept_more_x10", "waits_x10"];
    /// Cut plan X6 (the CMAC engine's promoted constant views by program, `CMAC_AMD_PROMOTE_CBVS`,
    /// 2026-12-25; AMD cards). `aux` [`AMD_PROMOTE_TOLD`]: a program the translator took, `text` why
    /// it was left as it was ("" where it was not); the program; its promoted views (high 32) and
    /// its root signature's DWORDs (low 32); the first view's table root parameter (high 32) and
    /// entry (low 32); the end of the first view's fixed reads (high 32) and the views it reads at
    /// computed offsets (low 32). `aux` [`AMD_PROMOTE_PAST`]: a bind of such a view shorter than the
    /// program's fixed reads (bound with zeros after its bytes, where the unpromoted read gives the
    /// bytes behind them: a picture risk); 0; the binds so far; the place as above; the reads' end
    /// (high 32) and the view's size (low 32).
    AmdPromoteCbvs = 981, "amd_promote_cbvs", ["program", "views_dwords", "place", "end_size"];
    /// X9 of the cut plan (the CMAC engine's `barriercut`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_GLOBAL_UAV_AFTER`, `CMAC_AMD_WINDOW_MASK_ONCE` or `CMAC_AMD_HEATHAZE_UNSPLIT`), each
    /// window (about 5 s): X9a's title global barriers given unordered access after (high 32) of those
    /// passed (low 32); X9c's distant window waits left out (high 32) and kept (low 32); PO-K4's
    /// HeatHaze dispatches run in one part, kept in parts for no render size, kept over the bound,
    /// the last bound (16 bits each, highest first, saturating); the frames (high 32) and the
    /// switches (bit 0 X9a, bit 1 X9c, bit 2 PO-K4).
    BarrierCut = 983, "barrier_cut", ["uav_widened_passed", "window_skipped_kept", "haze_one_nosize_over_bound", "frames_switches"];
    /// Cut plan X5 (the CMAC engine's `tune::siblings::forced_chosen`, 2026-12-25; AMD cards with a
    /// `CMAC_TUNE_FORCE` entry of place's first-lane form, knob word bits 22-23 = 3): once a forced
    /// program's sibling runs, what its translation did to the first-lane reads of its heap indices
    /// (`cmac_shader::emit::tune_first_lane_note`): `placed` moved out of loops to a common
    /// dominator, `merged` gone into such a read (the same read, once), `left` where they were.
    /// Every read is kept.
    TuneFirstLane = 980, "tune_first_lane", ["program", "placed", "merged", "left"];
    /// Cut plan PO-K1 step 3 (the CMAC engine's `tune::siblings::forced_chosen`, 2026-12-25; AMD
    /// cards with a `CMAC_TUNE_FORCE` entry of hoist's view-read form, knob word bits 20-21 = 1 and
    /// bit 31): once a forced program's sibling runs, what its translation did to its texel reads
    /// of shader-resource views (`cmac_shader::emit::tune_view_read_note`): `reads` moved out of
    /// loops (each once), `moves` their moves (one a loop of a nest), the knob word. Every read is
    /// kept, once, before its loop.
    TuneViewReads = 988, "tune_view_reads", ["program", "reads", "moves", "knobs"];
    /// Cut plan X8 / L-K9 (the CMAC engine's `shader_replace`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_REGS_6D7F`), once as the replacements are read: whether replacement
    /// 6d7fe7745ab9c6d8 (RaytraceVBuffer) runs its register-step build (`amd-regs-6d7f/`, the
    /// same values, 123 -> 113 VGPRs on gfx1100): `taken` 1 or 0, `wide` 1 when the 2M-slot
    /// heap's build came too, `why` 1 taken, 2 no build, 3 bindings differ, 4 no such replacement.
    AmdRegs6d7f = 990, "amd_regs_6d7f", ["program", "taken", "wide", "why"];
    /// Cut plan PO-K7 (the CMAC engine's `tune::siblings::forced_chain_made`, 2026-12-25; AMD
    /// cards with a `CMAC_TUNE_FORCE` entry naming a rewrite chain, `<program>=r<chain>`): once a
    /// forced program's sibling is made with the translator's exact rewrite chain, the program, the
    /// chain's word (one rule id a byte from the low byte up: 9 `lds-index-split`), the sites the
    /// rules rewrote, and the module's cost before (high 32) and after (low 32, saturating). The log
    /// line names the sites by rule. Every value of the program is kept.
    TuneForcedChain = 993, "tune_forced_chain", ["program", "chain", "sites", "cost_before_after"];
    /// Cut plan PO-K8 (the CMAC engine's `tune::siblings::forced_chosen`, 2026-12-25; AMD cards with
    /// a `CMAC_TUNE_FORCE` entry of the place knob's atomic merge, knob word bit 2 with place's
    /// bits): once a forced program's sibling runs, what its translation did to its splat's
    /// no-return atomics (`cmac_shader::emit::tune_atomic_merge_note`): `pairs` pairs of sites (a
    /// texel's and its right-hand neighbour's) merged across neighbouring lanes where their
    /// addresses meet, `reads` the cross-lane reads made for them, the knob word (each pair covers
    /// two sites). Every site is kept; the memory written is the same.
    TuneAtomicMerge = 995, "tune_atomic_merge", ["program", "pairs", "reads", "knobs"];
    /// Cut plan X7 (the CMAC engine's `guard_sel`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_GUARD_SELECTS`), once per program the switch names as it is translated (again
    /// only when a later lowering changes the numbers): the program's hash; its form (bits: 1
    /// GUARDS, 2 SELECTS, 4 INT_RANGE, 8 if-regions); the if-regions made (high 32) and the
    /// selects made phis at their joins (low 32); the instructions moved into the regions. The
    /// note says it in words.
    GuardSelects = 982, "guard_selects", ["program", "form", "regions_selects", "sunk"];
    /// Cut plan P11-K1 (the CMAC engine's `gather_hoist`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_GATHER_HOIST`), once per program the switch names as it is translated (again only
    /// when a later lowering changes the numbers): the program's hash; the loop-invariant
    /// arithmetic instructions moved before their loops; the loop invariants kept in them (reads
    /// of memory and handles, which the stock pass would have moved); the programs taken so far.
    /// The note says it in words.
    GatherHoist = 985, "gather_hoist", ["program", "moved", "kept", "programs"];
    /// Cut plan P11-K9 (the CMAC engine's `one_exit`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_ONE_EXIT`), once per program the switch names as it is translated (again only
    /// when a later lowering changes the outcome): the program's hash; its form (1 loop, 2 all);
    /// 1 when translated in the one-exit form, 0 when kept as before; the mask branches made
    /// wave-wide (or that would have been). The note says it in words.
    OneExit = 986, "one_exit", ["program", "form", "taken", "wide"];
    /// Cut plan P11-K6 (the CMAC engine's `scalar_reads`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_SCALAR_READS`), once per program the switch names as it is translated (again only
    /// when a later lowering changes the numbers): the program's hash; its scalar buffer loads at
    /// an address the code computes; of those, read through the first lane (high 32) and left as
    /// they were (low 32); 1 if the `alike` proof ran for the program (0: one host wave is not one
    /// console wave there, every load left). The note says it in words.
    AmdScalarReads = 987, "amd_scalar_reads", ["program", "sites", "first_lane_left", "proved"];
    /// Order 66 row 7, "uniform-1" (the CMAC engine's `helper_own`, 2026-12-28; AMD cards with
    /// `CMAC_AMD_HELPER_OWN`), once per program the switch takes as it is translated (again only
    /// when a later lowering changes the numbers): the program's hash; its pixel helper selects
    /// found; of those, folded to their own value (high 32) and kept as not proved alike in every
    /// lane (low 32); kept as another shape (a guarded or wave64 first-lane read). The note says it
    /// in words.
    AmdHelperOwn = 997, "amd_helper_own", ["program", "sites", "folded_not_uniform", "other"];
    /// Translator round 1, lane guard (the CMAC engine's `guard_sel` med3 trim, 2026-12-28; AMD
    /// cards with `CMAC_AMD_XR1_MED3_TRIM`), once per program with a non-IEEE med3 as it is
    /// translated (again only when a later lowering changes the numbers): the program's hash; its
    /// non-IEEE med3 sites; of them, NaN selects dropped (the clamp layouts proved the identity);
    /// the programs counted so far. The note says it in words.
    AmdXr1Med3Trim = 954, "amd_xr1_med3_trim", ["program", "sites", "trimmed", "programs"];
    /// Cut plan X15 (the CMAC engine's `dead_lds`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_DEAD_LDS`), once per program the switch names as it is translated (again only when
    /// a later lowering changes the outcome): the program's hash; why its group memory was kept
    /// (0 dropped, 1 not compute, 2 no group memory, 3 read, 4 atomic, 5 a pointer use not known,
    /// 6 nothing stored); the dwords it declared before (high 32) and the stores dropped (low 32);
    /// the programs dropped so far (high 32) and taken so far (low 32). The note says it in words.
    DeadLds = 989, "dead_lds", ["program", "kept", "dwords_stores", "stripped_taken"];
    /// PO-M1 of the cut plan (the CMAC engine's `twinreaders`, 2026-12-25; AMD cards with
    /// `CMAC_TWIN_READERS`), each window (about 5 s), the uses of a depth texture whose colour twin
    /// was copied out into it, as the layer notes them on a list (a lower bound of the draws).
    /// `aux` the texture's number: copies out, shader reads, of them after an out (no write
    /// between), all ×10 a frame, the frames; copy sources, of them after an out, read-only depth
    /// binds, other uses ×10 a frame; unordered access, other writes ×10 a frame, the readers seen,
    /// bit 0 a stencil twin; width, height, host format, the number (16 bits each, highest first).
    /// `aux` 0x100 | the number, one per shader reader listed: the program; its phase (255 none
    /// named), 1 for compute, its reads and of them after an out ×10 a frame (16 bits each); the
    /// frames; 0.
    TwinReaders = 998, "twin_readers", ["outs_reads_after_frames", "copies_depth_other", "unordered_writes_readers", "size_format_number"];
    /// Cut plan T2 for the sums (the CMAC engine's `cardzones::marks_by_name`, 2026-12-25; AMD
    /// cards with `CMAC_CARD_TIMES` and `CMAC_CARD_TIMES_BY_NAME`), each report of the sums
    /// (about 5 s): the draw and dispatch timestamps left out because the pipeline right before
    /// in the same list and phase had the same programs (`merged`), those taken (`taken`), the
    /// report's frames, and 0. The lines by program keep every row.
    CardTimesByName = 996, "card_times_by_name", ["merged", "taken", "frames", "zero"];
    /// Cut plan X8 / P11-K10 (the CMAC engine's `shader_replace::take_amd_lean`, 2026-12-25; AMD
    /// cards with `CMAC_AMD_LEAN_REPLACE`), once per program the switch names as the replacement
    /// folder is read: the program's hash; `taken` 1 its register-lean build (`amd-lean/`, the same
    /// operations in the same order) runs in place of its own, else why not (2 no lean build of
    /// it, 3 no replacement of it in the folder, 4 no usable lean build, 5 other bindings); the
    /// bytes of the build that runs; the programs the switch names. `text` the hash.
    AmdLeanReplace = 984, "amd_lean_replace", ["program", "taken", "bytes", "named"];
    /// Cut plan PO-K3 (the CMAC engine's `bakeprobe`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_BAKE_PROBE`), each window (about 5 s), one per watched program baked (the ACES LUT
    /// bake c381deaed1adb29e), a measurement: the program; bakes (high 32) and frames with one (low
    /// 32); bakes whose read bytes equal the bake before's, two before's, those also with the same
    /// destination and nothing left unfollowed as the bake before, two before (16 bits each, highest
    /// first); bakes not provable, with the destination of the bake before, with exactly one write of
    /// the destination since the bake before (its own bind), with another number (16 bits each).
    /// `aux` the reasons not provable (bits: 1 no view, 2 view too big, 4 card-written range, 8 view
    /// shorter than the fixed reads, 16 not a buffer, 32 root view, 64 unreadable, 128 UAV buffer,
    /// 256 buffer stores).
    AmdBakeProbe = 994, "amd_bake_probe", ["program", "bakes_frames", "same_reads", "unprovable_dest_writes"];
    /// Cut plan X13 (the CMAC engine's `queryreport`, 2026-12-25; AMD cards with
    /// `CMAC_AMD_QUERY_REPORT=1`), every report (about 5 s): the title's occlusion queries on the
    /// host for one render phase (`aux` the phase, 255 none named): title begins ×10 (high 32) and
    /// ends ×10 (low 32); host BeginQuery calls (segments) ×10 (high 32) and boundaries with
    /// nothing recorded in the segment yet ×10 (low 32); segments with 0, 1, 2-4 and 5 or more
    /// title draws in them ×10 (`pack_u16x4`); title draws inside a query ×10 (high 32) and all
    /// title draws ×10 (low 32). `aux` 256 is the run's: answers stored 0 ×10 (high 32) and not 0
    /// ×10 (low 32); host lists closed with query slots ×10 (high 32) and their resolves ×10 (low
    /// 32); boundaries kept open by `CMAC_AMD_QUERY_IDLE_KEEP` ×10 (high 32) and the most slots a
    /// list (low 32); the frames (bit 63 the keep switch). Code 1001, of the experiments' range.
    AmdQueryReport = 1001, "amd_query_report", ["begins_ends_x10", "segments_idle_x10", "by_draws_x10", "inside_draws_x10"];
    // -- Mud-Vision (2026-12-29, `reserved_events::MUDVISION`, 1002-1023): the CMAC engine's AMD-only
    // frame generator (`gdfg::mudvision`), every kind recorded on an AMD card only, while
    // `CMAC_AMD_MUDVISION` or one of its measuring switches is on. Windows are about 5 s; counts
    // are the window's, `_p..` fields the window's percentiles (nearest rank). --
    /// Speed plan mud-vision (`mudvision_state`): its state at each change and every 5 s. `aux` the
    /// off reason (0 none: on; 1 not an AMD card, 2 GDFG not chosen, 3 no thin lists, 4 memory, 5 no
    /// present queue, 6 its passes failed, 7 the swap chain refused, 8 XeSS FG chosen); `mode` bits:
    /// bit 0 on, bits 1-2 the slides' queue (0 present, 1 compute, 2 graphics), bits 3-5 the slide
    /// cap, bits 6-7 the memory level (0 full, 1 reduced, 2 off, 3 not decided); the slides each real
    /// frame; the card memory it made (MB); the frames.
    MudvisionState = 1002, "mudvision_state", ["mode", "slides_each", "vram_mb", "frames"];
    /// Speed plan mud-vision (`mudvision_stamps`, M0 `CMAC_AMD_MUDVISION_STAMPS`): one phase mark's
    /// time in the frame (`aux` the mark 0-7), µs at the 5th, 50th, 95th and 99th percentile.
    MudvisionStamps = 1003, "mudvision_stamps", ["p5_us", "p50_us", "p95_us", "p99_us"];
    /// Speed plan mud-vision (`mudvision_probe`, M0 `CMAC_AMD_MUDVISION_PROBE`): the queue start
    /// probe (`aux` 1 the present queue, 2 the compute queue): the start delay at the 50th and 99th
    /// percentile (µs), its run (µs), the frames.
    MudvisionProbe = 1004, "mudvision_probe", ["start_p50_us", "start_p99_us", "run_us", "frames"];
    /// Speed plan mud-vision (`mudvision_camera_ahead`, M0 `CMAC_AMD_MUDVISION_CAMLEAD`): how long
    /// before frame N's card end the next frame's camera was read, µs + 2^31 (below 2^31: after it)
    /// at the 5th and 50th percentile; the frames read after it (negative); the frames.
    MudvisionCameraAhead = 1005, "mudvision_camera_ahead", ["lead_p5_us", "lead_p50_us", "negative_frames", "frames"];
    /// Speed plan mud-vision (`mudvision_slides`): slides shown, dropped for coming early, added for
    /// coming late, and skipped by a gate, in the window.
    MudvisionSlides = 1006, "mudvision_slides", ["shown", "dropped_early", "added_late", "skipped_gate"];
    /// Speed plan mud-vision (`mudvision_queue`): the slides' queue (`aux`): the wait before a slide
    /// at the 99th percentile, a slide's card time at the 50th and 99th (µs), the frames.
    MudvisionQueue = 1007, "mudvision_queue", ["wait_us_p99", "slide_card_us_p50", "slide_card_us_p99", "frames"];
    /// Speed plan mud-vision (`mudvision_target`): frames whose copied motion and depth were the
    /// targets the upscaler read, the frames cut at the G-buffer's end phase, the frames (`aux` 0).
    /// `aux` 1, every window, the copy's skips instead (note "skips: ..."): p again (the slot
    /// already held the frame), sizes_refused (depth and vectors at different sizes), surfaces_dropped,
    /// remake_wait (remade, failed or waiting on a change seen once). `aux` 2 (STEADY's own-depth parts): the
    /// slides' reads of N's own depth (note "own depth: ..."). `aux` 3 (STEADY's `nextstash`, every window): N+1's
    /// stashes made, not made (refused, no size, or GDFG's interpolator not ready: never waited for), mode-0
    /// slides that bound one, slides that asked and dropped it (note "next stash: ..."; `detect::mudvision::TARGET_NEXT`).
    MudvisionTarget = 1008, "mudvision_target", ["motion_matches_fsr", "depth_matches_fsr", "cut_at_phase", "frames"];
    /// Speed plan mud-vision (`mudvision_present`): the pacer's present call at the 99th percentile
    /// (µs), the presents that blocked, the back buffers, 1 when the frame latency was set.
    MudvisionPresent = 1009, "mudvision_present", ["present_us_p99", "blocked", "buffers", "latency_set"];
    /// Speed plan mud-vision (`mudvision_spacing`): the shown steps off their grid at the 99th
    /// percentile, the content's time off its step at the 99th (µs), the longest hold (µs), the frames.
    /// `aux` 1 (2026-12-29 late, the GPU crate's `cardgrid`): every picture of Mud-Vision's on the card's
    /// timeline, when its list ran (where it flips with tearing): the steps off their planned grid at the 99th
    /// percentile, each slide's distance from N off its planned one at the 99th, the step at the 95th and the
    /// 50th (µs) — field names as `aux` 0, values as here.
    MudvisionSpacing = 1010, "mudvision_spacing", ["step_err_p99_us", "content_err_p99_us", "hold_max_us", "frames"];
    /// Speed plan mud-vision (`mudvision_simstep`): the title's sim step (`aux` the source) at the
    /// 50th and 99th percentile (µs), the zero steps, the frames.
    MudvisionSimstep = 1011, "mudvision_simstep", ["step_us_p50", "step_us_p99", "zero_steps", "frames"];
    /// Speed plan mud-vision (`mudvision_shadow`, M3): frames whose shadow maps were found, read in
    /// place, whose mask was in time, the frames. `aux` 1: the shadows-follow line (`detect::mudvision::SHADOW_FOLLOW`).
    /// `aux` 2 (`CMAC_AMD_MUDVISION_BACK`): backward masks made, gap-path slides and N+1 slides that read one, the
    /// frames (`SHADOW_BACK`). `aux` 3 (`CMAC_AMD_MUDVISION_GAPAHEAD`): gap slides made with any gap-ahead rule, with
    /// the reactive pull, with the point read, the frames (`SHADOW_GAPAHEAD`). Field names as `aux` 0, values as here.
    MudvisionShadow = 1012, "mudvision_shadow", ["maps_found", "read_in_place", "mask_in_time", "frames"];
    /// Speed plan mud-vision (`mudvision_reflect`, M3): frames whose reflection layer was found, used,
    /// the frames.
    MudvisionReflect = 1013, "mudvision_reflect", ["layer_found", "used", "frames", ""];
    /// Speed plan mud-vision (`mudvision_fill`, M3): the revealed pixels and of them the filled, per
    /// mille, the frames.
    MudvisionFill = 1014, "mudvision_fill", ["revealed_px_permille", "filled_permille", "frames", ""];
    /// Speed plan mud-vision (`mudvision_inputcam`, M4): slides turned by the mouse, turns capped, the
    /// snap-back at the 99th percentile (pixels), the frames. `aux` the slides with no tie for their
    /// N+1 (u16).
    MudvisionInputcam = 1015, "mudvision_inputcam", ["turns", "capped", "snapback_px_p99", "frames"];
    /// Speed plan mud-vision (`mudvision_gates`): frames gated, by gate: `pack_u16x4(cut, jump, no
    /// velocity, paused)`, `pack_u16x4(fast real, remaking, unfocused, memory)`, no picture, the frames. `aux` 1: the card's
    /// cut line (`detect::mudvision::GATES_CARD_CUTS`). `aux` 2 (2026-12-31, `GATES_STALL`): no slide for 2 s or more
    /// while Mud-Vision was on: the reason's code (1 the slide passes' warm-up, 2 nothing made, 3 no frame reached the
    /// planner, 10 + a gate), ms with no slide, frames blocked, 1 when slides came again (note: the reason).
    MudvisionGates = 1016, "mudvision_gates", ["cut_jump_velocity_paused", "fast_remaking_unfocused_memory", "no_picture", "frames"];
    /// Speed plan mud-vision (`mudvision_antilag`): Anti-Lag 2 under Mud-Vision (`aux` the variant):
    /// marks sent, refused, frames with the driver on, frames.
    MudvisionAntilag = 1017, "mudvision_antilag", ["marks", "refused", "frames_on", "frames"];
    /// Speed plan mud-vision (`mudvision_memory`): the memory level (`aux` 0 full, 1 reduced, 2 off,
    /// 3 not decided): bytes made, the card's free room (MB), its budget (MB), its size (GB).
    MudvisionMemory = 1018, "mudvision_memory", ["bytes_made", "free_room_mb", "budget_mb", "card_gb"];
    /// Speed plan mud-vision (`mudvision_guard`, the hang guard): fraction-fence timeouts, waitable
    /// timeouts, idle drains over 1 s, lists left unsent after a drain.
    MudvisionGuard = 1019, "mudvision_guard", ["frac_timeouts", "waitable_timeouts", "idle_drains_over_1s", "lists_unsent"];
    /// Speed plan mud-vision (`mudvision_capture`, `CMAC_AMD_MUDVISION_CAPTURE`): frames of slide
    /// inputs written for the offline shader test, their bytes. `aux` 1 (the slide recorder at F2's stop,
    /// 2026-12-30): copies out, read, held until their own fence, recorded and not yet presented, in the four
    /// fields; `aux` 2: the copies held at the stop, let go after their fences (first field); `aux` 3
    /// (`CMAC_AMD_MUDVISION_SLIDECAP_INPUTS`, 2026-12-31): a slide's inputs written beside the slide pictures, in the
    /// four fields the dumps written so far, their bytes, 1 for N+1's path (0 the gap path), the slide index.
    MudvisionCapture = 1020, "mudvision_capture", ["frames_written", "bytes", "", ""];
    /// Speed plan mud-vision (`mudvision_slide1`): slide 1 over the window: made in camera mode, made
    /// in gap mode, fell back (from N+1's motion to slide 1), not made (also the slides with N+1's
    /// motion that were not made). `aux` 1 (`CMAC_AMD_MUDVISION_SLIDE1=even`): uneven camera steps made with
    /// N+1's camera, uneven ones (or not judged) made as gap frames (N+1's camera not known yet, or no matrix),
    /// steady ones, and of all of them those that found N+1's camera known. Made slides only. `aux` 2 (2026-12-31): the
    /// slides by path: along N+1's motion, along N's own with no copy of N+1's motion yet, with it not done on the
    /// card yet; and the frames.
    MudvisionSlide1 = 1021, "mudvision_slide1", ["made_camera", "made_gap", "fell_back", "not_made"];
    /// Speed plan mud-vision (`mudvision_pace`): the pacer over the window (`aux` 1 with
    /// `CMAC_AMD_MUDVISION_FRAC=fence`, `aux` 2 on the card grid `CMAC_AMD_MUDVISION_GRID=card`, where the last
    /// field counts the slides sent behind a gate): N+1's picture held for a minimum step after the last slide,
    /// the grid anchor moved to the card's run of N, anchor moves given up, slides sent in fence mode.
    /// `aux` 3 (2026-12-29, the picture ring `CMAC_AMD_MUDVISION_RING`): frames queued behind an earlier one's
    /// slides, slides lost because their pictures were made again, presents that waited for a gate first, title
    /// presents that went another way with slides still queued (those let go). `aux` 4: the ring's safety line.
    /// `aux` 5 (2026-12-31, the catch-up `CMAC_AMD_MUDVISION_CATCHUP`): own pictures held to a step after the last
    /// picture let go (less an eighth at most), the longest such hold µs, slides let go by its late rule, own pictures
    /// let go at N+1 while held by it.
    MudvisionPace = 1022, "mudvision_pace", ["kept_held", "anchor_moved", "anchor_gave_up", "frac_slides"];
    /// Speed plan mud-vision (`mudvision_anchor`): N's own picture against the card over the window:
    /// how long after its Present call our fence showed N's list run (p50, p95 µs, measured to the
    /// end even past N+1: the card's lag behind the pacer), the frames whose list had not run when
    /// N+1 came, and the frames planned with no slide while the slide passes were still being built
    /// off the pacer (the first seconds only). `aux` 1 (2026-12-29, latency): the title's present to N's
    /// list run on the card (= N on the screen) p50 and p95 µs, the title's wait for the presenting lock
    /// (held by the pacer's Present calls) p95 µs, and those waits over 2 ms.
    MudvisionAnchor = 1023, "mudvision_anchor", ["card_lag_p50_us", "card_lag_p95_us", "pending_at_next", "warming"];
    /// The next plan's c11 (the CMAC engine's compiler guard, `pipeline::guard` and `make`,
    /// 2026-12-27; every card, `CMAC_COMPILER_GUARD` on by default): a pipeline the driver's compiler
    /// hung or crashed on, or one left out for it (`warm-bad.txt`), and the draws and dispatches
    /// dropped for want of it. `aux` what ([`PIPELINE_GUARD_HUNG`] and the others); `text` its
    /// programs as the log names them (`[compute 5a51983c7d66607b]`); the pipeline key's first 8
    /// bytes (its first 16 hex digits); its first two programs' hashes (0 none); the count: seconds
    /// for a hang, 1 for a crash or a skip, the draws and dispatches dropped so far for a drop (one
    /// event at each report line where they grew).
    PipelineGuard = 991, "pipeline_guard", ["pipeline", "program", "program_2", "count"];
    // -- The AMD speed plan's lane kinds (registry step 0 ranges, `reserved_events::SPEED_PLAN`),
    // named at the hook pass (2026-12-26); the codes are the lanes' own (`cmac-gpu`'s
    // `amd_speed::<lane>`). Every one is recorded on an AMD card only, under its lane's switch or
    // `CMAC_AMD_W0_COUNTERS`; `pack_u32x2(a, b)` puts `a` low; "×10" = ×10 a frame. --
    /// Speed plan translator-pipeline sc-gpu-23 (`CMAC_AMD_WAVE32_RETRY_FILTER`): one program the
    /// 32-lane retry filter skipped (`aux` 0, `text` the reason) or one timed second try (`aux` 1,
    /// `text` "second try"). `tried_skipped`: `pack_u32x2(tried, skipped)` since the start;
    /// `try_ns` this try's ns (0 when skipped); `timed_ns` the timed tries' ns in all.
    AmdWave32Retry = 704, "amd.wave32_retry", ["program", "tried_skipped", "try_ns", "timed_ns"];
    /// Speed plan translator-pipeline sc-gpu-24 (`CMAC_AMD_RULES_MEMO`), at the 1st, 2nd, 4th ... and
    /// every 1024th program: `programs_served` `pack_u32x2(programs run with the memo, of them with
    /// a decode served)`; decodes served in all; ns of the timed decodes; their count. `aux` 0.
    AmdRulesMemo = 705, "amd.rules_memo", ["programs_served", "decodes_served", "decode_ns", "decodes_timed"];
    /// Speed plan translator-pipeline p07-s3 (`CMAC_AMD_W0_COUNTERS`): the mesh cull proof census so
    /// far. `aux` the verdict of the pipeline that told it (0 provable, 1 two-sided, 2 wireframe,
    /// 3 conservative, 4 front face read); the mesh program's hash (0 when not hex);
    /// `pack_u32x2(mesh pipelines, provable)`, `(two-sided, wireframe)`, `(conservative, front face read)`.
    AmdMeshCullProof = 706, "amd.mesh_cull_proof", ["program", "pipelines_provable", "two_sided_wireframe", "conservative_front_face"];
    /// Speed plan waste hunt item 2 (`CMAC_AMD_LOADING_CARD_COUNT`, 2026-12-29; translator-pipeline spare 707,
    /// `cmac-gpu`'s `overlay::loading::card_count`): the loading watch's looks counted on the card, at
    /// the watch's end (`aux` 0) or where the card's count went off for the run (`aux` 1): looks
    /// counted on the card; bytes not read back; looks checked (`=check`, and the count's own check
    /// at a run's start with `=1`, or unset: an AMD default since 2026-12-29); checks that differed.
    AmdLoadingCardCount = 707, "amd.loading_count_on_card", ["looks", "bytes_not_read_back", "checks", "mismatches"];
    /// Speed plan waste hunt item 2 (`CMAC_AMD_LOADING_CARD_COUNT=check`, spare 708), one per checked look: `aux`
    /// bit 0 where the two counts differ, bit 1 a look of the count's own check at a run's start
    /// (`=1`: its first looks, a difference turns the card's count off); lit texels counted on the card; lit by the processor;
    /// `pack_u32x2(seen on the card, seen by the processor)`; the DXGI format.
    AmdLoadingCountCheck = 708, "amd.loading_count_check", ["card_lit", "cpu_lit", "seen_card_cpu", "format"];
    /// Speed plan waste hunt 4 (`CMAC_AMD_CLAMP_AHEAD`, codes 709-710 given 2026-12-29), once a window: `aux`
    /// frames (at most 0x3FFF) | dry << 14. `pack_u32x2(clamps ahead, taken)`; `pack_u16x4(not
    /// taken: by a 0x418 cache sync, by another barrier or sync, at the list's end or never asked,
    /// other clamps in groups with clamps ahead)`; the shader-write guard (2026-12-29 review),
    /// `pack_u16x4(not recorded: a bind that may write buffers or work of ours since the last
    /// barrier, dropped by the first dispatch's own bind, by a later bind that may write buffers,
    /// by work of ours)`; `pack_u32x2(groups with a clamp ahead, group starts learned)`.
    AmdClampAhead = 709, "amd.clamp_ahead", ["ahead_taken", "by_cache_barrier_list_other", "guard_held_own_later_ours", "groups_learned"];
    /// Speed plan waste hunt 4 (`CMAC_AMD_CLAMP_AHEAD`), once for each of the first 32 pairs learned: `aux` its
    /// number; the group's first program, its first later program, the later clamps, the first
    /// record's title address.
    AmdClampAheadPair = 710, "amd.clamp_ahead_pair", ["first_program", "later_program", "later", "address"];
    /// Speed plan waste hunt #10 (`CMAC_AMD_WHOLE_WHY`, 2026-12-29; code 711 of the
    /// translator-pipeline range, given to the waste hunt; the GPU crate's
    /// `amd_speed::draw_indirect::whole_why`): a picture-sized indirect dispatch kept in parts,
    /// each program's first refusal and each change of its reason or sizes. `aux` the reason (0 the
    /// first two roots not tables, 1/2 the scene depth's / its own image's size not known, 3/4 a
    /// side of zero, 5/6 over 65,535 groups); the program's hash; `pack_u32x2(width, height)` of
    /// the scene depth and of its own image (0 unknown); the most groups of the refusing size (0
    /// unless over).
    AmdWholeWhy = 711, "amd.whole_why", ["program", "scene_size", "image_size", "most_groups"];
    /// Speed plan registry sc-everything-06 (`CMAC_CARD_TIMES` + `CMAC_AMD_W0_COUNTERS`, spare
    /// 712): one row of the title sleep role tag's report, heaviest first. `aux` the role (0
    /// recording, 1 render, 2 jobs, 3 other, 4 unknown); `place` the offset in the title's image + 1
    /// (0: the further places); calls; µs taken in all; the most ms asked.
    RegistryTitleSleepRole = 712, "amd.title_sleep_role", ["place", "calls", "us_taken", "most_ms_asked"];
    /// Speed plan registry sc-everything-06 step 2 (`CMAC_AMD_HIRES_SLEEP`, spare 713), every 10 s
    /// while serving: `aux` the roles served (mask); calls served; the mean and the most
    /// over-sleep µs (taken less asked); calls left to the system's sleep (no timer on the thread).
    RegistryHiresSleep = 713, "amd.hires_sleep", ["calls", "mean_over_us", "most_over_us", "left_to_system"];
    /// Speed plan pieces-host sc-streaming-11 (`CMAC_AMD_W0_COUNTERS`, `CMAC_AMD_REMAP_WAIT_UNLOCKED`;
    /// spare 714, the GPU crate's `amd_speed::pieces_host::remap_wait::say`), at most once a second
    /// while counted: `aux` bit 0 the table let go for the wait (switch on), bit 1 counted;
    /// `pack_u32x2(mapping changes, µs waited for reads in place)`, `(longest wait µs, waits of
    /// 100 µs or more)`, `(mapping table waits, their µs)`, `(rechecks with nothing to change,
    /// rechecks widened)`. The meta `amd.remap_wait` holds the same second's line.
    PiecesRemapWait = 714, "amd.remap_wait", ["changes_wait_us", "longest_us_long", "table_waits_us", "rechecks_nothing_widened"];
    /// Speed plan mips p17-a4 (`CMAC_AMD_KEPT_MIPS_DEFAULT`; spare 715), once, at the first budget
    /// look after the device is made: `aux` the choice (1 no ceiling asked, 2 the card under the
    /// least, 3 the default ceiling set); the ceiling set in bytes (0 none); the card's own memory
    /// in bytes; the least card memory the default takes, in bytes.
    MipsKeptDefault = 715, "amd.kept_mips_default", ["ceiling_bytes", "card_bytes", "least_card_bytes", ""];
    /// Speed plan mips sc-everything-10 (`CMAC_AMD_W0_COUNTERS`, `CMAC_AMD_RAMP_FAST`; spare 716),
    /// once a minute with the flicker line: `aux` 1 with the cache on; the colour ramp's CPU samples
    /// in the minute, the cache's hits, the minute's frames, the generation now.
    MipsRampSamples = 716, "amd.ramp_samples", ["samples", "hits", "frames", "generation"];
    /// Speed plan mips sc-gpu-01 (`CMAC_AMD_DPI_AWARE`; spare 717), once, at the session watch's
    /// first minute: `aux` 1 the process made per-monitor aware (v2), 2 Windows refused; the
    /// awareness before (0 unaware, 1 system, 2 per-monitor, 3 not known); the primary monitor's
    /// effective DPI (0 not read); the screen scaling in percent; the refusal's error (0 when set).
    MipsDpiAware = 717, "amd.dpi_aware", ["was", "dpi", "scaling_pct", "error"];
    /// Speed plan mips p15-a3 (`CMAC_AMD_DETILE_GROUP`; spare 718), once a minute while on, totals
    /// since the start: groups recorded, pieces in them, `pack_u32x2(most pieces in a group, pieces
    /// recorded alone)`, groups refused by the overlap check (must stay 0). `aux` 0.
    MipsDetileGrouped = 718, "amd.detile_grouped", ["groups", "pieces", "most_alone", "overlaps_refused"];
    /// Speed plan mips p09-a1 (= p15-a2, `CMAC_AMD_MIP_BUDGET`; spare 719), once a minute while on,
    /// totals since the start: mip handles' lists cut, ops moved to the next submission, their
    /// bytes, `pack_u32x2(shows moved, lists sent whole after the cuts in a row)`. `aux` 0.
    MipsBudgetCut = 719, "amd.mip_budget_cut", ["lists_cut", "ops_moved", "bytes_moved", "shows_whole"];
    /// Speed plan translator-tune p02-g2 (`CMAC_AMD_39F0_HOIST_BOUND`): the 39f0 loop bound form.
    /// `aux` 0 armed (once a process), 1 a lowering read through the first lane; the program's hash,
    /// bounds read through the first lane so far, the site's byte offset, the site's dword.
    AmdTt39f0Hoist = 721, "amd_tt_39f0_hoist", ["program", "first_lane_reads", "site_offset", "site_dword"];
    /// Speed plan translator-tune sc-gpu-07 (counter step): a lowering of a53a that counts. `aux` the
    /// sites found; the program's hash, lowerings that counted so far, `pack_u32x2` of the first two
    /// cones' sizes, of the next two.
    AmdTtWaveCountArmed = 722, "amd_tt_wave_count_armed", ["program", "lowerings", "cones_01", "cones_23"];
    /// Speed plan translator-tune sc-gpu-07: a site's counts at a `CMAC_CARD_TIMES` report, since the
    /// start. `aux` the site (0-3); waves, waves whose every lane has `m == 0`, lanes, lanes with
    /// `m == 0`. `aux` 4 (2026-12-26, the WSK fix): a53a's entry row, words waves, the verdict
    /// (0 not keyed, 1 entry 0, 2 sites not reached, 3 counted), lanes, keys made with the count.
    AmdTtWaveCount = 723, "amd_tt_wave_count", ["waves", "waves_all_m0", "lanes", "lanes_m0"];
    /// Speed plan translator-tune p05-a5 (`CMAC_AMD_HALF_ALU_FMA`): the native half fma in 59b1.
    /// `aux` 0 armed (once), 1 a lowering surveyed; the program's hash, native `v_fma_f16` |
    /// `v_fmac_f16` << 32, native `v_pk_fma_f16` | kept << 32, lowerings so far.
    AmdTtHalfFma = 724, "amd_tt_half_fma", ["program", "fma_fmac", "pk_kept", "lowerings"];
    /// Speed plan translator-tune, translator round 1 lane "fma" (`CMAC_AMD_XR1_FMA_FUSE`, 2026-12-28,
    /// AMD only): a position program's multiply-adds as one fused op (`FMad` made `Fma`). `aux` 0
    /// armed (once), 1 a program fused; the program's hash, its `FMad`s made `Fma`, programs fused |
    /// made `Fma` in all << 32, runs so far.
    AmdTtFmaFuse = 725, "amd_tt_fma_fuse", ["program", "fused", "programs_fused_all", "runs"];
    /// Speed plan translator-tune, translator phase 3 follow-up (`CMAC_AMD_XR3_FORWARDERS`,
    /// 2026-12-28, AMD only): empty forwarding blocks removed as LLVM's simplifycfg removes them.
    /// `aux` 0 armed (once), 1 a program's forwarders removed; the program's hash, removed | left
    /// << 32, programs | removed in all << 32, runs so far.
    AmdTtForwarders = 727, "amd_tt_forwarders", ["program", "removed_left", "programs_removed_all", "runs"];
    /// Speed plan translator-tune, translator phase 3 reopt (`CMAC_AMD_XR3_COMBINE`, 2026-12-28, AMD
    /// only): the exact integer folds of instcombine on a translated program. `aux` 0 armed (once), 1 a program folded; the
    /// program's hash, its 64-bit truncs narrowed | compare-select folds << 16 | sign tests << 32 |
    /// operation-select folds << 48, programs | narrowed in all << 32, instructions fewer (as i32
    /// bits) | runs << 32.
    AmdTtXr3Combine = 728, "amd_tt_xr3_combine", ["program", "folds", "programs_narrowed_all", "fewer_runs"];
    /// Speed plan waste hunt #11 (`CMAC_AMD_XR3_60AA`, 2026-12-29, AMD only; the AMD RDNA 3 default for 60aa only since 2026-12-29):
    /// forwarding blocks that hold phis (the one-latch form's latches) removed as LLVM's
    /// simplifycfg removes them. `aux` 0 armed (once), 1 a program's forwarders removed; the
    /// program's hash, removed | their phis << 32, left | programs << 32, removed in all | runs << 32.
    AmdTtXr360aa = 913, "amd_tt_xr3_60aa", ["program", "removed_phis", "left_programs", "removed_all_runs"];
    /// Speed plan waste hunt item 1 (`CMAC_AMD_HEAP_SAME`, 2026-12-29, AMD only, off by default;
    /// `cmac-gpu`'s `heapfeed::amdsame`), every 5 s: the fed graphics heap's 1 KiB blocks the card
    /// holds already left out of the copy queue. `aux` the way (0 left out, 1 checked and all sent,
    /// 2 off and all sent); bytes sent; bytes left out (checked: that would have been);
    /// `pack_u32x2(blocks proved, blocks that differed)`; `pack_u32x2(compare us, writers' wait us)`.
    AmdHeapSame = 918, "amd.heap_same", ["sent", "left_out", "proved_differed", "compare_wait_us"];
    /// Speed plan waste hunt item 1 (`CMAC_AMD_HEAP_SAME`): the skip went off for the run, once, and the
    /// whole heap is sent once more. `aux` 1 the compare found a left-out block that differs from its
    /// newest send, 2 the card's read back of the heap did (two looks running), 3 the self-check ended
    /// with fewer than two clean read backs; the block (`u64::MAX` for 2 and 3); blocks compared;
    /// blocks that differed; frames since the heap was made.
    AmdHeapSameOff = 919, "amd.heap_same_off", ["block", "proved", "differed", "frames"];
    /// Speed plan shader-replace, translator plan phase 3 (`CMAC_AMD_HAND`, AMD only; 2026-12-28): one
    /// program asked for, at the replacement folder's reading. `aux` the outcome (1 taken, 2 not both
    /// heaps' builds, 3 refused, 4 named with no build); the program's hash; its stage (0 compute,
    /// 1 pixel, 2 vertex, 3 mesh); `pack_u32x2(taken, wide heap's build taken)`; `pack_u32x2(over the
    /// folder's own replacement, the first 4 bytes of the build's blake3)`.
    AmdHand = 733, "amd.hand", ["program", "stage", "taken_wide", "over_blake3"];
    /// Speed plan shader-replace, translator plan phase 3 (`CMAC_AMD_HAND`): a taken hand program's
    /// build first handed out (once per program). `aux` 1; the hash; the stage; programs so far.
    AmdHandOut = 734, "amd.hand.out", ["program", "stage", "so_far", ""];
    /// Speed plan shader-replace, translator plan phase 3 (`CMAC_AMD_HAND_TWIN`, diagnostic, AMD
    /// only): the twin of a compute hand program against its translation, the layout of 738
    /// `amd.p05s3.twin` (`aux` phase, why, wide, PSV0 bits; the program; `pack_u32x2(same, differ)`;
    /// `pack_u32x2(first differing output + 1, its words)`; `pack_u32x2(first word, xor)`).
    AmdHandTwin = 735, "amd.hand.twin", ["program", "same_differ", "out_words", "first_xor"];
    /// Speed plan shader-replace (`CMAC_AMD_REPLACE_SKIP`, AMD only; 2026-12-28): the folder's own
    /// replacements of the programs named left out (their translation runs), at the folder's
    /// reading. `aux` programs named; the first three named (hash); `pack_u32x2(named with a
    /// replacement, named without one)`.
    AmdReplaceSkip = 736, "amd.replace_skip", ["first", "second", "third", "with_without"];
    /// Speed plan registry spare 737 for mips sc-streaming-07 (`CMAC_AMD_W0_COUNTERS`,
    /// `CMAC_AMD_FILLED_FAST`), once a minute with the flicker line: `aux` 1 with the fast watch on;
    /// `pack_u32x2(watch passes, entries looked at)`, the watch's level tests, `pack_u32x2(watch µs,
    /// slowest pass µs)`, `pack_u32x2(read tests, 64 KiB blocks asked)`.
    MipsFilledWatch = 737, "amd.filled_watch", ["passes_entries", "probes", "us_slowest", "reads_blocks"];
    /// Speed plan registry spare 738 for shader-replace p05-s3 (`CMAC_AMD_P05S3_TWIN`, diagnostic,
    /// AMD only): the twin of 39f0's hand build against its translation on live inputs, at each
    /// step and every 10 s while it runs. `aux` bits 0-1 the phase (0 not running, 1 the original
    /// against itself, 2 the hand build against the original, 3 ended), bits 2-5 why (the GPU
    /// crate's `p05s3_twin::Why`), bit 6 the wide heap's build, bit 7 its views held against the
    /// translation's `PSV0`; the program; `pack_u32x2(compares equal, compares differing)` of the
    /// phase; `pack_u32x2(first differing output + 1, its differing words)`; `pack_u32x2(its first
    /// differing word, low 32 bits; the XOR of its differing bits)`. The note: lost and refused.
    AmdP05s3Twin = 738, "amd.p05s3.twin", ["program", "same_differ", "out_words", "first_xor"];
    /// Speed plan registry spare 739 for twin-frame p04-s3 (`CMAC_AMD_TWIN_OUT_SKIP`), with the
    /// TWINOUT line (one a 5 s window with a slot or a copy out not taken): why the slots did not
    /// arm. `aux` slots on the done list (rejected or tripped, kept off the room), at most 0xFF;
    /// `pack_u16x4` of the window's rejects by cause 0-3, by cause 4-7 (the GPU crate's
    /// `out_skip::Why`: a copy out with no window, a copy out unseen, the pair left out with no
    /// window, a second open, a keep with no window, unordered access with no window, a read, an
    /// entry, a copy out's entry with no copy out, a discard); `pack_u16x4(rejects by cause 8, by
    /// cause 9, learning slots let go idle, learning slots given up to a bigger texture)`;
    /// `pack_u16x4(trips, done slots dropped, the most pure copies out of a learning slot, its most
    /// idle frames)`.
    TwinOutSlots = 739, "amd.twin_out_slots", ["rejects_0_3", "rejects_4_7", "rejects_8_9_idle_given", "trips_dropped_learnt_idle"];
    /// Speed plan cache-async sc-barriers-16 (`CMAC_AMD_SAVE_UNLOCKED`): one shader-catalog append.
    /// `aux` 1 the unlocked save, 0 today's locked save timed (W0 counters); shaders written, µs the
    /// locks were held, µs of `sync_data` (0 on the locked save), bytes written.
    AmdCatalogSave = 742, "amd.catalog_save", ["shaders", "locks_us", "sync_us", "bytes"];
    /// Speed plan cache-async sc-barriers-20 (`CMAC_AMD_CACHE_NOSYNC`): `aux` 0 turned on at the
    /// host, 1 every 256 writes, 2 a failed check; writes without a flush, marked entries found
    /// whole, marked entries found damaged.
    AmdCacheNosync = 743, "amd.cache_nosync", ["writes", "whole", "damaged", ""];
    /// Speed plan cache-async sc-barriers-19 (W0 counters): the pipeline blob writer's queue. `aux` 0
    /// a list save, 1 the engine's end, 2 a preparation's end, 3 the diagnostics report; entries
    /// queued, written, left, most at once.
    AmdBlobQueue = 744, "amd.blob_queue", ["queued", "written", "left", "peak"];
    /// Speed plan cache-async sc-streaming-25 (`CMAC_AMD_BB_REPORT_AT_START`): the previous run's
    /// report. `aux` 0 the launcher's word read and the game's own write skipped, 1 no usable word
    /// (the game writes it a minute in); ms the launcher took; outcome (0 none missing, 1 written,
    /// 2 failed, 3 no word).
    BbReportMissing = 745, "bb.report_missing", ["launcher_ms", "outcome", "", ""];
    /// Speed plan cache-async sc-barriers-18 (`CMAC_AMD_SAVE_ASYNC`, or timed with the W0
    /// counters): one game save. `aux` bit 0 async, bit 1 failed, bits 2-14 saves queued ahead; µs of
    /// the title's call, µs of the write, bytes, `pack_u32x2(title thread, writer thread)`.
    GameSaveSubmit = 746, "game.save_submit", ["call_us", "write_us", "bytes", "threads"];
    /// Speed plan cache-async sc-barriers-18 (`CMAC_AMD_SAVE_ASYNC` only): the title waited for queued
    /// saves. `aux` 0 another save operation waited, 1 the ending; µs waited, saves queued.
    GameSaveWait = 747, "game.save_wait", ["waited_us", "queued", "", ""];
    /// Speed plan cache-async sc-memory-09 / sc-barriers-23 (`CMAC_AMD_VIEW_GUARD_PREFETCH`, W0
    /// counters): `aux` 0 a 5 s window with today's walk, 1 the prefetch turned on (once, words 0),
    /// 2 a 5 s window with the prefetch; lists walked, entries walked, µs of the find walks, unheld
    /// entries found.
    AmdViewGuard = 748, "amd.view_guard", ["lists", "entries", "find_us", "unheld"];
    /// Speed plan cache-async sc-barriers-22 (`CMAC_AMD_XASYNC_TIMER`, W0 counters): `aux` 0 a 5 s
    /// window with a thread per delay, 1 the timer turned on (once, words 0), 2 a 5 s window with
    /// the timer; delayed submits, threads started for them, most delay threads alive at once,
    /// `pack_u32x2(the caller thread that submitted most, its submits)`.
    XasyncDelay = 749, "xasync.delay", ["submits", "threads", "most_alive", "top_caller"];
    /// Speed plan loader-title sc-everything-11: the loader's sites frozen. `aux` `AUX_SWITCH` with
    /// the freeze on; sites, frozen, mode (bit 0 freeze, bit 1 counted). Meta `amd.after_frozen`.
    LoaderAfterFrozen = 750, "after_frozen", ["sites", "frozen", "mode", ""];
    /// Speed plan loader-title sc-everything-11 (W0 counters): a `CMAC_CARD_TIMES` window's calls,
    /// lock waits and frozen reads. `aux` the window's frames (at most `AUX_FRAMES`); the frames.
    LoaderAfterCalls = 751, "after_calls", ["calls", "lock_waits", "frozen_reads", "frames"];
    /// Speed plan loader-title sc-everything-07 (`CMAC_AMD_INSTANCE_PERMIT_SKIP`): the instance list
    /// guard's mode at install. `aux` `AUX_SWITCH` with the skip on; mode (bit 0 skip, bit 1
    /// counted), permits, headroom.
    LoaderInstancePlan = 752, "instance_plan", ["mode", "permits", "headroom", ""];
    /// Speed plan loader-title sc-everything-07: a window's appends, permits skipped and refusals
    /// (since install). `aux` the window's frames (at most `AUX_FRAMES`); the frames.
    LoaderInstanceAppends = 753, "instance_appends", ["appends", "permits_skipped", "refused", "frames"];
    /// Speed plan loader-title sc-everything-13 (`CMAC_AMD_TLS_PLAN_PARALLEL`): the direct reads'
    /// commit. `aux` `AUX_SWITCH` when the worker's plan was taken; total µs, plan µs, the plan's
    /// hash, `pack_u32x2(wait µs, flags)`. Meta `amd.tls_plan`.
    LoaderTlsPlan = 754, "tls_plan", ["total_us", "plan_us", "plan_hash", "wait_us_flags"];
    /// Speed plan loader-title sc-everything-13: the same commit phase by phase, `pack_u32x2` µs of
    /// (copy, checks), (thunks, baseline), (take, commit); the worker's µs. `aux` 0.
    LoaderTlsPhases = 755, "tls_phases", ["copy_checks", "thunks_baseline", "take_commit", "worker_us"];
    /// Speed plan loader-title sc-streaming-23 (`CMAC_AMD_EXTRQ_THUNK`): the console traps' mode at
    /// the hook. `aux` `AUX_SWITCH` with the thunk; mode (bit 0 counted, bit 1 extrq thunk).
    LoaderConsolePlan = 756, "console_plan", ["mode", "", "", ""];
    /// Speed plan loader-title sc-streaming-23: a window's console traps (deltas), `pack_u32x2` of
    /// (extrq immediate, extrq register), (insertq register, insertq immediate), the rest of
    /// "other", the run's (extrq sites patched, refused). `aux` the window's frames (capped).
    LoaderConsoleTraps = 757, "console_traps", ["extrq_imm_reg", "insertq_reg_imm", "other", "thunks_refused"];
    /// Speed plan registry spare 758 for mips np-keptlive (`CMAC_AMD_KEPT_MIPS_LIVE`, AMD only, with
    /// `CMAC_AMD_KEPT_MIPS_DEFAULT`'s ceiling chosen), at each flip of the kept store's ceiling:
    /// `aux` 1 to the old ceiling (the room under the margin), 2 to the default's 4096 MiB
    /// (margin + hysteresis or more room); `pack_u32x2(free budget MB, heap holes MB)` (the free
    /// budget is the target less used less reserve; the room is the two summed), the ceiling chosen
    /// in bytes, the ms since the last flip (or the first look), the flips so far. The meta
    /// `amd.kept_mips_live` holds the margin, hysteresis and hold, or why it is set but inactive.
    MipsKeptLive = 758, "amd.kept_mips_live", ["free_mb_holes_mb", "ceiling_bytes", "ms_held", "flips"];
    /// Speed plan registry spare 759 for barrier-tally np-narrow (`cmac-gpu`'s
    /// `amd_speed::barrier_tally::close_fail`): a host list whose Close failed, on any card (logging
    /// only; the run ends there as before). The lists that did not close so far, the HRESULT Close
    /// answered, `pack_u32x2(title globals, title texture barriers)` the list recorded since it
    /// opened, `pack_u32x2(globals listed, of them narrowed twins)`; `aux` 1 while the list keeps
    /// its last 16 globals and 16 texture barriers (`CMAC_AMD_TWIN_GLOBAL_NARROW` on, AMD only),
    /// else 0. The note lists their fields.
    ListsNotClosed = 759, "lists_not_closed", ["lists", "hresult", "seen_globals_textures", "listed_narrowed"];
    /// Speed plan pieces-host sc-barriers-08 (W0 counters): a hitch frame's prep places sweep split
    /// into sub-steps. `aux` the sub-steps with time; `pack_u32x2(frame µs, the sweep's µs)`,
    /// `(sub-steps' µs, once-a-second bodies)`; the two heaviest as `pack_u32x2(step, µs)` (step
    /// 0xFFFF_FFFF: none).
    SweepSplit = 764, "sweep_split", ["frame_sweep_us", "steps_us_bodies", "heaviest", "second"];
    /// Speed plan pieces-host sc-barriers-12 (W0 counters): the memory value watcher, once a
    /// frame-rate line. `aux` met wakes (capped); `pack_u32x2(met wakes, arms)`, `(arm->met max µs,
    /// sum µs)`, `(arms met by another look, watcher polls)`, `(frames, 0)`.
    ValueWatch = 765, "value_watch", ["met_arms", "met_max_sum_us", "other_look_polls", "frames"];
    /// Speed plan pieces-host sc-diagnostics-06 (`CMAC_AMD_WHOLE_FIRST_FIT`, W0 counters), at most
    /// once a second: `aux` 1 with the switch on; `pack_u32x2(pieces placed by first fit, untracked
    /// buffers)`, `(timed searches, their µs)`, `(longest search µs, interval ms)`, `(pieces placed
    /// by fullest-first, 0)`.
    WholeFirstFit = 766, "whole_first_fit", ["first_fit_untracked", "searches_us", "longest_interval", "fullest_first"];
    /// Speed plan pieces-host sc-barriers-21 (`CMAC_AMD_CARD_CLOCK_OFF`), once a frame-rate line while
    /// off: `aux` frames | `AUX_SWITCH`; `pack_u32x2(asks for the clock skipped, frames)`. A refusal
    /// is one note event with `aux` 0 ("card clock kept on: ...").
    CardClockOff = 767, "card_clock_off", ["skipped_frames", "", "", ""];
    /// Speed plan pieces-host sc-cpu-01 (`CMAC_AMD_TILES_FIRST`, W0 counters): `aux` 1 with the switch
    /// on; `pack_u32x2(map-only sends moved, unmap sends left late)`, `(FLUSH_TILES splits,
    /// submissions that sent mappings first)`, `(alias pool sends moved, reserved-buffer sends
    /// moved)`, `(mappings moved, 0)`.
    TilesFirst = 768, "tiles_first", ["moved_left_late", "splits_first", "alias_reserved", "mappings"];
    /// Speed plan pieces-host sc-diagnostics-07 (`CMAC_AMD_WARP_PASSES_LATE`): `aux` 1 kept off the
    /// hold (Frame Warp off), 2 built after the world shows, 3 the switch on but Frame Warp on at
    /// the hold; `pack_u32x2(build ms, ms from the hold to the build's start)`, `(made 0/1, started
    /// by: 0 the world shows, 1 the warp turned on)`.
    WarpPassesLate = 769, "warp_passes_late", ["build_ms_hold_ms", "made_by", "", ""];
    /// Speed plan pieces-host sc-streaming-06 (`CMAC_AMD_PIECES_MAKE_UNLOCKED`): one large geometry
    /// buffer made. `aux` 1 made outside the lock, 2 made ahead on the worker, 3 the spare
    /// installed, 4 made under the lock (switch off, W0 counters), 5 made outside the lock and let
    /// go; `pack_u32x2(creation µs, MiB)`, `(spare ready 0/1, large buffers)`, `(free units / 256, 0)`.
    PiecesMake = 770, "pieces_make", ["us_mib", "spare_large", "free_units", ""];
    /// Speed plan pieces-host sc-barriers-17 (`CMAC_AMD_PIECES_RWLOCK`, W0 counters), at most once a
    /// second: `aux` bit 0 the switch on, bit 1 counted; `pack_u32x2` of (STATE waits, µs), (of them
    /// by the address lookups, µs), (read-lock waits, µs), (write-lock waits, longest wait µs). When
    /// the mirror goes on: p0-p2 0, p3 the live pieces mirrored.
    PiecesLock = 771, "pieces_lock", ["state_waits_us", "lookup_waits_us", "read_waits_us", "write_waits_longest"];
    /// Speed plan shader-replace sc-gpu-06 (`CMAC_AMD_RT_REPLACE_ONLY`), once at the switch read:
    /// `aux` programs taken; the first three taken (hash, 0 for none); `pack_u32x2(taken, refused)`.
    RtReplaceOnly = 772, "rt_replace_only", ["first", "second", "third", "taken_refused"];
    /// Speed plan shader-replace sc-gpu-06: a taken program's replacement first handed out (once a
    /// program). `aux` 1; the hash; taken so far.
    RtReplaceTaken = 773, "rt_replace_taken", ["program", "taken", "", ""];
    /// Speed plan shader-replace sc-gpu-21 (once, when the replacement folder is read with the switch
    /// set): `aux` the outcome code; the program's hash; taken (0/1); its wide heap's build taken
    /// too (0/1); `pack_u32x2` of the two waterfall counts.
    AmdHeapMerge6d7f = 774, "amd_heap_merge_6d7f", ["program", "taken", "wide", "waterfalls"];
    /// Speed plan shader-replace sc-everything-16: the RGP marks' switch found on (once). `aux` the
    /// plan's bits; driver markers, card timer, title PIX forwarding, W0 counters (each 0/1).
    RgpMarks = 775, "rgp_marks", ["markers", "card_timer", "pix_forward", "w0"];
    /// Speed plan shader-replace sc-everything-16 (W0 counters): the marks' counts. `aux` frames
    /// (capped); `pack_u32x2(seen, not forwarded)`, sent to a host list, of those as ANSI, untimed
    /// "ours:" marks.
    RgpMarkCounts = 776, "rgp_mark_counts", ["seen_unforwarded", "to_host_list", "ansi", "untimed_ours"];
    /// Speed plan shader-replace p09-g1-a (once, when the replacement folder is read with the switch
    /// set): `aux` the outcome code; the program's hash; taken (0/1); its wide heap's build taken too
    /// (0/1); `pack_u32x2(groups, threads)`.
    AmdRaybinScan = 777, "amd_raybin_scan", ["program", "taken", "wide", "groups_threads"];
    /// Speed plan shader-replace p05-s3 (once, when the replacement folder is read with the switch
    /// set): `aux` the outcome code (5: it stood aside for a translator route); the program's hash;
    /// taken (0/1); its wide heap's build taken too (0/1); `pack_u32x2(VGPRs, scratch bytes)` from RGA.
    AmdHand39f0 = 778, "amd_hand_39f0", ["program", "taken", "wide", "vgpr_scratch"];
    /// Speed plan shader-replace to-do X16 (2026-12-28; once, when the replacement folder is read with
    /// `CMAC_AMD_COMPOSITE_FMA` set on an AMD card): `aux` the outcome code (1 taken, 2 no build,
    /// 3 refused, 4 no replacement); the composite's hash; taken (0/1); its wide heap's build taken
    /// too (0/1); `pack_u32x2(VALU before, VALU after)` from RGA.
    AmdCompositeFma = 779, "amd_composite_fma", ["program", "taken", "wide", "valu_before_after"];
    /// Speed plan twin-frame p09-s6 step 1 (W0 counters), one a report window: `aux` 0;
    /// `pack_u16x4(textures counted, the cap, big ones counted, slots kept for them)`, textures turned
    /// away, of them big, the window's frames.
    TwinReadersCap = 785, "amd.w0.twin_readers_cap", ["counts", "turned_away", "big_turned_away", "frames"];
    /// Speed plan twin-frame sc-gpu-03, once a run: `aux` 0; 1 if the title named an exposure
    /// texture, 1 if it has a host copy (what FSR is handed), 1 if auto exposure is on for the
    /// context, the runtime (0 FSR, 1 DittoSR).
    FsrExposure = 786, "amd.fsr_exposure", ["named", "host_copy", "auto_exposure", "runtime"];
    /// Speed plan twin-frame sc-gpu-15 (W0 counters), one a report window with build calls: `aux` the
    /// slots skipped (0: no skip is built); kind (1) slots, kind (2) slots, (calls whose every slot is
    /// kind (1)) << 32 | calls with slots, the window's frames.
    RtDeadPost = 787, "amd.rt_dead_post", ["kind1_slots", "kind2_slots", "calls", "frames"];
    /// Speed plan twin-frame p02-a2 (W0 counters + `CMAC_CARD_TIMES`), one a program with card time in
    /// a window: `aux` the table row (bits 0-7) | the form differs (1 << 8) | a pixel program (1 <<
    /// 9); the hash; (card ns a frame) << 32 | instructions; `pack_u16x4(VGPR, wave << 8 | waves a
    /// SIMD, scratch bytes, waits)`; `pack_u16x4(vmcnt, lgkmcnt, waits in loops, vmcnt in loops)`.
    RgaTable = 788, "amd.w0.rga_table", ["program", "card_ns_instructions", "regs", "waits"];
    /// Speed plan twin-frame p09-a0 (W0 counters), one a clear row a window: `aux` the row | a depth
    /// clear (1 << 8) | rectangles (1 << 9) | stencil cleared (1 << 10); `pack_u16x4(clears, view
    /// format, texture format, made << 8 | match)`; the value (colour r, g bits; depth: depth bits,
    /// stencil); colour b, a bits; `pack_u16x4(width, height, 0, frames)`.
    ClearCensus = 789, "amd.w0.clear_census", ["counts", "value_rg", "value_ba", "size_frames"];
    /// Speed plan twin-frame p09-a0 (W0 counters), one a made row a window: `aux` the row | depth (1
    /// << 8); `pack_u16x4(textures, host format, typeless, made)`; textures made castable, formats
    /// they were made castable to; textures given a clear value, of 1920x1080 or more; frames.
    TargetMade = 790, "amd.w0.target_made", ["counts", "castable_formats", "clear_value_big", "frames"];
    /// Speed plan twin-frame p09-a0 (W0 counters), one a grid row a window: `aux` the row | covers the
    /// top level (1 << 8) | no destination known (1 << 9); the program; `pack_u16x4(texels x, y, z,
    /// dispatches)`; `pack_u16x4(destination width, height, format, levels)`; frames.
    DepthCopyCover = 791, "amd.w0.depth_copy_cover", ["program", "texels_dispatches", "destination", "frames"];
    /// Speed plan twin-frame p09-a0 (W0 counters), one a window with any: `aux` 0; title clears,
    /// copies, resolves and barriers that said their phase first; the window's frames.
    PhaseWords = 792, "amd.w0.phase_words", ["phase_first", "", "", "frames"];
    /// Speed plan barrier-tally sc-barriers-15 (W0 counters): the window's widened barriers ×10,
    /// `pack_u32x2` of (any-access twin, buffer), (FULL, terminal), (depth-common, depth_written
    /// pairs); the window's frames. `aux` 0.
    BarriersWidened = 793, "barriers_widened", ["twin_buffer_x10", "full_terminal_x10", "depth_x10", "frames"];
    /// Speed plan barrier-tally p10-s3 (W0 counters): the window's calls ×10, `pack_u32x2` of (title,
    /// copy waits), (card-copy waits, buffer barriers), (calls sampled, the sampling step); frames.
    BarrierClass = 794, "barrier_class", ["title_copy_x10", "card_copy_buffer_x10", "sampled_every", "frames"];
    /// Speed plan barrier-tally sc-gpu-18: twin globals still given COMMON access ×10 (low 32) |
    /// narrowed ×10 (high 32); the window's frames; of the COMMON ones, those left so for a sync
    /// bit outside the narrowed accesses' pairs ×10 (np-narrow, 2026-12-27). `aux` 0.
    TwinGlobalNarrow = 795, "twin_global_narrow", ["common_narrowed_x10", "frames", "skipped_x10", ""];
    /// Speed plan barrier-tally sc-barriers-10: `pack_u32x2(threads with a shard, of them pooled)`,
    /// `(draws ×10, dispatches ×10)`, barrier tally adds ×10, the window's frames. `aux` 0.
    CounterShards = 796, "counter_shards", ["threads_pooled", "draws_dispatches_x10", "tally_adds_x10", "frames"];
    /// Speed plan barrier-tally sc-gpu-20: `pack_u32x2(transitions put through a batch ×10, calls made
    /// for them ×10)`, batches with a transition ×10, the window's frames. `aux` 0.
    TwinBarrierBatch = 797, "twin_barrier_batch", ["transitions_calls_x10", "batches_x10", "frames", ""];
    /// Speed plan barrier-tally sc-gpu-08 step 1: `pack_u32x2(kept ×10, still widened ×10)`, of the
    /// widened `(texture with a twin, layer-read or castable)` ×10, `(widened by the call,
    /// host_access rewrites)` ×10, the window's frames. `aux` 0.
    TerminalKeep = 798, "terminal_keep", ["kept_widened_x10", "twin_layer_x10", "by_call_rewrites_x10", "frames"];
    /// Speed plan submission p11-s3 counter (W0 counters), each carriers window: `aux` frames; p0
    /// folded | first << 16 | kind << 32 | max_segments << 48; p1 max_words | run_words << 16 | share
    /// << 32 | several << 48; p2 whole | refused << 16 | binding limit << 32 (0 none, 1 MAX_SEGMENTS,
    /// 2 MAX_WORDS, 3 RUN_WORDS, 4 threads' share), counts ×10 in 16 bits; p3 the limits.
    CarrierLimit = 801, "amd.carrier_limit", ["folded_first_kind_max", "words_share", "whole_refused_limit", "limits"];
    /// Speed plan submission sc-barriers-13 counter, each window: `aux` frames; p0 signals | waited
    /// << 16 | long << 32 | lost << 48 (×10); p1 mean | most sent->ended µs << 32; p2 graphics wait µs
    /// a frame | most << 32; p3 KB a frame heap | objects << 16 | taken << 32 | pieces << 48.
    CopySignal = 802, "amd.copy_signal", ["signals_x10", "sent_ended_us", "graphics_wait_us", "kb"];
    /// Speed plan submission sc-barriers-13: the window's longest copy signal. `aux` frames; heap |
    /// objects KB << 32, taken | pieces KB << 32, sent->ended | graphics wait µs << 32 (0xFFFFFFFF
    /// none waited), the copy fence value.
    CopySignalLongest = 803, "amd.copy_signal_longest", ["heap_objects_kb", "taken_pieces_kb", "sent_wait_us", "fence"];
    /// Speed plan submission sc-barriers-13: a copy signal of 20 ms or more, at once; words as
    /// [`EventKind::CopySignalLongest`]; `aux` 0.
    CopySignalLong = 804, "amd.copy_signal_long", ["heap_objects_kb", "taken_pieces_kb", "sent_wait_us", "fence"];
    /// Speed plan submission p11-s1 (W0 counters), the graphics host queue's window, ×10 in 16 bits:
    /// p0 title submissions | J strict | J loose | host fence signals; p1 boundaries back to back |
    /// across met waits | across unread signals | across address-taken signals; p2 across read
    /// signals | unmet waits | forwarded markers | presents; p3 parts cut at memory waits | early
    /// groups | groups at value writes | dropped (raw). `aux` frames.
    SubmitSplits = 805, "amd.w0.submit_splits", ["submissions", "boundaries", "across", "parts"];
    /// Speed plan submission p11-s1: as [`EventKind::SubmitSplits`], the compute host queue's.
    SubmitSplitsCompute = 806, "amd.w0.submit_splits_compute", ["submissions", "boundaries", "across", "parts"];
    /// Speed plan submission p11-s1: the fence-reader audit's window. p0 title signals ×10 | read by a
    /// queue wait | by SetEventOnCompletion | by GetCompletedValue; p1 maybe read from memory | unread
    /// | readers before their signal (×10) | dropped (raw); p2 fences seen | with address taken << 32.
    FenceReaders = 807, "amd.w0.fence_readers", ["signals_x10", "maybe_unread_x10", "fences", ""];
    /// Speed plan submission p07-s1 (W0 counters), a window: `aux` the phase (65-77), 256 the other
    /// phases, 257 all; p0 stretches | lost | unmeasured ×10 | kind << 48; p1 MS primitives | MS
    /// invocations << 32; p2 C invocations | C primitives << 32; p3 PS invocations | rendered of
    /// exported in tenths of a percent << 32 (a frame).
    PipeStats = 808, "amd.w0.pipe_stats", ["stretches_x10", "mesh", "clip", "pixels_rendered"];
    /// Speed plan draw-indirect p08-s2 (W0 counters), one a part a window: `aux` the part (bits 0-2:
    /// 0 graphics roots, 1 compute roots, 2 targets, 3 pipelines, 4 records) | frames << 3; the
    /// part's four words ×10 a frame (the GPU crate's `amd_speed::draw_indirect::events`).
    PerDraw = 809, "amd.w0.per_draw", ["first", "second", "third", "fourth"];
    /// Speed plan draw-indirect p12-s1, once: the more area phases given a line, as bits (bit n:
    /// phase n). `aux` 0.
    AreaPhases = 810, "amd.w0.area_phases", ["phases", "", "", ""];
    /// Speed plan draw-indirect p12-s1, one a checked gather a window: `aux` its place | frames << 3;
    /// dispatches, groups, dispatches with no group (each ×10), the most groups in x one asked.
    GatherGroups = 811, "amd.w0.gather_groups", ["dispatches_x10", "groups_x10", "no_group_x10", "most_x"];
    /// Speed plan draw-indirect p12-g2, one a bucket a window: `aux` the bucket (phase 1, phase 11,
    /// other) | frames << 3; dispatches checked, with no group, records run, records with no group
    /// (each ×10).
    EmptyIndirect = 812, "amd.w0.empty_indirect", ["checked_x10", "no_group_x10", "records_x10", "records_no_group_x10"];
    /// Speed plan draw-indirect sc-everything-08: `aux` part (bits 0-2: window, fence) | filter on
    /// (bit 3) | frames << 4. Window: picks, fast misses, slow misses, hits (×10); fence: rows, bits
    /// set, the filter's bits, 0.
    TunePick = 813, "amd.tune_pick", ["first", "second", "third", "fourth"];
    /// Speed plan draw-indirect p16-s1 (`CMAC_AMD_CLAMP_EARLY`), once a run: `aux` the outcome (0
    /// made here, 1 found made, 2 in play, 3 failed, 4 spawn failed); µs the worker waited, made 0/1.
    ClampEarly = 814, "amd.clamp_early", ["waited_us", "made", "", ""];
    /// Speed plan draw-indirect p08-s4 (`CMAC_AMD_SKIP_SAME_TARGETS`), once a window: `aux` frames;
    /// sets ×10, left out ×10, sets since the start, left out since the start.
    SameTargets = 815, "amd.same_targets", ["sets_x10", "left_out_x10", "sets", "left_out"];
    /// Speed plan draw-indirect p02-s1 (`CMAC_AMD_INDIRECT_SIBLINGS`): `aux` part (bits 0-1: 0
    /// window, 1 census) | frames << 2. Window: taken, refused, refused by cause (`pack_u16x4`: not
    /// made, root, user data, writes buffers), seen with the switch off; census: program, direct
    /// dispatches that bound it, indirect dispatches seen, indirect dispatches that bound it.
    IndirectSibling = 816, "amd.indirect_sibling", ["first", "second", "third", "fourth"];
    /// Speed plan mips p17-a1 (W0 counters), once a minute: the kept mip textures dropped since the
    /// start, by cause: the ceiling, the budget, by age, all three. `aux` 0.
    KeptDrops = 817, "amd.w0.kept_drops", ["ceiling", "budget", "age", "all"];
    /// Speed plan mips p17-a1: their bytes, by cause as [`EventKind::KeptDrops`].
    KeptDropBytes = 818, "amd.w0.kept_drop_bytes", ["ceiling", "budget", "age", "all"];
    /// Speed plan mips p17-a1: textures dropped for the ceiling then asked for again, their bytes,
    /// repeat reads, `pack_u32x2(names remembered as dropped, as held before)`. `aux` the times a
    /// record was emptied at its bound.
    KeptAskedAgain = 819, "amd.w0.kept_asked_again", ["asked_again", "bytes", "repeat_reads", "remembered"];
    /// Speed plan mips p15-a1 (W0 counters): one long mip handles' list. The QPC count at its send,
    /// `pack_u32x2(engine frame, submission)`, `pack_u32x2(ops, CPU µs)`, bytes. `aux` ops left out.
    MipsListLong = 820, "amd.w0.mips_list_long", ["qpc", "frame_submission", "ops_us", "bytes"];
    /// Speed plan mips p15-a1: the minute's lists, `pack_u32x2(ops, most in a list)`, bytes,
    /// `pack_u32x2(CPU µs, most in a list)`. `aux` the long lists.
    MipsLists = 821, "amd.w0.mips_lists", ["lists", "ops_most", "bytes", "us_most"];
    /// Speed plan mips p15-a1: the minute's ops by kind: upload copies, card-detiled pieces,
    /// kept-level copies, `Shows`. `aux` ops left out.
    MipsListKinds = 822, "amd.w0.mips_list_kinds", ["uploads", "card_pieces", "kept_copies", "shows"];
    /// Speed plan mips p15-a1: the minute's pieces detiled by the CPU by reason, `pack_u32x2` two by
    /// two (kept check, CPU image; title reads, shape; out of the read, GPU detile off; format, no
    /// pass). `aux` declined.
    CpuDetileWhy = 823, "amd.w0.cpu_detile_why", ["kept_cpu_image", "reads_shape", "out_gpu_off", "format_no_pass"];
    /// Speed plan mips p15-a1: the minute's CPU-detiled bytes, CPU detile µs, pieces prepared for the
    /// card, their bytes. `aux` 0.
    CpuDetile = 824, "amd.w0.cpu_detile", ["bytes", "us", "card_pieces", "card_bytes"];
    /// Speed plan memory-shadow sc-memory-12 (`CMAC_AMD_LAZY_MERGE_SCRATCH` + W0): calls, allocated,
    /// frames. `aux` frames.
    LazyMergeScratch = 825, "amd.lazy_merge_scratch", ["calls", "allocated", "frames", ""];
    /// Speed plan memory-shadow sc-memory-08: host copies made, format queries saved, size queries
    /// saved, frames. `aux` frames.
    HostCopyQueries = 826, "amd.host_copy_queries", ["copies", "format_saved", "size_saved", "frames"];
    /// Speed plan memory-shadow sc-memory-02: the texture_at cache's hits, misses, epoch bumps,
    /// placed again. `aux` frames.
    TextureAtCache = 827, "amd.texture_at_cache", ["hits", "misses", "epoch_bumps", "placed_again"];
    /// Speed plan memory-shadow sc-memory-01: extents reused, bounds rebuilds, sweep rebuild µs, remap
    /// scan µs. `aux` frames.
    PlacedExtent = 828, "amd.placed_extent", ["reused", "rebuilds", "sweep_us", "remap_us"];
    /// Speed plan memory-shadow sc-memory-11: landings, whole-landing hashes, re-reads skipped, the
    /// largest object landed (bytes). `aux` frames.
    ReadbackHash = 829, "amd.readback_hash", ["landings", "whole_hashes", "rereads_skipped", "largest"];
    /// Speed plan memory-shadow sc-memory-07 (W0): the unchanged probe's misses, miss bytes,
    /// early-stopped, probe µs. `aux` frames.
    ProbeEarlyStop = 830, "amd.probe_early_stop", ["misses", "miss_bytes", "early_stopped", "probe_us"];
    /// Speed plan memory-shadow sc-memory-06: asks, skipped walks, average ranges a walk had (×100),
    /// average ranges at a `writing` call (×100). `aux` frames.
    PendingCover = 831, "amd.pending_cover", ["asks", "skipped", "avg_pending_x100", "avg_writing_x100"];
    /// Speed plan memory-shadow sc-streaming-20 (W0): ranges told, of them batched, lock round trips
    /// saved, entries and views looked at. `aux` frames.
    TellBatch = 832, "amd.tell_batch", ["told", "batched", "round_trips_saved", "looked"];
    /// Speed plan texture-upload sc-barriers-01 (W0), one a report window: `aux` frames (`AUX_SWITCH`
    /// when bus-bound, over 15 GB/s); bytes a frame | from VRAM << 32; video | unmap bytes << 32;
    /// made | lock bytes << 32; row µs a frame | MB/s << 32.
    ObjectBytes = 833, "texture_upload.object_bytes", ["bytes_vram", "video_unmap", "made_lock", "row_us_mbs"];
    /// Speed plan texture-upload sc-streaming-08 step 1 (W0), one a 5 s line: `aux` frames
    /// (`AUX_SWITCH` when a wait was over 2 ms); waits | over 2 ms << 32; total µs; longest µs; gave up.
    HeapPassSettle = 834, "stall.heap_pass_settle", ["waits_long", "total_us", "longest_us", "gave_up"];
    /// Speed plan texture-upload sc-diagnostics-03 (`CMAC_AMD_TEX_OVERLAP_OFF`, W0), one a window:
    /// `aux` frames (`AUX_SWITCH` with the switch); events | skipped << 32; hold µs; longest hold µs.
    TexOverlapOff = 835, "amd.tex_overlap_off", ["events_skipped", "hold_us", "longest_us", ""];
    /// Speed plan texture-upload sc-everything-09 (W0), one a window: `aux` frames (`AUX_SWITCH` with
    /// the switch); made | from heap << 32; driver queries | mismatches << 32; cross-checked.
    AllocSize = 836, "amd.alloc_size", ["made_heap", "queries_mismatches", "checked", ""];
    /// Speed plan texture-upload sc-streaming-28 (W0), one a window: `aux` frames (`AUX_SWITCH` with
    /// the switch); calls | failed << 32; casts saved; total µs; longest µs.
    Residency = 837, "amd.residency", ["calls_failed", "casts_saved", "total_us", "longest_us"];
    /// Speed plan texture-upload sc-memory-05 (`CMAC_AMD_TAKER_SLOTS`), one a stall or hitch report:
    /// `aux` `AUX_SWITCH` | slots scanned; guards' | journal's thread << 32; their stamps' ms; bit 0
    /// guards' same as TAKER, bit 1 journal's, bit 2 TAKER kept; ties (guards' | journal's << 32).
    TakerSlots = 838, "amd.taker_slots", ["threads", "stamps", "same", "ties"];
    /// Speed plan texture-upload sc-streaming-18 (`CMAC_AMD_BUFAHEAD_CARRY`), with each minute line,
    /// since the start: `aux` `AUX_SWITCH` | views carried now; carried | let through << 32; made |
    /// stale << 32; lock waits | not carried at the most << 32; lock wait µs.
    BufaheadCarry = 839, "amd.bufahead", ["carried_let_through", "made_stale", "waits_most", "wait_us"];
    /// Speed plan texture-upload, three kinds in `aux` bits 12-13 (all with `AUX_SWITCH` for the
    /// switch): 1 sc-streaming-19 `amd.mesh_sites` (| queued at most; programs, background | inline
    /// << 32, parse ns, longest parse ns); 2 sc-new-02 `amd.send_bar` (| snapshot bit | frames;
    /// bytes sent up, ranges | copies << 32, snapshot bytes, pool MB | spare MB << 32); 3 sc-gpu-05
    /// `amd.texev_rebar` (| arenas-card bit | frames; copy | bracket µs << 32, back µs | split << 32,
    /// arenas in card memory | fallen back << 32, the gate 0 no / 1 yes / 2 not split in bits 0-1 |
    /// order 66 C3's arena pool: bit 2 `CMAC_AMD_TEXEV_ARENA_POOL` on, bits 3-31 arenas cut from
    /// card-mapped heaps, bits 32-63 those that fell back to committed ones).
    MeshSites = 840, "amd.mesh_sites", ["first", "second", "third", "fourth"];
    /// Speed plan descriptors sc-diagnostics-04 (`CMAC_AMD_FILL_SAMPLE_OFF`), at the first list and at
    /// powers of two: frame-heap fills not counted, lists that held them (totals). `aux` 0.
    FillSampleOff = 841, "amd.fill_sample_off", ["fills", "lists", "", ""];
    /// Speed plan descriptors sc-streaming-21: one heap's sparse pass over released targets: slots
    /// asked under their lock, skipped by their bit, µs, made null. `aux` 0.
    ReleasedSweep = 842, "amd.released_sweep", ["locked", "skipped", "us", "nulled"];
    /// Speed plan descriptors sc-barriers-11: one timed give-back of freed view slots. `aux` 1 with
    /// `CMAC_AMD_SLOT_BATCH` on, 0 the timer alone; slots given back, locked looks skipped, ns,
    /// give-backs so far.
    SlotBatch = 843, "amd.slot_batch", ["frees", "skipped", "ns", "batches"];
    /// Speed plan descriptors sc-streaming-12, at most once a second: view refreshes, µs waited for
    /// the journal's write lock, µs of guarding outside it, pages guarded. `aux` 0.
    WatchView = 844, "amd.watch_view", ["refreshes", "wait_us", "guard_us", "pages"];
    /// Speed plan descriptors sc-streaming-10, at most once a second: commits | already committed <<
    /// 32, commit µs | decommit µs << 32, decommits, warm bytes. `aux` 0.
    WcHeap = 845, "amd.wc_heap", ["commits_committed", "commit_decommit_us", "decommits", "warm_bytes"];
    /// Speed plan descriptors sc-memory-10, at most once a second: `aux` 1 with
    /// `CMAC_AMD_SETTER_STRIPES` on, 0 counters alone; material sets, contended lock takes, binds
    /// that waited for their setter, flips.
    SetterStripes = 846, "amd.setter_stripes", ["sets", "contended", "binds_waited", "flips"];
    /// Speed plan descriptors sc-streaming-09, at most once a second: `aux` 1 with
    /// `CMAC_AMD_VIEWS_LOCKFREE` on, 0 the metric alone; takes | contended << 32, wait p99 | p99.9 ns
    /// << 32, wait µs in all, longest `forget` hold ns.
    ViewsLock = 847, "amd.views_lock", ["takes_contended", "p99_p999_ns", "wait_us", "forget_hold_ns"];
    /// Speed plan descriptors sc-streaming-09 (switch on only), the same second: reads answered by
    /// the copy, of them no view, reads sent to the lock, entries copied. `aux` 0.
    ViewsLockfree = 848, "amd.views_lockfree", ["copy_reads", "no_view", "to_lock", "copied"];
    /// Speed plan submission p07-s1, once a run at the first heap: OPTIONS9 read |
    /// MeshShaderPipelineStatsSupported << 8 | kind << 16; slots a list. `aux` 0.
    PipeStatsCaps = 851, "amd.w0.pipe_stats_caps", ["caps", "slots", "", ""];
    /// Speed plan submission p14-a1 (W0), a window: `aux` frames; p0 copy lists timed | unmeasured |
    /// lost | started 1 ms late (×10, 16 bits); p1 mean | most sent->started µs << 32; p2 mean | most
    /// started->ended µs << 32; p3 started->ended | sent->started µs a frame << 32. Once with `aux` 0:
    /// the caps (p0 OPTIONS3 read | supported << 8 | state << 16, p1 the copy queue's clock Hz).
    CopyTimes = 852, "amd.w0.copy_times", ["lists_x10", "sent_started_us", "started_ended_us", "a_frame_us"];
    /// Speed plan submission p14-a1, a window: p0 title ECL calls | handed to submit-ahead | host ECL
    /// calls on all threads << 32 (×10); p1 title ECL µs a frame | longest << 32; p2 translation wait
    /// | host ECL µs on the title's thread << 32; p3 the rest | host ECL µs on all threads << 32.
    EclSplit = 853, "amd.w0.ecl_split", ["calls_x10", "title_us", "wait_host_us", "rest_all_us"];
    /// Speed plan submission p14-a1, a window: p0 null-event fence waits | events asked for an
    /// unreached value | Sleep(0) | Sleep(1+) (×10); p1 null-event | event ask->value µs << 32; p2
    /// Sleep(0) | Sleep(1+) µs << 32; p3 pacer holds | dry holds (×10) | held µs | dry held µs (16 each).
    TitleWaits = 854, "amd.w0.title_waits", ["waits_x10", "fence_event_us", "sleep_us", "pacer"];
    /// Speed plan submission p11-s3 (`CMAC_AMD_CARRIER_LIMITS`), once a run: max_words, max_segments,
    /// run_words in use; raised mask (bit 0 MAX_WORDS, 1 MAX_SEGMENTS, 2 RUN_WORDS) | stock max_words
    /// << 8. `aux` 0.
    CarrierLimits = 855, "amd.carrier_limits", ["max_words", "max_segments", "run_words", "raised"];
    /// Speed plan submission sc-barriers-06 (`CMAC_AMD_THIN_REUSE`, W0), a window: `aux` frames;
    /// chunks whose pins were appended ×10, inline barrier packets ×10, pin regrows ×10, 1 switch on.
    ThinReuse = 856, "amd.thin_reuse", ["chunks_x10", "inline_packets_x10", "pin_regrows_x10", "switch"];
    /// Speed plan submission p11-s4 (`CMAC_AMD_FOLD_BARRIER_LISTS`), a window: `aux` frames; recordings
    /// folded ×10, title lists with barriers alone still sent ×10, sync lists folded ×10, TINY_WORDS.
    BarrierListFolded = 857, "amd.barrier_list_folded", ["folded_x10", "barrier_only_x10", "sync_folded_x10", "tiny_words"];
    /// Speed plan submission sc-barriers-04 (`CMAC_AMD_UPLOAD_MARK_SCOPED`, W0), a window: `aux`
    /// frames; p0 waits placed | reached | scoped-skipped | for an older mark (×10, 16 bits); p1 marks
    /// sent | buffers tracked << 16 (×10); p2 most marks outstanding; p3 1 switch on.
    UploadMark = 858, "amd.upload_mark", ["waits_x10", "marks_buffers_x10", "most_outstanding", "switch"];
    /// Speed plan twin-frame p09-s3 (`CMAC_AMD_CLEAR_HINT`), one a 5 s window: `aux` 0;
    /// `pack_u16x4(targets set, replaced, typed depth formats, refused)`; (clears of hinted targets,
    /// of them matching), (fast clears, keys learned), (keys mixed, frames), each `pack_u32x2`.
    ClearHint = 923, "amd.clear_hint", ["targets", "clears_matching", "fast_keys", "mixed_frames"];
    /// Speed plan twin-frame p04-a1, one a 5 s window with anything held: `aux` 0; `pack_u32x2` of
    /// (windows skipped, copies in held), (copied late at a use, at a title barrier), (at the close,
    /// at a copy out of another range), (dropped at a reset, frames).
    TwinInSkipped = 924, "amd.twin_in_skipped", ["windows_held", "late_use_barrier", "close_copy_out", "reset_frames"];
    /// Speed plan twin-frame p09-a4(ii), one a 5 s window with a dispatch armed: `aux` 0; (copies in
    /// left out, dispatches armed), (the dispatch also read the texture, its bind failed), (grid
    /// short, not one level, slice and sample) as `pack_u32x2`; `pack_u16x4(a stencil plane, a part
    /// held, 0, frames)`.
    ShadowTwinInSkipped = 925, "amd.shadow_twin_in_skipped", ["left_armed", "read_bind_failed", "short_level_slice", "stencil_part_frames"];
    /// Speed plan order-66 T12-P2 (`CMAC_AMD_PRESENT_BARS`, a spare of twin-frame's range,
    /// 2026-12-28), one a 5 s window with a present that had bars (a framed window of another
    /// aspect): `aux` 1 the switch on; the present's clears of the bars only, of the whole target
    /// (since the start); the last clear's bar pixels; frames in the window.
    AmdPresentBars = 926, "amd.present_bars", ["bars_clears", "whole_clears", "bar_pixels", "frames"];
    /// Speed plan twin-frame p04-s3 (`CMAC_AMD_TWIN_OUT_SKIP`), one a 5 s window with a slot or a
    /// copy out not taken: `aux` (title entries made to wait behind a late copy << 8 | owed copies
    /// out not recorded from UNDEFINED, each at most 0xFF); `pack_u32x2` of (copies out left out, copies in left out),
    /// (late copies at a use, at a title barrier), (discards, inexact); `pack_u16x4(learning << 8 |
    /// armed, tripped << 8 | rejected, raced, frames)`.
    TwinOutSkipped = 927, "amd.twin_out_skipped", ["skipped_ins", "late_use_barrier", "discards_inexact", "slots_raced_frames"];
    /// Speed plan twin-frame p04-s3's discard fix (`CMAC_AMD_TWIN_OUT_SKIP`, order-66 row C1,
    /// 2026-12-28), with the TWINOUT line, one a 5 s window with a discard kept (a title entry from or
    /// into UNDEFINED that keeps the slot's mode) or a use after a cleared one: `aux` uses after a
    /// cleared discard (must be 0), at most 0x7FFF; `pack_u32x2(kept inside a window, outside one)`;
    /// `pack_u32x2(of them clearing an owed copy, layout pairs past the 6 kept)`; `pack_u32x2` of the
    /// most counted pair's title layouts (from, to); `pack_u16x4(its count, 1 when inside a window,
    /// the next rejects' causes as bits, the next trips' causes as bits)` (the GPU crate's
    /// `out_skip::Why` order).
    TwinOutDiscards = 928, "amd.twin_out_discards", ["inside_outside", "cleared_pairs_other", "top_pair", "top_n_inside_causes"];
    /// Speed plan twin-frame sc-gpu-15 (`CMAC_AMD_RT_SKIP_DEAD_POST`), one a 5 s window with a call
    /// counted or a fallback, and once at the latch: `aux` bit 0 1 once latched off by a reader,
    /// bits 1-15 the readers raced by a skipped update (dropped); the kind (1) post-build slots left
    /// out; `pack_u32x2(calls with a skip, of them left with no post-build buffer)`;
    /// `pack_u16x4(readers, recheck misses, top-level kind (1) slots kept, readers' clones refused
    /// a place)`; frames.
    RtPostSkip = 929, "amd.rt_post_skip", ["skipped_slots", "calls_skip_nopost", "readers_misses", "frames"];
    /// Speed plan registry sc-diagnostics-08 (`CMAC_AMD_BB_EXIT_SLOTS`): the stop's slot flush. `aux`
    /// 1 the coalescer was never made (flush skipped), 0 made (flushed as before); bytes not made.
    RegistryExitSlots = 970, "bb.exit_slots", ["bytes_not_made", "", "", ""];
    /// Speed plan registry sc-everything-04 (`CMAC_AMD_JOB_WATCH_MS` set): `aux` 1 the asked watch is
    /// used, 0 not; the watch used (ms), asked (0 unreadable), the job sleep's own, 1 on an AMD card.
    RegistryJobWatch = 971, "amd.job_watch", ["ms_used", "ms_asked", "stock_ms", "amd"];
    /// Speed plan registry sc-everything-12 (`CMAC_AMD_PEEK_DIRECT`, W0), every 1800 updates: `aux`
    /// 1 the switch on; direct loads, `ReadProcessMemory` calls, updates, fixed globals loaded
    /// directly (0-4).
    RegistryPeekDirect = 972, "amd.peek_direct", ["direct", "syscalls", "updates", "globals"];
    /// Speed plan registry sc-barriers-05 (`CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS`): `aux` 0 set but not
    /// used, 1 used, 2 a minute of the split with the mask; the mask; waits skipped by it; µs waited;
    /// out-of-order sets (aux 0/1: 1 on an AMD card).
    RegistryBlockOrderMask = 973, "amd.block_order_mask", ["mask", "skipped", "us_waited", "out_of_order"];
    /// Speed plan registry sc-diagnostics-05 + sc-streaming-26 (W0, `CMAC_AMD_BB_ONLINE_SLOW`), once
    /// a minute: `aux` 1 spaced to 5 s, 0 every tick; passes timed, mean µs, max µs, ticks left for
    /// the next spaced pass.
    RegistryOnlineTick = 974, "bb.online_tick", ["passes", "mean_us", "max_us", "left"];
    /// Speed plan registry sc-everything-14 (`CMAC_AMD_CORE_METER`), once a second: `aux` bit 0 the
    /// detector fired (P over 90 % while E under 40 %), bits 1-14 frames; `pack_u32x2(P, E busy per
    /// mille)`, the process's cycles a frame, `pack_u32x2(recording, render)` and `(jobs, other)`
    /// kilocycles a frame.
    RegistryCoreMeter = 976, "amd.core_meter", ["busy_pe", "cycles", "rec_render_kc", "jobs_other_kc"];
    /// Speed plan registry sc-everything-14: the meter started. `aux` 1 two core classes; P logical
    /// processors, E logical processors, logical read (group 0), the P mask.
    RegistryCoreMeterStart = 977, "amd.core_meter_start", ["p_count", "e_count", "logical", "p_mask"];
    /// Speed plan registry sc-everything-14: the detector's minute (first fire, then once a minute
    /// while it fires). `aux` 1; seconds fired in the window, seconds in the window, fired in the
    /// run, measured in the run.
    RegistryCoreMeterVerdict = 978, "amd.core_meter_verdict", ["fired_window", "window", "fired_run", "run"];
    /// Speed plan registry spare 939 for the start-up guard (`CMAC_AMD_FRAMEHEAP_WAIT`, on unless
    /// `0`, AMD only; the app's `spinfix::frameheap_no_room`): a title thread asked a frame heap for
    /// room before the title set it up (base and state word 0) and waited. Every wait: `aux` the
    /// outcome (bits 0-1: 0 set up and the title's own function serves it, an alignment not the
    /// guard's; 1 served after the set-up, 2 set up but no room, 3 not set up within 2 s, the
    /// title's own path), from the top (bit 2), the heap (bits 3-10), waited inside a global table
    /// rewrite (bit 11: its writer and a stripe held); the size asked in bytes,
    /// µs waited, `pack_u32x2(thread id, frame)`, the caller's offset in the title (0 not found).
    FrameheapUninitWait = 939, "amd.frameheap_uninit_wait", ["size", "us_waited", "thread_frame", "caller"];
    /// Speed plan registry spare 938 for the next plan's translator overhaul (scale-7/scale-8,
    /// `CMAC_AMD_OVERHAUL`, AMD only, nothing armed by default): once at the host's start when the
    /// overhaul arms a program. `aux` the rollout rung (bits 0-3: 1 one program named, 2 a list
    /// named (rungs 2-3), 4 the AMD default table), bit 4 an RDNA 3 card; the programs armed, the
    /// list's digest (the first 8 bytes of BLAKE3 over the sorted hashes, little-endian), the first
    /// program armed, the words of the switch not read.
    AmdOverhaulArmed = 938, "amd.overhaul_armed", ["programs", "list_digest", "first", "unread"];
    /// Speed plan registry spare 933 for the next plan's translator overhaul (scale-7): the driver
    /// refused a pipeline made with an armed program's overhauled form, and the program was sent
    /// back to stock for the rest of the run (its next translation stock, under the stock key).
    /// One per program: `aux` where it was refused (1 root signature, 2 compute pipeline, 3 mesh
    /// pipeline, 4 graphics pipeline); the program, the programs fallen back so far, the programs
    /// armed at the start, the HRESULT (0 none known).
    AmdOverhaulFallback = 933, "amd.overhaul_fallback", ["program", "fallen_back", "armed", "hresult"];
    /// Speed plan registry spare 934, the order 66 measurement build (`CMAC_AMD_O66_MEASURE`,
    /// cmac-gpu `amd_speed::o66_measure`, T02-P3): one own-pass compile (`host::compile`). `aux` bit 0 in the world, bit 1
    /// compiled; `text` the entry; µs, the frame, compiles so far, µs of all so far.
    AmdO66Compile = 934, "amd.o66_compile", ["us", "frame", "compiles", "us_all"];
    /// Speed plan registry spare 935, the order 66 measurement build (T08-P1 narrowed), every 5 s: the title's ray-tracing
    /// calls ×10 a frame: `pack_u32x2(build calls, rehydrate calls)`, `(rehydrated, over a standing
    /// one)`, `(updates made full builds, updates resized)`, `(copy calls, frames)`.
    AmdO66Rt = 935, "amd.o66_rt", ["builds_rehydrates", "rehydrated_over", "full_resized", "copies_frames"];
    /// Speed plan registry spare 936, the order 66 measurement build (T10-P2), every 5 s with a hold: the pacer's holds by
    /// the graphics backlog: `pack_u32x2(holds, went dry during it)`, `(dry at its start, never
    /// dry)`, µs held of those that went dry (a bound of the dry time), µs held of those dry at
    /// the start.
    AmdO66Pacer = 936, "amd.o66_pacer", ["holds_went_dry", "dry_start_never", "us_went_dry", "us_dry_start"];
    /// Speed plan registry spare 937, the order 66 measurement build, by `aux`: 1 the minute's commit split (commit,
    /// working set, the layer's in the PC, the rest; bytes); 2 a budget change (budget before,
    /// now, `pack_u32x2(local available MB, local reserved MB)`, `(non-local budget MB, changes)`);
    /// 3 a program's first not-built drop (program, title address, what is there: 0 nothing, 1 a
    /// top level, 2 a bottom level, 3 inside a structure, 4 no address; its size); 4 the forced
    /// siblings' census (planned, forced, forced with more than one stock pipeline, most of one);
    /// 6 the texture rows (µs a frame: object uploads, mip handles' copies, texture uploads, scrub).
    AmdO66Measure = 937, "amd.o66_measure", ["a", "b", "c", "d"];
    /// The cmac engine's `pipeline::seh` (`CMAC_COMPILER_SEH`, on by default with an AMD card,
    /// 2026-12-28): the host driver's shader compiler crashed inside a pipeline's creation and the
    /// fault was caught; that pipeline was left out (`E_FAIL`) and the run went on. `aux` the access
    /// (0 none, 1 read, 2 write, 9 execute); the text the pipeline's name; the exception code, the
    /// faulting instruction's offset in its module (the address when in none), the address the
    /// access tried, the faults caught so far. The note: kind, mode, module+offset, shaders.
    CompilerFault = 917, "compiler_fault", ["code", "module_offset", "access_address", "caught"];
    /// The waste hunt's item 7 (2026-12-29, the cmac engine's `twinreaders`, AMD cards with
    /// `CMAC_TWIN_READERS` and `CMAC_AMD_W0_COUNTERS`), each window (about 5 s), one a watched
    /// render-size R32G32B32A32_UINT target with any use: `aux` the texture's number;
    /// `pack_u16x4(clears, shader reads, reads after a clear on their own list with no write between,
    /// all ×10 a frame; frames)`; `pack_u16x4(other writes, unordered access ×10 a frame, possible
    /// readers of a clear named (by program and way), writers named)`; `pack_u16x4(width, height,
    /// host format, number)`; `pack_u16x4(reads with the order unknown (their list's first use, the
    /// clear on another list), writes after a clear on their list, writes with the order unknown,
    /// writes after a write, all ×10 a frame)`. Every one of these ways counts as a possible reader
    /// of the clear (a writer until its DXIL shows no load and, a render target, no blend or logic op
    /// and full coverage).
    ClearReads = 911, "amd.w0.clear_reads", ["clears_reads_after_frames", "writes_unordered_named", "size_format_number", "unknown_and_write_ways"];
    /// The waste hunt's item 7 (2026-12-29, with [`EventKind::ClearReads`]), one a program named
    /// for a watched R32G32B32A32_UINT target a window: `aux` 0x100 | the texture's number for a
    /// possible reader of a clear, 0x200 | the number for a writer (the clear itself left out; a
    /// render-target bind or a copy has no program, 0); the program; `pack_u16x4(phase (255 none
    /// named), 1 for compute, uses ×10 a frame, way)`, the way for a possible reader 0 a read after
    /// a clear on its list, 1 a read with the order unknown, 2 a write after a clear, 3 a write with
    /// the order unknown, 4 a write after a write (0 for a writer); frames; 0.
    ClearReader = 912, "amd.w0.clear_reader", ["program", "phase_compute_uses", "frames", "zero"];
    /// Translator round 2, item 2 (the CMAC engine's overhaul, `CMAC_AMD_XR2_SCALAR`, AMD cards,
    /// 2026-12-29), once at the host's start when the switch arms programs past the overhaul's
    /// setting: the programs it names (0 = `all`, every program); of them, those taking the list
    /// fold and those taking the shared bounds; the programs the setting arms besides. Each armed
    /// program's transform runs keep their own log lines. The note says it in words.
    AmdXr2Scalar = 915, "amd_xr2_scalar", ["programs", "list_fold", "shared_bounds", "setting_armed"];
    /// Translator round 2, item 3 (the CMAC engine's `guard_sel`, `CMAC_AMD_XR2_GUARD`, AMD cards,
    /// 2026-12-29), once at the host's start when the switch adds programs to the guarded-write
    /// selects' default: the programs it adds (0 = `all`, every program the default leaves out, form
    /// `gs`); of them, those with the if-region form; 1 when it stands aside (`CMAC_AMD_GUARD_SELECTS`
    /// set wins); the programs the default names before it. Each program it takes is then recorded
    /// by `guard_selects` (982). The note says it in words.
    AmdXr2Guard = 916, "amd_xr2_guard", ["programs", "if_form", "stood_aside", "default_programs"];
}

/// An interned string's id ([`crate::intern`]); 0 = none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StrId(pub u32);

impl StrId {
    pub const NONE: StrId = StrId(0);
    /// The string table was full; the string was not kept.
    pub const OVERFLOW: StrId = StrId(u32::MAX);
}

/// An event's id: 1, 2, 3 … in the order they were recorded; 0 = not
/// recorded (the black box off). Text logs add it as `bb_event=<id>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EventId(pub u64);

/// [`EventRec::aux`]'s top bit: the event has a note ([`crate::event_note`]).
pub const AUX_NOTE: u16 = 0x8000;

/// For the events whose `aux` is frames and a switch: the switch's bit
/// (0x4000; [`AUX_NOTE`] is the black box's own and cleared when an event has
/// no note, so a switch put there was always read off), and the frames' mask.
/// Lane rw-guardlock2, 2026-12-21: `ask_round`, `pre_ask`, `join_ahead`,
/// `ask_rest`, `ask_one`.
pub const AUX_SWITCH: u16 = 0x4000;
pub const AUX_FRAMES: u16 = 0x3fff;

/// [`EventKind::AmdPromoteCbvs`]'s `aux`: a program the translator took (cut plan X6).
pub const AMD_PROMOTE_TOLD: u16 = 1;
/// [`EventKind::AmdPromoteCbvs`]'s `aux`: a bind of a promoted view shorter than its fixed reads.
pub const AMD_PROMOTE_PAST: u16 = 2;

/// [`EventKind::PipelineGuard`]'s `aux`: the driver's compiler taken as hung on the pipeline this run.
pub const PIPELINE_GUARD_HUNG: u16 = 1;
/// [`EventKind::PipelineGuard`]'s `aux`: the driver's compiler crashed on the pipeline this run.
pub const PIPELINE_GUARD_CRASHED: u16 = 2;
/// [`EventKind::PipelineGuard`]'s `aux`: left out by a `warm-bad.txt` line naming its very form.
pub const PIPELINE_GUARD_SKIPPED: u16 = 3;
/// [`EventKind::PipelineGuard`]'s `aux`: left out by a `warm-bad.txt` line naming no form (by hand,
/// or written before the form tag): every form of it, the stock one too.
pub const PIPELINE_GUARD_SKIPPED_ANY: u16 = 4;
/// [`EventKind::PipelineGuard`]'s `aux`: its draws and dispatches dropped so far (`count`).
pub const PIPELINE_GUARD_DROPPED: u16 = 5;

/// One event: a fixed 64-byte record.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventRec {
    /// [`EventId`]'s number.
    pub id: u64,
    /// Microseconds since the session started.
    pub us: u64,
    /// The frame being made when it was recorded (the last [`crate::frame`]'s number).
    pub frame: u32,
    /// [`EventKind`]'s code.
    pub kind: u16,
    /// Bits 0..15: the kind's small extra value; bit 15: [`AUX_NOTE`].
    pub aux: u16,
    /// An interned string ([`StrId`]): a lock's name, a log target, a setting.
    pub text: u32,
    /// The OS thread id of the thread that recorded it.
    pub thread: u32,
    /// The kind's payload ([`EventKind::fields`]).
    pub p: [u64; 4],
}

const _: () = assert!(std::mem::size_of::<EventRec>() == 64);

impl EventRec {
    pub fn kind(&self) -> Option<EventKind> {
        EventKind::from_code(self.kind)
    }

    pub fn kind_code(&self) -> u16 {
        self.kind
    }

    pub fn has_note(&self) -> bool {
        self.aux & AUX_NOTE != 0
    }

    pub fn text_id(&self) -> StrId {
        StrId(self.text)
    }

    /// The payload word named `field` (from [`EventKind::fields`]).
    pub fn field(&self, field: &str) -> Option<u64> {
        let kind = self.kind()?;
        kind.fields().iter().position(|f| !f.is_empty() && *f == field).map(|i| self.p[i])
    }

    /// The ring's 7 words (the id is the ring index + 1).
    pub(crate) fn ring_words(&self) -> [u64; 7] {
        [
            self.us,
            self.frame as u64 | (self.kind as u64) << 32 | (self.aux as u64) << 48,
            self.text as u64 | (self.thread as u64) << 32,
            self.p[0],
            self.p[1],
            self.p[2],
            self.p[3],
        ]
    }

    pub(crate) fn from_words(id: u64, w: &[u64; 7]) -> EventRec {
        EventRec {
            id,
            us: w[0],
            frame: w[1] as u32,
            kind: (w[1] >> 32) as u16,
            aux: (w[1] >> 48) as u16,
            text: w[2] as u32,
            thread: (w[2] >> 32) as u32,
            p: [w[3], w[4], w[5], w[6]],
        }
    }
}

/// A texture's format (16 bits), width and height (24 bits each) in one word.
pub fn pack_fmt_w_h(format: u32, width: u32, height: u32) -> u64 {
    (format as u64 & 0xFFFF) << 48 | (width as u64 & 0xFF_FFFF) << 24 | (height as u64 & 0xFF_FFFF)
}

/// [`pack_fmt_w_h`]'s format, width and height.
pub fn unpack_fmt_w_h(word: u64) -> (u32, u32, u32) {
    ((word >> 48) as u32, (word >> 24) as u32 & 0xFF_FFFF, word as u32 & 0xFF_FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_consistent() {
        assert_eq!(COLS, ALL_COLS.len());
        for (i, c) in ALL_COLS.iter().enumerate() {
            assert_eq!(c.index(), i);
            assert_eq!(Col::from_name(c.name()), Some(*c));
            assert!(!c.def().help.is_empty());
        }
        let mut names: Vec<_> = COUNTERS.iter().map(|c| c.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COLS, "column names are unique");
        assert!(std::mem::size_of::<FrameRec>() <= 2048);
        for (_, a, b) in RESERVED_COLS {
            assert!(a.index() <= b.index());
        }
        for k in EventKind::ALL {
            assert_eq!(EventKind::from_code(*k as u16), Some(*k));
            assert!(!k.help().is_empty());
        }
    }

    /// The AMD speed plan's lane ranges (registry step 0, 2026-12-26): free when reserved (no
    /// other lane's range, no detector id; a named kind only once its lane used the code, named
    /// at the hook pass), apart from each other, and the lane `lane_of` says.
    #[test]
    fn speed_plan_ranges_are_free_and_apart() {
        use reserved_events::{SPEED_PLAN, lane_of, speed_plan_lane};
        let others = [
            reserved_events::CARS,
            reserved_events::COMPACTION,
            reserved_events::MEMORY,
            reserved_events::RT_ACCURACY,
            reserved_events::CPU,
            reserved_events::BLACK_BOX,
            reserved_events::SPEED,
            reserved_events::TUNING,
            reserved_events::TUNING_MORE,
            reserved_events::LIBRARY,
        ];
        let mut seen = std::collections::HashSet::new();
        let mut codes = 0;
        for (range, lane) in SPEED_PLAN {
            assert!(lane.starts_with("speed plan: "), "{lane}");
            for code in range.clone() {
                codes += 1;
                assert!(seen.insert(code), "{code} in two speed plan ranges");
                if let Some(k) = EventKind::from_code(code) {
                    assert!(k.help().starts_with(" Speed plan "), "{code} ({k:?}) is not a speed plan kind");
                    assert!(!k.fields()[0].is_empty(), "{k:?} names its first word");
                }
                assert!(!others.iter().any(|r| r.contains(&code)), "{code} in another lane's range");
                assert_ne!(code, reserved_events::TUNING_SWITCH_ARM);
                assert!(
                    !reserved_detectors::LEARNING.iter().any(|d| d.0 == code),
                    "{code} is a learning detector's id"
                );
                assert_eq!(lane_of(code), Some(*lane));
                assert_eq!(speed_plan_lane(code), Some(*lane));
            }
        }
        // 15 lanes of 8, the registry's 8, its 20 spares, two overflows of 7 and 8.
        // (And shader-replace's second range, 733-736, translator plan phase 3, 2026-12-28.)
        // (And the waste hunt's 913-914, 2026-12-29.)
        // (And the waste hunt's 918-919, `CMAC_AMD_HEAP_SAME`, 2026-12-29.)
        // (And Mud-Vision's 1002-1023, 2026-12-29.)
        assert_eq!(codes, 14 * 8 + 8 + 20 + 7 + 8 + 4 + 2 + 2 + 22);
        assert_eq!(speed_plan_lane(975), None);
        assert_eq!(speed_plan_lane(729), None);
    }

    /// Mud-Vision's range (2026-12-29): 1002-1023 is the speed plan's (so `amd_speed::event`
    /// accepts every code), 1001 and 1024 are not; 1002-1023 are named in order, none spare.
    #[test]
    fn mudvision_range_is_in_the_speed_plan() {
        use reserved_events::{MUDVISION, lane_of, speed_plan_lane};
        assert_eq!(MUDVISION, 1002..1024);
        for code in MUDVISION {
            assert_eq!(speed_plan_lane(code), Some("speed plan: mud-vision"), "{code}");
            assert_eq!(lane_of(code), Some("speed plan: mud-vision"), "{code}");
        }
        assert_eq!(speed_plan_lane(1001), None);
        assert_eq!(speed_plan_lane(1024), None);
        let names = [
            "mudvision_state",
            "mudvision_stamps",
            "mudvision_probe",
            "mudvision_camera_ahead",
            "mudvision_slides",
            "mudvision_queue",
            "mudvision_target",
            "mudvision_present",
            "mudvision_spacing",
            "mudvision_simstep",
            "mudvision_shadow",
            "mudvision_reflect",
            "mudvision_fill",
            "mudvision_inputcam",
            "mudvision_gates",
            "mudvision_antilag",
            "mudvision_memory",
            "mudvision_guard",
            "mudvision_capture",
            "mudvision_slide1",
            "mudvision_pace",
            "mudvision_anchor",
        ];
        for (i, name) in names.iter().enumerate() {
            let k = EventKind::from_code(1002 + i as u16).unwrap_or_else(|| panic!("{} not named", 1002 + i));
            assert_eq!(k.name(), *name);
            assert!(k.help().starts_with(" Speed plan mud-vision "), "{k:?}");
        }
        assert_eq!(names.len(), MUDVISION.len(), "every code named");
    }

    /// The speed plan's kinds named at the hook pass (2026-12-26): each sits in a speed plan
    /// range, names its first word, and every code a lane records has a name (at least 133: the
    /// lanes' 120, the 7 spares given to mips and pieces-host, sc-gpu-15's 929, shader-replace's 778
    /// (p05-s3), 738 its twin, 939 the frame heap guard, 739 p04-s3's slots, 758 the kept ceiling
    /// live and 759 the lists that did not close).
    /// Counted, not a constant (2026-12-26): branches that each add a kind would all edit one
    /// constant the same way and merge silently to a wrong count.
    #[test]
    fn speed_plan_kinds_are_named_in_their_ranges() {
        use reserved_events::speed_plan_lane;
        let named: Vec<EventKind> =
            EventKind::ALL.iter().copied().filter(|k| k.help().starts_with(" Speed plan ")).collect();
        let in_ranges = EventKind::ALL.iter().filter(|k| speed_plan_lane(**k as u16).is_some()).count();
        assert_eq!(named.len(), in_ranges, "every kind in a speed plan range is named as the speed plan's");
        assert!(named.len() >= 133, "{} speed plan kinds: one was lost", named.len());
        for k in &named {
            let code = *k as u16;
            assert!(speed_plan_lane(code).is_some(), "{k:?} ({code}) outside the speed plan ranges");
            assert!(!k.fields()[0].is_empty(), "{k:?}");
        }
        for code in [714, 715, 716, 717, 718, 719, 737, 738, 739, 758, 759, 933, 938, 939] {
            assert_eq!(speed_plan_lane(code), Some("speed plan: registry (spare)"), "{code}");
            assert!(EventKind::from_code(code).is_some(), "spare {code} given out and named");
        }
        assert_eq!(EventKind::from_code(738), Some(EventKind::AmdP05s3Twin));
        assert_eq!(EventKind::AmdP05s3Twin.name(), "amd.p05s3.twin");
        assert_eq!(EventKind::from_code(739), Some(EventKind::TwinOutSlots));
        assert_eq!(EventKind::TwinOutSlots.name(), "amd.twin_out_slots");
        assert_eq!(EventKind::from_code(758), Some(EventKind::MipsKeptLive));
        assert_eq!(EventKind::MipsKeptLive.name(), "amd.kept_mips_live");
        assert_eq!(EventKind::from_code(759), Some(EventKind::ListsNotClosed));
        assert_eq!(EventKind::ListsNotClosed.name(), "lists_not_closed");
        // (933 and 938: the next plan's translator overhaul, np-n1harness, 2026-12-27.)
        assert_eq!(EventKind::from_code(933), Some(EventKind::AmdOverhaulFallback));
        assert_eq!(EventKind::AmdOverhaulFallback.name(), "amd.overhaul_fallback");
        assert_eq!(EventKind::from_code(938), Some(EventKind::AmdOverhaulArmed));
        assert_eq!(EventKind::AmdOverhaulArmed.name(), "amd.overhaul_armed");
        // (934-937: the order 66 measurement build, o66-measure, 2026-12-28; the registry's
        // spares are all given out now.)
        assert_eq!(EventKind::from_code(934), Some(EventKind::AmdO66Compile));
        assert_eq!(EventKind::from_code(935), Some(EventKind::AmdO66Rt));
        assert_eq!(EventKind::from_code(936), Some(EventKind::AmdO66Pacer));
        assert_eq!(EventKind::from_code(937), Some(EventKind::AmdO66Measure));
        assert_eq!(EventKind::AmdO66Measure.name(), "amd.o66_measure");
        assert_eq!(EventKind::from_code(970), Some(EventKind::RegistryExitSlots));
        assert_eq!(EventKind::RegistryOnlineTick.name(), "bb.online_tick");
    }

    /// The learning plan's registry (2026-12-23, plan §7): its 25 kinds sit in its ranges, its
    /// ranges hold nothing else, 883 stays free, and its detector ids are free or taken by the
    /// detector named for them.
    #[test]
    fn learning_kinds_are_in_their_ranges() {
        use reserved_events::{LIBRARY, TUNING, TUNING_MORE, TUNING_SWITCH_ARM, lane_of};
        let learning = [
            EventKind::TuningChoice,
            EventKind::TuningReject,
            EventKind::ConstSpecialize,
            EventKind::LdsAutoTrim,
            EventKind::TuningSession,
            EventKind::TuningCheck,
            EventKind::ConstGuard,
            EventKind::TuningSafety,
            EventKind::TuneTranslate,
            EventKind::TuneSiblings,
            EventKind::TuneSlot,
            EventKind::TuningCheckCost,
            EventKind::TuningDuel,
            EventKind::TuningDuelDrops,
            EventKind::TuningConfirm,
            EventKind::StreamAtHitch,
            EventKind::LibraryMinute,
            EventKind::AreaLearned,
            EventKind::PrefetchMinute,
            EventKind::LibraryUpkeep,
            EventKind::PrefetchMore,
            EventKind::StreamCostMinute,
            EventKind::LibraryDetiledOff,
            EventKind::LearningReset,
            EventKind::PrefetchState,
        ];
        let in_ranges = |c: u16| TUNING.contains(&c) || TUNING_MORE.contains(&c) || LIBRARY.contains(&c);
        for k in learning {
            let c = k as u16;
            assert!(in_ranges(c), "{k:?} ({c}) outside the learning ranges");
            assert!(lane_of(c).is_some_and(|l| l.starts_with("learning")), "{k:?}");
            assert!(k.fields().iter().all(|f| !f.is_empty()), "{k:?} names its four words");
            assert!(!k.help().is_empty());
        }
        for k in EventKind::ALL {
            let c = *k as u16;
            assert!(!in_ranges(c) || learning.contains(k), "{k:?} ({c}) inside a learning range");
            assert_ne!(c, TUNING_SWITCH_ARM, "883 is held for the switch duel's arm");
        }
        assert_eq!(lane_of(TUNING_SWITCH_ARM), Some("learning: shaders"));
        assert_eq!(lane_of(881), Some("learning: shaders"));
        assert_eq!(lane_of(882), None, "the range ends at 881");
        assert_eq!(lane_of(909), Some("learning: library"));
        assert_eq!(lane_of(910), None);
        assert_eq!(lane_of(870), None, "GDFG's codes are not the learning plan's");
        // Names are unique across the whole table.
        let mut names: Vec<&str> = EventKind::ALL.iter().map(|k| k.name()).collect();
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "event names are unique");
        // The detector ids.
        let mut ids: Vec<u16> = reserved_detectors::LEARNING.iter().map(|(i, _, _)| *i).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), reserved_detectors::LEARNING.len(), "one claim an id");
        for d in crate::detect::DETECTORS {
            if let Some(name) = reserved_detectors::name_of(d.id) {
                assert_eq!(d.name, name, "detector id {} is claimed for {name}", d.id);
            }
        }
        for (_, name, _) in reserved_detectors::LEARNING {
            assert!(
                crate::detect::DETECTORS.iter().all(|d| d.name != *name || reserved_detectors::name_of(d.id) == Some(name)),
                "{name} under another id"
            );
        }
    }

    #[test]
    fn event_words_round_trip() {
        let e = EventRec {
            id: 9,
            us: 123,
            frame: 77,
            kind: EventKind::Reupload as u16,
            aux: AUX_NOTE | 5,
            text: 3,
            thread: 4242,
            p: [1, u64::MAX, 3, pack_fmt_w_h(71, 4096, 2048)],
        };
        assert_eq!(EventRec::from_words(9, &e.ring_words()), e);
        assert_eq!(unpack_fmt_w_h(e.p[3]), (71, 4096, 2048));
        assert_eq!(e.field("bytes"), Some(3));
        assert!(e.has_note());
    }
}
