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
#[cfg(windows)]
mod lightprobe;
#[cfg(windows)]
mod texlate;
#[cfg(windows)]
mod texstore;
#[cfg(all(windows, feature = "diagnostics"))]
mod late;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
mod png;
#[cfg(windows)]
mod compose;
pub mod console;
#[cfg(windows)]
mod bigalloc;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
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
#[cfg(windows)]
pub mod framegen;
#[cfg(windows)]
mod interp;
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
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
#[cfg(windows)]
mod ledger;
pub mod list;
mod live;
pub mod object;
#[cfg(windows)]
pub mod overlay;
pub mod pipeline;
#[cfg(windows)]
mod picked;
#[cfg(windows)]
mod pool;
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
mod commit;
pub mod resource;
pub mod root;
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
#[cfg(all(windows, feature = "diagnostics"))]
mod ab;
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
#[cfg(windows)]
mod hardware;
#[cfg(windows)]
pub mod maker;
#[cfg(windows)]
mod nv;
#[cfg(windows)]
mod vram;
#[cfg(windows)]
mod others;
/// Other programs' use of the card's memory, for the launcher's check before
/// play (2026-12-06).
#[cfg(windows)]
pub use others::card_users;
#[cfg(windows)]
mod watch;
#[cfg(all(windows, feature = "diagnostics"))]
mod watchdraw;
#[cfg(windows)]
mod texback;

#[cfg(windows)]
pub use cores::{title_named_processors, title_names_processors};
#[cfg(windows)]
pub use host::on_failure;
#[cfg(windows)]
pub use fit::{pc_card_is_small, pc_like_the_tuned_one};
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

/// Whether `switch` is on now, if it is one of those `MUD_AB` turns on and
/// off while the title runs (`ab`).
#[cfg(all(windows, feature = "diagnostics"))]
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
pub fn borderless() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| switch::on("MUD_BORDERLESS"))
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
/// NVIDIA only (`MUD_NV_NONCOHERENT_NO_BACK`): the title's graphics memory
/// not asked to be coherent (`nv::noncoherent`).
#[cfg(windows)]
pub use nv::noncoherent::title_memory as nv_title_memory_noncoherent;
#[cfg(windows)]
pub use port::twin::{private_heap_made, private_heap_wanted};
#[cfg(windows)]
pub use watch::{
    kernel_writing, title_memory_allocated, title_memory_freed, title_memory_reading, title_memory_remapped,
    title_memory_remapping, title_memory_splitting, title_memory_unmapping, title_memory_written,
    title_memory_gpu_only, title_memory_streamed, title_memory_write_combined, writing as kernel_will_write,
};
