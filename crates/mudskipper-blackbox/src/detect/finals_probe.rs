//! Lane r-finals (2026-12-22, design port-pieces S, P0, A0): verdicts on
//! the small pieces of the comparison with larp-more-better v0.8.1.
//!
//! - `finals_take_mode` (536), from event 650: whether `MUD_FINALS` took
//!   buffers the GPU writes or left them to the `MUD_HOME_GPU` claim
//!   (`MUD_FINALS_TAKE`); warns when they were taken by the variable (the
//!   rule that once turned the player's car lime green).
//! - `finals_remaps` (537), from event 651: final ranges a remap of title
//!   memory ended (v0.8.1 keeps them final): what keeping them would spare.
//! - `window_refresh_gate` (538), from event 652: probe P0, window refresh
//!   on the arena's GPU chunks a frame (threads' sum) against the pieces
//!   port's 1.0 ms gate; warns over it (build pieces).
//! - `cmd_alloc_state` (539), from event 653: A0, command allocators alive
//!   and the most one thread took in a frame: what shared allocators
//!   (G3-20) could save, and that they wait for G3-19.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{EventKind, EventRec};

/// The pieces port's gate: window refresh on the arena's GPU chunks, ms a
/// frame, threads' sum (port-pieces.md, step P0).
pub const PIECES_GATE_MS: f64 = 1.0;

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

fn frames_of(events: &[&EventRec]) -> u64 {
    events.iter().map(|e| u64::from(e.aux & 0x3fff)).sum::<u64>().max(1)
}

/// `finals_take_mode` (536).
pub fn finals_take_mode(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::FinalsTakeMode).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [take, how, taken, left] = last.p;
    let chosen = match how {
        0 => "the default with MUD_HOME_GPU",
        1 => "the default without MUD_HOME_GPU",
        _ => "set by MUD_FINALS_TAKE or MUD_AB",
    };
    let forced = take == 1 && how == 2;
    let mut v = Verdict::new(
        if forced { Severity::Warning } else { Severity::Info },
        if take == 1 {
            format!("Final ranges (MUD_FINALS): buffers the GPU writes taken ({chosen}): {taken} taken, {left} left to the home claim")
        } else {
            format!(
                "Final ranges (MUD_FINALS): buffers the GPU writes left to the home claim ({chosen}): {left} left, {taken} taken; \
                 only the CPU-written buffers of the heap are made final"
            )
        },
    );
    v.what = "MUD_FINALS used to take a buffer the GPU writes (its copy the GPU's alone, title writes and all) before the \
              MUD_HOME_GPU claim was reached. MUD_FINALS_TAKE (unset: off with MUD_HOME_GPU) leaves such buffers to the claim, \
              which keeps the title's writes going up."
        .into();
    v.cause = if forced {
        "MUD_FINALS_TAKE=1: the rule that once turned the player's car lime green is on; diagnostics only".into()
    } else {
        "as designed".into()
    };
    if forced {
        v.next.push("look at the player's car and skinned characters for a colour change; unset MUD_FINALS_TAKE".into());
    }
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "memory:finals_take_mode".into();
    vec![v]
}

/// `finals_remaps` (537).
pub fn finals_remaps(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::FinalsRemaps).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [heap, chunks] = unpack_u32x2(last.p[2]);
    let [heap_kb, chunk_kb] = unpack_u32x2(last.p[3]);
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Remaps of title memory ended {heap} final ranges of the heap and title blocks ({:.1} MB) and {chunks} streamed chunks \
             ({:.1} MB): each is copied again at its next use (larp-more-better v0.8.1 keeps them final)",
            heap_kb as f64 / 1024.0,
            chunk_kb as f64 / 1024.0
        ),
    );
    v.what = "A remap of title memory (a view mapped or unmapped by the runtime) ends what is final in it here; v0.8.1 only \
              counts it, on the premise that a remap shows the same pages. Ours also remaps for moved soft pages and texture RAM \
              given back, so the ranges still end."
        .into();
    v.cause = "remaps over final ranges".into();
    v.confidence = 0.6;
    cite(&mut v, &events);
    v.key = "memory:finals_remaps".into();
    vec![v]
}

/// The P0 numbers over `events` (event 652): ms a frame on the arena's GPU
/// chunks, arena other, outside, unclassed; windows a frame of the four;
/// MB a frame copied by the GPU chunks' windows.
fn window_numbers(events: &[&EventRec]) -> ([f64; 4], [f64; 4], f64) {
    let frames = frames_of(events) as f64;
    let mut us = [0u64; 4];
    let mut windows = [0u64; 4];
    let mut kb = 0u64;
    for e in events {
        let [a, b] = unpack_u32x2(e.p[0]);
        let [c, d] = unpack_u32x2(e.p[1]);
        for (i, x) in [a, b, c, d].into_iter().enumerate() {
            us[i] += x;
        }
        for (i, w) in unpack_u16x4(e.p[2]).into_iter().enumerate() {
            windows[i] += w;
        }
        kb += unpack_u32x2(e.p[3])[0];
    }
    (us.map(|u| u as f64 / 1000.0 / frames), windows.map(|w| w as f64 / frames), kb as f64 / 1024.0 / frames)
}

/// `window_refresh_gate` (538): probe P0.
pub fn window_refresh_gate(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::WindowRefreshSplit).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let (ms, windows, mb) = window_numbers(&events);
    let over = ms[0] > PIECES_GATE_MS;
    let gate = if over {
        format!("over the {PIECES_GATE_MS:.1} ms gate: build pieces")
    } else {
        format!("under the {PIECES_GATE_MS:.1} ms gate, pieces not needed for speed")
    };
    let mut v = Verdict::new(
        if over { Severity::Warning } else { Severity::Info },
        format!("window refresh on arena GPU chunks {:.2} ms a frame: {gate}", ms[0]),
    );
    v.what = format!(
        "Window refreshes a frame, threads' sum: arena GPU chunks {:.2} ms ({:.1} windows, {mb:.2} MB copied), other arena \
         memory {:.2} ms ({:.1}), outside the arena {:.2} ms ({:.1}), arena unclassed (the pager busy) {:.2} ms ({:.1}). Pieces \
         (larp-more-better v0.8.1) would replace only the first.",
        ms[0], windows[0], ms[1], windows[1], ms[2], windows[2], ms[3], windows[3]
    );
    let arena_windows = windows[0] + windows[1] + windows[3];
    v.cause = if arena_windows > 0.0 && windows[3] / arena_windows > 0.2 {
        "over a fifth of the arena's windows unclassed: the GPU chunks' figure is a floor (add the unclassed to bound it)".into()
    } else {
        "a window classed by its refreshed range's first byte".into()
    };
    v.next.push("P0's gate also holds at more than 2 ms in the scripted city route, or when the texture-RAM give-back is wanted".into());
    v.confidence = 0.7;
    cite(&mut v, &events);
    v.key = "perf:window_refresh_gate".into();
    vec![v]
}

/// `cmd_alloc_state` (539): A0.
pub fn cmd_alloc_state(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CmdAllocState).collect();
    let Some(last) = events.last() else { return Vec::new() };
    let [alive, waiting] = unpack_u32x2(last.p[0]);
    let mb = last.p[3] >> 20;
    let per_thread = events.iter().map(|e| unpack_u32x2(e.p[1])[0]).max().unwrap_or(0);
    let held = events.iter().map(|e| unpack_u32x2(e.p[1])[1]).max().unwrap_or(0);
    let (takes, frames) = events.iter().fold((0u64, 0u64), |(t, f), e| {
        let [a, b] = unpack_u32x2(e.p[2]);
        (t + a, f + b)
    });
    let a_frame = takes as f64 / frames.max(1) as f64;
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "Command allocators: {alive} alive (at least {mb} MB), {waiting} waiting; {a_frame:.0} taken a frame, the most one thread \
             took in a frame {per_thread}, the most held at once {held}"
        ),
    );
    v.what = "Each host list holds its own allocator from its reset to its submission. Shared allocators (larp-more-better \
              v0.8.1, G3-20) give a thread one a frame, shared by lists not open at once; ours keeps about 245 lists a frame open \
              until submission, so each still needs its own until G3-19 removes the tail state moves."
        .into();
    v.cause = if per_thread as f64 >= a_frame * 0.5 {
        "one thread takes most of the frame's allocators, each held to submission: sharing waits for G3-19".into()
    } else {
        "the takes are spread over threads".into()
    };
    v.confidence = 0.6;
    cite(&mut v, &events);
    v.key = "memory:cmd_alloc_state".into();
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
        assert!(finals_take_mode(&view(&[])).is_empty());
        assert!(finals_remaps(&view(&[])).is_empty());
        assert!(window_refresh_gate(&view(&[])).is_empty());
        assert!(cmd_alloc_state(&view(&[])).is_empty());
    }

    #[test]
    fn the_take_left_to_home_is_info_and_forced_warns() {
        let v = finals_take_mode(&view(&[ev(1, EventKind::FinalsTakeMode, [0, 0, 0, 12])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("left to the home claim (the default with MUD_HOME_GPU): 12 left, 0 taken"), "{}", v[0].title);
        let v = finals_take_mode(&view(&[ev(1, EventKind::FinalsTakeMode, [1, 2, 7, 0])]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("lime green"), "{}", v[0].cause);
    }

    #[test]
    fn remaps_are_told() {
        let v = finals_remaps(&view(&[ev(1, EventKind::FinalsRemaps, [0, 0, pack_u32x2(3, 5), pack_u32x2(2048, 512)])]));
        assert!(v[0].title.contains("ended 3 final ranges of the heap and title blocks (2.0 MB) and 5 streamed chunks (0.5 MB)"), "{}", v[0].title);
    }

    #[test]
    fn the_gate_is_read_a_frame() {
        // 60 frames a second, 24 ms of GPU chunk refreshes a second: 0.40 ms a frame.
        let under = [
            ev(1, EventKind::WindowRefreshSplit, [pack_u32x2(24_000, 6_000), pack_u32x2(60_000, 0), pack_u16x4(600, 120, 1200, 0), pack_u32x2(1024, 4096)]),
            ev(2, EventKind::WindowRefreshSplit, [pack_u32x2(24_000, 6_000), pack_u32x2(60_000, 0), pack_u16x4(600, 120, 1200, 0), pack_u32x2(1024, 4096)]),
        ];
        let v = window_refresh_gate(&view(&under));
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "window refresh on arena GPU chunks 0.40 ms a frame: under the 1.0 ms gate, pieces not needed for speed");
        assert!(v[0].what.contains("outside the arena 1.00 ms (20.0)"), "{}", v[0].what);
        let over = [ev(1, EventKind::WindowRefreshSplit, [pack_u32x2(90_000, 0), pack_u32x2(0, 30_000), pack_u16x4(600, 0, 0, 400), 0])];
        let v = window_refresh_gate(&view(&over));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1.50 ms a frame: over the 1.0 ms gate: build pieces"), "{}", v[0].title);
        assert!(v[0].cause.contains("floor"), "{}", v[0].cause);
    }

    #[test]
    fn allocators_are_told() {
        let e = [ev(1, EventKind::CmdAllocState, [pack_u32x2(880, 30), pack_u32x2(200, 870), pack_u32x2(15_000, 60), 880 << 20])];
        let v = cmd_alloc_state(&view(&e));
        assert!(
            v[0].title.contains("880 alive (at least 880 MB), 30 waiting; 250 taken a frame, the most one thread took in a frame 200, the most held at once 870"),
            "{}",
            v[0].title
        );
        assert!(v[0].cause.contains("G3-19"), "{}", v[0].cause);
    }
}
