//! Lane fx-report (2026-12-22, design C12 item B1): the run's scene
//! conditions, and whether two runs can be compared.
//!
//! Why: the standing "regression" from 62.4 to 54 fps (finding F17) was
//! mostly three conditions nobody held: 3.2k draws a frame against 4.4k,
//! the game's clock locked at noon against not locked, and the card timing
//! level 0 against 1; its checker found a fourth, the RAM aim entered for
//! the whole window in the later runs. No run said any of them, so the two
//! frame rates were read as build against build.
//!
//! What: [`Scene`], from event 522 `run_scene` (the GPU crate's `sysload`,
//! once a second: the game's clock and its lock, the card timing level, the
//! RAM aim) and from the frames' own draws column, over the benchmark
//! window when the run marked one, else over the game's frames. `run_scene`
//! (detector 412) says it in every report; [`differ`] is what
//! `report --compare` refuses on ([`crate::report::compare`]).

use super::conditions::Conditions;
use super::{Severity, Source, Verdict, View};
use crate::payload::unpack_u32x2;
use crate::schema::{Col, EventKind, EventRec, FrameRec};

/// Draws a frame may differ by this share of the baseline's.
pub const DRAWS_SHARE: f64 = 0.10;
/// The benchmark windows' lengths may differ by this share.
pub const WINDOW_SHARE: f64 = 0.20;
/// The game's clocks may differ by this many hours.
pub const CLOCK_HOURS: u32 = 1;
/// A run was over its RAM aim when this share of its seconds or more were.
pub const AIM_OVER_SHARE: f64 = 0.10;
/// The fast cores' measured clocks may differ by this share.
pub const CPU_CLOCK_SHARE: f64 = 0.05;

/// A run's scene conditions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scene {
    /// Seconds of `run_scene` events read (0: a session from before them).
    pub seconds: u64,
    /// Over the benchmark window (`MUD_BENCH_RUN`'s marks), else over all
    /// the game's frames.
    pub in_window: bool,
    /// The window's length (s of frame time; 0 without one).
    pub window_s: f64,
    /// The median draws a frame and the frames it is of (0: none).
    pub draws_median: u64,
    pub draws_frames: u64,
    /// The game's clock at the middle second (`hh * 100 + mm + 1`; 0: not
    /// read), and at the first and last second read.
    pub clock_mid: u32,
    pub clock_first: u32,
    pub clock_last: u32,
    /// The clock's lock at the last second: 0 not asked, 1 asked and not
    /// held, 2 held.
    pub lock: u8,
    /// The card timing level in force in most seconds, and whether another
    /// was in force in some.
    pub timing_level: u8,
    pub timing_mixed: bool,
    /// The RAM aim (MB; 0: off), the seconds over it, the highest level and
    /// the highest measure (MB).
    pub aim_mb: u64,
    pub aim_over_seconds: u64,
    pub aim_level_most: u8,
    pub aim_measure_most_mb: u64,
    /// The fast cores' measured clock, median MHz (event 521; 0: not
    /// measured).
    pub cpu_mhz_median: u32,
}

fn hhmm(clock: u32) -> String {
    match clock.checked_sub(1) {
        Some(c) => format!("{:02}:{:02}", c / 100, c % 100),
        None => "not read".to_string(),
    }
}

impl Scene {
    /// Of `frames` (with `counted` by place: the game's frames) and
    /// `events`, inside `window` (after the first frame number up to the
    /// second, the benchmark's marks) when there is one.
    pub fn of(frames: &[FrameRec], counted: &[bool], events: &[EventRec], window: Option<(u64, Option<u64>)>) -> Scene {
        let (first, last) = window.map_or((0, u64::MAX), |(a, b)| (a, b.unwrap_or(u64::MAX)));
        let inside = |frame: u64| window.is_none() || (frame > first && frame <= last);
        let fs: Vec<&FrameRec> = frames.iter().zip(counted).filter(|(f, c)| **c && inside(f.frame())).map(|(f, _)| f).collect();
        let mut draws: Vec<u64> = fs.iter().map(|f| f.get(Col::Draws)).filter(|&d| d > 0).collect();
        draws.sort_unstable();
        let mut s = Scene {
            in_window: window.is_some(),
            window_s: if window.is_some() { fs.iter().map(|f| f.get(Col::FrameUs)).sum::<u64>() as f64 / 1e6 } else { 0.0 },
            draws_frames: draws.len() as u64,
            draws_median: draws.get(draws.len() / 2).copied().unwrap_or(0),
            ..Scene::default()
        };
        let of_kind = |kind: EventKind| events.iter().filter(move |e| e.kind == kind as u16 && inside(u64::from(e.frame)));
        s.cpu_mhz_median = Conditions::of(of_kind(EventKind::SysLoad)).map_or(0, |c| c.pcore_mhz_median);
        let seconds: Vec<&EventRec> = of_kind(EventKind::RunScene).collect();
        s.seconds = seconds.len() as u64;
        let mut levels = [0u64; 3];
        let clocks: Vec<u32> = seconds.iter().map(|e| unpack_u32x2(e.p[0])[0] as u32).filter(|&c| c > 0).collect();
        for e in &seconds {
            let [_, lock] = unpack_u32x2(e.p[0]);
            let [level, _] = unpack_u32x2(e.p[1]);
            let [aim_level, aim_mb] = unpack_u32x2(e.p[2]);
            let [measure_mb, _] = unpack_u32x2(e.p[3]);
            s.lock = lock.min(2) as u8;
            levels[level.min(2) as usize] += 1;
            s.aim_mb = aim_mb;
            s.aim_over_seconds += u64::from(aim_level > 0);
            s.aim_level_most = s.aim_level_most.max(aim_level.min(255) as u8);
            s.aim_measure_most_mb = s.aim_measure_most_mb.max(measure_mb);
        }
        s.timing_level = (0..3).max_by_key(|&l| (levels[l], std::cmp::Reverse(l))).unwrap_or(0) as u8;
        s.timing_mixed = levels.iter().filter(|&&n| n > 0).count() > 1;
        s.clock_first = clocks.first().copied().unwrap_or(0);
        s.clock_last = clocks.last().copied().unwrap_or(0);
        s.clock_mid = clocks.get(clocks.len() / 2).copied().unwrap_or(0);
        s
    }

    /// Of a view (the detector's): the benchmark window by the session's
    /// marks when the view is a session's.
    pub fn of_view(view: &View<'_>) -> Scene {
        let window = match view.source {
            Source::Session(s) => crate::report::bench::window(s).map(|(_, a, b)| (a, b)),
            _ => None,
        };
        Scene::of(view.frames, &crate::report::counted_mask(view.frames), view.events, window)
    }

    /// Whether anything of the scene is known.
    pub fn known(&self) -> bool {
        self.seconds > 0 || self.draws_frames > 0
    }

    /// Whether the run was over its RAM aim ([`AIM_OVER_SHARE`] of its
    /// seconds or more).
    pub fn over_aim(&self) -> bool {
        self.aim_over_seconds > 0 && self.aim_over_seconds as f64 >= AIM_OVER_SHARE * self.seconds as f64
    }

    fn lock_text(&self) -> &'static str {
        match self.lock {
            0 => "not locked",
            1 => "lock asked, not held",
            _ => "locked",
        }
    }

    /// One line: `4,430 draws a frame (median over the benchmark window,
    /// 60.0 s) · game clock 12:00 locked · card timing level 1 · RAM aim
    /// 19000 MB: over it 58 of 60 s, level 3 at most, 21200 MB at most`.
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if self.draws_frames > 0 {
            let over = if self.in_window { format!("the benchmark window, {:.1} s", self.window_s) } else { "the game's frames".to_string() };
            parts.push(format!("{} draws a frame (median over {over})", self.draws_median));
        } else {
            parts.push("draws a frame not recorded".to_string());
        }
        if self.seconds == 0 {
            parts.push("game clock, card timing level and RAM aim not recorded (a session from before event 522)".to_string());
            return parts.join(" · ");
        }
        parts.push(if self.clock_mid == 0 {
            format!("game clock not read, {}", self.lock_text())
        } else if self.lock == 2 || self.clock_first == self.clock_last {
            format!("game clock {} {}", hhmm(self.clock_mid), self.lock_text())
        } else {
            format!("game clock {} to {}, {}", hhmm(self.clock_first), hhmm(self.clock_last), self.lock_text())
        });
        parts.push(format!("card timing level {}{}", self.timing_level, if self.timing_mixed { " (not the same all run)" } else { "" }));
        parts.push(if self.aim_mb == 0 {
            "RAM aim off".to_string()
        } else if self.aim_over_seconds == 0 {
            format!("RAM aim {} MB: not entered ({} MB at most)", self.aim_mb, self.aim_measure_most_mb)
        } else {
            format!(
                "RAM aim {} MB: over it {} of {} s, level {} at most, {} MB at most",
                self.aim_mb, self.aim_over_seconds, self.seconds, self.aim_level_most, self.aim_measure_most_mb
            )
        });
        parts.join(" · ")
    }
}

/// Whether B can be compared with the baseline A.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Match {
    /// Why not (empty: comparable as far as checked).
    pub reasons: Vec<String>,
    /// Conditions that could not be checked (one side did not record them).
    pub unchecked: Vec<String>,
}

impl Match {
    pub fn comparable(&self) -> bool {
        self.reasons.is_empty()
    }

    /// The report's line: `Comparable with the baseline (A): yes` or `NOT
    /// COMPARABLE with the baseline (A): <reasons>. …`.
    pub fn line(&self) -> String {
        let mut s = if self.comparable() {
            "Comparable with the baseline (A): yes".to_string()
        } else {
            format!(
                "NOT COMPARABLE with the baseline (A): {}. The differences between the two runs are not judged: run again under the baseline's conditions",
                self.reasons.join("; ")
            )
        };
        if !self.unchecked.is_empty() {
            s.push_str(&format!(". Not checked: {}", self.unchecked.join("; ")));
        }
        s
    }
}

fn pct(a: f64, b: f64) -> f64 {
    (b - a) / a * 100.0
}

/// B against the baseline A: every condition that differs.
pub fn differ(a: &Scene, b: &Scene) -> Match {
    let mut m = Match::default();
    // The draws a frame (the frames' own column: old sessions have it too).
    if a.draws_frames > 0 && b.draws_frames > 0 && a.draws_median > 0 {
        let (x, y) = (a.draws_median as f64, b.draws_median as f64);
        if (y - x).abs() > DRAWS_SHARE * x {
            m.reasons.push(format!(
                "the scenes differ: {} draws a frame in A, {} in B ({:+.0}%, at most ±{:.0}%)",
                a.draws_median,
                b.draws_median,
                pct(x, y),
                DRAWS_SHARE * 100.0
            ));
        }
    } else {
        m.unchecked.push("the draws a frame (not recorded in both)".into());
    }
    // The benchmark window.
    match (a.in_window, b.in_window) {
        (true, true) if (b.window_s - a.window_s).abs() > WINDOW_SHARE * a.window_s => m.reasons.push(format!(
            "the benchmark windows differ: {:.0} s in A, {:.0} s in B (at most ±{:.0}%)",
            a.window_s,
            b.window_s,
            WINDOW_SHARE * 100.0
        )),
        (true, false) => m.reasons.push("A is a benchmark window, B is a whole run without one".into()),
        (false, true) => m.reasons.push("B is a benchmark window, A is a whole run without one".into()),
        _ => {}
    }
    // The fast cores' measured clock.
    if a.cpu_mhz_median > 0 && b.cpu_mhz_median > 0 {
        let (x, y) = (f64::from(a.cpu_mhz_median), f64::from(b.cpu_mhz_median));
        if (y - x).abs() > CPU_CLOCK_SHARE * x {
            m.reasons.push(format!(
                "the fast cores' clock differs: {:.2} GHz in A, {:.2} in B ({:+.0}%, at most ±{:.0}%)",
                x / 1000.0,
                y / 1000.0,
                pct(x, y),
                CPU_CLOCK_SHARE * 100.0
            ));
        }
    } else {
        m.unchecked.push("the fast cores' clock (not measured in both)".into());
    }
    if a.seconds == 0 || b.seconds == 0 {
        let which = match (a.seconds == 0, b.seconds == 0) {
            (true, true) => "either run",
            (true, false) => "A",
            _ => "B",
        };
        m.unchecked.push(format!("the game clock and its lock, the card timing level, the RAM aim (no scene record in {which}: a session from before event 522)"));
        return m;
    }
    // The game's clock and its lock.
    if (a.lock == 2) != (b.lock == 2) {
        m.reasons.push(format!("the game clock's lock differs: {} in A ({}), {} in B ({})", a.lock_text(), hhmm(a.clock_mid), b.lock_text(), hhmm(b.clock_mid)));
    } else if a.clock_mid > 0 && b.clock_mid > 0 {
        let apart = minutes_apart(a.clock_mid, b.clock_mid);
        if apart > CLOCK_HOURS * 60 {
            m.reasons.push(format!("the game clocks differ by over {CLOCK_HOURS} h: {} in A, {} in B", hhmm(a.clock_mid), hhmm(b.clock_mid)));
        }
    } else {
        m.unchecked.push("the game clock's hour (not read in both)".into());
    }
    // The card timing level.
    if a.timing_level != b.timing_level {
        m.reasons.push(format!("the card timing level differs: {} in A, {} in B", a.timing_level, b.timing_level));
    } else if a.timing_mixed || b.timing_mixed {
        m.reasons.push(format!("the card timing level was not the same all run in {}", if a.timing_mixed { "A" } else { "B" }));
    }
    // The RAM aim.
    let aim = |s: &Scene| format!("{} of {} s over its aim of {} MB, level {} at most", s.aim_over_seconds, s.seconds, s.aim_mb, s.aim_level_most);
    if a.over_aim() != b.over_aim() {
        m.reasons.push(format!("the RAM aim was entered in one run only: A {}; B {}", aim(a), aim(b)));
    } else if a.over_aim() && a.aim_level_most != b.aim_level_most {
        m.reasons.push(format!("the RAM aim's level differs: A {}; B {}", aim(a), aim(b)));
    }
    m
}

/// Minutes between two clocks (`hh * 100 + mm + 1`), the short way round
/// the day.
fn minutes_apart(a: u32, b: u32) -> u32 {
    let minutes = |c: u32| (c - 1) / 100 * 60 + (c - 1) % 100;
    let d = minutes(a).abs_diff(minutes(b)) % (24 * 60);
    d.min(24 * 60 - d)
}

/// The run's scene as one Info verdict (none when nothing of it is known).
pub fn run_scene(view: &View<'_>) -> Vec<Verdict> {
    let s = Scene::of_view(view);
    if !s.known() {
        return Vec::new();
    }
    let mut v = Verdict::new(
        Severity::Info,
        format!(
            "the run's scene: {} draws a frame, game clock {}, card timing level {}, RAM aim {}",
            s.draws_median,
            if s.seconds == 0 { "not recorded" } else { s.lock_text() },
            if s.seconds == 0 { "not recorded".to_string() } else { s.timing_level.to_string() },
            if s.seconds == 0 {
                "not recorded"
            } else if s.aim_mb == 0 {
                "off"
            } else if s.over_aim() {
                "entered"
            } else {
                "not entered"
            }
        ),
    );
    v.what = s.text();
    v.cause = "the conditions a frame rate depends on beside the build: compare runs only where they match (report --compare checks them and refuses otherwise)".into();
    v.confidence = 0.9;
    let events: Vec<&EventRec> = view.events_of(EventKind::RunScene).collect();
    if let (Some(a), Some(b)) = (events.first(), events.last()) {
        v.frames = (u64::from(a.frame), u64::from(b.frame));
        v.us = (a.us, b.us);
    }
    if s.seconds > 0 && s.lock != 2 {
        v.next.push("for a run to compare: lock the game's clock (MUD_TIME_OF_DAY=12:00), so the light is the same every run".into());
    }
    if s.over_aim() {
        v.next.push(format!(
            "the process was over its RAM aim of {} MB for {} of {} s (the PC memory caches kept less): a baseline run needs the aim not entered (MUD_RAM_AIM_MB above the measure of {} MB)",
            s.aim_mb, s.aim_over_seconds, s.seconds, s.aim_measure_most_mb
        ));
    }
    if s.seconds > 0 && s.timing_level > 0 {
        v.next.push(format!("card timing level {} was in force: its cost is in this run's frame rate; compare only with runs at the same level", s.timing_level));
    }
    if s.seconds == 0 {
        v.missing.push("event 522 run_scene (the game clock and its lock, the card timing level, the RAM aim): a session from before it".into());
    }
    v.key = "measure:run_scene".into();
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::pack_u32x2;

    /// A run: `seconds` of 60 frames each with `draws` a frame; the clock
    /// (`hh * 100 + mm + 1`) and lock, the timing level, the aim's level.
    fn run(seconds: u64, draws: u64, clock: u64, lock: u64, level: u64, aim_level: u64) -> (Vec<FrameRec>, Vec<EventRec>) {
        let frames = (0..seconds * 60)
            .map(|n| {
                let mut f = FrameRec::ZERO;
                f.set(Col::Frame, n + 1);
                f.set(Col::TimeUs, (n + 1) * 16_000);
                f.set(Col::FrameUs, 16_000);
                f.set(Col::Draws, draws + n % 3);
                f
            })
            .collect();
        let events = (1..=seconds)
            .flat_map(|n| {
                let e = EventRec { id: n, us: n * 1_000_000, frame: (n * 60) as u32, ..Default::default() };
                [
                    EventRec {
                        kind: EventKind::RunScene as u16,
                        p: [pack_u32x2(clock, lock), pack_u32x2(level, level), pack_u32x2(aim_level, 19_000), pack_u32x2(18_000 + aim_level * 1100, 0)],
                        ..e
                    },
                    EventRec {
                        kind: EventKind::SysLoad as u16,
                        aux: 1,
                        p: [pack_u32x2(5600, 5600), pack_u32x2(1, 0), pack_u32x2(20, 380), pack_u32x2(400, 1000)],
                        ..e
                    },
                ]
            })
            .collect();
        (frames, events)
    }

    fn scene(r: &(Vec<FrameRec>, Vec<EventRec>)) -> Scene {
        Scene::of(&r.0, &vec![true; r.0.len()], &r.1, None)
    }

    #[test]
    fn the_scene_is_read_and_said() {
        let r = run(60, 4430, 1201, 2, 1, 3);
        let s = scene(&r);
        assert_eq!((s.seconds, s.draws_median, s.lock, s.timing_level, s.timing_mixed), (60, 4431, 2, 1, false));
        assert_eq!((s.aim_mb, s.aim_over_seconds, s.aim_level_most, s.aim_measure_most_mb, s.cpu_mhz_median), (19_000, 60, 3, 21_300, 5600));
        assert_eq!(
            s.text(),
            "4431 draws a frame (median over the game's frames) · game clock 12:00 locked · card timing level 1 · RAM aim 19000 MB: over it 60 of 60 s, level 3 at most, 21300 MB at most"
        );
        let view = View { frames: &r.0, events: &r.1, history: &[], source: Source::None, online: false };
        let v = run_scene(&view);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].severity, Severity::Info);
        assert_eq!(v[0].title, "the run's scene: 4431 draws a frame, game clock locked, card timing level 1, RAM aim entered");
        assert_eq!(v[0].next.len(), 2, "{:?}", v[0].next);
        // Not locked, timing off, the aim not entered.
        let r = run(60, 3200, 931, 0, 0, 0);
        let s = scene(&r);
        assert_eq!(s.text(), "3201 draws a frame (median over the game's frames) · game clock 09:30 not locked · card timing level 0 · RAM aim 19000 MB: not entered (18000 MB at most)");
        // Nothing known: no verdict.
        assert!(run_scene(&View { frames: &[], events: &[], history: &[], source: Source::None, online: false }).is_empty());
    }

    #[test]
    fn the_window_bounds_the_scene() {
        // Seconds 21-50 are the window (frames 1201..=3000): its draws, its seconds.
        let mut r = run(60, 3200, 1201, 2, 0, 0);
        for f in r.0.iter_mut().filter(|f| f.frame() > 1200 && f.frame() <= 3000) {
            f.set(Col::Draws, 4400);
        }
        let s = Scene::of(&r.0, &vec![true; r.0.len()], &r.1, Some((1200, Some(3000))));
        assert_eq!((s.in_window, s.draws_median, s.draws_frames, s.seconds), (true, 4400, 1800, 30));
        assert!((s.window_s - 28.8).abs() < 1e-9);
        assert!(s.text().starts_with("4400 draws a frame (median over the benchmark window, 28.8 s)"), "{}", s.text());
        // Frames not the game's (loading, our menu) are left out.
        let mut counted = vec![true; r.0.len()];
        counted[1200..3000].fill(false);
        assert_eq!(Scene::of(&r.0, &counted, &r.1, None).draws_median, 3201);
    }

    #[test]
    fn equal_conditions_compare() {
        let (a, b) = (scene(&run(60, 4430, 1201, 2, 0, 0)), scene(&run(60, 4600, 1201, 2, 0, 0)));
        let m = differ(&a, &b);
        assert!(m.comparable() && m.unchecked.is_empty(), "{m:?}");
        assert_eq!(m.line(), "Comparable with the baseline (A): yes");
    }

    #[test]
    fn each_condition_alone_refuses() {
        let base = || run(60, 4000, 1201, 2, 0, 0);
        let a = scene(&base());
        let one = |b: &Scene| {
            let m = differ(&a, b);
            assert_eq!(m.reasons.len(), 1, "{m:?}");
            m.reasons[0].clone()
        };
        // Draws: within 10% compares, beyond does not (both ways).
        assert!(differ(&a, &scene(&run(60, 4395, 1201, 2, 0, 0))).comparable());
        assert!(differ(&a, &scene(&run(60, 3605, 1201, 2, 0, 0))).comparable());
        assert_eq!(one(&scene(&run(60, 5520, 1201, 2, 0, 0))), "the scenes differ: 4001 draws a frame in A, 5521 in B (+38%, at most ±10%)");
        assert!(one(&scene(&run(60, 3500, 1201, 2, 0, 0))).starts_with("the scenes differ"));
        // The lock.
        assert_eq!(one(&scene(&run(60, 4000, 1201, 0, 0, 0))), "the game clock's lock differs: locked in A (12:00), not locked in B (12:00)");
        assert!(one(&scene(&run(60, 4000, 1201, 1, 0, 0))).contains("lock asked, not held in B"));
        // Locked both, at hours over 1 apart (and within 1 h: fine; round midnight too).
        assert_eq!(one(&scene(&run(60, 4000, 1401, 2, 0, 0))), "the game clocks differ by over 1 h: 12:00 in A, 14:00 in B");
        assert!(differ(&a, &scene(&run(60, 4000, 1301, 2, 0, 0))).comparable());
        assert_eq!(minutes_apart(2331, 31), 60);
        assert_eq!(minutes_apart(1, 2360), 1);
        // The card timing level.
        assert_eq!(one(&scene(&run(60, 4000, 1201, 2, 1, 0))), "the card timing level differs: 0 in A, 1 in B");
        // The RAM aim.
        assert_eq!(
            one(&scene(&run(60, 4000, 1201, 2, 0, 3))),
            "the RAM aim was entered in one run only: A 0 of 60 s over its aim of 19000 MB, level 0 at most; B 60 of 60 s over its aim of 19000 MB, level 3 at most"
        );
        // The fast cores' measured clock.
        let mut slow = base();
        for e in slow.1.iter_mut().filter(|e| e.kind == EventKind::SysLoad as u16) {
            e.p[0] = pack_u32x2(4300, 4300);
        }
        assert_eq!(one(&scene(&slow)), "the fast cores' clock differs: 5.60 GHz in A, 4.30 in B (-23%, at most ±5%)");
        // The benchmark window.
        let r = base();
        let windowed = |last: u64| Scene::of(&r.0, &vec![true; r.0.len()], &r.1, Some((600, Some(last))));
        assert_eq!(one(&windowed(3000)), "B is a benchmark window, A is a whole run without one");
        let m = differ(&windowed(3000), &windowed(1800));
        assert_eq!(m.reasons, vec!["the benchmark windows differ: 38 s in A, 19 s in B (at most ±20%)".to_string()]);
        assert!(differ(&windowed(3000), &windowed(2700)).comparable());
    }

    #[test]
    fn all_changed_names_every_reason() {
        let a = scene(&run(60, 3200, 1201, 2, 0, 0));
        let mut r = run(60, 4430, 1731, 0, 1, 3);
        for e in r.1.iter_mut().filter(|e| e.kind == EventKind::SysLoad as u16) {
            e.p[0] = pack_u32x2(4300, 4300);
        }
        let m = differ(&a, &scene(&r));
        assert_eq!(m.reasons.len(), 5, "{m:?}");
        let line = m.line();
        assert!(line.starts_with("NOT COMPARABLE with the baseline (A): the scenes differ: 3201 draws a frame in A, 4431 in B (+38%"), "{line}");
        for part in ["the fast cores' clock differs", "the game clock's lock differs", "the card timing level differs: 0 in A, 1 in B", "the RAM aim was entered in one run only", "are not judged"] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }

    #[test]
    fn a_session_without_the_record_is_checked_by_its_draws_only() {
        let mut old = run(60, 4430, 1201, 2, 0, 0);
        old.1.clear();
        let b = scene(&run(60, 4430, 1201, 0, 1, 3));
        let m = differ(&scene(&old), &b);
        assert!(m.comparable());
        assert_eq!(m.unchecked.len(), 2, "{m:?}");
        assert!(m.line().contains("Not checked: the fast cores' clock (not measured in both); the game clock and its lock, the card timing level, the RAM aim (no scene record in A"), "{}", m.line());
        assert!(scene(&old).text().ends_with("not recorded (a session from before event 522)"));
        // Its draws still refuse.
        let mut old = run(60, 3200, 1201, 2, 0, 0);
        old.1.clear();
        assert!(!differ(&scene(&old), &b).comparable());
    }
}
