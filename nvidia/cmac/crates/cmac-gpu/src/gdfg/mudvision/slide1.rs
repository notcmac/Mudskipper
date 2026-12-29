//! Slide 1 (gap or camera mode) through `gapframe` (interfaces §1.10, L13). Skeleton: not made.

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

use super::frame::FrameId;

/// Slide 1 of N: gap mode = gapframe ahead = a along N's stash; camera mode = the same with N+1's camera
/// (camera::next_camera) as the override. Falls back to gap when no camera.
pub(crate) fn record(list: &ID3D12GraphicsCommandList, n: FrameId, src: &super::SlideSources, a: f32) -> bool {
    false
}
