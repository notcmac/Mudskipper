//! M4 input camera (interfaces §1.17, L26). Skeleton: the taps do nothing, no rotation.

/// Tap in cmac-hle mousehook.rs beside framewarp's; inert when off.
pub fn record_mouse_counts(dx: i32, dy: i32) {}

/// Tap at mousehook.rs:314.
pub fn mark_consumed(scale: [f32; 2]) {}

/// Yaw/pitch since N+1's read, capped, blended.
pub(crate) fn rotation_for(at: std::time::Instant) -> Option<[f32; 2]> {
    None
}
