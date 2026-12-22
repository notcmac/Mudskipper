//! The CPU lane (plan stage 7, lane cpu-7a, 2026-12-18): our line's wait for
//! a present's list on the card (`present_wait_us`, `MUD_PRESENT_NO_WAIT`,
//! `MUD_PRESENT_OFF_NATIVE`), the line's preparing by part
//! (`line_asking_us`, `line_steps_us`, `line_refresh_ahead_us` against
//! `submit_us`), and the multi-frame batches (detector 21) told apart by the
//! title's presents in the record (`title_presents`) and how long its present
//! stood in our line (`present_age_max_us`). Events: 180 the first present
//! wait left out, 181 a title present that stood 50 ms or more in the line.

use super::{Severity, Step, Verdict, View, batch};
use crate::schema::{Col, FrameRec, flags};

/// The first present wait left out (`MUD_PRESENT_NO_WAIT`).
pub const EVENT_WAIT_LEFT_OUT: u16 = 180;
/// A title present that stood 50 ms or more in our line.
pub const EVENT_LONG_AGE: u16 = 181;
/// A present wait of this many µs a frame on average is worth a warning.
pub const WAIT_WARN_US: f64 = 2_000.0;

fn game(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

fn mean(frames: &[&FrameRec], col: Col) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    frames.iter().map(|f| f.get(col) as f64).sum::<f64>() / frames.len() as f64
}

/// The present's wait: a warning while our line waits for the card at its
/// presents 2 ms a frame or more; an info line once waits were left out.
pub fn present_wait(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view.frames.iter().filter(|f| game(f)).collect();
    let (Some(first), Some(last)) = (g.first(), g.last()) else {
        return Vec::new();
    };
    let wait = mean(&g, Col::CpuU0);
    let left: u64 = g.iter().map(|f| f.get(Col::CpuC0)).sum();
    let off: u64 = g.iter().map(|f| f.get(Col::CpuC2)).sum();
    if wait < WAIT_WARN_US && left == 0 && off == 0 {
        return Vec::new();
    }
    let ms = |us: f64| us / 1000.0;
    let warn = wait >= WAIT_WARN_US;
    let mut v = Verdict::new(
        if warn {
            Severity::Warning
        } else {
            Severity::Info
        },
        if warn {
            format!(
                "our line waited {:.1} ms a frame for the card at its presents",
                ms(wait)
            )
        } else {
            format!(
                "present waits left out ({left}) or presents off the line without the upscaler ({off})"
            )
        },
    );
    v.what = format!(
        "Game frames {}: present wait {:.2} ms a frame, frame {:.1} ms, card {:.1} ms, line {:.1} ms; waits left out {left} (MUD_PRESENT_NO_WAIT), \
         presents without the upscaler off the line {off} (MUD_PRESENT_OFF_NATIVE).",
        g.len(),
        ms(wait),
        ms(mean(&g, Col::FrameUs)),
        ms(mean(&g, Col::CardUs)),
        ms(mean(&g, Col::LineWorkUs)),
    );
    // (`MUD_PRESENT_NO_WAIT` is on by default since 2026-12-18: named only
    // where the run had it off.)
    let no_wait_off = view.default_on_was_off("MUD_PRESENT_NO_WAIT", "present_no_wait");
    v.cause = if warn && no_wait_off {
        "without frame generation ready (the native output) each present's list was waited for on the CPU: the line stood until the card ended the frame, and the card then stood behind the line (MUD_PRESENT_NO_WAIT was off)".into()
    } else if warn {
        "the present waits left with MUD_PRESENT_NO_WAIT on (its default): those a read back, the auto-steer or a list of its own still asked for".into()
    } else {
        "the present's wait is left out or made off the line".into()
    };
    v.confidence = if warn { 0.85 } else { 0.9 };
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.events = view
        .events
        .iter()
        .filter(|e| e.kind == EVENT_WAIT_LEFT_OUT)
        .map(|e| e.id)
        .take(4)
        .collect();
    if warn && no_wait_off {
        v.next.push("MUD_PRESENT_NO_WAIT was OFF in this run: remove it (on by default since 2026-12-18); then try MUD_PRESENT_OFF_NATIVE=1 (A/B; frame generation is not touched)".into());
    } else if warn {
        v.next.push("Try MUD_PRESENT_OFF_NATIVE=1 (A/B; frame generation is not touched); MUD_PRESENT_NO_WAIT is already on".into());
    }
    v.key = "present_wait".into();
    vec![v]
}

/// The line's preparing by part, an info line (the stage 7 split).
pub fn line_split(view: &View<'_>) -> Vec<Verdict> {
    let g: Vec<&FrameRec> = view
        .frames
        .iter()
        .filter(|f| game(f) && f.get(Col::SubmitUs) > 0)
        .collect();
    let (Some(first), Some(last)) = (g.first(), g.last()) else {
        return Vec::new();
    };
    let [submit, asking, steps, ahead] =
        [Col::SubmitUs, Col::CpuU1, Col::CpuU2, Col::CpuU3].map(|c| mean(&g, c) / 1000.0);
    if asking + steps == 0.0 {
        return Vec::new();
    }
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "our line prepares {submit:.1} ms a frame: asking {asking:.1}, lists' steps {steps:.1}"
        ),
    );
    v.what = format!(
        "Game frames {}: submissions {submit:.2} ms a frame; of the preparing: asking the write watch {asking:.2}, the lists' steps {steps:.2} \
         (of them refreshes ahead {ahead:.2}), the rest {:.2}; line {:.2}, card {:.2}.",
        g.len(),
        (submit - asking - steps).max(0.0),
        mean(&g, Col::LineWorkUs) / 1000.0,
        mean(&g, Col::CardUs) / 1000.0,
    );
    v.cause = "the submitting line's own work per frame".into();
    v.confidence = 0.9;
    v.frames = (first.frame(), last.frame());
    v.us = (first.time_us(), last.time_us());
    v.key = "line_split".into();
    vec![v]
}

/// The multi-frame batches told apart: two title presents in the record (two
/// title frames reached one present of ours), or one (the next frame's draws
/// counted as they were translated while our present stood in the line).
pub fn batch_presents(view: &View<'_>) -> Vec<Verdict> {
    let b = batch::batches(view.frames);
    if b.is_empty() || !view.frames.iter().any(|f| f.get(Col::CpuC1) > 0) {
        return Vec::new();
    }
    let at = |frame: u64| view.frames.iter().find(|f| f.frame() == frame);
    let mut two = 0;
    let mut one = 0;
    let mut steps = Vec::new();
    for x in &b {
        let Some(f) = at(x.frame) else { continue };
        let presents = f.get(Col::CpuC1);
        if presents >= 2 {
            two += 1;
        } else {
            one += 1;
        }
        if steps.len() < 10 {
            steps.push(Step {
                us: x.us,
                frame: x.frame,
                text: format!(
                    "frame {}: {} title presents, its present stood {:.1} ms in our line, line {:.1} ms, held at presents {:.1} ms",
                    x.frame,
                    presents,
                    f.get(Col::CpuG0) as f64 / 1000.0,
                    f.get(Col::LineWorkUs) as f64 / 1000.0,
                    f.get(Col::WaitQueueUs) as f64 / 1000.0
                ),
            });
        }
    }
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "multi-frame batches: {two} with two title presents, {one} with one (draws counted ahead as translated)"
        ),
    );
    v.what = format!(
        "Of {} batches (detector 21): {two} records held two or more of the title's presents (two title frames reached one present of ours), \
         {one} held one (the line's present was late; the next frame's draws were counted when translated, before it).",
        b.len()
    );
    v.cause = if two > one {
        "the title presented twice before our line presented once: our present path was late".into()
    } else {
        "our line was late with the present: the draws of the frame after were counted as they were translated".into()
    };
    v.confidence = 0.75;
    v.frames = (b[0].frame, b[b.len() - 1].frame);
    v.us = (b[0].us, b[b.len() - 1].us);
    v.steps = steps;
    v.events = view
        .events
        .iter()
        .filter(|e| e.kind == EVENT_LONG_AGE)
        .map(|e| e.id)
        .take(10)
        .collect();
    v.next
        .push("Compare line_asking_us / line_steps_us in these frames with the usual ones".into());
    v.key = "batch_presents".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn frames(n: usize, each: impl Fn(usize, &mut FrameRec)) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64 + 1);
                f.set(Col::TimeUs, (i as u64 + 1) * 25_000);
                f.set(Col::FrameUs, 25_000);
                f.set(Col::CardUs, 17_000);
                f.set(Col::SubmitUs, 12_000);
                f.set(Col::Draws, 5_000);
                each(i, &mut f);
                f
            })
            .collect()
    }

    fn view(f: &[FrameRec]) -> View<'_> {
        View {
            frames: f,
            events: &[],
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn a_native_present_wait_is_a_warning_and_none_is_quiet() {
        let f = frames(100, |_, f| f.set(Col::CpuU0, 10_000));
        let v = present_wait(&view(&f));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("10.0 ms"));
        assert!(present_wait(&view(&frames(100, |_, _| {}))).is_empty());
        let left = frames(100, |i, f| f.set(Col::CpuC0, u64::from(i == 3)));
        assert_eq!(present_wait(&view(&left))[0].severity, Severity::Info);
    }

    /// `MUD_PRESENT_NO_WAIT` is on by default since 2026-12-18: not
    /// suggested where the run did not turn it off.
    #[test]
    fn the_default_on_switch_is_not_suggested() {
        let f = frames(100, |_, f| f.set(Col::CpuU0, 10_000));
        let v = present_wait(&view(&f));
        assert!(!v[0].next.iter().any(|n| n.contains("MUD_PRESENT_NO_WAIT=1")), "{:?}", v[0].next);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_PRESENT_OFF_NATIVE=1")), "{:?}", v[0].next);
        assert!(v[0].cause.contains("on (its default)"), "{}", v[0].cause);
    }

    #[test]
    fn the_line_split_says_the_parts() {
        let f = frames(100, |_, f| {
            f.set(Col::CpuU1, 3_000);
            f.set(Col::CpuU2, 5_000);
            f.set(Col::CpuU3, 3_000);
        });
        let v = line_split(&view(&f));
        assert_eq!(v.len(), 1);
        assert!(v[0].what.contains("the rest 4.00"), "{}", v[0].what);
    }

    #[test]
    fn batches_are_told_apart_by_the_titles_presents() {
        let f = frames(200, |i, f| {
            f.set(Col::CpuC1, 1);
            if i == 100 || i == 150 {
                f.set(Col::Draws, 11_000);
                f.set(Col::CpuG0, 30_000);
            }
            if i == 101 || i == 151 {
                f.set(Col::Draws, 100);
            }
            if i == 150 {
                f.set(Col::CpuC1, 2);
            }
        });
        let v = batch_presents(&view(&f));
        assert_eq!(v.len(), 1);
        assert!(
            v[0].title.contains("1 with two title presents, 1 with one"),
            "{}",
            v[0].title
        );
        assert_eq!(v[0].steps.len(), 2);
    }
}
