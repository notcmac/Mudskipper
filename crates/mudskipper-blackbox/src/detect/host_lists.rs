//! Lane idle-timing (2026-12-23, idle-gap plan M2): the title's host lists a
//! frame in normal play, from the CMAC engine's `host_lists` events (922,
//! the GPU crate's `rec::line`, every run): how many went to the card, how
//! many of those held barriers alone, and how many runs of two or more such
//! lists stood next to each other in a submission. A join of thin
//! barrier-only lists is worth trying only where the boundaries times their
//! cost reach 0.3 ms a frame and [`RUNS_WORTH`] or more runs stand a frame.
//! Windows with `CMAC_DEBUG_EXTRA_LISTS` (the switch bit) are told apart:
//! their fps against the others' is what one boundary costs.

use super::{Severity, Verdict, View};
use crate::schema::{AUX_FRAMES, AUX_SWITCH, EventKind, EventRec};

/// Runs of barrier-only lists next to each other a frame from which a fold
/// of them may pay (idle-gap plan M2).
pub const RUNS_WORTH: f64 = 20.0;

/// The windows' fields a frame, weighed by their frames: submitted, left
/// out, extra, barriers alone, runs; the longest run; the frames.
fn sums(windows: &[&EventRec]) -> ([f64; 5], u64, u64) {
    let frames: u64 = windows.iter().map(|e| u64::from(e.aux & AUX_FRAMES)).sum();
    let mut out = [0.0; 5];
    let mut longest = 0;
    for e in windows {
        let w = f64::from(e.aux & AUX_FRAMES);
        let lo = |v: u64| (v & 0xFFFF_FFFF) as f64 / 10.0;
        let hi = |v: u64| (v >> 32) as f64 / 10.0;
        for (o, v) in out.iter_mut().zip([lo(e.p[0]), lo(e.p[1]), hi(e.p[1]), lo(e.p[2]), lo(e.p[3])]) {
            *o += v * w;
        }
        longest = longest.max(e.p[3] >> 32);
    }
    (out.map(|v| v / frames.max(1) as f64), longest, frames)
}

/// One verdict over the windows without the extra lists (info; a warning
/// where [`RUNS_WORTH`] runs or more stood a frame), and one over those with
/// them.
pub fn host_lists(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events_of(EventKind::HostLists).filter(|e| e.aux & AUX_FRAMES > 0).collect();
    let mut out = Vec::new();
    for extra in [false, true] {
        let windows: Vec<&EventRec> = all.iter().copied().filter(|e| (e.aux & AUX_SWITCH != 0) == extra).collect();
        let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
            continue;
        };
        let ([submitted, left, added, barriers, runs], longest, frames) = sums(&windows);
        let sent = submitted - left;
        let severity = if !extra && runs >= RUNS_WORTH { Severity::Warning } else { Severity::Info };
        let mut v = Verdict::new(
            severity,
            format!(
                "host lists a frame{}: {sent:.1} of the title's sent ({left:.1} left out), {barriers:.1} with barriers alone, \
                 {runs:.2} runs of 2 or more of those (the longest {longest})",
                if extra { format!(" with {added:.0} extra lists (CMAC_DEBUG_EXTRA_LISTS)") } else { String::new() }
            ),
        );
        v.what = format!(
            "Over {frames} frames in {} windows: the title's host lists submissions had {submitted:.1} a frame, {left:.1} of \
             them left out with nothing but state recorded, {sent:.1} sent; of those {barriers:.1} held barriers alone, in \
             {runs:.2} runs of 2 or more next to each other among a submission's title lists, the longest {longest}{}.",
            windows.len(),
            if added > 0.0 { format!("; {added:.1} empty lists were added a frame") } else { String::new() }
        );
        v.cause = if extra {
            "CMAC_DEBUG_EXTRA_LISTS added empty lists to every frame's first title submission: compare this window's fps with \
             a run without it; the loss over the lists added is one list boundary's cost on this card"
                .into()
        } else if runs >= RUNS_WORTH {
            "many submissions hold thin barrier-only title lists side by side: each is a list boundary the card changes over".into()
        } else {
            "few barrier-only title lists stand side by side: a join of them saves little".into()
        };
        v.confidence = 0.8;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.next.push(
            "one boundary's cost: a standing run with CMAC_DEBUG_EXTRA_LISTS=64 against one without; worth a join only where \
             sent lists times that cost pass 0.3 ms a frame"
                .into(),
        );
        v.key = if extra { "speed:host_lists:extra".into() } else { "speed:host_lists".into() };
        out.push(v);
    }
    out
}

/// What the extra lists held, by the code in `list_shapes`' last field (947).
fn extra_held(code: u64) -> &'static str {
    match code {
        1 => " (empty extra lists)",
        2 => " (extra lists with one 4-byte copy each)",
        _ => "",
    }
}

/// Lane idle2-lists (2026-12-23): what the title's sent host lists hold a
/// frame, from `list_shapes` (947): with a title draw or dispatch, with
/// commands but no title draw (copies, clears, and the layer's own work recorded
/// straight into a list: ray tracing builds and their dispatches, detiling),
/// with barriers alone, and the rest (timestamps of the card's times alone).
/// The lists with no draw are the ones a join of lists (`CMAC_CARRIERS`) can
/// fold, less those with a ray tracing build (which keep a list of their own). One verdict over the windows without the
/// extra lists and one over those with them, as for `host_lists`.
pub fn list_shapes(view: &View<'_>) -> Vec<Verdict> {
    let all: Vec<&EventRec> = view.events_of(EventKind::ListShapes).filter(|e| e.aux & AUX_FRAMES > 0).collect();
    let mut out = Vec::new();
    for extra in [false, true] {
        let windows: Vec<&EventRec> = all.iter().copied().filter(|e| (e.aux & AUX_SWITCH != 0) == extra).collect();
        let (Some(first), Some(last)) = (windows.first(), windows.last()) else {
            continue;
        };
        let frames: u64 = windows.iter().map(|e| u64::from(e.aux & AUX_FRAMES)).sum();
        let mut sums = [0.0f64; 4];
        for e in &windows {
            let w = f64::from(e.aux & AUX_FRAMES);
            for (s, v) in sums.iter_mut().zip(e.p) {
                *s += (v & 0xFFFF_FFFF) as f64 / 10.0 * w;
            }
        }
        let [sent, drawn, commands, barriers] = sums.map(|v| v / frames.max(1) as f64);
        let no_draw = (sent - drawn).max(0.0);
        let rest = (no_draw - commands - barriers).max(0.0);
        let held = if extra { extra_held(last.p[3] >> 32) } else { "" };
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "sent host lists a frame{held}: {sent:.1}, {drawn:.1} with a title draw or dispatch, {no_draw:.1} without: \
                 {commands:.1} with other commands, {barriers:.1} with barriers alone, {rest:.1} with timestamps alone"
            ),
        );
        v.what = format!(
            "Over {frames} frames in {} windows the title's host lists sent a frame were {sent:.1}: {drawn:.1} held a title \
             draw or dispatch, {commands:.1} commands but no title draw (copies, clears, resolves, or the layer's own \
             ray tracing builds, their dispatches and detiling), {barriers:.1} barriers alone and \
             {rest:.1} nothing but timestamps of the card's times.",
            windows.len()
        );
        v.cause = "each list sent is a boundary the card changes over; the ones without a draw are what a join of \
                   lists (CMAC_CARRIERS) folds into their neighbours, but for those with a ray tracing build"
            .into();
        v.confidence = 0.8;
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.next.push(
            "price the join: a standing pair with CMAC_CARD_TIMES=1 + CMAC_D3D12_DRED=hw, then the same + CMAC_CARRIERS=1; \
             judge by the card's span a frame and the carriers_window lists a frame"
                .into(),
        );
        v.key = if extra { "speed:list_shapes:extra".into() } else { "speed:list_shapes".into() };
        out.push(v);
    }
    out
}

/// Why carriers were refused, by `carriers_state`'s code (945).
fn refusal(code: u64) -> &'static str {
    match code {
        1 => "a diagnostics build looks at each title list by itself",
        2 => "CMAC_GPU_TIMING runs each title list alone",
        3 => "CMAC_D3D12_DRED names the commands of each title list",
        _ => "",
    }
}

/// Lane idle2-lists (2026-12-23): whether the title recordings of a submission
/// shared host lists (`CMAC_CARRIERS`), from `carriers_state` (945) and
/// `carriers_window` (946). A warning where carriers were asked for and
/// refused: that refusal was silent before and hid for a day that carriers had
/// never run on an AMD card (the launcher's `CMAC_D3D12_DRED=1` there). Where
/// they ran: title recordings and host lists a frame, and the list boundaries
/// that saved.
pub fn carriers(view: &View<'_>) -> Vec<Verdict> {
    let Some(state) = view.events_of(EventKind::CarriersState).last() else {
        return Vec::new();
    };
    let (asked, on, amd) = (state.aux & 1 != 0, state.aux & 2 != 0, state.aux & 4 != 0);
    let dred = match state.p[1] {
        1 => "1 (the layer's notes of each draw)",
        2 => "hw (the runtime's data alone)",
        _ => "off",
    };
    let card = if amd { "an AMD card" } else { "this card" };
    let mut v = if asked && !on {
        let why = refusal(state.p[0]);
        // A warning for CMAC_D3D12_DRED's refusal alone, which a word in Extra lifts; a diagnostics
        // build and CMAC_GPU_TIMING look at each list by themselves on purpose.
        let severity = if state.p[0] == 3 { Severity::Warning } else { Severity::Info };
        let mut v = Verdict::new(severity, format!("carriers asked for but refused: {why}"));
        v.what = format!(
            "CMAC_CARRIERS was asked for on {card}, but every title recording kept a host list of its own because {why} \
             (CMAC_D3D12_DRED {dred})."
        );
        v.cause = "the engine refuses list joins where each title list is looked at by itself".into();
        if state.p[0] == 3 {
            v.next.push(
                "CMAC_D3D12_DRED=hw keeps the runtime's breadcrumbs and page faults (not the per-draw program names) \
                 and lets carriers run"
                    .into(),
            );
        }
        v.key = "speed:carriers:refused".into();
        v
    } else if !on {
        let mut v = Verdict::new(Severity::Info, format!("carriers off on {card} (not asked for)"));
        v.what = format!(
            "CMAC_CARRIERS was off on {card} (on by default on every card since 2026-12-25, so it was turned off: CMAC_CARRIERS=0 or a group off; CMAC_D3D12_DRED {dred}){}.",
            if state.p[0] != 0 { format!(", and would have been refused: {}", refusal(state.p[0])) } else { String::new() }
        );
        v.cause = "not asked for".into();
        v.key = "speed:carriers:off".into();
        v
    } else {
        let windows: Vec<&EventRec> = view.events_of(EventKind::CarriersWindow).filter(|e| e.aux & AUX_FRAMES > 0).collect();
        let frames: u64 = windows.iter().map(|e| u64::from(e.aux & AUX_FRAMES)).sum();
        let per = |f: fn(&EventRec) -> u64| {
            windows.iter().map(|e| f(e) as f64 / 10.0 * f64::from(e.aux & AUX_FRAMES)).sum::<f64>() / frames.max(1) as f64
        };
        let recordings = per(|e| e.p[0]);
        let lists = per(|e| e.p[1]);
        let held = per(|e| e.p[2] & 0xFFFF_FFFF);
        let joined = per(|e| e.p[2] >> 32);
        let parted = per(|e| e.p[3] & 0xFFFF_FFFF);
        let mut v = Verdict::new(
            Severity::Info,
            format!(
                "carriers on {card}: {recordings:.1} title recordings a frame in {lists:.1} host lists ({:.1} list \
                 boundaries fewer)",
                (recordings - lists).max(0.0)
            ),
        );
        v.what = format!(
            "Over {frames} frames in {} windows (CMAC_D3D12_DRED {dred}): {recordings:.1} title recordings a frame went in \
             {lists:.1} host lists; {held:.1} small ones were held for their submission, {joined:.1} joined a list begun \
             before them, {parted:.1} parted at a wait or a write.",
            windows.len()
        );
        v.cause = "adjacent recordings of one submission share a host list: the same commands in the same order with fewer \
                   list boundaries"
            .into();
        v.next.push("judge the gain by the card's span a frame (CMAC_CARD_TIMES) against a run without carriers".into());
        if let (Some(first), Some(last)) = (windows.first(), windows.last()) {
            v.frames = (u64::from(first.frame), u64::from(last.frame));
            v.us = (first.us, last.us);
        }
        v.key = "speed:carriers".into();
        v
    };
    // Idle-2 L2 (2026-12-23): carriers run on an AMD card for the first time with the launcher's
    // CMAC_D3D12_DRED=hw, a new combination for its driver; a card lost with them on says so,
    // and how to rule them out (DRED=hw names no program in flight).
    if on && let Some(lost) = view.events_of(EventKind::DeviceLostContext).next() {
        v.severity = Severity::Warning;
        v.title = format!("the card was lost with carriers on {card}: {}", v.title);
        v.cause = format!("{}; joined lists are a suspect of the loss until a run without them is lost too", v.cause);
        v.next.insert(
            0,
            "the same run with CMAC_CARRIERS=0; with CMAC_D3D12_DRED=1 as well (it refuses carriers) the loss names the \
             program in flight"
                .into(),
        );
        v.events.push(lost.id);
        v.key = "speed:carriers:lost".into();
    }
    v.confidence = 0.9;
    if v.frames == (0, 0) {
        v.frames = (u64::from(state.frame), u64::from(state.frame));
        v.us = (state.us, state.us);
    }
    v.events.push(state.id);
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;

    fn rec(id: u64, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: EventKind::HostLists as u16, aux, text: 0, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> Vec<Verdict> {
        host_lists(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    #[test]
    fn plain_and_extra_windows_are_told_apart() {
        let e = [
            // 100 frames: 200.0 submitted, 30.0 left out, 15.0 barriers alone, 4.0 runs, longest 5.
            rec(1, 100, [2000, 300, 150, 40 | 5 << 32]),
            // 300 frames: 220.0 submitted, 50.0 left out, 25.0 barriers alone, 24.0 runs, longest 3.
            rec(2, 300, [2200, 500, 250, 240 | 3 << 32]),
            // Extra lists on: 64 added.
            rec(3, 200 | AUX_SWITCH, [2000, 300 | 640 << 32, 150, 40 | 2 << 32]),
        ];
        let v = view(&e);
        assert_eq!(v.len(), 2);
        // (200·100 + 220·300) / 400 = 215.0; left 45.0; sent 170.0; barriers 22.5; runs 19.0.
        assert!(v[0].title.contains("170.0 of the title's sent (45.0 left out), 22.5 with barriers alone, 19.00 runs"), "{}", v[0].title);
        assert!(v[0].title.contains("(the longest 5)"), "{}", v[0].title);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[1].title.contains("with 64 extra lists"), "{}", v[1].title);
        assert_eq!(v[1].key, "speed:host_lists:extra");
    }

    #[test]
    fn many_runs_warn_and_nothing_says_nothing() {
        let v = view(&[rec(1, 100, [2000, 0, 600, 250 | 4 << 32])]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(view(&[]).is_empty());
        assert!(view(&[rec(1, 0, [2000, 0, 600, 250])]).is_empty());
    }

    fn of(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1000, frame: id as u32, kind: kind as u16, aux, text: 0, p, ..Default::default() }
    }

    fn run(f: fn(&View<'_>) -> Vec<Verdict>, e: &[EventRec]) -> Vec<Verdict> {
        f(&View { frames: &[], events: e, history: &[], source: Source::None, online: false })
    }

    // Lane idle2-lists: the sent lists split by what they hold, plain and extra windows apart.
    #[test]
    fn list_shapes_split_the_sent_lists() {
        let e = [
            // 100 frames: 170 sent, 80 drawn, 30 with commands, 50 barriers alone.
            of(1, EventKind::ListShapes, 100, [1700, 800, 300, 500]),
            // Extra lists with one copy each.
            of(2, EventKind::ListShapes, 100 | AUX_SWITCH, [1700, 800, 300, 500 | 2 << 32]),
        ];
        let v = run(list_shapes, &e);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].key, "speed:list_shapes");
        assert!(v[0].title.contains("170.0, 80.0 with a title draw or dispatch, 90.0 without: 30.0 with other commands"), "{}", v[0].title);
        assert!(v[0].title.contains("10.0 with timestamps alone"), "{}", v[0].title);
        assert_eq!(v[1].key, "speed:list_shapes:extra");
        assert!(v[1].title.contains("one 4-byte copy"), "{}", v[1].title);
        assert!(run(list_shapes, &[]).is_empty());
    }

    // Lane idle2-lists: carriers asked for and refused warn; off says so; on counts the lists saved.
    #[test]
    fn carriers_asked_but_refused_warn() {
        let refused = [of(1, EventKind::CarriersState, 0b101, [3, 1, 0, 0])];
        let v = run(carriers, &refused);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning);
        assert_eq!(v[0].key, "speed:carriers:refused");
        assert!(v[0].title.contains("CMAC_D3D12_DRED"), "{}", v[0].title);
        assert!(v[0].next.iter().any(|n| n.contains("CMAC_D3D12_DRED=hw")));
        // A diagnostics build's refusal is on purpose: said, not warned.
        let diagnostics = [of(1, EventKind::CarriersState, 0b001, [1, 0, 0, 0])];
        let v = run(carriers, &diagnostics);
        assert_eq!((v[0].severity, v[0].key.as_str()), (Severity::Info, "speed:carriers:refused"));

        let off = [of(1, EventKind::CarriersState, 0b100, [3, 1, 0, 0])];
        let v = run(carriers, &off);
        assert_eq!((v[0].severity, v[0].key.as_str()), (Severity::Info, "speed:carriers:off"));

        let on = [
            of(1, EventKind::CarriersState, 0b111, [0, 2, 0, 0]),
            of(2, EventKind::CarriersWindow, 100, [1800, 600, 900 | 300 << 32, 10]),
        ];
        let v = run(carriers, &on);
        assert_eq!((v[0].severity, v[0].key.as_str()), (Severity::Info, "speed:carriers"));
        assert!(v[0].title.contains("180.0 title recordings a frame in 60.0 host lists (120.0 list boundaries fewer)"), "{}", v[0].title);
        assert!(run(carriers, &[]).is_empty());
    }

    // Idle-2 L2: a card lost with carriers on warns and names them as a suspect; off, it does not.
    #[test]
    fn a_lost_card_with_carriers_on_names_them() {
        let lost = [
            of(1, EventKind::CarriersState, 0b111, [0, 2, 0, 0]),
            of(2, EventKind::CarriersWindow, 100, [1800, 600, 0, 0]),
            of(3, EventKind::DeviceLostContext, 0, [0, 0, 0, 0]),
        ];
        let v = run(carriers, &lost);
        assert_eq!((v[0].severity, v[0].key.as_str()), (Severity::Warning, "speed:carriers:lost"));
        assert!(v[0].next[0].contains("CMAC_CARRIERS=0"), "{:?}", v[0].next);
        assert!(v[0].events.contains(&3));
        let off = [of(1, EventKind::CarriersState, 0b100, [0, 0, 0, 0]), of(3, EventKind::DeviceLostContext, 0, [0; 4])];
        assert_eq!(run(carriers, &off)[0].key, "speed:carriers:off");
    }
}
