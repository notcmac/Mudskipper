//! The RT accuracy lane's readings (2026-12-18, schema 3, codes 160-179):
//! - [`distant_probe`]: the distant shadow's probe (`MUD_RT_DISTANT_PROBE`,
//!   code [`PROBE`]): its P hits in the 40-60 m row, by how far short of
//!   the ray's end they lie in margin units (2 t min): mostly at 0.5-4 says
//!   precision (the receiver hits itself: a depth-scaled margin,
//!   `MUD_RT_DISTANT_MARGIN`), mostly at 8 or more says geometry or level of
//!   detail;
//! - [`gi_facing`]: the GI programs' candidate hits by face
//!   (`MUD_RT_FACING_COUNT`, code [`FACING`]);
//! - [`rt_build`] (lane rtacc-5d, 2026-12-19): the replacements' build from
//!   the RT accuracy bits, and whether both confirmed fixes (f22a keep, the
//!   distant margin) were on.

use super::{Severity, Step, Verdict, View};
use crate::schema::EventRec;

/// The distant shadow probe's event code: p0 P hits, p1 of them on front
/// faces, p2 the 40-60 m row's hits at 0.5-4 margin units << 32 | those at
/// 8 or more, p3 that row's hits << 32 | `cb[13].x`'s bits.
pub const PROBE: u16 = 160;

/// The GI facing counts' event code: p0 front-face hits, p1 back-face
/// hits, p2 b58e's front << 32 | back, p3 3592's.
pub const FACING: u16 = 161;

fn of(view: &View<'_>, code: u16) -> Vec<EventRec> {
    view.events.iter().filter(|e| e.kind_code() == code).copied().collect()
}

fn hi(v: u64) -> u64 {
    v >> 32
}

fn lo(v: u64) -> u64 {
    v & 0xFFFF_FFFF
}

/// The distant shadow's probe, summed over the run.
pub fn distant_probe(view: &View<'_>) -> Vec<Verdict> {
    let ev = of(view, PROBE);
    let (Some(a), Some(b)) = (ev.first(), ev.last()) else { return Vec::new() };
    let hits: u64 = ev.iter().map(|e| e.p[0]).sum();
    let front: u64 = ev.iter().map(|e| e.p[1]).sum();
    let near: u64 = ev.iter().map(|e| hi(e.p[2])).sum();
    let far: u64 = ev.iter().map(|e| lo(e.p[2])).sum();
    let row: u64 = ev.iter().map(|e| hi(e.p[3])).sum();
    let cb = f32::from_bits(lo(b.p[3]) as u32);
    let pct = |n: u64, of: u64| if of == 0 { 0.0 } else { 100.0 * n as f64 / of as f64 };
    let (cause, confidence) = if row < 100 {
        ("too few P hits 40-60 m from the camera to say (stand where the band shows)".to_owned(), 0.2)
    } else if near * 2 > row {
        ("precision: most 40-60 m hits lie 0.5-4 margin units short of the ray's end, the receiver hitting itself; \
          a depth-scaled margin (MUD_RT_DISTANT_MARGIN) should remove the band"
            .to_owned(), 0.7)
    } else if far * 2 > row {
        ("geometry or level of detail: most 40-60 m hits lie 8 or more margin units short of the end; compare the \
          structures' level of detail with the raster's (bvhQuality 3 as a probe)"
            .to_owned(), 0.6)
    } else {
        ("mixed: neither class holds most 40-60 m hits".to_owned(), 0.3)
    };
    let mut v = Verdict::new(Severity::Info, format!("Distant shadow probe: {hits} P hits, {row} at 40-60 m"));
    v.what = format!(
        "{} readings: {hits} P hits, {front} on front faces ({:.0}%); 40-60 m row {row}: {near} at 0.5-4 margin units \
         ({:.0}%), {far} at 8 or more ({:.0}%); cb[13].x {cb:.4e}.",
        ev.len(),
        pct(front, hits),
        pct(near, row),
        pct(far, row)
    );
    v.cause = cause;
    v.confidence = confidence;
    v.frames = (u64::from(a.frame), u64::from(b.frame));
    v.us = (a.us, b.us);
    v.events = vec![a.id, b.id];
    v.steps.push(Step { us: a.us, frame: u64::from(a.frame), text: "first probe reading".into() });
    if let Some(note) = view.note(b.id) {
        v.steps.push(Step { us: b.us, frame: u64::from(b.frame), text: format!("last: {note}") });
    }
    v.next.push("Read the host traced lines' 'distant shadow P rays' histogram; the margin (MUD_RT_DISTANT_MARGIN=1, off by default: it brings black blotches in shade) removes the band".into());
    v.key = "rtacc:distant_probe".into();
    vec![v]
}

/// The GI programs' facing counts, summed over the run.
pub fn gi_facing(view: &View<'_>) -> Vec<Verdict> {
    let ev = of(view, FACING);
    let (Some(a), Some(b)) = (ev.first(), ev.last()) else { return Vec::new() };
    let front: u64 = ev.iter().map(|e| e.p[0]).sum();
    let back: u64 = ev.iter().map(|e| e.p[1]).sum();
    let share = if front + back == 0 { 0.0 } else { 100.0 * front as f64 / (front + back) as f64 };
    let by = |f: fn(&EventRec) -> u64| -> (u64, u64) { (ev.iter().map(|e| hi(f(e))).sum(), ev.iter().map(|e| lo(f(e))).sum()) };
    let (b58e, b3592) = (by(|e| e.p[2]), by(|e| e.p[3]));
    let mut v = Verdict::new(Severity::Info, format!("GI rays' facing: {share:.0}% of candidate hits on front faces"));
    v.what = format!(
        "{} readings: {front} front-face and {back} back-face candidate hits beyond t 0.05 (b58e {}/{}, 3592 {}/{}).",
        ev.len(),
        b58e.0,
        b58e.1,
        b3592.0,
        b3592.1
    );
    v.cause = if share >= 50.0 {
        "most GI hits are on front faces: the packed triangles face as the console's (under the default reading)".into()
    } else {
        "most GI hits are on back faces: the packed triangles may face the other way from the console's".into()
    };
    v.confidence = 0.5;
    v.frames = (u64::from(a.frame), u64::from(b.frame));
    v.us = (a.us, b.us);
    v.events = vec![a.id, b.id];
    v.key = "rtacc:gi_facing".into();
    vec![v]
}

/// The GI rays' self-hit probe's event code (lane rtacc-5c, 2026-12-18,
/// `MUD_RT_SELFHIT_PROBE`): p0 rays, p1 hits, p2 hits under 16 float steps
/// of the ray's origin, p3 rays with a NaN or infinite part << 32 | the
/// origin's largest coordinate's bits.
pub const SELFHIT: u16 = 162;

/// The GI rays' self-hit probe, summed over the run (lane rtacc-5c): the
/// share of hits within 16 float steps of the origin says whether the rays
/// hit the surface they leave (the blotches' suspect 2), and rays with a
/// NaN or infinite part are a defect of their own.
pub fn gi_selfhit(view: &View<'_>) -> Vec<Verdict> {
    let ev = of(view, SELFHIT);
    let (Some(a), Some(b)) = (ev.first(), ev.last()) else { return Vec::new() };
    let rays: u64 = ev.iter().map(|e| e.p[0]).sum();
    let hits: u64 = ev.iter().map(|e| e.p[1]).sum();
    let near: u64 = ev.iter().map(|e| e.p[2]).sum();
    let bad: u64 = ev.iter().map(|e| hi(e.p[3])).sum();
    let extent = f32::from_bits(lo(b.p[3]) as u32);
    let pct = if hits == 0 { 0.0 } else { 100.0 * near as f64 / hits as f64 };
    let (severity, cause, confidence) = if hits < 1000 {
        (Severity::Info, "too few GI hits to say (stand outdoors in shade at noon)".to_owned(), 0.2)
    } else if near * 10 >= hits {
        (
            Severity::Warning,
            "self-hits: 10% or more of the GI hits lie within 16 float steps of the ray's origin, the rays hitting the \
             surface they leave; A/B MUD_RT_TMIN=ulp (TMin 1e-3 or 16 float steps of the origin) in shade"
                .to_owned(),
            0.6,
        )
    } else if near * 100 >= hits {
        (Severity::Info, "some self-hits: 1-10% of the GI hits lie within 16 float steps of the origin".to_owned(), 0.4)
    } else {
        (
            Severity::Info,
            "no self-hit class: under 1% of the GI hits lie within 16 float steps of the origin; the blotches are \
             not the TMin's"
                .to_owned(),
            0.6,
        )
    };
    let severity = if bad > 0 { Severity::Warning.max(severity) } else { severity };
    let mut v = Verdict::new(severity, format!("GI self-hits: {pct:.1}% of {hits} hits within 16 float steps"));
    v.what = format!(
        "{} readings: {rays} GI rays (b58e, 3592, f22a), {hits} hits, {near} within 16 float steps of the origin; {bad} \
         rays with a NaN or infinite part; the origin's largest coordinate lately {extent:.1}.",
        ev.len()
    );
    v.cause = cause;
    v.confidence = confidence;
    v.frames = (u64::from(a.frame), u64::from(b.frame));
    v.us = (a.us, b.us);
    v.events = vec![a.id, b.id];
    if let Some(note) = view.note(b.id) {
        v.steps.push(Step { us: b.us, frame: u64::from(b.frame), text: format!("last: {note}") });
    }
    v.next.push("Read the host traced lines' 'GI rays (MUD_RT_SELFHIT_PROBE)' buckets; A/B MUD_RT_TMIN=ulp in shade at noon".into());
    v.key = "rtacc:gi_selfhit".into();
    vec![v]
}

/// Distant P rays traced with no length (lane rtacc-5c): with
/// `MUD_RT_DISTANT_MARGIN` a ray whose margin reached its t min traces
/// nothing, so the margin would cut shadow there.
pub fn distant_no_length(view: &View<'_>) -> Vec<Verdict> {
    use crate::schema::Col;
    let mut n = 0u64;
    let (mut first, mut last) = (None, None);
    for f in view.frames {
        let c = f[Col::RtAccDistantNoLength];
        if c > 0 {
            n += c;
            let at = f[Col::Frame];
            first.get_or_insert(at);
            last = Some(at);
        }
    }
    let (Some(a), Some(b)) = (first, last) else { return Vec::new() };
    let mut v = Verdict::new(Severity::Warning, format!("Distant shadow: {n} P rays traced with no length"));
    v.what = format!("{n} of the distant shadow's P rays had t max <= t min (frames {a}-{b}): they cannot hit anything.");
    v.cause = "a margin (MUD_RT_DISTANT_MARGIN) as long as the ray's room, or a source's own empty ray; shadow is lost there".into();
    v.confidence = 0.7;
    v.frames = (a, b);
    v.key = "rtacc:distant_no_length".into();
    vec![v]
}

/// The replacements' build named from the RT accuracy bits (lane rtacc-5d,
/// 2026-12-19): 2 the margin, 8 f22a kept, 16 the distant shadow turned
/// over, 64 the ulp TMin.
pub fn build_of(bits: u64) -> &'static str {
    match (bits & 2 != 0, bits & 8 != 0) {
        // (Lane rt-d5: the margin over the turned-over distant shadow.)
        (true, true) if bits & 16 != 0 => "wide-tmin3-keep-front-margin",
        (true, true) => "wide-tmin3-keep-margin",
        (true, false) => "wide-tmin3-margin",
        (false, true) => "wide-tmin3-keep or wide-keep",
        (false, false) if bits & 64 != 0 => "wide-tmin3-ulp",
        (false, false) if bits & 16 != 0 => "a build with the distant shadow turned over (wide-tmin3, wide-front, ...)",
        (false, false) => "a build with neither fix (wide-tmin3-back, wide, ...)",
    }
}

/// Which of the two user-confirmed RT accuracy fixes the run's ray tracing
/// build had (lane rtacc-5d, 2026-12-19; [`Col::RtAccBits`](crate::schema::Col)):
/// the keep by default (`wide-tmin3-keep`, the user's drive 4: f22a's kept
/// miss distance, `MUD_RT_UNDEF_KEEP`, against the shade blotches); the
/// distant shadow's margin (`MUD_RT_DISTANT_MARGIN`, against the 40-60 m
/// band) is off by default since drives 6-7 showed black blotches in shade
/// with it. A warning without the keep, or with the margin (its blotches). Nothing where the
/// bits stayed 0 (no host ray tracing, or a plain build).
pub fn rt_build(view: &View<'_>) -> Vec<Verdict> {
    use crate::schema::Col;
    let mut seen: Vec<(u64, u64)> = Vec::new();
    for f in view.frames {
        let bits = f[Col::RtAccBits] & (2 | 8 | 16 | 64);
        if bits != 0 && seen.last().is_none_or(|&(b, _)| b != bits) {
            seen.push((bits, f[Col::Frame]));
        }
    }
    let Some(&(bits, at)) = seen.last() else { return Vec::new() };
    let first = seen.first().map_or(at, |s| s.1);
    let build = build_of(bits);
    let (keep, margin) = (bits & 8 != 0, bits & 2 != 0);
    let severity = if keep && !margin { Severity::Info } else { Severity::Warning };
    let mut v = Verdict::new(severity, format!("RT build: {build}"));
    v.what = format!(
        "The replacements' build was {build} (RT accuracy bits {bits:#x} from frame {at}): f22a keep {}, distant margin {}.",
        if keep { "on" } else { "off" },
        if margin { "on" } else { "off" }
    );
    v.cause = match (keep, margin) {
        (true, true) => "the margin is on (MUD_RT_DISTANT_MARGIN): no 40-60 m band, but black blotches in shade (user drives 6-7)".into(),
        (false, true) => "MUD_RT_UNDEF_KEEP off (or no build for the TMin): the shade blotches may be back".into(),
        (true, false) => "the default (drive 4's build): no shade blotches; the 40-60 m bridge band shows (the margin that removes it blotches the shade)".into(),
        (false, false) => "neither fix: the shade blotches and the 40-60 m band may be back".into(),
    };
    v.confidence = 0.9;
    v.frames = (first, at);
    if seen.len() > 1 {
        v.steps.push(Step { us: 0, frame: first, text: format!("{} build changes in the run", seen.len() - 1) });
    }
    if !keep || margin {
        v.next.push("Run with no MUD_RT_UNDEF_KEEP / MUD_RT_DISTANT_MARGIN / MUD_RT_TMIN for the default build (keep, no margin)".into());
    }
    v.key = "rtacc:rt_build".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;

    fn ev(id: u64, kind: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind, aux: 0, text: 0, thread: 0, p }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn the_probe_says_precision_or_geometry() {
        assert!(distant_probe(&view(&[])).is_empty());
        let cb = u64::from(7.3e-4f32.to_bits());
        let e = [ev(1, PROBE, [1000, 10, (400 << 32) | 50, (600 << 32) | cb]), ev(2, PROBE, [500, 5, 200 << 32, (300 << 32) | cb])];
        let v = distant_probe(&view(&e));
        assert_eq!(v.len(), 1);
        assert!(v[0].cause.starts_with("precision"), "{}", v[0].cause);
        assert!(v[0].what.contains("1500 P hits, 15 on front faces") && v[0].what.contains("40-60 m row 900: 600"), "{}", v[0].what);
        assert_eq!(v[0].frames, (1, 2));
        let g = [ev(3, PROBE, [1000, 0, (10 << 32) | 500, (600 << 32) | cb])];
        assert!(distant_probe(&view(&g))[0].cause.starts_with("geometry"));
        let few = [ev(4, PROBE, [10, 0, 0, (5 << 32) | cb])];
        assert!(distant_probe(&view(&few))[0].cause.starts_with("too few"));
    }

    #[test]
    fn self_hits_are_told_from_their_share() {
        assert!(gi_selfhit(&view(&[])).is_empty());
        let at = u64::from(3000.0f32.to_bits());
        let many = [ev(1, SELFHIT, [5000, 4000, 900, at]), ev(2, SELFHIT, [5000, 4000, 100, at])];
        let v = gi_selfhit(&view(&many));
        assert!(v[0].cause.starts_with("self-hits"), "{}", v[0].cause);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("10000 GI rays (b58e, 3592, f22a), 8000 hits, 1000 within 16"), "{}", v[0].what);
        let none = [ev(3, SELFHIT, [5000, 4000, 10, at])];
        let v = gi_selfhit(&view(&none));
        assert!(v[0].cause.starts_with("no self-hit class"), "{}", v[0].cause);
        assert_eq!(v[0].severity, Severity::Info);
        let bad = [ev(4, SELFHIT, [5000, 4000, 10, (3 << 32) | at])];
        assert_eq!(gi_selfhit(&view(&bad))[0].severity, Severity::Warning, "rays with a NaN part");
    }

    #[test]
    fn rays_with_no_length_are_said() {
        use crate::schema::{Col, FrameRec};
        assert!(distant_no_length(&view(&[])).is_empty());
        let mut frames = [FrameRec::ZERO; 3];
        for (k, f) in frames.iter_mut().enumerate() {
            f[Col::Frame] = 10 + k as u64;
        }
        frames[1][Col::RtAccDistantNoLength] = 7;
        let vw = View { frames: &frames, events: &[], history: &[], source: Source::None, online: false };
        let v = distant_no_length(&vw);
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("7 P rays"), "{}", v[0].title);
        assert_eq!(v[0].frames, (11, 11));
    }

    #[test]
    fn the_build_is_named_from_the_bits() {
        use crate::schema::{Col, FrameRec};
        assert_eq!(build_of(2 | 8), "wide-tmin3-keep-margin");
        assert_eq!(build_of(2 | 8 | 16), "wide-tmin3-keep-front-margin");
        assert_eq!(build_of(2 | 1), "wide-tmin3-margin");
        assert!(build_of(8 | 16).starts_with("wide-tmin3-keep"));
        let mut frames = [FrameRec::ZERO; 3];
        for (k, f) in frames.iter_mut().enumerate() {
            f[Col::Frame] = 10 + k as u64;
        }
        let vw = |f: &[FrameRec]| rt_build(&View { frames: f, events: &[], history: &[], source: Source::None, online: false });
        assert!(vw(&frames).is_empty(), "no ray tracing: nothing");
        frames[1][Col::RtAccBits] = 2 | 8 | 4;
        frames[2][Col::RtAccBits] = 2 | 8;
        let v = vw(&frames);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "the margin blotches the shade");
        assert_eq!(v[0].title, "RT build: wide-tmin3-keep-margin");
        frames[1][Col::RtAccBits] = 8 | 16;
        frames[2][Col::RtAccBits] = 8 | 16;
        let v = vw(&frames);
        assert_eq!(v[0].severity, Severity::Info, "the default: drive 4's build");
        frames[1][Col::RtAccBits] = 2;
        frames[2][Col::RtAccBits] = 2;
        let v = vw(&frames);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("MUD_RT_UNDEF_KEEP off"), "{}", v[0].cause);
    }

    #[test]
    fn the_facing_share_is_said() {
        assert!(gi_facing(&view(&[])).is_empty());
        let e = [ev(1, FACING, [600, 300, (400 << 32) | 200, (200 << 32) | 100])];
        let v = gi_facing(&view(&e));
        assert!(v[0].title.contains("67%"), "{}", v[0].title);
        assert!(v[0].what.contains("b58e 400/200, 3592 200/100"), "{}", v[0].what);
    }
}
