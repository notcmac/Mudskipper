//! Lane rw-late (2026-12-20): the hitches split by cause (event
//! `hitch_cause`, 313), and the hard ceiling of the card's memory (event
//! `vram_ceiling`, 314).
//!
//! Why: of the 201 hitches of the user's city drive of 2026-12-20
//! (recording 171719), 126 were the title late; its busiest thread waited on
//! its own threads' events in all of them, and how much of the lateness was
//! ours (the hold at its present, our calls, the pager on its threads) was
//! read off the text by hand. The GPU crate now gives each hitch one cause
//! (`hitchcause::cause_of`); this detector counts them, and names the
//! largest of ours.

use super::{Severity, Verdict, View, hitch};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec};

/// The causes, in the event's `aux` order (the GPU crate's
/// `hitchcause::NAMES`).
pub const CAUSES: [&str; 8] = [
    "the card",
    "our line",
    "the title held at its present by our line",
    "the title in our calls and the pager",
    "the title waiting on an object of ours",
    "the title waiting on GPU fences",
    "the title's own work",
    "other",
];
/// The causes that are ours (our line, the hold, our calls, our objects).
const OURS: [usize; 4] = [1, 2, 3, 4];
/// The share of hitches ours from which the verdict warns.
pub const WARN_SHARE: f64 = 0.25;

/// A hitch without an event (F2 not recording) by the frame's columns: the
/// card, our line, the title held, or unknown (8).
fn from_columns(f: &crate::schema::FrameRec) -> usize {
    let ms = f.ms(Col::FrameUs);
    if ms <= 0.0 {
        return 8;
    }
    if f.ms(Col::CardUs) >= 0.7 * ms {
        0
    } else if f.ms(Col::LineWorkUs) >= 0.7 * ms {
        1
    } else if f.ms(Col::WaitQueueUs) >= 0.25 * ms {
        2
    } else {
        8
    }
}

/// One verdict where hitches were found: how many of each cause (from
/// `hitch_cause` where it was sent, else the frame's columns), ours in all,
/// and the title's processor time in its own late frames.
pub fn hitch_causes(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HitchCause).collect();
    let hitches = hitch::find(view.frames);
    if hitches.is_empty() {
        return Vec::new();
    }
    let mut by_frame: Vec<(u64, usize, &EventRec)> =
        events.iter().map(|e| (u64::from(e.frame), usize::from(e.aux & 0xff).min(7), *e)).collect();
    by_frame.sort_unstable_by_key(|r| r.0);
    let mut counts = [0usize; 9];
    let (mut own_on, mut own_n) = (0u64, 0u64);
    let mut late_ms = [0.0f64; 2];
    for &(i, _) in &hitches {
        let f = view.frames[i].frame();
        // The event comes with the frame's line: its frame or the next.
        let start = by_frame.partition_point(|r| r.0 + 1 < f);
        let found = by_frame[start..].iter().take_while(|r| r.0 <= f + 1).min_by_key(|r| r.0.abs_diff(f));
        match found {
            Some(&(_, cause, e)) => {
                counts[cause] += 1;
                let [late, held] = unpack_u32x2(e.p[0]);
                late_ms[0] += late as f64 / 1e3;
                late_ms[1] += held as f64 / 1e3;
                if cause == 6 {
                    own_on += unpack_u32x2(e.p[1])[0];
                    own_n += 1;
                }
            }
            None => counts[from_columns(&view.frames[i])] += 1,
        }
    }
    let n = hitches.len();
    let ours: usize = OURS.iter().map(|&c| counts[c]).sum();
    let share = ours as f64 / n as f64;
    let severity = if n >= 5 && share >= WARN_SHARE { Severity::Warning } else { Severity::Info };
    let (top, top_n) = OURS.iter().map(|&c| (c, counts[c])).max_by_key(|r| r.1).unwrap_or((1, 0));
    let mut v = Verdict::new(
        severity,
        format!(
            "{ours} of {n} hitches ours ({:.0} %), {} the title's own work, {} the card; the most of ours: {} ({top_n})",
            share * 100.0,
            counts[6],
            counts[0],
            CAUSES[top]
        ),
    );
    let parts: Vec<String> = (0..8).filter(|&c| counts[c] > 0).map(|c| format!("{} {}", CAUSES[c], counts[c])).collect();
    v.what = format!(
        "By cause: {}{}. Of the hitches with the title's cause given, the title asked {:.0} ms late in all, held at its present {:.0} ms \
         of it; in its own late frames its threads were {:.0} ms on the processor on average.",
        if parts.is_empty() { "none".to_owned() } else { parts.join(", ") },
        if counts[8] > 0 { format!(", not told (F2 not recording) {}", counts[8]) } else { String::new() },
        late_ms[0],
        late_ms[1],
        if own_n == 0 { 0.0 } else { own_on as f64 / own_n as f64 / 1e3 },
    );
    v.cause = match top {
        2 => "the title waits at its present for room in our line: the line or the frames before it are behind".into(),
        3 => "the title's threads spend the time in our calls or the pager's commits and decommits".into(),
        4 => "the title's busiest thread waits on an object our code sets late".into(),
        _ if severity == Severity::Info => {
            "the hitches are mostly the title's own work (its threads busier as the world streams in) or the card".into()
        }
        _ => "our line takes 70 % of the frame or more".into(),
    };
    v.confidence = 0.6;
    if let (Some(a), Some(b)) = (hitches.first(), hitches.last()) {
        v.frames = (view.frames[a.0].frame(), view.frames[b.0].frame());
    }
    v.next.push("the recording's lines: \"hitch cause\" on each hitch, with its measures".into());
    v.next.push("held: the line's time (line worked, stood at) in the frames before; calls: the HITCH line's title in our calls".into());
    v.key = "frame:hitch_causes".into();
    vec![v]
}

/// One verdict while the hard ceiling was set (`MUD_VRAM_CEILING_MB`): the
/// peak of ours against it, the seconds over it, what it turned away, and
/// the drain's work.
pub fn vram_ceiling(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::VramCeiling).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let ceiling = last.p[1];
    let peak = events.iter().map(|e| e.p[0]).max().unwrap_or(0);
    let over = events.iter().filter(|e| e.aux & 1 != 0).count();
    let (tex, win) = events.iter().map(|e| unpack_u32x2(e.p[2])).fold((0u64, 0u64), |a, [t, w]| (a.0 + t, a.1 + w));
    let drained: u64 = events.iter().map(|e| e.p[3]).sum();
    let pressed = events.iter().filter(|e| e.aux & 2 != 0).count();
    let mb = |b: u64| b >> 20;
    let severity = if over > 0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!("ours peaked at {} MB against a hard ceiling of {} MB, over it {over} s of {}", mb(peak), mb(ceiling), events.len()),
    );
    v.what = format!(
        "Turned away by the ceiling: new textures {tex} (shown from what they had while they waited), windows {win} (placed in the \
         PC's memory); the order's drain let go {} MB; pressed {pressed} s.",
        mb(drained)
    );
    v.cause = if over > 0 {
        "what the lines do not hold (render targets, ray-tracing structures, the driver's own) took ours past the ceiling, or the \
         drain could not find cold copies fast enough"
            .into()
    } else {
        "the ceiling held".into()
    };
    v.confidence = 0.7;
    if let Some(first) = events.first() {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.next.push("over it: the VRAM ledger's line by owner (vram) at the peak".into());
    v.next.push("many textures turned away: gray or soft textures in the pictures at those frames".into());
    v.key = "memory:vram_ceiling".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::FrameRec;

    fn frame(n: u64, ms: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::FrameUs, ms * 1000);
        f
    }

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    #[test]
    fn hitches_are_split_by_their_cause() {
        let hitch_at = [40u64, 60, 80, 90];
        let mut frames: Vec<FrameRec> = (1..=100).map(|n| frame(n, if hitch_at.contains(&n) { 80 } else { 16 })).collect();
        // Hitch 90 has no event: the card by its columns.
        frames[89].set(Col::CardUs, 70_000);
        let e = [
            ev(EventKind::HitchCause, 40, 6, [pack_u32x2(70_000, 2_000), pack_u32x2(300_000, 26_000), 0, 0]),
            ev(EventKind::HitchCause, 61, 2, [pack_u32x2(60_000, 30_000), 0, 0, 0]),
            ev(EventKind::HitchCause, 80, 2, [pack_u32x2(60_000, 25_000), 0, 0, 0]),
        ];
        let v = hitch_causes(&View { frames: &frames, events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert!(v[0].title.starts_with("2 of 4 hitches ours (50 %), 1 the title's own work, 1 the card"), "{}", v[0].title);
        assert!(v[0].title.contains("the title held at its present by our line (2)"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info, "under 5 hitches");
        assert!(v[0].what.contains("300 ms on the processor"), "{}", v[0].what);
        let none = hitch_causes(&View { frames: &frames[..30], events: &[], history: &[], source: Source::None, online: false });
        assert!(none.is_empty());
    }

    #[test]
    fn the_ceiling_says_its_peak_and_what_it_turned_away() {
        const MB: u64 = 1 << 20;
        let e = [
            ev(EventKind::VramCeiling, 10, 0, [11_000 * MB, 12_000 * MB, pack_u32x2(3, 1), 200 * MB]),
            ev(EventKind::VramCeiling, 70, 3, [12_300 * MB, 12_000 * MB, pack_u32x2(5, 0), 300 * MB]),
        ];
        let v = vram_ceiling(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "ours peaked at 12300 MB against a hard ceiling of 12000 MB, over it 1 s of 2");
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("new textures 8") && v[0].what.contains("windows 1") && v[0].what.contains("let go 500 MB"), "{}", v[0].what);
        assert!(vram_ceiling(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
    }
}
