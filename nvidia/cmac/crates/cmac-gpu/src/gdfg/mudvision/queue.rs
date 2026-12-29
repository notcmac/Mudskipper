//! The HIGH-priority COMPUTE queue that runs only Mud-Vision work and its fence (interfaces §1.5, L04).
//! Skeleton: never made.

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList};

use super::frame::Sent;

/// The HIGH-priority COMPUTE queue that runs only Mud-Vision work (QUEUE=compute or PROBE=compute). Made once.
pub(crate) struct ComputeQueue {
    pub queue: ID3D12CommandQueue,
    pub fence: ID3D12Fence,
    // + allocators ring (L04).
}

pub(crate) fn compute_queue(device: &ID3D12Device) -> Option<&'static ComputeQueue> {
    None
}

impl ComputeQueue {
    /// Waits (on the GPU) for `after` (a `Sent`), runs `record`, signals; returns the sent value.
    pub fn run(&self, after: &[(&ID3D12Fence, Sent)], record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Option<Sent> {
        None
    }
    /// Skeleton: true (nothing in flight).
    pub fn idle(&self, most: std::time::Duration) -> bool {
        true
    }
}
