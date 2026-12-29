//! LOWMEM auto, reduced mode, auto-off, memory counts (interfaces §1.14, L19). Skeleton: not allowed.
//! New buffers are plain committed resources of ours; the memory system is not touched.

use super::switches::LowMem;

pub(crate) struct Room {
    pub budget_mb: u32,
    pub used_mb: u32,
    pub free_mb: u32,
    pub card_gb: u32,
}

/// `crate::cardmem::figures()`.
pub(crate) fn room() -> Option<Room> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Full,
    Reduced,
    Off,
}

/// LOWMEM auto: Reduced when free < 600 MB or the card < 12 GB; Off when free < the reduced need
/// (≈70-100 MB) (pure, tested). Reduced: buffers 4, slides ≤ 2, no FILL, SHADOW read in place or off.
/// Skeleton: Off.
pub(crate) fn level(r: &Room, lowmem: LowMem, need_full_mb: u32, need_reduced_mb: u32) -> Level {
    Level::Off
}

/// Sets the level once; Off → OffReason::Memory.
pub(crate) fn decide_at_first_frame() {}

pub(crate) fn allowed() -> bool {
    false
}

/// Every texture Mud-Vision makes is counted.
pub(crate) fn made(bytes: u64) {}

/// 1018 (bytes_made, free_room_mb, level, budget_mb) and 1002 mudvision_state at each change and every 5 s.
pub(crate) fn say_state() {}
