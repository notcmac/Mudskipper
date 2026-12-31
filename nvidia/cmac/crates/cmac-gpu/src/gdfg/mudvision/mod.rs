//! Mud-Vision: while the card draws real frame N+1, small "slide" frames warp N's final picture (post-upscale,
//! without the HUD) toward N+1 and are shown on a steady clock; N+1 is shown the moment it is done. Not
//! interpolation: N is never held back. AMD only (vendor 0x1002), behind `CMAC_AMD_MUDVISION` (off by default)
//! and its `CMAC_AMD_MUDVISION_*` sub-switches ([`switches`]); on any other card every switch reads off and
//! nothing here runs. GDFG's own behaviour is unchanged when Mud-Vision is off.
//!
//! The interfaces and the lane split are in `research/lookahead/interfaces.md` (§1); each submodule names its
//! section. This file and [`events`] are the skeleton's and stay as they are; every other file starts inert
//! (`None`/`false`/no-op, every switch off) and is filled in by its own lane.

pub(crate) mod back;
pub(crate) mod camera;
pub(crate) mod capture;
pub(crate) mod cardgrid;
pub(crate) mod clock;
pub(crate) mod edges;
pub(crate) mod events;
pub(crate) mod fill;
pub(crate) mod frame;
pub(crate) mod gapahead;
pub(crate) mod gates;
pub(crate) mod inputcam;
pub(crate) mod inputs;
pub(crate) mod masks;
pub(crate) mod memory;
pub(crate) mod phase;
pub(crate) mod present;
pub(crate) mod probe;
pub(crate) mod queue;
pub(crate) mod reflect;
pub(crate) mod shadow;
pub(crate) mod simstep;
pub(crate) mod slide;
pub(crate) mod slide1;
pub(crate) mod slidecap;
pub(crate) mod stamps;
pub(crate) mod steady;
pub(crate) mod switches;
pub(crate) mod twosided;
/// A CPU twin of the warp maths for the slide shader's tests (L30).
#[cfg(test)]
mod twin;

// (Unused until the lanes call through it.)
#[allow(unused_imports)]
pub(crate) use switches::{Config, config, on};

use windows::Win32::Graphics::Direct3D12::{ID3D12Fence, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// Why Mud-Vision is off although asked (aux of event 1002).
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OffReason {
    None = 0,
    NotAmd = 1,
    NotGdfg = 2,
    NotThin = 3,
    Memory = 4,
    NoPresentQueue = 5,
    PassesFailed = 6,
    ChainRefused = 7,
    XessFg = 8,
}

/// For [`present`], which cannot see `crate::dlssfg`'s privates: what a slide needs of N (interfaces §1.9).
/// Defined here so `dlssfg.rs` (L15), [`present`] (L16) and [`slide1`] (L13) share one frozen definition;
/// `dlssfg.rs` may re-export it.
#[allow(dead_code)] // (§1.9 interface: `out_index`, `format`, `has_ui_plane` are not read by any slide path yet.)
pub(crate) struct SlideSources<'a> {
    pub kept: &'a ID3D12Resource,
    pub hudless: Option<&'a ID3D12Resource>,
    pub out: &'a ID3D12Resource,
    pub out_index: u8,
    pub size: [u32; 2],
    pub format: DXGI_FORMAT,
    pub has_ui_plane: bool,
    /// N's GDFG stash id.
    pub stash_game: u64,
}

/// The narrow view of `dlssfg`'s `Presenting` that [`present`] uses (interfaces §1.9); `dlssfg.rs` implements it.
pub(crate) trait PresentingMv {
    fn sources(&self) -> Option<SlideSources<'_>>;
    /// The frame the next [`PresentingMv::show_kept`] / [`PresentingMv::show_slide`] / [`PresentingMv::sources`] are of
    /// (the card grid's picture ring keeps 3 frames' pictures; None: the latest, as without it).
    fn use_frame(&mut self, n: Option<frame::FrameId>);
    fn show_slide(&mut self, host: &crate::host::Host, k: u8) -> Option<(std::time::Instant, i32)>;
    fn show_kept(&mut self, host: &crate::host::Host) -> Option<(std::time::Instant, i32)>;
    /// `fence`, `sent`.
    fn our_fence(&self) -> (&ID3D12Fence, u64);
    fn present_queue(&self) -> Option<&crate::present_queue::PresentQueue>;
    #[allow(dead_code)] // (§1.9 interface: no slide path asks the window yet.)
    fn window(&self) -> ([u32; 2], DXGI_FORMAT);
    fn focused(&self) -> bool;
    /// The swap chain's presentation mode (`IDXGISwapChainMedia::GetFrameStatisticsMedia`'s composition mode + 1:
    /// 1 composed by the desktop compositor, 2 overlay, 3 none; 0 not read). For 1022 aux 4 (2026-12-29: a topmost
    /// overlay made every flight composed; PresentMon is not needed to tell).
    fn presentation_mode(&self) -> u8;
}
