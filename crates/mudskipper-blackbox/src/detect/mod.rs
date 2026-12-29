//! Detectors (2026-12-18): pure functions over a session's frame records and
//! events that say what went wrong, why (with a confidence), when (frames and
//! event ids) and what to try next, as [`Verdict`]s.
//!
//! Two ways to run them, the same functions behind both:
//! - after the run: [`run_all`] over a whole [`Session`] (the report);
//! - while running: [`Online`] (install it with [`install_online`]) keeps the
//!   last [`ONLINE_WINDOW_US`] of frames and events plus the whole run's
//!   per-second [`history::Second`]s, runs every detector once a tick on the
//!   `mud-bb` thread and records each new verdict as a
//!   [`EventKind::Verdict`] event (deduplicated by [`Verdict::key`]).
//!
//! A detector is `fn(&View) -> Vec<Verdict>`. To add one: write it in its own
//! module here, declare the module below and append a [`Detector`] to
//! [`DETECTORS`] with an unused id (ranges below).

use crate::read::Session;
use crate::schema::{EventKind, EventRec, FrameRec, StrId};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

pub mod history;
pub mod memory;
pub mod stall;
// Part D2 (hitch, texture, compile).
pub mod compile;
pub mod hitch;
pub mod texture;
// Data-format slots left null while they waited (2026-12-18).
pub mod data_stand;
// Image anomalies on the presented picture's thumbnails (2026-12-18).
pub mod image;
// The report's verdicts merged and ranked (2026-12-18).
pub mod rank;
// Stale GPU-written data read through another host copy (2026-12-18).
pub mod early;
// The card lost, with the device-removed data's unfinished program (2026-12-18).
pub mod device_lost;
// Lane rw-stuckslot: textures found changed and never uploaded again (2026-12-20).
pub mod found_fate;
// Per-draw descriptor slots rewritten under a pending list (2026-12-18).
pub mod slot_rewritten;
// Two frames' work in one present (schema 3, 2026-12-18).
pub mod batch;
// Ray tracing's stand-ins and skips (schema 3, 2026-12-18).
pub mod rt;
// The cars / stale data lane: black blocks against stale car reads, forwards by holder (Stage 2, 2026-12-18).
pub mod cars;
// Lane cars-2b: long stand-ins by kind and cause (2026-12-18).
pub mod cars_hold;
// Lane cars-2d: what loose windows cost the landing (2026-12-18).
pub mod cars_window;
// The holes of the blocks of textures and the memory lane's reclaim (stage 4a P1, 2026-12-18).
pub mod mem_reclaim;
// RT structure memory over live structures (memory lane 4a P3, 2026-12-18).
pub mod mem_slab;
// Hot windows of title memory on the bus (stage 4a P2, 2026-12-18).
pub mod mem_windows;
// The card's memory beyond textures and targets split at the peak (lane mem-4a4, 2026-12-18).
pub mod mem_rest;
// The blocks of textures by the second, what pins them (lane mem-4a5, 2026-12-19).
pub mod mem_blocks;
// Windows' memory held for nothing, recycle and pack (lane mem-4a6, 2026-12-19).
pub mod mem_win_waste;
// Hitches with windows moved to the PC's memory and budget falls (lane mem-4a7, 2026-12-19).
pub mod mem_moves;
// Hot windows sent to the bus while cold copies stayed; the residency order (rewrite Phase G1, 2026-12-19).
pub mod mem_order;
// The RT accuracy lane: the distant shadow probe, the GI facing counts (2026-12-18).
pub mod rtacc;
// The speed lane: the line's waits at presents, the card by family (stage 8, lane speed-8a, 2026-12-18).
pub mod speed;
// Lane speed-8c: dead top levels, pipelines made in the world (2026-12-18).
pub mod speed_8c;
// Lane speed-8d: state lists not made, moves at the end of the list before (2026-12-19).
pub mod speed_8d;
// Lane speed-8f: the game's barrier lists at the end of the list before (2026-12-19).
pub mod speed_8f;
pub mod idle_gaps;
// Lane cpu-line (2026-12-19): the line's preparing by part, MUD_LINE_POOL.
pub mod line_parts;
// Lane drains (2026-12-19): the line's hold for more parts, MUD_JOIN_HOLD.
pub mod join_hold;
/// Lane rw-threads: the line's work spread over threads (events 360-361).
pub mod line_threads;
/// Lane s3-line (2026-12-21): the line's spreads on more kept threads, the lists' closes beside it (events 475-476).
pub mod s3_line;
// Rewrite Phase E steps S3 and S5 (2026-12-20): one barrier batch per boundary, the fed hold.
pub mod phase_e;
// Lane rw-gaps (2026-12-20): the card's time between lists by boundary, host RT's whole buffers.
pub mod boundaries;
// Rewrite Phase A (steps A7-A9, 2026-12-19): the measuring's own cost, the line by range, fence latency, heap high water.
pub mod measure;
// Plan G1 (2026-12-19): switches whose `off` reading changed (event 250).
pub mod switch_meaning;
// The CPU lane (stage 7, cpu-7a, 2026-12-18): the present's wait, the line's split, batches by presents.
pub mod cpu;
/// The CPU lane's second part (stage 7, lane cpu-7b): MUD_PREPARE_SLIM, the refreshes ahead.
pub mod cpu_7b;
/// The CPU lane's third part (stage 7, lane cpu-7c): the title-late hitches that were our translators, batches against the card.
pub mod cpu_7c;
/// The CPU lane's fourth part (stage 7, lane cpu-7d): heavy lists on the fast cores before their submit.
pub mod cpu_7d;
// The RAM by owner at its peak (lane ram-4b, 2026-12-18).
pub mod ram_owners;
// Lane tex-late: black blocks against textures found changed while reads land (2026-12-18).
pub mod tex_late;
// Lane vis-d2: RT structures replaced while the card may still walk them (2026-12-19).
pub mod rt_replaced;
// Lane rt-d5: black shade, near-black share of the pictures by the second (2026-12-19).
pub mod rt_shade;
// Ray tracing as the sole path: its test switches and skip safeties (lane rtsole-6, 2026-12-18).
pub mod rtsole;
// The windows over the texture pool against the card texture copies (plan Phase G item 2 census, 2026-12-19).
pub mod mem_census;
// Host RT's positions' limit and work cap (plan Phase G item 5, 2026-12-19).
pub mod mem_rt_pools;
// The blocks of textures by lifetime (plan Phase G item 3, 2026-12-19).
pub mod mem_lifetimes;
// The RAM copies of streamed texture pages let go (plan Phase G item 4, 2026-12-19).
pub mod mem_ram_release;
// Copies' CPU sides in blocks; the old copies' pass on its own cadence (rewrite small gains 3, 2026-12-20).
pub mod small_gains3;
pub mod small_gains5;
pub mod card_rest;
// New memory by owner; read backs and the overlay's uploads kept (lane rw-paging, 2026-12-20).
pub mod paging;
// MakeResident on the frame's threads against hitches; thrash (lane rw-resident, 2026-12-20).
pub mod residency;
// Our threads crowding the title's job workers off the fast cores; processor time by kind (lane rw-cores, 2026-12-20).
pub mod crowding;
// The hitches by cause; the card memory's hard ceiling (lane rw-late, 2026-12-20).
pub mod late;
// The write journal's cold blocks against the stale textures (lane rw-coldon, 2026-12-20).
pub mod cold_blocks;
// The pager's changes on the game's threads against ours (lane rw-pager, 2026-12-20).
pub mod pager_threads;
// The blocks of textures packed by copies on the card (lane rw-pack, 2026-12-20).
pub mod pack;
// The churn of the blocks of textures and its fixes (lane rw-churn, 2026-12-20).
pub mod churn;
// Lane s3-stream: the game's streaming bursts and the lows; the decoded-reads cache; the card cache's looks (2026-12-21).
pub mod stream;
// The learning plan's Phase 0 (2026-12-23): streaming at hitches, slow and control frames (events 897, 903).
pub mod stream_hitch;
// The RT slabs' press and the card cache under the hard ceiling (lane rw-slab, 2026-12-20).
pub mod slab_ceil;
// Our CPU cost per draw: the targets left in their states (lane rw-drawcpu, 2026-12-20).
pub mod drawcpu;
// Windows into blocks before buffers of their own (lane rw-loose, 2026-12-21).
pub mod window_loose;
// The draw stream our lists give the card: the same pipeline set again (lane rw-draws, 2026-12-21).
pub mod draw_stream;
// Memory spent to save work on the big card and the PC with RAM to spare (lane rw-big, 2026-12-21).
pub mod big;
// The hitches of our own line: the present's order mark and the waits for the send stage (lane rw-lows-line, 2026-12-21).
pub mod line_marks;
// Lane rw-title (2026-12-21): the title's wakes, its threads ready after their sets (event 390, MUD_TITLE_BOOST).
pub mod title_wakes;
// The async compute survey: room beside the lighting families' runs (lane rw-async, 2026-12-21).
pub mod async_room;
// Host ray tracing's steady cost: top levels built again exactly as they stand (lane rw-rtcost, 2026-12-21).
pub mod rt_cost;
// Lane m-card (2026-12-22): the card outside the title's lists by cause, the timestamp slabs' memory.
pub mod card_outside;
// Lane rw-lows-card (2026-12-21): the card's spikes, their passes, our menus' pictures.
pub mod card_spikes;
// Lane s3-pair (2026-12-21): two of the title's frames in one of ours, MUD_PAIR_FEED.
pub mod pairs;
// Lane rw-lows-worst (2026-12-21): the worst frames and the menus' pictures.
pub mod worst;
// The early present's flip-rule guard kept at our line (lane rw-early, 2026-12-21).
pub mod early_gate;
// The card's memory against its budget: the budget hold and the budget's knee (lane rw-vram, 2026-12-21).
pub mod vram_hold;
// The line's waits on the translators, MUD_LINE_LIFT (lane rw-lines2, 2026-12-21).
pub mod line_lift;
pub mod mesh_runs;
// What grows over a drive: the late minutes against the first at like draws (lane rw-late2, 2026-12-21).
pub mod late_growth;
// The guards' lock under streaming (lows team, lane rw-guardlock, 2026-12-21).
pub mod guard_lock;
pub mod rt_counts;
// Windows through the bus: their refreshes early and late (lane rw-winref, 2026-12-21).
pub mod window_refresh;
// Host ray tracing's card memory split (lane rw-vram2, 2026-12-21).
pub mod vram_bin;
// Who holds host ray tracing's slab leases of structures gone (lane s3-rtlease, 2026-12-21).
pub mod rt_lease;
// Lane m-mem (2026-12-22): the memory watch (events 570-573).
pub mod memwatch;
// Lane m-rt (2026-12-22): RT builder calls on the title's threads by part, slow calls, lease ages, the bin by class.
pub mod rt_calls;
pub mod rt_made;
// RT whole buffers in heaps that stay and the prebuild memo (lane r-rtheap, 2026-12-22).
pub mod rt_heap;
pub mod title_crit;
// Lane m-line (2026-12-22): the line's waits named, spike frames split, card cache looks by thread and probes, refreshes by phase.
pub mod m_line;
/// Lane fx-line (2026-12-22): the line's budget and the early preparing (events 567, 568).
pub mod line_budget;
// Our menu's frames apart; the run's conditions (lane m-report, 2026-12-22).
pub mod conditions;
// The run's scene conditions; whether two runs compare (lane fx-report, 2026-12-22, design C12 B1).
pub mod scene;
pub mod menu;
// Three correctness fixes: packed index lengths, the disk shader cache, the title's range allocator (lane b-fix2, 2026-12-22).
pub mod fix2;
pub mod titleguard;
// Four ports: the sampler census, the 16-bit depth bias, device-removed data, the out-of-memory give-back (lane
// r-gpu, 2026-12-22).
pub mod rgpu;
// MUD_FINALS_TAKE, finals remaps, probe P0 (window refresh split) and A0 (command allocators) (lane r-finals, 2026-12-22).
pub mod finals_probe;
pub mod gate;
// The fed graphics heap's v0.8.1 form: lock-free announcements, batching, the in-flight wait, the check (lane r-feed, 2026-12-22).
pub mod feed;
/// Lane D08-A (swarm 6, 2026-12-22): the title CPU trio and the RT phase raise (events 686-689).
pub mod cpu_defaults;
// Small allocation churn counted and linked to the card's spikes (lane fx-fix2, design F3's measurement, 2026-12-22).
pub mod alloc_churn;
// The frame cap's sleeps: late wakes against the wanted sleep (lane b-fix1, 2026-12-22).
pub mod frame_wakes;
pub mod ram_aim;
// Measurements: the build stamp, the RT picture state, texture detail, the pager's mip hand-outs (lane r-tools, 2026-12-22).
pub mod rtools;
// The title's long-session guards, the water order probe and the rain fixes (lane r-guard, 2026-12-22).
pub mod guards;
// Which FSR version ran, the versions refused and the fallback, upscalings dispatched, failed and skipped (lane r-fsr, 2026-12-22).
pub mod upscaler;
// Lane d09-route (plan v3 Phase 2): the city route's split, slow frames by place, validity (events 690-693).
pub mod route;
// The mouse port: the direct camera, the raw input thread, look counters, drops and the input poll (lane D01, 2026-12-22).
pub mod mouse;
// The keyboard layer's counters (strip, side buttons, extra actions) and controls.ini's reloads and imports (lane d02-input, 2026-12-22).
pub mod input_feel;
// The jitter fed to the upscaler: stuck, its query path, its sequence (lane jitter, swarm 6 D03, 2026-12-22).
pub mod jitter;
// D04 lows toolkit (2026-12-22): slow frames over 18.2/20.0 ms labelled by class, the lows by class, captures, streaks.
pub mod slow;
// Promoted root bindings' health and the root order (lane P4-root-c, design D05, 2026-12-22).
pub mod rootbind;
// The title's texture layouts passed through, MUD_TITLE_LAYOUTS (lane p4-lay-l3, D06 L3, 2026-12-22).
pub mod layouts;
// Title barriers holding the argument fetch counted as the in-place wait (swarm-6 D07, 2026-12-22).
pub mod place_title;
// Memory and streaming against the slow frames, the gate of D11 Stage B (lane p4-mem, swarm 6 D11, 2026-12-22).
pub mod mem_stream;
// Swarm 6 D10 (2026-12-22): the Phase 5 visual options, asked against running, the RT tune, heap headroom, the pool raise, live costs.
pub mod visopts;
// The heap buffer-view pass and our line's waits for it at the lists' turns, MUD_ASIDE_HEAP (lane line-aside, 2026-12-22).
pub mod heap_pass;
// Lane gpu-clocks (2026-12-22): the card's clocks in the first 30 s in the world against later and the max (event 703).
pub mod card_clocks;
// Lane rt-commit (2026-12-22): the structure memory's tile mappings against the card's in-hand idle, MUD_RT_COMMIT_WHOLE.
pub mod rt_commit;
// Lane name-stalls (2026-12-22): the card's stalls named by the drawing queue's waits; the asking's waits and their holders.
pub mod stalls;
// Lane start-loss (2026-12-22): host ray tracing's builder setup, the startup card loss's window, the present fallback (events 760-763).
pub mod start_loss;
// Lane gdfgcam (2026-12-22): frame generation's camera from the velocity pass in the CMAC engine (event 850).
pub mod fg_camera;
// Lane bb3 (2026-12-22): the CMAC engine's submission shape and counts; a lost card's live suspects (events 860, 861).
pub mod submit_shape;
pub mod gdfg_side;
// Lane lightzones (2026-12-23): a render phase's card time by program (event 890, CMAC_CARD_TIMES).
pub mod phase_programs;
// Lane rtstate (2026-12-23): render-target state of post and water reads (events 895, 896, CMAC_RT_STATE_LOG).
pub mod rt_state;
// The learning plan's C2 (2026-12-23): the CMAC engine's automatic group-memory trim (event 865).
pub mod lds_auto_trim;
// The learning plan's B3/B4 and the pixel tuning (§5b, 2026-12-23): shadow checks and timing duels (867, 878-880).
pub mod tuning;
// The learning plan's A1 (2026-12-23): the learning library's size, hit rate, upkeep and resets (898, 901, 905).
pub mod library;
// The learning plan's A3/A4 (2026-12-23): the area map (899) and the loading ahead's verdicts (900-906).
pub mod area_map;
// Lane idle-host (2026-12-23): copy-queue waits' bad state and Present blocks (events 920, 921).
pub mod copy_waits;
// Lane idle-timing (2026-12-23): the title's host lists a frame, barrier-only runs, extra lists (event 905).
pub mod host_lists;
// Lane idle-barriers (2026-12-23): the CMAC engine's own barriers, every build (events 930-932);
// lane idle2-rtbar (2026-12-23): ray-tracing joins and barrier runs, AMD cards (events 950-952).
pub mod our_barriers;
// Lane idle2-copy (2026-12-23): the copy boundary, its tail, latency, places, copies back, budgets (events 940-944).
pub mod copy_boundary;
// Lane idle2-pacing (2026-12-23): in-play scoping, Anti-Lag 2 update time, hitch frames' preparing (events 955, 956).
pub mod pacing;
// Cut plan T7 (2026-12-25): the hand-offs between the host queues by reason (event 959, CMAC_CARD_TIMES).
pub mod queue_handoffs;
// Cut plan G-K4 / X10 (2026-12-25): the phase-78 builds on the second host queue (event 979).
pub mod rt_build_queue;
// Cut plan X6 (2026-12-25): promoted constant views by program on AMD, and their reads past a view (event 981).
pub mod amd_promote_cbvs;
// Cut plan X8 / P11-K10 (2026-12-25): the register-lean AMD replacement builds taken by hash (event 984).
pub mod amd_lean_replace;
// The next plan's c11 (2026-12-27): the compiler guard's hangs, crashes, left-out pipelines and their drops (event 991).
pub mod pipeline_guard;
// The AMD speed plan (2026-12-26, hook pass): its lanes' kinds by lane, and its Stage C stop signs (events 704-978).
pub mod speed_plan;
// Mud-Vision (2026-12-29): the CMAC engine's AMD-only frame generator (events 1002-1020, `CMAC_AMD_MUDVISION`).
pub mod mudvision;

use history::{History, Second};

/// One detector in the registry.
#[derive(Clone, Copy)]
pub struct Detector {
    /// Stored in the Verdict event's `detector` field; never reused.
    pub id: u16,
    /// Snake-case name, in reports.
    pub name: &'static str,
    pub run: fn(&View<'_>) -> Vec<Verdict>,
}

/// Every detector, run in this order. Id ranges: memory 1-9, stall 10-19,
/// hitch 20-29 (multi-frame batches 21), texture 30-39, compile 40-49, image 50-59,
/// stale GPU data 60-69, the card lost 70-79, RT stand-ins and skips 80-89,
/// RT accuracy 90-99, the CPU lane 100-109; swarm 6 D11's memory and
/// streaming 580-589; the card's clocks 590.
///
/// Retired with Mudskipper's own AMD engine and its shader translator
/// (2026-12-22; never reuse the ids): 208 `shader_lean`, 215 `shader_guards`,
/// 235 `shader_uses`, 361 `phi_table`, 390 `join_tree`, 471 `class_short`,
/// 486-488 `xlate_*`. Their events were the AMD translator's alone; the
/// event kinds stay in the schema so older session files still read.
pub const DETECTORS: &[Detector] = &[
    Detector { id: 1, name: "vram_collapse", run: memory::vram_collapse },
    Detector { id: 2, name: "memory_targets", run: memory::targets },
    // The holes not given back; the memory lane's reclaim (stage 4a P1, 2026-12-18).
    Detector { id: 3, name: "holes_not_returned", run: mem_reclaim::holes_not_returned },
    // RT structure memory over live structures (memory lane 4a P3, 2026-12-18).
    Detector { id: 7, name: "rt_slab_ratio", run: mem_slab::slab_ratio },
    // Hot windows on the bus (memory range; stage 4a P2, 2026-12-18).
    Detector { id: 8, name: "hot_windows_on_bus", run: mem_windows::hot_windows_on_bus },
    // RT structures replaced while the card may walk them (lane vis-d2, 2026-12-19).
    Detector { id: 11, name: "rt_replaced_held", run: rt_replaced::replaced },
    // The rest split (lane mem-4a4, 2026-12-18).
    Detector { id: 4, name: "vram_rest_split", run: mem_rest::rest_split },
    // The blocks of textures by the second (lane mem-4a5, 2026-12-19).
    Detector { id: 5, name: "blocks_per_second", run: mem_blocks::blocks_per_second },
    // Windows' memory held for nothing (lane mem-4a6, 2026-12-19).
    Detector { id: 6, name: "windows_waste", run: mem_win_waste::windows_waste },
    // Hitches with windows moved to the PC's memory (lane mem-4a7, 2026-12-19).
    Detector { id: 12, name: "window_moves_hitch", run: mem_moves::window_moves_hitch },
    // Hot windows sent to the bus while cold copies stayed; the residency order (rewrite Phase G1, 2026-12-19).
    Detector { id: 13, name: "cold_kept_hot_out", run: mem_order::cold_kept_hot_out },
    // The RAM by owner at its peak (lane ram-4b, 2026-12-18).
    Detector { id: 9, name: "ram_by_owner", run: ram_owners::ram_by_owner },
    Detector { id: 10, name: "process_stall", run: stall::process_stall },
    Detector { id: 20, name: "hitch_cause", run: hitch::hitches },
    Detector { id: 21, name: "multi_frame_batch", run: batch::multi_frame_batch },
    Detector { id: 30, name: "half_written_upload", run: texture::half_written },
    Detector { id: 31, name: "stale_texture", run: texture::stale },
    Detector { id: 32, name: "stand_in_long", run: texture::stand_ins },
    Detector { id: 33, name: "data_null", run: data_stand::data_nulls },
    Detector { id: 34, name: "slot_rewritten", run: slot_rewritten::slot_rewritten },
    Detector { id: 40, name: "compile_stall", run: compile::compile_stalls },
    Detector { id: 50, name: "image_anomaly", run: image::anomalies },
    // GPU data read before it was there 60-69 (2026-12-18).
    Detector { id: 60, name: "stale_gpu_data", run: early::stale_reads },
    // The cars / stale data lane (Stage 2, 2026-12-18).
    Detector { id: 61, name: "car_stale_black", run: cars::black_blocks_vs_stale_reads },
    Detector { id: 62, name: "shared_forwards", run: cars::forwards },
    // Lane cars-2d: loose windows read back at landing (2026-12-18).
    Detector { id: 63, name: "window_landing_cost", run: cars_window::landing_cost },
    // The card lost 70-79 (2026-12-18).
    Detector { id: 70, name: "device_lost", run: device_lost::device_lost },
    // Lane rw-devlost (2026-12-20): what the submissions in the air carried at a lost card, the ray-tracing start (event 275).
    Detector { id: 170, name: "device_lost_flights", run: device_lost::device_lost_flights },
    // Lane rw-coldon (2026-12-20): stale textures against the write journal's cold blocks (event 280, MUD_ASK_COLD).
    Detector { id: 175, name: "cold_blocks", run: cold_blocks::cold_blocks },
    // Lane rw-stuckslot (2026-12-20): a texture found changed again and again and never uploaded again (events 285, 286).
    Detector { id: 180, name: "found_never_acted", run: found_fate::never_acted },
    // Lane rw-stalegpu (2026-12-20): stale reads by the host copies written and read (events 290, 291; MUD_PLACED_MOVES).
    Detector { id: 185, name: "stale_gpu_resource", run: early::stale_resources },
    // Lane rw-stuck2 (2026-12-20): finds against a whole-upload record a part upload outlived (event 300).
    Detector { id: 195, name: "found_stale_record", run: found_fate::stale_record },
    // Ray tracing's stand-ins and skips 80-89 (schema 3, 2026-12-18).
    Detector { id: 80, name: "rt_stand_in_with_rt", run: rt::stand_in_with_rt },
    Detector { id: 81, name: "rt_skips", run: rt::skips },
    // RT test switches and skip safeties set (lane rtsole-6, plan stage 6, 2026-12-18).
    Detector { id: 82, name: "rt_test_switches", run: rtsole::test_switches },
    // The RT accuracy lane 90-99 (2026-12-18).
    Detector { id: 90, name: "rtacc_distant_probe", run: rtacc::distant_probe },
    Detector { id: 91, name: "rtacc_gi_facing", run: rtacc::gi_facing },
    // The speed lane (stage 8, lane speed-8a, 2026-12-18).
    Detector { id: 23, name: "present_waits", run: speed::present_waits },
    Detector { id: 24, name: "card_by_family", run: speed::card_by_family },
    // The CPU lane 100-109 (stage 7, cpu-7a, 2026-12-18).
    Detector { id: 100, name: "present_wait", run: cpu::present_wait },
    Detector { id: 101, name: "line_split", run: cpu::line_split },
    Detector { id: 102, name: "batch_presents", run: cpu::batch_presents },
    // The CPU lane, cpu-7b (2026-12-18).
    Detector { id: 103, name: "prepare_slim", run: cpu_7b::prepare_slim },
    Detector { id: 104, name: "refresh_ahead", run: cpu_7b::refresh_ahead },
    // The CPU lane, cpu-7c (2026-12-19).
    Detector { id: 105, name: "title_wait_split", run: cpu_7c::title_wait_split },
    Detector { id: 106, name: "batch_card", run: cpu_7c::batch_card },
    Detector { id: 107, name: "line_long_jobs", run: cpu_7c::line_long_jobs },
    // The CPU lane, cpu-7d (2026-12-19).
    Detector { id: 109, name: "heavy_fast", run: cpu_7d::heavy_fast },
    // Lane rtacc-5c (2026-12-18): the GI self-hit probe, distant rays with no length.
    Detector { id: 92, name: "rtacc_gi_selfhit", run: rtacc::gi_selfhit },
    Detector { id: 93, name: "rtacc_distant_no_length", run: rtacc::distant_no_length },
    // Lane rtacc-5d (2026-12-19): the RT build and its two confirmed fixes.
    Detector { id: 94, name: "rtacc_rt_build", run: rtacc::rt_build },
    // Lane rt-d5 (2026-12-19): black shade against the memory actions and the RT build.
    Detector { id: 95, name: "rt_black_shade", run: rt_shade::black_shade },
    // Lane speed-8c (2026-12-18): dead top levels, pipelines made in the world.
    Detector { id: 25, name: "rt_dead_tops", run: speed_8c::dead_tops },
    Detector { id: 26, name: "pipelines_in_world", run: speed_8c::pipelines_in_world },
    // Lane speed-8d (2026-12-19): MUD_TAIL_MOVES, state lists not made against the line's closes.
    Detector { id: 108, name: "tail_moves", run: speed_8d::tail_moves },
    // Lane speed-8f (2026-12-19): MUD_TAIL_BARRIERS, barrier lists not sent against the fallbacks.
    Detector { id: 110, name: "tail_barriers", run: speed_8f::tail_barriers },
    Detector { id: 111, name: "tail_preludes", run: speed_8f::tail_preludes },
    // Lane idle-gaps (2026-12-19): new allocations (the paging waits), MUD_UPLOAD_POOL.
    Detector { id: 120, name: "new_memory", run: idle_gaps::new_memory },
    Detector { id: 121, name: "upload_pool", run: idle_gaps::upload_pool },
    Detector { id: 122, name: "card_held", run: idle_gaps::card_held },
    // Rewrite Phase E (2026-12-20): a host list's own small buffers kept (S1, event 236, MUD_SMALL_POOL).
    Detector { id: 123, name: "small_pool", run: idle_gaps::small_pool },
    // Rewrite Phase E (2026-12-20): the copy queues' waits held for the next call (S2, event 237, MUD_WAIT_IF_NEEDED).
    Detector { id: 124, name: "wait_if_needed", run: idle_gaps::wait_if_needed },
    // Lane cpu-line (2026-12-19): the line's preparing by part (event 240), MUD_LINE_POOL.
    Detector { id: 130, name: "line_parts", run: line_parts::line_parts },
    // Lane drains (2026-12-19): the line's hold for more parts (event 245), MUD_JOIN_HOLD.
    Detector { id: 135, name: "join_hold", run: join_hold::join_hold },
    // Rewrite step A7 (2026-12-19): the card timing level and its own cost (event 234).
    Detector { id: 136, name: "card_timing", run: measure::card_timing },
    // Rewrite step A8 (2026-12-19): the write watch and refreshes by range (event 246, MUD_WATCH_RANGES).
    Detector { id: 137, name: "watch_ranges", run: measure::watch_ranges },
    // Plan W2, lane rw-writewatch (2026-12-20): the line's write-watch asking by part and the one round's check (event 266, MUD_ASK_ROUND).
    Detector { id: 163, name: "ask_round", run: measure::ask_round },
    // Lane rw-preask (2026-12-20): the line's part before its asking by piece and the check of the folds at the lists' close (event 267, MUD_FOLD_AT_CLOSE).
    Detector { id: 164, name: "pre_ask", run: measure::pre_ask },
    // Rewrite step A9 (2026-12-19): completion seen to the game's fences set; the view heap's high water (event 247).
    Detector { id: 138, name: "fence_told", run: measure::fence_told },
    Detector { id: 139, name: "heap_high_water", run: measure::heap_high_water },
    // Plan G1 (2026-12-19): switches read as off since the fix that read as on before (event 250).
    Detector { id: 140, name: "switch_meaning", run: switch_meaning::switch_meaning },
    // Rewrite plan item Q6 (2026-12-19): the game's barriers wider than it asked (event 252, MUD_BARRIER_WIDENED).
    Detector { id: 142, name: "barrier_widened", run: measure::barrier_widened },
    // Rewrite plan item Q3 (2026-12-19): our buffers on enhanced barriers (event 253, MUD_BUFFER_ENHANCED).
    Detector { id: 143, name: "buffer_barriers", run: measure::buffer_barriers },
    // Copies at their place between buffer barriers (event 254, MUD_PLACED_BARRIERS).
    Detector { id: 144, name: "placed_barriers", run: measure::placed_barriers },
    // Lane tex-late (2026-12-18): textures uploaded while reads were still landing.
    Detector { id: 35, name: "tex_midfill_black", run: tex_late::midfill_black },
    // Plan Phase G item 2 (2026-12-19): windows over the texture pool that duplicate card texture copies (event 155, MUD_WINDOW_CENSUS).
    Detector { id: 146, name: "window_duplicates", run: mem_census::window_duplicates },
    // Plan Phase G item 5 (2026-12-19): the RT positions' limit and work cap (events 156, 157).
    Detector { id: 147, name: "rt_pools", run: mem_rt_pools::rt_pools },
    // Plan Phase G item 3 (2026-12-19): the blocks of textures by lifetime and their holes (event 148, MUD_POOL_LIFETIMES).
    Detector { id: 148, name: "pool_lifetimes", run: mem_lifetimes::pool_lifetimes },
    // Plan Phase G item 4 (2026-12-19): RAM copies of streamed texture pages let go, and what filled them again (event 149, MUD_TEX_RAM_RELEASE).
    Detector { id: 149, name: "tex_ram_release", run: mem_ram_release::tex_ram_release },
    // Rewrite step S3 (2026-12-20): one barrier batch per boundary (event 258, MUD_ONE_BATCH).
    Detector { id: 152, name: "one_batch", run: phase_e::one_batch },
    // Rewrite step S5 (2026-12-20): the fed hold, calls a frame and the card's starvation (event 259, MUD_JOIN_HOLD_FED).
    Detector { id: 153, name: "hold_fed", run: phase_e::hold_fed },
    // Rewrite small gains 3 (2026-12-20): copies' CPU sides in blocks (event 238, MUD_CPU_SIDE_BLOCKS);
    // the old copies' pass on its own cadence (event 239, MUD_UNPIN_QUICK).
    Detector { id: 155, name: "cpu_side_blocks", run: small_gains3::cpu_side_blocks },
    Detector { id: 156, name: "unpin_cadence", run: small_gains3::unpin_cadence },
    // Rewrite step S4 (2026-12-20): the compares by what read their twins before the next compare (event 262).
    Detector { id: 160, name: "compare_need", run: phase_e::compare_need },
    // Lane rw-gaps (2026-12-20): the gaps between lists by boundary (event 270); host RT's whole buffers made and recycled (event 271, MUD_RT_RECYCLE).
    Detector { id: 166, name: "list_boundaries", run: boundaries::list_boundaries },
    Detector { id: 167, name: "rt_recycle", run: boundaries::rt_recycle },
    // (Rewrite small gains 5, 2026-12-20.)
    Detector { id: 190, name: "readbacks_merged", run: small_gains5::readbacks_merged },
    Detector { id: 191, name: "stamp_slabs", run: small_gains5::stamp_slabs },
    Detector { id: 192, name: "fold_clone", run: small_gains5::fold_clone },
    Detector { id: 193, name: "join_ahead", run: small_gains5::join_ahead },
    Detector { id: 194, name: "ab_picks", run: small_gains5::ab_picks },
    // Lane rw-cardrest (2026-12-20): the card's rest and ours by part (events 305, 306).
    Detector { id: 200, name: "card_rest_split", run: card_rest::card_rest_split },
    // Lane rw-paging (2026-12-20): new memory by owner (event 308); read backs and the overlay's uploads kept (event 307).
    Detector { id: 201, name: "new_memory_owners", run: paging::new_memory_owners },
    Detector { id: 202, name: "paging_kept", run: paging::paging_kept },
    // Lane rw-resident (2026-12-20): hitches from MakeResident, and thrash (events 309, 310).
    Detector { id: 203, name: "residency_hitches", run: residency::residency_hitches },
    // Lane rw-late (2026-12-20): the hitches by cause (event 313); the hard ceiling of the card's memory (event 314).
    Detector { id: 206, name: "hitch_causes", run: late::hitch_causes },
    Detector { id: 207, name: "vram_ceiling", run: late::vram_ceiling },
    // Lane rw-gaps2 (2026-12-20): the gaps before the game's lists by what opens them (event 311), lists sent empty (event 312).
    Detector { id: 204, name: "list_gap_opens", run: boundaries::list_gap_opens },
    Detector { id: 205, name: "sent_empty", run: boundaries::sent_empty },
    // Lane rw-pager (2026-12-20): the pager's changes on the game's threads against ours (event 316).
    Detector { id: 209, name: "pager_threads", run: pager_threads::pager_threads },
    // Lane rw-cores (2026-12-20): the title late while ours crowd the fast cores (events 318-320); processor time by kind.
    Detector { id: 210, name: "cpu_crowding", run: crowding::cpu_crowding },
    Detector { id: 211, name: "cpu_kinds", run: crowding::cpu_kinds },
    // Lane rw-pack (2026-12-20): the blocks of textures packed by copies on the card (event 321, MUD_POOL_COMPACT).
    Detector { id: 212, name: "pool_compact", run: pack::pool_compact },
    Detector { id: 213, name: "pool_pinners", run: pack::pool_pinners },
    // Lane rw-churn (2026-12-20): the churn of the blocks of textures (event 330) and its fixes (event 331).
    Detector { id: 220, name: "texture_churn", run: churn::texture_churn },
    Detector { id: 221, name: "churn_fixes", run: churn::churn_fixes },
    // Lane rw-threads (2026-12-20): the kept threads at the line's flushes (event 360, MUD_FLUSH_PREWAKE); the present's order mark (event 361).
    Detector { id: 250, name: "flush_wake", run: line_threads::flush_wake },
    Detector { id: 251, name: "present_mark", run: line_threads::present_mark },
    // Lane rw-slab (2026-12-20): the RT slabs' press (event 365) and the card cache (event 366) under the hard ceiling.
    Detector { id: 255, name: "rt_slab_ceil", run: slab_ceil::rt_slab_ceil },
    Detector { id: 256, name: "card_cache_ceil", run: slab_ceil::card_cache_ceil },
    // Step 2, lane rw-ask (2026-12-20): the write watch's resets and the pages found again within a frame (event 355, MUD_ASK_REST).
    Detector { id: 245, name: "ask_rest", run: measure::ask_rest },
    // Lane rw-drawcpu (2026-12-20): draws' targets left in their states (event 350, MUD_TARGET_MEMO).
    Detector { id: 240, name: "target_memo", run: drawcpu::target_memo },
    // Lane rw-loose (2026-12-21): windows into blocks before buffers of their own (event 370).
    Detector { id: 260, name: "window_blocks_first", run: window_loose::window_blocks_first },
    // Lane rw-draws (2026-12-21): pipeline changes to a pipeline made the same (event 380, MUD_PSO_SAME_SKIP).
    Detector { id: 270, name: "pso_same", run: draw_stream::pso_same },
    // Lane rw-big (2026-12-21): the card cache sized from the budget (event 385), the big RT bin (event 386), the pager's big warm pool (event 387), copies made again soon kept (event 388), the textures' big shelf (event 389).
    Detector { id: 275, name: "card_cache_big", run: big::card_cache_big },
    Detector { id: 276, name: "rt_recycle_big", run: big::rt_recycle_big },
    Detector { id: 277, name: "pager_keep_big", run: big::pager_keep_big },
    Detector { id: 278, name: "keep_recent_big", run: big::keep_recent_big },
    Detector { id: 279, name: "pool_shelf_big", run: big::pool_shelf_big },
    // Lane rw-lows-line (2026-12-21): the order marks' parts (event 395), the long ones (396), the send stage's slow jobs (397), the long waits for it (398).
    Detector { id: 285, name: "mark_parts", run: line_marks::mark_parts },
    Detector { id: 286, name: "mark_long", run: line_marks::mark_long },
    Detector { id: 287, name: "send_slow", run: line_marks::send_slow },
    Detector { id: 288, name: "line_drain_long", run: line_marks::line_drain_long },
    // Lane rw-title (2026-12-21): the title's wakes in its late hitches, by MUD_TITLE_BOOST (event 390).
    Detector { id: 280, name: "title_wakes", run: title_wakes::title_wakes },
    // Lane rw-async (2026-12-21): the async compute survey's room (event 410) and the survey itself (event 411, MUD_ASYNC_PASSES).
    Detector { id: 300, name: "async_room", run: async_room::async_room },
    Detector { id: 301, name: "async_survey", run: async_room::async_survey },
    // Lane rw-rtcost (2026-12-21): top levels built again exactly as they stand (event 415, MUD_RT_SKIP_SAME_TOPS).
    Detector { id: 305, name: "rt_same_tops", run: rt_cost::rt_same_tops },
    // Lane rw-lows-card (2026-12-21): the card's spikes and our menu (event 400), their passes (event 401);
    // the menus' pictures are lane rw-lows-worst's menu_repaint (event 406, MUD_MENU_PARTIAL).
    Detector { id: 290, name: "card_spikes", run: card_spikes::card_spikes },
    Detector { id: 291, name: "card_spike_passes", run: card_spikes::card_spike_passes },
    // Lane rw-lows-worst (2026-12-21): the run's worst frames by cause (event 405) and our menus' pictures (event 406).
    Detector { id: 295, name: "worst_frames", run: worst::worst_frames },
    Detector { id: 296, name: "menu_repaint", run: worst::menu_repaint },
    // Lane rw-early (2026-12-21): the early present's flip-rule guard kept at our line (event 420, MUD_PRESENT_EARLY_GATE).
    Detector { id: 310, name: "early_gate", run: early_gate::early_gate },
    // Lane rw-vram (2026-12-21): the budget hold (event 430, MUD_VRAM_HOLD) and where the system cut the budget (event 8).
    Detector { id: 320, name: "vram_hold", run: vram_hold::vram_hold },
    Detector { id: 321, name: "budget_knee", run: vram_hold::budget_knee },
    // Step 2, lane rw-ask2 (2026-12-21): a round's kernel write-watch askings on one thread (event 440, MUD_ASK_ONE).
    Detector { id: 330, name: "ask_one", run: measure::ask_one },
    // Lane rw-lines2 (2026-12-21): submitted lists ended late (event 435), the line's waits for parts being made (436), MUD_LINE_LIFT (437).
    Detector { id: 325, name: "list_late", run: line_lift::list_late },
    Detector { id: 326, name: "unfold_wait", run: line_lift::unfold_wait },
    Detector { id: 327, name: "line_lift", run: line_lift::line_lift },
    // Lane rw-geom (2026-12-21): one-record mesh executions that could share an execution (event 375).
    Detector { id: 265, name: "mesh_runs", run: mesh_runs::mesh_runs },
    Detector { id: 266, name: "mesh_merge", run: mesh_runs::mesh_merge },
    // Lane rw-late2 (2026-12-21): the drive's late minutes against its first (event 445, MUD_TEX_HOSTED_INDEX).
    Detector { id: 335, name: "late_growth", run: late_growth::late_growth },
    // Lows team, lane rw-guardlock (2026-12-21): the guards' lock, its takings alone and the faults' waits (events 425-426).
    Detector { id: 315, name: "guard_lock", run: guard_lock::guard_lock },
    // Lane rw-barrier (2026-12-21): the game's global barriers narrowed to compute before (event 455,
    // MUD_BARRIER_COMPUTE_SCOPE, MUD_BARRIER_SCOPE_STRICT).
    Detector { id: 345, name: "barrier_scope", run: measure::barrier_scope },
    // Lane fx-fix2 (2026-12-22, design C5 3.3): whether the barrier narrowing was exercised in host ray tracing's start
    // window, so a launch counts as a crash-test sample (event 593).
    Detector { id: 483, name: "barrier_scope_rt_start", run: measure::barrier_scope_rt_start },
    // Lane rw-winref (2026-12-21): windows' refreshes early and late (event 460).
    Detector { id: 350, name: "window_refresh", run: window_refresh::window_refresh },
    // Lane rw-vram2 (2026-12-21): host ray tracing's card memory split (event 466).
    Detector { id: 356, name: "rt_mem_split", run: vram_bin::rt_mem_split },
    // Lane s3-stream (2026-12-21): the decoded-reads cache (event 480), the card cache's looks (event 481), the lows by the game's streaming.
    Detector { id: 370, name: "inflate_cache", run: stream::inflate_cache },
    Detector { id: 371, name: "card_cache_looks", run: stream::card_cache_looks },
    Detector { id: 372, name: "stream_bursts", run: stream::stream_bursts },
    // Lane s3-line (2026-12-21): the line's flushes on more kept threads (event 475, MUD_LINE_WIDE); the lists'
    // closes beside the line (event 476, MUD_CLOSE_BESIDE).
    Detector { id: 365, name: "line_wide", run: s3_line::line_wide },
    Detector { id: 366, name: "close_beside", run: s3_line::close_beside },
    // Lane s3-pair (2026-12-21): pairs of the title's frames in one of ours (frames, events 184, 490), MUD_PAIR_FEED (491).
    Detector { id: 380, name: "paired_frames", run: pairs::paired_frames },
    Detector { id: 381, name: "pair_feed", run: pairs::pair_feed },
    // Lane s3-line: the line's refresh steps through a one-entry memo (event 477, MUD_ADD_MEMO).
    Detector { id: 367, name: "add_memo", run: s3_line::add_memo },
    // Lane s3-line: the refreshes in front beside the line (event 478, MUD_FRONT_OVERLAP).
    Detector { id: 368, name: "front_overlap", run: s3_line::front_overlap },
    // Lane bug-rthang (2026-12-21): replaced RT programs' indirect group counts as the card read them (events 495-497,
    // MUD_RT_COUNTS, MUD_RT_DISPATCH_CAP).
    Detector { id: 385, name: "rt_dispatch_cap", run: rt_counts::rt_dispatch_cap },
    Detector { id: 386, name: "rt_counts", run: rt_counts::rt_counts },
    Detector { id: 387, name: "rt_counts_lost", run: rt_counts::rt_counts_lost },
    // Lane bug-rthang2 (2026-12-21): in-place records' waits for the argument fetch, the replaced programs' clamp passes (event 498).
    Detector { id: 388, name: "indirect_place", run: rt_counts::indirect_place },
    // Lane r-placesync (2026-12-22): MUD_INDIRECT_PLACE_SYNC=4's list starts decided at submission, narrow waits, and the
    // fetch waits that widened the barrier before (event 656).
    Detector { id: 542, name: "indirect_place_exact", run: rt_counts::indirect_place_exact },
    // Lane s3-line2: the refreshes in front waited for by copy (event 479, MUD_FRONT_BY_COPY).
    Detector { id: 369, name: "front_by_copy", run: s3_line::front_by_copy },
    // Lane s3-freeze (2026-12-21): RT whole buffers made anew near the budget, why the bin gave none (event 507, MUD_RT_BIN_FIT).
    Detector { id: 397, name: "rt_bin_fit", run: vram_bin::rt_bin_fit },
    // Lane s3-rtlease (2026-12-21): who holds RT slab leases of structures gone, binds' holds at their list's fence (event 513, MUD_RT_LEASE_FENCE).
    Detector { id: 403, name: "rt_lease_fence", run: rt_lease::rt_lease_fence },
    // Lane s3-asplaced (2026-12-21): RT slabs as reserved buffers on the structure heaps, fallbacks and refusals (event 514, MUD_RT_SLAB_RESERVED).
    Detector { id: 404, name: "rt_slab_reserved", run: rt_lease::rt_slab_reserved },
    // Lane m-report (2026-12-22): our menu's frames left out and listed (event 520, flag our_menu); the run's
    // conditions: the fast cores' clock, other processes' load (event 521).
    Detector { id: 410, name: "our_menu", run: menu::our_menu },
    Detector { id: 411, name: "sys_conditions", run: conditions::sys_conditions },
    // Lane fx-report (2026-12-22, design C12 B1): the run's scene conditions (event 522 and the frames' draws); report
    // --compare refuses on them (`scene::differ`).
    Detector { id: 412, name: "run_scene", run: scene::run_scene },
    // Lane m-mem (2026-12-22): the RAM side of stalls against hitches, big blocks' callers, the card's unknown beside the
    // kernel's count, other programs' card memory each second (events 570-573).
    Detector { id: 460, name: "ram_stalls", run: memwatch::ram_stalls },
    Detector { id: 461, name: "big_block_callers", run: memwatch::big_block_callers },
    Detector { id: 462, name: "vram_driver_split", run: memwatch::vram_driver_split },
    Detector { id: 463, name: "card_others", run: memwatch::card_others },
    // Lane fx-mem (2026-12-22): the seconds a budget line bound, the aim's let-go and re-makes (event 574; design F4's measurement).
    Detector { id: 464, name: "vram_room", run: memwatch::vram_room },
    // Lane m-rt (2026-12-22): the builder's calls on the title's threads by part and the slow ones (events 552-554),
    // who holds RT leases of structures gone by age (event 550), the RT recycle bin by class (event 551).
    Detector { id: 440, name: "rt_title_calls", run: rt_calls::rt_title_calls },
    Detector { id: 441, name: "rt_slow_calls", run: rt_calls::rt_slow_calls },
    Detector { id: 442, name: "rt_lease_ages", run: rt_calls::rt_lease_ages },
    Detector { id: 443, name: "rt_bin_classes", run: rt_calls::rt_bin_classes },
    // Lane fx-rt (2026-12-22): the memory the builder's calls made by system call (events 555, 556), the calls recorded
    // on our translation threads (events 557, 558), why view heap slots hold top levels gone and the holder look's own
    // cost (event 559, design F2 part 3.1).
    Detector { id: 444, name: "rt_made_split", run: rt_made::rt_made_split },
    Detector { id: 445, name: "rt_stream_calls", run: rt_made::rt_stream_calls },
    Detector { id: 446, name: "rt_slot_refresh", run: rt_made::rt_slot_refresh },
    Detector { id: 447, name: "rt_holder_look", run: rt_made::rt_holder_look },
    // Lane m-card (2026-12-22): the card's time outside the title's lists by cause (events 531, 532, MUD_CARD_TIMING).
    Detector { id: 420, name: "card_outside", run: card_outside::card_outside },
    // Lane m-card (2026-12-22): the timed lists' timestamp slabs' memory, reused and capped (event 530).
    Detector { id: 421, name: "stamp_slab_memory", run: card_outside::stamp_slab_memory },
    // Lane fx-card (2026-12-22): what the timed card's frame adds up to (event 534, the check on the split above), and
    // MUD_CARD_TIMING flipped in-launch by MUD_AB: what level 1 costs (event 535).
    Detector { id: 422, name: "card_outside_sum", run: card_outside::card_outside_sum },
    Detector { id: 423, name: "card_timing_ab", run: card_outside::card_timing_ab },
    // Lane b-fix2 (2026-12-22): packed index buffers' lengths (event 590), the disk shader cache (591), the title's range
    // allocator under its lock (592, MUD_RANGE_LOCK).
    Detector { id: 480, name: "packed_len_records", run: fix2::packed_len_records },
    Detector { id: 481, name: "shader_cache_disk", run: fix2::shader_cache_disk },
    Detector { id: 482, name: "range_lock", run: fix2::range_lock },
    // Lane fx-fix2 (2026-12-22): the disk shader cache's publishing: flushes off the translating thread, entries that could
    // not be written (event 595).
    Detector { id: 485, name: "shader_cache_publish", run: fix2::shader_cache_publish },
    // Lane r-gpu (2026-12-22): the sampler census (event 612), the 16-bit depth bias (613), device-removed data (614), the
    // out-of-memory give-back (615, 616), the four switches (616).
    Detector { id: 498, name: "sampler_census", run: rgpu::sampler_census },
    Detector { id: 499, name: "d16_bias", run: rgpu::d16_bias },
    Detector { id: 500, name: "dred_mode", run: rgpu::dred_mode },
    Detector { id: 501, name: "commit_give_back", run: rgpu::commit_give_back },
    Detector { id: 502, name: "r_gpu_state", run: rgpu::r_gpu_state },
    // Lane r-gate (2026-12-22): the stated-layout counter, the gate of the barrier pass-through (events 617, 618, 620,
    // MUD_STATED_LAYOUTS), and the census of the title's occlusion queries (619, MUD_QUERY_CENSUS).
    Detector { id: 503, name: "stated_layouts", run: gate::stated_layouts },
    Detector { id: 504, name: "stated_layout_kinds", run: gate::stated_layout_kinds },
    Detector { id: 505, name: "occlusion_census", run: gate::occlusion_census },
    // Lane fx-fix2 (2026-12-22), design F3's measurement: host lists, allocators and budget words made and let go, and
    // their link to the card's spikes (events 594, 596).
    Detector { id: 484, name: "alloc_churn", run: alloc_churn::alloc_churn },
    // Lane m-title (2026-12-22): the title's critical thread taken apart: render phases, the busiest's split, Anti-Lag 2's
    // hold, the pager's locks (events 540-543).
    Detector { id: 430, name: "title_phases", run: title_crit::title_phases },
    Detector { id: 431, name: "title_split", run: title_crit::title_split },
    Detector { id: 432, name: "al2_hold", run: title_crit::al2_hold },
    Detector { id: 433, name: "pager_lock", run: title_crit::pager_lock },
    // Lane fx-title (2026-12-22): the title's own work on its busiest thread against 65 fps' frame, our work and the slack
    // at the fences out of it (events 541, 545).
    Detector { id: 434, name: "title_own", run: title_crit::title_own },
    // Lane m-line (2026-12-22): the line's waits by place (events 560, 562), its parts in spike frames (561), the card cache's
    // looks by thread and returns (563), MUD_CACHE_PROBE's probes (564), texture refreshes by phase and thread (565).
    Detector { id: 450, name: "line_wait_sites", run: m_line::line_wait_sites },
    Detector { id: 451, name: "line_spike_split", run: m_line::line_spike_split },
    Detector { id: 452, name: "card_cache_threads", run: m_line::card_cache_threads },
    Detector { id: 453, name: "card_cache_probe", run: m_line::card_cache_probe },
    Detector { id: 454, name: "refresh_split", run: m_line::refresh_split },
    // Lane fx-line (2026-12-22): joined jobs of 8 ms or more, by weight and time on the processor, with a shadow cap (event
    // 566); the line's budget a frame, by A/B side and in the busy seconds (567); the early preparing's counters (568).
    Detector { id: 455, name: "join_job_long", run: m_line::join_job_long },
    Detector { id: 456, name: "line_budget", run: line_budget::line_budget },
    Detector { id: 457, name: "submit_prep", run: line_budget::submit_prep },
    // Lane b-fix1 (2026-12-22): the frame waits' sleeps to an absolute deadline, how late they woke (event 580).
    Detector { id: 470, name: "frame_wakes", run: frame_wakes::frame_wakes },
    // Lane fx-fix1 (2026-12-22): what the RAM aim costs and what room the PC has (events 582-585), for its lift.
    Detector { id: 472, name: "ram_aim_churn", run: ram_aim::ram_aim_churn },
    // Lane r-rtheap (2026-12-22): RT whole buffers as pieces of heaps that stay (events 621-622, MUD_RT_HEAP_PIECES) and
    // the driver's structure sizes kept by shape (623, MUD_RT_PREBUILD_MEMO).
    Detector { id: 507, name: "rt_heap_pieces", run: rt_heap::rt_heap_pieces },
    Detector { id: 508, name: "rt_prebuild_memo", run: rt_heap::rt_prebuild_memo },
    // Lane r-title: the title guards: hair tile shadows (event 603), the job batch pool (604), the record pools (605),
    // the pool-full return (606), the heap and alias pool sizes (607).
    Detector { id: 489, name: "hair_tile_shadows", run: titleguard::hair_tile_shadows },
    Detector { id: 490, name: "job_pool", run: titleguard::job_pool },
    Detector { id: 491, name: "record_pools", run: titleguard::record_pools },
    Detector { id: 492, name: "pool_full", run: titleguard::pool_full },
    Detector { id: 493, name: "title_capacities", run: titleguard::title_capacities },
    // Lane r-tools (2026-12-22): the build stamp (event 625), the RT picture state (626, 627), texture detail (628, 629),
    // the pager's mip hand-outs (630) and the texinfos handed out most (631).
    Detector { id: 511, name: "build_stamp", run: rtools::build_stamp },
    Detector { id: 512, name: "rt_state", run: rtools::rt_state },
    Detector { id: 513, name: "texture_detail", run: rtools::texture_detail },
    Detector { id: 514, name: "mip_churn", run: rtools::mip_churn },
    Detector { id: 515, name: "mip_top", run: rtools::mip_top },
    // Lane r-guard (2026-12-22): the title's guards and rain fixes placed or left out (event 608), the record-set overflow
    // guard (609), the child entity guard (610), the water disturber order probe (611).
    Detector { id: 494, name: "guards_placed", run: guards::guards_placed },
    Detector { id: 495, name: "recset_guard", run: guards::recset_guard },
    Detector { id: 496, name: "child_guard", run: guards::child_guard },
    Detector { id: 497, name: "water_order_probe", run: guards::water_order_probe },
    // Lane r-fsr (2026-12-22): which FSR version ran (event 637), the versions refused and the fallback (638), upscalings
    // dispatched, failed, skipped and with a jitter of 0,0 (639).
    Detector { id: 523, name: "upscaler_version", run: upscaler::upscaler_version },
    Detector { id: 524, name: "upscaler_fallback", run: upscaler::upscaler_fallback },
    Detector { id: 525, name: "upscaler_dispatches", run: upscaler::upscaler_dispatches },
    // Lane jitter (swarm 6 D03, 2026-12-22): the jitter fed to FSR per window (event 670), its offset queries (671), sampled
    // sequences against FSR's Halton (672).
    Detector { id: 554, name: "upscaler_jitter_stuck", run: jitter::upscaler_jitter_stuck },
    Detector { id: 555, name: "upscaler_jitter_path", run: jitter::upscaler_jitter_path },
    Detector { id: 556, name: "upscaler_jitter_sequence", run: jitter::upscaler_jitter_sequence },
    // Lane r-finals (2026-12-22): MUD_FINALS_TAKE (event 650), remaps over final ranges (651), probe P0: window refresh on
    // the arena's GPU chunks against the pieces gate (652), A0: command allocators alive and a thread's peak (653).
    Detector { id: 536, name: "finals_take_mode", run: finals_probe::finals_take_mode },
    Detector { id: 537, name: "finals_remaps", run: finals_probe::finals_remaps },
    Detector { id: 538, name: "window_refresh_gate", run: finals_probe::window_refresh_gate },
    Detector { id: 539, name: "cmd_alloc_state", run: finals_probe::cmd_alloc_state },
    // Lane r-feed (2026-12-22): the fed heap's announcements by path (event 646), batching (647), the in-flight wait (648),
    // writes no announcement carried in the diagnostics check (649).
    Detector { id: 532, name: "heapfeed_asks", run: feed::heapfeed_asks },
    Detector { id: 533, name: "heapfeed_batch", run: feed::heapfeed_batch },
    Detector { id: 534, name: "heapfeed_wait", run: feed::heapfeed_wait },
    Detector { id: 535, name: "heapfeed_unannounced", run: feed::heapfeed_unannounced },
    // Lane d09-route (plan v3 Phase 2): the city route's split, slow frames by place, validity (events 690-693).
    Detector { id: 572, name: "route_split", run: route::route_split },
    Detector { id: 573, name: "route_spots", run: route::route_spots },
    Detector { id: 574, name: "route_valid", run: route::route_valid },
    // Lane D01 mouse port (2026-12-22): the direct camera, the raw input thread, look counters, drops and the input poll
    // (events 660-664).
    Detector { id: 546, name: "mouse_setup", run: mouse::mouse_setup },
    Detector { id: 547, name: "mouse_look", run: mouse::mouse_look },
    Detector { id: 548, name: "mouse_drops", run: mouse::mouse_drops },
    Detector { id: 549, name: "input_poll", run: mouse::input_poll },
    // Lane inputa (one engine, 2026-12-22): the direct camera's give-way to menus, pause and the wheel (event 665) and
    // mixed input (666), in the design's free 550/551.
    Detector { id: 550, name: "mouse_yield", run: mouse::mouse_yield },
    Detector { id: 551, name: "input_mix", run: mouse::input_mix },
    // Lane d02-input (2026-12-22): the keyboard strip and extra actions (event 667), controls.ini reloads and imports
    // (668, 669).
    Detector { id: 552, name: "kbm_strip", run: input_feel::kbm_strip },
    Detector { id: 553, name: "controls_state", run: input_feel::controls_state },
    // D04 lows toolkit (2026-12-22): events 673-678. Frames over 18.2 ms (55 fps) and 20.0 ms (the 50 fps fallback) labelled
    // by class, the 1% and 0.1% lows by class, the engine's captures (674-676) and streaks (678).
    Detector { id: 557, name: "slow_frames", run: slow::slow_frames },
    Detector { id: 558, name: "lows_by_class", run: slow::lows_by_class },
    Detector { id: 559, name: "fallback_50", run: slow::fallback_50 },
    Detector { id: 560, name: "slow_captures", run: slow::slow_captures },
    Detector { id: 561, name: "slow_streaks", run: slow::slow_streaks },
    // Lane P4-root-c (2026-12-22, design D05): promoted root bindings live, dropped draws and the sun-tile guard (event
    // 679), the root order's constants-first share and root dwords (680).
    Detector { id: 562, name: "root_bind_health", run: rootbind::root_bind_health },
    Detector { id: 563, name: "root_layout", run: rootbind::root_layout },
    // Lane p4-lay-l3 (2026-12-22): the title's texture layouts passed through (events 681-683, MUD_TITLE_LAYOUTS).
    Detector { id: 564, name: "layouts_integrity", run: layouts::layouts_integrity },
    Detector { id: 565, name: "layout_assumptions", run: layouts::layout_assumptions },
    Detector { id: 566, name: "layouts_gain", run: layouts::layouts_gain },
    // Swarm-6 D07 (2026-12-22): title barriers holding the argument fetch counted as the in-place wait (events 684, 685).
    Detector { id: 567, name: "place_title_wait", run: place_title::place_title_wait },
    Detector { id: 568, name: "place_after_title_wait", run: place_title::place_after_title_wait },
    // Lane D08-A (swarm 6, 2026-12-22): the title fence wait as a sleep (event 686), the write-back skip's owner and the
    // fast clear (687), the RT phase raise (688, part B); sides by the CPU switches' state (689).
    Detector { id: 569, name: "fence_sleep", run: cpu_defaults::fence_sleep },
    Detector { id: 570, name: "title_cpu_skips", run: cpu_defaults::title_cpu_skips },
    Detector { id: 571, name: "phase_boost", run: cpu_defaults::phase_boost },
    // Lane p4-mem (swarm 6 D11): T6 memory and streaming. Slow frames' memory share, the gate of Stage B (events 700,
    // 701), against memory pressure (701, event 582), and Stage B's mip handles and pieces (event 702; empty until then).
    Detector { id: 580, name: "mem_stream_share", run: mem_stream::mem_stream_share },
    Detector { id: 581, name: "mem_pressure_slow", run: mem_stream::mem_pressure_slow },
    Detector { id: 582, name: "mip_piece_health", run: mem_stream::mip_piece_health },
    // Swarm 6 D10 (2026-12-22): the visual options (694-699): asked against running, the RT tune, the title heap's headroom,
    // the texture pool raise, and the live options' cost from MUD_AB (201).
    Detector { id: 575, name: "vis_options", run: visopts::vis_options },
    Detector { id: 576, name: "rt_tune", run: visopts::rt_tune },
    Detector { id: 577, name: "heap_headroom", run: visopts::heap_headroom },
    Detector { id: 578, name: "pool_raise", run: visopts::pool_raise },
    Detector { id: 579, name: "vis_cost", run: visopts::vis_cost },
    // Lane line-aside (2026-12-22): the heap buffer-view pass by MUD_ASIDE_HEAP mode and the line's waits for it (event 720).
    Detector { id: 600, name: "heap_pass_mode", run: heap_pass::heap_pass_mode },
    // Lane gpu-clocks (2026-12-22): a launch whose card clocks started low, or shared the 3D engine (event 703). (590, not
    // 583: 580-589 are swarm 6 D11's.)
    Detector { id: 590, name: "card_clocks_slow_start", run: card_clocks::card_clocks_slow_start },
    // Lane rt-commit (2026-12-22): the structure memory's UpdateTileMappings on the drawing queue a frame (event 740)
    // against the card's list-in-hand idle (531).
    Detector { id: 620, name: "rt_tile_maps", run: rt_commit::rt_tile_maps },
    // Lane rt-commit: MUD_RT_COMMIT_WHOLE's whole and mapped bytes by side, its extra VRAM (events 741, 740).
    Detector { id: 621, name: "rt_commit_whole", run: rt_commit::rt_commit_whole },
    // Lane name-stalls (2026-12-22): the card's stalls named (events 780-782); the asking's waits with their holders (783-784).
    Detector { id: 660, name: "card_stalls", run: stalls::card_stalls },
    Detector { id: 661, name: "ask_waits", run: stalls::ask_waits },
    // Lane start-loss (2026-12-22): host ray tracing's one-time builder setup (events 760, 761), the card lost at a Present
    // against it (762), presents that could not run on the swap chain's own queue (763).
    Detector { id: 640, name: "rt_setup", run: start_loss::rt_setup },
    Detector { id: 641, name: "start_loss_window", run: start_loss::start_loss_window },
    Detector { id: 642, name: "present_fallback", run: start_loss::present_fallback },
    // Lane gdfgcam (2026-12-22): frame generation's camera read, refused, taken and missed (event 850).
    Detector { id: 850, name: "fg_camera", run: fg_camera::fg_camera },
    // Lane bb3 (2026-12-22): a lost card's live submission ports in the audit's order, with Extra-box lines (events 860,
    // 861; lane amdon's mem.* meta where noted).
    Detector { id: 860, name: "submit_suspects", run: submit_shape::submit_suspects },
    // Lane gdfg2 (2026-12-22): GDFG's pacing, gap frames, compute lane and Anti-Lag 2 marks (events 870-873).
    Detector { id: 870, name: "gdfg_side", run: gdfg_side::gdfg_side },
    // Lane lightzones (2026-12-23): each heavy render phase (lighting always) by program (event 890).
    Detector { id: 890, name: "phase_programs", run: phase_programs::phase_programs },
    // Lane rtstate (2026-12-23): post and water reads in the widened read layout, castable lists (895, 896).
    Detector { id: 895, name: "post_water_rt_state", run: rt_state::rt_state },
    // The learning plan's Phase 0 (2026-12-23): streaming at hitches, Gate 0's A and A2 (events 897, 903).
    Detector { id: 897, name: "stream_at_hitch", run: stream_hitch::stream_at_hitch },
    // The learning plan's C2 (2026-12-23): the automatic group-memory trim, CMAC_LDS_AUTO_TRIM (event 865).
    Detector { id: 865, name: "lds_auto_trim", run: lds_auto_trim::lds_auto_trim },
    // The learning plan's B3 and §5b (2026-12-23): choices without a proof, checks by kind, the draws' refusals (862, 867, 878).
    Detector { id: 867, name: "tuning_exact", run: tuning::tuning_exact },
    // The learning plan's B4 and §5b (2026-12-23): duels by result, draw duels apart, failed A/A checks (879, 880).
    Detector { id: 879, name: "tuning_duels", run: tuning::tuning_duels },
    // The learning plan's A1 (2026-12-23): the learning library (events 898, 901, 905; A2 and A4 join it later).
    Detector { id: 898, name: "library_learning", run: library::library_learning },
    // The learning plan's A3 (2026-12-23): the area map (event 899).
    Detector { id: 899, name: "area_map", run: area_map::area_map },
    // Lane idle-host (2026-12-23): the graphics queue behind slow copy-queue waits (920); Present calls of 8 ms or
    // more (921) with the mouse's state.
    Detector { id: 920, name: "copy_wait_bad_state", run: copy_waits::copy_wait_bad_state },
    Detector { id: 921, name: "present_blocks", run: copy_waits::present_blocks },
    // Lane idle-timing (2026-12-23): host lists a frame in normal play, barrier-only runs, one boundary's cost (905).
    Detector { id: 922, name: "host_lists", run: host_lists::host_lists },
    // Lane idle-barriers (2026-12-23): our copy waits, read entries given COPY, ray-tracing call barriers (930-932).
    Detector { id: 930, name: "our_barriers", run: our_barriers::our_barriers },
    // Lane idle2-copy (2026-12-23): the boundary after the copies back by the wait (940), the copy queue's
    // latency (941), where submissions go behind it and the poll (942), copies back (943), budgets (944).
    Detector { id: 940, name: "copyback_tail", run: copy_boundary::copyback_tail },
    Detector { id: 941, name: "copy_latency_late", run: copy_boundary::copy_latency_late },
    Detector { id: 942, name: "copy_wait_sites", run: copy_boundary::copy_wait_sites },
    Detector { id: 943, name: "copyback_bytes", run: copy_boundary::copyback_bytes },
    Detector { id: 944, name: "budget_quiet", run: copy_boundary::budget_quiet },
    // Lane idle2-lists (2026-12-23): carriers asked for but refused, or what they saved (945, 946); what the sent
    // host lists hold (947).
    Detector { id: 945, name: "carriers_refused", run: host_lists::carriers },
    Detector { id: 947, name: "list_shapes", run: host_lists::list_shapes },
    // Lane idle2-rtbar (2026-12-23): ray-tracing calls that could be joined, joins lost, calls mixing
    // levels (950-951); barrier calls back to back and copies' runs (952). AMD cards alone.
    Detector { id: 950, name: "rt_join", run: our_barriers::rt_join },
    Detector { id: 952, name: "barrier_runs", run: our_barriers::barrier_runs },
    // Lane idle2-pacing (2026-12-23): Anti-Lag 2's update time (955), hitch frames' preparing by stage (956), Present
    // blocks outside play left out of present_blocks (957, events 921).
    Detector { id: 955, name: "antilag_update", run: pacing::antilag_update },
    Detector { id: 956, name: "prep_places", run: pacing::prep_places },
    Detector { id: 957, name: "present_blocks_outside_play", run: pacing::present_blocks_outside_play },
    // Cut plan T7 (2026-12-25): the hand-offs between the host queues a frame by reason (event 959).
    Detector { id: 959, name: "queue_handoffs", run: queue_handoffs::queue_handoffs },
    // Cut plan G-K4 / X10 (2026-12-25): the phase-78 builds moved to the second host queue (event 979).
    Detector { id: 979, name: "rt_build_queue", run: rt_build_queue::rt_build_queue },
    // Cut plan X6 (2026-12-25): the programs whose constant views were promoted, and binds past a view (event 981).
    Detector { id: 981, name: "amd_promote_cbvs", run: amd_promote_cbvs::amd_promote_cbvs },
    // Cut plan X8 / P11-K10 (2026-12-25): the register-lean AMD builds taken, and those named but not taken (event 984).
    Detector { id: 984, name: "amd_lean_replace", run: amd_lean_replace::amd_lean_replace },
    // The next plan's c11 (2026-12-27): pipelines the driver's compiler hung or crashed on, those left out for it
    // (warm-bad.txt) and the draws and dispatches dropped for want of them (event 991).
    Detector { id: 991, name: "pipeline_guard", run: pipeline_guard::pipeline_guard },
    // The AMD speed plan (2026-12-26): its lanes' kinds recorded, by lane; overlap refusals, damaged cache entries,
    // failed saves, the core meter (events 704-978, AMD cards only).
    Detector { id: 970, name: "speed_plan", run: speed_plan::speed_plan },
    // Mud-Vision (2026-12-29): the AMD-only frame generator's state, cost, presents, spacing, inputs, gates and
    // hang guard, slides made, pacer and anchor (events 1002-1023, AMD cards only); the report groups them as "Mud-Vision".
    Detector { id: 1002, name: "mudvision_state", run: mudvision::state },
    Detector { id: 1007, name: "mudvision_cost", run: mudvision::cost },
    Detector { id: 1009, name: "mudvision_blocking", run: mudvision::blocking },
    Detector { id: 1010, name: "mudvision_spacing", run: mudvision::spacing },
    Detector { id: 1012, name: "mudvision_inputs_missing", run: mudvision::inputs_missing },
    Detector { id: 1016, name: "mudvision_gate_storm", run: mudvision::gate_storm },
    Detector { id: 1019, name: "mudvision_guard", run: mudvision::guard },
    Detector { id: 1021, name: "mudvision_slides_made", run: mudvision::slides_made },
    Detector { id: 1023, name: "mudvision_anchor", run: mudvision::anchor },
];

/// How bad a verdict is (stored as its number in the Verdict event).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Worth knowing, nothing visibly wrong.
    #[default]
    Info = 1,
    /// Near a limit or a small visible problem.
    Warning = 2,
    /// A problem the player sees (hitches, wrong textures, slow).
    Problem = 3,
    /// The run broke down (collapse, long freeze, device lost).
    Critical = 4,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Problem => "problem",
            Severity::Critical => "critical",
        }
    }

    pub fn from_code(c: u64) -> Option<Severity> {
        Some(match c {
            1 => Severity::Info,
            2 => Severity::Warning,
            3 => Severity::Problem,
            4 => Severity::Critical,
            _ => return None,
        })
    }
}

/// One cited moment of the evidence: when, which frame, what was seen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub us: u64,
    pub frame: u64,
    pub text: String,
}

/// A detector's conclusion.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Verdict {
    /// Filled from the registry by [`run_all`] / [`Online`].
    pub detector: &'static str,
    pub detector_id: u16,
    pub severity: Severity,
    /// In plain words, one line ("The card ran out of memory and stayed slow").
    pub title: String,
    /// What happened, with the numbers.
    pub what: String,
    /// The likely cause.
    pub cause: String,
    /// How sure the cause is, 0 to 1.
    pub confidence: f32,
    /// Cited frames, first and last.
    pub frames: (u64, u64),
    /// Cited time, session microseconds, first and last.
    pub us: (u64, u64),
    /// Cited event ids.
    pub events: Vec<u64>,
    /// The chain of evidence, in time order.
    pub steps: Vec<Step>,
    /// Data that would have made it surer (columns never recorded …).
    pub missing: Vec<String>,
    /// Switches to try or next steps.
    pub next: Vec<String>,
    /// Same key = the same finding (online verdicts are recorded once a key).
    pub key: String,
}

impl Verdict {
    pub fn new(severity: Severity, title: impl Into<String>) -> Verdict {
        Verdict { severity, title: title.into(), ..Verdict::default() }
    }

    /// The Verdict event's note: title, then cause and confidence.
    pub fn note(&self) -> String {
        format!(
            "[{}] {}: {} — likely: {} ({:.0}%) — frames {}-{}",
            self.severity.name(),
            self.detector,
            self.title,
            self.cause,
            self.confidence * 100.0,
            self.frames.0,
            self.frames.1
        )
    }

    /// The Verdict event's payload ([`EventKind::Verdict`]'s fields).
    pub fn payload(&self) -> [u64; 4] {
        [
            self.detector_id as u64,
            self.severity as u64,
            (self.confidence.clamp(0.0, 1.0) * 100.0).round() as u64,
            self.frames.0,
        ]
    }
}

/// Where detectors look up strings, notes and the run's switches.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    Session(&'a Session),
    /// Online: the running process (switches from its environment).
    Live,
    /// Nothing besides frames and events (tests).
    None,
}

/// What a detector sees.
#[derive(Clone, Copy)]
pub struct View<'a> {
    /// By time. Offline: the whole session; online: the last 30 s.
    pub frames: &'a [FrameRec],
    /// By time. Same span as `frames`.
    pub events: &'a [EventRec],
    /// The whole run, a record a second (online too).
    pub history: &'a [Second],
    pub source: Source<'a>,
    /// Online: verdicts may be partial (the run goes on).
    pub online: bool,
}

impl<'a> View<'a> {
    pub fn string(&self, id: StrId) -> Option<&'a str> {
        match self.source {
            Source::Session(s) => s.string(id),
            _ => None,
        }
    }

    pub fn note(&self, event_id: u64) -> Option<&'a str> {
        match self.source {
            Source::Session(s) => s.note(event_id),
            _ => None,
        }
    }

    /// A switch's value in this run (`None` = not set, its default).
    pub fn switch(&self, name: &str) -> Option<String> {
        match self.source {
            Source::Session(s) => s.header.switches.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()),
            Source::Live => std::env::var(name).ok(),
            Source::None => None,
        }
    }

    /// Whether a switch on by default (since 2026-12-18: `MUD_PRESENT_NO_WAIT`,
    /// `MUD_UP_COPY_TRIM`, `MUD_RAM_TRIM`) was off in this run: by the value
    /// in use the session noted (meta `settings.<key>` `off`), else (online,
    /// older sessions) by its variable set off ([`crate::says_off`]). A detector names
    /// such a switch only then.
    pub fn default_on_was_off(&self, name: &str, key: &str) -> bool {
        match self.meta(&format!("settings.{key}")) {
            Some(v) => v.trim() == "off",
            None => self.switch(name).is_some_and(|v| crate::says_off(&v)),
        }
    }

    /// A session meta value (the last set; `None` online or not set).
    pub fn meta(&self, key: &str) -> Option<&'a str> {
        match self.source {
            Source::Session(s) => s.meta_value(key),
            _ => None,
        }
    }

    pub fn events_of(&self, kind: EventKind) -> impl Iterator<Item = &'a EventRec> + 'a {
        self.events.iter().filter(move |e| e.kind == kind as u16)
    }
}

fn run_view(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    for d in DETECTORS {
        for mut v in (d.run)(view) {
            v.detector = d.name;
            v.detector_id = d.id;
            if v.key.is_empty() {
                v.key = format!("{}:{}", d.name, v.frames.0);
            }
            out.push(v);
        }
    }
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then(a.us.0.cmp(&b.us.0)));
    out
}

/// Every detector over a whole session, worst first.
pub fn run_all(session: &Session) -> Vec<Verdict> {
    let history = history::build(session.frames());
    run_view(&View {
        frames: session.frames(),
        events: session.events(),
        history: &history,
        source: Source::Session(session),
        online: false,
    })
}

/// Every detector over plain frames and events (tests, tools).
pub fn run_frames(frames: &[FrameRec], events: &[EventRec]) -> Vec<Verdict> {
    let history = history::build(frames);
    run_view(&View { frames, events, history: &history, source: Source::None, online: false })
}

/// The online window: 30 s.
pub const ONLINE_WINDOW_US: u64 = 30_000_000;
/// A finding seen again after this long is recorded again.
pub const ONLINE_REPEAT_US: u64 = 300_000_000;

/// The detectors while running: fed by each `mud-bb` tick.
#[derive(Default)]
pub struct Online {
    frames: VecDeque<FrameRec>,
    events: VecDeque<EventRec>,
    history: History,
    /// key → when last recorded.
    fired: HashMap<String, u64>,
    /// The AMD speed plan's timer and pass spacing (sc-diagnostics-05): `None` reads the globals
    /// [`set_online_speed`] sets (unset: today's, every tick, untimed); tests give their own.
    speed: Option<OnlineSpeed>,
    /// When the detectors last ran (the spaced pass only).
    ran_at: Option<u64>,
    /// This feeder's cost so far (only while timed).
    cost: OnlineCost,
}

/// How the online pass runs (sc-diagnostics-05, AMD speed plan, 2026-12-26). The default is
/// today's: every tick that brought data, untimed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OnlineSpeed {
    /// Time each pass (a clock read before and after; nothing else changes).
    pub timer: bool,
    /// Run the pass at most once in this many µs (0: every tick, today's). The window stays
    /// [`ONLINE_WINDOW_US`], so the verdicts are the same, only up to this much later.
    pub every_us: u64,
}

/// What the timed online passes cost ([`take_online_cost`], [`Online::cost`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OnlineCost {
    /// Passes timed.
    pub ticks: u64,
    /// Ticks with data that the spaced pass left for later.
    pub skipped: u64,
    /// The timed passes' total, µs.
    pub total_us: u64,
    /// The longest timed pass, µs.
    pub max_us: u64,
}

impl OnlineCost {
    /// The mean pass, µs (0 with none).
    pub fn mean_us(&self) -> u64 {
        self.total_us.checked_div(self.ticks).unwrap_or(0)
    }
}

/// Set only by the AMD engine (its `CMAC_AMD_W0_COUNTERS` / `CMAC_AMD_BB_ONLINE_SLOW` on a 0x1002
/// card). Unset, on every other card and by default: the online pass is today's.
static SPEED_TIMER: AtomicBool = AtomicBool::new(false);
static SPEED_EVERY_US: AtomicU64 = AtomicU64::new(0);
/// The global feeder's timed cost since the last [`take_online_cost`]: ticks, skipped, total µs,
/// max µs.
static COST: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The AMD engine's online timer and pass spacing (sc-diagnostics-05). Never called on another
/// card: there the pass stays today's.
pub fn set_online_speed(speed: OnlineSpeed) {
    SPEED_EVERY_US.store(speed.every_us, Relaxed);
    SPEED_TIMER.store(speed.timer, Relaxed);
}

/// What [`set_online_speed`] set (the default: today's).
pub fn online_speed() -> OnlineSpeed {
    OnlineSpeed { timer: SPEED_TIMER.load(Relaxed), every_us: SPEED_EVERY_US.load(Relaxed) }
}

/// The global feeder's timed cost since the last call, and starts again (all 0 while untimed).
pub fn take_online_cost() -> OnlineCost {
    let [t, s, tot, m] = &COST;
    OnlineCost {
        ticks: t.swap(0, Relaxed),
        skipped: s.swap(0, Relaxed),
        total_us: tot.swap(0, Relaxed),
        max_us: m.swap(0, Relaxed),
    }
}

/// Whether the spaced pass runs at `end` (pure): `every_us` 0 is today's (always).
pub const fn online_due(every_us: u64, ran_at: Option<u64>, end: u64) -> bool {
    match ran_at {
        Some(last) if every_us != 0 => end.saturating_sub(last) >= every_us,
        _ => true,
    }
}

impl Online {
    pub fn new() -> Online {
        Online::default()
    }

    /// A feeder with its own timer and spacing (tests, tools); [`Online::new`] reads the AMD
    /// engine's ([`set_online_speed`]).
    pub fn with_speed(speed: OnlineSpeed) -> Online {
        Online { speed: Some(speed), ..Online::default() }
    }

    /// This feeder's timed cost so far.
    pub fn cost(&self) -> OnlineCost {
        self.cost
    }

    /// Adds a tick's frames and events and runs the detectors; gives the
    /// verdicts not recorded before (or not in the last [`ONLINE_REPEAT_US`]).
    pub fn feed(&mut self, now_us: u64, frames: &[FrameRec], events: &[EventRec]) -> Vec<Verdict> {
        for f in frames {
            self.history.push(f);
            self.frames.push_back(*f);
        }
        self.events.extend(events.iter().filter(|e| e.kind != EventKind::Verdict as u16).copied());
        let end = self.frames.back().map_or(now_us, |f| f.time_us()).max(now_us);
        let from = end.saturating_sub(ONLINE_WINDOW_US);
        while self.frames.front().is_some_and(|f| f.time_us() < from) {
            self.frames.pop_front();
        }
        while self.events.front().is_some_and(|e| e.us < from) {
            self.events.pop_front();
        }
        if frames.is_empty() && events.is_empty() {
            return Vec::new();
        }
        // (sc-diagnostics-05: the AMD engine's timer and spacing; unset, both are skipped.)
        let global = self.speed.is_none();
        let speed = self.speed.unwrap_or_else(online_speed);
        if speed.every_us != 0 {
            if !online_due(speed.every_us, self.ran_at, end) {
                self.cost.skipped += 1;
                if global && speed.timer {
                    COST[1].fetch_add(1, Relaxed);
                }
                return Vec::new();
            }
            self.ran_at = Some(end);
        }
        let started = speed.timer.then(std::time::Instant::now);
        let view = View {
            frames: self.frames.make_contiguous(),
            events: self.events.make_contiguous(),
            history: self.history.seconds(),
            source: Source::Live,
            online: true,
        };
        let mut fresh = Vec::new();
        for v in run_view(&view) {
            let again = self.fired.get(&v.key).is_none_or(|t| end.saturating_sub(*t) >= ONLINE_REPEAT_US);
            if again {
                self.fired.insert(v.key.clone(), end);
                fresh.push(v);
            }
        }
        if let Some(t0) = started {
            let us = t0.elapsed().as_micros() as u64;
            self.cost.ticks += 1;
            self.cost.total_us += us;
            self.cost.max_us = self.cost.max_us.max(us);
            if global {
                COST[0].fetch_add(1, Relaxed);
                COST[2].fetch_add(us, Relaxed);
                COST[3].fetch_max(us, Relaxed);
            }
        }
        fresh
    }

    /// A `mud-bb` tick hook recording each new verdict as a Verdict event.
    pub fn into_hook(mut self) -> crate::TickHook {
        Box::new(move |t: &crate::Tick<'_>| {
            for v in self.feed(t.now_us, t.frames, t.events) {
                t.recorder.event_raw(EventKind::Verdict as u16, 0, StrId::NONE, v.payload(), Some(&v.note()));
            }
        })
    }
}

/// Runs the detectors on the global black box's thread (after [`crate::start`]).
pub fn install_online() {
    crate::on_tick(Online::new().into_hook());
}

#[cfg(test)]
mod tests;
