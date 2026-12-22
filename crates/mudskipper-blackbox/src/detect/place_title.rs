//! Swarm-6 D07 (2026-12-22): the title's own enhanced global barriers that
//! already hold the indirect argument fetch, counted as the in-place
//! records' wait (the GPU crate's `indirect::title_wait`,
//! `MUD_PLACE_TITLE_WAIT`, off by default; `dry` counts only, `1` counts
//! the barrier as the wait).
//!
//! - `place_title_wait` (567), from events 684, 685 and 498: title barriers
//!   counted a frame, the in-list place waits saved (`1`) or that would have
//!   been saved (`dry`) out of all in-list waits, and the title barriers
//!   that held the parser but fell short of the pending stores (with up to
//!   four samples of event 685 decoded). Info; a warning in `dry` when the
//!   share is under 30% (the gain is then likely under 0.05 ms), and when
//!   more than 5 a frame fell short. The go bar for `1` is 70%.
//! - `place_after_title_wait` (568), from event 684, `DeviceLostContext`
//!   and meta `settings.place_title_wait`: a warning when, in `1`, a place
//!   wait was still made though a counted title wait stood (the mark was
//!   not honoured); critical when the switch was on (or turned by `MUD_AB`)
//!   and the card was lost: the switch is the first suspect, in the
//!   argument-fetch race class of 2026-12-21.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// The dry share under which the gain is likely under 0.05 ms.
pub const DRY_LOW: f64 = 30.0;
/// The share of in-list waits the dry run must save for `1` to go on.
pub const GO: f64 = 70.0;
/// Title barriers a frame that held the parser but fell short, past which
/// the title's barriers seldom cover our stores.
pub const SHORT_MANY: f64 = 5.0;

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// D3D12_BARRIER_SYNC bits by name. Pure.
pub fn sync_names(bits: u64) -> String {
    const N: [(u64, &str); 18] = [
        (0x1, "ALL"),
        (0x2, "DRAW"),
        (0x4, "INDEX_INPUT"),
        (0x8, "VERTEX_SHADING"),
        (0x10, "PIXEL_SHADING"),
        (0x20, "DEPTH_STENCIL"),
        (0x40, "RENDER_TARGET"),
        (0x80, "COMPUTE_SHADING"),
        (0x100, "RAYTRACING"),
        (0x200, "COPY"),
        (0x400, "RESOLVE"),
        (0x800, "EXECUTE_INDIRECT"),
        (0x1000, "ALL_SHADING"),
        (0x2000, "NON_PIXEL_SHADING"),
        (0x4000, "EMIT_RTAS_POSTBUILD_INFO"),
        (0x8000, "CLEAR_UAV"),
        (0x80_0000, "BUILD_RTAS"),
        (0x8000_0000, "SPLIT"),
    ];
    names(bits, &N, "NONE")
}

/// D3D12_BARRIER_ACCESS bits by name. Pure.
pub fn access_names(bits: u64) -> String {
    const N: [(u64, &str); 18] = [
        (0x1, "VERTEX_BUFFER"),
        (0x2, "CONSTANT_BUFFER"),
        (0x4, "INDEX_BUFFER"),
        (0x8, "RENDER_TARGET"),
        (0x10, "UNORDERED_ACCESS"),
        (0x20, "DEPTH_STENCIL_WRITE"),
        (0x40, "DEPTH_STENCIL_READ"),
        (0x80, "SHADER_RESOURCE"),
        (0x100, "STREAM_OUTPUT"),
        (0x200, "INDIRECT_ARGUMENT"),
        (0x400, "COPY_DEST"),
        (0x800, "COPY_SOURCE"),
        (0x1000, "RESOLVE_DEST"),
        (0x2000, "RESOLVE_SOURCE"),
        (0x4000, "RTAS_READ"),
        (0x8000, "RTAS_WRITE"),
        (0x1_0000, "SHADING_RATE_SOURCE"),
        (0x8000_0000, "NO_ACCESS"),
    ];
    names(bits, &N, "COMMON")
}

fn names(bits: u64, table: &[(u64, &str)], zero: &str) -> String {
    if bits == 0 {
        return zero.to_owned();
    }
    let mut out: Vec<String> = table
        .iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| (*n).to_owned())
        .collect();
    let rest = table.iter().fold(bits, |r, (b, _)| r & !b);
    if rest != 0 {
        out.push(format!("{rest:#x}"));
    }
    out.join("|")
}

/// Event 685's `aux` in words. Pure.
fn why(aux: u16) -> &'static str {
    match aux {
        1 => "sync short",
        2 => "access short",
        3 => "SyncBefore NONE or AccessBefore NO_ACCESS",
        _ => "unknown",
    }
}

/// One event 685 sample in words. Pure.
fn reject_text(e: &EventRec) -> String {
    let [sb, sa] = unpack_u32x2(e.p[0]);
    let [ab, aa] = unpack_u32x2(e.p[1]);
    let [ps, pa] = unpack_u32x2(e.p[2]);
    let [level, flags] = unpack_u32x2(e.p[3]);
    format!(
        "frame {}: {} (sync {} -> {}, access {} -> {}; pending {} / {}; place sync ={level}{}{}{}{})",
        e.frame,
        why(e.aux),
        sync_names(sb),
        sync_names(sa),
        access_names(ab),
        access_names(aa),
        sync_names(ps),
        access_names(pa),
        if flags & 1 != 0 { ", strict" } else { "" },
        if flags & 2 != 0 { ", global merge" } else { "" },
        if flags & 4 != 0 { ", dry" } else { "" },
        if flags & 8 != 0 { ", untold store pending" } else { "" },
    )
}

/// Event 684's sums over a run, a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sums {
    pub frames: f64,
    pub counted: f64,
    pub short: f64,
    pub saved: f64,
    pub dry_saved: f64,
    pub nothing: f64,
    pub not_global: f64,
    pub made: f64,
    pub leaks: u64,
    pub dry: bool,
    pub on: bool,
}

/// Sums event 684 a frame. Pure.
pub fn sums(events: &[&EventRec]) -> Sums {
    let frames = events
        .iter()
        .map(|e| u64::from(e.aux & 0x3fff))
        .sum::<u64>()
        .max(1) as f64;
    let total = |w: usize, half: usize| {
        events
            .iter()
            .map(|e| unpack_u32x2(e.p[w])[half])
            .sum::<u64>()
    };
    let a = |w: usize, half: usize| total(w, half) as f64 / frames;
    Sums {
        frames,
        counted: a(0, 0),
        short: a(0, 1),
        saved: a(1, 0),
        dry_saved: a(1, 1),
        nothing: a(2, 0),
        not_global: a(2, 1),
        made: a(3, 0),
        leaks: total(3, 1),
        dry: events.iter().any(|e| e.aux & 0x4000 != 0),
        on: events.iter().any(|e| e.aux & 0x8000 != 0),
    }
}

/// `(saved, of in-list waits, share %)`: in `dry` the waits made that a
/// marked title barrier would have saved, of the waits made; in `1` the
/// waits not made, of those plus the waits made. Pure.
pub fn share(s: &Sums) -> (f64, f64, f64) {
    let (saved, of) = if s.on {
        (s.saved, s.saved + s.made)
    } else {
        (s.dry_saved, s.made)
    };
    (saved, of, if of > 0.0 { saved / of * 100.0 } else { 0.0 })
}

/// Detector 567: title barriers as the argument-fetch wait.
pub fn place_title_wait(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PlaceTitleWait).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let s = sums(&events);
    let (saved, of, p) = share(&s);
    let dry_low = s.dry && !s.on && of > 0.0 && p < DRY_LOW;
    let short_many = s.short > SHORT_MANY;
    let title = if s.dry && !s.on {
        format!(
            "title barriers as the argument-fetch wait (dry): {:.1} a frame marked, would save {saved:.1} of {of:.1} in-list waits ({p:.0}%); {:.1} held the parser but fell short",
            s.counted, s.short
        )
    } else {
        format!(
            "title barriers as the argument-fetch wait: {:.1} a frame counted, {saved:.1} place waits saved of {of:.1} ({p:.0}%); {:.1} held the parser but fell short",
            s.counted, s.short
        )
    };
    let mut v = Verdict::new(
        if dry_low || short_many {
            Severity::Warning
        } else {
            Severity::Info
        },
        title,
    );
    // Cross-check with place_sync's own line (event 498): waits made a frame.
    let place: Vec<&EventRec> = view.events_of(EventKind::IndirectPlace).collect();
    let place_frames = place
        .iter()
        .map(|e| u64::from(e.aux & 0x3fff))
        .sum::<u64>()
        .max(1) as f64;
    let place_waits =
        place.iter().map(|e| unpack_u32x2(e.p[0])[0]).sum::<u64>() as f64 / place_frames;
    let samples: Vec<String> = view
        .events_of(EventKind::PlaceTitleReject)
        .take(4)
        .map(reject_text)
        .collect();
    v.what = format!(
        "Over {:.0} frames ({} lines), a frame: title barriers holding the argument fetch and covering the stores {} {:.1}; held the parser but fell short \
         {:.1}; held it with nothing pending {:.1}; title barrier calls not recorded as a global (drain, compute list, UAV plan) {:.1}. In-list place waits \
         made {:.1} (all place-sync waits, event 498: {place_waits:.1}); saved {saved:.1} of {of:.1} ({p:.0}%). Go bar for MUD_PLACE_TITLE_WAIT=1: the dry \
         run saves at least {GO:.0}% of in-list waits (or 10 a frame); under {DRY_LOW:.0}% the gain is likely under 0.05 ms.{}",
        s.frames,
        events.len(),
        if s.on { "counted as the wait" } else { "marked" },
        s.counted,
        s.short,
        s.nothing,
        s.not_global,
        s.made,
        if samples.is_empty() { String::new() } else { format!(" Fell short (event 685): {}.", samples.join("; ")) },
    );
    v.cause = "a title global barrier with SyncAfter EXECUTE_INDIRECT or ALL and AccessAfter INDIRECT_ARGUMENT or COMMON already holds the parser; \
               when its before side covers the stores since our last wait, our own wait is not needed"
        .into();
    if dry_low {
        v.next
            .push("Gain likely under 0.05 ms; leave MUD_PLACE_TITLE_WAIT off".into());
    } else if s.dry && !s.on && (p >= GO || saved >= 10.0) {
        v.next.push("The dry share passes the go bar: run the standing A/B with MUD_AB=<seed>,MUD_PLACE_TITLE_WAIT".into());
    }
    if short_many {
        v.next.push(
            "The title's barriers seldom cover our stores: event 685 shows which side falls short"
                .into(),
        );
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "place_title_wait".into();
    vec![v]
}

/// Whether the session ran with `MUD_PLACE_TITLE_WAIT` on (`1`) or turned by
/// `MUD_AB`: by the meta value in use (`on`, `on (idle: ...)`, `MUD_AB`),
/// else by the variable (any value not off and not `dry`). Pure.
pub fn active(meta: Option<&str>, switch: Option<&str>) -> bool {
    match meta {
        Some(m) => {
            let m = m.trim();
            m.starts_with("on") || m.starts_with("MUD_AB")
        }
        None => {
            switch.is_some_and(|v| !crate::says_off(v) && !v.trim().eq_ignore_ascii_case("dry"))
        }
    }
}

/// Detector 568: place waits made though a counted title wait stood, and a
/// lost card with the switch on.
pub fn place_after_title_wait(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::PlaceTitleWait).collect();
    let lost: Vec<&EventRec> = view.events_of(EventKind::DeviceLostContext).collect();
    let on = active(
        view.meta("settings.place_title_wait"),
        view.switch("MUD_PLACE_TITLE_WAIT").as_deref(),
    );
    after_title(&events, &lost, on)
}

/// Detector 568's rule. Pure.
pub fn after_title(events: &[&EventRec], lost: &[&EventRec], on: bool) -> Vec<Verdict> {
    if on && !lost.is_empty() {
        let mut v = Verdict::new(
            Severity::Critical,
            "the card was lost with MUD_PLACE_TITLE_WAIT on: it is the first suspect (argument-fetch race class)",
        );
        v.what = format!(
            "{} device-lost events in a run with MUD_PLACE_TITLE_WAIT on (or turned by MUD_AB); title barriers counted as the in-place records' \
             argument-fetch wait remove our own wait.",
            lost.len()
        );
        v.cause = "a title barrier counted as the fetch wait that did not truly order the stores (the 2026-12-21 argument-fetch race class)".into();
        v.next.push("Rerun the same load with MUD_PLACE_TITLE_WAIT=0; if the loss goes, keep it off and look at event 685 and the writes declared at bind".into());
        v.confidence = 0.5;
        cite(&mut v, lost);
        v.key = "place_after_title_wait.lost".into();
        return vec![v];
    }
    if events.is_empty() {
        return Vec::new();
    }
    let s = sums(events);
    let mut v = if s.on && s.leaks > 0 {
        let mut v = Verdict::new(
            Severity::Warning,
            format!(
                "{} place waits made though a counted title wait stood (the mark was not honoured)",
                s.leaks
            ),
        );
        v.cause = "a logic leak in the place-wait decision: a counted title barrier should have cleared the pending wait".into();
        v.next.push("Check draw.rs parser_waited and the place-wait site: the counted arm must clear place_unsynced and place_untold".into());
        v
    } else {
        Verdict::new(Severity::Info, "0 waits after a counted title wait")
    };
    v.what = format!(
        "Over {:.0} frames ({} lines): place waits made while a counted title wait stood and nothing was stored since {} (must be 0){}.",
        s.frames,
        events.len(),
        s.leaks,
        if s.on { "" } else { "; MUD_PLACE_TITLE_WAIT was not 1, so nothing is counted" },
    );
    v.confidence = 0.7;
    cite(&mut v, events);
    v.key = "place_after_title_wait".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2 as pk;

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id: u64::from(frame),
            us: u64::from(frame) * 1000,
            frame,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View {
            frames: &[],
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    const DRY: u16 = 0x4000;
    const ON: u16 = 0x8000;

    #[test]
    fn nothing_without_the_events() {
        assert!(place_title_wait(&view(&[])).is_empty());
        assert!(place_after_title_wait(&view(&[])).is_empty());
    }

    #[test]
    fn a_dry_share_of_80_is_info_and_would_save() {
        // 60 frames: 8 made, 6.4 would have been saved a frame.
        let e = [ev(
            EventKind::PlaceTitleWait,
            5,
            DRY | 60,
            [pk(600, 6), pk(0, 384), pk(30, 12), pk(480, 0)],
        )];
        let v = place_title_wait(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].title
                .contains("would save 6.4 of 8.0 in-list waits (80%)"),
            "{}",
            v[0].title
        );
        assert!(
            v[0].next.iter().any(|n| n.contains("A/B")),
            "{:?}",
            v[0].next
        );
    }

    #[test]
    fn a_dry_share_of_20_warns() {
        let e = [ev(
            EventKind::PlaceTitleWait,
            5,
            DRY | 10,
            [pk(30, 0), pk(0, 20), 0, pk(100, 0)],
        )];
        let v = place_title_wait(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].next[0].contains("leave MUD_PLACE_TITLE_WAIT off"),
            "{:?}",
            v[0].next
        );
    }

    #[test]
    fn mode_one_counts_saved_of_saved_plus_made_and_many_short_warn() {
        let e = [ev(
            EventKind::PlaceTitleWait,
            5,
            ON | 10,
            [pk(90, 70), pk(90, 0), 0, pk(10, 0)],
        )];
        let v = place_title_wait(&view(&e));
        assert!(
            v[0].title.contains("9.0 place waits saved of 10.0 (90%)"),
            "{}",
            v[0].title
        );
        assert_eq!(v[0].severity, Severity::Warning, "7 a frame fell short");
    }

    #[test]
    fn rejects_are_decoded_with_stage_names() {
        let e = [
            ev(
                EventKind::PlaceTitleWait,
                5,
                DRY | 10,
                [pk(1, 1), 0, 0, pk(1, 0)],
            ),
            ev(
                EventKind::PlaceTitleReject,
                6,
                1,
                [
                    pk(0x80, 0x800),
                    pk(0x10, 0x200),
                    pk(0x200, 0x400),
                    pk(4, 0b101),
                ],
            ),
        ];
        let v = place_title_wait(&view(&e));
        assert!(
            v[0].what.contains("sync short (sync COMPUTE_SHADING -> EXECUTE_INDIRECT, access UNORDERED_ACCESS -> INDIRECT_ARGUMENT; pending COPY / COPY_DEST; place sync =4, strict, dry)"),
            "{}",
            v[0].what
        );
        assert_eq!(sync_names(0), "NONE");
        assert_eq!(access_names(0), "COMMON");
        assert_eq!(access_names(0x10 | 0x10_0000), "UNORDERED_ACCESS|0x100000");
    }

    #[test]
    fn a_leak_after_a_counted_title_wait_warns() {
        let e = [ev(
            EventKind::PlaceTitleWait,
            5,
            ON | 10,
            [pk(50, 0), pk(40, 0), 0, pk(5, 3)],
        )];
        let v = place_after_title_wait(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(
            v[0].title.starts_with("3 place waits made"),
            "{}",
            v[0].title
        );
        let ok = [ev(
            EventKind::PlaceTitleWait,
            5,
            ON | 10,
            [pk(50, 0), pk(40, 0), 0, pk(5, 0)],
        )];
        assert_eq!(
            place_after_title_wait(&view(&ok))[0].title,
            "0 waits after a counted title wait"
        );
    }

    #[test]
    fn a_lost_card_with_the_switch_on_names_it() {
        let lost = ev(EventKind::DeviceLostContext, 9, 0, [0x887A_0006, 0, 0, 7]);
        for meta in ["on", "MUD_AB", "on (idle: MUD_PRECISE_BARRIERS off)"] {
            assert!(active(Some(meta), None), "{meta}");
            let v = after_title(&[], &[&lost], active(Some(meta), None));
            assert_eq!(v[0].severity, Severity::Critical);
            assert!(v[0].title.contains("first suspect"));
        }
        for meta in ["off", "dry"] {
            assert!(
                !active(Some(meta), Some("1")),
                "the meta goes before the variable: {meta}"
            );
            assert!(after_title(&[], &[&lost], false).is_empty());
        }
        assert!(active(None, Some("1")));
        assert!(!active(None, Some("dry")));
        assert!(!active(None, Some("0")));
        assert!(!active(None, None));
    }
}
