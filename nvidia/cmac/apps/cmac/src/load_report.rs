//! 2026-12-27 (the next plan's lows-4, with risk-10's driver stamp). The load line of an overhaul
//! pass: the translate wall time of a save, and the ISA bytes and RGA compile seconds of the base's
//! ten largest ISA programs, kept as a report per pass so the harness can judge a pass against the
//! base's report.
//!
//! A report is lines of tab-separated fields; `#` starts a comment:
//!
//! ```text
//! # cmac load report 1
//! driver       <card>, driver <version>
//! translate_s  <seconds>
//! containers   <n>
//! workers      <n>
//! flags        host <form|none> save <0|1> pipelines <0|1> validate <0|1> list <0|1>
//! program     <hash>  <ISA bytes>  <RGA compile seconds>
//! ```
//!
//! `cmac translate --load-report FILE` writes all but the `program` rows (the driver from the same
//! words as the black box header's `gpu` and `driver`); an RGA runner adds a `program` row per
//! program it compiled. `cmac load-compare BASE PASS` gives the verdict ([`judge`]): a pass is kept
//! only if translate grows at most 1.1x and the base's top-10 ISA programs' RGA seconds at most 1.1x;
//! any one program over 3x is the hard stop (the plan's R7 and stop rule 3); two reports from
//! different drivers are not judged (risk-10: after a driver update the base is run again), nor two
//! whose `containers`, `workers` or `flags` differ (exit 3 both).
//!
//! Open (risk-10's other half, [estimate] not done here): the RGA gate's own verdicts (VGPR,
//! scratch, spills) carry no driver stamp yet; the RGA runner should write `driver_stamp()` with
//! each verdict and re-run the gate on kept programs after a driver change.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

/// The report's first line.
const HEAD: &str = "# cmac load report 1";
/// The programs whose RGA time is summed: the base's ten largest by ISA bytes.
pub const TOP: usize = 10;
/// A pass's translate wall time and top-10 RGA seconds may grow to this, and no more.
pub const MOST_GROWTH: f64 = 1.10;
/// Any one program's RGA seconds over this times the base's: stop that form for all programs.
pub const HARD_STOP: f64 = 3.0;

/// One program's row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Program {
    pub isa_bytes: u64,
    pub rga_s: f64,
}

/// A parsed report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub driver: String,
    pub translate_s: f64,
    /// The `containers`, `workers` and `flags` lines (2026-12-27 review): two reports judged
    /// against each other must agree on them ([`Outcome::NotComparable`]); `None` where a line
    /// is missing.
    pub containers: Option<u64>,
    pub workers: Option<u64>,
    pub flags: Option<String>,
    pub programs: BTreeMap<String, Program>,
}

/// The verdict on a pass.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Keep,
    /// The reasons, each a few words.
    NotKept(Vec<String>),
    /// The program and its growth.
    HardStop(String, f64),
    /// The base and the pass ran on different drivers: run the base again on the pass's.
    ReRun,
    /// The base and the pass were not translated alike (containers, workers or the command.s
    /// flags differ): not judged; run the base again as the pass ran. The reasons, each a few words.
    NotComparable(Vec<String>),
}

impl Outcome {
    /// The command.s exit code: 0 keep, 1 not kept, 2 hard stop, 3 re-run (another driver, or
    /// reports not made alike).
    pub fn code(&self) -> i32 {
        match self {
            Outcome::Keep => 0,
            Outcome::NotKept(_) => 1,
            Outcome::HardStop(..) => 2,
            Outcome::ReRun | Outcome::NotComparable(_) => 3,
        }
    }
}

/// The numbers [`judge`] read and its outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub outcome: Outcome,
    pub translate: (f64, f64),
    /// Top-10 RGA seconds, base and pass.
    pub top_rga: (f64, f64),
    /// Top-10 ISA bytes, base and pass.
    pub top_isa: (u64, u64),
    /// The program whose RGA seconds grew most (of those in both), and by how much.
    pub worst: Option<(String, f64)>,
    pub drivers: (String, String),
}

/// `pass / base`, with nothing from nothing 1 and something from nothing unbounded.
fn ratio(base: f64, pass: f64) -> f64 {
    if base > 0.0 {
        pass / base
    } else if pass > 0.0 {
        f64::INFINITY
    } else {
        1.0
    }
}

/// Reads a report.
pub fn parse(text: &str) -> Result<Report, String> {
    let mut r = Report::default();
    let mut translate = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').map(str::trim).collect();
        let bad = |what: &str| format!("line {}: {what}: {line}", n + 1);
        let num = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
        match f.as_slice() {
            ["driver", d] => r.driver = (*d).to_owned(),
            ["translate_s", s] => {
                r.translate_s = num(s).ok_or_else(|| bad("not a number of seconds"))?;
                translate = true;
            }
            ["containers", n] => r.containers = Some(n.parse().map_err(|_| bad("containers not a whole number"))?),
            ["workers", n] => r.workers = Some(n.parse().map_err(|_| bad("workers not a whole number"))?),
            ["flags", words] => r.flags = Some((*words).to_owned()),
            ["program", hash, isa, rga] => {
                let isa = isa
                    .parse::<u64>()
                    .map_err(|_| bad("ISA bytes not a whole number"))?;
                let rga_s = num(rga).ok_or_else(|| bad("RGA seconds not a number"))?;
                if r.programs
                    .insert(
                        (*hash).to_owned(),
                        Program {
                            isa_bytes: isa,
                            rga_s,
                        },
                    )
                    .is_some()
                {
                    return Err(bad("a program twice"));
                }
            }
            _ => return Err(bad("not a report line")),
        }
    }
    if !translate {
        return Err("no translate_s line".to_owned());
    }
    if r.driver.is_empty() {
        return Err("no driver line".to_owned());
    }
    Ok(r)
}

/// The base's [`TOP`] largest ISA programs (ties by hash).
pub fn top(base: &Report) -> Vec<&str> {
    let mut v: Vec<(&str, u64)> = base
        .programs
        .iter()
        .map(|(h, p)| (h.as_str(), p.isa_bytes))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v.into_iter().take(TOP).map(|(h, _)| h).collect()
}

/// What `base` and `pass` were not made alike in: their `containers`, `workers` and `flags` lines
/// (2026-12-27 review: another input, `--jobs`, `--host`, `--save`, `--pipelines` or `--validate`
/// changes the translate time by itself). Pure.
pub fn unlike(base: &Report, pass: &Report) -> Vec<String> {
    let mut v = Vec::new();
    let show = |o: &Option<u64>| o.map_or("none".to_owned(), |n| n.to_string());
    if base.containers != pass.containers {
        v.push(format!("containers {} -> {}", show(&base.containers), show(&pass.containers)));
    }
    if base.workers != pass.workers {
        v.push(format!("workers {} -> {}", show(&base.workers), show(&pass.workers)));
    }
    if base.flags != pass.flags {
        let show = |o: &Option<String>| o.clone().unwrap_or_else(|| "none".to_owned());
        v.push(format!("flags {} -> {}", show(&base.flags), show(&pass.flags)));
    }
    v
}

/// The verdict on `pass` against `base`. A driver change wins over everything (nothing is
/// judged), then reports not made alike ([`unlike`]), then a hard stop, then the not-kept reasons.
pub fn judge(base: &Report, pass: &Report) -> Verdict {
    let top = top(base);
    let mut reasons = Vec::new();
    let missing: Vec<&str> = top
        .iter()
        .copied()
        .filter(|h| !pass.programs.contains_key(*h))
        .collect();
    if !missing.is_empty() {
        reasons.push(format!(
            "top-10 programs without a pass row: {}",
            missing.join(", ")
        ));
    }
    if top.is_empty() {
        reasons.push("the base has no program row".to_owned());
    }
    let sum = |r: &Report, f: &dyn Fn(&Program) -> f64| {
        top.iter()
            .filter_map(|h| r.programs.get(*h))
            .map(f)
            .sum::<f64>()
    };
    let top_rga = (sum(base, &|p| p.rga_s), sum(pass, &|p| p.rga_s));
    let top_isa = (
        sum(base, &|p| p.isa_bytes as f64) as u64,
        sum(pass, &|p| p.isa_bytes as f64) as u64,
    );
    let t = ratio(base.translate_s, pass.translate_s);
    if t > MOST_GROWTH {
        reasons.push(format!("translate x{t:.3} (over x{MOST_GROWTH})"));
    }
    let g = ratio(top_rga.0, top_rga.1);
    if missing.is_empty() && g > MOST_GROWTH {
        reasons.push(format!("top-10 RGA x{g:.3} (over x{MOST_GROWTH})"));
    }
    let worst = base
        .programs
        .iter()
        .filter_map(|(h, b)| {
            pass.programs
                .get(h)
                .map(|p| (h.clone(), ratio(b.rga_s, p.rga_s)))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
    let unlike = unlike(base, pass);
    let outcome = if base.driver != pass.driver {
        Outcome::ReRun
    } else if !unlike.is_empty() {
        Outcome::NotComparable(unlike)
    } else if let Some((h, r)) = worst.as_ref().filter(|w| w.1 > HARD_STOP) {
        Outcome::HardStop(h.clone(), *r)
    } else if reasons.is_empty() {
        Outcome::Keep
    } else {
        Outcome::NotKept(reasons)
    };
    Verdict {
        outcome,
        translate: (base.translate_s, pass.translate_s),
        top_rga,
        top_isa,
        worst,
        drivers: (base.driver.clone(), pass.driver.clone()),
    }
}

/// The verdict as one line.
pub fn line(v: &Verdict) -> String {
    let word = match &v.outcome {
        Outcome::Keep => "keep".to_owned(),
        Outcome::NotKept(r) => format!("not kept ({})", r.join("; ")),
        Outcome::HardStop(h, r) => {
            format!("HARD STOP ({h} x{r:.2} RGA seconds, over x{HARD_STOP})")
        }
        Outcome::ReRun => {
            "not judged: the drivers differ, run the base again on the pass's driver".to_owned()
        }
        Outcome::NotComparable(r) => format!("not judged: not made alike ({}), run the base again as the pass ran", r.join("; ")),
    };
    let driver = if v.drivers.0 == v.drivers.1 {
        format!("driver {}", v.drivers.0)
    } else {
        format!("drivers base {}, pass {}", v.drivers.0, v.drivers.1)
    };
    format!(
        "load pass    {word}: translate x{:.3} ({:.2} -> {:.2} s), top-10 RGA x{:.3} ({:.2} -> {:.2} s), top-10 ISA {} -> {} \
         bytes, worst program {}; {driver}",
        ratio(v.translate.0, v.translate.1),
        v.translate.0,
        v.translate.1,
        ratio(v.top_rga.0, v.top_rga.1),
        v.top_rga.0,
        v.top_rga.1,
        v.top_isa.0,
        v.top_isa.1,
        v.worst
            .as_ref()
            .map_or("none".to_owned(), |(h, r)| format!("{h} x{r:.2}")),
    )
}

/// The start of a report: every line but the `program` rows.
pub fn header(driver: &str, translate: Duration, containers: usize, workers: usize, flags: &str) -> String {
    format!(
        "{HEAD}\ndriver\t{}\ntranslate_s\t{:.3}\ncontainers\t{containers}\nworkers\t{workers}\nflags\t{}\n",
        driver.replace(['\t', '\r', '\n'], " "),
        translate.as_secs_f64(),
        flags.replace(['\t', '\r', '\n'], " ")
    )
}

/// The `flags` line's words (2026-12-27 review): the command's options that change the translate
/// time by themselves. Pure.
pub fn flags_words(host: Option<&str>, save: bool, pipelines: bool, validate: bool, list: bool) -> String {
    format!(
        "host {} save {} pipelines {} validate {} list {}",
        host.unwrap_or("none"),
        u8::from(save),
        u8::from(pipelines),
        u8::from(validate),
        u8::from(list)
    )
}

/// After `cmac translate`: the load line, and with `--load-report` the report's start in `path`.
pub fn after_translate(
    took: Duration,
    containers: usize,
    workers: usize,
    flags: &str,
    path: Option<&Path>,
) -> Result<()> {
    let driver = cmac_gpu::blackbox::driver_stamp();
    println!(
        "load time    translate {:.2} s wall, {containers} containers, {workers} workers, {flags}; {driver}",
        took.as_secs_f64()
    );
    if let Some(path) = path {
        std::fs::write(path, header(&driver, took, containers, workers, flags))
            .with_context(|| format!("--load-report {}", path.display()))?;
        println!(
            "load report  {} (an RGA runner adds a program row per program)",
            path.display()
        );
    }
    Ok(())
}

/// `cmac load-compare BASE PASS`: the line, and the exit code ([`Outcome::code`]).
pub fn compare_files(base: &Path, pass: &Path) -> Result<i32> {
    let read = |p: &Path| -> Result<Report> {
        let text = std::fs::read_to_string(p).with_context(|| p.display().to_string())?;
        parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))
    };
    let v = judge(&read(base)?, &read(pass)?);
    println!("{}", line(&v));
    Ok(v.outcome.code())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(driver: &str, translate_s: f64, programs: &[(&str, u64, f64)]) -> Report {
        Report {
            driver: driver.to_owned(),
            translate_s,
            containers: Some(19_062),
            workers: Some(24),
            flags: Some(flags_words(Some("nvidia"), true, false, false, false)),
            programs: programs
                .iter()
                .map(|&(h, isa_bytes, rga_s)| (h.to_owned(), Program { isa_bytes, rga_s }))
                .collect(),
        }
    }

    /// Twelve programs: `p00` the largest ISA, `p11` the smallest, each 10 s.
    fn base() -> Report {
        let rows: Vec<(String, u64, f64)> = (0..12)
            .map(|i| (format!("p{i:02}"), 1000 - i * 10, 10.0))
            .collect();
        let rows: Vec<(&str, u64, f64)> =
            rows.iter().map(|(h, b, s)| (h.as_str(), *b, *s)).collect();
        report("Card, driver 1", 600.0, &rows)
    }

    fn with(r: &Report, f: impl FnOnce(&mut Report)) -> Report {
        let mut r = r.clone();
        f(&mut r);
        r
    }

    #[test]
    fn a_header_and_program_rows_read_back() {
        let mut text = header(
            "Card\tX, driver 32.0",
            Duration::from_millis(12_345),
            19_062,
            4,
            &flags_words(Some("amd-rdna3"), true, false, false, false),
        );
        text.push_str("program\t39f0\t3344\t70.5\nprogram\t8cb2\t2000\t9.25\n");
        let r = parse(&text).unwrap();
        assert_eq!(r.driver, "Card X, driver 32.0");
        assert_eq!(r.translate_s, 12.345);
        assert_eq!(r.containers, Some(19_062));
        assert_eq!(r.workers, Some(4));
        assert_eq!(r.flags.as_deref(), Some("host amd-rdna3 save 1 pipelines 0 validate 0 list 0"));
        assert_eq!(r.programs.len(), 2);
        assert_eq!(
            r.programs["39f0"],
            Program {
                isa_bytes: 3344,
                rga_s: 70.5
            }
        );
        assert!(text.starts_with(HEAD));
    }

    #[test]
    fn a_bad_report_is_refused() {
        assert!(parse("driver\tx\n").is_err(), "no translate_s");
        assert!(parse("translate_s\t1\n").is_err(), "no driver");
        assert!(parse("driver\tx\ntranslate_s\tsoon\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t-1\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t1\nprogram\ta\t1.5\t2\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t1\nprogram\ta\t1\t2\nprogram\ta\t1\t2\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t1\nwhat\t1\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t1\nworkers\tmany\n").is_err());
        assert!(parse("driver\tx\ntranslate_s\t1\ncontainers\t-3\n").is_err());
        assert!(parse("# note\n\ndriver\tx\r\ntranslate_s\t1\r\n").is_ok());
    }

    #[test]
    fn the_top_ten_are_the_base_largest_isa_programs() {
        let b = base();
        let t = top(&b);
        assert_eq!(t.len(), TOP);
        assert_eq!(t[0], "p00");
        assert!(!t.contains(&"p10") && !t.contains(&"p11"));
        let tie = report("d", 1.0, &[("b", 5, 1.0), ("a", 5, 1.0)]);
        assert_eq!(top(&tie), ["a", "b"]);
    }

    #[test]
    fn the_same_numbers_are_kept() {
        let v = judge(&base(), &base());
        assert_eq!(v.outcome, Outcome::Keep);
        assert_eq!(v.outcome.code(), 0);
        assert_eq!(v.top_rga, (100.0, 100.0));
        assert_eq!(v.top_isa.0, v.top_isa.1);
    }

    #[test]
    fn translate_may_grow_ten_percent_and_no_more() {
        assert_eq!(
            judge(&base(), &with(&base(), |r| r.translate_s = 660.0)).outcome,
            Outcome::Keep
        );
        let v = judge(&base(), &with(&base(), |r| r.translate_s = 667.0));
        assert!(
            matches!(&v.outcome, Outcome::NotKept(r) if r.len() == 1 && r[0].starts_with("translate")),
            "{v:?}"
        );
        assert_eq!(v.outcome.code(), 1);
    }

    #[test]
    fn top_ten_rga_may_grow_ten_percent_and_no_more() {
        // +10 s on one top-10 program: 110 / 100 = 1.1, kept; +11 s: not.
        let at = with(&base(), |r| r.programs.get_mut("p00").unwrap().rga_s = 20.0);
        assert_eq!(judge(&base(), &at).outcome, Outcome::Keep);
        let over = with(&base(), |r| r.programs.get_mut("p00").unwrap().rga_s = 21.0);
        assert!(
            matches!(judge(&base(), &over).outcome, Outcome::NotKept(r) if r[0].starts_with("top-10 RGA"))
        );
        // A program outside the top ten does not count toward it.
        let outside = with(&base(), |r| r.programs.get_mut("p11").unwrap().rga_s = 29.0);
        assert_eq!(judge(&base(), &outside).outcome, Outcome::Keep);
    }

    #[test]
    fn one_program_over_three_times_is_the_hard_stop() {
        let p = with(&base(), |r| r.programs.get_mut("p11").unwrap().rga_s = 31.0);
        let v = judge(&base(), &p);
        assert_eq!(v.outcome, Outcome::HardStop("p11".to_owned(), 3.1));
        assert_eq!(v.outcome.code(), 2);
        // It wins over a translate that grew too.
        let both = with(&p, |r| r.translate_s = 1000.0);
        assert!(matches!(
            judge(&base(), &both).outcome,
            Outcome::HardStop(..)
        ));
        // Exactly 3x is not yet the stop.
        let at = with(&base(), |r| r.programs.get_mut("p11").unwrap().rga_s = 30.0);
        assert_eq!(judge(&base(), &at).outcome, Outcome::Keep);
    }

    #[test]
    fn a_top_ten_program_missing_from_the_pass_is_not_kept() {
        let p = with(&base(), |r| {
            r.programs.remove("p03");
        });
        assert!(matches!(judge(&base(), &p).outcome, Outcome::NotKept(r) if r[0].contains("p03")));
        let empty = report("Card, driver 1", 600.0, &[]);
        assert!(matches!(judge(&empty, &empty).outcome, Outcome::NotKept(_)));
    }

    #[test]
    fn reports_from_two_drivers_are_not_judged() {
        let p = with(&base(), |r| {
            r.driver = "Card, driver 2".to_owned();
            r.programs.get_mut("p00").unwrap().rga_s = 100.0;
        });
        let v = judge(&base(), &p);
        assert_eq!(v.outcome, Outcome::ReRun);
        assert_eq!(v.outcome.code(), 3);
        assert_eq!(
            v.drivers,
            ("Card, driver 1".to_owned(), "Card, driver 2".to_owned())
        );
    }

    #[test]
    fn reports_not_made_alike_are_not_judged() {
        let cases: [(&str, Report); 4] = [
            ("containers", with(&base(), |r| r.containers = Some(180))),
            ("workers", with(&base(), |r| r.workers = Some(8))),
            ("flags", with(&base(), |r| r.flags = Some(flags_words(Some("nvidia"), true, true, false, false)))),
            ("flags", with(&base(), |r| r.flags = None)),
        ];
        for (what, pass) in cases {
            // (even a pass that would be kept on its numbers)
            let v = judge(&base(), &with(&pass, |r| r.translate_s = 300.0));
            assert!(matches!(&v.outcome, Outcome::NotComparable(r) if r.len() == 1 && r[0].starts_with(what)), "{what}: {v:?}");
            assert_eq!(v.outcome.code(), 3);
        }
        // Another driver still wins: run the base again on it first.
        let both = with(&base(), |r| {
            r.driver = "Card, driver 2".to_owned();
            r.workers = Some(8);
        });
        assert_eq!(judge(&base(), &both).outcome, Outcome::ReRun);
        assert_eq!(unlike(&base(), &base()), Vec::<String>::new());
    }

    #[test]
    fn the_flags_line_names_each_option() {
        assert_eq!(flags_words(None, false, false, false, false), "host none save 0 pipelines 0 validate 0 list 0");
        assert_ne!(flags_words(Some("nvidia"), true, false, false, false), flags_words(Some("amd-rdna3"), true, false, false, false));
        assert_ne!(flags_words(None, false, true, false, false), flags_words(None, false, false, true, false));
    }

    #[test]
    fn nothing_from_nothing_is_no_growth() {
        assert_eq!(ratio(0.0, 0.0), 1.0);
        assert_eq!(ratio(0.0, 1.0), f64::INFINITY);
        assert_eq!(ratio(2.0, 3.0), 1.5);
    }
}
