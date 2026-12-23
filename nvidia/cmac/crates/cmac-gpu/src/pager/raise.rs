//! The title's streaming pool raised for a while (`CMAC_STREAM_POOL_RAISE`).
//!
//! The title's pool budget is a constant of the console it thinks it runs
//! on. When a new scene asks for its textures and models while the old one's
//! are still held, the pool is full, the pager refuses, and the title asks
//! again and again until its own fit has let the old scene go: what is near
//! comes late. So while the title is refused for the budget and card and PC
//! have room, the budget rises by [`STEP`] a frame; once nothing was refused
//! for [`CALM`] frames, or the card is past its line, it goes back a step a
//! frame to the title's own, never under what the pool holds then.
//!
//! Only up, and only the pool: no texture is asked for coarser than without
//! it, and the title's budgets of its ten categories stay as it set them.
//!
//! The step is vodka's elastic budget (v0.9.0, skuza-oss/vodka,
//! GPL-3.0-or-later, `crates/larp-gpu/src/pager.rs` `elastic_next`,
//! `elastic_tick`; LarpCity PR #5691). How far, and for which PC, is LARP More
//! Better's (v0.8.1, commit 82a3657, GPL-3.0-or-later,
//! `crates/larp-gpu/src/pager.rs`, `LARP_STREAM_POOL_12G`), which raises the
//! pool once and for good at the start: 14 GiB of card memory, 24 GiB of PC
//! memory, at most 8 GiB on a 16 GB card and 12 GiB on a larger one, three
//! fifths of the card, three quarters of the arena, and only with the title's
//! count of free pages held to what it can store ([`clamp_free_bytes`]).
//! Ours: no raise within the reserve of the card's target, nor while the PC is
//! short of memory ([`PC_SPARE`]). 2026-12-22.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::{ARENA, ASKED, Locked, title, title_use};

const STEP: u64 = 32 << 20;
const CALM: u64 = 300;
const GIB: u64 = 1 << 30;
/// The card's own memory it takes (a 16 GB card reports a little less than 16
/// GiB), and that from which a card is one of 20 GB or more.
const CARD_LEAST: u64 = 14 * GIB;
const CARD_LARGE: u64 = 19_968 << 20;
/// The PC's memory it takes: streamed memory is held there too.
const PC_LEAST: u64 = 24 * GIB;
/// Both of the PC's memory and of what it can still promise stay free by this
/// much (the title has loaded when the pool rises: half of what More Better
/// keeps before it has).
const PC_SPARE: u64 = 6 * GIB;

/// The most free 64 KiB pages the title's mip job can store: it makes bytes of
/// them again in 32 bits with a sign.
const FREE_PAGES_MOST: u64 = 0x7FFF;

/// The front end holds the title's count of free pages ([`clamp_free_bytes`]);
/// without that nothing is raised.
static CLAMPED: AtomicBool = AtomicBool::new(false);
/// The title's own budget, and the most it rises to; 0: nothing moves.
static BASE: AtomicU64 = AtomicU64::new(0);
static MOST: AtomicU64 = AtomicU64::new(0);
/// The budget was raised since the start.
static RAISED: AtomicBool = AtomicBool::new(false);
/// Hand-outs refused for the budget since the start.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// `CMAC_STREAM_POOL_RAISE` (on unless `0`), read once.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_STREAM_POOL_RAISE", "the title's streaming pool grows for a while where it is full and the card has room")
}

/// The title's mip job goes through [`clamp_free_bytes`]. Call before the
/// title runs.
pub fn clamp_installed() {
    CLAMPED.store(true, Relaxed);
}

/// The free bytes the title's mip job is told: as they are until the pool was
/// raised once, from then on no more than it can store. (More Better's
/// `clamp_mip_job_free_bytes`.)
pub fn clamp_free_bytes(free: i64) -> i64 {
    if RAISED.load(Relaxed) { clamped(free) } else { free }
}

fn clamped(free: i64) -> i64 {
    if free <= 0 { free } else { (((free as u64) >> 16).min(FREE_PAGES_MOST) << 16) as i64 }
}

/// A hand-out was refused for the pool's budget ([`super::refuse`]).
pub(super) fn refused() {
    REFUSED.fetch_add(1, Relaxed);
}

/// The most the pool of `own` bytes may rise to on a card of `card` bytes and a
/// PC of `pc` (`None`: not told), with an arena of `arena`; `None`: not at all.
fn most(own: u64, card: u64, pc: Option<u64>, arena: u64) -> Option<u64> {
    if own == 0 || card < CARD_LEAST || pc.is_some_and(|pc| pc < PC_LEAST) {
        return None;
    }
    let ceiling = if card >= CARD_LARGE { 12 * GIB } else { 8 * GIB };
    let most = ceiling.min(card / 5 * 3).min(arena / 4 * 3) & !0xFFFF;
    (most > own).then_some(most)
}

/// The arena is open and the title's budget set ([`super::open`]): how far it
/// may rise. Not where the launch named a budget.
pub(super) fn arm() {
    BASE.store(0, Relaxed);
    if cfg!(test) || !enabled() || !CLAMPED.load(Relaxed) || ASKED.load(Relaxed) != 0 {
        return;
    }
    let card = crate::host::host().map_or(0, |h| h.adapter_memory());
    let own = title_use().1;
    let Some(most) = most(own, card, super::installed_memory(), ARENA[1].load(Relaxed) as u64) else { return };
    MOST.store(most, Relaxed);
    BASE.store(own, Relaxed);
    tracing::info!(
        "streamed memory: the title's pool of {} MB may grow to {} MB while it is full and the card and the PC have room \
         (CMAC_STREAM_POOL_RAISE)",
        own >> 20,
        most >> 20
    );
}

/// The budget after this frame: `budget` now between `base` and `most`, the
/// pool's use `used`, `refused` for the budget this frame, `calm` frames
/// without, whether card and PC have `room` for a step more, and the card is
/// `over` its line. (vodka's `elastic_next`.)
#[derive(Clone, Copy)]
struct Frame {
    base: u64,
    most: u64,
    refused: bool,
    calm: u64,
    room: bool,
    over: bool,
}

fn next(f: Frame, used: u64, budget: u64) -> u64 {
    if f.refused && f.room && budget <= f.most {
        return budget.saturating_add(STEP).min(f.most);
    }
    if budget > f.base && ((!f.refused && f.calm >= CALM) || f.over) {
        let floor = f.base.max(used.div_ceil(STEP) * STEP);
        return budget.saturating_sub(STEP).max(floor).min(budget);
    }
    budget
}

/// Once a frame of the title (`crate::cardmem::pressure_tick`).
pub(crate) fn tick(frame: u64) {
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    static SEEN: AtomicU64 = AtomicU64::new(0);
    static CALM_FRAMES: AtomicU64 = AtomicU64::new(0);
    static PEAK: AtomicU64 = AtomicU64::new(0);
    let base = BASE.load(Relaxed);
    if base == 0 || ARENA[1].load(Relaxed) == 0 || LAST.swap(frame, Relaxed) == frame {
        return;
    }
    let total = REFUSED.load(Relaxed);
    let refused = total.saturating_sub(SEEN.swap(total, Relaxed)) > 0;
    let calm = if refused {
        CALM_FRAMES.store(0, Relaxed);
        0
    } else {
        CALM_FRAMES.fetch_add(1, Relaxed) + 1
    };
    let (used, budget) = title_use();
    if !refused && budget <= base {
        return;
    }
    // (No figures: not known to have room, so no raise; and nothing to go back for but the calm.)
    let card = crate::cardmem::pressure_figures(crate::cardmem::figures());
    let line = card.map_or(0, |f| f.target().saturating_sub(f.reserve()));
    let room = refused
        && card.is_some_and(|f| f.used.saturating_add(STEP) <= line)
        && crate::commit::headroom().is_none_or(|(commit, physical)| commit.min(physical) >= PC_SPARE);
    let f = Frame { base, most: MOST.load(Relaxed), refused, calm, room, over: card.is_some_and(|f| f.used > f.target()) };
    if next(f, used, budget) == budget {
        return;
    }
    // Under the title's lock, its figures read again: a hand-out may have used the step meanwhile.
    let (before, after) = {
        let l = Locked::take();
        let before = l.budget();
        let after = next(f, l.used(), before);
        if after != before {
            if after > before {
                RAISED.store(true, Relaxed);
            }
            // SAFETY: the title's pool budget, eight bytes in its image, written under its lock as its pager reads it.
            unsafe { (title().budget as *mut u64).write_volatile(after) };
        }
        (before, after)
    };
    if after > before {
        PEAK.fetch_max(after, Relaxed);
        if before <= base {
            tracing::info!(
                "streamed memory: the title's pool of {} MB is full and grows; {} hand-outs refused for it so far",
                base >> 20,
                total
            );
        }
    } else if after < before && after <= base {
        tracing::info!("streamed memory: the title's pool is back at its {} MB, after {} MB at the most", base >> 20, PEAK.swap(0, Relaxed) >> 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    #[test]
    fn the_pool_grows_on_cards_and_pcs_with_room_only() {
        let (own, arena) = (6236 * MB, 64 * GIB);
        let card16 = 16 * GIB - 200 * MB;
        assert_eq!(most(own, card16, Some(31 * GIB), arena), Some(8 * GIB));
        assert_eq!(most(own, 24 * GIB, Some(64 * GIB), arena), Some(12 * GIB));
        assert_eq!(most(own, 12 * GIB, Some(64 * GIB), arena), None);
        assert_eq!(most(own, card16, Some(16 * GIB), arena), None);
        assert_eq!(most(own, card16, None, 8 * GIB), None, "three quarters of the arena are under the title's pool");
        assert_eq!(most(9 * GIB, card16, None, arena), None);
        assert_eq!(most(0, card16, None, arena), None);
    }

    /// vodka's `the_elastic_budget_rises_for_a_scene_...`, with our words for the card.
    #[test]
    fn it_rises_while_refused_and_goes_back_after_the_calm_never_under_the_use() {
        let base = 6236 * MB;
        let most = base + 3 * STEP;
        let full = Frame { base, most, refused: true, calm: 0, room: true, over: false };
        assert_eq!(next(full, base, base), base + STEP);
        assert_eq!(next(full, most, most), most, "held at the most");
        assert_eq!(next(Frame { room: false, ..full }, base, base), base);
        let quiet = Frame { refused: false, calm: CALM, ..full };
        assert_eq!(next(quiet, 0, base + 2 * STEP), base + STEP);
        assert_eq!(next(quiet, 0, base), base);
        assert_eq!(next(quiet, base + 2 * STEP, base + 2 * STEP), base + 2 * STEP);
        assert_eq!(next(Frame { calm: CALM - 1, ..quiet }, 0, most), most);
        // Past the card's target back at once, refused or not.
        assert_eq!(next(Frame { room: false, over: true, ..full }, 0, most), most - STEP);
    }

    #[test]
    fn the_free_pages_fit_what_the_title_stores() {
        assert_eq!(clamped(-5), -5);
        assert_eq!(clamped(0), 0);
        assert_eq!(clamped(3 << 16), 3 << 16);
        assert_eq!(clamped(3 << 30), 0x7FFF << 16);
        assert_eq!(((clamped(i64::MAX) >> 16) as i32) << 16, 0x7FFF_0000, "no sign");
    }
}
