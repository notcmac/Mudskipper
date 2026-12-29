//! M3 reflections (interfaces §1.17, L24; research note first). Skeleton: no layer.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::frame::FrameId;

pub(crate) fn layer_for(n: FrameId) -> Option<ID3D12Resource> {
    None
}
