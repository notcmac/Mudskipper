//! LOWMEM auto, reduced mode, auto-off, memory counts (interfaces §1.14, L19; `PLAN.md` §6).
//!
//! Before the first swap chain is made (`switches::before_chain`; else at the first frame) Mud-Vision asks the
//! card's memory figures (`crate::cardmem::figures`) once and picks a
//! level: Full, Reduced (4 back buffers, at most 2 slides, no fill, shadows read in place or off) or Off (auto-off,
//! `OffReason::Memory`). Every texture Mud-Vision makes is counted through [`made`]. New buffers are plain
//! committed resources of ours; the memory system is not touched (no format, placement or residency change).
//!
//! Nothing here runs unless the master switch was asked for on an AMD card (`switches::config().master`, which
//! reads false on any other card): before the level is decided [`allowed`] is true, so `switches::on()` is
//! unchanged by this file until a decision of Off.

use std::sync::Mutex;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use std::time::Instant;

use super::OffReason;
use super::events;
use super::switches::{self, LowMem, SlideQueue};

pub(crate) struct Room {
    pub budget_mb: u32,
    pub used_mb: u32,
    pub free_mb: u32,
    pub card_gb: u32,
}

/// The free room under the budget below which LOWMEM auto picks Reduced (`PLAN.md` §6).
pub(crate) const REDUCED_BELOW_FREE_MB: u32 = 600;
/// The card size below which LOWMEM auto picks Reduced (`PLAN.md` §6: "a card under 12 GB").
pub(crate) const REDUCED_BELOW_CARD_GB: u32 = 12;
/// What full mode makes at most [estimate, `PLAN.md` §6 upper bound at 4K, 8-bit; the L00 change that reuses
/// GDFG's `generated[k]` makes it smaller, so this errs on the safe side].
pub(crate) const NEED_FULL_MB: u32 = 330;
/// What reduced mode makes at most [estimate, `PLAN.md` §6: about 70-100 MB].
pub(crate) const NEED_REDUCED_MB: u32 = 100;
/// The back buffers reduced mode keeps.
pub(crate) const REDUCED_BUFFERS: u32 = 4;
/// The slides each real frame reduced mode keeps at most.
pub(crate) const REDUCED_SLIDES: u8 = 2;
/// How often [`say_state`] emits 1018 and 1002.
const EVERY: Duration = Duration::from_secs(5);

/// `crate::cardmem::figures()`, with the card's own size (`Host::adapter_memory`, which `CMAC_CARD_LIKE_MB`
/// lowers). `None`: no host yet, or the system reports no figures.
pub(crate) fn room() -> Option<Room> {
    let f = crate::cardmem::figures()?;
    let card = crate::host::host_if_initialized().map_or(0, |h| h.adapter_memory());
    Some(room_of(f.budget, f.used, card))
}

/// [`room`] from bytes (pure). A zero budget is no limit (`cardmem`): the free room is then what the card has
/// left, or unbounded when its size is unknown too.
fn room_of(budget: u64, used: u64, card: u64) -> Room {
    const MB: u64 = 1 << 20;
    let mb = |b: u64| u32::try_from(b / MB).unwrap_or(u32::MAX);
    let free = if budget != 0 {
        budget.saturating_sub(used)
    } else if card != 0 {
        card.saturating_sub(used)
    } else {
        u64::MAX
    };
    Room {
        budget_mb: mb(budget),
        used_mb: mb(used),
        free_mb: mb(free),
        // Rounded to the nearest GB: an "8 GB" card reports a little under 8 GiB.
        card_gb: u32::try_from((card + (512 * MB)) >> 30).unwrap_or(u32::MAX),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Full,
    Reduced,
    Off,
}

/// LOWMEM auto: Reduced when free < 600 MB or the card < 12 GB (or the free room is under `need_full_mb`); Off
/// when free < the reduced need (≈70-100 MB) (pure, tested). Reduced: buffers 4, slides ≤ 2, no FILL, SHADOW read
/// in place or off.
///
/// The forced values keep the auto-off: LOWMEM=1 is Reduced unless even that does not fit; LOWMEM=0 never
/// reduces, so it is Full where the full need fits and Off where it does not. A card size of 0 (unknown) does not
/// count as small.
pub(crate) fn level(r: &Room, lowmem: LowMem, need_full_mb: u32, need_reduced_mb: u32) -> Level {
    match lowmem {
        LowMem::Off if r.free_mb < need_full_mb => Level::Off,
        LowMem::Off => Level::Full,
        _ if r.free_mb < need_reduced_mb => Level::Off,
        LowMem::On => Level::Reduced,
        LowMem::Auto => {
            let small_card = r.card_gb != 0 && r.card_gb < REDUCED_BELOW_CARD_GB;
            if small_card || r.free_mb < REDUCED_BELOW_FREE_MB || r.free_mb < need_full_mb {
                Level::Reduced
            } else {
                Level::Full
            }
        }
    }
}

/// The level when the system gives no figures: the forced value, else Reduced (safe without a measure).
fn level_unmeasured(lowmem: LowMem) -> Level {
    match lowmem {
        LowMem::Off => Level::Full,
        LowMem::Auto | LowMem::On => Level::Reduced,
    }
}

/// The decided level: 0 not yet, else `Level as u8 + 1`.
static LEVEL: AtomicU8 = AtomicU8::new(0);
/// Bytes of every texture and buffer Mud-Vision made ([`made`]).
static BYTES_MADE: AtomicU64 = AtomicU64::new(0);

fn code(l: Level) -> u8 {
    match l {
        Level::Full => 1,
        Level::Reduced => 2,
        Level::Off => 3,
    }
}

fn from_code(c: u8) -> Option<Level> {
    match c {
        1 => Some(Level::Full),
        2 => Some(Level::Reduced),
        3 => Some(Level::Off),
        _ => None,
    }
}

/// The level decided at the first frame; `None` before (or when Mud-Vision was not asked for).
pub(crate) fn current() -> Option<Level> {
    from_code(LEVEL.load(Relaxed))
}

/// Sets the level once; Off → OffReason::Memory. Nothing unless the master was asked for on an AMD card.
pub(crate) fn decide_at_first_frame() {
    if LEVEL.load(Relaxed) != 0 || !switches::config().master {
        return;
    }
    let lowmem = switches::config().lowmem;
    let r = room();
    let l = r
        .as_ref()
        .map_or_else(|| level_unmeasured(lowmem), |r| level(r, lowmem, NEED_FULL_MB, NEED_REDUCED_MB));
    if LEVEL.compare_exchange(0, code(l), Relaxed, Relaxed).is_err() {
        return;
    }
    match &r {
        Some(r) => tracing::info!(
            ?l,
            ?lowmem,
            budget_mb = r.budget_mb,
            used_mb = r.used_mb,
            free_mb = r.free_mb,
            card_gb = r.card_gb,
            "Mud-Vision memory level"
        ),
        None => tracing::info!(?l, ?lowmem, "Mud-Vision memory level (the system gave no card memory figures)"),
    }
    if l == Level::Off {
        tracing::warn!("Mud-Vision turned off: too little card memory room (OffReason::Memory)");
    }
    emit_state(r.as_ref(), l, 0);
    // (Said: the next title frame says 1002 again only at a change or after its window.)
    SAID_STATE.store(state_key(switches::on(), switches::off_reason()), Relaxed);
}

/// False only once the first frame's decision was Off (auto-off); true before it, so `switches::on()` does not
/// change until then.
pub(crate) fn allowed() -> bool {
    current() != Some(Level::Off)
}

/// Every texture Mud-Vision makes is counted.
pub(crate) fn made(bytes: u64) {
    BYTES_MADE.fetch_add(bytes, Relaxed);
}

/// A texture counted by [`made`] let go (`masks`' idle sets): its bytes off the count.
pub(crate) fn freed(bytes: u64) {
    let _ = BYTES_MADE.fetch_update(Relaxed, Relaxed, |b| Some(b.saturating_sub(bytes)));
}

/// The bytes counted by [`made`].
pub(crate) fn bytes_made() -> u64 {
    BYTES_MADE.load(Relaxed)
}

/// The back buffers for `level` when `asked` were asked (`CMAC_AMD_MUDVISION_BUFFERS`). Pure.
pub(crate) fn buffers_for(level: Option<Level>, asked: u32) -> u32 {
    match level {
        Some(Level::Reduced) => asked.min(REDUCED_BUFFERS),
        _ => asked,
    }
}

/// The slide cap for `level` when `cap` is the menu's / SLIDES' (`switches::slide_cap`). Pure.
pub(crate) fn slides_for(level: Option<Level>, cap: u8) -> u8 {
    match level {
        Some(Level::Reduced) => cap.min(REDUCED_SLIDES),
        Some(Level::Off) => 0,
        _ => cap,
    }
}

/// Whether the revealed fill (M3) may make its surface copies at `level`. Pure.
pub(crate) fn fill_allowed(level: Option<Level>) -> bool {
    !matches!(level, Some(Level::Reduced | Level::Off))
}

/// Whether the shadow lane (M3) may make a copy of the maps; Reduced: read in place or off. Pure.
pub(crate) fn shadow_copy_allowed(level: Option<Level>) -> bool {
    fill_allowed(level)
}

/// 1002's `p0` mode bits (pure): bit 0 on, bits 1-2 queue (0 present, 1 compute, 2 graphics), bits 3-5 slide cap,
/// bits 6-7 the memory level (0 Full, 1 Reduced, 2 Off, 3 not decided).
pub(crate) fn mode_bits(on: bool, queue: SlideQueue, cap: u8, level: Option<Level>) -> u64 {
    let q = match queue {
        SlideQueue::Present => 0u64,
        SlideQueue::Compute => 1,
        SlideQueue::Graphics => 2,
    };
    let l = match level {
        Some(Level::Full) => 0u64,
        Some(Level::Reduced) => 1,
        Some(Level::Off) => 2,
        None => 3,
    };
    u64::from(on) | (q << 1) | (u64::from(cap.min(7)) << 3) | (l << 6)
}

/// 1018's aux: 0 Full, 1 Reduced, 2 Off, 3 not decided.
fn level_aux(level: Option<Level>) -> u16 {
    (mode_bits(false, SlideQueue::Present, 0, level) >> 6) as u16
}

/// The 5 s window: when it began and the frames (calls of [`say_state`]) in it.
struct Window {
    began: Option<Instant>,
    frames: u64,
}

static WINDOW: Mutex<Window> = Mutex::new(Window { began: None, frames: 0 });

/// 1018 then 1002 with the room `r` (when known).
fn emit_state(r: Option<&Room>, l: Level, frames: u64) {
    let level = Some(l);
    let made = bytes_made();
    events::emit(
        events::MEMORY,
        level_aux(level),
        [
            made,
            r.map_or(0, |r| u64::from(r.free_mb)),
            r.map_or(0, |r| u64::from(r.budget_mb)),
            r.map_or(0, |r| u64::from(r.card_gb)),
        ],
    );
    let cfg = switches::config();
    // (`slide_cap` already holds the memory level's limit.)
    let cap = switches::slide_cap(crate::dlssfg::asked());
    // (Any reason it is off although asked, the memory's among them: `switches::off_reason`.)
    let reason = match switches::off_reason() {
        OffReason::None if l == Level::Off => OffReason::Memory,
        reason => reason,
    };
    events::emit(
        events::STATE,
        reason as u16,
        [mode_bits(switches::on(), cfg.queue, cap, level), u64::from(cap), made >> 20, frames],
    );
}

/// What 1002 said last (`state_key`); 0: nothing said yet.
static SAID_STATE: AtomicU32 = AtomicU32::new(0);

/// 1002's key for a change (pure): on, and the off reason; never 0.
fn state_key(on: bool, reason: OffReason) -> u32 {
    (1 << 31) | u32::from(on) | (u32::from(reason as u16) << 1)
}

/// Whether `key` differs from what was said last; it is kept as said.
fn changed(said: &AtomicU32, key: u32) -> bool {
    said.swap(key, Relaxed) != key
}

/// The hang guard's counts for 1019 (`mudvision_guard`) that the host's swap chain side has (the pacer's
/// waitable timeouts are its own: `present::say`): idle drains of the present queue over 1 s, and drains that ran
/// out with lists still on the queue (`lists_unsent`). FRAC=fence is not built, so `frac_timeouts` stays 0.
static DRAINS_OVER_1S: AtomicU64 = AtomicU64::new(0);
static DRAINS_UNSENT: AtomicU64 = AtomicU64::new(0);

/// A drain over this long is counted (`idle_drains_over_1s`).
const SLOW_DRAIN: Duration = Duration::from_secs(1);

/// The host drained the present queue (`host::present_queue_idle`): `took` long, and whether it ran everything
/// (`false`: it ran out or the device was removed, lists left on it). Counted only under the master.
pub(crate) fn note_drain(took: Duration, drained: bool) {
    if !switches::config().master {
        return;
    }
    if took > SLOW_DRAIN {
        DRAINS_OVER_1S.fetch_add(1, Relaxed);
    }
    if !drained {
        DRAINS_UNSENT.fetch_add(1, Relaxed);
    }
}

/// The swap chain was made again for Mud-Vision turned `on` or off (`Host::present`): 1002 at once,
/// with a note, and the next title frame says only a later change. Nothing unless the master was asked.
pub(crate) fn chain_remade(on: bool) {
    if !switches::config().master {
        return;
    }
    let cfg = switches::config();
    let cap = switches::slide_cap(crate::dlssfg::asked());
    let reason = switches::off_reason();
    events::emit_note(
        events::STATE,
        reason as u16,
        [mode_bits(on, cfg.queue, cap, current()), u64::from(cap), bytes_made() >> 20, 0],
        if on { "swap chain made again: Mud-Vision on" } else { "swap chain made again: Mud-Vision off" },
    );
    SAID_STATE.store(state_key(on, reason), Relaxed);
}

/// 1019's `p` of the guard counts since the last window (pure: taken from the two counters).
fn take_guard(over: &AtomicU64, unsent: &AtomicU64) -> [u64; 4] {
    [0, 0, over.swap(0, Relaxed), unsent.swap(0, Relaxed)]
}

/// 1018 (bytes_made, free_room_mb, level, budget_mb) and 1002 mudvision_state at once at each change (on/off,
/// the off reason) and every 5 s; 1019 with the host's guard counts when any. Called once per title frame;
/// decides the level first if it is not decided yet. Nothing unless the master was asked for on an AMD card.
pub(crate) fn say_state() {
    if !switches::config().master {
        return;
    }
    decide_at_first_frame();
    let Some(l) = current() else {
        return;
    };
    let key = state_key(switches::on(), switches::off_reason());
    let now_changed = changed(&SAID_STATE, key);
    let frames = {
        let mut w = WINDOW.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        w.frames += 1;
        let now = Instant::now();
        let began = *w.began.get_or_insert(now);
        if now.duration_since(began) < EVERY && !now_changed {
            return;
        }
        let frames = w.frames;
        (w.began, w.frames) = (Some(now), 0);
        frames
    };
    emit_state(room().as_ref(), l, frames);
    let guard = take_guard(&DRAINS_OVER_1S, &DRAINS_UNSENT);
    if guard.iter().any(|&v| v != 0) {
        events::emit(events::GUARD, 0, guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    fn r(free_mb: u32, card_gb: u32) -> Room {
        Room { budget_mb: free_mb + 1000, used_mb: 1000, free_mb, card_gb }
    }

    fn auto(free_mb: u32, card_gb: u32) -> Level {
        level(&r(free_mb, card_gb), LowMem::Auto, NEED_FULL_MB, NEED_REDUCED_MB)
    }

    #[test]
    fn auto_by_card_size() {
        // Plenty of room: 8 GB is reduced, 12 GB and 24 GB are full.
        assert_eq!(auto(4000, 8), Level::Reduced);
        assert_eq!(auto(4000, 11), Level::Reduced);
        assert_eq!(auto(4000, 12), Level::Full);
        assert_eq!(auto(4000, 16), Level::Full);
        assert_eq!(auto(4000, 24), Level::Full);
        // An unknown size does not count as small.
        assert_eq!(auto(4000, 0), Level::Full);
    }

    #[test]
    fn auto_free_room_edges() {
        // 600 MB edge: below it reduced, at it full (on a big card).
        assert_eq!(auto(599, 24), Level::Reduced);
        assert_eq!(auto(600, 24), Level::Full);
        // The reduced need edge: below it off, at it reduced.
        assert_eq!(auto(NEED_REDUCED_MB - 1, 24), Level::Off);
        assert_eq!(auto(NEED_REDUCED_MB, 24), Level::Reduced);
        assert_eq!(auto(0, 24), Level::Off);
        // A small card with too little room is off, not reduced.
        assert_eq!(auto(NEED_REDUCED_MB - 1, 8), Level::Off);
        assert_eq!(auto(NEED_REDUCED_MB, 8), Level::Reduced);
        // A full need above 600 MB is honoured.
        assert_eq!(level(&r(700, 24), LowMem::Auto, 800, 100), Level::Reduced);
        assert_eq!(level(&r(800, 24), LowMem::Auto, 800, 100), Level::Full);
    }

    #[test]
    fn forced_values() {
        // LOWMEM=1: reduced even on a 24 GB card with room; off only without the reduced need.
        assert_eq!(level(&r(8000, 24), LowMem::On, NEED_FULL_MB, NEED_REDUCED_MB), Level::Reduced);
        assert_eq!(level(&r(NEED_REDUCED_MB - 1, 24), LowMem::On, NEED_FULL_MB, NEED_REDUCED_MB), Level::Off);
        // LOWMEM=0: full on an 8 GB card with room; never reduced, off without the full need.
        assert_eq!(level(&r(4000, 8), LowMem::Off, NEED_FULL_MB, NEED_REDUCED_MB), Level::Full);
        assert_eq!(level(&r(400, 8), LowMem::Off, NEED_FULL_MB, NEED_REDUCED_MB), Level::Full);
        assert_eq!(level(&r(NEED_FULL_MB - 1, 24), LowMem::Off, NEED_FULL_MB, NEED_REDUCED_MB), Level::Off);
    }

    #[test]
    fn unmeasured() {
        assert_eq!(level_unmeasured(LowMem::Auto), Level::Reduced);
        assert_eq!(level_unmeasured(LowMem::On), Level::Reduced);
        assert_eq!(level_unmeasured(LowMem::Off), Level::Full);
    }

    #[test]
    fn room_from_bytes() {
        // A "24 GB" card: 24 560 MB dedicated, a budget of 22 GB, 10 GB used.
        let r = room_of(22 * GB, 10 * GB, 24_560 * MB);
        assert_eq!((r.budget_mb, r.used_mb, r.free_mb, r.card_gb), (22 * 1024, 10 * 1024, 12 * 1024, 24));
        // An "8 GB" card reports a little under 8 GiB: still 8.
        assert_eq!(room_of(7 * GB, GB, 8176 * MB).card_gb, 8);
        assert_eq!(room_of(11 * GB, GB, 12 * GB - 16 * MB).card_gb, 12);
        // Over the budget: no room, not a wrap.
        assert_eq!(room_of(GB, 2 * GB, 8 * GB).free_mb, 0);
        // A zero budget is no limit: the card's own room, else unbounded.
        assert_eq!(room_of(0, 2 * GB, 8 * GB).free_mb, 6 * 1024);
        assert_eq!(room_of(0, 2 * GB, 0).free_mb, u32::MAX);
        assert_eq!(room_of(0, 0, 0).card_gb, 0);
    }

    #[test]
    fn reduced_limits() {
        let red = Some(Level::Reduced);
        let full = Some(Level::Full);
        assert_eq!(buffers_for(red, 6), 4);
        assert_eq!(buffers_for(red, 3), 3);
        assert_eq!(buffers_for(full, 6), 6);
        assert_eq!(buffers_for(None, 6), 6);
        assert_eq!(slides_for(red, 3), 2);
        assert_eq!(slides_for(red, 1), 1);
        assert_eq!(slides_for(full, 3), 3);
        assert_eq!(slides_for(Some(Level::Off), 3), 0);
        assert!(!fill_allowed(red) && !shadow_copy_allowed(red));
        assert!(fill_allowed(full) && fill_allowed(None));
    }

    #[test]
    fn mode_bits_layout() {
        assert_eq!(mode_bits(false, SlideQueue::Present, 0, Some(Level::Full)), 0);
        assert_eq!(mode_bits(true, SlideQueue::Present, 0, Some(Level::Full)), 1);
        assert_eq!(mode_bits(false, SlideQueue::Compute, 0, Some(Level::Full)), 0b10);
        assert_eq!(mode_bits(false, SlideQueue::Graphics, 0, Some(Level::Full)), 0b100);
        assert_eq!(mode_bits(false, SlideQueue::Present, 3, Some(Level::Full)), 3 << 3);
        assert_eq!(mode_bits(false, SlideQueue::Present, 0, Some(Level::Reduced)), 1 << 6);
        assert_eq!(mode_bits(false, SlideQueue::Present, 0, Some(Level::Off)), 2 << 6);
        assert_eq!(mode_bits(false, SlideQueue::Present, 0, None), 3 << 6);
        assert_eq!(level_aux(Some(Level::Reduced)), 1);
        assert_eq!(level_aux(None), 3);
    }

    /// Review fix: 1002 is said at once at a change (on/off, the reason), not only every 5 s.
    #[test]
    fn a_change_is_said_at_once() {
        let said = AtomicU32::new(0);
        assert!(changed(&said, state_key(true, OffReason::None)), "the first is a change");
        assert!(!changed(&said, state_key(true, OffReason::None)));
        assert!(changed(&said, state_key(false, OffReason::NotGdfg)));
        assert!(changed(&said, state_key(false, OffReason::PassesFailed)), "another reason is a change");
        assert!(!changed(&said, state_key(false, OffReason::PassesFailed)));
        assert_ne!(state_key(false, OffReason::None), 0);
    }

    /// The guard's counts (1019): taken once, then 0 again.
    #[test]
    fn guard_counts_are_taken() {
        let (over, unsent) = (AtomicU64::new(2), AtomicU64::new(1));
        assert_eq!(take_guard(&over, &unsent), [0, 0, 2, 1]);
        assert_eq!(take_guard(&over, &unsent), [0; 4]);
    }

    #[test]
    fn level_codes_round_trip() {
        for l in [Level::Full, Level::Reduced, Level::Off] {
            assert_eq!(from_code(code(l)), Some(l));
        }
        assert_eq!(from_code(0), None);
    }

    #[test]
    fn inert_without_the_master() {
        // The skeleton's (and a non-AMD card's) config has the master off: nothing is decided or said, and
        // the master stays allowed.
        if switches::config().master {
            return;
        }
        decide_at_first_frame();
        say_state();
        assert_eq!(current(), None);
        assert!(allowed());
    }
}
