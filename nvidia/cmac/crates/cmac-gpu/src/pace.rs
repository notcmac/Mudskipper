//! `CMAC_PACE_EVEN=1`, off unless set: the title's presents evened out.
//!
//! With no frame-rate cap nothing paces the title: its wait for the flip
//! before each present ends at once (`crate::frame`), and a present sent
//! ahead does not wait for the card. One traced run (a camera turning in
//! play, 9,015 frames) had the card finish its frames evenly, 16.7 to 24.5 ms
//! apart from the 1st to the 99th percentile and 0.4 ms from one to the next
//! at the median, while the presents were called 12.1 to 29.2 ms apart with
//! 10.4 ms from one to the next at the 95th percentile. The title steps its
//! picture by its own time between frames, so its frames stood for uneven
//! steps shown at even times.
//!
//! With the switch a present sent ahead is called no sooner than a target
//! after the one before it was called: [`SHARE`] percent
//! (`CMAC_PACE_EVEN_PCT`, 50 to 100) of the median of the last [`KEEP`] such
//! intervals, and never above the frame clock's interval where a cap holds
//! one. The wait stands in the present, after the frame's last list went to
//! the card and before the swap chain's `Present`, so the card has all of
//! the frame while the title's thread waits. The title gets its present back
//! later, as with a cap; no clock it reads is touched and the picture is the
//! same.
//!
//! A waited interval is the target itself, under the median it came from, so
//! the target cannot rise by its own waits; it can fall to where half of the
//! frames no longer wait. Where the title's side and not the card is the
//! limit, the short frames are stretched and nothing shortens the long ones:
//! the rate then falls by the waits.
//!
//! No wait: while frame generation is set (its presents are paced by what
//! generates), for a present that is not sent ahead, during the start's
//! preparation, before [`KEEP`] intervals are known and where the target
//! would lie outside [`LEAST`] to [`MOST`].

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The intervals the median is of.
const KEEP: usize = 60;
/// Percent of the median, unless `CMAC_PACE_EVEN_PCT` says another.
const SHARE: u64 = 98;
/// No pacing to a target outside these.
const LEAST: Duration = Duration::from_millis(4);
const MOST: Duration = Duration::from_millis(50);

/// Whether presents are evened out (`CMAC_PACE_EVEN=1`; read once).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("CMAC_PACE_EVEN").as_deref() == Ok("1");
        if on {
            tracing::info!(
                "even pacing (CMAC_PACE_EVEN): a present sent ahead is called no sooner than {}% of the median of the last \
                 {KEEP} intervals after the one before (CMAC_PACE_EVEN_PCT); not with frame generation",
                share()
            );
        }
        on
    })
}

/// The share of the median the target is, in percent (read once).
fn share() -> u64 {
    static SHARE_NOW: OnceLock<u64> = OnceLock::new();
    *SHARE_NOW.get_or_init(|| share_of(std::env::var("CMAC_PACE_EVEN_PCT").ok().as_deref()))
}

/// [`share`]'s reading of a value: a whole number from 50 to 100, else [`SHARE`].
fn share_of(value: Option<&str>) -> u64 {
    value.and_then(|v| v.trim().parse::<u64>().ok()).filter(|v| (50..=100).contains(v)).unwrap_or(SHARE)
}

struct State {
    /// When the last present was called (after its wait).
    last: Option<Instant>,
    /// The last intervals between such moments, microseconds, as a ring.
    intervals: [u32; KEEP],
    next: usize,
    known: usize,
}

static STATE: Mutex<State> = Mutex::new(State { last: None, intervals: [0; KEEP], next: 0, known: 0 });

/// Since the last line: presents seen, those that waited, microseconds
/// waited, the longest wait, and the last target (0: none).
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The target for these intervals (microseconds): `share` percent of their
/// median, at most `cap`; none before [`KEEP`] are known or outside
/// [`LEAST`] to [`MOST`].
fn target_of(intervals: &[u32], share: u64, cap: Option<Duration>) -> Option<Duration> {
    if intervals.len() < KEEP {
        return None;
    }
    let mut sorted = intervals.to_vec();
    sorted.sort_unstable();
    let median = u64::from(sorted[sorted.len() / 2]);
    let target = Duration::from_micros(median * share / 100);
    let target = cap.map_or(target, |cap| target.min(cap));
    (LEAST..=MOST).contains(&target).then_some(target)
}

/// A present is about to be called. With `may_wait` (sent ahead, no frame
/// generation, past the start) it first waits out what is left of the
/// target since the last one was called; then the moment is the new last
/// one and its interval is kept. `cap`: the frame clock's interval where a
/// cap holds one.
pub(crate) fn before_present(may_wait: bool, cap: Option<Duration>) {
    if !on() {
        return;
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let target = target_of(&state.intervals[..state.known], share(), cap);
    COUNTS[0].fetch_add(1, Relaxed);
    COUNTS[4].store(target.map_or(0, |t| t.as_micros() as u64), Relaxed);
    if may_wait
        && let (Some(target), Some(last)) = (target, state.last)
    {
        let wait = target.saturating_sub(last.elapsed());
        if !wait.is_zero() {
            crate::frame::pace(wait);
            let us = wait.as_micros() as u64;
            COUNTS[1].fetch_add(1, Relaxed);
            COUNTS[2].fetch_add(us, Relaxed);
            COUNTS[3].fetch_max(us, Relaxed);
            // The hitch line's and the frame trace's frame wait.
            crate::host::note_hitch_us(crate::host::HITCH_FRAME_WAIT, us);
        }
    }
    let now = Instant::now();
    if let Some(last) = state.last.replace(now) {
        let us = now.saturating_duration_since(last).as_micros().min(u128::from(u32::MAX)) as u32;
        let at = state.next;
        state.intervals[at] = us;
        state.next = (at + 1) % KEEP;
        state.known = (state.known + 1).min(KEEP);
    }
}

/// The periodic line: what the pacing did since the last one (nothing
/// without the switch or with no present).
pub(crate) fn line() {
    if !on() {
        return;
    }
    let [presents, waited, us, longest, target] = std::array::from_fn(|i| if i < 4 { COUNTS[i].swap(0, Relaxed) } else { COUNTS[i].load(Relaxed) });
    if presents == 0 {
        return;
    }
    tracing::info!(
        "even pacing (CMAC_PACE_EVEN) since the last line: {presents} presents, {waited} of them waited, {:.2} ms each on \
         average, {:.2} ms the longest, {:.2} ms a present over all; the target now {:.2} ms (0: none)",
        if waited == 0 { 0.0 } else { us as f64 / waited as f64 / 1000.0 },
        longest as f64 / 1000.0,
        us as f64 / presents as f64 / 1000.0,
        target as f64 / 1000.0
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_share_is_98_unless_a_number_from_50_to_100_is_given() {
        assert_eq!(share_of(None), 98);
        assert_eq!(share_of(Some("")), 98);
        assert_eq!(share_of(Some("49")), 98);
        assert_eq!(share_of(Some("101")), 98);
        assert_eq!(share_of(Some(" 90 ")), 90);
        assert_eq!(share_of(Some("100")), 100);
    }

    #[test]
    fn the_target_is_a_share_of_the_median_under_the_cap() {
        // Too few intervals: none.
        assert_eq!(target_of(&[19_000; KEEP - 1], 98, None), None);
        // 40 of 12 ms and 20 of 30 ms: the median is 12 ms.
        let mut swing = [12_000u32; KEEP];
        swing[40..].fill(30_000);
        assert_eq!(target_of(&swing, 98, None), Some(Duration::from_micros(11_760)));
        // An even 19 ms: 98% of it, whatever the order.
        assert_eq!(target_of(&[19_000; KEEP], 98, None), Some(Duration::from_micros(18_620)));
        // Never above a cap's interval; under it the cap changes nothing.
        let cap = Some(Duration::from_micros(16_667));
        assert_eq!(target_of(&[19_000; KEEP], 98, cap), cap);
        assert_eq!(target_of(&[10_000; KEEP], 98, cap), Some(Duration::from_micros(9_800)));
        // Outside 4 to 50 ms: none (a menu at a thousand frames a second, a loading screen).
        assert_eq!(target_of(&[1_000; KEEP], 98, None), None);
        assert_eq!(target_of(&[200_000; KEEP], 98, None), None);
    }

    #[test]
    fn a_waited_interval_lies_under_the_median_it_came_from() {
        // The target of intervals that were all waited to the target is lower again: it
        // cannot rise by its own waits.
        let first = target_of(&[20_000; KEEP], 98, None).unwrap();
        let waited = [first.as_micros() as u32; KEEP];
        assert!(target_of(&waited, 98, None).unwrap() < first);
    }
}
