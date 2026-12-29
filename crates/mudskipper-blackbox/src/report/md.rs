//! The report's short markdown summary (2026-12-18): what went wrong first,
//! then the numbers, for a chat or a bug report.

use super::{Report, TOP_HITCHES, clock, utc};
use std::fmt::Write;

/// Pipes and line breaks out of a table cell.
pub fn cell(s: &str) -> String {
    s.replace('|', "/").replace(['\r', '\n'], " ")
}

/// The short summary.
pub fn summary(r: &Report) -> String {
    let mut o = String::new();
    let s = &r.summary;
    let _ = writeln!(o, "# Black box report: {}\n", r.session);
    let _ = writeln!(
        o,
        "Build `{}` · started {} · {} recorded · {} frames{}\n",
        r.build,
        utc(r.started_unix_ms),
        clock(s.seconds),
        s.frames,
        if s.loading_frames > 0 { format!(" (+{} loading)", s.loading_frames) } else { String::new() }
    );
    // (2026-12-27, the next plan's risk-10: the driver stamped on the verdicts below; the engine's
    // header names the card `gpu`, which this line did not read.)
    match (r.card(), r.driver()) {
        (Some(card), Some(driver)) => {
            let _ = writeln!(o, "Card: {card} · driver {driver}\n");
        }
        (Some(card), None) => {
            let _ = writeln!(o, "Card: {card}\n");
        }
        (None, Some(driver)) => {
            let _ = writeln!(o, "Driver: {driver}\n");
        }
        (None, None) => {}
    }
    // (The run's conditions; lane m-report, 2026-12-22.)
    if let Some(c) = &r.conditions {
        let _ = writeln!(o, "Conditions: {}\n", c.text());
    }
    // (The run's scene; lane fx-report, 2026-12-22.)
    if r.scene.known() {
        let _ = writeln!(o, "Scene: {}\n", r.scene.text());
    }
    for h in &r.health {
        let _ = writeln!(o, "> Recording: {h}");
    }
    if !r.health.is_empty() {
        o.push('\n');
    }
    let _ = writeln!(o, "## Verdicts\n");
    if r.verdicts.is_empty() {
        let _ = writeln!(o, "No detector found a problem.\n");
    } else {
        // (The first ten in full, the rest one line each; 2026-12-18.)
        let top = crate::detect::rank::TOP;
        for v in r.verdicts.iter().take(top) {
            let _ = writeln!(
                o,
                "- **{}** {} (frames {}-{}){}",
                v.severity.name().to_uppercase(),
                cell(&v.title),
                v.frames.0,
                v.frames.1,
                if v.cause.is_empty() { String::new() } else { format!(" — likely: {} ({:.0}%)", cell(&v.cause), v.confidence * 100.0) }
            );
            if let Some(n) = v.next.first() {
                let _ = writeln!(o, "  - next: {}", cell(n));
            }
        }
        if r.verdicts.len() > top {
            let _ = writeln!(o, "\n<details><summary>{} more verdicts</summary>\n", r.verdicts.len() - top);
            for v in r.verdicts.iter().skip(top) {
                let _ = writeln!(o, "- {} {} (frames {}-{})", v.severity.name(), cell(&v.title), v.frames.0, v.frames.1);
            }
            let _ = writeln!(o, "\n</details>");
        }
        o.push('\n');
    }
    mudvision(&mut o, r);
    let _ = writeln!(o, "## Frames\n");
    let _ = writeln!(o, "| mean fps | 1% low | 0.1% low | median ms | longest ms | hitches | per min | card ms | slower than 45 fps |");
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|");
    let _ = writeln!(
        o,
        "| {:.1} | {:.1} | {:.1} | {:.1} | {:.1} (frame {}) | {} | {:.1} | {:.1} | {:.1}% |\n",
        s.mean_fps, s.low1_fps, s.low01_fps, s.median_ms, s.longest_ms, s.longest_frame, s.hitches, s.hitches_per_min, s.card_mean_ms, s.slower_than_45_pct
    );
    // (The user's numbers every run; lane v154-lows.)
    let _ = writeln!(o, "{}\n", s.user_numbers());
    // (Plan item M-1: the best and worst 5-s windows, p90 and p99, the
    // frame-to-frame swing; lane m-report.)
    let f = &s.feel;
    let _ = writeln!(o, "| best 5-s fps | worst 5-s fps | p90 ms | p99 ms | swing mean ms | swing p99 ms |");
    let _ = writeln!(o, "|---|---|---|---|---|---|");
    let _ = writeln!(
        o,
        "| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} |\n",
        super::feel::window_text(f.best5_fps, f.best5_frame),
        super::feel::window_text(f.worst5_fps, f.worst5_frame),
        f.p90_ms,
        s.p99_ms,
        f.jump_mean_ms,
        f.jump_p99_ms
    );
    if s.menu_frames > 0 {
        let _ = writeln!(o, "{}.\n", s.menu_text());
    }
    // (The game's own frames only; 2026-12-18.)
    let _ = writeln!(
        o,
        "Game frames only: {} loading / UI-only frames left out{}.\n",
        s.loading_frames,
        if s.presented_fps > 0.0 { format!("; presented {:.1} fps with frame generation's frames", s.presented_fps) } else { String::new() }
    );
    // (The lows by class; design D04.)
    lows_md(&mut o, &r.lows);
    let causes = r.hitch_causes();
    if !causes.is_empty() {
        let list: Vec<String> = causes.iter().map(|(c, n)| format!("{} {n}", c.label())).collect();
        let _ = writeln!(o, "Hitch causes: {}\n", list.join(", "));
        let _ = writeln!(o, "| frame | time | ms | usual ms | cause | sure |");
        let _ = writeln!(o, "|---|---|---|---|---|---|");
        for h in r.top_hitches(TOP_HITCHES) {
            let _ = writeln!(
                o,
                "| {} | {} | {:.1} | {:.1} | {} | {:.0}% |",
                h.frame,
                clock(h.us as f64 / 1e6),
                h.frame_us as f64 / 1000.0,
                h.baseline_us as f64 / 1000.0,
                h.cause.label(),
                h.confidence * 100.0
            );
        }
        o.push('\n');
    }
    if let Some(b) = &r.bench {
        o.push_str(&super::bench::md(b));
    }
    if let Some(rt) = &r.route {
        o.push_str(&super::route::md(rt));
    }
    if let Some(ab) = &r.ab {
        o.push_str(&super::ab::md(ab));
    }
    let m = &r.memory_peak;
    if m.in_use > 0 || m.ram > 0 || m.ram_cl > 0 {
        let _ = writeln!(o, "## Memory (peaks)\n");
        let _ = writeln!(o, "{}\n", r.memory_text());
    }
    targets(&mut o, r);
    if !r.textures.is_empty() {
        let _ = writeln!(o, "## Texture problems ({} slot/address pairs with texture events, worst 5)\n", r.texture_total);
        for t in r.textures.iter().take(5) {
            let _ = writeln!(
                o,
                "- slot {} @ {:#x}: half-written {}, late finds {}, marked {}, re-uploads {}, shown other {}, stand-ins {} (frames {}-{})",
                t.slot, t.address, t.settled_differ, t.late_finds, t.marked_finds, t.reuploads, t.shown_other, t.stand_ins, t.first_frame, t.last_frame
            );
        }
        o.push('\n');
    }
    if !r.marks.is_empty() {
        let _ = writeln!(o, "## Marks\n");
        for m in &r.marks {
            let _ = writeln!(o, "- mark {} at frame {} ({}): {}", m.n, m.frame, clock(m.us as f64 / 1e6), cell(&m.label));
        }
        o.push('\n');
    }
    o.push_str(&r.window_census_md);
    o.push_str(&crate::detect::worst::section_md(&r.worst_frames));
    o.push_str(&r.draw_tables_md);
    if !r.switches.is_empty() {
        let list: Vec<String> = r.switches.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let _ = writeln!(o, "Switches: `{}`", list.join(" "));
    }
    if !r.no_source.is_empty() {
        let _ = writeln!(o, "\nNo source yet (always 0): `{}`", r.no_source.join("`, `"));
    }
    o
}

/// The Mud-Vision group (2026-12-29): every verdict of its detectors (`detect::mudvision`), worst
/// first, with what it counted. Nothing when it recorded nothing (off, or any card but AMD).
pub fn mudvision(o: &mut String, r: &Report) {
    let mine: Vec<&crate::detect::Verdict> = r.verdicts.iter().filter(|v| v.detector.starts_with("mudvision_")).collect();
    if mine.is_empty() {
        return;
    }
    let _ = writeln!(o, "## Mud-Vision\n");
    for v in mine {
        let _ = writeln!(o, "- **{}** {}: {}", v.severity.name().to_uppercase(), v.detector, cell(&v.title));
        if !v.what.is_empty() {
            let _ = writeln!(o, "  - {}", cell(&v.what));
        }
        if let Some(n) = v.next.first().filter(|_| v.severity > crate::detect::Severity::Info) {
            let _ = writeln!(o, "  - next: {}", cell(n));
        }
    }
    o.push('\n');
}

/// The targets table (2026-12-18).
pub fn targets(o: &mut String, r: &Report) {
    if r.targets.is_empty() {
        return;
    }
    let _ = writeln!(o, "## Targets\n");
    let _ = writeln!(o, "| target | goal | measured | result |");
    let _ = writeln!(o, "|---|---|---|---|");
    for t in &r.targets {
        let _ = writeln!(o, "| {} | {} | {} | {} |", cell(&t.name), t.target, t.measured, t.verdict());
    }
    o.push('\n');
}

/// The lows toolkit's table (design D04), as in the page.
pub fn lows_md(o: &mut String, l: &crate::detect::slow::Lows) {
    use crate::detect::slow::{SAMPLE_EVERY, SLOW_MS};
    if l.counted == 0 {
        return;
    }
    let _ = writeln!(o, "## Lows by class (55 fps target)\n");
    let _ = writeln!(
        o,
        "{:.2}% of frames over 18.2 ms ({}), {:.2}% over 20.0 ms ({}), {} of 50 ms or more; 1% low {:.1} fps ({:.1} fps mean-of-slowest), 0.1% low {:.1} fps; labelled {} ({} sampled 1 in {SAMPLE_EVERY})\n",
        l.over_18_2_pct(),
        l.over_18_2,
        l.over_20_pct(),
        l.over_20,
        l.over_50,
        l.low1_fps(),
        l.low1_mean_fps,
        l.low01_fps(),
        l.labelled,
        l.sampled
    );
    if l.rows.is_empty() {
        return;
    }
    let total = l.over_ms_total();
    let pct = |n: u32, of: u32| if of == 0 { 0.0 } else { n as f64 * 100.0 / of as f64 };
    let _ = writeln!(o, "| class | est. frames over {SLOW_MS} | est. ms over budget | share | in 1% low | in 0.1% low | worst frames | step |");
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|");
    for r in &l.rows {
        let _ = writeln!(
            o,
            "| {} | {:.0} | {:.0} | {:.0}% | {} ({:.0}%) | {} ({:.0}%) | {} | {:.0}% |",
            r.class.title(),
            r.frames_est,
            r.over_ms_est,
            if total > 0.0 { r.over_ms_est * 100.0 / total } else { 0.0 },
            r.low1,
            pct(r.low1, l.low1_n),
            r.low01,
            pct(r.low01, l.low01_n),
            r.worst.iter().take(4).map(|f| f.to_string()).collect::<Vec<_>>().join(", "),
            pct(r.step, r.labels)
        );
    }
    o.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Severity, Verdict};

    fn verdict(detector: &'static str, severity: Severity, title: &str, what: &str, next: &str) -> Verdict {
        let mut v = Verdict::new(severity, title);
        v.detector = detector;
        v.what = what.into();
        v.next.push(next.into());
        v
    }

    /// The Mud-Vision group (2026-12-29): only its detectors' verdicts, with what they counted;
    /// nothing at all when none ran.
    #[test]
    fn mudvision_group() {
        let mut r = Report::default();
        r.verdicts.push(verdict("hitch_cause", Severity::Warning, "a hitch", "frame 9", "x"));
        let mut o = String::new();
        mudvision(&mut o, &r);
        assert!(o.is_empty());
        r.verdicts.push(verdict("mudvision_guard", Severity::Problem, "hang guard fired", "1 timeout", "CMAC_AMD_MUDVISION=0"));
        r.verdicts.push(verdict("mudvision_state", Severity::Info, "state | ok", "on", "not shown"));
        let m = summary(&r);
        let at = m.find("## Mud-Vision").expect(&m);
        let group = &m[at..m.find("## Frames").unwrap()];
        assert!(group.contains("**PROBLEM** mudvision_guard: hang guard fired"), "{group}");
        assert!(group.contains("next: CMAC_AMD_MUDVISION=0"), "{group}");
        assert!(group.contains("state / ok") && !group.contains("not shown"), "{group}");
        assert!(!group.contains("a hitch"), "{group}");
    }
}
