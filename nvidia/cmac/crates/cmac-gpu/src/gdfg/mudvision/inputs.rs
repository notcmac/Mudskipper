//! The phase-82 copy of N+1's depth and motion (and surfaces for M3), the motion-target check
//! (interfaces §1.7, L10). Skeleton: no targets, no copies.

use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource};

use super::frame::{FrameId, Sent};

/// The title resources slides read, learned per run.
pub(crate) struct Targets {
    pub motion: Option<ID3D12Resource>,
    pub depth: Option<ID3D12Resource>,
    /// M3 fill: albedo, normal (G-buffer MRT 0/1).
    pub surfaces: Vec<ID3D12Resource>,
}

/// draw.rs `velocity_camera` (phase 81's full-screen pass): its render target 0 and depth view's resources.
pub(crate) fn velocity_pass(rt0: &ID3D12Resource, depth: Option<&ID3D12Resource>, gbuffer_rts: &[ID3D12Resource]) {}

/// dlssfg::dispatched (the upscaler's dispatch): FSR's slot 1 (depth) and slot 2 (motion). Compared with
/// what velocity_pass saw; counts for 1008 (motion_matches_fsr, depth_matches_fsr, cut_at_phase, frames).
pub(crate) fn at_dispatch(depth: &ID3D12Resource, motion: &ID3D12Resource, render: [u32; 2]) {}

/// Our textures (ring of 2 slots × {depth R32F, motion RG16F} at render size; + surfaces with FILL).
pub(crate) struct Copies {
    // textures, SRV-ready (L10).
}

pub(crate) fn copies() -> Option<std::sync::MutexGuard<'static, Copies>> {
    None
}

/// host.rs submit, graphics queue: our own list, recorded here and placed after list `gbuffer_end`
/// (phase::gbuffer_end). Copies motion and depth (and surfaces) of frame `id` into slot `id % 2`,
/// bracketing the title's resources with `crate::barriers::bracket(.., ACCESS_COPY_SOURCE)` and putting
/// them back. False: nothing to copy (targets unknown, sizes changed, a mismatch seen this frame) → no
/// slide uses N+1's motion for this frame (counted).
pub(crate) fn record_copy(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, id: FrameId) -> bool {
    false
}

/// The list's group signal arrived (HostList::after_group_signal): mv_ready(id) = sent.
pub(crate) fn copied(id: FrameId, sent: Sent) {}

/// What slides read for frame `id` (the slot's textures, their size, inverted depth, the motion scale).
pub(crate) struct NextMotion {
    pub depth: ID3D12Resource,
    pub motion: ID3D12Resource,
    pub render: [u32; 2],
    pub scale: [f32; 2],
    pub inverted: bool,
    pub ready: Sent,
}

pub(crate) fn next_motion(id: FrameId) -> Option<NextMotion> {
    None
}
