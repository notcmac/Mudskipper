//! 2026-12-22. The card's time by pass (`CMAC_CARD_PASS_TIMES=1`; nothing
//! otherwise): one line every ten seconds with the average and the worst
//! milliseconds a frame of each group of work.
//!
//! Why beside `CMAC_CARD_TIMES`: that one takes a timestamp wherever the
//! draws change pipeline (thousands a frame, the lists' read-backs measured
//! at 1.5 ms a frame of card time) and sums by program, over five seconds
//! and with no worst frame. This one takes the profiler's coarse marks
//! (a timestamp where draws go to another set of targets, where a dispatch
//! is of another program, where the layer's own work begins, where the
//! title's render phase changes) and answers the first question: which pass
//! is heavy, and in which frames.
//!
//! A group holds from frame to frame by what it is named by:
//! - the title's render phase (`title_records`; named for 48 phases in
//!   `cmac_game::hooks`, and carried through the written-down lists by
//!   `crate::list::thin`'s phase word), then
//! - draws: the size and count of the targets bound (`draws 1707x960, 4
//!   targets and depth`); dispatches: a family of programs known by hash
//!   ([`FAMILIES`]) or "other programs" (on an AMD card since 2026-12-25 a
//!   run of them takes one mark, [`family_mark`]: cut plan T2);
//! - the layer's own stages under their own names ("layer: ..."), outside
//!   any phase: DLSS and Ray Reconstruction, frame generation's copies, the
//!   present's copy, ray-tracing structure builds, uploads, copies.
//!
//! A frame here is the time between two of the title's presents on the
//! queue's own clock ([`frame`] reads it at each present). A stretch goes
//! to the frame it began in, so "worst" is the most a group took between
//! two presents. The work the card runs between two presents is about one
//! frame's, though not all of one frame's: the card runs behind the
//! recording. Lists land some frames after they ran; a frame is counted
//! once it is [`KEEP`] presents old, and what lands later still counts in
//! the averages only ("late").
//!
//! What measuring costs is said in the line itself: the timestamps and
//! lists a frame, the card time of the lists' read-backs by one in
//! [`PROBE_EVERY`] measured, the processor time of the clock readings and of
//! the sums. What the timestamps themselves take from the card is not in
//! it: that is the difference between a run with the switch and one
//! without.

use super::{AFTER_UPSCALER, Mark, PROBE_EVERY, READ_BACKS_NAME, START};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Whether the card's time is summed by pass (`CMAC_CARD_PASS_TIMES` on, in
/// the switch words of `cmac_core::switch`). Read once.
#[inline(always)]
pub(crate) fn on() -> bool {
    static STATE: AtomicU8 = AtomicU8::new(0);
    match STATE.load(Ordering::Relaxed) {
        0 => on_init(&STATE),
        state => state == 2,
    }
}

#[cold]
#[inline(never)]
fn on_init(state: &AtomicU8) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = cmac_core::switch::on("CMAC_CARD_PASS_TIMES");
        tracing::info!(
            "card pass times (CMAC_CARD_PASS_TIMES): {}",
            if on {
                "on: a line every 10 s with each group's average and worst ms a frame; every kind of each line goes \
                 to the file CMAC_CARD_PASS_TIMES_FILE names, if it names one"
            } else {
                "off (0): no timestamp is taken for it"
            }
        );
        on
    });
    state.store(1 + u8::from(on), Ordering::Relaxed);
    on
}

/// Seconds between two lines.
const REPORT_SECS: u64 = 10;

/// A frame is counted once it is this many presents old: lists land behind
/// their run (frame generation's own up to a frame later than the flights
/// around them).
const KEEP: usize = 8;

/// Groups a line names, the heaviest first; the rest is one sum.
const SHOWN: usize = 32;

/// Kinds kept apart; what comes after goes under one name.
const MOST_KINDS: usize = 4096;

/// The phase of work recorded outside every named render phase.
const NO_PHASE: &str = "no phase";

/// The group of every list's start ([`START`]): under written-down lists a
/// list begins before its first phase word.
const STARTS: &str = "list starts (clears, copies and barriers before a list's first draw or dispatch)";

/// The compute programs known by what they are for, by their hash: the
/// families a line groups dispatches by. READ IN OUR TREE: the first lines
/// of `shaders/replace/<hash>.compute.hlsl`, which name each program as the
/// title's own listing does.
const FAMILIES: &[(&str, &[&str])] = &[
    (
        "ray-traced shadows",
        &[
            "002e93a6cc2aa355", "07c93bfb77fecebb", "0e64f14fae060d04", "96ccb14ef981fd85", "559d9f0184e15fe3",
            "4e816e1ef600ddcf", "dbdbf36298727135", "1250dc0656b3c091", "221925bf9ed4e06e", "22f3f0f74693bff9",
            "43ce3255529b200a", "534b3645dd344ab2", "693d1d787d4a22eb", "7ec122fc9eedf367", "813783478ebb80e6",
            "881646f629ed5b13", "9701445db7a7e2f9", "9ad3577822ed8af2", "a41f0b553a07e79d", "a96bb7e19625fc8d",
            "b1e1f8b58b12a8bb", "c2d3fdeffa839418", "d50c03da6d935d87", "e9c39e7efe3c508d", "f656e96a62bb116b",
            "fb515ca95d694c18", "ffd9788ba9fec033", "51ada146938b49a2", "32ed072b9f845048", "b0f711280e298008",
            "17829ac71aab4e8d", "a1b20bc47e3c9597", "afeea48bbb9913ad", "e8c962358d862e3f",
        ],
    ),
    (
        "ray-traced reflections (V-buffer trace)",
        &[
            "08e50a381bf0a55d", "0fa0a1fcb90a8d21", "381ef16494cc782d", "41d9434155880e8a", "6d7fe7745ab9c6d8",
            "8e5d070d8d4793ea", "be59cd593738e557",
        ],
    ),
    (
        "ray-traced GI (screen probes' rays)",
        &[
            "0f9382de73901605", "306e8053bb5c7b83", "3adb6fc86da11a5b", "9ac4b1d124bf5473", "ca91c1392fd098a4",
            "d5f6125b52723fc9", "f22a76fcb967ee59", "f76abe011ea678b3",
        ],
    ),
    (
        "ray-traced irradiance cache",
        &["5f13c9550dc4ab39", "a74a0746279f960d", "b58eb3ca6ee46427", "f607780aa8e502d0"],
    ),
    (
        "ray-traced gathers (primary, alpha, deferred)",
        &[
            "3592426e3e9142d8", "aeb93e0888250bd3", "36f04a4ed0ad1d9b", "3d121c93c7f9a057", "be1e7049f0bd75d0",
            "c44697c4f620d86e", "47c46db387f30d7e", "645f920002a6a43f",
        ],
    ),
    ("GI resolve (probe sampling, temporal)", &["2dc364df5d3278b8", "940c2635dc1312f4", "34fb51b8a0312e82"]),
    (
        "water volumetrics",
        &[
            "6871d6e4b3ac9a10", "926c46bab3b86bd6", "a10179ab7eda0dc3", "6f225b641c5b0708", "1aa247ed3653b616",
            "d3c330847c597f3c", "ecbdc68c0c21db6f", "07fb4c723c4241ed", "d72397c79be4bd1a",
        ],
    ),
    (
        "volumetrics (froxel march, clouds, fluid)",
        &["6697dff15287e544", "0908c3a85098c08c", "a25ed0e3d4d521ba", "136986812880cead"],
    ),
    ("tiled cascade shadows", &["191ecaed66eea3b1"]),
    (
        "projected decals",
        &["1f1fbd86759b3da2", "b96880482a17f632", "c4183d3cbee28e8e", "e4a9f58e3acfcf7b"],
    ),
    (
        "tile classification and sorts",
        &["b8f3f7979d6bbc50", "eae3498e6553afa8", "b1317a69b11072be", "a1bf269d5b19f025", "7c1419b5888b6d38"],
    ),
    ("material masks from the G-buffer", &["f0c91b4d2578f5bf"]),
];

/// The family ([`FAMILIES`]) of the compute program `hash`.
fn family(hash: &str) -> Option<&'static str> {
    FAMILIES.iter().find(|(_, hashes)| hashes.contains(&hash)).map(|(name, _)| *name)
}

/// What the name of a mark of a run of dispatches by family starts with
/// (`super::dispatches_by_family`, 2026-12-25, cut plan T2).
const FAMILY_MARK: &str = "compute: ";

/// The mark of the dispatches of programs in no family ([`family_mark`]).
const OTHER_MARK: &str = "compute: other programs";

/// The name a compute program of hash `hash` (none: a pipeline with no
/// stage) is marked under by family (`super::family_mark`): `compute:
/// <family>` or [`OTHER_MARK`]. [`named`] puts it in the same group as a
/// mark by the program (`compute <hash>`) in the same phase, so the line's
/// groups are the same either way; the file's kinds are the families then.
pub(super) fn family_mark(hash: Option<&str>) -> &'static str {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        FAMILIES.iter().map(|(name, _)| &*Box::leak(format!("{FAMILY_MARK}{name}").into_boxed_str())).collect()
    });
    match hash.and_then(|h| FAMILIES.iter().position(|(_, hashes)| hashes.contains(&h))) {
        Some(i) => names[i],
        None => OTHER_MARK,
    }
}

/// The hash of the compute program a mark's name is of: the sixteen hex
/// digits behind "compute " (`super::pipeline`, `super::append_program`: a
/// dispatch's mark is `compute <hash>`, or a name of the names file with
/// `[compute <hash>]` behind it), or the whole of "dispatches" (a pipeline
/// with no stage). `Some("")`: a dispatch whose program is not said.
fn compute_hash(name: &str) -> Option<&str> {
    if name == "dispatches" {
        return Some("");
    }
    let at = name.match_indices("compute ").find(|&(i, _)| i == 0 || matches!(name.as_bytes()[i - 1], b' ' | b'['))?.0;
    let rest = &name[at + "compute ".len()..];
    let hash = rest.get(..16).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    Some(hash.unwrap_or(""))
}

/// What a mark's stretch is summed under: its kind (every name apart, for
/// the file) and its group (what the line says), by the title's render
/// phase it was recorded in and its own name.
fn named(scope: Option<&str>, name: &str) -> (String, String) {
    if name.starts_with("layer: ") || name == AFTER_UPSCALER {
        return (name.to_owned(), name.to_owned());
    }
    if name == START {
        return (STARTS.to_owned(), STARTS.to_owned());
    }
    let phase = scope.unwrap_or(NO_PHASE);
    let kind = format!("{phase} / {name}");
    if let Some(hash) = compute_hash(name) {
        let group = format!("{phase} / compute: {}", family(hash).unwrap_or("other programs"));
        return (kind, group);
    }
    // Draws marked by their pipeline (with `CMAC_CARD_TIMES` on as well):
    // one group a phase. By their targets, the targets are the group.
    if name == "draws" || name.starts_with(super::DRAWS) {
        return (kind, format!("{phase} / draws"));
    }
    (kind.clone(), kind)
}

/// The kinds and groups seen so far, by number.
#[derive(Default)]
struct Kinds {
    names: Vec<String>,
    /// A kind's group.
    group_of: Vec<u32>,
    groups: Vec<String>,
    by_name: HashMap<String, u32>,
    group_by_name: HashMap<String, u32>,
    /// By the phase's text (its address and length), then the mark's name:
    /// a kind found again without its name being made.
    seen: HashMap<(usize, usize), HashMap<String, u32>>,
}

impl Kinds {
    fn group(&mut self, name: String) -> u32 {
        if let Some(&g) = self.group_by_name.get(&name) {
            return g;
        }
        let g = self.groups.len() as u32;
        self.groups.push(name.clone());
        self.group_by_name.insert(name, g);
        g
    }

    /// The number of the kind of a mark under `name` recorded in phase
    /// `scope`.
    fn kind(&mut self, scope: Option<&str>, name: &str) -> u32 {
        let key = scope.map_or((0, 0), |s| (s.as_ptr() as usize, s.len()));
        if let Some(&k) = self.seen.get(&key).and_then(|names| names.get(name)) {
            return k;
        }
        let (mut kind, mut group) = named(scope, name);
        if self.names.len() >= MOST_KINDS && !self.by_name.contains_key(&kind) {
            kind = format!("kinds past the first {MOST_KINDS}");
            group = kind.clone();
        }
        let k = match self.by_name.get(&kind) {
            Some(&k) => k,
            None => {
                let k = self.names.len() as u32;
                let g = self.group(group);
                self.names.push(kind.clone());
                self.group_of.push(g);
                self.by_name.insert(kind, k);
                k
            }
        };
        if self.names.len() < MOST_KINDS {
            self.seen.entry(key).or_default().insert(name.to_owned(), k);
        }
        k
    }
}

/// What a kind or a group took in the frames counted since the last line.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Stat {
    /// All its stretches' ticks.
    ticks: u64,
    /// The most ticks it took in one frame.
    worst: u64,
    /// Its stretches.
    stretches: u64,
}

impl Stat {
    fn frame(&mut self, ticks: u64) {
        self.ticks += ticks;
        self.worst = self.worst.max(ticks);
    }
}

/// One queue's sums since the last line.
#[derive(Default)]
struct Window {
    /// Frames counted.
    frames: u64,
    kinds: Vec<Stat>,
    groups: Vec<Stat>,
    /// All the stretches of a frame together.
    lists: Stat,
    /// The time between two presents.
    interval: Stat,
    /// Stretches that began before the oldest frame kept, or before any
    /// present: in the averages, in no frame.
    late: u64,
}

fn at<T: Default + Clone>(v: &mut Vec<T>, i: usize) -> &mut T {
    if v.len() <= i {
        v.resize(i + 1, T::default());
    }
    &mut v[i]
}

/// One host queue's stretches, placed in the frames they began in.
#[derive(Default)]
struct Placer {
    /// The queue's clock at the presents of the frames not counted yet,
    /// oldest first: frame `i` runs from `bounds[i]` to `bounds[i + 1]`,
    /// the last one is still open.
    bounds: VecDeque<u64>,
    /// Per frame of `bounds`, the ticks of each kind.
    open: VecDeque<Vec<u64>>,
    /// Emptied frames to use again, and a frame's sums by group.
    spare: Vec<Vec<u64>>,
    by_group: Vec<u64>,
    window: Window,
    /// The clock's ticks a second.
    hz: u64,
    /// The lists that landed since the last line, and where the last of the
    /// line before ended ([`gaps`]).
    spans: Vec<Span>,
    ended: u64,
}

/// A list's run on its queue: where it began and ended, and the group of its
/// first work.
struct Span {
    start: u64,
    end: u64,
    group: u32,
}

/// 2026-12-23. The time a queue stood between one list's last timestamp and the
/// next one's first, by the group of the work that came next: its ticks, the
/// longest, and how many; the most time first. (Lists land out of order, so they
/// are put in order here. A tenth of a second and more is a load, not a frame's.)
fn gaps(spans: &mut Vec<Span>, ended: &mut u64, hz: u64) -> Vec<(u32, u64, u64, u64)> {
    spans.sort_unstable_by_key(|s| s.start);
    let mut found: HashMap<u32, (u64, u64, u64)> = HashMap::new();
    for s in spans.drain(..) {
        let stood = s.start.saturating_sub(*ended);
        if *ended != 0 && stood != 0 && stood < hz / 10 {
            let g = found.entry(s.group).or_default();
            *g = (g.0 + stood, g.1.max(stood), g.2 + 1);
        }
        *ended = (*ended).max(s.end);
    }
    let mut all: Vec<_> = found.into_iter().map(|(g, (ticks, longest, n))| (g, ticks, longest, n)).collect();
    all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all
}

impl Placer {
    /// The title presented with the queue's clock at `tick`: a frame
    /// begins, and the frame [`KEEP`] presents back is counted.
    fn present(&mut self, tick: u64, group_of: &[u32]) {
        if self.bounds.back().is_some_and(|&last| tick <= last) {
            return;
        }
        self.bounds.push_back(tick);
        self.open.push_back(self.spare.pop().unwrap_or_default());
        while self.open.len() > KEEP {
            let (Some(mut frame), Some(start)) = (self.open.pop_front(), self.bounds.pop_front()) else {
                break;
            };
            let end = self.bounds.front().copied().unwrap_or(start);
            self.by_group.iter_mut().for_each(|g| *g = 0);
            let mut all = 0;
            for (k, ticks) in frame.iter_mut().enumerate() {
                let ticks = std::mem::take(ticks);
                if ticks == 0 {
                    continue;
                }
                at(&mut self.window.kinds, k).frame(ticks);
                *at(&mut self.by_group, group_of.get(k).copied().unwrap_or(0) as usize) += ticks;
                all += ticks;
            }
            for (g, &ticks) in self.by_group.iter().enumerate() {
                if ticks != 0 {
                    at(&mut self.window.groups, g).frame(ticks);
                }
            }
            self.window.lists.frame(all);
            self.window.interval.frame(end - start);
            self.window.frames += 1;
            self.spare.push(frame);
        }
    }

    /// A stretch of kind `kind` (of group `group`) that began at `start` on
    /// the queue's clock and took `ticks`.
    fn stretch(&mut self, kind: u32, group: u32, start: u64, ticks: u64) {
        at(&mut self.window.kinds, kind as usize).stretches += 1;
        at(&mut self.window.groups, group as usize).stretches += 1;
        self.window.lists.stretches += 1;
        // The newest frames first: most stretches land a frame or two late.
        let frame = self.bounds.iter().rposition(|&bound| bound <= start);
        match frame {
            Some(i) => *at(&mut self.open[i], kind as usize) += ticks,
            None => {
                self.window.kinds[kind as usize].ticks += ticks;
                self.window.groups[group as usize].ticks += ticks;
                self.window.lists.ticks += ticks;
                self.window.late += 1;
            }
        }
    }
}

/// What measuring took since the last line.
#[derive(Default)]
struct Cost {
    /// Lists landed, and the timestamps they took.
    lists: u64,
    stamps: u64,
    /// Read-backs measured (one close in [`PROBE_EVERY`]), and their ticks
    /// by queue.
    read_backs: [u64; 2],
    /// Nanoseconds of this process: reading the queues' clocks at the
    /// presents, and summing landed lists.
    clock_ns: u64,
    sum_ns: u64,
}

struct State {
    kinds: Kinds,
    queues: [Placer; 2],
    cost: Cost,
    /// When the sums of the next line began, and the lines so far.
    since: Instant,
    lines: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    fn new() -> Self {
        State { kinds: Kinds::default(), queues: Default::default(), cost: Cost::default(), since: Instant::now(), lines: 0 }
    }
}

/// A list landed on host queue `queue` (`super::landed_on`): its marks and
/// the timestamps `t` behind them (`t[k]` at mark `k`, then the close's).
/// `read_back`: the ticks its read-back took, if its close measured it.
pub(super) fn landed(queue: usize, marks: &[Mark], t: &[u64], read_back: Option<u64>) {
    let began = Instant::now();
    let mut state = state();
    let s = state.get_or_insert_with(State::new);
    for (k, mark) in marks.iter().enumerate() {
        let kind = s.kinds.kind(mark.scope, &mark.name);
        let group = s.kinds.group_of[kind as usize];
        s.queues[queue].stretch(kind, group, t[k], t[k + 1].saturating_sub(t[k]));
    }
    let first = marks.iter().find(|m| m.name != START).or(marks.first());
    if let (crate::queues::GRAPHICS, Some(m), Some(&start), Some(&end)) = (queue, first, t.first(), t.get(marks.len())) {
        let kind = s.kinds.kind(m.scope, &m.name);
        let group = s.kinds.group_of[kind as usize];
        s.queues[queue].spans.push(Span { start, end, group });
    }
    s.cost.lists += 1;
    s.cost.stamps += marks.len() as u64 + 1 + u64::from(read_back.is_some());
    if let Some(ticks) = read_back {
        s.cost.read_backs[queue] += ticks;
    }
    s.cost.sum_ns += began.elapsed().as_nanos() as u64;
}

/// At each of the title's presents (`super::frame`): the queues' clocks
/// are read, a frame begins on each, and every [`REPORT_SECS`] the line is
/// written.
pub(super) fn frame() {
    let Some(host) = crate::host::host_if_initialized() else {
        return;
    };
    let began = Instant::now();
    let clocks = [0, 1].map(|queue| host.queue_clock(queue));
    let read_ns = began.elapsed().as_nanos() as u64;
    let (line, to_file) = {
        let mut state = state();
        let s = state.get_or_insert_with(State::new);
        s.cost.clock_ns += read_ns;
        for (queue, clock) in clocks.into_iter().enumerate() {
            if let Some((now, hz)) = clock {
                s.queues[queue].hz = hz;
                s.queues[queue].present(now, &s.kinds.group_of);
            }
        }
        let secs = began.saturating_duration_since(s.since).as_secs_f64();
        if secs < REPORT_SECS as f64 || s.queues[crate::queues::GRAPHICS].window.frames == 0 {
            return;
        }
        s.since = began;
        s.lines += 1;
        let windows = [0, 1].map(|queue| (std::mem::take(&mut s.queues[queue].window), s.queues[queue].hz));
        let cost = std::mem::take(&mut s.cost);
        let full = super::FULL.swap(0, Ordering::Relaxed);
        // (The file's text is made here and written below, with the sums free for the lists
        // that land meanwhile.)
        let to_file = file().map(|file| {
            let text: String = rows(&s.kinds, &windows).iter().map(|row| row_line(s.lines, secs, row)).collect();
            (file, text)
        });
        let queue = &mut s.queues[crate::queues::GRAPHICS];
        let gaps = gaps(&mut queue.spans, &mut queue.ended, queue.hz);
        tracing::info!("{}", detail(&s.kinds, &windows[crate::queues::GRAPHICS], &gaps));
        (said(secs, groups(&s.kinds, &windows), &windows, &cost, full, super::resolve_once()), to_file)
    };
    if let Some((file, text)) = to_file {
        filed(file, &text);
    }
    tracing::info!("{line}");
}

/// A kind of one line: its queue, group and name, its average and worst
/// milliseconds a frame, its stretches a frame.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    queue: usize,
    group: String,
    kind: String,
    ms: f64,
    worst: f64,
    stretches: f64,
}

fn ms(ticks: u64, hz: u64) -> f64 {
    ticks as f64 * 1e3 / hz.max(1) as f64
}

/// Every kind of both queues' windows that took time or had a stretch.
fn rows(kinds: &Kinds, windows: &[(Window, u64); 2]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (queue, (w, hz)) in windows.iter().enumerate() {
        let frames = w.frames.max(1) as f64;
        for (k, stat) in w.kinds.iter().enumerate() {
            if stat.ticks == 0 && stat.stretches == 0 {
                continue;
            }
            let (Some(kind), Some(&g)) = (kinds.names.get(k), kinds.group_of.get(k)) else {
                continue;
            };
            rows.push(Row {
                queue,
                group: kinds.groups[g as usize].clone(),
                kind: kind.clone(),
                ms: ms(stat.ticks, *hz) / frames,
                worst: ms(stat.worst, *hz),
                stretches: stat.stretches as f64 / frames,
            });
        }
    }
    rows
}

/// The groups of both queues' windows, the heaviest first: name (with the
/// compute queue said), average and worst milliseconds a frame. A group's
/// worst frame is the group's own (the frame its kinds together took the
/// most in), not the sum of its kinds' worst frames.
fn groups(kinds: &Kinds, windows: &[(Window, u64); 2]) -> Vec<(String, f64, f64)> {
    let mut found: Vec<(String, f64, f64)> = Vec::new();
    for (queue, (w, hz)) in windows.iter().enumerate() {
        let frames = w.frames.max(1) as f64;
        let tag = ["", " (compute queue)"][queue];
        for (g, stat) in w.groups.iter().enumerate() {
            if stat.ticks == 0 {
                continue;
            }
            let Some(name) = kinds.groups.get(g) else {
                continue;
            };
            found.push((format!("{name}{tag}"), ms(stat.ticks, *hz) / frames, ms(stat.worst, *hz)));
        }
    }
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found
}

/// The line of one window, of its groups ([`groups`]).
fn said(
    secs: f64,
    mut all: Vec<(String, f64, f64)>,
    windows: &[(Window, u64); 2],
    cost: &Cost,
    full: u64,
    once: bool,
) -> String {
    let (graphics, hz) = &windows[crate::queues::GRAPHICS];
    let (compute, compute_hz) = &windows[crate::queues::COMPUTE];
    let frames = graphics.frames.max(1) as f64;
    let per = |stat: &Stat, hz: u64, frames: u64| (ms(stat.ticks, hz) / frames.max(1) as f64, ms(stat.worst, hz));
    let (interval, interval_worst) = per(&graphics.interval, *hz, graphics.frames);
    let (lists, lists_worst) = per(&graphics.lists, *hz, graphics.frames);
    let (compute_lists, compute_worst) = per(&compute.lists, *compute_hz, compute.frames);
    // (Folded from 0: the sum of no floats is -0, which would be written "-0.000".)
    let rest = all.iter().skip(SHOWN).fold(0.0, |sum, g| sum + g.1);
    let total = all.len();
    all.truncate(SHOWN);
    let shown: Vec<String> = all.iter().map(|(name, average, worst)| format!("{name} {average:.3}/{worst:.3}")).collect();
    let read_backs = ms(cost.read_backs[0], *hz) + ms(cost.read_backs[1], *compute_hz);
    // (2026-12-25, cut plan T1: with the title lists' read-backs once a submission,
    // `super::resolve_once`, those measured are the layer's own lists'.)
    let once = if once {
        format!(" of the layer's own lists; the title lists' once a submission, in the group \"{READ_BACKS_NAME}\"")
    } else {
        String::new()
    };
    format!(
        "card pass times (CMAC_CARD_PASS_TIMES): {secs:.1} s, {:.0} frames of {interval:.2} ms between presents on \
         average and {interval_worst:.2} at worst; in lists a frame, average/worst ms: graphics queue \
         {lists:.2}/{lists_worst:.2} (outside lists {:.2}: idle, waits, lists without timestamps), compute queue \
         {compute_lists:.2}/{compute_worst:.2}; groups as average/worst ms a frame, the heaviest {} of {total}: {}; \
         the other groups {rest:.3}; measuring took: {:.0} timestamps a frame in {:.0} lists, the lists' read-backs \
         {:.3} ms a frame of card time (by one in {PROBE_EVERY} measured{once}), {:.0} microseconds a frame reading the \
         clocks at the present and {:.0} summing; {} stretches landed too late for a frame, {} marks not taken (list \
         full)",
        frames,
        (interval - lists).max(0.0),
        shown.len(),
        shown.join("; "),
        cost.stamps as f64 / frames,
        cost.lists as f64 / frames,
        read_backs * PROBE_EVERY as f64 / frames,
        cost.clock_ns as f64 / 1e3 / frames,
        cost.sum_ns as f64 / 1e3 / frames,
        graphics.late + compute.late,
        full,
    )
}

/// The second line of one window (2026-12-23), of the graphics queue: its kinds
/// apart (a program by its number, where the groups say "other programs"), and
/// the time between its lists by the work that came next ([`gaps`]).
fn detail(kinds: &Kinds, (w, hz): &(Window, u64), gaps: &[(u32, u64, u64, u64)]) -> String {
    let frames = w.frames.max(1) as f64;
    let mut all: Vec<(usize, &Stat)> = w.kinds.iter().enumerate().filter(|(_, stat)| stat.ticks != 0).collect();
    all.sort_by(|a, b| b.1.ticks.cmp(&a.1.ticks));
    let longest: Vec<String> = all
        .iter()
        .take(SHOWN)
        .filter_map(|(k, stat)| Some(format!("{} {:.3}/{:.3}", kinds.names.get(*k)?, ms(stat.ticks, *hz) / frames, ms(stat.worst, *hz))))
        .collect();
    let stood: Vec<String> = gaps
        .iter()
        .take(SHOWN / 2)
        .filter_map(|&(g, ticks, worst, n)| {
            let name = kinds.groups.get(g as usize)?;
            Some(format!("{name} {:.3} ({:.1} a frame, the longest {:.3})", ms(ticks, *hz) / frames, n as f64 / frames, ms(worst, *hz)))
        })
        .collect();
    format!(
        "card pass times, one by one, average/worst ms a frame: {}; between lists {:.3} ms a frame, by the work that came next: {}",
        longest.join("; "),
        ms(gaps.iter().map(|g| g.1).sum(), *hz) / frames,
        stood.join("; "),
    )
}

/// `CMAC_CARD_PASS_TIMES_FILE=<path>`: every kind of each line as a line of
/// that file ([`row_line`]), where the log's line has the heaviest groups.
/// Added to, never emptied: a run names its own. A measurement's output
/// only.
fn file() -> Option<&'static Mutex<std::fs::File>> {
    static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    FILE.get_or_init(|| {
        let path = std::env::var_os("CMAC_CARD_PASS_TIMES_FILE").filter(|p| !p.is_empty())?;
        match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => {
                tracing::info!("CMAC_CARD_PASS_TIMES_FILE: every kind of each line is added to {}", path.to_string_lossy());
                Some(Mutex::new(file))
            }
            Err(e) => {
                tracing::warn!("CMAC_CARD_PASS_TIMES_FILE: the file cannot be opened ({e}), nothing is written");
                None
            }
        }
    })
    .as_ref()
}

/// One line's kinds (`text`, a [`row_line`] each) added to the file.
fn filed(file: &Mutex<std::fs::File>, text: &str) {
    use std::io::Write;
    if let Err(e) = file.lock().unwrap_or_else(|e| e.into_inner()).write_all(text.as_bytes()) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("CMAC_CARD_PASS_TIMES_FILE: a line's kinds could not be written ({e})"));
    }
}

/// One kind as [`filed`] writes it, tab between the fields: the line's
/// number in the run (from 1), its seconds, the queue (graphics, compute),
/// the group, the kind, average ms a frame, the worst frame's ms, stretches
/// a frame.
fn row_line(line: u64, secs: f64, row: &Row) -> String {
    let queue = ["graphics", "compute"][row.queue];
    format!(
        "{line}\t{secs:.1}\t{queue}\t{}\t{}\t{:.6}\t{:.6}\t{:.3}\n",
        row.group, row.kind, row.ms, row.worst, row.stretches
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time between lists goes to the work that came next, whatever order the lists
    /// landed in; one that began while another ran stood for nothing; a load is left out.
    #[test]
    fn the_time_between_lists_is_the_next_ones() {
        let span = |start, end, group| Span { start, end, group };
        let mut ended = 0;
        let mut spans = vec![span(150, 200, 7), span(100, 120, 3), span(190, 260, 5), span(270, 300, 7)];
        assert_eq!(gaps(&mut spans, &mut ended, 10_000), [(7, 40, 30, 2)]);
        assert!(spans.is_empty());
        assert_eq!(ended, 300);
        // The next line goes on from there.
        spans.push(span(305, 310, 3));
        spans.push(span(9_000, 9_010, 3));
        assert_eq!(gaps(&mut spans, &mut ended, 10_000), [(3, 5, 5, 1)]);
    }

    #[test]
    fn every_known_compute_program_is_in_one_family() {
        let mut seen = std::collections::HashSet::new();
        for (name, hashes) in FAMILIES {
            assert!(!name.is_empty() && !hashes.is_empty());
            for hash in *hashes {
                assert_eq!(hash.len(), 16, "{hash}");
                assert!(hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{hash}");
                assert!(seen.insert(*hash), "{hash} is in two families");
                assert_eq!(family(hash), Some(*name));
            }
        }
        assert_eq!(family("0123456789abcdef"), None);
        assert_eq!(family(""), None);
    }

    /// Cut plan T2 (2026-12-25): a run of dispatches marked by family is summed in the same
    /// group of the line as the same dispatches marked by program, in every phase; a program
    /// of no family, and a pipeline with no stage, under the other programs.
    #[test]
    fn a_mark_by_family_is_in_the_group_of_its_programs_marks() {
        let phase = Some("phase 11: scene, water");
        for (name, hashes) in FAMILIES {
            for hash in *hashes {
                let mark = family_mark(Some(*hash));
                assert_eq!(mark, format!("compute: {name}"));
                // Kept: the same text, so the same mark key, every time.
                assert!(std::ptr::eq(mark, family_mark(Some(*hash))));
                assert_eq!(named(phase, mark).1, named(phase, &format!("compute {hash}")).1, "{hash}");
                assert_eq!(named(None, mark).1, named(None, &format!("compute {hash}")).1, "{hash}");
                assert_eq!(compute_hash(mark), None, "a family's name holds no program");
            }
        }
        for other in [Some("0123456789abcdef"), Some(""), None] {
            assert_eq!(family_mark(other), OTHER_MARK);
        }
        assert_eq!(named(phase, OTHER_MARK).1, named(phase, "compute 0123456789abcdef").1);
        assert_eq!(named(phase, OTHER_MARK).1, named(phase, "dispatches").1);
        assert_eq!(named(phase, OTHER_MARK).1, "phase 11: scene, water / compute: other programs");
    }

    #[test]
    fn a_dispatchs_program_is_read_from_its_marks_name() {
        assert_eq!(compute_hash("compute 34fb51b8a0312e82"), Some("34fb51b8a0312e82"));
        // A name of the names file with the stage and hash behind it, and one without.
        assert_eq!(compute_hash("temporal GI [compute 34fb51b8a0312e82]"), Some("34fb51b8a0312e82"));
        assert_eq!(compute_hash("a name compute 34fb51b8a0312e82"), Some("34fb51b8a0312e82"));
        assert_eq!(compute_hash("dispatches"), Some(""));
        assert_eq!(compute_hash("compute not-a-hash"), Some(""));
        // Draws, the layer's own work and a word that only ends in "compute".
        assert_eq!(compute_hash("draws 1707x960, 4 targets and depth"), None);
        assert_eq!(compute_hash("draws: mesh 89a622617919c92a + pixel 6539386abadf88c7"), None);
        assert_eq!(compute_hash("layer: DLSS upscaling"), None);
        assert_eq!(compute_hash("precompute 34fb51b8a0312e82"), None);
    }

    #[test]
    fn a_stretch_is_named_by_its_phase_and_what_it_is() {
        let phase = Some("phase 22: cascade shadows");
        // Draws by their targets: the targets are the group.
        let kind = "phase 22: cascade shadows / draws 4096x4096, depth only";
        assert_eq!(named(phase, "draws 4096x4096, depth only"), (kind.to_owned(), kind.to_owned()));
        // Draws by their pipeline (with `CMAC_CARD_TIMES` as well): one group a phase, every pipeline a kind.
        let by_pipeline = "draws: mesh 89a622617919c92a + pixel 6539386abadf88c7";
        assert_eq!(
            named(phase, by_pipeline),
            (format!("phase 22: cascade shadows / {by_pipeline}"), "phase 22: cascade shadows / draws".to_owned())
        );
        // Dispatches: a family by the program's hash, the others together; the kind keeps the hash.
        assert_eq!(
            named(Some("phase 1: lighting"), "compute 41d9434155880e8a"),
            (
                "phase 1: lighting / compute 41d9434155880e8a".to_owned(),
                "phase 1: lighting / compute: ray-traced reflections (V-buffer trace)".to_owned()
            )
        );
        assert_eq!(
            named(Some("phase 1: lighting"), "compute 0123456789abcdef"),
            (
                "phase 1: lighting / compute 0123456789abcdef".to_owned(),
                "phase 1: lighting / compute: other programs".to_owned()
            )
        );
        assert_eq!(
            named(None, "dispatches"),
            ("no phase / dispatches".to_owned(), "no phase / compute: other programs".to_owned())
        );
        // The layer's own stages keep their names whatever phase they were recorded in.
        for own in ["layer: DLSS Ray Reconstruction", "layer: the present's copy", AFTER_UPSCALER] {
            assert_eq!(named(phase, own), (own.to_owned(), own.to_owned()));
            assert_eq!(named(None, own), (own.to_owned(), own.to_owned()));
        }
        // Every list's start is one group.
        assert_eq!(named(phase, START).1, STARTS);
        assert_eq!(named(None, START), (STARTS.to_owned(), STARTS.to_owned()));
        // Anything else: under its phase and name.
        let other = "no phase / draws, no target";
        assert_eq!(named(None, "draws, no target"), (other.to_owned(), other.to_owned()));
    }

    #[test]
    fn a_kind_keeps_its_number_and_its_group() {
        let mut kinds = Kinds::default();
        let phase: &'static str = "phase 67: g-buffer, opaque";
        let a = kinds.kind(Some(phase), "draws 1707x960, 4 targets and depth");
        let b = kinds.kind(Some(phase), "compute 2dc364df5d3278b8");
        let c = kinds.kind(Some(phase), "compute 34fb51b8a0312e82");
        assert_eq!([a, b, c], [0, 1, 2]);
        // Again, and from another copy of the phase's text (another address): the same kind.
        assert_eq!(kinds.kind(Some(phase), "draws 1707x960, 4 targets and depth"), a);
        let copy = String::from(phase);
        assert_eq!(kinds.kind(Some(copy.as_str()), "compute 34fb51b8a0312e82"), c);
        // Two programs of one family are two kinds of one group.
        assert_ne!(b, c);
        assert_eq!(kinds.group_of[b as usize], kinds.group_of[c as usize]);
        assert_ne!(kinds.group_of[a as usize], kinds.group_of[b as usize]);
        assert_eq!(
            kinds.groups[kinds.group_of[b as usize] as usize],
            "phase 67: g-buffer, opaque / compute: GI resolve (probe sampling, temporal)"
        );
        // The same mark in another phase is another kind.
        assert_ne!(kinds.kind(None, "compute 34fb51b8a0312e82"), c);
        assert_eq!(kinds.names.len(), 4);
    }

    #[test]
    fn kinds_past_the_most_go_under_one_name() {
        let mut kinds = Kinds::default();
        for i in 0..MOST_KINDS + 10 {
            kinds.kind(None, &format!("draws {i}x1, 1 target"));
        }
        assert_eq!(kinds.names.len(), MOST_KINDS + 1);
        let last = kinds.kind(None, "draws 99999x1, 1 target");
        assert_eq!(last as usize, MOST_KINDS);
        assert_eq!(kinds.names[MOST_KINDS], format!("kinds past the first {MOST_KINDS}"));
        // One seen before the limit keeps its own number.
        assert_eq!(kinds.kind(None, "draws 7x1, 1 target"), 7);
    }

    /// A placer with the presents at `bounds`.
    fn placer(bounds: &[u64], group_of: &[u32]) -> Placer {
        let mut p = Placer { hz: 1000, ..Default::default() };
        for &tick in bounds {
            p.present(tick, group_of);
        }
        p
    }

    #[test]
    fn a_stretch_goes_to_the_frame_it_began_in_and_a_frame_is_counted_once_it_is_old() {
        // Kinds 0 and 1 are of group 0, kind 2 of group 1.
        let group_of = [0, 0, 1];
        let mut p = placer(&[100, 200, 300], &group_of);
        // Frame 100..200: kind 0 takes 30 in two stretches, kind 1 takes 10; frame 200..300: kind 0 takes 50,
        // kind 2 takes 5; the open frame from 300: kind 2 takes 7.
        p.stretch(0, 0, 100, 20);
        p.stretch(0, 0, 150, 10);
        p.stretch(1, 0, 199, 10);
        p.stretch(0, 0, 200, 50);
        p.stretch(2, 1, 250, 5);
        p.stretch(2, 1, 999, 7);
        // Nothing is counted yet: no frame is KEEP presents old.
        assert_eq!(p.window.frames, 0);
        assert_eq!(p.window.kinds[0], Stat { ticks: 0, worst: 0, stretches: 3 });
        // Presents until the first two frames are counted.
        for i in 0..KEEP as u64 - 1 {
            p.present(400 + 100 * i, &group_of);
        }
        assert_eq!(p.window.frames, 2);
        assert_eq!(p.window.kinds[0], Stat { ticks: 80, worst: 50, stretches: 3 });
        assert_eq!(p.window.kinds[1], Stat { ticks: 10, worst: 10, stretches: 1 });
        assert_eq!(p.window.kinds[2], Stat { ticks: 5, worst: 5, stretches: 2 });
        // The group's worst frame is the frame its kinds together took the most in (30 + 10 against 50).
        assert_eq!(p.window.groups[0], Stat { ticks: 90, worst: 50, stretches: 4 });
        assert_eq!(p.window.groups[1], Stat { ticks: 5, worst: 5, stretches: 2 });
        assert_eq!(p.window.lists, Stat { ticks: 95, worst: 55, stretches: 6 });
        assert_eq!(p.window.interval, Stat { ticks: 200, worst: 100, stretches: 0 });
        assert_eq!(p.window.late, 0);
        // The next present counts the frame from 300, with the stretch that began far behind its end.
        p.present(5000, &group_of);
        assert_eq!(p.window.frames, 3);
        assert_eq!(p.window.kinds[2], Stat { ticks: 12, worst: 7, stretches: 2 });
    }

    #[test]
    fn a_stretch_from_before_the_frames_kept_counts_in_the_average_alone() {
        let group_of = [0];
        let mut p = Placer { hz: 1000, ..Default::default() };
        // Before any present.
        p.stretch(0, 0, 50, 4);
        assert_eq!(p.window.late, 1);
        for i in 0..2 * KEEP as u64 {
            p.present(100 + 100 * i, &group_of);
        }
        // Began before the oldest frame kept.
        p.stretch(0, 0, 120, 6);
        assert_eq!(p.window.late, 2);
        assert_eq!(p.window.kinds[0], Stat { ticks: 10, worst: 0, stretches: 2 });
        assert_eq!(p.window.groups[0], Stat { ticks: 10, worst: 0, stretches: 2 });
        assert_eq!(p.window.lists.ticks, 10);
        // A clock that does not move on makes no frame.
        let frames = (p.bounds.len(), p.window.frames);
        p.present(*p.bounds.back().unwrap(), &group_of);
        p.present(1, &group_of);
        assert_eq!((p.bounds.len(), p.window.frames), frames);
        // Never more frames open than kept.
        assert_eq!(p.open.len(), KEEP);
        assert_eq!(p.bounds.len(), KEEP);
    }

    #[test]
    fn the_line_says_each_groups_average_and_worst_and_what_measuring_took() {
        let mut kinds = Kinds::default();
        let shadows = kinds.kind(Some("phase 22: cascade shadows"), "draws 4096x4096, depth only");
        let trace = kinds.kind(Some("phase 1: lighting"), "compute 41d9434155880e8a");
        let rr = kinds.kind(None, "layer: DLSS Ray Reconstruction");
        let group_of = kinds.group_of.clone();
        let group = |k: u32| group_of[k as usize];
        // 1,000 ticks a millisecond; presents every 20 ms.
        let mut graphics = Placer { hz: 1_000_000, ..Default::default() };
        let mut compute = Placer { hz: 1_000_000, ..Default::default() };
        for i in 0..3 {
            graphics.present(1_000_000 + 20_000 * i, &group_of);
            compute.present(1_000_000 + 20_000 * i, &group_of);
        }
        graphics.stretch(shadows, group(shadows), 1_000_100, 2_000);
        graphics.stretch(shadows, group(shadows), 1_020_100, 3_000);
        graphics.stretch(rr, group(rr), 1_005_000, 4_000);
        graphics.stretch(rr, group(rr), 1_025_000, 4_500);
        compute.stretch(trace, group(trace), 1_001_000, 1_000);
        // More presents, until the frames the stretches are in are counted.
        for i in 3..2 * KEEP as u64 + 2 {
            graphics.present(1_000_000 + 20_000 * i, &group_of);
            compute.present(1_000_000 + 20_000 * i, &group_of);
        }
        let frames = graphics.window.frames;
        assert_eq!(frames, KEEP as u64 + 2);
        let windows =
            [(std::mem::take(&mut graphics.window), 1_000_000), (std::mem::take(&mut compute.window), 1_000_000)];
        let all = groups(&kinds, &windows);
        // The heaviest first; the compute queue's said.
        assert_eq!(all[0].0, "layer: DLSS Ray Reconstruction");
        assert_eq!(all[1].0, "phase 22: cascade shadows / draws 4096x4096, depth only");
        assert_eq!(all[2].0, "phase 1: lighting / compute: ray-traced reflections (V-buffer trace) (compute queue)");
        assert!((all[0].1 - 8.5 / frames as f64).abs() < 1e-9 && (all[0].2 - 4.5).abs() < 1e-9, "{all:?}");
        assert!((all[1].1 - 5.0 / frames as f64).abs() < 1e-9 && (all[1].2 - 3.0).abs() < 1e-9, "{all:?}");
        let cost = Cost { lists: 30, stamps: 100, read_backs: [500, 0], clock_ns: 200_000, sum_ns: 100_000 };
        // (Read back once a submission, cut plan T1: the line says whose read-backs it measured.)
        let once = said(10.0, all.clone(), &windows, &cost, 3, true);
        assert!(
            once.contains(
                "(by one in 8 measured of the layer's own lists; the title lists' once a submission, in the group \
                 \"layer: read-backs of the timestamps of a submission's lists\"), 20 microseconds"
            ),
            "{once}"
        );
        let line = said(10.0, all, &windows, &cost, 3, false);
        assert!(
            line.starts_with(
                "card pass times (CMAC_CARD_PASS_TIMES): 10.0 s, 10 frames of 20.00 ms between presents on average and \
                 20.00 at worst; "
            ),
            "{line}"
        );
        assert!(
            line.contains(
                "graphics queue 1.35/7.50 (outside lists 18.65: idle, waits, lists without timestamps), compute queue \
                 0.10/1.00; "
            ),
            "{line}"
        );
        assert!(
            line.contains(
                "the heaviest 3 of 3: layer: DLSS Ray Reconstruction 0.850/4.500; phase 22: cascade shadows / draws \
                 4096x4096, depth only 0.500/3.000; "
            ),
            "{line}"
        );
        assert!(
            line.contains(
                "; the other groups 0.000; measuring took: 10 timestamps a frame in 3 lists, the lists' read-backs \
                 0.400 ms a frame of card time (by one in 8 measured), 20 microseconds a frame reading the clocks at \
                 the present and 10 summing; 0 stretches landed too late for a frame, 3 marks not taken (list full)"
            ),
            "{line}"
        );
        // The file's lines: every kind, with its group.
        let rows = rows(&kinds, &windows);
        assert_eq!(rows.len(), 3);
        let text = row_line(2, 10.0, rows.iter().find(|r| r.queue == 1).unwrap());
        assert_eq!(
            text,
            "2\t10.0\tcompute\tphase 1: lighting / compute: ray-traced reflections (V-buffer trace)\tphase 1: lighting \
             / compute 41d9434155880e8a\t0.100000\t1.000000\t0.100\n"
        );
    }

    /// The title's render phase crosses from the thread that records a list to the thread that
    /// translates it as two words of the list's stream (`super::super::phase_words`,
    /// `phase_told`): the same phase there, and none as none.
    #[test]
    fn a_phase_crosses_to_the_translating_thread_as_two_words() {
        use super::super::{phase_told, phase_words, title_records};
        let before = title_records(Some("phase 7: lighting"));
        let words = phase_words();
        assert_ne!(words, [0, 0]);
        title_records(None);
        let none = phase_words();
        assert_eq!(none, [0, 0]);
        let there = std::thread::spawn(move || {
            phase_told(words);
            let told = title_records(None);
            phase_told(none);
            (told, title_records(None))
        })
        .join()
        .unwrap();
        assert_eq!(there, (Some("phase 7: lighting"), None));
        // This thread's own phase is as it was: the words named it, they did not move it.
        assert_eq!(title_records(before), None);
    }
}
