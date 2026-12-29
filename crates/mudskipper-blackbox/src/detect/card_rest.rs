//! Lane rw-cardrest (2026-12-20): what the card's "rest" (the title's timed
//! time in no family and no pass) and "ours" (our own work on the card) are,
//! from the costs windows' `card_part` (305) and `card_rest_program` (306)
//! events while `MUD_SHADER_COSTS` measured.

use super::{Severity, Verdict, View};
use crate::report::bench::parts_ms;
use crate::schema::{EventKind, card_parts};

/// How many of the rest's programs the verdict names.
const PROGRAMS_SHOWN: usize = 12;

/// One info verdict while the costs were measured: the rest and ours by
/// part (ms a frame, the windows weighted by their frames), the largest
/// first, and the rest's costliest programs by name (their mean over the
/// windows that named them, weighted by those windows' frames).
pub fn card_rest_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::CardPart).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let parts = parts_ms(events.iter().copied());
    if parts.is_empty() {
        return Vec::new();
    }
    let listed = |range: std::ops::Range<usize>| {
        let mut p: Vec<(usize, f64)> = range.map(|i| (i, parts[i].1)).filter(|p| p.1 >= 0.005).collect();
        p.sort_by(|a, b| b.1.total_cmp(&a.1));
        let total: f64 = p.iter().map(|p| p.1).sum();
        let text: Vec<String> = p.iter().map(|(i, ms)| format!("{} {ms:.2}", card_parts::LABELS[*i])).collect();
        (total, p.first().copied(), text)
    };
    let (rest, rest_top, rest_text) = listed(0..card_parts::OURS_FIRST);
    let (ours, ours_top, ours_text) = listed(card_parts::OURS_FIRST..card_parts::NAMES.len());
    let name = |p: Option<(usize, f64)>| p.map_or("none".to_owned(), |(i, ms)| format!("{} {ms:.2}", card_parts::NAMES[i]));
    let mut v = Verdict::new(
        Severity::Info,
        format!("the card's rest {rest:.2} ms a frame (largest {}), ours {ours:.2} ms (largest {})", name(rest_top), name(ours_top)),
    );
    // (The rest's programs by name over the windows.)
    let programs: Vec<_> = view.events_of(EventKind::CardRestProgram).collect();
    let mut by: Vec<(&str, u64, u64, usize)> = Vec::new();
    for e in &programs {
        let n = view.string(e.text_id()).unwrap_or("(name not kept)");
        let part = usize::try_from(e.p[2]).unwrap_or(usize::MAX);
        match by.iter_mut().find(|b| b.0 == n) {
            Some(b) => {
                b.1 += e.p[0] * e.p[3];
                b.2 += e.p[1] * e.p[3];
            }
            None => by.push((n, e.p[0] * e.p[3], e.p[1] * e.p[3], part)),
        }
    }
    let frames = measured_frames(&events);
    by.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let named: Vec<String> = by
        .iter()
        .take(PROGRAMS_SHOWN)
        .map(|(n, us, c, part)| {
            format!(
                "{n} {:.2} ({:.0} a frame, {})",
                *us as f64 / frames as f64 / 1000.0,
                *c as f64 / frames as f64 / 10.0,
                card_parts::NAMES.get(*part).copied().unwrap_or("?")
            )
        })
        .collect();
    v.what = format!(
        "Over {frames} measured frames, the title's rest by part: {}; ours by part: {}; the rest's costliest programs: {}.",
        if rest_text.is_empty() { "none".into() } else { rest_text.join(", ") },
        if ours_text.is_empty() { "none".into() } else { ours_text.join(", ") },
        if named.is_empty() { "not named (timing level 1, or no window named them)".into() } else { named.join(", ") },
    );
    // (o66-measure T14-P4: with the order 66 measurement build on, an AMD card's, the split again
    // over the world's windows only; loading and menu windows hold most frames and skew it.)
    if view.meta("speed.CMAC_AMD_O66_MEASURE") == Some("on")
        && let Some(world) = world_split(&events)
    {
        v.what.push(' ');
        v.what.push_str(&world);
    }
    v.cause = "MUD_SHADER_COSTS was on: the rest is the title's programs no family or pass of host::costs names (by name parts: \
               vegetation and impostors, position-only draws, material masks, luminance, ambient occlusion, visibility buffers; \
               the others by kind), ours our own timed pairs by what they are"
        .into();
    v.confidence = 0.9;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.next.push("compare the bench's rest_* and ours_* passes by side (bench.ps1 -InLaunch <switch> with MUD_SHADER_COSTS=1)".into());
    v.key = "speed:card_rest_split".into();
    vec![v]
}

/// A world window by the c11 judge's rule: fewer than this many frames (loading windows hold
/// 3,000 and more) ...
const WORLD_FRAMES_UNDER: u64 = 450;
/// ... and over this many µs of timed card work a frame.
const WORLD_CARD_US_OVER: u64 = 5000;

/// The windows of `events` (`card_part`, grouped as [`parts_ms`] groups them: parts within 8
/// frames of the last are one window's). Pure.
fn windows<'a>(events: &[&'a crate::schema::EventRec]) -> Vec<Vec<&'a crate::schema::EventRec>> {
    let mut out: Vec<Vec<&crate::schema::EventRec>> = Vec::new();
    let mut last = None::<u32>;
    for &e in events {
        if last.is_none_or(|f| e.frame > f + 8) {
            out.push(Vec::new());
        }
        if let Some(w) = out.last_mut() {
            w.push(e);
        }
        last = Some(e.frame);
    }
    out
}

/// o66-measure T14-P4: the rest and ours over the world windows only ([`WORLD_FRAMES_UNDER`],
/// [`WORLD_CARD_US_OVER`]), as a sentence; `None` with no world window. Pure.
pub fn world_split(events: &[&crate::schema::EventRec]) -> Option<String> {
    let all = windows(events);
    let in_world: Vec<&Vec<&crate::schema::EventRec>> = all
        .iter()
        .filter(|w| {
            let frames = w.first().map_or(0, |e| e.p[3]);
            let us: u64 = w.iter().map(|e| e.p[0]).sum();
            frames > 0 && frames < WORLD_FRAMES_UNDER && us > WORLD_CARD_US_OVER
        })
        .collect();
    let n = in_world.len();
    let world: Vec<&crate::schema::EventRec> = in_world.into_iter().flatten().copied().collect();
    let parts = parts_ms(world.iter().copied());
    if parts.is_empty() {
        return None;
    }
    let sum = |range: std::ops::Range<usize>| -> (f64, String) {
        let mut p: Vec<(usize, f64)> = range.map(|i| (i, parts[i].1)).filter(|p| p.1 >= 0.005).collect();
        p.sort_by(|a, b| b.1.total_cmp(&a.1));
        let total = p.iter().map(|p| p.1).sum();
        let text: Vec<String> = p.iter().take(6).map(|(i, ms)| format!("{} {ms:.2}", card_parts::NAMES[*i])).collect();
        (total, if text.is_empty() { "none".into() } else { text.join(", ") })
    };
    let (rest, rest_text) = sum(0..card_parts::OURS_FIRST);
    let (ours, ours_text) = sum(card_parts::OURS_FIRST..card_parts::NAMES.len());
    Some(format!(
        "Over the world windows only ({n} of {} windows, {} frames: under {WORLD_FRAMES_UNDER} frames and over \
         {:.0} ms of timed card work a frame): the rest {rest:.2} ms a frame ({rest_text}), ours {ours:.2} ms ({ours_text}).",
        all.len(),
        measured_frames(&world),
        WORLD_CARD_US_OVER as f64 / 1000.0,
    ))
}

/// The frames the `card_part` events' windows held (each window once, as
/// [`parts_ms`] counts them), at least one.
fn measured_frames(events: &[&crate::schema::EventRec]) -> u64 {
    let (mut frames, mut last) = (0u64, None::<u32>);
    for e in events {
        if last.is_none_or(|f| e.frame > f + 8) {
            frames += e.p[3];
        }
        last = Some(e.frame);
    }
    frames.max(1)
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::schema::EventRec;

    fn rec(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 20_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    #[test]
    fn the_rest_and_ours_by_part() {
        let e = [
            rec(EventKind::CardPart, 100, 0, [400, 1340, 3, 100]),
            rec(EventKind::CardPart, 100, 1, [330, 2010, 1, 100]),
            rec(EventKind::CardPart, 100, 10, [740, 10, 1, 100]),
            rec(EventKind::CardPart, 100, 13, [160, 10, 1, 100]),
            rec(EventKind::CardRestProgram, 100, 0, [400, 1340, 0, 100]),
        ];
        let v = card_rest_split(&View { frames: &[], events: &e, history: &[], source: Source::None, online: false });
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("rest 0.73") && v[0].title.contains("rest_vegetation 0.40"), "{}", v[0].title);
        assert!(v[0].title.contains("ours 0.90") && v[0].title.contains("ours_upscaler 0.74"), "{}", v[0].title);
        // (No session: the program's name is not kept, its numbers are.)
        assert!(v[0].what.contains("(name not kept) 0.40 (134 a frame, rest_vegetation)"), "{}", v[0].what);
        assert!(card_rest_split(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
    }

    /// o66-measure T14-P4: a loading window (3,000 frames) and a menu window (light card work) are
    /// left out; the world window alone is split.
    #[test]
    fn the_world_split_leaves_loading_and_menu_windows_out() {
        let e = [
            // A loading window: many frames, our upscaler light.
            rec(EventKind::CardPart, 100, 0, [6000, 10, 1, 3000]),
            rec(EventKind::CardPart, 100, 10, [100, 10, 1, 3000]),
            // A menu window: few frames, little card work.
            rec(EventKind::CardPart, 500, 0, [1000, 10, 1, 200]),
            // A world window.
            rec(EventKind::CardPart, 900, 0, [5000, 10, 1, 120]),
            rec(EventKind::CardPart, 900, 10, [820, 10, 1, 120]),
        ];
        let refs: Vec<&EventRec> = e.iter().collect();
        let s = world_split(&refs).expect("one world window");
        assert!(s.contains("(1 of 3 windows, 120 frames"), "{s}");
        assert!(s.contains("the rest 5.00 ms"), "{s}");
        assert!(s.contains("ours 0.82 ms"), "{s}");
        assert!(world_split(&refs[..3]).is_none(), "no world window");
    }
}
