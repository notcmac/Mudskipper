//! `MUD_INPUT_SLACK=1` (off by default; `MUD_AB` can pick it; the latency
//! review's item 5, 2026-12-12): a hold before the title's input read sized
//! by our line's slack, where `MUD_INPUT_LATE` was sized by the frame rate
//! alone.
//!
//! When our line is the limit (in traffic: the title waits 12-21 ms a frame
//! at its presents for the line to send the frame, play-1797030984), the
//! title's frame was ready that much before the line could take it, and its
//! input that much older than it had to be. So, a few frames at a time
//! ([`STEP_FRAMES`]), the hold grows towards what the title waited at its
//! presents in most of them (the lower quarter), less [`MARGIN_MS`], so the
//! line still finds the title's next frame there when it is done with this
//! one: its queue near empty at the frame's first submission, never empty
//! for want of the title.
//!
//! It never costs frame rate. It falls:
//!
//! - by half at once when the line stands empty for want of the title more
//!   than [`EMPTY_ROOM_MS`] a frame over its level without the hold (the
//!   title now comes late: the line would lose time), or when the frames
//!   come [`SLOWER`] slower than lately;
//! - by the shortfall when the title waits less than the margin;
//! - to nothing in menus and loading, and while the title, not the line, is
//!   the limit (the line stands empty [`EMPTY_TITLE_MS`] a frame or more
//!   without the hold: then it does not grow).
//!
//! With `MUD_INPUT_LATE` too, this hold is the one used. A line every 5 s.
//! `MUD_LATENCY` gives the input's way to the screen with it.
//!
//! `MUD_INPUT_SLACK_DELTA=1` (off by default; turns the hold on by itself,
//! and with `MUD_AB` naming `MUD_INPUT_SLACK` it is the hold that phase
//! picks; 2026-12-12, drive E): the hold is judged by the change in the
//! line's empty standing it causes, not by the level of it. In drive E's
//! traffic the line stood empty 2.0-4.8 ms a frame with no hold at all (the
//! title's restart after its present, not a want of slack) while the title
//! waited 20-23 ms at its presents: [`EMPTY_TITLE_MS`] kept the hold from
//! ever growing there. With it: each growth is judged over the
//! [`JUDGE_STEPS`] steps after it, against the line's empty standing just
//! before it; a growth that made the line stand empty more than
//! [`EMPTY_ROOM_MS`] plus half of it is undone (and the hold rests
//! [`COOL_DOWN`] steps); no level of the line's empty standing stops it. And
//! menus are told by the title's own work a frame (the frame less its wait
//! at its present) under [`MENU_WORK_MS`], not by the frame time alone:
//! drive E's pause menu ran 12-13 ms frames (over [`MENUS_MS`]) of which the
//! title waited all but 0.5-0.8 ms, and the hold grew and fell there.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// On or off for the run, or `MUD_AB`'s bit.
fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| {
        let bit = match crate::ab::bit("MUD_INPUT_SLACK") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on("MUD_INPUT_SLACK")),
        };
        if bit != Ok(false) {
            tracing::info!(
                ab = bit.is_err(),
                "MUD_INPUT_SLACK: the title is held before its input read by what it waits for our line, while the line is the limit (none lost)"
            );
        }
        bit
    })
}

/// Whether the hold may be on in this run (the switch, `MUD_AB` naming it,
/// or `MUD_INPUT_SLACK_DELTA`).
pub(super) fn armed() -> bool {
    !matches!(bit(), Ok(false)) || delta()
}

/// Whether the hold is on now.
fn on() -> bool {
    match bit() {
        Ok(on) => *on || delta(),
        Err(bit) => crate::ab::on(*bit),
    }
}

/// `MUD_INPUT_SLACK_DELTA=1`: the hold judged by the change in the line's
/// empty standing it causes, menus by the title's own work (read once).
fn delta() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_INPUT_SLACK_DELTA");
        if on {
            tracing::info!(
                "MUD_INPUT_SLACK_DELTA: the input slack's hold is judged by the change in the line's empty standing it \
                 causes, and menus by the title's own work a frame"
            );
        }
        on
    })
}

/// Frames a step of the hold looks at.
pub(super) const STEP_FRAMES: usize = 8;
/// What the title is left to wait at its presents (ms), at least, in most
/// frames: the line finds its next frame there.
pub(super) const MARGIN_MS: f32 = 2.0;
/// The share of what is over the margin the hold grows by in a step, and
/// the most it grows (ms).
const GROW_SHARE: f32 = 0.5;
const GROW_MOST_MS: f32 = 1.0;
/// The line standing empty for want of the title this much more a frame
/// than without the hold (ms): the hold halves.
pub(super) const EMPTY_ROOM_MS: f32 = 0.3;
/// The line standing empty this much a frame without the hold (ms): the
/// title is the limit, the hold does not grow.
const EMPTY_TITLE_MS: f32 = 1.5;
/// A step's median frame time this share over the recent one: the hold
/// halves.
pub(super) const SLOWER: f32 = 0.05;
/// Steps after a fall in which the hold does not grow.
const COOL_DOWN: u32 = 8;
/// How far the recent frame time, and the line's empty level without the
/// hold, follow a new step.
const FOLLOW: f32 = 0.125;
/// Frame times under this are menus and loading (ms): no hold.
const MENUS_MS: f32 = 8.0;
/// Gaps over this between presents are left out (ms): a load or a hitch.
const GAP_MS: f32 = 250.0;
/// `MUD_INPUT_SLACK_DELTA`: the title's own work a frame (its frame less its
/// wait at its present; the median of a step) under this is a menu (ms).
/// Drive E: the pause menu 0.5-0.8, the world 6-8.
const MENU_WORK_MS: f32 = 2.0;
/// `MUD_INPUT_SLACK_DELTA`: steps after a growth over which it is judged.
const JUDGE_STEPS: u32 = 2;
/// `MUD_INPUT_SLACK_DELTA`: the line's empty standing this far over its
/// level (ms; or half the hold, the more) in a step no growth is judged in:
/// the title got heavier, the hold halves.
const JUMP_MS: f32 = 1.0;

/// One of the title's frames, from present to present (ms): how long it
/// took, what the title waited at its present for our line, and what the
/// line stood empty for want of the title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) interval_ms: f32,
    pub(super) waited_ms: f32,
    pub(super) empty_ms: f32,
}

/// The hold and what it follows.
#[derive(Debug, Default)]
pub(super) struct Slack {
    /// The hold now (ms).
    pub(super) ms: f32,
    frames: Vec<Frame>,
    /// The recent step medians' frame time (ms).
    recent: Option<f32>,
    /// The line's empty standing a frame without the hold (ms).
    empty_base: Option<f32>,
    cool_down: u32,
    /// For the line: steps grown, and fallen for the line standing empty,
    /// for slower frames, and by a shortfall of the title's wait.
    grown: u32,
    fell_empty: u32,
    fell_slower: u32,
    fell_short: u32,
    /// `MUD_INPUT_SLACK_DELTA`: on; the line's empty standing a frame at the
    /// hold now (ms); the growth being judged; for the line: growths kept,
    /// growths undone for the empty standing they caused, steps taken for a
    /// menu.
    delta: bool,
    level: Option<f32>,
    judging: Option<Judge>,
    kept: u32,
    undone: u32,
    menus: u32,
}

/// A growth being judged (`MUD_INPUT_SLACK_DELTA`): the line's empty
/// standing a frame before it (ms), what it grew by (ms), and the steps
/// since and their empty standing's sum.
#[derive(Clone, Copy, Debug)]
struct Judge {
    before: f32,
    by: f32,
    steps: u32,
    sum: f32,
}

/// The `share` quantile of `values` (sorted here).
fn quantile(values: &mut [f32], share: f32) -> f32 {
    values.sort_by(f32::total_cmp);
    values[((values.len() - 1) as f32 * share) as usize]
}

impl Slack {
    /// A frame of the title's: a step every [`STEP_FRAMES`].
    pub(super) fn frame(&mut self, f: Frame) {
        if f.interval_ms >= GAP_MS {
            return;
        }
        self.frames.push(f);
        if self.frames.len() >= STEP_FRAMES {
            let frames = std::mem::take(&mut self.frames);
            self.step(&frames);
        }
    }

    /// A slack of `MUD_INPUT_SLACK_DELTA`'s.
    pub(super) fn with_delta() -> Slack {
        Slack { delta: true, ..Slack::default() }
    }

    fn step(&mut self, frames: &[Frame]) {
        if self.delta {
            return self.step_delta(frames);
        }
        let median = quantile(&mut frames.iter().map(|f| f.interval_ms).collect::<Vec<_>>(), 0.5);
        if median < MENUS_MS {
            (self.ms, self.recent, self.empty_base, self.cool_down) = (0.0, None, None, 0);
            return;
        }
        let waited = quantile(&mut frames.iter().map(|f| f.waited_ms).collect::<Vec<_>>(), 0.25);
        let empty = frames.iter().map(|f| f.empty_ms).sum::<f32>() / frames.len() as f32;
        let recent = self.recent.unwrap_or(median);
        if self.ms == 0.0 {
            self.empty_base = Some(self.empty_base.map_or(empty, |b| b + (empty - b) * FOLLOW));
        }
        let base = self.empty_base.unwrap_or(empty);
        let held = self.ms > 0.0;
        let starved = held && empty > base + EMPTY_ROOM_MS;
        let slower = held && median > recent * (1.0 + SLOWER);
        if starved || slower {
            self.ms = if self.ms < 0.5 { 0.0 } else { self.ms * 0.5 };
            self.cool_down = COOL_DOWN;
            if starved {
                self.fell_empty += 1;
            } else {
                self.fell_slower += 1;
            }
        } else if waited < MARGIN_MS {
            if held {
                self.ms = (self.ms - (MARGIN_MS - waited)).max(0.0);
                self.fell_short += 1;
            }
        } else if self.cool_down > 0 {
            self.cool_down -= 1;
        } else if base < EMPTY_TITLE_MS {
            self.ms += ((waited - MARGIN_MS) * GROW_SHARE).min(GROW_MOST_MS);
            self.grown += 1;
        }
        self.ms = self.ms.clamp(0.0, (median * 0.8).min(30.0));
        // (Steps the hold slowed do not raise the frame time it is held to.)
        if !slower {
            self.recent = Some(recent + (median - recent) * FOLLOW);
        }
    }

    /// A step of `MUD_INPUT_SLACK_DELTA`'s: no level of the line's empty
    /// standing stops the hold, only the change a growth makes in it.
    fn step_delta(&mut self, frames: &[Frame]) {
        let median = quantile(&mut frames.iter().map(|f| f.interval_ms).collect::<Vec<_>>(), 0.5);
        let work = quantile(&mut frames.iter().map(|f| (f.interval_ms - f.waited_ms).max(0.0)).collect::<Vec<_>>(), 0.5);
        if median < MENUS_MS || work < MENU_WORK_MS {
            (self.ms, self.recent, self.level, self.judging, self.cool_down) = (0.0, None, None, None, 0);
            self.menus += 1;
            return;
        }
        let waited = quantile(&mut frames.iter().map(|f| f.waited_ms).collect::<Vec<_>>(), 0.25);
        let empty = frames.iter().map(|f| f.empty_ms).sum::<f32>() / frames.len() as f32;
        let recent = self.recent.unwrap_or(median);
        let level = *self.level.get_or_insert(empty);
        let held = self.ms > 0.0;
        let slower = held && median > recent * (1.0 + SLOWER);
        let jumped = held && self.judging.is_none() && empty > level + JUMP_MS.max(0.5 * self.ms);
        if let Some(j) = self.judging.as_mut() {
            j.steps += 1;
            j.sum += empty;
        }
        if slower || jumped {
            self.ms = if self.ms < 0.5 { 0.0 } else { self.ms * 0.5 };
            (self.cool_down, self.judging, self.level) = (COOL_DOWN, None, None);
            if slower {
                self.fell_slower += 1;
            } else {
                self.fell_empty += 1;
            }
        } else if let Some(j) = self.judging.filter(|j| j.steps >= JUDGE_STEPS) {
            self.judging = None;
            let after = j.sum / j.steps as f32;
            if after - j.before > EMPTY_ROOM_MS + 0.5 * j.by {
                self.ms = (self.ms - j.by).max(0.0);
                self.cool_down = COOL_DOWN;
                self.level = Some(j.before);
                self.undone += 1;
            } else {
                self.level = Some(after);
                self.kept += 1;
            }
        } else if self.judging.is_some() {
            // (Judged once its steps are in.)
        } else if waited < MARGIN_MS {
            if held {
                self.ms = (self.ms - (MARGIN_MS - waited)).max(0.0);
                self.fell_short += 1;
            }
            self.level = Some(level + (empty - level) * FOLLOW);
        } else if self.cool_down > 0 {
            self.cool_down -= 1;
            self.level = Some(level + (empty - level) * FOLLOW);
        } else {
            let by = ((waited - MARGIN_MS) * GROW_SHARE).min(GROW_MOST_MS);
            self.level = Some(level + (empty - level) * FOLLOW);
            if by >= 0.05 {
                self.judging = Some(Judge { before: self.level.unwrap_or(level), by, steps: 0, sum: 0.0 });
                self.ms += by;
                self.grown += 1;
            }
        }
        self.ms = self.ms.clamp(0.0, (median * 0.8).min(30.0));
        if !slower {
            self.recent = Some(recent + (median - recent) * FOLLOW);
        }
    }
}

/// The hold now (us), for the input read; [`OFF`] while it is off.
static HOLD_US: AtomicU64 = AtomicU64::new(OFF);
const OFF: u64 = u64::MAX;

/// The hold before the title's input read now, in microseconds; `None`
/// while it is off (no present seen yet, or a `MUD_AB` phase without it).
pub(super) fn hold_us() -> Option<u64> {
    Some(HOLD_US.load(Relaxed)).filter(|&us| us != OFF)
}

/// Holds made and their sum since the last line (us).
pub(super) static HELD: AtomicU64 = AtomicU64::new(0);
pub(super) static HELD_US: AtomicU64 = AtomicU64::new(0);

/// The run's state: the hold, whether it was on at the last present (a
/// `MUD_AB` phase that changes starts it over), the last present and the
/// line's counters then, and the line's sums.
struct Live {
    slack: Slack,
    on: bool,
    last: Option<Instant>,
    waited_us: u64,
    empty_us: u64,
    frames: u32,
    sums: [f32; 4],
    said: Option<Instant>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// The title presented a frame (its present returned): the hold follows
/// what it waited there for our line, and the line's empty standing
/// (`crate::queue`'s counters, `MUD_ASYNC_SUBMIT`'s line).
pub(super) fn presented() {
    if !armed() {
        return;
    }
    let now = Instant::now();
    let waited_us = crate::queue::held_at_presents();
    let empty_us = crate::queue::line_so_far()[0];
    let on = on();
    let mut guard = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = || if delta() { Slack::with_delta() } else { Slack::default() };
    let l = guard.get_or_insert_with(|| Live {
        slack: fresh(),
        on,
        last: None,
        waited_us,
        empty_us,
        frames: 0,
        sums: [0.0; 4],
        said: Some(now),
    });
    if l.on != on {
        l.slack = fresh();
        l.on = on;
    }
    if let Some(last) = l.last.replace(now) {
        let f = Frame {
            interval_ms: now.saturating_duration_since(last).as_secs_f32() * 1e3,
            waited_ms: waited_us.saturating_sub(l.waited_us) as f32 / 1e3,
            empty_ms: empty_us.saturating_sub(l.empty_us) as f32 / 1e3,
        };
        if on {
            l.slack.frame(f);
        }
        if f.interval_ms < GAP_MS {
            l.frames += 1;
            for (sum, v) in l.sums.iter_mut().zip([f.interval_ms, f.waited_ms, f.empty_ms, l.slack.ms]) {
                *sum += v;
            }
        }
    }
    (l.waited_us, l.empty_us) = (waited_us, empty_us);
    HOLD_US.store(if on { (l.slack.ms * 1000.0) as u64 } else { OFF }, Relaxed);
    let said = *l.said.get_or_insert(now);
    if now.saturating_duration_since(said) >= Duration::from_secs(5) {
        say(l, now);
    }
}

/// The line every 5 s.
fn say(l: &mut Live, now: Instant) {
    let n = l.frames.max(1) as f32;
    let [interval, waited, empty, hold] = l.sums.map(|s| s / n);
    let s = &mut l.slack;
    let held = HELD.swap(0, Relaxed);
    tracing::info!(
        "MUD_INPUT_SLACK ({}), the last 5 s: {} frames of {interval:.2} ms; the title waited {waited:.2} ms a frame at its \
         presents for our line, which stood empty for want of it {empty:.2} ms a frame ({} without the hold); held {hold:.2} \
         ms a frame on average before the input read ({held} holds, {:.2} ms each), {:.2} now; the hold grew {} steps, fell {} \
         for the line standing empty, {} for slower frames (against {} ms), {} for a short wait",
        if l.on { "on" } else { "off" },
        l.frames,
        s.empty_base.map_or_else(|| "-".to_owned(), |b| format!("{b:.2}")),
        HELD_US.swap(0, Relaxed) as f64 / 1000.0 / held.max(1) as f64,
        s.ms,
        s.grown,
        s.fell_empty,
        s.fell_slower,
        s.recent.map_or_else(|| "-".to_owned(), |r| format!("{r:.2}")),
        s.fell_short,
    );
    if s.delta {
        tracing::info!(
            "MUD_INPUT_SLACK_DELTA, the last 5 s: of the growths judged {} kept, {} undone for the line's empty standing \
             they caused; {} steps taken for a menu (the title's own work under {MENU_WORK_MS} ms a frame); the line's \
             empty standing at the hold {} ms a frame",
            s.kept,
            s.undone,
            s.menus,
            s.level.map_or_else(|| "-".to_owned(), |v| format!("{v:.2}")),
        );
        (s.kept, s.undone, s.menus) = (0, 0, 0);
    }
    (s.grown, s.fell_empty, s.fell_slower, s.fell_short) = (0, 0, 0, 0);
    (l.frames, l.sums, l.said) = (0, [0.0; 4], Some(now));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model of the pipeline with our line the limit: a frame takes `line`
    /// ms; the title is ready `slack` ms before the line can take its frame
    /// and waits that at its present, less the hold; a hold past the slack
    /// makes the line stand empty, and the frame longer, by what is over.
    fn frame(line: f32, slack: f32, base_empty: f32, hold: f32) -> Frame {
        let over = (hold - slack).max(0.0);
        Frame { interval_ms: line + over, waited_ms: (slack - hold).max(0.0), empty_ms: base_empty + over }
    }

    #[test]
    fn the_hold_grows_to_the_slack_less_the_margin_and_costs_no_frame() {
        let mut s = Slack::default();
        let mut worst: f32 = 0.0;
        for i in 0..1200 {
            let f = frame(30.0, 18.0, 0.2, s.ms);
            if i > 400 {
                worst = worst.max(f.interval_ms);
            }
            s.frame(f);
        }
        assert!((s.ms - (18.0 - MARGIN_MS)).abs() < 0.6, "{s:?}");
        assert!(worst <= 30.0 + 1e-3, "worst {worst}");
    }

    #[test]
    fn no_slack_no_hold() {
        let mut s = Slack::default();
        for _ in 0..400 {
            s.frame(frame(21.0, 0.5, 0.2, s.ms));
        }
        assert_eq!(s.ms, 0.0);
        // The title the limit: the line stands empty, nothing grows even
        // with a wait at the presents (a frame event's, say).
        let mut s = Slack::default();
        for _ in 0..400 {
            s.frame(Frame { interval_ms: 21.0, waited_ms: 6.0, empty_ms: 5.0 });
        }
        assert_eq!(s.ms, 0.0);
    }

    #[test]
    fn the_line_left_waiting_or_slower_frames_halve_it_at_once() {
        let mut s = Slack::default();
        for _ in 0..800 {
            s.frame(frame(30.0, 18.0, 0.2, s.ms));
        }
        let before = s.ms;
        // The title gets heavier: the slack shrinks under the hold; the line
        // stands empty and the frames slow in the very next step.
        for _ in 0..STEP_FRAMES {
            s.frame(frame(30.0, 8.0, 0.2, s.ms));
        }
        assert!(s.ms <= before * 0.5 + 1e-3, "{before} -> {s:?}");
        // Frames slower for another cause halve it too.
        let mut s = Slack::default();
        for _ in 0..800 {
            s.frame(frame(30.0, 18.0, 0.2, s.ms));
        }
        let before = s.ms;
        for _ in 0..STEP_FRAMES {
            s.frame(Frame { interval_ms: 30.0 * (1.0 + 2.0 * SLOWER), waited_ms: 2.5, empty_ms: 0.2 });
        }
        assert!(s.ms <= before * 0.5 + 1e-3, "{before} -> {s:?}");
    }

    /// `MUD_INPUT_SLACK_DELTA`: drive E's traffic, the line empty 3 ms a
    /// frame without any hold (over [`EMPTY_TITLE_MS`]): the plain gate never
    /// grows, the change in it lets the hold grow to the slack less the
    /// margin, at no frame's cost.
    #[test]
    fn delta_grows_in_traffic_where_the_line_stands_empty_anyway() {
        let mut plain = Slack::default();
        let mut s = Slack::with_delta();
        let mut worst: f32 = 0.0;
        for i in 0..2000 {
            plain.frame(frame(30.0, 18.0, 3.0, plain.ms));
            let f = frame(30.0, 18.0, 3.0, s.ms);
            if i > 400 {
                worst = worst.max(f.interval_ms);
            }
            s.frame(f);
        }
        assert_eq!(plain.ms, 0.0);
        assert!((s.ms - (18.0 - MARGIN_MS)).abs() < 0.8, "{s:?}");
        assert!(worst <= 30.0 + 1e-3, "worst {worst}");
    }

    /// `MUD_INPUT_SLACK_DELTA`: where the title's wait is not all slack (a
    /// frame event's), growths that make the line stand empty are undone:
    /// the hold stays near what costs it nothing.
    #[test]
    fn delta_undoes_growths_that_leave_the_line_empty() {
        let mut s = Slack::with_delta();
        for _ in 0..3000 {
            let over = (s.ms - 6.0).max(0.0);
            s.frame(Frame { interval_ms: 30.0, waited_ms: (18.0 - s.ms).max(0.0), empty_ms: 3.0 + over });
        }
        assert!(s.ms > 4.0 && s.ms < 7.6, "{s:?}");
        assert!(s.undone > 0, "{s:?}");
        // The title the limit: it never waits, nothing grows.
        let mut s = Slack::with_delta();
        for _ in 0..400 {
            s.frame(Frame { interval_ms: 32.0 + s.ms, waited_ms: 0.0, empty_ms: 4.0 });
        }
        assert_eq!(s.ms, 0.0);
    }

    /// `MUD_INPUT_SLACK_DELTA`: drive E's pause menu (12-13 ms frames, the
    /// title waiting all but 0.5-0.8 ms of them) holds nothing; the plain
    /// check, by the frame time alone, held there.
    #[test]
    fn delta_tells_a_12_ms_menu_by_the_titles_work() {
        let menu = Frame { interval_ms: 12.6, waited_ms: 12.0, empty_ms: 0.3 };
        let (mut plain, mut s) = (Slack::default(), Slack::with_delta());
        for _ in 0..400 {
            plain.frame(menu);
            s.frame(menu);
        }
        assert!(plain.ms > 0.0, "{plain:?}");
        assert_eq!(s.ms, 0.0);
        assert!(s.menus > 0);
    }

    #[test]
    fn menus_and_gaps_hold_nothing() {
        let mut s = Slack::default();
        for _ in 0..400 {
            s.frame(frame(30.0, 18.0, 0.2, s.ms));
        }
        assert!(s.ms > 0.0);
        for _ in 0..STEP_FRAMES {
            s.frame(Frame { interval_ms: 4.0, waited_ms: 0.0, empty_ms: 0.0 });
        }
        assert_eq!(s.ms, 0.0);
        // A load's gap is not a frame.
        let mut s = Slack::default();
        for _ in 0..(STEP_FRAMES - 1) {
            s.frame(Frame { interval_ms: 900.0, waited_ms: 0.0, empty_ms: 0.0 });
        }
        assert!(s.frames.is_empty());
    }
}
