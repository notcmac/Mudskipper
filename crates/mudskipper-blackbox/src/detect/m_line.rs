//! Lane m-line (2026-12-22): our line's waits named, its parts in spike
//! frames, the card cache's looks by thread and its probes, and texture
//! refreshes split by phase and thread (events 560-565, detectors 450-454).
//!
//! Why: the line costs 15-17 ms a frame in the city and must get under ~12;
//! its lock and helper waits (0.6-1.4 ms a frame) were unnamed, the card
//! cache's looks (~75 ms/s of CPU) were one total with no thread, and the
//! refresh flushes' 4.7 ms were "reading, hashing and detiling" as one
//! figure.

use std::collections::HashMap;

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{AUX_SWITCH, EventKind, EventRec};

/// A place waited at this many ms a frame or more warns.
pub const SITE_WARN_MS: f64 = 0.3;
/// Looks on the line this many ms a frame or more warn.
pub const LOOKS_LINE_WARN_MS: f64 = 0.3;

fn frames_of(events: &[&EventRec], mask: u16, shift: u16) -> u64 {
    events.iter().map(|e| u64::from((e.aux >> shift) & mask)).sum::<u64>().max(1)
}

/// The run's frames and game frames (not loading, our menu shut) from the
/// `line_wait_named` events (562), which go every second, waits or none
/// (lane fx-line): what "a frame" divides by, so that a figure is over the
/// whole run and not only over the seconds with something to tell. `None`
/// without any (a recording from before).
fn run_frames(view: &View<'_>) -> Option<(u64, u64)> {
    let mut any = false;
    let (mut all, mut game) = (0u64, 0u64);
    for e in view.events_of(EventKind::LineWaitNamed) {
        any = true;
        all += u64::from(e.aux & 0x3fff);
        // (The top 16 bits are 1 where the word carries the game frames.)
        let [.., frames, carried] = unpack_u16x4(e.p[3]);
        game += if carried == 1 { frames } else { 0 };
    }
    any.then_some((all, game))
}

fn span(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
        v.events = events.iter().take(8).map(|e| e.id).collect();
    }
}

/// `line_wait_sites` (450): from events 560 and 562, the places our line
/// waited at, ranked by ms a frame, and how much of what the sampler
/// (`MUD_LINE_WAITS`) saw as locks and helpers the names cover.
pub fn line_wait_sites(view: &View<'_>) -> Vec<Verdict> {
    let sites: Vec<&EventRec> = view.events_of(EventKind::LineWaitSite).collect();
    let named: Vec<&EventRec> = view.events_of(EventKind::LineWaitNamed).collect();
    if sites.is_empty() && named.is_empty() {
        return Vec::new();
    }
    // (Game frames: only their waits are counted. A recording from before
    // fx-line carries none: the windows' frames then.)
    let frames = match run_frames(view) {
        Some((_, game)) if game > 0 => game,
        _ => frames_of(&named, 0x3fff, 0),
    };
    // place → (kind, waits, µs, longest, spike µs)
    let mut by: HashMap<String, (u64, u64, u64, u64, u64)> = HashMap::new();
    for e in &sites {
        let name = view.string(e.text_id()).unwrap_or("(place not kept)").to_owned();
        let [waits, kind] = unpack_u32x2(e.p[0]);
        let s = by.entry(name).or_default();
        s.0 = kind;
        s.1 += waits;
        s.2 += e.p[1];
        s.3 = s.3.max(e.p[2]);
        s.4 += e.p[3];
    }
    let mut rows: Vec<(String, (u64, u64, u64, u64, u64))> = by.into_iter().collect();
    rows.sort_by(|a, b| b.1.2.cmp(&a.1.2).then(a.0.cmp(&b.0)));
    let sum = |i: usize, half: usize| named.iter().map(|e| unpack_u32x2(e.p[i])[half]).sum::<u64>();
    let ms = |us: u64| us as f64 / 1000.0 / frames as f64;
    let (locks, helpers) = (ms(sum(0, 0)), ms(sum(0, 1)));
    let (s_locks, s_helpers) = (sum(1, 0), sum(1, 1));
    let (s_named_locks, s_named_helpers) = (sum(2, 0), sum(2, 1));
    let cover = |n: u64, all: u64| if all == 0 { String::from("not sampled") } else { format!("{:.0}%", 100.0 * n as f64 / all as f64) };
    let top: Vec<String> = rows
        .iter()
        .take(6)
        .map(|(p, s)| format!("{} {:.2} ms ({} waits, longest {:.1} ms, {})", p, ms(s.2), s.1, s.3 as f64 / 1000.0, if s.0 == 1 { "lock" } else { "helpers" }))
        .collect();
    let worst = rows.first().map_or(0.0, |r| ms(r.1.2));
    let mut v = Verdict::new(
        if worst >= SITE_WARN_MS { Severity::Warning } else { Severity::Info },
        format!(
            "the line's named waits a frame: locks {locks:.2} ms, helpers {helpers:.2} ms; top places: {}",
            if top.is_empty() { "none".into() } else { top.join("; ") }
        ),
    );
    v.what = format!(
        "Over the run's {frames} game frames (not loading, our menu shut; seconds without waits count too): waits of our \
         line's thread at named locks (timed when the lock was taken by another) and for named helpers (the kept threads' \
         jobs by the place that spread them, the heap's views at a list's close, the send stage, the twin's copier), \
         counted only when the line really waited. Of the sampler's lock looks the names covered {}, of its helper looks {}.",
        cover(s_named_locks, s_locks),
        cover(s_named_helpers, s_helpers),
    );
    v.cause = if worst >= SITE_WARN_MS {
        format!("one place holds the line {worst:.2} ms a frame or more")
    } else {
        "the line's waits by place".into()
    };
    if worst >= SITE_WARN_MS {
        v.next.push("look at who holds that place's lock or job meanwhile (MUD_LOCK_HOLDS for the line, submission and steps locks)".into());
    }
    v.confidence = 0.75;
    let all: Vec<&EventRec> = sites.iter().chain(named.iter()).copied().collect();
    span(&mut v, &all);
    v.key = "cpu:line_wait_sites".into();
    vec![v]
}

/// `line_spike_split` (451): from event 561, the line's parts in game
/// frames of 25 ms or more, averaged, and the places waited at most there.
pub fn line_spike_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::LineSpikeSplit).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let n = events.len() as f64;
    let avg = |i: usize, half: usize| events.iter().map(|e| unpack_u32x2(e.p[i])[half]).sum::<u64>() as f64 / 1000.0 / n;
    let avg16 = |k: usize| events.iter().map(|e| unpack_u16x4(e.p[3])[k]).sum::<u64>() as f64 / 10.0 / n;
    let (frame, line) = (avg(0, 0), avg(0, 1));
    let (before, asking, steps, after) = (avg(1, 0), avg(1, 1), avg(2, 0), avg(2, 1));
    let (flush, locks, helpers) = (avg16(0), avg16(1), avg16(2));
    let mut tops: HashMap<&str, (u64, u64)> = HashMap::new();
    for e in &events {
        if let Some(name) = view.string(e.text_id()).filter(|s| !s.is_empty()) {
            let t = tops.entry(name).or_default();
            t.0 += 1;
            t.1 += unpack_u16x4(e.p[3])[3];
        }
    }
    let mut tops: Vec<(&str, (u64, u64))> = tops.into_iter().collect();
    tops.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
    let mut parts = [("the lists' steps", steps), ("the write watch's asking", asking), ("after the steps", after), ("before the clock", before)];
    parts.sort_by(|a, b| b.1.total_cmp(&a.1));
    let line_big = line >= 0.6 * frame;
    let mut v = Verdict::new(
        if line_big { Severity::Warning } else { Severity::Info },
        format!(
            "spike frames (25 ms or more, {} sent): frame {frame:.1} ms, the line {line:.1} ms: {} {:.1}, {} {:.1}, {} {:.1}, {} {:.1}; \
             refresh flushes {flush:.1} ms wall, named lock waits {locks:.2}, helper waits {helpers:.2}",
            events.len(),
            parts[0].0,
            parts[0].1,
            parts[1].0,
            parts[1].1,
            parts[2].0,
            parts[2].1,
            parts[3].0,
            parts[3].1,
        ),
    );
    v.what = format!(
        "The line's work in game frames (not loading, our menu shut) of 25 ms or more, by part, averaged over those sent (8 a \
         second at most). The line runs a few submissions apart from the frame's thread, so one frame's parts can belong in \
         part to its neighbour; the average holds. The places waited at most in them: {}.",
        if tops.is_empty() {
            "none named".to_string()
        } else {
            tops.iter().take(4).map(|(p, (k, t))| format!("{p} ({k} frames, {:.1} ms)", *t as f64 / 10.0)).collect::<Vec<_>>().join("; ")
        }
    );
    v.cause = if line_big {
        format!("the line took {:.0}% of the spike frames: its biggest part is {}", 100.0 * line / frame.max(1e-9), parts[0].0)
    } else {
        "the line's share of the spike frames".into()
    };
    v.confidence = 0.7;
    span(&mut v, &events);
    v.key = "cpu:line_spike_split".into();
    vec![v]
}

/// `card_cache_threads` (452): from event 563, which threads pay for the
/// card cache's looks, and what its returns' first fills cost.
pub fn card_cache_threads(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardCacheThreads).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // (The run's frames, seconds without looks too; a recording from before
    // fx-line: the frames of the seconds with looks.)
    let frames = run_frames(view).map_or_else(|| frames_of(&events, 0x3fff, 0), |(all, _)| all.max(1));
    let secs = events.len() as f64;
    let s16 = |w: usize, k: usize| events.iter().map(|e| unpack_u16x4(e.p[w])[k]).sum::<u64>();
    let s32 = |w: usize, k: usize| events.iter().map(|e| unpack_u32x2(e.p[w])[k]).sum::<u64>();
    let ms_f = |tens: u64| tens as f64 * 10.0 / 1000.0 / frames as f64;
    let (line, kept, other, fills) = (ms_f(s16(0, 0)), ms_f(s16(0, 1)), ms_f(s16(0, 2)), s16(0, 3) as f64 * 10.0 / 1000.0);
    let (c_line, c_kept, c_other, returns) = (s16(1, 0), s16(1, 1), s16(1, 2), s16(1, 3));
    let (kib_line, kib_else) = (s32(2, 0), s32(2, 1));
    let (ret_kib, ret_line) = (s32(3, 0), s32(3, 1));
    let warn = line >= LOOKS_LINE_WARN_MS;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "card cache looks a frame: on the line {line:.2} ms ({c_line} looks), kept threads {kept:.2} ({c_kept}), others {other:.2} \
             ({c_other}); returns {returns} ({:.0} MB), their first fills {fills:.1} ms in all ({ret_line} on the line)",
            ret_kib as f64 / 1024.0,
        ),
    );
    v.what = format!(
        "Over the run's {frames} frames ({secs:.0} seconds with looks): the looks read {:.0} MB on the line and {:.0} MB elsewhere for \
         their digests. A return is a new copy first filled with the levels a copy the store dropped held: its first fill \
         (read, digest, detile; not its waits) is timed; its upload is not.",
        kib_line as f64 / 1024.0,
        kib_else as f64 / 1024.0,
    );
    v.cause = if warn { "the card cache's looks run on the line's thread".into() } else { "the card cache's looks by thread".into() };
    if warn {
        v.next.push("A/B MUD_CACHE_PROBE (a small digest before the whole read): the looks' ms should fall at the same hits".into());
    }
    v.confidence = 0.8;
    span(&mut v, &events);
    v.key = "stream:card_cache_threads".into();
    vec![v]
}

/// `card_cache_probe` (453): from event 564, what `MUD_CACHE_PROBE`'s
/// probes read and spared.
pub fn card_cache_probe(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::CardCacheProbe).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let s32 = |w: usize, k: usize| events.iter().map(|e| unpack_u32x2(e.p[w])[k]).sum::<u64>();
    let (probes, ruled) = (s32(0, 0), s32(0, 1));
    let read: u64 = events.iter().map(|e| e.p[1]).sum();
    let spared: u64 = events.iter().map(|e| e.p[2]).sum();
    let (us, full) = (s32(3, 0), s32(3, 1));
    let on = events.iter().any(|e| e.aux & AUX_SWITCH != 0);
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let weak = probes >= 100 && ruled * 2 < probes;
    let mut v = Verdict::new(
        if weak { Severity::Warning } else { Severity::Info },
        format!(
            "card cache probes (MUD_CACHE_PROBE {}): {probes} made, {ruled} kept copies ruled out; {:.1} MB read for them, {:.0} MB of \
             whole reads spared; {:.1} ms; {full} whole digests still made",
            if on { "on" } else { "off" },
            mb(read),
            mb(spared),
            us as f64 / 1000.0,
        ),
    );
    v.what = "Before reading a kept copy's levels whole for their digest, a digest of the first bytes (the smaller levels) is \
              compared with the one the copy's fill had: other bytes there rule it out. A hit still takes the whole digest, so \
              the copies taken back are the same."
        .into();
    v.cause = if weak { "the probes rule out fewer than half the copies they look at".into() } else { "the probes' work".into() };
    v.confidence = 0.8;
    span(&mut v, &events);
    v.key = "stream:card_cache_probe".into();
    vec![v]
}

/// `refresh_split` (454): from event 565, texture refreshes by phase
/// (read, digest, detile, the rest), by thread and memory.
pub fn refresh_split(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::RefreshSplit).collect();
    if events.is_empty() {
        return Vec::new();
    }
    // (class, arena) → refreshes, wall, read, hash, detile (µs), frames.
    let mut by: [[u64; 6]; 6] = [[0; 6]; 6];
    for e in &events {
        let class = usize::from(e.aux & 3).min(2);
        let arena = usize::from(e.aux >> 2 & 1);
        let [n, wall] = unpack_u32x2(e.p[0]);
        let r = &mut by[class * 2 + arena];
        r[0] += n;
        r[1] += wall;
        r[2] += e.p[1];
        r[3] += e.p[2];
        r[4] += e.p[3];
        r[5] += u64::from(e.aux >> 3 & 0x7ff);
    }
    // Frames: the most any one group counted (each group's events carry the window's frames).
    // (Lane fx-line: the run's frames when event 562 tells them, seconds without refreshes too.)
    let frames = run_frames(view)
        .map_or_else(|| events.iter().map(|e| (e.us / 1_000_000, u64::from(e.aux >> 3 & 0x7ff))).collect::<HashMap<_, _>>().values().sum::<u64>(), |(all, _)| all)
        .max(1);
    let ms = |us: u64| us as f64 / 1000.0 / frames as f64;
    let names = ["the line", "the kept threads", "other threads"];
    let mut parts = Vec::new();
    let mut line_wall = 0.0;
    for (i, r) in by.iter().enumerate() {
        if r[0] == 0 {
            continue;
        }
        let (class, arena) = (i / 2, i % 2);
        if class == 0 {
            line_wall += ms(r[1]);
        }
        let rest = r[1].saturating_sub(r[2] + r[3] + r[4]);
        parts.push(format!(
            "{} ({}): {:.1} a frame, {:.2} ms: read {:.2}, digests {:.2}, detile {:.2}, the rest {:.2}",
            names[class],
            if arena == 1 { "arena" } else { "other memory" },
            r[0] as f64 / frames as f64,
            ms(r[1]),
            ms(r[2]),
            ms(r[3]),
            ms(r[4]),
            ms(rest),
        ));
    }
    let mut v = Verdict::new(Severity::Info, format!("texture refreshes a frame by thread and phase: {}", parts.join("; ")));
    v.what = format!(
        "Over the run's {frames} frames: each refresh that read title memory, its wall time split into reading title memory, its digests, \
         detiling (with the digests taken beside it) and the rest (waits for the texture's lock, the write watch, title \
         memory held still). On the line's own thread {line_wall:.2} ms a frame; the kept threads' share is what the line's \
         refresh flushes wait for."
    );
    v.cause = "where the refreshes' time goes, to choose between keeping textures on the card, mip handles and a faster detile".into();
    v.confidence = 0.8;
    span(&mut v, &events);
    v.key = "cpu:refresh_split".into();
    vec![v]
}

/// Pearson's r of two series (0 with fewer than three points or no spread).
pub(crate) fn pearson(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len().min(y.len());
    if n < 3 {
        return 0.0;
    }
    let (mx, my) = (x[..n].iter().sum::<f64>() / n as f64, y[..n].iter().sum::<f64>() / n as f64);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (dx, dy) = (x[i] - mx, y[i] - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx <= 0.0 || syy <= 0.0 { 0.0 } else { sxy / (sxx * syy).sqrt() }
}

/// The shadow caps' weights (the GPU crate's `joinjob::SHADOW`).
pub const SHADOW_CAPS: [u64; 3] = [512, 1024, 2048];
/// Fewer long joined jobs than this tell nothing.
pub const JOIN_JOBS_LEAST: usize = 8;

/// `join_job_long` (455): from event 566, whether our line's joined jobs
/// of 8 ms or more are long by what they hold (their weight, the
/// processor's work), which a cap on what a job takes along would cut, or
/// while the line is off the processor, which it would not.
pub fn join_job_long(view: &View<'_>) -> Vec<Verdict> {
    use crate::schema::{Col, flags};
    let events: Vec<&EventRec> = view.events_of(EventKind::JoinJobLong).collect();
    if events.is_empty() {
        return Vec::new();
    }
    let n = events.len();
    let col = |f: &dyn Fn(&EventRec) -> f64| events.iter().map(|e| f(e)).collect::<Vec<f64>>();
    let wall = col(&|e| unpack_u32x2(e.p[0])[0] as f64 / 1000.0);
    let cpu = col(&|e| {
        let [w, c] = unpack_u32x2(e.p[0]);
        c.min(w) as f64 / 1000.0
    });
    let off: Vec<f64> = wall.iter().zip(&cpu).map(|(w, c)| w - c).collect();
    let weight = col(&|e| unpack_u32x2(e.p[2])[0] as f64);
    let asking = col(&|e| unpack_u16x4(e.p[3])[0] as f64 / 100.0);
    let steps = col(&|e| unpack_u16x4(e.p[3])[1] as f64 / 100.0);
    let waits = col(&|e| unpack_u16x4(e.p[3])[2] as f64 / 100.0);
    let parts = col(&|e| unpack_u16x4(e.p[1])[0] as f64);
    let depth = col(&|e| unpack_u16x4(e.p[1])[2] as f64);
    // The jobs noted at a game frame of 25 ms or more (the frame it was
    // noted in, or the one being made then).
    let long: std::collections::HashSet<u64> = view
        .frames
        .iter()
        .filter(|f| f.get(Col::FrameUs) >= 25_000 && f.get(Col::Flags) & (flags::LOADING | flags::OUR_MENU) == 0)
        .map(|f| f.get(Col::Frame))
        .collect();
    let at_long: Vec<usize> =
        (0..n).filter(|&i| long.contains(&u64::from(events[i].frame)) || long.contains(&(u64::from(events[i].frame) + 1))).collect();
    let all: Vec<usize> = (0..n).collect();
    let mean = |v: &[f64], of: &[usize]| if of.is_empty() { 0.0 } else { of.iter().map(|&i| v[i]).sum::<f64>() / of.len() as f64 };
    let share = |k: usize, of: &[usize]| {
        if of.is_empty() { 0.0 } else { 100.0 * of.iter().filter(|&&i| unpack_u32x2(events[i].p[2])[1] >> k & 1 == 1).count() as f64 / of.len() as f64 }
    };
    let (r_weight, r_cpu, r_off) = (pearson(&wall, &weight), pearson(&wall, &cpu), pearson(&wall, &off));
    // (The jobs at long frames decide, when there are some.)
    let base: &[usize] = if at_long.len() >= 3 { &at_long } else { &all };
    let cpu_share = 100.0 * mean(&cpu, base) / mean(&wall, base).max(1e-9);
    let enough = n >= JOIN_JOBS_LEAST;
    let cap_helps = enough && r_weight >= 0.5 && cpu_share >= 60.0;
    let says = if !enough {
        format!("too few to tell (fewer than {JOIN_JOBS_LEAST})")
    } else if cap_helps {
        "a cap would cut the work that makes these jobs long".to_string()
    } else if cpu_share < 60.0 {
        "these jobs are long while the line is off the processor: a cap cuts the wrong part".to_string()
    } else {
        "these jobs are not long by their weight: a cap cuts the wrong part".to_string()
    };
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "{n} joined jobs of 8 ms or more: {:.1} ms each, {:.1} on the processor, {:.1} off it; weight {:.0} in {:.1} parts; their \
             time goes with their weight r {r_weight:.2}, with the processor's work r {r_cpu:.2}, with the time off it r {r_off:.2}; \
             {says}",
            mean(&wall, &all),
            mean(&cpu, &all),
            mean(&off, &all),
            mean(&weight, &all),
            mean(&parts, &all),
        ),
    );
    v.what = format!(
        "A joined job: parts of the title's submissions our line prepares and sends as one. Of those of 8 ms or more (8 a second \
         at most are sent): the write watch's asking {:.1} ms each (r {:.2} with the job's time), the lists' steps {:.1} (r {:.2}), \
         the line's named waits {:.2} (r {:.2}); {:.1} submissions of ours on the card at their start. A cap at weight {} / {} / {} \
         would have cut {:.0}% / {:.0}% / {:.0}% of them before a later part (a shadow: nothing was refused). {} of them were at \
         game frames of 25 ms or more: weight {:.0}, {:.1} ms off the processor of {:.1}, a cap would have cut {:.0}% / {:.0}% / \
         {:.0}%. The weight is whole (steps' copies and their bytes in 64 KiB), not cut short. A standing run only shows that \
         the event comes: the question (does a cap remove hitches) is read on a drive in the city.",
        mean(&asking, &all),
        pearson(&wall, &asking),
        mean(&steps, &all),
        pearson(&wall, &steps),
        mean(&waits, &all),
        pearson(&wall, &waits),
        mean(&depth, &all),
        SHADOW_CAPS[0],
        SHADOW_CAPS[1],
        SHADOW_CAPS[2],
        share(0, &all),
        share(1, &all),
        share(2, &all),
        at_long.len(),
        mean(&weight, &at_long),
        mean(&off, &at_long),
        mean(&wall, &at_long),
        share(0, &at_long),
        share(1, &at_long),
        share(2, &at_long),
    );
    v.cause = if cap_helps {
        format!("the jobs' time follows their weight (r {r_weight:.2}) and {cpu_share:.0}% of it is the processor's work")
    } else if !enough {
        "long joined jobs, too few for a rule".into()
    } else {
        format!("the jobs' time follows their weight with r {r_weight:.2} only, and {cpu_share:.0}% of it is the processor's work")
    };
    if cap_helps {
        v.next.push("the joined-job weight cap (off by default) may be built and tried: one drive in the city, A/B".into());
    } else if enough {
        v.next.push("no cap on joined jobs: look at where the line stands off the processor (line_wait_sites, MUD_LINE_WAITS=1)".into());
    }
    v.confidence = if enough { 0.7 } else { 0.3 };
    span(&mut v, &events);
    v.key = "cpu:join_job_long".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id, us: id * 1_000_000, frame: (id * 40) as u32, kind: kind as u16, aux, p, ..Default::default() }
    }

    fn view(e: &[EventRec]) -> View<'_> {
        View { frames: &[], events: e, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn wait_sites_rank_places_and_tell_the_sampler_cover() {
        assert!(line_wait_sites(&view(&[])).is_empty());
        let e = [
            ev(1, EventKind::LineWaitSite, 40, [pack_u32x2(30, 1), 20_000, 3_000, 5_000]),
            ev(2, EventKind::LineWaitNamed, 40, [pack_u32x2(20_000, 8_000), pack_u32x2(40_000, 10_000), pack_u32x2(20_000, 8_000), pack_u16x4(5, 5, 40, 1)]),
        ];
        let v = line_wait_sites(&view(&e));
        assert_eq!(v.len(), 1);
        // 20 ms over 40 frames: 0.5 ms a frame, over the line.
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("locks 0.50 ms, helpers 0.20 ms"), "{}", v[0].title);
        assert!(v[0].title.contains("(place not kept) 0.50 ms (30 waits, longest 3.0 ms, lock)"), "{}", v[0].title);
        assert!(v[0].what.contains("lock looks the names covered 50%, of its helper looks 80%"), "{}", v[0].what);
        let small = [ev(1, EventKind::LineWaitSite, 40, [pack_u32x2(3, 2), 2_000, 900, 0]), ev(2, EventKind::LineWaitNamed, 40, [pack_u32x2(0, 2_000), 0, 0, 0])];
        let v = line_wait_sites(&view(&small));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("not sampled"), "{}", v[0].what);
    }

    /// A second of 40 frames with nothing to tell (event 562 goes all the same).
    fn quiet(id: u64, game: u64) -> EventRec {
        ev(id, EventKind::LineWaitNamed, 40, [0, 0, 0, pack_u16x4(0, 0, game, 1)])
    }

    #[test]
    fn a_frame_is_one_of_the_whole_run_not_of_the_busy_seconds() {
        // One burst second (20 ms waited in 40 game frames) in a run of ten:
        // 0.05 ms a frame, not 0.5, and no warning.
        let mut e = vec![
            ev(1, EventKind::LineWaitSite, 40, [pack_u32x2(30, 1), 20_000, 3_000, 0]),
            ev(2, EventKind::LineWaitNamed, 40, [pack_u32x2(20_000, 0), 0, 0, pack_u16x4(0, 0, 40, 1)]),
        ];
        e.extend((3..12).map(|id| quiet(id, 40)));
        let v = line_wait_sites(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("locks 0.05 ms") && v[0].title.contains("(place not kept) 0.05 ms (30 waits"), "{}", v[0].title);
        assert!(v[0].what.contains("Over the run's 400 game frames"), "{}", v[0].what);
        // Seconds of loading or with our menu open (no game frames) do not thin the waits.
        let mut e = e[..2].to_vec();
        e.extend((3..12).map(|id| quiet(id, 0)));
        assert!(line_wait_sites(&view(&e))[0].title.contains("locks 0.50 ms"));
        // The card cache's looks and the refreshes: over the run's frames.
        let mut e = vec![ev(1, EventKind::CardCacheThreads, 40, [pack_u16x4(2_000, 0, 0, 0), pack_u16x4(500, 0, 0, 0), 0, 0])];
        e.extend((2..11).map(|id| quiet(id, 40)));
        e.push(ev(11, EventKind::RefreshSplit, 40 << 3, [pack_u32x2(80, 40_000), 10_000, 8_000, 16_000]));
        e.push(quiet(11, 40));
        let v = card_cache_threads(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("on the line 0.05 ms (500 looks)"), "{}", v[0].title);
        let v = refresh_split(&view(&e));
        assert!(v[0].title.contains("the line (other memory): 0.2 a frame, 0.10 ms"), "{}", v[0].title);
    }

    fn job(id: u64, wall: u64, cpu: u64, weight: u64, mask: u64) -> EventRec {
        ev(id, EventKind::JoinJobLong, 0, [pack_u32x2(wall, cpu), pack_u16x4(4, 90, 3, 1), pack_u32x2(weight, mask), pack_u16x4(200, 500, 30, 0)])
    }

    #[test]
    fn join_job_long_says_off_cpu() {
        assert!(join_job_long(&view(&[])).is_empty());
        // 20 ms jobs with 5 ms on the processor, their weight unrelated to their time.
        let e: Vec<EventRec> = (1..=10).map(|i| job(i, 18_000 + 400 * (i % 5), 5_000, [900, 300, 1_500, 600, 1_200][(i as usize * 3) % 5], i % 2)).collect();
        let v = join_job_long(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.starts_with("10 joined jobs of 8 ms or more:"), "{}", v[0].title);
        assert!(v[0].title.ends_with("these jobs are long while the line is off the processor: a cap cuts the wrong part"), "{}", v[0].title);
        assert!(v[0].what.contains("would have cut 50% / 0% / 0% of them"), "{}", v[0].what);
        assert!(v[0].next[0].starts_with("no cap on joined jobs"));
        // Too few: no rule.
        let v = join_job_long(&view(&e[..3]));
        assert!(v[0].title.ends_with("too few to tell (fewer than 8)"), "{}", v[0].title);
    }

    #[test]
    fn join_job_long_says_cap_helps() {
        // Time in step with weight, nine tenths of it on the processor.
        let e: Vec<EventRec> = (1..=10).map(|i| job(i, 8_000 + 2_000 * i, (8_000 + 2_000 * i) * 9 / 10, 400 * i, 7)).collect();
        let v = join_job_long(&view(&e));
        assert!(v[0].title.ends_with("a cap would cut the work that makes these jobs long"), "{}", v[0].title);
        assert!(v[0].title.contains("with their weight r 1.00"), "{}", v[0].title);
        assert!(v[0].what.contains("would have cut 100% / 100% / 100% of them"), "{}", v[0].what);
        // In step with weight but off the processor: no.
        let e: Vec<EventRec> = (1..=10).map(|i| job(i, 8_000 + 2_000 * i, 3_000, 400 * i, 7)).collect();
        assert!(join_job_long(&view(&e))[0].title.ends_with("a cap cuts the wrong part"));
    }

    #[test]
    fn shadow_shares_at_long_game_frames() {
        use crate::schema::{Col, FrameRec, flags};
        let frame = |n: u64, ms: u64, bits: u64| {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::FrameUs, ms * 1000);
            f.set(Col::Flags, bits);
            f
        };
        // Events' frames are id * 40: jobs 1-3 at long game frames, job 4 at a long frame with our menu open.
        let frames = [frame(40, 30, 0), frame(80, 28, 0), frame(121, 40, 0), frame(160, 50, flags::OUR_MENU), frame(200, 12, 0)];
        let e: Vec<EventRec> = (1..=10).map(|i| job(i, 20_000, 6_000, 700, u64::from(i <= 2))).collect();
        let v = join_job_long(&View { frames: &frames, events: &e, history: &[], source: Source::None, online: false });
        assert!(v[0].what.contains("3 of them were at game frames of 25 ms or more: weight 700, 14.0 ms off the processor of 20.0, a cap would have cut 67% / 0% / 0%"), "{}", v[0].what);
        assert_eq!(pearson(&[1.0, 2.0, 3.0], &[2.0, 4.0, 6.0]), 1.0);
        assert_eq!(pearson(&[1.0, 2.0], &[2.0, 4.0]), 0.0);
        assert_eq!(pearson(&[1.0, 1.0, 1.0], &[2.0, 4.0, 6.0]), 0.0);
    }

    #[test]
    fn spike_frames_split_the_line() {
        assert!(line_spike_split(&view(&[])).is_empty());
        let one = |id| ev(id, EventKind::LineSpikeSplit, 0, [pack_u32x2(30_000, 20_000), pack_u32x2(1_000, 4_000), pack_u32x2(9_000, 3_000), pack_u16x4(50, 12, 8, 10)]);
        let v = line_spike_split(&view(&[one(1), one(2)]));
        assert_eq!(v[0].severity, Severity::Warning, "the line 20 of 30 ms");
        assert!(v[0].title.contains("frame 30.0 ms, the line 20.0 ms: the lists' steps 9.0, the write watch's asking 4.0"), "{}", v[0].title);
        assert!(v[0].title.contains("refresh flushes 5.0 ms wall, named lock waits 1.20, helper waits 0.80"), "{}", v[0].title);
        let light = [ev(1, EventKind::LineSpikeSplit, 0, [pack_u32x2(40_000, 10_000), 0, pack_u32x2(5_000, 0), 0])];
        assert_eq!(line_spike_split(&view(&light))[0].severity, Severity::Info);
    }

    #[test]
    fn card_cache_threads_name_the_line_share() {
        assert!(card_cache_threads(&view(&[])).is_empty());
        // 40 frames: 2,000 x 10 µs = 20 ms on the line, 0.5 ms a frame.
        let e = [ev(1, EventKind::CardCacheThreads, 40, [pack_u16x4(2_000, 4_000, 1_000, 300), pack_u16x4(500, 900, 200, 7), pack_u32x2(10 << 10, 30 << 10), pack_u32x2(14 << 10, 2)])];
        let v = card_cache_threads(&view(&e));
        assert_eq!(v[0].severity, Severity::Warning);
        assert!(v[0].title.contains("on the line 0.50 ms (500 looks), kept threads 1.00 (900), others 0.25 (200)"), "{}", v[0].title);
        assert!(v[0].title.contains("returns 7 (14 MB), their first fills 3.0 ms in all (2 on the line)"), "{}", v[0].title);
        let off_line = [ev(1, EventKind::CardCacheThreads, 40, [pack_u16x4(0, 4_000, 0, 0), 0, 0, 0])];
        assert_eq!(card_cache_threads(&view(&off_line))[0].severity, Severity::Info);
    }

    #[test]
    fn probes_say_what_they_spared() {
        assert!(card_cache_probe(&view(&[])).is_empty());
        let e = [ev(1, EventKind::CardCacheProbe, 40 | AUX_SWITCH, [pack_u32x2(1_000, 920), 4 << 20, 300 << 20, pack_u32x2(2_500, 80)])];
        let v = card_cache_probe(&view(&e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("(MUD_CACHE_PROBE on): 1000 made, 920 kept copies ruled out; 4.0 MB read"), "{}", v[0].title);
        assert!(v[0].title.contains("300 MB of whole reads spared; 2.5 ms; 80 whole digests"), "{}", v[0].title);
        let weak = [ev(1, EventKind::CardCacheProbe, 40, [pack_u32x2(1_000, 100), 0, 0, 0])];
        assert_eq!(card_cache_probe(&view(&weak))[0].severity, Severity::Warning);
    }

    #[test]
    fn refreshes_split_by_thread_and_phase() {
        assert!(refresh_split(&view(&[])).is_empty());
        // Line, arena, 40 frames; kept threads, other memory, same second.
        let e = [
            ev(1, EventKind::RefreshSplit, 4 | (40 << 3), [pack_u32x2(80, 40_000), 10_000, 8_000, 16_000]),
            ev(1, EventKind::RefreshSplit, 1 | (40 << 3), [pack_u32x2(40, 20_000), 4_000, 4_000, 8_000]),
        ];
        let v = refresh_split(&view(&e));
        assert!(
            v[0].title.contains("the line (arena): 2.0 a frame, 1.00 ms: read 0.25, digests 0.20, detile 0.40, the rest 0.15"),
            "{}",
            v[0].title
        );
        assert!(v[0].title.contains("the kept threads (other memory): 1.0 a frame, 0.50 ms"), "{}", v[0].title);
        assert!(v[0].what.contains("On the line's own thread 1.00 ms a frame"), "{}", v[0].what);
    }
}
