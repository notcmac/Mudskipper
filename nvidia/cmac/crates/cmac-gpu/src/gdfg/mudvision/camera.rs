//! The camera-ahead pair (M0) and N+1's camera for slide 1 (M2) (interfaces §1.6, L06). Skeleton: no camera.

use super::frame::FrameId;

/// N+1's camera reached the CPU.
pub(crate) fn read_at(qpc: i64, camera: &crate::fgcamera::Camera) {}

/// At N's present: the card time when N's last list finished (stamps End, converted with
/// `cardpace`-style `GetClockCalibration`) paired with N+1's read time; lead = card_end(N) − read(N+1).
/// Every 5 s emits 1005 (lead_p5_us (signed, offset 1<<31), lead_p50_us, negative_frames, frames).
pub(crate) fn at_present(host: &crate::host::Host, n: FrameId) {}

/// M2 slide 1 in camera mode: N+1's camera if it was read after N's and matches N's render size/jitter.
pub(crate) fn next_camera(n: FrameId) -> Option<crate::fgcamera::Camera> {
    None
}

/// The camera jump between N and N+1 (metres, degrees), for gates.rs.
pub(crate) fn jump(n: FrameId) -> Option<(f32, f32)> {
    None
}
