//! The spacing clock: grid, slide count, fraction, early/late, refresh rules (interfaces §1.11, L14).
//!
//! Everything here but [`wait_until`] is pure: times in, a plan out. The rules (PLAN.md M2, spacing.md):
//! - The grid is anchored to N's real display time (`shown_n`), never to a free-running clock.
//! - VRR: the step between pictures is at least one refresh period plus a 0.3 ms margin, so a slide never
//!   asks the panel for more than its top rate. Count = floor(interval / min step) − 1, capped.
//! - Non-VRR: the grid sits on vblanks. Count = floor(refresh × interval) − 1, capped; each picture holds a
//!   whole number of vblanks. At 60 Hz and ~51 real fps that is 0: real frames only.
//! - Real fps at or above the refresh rate, a paused title (sim step 0) or an unknown refresh: 0 slides.
//! - `vsync` does not change the count: with it the present waits for the refresh, and the count already
//!   keeps every step at or above one refresh period.
//! - The motion fraction of slide k is its target's distance from N over the title's sim step:
//!   `a_k = (target_k − shown_n) / sim_step`, capped at `1 + gapframe::MOST_AHEAD`. It is never predicted
//!   from N+1's card time.
//! - N+1 early: slides whose target is less than one minimum step before N+1's display are dropped
//!   ([`kept_when_early`]); from the present side, N+1's picture goes one minimum step after the last slide
//!   ([`kept_at`]). N+1 late (past [`overdue_at`]): one more slide on the grid ([`late_slide`]); past 2 sim
//!   steps none.

use std::time::{Duration, Instant};

use crate::gdfg::gapframe::MOST_AHEAD;

/// The most slides per real frame, whatever the menu cap (PLAN.md M2 refresh rules).
pub(crate) const MAX_SLIDES: u8 = 4;
/// Margin above one refresh period between two pictures on a VRR screen.
const VRR_MARGIN: Duration = Duration::from_micros(300);
/// Margin added to the record lead, and the timer's early wake before a target.
const LEAD_MARGIN: Duration = Duration::from_micros(300);
/// The least record lead.
const MIN_LEAD: Duration = Duration::from_micros(800);
/// The wake is set this far before the target; the rest is spun.
const SPIN: Duration = Duration::from_micros(300);
/// Slack on `refresh × interval` so an interval of exactly two periods counts as two.
const VBLANK_SLACK: f64 = 1e-3;
/// Past this many sim steps after N, no slide (late or planned).
const LATE_LIMIT_STEPS: f64 = 2.0;
/// N+1 counts as late only this long after its expected display (its title present's jitter).
pub(crate) const LATE_GRACE: Duration = Duration::from_micros(500);

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // (`vsync`, `tearing`: carried for the plan's rules; `plan` reads `vrr` and the refresh.)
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

impl Plan {
    fn empty() -> Self {
        Plan { targets: Vec::new(), fractions: Vec::new(), uses_next_motion: Vec::new() }
    }

    #[allow(dead_code)] // (L14 addition, used in tests.)
    pub(crate) fn len(&self) -> usize {
        self.targets.len()
    }

    #[allow(dead_code)] // (L14 addition, used in tests.)
    pub(crate) fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }
}

/// The grid for one N: how many slides and the step between pictures.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    count: u8,
    step: Duration,
}

fn period(d: &Display) -> Option<Duration> {
    (d.refresh_hz.is_finite() && d.refresh_hz > 0.0).then(|| Duration::from_secs_f64(1.0 / d.refresh_hz as f64))
}

/// The least time between two shown pictures on this display.
pub(crate) fn min_step(d: &Display) -> Option<Duration> {
    let p = period(d)?;
    Some(if d.vrr { p + VRR_MARGIN } else { p })
}

/// The early-N+1 rule from the present side: N+1's own picture goes no sooner than one minimum step after the
/// last slide was let go (`last_slide`), on a display that shows a picture the moment it is presented (VRR or
/// tearing). With VSync the flip queue already holds it to the next refresh: at once (`now`).
pub(crate) fn kept_at(d: &Display, last_slide: Option<Instant>, now: Instant) -> Instant {
    if !(d.vrr || d.tearing) {
        return now;
    }
    match (last_slide, min_step(d)) {
        (Some(at), Some(step)) => now.max(at + step),
        _ => now,
    }
}

/// When N+1 is overdue: its expected display (`shown_n + real_interval_ema`) plus [`LATE_GRACE`]. Before
/// this no late slide is offered.
pub(crate) fn overdue_at(t: &FrameTimes) -> Instant {
    t.shown_n + t.real_interval_ema + LATE_GRACE
}

fn grid(t: &FrameTimes, d: &Display, cap: u8) -> Option<Grid> {
    let cap = cap.min(MAX_SLIDES);
    let p = period(d)?;
    let interval = t.real_interval_ema;
    // A paused title, no interval yet, real fps at or above the refresh rate, or no slide asked for.
    if cap == 0 || t.sim_step.is_zero() || interval <= p {
        return None;
    }
    if d.vrr {
        let fits = (interval.as_secs_f64() / (p + VRR_MARGIN).as_secs_f64()).floor() as i64 - 1;
        let count = fits.clamp(0, cap as i64) as u8;
        if count == 0 {
            return None;
        }
        Some(Grid { count, step: interval / (count as u32 + 1) })
    } else {
        let vblanks = (interval.as_secs_f64() * d.refresh_hz as f64 + VBLANK_SLACK).floor() as i64;
        let count = (vblanks - 1).clamp(0, cap as i64) as u8;
        if count == 0 {
            return None;
        }
        // Each picture holds a whole number of vblanks, spread over the frame.
        let per = (vblanks / (count as i64 + 1)).max(1) as u32;
        Some(Grid { count, step: p * per })
    }
}

fn fraction(t: &FrameTimes, target: Instant) -> f32 {
    let a = target.saturating_duration_since(t.shown_n).as_secs_f64() / t.sim_step.as_secs_f64();
    (a as f32).min(1.0 + MOST_AHEAD)
}

/// Slides for this N: count = largest fitting under the refresh cap (step ≥ 1/refresh + 0.3 ms margin;
/// non-VRR: floor(refresh × interval) − 1 on vblanks; real fps ≥ refresh → 0; capped by `cap`).
/// Target k = shown_n + k·step; a_k = (target_k − shown_n) / sim_step; uses_next_motion when its record
/// point is after motion_ready_at.
///
/// The record point here is `target − 0.8 ms` (the least [`lead`]); the present side checks N+1's motion
/// again at its real record point, so this flag is the plan's expectation, not a promise.
pub(crate) fn plan(t: &FrameTimes, d: &Display, cap: u8) -> Plan {
    let Some(g) = grid(t, d, cap) else {
        return Plan::empty();
    };
    let limit = t.sim_step.mul_f64(LATE_LIMIT_STEPS);
    let mut p = Plan::empty();
    for k in 1..=g.count as u32 {
        let off = g.step * k;
        if off > limit {
            break;
        }
        let target = t.shown_n + off;
        let record_at = target.checked_sub(MIN_LEAD).unwrap_or(t.shown_n);
        p.targets.push(target);
        p.fractions.push(fraction(t, target));
        p.uses_next_motion.push(t.motion_ready_at.is_some_and(|m| record_at >= m));
    }
    p
}

/// N+1 came early (its display is due at `next_real_at`): how many of `plan`'s slides still go. A slide
/// goes only when it is at least one minimum step (refresh period, plus the margin on VRR) before N+1;
/// the rest, not yet presented, are dropped.
#[allow(dead_code)] // (L14 addition; present.rs lets every slide go when N+1 comes early instead.)
pub(crate) fn kept_when_early(p: &Plan, d: &Display, next_real_at: Instant) -> usize {
    let Some(step) = min_step(d) else {
        return 0;
    };
    p.targets.iter().take_while(|&&target| target + step <= next_real_at).count()
}

/// N+1 came early: the slides of `plan` not yet presented are dropped. Late: one more slide at the grid,
/// a ≤ 1 + gapframe::MOST_AHEAD; past 2 sim steps none.
///
/// `shown` is how many slides of this N are already presented. The late slide is offered only once N+1 is
/// really late (`now` at or past [`overdue_at`]), after all planned slides are shown, and only once (`shown`
/// above the full grid count is past it). Its target is the first grid point at or after N+1's expected
/// display (`shown_n + real_interval_ema`) that is not before `earliest` (the caller's: `now` plus the record
/// lead, and one minimum step after the last slide). The grid is the full one (`MAX_SLIDES`); a plan capped
/// lower still lands on it.
pub(crate) fn late_slide(
    t: &FrameTimes,
    d: &Display,
    now: Instant,
    shown: usize,
    earliest: Instant,
) -> Option<(Instant, f32)> {
    let g = grid(t, d, MAX_SLIDES)?;
    if shown == 0 || shown > g.count as usize || now < overdue_at(t) {
        return None;
    }
    let now = now.max(earliest);
    let limit = t.sim_step.mul_f64(LATE_LIMIT_STEPS);
    let mut k = shown as u32 + 1;
    loop {
        let off = g.step.checked_mul(k)?;
        if off > limit {
            return None;
        }
        let target = t.shown_n + off;
        // A late slide sits at or after N+1's expected display, never inside the planned frame.
        if target >= now && off >= t.real_interval_ema {
            return Some((target, fraction(t, target)));
        }
        k += 1;
    }
}

/// Record lead: slide card cost p99 (slide::cost_window) + queue start p99 (probe) + 0.3 ms; at least 0.8 ms.
pub(crate) fn lead(cost_p99_us: u32, start_p99_us: u32) -> Duration {
    let us = cost_p99_us as u64 + start_p99_us as u64;
    (Duration::from_micros(us) + LEAD_MARGIN).max(MIN_LEAD)
}

/// Wake: a high-resolution waitable timer to target − 0.3 ms, then a spin (as `wait_for_picture`).
pub(crate) fn wait_until(at: Instant) {
    let now = Instant::now();
    if at <= now {
        return;
    }
    if let Some(coarse) = at.checked_sub(SPIN).filter(|&w| w > now) {
        timer::sleep(coarse - now);
    }
    while Instant::now() < at {
        std::hint::spin_loop();
    }
}

#[cfg(windows)]
mod timer {
    use std::cell::RefCell;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, INFINITE, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForSingleObject,
    };

    struct Timer(HANDLE);

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: `self.0` is an exclusively owned valid timer handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    impl Timer {
        fn create() -> Option<Self> {
            // SAFETY: anonymous high-resolution waitable timer; a null return is handled.
            let h = unsafe {
                CreateWaitableTimerExW(
                    std::ptr::null(),
                    std::ptr::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
            };
            if h.is_null() { None } else { Some(Self(h)) }
        }

        fn wait(&self, d: Duration) -> bool {
            let due = -((d.as_nanos() / 100).clamp(1, i64::MAX as u128) as i64);
            // SAFETY: valid timer handle and a non-null `due` pointer.
            if unsafe { SetWaitableTimer(self.0, &due, 0, None, std::ptr::null(), 0) } == 0 {
                return false;
            }
            // SAFETY: valid timer handle armed above.
            unsafe { WaitForSingleObject(self.0, INFINITE) == WAIT_OBJECT_0 }
        }
    }

    thread_local! {
        // Outer None: not tried yet; inner None: the timer could not be made on this thread.
        static TIMER: RefCell<Option<Option<Timer>>> = const { RefCell::new(None) };
    }

    pub(super) fn sleep(d: Duration) {
        let waited = TIMER
            .try_with(|cell| {
                let mut slot = cell.borrow_mut();
                slot.get_or_insert_with(Timer::create).as_ref().is_some_and(|t| t.wait(d))
            })
            .unwrap_or(false);
        if !waited {
            std::thread::sleep(d);
        }
    }
}

#[cfg(not(windows))]
mod timer {
    pub(super) fn sleep(d: std::time::Duration) {
        std::thread::sleep(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(v: f64) -> Duration {
        Duration::from_nanos((v * 1_000_000.0) as u64)
    }

    fn vrr(hz: f32) -> Display {
        Display { refresh_hz: hz, vrr: true, vsync: false, tearing: true }
    }

    fn fixed(hz: f32) -> Display {
        Display { refresh_hz: hz, vrr: false, vsync: true, tearing: false }
    }

    fn times(interval_ms: f64) -> FrameTimes {
        FrameTimes {
            shown_n: Instant::now(),
            sim_step: ms(interval_ms),
            real_interval_ema: ms(interval_ms),
            motion_ready_at: None,
        }
    }

    fn offsets(t: &FrameTimes, p: &Plan) -> Vec<f64> {
        p.targets.iter().map(|x| (*x - t.shown_n).as_secs_f64() * 1000.0).collect()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn vrr_244_at_19ms_gives_three_even_slides() {
        let t = times(19.0);
        let p = plan(&t, &vrr(244.0), 4);
        assert_eq!(p.len(), 3);
        let o = offsets(&t, &p);
        assert!(close(o[0], 4.75) && close(o[1], 9.5) && close(o[2], 14.25), "{o:?}");
        for (f, want) in p.fractions.iter().zip([0.25f32, 0.5, 0.75]) {
            assert!((f - want).abs() < 1e-4, "{:?}", p.fractions);
        }
        // Every step stays above one refresh period plus the margin.
        assert!(o[0] >= 1000.0 / 244.0 + 0.3);
    }

    #[test]
    fn vrr_244_four_only_on_slow_frames() {
        assert_eq!(plan(&times(23.0), &vrr(244.0), 4).len(), 4);
        assert_eq!(plan(&times(21.0), &vrr(244.0), 4).len(), 3);
        // The menu cap and MAX_SLIDES cap it.
        assert_eq!(plan(&times(23.0), &vrr(244.0), 2).len(), 2);
        assert_eq!(plan(&times(60.0), &vrr(244.0), 9).len(), 4);
        assert!(plan(&times(23.0), &vrr(244.0), 0).is_empty());
    }

    #[test]
    fn rt_off_p1_gives_two_slides() {
        // RT-off p1 frame, 15.5 ms (spacing.md §3): three would step at 3.9 ms, below the 244 Hz cap.
        let t = times(15.5);
        let p = plan(&t, &vrr(244.0), 4);
        assert_eq!(p.len(), 2);
        let o = offsets(&t, &p);
        assert!(o[0] >= 1000.0 / 244.0 + 0.3, "{o:?}");
    }

    #[test]
    fn vrr_144_and_60() {
        let t = times(19.0);
        let p = plan(&t, &vrr(144.0), 4);
        assert_eq!(p.len(), 1);
        assert!(close(offsets(&t, &p)[0], 9.5));
        assert!(plan(&times(19.0), &vrr(60.0), 4).is_empty());
        assert_eq!(plan(&times(40.0), &vrr(60.0), 4).len(), 1);
    }

    #[test]
    fn non_vrr_snaps_to_vblanks() {
        // 144 Hz, 19 ms: two vblanks a frame, one slide on the first.
        let t = times(19.0);
        let p = plan(&t, &fixed(144.0), 4);
        assert_eq!(p.len(), 1);
        assert!(close(offsets(&t, &p)[0], 1000.0 / 144.0));
        // 60 Hz at ~51 fps: real frames only.
        assert!(plan(&times(19.6), &fixed(60.0), 4).is_empty());
        // 60 Hz at 30 fps: exactly two vblanks, one slide one vblank in.
        let t = times(1000.0 / 30.0);
        let p = plan(&t, &fixed(60.0), 4);
        assert_eq!(p.len(), 1);
        assert!(close(offsets(&t, &p)[0], 1000.0 / 60.0));
        assert!((p.fractions[0] - 0.5).abs() < 1e-3);
        // 244 Hz fixed at 19 ms: 4 vblanks, 3 slides one vblank apart.
        let t = times(19.0);
        let p = plan(&t, &fixed(244.0), 4);
        assert_eq!(p.len(), 3);
        let per = 1000.0 / 244.0;
        let o = offsets(&t, &p);
        assert!(close(o[0], per) && close(o[1], 2.0 * per) && close(o[2], 3.0 * per), "{o:?}");
        // A lower cap spreads the slide over whole vblanks: 1 slide on vblank 2 of 4.
        let p = plan(&t, &fixed(244.0), 1);
        assert!(close(offsets(&t, &p)[0], 2.0 * per));
    }

    #[test]
    fn vsync_keeps_the_count() {
        for hz in [244.0, 144.0, 60.0] {
            for iv in [15.5, 19.0, 23.0, 40.0] {
                let off = plan(&times(iv), &Display { vsync: false, ..vrr(hz) }, 4).len();
                let on = plan(&times(iv), &Display { vsync: true, ..vrr(hz) }, 4).len();
                assert_eq!(off, on, "{hz} Hz {iv} ms");
            }
        }
    }

    #[test]
    fn no_slides_when_fast_paused_or_unknown() {
        assert!(plan(&times(3.5), &vrr(244.0), 4).is_empty());
        assert!(plan(&times(4.0), &fixed(244.0), 4).is_empty());
        let mut t = times(19.0);
        t.sim_step = Duration::ZERO;
        assert!(plan(&t, &vrr(244.0), 4).is_empty());
        assert!(plan(&times(19.0), &vrr(0.0), 4).is_empty());
        assert!(plan(&times(19.0), &vrr(f32::NAN), 4).is_empty());
    }

    #[test]
    fn fraction_uses_the_sim_step_and_is_capped() {
        // The sim step, not the display interval, is the fraction's denominator.
        let mut t = times(19.0);
        t.sim_step = ms(38.0);
        let p = plan(&t, &vrr(244.0), 4);
        assert!((p.fractions[0] - 0.125).abs() < 1e-4);
        // A sim step far shorter than the display interval: slides past 2 steps are dropped, a capped.
        t.sim_step = ms(5.0);
        let p = plan(&t, &vrr(244.0), 4);
        assert_eq!(p.len(), 2, "{:?}", offsets(&t, &p));
        assert!(p.fractions.iter().all(|&a| a <= 1.0 + MOST_AHEAD));
    }

    #[test]
    fn next_motion_after_its_ready_time() {
        let mut t = times(19.0);
        t.motion_ready_at = Some(t.shown_n + ms(7.0));
        let p = plan(&t, &vrr(244.0), 4);
        assert_eq!(p.uses_next_motion, vec![false, true, true]);
        t.motion_ready_at = None;
        assert_eq!(plan(&t, &vrr(244.0), 4).uses_next_motion, vec![false; 3]);
    }

    #[test]
    fn early_drops_the_slides_too_close() {
        let t = times(19.0);
        let d = vrr(244.0);
        let p = plan(&t, &d, 4);
        assert_eq!(kept_when_early(&p, &d, t.shown_n + ms(19.0)), 3);
        // N+1 at 17 ms: the 14.25 ms slide is 2.75 ms before it, under one step: dropped.
        assert_eq!(kept_when_early(&p, &d, t.shown_n + ms(17.0)), 2);
        assert_eq!(kept_when_early(&p, &d, t.shown_n + ms(5.0)), 0);
        assert_eq!(kept_when_early(&p, &vrr(0.0), t.shown_n + ms(19.0)), 0);
    }

    /// `late_slide` with `earliest` = `now` (no lead, no slide before).
    fn late(t: &FrameTimes, d: &Display, now: Instant, shown: usize) -> Option<(Instant, f32)> {
        late_slide(t, d, now, shown, now)
    }

    #[test]
    fn late_adds_one_slide_on_the_grid() {
        let t = times(19.0);
        let d = vrr(244.0);
        // N+1 not here at 19.5 ms (overdue): the next grid point, 23.75 ms, a = 1.25.
        let (at, a) = late(&t, &d, t.shown_n + ms(19.5), 3).unwrap();
        assert!(close((at - t.shown_n).as_secs_f64() * 1000.0, 23.75));
        assert!((a - 1.25).abs() < 1e-4 && a <= 1.0 + MOST_AHEAD);
        // Only once.
        assert!(late(&t, &d, t.shown_n + ms(24.0), 4).is_none());
        // Past 2 sim steps: none.
        assert!(late(&t, &d, t.shown_n + ms(38.5), 3).is_none());
        // Nothing shown (no slides at this refresh): no late slide either.
        assert!(late(&times(19.6), &fixed(60.0), t.shown_n + ms(30.0), 0).is_none());
        // Paused.
        let mut p = times(19.0);
        p.sim_step = Duration::ZERO;
        assert!(late(&p, &d, p.shown_n + ms(19.5), 3).is_none());
    }

    /// Review 21: no late slide while N+1 is merely due (the plan ran out before its expected display).
    #[test]
    fn late_only_once_next_is_overdue() {
        let t = times(19.0);
        let d = vrr(244.0);
        assert_eq!(overdue_at(&t), t.shown_n + ms(19.0) + LATE_GRACE);
        // Right after slide 3 (13.5 ms), at 18 ms, and on N+1's expected display: none.
        for now in [13.5, 18.0, 19.0, 19.4] {
            assert!(late(&t, &d, t.shown_n + ms(now), 3).is_none(), "{now} ms");
        }
        // Never inside the planned frame, even with a capped plan, once overdue.
        let (at, _) = late(&t, &d, t.shown_n + ms(19.6), 1).unwrap();
        assert!(close((at - t.shown_n).as_secs_f64() * 1000.0, 23.75));
    }

    /// The caller's earliest (lead, one minimum step after the last slide) moves the target along the grid.
    #[test]
    fn late_keeps_to_the_earliest() {
        let t = times(19.0);
        let d = vrr(244.0);
        let now = t.shown_n + ms(19.6);
        let (at, _) = late_slide(&t, &d, now, 3, t.shown_n + ms(24.0)).unwrap();
        assert!(close((at - t.shown_n).as_secs_f64() * 1000.0, 28.5));
        // Past 2 sim steps by the earliest: none.
        assert!(late_slide(&t, &d, now, 3, t.shown_n + ms(38.5)).is_none());
    }

    #[test]
    fn late_after_a_capped_plan() {
        // The menu cap was 1: one slide shown at 9.5 ms on a 3-slide grid; the late slide is the next grid
        // point after now.
        let t = times(19.0);
        let d = vrr(244.0);
        let (at, _) = late(&t, &d, t.shown_n + ms(19.6), 1).unwrap();
        assert!(close((at - t.shown_n).as_secs_f64() * 1000.0, 23.75));
    }

    /// Review 22: N+1's own picture one minimum step after the last slide on VRR/tearing; at once with VSync.
    #[test]
    fn kept_waits_one_step_after_the_last_slide() {
        let t0 = Instant::now();
        let d = vrr(244.0);
        let step = min_step(&d).unwrap();
        // Slide at 13.45 ms, N+1 at 15 ms: held to 13.45 + 4.4 ms.
        let slide = t0 + ms(13.45);
        assert_eq!(kept_at(&d, Some(slide), t0 + ms(15.0)), slide + step);
        // Long enough after: at once.
        assert_eq!(kept_at(&d, Some(slide), t0 + ms(19.0)), t0 + ms(19.0));
        // No slide before it: at once.
        assert_eq!(kept_at(&d, None, t0 + ms(15.0)), t0 + ms(15.0));
        // VSync on a fixed display: the flip queue holds it, not the pacer.
        assert_eq!(kept_at(&fixed(144.0), Some(slide), t0 + ms(15.0)), t0 + ms(15.0));
        // Tearing without VRR still holds (a picture shows the moment it is presented).
        let tear = Display { refresh_hz: 144.0, vrr: false, vsync: false, tearing: true };
        assert_eq!(kept_at(&tear, Some(slide), t0 + ms(15.0)), slide + min_step(&tear).unwrap());
        // Unknown refresh: at once.
        assert_eq!(kept_at(&vrr(0.0), Some(slide), t0 + ms(15.0)), t0 + ms(15.0));
    }

    #[test]
    fn lead_has_a_floor() {
        assert_eq!(lead(0, 0), Duration::from_micros(800));
        assert_eq!(lead(300, 100), Duration::from_micros(800));
        assert_eq!(lead(700, 400), Duration::from_micros(1400));
        assert_eq!(lead(u32::MAX, u32::MAX), Duration::from_micros(2 * u32::MAX as u64 + 300));
    }

    #[test]
    fn wait_until_reaches_the_target() {
        let at = Instant::now() + ms(2.0);
        wait_until(at);
        assert!(Instant::now() >= at);
        // A past target returns at once.
        wait_until(Instant::now() - ms(1.0));
    }
}
