//! The black box in the CMAC Engine (2026-12-22, one engine for both card
//! makers): Mudskipper's always-on recorder (`mudskipper-blackbox`,
//! `docs/blackbox.md`) fed from the counters this engine already keeps, so
//! nothing is timed twice. Started once at the run's start ([`start`], from
//! `apps/cmac` `run`), one frame record a title present ([`frame`], from the
//! host's frame meter, beside the F2 recording's), F4 marks ([`mark_f4`]),
//! stopped at the end with its HTML report ([`stop`]). The same session files
//! (`%LOCALAPPDATA%\mudskipper\blackbox\session-*.bb`), columns, event codes
//! and switches (`MUD_BB`, `MUD_BB_MB`, `MUD_BB_DISK_MB`, `MUD_BB_SYNC`,
//! `MUD_BB_LOG_TARGETS`) as Mudskipper's AMD engine, so `mudskipper report`
//! and the test scripts read either engine's runs.
//!
//! Where the columns come from (the F2 recording's own sources):
//! - frame time: the time between the title's presents, taken here;
//! - card time: the frame less the card's idle time (`host::frame_clocks`,
//!   the card clock), as the F2 recording's `card` figure;
//! - submit and line time: the submitting thread's preparing and waiting
//!   (`host::frame_clocks`), the F2 recording's `submit` figure;
//! - draws and dispatches (`draw::drawn`, `draw::dispatched`), presents
//!   (`overlay::perf::presents`), pipelines made (`pipeline::host_counts`);
//! - the card's memory as the host's memory look last read it
//!   ([`note_video_memory`]), the process's RAM once a second on `mud-bb`.
//!
//! Lane bb2 (2026-12-22) adds: the card by pass from `crate::cardzones`
//! with `CMAC_CARD_TIMES` (the `card_*`/`lane_speed_card_*` columns and
//! `card_part` events, [`cardpass`]); the named waits of the stall
//! watcher's slots (`crate::stall::take_named`) as `stall_waits` events on
//! hitch frames ([`hitch_waits`]); worst frames (event 405,
//! [`worst_frame`]); the bench window `MUD_BENCH_RUN` ([`bench`]).
//!
//! Each frame costs a handful of atomic loads and one ring write; the lock
//! taken is this module's own and only the present path takes it.

use mudskipper_blackbox::{self as bb, Col, FrameRec, flags};

mod bench;
pub(crate) mod cardpass;
pub(crate) mod shape;
// The learning plan (2026-12-23): Phase 0's streaming figures; System B's and C's events.
pub mod storage;
pub(crate) mod tune;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// What the run knows of itself at its start (`apps/cmac` `run`).
pub struct RunInfo<'a> {
    /// Our build (version and profile).
    pub build: &'a str,
    /// The game program's hash and its build's name (`unknown` where not known).
    pub game_hash: &'a str,
    pub game_build: &'a str,
    /// The cache folder's kind (`cmac_core::config::CacheFrom::word`: `launcher-default`,
    /// `engine-default` or `elsewhere`), kept as the meta `cache.from` (2026-12-27, the
    /// cold-cache flights). Never a path.
    pub cache_from: &'a str,
}

/// The columns this engine leaves 0 for want of a source (the report names
/// them, `bb.columns_without_source`): the AMD engine's own systems.
const NO_SOURCE: [Col; 10] = [
    Col::WaitQueueUs,
    Col::WaitTitleUs,
    Col::WaitMemoryUs,
    Col::Uploads,
    Col::UploadBytes,
    Col::ShadersCompiled,
    Col::VramOurs,
    Col::TitleMainCpuUs,
    Col::TitleRenderCpuUs,
    Col::StallUs,
];

// ---- the hitch line's waits (`host::hitch_line`) ----

/// The frame's waits as the hitch line took them at its present
/// (`host::HITCH_*` slots, µs; stored whole each present, so a reading is
/// the last frame's): the black box's wait columns come from these, not a
/// timer of their own.
static WAITS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// `host::hitch_line`: the frame's waits by slot, as it swapped them out.
pub(crate) fn note_waits(us: &[u64; 10]) {
    for (a, v) in WAITS.iter().zip(us) {
        a.store(*v, Relaxed);
    }
}

/// Starts the black box (once; `MUD_BB=0`: not), with the PC in the
/// header, the builds as meta, and every `MUD_*`/`CMAC_*` switch set as a
/// setting event. Nothing here can stop the run: a failure is a log line.
pub fn start(info: &RunInfo<'_>) {
    let mut cfg = bb::Config::from_env(info.build);
    if !cfg.enabled {
        tracing::info!("black box: off (MUD_BB=0)");
        return;
    }
    cfg.pc.extend(pc());
    let switches = cfg.switches.clone();
    match bb::start(cfg) {
        Ok(Some(path)) => {
            bb::set_meta("engine", "cmac");
            bb::set_meta("game.hash", info.game_hash);
            bb::set_meta("game.build", info.game_build);
            bb::set_meta("exe.build", info.build);
            bb::set_meta("cache.from", info.cache_from);
            if let Some(id) = exe_id() {
                bb::set_meta("exe.id", &id);
            }
            let none: Vec<&str> = NO_SOURCE.iter().map(|c| c.name()).collect();
            bb::set_meta("bb.columns_without_source", &none.join(","));
            // (What the four fields of this engine's `stall_waits` events are.)
            bb::set_meta("stall_waits.groups", &crate::stall::NAMED_GROUPS.join(","));
            for (name, value) in &switches {
                bb::setting(name, value);
            }
            bb::on_tick(Box::new(tick));
            // The online detectors (verdicts while the run goes on).
            crate::amd_speed::registry::before_online_detectors(); // sc-diagnostics-05: off = today's pass
            crate::amd_speed::risk_start(); // np-n1risk: soak mode, validation items; off = nothing
            mudskipper_blackbox::detect::install_online();
            // A killed run's report, written a minute in (sc-streaming-25: by the launcher before the
            // start instead, on AMD with CMAC_AMD_BB_REPORT_AT_START; `cache_async::launcher_wrote_report`).
            if !crate::amd_speed::cache_async::launcher_wrote_report() {
                report_missing_later();
            }
            tracing::info!(path = %path.display(), switches = switches.len(), "black box: session file {}", path.display());
        }
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "black box: not started"),
    }
}

/// Writes what is left, stops the writer and writes the run's HTML report
/// beside its session file (the run's end; once, later calls do nothing).
pub fn stop() {
    static STOPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !bb::running() || STOPPED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    if let Some(line) = status_line() {
        tracing::info!("{line} (stopping)");
    }
    shader_census("the run's end");
    crate::amd_speed::registry::before_bb_stop(); // sc-diagnostics-08: off = today's exit
    crate::amd_speed::risk_stop(); // np-n1risk: soak result, validation verdicts; off = nothing
    bb::stop();
    match mudskipper_blackbox::report::write_latest() {
        Ok(Some(page)) => tracing::info!(path = %page.display(), "black box: report {}", page.display()),
        Ok(None) => {}
        Err(e) => tracing::warn!(error = %e, "black box: report not written"),
    }
}

/// The host GPU failed (device removed or hung): the loss as the AMD
/// engine's `device_lost_context` event (event 14: reason, fences, frame;
/// this engine names the reason in the note), then the session is ended and
/// reported before the process ends.
pub fn failed(what: &str) {
    // (Lane bb3: the last submission counts and shape, events 861 and 860, before the loss.)
    shape::at_loss();
    if bb::running() {
        // (2026-12-22: with the memory paths that were live, [`note_memory_path`].)
        let mut note = format!("{what}\nmemory paths: {}", memory_paths_text());
        // (risk-3, `CMAC_AMD_SOAK` (AMD): the soak's attribution; off, nothing.)
        if let Some(soak) = crate::amd_speed::soak::removal_note(what) {
            note.push_str("\n");
            note.push_str(&soak);
        }
        bb::event_note(bb::EventKind::DeviceLostContext, bb::StrId::NONE, [0, 0, 0, u64::from(bb::current_frame())], &note);
        stop();
    }
}

// ---- the card by pass (`crate::cardzones`, `CMAC_CARD_TIMES`) ----

/// [`Raw::card`]'s length and the places of the timed total and the time
/// between lists after the passes.
const TIMED: usize = cardpass::PASSES.len();
const BETWEEN: usize = TIMED + 1;
const CARD_GAUGES: usize = BETWEEN + 1;
static CARD: [AtomicU64; CARD_GAUGES] = [const { AtomicU64::new(0) }; CARD_GAUGES];

/// `crate::cardzones::report`'s window (every frame line, about 5 s): its
/// means go into every frame record until the next, and each part with
/// time is a `card_part` event (305: µs a frame, stretches ×10 a frame,
/// kinds of work, the window's frames).
pub(crate) fn note_card(w: cardpass::Window) {
    for (a, v) in CARD.iter().zip(w.passes) {
        a.store(v, Relaxed);
    }
    CARD[TIMED].store(w.timed, Relaxed);
    CARD[BETWEEN].store(w.between, Relaxed);
    for (part, [us, x10, kinds]) in w.parts {
        bb::event_with(bb::EventKind::CardPart, part as u16, bb::StrId::NONE, [us, x10, kinds, w.frames]);
    }
}

/// `crate::cardzones::report`'s window (about 5 s, with `CMAC_CARD_TIMES` only), for each
/// heavy render phase (lighting always): its heaviest kinds of work as `phase_program`
/// events (890), at most `cardzones::PHASE_ROWS_KEPT` a phase: `text` "<phase> | <kind>",
/// `aux` its rank in the phase (0 the heaviest), µs a frame, stretches ×10 a frame, draws
/// and dispatches ×10 a frame, the window's frames (2026-12-23).
pub(crate) fn note_phase_programs(d: &crate::cardzones::PhaseDetail, frames: f64) {
    for (rank, r) in d.rows.iter().take(crate::cardzones::PHASE_ROWS_KEPT).enumerate() {
        let text = bb::intern(&format!("{}{}{}", d.phase, bb::PHASE_PROGRAM_SEP, r.name));
        let p = [
            (r.ms * 1000.0).round() as u64,
            (r.stretches * 10.0).round() as u64,
            (r.calls_a_frame(frames) * 10.0).round() as u64,
            frames as u64,
        ];
        bb::event_with(bb::EventKind::PhaseProgram, rank as u16, text, p);
    }
}

/// `crate::rec::line`'s window (`rec::LINE_SECONDS`, every run; 2026-12-23, idle-gap plan M2):
/// the title's host lists a frame as `host_lists` (922): submitted ×10, left out ×10 | extra
/// lists ×10 << 32, sent with barriers alone ×10, runs of 2 or more of those ×10 | the longest
/// run << 32; `aux` the window's frames, with `AUX_SWITCH` where `CMAC_DEBUG_EXTRA_LISTS` is set.
pub(crate) fn note_host_lists(p: [u64; 4], frames: u64, extra: bool) {
    let aux = frames.min(u64::from(bb::AUX_FRAMES)) as u16 | if extra { bb::AUX_SWITCH } else { 0 };
    bb::event_with(bb::EventKind::HostLists, aux, bb::StrId::NONE, p);
}

/// The same window, what the sent lists hold (idle-2 lane LISTS, 2026-12-23), as
/// `list_shapes` (947): sent ×10, with a draw or dispatch ×10, with commands but no draw
/// ×10, with barriers alone ×10 | what the extra lists hold (`rec::ExtraKind`) << 32; `aux`
/// as for [`note_host_lists`].
pub(crate) fn note_list_shapes(p: [u64; 4], frames: u64, extra: bool) {
    let aux = frames.min(u64::from(bb::AUX_FRAMES)) as u16 | if extra { bb::AUX_SWITCH } else { 0 };
    bb::event_with(bb::EventKind::ListShapes, aux, bb::StrId::NONE, p);
}

/// `crate::queues::handoffs_report`'s window (`CMAC_CARD_TIMES`' report, any build; cut plan
/// T7, 2026-12-25): the hand-offs between the host queues a frame as `queue_handoffs` (959),
/// the words `queues::handoffs_payload` packed; `aux` the window's frames.
pub(crate) fn note_queue_handoffs(p: [u64; 4], frames: u64) {
    let aux = frames.min(u64::from(bb::AUX_FRAMES)) as u16;
    bb::event_with(bb::EventKind::QueueHandoffs, aux, bb::StrId::NONE, p);
}

/// `crate::rtq::line`'s window (`CMAC_AMD_RT_BUILD_QUEUE`, AMD cards; cut plan G-K4, 2026-12-25):
/// the phase-78 builds moved to the second host queue a frame as `rt_build_queue` (979), the words
/// `rtq::payload` packed; `aux` the window's frames.
pub(crate) fn note_rt_build_queue(p: [u64; 4], frames: u64) {
    let aux = frames.min(u64::from(bb::AUX_FRAMES)) as u16;
    bb::event_with(bb::EventKind::RtBuildQueue, aux, bb::StrId::NONE, p);
}

/// Once a run, at the first carriers line (`host::carrying::line`; idle-2 lane LISTS,
/// 2026-12-23): `carriers_state` (945). `aux` bit 0 `CMAC_CARRIERS` asked for, bit 1 on,
/// bit 2 an AMD card; `text` why it was refused ("" where it was not); the refusal's code
/// (`carrying::Refusal`), `CMAC_D3D12_DRED`'s mode (0 off, 1 the layer's notes, 2 `hw`).
pub(crate) fn note_carriers_state(aux: u16, why: &str, refusal: u64, dred: u64) {
    let text = if why.is_empty() { bb::StrId::NONE } else { bb::intern(why) };
    bb::event_with(bb::EventKind::CarriersState, aux, text, [refusal, dred, 0, 0]);
}

/// The carriers line's window (`host::carrying::line`, with carriers on): `carriers_window`
/// (946), title recordings ×10 a frame, host lists that took them ×10, small ones held ×10 |
/// joined ×10 << 32, parted ×10 | left open unused ×10 << 32; `aux` the window's frames.
pub(crate) fn note_carriers_window(p: [u64; 4], frames: u64) {
    bb::event_with(bb::EventKind::CarriersWindow, frames.min(u64::from(bb::AUX_FRAMES)) as u16, bb::StrId::NONE, p);
}

/// `crate::rtstate::report`'s window (about 5 s, `CMAC_RT_STATE_LOG` only): read barrier
/// entries widened ×10 a frame, of them on render-target or depth textures ×10, in the post
/// effects and water phases ×10, the window's frames (`rt_state_widened`, 896; 2026-12-23).
pub(crate) fn note_rt_state_widened(p: [u64; 4]) {
    bb::event_with(bb::EventKind::RtStateWidened, 0, bb::StrId::NONE, p);
}

/// `crate::antilag`'s window (about 5 s while Anti-Lag 2 is given to the driver; lane idle2-pacing
/// 2026-12-23): the driver's `Update` calls, µs in them, the longest, those of 1 ms or more
/// (`antilag_update`, 955).
#[cfg(windows)]
pub(crate) fn note_antilag_update(p: [u64; 4], aux: u16) {
    bb::event_with(bb::EventKind::AntiLagUpdate, aux & 0x7fff, bb::StrId::NONE, p);
}

/// `crate::submitzones`' hitch frame (AMD, `CMAC_PREP_PLACES`; lane idle2-pacing 2026-12-23): the
/// frame's interval and preparing, its two heaviest preparing stages and the heaviest other place
/// (`prep_places`, 956); `aux` the frame's submissions.
pub(crate) fn note_prep_places(p: [u64; 4], submissions: u64) {
    bb::event_with(bb::EventKind::PrepPlaces, submissions.min(0x7fff) as u16, bb::StrId::NONE, p);
}

/// `crate::barriers::tally`'s window (about 5 s, every build; lane idle-barriers 2026-12-23):
/// the layer's copy waits (`copy_waits_ours`, 930), the title's read entries given COPY
/// (`read_widened_ours`, 931), the ray-tracing build calls' barriers (`rt_build_barriers`, 932).
pub(crate) fn note_our_barriers(p: [[u64; 4]; 3]) {
    bb::event_with(bb::EventKind::CopyWaitsOurs, 0, bb::StrId::NONE, p[0]);
    bb::event_with(bb::EventKind::ReadWidenedOurs, 0, bb::StrId::NONE, p[1]);
    bb::event_with(bb::EventKind::RtBuildBarriers, 0, bb::StrId::NONE, p[2]);
}

/// `crate::barriers::tally`'s window on an AMD card (lane idle2-rtbar 2026-12-23): the ray-tracing
/// build calls by what is behind them (`rt_join`, 950), why adjacent ones could not be joined
/// (`rt_join_why`, 951), the barrier calls back to back and the copies' runs (`barrier_runs`, 952).
pub(crate) fn note_rt_join(p: [[u64; 4]; 3]) {
    bb::event_with(bb::EventKind::RtJoin, 0, bb::StrId::NONE, p[0]);
    bb::event_with(bb::EventKind::RtJoinWhy, 0, bb::StrId::NONE, p[1]);
    bb::event_with(bb::EventKind::BarrierRuns, 0, bb::StrId::NONE, p[2]);
}

// ---- the cut plan's tooling (`CMAC_CUT_DIAG`, AMD cards; `crate::cutdiag`, 2026-12-25) ----

/// `crate::cutdiag::reuse`'s window (G-K4): title memory of the phase-78 builds met by the
/// watched phases' title work (`cut_reuse`, 960).
pub(crate) fn note_cut_reuse(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutReuse, 0, bb::StrId::NONE, p);
}

/// `crate::cutdiag`'s G-K8 window: decode-blocked build calls, adjacent, would fit, frames
/// (`cut_rt_decode`, 961).
pub(crate) fn note_cut_rt_decode(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutRtDecode, 0, bb::StrId::NONE, p);
}

/// `crate::cutdiag::indirect`'s window, one phase's indirect mesh executions (G-K6; `cut_indirect`,
/// 962; `aux` the phase).
pub(crate) fn note_cut_indirect(phase: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutIndirect, phase, bb::StrId::NONE, p);
}

/// `crate::queryreport`'s window, one phase's occlusion queries on the host, or the run's line
/// (`aux` 256) (cut plan X13, `CMAC_AMD_QUERY_REPORT`; `amd_query_report`, 1001).
pub(crate) fn note_amd_query_report(phase: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::AmdQueryReport, phase, bb::StrId::NONE, p);
}

/// `crate::cutdiag::twins`'s window, one depth texture with a twin (L-K6, PO-M1; `cut_twin`, 963;
/// `aux` its number).
pub(crate) fn note_cut_twin(number: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutTwin, number, bb::StrId::NONE, p);
}

/// `crate::cutdiag::twins`, once a run: `PSSpecifiedStencilRefSupported` (`cut_caps`, 964).
pub(crate) fn note_cut_caps(stencil_ref: u64) {
    bb::event_with(bb::EventKind::CutCaps, 0, bb::StrId::NONE, [stencil_ref, 0, 0, 0]);
}

/// `crate::twinfast`'s window (L-K6, `CMAC_AMD_TWIN_CLEAN` / `CMAC_AMD_TWIN_STENCILREF`; `twin_cut`, 975).
pub(crate) fn note_twin_cut(p: [u64; 4]) {
    bb::event_with(bb::EventKind::TwinCut, 0, bb::StrId::NONE, p);
}

/// `crate::twinreaders`'s window, one per depth texture and per reader listed (PO-M1,
/// `CMAC_TWIN_READERS`; `twin_readers`, 998).
pub(crate) fn note_twin_readers(aux: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::TwinReaders, aux, bb::StrId::NONE, p);
}

/// `crate::twinreaders`'s window, one per watched R32G32B32A32_UINT target (the waste hunt's item
/// 7, `CMAC_TWIN_READERS` with `CMAC_AMD_W0_COUNTERS`; `amd.w0.clear_reads`, 911).
pub(crate) fn note_clear_reads(aux: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::ClearReads, aux, bb::StrId::NONE, p);
}

/// With [`note_clear_reads`], one per possible reader of a clear (by program and way) and per writer
/// named (`aux` 0x100 or 0x200 | the texture's number; `amd.w0.clear_reader`, 912).
pub(crate) fn note_clear_reader(aux: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::ClearReader, aux, bb::StrId::NONE, p);
}

/// `crate::barriercut`'s window (cut plan X9: `CMAC_AMD_GLOBAL_UAV_AFTER`, `CMAC_AMD_WINDOW_MASK_ONCE`,
/// `CMAC_AMD_HEATHAZE_UNSPLIT`; `barrier_cut`, 983).
pub(crate) fn note_barrier_cut(p: [u64; 4]) {
    bb::event_with(bb::EventKind::BarrierCut, 0, bb::StrId::NONE, p);
}

/// `crate::cardzones::by_name_report`'s window (cut plan T2 for the sums:
/// `CMAC_CARD_TIMES_BY_NAME`; `card_times_by_name`, 996).
pub(crate) fn note_card_times_by_name(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CardTimesByName, 0, bb::StrId::NONE, p);
}

/// `crate::cutdiag::bake`'s window, one watched program (PO-K3; `cut_bake`, 965).
pub(crate) fn note_cut_bake(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutBake, 0, bb::StrId::NONE, p);
}

/// `crate::bakeprobe`'s window, one watched program (PO-K3, `CMAC_AMD_BAKE_PROBE`; `amd_bake_probe`, 994;
/// `aux` the reason bits).
pub(crate) fn note_amd_bake_probe(why: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::AmdBakeProbe, why, bb::StrId::NONE, p);
}

/// `crate::cutdiag::groups`'s window, one program read back (T8; `cut_groups`, 966; `aux` its phase).
pub(crate) fn note_cut_groups(phase: u16, p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutGroups, phase, bb::StrId::NONE, p);
}

/// `crate::cutdiag::groups`: a long card stretch with its program's groups (T8; `cut_stretch`, 967).
pub(crate) fn note_cut_stretch(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutStretch, 0, bb::StrId::NONE, p);
}

/// `crate::cutdiag::quads`'s window, one pixel program (G-P7-I2; `cut_quads`, 968).
pub(crate) fn note_cut_quads(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutQuads, 0, bb::StrId::NONE, p);
}

/// `crate::cutdiag::present`'s window (PO-M8; `cut_present`, 969).
pub(crate) fn note_cut_present(p: [u64; 4]) {
    bb::event_with(bb::EventKind::CutPresent, 0, bb::StrId::NONE, p);
}

/// A texture the post effects or water phases read or draw to, once (`rt_state_texture`,
/// 895): `text` its line, `aux` `crate::rtstate::AUX_*` bits, the host format, the host
/// resource flags, the title's read layout << 32 | the host's, the title's read access << 32
/// | the host's (`u64::MAX` for both with no read entry) (2026-12-23).
pub(crate) fn note_rt_state_texture(n: &crate::rtstate::Noted) {
    let text = bb::intern(&n.line());
    let (layouts, access) = n
        .read
        .map_or((u64::MAX, u64::MAX), |r| ((u64::from(r[0]) << 32) | u64::from(r[2]), (u64::from(r[1]) << 32) | u64::from(r[3])));
    bb::event_with(bb::EventKind::RtStateTexture, n.aux(), text, [u64::from(n.desc.format), u64::from(n.desc.flags), layouts, access]);
}

// ---- the translations' census (AMD, 2026-12-25: the cut plan's X12 T4 and T6) ----

/// How many of the f16 narrowing's per-program lines the log takes at info (the rest at debug).
const F16_LINES_SAID: usize = 40;

/// On an AMD card, at the fence before the world and at the run's end (`when`): the f16
/// narrowing's tally (`cmac_shader::emit::f16_native_summary` and its per-program lines, most
/// narrowings first, which nothing called before) and the mesh programs' output sites
/// (`crate::meshsites`), into the log and the metas `shader.f16_native` and `shader.mesh_sites`.
/// Both count the programs translated in this run (a translation the cache served is not
/// lowered, so not in the f16 tally: a run after a cache change, or `cmac translate --host`,
/// counts them all). Nothing on another card.
pub(crate) fn shader_census(when: &str) {
    if !crate::hwinfo::amd_card() {
        return;
    }
    if let Some(summary) = cmac_shader::emit::f16_native_summary() {
        tracing::info!("translations at {when}: {summary}");
        for (i, line) in cmac_shader::emit::f16_native_programs().iter().enumerate() {
            if i < F16_LINES_SAID {
                tracing::info!("{line}");
            } else {
                tracing::debug!("{line}");
            }
        }
        if bb::running() {
            bb::set_meta("shader.f16_native", &summary);
        }
    }
    if let Some(sites) = crate::meshsites::summary() {
        tracing::info!("translations at {when}: mesh output sites (the K3 guard): {sites}");
    }
    if cmac_shader::emit::mesh_one_site_armed() {
        let c = cmac_shader::emit::mesh_one_site_counts();
        tracing::info!("translations at {when}: one site per mesh output (CMAC_AMD_MESH_ONE_SITE): {}", mesh_one_site_counts_text(&c));
    }
}

// ---- the translator's second try with 32-lane forms (AMD) ----

/// The host is made (`host.rs`, the card's vendor known): on an AMD card of 64-lane waves the
/// translator's second try with 32-lane forms (`CMAC_WAVE32_RETRY`, `cmac_shader::emit`) is
/// armed; each one is logged and recorded ([`wave32_retry`]). The meta
/// `shader.wave32_retry` says whether it is armed (on an AMD card only; nothing on NVIDIA).
pub(crate) fn wave32_retry_start(is_amd: bool) {
    cmac_shader::emit::set_wave32_retry_note(wave32_retry);
    crate::amd_speed::translator_pipeline::start(is_amd); // sc-gpu-23: skips + timed second tries -> log + event 704
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::wave32_retry_armed();
    tracing::info!(
        armed,
        switch = cmac_shader::emit::WAVE32_RETRY_SWITCH,
        "translator: second try with 32-lane forms for programs the 64-lane forms do not translate: {}",
        if armed { "on" } else { "off" }
    );
    bb::set_meta("shader.wave32_retry", if armed { "on" } else { "off" });
}

/// One second try (`cmac_shader::emit::Wave32Retry`): a log line, a `log_event` (level 3,
/// target `cmac_shader::wave32_retry`, the program and the errors in the note) and the meta
/// `shader.wave32_retries` (`tries N, translated N, failed N`) updated.
fn wave32_retry(r: &cmac_shader::emit::Wave32Retry) {
    let c = r.counts;
    let program = format!("{:016x}", r.program);
    let message = match &r.second {
        None => format!("program {program}: translated with 32-lane forms (64-lane forms: {})", r.first),
        Some(second) => format!("program {program}: not translated with 32-lane forms either ({second}; 64-lane forms: {})", r.first),
    };
    // (info, not warn, for both: a warning would reach the black box a second time through the
    // log layer; the program's own failure is warned where its translation is asked for.)
    tracing::info!(program, tries = c.tries, translated = c.translated, failed = c.failed, "translator second try: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"wave32_retry", &[u8::from(r.translated)]]);
        bb::log_event(3, "cmac_shader::wave32_retry", shape, &message);
        bb::set_meta("shader.wave32_retries", &format!("tries {}, translated {}, failed {}", c.tries, c.translated, c.failed));
    }
}

// ---- the translator's wave-vote fold (AMD, 2026-12-23) ----

/// The host is made: on an AMD card the translator's wave-vote fold (`CMAC_VOTE_FOLD`,
/// `cmac_shader::emit`) may be armed; each program it looks at is logged and recorded
/// ([`vote_fold`]). The meta `shader.vote_fold` says whether it is armed and for which programs
/// (on an AMD card only; nothing on NVIDIA, where it never folds).
pub(crate) fn vote_fold_start(is_amd: bool) {
    cmac_shader::emit::set_vote_fold_note(vote_fold);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::vote_fold_armed();
    let what = vote_fold_switch_text(&cmac_shader::emit::vote_fold_switch());
    tracing::info!(armed, switch = cmac_shader::emit::VOTE_FOLD_SWITCH, "translator: wave votes on conditions alike in every lane folded: {what}");
    bb::set_meta("shader.vote_fold", &what);
}

/// The meta's words for the switch: `off`, `on (every program)` or `on (N programs: ...)`.
fn vote_fold_switch_text(s: &cmac_shader::emit::VoteFoldSwitch) -> String {
    use cmac_shader::emit::VoteFoldSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => "on (every program)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the fold looked at (`cmac_shader::emit::VoteFoldNote`): a log line, a
/// `log_event` (level 3, target `cmac_shader::vote_fold`; its shape says whether any vote folded,
/// so a report groups the programs that folded apart from those that kept every vote) and the
/// meta `shader.vote_fold.counts` (`programs N, votes N, folded N`) updated.
fn vote_fold(n: &cmac_shader::emit::VoteFoldNote) {
    let c = n.counts;
    let program = format!("{:016x}", n.program);
    let message = format!("program {program}: {} of {} wave votes folded (condition alike in every lane)", n.folded, n.votes);
    tracing::info!(program, votes = n.votes, folded = n.folded, "translator vote fold: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"vote_fold", &[u8::from(n.folded > 0)]]);
        bb::log_event(3, "cmac_shader::vote_fold", shape, &message);
        bb::set_meta("shader.vote_fold.counts", &format!("programs {}, votes {}, folded {}", c.programs, c.votes, c.folded));
    }
}

/// 2026-12-23. The fold's meta names the switch's programs the way the logs name them.
#[cfg(test)]
#[test]
fn the_vote_fold_meta_names_its_programs() {
    use cmac_shader::emit::VoteFoldSwitch as S;
    assert_eq!(vote_fold_switch_text(&S::Off), "off");
    assert_eq!(vote_fold_switch_text(&S::All), "on (every program)");
    assert_eq!(
        vote_fold_switch_text(&cmac_shader::emit::parse_vote_fold(Some("39f0e9aeb156a61c"))),
        "on (1 programs: 39f0e9aeb156a61c)"
    );
}

// ---- one site per mesh output (AMD, 2026-12-25: the cut plan's G-K3) ----

/// The host is made: on an AMD card the translator's one-site rewrite of mesh outputs
/// (`CMAC_AMD_MESH_ONE_SITE`, `cmac_shader::emit`) may be armed; each mesh program it looks at
/// is logged and recorded ([`mesh_one_site`]). The meta `shader.mesh_one_site` says whether it is
/// armed and for which programs (on an AMD card only; nothing on NVIDIA, where it never runs).
pub(crate) fn mesh_one_site_start(is_amd: bool) {
    cmac_shader::emit::set_mesh_one_site_note(mesh_one_site);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::mesh_one_site_armed();
    let what = mesh_one_site_switch_text(&cmac_shader::emit::mesh_one_site_switch());
    tracing::info!(armed, switch = cmac_shader::emit::MESH_ONE_SITE_SWITCH, "translator: one site per mesh output: {what}");
    bb::set_meta("shader.mesh_one_site", &what);
}

/// The meta's words for the switch and its VGPR ceiling.
fn mesh_one_site_switch_text((s, vgprs): &(cmac_shader::emit::MeshOneSiteSwitch, u16)) -> String {
    use cmac_shader::emit::MeshOneSiteSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => format!("on (every mesh program of at most {vgprs} console VGPRs)"),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// What one mesh program came to, in words.
fn mesh_one_site_text(n: &cmac_shader::emit::MeshOneSiteNote) -> String {
    use cmac_shader::emit::MeshOneSiteOutcome as O;
    let program = format!("{:016x}", n.program);
    match n.outcome {
        O::Merged(m) => format!(
            "program {program}: rewritten, {} sites merged ({} emitIndices sites made one, {} outputs of {} store sites made one each)",
            m.sites_merged(),
            m.emit_sites,
            m.outputs,
            m.output_sites
        ),
        O::Refused(why) => format!("program {program}: left as it was ({why})"),
    }
}

/// One mesh program the rewrite looked at (`cmac_shader::emit::MeshOneSiteNote`): a log line, a
/// `log_event` (level 3, target `cmac_shader::mesh_one_site`; its shape says whether it was
/// rewritten) and the meta `shader.mesh_one_site.counts` (`programs N, rewritten N, sites merged N`).
fn mesh_one_site(n: &cmac_shader::emit::MeshOneSiteNote) {
    let c = n.counts;
    let message = mesh_one_site_text(n);
    let rewritten = matches!(n.outcome, cmac_shader::emit::MeshOneSiteOutcome::Merged(_));
    tracing::info!(program = format!("{:016x}", n.program), rewritten, "translator mesh one site: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"mesh_one_site", &[u8::from(rewritten)]]);
        bb::log_event(3, "cmac_shader::mesh_one_site", shape, &message);
        bb::set_meta("shader.mesh_one_site.counts", &mesh_one_site_counts_text(&c));
    }
}

fn mesh_one_site_counts_text(c: &cmac_shader::emit::MeshOneSiteCounts) -> String {
    format!("programs {}, rewritten {}, sites merged {}", c.programs, c.rewritten, c.sites_merged)
}

/// 2026-12-25. The rewrite's metas and lines name the programs the way the logs name them.
#[cfg(test)]
#[test]
fn the_mesh_one_site_words_name_programs_and_sites() {
    use cmac_shader::emit::{MeshOneSiteCounts, MeshOneSiteMerged, MeshOneSiteNote, MeshOneSiteOutcome as O, MeshOneSiteSwitch as S};
    assert_eq!(mesh_one_site_switch_text(&(S::Off, 104)), "off");
    assert_eq!(mesh_one_site_switch_text(&(S::All, 104)), "on (every mesh program of at most 104 console VGPRs)");
    assert_eq!(
        mesh_one_site_switch_text(&(cmac_shader::emit::parse_mesh_one_site(Some("c89489afd89ee7f0")), 104)),
        "on (1 programs: c89489afd89ee7f0)"
    );
    let counts = MeshOneSiteCounts { programs: 2, rewritten: 1, sites_merged: 3 };
    let m = MeshOneSiteMerged { emit_sites: 3, outputs: 1, output_sites: 2 };
    let n = MeshOneSiteNote { program: 0xc894_89af_d89e_e7f0, outcome: O::Merged(m), counts };
    assert_eq!(
        mesh_one_site_text(&n),
        "program c89489afd89ee7f0: rewritten, 3 sites merged (3 emitIndices sites made one, 1 outputs of 2 store sites made one each)"
    );
    let r = MeshOneSiteNote { outcome: O::Refused("no return"), ..n };
    assert_eq!(mesh_one_site_text(&r), "program c89489afd89ee7f0: left as it was (no return)");
    assert_eq!(mesh_one_site_counts_text(&counts), "programs 2, rewritten 1, sites merged 3");
}

// ---- the translator's signed-zero fix-ups (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's signed-zero pass (`CMAC_AMD_ZERO_SIGN`,
/// `cmac_shader::emit`, the cut plan's X3) may be armed; each program it looks at is logged and
/// recorded ([`zero_sign`]). The meta `shader.zero_sign` says whether it is armed and for which
/// programs (on an AMD card only; nothing on NVIDIA, where the fix-ups are never made).
pub(crate) fn zero_sign_start(is_amd: bool) {
    cmac_shader::emit::set_zero_sign_note(zero_sign);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::zero_sign_armed();
    let what = by_default(zero_sign_switch_text(&cmac_shader::emit::zero_sign_switch()), cmac_shader::emit::zero_sign_from_default());
    tracing::info!(armed, switch = cmac_shader::emit::ZERO_SIGN_SWITCH, "translator: signed-zero fix-ups whose sign reaches no output dropped: {what}");
    bb::set_meta("shader.zero_sign", &what);
    // 2026-12-28 (translator plan round 1, lane szero P1): the list widened by
    // `CMAC_AMD_XR1_ZERO_SIGN` (while `CMAC_AMD_ZERO_SIGN` is unset) is said once, as such.
    let widened = cmac_shader::emit::zero_sign_widened();
    let list = if widened {
        let v = std::env::var(cmac_shader::emit::ZERO_SIGN_XR1_SWITCH).unwrap_or_default();
        widen_words(&v, &cmac_shader::emit::zero_sign_widen_switch())
    } else {
        list_text(cmac_shader::emit::ZERO_SIGN_SWITCH, cmac_shader::emit::zero_sign_from_default())
    };
    if widened {
        tracing::info!(switch = cmac_shader::emit::ZERO_SIGN_XR1_SWITCH, "translator: signed-zero drop list {list}");
        bb::set_meta("shader.amd_xr1_zero_sign", &list);
    }
    bb::set_meta("shader.zero_sign.list", &list);
    // 2026-12-29 (translator plan round 2 item 4): the list widened past the top 40 by
    // `CMAC_AMD_XR2_ZERO_SIGN`, said once when set: a line, the meta `shader.amd_xr2_zero_sign` and
    // `speed.CMAC_AMD_XR2_ZERO_SIGN`.
    if let Ok(v) = std::env::var(cmac_shader::emit::ZERO_SIGN_XR2_SWITCH) {
        let words = xr2_words(&v, &cmac_shader::emit::zero_sign_xr2_switch(), std::env::var_os(cmac_shader::emit::ZERO_SIGN_SWITCH).is_some());
        tracing::info!(switch = cmac_shader::emit::ZERO_SIGN_XR2_SWITCH, "translator: signed-zero drop list past the top 40: {words}");
        bb::set_meta("shader.amd_xr2_zero_sign", &words);
        note_speed_switch(cmac_shader::emit::ZERO_SIGN_XR2_SWITCH, armed && cmac_shader::emit::zero_sign_xr2_switch() != cmac_shader::emit::ZeroSignSwitch::Off);
    }
    // (lane szero P2: the tight fix-up form, said once when armed)
    if cmac_shader::emit::zero_form_armed() {
        let form = zero_sign_switch_text(&cmac_shader::emit::zero_form_switch());
        tracing::info!(
            switch = cmac_shader::emit::ZERO_FORM_SWITCH,
            "translator: signed-zero fix-ups kept get the tight test ((a|b) == 0x80000000, one op fewer, exact): {form}"
        );
        bb::set_meta("shader.amd_xr1_zero_form", &form);
    }
}

/// 2026-12-29 (round 2 item 4). `CMAC_AMD_XR2_ZERO_SIGN`'s words: what it adds, and that a
/// `CMAC_AMD_ZERO_SIGN` value set (`base_set`) wins over it.
fn xr2_words(value: &str, xr2: &cmac_shader::emit::ZeroSignSwitch, base_set: bool) -> String {
    let added = match xr2 {
        cmac_shader::emit::ZeroSignSwitch::Programs(l) => format!("{} programs added", l.len()),
        other => zero_sign_switch_text(other),
    };
    let wins = if base_set { "; not taken: CMAC_AMD_ZERO_SIGN is set and wins" } else { "" };
    format!("widened: CMAC_AMD_XR2_ZERO_SIGN={} ({added} past the top 40){wins}", value.trim())
}

/// 2026-12-28 (lane szero P1). The list meta's words where `CMAC_AMD_XR1_ZERO_SIGN` made it.
fn widen_words(value: &str, widen: &cmac_shader::emit::ZeroSignSwitch) -> String {
    let added = match widen {
        cmac_shader::emit::ZeroSignSwitch::Programs(l) => format!("{} programs added", l.len()),
        other => zero_sign_switch_text(other),
    };
    format!("widened: CMAC_AMD_XR1_ZERO_SIGN={} ({added} to the AMD default)", value.trim())
}

/// 2026-12-25. What the "translator: ..." lines and the metas add where a switch is unset and
/// its AMD default list is what runs (`half_alu`, `zero_sign`, `amd_promote_cbvs`, `guard_selects`).
const AMD_DEFAULT_WORDS: &str = "on by default on an AMD card since 2026-12-25 (the cut plan)";

/// 2026-12-25. Which list a run used, for the metas `shader.half_alu.list` and
/// `shader.zero_sign.list`: `the AMD default` (the switch unset), or `explicit: NAME=value`.
fn list_text(name: &str, default: bool) -> String {
    list_words(name, default, std::env::var(name).ok().as_deref())
}

fn list_words(name: &str, default: bool, value: Option<&str>) -> String {
    match (default, value) {
        (true, _) | (false, None) => "the AMD default".to_owned(),
        (false, Some(v)) => format!("explicit: {name}={v}"),
    }
}

/// `what`, and where the switch is unset (`default`) that its list is the AMD default.
/// (Also `crate::queryreport`'s `CMAC_AMD_QUERY_IDLE_KEEP`, 2026-12-26.)
pub(crate) fn by_default(what: String, default: bool) -> String {
    if default { format!("{what}, the AMD default: {AMD_DEFAULT_WORDS}") } else { what }
}

/// The meta's words for the switch: `off`, `on (every program)` or `on (N programs: ...)`.
fn zero_sign_switch_text(s: &cmac_shader::emit::ZeroSignSwitch) -> String {
    use cmac_shader::emit::ZeroSignSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => "on (every program)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the pass looked at (`cmac_shader::emit::ZeroSignNote`): a log line, a `log_event`
/// (level 3, target `cmac_shader::zero_sign`; its shape says whether any fix-up was kept) and the
/// meta `shader.zero_sign.counts` updated.
fn zero_sign(n: &cmac_shader::emit::ZeroSignNote) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let message = format!(
        "program {program}: {} signed-zero fix-ups, {} dropped (sign reaches no output), {} dropped (no -0 operand), {} kept",
        c.sites, c.dead, c.signs, c.kept
    );
    // (2026-12-28, lane szero P2: the kept ones made tight, said only while the tight form is armed)
    let form = cmac_shader::emit::zero_form_armed();
    let message = if form { format!("{message}, {} made tight", c.tight) } else { message };
    tracing::info!(program, sites = c.sites, dead = c.dead, signs = c.signs, kept = c.kept, tight = c.tight, "translator zero sign: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"zero_sign", &[u8::from(c.kept > 0)]]);
        bb::log_event(3, "cmac_shader::zero_sign", shape, &message);
        if form && c.tight > 0 {
            let shape = bb::payload::fnv64(&[b"zero_form", &[1]]);
            bb::log_event(3, "cmac_shader::zero_form", shape, &message);
        }
        let mut counts = format!("programs {}, fix-ups {}, dropped dead {}, dropped no -0 {}, kept {}", t.programs, t.sites, t.dead, t.signs, t.kept);
        if form {
            counts.push_str(&format!(", made tight {}", t.tight));
        }
        bb::set_meta("shader.zero_sign.counts", &counts);
    }
}

/// 2026-12-25. The pass's meta names the switch's programs the way the logs name them.
#[cfg(test)]
#[test]
fn the_zero_sign_meta_names_its_programs() {
    use cmac_shader::emit::ZeroSignSwitch as S;
    assert_eq!(zero_sign_switch_text(&S::Off), "off");
    assert_eq!(zero_sign_switch_text(&S::All), "on (every program)");
    assert_eq!(
        zero_sign_switch_text(&cmac_shader::emit::parse_zero_sign(Some("fd46520032208bed"))),
        "on (1 programs: fd46520032208bed)"
    );
    let default = cmac_shader::emit::parse_zero_sign_with_default(None);
    assert_eq!(
        by_default(zero_sign_switch_text(&default), true),
        "on (1 programs: fd46520032208bed), the AMD default: on by default on an AMD card since 2026-12-25 (the cut plan)"
    );
    assert_eq!(by_default("off".to_owned(), false), "off", "a value set is said as it is");
    assert_eq!(list_words("CMAC_AMD_ZERO_SIGN", true, None), "the AMD default");
    assert_eq!(list_words("CMAC_AMD_ZERO_SIGN", false, Some("off")), "explicit: CMAC_AMD_ZERO_SIGN=off");
    // (2026-12-28, lane szero P1)
    assert_eq!(
        widen_words(" 1 ", &cmac_shader::emit::parse_zero_sign_widen(Some("1"))),
        format!("widened: CMAC_AMD_XR1_ZERO_SIGN=1 ({} programs added to the AMD default)", cmac_shader::emit::ZERO_SIGN_XR1_TOP.len())
    );
    assert_eq!(
        widen_words("all", &cmac_shader::emit::parse_zero_sign_widen(Some("all"))),
        "widened: CMAC_AMD_XR1_ZERO_SIGN=all (on (every program) to the AMD default)"
    );
    // (2026-12-29, round 2 item 4)
    assert_eq!(
        xr2_words(" 1", &cmac_shader::emit::parse_zero_sign_xr2(Some("1")), false),
        format!("widened: CMAC_AMD_XR2_ZERO_SIGN=1 ({} programs added past the top 40)", cmac_shader::emit::ZERO_SIGN_XR2_MORE.len())
    );
    assert_eq!(
        xr2_words("0", &cmac_shader::emit::parse_zero_sign_xr2(Some("0")), true),
        "widened: CMAC_AMD_XR2_ZERO_SIGN=0 (off past the top 40); not taken: CMAC_AMD_ZERO_SIGN is set and wins"
    );
    assert_eq!(
        list_words("CMAC_AMD_HALF_ALU", false, Some("59b1ba494f18c894,71883e40620a567a")),
        "explicit: CMAC_AMD_HALF_ALU=59b1ba494f18c894,71883e40620a567a"
    );
}

// ---- the translator's promoted constant views by program (AMD, 2026-12-25, cut plan X6) ----

/// The host is made: on an AMD card the translator's promoted constant views by program
/// (`CMAC_AMD_PROMOTE_CBVS`, `cmac_shader::emit`, the cut plan's X6) may be armed; each program
/// it takes is logged and recorded ([`amd_promote`]). The meta `shader.amd_promote_cbvs` says
/// whether it is armed and for which programs (an AMD card only; nothing on NVIDIA).
pub(crate) fn amd_promote_start(is_amd: bool) {
    cmac_shader::emit::set_amd_promote_note(amd_promote);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::amd_promote_armed();
    let what = by_default(amd_promote_text(cmac_shader::emit::amd_promote_switch(), armed), cmac_shader::emit::amd_promote_from_default());
    tracing::info!(
        armed,
        switch = cmac_shader::emit::AMD_PROMOTE_SWITCH,
        cap = cmac_shader::emit::AMD_ROOT_CAP,
        "translator: table constant views read only at fixed offsets promoted to root views under the root cap: {what}"
    );
    bb::set_meta("shader.amd_promote_cbvs", &what);
}

/// The meta's words: `off`, `on (N programs: ...)`, or `off (CMAC_PROMOTE_BINDINGS is on) ...`.
fn amd_promote_text(list: &[u64], armed: bool) -> String {
    if list.is_empty() {
        return "off".to_owned();
    }
    let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
    let names = format!("{} programs: {}", list.len(), names.join(", "));
    if armed { format!("on ({names})") } else { format!("off: CMAC_PROMOTE_BINDINGS is on ({names})") }
}

/// What the compiler guard says of a pipeline ([`pipeline_guard`]; the next plan's c11, 2026-12-27).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GuardWhat {
    /// The driver's compiler taken as hung on it this run (`n` the seconds).
    Hung,
    /// The driver's compiler crashed on it this run.
    Crashed,
    /// Left out by a `warm-bad.txt` line naming its very form.
    Skipped,
    /// Left out by a line naming no form: every form of it.
    SkippedAnyForm,
    /// Its draws and dispatches dropped so far (`n`).
    Dropped,
}

/// The `pipeline_guard` event's words: the key's first 8 bytes, the first two 16-digit hex
/// program hashes `programs` names (`[compute 5a51983c7d66607b]`), and `n`.
fn pipeline_guard_words(key: &[u8; 16], programs: &str, n: u64) -> [u64; 4] {
    let mut hashes = programs
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|t| t.len() == 16)
        .filter_map(|t| u64::from_str_radix(t, 16).ok());
    let head = u64::from_be_bytes(key[..8].try_into().expect("8 bytes"));
    [head, hashes.next().unwrap_or(0), hashes.next().unwrap_or(0), n]
}

/// A pipeline the driver's compiler hung or crashed on, one left out for it (`warm-bad.txt`), or
/// its draws and dispatches dropped so far: a `pipeline_guard` event (991) and the meta's line.
pub(crate) fn pipeline_guard(what: GuardWhat, key: &[u8; 16], programs: &str, n: u64) {
    if !bb::running() {
        return;
    }
    let aux = match what {
        GuardWhat::Hung => bb::PIPELINE_GUARD_HUNG,
        GuardWhat::Crashed => bb::PIPELINE_GUARD_CRASHED,
        GuardWhat::Skipped => bb::PIPELINE_GUARD_SKIPPED,
        GuardWhat::SkippedAnyForm => bb::PIPELINE_GUARD_SKIPPED_ANY,
        GuardWhat::Dropped => bb::PIPELINE_GUARD_DROPPED,
    };
    bb::event_with(bb::EventKind::PipelineGuard, aux, bb::intern(programs), pipeline_guard_words(key, programs, n));
    if what != GuardWhat::Dropped {
        bb::set_meta("pipeline.guard", &format!("{what:?} {programs}"));
    }
}

#[cfg(test)]
#[test]
fn the_pipeline_guard_words_name_the_key_and_programs() {
    let key = [0x45, 0x39, 0xab, 0x0e, 0xdf, 0x09, 0x3f, 0xa2, 0x5d, 0x31, 0xd5, 0xd1, 0x96, 0xfd, 0xd0, 0x65];
    assert_eq!(pipeline_guard_words(&key, "[compute 5a51983c7d66607b]", 124), [0x4539_ab0e_df09_3fa2, 0x5a51_983c_7d66_607b, 0, 124]);
    let two = pipeline_guard_words(&key, "[vertex 0123456789abcdef, pixel fedcba9876543210]", 7);
    assert_eq!((two[1], two[2], two[3]), (0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210, 7));
}

/// The meta's count of binds past a view, and the first such bind told.
static AMD_PROMOTE_PAST: AtomicU64 = AtomicU64::new(0);

/// One program the promotion took (`cmac_shader::emit::AmdPromoteNote`): a log line and an
/// `amd_promote_cbvs` event (981, `AMD_PROMOTE_TOLD`).
fn amd_promote(n: &cmac_shader::emit::AmdPromoteNote) {
    let program = format!("{:016x}", n.program);
    let message = if n.views.is_empty() {
        format!("program {program}: left as it was ({}), {} root DWORDs, {} views read at computed offsets", n.left, n.fixed, n.computed)
    } else {
        let views: Vec<String> = n.views.iter().map(|v| format!("b{} = s{}+{} (fixed reads to byte {})", v.0, v.1, v.2, v.3)).collect();
        format!(
            "program {program}: {} views promoted ({}), root DWORDs {} -> {}, {} views read at computed offsets left out",
            n.views.len(),
            views.join(", "),
            n.fixed,
            n.dwords,
            n.computed
        )
    };
    tracing::info!(program, views = n.views.len(), dwords = n.dwords, "translator amd promote cbvs: {message}");
    if bb::running() {
        let text = if n.left.is_empty() { bb::StrId::NONE } else { bb::intern(n.left) };
        let first = n.views.first().copied().unwrap_or_default();
        let p = [
            n.program,
            ((n.views.len() as u64) << 32) | u64::from(n.dwords),
            (u64::from(first.1) << 32) | u64::from(first.2),
            (u64::from(first.3) << 32) | u64::from(n.computed),
        ];
        bb::event_with(bb::EventKind::AmdPromoteCbvs, bb::AMD_PROMOTE_TOLD, text, p);
    }
}

/// A bind of a view promoted by program (`CMAC_AMD_PROMOTE_CBVS`) shorter than the stage's reads
/// at fixed offsets (`draw::promoted`, bound with zeros after its bytes): counted, warned once,
/// and an `amd_promote_cbvs` event (981, `AMD_PROMOTE_PAST`) for the first and each 1,024th.
/// Nothing unless armed: with `CMAC_PROMOTE_BINDINGS` such binds are that switch's own.
pub(crate) fn amd_promote_past(slot: u8, entry: u32, end: u32, size: u32) {
    if !cmac_shader::emit::amd_promote_armed() {
        return;
    }
    let n = AMD_PROMOTE_PAST.fetch_add(1, Relaxed) + 1;
    if n == 1 {
        tracing::warn!(
            slot,
            entry,
            end,
            size,
            "promoted constant views (CMAC_AMD_PROMOTE_CBVS): a view is shorter than its program's fixed reads;              they read zeros past it where the switch off reads the bytes behind it: pictures may differ"
        );
    }
    if (n == 1 || n.is_multiple_of(1024)) && bb::running() {
        let p = [0, n, (u64::from(slot) << 32) | u64::from(entry), (u64::from(end) << 32) | u64::from(size)];
        bb::event_with(bb::EventKind::AmdPromoteCbvs, bb::AMD_PROMOTE_PAST, bb::StrId::NONE, p);
        bb::set_meta("shader.amd_promote_cbvs.past_view", &n.to_string());
    }
}

#[cfg(test)]
#[test]
fn the_amd_promote_meta_names_its_programs() {
    assert_eq!(amd_promote_text(&[], false), "off");
    assert_eq!(amd_promote_text(&[0x8bbc_bda6_008e_aa37], true), "on (1 programs: 8bbcbda6008eaa37)");
    assert!(amd_promote_text(&[7], false).starts_with("off: CMAC_PROMOTE_BINDINGS is on"));
}

// ---- the translator's views in the root signature by program (AMD, 2026-12-27, the next plan's dk-2) ----

/// The host is made: on an AMD card the translator's views in the root signature
/// (`CMAC_AMD_ROOT_VIEWS`, `cmac_shader::emit::amd_speed::root_views`) may be armed; each program it
/// takes is logged with its root views planned and spilled ([`root_views`]). The meta
/// `shader.amd_root_views` says whether it is armed and for which programs (an AMD card only).
pub(crate) fn root_views_start(is_amd: bool) {
    use cmac_shader::emit::amd_speed::root_views as rv;
    rv::set_note(root_views);
    if !is_amd {
        return;
    }
    let what = rv::text(&rv::setting(), true, cmac_shader::emit::promote_bindings_switch());
    tracing::info!(armed = rv::armed(), switch = rv::SWITCH, cap = cmac_shader::emit::AMD_ROOT_CAP, "translator: views in the root signature by program: {what}");
    bb::set_meta("shader.amd_root_views", &what);
}

/// One program the planner took (`root_views::Note`): a log line, and the meta
/// `shader.amd_root_views.planned` with the totals so far (programs planned, views planned, places
/// spilled). No event of its own (the spare codes are used up).
fn root_views(n: &cmac_shader::emit::amd_speed::root_views::Note) {
    use cmac_shader::emit::amd_speed::root_views as rv;
    let program = format!("{:016x}", n.program);
    tracing::info!(program, planned = n.planned.len(), spilled = n.spilled, dwords = n.dwords, "translator amd root views: {}", n.line());
    if bb::running() {
        let (programs, views, spilled) = rv::totals(&rv::notes());
        bb::set_meta("shader.amd_root_views.planned", &root_views_totals_text(programs, views, spilled));
    }
}

/// The totals meta's words (pure).
fn root_views_totals_text(programs: u32, views: u32, spilled: u32) -> String {
    format!("programs {programs}, root views planned {views}, spilled {spilled}")
}

/// The meta's count of binds past a view of the root views by program.
static ROOT_VIEWS_PAST: AtomicU64 = AtomicU64::new(0);

/// A bind of a raw root view shorter than the stage's fixed reads (bound with zeros after its
/// bytes), or of a table view whose entry names bytes by their place in the heap (bound to the
/// null view), while `CMAC_AMD_ROOT_VIEWS` is armed; and (2026-12-27, the review of dk-2) a raw
/// root view whose bytes could not be had or whose record has no view where the list names bytes
/// by their place (zeros), a table view whose table has no list at the bind (the null view;
/// `size` [`TABLE_NO_LIST`]), and a dk-2 program's constant view past its bytes: counted, warned
/// once, and an
/// `amd_promote_cbvs` event (981, `AMD_PROMOTE_PAST`, its past-view form: first word 1) for the
/// first and each 1,024th, and the meta `shader.amd_root_views.past_view`. Nothing unless armed.
pub(crate) fn root_views_past(slot: u8, entry: u32, end: u32, size: u32) {
    if !cmac_shader::emit::amd_speed::root_views::armed() {
        return;
    }
    let n = ROOT_VIEWS_PAST.fetch_add(1, Relaxed) + 1;
    if n == 1 {
        tracing::warn!(
            slot,
            entry,
            end,
            size,
            "views in the root signature (CMAC_AMD_ROOT_VIEWS): a view bound past its bytes or a table entry with no slot; they read zeros where the switch off reads other bytes: pictures may differ"
        );
    }
    if n == 1 || n.is_multiple_of(1024) {
        if bb::running() {
            let p = [1, n, (u64::from(slot) << 32) | u64::from(entry), (u64::from(end) << 32) | u64::from(size)];
            bb::event_with(bb::EventKind::AmdPromoteCbvs, bb::AMD_PROMOTE_PAST, bb::StrId::NONE, p);
        }
        bb::set_meta("shader.amd_root_views.past_view", &n.to_string());
    }
}

/// 2026-12-27 (the review of dk-2). Whether binds past a view are counted for `CMAC_AMD_ROOT_VIEWS`
/// (armed): the bind paths ask before a look of their own.
pub(crate) fn root_views_counting() -> bool {
    cmac_shader::emit::amd_speed::root_views::armed()
}

/// [`root_views_past`]'s `size` for a table view bound to the null view whose entry the list names
/// by its place in the heap.
pub(crate) const TABLE_BY_PLACE: u32 = 0;
/// [`root_views_past`]'s `size` for a table view bound to the null view whose table has no list at
/// the bind.
pub(crate) const TABLE_NO_LIST: u32 = 1;

/// Whether a table view bound to the null view (`draw::promoted`: `word`, the list's word for its
/// entry; `placed`, whether its table has a list at the bind) may read other than the unpromoted
/// read: bytes named by their place ([`TABLE_BY_PLACE`]) or no list ([`TABLE_NO_LIST`]); `None` for
/// an entry past its placed table, which reads the null view both ways. Pure.
pub(crate) fn table_view_inexact(word: Option<u32>, placed: bool) -> Option<u32> {
    match (word, placed) {
        (Some(_), _) => Some(TABLE_BY_PLACE),
        (None, false) => Some(TABLE_NO_LIST),
        (None, true) => None,
    }
}

/// 2026-12-27 (the review of dk-2). Whether a promoted constant view's bind past its bytes is
/// dk-2's (`CMAC_AMD_ROOT_VIEWS`) rather than X6's: dk-2 armed and naming the stage's program
/// (`program`, its hash in hex), a compute stage, as `cmac_shader`'s `dk2_takes` asks. Asked only
/// on a bind past a view.
pub(crate) fn root_views_owns(compute: bool, program: &str) -> bool {
    root_views_owns_with(&cmac_shader::emit::amd_speed::root_views::setting(), root_views_counting(), compute, program)
}

/// [`root_views_owns`] with the setting and whether it is armed given. Pure.
fn root_views_owns_with(setting: &cmac_shader::emit::amd_speed::root_views::Setting, armed: bool, compute: bool, program: &str) -> bool {
    armed && compute && u64::from_str_radix(program, 16).is_ok_and(|hash| setting.names(hash))
}

#[cfg(test)]
#[test]
fn a_past_bind_is_dk2s_only_for_a_compute_program_it_names_armed() {
    use cmac_shader::emit::amd_speed::root_views::Setting;
    let named = Setting::Programs(vec![0x5a51]);
    assert!(root_views_owns_with(&named, true, true, "0000000000005a51"));
    assert!(!root_views_owns_with(&named, false, true, "0000000000005a51"), "not armed");
    assert!(!root_views_owns_with(&named, true, false, "0000000000005a51"), "not a compute stage");
    assert!(!root_views_owns_with(&named, true, true, "0000000000005a52"), "another program");
    assert!(!root_views_owns_with(&named, true, true, "not hex"));
    assert!(root_views_owns_with(&Setting::Auto, true, true, "0000000000000001"));
    assert!(!root_views_owns_with(&Setting::Off, true, true, "0000000000005a51"));
}

#[cfg(test)]
#[test]
fn a_null_table_view_is_inexact_by_place_or_with_no_list() {
    assert_eq!(table_view_inexact(Some(cmac_shader::emit::BYTES_IN_HEAP | 3), true), Some(TABLE_BY_PLACE));
    assert_eq!(table_view_inexact(None, false), Some(TABLE_NO_LIST));
    assert_eq!(table_view_inexact(None, true), None, "an entry past its placed table reads the null view both ways");
}

#[cfg(test)]
#[test]
fn the_root_views_totals_meta_says_planned_and_spilled() {
    assert_eq!(root_views_totals_text(2, 3, 5), "programs 2, root views planned 3, spilled 5");
    // Off unless armed: a past bind counts nothing on a process without the switch.
    if std::env::var_os(cmac_shader::emit::amd_speed::root_views::SWITCH).is_none() {
        let before = ROOT_VIEWS_PAST.load(Relaxed);
        root_views_past(1, 2, 64, 16);
        assert_eq!(ROOT_VIEWS_PAST.load(Relaxed), before);
    }
}

// ---- the translator's value form of an f16 narrowing (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's value form (`CMAC_AMD_HALF_VALUE`,
/// `cmac_shader::emit`, the cut plan's X2) may be armed; each program it takes is logged and
/// recorded ([`half_value`]). The meta `shader.half_value` says whether it is armed and for
/// which programs (on an AMD card only; never armed on another).
pub(crate) fn half_value_start(is_amd: bool) {
    cmac_shader::emit::set_half_value_note(half_value);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::half_value_armed();
    let what = half_alu_text(&cmac_shader::emit::half_value_switch(), Ok(armed));
    tracing::info!(armed, switch = cmac_shader::emit::HALF_VALUE_SWITCH, "translator: f16 widens of a narrowing read its f32 value form: {what}");
    bb::set_meta("shader.half_value", &what);
}

/// One program the value form took (`cmac_shader::emit::HalfValueNote`): a log line, a
/// `log_event` (level 3, target `cmac_shader::half_value`; its shape says whether any widen
/// read one) and the meta `shader.half_value.counts` updated.
fn half_value(n: &cmac_shader::emit::HalfValueNote) {
    let (c, t) = (n.counts, n.totals);
    let message = half_value_text(n);
    tracing::info!(program = format!("{:016x}", n.program), made = c.made, widens = c.widens, "translator half value: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"half_value", &[u8::from(c.widens > 0)]]);
        bb::log_event(3, "cmac_shader::half_value", shape, &message);
        bb::set_meta("shader.half_value.counts", &format!("programs {}, value forms {}, widens {}", t.programs, t.made, t.widens));
    }
}

fn half_value_text(n: &cmac_shader::emit::HalfValueNote) -> String {
    format!("program {:016x}: {} value forms made, {} widens read one", n.program, n.counts.made, n.counts.widens)
}

/// 2026-12-25. The value form's words name programs the way the logs name them.
#[cfg(test)]
#[test]
fn the_half_value_words_name_programs() {
    use cmac_shader::emit::{HalfValueCounts, HalfValueNote, HalfValueTotals};
    let n = HalfValueNote {
        program: 0x17e7_3620_4a05_a105,
        counts: HalfValueCounts { made: 140, widens: 120 },
        totals: HalfValueTotals { programs: 1, made: 140, widens: 120 },
    };
    assert_eq!(half_value_text(&n), "program 17e736204a05a105: 140 value forms made, 120 widens read one");
}

// ---- the translator's shorter f16 narrowings (AMD, 2026-12-28, round 1 lane f16) ----

/// The host is made: on an AMD card the translator's shorter f16 narrowings (P2
/// `CMAC_AMD_XR1_F16_VALUE`, P3 `CMAC_AMD_XR1_F16_RTZ`, `cmac_shader::emit`) may be armed; said
/// once in the log when either is, and each program they take is logged and recorded
/// ([`f16_xr1`]). The meta `shader.amd_xr1_f16` says each switch's state (on an AMD card only;
/// never armed on another).
pub(crate) fn f16_xr1_start(is_amd: bool) {
    cmac_shader::emit::set_f16_xr1_note(f16_xr1);
    if !is_amd {
        return;
    }
    use cmac_shader::emit::F16Xr1Form as F;
    let (value, rtz) = (cmac_shader::emit::f16_xr1_armed(F::Value), cmac_shader::emit::f16_xr1_armed(F::Rtz));
    let what = f16_xr1_switch_text(
        &half_alu_text(&cmac_shader::emit::f16_xr1_switch(F::Value), Ok(value)),
        &half_alu_text(&cmac_shader::emit::f16_xr1_switch(F::Rtz), Ok(rtz)),
    );
    if value || rtz {
        tracing::info!(value, rtz, "translator: shorter f16 narrowings (round 1 P2/P3): {what}");
    }
    bb::set_meta("shader.amd_xr1_f16", &what);
}

fn f16_xr1_switch_text(value: &str, rtz: &str) -> String {
    format!(
        "{}: {value}; {}: {rtz}",
        cmac_shader::emit::XR1_F16_VALUE_SWITCH,
        cmac_shader::emit::XR1_F16_RTZ_SWITCH
    )
}

/// One program the shorter narrowings took (`cmac_shader::emit::F16Xr1Note`): a log line, a
/// `log_event` (level 3, target `cmac_shader::f16_xr1`; its shape says which forms made a site)
/// and the meta `shader.amd_xr1_f16.counts` updated.
fn f16_xr1(n: &cmac_shader::emit::F16Xr1Note) {
    let (c, t) = (n.counts, n.totals);
    let message = f16_xr1_text(n);
    tracing::info!(program = format!("{:016x}", n.program), value = c.value, rtz = c.rtz, "translator xr1 f16: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"f16_xr1", &[u8::from(c.value > 0) | u8::from(c.rtz > 0) << 1]]);
        bb::log_event(3, "cmac_shader::f16_xr1", shape, &message);
        bb::set_meta("shader.amd_xr1_f16.counts", &format!("programs {}, to nearest even {}, toward zero {}", t.programs, t.value, t.rtz));
    }
}

fn f16_xr1_text(n: &cmac_shader::emit::F16Xr1Note) -> String {
    format!(
        "program {:016x}: {} narrowings to nearest even by the value form and one conversion, {} toward zero by one conversion",
        n.program, n.counts.value, n.counts.rtz
    )
}

/// 2026-12-28. The shorter narrowings' words name programs and switches the way the logs do.
#[cfg(test)]
#[test]
fn the_f16_xr1_words_name_programs() {
    use cmac_shader::emit::{F16Xr1Counts, F16Xr1Note, F16Xr1Totals};
    let n = F16Xr1Note {
        program: 0x59b1_ba49_4f18_c894,
        counts: F16Xr1Counts { value: 94, rtz: 0 },
        totals: F16Xr1Totals { programs: 1, value: 94, rtz: 0 },
    };
    assert_eq!(
        f16_xr1_text(&n),
        "program 59b1ba494f18c894: 94 narrowings to nearest even by the value form and one conversion, 0 toward zero by one conversion"
    );
    assert_eq!(f16_xr1_switch_text("off", "on"), "CMAC_AMD_XR1_F16_VALUE: off; CMAC_AMD_XR1_F16_RTZ: on");
}

// ---- the translator's native 16-bit float add, subtract and multiply (AMD, 2026-12-25) ----

/// The host is made: on an AMD card with native 16-bit operations the translator's native half
/// form (`CMAC_AMD_HALF_ALU`, `cmac_shader::emit::half_alu`) may be armed; each program it takes
/// is logged and recorded ([`half_alu`]). The meta `shader.half_alu` says whether it is armed,
/// for which programs, or why it is refused (with the switch on), and whether the list is the
/// AMD default (the switch unset). Nothing on another card with the switch off or unset.
pub(crate) fn half_alu_start(is_amd: bool) {
    cmac_shader::emit::set_half_alu_note(half_alu);
    // (2026-12-27, the next plan's uniform-3 step 1: a diagnostics build's K6 strike tallies.)
    cmac_shader::emit::amd_speed::lower_diag::set_note(lowering_diag);
    let switch = cmac_shader::emit::half_alu_switch();
    let default = cmac_shader::emit::half_alu_from_default();
    // (the AMD default is nothing to refuse on another maker's card: said only on AMD's)
    if !is_amd && (switch == cmac_shader::emit::HalfAluSwitch::Off || default) {
        return;
    }
    let what = by_default(half_alu_text(&switch, cmac_shader::emit::half_alu_state()), default);
    let armed = cmac_shader::emit::half_alu_armed();
    if armed || switch == cmac_shader::emit::HalfAluSwitch::Off {
        tracing::info!(armed, switch = cmac_shader::emit::HALF_ALU_SWITCH, "translator: native 16-bit add/sub/mul: {what}");
    } else {
        tracing::warn!(switch = cmac_shader::emit::HALF_ALU_SWITCH, "translator: native 16-bit add/sub/mul: {what}");
    }
    bb::set_meta("shader.half_alu", &what);
    bb::set_meta("shader.half_alu.list", &list_text(cmac_shader::emit::HALF_ALU_SWITCH, default));
}

/// The meta's words: `off`, `on (every program)`, `on (N programs: ...)`, or `refused: <why>
/// (switch: ...)`.
fn half_alu_text(s: &cmac_shader::emit::HalfAluSwitch, state: Result<bool, cmac_shader::emit::HalfAluRefusal>) -> String {
    use cmac_shader::emit::HalfAluSwitch as S;
    let switch = match s {
        S::Off => "off".to_owned(),
        S::All => "on (every program)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    };
    match state {
        Err(why) => format!("refused: {} (switch {switch})", why.text()),
        Ok(_) => switch,
    }
}

/// One program the native half form took (`cmac_shader::emit::HalfAluNote`): a log line, a
/// `log_event` (level 3, target `cmac_shader::half_alu`; its shape says whether any site went
/// native) and the meta `shader.half_alu.counts` (`programs N, native N, kept N`) updated.
fn half_alu(n: &cmac_shader::emit::HalfAluNote) {
    let c = n.counts;
    let program = format!("{:016x}", n.program);
    let message = format!(
        "program {program}: {} native half sites ({}), {} kept on the f32 form ({})",
        n.sites.native_total(),
        n.sites.native_text(),
        n.sites.kept_total(),
        n.sites.kept_text()
    );
    tracing::info!(program, native = n.sites.native_total(), kept = n.sites.kept_total(), "translator half alu: {message}");
    if bb::running() {
        let shape = bb::payload::fnv64(&[b"half_alu", &[u8::from(n.sites.native_total() > 0)]]);
        bb::log_event(3, "cmac_shader::half_alu", shape, &message);
        bb::set_meta("shader.half_alu.counts", &format!("programs {}, native {}, kept {}", c.programs, c.native, c.kept));
    }
}

/// 2026-12-27 (the next plan's uniform-3 step 1 + mem-4 step 1). One K6 program's strike tally,
/// from a diagnostics build (`cmac_shader::emit::amd_speed::lower_diag`): a log line and the meta
/// `shader.lowering_diag` (its last program's line). Never in another build: the translator counts
/// only in a diagnostics build, with `CMAC_AMD_SCALAR_READS` on an AMD card.
fn lowering_diag(_program: u64, _tally: &cmac_shader::emit::amd_speed::lower_diag::StrikeTally, line: &str) {
    tracing::info!("translator: {line}");
    if bb::running() {
        bb::set_meta("shader.lowering_diag", line);
    }
}

/// 2026-12-25. The native half form's meta names its programs, or why it is refused.
#[cfg(test)]
#[test]
fn the_half_alu_meta_names_its_programs_or_its_refusal() {
    use cmac_shader::emit::{HalfAluRefusal as R, HalfAluSwitch as S};
    assert_eq!(half_alu_text(&S::Off, Ok(false)), "off");
    assert_eq!(half_alu_text(&S::All, Ok(true)), "on (every program)");
    let list = cmac_shader::emit::parse_half_alu(Some("59b1ba494f18c894"));
    assert_eq!(half_alu_text(&list, Ok(true)), "on (1 programs: 59b1ba494f18c894)");
    assert_eq!(
        half_alu_text(&list, Err(R::No16BitOps)),
        "refused: the device has no native 16-bit shader operations (switch on (1 programs: 59b1ba494f18c894))"
    );
    let default = cmac_shader::emit::parse_half_alu_with_default(None);
    assert_eq!(
        by_default(half_alu_text(&default, Ok(true)), true),
        "on (6 programs: 5964b734c70b91eb, 59b1ba494f18c894, 659fe9cae59dbd88, 7115e46a79c78f98, 71883e40620a567a, \
         b8ca32a6899b87fb), the AMD default: on by default on an AMD card since 2026-12-25 (the cut plan)"
    );
}

// ---- the translator's guarded-write selects (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's guarded-write selects by program
/// (`CMAC_AMD_GUARD_SELECTS`, `cmac_shader::emit`, the cut plan's X7) may be armed; each program
/// it names is logged and recorded as it is translated ([`guard_sel`]). The meta
/// `shader.guard_selects` says whether it is armed and for which programs and forms (on an AMD
/// card only; another card reads the switch and takes nothing).
pub(crate) fn guard_sel_start(is_amd: bool) {
    cmac_shader::emit::set_guard_sel_note(guard_sel);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::guard_sel_armed();
    let what = by_default(guard_sel_switch_text(cmac_shader::emit::guard_sel_switch()), cmac_shader::emit::guard_sel_from_default());
    tracing::info!(armed, switch = cmac_shader::emit::GUARD_SELECTS_SWITCH, "translator: guarded-write selects by program: {what}");
    bb::set_meta("shader.guard_selects", &what);
}

/// The meta's words for the switch: `off` or `on (N programs: <hash>=<form>, ...)`.
fn guard_sel_switch_text(s: &cmac_shader::emit::GuardSelSwitch) -> String {
    use cmac_shader::emit::GuardSelSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> =
                list.iter().map(|(h, f)| format!("{h:016x}={}", cmac_shader::emit::guard_sel_form_text(*f))).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the switch names, as translated (`cmac_shader::emit::GuardSelNote`): a log line,
/// event 982 `guard_selects` with a note, and the meta `shader.guard_selects.counts` updated.
fn guard_sel(n: &cmac_shader::emit::GuardSelNote) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let form = cmac_shader::emit::guard_sel_form_text(n.form);
    let message = format!(
        "program {program}: form {form}; {} if-regions, {} selects made phis, {} instructions moved",
        c.regions, c.selects, c.sunk
    );
    tracing::info!(program, form, regions = c.regions, selects = c.selects, sunk = c.sunk, "translator guard selects: {message}");
    if bb::running() {
        let p = [n.program, u64::from(n.form), u64::from(c.regions) << 32 | u64::from(c.selects), u64::from(c.sunk)];
        bb::event_note(bb::EventKind::GuardSelects, bb::StrId::NONE, p, &message);
        bb::set_meta(
            "shader.guard_selects.counts",
            &format!("programs {}, if-regions {}, selects made phis {}, moved {}", t.programs, t.regions, t.selects, t.sunk),
        );
    }
}

/// 2026-12-25. The guarded-write selects' meta names its programs and forms the way the logs do.
#[cfg(test)]
#[test]
fn the_guard_selects_meta_names_its_programs_and_forms() {
    use cmac_shader::emit::GuardSelSwitch as S;
    assert_eq!(guard_sel_switch_text(&S::Off), "off");
    assert_eq!(
        guard_sel_switch_text(&cmac_shader::emit::parse_guard_sel(Some("a53a7977fe762268=gs+if,9a33a94e28209a2f=s"))),
        "on (2 programs: 9a33a94e28209a2f=s, a53a7977fe762268=g+s+i+if)"
    );
}

// ---- the translator's round 1, lane guard (AMD, 2026-12-28) ----

/// The host is made: on an AMD card the X7 widening (`CMAC_AMD_XR1_GUARD_WIDE`, the programs it
/// adds to the guarded-write selects' default; each is then logged by [`guard_sel`], event 982)
/// and the med3 NaN-select trim (`CMAC_AMD_XR1_MED3_TRIM`, each program it lowers logged and
/// recorded, [`xr1_med3`]) may be armed. Said once when either is asked; the metas
/// `shader.amd_xr1_guard_wide` and `shader.amd_xr1_med3_trim` say what each does (on an AMD card
/// only).
pub(crate) fn xr1_guard_start(is_amd: bool) {
    use cmac_shader::emit;
    emit::set_xr1_med3_note(xr1_med3);
    if !is_amd {
        return;
    }
    let wide = xr1_wide_text(emit::xr1_guard_wide_asked(), emit::xr1_guard_wide_armed());
    let med3 = if emit::xr1_med3_trim_armed() { "on (every program's non-IEEE med3 clamp layouts)" } else { "off" };
    if emit::xr1_guard_wide_asked() {
        tracing::info!(switch = emit::XR1_GUARD_WIDE_SWITCH, "translator: X7 widening: {wide}");
    }
    if emit::xr1_med3_trim_armed() {
        tracing::info!(switch = emit::XR1_MED3_TRIM_SWITCH, "translator: med3 NaN-select trim: {med3}");
    }
    bb::set_meta("shader.amd_xr1_guard_wide", &wide);
    bb::set_meta("shader.amd_xr1_med3_trim", med3);
    // (2026-12-29, round 2 item 3: `CMAC_AMD_XR2_GUARD`'s line, meta, switch note and event 916,
    // when it is set.)
    let xr2 = emit::xr2_guard();
    if *xr2 != emit::Xr2Guard::Off {
        let default = emit::guard_sel_switch();
        let (text, p) = xr2_guard_text(xr2, emit::guard_sel_from_default(), default);
        tracing::info!(switch = emit::XR2_GUARD_SWITCH, "translator round 2 guard: {text}");
        bb::set_meta("shader.amd_xr2_guard", &text);
        note_speed_switch(emit::XR2_GUARD_SWITCH, emit::xr2_guard_armed());
        if bb::running() {
            bb::event_note(bb::EventKind::AmdXr2Guard, bb::StrId::NONE, p, &text);
        }
    }
}

/// 2026-12-29 (round 2 item 3): `CMAC_AMD_XR2_GUARD`'s words and event 916's numbers (pure): what it
/// adds to the guarded-write selects' list `list` (this process's, with it), or that it stands aside
/// while `CMAC_AMD_GUARD_SELECTS` is set (`from_default` false).
fn xr2_guard_text(
    xr2: &cmac_shader::emit::Xr2Guard,
    from_default: bool,
    list: &cmac_shader::emit::GuardSelSwitch,
) -> (String, [u64; 4]) {
    use cmac_shader::emit::{GuardSelSwitch as S, Xr2Guard as X, guard_sel_form_text};
    let named = match list {
        S::Off => 0,
        S::Programs(l) => l.len() as u64,
    };
    if !from_default {
        let text = format!("asked, no effect: {} is set and wins", cmac_shader::emit::GUARD_SELECTS_SWITCH);
        return (text, [0, 0, 1, named]);
    }
    match xr2 {
        X::Off => ("off".to_owned(), [0; 4]),
        X::All => (
            format!("on (every program the list of {named} leaves out takes the gs form)"),
            [0, 0, 0, named],
        ),
        X::Programs(extra) => {
            let added: Vec<String> = extra.iter().map(|&(h, f)| format!("{h:016x}={}", guard_sel_form_text(f))).collect();
            let with_if = extra.iter().filter(|p| p.1 & 8 != 0).count() as u64;
            let before = named.saturating_sub(extra.iter().filter(|&&(h, _)| list.form(h).is_some()).count() as u64);
            (format!("on (adds {}: {})", added.len(), added.join(", ")), [extra.len() as u64, with_if, 0, before])
        }
    }
}

/// 2026-12-29. `CMAC_AMD_XR2_GUARD`'s meta says what it adds, or that it stands aside.
#[cfg(test)]
#[test]
fn the_xr2_guard_meta_says_what_it_adds() {
    use cmac_shader::emit::{GuardSelSwitch as S, Xr2Guard as X, parse_guard_sel};
    let extra = X::Programs(vec![(0x1cd9_bc63_4417_a981, 7), (0xb58e_b3ca_6ee4_6427, 15)]);
    let list = parse_guard_sel(Some("a53a7977fe762268=gs,1cd9bc634417a981=gs,b58eb3ca6ee46427=gs+if"));
    let (text, p) = xr2_guard_text(&extra, true, &list);
    assert_eq!(text, "on (adds 2: 1cd9bc634417a981=g+s+i, b58eb3ca6ee46427=g+s+i+if)");
    assert_eq!(p, [2, 1, 0, 1]);
    assert_eq!(xr2_guard_text(&extra, false, &list).1, [0, 0, 1, 3], "a value set wins");
    assert_eq!(xr2_guard_text(&X::All, true, &list).1, [0, 0, 0, 3]);
    assert_eq!(xr2_guard_text(&X::Off, true, &S::Off).0, "off");
}

/// The widening's meta words: `off`, `on (adds: <hash>=<form>, ...)` or asked but standing aside.
fn xr1_wide_text(asked: bool, armed: bool) -> String {
    match (asked, armed) {
        (false, _) => "off".to_owned(),
        (true, true) => format!("on (adds: {})", cmac_shader::emit::XR1_GUARD_WIDE),
        (true, false) => format!("asked, no effect: {} is set and wins", cmac_shader::emit::GUARD_SELECTS_SWITCH),
    }
}

/// One program the med3 trim lowered (`cmac_shader::emit::Xr1Med3Note`): a log line, event 954
/// `amd_xr1_med3_trim` with a note, and the meta `shader.amd_xr1_med3_trim.counts` updated.
fn xr1_med3(n: &cmac_shader::emit::Xr1Med3Note) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let message = format!("program {program}: {} non-IEEE med3 sites, {} NaN selects dropped", c.sites, c.trimmed);
    tracing::info!(program, sites = c.sites, trimmed = c.trimmed, "translator med3 trim: {message}");
    if bb::running() {
        let p = [n.program, u64::from(c.sites), u64::from(c.trimmed), t.programs];
        bb::event_note(bb::EventKind::AmdXr1Med3Trim, bb::StrId::NONE, p, &message);
        bb::set_meta(
            "shader.amd_xr1_med3_trim.counts",
            &format!("programs {}, med3 sites {}, NaN selects dropped {}", t.programs, t.sites, t.trimmed),
        );
    }
}

/// 2026-12-28. The widening's meta says whether it adds its programs.
#[cfg(test)]
#[test]
fn the_xr1_wide_meta_says_what_it_adds() {
    assert_eq!(xr1_wide_text(false, false), "off");
    assert!(xr1_wide_text(true, true).starts_with("on (adds: 46539424133f9b74=gs"));
    assert_eq!(xr1_wide_text(true, false), "asked, no effect: CMAC_AMD_GUARD_SELECTS is set and wins");
}

// ---- the translator's loop-invariant arithmetic by program (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's narrowed loop hoist by program
/// (`CMAC_AMD_GATHER_HOIST`, `cmac_shader::emit`, the cut plan's P11-K1) may be armed; each program
/// it names is logged and recorded as it is translated ([`gather_hoist`]). The meta
/// `shader.gather_hoist` says whether it is armed and for which programs (on an AMD card only;
/// another card reads the switch and takes nothing).
pub(crate) fn gather_hoist_start(is_amd: bool) {
    cmac_shader::emit::set_gather_hoist_note(gather_hoist);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::gather_hoist_armed();
    let what = gather_hoist_switch_text(cmac_shader::emit::gather_hoist_switch());
    tracing::info!(armed, switch = cmac_shader::emit::GATHER_HOIST_SWITCH, "translator: loop-invariant arithmetic hoisted by program: {what}");
    bb::set_meta("shader.gather_hoist", &what);
}

/// The meta's words for the switch: `off` or `on (N programs: <hash>, ...)`.
fn gather_hoist_switch_text(s: &cmac_shader::emit::GatherHoistSwitch) -> String {
    use cmac_shader::emit::GatherHoistSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

// ---- the translator's group memory nothing reads (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's dead group memory by program
/// (`CMAC_AMD_DEAD_LDS`, `cmac_shader::emit`, the cut plan's X15) may be armed; each program it
/// names is logged and recorded as it is translated ([`dead_lds`]). The meta `shader.dead_lds`
/// says whether it is armed and for which programs (on an AMD card only; another card reads the
/// switch and takes nothing).
pub(crate) fn dead_lds_start(is_amd: bool) {
    cmac_shader::emit::set_dead_lds_note(dead_lds);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::dead_lds_armed();
    let what = by_default(dead_lds_switch_text(&cmac_shader::emit::dead_lds_switch()), cmac_shader::emit::dead_lds_from_default());
    tracing::info!(armed, switch = cmac_shader::emit::DEAD_LDS_SWITCH, "translator: group memory nothing reads, by program: {what}");
    bb::set_meta("shader.dead_lds", &what);
}

/// The meta's words for the switch: `off`, `on (every program)` or `on (N programs: ...)`.
fn dead_lds_switch_text(s: &cmac_shader::emit::DeadLdsSwitch) -> String {
    use cmac_shader::emit::DeadLdsSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => "on (every program)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

// ---- the translator's first-lane scalar reads (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's first-lane scalar reads by program
/// (`CMAC_AMD_SCALAR_READS`, `cmac_shader::emit`, the cut plan's P11-K6) may be armed; each
/// program it names is logged and recorded as it is translated ([`scalar_reads`]). The meta
/// `shader.amd_scalar_reads` says whether it is armed and for which programs (on an AMD card
/// only; another card reads the switch and takes nothing).
pub(crate) fn scalar_reads_start(is_amd: bool) {
    cmac_shader::emit::set_scalar_reads_note(scalar_reads);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::scalar_reads_armed();
    let what = scalar_reads_switch_text(cmac_shader::emit::scalar_reads_switch());
    tracing::info!(armed, switch = cmac_shader::emit::SCALAR_READS_SWITCH, "translator: first-lane scalar reads by program: {what}");
    bb::set_meta("shader.amd_scalar_reads", &what);
}

/// The meta's words for the switch: `off` or `on (N programs: <hash>, ...)`.
fn scalar_reads_switch_text(s: &cmac_shader::emit::ScalarReadsSwitch) -> String {
    use cmac_shader::emit::ScalarReadsSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the switch names, as translated (`cmac_shader::emit::GatherHoistNote`): a log line,
/// event 985 `gather_hoist` with a note, and the meta `shader.gather_hoist.counts` updated.
fn gather_hoist(n: &cmac_shader::emit::GatherHoistNote) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let message = format!(
        "program {program}: {} loop-invariant arithmetic instructions moved before their loops, {} reads or handles kept in them",
        c.moved, c.kept
    );
    tracing::info!(program, moved = c.moved, kept = c.kept, "translator gather hoist: {message}");
    if bb::running() {
        let p = [n.program, u64::from(c.moved), u64::from(c.kept), t.programs];
        bb::event_note(bb::EventKind::GatherHoist, bb::StrId::NONE, p, &message);
        bb::set_meta("shader.gather_hoist.counts", &format!("programs {}, moved {}, kept {}", t.programs, t.moved, t.kept));
    }
}

/// 2026-12-25. The gather hoist's meta names its programs the way the logs do.
#[cfg(test)]
#[test]
fn the_gather_hoist_meta_names_its_programs() {
    use cmac_shader::emit::GatherHoistSwitch as S;
    assert_eq!(gather_hoist_switch_text(&S::Off), "off");
    assert_eq!(
        gather_hoist_switch_text(&cmac_shader::emit::parse_gather_hoist(Some("915ed81ea580a276"))),
        "on (1 programs: 915ed81ea580a276)"
    );
}

// ---- the translator's console wave by program (AMD, 2026-12-28, phase 3b) ----

/// The host is made: on an AMD card the translator's console wave of 32 for undeclared compute
/// programs (`CMAC_AMD_XR3B_WAVE`, `cmac_shader::emit`) may be armed; said once in the log when
/// it is, and each program it takes is logged and recorded ([`console_wave`]). The meta
/// `shader.amd_xr3b_wave` says the switch's state (on an AMD card only; never armed on another).
pub(crate) fn console_wave_start(is_amd: bool) {
    cmac_shader::emit::set_console_wave_note(console_wave);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::console_wave_armed();
    let what = console_wave_switch_text(cmac_shader::emit::console_wave_switch());
    if armed {
        tracing::info!(armed, switch = cmac_shader::emit::XR3B_WAVE_SWITCH, "translator: console wave by program (phase 3b): {what}");
    }
    bb::set_meta("shader.amd_xr3b_wave", &what);
}

fn console_wave_switch_text(s: &cmac_shader::emit::ConsoleWaveSwitch) -> String {
    use cmac_shader::emit::ConsoleWaveSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => "on (all programs)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the switch takes (`cmac_shader::emit::ConsoleWaveNote`): a log line, a
/// `log_event` (level 3, target `cmac_shader::console_wave`; its shape says declared or the
/// reason kept) and the meta `shader.amd_xr3b_wave.counts` updated.
fn console_wave(n: &cmac_shader::emit::ConsoleWaveNote) {
    let message = console_wave_text(n);
    let program = format!("{:016x}", n.program);
    tracing::info!(program, declared = n.outcome.is_ok(), "translator xr3b wave: {message}");
    if bb::running() {
        let code = match n.outcome {
            Ok(_) => 0u8,
            Err(k) => k.code() as u8,
        };
        let shape = bb::payload::fnv64(&[b"console_wave", &[code]]);
        bb::log_event(3, "cmac_shader::console_wave", shape, &message);
        let c = n.counts;
        bb::set_meta("shader.amd_xr3b_wave.counts", &format!("declared {}, kept {}", c.declared, c.kept));
    }
}

fn console_wave_text(n: &cmac_shader::emit::ConsoleWaveNote) -> String {
    match n.outcome {
        Ok(w) => format!("program {:016x}: the console's wave declared ({w} lanes)", n.program),
        Err(k) => format!("program {:016x}: wave kept as the lowering made it ({})", n.program, k.words()),
    }
}

/// 2026-12-28. The console-wave words name programs and the switch the way the logs do.
#[cfg(test)]
#[test]
fn the_console_wave_words_name_programs() {
    use cmac_shader::emit::{ConsoleWaveCounts, ConsoleWaveKept, ConsoleWaveNote, parse_console_wave};
    let c = ConsoleWaveCounts { declared: 1, kept: 0 };
    let n = ConsoleWaveNote { program: 0x982f_3ccc_d5c0_4294, outcome: Ok(32), counts: c };
    assert_eq!(console_wave_text(&n), "program 982f3cccd5c04294: the console's wave declared (32 lanes)");
    let n = ConsoleWaveNote { program: 0x982f_3ccc_d5c0_4294, outcome: Err(ConsoleWaveKept::Declared), counts: c };
    assert_eq!(console_wave_text(&n), "program 982f3cccd5c04294: wave kept as the lowering made it (a wave size declared already)");
    assert_eq!(console_wave_switch_text(&parse_console_wave(Some("982f3cccd5c04294"))), "on (1 programs: 982f3cccd5c04294)");
    assert_eq!(console_wave_switch_text(&parse_console_wave(None)), "off");
}

// ---- the translator's one-exit loops (AMD, 2026-12-25) ----

/// The host is made: on an AMD card the translator's one-exit loops by program
/// (`CMAC_AMD_ONE_EXIT`, `cmac_shader::emit`, the cut plan's P11-K9) may be armed; each program it
/// names is logged and recorded as it is translated ([`one_exit`]). The meta `shader.one_exit`
/// says whether it is armed and for which programs (on an AMD card only).
pub(crate) fn one_exit_start(is_amd: bool) {
    cmac_shader::emit::set_one_exit_note(one_exit);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::one_exit_armed();
    let what = by_default(one_exit_switch_text(cmac_shader::emit::one_exit_switch()), cmac_shader::emit::one_exit_from_default());
    tracing::info!(armed, switch = cmac_shader::emit::ONE_EXIT_SWITCH, "translator: one-exit loops by program: {what}");
    bb::set_meta("shader.one_exit", &what);
}

/// The meta's words for the switch: `off` or `on (N programs: <hash>=<form>, ...)`.
fn one_exit_switch_text(s: &cmac_shader::emit::OneExitSwitch) -> String {
    use cmac_shader::emit::OneExitSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> =
                list.iter().map(|(h, f)| format!("{h:016x}={}", cmac_shader::emit::one_exit_form_text(*f))).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the switch names, as translated (`cmac_shader::emit::OneExitNote`): a log line,
/// event 986 `one_exit` with a note, and the meta `shader.one_exit.counts` updated.
fn one_exit(n: &cmac_shader::emit::OneExitNote) {
    use cmac_shader::emit::OneExitOutcome as O;
    let program = format!("{:016x}", n.program);
    let form = cmac_shader::emit::one_exit_form_text(n.form);
    let (taken, wide) = match n.outcome {
        O::Taken { wide } => (true, wide),
        O::Kept { wide } => (false, wide),
    };
    let message = if taken {
        format!("program {program}: form {form}; one exit, {wide} mask branches taken by the whole wave")
    } else {
        format!("program {program}: form {form}; kept as before ({wide} mask branches found; the form refused or had none)")
    };
    tracing::info!(program, form, taken, wide, "translator one exit: {message}");
    if bb::running() {
        let p = [n.program, u64::from(n.form), u64::from(taken), u64::from(wide)];
        bb::event_note(bb::EventKind::OneExit, bb::StrId::NONE, p, &message);
        let c = n.counts;
        bb::set_meta(
            "shader.one_exit.counts",
            &format!("taken {}, kept {}, branches wave-wide {}", c.taken, c.kept, c.wide),
        );
    }
}

/// One program the switch names, as translated (`cmac_shader::emit::DeadLdsNote`): a log line,
/// event 989 `dead_lds` with a note, and the meta `shader.dead_lds.counts` updated.
fn dead_lds(n: &cmac_shader::emit::DeadLdsNote) {
    let program = format!("{:016x}", n.program);
    let (kept, dwords, stores, message) = match n.outcome {
        Ok(s) => (
            0,
            s.dwords,
            s.stores,
            format!("program {program}: {} dwords of group memory nothing reads dropped ({} stores, {} pointers)", s.dwords, s.stores, s.pointers),
        ),
        Err(k) => (k.code(), 0, 0, format!("program {program}: group memory kept ({})", k.words())),
    };
    tracing::info!(program, kept, dwords, stores, "translator dead group memory: {message}");
    if bb::running() {
        let t = n.totals;
        let p = [n.program, kept, u64::from(dwords) << 32 | u64::from(stores), t.stripped << 32 | (t.programs & 0xffff_ffff)];
        bb::event_note(bb::EventKind::DeadLds, bb::StrId::NONE, p, &message);
        bb::set_meta(
            "shader.dead_lds.counts",
            &format!("programs {}, dropped {}, dwords {}, stores {}", t.programs, t.stripped, t.dwords, t.stores),
        );
    }
}

/// One program the switch names, as translated (`cmac_shader::emit::ScalarReadNote`): a log
/// line, event 987 `amd_scalar_reads` with a note, and the meta `shader.amd_scalar_reads.counts`
/// updated.
fn scalar_reads(n: &cmac_shader::emit::ScalarReadNote) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let message = format!(
        "program {program}: {} scalar loads at a computed address, {} read through the first lane, {} left; proof {}",
        c.sites,
        c.first_lane,
        c.left,
        if c.proved { "ran" } else { "not run (one host wave is not one console wave)" }
    );
    tracing::info!(program, sites = c.sites, first_lane = c.first_lane, left = c.left, proved = c.proved, "translator scalar reads: {message}");
    if bb::running() {
        let p = [n.program, u64::from(c.sites), u64::from(c.first_lane) << 32 | u64::from(c.left), u64::from(c.proved)];
        bb::event_note(bb::EventKind::AmdScalarReads, bb::StrId::NONE, p, &message);
        bb::set_meta(
            "shader.amd_scalar_reads.counts",
            &format!("programs {}, sites {}, first lane {}, left {}", t.programs, t.sites, t.first_lane, t.left),
        );
    }
}

/// 2026-12-25. The one-exit meta names its programs and forms the way the logs do.
#[cfg(test)]
#[test]
fn the_one_exit_meta_names_its_programs_and_forms() {
    use cmac_shader::emit::OneExitSwitch as S;
    assert_eq!(one_exit_switch_text(&S::Off), "off");
    assert_eq!(
        one_exit_switch_text(&cmac_shader::emit::parse_one_exit(Some("d9978c76c746d809,982f3cccd5c04294=all"))),
        "on (2 programs: 982f3cccd5c04294=all, d9978c76c746d809=loop)"
    );
}

// ---- the translator's pixel helper-select fold (AMD, 2026-12-28) ----

/// The host is made: on an AMD card the translator's pixel helper-select fold by program
/// (`CMAC_AMD_HELPER_OWN`, `cmac_shader::emit`, order 66 row 7 "uniform-1") may be armed; each
/// program it takes is logged and recorded as it is translated ([`helper_own`]). The meta
/// `shader.amd_helper_own` says whether it is armed and for which programs (on an AMD card only;
/// another card reads the switch and takes nothing).
pub(crate) fn helper_own_start(is_amd: bool) {
    cmac_shader::emit::set_helper_own_note(helper_own);
    if !is_amd {
        return;
    }
    let armed = cmac_shader::emit::helper_own_armed();
    let what = helper_own_switch_text(&cmac_shader::emit::helper_own_switch());
    tracing::info!(armed, switch = cmac_shader::emit::HELPER_OWN_SWITCH, "translator: pixel helper-select fold by program: {what}");
    bb::set_meta("shader.amd_helper_own", &what);
}

/// The meta's words for the switch: `off`, `on (every program)` or `on (N programs: <hash>, ...)`.
fn helper_own_switch_text(s: &cmac_shader::emit::HelperOwnSwitch) -> String {
    use cmac_shader::emit::HelperOwnSwitch as S;
    match s {
        S::Off => "off".to_owned(),
        S::All => "on (every program)".to_owned(),
        S::Programs(list) => {
            let names: Vec<String> = list.iter().map(|h| format!("{h:016x}")).collect();
            format!("on ({} programs: {})", list.len(), names.join(", "))
        }
    }
}

/// One program the switch takes, as translated (`cmac_shader::emit::HelperOwnNote`): a log line,
/// event 997 `amd_helper_own` with a note, and the meta `shader.amd_helper_own.counts` updated.
fn helper_own(n: &cmac_shader::emit::HelperOwnNote) {
    let (c, t) = (n.counts, n.totals);
    let program = format!("{:016x}", n.program);
    let message = format!(
        "program {program}: {} pixel helper selects, {} folded to their own value, {} kept (not proved alike in every lane), {} kept (another shape)",
        c.sites, c.folded, c.not_uniform, c.other
    );
    tracing::info!(program, sites = c.sites, folded = c.folded, not_uniform = c.not_uniform, other = c.other, "translator helper own: {message}");
    if bb::running() {
        let p = [n.program, u64::from(c.sites), u64::from(c.folded) << 32 | u64::from(c.not_uniform), u64::from(c.other)];
        bb::event_note(bb::EventKind::AmdHelperOwn, bb::StrId::NONE, p, &message);
        bb::set_meta(
            "shader.amd_helper_own.counts",
            &format!("programs {}, sites {}, folded {}, not uniform {}, other {}", t.programs, t.sites, t.folded, t.not_uniform, t.other),
        );
    }
}

/// 2026-12-28. The helper-select fold's meta names its programs the way the logs do.
#[cfg(test)]
#[test]
fn the_helper_own_meta_names_its_programs() {
    use cmac_shader::emit::HelperOwnSwitch as S;
    assert_eq!(helper_own_switch_text(&S::Off), "off");
    assert_eq!(helper_own_switch_text(&S::All), "on (every program)");
    assert_eq!(
        helper_own_switch_text(&cmac_shader::emit::parse_helper_own(Some("1cd9000000000001"))),
        "on (1 programs: 1cd9000000000001)"
    );
}

/// 2026-12-25. The first-lane scalar reads' meta names its programs the way the logs do.
#[cfg(test)]
#[test]
fn the_scalar_reads_meta_names_its_programs() {
    use cmac_shader::emit::ScalarReadsSwitch as S;
    assert_eq!(scalar_reads_switch_text(&S::Off), "off");
    assert_eq!(
        scalar_reads_switch_text(&cmac_shader::emit::parse_scalar_reads(Some("9c15f00bc28065f6,0d6e8ac93ccea91b"))),
        "on (2 programs: 0d6e8ac93ccea91b, 9c15f00bc28065f6)"
    );
}

/// 2026-12-25. The dead group memory's meta names its programs the way the logs do.
#[cfg(test)]
#[test]
fn the_dead_lds_meta_names_its_programs() {
    use cmac_shader::emit::DeadLdsSwitch as S;
    assert_eq!(dead_lds_switch_text(&S::Off), "off");
    assert_eq!(dead_lds_switch_text(&S::All), "on (every program)");
    assert_eq!(
        dead_lds_switch_text(&cmac_shader::emit::parse_dead_lds(Some("f607780aa8e502d0,3592426e3e9142d8"))),
        "on (2 programs: 3592426e3e9142d8, f607780aa8e502d0)"
    );
}

// ---- the memory paths (2026-12-22) ----

/// The memory paths this run takes, by name (`view_heap`, `tight_alignment`, `mapped_memory`,
/// `gpu_detile`, `speed_pack`), as each is settled ([`note_memory_path`]).
static MEMORY_PATHS: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// One memory path this run takes, as it is settled (2026-12-22, one engine for both makers):
/// kept as the session's meta `mem.<name>` and named in a lost card's event ([`failed`]), so
/// a loss's report says which memory paths were live (the 2026-12-11 AMD losses named none).
pub fn note_memory_path(name: &'static str, value: &str) {
    {
        let mut paths = MEMORY_PATHS.lock().unwrap_or_else(|e| e.into_inner());
        match paths.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = value.to_owned(),
            None => paths.push((name, value.to_owned())),
        }
    }
    tracing::info!(name, value, "black box: memory path");
    bb::set_meta(&format!("mem.{name}"), value);
}

/// The memory paths noted so far, as `name=value; …` (`none noted` where none is).
fn memory_paths_text() -> String {
    let paths = MEMORY_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    if paths.is_empty() {
        return "none noted".to_owned();
    }
    paths.iter().map(|(n, v)| format!("{n}={v}")).collect::<Vec<_>>().join("; ")
}

/// 2026-12-22. A path noted twice keeps its last value, and the lost card's note names them all.
#[cfg(test)]
#[test]
fn the_memory_paths_are_kept_by_name_for_a_lost_cards_note() {
    note_memory_path("view_heap", "2097152 views");
    note_memory_path("view_heap", "1000000 views (portable)");
    note_memory_path("gpu_detile", "on, shared upload ring input");
    let text = memory_paths_text();
    assert!(text.contains("view_heap=1000000 views (portable)"), "{text}");
    assert!(!text.contains("2097152"), "{text}");
    assert!(text.contains("gpu_detile=on, shared upload ring input"), "{text}");
}

// ---- the counters ----

/// The card's memory as the host's memory look last read it: the budget of
/// its own memory, its use, the use of the PC's shared memory.
static VIDEO_MEMORY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// The process's private commit and working set, read once a second on `mud-bb`.
static RAM: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The host's memory look (`Host::sample_video_memory`).
pub(crate) fn note_video_memory(budget: u64, in_use: u64, shared_in_use: u64) {
    VIDEO_MEMORY[0].store(budget, Relaxed);
    VIDEO_MEMORY[1].store(in_use, Relaxed);
    VIDEO_MEMORY[2].store(shared_in_use, Relaxed);
}

/// Every counter and gauge a frame record comes from, as read at once.
/// Counters may start again from 0 (the frame meter's line empties the
/// clocks): one found lower than before counts whole.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Raw {
    /// The submitting thread preparing, and waiting for the card; the card
    /// idle (µs, `host::frame_clocks`).
    pub(crate) prepared_us: u64,
    pub(crate) waited_us: u64,
    pub(crate) idle_us: u64,
    pub(crate) draws: u64,
    pub(crate) dispatches: u64,
    pub(crate) presents: u64,
    pub(crate) pipelines_made: u64,
    pub(crate) vram_budget: u64,
    pub(crate) vram_in_use: u64,
    pub(crate) vram_shared: u64,
    pub(crate) ram_commit: u64,
    pub(crate) ram_working: u64,
    pub(crate) recording: bool,
    pub(crate) menu: bool,
    /// The frame's waits by the hitch line's slot (`host::HITCH_*`, µs; a
    /// frame's own, not counters).
    pub(crate) waits: [u64; 10],
    /// The card by pass, its timed and between-lists time (µs a frame, the
    /// last `CMAC_CARD_TIMES` window's; all 0 while not measured): by
    /// [`cardpass::PASSES`], then timed, then between.
    pub(crate) card: [u64; CARD_GAUGES],
    /// The streaming's totals (Phase 0, AMD only: all 0 on another card): reads waiting (a
    /// gauge), served, their bytes, failed (counters).
    pub(crate) ds: storage::Totals,
}

impl Raw {
    /// Everything now.
    fn now() -> Raw {
        let [prepared_us, waited_us, idle_us] = crate::host::frame_clocks();
        Raw {
            prepared_us,
            waited_us,
            idle_us,
            draws: crate::draw::drawn(),
            dispatches: crate::draw::dispatched(),
            presents: crate::overlay::perf::presents(),
            pipelines_made: crate::pipeline::host_counts()[0],
            vram_budget: VIDEO_MEMORY[0].load(Relaxed),
            vram_in_use: VIDEO_MEMORY[1].load(Relaxed),
            vram_shared: VIDEO_MEMORY[2].load(Relaxed),
            ram_commit: RAM[0].load(Relaxed),
            ram_working: RAM[1].load(Relaxed),
            recording: crate::overlay::record::recording(),
            menu: crate::overlay::middle_shown(),
            waits: WAITS.each_ref().map(|a| a.load(Relaxed)),
            card: CARD.each_ref().map(|a| a.load(Relaxed)),
            ds: storage::totals(),
        }
    }
}

/// A frame at least this long (µs) and [`HITCH_TIMES`] the typical is a
/// hitch (as the F2 recording's).
const HITCH_US: u64 = 50_000;
const HITCH_TIMES: f64 = 1.6;

/// Turns readings into frame records: the reading before, the frames so
/// far, the typical frame.
#[derive(Default)]
pub(crate) struct Filler {
    before: Option<Raw>,
    frame: u64,
    typical_us: f64,
}

impl Filler {
    /// The typical frame so far (µs; a slow mean of the frames that were no hitch).
    pub(crate) fn typical_us(&self) -> u64 {
        self.typical_us as u64
    }

    /// The record of a frame `frame_us` long whose reading at its end is
    /// `now` (the first frame's changes are 0). Pure but for `self`.
    pub(crate) fn fill(&mut self, now: &Raw, frame_us: u64, out: &mut FrameRec) {
        *out = FrameRec::ZERO;
        self.frame += 1;
        let b = self.before.unwrap_or(*now);
        self.before = Some(*now);
        let d = |is: u64, was: u64| if is >= was { is - was } else { is };
        let (prepared, waited) = (d(now.prepared_us, b.prepared_us), d(now.waited_us, b.waited_us));
        out.set(Col::Frame, self.frame);
        out.set(Col::FrameUs, frame_us);
        out.set(Col::CardUs, frame_us.saturating_sub(d(now.idle_us, b.idle_us)));
        out.set(Col::SubmitUs, prepared + waited);
        out.set(Col::LineWorkUs, prepared);
        out.set(Col::WaitFenceUs, waited);
        out.set(Col::Draws, d(now.draws, b.draws));
        out.set(Col::Dispatches, d(now.dispatches, b.dispatches));
        out.set(Col::Presents, d(now.presents, b.presents));
        out.set(Col::ShadersMade, d(now.pipelines_made, b.pipelines_made));
        // (The hitch line's slots, the frame's own: the submission lock
        // before preparing; waits for a pipeline being made, the report's
        // compile cause; the translation workers and the fed heap; the
        // swap chain's Present call. The frame pacing's and Reflex's sleeps
        // and frame generation's present stay out: they are no hold-up.)
        use crate::host::{HITCH_HEAPFEED, HITCH_PRE_PREP, HITCH_PRESENT, HITCH_PSO_WAIT, HITCH_THIN_WAIT};
        out.set(Col::WaitLockUs, now.waits[HITCH_PRE_PREP]);
        out.set(Col::CompileUs, now.waits[HITCH_PSO_WAIT]);
        out.set(Col::WaitOtherUs, now.waits[HITCH_THIN_WAIT] + now.waits[HITCH_HEAPFEED]);
        out.set(Col::PresentCallUs, now.waits[HITCH_PRESENT]);
        out.set(Col::VramBudget, now.vram_budget);
        out.set(Col::VramInUse, now.vram_in_use);
        out.set(Col::VramPcShared, now.vram_shared);
        out.set(Col::RamPrivate, now.ram_working);
        out.set(Col::RamCommit, now.ram_commit);
        if now.ram_commit > 0 {
            out.set(Col::RamCommitLessCard, now.ram_commit.saturating_sub(now.vram_in_use));
        }
        // (The streaming, the learning plan's Phase 0: reads waiting now; reads served and
        // their bytes in the frame. `storage_faults` stays 0: `detect::hitch` weighs each 5 ms
        // as a page fault, which a failed read is not; failures go to the minute's line.)
        out.set(Col::DsQueued, now.ds.queued);
        out.set(Col::DsServed, d(now.ds.served, b.ds.served));
        out.set(Col::DsBytes, d(now.ds.bytes, b.ds.bytes));
        let mut f = 0;
        if now.recording {
            f |= flags::RECORDING;
        }
        if now.menu {
            f |= flags::OUR_MENU;
        }
        if frame_us > 0 {
            let t = self.typical_us;
            let us = frame_us as f64;
            if t > 0.0 && frame_us >= HITCH_US && us >= HITCH_TIMES * t {
                f |= flags::HITCH;
            } else {
                self.typical_us = if t > 0.0 { t + (us - t) * 0.05 } else { us };
            }
        }
        out.set(Col::Flags, f);
        // (The card by pass, the AMD engine's `MUD_SHADER_COSTS` columns:
        // only while `CMAC_CARD_TIMES` measured, the bench's `passes_ms`
        // counting the frames with a timed total.)
        if now.card[TIMED] > 0 {
            for (c, v) in cardpass::PASSES.iter().zip(now.card) {
                out.set(*c, v);
            }
            out.set(Col::CardTimedUs, now.card[TIMED]);
            out.set(Col::CardBetweenListsUs, now.card[BETWEEN]);
        }
    }
}

/// The reading before, the frames' filler and the last present's time.
struct State {
    filler: Filler,
    last: Option<Instant>,
    rec: FrameRec,
    /// The UI-only screens' rolling window (loading screens, the title's menus).
    ui: bb::schema::ui_only::Tracker,
    /// Our menu shown in this frame and the [`worst::BEFORE`] before it.
    menus: [bool; worst::BEFORE + 1],
    /// The frames that get a streaming event 897 (Phase 0).
    stream: storage::Picker,
}

use mudskipper_blackbox::detect::worst;

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// One of the title's frames reached the host's present (the frame meter,
/// beside the F2 recording's): its record; on a hitch frame the named waits
/// (781/782), on a game frame of 80 ms or more the worst frame (405). The
/// bench window (`MUD_BENCH_RUN`) looks first, black box or not, as its
/// log lines are read by the test scripts.
pub(crate) fn frame() {
    bench::tick();
    if !bb::running() {
        return;
    }
    let now = Instant::now();
    let raw = Raw::now();
    let named = crate::stall::take_named();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = s.get_or_insert_with(State::new);
    let frame_us = s.last.map_or(0, |l| now.duration_since(l).as_micros() as u64);
    s.last = Some(now);
    s.menus.rotate_right(1);
    s.menus[0] = raw.menu;
    let menu = s.menus.iter().any(|&m| m);
    bb::frame(s.record(&raw, frame_us));
    // (Lane bb3: the submission shape at the first present, event 860.)
    shape::presented();
    // (After the record, so the events carry its frame.)
    if let Some([waits, more]) = hitch_waits(&s.rec, &named) {
        let text = bb::intern(NAMED_WAITS);
        bb::event_with(bb::EventKind::StallWaits, 1, text, waits);
        bb::event_with(bb::EventKind::StallWaitsMore, 1, text, more);
    }
    if let Some((aux, p)) = worst_frame(&s.rec, menu) {
        bb::event_with(bb::EventKind::WorstFrame, aux, bb::StrId::NONE, p);
    }
    // (The learning plan's Phase 0, AMD only: the streaming at a hitch, a slow frame or a
    // control frame, event 897, from the take the hitch line noted at this present.)
    let typical = s.filler.typical_us();
    storage::at_frame(&mut s.stream, &s.rec, typical);
}

/// The text of this engine's `stall_waits` events (the detector tells them
/// from the AMD engine's by it).
pub(crate) const NAMED_WAITS: &str = "cmac named waits";

/// On a game frame flagged a hitch: the named waits that ended in it
/// (`crate::stall::take_named`) as events 781 and 782, the AMD engine's
/// numbers with this engine's groups. 781: per group of
/// [`crate::stall::NAMED_GROUPS`] (our line's card waits, the title's fence
/// waits, the line of flights, pipelines) `pack_u32x2(waits, µs)`. 782:
/// `given` `pack_u32x2(waits, the frame µs)`, `longest`
/// `pack_u32x2(the longest wait µs, its stall::Doing)`, `stalls`
/// `pack_u32x2(1, 1 if the named waits are a fifth of the frame or more)`,
/// `watch` `pack_u32x2(card µs, line work µs)`. Pure.
pub(crate) fn hitch_waits(rec: &FrameRec, named: &([[u64; 2]; 4], [u64; 2])) -> Option<[[u64; 4]; 2]> {
    let f = rec.get(Col::Flags);
    if f & flags::HITCH == 0 || f & flags::LOADING != 0 {
        return None;
    }
    let pack = bb::payload::pack_u32x2;
    let (groups, longest) = named;
    let frame_us = rec.get(Col::FrameUs);
    let n: u64 = groups.iter().map(|g| g[0]).sum();
    let us: u64 = groups.iter().map(|g| g[1]).sum();
    let waits = groups.map(|[n, us]| pack(n, us));
    let more = [
        pack(n, frame_us),
        pack(longest[0], longest[1]),
        pack(1, u64::from(us * 5 >= frame_us)),
        pack(rec.get(Col::CardUs), rec.get(Col::LineWorkUs)),
    ];
    Some([waits, more])
}

/// A game frame of [`worst::WORST_US`] or more: event 405's `aux` and
/// payload, as the AMD engine's `worstframe` sends it (ported from
/// Mudskipper's AMD engine). This engine has no count of new memory made
/// resident or of the menus' bytes sent (0), no present lateness: the gap
/// is the frame less our present path (submission, the lock, the swap
/// chain's call), and "held" our line's waits for the lock and the card.
/// Pure.
pub(crate) fn worst_frame(rec: &FrameRec, menu: bool) -> Option<(u16, [u64; 4])> {
    let frame_us = rec.get(Col::FrameUs);
    if rec.get(Col::Flags) & flags::LOADING != 0 || frame_us < worst::WORST_US {
        return None;
    }
    let ms = |us: u64| us as f64 / 1000.0;
    let ours = rec.get(Col::SubmitUs) + rec.get(Col::WaitLockUs) + rec.get(Col::PresentCallUs);
    let gap_us = frame_us.saturating_sub(ours);
    let held_us = rec.get(Col::WaitLockUs) + rec.get(Col::WaitFenceUs);
    let inputs = worst::Inputs {
        frame: ms(frame_us),
        card: ms(rec.get(Col::CardUs)),
        gap: ms(gap_us),
        held: ms(held_us),
        line: ms(rec.get(Col::LineWorkUs)),
        resident: 0.0,
        menu,
        pager: 0,
        compile: ms(rec.get(Col::CompileUs)),
        stall: 0.0,
    };
    let cause = worst::cause_of(&inputs);
    let pack = bb::payload::pack_u32x2;
    let aux = (u16::from(menu) * worst::AUX_MENU) | ((cause as u16) << 8);
    Some((aux, [pack(frame_us, rec.get(Col::CardUs)), pack(gap_us, held_us), pack(rec.get(Col::LineWorkUs), 0), pack(0, 0)]))
}

impl State {
    fn new() -> State {
        State {
            filler: Filler::default(),
            last: None,
            rec: FrameRec::ZERO,
            ui: bb::schema::ui_only::Tracker::default(),
            menus: [false; worst::BEFORE + 1],
            stream: storage::Picker::default(),
        }
    }

    /// The frame's record from its reading, flagged (for the black box).
    fn record(&mut self, raw: &Raw, frame_us: u64) -> &FrameRec {
        self.filler.fill(raw, frame_us, &mut self.rec);
        // (Loading screens and the title's UI-only screens flagged LOADING,
        // so the rates, lows and hitches count the game's frames only.)
        if self.ui.push(self.rec.get(Col::Draws), self.rec.get(Col::Dispatches)) {
            self.rec.set(Col::Flags, self.rec.get(Col::Flags) | flags::LOADING);
        }
        &self.rec
    }
}

/// F4 (`crate::overlay::record::mark`): a mark in the black box too, so its
/// marks line up with the recording's.
pub(crate) fn mark_f4() {
    bb::mark("F4", 1);
}

/// The stall watcher's report (`crate::stall::say`: no frame for seconds):
/// a `stall` event (event 9: the gap since the last frame record, the
/// threads named, class 1 = the watcher's) with its lines as the note, and
/// the session written out at once, as a hung run may never stop it.
pub(crate) fn stall(head: &str, lines: &[String]) {
    if !bb::running() {
        return;
    }
    let gap_us = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.last)
        .map_or(0, |l| l.elapsed().as_micros() as u64);
    let note = std::iter::once(head).chain(lines.iter().map(String::as_str)).collect::<Vec<_>>().join("\n");
    bb::event_note(bb::EventKind::Stall, bb::intern("stall watcher"), [gap_us, lines.len() as u64, 1, 0], &note);
    bb::flush();
}

/// `black box: session file …, N frames, M events, X MB …`.
fn status_line() -> Option<String> {
    let path = bb::session_path()?;
    let s = bb::stats().unwrap_or_default();
    Some(format!(
        "black box: session file {}, {} frames, {} events, {:.1} MB; put on the disk {} times (MUD_BB_SYNC), worst {:.1} ms, {} of 50 ms or more",
        path.display(),
        s.frames,
        s.events,
        s.bytes_written as f64 / f64::from(1u32 << 20),
        s.syncs,
        s.sync_max_us as f64 / 1000.0,
        s.syncs_slow
    ))
}

/// On `mud-bb` after each write: the RAM gauges; the status line once a minute.
fn tick(t: &bb::Tick<'_>) {
    shape::tick();
    crate::amd_speed::registry::online_tick(t.now_us); // sc-diagnostics-05: event 974 + line once a minute while timed
    // (The streaming's minute and ten-second events, 898/903/480, AMD only.)
    storage::tick(t.now_us);
    static SAID_AT: AtomicU64 = AtomicU64::new(0);
    if let Some((private, working)) = private_and_working() {
        RAM[0].store(private, Relaxed);
        RAM[1].store(working, Relaxed);
    }
    let minute = t.now_us / 60_000_000;
    if minute > SAID_AT.load(Relaxed) {
        SAID_AT.store(minute, Relaxed);
        if let Some(line) = status_line() {
            tracing::info!("{line}");
        }
    }
}

/// The process's private commit and working set, bytes.
fn private_and_working() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    (unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0)
        .then_some((c.PagefileUsage as u64, c.WorkingSetSize as u64))
}

/// The running program's size and write time: which build ran, cheaply.
fn exe_id() -> Option<String> {
    let m = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{} bytes, written {at}", m.len()))
}

/// The report of the previous run if it has none (its process was killed
/// before its stop wrote one), on a thread of its own at the lowest
/// priority, a minute after the start.
fn report_missing_later() {
    let _ = std::thread::Builder::new().name("mud-bb-report".into()).spawn(|| {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        // SAFETY: the calling thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) };
        std::thread::sleep(std::time::Duration::from_secs(60));
        let Some(dir) = bb::session_path().and_then(|p| p.parent().map(std::path::Path::to_path_buf)) else { return };
        match mudskipper_blackbox::report::write_missing(&dir, bb::session_name()) {
            Ok(Some(page)) => tracing::info!(path = %page.display(), "black box: the previous run's report (it ended without one) {}", page.display()),
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "black box: the previous run's report not written"),
        }
    });
}

/// The PC for the header: the card of the most memory (name, VRAM, driver),
/// the CPU, the RAM, Windows, the card's scheduling and the compositor.
fn pc() -> Vec<(String, String)> {
    let mut pc = Vec::new();
    if let Some((name, vram, driver)) = card() {
        pc.push(("gpu".to_owned(), name));
        pc.push(("vram_mb".to_owned(), (vram >> 20).to_string()));
        pc.push(("driver".to_owned(), driver));
    }
    pc.push(("cpu_name".to_owned(), crate::overlay::specs::cpu_name()));
    let (total, _) = crate::overlay::specs::ram_now();
    if total > 0 {
        pc.push(("ram_mb".to_owned(), (total >> 20).to_string()));
    }
    pc.push(("os".to_owned(), crate::overlay::specs::os_text()));
    pc.push(("hags".to_owned(), hags().map_or_else(|| "unknown".to_owned(), |on| if on { "on" } else { "off" }.to_owned())));
    pc.push(("dwm".to_owned(), dwm_text()));
    pc
}

/// Hardware-accelerated GPU scheduling (`HwSchMode` 2: on), if the system says.
fn hags() -> Option<bool> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide("SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers"), wide("HwSchMode"));
    let mut v = 0u32;
    let mut size = 4u32;
    // SAFETY: names that live across the call and a u32's room.
    let r = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut v).cast(), &mut size)
    };
    (r == 0).then_some(v == 2)
}

/// Whether the desktop compositor (`dwm.exe`) runs.
fn dwm_text() -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot of our own, walked with a sized entry and
    // closed before returning.
    let seen = unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return "unknown".to_owned();
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut seen = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case("dwm.exe") {
                seen = true;
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        seen
    };
    if seen { "dwm.exe running".to_owned() } else { "not seen".to_owned() }
}

/// 2026-12-27 (the next plan's risk-10 and lows-4): the driver stamp an offline verdict carries,
/// the same card and words as the black box header's `gpu` and `driver` (`pc`), asked without a
/// device: `<card>, driver <version>`, or `unknown`.
pub fn driver_stamp() -> String {
    card().map_or_else(|| "unknown".to_owned(), |(name, _, driver)| format!("{name}, driver {driver}"))
}

/// The card of the most memory, asked without a device: name, bytes of its
/// own memory, the user-mode driver's version.
fn card() -> Option<(String, u64, String)> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIDevice, IDXGIFactory4};
    use windows::core::Interface as _;
    // SAFETY: plain DXGI calls on a factory of our own.
    unsafe {
        let factory = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let (adapter, desc) = (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .filter_map(|a| a.GetDesc1().ok().map(|d| (a, d)))
            .filter(|(_, d)| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .max_by_key(|(_, d)| d.DedicatedVideoMemory)?;
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let umd = adapter.CheckInterfaceSupport(&IDXGIDevice::IID).ok();
        Some((
            String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned(),
            desc.DedicatedVideoMemory as u64,
            umd.map_or_else(|| "unknown".to_owned(), |v| crate::overlay::specs::driver_text(v as u64, desc.VendorId)),
        ))
    }
}

#[cfg(test)]
mod tests;

/// 2026-12-25 (the cut plan's stall fix): a speed switch's state in this run, as a meta
/// (`speed.<name>`: `on` or `off`), so a black box says which of the AMD defaults ran.
pub(crate) fn note_speed_switch(name: &str, on: bool) {
    bb::set_meta(&format!("speed.{name}"), if on { "on" } else { "off" });
}
