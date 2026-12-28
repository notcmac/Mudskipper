//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

// (The tests alone: the manifest's lists of switches, chained one after another, are a type deeper than the
// compiler's usual limit. 2026-12-23.)
#![cfg_attr(test, recursion_limit = "512")]

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #2755 (Thiago Diogo, e59310e27): a console
// line that cannot be written (a closed pipe, a full disk) no longer panics and ends the game
// (2026-12-12).
/// `println!` and `eprintln!` for this crate, over `cmac_core::out`: the
/// standard ones panic when the write fails (a closed pipe, a full disk),
/// which from a hook the title calls ends the game. Defined before the
/// modules, so every one of them says its lines through these. (Tests
/// keep the standard ones, whose lines the test harness captures.)
#[cfg(not(test))]
macro_rules! println {
    ($($line:tt)*) => {
        ::cmac_core::out::stdout(format_args!($($line)*))
    };
}
// (In some builds only the tests say a line to the standard error.)
#[cfg(not(test))]
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($line:tt)*) => {
        ::cmac_core::out::stderr(format_args!($($line)*))
    };
}

mod submitzones;
// `CMAC_SUBMIT_AHEAD`: the title's submissions sent on a layer thread (vodka
// c0014e1, GPL-3.0-or-later, after LarpCity's #5706; 2026-12-11).
mod submitahead;
// AMD Anti-Lag 2 (upstream LarpCity's AMD releases, 2026-12-10).
pub mod antilag;
// The AMD speed plan's seams and lanes (registry step 0, 2026-12-26): `CMAC_AMD_*` switches, the
// W0 counters, the lanes' black-box events and card-time rows; all off on any other card.
pub mod amd_speed;
// An AMD card's generation by its PCI device id (larp-amd 9e3068f, 2026-12-10).
mod amdgen;
pub mod framewaits;
#[cfg(feature = "aftermath")]
mod aftermath;
mod adapter;
mod allocators;
mod askwhy;
mod texheap;
mod barriers;
mod byteviews;
// Why `CMAC_D3D12_DEBUG` got no layer, and the paths used (np-r3fix, 2026-12-27).
mod debuglayer;
// The player's own cache as one file to carry (2026-12-22; the file's layout from LARP More
// Better v0.8.1's `packfile.rs`, GPL-3.0-or-later).
pub mod cachepack;
mod pix;
mod made;
mod heaps;
mod sparse;
pub mod cardmem;
mod cardsend;
pub mod color_filter;
mod commit;
mod peakmem;
/// The black box (Mudskipper's recorder, `mudskipper-blackbox`; 2026-12-22): one frame record a
/// present from the counters above, marks, stalls, the session's report at the end.
pub mod blackbox;
// The test scripts' tools: `CMAC_REC_AUTO` + the stop file, the view line (2026-12-22).
mod testtools;
/// What the title's compute lists hold that a true compute queue could not run, counted
/// (`CMAC_ASYNC_COMPUTE=report`; why vodka's fb9c548 is not ported as it is; 2026-12-10).
mod computecheck;
mod hostmem;
/// NVIDIA's mapped shader cache out of the working set (`CMAC_DRIVER_CACHE_TRIM`; from
/// DropItLikeItsHot 46fd9740, ported 2026-12-10).
mod drivercache;
/// Old files of the pipeline cache, deleted after a preparation (`CMAC_CACHE_GC`; from vodka v0.9.0, 2026-12-22).
mod cache_gc;
// 2026-12-17. Bounded prefetch, independent of periodic pressure relief.
mod warm_views;
mod poolheap;
mod placedrt;
mod ownedslab;
mod directslab;
// Made ahead of need (LARP More Better v0.8.1, GPL-3.0-or-later, 82a3657; 2026-12-22).
mod copyslab;
mod bufahead;
mod card_pool;
// 2026-12-26: the counting build's own part, in no other build.
#[cfg(cmac_counting)]
pub mod counting;
mod madeahead;
mod nextheap;
mod copyheaps;
pub mod heapfeed;
/// LARP More Better's small savings in the path of a draw and a submission: how their switches
/// are read (2026-12-22).
mod lmbsmall;
mod twingate;
mod twinfast;
// PO-M1 of the cut plan (2026-12-25): `CMAC_TWIN_READERS`, a measurement, AMD cards.
mod twinreaders;
/// X9 of the cut plan: three barrier cuts on AMD cards, each off unless asked (2026-12-25).
mod barriercut;
/// What ends the host's render passes, counted.
#[cfg(feature = "diagnostics")]
mod passes;
pub mod pager;
pub mod pieces;
/// Streamed mip levels on the card, under handles (in the title's memory's place).
pub mod mips;
// `CMAC_GPU_DETILE`: streamed block-compressed levels detiled by a compute
// pass (vodka 682ed12 and 88d765f, GPL-3.0-or-later, after LarpCity's #5479;
// 2026-12-11).
mod detile_gpu;
mod bufobj;
/// The title's freed view slots, held back from its pool while lists in flight can name them.
pub mod slotfree;
/// Diagnostics: what each host descriptor shows, and those that show a destroyed object.
mod shows;
/// Diagnostics: the slots a material's texture-index table names, by what each names.
#[cfg(feature = "diagnostics")]
pub mod tableslots;
pub mod bvh;
pub mod dlss;
pub mod dlssfg;
// Reflex 2 Frame Warp, from vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later), 2026-12-19.
pub mod framewarp;
/// The programs of the title's depth of field, listed; nothing acts on them yet.
pub mod dof;
/// The Authenticode check DLSS 5 needs, the MFG Unlocker's residency and the
/// DLSS INT8 runtime's loader (vodka 0.7.7, 2026-12-19).
pub mod streamline;
pub mod slfg;
pub mod ffx;
pub mod fsr;
mod fsrfg;
// GDFG: the title's camera from its velocity pass (`MUD_FRAMEGEN_CAMERA`), ported from Mudskipper's AMD engine (2026-12-22).
pub mod fgcamera;
mod mvfg;
/// GDFG, Mudskipper's AMD engine's frame generation as a generator of [`dlssfg`] (ported from Mudskipper's AMD engine).
mod gdfg;
// Intel XeSS frame generation (`CMAC_XESS_FG`, from larp-amd e1a7de8; 2026-12-10).
mod xefg;
// Intel XeSS super resolution as an upscaler (`CMAC_UPSCALER=xess`, from vodka 0.8.1; 2026-12-19).
pub mod xess;
pub mod capture;
/// Diagnostics: textures that pop (`CMAC_POP_WATCH`), the twin of
/// Mudskipper's (the master plan's S4.1, ported 2026-12-06).
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
pub mod console;
pub mod copyback;
#[cfg(feature = "diagnostics")]
mod constcheck;
#[cfg(feature = "diagnostics")]
pub mod passrec;
#[cfg(feature = "diagnostics")]
mod copystat;
/// The diagnostics build's counting allocator, for the binary to wrap its
/// own in.
#[cfg(feature = "diagnostics")]
pub use copystat::Counting;
pub mod descriptor;
pub mod device;
mod draw;
/// The driver's background work and the line about RTSS, once before the world
/// (`CMAC_D3D12_BG_MODE`, `CMAC_RTSS_HINT`; from vodka v0.9.0, ported 2026-12-22).
mod driverwork;
/// Windows' background compiler threads kept beside the title's cores, if asked for (`CMAC_DRIVER_THREADS_ASIDE`; 2026-12-26).
mod aside;
// Two ways of one thing compared within one run (`CMAC_TURNS`; 2026-12-26).
mod turns;
pub use turns::options_lent_by;
/// What the recording threads write to memory of one another at every bind, left out (`CMAC_LEAN_BINDS`; 2026-12-26).
mod lean;
mod perf_flags;
/// The layer's sends ahead of a graphics submission in its own call (`CMAC_FOLD_SENDS`;
/// from wizardslop ca05808, ported 2026-12-10).
mod foldsends;
/// The title's culling chain waits for its pipelines and is never skipped
/// (`CMAC_CULL_FIRST`; from vodka 64253c8 / DropItLikeItsHot, ported 2026-12-10).
mod cullfirst;
pub use perf_flags::opt_fence_wait;
pub mod dxgi;
pub mod fence;
pub mod frame;
mod finals;
// Streamed textures as sharp as their distance asks, at speed and under an upscaler (2026-12-26).
pub mod finer;
pub mod cardzones;
// What the card did in each of the title's frames, for our own low latency wait (after COROQ 1.4.2; 2026-12-24).
mod cardpace;
// The card's clocks stay up behind menus and black screens (recompdev/tequila v0.6.0; 2026-12-24).
mod cardawake;
// Lane rtstate (2026-12-23): `CMAC_RT_STATE_LOG`, how post and water reads stand (measurement only).
mod rtstate;
// The cut plan's tooling items T5, T8, T9 (2026-12-25): `CMAC_CUT_DIAG`, counters and logs only, AMD cards.
mod cutdiag;
// Cut plan PO-K3 (2026-12-25): `CMAC_AMD_BAKE_PROBE`, the bytes the ACES LUT bake reads, counted (AMD cards).
mod bakeprobe;
// Cut plan X13 (2026-12-25): `CMAC_AMD_QUERY_REPORT` (counts) and `CMAC_AMD_QUERY_IDLE_KEEP` (an exact
// cut of the occlusion queries' host segments; on by default on an AMD card since 2026-12-26), AMD cards.
mod queryreport;
mod fillclose;
mod flickerwatch;
mod formatviews;
mod hairtables;
mod halves;
pub mod hdr;
pub mod hwinfo;
// 2026-12-25 (the cut plan's X4a). `cmac translate --host amd-*`: offline translation as an AMD
// card's run makes it; called by that command only.
pub mod offline;
// 2026-12-25 (the cut plan's X12 T6). Mesh programs' output sites read from their host code (the
// G-buffer K3 guard): counted on an AMD card, into the log and the black box.
pub mod meshsites;
// 2026-12-23. The learning library and the self-tuning shaders (the learning plan's §2.2, §2.4):
// which part is on in this run and why, and the tuning's one owner (types only so far).
pub mod new_work;
pub mod tune;
// 2026-12-23. The learning library's area map (A3): where the camera is, lock-free.
pub mod whereabouts;
pub(crate) mod hudless;
mod host;
pub mod nvapi;
mod indirect;
pub mod list;
#[cfg(feature = "diagnostics")]
mod loopreport;
// The F1 menu's Tools buttons, as on Mudskipper (2026-12-07, the user's word:
// Mudskipper's menu items in cmac's menu).
pub mod menutools;
pub mod object;
pub mod overlay;
mod output_mode;
/// The screen's exact rate (vodka v0.9.0, 2026-12-22).
mod outputrate;
pub mod pipeline;
// 2026-12-15: private opt-in bottleneck counters for the local comparison.
mod rev3;
// 2026-12-15: local RTX trials share feedback and diagnostics here.
mod rev4;
// 2026-12-15: independent, opt-in performance trials and per-present diagnostic IDs.
mod rev5;
// 2026-12-15: isolate the new renderer and submission experiments from earlier controls.
mod rev7;
// 2026-12-15. The app and renderer share one opt-in trial profile.
pub mod rev8;
// 2026-12-16. Opt-in RTX throughput comparisons.
mod rev9;
// 2026-12-17. Phase-level records only for the 1.6 diagnostic trial.
mod prep_timeline;

// 2026-12-15: share the parsed, fail-closed trial with the HID reader.
// A mistyped option must leave both the engine and pad in ordinary mode.
pub fn trial_pad_feedback() -> bool {
    rev5::pad()
}
mod primitive;
pub mod query;
pub mod queue;
mod queues;
mod record_stats;
pub mod reflex;
pub mod regions;
// 2026-12-22. Last references to host memory go away from the frame's threads and from creations (vodka v0.9.0).
mod releases;
mod residency;
pub mod resource;
pub mod root;
pub mod rootsize;
mod rec;
// DLSS Ray Reconstruction (vodka 0.8.1, 2026-12-19).
pub mod rr;
// What Beer RR takes from the stock reflections (larp-more-better v0.8.1, 2026-12-22).
pub mod rrhit;
// Beer RR (Raw Reflections; larp-more-better v0.8.1, 2026-12-22).
pub mod rrraw;

/// Tests only: one software-adapter (WARP) device at work in the test
/// process at a time. `d3d10warp.dll` ends the process with an access
/// violation now and then with several devices at work; `rr::convert`'s and
/// `rrraw`'s tests each had a lock of their own, so one of each still ran
/// side by side (3 of 80 parallel runs of the two, 2026-12-25). Held by
/// every test fixture that makes a WARP device, for the device's life.
#[cfg(test)]
pub(crate) static WARP_ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub mod patience;
mod rt;
/// Whether ray tracing is off for this run (`CMAC_RT=off`, read once): every ray of the title's misses.
pub fn rays_off() -> bool {
    rt::off()
}
// Cut plan G-K4 / X10: the phase-78 structure builds on the second host queue (AMD, 2026-12-25).
mod rtq;
// The light estimate for ray tracing Off (2026-12-06): Darner's stand-in for
// the traced indirect light, so players without ray tracing keep lit rooms.
mod light;
mod sampler;
mod sessionwatch;
// 2026-12-22. A line of the program's with each minute's.
pub use sessionwatch::also_each_minute;
pub mod shader_cache;
pub mod shader_replace;
pub mod sharpen;
pub mod smallcard;
/// Fewer workers on a processor of fewer than eight cores (`CMAC_SMALL_CPU`,
/// the twin of `MUD_SMALL_CPU`; the master plan's S3.4, 2026-12-06).
pub mod smallcpu;
mod memory;
mod shadow;
mod safecopy;
// 2026-12-18. `CMAC_SAME_COUNT`: bytes sent to the copy queue again unchanged (a measurement).
mod sameness;
// 2026-12-25. `CMAC_HEAP_SAME`, `CMAC_OBJECT_SAME`: only the bytes the card does not hold go over.
mod same;
// 2026-12-18. `CMAC_FRAME_TRACE`: a line per present to a file (a measurement).
mod frametrace;
/// `CMAC_PACE_EVEN=1` (off unless set): presents called no sooner than a share of their recent median interval (2026-12-18).
mod pace;
// 2026-12-22. `CMAC_PRESENT_QUEUE`: a queue of their own for the presents of the layer's own frame generation
// (LARP More Better v0.8.1, 82a3657, GPL-3.0-or-later; never Streamline's swap chain).
mod present_queue;
// 2026-12-18. `CMAC_THIN_HITCH_MS`: what list translation did in a frame that waited for it (a measurement).
mod thinhitch;
// 2026-12-18. What the layer needs of vodka 0.7.7's translator where a stage was translated by it.
pub mod vodka077;
// 2026-12-22. The same for LARP More Better v0.8.1's translator (`CMAC_SHADER_TRANSLATOR=lmb081`).
pub mod lmb081;
mod staging;
#[cfg(feature = "diagnostics")]
mod nullviews;
#[cfg(feature = "diagnostics")]
mod skinstat;
pub mod signature;
pub mod texevents;
#[cfg(feature = "diagnostics")]
mod pickwatch;
#[cfg(feature = "diagnostics")]
mod texlevels;
pub mod tdr;
mod texture;
// What the heavy background workers call first (`CMAC_CORES_BG`): MiniXS
// (Androtim/MiniXS, GPL-3.0-or-later) c057e8c, v2.1.3-rc.1, 2026-12-11.
mod thread_hooks;
mod titleviews;
pub mod planes;
mod stall;
pub mod streamed;
pub mod tablefill;
/// What a table holds, told by the thread that fills it (`CMAC_TABLES_AT_FILL`; 2026-12-26).
mod tabletold;
/// The title's tables filled by the layer, the first part of the native path (`CMAC_NATIVE`;
/// 2026-12-28).
pub mod nativefill;
/// Buffers' copies kept until something changes where they lie, its second part.
mod nativefind;
mod vmcalls;
mod watch;
pub mod wcheap;
pub mod wcdemand;
#[cfg(feature = "diagnostics")]
mod writers;

pub use host::{
    WindowMessageHandler, alt_enter, dispatch_presenter_message, erase_background, is_title_window,
    on_alt_enter, on_every_report, on_failure, on_frame_batch_stats, on_frame_thread, on_presenter_message, on_report,
    note_title_window, presentation_hwnd, set_borderless, window_destroyed,
};
// The F1 menu's VSync row (from vodka 9ce1d88's `CMAC_VSYNC`, 2026-12-10).
pub use host::set_vsync;
// What ends the run when the shown window is gone or our own window is closed (`cmac-hle` lifecycle's title
// ending). From vodka (skuza-oss/vodka, GPL-3.0-or-later) PR #385, issue #267 (2026-12-12, round 8).
pub use host::on_window_gone;
// `set_output_sizes` from LarpCity (larpcity/larp, GPL-3.0-or-later) #5951 (45c85098): the
// frame-generation size warning names a size `CMAC_RESOLUTION` takes (2026-12-11, round 5 upstream sync).
pub use output_mode::{set_default_present_cap, set_output_sizes, set_present_size};
// For `cmac-hle`'s thread placement to move the heavy background workers to
// the spare cores (MiniXS c057e8c, 2026-12-11; `CMAC_CORES_BG`, off by default).
pub use thread_hooks::{
    background_logical, frame_logical, frame_physical, on_background_thread, set_background_logical, set_frame_mask,
    set_frame_topology,
};
pub use hostmem::title_wc_heap;

/// Whether the host device was made on an NVIDIA card (false before it is).
/// Cmac's settings menu leaves the FSR version out there (2026-12-09, the
/// user: (words left out)).
pub fn card_is_nvidia() -> bool {
    cmac_shader::emit::host_nvidia()
}

pub use titleviews::title_memory_view;
/// For the runtime's changes of mapping (`cmac-hle` xmem): `f`, a call
/// that maps (`unmap` false) or takes away (true) a view of title memory,
/// timed with our own memory-map calls in diagnostics builds.
pub fn mapping_call<T>(unmap: bool, f: impl FnOnce() -> T) -> T {
    let _zone = if unmap {
        cmac_tracy::zone!("title memory: unmap a view")
    } else {
        cmac_tracy::zone!("title memory: map a view")
    };
    vmcalls::timed(f, |_| if unmap { vmcalls::Vm::Unmap } else { vmcalls::Vm::Map })
}
/// The runtime's memory-map calls other than mapping a view into a
/// placeholder and taking one away ([`mapping_call`]).
#[derive(Clone, Copy)]
pub enum MappingCall {
    /// Splitting a placeholder around a range before mapping a view there,
    /// or joining the placeholders a range lies over.
    Split,
}
/// For the runtime's other memory-map calls: `f`, a call of kind `kind`,
/// timed with our own memory-map calls in diagnostics builds; `ok` says
/// whether it did what it was asked (a split that failed is counted apart).
pub fn mapping_call_of<T>(kind: MappingCall, f: impl FnOnce() -> T, ok: impl FnOnce(&T) -> bool) -> T {
    let _zone = match kind {
        MappingCall::Split => cmac_tracy::zone!("title memory: split a placeholder"),
    };
    vmcalls::timed(f, |r| match kind {
        MappingCall::Split if ok(r) => vmcalls::Vm::Split,
        MappingCall::Split => vmcalls::Vm::SplitFailed,
    })
}
/// Diagnostics, for the runtime's changes of mapping: counts `n` under
/// `what` (0 scattered mappings, 1 their pages, 2 their runs of addresses
/// that follow one another, 3 pages mapped where they are shown already,
/// 4 placeholder splits not made as the range was known to be one
/// placeholder, 5 of those mappings failing all the same).
pub fn mapping_note(what: usize, n: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_note(what, n);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (what, n);
}
/// Where a change of title memory's mapping comes from ([`mapping_change`]).
#[derive(Clone, Copy)]
pub enum MappingOrigin {
    /// `XMemMapPhysicalPages` called by `XMemMapPhysicalPagesScatter`, page
    /// by page.
    Scatter,
    /// `XMemMapPhysicalPages` called by the title, returning to `at`; the
    /// title's image is at `image` (0 unknown).
    Title { at: usize, image: usize },
}
/// Diagnostics: one change of title memory's mapping from `origin`, mapping
/// (`map`) or clearing `pages` pages.
pub fn mapping_change(origin: MappingOrigin, map: bool, pages: u64) {
    #[cfg(feature = "diagnostics")]
    vmcalls::mapping_change(origin, map, pages);
    #[cfg(not(feature = "diagnostics"))]
    let _ = (origin, map, pages);
}
pub use watch::{
    ViewShort, kernel_write_begins, kernel_wrote, title_memory_reading, title_memory_remapped,
    title_memory_remapping,
    title_memory_view_again, title_memory_view_call, title_memory_view_cut, title_memory_view_short,
};

pub mod hud_layout;
