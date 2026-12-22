//! Lane s3-stream (2026-12-21): the game's streaming bursts and the lows.
//!
//! From about minute 3 of each city drive the game's storage requests
//! double (3,000 → 6,000-7,000 a second) and our per-streamed costs with
//! them. Put side by side over the five city drives of 2026-12-21
//! (47,518 city frames): seconds at 1,500-3,000 storage requests had 0.2 %
//! of their frames in the drives' worst 1 %, 4,500-6,000 0.75 %, 6,000-8,000
//! 1.1 %, over 8,000 2.9 %; frames with 240 or more requests had the gap
//! over the card's time at 9.8 ms against 3.7 (40-80), our line's work
//! 22.2 ms against 16.9, the refreshes' threads 18.2 ms against 7.1, the
//! card 24.7 against 21.7, the title's threads 232 ms on the processor
//! against 170.
//!
//! - `stream_bursts` (372): city frames by their second's storage requests,
//!   each band's 1 % low, hitches and the parts that grew (gap, our line,
//!   the card). Warning when the busiest band's 1 % low is under 80 % of
//!   the calm band's.
//! - `inflate_cache` (370, event 480): the decoded-reads cache, what a
//!   larger one would have served (`MUD_INFLATE_CACHE_BIG`).
//! - `card_cache_looks` (371, event 481): what the card cache's looks at
//!   its kept copies cost the threads making copies.

use super::{Severity, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, FrameRec};
use std::collections::HashMap;

/// City frames (like the late-growth detector's lower bound).
pub const CITY_DRAWS: u64 = 6_000;
/// The bands' lower bounds (storage requests a second).
pub const BANDS: [u64; 5] = [0, 1_500, 3_000, 4_500, 6_000];
/// A hitch here: a frame of 50 ms or more.
pub const HITCH_US: u64 = 50_000;
/// Frames the calm side needs, and the busy side.
pub const CALM_LEAST: usize = 300;
pub const BUSY_LEAST: usize = 100;

/// One band's measures.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Band {
    pub frames: usize,
    pub frame_us: u64,
    pub hitches: usize,
    /// The 1 % low (fps) and the average (fps).
    pub low1: f64,
    pub avg: f64,
    /// Means (µs): the gap over the card's time, our line's work, the card.
    pub gap: f64,
    pub line: f64,
    pub card: f64,
}

/// The measures of `frames` (frame times and their parts, µs). Pure.
pub fn band_of(frames: &[&FrameRec]) -> Band {
    let mut b = Band { frames: frames.len(), ..Band::default() };
    if frames.is_empty() {
        return b;
    }
    let mut times: Vec<u64> = frames.iter().map(|f| f.get(Col::FrameUs)).collect();
    times.sort_unstable();
    b.frame_us = times.iter().sum();
    b.hitches = times.iter().filter(|&&t| t >= HITCH_US).count();
    let worst = &times[times.len() * 99 / 100..];
    let worst_us: u64 = worst.iter().sum();
    b.low1 = if worst_us > 0 { worst.len() as f64 * 1e6 / worst_us as f64 } else { 0.0 };
    b.avg = if b.frame_us > 0 { b.frames as f64 * 1e6 / b.frame_us as f64 } else { 0.0 };
    let n = b.frames as f64;
    let mean = |f: &dyn Fn(&FrameRec) -> u64| frames.iter().map(|r| f(r) as f64).sum::<f64>() / n;
    b.gap = mean(&|f| f.get(Col::FrameUs).saturating_sub(f.get(Col::CardUs)));
    b.line = mean(&|f| f.get(Col::LineWorkUs));
    b.card = mean(&|f| f.get(Col::CardUs));
    b
}

/// The band index of `rate` storage requests a second ([`BANDS`]). Pure.
pub fn band_index(rate: u64) -> usize {
    BANDS.iter().rposition(|&low| rate >= low).unwrap_or(0)
}

/// The city frames split by their second's storage requests: the bands
/// ([`BANDS`]), the calm side (1,500-4,500) and the busy side (6,000 and
/// over; 4,500 and over when that has too few frames).
pub fn split(frames: &[FrameRec]) -> (Vec<Vec<&FrameRec>>, Vec<&FrameRec>, Vec<&FrameRec>, u64) {
    let mut per_second: HashMap<u64, u64> = HashMap::new();
    for f in frames {
        *per_second.entry(f.get(Col::TimeUs) / 1_000_000).or_default() += f.get(Col::DsServed);
    }
    let mut bands: Vec<Vec<&FrameRec>> = vec![Vec::new(); BANDS.len()];
    for f in frames.iter().filter(|f| f.get(Col::Draws) >= CITY_DRAWS && f.get(Col::FrameUs) > 0) {
        let rate = per_second.get(&(f.get(Col::TimeUs) / 1_000_000)).copied().unwrap_or(0);
        bands[band_index(rate)].push(f);
    }
    let calm: Vec<&FrameRec> = bands[1].iter().chain(&bands[2]).copied().collect();
    let (busy, from) = if bands[4].len() >= BUSY_LEAST {
        (bands[4].clone(), BANDS[4])
    } else {
        (bands[3].iter().chain(&bands[4]).copied().collect(), BANDS[3])
    };
    (bands, calm, busy, from)
}

/// One verdict when both sides have enough city frames.
pub fn stream_bursts(view: &View<'_>) -> Vec<Verdict> {
    let (bands, calm, busy, from) = split(view.frames);
    if calm.len() < CALM_LEAST || busy.len() < BUSY_LEAST {
        return Vec::new();
    }
    let (c, b) = (band_of(&calm), band_of(&busy));
    let ms = |us: f64| us / 1e3;
    let pct = |band: &Band| 100.0 * band.hitches as f64 / band.frames.max(1) as f64;
    let warn = c.low1 > 0.0 && b.low1 < c.low1 * 0.8;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "streaming bursts: at {from}+ storage requests a second the 1% low {:.1} fps, hitches {:.2} % of frames, against \
             {:.1} fps and {:.2} % at 1500-4500; the gap {:+.1} ms, our line {:+.1}, the card {:+.1}",
            b.low1,
            pct(&b),
            c.low1,
            pct(&c),
            ms(b.gap - c.gap),
            ms(b.line - c.line),
            ms(b.card - c.card)
        ),
    );
    let rows: Vec<String> = bands
        .iter()
        .zip(BANDS)
        .filter(|(f, _)| !f.is_empty())
        .map(|(f, low)| {
            let x = band_of(f);
            format!(
                "{low}+: {} frames, {:.1} fps, 1% low {:.1}, hitches {:.2} %, gap {:.1} ms, our line {:.1}, card {:.1}",
                x.frames,
                x.avg,
                x.low1,
                pct(&x),
                ms(x.gap),
                ms(x.line),
                ms(x.card)
            )
        })
        .collect();
    v.what = format!(
        "City frames ({CITY_DRAWS}+ draws) by the game's storage requests in their second: {}. (Under 1500 a second the \
         frames that stall the game stop its requests too: that band holds stalls of every cause.)",
        rows.join("; ")
    );
    let grew = [("the gap over the card's time", b.gap - c.gap), ("our line's work", b.line - c.line), ("the card", b.card - c.card)];
    let most = grew.iter().copied().fold(("nothing", 0.0), |a, x| if x.1 > a.1 { x } else { a });
    v.cause = format!(
        "the game's streaming: per streamed piece our refreshes (windows, textures), the write watch's asking and the \
         pager's commits grow with it, and the title's own threads use more of the processor; the most grown here: {} \
         ({:+.1} ms)",
        most.0,
        ms(most.1)
    );
    v.confidence = 0.6;
    let (first, last) = (busy.first().map_or(0, |f| f.get(Col::Frame)), busy.last().map_or(0, |f| f.get(Col::Frame)));
    v.frames = (first, last);
    v.next.push(
        "MUD_INFLATE_CACHE_BIG=1 (the game's compressed reads decoded once, kept while the PC has room); the inflate_cache \
         verdict says what a larger cache would have served"
            .into(),
    );
    v.next.push("the card_cache_looks verdict: what the card cache's looks cost per new copy".into());
    v.key = "stream:bursts".into();
    vec![v]
}

/// The worker time a larger cache would have saved from which, over the
/// session, [`inflate_cache`] warns (ms), with the switch off.
pub const GHOST_WARN_MS: u64 = 10_000;

/// One verdict over the session's events 480.
pub fn inflate_cache(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::InflateCache).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    // [hits, misses, ghosts, not kept, MB served, saved ms, ghost ms] by phase (off, on).
    let mut sum = [[0u64; 7]; 2];
    let mut shut = 0usize;
    let mut held = 0u64;
    for e in &events {
        let s = &mut sum[usize::from(e.aux & 1 != 0)];
        let [[hits, misses], [ghosts, not_kept], [served, held_now], [saved, ghost_ms]] = e.p.map(unpack_u32x2);
        for (t, x) in s.iter_mut().zip([hits, misses, ghosts, not_kept, served, saved, ghost_ms]) {
            *t += x;
        }
        shut += usize::from(e.aux & 2 != 0);
        held = held_now;
    }
    let all: [u64; 7] = std::array::from_fn(|i| sum[0][i] + sum[1][i]);
    let [hits, misses, ghosts, not_kept, served, saved, ghost_ms] = all;
    let rate = |s: &[u64; 7]| 100.0 * s[0] as f64 / (s[0] + s[1]).max(1) as f64;
    let big_seen = sum[1][0] + sum[1][1] > 0;
    let warn = !big_seen && ghost_ms >= GHOST_WARN_MS && ghosts * 4 >= misses;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "decoded reads cache: {hits} of {} reads served ({:.0} %, {:.1} s of decode saved); a larger cache would have \
             served {ghosts} more ({:.1} s); nothing new kept in {shut} of {} ten-second spans",
            hits + misses,
            rate(&all),
            saved as f64 / 1e3,
            ghost_ms as f64 / 1e3,
            events.len()
        ),
    );
    v.what = format!(
        "The game's plain zlib reads (4 KiB to 4 MiB) kept decoded in RAM: {served} MB served, {held} MB held at the end, \
         {not_kept} misses not kept for the RAM aim or the PC's room. With MUD_INFLATE_CACHE_BIG off: {:.0} % served, a \
         larger cache {} more; on: {:.0} % served, a larger one still {} more{}.",
        rate(&sum[0]),
        sum[0][2],
        rate(&sum[1]),
        sum[1][2],
        if big_seen { "" } else { " (never on)" }
    );
    v.cause = if warn {
        "the cache is full or held shut by the RAM aim while the game asks again for reads it let go: each such miss is a \
         file read and an inflate again on a DirectStorage worker"
            .into()
    } else {
        "the cache serves what it can hold".into()
    };
    v.confidence = 0.7;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    if !big_seen {
        v.next.push("MUD_INFLATE_CACHE_BIG=1 (or MUD_AB=45,MUD_INFLATE_CACHE_BIG): up to 4 GB, kept by the PC's room".into());
    }
    v.key = "stream:inflate_cache".into();
    vec![v]
}

/// The looks' time a second (ms) from which [`card_cache_looks`] warns.
pub const LOOKS_WARN_MS: f64 = 20.0;

/// One verdict over the session's events 481.
pub fn card_cache_looks(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<_> = view.events_of(EventKind::CardCacheLooks).collect();
    let (Some(first), Some(last)) = (events.first(), events.last()) else { return Vec::new() };
    let mut s = [0u64; 6];
    let mut worst_ns = 0u64;
    for e in &events {
        let [looks, found] = unpack_u32x2(e.p[0]);
        let [digests, other] = unpack_u32x2(e.p[3]);
        for (t, x) in s.iter_mut().zip([looks, found, e.p[1], e.p[2], digests, other]) {
            *t += x;
        }
        worst_ns = worst_ns.max(e.p[2]);
    }
    let [looks, found, bytes, ns, digests, other] = s;
    let secs = events.len() as f64;
    let ms_a_s = ns as f64 / 1e6 / secs;
    let warn = ms_a_s >= LOOKS_WARN_MS;
    let mut v = Verdict::new(
        if warn { Severity::Warning } else { Severity::Info },
        format!(
            "card cache looks: {:.0} new copies a second looked at its kept copies, {:.0} MB a second of title memory read \
             for digests, {ms_a_s:.1} ms a second (the busiest {:.1}); {:.1} % took a copy back",
            looks as f64 / secs,
            (bytes >> 20) as f64 / secs,
            worst_ns as f64 / 1e6,
            100.0 * found as f64 / looks.max(1) as f64
        ),
    );
    v.what = format!(
        "In {} seconds with looks: {looks} looks, {digests} digests of {} MB of title memory, {other} kept copies held other \
         bytes, {found} taken back (no detile, no upload).",
        events.len(),
        bytes >> 20
    );
    v.cause = "each new copy of a placed texture in the arena whose description has kept copies reads and digests its \
               levels once for each first level a kept fill has; the digest decides, so the look is exact"
        .into();
    v.confidence = 0.8;
    v.frames = (u64::from(first.frame), u64::from(last.frame));
    v.us = (first.us, last.us);
    if warn {
        v.next.push(
            "a probe before the digest (the first 4 KiB's hash kept beside each kept copy's digest): only a match reads the \
             rest"
                .into(),
        );
    }
    v.key = "stream:card_cache_looks".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::super::Source;
    use super::*;
    use crate::payload::pack_u32x2;
    use crate::schema::EventRec;

    fn frame(n: u64, t_s: u64, frame_ms: u64, card_ms: u64, line_ms: u64, ds: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, t_s * 1_000_000);
        f.set(Col::FrameUs, frame_ms * 1000);
        f.set(Col::CardUs, card_ms * 1000);
        f.set(Col::LineWorkUs, line_ms * 1000);
        f.set(Col::Draws, 9000);
        f.set(Col::DsServed, ds);
        f
    }

    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View { frames, events, history: &[], source: Source::None, online: false }
    }

    #[test]
    fn bands_by_the_rate() {
        assert_eq!(band_index(0), 0);
        assert_eq!(band_index(1_499), 0);
        assert_eq!(band_index(1_500), 1);
        assert_eq!(band_index(4_499), 2);
        assert_eq!(band_index(5_000), 3);
        assert_eq!(band_index(9_000), 4);
    }

    /// The drives' shape: calm seconds smooth, busy ones with a hitch in 25
    /// frames and the line longer.
    #[test]
    fn busy_streaming_with_worse_lows_warns() {
        // 40 frames a second at 100 requests each (4,000 a second).
        let mut frames: Vec<FrameRec> = (0..400).map(|i| frame(i, i / 40, 25, 22, 17, 100)).collect();
        // 40 frames a second at 200 each (8,000 a second), every 25th 80 ms.
        frames.extend((0..200).map(|i| {
            let slow = i % 25 == 0;
            frame(1000 + i, 100 + i / 40, if slow { 80 } else { 26 }, 23, if slow { 40 } else { 21 }, 200)
        }));
        let v = stream_bursts(&view(&frames, &[]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.starts_with("streaming bursts: at 6000+ storage requests a second the 1% low 12.5 fps"), "{}", v[0].title);
        assert!(v[0].title.contains("against 40.0 fps and 0.00 % at 1500-4500"), "{}", v[0].title);
        assert!(v[0].what.contains("3000+: 400 frames") && v[0].what.contains("6000+: 200 frames"), "{}", v[0].what);
        // Too few calm frames: nothing.
        assert!(stream_bursts(&view(&frames[300..], &[])).is_empty());
    }

    #[test]
    fn like_lows_are_info() {
        let mut frames: Vec<FrameRec> = (0..400).map(|i| frame(i, i / 40, 25, 22, 17, 100)).collect();
        frames.extend((0..200).map(|i| frame(1000 + i, 100 + i / 40, 26, 23, 18, 200)));
        let v = stream_bursts(&view(&frames, &[]));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].cause.contains("the gap over the card's time") || v[0].cause.contains("our line"), "{}", v[0].cause);
    }

    fn ev(kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec { id: u64::from(frame), us: u64::from(frame) * 16_000, frame, kind: kind as u16, aux, p, ..Default::default() }
    }

    /// The drive of 2026-12-21: full, shut by the aim, the game asking again.
    #[test]
    fn a_shut_cache_with_many_ghosts_warns() {
        let e: Vec<EventRec> = (0..6)
            .map(|i| {
                ev(EventKind::InflateCache, i * 600, 2, [
                    pack_u32x2(6_000, 50_000),
                    pack_u32x2(30_000, 50_000),
                    pack_u32x2(280, 380),
                    pack_u32x2(1_100, 5_000),
                ])
            })
            .collect();
        let v = inflate_cache(&view(&[], &e));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert_eq!(
            v[0].title,
            "decoded reads cache: 36000 of 336000 reads served (11 %, 6.6 s of decode saved); a larger cache would have served \
             180000 more (30.0 s); nothing new kept in 6 of 6 ten-second spans"
        );
        assert!(v[0].next[0].starts_with("MUD_INFLATE_CACHE_BIG=1"), "{:?}", v[0].next);
        // With the switch on in half the spans: Info, both phases told.
        let mut e2 = e.clone();
        for x in e2.iter_mut().step_by(2) {
            x.aux = 1;
        }
        let v = inflate_cache(&view(&[], &e2));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].what.contains("off: 11 % served") || v[0].what.contains("off: 11 %"), "{}", v[0].what);
        assert!(inflate_cache(&view(&[], &[])).is_empty());
    }

    #[test]
    fn costly_looks_warn() {
        let e: Vec<EventRec> = (0..10)
            .map(|i| ev(EventKind::CardCacheLooks, i * 60, 0, [pack_u32x2(1_000, 85), 600 << 20, 30_000_000, pack_u32x2(1_100, 31_000)]))
            .collect();
        let v = card_cache_looks(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert_eq!(
            v[0].title,
            "card cache looks: 1000 new copies a second looked at its kept copies, 600 MB a second of title memory read for \
             digests, 30.0 ms a second (the busiest 30.0); 8.5 % took a copy back"
        );
        let cheap = [ev(EventKind::CardCacheLooks, 60, 0, [pack_u32x2(10, 1), 1 << 20, 100_000, pack_u32x2(10, 9)])];
        assert_eq!(card_cache_looks(&view(&[], &cheap))[0].severity, Severity::Info);
    }
}
