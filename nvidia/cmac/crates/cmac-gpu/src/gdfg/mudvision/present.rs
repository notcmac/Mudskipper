//! Mud-Vision's side of presenting: [`Side`], [`tick`], the waitable wait, present stats (interfaces §1.9, L16).
//! Skeleton: nothing shown, the pacer is never asked to wake.

use super::PresentingMv;
use crate::host::Host;

/// Plan of this N's slides, stats, waitable (L16).
#[derive(Default)]
pub(crate) struct Side {}

impl Side {
    pub(crate) fn at_title_present(&mut self, host: &Host, p: &mut impl PresentingMv) {}
    pub(crate) fn catch_up(&mut self) {}
}

/// The pacer's turn. Asks clock.rs for the next target; when a slide's record point (target − lead) has
/// come and gates::slides_allowed holds: picks slide 1 (slide1.rs) or a slide with N+1's motion
/// (inputs::next_motion ready), records and shows it at its target. Waits on the waitable object (timeout
/// 2 ms, counted) before each Present. Returns the time to sleep. None: not Mud-Vision.
pub(crate) fn tick(p: &mut impl PresentingMv, host: &Host) -> Option<std::time::Duration> {
    None
}

/// Every 5 s: 1006 mudvision_slides, 1009 mudvision_present, 1010 mudvision_spacing.
pub(crate) fn say() {}
