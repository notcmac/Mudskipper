//! sc-barriers-12 (PLAN.md F0059, step 1 only): how often the memory value watcher
//! (`crate::queue::watch_values`, thread "cmac-value-wait") is the one that finds a queue's value
//! wait met, and how long from the queues first standing at an unmet value (`stands_at_value(true)`,
//! "armed") to that find.
//!
//! The watcher polls every 100 µs while a queue stands at an unmet memory value; when it sees one
//! met it has the queues looked at (`release_held(Releaser::Watcher)`). Most value waits are met by
//! a look of the title's calls or a landing instead. This counts, per one-second frame-rate line:
//! - arms: times the queues went from no unmet value wait to standing at one;
//! - met wakes: times the watcher found one met (each is a `release_held` from the watcher);
//! - arm->met: µs from the arm (or the watcher's last find, while still standing) to the find, max
//!   and sum, read from `Instant` (QueryPerformanceCounter on Windows);
//! - met elsewhere: arms that ended (the queues no longer stand at a value) with no watcher find;
//! - polls: the watcher's 100 µs reads.
//!
//! Only a measurement: the watcher's `try_lock`s stay as they are (PLAN.md: do not make them
//! blocking, the lock holder already looks at the queues), and no wait, sleep or order changes. The
//! AMD-only spin (`CMAC_AMD_VALUE_SPIN`, proposed) is not built: it waits on these counts being
//! above 0 at Normal.
//!
//! On only with the plan's counters (`CMAC_AMD_W0_COUNTERS` on an AMD card, [`super::super::w0::on`]).
//! Off (and on every other card) each hook is one atomic load: no clock read, no atomic write, no
//! line and no event.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;
use std::time::Instant;

/// This item's black-box code (the lane's 764-771): `value_watch`.
pub const CODE: u16 = 765;

/// The counts, one set per process ([`COUNTS`]); a type so the tests can keep their own.
pub(crate) struct Counts {
    /// ns since [`base`] + 1 of the arm (or the last watcher find) the next find is timed from;
    /// 0 when the queues stand at no unmet value.
    armed_at: AtomicU64,
    arms: AtomicU64,
    met: AtomicU64,
    elsewhere: AtomicU64,
    polls: AtomicU64,
    max_us: AtomicU64,
    sum_us: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            armed_at: AtomicU64::new(0),
            arms: AtomicU64::new(0),
            met: AtomicU64::new(0),
            elsewhere: AtomicU64::new(0),
            polls: AtomicU64::new(0),
            max_us: AtomicU64::new(0),
            sum_us: AtomicU64::new(0),
        }
    }

    /// The queues now stand (`true`) or no longer stand (`false`) at an unmet value, at `now_ns`.
    fn stands(&self, on: bool, stands: bool, now_ns: impl FnOnce() -> u64) {
        if !on {
            return;
        }
        if stands {
            self.arms.fetch_add(1, Relaxed);
            self.armed_at.store(now_ns() + 1, Relaxed);
        } else {
            let at = self.armed_at.swap(0, Relaxed);
            if at != 0 && at & FOUND == 0 {
                // Armed and no watcher find since: met by a look of the title's or a landing.
                self.elsewhere.fetch_add(1, Relaxed);
            }
        }
    }

    /// The watcher has read the memory once.
    fn poll(&self, on: bool) {
        if on {
            self.polls.fetch_add(1, Relaxed);
        }
    }

    /// The watcher found a wait met, at `now_ns`: timed from the arm (or its last find), and the
    /// next find timed from this one (the queues may still stand at another value; if not, the
    /// `stands(false)` after the look clears it without counting it elsewhere).
    fn met(&self, on: bool, now_ns: impl FnOnce() -> u64) {
        if !on {
            return;
        }
        let now = now_ns() + 1;
        self.met.fetch_add(1, Relaxed);
        let at = self.armed_at.swap(now | FOUND, Relaxed);
        if at != 0 {
            let us = now.saturating_sub(at & !FOUND) / 1000;
            self.max_us.fetch_max(us, Relaxed);
            self.sum_us.fetch_add(us, Relaxed);
        }
    }

    /// The counts since the last take, reset (the arm itself stays). Off: nothing read or written.
    fn take(&self, on: bool) -> Taken {
        if !on {
            return Taken::NONE;
        }
        Taken {
            arms: self.arms.swap(0, Relaxed),
            met: self.met.swap(0, Relaxed),
            elsewhere: self.elsewhere.swap(0, Relaxed),
            polls: self.polls.swap(0, Relaxed),
            max_us: self.max_us.swap(0, Relaxed),
            sum_us: self.sum_us.swap(0, Relaxed),
        }
    }
}

static COUNTS: Counts = Counts::new();

/// The top bit of `armed_at`: the time there is the watcher's last find, not an arm (so the
/// `stands(false)` after its look is not counted as met elsewhere).
const FOUND: u64 = 1 << 63;

/// The clock's start, for ns in an atomic.
fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn now_ns() -> u64 {
    base().elapsed().as_nanos() as u64
}

#[inline]
fn on() -> bool {
    super::super::w0::on()
}

/// Hook (`queue::stands_at_value`, after the word changes): the queues now stand, or no longer
/// stand, at an unmet memory value.
#[inline]
pub fn stands(stands: bool) {
    COUNTS.stands(on(), stands, now_ns);
}

/// Hook (`queue::watch_values`, after its 100 µs sleep): one read of the memory.
#[inline]
pub fn poll() {
    COUNTS.poll(on());
}

/// Hook (`queue::watch_values`, `if met {`): the watcher found a value wait met.
#[inline]
pub fn met() {
    COUNTS.met(on(), now_ns);
}

/// A second's counts, as [`take`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub arms: u64,
    pub met: u64,
    pub elsewhere: u64,
    pub polls: u64,
    pub max_us: u64,
    pub sum_us: u64,
}

impl Taken {
    const NONE: Self = Self { arms: 0, met: 0, elsewhere: 0, polls: 0, max_us: 0, sum_us: 0 };

    /// Anything happened.
    pub fn any(&self) -> bool {
        self.arms + self.met + self.elsewhere + self.polls > 0
    }

    /// Mean arm->met µs over the met wakes.
    pub fn mean_us(&self) -> u64 {
        self.sum_us.checked_div(self.met).unwrap_or(0)
    }
}

/// The counts since the last frame-rate line, reset. Off: nothing is read or written.
pub fn take() -> Taken {
    COUNTS.take(on())
}

/// The black box's four words: (met wakes, arms), (arm->met max µs, sum µs), (met elsewhere,
/// polls), (frames in the interval, 0). `aux`: met wakes, at most 0xFFFF.
pub fn words(frames: f64, t: &Taken) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let frames = if frames.is_finite() && frames > 0.0 { frames.round() as u64 } else { 0 };
    (
        t.met.min(0xFFFF) as u16,
        [pack(t.met, t.arms), pack(t.max_us, t.sum_us), pack(t.elsewhere, t.polls), pack(frames, 0)],
    )
}

/// The line's text.
pub fn line(frames: f64, t: &Taken) -> String {
    format!(
        "value watcher: met wakes {}, arm->met µs max {} (mean {} µs); arms {}, met by another look {}, \
         polls {} over {:.0} frames (CMAC_AMD_W0_COUNTERS; sc-barriers-12)",
        t.met,
        t.max_us,
        t.mean_us(),
        t.arms,
        t.elsewhere,
        t.polls,
        frames
    )
}

/// Hook (`host.rs`, the frame-rate line, after `late_line(frames)`): the second's line and the
/// black box's `value_watch` (765), when anything was counted. Off: nothing.
pub fn second(frames: f64) {
    let t = take();
    if !t.any() {
        return;
    }
    tracing::info!(met = t.met, max_us = t.max_us, arms = t.arms, "{}", line(frames, &t));
    if mudskipper_blackbox::running() {
        let (aux, p) = words(frames, &t);
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_on_another_card_nothing_is_counted() {
        // Another card: off whatever the environment says.
        assert!(!crate::amd_speed::test_card(false, on));
        let c = Counts::new();
        let mut read = false;
        c.stands(false, true, || {
            read = true;
            5
        });
        c.poll(false);
        c.met(false, || {
            read = true;
            9
        });
        c.stands(false, false, || 0);
        assert!(!read, "off: no clock read");
        for a in [&c.armed_at, &c.arms, &c.met, &c.elsewhere, &c.polls, &c.max_us, &c.sum_us] {
            assert_eq!(a.load(Relaxed), 0);
        }
        // Off, the take touches no count and gives nothing.
        c.met.store(3, Relaxed);
        assert_eq!(c.take(false), Taken::NONE);
        assert_eq!(c.met.load(Relaxed), 3);
        assert!(!Taken::NONE.any());
    }

    #[test]
    fn arm_then_watcher_find_is_timed_and_rearmed() {
        let c = Counts::new();
        c.stands(true, true, || 1_000_000);
        c.poll(true);
        c.poll(true);
        // Found 250 µs after the arm.
        c.met(true, || 1_250_000);
        // Still standing: the next find is timed from the last one (40 µs).
        c.met(true, || 1_290_000);
        // The look after it: no longer standing; not counted as met elsewhere.
        c.met(true, || 1_300_000);
        c.stands(true, false, || 0);
        let t = c.take(true);
        assert_eq!(t, Taken { arms: 1, met: 3, elsewhere: 0, polls: 2, max_us: 250, sum_us: 300 });
        assert_eq!(t.mean_us(), 100);
        assert_eq!(c.take(true), Taken::NONE);
    }

    #[test]
    fn an_arm_ended_by_another_look_counts_elsewhere() {
        let c = Counts::new();
        c.stands(true, true, || 10);
        c.stands(true, false, || 0);
        c.stands(true, false, || 0);
        let t = c.take(true);
        assert_eq!((t.arms, t.met, t.elsewhere, t.max_us), (1, 0, 1, 0));
        // A find with no arm (a race with the clear): counted, not timed.
        c.met(true, || 50);
        assert_eq!(c.take(true), Taken { met: 1, ..Taken::NONE });
    }

    #[test]
    fn words_and_line() {
        let t = Taken { arms: 4, met: 2, elsewhere: 2, polls: 30, max_us: 350, sum_us: 500 };
        let (aux, p) = words(59.6, &t);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, 2);
        assert_eq!(un(p[0]), [2, 4]);
        assert_eq!(un(p[1]), [350, 500]);
        assert_eq!(un(p[2]), [2, 30]);
        assert_eq!(un(p[3]), [60, 0]);
        assert_eq!(
            line(60.0, &t),
            "value watcher: met wakes 2, arm->met µs max 350 (mean 250 µs); arms 4, met by another look 2, \
             polls 30 over 60 frames (CMAC_AMD_W0_COUNTERS; sc-barriers-12)"
        );
        assert_eq!(words(f64::NAN, &Taken::NONE).1[3], 0);
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE), Some("speed plan: pieces-host"));
    }
}
