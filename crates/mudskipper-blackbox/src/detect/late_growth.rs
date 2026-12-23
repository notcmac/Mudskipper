//! Lane rw-late2 (2026-12-21): what grows over a drive.
//!
//! In drives 9-13 of 2026-12-21 the gap between the frame and the card's
//! time grew from 1-3 ms in the first three minutes to 5-7 ms after the
//! fourth, at the same draws. Put side by side (draws 6,500-9,500):
//! the line's asking +1.1-1.4 ms, its lists' steps +1.5, our line on the
//! processor +2.0-2.5, the title's threads +50-60 ms on the processor, the
//! game's storage requests 3,000 → 6,000-7,000 a second, the pager's
//! commits 13 → 30-40 a frame, the textures refreshed 120 → 280 a frame and
//! the windows 40 → 120. And one table grew without bound: the title's
//! texture objects, 50,000 → 450,000 (event `hosted_walks`, 445).
//!
//! - `late_growth` (335): the drive's first three minutes against what came
//!   after the fourth, frames of like draws only: the gap, the line's
//!   parts, the storage and the pager per frame; with event 445, the table
//!   of title textures and the walks over it. Warning when the gap grew by
//!   2 ms or more; the cause says whether the game asked for more (its
//!   storage requests 1.5 times or more) or our side grew alone.

use super::{Severity, Verdict, View};
use crate::schema::{Col, EventKind, FrameRec};

/// The early part ends here, the late begins here (µs since the start).
pub const EARLY_END_US: u64 = 180_000_000;
pub const LATE_FROM_US: u64 = 240_000_000;

/// Draws a frame of the city (like for like).
pub const DRAWS_LOW: u64 = 6_500;
pub const DRAWS_HIGH: u64 = 9_500;

/// Frames each side needs.
pub const FRAMES_LEAST: usize = 300;

/// The gap's growth that warns (µs).
pub const GAP_WARN_US: f64 = 2_000.0;

/// Means over frames: frame, card, gap, line worked, asking, steps
/// (µs), storage requests and pager commits a frame, draws.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Side {
    pub n: usize,
    pub frame: f64,
    pub card: f64,
    pub gap: f64,
    pub line: f64,
    pub asking: f64,
    pub steps: f64,
    pub ds: f64,
    pub pager: f64,
    pub draws: f64,
}

/// The means of `frames` (city frames only). Pure.
pub fn side<'a>(frames: impl Iterator<Item = &'a FrameRec>) -> Side {
    let mut s = Side::default();
    let mut sums = [0f64; 9];
    for f in frames {
        let (fr, cd) = (f.get(Col::FrameUs), f.get(Col::CardUs));
        if fr == 0 {
            continue;
        }
        s.n += 1;
        for (sum, v) in sums.iter_mut().zip([
            fr,
            cd,
            fr.saturating_sub(cd),
            f.get(Col::LineWorkUs),
            f.get(Col::CpuU1),
            f.get(Col::CpuU2),
            f.get(Col::DsServed),
            f.get(Col::PagerCommits),
            f.get(Col::Draws),
        ]) {
            *sum += v as f64;
        }
    }
    if s.n > 0 {
        let n = s.n as f64;
        [s.frame, s.card, s.gap, s.line, s.asking, s.steps, s.ds, s.pager, s.draws] = sums.map(|v| v / n);
    }
    s
}

fn city(f: &FrameRec) -> bool {
    (DRAWS_LOW..DRAWS_HIGH).contains(&f.get(Col::Draws))
}

/// One verdict when both sides have enough city frames.
pub fn late_growth(view: &View<'_>) -> Vec<Verdict> {
    let early = side(view.frames.iter().filter(|f| city(f) && f.get(Col::TimeUs) < EARLY_END_US));
    let late = side(view.frames.iter().filter(|f| city(f) && f.get(Col::TimeUs) >= LATE_FROM_US));
    if early.n < FRAMES_LEAST || late.n < FRAMES_LEAST {
        return Vec::new();
    }
    let ms = |us: f64| us / 1e3;
    let grew = late.gap - early.gap;
    let asked_more = early.ds > 0.0 && late.ds >= early.ds * 1.5;
    // Event 445: the table of title textures and the walks over it.
    let tables: Vec<_> = view.events_of(EventKind::HostedWalks).collect();
    let table = |at_or_before: u64| {
        tables.iter().rev().find(|e| e.us <= at_or_before).or(tables.first()).map_or(0, |e| e.p[0])
    };
    let (t_early, t_last) = (table(EARLY_END_US), tables.last().map_or(0, |e| e.p[0]));
    let walks_late_ms: f64 =
        tables.iter().filter(|e| e.us >= LATE_FROM_US).map(|e| e.p[2] as f64 / 1e3).sum::<f64>()
            / tables.iter().filter(|e| e.us >= LATE_FROM_US).count().max(1) as f64;
    let indexed = tables.iter().any(|e| e.aux & 2 != 0);
    let warn = grew >= GAP_WARN_US;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "late in the drive the gap over the card's time {:.1} → {:.1} ms at like draws (frame {:.1} → {:.1}, card {:.1} → {:.1}); \
             the game's storage requests {:.0} → {:.0} a frame",
            ms(early.gap),
            ms(late.gap),
            ms(early.frame),
            ms(late.frame),
            ms(early.card),
            ms(late.card),
            early.ds,
            late.ds
        ),
    );
    v.what = format!(
        "City frames ({DRAWS_LOW}-{DRAWS_HIGH} draws): {} in the first {} s, {} after {} s (draws {:.0} / {:.0}). Our line worked \
         {:.1} → {:.1} ms, its asking {:.1} → {:.1}, its lists' steps {:.1} → {:.1}; pager commits {:.1} → {:.1} a frame. Title \
         textures in the table {} at {} s, {} at the end{}; the walks over them {:.1} ms every ten seconds late in the drive{}.",
        early.n,
        EARLY_END_US / 1_000_000,
        late.n,
        LATE_FROM_US / 1_000_000,
        early.draws,
        late.draws,
        ms(early.line),
        ms(late.line),
        ms(early.asking),
        ms(late.asking),
        ms(early.steps),
        ms(late.steps),
        early.pager,
        late.pager,
        t_early,
        EARLY_END_US / 1_000_000,
        t_last,
        if tables.is_empty() { " (no event 445: an older build)" } else { "" },
        walks_late_ms,
        if indexed { ", over the index of those with a copy (MUD_TEX_HOSTED_INDEX)" } else { "" },
    );
    v.cause = if !warn {
        "the gap held: nothing on our side grew with the drive".into()
    } else if asked_more {
        "the game streams more late in the drive (its storage requests 1.5 times or more): our line's refreshes and askings, the \
         title's threads and the pager grow with what it writes, not with time; what grows with time alone is the table of title \
         textures (event 445)"
            .into()
    } else {
        "our side grew with the drive at the same draws and the same streaming: a table or a list that grows (event 445's table, \
         the windows, the write watch's ranges)"
            .into()
    };
    if t_last > 0 && t_early > 0 && t_last >= t_early * 2 && !indexed {
        v.next.push(
            "MUD_TEX_HOSTED_INDEX=1 (or in MUD_AB): the sweep's, the census's and the dedupe's walks over the title textures with a \
             host copy only"
                .into(),
        );
    }
    v.next.push("line_split and line_parts for the line's parts; texture_churn for what the game streams".into());
    v.confidence = if warn { 0.7 } else { 0.5 };
    let first = view.frames.iter().find(|f| f.get(Col::TimeUs) >= LATE_FROM_US).map_or(0, FrameRec::frame);
    v.frames = (first, view.frames.last().map_or(first, FrameRec::frame));
    v.key = "speed:late_growth".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn frame(n: u64, t_s: u64, frame_ms: u64, card_ms: u64, ds: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, t_s * 1_000_000);
        f.set(Col::FrameUs, frame_ms * 1000);
        f.set(Col::CardUs, card_ms * 1000);
        f.set(Col::Draws, 8000);
        f.set(Col::DsServed, ds);
        f
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    /// Drive 12's shape: the gap 2-3 ms early, 6 late, the game streaming
    /// twice as much.
    #[test]
    fn a_late_gap_with_more_streaming_is_named_so() {
        let mut frames: Vec<FrameRec> = (0..400).map(|i| frame(i, 30 + i / 4, 22, 20, 90)).collect();
        frames.extend((0..400).map(|i| frame(1000 + i, 250 + i / 4, 28, 22, 190)));
        let ev = |us: u64, table: u64| EventRec {
            us,
            kind: EventKind::HostedWalks as u16,
            p: [table, 0, 40_000, 3_000],
            ..Default::default()
        };
        let events = [ev(170_000_000, 150_000), ev(400_000_000, 420_000)];
        let v = late_growth(&view(&frames, &events));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("late in the drive the gap over the card's time 2.0 → 6.0 ms"), "{}", v[0].title);
        assert!(v[0].cause.starts_with("the game streams more"), "{}", v[0].cause);
        assert!(v[0].what.contains("Title textures in the table 150000 at 180 s, 420000 at the end"), "{}", v[0].what);
        assert!(v[0].next[0].starts_with("MUD_TEX_HOSTED_INDEX=1"), "{:?}", v[0].next);
        // The same streaming: our side.
        let mut same: Vec<FrameRec> = (0..400).map(|i| frame(i, 30 + i / 4, 22, 20, 90)).collect();
        same.extend((0..400).map(|i| frame(1000 + i, 250 + i / 4, 28, 22, 100)));
        assert!(late_growth(&view(&same, &[]))[0].cause.starts_with("our side grew"));
        // Held: info.
        let mut held: Vec<FrameRec> = (0..400).map(|i| frame(i, 30 + i / 4, 22, 20, 90)).collect();
        held.extend((0..400).map(|i| frame(1000 + i, 250 + i / 4, 22, 20, 90)));
        assert_eq!(late_growth(&view(&held, &[]))[0].severity, Severity::Info);
        // Too short a drive: nothing.
        assert!(late_growth(&view(&frames[..400], &[])).is_empty());
    }
}
