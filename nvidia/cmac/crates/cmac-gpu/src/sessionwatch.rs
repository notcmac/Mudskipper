//! What a long session changes: a line a minute with the figures that tell
//! a frame rate that fell for good from one that follows the scene.
//!
//! Reports of a run that is fine for 15 to 90 minutes and then stays at 2
//! to 10 fps until the title is started again show one signature in
//! `play.log`: the frame line's "ms on the GPU" (the wait for the card)
//! steps from a few ms to 50 to 500 and stays there, also in the pause
//! menu, with the card's own memory in use just under its budget. The
//! frame line does not say which of the layer's pools grew up to that
//! budget: the account of them (`crate::hostmem`) is a debug line. This
//! module says it at the default level, once a minute, as changes:
//!
//! - **the minute's line**: the world's frame rate and wait for the card
//!   over the minute beside the run's best minute, and every figure of
//!   the account with its change since the last line;
//! - **a warning** when a minute's wait for the card is several times the
//!   best minute's ([`COLLAPSE_TIMES`]), with what changed since the last
//!   minute that was still near the best: the step that came with the fall;
//! - **a scene break's summary**: a break is a stretch with next to no
//!   draws (a load, a full-screen menu, a cut to black: [`BREAK_DRAWS`])
//!   between two stretches of the world. Once the world has run again for
//!   [`SETTLE`] samples the line says the frame rate and the wait before
//!   and after, and what every figure changed by across the break. A
//!   cutscene drawn by the world's own passes with no cut to black is not
//!   a break by this test; the minute's lines cover it;
//! - **the counts' line** with each minute's (2026-12-29): how many host
//!   textures by kind, objects by pool and host pipelines there are, with
//!   the change since the last line and since the first minute in the world
//!   ([`counts`], [`Growth`]). A pool's MB do not say which of these grew
//!   over a session of hours.
//!
//! The figures are read only when a line needs them ([`Watch::feed`]'s
//! `figures`), so a second with no line costs a few float operations.
//! `CMAC_SESSION_WATCH=0` (or `off`, `false`, `no`) writes none, nor the
//! texture census (`CMAC_TEXTURE_CENSUS`, `crate::resource::census_minute`).

use std::sync::{Mutex, OnceLock};

/// Draws a frame from which a sample counts as the world.
const WORLD_DRAWS: f64 = 1000.0;
/// Draws a frame under which a sample counts as a scene break.
const BREAK_DRAWS: f64 = 500.0;
/// Samples under [`BREAK_DRAWS`] in a row that make a break.
const BREAK_SAMPLES: u32 = 3;
/// World samples in a row after a break before its summary is written.
const SETTLE: u32 = 20;
/// World samples kept for the "before" of a break.
const BEFORE: usize = 30;
/// Seconds between two of the minute's lines.
const EVERY: f64 = 60.0;
/// World samples a minute needs to be compared with the best.
const MINUTE_LEAST: u32 = 20;
/// A minute's wait for the card that is this many times the best
/// minute's, and at least [`COLLAPSE_LEAST_MS`], is said as a warning.
const COLLAPSE_TIMES: f64 = 4.0;
const COLLAPSE_LEAST_MS: f64 = 20.0;
/// A minute within this many times the best minute's wait (or under
/// [`COLLAPSE_LEAST_MS`]) is "still near the best".
const NEAR_TIMES: f64 = 2.0;
/// Changes under this many MB are left out of a list of changes.
const SAID_FROM_MB: i64 = 8;

/// One figure of the account.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Figure {
    pub(crate) name: &'static str,
    pub(crate) value: i64,
    /// Bytes, said in MB; otherwise a count.
    pub(crate) bytes: bool,
}

impl Figure {
    pub(crate) fn bytes(name: &'static str, value: u64) -> Self {
        Self {
            name,
            value: value as i64,
            bytes: true,
        }
    }
    pub(crate) fn count(name: &'static str, value: u64) -> Self {
        Self {
            name,
            value: value as i64,
            bytes: false,
        }
    }
    fn said(&self) -> i64 {
        if self.bytes {
            self.value >> 20
        } else {
            self.value
        }
    }
}

/// One second of the frame line.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    /// Seconds the sample covers.
    pub(crate) secs: f64,
    pub(crate) fps: f64,
    /// Of a frame, ms waiting for the card.
    pub(crate) gpu_ms: f64,
    pub(crate) draws: f64,
}

/// A line to write.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Line {
    Info(String),
    Warn(String),
}

#[derive(Debug, Clone, Copy, Default)]
struct Mean {
    fps: f64,
    gpu_ms: f64,
    n: u32,
}

impl Mean {
    fn add(&mut self, s: &Sample) {
        self.fps += s.fps;
        self.gpu_ms += s.gpu_ms;
        self.n += 1;
    }
    fn fps(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            self.fps / f64::from(self.n)
        }
    }
    fn gpu_ms(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            self.gpu_ms / f64::from(self.n)
        }
    }
}

struct Break {
    /// The world's mean before it, and the figures as it began.
    before: Mean,
    figures: Vec<Figure>,
    /// Seconds under [`BREAK_DRAWS`].
    secs: f64,
    /// World samples since it ended, and their mean.
    after: Mean,
}

/// The session's state (module comment). Fed once a second.
#[derive(Default)]
pub(crate) struct Watch {
    /// Seconds since the start, and at the last minute's line.
    now: f64,
    written: f64,
    minutes: u32,
    /// The world's samples of the minute being gathered.
    minute: Mean,
    /// The best minute so far (the lowest wait for the card).
    best: Option<Mean>,
    /// The figures at the last minute's line, and at the last minute that
    /// was near the best, with its number.
    last: Option<Vec<Figure>>,
    near: Option<(u32, Vec<Figure>)>,
    /// Whether the last compared minute was a collapsed one (the warning is
    /// written when one begins, not every minute of it).
    collapsed: bool,
    /// The last world samples, newest last.
    recent: Vec<Sample>,
    /// Samples under [`BREAK_DRAWS`] in a row, their seconds, and the
    /// figures read at the first of them.
    low: u32,
    low_secs: f64,
    low_figures: Option<Vec<Figure>>,
    /// Whether the world was seen at all (the start's menu is no break).
    world_seen: bool,
    open: Option<Break>,
    breaks: u32,
}

/// The changes from `from` to `to` worth saying, largest first: `name
/// +change (now value)`. Figures are matched by name.
fn changes(from: &[Figure], to: &[Figure]) -> String {
    let mut list: Vec<(i64, String)> = to
        .iter()
        .filter_map(|t| {
            let f = from.iter().find(|f| f.name == t.name)?;
            let d = t.said() - f.said();
            let least = if t.bytes { SAID_FROM_MB } else { 1 };
            (d.abs() >= least).then(|| (d, format!("{} {:+} (now {})", t.name, d, t.said())))
        })
        .collect();
    list.sort_by_key(|(d, _)| std::cmp::Reverse(d.abs()));
    if list.is_empty() {
        "nothing by 8 MB or more".to_owned()
    } else {
        list.into_iter()
            .map(|(_, s)| s)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Every figure with its change since `from` (where there is one).
fn all(from: Option<&[Figure]>, to: &[Figure]) -> String {
    to.iter()
        .filter(|t| t.value != 0)
        .map(|t| {
            let d = from
                .and_then(|f| f.iter().find(|f| f.name == t.name))
                .map(|f| t.said() - f.said());
            match d {
                Some(d) if d != 0 => format!("{} {} ({:+})", t.name, t.said(), d),
                _ => format!("{} {}", t.name, t.said()),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Watch {
    /// Takes a second's sample; `figures` reads the account and is called
    /// only when a line or a break's start needs it.
    pub(crate) fn feed(
        &mut self,
        s: Sample,
        figures: &mut dyn FnMut() -> Vec<Figure>,
    ) -> Vec<Line> {
        let mut lines = Vec::new();
        self.now += s.secs;
        if s.draws >= WORLD_DRAWS {
            self.world(s, figures, &mut lines);
        } else if s.draws < BREAK_DRAWS && self.world_seen {
            if self.low == 0 {
                self.low_figures = Some(figures());
                self.low_secs = 0.0;
            }
            self.low += 1;
            self.low_secs += s.secs;
            if let Some(open) = self.open.as_mut() {
                // The world did not settle after the break before: the two are one.
                open.secs += s.secs;
                open.after = Mean::default();
            }
        }
        if self.now - self.written >= EVERY {
            self.minute_line(figures, &mut lines);
        }
        lines
    }

    fn world(
        &mut self,
        s: Sample,
        figures: &mut dyn FnMut() -> Vec<Figure>,
        lines: &mut Vec<Line>,
    ) {
        self.world_seen = true;
        if self.low >= BREAK_SAMPLES && self.open.is_none() {
            let mut before = Mean::default();
            self.recent.iter().for_each(|r| before.add(r));
            self.open = Some(Break {
                before,
                figures: self.low_figures.take().unwrap_or_default(),
                secs: self.low_secs,
                after: Mean::default(),
            });
        }
        self.low = 0;
        self.minute.add(&s);
        if let Some(open) = self.open.as_mut() {
            open.after.add(&s);
        }
        if let Some(b) = self.open.take_if(|o| o.after.n >= SETTLE) {
            self.breaks += 1;
            let now = figures();
            lines.push(Line::Info(format!(
                "session watch: scene break {} ({:.0} s with under {BREAK_DRAWS:.0} draws a frame: a load, a menu or a cut to \
                 black) and {SETTLE} s of the world since: before it {:.1} fps with {:.1} ms a frame waiting for the GPU, \
                 after it {:.1} fps with {:.1} ms; changed across it, MB: {}",
                self.breaks,
                b.secs,
                b.before.fps(),
                b.before.gpu_ms(),
                b.after.fps(),
                b.after.gpu_ms(),
                changes(&b.figures, &now),
            )));
            self.recent.clear();
        }
        if self.recent.len() == BEFORE {
            self.recent.remove(0);
        }
        self.recent.push(s);
    }

    fn minute_line(&mut self, figures: &mut dyn FnMut() -> Vec<Figure>, lines: &mut Vec<Line>) {
        self.written = self.now;
        self.minutes += 1;
        let now = figures();
        let m = std::mem::take(&mut self.minute);
        let world = if m.n == 0 {
            "no second of it in the world".to_owned()
        } else {
            format!(
                "in the world {:.1} fps with {:.1} ms a frame waiting for the GPU",
                m.fps(),
                m.gpu_ms()
            )
        };
        let best = self.best.map_or_else(String::new, |b| {
            format!(
                " (the run's best minute: {:.1} fps with {:.1} ms)",
                b.fps(),
                b.gpu_ms()
            )
        });
        lines.push(Line::Info(format!(
            "session watch (CMAC_SESSION_WATCH=0 for none): minute {}: {world}{best}; MB and counts now, with the change since \
             the last line: {}",
            self.minutes,
            all(self.last.as_deref(), &now),
        )));
        if m.n >= MINUTE_LEAST {
            let best = *self.best.get_or_insert(m);
            let near = m.gpu_ms() < COLLAPSE_LEAST_MS || m.gpu_ms() <= best.gpu_ms() * NEAR_TIMES;
            let collapsed =
                m.gpu_ms() >= COLLAPSE_LEAST_MS && m.gpu_ms() >= best.gpu_ms() * COLLAPSE_TIMES;
            if collapsed && !self.collapsed {
                let since = self.near.as_ref().map_or_else(
                    || "no earlier minute of this run was near the best".to_owned(),
                    |(minute, then)| {
                        format!(
                            "changed since minute {minute}, the last near the best, MB: {}",
                            changes(then, &now)
                        )
                    },
                );
                lines.push(Line::Warn(format!(
                    "session watch: frames wait for the GPU {:.1} ms in the world this minute, {:.0} times the run's best \
                     minute ({:.1} ms): {:.1} fps against {:.1}. When this stays, also in a menu, the system has likely moved \
                     memory of the layer's off the card (the card's own use at its budget); starting the title again undoes \
                     it. {since}",
                    m.gpu_ms(),
                    m.gpu_ms() / best.gpu_ms().max(0.1),
                    best.gpu_ms(),
                    m.fps(),
                    best.fps(),
                )));
            }
            if collapsed || near {
                self.collapsed = collapsed;
            }
            if near {
                self.near = Some((self.minutes, now.clone()));
            }
            if m.gpu_ms() < best.gpu_ms() {
                self.best = Some(m);
            }
        }
        self.last = Some(now);
    }
}

fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| {
            v != "0"
                && !v.eq_ignore_ascii_case("off")
                && !v.eq_ignore_ascii_case("false")
                && !v.eq_ignore_ascii_case("no")
        })
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| flag_on(std::env::var_os("CMAC_SESSION_WATCH").as_deref()))
}

/// The account's figures as they stand: the system's count, the layer's
/// pools on the card, its heaps' free space, what is on the card in no
/// pool of the layer's, and the process's and the system's commit.
fn figures() -> Vec<Figure> {
    use crate::hostmem::Place;
    let a = crate::hostmem::now();
    let card = a.total(Place::Card);
    let mut out = Vec::with_capacity(24);
    if let Some([own, shared]) =
        crate::host::host_if_initialized().and_then(|h| h.video_memory_groups())
    {
        out.push(Figure::bytes("the card's own in use", own[1]));
        out.push(Figure::bytes("its budget", own[0]));
        out.push(Figure::bytes(
            "the PC's shared with the card in use",
            shared[1],
        ));
        out.push(Figure {
            name: "on the card in no pool",
            value: own[1] as i64 - card as i64,
            bytes: true,
        });
    }
    out.push(Figure::bytes("the layer's pools on the card", card));
    for (pool, bytes) in a.largest(Place::Card) {
        out.push(Figure::bytes(pool.name(), bytes));
    }
    out.push(Figure::bytes(
        "kept mip textures (of the streamed)",
        crate::mips::kept_bytes(),
    ));
    out.push(Figure::bytes(
        "free in the layer's heaps on the card",
        a.free[Place::Card as usize],
    ));
    out.push(Figure::bytes(
        "free in the streamed textures' heaps",
        a.streamed_free,
    ));
    out.push(Figure::bytes(
        "the layer's in the PC's memory",
        a.total(Place::Pc),
    ));
    let [.., heaps, released] = crate::heaps::counts();
    out.push(Figure::count("heaps of placed buffers held", heaps));
    out.push(Figure::count("heaps of placed buffers released", released));
    // Last, so the figures before keep their places: the process's commit
    // (its private bytes), then the system's, to tell the two apart.
    out.push(Figure::bytes("the process's commit", crate::host::private_bytes()));
    if let Some((used, _)) = crate::host::system_commit() {
        out.push(Figure::bytes("the system's commit", used));
    }
    out
}

/// Figures under one heading of the counts' line.
type Group = (&'static str, Vec<Figure>);

/// What a long session makes and lets go of (2026-12-29): the title's
/// textures and their host copies by kind, the host pipelines, and how many
/// objects each pool of the account's holds. Atomics alone, counted where
/// one is made or let go: no lock, and no walk of anything.
///
/// "Held past their release" is what the device has alive of the texture
/// objects less what the layer still names: a texture the title and the
/// layer let go of that something keeps a reference to (a descriptor slot
/// showing it, for as long as the title does not write that slot again).
/// A texture just made or just let go is in it for a moment, and its MB are
/// off by what a heap of a texture's own is larger than the texture.
fn counts() -> [Group; 3] {
    use crate::resource::CopyKind;
    use std::sync::atomic::Ordering::Relaxed;
    let mut textures = vec![
        Figure::count("the title's alive", crate::resource::title_textures()),
        Figure::count("host copies made so far", crate::resource::COPIES_MADE.load(Relaxed)),
    ];
    let mut named = [0u64; 2];
    for (kind, [n, bytes]) in CopyKind::ALL.into_iter().zip(crate::resource::copies_alive()) {
        textures.push(Figure::count(kind.name(), n));
        textures.push(Figure::bytes(kind.name(), bytes));
        if kind.texture_object() {
            named = [named[0] + n, named[1] + bytes];
        }
    }
    let [n, bytes] = crate::hostmem::textures_alive();
    textures.push(Figure::count("held past their release", n.saturating_sub(named[0])));
    textures.push(Figure::bytes("held past their release", bytes.saturating_sub(named[1])));
    let [made, loaded, _, _] = crate::pipeline::host_counts();
    let pipelines = vec![
        Figure::count("made so far", made),
        Figure::count("loaded so far", loaded),
        Figure::count("pipelines alive", crate::hostmem::pipelines_alive()),
    ];
    let objects = crate::hostmem::POOLS
        .into_iter()
        .zip(crate::hostmem::objects())
        .map(|(pool, n)| Figure::count(pool.name(), n))
        .collect();
    [("host textures", textures), ("host pipelines", pipelines), ("objects by pool", objects)]
}

/// The counts' line over the session: what it says the changes against.
struct Growth {
    last: Vec<Figure>,
    /// The first line once a minute was in the world, and its number: what
    /// the load makes is no growth.
    first: Option<(u32, Vec<Figure>)>,
}

impl Growth {
    const START: Growth = Growth { last: Vec::new(), first: None };

    /// Minute `minute`'s line; `world`: a minute of the run was in the world.
    /// A figure that is 0 and was 0 is left out, and so are the brackets of
    /// one with no change.
    fn line(&mut self, minute: u32, world: bool, now: &[Group]) -> String {
        let all: Vec<Figure> = now.iter().flat_map(|(_, figures)| figures.iter().cloned()).collect();
        if world && self.first.is_none() {
            self.first = Some((minute, all.clone()));
        }
        let none: &[Figure] = &[];
        let (since, first) = match &self.first {
            Some((minute, first)) => (format!("minute {minute}"), first.as_slice()),
            None => ("the first in the world, not here yet".to_owned(), none),
        };
        let one = |f: &Figure| {
            let change = |then: &[Figure]| {
                then.iter().find(|t| t.name == f.name && t.bytes == f.bytes).map_or(0, |t| f.said() - t.said())
            };
            let changes = (change(&self.last), change(first));
            let unit = if f.bytes { " MB" } else { "" };
            match changes {
                (0, 0) if f.value == 0 => None,
                (0, 0) => Some(format!("{} {}{unit}", f.name, f.said())),
                (minute, session) => Some(format!("{} {}{unit} ({minute:+}, {session:+})", f.name, f.said())),
            }
        };
        let groups: Vec<String> = now
            .iter()
            .map(|(heading, figures)| {
                format!("{heading}: {}", figures.iter().filter_map(one).collect::<Vec<_>>().join(", "))
            })
            .collect();
        let line = format!(
            "session counts: minute {minute}, in brackets the change since the last line and since {since}; {}",
            groups.join("; ")
        );
        self.last = all;
        line
    }
}

/// The scene as this watch tells breaks, for the self-tuning shaders
/// (`crate::tune`, the learning plan's F4 "one scene clock", 2026-12-23): a
/// number that goes up by one as each break begins (the world back after
/// [`BREAK_SAMPLES`] samples under [`BREAK_DRAWS`]; a break resumed before
/// the world settled is the same break, as the watch counts it), and the
/// seconds of world since the last sample under [`BREAK_DRAWS`]. Fed by
/// [`second`] before its switch is read, so it runs with the watch's lines
/// off. The log's "scene break N" is this clock's scene N once settled.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct SceneClock {
    scene: u32,
    steady_s: f64,
    in_world: bool,
    world_seen: bool,
    low: u32,
    /// World samples since the open break began, while it has not settled.
    open: Option<u32>,
}

impl SceneClock {
    const START: SceneClock = SceneClock {
        scene: 0,
        steady_s: 0.0,
        in_world: false,
        world_seen: false,
        low: 0,
        open: None,
    };

    /// One second's sample: its length and its draws a frame.
    pub(crate) fn feed(&mut self, secs: f64, draws: f64) {
        if draws >= WORLD_DRAWS {
            self.world_seen = true;
            if self.low >= BREAK_SAMPLES && self.open.is_none() {
                self.scene += 1;
                self.open = Some(0);
            }
            self.low = 0;
            if let Some(n) = self.open.as_mut() {
                *n += 1;
                if *n >= SETTLE {
                    self.open = None;
                }
            }
            self.steady_s += secs;
            self.in_world = true;
        } else {
            self.in_world = false;
            if draws < BREAK_DRAWS {
                self.steady_s = 0.0;
                if self.world_seen {
                    self.low += 1;
                    if let Some(n) = self.open.as_mut() {
                        // The world did not settle after the break: the two are one.
                        *n = 0;
                    }
                }
            }
        }
    }

    pub(crate) fn scene(&self) -> u32 {
        self.scene
    }

    pub(crate) fn steady_s(&self) -> f64 {
        self.steady_s
    }

    pub(crate) fn in_world(&self) -> bool {
        self.in_world
    }
}

static CLOCK: Mutex<SceneClock> = Mutex::new(SceneClock::START);

fn clock_feed(secs: f64, draws: f64) {
    CLOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .feed(secs, draws);
}

/// The clock as it stands (see [`SceneClock`]).
pub(crate) fn clock() -> SceneClock {
    *CLOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The current scene's number in this run (0 before the first break).
pub(crate) fn scene() -> u32 {
    clock().scene()
}

/// Seconds of world since the last sample under [`BREAK_DRAWS`] (0 in a break).
pub(crate) fn steady_s() -> f32 {
    clock().steady_s() as f32
}

/// Once a second, from the frame line: the second's frame rate, wait for
/// the card of a frame and draws a frame.
pub(crate) fn second(secs: f64, fps: f64, gpu_ms: f64, draws: f64) {
    // The scene clock first, with the watch's lines on or off (2026-12-23).
    clock_feed(secs, draws);
    // (o66-measure: its 5 s and minute lines; CMAC_AMD_O66_MEASURE on an AMD card only.)
    crate::amd_speed::o66_measure::second(secs, fps);
    if !enabled() {
        return;
    }
    // The flicker hunt's counts (`crate::flickerwatch`): which ones this
    // build has, said once at the first second, and the second's frames and
    // draws for its totals. 2026-12-22.
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| tracing::info!("{}", crate::flickerwatch::start_line()));
    crate::flickerwatch::second(secs, fps, draws);
    static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
    let (lines, minute, number, world) = {
        let mut w = WATCH
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let w = w.get_or_insert_with(Watch::default);
        let minutes = w.minutes;
        let lines = w.feed(
            Sample {
                secs,
                fps,
                gpu_ms,
                draws,
            },
            &mut figures,
        );
        // (A best minute: one has been in the world.)
        (lines, w.minutes != minutes, w.minutes, w.best.is_some())
    };
    for line in lines {
        match line {
            Line::Info(l) => tracing::info!("{l}"),
            Line::Warn(l) => tracing::warn!("{l}"),
        }
    }
    // With each minute's line, the counts behind the pools' MB, and the
    // texture census where it is asked for, on a thread of its own. 2026-12-29.
    if minute {
        static GROWTH: Mutex<Growth> = Mutex::new(Growth::START);
        let line = GROWTH.lock().unwrap_or_else(std::sync::PoisonError::into_inner).line(number, world, &counts());
        tracing::info!("{line}");
        crate::resource::census_minute(number, world);
    }
    // With each minute's line, what became of the card detile's pieces
    // (`crate::detile_gpu::tally`): a line of its own, so the figures above
    // keep their places and their text. None while nothing was counted.
    // 2026-12-22.
    if minute && let Some(l) = crate::detile_gpu::tally::minute() {
        tracing::info!("{l}");
    }
    // And the flicker hunt's counts, a third line (`crate::flickerwatch`).
    if minute {
        tracing::info!("{}", crate::flickerwatch::minute());
    }
    // And the streamed memory's (`crate::pager::minute`), 2026-12-22.
    if minute && let Some(l) = crate::pager::minute() {
        tracing::info!("{l}");
    }
    // And the space inside the streamed textures' heaps and the streamed
    // geometry's chunks: what is stranded, and what was packed. 2026-12-25.
    if minute {
        for l in [crate::mips::heaps_minute(), crate::pieces::minute()].into_iter().flatten() {
            tracing::info!("{l}");
        }
    }
    // And what is made ahead of need (`crate::madeahead`: the copy slabs, the
    // buffers made ahead, the card pool): in use, free, refused. 2026-12-22.
    if minute {
        crate::madeahead::minute();
    }
    // 2026-12-22. And the lines of the code above this crate.
    if minute {
        let also = ALSO_EACH_MINUTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        for l in also.into_iter().filter_map(|line| line()) {
            tracing::info!("{l}");
        }
    }
}

/// What [`also_each_minute`] was given.
static ALSO_EACH_MINUTE: Mutex<Vec<fn() -> Option<String>>> = Mutex::new(Vec::new());

/// Has `line` asked for a line to write with each minute's of this watch
/// (none written for a None). For counters outside this crate: the split
/// lighting's, `apps/cmac` `subrender/schedule.rs` (2026-12-22).
pub fn also_each_minute(line: fn() -> Option<String>) {
    ALSO_EACH_MINUTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(fps: f64, gpu_ms: f64, draws: f64) -> Sample {
        Sample {
            secs: 1.0,
            fps,
            gpu_ms,
            draws,
        }
    }

    /// Feeds `n` samples with figures from `mb` (the card's use and one pool, in MB).
    fn run(w: &mut Watch, n: u32, sample: Sample, mb: (u64, u64), reads: &mut u32) -> Vec<Line> {
        let mut lines = Vec::new();
        for _ in 0..n {
            lines.extend(w.feed(sample, &mut || {
                *reads += 1;
                vec![
                    Figure::bytes("the card's own in use", mb.0 << 20),
                    Figure::bytes("streamed textures", mb.1 << 20),
                    Figure::count("heaps of placed buffers held", 3),
                ]
            }));
        }
        lines
    }

    #[test]
    fn the_switch_is_on_unless_turned_off() {
        use std::ffi::OsStr;
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        for off in ["0", "off", "FALSE", " no "] {
            assert!(!flag_on(Some(OsStr::new(off))));
        }
    }

    #[test]
    fn a_minute_writes_one_line_and_reads_the_figures_once() {
        let (mut w, mut reads) = (Watch::default(), 0);
        let lines = run(&mut w, 59, s(60.0, 2.0, 5000.0), (6000, 3000), &mut reads);
        assert!(lines.is_empty());
        assert_eq!(reads, 0, "a second with no line reads nothing");
        let lines = run(&mut w, 1, s(60.0, 2.0, 5000.0), (6000, 3000), &mut reads);
        assert_eq!(reads, 1);
        let [Line::Info(l)] = &lines[..] else {
            panic!("{lines:?}")
        };
        assert!(
            l.contains("minute 1: in the world 60.0 fps with 2.0 ms"),
            "{l}"
        );
        assert!(
            l.contains("the card's own in use 6000, streamed textures 3000"),
            "{l}"
        );
        // The next minute says the change.
        let lines = run(&mut w, 60, s(58.0, 2.5, 5000.0), (6400, 3350), &mut reads);
        let [Line::Info(l)] = &lines[..] else {
            panic!("{lines:?}")
        };
        assert!(
            l.contains("the card's own in use 6400 (+400), streamed textures 3350 (+350)"),
            "{l}"
        );
        assert!(
            l.contains("the run's best minute: 60.0 fps with 2.0 ms"),
            "{l}"
        );
        assert!(l.contains("heaps of placed buffers held 3"), "{l}");
    }

    #[test]
    fn a_wait_that_steps_up_is_warned_once_with_what_changed_since_the_last_good_minute() {
        let (mut w, mut reads) = (Watch::default(), 0);
        assert_eq!(
            run(&mut w, 60, s(30.0, 2.0, 6000.0), (6000, 3000), &mut reads).len(),
            1
        );
        assert_eq!(
            run(&mut w, 60, s(29.0, 3.0, 6000.0), (6500, 3400), &mut reads).len(),
            1
        );
        // The fall (issue #3789's figures: 0.8-5 ms to 90-128 ms).
        let lines = run(&mut w, 60, s(5.0, 110.0, 8000.0), (6850, 3720), &mut reads);
        let [Line::Info(_), Line::Warn(l)] = &lines[..] else {
            panic!("{lines:?}")
        };
        assert!(
            l.contains(
                "110.0 ms in the world this minute, 55 times the run's best minute (2.0 ms)"
            ),
            "{l}"
        );
        assert!(
            l.contains("changed since minute 2, the last near the best"),
            "{l}"
        );
        assert!(
            l.contains("the card's own in use +350 (now 6850), streamed textures +320 (now 3720)"),
            "{l}"
        );
        // It stays: no second warning.
        let lines = run(&mut w, 120, s(5.0, 115.0, 8000.0), (6850, 3720), &mut reads);
        assert!(
            lines.iter().all(|l| matches!(l, Line::Info(_))),
            "{lines:?}"
        );
        // It recovers and falls again: warned again.
        run(&mut w, 60, s(30.0, 2.5, 6000.0), (6000, 3000), &mut reads);
        let lines = run(&mut w, 60, s(5.0, 100.0, 8000.0), (6900, 3800), &mut reads);
        assert!(
            lines.iter().any(|l| matches!(l, Line::Warn(_))),
            "{lines:?}"
        );
    }

    #[test]
    fn a_heavy_scene_that_only_doubles_the_wait_is_not_warned() {
        let (mut w, mut reads) = (Watch::default(), 0);
        run(&mut w, 60, s(40.0, 4.0, 4000.0), (6000, 3000), &mut reads);
        let lines = run(&mut w, 60, s(30.0, 14.0, 11000.0), (6000, 3000), &mut reads);
        assert!(
            lines.iter().all(|l| matches!(l, Line::Info(_))),
            "{lines:?}"
        );
        // Under the least wait nothing is a collapse, whatever the ratio.
        let (mut w, mut reads) = (Watch::default(), 0);
        run(&mut w, 60, s(60.0, 0.1, 4000.0), (6000, 3000), &mut reads);
        let lines = run(&mut w, 60, s(40.0, 9.0, 9000.0), (6000, 3000), &mut reads);
        assert!(
            lines.iter().all(|l| matches!(l, Line::Info(_))),
            "{lines:?}"
        );
    }

    #[test]
    fn a_scene_break_is_summed_up_once_the_world_has_settled() {
        let (mut w, mut reads) = (Watch::default(), 0);
        assert!(run(&mut w, 30, s(30.0, 2.0, 6000.0), (6000, 3000), &mut reads).is_empty());
        // A break of 8 s: its figures are read once, as it begins.
        assert!(run(&mut w, 8, s(30.0, 0.0, 90.0), (6000, 3000), &mut reads).is_empty());
        assert_eq!(reads, 1);
        assert!(run(&mut w, 19, s(12.0, 60.0, 7000.0), (6700, 3600), &mut reads).is_empty());
        let lines = run(&mut w, 1, s(12.0, 60.0, 7000.0), (6700, 3600), &mut reads);
        let [Line::Info(l)] = &lines[..] else {
            panic!("{lines:?}")
        };
        assert!(
            l.contains("scene break 1 (8 s with under 500 draws a frame"),
            "{l}"
        );
        assert!(l.contains("before it 30.0 fps with 2.0 ms a frame waiting for the GPU, after it 12.0 fps with 60.0 ms"), "{l}");
        assert!(
            l.contains("the card's own in use +700 (now 6700), streamed textures +600 (now 3600)"),
            "{l}"
        );
    }

    #[test]
    fn the_start_and_a_short_dip_are_no_break() {
        let (mut w, mut reads) = (Watch::default(), 0);
        // The start's menu, before any world.
        run(&mut w, 40, s(60.0, 0.0, 13.0), (2000, 0), &mut reads);
        // Two low seconds in the world.
        run(&mut w, 10, s(30.0, 2.0, 6000.0), (6000, 3000), &mut reads);
        run(&mut w, 2, s(30.0, 0.0, 90.0), (6000, 3000), &mut reads);
        let lines = run(&mut w, 40, s(30.0, 2.0, 6000.0), (6000, 3000), &mut reads);
        assert!(
            lines
                .iter()
                .all(|l| matches!(l, Line::Info(t) if !t.contains("scene break"))),
            "{lines:?}"
        );
    }

    #[test]
    fn a_break_resumed_before_the_world_settled_is_one_break() {
        let (mut w, mut reads) = (Watch::default(), 0);
        // 54 s in all: no minute's line among them.
        run(&mut w, 20, s(30.0, 2.0, 6000.0), (6000, 3000), &mut reads);
        run(&mut w, 5, s(30.0, 0.0, 90.0), (6000, 3000), &mut reads);
        assert!(run(&mut w, 5, s(30.0, 2.0, 6000.0), (6100, 3100), &mut reads).is_empty());
        run(&mut w, 4, s(30.0, 0.0, 90.0), (6100, 3100), &mut reads);
        let lines = run(&mut w, 20, s(30.0, 2.0, 6000.0), (6300, 3200), &mut reads);
        let [Line::Info(l)] = &lines[..] else {
            panic!("{lines:?}")
        };
        assert!(l.contains("scene break 1 (9 s"), "{l}");
        assert!(l.contains("the card's own in use +300 (now 6300)"), "{l}");
    }

    /// The scene clock's number is the watch's breaks, summed up and open,
    /// over the same samples (the clock is fed before the watch's switch is
    /// read; this is the pure clock under it, so it holds with the watch off).
    #[test]
    fn scene_clock_agrees_with_the_session_watch() {
        let (mut w, mut reads) = (Watch::default(), 0);
        let mut c = SceneClock::default();
        assert_eq!(c, SceneClock::START);
        let plan: [(u32, f64); 14] = [
            (40, 13.0),
            (30, 6000.0),
            (8, 90.0),
            (25, 7000.0),
            (2, 90.0),
            (12, 6000.0),
            (5, 90.0),
            (5, 6000.0),
            (4, 90.0),
            (20, 6000.0),
            (3, 700.0),
            (15, 6000.0),
            (6, 90.0),
            (3, 6000.0),
        ];
        for (n, draws) in plan {
            for _ in 0..n {
                run(&mut w, 1, s(30.0, 2.0, draws), (6000, 3000), &mut reads);
                c.feed(1.0, draws);
                assert_eq!(
                    c.scene(),
                    w.breaks + u32::from(w.open.is_some()),
                    "{n} x {draws}"
                );
            }
        }
        assert_eq!(c.scene(), 3);
        assert_eq!(c.steady_s(), 3.0);
        assert!(c.in_world());
        c.feed(1.0, 90.0);
        assert_eq!((c.steady_s(), c.in_world()), (0.0, false));
        // A second between the two lines neither counts nor breaks.
        c.feed(1.0, 6000.0);
        c.feed(1.0, 700.0);
        assert_eq!((c.steady_s(), c.in_world()), (1.0, false));
    }

    #[test]
    fn changes_leave_out_what_moved_under_8_mb_and_say_counts_from_one() {
        let from = [
            Figure::bytes("a", 100 << 20),
            Figure::bytes("b", 100 << 20),
            Figure::count("heaps", 3),
        ];
        let to = [
            Figure::bytes("a", 107 << 20),
            Figure::bytes("b", 40 << 20),
            Figure::count("heaps", 5),
        ];
        assert_eq!(changes(&from, &to), "b -60 (now 40), heaps +2 (now 5)");
        assert_eq!(changes(&from, &from), "nothing by 8 MB or more");
    }

    /// The counts' line (2026-12-29) over four minutes: `depth` copies and
    /// their MB, and the pipelines made.
    #[test]
    fn the_counts_say_what_came_and_went_since_the_last_line_and_since_the_world_began() {
        let at = |depth: u64, mb: u64, made: u64| -> [Group; 2] {
            [
                ("host textures", vec![Figure::count("depth", depth), Figure::bytes("depth", mb << 20)]),
                ("host pipelines", vec![Figure::count("made so far", made)]),
            ]
        };
        let mut g = Growth::START;
        // Before the world: no first line to tell the session's growth from.
        assert_eq!(
            g.line(1, false, &at(0, 0, 900)),
            "session counts: minute 1, in brackets the change since the last line and since the first in the world, not \
             here yet; host textures: ; host pipelines: made so far 900"
        );
        assert_eq!(
            g.line(2, true, &at(40, 300, 1000)),
            "session counts: minute 2, in brackets the change since the last line and since minute 2; host textures: depth \
             40 (+40, +0), depth 300 MB (+300, +0); host pipelines: made so far 1000 (+100, +0)"
        );
        // Up.
        assert_eq!(
            g.line(3, true, &at(45, 310, 1000)),
            "session counts: minute 3, in brackets the change since the last line and since minute 2; host textures: depth \
             45 (+5, +5), depth 310 MB (+10, +10); host pipelines: made so far 1000"
        );
        // And down, to nothing: still said, as it changed.
        assert_eq!(
            g.line(4, true, &at(0, 0, 1007)),
            "session counts: minute 4, in brackets the change since the last line and since minute 2; host textures: depth \
             0 (-45, -40), depth 0 MB (-310, -300); host pipelines: made so far 1007 (+7, +7)"
        );
    }

    /// Every figure of the counts' line has a name of its own (with its
    /// unit), or its change would be told against another's.
    #[test]
    fn no_two_counts_share_a_name() {
        let mut seen = std::collections::BTreeSet::new();
        for (heading, figures) in counts() {
            for f in figures {
                assert!(seen.insert((f.name, f.bytes)), "{heading}: {}", f.name);
            }
        }
    }
}
