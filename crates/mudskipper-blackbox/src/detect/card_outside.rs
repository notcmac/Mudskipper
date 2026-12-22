//! Lane m-card (2026-12-22, plan items M-1 and M-3): what the card's time
//! outside the title's lists is (`card_outside`, events 531 and 532), and
//! what the timed runs' timestamp slabs hold of memory (`stamp_slab_memory`,
//! event 530).
//!
//! Why: the costs line's "between lists" and the spikes' "outside lists"
//! were one number, 2.3-3.9 ms a frame in the city and nearly all of a long
//! card frame's growth (+17 ms), and the report called those frames the
//! title's "card spikes" though no pass of the title's grew. Split, it
//! names the work: the paging fence, a queue wait of ours, the title or our
//! line calling late, or the change of list. And the timed runs kept some
//! 0.9 GB of memory and as much of the card in timestamp slabs that only
//! piled up; they are reused and capped now, and this keeps them from
//! creeping back.
//!
//! Lane fx-card (the same day, after the lane's review): the split adds up
//! (every part is in the title's sum, the ninth cause and what was not
//! counted come from `card_outside_parts`, event 533), the windows our menu
//! was open in or with lists refused a place are left out and counted, the
//! probe's own share (the lists' end copies of their timestamps) is told
//! apart from the card's idle time, `card_outside_sum` (422, event 534)
//! checks the parts against the frame, and `card_timing_ab` (423, event
//! 535) reads what level 1 costs when `MUD_AB` flips it inside one launch.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// The causes of the time outside the title's lists, in order (as the GPU
/// crate's `host::costs::outside::CAUSES`): the first eight are event
/// `card_outside`'s fields, the ninth is `card_outside_parts`' first.
pub const CAUSES: [&str; 9] = [
    "list boundaries",
    "empty queue: the title had not called",
    "empty queue: our line taking up and preparing the list",
    "empty queue: before the take-up or the call, the title's call not noted (our own lists too)",
    "list in hand: a queue wait of ours seen pending",
    "list in hand: the paging fence seen pending (new memory made resident)",
    "list in hand: not named (evictions, another process, work in the list before its first timed pass)",
    "call not noted",
    "list in hand: untimed lists ran there (ours at level 1, the title's with no timed pass)",
];

/// Our line's part (late calls, queue waits of ours) a frame from which
/// `card_outside` warns, ms.
pub const OURS_WARN_MS: f64 = 0.5;
/// The paging fence's part a frame from which it warns, ms.
pub const PAGING_WARN_MS: f64 = 0.5;

/// Bit 14 of the windows' `aux`: our menu was open in the window.
pub const MENU_AUX: u16 = 0x4000;
/// `card_outside_parts`' flag: the probe's own is among the causes (level
/// 1, estimated); clear: measured and in none (level 2).
pub const PARTS_PROBE_INSIDE: u64 = 1;

/// The frames an event covers (its `aux`, at least one).
fn frames(e: &EventRec) -> u64 {
    u64::from(e.aux & 0x3fff).max(1)
}

/// Whether our menu was open in the event's window.
fn menu(e: &EventRec) -> bool {
    e.aux & MENU_AUX != 0
}

/// The first eight causes' µs a frame of a `card_outside` event. Pure.
fn causes_of(e: &EventRec) -> [u64; 8] {
    let mut out = [0u64; 8];
    for (i, p) in e.p.iter().enumerate() {
        let [a, b] = unpack_u32x2(*p);
        out[2 * i] = a;
        out[2 * i + 1] = b;
    }
    out
}

/// A `card_outside_parts` event read ([`parts_of`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Parts {
    pub untimed_us: u64,
    pub holes_us: u64,
    pub holes_x100: u64,
    pub probe_us: u64,
    pub resolves_x10: u64,
    pub resolve_ns: u64,
    pub samples: u64,
    pub refused: u64,
    pub probe_inside: bool,
}

/// The fields of a `card_outside_parts` event. Pure.
pub fn parts_of(e: &EventRec) -> Parts {
    let [untimed_us, holes_us] = unpack_u32x2(e.p[0]);
    let [probe_us, resolves_x10] = unpack_u32x2(e.p[1]);
    let [resolve_ns, samples] = unpack_u32x2(e.p[2]);
    let [refused, flags] = unpack_u32x2(e.p[3]);
    Parts {
        untimed_us,
        holes_us,
        holes_x100: flags >> 8,
        probe_us,
        resolves_x10,
        resolve_ns,
        samples,
        refused,
        probe_inside: flags & PARTS_PROBE_INSIDE != 0,
    }
}

/// The `card_outside_parts` event of the window of `e` (the same frame).
fn parts_for<'a>(parts: &[&'a EventRec], e: &EventRec) -> Option<&'a EventRec> {
    parts.iter().copied().find(|p| p.frame == e.frame)
}

/// `card_outside` (420): the card's time outside the title's lists a frame,
/// weighed over the timed windows (those with our menu open or with lists
/// refused a place left out and counted), by cause, every part in the sum;
/// the probe's own share of it; what was not counted; the long gaps and the
/// boundaries' count from `card_outside_more` (532). Warns when our line's
/// part ([`OURS_WARN_MS`]) or the paging fence's ([`PAGING_WARN_MS`]) is
/// large.
pub fn card_outside(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardOutside).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let parts: Vec<&EventRec> = view.events_of(EventKind::CardOutsideParts).collect();
    // The windows left out: our menu open, or lists not timed for want of
    // a place (their card time would read as outside).
    let refused = |e: &EventRec| parts_for(&parts, e).is_some_and(|p| parts_of(p).refused > 0);
    let menu_n = events.iter().filter(|e| menu(e)).count();
    let refused_n = events.iter().filter(|e| !menu(e) && refused(e)).count();
    let clean: Vec<&EventRec> = events.iter().copied().filter(|e| !menu(e) && !refused(e)).collect();
    // (None clean: all of them, said so.)
    let none_clean = clean.is_empty();
    let kept: &[&EventRec] = if none_clean { &events } else { &clean };
    let all: u64 = kept.iter().map(|e| frames(e)).sum();
    let mut us = [0f64; 9];
    // The probe's own, what was not counted, per frame; a copy's mean.
    let (mut probe_us, mut holes_us, mut holes_n, mut resolves, mut ns_sum, mut samples) = (0f64, 0f64, 0f64, 0f64, 0f64, 0u64);
    let (mut with_parts, mut probe_inside) = (0u64, false);
    for e in kept {
        let f = frames(e) as f64;
        for (u, c) in us.iter_mut().zip(causes_of(e)) {
            *u += c as f64 * f;
        }
        if let Some(p) = parts_for(&parts, e).map(parts_of) {
            us[8] += p.untimed_us as f64 * f;
            probe_us += p.probe_us as f64 * f;
            holes_us += p.holes_us as f64 * f;
            holes_n += p.holes_x100 as f64 / 100.0 * f;
            resolves += p.resolves_x10 as f64 / 10.0 * f;
            ns_sum += (p.resolve_ns * p.samples) as f64;
            samples += p.samples;
            with_parts += frames(e);
            probe_inside |= p.probe_inside;
        }
    }
    let ms = us.map(|u| u / all as f64 / 1000.0);
    let total: f64 = ms.iter().sum();
    let per = |v: f64| if with_parts == 0 { 0.0 } else { v / with_parts as f64 };
    let (probe, holes, holes_n, resolves) = (per(probe_us) / 1000.0, per(holes_us) / 1000.0, per(holes_n), per(resolves));
    let each_us = if samples == 0 { 0.0 } else { ns_sum / samples as f64 / 1000.0 };
    let more: Vec<&EventRec> = view.events_of(EventKind::CardOutsideMore).filter(|e| none_clean || !menu(e)).collect();
    let more_frames: u64 = more.iter().map(|e| frames(e)).sum::<u64>().max(1);
    let weigh = |i: usize, scale: f64| more.iter().map(|e| e.p[i] as f64 * frames(e) as f64).sum::<f64>() / more_frames as f64 / scale;
    let (long_ms, long_n, bounds_n) = (weigh(0, 1000.0), weigh(1, 100.0), weigh(2, 10.0));
    let level = more.iter().map(|e| e.p[3]).max().unwrap_or(0);
    let empty = ms[1] + ms[2] + ms[3];
    let held = ms[4] + ms[5] + ms[6] + ms[8];
    let ours = ms[2] + ms[4];
    let paging = ms[5];
    let severity = if ours >= OURS_WARN_MS || paging >= PAGING_WARN_MS { Severity::Warning } else { Severity::Info };
    // The probe's own against the card's idle, in plain words.
    let probe_text = if with_parts == 0 {
        "; the probe's own share is not in this recording".to_string()
    } else if samples == 0 {
        "; the probe's own share (the lists' end copies of their timestamps) was not measured".to_string()
    } else if probe_inside {
        format!(
            "; of it about {probe:.2} is the probe's own (the end-of-list copies of the timestamps, estimated from those \
             measured), so about {:.2} without the measuring",
            (total - probe).max(0.0)
        )
    } else {
        format!("; the probe's own {probe:.2} (the end-of-list copies of the timestamps, measured) is apart, not in it")
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "the card outside the title's lists {total:.2} ms a frame (not the title's card work): list boundaries {:.2}, empty \
             queue {empty:.2} (the title late {:.2}, our line late {:.2}, origin not noted {:.2}), list in hand {held:.2} (our \
             queue waits {:.2}, the paging fence {:.2}, untimed lists {:.2}, not named {:.2}), call not noted {:.2}{probe_text}",
            ms[0], ms[1], ms[2], ms[3], ms[4], ms[5], ms[8], ms[6], ms[7]
        ),
    );
    let named: Vec<String> = CAUSES.iter().zip(ms).map(|(n, m)| format!("{n} {m:.2}")).collect();
    let each = if bounds_n > 0.0 { format!(", {:.1} µs each", ms[0] * 1000.0 / bounds_n) } else { String::new() };
    let left_out = if none_clean {
        format!("no window without our menu or refused lists: all {} read, with care", events.len())
    } else {
        format!("{menu_n} windows with our menu open and {refused_n} with lists refused a place (not timed) left out")
    };
    v.what = format!(
        "over {all} timed frames in {} windows (MUD_CARD_TIMING level {level}; {left_out}), ms a frame, the parts add up to the \
         total: {}; {bounds_n:.1} list boundaries a frame{each}; of it in gaps of 5 ms or more {long_ms:.2} ({long_n:.2} a frame); \
         the probe's own: {resolves:.1} end-of-list copies of the timestamps a frame at {each_us:.1} µs each ({samples} measured), \
         lying in the gap after each list (mostly a list boundary), the rest of the time outside is the card standing or working \
         untimed; not counted {holes:.2} ms a frame in {holes_n:.2} gaps (a timed list read in another window ran there, or a \
         long gap that could not be checked)",
        kept.len(),
        named.join(", ")
    );
    v.cause = if ours >= OURS_WARN_MS {
        "our line: lists called after the card had run dry (taking up and preparing them) or the drawing queue seen held at a \
         wait of ours for the copy or compute queue; see the line's verdicts (line_parts, line_threads) and the copy queues"
            .into()
    } else if paging >= PAGING_WARN_MS {
        "the system's paging fence: new memory handed to EnqueueMakeResident was seen still pending after the card had \
         finished the list before; see new_memory and residency_hitches"
            .into()
    } else if ms[1] >= held.max(ms[0]) {
        "the title calling late: the card ran dry waiting for the title's next submission (the game's own thread)".into()
    } else if ms[0] >= held {
        "the changes of list, the probe's own copies among them: fewer list boundaries (MUD_ONE_BATCH) is the lever there".into()
    } else if ms[8] >= ms[6] {
        "the card running lists that level 1 does not time (ours: state lists, copies, the compare) with the next list in \
         hand: MUD_CARD_TIMING=2 times them"
            .into()
    } else {
        "the card holding sent lists at waits not named: the system's paging of evicted memory or another process, or work \
         in the list ahead of its first timed pass"
            .into()
    };
    v.confidence = 0.6;
    v.next.push("MUD_CARD_TIMING=1 is cheap: read this beside the card by pass line, and a long frame by cause in card_spike_passes".into());
    v.next.push("card_outside_sum checks that the parts add up to the frame; MUD_AB=20,MUD_CARD_TIMING measures level 1's own cost".into());
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "speed:card_outside".into();
    vec![v]
}

/// The share of the frame the parts may be over or under before
/// `card_outside_sum` warns.
pub const SUM_OVER: f64 = 1.25;
pub const SUM_UNDER: f64 = 0.6;

/// Whether a frame counts for the frame times here: of the world, not
/// generated, our menu shut, with a time.
fn counted(f: &FrameRec) -> bool {
    f.get(Col::Flags) & (flags::LOADING | flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0
}

/// `card_outside_sum` (422): the timed card's frame by its parts (the
/// title's timed, ours, untimed inside lists, outside the lists; event 534)
/// with what was not counted (533), against the frames' own time over the
/// same stretch. On one queue the parts lie end to end, so they must not
/// pass the frame: warns past [`SUM_OVER`] (time counted twice: the split
/// is not to be used) and under [`SUM_UNDER`] (most of the frame in no
/// part: lists not timed or not read).
pub fn card_outside_sum(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardOutsideSum).filter(|e| !menu(e)).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let parts: Vec<&EventRec> = view.events_of(EventKind::CardOutsideParts).collect();
    let all: u64 = events.iter().map(|e| frames(e)).sum();
    let mut us = [0f64; 5];
    for e in &events {
        let f = frames(e) as f64;
        for (u, p) in us.iter_mut().zip(e.p) {
            *u += p as f64 * f;
        }
        us[4] += parts_for(&parts, e).map_or(0.0, |p| parts_of(p).holes_us as f64 * f);
    }
    let [title, ours, in_lists, outside, holes] = us.map(|u| u / all as f64 / 1000.0);
    let sum = title + ours + in_lists + outside;
    let (from, to) = (u64::from(first.frame).saturating_sub(frames(first)), u64::from(last.frame));
    let times: Vec<u64> = view.frames.iter().filter(|f| counted(f) && (from..=to).contains(&f.frame())).map(|f| f.get(Col::FrameUs)).collect();
    let frame_ms = if times.is_empty() { 0.0 } else { times.iter().sum::<u64>() as f64 / times.len() as f64 / 1000.0 };
    let share = if frame_ms > 0.0 { (sum + holes) / frame_ms } else { 0.0 };
    let severity = if frame_ms > 0.0 && !(SUM_UNDER..=SUM_OVER).contains(&share) { Severity::Warning } else { Severity::Info };
    let against = if frame_ms > 0.0 {
        format!("{:.0}% of the frame's {frame_ms:.2} ms with the {holes:.2} not counted", share * 100.0)
    } else {
        format!("the frames' own times are not in view; {holes:.2} not counted")
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "the timed card's frame adds up to {sum:.2} ms ({against}): the title's timed {title:.2}, ours {ours:.2}, untimed \
             inside lists {in_lists:.2}, outside the lists {outside:.2}"
        ),
    );
    v.what = format!(
        "over {all} timed frames in {} windows (our menu's left out), ms a frame; the frame's time is the mean of {} frames of \
         the world over the same stretch; on one queue the parts lie end to end, so the sum is the frame less what the card \
         ran on other queues at once and what was not counted",
        events.len(),
        times.len()
    );
    v.cause = if frame_ms <= 0.0 || severity == Severity::Info {
        "the parts fit the frame: the split of the time outside the lists (card_outside) can be read as the card's time".into()
    } else if share > SUM_OVER {
        "the parts pass the frame: time is counted twice (lists of two queues running at once, or gaps across lists read \
         out of order): do not decide work on card_outside in this run"
            .into()
    } else {
        "most of the frame is in no part: lists not timed (refused a place, the level changed) or not read in their window".into()
    };
    v.confidence = 0.5;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "measure:card_outside_sum".into();
    vec![v]
}

/// Frames after a flip of the level left out of `card_timing_ab` (lists in
/// flight, the slabs' first use).
pub const AB_SETTLE_FRAMES: u64 = 30;
/// Level 1's cost a frame from which `card_timing_ab` warns, ms (design
/// C12's gate for sampled timing), when every pair of phases agrees.
pub const AB_COST_WARN_MS: f64 = 0.3;

/// The middle of `t`, ms (0 of none).
fn median(t: &mut [u64]) -> f64 {
    if t.is_empty() {
        return 0.0;
    }
    t.sort_unstable();
    t[t.len() / 2] as f64 / 1000.0
}

/// `card_timing_ab` (423): `MUD_AB` flipped `MUD_CARD_TIMING` inside the
/// launch (event 535): the frames' median time at level 1 against level 0
/// (the first [`AB_SETTLE_FRAMES`] after each flip left out), and how many
/// neighbouring phases agree in sign. Warns when level 1 costs
/// [`AB_COST_WARN_MS`] or more and every pair agrees.
pub fn card_timing_ab(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardTimingLevel).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // The phases: the level and the frames it ran, from each flip to the next.
    let mut phases: Vec<(u64, Vec<u64>)> = Vec::new();
    let bounds: Vec<(u64, u64)> = std::iter::once((0u64, first.p[1])).chain(events.iter().map(|e| (u64::from(e.frame), e.p[0]))).collect();
    for (i, &(from, level)) in bounds.iter().enumerate() {
        let to = bounds.get(i + 1).map_or(u64::MAX, |b| b.0);
        let from = if i == 0 { from } else { from + AB_SETTLE_FRAMES };
        let times: Vec<u64> = view.frames.iter().filter(|f| counted(f) && f.frame() >= from && f.frame() < to).map(|f| f.get(Col::FrameUs)).collect();
        if !times.is_empty() {
            phases.push((level, times));
        }
    }
    let of = |level: u64| -> Vec<u64> { phases.iter().filter(|p| p.0 == level).flat_map(|p| p.1.iter().copied()).collect() };
    let (mut on, mut off) = (of(1), of(0));
    let (n_on, n_off) = (on.len(), off.len());
    let (m_on, m_off) = (median(&mut on), median(&mut off));
    let cost = m_on - m_off;
    // Neighbouring phases of the two levels: level 1's median above level 0's.
    let (mut pairs, mut agree) = (0usize, 0usize);
    for w in phases.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if a.0 == b.0 || a.0 > 1 || b.0 > 1 {
            continue;
        }
        let (ma, mb) = (median(&mut a.1.clone()), median(&mut b.1.clone()));
        let (one, zero) = if a.0 == 1 { (ma, mb) } else { (mb, ma) };
        pairs += 1;
        if (one > zero) == (cost > 0.0) {
            agree += 1;
        }
    }
    let known = n_on > 0 && n_off > 0;
    let severity = if known && cost >= AB_COST_WARN_MS && pairs > 0 && agree == pairs { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        if known {
            format!(
                "MUD_CARD_TIMING flipped in-launch (MUD_AB): level 1 costs {cost:+.2} ms a frame (median {m_on:.2} ms over {n_on} \
                 frames at level 1, {m_off:.2} over {n_off} at level 0); {agree} of {pairs} neighbouring phases agree in sign"
            )
        } else {
            format!("MUD_CARD_TIMING flipped in-launch (MUD_AB) {} times, but one of the levels has no frames of the world in view", events.len())
        },
    );
    v.what = format!(
        "{} flips, {} phases with frames of the world; the first {AB_SETTLE_FRAMES} frames after each flip, loading and generated \
         frames and those with our menu open left out; ab_phase_end has each phase's mean, p99 and lows",
        events.len(),
        phases.len()
    );
    v.cause = if !known {
        "too little of one level to compare".into()
    } else if severity == Severity::Warning {
        "level 1's own work (a pair of timestamps a pass and a copy out at every list's end) costs frame time in every drive \
         that carries it: sampled timing (design C12, B3) is worth building"
            .into()
    } else if pairs == 0 || agree < pairs {
        "the phases do not all agree: the difference is within the scene's own change from phase to phase".into()
    } else {
        "level 1 costs less than the 0.3 ms gate: keep it on in drives as it is".into()
    };
    v.confidence = if known && pairs >= 4 && agree == pairs { 0.8 } else { 0.4 };
    v.next.push("MUD_AB=20,MUD_CARD_TIMING standing in one spot for 2 minutes gives 6 phases a side".into());
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "measure:card_timing_ab".into();
    vec![v]
}

/// Slabs' KiB from which `stamp_slab_memory` warns at level 1's pairs
/// (256 a list): a few hundred lists in flight take some 3-5 MB.
pub const SLAB_WARN_KIB_LEVEL1: u64 = 16 << 10;
/// And at level 2's (4,096 pairs a list).
pub const SLAB_WARN_KIB_LEVEL2: u64 = 96 << 10;

/// `stamp_slab_memory` (421): what the timed lists' timestamp slabs take at
/// most (heaps on the card and read-back buffers), the places held at most,
/// and lists refused a place (not timed). Warns past
/// [`SLAB_WARN_KIB_LEVEL1`] / [`SLAB_WARN_KIB_LEVEL2`] or with refusals.
pub fn stamp_slab_memory(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::StampSlabMemory).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let peak = events.iter().copied().max_by_key(|e| e.p[1]).unwrap_or(first);
    let [slabs, pairs] = unpack_u32x2(peak.p[0]);
    let kib = peak.p[1];
    let most_places = events.iter().map(|e| unpack_u32x2(e.p[2])[1]).max().unwrap_or(0);
    let refused: u64 = events.iter().map(|e| e.p[3]).sum();
    let warn_at = if pairs > 256 { SLAB_WARN_KIB_LEVEL2 } else { SLAB_WARN_KIB_LEVEL1 };
    let severity = if kib > warn_at || refused > 0 { Severity::Warning } else { Severity::Info };
    let mut v = Verdict::new(
        severity,
        format!(
            "timed lists' timestamp slabs at most {:.1} MB ({slabs} slabs of {pairs} pairs a list), {most_places} lists holding \
             places at most, {refused} lists refused a place",
            kib as f64 / 1024.0
        ),
    );
    v.what = format!(
        "the slabs' query heaps (on the card) and read-back buffers (in memory) together; a list holds its place from its first \
         timed command to the read of its stamps (its reset), then the place is free; the cap is 128 MB (drive 26 before the \
         reuse: 880 MB of read-back buffers in 440 slabs and about as much on the card); {} looks",
        events.len()
    );
    v.cause = if refused > 0 {
        "more lists in flight than the cap holds: those lists went untimed (their card time is missing from the costs)".into()
    } else if kib > warn_at {
        "more slabs than lists in flight need: places are not given back (a list held without its reset) — the memory creeps".into()
    } else {
        "the slabs hold what the lists in flight need: a timed run carries the same memory as an untimed one, within a few MB".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.id).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "measure:stamp_slab_memory".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::pack_u32x2;

    fn ev(id: u64, kind: EventKind, frames: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 2_000_000, frame: (id * 100) as u32, kind: kind as u16, aux: frames, p, ..Default::default() }
    }

    /// An event of the window that ends at `frame`.
    fn at(frame: u32, kind: EventKind, frames: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 20_000, frame, kind: kind as u16, aux: frames, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    fn with<'a>(frames: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View { frames, events: e, history: &[], source: Source::None, online: false }
    }

    fn frame(n: u64, us: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 20_000);
        f.set(Col::FrameUs, us);
        f
    }

    #[test]
    fn the_time_outside_lists_is_named_by_cause_and_weighed_by_frames() {
        assert!(card_outside(&view(&[])).is_empty());
        let e = [
            ev(1, EventKind::CardOutside, 100, [pack_u32x2(1300, 800), pack_u32x2(100, 0), pack_u32x2(50, 200), pack_u32x2(100, 0)]),
            ev(2, EventKind::CardOutside, 300, [pack_u32x2(1300, 800), pack_u32x2(100, 0), pack_u32x2(50, 200), pack_u32x2(100, 0)]),
            ev(3, EventKind::CardOutsideMore, 400, [400, 5, 970, 1]),
        ];
        let v = card_outside(&view(&e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("the card outside the title's lists 2.55 ms a frame (not the title's card work): list boundaries 1.30"), "{}", v[0].title);
        assert!(v[0].title.contains("the paging fence 0.20"), "{}", v[0].title);
        assert!(v[0].title.ends_with("the probe's own share is not in this recording"), "an older recording: {}", v[0].title);
        assert!(v[0].what.contains("97.0 list boundaries a frame, 13.4 µs each") && v[0].what.contains("level 1"), "{}", v[0].what);
        assert!(v[0].what.contains("5 ms or more 0.40 (0.05 a frame)"), "{}", v[0].what);
        // Our line late past half a ms: a warning that names the line.
        let e = [ev(1, EventKind::CardOutside, 100, [0, pack_u32x2(900, 0), 0, 0])];
        let v = card_outside(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.starts_with("our line"), "{}", v[0].cause);
        // The paging fence past half a ms.
        let e = [ev(1, EventKind::CardOutside, 100, [0, 0, pack_u32x2(0, 700), 0])];
        assert!(card_outside(&view(&e))[0].cause.starts_with("the system's paging fence"));
    }

    #[test]
    fn every_part_is_in_the_sum_and_the_probes_own_is_told_apart() {
        // The first real run's shape: boundaries 1.32, origin not noted
        // 1.30, our waits 0.48, paging 0.01, not named 1.21, call not noted
        // 1.82: 6.14, each part in the title. With the parts' event: 0.40 of
        // untimed lists (a ninth cause), 1.30 of the probe's own.
        let outside = [pack_u32x2(1320, 0), pack_u32x2(0, 1300), pack_u32x2(480, 10), pack_u32x2(1210, 1820)];
        let parts = [pack_u32x2(400, 250), pack_u32x2(1300, 980), pack_u32x2(13_265, 12), pack_u32x2(0, PARTS_PROBE_INSIDE | 4 << 8)];
        let e = [at(200, EventKind::CardOutside, 100, outside), at(200, EventKind::CardOutsideParts, 100, parts)];
        let v = card_outside(&view(&e));
        let t = &v[0].title;
        assert!(t.starts_with("the card outside the title's lists 6.54 ms a frame"), "{t}");
        assert!(t.contains("empty queue 1.30 (the title late 0.00, our line late 0.00, origin not noted 1.30)"), "{t}");
        assert!(t.contains("list in hand 2.10 (our queue waits 0.48, the paging fence 0.01, untimed lists 0.40, not named 1.21), call not noted 1.82"), "{t}");
        assert!(
            t.ends_with("of it about 1.30 is the probe's own (the end-of-list copies of the timestamps, estimated from those measured), so about 5.24 without the measuring"),
            "{t}"
        );
        assert!(v[0].what.contains("98.0 end-of-list copies of the timestamps a frame at 13.3 µs each (12 measured)"), "{}", v[0].what);
        assert!(v[0].what.contains("not counted 0.25 ms a frame in 0.04 gaps"), "{}", v[0].what);
        // Level 2: measured and apart.
        let apart = [pack_u32x2(0, 0), pack_u32x2(900, 2250), pack_u32x2(4000, 4500), pack_u32x2(0, 0)];
        let e = [at(200, EventKind::CardOutside, 100, outside), at(200, EventKind::CardOutsideParts, 100, apart)];
        let v = card_outside(&view(&e));
        assert!(v[0].title.ends_with("the probe's own 0.90 (the end-of-list copies of the timestamps, measured) is apart, not in it"), "{}", v[0].title);
    }

    #[test]
    fn windows_with_our_menu_or_refused_lists_are_left_out() {
        let quiet = [pack_u32x2(1000, 0), 0, 0, 0];
        let loud = [pack_u32x2(1000, 0), 0, pack_u32x2(0, 9000), 0];
        let none = [0, 0, 0, 0];
        let refused = [0, 0, 0, pack_u32x2(3, 0)];
        let e = [
            at(200, EventKind::CardOutside, 100, quiet),
            at(200, EventKind::CardOutsideParts, 100, none),
            // Our menu open: its paging waits are not the game's frames'.
            at(400, EventKind::CardOutside, 100 | MENU_AUX, loud),
            at(400, EventKind::CardOutsideParts, 100 | MENU_AUX, none),
            // Lists refused a place: their card time reads as outside.
            at(600, EventKind::CardOutside, 100, loud),
            at(600, EventKind::CardOutsideParts, 100, refused),
        ];
        let v = card_outside(&view(&e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(v[0].title.starts_with("the card outside the title's lists 1.00 ms a frame"), "{}", v[0].title);
        assert!(v[0].what.contains("over 100 timed frames in 1 windows"), "{}", v[0].what);
        assert!(v[0].what.contains("1 windows with our menu open and 1 with lists refused a place (not timed) left out"), "{}", v[0].what);
        // None clean: all read, and said so.
        let v = card_outside(&view(&e[2..]));
        assert!(v[0].what.contains("no window without our menu or refused lists: all 2 read, with care"), "{}", v[0].what);
    }

    #[test]
    fn the_parts_are_checked_against_the_frame() {
        assert!(card_outside_sum(&view(&[])).is_empty());
        let frames: Vec<FrameRec> = (1..=400).map(|n| frame(n, 18_500)).collect();
        let e = [
            at(200, EventKind::CardOutsideSum, 100, [12_500, 600, 900, 4_300]),
            at(200, EventKind::CardOutsideParts, 100, [pack_u32x2(0, 200), 0, 0, 0]),
            at(400, EventKind::CardOutsideSum, 100, [12_500, 600, 900, 4_300]),
        ];
        let v = card_outside_sum(&with(&frames, &e));
        assert_eq!(v[0].severity, Severity::Info, "{}", v[0].title);
        assert!(
            v[0].title.starts_with(
                "the timed card's frame adds up to 18.30 ms (99% of the frame's 18.50 ms with the 0.10 not counted): the title's timed 12.50, ours 0.60, untimed inside lists 0.90, outside the lists 4.30"
            ),
            "{}",
            v[0].title
        );
        // Counted twice: a warning that says not to use the split.
        let twice = [at(200, EventKind::CardOutsideSum, 100, [12_500, 600, 900, 14_000])];
        let v = card_outside_sum(&with(&frames, &twice));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("counted twice"), "{}", v[0].cause);
        // Without the frames in view: told, no warning.
        assert_eq!(card_outside_sum(&view(&twice))[0].severity, Severity::Info);
    }

    #[test]
    fn the_levels_flipped_in_launch_are_compared_by_phase() {
        assert!(card_timing_ab(&view(&[])).is_empty());
        // Phases of 300 frames: level 0, 1, 0, 1; level 1 half a ms slower.
        let frames: Vec<FrameRec> = (1..=1200).map(|n| frame(n, if (n - 1) / 300 % 2 == 1 { 18_500 } else { 18_000 })).collect();
        let e = [
            at(301, EventKind::CardTimingLevel, 0, [1, 0, 0, 301]),
            at(601, EventKind::CardTimingLevel, 0, [0, 1, 0, 601]),
            at(901, EventKind::CardTimingLevel, 0, [1, 0, 0, 901]),
        ];
        let v = card_timing_ab(&with(&frames, &e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(
            v[0].title.starts_with(
                "MUD_CARD_TIMING flipped in-launch (MUD_AB): level 1 costs +0.50 ms a frame (median 18.50 ms over 540 frames at level 1, 18.00 over 570 at level 0); 3 of 3"
            ),
            "{}",
            v[0].title
        );
        // The same frame times at both levels: no cost, no warning.
        let flat: Vec<FrameRec> = (1..=1200).map(|n| frame(n, 18_000)).collect();
        let v = card_timing_ab(&with(&flat, &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("level 1 costs +0.00 ms"), "{}", v[0].title);
    }

    #[test]
    fn slab_memory_warns_when_it_creeps_or_lists_are_refused() {
        assert!(stamp_slab_memory(&view(&[])).is_empty());
        let ok = [
            ev(1, EventKind::StampSlabMemory, 60, [pack_u32x2(10, 256), 2560, pack_u32x2(200, 310), 0]),
            ev(2, EventKind::StampSlabMemory, 60, [pack_u32x2(12, 256), 3072, pack_u32x2(250, 380), 0]),
        ];
        let v = stamp_slab_memory(&view(&ok));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("timed lists' timestamp slabs at most 3.0 MB (12 slabs of 256 pairs a list), 380 lists"), "{}", v[0].title);
        let creep = [ev(1, EventKind::StampSlabMemory, 60, [pack_u32x2(200, 256), 51_200, pack_u32x2(300, 300), 0])];
        assert_eq!(stamp_slab_memory(&view(&creep))[0].severity, Severity::Warning);
        let refused = [ev(1, EventKind::StampSlabMemory, 60, [pack_u32x2(32, 4096), 131_072, pack_u32x2(1024, 1024), 7])];
        let v = stamp_slab_memory(&view(&refused));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("7 lists refused") && v[0].cause.contains("untimed"), "{}", v[0].cause);
    }
}
