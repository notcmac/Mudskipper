//! Lane m-rt (2026-12-22): host ray tracing's builder calls on the title's
//! threads and who holds its idle card memory.
//!
//! - `rt_title_calls` (440): from events `rt_title_calls` (552) and
//!   `rt_call_kinds` (553), the ms a frame the title's threads spend in the
//!   builder's calls, by kind and by exclusive part (waiting for the list's
//!   translation, recording, reading descriptions, the driver's sizes,
//!   buffers made, heaps made, the store's lock, the builds' line, other).
//! - `rt_slow_calls` (441): from event `rt_slow_call` (554), the calls of
//!   4 ms or more, what they did and which part made them slow.
//! - `rt_lease_ages` (442): from event `rt_lease_ages` (550), the slab
//!   leases of structures gone by holder and age.
//! - `rt_bin_classes` (443): from event `rt_bin_classes` (551), the RT
//!   recycle bin by what its buffers were for, and the slabs' free room.
//!
//! Lane fx-rt (2026-12-22): "buffers made" is the time of the system calls
//! that make memory other than heaps, each alone (`super::rt_made` splits
//! it: committed creation, reserved creation, tile mappings, residency
//! priority); the buffers and MB counted are committed ones only; slow
//! calls recorded on our translation threads (`MUD_RT_BUILDS_IN_STREAM`,
//! event 554's `aux` bit 0) are counted apart.
//!
//! Why: the city drives of 2026-12-21 recorded 2.7-4.3 ms a frame of
//! builds on the title's thread with about 1.3 ms of it broken out, single
//! calls of 8-49 ms, and RT card memory peaking ~3.2 GB of which ~1.8 GB
//! held nothing traced (the bin 956 MB, leases of no level 518 MB, the
//! slabs' free room 327 MB) with no holder or age named.

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_FRAMES, EventKind, EventRec};

/// Events `rt_slow_call` (554) and `rt_slow_made` (556)'s `aux` bit for a
/// call recorded on one of our translation threads.
pub const AUX_STREAM: u16 = 1;

/// The parts' names in the events' order (`rt_title_calls`).
pub(super) const PARTS: [&str; 9] = ["wait for the translation", "record", "inputs", "sizes", "buffers made", "heaps made", "store lock", "line", "other"];

/// The kinds' names (`rt_call_kinds`, `rt_slow_call`).
const KINDS: [&str; 6] = ["prebuild", "build", "rehydrate", "copy", "block", "freed"];

/// ms a frame from which the calls warn.
pub const CALLS_WARN_MS: f64 = 2.0;

/// The calls' parts in µs from an `rt_title_calls` (or `rt_stream_calls`)
/// event: [`PARTS`]' order.
pub(super) fn parts_of(e: &EventRec) -> [u64; 9] {
    let [total, record] = unpack_u32x2(e.p[0]);
    let [wait, inputs, sizes, create] = unpack_u16x4(e.p[1]).map(|t| t * 10);
    let [heap, lock, line, _] = unpack_u16x4(e.p[2]);
    let (heap, lock, line) = (heap * 10, lock * 10, line * 10);
    let named = record + wait + inputs + sizes + create + heap + lock + line;
    [wait, record, inputs, sizes, create, heap, lock, line, total.saturating_sub(named)]
}

/// `rt_title_calls` (440).
pub fn rt_title_calls(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtTitleCalls).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let (mut frames, mut total, mut slow, mut calls, mut made, mut heaps, mut locks) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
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
        let [c, m, h, l] = unpack_u16x4(e.p[3]);
        calls += c;
        made += m;
        heaps += h;
        locks += l;
        let ms = t as f64 / 1e3 / f as f64;
        if ms > busiest.0 {
            busiest = (ms, e.id);
        }
    }
    let mut kinds = [0u64; 6];
    let mut kind_us = [0u64; 4];
    let (mut longest, mut made_kb) = (0u64, 0u64);
    for e in view.events_of(EventKind::RtCallKinds) {
        let [a, b, c, d] = unpack_u16x4(e.p[0]);
        let [bl, fr, _, _] = unpack_u16x4(e.p[1]);
        for (s, v) in kinds.iter_mut().zip([a, b, c, d, bl, fr]) {
            *s += v;
        }
        for (s, v) in kind_us.iter_mut().zip(unpack_u16x4(e.p[2])) {
            *s += v * 10;
        }
        let [kb, most] = unpack_u32x2(e.p[3]);
        made_kb += kb;
        longest = longest.max(most);
    }
    // (Lane fx-rt: the calls recorded on our translation threads, apart.)
    let streamed: u64 = view.events_of(EventKind::RtStreamCalls).map(|e| unpack_u16x4(e.p[3])[0]).sum();
    // (Lane r-rtheap: whole buffers placed in heaps that stay, MUD_RT_HEAP_PIECES, rt_heap_pieces.)
    let pieces = super::rt_heap::pieces_sum(&view.events_of(EventKind::RtHeapPieces).collect::<Vec<_>>());
    let placed_words = if pieces.placed_in > 0 || pieces.on > 0 {
        format!(
            "; {} whole buffers placed in heaps that stay instead of committed, {} calls made a kernel allocation, {} of them of 4 ms \
             or more (MUD_RT_HEAP_PIECES, rt_heap_pieces)",
            pieces.placed_in, pieces.calls_alloc, pieces.slow_alloc
        )
    } else {
        String::new()
    };
    let f = frames.max(1) as f64;
    let ms = |us: u64| us as f64 / 1e3 / f;
    let a_frame = ms(total);
    let kinds_words: Vec<String> =
        KINDS.iter().zip(kinds).filter(|(_, n)| *n > 0).map(|(k, n)| format!("{k} {:.1}", n as f64 / f)).collect();
    let parts_words: Vec<String> = PARTS.iter().zip(parts).map(|(p, us)| format!("{p} {:.2}", ms(us))).collect();
    let (lead, lead_us) = PARTS.iter().zip(parts).max_by_key(|(_, us)| *us).map_or(("none", 0), |(p, us)| (*p, us));
    let mut v = Verdict::new(
        if a_frame >= CALLS_WARN_MS { Severity::Warning } else { Severity::Info },
        format!(
            "RT builder calls on the title's threads: {a_frame:.2} ms a frame over {frames} frames ({calls} calls; a frame: {}); by \
             part ms a frame [{}]; committed buffers made {:.2} a frame ({:.1} MB in all), heaps made {heaps}, store lock waits \
             {locks}; {slow} calls of 4 ms or more (the longest {:.2} ms); the busiest second {:.2} ms a frame{}{placed_words}",
            kinds_words.join(", "),
            parts_words.join(", "),
            made as f64 / f,
            made_kb as f64 / 1024.0,
            longest as f64 / 1e3,
            busiest.0,
            if streamed > 0 {
                format!("; {streamed} more calls were recorded on our translation threads (MUD_RT_BUILDS_IN_STREAM, rt_stream_calls)")
            } else {
                String::new()
            },
        ),
    );
    v.what = "Every call the title makes into host ray tracing's builder (prebuild, build, rehydrate, copy, the structure \
              memory's block and freed) is timed on the thread that makes it, whole and by exclusive part: a part inside \
              another counts only in the inner one, so the parts sum to the calls. 'record' is the builds' own recording, \
              'inputs' reading the title's descriptions and refreshing their sources, 'sizes' the driver's size queries, \
              'buffers made' the system calls that make memory other than heaps, each alone (rt_made_split splits it), 'heaps \
              made' CreateHeap alone, 'line' the builds' line and its looks. The frames are those from the first call to the \
              last of each second: a stretch with no calls is not counted."
        .into();
    v.cause = format!("the largest part: {lead} ({:.2} ms a frame, {:.0}% of the calls)", ms(lead_us), 100.0 * lead_us as f64 / total.max(1) as f64);
    if lead == "wait for the translation" || lead == "record" {
        v.next.push(
            "A/B MUD_RT_BUILDS_IN_STREAM (MUD_AB=60,MUD_RT_BUILDS_IN_STREAM): the recording moves to the translation threads; watch \
             'none built', and add rt_stream_calls to this figure in the phase where it is on"
                .into(),
        );
    }
    if lead == "buffers made" || lead == "heaps made" {
        v.next.push("buffers or heaps made inline: rt_made_split names the system call and what to do about it (A4-4, A5-3, N8-2)".into());
    }
    v.next.push("judge the slow calls with rt_slow_calls".into());
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(busiest.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "speed:rt_title_calls".into();
    vec![v]
}

/// A slow call's parts in µs: [`PARTS`]' order (other last).
fn slow_parts(e: &EventRec) -> (u64, [u64; 9]) {
    let [total, wait, record, inputs] = unpack_u16x4(e.p[1]).map(|t| t * 10);
    let [sizes, create, heap, lock] = unpack_u16x4(e.p[2]).map(|t| t * 10);
    let line = unpack_u16x4(e.p[3])[0] * 10;
    let named = wait + record + inputs + sizes + create + heap + lock + line;
    (total, [wait, record, inputs, sizes, create, heap, lock, line, total.saturating_sub(named)])
}

/// `rt_slow_calls` (441).
pub fn rt_slow_calls(view: &View<'_>) -> Vec<Verdict> {
    // (Lane fx-rt: those recorded on our translation threads apart, `aux` bit 0.)
    let all: Vec<&EventRec> = view.events_of(EventKind::RtSlowCall).collect();
    let streamed: Vec<&EventRec> = all.iter().copied().filter(|e| e.aux & AUX_STREAM != 0).collect();
    let mut events: Vec<&EventRec> = if streamed.len() == all.len() { all } else { all.into_iter().filter(|e| e.aux & AUX_STREAM == 0).collect() };
    let on_stream = events.first().is_some_and(|e| e.aux & AUX_STREAM != 0);
    let (Some(first), Some(last)) = (events.first().copied(), events.last().copied()) else { return Vec::new() };
    // (Their memory made by system call, event 556: µs of committed
    // creation, reserved creation, tile mappings, residency priority.)
    let mut split = super::rt_made::Split::default();
    for e in view.events_of(EventKind::RtSlowMade).filter(|e| (e.aux & AUX_STREAM != 0) == on_stream) {
        split.add(e);
    }
    let mut parts = [0u64; 9];
    let mut by_kind = [0u64; 6];
    let (mut total, mut made, mut heaps, mut with_made) = (0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let (t, p) = slow_parts(e);
        total += t;
        for (s, v) in parts.iter_mut().zip(p) {
            *s += v;
        }
        let [kind, _, m, h] = unpack_u16x4(e.p[0]);
        by_kind[(kind as usize).min(5)] += 1;
        made += m;
        heaps += h;
        with_made += u64::from(m + h > 0);
    }
    events.sort_by_key(|e| std::cmp::Reverse(slow_parts(e).0));
    let n = events.len() as u64;
    let share: Vec<String> = PARTS
        .iter()
        .zip(parts)
        .filter(|(_, us)| *us > 0)
        .map(|(p, us)| format!("{p} {:.0}%", 100.0 * us as f64 / total.max(1) as f64))
        .collect();
    let kinds: Vec<String> = KINDS.iter().zip(by_kind).filter(|(_, c)| *c > 0).map(|(k, c)| format!("{k} {c}")).collect();
    let longest = slow_parts(events[0]).0;
    let (lead, lead_us) = PARTS.iter().zip(parts).max_by_key(|(_, us)| *us).map_or(("none", 0), |(p, us)| (*p, us));
    let pct = |us: u64| 100.0 * us as f64 / total.max(1) as f64;
    let split_us = [split.us[0], split.us[1], split.us[2], split.us[3], parts[5]];
    let split_words = if split.us.iter().sum::<u64>() + split.counts.iter().sum::<u64>() > 0 {
        let by: Vec<String> = super::rt_made::CALLS.iter().zip(split_us).map(|(c, us)| format!("{c} {:.0}%", pct(us))).collect();
        format!(
            "; of their time by system call [{}]: {} committed buffers ({:.1} MB of memory), {} reserved ({:.1} MB of address space, \
             no memory), {} sends of tile mappings; the longest single: committed create {:.2} ms, reserved create {:.2} ms, tile \
             mappings {:.2} ms, heap create {:.2} ms",
            by.join(", "),
            split.counts[0],
            split.kib[0] as f64 / 1024.0,
            split.counts[1],
            split.kib[1] as f64 / 1024.0,
            split.counts[2],
            split.longest[0] as f64 / 1e3,
            split.longest[1] as f64 / 1e3,
            split.longest[2] as f64 / 1e3,
            split.longest[3] as f64 / 1e3,
        )
    } else {
        String::new()
    };
    let mut v = Verdict::new(
        if longest >= 8_000 { Severity::Warning } else { Severity::Info },
        format!(
            "RT builder calls of 4 ms or more{}: {n} ({}), {:.1} ms on average, the longest {:.2} ms; of their time [{}]; {with_made} \
             of them made buffers or heaps ({made} buffers, {heaps} heaps){split_words}{}",
            if on_stream { " (all recorded on our translation threads)" } else { "" },
            kinds.join(", "),
            total as f64 / 1e3 / n as f64,
            longest as f64 / 1e3,
            share.join(", "),
            if !on_stream && !streamed.is_empty() {
                format!("; {} more on our translation threads (MUD_RT_BUILDS_IN_STREAM, rt_stream_calls)", streamed.len())
            } else {
                String::new()
            },
        ),
    );
    v.what = "Each builder call of 4 ms or more on the title's threads (the 16 longest a second), split as rt_title_calls \
              splits them, with what it did (structures asked and recorded, buffers and heaps made); the longest are \
              listed in 'next' from their notes."
        .into();
    v.cause = format!("the slow calls' time went mostly to {lead} ({:.0}%)", 100.0 * lead_us as f64 / total.max(1) as f64);
    // (The system call behind it, where the split was recorded.)
    if (lead == "buffers made" || lead == "heaps made") && !split_words.is_empty() {
        let (call, us) = super::rt_made::CALLS.iter().zip(split_us).max_by_key(|(_, us)| *us).map_or(("none", 0), |(c, us)| (*c, us));
        v.cause += &format!(", of it {call} the most ({:.0}% of the slow calls' time)", pct(us));
    }
    for e in events.iter().take(5) {
        let words = view.note(e.id).map_or_else(|| format!("{:.2} ms", slow_parts(e).0 as f64 / 1e3), str::to_owned);
        v.next.push(format!("slow call (event {}): {words}", e.id));
    }
    v.confidence = 0.75;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = events.iter().take(8).map(|e| e.id).collect();
    v.key = "speed:rt_slow_calls".into();
    vec![v]
}

/// MiB held a second or more (on average) from which the lease ages warn.
pub const AGED_WARN_MB: u64 = 256;

/// `rt_lease_ages` (442).
pub fn rt_lease_ages(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtLeaseAges).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // (tables, slots, the rest by band; waiting, moves, no end noted, gone.)
    let mut rows = [[0u64; 4]; 3];
    let mut other = [0u64; 4];
    let mut peak = (0u64, 0u64);
    for e in &events {
        for (r, w) in rows.iter_mut().zip(&e.p[..3]) {
            for (s, v) in r.iter_mut().zip(unpack_u16x4(*w)) {
                *s += v;
            }
        }
        let o = unpack_u16x4(e.p[3]);
        for (s, v) in other.iter_mut().zip(o) {
            *s += v;
        }
        if o[3] > peak.0 {
            peak = (o[3], e.id);
        }
    }
    let n = events.len() as u64;
    let avg = |v: u64| v / n;
    let names = ["tables", "slots", "the rest (lists' holds)"];
    let rows_words: Vec<String> = names
        .iter()
        .zip(rows)
        .map(|(name, r)| format!("{name} {}/{}/{}/{}", avg(r[0]), avg(r[1]), avg(r[2]), avg(r[3])))
        .collect();
    let aged: Vec<(&str, u64)> = names.iter().zip(rows).map(|(name, r)| (*name, avg(r[1] + r[2] + r[3]))).collect();
    let aged_all: u64 = aged.iter().map(|a| a.1).sum();
    let (lead, lead_mb) = aged.iter().copied().max_by_key(|a| a.1).unwrap_or(("none", 0));
    let mut v = Verdict::new(
        if aged_all >= AGED_WARN_MB { Severity::Warning } else { Severity::Info },
        format!(
            "RT leases of structures gone by holder and age, {n} looks: {} MB on average ({} at most); MB on average by age \
             <1 s/1-5 s/5-30 s/30 s+ [{}]; waiting for the fence {}, moves {}, no end noted {}; held a second or more {aged_all} MB, \
             most by {lead} ({lead_mb} MB)",
            avg(other[3]),
            peak.0,
            rows_words.join(", "),
            avg(other[0]),
            avg(other[1]),
            avg(other[2]),
        ),
    );
    v.what = "Once a second the slab leases no structure alive names are attributed to their first holder (a top level's \
              table, a view heap slot, a bind waiting for its list's fence, a slab move, else the rest: lists' holds until \
              their reset after the bury lag) and aged from when their structure left the store."
        .into();
    v.cause = if aged_all >= AGED_WARN_MB {
        format!("{lead} hold leases of structures gone for a second or more ({lead_mb} MB on average)")
    } else {
        "leases of structures gone let go within a second, mostly".into()
    };
    if lead.starts_with("the rest") && lead_mb >= 128 {
        v.next.push("lists' holds past their run: A/B MUD_RT_LEASE_FENCE (MUD_AB=45,MUD_RT_LEASE_FENCE)".into());
    }
    if lead == "slots" && lead_mb >= 128 {
        v.next.push("view heap slots keep old top levels (and their tables) until refreshed (A5-4)".into());
    }
    v.confidence = 0.65;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:rt_lease_ages".into();
    vec![v]
}

/// MiB of the bin on average whose look warns when most of it is a second
/// or more old.
pub const BIN_WARN_MB: u64 = 512;

/// `rt_bin_classes` (443).
pub fn rt_bin_classes(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RtBinClasses).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // (scratch, build, compacted, instance, inputs, other; takeable, old; slab free.)
    let mut sums = [0u64; 9];
    let mut peak = (0u64, 0u64, [0u64; 6]);
    for e in &events {
        let [s, b, c, i] = unpack_u16x4(e.p[0]);
        let [inp, o, ready, old] = unpack_u16x4(e.p[1]);
        let free = unpack_u16x4(e.p[3])[2];
        for (sum, v) in sums.iter_mut().zip([s, b, c, i, inp, o, ready, old, free]) {
            *sum += v;
        }
        let all = s + b + c + i + inp + o;
        if all >= peak.0 {
            peak = (all, e.id, [s, b, c, i, inp, o]);
        }
    }
    let n = events.len() as u64;
    let avg = |i: usize| sums[i] / n;
    let roles = ["scratch", "structures built", "compacted copies", "instances", "decoded inputs", "other"];
    let avg_words: Vec<String> = roles.iter().enumerate().map(|(i, r)| format!("{r} {}", avg(i))).collect();
    let peak_words: Vec<String> = roles.iter().zip(peak.2).map(|(r, mb)| format!("{r} {mb}")).collect();
    let all: u64 = (0..6).map(avg).sum();
    let idle = all >= BIN_WARN_MB && avg(7) * 2 >= all;
    let (lead, lead_mb) = roles.iter().enumerate().map(|(i, r)| (*r, avg(i))).max_by_key(|r| r.1).unwrap_or(("none", 0));
    let mut v = Verdict::new(
        if idle { Severity::Warning } else { Severity::Info },
        format!(
            "RT recycle bin by class, {n} looks: {all} MB on average [{}], at the largest look {} MB [{}]; takeable now {} MB, in \
             the bin a second or more {} MB on average; the shared slabs' free room {} MB on average",
            avg_words.join(", "),
            peak.0,
            peak_words.join(", "),
            avg(6),
            avg(7),
            avg(8),
        ),
    );
    v.what = "Once a second the RT recycle bin's buffers (let go, kept for the next ask of their state and size) are summed \
              by what they were for: a work buffer by its last use (scratch, decoded inputs, rewritten instances), a slab \
              by what it was made for (a build or a compacted copy), the title's structure blocks as structures built."
        .into();
    v.cause = if idle {
        format!("the bin holds mostly buffers a second or more old, {lead} the most ({lead_mb} MB on average)")
    } else {
        format!("the bin as used, {lead} the most ({lead_mb} MB on average)")
    };
    if idle {
        v.next.push("a budget-aware bin (MUD_RT_RECYCLE_BIG's cap for the default bin, A5-3) or kept heaps for work buffers (N8-2)".into());
    }
    v.confidence = 0.65;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    v.events = std::iter::once(peak.1).filter(|&id| id > 0).chain(events.iter().take(7).map(|e| e.id)).collect();
    v.key = "memory:rt_bin_classes".into();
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
        assert!(rt_title_calls(&v).is_empty() && rt_slow_calls(&v).is_empty() && rt_lease_ages(&v).is_empty() && rt_bin_classes(&v).is_empty());
    }

    #[test]
    fn title_calls_are_split_and_the_largest_part_named() {
        // (60 frames: 150 ms of calls, 80 recording, 30 waiting, 20 buffers made, 1.23 the line.)
        let calls = [
            pack_u32x2(150_000, 80_000),
            pack_u16x4(3_000, 0, 0, 2_000),
            pack_u16x4(0, 0, 123, 3),
            pack_u16x4(90, 7, 1, 2),
        ];
        let kinds = [pack_u16x4(0, 60, 30, 0), pack_u16x4(0, 0, 40, 35), pack_u16x4(10_000, 5_000, 0, 0), pack_u32x2(21 << 10, 30_600)];
        let e = [ev(1, EventKind::RtTitleCalls, 60, calls), ev(2, EventKind::RtCallKinds, 60, kinds)];
        let v = rt_title_calls(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("2.50 ms a frame over 60 frames (90 calls; a frame: build 1.0, rehydrate 0.5)"), "{t}");
        assert!(t.contains("wait for the translation 0.50, record 1.33") && t.contains("buffers made 0.33") && t.contains("other 0.31"), "{t}");
        assert!(t.contains("3 calls of 4 ms or more (the longest 30.60 ms)") && t.contains("(21.0 MB in all)"), "{t}");
        assert!(v[0].cause.contains("record (1.33 ms a frame, 53%"), "{}", v[0].cause);
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RT_BUILDS_IN_STREAM")));
        // (A quiet stretch: Info.)
        let quiet = [ev(1, EventKind::RtTitleCalls, 60, [pack_u32x2(6_000, 3_000), 0, 0, pack_u16x4(30, 0, 0, 0)])];
        assert_eq!(rt_title_calls(&view(&quiet))[0].severity, Severity::Info);
    }

    #[test]
    fn slow_calls_say_why() {
        let slow = |id: u64, total: u64, create: u64, record: u64| {
            ev(
                id,
                EventKind::RtSlowCall,
                0,
                [pack_u16x4(2, 12, 5, 1), pack_u16x4(total, 0, record, 0), pack_u16x4(0, create, 0, 0), pack_u16x4(0, 9, 1, 40)],
            )
        };
        let e = [slow(1, 3_060, 2_000, 800), slow(2, 500, 100, 300)];
        let v = rt_slow_calls(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("2 (rehydrate 2), 17.8 ms on average, the longest 30.60 ms"), "{t}");
        assert!(t.contains("buffers made 59%") && t.contains("2 of them made buffers or heaps (10 buffers, 2 heaps)"), "{t}");
        assert!(v[0].cause.contains("buffers made (59%)"), "{}", v[0].cause);
        // (The longest first; no note offline: the ms.)
        assert_eq!(v[0].events[0], 1);
        assert!(v[0].next[0].contains("event 1): 30.60 ms"), "{:?}", v[0].next);
        // (No split recorded, an older session: not said.)
        assert!(!t.contains("by system call"), "{t}");
    }

    #[test]
    fn slow_calls_name_the_system_call_and_leave_out_reserved_address_space() {
        let slow = |id: u64, aux: u16| {
            ev(
                id,
                EventKind::RtSlowCall,
                aux,
                [pack_u16x4(2, 12, 5, 1), pack_u16x4(2_000, 0, 300, 0), pack_u16x4(0, 1_500, 100, 0), pack_u16x4(0, 9, 1, 40)],
            )
        };
        let made = |id: u64, aux: u16| {
            ev(
                id,
                EventKind::RtSlowMade,
                aux,
                [pack_u16x4(1_300, 20, 0, 180), pack_u16x4(900, 20, 0, 100), pack_u16x4(5, 1, 0, 2), pack_u32x2(40 << 10, 512 << 10)],
            )
        };
        let e = [slow(1, 0), made(2, 0), slow(3, AUX_STREAM), made(4, AUX_STREAM)];
        let v = rt_slow_calls(&view(&e));
        let t = &v[0].title;
        // (The one on a translation thread is counted apart.)
        assert!(t.starts_with("RT builder calls of 4 ms or more: 1 (rehydrate 1), 20.0 ms on average"), "{t}");
        assert!(t.contains("buffers made 75%") && t.ends_with("; 1 more on our translation threads (MUD_RT_BUILDS_IN_STREAM, rt_stream_calls)"), "{t}");
        assert!(
            t.contains("by system call [committed creates 65%, reserved creates 1%, tile mappings 0%, residency priority 9%, heap creates 5%]"),
            "{t}"
        );
        assert!(t.contains("5 committed buffers (40.0 MB of memory), 1 reserved (512.0 MB of address space, no memory)"), "{t}");
        assert!(t.contains("the longest single: committed create 9.00 ms") && t.contains("heap create 1.00 ms"), "{t}");
        assert!(v[0].cause.contains("buffers made (75%), of it committed creates the most (65% of the slow calls' time)"), "{}", v[0].cause);
        // (Only streamed ones: said as such.)
        let e = [slow(3, AUX_STREAM), made(4, AUX_STREAM)];
        let v = rt_slow_calls(&view(&e));
        assert!(v[0].title.starts_with("RT builder calls of 4 ms or more (all recorded on our translation threads): 1 "), "{}", v[0].title);
    }

    #[test]
    fn lease_ages_name_the_holder_of_old_memory() {
        let looks = |id: u64, rest: [u64; 4]| {
            ev(
                id,
                EventKind::RtLeaseAges,
                0,
                [pack_u16x4(50, 10, 0, 0), pack_u16x4(20, 30, 0, 0), pack_u16x4(rest[0], rest[1], rest[2], rest[3]), pack_u16x4(0, 2, 5, 600)],
            )
        };
        let e = [looks(1, [100, 300, 100, 0]), looks(2, [100, 300, 60, 40])];
        let v = rt_lease_ages(&view(&e));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("600 MB on average (600 at most)") && t.contains("tables 50/10/0/0, slots 20/30/0/0, the rest (lists' holds) 100/300/80/20"), "{t}");
        assert!(t.contains("held a second or more 440 MB, most by the rest (lists' holds) (400 MB)"), "{t}");
        assert!(v[0].next.iter().any(|n| n.contains("MUD_RT_LEASE_FENCE")));
        let young = [looks(1, [100, 0, 0, 0])];
        assert_eq!(rt_lease_ages(&view(&young))[0].severity, Severity::Info);
    }

    #[test]
    fn the_bin_by_class_warns_when_it_idles() {
        let look = |id: u64, old: u64| {
            ev(
                id,
                EventKind::RtBinClasses,
                0,
                [pack_u16x4(400, 300, 20, 10), pack_u16x4(150, 76, 200, old), pack_u32x2(300, 956 << 10), pack_u16x4(1024, 40, 327, 0)],
            )
        };
        let v = rt_bin_classes(&view(&[look(1, 900), look(2, 700)]));
        assert_eq!((v.len(), v[0].severity), (1, Severity::Warning));
        let t = &v[0].title;
        assert!(t.contains("956 MB on average [scratch 400, structures built 300, compacted copies 20, instances 10, decoded inputs 150, other 76]"), "{t}");
        assert!(t.contains("a second or more 800 MB") && t.contains("free room 327 MB"), "{t}");
        assert!(v[0].cause.contains("scratch the most (400 MB"), "{}", v[0].cause);
        assert_eq!(rt_bin_classes(&view(&[look(1, 10)]))[0].severity, Severity::Info);
    }
}
