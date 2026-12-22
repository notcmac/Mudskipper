//! Lane r-gate (2026-12-22): verdicts on two measurements that gate port
//! items.
//!
//! - `stated_layouts` (503), from events 617, 618 and 620
//!   (`MUD_STATED_LAYOUTS=1`): whether the layouts the title's own barriers
//!   state are already right for our host uses of its textures, so the
//!   barrier pass-through (port list G3-19) can drop our state tracking.
//!   The gate is met when the stated layout is right for at least 99% of
//!   all uses and every exception is in our own work (uploads, upscaler,
//!   frame generation, capture, present), never where we copy a title
//!   command. Told per texture kind too, the pass-through's stages: plain
//!   colour (1), depth and twins (2), alias pool (3).
//! - `stated_layout_kinds` (504), from event 620's note: the exceptions by
//!   call site, those at title commands first.
//! - `occlusion_census` (505), from event 619: the title's occlusion
//!   queries a frame and, with `MUD_QUERY_CENSUS=1`, how many would answer 0
//!   on the card (port list G4-03: stop if none).

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The share of uses the stated layout must be right for.
const GATE_SHARE: f64 = 0.99;

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn pct(part: u64, all: u64) -> f64 {
    if all == 0 { 0.0 } else { part as f64 * 100.0 / all as f64 }
}

/// Sums of 617's fields over its events: `[checked, held, here, earlier,
/// not held, never, ranged, own]`.
fn sum_uses(events: &[&EventRec]) -> [u64; 8] {
    let mut s = [0u64; 8];
    for e in events {
        let [a, b] = unpack_u32x2(e.p[0]);
        let [c, d] = unpack_u32x2(e.p[1]);
        let [f, g] = unpack_u32x2(e.p[2]);
        let [h, i] = unpack_u32x2(e.p[3]);
        for (k, v) in [a, b, c, d, f, g, h, i].into_iter().enumerate() {
            s[k] += v;
        }
    }
    s
}

/// Sums of 618's fields: moves issued, covered, and by kind (plain, depth,
/// twin, alias pool) uses, mismatches, mismatches at title commands.
fn sum_moves(events: &[&EventRec]) -> (u64, u64, [[u64; 4]; 3]) {
    let (mut issued, mut covered, mut k) = (0, 0, [[0u64; 4]; 3]);
    for e in events {
        let [m, c] = unpack_u32x2(e.p[0]);
        issued += m;
        covered += c;
        for (row, p) in k.iter_mut().zip(&e.p[1..]) {
            for (i, n) in unpack_u16x4(*p).into_iter().enumerate() {
                row[i] += n;
            }
        }
    }
    (issued, covered, k)
}

/// Seconds the events span (at least 1).
fn seconds(events: &[&EventRec]) -> f64 {
    match (events.first(), events.last()) {
        (Some(f), Some(l)) if l.us > f.us => ((l.us - f.us) as f64 / 1e6).max(1.0),
        _ => 1.0,
    }
}

/// The texture kinds, as the pass-through's stages take them.
const KINDS: [&str; 4] = ["plain colour (stage 1)", "depth (stage 2)", "depth with a colour twin (stage 2)", "alias pool (stage 3)"];

/// Whether a kind's stage is safe: right for at least 99% of its uses and
/// no exception at a title command. Pure.
pub fn kind_safe(uses: u64, mismatches: u64, at_title: u64) -> bool {
    at_title == 0 && mismatches as f64 <= uses as f64 * (1.0 - GATE_SHARE)
}

/// `stated_layouts` (503).
pub fn stated_layouts(view: &View<'_>) -> Vec<Verdict> {
    let uses: Vec<&EventRec> = view.events_of(EventKind::StatedLayoutUse).collect();
    if uses.is_empty() {
        return Vec::new();
    }
    let moves: Vec<&EventRec> = view.events_of(EventKind::StatedLayoutMoves).collect();
    let [checked, held, here, earlier, not_held, never, ranged, own] = sum_uses(&uses);
    let (issued, covered, k) = sum_moves(&moves);
    let at_title: u64 = k[2].iter().sum();
    let right = held as f64 / checked.max(1) as f64;
    let met = right >= GATE_SHARE && at_title == 0;
    let secs = seconds(&uses);
    let stages: Vec<String> = (0..4)
        .filter(|&i| k[0][i] > 0)
        .map(|i| {
            format!(
                "{} {:.1}% right, {} exceptions at title commands: {}",
                KINDS[i],
                100.0 - pct(k[1][i], k[0][i]),
                k[2][i],
                if kind_safe(k[0][i], k[1][i], k[2][i]) { "safe" } else { "NOT safe" }
            )
        })
        .collect();
    let mut v = Verdict::new(
        if met { Severity::Info } else { Severity::Warning },
        format!(
            "the title's stated layouts were already right for {:.1}% of our host uses of its textures; {} exceptions were where we copy a title \
             command and {} in our own work: the barrier pass-through gate is {}{}",
            right * 100.0,
            at_title,
            (checked - held).saturating_sub(at_title),
            if met { "MET" } else { "NOT met" },
            if met {
                " (every exception is our own work, which keeps its own moves)".to_string()
            } else if at_title > 0 {
                " (a title command's use is not covered by the title's barriers: look at the layout mapping first)".to_string()
            } else {
                " (right for under 99% of uses)".to_string()
            },
        ),
    );
    v.what = format!(
        "{:.0} uses a second judged at their list's submission against the layout the title's own barriers last stated: {here} right as stated \
         in the same list, {earlier} as stated by a list before; {not_held} where the stated layout does not hold the use, {ranged} stated for a \
         range only, {never} never stated; {own} uses were our own work. By stage: {}. Of our {:.0} state moves a second, {:.0} ({:.0}%) were \
         already covered by the title's barriers.",
        checked as f64 / secs,
        if stages.is_empty() { "no kind told".to_string() } else { stages.join("; ") },
        issued as f64 / secs,
        covered as f64 / secs,
        pct(covered, issued)
    );
    v.cause = if met {
        "the title states the layout of the textures it uses: host state tracking for title textures can go (port G3-19, staged)".into()
    } else {
        "uses the title's barriers do not state for the whole texture: the pass-through needs moves of its own for them".into()
    };
    v.next.push("stated_layout_kinds (504) lists the exceptions by call site, those at title commands first".into());
    v.confidence = 0.85;
    cite(&mut v, &uses);
    v.key = "barriers:stated_layouts".into();
    vec![v]
}

/// `stated_layout_kinds` (504).
pub fn stated_layout_kinds(view: &View<'_>) -> Vec<Verdict> {
    let sites: Vec<&EventRec> = view.events_of(EventKind::StatedLayoutSites).collect();
    let Some(last) = sites.last() else { return Vec::new() };
    let [checked, held] = unpack_u32x2(last.p[0]);
    let [at_title, own] = unpack_u32x2(last.p[1]);
    let note = view.note(last.id).unwrap_or("the place list was not kept");
    let mut v = Verdict::new(
        if at_title > 0 { Severity::Warning } else { Severity::Info },
        format!(
            "stated-layout exceptions by call site ({} of {checked} uses since the start, {at_title} where we copy a title command): {note}",
            checked - held
        ),
    );
    v.what = format!("{own} uses since the start were our own work (uploads, upscaler, frame generation, capture, present).");
    v.cause = if at_title > 0 {
        "a mirrored title command uses a texture in a layout the title's barriers did not state".into()
    } else {
        "every exception is our own work".into()
    };
    v.confidence = 0.8;
    cite(&mut v, &sites);
    v.key = "barriers:stated_layout_kinds".into();
    vec![v]
}

/// `occlusion_census` (505).
pub fn occlusion_census(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::OcclusionCensus).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let mut s = [0u64; 8];
    let mut on = false;
    let mut frames = 0u64;
    for e in &events {
        for (i, p) in e.p.iter().enumerate() {
            let [a, b] = unpack_u32x2(*p);
            if i == 3 {
                s[6] += a;
                on |= b & 1 != 0;
            } else {
                s[2 * i] += a;
                s[2 * i + 1] += b;
            }
        }
        frames += u64::from(e.aux & crate::schema::AUX_FRAMES);
    }
    let [begun, measured, answered, zero, not_measured, cut, lost, _] = s;
    let per_frame = begun as f64 / frames.max(1) as f64;
    let title = if !on {
        format!(
            "the title asks {per_frame:.0} occlusion queries a frame ({begun} in all), every one answered visible; the census did not run them on \
             the card (MUD_QUERY_CENSUS=1 runs it): how many would be 0 is not known"
        )
    } else if answered == 0 {
        format!("the title asks {per_frame:.0} occlusion queries a frame ({begun} in all); the census measured {measured} but read no answer yet")
    } else if zero == 0 {
        format!(
            "the title asks {per_frame:.0} occlusion queries a frame; of {answered} answered on the card none was 0: answering all visible hides nothing \
             the console hides, so running them on the card (G4-03) stops here"
        )
    } else {
        format!(
            "the title asks {per_frame:.0} occlusion queries a frame; of {answered} answered on the card {zero} ({:.1}%) were 0: things the console hides \
             are shown here, so running them on the card (G4-03) is worth building, with pictures off and on",
            pct(zero, answered)
        )
    };
    let mut v = Verdict::new(Severity::Info, title);
    v.what = format!(
        "{begun} title occlusion queries begun; the census began {measured} of them on the card, {answered} answered whole ({zero} of them 0), \
         {not_measured} not measured (another open in the list, or a compute list), {cut} ended at their list's close (a part only), {lost} slots lost. \
         The title's answers are unchanged (1 << 20, binary 1). Our own work between a begin and its end counts too, so the zeros are a lower bound."
    );
    v.cause = if on { "measured on the card".into() } else { "counted only".into() };
    v.confidence = if on && answered > 0 { 0.8 } else { 0.5 };
    cite(&mut v, &events);
    v.key = "queries:occlusion_census".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 60) as u32, kind: kind as u16, aux: 60, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        assert!(stated_layouts(&view(&[])).is_empty());
        assert!(stated_layout_kinds(&view(&[])).is_empty());
        assert!(occlusion_census(&view(&[])).is_empty());
    }

    #[test]
    fn the_gate_is_met_when_every_exception_is_our_own_work() {
        let e = [
            ev(1, EventKind::StatedLayoutUse, [pack_u32x2(1000, 995), pack_u32x2(900, 95), pack_u32x2(2, 1), pack_u32x2(2, 40)]),
            ev(2, EventKind::StatedLayoutMoves, [pack_u32x2(500, 480), pack_u16x4(800, 100, 60, 40), pack_u16x4(5, 0, 0, 0), 0]),
        ];
        let v = stated_layouts(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.contains("right for 99.5% of our host uses") && v[0].title.contains("0 exceptions were where we copy a title command and 5 in our own work"), "{}", v[0].title);
        assert!(v[0].title.contains("gate is MET"), "{}", v[0].title);
        assert!(v[0].what.contains("plain colour (stage 1) 99.4% right, 0 exceptions at title commands: safe"), "{}", v[0].what);
        assert!(v[0].what.contains("480 (96%) were") && v[0].what.contains("alias pool (stage 3) 100.0% right"), "{}", v[0].what);
    }

    #[test]
    fn one_exception_at_a_title_command_fails_the_gate_and_its_stage() {
        let e = [
            ev(1, EventKind::StatedLayoutUse, [pack_u32x2(1000, 999), pack_u32x2(999, 0), pack_u32x2(1, 0), 0]),
            ev(2, EventKind::StatedLayoutMoves, [0, pack_u16x4(900, 100, 0, 0), pack_u16x4(0, 1, 0, 0), pack_u16x4(0, 1, 0, 0)]),
        ];
        let v = stated_layouts(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 exceptions were where we copy a title command") && v[0].title.contains("NOT met"), "{}", v[0].title);
        assert!(v[0].what.contains("plain colour (stage 1) 100.0% right, 0 exceptions at title commands: safe"), "{}", v[0].what);
        assert!(v[0].what.contains("depth (stage 2) 99.0% right, 1 exceptions at title commands: NOT safe"), "{}", v[0].what);
        let low = [ev(1, EventKind::StatedLayoutUse, [pack_u32x2(1000, 800), pack_u32x2(700, 100), pack_u32x2(100, 50), pack_u32x2(50, 0)])];
        assert!(stated_layouts(&view(&low))[0].title.contains("right for under 99% of uses"));
        assert!(kind_safe(100, 1, 0) && !kind_safe(100, 2, 0) && !kind_safe(100, 0, 1));
    }

    #[test]
    fn exceptions_are_listed_by_call_site() {
        let e = [ev(1, EventKind::StatedLayoutSites, [pack_u32x2(1000, 990), pack_u32x2(2, 40), 0, 0])];
        let v = stated_layout_kinds(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("(10 of 1000 uses since the start, 2 where we copy a title command)"), "{}", v[0].title);
    }

    #[test]
    fn the_census_says_whether_to_go_on() {
        let off = [ev(1, EventKind::OcclusionCensus, [pack_u32x2(1440, 0), 0, 0, 0])];
        let v = occlusion_census(&view(&off));
        assert!(v[0].title.contains("asks 24 occlusion queries a frame") && v[0].title.contains("did not run them"), "{}", v[0].title);
        let none = [ev(1, EventKind::OcclusionCensus, [pack_u32x2(1440, 1400), pack_u32x2(1300, 0), pack_u32x2(40, 5), pack_u32x2(0, 1)])];
        assert!(occlusion_census(&view(&none))[0].title.contains("none was 0"));
        let some = [ev(1, EventKind::OcclusionCensus, [pack_u32x2(1440, 1400), pack_u32x2(1000, 250), 0, pack_u32x2(0, 1)])];
        let v = occlusion_census(&view(&some));
        assert!(v[0].title.contains("250 (25.0%) were 0") && v[0].title.contains("worth building"), "{}", v[0].title);
    }
}
