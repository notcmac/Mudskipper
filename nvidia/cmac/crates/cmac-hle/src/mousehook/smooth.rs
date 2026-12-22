//! The direct camera's feel at larp-more-better's values (lane inputa, 2026-12-22): the motion
//! smoother, the "looked lately" hold and the timing of the look calls. Pure (no system calls).
//!
//! Ported from larp-more-better v0.8.1 (GPL-3.0), `crates/larp-hle/src/mousehook.rs`
//! (`SmoothMode`, `MotionSmoother`, `same_tick_blend`, `LIVE_US`, `BLEND_US`, `BLEND_MAX_US`,
//! `LOOK_HOLD_US`), and as Mudskipper's AMD engine took it (`mousehook/smooth.rs`, its `code`).
//! Ours: unset is this engine's own feel (no smoothing, the 100 ms live window, the 1.5 ms blend);
//! `CMAC_MOUSE_PORT=1` takes larp-more-better's whole set, `CMAC_MOUSE_CAMERA_SMOOTH` the smoother
//! alone.

/// How long the controller's "looked lately" fields (`+0x8c/+0x90/+0x94`) fade after the mouse
/// stops (150 ms), so the camera's follow springs do not snap `1.0 -> 0.0 -> 1.0` in slow pans.
pub(super) const LOOK_HOLD_US: u64 = 150_000;

/// The timing of the look calls: how long the camera counts as asked for, and when a second look
/// camera gets the first one's motion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Feel {
    /// The camera counts as live while the title asked for it this recently (µs).
    pub(super) live_us: u64,
    /// A second camera within this time gets the same motion, tick or not (µs).
    pub(super) blend_us: u64,
    /// A second camera of the same title tick gets the same motion within this time (µs).
    pub(super) tick_max_us: u64,
    /// The same-tick share always (larp-more-better), not only with the raw input thread.
    pub(super) tick_always: bool,
}

/// This engine's own (2026-12-11, vodka 79a6612): 100 ms live, 1.5 ms blend, the same tick within
/// 50 ms with the raw input thread.
pub(super) const CMAC_FEEL: Feel = Feel { live_us: 100_000, blend_us: 1_500, tick_max_us: 50_000, tick_always: false };
/// larp-more-better v0.8.1's: 350 ms live (a streaming hitch does not drop the turn), 2.5 ms
/// blend, the same tick within 45 ms always.
pub(super) const PORT_FEEL: Feel = Feel { live_us: 350_000, blend_us: 2_500, tick_max_us: 45_000, tick_always: true };

/// Whether `block`'s run of the look at `now` gets the motion the last run (on `last_block`, at
/// `last_us`) was given: another camera within the blend, or of the same title tick (`ticks`: the
/// last run's and this one's, 0 when not read) within the tick's bound, with `by_tick` (the raw
/// input thread) or [`Feel::tick_always`]. From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612
/// (`share_latched`) and larp-more-better v0.8.1 (`same_tick_blend`).
pub(super) fn share_latched(last_block: usize, block: usize, last_us: u64, now: u64, ticks: (u32, u32), by_tick: bool, feel: &Feel) -> bool {
    if last_block == 0 || block == last_block {
        return false;
    }
    let dt = now.saturating_sub(last_us);
    dt < feel.blend_us || ((by_tick || feel.tick_always) && ticks.1 != 0 && ticks.0 == ticks.1 && dt < feel.tick_max_us)
}

/// The smoother's mode (`CMAC_MOUSE_CAMERA_SMOOTH=auto|off|<0.35..1.0>`): a residual carry that
/// keeps the exact total, removes integer-count and frame-interval judder in slow pans, and passes
/// reversals and flicks at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SmoothMode {
    Off,
    Auto,
    Fixed(f32),
}

impl SmoothMode {
    /// `value` when set, else `default` (ours: off; `auto` with `CMAC_MOUSE_PORT`).
    pub(super) fn parse(value: Option<&str>, default: Self) -> Self {
        match value.map(|v| v.trim().to_ascii_lowercase()) {
            None => default,
            Some(v) if v.is_empty() => default,
            Some(v) if v == "auto" || v == "on" || v == "1" => Self::Auto,
            Some(v) if matches!(v.as_str(), "0" | "off" | "false" | "no" | "raw") => Self::Off,
            Some(v) => v
                .parse::<f32>()
                .ok()
                .filter(|a| a.is_finite() && (0.35..=1.0).contains(a))
                .map(|a| if a >= 0.999 { Self::Off } else { Self::Fixed(a) })
                .unwrap_or(Self::Auto),
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::Fixed(_) => "fixed",
        }
    }

    /// The black box's code (events 660, 662): 0 off, 1 auto, 2 fixed with the carry x1000 in
    /// bits 8-23.
    pub(super) fn code(self) -> u64 {
        match self {
            Self::Off => 0,
            Self::Auto => 1,
            Self::Fixed(a) => 2 | (((a * 1000.0).round() as u64 & 0xFFFF) << 8),
        }
    }
}

/// The lossless residual smoother: `sum(emitted) == sum(raw)` to float precision.
#[derive(Debug, Default)]
pub(super) struct MotionSmoother {
    rem_x: f32,
    rem_y: f32,
    prev_emit_x: f32,
    prev_emit_y: f32,
    last_motion_us: u64,
    hold_mag: f32,
}

impl MotionSmoother {
    pub(super) const fn new() -> Self {
        Self { rem_x: 0.0, rem_y: 0.0, prev_emit_x: 0.0, prev_emit_y: 0.0, last_motion_us: 0, hold_mag: 0.0 }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::new();
    }

    fn step_axis(mode: SmoothMode, raw: f32, rem: &mut f32, prev_emit: &mut f32, speed_cps: f32) -> f32 {
        let total = *rem + raw;
        if total == 0.0 {
            *rem = 0.0;
            *prev_emit = 0.0;
            return 0.0;
        }
        let alpha = match mode {
            SmoothMode::Off => 1.0,
            SmoothMode::Auto | SmoothMode::Fixed(_) => {
                // A reversal or a sign flip: all of it at once.
                if (raw != 0.0 && *prev_emit != 0.0 && raw * *prev_emit < 0.0) || (total * *prev_emit < 0.0) {
                    1.0
                } else if raw == 0.0 {
                    // The mouse stopped: flush a sub-count tail so the camera stops dead.
                    if total.abs() < 0.35 { 1.0 } else { 0.85 }
                } else {
                    match mode {
                        SmoothMode::Fixed(a) => a,
                        // 0.78 below 350 counts/s, ramping to 1.0 (no lag) at 900 counts/s.
                        _ => {
                            const LOW_CPS: f32 = 350.0;
                            const HIGH_CPS: f32 = 900.0;
                            const BASE_ALPHA: f32 = 0.78;
                            if speed_cps <= LOW_CPS {
                                BASE_ALPHA
                            } else if speed_cps >= HIGH_CPS {
                                1.0
                            } else {
                                BASE_ALPHA + (speed_cps - LOW_CPS) / (HIGH_CPS - LOW_CPS) * (1.0 - BASE_ALPHA)
                            }
                        }
                    }
                }
            }
        };
        let emit = total * alpha;
        *rem = total - emit;
        if rem.abs() < 1e-4 {
            *rem = 0.0;
        }
        *prev_emit = emit;
        emit
    }

    /// One look call's counts `raw_dx`, `raw_dy`, `dt_us` after the last: the counts to put on the
    /// camera now, and the "looked lately" hold (fading over [`LOOK_HOLD_US`] after the mouse stops).
    pub(super) fn filter(&mut self, mode: SmoothMode, raw_dx: i32, raw_dy: i32, dt_us: u64, now_us: u64) -> (f32, f32, f32) {
        let dt_s = (dt_us.clamp(1_000, 100_000) as f32) * 1e-6;
        let (rx, ry) = (raw_dx as f32, raw_dy as f32);
        let speed_cps = rx.hypot(ry) / dt_s;
        let ex = Self::step_axis(mode, rx, &mut self.rem_x, &mut self.prev_emit_x, speed_cps);
        let ey = Self::step_axis(mode, ry, &mut self.rem_y, &mut self.prev_emit_y, speed_cps);
        let mag = ex.hypot(ey);
        let hold = if mag > 0.01 {
            self.last_motion_us = now_us;
            self.hold_mag = self.hold_mag.max((mag / 6.0).clamp(0.12, 1.0));
            self.hold_mag
        } else if self.last_motion_us != 0 {
            let age = now_us.saturating_sub(self.last_motion_us);
            if age < LOOK_HOLD_US {
                self.hold_mag * (1.0 - age as f32 / LOOK_HOLD_US as f32)
            } else {
                self.hold_mag = 0.0;
                0.0
            }
        } else {
            0.0
        };
        (ex, ey, hold)
    }

    /// Whether part of the counts waits for the next call (for the black box's "carried").
    pub(super) fn carrying(&self) -> bool {
        self.rem_x != 0.0 || self.rem_y != 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoother_parse_defaults_to_the_engines_own_and_takes_larp_more_betters_words() {
        assert_eq!(SmoothMode::parse(None, SmoothMode::Off), SmoothMode::Off);
        assert_eq!(SmoothMode::parse(None, SmoothMode::Auto), SmoothMode::Auto);
        assert_eq!(SmoothMode::parse(Some(" "), SmoothMode::Auto), SmoothMode::Auto);
        assert_eq!(SmoothMode::parse(Some("AUTO"), SmoothMode::Off), SmoothMode::Auto);
        assert_eq!(SmoothMode::parse(Some("raw"), SmoothMode::Auto), SmoothMode::Off);
        assert_eq!(SmoothMode::parse(Some("0.5"), SmoothMode::Off), SmoothMode::Fixed(0.5));
        assert_eq!(SmoothMode::parse(Some("1.0"), SmoothMode::Auto), SmoothMode::Off);
        assert_eq!(SmoothMode::parse(Some("0.1"), SmoothMode::Off), SmoothMode::Auto);
        assert_eq!(SmoothMode::Fixed(0.5).code(), 2 | (500 << 8));
    }

    // From larp-more-better v0.8.1's tests.
    #[test]
    fn smoother_conserves_exact_total_displacement_and_stops_cleanly() {
        let mut s = MotionSmoother::default();
        let inputs = [2, 4, 2, 4, 3, 2, 4, 3, 0, 0, 0, 0, 0];
        let mut total_out = 0.0f32;
        let mut t = 100_000u64;
        for &dx in &inputs {
            total_out += s.filter(SmoothMode::Auto, dx, 0, 25_000, t).0;
            t += 25_000;
        }
        let total_in: f32 = inputs.iter().map(|&v| v as f32).sum();
        assert!((total_out - total_in).abs() < 1e-3, "out={total_out} in={total_in}");
        assert_eq!(s.filter(SmoothMode::Auto, 0, 0, 25_000, t).0, 0.0, "must stop dead-still with zero drift");
        assert!(!s.carrying());
    }

    #[test]
    fn smoother_snaps_immediately_on_direction_reversal_and_fast_flicks() {
        let mut s = MotionSmoother::default();
        let (e1, _, _) = s.filter(SmoothMode::Auto, 4, 0, 25_000, 100_000);
        assert!(e1 < 4.0 && e1 > 2.5, "steady pan lightly smoothed: {e1}");
        let (e2, _, _) = s.filter(SmoothMode::Auto, -5, 0, 25_000, 125_000);
        assert!(((e1 + e2) - (-1.0)).abs() < 1e-4, "reversal conserved: e1={e1} e2={e2}");
        let mut s2 = MotionSmoother::default();
        let (ef, _, _) = s2.filter(SmoothMode::Auto, 30, 0, 25_000, 100_000);
        assert!((ef - 30.0).abs() < 1e-4, "fast flick must have 0 lag: {ef}");
    }

    #[test]
    fn off_passes_every_count_at_once_and_the_hold_fades_over_150_ms() {
        let mut s = MotionSmoother::default();
        let (e, _, hold) = s.filter(SmoothMode::Off, 3, -2, 8_000, 1_000_000);
        assert_eq!(e, 3.0);
        assert!(hold > 0.0);
        let (_, _, half) = s.filter(SmoothMode::Off, 0, 0, 8_000, 1_075_000);
        assert!((half - hold * 0.5).abs() < 1e-4, "{half} {hold}");
        assert_eq!(s.filter(SmoothMode::Off, 0, 0, 8_000, 1_150_000).2, 0.0);
    }

    // From vodka 79a6612 (2026-12-11) and larp-more-better v0.8.1 (`same_tick_blend`).
    #[test]
    fn a_second_camera_shares_the_motion_within_the_blend_or_with_the_tick() {
        let f = &CMAC_FEEL;
        // The same camera never takes the last run's motion again.
        assert!(!share_latched(0x1000, 0x1000, 10_000, 10_500, (500, 500), true, f));
        // Another within 1.5 ms shares, tick or not, switch or not.
        assert!(share_latched(0x1000, 0x2000, 10_000, 11_000, (0, 0), false, f));
        // Another later in the same tick shares only with the switch on.
        assert!(share_latched(0x1000, 0x2000, 10_000, 18_000, (500, 500), true, f));
        assert!(!share_latched(0x1000, 0x2000, 10_000, 18_000, (500, 500), false, f));
        // A new tick, or more than 50 ms on: fresh motion.
        assert!(!share_latched(0x1000, 0x2000, 10_000, 43_333, (500, 533), true, f));
        assert!(!share_latched(0x1000, 0x2000, 10_000, 70_000, (500, 500), true, f));
        // Nothing handed out yet.
        assert!(!share_latched(0, 0x2000, 10_000, 10_100, (500, 500), true, f));
        // larp-more-better's: the same tick always, within 45 ms; 2.5 ms wall-clock fallback.
        let p = &PORT_FEEL;
        assert!(share_latched(0x1000, 0x2000, 0, 12_000, (5000, 5000), false, p));
        assert!(!share_latched(0x1000, 0x2000, 0, 12_000, (5000, 5025), false, p));
        assert!(!share_latched(0x1000, 0x2000, 0, 60_000, (5000, 5000), false, p));
        assert!(share_latched(0x1000, 0x2000, 0, 2_000, (0, 0), false, p));
    }
}
