//! The card's time by shader in an ordinary run, for the overlay
//! (`MUD_SHADER_COSTS=1`, or the button of the F1 menu's panel "SHADER
//! COSTS ON THE CARD"; off): two timestamps around every draw, mesh draw,
//! dispatch and indirect execution of the title's, written into the list's
//! own query heap, resolved at its close, read when it is reset (it has
//! run) and summed by program over two seconds at a time.
//!
//! A command's time is from the end of what ran before it to its own end
//! (a timestamp is written when the work before it is done), as
//! [`super::rtstamps`]' are: the card overlaps draws, so a draw that ran
//! beside the one before counts only its tail, and the sum over a frame is
//! the busy time of the title's commands without the barriers, copies and
//! passes of ours between them. Off, nothing is recorded; on, the
//! timestamps cost the card a little (about 20,000 a frame).
//!
//! Work of ours is timed the same way, apart from the title's, by what it
//! is ([`HostList::own_begin`]: in the title's lists and our own host lists;
//! [`ring_begin`]: in lists of ours that are no host list, read when their
//! submission's plan is done with).
//!
//! What step R0 of docs/render-cost-plan.md asks of the same timestamps:
//! how each of the title's commands started ([`STARTS`]: warm, right after
//! another of its commands, or cold, after something that drained the card)
//! and the spread of a command's time per program ([`Detail`]); and, counted
//! as the commands are recorded, the changes of pipeline, root signature,
//! heaps and targets by family of pass ([`note_bind`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use super::{HostList, host};
use crate::list::groups::Scopes;
use crate::pipeline::host::HostPipeline;

pub(crate) mod fit;

/// What a list recorded between two timed commands ([`HostList::note_between`]):
/// the title's barriers, its copies (and resolves) on the card, its clears;
/// state changes of ours (a texture's host copy moved for a command).
pub(crate) const BETWEEN_BARRIERS: u8 = 1;
pub(crate) const BETWEEN_COPIES: u8 = 2;
pub(crate) const BETWEEN_CLEARS: u8 = 4;
pub(crate) const BETWEEN_OURS: u8 = 8;

/// The kind of the game's barriers recorded before a timed command
/// ([`HostList::note_barrier`]; the most severe of a gap's, the last
/// highest): what our barrier paths made of them, for the commands that
/// started after the game's barriers ([`STARTS`]) and the gaps before them
/// (docs: the combined GPU plan's measurement 1d). From
/// [`BARRIER_DRAINS`] on, by [`crate::list::groups::Why::ALL`]'s order.
pub(crate) const BARRIER_KINDS: [&str; 22] = [
    "untold",
    "nothing recorded",
    "precise: UAV on textures",
    "precise: global",
    "UAV on textures",
    "transitions",
    "aliasing",
    "all shader writes (a buffer)",
    "full drain: in a compute list",
    "full drain: precise barriers off",
    "full drain: uncarried",
    "full drain: unknown",
    "full drain: split",
    "full drain: target",
    "full drain: global",
    "full drain: buffer",
    "full drain: texture",
    "full drain: twin",
    "full drain: alias",
    "full drain: unresolved",
    "full drain: no-list7",
    "full drain: invalid",
];

/// Our global barriers' shapes met while measuring: what the title asked
/// (its scopes joined, before widening) and what we recorded; a shape's
/// index + 1 is what a timed command is told by ([`HostList::note_global`];
/// 0: none). Past [`GLOBALS_MOST`] shapes, the last stands for the rest.
static GLOBALS: Mutex<Vec<(Scopes, Scopes)>> = Mutex::new(Vec::new());
const GLOBALS_MOST: usize = 255;

/// The index + 1 of a shape of global barrier ([`GLOBALS`]).
fn global_of(asked: Scopes, ours: Scopes) -> u8 {
    let mut all = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let at = match all.iter().position(|g| *g == (asked, ours)) {
        Some(at) => at,
        None if all.len() < GLOBALS_MOST => {
            all.push((asked, ours));
            all.len() - 1
        }
        None => GLOBALS_MOST - 1,
    };
    (at + 1) as u8
}

/// A shape of global barrier by name: what was asked, then what we waited
/// for where that differs (sync[access] before -> after).
pub(crate) fn global_name(index: u8) -> String {
    use crate::list::groups::{access_names, sync_names};
    let all = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((asked, ours)) = all.get(usize::from(index).wrapping_sub(1)) else {
        return "?".to_string();
    };
    let side = |sync, access| format!("{}[{}]", sync_names(sync), access_names(access));
    let both = |s: &Scopes| format!("{} -> {}", side(s.sync_before, s.access_before), side(s.sync_after, s.access_after));
    let more = if usize::from(index) == GLOBALS_MOST { " (and other shapes)" } else { "" };
    if asked == ours {
        format!("asked and waited {}{more}", both(asked))
    } else {
        format!("asked {}, waited {}{more}", both(asked), both(ours))
    }
}

/// [`BARRIER_KINDS`]' indices our barrier paths note.
pub(crate) const BARRIER_NOTHING: u8 = 1;
pub(crate) const BARRIER_PRECISE_UAV: u8 = 2;
pub(crate) const BARRIER_PRECISE_GLOBAL: u8 = 3;
pub(crate) const BARRIER_UAV: u8 = 4;
pub(crate) const BARRIER_TRANSITIONS: u8 = 5;
pub(crate) const BARRIER_ALIASING: u8 = 6;
pub(crate) const BARRIER_BUFFER: u8 = 7;
pub(crate) const BARRIER_COMPUTE_DRAIN: u8 = 8;
pub(crate) const BARRIER_OFF_DRAIN: u8 = 9;
pub(crate) const BARRIER_DRAINS: u8 = 10;

/// The kinds of gaps between timed commands, as [`gap_kind`] tells them:
/// what the card did after one command was done and before the next began;
/// then the same kinds at a list's end, from its last timed command to our
/// closing work ([`LIST_END`]).
pub(crate) const GAPS: [&str; 10] = [
    "with nothing recorded",
    "copies",
    "clears",
    "the game's barriers",
    "state changes of ours",
    "at a list's end, with nothing recorded",
    "at a list's end, after copies",
    "at a list's end, after clears",
    "at a list's end, after the game's barriers",
    "at a list's end, after state changes of ours",
];

/// [`STARTS`]' "after the game's barriers" and "after state changes of
/// ours".
const START_AFTER_BARRIERS: usize = 4;
const START_AFTER_OURS: usize = 5;

/// What the pair around our closing work in a host list is called
/// (`HostList::close`: twins brought up to date, read-backs, buffers back to
/// the common state). The time before it, after the list's last timed
/// command, is summed apart ([`GAPS`], "at a list's end"): what the title
/// recorded last, untimed, and what the gap before the list after it then
/// leaves is the change of list (docs/gpu-plan.md, A6).
pub(crate) const LIST_END: &str = "a list's end: our closing work";

/// The host lists of the game's that ran, by what they held ([`sum`]): timed
/// work (draws, dispatches, ours), or with none, what was recorded in them
/// as [`gap_kind`] tells it, as their end's pair ([`LIST_END`]) saw it.
pub(crate) const LISTS_RUN: [&str; 6] = [
    "with timed work",
    "without: with nothing recorded",
    "without: copies",
    "without: clears",
    "without: the game's barriers",
    "without: state changes of ours",
];

/// The kind of a gap ([`GAPS`]) by what was recorded in it: a copy, else a
/// clear, else a barrier of the title's, else a state change of ours.
fn gap_kind(between: u8) -> usize {
    if between & BETWEEN_COPIES != 0 {
        1
    } else if between & BETWEEN_CLEARS != 0 {
        2
    } else if between & BETWEEN_BARRIERS != 0 {
        3
    } else if between & BETWEEN_OURS != 0 {
        4
    } else {
        0
    }
}

/// How a timed command of the title's started, as [`start_of`] tells it
/// from what came before it in its list: warm (right after another of the
/// title's commands, nothing recorded between), or after what drains the
/// card first, so that the command's time holds its whole start.
pub(crate) const STARTS: [&str; 7] = [
    "warm",
    "first in a list",
    "after an argument clamp pass",
    "after other work of ours",
    "after the game's barriers",
    "after state changes of ours",
    "after copies or clears",
];

/// What the argument clamp passes are timed as (`crate::indirect`).
pub(crate) const CLAMPS: &str = "argument clamps";

/// How a command started ([`STARTS`]): by what its list recorded since the
/// pair before (`between`), else by that pair (`before`; none: the first).
fn start_of(before: Option<&Mark>, between: u8) -> usize {
    if between & (BETWEEN_COPIES | BETWEEN_CLEARS) != 0 {
        6
    } else if between & BETWEEN_BARRIERS != 0 {
        4
    } else if between & BETWEEN_OURS != 0 {
        5
    } else {
        match before.map(|m| m.ours) {
            None => 1,
            Some(Some(CLAMPS)) => 2,
            Some(Some(_)) => 3,
            Some(None) => 0,
        }
    }
}

/// The families of pass the changes of state are counted by ([`note_bind`]).
pub(crate) const PASS_FAMILIES: [&str; 5] =
    ["scene geometry (mesh draws)", "shadows", "lighting and rays", "other draws", "other dispatches"];

/// What [`note_bind`] counts per family of pass: the commands, and the
/// pipelines, root signatures, descriptor heaps and render targets set for
/// them.
pub(crate) const CHANGE_KINDS: [&str; 5] = ["commands", "pipelines", "root signatures", "descriptor heaps", "render targets"];

/// Since the start, while timing ([`on`]): [`CHANGE_KINDS`] by
/// [`PASS_FAMILIES`].
static CHANGES: [[std::sync::atomic::AtomicU64; CHANGE_KINDS.len()]; PASS_FAMILIES.len()] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; CHANGE_KINDS.len()] }; PASS_FAMILIES.len()];

/// The family of pass ([`PASS_FAMILIES`]) of a program named `name` of kind
/// `kind`: the title's lighting and ray families ([`FAMILIES`]), its
/// shadows (by name), else by kind.
fn pass_family_of(name: &str, kind: Kind) -> usize {
    if family_of(name).is_some() {
        LIGHTING
    } else if name.contains("Shadow") {
        1
    } else {
        match kind {
            Kind::Mesh => 0,
            Kind::Draw => 3,
            Kind::Compute => 4,
        }
    }
}

/// The family of the title's lighting and ray passes in [`PASS_FAMILIES`].
pub(crate) const LIGHTING: usize = 2;

/// The family of pass of `p` ([`PASS_FAMILIES`]), told once.
pub(crate) fn pass_family(p: &HostPipeline) -> usize {
    usize::from(*p.pass_family.get_or_init(|| pass_family_of(&name_of(p), Kind::of(p)) as u8))
}

/// Whether the dispatches of `p` are left out on purpose (step R1 of
/// docs/render-cost-plan.md: the hook the lighting replacement needs, and
/// a measure of what leaving a chain of the title's out saves, with the
/// picture wrong while it is out). `MUD_LEAVE_OUT=<names>`, given at
/// launch: program names as the recorder prints them, comma-separated, a
/// name ending in `*` every name that starts so. None by default.
/// Dispatches only, direct and indirect (`crate::draw`).
pub(crate) fn left_out(p: &HostPipeline) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let names = leave_out_names(&std::env::var("MUD_LEAVE_OUT").unwrap_or_default());
        if !names.is_empty() {
            tracing::info!(?names, "the title's dispatches of these programs are left out (MUD_LEAVE_OUT)");
        }
        names
    });
    if names.is_empty() {
        return false;
    }
    *p.left_out.get_or_init(|| {
        let name = name_of(p);
        let out = names.iter().any(|n| named(n, &name));
        if out {
            tracing::info!(program = &*name, "left out (MUD_LEAVE_OUT)");
        }
        out
    })
}

/// [`left_out`]'s names from the switch's value.
fn leave_out_names(value: &str) -> Vec<String> {
    value.split(',').map(str::trim).filter(|n| !n.is_empty() && *n != "*").map(str::to_owned).collect()
}

/// Whether `name` is `pattern`, or starts with it less a final `*`.
fn named(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    }
}

/// A draw or dispatch of `p` recorded (when timing, [`on`]): `changed`,
/// by [`CHANGE_KINDS`], whether it is a command of its own and what was set
/// for it.
pub(crate) fn note_bind(p: &HostPipeline, changed: [bool; CHANGE_KINDS.len()]) {
    for (n, c) in CHANGES[pass_family(p)].iter().zip(changed) {
        if c {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// [`CHANGES`] as it stands (the recording takes it every window).
pub(crate) fn changes_so_far() -> [[u64; CHANGE_KINDS.len()]; PASS_FAMILIES.len()] {
    CHANGES.each_ref().map(|row| row.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)))
}

/// A command's ticks in quarter octaves: four buckets for each place of its
/// highest bit, by the two bits after it ([`bucket`]).
pub(crate) const BUCKETS: usize = 32 * 4;

/// The bucket of `ticks` ([`BUCKETS`]).
pub(crate) fn bucket(ticks: u64) -> usize {
    if ticks == 0 {
        return 0;
    }
    let e = 63 - ticks.leading_zeros() as usize;
    let m = if e >= 2 { (ticks >> (e - 2)) & 3 } else { (ticks << (2 - e)) & 3 } as usize;
    (e * 4 + m).min(BUCKETS - 1)
}

/// The ticks a bucket stands for: its middle.
pub(crate) fn bucket_ticks(b: usize) -> f64 {
    (4.5 + (b % 4) as f64) * 2f64.powi((b / 4) as i32 - 2)
}

/// The bucket below which a share `q` of the `n` commands in `spread` fall.
pub(crate) fn quantile(spread: &[u32; BUCKETS], n: u64, q: f64) -> usize {
    let want = ((q * n as f64).ceil() as u64).max(1);
    let mut seen = 0u64;
    for (b, &c) in spread.iter().enumerate() {
        seen += u64::from(c);
        if seen >= want {
            return b;
        }
    }
    BUCKETS - 1
}

/// Warm commands a program needs for its cold ones to be set against
/// their mean ([`Detail::cold_over_ms`]).
const WARM_AT_LEAST: u64 = 8;

/// The kinds of resource state our state changes go between
/// ([`state_kind`]).
pub(crate) const STATE_KINDS: [&str; 11] = [
    "common",
    "render target",
    "unordered access",
    "depth write",
    "depth read",
    "copy destination",
    "copy source",
    "any shader read",
    "pixel shader read",
    "other shader read",
    "other",
];

/// The kind of a D3D12 resource state ([`STATE_KINDS`]).
pub(crate) fn state_kind(state: u32) -> usize {
    const RENDER_TARGET: u32 = 0x4;
    const UNORDERED: u32 = 0x8;
    const DEPTH_WRITE: u32 = 0x10;
    const DEPTH_READ: u32 = 0x20;
    const NON_PIXEL: u32 = 0x40;
    const PIXEL: u32 = 0x80;
    const COPY_DEST: u32 = 0x400 | 0x1000;
    const COPY_SOURCE: u32 = 0x800 | 0x2000;
    if state == 0 {
        0
    } else if state & RENDER_TARGET != 0 {
        1
    } else if state & UNORDERED != 0 {
        2
    } else if state & DEPTH_WRITE != 0 {
        3
    } else if state & DEPTH_READ != 0 {
        4
    } else if state & COPY_DEST != 0 {
        5
    } else if state & COPY_SOURCE != 0 {
        6
    } else if state & (NON_PIXEL | PIXEL) == NON_PIXEL | PIXEL {
        7
    } else if state & PIXEL != 0 {
        8
    } else if state & NON_PIXEL != 0 {
        9
    } else {
        10
    }
}

/// Since the start, while timing ([`on`]): our state changes of the
/// title's textures (`crate::list::ensure_state`) by the kinds they go from
/// and to ([`state_kind`]).
static STATE_CHANGES: [[std::sync::atomic::AtomicU64; STATE_KINDS.len()]; STATE_KINDS.len()] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; STATE_KINDS.len()] }; STATE_KINDS.len()];

/// A state change of ours from `before` to `after` ([`STATE_CHANGES`]).
pub(crate) fn note_state_change(before: u32, after: u32) {
    if on() {
        STATE_CHANGES[state_kind(before)][state_kind(after)].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A state change by its kinds as one number for a timed command
/// ([`Mark::state`]; 0: none): 1 + before × [`STATE_KINDS`] + after.
fn state_pair(before: u32, after: u32) -> u8 {
    (1 + state_kind(before) * STATE_KINDS.len() + state_kind(after)) as u8
}

/// A state change's name by [`state_pair`]'s number.
pub(crate) fn state_pair_name(pair: u8) -> String {
    let at = usize::from(pair).saturating_sub(1);
    let (before, after) = (at / STATE_KINDS.len(), at % STATE_KINDS.len());
    format!("{} → {}", STATE_KINDS[before.min(STATE_KINDS.len() - 1)], STATE_KINDS[after])
}

const _: () = assert!(STATE_KINDS.len() * STATE_KINDS.len() < 255);

/// [`STATE_CHANGES`] as it stands (the recording takes it every window).
pub(crate) fn state_changes_so_far() -> [[u64; STATE_KINDS.len()]; STATE_KINDS.len()] {
    STATE_CHANGES.each_ref().map(|row| row.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)))
}

/// What the ring calls our prelude ahead of a title list
/// (`HostList::prelude`): textures brought to the states the list starts
/// with, uploads and copies.
pub(crate) const PRELUDE: &str = "texture uploads and copies ahead of a list";

/// What the ring calls our in-between frames, on the list FFX's frame
/// generation hands us (`crate::interp`): on a queue of FFX's, so kept out
/// of the time between our lists.
pub(crate) const FRAMEGEN_OURS: &str = "frame generation: our in-between frames";

/// Whether a pair of ours is frame generation's, [`FRAMEGEN_OURS`] or one of
/// its passes timed on its own (`crate::interp`, `MUD_FG_PASS_TIMES`): on a
/// queue of its own, kept out of the time between our lists.
fn framegen_ours(what: &str) -> bool {
    what == FRAMEGEN_OURS || what.starts_with("frame generation pass:")
}

/// What the ring calls the card copies' changed bytes sent up ahead of a
/// submission (`card_before`, in a call of its own).
pub(crate) const SENT_UP: &str = "card copies: changed bytes sent up";

/// What the ring calls the hashing of the touched pieces of the card copies
/// (in the same list as [`SENT_UP`]).
pub(crate) const HASHED: &str = "card copies: hashed";

/// What the ring calls the compare of the card copies after a submission's
/// lists (in the submission's call).
pub(crate) const COMPARED: &str = "card copies: compared after the lists";

/// What the ring calls the compare's barrier over all of memory, timed on
/// its own ahead of [`COMPARED`] (`MUD_CARD_PROBES` bit 1, `probes`): the
/// first pair of the compare's list, so the gap before it stays the
/// compare's.
pub(crate) const COMPARE_BARRIER: &str = "card copies: the compare's barrier (probe)";

/// What the ring calls an empty list of ours just before the compare
/// (`MUD_CARD_PROBES` bit 2 or `MUD_GAP_PROBE`, `probes`): the gap before it
/// is booked before "the empty list before the compare (probe)", the gap
/// after it before the compare.
pub(crate) const EMPTY_BEFORE_COMPARE: &str = "an empty list before the compare (probe)";

/// The kinds of list a gap between lists comes before ([`between_lists`]):
/// the game's, our preludes, then our memory system's lists by what they do
/// (docs/gpu-plan.md, step 0.3), then the rest of ours (the present).
pub(crate) const LIST_KINDS: [&str; 8] = [
    "the game's lists",
    "our state lists ahead of them",
    "our changed bytes sent up",
    "our hashing",
    "our compare after the lists",
    "our other lists",
    "a list's very end (its timestamps copied out)",
    "the empty list before the compare (probe)",
];

/// What the ring's empty pair at a host list's very end is called
/// ([`HostList::costs_closed`]): the gap before it is the copy of the list's
/// timestamps (while measuring) and whatever the card does last in the
/// list; the gap after it is the change of list (docs/gpu-plan.md, A6).
pub(crate) const LIST_STAMPS_OUT: &str = "a list's end: its timestamps copied out";

/// The kind ([`LIST_KINDS`]) of a timed pair of ours from the ring, by what
/// it is.
fn list_kind_of(what: &str) -> u8 {
    match what {
        PRELUDE => 1,
        SENT_UP => 2,
        HASHED => 3,
        COMPARED | COMPARE_BARRIER => 4,
        LIST_STAMPS_OUT => 6,
        EMPTY_BEFORE_COMPARE => 7,
        _ => 5,
    }
}

/// Pairs of timestamps per list; commands past them are not timed (the
/// title's longest lists hold some 2,200 draws, and our work in them is
/// timed too).
const PAIRS: u32 = 4096;

/// How long the sums gather before the overlay is shown them.
const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// How many programs the overlay is shown.
const TOP: usize = 24;

/// Whether the commands are timed now.
pub(crate) fn on() -> bool {
    crate::live::SHADER_COSTS.get()
}

/// What a timed command runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Kind {
    /// A draw with vertex input.
    #[default]
    Draw,
    /// A mesh draw.
    Mesh,
    /// A compute dispatch.
    Compute,
}

impl Kind {
    fn of(p: &HostPipeline) -> Kind {
        if p.compute {
            Kind::Compute
        } else if p.mesh {
            Kind::Mesh
        } else {
            Kind::Draw
        }
    }

    pub(crate) fn short(self) -> &'static str {
        match self {
            Kind::Draw => "draw",
            Kind::Mesh => "mesh",
            Kind::Compute => "compute",
        }
    }
}

/// A list's timestamps, made when it first times a command.
struct Made {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// With [`stats_on`]: a pipeline statistics query a pair for the first
    /// [`STAT_PAIRS`], and their read-back buffer.
    stats: Option<(ID3D12QueryHeap, ID3D12Resource)>,
}

/// Whether the game's commands timed also count their work
/// (`MUD_DRAW_STATS=1`, measurement only: a pipeline statistics query
/// around each, so their times split by work, [`fit`]).
pub(crate) fn stats_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_DRAW_STATS").is_some_and(|v| v == "1"))
}

/// The pairs of a list whose work is counted ([`stats_on`]).
const STAT_PAIRS: u32 = 1024;

/// The words of a `D3D12_QUERY_DATA_PIPELINE_STATISTICS1`.
const STAT_WORDS: usize = 14;

/// A command's [`fit::WORK`] from its statistics' words: vertex, mesh and
/// amplification lanes; primitives the rasterizer was given; pixel shader
/// invocations.
fn work_of(words: &[u64]) -> [u64; fit::WORK.len()] {
    [words[2] + words[11] + words[12], words[6], words[7]]
}

/// What a pair of timestamps timed: the kind of command, whether its mesh
/// program runs each console group as several host groups (its vertex work
/// that many times over), and the program; or work of ours (`ours`: what it
/// is), summed apart.
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    kind: Kind,
    split: bool,
    name: Arc<str>,
    ours: Option<&'static str>,
    /// What was recorded since the pair before it in the list
    /// ([`BETWEEN_BARRIERS`]...).
    between: u8,
    /// The kind of the game's barriers among it ([`BARRIER_KINDS`]).
    barrier: u8,
    /// The shape of our last global barrier among it ([`GLOBALS`]; 0: none).
    global: u8,
    /// Our last state change among it ([`state_pair`]; 0: none).
    state: u8,
    /// Which pipeline of those summed under `name` it is
    /// (`super::mix::version`; 0: ours).
    version: u64,
}

impl Mark {
    fn ours(what: &'static str, between: u8) -> Mark {
        Mark { kind: Kind::Compute, split: false, name: Arc::from(""), ours: Some(what), between, barrier: 0, global: 0, state: 0, version: 0 }
    }
}

/// Per host list: its timestamps and what each pair timed; and the ring's
/// pairs of its prelude (which runs right before it), read with its own.
#[derive(Default)]
pub(crate) struct Noted {
    made: OnceLock<Option<Made>>,
    marks: Mutex<Vec<Mark>>,
    /// What was recorded since the last pair ([`HostList::note_between`]).
    between: std::sync::atomic::AtomicU8,
    /// The kind of the game's barriers since the last pair
    /// ([`HostList::note_barrier`]).
    barrier: std::sync::atomic::AtomicU8,
    /// The shape of our last global barrier since the last pair
    /// ([`HostList::note_global`]).
    global: std::sync::atomic::AtomicU8,
    /// Our last state change since the last pair
    /// ([`HostList::note_state`]).
    state: std::sync::atomic::AtomicU8,
    ring: Mutex<Vec<RingStamp>>,
    /// The pair whose statistics query is open, plus 1 (0: none).
    stats_open: std::sync::atomic::AtomicU32,
    /// When the title called with the list last (the processor's clock; 0:
    /// not since taken up): [`title_submitted`], [`submission_taken`].
    called: std::sync::atomic::AtomicU64,
    /// Its last submission's origin, for the gap before it on the card
    /// ([`HostList::game_origin`]): the title's call and the line's take-up
    /// (the processor's clock; 0: not known).
    origin: [std::sync::atomic::AtomicU64; 2],
}

impl Noted {
    fn made(&self) -> Option<&Made> {
        self.made
            .get_or_init(|| {
                let host = host()?;
                let mut heap: Option<ID3D12QueryHeap> = None;
                // SAFETY: plain object creation.
                unsafe {
                    host.device
                        .CreateQueryHeap(
                            &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * PAIRS, NodeMask: 0 },
                            &mut heap,
                        )
                        .ok()?;
                }
                let back = host.read_back_buffer(u64::from(2 * PAIRS) * 8)?;
                let stats = stats_on()
                    .then(|| {
                        let mut heap: Option<ID3D12QueryHeap> = None;
                        // SAFETY: plain object creation.
                        unsafe {
                            host.device
                                .CreateQueryHeap(
                                    &D3D12_QUERY_HEAP_DESC {
                                        Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1,
                                        Count: STAT_PAIRS,
                                        NodeMask: 0,
                                    },
                                    &mut heap,
                                )
                                .ok()?;
                        }
                        Some((heap?, host.read_back_buffer(u64::from(STAT_PAIRS) * STAT_WORDS as u64 * 8)?))
                    })
                    .flatten();
                Some(Made { heap: heap?, back, stats })
            })
            .as_ref()
    }
}

/// The name a pipeline's commands are summed under: its programs' names in
/// their containers (the stage and hash of one without), and `×4` for a mesh
/// program split over host groups; made once.
pub(crate) fn name_of(p: &HostPipeline) -> Arc<str> {
    p.costs_name
        .get_or_init(|| {
            let names: Vec<String> = p
                .stages
                .iter()
                .map(|s| match s.shader.program_name() {
                    n if n == "unnamed" => format!("{} {}", s.shader.stage, s.shader.hash),
                    n => n,
                })
                // A program host ray tracing replaced (`MUD_RT_HOST=1`): its
                // replacement's time, told by the name the replacements
                // go by (`crate::rt::replace::name_of`).
                .zip(&p.stages)
                .map(|(n, s)| match &s.rt {
                    Some(plan) if plan.replaced => format!("{n} [host RT {}]", s.shader.hash),
                    _ => n,
                })
                .collect();
            let name = if names.is_empty() { p.name.clone() } else { names.join(" + ") };
            let name: Arc<str> = if p.mesh_split > 1 { format!("{name} ×{}", p.mesh_split).into() } else { name.into() };
            // (What its programs are made of, counted if the recording asks.)
            super::mix::named(&name, p.stages.iter().map(|s| &s.shader));
            name
        })
        .clone()
}

impl HostList {
    /// A timestamp ahead of a command of `p` about to be recorded (when
    /// timing, [`on`]); the place to pass to [`HostList::cost_end`] after it.
    pub(crate) fn cost_begin(&self, p: &HostPipeline) -> Option<u32> {
        if !on() {
            return None;
        }
        let made = self.costs.made()?;
        let mut marks = self.costs.marks.lock().unwrap_or_else(|e| e.into_inner());
        let at = marks.len() as u32;
        if at >= PAIRS {
            UNTIMED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        // SAFETY: an open list and our query heap.
        unsafe { self.list.EndQuery(&made.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at) };
        let between = self.costs.between.swap(0, std::sync::atomic::Ordering::Relaxed);
        let barrier = self.costs.barrier.swap(0, std::sync::atomic::Ordering::Relaxed);
        let global = self.costs.global.swap(0, std::sync::atomic::Ordering::Relaxed);
        let state = self.costs.state.swap(0, std::sync::atomic::Ordering::Relaxed);
        if let Some((stats, _)) = &made.stats
            && at < STAT_PAIRS
            && !self.compute()
        {
            // SAFETY: an open list and our query heap; ended in `cost_end`.
            unsafe { self.list.BeginQuery(stats, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at) };
            self.costs.stats_open.store(at + 1, std::sync::atomic::Ordering::Relaxed);
        }
        let version = super::mix::version(p.stages.iter().map(|s| &s.shader));
        marks.push(Mark { kind: Kind::of(p), split: p.mesh_split > 1, name: name_of(p), ours: None, between, barrier, global, state, version });
        Some(at)
    }

    /// The list is recording `what` ([`BETWEEN_BARRIERS`]...) outside any
    /// timed command: the gap before the next timed one is told by it.
    pub(crate) fn note_between(&self, what: u8) {
        if on() {
            self.costs.between.fetch_or(what, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The list's barriers were folded into a state list of ours and it is
    /// not sent (`MUD_FOLD_BARRIER_LISTS`): what was recorded since its last
    /// pair tells no gap of its own (the next use of the list starts afresh).
    pub(super) fn costs_folded(&self) {
        for flag in [&self.costs.between, &self.costs.barrier, &self.costs.global, &self.costs.state] {
            flag.store(0, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The game's barriers the list is recording came to `kind`
    /// ([`BARRIER_KINDS`]): the gap before the next timed command is told
    /// by the most severe of them.
    pub(crate) fn note_barrier(&self, kind: u8) {
        if on() {
            self.costs.barrier.fetch_max(kind, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The list recorded a global barrier for the game's: `asked` its
    /// scopes as the game gave them, `ours` what we recorded (measured
    /// with the timed command after it, [`GLOBALS`]).
    pub(crate) fn note_global(&self, asked: Scopes, ours: Scopes) {
        if on() {
            self.costs.global.store(global_of(asked, ours), std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The list recorded a state change of ours from `before` to `after`
    /// (measured with the timed command after it, [`state_pair`]).
    pub(crate) fn note_state(&self, before: u32, after: u32) {
        if on() {
            self.costs.state.store(state_pair(before, after), std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// A timestamp ahead of work of ours (`what` it is) about to be
    /// recorded in this list (when timing, [`on`]); the place to pass to
    /// [`HostList::cost_end`] after it.
    pub(crate) fn own_begin(&self, what: &'static str) -> Option<u32> {
        if !on() {
            return None;
        }
        let made = self.costs.made()?;
        let mut marks = self.costs.marks.lock().unwrap_or_else(|e| e.into_inner());
        let at = marks.len() as u32;
        if at >= PAIRS {
            UNTIMED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        // SAFETY: an open list and our query heap.
        unsafe { self.list.EndQuery(&made.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at) };
        let between = self.costs.between.swap(0, std::sync::atomic::Ordering::Relaxed);
        let barrier = self.costs.barrier.swap(0, std::sync::atomic::Ordering::Relaxed);
        let global = self.costs.global.swap(0, std::sync::atomic::Ordering::Relaxed);
        let state = self.costs.state.swap(0, std::sync::atomic::Ordering::Relaxed);
        if let Some((stats, _)) = &made.stats
            && at < STAT_PAIRS
            && !self.compute()
        {
            // (Its work is not counted: an empty query, so every one the list
            // copies out was ended.)
            // SAFETY: an open list and our query heap.
            unsafe {
                self.list.BeginQuery(stats, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at);
                self.list.EndQuery(stats, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at);
            }
        }
        marks.push(Mark { barrier, global, state, ..Mark::ours(what, between) });
        Some(at)
    }

    /// The timestamp behind the command [`HostList::cost_begin`] placed at
    /// `at`.
    pub(crate) fn cost_end(&self, at: Option<u32>) {
        let (Some(at), Some(made)) = (at, self.costs.made.get().and_then(Option::as_ref)) else {
            return;
        };
        if let Some((stats, _)) = &made.stats
            && self.costs.stats_open.swap(0, std::sync::atomic::Ordering::Relaxed) == at + 1
        {
            // SAFETY: an open list and our query heap, begun in `cost_begin`.
            unsafe { self.list.EndQuery(stats, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at) };
        }
        // SAFETY: an open list and our query heap.
        unsafe { self.list.EndQuery(&made.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at + 1) };
    }

    /// At the list's close: the stamps go to the read-back buffer.
    pub(super) fn costs_close(&self) {
        let n = self.costs.marks.lock().unwrap_or_else(|e| e.into_inner()).len() as u32;
        let Some(made) = self.costs.made.get().and_then(Option::as_ref) else {
            return;
        };
        if n == 0 {
            return;
        }
        // SAFETY: an open list, our heap and read-back buffer.
        unsafe { self.list.ResolveQueryData(&made.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2 * n, &made.back, 0) };
        if let Some((stats, back)) = &made.stats
            && !self.compute()
        {
            // SAFETY: an open list, our heap (each of these queries ended)
            // and read-back buffer.
            unsafe { self.list.ResolveQueryData(stats, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, 0, n.min(STAT_PAIRS), back, 0) };
        }
    }

    /// The ring's pair around this list's prelude ([`ring_begin`]), read
    /// when the list has run ([`HostList::costs_ran`]).
    pub(super) fn costs_prelude(&self, stamp: RingStamp) {
        self.costs.ring.lock().unwrap_or_else(|e| e.into_inner()).push(stamp);
    }

    /// At the list's close, after [`HostList::costs_close`]: an empty pair
    /// of the ring's ([`LIST_STAMPS_OUT`]), its first stamp written once the
    /// copy of the list's stamps is done.
    pub(super) fn costs_closed(&self) {
        if self.costs.marks.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            return;
        }
        if let Some(stamp) = ring_begin(&self.list, LIST_STAMPS_OUT) {
            ring_end(&self.list, &stamp);
            self.costs_prelude(stamp);
        }
    }

    /// When this list's call was made and its submission's origin, on the
    /// card's clock ([`LIST_CALLS`], [`submission_taken`]): the call, the
    /// title's call and the line's take-up (0 where not known); taken.
    fn game_origin(&self) -> Option<(u64, u64, u64)> {
        use std::sync::atomic::Ordering::Relaxed;
        let submitted = self.costs.origin[0].swap(0, Relaxed);
        let taken = self.costs.origin[1].swap(0, Relaxed);
        let (gpu, cpu, ratio) = LIST_CALLS.lock().unwrap_or_else(|e| e.into_inner()).as_mut()?.remove(&(self.list.as_raw() as usize))?;
        let card = |at: u64| if at == 0 || ratio <= 0.0 { 0 } else { on_card(at, gpu, cpu, ratio) };
        Some((gpu, card(submitted), card(taken)))
    }

    /// At the list's reset (it has run): the stamps are read and summed.
    pub(super) fn costs_ran(&self) {
        let origin = self.game_origin();
        let ring = std::mem::take(&mut *self.costs.ring.lock().unwrap_or_else(|e| e.into_inner()));
        ring_read(&ring);
        let marks = std::mem::take(&mut *self.costs.marks.lock().unwrap_or_else(|e| e.into_inner()));
        let Some(made) = self.costs.made.get().and_then(Option::as_ref) else {
            return;
        };
        if marks.is_empty() {
            return;
        }
        let n = 2 * marks.len();
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: n * 8 };
        // SAFETY: a read-back buffer the list resolved into, and that has
        // run; the words are cleared so a list reset without running again
        // reads none.
        let stamps: Vec<u64> = unsafe {
            if made.back.Map(0, Some(&range), Some(&mut data)).is_err() {
                return;
            }
            let words = std::slice::from_raw_parts_mut(data.cast::<u64>(), n);
            let read = words.to_vec();
            words.fill(0);
            made.back.Unmap(0, Some(&range));
            read
        };
        // (A compute list counts no work: its queries were not made.)
        let stats = made.stats.as_ref().filter(|_| !self.compute());
        let works: Vec<[u64; fit::WORK.len()]> = stats.map_or_else(Vec::new, |(_, back)| {
            let n = marks.len().min(STAT_PAIRS as usize) * STAT_WORDS;
            let range = D3D12_RANGE { Begin: 0, End: n * 8 };
            let mut data = std::ptr::null_mut();
            // SAFETY: a read-back buffer the list resolved into, and that has
            // run; cleared as the stamps are.
            unsafe {
                if back.Map(0, Some(&range), Some(&mut data)).is_err() {
                    return Vec::new();
                }
                let words = std::slice::from_raw_parts_mut(data.cast::<u64>(), n);
                let read = words.chunks_exact(STAT_WORDS).map(work_of).collect();
                words.fill(0);
                back.Unmap(0, Some(&range));
                read
            }
        });
        add(&marks, &stamps, &works, true, origin);
    }
}

/// Commands past [`PAIRS`] in a list, not timed, since the last window.
static UNTIMED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pairs of timestamps in the ring for lists of ours that are no host list
/// ([`ring_begin`]): taken in turn, a pair is read long before its turn
/// comes again (a submission's plan is done with within a few frames; a
/// frame takes some 150 pairs, and some 225 more for the host lists' ends,
/// [`LIST_STAMPS_OUT`]).
const RING_PAIRS: u32 = 16384;

/// The ring's timestamps and where they are read from (made when first
/// used).
struct Ring {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    next: std::sync::atomic::AtomicU32,
}

// SAFETY: D3D12 objects, free-threaded.
unsafe impl Send for Ring {}
// SAFETY: as above; the counter is atomic.
unsafe impl Sync for Ring {}

static RING: OnceLock<Option<Ring>> = OnceLock::new();

fn ring() -> Option<&'static Ring> {
    RING.get_or_init(|| {
        let host = host()?;
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: plain object creation.
        unsafe {
            host.device
                .CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * RING_PAIRS, NodeMask: 0 }, &mut heap)
                .ok()?;
        }
        let back = host.read_back_buffer(u64::from(2 * RING_PAIRS) * 8)?;
        Some(Ring { heap: heap?, back, next: std::sync::atomic::AtomicU32::new(0) })
    })
    .as_ref()
}

/// A pair of the ring's timestamps around work of ours (`what` it is) in a
/// list that is no host list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RingStamp {
    at: u32,
    what: &'static str,
}

/// A timestamp ahead of work of ours in `list` (open; when timing, [`on`]);
/// [`ring_end`] after it, and [`ring_read`] once the list has run.
pub(crate) fn ring_begin(list: &ID3D12GraphicsCommandList, what: &'static str) -> Option<RingStamp> {
    if !on() {
        return None;
    }
    let ring = ring()?;
    let at = ring.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % RING_PAIRS;
    // SAFETY: an open list and our query heap.
    unsafe { list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * at) };
    Some(RingStamp { at, what })
}

/// The timestamp behind the work [`ring_begin`] began, and both to the
/// ring's read-back buffer.
pub(crate) fn ring_end(list: &ID3D12GraphicsCommandList, stamp: &RingStamp) {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    // SAFETY: an open list, our heap and read-back buffer (always in the
    // copy destination's state), the pair's own place in it.
    unsafe {
        list.EndQuery(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * stamp.at + 1);
        list.ResolveQueryData(&ring.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * stamp.at, 2, &ring.back, u64::from(stamp.at) * 16);
    }
}

/// The processor's clock (`QueryPerformanceCounter`).
fn qpc_now() -> u64 {
    let mut now = 0i64;
    // SAFETY: writes one word.
    let _ = unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut now) };
    now.max(0) as u64
}

/// The title's call with `lists` is made now (`crate::queue`'s `execute`),
/// while the card's costs are measured: noted in each of their host lists
/// ([`Noted::called`], taken at [`submission_taken`]). (Not by the host
/// list's address: a queue that runs a submission later takes the host
/// lists out of the title's lists, `crate::list::Detached`, and they move.
/// Noted so in the walk of 2026-12-11, play-1797007200: no origin found.)
pub(crate) fn title_submitted(lists: &[crate::object::This]) {
    if !on() {
        return;
    }
    let now = qpc_now();
    crate::list::for_each_host_part(lists, |host, _| host.costs.called.store(now, std::sync::atomic::Ordering::Relaxed));
}

thread_local! {
    /// The submission this thread prepares now: when the title called with
    /// it and when this thread took it up (the processor's clock; 0: not
    /// known), for [`await_call`].
    static ORIGIN: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// The line's thread takes up the submission of `runs` now (`Host::submit`),
/// while the card's costs are measured: when the title called with its
/// first list, and now.
pub(crate) fn submission_taken(runs: &[&HostList]) {
    if !on() {
        return;
    }
    use std::sync::atomic::Ordering::Relaxed;
    let taken = qpc_now();
    let mut first: Option<u64> = None;
    for list in runs {
        let at = list.costs.called.swap(0, Relaxed);
        // (Each list's own, for the gap before it: [`HostList::game_origin`].)
        list.costs.origin[0].store(at, Relaxed);
        list.costs.origin[1].store(taken, Relaxed);
        if at != 0 {
            first = Some(first.map_or(at, |f| f.min(at)));
        }
    }
    ORIGIN.set((first.unwrap_or(0), taken));
}

/// Pairs awaiting their call ([`await_call`]) with their submission's
/// [`ORIGIN`]: the pair's place in the ring, the title's call, the take-up.
static AWAITED_ORIGIN: Mutex<Vec<(u32, u64, u64)>> = Mutex::new(Vec::new());

/// Of the pairs whose call was noted, the card's clock at the title's call
/// and at the take-up ([`called`]), by the pair's place in the ring.
static CALLED_ORIGIN: Mutex<Vec<(u32, u64, u64)>> = Mutex::new(Vec::new());

/// Pairs of ours whose list goes to the queue in a call not made yet (the
/// list that brings the card copies up to date, in its submission's call:
/// `MUD_SYNC_IN_JOB`): the list's address and the pair's place in the ring.
static AWAITED: std::sync::Mutex<Vec<(usize, u32)>> = std::sync::Mutex::new(Vec::new());

/// The card's clock when the call that took such a pair's list was made, by
/// the pair's place in the ring ([`called`]).
static CALLED: std::sync::Mutex<Vec<(u32, u64)>> = std::sync::Mutex::new(Vec::new());

/// `list` holds `stamp`'s pair and goes to the queue in a call made later:
/// when that call is made is noted ([`called`]), so the gap before the pair
/// splits into the time before the call and after it ([`call_split`]).
pub(crate) fn await_call(list: &ID3D12CommandList, stamp: &RingStamp) {
    use windows::core::Interface;
    if !on() {
        return;
    }
    let mut awaited = AWAITED.lock().unwrap_or_else(|e| e.into_inner());
    // (A pair whose call never came is let go with the ring's turn.)
    if awaited.len() >= 256 {
        awaited.remove(0);
    }
    awaited.push((list.as_raw() as usize, stamp.at));
    drop(awaited);
    // (Its submission's title call and take-up, when known.)
    let (submitted, taken) = ORIGIN.get();
    if submitted != 0 && taken != 0 {
        let mut origin = AWAITED_ORIGIN.lock().unwrap_or_else(|e| e.into_inner());
        if origin.len() >= 256 {
            origin.remove(0);
        }
        origin.push((stamp.at, submitted, taken));
    }
}

/// The calls of lists on the drawing queue, by the list's address: the
/// card's clock at the call, the processor's then, and the card's ticks per
/// tick of the processor's ([`called`]; taken when the list's stamps are
/// read, [`HostList::game_origin`]: a list runs again only after that).
static LIST_CALLS: Mutex<Option<HashMap<usize, (u64, u64, f64)>>> = Mutex::new(None);

/// The card's clock ticks per tick of the processor's (0: not known).
fn card_per_qpc(queue: &ID3D12CommandQueue) -> f64 {
    static RATIO: OnceLock<f64> = OnceLock::new();
    *RATIO.get_or_init(|| {
        let mut qpc_rate = 0i64;
        // SAFETY: a plain query into one word.
        let _ = unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut qpc_rate) };
        // SAFETY: a plain query of a live queue.
        let card_rate = unsafe { queue.GetTimestampFrequency() }.unwrap_or(0);
        if qpc_rate > 0 && card_rate > 0 { card_rate as f64 / qpc_rate as f64 } else { 0.0 }
    })
}

/// A call of `lists` is made on the drawing `queue` now: the pairs awaited
/// in them ([`await_call`]) are given the card's clock now, and each list
/// is noted with it ([`LIST_CALLS`]).
pub(crate) fn called(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
    use windows::core::Interface;
    if !on() {
        return;
    }
    let (mut gpu, mut cpu) = (0u64, 0u64);
    // SAFETY: a live queue and two words for its answer.
    if unsafe { queue.GetClockCalibration(&mut gpu, &mut cpu) }.is_err() {
        return;
    }
    let ratio = card_per_qpc(queue);
    let raws: Vec<usize> = lists.iter().flatten().map(|l| l.as_raw() as usize).collect();
    {
        let mut calls = LIST_CALLS.lock().unwrap_or_else(|e| e.into_inner());
        let map = calls.get_or_insert_with(HashMap::new);
        if map.len() > 8192 {
            map.clear();
        }
        for &raw in &raws {
            map.insert(raw, (gpu, cpu, ratio));
        }
    }
    let hit: Vec<u32> = {
        let mut awaited = AWAITED.lock().unwrap_or_else(|e| e.into_inner());
        if awaited.is_empty() {
            return;
        }
        let mut hit = Vec::new();
        awaited.retain(|&(list, at)| {
            let here = raws.contains(&list);
            if here {
                hit.push(at);
            }
            !here
        });
        hit
    };
    if hit.is_empty() {
        return;
    }
    // The title's call and the take-up on the card's clock: back from the
    // call by the processor's time between (both clocks' rates known).
    let origins: Vec<(u32, u64, u64)> = {
        let mut awaited = AWAITED_ORIGIN.lock().unwrap_or_else(|e| e.into_inner());
        let mut found = Vec::new();
        awaited.retain(|&(at, submitted, taken)| {
            let here = hit.contains(&at);
            if here {
                found.push((at, submitted, taken));
            }
            !here
        });
        found
    };
    if !origins.is_empty() && ratio > 0.0 {
        let card = |at: u64| on_card(at, gpu, cpu, ratio);
        let mut called = CALLED_ORIGIN.lock().unwrap_or_else(|e| e.into_inner());
        if called.len() >= 256 {
            called.drain(..128);
        }
        called.extend(origins.into_iter().map(|(at, submitted, taken)| (at, card(submitted), card(taken))));
    }
    let mut called = CALLED.lock().unwrap_or_else(|e| e.into_inner());
    if called.len() >= 256 {
        called.drain(..128);
    }
    called.extend(hit.into_iter().map(|at| (at, gpu)));
}

/// The processor's clock `at` on the card's, from a calibration (`gpu` and
/// `cpu` read together) and the card's ticks per tick of the processor's.
fn on_card(at: u64, gpu: u64, cpu: u64, ratio: f64) -> u64 {
    gpu.saturating_sub((cpu.saturating_sub(at) as f64 * ratio) as u64)
}

/// Of the gaps before the pairs whose call was noted (`calls`: the pair's
/// start, the card's clock at its call), the card's time before the call
/// was made and after it, and how many; then of those, the gaps whose call
/// was made before the list ahead ended (the card had it in hand the whole
/// gap: what stood between was on the queue, signals) and how many; with
/// `spans` sorted by start (their ends the latest so far as
/// [`between_lists`] has them; gaps over `most` left out as there).
fn call_split(spans: &[(u64, u64, u8)], calls: &[(u64, u64)], most: u64) -> (u64, u64, u64, u64, u64) {
    call_split_in(spans, calls, most)
}

/// Of the gaps before the pairs whose call and origin were noted
/// (`origins`: the pair's start, the card's clock at the call, at the
/// title's call of its submission and at the line's take-up of it), the
/// card's time before the call split three ways: before the title called,
/// between that and the line's take-up (the line busy with what came
/// before), and the line preparing it; with `spans` as [`call_split`]'s.
fn origin_split(spans: &[(u64, u64, u8)], origins: &[(u64, u64, u64, u64)], most: u64) -> (u64, u64, u64) {
    let mut latest = Vec::with_capacity(spans.len());
    let mut end = 0u64;
    for &(_, b, _) in spans {
        end = end.max(b);
        latest.push(end);
    }
    let (mut title, mut waited, mut preparing) = (0u64, 0u64, 0u64);
    for &(start, call, submitted, taken) in origins {
        let i = spans.partition_point(|s| s.0 < start);
        let Some(&prev) = i.checked_sub(1).and_then(|i| latest.get(i)) else { continue };
        if start <= prev || start - prev > most {
            continue;
        }
        let late = call.saturating_sub(prev).min(start - prev);
        let before_title = submitted.saturating_sub(prev).min(late);
        let before_taken = taken.saturating_sub(prev).min(late).max(before_title);
        title += before_title;
        waited += before_taken - before_title;
        preparing += late - before_taken;
    }
    (title, waited, preparing)
}

/// [`call_split`]'s work.
fn call_split_in(spans: &[(u64, u64, u8)], calls: &[(u64, u64)], most: u64) -> (u64, u64, u64, u64, u64) {
    // The latest end of the spans up to each one.
    let mut latest = Vec::with_capacity(spans.len());
    let mut end = 0u64;
    for &(_, b, _) in spans {
        end = end.max(b);
        latest.push(end);
    }
    let (mut before, mut after, mut n, mut in_hand, mut in_hand_n) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for &(start, call) in calls {
        let i = spans.partition_point(|s| s.0 < start);
        let Some(&prev) = i.checked_sub(1).and_then(|i| latest.get(i)) else { continue };
        if start <= prev || start - prev > most {
            continue;
        }
        let gap = start - prev;
        let late = call.saturating_sub(prev).min(gap);
        before += late;
        after += gap - late;
        n += 1;
        if late == 0 {
            in_hand += gap;
            in_hand_n += 1;
        }
    }
    (before, after, n, in_hand, in_hand_n)
}

/// `stamps`' lists have run: their times are read and summed.
pub(crate) fn ring_read(stamps: &[RingStamp]) {
    let Some(ring) = RING.get().and_then(Option::as_ref) else {
        return;
    };
    if stamps.is_empty() {
        return;
    }
    let mut data = std::ptr::null_mut();
    let all = RING_PAIRS as usize * 16;
    // SAFETY: the ring's read-back buffer, mapped for the pairs read; each
    // pair's words are cleared after, so one read again (its list reset
    // without running) is not written.
    let pairs: Vec<u64> = unsafe {
        if ring.back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: all }), Some(&mut data)).is_err() {
            return;
        }
        let words = std::slice::from_raw_parts_mut(data.cast::<u64>(), all / 8);
        let mut read = Vec::with_capacity(2 * stamps.len());
        for s in stamps {
            let at = 2 * s.at as usize;
            read.extend_from_slice(&words[at..at + 2]);
            words[at..at + 2].fill(0);
        }
        ring.back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: all }));
        read
    };
    // The pairs whose call was noted ([`called`]): their start and the
    // card's clock at the call; the compare's after the lists apart.
    let (calls, compare_calls): (Vec<(u64, u64, bool)>, Vec<(u64, u64, bool)>) = {
        let mut called = CALLED.lock().unwrap_or_else(|e| e.into_inner());
        stamps
            .iter()
            .zip(pairs.chunks_exact(2))
            .filter_map(|(s, pair)| {
                let i = called.iter().position(|&(at, _)| at == s.at)?;
                let (_, call) = called.swap_remove(i);
                (pair[0] != 0).then_some((pair[0], call, s.what == COMPARED))
            })
            .partition(|c| !c.2)
    };
    // (With their origins where noted: [`origin_split`].)
    let origins: Vec<(u64, u64, u64, u64)> = {
        let mut called = CALLED_ORIGIN.lock().unwrap_or_else(|e| e.into_inner());
        stamps
            .iter()
            .zip(pairs.chunks_exact(2))
            .filter(|(s, _)| s.what != COMPARED)
            .filter_map(|(s, pair)| {
                let i = called.iter().position(|&(at, _, _)| at == s.at)?;
                let (_, submitted, taken) = called.swap_remove(i);
                let call = calls.iter().find(|c| c.0 == pair[0])?.1;
                (pair[0] != 0).then_some((pair[0], call, submitted, taken))
            })
            .collect()
    };
    let calls: Vec<(u64, u64)> = calls.into_iter().map(|(a, b, _)| (a, b)).collect();
    let compare_calls: Vec<(u64, u64)> = compare_calls.into_iter().map(|(a, b, _)| (a, b)).collect();
    let marks: Vec<Mark> = stamps.iter().map(|s| Mark::ours(s.what, 0)).collect();
    // (Pairs of several lists of ours: no gaps between them.)
    add(&marks, &pairs, &[], false, None);
    if (!calls.is_empty() || !compare_calls.is_empty())
        && let Some(w) = WINDOW_NOW.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        w.sums.calls.extend(calls);
        w.sums.compare_calls.extend(compare_calls);
        w.sums.origins.extend(origins);
    }
}

/// What the stamps read add up to in a window.
#[derive(Default)]
struct Sums {
    /// Per kind: commands and ticks.
    kinds: [(u64, u64); 3],
    /// Of mesh programs split over host groups: commands and ticks.
    split: (u64, u64),
    /// Per program: its kind, commands and ticks, how they started and
    /// their spread.
    programs: HashMap<Arc<str>, Program>,
    /// Work of ours, by what it is: how many times and ticks.
    ours: HashMap<&'static str, (u64, u64)>,
    /// The gaps between timed commands of a list, by [`GAPS`]: how many and
    /// ticks.
    gaps: [(u64, u64); GAPS.len()],
    /// Each list's span on the card: its first pair's start, its last end
    /// and its kind ([`LIST_KINDS`]; a pair of ours from the ring, each on
    /// its own), for the time between lists ([`between_lists`]).
    spans: Vec<(u64, u64, u8)>,
    /// Pairs of ours whose call was noted ([`called`]): their start, and
    /// the card's clock when their call was made ([`call_split`]).
    calls: Vec<(u64, u64)>,
    /// The same for the compares after the lists ([`COMPARED`],
    /// 2026-12-11: a late call told from the list's own start).
    compare_calls: Vec<(u64, u64)>,
    /// Of `calls`, those whose submission's origin was noted: start, call,
    /// the title's call and the line's take-up ([`origin_split`]).
    origins: Vec<(u64, u64, u64, u64)>,
    /// The game's lists whose call was noted ([`LIST_CALLS`]): their start
    /// and the card's clock at their call ([`call_split`]).
    game_calls: Vec<(u64, u64)>,
    /// Of `game_calls`, those whose origin was noted, as `origins`.
    game_origins: Vec<(u64, u64, u64, u64)>,
    /// Pairs not written (a list reset without having run).
    unwritten: u64,
    /// The host lists that ran, by [`LISTS_RUN`].
    lists: [u64; LISTS_RUN.len()],
    /// The gaps after the game's barriers ([`GAPS`]' "the game's
    /// barriers", at a list's end or not), by [`BARRIER_KINDS`]: how many
    /// and ticks.
    barrier_gaps: [(u64, u64); BARRIER_KINDS.len()],
    /// The same gaps by our global barrier's shape ([`GLOBALS`]).
    global_gaps: HashMap<u8, (u64, u64)>,
    /// The gaps after our state changes ([`GAPS`]' "state changes of
    /// ours"), by the last of them ([`state_pair`]).
    state_gaps: HashMap<u8, (u64, u64)>,
}

/// One program's commands in a window.
struct Program {
    kind: Kind,
    n: u64,
    ticks: u64,
    /// By how they started ([`STARTS`]): commands and ticks.
    starts: [(u64, u64); STARTS.len()],
    /// Of those started after the game's barriers, by [`BARRIER_KINDS`]:
    /// commands and ticks.
    barriers: [(u64, u64); BARRIER_KINDS.len()],
    /// The same by our global barrier's shape ([`GLOBALS`]).
    globals: HashMap<u8, (u64, u64)>,
    /// Of those started after our state changes, by the last of them
    /// ([`state_pair`]): commands and ticks.
    states: HashMap<u8, (u64, u64)>,
    /// Their ticks by [`bucket`], and the most.
    spread: Box<[u32; BUCKETS]>,
    most: u64,
    /// Its ticks by pipeline ([`Mark::version`]).
    versions: HashMap<u64, u64>,
    /// Its commands' ticks against their work ([`stats_on`]).
    fit: Option<Box<fit::Fit>>,
}

impl Program {
    fn new(kind: Kind) -> Program {
        Program {
            kind,
            n: 0,
            ticks: 0,
            starts: [(0, 0); STARTS.len()],
            barriers: [(0, 0); BARRIER_KINDS.len()],
            globals: HashMap::new(),
            states: HashMap::new(),
            spread: Box::new([0; BUCKETS]),
            most: 0,
            versions: HashMap::new(),
            fit: None,
        }
    }

    /// One command of `ticks` that started as `start` ([`STARTS`]), after
    /// the game's barriers of kind `barrier` ([`BARRIER_KINDS`]) and our
    /// global barrier of shape `global` ([`GLOBALS`]; 0: none), and our
    /// state change `state` ([`state_pair`]; 0: none).
    fn add(&mut self, start: usize, barrier: u8, global: u8, state: u8, version: u64, ticks: u64) {
        *self.versions.entry(version).or_insert(0) += ticks;
        if start == START_AFTER_OURS && state != 0 {
            let g = self.states.entry(state).or_insert((0, 0));
            g.0 += 1;
            g.1 += ticks;
        }
        if start == START_AFTER_BARRIERS {
            let b = &mut self.barriers[usize::from(barrier).min(BARRIER_KINDS.len() - 1)];
            b.0 += 1;
            b.1 += ticks;
            if global != 0 {
                let g = self.globals.entry(global).or_insert((0, 0));
                g.0 += 1;
                g.1 += ticks;
            }
        }
        self.n += 1;
        self.ticks += ticks;
        self.starts[start].0 += 1;
        self.starts[start].1 += ticks;
        self.spread[bucket(ticks)] += 1;
        self.most = self.most.max(ticks);
    }

    /// The ticks of its commands that did not start warm above what as many
    /// warm ones take on average; `None` with fewer than [`WARM_AT_LEAST`]
    /// warm ones.
    fn cold_over(&self) -> Option<f64> {
        let (n, ticks) = self.starts[0];
        (n >= WARM_AT_LEAST).then(|| {
            let mean = ticks as f64 / n as f64;
            self.starts[1..].iter().map(|&(n, t)| (t as f64 - n as f64 * mean).max(0.0)).sum()
        })
    }

    /// Per [`BARRIER_KINDS`]: the ticks of its commands started after the
    /// game's barriers of that kind above as many warm ones' mean; `None`
    /// as [`Program::cold_over`].
    fn barriers_over(&self) -> Option<[f64; BARRIER_KINDS.len()]> {
        let (n, ticks) = self.starts[0];
        (n >= WARM_AT_LEAST).then(|| {
            let mean = ticks as f64 / n as f64;
            self.barriers.map(|(n, t)| (t as f64 - n as f64 * mean).max(0.0))
        })
    }

    /// The warm commands' mean ticks; `None` as [`Program::cold_over`].
    fn warm_mean(&self) -> Option<f64> {
        let (n, ticks) = self.starts[0];
        (n >= WARM_AT_LEAST).then(|| ticks as f64 / n as f64)
    }
}

struct Window {
    sums: Sums,
    since: std::time::Instant,
    frame: u64,
    ticks_per_ms: f64,
}

static WINDOW_NOW: Mutex<Option<Window>> = Mutex::new(None);

/// What the overlay shows: per frame over the last window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Shown {
    /// All timed commands: ms and how many.
    pub(crate) total_ms: f64,
    pub(crate) commands: f64,
    /// By [`Kind`] (draw, mesh, compute): ms.
    pub(crate) kinds_ms: [f64; 3],
    /// Mesh programs split over host groups: ms and commands.
    pub(crate) split_ms: f64,
    pub(crate) split_commands: f64,
    /// The costliest programs: name, kind, ms, commands.
    pub(crate) top: Vec<(Arc<str>, Kind, f64, f64)>,
    /// The title's families of passes ([`FAMILIES`]): name, ms and how many
    /// programs of it ran.
    pub(crate) families: Vec<(&'static str, f64, usize)>,
    /// Commands not timed (past a list's pairs) and pairs not written.
    pub(crate) untimed: f64,
    pub(crate) unwritten: f64,
    /// The frames the window held.
    pub(crate) frames: u64,
    /// Work of ours on the card ([`HostList::own_begin`], [`ring_begin`]),
    /// the costliest first: what it is, ms and how many times.
    pub(crate) ours: Vec<(&'static str, f64, f64)>,
    /// The card's time between timed commands in a list, by [`GAPS`]: ms and
    /// how many gaps.
    pub(crate) gaps: [(f64, f64); GAPS.len()],
    /// The card's time between lists ([`between_lists`]): ms, how many gaps
    /// and how many lists, per frame.
    pub(crate) between_lists: (f64, f64, f64),
    /// Of it, by the kind of list a gap comes before ([`LIST_KINDS`]): ms
    /// and how many gaps, per frame.
    pub(crate) between_before: [(f64, f64); LIST_KINDS.len()],
    /// Of the gaps before pairs of ours whose call was noted (the card
    /// copies' changed bytes sent up in their submission's call): ms before
    /// the call was made, ms after it, and how many, per frame
    /// ([`call_split`]); then of those, ms of the gaps whose call was in
    /// before the list ahead ended, and how many.
    pub(crate) before_calls: (f64, f64, f64, f64, f64, f64, f64, f64),
    /// The same for the compares after the lists ([`COMPARED`]).
    pub(crate) before_compare_calls: (f64, f64, f64, f64, f64),
    /// The same as `before_calls` for the gaps before the game's lists
    /// ([`LIST_CALLS`], 2026-12-11): whether the card waits on the title's
    /// call, on our line taking it up, or on our line preparing it.
    pub(crate) before_game_calls: (f64, f64, f64, f64, f64, f64, f64, f64),
    /// The window's number (from 1), to tell a new one.
    pub(crate) window: u64,
    /// The host lists of the game's that ran, by [`LISTS_RUN`], per frame.
    pub(crate) lists: [f64; LISTS_RUN.len()],
    /// Host lists that began behind a wait for a memory value, per frame
    /// (`crate::list::behind_waits_taken`).
    pub(crate) behind_waits: f64,
    /// The gaps before the game's lists and our state lists by what came
    /// just before and size ([`gaps_by_what_ended`]): ms and how many, per
    /// frame.
    pub(crate) gaps_ended: [[[(f64, f64); GAP_SIZES.len()]; GAP_AFTER.len()]; 2],
    /// How the commands started and their spread (step R0).
    pub(crate) detail: Detail,
}

/// How the title's commands started ([`STARTS`]) and how long one takes,
/// per frame over a window (docs/render-cost-plan.md, step R0).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Detail {
    /// All the title's commands by how they started: how many and ms.
    pub(crate) starts: [(f64, f64); STARTS.len()],
    /// Per program of [`Shown::top`], in its order: its commands by how they
    /// started (how many and ms); what those not started warm took above
    /// its warm ones' mean (ms; `None`: too few warm ones); and a command's
    /// time in µs, a tenth's, the middle's, nine tenths' and the longest.
    pub(crate) top_starts: Vec<[(f64, f64); STARTS.len()]>,
    pub(crate) top_over: Vec<Option<f64>>,
    pub(crate) top_spread: Vec<[f64; 4]>,
    /// Per program of [`Shown::top`]: the pipeline of those summed under its
    /// name that took the most time (`super::mix::version`), how many there
    /// were, and its share of the program's time.
    pub(crate) top_versions: Vec<(u64, usize, f64)>,
    /// Per program of [`Shown::top`] whose work was counted ([`stats_on`]):
    /// its [`fit::WORK`] a frame, and its ms a frame split by the fit into
    /// the fixed part and the parts of each kind of work; and the ns of the
    /// fixed part (a command) and of each unit of work.
    pub(crate) top_work: Vec<Option<TopWork>>,
    /// Over all programs, of the commands not started warm: ms above their
    /// programs' warm means (programs with [`WARM_AT_LEAST`] warm commands),
    /// and the ms of those whose programs had fewer.
    pub(crate) cold_over_ms: f64,
    pub(crate) cold_alone_ms: f64,
    /// The commands started after the game's barriers, by
    /// [`BARRIER_KINDS`]: how many, their ms, their ms above their
    /// programs' warm means (programs with [`WARM_AT_LEAST`] warm commands),
    /// and the gaps before them: how many and ms.
    pub(crate) barriers: [[f64; 5]; BARRIER_KINDS.len()],
    /// The same by our global barrier's shape ([`global_name`]), the
    /// costliest first (ms above warm and of the gaps): its name, then as
    /// [`Detail::barriers`].
    pub(crate) globals: Vec<(String, [f64; 5])>,
    /// The commands started after our state changes, by the last of them
    /// ([`state_pair_name`]), as [`Detail::globals`].
    pub(crate) states: Vec<(String, [f64; 5])>,
}

/// A program's work and its time split by it ([`Detail::top_work`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TopWork {
    pub(crate) work: [f64; fit::WORK.len()],
    pub(crate) ms: [f64; fit::PARTS],
    pub(crate) ns: [f64; fit::PARTS],
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// The last window's sums (none before the first).
pub(crate) fn shown() -> Option<Shown> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Adds a list's pairs of `stamps` for `marks`; a window that has lasted
/// long enough becomes what the overlay shows.
fn add(marks: &[Mark], stamps: &[u64], works: &[[u64; fit::WORK.len()]], gaps: bool, origin: Option<(u64, u64, u64)>) {
    let mut window = WINDOW_NOW.lock().unwrap_or_else(|e| e.into_inner());
    let w = match window.as_mut() {
        Some(w) => w,
        None => {
            let ticks_per_ms = host()
                // SAFETY: a live queue.
                .and_then(|h| unsafe { h.queue.GetTimestampFrequency() }.ok())
                .map_or(1e5, |f| f as f64 / 1000.0);
            window.insert(Window {
                sums: Sums::default(),
                since: std::time::Instant::now(),
                frame: crate::frame::current(),
                ticks_per_ms,
            })
        }
    };
    sum(&mut w.sums, marks, stamps, gaps, origin);
    fit_work(&mut w.sums, marks, stamps, works);
    if w.since.elapsed() < WINDOW {
        return;
    }
    let frame = crate::frame::current();
    let frames = frame.saturating_sub(w.frame).max(1);
    let sums = std::mem::take(&mut w.sums);
    let untimed = UNTIMED.swap(0, std::sync::atomic::Ordering::Relaxed);
    let mut made = shown_of(&sums, frames, w.ticks_per_ms, untimed);
    made.behind_waits = crate::list::behind_waits_taken() as f64 / frames as f64;
    static WINDOWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    made.window = WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    w.since = std::time::Instant::now();
    w.frame = frame;
    drop(window);
    *SHOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some(made);
}

/// Adds the work of one list's commands of the game's ([`stats_on`]) to
/// their programs' fits, after [`sum`].
fn fit_work(s: &mut Sums, marks: &[Mark], stamps: &[u64], works: &[[u64; fit::WORK.len()]]) {
    for ((mark, pair), work) in marks.iter().zip(stamps.chunks_exact(2)).zip(works) {
        if mark.ours.is_some() || pair[0] == 0 || pair[1] < pair[0] {
            continue;
        }
        if let Some(p) = s.programs.get_mut(&mark.name) {
            p.fit.get_or_insert_with(Box::default).add(*work, pair[1] - pair[0]);
        }
    }
}

/// Adds one list's pairs; with `origin` (a game list's: its call, the
/// title's call and the line's take-up on the card's clock), the gap before
/// it is told by them too ([`Sums::game_calls`]).
///
/// A pair's first stamp is written once all the list recorded before it is
/// done, so from the pair before's end to it is what the card did between
/// them, untimed: told by what the list recorded there ([`gap_kind`]).
fn sum(s: &mut Sums, marks: &[Mark], stamps: &[u64], gaps: bool, origin: Option<(u64, u64, u64)>) {
    // A host list that ran: by what it held ([`LISTS_RUN`]).
    if gaps && stamps.chunks_exact(2).any(|p| p[0] != 0 && p[1] >= p[0]) {
        let kind = match marks.iter().find(|m| m.ours != Some(LIST_END)) {
            Some(_) => 0,
            None => marks.last().map_or(1, |m| 1 + gap_kind(m.between)),
        };
        s.lists[kind] += 1;
    }
    let mut last_end: Option<u64> = None;
    let mut span: Option<(u64, u64)> = None;
    let mut before: Option<&Mark> = None;
    for (mark, pair) in marks.iter().zip(stamps.chunks_exact(2)) {
        let Mark { kind, split, name, ours, between, barrier, global, state, version } = mark;
        // (The ring's pairs, ours alone, start each on its own.)
        let started = if gaps { start_of(before, *between) } else { 1 };
        before = Some(mark);
        let (start, end) = (pair[0], pair[1]);
        if start == 0 || end < start {
            s.unwritten += 1;
            continue;
        }
        if gaps {
            span = Some(span.map_or((start, end), |(a, b)| (a.min(start), b.max(end))));
        } else if !ours.is_some_and(framegen_ours) {
            // (Pairs of several lists of ours: each on its own.)
            s.spans.push((start, end, ours.map_or(5, list_kind_of)));
        }
        if gaps
            && let Some(before) = last_end
            && start >= before
        {
            let at_end = if *ours == Some(LIST_END) { 5 } else { 0 };
            let g = &mut s.gaps[at_end + gap_kind(*between)];
            g.0 += 1;
            g.1 += start - before;
            if gap_kind(*between) == 3 {
                let b = &mut s.barrier_gaps[usize::from(*barrier).min(BARRIER_KINDS.len() - 1)];
                b.0 += 1;
                b.1 += start - before;
                if *global != 0 {
                    let g = s.global_gaps.entry(*global).or_insert((0, 0));
                    g.0 += 1;
                    g.1 += start - before;
                }
            }
            if gap_kind(*between) == 4 && *state != 0 {
                let g = s.state_gaps.entry(*state).or_insert((0, 0));
                g.0 += 1;
                g.1 += start - before;
            }
        }
        last_end = Some(last_end.map_or(end, |l| l.max(end)));
        let ticks = end - start;
        if let Some(what) = ours {
            let o = s.ours.entry(what).or_insert((0, 0));
            o.0 += 1;
            o.1 += ticks;
            continue;
        }
        let k = &mut s.kinds[*kind as usize];
        k.0 += 1;
        k.1 += ticks;
        if *split {
            s.split.0 += 1;
            s.split.1 += ticks;
        }
        s.programs.entry(name.clone()).or_insert_with(|| Program::new(*kind)).add(started, *barrier, *global, *state, *version, ticks);
    }
    if let Some((a, b)) = span {
        s.spans.push((a, b, 0));
        if let Some((call, submitted, taken)) = origin {
            s.game_calls.push((a, call));
            if submitted != 0 && taken != 0 {
                s.game_origins.push((a, call, submitted, taken));
            }
        }
    }
}

/// The card's time between lists: the spans ([`Sums::spans`]) in the order
/// they ran, from the latest end so far to the next start, gaps longer than
/// `most` left out (the card idle, not between two lists of a frame); by
/// the kind of list the gap comes before ([`LIST_KINDS`]) its ticks and how
/// many gaps, and how many spans.
fn between_lists(spans: &mut [(u64, u64, u8)], most: u64) -> ([(u64, u64); LIST_KINDS.len()], u64) {
    spans.sort_unstable();
    let mut by = [(0u64, 0u64); LIST_KINDS.len()];
    let mut end: Option<u64> = None;
    for &(a, b, kind) in spans.iter() {
        if let Some(e) = end
            && a > e
            && a - e <= most
        {
            let k = &mut by[usize::from(kind).min(LIST_KINDS.len() - 1)];
            k.0 += a - e;
            k.1 += 1;
        }
        end = Some(end.map_or(b, |e| e.max(b)));
    }
    (by, spans.len() as u64)
}

/// What came just before a gap between lists ([`gaps_by_what_ended`]):
/// the latest end so far was a game list's own end after timed work of it,
/// a game list's end with nothing of it timed (its barriers alone, or
/// nothing), our state list, or other work of ours.
pub(crate) const GAP_AFTER: [&str; 4] = [
    "after a game list with timed work",
    "after a game list with nothing timed (barriers or nothing)",
    "after our state list",
    "after other work of ours",
];

/// The gaps' sizes ([`gaps_by_what_ended`]): a change of list within one
/// submission's call, by its size, or longer (most often the card waiting
/// for the next call).
pub(crate) const GAP_SIZES: [&str; 3] = ["under 10 µs", "10-50 µs", "50 µs or more"];

/// The gaps between lists before the game's lists (0) and our state lists
/// (1), by what came just before ([`GAP_AFTER`]) and size ([`GAP_SIZES`]):
/// ticks and how many (2026-12-11, the card's list changes: whether what
/// costs is a change after barriers alone, after work, or the wait for a
/// call). `spans` sorted by start, as [`between_lists`] leaves them.
pub(crate) type ByEnded = [[[(u64, u64); GAP_SIZES.len()]; GAP_AFTER.len()]; 2];

fn gaps_by_what_ended(spans: &[(u64, u64, u8)], most: u64, ticks_per_ms: f64) -> ByEnded {
    let mut by: ByEnded = Default::default();
    let (ten, fifty) = ((0.010 * ticks_per_ms) as u64, (0.050 * ticks_per_ms) as u64);
    // The latest end so far, the kind of the span that set it, and whether a
    // game list's timed work (kind 0) came since the last list's very end
    // (kind 6) was set as the latest end.
    let (mut end, mut end_kind, mut work_since_end): (Option<u64>, u8, bool) = (None, 0, false);
    for &(a, b, kind) in spans {
        if let Some(e) = end
            && a > e
            && a - e <= most
            && kind <= 1
        {
            let after = match end_kind {
                6 if work_since_end => 0,
                6 => 1,
                0 => 0,
                1 => 2,
                _ => 3,
            };
            let gap = a - e;
            let size = if gap < ten { 0 } else if gap < fifty { 1 } else { 2 };
            let k = &mut by[usize::from(kind)][after][size];
            k.0 += gap;
            k.1 += 1;
        }
        if end.is_none_or(|e| b >= e) {
            // (A list's very end: its list's timed work came since the
            // last end of a list, if any game span set the end meanwhile.)
            work_since_end = match kind {
                6 => end_kind == 0 || (work_since_end && end_kind != 6),
                0 => true,
                _ => work_since_end && end_kind != 6,
            };
            end = Some(b);
            end_kind = kind;
        }
    }
    by
}

/// The title's lighting and ray passes by family, by parts of their names
/// (the first family a name matches), from the passes docs/card-time.md and
/// docs/fork-ray-tracing.md name: what leaving one out, or making it in
/// another way, could save at most.
pub(crate) const FAMILIES: [(&str, &[&str]); 4] = [
    (
        "Indirect light: screen probes, cache, misses, binning",
        &["ScreenProbe", "IrradianceCache", "RayMiss", "CacheScreenSpaceRadiance", "ShaderBin", "RayBin", "Binning"],
    ),
    ("Final gather and raymarched local lights", &["FinalGather", "Gather_Classified", "GatherRaymarched"]),
    (
        "Reflections: rays, resolve, filters",
        &["RayPrePass", "RaytracingResolve", "ResolveScreenSpace", "SpatialFilter", "TemporalResolve2", "BilateralBlur", "UpdateHistory"],
    ),
    (
        "Traces (all miss without ray tracing)",
        &["TraceRays", "RaytraceVBuffer", "RTDistantShadowTrace", "RaytraceShadows", "GatherVBuffer", "ShadowTrace", "TraceShadowRays", "Raytracing"],
    ),
];

/// The family of a program named `name` ([`FAMILIES`]).
pub(crate) fn family_of(name: &str) -> Option<usize> {
    FAMILIES.iter().position(|(_, parts)| parts.iter().any(|p| name.contains(p)))
}

/// What `s` comes to per frame over `frames` frames.
fn shown_of(s: &Sums, frames: u64, ticks_per_ms: f64, untimed: u64) -> Shown {
    let f = frames as f64;
    // (Gaps of 5 ms or more: the card idle, not a frame's lists.)
    let mut spans = s.spans.clone();
    let (before, lists) = between_lists(&mut spans, (5.0 * ticks_per_ms) as u64);
    let ended = gaps_by_what_ended(&spans, (5.0 * ticks_per_ms) as u64, ticks_per_ms);
    // (`spans` sorted by start now, as `call_split` wants them.)
    let (call_before, call_after, calls_n, in_hand, in_hand_n) = call_split(&spans, &s.calls, (5.0 * ticks_per_ms) as u64);
    let compare_split = call_split(&spans, &s.compare_calls, (5.0 * ticks_per_ms) as u64);
    let (by_title, by_waiting, by_preparing) = origin_split(&spans, &s.origins, (5.0 * ticks_per_ms) as u64);
    let game_split = call_split(&spans, &s.game_calls, (5.0 * ticks_per_ms) as u64);
    let game_origin = origin_split(&spans, &s.game_origins, (5.0 * ticks_per_ms) as u64);
    let (between, gaps_n) = before.iter().fold((0, 0), |(t, n), k| (t + k.0, n + k.1));
    let ms = |ticks: u64| ticks as f64 / ticks_per_ms / f;
    let mut programs: Vec<(&Arc<str>, &Program)> = s.programs.iter().collect();
    programs.sort_by(|a, b| b.1.ticks.cmp(&a.1.ticks).then_with(|| a.0.cmp(b.0)));
    let per = |(n, ticks): (u64, u64)| (n as f64 / f, ms(ticks));
    let us = |ticks: f64| ticks / ticks_per_ms * 1000.0;
    Shown {
        total_ms: ms(s.kinds.iter().map(|k| k.1).sum()),
        commands: s.kinds.iter().map(|k| k.0).sum::<u64>() as f64 / f,
        kinds_ms: s.kinds.map(|k| ms(k.1)),
        split_ms: ms(s.split.1),
        split_commands: s.split.0 as f64 / f,
        top: programs.iter().take(TOP).map(|(name, p)| ((*name).clone(), p.kind, ms(p.ticks), p.n as f64 / f)).collect(),
        families: {
            let mut sums = [(0u64, 0usize); FAMILIES.len()];
            for (name, p) in &programs {
                if let Some(at) = family_of(name) {
                    sums[at].0 += p.ticks;
                    sums[at].1 += 1;
                }
            }
            FAMILIES.iter().zip(sums).map(|((label, _), (ticks, n))| (*label, ms(ticks), n)).collect()
        },
        untimed: untimed as f64 / f,
        unwritten: s.unwritten as f64 / f,
        frames,
        ours: {
            let mut ours: Vec<(&'static str, f64, f64)> = s.ours.iter().map(|(what, (n, ticks))| (*what, ms(*ticks), *n as f64 / f)).collect();
            ours.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
            ours
        },
        gaps: s.gaps.map(|(n, ticks)| (ms(ticks), n as f64 / f)),
        between_lists: (ms(between), gaps_n as f64 / f, lists as f64 / f),
        between_before: before.map(|(ticks, n)| (ms(ticks), n as f64 / f)),
        before_calls: (
            ms(call_before),
            ms(call_after),
            calls_n as f64 / f,
            ms(in_hand),
            in_hand_n as f64 / f,
            ms(by_title),
            ms(by_waiting),
            ms(by_preparing),
        ),
        before_compare_calls: (
            ms(compare_split.0),
            ms(compare_split.1),
            compare_split.2 as f64 / f,
            ms(compare_split.3),
            compare_split.4 as f64 / f,
        ),
        before_game_calls: (
            ms(game_split.0),
            ms(game_split.1),
            game_split.2 as f64 / f,
            ms(game_split.3),
            game_split.4 as f64 / f,
            ms(game_origin.0),
            ms(game_origin.1),
            ms(game_origin.2),
        ),
        window: 0,
        lists: s.lists.map(|n| n as f64 / f),
        behind_waits: 0.0,
        gaps_ended: ended.map(|after| after.map(|sizes| sizes.map(|(ticks, n)| (ms(ticks), n as f64 / f)))),
        detail: Detail {
            starts: {
                let mut all = [(0u64, 0u64); STARTS.len()];
                for (_, p) in &programs {
                    for (a, b) in all.iter_mut().zip(p.starts) {
                        a.0 += b.0;
                        a.1 += b.1;
                    }
                }
                all.map(per)
            },
            top_starts: programs.iter().take(TOP).map(|(_, p)| p.starts.map(per)).collect(),
            top_over: programs.iter().take(TOP).map(|(_, p)| p.cold_over().map(|t| t / ticks_per_ms / f)).collect(),
            top_spread: programs
                .iter()
                .take(TOP)
                .map(|(_, p)| {
                    let at = |q| us(bucket_ticks(quantile(&p.spread, p.n, q)).min(p.most as f64));
                    [at(0.1), at(0.5), at(0.9), us(p.most as f64)]
                })
                .collect(),
            top_versions: programs
                .iter()
                .take(TOP)
                .map(|(_, p)| {
                    let (version, ticks) = p.versions.iter().max_by_key(|(v, t)| (**t, std::cmp::Reverse(**v))).map_or((0, 0), |(v, t)| (*v, *t));
                    (version, p.versions.len(), ticks as f64 / p.ticks.max(1) as f64)
                })
                .collect(),
            top_work: programs
                .iter()
                .take(TOP)
                .map(|(_, p)| {
                    let fit = p.fit.as_ref()?;
                    let part = fit.solve()?;
                    let done = fit.work();
                    let units = [fit.n(), done[0], done[1], done[2]];
                    Some(TopWork {
                        work: done.map(|w| w / f),
                        ms: std::array::from_fn(|i| part[i] * units[i] / ticks_per_ms / f),
                        ns: part.map(|t| t / ticks_per_ms * 1e6),
                    })
                })
                .collect(),
            cold_over_ms: programs.iter().filter_map(|(_, p)| p.cold_over()).sum::<f64>() / ticks_per_ms / f,
            cold_alone_ms: ms(programs
                .iter()
                .filter(|(_, p)| p.cold_over().is_none())
                .map(|(_, p)| p.starts[1..].iter().map(|s| s.1).sum::<u64>())
                .sum()),
            barriers: {
                let mut all = [[0.0; 5]; BARRIER_KINDS.len()];
                for (_, p) in &programs {
                    let over = p.barriers_over();
                    for (k, a) in all.iter_mut().enumerate() {
                        a[0] += p.barriers[k].0 as f64;
                        a[1] += p.barriers[k].1 as f64;
                        a[2] += over.map_or(0.0, |o| o[k]);
                    }
                }
                for (a, g) in all.iter_mut().zip(s.barrier_gaps) {
                    a[0] /= f;
                    a[1] = a[1] / ticks_per_ms / f;
                    a[2] = a[2] / ticks_per_ms / f;
                    a[3] = g.0 as f64 / f;
                    a[4] = ms(g.1);
                }
                all
            },
            globals: by_tag(&programs, |p| &p.globals, &s.global_gaps, global_name, f, ticks_per_ms),
            states: by_tag(&programs, |p| &p.states, &s.state_gaps, state_pair_name, f, ticks_per_ms),
        },
    }
}

/// How many shapes of global barrier (or state changes) the overlay is
/// shown.
const GLOBALS_SHOWN: usize = 12;

/// Per tag (a global barrier's shape, a state change): the commands that
/// started after it, their ms and ms above their programs' warm means, and
/// the gaps before them, per frame; by name, the costliest first.
fn by_tag(
    programs: &[(&Arc<str>, &Program)],
    of: impl Fn(&Program) -> &HashMap<u8, (u64, u64)>,
    gaps: &HashMap<u8, (u64, u64)>,
    name: impl Fn(u8) -> String,
    f: f64,
    ticks_per_ms: f64,
) -> Vec<(String, [f64; 5])> {
    let mut by: HashMap<u8, [f64; 5]> = HashMap::new();
    for (_, p) in programs {
        let mean = p.warm_mean();
        for (g, (n, t)) in of(p) {
            let a = by.entry(*g).or_default();
            a[0] += *n as f64;
            a[1] += *t as f64;
            a[2] += mean.map_or(0.0, |m| (*t as f64 - *n as f64 * m).max(0.0));
        }
    }
    for (g, (n, t)) in gaps {
        let a = by.entry(*g).or_default();
        a[3] += *n as f64;
        a[4] += *t as f64;
    }
    let mut all: Vec<(String, [f64; 5])> = by
        .into_iter()
        .map(|(g, a)| (name(g), [a[0] / f, a[1] / ticks_per_ms / f, a[2] / ticks_per_ms / f, a[3] / f, a[4] / ticks_per_ms / f]))
        .collect();
    all.sort_by(|a, b| (b.1[2] + b.1[4]).total_cmp(&(a.1[2] + a.1[4])).then_with(|| a.0.cmp(&b.0)));
    all.truncate(GLOBALS_SHOWN);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MUD_LEAVE_OUT`: whole names, or names that start so with a
    /// final `*`; a lone `*` leaves nothing out.
    #[test]
    fn passes_are_left_out_by_whole_name_or_start() {
        let names = leave_out_names(" CS_ScreenProbes_*, CS_GenerateShaderBinOffsets ,,*");
        assert_eq!(names, ["CS_ScreenProbes_*", "CS_GenerateShaderBinOffsets"]);
        let out = |name: &str| names.iter().any(|n| named(n, name));
        assert!(out("CS_ScreenProbes_ActivateRays"));
        assert!(out("CS_GenerateShaderBinOffsets"));
        assert!(!out("CS_GenerateShaderBinOffsets2"));
        assert!(!out("CS_Gather_Classified_3"));
    }

    /// The probes' pairs (`MUD_CARD_PROBES`): the barrier's counts as the
    /// compare's list, the empty list's as other work of ours.
    #[test]
    fn the_probes_pairs_are_booked_where_they_tell_the_gaps_apart() {
        assert_eq!(LIST_KINDS[usize::from(list_kind_of(COMPARE_BARRIER))], "our compare after the lists");
        assert_eq!(LIST_KINDS[usize::from(list_kind_of(COMPARED))], "our compare after the lists");
        assert_eq!(LIST_KINDS[usize::from(list_kind_of(EMPTY_BEFORE_COMPARE))], "the empty list before the compare (probe)");
    }

    /// A game list's call and origin, where noted, go with its span: the gap
    /// before it splits as our pairs' do.
    #[test]
    fn a_game_list_s_call_goes_with_its_span() {
        let mut s = Sums::default();
        let draw = Mark { kind: Kind::Draw, ours: None, ..Mark::ours("", 0) };
        sum(&mut s, std::slice::from_ref(&draw), &[100, 120], true, None);
        sum(&mut s, std::slice::from_ref(&draw), &[200, 230], true, Some((180, 150, 160)));
        sum(&mut s, &[draw], &[300, 310], true, Some((290, 0, 0)));
        assert_eq!(s.game_calls, vec![(200, 180), (300, 290)]);
        assert_eq!(s.game_origins, vec![(200, 180, 150, 160)], "only with both the title's call and the take-up");
        let mut spans = s.spans.clone();
        spans.sort_unstable();
        // Before 200: 80 from 120. The call at 180: 60 before it, 20 after;
        // of the 60, 30 before the title called (150), 10 waiting for the
        // take-up (160), 20 preparing.
        assert_eq!(call_split(&spans, &s.game_calls[..1], 100), (60, 20, 1, 0, 0));
        assert_eq!(origin_split(&spans, &s.game_origins, 100), (30, 10, 20));
    }

    /// A gap before a pair whose call was noted splits at the call: what
    /// came before it (the card had nothing of the call's yet) and after.
    #[test]
    fn a_gap_splits_at_the_call_that_brought_the_list() {
        // Sorted by start; the latest end before 200 is 150.
        let spans = [(100, 150, 0), (120, 140, 0), (200, 210, 2), (300, 310, 2)];
        // Called at 180: 30 before, 20 after. Called at 120, before the
        // card was done: all 50 after. 300 after 210: 90, over a most of 60.
        assert_eq!(call_split(&spans, &[(200, 180)], 60), (30, 20, 1, 0, 0));
        assert_eq!(call_split(&spans, &[(200, 120)], 60), (0, 50, 1, 50, 1));
        assert_eq!(call_split(&spans, &[(300, 250)], 60), (0, 0, 0, 0, 0));
        // Called after the list began (a clock off by a little): all before.
        assert_eq!(call_split(&spans, &[(200, 205)], 60), (50, 0, 1, 0, 0));
        // Both: the one in hand counted apart too.
        assert_eq!(call_split(&spans, &[(200, 180), (200, 150)], 60), (30, 70, 2, 50, 1));
    }

    /// Between lists: from the latest end so far to the next start, an
    /// overlap no gap, a long gap (the card idle) left out.
    #[test]
    fn the_time_between_lists_is_from_the_latest_end_to_the_next_start() {
        let mut spans = vec![(115, 130, 0), (100, 110, 1), (129, 140, 2), (10_000, 10_010, 0), (138, 150, 0), (152, 160, 1)];
        // 115 after 110 (5, before a game list); 152 after 150 (2, before
        // a state list); 129 and 138 overlap; 10,000 is idle.
        assert_eq!(between_lists(&mut spans, 5), ([(5, 1), (2, 1), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)], 6));
        // A list's very end has a kind of its own.
        assert_eq!(LIST_KINDS[usize::from(list_kind_of(LIST_STAMPS_OUT))], "a list's very end (its timestamps copied out)");
        // By what came just before: a game list with work (0 then its end
        // 6), one with nothing timed (its end 6 alone), our state list (1).
        // Ticks per ms 1,000: 10 µs is 10 ticks, 50 µs 50.
        let spans = vec![
            (0, 100, 0),
            (100, 105, 6),
            (110, 150, 1),
            (158, 300, 0),
            (300, 302, 6),
            (330, 332, 6),
            (400, 500, 0),
            (500, 501, 6),
            (600, 700, 1),
        ];
        let by = gaps_by_what_ended(&spans, 5_000, 1_000.0);
        // 110: our state list, 5 after a game list with work.
        assert_eq!(by[1][0][0], (5, 1));
        // 158: a game list, 8 after our state list.
        assert_eq!(by[0][2][0], (8, 1));
        // 400: a game list, 68 after a game list's end with nothing timed.
        assert_eq!(by[0][1][2], (68, 1));
        // 600: our state list, 99 after a game list with work.
        assert_eq!(by[1][0][2], (99, 1));
        // (The end at 330 comes after one with work at 302: it is a list
        // with nothing timed; nothing begins at a game or state list there.)
        assert_eq!(by[0][0], [(0, 0); GAP_SIZES.len()]);
        let mut s = Sums::default();
        let mark = Mark { kind: Kind::Draw, split: false, name: Arc::from("p"), ours: None, between: 0, barrier: 0, global: 0, state: 0, version: 0 };
        sum(&mut s, &[mark.clone(), mark], &[100, 110, 112, 120], true, None);
        assert_eq!(s.spans, vec![(100, 120, 0)]);
        sum(
            &mut s,
            &[Mark::ours(PRELUDE, 0), Mark::ours("ring", 0), Mark::ours(SENT_UP, 0), Mark::ours(COMPARED, 0)],
            &[130, 135, 140, 150, 152, 154, 156, 158],
            false,
            None,
        );
        // Our memory system's lists each by what they do, the rest of ours
        // last.
        assert_eq!(s.spans, vec![(100, 120, 0), (130, 135, 1), (140, 150, 5), (152, 154, 2), (156, 158, 4)]);
    }

    /// States are told by their most telling part.
    #[test]
    fn states_are_told_by_kind() {
        assert_eq!(STATE_KINDS[state_kind(0)], "common");
        assert_eq!(STATE_KINDS[state_kind(0x4)], "render target");
        assert_eq!(STATE_KINDS[state_kind(0x80 | 0x20)], "depth read");
        assert_eq!(STATE_KINDS[state_kind(0x40 | 0x80)], "any shader read");
        assert_eq!(STATE_KINDS[state_kind(0x80)], "pixel shader read");
        assert_eq!(STATE_KINDS[state_kind(0x40)], "other shader read");
        assert_eq!(STATE_KINDS[state_kind(0x400)], "copy destination");
        assert_eq!(STATE_KINDS[state_kind(0x200)], "other");
    }

    /// The time from one pair's end to the next one's start in a list is
    /// summed by what the list recorded between them; overlapping pairs
    /// (one inside another) add no gap.
    #[test]
    fn gaps_between_timed_commands_are_told_by_what_lay_between() {
        let mark = |between| Mark { kind: Kind::Draw, split: false, name: Arc::from("p"), ours: None, between, barrier: 0, global: 0, state: 0, version: 0 };
        let marks = [
            mark(0),
            mark(BETWEEN_BARRIERS),
            mark(BETWEEN_BARRIERS | BETWEEN_COPIES),
            mark(0),
            mark(BETWEEN_OURS),
            mark(BETWEEN_CLEARS),
        ];
        // start/end ticks: gaps of 5 (barriers), 7 (copies), 0 (nothing),
        // none (inside the one before), 4 (clears)
        let stamps = [100, 110, 115, 120, 127, 140, 140, 150, 145, 148, 154, 160];
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        assert_eq!(s.gaps, [(1, 0), (1, 7), (1, 4), (1, 5), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)]);
        assert_eq!(gap_kind(BETWEEN_OURS), 4);
        assert_eq!(gap_kind(BETWEEN_CLEARS | BETWEEN_BARRIERS), 2);
        let shown = shown_of(&s, 1, 1.0, 0);
        assert_eq!(shown.gaps[1], (7.0, 1.0));
    }

    /// The time from a list's last timed command to our closing work is
    /// summed apart, by what the title recorded there; the closing work
    /// itself is ours, and the list's span ends with it.
    #[test]
    fn a_lists_end_is_summed_apart() {
        let draw = |between| Mark { kind: Kind::Draw, split: false, name: Arc::from("p"), ours: None, between, barrier: 0, global: 0, state: 0, version: 0 };
        let marks = [draw(0), draw(BETWEEN_BARRIERS), Mark::ours(LIST_END, BETWEEN_COPIES | BETWEEN_BARRIERS)];
        // A barrier gap of 5 inside, then 30 after copies at the end, and
        // our closing work 12.
        let stamps = [100, 110, 115, 120, 150, 162];
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        assert_eq!(s.gaps[3], (1, 5));
        assert_eq!(s.gaps[6], (1, 30));
        assert_eq!(GAPS[6], "at a list's end, after copies");
        assert_eq!(s.ours.get(LIST_END), Some(&(1, 12)));
        assert_eq!(s.spans, vec![(100, 162, 0)]);
    }

    /// A list that ran is told by what it held: timed work, or with none,
    /// what its end's pair saw recorded; one that never ran is not counted.
    #[test]
    fn the_lists_that_ran_are_told_by_what_they_held() {
        let draw = Mark { kind: Kind::Draw, split: false, name: Arc::from("p"), ours: None, between: 0, barrier: 0, global: 0, state: 0, version: 0 };
        let mut s = Sums::default();
        sum(&mut s, &[draw, Mark::ours(LIST_END, 0)], &[100, 110, 120, 125], true, None);
        sum(&mut s, &[Mark::ours(LIST_END, BETWEEN_CLEARS | BETWEEN_BARRIERS)], &[200, 202], true, None);
        sum(&mut s, &[Mark::ours(LIST_END, 0)], &[300, 301], true, None);
        sum(&mut s, &[Mark::ours(LIST_END, BETWEEN_COPIES)], &[0, 0], true, None);
        assert_eq!(s.lists, [1, 1, 0, 1, 0, 0]);
        assert_eq!(LISTS_RUN[3], "without: clears");
        let shown = shown_of(&s, 1, 1.0, 0);
        assert_eq!(shown.lists, [1.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
    }

    #[test]
    fn pairs_add_up_by_kind_and_program() {
        let lit: Arc<str> = "MS_VS_TransformLit + PS_TexturedDeferred".into();
        let gather: Arc<str> = "CS_FinalGather".into();
        let mut s = Sums::default();
        let mark = |kind, split, name: &Arc<str>| Mark { kind, split, name: name.clone(), ours: None, between: 0, barrier: 0, global: 0, state: 0, version: 0 };
        let marks = [
            mark(Kind::Mesh, true, &lit),
            mark(Kind::Compute, false, &gather),
            mark(Kind::Mesh, true, &lit),
            mark(Kind::Compute, false, &gather),
        ];
        // 100 ticks, 300, 50, and one never written.
        let stamps = [1000, 1100, 1200, 1500, 1500, 1550, 0, 0];
        sum(&mut s, &marks, &stamps, true, None);
        assert_eq!(s.kinds, [(0, 0), (2, 150), (1, 300)]);
        assert_eq!(s.unwritten, 1);
        // 100 ticks a millisecond, over two frames; 4 commands untimed.
        let shown = shown_of(&s, 2, 100.0, 4);
        assert_eq!(shown.kinds_ms, [0.0, 0.75, 1.5]);
        assert_eq!(shown.total_ms, 2.25);
        assert_eq!((shown.split_ms, shown.split_commands), (0.75, 1.0));
        assert_eq!(shown.commands, 1.5);
        assert_eq!((shown.untimed, shown.unwritten, shown.frames), (2.0, 0.5, 2));
        // The costliest first.
        assert_eq!(shown.top, vec![(gather, Kind::Compute, 1.5, 0.5), (lit, Kind::Mesh, 0.75, 1.0)]);
        // CS_FinalGather is of the final gather's family; the mesh program of none.
        assert_eq!(shown.families[1], (FAMILIES[1].0, 1.5, 1));
        assert_eq!(shown.families[0].2 + shown.families[2].2 + shown.families[3].2, 0);
        // No work of ours timed.
        assert!(shown.ours.is_empty());
    }

    #[test]
    fn work_of_ours_adds_up_apart_from_the_titles() {
        let lit: Arc<str> = "MS_VS_TransformLit + PS_TexturedDeferred".into();
        let mut s = Sums::default();
        let marks = [
            Mark { kind: Kind::Mesh, split: false, name: lit.clone(), ours: None, between: 0, barrier: 0, global: 0, state: 0, version: 0 },
            Mark::ours("argument clamps", 0),
            Mark::ours("card copies: uploads", 0),
            Mark::ours("argument clamps", 0),
        ];
        // 100 ticks of the title's, then ours: 20, 300, 40.
        let stamps = [1000, 1100, 1100, 1120, 1200, 1500, 1500, 1540];
        sum(&mut s, &marks, &stamps, true, None);
        assert_eq!(s.kinds, [(0, 0), (1, 100), (0, 0)]);
        let shown = shown_of(&s, 2, 100.0, 0);
        // The title's alone in its sums.
        assert_eq!((shown.total_ms, shown.commands), (0.5, 0.5));
        assert_eq!(shown.top, vec![(lit, Kind::Mesh, 0.5, 0.5)]);
        // Ours by what it is, per frame, the costliest first.
        assert_eq!(shown.ours, vec![("card copies: uploads", 1.5, 0.5), ("argument clamps", 0.3, 1.0)]);
    }

    /// A command's start is told by what its list recorded before it, else
    /// by the pair before it; the cold ones are set against the warm mean.
    #[test]
    fn commands_are_told_by_how_they_started() {
        let draw = |between| Mark { kind: Kind::Mesh, split: false, name: Arc::from("p"), ours: None, between, barrier: 0, global: 0, state: 0, version: 0 };
        let marks = [
            draw(0),
            draw(0),
            draw(0),
            Mark::ours(CLAMPS, 0),
            draw(0),
            draw(BETWEEN_BARRIERS),
            draw(BETWEEN_OURS),
            draw(BETWEEN_CLEARS | BETWEEN_BARRIERS),
            Mark::ours("stand-in lighting", 0),
            draw(0),
        ];
        // The first pair never written (told, not summed); then ticks of 40
        // (warm after it), 10 (warm), the clamps' 5, 30, 25, 20, 15, ours 5,
        // and 12.
        let stamps = [0, 0, 100, 140, 140, 150, 150, 155, 155, 185, 185, 210, 210, 230, 230, 245, 245, 250, 250, 262];
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        let p = &s.programs[&Arc::<str>::from("p")];
        assert_eq!(p.starts, [(2, 50), (0, 0), (1, 30), (1, 12), (1, 25), (1, 20), (1, 15)]);
        assert_eq!(STARTS[start_of(None, 0)], "first in a list");
        assert_eq!(p.most, 40);
        // Too few warm commands to set the cold ones against.
        assert_eq!(p.cold_over(), None);
        let mut q = Program::new(Kind::Mesh);
        for _ in 0..8 {
            q.add(0, 0, 0, 0, 0, 10);
        }
        q.add(4, 0, 0, 0, 0, 25);
        q.add(1, 0, 0, 0, 0, 5);
        // 25 against a mean of 10: 15 over; 5 is under it, none.
        assert_eq!(q.cold_over(), Some(15.0));
        let shown = shown_of(&Sums { programs: [(Arc::from("q"), q)].into_iter().collect(), ..Sums::default() }, 1, 1.0, 0);
        assert_eq!(shown.detail.cold_over_ms, 15.0);
        assert_eq!(shown.detail.cold_alone_ms, 0.0);
        assert_eq!(shown.detail.starts[0], (8.0, 80.0));
        assert_eq!(shown.detail.top_over, vec![Some(15.0)]);
        // The middle of eight 10s, a 25 and a 5: the bucket of 10, at its
        // middle; the longest as it was.
        assert_eq!(shown.detail.top_spread[0][1], 1000.0 * bucket_ticks(bucket(10)));
        assert_eq!(shown.detail.top_spread[0][3], 25_000.0);
    }

    /// Quarter octaves: four buckets for each power of two.
    #[test]
    fn ticks_go_to_quarter_octaves() {
        assert_eq!([1, 2, 3, 4, 5, 6, 7, 8, 12].map(bucket), [0, 4, 6, 8, 9, 10, 11, 12, 14]);
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
        // 1000 is 1111101000: its bucket is 896 to 1024, its middle 960.
        assert_eq!(bucket_ticks(bucket(1000)), 960.0);
        let mut spread = [0u32; BUCKETS];
        spread[bucket(10)] = 9;
        spread[bucket(1000)] = 1;
        assert_eq!(quantile(&spread, 10, 0.5), bucket(10));
        assert_eq!(quantile(&spread, 10, 0.9), bucket(10));
        assert_eq!(quantile(&spread, 10, 0.95), bucket(1000));
    }

    /// Passes go to their family: lighting and rays by the title's
    /// families, shadows by name, the rest by kind.
    #[test]
    fn passes_go_to_their_family_for_the_changes() {
        assert_eq!(PASS_FAMILIES[pass_family_of("CS_ScreenProbes_ActivateRays", Kind::Compute)], "lighting and rays");
        assert_eq!(PASS_FAMILIES[pass_family_of("CS_RaytraceShadows", Kind::Compute)], "lighting and rays");
        assert_eq!(PASS_FAMILIES[pass_family_of("MS_VS_CascadeShadows_draw", Kind::Mesh)], "shadows");
        assert_eq!(PASS_FAMILIES[pass_family_of("MS_VS_TransformD + PS_DeferredTextured", Kind::Mesh)], "scene geometry (mesh draws)");
        assert_eq!(PASS_FAMILIES[pass_family_of("VS_Fullscreen + PS_Tonemap", Kind::Draw)], "other draws");
        assert_eq!(PASS_FAMILIES[pass_family_of("CS_Bloom", Kind::Compute)], "other dispatches");
    }

    /// The drains' kinds follow the reasons a call's groups drain, in
    /// their order.
    #[test]
    fn barrier_drain_kinds_follow_the_reasons() {
        let whys = crate::list::groups::Why::ALL;
        assert_eq!(usize::from(BARRIER_DRAINS) + whys.len(), BARRIER_KINDS.len());
        for (at, why) in whys.iter().enumerate() {
            assert_eq!(BARRIER_KINDS[usize::from(BARRIER_DRAINS) + at], format!("full drain: {}", why.name()));
        }
    }

    /// Commands started after the game's barriers, and the gaps before
    /// them, are summed by the barriers' kind; the warm ones are not, and
    /// what a kind's took above the warm mean is told.
    #[test]
    fn cold_starts_are_told_by_the_barriers_kind() {
        let mark = |between, barrier| Mark { kind: Kind::Draw, split: false, name: Arc::from("p"), ours: None, between, barrier, global: 0, state: 0, version: 0 };
        // (The first is first in its list; then as many warm as compared.)
        let mut marks = vec![mark(0, 0)];
        let mut stamps = vec![0, 10];
        for at in 1..=WARM_AT_LEAST {
            marks.push(mark(0, 0));
            stamps.extend([at * 10, at * 10 + 10]);
        }
        let t = (WARM_AT_LEAST + 1) * 10;
        // A precise UAV: 3 ticks of gap, 15 of command; a drain for a
        // target: 6 and 30; copies after barriers count as copies.
        marks.push(mark(BETWEEN_BARRIERS, BARRIER_PRECISE_UAV));
        stamps.extend([t + 3, t + 18]);
        marks.push(mark(BETWEEN_BARRIERS, BARRIER_DRAINS + 3));
        stamps.extend([t + 24, t + 54]);
        marks.push(mark(BETWEEN_BARRIERS | BETWEEN_COPIES, BARRIER_UAV));
        stamps.extend([t + 60, t + 70]);
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        let shown = shown_of(&s, 1, 1.0, 0);
        let b = &shown.detail.barriers;
        assert_eq!(b[usize::from(BARRIER_PRECISE_UAV)], [1.0, 15.0, 5.0, 1.0, 3.0]);
        assert_eq!(BARRIER_KINDS[usize::from(BARRIER_DRAINS + 3)], "full drain: target");
        assert_eq!(b[usize::from(BARRIER_DRAINS + 3)], [1.0, 30.0, 20.0, 1.0, 6.0]);
        assert_eq!(b[usize::from(BARRIER_UAV)], [0.0; 5]);
        assert_eq!(b[0], [0.0; 5]);
    }

    /// Cold starts after our global barriers are summed by the barrier's
    /// shape, named by what was asked and what we waited for.
    #[test]
    fn cold_starts_are_told_by_the_global_barriers_shape() {
        use crate::list::groups::{access, sync};
        let asked = Scopes {
            sync_before: sync::PIXEL_SHADING,
            sync_after: sync::VERTEX_SHADING,
            access_before: access::UNORDERED_ACCESS,
            access_after: access::SHADER_RESOURCE,
        };
        let ours = Scopes { sync_after: sync::VERTEX_SHADING | sync::COMPUTE_SHADING, ..asked };
        let (g, same) = (global_of(asked, ours), global_of(asked, asked));
        assert_eq!(global_of(asked, ours), g);
        assert_ne!(g, same);
        assert_eq!(global_name(g), "asked pixel[uav] -> vertex[srv], waited pixel[uav] -> vertex+compute[srv]");
        assert_eq!(global_name(same), "asked and waited pixel[uav] -> vertex[srv]");
        let mark = |between, global| Mark {
            kind: Kind::Draw,
            split: false,
            name: Arc::from("q"),
            ours: None,
            between,
            barrier: BARRIER_PRECISE_GLOBAL,
            global,
            state: 0,
            version: 0,
        };
        let mut marks = vec![mark(0, 0)];
        let mut stamps = vec![0, 10];
        for at in 1..=WARM_AT_LEAST {
            marks.push(mark(0, 0));
            stamps.extend([at * 10, at * 10 + 10]);
        }
        let t = (WARM_AT_LEAST + 1) * 10;
        marks.push(mark(BETWEEN_BARRIERS, g));
        stamps.extend([t + 4, t + 24]);
        marks.push(mark(BETWEEN_BARRIERS, same));
        stamps.extend([t + 25, t + 37]);
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        let shown = shown_of(&s, 1, 1.0, 0);
        assert_eq!(shown.detail.globals.len(), 2);
        assert_eq!(shown.detail.globals[0].0, global_name(g));
        assert_eq!(shown.detail.globals[0].1, [1.0, 20.0, 10.0, 1.0, 4.0]);
        assert_eq!(shown.detail.globals[1].1, [1.0, 12.0, 2.0, 1.0, 1.0]);
    }

    /// Of the pipelines summed under one name, the one that took the most
    /// time is told, with how many there were and its share.
    #[test]
    fn the_costliest_pipeline_of_a_program_is_told() {
        let mark = |version| Mark {
            kind: Kind::Mesh,
            split: false,
            name: Arc::from("v"),
            ours: None,
            between: 0,
            barrier: 0,
            global: 0,
            state: 0,
            version,
        };
        let marks = vec![mark(7), mark(9), mark(7), mark(3)];
        let stamps = vec![10, 30, 30, 70, 70, 80, 80, 90];
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        let shown = shown_of(&s, 1, 1.0, 0);
        assert_eq!(shown.detail.top_versions, vec![(9, 3, 0.5)]);
    }

    /// Cold starts after our state changes, and the gaps before them, are
    /// summed by the last change, named by its kinds.
    #[test]
    fn cold_starts_are_told_by_our_state_change() {
        let uav_to_read = state_pair(0x8, 0xC0);
        assert_eq!(state_pair_name(uav_to_read), "unordered access → any shader read");
        assert_eq!(state_pair_name(state_pair(0x80, 0x10)), "pixel shader read → depth write");
        let mark = |between, state| Mark {
            kind: Kind::Compute,
            split: false,
            name: Arc::from("s"),
            ours: None,
            between,
            barrier: 0,
            global: 0,
            state,
            version: 0,
        };
        let mut marks = vec![mark(0, 0)];
        let mut stamps = vec![0, 10];
        for at in 1..=WARM_AT_LEAST {
            marks.push(mark(0, 0));
            stamps.extend([at * 10, at * 10 + 10]);
        }
        let t = (WARM_AT_LEAST + 1) * 10;
        marks.push(mark(BETWEEN_OURS, uav_to_read));
        stamps.extend([t + 3, t + 19]);
        // (After the game's barriers too: told as those, not as ours.)
        marks.push(mark(BETWEEN_OURS | BETWEEN_BARRIERS, uav_to_read));
        stamps.extend([t + 20, t + 30]);
        let mut s = Sums::default();
        sum(&mut s, &marks, &stamps, true, None);
        let shown = shown_of(&s, 1, 1.0, 0);
        assert_eq!(shown.detail.states, vec![("unordered access → any shader read".to_string(), [1.0, 16.0, 6.0, 1.0, 3.0])]);
    }

    /// Names go to their family, the first that matches.
    #[test]
    fn programs_go_to_their_family() {
        assert_eq!(family_of("CS_ScreenProbes_ActivateRays"), Some(0));
        assert_eq!(family_of("CS_ScreenProbe_RayMiss"), Some(0));
        assert_eq!(family_of("CS_RayMiss"), Some(0));
        assert_eq!(family_of("CS_GenerateShaderBinOffsets"), Some(0));
        assert_eq!(family_of("CS_IrradianceCache_ShadowTrace_WithFar"), Some(0));
        assert_eq!(family_of("CS_Gather_Classified_19"), Some(1));
        assert_eq!(family_of("CS_GatherRaymarchedLocalLightsClassified16"), Some(1));
        assert_eq!(family_of("CS_TemporalResolve2_Opaque_FrameStatistics"), Some(2));
        assert_eq!(family_of("CS_RaytraceVBuffer_Opaque"), Some(3));
        assert_eq!(family_of("MS_VS_TransformD + PS_DeferredTextured"), None);
    }
}
