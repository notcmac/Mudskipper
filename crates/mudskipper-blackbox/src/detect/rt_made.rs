//! Lane fx-rt (2026-12-22): what host ray tracing's builder calls spend
//! making memory, by system call; the calls recorded on our translation
//! threads; why view heap slots hold top levels gone; the holder look's own
//! cost.
//!
//! - `rt_made_split` (444): from events `rt_made_split` (555) and
//!   `rt_title_calls` (552), the ms a frame the title's threads spend in
//!   `CreateCommittedResource`, `CreateReservedResource`,
//!   `UpdateTileMappings`, `SetResidencyPriority` and `CreateHeap` inside
//!   the builder's calls, each timed alone, and the longest single call of
//!   each. Committed buffers are memory; reserved ones address space only.
//! - `rt_stream_calls` (445): from events `rt_stream_calls` (557) and
//!   `rt_stream_made` (558), the same calls where `MUD_RT_BUILDS_IN_STREAM`
//!   records them, on our translation threads.
//! - `rt_slot_refresh` (446): from events `rt_slot_refresh` (559) and
//!   `rt_lease_ages` (550), whether the binds that refresh the view heap
//!   slots' holds come every frame or stop (design F2 part 3.1, the gate of
//!   the slot sweep A5-4).
//! - `rt_holder_look` (447): from event 559's `look`, what the once-a-second
//!   look at the holders costs the later thread and the locks.
//!
//! Why: the first standing run with lane m-rt's timing read 75 builder
//! calls of 4 ms or more (the longest 147.76 ms) with "buffers made" 77% of
//! their time, but that part mixed committed creation, reserved creation
//! (counted as MB made though it commits nothing), the residency priority
//! and the bookkeeping after; with the recording in the stream nothing was
//! timed at all; and the look that feeds `rt_lease_ages` ran in every run
//! untimed.

use super::rt_calls::{CALLS_WARN_MS, PARTS, parts_of};
use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// The system calls' names in the split events' order, then the heaps'.
pub(super) const CALLS: [&str; 5] = ["committed creates", "reserved creates", "tile mappings", "residency priority", "heap creates"];

/// A split event's sums: µs by system call ([`CALLS`]' first four), the
/// longest single µs (committed, reserved, mappings, heap), counts
/// (committed, reserved, sends of mappings, from the bin), KiB (committed,
/// reserved).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Split {
    pub(super) us: [u64; 4],
    pub(super) longest: [u64; 4],
    pub(super) counts: [u64; 4],
    pub(super) kib: [u64; 2],
}

impl Split {
    /// `e` (an `rt_made_split`, `rt_slow_made` or `rt_stream_made` event)
    /// added.
    pub(super) fn add(&mut self, e: &EventRec) {
        for (s, v) in self.us.iter_mut().zip(unpack_u16x4(e.p[0])) {
            *s += v * 10;
        }
        for (s, v) in self.longest.iter_mut().zip(unpack_u16x4(e.p[1])) {
            *s = (*s).max(v * 10);
        }
        for (s, v) in self.counts.iter_mut().zip(unpack_u16x4(e.p[2])) {
            *s += v;
        }
        for (s, v) in self.kib.iter_mut().zip(unpack_u32x2(e.p[3])) {
            *s += v;
        }
    }
}

/// A single system call of this many µs or more warns.
pub const SINGLE_WARN_US: u64 = 4_000;

/// What to do about system call `lead` ([`CALLS`]) leading.
fn advice(lead: &str) -> &'static str {
    match lead {
        "committed creates" => {
            "committed buffers made inside a builder call: keep them (a recycle bin sized to the budget, A5-3; work buffers placed in \
             kept heaps, N8-2) or make them ahead, off the title's thread"
        }
        "reserved creates" => "reserved buffers made inside a builder call: keep a spare slab reserved ahead (address space only, no memory)",
        "tile mappings" => "tile mappings sent inside a builder call: map new slab ranges ahead, at submission",
        "residency priority" => "SetResidencyPriority inside a builder call: set it off the title's thread, or once a heap rather than a buffer",
        _ => "heaps made inside a builder call: keep a spare heap, grown on the later thread (A4-4)",
    }
}

/// `rt_made_split` (444).
pub fn rt_made_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtMadeSplit).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mut split = Split::default();
    let mut frames = 0u64;
    let mut worst = (0u64, 0u64);
    for e in &events {
        split.add(e);
        frames += u64::from(e.aux & AUX_FRAMES).max(1);
        let most = unpack_u16x4(e.p[1]).into_iter().max().unwrap_or(0) * 10;
        if most > worst.0 {
            worst = (most, e.id);
        }
    }
    // (The heaps' time and count, and the calls' total, from the calls' events.)
    let (mut heap_us, mut heaps, mut total) = (0u64, 0u64, 0u64);
    for e in view.events_of(EventKind::RtTitleCalls) {
        heap_us += unpack_u16x4(e.p[2])[0] * 10;
        heaps += unpack_u16x4(e.p[3])[2];
        total += unpack_u32x2(e.p[0])[0];
    }
    let us = [split.us[0], split.us[1], split.us[2], split.us[3], heap_us];
    let all: u64 = us.iter().sum();
    let f = frames.max(1) as f64;
    let ms = |us: u64| us as f64 / 1e3 / f;
    let words: Vec<String> = CALLS.iter().zip(us).map(|(c, us)| format!("{c} {:.3}", ms(us))).collect();
    let (lead, lead_us) = CALLS.iter().zip(us).max_by_key(|(_, us)| *us).map_or(("none", 0), |(c, us)| (*c, us));
    let longest = split.longest.into_iter().max().unwrap_or(0);
    let mut v = Verdict::new(
        if longest >= SINGLE_WARN_US { Severity::Warning } else { Severity::Info },
        format!(
            "RT builder calls' memory made, by system call, on the title's threads: {:.3} ms a frame over {frames} frames ({:.0}% of \
             the calls) [{}]; {} committed buffers made ({:.1} MB of memory), {} reserved ({:.1} MB of address space, no memory), {} \
             sends of tile mappings, {heaps} heaps, {} buffers taken from the bin instead; the longest single: committed create \
             {:.2} ms, reserved create {:.2} ms, tile mappings {:.2} ms, heap create {:.2} ms",
            ms(all),
            100.0 * all as f64 / total.max(1) as f64,
            words.join(", "),
            split.counts[0],
            split.kib[0] as f64 / 1024.0,
            split.counts[1],
            split.kib[1] as f64 / 1024.0,
            split.counts[2],
            split.counts[3],
            split.longest[0] as f64 / 1e3,
            split.longest[1] as f64 / 1e3,
            split.longest[2] as f64 / 1e3,
            split.longest[3] as f64 / 1e3,
        ),
    );
    v.what = "Inside the builder's calls each system call that makes memory is timed alone: CreateCommittedResource (a \
              buffer with its memory), CreateReservedResource (address space; its memory comes by tile mappings onto heap \
              pieces), UpdateTileMappings when sent inside a call, SetResidencyPriority on what was just made, and CreateHeap. \
              rt_title_calls' 'buffers made' is the first four together, 'heaps made' the last."
        .into();
    v.cause = if all == 0 {
        "no memory made inside the builder's calls".into()
    } else {
        format!("{lead} lead ({:.3} ms a frame, {:.0}% of the memory made)", ms(lead_us), 100.0 * lead_us as f64 / all as f64)
    };
    if all > 0 {
        v.next.push(advice(lead).into());
    }
    v.next.push("the slow calls' own split: rt_slow_calls".into());
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(worst.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "speed:rt_made_split".into();
    vec![v]
}

/// `rt_stream_calls` (445).
pub fn rt_stream_calls(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtStreamCalls).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut frames, mut total, mut slow, mut calls, mut made, mut heaps) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut parts = [0u64; 9];
    let mut busiest = (0.0f64, 0u64);
    for e in &events {
        let f = u64::from(e.aux & AUX_FRAMES).max(1);
        frames += f;
        let t = unpack_u32x2(e.p[0])[0];
        total += t;
        for (s, v) in parts.iter_mut().zip(parts_of(e)) {
            *s += v;
        }
        slow += unpack_u16x4(e.p[2])[3];
        let [c, m, h, _] = unpack_u16x4(e.p[3]);
        calls += c;
        made += m;
        heaps += h;
        let ms = t as f64 / 1e3 / f as f64;
        if ms > busiest.0 {
            busiest = (ms, e.id);
        }
    }
    let mut split = Split::default();
    for e in view.events_of(EventKind::RtStreamMade) {
        split.add(e);
    }
    // (The title's threads' calls in the same seconds: with the recording
    // in the stream they keep only the descriptions read and the hand-over.)
    let (mut title_us, mut title_frames) = (0u64, 0u64);
    for e in view.events_of(EventKind::RtTitleCalls).filter(|e| e.us >= first.us.saturating_sub(1_000_000) && e.us <= last.us) {
        title_us += unpack_u32x2(e.p[0])[0];
        title_frames += u64::from(e.aux & AUX_FRAMES).max(1);
    }
    let f = frames.max(1) as f64;
    let ms = |us: u64| us as f64 / 1e3 / f;
    let a_frame = ms(total);
    let parts_words: Vec<String> = PARTS.iter().zip(parts).map(|(p, us)| format!("{p} {:.2}", ms(us))).collect();
    let (lead, lead_us) = PARTS.iter().zip(parts).max_by_key(|(_, us)| *us).map_or(("none", 0), |(p, us)| (*p, us));
    let made_words: Vec<String> = CALLS.iter().zip(split.us).map(|(c, us)| format!("{c} {:.3}", ms(us))).collect();
    let mut v = Verdict::new(
        if a_frame >= CALLS_WARN_MS { Severity::Warning } else { Severity::Info },
        format!(
            "RT builder calls recorded on our translation threads (MUD_RT_BUILDS_IN_STREAM): {a_frame:.2} ms a frame over {frames} \
             frames ({calls} calls); by part ms a frame [{}]; memory made by system call [{}], {made} committed buffers ({:.1} MB), \
             {} reserved ({:.1} MB of address space), {heaps} heaps; {slow} calls of 4 ms or more; the busiest second {:.2} ms a \
             frame; the title's threads in those seconds {:.2} ms a frame",
            parts_words.join(", "),
            made_words.join(", "),
            split.kib[0] as f64 / 1024.0,
            split.counts[1],
            split.kib[1] as f64 / 1024.0,
            busiest.0,
            title_us as f64 / 1e3 / title_frames.max(1) as f64,
        ),
    );
    v.what = "With MUD_RT_BUILDS_IN_STREAM a builder call is put in the title list's stream and recorded when our threads \
              translate the list: the recording, the buffers and heaps it makes and its slow calls happen on a translation \
              thread. They are timed there as on the title's threads and summed apart, so the two phases of an A/B compare \
              like with like: the title's threads' calls (rt_title_calls) plus these."
        .into();
    v.cause = format!(
        "the recording moved to our translation threads; its largest part: {lead} ({:.2} ms a frame, {:.0}%)",
        ms(lead_us),
        100.0 * lead_us as f64 / total.max(1) as f64
    );
    v.next.push(
        "judge MUD_RT_BUILDS_IN_STREAM by the frame time and by rt_title_calls plus this, not by rt_title_calls alone: a slow call \
         here delays the list's translation, not the title's thread"
            .into(),
    );
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(busiest.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "speed:rt_stream_calls".into();
    vec![v]
}

/// MiB the slots hold for a second or more (event 550) from which a look
/// is judged for the slot sweep (design F2's gate G-A).
pub const SLOT_HELD_MB: u64 = 128;

/// ms between heap-reading binds from which the slots wait for a bind.
pub const SLOT_GAP_MS: u64 = 500;

/// The median of `v` (0 for none).
fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

/// `rt_slot_refresh` (446).
pub fn rt_slot_refresh(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtSlotRefresh).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // (Each look's `rt_lease_ages`: the last one before it, the same look's.)
    let ages: Vec<&EventRec> = view.events_of(EventKind::RtLeaseAges).collect();
    let slots_aged = |e: &EventRec| -> u64 {
        let at = ages.partition_point(|a| a.id < e.id);
        at.checked_sub(1).map_or(0, |i| {
            let [_, a, b, c] = unpack_u16x4(ages[i].p[1]);
            a + b + c
        })
    };
    let (mut runs, mut refused, mut kept, mut noted, mut stale, mut old, mut old_mb) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut peak = (0u64, 0u64);
    let mut gaps = Vec::with_capacity(events.len());
    // (The looks where the slots held `SLOT_HELD_MB` or more for a second
    // or more: their gaps, runs, refused binds, old MiB.)
    let mut heavy: Vec<(u64, u64, u64, u64)> = Vec::new();
    for e in &events {
        let [r, gap] = unpack_u32x2(e.p[0]);
        let [n, s, o, mb] = unpack_u16x4(e.p[1]);
        let [refuse, keep] = unpack_u32x2(e.p[2]);
        runs += r;
        refused += refuse;
        kept += keep;
        noted += n;
        stale += s;
        old += o;
        old_mb += mb;
        gaps.push(gap);
        if mb > peak.0 || peak.1 == 0 {
            peak = (mb, e.id);
        }
        if slots_aged(e) >= SLOT_HELD_MB {
            heavy.push((gap, r, refuse, mb));
        }
    }
    let n = events.len() as u64;
    let share = |refused: u64, runs: u64| 100.0 * refused as f64 / (refused + runs).max(1) as f64;
    let gap_most = gaps.iter().copied().max().unwrap_or(0);
    let gap_median = median(gaps);
    let heavy_gap = median(heavy.iter().map(|h| h.0).collect());
    let heavy_runs: u64 = heavy.iter().map(|h| h.1).sum();
    let heavy_refused: u64 = heavy.iter().map(|h| h.2).sum();
    let heavy_old = heavy.iter().map(|h| h.3).sum::<u64>().checked_div(heavy.len() as u64).unwrap_or(0);
    let waits = !heavy.is_empty() && heavy_gap >= SLOT_GAP_MS;
    let verdict = if heavy.is_empty() {
        format!("no look had {SLOT_HELD_MB} MB or more held by slots for a second or more")
    } else if waits {
        format!(
            "in the {} looks where slots held {SLOT_HELD_MB} MB or more for a second or more the longest gap was {heavy_gap} ms at the \
             median, {:.0}% of such binds refused, {heavy_old} MB held through top levels gone 0.5 s or more: slots wait for a bind \
             that does not come",
            heavy.len(),
            share(heavy_refused, heavy_runs),
        )
    } else {
        format!(
            "in the {} looks where slots held {SLOT_HELD_MB} MB or more for a second or more the longest gap was {heavy_gap} ms at the \
             median, {:.0}% of such binds refused, {heavy_old} MB held through top levels gone 0.5 s or more: slots refresh every \
             frame; the slot bytes are in-flight holds",
            heavy.len(),
            share(heavy_refused, heavy_runs),
        )
    };
    let mut v = Verdict::new(
        if waits { Severity::Warning } else { Severity::Info },
        format!(
            "RT view heap slots' refreshes, {n} looks: {} heap-reading binds a look, the longest gap between them {gap_median} ms at \
             the median ({gap_most} at most); such binds refused before the slots {refused} ({:.0}%), holds kept for slots made \
             again {kept}; a look: {} slots noted, {} holding a top level gone, {} for 0.5 s or more ({} MB on average, {} at \
             most); {verdict}",
            runs / n,
            share(refused, runs),
            noted / n,
            stale / n,
            old / n,
            old_mb / n,
            peak.0,
        ),
    );
    v.what = "A view heap slot holds the top level it shows, and through its table every bottom level alive when it was \
              made, until the next bind of a program that reads the view heap looks at every slot again. rt_lease_ages says \
              how much the slots hold of structures gone; this says why: how often those binds come, how many are refused \
              before the slots are looked at, how many slots hold a top level that is no longer the one alive at its name, \
              and how much those held for 0.5 s or more are the first holder of (what a sweep of them could free at most)."
        .into();
    v.cause = if heavy.is_empty() {
        "the slots hold little of structures gone for long: a sweep of stale slots (A5-4) has nothing to free".into()
    } else if waits {
        "heap-reading binds stop for 0.5 s or more while slots hold top levels gone".into()
    } else {
        "the binds come every frame: a slot holds the top level before for about a frame, with what its table kept".into()
    };
    if waits {
        v.next.push(if heavy_old >= SLOT_HELD_MB {
            format!("the slot sweep (A5-4, MUD_RT_SLOT_SWEEP) could free up to {heavy_old} MB in those looks: its gate is met")
        } else {
            format!(
                "the binds stop, but the slots held only {heavy_old} MB through top levels gone 0.5 s or more (the gate asks \
                 {SLOT_HELD_MB}): the slot sweep (A5-4) would free little"
            )
        });
    } else if !heavy.is_empty() {
        v.next.push("do not build the slot sweep (A5-4): it sweeps holds 0.5 s old and these last a frame".into());
    }
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:rt_slot_refresh".into();
    vec![v]
}

/// µs of the later thread a look on average from which the look warns, and
/// µs of the locks at most.
pub const LOOK_WARN_US: u64 = 2_000;
pub const LOOK_LOCKS_WARN_US: u64 = 500;

/// `rt_holder_look` (447).
pub fn rt_holder_look(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtSlotRefresh).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut look, mut locks, mut look_most, mut locks_most) = (0u64, 0u64, (0u64, 0u64), 0u64);
    for e in &events {
        let [l, k] = unpack_u32x2(e.p[3]);
        look += l;
        locks += k;
        locks_most = locks_most.max(k);
        if l > look_most.0 || look_most.1 == 0 {
            look_most = (l, e.id);
        }
    }
    let n = events.len() as u64;
    let span_us = last.us.saturating_sub(first.us);
    let every = if n > 1 { span_us as f64 / 1e6 / (n - 1) as f64 } else { 0.0 };
    let dear = look / n >= LOOK_WARN_US || locks_most >= LOOK_LOCKS_WARN_US;
    let mut v = Verdict::new(
        if dear { Severity::Warning } else { Severity::Info },
        format!(
            "RT holder look's own cost, {n} looks (one every {every:.1} s): {:.2} ms of the later thread a look ({:.2} at most), the \
             store's and the slots' locks taken and held {} µs a look ({locks_most} at most); {:.3}% of the later thread's time",
            look as f64 / 1e3 / n as f64,
            look_most.0 as f64 / 1e3,
            locks / n,
            if span_us > 0 { 100.0 * look as f64 / span_us as f64 } else { 0.0 },
        ),
    );
    v.what = "The look behind rt_lease_ages, rt_bin_classes and rt_slot_refresh runs in every run since lane m-rt, on the \
              later thread (which also frees what lists let go), holding the builds' store lock and the view heap slots' \
              lock while it copies what they hold. It is timed, never queued twice, and taken less often where it is dear: \
              at most 0.2% of the later thread and 0.05% of the time under the locks, every ten seconds at least."
        .into();
    v.cause = if dear {
        format!("a dear look: taken every {every:.1} s instead of every second, by its own limit")
    } else {
        "the look is nearly free".into()
    };
    if dear {
        v.next.push(
            "the holder and bin figures (rt_lease_ages, rt_bin_classes) are from fewer looks; a store lock wait in rt_title_calls \
             ('store lock') in the same seconds may be this look's"
                .into(),
        );
    }
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(look_most.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "speed:rt_holder_look".into();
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

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn nothing_without_events() {
        let v = view(&[]);
        assert!(rt_made_split(&v).is_empty() && rt_stream_calls(&v).is_empty() && rt_slot_refresh(&v).is_empty() && rt_holder_look(&v).is_empty());
    }

    #[test]
    fn the_memory_made_names_the_system_call() {
        // (60 frames: 12 ms committed, 1 reserved, 0 mappings, 2 priority; 3 ms of heaps; 150 ms of calls.)
        let split = [pack_u16x4(1_200, 100, 0, 200), pack_u16x4(600, 30, 0, 250), pack_u16x4(7, 2, 0, 9), pack_u32x2(21 << 10, 512 << 10)];
        let calls = [pack_u32x2(150_000, 80_000), pack_u16x4(3_000, 0, 0, 1_500), pack_u16x4(300, 0, 0, 3), pack_u16x4(90, 7, 1, 2)];
        let e = [ev(1, EventKind::RtTitleCalls, 60, calls), ev(2, EventKind::RtMadeSplit, 60, split)];
        let v = rt_made_split(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("0.300 ms a frame over 60 frames (12% of the calls)"), "{t}");
        assert!(t.contains("[committed creates 0.200, reserved creates 0.017, tile mappings 0.000, residency priority 0.033, heap creates 0.050]"), "{t}");
        assert!(t.contains("7 committed buffers made (21.0 MB of memory), 2 reserved (512.0 MB of address space, no memory)"), "{t}");
        assert!(t.contains("1 heaps, 9 buffers taken from the bin") && t.contains("committed create 6.00 ms") && t.contains("heap create 2.50 ms"), "{t}");
        assert!(v[0].cause.contains("committed creates lead (0.200 ms a frame, 67%"), "{}", v[0].cause);
        assert!(v[0].next[0].contains("A5-3"), "{:?}", v[0].next);
        // (No single call of 4 ms: Info; the heaps leading: the spare heap.)
        let split = [pack_u16x4(10, 0, 0, 0), pack_u16x4(10, 0, 0, 300), pack_u16x4(1, 0, 0, 0), pack_u32x2(64, 0)];
        let e = [ev(1, EventKind::RtTitleCalls, 60, calls), ev(2, EventKind::RtMadeSplit, 60, split)];
        let v = rt_made_split(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("heap creates lead") && v[0].next[0].contains("A4-4"), "{} {:?}", v[0].cause, v[0].next);
    }

    #[test]
    fn calls_on_the_translation_threads_are_said_apart() {
        let stream = [pack_u32x2(120_000, 90_000), pack_u16x4(0, 500, 0, 2_000), pack_u16x4(100, 0, 0, 2), pack_u16x4(90, 6, 1, 0)];
        let made = [pack_u16x4(1_900, 100, 0, 0), pack_u16x4(700, 50, 0, 100), pack_u16x4(6, 1, 0, 3), pack_u32x2(18 << 10, 256 << 10)];
        let title = [pack_u32x2(12_000, 0), pack_u16x4(0, 900, 0, 0), 0, pack_u16x4(90, 0, 0, 0)];
        let e = [ev(1, EventKind::RtTitleCalls, 60, title), ev(2, EventKind::RtStreamCalls, 60, stream), ev(3, EventKind::RtStreamMade, 60, made)];
        let v = rt_stream_calls(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("2.00 ms a frame over 60 frames (90 calls)") && t.contains("record 1.50") && t.contains("buffers made 0.33"), "{t}");
        assert!(t.contains("committed creates 0.317, reserved creates 0.017") && t.contains("6 committed buffers (18.0 MB), 1 reserved (256.0 MB"), "{t}");
        assert!(t.contains("2 calls of 4 ms or more") && t.contains("the title's threads in those seconds 0.20 ms a frame"), "{t}");
        assert!(v[0].cause.contains("record (1.50 ms a frame, 75%)"), "{}", v[0].cause);
    }

    /// A look: the slots' aged MiB (event 550's 1-5 s band), then 559.
    fn look(id: u64, slots_aged: u64, runs: u64, gap: u64, refused: u64, old_mb: u64) -> [EventRec; 2] {
        [
            ev(2 * id, EventKind::RtLeaseAges, 0, [0, pack_u16x4(10, slots_aged, 0, 0), 0, 0]),
            ev(
                2 * id + 1,
                EventKind::RtSlotRefresh,
                0,
                [pack_u32x2(runs, gap), pack_u16x4(12, 5, 3, old_mb), pack_u32x2(refused, 1), pack_u32x2(300, 40)],
            ),
        ]
    }

    #[test]
    fn slots_that_wait_for_a_bind_point_to_the_sweep() {
        let e: Vec<EventRec> = [look(1, 150, 0, 1_700, 90, 140), look(2, 200, 10, 900, 80, 160), look(3, 5, 600, 20, 0, 0)].concat();
        let v = rt_slot_refresh(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("3 looks: 203 heap-reading binds a look, the longest gap between them 900 ms at the median (1700 at most)"), "{t}");
        assert!(t.contains("refused before the slots 170 (22%)") && t.contains("12 slots noted, 5 holding a top level gone, 3 for 0.5 s or more (100 MB on average, 160 at most)"), "{t}");
        assert!(t.contains("in the 2 looks") && t.contains("1700 ms at the median, 94% of such binds refused, 150 MB") && t.ends_with("slots wait for a bind that does not come"), "{t}");
        assert!(v[0].next[0].contains("A5-4") && v[0].next[0].contains("its gate is met"), "{:?}", v[0].next);
        assert_eq!(v[0].events[0], 5);
    }

    #[test]
    fn slots_refreshed_every_frame_are_in_flight_holds() {
        let e: Vec<EventRec> = [look(1, 150, 600, 18, 0, 0), look(2, 160, 580, 25, 2, 0)].concat();
        let v = rt_slot_refresh(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        assert!(v[0].title.ends_with("slots refresh every frame; the slot bytes are in-flight holds"), "{}", v[0].title);
        assert!(v[0].next[0].starts_with("do not build the slot sweep"), "{:?}", v[0].next);
        // (Nothing held long: nothing to say of the sweep.)
        let e: Vec<EventRec> = look(1, 3, 600, 18, 0, 0).to_vec();
        let v = rt_slot_refresh(&view(&e));
        assert!(v[0].title.ends_with("no look had 128 MB or more held by slots for a second or more") && v[0].next.is_empty(), "{}", v[0].title);
        // (The binds stop but little is held through old top levels.)
        let e: Vec<EventRec> = look(1, 150, 0, 2_000, 5, 20).to_vec();
        let v = rt_slot_refresh(&view(&e));
        assert!(v[0].severity == Severity::Warning && v[0].next[0].contains("would free little"), "{:?}", v[0].next);
    }

    #[test]
    fn the_looks_cost_is_said_and_a_dear_one_warns() {
        let cheap = |id: u64| ev(id, EventKind::RtSlotRefresh, 0, [0, 0, 0, pack_u32x2(300, 40)]);
        let v = rt_holder_look(&view(&[cheap(1), cheap(2), cheap(3)]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Info));
        let t = &v[0].title;
        assert!(t.contains("3 looks (one every 1.0 s): 0.30 ms of the later thread a look (0.30 at most)"), "{t}");
        assert!(t.contains("held 40 µs a look (40 at most); 0.045% of the later thread's time"), "{t}");
        let dear = |id: u64| ev(id, EventKind::RtSlotRefresh, 0, [0, 0, 0, pack_u32x2(10_000, 700)]);
        let v = rt_holder_look(&view(&[dear(1), dear(6)]));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].cause.contains("taken every 5.0 s"), "{}", v[0].cause);
    }
}
