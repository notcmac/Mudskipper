//! The next plan's c11 (2026-12-27): the CMAC engine's compiler guard (`CMAC_COMPILER_GUARD`), from
//! its `pipeline_guard` events (991). A pipeline the driver's compiler hung or crashed on this run,
//! one left out at the start for an earlier run's hang or crash (`warm-bad.txt`), and the draws and
//! dispatches dropped for want of it, by pipeline and its programs.
//!
//! Why: in c11 the AMD driver's compiler hung on dk-2's form of 5a51, and every later start left 5a51
//! out (the stock form too, before the form tag) and dropped its dispatch each frame; the session
//! report named neither. A pass left out changes the picture, so the verdict says so up front.

use super::{Severity, Verdict, View};
use crate::schema::{
    EventKind, EventRec, PIPELINE_GUARD_CRASHED, PIPELINE_GUARD_DROPPED, PIPELINE_GUARD_HUNG, PIPELINE_GUARD_SKIPPED,
    PIPELINE_GUARD_SKIPPED_ANY, StrId,
};
use std::collections::BTreeMap;

/// One pipeline's events.
#[derive(Default)]
struct Row {
    programs: String,
    hung_s: u64,
    crashed: bool,
    skipped: bool,
    skipped_any: bool,
    dropped: u64,
}

/// One verdict over every pipeline the guard touched: a problem when the compiler hung or crashed
/// this run or a draw or dispatch was dropped, else a warning (left out, nothing asked for it yet).
pub fn pipeline_guard(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PipelineGuard).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Vec::new();
    };
    let mut rows: BTreeMap<u64, Row> = BTreeMap::new();
    for e in &events {
        let row = rows.entry(e.p[0]).or_default();
        if row.programs.is_empty() {
            row.programs = view.string(StrId(e.text)).map_or_else(
                || {
                    let named: Vec<String> = e.p[1..3].iter().filter(|h| **h != 0).map(|h| format!("{h:016x}")).collect();
                    format!("[{}]", named.join(", "))
                },
                str::to_owned,
            );
        }
        match e.aux {
            PIPELINE_GUARD_HUNG => row.hung_s = row.hung_s.max(e.p[3]),
            PIPELINE_GUARD_CRASHED => row.crashed = true,
            PIPELINE_GUARD_SKIPPED => row.skipped = true,
            PIPELINE_GUARD_SKIPPED_ANY => row.skipped_any = true,
            PIPELINE_GUARD_DROPPED => row.dropped = row.dropped.max(e.p[3]),
            _ => {}
        }
    }
    let hung = rows.values().filter(|r| r.hung_s != 0 || r.crashed).count();
    let left = rows.values().filter(|r| r.skipped || r.skipped_any || r.crashed).count();
    let dropped: u64 = rows.values().map(|r| r.dropped).sum();
    let any_form = rows.values().any(|r| r.skipped_any);
    let problem = hung != 0 || dropped != 0;
    let mut v = Verdict::new(
        if problem { Severity::Problem } else { Severity::Warning },
        format!(
            "compiler guard: {hung} pipelines hung or crashed the driver's compiler this run, {left} left out, {dropped} draws \
             and dispatches dropped"
        ),
    );
    let lines: Vec<String> = rows
        .iter()
        .map(|(key, r)| {
            let mut parts = Vec::new();
            if r.hung_s != 0 {
                parts.push(format!("hung the compiler {} s", r.hung_s));
            }
            if r.crashed {
                parts.push("crashed the compiler".to_owned());
            }
            if r.skipped {
                parts.push("left out (this form hung or crashed before)".to_owned());
            }
            if r.skipped_any {
                parts.push("left out in EVERY form (a warm-bad.txt line naming no form)".to_owned());
            }
            parts.push(format!("{} draws and dispatches dropped", r.dropped));
            format!("pipeline {key:016x}… {}: {}", r.programs, parts.join(", "))
        })
        .collect();
    v.what = format!("{}.", lines.join("; "));
    v.cause = if hung != 0 {
        "the driver's compiler hung or crashed on a pipeline's translated programs: the world waits for it, and the guard \
         leaves that form out from the next start"
            .into()
    } else {
        "warm-bad.txt names these pipelines from an earlier run's hang or crash: they are not made, so their passes are \
         missing from the picture and the card time"
            .into()
    };
    v.confidence = 0.95;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    if hung != 0 {
        v.next.push("drop the translator experiment that made this form (the stock form is still made)".into());
    }
    if any_form {
        v.next.push(
            "a warm-bad.txt line with no form= leaves out the stock form too: delete it (in the pipelines cache folder) to \
             have the pipeline made again"
                .into(),
        );
    }
    if left != 0 {
        v.next.push("judge this run's pictures and card time as missing these passes".into());
    }
    v.key = "picture:pipeline_guard".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    const KEY: u64 = 0x4539_ab0e_df09_3fa2;
    const PROGRAM: u64 = 0x5a51_983c_7d66_607b;

    fn rec(id: u64, aux: u16, count: u64) -> EventRec {
        EventRec {
            id,
            us: id * 1000,
            frame: id as u32,
            kind: EventKind::PipelineGuard as u16,
            aux,
            text: 0,
            p: [KEY, PROGRAM, 0, count],
            ..Default::default()
        }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        pipeline_guard(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn a_hang_this_run_is_a_problem_naming_the_program() {
        let v = view(&[rec(1, PIPELINE_GUARD_HUNG, 124)]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("1 pipelines hung or crashed"), "{}", v[0].title);
        assert!(v[0].what.contains("4539ab0edf093fa2"), "{}", v[0].what);
        assert!(v[0].what.contains("[5a51983c7d66607b]"), "{}", v[0].what);
        assert!(v[0].what.contains("hung the compiler 124 s"), "{}", v[0].what);
        assert_eq!(v[0].key, "picture:pipeline_guard");
    }

    #[test]
    fn a_skip_with_drops_counts_the_newest_total() {
        let v = view(&[rec(1, PIPELINE_GUARD_SKIPPED, 1), rec(2, PIPELINE_GUARD_DROPPED, 60), rec(3, PIPELINE_GUARD_DROPPED, 3600)]);
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("0 pipelines hung or crashed"), "{}", v[0].title);
        assert!(v[0].title.contains("1 left out, 3600 draws and dispatches dropped"), "{}", v[0].title);
        assert!(v[0].what.contains("left out (this form"), "{}", v[0].what);
        assert!(!v[0].next.iter().any(|n| n.contains("no form=")));
    }

    #[test]
    fn an_old_line_skip_says_every_form_and_how_to_undo_it() {
        let v = view(&[rec(1, PIPELINE_GUARD_SKIPPED_ANY, 1)]);
        assert_eq!(v[0].severity, Severity::Warning, "nothing dropped yet");
        assert!(v[0].what.contains("EVERY form"), "{}", v[0].what);
        assert!(v[0].next.iter().any(|n| n.contains("no form=")));
    }

    #[test]
    fn nothing_says_nothing() {
        assert!(view(&[]).is_empty());
    }
}
