//! Lane speed-8c (plan stage 8, 2026-12-18):
//! - [`dead_tops`]: host top levels built again on their list before
//!   anything there could read the build before (`lane_speed_rt_dead_tops`),
//!   and those left out (`lane_speed_rt_dead_tops_skipped`,
//!   `MUD_RT_SKIP_DEAD_TOPS`);
//! - [`pipelines_in_world`]: host pipelines made after the world's first
//!   frame (`lane_speed_pipelines_in_world`) and of them compiled fresh
//!   (`lane_speed_pipelines_fresh_in_world`): goal 0 fresh.

use super::{Severity, Verdict, View};
use crate::schema::{Col, FrameRec};

fn sum(frames: &[FrameRec], c: Col) -> u64 {
    frames.iter().map(|f| f.get(c)).sum()
}

fn span(v: &mut Verdict, frames: &[FrameRec]) {
    if let (Some(a), Some(b)) = (frames.first(), frames.last()) {
        v.frames = (a.get(Col::Frame), b.get(Col::Frame));
        v.us = (a.get(Col::TimeUs), b.get(Col::TimeUs));
    }
}

/// One verdict (info) where top levels were built again before a read.
pub fn dead_tops(view: &View<'_>) -> Vec<Verdict> {
    let dead = sum(view.frames, Col::SpeedRtDeadTops);
    let skipped = sum(view.frames, Col::SpeedRtDeadTopsSkipped);
    if dead == 0 && skipped == 0 {
        return Vec::new();
    }
    let n = view.frames.len().max(1) as f64;
    let mut v = Verdict::new(Severity::Info, format!("{:.2} dead top-level builds a frame", dead as f64 / n));
    v.what = format!(
        "{dead} host top levels were built again on their list with no replaced program or copy there between \
         ({:.2} a frame over {} frames); {skipped} left out within a builder call (MUD_RT_SKIP_DEAD_TOPS).",
        dead as f64 / n,
        view.frames.len()
    );
    v.cause = "the title builds a top level again before its list reads it; the first build is card time no ray sees".into();
    v.confidence = 0.8;
    span(&mut v, view.frames);
    v.next.push(
        "Weigh it against the ray-tracing line's 'top levels' card ms; only builds within one call can be left out \
         exactly (MUD_RT_SKIP_DEAD_TOPS, on by default since 2026-12-19)"
            .into(),
    );
    v.key = "speed:dead_tops".into();
    vec![v]
}

/// One verdict: pipelines made in the world, a warning where any was
/// compiled fresh (a hitch the preload hold and the warm-up should have
/// taken).
pub fn pipelines_in_world(view: &View<'_>) -> Vec<Verdict> {
    let made = sum(view.frames, Col::SpeedPipelinesInWorld);
    let fresh = sum(view.frames, Col::SpeedPipelinesFreshInWorld);
    if made == 0 {
        return Vec::new();
    }
    let mut v = Verdict::new(
        if fresh > 0 { Severity::Warning } else { Severity::Info },
        format!("{made} pipelines made after the world's first frame, {fresh} compiled fresh"),
    );
    v.what = format!(
        "{made} host pipelines were made after the world's first frame; {fresh} of them neither our library nor the \
         driver's cache had (compiled fresh)."
    );
    v.cause = if fresh > 0 {
        "pipelines the warm-up and the preload hold did not make: a first use waits for the driver's compiler".into()
    } else {
        "made from our library or the driver's cache: no compile in the world".into()
    };
    v.confidence = 0.7;
    span(&mut v, view.frames);
    if fresh > 0 {
        v.next.push("Read the PipelineCompile events with path 3 after the world began; run the launcher's warm-up (Always compile pipelines)".into());
    }
    v.key = "speed:pipelines_in_world".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn frames(n: u64, f: impl Fn(&mut FrameRec)) -> Vec<FrameRec> {
        (0..n)
            .map(|i| {
                let mut r = FrameRec::ZERO;
                r.set(Col::Frame, i);
                r.set(Col::TimeUs, i * 20_000);
                f(&mut r);
                r
            })
            .collect()
    }

    fn view(f: &[FrameRec]) -> View<'_> {
        View { frames: f, events: &[], history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_counts() {
        let f = frames(10, |_| {});
        assert!(dead_tops(&view(&f)).is_empty());
        assert!(pipelines_in_world(&view(&f)).is_empty());
    }

    #[test]
    fn dead_tops_are_counted_a_frame() {
        let f = frames(10, |r| r.set(Col::SpeedRtDeadTops, 2));
        let v = dead_tops(&view(&f));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("2.00 dead"), "{}", v[0].title);
    }

    #[test]
    fn a_fresh_compile_in_the_world_is_a_warning() {
        let f = frames(10, |r| r.set(Col::SpeedPipelinesInWorld, 1));
        assert_eq!(pipelines_in_world(&view(&f))[0].severity, Severity::Info);
        let f = frames(10, |r| {
            r.set(Col::SpeedPipelinesInWorld, 1);
            r.set(Col::SpeedPipelinesFreshInWorld, u64::from(r.get(Col::Frame) == 3));
        });
        let v = pipelines_in_world(&view(&f));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("10 pipelines") && v[0].title.contains("1 compiled fresh"), "{}", v[0].title);
    }
}
