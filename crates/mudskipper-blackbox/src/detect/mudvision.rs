//! Mud-Vision (2026-12-29): the CMAC engine's AMD-only frame generator (`gdfg::mudvision`,
//! `CMAC_AMD_MUDVISION`), from its events 1002-1023 (`schema::reserved_events::MUDVISION`). Every
//! event is recorded on an AMD card only; nothing recorded (every switch off, any other card): no
//! verdict. Windows are about 5 s: counts are summed over them, `_p99` fields taken at their worst.
//! The report shows these verdicts as their own "Mud-Vision" group (`report::md`).
//!
//! - `mudvision_state` (1002): info with the mode, the off reasons and the memory; a warning when it
//!   was asked for but off for any reason but "not an AMD card".
//! - `mudvision_cost` (1007): a warning when a slide's card time at the 50th percentile times the
//!   slides each real frame passes 1 ms a frame (the in-run stand-in for "the real frame 1 ms
//!   slower than the off control"; the A/B itself is the report's compare).
//! - `mudvision_blocking` (1009): a warning on any `present_block` (921) without the Mud-Vision bit
//!   while it was on (a submit-thread present), or a pacer present over 2 ms at the 99th percentile.
//! - `mudvision_spacing` (1010): a warning when the shown steps are off their grid by more than 1 ms
//!   or the content's time off its step by more than 0.5 ms, at the 99th percentile; the pacer's windows (`aux` 0)
//!   and the card's (`aux` 1, every picture where it flips), the worse of the two.
//! - `mudvision_inputs_missing` (1012): a warning when a switch is on but its input was not found
//!   (1008 copies that were not the upscaler's targets, 1008 aux 3 no N+1 stash made, 1012 no shadow
//!   maps, 1012 aux 2 backward masks no slide read, 1013 no reflection layer, 1014 nothing filled,
//!   1015 no turns).
//! - `mudvision_gate_storm` (1016): a warning when more than 30 % of the frames were gated; the stall line
//!   (aux [`GATES_STALL`]) beside it: a warning when slides were held off 10 s or more for a reason not expected
//!   outside play (the slide passes' warm-up above all).
//! - `mudvision_slides_made` (1021, with 1022): info with slide 1's counts and the pacer's; a warning when
//!   more than [`NOT_MADE_WARN_PCT`] % of the slides asked for were not made.
//! - `mudvision_anchor` (1023): info with the card lag of N's own picture; a warning when it had not run on
//!   the card when N+1 came in more than [`ANCHOR_LATE_WARN_PCT`] % of the frames.
//! - `mudvision_guard` (1019): an error on any fence or waitable timeout, or lists left unsent
//!   after an idle drain (the hang guard); a warning on idle drains over 1 s alone.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u16x4;
use crate::schema::{EventKind, EventRec};

/// `present_block`'s (921) `aux` bit for frame generation's present while Mud-Vision is on (the
/// pacer's; the GPU crate's `host::PRESENT_MUDVISION`). Bits 0-3: `copy_waits::PRESENT_*` and AMD.
pub const PRESENT_MUDVISION: u16 = 16;
/// 1002's `mode` bit 0: Mud-Vision on.
pub const MODE_ON: u64 = 1;
/// The off reasons (1002's `aux`), by number.
pub const OFF_REASONS: [&str; 9] = [
    "none",
    "not an AMD card",
    "GDFG not chosen",
    "no thin lists",
    "memory",
    "no present queue",
    "its passes failed",
    "the swap chain refused",
    "XeSS FG chosen",
];
/// The off reason "not an AMD card" (never a warning).
const OFF_NOT_AMD: u16 = 1;
/// Slide card time a real frame past which the cost warns (µs).
pub const COST_WARN_US: u64 = 1_000;
/// A pacer present at the 99th percentile past which it is said to block (µs).
pub const PRESENT_WARN_US: u64 = 2_000;
/// Spacing: steps off their grid at the 99th percentile (µs).
pub const STEP_ERR_WARN_US: u64 = 1_000;
/// Spacing: the content's time off its step at the 99th percentile (µs).
pub const CONTENT_ERR_WARN_US: u64 = 500;
/// The share of frames gated past which the gates are a storm, per cent.
pub const GATE_STORM_PCT: u64 = 30;

/// The share of slides not made (1021) past which it warns, per cent.
pub const NOT_MADE_WARN_PCT: u64 = 5;
/// The share of frames whose own picture had not run on the card when N+1 came (1023) past which
/// it warns, per cent.
pub const ANCHOR_LATE_WARN_PCT: u64 = 50;
/// 1023's `aux` for the latency line (the GPU crate's `present`, 2026-12-29): the title's present to N's
/// picture run on the card (= on the screen) p50 and p95 µs, the title's wait for the presenting lock p95 µs
/// and the waits over 2 ms.
pub const ANCHOR_LATENCY: u16 = 1;
/// The title's present held over 2 ms behind the pacer's presents in more than this share of frames, per cent:
/// a warning.
pub const TITLE_HELD_WARN_PCT: u64 = 10;
/// 1022's `aux` for the picture ring's line (`CMAC_AMD_MUDVISION_RING`, 2026-12-29): frames queued behind an earlier
/// one's slides, slides lost because their pictures were made again, presents that waited for a gate first, and title
/// presents that went another way with slides still queued.
pub const PACE_RING: u16 = 3;
/// 1012's `aux` for the shadows-follow line (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`, 2026-12-30): follow fields made
/// (one per real frame at most), gap-path slides made with the field, N+1 (mode 0) slides made with it, frames.
/// Every slide keeps its own path: the field is a step both paths read.
/// Not the shadow maps' line (aux 0): `inputs_missing` reads aux 0 only.
pub const SHADOW_FOLLOW: u16 = 1;
/// 1016's `aux` for the card's own cut line (`CMAC_AMD_MUDVISION_CUTS` and `_EDGEMOTION`, 2026-12-31): cut verdicts
/// read back from the card, of them cuts (slide 2 shown as N, judged on the card before N+1's colour), slides along
/// N+1's motion with the edge motion, frames. Not the gates' line (aux 0): `gate_storm` counts aux 0 only and says
/// this line's cuts beside it.
pub const GATES_CARD_CUTS: u16 = 1;
/// 1016's `aux` for the stall line (2026-12-31, the GPU crate's `present::GATES_STALL`): said when no slide was
/// planned for 2 s or more while Mud-Vision was on (again on a new reason, every 30 s, and once when slides came
/// again): the reason's code ([`STALL_WARMING`] 1, 2 GDFG made no frame to slide for, 3 no frame reached the
/// planner, 10 + the gate's number: 11 cut, 12 jump, 13 no velocity, 14 paused, 15 fast real, 16 remaking,
/// 17 unfocused, 18 memory, 19 no picture), ms with no slide, frames blocked, 1 when slides came again. The note
/// names the reason. Not the gates' line (aux 0).
pub const GATES_STALL: u16 = 2;
/// The stall line's code for the slide passes' warm-up (built off the pacer; no slide until it is done).
pub const STALL_WARMING: u64 = 1;
/// A stall at least this long (ms) is a warning when its reason is not one expected outside play.
pub const STALL_WARN_MS: u64 = 10_000;
/// 1012's `aux` for the backward checks' line (`CMAC_AMD_MUDVISION_BACK`, 2026-12-31): N's backward masks made (N-1
/// against N, one per real frame at most), gap-path slides made with the mask, N+1 (mode 0) slides made with it,
/// frames. Not the shadow maps' line (aux 0).
pub const SHADOW_BACK: u16 = 2;
/// 1012's `aux` for the gap-ahead rules' line (`CMAC_AMD_MUDVISION_GAPAHEAD`, 2026-12-31): gap slides the edge passes
/// made with any of the rules (class, reactive, thin, point), of them with the reactive pull, with the point read,
/// frames. Not the shadow maps' line (aux 0).
pub const SHADOW_GAPAHEAD: u16 = 3;
/// 1008's `aux` for N+1's stash line (`CMAC_AMD_MUDVISION_STEADY=nextstash`, 2026-12-31): N+1's stashes made, not made
/// (the pass refused, no size known, or GDFG's interpolator not ready: never waited for), mode-0 slides that bound
/// one, slides that asked and dropped it. Not the target check (aux 0).
pub const TARGET_NEXT: u16 = 3;
/// 1021's `aux` for slide 1's even line (`CMAC_AMD_MUDVISION_SLIDE1=even`, 2026-12-30): uneven camera steps
/// made with N+1's camera, uneven ones (or not judged, a camera missing) made as gap frames (N+1's camera not known
/// yet, or its matrices did not form), steady ones, and of all of them those that found N+1's camera known when
/// recorded. Made slides only. Not the counts' line (aux 0).
pub const SLIDE1_EVEN: u16 = 1;
/// 1021's `aux` for the slide paths line (2026-12-31): slides drawn along N+1's motion (mode 0), along N's own (the gap
/// path) because N+1's motion copy was not recorded yet, because it was recorded but not done on the card yet, and the
/// frames. Not the counts' line (aux 0).
pub const SLIDE1_PATHS: u16 = 2;
/// Slides the picture ring lost (1022 aux 3) past this share of the slides shown (1006), per cent: a warning.
pub const RING_LOST_WARN_PCT: u64 = 2;
/// 1022's `aux` for the ring's safety line (2026-12-29 night): the swap chain's presentation mode at the window's end
/// (0 not read, 1 composed by the desktop compositor, 2 overlay, 3 none, 4 composition failure), title presents
/// queued behind a frame still to send its own picture, card grid gates let go by the watchdog (held past 500 ms),
/// the ring on (1/0).
pub const PACE_SAFETY: u16 = 4;
/// 1022's `aux` for the catch-up's line (`CMAC_AMD_MUDVISION_CATCHUP`, 2026-12-31, GDFG's ready-first catch-up): own
/// pictures held to a step after the last picture let go (less an eighth at most), the longest such hold (µs), slides
/// let go by its late rule (over half a step late, or past two of the title's intervals; also in 1006's dropped), own
/// pictures let go at N+1 while held by it.
pub const PACE_CATCHUP: u16 = 5;

/// The presentation mode of 1022 aux 4 in words.
pub fn presentation_mode_text(mode: u64) -> &'static str {
    match mode {
        1 => "composed",
        2 => "overlay",
        3 => "not composed",
        4 => "composition failure",
        _ => "not read",
    }
}

/// The off reason's words.
pub fn off_reason(aux: u16) -> &'static str {
    OFF_REASONS.get(usize::from(aux)).copied().unwrap_or("unknown")
}

/// 1002's `mode` in words: on, the queue, the slide cap, the memory level.
pub fn mode_text(mode: u64) -> String {
    let queue = match (mode >> 1) & 3 {
        0 => "the present queue",
        1 => "a compute queue",
        2 => "the graphics queue",
        _ => "an unknown queue",
    };
    let level = match (mode >> 6) & 3 {
        0 => "full",
        1 => "reduced",
        2 => "off",
        _ => "not decided",
    };
    format!(
        "{}, slides on {queue}, cap {}, memory level {level}",
        if mode & MODE_ON != 0 { "on" } else { "off" },
        (mode >> 3) & 7
    )
}

fn of<'a>(view: &View<'a>, kind: EventKind) -> Vec<&'a EventRec> {
    view.events_of(kind).collect()
}

fn sum(events: &[&EventRec], i: usize) -> u64 {
    events.iter().map(|e| e.p[i]).sum()
}

fn most(events: &[&EventRec], i: usize) -> u64 {
    events.iter().map(|e| e.p[i]).max().unwrap_or(0)
}

/// A verdict citing `events` (first and last by time).
fn cite(mut v: Verdict, events: &[&EventRec], key: &str) -> Verdict {
    if let (Some(a), Some(b)) = (events.iter().min_by_key(|e| e.us), events.iter().max_by_key(|e| e.us)) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
        v.events = if a.id == b.id { vec![a.id] } else { vec![a.id, b.id] };
    }
    v.key = format!("gpu:mudvision:{key}");
    v
}

fn warning(title: String, cause: &str, next: &str) -> Verdict {
    let mut v = Verdict::new(Severity::Warning, title);
    v.cause = cause.into();
    v.confidence = 0.5;
    v.next.push(next.into());
    v
}

/// `mudvision_state` (1002).
pub fn state(view: &View<'_>) -> Vec<Verdict> {
    let states = of(view, EventKind::MudvisionState);
    let Some(last) = states.iter().max_by_key(|e| e.us) else { return Vec::new() };
    let mut reasons: Vec<u16> = states.iter().map(|e| e.aux).filter(|&a| a != 0).collect();
    reasons.sort_unstable();
    reasons.dedup();
    let on_frames: u64 = states.iter().filter(|e| e.p[0] & MODE_ON != 0).count() as u64;
    let mut what = format!(
        "last: {}, {} slides each real frame, {} MB made, {} frames; on in {on_frames} of {} reports",
        mode_text(last.p[0]),
        last.p[1],
        last.p[2],
        last.p[3],
        states.len()
    );
    if !reasons.is_empty() {
        what.push_str(&format!("; off for: {}", reasons.iter().map(|&a| off_reason(a)).collect::<Vec<_>>().join(", ")));
    }
    if let Some(m) = view.events_of(EventKind::MudvisionMemory).last() {
        what.push_str(&format!(
            "; memory: {} MB made, {} MB free of a {} MB budget on a {} GB card",
            m.p[0] >> 20,
            m.p[1],
            m.p[2],
            m.p[3]
        ));
    }
    let bad: Vec<u16> = reasons.iter().copied().filter(|&a| a != OFF_NOT_AMD).collect();
    let mut v = if bad.is_empty() {
        Verdict::new(Severity::Info, "Mud-Vision's state: mode, off reasons and memory as reported")
    } else {
        warning(
            format!(
                "Mud-Vision was asked for but off: {}",
                bad.iter().map(|&a| off_reason(a)).collect::<Vec<_>>().join(", ")
            ),
            "a condition it needs was missing (the off reason names it); GDFG ran as before",
            "read the log's mud-vision lines for the reason; memory: CMAC_AMD_MUDVISION_LOWMEM",
        )
    };
    v.what = what;
    vec![cite(v, &states, "state")]
}

/// `mudvision_cost` (1007).
pub fn cost(view: &View<'_>) -> Vec<Verdict> {
    let queue = of(view, EventKind::MudvisionQueue);
    if queue.is_empty() {
        return Vec::new();
    }
    // (The slides each real frame: the most any state reported, at least 1.)
    let slides = most(&of(view, EventKind::MudvisionState), 1).max(1);
    let p50 = most(&queue, 1);
    let per_frame = p50 * slides;
    let what = format!(
        "a slide's card time {:.2} ms at the 50th percentile ({:.2} ms at the 99th) × {slides} slides = {:.2} ms a real frame; wait before a slide {:.2} ms at the 99th",
        p50 as f64 / 1e3,
        most(&queue, 2) as f64 / 1e3,
        per_frame as f64 / 1e3,
        most(&queue, 0) as f64 / 1e3
    );
    let mut v = if per_frame > COST_WARN_US {
        warning(
            format!("Mud-Vision's slides cost {:.2} ms of card time a real frame", per_frame as f64 / 1e3),
            "the slide pass is heavier than planned (its M3 parts on, or a large window)",
            "fewer slides (CMAC_AMD_MUDVISION_SLIDES), or the M3 parts off, and compare against the off control",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's slide cost within 1 ms a real frame")
    };
    v.what = what;
    vec![cite(v, &queue, "cost")]
}

/// Whether Mud-Vision was on at `us`: as the last state report before it said; before the first
/// report, as the first one says (the engine says its state at its decision, before the first
/// present, and at each change), so the first seconds are not counted as off.
fn on_at(states: &[&EventRec], us: u64) -> bool {
    let at = states.iter().filter(|e| e.us <= us).max_by_key(|e| e.us);
    at.or_else(|| states.iter().min_by_key(|e| e.us)).is_some_and(|e| e.p[0] & MODE_ON != 0)
}

/// `mudvision_blocking` (1009).
pub fn blocking(view: &View<'_>) -> Vec<Verdict> {
    let mut states = of(view, EventKind::MudvisionState);
    states.sort_by_key(|e| e.us);
    let present = of(view, EventKind::MudvisionPresent);
    if states.is_empty() && present.is_empty() {
        return Vec::new();
    }
    let outside: Vec<&EventRec> = view
        .events_of(EventKind::PresentBlock)
        .filter(|e| e.aux & PRESENT_MUDVISION == 0 && on_at(&states, e.us))
        .collect();
    let p99 = most(&present, 0);
    let mut cited: Vec<&EventRec> = present.clone();
    cited.extend(outside.iter().copied());
    if cited.is_empty() {
        return Vec::new();
    }
    let what = format!(
        "pacer presents {:.2} ms at the 99th percentile, {} blocked, {} back buffers, frame latency {}; {} presents of 8 ms or more off the pacer while on",
        p99 as f64 / 1e3,
        sum(&present, 1),
        most(&present, 2),
        if present.iter().any(|e| e.p[3] != 0) { "set" } else { "not set" },
        outside.len()
    );
    let mut v = if !outside.is_empty() {
        warning(
            format!("{} presents blocked off Mud-Vision's pacer while it was on", outside.len()),
            "a present from the submit thread (under Mud-Vision only the pacer presents)",
            "the log's present lines; CMAC_AMD_MUDVISION=0 to compare",
        )
    } else if p99 > PRESENT_WARN_US {
        warning(
            format!("Mud-Vision's pacer presents took {:.1} ms at the 99th percentile", p99 as f64 / 1e3),
            "the present waited for a back buffer (too few buffers, or the frame latency not set)",
            "CMAC_AMD_MUDVISION_BUFFERS higher, or CMAC_AMD_MUDVISION_WAITABLE=1",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's presents: the pacer's alone, none blocking")
    };
    v.what = what;
    vec![cite(v, &cited, "blocking")]
}

/// 1010's windows of the pacer (`aux` 0) and of every picture on the card's timeline (`aux` 1: step error p99,
/// content error p99, step p95, step p50, µs).
fn spacing_of<'a>(view: &View<'a>) -> (Vec<&'a EventRec>, Vec<&'a EventRec>) {
    of(view, EventKind::MudvisionSpacing).into_iter().partition(|e| e.aux != SPACING_CARD)
}

/// 1010's `aux` for the card's timeline (the GPU crate's `cardgrid`, 2026-12-29).
pub const SPACING_CARD: u16 = 1;

/// `mudvision_spacing` (1010): the pacer's windows, and where the card's are recorded (`aux` 1) those, which are
/// what the screen saw, count too.
pub fn spacing(view: &View<'_>) -> Vec<Verdict> {
    let (sp, card) = spacing_of(view);
    if sp.is_empty() && card.is_empty() {
        return Vec::new();
    }
    let step = most(&sp, 0).max(most(&card, 0));
    let content = most(&sp, 1).max(most(&card, 1));
    let slides = of(view, EventKind::MudvisionSlides);
    let mut what = format!(
        "steps off their grid {:.2} ms, content off its step {:.2} ms at the worst window's 99th percentile; longest hold {:.1} ms; {} frames",
        step as f64 / 1e3,
        content as f64 / 1e3,
        most(&sp, 2) as f64 / 1e3,
        sum(&sp, 3)
    );
    if !slides.is_empty() {
        what.push_str(&format!(
            "; slides: {} shown, {} dropped early, {} added late, {} skipped by a gate",
            sum(&slides, 0),
            sum(&slides, 1),
            sum(&slides, 2),
            sum(&slides, 3)
        ));
    }
    if !card.is_empty() {
        let worst_p50 = most(&card, 3);
        let best_p50 = card.iter().map(|e| e.p[3]).min().unwrap_or(0);
        what.push_str(&format!(
            "; on the card (where each picture flips): steps p50 {:.2}-{:.2} ms, p95 up to {:.2} ms, off their grid {:.2} ms, content {:.2} ms at the worst window's 99th percentile",
            best_p50 as f64 / 1e3,
            worst_p50 as f64 / 1e3,
            most(&card, 2) as f64 / 1e3,
            most(&card, 0) as f64 / 1e3,
            most(&card, 1) as f64 / 1e3
        ));
    }
    let cited: Vec<&EventRec> = sp.iter().chain(card.iter()).copied().collect();
    let mut v = if step > STEP_ERR_WARN_US || content > CONTENT_ERR_WARN_US {
        warning(
            format!(
                "Mud-Vision's spacing was uneven: steps {:.1} ms, content {:.1} ms off at the 99th percentile",
                step as f64 / 1e3,
                content as f64 / 1e3
            ),
            "slides made late against their due time (the card busy), the real frames' times swinging, or slides paced on the processor's clock while the card runs N a frame or more later (they flip right behind N)",
            "1010 aux 1 (the card's steps); CMAC_AMD_MUDVISION_GRID=card; the 1007 queue waits",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's spacing even")
    };
    v.what = what;
    vec![cite(v, &cited, "spacing")]
}

/// `mudvision_inputs_missing` (1012): one verdict naming every input not found.
pub fn inputs_missing(view: &View<'_>) -> Vec<Verdict> {
    let mut missing = Vec::new();
    let mut cited = Vec::new();
    // (1008 aux 1 is the copy's skips, not the target check: only aux 0 is summed.)
    let target: Vec<&EventRec> = of(view, EventKind::MudvisionTarget).into_iter().filter(|e| e.aux == 0).collect();
    if !target.is_empty() {
        let frames = sum(&target, 3);
        let (motion, depth) = (sum(&target, 0), sum(&target, 1));
        if motion < frames || depth < frames {
            missing.push(format!(
                "next-frame motion and depth: {} and {} of {frames} copies were the upscaler's targets",
                motion, depth
            ));
            cited.extend(target.iter().copied());
        }
    }
    // (aux 1 is the shadows-follow line, not the maps: only aux 0 is summed.)
    let shadow: Vec<&EventRec> = of(view, EventKind::MudvisionShadow).into_iter().filter(|e| e.aux == 0).collect();
    if sum(&shadow, 3) > 0 && sum(&shadow, 0) == 0 {
        missing.push(format!("shadow maps: none found in {} frames", sum(&shadow, 3)));
        cited.extend(shadow.iter().copied());
    }
    // (1012 aux 2: BACK's masks made, but no slide of either path read one.)
    let back: Vec<&EventRec> = of(view, EventKind::MudvisionShadow).into_iter().filter(|e| e.aux == SHADOW_BACK).collect();
    if sum(&back, 0) > 0 && sum(&back, 1) + sum(&back, 2) == 0 {
        missing.push(format!("backward mask: {} made, read by no slide", sum(&back, 0)));
        cited.extend(back.iter().copied());
    }
    // (1008 aux 3: N+1's stash asked for, never made.)
    let next: Vec<&EventRec> = of(view, EventKind::MudvisionTarget).into_iter().filter(|e| e.aux == TARGET_NEXT).collect();
    if sum(&next, 1) > 0 && sum(&next, 0) == 0 {
        missing.push(format!("next-frame stash: none made, {} not stashed", sum(&next, 1)));
        cited.extend(next.iter().copied());
    }
    let reflect = of(view, EventKind::MudvisionReflect);
    if sum(&reflect, 2) > 0 && sum(&reflect, 0) == 0 {
        missing.push(format!("reflection layer: not found in {} frames", sum(&reflect, 2)));
        cited.extend(reflect.iter().copied());
    }
    let fill = of(view, EventKind::MudvisionFill);
    if sum(&fill, 2) > 0 && most(&fill, 0) > 0 && most(&fill, 1) == 0 {
        missing.push(format!("revealed fill: nothing filled in {} frames with revealed pixels", sum(&fill, 2)));
        cited.extend(fill.iter().copied());
    }
    let cam = of(view, EventKind::MudvisionInputcam);
    if sum(&cam, 3) > 0 && sum(&cam, 0) == 0 {
        missing.push(format!("input camera: no turns in {} frames", sum(&cam, 3)));
        cited.extend(cam.iter().copied());
    }
    if missing.is_empty() {
        return Vec::new();
    }
    let mut v = warning(
        format!("Mud-Vision switches on without their input: {}", missing.len()),
        "the input was not where the switch looks for it (another phase, format or binding in this scene)",
        "turn the switch off until its input is found; the capture (CMAC_AMD_MUDVISION_CAPTURE) shows the inputs",
    );
    v.what = missing.join("; ");
    vec![cite(v, &cited, "inputs_missing")]
}

/// The gated frames of one 1016 window: (the sum of every gate, the frames).
pub fn gated(e: &EventRec) -> (u64, u64) {
    let a: u64 = unpack_u16x4(e.p[0]).iter().sum();
    let b: u64 = unpack_u16x4(e.p[1]).iter().sum();
    (a + b + e.p[2], e.p[3])
}

/// `mudvision_gate_storm` (1016).
pub fn gate_storm(view: &View<'_>) -> Vec<Verdict> {
    let all = of(view, EventKind::MudvisionGates);
    let stalls: Vec<&EventRec> = all.iter().copied().filter(|e| e.aux == GATES_STALL).collect();
    let mut out: Vec<Verdict> = stall_verdict(&stalls).into_iter().collect();
    let (cards, gates): (Vec<&EventRec>, Vec<&EventRec>) =
        all.into_iter().filter(|e| e.aux != GATES_STALL).partition(|e| e.aux == GATES_CARD_CUTS);
    if gates.is_empty() {
        return out;
    }
    let (judged, cuts) = cards.iter().fold((0u64, 0u64), |(j, c), e| (j + e.p[0], c + e.p[1]));
    let (mut g, mut frames) = (0, 0);
    let mut by = [0u64; 9];
    for e in &gates {
        let (a, b) = gated(e);
        g += a;
        frames += b;
        for (i, n) in unpack_u16x4(e.p[0]).into_iter().chain(unpack_u16x4(e.p[1])).enumerate() {
            by[i] += n;
        }
        by[8] += e.p[2];
    }
    // (A frame closes at one gate only: the first that holds.)
    let g = g.min(frames);
    let names = ["cut", "jump", "no velocity", "paused", "fast real", "remaking", "unfocused", "memory", "no picture"];
    let list: Vec<String> = names.iter().zip(by).filter(|(_, n)| *n > 0).map(|(name, n)| format!("{name} {n}")).collect();
    let what = format!(
        "{g} of {frames} frames gated{}{}",
        if list.is_empty() { String::new() } else { format!(" ({})", list.join(", ")) },
        if judged > 0 { format!("; the card's cut verdicts: {cuts} cuts of {judged} slides judged") } else { String::new() }
    );
    let mut v = if frames > 0 && g * 100 > frames * GATE_STORM_PCT {
        warning(
            format!("Mud-Vision gated {g} of {frames} frames ({:.0} %)", g as f64 * 100.0 / frames as f64),
            "a gate held most of the run (the most counted names it): its input missing, or the scene outside what slides cover",
            "the gate's switch or threshold (CMAC_AMD_MUDVISION_JUMP for jumps); a gated frame is shown as plain GDFG",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's gates within 30 % of the frames")
    };
    v.what = what;
    out.insert(0, cite(v, &gates, "gate_storm"));
    out
}

/// The stall line's reason by its code (pure; tested).
pub fn stall_reason(code: u64) -> String {
    const GATES: [&str; 10] =
        ["open", "cut", "jump", "no velocity", "paused", "fast real", "remaking", "unfocused", "memory", "no picture"];
    match code {
        STALL_WARMING => "the slide passes still being built (warm-up)".into(),
        2 => "GDFG made no frame to slide for".into(),
        3 => "no frame reached the planner".into(),
        c if (10..20).contains(&c) => format!("gate: {}", GATES[(c - 10) as usize]),
        c => format!("reason {c}"),
    }
}

/// Reasons expected outside play (menus, loading, the window in the back, paused): no frame, no velocity,
/// paused, unfocused.
fn stall_expected(code: u64) -> bool {
    matches!(code, 3 | 13 | 14 | 17)
}

/// The stall lines (1016 aux [`GATES_STALL`]): the longest and its reason; a warning when a stall of
/// [`STALL_WARN_MS`] or more had a reason not expected outside play (the warm-up above all).
fn stall_verdict(stalls: &[&EventRec]) -> Option<Verdict> {
    let longest = stalls.iter().max_by_key(|e| e.p[1])?;
    let bad = stalls.iter().filter(|e| !stall_expected(e.p[0]) && e.p[1] >= STALL_WARN_MS).max_by_key(|e| e.p[1]);
    let what = format!(
        "{} stall lines; the longest {:.1} s with no slide, blocked by {}",
        stalls.len(),
        longest.p[1] as f64 / 1000.0,
        stall_reason(longest.p[0])
    );
    let mut v = match bad {
        Some(b) => warning(
            format!("Mud-Vision made no slides for {:.0} s: {}", b.p[1] as f64 / 1000.0, stall_reason(b.p[0])),
            "the reason named kept slides off while Mud-Vision was on (the warm-up: its passes still compiling)",
            "the reason's input or switch; for the warm-up, the shader cache (mudvision-shaders) and the warm-up's log line",
        ),
        None => Verdict::new(Severity::Info, "Mud-Vision's stalls: none long outside menus and loading"),
    };
    v.what = what;
    Some(cite(v, stalls, "stall"))
}

/// `mudvision_slides_made` (1021 `mudvision_slide1`, with 1022 `mudvision_pace`).
pub fn slides_made(view: &View<'_>) -> Vec<Verdict> {
    let (s1, even): (Vec<&EventRec>, Vec<&EventRec>) =
        of(view, EventKind::MudvisionSlide1).into_iter().partition(|e| e.aux != SLIDE1_EVEN);
    let (paths, s1): (Vec<&EventRec>, Vec<&EventRec>) = s1.into_iter().partition(|e| e.aux == SLIDE1_PATHS);
    let (safety, rest): (Vec<&EventRec>, Vec<&EventRec>) =
        of(view, EventKind::MudvisionPace).into_iter().partition(|e| e.aux == PACE_SAFETY);
    let (catchup, rest): (Vec<&EventRec>, Vec<&EventRec>) = rest.into_iter().partition(|e| e.aux == PACE_CATCHUP);
    let (pace, ring): (Vec<&EventRec>, Vec<&EventRec>) = rest.into_iter().partition(|e| e.aux != PACE_RING);
    if s1.is_empty() && paths.is_empty() && even.is_empty() && pace.is_empty() && ring.is_empty() && safety.is_empty() && catchup.is_empty() {
        return Vec::new();
    }
    let (camera, gap, fell_back, not_made) = (sum(&s1, 0), sum(&s1, 1), sum(&s1, 2), sum(&s1, 3));
    let asked = camera + gap + not_made;
    let what = format!(
        "slide 1: made camera {camera}, made gap {gap}, fell back {fell_back}, not made {not_made}; pacer: kept held {}, anchor moved {}, anchor gave up {}, fence-mode slides {}",
        sum(&pace, 0),
        sum(&pace, 1),
        sum(&pace, 2),
        sum(&pace, 3)
    );
    let mut what = what;
    let (lost, shown) = (sum(&ring, 1), sum(&of(view, EventKind::MudvisionSlides), 0));
    if !ring.is_empty() {
        what.push_str(&format!(
            "; picture ring: frames queued {}, slides lost {lost}, presents that waited for a gate {}, let go at a title present {}",
            sum(&ring, 0),
            sum(&ring, 2),
            sum(&ring, 3)
        ));
    }
    if !even.is_empty() {
        what.push_str(&format!(
            "; slide 1 even: uneven with N+1's camera {}, uneven made as gap {}, steady {}, N+1's camera known {}",
            sum(&even, 0),
            sum(&even, 1),
            sum(&even, 2),
            sum(&even, 3)
        ));
    }
    if !paths.is_empty() {
        what.push_str(&format!(
            "; slide paths: along N+1's motion {}, along N's own with no copy of N+1's motion yet {}, with N+1's copy not done on the card {} ({} frames)",
            sum(&paths, 0),
            sum(&paths, 1),
            sum(&paths, 2),
            sum(&paths, 3)
        ));
    }
    if !catchup.is_empty() {
        what.push_str(&format!(
            "; catch-up: own pictures held {} (longest {} µs), late slides let go {}, own pictures let go while held {}",
            sum(&catchup, 0),
            catchup.iter().map(|e| e.p[1]).max().unwrap_or(0),
            sum(&catchup, 2),
            sum(&catchup, 3)
        ));
    }
    let watchdog = sum(&safety, 2);
    if !safety.is_empty() {
        let composed = safety.iter().filter(|e| e.p[0] == 1).count();
        let last = safety.last().map_or(0, |e| e.p[0]);
        what.push_str(&format!(
            "; presentation {} ({composed} of {} windows composed), title presents queued behind an own picture {}, gates let go by the watchdog {watchdog}",
            presentation_mode_text(last),
            safety.len(),
            sum(&safety, 1)
        ));
    }
    let mut v = if watchdog > 0 {
        warning(
            format!("Mud-Vision's card grid gate watchdog let every gate go {watchdog} times"),
            "a gate was held past 500 ms: the card grid's thread did not let it go (its anchor never seen run, or the thread held up)",
            "1022 aux 4; 1019; CMAC_AMD_MUDVISION_RING=0 or CMAC_AMD_MUDVISION_GRID=cpu",
        )
    } else if lost > 0 && lost * 100 > shown.max(1) * RING_LOST_WARN_PCT {
        warning(
            format!("Mud-Vision's picture ring lost {lost} slides ({shown} shown)"),
            "a frame's slides were still unsent when its pictures were needed again three frames later (the pacer or the card's gates far behind)",
            "1022 aux 3; 1010 aux 1; CMAC_AMD_MUDVISION_RING=0",
        )
    } else if asked > 0 && not_made * 100 > asked * NOT_MADE_WARN_PCT {
        warning(
            format!("Mud-Vision did not make {not_made} of {asked} slides"),
            "a slide's inputs were missing at record time (no HUD-less copy with N+1's motion, or slide 1 refused)",
            "the log's slide lines; CMAC_AMD_MUDVISION_SLIDE1=gap",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's slides made")
    };
    v.what = what;
    let mut cited = s1;
    cited.extend(even);
    cited.extend(paths);
    cited.extend(pace);
    cited.extend(ring);
    cited.extend(safety);
    vec![cite(v, &cited, "slides_made")]
}

/// `mudvision_anchor` (1023 `mudvision_anchor`, with 1010's frames).
pub fn anchor(view: &View<'_>) -> Vec<Verdict> {
    let (a, latency): (Vec<&EventRec>, Vec<&EventRec>) =
        of(view, EventKind::MudvisionAnchor).into_iter().partition(|e| e.aux != ANCHOR_LATENCY);
    if a.is_empty() && latency.is_empty() {
        return Vec::new();
    }
    let frames = sum(&spacing_of(view).0, 3);
    let (lag_p50, lag_p95, pending, warming) = (most(&a, 0), most(&a, 1), sum(&a, 2), sum(&a, 3));
    let mut what = format!(
        "card lag of N's picture p50 {lag_p50} us, p95 {lag_p95} us (worst windows); not run when N+1 came {pending} of {frames} frames; planned with no slide while the passes were built {warming}"
    );
    if !latency.is_empty() {
        what.push_str(&format!(
            "; latency, the title's present to N on the screen, p50 {} us, p95 {} us (worst windows); the title's present held behind the pacer's p95 {} us, over 2 ms {} times",
            most(&latency, 0),
            most(&latency, 1),
            most(&latency, 2),
            sum(&latency, 3)
        ));
    }
    let held = sum(&latency, 3);
    let mut v = if frames > 0 && held * 100 > frames * TITLE_HELD_WARN_PCT {
        warning(
            format!("the title's present waited over 2 ms behind the pacer's presents in {held} of {frames} frames"),
            "the pacer holds the presenting lock through a Present call that blocks (presents queued behind the card grid's gates)",
            "1009 blocked; PresentMon MsInPresentAPI by position; CMAC_AMD_MUDVISION_GRID=cpu or fewer slides",
        )
    } else if frames > 0 && pending * 100 > frames * ANCHOR_LATE_WARN_PCT {
        warning(
            format!("N's picture ran on the card after N+1 came in {pending} of {frames} frames"),
            "the card runs more than a frame behind the title's presents (GPU-bound with a deep queue): slides paced on the processor's clock reach the screen right behind N",
            "1023's card lag; PresentMon's displayed spacing; a lower setting or a frame cap",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's anchor against the card")
    };
    v.what = what;
    let mut cited = a;
    cited.extend(latency);
    vec![cite(v, &cited, "anchor")]
}

/// `mudvision_guard` (1019).
pub fn guard(view: &View<'_>) -> Vec<Verdict> {
    let ev = of(view, EventKind::MudvisionGuard);
    if ev.is_empty() {
        return Vec::new();
    }
    let (frac, waitable, drains, unsent) = (sum(&ev, 0), sum(&ev, 1), sum(&ev, 2), sum(&ev, 3));
    let what = format!(
        "fraction-fence timeouts {frac}, waitable timeouts {waitable}, idle drains over 1 s {drains}, lists left unsent {unsent}"
    );
    let mut v = if frac + waitable + unsent > 0 {
        let mut v = Verdict::new(
            Severity::Problem,
            format!("Mud-Vision's hang guard fired: {} timeouts, {unsent} lists left unsent", frac + waitable),
        );
        v.cause = "a wait that should end within a frame did not (a fence never signalled, or the card hung)".into();
        v.confidence = 0.7;
        v.next.push("CMAC_AMD_MUDVISION=0 until the hang is found; the log's guard lines name the wait".into());
        v
    } else if drains > 0 {
        warning(
            format!("Mud-Vision's idle drains took over 1 s: {drains}"),
            "the queues took long to empty at a pause or a menu",
            "the log's guard lines",
        )
    } else {
        Verdict::new(Severity::Info, "Mud-Vision's hang guard quiet")
    };
    v.what = what;
    vec![cite(v, &ev, "guard")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u16x4;

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000, frame: id as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view<'a>(e: &'a [EventRec]) -> View<'a> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    /// Mode bits as the engine writes them: on, compute queue, cap 2, full.
    const MODE: u64 = 1 | (1 << 1) | (2 << 3);

    #[test]
    fn nothing_without_events() {
        let none = view(&[]);
        for run in [state, cost, blocking, spacing, inputs_missing, gate_storm, guard] {
            assert!(run(&none).is_empty());
        }
        // (A present block alone, Mud-Vision never reported: not ours.)
        let e = [ev(1, EventKind::PresentBlock, 4, [9_000, 0, 3, 0])];
        assert!(blocking(&view(&e)).is_empty());
    }

    #[test]
    fn state_info_and_asked_but_off() {
        let v = state(&view(&[ev(1, EventKind::MudvisionState, 0, [MODE, 2, 90, 600])]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("on, slides on a compute queue, cap 2, memory level full"), "{}", v[0].what);
        // (Not an AMD card: info.)
        let v = state(&view(&[ev(1, EventKind::MudvisionState, 1, [0, 0, 0, 0])]));
        assert_eq!(v[0].severity, Severity::Info);
        // (Memory: a warning naming it.)
        let e = [ev(1, EventKind::MudvisionState, 0, [MODE, 2, 90, 600]), ev(2, EventKind::MudvisionState, 4, [3 << 6, 0, 0, 10])];
        let v = state(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("memory"), "{}", v[0].title);
        assert_eq!(off_reason(8), "XeSS FG chosen");
        assert_eq!(off_reason(99), "unknown");
    }

    #[test]
    fn cost_warns_past_a_millisecond_a_frame() {
        let st = ev(1, EventKind::MudvisionState, 0, [MODE, 3, 90, 600]);
        let ok = [st, ev(2, EventKind::MudvisionQueue, 1, [100, 300, 500, 600])];
        assert_eq!(cost(&view(&ok))[0].severity, Severity::Info);
        let bad = [st, ev(2, EventKind::MudvisionQueue, 1, [100, 400, 700, 600])];
        let v = cost(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1.20 ms"), "{}", v[0].title);
    }

    #[test]
    fn blocking_warns_on_a_submit_thread_present_or_a_slow_pacer() {
        let on = ev(1, EventKind::MudvisionState, 0, [MODE, 2, 90, 600]);
        let pacer = ev(2, EventKind::MudvisionPresent, 0, [500, 0, 4, 1]);
        // (The pacer's block carries the bit: no warning.)
        let e = [on, pacer, ev(3, EventKind::PresentBlock, 4 | PRESENT_MUDVISION, [9_000, 0, 4, 0])];
        assert_eq!(blocking(&view(&e))[0].severity, Severity::Info);
        let e = [on, pacer, ev(3, EventKind::PresentBlock, 4, [9_000, 0, 4, 0])];
        let v = blocking(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("1 presents blocked off"), "{}", v[0].title);
        // (Before the first report: as the first report says, on from the start.)
        let e = [ev(1, EventKind::PresentBlock, 4, [9_000, 0, 4, 0]), ev(2, EventKind::MudvisionState, 0, [MODE, 2, 90, 600]), pacer];
        assert_eq!(blocking(&view(&e))[0].severity, Severity::Warning);
        let off = ev(2, EventKind::MudvisionState, 2, [MODE & !MODE_ON, 2, 90, 600]);
        let e = [ev(1, EventKind::PresentBlock, 4, [9_000, 0, 4, 0]), off, pacer];
        assert_eq!(blocking(&view(&e))[0].severity, Severity::Info, "off from the start: not counted");
        // Turned off mid-run (said at the change): a later block is not counted.
        let e = [on, ev(2, EventKind::MudvisionState, 2, [MODE & !MODE_ON, 2, 90, 600]), pacer, ev(5, EventKind::PresentBlock, 4, [9_000, 0, 4, 0])];
        assert_eq!(blocking(&view(&e))[0].severity, Severity::Info);
        let e = [on, ev(2, EventKind::MudvisionPresent, 0, [2_500, 3, 4, 0])];
        let v = blocking(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].next[0].contains("CMAC_AMD_MUDVISION_BUFFERS"), "{:?}", v[0].next);
    }

    #[test]
    fn spacing_reads_the_cards_timeline() {
        // (The pacer's line even, the card's not: the card's is what the screen saw.)
        let e = [
            ev(1, EventKind::MudvisionSpacing, 0, [300, 200, 9_000, 300]),
            ev(2, EventKind::MudvisionSpacing, SPACING_CARD, [17_000, 5_000, 18_800, 1_340]),
        ];
        let v = spacing(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("steps p50 1.34-1.34 ms"), "{}", v[0].what);
        assert!(v[0].what.contains("300 frames"), "aux 1 is not frames: {}", v[0].what);
        let even = [ev(1, EventKind::MudvisionSpacing, SPACING_CARD, [900, 400, 6_100, 5_300])];
        assert_eq!(spacing(&view(&even))[0].severity, Severity::Info);
        // (The anchor's frames are aux 0's only.)
        let a = [
            ev(1, EventKind::MudvisionAnchor, 0, [30_000, 33_000, 200, 0]),
            ev(2, EventKind::MudvisionSpacing, 0, [0, 0, 0, 250]),
            ev(3, EventKind::MudvisionSpacing, SPACING_CARD, [0, 0, 0, 5_300]),
        ];
        assert!(anchor(&view(&a))[0].what.contains("200 of 250 frames"), "{}", anchor(&view(&a))[0].what);
    }

    #[test]
    fn spacing_warns_on_steps_or_content() {
        assert_eq!(spacing(&view(&[ev(1, EventKind::MudvisionSpacing, 0, [800, 400, 9_000, 300])]))[0].severity, Severity::Info);
        assert_eq!(spacing(&view(&[ev(1, EventKind::MudvisionSpacing, 0, [1_200, 400, 9_000, 300])]))[0].severity, Severity::Warning);
        let e = [ev(1, EventKind::MudvisionSpacing, 0, [800, 600, 9_000, 300]), ev(2, EventKind::MudvisionSlides, 0, [600, 3, 1, 4])];
        let v = spacing(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].what.contains("600 shown"), "{}", v[0].what);
    }

    #[test]
    fn inputs_missing_names_each_input() {
        // (Everything found: no verdict.)
        let ok = [
            ev(1, EventKind::MudvisionTarget, 0, [300, 300, 300, 300]),
            ev(2, EventKind::MudvisionShadow, 0, [300, 0, 290, 300]),
            ev(3, EventKind::MudvisionReflect, 0, [300, 300, 300, 0]),
            ev(4, EventKind::MudvisionFill, 0, [20, 900, 300, 0]),
            ev(5, EventKind::MudvisionInputcam, 0, [40, 0, 3, 300]),
        ];
        assert!(inputs_missing(&view(&ok)).is_empty());
        let bad = [
            ev(1, EventKind::MudvisionTarget, 0, [250, 300, 300, 300]),
            ev(2, EventKind::MudvisionShadow, 0, [0, 0, 0, 300]),
            ev(3, EventKind::MudvisionReflect, 0, [0, 0, 300, 0]),
            ev(4, EventKind::MudvisionFill, 0, [20, 0, 300, 0]),
            ev(5, EventKind::MudvisionInputcam, 0, [0, 0, 0, 300]),
        ];
        let v = inputs_missing(&view(&bad));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.ends_with(": 5"), "{}", v[0].title);
        for word in ["motion", "shadow maps", "reflection", "fill", "input camera"] {
            assert!(v[0].what.contains(word), "{word}: {}", v[0].what);
        }
        // (Nothing revealed: nothing to fill.)
        assert!(inputs_missing(&view(&[ev(1, EventKind::MudvisionFill, 0, [0, 0, 300, 0])])).is_empty());
        // (1012 aux 1 is the shadows-follow line, no maps asked: not read as shadow maps missing.)
        assert!(inputs_missing(&view(&[ev(1, EventKind::MudvisionShadow, SHADOW_FOLLOW, [200, 600, 0, 300])])).is_empty());
        // (1008 aux 1 is the copy's skips: not summed into the target check.)
        let skips = [
            ev(1, EventKind::MudvisionTarget, 0, [300, 300, 300, 300]),
            ev(2, EventKind::MudvisionTarget, 1, [4, 0, 0, 900]),
        ];
        assert!(inputs_missing(&view(&skips)).is_empty());
    }

    /// BACK's line (1012 aux 2), the gap-ahead line (1012 aux 3) and N+1's stash line (1008 aux 3): healthy lines
    /// say nothing and are not read as the maps or the target check; a mask no slide read, or no N+1 stash made, is
    /// named.
    #[test]
    fn the_back_gapahead_and_next_stash_lines() {
        let ok = [
            ev(1, EventKind::MudvisionShadow, SHADOW_BACK, [300, 600, 300, 300]),
            ev(2, EventKind::MudvisionShadow, SHADOW_GAPAHEAD, [600, 0, 0, 300]),
            ev(3, EventKind::MudvisionTarget, TARGET_NEXT, [290, 10, 280, 5]),
        ];
        assert!(inputs_missing(&view(&ok)).is_empty());
        let unread = [ev(1, EventKind::MudvisionShadow, SHADOW_BACK, [300, 0, 0, 300])];
        let v = inputs_missing(&view(&unread));
        assert_eq!(v.len(), 1);
        assert!(v[0].what.contains("backward mask: 300 made, read by no slide"), "{}", v[0].what);
        let never = [ev(1, EventKind::MudvisionTarget, TARGET_NEXT, [0, 300, 0, 300])];
        let v = inputs_missing(&view(&never));
        assert_eq!(v.len(), 1);
        assert!(v[0].what.contains("next-frame stash: none made, 300 not stashed"), "{}", v[0].what);
        assert_ne!(SHADOW_BACK, SHADOW_FOLLOW);
        assert_ne!(SHADOW_GAPAHEAD, SHADOW_BACK);
    }

    #[test]
    fn anchor_warns_when_the_card_runs_past_the_next_frame() {
        assert!(anchor(&view(&[])).is_empty());
        let e = [
            ev(1, EventKind::MudvisionAnchor, 0, [21_000, 26_000, 200, 3]),
            ev(2, EventKind::MudvisionSpacing, 0, [0, 0, 0, 250]),
        ];
        let v = anchor(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("200 of 250"), "{}", v[0].title);
        assert!(v[0].what.contains("p50 21000 us") && v[0].what.contains("built 3"), "{}", v[0].what);
        let e = [
            ev(1, EventKind::MudvisionAnchor, 0, [3_000, 6_000, 10, 0]),
            ev(2, EventKind::MudvisionSpacing, 0, [0, 0, 0, 250]),
        ];
        assert_eq!(anchor(&view(&e))[0].severity, Severity::Info);
        // The latency line (aux 1) is read apart: its fields are not the card lag's.
        let e = [
            ev(1, EventKind::MudvisionAnchor, 0, [3_000, 6_000, 10, 0]),
            ev(2, EventKind::MudvisionAnchor, ANCHOR_LATENCY, [29_000, 31_000, 9_000, 40]),
            ev(3, EventKind::MudvisionSpacing, 0, [0, 0, 0, 250]),
        ];
        let v = anchor(&view(&e));
        assert!(v[0].what.contains("p50 3000 us") && v[0].what.contains("N on the screen, p50 29000 us"), "{}", v[0].what);
        assert_eq!(v[0].severity, Severity::Warning, "40 of 250 frames held: {}", v[0].title);
        let quiet = [e[0], ev(2, EventKind::MudvisionAnchor, ANCHOR_LATENCY, [20_000, 22_000, 300, 2]), e[2]];
        assert_eq!(anchor(&view(&quiet))[0].severity, Severity::Info);
    }

    #[test]
    fn slides_made_warns_past_five_percent_not_made() {
        assert!(slides_made(&view(&[])).is_empty());
        let e = [ev(1, EventKind::MudvisionSlide1, 0, [0, 200, 0, 5]), ev(2, EventKind::MudvisionPace, 1, [3, 7, 1, 50])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("not made 5") && v[0].what.contains("anchor moved 7"), "{}", v[0].what);
        assert_eq!(v[0].events.len(), 2);
        let e = [ev(1, EventKind::MudvisionSlide1, 0, [10, 80, 2, 20])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("20 of 110"), "{}", v[0].title);
        // Slide 1's even line (1021 aux 1) is read apart: it adds no slides to the counts above.
        let e = [ev(1, EventKind::MudvisionSlide1, 0, [12, 188, 0, 0]), ev(2, EventKind::MudvisionSlide1, SLIDE1_EVEN, [12, 9, 179, 110])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].what.contains("made camera 12, made gap 188, fell back 0, not made 0"), "{}", v[0].what);
        assert!(v[0].what.contains("uneven with N+1's camera 12, uneven made as gap 9, steady 179, N+1's camera known 110"), "{}", v[0].what);
        assert_eq!(v[0].events.len(), 2);
        // The paths line (1021 aux 2) is read apart too: no slides added, said with its reasons.
        let e = [ev(1, EventKind::MudvisionSlide1, 0, [0, 225, 0, 0]), ev(2, EventKind::MudvisionSlide1, SLIDE1_PATHS, [3, 1, 222, 230])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].what.contains("made camera 0, made gap 225, fell back 0, not made 0"), "{}", v[0].what);
        assert!(v[0].what.contains("along N+1's motion 3, along N's own with no copy of N+1's motion yet 1, with N+1's copy not done on the card 222 (230 frames)"), "{}", v[0].what);
        assert_eq!(v[0].events.len(), 2);
        // The picture ring's line (1022 aux 3) is apart from the pacer's: info, then a warning past 2 % lost.
        let e = [
            ev(1, EventKind::MudvisionPace, 2, [0, 0, 0, 300]),
            ev(2, EventKind::MudvisionPace, PACE_RING, [240, 1, 600, 0]),
            ev(3, EventKind::MudvisionSlides, 0, [600, 1, 0, 0]),
        ];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("fence-mode slides 300") && v[0].what.contains("frames queued 240, slides lost 1"), "{}", v[0].what);
        let e = [ev(1, EventKind::MudvisionPace, PACE_RING, [240, 30, 600, 2]), ev(2, EventKind::MudvisionSlides, 0, [600, 30, 0, 0])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("lost 30 slides (600 shown)"), "{}", v[0].title);
        // The ring's safety line (1022 aux 4) is read apart: the presentation mode, then a warning on any watchdog fire.
        let e = [
            ev(1, EventKind::MudvisionPace, PACE_RING, [240, 0, 600, 0]),
            ev(2, EventKind::MudvisionPace, PACE_SAFETY, [1, 120, 0, 1]),
            ev(3, EventKind::MudvisionPace, PACE_SAFETY, [3, 110, 0, 1]),
            ev(4, EventKind::MudvisionSlides, 0, [600, 0, 0, 0]),
        ];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].what.contains("presentation not composed (1 of 2 windows composed)") && v[0].what.contains("own picture 230"),
            "{}",
            v[0].what
        );
        // (The safety line's fields are not the pacer's: kept held stays 0.)
        assert!(v[0].what.contains("kept held 0"), "{}", v[0].what);
        let e = [ev(1, EventKind::MudvisionPace, PACE_SAFETY, [1, 0, 2, 1])];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("watchdog let every gate go 2 times"), "{}", v[0].title);
        assert_eq!(presentation_mode_text(0), "not read");
        // The catch-up's line (1022 aux 5) is read apart too: its holds are not the pacer's kept held.
        let e = [
            ev(1, EventKind::MudvisionPace, PACE_CATCHUP, [12, 2_400, 3, 1]),
            ev(2, EventKind::MudvisionPace, PACE_CATCHUP, [8, 3_100, 0, 0]),
        ];
        let v = slides_made(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(
            v[0].what.contains("catch-up: own pictures held 20 (longest 3100 µs), late slides let go 3, own pictures let go while held 1")
                && v[0].what.contains("kept held 0"),
            "{}",
            v[0].what
        );
    }

    #[test]
    fn gate_storm_past_thirty_percent() {
        let e = [ev(1, EventKind::MudvisionGates, 0, [pack_u16x4(10, 5, 0, 0), pack_u16x4(0, 0, 10, 0), 5, 100])];
        let v = gate_storm(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("30 of 100") && v[0].what.contains("unfocused 10"), "{}", v[0].what);
        let e = [ev(1, EventKind::MudvisionGates, 0, [pack_u16x4(30, 0, 0, 1), 0, 0, 100])];
        let v = gate_storm(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("31 of 100"), "{}", v[0].title);
        assert_eq!(gated(&e[0]), (31, 100));
    }

    #[test]
    fn the_card_cut_line_is_said_beside_the_gates_never_counted_as_one() {
        let gates = ev(1, EventKind::MudvisionGates, 0, [pack_u16x4(10, 5, 0, 0), 0, 0, 100]);
        let card = ev(2, EventKind::MudvisionGates, GATES_CARD_CUTS, [90, 3, 90, 100]);
        let v = gate_storm(&view(&[gates, card]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("15 of 100") && v[0].what.contains("3 cuts of 90 slides judged"), "{}", v[0].what);
        // (The card line alone is no gate window.)
        assert!(gate_storm(&view(&[card])).is_empty());
    }

    #[test]
    fn a_long_warm_up_stall_is_a_warning_never_a_gate_window() {
        // (2026-12-31: 91 s of play with no slide while the slide passes compiled.)
        let warm = ev(1, EventKind::MudvisionGates, GATES_STALL, [STALL_WARMING, 91_000, 4_400, 1]);
        let menu = ev(2, EventKind::MudvisionGates, GATES_STALL, [3, 120_000, 3_000, 1]);
        let v = gate_storm(&view(&[warm, menu]));
        assert_eq!(v.len(), 1, "no gate window: the stall verdict alone");
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("91 s") && v[0].title.contains("warm-up"), "{}", v[0].title);
        assert!(v[0].what.contains("120.0 s") && v[0].what.contains("no frame reached the planner"), "{}", v[0].what);
        // (Menus and loading alone: info.)
        let v = gate_storm(&view(&[menu]));
        assert_eq!(v[0].severity, Severity::Info);
        // (Beside a gate window: the gates' verdict first, its counts without the stall line.)
        let gates = ev(3, EventKind::MudvisionGates, 0, [pack_u16x4(10, 5, 0, 0), 0, 0, 100]);
        let v = gate_storm(&view(&[gates, warm]));
        assert_eq!(v.len(), 2);
        assert!(v[0].what.contains("15 of 100"), "{}", v[0].what);
        assert_eq!(stall_reason(13), "gate: no velocity");
        assert_eq!(stall_reason(19), "gate: no picture");
        assert_eq!(stall_reason(99), "reason 99");
    }

    #[test]
    fn guard_is_an_error_on_any_timeout() {
        assert_eq!(guard(&view(&[ev(1, EventKind::MudvisionGuard, 0, [0, 0, 0, 0])]))[0].severity, Severity::Info);
        assert_eq!(guard(&view(&[ev(1, EventKind::MudvisionGuard, 0, [0, 0, 2, 0])]))[0].severity, Severity::Warning);
        for p in [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 0, 3]] {
            assert!(guard(&view(&[ev(1, EventKind::MudvisionGuard, 0, p)]))[0].severity >= Severity::Problem, "{p:?}");
        }
    }

    #[test]
    fn mode_text_reads_the_memory_lanes_bits() {
        assert_eq!(mode_text(0), "off, slides on the present queue, cap 0, memory level full");
        assert_eq!(mode_text(1 | (2 << 1) | (3 << 3) | (1 << 6)), "on, slides on the graphics queue, cap 3, memory level reduced");
        assert!(mode_text(3 << 6).ends_with("not decided"));
    }
}
