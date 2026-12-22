//! Lane fx-line (2026-12-22): our line's budget a frame (event 567
//! `line_budget`, with event 240 `line_parts` of the same frame-rate
//! line), and the early preparing's counters (event 568 `submit_prep`).
//!
//! Why: the line must come under about 12 ms a frame in the busy city, and
//! the card must not stand idle behind it. The table of what the line costs
//! was put together by hand from a dozen log lines; this prints it on every
//! run: over the whole run, for each side of an A/B, for the busy quarter
//! (the stretches with the most draws a frame) and for the second at nine
//! tenths, with how the card's idle behind us goes with the line's work.

use std::collections::HashMap;

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{AUX_SWITCH, Col, EventKind, EventRec};

/// The line's work a frame above which the busy quarter warns (ms).
pub const LINE_WARN_MS: f64 = 12.0;
/// The card idle behind us a frame above which the busy quarter warns (ms).
pub const BEHIND_WARN_MS: f64 = 0.5;

/// One stretch (a frame-rate line): its frames, side, and microseconds.
#[derive(Clone, Copy, Default)]
struct Stretch {
    frames: f64,
    on: bool,
    /// The submissions' work, the submitting clock's part, choosing, the
    /// settles' waits, the card idle, idle behind us, stands at
    /// translation.
    us: [f64; 7],
    /// The mean gap from ready to turn (µs).
    gap: f64,
    /// From event 240: before the clock, asking, steps, after, the refresh
    /// flushes' wall.
    parts: Option<[f64; 5]>,
    /// Draws a frame, where the frame records tell.
    draws: Option<f64>,
}

impl Stretch {
    fn line_ms(&self) -> f64 {
        self.us[0] / 1000.0 / self.frames
    }

    fn behind_ms(&self) -> f64 {
        self.us[5] / 1000.0 / self.frames
    }
}

/// Stretches summed: ms a frame of each part.
struct Row {
    frames: f64,
    ms: [f64; 7],
    gap: f64,
    parts: Option<[f64; 5]>,
}

fn row<'a>(of: impl Iterator<Item = &'a Stretch>) -> Option<Row> {
    let (mut frames, mut us, mut gap) = (0.0, [0.0; 7], 0.0);
    let (mut parts, mut parts_frames) = ([0.0; 5], 0.0);
    for s in of {
        frames += s.frames;
        for (a, b) in us.iter_mut().zip(s.us) {
            *a += b;
        }
        gap += s.gap * s.frames;
        if let Some(p) = s.parts {
            parts_frames += s.frames;
            for (a, b) in parts.iter_mut().zip(p) {
                *a += b;
            }
        }
    }
    (frames > 0.0).then(|| Row {
        frames,
        ms: us.map(|u| u / 1000.0 / frames),
        gap: gap / frames / 1000.0,
        parts: (parts_frames > 0.0).then(|| parts.map(|u| u / 1000.0 / parts_frames)),
    })
}

impl Row {
    fn text(&self) -> String {
        let [line, prepared, choosing, settles, idle, behind, stands] = self.ms;
        let parts = match self.parts {
            Some([before, asking, steps, after, flush]) => {
                format!("; before the clock {before:.1}, asking {asking:.1}, steps {steps:.1} (refresh flushes' wall {flush:.1}), after {after:.1}")
            }
            None => String::new(),
        };
        format!(
            "line {line:.1} ms (the submitting clock {prepared:.1}, outside it {:.1}){parts}; choosing {choosing:.2}, settles' waits \
             {settles:.2}, stands at translation {stands:.2}; card idle {idle:.1}, {behind:.2} of it behind us; ready to turn {:.1}; {}",
            (line - prepared).max(0.0),
            self.gap,
            if line > LINE_WARN_MS { format!("{:.1} over {LINE_WARN_MS:.0} ms", line - LINE_WARN_MS) } else { format!("{:.1} under {LINE_WARN_MS:.0} ms", LINE_WARN_MS - line) },
        )
    }
}

/// The least-squares slope of `y` over `x`, and Pearson's r (`None` with
/// fewer than four points or no spread in `x`).
pub(crate) fn fit(x: &[f64], y: &[f64]) -> Option<(f64, f64)> {
    let n = x.len().min(y.len());
    if n < 4 {
        return None;
    }
    let (mx, my) = (x[..n].iter().sum::<f64>() / n as f64, y[..n].iter().sum::<f64>() / n as f64);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (dx, dy) = (x[i] - mx, y[i] - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    (sxx > 0.0).then(|| (sxy / sxx, if syy > 0.0 { sxy / (sxx * syy).sqrt() } else { 0.0 }))
}

/// The busy quarter: the stretches with the most draws a frame (a quarter
/// of them, one at least; none with fewer than four that tell their draws).
fn busy(stretches: &[Stretch]) -> Vec<Stretch> {
    let mut with: Vec<Stretch> = stretches.iter().filter(|s| s.draws.is_some()).copied().collect();
    if with.len() < 4 {
        return Vec::new();
    }
    with.sort_by(|a, b| b.draws.unwrap_or(0.0).total_cmp(&a.draws.unwrap_or(0.0)));
    with.truncate((with.len() / 4).max(1));
    with
}

/// `line_budget` (456): from events 567 and 240, the line's budget a frame.
pub fn line_budget(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::LineBudget).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    // (The line's parts of the same frame-rate line: the same frame.)
    let parts: HashMap<u32, &EventRec> = view.events_of(EventKind::LineParts).map(|e| (e.frame, e)).collect();
    let stretches: Vec<Stretch> = events
        .iter()
        .map(|e| {
            let frames = f64::from(e.aux & 0x3fff).max(1.0);
            let pair = |i: usize| unpack_u32x2(e.p[i]).map(|v| v as f64);
            let ([work, prepared], [choosing, settles], [idle, behind], [stands, gap]) = (pair(0), pair(1), pair(2), pair(3));
            // The stretch's frames in the records: those up to the event's.
            let to = view.frames.partition_point(|f| f.get(Col::Frame) <= u64::from(e.frame));
            let from = view.frames[..to].partition_point(|f| f.get(Col::Frame) + u64::from(e.aux & 0x3fff) <= u64::from(e.frame));
            let of = &view.frames[from..to];
            Stretch {
                frames,
                on: e.aux & AUX_SWITCH != 0,
                us: [work, prepared, choosing, settles, idle, behind, stands],
                gap,
                parts: parts.get(&e.frame).map(|p| {
                    let ([before, asking], [steps, after], [flush, _]) = (unpack_u32x2(p.p[0]), unpack_u32x2(p.p[1]), unpack_u32x2(p.p[2]));
                    [before, asking, steps, after, flush].map(|v| v as f64)
                }),
                draws: (!of.is_empty()).then(|| of.iter().map(|f| f.get(Col::Draws)).sum::<u64>() as f64 / of.len() as f64),
            }
        })
        .collect();
    let Some(all) = row(stretches.iter()) else {
        return Vec::new();
    };
    let busy_of = busy(&stretches);
    let busy_row = row(busy_of.iter());
    let mut lines: Vec<f64> = stretches.iter().map(Stretch::line_ms).collect();
    lines.sort_by(f64::total_cmp);
    let p90 = lines[(lines.len() * 9 / 10).min(lines.len() - 1)];
    let x: Vec<f64> = stretches.iter().map(Stretch::line_ms).collect();
    let y: Vec<f64> = stretches.iter().map(Stretch::behind_ms).collect();
    let judged = busy_row.as_ref().unwrap_or(&all);
    let (line, behind) = (judged.ms[0], judged.ms[5]);
    let warn = line > LINE_WARN_MS || behind > BEHIND_WARN_MS;
    let which = if busy_row.is_some() { "in the busy quarter" } else { "over the run" };
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!("the line's budget a frame {which}: {}; the second at nine tenths {p90:.1} ms", judged.text()),
    );
    let mut what = format!("Over the run's {:.0} frames ({} frame-rate lines): {}.", all.frames, events.len(), all.text());
    let sides = [false, true].map(|on| row(stretches.iter().filter(|s| s.on == on)));
    if let [Some(off), Some(on)] = &sides {
        what += &format!(
            " By the A/B's side: off ({:.0} frames): {}. On ({:.0} frames): {}. On less off: the line {:+.2} ms, the card idle behind us {:+.2}.",
            off.frames,
            off.text(),
            on.frames,
            on.text(),
            on.ms[0] - off.ms[0],
            on.ms[5] - off.ms[5],
        );
    }
    match &busy_row {
        Some(b) => what += &format!(" The busy quarter is the {} lines with the most draws a frame ({:.0} frames).", busy_of.len(), b.frames),
        None => what += " The busy quarter is not told (fewer than four lines with frame records).",
    }
    match fit(&x, &y) {
        Some((slope, r)) => what += &format!(" The card idle behind us goes with the line's work: {slope:+.2} ms for each ms of the line (r {r:.2}, by line).",),
        None => what += " Too few lines to say how the card's idle behind us goes with the line's work.",
    }
    what += " The line: the submissions' work on our line's thread; the submitting clock counts its preparing without its waits \
             for the card; ready to turn: from a submission submitted and translated to its turn on the line.";
    v.what = what;
    v.cause = if line > LINE_WARN_MS && behind > BEHIND_WARN_MS {
        format!("the line costs more than {LINE_WARN_MS:.0} ms a frame {which} and the card stands idle behind it {behind:.2} ms")
    } else if line > LINE_WARN_MS {
        format!("the line costs more than {LINE_WARN_MS:.0} ms a frame {which}")
    } else if behind > BEHIND_WARN_MS {
        format!("the card stands idle behind the line {behind:.2} ms a frame {which}")
    } else {
        "the line's budget by part".into()
    };
    if warn {
        v.next.push("the largest parts are the ones to cut: see line_parts, refresh_split and line_wait_sites for what is in them".into());
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "cpu:line_budget".into();
    vec![v]
}

/// `MUD_SUBMIT_PREP`'s modes by event 568's code.
const MODES: [&str; 5] = ["off", "plan", "check", "ask", "full"];

/// `submit_prep` (457): from event 568, what the early preparing did a
/// frame, and whether bytes it read early changed before the turn.
pub fn submit_prep(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::SubmitPrep).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let frames = events.iter().map(|e| u64::from(e.aux & 0xfff)).sum::<u64>().max(1) as f64;
    let sum = |i: usize, half: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[half]).sum::<u64>() as f64;
    let (queued, done) = (sum(0, 0), sum(0, 1));
    let (copies, held) = (sum(1, 0), sum(1, 1));
    let (pages, diffs) = (sum(2, 0), sum(2, 1));
    let (changed, compared) = (sum(3, 0), sum(3, 1));
    let mut modes: Vec<&str> = Vec::new();
    for e in &events {
        let m = MODES[usize::from(e.aux >> 12 & 7).min(4)];
        if !modes.contains(&m) {
            modes.push(m);
        }
    }
    // (An early copy or asking of bytes the title wrote later is not exact.)
    let early = modes.iter().any(|m| matches!(*m, "ask" | "full"));
    let warn = early && changed > 0.0;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "the early preparing (MUD_SUBMIT_PREP {}) a frame: {:.1} submissions queued, {:.1} done; early copies {:.1} ({:.0}% held for a \
             flight); the check's pages {:.1}, differences {:.2}; read ranges changed after the early asking {:.2} of {:.1} compared",
            modes.join(", "),
            queued / frames,
            done / frames,
            copies / frames,
            if copies + held > 0.0 { 100.0 * held / (copies + held) } else { 0.0 },
            pages / frames,
            diffs / frames,
            changed / frames,
            compared / frames,
        ),
    );
    v.what = format!(
        "Over {frames:.0} frames ({} lines): the title's submissions prepared ahead of their turn on our line. A read range that \
         changed: bytes a submitted list reads that the title wrote after the early asking, so that an early copy of them is \
         not what the card must get.",
        events.len(),
    );
    v.cause = if warn {
        "the title writes bytes its submitted lists read after the early asking: a mode that copies early is not exact".into()
    } else {
        "the early preparing's work".into()
    };
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "cpu:submit_prep".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;
    use crate::schema::FrameRec;

    /// A frame-rate line of 50 frames ending at frame `50 * id`: `line` and
    /// `behind` in ms a frame.
    fn budget(id: u64, on: bool, line: f64, behind: f64) -> EventRec {
        let us = |ms: f64| (ms * 50.0 * 1000.0) as u64;
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 50) as u32,
            kind: EventKind::LineBudget as u16,
            aux: 50 | if on { AUX_SWITCH } else { 0 },
            p: [pack_u32x2(us(line), us(line - 1.0)), pack_u32x2(us(0.2), us(0.1)), pack_u32x2(us(2.0), us(behind)), pack_u32x2(us(0.3), 7_000)],
            ..Default::default()
        }
    }

    fn parts(id: u64) -> EventRec {
        let us = |ms: f64| (ms * 50.0 * 1000.0) as u64;
        EventRec {
            id: 100 + id,
            us: id * 1_000_000,
            frame: (id * 50) as u32,
            kind: EventKind::LineParts as u16,
            aux: 50,
            p: [pack_u32x2(us(1.0), us(3.0)), pack_u32x2(us(7.0), us(2.0)), pack_u32x2(us(4.0), us(8.0)), 0],
            ..Default::default()
        }
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_budget_is_a_frames_over_the_run_and_by_side() {
        assert!(line_budget(&view(&[], &[])).is_empty());
        // Two lines off at 14 ms, two on at 13: no frame records, so the run is judged.
        let e = [budget(1, false, 14.0, 0.4), parts(1), budget(2, true, 13.0, 0.2), budget(3, false, 14.0, 0.4), budget(4, true, 13.0, 0.2)];
        let v = line_budget(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("the line's budget a frame over the run: line 13.5 ms (the submitting clock 12.5, outside it 1.0)"), "{}", v[0].title);
        assert!(v[0].title.contains("before the clock 1.0, asking 3.0, steps 7.0 (refresh flushes' wall 4.0), after 2.0"), "{}", v[0].title);
        assert!(v[0].title.contains("choosing 0.20, settles' waits 0.10, stands at translation 0.30; card idle 2.0, 0.30 of it behind us; ready to turn 7.0; 1.5 over 12 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("On less off: the line -1.00 ms, the card idle behind us -0.20."), "{}", v[0].what);
        assert!(v[0].what.contains("The busy quarter is not told"), "{}", v[0].what);
        // The idle behind us in step with the line: 0.2 ms for each ms.
        assert!(v[0].what.contains("+0.20 ms for each ms of the line (r 1.00"), "{}", v[0].what);
        assert_eq!(v[0].cause, "the line costs more than 12 ms a frame over the run");
    }

    #[test]
    fn the_busy_quarter_is_judged_where_the_draws_tell_it() {
        // Eight lines of 50 frames: the last two with 9,000 draws a frame and a 13 ms line, the others light at 8 ms.
        let mut frames = Vec::new();
        for n in 1..=400u64 {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::Draws, if n > 300 { 9_000 } else { 2_000 });
            frames.push(f);
        }
        let e: Vec<EventRec> = (1..=8).map(|id| budget(id, false, if id > 6 { 13.0 } else { 8.0 }, 0.1)).collect();
        let v = line_budget(&view(&frames, &e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("the line's budget a frame in the busy quarter: line 13.0 ms"), "{}", v[0].title);
        assert!(v[0].title.ends_with("the second at nine tenths 13.0 ms"), "{}", v[0].title);
        assert!(v[0].what.starts_with("Over the run's 400 frames (8 frame-rate lines): line 9."), "{}", v[0].what);
        assert!(v[0].what.contains("The busy quarter is the 2 lines with the most draws a frame (100 frames)"), "{}", v[0].what);
        // Under both lines: no warning. At them exactly: none either.
        let e: Vec<EventRec> = (1..=8).map(|id| budget(id, false, 12.0, 0.5)).collect();
        let v = line_budget(&view(&frames, &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("0.0 under 12 ms"), "{}", v[0].title);
        // The card idle behind us alone warns.
        let e: Vec<EventRec> = (1..=8).map(|id| budget(id, false, 9.0, 0.8)).collect();
        let v = line_budget(&view(&frames, &e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(v[0].cause, "the card stands idle behind the line 0.80 ms a frame in the busy quarter");
    }

    #[test]
    fn a_line_is_fitted() {
        let (slope, r) = fit(&[1.0, 2.0, 3.0, 4.0], &[1.5, 2.0, 2.5, 3.0]).unwrap();
        assert!((slope - 0.5).abs() < 1e-9 && (r - 1.0).abs() < 1e-9);
        assert!(fit(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]).is_none());
        assert!(fit(&[2.0; 4], &[1.0, 2.0, 3.0, 4.0]).is_none());
        assert_eq!(fit(&[1.0, 2.0, 3.0, 4.0], &[5.0; 4]), Some((0.0, 0.0)));
    }

    fn prep(id: u64, mode: u16, changed: u64) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 50) as u32,
            kind: EventKind::SubmitPrep as u16,
            aux: 50 | mode << 12,
            p: [pack_u32x2(750, 700), pack_u32x2(300, 100), pack_u32x2(50, 5), pack_u32x2(changed, 400)],
            ..Default::default()
        }
    }

    #[test]
    fn the_early_preparing_warns_of_reads_that_changed_under_an_early_copy() {
        assert!(submit_prep(&view(&[], &[])).is_empty());
        let v = submit_prep(&view(&[], &[prep(1, 4, 10), prep(2, 4, 0)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.starts_with("the early preparing (MUD_SUBMIT_PREP full) a frame: 15.0 submissions queued, 14.0 done; early copies 6.0 (25% held for a flight)"), "{}", v[0].title);
        assert!(v[0].title.ends_with("the check's pages 1.0, differences 0.10; read ranges changed after the early asking 0.10 of 8.0 compared"), "{}", v[0].title);
        // Planning only reads nothing early; the check measures it.
        assert_eq!(submit_prep(&view(&[], &[prep(1, 2, 10)]))[0].severity, Severity::Info);
        assert_eq!(submit_prep(&view(&[], &[prep(1, 4, 0)]))[0].severity, Severity::Info);
        assert!(submit_prep(&view(&[], &[prep(1, 1, 0), prep(2, 3, 0)]))[0].title.contains("(MUD_SUBMIT_PREP plan, ask)"));
    }
}
