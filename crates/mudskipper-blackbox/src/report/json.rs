//! The report as JSON (2026-12-18): for scripts and for comparing runs by
//! tool. A small writer of its own (the crate has no JSON dependency).

use super::{Cause, Hitch, MemPoint, Report, TexRow, gb};
use crate::detect::Verdict;
use std::fmt::Write;

/// A JSON value.
#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    U(u64),
    F(f64),
    S(String),
    A(Vec<J>),
    O(Vec<(String, J)>),
}

impl J {
    pub fn obj<const N: usize>(fields: [(&str, J); N]) -> J {
        J::O(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    pub fn s(v: impl Into<String>) -> J {
        J::S(v.into())
    }

    /// Rounded to 3 decimals (finite only; else null).
    pub fn f(v: f64) -> J {
        if v.is_finite() { J::F((v * 1000.0).round() / 1000.0) } else { J::Null }
    }

    pub fn pairs(v: &[(String, String)]) -> J {
        J::O(v.iter().map(|(k, v)| (k.clone(), J::S(v.clone()))).collect())
    }

    fn write(&self, out: &mut String, indent: usize, pretty: bool) {
        let nl = |out: &mut String, n: usize| {
            if pretty {
                out.push('\n');
                out.extend(std::iter::repeat_n(' ', n * 2));
            }
        };
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::U(u) => {
                let _ = write!(out, "{u}");
            }
            J::F(f) => {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    let _ = write!(out, "{}", *f as i64);
                } else {
                    let _ = write!(out, "{f}");
                }
            }
            J::S(s) => escape(out, s),
            J::A(a) => {
                if a.is_empty() {
                    out.push_str("[]");
                    return;
                }
                // Arrays of plain numbers stay on one line.
                let flat = a.iter().all(|v| matches!(v, J::U(_) | J::F(_) | J::Null));
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if !flat {
                        nl(out, indent + 1);
                    }
                    v.write(out, indent + 1, pretty);
                }
                if !flat {
                    nl(out, indent);
                }
                out.push(']');
            }
            J::O(o) => {
                if o.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    nl(out, indent + 1);
                    escape(out, k);
                    out.push(':');
                    if pretty {
                        out.push(' ');
                    }
                    v.write(out, indent + 1, pretty);
                }
                nl(out, indent);
                out.push('}');
            }
        }
    }

    /// Indented text.
    pub fn pretty(&self) -> String {
        let mut s = String::new();
        self.write(&mut s, 0, true);
        s.push('\n');
        s
    }
}

fn escape(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn verdict(v: &Verdict) -> J {
    J::obj([
        ("detector", J::s(v.detector)),
        ("severity", J::s(v.severity.name())),
        ("title", J::s(&v.title)),
        ("what", J::s(&v.what)),
        ("cause", J::s(&v.cause)),
        ("confidence", J::f(v.confidence as f64)),
        ("frames", J::A(vec![J::U(v.frames.0), J::U(v.frames.1)])),
        ("us", J::A(vec![J::U(v.us.0), J::U(v.us.1)])),
        ("events", J::A(v.events.iter().map(|e| J::U(*e)).collect())),
        (
            "steps",
            J::A(v.steps.iter().map(|s| J::obj([("us", J::U(s.us)), ("frame", J::U(s.frame)), ("text", J::s(&s.text))])).collect()),
        ),
        ("missing", J::A(v.missing.iter().map(J::s).collect())),
        ("next", J::A(v.next.iter().map(J::s).collect())),
    ])
}

pub fn hitch(h: &Hitch) -> J {
    J::obj([
        ("frame", J::U(h.frame)),
        ("us", J::U(h.us)),
        ("frame_ms", J::f(h.frame_us as f64 / 1000.0)),
        ("baseline_ms", J::f(h.baseline_us as f64 / 1000.0)),
        ("cause", J::s(h.cause.key())),
        ("confidence", J::f(h.confidence as f64)),
        ("from", J::s(&h.from)),
        ("why", J::s(&h.why)),
    ])
}

fn mem(m: &MemPoint) -> J {
    J::obj([
        ("t_s", J::f(m.t_s)),
        ("budget_gb", J::f(gb(m.budget))),
        ("in_use_gb", J::f(gb(m.in_use))),
        ("ours_gb", J::f(gb(m.ours))),
        ("holes_gb", J::f(gb(m.holes))),
        ("on_bus", J::U(m.on_bus)),
        ("ram_gb", J::f(gb(m.ram))),
        ("unknown_gb", J::f(gb(m.unknown))),
        ("others_gb", J::f(gb(m.others))),
        ("ram_commit_less_card_gb", J::f(gb(m.ram_cl))),
    ])
}

fn target(t: &super::Target) -> J {
    J::obj([
        ("target", J::s(&t.name)),
        ("goal", J::s(&t.target)),
        ("measured", J::s(&t.measured)),
        ("pass", t.pass.map_or(J::Null, J::Bool)),
    ])
}

/// The memory's split (2026-12-18): how far ours is told, the owners at
/// the peak, which RAM column the goal read.
fn memory_split(r: &Report) -> J {
    use crate::detect::memory::Ours;
    J::obj([
        (
            "ours",
            J::s(match r.ours {
                Some(Ours::Split) => "split",
                Some(Ours::Total) => "total",
                Some(Ours::NotSplit) => "not_split",
                None => "not_recorded",
            }),
        ),
        ("owners_at_peak", J::O(r.owners_at_peak.iter().map(|(n, b)| (n.clone(), J::f(gb(*b)))).collect())),
        ("ram_source", J::s(if r.ram_commit_less_card { "ram_commit_less_card" } else { "ram_private" })),
        ("vram_median_gb", J::f(gb(r.vram_median))),
    ])
}

fn tex(t: &TexRow) -> J {
    J::obj([
        ("slot", J::U(t.slot)),
        ("address", J::s(format!("{:#x}", t.address))),
        ("late_finds", J::U(t.late_finds)),
        ("marked_finds", J::U(t.marked_finds)),
        ("reuploads", J::U(t.reuploads)),
        ("settled_differ", J::U(t.settled_differ)),
        ("shown_other", J::U(t.shown_other)),
        ("stand_ins", J::U(t.stand_ins)),
        ("stand_in_max_ms", J::f(t.stand_in_max_us as f64 / 1000.0)),
        (
            "format",
            t.fmt_w_h.map_or(J::Null, |(f, w, h)| J::obj([("format", J::U(f as u64)), ("width", J::U(w as u64)), ("height", J::U(h as u64))])),
        ),
        ("bytes", J::U(t.bytes)),
        ("frames", J::A(vec![J::U(t.first_frame), J::U(t.last_frame)])),
        ("events", J::A(t.events.iter().map(|e| J::U(*e)).collect())),
    ])
}

/// The summary numbers (shared with the comparison).
pub fn summary(r: &Report) -> J {
    let s = &r.summary;
    J::obj([
        ("frames", J::U(s.frames)),
        ("seconds", J::f(s.seconds)),
        ("mean_ms", J::f(s.mean_ms)),
        ("mean_fps", J::f(s.mean_fps)),
        ("median_ms", J::f(s.median_ms)),
        ("p99_ms", J::f(s.p99_ms)),
        ("p999_ms", J::f(s.p999_ms)),
        ("low1_fps", J::f(s.low1_fps)),
        ("low01_fps", J::f(s.low01_fps)),
        ("max_fps", J::f(s.max_fps)),
        ("high1_fps", J::f(s.high1_fps)),
        ("stutters", J::U(s.feel.stutters)),
        ("stutters_per_min", J::f(s.stutters_per_min)),
        ("stutter_worst_ms", J::f(s.feel.stutter_worst_ms)),
        ("longest_ms", J::f(s.longest_ms)),
        ("longest_frame", J::U(s.longest_frame)),
        ("hitches", J::U(s.hitches)),
        ("hitches_per_min", J::f(s.hitches_per_min)),
        ("card_mean_ms", J::f(s.card_mean_ms)),
        ("slower_than_45_pct", J::f(s.slower_than_45_pct)),
        ("over_18_2", J::U(s.over_18_2)),
        ("over_20", J::U(s.over_20)),
        ("over_50", J::U(s.over_50)),
        ("over_18_2_pct", J::f(s.over_18_2_pct)),
        ("over_20_pct", J::f(s.over_20_pct)),
        ("loading_frames", J::U(s.loading_frames)),
        ("presented_fps", J::f(s.presented_fps)),
        ("p90_ms", J::f(s.feel.p90_ms)),
        ("best5_fps", J::f(s.feel.best5_fps)),
        ("best5_frame", J::U(s.feel.best5_frame)),
        ("worst5_fps", J::f(s.feel.worst5_fps)),
        ("worst5_frame", J::U(s.feel.worst5_frame)),
        ("jump_mean_ms", J::f(s.feel.jump_mean_ms)),
        ("jump_p99_ms", J::f(s.feel.jump_p99_ms)),
        ("menu_frames", J::U(s.menu_frames)),
        ("menu_seconds", J::f(s.menu_seconds)),
        ("menu_hitches", J::U(s.menu_hitches)),
    ])
}

/// The whole report as a JSON value.
pub fn value(r: &Report) -> J {
    J::obj([
        ("session", J::s(&r.session)),
        ("path", J::s(r.path.display().to_string())),
        ("build", J::s(&r.build)),
        ("started_unix_ms", J::U(r.started_unix_ms)),
        ("parts", J::U(r.parts as u64)),
        ("pc", J::pairs(&r.pc)),
        ("switches", J::pairs(&r.switches)),
        ("settings", J::pairs(&r.settings)),
        ("meta", J::pairs(&r.meta)),
        ("health", J::A(r.health.iter().map(J::s).collect())),
        ("summary", summary(r)),
        ("lows", lows(&r.lows)),
        ("conditions", r.conditions.as_ref().map_or(J::Null, conditions)),
        ("scene", scene(&r.scene)),
        ("ab", r.ab.as_ref().map_or(J::Null, super::ab::json)),
        ("bench", r.bench.as_ref().map_or(J::Null, super::bench::json)),
        ("route", r.route.as_ref().map_or(J::Null, super::route::json)),
        ("verdicts", J::A(r.verdicts.iter().map(verdict).collect())),
        ("hitch_causes", J::O(r.hitch_causes().iter().map(|(c, n)| (c.key().to_owned(), J::U(*n))).collect())),
        ("top_hitches", J::A(r.top_hitches(super::TOP_HITCHES).into_iter().map(hitch).collect())),
        ("hitches", J::A(r.hitches.iter().map(hitch).collect())),
        (
            "worst_frames",
            J::A(r
                .worst_frames
                .iter()
                .map(|w| {
                    J::obj([
                        ("frame", J::U(w.frame)),
                        ("us", J::U(w.us)),
                        ("ms", J::f(w.inputs.frame)),
                        ("cause", J::s(w.cause.key())),
                        ("owner", J::s(w.cause.owner())),
                        ("menu", J::Bool(w.inputs.menu)),
                        ("why", J::s(w.why())),
                    ])
                })
                .collect()),
        ),
        (
            "histogram",
            J::A(r.histogram.iter().map(|b| J::obj([("lo_ms", J::f(b.lo_ms)), ("hi_ms", J::f(b.hi_ms)), ("frames", J::U(b.frames))])).collect()),
        ),
        ("memory_peak", mem(&r.memory_peak)),
        ("memory_split", memory_split(r)),
        ("targets", J::A(r.targets.iter().map(target).collect())),
        ("no_source", J::A(r.no_source.iter().map(J::s).collect())),
        ("memory", J::A(r.memory.iter().map(mem).collect())),
        ("textures_total", J::U(r.texture_total as u64)),
        ("textures", J::A(r.textures.iter().map(tex).collect())),
        ("event_counts", J::O(r.event_counts.iter().map(|(k, n)| (k.clone(), J::U(*n))).collect())),
        (
            "marks",
            J::A(r.marks
                .iter()
                .map(|m| J::obj([("n", J::U(m.n)), ("frame", J::U(m.frame)), ("us", J::U(m.us)), ("label", J::s(&m.label)), ("event", J::U(m.event))]))
                .collect()),
        ),
        (
            "cases",
            J::A(r.cases
                .iter()
                .map(|c| J::obj([("n", J::U(c.n)), ("dir", J::s(c.dir.display().to_string())), ("title", J::s(&c.title))]))
                .collect()),
        ),
        (
            "timeline",
            J::A(r.timeline.iter().map(|p| J::A(vec![J::f(p.t_s), J::U(p.frame), J::f(p.max_ms), J::f(p.mean_ms)])).collect()),
        ),
    ])
}

/// The report as indented JSON text.
pub fn report(r: &Report) -> String {
    value(r).pretty()
}

/// Every cause's key (for readers of `hitch_causes`).
pub fn cause_keys() -> Vec<&'static str> {
    Cause::ALL.iter().map(|c| c.key()).collect()
}

/// The run's conditions (event 521; lane m-report).
fn conditions(c: &crate::detect::conditions::Conditions) -> J {
    J::obj([
        ("seconds", J::U(c.seconds)),
        ("pcore_mhz_median", J::U(u64::from(c.pcore_mhz_median))),
        ("pcore_mhz_min", J::U(u64::from(c.pcore_mhz_min))),
        ("pcore_best_mhz", J::U(u64::from(c.pcore_best_mhz))),
        ("clock_seconds", J::U(c.clock_seconds)),
        ("clock_low_seconds", J::U(c.clock_low_seconds)),
        ("ecore_mhz_median", J::U(u64::from(c.ecore_mhz_median))),
        ("others_mean_pct", J::f(c.others_mean_pct)),
        ("others_max_pct", J::f(c.others_max_pct)),
        ("others_busy_seconds", J::U(c.others_busy_seconds)),
        ("ours_mean_pct", J::f(c.ours_mean_pct)),
    ])
}

/// The run's scene conditions (event 522 and the frames' draws; lane
/// fx-report).
pub(crate) fn scene(s: &crate::detect::scene::Scene) -> J {
    J::obj([
        ("seconds", J::U(s.seconds)),
        ("in_window", J::Bool(s.in_window)),
        ("window_s", J::f(s.window_s)),
        ("draws_median", J::U(s.draws_median)),
        ("draws_frames", J::U(s.draws_frames)),
        ("clock_mid", J::U(u64::from(s.clock_mid))),
        ("clock_first", J::U(u64::from(s.clock_first))),
        ("clock_last", J::U(u64::from(s.clock_last))),
        ("clock_lock", J::U(u64::from(s.lock))),
        ("card_timing_level", J::U(u64::from(s.timing_level))),
        ("card_timing_mixed", J::Bool(s.timing_mixed)),
        ("ram_aim_mb", J::U(s.aim_mb)),
        ("ram_aim_over_seconds", J::U(s.aim_over_seconds)),
        ("ram_aim_level_most", J::U(u64::from(s.aim_level_most))),
        ("ram_aim_measure_most_mb", J::U(s.aim_measure_most_mb)),
        ("cpu_mhz_median", J::U(u64::from(s.cpu_mhz_median))),
    ])
}

/// The lows toolkit (design D04): the slow-frame counts and the classes.
pub fn lows(l: &crate::detect::slow::Lows) -> J {
    J::obj([
        ("counted", J::U(l.counted)),
        ("over_18_2", J::U(l.over_18_2)),
        ("over_20", J::U(l.over_20)),
        ("over_50", J::U(l.over_50)),
        ("over_18_2_pct", J::f(l.over_18_2_pct())),
        ("over_20_pct", J::f(l.over_20_pct())),
        ("p99_ms", J::f(l.p99_us as f64 / 1000.0)),
        ("p999_ms", J::f(l.p999_us as f64 / 1000.0)),
        ("low1_fps", J::f(l.low1_fps())),
        ("low01_fps", J::f(l.low01_fps())),
        ("low1_mean_fps", J::f(l.low1_mean_fps)),
        ("low1_n", J::U(u64::from(l.low1_n))),
        ("low01_n", J::U(u64::from(l.low01_n))),
        ("labelled", J::U(u64::from(l.labelled))),
        ("sampled", J::U(u64::from(l.sampled))),
        ("low01_top_class", l.low01_top().map_or(J::Null, |c| J::s(c.name()))),
        (
            "rows",
            J::A(l
                .rows
                .iter()
                .map(|r| {
                    J::obj([
                        ("class", J::s(r.class.name())),
                        ("frames_est", J::f(r.frames_est)),
                        ("over_ms_est", J::f(r.over_ms_est)),
                        ("low1", J::U(u64::from(r.low1))),
                        ("low01", J::U(u64::from(r.low01))),
                        ("step", J::U(u64::from(r.step))),
                        ("labels", J::U(u64::from(r.labels))),
                        ("worst", J::A(r.worst.iter().map(|f| J::U(*f)).collect())),
                    ])
                })
                .collect()),
        ),
    ])
}
