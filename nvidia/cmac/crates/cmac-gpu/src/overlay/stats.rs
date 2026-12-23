//! The one record of the title's frames that every performance view reads (2026-12-22): F3's
//! small panel and its medium one, the FPS counter and the settings menu's performance page. It
//! is kept by `super::perf`'s sampler while any of them shows.
//!
//! Before, the small panel kept a minute of frames of its own (`super::painted`) and the medium
//! one another, so the average and the lows started again at each press of F3. And a record left
//! alone for a while (the menu's page closed, or the small panel shown) took the whole wait as one
//! frame when it was fed again: the rate fell to about 0 for a second, and the average, the lows
//! and the longest frame stayed wrong until a minute of new frames had gone by.
//!
//! A wait is not a frame. The sampler starts a record anew ([`Record::new`]) at the first frame
//! after it stopped counting them, and when more than [`PAUSE`] lies between two frames
//! ([`Record::paused`]: a load, the window left).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The frames the average, the lows and the longest frame are of: the last minute's.
const LOWS_OVER_MS: f64 = 60_000.0;
/// More than this between two frames is a pause, not a frame.
pub(super) const PAUSE: Duration = Duration::from_secs(2);

/// The title's frames of the last minute.
pub(super) struct Record {
    /// When the last frame ended (the record's start, before the first).
    last: Instant,
    /// The times (ms) of the last [`LOWS_OVER_MS`] of frames, oldest first, and their sum (an
    /// f64: an f32 that times are added to and taken from for hours drifts).
    minute: VecDeque<f32>,
    minute_ms: f64,
}

impl Record {
    /// A record that starts at `now`: the first frame it counts is the one that ends next.
    pub(super) fn new(now: Instant) -> Record {
        Record { last: now, minute: VecDeque::new(), minute_ms: 0.0 }
    }

    /// Whether a pause lies before a frame that ends at `now`: it is not one of this record's.
    pub(super) fn paused(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last) > PAUSE
    }

    /// Counts the frame that ends at `now`; its time (ms).
    pub(super) fn frame(&mut self, now: Instant) -> f32 {
        let ms = now.saturating_duration_since(self.last).as_secs_f32() * 1000.0;
        self.last = now;
        self.minute.push_back(ms);
        self.minute_ms += f64::from(ms);
        while self.minute.len() > 1 && self.minute_ms - f64::from(self.minute[0]) >= LOWS_OVER_MS {
            self.minute_ms -= f64::from(self.minute.pop_front().unwrap_or(0.0));
        }
        ms
    }

    /// The newest frames that together took `over_ms` or more (all of them, before there is
    /// that much): how many, and the sum of their times (ms). By time and not by a count of
    /// frames: the last second's rate was of the graph's 120 frames at most, which is less than
    /// a second above 120 frames a second.
    pub(super) fn last_frames(&self, over_ms: f32) -> (usize, f32) {
        let (mut n, mut sum) = (0usize, 0.0f32);
        for &ms in self.minute.iter().rev() {
            if sum >= over_ms {
                break;
            }
            (n, sum) = (n + 1, sum + ms);
        }
        (n, sum)
    }

    /// The newest `most` frames' times (ms), oldest first.
    pub(super) fn newest(&self, most: usize) -> Vec<f32> {
        self.minute.iter().skip(self.minute.len().saturating_sub(most)).copied().collect()
    }

    /// The last minute's mean frame time (ms); none before a frame was counted.
    pub(super) fn average(&self) -> Option<f32> {
        (!self.minute.is_empty()).then(|| (self.minute_ms / self.minute.len() as f64) as f32)
    }

    /// How the last minute's frames are spread: as many of them in each of `bins` steps from 0
    /// to `top` ms (the last one holds the longer ones too), and the share of them that took no
    /// more than each of `limits` ms. None before 100 frames were counted, as the lows.
    pub(super) fn spread<const N: usize>(&self, bins: usize, top: f32, limits: [f32; N]) -> Option<(Vec<u32>, [f32; N])> {
        if self.minute.len() < 100 || bins == 0 || top <= 0.0 {
            return None;
        }
        let (mut counts, mut under) = (vec![0u32; bins], [0u32; N]);
        let each = bins as f32 / top;
        for &ms in &self.minute {
            counts[((ms * each) as usize).min(bins - 1)] += 1;
            for (n, limit) in under.iter_mut().zip(limits) {
                *n += u32::from(ms <= limit);
            }
        }
        let all = self.minute.len() as f32;
        Some((counts, under.map(|n| n as f32 / all)))
    }

    /// The last minute's lows and longest frame ([`super::perf::frame_lows`]).
    pub(super) fn lows(&self) -> Option<[f32; 3]> {
        super::perf::frame_lows(self.minute.iter().copied())
    }
}

/// The newest frames' times, for the lines the card draws at every present (`super::stage`, F3's
/// graph and the one in the F1 menu's header; 2026-12-22): written by the title's present alone
/// and read by whichever thread presents, with no lock. A reader may meet one value newer than
/// the count it read; that is a frame's time all the same.
pub(super) mod newest {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    use std::time::Instant;

    /// The most a line shows, and a few more for one that was read as they came.
    const KEPT: usize = 512;
    static TIMES: [AtomicU32; KEPT] = [const { AtomicU32::new(0) }; KEPT];
    /// How many were counted since the record began.
    static COUNTED: AtomicU64 = AtomicU64::new(0);
    /// When the last one ended, in microseconds since the first ask.
    static ENDED: AtomicU64 = AtomicU64::new(0);

    fn micros(now: Instant) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        now.saturating_duration_since(*START.get_or_init(|| now)).as_micros() as u64
    }

    /// The record begins anew: what was counted before is not part of its line.
    pub(in crate::overlay) fn begin() {
        COUNTED.store(0, Ordering::Release);
    }

    /// A frame of `ms` ended at `now`.
    pub(in crate::overlay) fn push(ms: f32, now: Instant) {
        let n = COUNTED.load(Ordering::Relaxed);
        TIMES[n as usize % KEPT].store(ms.to_bits(), Ordering::Relaxed);
        ENDED.store(micros(now), Ordering::Relaxed);
        COUNTED.store(n + 1, Ordering::Release);
    }

    /// The times (ms) of the newest `most` frames, oldest first, and how long ago (ms) the last
    /// of them ended.
    pub(in crate::overlay) fn read(most: usize, now: Instant) -> (Vec<f32>, f32) {
        let n = COUNTED.load(Ordering::Acquire);
        let many = (most as u64).min(n).min(KEPT as u64 - 8);
        let times = (n - many..n).map(|i| f32::from_bits(TIMES[i as usize % KEPT].load(Ordering::Relaxed))).collect();
        (times, micros(now).saturating_sub(ENDED.load(Ordering::Relaxed)) as f32 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line's times are the newest, oldest first, however many went by.
    #[test]
    fn the_newest_times_are_read_in_order() {
        let t0 = Instant::now();
        newest::begin();
        assert!(newest::read(240, t0).0.is_empty());
        for i in 0..1300u32 {
            newest::push(i as f32, t0 + Duration::from_millis(u64::from(i)));
        }
        let (times, since) = newest::read(240, t0 + Duration::from_millis(1304));
        assert_eq!(times, (1060..1300).map(|i| i as f32).collect::<Vec<_>>());
        assert!((since - 5.0).abs() < 0.01, "{since}");
        newest::begin();
        newest::push(7.0, t0);
        assert_eq!(newest::read(240, t0).0, [7.0]);
    }

    #[test]
    fn the_spread_counts_every_frame_once() {
        let t0 = Instant::now();
        let mut r = Record::new(t0);
        let end = feed(&mut r, t0, 99, 10.0);
        assert_eq!(r.spread(10, 50.0, [16.7]), None);
        let end = feed(&mut r, end, 81, 10.0);
        feed(&mut r, end, 20, 400.0);
        let (counts, [sixty, all]) = r.spread(10, 50.0, [17.0, 1000.0]).expect("200 frames");
        assert_eq!((counts.iter().sum::<u32>(), counts[9]), (200, 20), "the long ones are in the last step");
        assert!((sixty - 0.9).abs() < 1e-6 && all == 1.0);
    }

    /// Feeds `record` `frames` frames of `ms` each, the first from `start`; when the last ended.
    fn feed(record: &mut Record, start: Instant, frames: u32, ms: f64) -> Instant {
        let mut at = start;
        for i in 1..=frames {
            at = start + Duration::from_secs_f64(f64::from(i) * ms / 1000.0);
            record.frame(at);
        }
        at
    }

    /// Two frames 120 s apart are a pause between two records, not a frame of two minutes.
    #[test]
    fn a_wait_is_not_a_frame() {
        let t0 = Instant::now();
        let mut r = Record::new(t0);
        let end = feed(&mut r, t0, 200, 20.0);
        assert!(!r.paused(end + Duration::from_millis(20)));
        assert!(!r.paused(end + PAUSE), "a frame as long as the limit is still a frame");
        let later = end + Duration::from_secs(120);
        assert!(r.paused(later));
        // (Counted all the same, the giant frame is the one frame the record still holds, a
        // minute being kept by time: an average of two minutes, and no lows until 100 more
        // frames. 2026-12-22, at the integration: this stood as "201 frames" with lows, which
        // was the record by count that the panel had before.)
        let mut counted = Record::new(t0);
        feed(&mut counted, t0, 200, 20.0);
        counted.frame(later);
        assert_eq!(counted.last_frames(1000.0).0, 1);
        assert!(counted.average().expect("one frame") > 100_000.0);
        assert_eq!(counted.lows(), None);
        // As the sampler does: a new record from that moment, with nothing in it.
        let mut r = Record::new(later);
        assert_eq!(r.last_frames(1000.0), (0, 0.0));
        assert_eq!((r.average(), r.lows()), (None, None));
        feed(&mut r, later, 200, 20.0);
        let longest = r.lows().expect("200 frames")[2];
        assert!(longest < 20.5, "{longest}");
        assert!((r.average().expect("counted") - 20.0).abs() < 0.01);
    }

    /// The rate is of a second of frames at 30, 60 and 240 frames a second (it was of 120
    /// frames at most: half a second at 240).
    #[test]
    fn the_rate_is_of_a_second_at_any_frame_rate() {
        for fps in [30.0f64, 60.0, 240.0] {
            let t0 = Instant::now();
            let mut r = Record::new(t0);
            feed(&mut r, t0, (fps * 5.0) as u32, 1000.0 / fps);
            let (n, sum) = r.last_frames(1000.0);
            let frame = (1000.0 / fps) as f32;
            assert!(sum >= 1000.0 && sum < 1000.0 + frame + 0.5, "{fps}: {sum}");
            assert!((n as f32 * 1000.0 / sum - fps as f32).abs() < 0.5, "{fps}: {n} frames in {sum} ms");
        }
    }

    /// The minute is a minute of time at any rate, and its lows are of all of it.
    #[test]
    fn the_minute_is_kept_by_time() {
        for fps in [30.0f64, 240.0] {
            let t0 = Instant::now();
            let mut r = Record::new(t0);
            feed(&mut r, t0, (fps * 90.0) as u32, 1000.0 / fps);
            let kept = r.minute.len() as f64;
            assert!((kept - fps * 60.0).abs() <= 2.0, "{fps}: {kept} frames kept");
            assert!((r.minute_ms - 60_000.0).abs() < 1000.0 / fps + 1.0, "{fps}: {} ms kept", r.minute_ms);
            assert!((f64::from(r.average().expect("counted")) - 1000.0 / fps).abs() < 0.01);
            let [low, _, longest] = r.lows().expect("a minute of frames");
            let frame = (1000.0 / fps) as f32;
            assert!((low - frame).abs() < 0.01 && (longest - frame).abs() < 0.01, "{fps}: {low} {longest}");
        }
    }
}
