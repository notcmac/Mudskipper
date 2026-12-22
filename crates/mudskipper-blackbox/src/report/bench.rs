//! The fixed benchmark's numbers (plan step A3, section 10.1; 2026-12-19):
//! the frames between the marks `bench start <id>` and `bench end <id>`
//! that a run with `MUD_BENCH_RUN` makes (mudskipper-gpu `bench.rs`), as
//! `claude-tools/bench.ps1` tabulates them: mean, median, p99, 1% low,
//! frames of 50 ms or more (and a minute), the card's and the line's ms
//! side by side, and the card by pass where `MUD_SHADER_COSTS` measured it.
//! Also the locked time of day (`MUD_TIME_OF_DAY`) and how often the game's
//! clock had to be set again inside the window (0: the light held).

use super::json::J;
use super::{at, counted};
use crate::read::Session;
use crate::schema::{Col, EventKind, EventRec, FrameRec, card_parts};

/// A frame this long or longer is a hitch here (the plan's pass mark).
pub const HITCH_US: u64 = 50_000;

/// The card by pass: the report's name and the column (µs a frame, the
/// costs window's mean; 0 while not measured).
pub const PASSES: [(&str, Col); 20] = [
    ("cull_depth", Col::SpeedCardCullUs),
    ("gbuffer", Col::CardGbufferUs),
    ("shadows", Col::SpeedCardShadowsUs),
    ("tiled_light", Col::SpeedCardTiledUs),
    ("indirect", Col::CardIndirectUs),
    ("gather", Col::CardGatherUs),
    ("reflect", Col::CardReflectUs),
    ("traces", Col::CardTracesUs),
    ("rt_build", Col::CardRtBuildUs),
    ("skin", Col::SpeedCardSkinUs),
    ("effects", Col::SpeedCardEffectsUs),
    ("water", Col::SpeedCardWaterUs),
    ("sky", Col::SpeedCardSkyUs),
    ("post", Col::CardPostUs),
    ("hud", Col::SpeedCardHudUs),
    ("title_copies", Col::SpeedCardCopiesUs),
    ("rest", Col::SpeedCardRestUs),
    ("ours", Col::CardOursUs),
    ("between_lists", Col::CardBetweenListsUs),
    ("timed_total", Col::CardTimedUs),
];

/// One benchmark window's numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bench {
    pub id: String,
    /// Both marks found (else the window runs to the session's end).
    pub complete: bool,
    pub frames: u64,
    pub seconds: f64,
    pub mean_fps: f64,
    pub median_ms: f64,
    pub p99_ms: f64,
    pub low1_fps: f64,
    pub hitches_50ms: u64,
    pub hitches_50ms_per_min: f64,
    pub card_ms: f64,
    pub line_ms: f64,
    /// Frames the card by pass was measured in (0: `MUD_SHADER_COSTS` off).
    pub pass_frames: u64,
    /// ms a frame by pass, in [`PASSES`]' order (empty when not measured).
    pub passes: Vec<(&'static str, f64)>,
    /// The `time_of_day` setting (`hh:mm held`, or why not; empty: unset).
    pub time_of_day: String,
    /// The game's clock set again inside the window.
    pub clock_sets_in_window: u64,
    /// The `start_at` setting (`MUD_START_AT`: `done: at x,y,z heading h`,
    /// or why not; empty: unset), so each run's spot can be checked.
    pub start_at: String,
    /// Lane gpu-clocks: seconds of the card's clocks (event 703,
    /// `MUD_CARD_CLOCKS`) in the window (0: not read), and their medians:
    /// the 3D engine's clock and the memory clock (MHz), other programs'
    /// share of the 3D engine (%; -1 not read).
    pub clock_seconds: u64,
    pub core_mhz: u64,
    pub memory_mhz: u64,
    pub others_busy_pct: f64,
}

/// The first benchmark window's marks: its id, the start mark's frame and
/// the end mark's (`None`: no end mark). Its frames are those after the
/// start's frame up to the end's.
pub fn window(s: &Session) -> Option<(String, u64, Option<u64>)> {
    let marks: Vec<(u64, String)> =
        s.events_of(EventKind::Mark).map(|e| (e.frame as u64, s.note(e.id).unwrap_or_default().to_owned())).collect();
    let (start, id) = marks.iter().find_map(|(f, l)| l.strip_prefix("bench start ").map(|id| (*f, id.to_owned())))?;
    let end = marks.iter().find(|(f, l)| *f >= start && l.strip_prefix("bench end ") == Some(id.as_str())).map(|m| m.0);
    Some((id, start, end))
}

/// The first benchmark window of the session, if a run marked one.
pub fn build(s: &Session) -> Option<Bench> {
    let (id, start, end) = window(s)?;
    let last = end.unwrap_or(u64::MAX);
    let fs: Vec<&FrameRec> = counted(s.frames()).filter(|f| f.frame() > start && f.frame() <= last).collect();
    let mut times: Vec<u64> = fs.iter().map(|f| f.get(Col::FrameUs)).collect();
    let n = times.len().max(1) as f64;
    let total: u64 = times.iter().sum();
    times.sort_unstable();
    let seconds = total as f64 / 1e6;
    let mean_us = total as f64 / n;
    let p99 = at(&times, 0.99);
    let hitches = times.iter().filter(|&&t| t >= HITCH_US).count() as u64;
    let mean = |c: Col, of: &[&FrameRec]| of.iter().map(|f| f.get(c)).sum::<u64>() as f64 / of.len().max(1) as f64 / 1000.0;
    let measured: Vec<&FrameRec> = fs.iter().copied().filter(|f| f.get(Col::CardTimedUs) > 0).collect();
    let mut passes: Vec<(&'static str, f64)> =
        if measured.is_empty() { Vec::new() } else { PASSES.iter().map(|(name, c)| (*name, mean(*c, &measured))).collect() };
    let (first_frame, last_frame) = (start, end.unwrap_or(u64::MAX));
    // (Lane rw-cardrest: the rest and ours split by part, from the costs
    // windows' `card_part` events inside the window.)
    if !passes.is_empty() {
        passes.extend(parts_ms(s.events_of(EventKind::CardPart).filter(|e| (e.frame as u64) > first_frame && (e.frame as u64) <= last_frame)));
    }
    let clock_sets_in_window = s
        .events_of(EventKind::Setting)
        .filter(|e| (e.frame as u64) > first_frame && (e.frame as u64) <= last_frame && s.string(e.text_id()) == Some("time_of_day_set"))
        .count() as u64;
    let (clock_seconds, core_mhz, memory_mhz, others_busy_pct) =
        clocks(s.events_of(EventKind::CardClocks).filter(|e| (e.frame as u64) > first_frame && (e.frame as u64) <= last_frame));
    Some(Bench {
        id,
        complete: end.is_some(),
        frames: fs.len() as u64,
        seconds,
        mean_fps: if mean_us > 0.0 { 1e6 / mean_us } else { 0.0 },
        median_ms: at(&times, 0.5) as f64 / 1000.0,
        p99_ms: p99 as f64 / 1000.0,
        low1_fps: if p99 > 0 { 1e6 / p99 as f64 } else { 0.0 },
        hitches_50ms: hitches,
        hitches_50ms_per_min: if seconds > 0.0 { hitches as f64 * 60.0 / seconds } else { 0.0 },
        card_ms: mean(Col::CardUs, &fs),
        line_ms: mean(Col::LineWorkUs, &fs),
        pass_frames: measured.len() as u64,
        passes,
        time_of_day: s.meta_value("setting.time_of_day").unwrap_or_default().to_owned(),
        clock_sets_in_window,
        start_at: s.meta_value("setting.start_at").unwrap_or_default().to_owned(),
        clock_seconds,
        core_mhz,
        memory_mhz,
        others_busy_pct,
    })
}

/// The card's parts ([`card_parts::NAMES`]) from `card_part` events: each
/// part's ms a frame, the windows weighted by their frames (a part a
/// window did not name counts 0 there). Pure.
pub fn parts_ms<'a>(events: impl Iterator<Item = &'a EventRec>) -> Vec<(&'static str, f64)> {
    let mut sums = [0u64; card_parts::NAMES.len()];
    // (Each window's frames once: every part of a window carries them, and
    // a window's parts are recorded together, within a few frames; windows
    // are some 2 s apart.)
    let (mut frames, mut last) = (0u64, None::<u32>);
    for e in events {
        let at = usize::from(e.aux & 0x7fff);
        let Some(sum) = sums.get_mut(at) else { continue };
        *sum += e.p[0] * e.p[3];
        if last.is_none_or(|f| e.frame > f + 8) {
            frames += e.p[3];
        }
        last = Some(e.frame);
    }
    if frames == 0 {
        return Vec::new();
    }
    card_parts::NAMES.iter().zip(sums).map(|(n, us)| (*n, us as f64 / frames as f64 / 1000.0)).collect()
}

/// The window's card clocks from event 703: seconds, median core and
/// memory MHz, other programs' median busy % (-1: not read). Pure.
pub fn clocks<'a>(events: impl Iterator<Item = &'a EventRec>) -> (u64, u64, u64, f64) {
    use crate::payload::{unpack_u16x4, unpack_u32x2};
    let (mut core, mut memory, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for e in events {
        core.push(unpack_u32x2(e.p[0])[0]);
        memory.push(unpack_u32x2(e.p[1])[0]);
        let [all, ours, _, _] = unpack_u16x4(e.p[2]);
        if all != 0xFFFF && ours != 0xFFFF {
            others.push(all.saturating_sub(ours));
        }
    }
    let mid = |mut v: Vec<u64>| {
        v.sort_unstable();
        v.get(v.len() / 2).copied()
    };
    let n = core.len() as u64;
    (n, mid(core).unwrap_or(0), mid(memory).unwrap_or(0), mid(others).map_or(-1.0, |o| o as f64 / 10.0))
}

/// The JSON object (the report's key `bench`).
pub fn json(b: &Bench) -> J {
    J::obj([
        ("id", J::s(&b.id)),
        ("complete", J::Bool(b.complete)),
        ("frames", J::U(b.frames)),
        ("seconds", J::f(b.seconds)),
        ("mean_fps", J::f(b.mean_fps)),
        ("median_ms", J::f(b.median_ms)),
        ("p99_ms", J::f(b.p99_ms)),
        ("low1_fps", J::f(b.low1_fps)),
        ("hitches_50ms", J::U(b.hitches_50ms)),
        ("hitches_50ms_per_min", J::f(b.hitches_50ms_per_min)),
        ("card_ms", J::f(b.card_ms)),
        ("line_ms", J::f(b.line_ms)),
        ("pass_frames", J::U(b.pass_frames)),
        ("passes_ms", J::O(b.passes.iter().map(|(n, ms)| ((*n).to_owned(), J::f(*ms))).collect())),
        ("time_of_day", J::s(&b.time_of_day)),
        ("clock_sets_in_window", J::U(b.clock_sets_in_window)),
        ("start_at", J::s(&b.start_at)),
        ("clock_seconds", J::U(b.clock_seconds)),
        ("core_mhz", J::U(b.core_mhz)),
        ("memory_mhz", J::U(b.memory_mhz)),
        ("others_busy_pct", J::f(b.others_busy_pct)),
    ])
}

/// The markdown lines.
pub fn md(b: &Bench) -> String {
    let mut o = format!(
        "## Benchmark `{}`{}\n\n{} frames, {:.1} s · mean {:.1} fps · median {:.2} ms · p99 {:.2} ms · 1% low {:.1} fps · \
         frames of 50 ms or more {} ({:.2} a minute) · card {:.2} ms · line {:.2} ms\n",
        b.id,
        if b.complete { "" } else { " (no end mark: to the session's end)" },
        b.frames,
        b.seconds,
        b.mean_fps,
        b.median_ms,
        b.p99_ms,
        b.low1_fps,
        b.hitches_50ms,
        b.hitches_50ms_per_min,
        b.card_ms,
        b.line_ms
    );
    o.push_str(&format!(
        "\nTime of day: {} · the clock set again in the window: {}\n",
        if b.time_of_day.is_empty() { "not locked" } else { &b.time_of_day },
        b.clock_sets_in_window
    ));
    if !b.start_at.is_empty() {
        o.push_str(&format!("\nStart spot (`MUD_START_AT`): {}\n", b.start_at));
    }
    if b.clock_seconds > 0 {
        o.push_str(&format!(
            "\nCard clocks (medians of {} s): core {} MHz, memory {} MHz{}\n",
            b.clock_seconds,
            b.core_mhz,
            b.memory_mhz,
            if b.others_busy_pct >= 0.0 { format!(", other programs' share of the 3D engine {:.1}%", b.others_busy_pct) } else { String::new() }
        ));
    }
    if !b.passes.is_empty() {
        let list: Vec<String> = b.passes.iter().map(|(n, ms)| format!("{n} {ms:.2}")).collect();
        o.push_str(&format!("\nCard by pass, ms a frame ({} frames measured): {}\n", b.pass_frames, list.join(", ")));
    }
    o.push('\n');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Pump, Recorder};
    use std::sync::Arc;

    #[test]
    fn the_window_between_the_marks() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::new("test-build");
        cfg.dir = dir.path().to_owned();
        cfg.ring_bytes = 32 << 20;
        let rec = Arc::new(Recorder::new(32 << 20));
        let mut pump = Pump::create(rec.clone(), cfg).unwrap();
        let mut t = 0;
        for n in 0..1000u64 {
            let mut f = FrameRec::ZERO;
            // 20 ms frames; outside the window 40 ms, one 60 ms frame inside and one outside.
            let us = match n {
                500 | 50 => 60_000,
                100..=900 => 20_000,
                _ => 40_000,
            };
            t += us;
            f.set(Col::Frame, n);
            f.set(Col::TimeUs, t);
            f.set(Col::FrameUs, us);
            f.set(Col::CardUs, 15_000);
            f.set(Col::LineWorkUs, 8_000);
            if n >= 600 {
                f.set(Col::CardTimedUs, 14_000);
                f.set(Col::CardGbufferUs, 3_000);
            }
            rec.frame(&f);
            match n {
                99 => {
                    rec.mark("bench start stand", 3);
                }
                // A set again inside the window, one before it.
                40 | 300 => {
                    let id = rec.intern("time_of_day_set");
                    rec.event_raw(EventKind::Setting as u16, 0, id, [0; 4], Some("12:01 -> 12:00"));
                }
                899 => {
                    rec.mark("bench end stand", 3);
                }
                _ => {}
            }
        }
        rec.set_meta("setting.time_of_day", "12:00 held");
        rec.set_meta("setting.start_at", "done: at -687.06,400.13,2.93 heading 90.0");
        pump.tick(&mut []).unwrap();
        let s = Session::open(&pump.path()).unwrap();
        let b = build(&s).unwrap();
        assert_eq!(b.id, "stand");
        assert!(b.complete);
        assert_eq!(b.frames, 800, "frames 100 to 899");
        assert_eq!(b.hitches_50ms, 1);
        assert!((b.median_ms - 20.0).abs() < 1e-9);
        assert!((b.card_ms - 15.0).abs() < 1e-9 && (b.line_ms - 8.0).abs() < 1e-9);
        assert_eq!(b.pass_frames, 300);
        assert_eq!(b.passes.iter().find(|p| p.0 == "gbuffer").unwrap().1, 3.0);
        assert_eq!(b.clock_sets_in_window, 1);
        assert_eq!(b.time_of_day, "12:00 held");
    assert_eq!(b.start_at, "done: at -687.06,400.13,2.93 heading 90.0");
        assert!(md(&b).contains("Benchmark `stand`"));
        assert!(json(&b).pretty().contains("\"hitches_50ms_per_min\""));
    }

    /// Lane rw-cardrest: the parts of the rest and of ours, by window
    /// weighted by frames; a part a window leaves out counts 0 there.
    #[test]
    fn the_parts_weigh_windows_by_their_frames() {
        let ev = |frame: u32, part: u16, us: u64, frames: u64| EventRec {
            frame,
            kind: EventKind::CardPart as u16,
            aux: part,
            p: [us, 10, 1, frames],
            ..Default::default()
        };
        // Window one (100 frames): vegetation 400 µs, upscaler 700; window
        // two (300 frames, two frames later for its second part): vegetation 800.
        let e = [ev(100, 0, 400, 100), ev(100, 10, 700, 100), ev(220, 0, 800, 300), ev(222, 1, 100, 300)];
        let parts = parts_ms(e.iter());
        let get = |n: &str| parts.iter().find(|p| p.0 == n).unwrap().1;
        assert!((get("rest_vegetation") - 0.7).abs() < 1e-9, "{parts:?}");
        assert!((get("ours_upscaler") - 0.175).abs() < 1e-9);
        assert!((get("rest_position_only") - 0.075).abs() < 1e-9);
        assert_eq!(get("ours_rt"), 0.0);
        assert_eq!(parts.len(), card_parts::NAMES.len());
        assert!(parts_ms([].iter()).is_empty());
    }

    #[test]
    fn no_marks_no_section() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::new("test-build");
        cfg.dir = dir.path().to_owned();
        let rec = Arc::new(Recorder::new(8 << 20));
        let mut pump = Pump::create(rec.clone(), cfg).unwrap();
        let mut f = FrameRec::ZERO;
        f.set(Col::FrameUs, 16_000);
        rec.frame(&f);
        pump.tick(&mut []).unwrap();
        assert_eq!(build(&Session::open(&pump.path()).unwrap()), None);
    }

    #[test]
    fn the_windows_card_clocks_are_medians() {
        use crate::payload::{pack_u16x4, pack_u32x2};
        let ev = |core: u64, memory: u64, all: u64, ours: u64| EventRec {
            kind: EventKind::CardClocks as u16,
            p: [pack_u32x2(core, 2600), pack_u32x2(memory, 2500), pack_u16x4(all, ours, 0, 0), 0],
            ..Default::default()
        };
        let e = [ev(2400, 2490, 990, 980), ev(2100, 2490, 990, 970), ev(2450, 1600, 990, 985)];
        assert_eq!(clocks(e.iter()), (3, 2400, 2490, 1.0));
        let unread = [ev(2400, 2490, 0xFFFF, 0xFFFF)];
        assert_eq!(clocks(unread.iter()), (1, 2400, 2490, -1.0));
        assert_eq!(clocks([].iter()), (0, 0, 0, -1.0));
        let b = Bench { clock_seconds: 3, core_mhz: 2400, memory_mhz: 2490, others_busy_pct: 1.0, ..Default::default() };
        assert!(md(&b).contains("Card clocks (medians of 3 s): core 2400 MHz, memory 2490 MHz, other programs' share of the 3D engine 1.0%"), "{}", md(&b));
    }
}
