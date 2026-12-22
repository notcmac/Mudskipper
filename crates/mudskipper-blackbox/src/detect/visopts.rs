//! Swarm 6 D10 (Phase 5 visual options, lane L0, 2026-12-22): verdicts on
//! the visual options, each off by default (events 694-699).
//!
//! - `vis_options` (575), from events 694, 637, 607, 698, 699: what was
//!   asked, and a Warning when what was asked is not what runs (FSR 4 asked
//!   but never ran, the capacity asked but not placed, a pool raise asked
//!   but not made, a preset asked but never written).
//! - `rt_tune` (576), from events 695, 696, 626: the RT tune's mode, writes,
//!   the title's rewrites and restores; Warning on a refusal, on more than
//!   30 rewrites a minute (the title fights the write: flicker likely) and
//!   when the tune is on but the picture state never read it as tuned.
//! - `heap_headroom` (577), from event 697: the title's write-combined
//!   heap's peak as a share of its size; Warning above 92 %, Critical above
//!   98 % (a stop at +0x2219650 is near).
//! - `pool_raise` (578), from events 698 and 628: the texture pool raise;
//!   Critical when a raise stands without the clamp (the code must make it
//!   impossible: this proves it), Warning when the title's limit no longer
//!   reads the raised size.
//! - `vis_cost` (579), from events 201 (`ab_phase_end`) and the run's
//!   `MUD_AB`: for `MUD_FSR_VERSION` and `MUD_RT_TUNE` flipped inside one
//!   run, on minus off: mean, median, p99 and the 1 % low over all phases.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};
use crate::stamps::{rt, rt_tune_mode_of, vis, vis_options_of};

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn version_text(word: u64) -> String {
    let [a, b, c, _] = unpack_u16x4(word);
    if word == 0 {
        "the default".into()
    } else {
        format!("{a}.{b}.{c}")
    }
}

/// `vis_options` (575).
pub fn vis_options(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::VisOptions).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let o = vis_options_of(&last.p);
    let fsr = if o.asked & vis::ASK_FSR4 != 0 {
        format!("4 asked ({})", version_text(o.fsr))
    } else {
        "3.1 (the default)".into()
    };
    let capacity = if o.asked & vis::ASK_CAP_BOTH != 0 {
        "heap and alias pool"
    } else if o.asked & vis::ASK_CAP_HEAP != 0 {
        "heap only"
    } else {
        "off"
    };
    let pool = if o.asked & vis::ASK_POOL_RAISE != 0 {
        format!(
            "{} MB asked, {} MB applied",
            o.pool_asked_mb, o.pool_applied_mb
        )
    } else {
        format!("the title's own ({} MB)", o.pool_applied_mb)
    };
    let rt_text = format!(
        "{}{}",
        vis::rt_name(o.rt_mode),
        if o.asked & vis::ASK_RT_ON != 0 {
            " (on now)"
        } else {
            ""
        }
    );
    let preset = vis::preset_name(o.preset);

    // What was asked against what runs. Missing events count only offline
    // (online the view holds the last 30 s).
    let mut wrong: Vec<String> = Vec::new();
    if o.asked & vis::ASK_FSR4 != 0 {
        let ran: Vec<u64> = view
            .events_of(EventKind::UpscalerContext)
            .map(|e| unpack_u16x4(e.p[1])[0])
            .collect();
        if ran.contains(&3) && !ran.contains(&4) {
            wrong.push("FSR 4 asked but only FSR 3.x ran (upscaler_context)".into());
        } else if ran.is_empty() && !view.online {
            wrong.push("FSR 4 asked but no upscaler context was made".into());
        }
    }
    if o.asked & (vis::ASK_CAP_HEAP | vis::ASK_CAP_BOTH) != 0 {
        match view.events_of(EventKind::TitleCapacities).last() {
            Some(c) if c.p[0] & 1 == 0 => {
                wrong.push("the capacity asked but the heap not placed (title_capacities)".into())
            }
            Some(c) if o.asked & vis::ASK_CAP_BOTH != 0 && c.p[0] & 2 == 0 => wrong.push(
                "the capacity asked with the alias pool, but the alias pool not placed".into(),
            ),
            None if !view.online => {
                wrong.push("the capacity asked but no title_capacities record".into())
            }
            _ => {}
        }
    }
    if o.asked & vis::ASK_POOL_RAISE != 0 {
        match view.events_of(EventKind::PoolRaise).last() {
            Some(p) if p.p[2] != vis::CLAMP_PLACED || p.p[1] <= p.p[0] => wrong.push(format!(
                "a pool raise asked but not made: {}",
                vis::clamp_text(p.p[2])
            )),
            None if !view.online => {
                wrong.push("a pool raise asked but no pool_raise record".into())
            }
            _ => {}
        }
    }
    if o.asked & vis::ASK_PRESET != 0
        && !view.online
        && view.events_of(EventKind::VisPreset).next().is_none()
    {
        wrong.push(format!(
            "the {preset} preset asked but no vis_preset record (nothing written)"
        ));
    }

    let mut v = Verdict::new(
        if wrong.is_empty() {
            Severity::Info
        } else {
            Severity::Warning
        },
        format!(
            "Visual options: FSR {fsr}, capacity {capacity}, pool {pool}, RT tune {rt_text}, preset {preset}"
        ),
    );
    v.what = format!(
        "The Phase 5 visual options in this run (each off by default; event 694 sent {} time(s)){}",
        events.len(),
        if wrong.is_empty() {
            String::new()
        } else {
            format!(": {}", wrong.join("; "))
        }
    );
    v.cause = if wrong.is_empty() {
        "what was asked runs".into()
    } else {
        "an option asked did not take: see the log's lines for it".into()
    };
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "vis:vis_options".into();
    vec![v]
}

/// `rt_tune` (576).
pub fn rt_tune(view: &View<'_>) -> Vec<Verdict> {
    let tunes: Vec<&EventRec> = view.events_of(EventKind::RtTune).collect();
    let refused: Vec<&EventRec> = view.events_of(EventKind::RtTuneRefused).collect();
    if tunes.is_empty() && refused.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(r) = refused.last() {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "RT tune ({}) refused: {} (stock check groups differing {:#x}, GI tier {})",
                vis::rt_name(r.p[3]),
                vis::refused_text(r.p[0]),
                r.p[1],
                r.p[2]
            ),
        );
        v.what = "MUD_RT_TUNE writes the title's RT tuning globals only from a stock state read at the start; it wrote nothing.".into();
        v.cause = vis::refused_text(r.p[0]).into();
        v.next.push(
            "look at rt_state (626) for what the globals held, and the log's 'rt tune' lines"
                .into(),
        );
        v.confidence = 0.8;
        cite(&mut v, &refused);
        v.key = "vis:rt_tune_refused".into();
        out.push(v);
    }
    let Some(last) = tunes.last() else { return out };
    let (mode, on) = rt_tune_mode_of(last.p[0]);
    let (written, rewrites, restores) = (last.p[1], last.p[2], last.p[3]);
    let first = tunes[0];
    // A minute at least, so the first seconds never read as a storm.
    let span_us = last.us.saturating_sub(first.us).max(60_000_000);
    let per_min = rewrites as f64 * 60e6 / span_us as f64;
    let mut wrong = Vec::new();
    if per_min > 30.0 {
        wrong.push(format!(
            "{per_min:.0} rewrites a minute: the title puts its own values back (flicker likely)"
        ));
    }
    // The picture state's last verdict (626, low byte TUNED) after the tune went on.
    let newest = view.events.last().map_or(last.us, |e| e.us);
    let settled = !(view.online && newest.saturating_sub(last.us) < 5_000_000);
    if on
        && mode != vis::RT_STOCK
        && settled
        && let Some(state) = view.events_of(EventKind::RtState).last()
        && state.p[1] & rt::TUNED == 0
    {
        wrong.push(
            "the tune is on but the picture state (rt_state) reads the globals as not tuned".into(),
        );
    }
    let mut v = Verdict::new(
        if wrong.is_empty() {
            Severity::Info
        } else {
            Severity::Warning
        },
        format!(
            "RT tune: mode {} ({}), {written} globals written at the last apply, {rewrites} rewrites, {restores} restores",
            vis::rt_name(mode),
            if on { "on" } else { "off" }
        ),
    );
    v.what = format!(
        "MUD_RT_TUNE (ported from larp-more-better v0.8.1 rtultra.rs): the title's RT tuning globals written every 250 ms where they \
         differ; {} record(s){}",
        tunes.len(),
        if wrong.is_empty() {
            String::new()
        } else {
            format!(": {}", wrong.join("; "))
        }
    );
    v.cause = if wrong.is_empty() {
        "the tune holds".into()
    } else {
        "the title or the host RT set does not keep the tune".into()
    };
    if per_min > 30.0 {
        v.next.push(
            "move the apply into the title's settings-apply callback (D10 risk table)".into(),
        );
    }
    v.confidence = 0.7;
    cite(&mut v, &tunes);
    v.key = "vis:rt_tune".into();
    out.push(v);
    out
}

/// `heap_headroom` (577).
pub fn heap_headroom(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::HeapHeadroom).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (size, handed, largest) = (last.p[0], last.p[1], last.p[2]);
    let peak = events.iter().map(|e| e.p[3].max(e.p[1])).max().unwrap_or(0);
    if size == 0 {
        return Vec::new();
    }
    let share = peak as f64 / size as f64 * 100.0;
    let severity = if share > 98.0 {
        Severity::Critical
    } else if share > 92.0 {
        Severity::Warning
    } else {
        Severity::Info
    };
    let mib = |b: u64| b / (1024 * 1024);
    let mut v = Verdict::new(
        severity,
        format!(
            "Title write-combined heap: peak {} of {} MiB ({share:.1}%), {} MiB handed out at the last read, largest allocation {} MiB",
            mib(peak),
            mib(size),
            mib(handed),
            mib(largest)
        ),
    );
    v.what = "MUD_HEAP_HEADROOM reads the title's write-combined heap allocator (size +48, handed out +88, largest +128) every 10 s."
        .into();
    v.cause = match severity {
        Severity::Critical => "the heap is nearly full: a stop at +0x2219650 is near".into(),
        Severity::Warning => "the heap is near full".into(),
        _ => "room left".into(),
    };
    if severity != Severity::Info {
        v.next.push(
            "lower sun/local shadow or texture quality to 2, or set MUD_TITLE_CAPACITY=heap".into(),
        );
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "vis:heap_headroom".into();
    vec![v]
}

/// `pool_raise` (578).
pub fn pool_raise(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PoolRaise).collect();
    let Some(last) = events.last() else {
        return Vec::new();
    };
    let (own, target, clamp) = (last.p[0], last.p[1], last.p[2]);
    let [hits, largest] = unpack_u32x2(last.p[3]);
    let raised = target > own;
    let limit = view
        .events_of(EventKind::TextureLevels)
        .last()
        .map(|e| unpack_u32x2(e.p[3])[0]);
    let mut severity = Severity::Info;
    let mut wrong = Vec::new();
    if raised && clamp != vis::CLAMP_PLACED {
        severity = Severity::Critical;
        wrong.push("a raise stands without the 0x20CF700 clamp: a mip job past 0x7FFF pages ends the process".to_owned());
    } else if raised && let Some(l) = limit.filter(|l| *l > 0 && *l < target) {
        severity = Severity::Warning;
        wrong.push(format!("the title's pool limit reads {l} MB, not the raised {target} MB: something wrote over the raise"));
    }
    let mut v = Verdict::new(
        severity,
        if raised {
            format!(
                "Texture pool raised from {own} to {target} MB ({}); {hits} clamped calls, the largest ask {largest} pages",
                vis::clamp_text(clamp)
            )
        } else {
            format!(
                "Texture pool not raised (own {own} MB): {}",
                vis::clamp_text(clamp)
            )
        },
    );
    v.what = format!(
        "MUD_TITLE_TEX_POOL_MB above 6236 (ported from larp-more-better v0.8.1 pager.rs, stricter ceiling){}",
        if wrong.is_empty() {
            String::new()
        } else {
            format!(": {}", wrong.join("; "))
        }
    );
    v.cause = if wrong.is_empty() {
        "as asked".into()
    } else {
        wrong.join("; ")
    };
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "vis:pool_raise".into();
    vec![v]
}

/// One `ab_phase_end`: its bits, frames, mean µs and the note's median,
/// p99 (ms) and 1 % low (fps), when the note was kept.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaseEnd {
    pub bits: u64,
    pub frames: u64,
    pub mean_us: u64,
    pub note: Option<(f64, f64, f64)>,
}

/// The note `median_ms <ms> p99_ms <ms> low1_fps <fps> left_out <n>`.
pub fn parse_end_note(note: &str) -> Option<(f64, f64, f64)> {
    let words: Vec<&str> = note.split_whitespace().collect();
    let get = |key: &str| {
        words
            .windows(2)
            .find(|w| w[0] == key)
            .and_then(|w| w[1].parse::<f64>().ok())
    };
    Some((get("median_ms")?, get("p99_ms")?, get("low1_fps")?))
}

/// The switches whose cost 579 gives.
const COSTED: [&str; 2] = ["MUD_FSR_VERSION", "MUD_RT_TUNE"];

struct Pooled {
    frames: u64,
    phases: usize,
    mean_ms: f64,
    /// Frame-weighted over the phases with a note.
    median_ms: Option<f64>,
    p99_ms: Option<f64>,
    low1_fps: Option<f64>,
}

fn pool(ends: &[&PhaseEnd]) -> Pooled {
    let frames: u64 = ends.iter().map(|e| e.frames).sum();
    let mean_ms = if frames == 0 {
        0.0
    } else {
        ends.iter()
            .map(|e| e.mean_us as f64 * e.frames as f64)
            .sum::<f64>()
            / frames as f64
            / 1000.0
    };
    let noted: Vec<(&PhaseEnd, (f64, f64, f64))> = ends
        .iter()
        .filter_map(|e| e.note.map(|n| (*e, n)))
        .collect();
    let nf: u64 = noted.iter().map(|(e, _)| e.frames).sum();
    let avg = |f: fn(&(f64, f64, f64)) -> f64| {
        (nf > 0).then(|| {
            noted
                .iter()
                .map(|(e, n)| f(n) * e.frames as f64)
                .sum::<f64>()
                / nf as f64
        })
    };
    Pooled {
        frames,
        phases: ends.len(),
        mean_ms,
        median_ms: avg(|n| n.0),
        p99_ms: avg(|n| n.1),
        low1_fps: avg(|n| n.2),
    }
}

/// 579's verdicts from `MUD_AB`'s value, the switches' values and the
/// phase ends (pure, for tests).
pub fn cost_verdicts(
    spec: &str,
    value: &dyn Fn(&str) -> Option<String>,
    ends: &[PhaseEnd],
) -> Vec<Verdict> {
    let Some((_, tokens)) = crate::report::ab::parse(spec) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (n, token) in tokens.iter().enumerate() {
        let members: Vec<&str> = token
            .split('+')
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .collect();
        let Some(switch) = members.iter().find(|m| COSTED.contains(m)) else {
            continue;
        };
        let label = match value(switch) {
            Some(val) if !val.trim().is_empty() => format!("{switch}={}", val.trim()),
            _ => (*switch).to_owned(),
        };
        let label = if members.len() > 1 {
            format!("{label} (group {token})")
        } else {
            label
        };
        let on: Vec<&PhaseEnd> = ends
            .iter()
            .filter(|e| e.bits >> n & 1 != 0 && e.frames > 0)
            .collect();
        let off: Vec<&PhaseEnd> = ends
            .iter()
            .filter(|e| e.bits >> n & 1 == 0 && e.frames > 0)
            .collect();
        if on.is_empty() || off.is_empty() {
            let mut v = Verdict::new(
                Severity::Info,
                format!(
                    "VIS cost: {label} flipped by MUD_AB, but {} on and {} off phases ended with frames: no cost yet",
                    on.len(),
                    off.len()
                ),
            );
            v.cause = "too few phases".into();
            v.key = format!("vis:vis_cost:{switch}");
            out.push(v);
            continue;
        }
        let (a, b) = (pool(&on), pool(&off));
        let d_mean = a.mean_ms - b.mean_ms;
        let diff = |x: Option<f64>, y: Option<f64>| x.zip(y).map(|(x, y)| x - y);
        let (d_median, d_p99, d_low) = (
            diff(a.median_ms, b.median_ms),
            diff(a.p99_ms, b.p99_ms),
            diff(a.low1_fps, b.low1_fps),
        );
        let low_lost =
            matches!((a.low1_fps, b.low1_fps), (Some(x), Some(y)) if x < 55.0 && y >= 55.0);
        let ms = |d: Option<f64>| d.map_or("?".to_owned(), |d| format!("{d:+.2} ms"));
        let mut v = Verdict::new(
            if d_mean > 1.0 || low_lost {
                Severity::Warning
            } else {
                Severity::Info
            },
            format!(
                "VIS cost: {label} {d_mean:+.2} ms mean, {} median, {} p99, 1% low {}",
                ms(d_median),
                ms(d_p99),
                d_low.map_or("?".to_owned(), |d| format!("{d:+.1} fps"))
            ),
        );
        v.what = format!(
            "MUD_AB flipped {switch} inside one run: on {} phases, {} frames, mean {:.2} ms; off {} phases, {} frames, mean {:.2} ms \
             (ab_phase_end, each phase's first second left out; median, p99 and 1% low frame-weighted over the phases)",
            a.phases, a.frames, a.mean_ms, b.phases, b.frames, b.mean_ms
        );
        v.cause = if low_lost {
            "the 1% low falls under 55 fps only with it on".into()
        } else if d_mean > 1.0 {
            "it costs more than 1 ms a frame".into()
        } else {
            "within the 55 fps budget's gate".into()
        };
        v.confidence = if a.phases >= 3 && b.phases >= 3 {
            0.8
        } else {
            0.5
        };
        v.key = format!("vis:vis_cost:{switch}");
        out.push(v);
    }
    out
}

/// `vis_cost` (579).
pub fn vis_cost(view: &View<'_>) -> Vec<Verdict> {
    let Some(spec) = view
        .switch("MUD_AB")
        .or_else(|| view.meta("setting.MUD_AB").map(str::to_owned))
    else {
        return Vec::new();
    };
    if !COSTED.iter().any(|s| spec.contains(s)) {
        return Vec::new();
    }
    let events: Vec<&EventRec> = view.events_of(EventKind::AbPhaseEnd).collect();
    let ends: Vec<PhaseEnd> = events
        .iter()
        .map(|e| PhaseEnd {
            bits: e.p[1],
            frames: e.p[2],
            mean_us: e.p[3],
            note: view.note(e.id).and_then(parse_end_note),
        })
        .collect();
    let mut out = cost_verdicts(&spec, &|name| view.switch(name), &ends);
    for v in &mut out {
        cite(v, &events);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};
    use crate::stamps::{VisOptions, pool_raise_payload, rt_tune_payload, vis_options_payload};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: kind as u16,
            aux: 0,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    #[test]
    fn nothing_without_events() {
        let v = view(&[]);
        assert!(
            vis_options(&v).is_empty() && rt_tune(&v).is_empty() && heap_headroom(&v).is_empty()
        );
        assert!(pool_raise(&v).is_empty() && vis_cost(&v).is_empty());
    }

    #[test]
    fn asked_but_not_running_warns() {
        let o = VisOptions {
            asked: vis::ASK_FSR4 | vis::ASK_CAP_HEAP,
            fsr: pack_u16x4(4, 1, 2, 1),
            pool_applied_mb: 6236,
            ..Default::default()
        };
        let ran3 = [
            ev(1, EventKind::VisOptions, vis_options_payload(&o)),
            ev(
                2,
                EventKind::UpscalerContext,
                [0, pack_u16x4(3, 1, 6, 1), 0, 0],
            ),
            ev(3, EventKind::TitleCapacities, [1 | 64, 0, 0, 0]),
        ];
        let v = vis_options(&view(&ran3));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].what);
        assert!(v[0].title.contains("FSR 4 asked (4.1.2), capacity heap only, pool the title's own (6236 MB), RT tune stock, preset console"), "{}", v[0].title);
        assert!(v[0].what.contains("only FSR 3.x ran"), "{}", v[0].what);
        let ran4 = [
            ran3[0],
            ev(
                2,
                EventKind::UpscalerContext,
                [0, pack_u16x4(4, 1, 2, 1), 0, 0],
            ),
            ran3[2],
        ];
        assert_eq!(vis_options(&view(&ran4))[0].severity, Severity::Info);
        // A pool raise refused and a preset never written.
        let o = VisOptions {
            asked: vis::ASK_POOL_RAISE | vis::ASK_PRESET,
            preset: vis::PRESET_PRO,
            ..Default::default()
        };
        let e = [
            ev(1, EventKind::VisOptions, vis_options_payload(&o)),
            ev(
                2,
                EventKind::PoolRaise,
                pool_raise_payload(6236, 6236, vis::CLAMP_BYTES_DIFFER, 0, 0),
            ),
        ];
        let v = vis_options(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].what.contains("clamp's bytes differ")
                && v[0].what.contains("pro preset asked but no vis_preset"),
            "{}",
            v[0].what
        );
    }

    #[test]
    fn rt_tune_refusal_and_rewrites_warn() {
        let e = [ev(
            1,
            EventKind::RtTuneRefused,
            [vis::REFUSED_NOT_STOCK, 0x8, 1, vis::RT_CRISP],
        )];
        let v = rt_tune(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        assert!(
            v[0].title
                .contains("RT tune (crisp) refused: the RT globals were not stock"),
            "{}",
            v[0].title
        );
        // 20 rewrites in a minute: fine; the picture state reads tuned.
        let ok = [
            ev(
                1,
                EventKind::RtTune,
                rt_tune_payload(vis::RT_REFL, true, 9, 0, 0),
            ),
            ev(2, EventKind::RtState, [0, rt::READ | rt::TUNED, 0, 0]),
            ev(
                61,
                EventKind::RtTune,
                rt_tune_payload(vis::RT_REFL, true, 9, 20, 0),
            ),
        ];
        let v = rt_tune(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].what);
        assert!(
            v[0].title
                .contains("mode refl (on), 9 globals written at the last apply, 20 rewrites"),
            "{}",
            v[0].title
        );
        // 100 rewrites in a minute: the title fights the write.
        let fight = [
            ok[0],
            ok[1],
            ev(
                61,
                EventKind::RtTune,
                rt_tune_payload(vis::RT_REFL, true, 9, 100, 0),
            ),
        ];
        let v = rt_tune(&view(&fight));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("100 rewrites a minute"), "{}", v[0].what);
        // On, but the picture state never read tuned.
        let stale = [
            ev(1, EventKind::RtState, [0, rt::READ, 0, 0]),
            ev(
                2,
                EventKind::RtTune,
                rt_tune_payload(vis::RT_GI, true, 7, 0, 0),
            ),
        ];
        let v = rt_tune(&view(&stale));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("not tuned"), "{}", v[0].what);
    }

    #[test]
    fn heap_thresholds() {
        let gib = 1u64 << 30;
        let at = |handed: u64| {
            [ev(
                1,
                EventKind::HeapHeadroom,
                [0xF000_0000, handed, gib / 4, handed],
            )]
        };
        assert_eq!(
            heap_headroom(&view(&at(0xF000_0000 / 2)))[0].severity,
            Severity::Info
        );
        assert_eq!(
            heap_headroom(&view(&at(0xF000_0000 / 100 * 93)))[0].severity,
            Severity::Warning
        );
        let v = heap_headroom(&view(&at(0xF000_0000 / 100 * 99)));
        assert_eq!(v[0].severity, Severity::Critical);
        assert!(
            v[0].title.contains("of 3840 MiB") && v[0].cause.contains("+0x2219650"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn a_raise_without_the_clamp_is_critical() {
        let bad = [ev(
            1,
            EventKind::PoolRaise,
            pool_raise_payload(6236, 12288, vis::CLAMP_BYTES_DIFFER, 0, 0),
        )];
        assert_eq!(pool_raise(&view(&bad))[0].severity, Severity::Critical);
        let ok = [
            ev(
                1,
                EventKind::PoolRaise,
                pool_raise_payload(6236, 9830, vis::CLAMP_PLACED, 12, 0x9000),
            ),
            ev(
                2,
                EventKind::TextureLevels,
                [0, 0, 0, pack_u32x2(9830, 2240)],
            ),
        ];
        let v = pool_raise(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].what);
        assert!(v[0].title.contains("raised from 6236 to 9830 MB (the 0x20CF700 clamp placed); 12 clamped calls, the largest ask 36864 pages"), "{}", v[0].title);
        let over = [
            ok[0],
            ev(
                2,
                EventKind::TextureLevels,
                [0, 0, 0, pack_u32x2(6236, 2240)],
            ),
        ];
        assert_eq!(pool_raise(&view(&over))[0].severity, Severity::Warning);
        let refused = [ev(
            1,
            EventKind::PoolRaise,
            pool_raise_payload(6236, 6236, vis::CLAMP_REFUSED, 0, 0),
        )];
        let v = pool_raise(&view(&refused));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("not raised (own 6236 MB): the raise refused"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn the_cost_of_a_live_switch() {
        assert_eq!(
            parse_end_note("median_ms 16.500 p99_ms 21.000 low1_fps 47.62 left_out 60"),
            Some((16.5, 21.0, 47.62))
        );
        assert_eq!(parse_end_note("nothing"), None);
        let e = |bits, mean_us, note: (f64, f64, f64)| PhaseEnd {
            bits,
            frames: 1000,
            mean_us,
            note: Some(note),
        };
        // MUD_RT_TUNE is the second switch (bit 1); bit 0 flips something else.
        let ends = [
            e(0, 16_000, (16.0, 17.5, 57.1)),
            e(1, 16_000, (16.0, 17.5, 57.1)),
            e(2, 16_300, (16.2, 18.0, 55.6)),
            e(3, 16_300, (16.2, 18.0, 55.6)),
        ];
        let value = |n: &str| (n == "MUD_RT_TUNE").then(|| "crisp".to_owned());
        let v = cost_verdicts("20,MUD_OTHER,MUD_RT_TUNE", &value, &ends);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("VIS cost: MUD_RT_TUNE=crisp +0.30 ms mean, +0.20 ms median, +0.50 ms p99, 1% low -1.5 fps"), "{}", v[0].title);
        // FSR 4: over 1 ms, and the 1% low under 55 only when on.
        let ends = [
            e(0, 16_000, (16.0, 17.5, 57.1)),
            e(1, 18_500, (18.4, 19.0, 52.6)),
        ];
        let v = cost_verdicts("20,MUD_FSR_VERSION", &|_| Some("4".into()), &ends);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title.contains("MUD_FSR_VERSION=4 +2.50 ms mean") && v[0].cause.contains("55 fps"),
            "{} / {}",
            v[0].title,
            v[0].cause
        );
        // Only one side ended: no cost yet. Switches not costed: nothing.
        assert!(
            cost_verdicts("20,MUD_FSR_VERSION", &|_| None, &ends[..1])[0]
                .title
                .contains("no cost yet")
        );
        assert!(cost_verdicts("20,MUD_OTHER", &|_| None, &ends).is_empty());
    }
}
