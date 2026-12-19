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

#[cfg(windows)]
mod ambient;
mod amdgen;
#[cfg(windows)]
mod lightprobe;
#[cfg(windows)]
mod texlate;
#[cfg(windows)]
mod texstore;
/// Mip levels kept on the card after the pager takes their memory back
/// (`MUD_PAGER_CARD_CACHE`, Stage 5b).
#[cfg(windows)]
mod cardcache;
#[cfg(all(windows, feature = "diagnostics"))]
mod late;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
/// Which heap indices records name, and what the heap holds there
/// (`MUD_SLOT_WATCH`, `MUD_RECORD_INDICES`; diagnostics).
#[cfg(all(windows, feature = "diagnostics"))]
mod slotwatch;
/// Which programs make views from watched heap indices (`MUD_INDEX_PROBE`;
/// read back in diagnostics builds).
#[cfg(windows)]
mod indexprobe;
mod png;
#[cfg(windows)]
mod compose;
/// The shown picture's light (`MUD_EXPOSURE`).
#[cfg(windows)]
mod exposure;
/// The title's window borderless or framed while it runs (`MUD_BORDERLESS`).
#[cfg(windows)]
pub mod window_mode;
pub mod firstperson;
// The NVIDIA engine's F1 rows that hook the game, for this engine (2026-12-18).
pub mod title_options;
pub mod console;
#[cfg(windows)]
mod bigalloc;
/// The title's `XMemAlloc` bytes, for the line of RAM by owner (`MUD_RAM_HEAPS=1`).
#[cfg(windows)]
pub use bigalloc::title_heap_bytes;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
/// Our allocations alive by the code that asked (`MUD_HEAP_SITES`).
#[cfg(all(windows, feature = "diagnostics"))]
mod heapsites;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
/// What writes the memory of textures filled from zeros (`MUD_VOLUME_WRITERS`).
#[cfg(all(windows, feature = "diagnostics"))]
mod volwrite;
/// Pool textures read before a write after the title took them from the
/// undefined layout (`MUD_POOL_READ_FIRST`).
#[cfg(all(windows, feature = "diagnostics"))]
mod poolread;
/// The title's small read-backs as they land (`MUD_READBACK_LOG`).
#[cfg(all(windows, feature = "diagnostics"))]
mod readlog;
#[cfg(windows)]
mod finals;
/// Whether final ranges are on (`MUD_FINALS`).
#[cfg(windows)]
pub use finals::on as finals_on;
#[cfg(windows)]
mod flash;
#[cfg(windows)]
mod reads;
#[cfg(all(windows, feature = "diagnostics"))]
mod flashrec;
#[cfg(windows)]
mod bake;
#[cfg(windows)]
mod cores;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
pub mod dxgi;
#[cfg(windows)]
pub mod external;
pub mod fence;
pub mod frame;
// The launch's times in one line (the loading review, 2026-12-12).
#[cfg(windows)]
pub mod launch;
// NVIDIA's Aftermath (`MUD_AFTERMATH`; U8, 2026-12-07): only in a build with
// the `aftermath` feature.
#[cfg(all(windows, feature = "aftermath"))]
mod aftermath;
// Where the title's frame stands (MUD_FRAME_WAITS; R2-B1, larp's twin,
// 2026-12-06).
pub mod framewaits;
// Full waits around the GI chain's dispatches (MUD_GI_BARRIERS, a test,
// off by default; 2026-12-11).
#[cfg(windows)]
mod gibarrier;
// Frame generation shows the pixels whose sun shadow changed from the real
// frame (MUD_FG_SHADOW_MASK, a test, off by default; 2026-12-11).
#[cfg(windows)]
mod fgcamera;
/// The process's stalls, named by time (always on).
mod gaps;
mod fgshadow;
pub mod titlecalls;
// The game's threads' time on the processor and the pager's changes, per
// frame of the F2 recording (2026-12-13).
pub mod threadcpu;
// What the title's threads wait on, the busiest's per frame of the F2
// recording (MUD_REC_TITLE_WAITS; 2026-12-14).
pub mod titlewaits;
mod refreshcost;
#[cfg(windows)]
pub mod antilag;
// Input-to-present latency, measured (MUD_LATENCY, off by default;
// 2026-12-11).
#[cfg(windows)]
pub mod latency;
// Input latency lowered (MUD_INPUT_LATE, MUD_FRAME_LATENCY; off by default,
// 2026-12-11).
#[cfg(windows)]
pub mod lowlag;
// Presents not held to the screen's refresh (on by default; MUD_PRESENT_CAP=1
// holds them; the user's word, 2026-12-11).
#[cfg(windows)]
mod uncapped;
// NVIDIA Reflex for Mudskipper (MUD_REFLEX, off by default; U8, ported
// from larp 2026-12-07).
#[cfg(windows)]
pub mod reflex;
#[cfg(windows)]
pub mod framegen;
// Gap frames: the last real frame carried on while the next is late
// (MUD_FG_GAP_FILL, 2026-12-12).
#[cfg(windows)]
mod gapframe;
#[cfg(windows)]
mod hudfirst;
#[cfg(windows)]
mod interp;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
/// HDR10 presentation (`MUD_HDR=1`).
#[cfg(windows)]
pub mod hdr;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod port;
#[cfg(windows)]
mod port_cbv;
#[cfg(windows)]
pub mod port_descriptors;
#[cfg(windows)]
mod port_journal;
#[cfg(windows)]
mod land;
/// Textures right as file and DirectStorage reads land (`MUD_LAND_REFRESH`).
#[cfg(windows)]
mod landref;
/// What wrote the memory of textures picked by index found changed late,
/// and the texture cleaner (`MUD_TEX_CLEANER`, 2026-12-13).
#[cfg(windows)]
pub mod texclean;
/// A DirectStorage read was taken that will write title memory there
/// (`MUD_LAND_REFRESH`).
#[cfg(windows)]
pub use landref::coming as title_memory_read_coming;
#[cfg(windows)]
mod ledger;
// A framed window's picture with black bars (MUD_LETTERBOX_WINDOW).
#[cfg(windows)]
mod letterbox;
// Where our line's thread is while off the processor in its work
// (MUD_LINE_WAITS, a diagnostic in every build).
#[cfg(windows)]
mod linewaits;
// Who holds the line and submission locks for long, and what slow list
// calls do (MUD_LOCK_HOLDS, a diagnostic in every build).
#[cfg(windows)]
mod lockholds;
// The constant ring's writes as the title's allocator names them
// (MUD_RING_FROM_TITLE; the loader's `ring_writes` hooks call it).
#[cfg(windows)]
pub mod ringwrites;
pub mod list;
mod live;
// F6 frees or locks the mouse, F8 goes through the vehicle camera's centring,
// as in larp (2026-12-11, the user's request to bring larp's keys to the
// Mudskipper AMD build).
mod playkeys;
pub mod object;
#[cfg(windows)]
pub mod overlay;
pub mod pipeline;
#[cfg(windows)]
mod picked;
#[cfg(windows)]
mod pool;
#[cfg(windows)]
mod poolheap;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
mod primitive;
pub mod query;
pub mod queue;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod residency;
#[cfg(windows)]
pub mod rt;
#[cfg(windows)]
mod commit;
pub mod resource;
pub mod root;
/// Root views' sizes from the engine's setters (`MUD_ROOT_SIZES`).
#[cfg(windows)]
pub mod rootsize;
/// Freed view slots held back from the title's pool (`MUD_SLOT_HOLD`).
#[cfg(windows)]
pub mod slotfree;
/// Steering for scripted walks by the game's depth (`MUD_AUTO_STEER`).
#[cfg(windows)]
pub mod steer;
/// Texture detail by distance on cards of 12 GB or less
/// (`MUD_TEXTURE_DISTANCE`).
#[cfg(windows)]
pub mod texdistance;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod shadow;
#[cfg(windows)]
mod soft;
#[cfg(windows)]
mod tiles;
pub mod signature;
mod switch;
#[cfg(windows)]
mod ab;
/// `MUD_AB`'s word and a switch's bit in it, for code placed in the title's
/// at load (`mudskipper_loader::at_load`).
#[cfg(windows)]
pub use ab::bit_word as ab_bit_word;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
mod texture;
pub mod timeline;
#[cfg(windows)]
pub mod titlewrite;
#[cfg(windows)]
mod upload;
#[cfg(windows)]
mod fit;
/// Views of a texture in another format (`MUD_FORMAT_VIEWS`).
#[cfg(windows)]
mod formatviews;
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
pub mod maker;
#[cfg(windows)]
mod nv;
#[cfg(windows)]
mod vram;
mod peakmem;
// Residency priorities by tier on our heaps (`MUD_HEAP_PRIORITY`, 2026-12-13).
#[cfg(windows)]
mod heap_priority;
/// The engine's reaction near or over the card's budget (`MUD_VRAM_SQUEEZE`).
#[cfg(windows)]
mod squeeze;
/// What the card's unknown memory steps up with (`MUD_VRAM_STEPS`).
#[cfg(windows)]
mod vram_steps;
/// A hard line for the card's memory with tiers (`MUD_VRAM_TIERS`).
#[cfg(windows)]
mod vram_tiers;
/// The loading screen held to a frame rate (`MUD_LOADING_FPS`).
#[cfg(windows)]
mod loading_cap;
#[cfg(windows)]
mod ram;
#[cfg(windows)]
mod others;
/// Other programs' use of the card's memory, for the launcher's check before
/// play (2026-12-06).
#[cfg(windows)]
pub use others::card_users;
#[cfg(windows)]
mod watch;
/// Diagnostics of the waste survey (docs/amd-upgrade/plan-waste.md).
#[cfg(windows)]
mod waste;
/// The title's write-combined heap's events (`MUD_FINALS`), told by
/// `apps/mudskipper`'s detours.
#[cfg(windows)]
pub mod wcheap;
/// Streamed resources' physical chunks (`MUD_STREAMED_FINAL`), told by
/// `apps/mudskipper`'s detours.
#[cfg(windows)]
pub mod streamed;
/// The streaming arena of the layer's pager (`MUD_PAGER`), told by
/// `mudskipper_hle::pager`.
#[cfg(windows)]
pub mod arena;
/// The title's graphics heap fed from its announced writes (`MUD_HEAP_FEED`),
/// told by `apps/mudskipper`'s detours.
#[cfg(windows)]
pub mod heapfeed;
/// The PC FSR profile changed while the title runs (`MUD_LIVE_UPSCALER`),
/// told by `apps/mudskipper`'s detours and asked by the menu.
pub mod upscale_live;
#[cfg(all(windows, feature = "diagnostics"))]
mod watchdraw;
#[cfg(windows)]
mod texback;
/// Readback objects by event (`MUD_READBACK_EVENTS`), told by
/// `apps/mudskipper`'s detours through `wcheap`.
#[cfg(windows)]
mod readbacks;
/// Whether readback objects are taken (`MUD_READBACK_EVENTS`).
#[cfg(windows)]
pub use readbacks::on as readbacks_on;
/// The title's reservations by their console labels, told by
/// `mudskipper_hle`'s `XMemVirtualAlloc`.
#[cfg(windows)]
pub mod reservations;
/// One home for every page: what landing and the compare after the lists
/// are spent on (`MUD_HOME_CENSUS`), and buffers the GPU has alone without
/// final ranges (`MUD_HOME_GPU`).
#[cfg(windows)]
mod home;

#[cfg(windows)]
pub use cores::{
    ahead_of_need, keep_off_slow_cores, keep_with_title_audio, thread_on_slow_core, title_named_processors, title_names_processors,
    title_sets_process_boost,
};
#[cfg(windows)]
pub use host::on_failure;
#[cfg(windows)]
pub use fit::{pc_card_is_full, pc_card_is_small, pc_like_the_tuned_one};
#[cfg(windows)]
pub use hardware::pc_card;
#[cfg(windows)]
pub use nv::ngx::{Texture as NvTexture, Upscale as NvUpscale};

/// NVIDIA only (`nv::ngx`, CNF's NGX path): starts NGX on the host `device`
/// where it is to be used (an NVIDIA card, `MUD_NV_NGX` not `0`); true when
/// it started and offers DLSS. Then DLSS upscales through it
/// ([`nv_ngx_upscale`]), and Streamline is not loaded.
#[cfg(windows)]
pub fn nv_ngx_start(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> bool {
    matches!(nv::ngx::start(device), Some(Ok(_)))
}

/// NVIDIA only: whether DLSS upscales through NGX (started; no evaluation
/// refused).
#[cfg(windows)]
pub fn nv_ngx_upscales() -> bool {
    nv::ngx::upscales()
}

/// NVIDIA only: records DLSS's upscaling of `u` through NGX on `list` (the
/// title's host list, open); false: the caller upscales it its own way.
#[cfg(windows)]
pub fn nv_ngx_upscale(list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList, u: &NvUpscale) -> bool {
    nv::ngx::upscale(list, u)
}

/// The RAM aim's level now (`MUD_RAM_AIM_MB`, `commit`): 0 under the aim
/// (or with it off), 1 over it, 2 more than 1 GiB over, 3 more than 2 GiB
/// over. An atomic load (for `MUD_INFLATE_CACHE_MB`, 2026-12-13).
#[cfg(windows)]
pub fn ram_aim_level() -> u8 {
    commit::aim_level_now()
}

/// Whether `switch` is on now, if it is one of those `MUD_AB` turns on and
/// off while the title runs (`ab`; in release builds too since 2026-12-10).
#[cfg(windows)]
pub fn switched(switch: &str) -> Option<bool> {
    ab::pick(switch)
}

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}

/// `MUD_BORDERLESS=1`: the title's window covers the primary screen
/// without a frame (`mudskipper_hle::modules::lifecycle`), and the picture is
/// shown at its own size in the middle of it, black around it, where it fits
/// (3840x2160 on a 5120x2160 screen: 640 black columns each side); where it
/// does not, it is scaled to the window as without the switch.
/// Changed while the title runs by the menu or Alt+Enter
/// ([`window_mode`]); this is what it is now.
pub fn borderless() -> bool {
    live::BORDERLESS.get()
}

/// Whether the vehicle camera stays where the player left it, no
/// auto-centre (`MUD_NO_AUTO_CENTER=1` from the start, F1 Display while the
/// title runs; `mudskipper_hle::vehicle`).
pub fn no_auto_center() -> bool {
    live::NO_AUTO_CENTER.get()
}

/// The vehicle camera's hook is placed (`mudskipper_hle::vehicle`): F8
/// goes through its centring from now on ([`playkeys`], 2026-12-11).
pub fn auto_center_hooked() {
    playkeys::hooked();
    if live::NO_AUTO_CENTER.get() {
        tracing::info!("vehicle camera auto-centre: off from the start (MUD_NO_AUTO_CENTER)");
    }
}

/// Whether the vehicle camera is held now: the F1 row Vehicle camera stays
/// put, or F8's auto while the mouse turned it in the last 1.5 s
/// (`mudskipper_hle::vehicle`'s hook; 2026-12-11, larp's three modes, the
/// user's request to bring larp's keys to the Mudskipper AMD build).
pub fn vehicle_camera_held() -> bool {
    playkeys::camera_holds()
}

/// The mouse turned the camera (mouse look): F8's auto holds the vehicle
/// camera 1.5 s from now (`mudskipper_hle::modules::gameinput`, 2026-12-11).
pub fn vehicle_camera_mouse_moved() {
    playkeys::mouse_moved();
}

/// Whether the PC-style keyboard and mouse are on, so F6 frees or locks the
/// mouse and the lighting stand-in's F6 gives way
/// (`mudskipper_hle::modules::gameinput`, 2026-12-11, as larp's F6).
pub fn set_f6_mouse_key(on: bool) {
    playkeys::set_mouse_key(on);
}

/// Frames the title has begun (its frame waits that ended), for logs.
pub fn frames_begun() -> u64 {
    frame::current()
}
#[cfg(windows)]
pub use inplace::{title_memory_freeing, title_memory_section, title_memory_section_gone, title_memory_view};
#[cfg(windows)]
pub use soft::{
    Coming, SoftHooks, soft_counts, soft_pages_level, soft_told, title_memory_asking, title_memory_coming, title_memory_leaving, title_memory_soft,
    title_memory_soft_mapped, title_memory_soft_shown, title_memory_there, title_memory_unchanged, use_soft_pages, use_soft_pages_batch,
};
/// DirectStorage's bytes are at an address the title sees them at (counts,
/// diagnostics builds: `late`).
#[cfg(all(windows, feature = "diagnostics"))]
pub use late::landed as title_memory_landed;
#[cfg(windows)]
pub use texback::waiting_now as texback_waiting;
/// A file or DirectStorage read landed in title memory (for the texture
/// pass's looks: what wrote a stale texture; nothing without diagnostics).
#[cfg(windows)]
pub use draw::title_memory_read_into;
/// A DirectStorage read landed in title memory, its bytes there
/// (`MUD_TEX_CLEANER`: the textures picked by index there marked).
#[cfg(windows)]
pub use draw::title_memory_ds_read_into;
/// A file read done within its call: its bytes are in title memory
/// (`MUD_NOTICE_REACH`: the texture pass is told again).
#[cfg(windows)]
pub use draw::title_memory_read_done;
/// `MUD_LEVEL_SWAP_HOLD`: DirectStorage's status entries written once the
/// textures their reads landed in are on the card; a status entry written
/// (`MUD_SLOT_CAUSES`: a batch done). `descriptor::host::swap_hold`.
#[cfg(windows)]
pub use descriptor::host::swap_hold::{
    begin as stream_hold_begin, landed as stream_landed, on as stream_hold_on, ready as stream_hold_ready,
    sort as stream_hold_sort, written as stream_status_written,
};
/// `MUD_LEVEL_MOVE_KEEP`: the loader's hook at the title's texture level
/// mover tells of each move before the texture's slot is written again
/// (`descriptor::host::level_move`).
#[cfg(windows)]
pub use descriptor::host::level_move::entered as level_move_entered;
/// NVIDIA only (`MUD_NV_NONCOHERENT_NO_BACK`): the title's graphics memory
/// not asked to be coherent (`nv::noncoherent`).
#[cfg(windows)]
pub use nv::noncoherent::title_memory as nv_title_memory_noncoherent;
#[cfg(windows)]
pub use port::twin::{private_heap_made, private_heap_wanted};
#[cfg(windows)]
pub use watch::{
    kernel_writing, title_memory_allocated, title_memory_freed, title_memory_reading, title_memory_remapped,
    title_memory_remapping, title_memory_remapping_at, title_memory_splitting, title_memory_unmapping, title_memory_written,
    title_memory_gpu_only, title_memory_gpu_only_wanted, title_memory_streamed, title_memory_write_combined, writing as kernel_will_write,
};
/// Speed item A2 (`MUD_ASK_COLD`): the runtime's own commits and decommits,
/// and the kernel's writes at an asynchronous call's completion.
#[cfg(windows)]
pub use watch::{kernel_will_complete, title_memory_recommitting};
