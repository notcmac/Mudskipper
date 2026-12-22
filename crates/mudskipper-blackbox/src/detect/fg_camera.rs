//! Lane gdfgcam (2026-12-22): frame generation's camera from the title's
//! velocity pass in the CMAC engine (`cmac-gpu` `fgcamera`, ported from the
//! AMD engine, `MUD_FRAMEGEN_CAMERA`).
//!
//! - `fg_camera` (850), from event 850 (its last, the counts so far): the
//!   cameras read, refused, taken by the upscaler dispatch and missed.
//!   Warning when the velocity pass was seen but never made a camera (the
//!   constants' layout is not the one known: another build of the title),
//!   or when more than a fifth of the dispatches found no matching camera
//!   (frame generation then falls back to the motion vectors alone);
//!   Info otherwise.

use super::{Severity, Verdict, View};
use crate::schema::{EventKind, EventRec};

/// `fg_camera` (850).
pub fn fg_camera(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::FgCamera).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let [read, refused, taken, missed] = last.p;
    let asked = taken + missed;
    let mut v = if read == 0 && refused > 0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("frame generation's camera: the velocity pass was seen {refused} times and its constants never made a camera"),
        );
        v.cause = "the constant buffer is not the known layout (480 bytes: rotation, inverse, projection, position), most \
                   likely another build of the title, or it lay in a buffer the card owns"
            .into();
        v.confidence = 0.6;
        v.next.push("compare the velocity pass's constants (F4 draw table) with fgcamera's layout".into());
        v
    } else if asked > 0 && missed * 5 > asked {
        let mut v = Verdict::new(
            Severity::Warning,
            format!("frame generation's camera: {missed} of {asked} upscaled frames found no matching camera ({read} read)"),
        );
        v.cause = "the velocity pass's viewport or jitter differs from the upscaler dispatch's render size and jitter \
                   (dynamic resolution, or a pass drawn at another size)"
            .into();
        v.confidence = 0.5;
        v.next.push("MUD_FRAMEGEN_CAMERA=0 to rule the camera out of what frame generation shows".into());
        v
    } else if asked == 0 {
        Verdict::new(
            Severity::Info,
            format!("frame generation's camera: {read} read from the velocity pass ({refused} refused); no generator took one"),
        )
    } else {
        Verdict::new(
            Severity::Info,
            format!("frame generation's camera: {taken} of {asked} upscaled frames had their camera ({read} read, {refused} refused)"),
        )
    };
    v.what = format!(
        "cameras read {read}, refused {refused}, taken by the upscaler dispatch {taken}, missed {missed}; {} card",
        if last.aux & 1 != 0 { "an AMD" } else { "another vendor's" }
    );
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = vec![first.id, last.id];
    v.key = "gpu:fg_camera".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn ev(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000, frame: id as u32, kind: EventKind::FgCamera as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(fg_camera(&view(&[])).is_empty());
    }

    #[test]
    fn a_pass_that_never_made_a_camera_warns() {
        let v = fg_camera(&view(&[ev(1, 1, [0, 1, 0, 0]), ev(2, 1, [0, 60, 0, 40])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("seen 60 times"), "{}", v[0].title);
        assert!(v[0].what.contains("an AMD card"), "{}", v[0].what);
    }

    #[test]
    fn many_misses_warn_and_few_do_not() {
        let v = fg_camera(&view(&[ev(1, 3, [1, 0, 0, 0]), ev(2, 1, [100, 0, 70, 30])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("30 of 100"), "{}", v[0].title);
        let v = fg_camera(&view(&[ev(2, 1, [100, 0, 95, 5])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("95 of 100"), "{}", v[0].title);
    }

    #[test]
    fn read_but_never_taken_is_said() {
        let v = fg_camera(&view(&[ev(1, 0, [50, 2, 0, 0])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("no generator took one"), "{}", v[0].title);
        assert!(v[0].what.contains("another vendor's"), "{}", v[0].what);
    }
}
