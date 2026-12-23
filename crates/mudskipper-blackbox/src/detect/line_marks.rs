//! Lane rw-lows-line (2026-12-21): the hitches of our own line, its present
//! jobs and its waits for the send stage.
//!
//! - `mark_parts` (event 395, the GPU crate's `host::line_marks`): the
//!   present's order marks split into the wait at their end for the send
//!   stage, the sync of the copies in the card's memory and the rest, with
//!   `MUD_MARK_NO_DRAIN` and `MUD_MARK_NO_CARD_SYNC`.
//! - `mark_long` (event 396): the marks of 8 ms or more, each with its parts
//!   and what the send stage was doing.
//! - `send_slow` (event 397): the send stage's jobs of 8 ms or more, by part.
//! - `line_drain_long` (event 398): the waits for the send stage of 4 ms or
//!   more, by where they were.

use super::{Severity, Step, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::EventKind;

/// The evidence lines kept per verdict.
const STEPS: usize = 8;

/// A mark's end drain this long on average (ms) is worth a warning.
pub const DRAIN_WARN_MS: f64 = 0.25;

/// The send stage's phases' names (`host::line_marks`).
const PHASES: [&str; 6] = [
    "idle",
    "waiting for the heaps' records",
    "making slots for new textures",
    "sending (ExecuteCommandLists)",
    "landing lists",
    "holding a job for the next",
];

/// Where the line waited (`host::line_marks`' `AT_` places).
const PLACES: [&str; 6] = [
    "elsewhere",
    "the order mark's end",
    "the card sync",
    "a settle",
    "the sweep",
    "a heap write waiting for the heaps' records' round",
];

fn phase_text(packed: u64) -> String {
    let name = PHASES.get((packed >> 56) as usize).copied().unwrap_or("?");
    format!("{name} for {:.1} ms", (packed & ((1 << 56) - 1)) as f64 / 1000.0)
}

fn switches(bits: u64) -> String {
    format!(
        "MUD_MARK_NO_DRAIN {}, MUD_MARK_NO_CARD_SYNC {}",
        if bits & 1 != 0 { "on" } else { "off" },
        if bits & 2 != 0 { "on" } else { "off" }
    )
}

/// The marks' parts.
pub fn mark_parts(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::MarkParts).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let marks: u64 = events.iter().map(|e| u64::from(e.aux)).sum::<u64>().max(1);
    let sum = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / 1000.0;
    let (drain, card, rest) = (sum(0), sum(1), sum(2));
    let longs: u64 = events.iter().map(|e| unpack_u32x2(e.p[3])[0]).sum();
    let bits = events.iter().fold(0, |b, e| b | unpack_u32x2(e.p[3])[1]);
    let n = marks as f64;
    let each = (drain + card + rest) / n;
    let warn = drain / n >= DRAIN_WARN_MS && bits & 1 == 0;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!("the present's order mark: {each:.2} ms each, {:.2} of it waiting for the send stage; {longs} of 8 ms or more", drain / n),
    );
    v.what = format!(
        "{marks} marks: waiting at their end for the send stage {drain:.1} ms ({:.3} each), syncing the copies in the card's memory \
         {card:.1} ms ({:.3} each), the rest of the submission {rest:.1} ms ({:.3} each); {longs} marks of 8 ms or more; {}.",
        drain / n,
        card / n,
        rest / n,
        switches(bits),
    );
    v.cause = if drain >= card && drain >= rest {
        "the mark waits until every submission handed to the send stage is on the queue, which its copy (behind a wait for the mark on the card) does not need".into()
    } else if card >= rest {
        "the mark syncs the copies in the card's memory, which its empty list does not read".into()
    } else {
        "the mark goes through a whole submission for an empty list".into()
    };
    if warn {
        v.next.push("A/B MUD_MARK_NO_DRAIN (MUD_AB=45,MUD_MARK_NO_DRAIN): the line's present jobs and the 1% low".into());
    }
    if card / n >= 0.1 && bits & 2 == 0 {
        v.next.push("A/B MUD_MARK_NO_CARD_SYNC: the mark's card sync left to the next submission".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "mark_parts".into();
    vec![v]
}

/// The order marks of 8 ms or more.
pub fn mark_long(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::MarkLong).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let ms = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / 1000.0;
    let (all, drain, card) = (ms(0), ms(1), ms(2));
    let rest = (all - drain - card).max(0.0);
    // The send stage's phase at the drains, weighed by the drains' time.
    let mut by_phase = [0.0f64; 6];
    for e in &events {
        if let Some(slot) = by_phase.get_mut((e.p[3] >> 56) as usize) {
            *slot += e.p[1] as f64 / 1000.0;
        }
    }
    let top = (0..6).max_by(|a, b| by_phase[*a].total_cmp(&by_phase[*b])).unwrap_or(0);
    let mut v = Verdict::new(
        Severity::Warning,
        format!("{} order marks of 8 ms or more held the line, {all:.0} ms; most of it {}", events.len(), if drain >= rest.max(card) {
            "waiting for the send stage"
        } else if card >= rest {
            "syncing the copies in the card's memory"
        } else {
            "the rest of the submission"
        }),
    );
    v.what = format!(
        "{} marks, {all:.1} ms: waiting at their end for the send stage {drain:.1} ms (the stage then mostly {}: {:.1} ms), the card sync \
         {card:.1} ms, the rest {rest:.1} ms.",
        events.len(),
        PHASES[top],
        by_phase[top],
    );
    v.cause = if drain >= rest.max(card) {
        format!("the send stage was {} when the mark began to wait for it; the line, and the title's present behind it, waited too", PHASES[top])
    } else {
        "the mark's own submission work".into()
    };
    v.next.push("A/B MUD_MARK_NO_DRAIN and MUD_MARK_NO_CARD_SYNC (lane rw-lows-line)".into());
    v.next.push("send_slow and line_drain_long: the send stage's slow jobs by part".into());
    v.steps = events
        .iter()
        .take(STEPS)
        .map(|e| Step {
            us: e.us,
            frame: u64::from(e.frame),
            text: format!(
                "frame {}: a mark of {:.1} ms: its end drain {:.1} ms (the send stage {}), the card sync {:.1} ms; {}",
                e.frame,
                e.p[0] as f64 / 1000.0,
                e.p[1] as f64 / 1000.0,
                phase_text(e.p[3]),
                e.p[2] as f64 / 1000.0,
                switches(u64::from(e.aux)),
            ),
        })
        .collect();
    v.confidence = 0.75;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "mark_long".into();
    vec![v]
}

/// The send stage's slow jobs.
pub fn send_slow(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::SendSlow).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let ms = |i: usize| events.iter().map(|e| e.p[i]).sum::<u64>() as f64 / 1000.0;
    let parts = [ms(0), ms(1), ms(2)];
    let names = ["waiting for the heaps' records", "making slots for new textures", "sending (ExecuteCommandLists and the signal)"];
    let top = (0..3).max_by(|a, b| parts[*a].total_cmp(&parts[*b])).unwrap_or(2);
    let mut v = Verdict::new(
        Severity::Warning,
        format!("{} send-stage jobs of 8 ms or more, most of their time {}", events.len(), names[top]),
    );
    v.what = format!(
        "{} jobs, {:.1} ms: waiting for the heaps' records {:.1} ms, making slots for new textures {:.1} ms, sending {:.1} ms; the longest {:.1} ms.",
        events.len(),
        parts.iter().sum::<f64>(),
        parts[0],
        parts[1],
        parts[2],
        events.iter().map(|e| e.p[0] + e.p[1] + e.p[2]).max().unwrap_or(0) as f64 / 1000.0,
    );
    v.cause = match top {
        0 => "the heaps' records' round the lists need was not done: its jobs (port journal) late".into(),
        1 => "slots of new textures made in the send stage, one by one under the heaps' lock".into(),
        _ => "ExecuteCommandLists or the signal stood in the driver: residency work (MakeResident, paging) on other threads, or the queue full".into(),
    };
    v.next.push("the frames' MakeResident and paging (lane rw-big) beside these jobs".into());
    v.steps = events
        .iter()
        .take(STEPS)
        .map(|e| Step {
            us: e.us,
            frame: u64::from(e.frame),
            text: format!(
                "frame {}: {} job(s) to fence {}: heaps' records {:.1} ms, slots {:.1} ms, sending {:.1} ms",
                e.frame,
                e.aux,
                e.p[3],
                e.p[0] as f64 / 1000.0,
                e.p[1] as f64 / 1000.0,
                e.p[2] as f64 / 1000.0
            ),
        })
        .collect();
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "send_slow".into();
    vec![v]
}

/// The long waits for the send stage, by place.
pub fn line_drain_long(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::LineDrainLong).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let mut by_place = [(0u64, 0.0f64); 6];
    for e in &events {
        let p = (e.p[1] as usize).min(5);
        by_place[p].0 += 1;
        by_place[p].1 += e.p[0] as f64 / 1000.0;
    }
    let top = (0..6).max_by(|a, b| by_place[*a].1.total_cmp(&by_place[*b].1)).unwrap_or(0);
    let all: f64 = by_place.iter().map(|p| p.1).sum();
    let parts: Vec<String> = (0..6)
        .filter(|p| by_place[*p].0 > 0)
        .map(|p| format!("{} {} ({:.0} ms)", PLACES[p], by_place[p].0, by_place[p].1))
        .collect();
    let mut v = Verdict::new(
        Severity::Warning,
        format!("{} waits of 4 ms or more for the send stage, {all:.0} ms; most at {}", events.len(), PLACES[top]),
    );
    v.what = format!("By where: {}.", parts.join(", "));
    v.cause = "the thread stood until every submission handed to the send stage was on the queue; see send_slow for what held the stage".into();
    v.steps = events
        .iter()
        .take(STEPS)
        .map(|e| Step {
            us: e.us,
            frame: u64::from(e.frame),
            text: format!(
                "frame {}: {:.1} ms at {}, {} jobs pending, the send stage {}",
                e.frame,
                e.p[0] as f64 / 1000.0,
                PLACES[(e.p[1] as usize).min(5)],
                e.p[3],
                phase_text(e.p[2])
            ),
        })
        .collect();
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.key = "line_drain_long".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 1000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    /// Nothing without the events.
    #[test]
    fn quiet_without_events() {
        assert!(mark_parts(&view(&[])).is_empty());
        assert!(mark_long(&view(&[])).is_empty());
        assert!(send_slow(&view(&[])).is_empty());
        assert!(line_drain_long(&view(&[])).is_empty());
    }

    /// A drain-heavy mark with the switch off warns and names the A/B; with
    /// it on, only Info.
    #[test]
    fn the_marks_drain_warns_until_its_switch_is_on() {
        let e = [ev(EventKind::MarkParts, 10, 100, [80_000, 10_000, 30_000, pack_u32x2(2, 0)])];
        let v = mark_parts(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1.20 ms each, 0.80 of it"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_MARK_NO_DRAIN")));
        let e = [ev(EventKind::MarkParts, 10, 100, [0, 10_000, 30_000, pack_u32x2(0, 1)])];
        assert_eq!(mark_parts(&view(&e))[0].severity, Severity::Info);
    }

    /// The long marks name the send stage's phase at the drains.
    #[test]
    fn long_marks_name_the_send_stage() {
        let e = [
            ev(EventKind::MarkLong, 5, 0, [64_000, 60_000, 1_000, (3 << 56) | 2_000]),
            ev(EventKind::MarkLong, 9, 0, [20_000, 2_000, 15_000, 1 << 56]),
        ];
        let v = mark_long(&view(&e));
        assert!(v[0].title.contains("2 order marks") && v[0].title.contains("waiting for the send stage"), "{}", v[0].title);
        assert!(v[0].what.contains("mostly sending"), "{}", v[0].what);
        assert_eq!(v[0].steps.len(), 2);
    }

    /// Slow jobs by part, waits by place.
    #[test]
    fn slow_jobs_and_long_waits_by_part() {
        let e = [ev(EventKind::SendSlow, 3, 1, [1_000, 0, 40_000, 77])];
        assert!(send_slow(&view(&e))[0].title.contains("sending"));
        let e = [
            ev(EventKind::LineDrainLong, 3, 1, [40_000, 1, (3 << 56) | 5_000, 2]),
            ev(EventKind::LineDrainLong, 4, 0, [5_000, 2, 0, 1]),
        ];
        let v = line_drain_long(&view(&e));
        assert!(v[0].title.contains("the order mark's end"), "{}", v[0].title);
        assert!(v[0].steps[0].text.contains("sending (ExecuteCommandLists) for 5.0 ms"), "{}", v[0].steps[0].text);
    }
}
