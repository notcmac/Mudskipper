//! 2026-12-30. What the card's time without work is made of, by what the thread that sends did
//! meanwhile (`CMAC_CARD_DRY_COUNTS=1`, off unless set).
//!
//! The card's clock ([`super::super::CARD_CLOCK_US`]) says for how long neither host queue had
//! anything of ours. This says for each of the title's submissions that ended such a stretch what it
//! was waiting for: the title's call, its first list, a later list behind closed ones, a lock of
//! ours, a wait the title gave its queue, our preparing, or a fence while preparing. And it says how
//! long the first lists lay closed meanwhile, which is the most that sending them ahead of the rest
//! could win.
//!
//! Only the thread that sends writes here, at most a few times a submission: its own notes in a
//! `Cell` of its own, and the sums once, at the send. Nothing is counted at a list or a draw. Off,
//! each hook is one test of a value read once.

use std::cell::Cell;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::super::Host;

/// The switch.
const SWITCH: &str = "CMAC_CARD_DRY_COUNTS";

/// A line so often. (Three in a flight of a minute: with one a minute the last would not come.)
const WINDOW: Duration = Duration::from_secs(20);

/// Whether the counters count, read once.
#[inline]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on(SWITCH);
        if on {
            tracing::info!("the card without work: counted by what the sending thread did meanwhile ({SWITCH})");
        }
        on
    })
}

/// What the thread that sends did while the card had no work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Cause {
    /// The title had not given the submission yet.
    Title,
    /// It waited for the submission's first list, still being translated.
    First,
    /// It waited for a later list, the first ones closed.
    Later,
    /// All translated; it stood at a lock of ours before it could prepare.
    Locks,
    /// The lists were held back by a wait the title gave their queue (a fence, a memory value).
    Held,
    /// It prepared the submission.
    Preparing,
    /// It stood in the preparing: at a fence, a flight or the submission lock.
    Standing,
}

const CAUSES: usize = Cause::Standing as usize + 1;

/// One submission on the thread that sends it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    /// The title's lists in it.
    lists: usize,
    /// The title's call, the first list closed, the last list closed, the preparing begun.
    called: Option<Instant>,
    front: Option<Instant>,
    translated: Option<Instant>,
    begun: Option<Instant>,
}

impl Line {
    const NONE: Line = Line { lists: 0, called: None, front: None, translated: None, begun: None };

    /// The time from `dry`, when the card ran out of work, to `sent`, by cause; `begun` as noted.
    /// `worked`: how long of it a thread prepared, as the card's clock counts it.
    fn split(&self, begun: Instant, dry: Instant, sent: Instant, worked: Duration) -> [Duration; CAUSES] {
        let mut parts = [Duration::ZERO; CAUSES];
        let mut at = dry;
        let mut until = |cause: Cause, end: Instant| {
            parts[cause as usize] += end.saturating_duration_since(at);
            at = at.max(end);
        };
        if let Some(called) = self.called {
            // (A group sent before the rest is translated goes from closed lists to the preparing.)
            let translated = self.translated.unwrap_or(begun);
            until(Cause::Title, called);
            until(Cause::First, self.front.unwrap_or(translated));
            until(Cause::Later, translated);
            until(Cause::Locks, begun);
        } else {
            until(Cause::Held, begun);
        }
        let preparing = sent.saturating_duration_since(at);
        let worked = worked.min(preparing);
        parts[Cause::Preparing as usize] = worked;
        parts[Cause::Standing as usize] = preparing - worked;
        parts
    }

    /// Of the same time, how long the first lists lay closed and could have gone. (Not those held
    /// back by a wait: they could not.)
    fn closed(&self, dry: Instant, sent: Instant) -> Duration {
        let front = self.called.and(self.front.or(self.translated));
        front.map_or(Duration::ZERO, |front| sent.saturating_duration_since(front.max(dry)))
    }
}

thread_local! {
    static LINE: Cell<Line> = const { Cell::new(Line::NONE) };
}

fn note(change: impl FnOnce(&mut Line)) {
    let mut line = LINE.get();
    change(&mut line);
    LINE.set(line);
}

/// The title gave `lists` lists at `at`, and this thread waits for them now. Whether [`front`] is to
/// be told of the first closed one.
pub(crate) fn called(lists: usize, at: Instant) -> bool {
    if on() {
        LINE.set(Line { lists, called: Some(at), ..Line::NONE });
    }
    on()
}

/// The submission's first list is closed, as this thread sees it. (Late by what it translates
/// itself at that moment.)
pub(crate) fn front() {
    note(|line| line.front = Some(Instant::now()));
}

/// Every list of the submission is closed.
pub(crate) fn translated() {
    if on() {
        note(|line| line.translated = Some(Instant::now()));
    }
}

/// The next group of a submission sent in groups: its lists are closed, and what was before is the
/// first group's.
pub(super) fn next_group() {
    if on() {
        let now = Some(Instant::now());
        LINE.set(Line { lists: 1, called: now, front: now, translated: now, begun: None });
    }
}

/// `Host::submit`, on entry.
pub(super) fn begun() {
    if on() {
        note(|line| line.begun = Some(Instant::now()));
    }
}

/// `Host::submit`, once it has sent: what comes next on this thread is another submission.
pub(super) fn over() {
    if on() {
        LINE.set(Line::NONE);
    }
}

/// The sums since the last line.
#[derive(Clone, Copy, Debug)]
struct Sums {
    /// Since when, and the frame then.
    since: Option<(Instant, u64)>,
    submissions: u64,
    /// Those that came while the card had no work, and that time by cause.
    met: u64,
    parts: [Duration; CAUSES],
    /// How long first lists lay closed in it, and that in submissions of two lists or more.
    closed: Duration,
    several: Duration,
}

impl Sums {
    const NONE: Sums = Sums {
        since: None,
        submissions: 0,
        met: 0,
        parts: [Duration::ZERO; CAUSES],
        closed: Duration::ZERO,
        several: Duration::ZERO,
    };

    /// A submission sent at `sent`; `dry`: since when the card had no work, if it had none, and how
    /// long a thread prepared since.
    fn add(&mut self, line: &Line, begun: Instant, sent: Instant, dry: Option<(Instant, Duration)>) {
        self.submissions += 1;
        let Some((dry, worked)) = dry else { return };
        self.met += 1;
        for (sum, part) in self.parts.iter_mut().zip(line.split(begun, dry, sent, worked)) {
            *sum += part;
        }
        let closed = line.closed(dry, sent);
        self.closed += closed;
        if line.lists > 1 {
            self.several += closed;
        }
    }

    fn text(&self, frames: f64, secs: f64) -> String {
        let frames = frames.max(1.0);
        let ms = |d: Duration| d.as_secs_f64() * 1e3 / frames;
        let of = |cause: Cause| ms(self.parts[cause as usize]);
        format!(
            "the card without work ({SWITCH}), last {secs:.0} s, a frame over {frames:.0} frames: {:.1} submissions, {:.2} \
             of them came while the card had none, {:.3} ms together: the title had not submitted {:.3}, its first list \
             was being translated {:.3}, a later list was, the first ones closed {:.3}, a lock of ours {:.3}, a wait of \
             the title's queue {:.3}, preparing {:.3}, standing at a fence, a flight or a lock in it {:.3}; the first \
             lists lay closed for {:.3} of it, {:.3} in submissions of two lists or more",
            self.submissions as f64 / frames,
            self.met as f64 / frames,
            ms(self.parts.iter().sum()),
            of(Cause::Title),
            of(Cause::First),
            of(Cause::Later),
            of(Cause::Locks),
            of(Cause::Held),
            of(Cause::Preparing),
            of(Cause::Standing),
            ms(self.closed),
            ms(self.several),
        )
    }
}

static SUMS: Mutex<Sums> = Mutex::new(Sums::NONE);

/// Before lists of the submission this thread prepares go to a host queue: at the first of them its
/// time is counted (`crate::cardzones::sending`).
pub(crate) fn sending(host: &Host) {
    if !on() {
        return;
    }
    let line = LINE.replace(Line::NONE);
    let Some(begun) = line.begun else { return };
    let sent = Instant::now();
    // (Under the submission lock: no other submission takes the stretch in between. The clock
    // itself takes it at the signal behind these lists.)
    let dry = host.card_clock().and_then(|clock| clock.state.lock().unwrap_or_else(PoisonError::into_inner).none);
    let dry = dry.map(|(since, before)| (since, Duration::from_micros(super::super::worked().saturating_sub(before))));
    let frame = crate::frame::current();
    let mut sums = SUMS.lock().unwrap_or_else(PoisonError::into_inner);
    let (since, first) = *sums.since.get_or_insert((sent, frame));
    sums.add(&line, begun, sent, dry);
    if sent.saturating_duration_since(since) < WINDOW {
        return;
    }
    let done = std::mem::replace(&mut *sums, Sums { since: Some((sent, frame)), ..Sums::NONE });
    drop(sums);
    tracing::info!("{}", done.text(frame.saturating_sub(first) as f64, (sent - since).as_secs_f64()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: fn(u64) -> Duration = Duration::from_micros;

    /// A submission of `lists` with its moments, in microseconds after `start`.
    fn line(start: Instant, lists: usize, called: u64, front: u64, translated: u64, begun: u64) -> Line {
        let at = |us| Some(start + US(us));
        Line { lists, called: at(called), front: at(front), translated: at(translated), begun: at(begun) }
    }

    #[test]
    fn the_time_without_work_goes_to_what_the_sender_waited_for() {
        let start = Instant::now();
        let at = |us| start + US(us);
        let l = line(start, 3, 100, 150, 400, 410);
        // Dry before the title's call: each stretch in its turn, and the preparing in two.
        let parts = l.split(at(410), at(40), at(900), US(300));
        assert_eq!(parts, [60, 50, 250, 10, 0, 300, 190].map(US));
        assert_eq!(l.closed(at(40), at(900)), US(750));
        // Dry only while it prepared.
        assert_eq!(l.split(at(410), at(700), at(900), US(500)), [0, 0, 0, 0, 0, 200, 0].map(US));
        assert_eq!(l.closed(at(700), at(900)), US(200));
        // Whatever the moments, nothing is counted twice or lost.
        for dry in (0..900).step_by(25) {
            let sum: Duration = l.split(at(410), at(dry), at(900), US(120)).iter().sum();
            assert_eq!(sum, US(900 - dry), "dry at {dry}");
        }
    }

    #[test]
    fn a_group_sent_before_the_rest_and_lists_held_back_have_their_own_cause() {
        let start = Instant::now();
        let at = |us| start + US(us);
        let early = Line { translated: None, ..line(start, 3, 100, 150, 0, 200) };
        assert_eq!(early.split(at(200), at(120), at(300), US(100)), [0, 30, 50, 0, 0, 100, 0].map(US));
        assert_eq!(early.closed(at(120), at(300)), US(150));
        let held = Line { begun: Some(at(200)), ..Line::NONE };
        assert_eq!(held.split(at(200), at(120), at(300), US(60)), [0, 0, 0, 0, 80, 60, 40].map(US));
        assert_eq!(held.closed(at(120), at(300)), Duration::ZERO, "it could not have gone");
    }

    #[test]
    fn the_line_says_a_frame() {
        let start = Instant::now();
        let at = |us| start + US(us);
        let mut sums = Sums::NONE;
        for lists in [1, 3] {
            sums.add(&line(start, lists, 0, 0, 1_000, 1_000), at(1_000), at(3_000), Some((at(500), US(2_000))));
        }
        sums.add(&line(start, 2, 0, 0, 1_000, 1_000), at(1_000), at(3_000), None);
        assert_eq!((sums.submissions, sums.met, sums.closed, sums.several), (3, 2, US(5_000), US(2_500)));
        let text = sums.text(2.0, 20.0);
        assert!(text.contains("1.5 submissions, 1.00 of them came while the card had none, 2.500 ms together"), "{text}");
        assert!(text.contains("the first ones closed 0.500, a lock of ours 0.000"), "{text}");
        assert!(text.ends_with("lay closed for 2.500 of it, 1.250 in submissions of two lists or more"), "{text}");
    }
}
