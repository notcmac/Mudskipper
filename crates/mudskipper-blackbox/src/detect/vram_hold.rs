//! Lane rw-vram (2026-12-21): the card's memory against its budget in the
//! city, after drive 12 (play-1797822914) collapsed with ours at 86-96 % of
//! the budget for its last three minutes.
//!
//! - `vram_hold` (320): with `MUD_VRAM_HOLD` (event `vram_hold`, 430, each
//!   move of its line), the frames whose VRAM in use stood over the hold's
//!   line and over 85 % of the budget, the peak against the line.
//! - `budget_knee` (321): from the budget changes (event 8): where ours stood
//!   when the system cut the budget, and where when it gave it back. In
//!   drives 9-12 the budget fell 23,748 → ~21,700 MB each time ours crossed
//!   about 16-17 GB, and came back when ours fell under about 15.4-16.3 GB:
//!   the budget follows ours, so a line that is a share of it moves under it.

use super::{Severity, Verdict, View};
use crate::schema::{Col, EventKind, EventRec};

fn mb(b: u64) -> u64 {
    b >> 20
}

/// The median of `v` (0 when empty).
fn median(mut v: Vec<u64>) -> u64 {
    if v.is_empty() {
        return 0;
    }
    v.sort_unstable();
    v[v.len() / 2]
}

/// Frames from which a verdict may warn.
pub const FRAMES_LEAST: usize = 600;

/// One verdict while the budget hold was on: frames over its line, frames
/// over 85 % of the budget, the peak. Warning when ours stood over 85 % of
/// the budget in a tenth of the frames or more (the hold did not keep it
/// under the policy's line).
pub fn vram_hold(view: &View<'_>) -> Vec<Verdict> {
    let moves: Vec<&EventRec> = view.events_of(EventKind::VramHold).collect();
    let (Some(first), Some(last)) = (moves.first(), moves.last()) else { return Vec::new() };
    let (mut seen, mut over_line, mut over_85) = (0usize, 0usize, 0usize);
    let (mut peak, mut peak_line, mut peak_frame) = (0u64, 0u64, 0u64);
    let mut i = 0usize;
    let mut line = 0u64;
    for f in view.frames {
        let n = f.frame();
        while i < moves.len() && u64::from(moves[i].frame) <= n {
            line = moves[i].p[0];
            i += 1;
        }
        let (used, budget) = (f.get(Col::VramInUse), f.get(Col::VramBudget));
        if line == 0 || used == 0 || budget == 0 {
            continue;
        }
        seen += 1;
        if used > line {
            over_line += 1;
        }
        if u128::from(used) * 100 > u128::from(budget) * 85 {
            over_85 += 1;
        }
        if used > peak {
            (peak, peak_line, peak_frame) = (used, line, n);
        }
    }
    let lines: Vec<u64> = moves.iter().map(|e| e.p[0]).collect();
    let (low, high) = (lines.iter().copied().min().unwrap_or(0), lines.iter().copied().max().unwrap_or(0));
    let top_capped = moves.iter().filter(|e| e.aux & 1 != 0).count();
    let warn = seen >= FRAMES_LEAST && over_85 * 10 >= seen;
    let pct = |n: usize| if seen == 0 { 0.0 } else { n as f64 * 100.0 / seen as f64 };
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "budget hold: line {}-{} MB; ours over it {:.0} % of the frames, over 85 % of the budget {:.0} %; peak {} MB",
            mb(low),
            mb(high),
            pct(over_line),
            pct(over_85),
            mb(peak)
        ),
    );
    v.what = format!(
        "MUD_VRAM_HOLD on: its line moved {} times ({} of them set by the highest budget's share, not the floor's), {} MB at the \
         last move (floor {} MB, highest budget {} MB). Of {seen} frames with a VRAM sample: over the line {over_line}, over 85 % of \
         the budget {over_85}. The peak {} MB at frame {peak_frame}, the line then {} MB.",
        moves.len(),
        top_capped,
        mb(last.p[0]),
        mb(last.p[1]),
        mb(last.p[2]),
        mb(peak),
        mb(peak_line)
    );
    v.cause = if warn {
        "what costs no picture gave way and ours stood over the policy's line all the same: the rest is what nothing drains \
         (windows, render targets, RT structures, the driver's own) and the textures slots hold"
            .into()
    } else {
        "the hold kept ours under the policy's line (85 % of the budget) most of the drive".into()
    };
    v.next.push("the VRAM ledger's line by owner (vram) at the peak; budget_knee for where the system cut the budget".into());
    v.next.push("judge it with vram_collapse (like-for-like card time) and texture_churn (copies made again)".into());
    v.confidence = 0.75;
    v.frames = (u64::from(first.frame), view.frames.last().map_or(u64::from(last.frame), |f| f.frame()));
    v.us = (first.us, last.us);
    v.key = "memory:vram_hold".into();
    vec![v]
}

/// Budget moves at least this large count as a cut or a return (bytes).
pub const KNEE_STEP: u64 = 1_024 << 20;

/// One verdict when the system cut the card's budget by a GB or more: ours
/// at each cut and at each return (event 8's `in_use_bytes`). Warning when
/// it cut it twice or more and gave it back at least once (the budget
/// follows ours: lines that are its share move under ours).
pub fn budget_knee(view: &View<'_>) -> Vec<Verdict> {
    let changes: Vec<&EventRec> = view.events_of(EventKind::BudgetChange).collect();
    let mut cuts: Vec<(u64, u64, u64, u32)> = Vec::new();
    let mut backs: Vec<(u64, u64, u64, u32)> = Vec::new();
    for e in &changes {
        let [old, new, used, _] = e.p;
        if old == 0 || used == 0 {
            continue;
        }
        if old >= new.saturating_add(KNEE_STEP) {
            cuts.push((old, new, used, e.frame));
        } else if new >= old.saturating_add(KNEE_STEP) {
            backs.push((old, new, used, e.frame));
        }
    }
    let Some(first) = cuts.first() else { return Vec::new() };
    let cut_used = median(cuts.iter().map(|c| c.2).collect());
    let back_used = median(backs.iter().map(|c| c.2).collect());
    let top = cuts.iter().map(|c| c.0).max().unwrap_or(0);
    let low = cuts.iter().map(|c| c.1).min().unwrap_or(0);
    let warn = cuts.len() >= 2 && !backs.is_empty();
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "the system cut the card's budget {} times (by 1 GB or more) with ours at {} MB on median, gave it back {} times with ours at {} MB",
            cuts.len(),
            mb(cut_used),
            backs.len(),
            mb(back_used)
        ),
    );
    v.what = format!(
        "Budget {} MB at most before a cut, {} MB the lowest after one. Ours at the cuts: {}; at the returns: {}. The policy's line \
         (85 %) fell with each cut by {} MB.",
        mb(top),
        mb(low),
        cuts.iter().map(|c| format!("{} MB (frame {})", mb(c.2), c.3)).collect::<Vec<_>>().join(", "),
        if backs.is_empty() {
            "none".to_owned()
        } else {
            backs.iter().map(|c| format!("{} MB (frame {})", mb(c.2), c.3)).collect::<Vec<_>>().join(", ")
        },
        mb((top.saturating_sub(low)) / 100 * 85)
    );
    v.cause = if warn {
        "the budget follows ours: past about the cuts' use the system keeps room for the other programs; a line that is a share of \
         the budget falls under ours the moment ours crosses it"
            .into()
    } else {
        "another program took the card's memory, or ours crossed the system's knee once".into()
    };
    v.next.push("MUD_VRAM_HOLD=<floor %>,<highest budget %> (a second number under the cuts' use: keep ours under the knee)".into());
    v.confidence = if warn { 0.7 } else { 0.5 };
    let last = cuts.last().map_or(first.3, |c| c.3).max(backs.last().map_or(0, |c| c.3));
    v.frames = (u64::from(first.3), u64::from(last));
    v.key = "memory:budget_knee".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::FrameRec;

    const MB: u64 = 1 << 20;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn frame(n: u64, used_mb: u64, budget_mb: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::VramInUse, used_mb * MB);
        f.set(Col::VramBudget, budget_mb * MB);
        f
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_hold_counts_frames_over_its_line_and_the_policys() {
        let events = [
            ev(EventKind::VramHold, 1, 0, [18_500 * MB, 23_748 * MB, 23_748 * MB, 3_000 * MB]),
            ev(EventKind::VramHold, 500, 0, [16_900 * MB, 21_686 * MB, 23_748 * MB, 17_000 * MB]),
        ];
        // 1-499 at 15 GB of 23.7; 500-1000 at 19 GB of 21.7 (88 %).
        let frames: Vec<FrameRec> =
            (1..=1000).map(|n| if n < 500 { frame(n, 15_000, 23_748) } else { frame(n, 19_000, 21_686) }).collect();
        let v = vram_hold(&view(&frames, &events));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("budget hold: line 16900-18500 MB; ours over it 50 % of the frames"), "{}", v[0].title);
        assert!(v[0].title.contains("over 85 % of the budget 50 %") && v[0].title.ends_with("peak 19000 MB"), "{}", v[0].title);
        assert!(v[0].what.contains("the line then 16900 MB"), "{}", v[0].what);
        // Held: all under.
        let held: Vec<FrameRec> = (1..=1000).map(|n| frame(n, 15_000, 21_686)).collect();
        assert_eq!(vram_hold(&view(&held, &events))[0].severity, Severity::Info);
        assert!(vram_hold(&view(&held, &[])).is_empty(), "off: nothing");
    }

    /// Drive 12's budget changes.
    #[test]
    fn the_knee_is_where_ours_stood_at_the_cuts() {
        let b = EventKind::BudgetChange;
        let events = [
            ev(b, 1, 0, [0, 23_748 * MB, 3_158 * MB, 0]),
            ev(b, 100, 0, [23_748 * MB, 21_678 * MB, 16_817 * MB, 0]),
            ev(b, 200, 0, [21_678 * MB, 23_748 * MB, 13_892 * MB, 0]),
            ev(b, 300, 0, [23_748 * MB, 21_686 * MB, 16_721 * MB, 0]),
            ev(b, 400, 0, [21_686 * MB, 21_596 * MB, 20_326 * MB, 0]),
        ];
        let v = budget_knee(&view(&[], &events));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(
            v[0].title,
            "the system cut the card's budget 2 times (by 1 GB or more) with ours at 16817 MB on median, gave it back 1 times with ours at 13892 MB"
        );
        assert!(v[0].what.contains("16721 MB (frame 300)"), "{}", v[0].what);
        // Small moves only: nothing.
        assert!(budget_knee(&view(&[], &events[..1])).is_empty());
        assert!(budget_knee(&view(&[], &[ev(b, 5, 0, [23_748 * MB, 23_600 * MB, 9_000 * MB, 0])])).is_empty());
    }
}
