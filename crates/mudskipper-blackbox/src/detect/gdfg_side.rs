//! Lane gdfg2 (2026-12-22): the CMAC engine's GDFG side (gap frames, pacing,
//! the compute lane, Anti-Lag 2's marks), ported from the AMD engine's
//! `host::multi`, `gapframe` and `antilag`.
//!
//! - `gdfg_side` (870), from events 870 to 873 (windows of about five
//!   seconds, summed): Warning when GDFG's steps were off their due step by
//!   more than 2 ms at the 95th percentile over the run's windows (the
//!   AMD engine's own pacing held 0.55 to 0.8 ms in the mean at 2x), when
//!   more than a tenth of the lane's jobs were made too late to be shown, or
//!   when the driver refused more than a tenth of Anti-Lag 2's marks; Info
//!   otherwise, with the gap frames shown and why others were not.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// The 95th percentile steps off their due step, µs, past which GDFG's
/// pacing is said to be uneven.
const PACE_P95_WARN_US: u64 = 2_000;

/// `gdfg_side` (870).
pub fn gdfg_side(view: &View<'_>) -> Vec<Verdict> {
    let of = |kind| view.events_of(kind).collect::<Vec<&EventRec>>();
    let (gaps, pace, lane, marks) = (of(EventKind::GdfgGaps), of(EventKind::GdfgPace), of(EventKind::GdfgLane), of(EventKind::GdfgMarks));
    let all: Vec<&EventRec> = gaps.iter().chain(&pace).chain(&lane).chain(&marks).copied().collect();
    let (Some(first), Some(last)) = (all.iter().min_by_key(|e| e.us), all.iter().max_by_key(|e| e.us)) else {
        return Vec::new();
    };
    let sum = |events: &[&EventRec], i: usize| events.iter().map(|e| e.p[i]).sum::<u64>();
    let most = |events: &[&EventRec], i: usize| events.iter().map(|e| e.p[i]).max().unwrap_or(0);
    let mut parts = Vec::new();
    let mut warn: Option<(String, String, String)> = None;
    if !pace.is_empty() {
        let shown = sum(&pace, 0);
        // (The mean weighted by the pictures of each window.)
        let mean = pace.iter().map(|e| e.p[1] * e.p[0]).sum::<u64>().checked_div(shown).unwrap_or(0);
        let p95 = most(&pace, 2);
        let amd = pace.iter().any(|e| e.aux & 1 != 0);
        parts.push(format!(
            "pacing ({}): {shown} pictures shown, steps off their due step {:.2} ms in the mean, {:.2} ms at the worst window's 95th percentile, {:.2} ms at most",
            if amd { "the AMD engine's, ready first" } else { "cmac's" },
            mean as f64 / 1e3,
            p95 as f64 / 1e3,
            most(&pace, 3) as f64 / 1e3
        ));
        if p95 > PACE_P95_WARN_US {
            warn = Some((
                format!("GDFG's frame pacing was uneven: steps up to {:.1} ms off at the 95th percentile", p95 as f64 / 1e3),
                "the in-between frames made late against the title's frame time (the card busy), or the title's frame times swinging".into(),
                if amd { "CMAC_GDFG_PACE=0 for cmac's own pacer, to compare" } else { "CMAC_GDFG_PACE=1 for the AMD engine's pacing, to compare" }.into(),
            ));
        }
    }
    if !gaps.is_empty() {
        parts.push(format!(
            "gap frames: {} shown, {} not shown (the real frame first), {} not made, {} real frames without what one is made from",
            sum(&gaps, 0),
            sum(&gaps, 1),
            sum(&gaps, 2),
            sum(&gaps, 3)
        ));
    }
    if !lane.is_empty() {
        let (jobs, late) = (sum(&lane, 0), sum(&lane, 1));
        let direct = lane.iter().any(|e| e.aux != 2);
        parts.push(format!(
            "compute lane{}: {jobs} jobs, {late} made too late to be shown, made up to {:.1} ms after the present",
            if direct { " (a direct queue: the card gave no compute queue)" } else { "" },
            most(&lane, 3) as f64 / 1e3
        ));
        if warn.is_none() && jobs > 0 && late * 10 > jobs {
            warn = Some((
                format!("GDFG's compute lane made {late} of {jobs} jobs too late to be shown"),
                "the lane's work waits behind the title's on the card (async compute starved), or the copy it waits for came late".into(),
                "CMAC_GDFG_ASYNC=0 to make them on the graphics queue again".into(),
            ));
        }
    }
    if !marks.is_empty() {
        let refused = sum(&marks, 3);
        let sent = sum(&marks, 0) + sum(&marks, 1) + sum(&marks, 2);
        parts.push(format!(
            "Anti-Lag 2 marks: {} frame ends, {} generated and {} real frame types, {refused} refused",
            sum(&marks, 0),
            sum(&marks, 1),
            sum(&marks, 2)
        ));
        if warn.is_none() && refused * 10 > sent + refused && refused > 0 {
            warn = Some((
                format!("Anti-Lag 2 refused {refused} of GDFG's frame generation marks"),
                "a driver without the SDK's version 2 data (frame generation marks)".into(),
                "CMAC_GDFG_ANTILAG_MARKS=0, or a newer driver".into(),
            ));
        }
    }
    let mut v = match warn {
        Some((title, cause, next)) => {
            let mut v = Verdict::new(Severity::Warning, title);
            v.cause = cause;
            v.confidence = 0.5;
            v.next.push(next);
            v
        }
        None => Verdict::new(Severity::Info, "GDFG's side: pacing, gap frames, lane and marks as counted"),
    };
    v.what = parts.join("; ");
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![first.id, last.id];
    v.key = "gpu:gdfg_side".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(gdfg_side(&view(&[])).is_empty());
    }

    #[test]
    fn even_pacing_and_gaps_are_info() {
        let e = [ev(1, EventKind::GdfgPace, 1, [600, 700, 1_500, 2_500]), ev(2, EventKind::GdfgGaps, 125, [12, 3, 1, 4])];
        let v = gdfg_side(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("12 shown"), "{}", v[0].what);
        assert!(v[0].what.contains("the AMD engine's"), "{}", v[0].what);
    }

    #[test]
    fn uneven_pacing_warns() {
        let v = gdfg_side(&view(&[ev(1, EventKind::GdfgPace, 0, [600, 1_500, 4_000, 9_000])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("CMAC_GDFG_PACE=1"), "{:?}", v[0].next);
    }

    #[test]
    fn a_late_lane_and_refused_marks_warn() {
        let v = gdfg_side(&view(&[ev(1, EventKind::GdfgLane, 2, [100, 20, 4_000, 30_000])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("20 of 100"), "{}", v[0].title);
        let v = gdfg_side(&view(&[ev(1, EventKind::GdfgMarks, 0, [10, 10, 10, 30])]));
        assert_eq!(v[0].severity, Severity::Warning);
        let v = gdfg_side(&view(&[ev(1, EventKind::GdfgMarks, 0, [100, 50, 50, 0])]));
        assert_eq!(v[0].severity, Severity::Info);
    }
}
