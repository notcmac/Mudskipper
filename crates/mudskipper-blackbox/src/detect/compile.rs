//! Pipeline compile stalls (2026-12-18): hitches that came with shader
//! compiling (the `shaders_compiled`/`compile_us` columns, PipelineCompile and
//! PipelineWait events in the hitch frame), the slowest pipelines and the
//! draws left out while pipelines were being made.

use super::hitch;
use super::{Severity, Step, Verdict, View};
use crate::schema::{Col, EventKind, flags};
use std::collections::{BTreeMap, BTreeSet};

/// A single compile this slow (µs) is named on its own.
pub const SLOW_COMPILE_US: u64 = 100_000;
/// Rows cited per verdict.
const WORST: usize = 10;

/// One pipeline's compiles and waits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PipelineRow {
    pub hash: u64,
    pub compiles: u64,
    pub compile_us: u64,
    pub slowest_us: u64,
    /// Compiles not found in the cache (`fresh` = 1).
    pub fresh: u64,
    pub waits: u64,
    pub wait_us: u64,
    pub draws_skipped: u64,
    pub first: (u64, u64),
    pub events: Vec<u64>,
}

/// Frames 0 and 1 (the start: the device, the first pipelines) and loading
/// screens or UI-only frames ([`flags::LOADING`]) are left out: compiling
/// there stalls no game frame (2026-12-18: the "3 pipelines ≥100 ms" verdict
/// was frame 0).
pub const FIRST_GAME_FRAME: u64 = 2;

/// The frame numbers flagged loading in the view.
fn loading_frames(view: &View<'_>) -> BTreeSet<u64> {
    view.frames.iter().filter(|f| f.get(Col::Flags) & flags::LOADING != 0).map(|f| f.frame()).collect()
}

fn left_out(frame: u64, loading: &BTreeSet<u64>) -> bool {
    frame < FIRST_GAME_FRAME || loading.contains(&frame)
}

/// Every pipeline seen in compile or wait events in game frames, slowest
/// (compile + wait) first.
pub fn pipelines(view: &View<'_>) -> Vec<PipelineRow> {
    let loading = loading_frames(view);
    let mut rows: BTreeMap<u64, PipelineRow> = BTreeMap::new();
    for e in view.events {
        let compile = e.kind == EventKind::PipelineCompile as u16;
        if !compile && e.kind != EventKind::PipelineWait as u16 {
            continue;
        }
        if left_out(e.frame as u64, &loading) {
            continue;
        }
        let r = rows
            .entry(e.p[0])
            .or_insert_with(|| PipelineRow { hash: e.p[0], first: (e.us, e.frame as u64), ..PipelineRow::default() });
        if compile {
            r.compiles += 1;
            r.compile_us += e.p[1];
            r.slowest_us = r.slowest_us.max(e.p[1]);
            r.fresh += (e.p[3] != 0) as u64;
        } else {
            r.waits += 1;
            r.wait_us += e.p[1];
            r.draws_skipped += e.p[2];
        }
        if r.events.len() < 8 {
            r.events.push(e.id);
        }
    }
    let mut out: Vec<PipelineRow> = rows.into_values().collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.wait_us + r.compile_us));
    out
}

fn ms(us: u64) -> f64 {
    us as f64 / 1e3
}

/// The detector.
pub fn compile_stalls(view: &View<'_>) -> Vec<Verdict> {
    let mut out = Vec::new();
    let rows = pipelines(view);
    let hitches = hitch::attribute(view);

    // Hitches with compiling in their frame.
    let mut with: Vec<(&hitch::Hitch, u64, u64, u64)> = Vec::new(); // hitch, compiled, compile µs, wait µs
    let loading = loading_frames(view);
    for h in &hitches {
        let f = &view.frames[h.index];
        if left_out(h.frame, &loading) {
            continue;
        }
        let evs = hitch::frame_events(view.frames, h.index, view.events);
        let ev_compiles = evs.iter().filter(|e| e.kind == EventKind::PipelineCompile as u16).count() as u64;
        let ev_compile_us: u64 =
            evs.iter().filter(|e| e.kind == EventKind::PipelineCompile as u16).map(|e| e.p[1]).sum();
        let wait_us: u64 = evs.iter().filter(|e| e.kind == EventKind::PipelineWait as u16).map(|e| e.p[1]).sum();
        let compiled = f.get(Col::ShadersCompiled).max(ev_compiles);
        let compile_us = f.get(Col::CompileUs).max(ev_compile_us);
        if compiled > 0 || wait_us > 0 {
            with.push((h, compiled, compile_us, wait_us));
        }
    }
    if !with.is_empty() {
        let n = with.len();
        let blamed = with.iter().filter(|w| w.0.cause == hitch::Cause::Compile).count();
        let worst = with.iter().map(|w| w.0.frame_us).max().unwrap_or(0);
        let sev = if blamed >= 3 || worst >= 100_000 { Severity::Problem } else { Severity::Warning };
        let mut v = Verdict::new(
            sev,
            format!(
                "{n} of {} hitches came with shader compiling ({blamed} mainly from it)",
                hitches.len()
            ),
        );
        let compiled: u64 = with.iter().map(|w| w.1).sum();
        let cus: u64 = with.iter().map(|w| w.2).sum();
        let wus: u64 = with.iter().map(|w| w.3).sum();
        v.what = format!(
            "{compiled} pipelines compiled in those frames ({:.0} ms compiling, {:.0} ms of draws waiting); the worst frame {:.1} ms.",
            ms(cus),
            ms(wus),
            ms(worst)
        );
        v.cause = if blamed * 2 >= n {
            "pipelines compiled while the frame needed them: the frame waited for the compiler".into()
        } else {
            "compiling happened in these frames but other causes weighed more (see the hitch verdicts)".into()
        };
        v.confidence = if n > 0 { (0.4 + 0.5 * blamed as f32 / n as f32).min(0.9) } else { 0.0 };
        v.frames = (with.iter().map(|w| w.0.frame).min().unwrap_or(0), with.iter().map(|w| w.0.frame).max().unwrap_or(0));
        v.us = (with.iter().map(|w| w.0.us).min().unwrap_or(0), with.iter().map(|w| w.0.us).max().unwrap_or(0));
        let mut worst_rows: Vec<_> = with.iter().collect();
        worst_rows.sort_by_key(|w| std::cmp::Reverse(w.0.frame_us));
        for w in worst_rows.iter().take(WORST) {
            v.events.extend(&w.0.events);
            v.steps.push(Step {
                us: w.0.us,
                frame: w.0.frame,
                text: format!(
                    "frame {} {:.1} ms: {} compiled ({:.1} ms), waits {:.1} ms; hitch cause {}",
                    w.0.frame,
                    ms(w.0.frame_us),
                    w.1,
                    ms(w.2),
                    ms(w.3),
                    w.0.cause.name()
                ),
            });
        }
        v.steps.sort_by_key(|s| s.us);
        if view.frames.iter().all(|f| f.get(Col::ShadersCompiled) == 0 && f.get(Col::CompileUs) == 0) {
            v.missing.push("shaders_compiled / compile_us columns never recorded (events only)".into());
        }
        if rows.is_empty() {
            v.missing.push("PipelineCompile / PipelineWait events (which pipelines)".into());
        }
        v.next.push("MUD_PIPELINE_BLOBS=1 keeps each pipeline in its own file (no library saves)".into());
        v.next.push("Drive the same place again: a warm cache should not hitch there; if it still does, the pipelines are not kept".into());
        v.key = "compile:hitches".into();
        out.push(v);
    }

    // Single slow compiles and long waits per pipeline.
    let slow: Vec<&PipelineRow> =
        rows.iter().filter(|r| r.slowest_us >= SLOW_COMPILE_US || r.wait_us >= SLOW_COMPILE_US).collect();
    if !slow.is_empty() {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "{} pipeline{} took {:.0} ms or more to compile or wait for",
                slow.len(),
                if slow.len() == 1 { "" } else { "s" },
                ms(SLOW_COMPILE_US)
            ),
        );
        let total: u64 = rows.iter().map(|r| r.compiles).sum();
        let fresh: u64 = rows.iter().map(|r| r.fresh).sum();
        v.what = format!(
            "{total} compiles of {} pipelines ({fresh} not in the cache); the slowest: {}.",
            rows.len(),
            slow.iter().take(3).map(|r| format!("{:#x} {:.0} ms", r.hash, ms(r.slowest_us.max(r.wait_us)))).collect::<Vec<_>>().join(", ")
        );
        v.cause = if fresh * 2 >= total.max(1) {
            "pipelines not in the cache compiled on first use".into()
        } else {
            "pipelines compiled again although cached (cache not kept or refused)".into()
        };
        v.confidence = 0.7;
        v.us = (slow.iter().map(|r| r.first.0).min().unwrap_or(0), slow.iter().map(|r| r.first.0).max().unwrap_or(0));
        v.frames = (slow.iter().map(|r| r.first.1).min().unwrap_or(0), slow.iter().map(|r| r.first.1).max().unwrap_or(0));
        for r in slow.iter().take(WORST) {
            v.events.extend(&r.events);
            v.steps.push(Step {
                us: r.first.0,
                frame: r.first.1,
                text: format!(
                    "pipeline {:#x}: {} compiles (slowest {:.1} ms, {} fresh), {} waits {:.1} ms, {} draws skipped",
                    r.hash,
                    r.compiles,
                    ms(r.slowest_us),
                    r.fresh,
                    r.waits,
                    ms(r.wait_us),
                    r.draws_skipped
                ),
            });
        }
        v.steps.sort_by_key(|s| s.us);
        v.next.push("MUD_PIPELINE_BLOBS=1; warm these pipelines before driving".into());
        v.key = "compile:slow_pipelines".into();
        out.push(v);
    }

    // Draws left out while pipelines were being made.
    let skipped: Vec<&crate::schema::FrameRec> =
        view.frames.iter().filter(|f| f.get(Col::SkipBeingMade) > 0 && !left_out(f.frame(), &loading)).collect();
    let draws: u64 = skipped.iter().map(|f| f.get(Col::SkipBeingMade)).sum();
    if skipped.len() >= 2 && draws >= 10 {
        let mut v = Verdict::new(
            Severity::Info,
            format!("{draws} draws left out over {} frames while their pipelines were being made", skipped.len()),
        );
        v.what = format!(
            "Draws whose pipeline was not ready were skipped (objects missing for a moment) in {} frames, {draws} draws in all, the most {} in one frame.",
            skipped.len(),
            skipped.iter().map(|f| f.get(Col::SkipBeingMade)).max().unwrap_or(0)
        );
        v.cause = "pipelines still compiling when first drawn".into();
        v.confidence = 0.9;
        v.frames = (skipped[0].frame(), skipped[skipped.len() - 1].frame());
        v.us = (skipped[0].time_us(), skipped[skipped.len() - 1].time_us());
        v.next.push("MUD_PIPELINE_MAKE_HERE=1 (default) puts waited-for pipelines first; warm the cache".into());
        v.key = "compile:draws_skipped".into();
        out.push(v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::schema::{EventRec, FrameRec};

    fn frames(n: usize) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, i as u64);
                f.set(Col::TimeUs, 1_000 + i as u64 * 16_667);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::CardUs, 9_000);
                f
            })
            .collect()
    }

    fn ev(id: u64, us: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us, frame: (us / 16_667) as u32, kind: kind as u16, p, ..EventRec::default() }
    }

    /// Frame 0/1 and loading frames are not compile stalls (2026-12-18).
    #[test]
    fn the_start_and_loading_screens_are_left_out() {
        let mut f = frames(400);
        f[1].set(Col::FrameUs, 900_000);
        f[1].set(Col::CompileUs, 880_000);
        f[1].set(Col::ShadersCompiled, 14);
        f[250].set(Col::Flags, flags::LOADING);
        f[250].set(Col::SkipBeingMade, 40);
        f[251].set(Col::Flags, flags::LOADING);
        f[251].set(Col::SkipBeingMade, 40);
        let e = vec![
            EventRec { id: 1, us: 10, frame: 0, kind: EventKind::PipelineCompile as u16, p: [0xa, 400_000, 1, 1], ..EventRec::default() },
            EventRec { id: 2, us: 20, frame: 1, kind: EventKind::PipelineCompile as u16, p: [0xb, 300_000, 1, 1], ..EventRec::default() },
            EventRec { id: 3, us: f[250].time_us(), frame: 250, kind: EventKind::PipelineCompile as u16, p: [0xc, 200_000, 1, 1], ..EventRec::default() },
        ];
        let view = View { frames: &f, events: &e, history: &[], source: Source::None, online: false };
        assert!(pipelines(&view).is_empty());
        assert!(compile_stalls(&view).is_empty(), "{:#?}", compile_stalls(&view));
    }

    #[test]
    fn compile_hitches_and_slow_pipelines() {
        let mut f = frames(400);
        f[100].set(Col::FrameUs, 140_000);
        f[100].set(Col::ShadersCompiled, 2);
        f[100].set(Col::CompileUs, 120_000);
        f[200].set(Col::FrameUs, 70_000);
        f[200].set(Col::CardUs, 72_000);
        f[300].set(Col::SkipBeingMade, 20);
        f[301].set(Col::SkipBeingMade, 5);
        let t = f[100].time_us();
        let e = vec![
            ev(1, t - 3_000, EventKind::PipelineCompile, [0xfeed, 118_000, 1, 1]),
            ev(2, t - 2_000, EventKind::PipelineWait, [0xfeed, 110_000, 30, 0]),
            ev(3, t + 900_000, EventKind::PipelineCompile, [0xbeef, 2_000, 1, 0]),
        ];
        let view = View { frames: &f, events: &e, history: &[], source: Source::None, online: false };
        let rows = pipelines(&view);
        assert_eq!(rows[0].hash, 0xfeed);
        assert_eq!((rows[0].compiles, rows[0].waits, rows[0].draws_skipped), (1, 1, 30));
        let v = compile_stalls(&view);
        let keys: Vec<&str> = v.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(keys, ["compile:hitches", "compile:slow_pipelines", "compile:draws_skipped"]);
        assert!(v[0].title.starts_with("1 of 2 hitches"), "{}", v[0].title);
        assert_eq!(v[0].frames, (100, 100));
        assert!(v[1].what.contains("0xfeed"), "{}", v[1].what);
        assert!(v[2].title.starts_with("25 draws"), "{}", v[2].title);
    }

    #[test]
    fn quiet_runs_say_nothing() {
        let f = frames(300);
        let view = View { frames: &f, events: &[], history: &[], source: Source::None, online: false };
        assert!(compile_stalls(&view).is_empty());
    }
}
