//! The report's A/B section (lane bb-ab, 2026-12-18): a run with
//! `MUD_AB=<seconds>,<SWITCH>[,<SWITCH>..]` turns its switches on and off
//! within the run (the GPU crate's `ab`); this splits the game frames by the
//! combination of switches on, leaving out the first [`SKIP_US`] after each
//! flip, and puts the combinations side by side: frames, fps, 1% low, frame
//! time percentiles, card and line time, hitches, memory, and the lane
//! columns that differ most.
//!
//! Where the phases come from, best first: the `ab_phase` column (each frame
//! carries its phase), the `ab_phase` events (code 200: each phase's start),
//! else derived from the `MUD_AB` switch and the time since the first frame
//! (sessions recorded before both existed; the engine begins phase 0 at the
//! first present, and the first frame record is made at it).

use super::{Hitch, at};
use crate::read::Session;
use crate::schema::{Col, EventKind, FrameRec, RESERVED_COLS, ab_phase, flags, ui_only};
use std::collections::HashSet;
use std::fmt::Write;

/// Left out after each flip: the switch's effect settling (2 s).
pub const SKIP_US: u64 = 2_000_000;
/// Lane columns listed: those that differ most between the combinations.
pub const TOP_LANES: usize = 10;
/// A lane column's change is listed from this many standard errors of the
/// difference of the means (the frames' own noise) on.
pub const SIGNIFICANT: f64 = 3.0;

/// Where the phases were read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The frames' `ab_phase` column.
    Column,
    /// The `ab_phase` events.
    Events,
    /// The `MUD_AB` switch and the time (older sessions).
    Derived,
}

impl Source {
    pub fn text(self) -> &'static str {
        match self {
            Source::Column => "the frames' ab_phase column",
            Source::Events => "the ab_phase events",
            Source::Derived => "derived from the MUD_AB setting and the time since the first frame (the session predates the ab_phase column)",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Source::Column => "column",
            Source::Events => "events",
            Source::Derived => "derived",
        }
    }
}

/// One phase: its number, its switches, its span in session µs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub number: u64,
    pub bits: u32,
    pub start_us: u64,
    pub end_us: u64,
}

/// The numbers of one combination of switches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub bits: u32,
    /// `MUD_X on, MUD_Y off`.
    pub label: String,
    /// Phases with game frames counted.
    pub phases: u64,
    pub frames: u64,
    pub seconds: f64,
    pub mean_fps: f64,
    pub low1_fps: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p99_ms: f64,
    /// Plan item M-1 (lane m-report): the best and worst 5-s window's fps,
    /// smoothness (mean and p99 of |frame(n) - frame(n-1)|, ms); [`super::feel`].
    pub best5_fps: f64,
    pub worst5_fps: f64,
    pub jump_mean_ms: f64,
    pub jump_p99_ms: f64,
    /// Means a frame.
    pub card_ms: f64,
    pub line_work_ms: f64,
    pub hitches: u64,
    /// Medians over the counted frames that record them (0: none).
    pub vram_median: u64,
    pub ram_median: u64,
    /// Design D04 (the lows toolkit): frames over 18.2 ms and 20.0 ms, percent.
    pub over_18_2_pct: f64,
    pub over_20_pct: f64,
    /// The class with the most frames in this side's 0.1% lows (the main
    /// table's sides only; `None` elsewhere or without slow frames).
    pub low01_top_class: Option<crate::detect::slow::SlowClass>,
}

/// A lane column's mean a frame on each side ([`AbReport::sides`]' order).
#[derive(Clone, Debug, PartialEq)]
pub struct LaneDiff {
    pub name: &'static str,
    pub unit: &'static str,
    pub means: Vec<f64>,
    /// The largest change against the first side (all off), as a share of
    /// the larger of the two (0 to 1; the ranking), of the changes past
    /// [`SIGNIFICANT`] standard errors.
    pub change: f64,
}

impl LaneDiff {
    /// Side `i` against the first, in percent (`None` when the first is 0).
    pub fn pct(&self, i: usize) -> Option<f64> {
        let a = self.means[0];
        (a.abs() > 1e-12).then(|| (self.means[i] - a) / a.abs() * 100.0)
    }
}

/// One phase's own numbers (2026-12-19): [`Side`] over its counted frames
/// (the first [`SKIP_US`] left out), `label` empty.
#[derive(Clone, Debug, PartialEq)]
pub struct PhaseStats {
    pub number: u64,
    pub stats: Side,
}

/// A difference on over off over the pairs of phases (2026-12-19): their
/// mean, standard deviation and a 95% interval of the mean (Student's t over
/// `n - 1` degrees of freedom; none from one pair).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Diff {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub lo: f64,
    pub hi: f64,
}

/// Student's t at 97.5% for `df` degrees of freedom (1.96 from 61 on).
fn t975(df: usize) -> f64 {
    const T: [f64; 30] = [
        12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145, 2.131, 2.120, 2.110, 2.101,
        2.093, 2.086, 2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042,
    ];
    match df {
        0 => f64::NAN,
        1..=30 => T[df - 1],
        31..=60 => 2.000,
        _ => 1.960,
    }
}

impl Diff {
    /// Over `xs` (one difference a pair).
    pub fn of(xs: &[f64]) -> Diff {
        let n = xs.len();
        if n == 0 {
            return Diff::default();
        }
        let mean = xs.iter().sum::<f64>() / n as f64;
        if n == 1 {
            return Diff { n, mean, sd: 0.0, lo: f64::NAN, hi: f64::NAN };
        }
        let sd = (xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt();
        let half = t975(n - 1) * sd / (n as f64).sqrt();
        Diff { n, mean, sd, lo: mean - half, hi: mean + half }
    }

    /// Whether the interval leaves 0 out.
    pub fn clear(&self) -> bool {
        self.lo.is_finite() && (self.lo > 0.0 || self.hi < 0.0)
    }
}

/// A pair of phases: the same other switches, switch n off then on (phase
/// m with bit n clear and phase m + 2^n, the same round of combinations).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub off_phase: u64,
    pub on_phase: u64,
    /// On minus off.
    pub fps: f64,
    pub low1_fps: f64,
    pub card_ms: f64,
    pub line_work_ms: f64,
}

/// One switch (or group token) of `MUD_AB` on against off (2026-12-19):
/// all frames of the phases with it on, those with it off, pooled; and the
/// pairs' differences with their spread.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub switch: String,
    pub bit: u32,
    pub on: Side,
    pub off: Side,
    pub pairs: Vec<Pair>,
    pub fps: Diff,
    pub low1_fps: Diff,
    pub card_ms: Diff,
    pub line_work_ms: Diff,
}

/// The pairs of switch `bit` among `phases` (those with counted frames).
fn pairs(phases: &[PhaseStats], bit: u32) -> Vec<Pair> {
    let step = 1u64 << bit;
    phases
        .iter()
        .filter(|p| p.stats.bits >> bit & 1 == 0)
        .filter_map(|off| {
            let on = phases.iter().find(|p| p.number == off.number + step && p.stats.bits == off.stats.bits | 1 << bit)?;
            let (a, b) = (&off.stats, &on.stats);
            Some(Pair {
                off_phase: off.number,
                on_phase: on.number,
                fps: b.mean_fps - a.mean_fps,
                low1_fps: b.low1_fps - a.low1_fps,
                card_ms: b.card_ms - a.card_ms,
                line_work_ms: b.line_work_ms - a.line_work_ms,
            })
        })
        .collect()
}

/// The A/B section.
#[derive(Clone, Debug, PartialEq)]
pub struct AbReport {
    /// `MUD_AB`'s value (empty: not known).
    pub spec: String,
    pub period_s: f64,
    pub switches: Vec<String>,
    pub source: Source,
    pub skip_s: f64,
    pub spans: Vec<Span>,
    /// By combination (bits ascending: all off first), those with frames.
    pub sides: Vec<Side>,
    pub lanes: Vec<LaneDiff>,
    /// The benchmark window the frames were limited to (`MUD_BENCH_RUN`'s
    /// marks: after the start's frame, up to the end's; `None`: no window,
    /// the whole session).
    pub window: Option<(u64, Option<u64>)>,
    /// Each phase with counted frames, by number.
    pub phase_stats: Vec<PhaseStats>,
    /// Each switch (or group token) on against off.
    pub effects: Vec<Effect>,
    /// Frames flagged LOADING counted as game frames: their window drew as
    /// the world does ([`ui_only::world_frames`]).
    pub world_loading: u64,
}

/// `MUD_AB`'s value: seconds and switches (the GPU crate's own rule).
pub fn parse(text: &str) -> Option<(f64, Vec<String>)> {
    let mut parts = text.split(',').map(str::trim);
    let seconds = parts.next()?.parse::<f64>().ok().filter(|s| *s > 1.0)?;
    let switches: Vec<String> = parts.filter(|s| !s.is_empty()).map(str::to_string).collect();
    (!switches.is_empty() && switches.len() <= 8).then_some((seconds, switches))
}

/// What `bits` says of each switch: `MUD_X on, MUD_Y off`.
pub fn label(switches: &[String], bits: u32) -> String {
    if switches.is_empty() {
        return format!("bits {bits}");
    }
    switches.iter().enumerate().map(|(n, s)| format!("{s} {}", if bits >> n & 1 != 0 { "on" } else { "off" })).collect::<Vec<_>>().join(", ")
}

/// The spans from the column: each run of one word.
fn from_column(frames: &[FrameRec]) -> Vec<Span> {
    let mut v: Vec<Span> = Vec::new();
    let mut last = 0;
    for f in frames {
        let word = f.get(Col::AbPhase);
        let Some((number, bits)) = ab_phase::unpack(word) else {
            last = 0;
            continue;
        };
        if word != last {
            if let Some(s) = v.last_mut() {
                s.end_us = s.end_us.min(f.time_us());
            }
            v.push(Span { number, bits, start_us: f.time_us(), end_us: u64::MAX });
        }
        last = word;
    }
    v
}

/// The spans from the events: each starts at the first frame recorded after
/// its event (as the column would; the event's own time if none).
fn from_events(s: &Session) -> Vec<Span> {
    let frames = s.frames();
    let mut v: Vec<Span> = Vec::new();
    for e in s.events_of(EventKind::AbPhase) {
        let next = frames.partition_point(|f| f.frame() <= u64::from(e.frame));
        let start = frames.get(next).map_or(e.us, FrameRec::time_us);
        if let Some(s) = v.last_mut() {
            s.end_us = start;
        }
        v.push(Span { number: e.p[0], bits: e.p[2] as u32, start_us: start, end_us: u64::MAX });
    }
    v
}

/// The spans from `MUD_AB` and the time: phase n from the first frame's
/// time plus n periods.
fn derived(frames: &[FrameRec], seconds: f64, switches: usize) -> Vec<Span> {
    let (Some(first), Some(last)) = (frames.first(), frames.last()) else { return Vec::new() };
    let (t0, end) = (first.time_us(), last.time_us());
    let period = (seconds * 1e6) as u64;
    if period == 0 {
        return Vec::new();
    }
    let combos = 1u64 << switches;
    (0..=(end - t0) / period)
        .map(|n| Span {
            number: n,
            bits: (n % combos) as u32,
            start_us: t0 + n * period,
            end_us: t0 + (n + 1) * period,
        })
        .collect()
}

/// `MUD_AB`'s value of a session: its switches, else its settings.
pub fn spec_of(s: &Session) -> Option<String> {
    s.header
        .switches
        .iter()
        .find(|(k, _)| k == "MUD_AB")
        .map(|(_, v)| v.clone())
        .or_else(|| s.meta_value("setting.MUD_AB").map(str::to_owned))
}

/// The phases of a session and where they came from (`None`: no `MUD_AB`).
pub fn spans(s: &Session) -> Option<(Vec<Span>, Source)> {
    let col = from_column(s.frames());
    if !col.is_empty() {
        return Some((col, Source::Column));
    }
    let ev = from_events(s);
    if !ev.is_empty() {
        return Some((ev, Source::Events));
    }
    let (seconds, switches) = parse(&spec_of(s)?)?;
    let d = derived(s.frames(), seconds, switches.len());
    (!d.is_empty()).then_some((d, Source::Derived))
}

/// The lane columns (the schema's reserved blocks, by lane).
fn lane_cols() -> Vec<Col> {
    let mut v = Vec::new();
    for (_, first, last) in RESERVED_COLS {
        for i in first.index()..=last.index() {
            if let Some(c) = Col::from_index(i)
                && !v.contains(&c)
            {
                v.push(c);
            }
        }
    }
    v
}

fn median(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    at(&v, 0.5)
}

fn side(bits: u32, label: String, phases: u64, fs: &[&FrameRec], hitch_frames: &HashSet<u64>) -> Side {
    let mut times: Vec<u64> = fs.iter().map(|f| f.get(Col::FrameUs)).collect();
    let n = times.len().max(1) as f64;
    let total: u64 = times.iter().sum();
    times.sort_unstable();
    let ms = |us: u64| us as f64 / 1000.0;
    let mean_us = total as f64 / n;
    let p99 = at(&times, 0.99);
    let cl = fs.iter().any(|f| f.get(Col::RamCommitLessCard) > 0);
    let ram_col = if cl { Col::RamCommitLessCard } else { Col::RamPrivate };
    let feel = super::feel::of(fs);
    Side {
        bits,
        label,
        phases,
        frames: fs.len() as u64,
        seconds: total as f64 / 1e6,
        mean_fps: if mean_us > 0.0 { 1e6 / mean_us } else { 0.0 },
        low1_fps: if p99 > 0 { 1e6 / p99 as f64 } else { 0.0 },
        p50_ms: ms(at(&times, 0.5)),
        p90_ms: ms(at(&times, 0.9)),
        p99_ms: ms(p99),
        best5_fps: feel.best5_fps,
        worst5_fps: feel.worst5_fps,
        jump_mean_ms: feel.jump_mean_ms,
        jump_p99_ms: feel.jump_p99_ms,
        card_ms: fs.iter().map(|f| f.get(Col::CardUs)).sum::<u64>() as f64 / n / 1000.0,
        line_work_ms: fs.iter().map(|f| f.get(Col::LineWorkUs)).sum::<u64>() as f64 / n / 1000.0,
        hitches: fs.iter().filter(|f| hitch_frames.contains(&f.frame())).count() as u64,
        vram_median: median(fs.iter().map(|f| f.get(Col::VramInUse)).filter(|b| *b > 0).collect()),
        ram_median: median(fs.iter().map(|f| f.get(ram_col)).filter(|b| *b > 0).collect()),
        over_18_2_pct: times.iter().filter(|t| **t > crate::detect::slow::SLOW_US).count() as f64 * 100.0 / n,
        over_20_pct: times.iter().filter(|t| **t > crate::detect::slow::FALLBACK_US).count() as f64 * 100.0 / n,
        low01_top_class: None,
    }
}

/// The A/B section of a session (`None` without `MUD_AB` phases).
pub fn build(s: &Session, hitches: &[Hitch]) -> Option<AbReport> {
    let (spans, source) = spans(s)?;
    let spec = spec_of(s).unwrap_or_default();
    let (period_s, mut switches) = parse(&spec).unwrap_or((0.0, Vec::new()));
    let most_bits = spans.iter().map(|p| p.bits).max().unwrap_or(0);
    if switches.is_empty() && most_bits > 0 {
        switches = (0..32 - most_bits.leading_zeros()).map(|n| format!("switch {n}")).collect();
    }
    let hitch_frames: HashSet<u64> = hitches.iter().map(|h| h.frame).collect();
    // The counted frames of each combination, the first SKIP_US of each phase left out.
    let combos = 1usize << switches.len().max(1);
    let mut by: Vec<Vec<&FrameRec>> = vec![Vec::new(); combos.max(most_bits as usize + 1)];
    let mut phases: Vec<HashSet<u64>> = vec![HashSet::new(); by.len()];
    // (Each phase's counted frames, by its number: its bits and frames.)
    let mut by_phase: std::collections::BTreeMap<u64, (u32, Vec<&FrameRec>)> = Default::default();
    let mut k = 0;
    // (The game's frames: [`counted`]'s, and those flagged LOADING whose
    // window draws as the world does: the title's loading state read 1 under
    // world frames before 2026-12-18's fix; [`ui_only::world_frames`].)
    let world = ui_only::world_frames(s.frames());
    let mut relabelled = 0;
    // (Inside the benchmark window if a run marked one: the warm-up left out.)
    let window = super::bench::window(s).map(|(_, start, end)| (start, end));
    let inside = |f: &FrameRec| window.is_none_or(|(start, end)| f.frame() > start && end.is_none_or(|e| f.frame() <= e));
    let game = s.frames().iter().zip(&world).filter(|(f, w)| {
        // (Our menu's frames left out too; lane m-report.)
        let plain = f.get(Col::Flags) & (flags::GENERATED | flags::OUR_MENU) == 0 && f.get(Col::FrameUs) > 0;
        let loading = f.get(Col::Flags) & flags::LOADING != 0;
        plain && (!loading || **w) && inside(f)
    });
    for (f, w) in game {
        let t = f.time_us();
        while k < spans.len() && spans[k].end_us <= t {
            k += 1;
        }
        // (Frames before the first span: the next frame may still belong.)
        let Some(p) = spans.get(k).filter(|p| p.start_us <= t) else { continue };
        if t < p.start_us.saturating_add(SKIP_US) {
            continue;
        }
        by[p.bits as usize].push(f);
        phases[p.bits as usize].insert(p.number);
        by_phase.entry(p.number).or_insert_with(|| (p.bits, Vec::new())).1.push(f);
        if *w && f.get(Col::Flags) & flags::LOADING != 0 {
            relabelled += 1;
        }
    }
    let kept: Vec<usize> = (0..by.len()).filter(|&b| !by[b].is_empty()).collect();
    let mut sides: Vec<Side> =
        kept.iter().map(|&b| side(b as u32, label(&switches, b as u32), phases[b].len() as u64, &by[b], &hitch_frames)).collect();
    // (Design D04: each side's 0.1% lows labelled, its top class.)
    let side_frames: Vec<&[&FrameRec]> = kept.iter().map(|&b| by[b].as_slice()).collect();
    low01_tops(s, &mut sides, &side_frames);
    let mut lanes: Vec<LaneDiff> = lane_cols()
        .into_iter()
        .filter_map(|c| {
            // (Mean and variance a frame on each side; a change counts where it
            // stands out of the frames' noise: |difference| at least
            // [`SIGNIFICANT`] standard errors.)
            let stats: Vec<(f64, f64, f64)> = kept
                .iter()
                .map(|&b| {
                    let n = by[b].len() as f64;
                    let mean = by[b].iter().map(|f| f.get(c) as f64).sum::<f64>() / n;
                    let var = by[b].iter().map(|f| (f.get(c) as f64 - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
                    (mean, var, n)
                })
                .collect();
            let &(base, base_var, base_n) = stats.first()?;
            let change = stats[1..]
                .iter()
                .filter(|(m, v, n)| (m - base).abs() >= SIGNIFICANT * (v / n + base_var / base_n).sqrt())
                .map(|(m, _, _)| (m - base).abs() / m.abs().max(base.abs()))
                .filter(|x| x.is_finite())
                .fold(0.0, f64::max);
            let means = stats.iter().map(|s| s.0).collect();
            (change > 0.0).then(|| LaneDiff { name: c.name(), unit: c.def().unit.name(), means, change })
        })
        .collect();
    lanes.sort_by(|a, b| b.change.total_cmp(&a.change).then(a.name.cmp(b.name)));
    lanes.truncate(TOP_LANES);
    let phase_stats: Vec<PhaseStats> = by_phase
        .iter()
        .map(|(&number, (bits, fs))| PhaseStats { number, stats: side(*bits, String::new(), 1, fs, &hitch_frames) })
        .collect();
    let effects = switches
        .iter()
        .enumerate()
        .map(|(n, name)| {
            let bit = n as u32;
            // (In frame order: the lists are by combination, and with two or more
            // switches a side is several of them; end to end, the M-1 set's
            // windows and pairs would run from one phase into another.)
            let pool = |on: bool| -> Vec<&FrameRec> {
                let mut fs: Vec<&FrameRec> =
                    by.iter().enumerate().filter(|(b, _)| (*b as u32 >> bit & 1 != 0) == on).flat_map(|(_, fs)| fs.iter().copied()).collect();
                fs.sort_by_key(|f| f.frame());
                fs
            };
            let count = |on: bool| -> u64 { phases.iter().enumerate().filter(|(b, _)| (*b as u32 >> bit & 1 != 0) == on).map(|(_, p)| p.len() as u64).sum() };
            let ps = pairs(&phase_stats, bit);
            let d = |f: fn(&Pair) -> f64| Diff::of(&ps.iter().map(f).collect::<Vec<_>>());
            Effect {
                switch: name.clone(),
                bit,
                on: side(1 << bit, format!("{name} on"), count(true), &pool(true), &hitch_frames),
                off: side(0, format!("{name} off"), count(false), &pool(false), &hitch_frames),
                fps: d(|p| p.fps),
                low1_fps: d(|p| p.low1_fps),
                card_ms: d(|p| p.card_ms),
                line_work_ms: d(|p| p.line_work_ms),
                pairs: ps,
            }
        })
        .collect();
    Some(AbReport {
        spec,
        period_s,
        switches,
        source,
        skip_s: SKIP_US as f64 / 1e6,
        spans,
        sides,
        lanes,
        window,
        phase_stats,
        effects,
        world_loading: relabelled,
    })
}

/// Design D04: each side's 0.1% lows (its frames at or over its 99.9th
/// percentile) labelled by the lows toolkit, the class with the most of them.
fn low01_tops(s: &Session, sides: &mut [Side], side_frames: &[&[&FrameRec]]) {
    use crate::detect::slow::{self, SlowClass};
    let mut sets: Vec<HashSet<u64>> = Vec::with_capacity(side_frames.len());
    for fs in side_frames {
        let mut times: Vec<u64> = fs.iter().map(|f| f.get(Col::FrameUs)).collect();
        times.sort_unstable();
        let p999 = at(&times, 0.999);
        // (Only slow frames: a side whose 0.1% low makes 55 fps has no top class.)
        sets.push(fs.iter().filter(|f| f.get(Col::FrameUs) >= p999 && f.get(Col::FrameUs) > slow::SLOW_US).map(|f| f.frame()).collect());
    }
    let wanted: HashSet<u64> = sets.iter().flatten().copied().collect();
    let view = crate::detect::View { frames: s.frames(), events: s.events(), history: &[], source: crate::detect::Source::Session(s), online: false };
    let classes: std::collections::HashMap<u64, SlowClass> = slow::classes_of(&view, &wanted).into_iter().collect();
    for (side, set) in sides.iter_mut().zip(&sets) {
        let mut counts: Vec<(SlowClass, u32)> = Vec::new();
        for c in set.iter().filter_map(|f| classes.get(f)) {
            match counts.iter_mut().find(|x| x.0 == *c) {
                Some(x) => x.1 += 1,
                None => counts.push((*c, 1)),
            }
        }
        side.low01_top_class = counts.iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|x| x.0);
    }
}

/// A lane mean in a readable form.
pub fn lane_value(v: f64, unit: &str) -> String {
    match unit {
        "bytes" if v.abs() >= (1u64 << 20) as f64 => format!("{:.1} MB", v / (1u64 << 20) as f64),
        "bytes" if v.abs() >= 1024.0 => format!("{:.1} KB", v / 1024.0),
        "bytes" => format!("{v:.0} B"),
        "us" if v.abs() >= 1000.0 => format!("{:.2} ms", v / 1000.0),
        "us" if v.abs() >= 10.0 => format!("{v:.0} µs"),
        "us" => format!("{v:.2} µs"),
        _ if v.abs() >= 100.0 || v == v.trunc() => format!("{v:.0}"),
        _ => format!("{v:.2}"),
    }
}

/// Rows of the main table: (name, a value per side).
pub fn rows(r: &AbReport) -> Vec<(&'static str, Vec<String>)> {
    let gb = |b: u64| if b > 0 { format!("{:.2} GB", super::gb(b)) } else { "-".into() };
    let col = |f: &dyn Fn(&Side) -> String| r.sides.iter().map(f).collect::<Vec<_>>();
    vec![
        ("phases", col(&|s| s.phases.to_string())),
        ("game frames", col(&|s| s.frames.to_string())),
        ("seconds", col(&|s| format!("{:.1}", s.seconds))),
        ("mean fps", col(&|s| format!("{:.1}", s.mean_fps))),
        ("1% low fps", col(&|s| format!("{:.1}", s.low1_fps))),
        ("frame p50 ms", col(&|s| format!("{:.2}", s.p50_ms))),
        ("frames over 18.2 ms %", col(&|s| format!("{:.2}", s.over_18_2_pct))),
        ("frames over 20.0 ms %", col(&|s| format!("{:.2}", s.over_20_pct))),
        ("0.1% low top class", col(&|s| s.low01_top_class.map_or("-".to_string(), |c| c.title().to_string()))),
        ("frame p90 ms", col(&|s| format!("{:.2}", s.p90_ms))),
        ("frame p99 ms", col(&|s| format!("{:.2}", s.p99_ms))),
        ("best 5-s fps", col(&|s| if s.best5_fps > 0.0 { format!("{:.1}", s.best5_fps) } else { "-".into() })),
        ("worst 5-s fps", col(&|s| if s.worst5_fps > 0.0 { format!("{:.1}", s.worst5_fps) } else { "-".into() })),
        ("frame-to-frame swing ms (mean)", col(&|s| format!("{:.2}", s.jump_mean_ms))),
        ("frame-to-frame swing ms (p99)", col(&|s| format!("{:.2}", s.jump_p99_ms))),
        ("card ms (mean)", col(&|s| format!("{:.2}", s.card_ms))),
        ("line work ms (mean)", col(&|s| format!("{:.2}", s.line_work_ms))),
        ("hitches", col(&|s| s.hitches.to_string())),
        ("VRAM in use (median)", col(&|s| gb(s.vram_median))),
        ("RAM (median)", col(&|s| gb(s.ram_median))),
    ]
}

/// The note on frames flagged LOADING counted as the game's (empty: none).
fn relabelled_text(r: &AbReport) -> String {
    if r.world_loading == 0 {
        return String::new();
    }
    format!(
        " {} frames flagged loading counted as game frames: they drew as the world does (2,000+ draws a frame over 32 frames; the title's loading state misread before lane bb-ab's fix).",
        r.world_loading
    )
}

/// The section in markdown.
pub fn md(r: &AbReport) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "## A/B (MUD_AB={})\n", if r.spec.is_empty() { "?" } else { &r.spec });
    let _ = writeln!(
        o,
        "{} phases; phases from {}; game frames only (our menu's left out), the first {:.0} s after each flip left out.{}\n",
        r.spans.len(),
        r.source.text(),
        r.skip_s,
        relabelled_text(r)
    );
    if r.sides.is_empty() {
        let _ = writeln!(o, "No game frames inside the phases.\n");
        return o;
    }
    let head: Vec<String> = r.sides.iter().map(|s| super::md::cell(&s.label)).collect();
    let _ = writeln!(o, "| | {} |", head.join(" | "));
    let _ = writeln!(o, "|---|{}", "---|".repeat(r.sides.len()));
    for (name, v) in rows(r) {
        let _ = writeln!(o, "| {name} | {} |", v.join(" | "));
    }
    o.push('\n');
    effects_md(&mut o, r);
    if !r.lanes.is_empty() {
        let _ = writeln!(o, "Lane columns that differ most (mean a game frame; change against `{}`):\n", super::md::cell(&r.sides[0].label));
        let _ = writeln!(o, "| column | {} |", head.join(" | "));
        let _ = writeln!(o, "|---|{}", "---|".repeat(r.sides.len()));
        for l in &r.lanes {
            let v: Vec<String> = (0..l.means.len())
                .map(|i| {
                    let pct = if i == 0 { String::new() } else { l.pct(i).map_or(" (new)".into(), |p| format!(" ({p:+.0}%)")) };
                    format!("{}{pct}", lane_value(l.means[i], l.unit))
                })
                .collect();
            let _ = writeln!(o, "| `{}` | {} |", l.name, v.join(" | "));
        }
        o.push('\n');
    }
    o
}

/// A difference and its 95% interval: `+1.23 [+0.40, +2.06] (4 pairs)`.
pub fn diff_text(d: &Diff) -> String {
    match d.n {
        0 => "- (no pairs)".into(),
        1 => format!("{:+.2} (1 pair, no interval)", d.mean),
        n => format!("{:+.2} [{:+.2}, {:+.2}] ({n} pairs{})", d.mean, d.lo, d.hi, if d.clear() { "" } else { ", spans 0" }),
    }
}

/// Each switch on against off, pooled, and the pairs' difference.
fn effects_md(o: &mut String, r: &AbReport) {
    if r.effects.is_empty() {
        return;
    }
    let _ = writeln!(o, "Each switch on against off (all its phases pooled; difference = on - off over pairs of phases, mean [95% interval]):\n");
    let _ = writeln!(o, "| switch | fps on / off | 1% low on / off | card ms on / off | line ms on / off | fps diff | 1% low diff | card ms diff | line ms diff | swing p99 ms on / off |");
    let _ = writeln!(o, "|---|---|---|---|---|---|---|---|---|---|");
    for e in &r.effects {
        let _ = writeln!(
            o,
            "| `{}` | {:.2} / {:.2} | {:.2} / {:.2} | {:.3} / {:.3} | {:.3} / {:.3} | {} | {} | {} | {} | {:.2} / {:.2} |",
            super::md::cell(&e.switch),
            e.on.mean_fps,
            e.off.mean_fps,
            e.on.low1_fps,
            e.off.low1_fps,
            e.on.card_ms,
            e.off.card_ms,
            e.on.line_work_ms,
            e.off.line_work_ms,
            diff_text(&e.fps),
            diff_text(&e.low1_fps),
            diff_text(&e.card_ms),
            diff_text(&e.line_work_ms),
            e.on.jump_p99_ms,
            e.off.jump_p99_ms,
        );
    }
    o.push('\n');
}

/// The section as HTML (the page's own styles).
pub fn html(o: &mut String, r: &AbReport) {
    use super::html::esc;
    let _ = write!(
        o,
        "<section id=\"ab\"><h2>A/B <span class=\"sub mono\">MUD_AB={}</span></h2><p class=\"sub\">{} phases; phases from {}; game frames only (our menu's left out), the first {:.0} s after each flip left out.{}</p>",
        esc(if r.spec.is_empty() { "?" } else { &r.spec }),
        r.spans.len(),
        esc(r.source.text()),
        r.skip_s,
        esc(&relabelled_text(r)),
    );
    if r.sides.is_empty() {
        o.push_str("<p class=\"empty\">No game frames inside the phases.</p></section>");
        return;
    }
    o.push_str("<table><tr><th></th>");
    for s in &r.sides {
        let _ = write!(o, "<th class=\"n\">{}</th>", esc(&s.label));
    }
    o.push_str("</tr>");
    for (name, v) in rows(r) {
        let _ = write!(o, "<tr><th>{name}</th>");
        for x in v {
            let _ = write!(o, "<td class=\"n\">{}</td>", esc(&x));
        }
        o.push_str("</tr>");
    }
    o.push_str("</table>");
    if !r.effects.is_empty() {
        o.push_str("<h3>Each switch on against off</h3><p class=\"sub\">All its phases pooled; difference = on - off over pairs of phases, mean [95% interval].</p><table><tr><th>switch</th><th class=\"n\">fps on / off</th><th class=\"n\">1% low on / off</th><th class=\"n\">card ms on / off</th><th class=\"n\">line ms on / off</th><th>fps diff</th><th>1% low diff</th><th>card ms diff</th><th>line ms diff</th><th class=\"n\">swing p99 ms on / off</th></tr>");
        for e in &r.effects {
            let _ = write!(
                o,
                "<tr><td class=\"mono\">{}</td><td class=\"n\">{:.2} / {:.2}</td><td class=\"n\">{:.2} / {:.2}</td><td class=\"n\">{:.3} / {:.3}</td><td class=\"n\">{:.3} / {:.3}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td class=\"n\">{:.2} / {:.2}</td></tr>",
                esc(&e.switch),
                e.on.mean_fps,
                e.off.mean_fps,
                e.on.low1_fps,
                e.off.low1_fps,
                e.on.card_ms,
                e.off.card_ms,
                e.on.line_work_ms,
                e.off.line_work_ms,
                esc(&diff_text(&e.fps)),
                esc(&diff_text(&e.low1_fps)),
                esc(&diff_text(&e.card_ms)),
                esc(&diff_text(&e.line_work_ms)),
                e.on.jump_p99_ms,
                e.off.jump_p99_ms,
            );
        }
        o.push_str("</table>");
    }
    if !r.lanes.is_empty() {
        let _ = write!(o, "<h3>Lane columns that differ most</h3><p class=\"sub\">Mean a game frame; change against {}.</p><table><tr><th>column</th>", esc(&r.sides[0].label));
        for s in &r.sides {
            let _ = write!(o, "<th class=\"n\">{}</th>", esc(&s.label));
        }
        o.push_str("</tr>");
        for l in &r.lanes {
            let _ = write!(o, "<tr><td class=\"mono\">{}</td>", esc(l.name));
            for i in 0..l.means.len() {
                let pct = if i == 0 { String::new() } else { l.pct(i).map_or(" (new)".into(), |p| format!(" ({p:+.0}%)")) };
                let _ = write!(o, "<td class=\"n\">{}{pct}</td>", esc(&lane_value(l.means[i], l.unit)));
            }
            o.push_str("</tr>");
        }
        o.push_str("</table>");
    }
    o.push_str("</section>");
}

/// The section as JSON.
pub fn json(r: &AbReport) -> super::json::J {
    use super::json::J;
    J::obj([
        ("spec", J::s(&r.spec)),
        ("period_s", J::f(r.period_s)),
        ("switches", J::A(r.switches.iter().map(J::s).collect())),
        ("source", J::s(r.source.key())),
        ("skip_s", J::f(r.skip_s)),
        ("world_loading_frames", J::U(r.world_loading)),
        (
            "bench_window",
            r.window.map_or(J::Null, |(start, end)| J::obj([("after_frame", J::U(start)), ("to_frame", end.map_or(J::Null, J::U))])),
        ),
        (
            "phases",
            J::A(r.spans
                .iter()
                .map(|p| {
                    J::obj([
                        ("number", J::U(p.number)),
                        ("bits", J::U(u64::from(p.bits))),
                        ("start_us", J::U(p.start_us)),
                        ("end_us", if p.end_us == u64::MAX { J::Null } else { J::U(p.end_us) }),
                    ])
                })
                .collect()),
        ),
        (
            "sides",
            J::A(r.sides
                .iter()
                .map(|s| {
                    J::obj([
                        ("bits", J::U(u64::from(s.bits))),
                        ("label", J::s(&s.label)),
                        ("phases", J::U(s.phases)),
                        ("frames", J::U(s.frames)),
                        ("seconds", J::f(s.seconds)),
                        ("mean_fps", J::f(s.mean_fps)),
                        ("low1_fps", J::f(s.low1_fps)),
                        ("p50_ms", J::f(s.p50_ms)),
                        ("p90_ms", J::f(s.p90_ms)),
                        ("p99_ms", J::f(s.p99_ms)),
                        ("best5_fps", J::f(s.best5_fps)),
                        ("worst5_fps", J::f(s.worst5_fps)),
                        ("jump_mean_ms", J::f(s.jump_mean_ms)),
                        ("jump_p99_ms", J::f(s.jump_p99_ms)),
                        ("card_ms", J::f(s.card_ms)),
                        ("line_work_ms", J::f(s.line_work_ms)),
                        ("hitches", J::U(s.hitches)),
                        ("vram_median", J::U(s.vram_median)),
                        ("ram_median", J::U(s.ram_median)),
                        ("over_18_2_pct", J::f(s.over_18_2_pct)),
                        ("over_20_pct", J::f(s.over_20_pct)),
                        ("low01_top_class", s.low01_top_class.map_or(J::Null, |c| J::s(c.name()))),
                    ])
                })
                .collect()),
        ),
        (
            "phase_stats",
            J::A(r.phase_stats
                .iter()
                .map(|p| {
                    let s = &p.stats;
                    J::obj([
                        ("number", J::U(p.number)),
                        ("bits", J::U(u64::from(s.bits))),
                        ("frames", J::U(s.frames)),
                        ("mean_fps", J::f(s.mean_fps)),
                        ("p50_ms", J::f(s.p50_ms)),
                        ("p90_ms", J::f(s.p90_ms)),
                        ("p99_ms", J::f(s.p99_ms)),
                        ("low1_fps", J::f(s.low1_fps)),
                        ("best5_fps", J::f(s.best5_fps)),
                        ("worst5_fps", J::f(s.worst5_fps)),
                        ("jump_mean_ms", J::f(s.jump_mean_ms)),
                        ("jump_p99_ms", J::f(s.jump_p99_ms)),
                        ("card_ms", J::f(s.card_ms)),
                        ("line_work_ms", J::f(s.line_work_ms)),
                        ("over_18_2_pct", J::f(s.over_18_2_pct)),
                        ("over_20_pct", J::f(s.over_20_pct)),
                    ])
                })
                .collect()),
        ),
        ("effects", J::A(r.effects.iter().map(effect_json).collect())),
        (
            "lanes",
            J::A(r.lanes
                .iter()
                .map(|l| {
                    J::obj([
                        ("column", J::s(l.name)),
                        ("unit", J::s(l.unit)),
                        ("means", J::A(l.means.iter().map(|m| J::f(*m)).collect())),
                        ("change", J::f(l.change)),
                    ])
                })
                .collect()),
        ),
    ])
}

/// A side as JSON (the `sides` entries' keys).
fn side_json(s: &Side) -> super::json::J {
    use super::json::J;
    J::obj([
        ("bits", J::U(u64::from(s.bits))),
        ("label", J::s(&s.label)),
        ("phases", J::U(s.phases)),
        ("frames", J::U(s.frames)),
        ("seconds", J::f(s.seconds)),
        ("mean_fps", J::f(s.mean_fps)),
        ("low1_fps", J::f(s.low1_fps)),
        ("p50_ms", J::f(s.p50_ms)),
        ("p90_ms", J::f(s.p90_ms)),
        ("p99_ms", J::f(s.p99_ms)),
        ("best5_fps", J::f(s.best5_fps)),
        ("worst5_fps", J::f(s.worst5_fps)),
        ("jump_mean_ms", J::f(s.jump_mean_ms)),
        ("jump_p99_ms", J::f(s.jump_p99_ms)),
        ("card_ms", J::f(s.card_ms)),
        ("line_work_ms", J::f(s.line_work_ms)),
        ("hitches", J::U(s.hitches)),
        ("vram_median", J::U(s.vram_median)),
        ("ram_median", J::U(s.ram_median)),
        ("over_18_2_pct", J::f(s.over_18_2_pct)),
        ("over_20_pct", J::f(s.over_20_pct)),
        ("low01_top_class", s.low01_top_class.map_or(J::Null, |c| J::s(c.name()))),
    ])
}

/// A difference as JSON (`lo`/`hi` null without an interval).
fn diff_json(d: &Diff) -> super::json::J {
    use super::json::J;
    let f = |x: f64| if x.is_finite() { J::f(x) } else { J::Null };
    J::obj([("pairs", J::U(d.n as u64)), ("mean", f(d.mean)), ("sd", f(d.sd)), ("lo95", f(d.lo)), ("hi95", f(d.hi)), ("clear", J::Bool(d.clear()))])
}

/// An effect as JSON.
fn effect_json(e: &Effect) -> super::json::J {
    use super::json::J;
    J::obj([
        ("switch", J::s(&e.switch)),
        ("bit", J::U(u64::from(e.bit))),
        ("on", side_json(&e.on)),
        ("off", side_json(&e.off)),
        ("diff_fps", diff_json(&e.fps)),
        ("diff_low1_fps", diff_json(&e.low1_fps)),
        ("diff_card_ms", diff_json(&e.card_ms)),
        ("diff_line_work_ms", diff_json(&e.line_work_ms)),
        (
            "pairs",
            J::A(e.pairs
                .iter()
                .map(|p| {
                    J::obj([
                        ("off_phase", J::U(p.off_phase)),
                        ("on_phase", J::U(p.on_phase)),
                        ("fps", J::f(p.fps)),
                        ("low1_fps", J::f(p.low1_fps)),
                        ("card_ms", J::f(p.card_ms)),
                        ("line_work_ms", J::f(p.line_work_ms)),
                    ])
                })
                .collect()),
        ),
    ])
}

#[cfg(test)]
#[path = "ab_tests.rs"]
mod tests;
