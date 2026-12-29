//! M3 revealed fill (interfaces §1.17, L25). Skeleton: no surfaces.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::frame::FrameId;

/// Copies made by inputs::record_copy.
pub(crate) fn surfaces_for(n: FrameId) -> Option<[ID3D12Resource; 2]> {
    None
}
