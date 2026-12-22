//! Lane P4-root-c (2026-12-22, design D05): verdicts on promoted root
//! bindings and the root order.
//!
//! - `root_bind_health` (562), from event 679: whether `MUD_ROOT_BIND` was
//!   live, the draws it dropped (each a missing object: Problem), pipelines
//!   still past 64 root dwords, the sun-tile guard lifted, and otherwise
//!   the bindings a draw, the draws a frame and where the bytes came from.
//! - `root_layout` (563), from event 680: graphics pipelines made, the share
//!   whose stage constants went ahead of every root view
//!   (`MUD_ROOT_CONSTANTS_FIRST`), the most root dwords a stage saw and
//!   those over 13; warns when the switch is on an AMD card and hoisted
//!   nothing.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `root_bind_health` (562).
pub fn root_bind_health(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RootBind).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let set = last.aux & 1 != 0;
    let live = last.aux & 2 != 0;
    let skip = last.aux & 4 != 0;
    let [made, tabled, refused, kept] = unpack_u16x4(last.p[2]);
    let [dropped, promoted_any] = unpack_u32x2(last.p[3]);
    // Draws and bindings over the run (each record covers the second since the last).
    let (draws, binds) = events.iter().fold((0u64, 0u64), |(d, b), e| {
        let [dd, bb] = unpack_u32x2(e.p[0]);
        (d + dd, b + bb)
    });
    let seconds = events.len().max(1) as f64;
    let [in_place, copied, padded, tables] = unpack_u16x4(last.p[1]);

    let mut warnings: Vec<&str> = Vec::new();
    if set && !live {
        warnings.push("MUD_ROOT_BIND set but not live: raw views off (MUD_RT_HEAP_1M?)");
    }
    if refused > 0 {
        warnings.push("pipelines still past 64 root dwords (refused)");
    }
    if set && !skip {
        warnings.push("sun-tile guard lifted (MUD_ROOT_BIND_SKIP=0): expect black sun tiles");
    }
    let severity = if dropped > 0 {
        Severity::Problem
    } else if !warnings.is_empty() {
        Severity::Warning
    } else {
        Severity::Info
    };
    let title = if dropped > 0 {
        format!("Promoted root bindings (MUD_ROOT_BIND): {dropped} draws dropped: objects missing")
    } else if !warnings.is_empty() {
        format!("Promoted root bindings (MUD_ROOT_BIND): {}", warnings.join("; "))
    } else {
        format!(
            "Promoted root bindings (MUD_ROOT_BIND): {:.1} bindings a draw, {:.0} such draws a second; last second's bindings \
             {:.1}% in place, {:.1}% copied, {:.1}% padded or zeros, {:.1}% as one-view tables; {made} pipelines made with \
             them, {tabled} tabled past 64 dwords; {kept} translations kept unpromoted, {promoted_any} promoted anything",
            if draws == 0 { 0.0 } else { binds as f64 / draws as f64 },
            draws as f64 / seconds,
            in_place as f64 / 10.0,
            copied as f64 / 10.0,
            padded as f64 / 10.0,
            tables as f64 / 10.0,
        )
    };
    let mut v = Verdict::new(severity, title);
    v.what = "With MUD_ROOT_BIND a table's constant buffer the code reads only at offsets it states is read through a root SRV \
              of its own, set at each draw, instead of through the heap's raw twin. The two 16x16 sun-tile compute programs are \
              never promoted (MUD_ROOT_BIND_SKIP; they drew black sun tiles promoted). A draw whose bindings could not be set is \
              dropped."
        .into();
    v.cause = if dropped > 0 {
        "a draw's promoted bindings could not be set (no list memory for a copy, or a table too short): the draw was left out".into()
    } else if set && !live {
        "the switch is set, but raw constants or raw views are off, so nothing was promoted".into()
    } else {
        format!("{dropped} draws dropped, {refused} pipelines refused")
    };
    if dropped > 0 {
        v.next.push("any dropped draw fails the drive: run without MUD_ROOT_BIND and read the log's 'promoted root bindings' line".into());
    }
    if set && !live {
        v.next.push("unset MUD_RT_HEAP_1M (it turns the raw views off) or drop MUD_ROOT_BIND from the run".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "shader:root_bind_health".into();
    vec![v]
}

/// `root_layout` (563).
pub fn root_layout(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RootLayout).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let on = last.aux & 1 != 0;
    let amd = last.aux & 2 != 0;
    let [graphics, hoisted] = unpack_u32x2(last.p[0]);
    let [most, over] = unpack_u32x2(last.p[1]);
    let [compute, compute_over] = unpack_u32x2(last.p[2]);
    let idle = on && amd && hoisted == 0 && graphics > 0;
    let share = if graphics == 0 { 0.0 } else { hoisted as f64 * 100.0 / graphics as f64 };
    let mut title = format!(
        "Root order: {graphics} graphics pipelines, {hoisted} with every stage's constants first ({share:.1}%), the most root \
         dwords a stage saw {most}, {over} over 13; {compute} compute pipelines, {compute_over} over 13"
    );
    if on && !amd {
        title.push_str("; MUD_ROOT_CONSTANTS_FIRST ignored: not AMD");
    } else if idle {
        title.push_str("; MUD_ROOT_CONSTANTS_FIRST on but hoisted none");
    }
    let mut v = Verdict::new(if idle { Severity::Warning } else { Severity::Info }, title);
    v.what = "A graphics pipeline's root signature puts each stage's constants then its views, stage by stage. With \
              MUD_ROOT_CONSTANTS_FIRST (AMD only) every stage's constants go ahead of every root view, so a pixel stage's \
              constants can stay in user registers rather than the spill table. Over 13 dwords a stage may spill."
        .into();
    v.cause = if idle {
        "the switch is on, but no graphics pipeline with more than one stage had constants to move".into()
    } else if on {
        "the switch as the run took it".into()
    } else {
        "the baseline (switch off)".into()
    };
    if idle {
        v.next.push("check the log for the pipelines made; the switch acts only on pipelines with two stages or more".into());
    }
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "gpu:root_layout".into();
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

    fn bind(aux: u16, dropped: u64, refused: u64) -> EventRec {
        ev(
            1,
            EventKind::RootBind,
            aux,
            [pack_u32x2(40, 200), pack_u16x4(500, 250, 150, 100), pack_u16x4(7, 2, refused, 1), pack_u32x2(dropped, 90)],
        )
    }

    #[test]
    fn nothing_without_events() {
        assert!(root_bind_health(&view(&[])).is_empty());
        assert!(root_layout(&view(&[])).is_empty());
    }

    #[test]
    fn dropped_draws_are_a_problem() {
        let v = root_bind_health(&view(&[bind(1 | 2 | 4, 3, 0)]));
        assert_eq!(v[0].severity, Severity::Problem);
        assert!(v[0].title.contains("3 draws dropped: objects missing"), "{}", v[0].title);
    }

    #[test]
    fn set_but_not_live_warns() {
        let v = root_bind_health(&view(&[bind(1 | 4, 0, 0)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("not live"), "{}", v[0].title);
    }

    #[test]
    fn refused_pipelines_and_a_lifted_guard_warn() {
        let v = root_bind_health(&view(&[bind(1 | 2 | 4, 0, 2)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("refused"), "{}", v[0].title);
        let v = root_bind_health(&view(&[bind(1 | 2, 0, 0)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("black sun tiles"), "{}", v[0].title);
    }

    #[test]
    fn healthy_is_info_with_the_shares() {
        let v = root_bind_health(&view(&[bind(1 | 2 | 4, 0, 0)]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title.contains("5.0 bindings a draw, 40 such draws a second") && v[0].title.contains("50.0% in place"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("1 translations kept unpromoted, 90 promoted anything"), "{}", v[0].title);
    }

    #[test]
    fn layout_warns_when_the_switch_hoisted_nothing() {
        let idle = [ev(1, EventKind::RootLayout, 1 | 2, [pack_u32x2(300, 0), pack_u32x2(21, 4), pack_u32x2(90, 1), 0])];
        assert_eq!(root_layout(&view(&idle))[0].severity, Severity::Warning);
        let ok = [ev(1, EventKind::RootLayout, 1 | 2, [pack_u32x2(300, 280), pack_u32x2(21, 4), pack_u32x2(90, 1), 0])];
        let v = root_layout(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("280 with every stage's constants first (93.3%)"), "{}", v[0].title);
        let base = [ev(1, EventKind::RootLayout, 2, [pack_u32x2(300, 0), 0, 0, 0])];
        assert_eq!(root_layout(&view(&base))[0].severity, Severity::Info);
        let other = [ev(1, EventKind::RootLayout, 1, [pack_u32x2(300, 0), 0, 0, 0])];
        let v = root_layout(&view(&other));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("ignored: not AMD"), "{}", v[0].title);
    }
}
