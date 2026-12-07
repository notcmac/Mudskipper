//! The live recording: the numbers the menu's Performance tab shows, a line
//! a second, each stamped with the clock and the time since the start, in a
//! text file of its own (`%LOCALAPPDATA%\mudskipper\recordings`), from F2 to
//! F2 (or the menu's Tools tab). Besides, a line for:
//! - every frame: its time, the card's and our submitting thread's time in
//!   it, the draws, its present (when the game asked, when its turn in our
//!   line came, the swap chain's Present, the game held for room in the
//!   line), what our line's thread worked and waited at, what the
//!   submitting thread waited for (the submission lock, the card by why),
//!   and what happened while it was made (shaders made, textures
//!   uploaded, the memory sweep's full wait);
//! - each hitch (a frame at least [`HITCH_MS`] long and [`HITCH_TIMES`] the
//!   typical), with what the runtime did around it (the sample of a quarter
//!   second that holds it): shaders made, textures uploaded, the memory
//!   sweep's full wait, the slowest list, draws skipped, the card's time;
//! - each mark (F4: "something happened here", a car crashed);
//! - each setting changed in the menu, and the picture's size;
//! - every ten seconds, the card's time by family of the game's passes;
//! - with F1 Pictures with F2, where the pictures of the frames go
//!   (`super::pictures`: the picture the upscaler is given, a PNG each,
//!   named by its frame's line);
//!
//! and a summary at the end. Only the overlay's numbers: no log of the
//! runtime, no names of files. Each line is on disk within a quarter second.

use std::io::Write as _;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use super::ui::Stats;

/// A hitch: a frame at least this long (ms) ...
pub(crate) const HITCH_MS: f32 = 50.0;
/// ... and this many times the typical frame.
pub(crate) const HITCH_TIMES: f32 = 1.6;

static ON: AtomicBool = AtomicBool::new(false);
static NOW: Mutex<Option<Recording>> = Mutex::new(None);
/// How the last recording ended.
static LAST: Mutex<Option<Last>> = Mutex::new(None);

enum Last {
    Saved { path: std::path::PathBuf, seconds: f64, hitches: u64 },
    Failed(String),
}

/// The counters a hitch's line takes the change of, since the start.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Snap {
    /// Pipelines made; of them compiled anew (fresh, or the library's
    /// recompiled) and the microseconds that took.
    made: u64,
    compiled: u64,
    compile_us: u64,
    /// Textures uploaded and their bytes.
    uploads: u64,
    upload_bytes: u64,
    /// The memory sweep's full waits and their microseconds.
    sweep_waits: u64,
    sweep_us: u64,
    /// Draws and dispatches skipped, by why (`crate::draw::SKIPPED_WHY`).
    skips: [u64; 5],
    /// Textures never filled that met the runtime remapping
    /// (`crate::texture::FIRST_FILLS`).
    fills: [u64; 4],
    /// Slots that waited for a new texture to be shown, and what they
    /// showed meanwhile (`crate::descriptor::host::NEW_LATER`, `HELD_KEPT`).
    held: [u64; 7],
    /// The title's storage requests that went wrong
    /// (`crate::overlay::STORAGE_FAULTS`).
    storage: [u64; 5],
    /// Slots made gray or black (`crate::descriptor::host::blanked`).
    blanked: [u64; 7],
    /// Submissions that waited longer for a data texture's slot, and the
    /// microseconds (`crate::texture::ahead::DATA_LANDED`).
    data_landed: [u64; 2],
}

impl Snap {
    /// The counters now (each a plain atomic: cheap enough for every frame).
    fn now() -> Snap {
        let (counts, [_, recompiled, _, fresh]) = crate::pipeline::library_counts();
        let (sweep_waits, sweep_us) = crate::host::sweep_waited();
        Snap {
            made: counts[0],
            compiled: recompiled[0] + fresh[0],
            compile_us: recompiled[1] + fresh[1],
            uploads: crate::draw::HEAP_TEXTURES.load(Relaxed),
            upload_bytes: crate::draw::HEAP_TEXTURE_BYTES.load(Relaxed),
            sweep_waits,
            sweep_us,
            skips: crate::draw::SKIPPED_WHY.each_ref().map(|n| n.load(Relaxed)),
            fills: crate::texture::FIRST_FILLS.each_ref().map(|n| n.load(Relaxed)),
            held: {
                let kept = crate::descriptor::host::HELD_KEPT.each_ref().map(|n| n.load(Relaxed));
                let [a, b, c, d, e, f] = kept;
                [crate::descriptor::host::NEW_LATER.load(Relaxed), a, b, c, d, e, f]
            },
            storage: crate::overlay::STORAGE_FAULTS.each_ref().map(|n| n.load(Relaxed)),
            blanked: crate::descriptor::host::blanked(),
            data_landed: [
                crate::texture::ahead::DATA_LANDED[0].load(Relaxed),
                crate::texture::ahead::DATA_LANDED[1].load(Relaxed),
            ],
        }
    }

    fn since(self, before: Snap) -> Snap {
        Snap {
            made: self.made.saturating_sub(before.made),
            compiled: self.compiled.saturating_sub(before.compiled),
            compile_us: self.compile_us.saturating_sub(before.compile_us),
            uploads: self.uploads.saturating_sub(before.uploads),
            upload_bytes: self.upload_bytes.saturating_sub(before.upload_bytes),
            sweep_waits: self.sweep_waits.saturating_sub(before.sweep_waits),
            sweep_us: self.sweep_us.saturating_sub(before.sweep_us),
            skips: std::array::from_fn(|i| self.skips[i].saturating_sub(before.skips[i])),
            fills: std::array::from_fn(|i| self.fills[i].saturating_sub(before.fills[i])),
            held: std::array::from_fn(|i| self.held[i].saturating_sub(before.held[i])),
            storage: std::array::from_fn(|i| self.storage[i].saturating_sub(before.storage[i])),
            blanked: std::array::from_fn(|i| self.blanked[i].saturating_sub(before.blanked[i])),
            data_landed: std::array::from_fn(|i| self.data_landed[i].saturating_sub(before.data_landed[i])),
        }
    }
}

/// Why a frame's draws were skipped (`crate::draw::Skip`, by its order),
/// those there were.
fn skips_text(skips: &[u64; 5]) -> Option<String> {
    const WHY: [&str; 5] = ["builder off", "being made", "refused", "unbound", "other"];
    let said: Vec<String> = skips.iter().zip(WHY).filter(|(n, _)| **n > 0).map(|(n, why)| format!("{n} {why}")).collect();
    (!said.is_empty()).then(|| format!("why skipped: {}", said.join(", ")))
}

/// The title's storage requests that went wrong in a frame, if any
/// (`crate::overlay::STORAGE_FAULTS`).
fn storage_text(storage: &[u64; 5]) -> Option<String> {
    const WHAT: [&str; 5] = ["failed", "short", "decode errors", "unsupported", "source left over"];
    let said: Vec<String> = storage.iter().zip(WHAT).filter(|(n, _)| **n > 0).map(|(n, what)| format!("{n} {what}")).collect();
    (!said.is_empty()).then(|| format!("storage requests: {}", said.join(", ")))
}

/// A frame's slots made gray or black, if any
/// (`crate::descriptor::host::blanked`).
fn blanked_text(blanked: &[u64; 7]) -> Option<String> {
    const WHY: [&str; 5] = ["written", "upload", "lists", "gone", "kept"];
    let [gray @ .., black, let_go] = *blanked;
    let gray_all: u64 = gray.iter().sum();
    let mut said = Vec::new();
    if gray_all > 0 {
        let by: Vec<String> = gray.iter().zip(WHY).filter(|(n, _)| **n > 0).map(|(n, why)| format!("{why} {n}")).collect();
        said.push(format!("{gray_all} gray where a texture was ({})", by.join(", ")));
    }
    if black > 0 {
        said.push(format!("{black} black (null views)"));
    }
    if let_go > 0 {
        said.push(format!("{let_go} let go for want of room"));
    }
    (!said.is_empty()).then(|| format!("slots blanked: {}", said.join(", ")))
}

/// A frame's slots that waited for a new texture to be shown, if any, and
/// what they showed meanwhile: the same texture moved (by its bytes), the
/// stand-in for another's, another's unchecked, one of another size
/// unchecked, the same texture in another size (by the bytes of the levels
/// both have), the stand-in for another's of another size
/// (`crate::descriptor::host::HELD_KEPT`).
fn held_text(held: &[u64; 7]) -> Option<String> {
    const WHAT: [&str; 6] = [
        "kept the same texture moved",
        "stand-in",
        "kept another's unchecked",
        "kept another size",
        "kept the same texture resized",
        "stand-in for another size",
    ];
    let [waited, rest @ ..] = *held;
    let said: Vec<String> = rest.iter().zip(WHAT).filter(|(n, _)| **n > 0).map(|(n, what)| format!("{n} {what}")).collect();
    match (waited, said.is_empty()) {
        (0, true) => None,
        (_, true) => Some(format!("{waited} slots waited for new textures")),
        (_, false) => Some(format!("{waited} slots waited for new textures: {}", said.join(", "))),
    }
}

/// A frame's textures never filled that met the runtime remapping, if
/// any: of them read once it held still (and the wait), and filled with
/// holes (`crate::texture::FIRST_FILLS`).
fn fills_text(fills: &[u64; 4]) -> Option<String> {
    let [met, still, holes, waited_us] = *fills;
    (met > 0 || holes > 0).then(|| {
        format!(
            "{met} new textures met a remap: {still} read once it held still ({:.1} ms waited), {holes} filled with holes",
            waited_us as f64 / 1e3
        )
    })
}

/// A frame's costs: the card's time (the frame less the card's idle in it),
/// our submitting thread's, the draws run and those skipped, and how long
/// the game's threads were held at their presents for room in our line.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct FrameCost {
    card_ms: f32,
    submit_ms: f32,
    draws: u64,
    skipped: u64,
    held_ms: f32,
    /// Our line's thread (`crate::queue::line_so_far`): stood at nothing,
    /// lists being translated, a fence, a value in memory, something else;
    /// worked; the game's threads waited for drains; chose and took along
    /// (ms).
    line_ms: [f32; 8],
    /// The submitting thread's waits (`crate::host::waits_so_far`): for the
    /// submission lock (0), for the card by why (1..; ms).
    waits_ms: [f32; 11],
    /// Of the waits for title memory read, by what read it
    /// (`crate::host::reads_so_far`; ms).
    reads_ms: [f32; 6],
    /// The submitting thread's preparing by part
    /// (`crate::host::phases_so_far`; ms).
    phases_ms: [f32; 22],
    /// The memory sweep (`crate::host::sweep_so_far`): on the submitting
    /// thread; its parts, wherever they ran: the card's memory looked at,
    /// the pool's empty blocks, the pipeline library, what memory pressure
    /// let go (the commit valve) (ms); and how many sweeps.
    sweep_ms: [f32; 5],
    sweeps: u64,
}

/// The running counters a frame's costs are the change of.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Clocks {
    worked_us: u64,
    idle_us: u64,
    drawn: u64,
    dropped: u64,
    held_us: u64,
    line_us: [u64; 8],
    waits_us: [u64; 11],
    reads_us: [u64; 6],
    phases_us: [u64; 22],
    sweep_us: [u64; 6],
}

impl Clocks {
    fn now() -> Clocks {
        let (worked_us, idle_us) = crate::host::frame_clocks();
        Clocks {
            worked_us,
            idle_us,
            drawn: crate::draw::drawn(),
            dropped: crate::draw::dropped_now(),
            held_us: crate::queue::held_at_presents(),
            line_us: crate::queue::line_so_far(),
            waits_us: crate::host::waits_so_far(),
            reads_us: crate::host::reads_so_far(),
            phases_us: crate::host::phases_so_far(),
            sweep_us: crate::host::sweep_so_far(),
        }
    }

    /// The frame's, `ms` long, since `before`. (A counter that went back was
    /// emptied at the frame-rate line: all of it came since.)
    fn cost(self, before: Clocks, ms: f32) -> FrameCost {
        let since = |is: u64, was: u64| if is >= was { is - was } else { is };
        FrameCost {
            card_ms: (ms - since(self.idle_us, before.idle_us) as f32 / 1e3).max(0.0),
            submit_ms: since(self.worked_us, before.worked_us) as f32 / 1e3,
            draws: since(self.drawn, before.drawn),
            skipped: since(self.dropped, before.dropped),
            held_ms: since(self.held_us, before.held_us) as f32 / 1e3,
            line_ms: std::array::from_fn(|i| since(self.line_us[i], before.line_us[i]) as f32 / 1e3),
            waits_ms: std::array::from_fn(|i| since(self.waits_us[i], before.waits_us[i]) as f32 / 1e3),
            reads_ms: std::array::from_fn(|i| since(self.reads_us[i], before.reads_us[i]) as f32 / 1e3),
            phases_ms: std::array::from_fn(|i| since(self.phases_us[i], before.phases_us[i]) as f32 / 1e3),
            // (The times at their places, the valve's from 5 to 4; the
            // sweeps counted at 4.)
            sweep_ms: [0, 1, 2, 3, 5].map(|i| since(self.sweep_us[i], before.sweep_us[i]) as f32 / 1e3),
            sweeps: since(self.sweep_us[4], before.sweep_us[4]),
        }
    }
}

/// The clamp passes' part of a second's line (`passes`: the second's, by
/// the places of `crate::draw::clamps_so_far`, over its `frames`): per
/// frame, in all and by why the batch before ended, with the full ones by
/// why, those without the full wait, and the dispatches a batch stayed open
/// past (`MUD_BATCH_PAST_WAITS`). None without passes.
fn clamps_text(passes: &[u64; 10], frames: u32) -> Option<String> {
    let all: u64 = passes[..5].iter().sum();
    if all == 0 || frames == 0 {
        return None;
    }
    let per = |n: u64| n as f64 / f64::from(frames);
    let why: Vec<String> = ["new list", "stores", "a copy", "a wait", "full"]
        .iter()
        .zip(&passes[..5])
        .filter(|(_, n)| **n > 0)
        .map(|(what, n)| format!("{what} {:.1}", per(*n)))
        .collect();
    let full = if passes[4] > 0 {
        format!(" (full: table {:.1}, a copy the pass does not read {:.1}, other {:.1})", per(passes[6]), per(passes[7]), per(passes[8]))
    } else {
        String::new()
    };
    let kept = if passes[9] > 0 { format!("; a batch kept open past {:.1} dispatches", per(passes[9])) } else { String::new() };
    Some(format!("clamp passes {:.1} a frame after: {}{full}; without the full wait {:.1}{kept}", per(all), why.join(", "), per(passes[5])))
}

/// The card's work a frame by the title's queue (`MUD_CARD_SPANS=1`,
/// `crate::host::spans::shown`) as part of a second's line.
fn queues_text(q: Option<crate::host::spans::ByQueue>) -> Option<String> {
    let q = q?;
    Some(format!(
        "card by queue {:.1} ms a frame: the game's drawing queue {:.1}, its compute queue {:.1}, its copy queue {:.1}, parts of several joined {:.1}, of it on lists of ours {:.1}; idle between submissions {:.1}",
        q.busy, q.drawing, q.compute, q.copy, q.joined, q.ours, q.idle
    ))
}

/// The commit left (`crate::commit::headroom`) as part of a second's line,
/// and whether its valve is engaged.
fn commit_text(left: Option<u64>, pressed: bool) -> Option<String> {
    let left = left?;
    Some(format!("commit left {:.1} GiB{}", left as f64 / f64::from(1u32 << 30), if pressed { " (valve engaged)" } else { "" }))
}

/// The bake draws translated at the game's call during a second and the
/// microseconds the game waited for the lists before them
/// (`crate::list::thin::bakes_so_far`, F1 Bakes in order), as part of the
/// second's line; nothing in a second without either.
fn bakes_text([draws, us]: [u64; 2]) -> Option<String> {
    (draws > 0 || us > 0).then(|| format!("bake draws in order {draws} (the game waited {:.1} ms for the lists before them)", us as f64 / 1000.0))
}

/// The draws of the further bake programs during a second
/// (`crate::draw::bake_more_so_far`: all, those that had the bake's pass with
/// the F1 switch More bake shaders on, and those passes' microseconds), as
/// part of the second's line; nothing in a second without any.
fn bake_more_text([draws, passed, us]: [u64; 3]) -> Option<String> {
    (draws > 0).then(|| {
        if passed > 0 {
            format!("more bake shaders: {draws} draws, {passed} with a texture pass ahead ({:.1} ms)", us as f64 / 1000.0)
        } else {
            format!("more bake shaders: {draws} draws")
        }
    })
}

/// The memory sweep's part of a frame's line, if one ran (or its parts
/// finished beside the submissions) during the frame: its time on our
/// submitting thread, and its parts (those under 0.05 ms left out).
fn sweep_text(sweep_ms: &[f32; 5], sweeps: u64) -> Option<String> {
    let parts: Vec<String> =
        [(4, "what memory pressure let go"), (1, "its look at the card's memory"), (2, "empty blocks"), (3, "pipeline library")]
        .iter()
        .filter(|(at, _)| sweep_ms[*at] >= 0.05)
        .map(|(at, what)| format!("{what} {:.1} ms", sweep_ms[*at]))
        .collect();
    match (sweeps > 0, parts.is_empty()) {
        (false, true) => None,
        (true, true) => Some(format!("memory sweep {:.1} ms on our line", sweep_ms[0])),
        (true, false) => Some(format!("memory sweep {:.1} ms on our line, {}", sweep_ms[0], parts.join(", "))),
        (false, false) => Some(format!("memory sweep's parts beside: {}", parts.join(", "))),
    }
}

/// What read title memory that flights in the air may write, by the places
/// of `crate::host::reads_so_far`.
const READ_BY: [&str; 6] = [
    "a buffer copy",
    "a fill of upload memory",
    "a texture's upload",
    "a buffer copy at its place",
    "a copy the card makes for us",
    "a read ahead elsewhere",
];

/// The parts of the submitting thread's preparing shown, by the places of
/// `crate::host::phases_so_far`, in the order they come.
const PHASES: [(usize, &str); 10] = [
    (12, "card steps planned"),
    (14, "heaps' records and sweep"),
    (0, "write-watch asking"),
    (1, "title bytes under flights"),
    (2, "lists' steps"),
    (6, "of them refreshes"),
    (3, "snapshots"),
    (4, "copies in the card's memory"),
    (15, "waiting for the heaps' records"),
    (5, "lists sent"),
];

/// The preparing's part of a frame's line (parts under 0.05 ms left out;
/// none: `None`).
fn phases_text(phases_ms: &[f32; 22]) -> Option<String> {
    let parts: Vec<String> = PHASES
        .iter()
        .filter(|(at, _)| phases_ms[*at] >= 0.05)
        .map(|(at, what)| format!("{what} {:.1}", phases_ms[*at]))
        .collect();
    (!parts.is_empty()).then(|| format!("preparing (ms): {}", parts.join(" · ")))
}

/// What the submitting thread waited for, by the places of
/// `crate::host::waits_so_far` (none at 1).
const WAITED_FOR: [&str; 11] = [
    "the submission lock",
    "the card: our compare results full",
    "the card: a synchronous submission or present",
    "the card: it had run them",
    "the card: a memory value",
    "the card: title memory changed under shader writes",
    "the card: title memory read",
    "the card: a step of ours",
    "the card: lists in the air",
    "the card: bottom-of-pipe writes",
    "the card: a blocking fence wait",
];

/// The waits' part of a frame's line: what the submitting thread waited for
/// and how long, the waits for title memory read with what read it (those
/// of under 0.05 ms left out; none: "no waits").
fn waits_text(waits_ms: &[f32; 11], reads_ms: &[f32; 6]) -> String {
    let parts: Vec<String> = WAITED_FOR
        .iter()
        .zip(waits_ms)
        .enumerate()
        .filter(|(_, (what, ms))| !what.is_empty() && **ms >= 0.05)
        .map(|(at, (what, ms))| {
            let by: Vec<String> = READ_BY
                .iter()
                .zip(reads_ms)
                .filter(|(_, ms)| **ms >= 0.05 && at == 6)
                .map(|(by, ms)| format!("{by} {ms:.1}"))
                .collect();
            if by.is_empty() {
                format!("waited for {what} {ms:.1} ms")
            } else {
                format!("waited for {what} {ms:.1} ms (read by {})", by.join(", "))
            }
        })
        .collect();
    if parts.is_empty() { "no waits".to_owned() } else { parts.join(" · ") }
}

/// What the line's thread stood at, by the numbers of
/// `crate::queue::line_so_far`.
const STOOD_AT: [&str; 5] = ["nothing", "lists being translated", "a fence", "a value in memory", "something else"];

/// The line's part of a frame's line: what our thread worked, chose and
/// stood at, and the game's waits for drains (the waits of under 0.05 ms
/// left out).
fn line_text(line_ms: &[f32; 8]) -> String {
    let mut parts = vec![format!("line worked {:.1} ms", line_ms[5])];
    if line_ms[7] >= 0.05 {
        parts.push(format!("chose and joined {:.1} ms", line_ms[7]));
    }
    for (what, ms) in STOOD_AT.iter().zip(line_ms) {
        if *ms >= 0.05 {
            parts.push(format!("stood at {what} {ms:.1} ms"));
        }
    }
    if line_ms[6] >= 0.05 {
        parts.push(format!("game drained {:.1} ms", line_ms[6]));
    }
    parts.join(" · ")
}

/// A frame's present: how long after its last the game asked to present
/// it, how long after that its turn came in our line (we began to show it),
/// and how long the swap chain's Present took (ms; none where not known).
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct PresentTimes {
    gap_ms: Option<f32>,
    line_ms: Option<f32>,
    present_ms: f32,
}

impl PresentTimes {
    /// Of a present the game asked for at `asked` (the one before at
    /// `before`), reached at `reached`, whose Present took `took`.
    fn of(asked: Option<Instant>, before: Option<Instant>, reached: Instant, took: Duration) -> PresentTimes {
        let ms = |d: Duration| d.as_secs_f32() * 1e3;
        PresentTimes {
            gap_ms: asked.zip(before).map(|(a, b)| ms(a.saturating_duration_since(b))),
            line_ms: asked.map(|a| ms(reached.saturating_duration_since(a))),
            present_ms: ms(took),
        }
    }
}

/// When the game asked to present its last frames: the frame's number and
/// the moment, at the number's place modulo their count.
static ASKED: Mutex<[(u64, Option<Instant>); 32]> = Mutex::new([(0, None); 32]);

/// The game called its present for `frame` at `asked` (`crate::queue`).
pub(crate) fn game_present(frame: u64, asked: Instant) {
    if !recording() {
        return;
    }
    lock(&ASKED)[(frame % 32) as usize] = (frame, Some(asked));
}

/// Our Present of the game's `frame` (`crate::host`): its turn came at
/// `reached`, and the swap chain's Present took `took`. For the frame's line
/// right after it.
pub(crate) fn our_present(frame: u64, reached: Instant, took: Duration) {
    if !recording() {
        return;
    }
    let (asked, before) = {
        let all = lock(&ASKED);
        let at = |n: u64| {
            let (of, at) = all[(n % 32) as usize];
            at.filter(|_| of == n)
        };
        (at(frame), frame.checked_sub(1).and_then(at))
    };
    let times = PresentTimes::of(asked, before, reached, took);
    if let Some(r) = lock(&NOW).as_mut() {
        r.present = Some(times);
    }
}

/// The frames since the last second line: how many, their time (ms), the
/// longest.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Second {
    frames: u32,
    ms: f64,
    worst: f32,
}

impl Second {
    fn add(&mut self, ms: f32) {
        self.frames += 1;
        self.ms += f64::from(ms);
        self.worst = self.worst.max(ms);
    }

    /// Frames a second and the mean frame (ms) over all of them (not the
    /// last quarter second's alone); the sample's when there were none.
    fn rate(&self, s: &Stats) -> (f64, f64) {
        if self.frames == 0 || self.ms <= 0.0 {
            (s.fps, s.frame_ms)
        } else {
            let n = f64::from(self.frames);
            (n * 1e3 / self.ms, self.ms / n)
        }
    }
}

/// The plan's reading of a second's card and submit times (master plan,
/// section III-8; 2026-12-07, for R2-B1): the card busy for 95% of the frame
/// or more is a GPU-bound second (0); the submit thread busy for 90% of the
/// frame or more while the card is busy under 85%, CPU-bound on our side (1);
/// anything else, neither alone (2: the title's own threads, or both near
/// their limit). So a run's summary says which side to work on. Larp's
/// recording has the same.
fn bound(card_busy: f64, submit_ms: f64, frame_ms: f64) -> usize {
    if card_busy >= 95.0 {
        0
    } else if card_busy < 85.0 && frame_ms > 0.0 && submit_ms >= 0.9 * frame_ms {
        1
    } else {
        2
    }
}

/// The summary's line of [`bound`]'s seconds; none without a second line.
fn bound_line(seconds: [u64; 3]) -> Option<String> {
    let all: u64 = seconds.iter().sum();
    (all > 0).then(|| {
        let share = |i: usize| 100.0 * seconds[i] as f64 / all as f64;
        format!(
            "Bound (the plan's III-8 reading of each second): card {:.0}% · our submit thread {:.0}% · neither alone {:.0}%",
            share(0),
            share(1),
            share(2)
        )
    })
}

/// Sums of the second lines, for the summary's means.
#[derive(Default)]
struct Sums {
    lines: u64,
    card_busy: f64,
    card_ms: f64,
    submit_ms: f64,
    game_ms: f64,
    game_lines: u64,
    /// The seconds by [`bound`]'s reading (2026-12-07).
    bound: [u64; 3],
}

struct Recording {
    out: std::io::BufWriter<std::fs::File>,
    path: std::path::PathBuf,
    began: Instant,
    /// Seconds since the start the next second line is due at.
    next_line: f64,
    lines: u64,
    marks: u64,
    hitches: u64,
    /// Every frame's time (ms) and draws, for the summary; this second's
    /// frames.
    frames: Vec<f32>,
    draws: Vec<u32>,
    second: Second,
    /// How many frames there were at each mark (F4), for the summary's parts.
    marks_at: Vec<usize>,
    /// The parts' names (one more than the marks; empty: none), from the
    /// timed test's steps (`super::script`).
    part_names: Vec<String>,
    /// The typical frame (ms): a slow mean of those that were no hitch.
    typical: f32,
    /// Hitches waiting for the sample that holds them: the frame's number,
    /// seconds since the start, the clock, ms, the typical then.
    pending: Vec<(u64, f64, [u16; 7], f32, f32)>,
    before: Option<Snap>,
    /// The counters at the frame before, for each frame's line.
    frame_before: Snap,
    clocks_before: Clocks,
    /// The present of the frame about to be counted ([`our_present`]).
    present: Option<PresentTimes>,
    settings: Vec<(&'static str, String)>,
    size: (u32, u32),
    sums: Sums,
    /// The last window of the card's costs written (`crate::host::costs`).
    window: u64,
    /// The clamp passes so far at the second line before
    /// (`crate::draw::clamps_so_far`).
    clamps_before: [u64; 10],
    /// The bake draws in order and the game's wait so far at the second
    /// line before (`crate::list::thin::bakes_so_far`).
    bakes_before: [u64; 2],
    /// Our state changes so far at the costs window before
    /// (`crate::host::costs::state_changes_so_far`).
    states_before: [[u64; crate::host::costs::STATE_KINDS.len()]; crate::host::costs::STATE_KINDS.len()],
    /// The changes set for the game's commands so far at the costs window
    /// before (`crate::host::costs::changes_so_far`).
    changes_before: [[u64; crate::host::costs::CHANGE_KINDS.len()]; crate::host::costs::PASS_FAMILIES.len()],
    /// The further bake programs' draws so far at the second line before
    /// (`crate::draw::bake_more_so_far`).
    more_before: [u64; 3],
    /// The title's shading-rate calls so far at the second line before
    /// (`crate::list::shading_rates_so_far`).
    rates_before: [u64; 9],
    /// The game's host lists, those left out, our state lists ahead of
    /// them and textures moved at a list's end so far, at the second line
    /// before (`crate::host::lean::so_far`).
    lists_before: [u64; 4],
    /// The reads elsewhere done on the card, their bytes, and the waits for
    /// them instead so far, at the second line before
    /// (`crate::host::card_steps::moved_so_far`).
    moved_before: [u64; 3],
    cq_before: [u64; 18],
    /// The list methods we lack that the title called, as last written.
    missing: Vec<usize>,
    /// Whether the card was being measured at the last sample (the card-cost
    /// panel's button is not a menu entry; its changes are written as one).
    measuring: bool,
}

impl Recording {
    fn write(&mut self, at: f64, clock: [u16; 7], text: &str) {
        let _ = writeln!(self.out, "{} {}  {text}", clock_text(clock), since_text(at));
        self.lines += 1;
    }

    fn write_now(&mut self, text: &str) {
        let at = self.began.elapsed().as_secs_f64();
        self.write(at, clock(), text);
    }
}

fn lock<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a recording runs.
pub(crate) fn recording() -> bool {
    ON.load(Relaxed)
}

/// F2: starts a recording, or stops the one running.
pub(crate) fn toggle() {
    if recording() { stop() } else { start() }
}

fn folder() -> Option<std::path::PathBuf> {
    Some(mudskipper_core::config::user_dir()?.join("recordings"))
}

/// A new folder for a frame generation shot (the `[` key, `crate::interp`):
/// beside the recordings, `shots\<date>-<time>-<ms>`.
pub(crate) fn shot_folder() -> Option<std::path::PathBuf> {
    let c = clock();
    Some(
        mudskipper_core::config::user_dir()?
            .join("shots")
            .join(format!("{:04}-{:02}-{:02}-{:02}{:02}{:02}-{:03}", c[0], c[1], c[2], c[3], c[4], c[5], c[6])),
    )
}

/// A frame generation shot was taken into `folder`: said in the recording.
pub(crate) fn shot(folder: &std::path::Path) {
    if !recording() {
        return;
    }
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    r.write_now(&format!("SHOT frame generation views saved to {} ([)", folder.display()));
    let _ = r.out.flush();
}

/// Starts a recording, if none runs (F2, the timed test).
pub(crate) fn start() {
    let mut now = lock(&NOW);
    if now.is_some() {
        return;
    }
    let made = (|| -> std::io::Result<(std::fs::File, std::path::PathBuf)> {
        let folder = folder().ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?;
        std::fs::create_dir_all(&folder)?;
        let c = clock();
        let path = folder.join(format!(
            "recording-{:04}-{:02}-{:02}-{:02}{:02}{:02}.txt",
            c[0], c[1], c[2], c[3], c[4], c[5]
        ));
        Ok((std::fs::File::create(&path)?, path))
    })();
    let (file, path) = match made {
        Ok(made) => made,
        Err(e) => {
            tracing::warn!(error = %e, "recording: could not start");
            *lock(&LAST) = Some(Last::Failed(e.to_string()));
            return;
        }
    };
    let c = clock();
    let mut r = Recording {
        out: std::io::BufWriter::new(file),
        path,
        began: Instant::now(),
        next_line: 0.0,
        lines: 0,
        marks: 0,
        hitches: 0,
        frames: Vec::new(),
        draws: Vec::new(),
        second: Second::default(),
        marks_at: Vec::new(),
        part_names: vec![String::new()],
        typical: 0.0,
        pending: Vec::new(),
        before: None,
        frame_before: Snap::now(),
        clocks_before: Clocks::now(),
        present: None,
        settings: settings_now(),
        size: (0, 0),
        sums: Sums::default(),
        window: 0,
        clamps_before: crate::draw::clamps_so_far(),
        bakes_before: crate::list::thin::bakes_so_far(),
        states_before: crate::host::costs::state_changes_so_far(),
        changes_before: crate::host::costs::changes_so_far(),
        more_before: crate::draw::bake_more_so_far(),
        rates_before: crate::list::shading_rates_so_far(),
        lists_before: crate::host::lean::so_far(),
        moved_before: crate::host::card_steps::moved_so_far(),
        cq_before: crate::host::cq::sent(),
        missing: Vec::new(),
        measuring: crate::live::SHADER_COSTS.get(),
    };
    let _ = writeln!(
        r.out,
        "Mudskipper recording · started {:04}-{:02}-{:02} {}",
        c[0],
        c[1],
        c[2],
        clock_text(c)
    );
    let _ = writeln!(r.out, "{}", LEGEND);
    let changed: Vec<String> = crate::live::entries()
        .iter()
        .filter(|e| e.changed())
        .map(|e| format!("{} = {}", e.label, value_text(e)))
        .collect();
    let _ = writeln!(
        r.out,
        "Settings changed from their defaults: {}",
        if changed.is_empty() { "none".to_owned() } else { changed.join(" · ") }
    );
    for line in run_lines(
        (crate::frame::asked().is_some(), crate::live::FRAME_INTERVAL_SET.get(), crate::live::FRAME_INTERVAL_MS.get()),
        super::upscaler(),
        crate::live::FRAMEGEN.get(),
        crate::live::SHADER_COSTS.get(),
        &SWITCHES.map(|name| (name, std::env::var(name).ok())),
    ) {
        let _ = writeln!(r.out, "{line}");
    }
    let _ = writeln!(r.out, "{}", card_memory_line(crate::host::host().map(|h| h.gpu_upload_supported())));
    if let Some(line) = super::pictures::begin(&r.path) {
        let _ = writeln!(r.out, "{line}");
    }
    let _ = writeln!(r.out);
    let _ = r.out.flush();
    tracing::info!(path = %r.path.display(), "recording: started");
    *now = Some(r);
    ON.store(true, Relaxed);
}

/// Stops the recording running, if one does.
pub(crate) fn stop() {
    ON.store(false, Relaxed);
    let Some(mut r) = lock(&NOW).take() else { return };
    let seconds = r.began.elapsed().as_secs_f64();
    if let Some(line) = super::pictures::end() {
        r.write_now(&line);
    }
    let _ = writeln!(r.out);
    for line in summary(&r.frames, &r.draws, (&r.marks_at, &r.part_names), seconds, r.hitches, r.marks, &r.sums) {
        let _ = writeln!(r.out, "{line}");
    }
    let _ = r.out.flush();
    // (Its lines on disk: the flipbook takes those of the pictures' frames.)
    super::pictures::save();
    tracing::info!(path = %r.path.display(), seconds, "recording: stopped");
    *lock(&LAST) = Some(Last::Saved { path: r.path, seconds, hitches: r.hitches });
}

/// F4: a mark at this moment ("something happened here").
pub(crate) fn mark() {
    if !recording() {
        return;
    }
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    r.marks += 1;
    let n = r.marks;
    let at = r.frames.len();
    r.marks_at.push(at);
    r.part_names.push(String::new());
    r.write_now(&format!("MARK {n} ---------------------------------------- (F4)"));
    let _ = r.out.flush();
}

/// A step of the timed test (`super::script`): a mark saying `said`, its
/// part named `name`. With no frame since the start or the mark before, the
/// part there is named instead, and the line says AUTO.
pub(crate) fn mark_as(name: &str, said: &str) {
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    let at = r.frames.len();
    if r.marks_at.last().copied().unwrap_or(0) == at {
        if let Some(last) = r.part_names.last_mut() {
            *last = name.to_owned();
        }
        r.write_now(&format!("AUTO {said}"));
    } else {
        r.marks += 1;
        let n = r.marks;
        r.marks_at.push(at);
        r.part_names.push(name.to_owned());
        r.write_now(&format!("MARK {n} ---------------------------------------- {said}"));
    }
    let _ = r.out.flush();
}

/// A line of the timed test's (`super::script`), while recording.
pub(crate) fn note(text: &str) {
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    r.write_now(text);
    let _ = r.out.flush();
}

/// `MUD_REC_AUTO=1`: a recording starts by itself at the first frame shown
/// and runs till the game ends (or F2 stops it), for a tester who cannot
/// press F2 (a game that stands at its loading screen). Unset: nothing.
fn auto_start() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Relaxed) {
        return;
    }
    DONE.store(true, Relaxed);
    if std::env::var("MUD_REC_AUTO").is_ok_and(|v| v.trim() == "1") {
        start();
    }
}

/// A frame was shown, `ms` after the one before.
pub(crate) fn frame(ms: f32) {
    auto_start();
    if !recording() || !ms.is_finite() {
        return;
    }
    let (snap, clocks) = (Snap::now(), Clocks::now());
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    r.frames.push(ms);
    r.second.add(ms);
    let n = r.frames.len() as u64;
    let (at, c) = (r.began.elapsed().as_secs_f64(), clock());
    super::pictures::shown(n, c, at);
    let typical = r.typical;
    let hitch = typical > 0.0 && is_hitch(ms, typical);
    if hitch {
        r.pending.push((n, at, c, ms, typical));
    } else {
        r.typical = if typical > 0.0 { typical + (ms - typical) * 0.05 } else { ms };
    }
    // Every frame its own line, with what changed while it was made (on
    // disk with the sample's flush, four times a second).
    let changed = snap.since(r.frame_before);
    let cost = clocks.cost(r.clocks_before, ms);
    (r.frame_before, r.clocks_before) = (snap, clocks);
    r.draws.push(u32::try_from(cost.draws).unwrap_or(u32::MAX));
    let present = r.present.take();
    let text = frame_line(n, ms, &cost, present.as_ref(), &changed, hitch);
    r.write(at, c, &text);
}

/// Whether a frame of `ms` is a hitch beside the typical one.
pub(crate) fn is_hitch(ms: f32, typical: f32) -> bool {
    ms >= HITCH_MS && ms >= HITCH_TIMES * typical
}

/// The overlay sampled its numbers (four times a second).
pub(crate) fn sample(s: &Stats) {
    // The timed test moves on first: its marks and settings belong to this
    // sample.
    super::script::tick(s.pipelines_making);
    if !recording() {
        return;
    }
    let snap = Snap::now();
    let sweep = crate::host::sweep_waits();
    let behind = crate::host::sweeps_behind();
    let mut now = lock(&NOW);
    let Some(r) = now.as_mut() else { return };
    // The hitches of this sample, with what changed in it.
    let changed = r.before.map(|b| snap.since(b)).unwrap_or_default();
    for (n, at, c, ms, typical) in std::mem::take(&mut r.pending) {
        r.hitches += 1;
        let text = hitch_line(n, ms, typical, &changed, s);
        r.write(at, c, &text);
    }
    r.before = Some(snap);
    // Settings changed in the menu, and the picture's size.
    let settings = settings_now();
    for ((label, was), (_, is)) in r.settings.clone().iter().zip(&settings) {
        if was != is {
            r.write_now(&format!("SETTING {label}: {was} -> {is}"));
        }
    }
    r.settings = settings;
    // The card measured or not (what measuring costs: docs/gpu-plan.md,
    // step 0.2).
    let measuring = crate::live::SHADER_COSTS.get();
    if measuring != r.measuring {
        r.measuring = measuring;
        let [was, is] = [!measuring, measuring].map(|on| if on { "on" } else { "off" });
        r.write_now(&format!("SETTING Measuring the card: {was} -> {is}"));
    }
    if s.size != r.size && s.size != (0, 0) {
        r.size = s.size;
        let upscaler = super::upscaler().unwrap_or_else(|| "native".to_owned());
        r.write_now(&format!("PICTURE {}x{} · upscaler {upscaler}", s.size.0, s.size.1));
    }
    // The second's line.
    let at = r.began.elapsed().as_secs_f64();
    if at >= r.next_line {
        r.next_line = (r.next_line + 1.0).max(at.floor());
        let second = std::mem::take(&mut r.second);
        let mut text = second_line(s, second, sweep, behind);
        // The clamp passes of the second, by why, and the commit left.
        let clamps = crate::draw::clamps_so_far();
        let passes: [u64; 10] = std::array::from_fn(|i| clamps[i].saturating_sub(r.clamps_before[i]));
        r.clamps_before = clamps;
        let bakes = crate::list::thin::bakes_so_far();
        let baked = [0, 1].map(|i| bakes[i].saturating_sub(r.bakes_before[i]));
        r.bakes_before = bakes;
        let more_bakes = crate::draw::bake_more_so_far();
        let more_baked = [0, 1, 2].map(|i| more_bakes[i].saturating_sub(r.more_before[i]));
        r.more_before = more_bakes;
        let rates = crate::list::shading_rates_so_far();
        let rated: [u64; 9] = std::array::from_fn(|i| rates[i].saturating_sub(r.rates_before[i]));
        r.rates_before = rates;
        let lists = crate::host::lean::so_far();
        let listed: [u64; 4] = std::array::from_fn(|i| lists[i].saturating_sub(r.lists_before[i]));
        r.lists_before = lists;
        let moves = crate::host::card_steps::moved_so_far();
        let moved: [u64; 3] = std::array::from_fn(|i| moves[i].saturating_sub(r.moved_before[i]));
        r.moved_before = moves;
        let cq = crate::host::cq::sent();
        let to_cq: [u64; 18] = std::array::from_fn(|i| cq[i].saturating_sub(r.cq_before[i]));
        r.cq_before = cq;
        for more in [
            clamps_text(&passes, second.frames),
            commit_text(crate::commit::headroom(), crate::commit::pressed()),
            bakes_text(baked),
            bake_more_text(more_baked),
            shading_text(&rated, second.frames),
            lists_text(&listed, second.frames),
            moves_text(&moved, second.frames),
            queues_text(crate::host::spans::shown()),
            compute_queue_text(&to_cq, second.frames),
        ]
            .into_iter()
            .flatten()
        {
            text.push_str(" | ");
            text.push_str(&more);
        }
        r.write(at, clock(), &text);
        // List methods we lack, once each time the game calls another.
        let missing = crate::object::missing_called(crate::object::LIST);
        if missing != r.missing {
            r.missing = missing;
            let slots: Vec<String> = r.missing.iter().map(|at| format!("{at:#x}")).collect();
            r.write(at, clock(), &format!("MISSING list methods the game called that we lack: {}", slots.join(", ")));
        }
        r.sums.lines += 1;
        r.sums.card_busy += s.card_busy;
        r.sums.card_ms += s.card_ms;
        r.sums.submit_ms += s.submit_ms;
        // Which side held the second, by the plan's III-8 rule (2026-12-07).
        r.sums.bound[bound(s.card_busy, s.submit_ms, second.rate(s).1)] += 1;
        if let Some(c) = s.shader_costs.as_ref().filter(|_| s.shader_costs_on) {
            r.sums.game_ms += c.total_ms;
            r.sums.game_lines += 1;
            // Every window of the card's costs (two seconds) as it comes:
            // a spike's is among them.
            if c.window != r.window {
                r.window = c.window;
                if !c.families.is_empty() {
                    let families: Vec<String> =
                        c.families.iter().map(|(name, ms, n)| format!("{name} {ms:.2} ms ({n})")).collect();
                    r.write(at, clock(), &format!("FAMILIES {}", families.join(" · ")));
                }
                if !c.top.is_empty() {
                    let text = programs_line(c);
                    r.write(at, clock(), &text);
                    if let Some(text) = mix_line(c) {
                        r.write(at, clock(), &text);
                    }
                }
                let text = ours_line(c);
                r.write(at, clock(), &text);
                let text = untimed_line(c);
                r.write(at, clock(), &text);
                let states = crate::host::costs::state_changes_so_far();
                let changed: Vec<Vec<u64>> = states
                    .iter()
                    .zip(&r.states_before)
                    .map(|(now, then)| now.iter().zip(then).map(|(a, b)| a.saturating_sub(*b)).collect())
                    .collect();
                r.states_before = states;
                if let Some(text) = states_line(&changed, c.frames) {
                    r.write(at, clock(), &text);
                }
                // Step R0 of docs/render-cost-plan.md.
                let changes = crate::host::costs::changes_so_far();
                let set: [[u64; crate::host::costs::CHANGE_KINDS.len()]; crate::host::costs::PASS_FAMILIES.len()] =
                    std::array::from_fn(|f| std::array::from_fn(|k| changes[f][k].saturating_sub(r.changes_before[f][k])));
                r.changes_before = changes;
                let work = crate::flash::work_taken();
                for text in [
                    cold_line(c),
                    globals_line(c),
                    spread_line(c),
                    changes_line(&set, c.frames),
                    work.and_then(|(frames, work)| groups_line(c, frames, &work)),
                    dxil_line(c),
                    split_line(c),
                ]
                .into_iter()
                .flatten()
                .chain(crate::reads::lines())
                {
                    r.write(at, clock(), &text);
                }
            }
        }
    }
    let _ = r.out.flush();
}

/// For the corner while recording: how long so far; and what the timed test
/// does (`super::script`) and F2's pictures (`super::pictures`), with or
/// without a recording.
pub(crate) fn corner() -> Option<String> {
    let auto = [super::script::corner(), super::pictures::corner()]
        .into_iter()
        .flatten()
        .reduce(|a, b| format!("{a} · {b}"));
    if !recording() {
        return auto;
    }
    let seconds = lock(&NOW).as_ref()?.began.elapsed().as_secs();
    // The one overlay look's mark (2026-12-07, plan UI-8b).
    let rec = format!("● {}", mudskipper_menu::hud::rec_text(seconds));
    Some(match auto {
        Some(auto) => format!("{rec} · {auto}"),
        None => rec,
    })
}

/// For the menu: what the recording does, or where the last one went.
pub(crate) fn status() -> String {
    if let Some(r) = lock(&NOW).as_ref() {
        let seconds = r.began.elapsed().as_secs();
        return format!(
            "recording {:02}:{:02} · {} hitches · {} marks · F4 marks, F2 stops",
            seconds / 60,
            seconds % 60,
            r.hitches,
            r.marks
        );
    }
    match lock(&LAST).as_ref() {
        Some(Last::Saved { path, seconds, hitches }) => {
            format!("saved {} ({:.0} s, {hitches} hitches)", path.display(), seconds)
        }
        Some(Last::Failed(e)) => format!("could not start: {e}"),
        None => "off · F2 starts · ] runs the timed test".to_owned(),
    }
}

/// What the second lines hold, at the head of the file.
const LEGEND: &str = "frame N: every frame shown, its time | the graphics card's time in it (the frame less the card's idle), our submitting thread's, the draws run and skipped | game's present +: how long after its last present the game asked to present this frame; shown after: how long after it asked we began to show it (its turn in our line); Present: the swap chain's Present call; game held: how long the game's threads waited at presents for room in our line during this frame | line worked: our line's thread preparing and sending the game's submissions during this frame; chose and joined: it choosing the next entry and taking others along (a wait for a value met there in); stood at: what it waited at with nothing it could send (lists being translated, a fence, a value in memory the card writes, something else, nothing); game drained: the game's threads waiting for the line to empty (a read-back) | waited for: what our submitting thread waited for during this frame, the submission lock (another thread of ours held it) or the card, by why (our compare results full, a synchronous submission or present, a memory value, title memory read or changed under shader writes, lists in the air, ...), title memory read with what read it; no waits: none | preparing (ms): the submitting thread's preparing by part (card steps planned, heaps' records and sweep, write-watch asking, title bytes under flights, lists' steps and of them refreshes, snapshots, copies in the card's memory, waiting for the heaps' records, lists sent) | what happened while it was made: shaders made (and compiled anew, how long), textures uploaded, the memory sweep's full wait, the memory sweep (its time on our submitting thread, and its parts wherever they ran: what memory pressure let go, the look at the card's memory, empty blocks let go, the pipeline library), why draws were skipped (the ray-tracing structure builder off, shaders being made, shaders refused, what they read not bound, other), new textures that met the runtime remapping memory (those read once it held still, F1 Textures: New textures wait for remaps, and how long that waited; those filled with holes, zeros where pages were away), slots that waited for a new texture to be shown and what they showed meanwhile (the same texture moved, told by its bytes; the stand-in where the bytes were another texture's, F1 Textures: Check kept textures; another texture's unchecked, with that off; one of another size, unchecked where the levels both have could not be compared or with F1 Textures: Check kept textures of another size off; the same texture in another size, told by the bytes of those levels; the stand-in where they were another texture's), the game's storage requests that went wrong (failed; short: the data ended before its destination was full; decode errors; unsupported; source left over: a compressed stream ended before its source did), each a model or texture left holding old or zero bytes; slots blanked: those given the gray stand-in where they had shown a texture (by why: written with a view whose texture waits, its upload on its way, for lists sent before, what it showed went, kept no more), those given a null view (it reads as zeros: black), and those that stopped showing another texture for want of room in the card's memory; waited longer for textures: submissions that waited longer for uploads on their way because a data texture's slot was null (MUD_DATA_LAND_US) or a slot that showed a texture was gray (MUD_STANDIN_LAND_US), and how long; HITCH if it was one.\nEach second: frame rate over the whole second (with frame generation, the game's own in brackets) · its mean frame time and longest frame · 1% low over the last 10 s · then the last quarter second's: graphics card busy and its time a frame · the game's commands on the card (draws, mesh, compute) · our submitting thread · the slowest command list · draws and those skipped · shaders being made · textures due · memory sweep's full waits · video memory (and of it the title's memory outside buffers, the windows, in the card's memory the CPU writes through the bus (MUD_WINDOWS_BAR_MB) and as copies there, and title memory by address there, with the most the copies and title memory by address may take: MUD_CARD_WINDOWS_MB; the render targets' share of video memory; then the windows left in the PC's memory since the start, which every draw that uses them reads across the bus, in all and by why: at the room line (80 % of the card's budget, MUD_WINDOWS_ROOM_PERCENT), at the limit (MUD_CARD_WINDOWS_MB, MUD_WINDOWS_BAR_MB), other (the card not ready, placements off, no buffer made); each such window is also a log line, the first 64 then every 32nd) · system memory · CPU · over the whole second: the argument clamp passes a frame, by why the batch before ended (a new list, shaders that store, a copy, a wait, full: the table, a copy the pass does not read, other), those without the full wait, the dispatches a batch was kept open past (with the F1 switch Fewer argument clamp passes on) · the commit left (valve engaged: memory pressure lets caches go) · the bake draws translated in order (F1 switch Bakes in order) and how long the game waited for the lists before them · the draws of the further bake shaders (more bake shaders), and with the F1 switch More bake shaders on those with a texture pass ahead and what the passes took · the game's shading-rate calls a frame by the rate asked (counted, not applied: every draw is shaded at the full rate) and those asking for a rate from the primitives or an image · the game's lists a frame, those left out with nothing but settings in them (F1 switch Leave out empty lists), our state lists ahead of them, and the textures a list moved at its end for the list after it (F1 switch Fold state lists) · the reads through another host copy of what a flight's copy put that were done on the card (F1 switch Reads elsewhere on the card), their KB a frame, and the submissions that waited for such reads instead · with MUD_CARD_SPANS=1, the card's work a frame by the game's queue its submissions came from (drawing, compute, copy, parts of several joined in one submission), of it on lists of ours, and the card idle between submissions · with MUD_COMPUTE_QUEUE, the stretches of the game's compute lists sent to our compute queue a frame, and their lists, then in the second: the game's compute lists kept off it for good after their trial because they touched a depth texture, compute lists cut where they touched one (what follows runs on the drawing queue), and depth work left out of a compute list (should be 0); with MUD_COMPUTE_QUEUE=2 also how often a frame the drawing queue waited for the compute queue, by why (a list behind compute lists in the same submission, and of those at one of our state lists, at a game list, at our compare after the lists, or another list of ours; a texture both use, our copies in the card's memory both use, one of the game's waits met by work still on the card, what our card steps read that compute work still on the card may write, everything before it: a submission without a plan, one of the game's compute queue that has a drawing list, or a switch that counts on one order; a fetch of what shaders wrote), and how often a stretch of drawing lists went beside compute lists without a wait. Every window of the card's costs (two seconds) while the card is measured, FAMILIES: the card's time by family of the game's passes; PROGRAMS: the costliest programs per frame, as the F1 card-cost panel shows them (ms, how many of their commands, kind), the split mesh programs, and the commands not timed; MIX: what the costliest of them are made of on the console, their instructions counted over the whole program (all stages, not one thread's path) by class: vector, and of it 16-bit math, packed 16-bit math, cross-lane reads, sub-dword selects, register-indexed moves, transcendentals and legacy products (the kinds the translation makes dearest), then LDS, image, buffer, scalar memory and scalar (counted once per pipeline, from the first window that asks: of the pipelines summed under the program's name, the one that took the most time in it, named with how many there were and its share of the time where more than one); OURS: our own work on the card per frame by what it is (in the game's lists: argument clamps, stand-in lighting and reflections, our indirect light (F1 Our indirect light: beside the game's, or in its place), the FidelityFX upscaler and frame generation, our closing work at each list's end; in lists of ours: the present, texture uploads and copies ahead of a list, the card copies' changed bytes sent up, hashed and compared), then ours and the game's commands in all; the card's time a frame less those two is barriers, the game's copies and clears, and the card waiting with work queued. BETWEEN: of that, the time between timed commands inside a list, by what the list recorded there (copies, clears, the game's barriers, state changes of ours, nothing), and apart, by the same, the time at a list's end from its last timed command to our closing work; then the card's time between lists (from one list's end to the next one's start, in the order they ran; gaps of 5 ms or more left out) and how many gaps and lists, and of it what came before the game's lists, before our state lists ahead of them, before our memory system's lists (the changed bytes sent up, the hashing, the compare after the lists), before our other lists, and before a list's very end (from our closing work to past the copy of the list's timestamps, which only measuring does); then the host lists of the game's that ran, with timed work (draws, dispatches, ours) and without it by what was recorded in them (nothing, copies, clears, the game's barriers, state changes of ours), and how many began behind a wait for a memory value (the game's list cut there). STATES: our state changes of the game's textures per frame, by the kinds of state they go from and to, the most first. COLD: the game's commands by how they started (warm: right after another of its commands; first in a list; after an argument clamp pass, other work of ours, the game's barriers, state changes of ours, copies or clears: those drain the card first, so the command's time holds its whole start), how many a frame and their ms; what those not started warm took above their programs' warm means, and the ms of those whose programs had too few warm commands to compare; then of those started after the game's barriers, by what our barriers made of them (nothing recorded; precise: an unordered access barrier on the textures, a global barrier; without precise barriers: unordered access barriers on textures, transitions, aliasing, a wait for all shader writes for a buffer; a full drain in a compute list, with precise barriers off, or for why the barriers could not be made precise), how many a frame, their ms, their ms above their programs' warm means, and the gaps before them, how many and their ms; then of those started after state changes of ours, by the last change (the kinds of state it went from and to), the same; then the same per costliest program. GLOBALS: of the game's commands started after our global barriers, per frame by the barrier (its sync stages and accesses before and after, as the game asked them and, where more, as we waited: we add the work we do in the game's stead), how many, their ms, their ms above their programs' warm means, and the gaps before them; the costliest first. SPREAD: per costliest program, a command's time in µs (a tenth of its commands took up to, the middle, nine tenths, the longest; in quarter octaves). CHANGES: per family of pass (scene geometry, shadows, lighting and rays, other draws, other dispatches), the game's commands a frame and the pipelines, root signatures, descriptor heaps and render targets our host lists set for them. GROUPS (F1 switch Read back what indirect commands ran): per costliest program, its indirect commands a frame and those that ran empty, its direct ones, and the work of a command (groups, or vertex instances of a draw) on average with its spread. DXIL: per costliest program, what our translation of it holds (of the pipelines summed under its name, the one that took the most time in the window, with how many there were and its share of the time where more than one, as in MIX; counted once per pipeline, from the first window that asks): guarded selects, legacy-product zero tests left (in brackets, for what each is kept: what may make the factor not tested an infinity or no number, by the first thing that may in the values it is made of), constant loads one dword at a time, constant rows and buffer loads and of them those whose address may differ between a wave's lanes (per lane: read lane by lane, not once for the wave; an estimate), texture reads, wave operations, loops, mesh outputs declared against lanes, a vertex or mesh program's outputs a vertex in dwords (a value a dword here) and of them the 16-bit values the console packs two to a dword, with what those take there, and the wave size given. WORK SPLIT (MUD_DRAW_STATS=1): per costliest drawing program, its work a frame (vertex, mesh and amplification shader lanes; primitives the rasterizer was given; pixels shaded) and its ms a frame split by a least-squares fit of each command's time into a fixed part a command and parts per unit of each kind of work, none below 0 (with the ns of each); commands overlap on the card, so the parts are estimates, and the queries that count the work may lengthen the times. READS (F1 switch Who reads what): over two frames every two seconds, per lighting or ray pass of the game's, each view it uses (t: read through a table, u: unordered access, a render target, the depth target; where its shaders find it, format and size, and a mark #nnnn, the same for the same memory in every line whatever the view's format; written: the pass stores to that kind of view, buffer or texture), with which other programs write it, read it in the same frame, and read what the pass wrote the next frame.\nBUILDER (with ray tracing on, MUD_BVH_BUILDER): every five seconds, the game's calls of its structure builder per frame: batches, bottom and top levels built and refitted, geometries, triangles (and of them refitted, the largest level), boxes, instances, the builds' flags, sizes asked, copies and rehydrations; the builder's and the traces' card time are in the PROGRAMS line. MEMORY (with ray tracing on): every ten seconds or so, title memory by address: its pages and copies, and per frame the dispatches that read it and build in it, the pages a ray reached that had no copy (those reads found 0: black where a ray should have hit; of them, while the card is measured, those inside a packed structure the title named and those within 1 MiB of a page we hold; and those below 4 GiB, those from 128 GiB on, and those that read our zeros already), pages turned down (not the title's memory), and the pages taken from those faults, at most 2,048 (MUD_FAULTS_RENEW: counted again from 0 every so many frames), and the pages that read a page of zeros of ours without a note once those are taken (MUD_FAULTS_QUIET), held and new since the line before; then the structure builder: its programs, whether it runs (off: not all have a host pipeline), the times it was made to rest (a stage could not be bound: it and the next frame without it) and the frames it sat out (rested or off: the stand-in lighting runs there) since the line before.\nSTORE (MUD_DSTORAGE_STORE=1): every ten seconds, the store of decoded textures kept across runs: requests served from it and their MB, not found, bad entries (dropped and decoded again), asked before it was read; stored and their MB, not stored (the writer's queue full, over MUD_DSTORAGE_STORE_GB); what it holds. PIPELINES (MUD_WATCHDOG_FEED, MUD_PIPELINE_NO_DROP, MUD_PIPELINE_MAKE_HERE): when a batch of 10 or more pipelines is all made, those the rush workers made, the waits without a budget and the longest, and how often the title's watchdog was fed. FINALS (MUD_FINALS=1 or MUD_STREAMED_FINAL=1): every ten seconds, since the start, the ranges made final (the write-combined heap's when a write lock on them closed, streamed resources' physical chunks when the streaming pager placed them: copied to the card once, then passed over until something ends them) and their MB, of them the streamed chunks and their MB, the MB copied once and passed over, how many were ended and by what (an event over them, our copy-backs, our other writes, a write lock, a release, an allocation, a chunk's release, a release in a map), the buffers the card has alone (sent up whole when made and at each write lock's close, never watched) and their MB, and how often they were sent up. HEAPFEED (MUD_HEAP_FEED=1 or 2, the game's heap hooks all in): every ten seconds, per frame, the ranges of its graphics heap the game said it wrote that went into the heap's twin, by what said it (write-backs, flips, transient pages released, kicked or retired, material constants, the record pool, views' instance lists, writes of ours) with their MB, then the MB passed over as the card's own (frame heaps 4 and 5) and announcements no twin holds (on a card with the heap in place, all of them).
HITCH frame N: a frame of at least 50 ms and 1.6 times the typical, with what the runtime did in the quarter second around it (written at the end of that quarter second, stamped with the frame's own time). MARK: F4, or a step of the timed test (]): what it changed from the settings as at the test's start, and for how long; the summary's parts are named by them. AUTO: the timed test's start, its first step and its end. SETTING: changed in the menu (and the card-cost panel's Measure). MISSING: list methods the game called that we lack, written again each time it calls another. PICTURES (F1 Pictures with F2): at the head, where the pictures go; at the end, how many were taken and missed. A picture is what the upscaler was given for a frame (render size, before the upscaling and the game's UI), named by that frame's line: its clock and number; while frame generation makes frames, the frames shown instead (MUD_REC_PICTURES_BETWEEN): each in-between frame, with a cyan square bottom right and a name ending _between, and the real frame after it (_real), at half the output size each way, named by the last frame line before them and their number among frame generation's calls.";

/// The switches that change the frame rate, named in each recording's head
/// with the value they were given at launch (not given: the code's default).
const SWITCHES: [&str; 160] = [
    "MUD_NO_AUTO_CENTER",
    "MUD_MAP_MOUSE",
    "MUD_MOUSE_RAW",
    "MUD_KBM_TAPS",
    "MUD_FINALS",
    "MUD_STREAMED_FINAL",
    "MUD_DSTORAGE_STORE",
    "MUD_WATCHDOG_FEED",
    "MUD_PIPELINE_NO_DROP",
    "MUD_PIPELINE_MAKE_HERE",
    "MUD_PIPELINE_BLOBS",
    "MUD_FG_SKIP_PREPARE",
    "MUD_FG_OWN_PACER",
    "MUD_FIRST_PERSON", "MUD_ALT_ENTER",
    "MUD_RAIN_FOG_FIX",
    "MUD_XMA_CARRY",
    "MUD_DARK_TITLE",
    "MUD_LETTERBOX_WINDOW",
    "MUD_HEAP_FEED",
    "MUD_HEAP_FEED_CHECK",
    "MUD_WC_NO_BACK",
    "MUD_LAZY_COMPARE_MB",
    "MUD_NONCOHERENT_NO_BACK",
    "MUD_WC_DEMAND",
    "MUD_ALIAS_RESERVE",
    "MUD_RECORD_THREADS",
    "MUD_SHARPEN",
    "MUD_LIVE_UPSCALER",
    "MUD_EXPOSURE",
    "MUD_BORDERLESS",
    "MUD_FRAME_INTERVAL_MS",
    "MUD_FSR_4K",
    "MUD_OUTPUT",
    "MUD_FSR_FRAMEGEN",
    "MUD_FSR_VERSION",
    "MUD_TITLE_QUALITY",
    "MUD_BVH_BUILDER",
    "MUD_FAULT_NOTES_LATE",
    "MUD_FAULTS_RENEW",
    "MUD_MEMORY_SWEEP",
    "MUD_FAULTS_QUIET",
    "MUD_REFLECT_SSR_ONLY",
    "MUD_RT_WALK_OFF",
    "MUD_FIT",
    "MUD_REC_AUTO",
    "MUD_WINDOWS_ROOM_PERCENT",
    "MUD_PARTLY_LOOK_FRAMES",
    "MUD_MESH_REAL_COUNTS",
    "MUD_MESH_SPLIT",
    "MUD_LEGACY_MUL",
    "MUD_PRECISE_BARRIERS",
    "MUD_TARGET_BARRIERS",
    "MUD_JOIN_BARRIERS",
    "MUD_JOIN_BARRIERS_MORE",
    "MUD_JOIN_CLAMP_BARRIERS",
    "MUD_INDIRECT_BATCH",
    "MUD_INDIRECT_BATCH_WIDE",
    "MUD_INDIRECT_WINDOW",
    "MUD_CLAMP_SCAN",
    "MUD_AMBIENT",
    "MUD_OUR_LIGHT",
    "MUD_OUR_LIGHT_EVERY",
    "MUD_CARD_AWAKE",
    "MUD_CARD_RESULTS_HALVES",
    "MUD_CARD_BUFFERS",
    "MUD_CARD_ALL",
    "MUD_CARD_STEPS",
    "MUD_CARD_SPANS",
    "MUD_PICKED_WRITES",
    "MUD_RELAY",
    "MUD_RELAY_COPY",
    "MUD_UP_QUEUE",
    "MUD_SEND_STAGE",
    "MUD_SEND_BAR",
    "MUD_DATA_LAND_US",
    "MUD_STANDIN_LAND_US",
    "MUD_COMPUTE_QUEUE",
    "MUD_UPLOAD_AHEAD",
    "MUD_THIN",
    "MUD_THIN_THREADS",
    "MUD_WIDE_THREADS",
    "MUD_JOIN_PARTS",
    "MUD_JOIN_LISTS",
    "MUD_JOIN_SEND",
    "MUD_LATE_WAIT_LISTS",
    "MUD_SUBMIT_FRAMES",
    "MUD_SUBMIT_PREP",
    "MUD_FILL_TITLE",
    "MUD_TEXTURE_NO_WAIT",
    "MUD_TEXTURE_FILL_WAIT",
    "MUD_KEEP_MOVED_CHECKED",
    "MUD_KEEP_SIZED_CHECKED",
    "MUD_SWEEP_BEHIND",
    "MUD_SHADER_COSTS",
    "MUD_SYNC_IN_JOB",
    "MUD_DEPTH_READ_BOTH",
    "MUD_BATCH_PAST_WAITS",
    "MUD_STRIDES_ON_CARD",
    "MUD_CLAMP_TABLES_ON_CARD",
    "MUD_SKIP_EMPTY_LISTS",
    "MUD_PRELUDE_FOLD",
    "MUD_JOIN_BORROW",
    "MUD_CARD_REFRESH",
    "MUD_READ_BACK_WORK",
    "MUD_READS_WATCH",
    "MUD_LEAVE_OUT",
    "MUD_LEGACY_RANGES",
    "MUD_LEGACY_PROOFS",
    "MUD_MESH_QUAD_OPS",
    "MUD_LDS_FRONT",
    "MUD_RDNA_FLOAT",
    "MUD_UNORDERED_NOW_KB",
    "MUD_BC7_ROTATION_ANY_MODE",
    "MUD_LDS_BOUNDS",
    "MUD_MESH_LDS_WHOLE",
    "MUD_MESH_COUNTS_SHARED",
    "MUD_MESH_COUNTS_AT_END",
    "MUD_LDS_FIRST_INIT",
    "MUD_THIN_BAKE",
    "MUD_BAKE_MORE",
    "MUD_TRACK_GUARDS",
    "MUD_GROUP_FENCE",
    "MUD_FRAMEGEN_VIEW",
    "MUD_FRAMEGEN_TIMES",
    "MUD_FRAMEGEN_VECTORS",
    "MUD_FRAMEGEN_DEPTH",
    "MUD_FRAMEGEN_SAME_MOTION",
    "MUD_FRAMEGEN_EDGE_LIGHT",
    "MUD_FRAMEGEN_PICTURE",
    "MUD_FRAMEGEN_EDGE_MOTION",
    "MUD_REC_PICTURES",
    "MUD_REC_PICTURES_BETWEEN",
    "MUD_REC_PICTURES_EVERY",
    "MUD_REC_PICTURES_GB",
    "MUD_REC_PICTURES_EXPOSURE",
    "MUD_PAGER",
    "MUD_PAGER_CARD_CACHE",
    "MUD_TEXTURE_READBACK",
    "MUD_RT_HOST",
    "MUD_RT_LIFT",
    "MUD_RT_REPLACE_DIR",
    "MUD_READBACK_EVENTS",
    "MUD_TABLE_FILL",
    "MUD_FILL_CLOSE",
    "MUD_FILL_CLOSE_CHECK",
    "MUD_GAP_PROBE",
    "MUD_FRAMEGEN_HUD_FIRST",
    "MUD_INDIRECT_CLAMP",
    "MUD_HEAP_FIRST_LANE",
    "MUD_HEAP_FIRST_LANE_PIXEL",
    "MUD_HEAP_NONUNIFORM",
    "MUD_AMD_GEN_BY_ID",
    "MUD_AMD_LEAVE_OUT",
    "MUD_PRELOAD_ALL",
    "MUD_FIT_CARD_AMOUNTS",
    "MUD_FIT_RAM",
    "MUD_CARD_BUFFERS_MID_KB",
    "MUD_PORT_CONSTANTS",
    "MUD_HDR",
];

/// The head's lines on what the run uses: the frame cap (whether our frame
/// clock's interval was given at launch, whether it is on now, and it), the
/// picture, whether frame generation and the card's measuring are on; the
/// `switches` given at launch, and those not (at the code's default).
fn run_lines(
    (given_at_launch, cap_on, cap_ms): (bool, bool, f32),
    upscaler: Option<String>,
    generating: bool,
    measuring: bool,
    switches: &[(&str, Option<String>)],
) -> Vec<String> {
    let launch = if given_at_launch {
        "given at launch, the menu can change it"
    } else {
        "not given at launch: the game's own limiter keeps its rate, the menu can only slow it"
    };
    let cap = if !cap_on {
        format!("off in the menu ({launch})")
    } else if cap_ms <= 0.0 {
        format!("no wait ({launch})")
    } else {
        format!("{cap_ms:.3} ms = {:.1} fps ({launch})", 1e3 / cap_ms)
    };
    let given: Vec<String> =
        switches.iter().filter_map(|(name, value)| value.as_ref().map(|v| format!("{name}={}", v.trim()))).collect();
    let not: Vec<&str> = switches.iter().filter(|(_, value)| value.is_none()).map(|(name, _)| *name).collect();
    vec![
        format!(
            "Run: frame cap {cap} · upscaler {} · frame generation {} · measuring the card {}",
            upscaler.unwrap_or_else(|| "native".to_owned()),
            if generating { "on" } else { "off" },
            if measuring { "on" } else { "off" }
        ),
        format!("Switches given at launch: {}", if given.is_empty() { "none".to_owned() } else { given.join(" · ") }),
        format!("Not given (the code's default): {}", if not.is_empty() { "none".to_owned() } else { not.join(", ") }),
    ]
}

/// The head's line on the card's memory the CPU writes directly
/// (`crate::host::Host::gpu_upload_supported`), which the F1 switch
/// "Lookup table in the card's memory" needs: there or not (not known: no
/// host yet).
fn card_memory_line(supported: Option<bool>) -> String {
    match supported {
        Some(true) => "The card's memory the CPU writes directly (resizable BAR): there; the lookup table's twin is made".to_owned(),
        Some(false) => "The card's memory the CPU writes directly (resizable BAR): not there; the switch Lookup table in the card's memory does nothing".to_owned(),
        None => "The card's memory the CPU writes directly: not known yet".to_owned(),
    }
}

/// Every setting the menu shows: its label and value.
fn settings_now() -> Vec<(&'static str, String)> {
    crate::live::entries().iter().map(|e| (e.label, value_text(e))).collect()
}

fn value_text(e: &crate::live::Entry) -> String {
    match &e.kind {
        crate::live::Kind::Bool(b) => if b.get() { "on" } else { "off" }.to_owned(),
        crate::live::Kind::Number { value, decimals, unit, .. } => {
            format!("{:.*}{}{unit}", *decimals, value.get(), if unit.is_empty() { "" } else { " " })
        }
    }
}

/// The second's line: its frame rate and mean frame over all its frames,
/// the rest the last sample's (a quarter second).
pub(crate) fn second_line(s: &Stats, second: Second, (waits, mean, _): (usize, f32, f32), behind: usize) -> String {
    let (fps, ms) = second.rate(s);
    let mut parts = Vec::new();
    parts.push(match s.generation {
        Some(g) if g.share > 0.0 => {
            // (The frames counted are the game's own; the swap chain's
            // presented for each of them over its last second.)
            let per = if g.real_fps > 0.0 { g.presented_fps / g.real_fps } else { 1.0 + g.share };
            format!("{:.1} fps ({fps:.1} real)", fps * per)
        }
        _ => format!("{fps:.1} fps"),
    });
    parts.push(format!("{ms:.1} ms, longest {:.0}, 1% low {:.0} fps over 10 s", second.worst, s.low1_fps));
    parts.push(format!("card {:.0}% {:.1} ms", s.card_busy, s.card_ms));
    if let Some(c) = s.shader_costs.as_ref().filter(|_| s.shader_costs_on) {
        let [draw, mesh, compute] = c.kinds_ms;
        parts.push(format!("game {:.1} ms (draws {draw:.1}, mesh {mesh:.1}, compute {compute:.1})", c.total_ms));
    }
    let slowest = s.translator_detail.as_ref().map_or(String::new(), |d| format!(", slowest list {:.1} ms", d.slowest.0));
    parts.push(format!("submit {:.1} ms{slowest}", s.submit_ms));
    parts.push(format!("draws {}, skipped {}", s.draws, s.dropped));
    if s.pipelines_making > 0 {
        parts.push(format!("shaders making {}", s.pipelines_making));
    }
    if s.texture_queue[1] > 0 {
        parts.push(format!("textures due {}", s.texture_queue[1]));
    }
    if waits > 0 || behind > 0 {
        parts.push(format!("sweep waits {waits} ({mean:.0} ms), {behind} without"));
    }
    if let Some((used, budget)) = s.vram_local {
        parts.push(format!(
            "VRAM {:.1}/{:.1} GiB (render targets {:.2})",
            super::ui::gib(used),
            super::ui::gib(budget),
            super::ui::gib(s.vram_parts[0])
        ));
    }
    if s.vram_rt_structures > 0 {
        parts.push(format!("ray tracing structures {} MB", s.vram_rt_structures >> 20));
    }
    let [windows, by_address, most, mapped] = s.vram_windows;
    let refused = s.vram_windows_refused;
    if windows + by_address + mapped > 0 || refused.iter().any(|&n| n > 0) {
        parts.push(format!(
            "windows on the card {:.2} GiB through the bus, {:.2} as copies, by address {:.2} (of {:.1})",
            super::ui::gib(mapped),
            super::ui::gib(windows),
            super::ui::gib(by_address),
            super::ui::gib(most)
        ));
        parts.push(windows_refused_part(refused));
    }
    parts.push(format!("RAM {:.1}/{:.0} GiB", super::ui::gib(s.ram_used), super::ui::gib(s.ram_total)));
    parts.push(format!("CPU {:.0}%", s.cpu_pct));
    parts.join(" | ")
}

/// The second's part on windows left in the PC's memory since the start
/// (`crate::shadow::windows_refused`): in all, then at the fifth of the
/// budget kept free, at the most, and for other reasons.
fn windows_refused_part([line_n, line_b, most_n, most_b, other_n, other_b]: [u64; 6]) -> String {
    format!(
        "windows refused for room: {}, {:.2} GiB, left in system memory ({} at the room line {:.2} GiB, {} at the limit {:.2} GiB, {} other {:.2} GiB)",
        line_n + most_n + other_n,
        super::ui::gib(line_b + most_b + other_b),
        line_n,
        super::ui::gib(line_b),
        most_n,
        super::ui::gib(most_b),
        other_n,
        super::ui::gib(other_b)
    )
}

/// A frame's line: its number and time (ms), its costs, its present, what
/// changed while it was made, and whether it was a hitch.
fn frame_line(n: u64, ms: f32, cost: &FrameCost, present: Option<&PresentTimes>, changed: &Snap, hitch: bool) -> String {
    let skipped = if cost.skipped > 0 { format!(", {} skipped", cost.skipped) } else { String::new() };
    let mut shown = Vec::new();
    if let Some(p) = present {
        if let Some(gap) = p.gap_ms {
            shown.push(format!("game's present +{gap:.1} ms"));
        }
        if let Some(line) = p.line_ms {
            shown.push(format!("shown {line:.1} ms after"));
        }
        shown.push(format!("Present {:.1} ms", p.present_ms));
    }
    shown.push(format!("game held {:.1} ms", cost.held_ms));
    let preparing = phases_text(&cost.phases_ms).map_or(String::new(), |p| format!(" | {p}"));
    let costs = format!(
        "frame {n} {ms:.1} ms | card {:.1} ms · submit {:.1} ms · draws {}{skipped} | {} | {} | {}{preparing}",
        cost.card_ms,
        cost.submit_ms,
        cost.draws,
        shown.join(" · "),
        line_text(&cost.line_ms),
        waits_text(&cost.waits_ms, &cost.reads_ms)
    );
    let mut parts = Vec::new();
    if changed.made > 0 {
        let compiled = if changed.compiled > 0 {
            format!(", {} compiled ({:.1} ms)", changed.compiled, changed.compile_us as f64 / 1e3)
        } else {
            String::new()
        };
        parts.push(format!("{} shaders made{compiled}", changed.made));
    }
    if changed.uploads > 0 {
        parts.push(format!(
            "{} textures uploaded ({:.1} MB)",
            changed.uploads,
            changed.upload_bytes as f64 / (1u64 << 20) as f64
        ));
    }
    parts.extend(skips_text(&changed.skips));
    parts.extend(fills_text(&changed.fills));
    parts.extend(held_text(&changed.held));
    parts.extend(storage_text(&changed.storage));
    parts.extend(blanked_text(&changed.blanked));
    if changed.data_landed[0] > 0 {
        parts.push(format!(
            "waited longer for textures {} times ({:.1} ms)",
            changed.data_landed[0],
            changed.data_landed[1] as f64 / 1e3
        ));
    }
    if changed.sweep_waits > 0 {
        parts.push(format!("memory sweep's full wait {:.1} ms", changed.sweep_us as f64 / 1e3));
    }
    if let Some(sweep) = sweep_text(&cost.sweep_ms, cost.sweeps) {
        parts.push(sweep);
    }
    if hitch {
        parts.push("HITCH".to_owned());
    }
    if parts.is_empty() { costs } else { format!("{costs} | {}", parts.join(" · ")) }
}

/// The card-cost panel's costliest programs, as a line (every window of the
/// card's costs, two seconds, while it is measured): per frame, each program's ms and how many of its
/// commands ran, with its kind; then the mesh programs split over host
/// groups, and the commands not timed (past a list's pairs) and the pairs
/// not written, when there are any.
fn programs_line(c: &crate::host::costs::Shown) -> String {
    let top: Vec<String> =
        c.top.iter().map(|(name, kind, ms, n)| format!("{name} [{}] {ms:.2} ms ({n:.0})", kind.short())).collect();
    let mut text = format!("PROGRAMS per frame over {} frames: {}", c.frames, top.join(" · "));
    if c.split_ms > 0.0 {
        text += &format!(" | split mesh programs {:.2} ms ({:.0})", c.split_ms, c.split_commands);
    }
    if c.untimed > 0.0 || c.unwritten > 0.0 {
        text += &format!(" | not timed {:.0} commands, pairs not written {:.0}", c.untimed, c.unwritten);
    }
    text
}

/// The costliest programs counted so far ([`MIX_TOP`] at most) by what
/// their console code is made of (`crate::host::mix`); `None` before any is
/// counted (the first window asks, later ones show).
fn mix_line(c: &crate::host::costs::Shown) -> Option<String> {
    let parts: Vec<String> = c
        .top
        .iter()
        .take(MIX_TOP)
        .enumerate()
        .filter_map(|(at, (name, ..))| {
            let (version, named) = pipeline_of(c, at, name);
            crate::host::mix::of(name, version).map(|m| format!("{named}: {}", crate::host::mix::text(&m)))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "MIX of the costliest programs (their console instructions by class, a count of the whole program, all stages): {}",
            parts.join(" · ")
        )
    })
}

/// Which of the pipelines summed under the costliest program `at` (`name`)
/// the MIX and DXIL lines count, the one that took the most time
/// (`crate::host::costs::Detail::top_versions`); and the name to write,
/// with how many there were and its share of the time where more than one.
fn pipeline_of(c: &crate::host::costs::Shown, at: usize, name: &str) -> (u64, String) {
    match c.detail.top_versions.get(at) {
        Some(&(version, n, share)) if n > 1 => {
            (version, format!("{name} (the costliest of its {n} pipelines, {:.0}% of its time)", share * 100.0))
        }
        Some(&(version, ..)) => (version, name.to_owned()),
        None => (0, name.to_owned()),
    }
}

/// How many of the costliest programs the MIX line counts.
const MIX_TOP: usize = 12;

/// How the game's commands started over a window of the card's costs
/// (`crate::host::costs::STARTS`), per frame: how many and their ms, what
/// those not started warm took above their programs' warm means, then per
/// costliest program; `None` before any was timed.
fn cold_line(c: &crate::host::costs::Shown) -> Option<String> {
    let d = &c.detail;
    if d.starts.iter().all(|s| s.0 == 0.0) {
        return None;
    }
    let parts = |starts: &[(f64, f64); crate::host::costs::STARTS.len()]| -> String {
        crate::host::costs::STARTS
            .iter()
            .zip(starts)
            .filter(|(_, (n, _))| *n > 0.0)
            .map(|(what, (n, ms))| format!("{what} {n:.0} ({ms:.2} ms)"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let programs: Vec<String> = c
        .top
        .iter()
        .zip(&d.top_starts)
        .zip(&d.top_over)
        .map(|(((name, ..), starts), over)| match over {
            Some(ms) => format!("{name}: {}; {ms:.2} ms above warm", parts(starts)),
            None => format!("{name}: {}", parts(starts)),
        })
        .collect();
    // (Measurement 1d: what the barriers before the cold starts were.)
    let barriers: Vec<String> = crate::host::costs::BARRIER_KINDS
        .iter()
        .zip(&d.barriers)
        .filter(|(_, b)| b[0] > 0.0 || b[3] > 0.0)
        .map(|(what, [n, ms, over, gaps, gap_ms])| {
            format!("{what} {n:.0} ({ms:.2} ms, {over:.2} above warm; {gaps:.0} gaps {gap_ms:.2} ms)")
        })
        .collect();
    let barriers = if barriers.is_empty() { "none".to_string() } else { barriers.join(", ") };
    // (Plan 9b: which of our state changes came before the cold starts.)
    let states: Vec<String> = d
        .states
        .iter()
        .map(|(what, [n, ms, over, gaps, gap_ms])| format!("{what} {n:.0} ({ms:.2} ms, {over:.2} above warm; {gaps:.0} gaps {gap_ms:.2} ms)"))
        .collect();
    let states = if states.is_empty() { "none".to_string() } else { states.join(", ") };
    Some(format!(
        "COLD per frame over {} frames: the game's commands by how they started: {} | not started warm: {:.2} ms above their programs' warm means, {:.2} ms in programs with too few warm commands to compare | after the game's barriers, by what we made of them: {} | after state changes of ours, by the last of them: {} | {}",
        c.frames,
        parts(&d.starts),
        d.cold_over_ms,
        d.cold_alone_ms,
        barriers,
        states,
        programs.join(" · ")
    ))
}

/// The game's commands started cold after our global barriers, per frame
/// by the barrier's shape (what the game asked, what we waited for), the
/// costliest first (the combined GPU plan's 9a); `None` without any.
fn globals_line(c: &crate::host::costs::Shown) -> Option<String> {
    let parts: Vec<String> = c
        .detail
        .globals
        .iter()
        .map(|(name, [n, ms, over, gaps, gap_ms])| {
            format!("{name}: {n:.0} ({ms:.2} ms, {over:.2} above warm; {gaps:.0} gaps {gap_ms:.2} ms)")
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "GLOBALS per frame over {} frames: the game's commands started after our global barriers, by the barrier (sync[access] before -> after: what the game asked, and what we waited for where that is more): {}",
            c.frames,
            parts.join(" · ")
        )
    })
}

/// A command's time per costliest program over a window, in µs: a tenth
/// of its commands took up to, the middle, nine tenths, the longest.
fn spread_line(c: &crate::host::costs::Shown) -> Option<String> {
    let parts: Vec<String> = c
        .top
        .iter()
        .zip(&c.detail.top_spread)
        .map(|((name, ..), [tenth, middle, nine, most])| format!("{name} {tenth:.1} / {middle:.1} / {nine:.1} / {most:.1}"))
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "SPREAD of a command's time per program over {} frames (µs: a tenth of its commands took up to, the middle, nine tenths, the longest; in quarter octaves): {}",
            c.frames,
            parts.join(" · ")
        )
    })
}

/// What our host lists set for the game's commands over a window, per
/// frame, by family of pass (`crate::host::costs::PASS_FAMILIES`); nothing
/// for a window without any.
fn changes_line(
    set: &[[u64; crate::host::costs::CHANGE_KINDS.len()]; crate::host::costs::PASS_FAMILIES.len()],
    frames: u64,
) -> Option<String> {
    let f = frames.max(1) as f64;
    let parts: Vec<String> = crate::host::costs::PASS_FAMILIES
        .iter()
        .zip(set)
        .filter(|(_, row)| row.iter().any(|&n| n > 0))
        .map(|(family, row)| {
            let each: Vec<String> =
                crate::host::costs::CHANGE_KINDS.iter().zip(row).map(|(what, &n)| format!("{what} {:.1}", n as f64 / f)).collect();
            format!("{family}: {}", each.join(", "))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!("CHANGES per frame over {frames} frames, set by our host lists for the game's commands: {}", parts.join(" · "))
    })
}

/// What the costliest programs' commands ran (`crate::flash::work_taken`,
/// with the F1 switch Read back what indirect commands ran), per frame over
/// `frames`; nothing when none of them was read.
fn groups_line(
    c: &crate::host::costs::Shown,
    frames: u64,
    work: &std::collections::HashMap<std::sync::Arc<str>, crate::flash::WorkShown>,
) -> Option<String> {
    let parts: Vec<String> = c
        .top
        .iter()
        .filter_map(|(name, ..)| {
            let w = work.get(name)?;
            let unit = if w.vertices { "vertex instances" } else { "groups" };
            let [tenth, middle, nine, most] = w.spread;
            Some(format!(
                "{name}: indirect {:.1} (ran empty {:.1}), direct {:.1}; {unit} a command {:.1} (a tenth up to {tenth:.0}, middle {middle:.0}, nine tenths {nine:.0}, most {most:.0})",
                w.indirect, w.empty, w.direct, w.mean
            ))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!("GROUPS per frame over {frames} frames, what the costliest programs' commands ran: {}", parts.join(" · "))
    })
}

/// The costliest drawing programs' time split by their work
/// (`MUD_DRAW_STATS=1`, `crate::host::costs::fit`); `None` without it.
fn split_line(c: &crate::host::costs::Shown) -> Option<String> {
    use crate::host::costs::fit::WORK;
    let count = |x: f64| if x >= 1e6 { format!("{:.2} M", x / 1e6) } else { format!("{:.0} k", x / 1e3) };
    let parts: Vec<String> = c
        .top
        .iter()
        .zip(&c.detail.top_work)
        .filter_map(|((name, _, ms, _), w)| {
            let w = w.as_ref()?;
            let done: Vec<String> = WORK.iter().zip(w.work).map(|(what, n)| format!("{} {what}", count(n))).collect();
            let mut split = vec![format!("fixed {:.2} ({:.0} ns a command)", w.ms[0], w.ns[0])];
            split.extend(WORK.iter().enumerate().map(|(k, what)| format!("{what} {:.2} ({:.3} ns each)", w.ms[k + 1], w.ns[k + 1])));
            Some(format!("{name}: {}; of its {ms:.2} ms: {}", done.join(", "), split.join(", ")))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!("WORK SPLIT per frame over {} frames, the costliest drawing programs' time by their work (a fit): {}", c.frames, parts.join(" · "))
    })
}

/// What our translation of the costliest programs holds (`crate::host::mix::census`,
/// counted with their MIX); `None` before any is counted.
fn dxil_line(c: &crate::host::costs::Shown) -> Option<String> {
    let parts: Vec<String> = c
        .top
        .iter()
        .take(MIX_TOP)
        .enumerate()
        .filter_map(|(at, (name, ..))| {
            let (version, named) = pipeline_of(c, at, name);
            let stages = crate::host::mix::census(name, version)?;
            let text: Vec<String> = stages.iter().map(|(stage, census)| crate::host::mix::census_text(stage, census)).collect();
            (!text.is_empty()).then(|| format!("{named}: {}", text.join("; ")))
        })
        .collect();
    (!parts.is_empty()).then(|| format!("DXIL of the costliest programs (our translation, by stage): {}", parts.join(" · ")))
}

/// The title's shading-rate calls of a second (`crate::list::shading_rates_so_far`'s
/// differences), per frame: `None` if it made none.
/// The game's host lists of the second, a frame: how many were submitted,
/// how many of them were left out with nothing but settings in them (F1
/// switch Leave out empty lists), our state lists ahead of them, and with
/// the F1 switch Fold state lists the textures moved at a list's end for the
/// list after it; nothing for a second without any.
fn lists_text(listed: &[u64; 4], frames: u32) -> Option<String> {
    let [lists, left, preludes, moved] = *listed;
    if lists == 0 {
        return None;
    }
    let per = |n: u64| n as f64 / f64::from(frames.max(1));
    let moved = if moved > 0 { format!(", textures moved at a list's end for the next {:.1}", per(moved)) } else { String::new() };
    Some(format!(
        "game lists {:.1} a frame, left out with nothing in them {:.1}; our state lists ahead of them {:.1}{moved}",
        per(lists),
        per(left),
        per(preludes)
    ))
}

/// The reads through another host copy of what a flight's copy put, done on
/// the card instead of waited for (F1 switch Reads elsewhere on the card), a
/// frame: how many, their KB, and the submissions that waited for them
/// instead; nothing for a second without any.
/// The game's compute lists sent to the card's compute queue during a
/// second (`MUD_COMPUTE_QUEUE`, `crate::host::cq::sent`): the stretches and
/// their lists a frame, and (counted in the second) lists kept off it after
/// their trial, compute lists cut at a depth texture, and depth work left
/// out of one; with stage 2 the drawing queue's waits for it a frame by
/// why, and its stretches that went beside it without one; nothing in a
/// second without any.
fn compute_queue_text(counts: &[u64; 18], frames: u32) -> Option<String> {
    let [stretches, lists, kept_off, cut, left_out, ..] = *counts;
    let [within, textures, memory, met, all, fetch, beside, at_prelude, at_title, no_plan, order, at_check, steps] =
        std::array::from_fn(|i| counts[5 + i]);
    if stretches + kept_off + cut + left_out == 0 {
        return None;
    }
    let per = |x: u64| x as f64 / f64::from(frames.max(1));
    let mut text = format!("on our compute queue {:.1} stretches of the game's compute lists a frame, {:.1} lists", per(stretches), per(lists));
    if kept_off + cut + left_out > 0 {
        text.push_str(&format!(
            "; kept off it for a depth texture {kept_off}, cut at one {cut}, depth work left out {left_out}"
        ));
    }
    let waits = within + textures + memory + met + all + fetch + steps;
    if waits + beside > 0 {
        text.push_str(&format!(
            "; the drawing queue waited for it {:.1} a frame (in one submission {:.1} [at a state list {:.1}, a game list {:.1}, our compare {:.1}, other {:.1}], a texture {:.1}, our memory copies {:.1}, our card steps' reads {:.1}, a game wait met on the card {:.1}, everything {:.1} [no plan {:.1}, the game's compute queue order {:.1}, a switch {:.1}], a fetch {:.1}), went beside it {:.1}",
            per(waits),
            per(within),
            per(at_prelude),
            per(at_title),
            per(at_check),
            per(within.saturating_sub(at_prelude + at_title + at_check)),
            per(textures),
            per(memory),
            per(steps),
            per(met),
            per(all),
            per(no_plan),
            per(order),
            per(all.saturating_sub(no_plan + order)),
            per(fetch),
            per(beside)
        ));
    }
    Some(text)
}

fn moves_text(moved: &[u64; 3], frames: u32) -> Option<String> {
    let [n, bytes, waited] = *moved;
    if n == 0 && waited == 0 {
        return None;
    }
    let per = |x: u64| x as f64 / f64::from(frames.max(1));
    Some(format!(
        "reads elsewhere done on the card {:.1} a frame ({:.1} KB), waited for instead {:.1}",
        per(n),
        per(bytes) / 1024.0,
        per(waited)
    ))
}

fn shading_text(rated: &[u64; 9], frames: u32) -> Option<String> {
    const RATES: [&str; 8] = ["1x1", "1x2", "2x1", "2x2", "2x4", "4x2", "4x4", "other"];
    let calls: u64 = rated[..8].iter().sum();
    if calls == 0 {
        return None;
    }
    let f = f64::from(frames.max(1));
    let parts: Vec<String> =
        RATES.iter().zip(rated).filter(|(_, n)| **n > 0).map(|(rate, n)| format!("{rate} {:.1}", *n as f64 / f)).collect();
    Some(format!(
        "the game's shading-rate calls {:.1} a frame (not applied): {}; combiners other than pass-through {:.1}",
        calls as f64 / f,
        parts.join(", "),
        rated[8] as f64 / f
    ))
}

/// The work of ours timed on the card in a window of its costs, as a line:
/// per frame, each kind's ms and how many times, the costliest first; then
/// ours and the game's commands in all.
fn ours_line(c: &crate::host::costs::Shown) -> String {
    let ours: Vec<String> = c.ours.iter().map(|(what, ms, n)| format!("{what} {ms:.2} ms ({n:.0})")).collect();
    let all: f64 = c.ours.iter().map(|(_, ms, _)| ms).sum();
    format!(
        "OURS per frame over {} frames: {} | ours timed {all:.2} ms · the game's commands {:.2} ms",
        c.frames,
        if ours.is_empty() { "none timed".to_owned() } else { ours.join(" · ") },
        c.total_ms
    )
}

/// The card's time between timed commands in a list, per frame, by what
/// was recorded there (`crate::host::costs::GAPS`), the most first.
fn untimed_line(c: &crate::host::costs::Shown) -> String {
    let mut gaps: Vec<(&str, f64, f64)> =
        crate::host::costs::GAPS.iter().zip(c.gaps).map(|(what, (ms, n))| (*what, ms, n)).collect();
    gaps.sort_by(|a, b| b.1.total_cmp(&a.1));
    let all: f64 = gaps.iter().map(|g| g.1).sum();
    let parts: Vec<String> =
        gaps.iter().filter(|g| g.2 > 0.0).map(|(what, ms, n)| format!("{what} {ms:.2} ms ({n:.0})")).collect();
    let (lists_ms, gaps_n, lists) = c.between_lists;
    let before: Vec<String> = crate::host::costs::LIST_KINDS
        .iter()
        .zip(c.between_before)
        .filter(|(_, (_, n))| *n > 0.0)
        .map(|(what, (ms, n))| format!("before {what} {ms:.2} ms ({n:.0})"))
        .collect();
    let run: f64 = c.lists.iter().sum();
    let held: Vec<String> = crate::host::costs::LISTS_RUN
        .iter()
        .zip(c.lists)
        .filter(|(_, n)| *n > 0.0)
        .map(|(what, n)| format!("{what} {n:.1}"))
        .collect();
    format!(
        "BETWEEN per frame over {} frames: the card's time between timed commands {all:.2} ms, after: {} | between lists {lists_ms:.2} ms over {gaps_n:.0} gaps ({lists:.0} lists){}{}",
        c.frames,
        if parts.is_empty() { "none".to_owned() } else { parts.join(" · ") },
        if before.is_empty() { String::new() } else { format!(": {}", before.join(" · ")) },
        if run > 0.0 {
            format!(" | host lists of the game's run {run:.1}: {} · behind a wait for a memory value {:.1}", held.join(" · "), c.behind_waits)
        } else {
            String::new()
        }
    )
}

/// Our state changes of the title's textures over a window, per frame, by
/// the kinds they go from and to (`crate::host::costs::state_kind`), the
/// most first; nothing for a window without any.
fn states_line(changed: &[Vec<u64>], frames: u64) -> Option<String> {
    let names = crate::host::costs::STATE_KINDS;
    let mut pairs: Vec<(u64, usize, usize)> = changed
        .iter()
        .enumerate()
        .flat_map(|(from, row)| row.iter().enumerate().map(move |(to, &n)| (n, from, to)))
        .filter(|p| p.0 > 0)
        .collect();
    if pairs.is_empty() {
        return None;
    }
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| (a.1, a.2).cmp(&(b.1, b.2))));
    let f = frames.max(1) as f64;
    let all: u64 = pairs.iter().map(|p| p.0).sum();
    let parts: Vec<String> =
        pairs.iter().take(8).map(|&(n, from, to)| format!("{} → {} {:.1}", names[from], names[to], n as f64 / f)).collect();
    Some(format!("STATES per frame over {frames} frames: our state changes {:.1}: {}", all as f64 / f, parts.join(" · ")))
}

/// A hitch's line: which frame, how long, and what the runtime did around it.
fn hitch_line(n: u64, ms: f32, typical: f32, changed: &Snap, s: &Stats) -> String {
    let mut around = Vec::new();
    if changed.made > 0 {
        let compiled = if changed.compiled > 0 {
            format!(", {} compiled ({:.0} ms)", changed.compiled, changed.compile_us as f64 / 1e3)
        } else {
            String::new()
        };
        around.push(format!("{} shaders made{compiled}", changed.made));
    }
    if s.pipelines_making > 0 {
        around.push(format!("{} still being made", s.pipelines_making));
    }
    let skipped = s.texture_arrival.skipped[1];
    if skipped >= 0.5 {
        around.push(format!("{skipped:.0} draws a frame skipped waiting for shaders"));
    } else if s.dropped > 0 {
        around.push(format!("{} draws a frame skipped", s.dropped));
    }
    if changed.uploads > 0 {
        around.push(format!(
            "{} textures uploaded ({:.1} MB)",
            changed.uploads,
            changed.upload_bytes as f64 / (1u64 << 20) as f64
        ));
    }
    if changed.sweep_waits > 0 {
        around.push(format!("memory sweep's full wait {:.1} ms", changed.sweep_us as f64 / 1e3));
    }
    if let Some(d) = s.translator_detail.as_ref() {
        around.push(format!("slowest list {:.1} ms ({} calls, {:.1} ms waiting for locks)", d.slowest.0, d.slowest.1, d.slowest.3));
    }
    if let Some(t) = s.translators.as_ref()
        && t.latest_ms >= 4.0
    {
        around.push(format!("worst late list {:.1} ms", t.latest_ms));
    }
    around.push(format!("card {:.1} ms a frame, submit {:.1} ms", s.card_ms, s.submit_ms));
    format!("HITCH frame {n} {ms:.1} ms (typical {typical:.1}) | around it: {}", around.join(" · "))
}

/// The summary at the end.
/// The frame time of 35 fps and of 40 fps, the targets (ms).
const TARGET_35: f32 = 1e3 / 35.0;
const TARGET_40: f32 = 25.0;

/// The share of `frames` (%) slower than `ms`.
fn share_over(frames: &[f32], ms: f32) -> f64 {
    if frames.is_empty() {
        return 0.0;
    }
    frames.iter().filter(|&&f| f > ms).count() as f64 * 100.0 / frames.len() as f64
}

/// The rate (fps) the slowest hundredth of `frames` is at.
fn low1(frames: &[f32]) -> f64 {
    let mut sorted = frames.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted.get(((sorted.len() as f64 * 0.99) as usize).min(sorted.len().saturating_sub(1))).map_or(0.0, |&ms| 1e3 / f64::from(ms).max(1e-3))
}

/// The frames that carried the work of two (a present late, the next one
/// right behind it): draws at least 1.6 times the median of the ten
/// before, and the next frame's under 0.6 times it.
fn doubled(draws: &[u32]) -> usize {
    (10..draws.len().saturating_sub(1))
        .filter(|&i| {
            let mut before = draws[i - 10..i].to_vec();
            before.sort_unstable();
            let base = f64::from(before[5]);
            base > 1000.0 && f64::from(draws[i]) >= 1.6 * base && f64::from(draws[i + 1]) < 0.6 * base
        })
        .count()
}

/// `(marks_at, names)`: the frames at each mark, and the parts' names
/// (empty: none).
fn summary(
    frames: &[f32],
    draws: &[u32],
    (marks_at, names): (&[usize], &[String]),
    seconds: f64,
    hitches: u64,
    marks: u64,
    sums: &Sums,
) -> Vec<String> {
    let minutes = seconds / 60.0;
    let mut lines = vec![format!(
        "== Summary: {:02}:{:02} recorded · {} frames shown",
        (seconds as u64) / 60,
        (seconds as u64) % 60,
        frames.len()
    )];
    if !frames.is_empty() {
        let mut sorted = frames.to_vec();
        sorted.sort_by(f32::total_cmp);
        // (The frame below which that share of them is: the 1% low is the
        // rate of the slowest hundredth.)
        let at = |q: f64| sorted[((sorted.len() as f64 * q) as usize).min(sorted.len() - 1)];
        let mean = frames.iter().map(|&f| f64::from(f)).sum::<f64>() / frames.len() as f64;
        let over = |ms: f32| frames.iter().filter(|&&f| f > ms).count() as f64 * 100.0 / frames.len() as f64;
        lines.push(format!(
            "Frames: mean {:.1} ms ({:.1} fps) · median {:.1} ms · 1% low {:.1} fps · 0.1% low {:.1} fps · longest {:.1} ms",
            mean,
            1e3 / mean.max(1e-3),
            at(0.5),
            1e3 / f64::from(at(0.99)).max(1e-3),
            1e3 / f64::from(at(0.999)).max(1e-3),
            sorted[sorted.len() - 1]
        ));
        lines.push(format!(
            "Shown slower than 30 fps (33.3 ms): {:.1}% of frames · slower than 20 fps (50 ms): {:.1}%",
            over(33.34),
            over(50.0)
        ));
        lines.push(format!(
            "Against the targets: slower than 35 fps (28.6 ms) {:.1}% of frames · slower than 40 fps (25.0 ms) {:.1}%",
            share_over(frames, TARGET_35),
            share_over(frames, TARGET_40)
        ));
    }
    let every = if hitches > 0 { format!(" (one every {:.1} s)", seconds / hitches as f64) } else { String::new() };
    lines.push(format!("Hitches: {hitches}{every} · marks: {marks} · {:.1} minutes", minutes));
    let twice = doubled(draws);
    let every = if twice > 0 { format!(" (one every {:.1} s)", seconds / twice as f64) } else { String::new() };
    lines.push(format!("Doubled frames (a present late, two frames' work in one): {twice}{every}"));
    if sums.lines > 0 {
        let n = sums.lines as f64;
        let game = if sums.game_lines > 0 { format!(" · game's commands {:.1} ms", sums.game_ms / sums.game_lines as f64) } else { String::new() };
        lines.push(format!(
            "Means of the second lines: card busy {:.0}% ({:.1} ms a frame) · submit {:.1} ms{game}",
            sums.card_busy / n,
            sums.card_ms / n,
            sums.submit_ms / n
        ));
    }
    lines.extend(bound_line(sums.bound));
    // The parts between the marks (F4), each on its own.
    if !marks_at.is_empty() && !frames.is_empty() {
        let mut bounds = vec![0];
        bounds.extend(marks_at.iter().map(|&at| at.min(frames.len())));
        bounds.push(frames.len());
        for (k, pair) in bounds.windows(2).enumerate() {
            let part = &frames[pair[0]..pair[1]];
            if part.is_empty() {
                continue;
            }
            let mean = part.iter().map(|&f| f64::from(f)).sum::<f64>() / part.len() as f64;
            lines.push(format!(
                "Part {}{} (frames {}-{}): mean {mean:.1} ms ({:.1} fps) · 1% low {:.1} fps · slower than 35 fps {:.1}% · slower than 40 fps {:.1}%",
                k + 1,
                names.get(k).filter(|n| !n.is_empty()).map(|n| format!(" · {n}")).unwrap_or_default(),
                pair[0] + 1,
                pair[1],
                1e3 / mean.max(1e-3),
                low1(part),
                share_over(part, TARGET_35),
                share_over(part, TARGET_40)
            ));
        }
    }
    lines
}

/// The local clock: year, month, day, hour, minute, second, millisecond.
#[cfg(windows)]
fn clock() -> [u16; 7] {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: plain data, all zeros a valid value.
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: plain data the call fills in.
    unsafe { GetLocalTime(&mut t) };
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds]
}

#[cfg(not(windows))]
fn clock() -> [u16; 7] {
    [0; 7]
}

/// "07:12:05.250".
fn clock_text(c: [u16; 7]) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", c[3], c[4], c[5], c[6])
}

/// "+01:23.4" (minutes and seconds since the start; past an hour, "+1:01:23.4").
fn since_text(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    let (h, m, s, t) = (tenths / 36_000, tenths / 600 % 60, tenths / 10 % 60, tenths % 10);
    if h > 0 { format!("+{h}:{m:02}:{s:02}.{t}") } else { format!("+{m:02}:{s:02}.{t}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stamps_read_as_clock_and_time_since_the_start() {
        assert_eq!(clock_text([2026, 12, 1, 7, 2, 5, 25]), "07:02:05.025");
        assert_eq!(since_text(0.0), "+00:00.0");
        assert_eq!(since_text(83.44), "+01:23.4");
        assert_eq!(since_text(3_683.0), "+1:01:23.0");
    }

    #[test]
    fn a_frame_says_why_draws_were_skipped_and_how_new_textures_met_a_remap() {
        let changed = Snap { skips: [200, 3, 0, 85, 0], fills: [4, 3, 1, 1_240], ..Snap::default() };
        let line = frame_line(44, 34.0, &FrameCost::default(), None, &changed, false);
        assert!(
            line.ends_with(
                "| why skipped: 200 builder off, 3 being made, 85 unbound · 4 new textures met a remap: 3 read once it held \
                 still (1.2 ms waited), 1 filled with holes"
            ),
            "{line}"
        );
        // Neither: nothing said.
        let line = frame_line(44, 34.0, &FrameCost::default(), None, &Snap::default(), false);
        assert!(!line.contains("skipped") && !line.contains("remap") && !line.contains("slots"), "{line}");
        // Slots that waited for new textures, and what they showed meanwhile.
        let changed = Snap { held: [12, 3, 1, 0, 4, 0, 0], ..Snap::default() };
        let line = frame_line(44, 34.0, &FrameCost::default(), None, &changed, false);
        assert!(
            line.ends_with("| 12 slots waited for new textures: 3 kept the same texture moved, 1 stand-in, 4 kept another size"),
            "{line}"
        );
        // Slots made gray or black.
        let changed = Snap { blanked: [0, 2, 0, 0, 1, 1, 0], ..Snap::default() };
        let line = frame_line(44, 34.0, &FrameCost::default(), None, &changed, false);
        assert!(line.ends_with("| slots blanked: 3 gray where a texture was (upload 2, kept 1), 1 black (null views)"), "{line}");
        // Of another size, told by their bytes.
        let changed = Snap { held: [5, 0, 0, 0, 1, 2, 1], ..Snap::default() };
        let line = frame_line(44, 34.0, &FrameCost::default(), None, &changed, false);
        assert!(
            line.ends_with(
                "| 5 slots waited for new textures: 1 kept another size, 2 kept the same texture resized, 1 stand-in for another size"
            ),
            "{line}"
        );
    }

    #[test]
    fn a_hitch_is_long_and_well_past_the_typical() {
        assert!(is_hitch(80.0, 41.0));
        // Long, but the typical frame is long too.
        assert!(!is_hitch(60.0, 41.0));
        // Well past the typical, but short.
        assert!(!is_hitch(40.0, 16.0));
    }

    #[test]
    fn a_hitch_says_what_happened_around_it() {
        let s = Stats { card_ms: 44.6, submit_ms: 19.2, pipelines_making: 2, ..Stats::default() };
        let changed = Snap {
            made: 14,
            compiled: 3,
            compile_us: 120_000,
            uploads: 35,
            upload_bytes: 120 << 20,
            sweep_waits: 1,
            sweep_us: 36_200,
            ..Snap::default()
        };
        assert_eq!(
            hitch_line(1234, 82.14, 41.3, &changed, &s),
            "HITCH frame 1234 82.1 ms (typical 41.3) | around it: 14 shaders made, 3 compiled (120 ms) · 2 still being made · \
             35 textures uploaded (120.0 MB) · memory sweep's full wait 36.2 ms · card 44.6 ms a frame, submit 19.2 ms"
        );
        // Nothing but the card's time when nothing else changed.
        assert_eq!(
            hitch_line(7, 70.0, 40.0, &Snap::default(), &Stats::default()),
            "HITCH frame 7 70.0 ms (typical 40.0) | around it: card 0.0 ms a frame, submit 0.0 ms"
        );
    }

    #[test]
    fn every_frame_says_its_time_and_what_happened_in_it() {
        // A quiet frame: its time, costs and present alone.
        let cost = FrameCost {
            card_ms: 30.04,
            submit_ms: 12.0,
            draws: 11_000,
            skipped: 0,
            held_ms: 0.0,
            ..FrameCost::default()
        };
        let present = PresentTimes { gap_ms: Some(33.26), line_ms: Some(2.04), present_ms: 0.36 };
        assert_eq!(
            frame_line(41, 33.36, &cost, Some(&present), &Snap::default(), false),
            "frame 41 33.4 ms | card 30.0 ms · submit 12.0 ms · draws 11000 | \
             game's present +33.3 ms · shown 2.0 ms after · Present 0.4 ms · game held 0.0 ms | line worked 0.0 ms | no waits"
        );
        // Not known: the game's hold alone.
        assert_eq!(
            frame_line(41, 33.36, &cost, None, &Snap::default(), false),
            "frame 41 33.4 ms | card 30.0 ms · submit 12.0 ms · draws 11000 | game held 0.0 ms | line worked 0.0 ms | no waits"
        );
        let changed = Snap {
            made: 2,
            compiled: 1,
            compile_us: 12_340,
            uploads: 5,
            upload_bytes: 3 << 20,
            sweep_waits: 1,
            sweep_us: 36_200,
            ..Snap::default()
        };
        // The line chose for 2 ms and stood 21.5 ms at a value in memory
        // (and 0.02 ms empty: left out), the game drained 4 ms; the
        // submitting thread waited for the lock, for the compare's results
        // and for the card (title memory read, by a fill of upload memory
        // and a texture; 0.01 ms for lists in the air: left out); its
        // preparing by part (0.02 ms of sending: left out).
        let mut waits_ms = [0.0; 11];
        (waits_ms[0], waits_ms[1], waits_ms[6], waits_ms[8]) = (1.5, 20.0, 12.0, 0.01);
        let mut phases_ms = [0.0; 22];
        (phases_ms[0], phases_ms[2], phases_ms[6], phases_ms[4], phases_ms[5]) = (3.2, 9.5, 6.24, 1.1, 0.02);
        let slow = FrameCost {
            card_ms: 41.0,
            submit_ms: 52.5,
            draws: 11_946,
            skipped: 3,
            held_ms: 12.5,
            line_ms: [0.02, 3.0, 0.0, 21.5, 0.0, 15.24, 4.0, 2.0],
            waits_ms,
            reads_ms: [0.0, 9.0, 3.0, 0.0, 0.0, 0.0],
            phases_ms,
            // A sweep: 0.4 ms on our line, its parts beside.
            sweep_ms: [0.4, 0.3, 8.1, 0.0, 2.5],
            sweeps: 1,
        };
        let late = PresentTimes { gap_ms: Some(36.0), line_ms: Some(31.5), present_ms: 0.5 };
        assert_eq!(
            frame_line(42, 88.0, &slow, Some(&late), &changed, true),
            "frame 42 88.0 ms | card 41.0 ms · submit 52.5 ms · draws 11946, 3 skipped | \
             game's present +36.0 ms · shown 31.5 ms after · Present 0.5 ms · game held 12.5 ms | \
             line worked 15.2 ms · chose and joined 2.0 ms · stood at lists being translated 3.0 ms · stood at a value in memory 21.5 ms · \
             game drained 4.0 ms | \
             waited for the submission lock 1.5 ms · waited for the card: our compare results full 20.0 ms · \
             waited for the card: title memory read 12.0 ms (read by a fill of upload memory 9.0, a texture's upload 3.0) | \
             preparing (ms): write-watch asking 3.2 · lists' steps 9.5 · of them refreshes 6.2 · copies in the card's memory 1.1 | \
             2 shaders made, 1 compiled (12.3 ms) · 5 textures uploaded (3.0 MB) · memory sweep's full wait 36.2 ms · \
             memory sweep 0.4 ms on our line, what memory pressure let go 2.5 ms, its look at the card's memory 0.3 ms, empty blocks 8.1 ms · HITCH"
        );
        // Shaders taken from the cache: no compile.
        assert_eq!(
            frame_line(43, 34.0, &cost, None, &Snap { made: 3, ..Snap::default() }, false),
            "frame 43 34.0 ms | card 30.0 ms · submit 12.0 ms · draws 11000 | game held 0.0 ms | line worked 0.0 ms | no waits | 3 shaders made"
        );
    }

    #[test]
    fn a_present_says_when_the_game_asked_and_when_it_was_shown() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        let tenths = |v: f32| (v * 10.0).round() / 10.0;
        let p = PresentTimes::of(Some(at(36)), Some(at(0)), at(68), Duration::from_micros(500));
        assert_eq!(
            (p.gap_ms.map(tenths), p.line_ms.map(tenths), tenths(p.present_ms)),
            (Some(36.0), Some(32.0), 0.5)
        );
        // The one before not known: no gap.
        assert_eq!(PresentTimes::of(Some(at(36)), None, at(38), Duration::ZERO).gap_ms, None);
        // This one not known: neither.
        let unknown = PresentTimes::of(None, Some(at(0)), at(38), Duration::ZERO);
        assert_eq!((unknown.gap_ms, unknown.line_ms), (None, None));
    }

    #[test]
    fn a_frames_costs_are_the_change_of_the_counters() {
        let before = Clocks {
            worked_us: 1_000,
            idle_us: 5_000,
            drawn: 100,
            dropped: 7,
            held_us: 2_000,
            line_us: [10, 20, 30, 40, 50, 1_000, 0, 100],
            waits_us: [500, 0, 0, 0, 0, 0, 1_000, 0, 0, 0, 0],
            reads_us: [0, 1_000, 0, 0, 0, 0],
            phases_us: [0; 22],
            sweep_us: [100, 0, 0, 0, 5, 1_000],
        };
        let after = Clocks {
            worked_us: 13_000,
            idle_us: 8_500,
            drawn: 11_100,
            dropped: 2,
            held_us: 14_500,
            line_us: [10, 3_020, 30, 21_540, 50, 16_000, 4_000, 2_100],
            waits_us: [2_000, 0, 0, 0, 0, 0, 13_000, 0, 0, 0, 0],
            reads_us: [0, 13_000, 0, 0, 0, 0],
            phases_us: {
                let mut p = [0; 22];
                p[2] = 9_500;
                p
            },
            sweep_us: [600, 300, 8_100, 0, 6, 4_500],
        };
        // The card worked the frame less its idle; the skipped counter was
        // emptied in between, so all of it came since.
        assert_eq!(
            after.cost(before, 33.5),
            FrameCost {
                card_ms: 30.0,
                submit_ms: 12.0,
                draws: 11_000,
                skipped: 2,
                held_ms: 12.5,
                line_ms: [0.0, 3.0, 0.0, 21.5, 0.0, 15.0, 4.0, 2.0],
                waits_ms: [1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 0.0, 0.0, 0.0, 0.0],
                reads_ms: [0.0, 12.0, 0.0, 0.0, 0.0, 0.0],
                phases_ms: {
                    let mut p = [0.0; 22];
                    p[2] = 9.5;
                    p
                },
                sweep_ms: [0.5, 0.3, 8.1, 0.0, 3.5],
                sweeps: 1,
            }
        );
        // Idle credited late, past the frame's length: none, not below.
        let idle = Clocks { idle_us: 60_000, ..before };
        assert_eq!(idle.cost(before, 33.5).card_ms, 0.0);
    }

    #[test]
    fn the_counters_change_since_the_sample_before() {
        let before = Snap { made: 10, uploads: 5, sweep_waits: 2, ..Snap::default() };
        let after = Snap { made: 14, uploads: 5, sweep_waits: 3, sweep_us: 9, ..Snap::default() };
        assert_eq!(after.since(before), Snap { made: 4, sweep_waits: 1, sweep_us: 9, ..Snap::default() });
        // A counter that went back (a new run's) gives 0, not a wrap.
        assert_eq!(before.since(after).made, 0);
    }

    #[test]
    fn the_second_line_reads_as_the_menu() {
        let s = Stats {
            fps: 22.4,
            frame_ms: 44.6,
            low1_fps: 13.2,
            card_busy: 100.0,
            card_ms: 44.6,
            submit_ms: 19.2,
            draws: 11_946,
            dropped: 3,
            ram_used: 21 << 30,
            ram_total: 64 << 30,
            cpu_pct: 34.0,
            ..Stats::default()
        };
        // The second's 20 frames over 1000 ms, not the sample's 22.4 fps.
        let mut second = Second::default();
        for ms in [80.0f32; 4].into_iter().chain([42.5f32; 16]) {
            second.add(ms);
        }
        assert_eq!(second.frames, 20);
        assert_eq!(
            second_line(&s, second, (0, 0.0, 0.0), 1),
            "20.0 fps | 50.0 ms, longest 80, 1% low 13 fps over 10 s | card 100% 44.6 ms | submit 19.2 ms | draws 11946, skipped 3 | \
             sweep waits 0 (0 ms), 1 without | RAM 21.0/64 GiB | CPU 34%"
        );
        // No frames counted: the sample's.
        assert!(second_line(&s, Second::default(), (0, 0.0, 0.0), 0).starts_with("22.4 fps | 44.6 ms, longest 0,"));
        // Frame generation: the game's own counted, the presented at the
        // swap chain's rate for each.
        let s = Stats {
            generation: Some(super::super::ui::Generation {
                presented_fps: 44.0,
                real_fps: 22.0,
                measured: true,
                share: 1.0,
                hudless: 1.0,
            }),
            ..s
        };
        assert!(second_line(&s, second, (0, 0.0, 0.0), 0).starts_with("40.0 fps (20.0 real) | 50.0 ms,"));
    }

    /// The III-8 rule's edges, and its summary line (2026-12-07).
    #[test]
    fn a_second_is_read_as_the_plan_says() {
        assert_eq!(super::bound(96.0, 5.0, 25.0), 0);
        assert_eq!(super::bound(70.0, 24.0, 25.0), 1);
        assert_eq!(super::bound(90.0, 24.0, 25.0), 2);
        assert_eq!(super::bound(70.0, 10.0, 25.0), 2);
        assert_eq!(super::bound(70.0, 10.0, 0.0), 2);
        assert_eq!(super::bound_line([0; 3]), None);
        assert_eq!(
            super::bound_line([3, 1, 0]).as_deref(),
            Some("Bound (the plan's III-8 reading of each second): card 75% · our submit thread 25% · neither alone 0%")
        );
    }

    #[test]
    fn the_summary_gives_the_lows_and_the_share_under_30() {
        let mut frames = vec![40.0f32; 990];
        frames.extend([100.0f32; 10]);
        let sums = Sums { lines: 2, card_busy: 200.0, card_ms: 80.0, submit_ms: 38.0, ..Sums::default() };
        // Even draws: no doubled frame. A mark after the 500th frame.
        let draws = vec![9_000u32; 1000];
        let lines = summary(&frames, &draws, (&[500], &[]), 46.0, 3, 1, &sums);
        assert_eq!(lines[0], "== Summary: 00:46 recorded · 1000 frames shown");
        assert_eq!(
            lines[1],
            "Frames: mean 40.6 ms (24.6 fps) · median 40.0 ms · 1% low 10.0 fps · 0.1% low 10.0 fps · longest 100.0 ms"
        );
        assert_eq!(lines[2], "Shown slower than 30 fps (33.3 ms): 100.0% of frames · slower than 20 fps (50 ms): 1.0%");
        assert_eq!(
            lines[3],
            "Against the targets: slower than 35 fps (28.6 ms) 100.0% of frames · slower than 40 fps (25.0 ms) 100.0%"
        );
        assert_eq!(lines[4], "Hitches: 3 (one every 15.3 s) · marks: 1 · 0.8 minutes");
        assert_eq!(lines[5], "Doubled frames (a present late, two frames' work in one): 0");
        assert_eq!(lines[6], "Means of the second lines: card busy 100% (40.0 ms a frame) · submit 19.0 ms");
        // The two parts the mark makes: all 40 ms, then the ten of 100 at
        // the end.
        assert_eq!(
            lines[7],
            "Part 1 (frames 1-500): mean 40.0 ms (25.0 fps) · 1% low 25.0 fps · slower than 35 fps 100.0% · slower than 40 fps 100.0%"
        );
        assert_eq!(
            lines[8],
            "Part 2 (frames 501-1000): mean 41.2 ms (24.3 fps) · 1% low 10.0 fps · slower than 35 fps 100.0% · slower than 40 fps 100.0%"
        );
        assert_eq!(lines.len(), 9);
        // No marks: no parts.
        assert_eq!(summary(&frames, &draws, (&[], &[]), 46.0, 3, 0, &sums).len(), 7);
        // The timed test's parts are named by its steps.
        let names = ["settings as at the start".to_owned(), "Fold state lists off -> on".to_owned()];
        let lines = summary(&frames, &draws, (&[500], &names), 46.0, 3, 1, &sums);
        assert!(lines[7].starts_with("Part 1 · settings as at the start (frames 1-500): mean 40.0 ms"));
        assert!(lines[8].starts_with("Part 2 · Fold state lists off -> on (frames 501-1000): mean 41.2 ms"));
    }

    #[test]
    fn the_costliest_programs_are_written_as_the_panel_shows_them() {
        use crate::host::costs::{Kind, Shown};
        let mut c = Shown {
            top: vec![
                ("MS_VS_TransformD + PS_DeferredTextured".into(), Kind::Mesh, 4.98, 2215.0),
                ("CS_ScreenProbes_ActivateRays".into(), Kind::Compute, 1.3, 1.0),
            ],
            frames: 48,
            ..Shown::default()
        };
        assert_eq!(
            programs_line(&c),
            "PROGRAMS per frame over 48 frames: MS_VS_TransformD + PS_DeferredTextured [mesh] 4.98 ms (2215) · \
             CS_ScreenProbes_ActivateRays [compute] 1.30 ms (1)"
        );
        (c.split_ms, c.split_commands, c.untimed, c.unwritten) = (0.42, 36.0, 120.0, 0.0);
        assert!(programs_line(&c).ends_with(" | split mesh programs 0.42 ms (36) | not timed 120 commands, pairs not written 0"));
    }

    /// The MIX and DXIL lines name the pipeline they count where a program
    /// has more than one.
    #[test]
    fn the_counted_pipeline_is_named_where_a_program_has_several() {
        use crate::host::costs::{Kind, Shown};
        let mut c = Shown { top: vec![("a".into(), Kind::Mesh, 1.0, 1.0), ("b".into(), Kind::Mesh, 1.0, 1.0)], ..Shown::default() };
        assert_eq!(pipeline_of(&c, 0, "a"), (0, "a".to_owned()));
        c.detail.top_versions = vec![(5, 3, 0.64), (8, 1, 1.0)];
        assert_eq!(pipeline_of(&c, 0, "a"), (5, "a (the costliest of its 3 pipelines, 64% of its time)".to_owned()));
        assert_eq!(pipeline_of(&c, 1, "b"), (8, "b".to_owned()));
    }

    /// A program's time split by its work is written with the work.
    #[test]
    fn the_split_by_work_is_written_per_program() {
        use crate::host::costs::{Kind, Shown, TopWork};
        let mut c = Shown { top: vec![("m".into(), Kind::Mesh, 2.0, 10.0), ("c".into(), Kind::Compute, 1.0, 1.0)], frames: 50, ..Shown::default() };
        assert_eq!(split_line(&c), None);
        c.detail.top_work = vec![
            Some(TopWork { work: [2.5e6, 4.0e5, 9.0e6], ms: [0.2, 0.3, 0.1, 1.4], ns: [20.0, 0.12, 0.25, 0.156] }),
            None,
        ];
        assert_eq!(
            split_line(&c).as_deref(),
            Some(
                "WORK SPLIT per frame over 50 frames, the costliest drawing programs' time by their work (a fit): m: \
                 2.50 M front-end lanes, 400 k primitives drawn, 9.00 M pixels shaded; of its 2.00 ms: fixed 0.20 (20 ns a command), \
                 front-end lanes 0.30 (0.120 ns each), primitives drawn 0.10 (0.250 ns each), pixels shaded 1.40 (0.156 ns each)"
            )
        );
    }

    #[test]
    fn our_work_on_the_card_is_written_by_what_it_is() {
        use crate::host::costs::Shown;
        let mut c = Shown {
            total_ms: 27.9,
            ours: vec![("card copies: changed bytes sent up", 3.25, 38.0), ("argument clamps", 1.1, 210.0)],
            frames: 55,
            ..Shown::default()
        };
        assert_eq!(
            ours_line(&c),
            "OURS per frame over 55 frames: card copies: changed bytes sent up 3.25 ms (38) · argument clamps 1.10 ms (210) | \
             ours timed 4.35 ms · the game's commands 27.90 ms"
        );
        c.ours.clear();
        assert!(ours_line(&c).starts_with("OURS per frame over 55 frames: none timed |"));
        let mut changed = vec![vec![0u64; crate::host::costs::STATE_KINDS.len()]; crate::host::costs::STATE_KINDS.len()];
        assert_eq!(states_line(&changed, 50), None);
        changed[1][8] = 6000;
        changed[8][1] = 5000;
        changed[3][4] = 100;
        assert_eq!(
            states_line(&changed, 50).as_deref(),
            Some(
                "STATES per frame over 50 frames: our state changes 222.0: render target → pixel shader read 120.0 · \
                 pixel shader read → render target 100.0 · depth write → depth read 2.0"
            )
        );
        c.gaps = [(1.25, 300.0), (0.5, 12.0), (0.0, 0.0), (2.0, 90.0), (0.25, 40.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0), (0.0, 0.0)];
        assert_eq!(
            untimed_line(&c),
            "BETWEEN per frame over 55 frames: the card's time between timed commands 4.00 ms, after: \
             the game's barriers 2.00 ms (90) · with nothing recorded 1.25 ms (300) · copies 0.50 ms (12) · state changes of ours 0.25 ms (40) | \
             between lists 0.00 ms over 0 gaps (0 lists)"
        );
        c.lists = [80.0, 40.0, 5.0, 0.0, 12.5, 0.0];
        c.behind_waits = 30.0;
        assert!(untimed_line(&c).ends_with(
            "| host lists of the game's run 137.5: with timed work 80.0 · without: with nothing recorded 40.0 · \
             without: copies 5.0 · without: the game's barriers 12.5 · behind a wait for a memory value 30.0"
        ));
    }

    #[test]
    fn the_shading_rate_calls_are_written_per_frame_by_rate() {
        assert_eq!(shading_text(&[0; 9], 50), None);
        let mut rated = [0u64; 9];
        rated[0] = 100;
        rated[3] = 50;
        rated[8] = 10;
        assert_eq!(
            shading_text(&rated, 50).as_deref(),
            Some(
                "the game's shading-rate calls 3.0 a frame (not applied): 1x1 2.0, 2x2 1.0; combiners other than pass-through 0.2"
            )
        );
    }

    #[test]
    fn the_second_says_how_many_windows_were_left_in_system_memory_and_why() {
        assert_eq!(
            windows_refused_part([0; 6]),
            "windows refused for room: 0, 0.00 GiB, left in system memory (0 at the room line 0.00 GiB, 0 at the limit 0.00 GiB, 0 other 0.00 GiB)"
        );
        assert_eq!(
            windows_refused_part([3, 3 << 29, 1, 1 << 30, 0, 0]),
            "windows refused for room: 4, 2.50 GiB, left in system memory (3 at the room line 1.50 GiB, 1 at the limit 1.00 GiB, 0 other 0.00 GiB)"
        );
    }

    #[test]
    fn the_head_says_whether_the_cards_memory_is_there_for_the_lookup_table() {
        assert!(card_memory_line(Some(true)).ends_with("there; the lookup table's twin is made"));
        assert!(card_memory_line(Some(false)).ends_with("not there; the switch Lookup table in the card's memory does nothing"));
        assert!(card_memory_line(None).ends_with("not known yet"));
    }

    #[test]
    fn a_sweep_says_its_time_on_our_line_and_its_parts() {
        assert_eq!(sweep_text(&[0.0; 5], 0), None);
        assert_eq!(sweep_text(&[0.4, 0.0, 0.0, 0.0, 0.0], 1).as_deref(), Some("memory sweep 0.4 ms on our line"));
        // Its parts finished beside, a frame later.
        assert_eq!(
            sweep_text(&[0.0, 0.3, 8.1, 2.0, 0.0], 0).as_deref(),
            Some("memory sweep's parts beside: its look at the card's memory 0.3 ms, empty blocks 8.1 ms, pipeline library 2.0 ms")
        );
        assert_eq!(
            sweep_text(&[0.2, 0.0, 0.0, 0.0, 4.7], 1).as_deref(),
            Some("memory sweep 0.2 ms on our line, what memory pressure let go 4.7 ms")
        );
    }

    #[test]
    fn a_second_says_its_clamp_passes_by_why_and_the_commit_left() {
        // 20 frames: 40 passes after new lists, 100 after stores, 60 full
        // (10 of a full table, 50 of a copy not read), 20 without the wait.
        let passes = [40, 100, 0, 0, 60, 20, 10, 50, 0, 0];
        assert_eq!(
            clamps_text(&passes, 20).as_deref(),
            Some("clamp passes 10.0 a frame after: new list 2.0, stores 5.0, full 3.0 (full: table 0.5, a copy the pass does not read 2.5, other 0.0); without the full wait 1.0")
        );
        assert_eq!(clamps_text(&[0; 10], 20), None);
        // Kept open past 30 dispatches.
        let kept = [40, 100, 0, 0, 60, 20, 10, 50, 0, 30];
        assert!(clamps_text(&kept, 20).is_some_and(|t| t.ends_with("without the full wait 1.0; a batch kept open past 1.5 dispatches")));
        assert_eq!(clamps_text(&passes, 0), None);
        assert_eq!(commit_text(Some(6 << 30), true).as_deref(), Some("commit left 6.0 GiB (valve engaged)"));
        assert_eq!(commit_text(Some(3 << 29), false).as_deref(), Some("commit left 1.5 GiB"));
        assert_eq!(queues_text(None), None);
        assert_eq!(compute_queue_text(&[0; 18], 30), None);
        assert_eq!(compute_queue_text(&[60, 90, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 30).as_deref(), Some("on our compute queue 2.0 stretches of the game's compute lists a frame, 3.0 lists"));
        assert_eq!(
            compute_queue_text(&[60, 90, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 30).as_deref(),
            Some("on our compute queue 2.0 stretches of the game's compute lists a frame, 3.0 lists; kept off it for a depth texture 1, cut at one 2, depth work left out 0")
        );
        assert_eq!(
            compute_queue_text(&[60, 90, 0, 0, 0, 30, 15, 0, 3, 6, 0, 12, 18, 3, 3, 3, 3, 3], 30).as_deref(),
            Some("on our compute queue 2.0 stretches of the game's compute lists a frame, 3.0 lists; the drawing queue waited for it 1.9 a frame (in one submission 1.0 [at a state list 0.6, a game list 0.1, our compare 0.1, other 0.2], a texture 0.5, our memory copies 0.0, our card steps' reads 0.1, a game wait met on the card 0.1, everything 0.2 [no plan 0.1, the game's compute queue order 0.1, a switch 0.0], a fetch 0.0), went beside it 0.4")
        );
        let q = crate::host::spans::ByQueue { busy: 36.0, drawing: 24.0, compute: 6.5, copy: 0.5, joined: 5.0, idle: 2.0, ours: 3.0 };
        assert_eq!(
            queues_text(Some(q)).as_deref(),
            Some(
                "card by queue 36.0 ms a frame: the game's drawing queue 24.0, its compute queue 6.5, its copy queue 0.5, parts of several joined 5.0, of it on lists of ours 3.0; idle between submissions 2.0"
            )
        );
        assert_eq!(commit_text(None, false), None);
        assert_eq!(bakes_text([0, 0]), None);
        assert_eq!(
            bakes_text([3, 2_450]).as_deref(),
            Some("bake draws in order 3 (the game waited 2.5 ms for the lists before them)")
        );
        assert_eq!(bake_more_text([0, 0, 0]), None);
        assert_eq!(bake_more_text([4, 0, 0]).as_deref(), Some("more bake shaders: 4 draws"));
        assert_eq!(
            bake_more_text([4, 2, 31_250]).as_deref(),
            Some("more bake shaders: 4 draws, 2 with a texture pass ahead (31.2 ms)")
        );
    }

    #[test]
    fn a_doubled_frame_carries_two_frames_of_draws_and_the_next_almost_none() {
        let mut draws = vec![9_000u32; 30];
        // Frame 15 carries two frames' work, frame 16 almost none.
        (draws[15], draws[16]) = (18_500, 400);
        // Frame 25 is heavy, but the next one is not light: a heavy frame,
        // not a doubled one.
        draws[25] = 18_500;
        assert_eq!(doubled(&draws), 1);
        // Too few draws to say (menus, loading).
        assert_eq!(doubled(&[500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 2_000, 10]), 0);
        assert_eq!(doubled(&[]), 0);
    }

    #[test]
    fn the_head_says_what_the_run_uses() {
        let switches = [("MUD_AMBIENT", Some("1.0".to_owned())), ("MUD_CARD_ALL", None), ("MUD_RELAY", Some(" 2 ".to_owned()))];
        let lines = run_lines((true, true, 25.0), Some("AMD FSR 3.1.6".to_owned()), false, true, &switches);
        assert_eq!(
            lines[0],
            "Run: frame cap 25.000 ms = 40.0 fps (given at launch, the menu can change it) · upscaler AMD FSR 3.1.6 · \
             frame generation off · measuring the card on"
        );
        assert_eq!(lines[1], "Switches given at launch: MUD_AMBIENT=1.0 · MUD_RELAY=2");
        assert_eq!(lines[2], "Not given (the code's default): MUD_CARD_ALL");
        // Not given at launch: the game's own limiter.
        let lines = run_lines((false, true, 33.333), None, true, false, &[]);
        assert_eq!(
            lines[0],
            "Run: frame cap 33.333 ms = 30.0 fps (not given at launch: the game's own limiter keeps its rate, the menu can only slow \
             it) · upscaler native · frame generation on · measuring the card off"
        );
        assert_eq!(lines[1], "Switches given at launch: none");
        assert_eq!(run_lines((true, false, 25.0), None, false, false, &[])[0].split(" · ").next(), Some("Run: frame cap off in the menu (given at launch, the menu can change it)"));
        assert!(run_lines((true, true, 0.0), None, false, false, &[])[0].starts_with("Run: frame cap no wait"));
    }

    #[test]
    fn the_reads_done_on_the_card_are_counted_a_frame() {
        assert_eq!(moves_text(&[0; 3], 50), None);
        assert_eq!(
            moves_text(&[25, 51_200, 5], 50).as_deref(),
            Some("reads elsewhere done on the card 0.5 a frame (1.0 KB), waited for instead 0.1")
        );
    }

    #[test]
    fn the_lists_left_out_are_counted_a_frame() {
        assert_eq!(lists_text(&[0; 4], 50), None);
        assert_eq!(
            lists_text(&[11_250, 6_900, 3_550, 0], 50).as_deref(),
            Some("game lists 225.0 a frame, left out with nothing in them 138.0; our state lists ahead of them 71.0")
        );
        assert!(lists_text(&[100, 0, 50, 25], 50).is_some_and(|t| t.ends_with("ahead of them 1.0, textures moved at a list's end for the next 0.5")));
    }
}
