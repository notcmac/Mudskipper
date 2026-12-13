//! A hard line for the card's memory, with tiers that empty it sooner the
//! nearer ours comes to it (`MUD_VRAM_TIERS=1`, off by default; added
//! 2026-12-13 for step B2 of docs/amd-upgrade/memory-plan.md). With it on,
//! `MUD_VRAM_SQUEEZE` stands aside (`crate::squeeze::on`).
//!
//! Why: in the fast drive of 2026-12-13 (play-1797176300, 15:40-15:41) ours
//! went from 14.7 to 21.6 GB in 50 s while the budget the system gives us
//! flipped between 23.7 and 21.2 GB a dozen times in two seconds (other
//! programs taking the card); new textures were admitted up to 93 % of the
//! budget as last read, the dead copies went only after 10-30 s unused, and
//! once ours was over the budget the system paged our memory on every
//! submission: 150 ms a frame on the card, 6-10 fps. As the textures made
//! small for want of room (33,807) regrew at once, it overshot again.
//!
//! The line ([`line_of`]): `MUD_VRAM_TIER_AIM_MB` (12,000), or the lowest
//! budget of the last minute less a twelfth of it (at least 1.5 GB) if that
//! is lower: a budget cut by another program never finds us at 93 %.
//!
//! The tiers, on ours as the system counts it ([`raw_tier`]):
//! - green, under the line less 1.5 GB: the rules of before;
//! - warn, up to the line less 0.75 GB, reclaim up to the line less 0.25 GB,
//!   and emergency past it: at the sweep's own pace (once a second), every
//!   copy of a texture nothing holds unused for the drain's own 10 s goes
//!   (not only as much as ours is over a line).
//!
//! The tiers touch texture copies only, and only as the drain of before
//! does. Until 2026-12-13 evening they also
//! - let copies go after 5 and 2 s unused: a distant roof showed flat purple
//!   in standing runs (a copy still read, its memory taken by another
//!   texture); no tier lets one go sooner than [`SAFE_IDLE_MS`] (10 s) now;
//! - swept every 500 and 250 ms, let the spare batch buffers of the indirect
//!   executions go at every such sweep, let idle windows go without the
//!   windows' pause, and cut the idle time of windows and of our buffers: in
//!   standing runs (play-1797187222, and the first seconds of the run of
//!   17:57, in warn while ours was far under the budget) the whole picture
//!   flashed black and white frame by frame (458 of 690 frames), not once
//!   with the tiers off. None of that is the tiers' any more: the sweep's
//!   pace, windows, batch buffers and all our other buffers go by their own
//!   rules.
//!
//! Never a copy a slot or a list holds, in any tier: what a slot shows stays
//! on the card. (Until 2026-12-13 evening the emergency tier also let go of
//! copies only slots held, unused for 30 s by the sweep's count, and made
//! their slots show the stand-in: in a standing run with the budget capped
//! at 10 GB (play-1797181394) that turned 43,207 slots that showed buildings
//! into the gray or null stand-in, which the texture pass could not make
//! again while the card had no room. A slot's draws through the heap do not
//! all count as a use, so "unused" was not unseen.)
//!
//! In every tier what the title already let go of goes first, then the
//! rest by age ([`order`]). The tiers
//! never refuse a new texture: where the rules of before have no room, the
//! holes of the blocks there are take it all the same ([`holes_admit`]: no
//! new memory), or it is made at the levels that fit (`draw.rs`'s made-small
//! path, a top level of 256 texels a side at the least); never at a lower
//! setting. The textures made small get their levels back in every tier at
//! a pace by tier ([`regrow_rate`]: 256, 128, 64 MB/s; 32 MB/s in emergency
//! and while recovering), the latest made first ([`regrow_fit`]).
//! A growth of ours over 100 MB/s that would cross the line within 10 s
//! enters the next tier early ([`predicts`]). When the card's frame time
//! jumps over 3 times its median near the line ([`jumped`]), ours is drained
//! to the line less 3 GB and held there 20 s ([`Recovery`]): just under the
//! budget, the system does not bring back the memory it moved out (drive E).
//!
//! `MUD_VRAM_BUDGET_CAP_MB` (`crate::fit::card_budget`) fakes a lower budget
//! so a collapse can be made standing still.
//!
//! One line on every change of tier and once a second while not green
//! ([`line_text`]).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

const MB: u64 = 1 << 20;

/// Whether the tiers are on (`MUD_VRAM_TIERS=1`; off by default).
pub(crate) fn on() -> bool {
    if cfg!(test) {
        return false;
    }
    crate::chosen!("MUD_VRAM_TIERS")
}

/// `MUD_VRAM_TIER_AIM_MB` (12,000; at least 2,048): the most the line is.
fn aim() -> u64 {
    static MB_SET: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MB_SET.get_or_init(|| aim_of(std::env::var("MUD_VRAM_TIER_AIM_MB").ok().as_deref())) * MB
}

/// [`aim`] for the variable's text, in MB: unset, `0` or not a number
/// 12,000; at least 2,048.
fn aim_of(value: Option<&str>) -> u64 {
    match value.and_then(|v| v.trim().parse::<u64>().ok()) {
        None | Some(0) => 12_000,
        Some(mb) => mb.max(2_048),
    }
}

/// The least margin under the lowest budget ([`line_of`]).
const LEAST_MARGIN: u64 = 1_536 * MB;

/// The line for `aim` and the `low` budget of the last minute (0: none
/// seen): the aim, or the low budget less a twelfth of it (at least
/// [`LEAST_MARGIN`]) where that is lower.
pub(crate) fn line_of(aim: u64, low: u64) -> u64 {
    if low == 0 {
        return aim;
    }
    aim.min(low.saturating_sub((low / 12).max(LEAST_MARGIN)))
}

/// How near the line ours is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tier {
    Green,
    Warn,
    Reclaim,
    Emergency,
}

impl Tier {
    fn word(self) -> &'static str {
        match self {
            Tier::Green => "green",
            Tier::Warn => "warn",
            Tier::Reclaim => "reclaim",
            Tier::Emergency => "emergency",
        }
    }

    fn of(n: u8) -> Tier {
        match n {
            1 => Tier::Warn,
            2 => Tier::Reclaim,
            3 => Tier::Emergency,
            _ => Tier::Green,
        }
    }

    /// The tier after this one (emergency stays).
    fn next(self) -> Tier {
        match self {
            Tier::Green => Tier::Warn,
            Tier::Warn => Tier::Reclaim,
            Tier::Reclaim | Tier::Emergency => Tier::Emergency,
        }
    }
}

/// Where each tier begins, under the line.
const WARN_UNDER: u64 = 1_536 * MB;
const RECLAIM_UNDER: u64 = 768 * MB;
const EMERGENCY_UNDER: u64 = 256 * MB;
/// How far under a tier's beginning ours must be to step down from it: one
/// look's swing (some 100 MB) does not turn a tier on and off.
const STEP_DOWN: u64 = 256 * MB;

/// The tier of ours `used` against `line` alone.
pub(crate) fn raw_tier(used: u64, line: u64) -> Tier {
    if used >= line.saturating_sub(EMERGENCY_UNDER) {
        Tier::Emergency
    } else if used >= line.saturating_sub(RECLAIM_UNDER) {
        Tier::Reclaim
    } else if used >= line.saturating_sub(WARN_UNDER) {
        Tier::Warn
    } else {
        Tier::Green
    }
}

/// The tier of `used` against `line` from the tier `was`: up at once, down
/// only once ours is [`STEP_DOWN`] under where the tier it steps to ends.
pub(crate) fn tier_of(used: u64, line: u64, was: Tier) -> Tier {
    let raw = raw_tier(used, line);
    raw.max(was.min(raw_tier(used.saturating_add(STEP_DOWN), line)))
}

/// Ours growing faster than this (bytes a second) ...
const GROWTH_FAST: u64 = 100 * MB;
/// ... that would cross the line within this (ms) enters the next tier.
const GROWTH_WITHIN_MS: u64 = 10_000;
/// The looks the growth is measured over (ms).
const GROWTH_OVER_MS: u64 = 2_000;

/// How fast ours grew over `samples` (ms, ours; oldest first): bytes a
/// second from the first to the last, 0 when it fell or the looks span
/// under half a second.
pub(crate) fn growth_rate(samples: &[(u64, u64)]) -> u64 {
    let (Some(&(t0, u0)), Some(&(t1, u1))) = (samples.first(), samples.last()) else {
        return 0;
    };
    let ms = t1.saturating_sub(t0);
    if ms < 500 {
        return 0;
    }
    (u128::from(u1.saturating_sub(u0)) * 1000 / u128::from(ms)) as u64
}

/// Whether ours `used`, growing at `rate` bytes a second, enters the next
/// tier early: faster than [`GROWTH_FAST`] and at the `line` within
/// [`GROWTH_WITHIN_MS`].
pub(crate) fn predicts(used: u64, rate: u64, line: u64) -> bool {
    rate > GROWTH_FAST && used.saturating_add(rate.saturating_mul(GROWTH_WITHIN_MS) / 1000) >= line
}

/// The card's frame time over this many times its median ...
const JUMP_TIMES: f64 = 3.0;
/// ... and at least this long (ms; the card waits a fraction of a
/// millisecond a frame where the frame waits on the CPU) is a jump.
const JUMP_LEAST_MS: f64 = 8.0;
/// The card's frame times kept for the median (one a second).
const FRAME_SAMPLES: usize = 30;
/// The fewest for a median.
const FRAME_LEAST: usize = 5;

/// The median of `samples` (none: 0).
pub(crate) fn median(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut s = samples.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 }
}

/// Whether the card's frame time `ms` jumped against the earlier ones
/// (`history`): over [`JUMP_TIMES`] their median, at least [`JUMP_LEAST_MS`],
/// with [`FRAME_LEAST`] of them at least.
pub(crate) fn jumped(ms: f64, history: &[f64]) -> bool {
    history.len() >= FRAME_LEAST && ms >= JUMP_LEAST_MS && ms > JUMP_TIMES * median(history)
}

/// Near the line for the recovery rule: within this of it.
const RECOVER_NEAR: u64 = 1_024 * MB;
/// The recovery drains to the line less this ...
const RECOVER_UNDER: u64 = 3_072 * MB;
/// ... and holds there this long (ms) ...
const RECOVER_HOLD_MS: u64 = 20_000;
/// ... giving up after this long (ms) if it never gets there ...
const RECOVER_MOST_MS: u64 = 90_000;
/// ... and none begins again for this long (ms) after one ends.
const RECOVER_AGAIN_MS: u64 = 30_000;

/// A drain after the card's frame time jumped near the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Recovery {
    pub(crate) began: u64,
    /// When ours was first under the line less [`RECOVER_UNDER`].
    pub(crate) under_since: Option<u64>,
    /// Ours when it began.
    pub(crate) used: u64,
}

/// Whether a jump of the card's frame time near the line begins a recovery:
/// ours `used` within [`RECOVER_NEAR`] of the `line`, or over the `budget`;
/// and none ended within [`RECOVER_AGAIN_MS`] of `now` (`ended`, 0: never).
pub(crate) fn recovery_begins(used: u64, line: u64, budget: u64, now: u64, ended: u64) -> bool {
    let near = used.saturating_add(RECOVER_NEAR) >= line || (budget > 0 && used > budget);
    near && (ended == 0 || now >= ended + RECOVER_AGAIN_MS)
}

/// How a recovery goes on at `now` with ours `used` against the `line`:
/// `Some` while it lasts, `None` once it held [`RECOVER_HOLD_MS`] under the
/// line less [`RECOVER_UNDER`] or gave up after [`RECOVER_MOST_MS`].
pub(crate) fn recovery_step(r: Recovery, now: u64, used: u64, line: u64) -> Option<Recovery> {
    let under = used < line.saturating_sub(RECOVER_UNDER);
    let under_since = r.under_since.or(under.then_some(now));
    if under_since.is_some_and(|at| now >= at + RECOVER_HOLD_MS) || now >= r.began + RECOVER_MOST_MS {
        return None;
    }
    Some(Recovery { under_since, ..r })
}

/// The line the tiers go by: the line, or while recovering the line less
/// 1.5 GB, so that green begins at the line less 3 GB.
pub(crate) fn effective_line(line: u64, recovering: bool) -> u64 {
    if recovering { line.saturating_sub(RECOVER_UNDER - WARN_UNDER) } else { line }
}

/// What one sweep does in a tier that is not green.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sweep {
    pub(crate) tier: Tier,
    /// The least time a copy goes unused to go (ms): never under
    /// [`SAFE_IDLE_MS`].
    pub(crate) idle_ms: u64,
}

/// The least time (ms) a copy must go unused, by the sweep's count, for any
/// tier to let it go: the drain's own rule (`MUD_DRAIN_IDLE_S`, 10 s), never
/// less. (2026-12-13 evening: the tiers let go of copies unused for 2-5 s;
/// a copy's use is counted coarsely for textures drawn every frame, and in
/// standing runs capped at 10 GB (play-1797184402, play-1797184709) 685 and
/// 1,679 of the copies so let go were asked for again within 2.5 s and 5 s
/// (240 and 258 without the tiers), and a distant roof showed flat purple
/// for the whole run: a copy let go while still read, its memory taken by
/// another texture. The drain's 10 s never let go of it.)
pub(crate) const SAFE_IDLE_MS: u64 = 10_000;

/// The least idle time of the tiers' sweeps with the drain's own rule
/// `drain` (`crate::vram::drain_idle_ms`, none: off): that, at least
/// [`SAFE_IDLE_MS`].
pub(crate) fn tier_idle_ms(drain: Option<u64>) -> u64 {
    drain.unwrap_or(0).max(SAFE_IDLE_MS)
}

/// The sweep in `tier` with copies going after `idle_ms` unused (at least
/// [`SAFE_IDLE_MS`]): none in green. The tiers differ from the drain of
/// before in how much they let go and in what order, not in what counts as
/// unused nor in how often the sweep comes.
pub(crate) fn sweep_for(tier: Tier, idle_ms: u64) -> Option<Sweep> {
    (tier != Tier::Green).then_some(Sweep { tier, idle_ms: idle_ms.max(SAFE_IDLE_MS) })
}

/// Whether a copy held by `lists` (its `Arc`'s count) and `references` (its
/// resource's: each slot that views it keeps one) is one the tiers may let
/// go: held by nothing but its texture. A slot's copy never goes.
pub(crate) fn unheld(lists: usize, references: u32) -> bool {
    lists <= 1 && references <= 1
}

/// The order in which the `sweep` lets `candidates` go, and what each
/// counts as given back (its bytes): first what the title let go of
/// (`crate::vram::Backing`), then the rest, the longest unused first. Never
/// one unused for less than the sweep's idle time (tenths of a second in
/// `idle`).
pub(crate) fn order(candidates: &[crate::vram::Candidate], sweep: Sweep) -> Vec<(usize, u64)> {
    use crate::vram::Backing;
    let least = sweep.idle_ms.max(SAFE_IDLE_MS) / 100;
    let (mut title, mut old): (Vec<&crate::vram::Candidate>, Vec<&crate::vram::Candidate>) =
        candidates.iter().filter(|c| c.idle >= least).partition(|c| c.backing != Backing::Held);
    title.sort_by_key(|c| (c.backing, std::cmp::Reverse(c.idle), c.at));
    old.sort_by_key(|c| (std::cmp::Reverse(c.idle), c.at));
    title.iter().chain(&old).map(|c| (c.at, c.bytes)).collect()
}

/// Holes in the blocks of textures that take new textures where the rules
/// of before have no room ([`holes_admit`]).
const HOLES_ENOUGH: u64 = 8 * MB;

/// Whether `holes` bytes of room in the blocks there are take new textures
/// where the rules of before say the card has no room (from 95 % of the
/// budget they count no holes): a texture cut from a hole takes no more of
/// the card, and one held back shows nothing.
pub(crate) fn holes_admit(holes: u64) -> bool {
    holes >= HOLES_ENOUGH
}

/// The pace the textures made small regrow at in `tier` (bytes a second;
/// `recovering`: [`Recovery`]): 256 MB/s in green, 128 in warn, 64 in
/// reclaim, 32 in emergency and while recovering. Never none: a texture
/// drawn at a few levels gets them back within seconds where the card has
/// room for them (`crate::resource::room_left`, or the holes).
pub(crate) fn regrow_rate(tier: Tier, recovering: bool) -> u64 {
    match tier {
        _ if recovering => 32 * MB,
        Tier::Green => 256 * MB,
        Tier::Warn => 128 * MB,
        Tier::Reclaim => 64 * MB,
        Tier::Emergency => 32 * MB,
    }
}

/// The regrow's bytes `tokens` at `last` (ms) refilled to `now` at `rate`
/// bytes a second, holding a second's worth at most.
pub(crate) fn refill(tokens: u64, last: u64, now: u64, rate: u64) -> u64 {
    tokens.saturating_add(rate.saturating_mul(now.saturating_sub(last)) / 1000).min(rate)
}

/// Of the last `n` of `made` (title memory, bytes; the latest last), how
/// many regrow from the latest with `tokens` bytes, and their bytes: as many
/// as fit, and one too large alone when the tokens are full (`full`).
pub(crate) fn fit(made: &[(u64, u64)], n: usize, tokens: u64, full: u64) -> (usize, u64) {
    let mut taken = (0usize, 0u64);
    for &(_, len) in made.iter().rev().take(n) {
        if taken.1.saturating_add(len) > tokens && !(taken.0 == 0 && tokens >= full) {
            break;
        }
        taken = (taken.0 + 1, taken.1.saturating_add(len));
    }
    taken
}

/// The lowest of the budgets noted in the last minute (`samples`: ms,
/// budget; oldest first) at `now`, with those older dropped; 0: none.
pub(crate) fn low_water(samples: &mut VecDeque<(u64, u64)>, now: u64) -> u64 {
    while samples.front().is_some_and(|&(at, _)| now >= at + LOW_OVER_MS) && samples.len() > 1 {
        samples.pop_front();
    }
    samples.iter().map(|&(_, b)| b).min().unwrap_or(0)
}

/// The budgets of the last minute count for the line.
const LOW_OVER_MS: u64 = 60_000;

/// The budgets noted (ms, bytes).
static LOWS: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());

/// The system said the card's budget is `budget` (every look at the card's
/// memory, `crate::host`): kept a minute for the line's low-water mark. It
/// flips 23.7 to 21.2 GB and back several times a second when other
/// programs take the card, and the line must go by the low.
pub(crate) fn note_budget(budget: u64) {
    if budget == 0 || !on() {
        return;
    }
    let now = crate::host::now_ms();
    let mut lows = LOWS.lock().unwrap_or_else(|e| e.into_inner());
    let same = lows.back().is_some_and(|&(at, b)| b == budget && now < at + 250);
    if !same {
        if lows.len() >= 4_096 {
            lows.pop_front();
        }
        lows.push_back((now, budget));
    }
}

/// The tier at the last look ([`Tier::of`]).
static TIER: AtomicU8 = AtomicU8::new(0);
/// The effective line at the last look (bytes; 0: none yet).
static LINE: AtomicU64 = AtomicU64::new(0);

/// The tier now (green when off).
pub(crate) fn tier() -> Tier {
    if !on() { Tier::Green } else { Tier::of(TIER.load(Relaxed)) }
}

/// Whether a tier past green is on now.
pub(crate) fn active() -> bool {
    tier() != Tier::Green
}

/// Whether a recovery drain is on now ([`Recovery`]).
static RECOVERING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The bytes of holes in the blocks of textures that new textures may take
/// where the rules of before have no room (`crate::resource::room`,
/// `draw.rs`'s made-small path and regrow): none when off, or under
/// [`HOLES_ENOUGH`].
pub(crate) fn holes_free() -> u64 {
    if !on() {
        return 0;
    }
    let (usable, sparse) = crate::pool::room_parts();
    let holes = usable.saturating_add(sparse);
    if holes_admit(holes) { holes } else { 0 }
}

/// `crate::resource::room` said no by the rules of before: whether the holes
/// take new textures all the same ([`holes_admit`]; never when off).
pub(crate) fn room_in_holes() -> bool {
    let yes = holes_free() > 0;
    if yes {
        COUNTS[0].fetch_add(1, Relaxed);
    }
    yes
}

/// A texture made small over the budget went into the holes (`draw.rs`).
pub(crate) fn small_in_holes() {
    COUNTS[1].fetch_add(1, Relaxed);
}

/// Since the start: askings for room the holes answered where the rules of
/// before had none (0); textures made small over the budget into the holes
/// (1); bytes the textures made small regrew (2).
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The regrow's tokens and when they were last refilled (ms).
static REGROW: Mutex<(u64, u64)> = Mutex::new((0, 0));

/// The regrow's pace now ([`regrow_rate`]).
fn regrow_rate_now() -> u64 {
    regrow_rate(tier(), RECOVERING.load(Relaxed))
}

/// Of the last `n` of the textures made small (`made`, the latest last), how
/// many regrow now (`draw.rs`'s `regrow_small`): `n` when off; else as many
/// as the tier's pace allows ([`regrow_rate`], [`fit`]), the latest first.
pub(crate) fn regrow_fit(made: &[(u64, u64)], n: usize) -> usize {
    if !on() || n == 0 {
        return n;
    }
    let rate = regrow_rate_now();
    let now = crate::host::now_ms();
    let mut r = REGROW.lock().unwrap_or_else(|e| e.into_inner());
    let tokens = if r.1 == 0 { rate } else { refill(r.0, r.1, now, rate) };
    let (count, bytes) = fit(made, n, tokens, rate);
    *r = (tokens.saturating_sub(bytes), now.max(1));
    COUNTS[2].fetch_add(bytes, Relaxed);
    count
}

/// The card's frame times (ms, one a second) for [`jumped`].
static FRAMES: Mutex<VecDeque<f64>> = Mutex::new(VecDeque::new());
/// When the card's frame time last jumped (ms; 0: never), and its ms ×
/// 1000 and the median's.
static JUMP: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The card's frame time this second was `ms` (`crate::host`'s frame line:
/// its "on the GPU"): a jump over its median is noted for the next look.
pub(crate) fn card_frame_ms(ms: f64) {
    if !on() || !ms.is_finite() {
        return;
    }
    let mut frames = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    let history: Vec<f64> = frames.iter().copied().collect();
    if jumped(ms, &history) {
        JUMP[1].store((ms * 1000.0) as u64, Relaxed);
        JUMP[2].store((median(&history) * 1000.0) as u64, Relaxed);
        JUMP[0].store(crate::host::now_ms().max(1), Relaxed);
    }
    if frames.len() >= FRAME_SAMPLES {
        frames.pop_front();
    }
    frames.push_back(ms);
}

/// What was let go since the start, for the lines' differences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Released {
    pub(crate) textures: u64,
    pub(crate) texture_bytes: u64,
    /// Of them what the title had let go of (unmapped, changed, levels).
    pub(crate) title_bytes: u64,
    pub(crate) windows: u64,
    pub(crate) window_bytes: u64,
    pub(crate) buffers: u64,
    pub(crate) regrown: u64,
    pub(crate) made_small: u64,
    /// Askings for room the holes answered where the rules of before had
    /// none, and textures made small over the budget into the holes.
    pub(crate) by_holes: u64,
    pub(crate) small_in_holes: u64,
}

impl Released {
    fn now() -> Released {
        let [textures, texture_bytes] = crate::vram::let_go_counts();
        let title_bytes = (0..3).map(|i| crate::vram::LET_GO_AS[i][1].load(Relaxed)).sum();
        Released {
            textures,
            texture_bytes,
            title_bytes,
            windows: crate::shadow::RULED_COUNTS[0].load(Relaxed),
            window_bytes: crate::shadow::RULED_BYTES.load(Relaxed),
            buffers: crate::vram::TRIMMED[0].load(Relaxed),
            regrown: COUNTS[2].load(Relaxed),
            made_small: crate::draw::HEAP_TEXTURES_SMALL[0].load(Relaxed),
            by_holes: COUNTS[0].load(Relaxed),
            small_in_holes: COUNTS[1].load(Relaxed),
        }
    }

    /// What went from `before` to this.
    pub(crate) fn since(self, b: Released) -> Released {
        Released {
            textures: self.textures.saturating_sub(b.textures),
            texture_bytes: self.texture_bytes.saturating_sub(b.texture_bytes),
            title_bytes: self.title_bytes.saturating_sub(b.title_bytes),
            windows: self.windows.saturating_sub(b.windows),
            window_bytes: self.window_bytes.saturating_sub(b.window_bytes),
            buffers: self.buffers.saturating_sub(b.buffers),
            regrown: self.regrown.saturating_sub(b.regrown),
            made_small: self.made_small.saturating_sub(b.made_small),
            by_holes: self.by_holes.saturating_sub(b.by_holes),
            small_in_holes: self.small_in_holes.saturating_sub(b.small_in_holes),
        }
    }
}

/// What a line says.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Said {
    pub(crate) tier: Tier,
    pub(crate) was: Tier,
    pub(crate) used: u64,
    pub(crate) line: u64,
    pub(crate) effective: u64,
    pub(crate) budget: u64,
    pub(crate) low: u64,
    pub(crate) growth: u64,
    pub(crate) early: bool,
    pub(crate) recovering: bool,
    pub(crate) ms: u64,
    pub(crate) d: Released,
    pub(crate) total_small: u64,
}

/// The line of the tiers.
pub(crate) fn line_text(s: &Said) -> String {
    let mb = |b: u64| b / MB;
    let rate = |b: u64| b as f64 / MB as f64 / (s.ms.max(1) as f64 / 1000.0);
    let head = if s.was == s.tier {
        format!("tier {} still", s.tier.word())
    } else {
        format!("tier {} -> {}", s.was.word(), s.tier.word())
    };
    format!(
        "VRAM tiers (MUD_VRAM_TIERS): {head}; ours {} MB, line {} MB{} (aim {} MB, lowest budget of the last 60 s {} MB), budget {} MB; \
         growth {} MB/s{}; released in the last {:.1} s: {} textures {} MB nothing held (of them {} MB the title had let go of), {} idle \
         windows {} MB, {} MB of our idle buffers (windows and buffers by their own rules); regrow {:.0} MB/s (at most {} MB/s in this tier); made \
         small {} ({} since the start); where the rules of before had no room the holes took new textures {} times, made small over the \
         budget {}",
        mb(s.used),
        mb(s.line),
        if s.recovering { format!(", recovering: the tiers go by {} MB until ours held 20 s under {} MB", mb(s.effective), mb(s.line.saturating_sub(RECOVER_UNDER))) } else { String::new() },
        mb(aim()),
        mb(s.low),
        mb(s.budget),
        mb(s.growth),
        if s.early { ", would cross the line within 10 s: a tier early" } else { "" },
        s.ms as f64 / 1000.0,
        s.d.textures,
        mb(s.d.texture_bytes),
        mb(s.d.title_bytes),
        s.d.windows,
        mb(s.d.window_bytes),
        mb(s.d.buffers),
        rate(s.d.regrown),
        mb(regrow_rate(s.tier, s.recovering)),
        s.d.made_small,
        s.total_small,
        s.d.by_holes,
        s.d.small_in_holes,
    )
}

/// What the tiers keep between looks.
struct State {
    tier: Tier,
    growth: VecDeque<(u64, u64)>,
    recovery: Option<Recovery>,
    recovery_ended: u64,
    /// The jump last acted on ([`JUMP`]'s time).
    jump_seen: u64,
    /// When the last line was said, and the counts then.
    said_at: u64,
    before: Option<Released>,
}

static STATE: Mutex<State> = Mutex::new(State {
    tier: Tier::Green,
    growth: VecDeque::new(),
    recovery: None,
    recovery_ended: 0,
    jump_seen: 0,
    said_at: 0,
    before: None,
});

/// One look of the textures' sweep (`crate::resource::let_go_idle`) with
/// the `budget` and ours `used` as the system counts them now, at `now`
/// (ms): the tier, said in the log, and the sweep it asks for (none in
/// green, or off).
pub(crate) fn look(budget: u64, used: u64, now: u64) -> Option<Sweep> {
    if !on() {
        return None;
    }
    note_budget(budget);
    let low = {
        let mut lows = LOWS.lock().unwrap_or_else(|e| e.into_inner());
        low_water(&mut lows, now)
    };
    let line = line_of(aim(), if low == 0 { budget } else { low });
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.before.is_none() {
        tracing::info!(
            "the card's memory goes by a hard line with tiers (MUD_VRAM_TIERS): the line {} MB now (MUD_VRAM_TIER_AIM_MB {} MB, or the lowest \
             budget of the last minute less a twelfth, at least 1.5 GB); warn from 1.5 GB under it, reclaim from 0.75 GB, emergency from \
             0.25 GB; the sweep, at its own pace, lets go of every copy nothing holds unused for 10 s and more (the drain's own rule, \
             never less), never what a slot shows, and nothing but texture copies; the holes take new textures where the card has no room; textures made small regrow at \
             256/128/64 MB/s by tier (32 in emergency)",
            line / MB,
            aim() / MB,
        );
        s.before = Some(Released::now());
        s.said_at = now;
    }
    // The growth of the last two seconds.
    s.growth.push_back((now, used));
    while s.growth.front().is_some_and(|&(at, _)| now >= at + GROWTH_OVER_MS) && s.growth.len() > 2 {
        s.growth.pop_front();
    }
    let samples: Vec<(u64, u64)> = s.growth.iter().copied().collect();
    let growth = growth_rate(&samples);
    // The recovery rule.
    let jump = JUMP[0].load(Relaxed);
    if jump != 0 && jump != s.jump_seen {
        s.jump_seen = jump;
        if s.recovery.is_none() && recovery_begins(used, line, budget, now, s.recovery_ended) {
            s.recovery = Some(Recovery { began: now, under_since: None, used });
            tracing::info!(
                "VRAM tiers (MUD_VRAM_TIERS): the card's frame time jumped to {:.1} ms against a median of {:.1} ms with ours at {} MB against \
                 the line {} MB (budget {} MB): draining to {} MB and holding there 20 s, so the system brings our memory back",
                JUMP[1].load(Relaxed) as f64 / 1000.0,
                JUMP[2].load(Relaxed) as f64 / 1000.0,
                used / MB,
                line / MB,
                budget / MB,
                line.saturating_sub(RECOVER_UNDER) / MB,
            );
        }
    }
    if let Some(r) = s.recovery {
        s.recovery = recovery_step(r, now, used, line);
        if s.recovery.is_none() {
            s.recovery_ended = now;
            tracing::info!(
                "VRAM tiers (MUD_VRAM_TIERS): recovery over after {} ms ({}): ours {} MB -> {} MB, the line {} MB",
                now.saturating_sub(r.began),
                if r.under_since.is_some() { "held 20 s under the line less 3 GB" } else { "gave up: never under the line less 3 GB in 90 s" },
                r.used / MB,
                used / MB,
                line / MB,
            );
        }
    }
    let recovering = s.recovery.is_some();
    RECOVERING.store(recovering, Relaxed);
    let effective = effective_line(line, recovering);
    let was = s.tier;
    let mut tier = tier_of(used, effective, was);
    let early = predicts(used, growth, effective) && tier < Tier::Emergency;
    if early {
        tier = tier.max(raw_tier(used, effective).next());
    }
    s.tier = tier;
    TIER.store(tier as u8, Relaxed);
    LINE.store(effective, Relaxed);
    // The line: on every change, and once a second while not green.
    if tier != was || (tier != Tier::Green && now >= s.said_at + 1_000) {
        let now_counts = Released::now();
        let d = now_counts.since(s.before.unwrap_or_default());
        let said = Said {
            tier,
            was,
            used,
            line,
            effective,
            budget,
            low,
            growth,
            early,
            recovering,
            ms: now.saturating_sub(s.said_at),
            d,
            total_small: now_counts.made_small,
        };
        tracing::info!("{}", line_text(&said));
        s.before = Some(now_counts);
        s.said_at = now;
    } else if tier == Tier::Green {
        // (In green the next line counts from now.)
        s.before = Some(Released::now());
        s.said_at = now;
    }
    sweep_for(tier, tier_idle_ms(crate::vram::drain_idle_ms()))
}

/// The plan of the textures' sweep for `sweep`: a drain in [`order`]'s
/// order (which keeps to its own most, so no limit but that), of copies
/// unused for the tier's least.
pub(crate) fn plan(sweep: Sweep) -> crate::vram::Plan {
    crate::vram::Plan { idle_ms: sweep.idle_ms, most: u64::MAX - 1, drain: true, empties_only: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vram::{Backing, Candidate};

    const GB: u64 = 1 << 30;

    #[test]
    fn the_line_is_the_aim_or_the_low_budget_less_a_twelfth() {
        assert_eq!(aim_of(None), 12_000);
        assert_eq!(aim_of(Some("0")), 12_000);
        assert_eq!(aim_of(Some("x")), 12_000);
        assert_eq!(aim_of(Some(" 10000 ")), 10_000);
        assert_eq!(aim_of(Some("100")), 2_048);
        let aim = 12_000 * MB;
        // The fast drive: the budget's low 21,224 MB; less a twelfth (1,768)
        // is 19,456 MB: the aim.
        assert_eq!(line_of(aim, 21_224 * MB), aim);
        // A fake cap of 12,000 MB: less 1.5 GB (more than a twelfth).
        assert_eq!(line_of(aim, 12_000 * MB), 12_000 * MB - LEAST_MARGIN);
        // A budget of 30 GB with an aim of 30 GB: less a twelfth, 2.5 GB.
        assert_eq!(line_of(30 * GB, 30 * GB), 30 * GB - 30 * GB / 12);
        // No budget seen: the aim.
        assert_eq!(line_of(aim, 0), aim);
    }

    #[test]
    fn the_low_water_mark_holds_a_minute() {
        let mut lows: VecDeque<(u64, u64)> = VecDeque::new();
        // The budget flips 23.7 <-> 21.2 GB.
        for (i, b) in [23_748, 21_224, 23_748, 21_224, 23_748].into_iter().enumerate() {
            lows.push_back((1_000 + i as u64 * 50, b * MB));
        }
        assert_eq!(low_water(&mut lows, 2_000), 21_224 * MB);
        lows.push_back((30_000, 23_748 * MB));
        assert_eq!(low_water(&mut lows, 50_000), 21_224 * MB);
        // A minute after the last low: gone.
        assert_eq!(low_water(&mut lows, 61_201), 23_748 * MB);
        assert_eq!(lows.len(), 1);
        assert_eq!(low_water(&mut VecDeque::new(), 0), 0);
    }

    #[test]
    fn tiers_by_the_line_with_a_step_down_margin() {
        let line = 12 * GB;
        assert_eq!(raw_tier(line - WARN_UNDER - 1, line), Tier::Green);
        assert_eq!(raw_tier(line - WARN_UNDER, line), Tier::Warn);
        assert_eq!(raw_tier(line - RECLAIM_UNDER, line), Tier::Reclaim);
        assert_eq!(raw_tier(line - EMERGENCY_UNDER, line), Tier::Emergency);
        assert_eq!(raw_tier(line + GB, line), Tier::Emergency);
        // Up at once.
        assert_eq!(tier_of(line - EMERGENCY_UNDER, line, Tier::Green), Tier::Emergency);
        // Down only 256 MB under where the tier begins.
        assert_eq!(tier_of(line - EMERGENCY_UNDER - 100 * MB, line, Tier::Emergency), Tier::Emergency);
        assert_eq!(tier_of(line - EMERGENCY_UNDER - STEP_DOWN, line, Tier::Emergency), Tier::Emergency);
        assert_eq!(tier_of(line - EMERGENCY_UNDER - STEP_DOWN - MB, line, Tier::Emergency), Tier::Reclaim);
        assert_eq!(tier_of(line - WARN_UNDER - 100 * MB, line, Tier::Warn), Tier::Warn);
        assert_eq!(tier_of(line - WARN_UNDER - STEP_DOWN - MB, line, Tier::Warn), Tier::Green);
        // From emergency far down: green at once.
        assert_eq!(tier_of(4 * GB, line, Tier::Emergency), Tier::Green);
        assert_eq!(Tier::Green.next(), Tier::Warn);
        assert_eq!(Tier::Emergency.next(), Tier::Emergency);
    }

    #[test]
    fn fast_growth_toward_the_line_enters_a_tier_early() {
        // 15:40:50 -> 15:41:10: 17.2 -> 21.0 GB, 190 MB/s.
        let samples = [(0, 10 * GB), (1_000, 10 * GB + 95 * MB), (2_000, 10 * GB + 190 * MB)];
        let rate = growth_rate(&samples);
        assert_eq!(rate, 95 * MB);
        let fast = [(0, 9 * GB), (2_000, 9 * GB + 400 * MB)];
        assert_eq!(growth_rate(&fast), 200 * MB);
        // 9.4 GB + 10 s at 200 MB/s = 11.4 GB: under a line of 12 GB.
        assert!(!predicts(9 * GB + 400 * MB, 200 * MB, 12 * GB));
        // 10.2 GB + 2 GB >= 12 GB.
        assert!(predicts(10 * GB + 200 * MB, 200 * MB, 12 * GB));
        // Slow growth never.
        assert!(!predicts(11 * GB, 90 * MB, 12 * GB));
        // Falling, or too short a span: none.
        assert_eq!(growth_rate(&[(0, 10 * GB), (1_000, 9 * GB)]), 0);
        assert_eq!(growth_rate(&[(0, 9 * GB), (400, 10 * GB)]), 0);
        assert_eq!(growth_rate(&[]), 0);
    }

    #[test]
    fn a_jump_of_the_card_s_frame_time_near_the_line_begins_a_recovery() {
        let calm = [0.2, 0.5, 0.3, 0.4, 0.2, 0.5];
        assert!((median(&calm) - 0.35).abs() < 1e-9);
        // The collapse: 149.8 ms against a median of 0.35.
        assert!(jumped(149.8, &calm));
        // A small jump is no jump: under 8 ms.
        assert!(!jumped(5.0, &calm));
        // A frame bound by the card: 20 ms median, 45 ms no jump, 70 ms one.
        let gpu = [20.0, 21.0, 19.0, 20.0, 22.0];
        assert!(!jumped(45.0, &gpu));
        assert!(jumped(70.0, &gpu));
        // Too few samples.
        assert!(!jumped(150.0, &calm[..3]));
        let line = 12 * GB;
        // Within 1 GB of the line, or over the budget.
        assert!(recovery_begins(line - 900 * MB, line, 21 * GB, 100_000, 0));
        assert!(!recovery_begins(line - 2 * GB, line, 21 * GB, 100_000, 0));
        assert!(recovery_begins(9 * GB, line, 8 * GB, 100_000, 0));
        // Not within 30 s of the last one's end.
        assert!(!recovery_begins(line, line, 21 * GB, 100_000, 80_000));
        assert!(recovery_begins(line, line, 21 * GB, 110_000, 80_000));
    }

    #[test]
    fn a_recovery_drains_to_the_line_less_3_gb_and_holds_20_s() {
        let line = 12 * GB;
        // The tiers go by 1.5 GB less: green from 9 GB.
        assert_eq!(effective_line(line, true), line - 1_536 * MB);
        assert_eq!(effective_line(line, false), line);
        // Ours 1 GB under the line: an emergency while recovering.
        assert_eq!(raw_tier(line - GB, effective_line(line, true)), Tier::Emergency);
        assert_eq!(raw_tier(line - GB, line), Tier::Warn);
        assert_eq!(raw_tier(9 * GB - MB, effective_line(line, true)), Tier::Green);
        let r = Recovery { began: 0, under_since: None, used: line };
        let r = recovery_step(r, 1_000, 10 * GB, line).expect("still over 9 GB");
        assert_eq!(r.under_since, None);
        let r = recovery_step(r, 5_000, 9 * GB - MB, line).expect("under: the hold begins");
        assert_eq!(r.under_since, Some(5_000));
        assert!(recovery_step(r, 24_999, 9 * GB - MB, line).is_some());
        assert!(recovery_step(r, 25_000, 9 * GB - MB, line).is_none());
        // Never under: given up after 90 s.
        let never = Recovery { began: 0, under_since: None, used: line };
        assert!(recovery_step(never, 89_999, 11 * GB, line).is_some());
        assert!(recovery_step(never, 90_000, 11 * GB, line).is_none());
    }

    #[test]
    fn each_tier_sweeps_as_it_says() {
        assert_eq!(sweep_for(Tier::Green, 10_000), None);
        for tier in [Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            assert_eq!(sweep_for(tier, 10_000), Some(Sweep { tier, idle_ms: 10_000 }));
        }
    }

    /// 2026-12-13 evening: the tiers change nothing but how texture copies
    /// go. The sweep's pace, windows, the spare batch buffers and our other
    /// buffers keep their own rules whatever the tier (with the tiers letting
    /// those go faster, standing runs flashed black and white frame by
    /// frame). Off in tests, the tier reads green, so the hooks other modules
    /// ask (`active`, through `crate::squeeze`'s and the keep-recent rule's)
    /// say nothing past it.
    #[test]
    fn the_tiers_leave_windows_buffers_and_the_sweeps_pace_alone() {
        assert_eq!(tier(), Tier::Green);
        assert!(!active());
        // What the tiers ask of the sweep is a texture drain alone, at the
        // drain's own idle time.
        for tier in [Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            let sweep = sweep_for(tier, tier_idle_ms(None)).unwrap();
            let p = plan(sweep);
            assert!(p.drain && !p.empties_only);
            assert_eq!(p.idle_ms, SAFE_IDLE_MS);
        }
        // And in the sources: the host asks the tiers only for the budget
        // and the card's frame time, the windows and the drain's floor not
        // at all.
        let host = include_str!("host.rs");
        let asked: Vec<&str> = host.match_indices("crate::vram_tiers::").map(|(at, _)| host[at..].split('(').next().unwrap_or("")).collect();
        assert!(
            asked.iter().all(|a| *a == "crate::vram_tiers::note_budget" || *a == "crate::vram_tiers::card_frame_ms"),
            "the host asks the tiers for {asked:?}"
        );
        assert!(!include_str!("shadow.rs").contains("vram_tiers"), "windows go by their own rules");
        assert!(!include_str!("vram.rs").contains("crate::vram_tiers::"), "the drain's floor, the windows' aim rule and our buffers are not the tiers'");
    }

    /// 2026-12-13 evening: no tier lets a copy go sooner than the drain's
    /// 10 s (a roof showed flat purple when they let go after 2-5 s).
    #[test]
    fn no_tier_lets_a_copy_go_sooner_than_the_drain_does() {
        // The drain's rule as set, off, or lower: 10 s at the least.
        assert_eq!(tier_idle_ms(Some(10_000)), 10_000);
        assert_eq!(tier_idle_ms(None), SAFE_IDLE_MS);
        assert_eq!(tier_idle_ms(Some(2_000)), SAFE_IDLE_MS);
        assert_eq!(tier_idle_ms(Some(30_000)), 30_000);
        // Asked for less: 10 s all the same.
        for tier in [Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            assert_eq!(sweep_for(tier, 2_000).map(|s| s.idle_ms), Some(SAFE_IDLE_MS));
        }
        // Copies unused for 2, 5 and 9.9 s are never in the order, in any
        // tier, whatever the title has of them.
        let candidates = [
            c(1, 8 * MB, 20, Backing::Held),
            c(2, 8 * MB, 50, Backing::Held),
            c(3, 8 * MB, 99, Backing::Gone),
            c(4, 8 * MB, 100, Backing::Held),
        ];
        for tier in [Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            let sweep = Sweep { tier, idle_ms: 2_000 };
            assert_eq!(order(&candidates, sweep), vec![(4, 8 * MB)]);
        }
    }

    fn c(at: usize, bytes: u64, idle: u64, backing: Backing) -> Candidate {
        Candidate { at, block: Some(0), bytes, idle, backing }
    }

    #[test]
    fn the_title_s_let_go_first_then_the_longest_unused() {
        let candidates = [
            c(1, 8 * MB, 600, Backing::Held),
            c(2, 8 * MB, 300, Backing::Held),
            c(3, 8 * MB, 250, Backing::Gone),
            c(4, 8 * MB, 10, Backing::Gone),
            c(5, 8 * MB, 145, Backing::Held),
            c(6, 8 * MB, 800, Backing::Held),
            c(7, 8 * MB, 400, Backing::Held),
            c(8, 8 * MB, 210, Backing::Changed),
        ];
        let ats = |o: Vec<(usize, u64)>| o.into_iter().map(|(at, _)| at).collect::<Vec<_>>();
        // The title's (not 4: used within 10 s), then the longest unused.
        for tier in [Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            let sweep = Sweep { tier, idle_ms: 10_000 };
            assert_eq!(ats(order(&candidates, sweep)), vec![3, 8, 6, 1, 7, 2, 5]);
            // What each counts as given back: its bytes.
            assert!(order(&candidates, sweep).iter().all(|&(_, b)| b == 8 * MB));
        }
    }

    /// 2026-12-13 evening: no copy a slot views goes, in any tier (the
    /// emergency tier's did, and buildings went gray and black).
    #[test]
    fn a_copy_a_slot_or_a_list_holds_never_goes() {
        assert!(unheld(1, 1));
        assert!(!unheld(2, 1), "a list holds it");
        assert!(!unheld(1, 2), "a slot views it");
        assert!(!unheld(1, 40), "slots view it");
    }

    #[test]
    fn the_holes_take_new_textures_where_the_card_has_no_room() {
        assert!(!holes_admit(0));
        assert!(!holes_admit(8 * MB - 1));
        assert!(holes_admit(8 * MB));
        // The capped run: 1,757 MB of holes while textures waited.
        assert!(holes_admit(1_757 * MB));
    }

    #[test]
    fn the_textures_made_small_regrow_in_every_tier_at_its_pace() {
        assert_eq!(regrow_rate(Tier::Green, false), 256 * MB);
        assert_eq!(regrow_rate(Tier::Warn, false), 128 * MB);
        assert_eq!(regrow_rate(Tier::Reclaim, false), 64 * MB);
        assert_eq!(regrow_rate(Tier::Emergency, false), 32 * MB);
        // Recovering: 32 MB/s whatever the tier; never none.
        assert_eq!(regrow_rate(Tier::Green, true), 32 * MB);
        for tier in [Tier::Green, Tier::Warn, Tier::Reclaim, Tier::Emergency] {
            for recovering in [false, true] {
                assert!(regrow_rate(tier, recovering) > 0);
            }
        }
        let green = 256 * MB;
        assert_eq!(refill(0, 1_000, 1_500, green), 128 * MB);
        assert_eq!(refill(100 * MB, 1_000, 3_000, green), green);
        assert_eq!(refill(0, 1_000, 1_500, 64 * MB), 32 * MB);
        // 600 textures of 1 MB (the latest last): 256 of them with full tokens.
        let made: Vec<(u64, u64)> = (0..600).map(|i| (i, MB)).collect();
        assert_eq!(fit(&made, 600, green, green), (256, 256 * MB));
        assert_eq!(fit(&made, 100, green, green), (100, 100 * MB));
        assert_eq!(fit(&made, 600, 10 * MB, green), (10, 10 * MB));
        assert_eq!(fit(&made, 600, 0, green), (0, 0));
        // The latest first.
        assert_eq!(fit(&[(7, MB), (9, 2 * MB)], 2, 2 * MB, green), (1, 2 * MB));
        // One larger than the tokens goes alone when they are full.
        assert_eq!(fit(&[(0, 300 * MB)], 1, green, green), (1, 300 * MB));
        assert_eq!(fit(&[(0, 300 * MB)], 1, 200 * MB, green), (0, 0));
    }

    #[test]
    fn the_line_says_tier_ours_line_budget_and_what_went() {
        let d = Released { textures: 120, texture_bytes: 600 * MB, title_bytes: 200 * MB, windows: 3, window_bytes: 40 * MB, regrown: 0, made_small: 7, by_holes: 4, small_in_holes: 2, ..Default::default() };
        let s = Said {
            tier: Tier::Reclaim,
            was: Tier::Warn,
            used: 11_400 * MB,
            line: 12_000 * MB,
            effective: 12_000 * MB,
            budget: 21_224 * MB,
            low: 21_224 * MB,
            growth: 150 * MB,
            early: true,
            recovering: false,
            ms: 1_000,
            d,
            total_small: 30_000,
        };
        let text = line_text(&s);
        assert!(text.starts_with("VRAM tiers (MUD_VRAM_TIERS): tier warn -> reclaim; ours 11400 MB, line 12000 MB (aim"), "{text}");
        assert!(text.contains("budget 21224 MB; growth 150 MB/s, would cross the line within 10 s"), "{text}");
        assert!(text.contains("120 textures 600 MB nothing held (of them 200 MB the title had let go of)"), "{text}");
        assert!(text.contains("regrow 0 MB/s (at most 64 MB/s in this tier); made small 7 (30000 since the start)"), "{text}");
        assert!(text.ends_with("the holes took new textures 4 times, made small over the budget 2"), "{text}");
    }
}
