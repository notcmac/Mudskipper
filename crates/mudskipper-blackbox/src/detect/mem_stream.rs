//! Lane p4-mem (swarm 6 D11 Stage A, 2026-12-22): the T6 scan, memory and
//! streaming against the slow frames (18.2 ms and more, the 55 fps goal).
//!
//! The GPU crate's `memstream_bb` (`MUD_MEMSTREAM_BB=1`, off by default)
//! splits each slow game frame's excess over `max(18,200 µs, the last 120
//! game frames' median)` into memory classes: new memory made resident on
//! a list's or the submitting thread (this frame and the 3 before), the
//! submitting thread's window refreshes (wall µs), storage (pager commits
//! and storage faults at the hitch detector's weights), our line's wait for
//! the memory sweep, and churn (upload MiB at [`CHURN_US_PER_MIB`]). A frame
//! is memory-led when those explain [`MEMORY_LED_SHARE`] or more of its
//! excess.
//!
//! - `mem_stream_share` (580), from events 700 and 701: **the gate of Stage
//!   B** (mip handles, geometry pieces). The share of the city's slow
//!   frames that are memory-led, by class. Warning at 20 % or more, or at
//!   one memory-led frame of 50 ms or more a minute; its `next` names the
//!   step for the leading class.
//! - `mem_pressure_slow` (581), from events 701 and event 582 (`ram_aim`):
//!   memory-led slow frames in seconds under pressure (VRAM in use 90 % or
//!   more of the budget, or a RAM aim level above 0) against calm seconds.
//! - `mip_piece_health` (582), from event 702 (Stage B; nothing until it
//!   exists): handles used after release, late views, the store's hits.
//!   (Detector 582 and event 582 `ram_aim` share a number in different
//!   namespaces.)

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{Col, EventKind, EventRec, FrameRec};

/// The share of a slow frame's excess the memory classes must explain for
/// it to be memory-led.
pub const MEMORY_LED_SHARE: f64 = 0.5;
/// Churn's weight: µs a MiB uploaded (a guess; the verdict shows the raw
/// numbers so a reader can re-weigh them).
pub const CHURN_US_PER_MIB: u64 = 100;
/// The slow-frame mark by default (µs): 55 fps.
pub const SLOW_US: u64 = 18_200;
/// The fallback goal's mark (µs): 50 fps.
pub const SLOW20_US: u64 = 20_000;
/// Slow frames of this many µs or more are always sent in full.
pub const SENT_US: u64 = 50_000;
/// The other slow frames: one in this many is sent (event 700).
pub const SAMPLE_EVERY: u64 = 20;
/// The memory-led share of slow frames from which 580 warns.
pub const WARN_SHARE: f64 = 0.20;
/// Memory-led frames of 50 ms or more a minute from which 580 warns.
pub const WARN_BIG_A_MINUTE: f64 = 1.0;
/// VRAM in use over its budget from which a second is under pressure.
pub const PRESSED_VRAM: f64 = 0.90;
/// 581: the pressured seconds' memory-led rate against the calm ones'.
pub const PRESSED_RATIO: f64 = 2.0;
/// 581: memory-led frames needed.
pub const PRESSED_LEAST: u64 = 20;

/// Event 700's `aux`: bits 0-2 the leading class ([`Class`]).
pub const AUX_CLASS: u16 = 0b111;
/// Event 700's `aux`: sent as the one in [`SAMPLE_EVERY`] (0: sent in full,
/// a frame of [`SENT_US`] or more).
pub const AUX_SAMPLED: u16 = 1 << 3;
/// Event 700's `aux`: over [`SLOW20_US`].
pub const AUX_OVER20: u16 = 1 << 4;
/// Event 700's `aux`: a city frame (draws ≥ `stream::CITY_DRAWS`).
pub const AUX_CITY: u16 = 1 << 5;
/// Event 700's `aux`: memory-led.
pub const AUX_LED: u16 = 1 << 6;
/// Event 700's `aux`: the frame sat at or under the median (a slow
/// stretch, not a spike: its excess is 0).
pub const AUX_STRETCH: u16 = 1 << 7;

/// A slow frame's leading memory class (event 700's `aux` bits 0-2). Ties
/// go to the earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    None = 0,
    Resident = 1,
    Window = 2,
    Storage = 3,
    MemoryWait = 4,
    Churn = 5,
}

impl Class {
    pub const ALL: [Class; 5] = [
        Class::Resident,
        Class::Window,
        Class::Storage,
        Class::MemoryWait,
        Class::Churn,
    ];

    pub fn from_code(c: u16) -> Class {
        match c {
            1 => Class::Resident,
            2 => Class::Window,
            3 => Class::Storage,
            4 => Class::MemoryWait,
            5 => Class::Churn,
            _ => Class::None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Class::None => "none",
            Class::Resident => "residency",
            Class::Window => "window refresh",
            Class::Storage => "storage",
            Class::MemoryWait => "memory wait",
            Class::Churn => "churn/uploads",
        }
    }

    /// 580's next step when this class leads.
    pub fn next(self) -> &'static str {
        match self {
            Class::Window => "B2 geometry pieces (MUD_GEO_PIECES), after the pieces probe G1-P 3",
            Class::Churn => "B1 mip handles (MUD_MIP_HANDLES)",
            Class::Resident => "check MUD_RESIDENT_ENQUEUE; B1/B2 will not help",
            Class::Storage => {
                "the inflate cache (MUD_INFLATE_CACHE_BIG) and title job threads; B will not help"
            }
            Class::MemoryWait => "R8 MUD_RAM_AIM_MB=0 A/B",
            Class::None => "none",
        }
    }
}

/// The cited events' ids: the first eight.
fn cite(v: &mut Verdict, events: &[&EventRec]) {
    if let (Some(first), Some(last)) = (events.first(), events.last()) {
        v.frames = (u64::from(first.frame), u64::from(last.frame));
        v.us = (first.us, last.us);
    }
    v.events = events.iter().take(8).map(|e| e.id).collect();
}

/// Whether the frames between `from` (excluded) and `to` (included) are
/// city frames (their mean draws ≥ `stream::CITY_DRAWS`); `None` when no
/// frame of `frames` lies there.
pub fn city_between(frames: &[FrameRec], from: u64, to: u64) -> Option<bool> {
    let (mut n, mut draws) = (0u64, 0u64);
    for f in frames
        .iter()
        .filter(|f| f.frame() > from && f.frame() <= to)
    {
        n += 1;
        draws += f.get(Col::Draws);
    }
    (n > 0).then(|| draws / n >= super::stream::CITY_DRAWS)
}

/// One second of event 701, read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sec {
    pub us: u64,
    pub slow: u64,
    pub led: u64,
    pub slow20: u64,
    pub led20: u64,
    pub vram_mb: u64,
    pub budget_mb: u64,
    pub city: bool,
}

/// The 701 seconds of `view`, each with whether it was a city second.
pub fn seconds<'a>(view: &View<'a>) -> (Vec<Sec>, Vec<&'a EventRec>) {
    let events: Vec<&EventRec> = view.events_of(EventKind::MemStreamSecond).collect();
    let mut prev = 0u64;
    let out = events
        .iter()
        .map(|e| {
            let [slow, led] = unpack_u32x2(e.p[0]);
            let [slow20, led20] = unpack_u32x2(e.p[1]);
            let [vram_mb, budget_mb, _, _] = unpack_u16x4(e.p[2]);
            let to = u64::from(e.frame);
            let city = city_between(view.frames, prev, to).unwrap_or(false);
            prev = to;
            Sec {
                us: e.us,
                slow,
                led,
                slow20,
                led20,
                vram_mb,
                budget_mb,
                city,
            }
        })
        .collect();
    (out, events)
}

/// The weight of a sent event 700: 1 when sent in full, [`SAMPLE_EVERY`]
/// when it stood for the ones in between.
pub fn weight(e: &EventRec) -> u64 {
    if e.aux & AUX_SAMPLED != 0 {
        SAMPLE_EVERY
    } else {
        1
    }
}

/// The confidence from the memory-led shares of the session's thirds:
/// `min(0.95, 0.5 + 0.45 × (1 - spread))`, spread the max less the min.
/// Pure.
pub fn confidence_of(thirds: &[f64]) -> f32 {
    let (lo, hi) = thirds
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    let spread = if thirds.len() < 2 {
        1.0
    } else {
        (hi - lo).clamp(0.0, 1.0)
    };
    (0.5 + 0.45 * (1.0 - spread)).min(0.95) as f32
}

/// The memory-led shares of `secs` in thirds (only thirds with slow
/// frames).
fn thirds(secs: &[&Sec]) -> Vec<f64> {
    let n = secs.len();
    (0..3)
        .filter_map(|t| {
            let part = &secs[n * t / 3..n * (t + 1) / 3];
            let slow: u64 = part.iter().map(|s| s.slow).sum();
            let led: u64 = part.iter().map(|s| s.led).sum();
            (slow > 0).then(|| led as f64 / slow as f64)
        })
        .collect()
}

/// `mem_stream_share` (580): the gate.
pub fn mem_stream_share(view: &View<'_>) -> Vec<Verdict> {
    let (secs, second_events) = seconds(view);
    if secs.is_empty() {
        return Vec::new();
    }
    let any_city = secs.iter().any(|s| s.city);
    let pick: Vec<&Sec> = secs.iter().filter(|s| s.city || !any_city).collect();
    let slow: u64 = pick.iter().map(|s| s.slow).sum();
    let led: u64 = pick.iter().map(|s| s.led).sum();
    let slow20: u64 = pick.iter().map(|s| s.slow20).sum();
    let led20: u64 = pick.iter().map(|s| s.led20).sum();
    let minutes = (pick.len() as f64 / 60.0).max(1.0 / 60.0);
    let frames: Vec<&EventRec> = view
        .events_of(EventKind::MemSlowFrame)
        .filter(|e| !any_city || e.aux & AUX_CITY != 0)
        .collect();
    let mut by_class = [0u64; 6];
    let mut raw = [0u64; 5];
    let (mut big_led, mut stretch) = (0u64, 0u64);
    for e in &frames {
        let w = weight(e);
        if e.aux & AUX_STRETCH != 0 {
            stretch += w;
        }
        if e.aux & AUX_LED == 0 {
            continue;
        }
        by_class[usize::from(e.aux & AUX_CLASS).min(5)] += w;
        let [frame_us, _] = unpack_u32x2(e.p[0]);
        if frame_us >= SENT_US {
            big_led += 1;
        }
        let [res, win] = unpack_u32x2(e.p[1]);
        let [sto, wait] = unpack_u32x2(e.p[2]);
        let mib = unpack_u16x4(e.p[3])[2];
        for (i, x) in [res, win, sto, wait, mib * CHURN_US_PER_MIB]
            .into_iter()
            .enumerate()
        {
            raw[i] += x * w;
        }
    }
    let lead = Class::ALL
        .into_iter()
        .max_by_key(|c| (by_class[*c as usize], std::cmp::Reverse(*c as u8)))
        .unwrap_or(Class::None);
    let lead = if by_class[lead as usize] == 0 {
        Class::None
    } else {
        lead
    };
    let share = if slow > 0 {
        led as f64 / slow as f64
    } else {
        0.0
    };
    let big_a_minute = big_led as f64 / minutes;
    let warn = slow > 0 && (share >= WARN_SHARE || big_a_minute >= WARN_BIG_A_MINUTE);
    let place = if any_city {
        "the city's"
    } else {
        "(no city seconds: all)"
    };
    let mut v = if warn {
        Verdict::new(
            Severity::Warning,
            format!(
                "Memory and streaming led {led} of {slow} of {place} slow frames ({:.1} %), mostly {}; {big_a_minute:.1} memory-led frames of 50 ms or more a minute",
                share * 100.0,
                lead.name()
            ),
        )
    } else {
        Verdict::new(
            Severity::Info,
            format!(
                "Memory and streaming led {led} of {slow} of {place} slow frames ({:.1} %); Stage B not needed",
                share * 100.0
            ),
        )
    };
    let total_led: u64 = by_class.iter().sum::<u64>().max(1);
    let classes: Vec<String> = Class::ALL
        .iter()
        .map(|c| {
            format!(
                "{} {:.0} % ({:.1} ms a led frame)",
                c.name(),
                by_class[*c as usize] as f64 * 100.0 / total_led as f64,
                raw[*c as usize - 1] as f64 / 1000.0 / total_led as f64
            )
        })
        .collect();
    v.what = format!(
        "{} seconds read ({} of them city seconds). Slow frames (18.2 ms or more): {slow}, memory-led {led}; over 20.0 ms: {slow20}, \
         memory-led {led20}. Memory-led by leading class (scaled up by the 1-in-{SAMPLE_EVERY} sampling): {}. About {stretch} slow \
         frames sat at or under the median (a slow stretch, not a spike). The churn weight ({CHURN_US_PER_MIB} µs a MiB) and the \
         storage estimate are not on-path measurements: re-weigh with the raw ms above.",
        secs.len(),
        secs.iter().filter(|s| s.city).count(),
        classes.join(", ")
    );
    v.cause = if warn {
        format!(
            "memory and streaming explain half or more of the excess of {:.1} % of the slow frames, led by {}",
            share * 100.0,
            lead.name()
        )
    } else {
        "the slow frames are not memory-led (card or line time)".into()
    };
    if warn {
        v.next.push(lead.next().into());
        v.next.push("gate: all 3 city route runs Warn with the same leading class and a share of 20 % or more".into());
    }
    v.confidence = confidence_of(&thirds(&pick));
    let mut cited: Vec<&EventRec> = frames
        .iter()
        .filter(|e| e.aux & AUX_LED != 0)
        .copied()
        .collect();
    if cited.is_empty() {
        cited = second_events;
    }
    cite(&mut v, &cited);
    v.key = "memory:mem_stream_share".into();
    vec![v]
}

/// Whether a RAM aim level above 0 (event 582's `aux` bits 0-1) was in
/// effect at `us`: the latest such event before it, within 2 s.
fn aimed_at(aims: &[&EventRec], us: u64) -> bool {
    aims.iter()
        .rev()
        .find(|e| e.us <= us)
        .is_some_and(|e| e.aux & 3 > 0 && us - e.us <= 2_000_000)
}

/// `mem_pressure_slow` (581).
pub fn mem_pressure_slow(view: &View<'_>) -> Vec<Verdict> {
    let (secs, events) = seconds(view);
    if secs.is_empty() {
        return Vec::new();
    }
    let aims: Vec<&EventRec> = view.events_of(EventKind::RamAim).collect();
    let mut tally = [[0u64; 3]; 2]; // [calm, pressed] × [seconds, slow, led]
    for s in &secs {
        let vram = s.budget_mb > 0 && s.vram_mb as f64 >= PRESSED_VRAM * s.budget_mb as f64;
        let p = usize::from(vram || aimed_at(&aims, s.us));
        tally[p][0] += 1;
        tally[p][1] += s.slow;
        tally[p][2] += s.led;
    }
    let rate = |t: [u64; 3]| {
        if t[0] > 0 {
            t[2] as f64 / t[0] as f64
        } else {
            0.0
        }
    };
    let (calm, pressed) = (rate(tally[0]), rate(tally[1]));
    let led = tally[0][2] + tally[1][2];
    let warn = led >= PRESSED_LEAST
        && tally[1][0] > 0
        && pressed >= PRESSED_RATIO * calm
        && tally[1][2] > 0;
    let mut v = Verdict::new(
        if warn {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "Memory-led slow frames: {pressed:.2} a second in {} pressured seconds against {calm:.2} in {} calm ones",
            tally[1][0], tally[0][0]
        ),
    );
    v.what = format!(
        "Pressured: VRAM in use {:.0} % or more of its budget, or a RAM aim level above 0 (event 582). Pressured seconds: {} slow \
         frames, {} memory-led; calm: {} slow, {} memory-led.",
        PRESSED_VRAM * 100.0,
        tally[1][1],
        tally[1][2],
        tally[0][1],
        tally[0][2]
    );
    v.cause = if warn {
        "memory pressure makes memory-led slow frames".into()
    } else {
        "no clear link to memory pressure".into()
    };
    if warn {
        v.next
            .push("R8 MUD_RAM_AIM_MB=0, then R23 MUD_DEDUPE_STALE=0 (one per drive)".into());
    }
    v.confidence = if warn { 0.7 } else { 0.5 };
    cite(&mut v, &events);
    v.key = "memory:mem_pressure_slow".into();
    vec![v]
}

/// `mip_piece_health` (582): Stage B's safety, from event 702.
pub fn mip_piece_health(view: &View<'_>) -> Vec<Verdict> {
    let events: Vec<&EventRec> = view.events_of(EventKind::MipPieceState).collect();
    let Some(first) = events.first() else {
        return Vec::new();
    };
    let (mut used_after, mut late_run, mut late_most, mut hits, mut misses) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    for e in &events {
        let [late, after] = unpack_u32x2(e.p[2]);
        used_after += after;
        late_run = if late > 0 { late_run + 1 } else { 0 };
        late_most = late_most.max(late_run);
        if e.us >= first.us + 60_000_000 {
            let [h, m] = unpack_u32x2(e.p[1]);
            hits += h;
            misses += m;
        }
    }
    let last = events[events.len() - 1];
    let [live, _] = unpack_u32x2(last.p[0]);
    let [mib, _] = unpack_u32x2(last.p[3]);
    let rate = if hits + misses > 0 {
        Some(hits as f64 / (hits + misses) as f64)
    } else {
        None
    };
    let (severity, cause) = if used_after > 0 {
        (
            Severity::Problem,
            format!("{used_after} views of a mip handle after its release"),
        )
    } else if late_most > 5 {
        (
            Severity::Warning,
            format!("late views (a handle with no complete texture) for {late_most} s in a row"),
        )
    } else if rate.is_some_and(|r| r < 0.5) {
        (
            Severity::Warning,
            "the store's hit rate is under half after the first minute".into(),
        )
    } else {
        (Severity::Info, "as designed".into())
    };
    let mut v = Verdict::new(
        severity,
        format!(
            "Mip handles and pieces: {live} live handles, store hit rate {}, {mib} MiB of pieces, {used_after} used after release",
            rate.map_or("-".into(), |r| format!("{:.0} %", r * 100.0))
        ),
    );
    v.what = format!(
        "event 702 over {} seconds; the longest run of seconds with late views {late_most}",
        events.len()
    );
    v.cause = cause;
    v.confidence = 0.8;
    cite(&mut v, &events);
    v.key = "memory:mip_piece_health".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: id * 1_000_000,
            frame: (id * 60) as u32,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }

    fn view<'a>(f: &'a [FrameRec], e: &'a [EventRec]) -> View<'a> {
        View {
            frames: f,
            events: e,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    fn second(id: u64, slow: u64, led: u64) -> EventRec {
        ev(
            id,
            EventKind::MemStreamSecond,
            0,
            [
                pack_u32x2(slow, led),
                pack_u32x2(slow, led),
                pack_u16x4(10_000, 20_000, 16_000, 9),
                0,
            ],
        )
    }

    /// A memory-led sampled 25 ms frame led by `class`.
    fn led(id: u64, class: Class) -> EventRec {
        ev(
            id,
            EventKind::MemSlowFrame,
            class as u16 | AUX_SAMPLED | AUX_OVER20 | AUX_LED,
            [pack_u32x2(25_000, 6_800), pack_u32x2(0, 4_000), 0, 0],
        )
    }

    #[test]
    fn no_events_no_verdicts() {
        assert!(mem_stream_share(&view(&[], &[])).is_empty());
        assert!(mem_pressure_slow(&view(&[], &[])).is_empty());
        assert!(mip_piece_health(&view(&[], &[])).is_empty());
    }

    #[test]
    fn thirty_percent_window_led_warns_for_pieces() {
        let mut e: Vec<EventRec> = (1..=30).map(|i| second(i, 10, 3)).collect();
        e.extend((100..105).map(|i| led(i, Class::Window)));
        e.push(led(105, Class::Churn));
        let v = mem_stream_share(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].title.contains("90 of 300"), "{}", v[0].title);
        assert!(
            v[0].title.contains("mostly window refresh"),
            "{}",
            v[0].title
        );
        assert!(v[0].next[0].contains("MUD_GEO_PIECES"), "{:?}", v[0].next);
    }

    #[test]
    fn five_percent_is_info() {
        let e: Vec<EventRec> = (1..=30).map(|i| second(i, 20, 1)).collect();
        let v = mem_stream_share(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Info);
        assert!(v[0].title.contains("Stage B not needed"), "{}", v[0].title);
        assert!(v[0].title.contains("(5.0 %)"), "{}", v[0].title);
    }

    #[test]
    fn confidence_follows_the_thirds() {
        let same: Vec<EventRec> = (1..=30).map(|i| second(i, 10, 3)).collect();
        assert!(mem_stream_share(&view(&[], &same))[0].confidence >= 0.9);
        let differ: Vec<EventRec> = (1..=30)
            .map(|i| {
                second(
                    i,
                    10,
                    if i <= 10 {
                        9
                    } else if i <= 20 {
                        1
                    } else {
                        5
                    },
                )
            })
            .collect();
        assert!(mem_stream_share(&view(&[], &differ))[0].confidence <= 0.6);
        assert!((confidence_of(&[0.3, 0.3, 0.3]) - 0.95).abs() < 1e-6);
    }

    #[test]
    fn city_seconds_are_read_from_the_frames() {
        let mut frames = Vec::new();
        for n in 1..=120u64 {
            let mut f = FrameRec::ZERO;
            f.set(Col::Frame, n);
            f.set(Col::Draws, if n <= 60 { 2_000 } else { 7_000 });
            frames.push(f);
        }
        assert_eq!(city_between(&frames, 0, 60), Some(false));
        assert_eq!(city_between(&frames, 60, 120), Some(true));
        assert_eq!(city_between(&frames, 200, 260), None);
        // The standing second is all memory-led; the city second none: the city's share is told.
        let e = [second(1, 10, 10), second(2, 10, 0)];
        let v = mem_stream_share(&view(&frames, &e));
        assert!(
            v[0].title.contains("0 of 10 of the city's"),
            "{}",
            v[0].title
        );
    }

    #[test]
    fn pressure_warns_at_three_times_the_rate() {
        let mut e: Vec<EventRec> = (1..=20).map(|i| second(i, 10, 1)).collect();
        for i in 21..=30 {
            e.push(ev(
                i,
                EventKind::MemStreamSecond,
                0,
                [pack_u32x2(10, 3), 0, pack_u16x4(19_000, 20_000, 0, 0), 0],
            ));
        }
        let v = mem_pressure_slow(&view(&[], &e));
        assert_eq!(v[0].severity, Severity::Warning, "{}", v[0].title);
        assert!(v[0].next[0].contains("MUD_RAM_AIM_MB=0"));
        // The RAM aim's level counts as pressure too.
        let mut e: Vec<EventRec> = (1..=20).map(|i| second(i, 10, 1)).collect();
        for i in 21..=30 {
            // The aim's event half a second before the second's.
            e.push(EventRec {
                us: i * 1_000_000 - 500_000,
                ..ev(1000 + i, EventKind::RamAim, 2, [0; 4])
            });
            e.push(second(i, 10, 3));
        }
        assert_eq!(
            mem_pressure_slow(&view(&[], &e))[0].severity,
            Severity::Warning
        );
        let calm: Vec<EventRec> = (1..=30).map(|i| second(i, 10, 1)).collect();
        assert_eq!(
            mem_pressure_slow(&view(&[], &calm))[0].severity,
            Severity::Info
        );
    }

    #[test]
    fn mip_health_reads_event_702() {
        let ok = |id: u64, hits: u64, misses: u64, after: u64| {
            ev(
                id,
                EventKind::MipPieceState,
                1,
                [
                    pack_u32x2(500, 3),
                    pack_u32x2(hits, misses),
                    pack_u32x2(0, after),
                    pack_u32x2(64, 1),
                ],
            )
        };
        let e: Vec<EventRec> = (1..=70).map(|i| ok(i, 9, 1, 0)).collect();
        assert_eq!(mip_piece_health(&view(&[], &e))[0].severity, Severity::Info);
        let mut bad = e.clone();
        bad[10] = ok(11, 9, 1, 1);
        assert_eq!(
            mip_piece_health(&view(&[], &bad))[0].severity,
            Severity::Problem
        );
        let low: Vec<EventRec> = (1..=70).map(|i| ok(i, 3, 7, 0)).collect();
        assert_eq!(
            mip_piece_health(&view(&[], &low))[0].severity,
            Severity::Warning
        );
    }

    #[test]
    fn events_round_trip() {
        for (kind, code, name, fields) in [
            (
                EventKind::MemSlowFrame,
                700,
                "mem_slow_frame",
                ["frame", "resident_window", "storage_wait", "churn"],
            ),
            (
                EventKind::MemStreamSecond,
                701,
                "mem_stream_second",
                ["slow", "slow20", "memory", "churn"],
            ),
            (
                EventKind::MipPieceState,
                702,
                "mip_piece_state",
                ["handles", "store", "faults", "pieces"],
            ),
        ] {
            assert_eq!(EventKind::from_code(code), Some(kind));
            assert_eq!(kind.name(), name);
            assert_eq!(kind.fields(), fields);
        }
    }
}
