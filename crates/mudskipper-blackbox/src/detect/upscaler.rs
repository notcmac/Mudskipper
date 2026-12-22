//! Lane r-fsr (2026-12-22): which FSR version the PC FidelityFX ran, the
//! versions it refused (and the fallback to another), and the upscalings
//! dispatched, failed and skipped.
//!
//! - `upscaler_version` (523), from event `upscaler_context` (637): the
//!   version asked for (`MUD_FSR_VERSION`) against the one that runs; warns
//!   when they differ (a fallback, or a substitution by the runtime).
//! - `upscaler_fallback` (524), from event `upscaler_refused` (638): the
//!   versions refused; warns on any, a problem when none was left to try
//!   (the title's context was refused: no upscaling).
//! - `upscaler_dispatches` (525), from event `upscaler_counters` (639):
//!   upscalings dispatched, failed in the runtime, skipped before it, and
//!   those with a jitter of 0,0 (a stuck jitter: no temporal detail);
//!   warns on any failed or skipped, and when most had no jitter.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// A version as the events pack it (`pack_u16x4(major, minor, patch, 1)`;
/// 0 the runtime's own pick or not known), in words.
pub fn version_text(code: u64) -> String {
    let [major, minor, patch, known] = unpack_u16x4(code);
    if known == 0 { "the runtime's own pick".into() } else { format!("FSR {major}.{minor}.{patch}") }
}

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `upscaler_version` (523).
pub fn upscaler_version(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::UpscalerContext).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let (asked, running) = (last.p[0], last.p[1]);
    let [tried, refused] = unpack_u32x2(last.p[2]);
    let [rw, rh, ow, oh] = unpack_u16x4(last.p[3]);
    let fell_back = last.aux & 1 != 0;
    // The runtime's own pick asked for first takes whatever it gives.
    let differs = fell_back || (asked != 0 && running != 0 && asked != running);
    let mut v = Verdict::new(
        if differs { Severity::Warning } else { Severity::Info },
        format!(
            "Upscaler: {} runs (asked {}); {} context(s) made, the last up to {rw}x{rh} -> {ow}x{oh}, {tried} version(s) tried, {refused} refused",
            version_text(running),
            version_text(asked),
            events.len()
        ),
    );
    v.what = "The title's upscaler context is made on the PC FidelityFX with the version MUD_FSR_VERSION asks for (3.1 by default, \
              4 for FSR 4.1.2); a refused version falls back to the runtime's own pick, then each 3.x (MUD_FSR_FALLBACK, on)."
        .into();
    v.cause = if differs {
        "the version asked for was refused or not the one that runs: the picture and the card time are the running version's".into()
    } else {
        "the version asked for runs".into()
    };
    if differs {
        v.next.push("upscaler_fallback has the refused versions and the runtime's codes; the log has the runtime's own messages".into());
    }
    v.confidence = 0.9;
    if let Some(note) = view.note(last.id) {
        v.steps.push(super::Step { us: last.us, frame: u64::from(last.frame), text: note.to_owned() });
    }
    cite(&mut v, &events);
    v.key = "upscaler:version".into();
    vec![v]
}

/// `upscaler_fallback` (524).
pub fn upscaler_fallback(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::UpscalerRefused).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let gave_up = events.iter().filter(|e| e.p[3] != 0).count();
    let live = events.iter().filter(|e| e.aux & 1 != 0).count();
    let mut names: Vec<String> = Vec::new();
    for e in &events {
        let n = format!("{} (code {})", version_text(e.p[0]), e.p[1]);
        if !names.contains(&n) {
            names.push(n);
        }
    }
    let mut v = Verdict::new(
        if gave_up > 0 { Severity::Problem } else { Severity::Warning },
        format!(
            "Upscaler: {} version(s) refused by the FidelityFX runtime ({}); {live} of them at the menu's live change, {gave_up} time(s) none was left to try",
            events.len(),
            names.join(", ")
        ),
    );
    v.what = "Each refusal is one version the runtime would not make an upscaler context of. With the fallback on, the next \
              version is tried; when none is left the title's context is refused and it does not upscale."
        .into();
    v.cause = if gave_up > 0 {
        "no offered version could be made (the fallback off, or every version refused): the title ran without upscaling".into()
    } else {
        "a version was refused and another taken in its place".into()
    };
    v.next.push("the log's 'the FidelityFX runtime says' lines give the runtime's reason".into());
    v.confidence = 0.9;
    cite(&mut v, &events);
    v.key = "upscaler:fallback".into();
    vec![v]
}

/// The share of upscalings with a jitter of 0,0 (per mille) from which the
/// jitter reads as stuck.
pub const JITTER_STUCK_PERMILLE: u64 = 500;

/// `upscaler_dispatches` (525).
pub fn upscaler_dispatches(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::UpscalerCounters).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [dispatched, failed] = unpack_u32x2(last.p[1]);
    let [skipped, still] = unpack_u32x2(last.p[2]);
    let messages = last.aux;
    let stuck = dispatched > 0 && still * 1000 >= dispatched * JITTER_STUCK_PERMILLE;
    let mut v = Verdict::new(
        if failed + skipped > 0 || stuck { Severity::Warning } else { Severity::Info },
        format!(
            "Upscaler ({}): {dispatched} upscalings dispatched, {failed} failed in the runtime, {skipped} skipped before it, \
             {still} with a jitter of 0,0; {messages} runtime message(s)",
            version_text(last.p[3])
        ),
    );
    v.what = "Each title upscaling: dispatched (recorded by the runtime, or DLSS in its place), failed (the runtime refused the \
              dispatch), skipped (no context, a texture without its host copy in its state, or sizes past the context's). A frame \
              not upscaled keeps the output it had."
        .into();
    v.cause = if stuck {
        "the jitter stays 0,0: the upscaler gets no sub-pixel offsets, so its temporal detail is lost (the title's jitter, or its query of the phase count)".into()
    } else if failed + skipped > 0 {
        "some upscalings did not run: the log's first 'FidelityFX' warning says which input".into()
    } else {
        "every upscaling ran".into()
    };
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "upscaler:dispatches".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    const FOUR: u64 = pack_u16x4(4, 1, 2, 1);
    const THREE: u64 = pack_u16x4(3, 1, 6, 1);

    #[test]
    fn nothing_without_events() {
        let e = [];
        assert!(upscaler_version(&view(&e)).is_empty());
        assert!(upscaler_fallback(&view(&e)).is_empty());
        assert!(upscaler_dispatches(&view(&e)).is_empty());
    }

    #[test]
    fn the_version_that_runs_is_told_and_a_fallback_warns() {
        let sizes = pack_u16x4(2240, 1260, 3840, 2160);
        let e = [ev(1, EventKind::UpscalerContext, 0, [THREE, THREE, pack_u32x2(1, 0), sizes])];
        let v = upscaler_version(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("Upscaler: FSR 3.1.6 runs (asked FSR 3.1.6)"), "{}", v[0].title);
        assert!(v[0].title.contains("2240x1260 -> 3840x2160"), "{}", v[0].title);
        let e = [ev(1, EventKind::UpscalerContext, 1, [FOUR, THREE, pack_u32x2(3, 2), sizes])];
        let v = upscaler_version(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("FSR 3.1.6 runs (asked FSR 4.1.2)") && v[0].title.contains("2 refused"), "{}", v[0].title);
        assert_eq!(v[0].key, "upscaler:version");
        assert_eq!(version_text(0), "the runtime's own pick");
    }

    #[test]
    fn refusals_warn_and_none_left_is_a_problem() {
        let e = [ev(1, EventKind::UpscalerRefused, 0, [FOUR, 6, 0, 0]), ev(2, EventKind::UpscalerRefused, 0, [0, 6, 1, 0])];
        let v = upscaler_fallback(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("2 version(s) refused") && v[0].title.contains("FSR 4.1.2 (code 6)"), "{}", v[0].title);
        let e = [ev(1, EventKind::UpscalerRefused, 0, [THREE, 4, 0, 1])];
        assert_eq!(upscaler_fallback(&view(&e))[0].severity, Severity::Problem);
        let e = [ev(1, EventKind::UpscalerRefused, 1, [FOUR, 4, 0, 0])];
        assert!(upscaler_fallback(&view(&e))[0].title.contains("1 of them at the menu's live change"));
    }

    #[test]
    fn dispatches_count_and_a_stuck_jitter_warns() {
        let counters = |failed, skipped, still| {
            ev(5, EventKind::UpscalerCounters, 2, [pack_u16x4(60, 0, 0, 0), pack_u32x2(600, failed), pack_u32x2(skipped, still), FOUR])
        };
        let v = upscaler_dispatches(&view(&[counters(0, 0, 3)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("Upscaler (FSR 4.1.2): 600 upscalings dispatched, 0 failed"), "{}", v[0].title);
        assert!(v[0].title.contains("2 runtime message(s)"), "{}", v[0].title);
        assert_eq!(upscaler_dispatches(&view(&[counters(1, 0, 0)]))[0].severity, Severity::Warning);
        assert_eq!(upscaler_dispatches(&view(&[counters(0, 4, 0)]))[0].severity, Severity::Warning);
        let v = upscaler_dispatches(&view(&[counters(0, 0, 300)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("jitter stays 0,0"), "{}", v[0].cause);
    }
}
