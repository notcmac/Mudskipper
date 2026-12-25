//! The learning plan's B3 and B4 (2026-12-23): the CMAC engine's self-tuning, as its shadow
//! checks (867 `tuning_check`, 878 `tuning_check_cost`), choices (862) and timing duels (879,
//! 880) recorded it. Two detectors with the ids the plan claimed
//! (`schema::reserved_detectors`):
//!
//! - [`tuning_exact`] (867): a choice made in this run without a proof (a problem: a picture
//!   risk; the CMAC engine's AMD default of `CMAC_TUNE_FORCE`, whose note says "(the AMD
//!   default)" and whose pictures the cut plan checked, on one info line of its own), the programs that differed or could not be checked, and the pixel programs' checks
//!   on their own line (plan §5b: the draw bit, [`payload::learning::AUX_DRAW`]), with the
//!   draws' refusals from the last 878.
//! - [`tuning_duels`] (879): the duels by result, the pixel programs' duels apart, an A/A check
//!   that said "faster" or missed 1% (the timing is not to be trusted on this PC; for a draw the
//!   stretch may hold earlier draws' tails, design-px §5), and the listing's pairs not taken on
//!   graphics binds (880).
//!
//! The events come only while the tuning's machinery is on (`CMAC_TUNE`; off on every card until
//! its gate, and on NVIDIA's until a tester turns it on): a run without it has no verdict here.
//!
//! [`payload::learning::AUX_DRAW`]: crate::payload::learning::AUX_DRAW

use super::{Severity, Verdict, View};
use crate::payload::learning::{
    self as ev, CHECK_VERDICTS, DUEL_RESULTS, TuningCheck, TuningCheckCost, TuningChoice, TuningDuel, TuningDuelDrops,
};
use crate::schema::{EventKind, EventRec};
use std::collections::BTreeMap;

/// An A/A check whose ratio is this far from 1 (×10,000) says the timing is off on this PC (the
/// duel's own rule, `cardzones::duel::AA_MAX_GAP`).
pub const AA_MOST_GAP_X1E4: u64 = 100;

/// The words of a 862 note whose forced variant is the CMAC engine's AMD default
/// (`cmac_gpu::tune::forced::DEFAULT_NOTE`).
pub const FORCED_BY_DEFAULT: &str = "(the AMD default)";

/// Whether a 862's note says its variant is `CMAC_TUNE_FORCE`'s AMD default.
fn forced_by_default(note: Option<&str>) -> bool {
    note.is_some_and(|n| n.contains("forced by CMAC_TUNE_FORCE") && n.contains(FORCED_BY_DEFAULT))
}

/// The last 867 of each (program, draw), by program.
fn last_checks<'a>(view: &View<'a>) -> BTreeMap<(bool, u64), (&'a EventRec, TuningCheck)> {
    let mut last = BTreeMap::new();
    for e in view.events_of(EventKind::TuningCheck) {
        let c = TuningCheck::of(e);
        last.insert((c.draw, c.program), (e, c));
    }
    last
}

/// The checks' lines (867, 878) and the choices without a proof (862).
pub fn tuning_exact(view: &View<'_>) -> Vec<Verdict> {
    let checks = last_checks(view);
    let mut out = Vec::new();
    let mut by_default: Vec<&EventRec> = Vec::new();
    // A choice decided in this run (not loaded from the file, not from a pack) needs this run's
    // proof of its program.
    for e in view.events_of(EventKind::TuningChoice) {
        let c = TuningChoice::of(e);
        if c.loaded || c.from_pack || c.knob == ev::knob::ORIGINAL {
            continue;
        }
        let draw = ev::is_draw(e.aux);
        let proved = checks.get(&(draw, c.program)).is_some_and(|(_, k)| k.verdict == 1);
        if proved {
            continue;
        }
        if forced_by_default(view.note(e.id)) {
            by_default.push(e);
            continue;
        }
        let kind = if draw { "pixel program" } else { "program" };
        let mut v = Verdict::new(Severity::Problem, format!("a tuned {kind} was chosen without a proof"));
        v.what = format!(
            "{kind} {:016x}: a {} variant was chosen in this run with no shadow check that proved it (event 867); its \
             pictures may differ from the game's own",
            c.program,
            ev::knob::NAMES.get(usize::from(c.knob)).copied().unwrap_or("other"),
        );
        v.cause = "a choice reached play without B3's 200 compares over 3 scenes and 2 runs".into();
        v.confidence = 0.7;
        v.frames = (u64::from(e.frame), u64::from(e.frame));
        v.us = (e.us, e.us);
        v.events.push(e.id);
        v.next.push("run again with CMAC_TUNE=0 and report the meta tune.* lines".into());
        v.key = format!("learning:tuning_exact:unproved:{:016x}", c.program);
        out.push(v);
    }
    if let (Some(first), Some(last)) = (by_default.first(), by_default.last()) {
        let mut v = Verdict::new(
            Severity::Info,
            format!("{} programs run as the AMD default's forced variants (CMAC_TUNE_FORCE unset)", by_default.len()),
        );
        let names: Vec<String> = by_default.iter().take(12).map(|e| format!("{:016x}", TuningChoice::of(e).program)).collect();
        v.what = format!(
            "forced in place of the program from the first frame, with no shadow check in this run: {}. The cut plan \
             checked them (RGA, Benchmark card time, fixed-exposure pictures the same within noise)",
            names.join(", ")
        );
        v.cause = "the CMAC engine's AMD default list of CMAC_TUNE_FORCE (2026-12-25)".into();
        v.confidence = 0.9;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.events.extend(by_default.iter().map(|e| e.id));
        v.next.push("set CMAC_TUNE_FORCE=0 to run every program as it is".into());
        v.key = "learning:tuning_exact:amd_default".into();
        out.push(v);
    }
    for draw in [false, true] {
        let mine: Vec<&(&EventRec, TuningCheck)> = checks.iter().filter(|((d, _), _)| *d == draw).map(|(_, x)| x).collect();
        if mine.is_empty() {
            continue;
        }
        let by = |code: u8| mine.iter().filter(|(_, c)| c.verdict == code).count();
        let (checking, proved, different, refused) = (by(0), by(1), by(2), by(3));
        let compares: u64 = mine.iter().map(|(_, c)| c.matched + c.differed).sum();
        let kind = if draw { "pixel programs (draws)" } else { "compute programs" };
        let indirect = mine.iter().filter(|(_, c)| c.indirect).count();
        let mut v = Verdict::new(
            if different > 0 { Severity::Warning } else { Severity::Info },
            format!("shadow checks, {kind}: {proved} proved, {different} different, {refused} not checkable, {checking} checking"),
        );
        let first_differing: Vec<String> =
            mine.iter().filter(|(_, c)| c.verdict == 2).take(4).map(|(_, c)| format!("{:016x}", c.program)).collect();
        let reasons: Vec<String> = mine
            .iter()
            .filter(|(_, c)| c.verdict == 3)
            .take(4)
            .map(|(e, c)| format!("{:016x} ({})", c.program, view.note(e.id).unwrap_or(CHECK_VERDICTS[3])))
            .collect();
        v.what = format!(
            "{} {kind} checked, {compares} compares{}{}{}. A difference keeps the original (the variant is never used).",
            mine.len(),
            if draw { format!(", {indirect} of them indirect draws") } else { String::new() },
            if first_differing.is_empty() { String::new() } else { format!("; different: {}", first_differing.join(", ")) },
            if reasons.is_empty() { String::new() } else { format!("; not checkable: {}", reasons.join(", ")) },
        );
        if draw {
            v.what.push_str(" Draw checks run only in \"Tune my PC\".");
        }
        v.cause = "B3's exactness check on real frames (V then O on the same saved outputs)".into();
        v.confidence = 0.9;
        for (e, _) in &mine {
            v.events.push(e.id);
        }
        v.key = format!("learning:tuning_exact:{}", if draw { "draws" } else { "compute" });
        out.push(v);
    }
    // The draws' refusals: the run's counts in its last 878.
    if let Some(e) = view.events_of(EventKind::TuningCheckCost).last() {
        let c = TuningCheckCost::of(e);
        let refusals = [
            ("multisampled targets", c.draw_msaa),
            ("a writable depth or stencil", c.draw_depth_write),
            ("an open query", c.draw_open_query),
            ("the depth twin's pass state", c.draw_twin_state),
            ("rectangles expanded on the processor", c.draw_expanded_rects),
            ("a pixel output among the arguments", c.draw_args_written),
            ("other forms", c.draw_other),
        ];
        let refused: u64 = refusals.iter().map(|r| r.1).sum();
        if c.draw_checks > 0 || refused > 0 {
            let named: Vec<String> = refusals.iter().filter(|r| r.1 > 0).map(|(w, n)| format!("{w} {n}")).collect();
            let mut v = Verdict::new(Severity::Info, format!("draw checks: {} run, {refused} refused", c.draw_checks));
            v.what = format!(
                "The pixel tuning's checks so far ({} MiB copied for all checks){}.",
                c.mib_copied,
                if named.is_empty() { String::new() } else { format!("; refused: {}", named.join(", ")) }
            );
            v.cause = "B3g refuses in v1 what it cannot compare exactly (plan §5b)".into();
            v.confidence = 0.9;
            v.events.push(e.id);
            v.frames = (u64::from(e.frame), u64::from(e.frame));
            v.key = "learning:tuning_exact:draw_refusals".into();
            out.push(v);
        }
    }
    out
}

/// The duels' lines (879, 880).
pub fn tuning_duels(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    for draw in [false, true] {
        let duels: Vec<(&EventRec, TuningDuel)> =
            view.events_of(EventKind::TuningDuel).map(|e| (e, TuningDuel::of(e))).filter(|(_, d)| d.draw == draw).collect();
        if duels.is_empty() {
            continue;
        }
        let kind = if draw { "pixel programs (draws)" } else { "compute programs" };
        let mut counts = [0usize; 16];
        for (_, d) in duels.iter().filter(|(_, d)| !d.aa) {
            counts[usize::from(d.result & 15)] += 1;
        }
        let said: Vec<String> = counts
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(r, n)| format!("{n} {}", DUEL_RESULTS.get(r).copied().unwrap_or("other")))
            .collect();
        let mut v = Verdict::new(Severity::Info, format!("timing duels, {kind}: {}", if said.is_empty() { "A/A only".into() } else { said.join(", ") }));
        v.what = format!(
            "{} duels and {} A/A checks of {kind}.{}",
            duels.iter().filter(|(_, d)| !d.aa).count(),
            duels.iter().filter(|(_, d)| d.aa).count(),
            if draw { " A draw's stretch may hold the tail of earlier draws; draw duels run only in \"Tune my PC\"." } else { "" }
        );
        v.cause = "B4's A B B A blocks of frames around the program under test".into();
        v.confidence = 0.8;
        v.events.extend(duels.iter().map(|(e, _)| e.id));
        v.key = format!("learning:tuning_duels:{}", if draw { "draws" } else { "compute" });
        out.push(v);
        // An A/A check that is not 1 within 1%, or said "faster": these timings are not to be trusted.
        for (e, d) in duels.iter().filter(|(_, d)| d.aa) {
            let gap = d.ratio_x1e4.abs_diff(10_000);
            if d.result != 0 && (d.ratio_x1e4 == 0 || gap <= AA_MOST_GAP_X1E4) {
                continue;
            }
            let mut w = Verdict::new(Severity::Warning, format!("an A/A check of a {} failed", if draw { "draw" } else { "dispatch" }));
            w.what = format!(
                "Program {:016x} against a copy of itself: {}, ratio {:.4} (at most 1% off is a pass). Real duels of this \
                 kind are refused for the run.",
                d.program,
                DUEL_RESULTS.get(usize::from(d.result)).copied().unwrap_or("other"),
                d.ratio_x1e4 as f64 / 1e4
            );
            w.cause = if draw {
                "the timestamps around a draw also time earlier draws' tails, or the card's clocks moved (design-px §5)".into()
            } else {
                "the timestamps' placement or the card's clocks on this PC".into()
            };
            w.confidence = 0.6;
            w.events.push(e.id);
            w.frames = (u64::from(e.frame), u64::from(e.frame));
            w.key = format!("learning:tuning_duels:aa:{:016x}", d.program);
            out.push(w);
        }
    }
    if let Some(e) = view.events_of(EventKind::TuningDuelDrops).filter(|e| TuningDuelDrops::of(e).binds_full > 0).last() {
        let d = TuningDuelDrops::of(e);
        let mut v = Verdict::new(Severity::Info, format!("the listing missed {} graphics binds", d.binds_full));
        v.what = "Pairs of timestamps not taken on graphics binds (a list's heap or the pool full): the pixel programs' \
                  times in the hot list are low by about that share."
            .into();
        v.cause = "more binds in a chosen list than its heap holds (B4g's listing mode)".into();
        v.confidence = 0.7;
        v.events.push(e.id);
        v.key = "learning:tuning_duels:binds_full".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, kind: EventKind, (aux, p): (u16, [u64; 4])) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(events: &[EventRec]) -> View<'_> {
        View { frames: &[], events, history: &[], source: Source::None, online: false }
    }

    fn check(id: u64, program: u64, verdict: u8, draw: bool) -> EventRec {
        let c = TuningCheck { verdict, program, draw, indirect: draw, matched: 200, ..Default::default() };
        rec(id, EventKind::TuningCheck, c.event())
    }

    #[test]
    fn nothing_without_the_tuning() {
        assert!(tuning_exact(&view(&[])).is_empty());
        assert!(tuning_duels(&view(&[])).is_empty());
    }

    #[test]
    fn draws_get_their_own_line_and_a_choice_without_a_proof_is_a_problem() {
        let e = [check(1, 7, 1, false), check(2, 8, 2, true), check(3, 9, 1, true)];
        let v = tuning_exact(&view(&e));
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v[0].title.contains("compute programs: 1 proved"), "{}", v[0].title);
        assert!(v[1].title.contains("pixel programs (draws): 1 proved, 1 different"), "{}", v[1].title);
        assert_eq!(v[1].severity, Severity::Warning);
        assert!(v[1].what.contains("2 of them indirect draws"), "{}", v[1].what);
        // A draw choice proved only as compute (another program's line) is no proof.
        let choice = TuningChoice { knob: ev::knob::OPT_SET, program: 9, ..Default::default() };
        let (aux, p) = choice.event();
        let unproved = rec(4, EventKind::TuningChoice, (aux, p));
        let v = tuning_exact(&view(&[check(1, 9, 1, false), unproved]));
        assert!(v.iter().all(|v| v.severity != Severity::Problem), "the draw bit is clear: compute's proof stands");
        let drawn = rec(4, EventKind::TuningChoice, (ev::with_draw(aux, true), p));
        let v = tuning_exact(&view(&[check(1, 9, 1, false), drawn]));
        assert!(v[0].severity == Severity::Problem && v[0].title.contains("pixel program"), "{v:?}");
        let v = tuning_exact(&view(&[check(1, 9, 1, true), drawn]));
        assert!(v.iter().all(|v| v.severity != Severity::Problem), "{v:?}");
        // A choice loaded from the file was proved in an earlier run.
        let loaded = TuningChoice { knob: ev::knob::OPT_SET, program: 9, loaded: true, ..Default::default() };
        assert!(tuning_exact(&view(&[rec(4, EventKind::TuningChoice, loaded.event())])).is_empty());
    }

    /// 2026-12-25 (the cut plan): only a forced variant's note that names the AMD default leaves
    /// the problem line; a forced entry a tester set, and a tuned choice, stay problems.
    #[test]
    fn the_amd_default_forced_variants_are_told_apart_by_their_note() {
        assert!(forced_by_default(Some("variant 00c0000000000000 forced by CMAC_TUNE_FORCE (the AMD default)")));
        assert!(!forced_by_default(Some("variant 00c0000000000000 forced by CMAC_TUNE_FORCE")));
        assert!(!forced_by_default(Some("chosen (the AMD default)")));
        assert!(!forced_by_default(None));
    }

    #[test]
    fn the_draw_refusals_are_named() {
        let c = TuningCheckCost { draw_checks: 12, draw_msaa: 2, draw_open_query: 1, mib_copied: 40, ..Default::default() };
        let v = tuning_exact(&view(&[rec(1, EventKind::TuningCheckCost, c.event())]));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("12 run, 3 refused"), "{}", v[0].title);
        assert!(v[0].what.contains("multisampled targets 2") && v[0].what.contains("an open query 1"), "{}", v[0].what);
        assert!(tuning_exact(&view(&[rec(1, EventKind::TuningCheckCost, TuningCheckCost::default().event())])).is_empty());
    }

    #[test]
    fn draw_duels_are_apart_and_a_failed_aa_warns() {
        let duel = |id: u64, draw: bool, result: u8, aa: bool, ratio: u64| {
            rec(id, EventKind::TuningDuel, TuningDuel { draw, result, aa, ratio_x1e4: ratio, program: id, ..Default::default() }.event())
        };
        let e = [duel(1, false, 0, false, 9_600), duel(2, true, 2, false, 9_990), duel(3, true, 2, true, 10_050), duel(4, true, 2, true, 10_300)];
        let v = tuning_duels(&view(&e));
        assert!(v[0].title.contains("compute programs: 1 faster"), "{}", v[0].title);
        assert!(v[1].title.contains("pixel programs (draws): 1 not faster"), "{}", v[1].title);
        let warned: Vec<&Verdict> = v.iter().filter(|v| v.severity == Severity::Warning).collect();
        assert_eq!(warned.len(), 1, "0.5% off passes, 3% fails: {v:?}");
        assert!(warned[0].title.contains("A/A check of a draw") && warned[0].key.ends_with("0000000000000004"));
        // An A/A that said "faster" fails whatever its ratio.
        assert!(tuning_duels(&view(&[duel(5, false, 0, true, 10_000)])).iter().any(|v| v.severity == Severity::Warning));
        let drops = TuningDuelDrops { binds_full: 30, draw: true, ..Default::default() };
        let v = tuning_duels(&view(&[rec(6, EventKind::TuningDuelDrops, drops.event())]));
        assert!(v.len() == 1 && v[0].title.contains("missed 30 graphics binds"), "{v:?}");
    }
}
