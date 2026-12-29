//! M3 shadows (interfaces §1.17, L23). Skeleton: no maps.

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::frame::FrameId;

pub(crate) struct Maps<'a> {
    pub n1: [&'a ID3D12Resource; 2],
    pub n: [&'a ID3D12Resource; 2],
    pub n1_matrix: [[f32; 4]; 4],
    pub n_matrix: [[f32; 4]; 4],
    pub ready: crate::gdfg::mudvision::frame::Sent,
}

/// Via phase::edge: the bound DSV + the CBV matrices (CPU read, as fgcamera).
pub(crate) fn at_cascade_edge(list: &crate::host::HostList, phase: u8) {}

pub(crate) fn maps_for(n: FrameId) -> Option<Maps<'static>> {
    None
}
