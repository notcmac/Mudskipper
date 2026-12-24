//! The timing duel (the learning plan's §5 B4, design-b4, review B §5; 2026-12-23): is variant
//! V of program P faster than the original on this PC, by enough to keep?
//!
//! For one program at a time ([`crate::tune::ACTIVE`], set by the scheduler), P's dispatches
//! switch between the original (arm A) and V (arm B) in blocks of [`BLOCK`] presented frames, in
//! the order A B B A ([`PATTERN`]). Two card timestamps go **only around P's dispatches**
//! ([`before`], [`after`]), through `Rec::quiet` so they are no work of the list's and move no
//! held barrier. A frame's value is P's whole card time in it; a block's is the median of its
//! frames 1..7 (frame 0 of a block is never used, both arms alike); a quad of four blocks gives
//! `r = ln((B1 + B2) / (A0 + A3))`, in which a drift linear across the quad cancels.
//!
//! The decision ([`decide`], [`DUEL_RULE`]): at least 43 quads (602 frames an arm used, frame 0 of
//! each block left out: the plan's "at least 600 frames for each"); the variant
//! wins if the median `r` is at most `ln(0.97)` **and** at least 4 standard errors of the median
//! from 0 (the owner's Q5: the standard error, not 4 × the MAD, which never passes a 3% gain;
//! both go to event 879/880). Faster by the ratio but not yet past 4 standard errors at 43:
//! one extension to 86. A tie keeps the original. Clearly slower stops at 12.
//!
//! The standard-error test is used only after an **A/A check** on this PC (Q5): a duel of a
//! program against a byte-identical copy of itself ([`start`] with `aa`). Until one passed
//! (not faster, `|m|` under 1%) every real duel is refused ([`Refused::NoAaCheck`]); two that
//! say "faster", find a difference or miss the 1% refuse them for the run
//! ([`Refused::AaFailed`]): the thresholds or the timestamps' placement are then wrong on this PC.
//!
//! The whole-frame confirmation ([`confirm_start`], [`CONFIRM_RULE`]): every winner on against
//! none, the same blocks (frames 3..7 of each: [`CONFIRM_LEAD`]), no timestamps at all, the
//! time between presents measured; kept only
//! if the frame is 0.5% faster and significant, else every winner of the set is dropped.
//!
//! The listing mode ([`listing_start`], review B §1.8): with no duel, on one list in 16 of
//! each frame (the parent's `chosen` rotation) a pair of timestamps around every compute
//! dispatch, from this module's own pool: the per-program card time the scheduler ranks by
//! ([`listing_take`]), in normal play, without `CMAC_CARD_TIMES`.
//!
//! Pixel programs (the learning plan's §5b, B4g; 2026-12-23): the same duel around a draw's
//! host call (`draw.rs`'s three call sites, through `State::tuned_draw`), but only in "Tune my
//! PC" ([`Refused::NotSession`]: a check or a duel of a draw spikes its frame), after an A/A check
//! of its own (a draw's stretch can hold the tail of earlier draws: the compute A/A says nothing
//! of it), and its 879/880 carry the draw bit. The listing also puts one pair around each
//! graphics bind where the pipeline changes ([`list_bind`]), named by the pixel program, with the
//! draws under it counted ([`list_drawn`]): the per-pixel-program times B6 ranks by. A program is
//! a draw's once the listing saw it bound for draws ([`is_draw_program`]).
//!
//! What a variant needs to run live: [`crate::tune::may_run_live`] (the one gate), checked at
//! [`start`] and [`confirm_start`]. The duel refuses with the card's times on
//! (`super::on()`: full marks change the card's schedule and cost) and with the tuning off
//! (on NVIDIA's cards until a tester turns `CMAC_TUNE` on: then nothing here runs, no pool is
//! made, and the hot path's cost is the scheduler's `ACTIVE` check alone).
//!
//! Black box: 879 `tuning_duel`, 880 `tuning_duel_drops`, 881 `tuning_confirm`, the metas
//! `tune.duel` and `tune.listing`. The detector `tuning_duels` (879) is the outer crate's.
//!
//! Cache: NONE. No translator code; it moves no key on either maker. No switch of its own (it
//! runs under `CMAC_TUNE`'s part).
//!
//! The call sites are the dispatch-path integration lane's (wave 3): B2's pick reads
//! [`ticket`] (or [`confirm_ticket`]); `draw.rs` calls [`before`] / [`after`] around the host
//! `Dispatch` (and [`list_before`] / [`list_after`] while [`listing`]); `host.rs` calls
//! [`close`] beside `cardzones::close`, [`landed`] in the landing loop (with `uses` counted while
//! [`active`]), and [`frame`] beside `cardzones::frame`. The list's reset is already wired:
//! `cardzones::OnList::reset` calls [`OnList::reset`] (never harvests; see there).

use super::Stamps;
use crate::host::HostList;
use crate::tune::{self, Arm, LiveUse, Ticket, VariantId};
use mudskipper_blackbox::{
    self as bb,
    payload::learning::{TuningConfirm, TuningDuel, TuningDuelDrops},
};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use windows::Win32::Graphics::Direct3D12::D3D12_QUERY_TYPE_TIMESTAMP;

// ---- the schedule and the rules ----

/// Presented frames a block.
pub(crate) const BLOCK: u32 = 8;
/// The arms of the blocks of a quad, by block index mod 4: two A, two B, symmetric.
pub(crate) const PATTERN: [Arm; 4] = [Arm::Original, Arm::Variant, Arm::Variant, Arm::Original];
/// A frame is final this many presents after it (about four flights of margin).
const FINAL_LAG: u32 = 16;
/// Frames kept open at once (more than [`FINAL_LAG`] + 1).
const RING: usize = 64;
/// A block counts with at least this many of its frames 1..7 valid.
const MIN_FRAMES_A_BLOCK: usize = 4;
/// A present interval over this many times the recent median is a hitch: its frame is spoiled.
const HITCH_FACTOR: f64 = 2.0;
/// Intervals the hitch median is of.
const INTERVALS_KEPT: usize = 32;
/// The A/A check passes under this `|m|` (1%).
const AA_MAX_GAP: f64 = 0.01;
/// Programs a confirmation holds at most.
pub(crate) const CONFIRM_MAX: usize = 24;
/// The confirmation's frames left out at the start of each block: a present interval measured
/// with the card the bottleneck carries the card work of frames still queued (up to three
/// flights), so its first frames would time the other arm. Frames 3..7 count (5, at least
/// [`MIN_FRAMES_A_BLOCK`]); the duel's card timestamps need no lead.
const CONFIRM_LEAD: u32 = 3;
/// The duel's frames are abandoned past this many times what the quads need.
const DROP_LIMIT: u32 = 3;

/// Timestamps a list's heap holds (pairs: half): one pool for the duel and the listing.
const STAMPS_A_LIST: u32 = 512;
/// Heaps made at a start, never on a recording thread.
const POOL: usize = 32;
/// The listing times one list in so many (the parent's `chosen`).
const LISTING_EVERY: u64 = 16;

/// A decision rule ([`decide`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rule {
    /// Quads before a win or a tie is decided.
    pub min_quads: usize,
    /// Quads of the one extension (= `min_quads`: none).
    pub extend_to: usize,
    /// Quads from which a clearly slower variant stops (`usize::MAX`: never).
    pub early: usize,
    /// The largest `ln(ratio)` that wins.
    pub win: f64,
    /// Standard errors `|m|` must reach.
    pub z: f64,
}

/// The duel: 3% faster (`ln 0.97`) and 4 standard errors, 43 quads (7 frames of each block
/// used: 602 frames an arm, the plan's 600; design-b4's 38 counted the frame left out), once to
/// 86.
pub(crate) const DUEL_RULE: Rule =
    Rule { min_quads: 43, extend_to: 86, early: 12, win: -0.030_459_207_484_708_574, z: 4.0 };
/// The confirmation: 0.5% faster (`ln 0.995`) and 4 standard errors, 43 quads, no extension.
pub(crate) const CONFIRM_RULE: Rule =
    Rule { min_quads: 43, extend_to: 43, early: usize::MAX, win: -0.005_012_541_823_544_286, z: 4.0 };

/// The arm of block `block`.
#[inline(always)]
pub(crate) const fn arm_of(block: u32) -> Arm {
    PATTERN[(block % 4) as usize]
}

/// The state word for duel frame `frame`: the frame (high 32 bits) and `(block << 1) | arm`,
/// the block derived from the frame, so one load gives the pick's arm, the tag's block and its
/// frame together (design-b4 §4.3).
const fn state_word(frame: u32) -> u64 {
    let block = frame / BLOCK;
    (frame as u64) << 32 | (block as u64) << 1 | arm_of(block) as u64
}

/// The ticket of state word `word`.
const fn ticket_of(word: u64) -> Ticket {
    let low = word as u32;
    let arm = if low & 1 == 0 { Arm::Original } else { Arm::Variant };
    Ticket::new(low >> 1, arm, (word >> 32) as u32)
}

// ---- statistics (pure) ----

/// The median of `v` (sorted in place); `None` for none.
pub(crate) fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_unstable_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
}

/// The median and the median absolute deviation of `v`.
pub(crate) fn median_and_mad(v: &[f64]) -> Option<(f64, f64)> {
    let mut a = v.to_vec();
    let m = median(&mut a)?;
    let mut d: Vec<f64> = v.iter().map(|x| (x - m).abs()).collect();
    Some((m, median(&mut d)?))
}

/// What the quads say so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stats {
    /// The median `ln(B/A)`.
    pub m: f64,
    pub mad: f64,
    /// The standard error of the median, from the MAD: `1.2533 · 1.4826 · mad / √n`.
    pub se: f64,
    pub n: usize,
}

pub(crate) fn stats(r: &[f64]) -> Option<Stats> {
    let (m, mad) = median_and_mad(r)?;
    let se = 1.2533 * 1.4826 * mad / (r.len() as f64).sqrt();
    Some(Stats { m, mad, se, n: r.len() })
}

/// A rule's answer after a new quad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// More quads.
    Wait,
    /// Won by the ratio but not yet significant at the minimum: on to the extension.
    Extend,
    Faster,
    /// A tie or less than the win: the original stays.
    NotFaster,
    Slower,
    /// Won by the ratio, never significant.
    Inconclusive,
}

/// The decision over quads `r` by `rule`: decided at the minimum and at the extension's end
/// only (no peeking between), with the early stop of a clearly slower variant.
pub(crate) fn decide(r: &[f64], rule: &Rule) -> (Decision, Option<Stats>) {
    let Some(s) = stats(r) else { return (Decision::Wait, None) };
    let n = s.n;
    let sig = s.se.is_finite() && s.m.abs() >= rule.z * s.se;
    let win = s.m <= rule.win;
    // (Clearly slower: by the win's margin too, as the early stop looks at every quad from
    // `early` on: with the test alone, an A/A check stopped as slower 4 times in 200.)
    let slower = sig && s.m >= -rule.win;
    if n < rule.min_quads {
        return (if n >= rule.early && slower { Decision::Slower } else { Decision::Wait }, Some(s));
    }
    let d = if n == rule.min_quads && n < rule.extend_to {
        match (win, sig) {
            (true, true) => Decision::Faster,
            (true, false) => Decision::Extend,
            (false, _) if slower && n >= rule.early => Decision::Slower,
            (false, _) => Decision::NotFaster,
        }
    } else if n < rule.extend_to {
        if slower && n >= rule.early { Decision::Slower } else { Decision::Wait }
    } else {
        match (win, sig) {
            (true, true) => Decision::Faster,
            (true, false) => Decision::Inconclusive,
            (false, _) if slower && n >= rule.early => Decision::Slower,
            (false, _) => Decision::NotFaster,
        }
    };
    (d, Some(s))
}

/// Card ticks to ns at `hz` (the queue's timestamp frequency); `None` without one.
pub(crate) fn ticks_to_ns(ticks: u64, hz: u64) -> Option<f64> {
    (hz != 0).then(|| ticks as f64 * 1e9 / hz as f64)
}

// ---- blocks and quads (shared by the duel and the confirmation) ----

/// The frames of the open block, the four blocks of the open quad, and the closed quads.
#[derive(Debug, Default)]
struct Quads {
    block_frames: Vec<f64>,
    quad_blocks: [Option<(f64, u32)>; 4],
    quads: Vec<f64>,
    a_vals: Vec<f64>,
    b_vals: Vec<f64>,
    /// Valid frames in the quads kept, by arm.
    frames_used: [u32; 2],
}

impl Quads {
    /// Ends block `block`: its value, and the quad's when it is the fourth. True when a quad
    /// was kept.
    fn end_block(&mut self, block: u32) -> bool {
        let mut vals = std::mem::take(&mut self.block_frames);
        let count = vals.len();
        let value = if count >= MIN_FRAMES_A_BLOCK { median(&mut vals).map(|v| (v, count as u32)) } else { None };
        self.quad_blocks[(block % 4) as usize] = value;
        if block % 4 != 3 {
            return false;
        }
        let q = std::mem::take(&mut self.quad_blocks);
        let [Some(a0), Some(b1), Some(b2), Some(a3)] = q else { return false };
        let (a, b) = (a0.0 + a3.0, b1.0 + b2.0);
        let positive = a > 0.0 && b > 0.0;
        if !positive {
            return false;
        }
        self.quads.push((b / a).ln());
        self.a_vals.extend([a0.0, a3.0]);
        self.b_vals.extend([b1.0, b2.0]);
        self.frames_used[0] += a0.1 + a3.1;
        self.frames_used[1] += b1.1 + b2.1;
        true
    }

    fn arm_medians(&self) -> (f64, f64) {
        let mut a = self.a_vals.clone();
        let mut b = self.b_vals.clone();
        (median(&mut a).unwrap_or(0.0), median(&mut b).unwrap_or(0.0))
    }
}

/// Recent present intervals, for the hitch rule.
#[derive(Debug, Default)]
struct Hitches {
    recent: VecDeque<f64>,
}

impl Hitches {
    /// Whether `x` is a hitch against the recent median (with 8 or more kept); kept either way.
    fn is_hitch(&mut self, x: f64) -> bool {
        let mut v: Vec<f64> = self.recent.iter().copied().collect();
        let hitch = v.len() >= 8 && median(&mut v).is_some_and(|m| x > HITCH_FACTOR * m);
        self.recent.push_back(x);
        if self.recent.len() > INTERVALS_KEPT {
            self.recent.pop_front();
        }
        hitch
    }
}

// ---- the duel ----

/// One frame of the program under test.
#[derive(Clone, Copy, Debug, Default)]
struct FrameAcc {
    frame: u32,
    used: bool,
    /// Pairs recorded for it, and landed.
    expected: u32,
    landed: u32,
    ns: u64,
    spoiled: bool,
    overflowed: bool,
    repeated: bool,
    mixed: bool,
}

/// Frames dropped, by reason (event 880).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Drops {
    /// Pairs recorded and not all landed (a list that landed nothing, a reset first).
    pub incomplete: u32,
    /// Spoiled: a check of the exactness, a scene break, a menu, a hitch, a bad pair.
    pub spoiled: u32,
    /// A list its flight ran twice.
    pub repeated: u32,
    /// No room for a pair (the pool or the list's heap full).
    pub overflowed: u32,
    /// A ticket whose arm is not its block's.
    pub mixed: u32,
}

impl Drops {
    fn total(&self) -> u32 {
        self.incomplete + self.spoiled + self.repeated + self.overflowed + self.mixed
    }
}

/// Why a duel ended before its verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Abort {
    /// The exactness check found a difference mid-duel.
    Different,
    /// The card or the compiler crashed (the crash watch).
    #[allow(dead_code)] // (No crash watch feeds a running duel in v1: a lost compile is refused in `pipeline::make`.)
    Crash,
    /// Too few valid quads after [`DROP_LIMIT`] times the frames needed.
    TooManyDrops,
    /// Stopped by the scheduler (the program changed, the run ends).
    Stopped,
}

/// A duel's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Keep V (seen on the graphics queue only).
    Faster,
    /// Faster alone, but it ran on the title's compute queue: needs a confirmation of its own
    /// ("Tune my PC"; in play it waits, review B §5.4).
    Nominated,
    NotFaster,
    Slower,
    Inconclusive,
    Aborted(Abort),
}

impl Outcome {
    /// Its code in event 879 (`DUEL_RESULTS`; 5 and above: aborts).
    pub(crate) const fn code(self) -> u8 {
        match self {
            Outcome::Faster => 0,
            Outcome::Nominated => 1,
            Outcome::NotFaster => 2,
            Outcome::Slower => 3,
            Outcome::Inconclusive => 4,
            Outcome::Aborted(Abort::Different) => 5,
            Outcome::Aborted(Abort::Crash) => 6,
            Outcome::Aborted(Abort::TooManyDrops) => 7,
            Outcome::Aborted(Abort::Stopped) => 8,
        }
    }

    pub(crate) const fn words(self) -> &'static str {
        match self {
            Outcome::Faster => "faster",
            Outcome::Nominated => "faster alone, on the compute queue: nominated",
            Outcome::NotFaster => "not faster",
            Outcome::Slower => "slower",
            Outcome::Inconclusive => "inconclusive",
            Outcome::Aborted(Abort::Different) => "aborted: a difference",
            Outcome::Aborted(Abort::Crash) => "aborted: a crash",
            Outcome::Aborted(Abort::TooManyDrops) => "aborted: too many frames dropped",
            Outcome::Aborted(Abort::Stopped) => "stopped",
        }
    }
}

/// A finished duel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Verdict {
    pub program: u64,
    /// The sibling dueled (1..=3) and what it is.
    pub sibling: u8,
    pub variant: VariantId,
    /// An A/A check (the sibling a copy of the original).
    pub aa: bool,
    pub outcome: Outcome,
    /// The arms' median block values, ns.
    pub a_ns: f64,
    pub b_ns: f64,
    pub stats: Stats,
    pub frames_used: [u32; 2],
    pub drops: Drops,
    /// Queues the program's pairs landed on: bit 0 graphics, bit 1 the title's compute.
    pub queues_seen: u8,
    /// Frames the duel ran.
    pub frames: u32,
    /// A pixel program's duel (its pairs went around draws).
    pub draw: bool,
}

impl Verdict {
    /// What an A/A check says of this PC: passed (`Some(true)`), failed, or nothing.
    /// Inconclusive (a gap of 3% or more, never significant) and a difference found mid-check
    /// are failures by the module's rule; a crash, too many drops or a stop say nothing.
    fn aa_result(&self) -> Option<bool> {
        if !self.aa {
            return None;
        }
        match self.outcome {
            Outcome::Faster | Outcome::Nominated | Outcome::Slower | Outcome::Inconclusive => Some(false),
            Outcome::Aborted(Abort::Different) => Some(false),
            Outcome::NotFaster => Some(self.stats.m.abs() < AA_MAX_GAP),
            Outcome::Aborted(Abort::Crash | Abort::TooManyDrops | Abort::Stopped) => None,
        }
    }
}

/// The duel's bookkeeping: plain numbers, no clock and no card (the tests build their own).
#[derive(Debug)]
pub(crate) struct Duel {
    program: u64,
    sibling: u8,
    variant: VariantId,
    aa: bool,
    rule: Rule,
    frames: [FrameAcc; RING],
    /// The frame recording now (dispatches' tickets carry it).
    at: u32,
    /// Frames below this are final.
    finalized: u32,
    q: Quads,
    queues_seen: u8,
    drops: Drops,
    extended: bool,
    hitches: Hitches,
    /// This duel's own number (never 0): its pairs carry it, so pairs of an earlier duel still in
    /// flight never land in this one ([`harvest`]).
    id: u32,
    /// A pixel program's duel.
    draw: bool,
}

/// The next duel's [`Duel::id`].
static NEXT_DUEL: AtomicU32 = AtomicU32::new(1);

impl Duel {
    fn new(program: u64, sibling: u8, variant: VariantId, aa: bool, rule: Rule) -> Self {
        Duel {
            id: NEXT_DUEL.fetch_add(1, Relaxed).max(1),
            program,
            sibling,
            variant,
            aa,
            rule,
            frames: [FrameAcc::default(); RING],
            at: 0,
            finalized: 0,
            q: Quads::default(),
            queues_seen: 0,
            drops: Drops::default(),
            extended: false,
            hitches: Hitches::default(),
            draw: false,
        }
    }

    /// Frame `f`'s record, if it is still open.
    fn slot(&mut self, f: u32) -> Option<&mut FrameAcc> {
        if f < self.finalized || f > self.at {
            return None;
        }
        let s = &mut self.frames[f as usize % RING];
        if !s.used || s.frame != f {
            *s = FrameAcc { frame: f, used: true, ..FrameAcc::default() };
        }
        Some(s)
    }

    /// A pair recorded for ticket `t` (`room`: its timestamps were written).
    fn recorded(&mut self, t: Ticket, room: bool) {
        let mixed = t.block() != t.frame() / BLOCK || t.arm() != arm_of(t.block());
        if let Some(s) = self.slot(t.frame()) {
            s.expected += 1;
            s.overflowed |= !room;
            s.mixed |= mixed;
        }
    }

    /// A pair of frame `frame` landed: `ns` (`None`: unreadable, the frame is spoiled), on
    /// `queue` (`None`: not known).
    fn landed(&mut self, frame: u32, ns: Option<f64>, queue: Option<usize>, repeated: bool) {
        if let Some(q) = queue {
            self.queues_seen |= 1 << q.min(1);
        }
        let Some(s) = self.slot(frame) else { return };
        s.landed += 1;
        match ns {
            _ if repeated => s.repeated = true,
            Some(ns) => s.ns += ns.round() as u64,
            None => s.spoiled = true,
        }
    }

    fn spoil(&mut self, frame: u32) {
        if let Some(s) = self.slot(frame) {
            s.spoiled = true;
        }
    }

    /// Frame `f` is final: into its block, and the block into its quad. True when a quad was
    /// kept.
    fn finalize(&mut self, f: u32) -> bool {
        let i = f as usize % RING;
        let acc = if self.frames[i].used && self.frames[i].frame == f { std::mem::take(&mut self.frames[i]) } else { FrameAcc::default() };
        let pos = f % BLOCK;
        // (Frames where the program did not run are absent, not zeros.)
        if pos != 0 && acc.expected > 0 {
            let d = &mut self.drops;
            if acc.spoiled {
                d.spoiled += 1;
            } else if acc.overflowed {
                d.overflowed += 1;
            } else if acc.repeated {
                d.repeated += 1;
            } else if acc.mixed {
                d.mixed += 1;
            } else if acc.landed != acc.expected {
                d.incomplete += 1;
            } else {
                self.q.block_frames.push(acc.ns as f64);
            }
        }
        pos == BLOCK - 1 && self.q.end_block(f / BLOCK)
    }

    /// At a present: the interval of the frame that ends (µs; `None`: not known), then the
    /// next frame begins. The verdict once the rule decides.
    fn present(&mut self, interval_us: Option<f64>) -> Option<Verdict> {
        if let Some(x) = interval_us
            && self.hitches.is_hitch(x)
        {
            self.spoil(self.at);
        }
        self.at += 1;
        while self.finalized + FINAL_LAG <= self.at {
            let f = self.finalized;
            self.finalized += 1;
            if self.finalize(f) {
                let (d, s) = decide(&self.q.quads, &self.rule);
                let outcome = match d {
                    Decision::Wait => None,
                    Decision::Extend => {
                        self.extended = true;
                        None
                    }
                    Decision::Faster if self.queues_seen & 2 != 0 => Some(Outcome::Nominated),
                    Decision::Faster => Some(Outcome::Faster),
                    Decision::NotFaster => Some(Outcome::NotFaster),
                    Decision::Slower => Some(Outcome::Slower),
                    Decision::Inconclusive => Some(Outcome::Inconclusive),
                };
                if let Some(o) = outcome {
                    return Some(self.verdict(o, s));
                }
            }
        }
        let need = if self.extended { self.rule.extend_to } else { self.rule.min_quads };
        let frames_needed = need as u64 * 4 * u64::from(BLOCK);
        if u64::from(self.at) > u64::from(DROP_LIMIT) * frames_needed && self.q.quads.len() < need {
            let o = if self.extended { Outcome::Inconclusive } else { Outcome::Aborted(Abort::TooManyDrops) };
            return Some(self.verdict(o, stats(&self.q.quads)));
        }
        None
    }

    fn verdict(&self, outcome: Outcome, s: Option<Stats>) -> Verdict {
        let (a_ns, b_ns) = self.q.arm_medians();
        Verdict {
            program: self.program,
            sibling: self.sibling,
            variant: self.variant,
            aa: self.aa,
            outcome,
            a_ns,
            b_ns,
            stats: s.unwrap_or_default(),
            frames_used: self.q.frames_used,
            drops: self.drops,
            queues_seen: self.queues_seen,
            frames: self.at,
            draw: self.draw,
        }
    }
}

// ---- the whole-frame confirmation ----

/// A confirmation's result (event 881's codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfirmOutcome {
    /// The frame is faster with the winners: they may be adopted.
    Kept = 0,
    /// Not faster: every winner of the set is dropped.
    Dropped = 1,
    /// Faster by the ratio, never significant: not adopted (a tie keeps the original).
    Inconclusive = 2,
    /// The frames were not limited by the card: put off to "Tune my PC".
    Postponed = 3,
}

/// A finished confirmation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ConfirmVerdict {
    pub outcome: ConfirmOutcome,
    /// The median frame interval without the winners and with them, µs.
    pub without_us: f64,
    pub with_us: f64,
    pub stats: Stats,
    /// (program, sibling) of the set.
    pub set: Vec<(u64, u8)>,
}

#[derive(Debug)]
struct Confirm {
    set: Vec<(u64, u8)>,
    at: u32,
    spoil_now: bool,
    q: Quads,
    hitches: Hitches,
    dropped: u32,
}

impl Confirm {
    fn new(set: Vec<(u64, u8)>) -> Self {
        Confirm { set, at: 0, spoil_now: false, q: Quads::default(), hitches: Hitches::default(), dropped: 0 }
    }

    /// At a present: the interval of the frame that ends, µs. Only frames from
    /// [`CONFIRM_LEAD`] on in their block count.
    fn present(&mut self, interval_us: f64) -> Option<ConfirmVerdict> {
        let pos = self.at % BLOCK;
        let hitch = self.hitches.is_hitch(interval_us);
        let spoiled = std::mem::take(&mut self.spoil_now) || hitch;
        if pos >= CONFIRM_LEAD {
            if spoiled {
                self.dropped += 1;
            } else {
                self.q.block_frames.push(interval_us);
            }
        }
        let block = self.at / BLOCK;
        self.at += 1;
        if pos == BLOCK - 1 && self.q.end_block(block) {
            let (d, s) = decide(&self.q.quads, &CONFIRM_RULE);
            let outcome = match d {
                Decision::Wait | Decision::Extend => None,
                Decision::Faster => Some(ConfirmOutcome::Kept),
                Decision::Inconclusive => Some(ConfirmOutcome::Inconclusive),
                Decision::NotFaster | Decision::Slower => Some(ConfirmOutcome::Dropped),
            };
            if let Some(o) = outcome {
                return Some(self.verdict(o, s));
            }
        }
        let frames_needed = CONFIRM_RULE.min_quads as u64 * 4 * u64::from(BLOCK);
        if u64::from(self.at) > u64::from(DROP_LIMIT) * frames_needed {
            return Some(self.verdict(ConfirmOutcome::Inconclusive, stats(&self.q.quads)));
        }
        None
    }

    fn verdict(&self, outcome: ConfirmOutcome, s: Option<Stats>) -> ConfirmVerdict {
        let (without_us, with_us) = self.q.arm_medians();
        ConfirmVerdict { outcome, without_us, with_us, stats: s.unwrap_or_default(), set: self.set.clone() }
    }
}

// ---- the process-wide state the hot path reads ----

const IDLE: u8 = 0;
const LISTING: u8 = 1;
const DUELING: u8 = 2;
const CONFIRMING: u8 = 3;

/// What runs: [`IDLE`], [`LISTING`], [`DUELING`] or [`CONFIRMING`]. One `Relaxed` load.
static MODE: AtomicU8 = AtomicU8::new(IDLE);
/// The duel's or confirmation's frame and block ([`state_word`]). Written only at a present.
static STATE: AtomicU64 = AtomicU64::new(0);
/// The confirmation's programs (0: none).
static CONFIRM_SET: [AtomicU64; CONFIRM_MAX] = [const { AtomicU64::new(0) }; CONFIRM_MAX];
/// The A/A check on this PC: 0 not yet, 1 passed, 2 failed; for dispatches, and (§5b) apart
/// for draws ([`AA_DRAWS`]), whose stretch is another thing to time.
static AA: AtomicU8 = AtomicU8::new(0);
static AA_DRAWS: AtomicU8 = AtomicU8::new(0);
const AA_PASSED: u8 = 1;
const AA_FAILED: u8 = 2;
/// A/A checks that did not pass in this run, and how many make the PC failed.
static AA_FAILS: AtomicU8 = AtomicU8::new(0);
static AA_FAILS_DRAWS: AtomicU8 = AtomicU8::new(0);
const AA_TRIES: u8 = 2;

/// The A/A state and failures of one kind.
fn aa_of(draw: bool) -> (&'static AtomicU8, &'static AtomicU8) {
    if draw { (&AA_DRAWS, &AA_FAILS_DRAWS) } else { (&AA, &AA_FAILS) }
}

static DUEL: Mutex<Option<Duel>> = Mutex::new(None);
static CONFIRM: Mutex<Option<Confirm>> = Mutex::new(None);
static DONE: Mutex<Option<Verdict>> = Mutex::new(None);
static CONFIRMED: Mutex<Option<ConfirmVerdict>> = Mutex::new(None);

/// The queues' timestamp frequencies (`Host::queue_clock`), read at a start.
static HZ: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Presents counted while something runs (the listing's rotation).
static PRESENTS: AtomicU64 = AtomicU64::new(0);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a duel, a confirmation or the listing runs (the landing loop then counts a
/// flight's uses of each list, for [`landed`]'s `repeated`).
#[inline(always)]
pub(crate) fn active() -> bool {
    MODE.load(Relaxed) != IDLE
}

/// The ticket of a dispatch of `program` while it is dueled, from one read: B2's pick binds
/// `t.arm()`'s pipeline and hands `t` to [`before`]. `None` otherwise (the program's slot).
#[inline(always)]
pub(crate) fn ticket(program: u64) -> Option<Ticket> {
    if MODE.load(Relaxed) != DUELING {
        return None;
    }
    ticket_from(tune::ACTIVE.load(Relaxed), STATE.load(Relaxed), program)
}

/// [`ticket`]'s rule: only the program the scheduler set active.
fn ticket_from(active: u64, word: u64, program: u64) -> Option<Ticket> {
    (program != 0 && active == program).then(|| ticket_of(word))
}

/// The arm of a dispatch of `program` while a confirmation holds it (no timestamps: never
/// hand this ticket to [`before`], which ignores it anyway).
#[inline]
pub(crate) fn confirm_ticket(program: u64) -> Option<Ticket> {
    if MODE.load(Relaxed) != CONFIRMING || program == 0 {
        return None;
    }
    CONFIRM_SET.iter().any(|p| p.load(Relaxed) == program).then(|| ticket_of(STATE.load(Relaxed)))
}

// ---- starting and stopping ----

/// Why a start was refused (the meta `tune.duel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The tuning is off on this card (`CMAC_TUNE`; NVIDIA's until tested).
    TuneOff,
    /// A duel or a confirmation runs.
    Busy,
    /// The card's times are on: their marks would change the schedule and the cost.
    CardTimesOn,
    /// Not the scheduler's active program, or none.
    NotActive,
    /// A sibling index out of 1..=3.
    NoSibling,
    /// The one gate said no (`tune::may_run_live`): not proved exact.
    NotLive,
    /// No A/A check passed on this PC yet: real duels wait for one (Q5).
    NoAaCheck,
    /// The A/A check failed: no real duel this run.
    AaFailed,
    /// An empty or too large confirmation set.
    BadSet,
    /// The frames are not limited by the card: the confirmation is put off.
    NotCardBound,
    /// A pixel program outside "Tune my PC" (§5b: a draw's duel and checks run only there).
    NotSession,
}

impl Refused {
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Refused::TuneOff => "tuning off",
            Refused::Busy => "busy",
            Refused::CardTimesOn => "card times on",
            Refused::NotActive => "not the active program",
            Refused::NoSibling => "no such sibling",
            Refused::NotLive => "variant not proved",
            Refused::NoAaCheck => "no A/A check yet",
            Refused::AaFailed => "the A/A check failed",
            Refused::BadSet => "bad set",
            Refused::NotCardBound => "not card-bound",
            Refused::NotSession => "a draw outside Tune my PC",
        }
    }
}

/// What a start is judged on (all read before, so the rule is pure).
#[derive(Clone, Copy, Debug)]
struct Ask {
    tune_on: bool,
    mode: u8,
    card_times: bool,
    active: u64,
    program: u64,
    sibling: u8,
    live: bool,
    aa: bool,
    aa_state: u8,
    /// A pixel program's duel, and whether the run is "Tune my PC".
    draw: bool,
    session: bool,
}

fn refusal(a: Ask) -> Option<Refused> {
    Some(if !a.tune_on {
        Refused::TuneOff
    } else if a.draw && !a.session {
        Refused::NotSession
    } else if a.mode == DUELING || a.mode == CONFIRMING {
        Refused::Busy
    } else if a.card_times {
        Refused::CardTimesOn
    } else if a.program == 0 || a.active != a.program {
        Refused::NotActive
    } else if !(1..=3).contains(&a.sibling) {
        Refused::NoSibling
    } else if !a.live {
        Refused::NotLive
    } else if !a.aa && a.aa_state == AA_FAILED {
        Refused::AaFailed
    } else if !a.aa && a.aa_state != AA_PASSED {
        Refused::NoAaCheck
    } else {
        return None;
    })
}

/// B6: duels `program` (the scheduler's [`tune::ACTIVE`]) against its sibling `sibling`
/// (1..=3), which is `variant`. `aa`: the sibling is a byte-identical copy of the original,
/// the A/A check (Q5). Ends any listing. Fills the stamp pool here, never on a recording thread.
pub(crate) fn start(program: u64, sibling: u8, variant: VariantId, aa: bool) -> Result<(), Refused> {
    let mut g = lock(&DUEL);
    let draw = is_draw_program(program);
    let ask = Ask {
        tune_on: tune::on(),
        mode: MODE.load(Relaxed),
        card_times: super::on(),
        active: tune::ACTIVE.load(Relaxed),
        program,
        sibling,
        live: tune::may_run_live(program, variant, LiveUse::DuelArm),
        aa,
        aa_state: aa_of(draw).0.load(Relaxed),
        draw,
        session: tune::mode() == tune::Mode::Session,
    };
    if let Some(r) = refusal(ask) {
        meta("tune.duel", &format!("refused {program:016x}: {}", r.words()));
        return Err(r);
    }
    // (A listing ends here, with its "off" written: its sums stay for `listing_take`.)
    end_listing("off (a duel started)");
    fill_pool();
    read_clocks();
    let mut d = Duel::new(program, sibling, variant, aa, DUEL_RULE);
    d.draw = draw;
    *g = Some(d);
    STATE.store(state_word(0), Relaxed);
    MODE.store(DUELING, Relaxed);
    tracing::info!(program = format!("{program:016x}"), sibling, variant = format!("{:016x}", variant.pack()), aa, draw, "tuning duel: started");
    meta("tune.duel", &format!("running {program:016x} sibling {sibling}{}", if aa { " (A/A)" } else { "" }));
    Ok(())
}

/// Ends the duel at once (the exactness check's difference, the crash watch, the scheduler):
/// the arm goes back to the program's slot first, then the verdict is `Aborted(why)`.
pub(crate) fn stop(why: Abort) {
    let mut g = lock(&DUEL);
    if MODE.load(Relaxed) == DUELING {
        MODE.store(IDLE, Relaxed);
    }
    if let Some(d) = g.take() {
        let v = d.verdict(Outcome::Aborted(why), stats(&d.q.quads));
        drop(g);
        finished(v);
    }
}

/// B6: the finished duel's verdict, once.
pub(crate) fn poll() -> Option<Verdict> {
    lock(&DONE).take()
}

/// The A/A check's state saved from an earlier run (B5's file): `true` passed, `false` failed.
/// A failure refuses real duels for its own run only: a saved one is not a failure of this run
/// but one strike of it ([`aa_loaded`]), so the check runs again, a pass clears it, and one more
/// failure marks this run failed.
#[allow(dead_code)] // (`tuning.bin` keeps no A/A result yet: each run checks once; wave 4.)
pub(crate) fn aa_known(passed: bool) {
    let (state, fails) = aa_loaded(passed);
    AA.store(state, Relaxed);
    AA_FAILS.store(fails, Relaxed);
}

/// Whether the A/A check of `program`'s kind passed on this PC: the draws' own for a pixel
/// program (§5b), else [`aa_passed`]'s. B2's driver asks this before a duel of `program`.
pub(crate) fn aa_passed_for(program: u64) -> bool {
    aa_of(is_draw_program(program)).0.load(Relaxed) == AA_PASSED
}

/// The A/A state and this run's failures from a saved result ([`aa_known`]).
const fn aa_loaded(passed: bool) -> (u8, u8) {
    if passed { (AA_PASSED, 0) } else { (0, AA_TRIES - 1) }
}

/// The A/A state and this run's failures after one A/A verdict (`passed`), from `state` and
/// `fails`. (One failure may be chance (about 1 in 200 under heavy noise): it is run once more.
/// A second stays for the run, and a later pass does not undo it.)
const fn aa_after(state: u8, fails: u8, passed: bool) -> (u8, u8) {
    if !passed {
        let fails = fails.saturating_add(1);
        (if fails >= AA_TRIES { AA_FAILED } else { state }, fails)
    } else if state != AA_FAILED {
        (AA_PASSED, fails)
    } else {
        (state, fails)
    }
}

/// Whether the A/A check passed on this PC (in this run or a saved one).
pub(crate) fn aa_passed() -> bool {
    AA.load(Relaxed) == AA_PASSED
}

fn finished(v: Verdict) {
    if let Some(passed) = v.aa_result() {
        // (One duel runs at a time, so its verdict is the only writer here.)
        let (aa, aa_fails) = aa_of(v.draw);
        let (state, fails) = aa_after(aa.load(Relaxed), aa_fails.load(Relaxed), passed);
        aa.store(state, Relaxed);
        aa_fails.store(fails, Relaxed);
    }
    if MODE.load(Relaxed) == IDLE {
        close_pool();
    }
    note_duel(&v);
    *lock(&DONE) = Some(v);
}

/// B6: confirms the set `set` (program, sibling, variant) as a whole: every one on its
/// sibling against none. `card_bound`: the frames are limited by the card (no cap, no
/// frame generation counted); without it the confirmation is put off (event 881, postponed).
pub(crate) fn confirm_start(set: &[(u64, u8, VariantId)], card_bound: bool) -> Result<(), Refused> {
    let mut g = lock(&CONFIRM);
    let mode = MODE.load(Relaxed);
    let refused = if !tune::on() {
        Some(Refused::TuneOff)
    } else if mode == DUELING || mode == CONFIRMING {
        Some(Refused::Busy)
    } else if set.is_empty() || set.len() > CONFIRM_MAX || set.iter().any(|s| s.0 == 0 || !(1..=3).contains(&s.1)) {
        Some(Refused::BadSet)
    } else if !set.iter().all(|&(p, _, v)| tune::may_run_live(p, v, LiveUse::ConfirmArm)) {
        Some(Refused::NotLive)
    } else if !card_bound {
        Some(Refused::NotCardBound)
    } else {
        None
    };
    if let Some(r) = refused {
        if r == Refused::NotCardBound {
            let v = ConfirmVerdict {
                outcome: ConfirmOutcome::Postponed,
                without_us: 0.0,
                with_us: 0.0,
                stats: Stats::default(),
                set: set.iter().map(|s| (s.0, s.1)).collect(),
            };
            note_confirm(&v);
            *lock(&CONFIRMED) = Some(v);
        }
        meta("tune.duel", &format!("confirmation refused: {}", r.words()));
        return Err(r);
    }
    // (A confirmation takes no timestamps: the listing's pool goes with it.)
    if end_listing("off (a confirmation started)") {
        close_pool();
    }
    for (i, slot) in CONFIRM_SET.iter().enumerate() {
        slot.store(set.get(i).map_or(0, |s| s.0), Relaxed);
    }
    *g = Some(Confirm::new(set.iter().map(|s| (s.0, s.1)).collect()));
    STATE.store(state_word(0), Relaxed);
    MODE.store(CONFIRMING, Relaxed);
    meta("tune.duel", &format!("confirming {} programs", set.len()));
    Ok(())
}

/// B6: the finished confirmation's verdict, once.
pub(crate) fn confirm_poll() -> Option<ConfirmVerdict> {
    lock(&CONFIRMED).take()
}

/// Ends a confirmation with nothing kept (inconclusive).
#[allow(dead_code)] // (No early stop is wired in v1: a confirmation runs to its verdict.)
pub(crate) fn confirm_stop() {
    let mut g = lock(&CONFIRM);
    if MODE.load(Relaxed) == CONFIRMING {
        MODE.store(IDLE, Relaxed);
    }
    if let Some(c) = g.take() {
        let v = c.verdict(ConfirmOutcome::Inconclusive, stats(&c.q.quads));
        drop(g);
        confirm_finished(v);
    }
}

fn confirm_finished(v: ConfirmVerdict) {
    for slot in &CONFIRM_SET {
        slot.store(0, Relaxed);
    }
    note_confirm(&v);
    *lock(&CONFIRMED) = Some(v);
}

/// Spoils the frame recording now (B3's shadow check of this frame, a scene break, a menu):
/// it is dropped from the duel or the confirmation.
pub(crate) fn spoil_now() {
    match MODE.load(Relaxed) {
        DUELING => {
            if let Some(d) = lock(&DUEL).as_mut() {
                d.spoil(d.at);
            }
        }
        CONFIRMING => {
            if let Some(c) = lock(&CONFIRM).as_mut() {
                c.spoil_now = true;
            }
        }
        _ => {}
    }
}

/// At each presented frame (beside `cardzones::frame`), with the time since the last present:
/// the next frame and block, the frames that became final, the verdict when it comes. One load
/// with nothing running.
pub(crate) fn frame(interval: Duration) {
    match MODE.load(Relaxed) {
        IDLE => {}
        LISTING => {
            PRESENTS.fetch_add(1, Relaxed);
            LISTING_FRAMES.fetch_add(1, Relaxed);
        }
        DUELING => {
            PRESENTS.fetch_add(1, Relaxed);
            let mut g = lock(&DUEL);
            let Some(d) = g.as_mut() else { return };
            let v = d.present(Some(interval.as_secs_f64() * 1e6));
            STATE.store(state_word(d.at), Relaxed);
            if let Some(v) = v {
                MODE.store(IDLE, Relaxed);
                *g = None;
                drop(g);
                finished(v);
            }
        }
        CONFIRMING => {
            PRESENTS.fetch_add(1, Relaxed);
            let mut g = lock(&CONFIRM);
            let Some(c) = g.as_mut() else { return };
            let v = c.present(interval.as_secs_f64() * 1e6);
            STATE.store(state_word(c.at), Relaxed);
            if let Some(v) = v {
                MODE.store(IDLE, Relaxed);
                *g = None;
                drop(g);
                confirm_finished(v);
            }
        }
        _ => {}
    }
}

// ---- the stamp pool ----

/// A heap of the pool's, sent between threads.
struct Spare(Stamps);
// SAFETY: the pointer is into a mapped buffer the struct owns.
unsafe impl Send for Spare {}

static SPARES: Mutex<Vec<Spare>> = Mutex::new(Vec::new());
/// Heaps go back to the pool (else they are let go).
static POOL_OPEN: AtomicBool = AtomicBool::new(false);
/// Pairs not taken because the pool was empty.
static POOL_EMPTY: AtomicU64 = AtomicU64::new(0);

fn fill_pool() {
    POOL_OPEN.store(true, Relaxed);
    let mut p = lock(&SPARES);
    while p.len() < POOL {
        match super::stamps(STAMPS_A_LIST) {
            Some(s) => p.push(Spare(s)),
            None => break,
        }
    }
}

fn close_pool() {
    POOL_OPEN.store(false, Relaxed);
    lock(&SPARES).clear();
}

fn take_stamps() -> Option<Stamps> {
    let s = lock(&SPARES).pop().map(|s| s.0);
    if s.is_none() {
        POOL_EMPTY.fetch_add(1, Relaxed);
    }
    s
}

fn give_back(s: Stamps) {
    if POOL_OPEN.load(Relaxed) {
        lock(&SPARES).push(Spare(s));
    }
}

fn read_clocks() {
    if let Some(host) = crate::host::host_if_initialized() {
        for (q, hz) in HZ.iter().enumerate() {
            hz.store(host.queue_clock(q).map_or(0, |(_, f)| f), Relaxed);
        }
    }
}

// ---- per list ----

/// What one pair of a list is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    /// A duel's pair: its ticket and the duel's [`Duel::id`] (0: none ran at the recording).
    Duel(Ticket, u32),
    /// The listing: the program's hash.
    Listing(u64),
    /// The listing on a graphics bind (§5b): the pixel program's hash, and the draws recorded
    /// under the bind while the pair was open.
    ListingDraw(u64, u32),
}

#[derive(Default)]
struct DuelMarks {
    stamps: Option<Stamps>,
    /// Pair `i` is at timestamps `2i`, `2i + 1`.
    tags: Vec<Tag>,
    /// A pair's first timestamp is written, its second not yet.
    open: bool,
    closed: bool,
    harvested: bool,
    /// The listing's choice for this recording: 0 not made, 1 not this list, 2 this list.
    listing: u8,
}

// SAFETY: the pointer is into a mapped buffer the struct owns.
unsafe impl Send for DuelMarks {}

impl DuelMarks {
    /// Room for one more pair, taking a heap from the pool for the list's first.
    fn room(&mut self) -> bool {
        if self.closed {
            return false;
        }
        if self.stamps.is_none() {
            self.stamps = take_stamps();
        }
        self.stamps.as_ref().is_some_and(|s| (self.tags.len() as u32 + 1) * 2 <= s.count)
    }
}

/// A host list's duel and listing pairs (a field of `cardzones::OnList`, so of every
/// `HostList`'s `zones`).
#[derive(Default)]
pub(crate) struct OnList {
    /// The list holds a pair or a choice (checked before the lock).
    has: AtomicBool,
    marks: Mutex<DuelMarks>,
}

impl OnList {
    fn marks(&self) -> MutexGuard<'_, DuelMarks> {
        lock(&self.marks)
    }

    /// For a list taken into use again, or skipped (from `cardzones::OnList::reset`): its
    /// pairs are let go and its heap goes back to the pool. Never harvested here: whether its
    /// last run is finished at every reset is UNVERIFIED (design-b4 §5.4), so its frames are
    /// `incomplete` (the safe side, review B §5.6). One load with nothing held.
    pub(super) fn reset(&self) {
        if !self.has.load(Relaxed) {
            return;
        }
        let mut m = self.marks();
        let stamps = m.stamps.take();
        *m = DuelMarks::default();
        self.has.store(false, Relaxed);
        drop(m);
        if let Some(s) = stamps {
            give_back(s);
        }
    }
}

/// Writes timestamp `at` into `list` as no work of its own.
fn stamp(list: &HostList, s: &Stamps, at: u32) {
    // SAFETY: an open list and a heap of the list's own, `at` inside it.
    unsafe { list.list.quiet().EndQuery(&s.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
}

/// Right before the host `Dispatch` (or `ExecuteIndirect`) of a dispatch whose pick gave `t`,
/// after the held barriers were recorded: the pair's first timestamp, and the frame expects
/// one more. No room: the frame is dropped (`overflowed`), never wrong.
pub(crate) fn before(list: &HostList, t: &Ticket) {
    if MODE.load(Relaxed) != DUELING {
        return;
    }
    let on = &list.zones.duel;
    let mut m = on.marks();
    on.has.store(true, Relaxed);
    if m.open {
        // (A `before` without its `after`: closed here, so the pairs stay aligned.)
        let i = m.tags.len() as u32 - 1;
        if let Some(s) = &m.stamps {
            stamp(list, s, 2 * i + 1);
        }
        m.open = false;
    }
    let room = m.room();
    let mut id = 0;
    if let Some(d) = lock(&DUEL).as_mut() {
        d.recorded(*t, room);
        id = d.id;
    }
    if room && let Some(s) = &m.stamps {
        stamp(list, s, 2 * m.tags.len() as u32);
        m.tags.push(Tag::Duel(*t, id));
        m.open = true;
    }
}

/// Right after the host call [`before`] or [`list_before`] went before: the pair's second
/// timestamp.
pub(crate) fn after(list: &HostList) {
    let on = &list.zones.duel;
    if !on.has.load(Relaxed) {
        return;
    }
    let mut m = on.marks();
    if !m.open {
        return;
    }
    let i = m.tags.len() as u32 - 1;
    if let Some(s) = &m.stamps {
        stamp(list, s, 2 * i + 1);
    }
    m.open = false;
}

/// Closes `m`'s open pair (its second timestamp), if one is.
fn close_open(list: &HostList, m: &mut DuelMarks) {
    if !m.open {
        return;
    }
    let i = m.tags.len() as u32 - 1;
    if let Some(s) = &m.stamps {
        stamp(list, s, 2 * i + 1);
    }
    m.open = false;
}

/// [`after`] for the listing.
#[inline]
#[allow(dead_code)] // (`draw.rs` calls [`after`] for both.)
pub(crate) fn list_after(list: &HostList) {
    after(list);
}

/// At the close of `list` (beside `cardzones::close`): its pairs into its read-back buffer.
pub(crate) fn close(list: &HostList) {
    let on = &list.zones.duel;
    if !on.has.load(Relaxed) {
        return;
    }
    let mut m = on.marks();
    if m.open {
        let i = m.tags.len() as u32 - 1;
        if let Some(s) = &m.stamps {
            stamp(list, s, 2 * i + 1);
        }
        m.open = false;
    }
    if m.closed || m.tags.is_empty() {
        return;
    }
    if let Some(s) = &m.stamps {
        let n = 2 * m.tags.len() as u32;
        // SAFETY: an open list, its own heap and read-back buffer, `n` inside both.
        unsafe { list.list.quiet().ResolveQueryData(&s.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, n, &s.back, 0) };
    }
    m.closed = true;
}

/// When `list`'s flight landed on `queue` (the landing loop): its pairs into the duel and the
/// listing. `repeated`: the flight ran the list twice (both runs wrote the same timestamps),
/// so its duel frames are dropped.
pub(crate) fn landed(queue: usize, list: &HostList, repeated: bool) {
    let on = &list.zones.duel;
    if !on.has.load(Relaxed) {
        return;
    }
    let mut m = on.marks();
    if !m.closed || m.harvested {
        return;
    }
    m.harvested = true;
    let Some(s) = &m.stamps else { return };
    let n = m.tags.len().min(s.count as usize / 2);
    // SAFETY: the mapped read-back buffer, which holds `s.count` timestamps; the flight's fence
    // has passed, so the resolve is done.
    let t = unsafe { std::slice::from_raw_parts(s.at, 2 * n) };
    let hz = HZ[queue.min(1)].load(Relaxed);
    harvest(&m.tags[..n], t, queue, hz, repeated);
}

/// Pair `i` of timestamps `t` at `hz`, ns; `None` for a pair that runs backwards (spoiled).
fn pair_ns(t: &[u64], i: usize, hz: u64) -> Option<f64> {
    let (a, b) = (t[2 * i], t[2 * i + 1]);
    if b >= a { ticks_to_ns(b - a, hz) } else { None }
}

/// The duel pairs of `tags` into duel `d`: only those recorded for `d` itself (a stopped or
/// finished duel's pairs still in flight are let go, never counted in the next one).
fn harvest_duel(d: &mut Duel, tags: &[Tag], pair: &dyn Fn(usize) -> Option<f64>, queue: usize, repeated: bool) {
    for (i, tag) in tags.iter().enumerate() {
        if let Tag::Duel(tk, id) = tag
            && *id == d.id
        {
            d.landed(tk.frame(), pair(i), Some(queue), repeated);
        }
    }
}

/// Pairs `tags` read as `t` (two timestamps each) on `queue` at `hz`.
fn harvest(tags: &[Tag], t: &[u64], queue: usize, hz: u64, repeated: bool) {
    let pair = |i: usize| pair_ns(t, i, hz);
    if tags.iter().any(|t| matches!(t, Tag::Duel(..))) {
        let mut g = lock(&DUEL);
        if let Some(d) = g.as_mut() {
            harvest_duel(d, tags, &pair, queue, repeated);
        }
    }
    // (Only while the listing runs: its frames are counted only then, so pairs landing after
    // its end, a duel's start included, would skew `listing_take` upward.)
    if !repeated && listing() && tags.iter().any(|t| matches!(t, Tag::Listing(_) | Tag::ListingDraw(..))) {
        let mut g = lock(&LISTED);
        let map = g.get_or_insert_with(HashMap::new);
        for (i, tag) in tags.iter().enumerate() {
            let (p, n, draw) = match *tag {
                Tag::Listing(p) => (p, 1, false),
                Tag::ListingDraw(p, draws) => (p, draws, true),
                Tag::Duel(..) => continue,
            };
            if let Some(ns) = pair(i) {
                let e = map.entry(p).or_default();
                e.0 += ns.round() as u64;
                e.1 += n;
                e.2 |= draw;
            }
        }
    }
}

// ---- the listing ----

/// The listing's sums since its start: program → (ns, dispatches or draws, a pixel program).
static LISTED: Mutex<Option<HashMap<u64, (u64, u32, bool)>>> = Mutex::new(None);
/// Pairs not taken on graphics binds (a chosen list's heap full) since the listing began: 880's.
static LISTING_BINDS_FULL: AtomicU64 = AtomicU64::new(0);
/// The pixel programs the listing saw, with their last estimates: draws a frame, card ms a
/// frame (B6's rule for draws, `tune::sched::offer_draw`).
static DRAW_PROGRAMS: Mutex<Option<HashMap<u64, (f64, f64)>>> = Mutex::new(None);

/// Whether `program` is a pixel program (the listing saw it on a graphics bind, or B2g said
/// so through [`note_draw_program`]).
pub(crate) fn is_draw_program(program: u64) -> bool {
    lock(&DRAW_PROGRAMS).as_ref().is_some_and(|m| m.contains_key(&program))
}

/// B2g (W5-px-make's graphics arm): `program` is a pixel program, before the listing saw it.
#[allow(dead_code)] // (Its caller is the graphics arm of `tune::made`, lane W5-px-make.)
pub(crate) fn note_draw_program(program: u64) {
    lock(&DRAW_PROGRAMS).get_or_insert_with(HashMap::new).entry(program).or_insert((0.0, 0.0));
}

/// A pixel program's last listing estimate: draws a frame, card ms a frame (0, 0 not listed yet).
pub(crate) fn draw_seen(program: u64) -> Option<(f64, f64)> {
    lock(&DRAW_PROGRAMS).as_ref()?.get(&program).copied()
}
static LISTING_FRAMES: AtomicU64 = AtomicU64::new(0);
static LISTED_LISTS: AtomicU64 = AtomicU64::new(0);
static LISTING_FULL: AtomicU64 = AtomicU64::new(0);

/// Whether the listing runs: then `draw.rs` calls [`list_before`] / [`list_after`] around
/// every compute dispatch. One load.
#[inline(always)]
pub(crate) fn listing() -> bool {
    MODE.load(Relaxed) == LISTING
}

/// B6: starts the listing (with no duel running). Refused with the tuning off, the card's
/// times on (they list already), or a duel or confirmation running.
pub(crate) fn listing_start() -> Result<(), Refused> {
    let mode = MODE.load(Relaxed);
    let r = if !tune::on() {
        Some(Refused::TuneOff)
    } else if mode == DUELING || mode == CONFIRMING {
        Some(Refused::Busy)
    } else if super::on() {
        Some(Refused::CardTimesOn)
    } else {
        None
    };
    if let Some(r) = r {
        meta("tune.listing", &format!("refused: {}", r.words()));
        return Err(r);
    }
    fill_pool();
    read_clocks();
    MODE.store(LISTING, Relaxed);
    meta("tune.listing", "on");
    Ok(())
}

/// B6: ends the listing (its sums stay for [`listing_take`]).
pub(crate) fn listing_stop() {
    if end_listing("off") {
        close_pool();
    }
}

/// Ends the listing if it runs (the meta says so with `words`); its pool stays. True if it ran.
fn end_listing(words: &str) -> bool {
    let ended = MODE.compare_exchange(LISTING, IDLE, Relaxed, Relaxed).is_ok();
    if ended {
        meta("tune.listing", words);
    }
    ended
}

/// Before the host `Dispatch` of a compute dispatch of `program` while [`listing`]: the
/// list's choice is made at its first (one list in [`LISTING_EVERY`], rotating with the
/// frame), then a pair's first timestamp on a chosen list.
pub(crate) fn list_before(list: &HostList, program: u64) {
    if MODE.load(Relaxed) != LISTING {
        return;
    }
    let on = &list.zones.duel;
    let mut m = on.marks();
    on.has.store(true, Relaxed);
    if m.listing == 0 {
        let chosen = super::chosen(list.id(), PRESENTS.load(Relaxed));
        m.listing = if chosen { 2 } else { 1 };
        if chosen {
            LISTED_LISTS.fetch_add(1, Relaxed);
        }
    }
    if m.listing != 2 {
        return;
    }
    // (A graphics bind's pair ends at the first dispatch after it: its stretch is its draws'.)
    if m.open && matches!(m.tags.last(), Some(Tag::ListingDraw(..))) {
        close_open(list, &mut m);
    }
    if m.open {
        return;
    }
    if !m.room() {
        LISTING_FULL.fetch_add(1, Relaxed);
        return;
    }
    if let Some(s) = &m.stamps {
        stamp(list, s, 2 * m.tags.len() as u32);
        m.tags.push(Tag::Listing(program));
        m.open = true;
    }
}

/// At a graphics bind where the pipeline changes (`draw.rs`'s bind, §5b) while [`listing`]:
/// the open pair ends (the stretch of the last bind's draws) and a new one starts, named by
/// `program` (the pixel stage's hash). One pair a bind change, never one a draw, keeps a list's
/// heap from filling; a full heap is counted in 880's `binds_full`. Only with the pixel tuning
/// on (`CMAC_TUNE_DRAWS`): with `CMAC_TUNE` alone no graphics pair takes the list's timestamps
/// from the compute timings (and [`list_drawn`] counts nothing without an open pair).
pub(crate) fn list_bind(list: &HostList, program: u64) {
    if MODE.load(Relaxed) != LISTING || !crate::new_work::tune_draws() {
        return;
    }
    let on = &list.zones.duel;
    let mut m = on.marks();
    on.has.store(true, Relaxed);
    if m.listing == 0 {
        let chosen = super::chosen(list.id(), PRESENTS.load(Relaxed));
        m.listing = if chosen { 2 } else { 1 };
        if chosen {
            LISTED_LISTS.fetch_add(1, Relaxed);
        }
    }
    if m.listing != 2 {
        return;
    }
    close_open(list, &mut m);
    if program == 0 {
        return;
    }
    if !m.room() {
        LISTING_BINDS_FULL.fetch_add(1, Relaxed);
        return;
    }
    if let Some(s) = &m.stamps {
        stamp(list, s, 2 * m.tags.len() as u32);
        m.tags.push(Tag::ListingDraw(program, 0));
        m.open = true;
    }
}

/// A draw recorded while [`listing`] (`draw.rs`'s three call sites): counted under the open
/// graphics bind's pair. One load with the listing off.
#[inline]
pub(crate) fn list_drawn(list: &HostList) {
    if MODE.load(Relaxed) != LISTING {
        return;
    }
    let on = &list.zones.duel;
    if !on.has.load(Relaxed) {
        return;
    }
    let mut m = on.marks();
    if m.open
        && let Some(Tag::ListingDraw(_, n)) = m.tags.last_mut()
    {
        *n = n.saturating_add(1);
    }
}

/// One program's card time in the listing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ProgramTime {
    pub program: u64,
    /// Estimated card ms a frame (sampled ns × [`LISTING_EVERY`] / frames).
    pub ms_a_frame: f64,
    /// Dispatches timed (sampled); for a pixel program, its draws.
    pub dispatches: u32,
    /// A pixel program (its time is its binds' stretches), and its estimated draws a frame.
    pub draw: bool,
    pub draws_a_frame: f64,
}

/// What the listing found.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Listing {
    pub frames: u64,
    pub lists: u64,
    /// Pairs not taken: a chosen list's heap full, or the pool empty.
    pub full: u64,
    /// The heaviest first.
    pub programs: Vec<ProgramTime>,
}

/// The per-program times from sums `map` over `frames`, the heaviest first.
fn ranked(map: &HashMap<u64, (u64, u32, bool)>, frames: u64) -> Vec<ProgramTime> {
    let per_frame = |n: f64| n * LISTING_EVERY as f64 / frames.max(1) as f64;
    let mut v: Vec<ProgramTime> = map
        .iter()
        .map(|(&program, &(ns, dispatches, draw))| ProgramTime {
            program,
            ms_a_frame: per_frame(ns as f64) / 1e6,
            dispatches,
            draw,
            draws_a_frame: if draw { per_frame(f64::from(dispatches)) } else { 0.0 },
        })
        .collect();
    v.sort_by(|a, b| b.ms_a_frame.total_cmp(&a.ms_a_frame).then(a.program.cmp(&b.program)));
    v
}

/// B6: the listing's per-program times since the last take (and the meta `tune.listing`
/// with the heaviest eight).
pub(crate) fn listing_take() -> Listing {
    let map = lock(&LISTED).take().unwrap_or_default();
    let frames = LISTING_FRAMES.swap(0, Relaxed);
    let l = Listing {
        frames,
        lists: LISTED_LISTS.swap(0, Relaxed),
        full: LISTING_FULL.swap(0, Relaxed) + POOL_EMPTY.swap(0, Relaxed),
        programs: ranked(&map, frames),
    };
    // The pixel programs' estimates, for B6's rule for draws.
    if l.programs.iter().any(|p| p.draw) {
        let mut g = lock(&DRAW_PROGRAMS);
        let m = g.get_or_insert_with(HashMap::new);
        for p in l.programs.iter().filter(|p| p.draw) {
            m.insert(p.program, (p.draws_a_frame, p.ms_a_frame));
        }
    }
    let top: Vec<String> = l.programs.iter().take(8).map(|p| format!("{:016x} {:.3} ms", p.program, p.ms_a_frame)).collect();
    tracing::info!(frames = l.frames, lists = l.lists, full = l.full, "tuning listing: {}", top.join(", "));
    meta("tune.listing", &format!("{} frames, {} lists, {} full; {}", l.frames, l.lists, l.full, top.join(", ")));
    l
}

// ---- black box ----

fn meta(key: &str, value: &str) {
    if bb::running() {
        bb::set_meta(key, value);
    }
}

/// Event 879's fields of `v`.
fn duel_event(v: &Verdict) -> TuningDuel {
    TuningDuel {
        result: v.outcome.code(),
        variant: v.sibling & 3,
        aa: v.aa,
        draw: v.draw,
        program: v.program,
        a_ns: v.a_ns.max(0.0).round() as u64,
        b_ns: v.b_ns.max(0.0).round() as u64,
        ratio_x1e4: (v.stats.m.exp() * 1e4).round() as u64,
        se_x1e5: (v.stats.se * 1e5).round() as u64,
        quads: v.stats.n as u64,
        frames: u64::from(v.frames_used[0].min(v.frames_used[1])),
    }
}

/// Event 880's fields of `v`.
fn drops_event(v: &Verdict) -> TuningDuelDrops {
    TuningDuelDrops {
        variant: v.sibling & 3,
        draw: v.draw,
        binds_full: LISTING_BINDS_FULL.load(Relaxed),
        program: v.program,
        incomplete: u64::from(v.drops.incomplete),
        spoiled: u64::from(v.drops.spoiled),
        repeated: u64::from(v.drops.repeated),
        overflowed: u64::from(v.drops.overflowed),
        mixed: u64::from(v.drops.mixed),
        queues_seen: u64::from(v.queues_seen),
        mad_x1e5: (v.stats.mad * 1e5).round() as u64,
    }
}

/// Event 881's fields of `v`.
fn confirm_event(v: &ConfirmVerdict) -> TuningConfirm {
    let n = v.set.len() as u64;
    TuningConfirm {
        result: v.outcome as u8,
        without_us_x10: (v.without_us * 10.0).round() as u64,
        with_us_x10: (v.with_us * 10.0).round() as u64,
        ratio_x1e4: (v.stats.m.exp() * 1e4).round() as u64,
        quads: v.stats.n as u64,
        kept: if v.outcome == ConfirmOutcome::Kept { n } else { 0 },
        dropped: if v.outcome == ConfirmOutcome::Dropped { n } else { 0 },
    }
}

fn note_duel(v: &Verdict) {
    let program = format!("{:016x}", v.program);
    let text = format!(
        "program {program} sibling {} ({:016x}){}: {}, {:.1} -> {:.1} µs, ratio {:.4}, se {:.5}, mad {:.5}, {} quads, frames {}/{}, drops {} (incomplete {}, spoiled {}, repeated {}, overflowed {}, mixed {}), queues {:#b}",
        v.sibling,
        v.variant.pack(),
        if v.aa { " A/A" } else { "" },
        v.outcome.words(),
        v.a_ns / 1e3,
        v.b_ns / 1e3,
        v.stats.m.exp(),
        v.stats.se,
        v.stats.mad,
        v.stats.n,
        v.frames_used[0],
        v.frames_used[1],
        v.drops.total(),
        v.drops.incomplete,
        v.drops.spoiled,
        v.drops.repeated,
        v.drops.overflowed,
        v.drops.mixed,
        v.queues_seen,
    );
    tracing::info!(program, "tuning duel: {text}");
    if !bb::running() {
        return;
    }
    let (aux, p) = duel_event(v).event();
    let note = format!("variant {:016x}{}; 4 x mad {:.5}", v.variant.pack(), if v.aa { "; A/A" } else { "" }, 4.0 * v.stats.mad);
    bb::event_raw(TuningDuel::KIND as u16, aux, bb::StrId::NONE, p, Some(&note));
    let (aux, p) = drops_event(v).event();
    bb::event_raw(TuningDuelDrops::KIND as u16, aux, bb::StrId::NONE, p, None);
    bb::set_meta("tune.duel", &format!("off (last: {text})"));
    if v.aa {
        bb::set_meta("tune.duel.aa", if aa_passed() { "passed" } else { "not passed" });
    }
}

fn note_confirm(v: &ConfirmVerdict) {
    let names: Vec<String> = v.set.iter().map(|(p, s)| format!("{p:016x}/{s}")).collect();
    let text = format!(
        "{:?}: {:.1} -> {:.1} µs a frame, ratio {:.4}, se {:.5}, {} quads; {}",
        v.outcome,
        v.without_us,
        v.with_us,
        v.stats.m.exp(),
        v.stats.se,
        v.stats.n,
        names.join(", ")
    );
    tracing::info!("tuning confirmation: {text}");
    if !bb::running() {
        return;
    }
    let (aux, p) = confirm_event(v).event();
    bb::event_raw(TuningConfirm::KIND as u16, aux, bb::StrId::NONE, p, Some(&text));
    bb::set_meta("tune.duel", &format!("off (last confirmation: {text})"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic noise source in [-1, 1).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
        }
    }

    /// Runs a duel where every frame has one pair of `ns(frame, arm)` (None: the program did
    /// not run), landing on `queue`, for at most `frames` presents.
    fn run(d: &mut Duel, frames: u32, queue: usize, mut ns: impl FnMut(u32, Arm) -> Option<f64>) -> Option<Verdict> {
        for _ in 0..frames {
            let t = ticket_of(state_word(d.at));
            if let Some(v) = ns(t.frame(), t.arm()) {
                d.recorded(t, true);
                d.landed(t.frame(), Some(v), Some(queue), false);
            }
            if let Some(v) = d.present(None) {
                return Some(v);
            }
        }
        None
    }

    fn duel() -> Duel {
        Duel::new(0xabc, 1, VariantId { knobs: 5, ..VariantId::ORIGINAL }, false, DUEL_RULE)
    }

    fn noisy(gain: f64, noise: f64, seed: u64) -> impl FnMut(u32, Arm) -> Option<f64> {
        let mut r = Lcg(seed);
        move |_, arm| {
            let base = 100_000.0 * if arm == Arm::Variant { 1.0 - gain } else { 1.0 };
            Some(base * (1.0 + noise * r.next()))
        }
    }

    /// §5b: the listing ranks pixel programs by their binds' stretches, their draws a frame
    /// estimated as the time is (one list in 16).
    #[test]
    fn the_listing_ranks_draws_with_their_draws_a_frame() {
        let mut map = HashMap::new();
        map.insert(1, (2_000_000u64, 32u32, false));
        map.insert(2, (8_000_000, 4, true));
        let r = ranked(&map, 32);
        assert_eq!(r[0].program, 2);
        assert!(r[0].draw && (r[0].draws_a_frame - 2.0).abs() < 1e-9, "{r:?}");
        assert!((r[0].ms_a_frame - 4.0).abs() < 1e-9);
        assert!(!r[1].draw && r[1].draws_a_frame == 0.0);
    }

    /// §5b: a draw's A/A state is its own, and a duel of a draw carries the draw bit.
    #[test]
    fn draws_have_their_own_aa_state_and_bit() {
        assert!(!std::ptr::eq(aa_of(true).0, aa_of(false).0));
        let mut d = duel();
        d.draw = true;
        let v = d.verdict(Outcome::NotFaster, None);
        assert!(v.draw && duel_event(&v).draw && drops_event(&v).draw);
        note_draw_program(0x5eed_d4a3);
        assert!(is_draw_program(0x5eed_d4a3) && !is_draw_program(0x5eed_d4a4));
        assert_eq!(draw_seen(0x5eed_d4a3), Some((0.0, 0.0)));
    }

    #[test]
    fn the_rules_thresholds_are_their_logs() {
        assert!((DUEL_RULE.win - 0.97f64.ln()).abs() < 1e-15);
        assert!((CONFIRM_RULE.win - 0.995f64.ln()).abs() < 1e-15);
    }

    #[test]
    fn abba_pattern_is_two_and_two_per_quad() {
        for q in 0..100u32 {
            let arms: Vec<Arm> = (0..4).map(|i| arm_of(q * 4 + i)).collect();
            assert_eq!(arms, [Arm::Original, Arm::Variant, Arm::Variant, Arm::Original]);
        }
        let t = ticket_of(state_word(8 * 5 + 3));
        assert_eq!((t.block(), t.arm(), t.frame()), (5, Arm::Variant, 43));
        assert_eq!(ticket_of(state_word(0)).arm(), Arm::Original);
    }

    #[test]
    fn linear_drift_cancels() {
        let mut d = duel();
        let v = run(&mut d, 10_000, 0, |f, _| Some(1000.0 * (1.0 + 0.001 * f as f64))).unwrap();
        assert_eq!(v.outcome, Outcome::NotFaster);
        assert!(v.stats.m.abs() < 1e-6, "{}", v.stats.m);
        assert_eq!(v.stats.n, 43);
    }

    #[test]
    fn a_five_percent_win_with_one_percent_noise_is_faster() {
        let mut d = duel();
        let v = run(&mut d, 10_000, 0, noisy(0.05, 0.01, 7)).unwrap();
        assert_eq!(v.outcome, Outcome::Faster);
        assert!((v.stats.m - 0.95f64.ln()).abs() < 0.005);
        assert!(v.frames_used[0] >= 600 && v.frames_used[1] >= 600, "{:?}", v.frames_used);
        assert!(v.b_ns < v.a_ns);
    }

    #[test]
    fn a_two_percent_win_is_not_enough() {
        let mut d = duel();
        assert_eq!(run(&mut d, 10_000, 0, noisy(0.02, 0.01, 3)).unwrap().outcome, Outcome::NotFaster);
    }

    #[test]
    fn a_noisy_four_percent_win_extends_then_decides() {
        // r = -0.04 + spread × (-1, 0, 1) in turn: the median -0.04, the MAD the spread.
        let quads = |n: usize, spread: f64| -> Vec<f64> { (0..n).map(|i| -0.04 + spread * ((i % 3) as f64 - 1.0)).collect() };
        let s = stats(&quads(43, 0.06)).unwrap();
        assert!((s.m + 0.04).abs() < 1e-12 && (s.mad - 0.06).abs() < 1e-12);
        assert_eq!(decide(&quads(43, 0.06), &DUEL_RULE).0, Decision::Extend);
        assert_eq!(decide(&quads(50, 0.06), &DUEL_RULE).0, Decision::Wait);
        assert_eq!(decide(&quads(86, 0.06), &DUEL_RULE).0, Decision::Inconclusive);
        assert_eq!(decide(&quads(43, 0.04), &DUEL_RULE).0, Decision::Extend);
        assert_eq!(decide(&quads(86, 0.04), &DUEL_RULE).0, Decision::Faster);
        assert_eq!(decide(&quads(43, 0.03), &DUEL_RULE).0, Decision::Faster);
        assert_eq!(decide(&quads(42, 0.03), &DUEL_RULE).0, Decision::Wait);
    }

    #[test]
    fn hitches_do_not_move_the_verdict() {
        let plain = run(&mut duel(), 10_000, 0, noisy(0.05, 0.01, 11)).unwrap();
        let mut base = noisy(0.05, 0.01, 11);
        let mut r = Lcg(99);
        let hitchy = run(&mut duel(), 10_000, 0, move |f, arm| {
            let v = base(f, arm)?;
            Some(if r.next() > 0.94 { v * 10.0 } else { v })
        })
        .unwrap();
        assert_eq!(plain.outcome, hitchy.outcome);
        assert!((plain.stats.m - hitchy.stats.m).abs() < 0.01);
    }

    #[test]
    fn a_tie_keeps_the_original() {
        let v = run(&mut duel(), 10_000, 0, noisy(0.0, 0.01, 5)).unwrap();
        assert_eq!(v.outcome, Outcome::NotFaster);
    }

    #[test]
    fn clearly_slower_stops_at_twelve_quads() {
        let v = run(&mut duel(), 10_000, 0, noisy(-0.10, 0.01, 5)).unwrap();
        assert_eq!(v.outcome, Outcome::Slower);
        assert_eq!(v.stats.n, 12);
    }

    #[test]
    fn incomplete_frames_and_blocks_are_dropped() {
        let mut d = duel();
        // Frame 1: two pairs expected, one landed.
        d.present(None);
        let t = ticket_of(state_word(1));
        d.recorded(t, true);
        d.recorded(t, true);
        d.landed(1, Some(10.0), Some(0), false);
        // Frames 2..4 valid (3 of 7): the block is invalid, so is its quad.
        for _ in 1..4 {
            d.present(None);
            let t = ticket_of(state_word(d.at));
            d.recorded(t, true);
            d.landed(t.frame(), Some(10.0), Some(0), false);
        }
        for _ in 0..40 {
            d.present(None);
        }
        assert_eq!(d.drops.incomplete, 1);
        assert_eq!(d.q.quads.len(), 0);
    }

    #[test]
    fn period_two_work_is_balanced() {
        let v = run(&mut duel(), 10_000, 0, |f, _| Some(if f % 2 == 0 { 1000.0 } else { 3000.0 })).unwrap();
        assert!(v.stats.m.abs() < 1e-9);
        assert_eq!(v.outcome, Outcome::NotFaster);
    }

    #[test]
    fn a_ticket_out_of_its_block_is_mixed() {
        let mut d = duel();
        for _ in 0..3 {
            d.present(None);
        }
        // Frame 3 is in block 0 (arm A): a ticket saying block 1 is mixed.
        d.recorded(Ticket::new(1, Arm::Variant, 3), true);
        d.landed(3, Some(5.0), Some(0), false);
        for _ in 0..20 {
            d.present(None);
        }
        assert_eq!(d.drops.mixed, 1);
    }

    #[test]
    fn ticket_is_none_without_the_active_program_and_matches_the_state_with_it() {
        // (The pure rule: no process-wide state is touched.)
        assert_eq!(ticket_from(0, state_word(9), 0), None);
        assert_eq!(ticket_from(7, state_word(9), 8), None);
        let t = ticket_from(7, state_word(17), 7).unwrap();
        assert_eq!((t.frame(), t.block(), t.arm()), (17, 2, Arm::Variant));
        // Nothing runs in the tests: the hot path's answer is none.
        assert_eq!(ticket(7), None);
        assert_eq!(confirm_ticket(7), None);
        assert!(!listing() && !active());
    }

    #[test]
    fn queue_one_win_is_only_nominated() {
        let v = run(&mut duel(), 10_000, 1, noisy(0.05, 0.01, 7)).unwrap();
        assert_eq!(v.outcome, Outcome::Nominated);
        assert_eq!(v.queues_seen, 2);
    }

    #[test]
    fn ticks_to_ns_uses_the_queue_frequency() {
        assert_eq!(ticks_to_ns(25, 25_000_000), Some(1000.0));
        assert_eq!(ticks_to_ns(100, 100_000_000), Some(1000.0));
        assert_eq!(ticks_to_ns(5, 0), None);
    }

    #[test]
    fn repeated_list_spoils_its_frames() {
        let mut d = duel();
        d.present(None);
        let t = ticket_of(state_word(1));
        d.recorded(t, true);
        d.landed(1, Some(10.0), Some(0), true);
        for _ in 0..20 {
            d.present(None);
        }
        assert_eq!(d.drops.repeated, 1);
    }

    #[test]
    fn median_and_mad_odd_even_and_empty() {
        assert_eq!(median(&mut Vec::new()), None);
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(median_and_mad(&[1.0, 2.0, 3.0, 4.0, 100.0]), Some((3.0, 1.0)));
    }

    #[test]
    fn confirmation_keeps_half_a_percent_and_drops_a_tie() {
        let mut r = Lcg(1);
        let mut c = Confirm::new(vec![(1, 1)]);
        let kept = loop {
            let arm = arm_of(c.at / BLOCK);
            let x = 16_000.0 * if arm == Arm::Variant { 0.99 } else { 1.0 } * (1.0 + 0.002 * r.next());
            if let Some(v) = c.present(x) {
                break v;
            }
        };
        assert_eq!(kept.outcome, ConfirmOutcome::Kept);
        assert!(kept.with_us < kept.without_us);
        let mut c = Confirm::new(vec![(1, 1)]);
        let tie = loop {
            if let Some(v) = c.present(16_000.0 * (1.0 + 0.002 * r.next())) {
                break v;
            }
        };
        assert_eq!(tie.outcome, ConfirmOutcome::Dropped);
        assert_eq!(confirm_event(&tie).dropped, 1);
        assert_eq!(confirm_event(&kept).kept, 1);
    }

    #[test]
    fn a_confirmation_leaves_out_the_frames_that_time_the_other_arm() {
        // Card-bound with frames queued: frames 1-2 of a block carry the other arm's card work
        // (A blocks 16,600 µs, B blocks 16,500 µs). Frames 3..7 are the block's own, spread.
        let own = |arm: Arm, pos: u32| match arm {
            Arm::Original => 16_600.0 + f64::from(pos),
            Arm::Variant => 16_500.0 + f64::from(pos),
        };
        let other = |arm: Arm| if arm == Arm::Variant { 16_600.0 } else { 16_500.0 };
        let mut c = Confirm::new(vec![(1, 1)]);
        for _ in 0..4 * BLOCK {
            let (block, pos) = (c.at / BLOCK, c.at % BLOCK);
            let arm = arm_of(block);
            assert!(c.present(if (1..3).contains(&pos) { other(arm) } else { own(arm, pos) }).is_none());
        }
        // Each block's value is the median of its frames 3..7 alone: 16,605 and 16,505.
        assert_eq!(c.q.arm_medians(), (16_605.0, 16_505.0));
    }

    #[test]
    fn start_refuses_unproved_variants_card_times_and_the_tuning_off() {
        let ok = Ask {
            tune_on: true,
            mode: IDLE,
            card_times: false,
            active: 9,
            program: 9,
            sibling: 1,
            live: true,
            aa: false,
            aa_state: AA_PASSED,
            draw: false,
            session: false,
        };
        assert_eq!(refusal(ok), None);
        // §5b: a pixel program's duel only in "Tune my PC".
        assert_eq!(refusal(Ask { draw: true, ..ok }), Some(Refused::NotSession));
        assert_eq!(refusal(Ask { draw: true, session: true, ..ok }), None);
        assert_eq!(refusal(Ask { mode: LISTING, ..ok }), None);
        // NVIDIA with `CMAC_TUNE` held off: refused before anything else (no pool, no state).
        assert_eq!(refusal(Ask { tune_on: false, ..ok }), Some(Refused::TuneOff));
        assert_eq!(refusal(Ask { mode: DUELING, ..ok }), Some(Refused::Busy));
        assert_eq!(refusal(Ask { card_times: true, ..ok }), Some(Refused::CardTimesOn));
        assert_eq!(refusal(Ask { active: 8, ..ok }), Some(Refused::NotActive));
        assert_eq!(refusal(Ask { sibling: 0, ..ok }), Some(Refused::NoSibling));
        assert_eq!(refusal(Ask { live: false, ..ok }), Some(Refused::NotLive));
        // Q5: the standard-error test only after an A/A check on this PC.
        assert_eq!(refusal(Ask { aa_state: 0, ..ok }), Some(Refused::NoAaCheck));
        assert_eq!(refusal(Ask { aa_state: AA_FAILED, ..ok }), Some(Refused::AaFailed));
        assert_eq!(refusal(Ask { aa_state: 0, aa: true, ..ok }), None);
    }

    #[test]
    fn pool_empty_spoils_not_corrupts() {
        let mut d = duel();
        d.present(None);
        d.recorded(ticket_of(state_word(1)), false);
        for _ in 0..20 {
            d.present(None);
        }
        assert_eq!(d.drops.overflowed, 1);
        assert_eq!(d.q.block_frames.len(), 0);
        // No duel ran in the tests: no heap was ever made.
        assert!(lock(&SPARES).is_empty());
    }

    /// The A/A check's false-win rate with the standard-error test (Q5): many duels of a
    /// program against itself under per-frame noise, drifts and hitches; none may say faster.
    #[test]
    fn aa_duels_never_win() {
        let (mut wins, mut failed, mut significant) = (0, 0, 0);
        let mut worst: f64 = 0.0;
        for seed in 0..200u64 {
            let mut r = Lcg(seed * 7919 + 1);
            let v = run(&mut duel(), 20_000, 0, move |f, _| {
                let drift = 1.0 + 0.0002 * f as f64;
                let hitch = if r.next() > 0.97 { 5.0 } else { 1.0 };
                Some(100_000.0 * drift * hitch * (1.0 + 0.05 * r.next()))
            })
            .unwrap();
            wins += usize::from(matches!(v.outcome, Outcome::Faster | Outcome::Nominated));
            worst = worst.max(v.stats.m.abs());
            significant += usize::from(v.stats.m.abs() >= DUEL_RULE.z * v.stats.se);
            failed += usize::from(Verdict { aa: true, ..v }.aa_result() != Some(true));
        }
        assert_eq!(wins, 0);
        // (4 standard errors: about 1 in 16,000 by chance; a few of 200 would mean the
        // standard error is too small for these frames.)
        assert!(significant <= 2, "{significant} of 200 A/A duels found a difference");
        // (Under this harsh noise, 5% a frame and 3% of frames five times as long, one A/A
        // check in 200 ends just past the 1% gap at under 3 standard errors: the scheduler may
        // run a failed A/A check once more before it believes it.)
        assert!(failed <= 2, "{failed} of 200 A/A checks did not pass");
        assert!(worst < 1.5 * AA_MAX_GAP, "{worst}");
    }

    #[test]
    fn an_aa_verdict_passes_or_fails_the_pc() {
        let mut v = run(&mut duel(), 10_000, 0, noisy(0.0, 0.01, 5)).unwrap();
        v.aa = true;
        assert_eq!(v.aa_result(), Some(true));
        v.outcome = Outcome::Faster;
        assert_eq!(v.aa_result(), Some(false));
        // (A 3% gap never significant, and a difference found, fail the check too.)
        v.outcome = Outcome::Inconclusive;
        assert_eq!(v.aa_result(), Some(false));
        v.outcome = Outcome::Aborted(Abort::Different);
        assert_eq!(v.aa_result(), Some(false));
        for why in [Abort::Crash, Abort::TooManyDrops, Abort::Stopped] {
            v.outcome = Outcome::Aborted(why);
            assert_eq!(v.aa_result(), None);
        }
        v.aa = false;
        assert_eq!(v.aa_result(), None);
    }

    #[test]
    fn a_saved_aa_failure_is_one_strike_of_this_run_not_a_failure_for_ever() {
        // In a run: two failures fail it, and a later pass does not undo that.
        let (s, f) = aa_after(0, 0, false);
        assert_eq!((s, f), (0, 1));
        let (s, f) = aa_after(s, f, false);
        assert_eq!(s, AA_FAILED);
        assert_eq!(aa_after(s, f, true).0, AA_FAILED);
        // A failure saved from an earlier run: real duels wait, the check runs again, and a
        // pass now clears it.
        let (s, f) = aa_loaded(false);
        assert_ne!(s, AA_FAILED);
        assert_eq!(aa_after(s, f, true).0, AA_PASSED);
        // One more failure in this run marks it failed.
        assert_eq!(aa_after(s, f, false).0, AA_FAILED);
        assert_eq!(aa_loaded(true), (AA_PASSED, 0));
    }

    #[test]
    fn too_many_drops_abort() {
        // The program runs on one frame in five: blocks never get 4 valid frames.
        let v = run(&mut duel(), 20_000, 0, |f, _| (f % 5 == 0).then_some(1000.0)).unwrap();
        assert_eq!(v.outcome, Outcome::Aborted(Abort::TooManyDrops));
        assert!(v.frames > 3 * 43 * 32);
    }

    #[test]
    fn the_listing_ranks_by_estimated_ms() {
        let map: HashMap<u64, (u64, u32, bool)> = [(1, (1_000_000, 10, false)), (2, (4_000_000, 3, false)), (3, (0, 1, false))].into_iter().collect();
        let r = ranked(&map, 160);
        assert_eq!(r.iter().map(|p| p.program).collect::<Vec<_>>(), [2, 1, 3]);
        // 4 ms sampled on one list in 16 over 160 frames: 0.4 ms a frame.
        assert!((r[0].ms_a_frame - 0.4).abs() < 1e-12);
    }

    #[test]
    fn the_events_carry_the_verdict() {
        let v = run(&mut duel(), 10_000, 0, noisy(0.05, 0.01, 7)).unwrap();
        let e = duel_event(&v);
        assert_eq!((e.result, e.variant, e.program, e.quads), (0, 1, 0xabc, 43));
        assert!((9_400..9_600).contains(&e.ratio_x1e4), "{}", e.ratio_x1e4);
        let d = drops_event(&v);
        assert_eq!((d.variant, d.program, d.queues_seen), (1, 0xabc, 1));
        assert_eq!(Outcome::Aborted(Abort::Stopped).code(), 8);
        assert!(!e.aa && duel_event(&Verdict { aa: true, ..v }).aa);
        // (Every code the duel writes has its name in the black box's list.)
        for (o, name) in [
            (Outcome::Aborted(Abort::Different), "aborted: a difference"),
            (Outcome::Aborted(Abort::Crash), "aborted: a crash"),
            (Outcome::Aborted(Abort::TooManyDrops), "aborted: too many frames dropped"),
            (Outcome::Aborted(Abort::Stopped), "stopped"),
        ] {
            assert_eq!(mudskipper_blackbox::payload::learning::DUEL_RESULTS.get(usize::from(o.code())), Some(&name));
            assert_eq!(o.words(), name);
        }
    }

    #[test]
    fn an_earlier_duels_pairs_never_land_in_the_next() {
        let old = duel();
        let mut d = duel();
        assert_ne!(old.id, d.id);
        assert!(old.id != 0 && d.id != 0);
        d.present(None);
        d.present(None);
        let t = ticket_of(state_word(2));
        d.recorded(t, true);
        // The old duel's pair for frame 2 lands first, then the new one's.
        let tags = [Tag::Duel(t, old.id), Tag::Duel(t, d.id), Tag::Duel(t, 0)];
        let ns = |i: usize| Some([7_000.0, 10.0, 3.0][i]);
        harvest_duel(&mut d, &tags, &ns, 0, false);
        let s = d.slot(2).unwrap();
        assert_eq!((s.landed, s.expected, s.ns), (1, 1, 10));
    }

    #[test]
    fn harvest_reads_pairs_by_frequency_and_drops_backwards_pairs() {
        let t = [100u64, 125, 300, 200];
        assert_eq!(pair_ns(&t, 0, 25_000_000), Some(1000.0));
        assert_eq!(pair_ns(&t, 1, 25_000_000), None);
        assert_eq!(pair_ns(&t, 0, 0), None);
    }
}
