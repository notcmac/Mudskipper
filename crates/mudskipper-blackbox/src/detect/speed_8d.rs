//! Lane speed-8d (plan stage 8, 2026-12-19): [`tail_moves`], the state
//! lists of ours not made because their moves went at the end of the game's
//! list before (`lane_speed_tail_moves`, `MUD_TAIL_MOVES`), against what
//! closing the game's lists at their submission cost the line
//! (`lane_speed_late_close_us`).

use super::{Severity, Verdict, View};
use crate::schema::{Col, FrameRec};

/// What a change of list costs the card, µs (docs/gpu-plan.md: ~4 µs into
/// a state list of ours, ~7 µs into a game list; the 2026-12-18 costs run
/// 3.16 ms over ~440 changes a frame): the estimate of what was saved.
const CHANGE_US: f64 = 5.0;

fn sum(frames: &[FrameRec], c: Col) -> u64 {
    frames.iter().map(|f| f.get(c)).sum()
}

/// One verdict (info) where the switch was on: state lists not made a
/// frame, the card time they are worth, and the line's time closing lists;
/// a warning where the closes cost the line more than the card saves.
pub fn tail_moves(view: &View<'_>) -> Vec<Verdict> {
    let saved = sum(view.frames, Col::SpeedTailMoves);
    let close_us = sum(view.frames, Col::SpeedLateCloseUs);
    if saved == 0 && close_us == 0 {
        return Vec::new();
    }
    let n = view.frames.len().max(1) as f64;
    let (per, card_ms, line_ms) = (saved as f64 / n, saved as f64 / n * CHANGE_US / 1000.0, close_us as f64 / n / 1000.0);
    let worse = line_ms > card_ms;
    let mut v = Verdict::new(
        if worse { Severity::Warning } else { Severity::Info },
        format!("{per:.1} state lists a frame not made (MUD_TAIL_MOVES): card about -{card_ms:.2} ms, line +{line_ms:.2} ms"),
    );
    v.what = format!(
        "{saved} state lists of ours were not made over {} frames, their moves recorded at the end of the game's list \
         before ({per:.1} a frame, about {card_ms:.2} ms of the card's changes of list at ~{CHANGE_US} µs each); \
         closing the game's lists at their submission took the line {line_ms:.3} ms a frame.",
        view.frames.len()
    );
    v.cause = if worse {
        "the line's Close calls cost more than the card's changes of list saved: worth it only where the card, not the line, is the limit".into()
    } else {
        "the same barriers at the same place in the queue, one change of list fewer each".into()
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (view.frames.first(), view.frames.last()) {
        v.frames = (a.get(Col::Frame), b.get(Col::Frame));
        v.us = (a.get(Col::TimeUs), b.get(Col::TimeUs));
    }
    v.next.push(
        "Compare card_us and card_between_lists_us by MUD_AB phase (report --compare or the phase split) with MUD_SHADER_COSTS=1 the same in both"
            .into(),
    );
    v.key = "speed:tail_moves".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn frames(n: u64, f: impl Fn(&mut FrameRec)) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut r = FrameRec::ZERO;
                r.set(Col::Frame, i);
                r.set(Col::TimeUs, i * 20_000);
                f(&mut r);
                r
            })
            .collect()
    }

    fn view(f: &[FrameRec]) -> View<'_> {
        View { frames: f, events: &[], history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_with_the_switch_off() {
        assert!(tail_moves(&view(&frames(10, |_| {}))).is_empty());
    }

    #[test]
    fn saved_lists_against_the_line() {
        let f = frames(10, |r| {
            r.set(Col::SpeedTailMoves, 90);
            r.set(Col::SpeedLateCloseUs, 200);
        });
        let v = tail_moves(&view(&f));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("90.0 state lists") && v[0].title.contains("-0.45 ms") && v[0].title.contains("+0.20 ms"), "{}", v[0].title);
        let f = frames(10, |r| {
            r.set(Col::SpeedTailMoves, 10);
            r.set(Col::SpeedLateCloseUs, 900);
        });
        assert_eq!(tail_moves(&view(&f))[0].severity, Severity::Warning);
    }
}
