//! Two runs side by side (2026-12-18): fps, lows, hitches, memory and
//! problem counts with their differences, both timelines on one scale, and
//! the verdicts of each. Replaces the hand comparisons of the old
//! scripts (`agg.py`).
//!
//! Lane fx-report (2026-12-22, design C12 B1): A is the baseline, and the
//! comparison is REFUSED when the two runs' scene conditions differ
//! ([`crate::detect::scene::differ`]: the draws a frame beyond ±10%, the game
//! clock's lock or hour, the card timing level, the RAM aim entered in one
//! only, the benchmark window, the fast cores' measured clock). Refused: the
//! first line says NOT COMPARABLE with every reason, each run's numbers are
//! still shown, and no difference, percent, better or worse is given (the
//! 62.4 against 54 fps "regression" of finding F17 was three such
//! conditions, read as build against build).

use super::html::{self, esc};
use super::json::{self, J};
use super::md::cell;
use super::{Cause, Report, clock, gb, utc};
use std::fmt::Write;

/// Which way is better for a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Better {
    Higher,
    Lower,
    /// Neither (a plain fact).
    None,
}

/// One compared number.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: &'static str,
    pub unit: &'static str,
    pub a: f64,
    pub b: f64,
    pub better: Better,
}

impl Row {
    pub fn delta(&self) -> f64 {
        self.b - self.a
    }

    /// The change in percent of A (`None` when A is 0).
    pub fn pct(&self) -> Option<f64> {
        (self.a.abs() > 1e-9).then(|| (self.b - self.a) / self.a.abs() * 100.0)
    }

    /// +1: B is better, -1: worse, 0: the same (within 1% and the value's
    /// rounding) or no direction.
    pub fn verdict(&self) -> i8 {
        let d = self.delta();
        let small = self.pct().is_none_or(|p| p.abs() < 1.0) && d.abs() < 0.05 || d == 0.0;
        if small {
            return 0;
        }
        match self.better {
            Better::Higher => d.signum() as i8,
            Better::Lower => -(d.signum() as i8),
            Better::None => 0,
        }
    }
}

/// Two reports compared.
pub struct Compare<'a> {
    pub a: &'a Report,
    pub b: &'a Report,
    pub rows: Vec<Row>,
    /// Whether B's scene conditions are the baseline A's; not: the
    /// differences are not judged.
    pub matched: crate::detect::scene::Match,
}

fn count(r: &Report, kind: &str) -> f64 {
    r.event_counts.iter().find(|e| e.0 == kind).map_or(0, |e| e.1) as f64
}

/// The rows of two reports.
pub fn rows(a: &Report, b: &Report) -> Vec<Row> {
    let row = |name, unit, f: &dyn Fn(&Report) -> f64, better| Row { name, unit, a: f(a), b: f(b), better };
    let mut v = vec![
        row("mean fps", "fps", &|r| r.summary.mean_fps, Better::Higher),
        row("1% low", "fps", &|r| r.summary.low1_fps, Better::Higher),
        row("0.1% low", "fps", &|r| r.summary.low01_fps, Better::Higher),
        row("median frame", "ms", &|r| r.summary.median_ms, Better::Lower),
        row("99th percentile frame", "ms", &|r| r.summary.p99_ms, Better::Lower),
        row("90th percentile frame", "ms", &|r| r.summary.feel.p90_ms, Better::Lower),
        row("best 5-s window", "fps", &|r| r.summary.feel.best5_fps, Better::Higher),
        row("worst 5-s window", "fps", &|r| r.summary.feel.worst5_fps, Better::Higher),
        row("frame-to-frame swing (mean)", "ms", &|r| r.summary.feel.jump_mean_ms, Better::Lower),
        row("frame-to-frame swing (p99)", "ms", &|r| r.summary.feel.jump_p99_ms, Better::Lower),
        row("longest frame", "ms", &|r| r.summary.longest_ms, Better::Lower),
        row("slower than 45 fps", "%", &|r| r.summary.slower_than_45_pct, Better::Lower),
        row("hitches", "", &|r| r.summary.hitches as f64, Better::Lower),
        row("hitches per minute", "/min", &|r| r.summary.hitches_per_min, Better::Lower),
        row("card mean", "ms", &|r| r.summary.card_mean_ms, Better::Lower),
        row("frames", "", &|r| r.summary.frames as f64, Better::None),
        row("length", "s", &|r| r.summary.seconds, Better::None),
        row("peak VRAM in use", "GB", &|r| gb(r.memory_peak.in_use), Better::Lower),
        row("lowest VRAM budget", "GB", &|r| gb(r.memory_peak.budget), Better::None),
        row("peak VRAM ours", "GB", &|r| gb(r.memory_peak.ours), Better::Lower),
        row("peak pool holes", "GB", &|r| gb(r.memory_peak.holes), Better::Lower),
        row("peak windows on the bus", "", &|r| r.memory_peak.on_bus as f64, Better::Lower),
        row("peak RAM", "GB", &|r| gb(r.memory_peak.ram), Better::Lower),
        row("textures with problems", "", &|r| r.texture_total as f64, Better::Lower),
        row("late finds", "", &|r| count(r, "late_find"), Better::Lower),
        row("re-uploads", "", &|r| count(r, "reupload"), Better::Lower),
        row("stand-ins begun", "", &|r| count(r, "stand_in_begin"), Better::Lower),
        row("verdicts", "", &|r| r.verdicts.len() as f64, Better::Lower),
    ];
    for c in Cause::ALL {
        let n = |r: &Report| r.hitches.iter().filter(|h| h.cause == c).count() as f64;
        if n(a) + n(b) > 0.0 {
            v.push(Row { name: c.label(), unit: "hitches", a: n(a), b: n(b), better: Better::Lower });
        }
    }
    v
}

impl<'a> Compare<'a> {
    pub fn new(a: &'a Report, b: &'a Report) -> Compare<'a> {
        Compare { a, b, rows: rows(a, b), matched: crate::detect::scene::differ(&a.scene, &b.scene) }
    }

    /// A row's verdict (+1: B better, -1: worse, 0: the same or no
    /// direction), or `None` when the comparison is refused.
    pub fn judged(&self, r: &Row) -> Option<i8> {
        self.matched.comparable().then(|| r.verdict())
    }

    /// The first line: comparable or not, with every reason.
    pub fn comparable_line(&self) -> String {
        self.matched.line()
    }

    /// 2026-12-27 (the next plan's risk-10): the two runs' drivers differ (both recorded). The
    /// numbers are still shown and judged; the line says a driver change alone can move them.
    pub fn drivers_differ(&self) -> bool {
        matches!((self.a.driver(), self.b.driver()), (Some(a), Some(b)) if a != b)
    }

    /// [`Self::drivers_differ`]'s line, if they do.
    pub fn drivers_line(&self) -> Option<String> {
        self.drivers_differ().then(|| {
            format!(
                "The card drivers differ: {} in A, {} in B (a driver change alone can move these numbers; fly the base again on B's driver)",
                self.a.driver_text(),
                self.b.driver_text()
            )
        })
    }

    /// Each run's scene, a line each.
    fn scenes(&self) -> [String; 2] {
        [self.a, self.b].map(|r| if r.scene.known() { r.scene.text() } else { "not recorded".to_owned() })
    }

    fn fmt(v: f64, unit: &str) -> String {
        let s = if unit == "GB" || v.fract() != 0.0 && v.abs() < 100.0 { format!("{v:.2}") } else { format!("{v:.0}") };
        if unit.is_empty() { s } else { format!("{s} {unit}") }
    }

    fn change(r: &Row) -> String {
        let d = r.delta();
        let pct = r.pct().map_or(String::new(), |p| format!(" ({p:+.1}%)"));
        format!("{}{}", if d >= 0.0 { format!("+{}", Self::fmt(d, "")) } else { Self::fmt(d, "") }, pct)
    }

    /// The page.
    pub fn html(&self) -> String {
        let (a, b) = (self.a, self.b);
        let mut o = String::with_capacity(256 << 10);
        html::head(&mut o, &format!("Black box comparison · {} vs {}", a.session, b.session));
        let _ = write!(o, "<header><h1>Black box comparison</h1>");
        for (tag, r) in [("A", a), ("B", b)] {
            let _ = write!(
                o,
                "<div class=\"sub\"><b>{tag}</b> <span class=\"mono\">{}</span> · build <span class=\"mono\">{}</span> · driver <span class=\"mono\">{}</span> · started {} · {} · {} frames · switches: <span class=\"mono\">{}</span></div>",
                esc(&r.session),
                esc(&r.build),
                esc(r.driver_text()),
                utc(r.started_unix_ms),
                clock(r.summary.seconds),
                r.summary.frames,
                esc(&if r.switches.is_empty() { "none".to_owned() } else { r.switches.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ") })
            );
        }
        let _ = write!(
            o,
            "<div class=\"{}\"><b>{}</b></div>",
            if self.matched.comparable() { "sub" } else { "down" },
            esc(&self.comparable_line())
        );
        for (tag, scene) in ["A", "B"].iter().zip(self.scenes()) {
            let _ = write!(o, "<div class=\"sub\"><b>{tag} scene:</b> {}</div>", esc(&scene));
        }
        if let Some(line) = self.drivers_line() {
            let _ = write!(o, "<div class=\"down\"><b>{}</b></div>", esc(&line));
        }
        // Switches that differ.
        let diff = switch_diff(a, b);
        if !diff.is_empty() {
            o.push_str("<h3>Switches that differ</h3><table><tr><th>switch</th><th>A</th><th>B</th></tr>");
            for (k, va, vb) in &diff {
                let _ = write!(o, "<tr><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td></tr>", esc(k), esc(va), esc(vb));
            }
            o.push_str("</table>");
        }
        o.push_str("</header><section><h2>Numbers</h2><table><tr><th></th><th class=\"n\">A</th><th class=\"n\">B</th><th class=\"n\">B − A</th><th></th></tr>");
        for r in &self.rows {
            let (class, word) = match self.judged(r) {
                Some(1) => ("up", "better"),
                Some(-1) => ("down", "worse"),
                Some(_) => ("sub", ""),
                None => ("sub", "not judged"),
            };
            let _ = write!(
                o,
                "<tr><th>{}</th><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n {class}\">{}</td><td class=\"{class}\">{word}</td></tr>",
                r.name,
                Self::fmt(r.a, r.unit),
                Self::fmt(r.b, r.unit),
                if self.matched.comparable() { Self::change(r) } else { "\u{2014}".to_owned() }
            );
        }
        o.push_str("</table></section>");
        // Both timelines on one scale.
        let y = html::timeline_y_max(a).max(html::timeline_y_max(b));
        for (tag, r) in [("A", a), ("B", b)] {
            let _ = write!(o, "<section><h2>{tag}: frame time <span class=\"sub mono\">{}</span></h2>", esc(&r.session));
            html::tiles(&mut o, r);
            html::timeline_svg(&mut o, r, Some(y), false);
            o.push_str("</section>");
        }
        // Each run's own A/B phases (`MUD_AB`; lane bb-ab).
        for (tag, r) in [("A", a), ("B", b)] {
            if let Some(ab) = &r.ab {
                let mut part = String::new();
                super::ab::html(&mut part, ab);
                o.push_str(&part.replacen("<h2>A/B", &format!("<h2>{tag}: A/B"), 1).replacen("id=\"ab\"", &format!("id=\"ab-{tag}\""), 1));
            }
        }
        // Verdicts of each.
        o.push_str("<section><h2>Verdicts</h2><table><tr><th>A</th><th>B</th></tr><tr><td>");
        for (i, r) in [a, b].iter().enumerate() {
            if i == 1 {
                o.push_str("</td><td>");
            }
            if r.verdicts.is_empty() {
                o.push_str("<span class=\"empty\">none</span>");
            }
            for v in &r.verdicts {
                let sev = v.severity.name();
                let _ = write!(o, "<div><span class=\"sev {sev}\">{}</span>{}</div>", sev.to_uppercase(), esc(&v.title));
            }
        }
        o.push_str("</td></tr></table></section>");
        html::foot(&mut o);
        o
    }

    /// The markdown table.
    pub fn md(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(
            o,
            "# Black box comparison\n\n- A: {} (build {}, driver {}, {})\n- B: {} (build {}, driver {}, {})\n",
            self.a.session,
            self.a.build,
            self.a.driver_text(),
            clock(self.a.summary.seconds),
            self.b.session,
            self.b.build,
            self.b.driver_text(),
            clock(self.b.summary.seconds)
        );
        let [sa, sb] = self.scenes();
        let _ = writeln!(o, "**{}**\n\n- A scene: {sa}\n- B scene: {sb}\n", self.comparable_line());
        if let Some(line) = self.drivers_line() {
            let _ = writeln!(o, "**{}**\n", cell(&line));
        }
        let diff = switch_diff(self.a, self.b);
        if !diff.is_empty() {
            let list: Vec<String> = diff.iter().map(|(k, a, b)| format!("{k}: {a} → {b}")).collect();
            let _ = writeln!(o, "Switches that differ: {}\n", cell(&list.join("; ")));
        }
        let _ = writeln!(o, "| | A | B | B − A | |\n|---|---|---|---|---|");
        for r in &self.rows {
            let word = match self.judged(r) {
                Some(1) => "better",
                Some(-1) => "worse",
                Some(_) => "",
                None => "not judged",
            };
            let change = if self.matched.comparable() { Self::change(r) } else { "\u{2014}".to_owned() };
            let _ = writeln!(o, "| {} | {} | {} | {change} | {word} |", r.name, Self::fmt(r.a, r.unit), Self::fmt(r.b, r.unit));
        }
        // Each run's own A/B phases (`MUD_AB`; lane bb-ab).
        for (tag, r) in [("A", self.a), ("B", self.b)] {
            if let Some(ab) = &r.ab {
                let _ = writeln!(o, "\n### {tag}: {}\n", r.session);
                o.push_str(&super::ab::md(ab).replacen("## A/B", "A/B", 1));
            }
        }
        o
    }

    /// The JSON form.
    pub fn json(&self) -> String {
        let side = |r: &Report| {
            J::obj([
                ("session", J::s(&r.session)),
                ("build", J::s(&r.build)),
                ("driver", r.driver().map_or(J::Null, J::s)),
                ("summary", json::summary(r)),
                ("scene", json::scene(&r.scene)),
                ("ab", r.ab.as_ref().map_or(J::Null, super::ab::json)),
            ])
        };
        J::obj([
            ("a", side(self.a)),
            ("b", side(self.b)),
            ("comparable", J::Bool(self.matched.comparable())),
            ("drivers_differ", J::Bool(self.drivers_differ())),
            ("not_comparable_because", J::A(self.matched.reasons.iter().map(J::s).collect())),
            ("not_checked", J::A(self.matched.unchecked.iter().map(J::s).collect())),
            (
                "switches_differ",
                J::A(switch_diff(self.a, self.b).into_iter().map(|(k, a, b)| J::obj([("switch", J::S(k)), ("a", J::S(a)), ("b", J::S(b))])).collect()),
            ),
            (
                "rows",
                J::A(self
                    .rows
                    .iter()
                    .map(|r| {
                        J::obj([
                            ("name", J::s(r.name)),
                            ("unit", J::s(r.unit)),
                            ("a", J::f(r.a)),
                            ("b", J::f(r.b)),
                            ("delta", if self.matched.comparable() { J::f(r.delta()) } else { J::Null }),
                            ("pct", r.pct().filter(|_| self.matched.comparable()).map_or(J::Null, J::f)),
                            ("b_is", J::s(match self.judged(r) {
                                Some(1) => "better",
                                Some(-1) => "worse",
                                Some(_) => "same",
                                None => "not judged",
                            })),
                        ])
                    })
                    .collect()),
            ),
        ])
        .pretty()
    }
}

/// Switches set differently in the two runs: (name, A's value, B's value; "-" = not set).
pub fn switch_diff(a: &Report, b: &Report) -> Vec<(String, String, String)> {
    let mut keys: Vec<&String> = a.switches.iter().chain(&b.switches).map(|s| &s.0).collect();
    keys.sort();
    keys.dedup();
    let get = |r: &Report, k: &str| r.switches.iter().find(|s| s.0 == k).map_or("-".to_owned(), |s| s.1.clone());
    keys.into_iter()
        .map(|k| (k.clone(), get(a, k), get(b, k)))
        .filter(|(_, x, y)| x != y)
        .collect()
}
