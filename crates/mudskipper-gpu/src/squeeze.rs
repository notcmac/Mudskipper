//! The card's memory near or over the budget the system gives us now
//! (`MUD_VRAM_SQUEEZE`, on; `0`: off, the policy's line alone as before).
//!
//! Why: in the user's drive E (2026-12-12, play-1797070856, Series X, ray
//! tracing and frame generation on, town traffic) ours came to 22.6 GB at
//! 10:26:30 against a budget another program had cut from 23.7 to 21.9 GB;
//! the system then paged our memory and every submission waited 60-110 ms,
//! 7-9 fps. The policy's line (`crate::vram`, 85 % of the budget) was
//! drained all along, but its sweep lets go only of copies nothing used for
//! `MUD_DRAIN_IDLE_S` (10 s), from 95 % of the budget only of those whose
//! memory goes back (blocks they empty, memory of their own), once a second;
//! in traffic too few were unused that long to empty a block, so the drain
//! found little and ours stayed over the budget.
//!
//! While ours (the system's count) is within [`margin`] of the budget, or
//! over it ([`level_of`]), until it is back under twice the margin:
//! - the sweep comes every half second (a quarter over the budget,
//!   [`every_ms`]) instead of once a second; it comes within a tenth of a
//!   second of a budget change already (`crate::vram::budget_changed`);
//! - the textures' drain lets go of copies unused for 5 s (2 s over the
//!   budget, [`idle_floor_ms`]) rather than 10, in the order that gives
//!   memory back first, with those of blocks under half full (which the
//!   repacking empties, [`order`]); over the budget, every two seconds, the
//!   least lately used of copies whose blocks stay too, as much as ours is
//!   over the near line (their holes take new textures in place of new
//!   blocks: ours stops growing);
//! - what costs no picture goes first: idle windows go without the windows'
//!   pause (`crate::vram::over_aim_for_windows`), our idle buffers after 2 s
//!   rather than 10 (`crate::vram::idle_beyond`), the spare batch buffers at
//!   once (`crate::host`'s sweep).
//!
//! Nothing shown changes: no texture loses a level, no copy a slot or a list
//! holds goes; a copy let go comes back from title memory at its next use
//! (an upload). Each reaction is logged: as it begins (the budget, ours, why),
//! every five seconds while it lasts, and as it ends (how long, ours before
//! and after, what was let go).

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

/// Whether the engine reacts when its use comes near the budget
/// (`MUD_VRAM_SQUEEZE`, on; `0`: off).
pub(crate) fn on() -> bool {
    // (off by default again since 2026-12-12 evening (the user: only what they tested and approved stays on); `1` on.)
    // (2026-12-13: `MUD_VRAM_TIERS` takes its place when on, `crate::vram_tiers`.)
    crate::chosen!("MUD_VRAM_SQUEEZE") && !crate::vram_tiers::on()
}

/// How near the budget ours is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    /// Under the near line, or back under the way out after a squeeze.
    Calm,
    /// Within [`margin`] of the budget: the reaction is on.
    Near,
    /// Within a quarter of the margin of the budget, or over it: the system
    /// pages our memory soon or already.
    Over,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::Calm => "under",
            Level::Near => "near",
            Level::Over => "over",
        }
    }

    fn of(n: u8) -> Level {
        match n {
            1 => Level::Near,
            2 => Level::Over,
            _ => Level::Calm,
        }
    }
}

/// How far under the `budget` ours begins to count as near it: a
/// sixteenth of it (1.4 GB of 23.7 GB), at least 512 MiB. The system's own
/// count moves by some 100 MB between two looks a second apart, and the
/// budget by 2.5 GB at once when another program takes the card (23,748 to
/// 21,269 MB in play-1797088305).
pub(crate) fn margin(budget: u64) -> u64 {
    (budget / 16).max(512 << 20)
}

/// The level for ours `used` against `budget` (both as the system counts
/// them), from the level `was` at the last look: near from the budget less
/// the [`margin`], over from the budget less a quarter of it; out only under
/// the budget less twice the margin, and from over down to near under the
/// budget less half the margin, so that one look's swing does not turn the
/// reaction on and off.
pub(crate) fn level_of(budget: u64, used: u64, was: Level) -> Level {
    if budget == 0 {
        return Level::Calm;
    }
    let m = margin(budget);
    let near = budget.saturating_sub(m);
    let over = budget.saturating_sub(m / 4);
    let out = budget.saturating_sub(2 * m);
    match was {
        _ if used >= over => Level::Over,
        Level::Over if used >= budget.saturating_sub(m / 2) => Level::Over,
        _ if used >= near => Level::Near,
        Level::Calm => Level::Calm,
        _ if used > out => Level::Near,
        _ => Level::Calm,
    }
}

/// Where a reaction ends: the budget less twice the [`margin`].
pub(crate) fn out_line(budget: u64) -> u64 {
    budget.saturating_sub(2 * margin(budget))
}

/// The least time a copy must have gone unused for the drain to let it go
/// at `level` (ms; none when calm): `MUD_DRAIN_IDLE_S` (10 s) is lowered to
/// this.
pub(crate) fn floor_of(level: Level) -> Option<u64> {
    match level {
        Level::Calm => None,
        Level::Near => Some(5_000),
        Level::Over => Some(2_000),
    }
}

/// How often the sweep comes at `level` (ms; none when calm: once a second).
pub(crate) fn every_of(level: Level) -> Option<u64> {
    match level {
        Level::Calm => None,
        Level::Near => Some(500),
        Level::Over => Some(250),
    }
}

/// How long our idle buffers must have gone unused to go while the
/// reaction is on (`crate::vram::idle_beyond`; 10 s otherwise).
const TRIM_AFTER_MS: u64 = 2_000;

/// How often, over the budget, a sweep lets go of copies whose blocks stay
/// ([`holes_most`]); they give nothing back at once, and the system's count
/// reads the same at the next look.
const HOLES_EVERY_MS: u64 = 2_000;

/// The most bytes of copies whose blocks stay a sweep lets go of over the
/// budget: as much as ours is over the near line, at most 1 GiB; none when
/// not over, or when the last such sweep (`last`, ms) was under
/// [`HOLES_EVERY_MS`] before `now`.
pub(crate) fn holes_most(level: Level, budget: u64, used: u64, now: u64, last: u64) -> u64 {
    if level != Level::Over || (last != 0 && now < last + HOLES_EVERY_MS) {
        return 0;
    }
    used.saturating_sub(budget.saturating_sub(margin(budget))).clamp(64 << 20, 1 << 30)
}

/// What the sweep is to do at one look while the reaction is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reaction {
    pub(crate) level: Level,
    /// Of copies whose blocks stay, the most bytes to let go now
    /// ([`holes_most`]; 0: none).
    pub(crate) holes_most: u64,
}

/// The order in which the drain lets copies go while the reaction is on
/// (`candidates`, `live`, `block`, `title` as `crate::vram::drain_order`
/// takes them): first what gives memory back, the copies of blocks they
/// empty, those with memory of their own, what the title let go of, then
/// those of blocks under half full (the repacking empties those of what a
/// slot or a list holds: `crate::vram::aim_order` with `MUD_VRAM_AIM_SPARSE`'s
/// rule); then, up to `holes_most` bytes, the rest in the drain's own
/// order, the least lately used first.
pub(crate) fn order(
    candidates: &[crate::vram::Candidate],
    live: &[u64],
    block: u64,
    title: bool,
    holes_most: u64,
) -> Vec<(usize, u64)> {
    let mut order = crate::vram::aim_order(candidates, live, block, title, true);
    if holes_most > 0 {
        let taken: std::collections::HashSet<usize> = order.iter().map(|&(at, _)| at).collect();
        let mut more = 0u64;
        for (at, gives) in crate::vram::drain_order(candidates, live, block, false, title) {
            if more >= holes_most {
                break;
            }
            if !taken.contains(&at) {
                more += gives;
                order.push((at, gives));
            }
        }
    }
    order
}

/// The level at the last look, as a `u8` ([`Level::of`]).
static LEVEL: AtomicU8 = AtomicU8::new(0);

/// The level at the last look (calm when off).
pub(crate) fn level() -> Level {
    if !on() { Level::Calm } else { Level::of(LEVEL.load(Relaxed)) }
}

/// Whether the reaction is on now.
pub(crate) fn active() -> bool {
    level() != Level::Calm
}

/// [`floor_of`] the level now.
pub(crate) fn idle_floor_ms() -> Option<u64> {
    floor_of(level())
}

/// [`every_of`] the level now.
pub(crate) fn every_ms() -> Option<u64> {
    every_of(level())
}

/// How long our idle buffers must have gone unused to go now
/// (`crate::vram::idle_beyond`): `normal`, or [`TRIM_AFTER_MS`] while the
/// reaction is on.
pub(crate) fn trim_after_ms(normal: u64) -> u64 {
    if active() { normal.min(TRIM_AFTER_MS) } else { normal }
}

/// Bytes of spare batch buffers let go for the reaction, since the start.
static BATCH: AtomicU64 = AtomicU64::new(0);

/// The host's sweep let go of `bytes` of spare batch buffers for it.
pub(crate) fn batch_let_go(bytes: u64) {
    BATCH.fetch_add(bytes, Relaxed);
}

/// Since the start: what the reaction counts as let go (textures by the
/// sweep, idle windows, idle buffers of ours, spare batch buffers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LetGo {
    pub(crate) textures: u64,
    pub(crate) texture_bytes: u64,
    pub(crate) windows: u64,
    pub(crate) window_bytes: u64,
    pub(crate) trimmed: u64,
    pub(crate) batch: u64,
}

impl LetGo {
    fn now() -> LetGo {
        let [textures, texture_bytes] = crate::vram::let_go_counts();
        LetGo {
            textures,
            texture_bytes,
            windows: crate::shadow::RULED_COUNTS[0].load(Relaxed),
            window_bytes: crate::shadow::RULED_BYTES.load(Relaxed),
            trimmed: crate::vram::TRIMMED[0].load(Relaxed),
            batch: BATCH.load(Relaxed),
        }
    }

    /// What went from `before` to this.
    pub(crate) fn since(self, before: LetGo) -> LetGo {
        LetGo {
            textures: self.textures.saturating_sub(before.textures),
            texture_bytes: self.texture_bytes.saturating_sub(before.texture_bytes),
            windows: self.windows.saturating_sub(before.windows),
            window_bytes: self.window_bytes.saturating_sub(before.window_bytes),
            trimmed: self.trimmed.saturating_sub(before.trimmed),
            batch: self.batch.saturating_sub(before.batch),
        }
    }
}

/// One reaction, from its start.
#[derive(Clone, Copy, Debug)]
struct Episode {
    began: u64,
    budget: u64,
    used: u64,
    peak: u64,
    most: Level,
    sweeps: u64,
    said: u64,
    before: LetGo,
}

/// What the reaction keeps between looks.
struct State {
    level: Level,
    episode: Option<Episode>,
    /// The budget at the last look, and the last fall of it: from, to, when.
    budget: u64,
    fell: Option<(u64, u64, u64)>,
    /// When a sweep last let go of copies whose blocks stay ([`holes_most`]).
    holes_at: u64,
    /// Reactions since the start.
    count: u64,
}

static STATE: Mutex<State> =
    Mutex::new(State { level: Level::Calm, episode: None, budget: 0, fell: None, holes_at: 0, count: 0 });

/// How long after a fall of the budget a reaction is said to come of it.
const FELL_WITHIN_MS: u64 = 10_000;

/// Why a reaction began, for its first line: the budget fell (from, to)
/// within [`FELL_WITHIN_MS`] of `now`, or ours grew into it.
pub(crate) fn why_text(fell: Option<(u64, u64, u64)>, now: u64) -> String {
    match fell {
        Some((from, to, at)) if now < at + FELL_WITHIN_MS => format!(
            "the system cut the budget from {} MB to {} MB {:.1} s ago (another program took the card)",
            from >> 20,
            to >> 20,
            now.saturating_sub(at) as f64 / 1000.0
        ),
        _ => "ours grew into it".to_owned(),
    }
}

/// What was let go, for the reaction's lines.
pub(crate) fn let_go_text(l: LetGo, sweeps: u64) -> String {
    let mb = |b: u64| b >> 20;
    format!(
        "{} textures ({} MB) by the sweep in {} sweeps, {} idle windows ({} MB), {} MB of idle buffers of ours, {} MB of spare batch buffers",
        l.textures,
        mb(l.texture_bytes),
        sweeps,
        l.windows,
        mb(l.window_bytes),
        mb(l.trimmed),
        mb(l.batch)
    )
}

/// One look of the sweep of textures (`crate::resource::let_go_idle`), with
/// the `budget` and ours `used` as the system counts them now, at `now`
/// (ms): the level, said in the log as it changes, and what the sweep is to
/// do while the reaction is on.
pub(crate) fn look(budget: u64, used: u64, now: u64) -> Option<Reaction> {
    if !on() {
        return None;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.count == 0 && s.budget == 0 {
        tracing::info!(
            "the engine reacts when its use of the card comes within a sixteenth of the budget (at least 512 MB) or over it, until it is back \
             under twice that (MUD_VRAM_SQUEEZE)"
        );
    }
    if s.budget != 0 && budget.saturating_add(256 << 20) <= s.budget {
        s.fell = Some((s.budget, budget, now));
    }
    s.budget = budget;
    let was = s.level;
    let level = level_of(budget, used, was);
    s.level = level;
    LEVEL.store(level as u8, Relaxed);
    let mb = |b: u64| b >> 20;
    match (was, level) {
        (Level::Calm, Level::Calm) => return None,
        (Level::Calm, _) => {
            s.count += 1;
            s.episode = Some(Episode { began: now, budget, used, peak: used, most: level, sweeps: 0, said: now, before: LetGo::now() });
            tracing::info!(
                "the card's memory {} its budget (MUD_VRAM_SQUEEZE, reaction {}): ours {} MB against a budget of {} MB, {}; until ours is under {} MB: \
                 sweeps every {} ms, textures unused for {} s let go (MUD_DRAIN_IDLE_S otherwise) where memory goes back and in blocks under half \
                 full{}, idle windows without their pause, idle buffers of ours after {} s, spare batch buffers now",
                level.word(),
                s.count,
                mb(used),
                mb(budget),
                why_text(s.fell, now),
                mb(out_line(budget)),
                every_of(level).unwrap_or(1000),
                floor_of(level).unwrap_or(0) / 1000,
                if level == Level::Over { ", and over it the least lately used where blocks stay" } else { "" },
                TRIM_AFTER_MS / 1000,
            );
        }
        (_, Level::Calm) => {
            if let Some(e) = s.episode.take() {
                tracing::info!(
                    "the card's memory back under its budget's margin (MUD_VRAM_SQUEEZE, reaction {}) after {} ms: ours {} MB -> {} MB (at most {} MB, {} \
                     at worst), budget {} MB -> {} MB; let go meanwhile: {}",
                    s.count,
                    now.saturating_sub(e.began),
                    mb(e.used),
                    mb(used),
                    mb(e.peak),
                    e.most.word(),
                    mb(e.budget),
                    mb(budget),
                    let_go_text(LetGo::now().since(e.before), e.sweeps),
                );
            }
            return None;
        }
        _ => {}
    }
    let count = s.count;
    let holes = holes_most(level, budget, used, now, s.holes_at);
    if holes > 0 {
        s.holes_at = now.max(1);
    }
    if let Some(e) = s.episode.as_mut() {
        e.sweeps += 1;
        e.peak = e.peak.max(used);
        if level == Level::Over {
            e.most = Level::Over;
        }
        if was != level || now >= e.said + 5_000 {
            e.said = now;
            tracing::info!(
                "the card's memory still {} its budget (MUD_VRAM_SQUEEZE, reaction {}) after {} ms: ours {} MB against {} MB (out under {} MB); let go \
                 so far: {}",
                level.word(),
                count,
                now.saturating_sub(e.began),
                mb(used),
                mb(budget),
                mb(out_line(budget)),
                let_go_text(LetGo::now().since(e.before), e.sweeps),
            );
        }
    }
    Some(Reaction { level, holes_most: holes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vram::{Backing, Candidate};

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    #[test]
    fn the_margin_is_a_sixteenth_of_the_budget_at_least_512_mb() {
        assert_eq!(margin(16 * GB), GB);
        assert_eq!(margin(4 * GB), 512 * MB);
        assert_eq!(margin(0), 512 * MB);
    }

    #[test]
    fn drive_e_was_over_and_the_newest_drive_never_near() {
        // Drive E: ours 22.6 GB against a budget cut to 21.9 GB.
        let budget = 21_900 * MB;
        assert_eq!(level_of(budget, 22_600 * MB, Level::Calm), Level::Over);
        // play-1797088305: the budget 23,748 -> 21,269 MB with ours at
        // 16-18 GB; the line (85 %) held it, no reaction.
        for used in [16_020, 17_075, 18_029] {
            assert_eq!(level_of(21_269 * MB, used * MB, Level::Calm), Level::Calm);
        }
    }

    #[test]
    fn a_budget_cut_puts_ours_near_it_without_ours_growing() {
        let used = 20_000 * MB;
        assert_eq!(level_of(23_748 * MB, used, Level::Calm), Level::Calm);
        // 21,269 less a sixteenth (1,329 MB) is 19,940 MB.
        assert_eq!(level_of(21_269 * MB, used, Level::Calm), Level::Near);
    }

    #[test]
    fn the_level_holds_until_ours_is_under_twice_the_margin() {
        let budget = 16 * GB;
        // Near from 15 GB, over from 15.75 GB, out under 14 GB.
        assert_eq!(level_of(budget, 15 * GB - MB, Level::Calm), Level::Calm);
        assert_eq!(level_of(budget, 15 * GB, Level::Calm), Level::Near);
        assert_eq!(level_of(budget, 15 * GB + 768 * MB, Level::Near), Level::Over);
        // From over: still over above 15.5 GB, near under it.
        assert_eq!(level_of(budget, 15 * GB + 600 * MB, Level::Over), Level::Over);
        assert_eq!(level_of(budget, 15 * GB + 400 * MB, Level::Over), Level::Near);
        // Near holds down to 14 GB.
        assert_eq!(level_of(budget, 14 * GB + MB, Level::Near), Level::Near);
        assert_eq!(level_of(budget, 14 * GB + MB, Level::Over), Level::Near);
        assert_eq!(level_of(budget, 14 * GB, Level::Near), Level::Calm);
        assert_eq!(out_line(budget), 14 * GB);
        // No budget: never.
        assert_eq!(level_of(0, 20 * GB, Level::Over), Level::Calm);
    }

    #[test]
    fn floors_and_rates_by_level() {
        assert_eq!(floor_of(Level::Calm), None);
        assert_eq!(floor_of(Level::Near), Some(5_000));
        assert_eq!(floor_of(Level::Over), Some(2_000));
        assert_eq!(every_of(Level::Calm), None);
        assert_eq!(every_of(Level::Near), Some(500));
        assert_eq!(every_of(Level::Over), Some(250));
    }

    #[test]
    fn copies_whose_blocks_stay_go_only_over_and_every_two_seconds() {
        let budget = 16 * GB;
        let over = 16 * GB + 200 * MB;
        assert_eq!(holes_most(Level::Near, budget, over, 10_000, 0), 0);
        // Over the near line (15 GB) by 1.2 GB: at most 1 GiB.
        assert_eq!(holes_most(Level::Over, budget, over, 10_000, 0), GB);
        assert_eq!(holes_most(Level::Over, budget, 15 * GB + 800 * MB, 10_000, 0), 800 * MB);
        // Not again within two seconds.
        assert_eq!(holes_most(Level::Over, budget, over, 11_999, 10_000), 0);
        assert_eq!(holes_most(Level::Over, budget, over, 12_000, 10_000), GB);
    }

    fn candidate(at: usize, block: Option<usize>, bytes: u64, idle: u64) -> Candidate {
        Candidate { at, block, bytes, idle, backing: Backing::Held }
    }

    #[test]
    fn what_gives_memory_back_goes_first_then_sparse_blocks_then_the_rest_up_to_its_most() {
        let block = 64 * MB;
        // Block 0 full (its copy 1 alone not all of it), block 1 emptied by
        // copy 2, block 2 under half full (copy 3), copy 4 of its own memory.
        let live = [60 * MB, 8 * MB, 16 * MB];
        let candidates = [
            candidate(1, Some(0), 8 * MB, 900),
            candidate(2, Some(1), 8 * MB, 100),
            candidate(3, Some(2), 8 * MB, 100),
            candidate(4, None, 4 * MB, 100),
            candidate(5, Some(0), 8 * MB, 50),
        ];
        let calm = order(&candidates, &live, block, false, 0);
        let ats: Vec<usize> = calm.iter().map(|&(at, _)| at).collect();
        assert_eq!(ats, vec![2, 4, 3]);
        // Copy 2 counts its whole block.
        assert_eq!(calm[0].1, block);
        // Over: the full block's copies too, the least lately used first,
        // up to the most.
        let over = order(&candidates, &live, block, false, 8 * MB);
        let ats: Vec<usize> = over.iter().map(|&(at, _)| at).collect();
        assert_eq!(ats, vec![2, 4, 3, 1]);
        let all = order(&candidates, &live, block, false, GB);
        let ats: Vec<usize> = all.iter().map(|&(at, _)| at).collect();
        assert_eq!(ats, vec![2, 4, 3, 1, 5]);
    }

    #[test]
    fn the_first_line_says_whether_the_budget_fell() {
        let fell = Some((23_748 * MB, 21_269 * MB, 1_000));
        assert!(why_text(fell, 3_500).starts_with("the system cut the budget from 23748 MB to 21269 MB 2.5 s ago"));
        assert_eq!(why_text(fell, 11_000), "ours grew into it");
        assert_eq!(why_text(None, 0), "ours grew into it");
    }

    #[test]
    fn what_was_let_go_is_counted_from_the_reactions_start() {
        let before = LetGo { textures: 10, texture_bytes: 100 * MB, windows: 1, window_bytes: 2 * MB, trimmed: 0, batch: 0 };
        let after = LetGo { textures: 25, texture_bytes: 400 * MB, windows: 4, window_bytes: 66 * MB, trimmed: 32 * MB, batch: 64 * MB };
        let d = after.since(before);
        assert_eq!(
            let_go_text(d, 6),
            "15 textures (300 MB) by the sweep in 6 sweeps, 3 idle windows (64 MB), 32 MB of idle buffers of ours, 64 MB of spare batch buffers"
        );
    }
}
