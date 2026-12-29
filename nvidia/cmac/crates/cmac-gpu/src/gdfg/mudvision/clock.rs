//! The spacing clock: grid, slide count, fraction, early/late, refresh rules; pure (interfaces §1.11, L14).
//! Skeleton: no slides planned.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Display {
    pub refresh_hz: f32,
    pub vrr: bool,
    pub vsync: bool,
    pub tearing: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameTimes {
    pub shown_n: Instant,
    pub sim_step: Duration,
    pub real_interval_ema: Duration,
    pub motion_ready_at: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plan {
    pub targets: Vec<Instant>,
    pub fractions: Vec<f32>,
    pub uses_next_motion: Vec<bool>,
}

/// Slides for this N: count = largest fitting under the refresh cap (step ≥ 1/refresh + 0.3 ms margin;
/// non-VRR: floor(refresh × interval) − 1 on vblanks; real fps ≥ refresh → 0; capped by `cap`).
/// Target k = shown_n + k·step; a_k = (target_k − shown_n) / sim_step; uses_next_motion when its record
/// point is after motion_ready_at.
pub(crate) fn plan(t: &FrameTimes, d: &Display, cap: u8) -> Plan {
    Plan { targets: Vec::new(), fractions: Vec::new(), uses_next_motion: Vec::new() }
}

/// N+1 came early: the slides of `plan` not yet presented are dropped. Late: one more slide at the grid,
/// a ≤ 1 + gapframe::MOST_AHEAD; past 2 sim steps none.
pub(crate) fn late_slide(t: &FrameTimes, d: &Display, now: Instant, shown: usize) -> Option<(Instant, f32)> {
    None
}

/// Record lead: slide card cost p99 (slide::cost_window) + queue start p99 (probe) + 0.3 ms; at least 0.8 ms.
/// Skeleton: zero.
pub(crate) fn lead(cost_p99_us: u32, start_p99_us: u32) -> Duration {
    Duration::ZERO
}

/// Wake: a high-resolution waitable timer to target − 0.3 ms, then a spin (as `wait_for_picture`).
/// Skeleton: returns at once.
pub(crate) fn wait_until(at: Instant) {}
