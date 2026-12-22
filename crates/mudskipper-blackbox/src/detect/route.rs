//! Lane d09-route (plan v3 Phase 2, 2026-12-22): the scripted city route
//! (`MUD_ROUTE`, the HLE crate's `route`) judged from events 690-693.
//!
//! - `route_split` (572): the busiest title thread a frame, split into the
//!   parts of ours and the title's own, over the route's Fly frames, whole
//!   and per zone, and in spike seconds (a worst frame over 18.2 ms) against
//!   calm ones. The title's own = 541 on - our calls - pager - faults - spin
//!   - 545 fence - 693 RT - 693 card cache.
//! - `route_spots` (573): the slow frames placed on the route (the nearest
//!   event 691), counted per zone at 18.2, 20 and 50 ms, the 1 % and 0.1 %
//!   lows per zone, the ten worst route seconds with their place.
//! - `route_valid` (574): whether the run can be trusted (done, adherence,
//!   camera and body offsets, missed frames, clock and weather, the split
//!   armed, no loading in Fly, the field of view); a Problem otherwise, so a
//!   broken run is never compared.
//!
//! The Fly window is the frames from a 690 state 3 to the next 690 of a
//! state that is not Fly (0-2, 5, 6); a zone end (4) keeps it open. The
//! same analysis ([`analyse`]) feeds the report's `route` section. All three
//! run offline only: a run's route is judged when it is over.

use std::collections::BTreeMap;

use super::{Severity, Verdict, View};
use crate::payload::{unpack_u16x4, unpack_u32x2};
use crate::schema::{Col, EventKind, EventRec, FrameRec, flags};

/// The plan's frame: 55 fps (18.2 ms).
pub const SPIKE_US: u64 = 18_200;
pub const OVER20_US: u64 = 20_000;
/// A hitch (the benchmark section's 50 ms).
pub const HITCH_US: u64 = 50_000;
/// The plan's goal for the 0.1 % low.
pub const GOAL_LOW_FPS: f64 = 55.0;
/// Our share of the busiest thread from which 572 warns.
pub const OURS_SHARE: f64 = 0.25;
/// 574's limits.
pub const ADHERENCE_MIN: u64 = 900;
pub const CAMERA_MAX_CM: u64 = 100;
pub const BODY_MAX_CM: u64 = 200;
pub const MISSED_MAX: f64 = 0.02;
pub const FOV_MAX_DEG: f64 = 1.0;
/// Rows of the worst route seconds.
pub const SPOTS: usize = 10;

/// Event 690's states.
pub mod state {
    pub const LOAD: u64 = 0;
    pub const WAIT: u64 = 1;
    pub const SETTLE: u64 = 2;
    pub const FLY: u64 = 3;
    pub const ZONE_END: u64 = 4;
    pub const DONE: u64 = 5;
    pub const ERROR: u64 = 6;
}

/// Event 690's flag bits (its state word's fourth lane).
pub mod route_flags {
    pub const CARRY: u64 = 1;
    pub const CLOCK: u64 = 2;
    pub const WEATHER: u64 = 4;
}

/// The `aux` bits of events 541-545/693 (as `title_crit`'s).
const AUX_HITCH: u16 = 0x2000;
const AUX_NOT_GAME: u16 = 0x4000;

/// Event 690 unpacked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateEv {
    pub us: u64,
    pub frame: u64,
    pub state: u64,
    pub zone: u64,
    pub lap: u64,
    pub flags: u64,
    pub route_ms: u64,
    pub zone_frames: u64,
    pub adherence: u64,
    pub missed: u64,
    pub camera_cm: u64,
    pub body_cm: u64,
    pub text: String,
}

impl StateEv {
    pub fn of(e: &EventRec, text: String) -> StateEv {
        let [state, zone, lap, flags] = unpack_u16x4(e.p[0]);
        let [route_ms, zone_frames] = unpack_u32x2(e.p[1]);
        let [adherence, missed] = unpack_u32x2(e.p[2]);
        let [camera_cm, body_cm] = unpack_u32x2(e.p[3]);
        StateEv {
            us: e.us,
            frame: u64::from(e.frame),
            state,
            zone,
            lap,
            flags,
            route_ms,
            zone_frames,
            adherence,
            missed,
            camera_cm,
            body_cm,
            text,
        }
    }
}

/// Event 691 unpacked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tick {
    pub us: u64,
    pub route_ms: u64,
    pub zone: u64,
    pub lap: u64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub speed_cms: u64,
    pub adherence: u64,
}

impl Tick {
    pub fn of(e: &EventRec) -> Tick {
        let [route_ms, zl] = unpack_u32x2(e.p[0]);
        let [x, y] = unpack_u32x2(e.p[1]);
        let [z, yaw] = unpack_u32x2(e.p[2]);
        let [speed_cms, adherence] = unpack_u32x2(e.p[3]);
        Tick {
            us: e.us,
            route_ms,
            zone: zl >> 16,
            lap: zl & 0xFFFF,
            x: f32::from_bits(x as u32),
            y: f32::from_bits(y as u32),
            z: f32::from_bits(z as u32),
            yaw: (yaw as u32 as i32) as f32 / 100.0,
            speed_cms,
            adherence,
        }
    }
}

/// Event 690's text: interned, else its note.
fn text_of(view: &View<'_>, e: &EventRec) -> String {
    view.string(e.text_id())
        .or_else(|| if e.has_note() { view.note(e.id) } else { None })
        .unwrap_or_default()
        .to_owned()
}

/// The Fly window: spans of frame numbers `(after, up_to]` (`u64::MAX`: to
/// the end). Pure.
pub fn fly_window(states: &[StateEv]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut open: Option<u64> = None;
    for s in states {
        match s.state {
            state::FLY | state::ZONE_END => {
                if open.is_none() && s.state == state::FLY {
                    open = Some(s.frame);
                }
            }
            _ => {
                if let Some(a) = open.take() {
                    out.push((a, s.frame));
                }
            }
        }
    }
    if let Some(a) = open {
        out.push((a, u64::MAX));
    }
    out
}

/// Whether frame number `frame` is in the window.
pub fn in_fly(spans: &[(u64, u64)], frame: u64) -> bool {
    spans.iter().any(|&(a, b)| frame > a && frame <= b)
}

/// The zone and lap at `us`: the latest 690 state 3 or 691 at or before it
/// (the first one before any). Pure.
pub fn zone_of(marks: &[(u64, u64, u64)], us: u64) -> (u64, u64) {
    let i = marks.partition_point(|m| m.0 <= us);
    let m = if i == 0 {
        marks.first()
    } else {
        marks.get(i - 1)
    };
    m.map_or((0, 1), |m| (m.1, m.2))
}

/// A place on the route: the nearest 691 (by time), its route ms moved by
/// the time between. Pure.
pub fn place_of(ticks: &[Tick], us: u64) -> Option<(u64, Tick)> {
    let i = ticks.partition_point(|t| t.us <= us);
    let a = i.checked_sub(1).and_then(|j| ticks.get(j));
    let b = ticks.get(i);
    let t = match (a, b) {
        (Some(a), Some(b)) => {
            if us - a.us <= b.us - us {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let ms = (t.route_ms as i64 + (us as i64 - t.us as i64) / 1000).max(0) as u64;
    Some((ms, *t))
}

/// The value at quantile `q` of sorted values.
fn at(sorted: &[u64], q: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() as f64 * q) as usize).min(sorted.len() - 1)]
}

/// The 1 % and 0.1 % lows in fps of frame times in µs (as the benchmark
/// section: 1e6 over the 99th and the 99.9th percentile frame). Pure.
pub fn lows(frames_us: &[u64]) -> (f64, f64) {
    let mut v = frames_us.to_vec();
    v.sort_unstable();
    let fps = |us: u64| if us > 0 { 1e6 / us as f64 } else { 0.0 };
    (fps(at(&v, 0.99)), fps(at(&v, 0.999)))
}

/// The busiest thread's sums over seconds (µs), from events 541-545 and
/// 693.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Split {
    pub seconds: u64,
    pub frames: u64,
    pub on: u64,
    pub rt: u64,
    pub spin_fence: u64,
    pub faults: u64,
    pub pager: u64,
    pub locks: u64,
    pub cache: u64,
    pub al2: u64,
    pub calls: u64,
}

impl Split {
    fn add(&mut self, o: &Split) {
        self.seconds += o.seconds;
        self.frames += o.frames;
        self.on += o.on;
        self.rt += o.rt;
        self.spin_fence += o.spin_fence;
        self.faults += o.faults;
        self.pager += o.pager;
        self.locks += o.locks;
        self.cache += o.cache;
        self.al2 += o.al2;
        self.calls += o.calls;
    }
    /// Our work on the thread: calls, pager, faults, RT builder, card cache.
    pub fn ours(&self) -> u64 {
        self.calls + self.pager + self.faults + self.rt + self.cache
    }
    /// The title's own: on less ours and the fence's slack.
    pub fn own(&self) -> u64 {
        self.on.saturating_sub(self.ours() + self.spin_fence)
    }
    pub fn ms(&self, us: u64) -> f64 {
        us as f64 / self.frames.max(1) as f64 / 1e3
    }
    pub fn ours_share(&self) -> f64 {
        if self.on == 0 {
            0.0
        } else {
            self.ours() as f64 / self.on as f64
        }
    }
    /// The Phase 2 table's rows: (key, words, µs).
    pub fn rows(&self) -> [(&'static str, &'static str, u64); 9] {
        [
            ("rt_build", "RT build recording", self.rt),
            ("fence_spin", "fence spin", self.spin_fence),
            ("guard_faults", "guard faults", self.faults),
            ("pager_calls", "pager calls", self.pager),
            ("pager_locks", "pager locks waited", self.locks),
            ("card_cache", "card-cache looks", self.cache),
            ("al2_hold", "Anti-Lag 2 hold", self.al2),
            ("other_calls", "other counted calls", self.calls),
            ("own", "the game's own work", self.own()),
        ]
    }
    pub fn text(&self) -> String {
        let r: Vec<String> = self
            .rows()
            .iter()
            .map(|(_, w, us)| format!("{w} {:.2}", self.ms(*us)))
            .collect();
        format!(
            "{:.2} ms on the processor a frame over {} frames: {}",
            self.ms(self.on),
            self.frames,
            r.join(", ")
        )
    }
}

/// One zone's (or the whole route's) numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ZoneStats {
    pub lap: u64,
    pub zone: u64,
    pub name: String,
    pub frames: u64,
    pub mean_ms: f64,
    pub median_ms: f64,
    pub p99_ms: f64,
    pub low1_fps: f64,
    pub low01_fps: f64,
    pub over182: u64,
    pub over20: u64,
    pub hitches: u64,
    pub card_ms: f64,
    pub line_ms: f64,
    pub split: Split,
}

impl ZoneStats {
    fn fill(&mut self, times: &[u64], card: u64, line: u64) {
        let mut v = times.to_vec();
        v.sort_unstable();
        let n = v.len().max(1) as f64;
        self.frames = v.len() as u64;
        self.mean_ms = v.iter().sum::<u64>() as f64 / n / 1e3;
        self.median_ms = at(&v, 0.5) as f64 / 1e3;
        self.p99_ms = at(&v, 0.99) as f64 / 1e3;
        (self.low1_fps, self.low01_fps) = lows(&v);
        self.over182 = v.iter().filter(|&&t| t > SPIKE_US).count() as u64;
        self.over20 = v.iter().filter(|&&t| t > OVER20_US).count() as u64;
        self.hitches = v.iter().filter(|&&t| t >= HITCH_US).count() as u64;
        self.card_ms = card as f64 / n / 1e3;
        self.line_ms = line as f64 / n / 1e3;
    }
    pub fn label(&self) -> String {
        let name = if self.name.is_empty() {
            format!("zone {}", self.zone)
        } else {
            self.name.clone()
        };
        if self.lap > 1 {
            format!("{name} lap {}", self.lap)
        } else {
            name
        }
    }
    pub fn busiest_ms(&self) -> f64 {
        self.split.ms(self.split.on)
    }
}

/// A slow route second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spot {
    pub lap: u64,
    pub zone: u64,
    pub second: u64,
    pub worst_ms: f64,
    pub over182: u64,
    pub x: f32,
    pub y: f32,
}

/// One of 574's checks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    /// A failed warning-only check (the data was not reported) does not
    /// fail the run.
    pub warn_only: bool,
    pub text: String,
}

/// The route's whole analysis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Analysis {
    pub name: String,
    /// The `route` setting: `<name> <hash> carry=<0|1> laps=<n>`.
    pub setting: String,
    pub hash: String,
    pub source: String,
    pub fallback: bool,
    pub laps: u64,
    pub states: Vec<StateEv>,
    pub ticks: usize,
    pub spans: Vec<(u64, u64)>,
    pub zones: Vec<ZoneStats>,
    pub total: ZoneStats,
    pub spike: Split,
    pub calm: Split,
    pub spots: Vec<Spot>,
    pub checks: Vec<Check>,
}

impl Analysis {
    /// Whether every check that counts held.
    pub fn valid(&self) -> bool {
        self.checks.iter().all(|c| c.ok || c.warn_only)
    }
    pub fn failed(&self) -> Vec<&Check> {
        self.checks.iter().filter(|c| !c.ok).collect()
    }
}

fn game_frame(f: &FrameRec) -> bool {
    f.get(Col::FrameUs) > 0
        && f.get(Col::Flags) & (flags::GENERATED | flags::OUR_MENU | flags::LOADING) == 0
}

/// Second halves keyed by the first half's frame and `aux` (as `title_crit`).
fn halves<'a>(view: &View<'a>, kind: EventKind) -> BTreeMap<(u32, u16), &'a EventRec> {
    let mut m = BTreeMap::new();
    for e in view.events_of(kind) {
        m.entry((e.frame, e.aux)).or_insert(e);
    }
    m
}

/// The route over a view; `None` without any event 690.
pub fn analyse(view: &View<'_>) -> Option<Analysis> {
    let states: Vec<StateEv> = view
        .events_of(EventKind::RouteState)
        .map(|e| StateEv::of(e, text_of(view, e)))
        .collect();
    if states.is_empty() {
        return None;
    }
    let ticks: Vec<Tick> = view.events_of(EventKind::RouteTick).map(Tick::of).collect();
    let spans = fly_window(&states);
    let mut marks: Vec<(u64, u64, u64)> = states
        .iter()
        .filter(|s| s.state == state::FLY)
        .map(|s| (s.us, s.zone, s.lap))
        .collect();
    marks.extend(ticks.iter().map(|t| (t.us, t.zone, t.lap)));
    marks.sort_by_key(|m| m.0);
    let mut names: BTreeMap<u64, String> = BTreeMap::new();
    for s in &states {
        if matches!(s.state, state::FLY | state::ZONE_END)
            && !s.text.is_empty()
            && !s.text.starts_with("fov:")
        {
            names.entry(s.zone).or_insert_with(|| s.text.clone());
        }
    }

    // Frames.
    let frames: Vec<&FrameRec> = view
        .frames
        .iter()
        .filter(|f| in_fly(&spans, f.frame()) && game_frame(f))
        .collect();
    #[derive(Default)]
    struct Acc {
        times: Vec<u64>,
        card: u64,
        line: u64,
        split: Split,
    }
    let mut acc: BTreeMap<(u64, u64), Acc> = BTreeMap::new();
    let mut all = Acc::default();
    // (lap, zone, route second) -> (worst µs, frames over 18.2, x, y)
    let mut secs: BTreeMap<(u64, u64, u64), (u64, u64, f32, f32)> = BTreeMap::new();
    for f in &frames {
        let us = f.get(Col::FrameUs);
        let (zone, lap) = zone_of(&marks, f.time_us());
        let a = acc.entry((lap, zone)).or_default();
        for a in [a, &mut all] {
            a.times.push(us);
            a.card += f.get(Col::CardUs);
            a.line += f.get(Col::LineWorkUs);
        }
        if let Some((ms, t)) = place_of(&ticks, f.time_us()) {
            let s = secs
                .entry((lap, zone, ms / 1000))
                .or_insert((0, 0, t.x, t.y));
            s.0 = s.0.max(us);
            s.1 += u64::from(us > SPIKE_US);
        }
    }

    // The busiest thread's seconds.
    let rt = halves(view, EventKind::TitleSplitRt);
    let more = halves(view, EventKind::TitleSplitMore);
    let al2 = halves(view, EventKind::Al2Hold);
    let locks = halves(view, EventKind::PagerLock);
    let (mut spike, mut calm) = (Split::default(), Split::default());
    let by_frame: Vec<(u64, u64)> = view
        .frames
        .iter()
        .map(|f| (f.frame(), f.get(Col::FrameUs)))
        .collect();
    for e in view.events_of(EventKind::TitleSplit) {
        if e.aux & (AUX_HITCH | AUX_NOT_GAME) != 0 || !in_fly(&spans, u64::from(e.frame)) {
            continue;
        }
        let n = u64::from(e.aux & 0x1FFF).max(1);
        let key = (e.frame, e.aux);
        let [on, _] = unpack_u32x2(e.p[0]);
        let [calls, pager] = unpack_u32x2(e.p[1]);
        let [faults, spin] = unpack_u32x2(e.p[2]);
        let mut s = Split {
            seconds: 1,
            frames: n,
            on,
            calls,
            pager,
            faults,
            spin_fence: spin,
            ..Split::default()
        };
        if let Some(m) = more.get(&key) {
            s.spin_fence += unpack_u32x2(m.p[0])[0];
        }
        if let Some(r) = rt.get(&key) {
            s.rt = unpack_u32x2(r.p[0])[0];
            s.cache = unpack_u32x2(r.p[1])[0];
        }
        if let Some(h) = al2.get(&key) {
            s.al2 = unpack_u32x2(h.p[0])[1];
        }
        if let Some(l) = locks.get(&key) {
            s.locks = unpack_u32x2(l.p[0])[1];
        }
        let (zone, lap) = zone_of(&marks, e.us);
        acc.entry((lap, zone)).or_default().split.add(&s);
        all.split.add(&s);
        // The second's worst frame: its frames end at the event's frame.
        let last = u64::from(e.frame);
        let i = by_frame.partition_point(|f| f.0 <= last.saturating_sub(n));
        let j = by_frame.partition_point(|f| f.0 <= last);
        let worst = by_frame[i..j].iter().map(|f| f.1).max().unwrap_or(0);
        if worst > SPIKE_US {
            spike.add(&s)
        } else {
            calm.add(&s)
        }
    }

    let mut zones = Vec::new();
    for ((lap, zone), a) in &acc {
        let mut z = ZoneStats {
            lap: *lap,
            zone: *zone,
            name: names.get(zone).cloned().unwrap_or_default(),
            split: a.split,
            ..ZoneStats::default()
        };
        z.fill(&a.times, a.card, a.line);
        zones.push(z);
    }
    let mut total = ZoneStats {
        name: "whole route".into(),
        split: all.split,
        ..ZoneStats::default()
    };
    total.fill(&all.times, all.card, all.line);

    let mut spots: Vec<Spot> = secs
        .iter()
        .filter(|(_, v)| v.0 > SPIKE_US)
        .map(|(&(lap, zone, second), &(w, o, x, y))| Spot {
            lap,
            zone,
            second,
            worst_ms: w as f64 / 1e3,
            over182: o,
            x,
            y,
        })
        .collect();
    spots.sort_by(|a, b| b.worst_ms.total_cmp(&a.worst_ms));
    spots.truncate(SPOTS);

    let setting = view.meta("setting.route").unwrap_or_default().to_owned();
    let mut words = setting.split_whitespace();
    let name_set = words.next().unwrap_or_default().to_owned();
    let hash = words.next().unwrap_or_default().to_owned();
    let source = states
        .iter()
        .find_map(|s| s.text.strip_prefix("source ").map(str::to_owned))
        .unwrap_or_default();
    let name = if name_set.is_empty() {
        route_mark_name(view).unwrap_or_default()
    } else {
        name_set
    };
    let fallback = source.to_ascii_lowercase().contains("fallback")
        || name.to_ascii_lowercase().contains("fallback");
    let laps = states.iter().map(|s| s.lap).max().unwrap_or(0).max(1);

    let mut a = Analysis {
        name,
        setting,
        hash,
        source,
        fallback,
        laps,
        ticks: ticks.len(),
        spans,
        zones,
        total,
        spike,
        calm,
        spots,
        ..Analysis::default()
    };
    a.checks = checks(view, &states, &a);
    a.states = states;
    Some(a)
}

/// The route's name from its `bench start route-<name>` mark.
fn route_mark_name(view: &View<'_>) -> Option<String> {
    view.events_of(EventKind::Mark).find_map(|e| {
        view.note(e.id)?
            .strip_prefix("bench start route-")
            .map(str::to_owned)
    })
}

/// `fov: rendered <deg> route <deg>` → the two angles.
fn fov_pair(text: &str) -> Option<(f64, f64)> {
    let rest = text.strip_prefix("fov:")?.trim();
    let mut w = rest.split_whitespace();
    (w.next()? == "rendered").then_some(())?;
    let r: f64 = w.next()?.parse().ok()?;
    (w.next()? == "route").then_some(())?;
    let t: f64 = w.next()?.parse().ok()?;
    Some((r, t))
}

fn checks(view: &View<'_>, states: &[StateEv], a: &Analysis) -> Vec<Check> {
    let mut c = Vec::new();
    let mut push = |name, ok: bool, warn_only: bool, text: String| {
        c.push(Check {
            name,
            ok,
            warn_only,
            text,
        })
    };
    let errors: Vec<&str> = states
        .iter()
        .filter(|s| s.state == state::ERROR)
        .map(|s| s.text.as_str())
        .collect();
    push(
        "errors",
        errors.is_empty(),
        false,
        if errors.is_empty() {
            "none".into()
        } else {
            errors.join("; ")
        },
    );
    let done = states.iter().any(|s| s.state == state::DONE);
    push(
        "done",
        done,
        false,
        if done {
            "the route reached done".into()
        } else {
            "the route never reached done".into()
        },
    );
    let ends: Vec<&StateEv> = states
        .iter()
        .filter(|s| s.state == state::ZONE_END)
        .collect();
    let worst_adh = ends.iter().min_by_key(|s| s.adherence);
    push(
        "adherence",
        !ends.is_empty() && worst_adh.is_some_and(|s| s.adherence >= ADHERENCE_MIN),
        false,
        match worst_adh {
            Some(s) => format!(
                "the lowest zone {} ‰ (zone {} lap {}; at least {ADHERENCE_MIN})",
                s.adherence, s.zone, s.lap
            ),
            None => "no zone ended".into(),
        },
    );
    let cam = ends.iter().map(|s| s.camera_cm).max().unwrap_or(0);
    push(
        "camera",
        !ends.is_empty() && cam <= CAMERA_MAX_CM,
        false,
        format!(
            "the camera {cam} cm off its target at the worst zone's p99 (at most {CAMERA_MAX_CM})"
        ),
    );
    let carried = states.iter().any(|s| s.flags & route_flags::CARRY != 0);
    let body = ends.iter().map(|s| s.body_cm).max().unwrap_or(0);
    push(
        "body",
        !carried || body <= BODY_MAX_CM,
        false,
        if carried {
            format!("the carried body {body} cm from where it was held (at most {BODY_MAX_CM})")
        } else {
            "not carried".into()
        },
    );
    let (missed, zf) = ends
        .iter()
        .fold((0u64, 0u64), |(m, f), s| (m + s.missed, f + s.zone_frames));
    let share = if zf > 0 {
        missed as f64 / zf as f64
    } else {
        0.0
    };
    push(
        "missed",
        share <= MISSED_MAX,
        false,
        format!(
            "{missed} missed frames of {zf} ({:.1} %, at most 2 %)",
            share * 100.0
        ),
    );
    let reported = states
        .iter()
        .any(|s| s.flags & (route_flags::CLOCK | route_flags::WEATHER) != 0);
    let clock = states.iter().any(|s| s.flags & route_flags::CLOCK != 0);
    let weather = states.iter().any(|s| s.flags & route_flags::WEATHER != 0);
    let held = view
        .meta("setting.time_of_day")
        .is_some_and(|v| v.contains("held"));
    push(
        "clock_weather",
        (clock || held) && weather,
        !reported,
        if reported {
            format!(
                "clock {}, weather {}",
                if clock {
                    "set"
                } else if held {
                    "held by MUD_TIME_OF_DAY"
                } else {
                    "NOT set"
                },
                if weather { "set" } else { "NOT set" }
            )
        } else {
            format!(
                "not reported by the route (event 690 flags bits 1-2){}",
                if held {
                    "; the clock held by MUD_TIME_OF_DAY"
                } else {
                    ""
                }
            )
        },
    );
    let armed = view
        .events_of(EventKind::TitleSplitRt)
        .filter(|e| in_fly(&a.spans, u64::from(e.frame)))
        .any(|e| unpack_u32x2(e.p[3]) != [0, 0]);
    push(
        "split",
        armed,
        false,
        if armed {
            "the busiest-thread split armed in Fly".into()
        } else {
            "no armed event 693 in Fly".into()
        },
    );
    let loading = view
        .frames
        .iter()
        .filter(|f| {
            in_fly(&a.spans, f.frame())
                && f.get(Col::FrameUs) > 0
                && f.get(Col::Flags) & flags::LOADING != 0
        })
        .count();
    push(
        "loading",
        loading == 0,
        false,
        format!("{loading} loading frames inside Fly"),
    );
    let fov_texts: Vec<&str> = states
        .iter()
        .filter_map(|s| s.text.starts_with("fov:").then_some(s.text.as_str()))
        .collect();
    let pairs: Vec<(f64, f64)> = fov_texts.iter().filter_map(|t| fov_pair(t)).collect();
    let worst = pairs
        .iter()
        .map(|(r, t)| (r - t).abs())
        .fold(0.0f64, f64::max);
    if pairs.is_empty() {
        push(
            "fov",
            false,
            true,
            "the rendered field of view not reported or unknown: not matched to the route's".into(),
        );
    } else {
        push(
            "fov",
            worst <= FOV_MAX_DEG,
            false,
            format!(
                "the rendered field of view {worst:.2}° from the route's at worst (at most {FOV_MAX_DEG}°)"
            ),
        );
    }
    c
}

fn cite(v: &mut Verdict, a: &Analysis, key: &str) {
    if let (Some(f), Some(l)) = (a.states.first(), a.states.last()) {
        v.frames = (f.frame, l.frame);
        v.us = (f.us, l.us);
    }
    v.key = key.into();
}

fn offline<'a>(view: &View<'a>) -> Option<Analysis> {
    if view.online { None } else { analyse(view) }
}

/// `route_split` (572).
pub fn route_split(view: &View<'_>) -> Vec<Verdict> {
    let Some(a) = offline(view) else {
        return Vec::new();
    };
    let t = &a.total.split;
    if t.seconds == 0 {
        return Vec::new();
    }
    let own_zone = a
        .zones
        .iter()
        .filter(|z| z.split.frames > 0)
        .max_by(|x, y| {
            x.split
                .ms(x.split.own())
                .total_cmp(&y.split.ms(y.split.own()))
        });
    let own_max = own_zone.map_or(0.0, |z| z.split.ms(z.split.own()));
    let own_over = own_max * 1e3 > SPIKE_US as f64;
    let ours_over = t.ours_share() > OURS_SHARE;
    let mut v = Verdict::new(
        if own_over || ours_over {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "City route: the busiest title thread {:.2} ms a frame: ours {:.2} ({:.0} %), the fence's slack {:.2}, the game's own {:.2} (the worst zone {:.2}{})",
            t.ms(t.on),
            t.ms(t.ours()),
            t.ours_share() * 100.0,
            t.ms(t.spin_fence),
            t.ms(t.own()),
            own_max,
            own_zone.map_or(String::new(), |z| format!(", {}", z.label()))
        ),
    );
    let mut what = format!(
        "Whole route: {}. Spike seconds ({}): {}. Calm seconds ({}): {}.",
        t.text(),
        a.spike.seconds,
        a.spike.text(),
        a.calm.seconds,
        a.calm.text()
    );
    for z in &a.zones {
        what.push_str(&format!(" {}: {}.", z.label(), z.split.text()));
    }
    v.what = what;
    v.cause = if a.fallback {
        "a fallback route (a camera above the roofs streams like a flight): its game-thread numbers are not city numbers".into()
    } else if ours_over {
        "our code is over a quarter of the busiest thread".into()
    } else if own_over {
        "the game's own work alone is over 18.2 ms a frame in a zone".into()
    } else {
        "the busiest thread fits 55 fps on this route".into()
    };
    if ours_over {
        v.next.push(
            "ours is large: move it off the title's thread first (the largest row of the table)"
                .into(),
        );
    }
    if own_over {
        v.next
            .push("the game's own ≥ 18.2 ms: the game's own code is the top item".into());
    }
    v.missing
        .push("events 541-545 are per second: the split is by second, not by frame".into());
    v.confidence = if a.fallback {
        0.3
    } else if t.frames >= 3000 {
        0.7
    } else {
        0.4
    };
    cite(&mut v, &a, "route:split");
    vec![v]
}

/// `route_spots` (573).
pub fn route_spots(view: &View<'_>) -> Vec<Verdict> {
    let Some(a) = offline(view) else {
        return Vec::new();
    };
    let t = &a.total;
    if t.frames == 0 {
        return Vec::new();
    }
    let over50: u64 = t.hitches;
    let mut v = Verdict::new(
        if t.low01_fps < GOAL_LOW_FPS {
            Severity::Warning
        } else {
            Severity::Info
        },
        format!(
            "City route: {} frames, 1 % low {:.1} fps, 0.1 % low {:.1} fps; {} over 18.2 ms ({:.2} %), {} over 20 ms, {over50} over 50 ms",
            t.frames,
            t.low1_fps,
            t.low01_fps,
            t.over182,
            t.over182 as f64 * 100.0 / t.frames as f64,
            t.over20
        ),
    );
    let zones: Vec<String> = a
        .zones
        .iter()
        .map(|z| {
            format!(
                "{}: {} frames, over 18.2/20/50 ms {}/{}/{}, lows {:.1}/{:.1} fps",
                z.label(),
                z.frames,
                z.over182,
                z.over20,
                z.hitches,
                z.low1_fps,
                z.low01_fps
            )
        })
        .collect();
    let spots: Vec<String> = a
        .spots
        .iter()
        .map(|s| {
            format!(
                "route s {} (zone {} lap {}) {:.1} ms, {} over 18.2, at {:.0},{:.0}",
                s.second, s.zone, s.lap, s.worst_ms, s.over182, s.x, s.y
            )
        })
        .collect();
    v.what = format!(
        "By zone: {}. The worst route seconds: {}.",
        zones.join("; "),
        if spots.is_empty() {
            "none".into()
        } else {
            spots.join("; ")
        }
    );
    v.cause = if t.low01_fps < GOAL_LOW_FPS {
        "the 0.1 % low is under the plan's 55 fps: compare the spots over three runs (same spot = content, else system)".into()
    } else {
        "the 0.1 % low holds 55 fps on the route".into()
    };
    v.next.push(
        "claude-tools/route-compare.py over three runs: the noise floor and the same-spot table"
            .into(),
    );
    if a.ticks == 0 {
        v.missing
            .push("no event 691: the frames are not placed on the route".into());
    }
    v.confidence = 0.6;
    cite(&mut v, &a, "route:spots");
    vec![v]
}

/// `route_valid` (574).
pub fn route_valid(view: &View<'_>) -> Vec<Verdict> {
    let Some(a) = offline(view) else {
        return Vec::new();
    };
    let failed = a.failed();
    let hard: Vec<&&Check> = failed.iter().filter(|c| !c.warn_only).collect();
    let severity = if !hard.is_empty() {
        Severity::Problem
    } else if !failed.is_empty() {
        Severity::Warning
    } else {
        Severity::Info
    };
    let title = if hard.is_empty() {
        format!(
            "City route `{}` can be trusted{}",
            a.name,
            if a.fallback { " (source fallback)" } else { "" }
        )
    } else {
        format!(
            "City route `{}` is NOT valid: {}",
            a.name,
            hard.iter().map(|c| c.name).collect::<Vec<_>>().join(", ")
        )
    };
    let mut v = Verdict::new(severity, title);
    v.what = a
        .checks
        .iter()
        .map(|c| {
            format!(
                "{} {}: {}",
                c.name,
                if c.ok { "ok" } else { "FAILED" },
                c.text
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    v.cause = if hard.is_empty() {
        format!(
            "laps {}, source {}",
            a.laps,
            if a.source.is_empty() {
                "not said"
            } else {
                &a.source
            }
        )
    } else {
        "the route did not fly as written: never compare this run".into()
    };
    for c in failed.iter().filter(|c| c.warn_only) {
        v.missing.push(format!("{}: {}", c.name, c.text));
    }
    v.confidence = 0.9;
    cite(&mut v, &a, "route:valid");
    vec![v]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::Source;
    use crate::payload::{pack_u16x4, pack_u32x2};

    fn ev(id: u64, kind: EventKind, frame: u32, aux: u16, p: [u64; 4]) -> EventRec {
        EventRec {
            id,
            us: u64::from(frame) * 10_000,
            frame,
            kind: kind as u16,
            aux,
            p,
            ..Default::default()
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn st(
        id: u64,
        frame: u32,
        s: u64,
        zone: u64,
        flags: u64,
        adh: u64,
        missed: u64,
        zf: u64,
        cam: u64,
    ) -> EventRec {
        ev(
            id,
            EventKind::RouteState,
            frame,
            0,
            [
                pack_u16x4(s, zone, 1, flags),
                pack_u32x2(0, zf),
                pack_u32x2(adh, missed),
                pack_u32x2(cam, 50),
            ],
        )
    }
    fn tick(id: u64, frame: u32, ms: u64, zone: u64) -> EventRec {
        ev(
            id,
            EventKind::RouteTick,
            frame,
            0,
            [
                pack_u32x2(ms, zone << 16 | 1),
                pack_u32x2(u64::from(10f32.to_bits()), u64::from(20f32.to_bits())),
                0,
                0,
            ],
        )
    }
    fn frame(n: u64, us: u64) -> FrameRec {
        let mut f = FrameRec::ZERO;
        f.set(Col::Frame, n);
        f.set(Col::TimeUs, n * 10_000);
        f.set(Col::FrameUs, us);
        f.set(Col::CardUs, 9_000);
        f
    }
    fn view<'a>(frames: &'a [FrameRec], events: &'a [EventRec]) -> View<'a> {
        View {
            frames,
            events,
            history: &[],
            source: Source::None,
            online: false,
        }
    }

    /// A clean run: fly from frame 100 to 300, two zones (100-200, 200-300),
    /// 541/545/693 seconds at 150 and 250, done at 300.
    fn clean() -> (Vec<FrameRec>, Vec<EventRec>) {
        let frames: Vec<FrameRec> = (0..400)
            .map(|n| {
                frame(
                    n,
                    if n == 150 {
                        60_000
                    } else if n == 250 {
                        19_000
                    } else {
                        16_000
                    },
                )
            })
            .collect();
        let flags = route_flags::CLOCK | route_flags::WEATHER;
        let rt = |id, f| {
            ev(
                id,
                EventKind::TitleSplitRt,
                f,
                50,
                [
                    pack_u32x2(500, 10),
                    pack_u32x2(250, 20),
                    0,
                    pack_u32x2(1, 0),
                ],
            )
        };
        let split = |id, f| {
            ev(
                id,
                EventKind::TitleSplit,
                f,
                50,
                [
                    pack_u32x2(900_000, 0),
                    pack_u32x2(40_000, 10_000),
                    pack_u32x2(5_000, 2_000),
                    0,
                ],
            )
        };
        let more = |id, f| {
            ev(
                id,
                EventKind::TitleSplitMore,
                f,
                50,
                [pack_u32x2(3_000, 9), 0, 0, 0],
            )
        };
        let events = vec![
            st(1, 10, state::LOAD, 0, 0, 0, 0, 0, 0),
            st(2, 100, state::FLY, 0, flags, 0, 0, 0, 0),
            tick(3, 101, 0, 0),
            split(4, 150),
            more(5, 150),
            rt(6, 150),
            st(7, 200, state::ZONE_END, 0, flags, 950, 1, 100, 40),
            st(8, 200, state::FLY, 1, flags, 0, 0, 0, 0),
            tick(9, 201, 10_000, 1),
            split(10, 250),
            more(11, 250),
            rt(12, 250),
            st(13, 300, state::ZONE_END, 1, flags, 920, 0, 100, 60),
            st(14, 300, state::DONE, 1, flags, 0, 0, 0, 0),
        ];
        (frames, events)
    }

    #[test]
    fn the_window_and_places() {
        let s = |frame, state| StateEv {
            frame,
            state,
            ..StateEv::default()
        };
        let w = fly_window(&[
            s(10, 0),
            s(100, 3),
            s(200, 4),
            s(200, 3),
            s(300, 4),
            s(300, 2),
            s(400, 3),
        ]);
        assert_eq!(w, vec![(100, 300), (400, u64::MAX)]);
        assert!(
            in_fly(&w, 101)
                && in_fly(&w, 300)
                && !in_fly(&w, 100)
                && !in_fly(&w, 350)
                && in_fly(&w, 9999)
        );
        let marks = [(100, 0, 1), (200, 1, 1)];
        assert_eq!(zone_of(&marks, 50), (0, 1));
        assert_eq!(zone_of(&marks, 150), (0, 1));
        assert_eq!(zone_of(&marks, 250), (1, 1));
        let t = |us, route_ms| Tick {
            us,
            route_ms,
            ..Tick::default()
        };
        let ticks = [t(1_000_000, 0), t(2_000_000, 1_000)];
        assert_eq!(place_of(&ticks, 1_400_000).unwrap().0, 400);
        assert_eq!(
            place_of(&ticks, 1_600_000).unwrap().0,
            600,
            "nearest is the second, 400 ms before it"
        );
        assert!(place_of(&[], 5).is_none());
    }

    #[test]
    fn lows_of_a_known_series() {
        // 1000 frames: 990 of 10 ms, 9 of 20 ms, 1 of 50 ms.
        let mut v = vec![10_000u64; 990];
        v.extend([20_000; 9]);
        v.push(50_000);
        let (p1, p01) = lows(&v);
        assert!((p1 - 50.0).abs() < 1e-9, "{p1}");
        assert!((p01 - 20.0).abs() < 1e-9, "{p01}");
        assert_eq!(lows(&[]), (0.0, 0.0));
    }

    #[test]
    fn own_is_on_minus_every_part() {
        let (f, e) = clean();
        let a = analyse(&view(&f, &e)).unwrap();
        let t = a.total.split;
        assert_eq!(t.seconds, 2);
        // Per second: on 900000 - calls 40000 - pager 10000 - faults 5000 - spin 2000 - fence 3000 - rt 500 - cache 250.
        assert_eq!(
            t.own(),
            2 * (900_000 - 40_000 - 10_000 - 5_000 - 2_000 - 3_000 - 500 - 250)
        );
        assert_eq!(t.rt, 1000);
        assert_eq!(t.cache, 500);
        assert_eq!(a.zones.len(), 2);
        assert_eq!(a.zones[1].split.seconds, 1);
        // Second at 150 has the 60 ms frame (spike), at 250 the 19 ms one (spike too: over 18.2).
        assert_eq!(a.spike.seconds, 2);
        assert_eq!(a.calm.seconds, 0);
    }

    #[test]
    fn spike_and_calm_seconds() {
        let (mut f, e) = clean();
        f[250] = frame(250, 16_000);
        let a = analyse(&view(&f, &e)).unwrap();
        assert_eq!((a.spike.seconds, a.calm.seconds), (1, 1));
    }

    #[test]
    fn spots_by_place_and_thresholds() {
        let (f, e) = clean();
        let a = analyse(&view(&f, &e)).unwrap();
        // Fly frames 101..=300: 200 frames.
        assert_eq!(a.total.frames, 200);
        assert_eq!(a.total.over182, 2);
        assert_eq!(a.total.over20, 1);
        assert_eq!(a.total.hitches, 1);
        assert_eq!(a.spots[0].zone, 0);
        assert!((a.spots[0].worst_ms - 60.0).abs() < 1e-9);
        // Frame 150 is at 1.5 s, the tick at 1.01 s (route 0 ms): route second 0.
        assert_eq!(a.spots[0].second, 0);
        assert_eq!(a.spots[0].x, 10.0);
        assert_eq!(a.spots[1].zone, 1);
        assert_eq!(a.spots[1].second, 10);
        let v = route_spots(&view(&f, &e));
        assert_eq!(v.len(), 1);
        assert!(v[0].title.contains("200 frames"), "{}", v[0].title);
    }

    #[test]
    fn valid_passes_a_clean_run_and_fails_broken_ones() {
        let (f, e) = clean();
        let a = analyse(&view(&f, &e)).unwrap();
        let hard: Vec<_> = a.failed().into_iter().filter(|c| !c.warn_only).collect();
        assert!(hard.is_empty(), "{hard:?}");
        assert!(a.valid());
        assert_eq!(
            route_valid(&view(&f, &e))[0].severity,
            Severity::Warning,
            "the fov not reported warns"
        );

        let fail = |f: &[FrameRec], e: &[EventRec], name: &str| {
            let a = analyse(&view(f, e)).unwrap();
            assert!(
                a.checks.iter().any(|c| c.name == name && !c.ok),
                "{name}: {:?}",
                a.checks
            );
            assert!(!a.valid());
            assert_eq!(route_valid(&view(f, e))[0].severity, Severity::Problem);
        };
        // No done.
        let e2: Vec<EventRec> = e.iter().filter(|x| x.id != 14).copied().collect();
        fail(&f, &e2, "done");
        // Adherence 850.
        let mut e3 = e.clone();
        e3[6] = st(7, 200, state::ZONE_END, 0, 6, 850, 1, 100, 40);
        fail(&f, &e3, "adherence");
        // Loading inside Fly.
        let mut f4 = f.clone();
        f4[160].set(Col::Flags, flags::LOADING);
        fail(&f4, &e, "loading");
        // The split not armed.
        let e5: Vec<EventRec> = e
            .iter()
            .map(|x| {
                if x.kind == EventKind::TitleSplitRt as u16 {
                    EventRec {
                        p: [x.p[0], x.p[1], 0, 0],
                        ..*x
                    }
                } else {
                    *x
                }
            })
            .collect();
        fail(&f, &e5, "split");
    }

    #[test]
    fn fov_text() {
        assert_eq!(fov_pair("fov: rendered 51.5 route 50"), Some((51.5, 50.0)));
        assert_eq!(fov_pair("fov: unknown"), None);
        // (Source::None has no strings: no fov text, so the check only warns.)
        let (f, e) = clean();
        let a = analyse(&view(&f, &e)).unwrap();
        assert!(a.checks.iter().any(|c| c.name == "fov" && c.warn_only));
    }

    #[test]
    fn no_route_no_verdicts() {
        let f: Vec<FrameRec> = (0..100).map(|n| frame(n, 16_000)).collect();
        let e = [ev(1, EventKind::TitleSplit, 50, 50, [0; 4])];
        let v = view(&f, &e);
        assert!(analyse(&v).is_none());
        assert!(
            route_split(&v).is_empty() && route_spots(&v).is_empty() && route_valid(&v).is_empty()
        );
        // Online: none either.
        let (f, e) = clean();
        let mut v = view(&f, &e);
        v.online = true;
        assert!(route_valid(&v).is_empty());
    }

    #[test]
    fn payloads_round_trip() {
        let e = st(1, 5, state::ZONE_END, 3, 1, 912, 4, 1800, 77);
        let s = StateEv::of(&e, "z04".into());
        assert_eq!(
            (
                s.state,
                s.zone,
                s.lap,
                s.flags,
                s.zone_frames,
                s.adherence,
                s.missed,
                s.camera_cm,
                s.body_cm
            ),
            (4, 3, 1, 1, 1800, 912, 4, 77, 50)
        );
        let yaw = (-12345i32) as u32 as u64;
        let t = Tick::of(&ev(
            2,
            EventKind::RouteTick,
            5,
            0,
            [
                pack_u32x2(61_000, 2 << 16 | 3),
                pack_u32x2(
                    u64::from((-687.5f32).to_bits()),
                    u64::from(400.25f32.to_bits()),
                ),
                pack_u32x2(u64::from(2.5f32.to_bits()), yaw),
                pack_u32x2(1500, 990),
            ],
        ));
        assert_eq!(
            (
                t.route_ms,
                t.zone,
                t.lap,
                t.x,
                t.y,
                t.z,
                t.speed_cms,
                t.adherence
            ),
            (61_000, 2, 3, -687.5, 400.25, 2.5, 1500, 990)
        );
        assert!((t.yaw + 123.45).abs() < 1e-3);
    }
}
