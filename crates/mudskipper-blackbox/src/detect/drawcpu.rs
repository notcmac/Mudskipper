//! Our CPU cost per draw (lane rw-drawcpu, 2026-12-20): the draws whose
//! render and depth targets were left in their states (`MUD_TARGET_MEMO`,
//! event `target_memo`, 351, about once a second while the switch is on; an
//! event, not columns, as the frame record is full). A stale checked hit is
//! a problem: the memo would have been wrong (event `target_memo_stale`, 350,
//! at the first).

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// `MUD_TARGET_MEMO`: a problem if a checked hit went otherwise; else an
/// info line with the share of draws whose targets were left as they were.
pub fn target_memo(view: &View<'_>) -> Vec<Verdict> {
    let seconds: Vec<&EventRec> = view.events_of(EventKind::TargetMemo).collect();
    let stale_first: Vec<u64> = view.events_of(EventKind::TargetMemoStale).map(|e| e.id).take(1).collect();
    let (Some(first), Some(last)) = (seconds.first(), seconds.last()) else {
        return Vec::new();
    };
    let [kept, full, stale] = [0, 1, 2].map(|i| seconds.iter().map(|e| e.p[i]).sum::<u64>());
    let checked = seconds.iter().any(|e| e.aux == 2);
    let share = 100.0 * kept as f64 / (kept + full).max(1) as f64;
    let n = seconds.len() as f64;
    let wrong = stale > 0 || !stale_first.is_empty();
    let mut v = if wrong {
        Verdict::new(Severity::Problem, format!("MUD_TARGET_MEMO: {stale} draws' kept target states went otherwise through the full way"))
    } else {
        Verdict::new(Severity::Info, format!("MUD_TARGET_MEMO left {:.0} draws' targets in their states a second ({share:.0} %)", kept as f64 / n))
    };
    v.what = format!(
        "{} seconds with the switch on{}: {kept} draws left their targets as they were, {full} went the full way, {stale} stale checked hits.",
        seconds.len(),
        if checked { " (checked: MUD_TARGET_MEMO=2)" } else { "" },
    );
    if wrong {
        v.cause = "a draw's targets were kept as in their states, but the full way moved one or found another twin: something they depend on is not in the memo's key".into();
        v.next.push("Run with MUD_TARGET_MEMO=0 and report the event 350 note and the log's warning".into());
        v.confidence = 0.9;
    } else {
        v.cause = "most draws of a list draw into the targets the draw before drew into, with nothing moved between".into();
        v.confidence = 0.8;
    }
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = stale_first;
    v.key = "target_memo".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn ev(frame: u32, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn run(e: &[EventRec]) -> Vec<Verdict> {
        target_memo(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn a_stale_target_hit_is_a_problem_and_none_is_quiet() {
        assert!(run(&[]).is_empty());
        let hits: Vec<EventRec> = (1..=4).map(|i| ev(i * 60, EventKind::TargetMemo, 1, [6_000, 2_000, 0, 0])).collect();
        let v = run(&hits);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("6000 draws") && v[0].title.contains("75 %"), "{}", v[0].title);
        let mut stale: Vec<EventRec> = (1..=4).map(|i| ev(i * 60, EventKind::TargetMemo, 2, [6_000, 0, u64::from(i == 3), 0])).collect();
        stale.push(ev(170, EventKind::TargetMemoStale, 0, [0; 4]));
        let v = run(&stale);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("1 draws"), "{}", v[0].title);
        assert!(v[0].what.contains("checked"), "{}", v[0].what);
        assert_eq!(v[0].events, [170]);
    }
}
