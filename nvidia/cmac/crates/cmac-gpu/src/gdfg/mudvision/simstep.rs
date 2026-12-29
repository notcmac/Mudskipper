//! The title's sim step: hook value or tick gap (interfaces §1.17, L22). Skeleton: not known.

use super::frame::FrameId;

/// Hook value, else the tick gap.
pub(crate) fn step_of(n: FrameId) -> Option<std::time::Duration> {
    None
}

/// Called by the cmac app's new detour.
pub(crate) fn hook_value(us: u32) {}
