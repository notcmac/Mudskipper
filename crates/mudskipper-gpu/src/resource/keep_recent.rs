//! `MUD_SWEEP_KEEP_RECENT=1` (off unless set; A/B-able with `MUD_AB` naming
//! it): host copies of textures the title fills that were let go and asked
//! for again soon after are kept longer while the card has room.
//!
//! Two walks let such copies go ([`super::let_go_idle`]): the stale-copy look
//! (`MUD_DEDUPE_STALE`, on, [`super::dedupe_stale`]) takes every copy of a
//! title memory unused 2 s since another copy of the same memory was used,
//! whatever the card's room; and the textures' sweep, over the aim's line
//! (`MUD_VRAM_AIM_MB`, 30 s unused), over the real line (`MUD_DRAIN_IDLE_S`,
//! 10 s; 5 or 2 s near the budget, `MUD_VRAM_SQUEEZE`) and to empty sparse
//! blocks (`MUD_POOL_EVACUATE`, 10 s). Each copy let go and asked for again
//! is an upload from title memory. In play-1797089218 (2026-12-12, stale
//! looks every 2 s) the stale look let go 25,111 copies (1,863 MB), the
//! sweep 572 (237 MB), and 7,995 (744 MB) were made again, 1,507 (138 MB)
//! of them asked for within 5 s of their last use before.
//!
//! With the switch, a copy made again within [`MARK_MS`] of its let-go is
//! marked (at most [`MARKED_MOST`] bytes of copies at once); a marked copy is
//! passed over by both walks while it has been unused for less than
//! [`KEEP_IDLE_MS`] and nothing presses: not while ours is near or over the
//! budget (`MUD_VRAM_SQUEEZE`), the commit is low (`crate::commit`), textures
//! wait for room (`MUD_EVICT_FOR_ROOM`, `MUD_WINDOWS_FIRST`) or the sweep
//! drains over the real line. A sweep with a limit (over the aim's line,
//! evacuating) that has not let go of as much as it is to after passing
//! them over takes them after all ("given back to the drain"): the lines
//! hold as before. Nothing shown changes: a kept copy is the copy the next
//! use would make again from title memory.
//!
//! Without the switch, the let-go times are still noted, for the counts of
//! copies made again soon after their let-go by walk ([`line`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};

/// The walk that let a copy go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Walk {
    /// The textures' sweep ([`super::let_go_idle`]).
    Sweep = 0,
    /// The stale-copy look ([`super::dedupe_stale`]).
    Stale = 1,
}

/// A copy made again within this long of its let-go is marked (ms).
const MARK_MS: u64 = 30_000;
/// A marked copy is kept while unused for less than this (ms).
const KEEP_IDLE_MS: u64 = 60_000;
/// A mark neither made nor kept again for this long is forgotten, and a
/// let-go time not made again for this long too (ms).
const FORGET_MS: u64 = 600_000;
/// At most so many bytes of copies are marked at once.
const MARKED_MOST: u64 = 512 << 20;
/// The classes copies made again are counted in: within 5 s of their
/// let-go, and from 5 to 30 s.
const SOON_MS: [u64; 2] = [5_000, 30_000];

/// Whether the switch is on.
pub(crate) fn on() -> bool {
    if let Some(on) = crate::ab::pick("MUD_SWEEP_KEEP_RECENT") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::switch::on("MUD_SWEEP_KEEP_RECENT");
        if on {
            tracing::info!(
                mark_s = MARK_MS / 1000,
                keep_s = KEEP_IDLE_MS / 1000,
                most_mb = MARKED_MOST >> 20,
                "copies made again soon after the sweep or the stale-copy look let them go are kept while unused for less \
                 than keep_s and nothing presses (MUD_SWEEP_KEEP_RECENT)"
            );
        }
        on
    })
}

/// Whether something presses whatever the sweep's plan: ours near or over
/// the budget (`MUD_VRAM_SQUEEZE`), or the commit low.
pub(crate) fn pressed() -> bool {
    // (`MUD_VRAM_TIERS`: and past green, 2026-12-13.)
    crate::squeeze::active() || crate::vram_tiers::active() || crate::commit::low()
}

/// A marked copy: its bytes, when it was marked or last kept (ms), the use
/// (`crate::host::moment`) it had when last kept (0: never kept).
struct Mark {
    bytes: u64,
    at_ms: u64,
    kept_used: u64,
}

#[derive(Default)]
struct State {
    /// Copies let go and not made again yet, by title texture: when (ms) and
    /// by which walk.
    let_at: HashMap<usize, (u64, Walk)>,
    /// Marked copies by title texture, and their bytes in all.
    marks: HashMap<usize, Mark>,
    marked: u64,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);
/// How many marks there are (read without the lock).
static MARKS: AtomicU64 = AtomicU64::new(0);

/// Since the start, made again by walk and class ([`SOON_MS`]): a count and
/// bytes each, at `(walk * 2 + class) * 2`.
static AGAIN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
/// Since the start: copies kept (once each mark), their bytes; kept copies
/// used again while kept (uploads saved), their bytes; kept copies a drain
/// with a limit took after all, their bytes; marks made, their bytes.
static KEPT: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

/// The class of a copy made again `since_ms` after its let-go, if any.
fn class_of(since_ms: u64) -> Option<usize> {
    SOON_MS.iter().position(|&ms| since_ms < ms)
}

/// Whether a copy of `bytes` made again `since_ms` after its let-go is
/// marked, with `marked` bytes marked already.
fn marks(since_ms: u64, marked: u64, bytes: u64) -> bool {
    since_ms < MARK_MS && marked.saturating_add(bytes) <= MARKED_MOST
}

/// The keep decision: a copy whose mark was made or last kept `age_ms` ago
/// (none: not marked), unused for `unused_ms`, is kept unless something
/// presses.
pub(crate) fn keeps_of(pressed: bool, age_ms: Option<u64>, unused_ms: u64) -> bool {
    !pressed && age_ms.is_some_and(|age| age < FORGET_MS) && unused_ms < KEEP_IDLE_MS
}

/// Milliseconds since `used` (`crate::host::moment`, tenths of a second in
/// its low half) at `now` (the same).
fn unused_ms(now: u64, used: u64) -> u64 {
    (now & 0xffff_ffff).saturating_sub(used & 0xffff_ffff) * 100
}

/// Texture `at`'s copy of `bytes` let go by `from`; `given_back`: by a
/// drain that had passed it over first ([`keeps`]).
pub(crate) fn let_go(at: usize, bytes: u64, from: Walk, given_back: bool) {
    let now = crate::host::now_ms();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    s.let_at.insert(at, (now, from));
    if let Some(mark) = s.marks.remove(&at) {
        s.marked = s.marked.saturating_sub(mark.bytes);
        MARKS.fetch_sub(1, Relaxed);
    }
    drop(s);
    if given_back {
        KEPT[4].fetch_add(1, Relaxed);
        KEPT[5].fetch_add(bytes, Relaxed);
    }
}

/// Texture `at`'s copy of `bytes` made again after a let-go: counted by the
/// walk that let it go and how soon; marked with the switch.
pub(crate) fn made_again(at: usize, bytes: u64) {
    let now = crate::host::now_ms();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some((went, from)) = s.let_at.remove(&at) else { return };
    let since = now.saturating_sub(went);
    if let Some(class) = class_of(since) {
        let i = (from as usize * 2 + class) * 2;
        AGAIN[i].fetch_add(1, Relaxed);
        AGAIN[i + 1].fetch_add(bytes, Relaxed);
    }
    if on() && !s.marks.contains_key(&at) && marks(since, s.marked, bytes) {
        s.marks.insert(at, Mark { bytes, at_ms: now, kept_used: 0 });
        s.marked += bytes;
        MARKS.fetch_add(1, Relaxed);
        KEPT[6].fetch_add(1, Relaxed);
        KEPT[7].fetch_add(bytes, Relaxed);
    }
}

/// Whether a walk passes over texture `at`'s copy, last used at `used`
/// (`crate::host::moment`): marked, and unused for less than
/// [`KEEP_IDLE_MS`]. The caller asks only with the switch on and nothing
/// pressing ([`pressed`]).
pub(crate) fn keeps(at: usize, used: u64) -> bool {
    if MARKS.load(Relaxed) == 0 {
        return false;
    }
    let unused = unused_ms(crate::host::moment(), used);
    let now = crate::host::now_ms();
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mark) = s.marks.get_mut(&at) else { return false };
    if !keeps_of(false, Some(now.saturating_sub(mark.at_ms)), unused) {
        return false;
    }
    if mark.kept_used == 0 {
        KEPT[0].fetch_add(1, Relaxed);
        KEPT[1].fetch_add(mark.bytes, Relaxed);
    } else if mark.kept_used != used {
        // Used again since it was last kept: an upload saved.
        KEPT[2].fetch_add(1, Relaxed);
        KEPT[3].fetch_add(mark.bytes, Relaxed);
    }
    mark.kept_used = used;
    mark.at_ms = now;
    true
}

/// Let-go times and marks older than [`FORGET_MS`] at `now` (ms) dropped:
/// the bytes of the marks left.
fn forget(s: &mut State, now: u64) {
    s.let_at.retain(|_, &mut (at, _)| now.saturating_sub(at) < FORGET_MS);
    s.marks.retain(|_, m| now.saturating_sub(m.at_ms) < FORGET_MS);
    s.marked = s.marks.values().map(|m| m.bytes).sum();
    MARKS.store(s.marks.len() as u64, Relaxed);
}

/// For the ledger's line (`crate::vram`'s sweep counts): copies made again
/// soon after their let-go, by walk, and what the switch kept.
pub(crate) fn line() -> String {
    let (marks, marked) = {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        forget(&mut s, crate::host::now_ms());
        (s.marks.len(), s.marked)
    };
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let a: [u64; 8] = std::array::from_fn(|i| AGAIN[i].load(Relaxed));
    let k: [u64; 8] = std::array::from_fn(|i| KEPT[i].load(Relaxed));
    format!(
        "; made again after their let-go (since the start): by the sweep within 5 s {} ({:.0} MB), 5 to 30 s {} ({:.0} MB); by the \
         stale-copy look (MUD_DEDUPE_STALE) within 5 s {} ({:.0} MB), 5 to 30 s {} ({:.0} MB); kept (MUD_SWEEP_KEEP_RECENT {}): \
         marked {} ({:.0} MB), copies kept {} ({:.0} MB), used again while kept {} ({:.0} MB: uploads saved), given back to the \
         drain {} ({:.0} MB), marked now {} ({:.0} MB of {} MB at most)",
        a[0],
        mb(a[1]),
        a[2],
        mb(a[3]),
        a[4],
        mb(a[5]),
        a[6],
        mb(a[7]),
        if on() { "on" } else { "off" },
        k[6],
        mb(k[7]),
        k[0],
        mb(k[1]),
        k[2],
        mb(k[3]),
        k[4],
        mb(k[5]),
        marks,
        mb(marked),
        MARKED_MOST >> 20,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A marked copy is kept while unused for less than a minute, and only
    /// while nothing presses; an unmarked one or an old mark never.
    #[test]
    fn the_keep_decision() {
        assert!(keeps_of(false, Some(0), 0));
        assert!(keeps_of(false, Some(5_000), KEEP_IDLE_MS - 1));
        assert!(!keeps_of(false, Some(5_000), KEEP_IDLE_MS), "unused a minute: it goes");
        assert!(!keeps_of(true, Some(0), 0), "pressed: as before");
        assert!(!keeps_of(false, None, 0), "not marked");
        assert!(!keeps_of(false, Some(FORGET_MS), 0), "the mark forgotten");
    }

    /// Made again within 30 s of its let-go: marked, under the cap only.
    #[test]
    fn marks_soon_and_under_the_cap() {
        const MB: u64 = 1 << 20;
        assert!(marks(0, 0, MB));
        assert!(marks(MARK_MS - 1, MARKED_MOST - MB, MB));
        assert!(!marks(MARK_MS, 0, MB), "made again late: not marked");
        assert!(!marks(0, MARKED_MOST - MB + 1, MB), "over the cap");
        assert!(!marks(0, u64::MAX, MB));
    }

    #[test]
    fn classes_and_unused_time() {
        assert_eq!(class_of(0), Some(0));
        assert_eq!(class_of(4_999), Some(0));
        assert_eq!(class_of(5_000), Some(1));
        assert_eq!(class_of(29_999), Some(1));
        assert_eq!(class_of(30_000), None);
        // (The frame in the high half is not time.)
        assert_eq!(unused_ms((7 << 32) | 120, (3 << 32) | 100), 2_000);
        assert_eq!(unused_ms(100, 120), 0);
    }

    /// A let-go, a making again soon after and a let-go again: counted and
    /// the mark dropped (the switch is off in tests: nothing marked).
    #[test]
    fn let_go_and_made_again_are_counted() {
        let at = 0x5eed_0000_usize;
        let before = AGAIN[(Walk::Stale as usize * 2) * 2].load(Relaxed);
        let_go(at, 4096, Walk::Stale, false);
        made_again(at, 4096);
        assert!(AGAIN[(Walk::Stale as usize * 2) * 2].load(Relaxed) > before);
        // (Made again without a let-go noted: nothing.)
        made_again(at, 4096);
        assert!(!keeps(at, 1));
        assert!(line().contains("uploads saved"));
    }
}
