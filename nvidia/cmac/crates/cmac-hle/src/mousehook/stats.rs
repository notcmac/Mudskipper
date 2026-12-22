//! Ported from Mudskipper's AMD engine (`crates/mudskipper-hle/src/mousehook/stats.rs`, lane D01,
//! 2026-12-22) by lane inputa (one engine, 2026-12-22): the same counters and payloads, so the
//! black box's detectors 547/548 read either engine's runs.
//!
//! The 1:1 camera's look counters for the black box: a 2 s window of look
//! calls (event 662 `mouse_look`) and of counts dropped (event 664
//! `mouse_drops`). Counters only: one `fetch_add` per raw packet, a few adds
//! per look call under the latch's lock the look path already takes.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use mudskipper_blackbox::payload::{pack_u16x4, pack_u32x2};

/// The window's length.
pub(super) const WINDOW_US: u64 = 2_000_000;
/// A primary call with no counts while a packet came this recently counts as
/// "zero while moving" (the counts were late).
const MOVING_US: u64 = 20_000;

/// Raw packets taken since the last window.
static PKTS: AtomicU64 = AtomicU64::new(0);
/// When the last raw packet came (µs of the hook's clock; 0: never).
static LAST_PKT_US: AtomicU64 = AtomicU64::new(0);
/// Clears that dropped counts, and the counts: unlock / focus (0, 1), wheel (2, 3).
static CLEARS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A raw packet came (from [`super::add_motion`]).
#[inline]
pub(super) fn note_packet(now_us: u64) {
    PKTS.fetch_add(1, Relaxed);
    LAST_PKT_US.store(now_us, Relaxed);
}

/// When the last raw packet came.
#[inline]
pub(super) fn last_packet_us() -> u64 {
    LAST_PKT_US.load(Relaxed)
}

/// Pending counts were dropped (`wheel`: the weapon wheel was open; else the
/// mouse was let go or the window lost the focus). Only drops of counts count.
pub(super) fn note_clear(wheel: bool, counts: u64) {
    if counts == 0 {
        return;
    }
    let at = if wheel { 2 } else { 0 };
    CLEARS[at].fetch_add(1, Relaxed);
    CLEARS[at + 1].fetch_add(counts, Relaxed);
}

/// The process-wide counters a window takes when it rolls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Taken {
    pub(super) pkts: u64,
    pub(super) unlock: (u64, u64),
    pub(super) wheel: (u64, u64),
}

/// Takes (and zeroes) the process-wide counters.
pub(super) fn take_globals() -> Taken {
    Taken {
        pkts: PKTS.swap(0, Relaxed),
        unlock: (CLEARS[0].swap(0, Relaxed), CLEARS[1].swap(0, Relaxed)),
        wheel: (CLEARS[2].swap(0, Relaxed), CLEARS[3].swap(0, Relaxed)),
    }
}

/// One 2 s window of look calls (kept in the camera latch).
#[derive(Debug)]
pub(super) struct Window {
    start_us: u64,
    calls: u64,
    blend_hits: u64,
    zero_moving: u64,
    carried: u64,
    dt_n: u64,
    dt_sum_us: u64,
    dt_min_us: u64,
    dt_max_us: u64,
    max_abs_dx: u64,
    stale: u64,
    stale_counts: u64,
    gap_us: u64,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            start_us: 0,
            calls: 0,
            blend_hits: 0,
            zero_moving: 0,
            carried: 0,
            dt_n: 0,
            dt_sum_us: 0,
            dt_min_us: u64::MAX,
            dt_max_us: 0,
            max_abs_dx: 0,
            stale: 0,
            stale_counts: 0,
            gap_us: 0,
        }
    }
}

/// What a rolled window gives: event 662's payload and aux, and event 664's
/// payload when counts were dropped.
#[derive(Debug, PartialEq)]
pub(super) struct Roll {
    pub(super) look: [u64; 4],
    pub(super) aux: u16,
    pub(super) drops: Option<[u64; 4]>,
}

/// 0.1 ms units, saturating at u16.
fn tenths(us: u64) -> u64 {
    (us / 100).min(u64::from(u16::MAX))
}

impl Window {
    fn begin(&mut self, now_us: u64) {
        if self.start_us == 0 {
            self.start_us = now_us;
        }
    }

    /// A second camera's call of the same tick got the first one's motion.
    pub(super) fn blend(&mut self, now_us: u64) {
        self.begin(now_us);
        self.calls += 1;
        self.blend_hits += 1;
    }

    /// A stale hand-out (look gap of `gap_us` >= LIVE) dropped `counts`.
    pub(super) fn note_stale(&mut self, counts: u64, gap_us: u64) {
        if counts == 0 {
            return;
        }
        self.stale += 1;
        self.stale_counts += counts;
        self.gap_us = self.gap_us.max(gap_us);
    }

    /// A primary call: `dt_us` since the last (0 or stale: no interval),
    /// its raw counts, whether the smoother carried part of them, and when
    /// the last packet came.
    pub(super) fn primary(&mut self, now_us: u64, dt_us: Option<u64>, raw: (i32, i32), carried: bool, last_pkt_us: u64) {
        self.begin(now_us);
        self.calls += 1;
        if raw == (0, 0) {
            if last_pkt_us != 0 && now_us.saturating_sub(last_pkt_us) < MOVING_US {
                self.zero_moving += 1;
            }
        } else {
            self.max_abs_dx = self.max_abs_dx.max(u64::from(raw.0.unsigned_abs()));
        }
        if carried {
            self.carried += 1;
        }
        if let Some(dt) = dt_us.filter(|&d| d > 0) {
            self.dt_n += 1;
            self.dt_sum_us += dt;
            self.dt_min_us = self.dt_min_us.min(dt);
            self.dt_max_us = self.dt_max_us.max(dt);
        }
    }

    /// Whether the window is 2 s old (it then rolls).
    pub(super) fn due(&self, now_us: u64) -> bool {
        self.start_us != 0 && now_us.saturating_sub(self.start_us) >= WINDOW_US
    }

    /// Rolls the window: the events' words, then a fresh window from `now_us`.
    /// `aux`: bit0 the raw thread is up, bits 1-2 the smooth mode.
    pub(super) fn roll(&mut self, now_us: u64, g: Taken, thread_up: bool, smooth_code: u64, tid: u32) -> Roll {
        let (min, avg, max) = match self.dt_sum_us.checked_div(self.dt_n) {
            None => (0, 0, 0),
            Some(avg) => (tenths(self.dt_min_us), tenths(avg), tenths(self.dt_max_us)),
        };
        let look = [
            pack_u32x2(g.pkts.min(u64::from(u32::MAX)), self.calls.min(u64::from(u32::MAX))),
            pack_u32x2(self.blend_hits.min(u64::from(u32::MAX)), self.zero_moving.min(u64::from(u32::MAX))),
            pack_u16x4(min, avg, max, self.max_abs_dx.min(u64::from(u16::MAX))),
            pack_u32x2(u64::from(tid), self.carried.min(u64::from(u32::MAX))),
        ];
        let aux = u16::from(thread_up) | (((smooth_code & 3) as u16) << 1);
        let dropped = self.stale_counts > 0 || g.unlock.1 > 0 || g.wheel.1 > 0;
        let drops = dropped.then(|| {
            [
                pack_u32x2(self.stale.min(u64::from(u32::MAX)), self.stale_counts.min(u64::from(u32::MAX))),
                pack_u32x2(g.unlock.0.min(u64::from(u32::MAX)), g.unlock.1.min(u64::from(u32::MAX))),
                pack_u32x2(g.wheel.0.min(u64::from(u32::MAX)), g.wheel.1.min(u64::from(u32::MAX))),
                self.gap_us,
            ]
        });
        *self = Self { start_us: now_us, ..Self::default() };
        Roll { look, aux, drops }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_rolls_every_2s_with_min_avg_max() {
        let mut w = Window::default();
        let t0 = 1_000_000;
        assert!(!w.due(t0));
        w.primary(t0, Some(10_000), (3, 1), false, 0);
        w.primary(t0 + 10_000, Some(20_000), (-40, 0), true, 0);
        w.primary(t0 + 30_000, Some(30_000), (0, 0), false, 0);
        w.blend(t0 + 30_100);
        assert!(!w.due(t0 + 1_999_999));
        assert!(w.due(t0 + 2_000_000));
        let g = Taken { pkts: 77, ..Taken::default() };
        let r = w.roll(t0 + 2_000_000, g, true, 1, 42);
        assert_eq!(r.look[0], pack_u32x2(77, 4));
        assert_eq!(r.look[1], pack_u32x2(1, 0));
        assert_eq!(r.look[2], pack_u16x4(100, 200, 300, 40));
        assert_eq!(r.look[3], pack_u32x2(42, 1));
        assert_eq!(r.aux, 1 | (1 << 1));
        assert_eq!(r.drops, None);
        // A fresh window from the roll.
        assert!(!w.due(t0 + 2_000_001));
        assert!(w.due(t0 + 4_000_000));
    }

    #[test]
    fn intervals_saturate() {
        let mut w = Window::default();
        w.primary(1, Some(10_000_000), (1, 0), false, 0);
        let r = w.roll(3_000_000, Taken::default(), false, 0, 0);
        assert_eq!(r.look[2], pack_u16x4(65_535, 65_535, 65_535, 1));
    }

    #[test]
    fn zero_moving_counts_only_with_recent_packet() {
        let mut w = Window::default();
        let t = 5_000_000;
        w.primary(t + 5_000, Some(5_000), (0, 0), false, t);
        w.primary(t + 30_000, Some(25_000), (0, 0), false, t);
        w.primary(t + 31_000, Some(1_000), (0, 0), false, 0);
        let r = w.roll(t + 2_100_000, Taken::default(), false, 0, 0);
        assert_eq!(r.look[1], pack_u32x2(0, 1));
    }

    #[test]
    fn drops_event_only_when_counts_dropped() {
        let mut w = Window::default();
        w.primary(1, Some(5_000), (1, 1), false, 0);
        w.note_stale(0, 400_000);
        let r = w.roll(2_000_001, Taken::default(), false, 0, 0);
        assert_eq!(r.drops, None);

        w.note_stale(25, 400_000);
        w.note_stale(5, 380_000);
        let r = w.roll(4_000_001, Taken { unlock: (1, 3), ..Taken::default() }, false, 0, 0);
        assert_eq!(r.drops, Some([pack_u32x2(2, 30), pack_u32x2(1, 3), pack_u32x2(0, 0), 400_000]));

        let r = w.roll(6_000_001, Taken { wheel: (2, 9), ..Taken::default() }, false, 0, 0);
        assert_eq!(r.drops, Some([0, 0, pack_u32x2(2, 9), 0]));
    }

    #[test]
    fn clears_count_only_dropped_counts() {
        // The only test that touches the process-wide counters.
        take_globals();
        note_clear(false, 0);
        note_clear(true, 0);
        note_clear(false, 12);
        note_clear(true, 4);
        let g = take_globals();
        assert_eq!(g.unlock, (1, 12));
        assert_eq!(g.wheel, (1, 4));
    }
}
