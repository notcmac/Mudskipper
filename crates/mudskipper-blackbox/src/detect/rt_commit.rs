//! Lane rt-commit (2026-12-22): the structure memory's tile mappings on the
//! drawing queue against the card's "list in hand" idle.
//!
//! - `rt_tile_maps` (620), from events 740 (`rt_tile_maps`, once a second)
//!   and 531 (`card_outside`, a window of about 100 frames, with
//!   `MUD_CARD_TIMING`): the `UpdateTileMappings` calls host ray tracing
//!   sends ahead of each call of lists, a frame, and how the card's time
//!   with the next list submitted and not started ("list in hand, not
//!   named") goes with them, window by window. Phase 1's idle hunt guessed
//!   (about 50 %) that those mappings are the 1.5-2.0 ms a frame of it: the
//!   verdict proves or kills the guess, and with `MUD_AB` naming
//!   `MUD_RT_COMMIT_WHOLE` it compares the two sides in one run.
//! - `rt_commit_whole` (621), from events 741 (`rt_commit_whole`, once a
//!   second, both sides of the switch) and 740: what `MUD_RT_COMMIT_WHOLE`
//!   commits whole, what stays tile-mapped and the mapping calls still sent,
//!   and with both sides in the run the extra VRAM it costs.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{EventKind, EventRec};

/// Bit 15 of event 740's `aux`: `MUD_RT_COMMIT_WHOLE` on.
pub const WHOLE_AUX: u16 = 1 << 15;
/// Bit 14 of `card_outside`'s `aux`: our menu was open in the window.
const MENU_AUX: u16 = 0x4000;

/// Under this many mapping calls a frame over the run, they cannot make
/// the in-hand idle (a call would have to stall the card 20 ms or more).
pub const FEW_CALLS: f64 = 0.05;
/// A window with this many mapping calls a frame or more is "with
/// mappings"; under [`QUIET_CALLS`] "without".
pub const BUSY_CALLS: f64 = 0.5;
pub const QUIET_CALLS: f64 = 0.1;
/// The in-hand idle more in windows with mappings, ms a frame, and the
/// correlation, from which they go together.
pub const RELATED_MS: f64 = 0.3;
pub const RELATED_R: f64 = 0.5;
/// Windows each group needs for a comparison.
const GROUP_LEAST: usize = 3;

/// One `card_outside` window with the mark's seconds in it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    /// Mapping calls a frame (the mark's seconds in the window).
    pub calls: f64,
    /// The list in hand, not named, ms a frame; and the whole list in hand
    /// (our queue waits, the paging fence, not named).
    pub unnamed_ms: f64,
    pub held_ms: f64,
    /// Its frames (the card's window), and whether `MUD_RT_COMMIT_WHOLE`
    /// was on in most of its seconds.
    pub frames: u64,
    pub whole: bool,
}

/// The mark's frames (bits 0-14 of `aux`, at least one).
fn mark_frames(e: &EventRec) -> u64 {
    u64::from(e.aux & 0x7fff).max(1)
}

/// The card windows (menu ones left out) with the mark's seconds that fell
/// in each (from the window before's event to its own); a window with none
/// is left out. Both sorted by time. Pure.
pub fn windows(marks: &[&EventRec], cards: &[&EventRec]) -> Vec<Window> {
    let mut out = Vec::new();
    let mut from = 0u64;
    let mut i = 0usize;
    for c in cards {
        let (mut calls, mut frames, mut whole, mut n) = (0u64, 0u64, 0usize, 0usize);
        while i < marks.len() && marks[i].us <= c.us {
            if marks[i].us > from {
                calls += unpack_u32x2(marks[i].p[0])[0];
                frames += mark_frames(marks[i]);
                whole += usize::from(marks[i].aux & WHOLE_AUX != 0);
                n += 1;
            }
            i += 1;
        }
        from = c.us;
        if n == 0 || c.aux & MENU_AUX != 0 {
            continue;
        }
        let [wait, resident] = unpack_u32x2(c.p[2]);
        let [unnamed, _] = unpack_u32x2(c.p[3]);
        out.push(Window {
            calls: calls as f64 / frames.max(1) as f64,
            unnamed_ms: unnamed as f64 / 1000.0,
            held_ms: (wait + resident + unnamed) as f64 / 1000.0,
            frames: u64::from(c.aux & 0x3fff).max(1),
            whole: whole * 2 > n,
        });
    }
    out
}

/// Pearson's r and the slope of `y` on `x` (`None` with under three pairs
/// or no spread in `x`). Pure.
pub fn fit(pairs: &[(f64, f64)]) -> Option<(f64, f64)> {
    if pairs.len() < 3 {
        return None;
    }
    let n = pairs.len() as f64;
    let (mx, my) = (pairs.iter().map(|p| p.0).sum::<f64>() / n, pairs.iter().map(|p| p.1).sum::<f64>() / n);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for &(x, y) in pairs {
        sxy += (x - mx) * (y - my);
        sxx += (x - mx) * (x - mx);
        syy += (y - my) * (y - my);
    }
    if sxx <= f64::EPSILON {
        return None;
    }
    let r = if syy <= f64::EPSILON { 0.0 } else { sxy / (sxx * syy).sqrt() };
    Some((r, sxy / sxx))
}

/// The mean of `f` over `w`, weighed by frames.
fn mean(w: &[&Window], f: impl Fn(&Window) -> f64) -> f64 {
    let frames: u64 = w.iter().map(|w| w.frames).sum();
    if frames == 0 { 0.0 } else { w.iter().map(|w| f(w) * w.frames as f64).sum::<f64>() / frames as f64 }
}

fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// `rt_tile_maps` (620).
pub fn rt_tile_maps(view: &View<'_>) -> Vec<Verdict> {
    let marks: Vec<&EventRec> = view.events_of(EventKind::RtTileMaps).collect();
    if marks.is_empty() {
        return Vec::new();
    }
    let cards: Vec<&EventRec> = view.events_of(EventKind::CardOutside).collect();
    // Over the run, by side.
    let side = |whole: bool| {
        let m: Vec<&&EventRec> = marks.iter().filter(|e| (e.aux & WHOLE_AUX != 0) == whole).collect();
        let frames: u64 = m.iter().map(|e| mark_frames(e)).sum();
        let sum = |f: &dyn Fn(&EventRec) -> u64| m.iter().map(|e| f(e)).sum::<u64>() as f64 / frames.max(1) as f64;
        let calls = sum(&|e| unpack_u32x2(e.p[0])[0]);
        let sends = sum(&|e| unpack_u32x2(e.p[0])[1]);
        let us = sum(&|e| unpack_u32x2(e.p[1])[0]);
        let tex = sum(&|e| unpack_u32x2(e.p[3])[0]);
        (frames, calls, sends, us, tex)
    };
    let (off, on) = (side(false), side(true));
    let all = windows(&marks, &cards);
    let wins: Vec<&Window> = all.iter().filter(|w| !w.whole).collect();
    let (frames, calls, sends, us, tex) = if off.0 > 0 { off } else { on };
    let mut v = Verdict::new(Severity::Info, String::new());
    let head = format!(
        "Structure memory mappings on the drawing queue: {calls:.2} UpdateTileMappings calls a frame ({sends:.2} submission \
         calls a frame sent any), {us:.1} µs CPU a frame, over {frames} frames{}",
        if tex > 0.0 { format!("; texture levels' mapping calls {tex:.2} a frame") } else { String::new() }
    );
    v.what = "Host ray tracing maps the structure memory in 64 KiB chunks where it is used, sent ahead of each call of lists on \
              the drawing queue (UpdateTileMappings). Each is a paging operation the queue's next list waits for; phase 1 \
              guessed they make the 1.5-2.0 ms a frame the card stands with the next list submitted and not started \
              (list in hand, not named). MUD_RT_COMMIT_WHOLE=1 commits that memory whole on a card of 14 GiB or more \
              (our NVIDIA engine's rule), so no mapping is sent."
        .into();
    v.confidence = 0.6;
    let unnamed = mean(&wins, |w| w.unnamed_ms);
    if wins.len() < GROUP_LEAST {
        v.title = format!("{head}; the card's idle not timed in this run (MUD_CARD_TIMING=1 relates them)");
        v.cause = if calls < FEW_CALLS {
            "too few mapping calls to stall the card a frame: the guess is very likely wrong".into()
        } else {
            "not related without the card's timing".into()
        };
        v.missing.push("event card_outside (531): run with MUD_CARD_TIMING=1".into());
    } else if calls < FEW_CALLS {
        v.title = format!(
            "{head}: too few to make the {unnamed:.2} ms a frame the card stood with the list in hand, not named; the mapping \
             guess is dead"
        );
        v.cause = "the in-hand idle is not the structure memory's mappings: look at the call starts' other work (upwait, \
                   the join hold, MUD_WAIT_IF_NEEDED)"
            .into();
        v.confidence = 0.9;
    } else {
        let busy: Vec<&Window> = wins.iter().copied().filter(|w| w.calls >= BUSY_CALLS).collect();
        let quiet: Vec<&Window> = wins.iter().copied().filter(|w| w.calls < QUIET_CALLS).collect();
        let pairs: Vec<(f64, f64)> = wins.iter().map(|w| (w.calls, w.unnamed_ms)).collect();
        let (r, slope) = fit(&pairs).unwrap_or((0.0, 0.0));
        let compared = busy.len() >= GROUP_LEAST && quiet.len() >= GROUP_LEAST;
        let (b, q) = (mean(&busy, |w| w.unnamed_ms), mean(&quiet, |w| w.unnamed_ms));
        let split = if compared {
            format!(
                "; list in hand, not named {b:.2} ms a frame in {} windows with mappings against {q:.2} in {} without",
                busy.len(),
                quiet.len()
            )
        } else {
            format!("; list in hand, not named {unnamed:.2} ms a frame")
        };
        let fitted = format!(" (r {r:.2} over {} windows, {:.3} ms a frame more per call a frame)", wins.len(), slope);
        if (compared && b - q >= RELATED_MS && r >= RELATED_R) || (!compared && r >= RELATED_R && slope > 0.0) {
            v.severity = Severity::Warning;
            v.title = format!("{head}{split}{fitted}: the mappings go with the in-hand idle");
            v.cause = "each UpdateTileMappings on the drawing queue holds its next list: the guess holds".into();
            v.next.push("standing A/B: MUD_AB=MUD_RT_COMMIT_WHOLE (or a run each side); the off side's in-hand idle should fall".into());
            v.confidence = if compared { 0.85 } else { 0.7 };
        } else if compared && b - q < RELATED_MS / 2.0 && r < RELATED_R / 2.0 {
            v.title = format!("{head}{split}{fitted}: the in-hand idle does not follow the mappings");
            v.cause = "the in-hand idle is not the structure memory's mappings: the guess is wrong".into();
            v.confidence = 0.8;
        } else {
            v.title = format!("{head}{split}{fitted}: not decided from this run's windows");
            v.cause = "every window had about the same mappings, or too few windows: the A/B decides".into();
            v.next.push("standing A/B: MUD_AB=MUD_RT_COMMIT_WHOLE".into());
        }
    }
    // With the switch on in some seconds: its side too.
    if on.0 > 0 && off.0 > 0 {
        let whole: Vec<&Window> = all.iter().filter(|w| w.whole).collect();
        let held = |w: &[&Window]| if w.is_empty() { "not timed".to_string() } else { format!("{:.2} ms a frame", mean(w, |w| w.unnamed_ms)) };
        v.title.push_str(&format!(
            "; with MUD_RT_COMMIT_WHOLE {:.2} calls a frame over {} frames, list in hand, not named {} (off: {})",
            on.1,
            on.0,
            held(&whole),
            held(&wins)
        ));
    }
    cite(&mut v, &marks);
    v.key = "rt:rt_tile_maps".into();
    vec![v]
}


/// Bits of event 741's `aux`: the switch on, the card of 14 GiB or more.
pub const COMMIT_ON_AUX: u16 = 1;
pub const COMMIT_CARD_AUX: u16 = 2;
/// With the switch on, more mapping calls a frame than this: some memory is
/// still tile-mapped (made before the switch, or kept so for the budget).
pub const STILL_MAPPED_CALLS: f64 = 0.05;

/// One side of `MUD_RT_COMMIT_WHOLE` over event 741's seconds: seconds,
/// mapped MiB and whole MiB (their means), the most whole MiB, buffers made
/// whole and refused for the budget (the latest counts), the card's MiB.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Side {
    pub seconds: u64,
    pub mapped_mb: f64,
    pub whole_mb: f64,
    pub most_mb: u64,
    pub made: u64,
    pub refused: u64,
    pub card_mb: u64,
    pub card_ok: bool,
}

/// The side of event 741's seconds with the switch `on`. Pure.
pub fn side_of(events: &[&EventRec], on: bool) -> Side {
    let e: Vec<&&EventRec> = events.iter().filter(|e| (e.aux & COMMIT_ON_AUX != 0) == on).collect();
    let Some(last) = e.last() else { return Side::default() };
    let n = e.len() as f64;
    let [made, refused] = unpack_u32x2(last.p[2]);
    Side {
        seconds: e.len() as u64,
        mapped_mb: e.iter().map(|e| unpack_u32x2(e.p[0])[0] as f64).sum::<f64>() / n,
        whole_mb: e.iter().map(|e| unpack_u32x2(e.p[1])[0] as f64).sum::<f64>() / n,
        most_mb: e.iter().map(|e| unpack_u32x2(e.p[1])[1]).max().unwrap_or(0),
        made,
        refused,
        card_mb: unpack_u32x2(last.p[3])[0],
        card_ok: last.aux & COMMIT_CARD_AUX != 0,
    }
}

/// `rt_commit_whole` (621).
pub fn rt_commit_whole(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtCommitWhole).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (off, on) = (side_of(&events, false), side_of(&events, true));
    let marks: Vec<&EventRec> = view.events_of(EventKind::RtTileMaps).collect();
    let calls = |whole: bool| {
        let m: Vec<&&EventRec> = marks.iter().filter(|e| (e.aux & WHOLE_AUX != 0) == whole).collect();
        let frames: u64 = m.iter().map(|e| mark_frames(e)).sum();
        (frames > 0).then(|| m.iter().map(|e| unpack_u32x2(e.p[0])[0]).sum::<u64>() as f64 / frames as f64)
    };
    let said = |c: Option<f64>| c.map_or_else(|| "not marked".to_string(), |c| format!("{c:.2} mapping calls a frame"));
    let mut v = Verdict::new(Severity::Info, String::new());
    v.what = "MUD_RT_COMMIT_WHOLE=1 (from our NVIDIA engine's rule for streamed geometry): on a card of 14 GiB or more, host \
              ray tracing's structure memory (the title's structure blocks, the positions' pool, reserved slabs) is committed \
              whole instead of reserved and tile-mapped in 64 KiB chunks where used, so no UpdateTileMappings goes on the \
              drawing queue ahead of the lists. It costs the bytes the chunks never used; under the budget's line \
              (the keepers' line, MUD_RT_RECYCLE_BIG's) a buffer stays tile-mapped."
        .into();
    v.confidence = 0.7;
    if on.seconds == 0 {
        v.title = format!(
            "MUD_RT_COMMIT_WHOLE off: structure memory tile-mapped, {:.0} MB mapped (the switch would commit whole about this \
             and the chunks' unused rest), {}",
            off.mapped_mb,
            said(calls(false))
        );
        v.cause = "the switch off: what it would save is the mapping calls above".into();
    } else if !on.card_ok {
        v.title = format!("MUD_RT_COMMIT_WHOLE left out: the card has {} MB, under 14 GiB; structure memory stays tile-mapped", on.card_mb);
        v.cause = "a card under 14 GiB keeps the tile-mapped memory (our NVIDIA engine's rule)".into();
    } else {
        let still = calls(true);
        let extra = (off.seconds > 0).then_some(on.whole_mb + on.mapped_mb - off.mapped_mb);
        v.title = format!(
            "MUD_RT_COMMIT_WHOLE on in {} s: {:.0} MB committed whole (most {} MB; {} buffers made whole), {:.0} MB still \
             tile-mapped, {}{}{}",
            on.seconds,
            on.whole_mb,
            on.most_mb,
            on.made,
            on.mapped_mb,
            said(still),
            match extra {
                Some(x) => format!("; off in {} s: {:.0} MB mapped, {}; the switch's extra VRAM about {x:.0} MB", off.seconds, off.mapped_mb, said(calls(false))),
                None => String::new(),
            },
            if on.refused > 0 { format!("; {} buffers kept tile-mapped for the budget's line", on.refused) } else { String::new() }
        );
        if on.refused > 0 || still.is_some_and(|c| c > STILL_MAPPED_CALLS) {
            v.severity = Severity::Warning;
            v.cause = "some structure memory is still tile-mapped with the switch on: made before it was on, or kept so for \
                       the budget's line"
                .into();
            v.next.push("look at the log's 'MUD_RT_COMMIT_WHOLE' lines and the VRAM budget (rw-big's keepers' line)".into());
        } else {
            v.cause = "no structure memory mapping sent on the drawing queue: compare the card's in-hand idle (rt_tile_maps, \
                       card_outside) with an off run"
                .into();
        }
    }
    cite(&mut v, &events);
    v.key = "rt:rt_commit_whole".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    /// A mark second at `s` seconds: `calls` over 60 frames.
    fn mark(id: u64, s: u64, calls: u64, whole: bool) -> EventRec {
        EventRec {
            id,
            us: s * 1_000_000,
            frame: (s * 60) as u32,
            kind: EventKind::RtTileMaps as u16,
            aux: 60 | if whole { WHOLE_AUX } else { 0 },
            p: [pack_u32x2(calls, calls.min(7)), pack_u32x2(calls * 20, 40), pack_u32x2(calls, 0), 0],
            ..Default::default()
        }
    }

    /// A card window at `s` seconds of 100 frames: in hand, not named `unnamed` µs a frame.
    fn card(id: u64, s: u64, unnamed: u64) -> EventRec {
        EventRec {
            id,
            us: s * 1_000_000,
            frame: (s * 60) as u32,
            kind: EventKind::CardOutside as u16,
            aux: 100,
            p: [0, 0, pack_u32x2(100, 0), pack_u32x2(unnamed, 0)],
            ..Default::default()
        }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    /// Windows of two seconds each: calls a frame and the unnamed µs by window.
    fn run(by: &[(u64, u64)], whole: impl Fn(usize) -> bool) -> Vec<EventRec> {
        let mut e = Vec::new();
        let mut id = 0;
        for (i, &(calls, unnamed)) in by.iter().enumerate() {
            let s = 2 * i as u64;
            for k in 0..2 {
                id += 1;
                e.push(mark(id, s + k + 1, calls * 60, whole(i)));
            }
            id += 1;
            e.push(card(id, s + 2, unnamed));
        }
        e.sort_by_key(|e| e.us);
        e
    }

    #[test]
    fn nothing_without_the_mark() {
        assert!(rt_tile_maps(&view(&[])).is_empty());
    }

    #[test]
    fn windows_take_the_marks_between_them() {
        let e = run(&[(2, 1500), (0, 400)], |_| false);
        let marks: Vec<&EventRec> = e.iter().filter(|e| e.kind == EventKind::RtTileMaps as u16).collect();
        let cards: Vec<&EventRec> = e.iter().filter(|e| e.kind == EventKind::CardOutside as u16).collect();
        let w = windows(&marks, &cards);
        assert_eq!(w.len(), 2);
        assert!((w[0].calls - 2.0).abs() < 1e-9 && (w[0].unnamed_ms - 1.5).abs() < 1e-9, "{w:?}");
        assert!((w[0].held_ms - 1.6).abs() < 1e-9, "{w:?}");
        assert_eq!(w[1].calls, 0.0);
    }

    #[test]
    fn the_fit_is_pearson_and_the_slope() {
        let (r, slope) = fit(&[(0.0, 1.0), (1.0, 3.0), (2.0, 5.0)]).unwrap();
        assert!((r - 1.0).abs() < 1e-9 && (slope - 2.0).abs() < 1e-9);
        assert!(fit(&[(1.0, 1.0), (1.0, 2.0), (1.0, 3.0)]).is_none(), "no spread");
        assert!(fit(&[(0.0, 1.0)]).is_none());
    }

    #[test]
    fn mappings_with_the_idle_warn_and_name_the_switch() {
        let e = run(&[(2, 1800), (0, 300), (3, 2000), (0, 350), (2, 1700), (0, 250)], |_| false);
        let v = rt_tile_maps(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("go with the in-hand idle"), "{}", v[0].title);
        assert!(v[0].title.contains("in 3 windows with mappings against"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RT_COMMIT_WHOLE")));
    }

    #[test]
    fn mappings_apart_from_the_idle_kill_the_guess() {
        let e = run(&[(2, 1500), (0, 1510), (3, 1480), (0, 1490), (2, 1510), (0, 1500)], |_| false);
        let v = rt_tile_maps(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("does not follow the mappings"), "{}", v[0].title);
        // Hardly any mapping calls: dead whatever the windows.
        let few = run(&[(0, 1500), (0, 1500), (0, 1500)], |_| false);
        let v = rt_tile_maps(&view(&few));
        assert!(v[0].title.contains("the mapping guess is dead"), "{}", v[0].title);
    }

    #[test]
    fn without_card_timing_it_says_so() {
        let e = [mark(1, 1, 120, false), mark(2, 2, 120, false)];
        let v = rt_tile_maps(&view(&e));
        assert!(v[0].title.contains("2.00 UpdateTileMappings calls a frame") && v[0].title.contains("not timed"), "{}", v[0].title);
        assert!(!v[0].missing.is_empty());
    }

    #[test]
    fn the_switchs_side_is_told_apart() {
        let e = run(&[(2, 1800), (0, 300), (2, 1700), (0, 300), (2, 1900), (0, 300)], |i| i % 2 == 1);
        let v = rt_tile_maps(&view(&e));
        assert!(v[0].title.contains("with MUD_RT_COMMIT_WHOLE 0.00 calls a frame over 360 frames, list in hand, not named 0.30 ms a frame (off: 1.80 ms a frame)"), "{}", v[0].title);
    }

    /// An event 741 second: mapped and whole MiB, made and refused, on and card bits.
    #[allow(clippy::too_many_arguments, reason = "a test event of its fields")]
    fn commit(id: u64, s: u64, mapped: u64, whole: u64, made: u64, refused: u64, on: bool, card: bool) -> EventRec {
        EventRec {
            id,
            us: s * 1_000_000,
            frame: (s * 60) as u32,
            kind: EventKind::RtCommitWhole as u16,
            aux: (u16::from(on) * COMMIT_ON_AUX) | (u16::from(card) * COMMIT_CARD_AUX),
            p: [pack_u32x2(mapped, mapped * 2), pack_u32x2(whole, whole + 10), pack_u32x2(made, refused), pack_u32x2(24_560, made * 8)],
            ..Default::default()
        }
    }

    #[test]
    fn commit_whole_is_told_by_side_with_its_vram() {
        assert!(rt_commit_whole(&view(&[])).is_empty());
        let off = [commit(1, 1, 300, 0, 0, 0, false, true), commit(2, 2, 320, 0, 0, 0, false, true), mark(3, 2, 120, false)];
        let v = rt_commit_whole(&view(&off));
        assert!(v[0].title.starts_with("MUD_RT_COMMIT_WHOLE off: structure memory tile-mapped, 310 MB mapped"), "{}", v[0].title);
        assert!(v[0].title.contains("2.00 mapping calls a frame"), "{}", v[0].title);
        // Both sides in one run (MUD_AB): the extra VRAM against the off side.
        let mut ab = off.to_vec();
        ab.extend([commit(4, 3, 10, 800, 40, 0, true, true), commit(5, 4, 10, 800, 40, 0, true, true), mark(6, 4, 0, true)]);
        let v = rt_commit_whole(&view(&ab));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.contains("on in 2 s: 800 MB committed whole (most 810 MB; 40 buffers made whole), 10 MB still tile-mapped, 0.00 mapping calls a frame"), "{}", v[0].title);
        assert!(v[0].title.contains("the switch's extra VRAM about 500 MB"), "{}", v[0].title);
        // Kept mapped for the budget: a warning.
        let pressed = [commit(1, 1, 200, 600, 30, 4, true, true)];
        let v = rt_commit_whole(&view(&pressed));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("4 buffers kept tile-mapped for the budget's line"), "{}", v[0].title);
        // A small card: left out.
        let small = [commit(1, 1, 200, 0, 0, 0, true, false)];
        assert!(rt_commit_whole(&view(&small))[0].title.contains("left out"));
    }
}
