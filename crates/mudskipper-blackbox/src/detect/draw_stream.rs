//! The draw stream our lists give the card (lane rw-draws, 2026-12-21):
//! changes of pipeline to one made the same as the one the list had
//! (`MUD_PSO_SAME_SKIP`, event `pso_same`, 380, about once a second with the
//! switch on or off).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// One info verdict: the changes of pipeline a second, those to the same
/// pipeline made again, and those the switch left unset.
pub fn pso_same(view: &View<'_>) -> Vec<Verdict> {
    let seconds: Vec<&EventRec> = view.events_of(EventKind::PsoSame).collect();
    let (Some(first), Some(last)) = (seconds.first(), seconds.last()) else {
        return Vec::new();
    };
    let [changes, same, left] = [0, 1, 2].map(|i| seconds.iter().map(|e| e.p[i]).sum::<u64>());
    let on = seconds.iter().filter(|e| e.aux & 1 == 1).count();
    let n = seconds.len() as f64;
    let share = 100.0 * same as f64 / changes.max(1) as f64;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{:.0} of {:.0} pipeline changes a second were to a pipeline made the same ({share:.1} %); {:.0} left unset (MUD_PSO_SAME_SKIP)",
            same as f64 / n,
            changes as f64 / n,
            left as f64 / n
        ),
    );
    v.what = format!(
        "{} seconds ({on} with MUD_PSO_SAME_SKIP on): {changes} changes of pipeline object at binds, {same} to one of the same root signature, code and state as the list had, {left} of them not set.",
        seconds.len()
    );
    v.cause = if same == 0 {
        "every change of pipeline object was to another pipeline: the switch has nothing to leave out here".into()
    } else {
        "title pipelines the translation makes the same are host pipelines of their own; a stream that goes between them set the same pipeline again".into()
    };
    if same > 0 && left == 0 {
        v.next.push("Try MUD_PSO_SAME_SKIP=1 (or MUD_AB=45,MUD_PSO_SAME_SKIP) and compare the card's ms a frame".into());
    }
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "pso_same".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn ev(frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: EventKind::PsoSame as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        pso_same(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn quiet_without_events() {
        assert!(run(&[]).is_empty());
    }

    #[test]
    fn counts_and_suggests_the_switch_while_off() {
        let v = run(&[ev(60, 0, [3800, 400, 0, 0]), ev(120, 0, [3600, 200, 0, 0])]);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("300 of 3700"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_PSO_SAME_SKIP")));
    }

    #[test]
    fn with_the_switch_on_says_what_it_left() {
        let v = run(&[ev(60, 1, [3800, 400, 400, 0])]);
        assert!(v[0].title.contains("400 left unset"), "{}", v[0].title);
        assert!(v[0].next.is_empty());
        assert!(v[0].what.contains("1 with MUD_PSO_SAME_SKIP on"));
    }
}
