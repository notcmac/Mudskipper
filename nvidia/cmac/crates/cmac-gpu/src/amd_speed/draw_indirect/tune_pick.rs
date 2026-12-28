//! sc-everything-08 (2026-12-26): a pre-search reject for the pixel siblings' per-draw pick
//! (`crate::tune::siblings::pick_draw`, called from `crate::draw::inline_bind::pick_pair` at every
//! draw once a graphics sibling exists, which on an AMD card is every run: [`crate::tune::forced`]'s
//! AMD default forces pixel programs).
//!
//! Today each draw of a pipeline with no sibling (nearly all of them) pays a binary search of the
//! frozen rows (`FROZEN_DRAWS`, one row a stock graphics pipeline with a sibling) to learn that it
//! has none [read in code]. With `CMAC_AMD_TUNE_PICK_FILTER` on an AMD card, the fence
//! (`siblings::close_preparation`) also builds [`Filter`], a 4096-bit set of the rows' pipeline
//! addresses; a draw whose address is not in it is refused with one hash and one load, before the
//! search. A pipeline whose bit is set (its own row, or another's bit: about rows / 4096 of the
//! others) goes on to the search as today, so no row is ever refused: the same pipeline is bound,
//! the same ticket and check given, every row's counts as before.
//!
//! What the plan row (PLAN.md section 7) asked and what is built instead [read in code]:
//! - The row index on `HostPipeline` (`pipeline/host.rs`, another lane's file, and a field on every
//!   pipeline): the filter gives the same "a miss is one load" without it, inside this lane's files.
//! - Skipping the draw's `TUNE_PICK` write on a miss: not built. The write clears a pick a dropped
//!   draw left behind (`inline_bind`'s doc), so leaving it out could hand a stale ticket to the next
//!   draw. It stays; it is a thread-local store.
//!
//! Counts (behind `CMAC_AMD_W0_COUNTERS` on an AMD card, [`super::super::w0`], with the filter on or
//! off, so an off/on pair compares them): the picks, the misses refused by the filter (fast), the
//! misses found by the search (slow), the hits (a sibling bound). Each window of
//! [`super::WINDOW_FRAMES`] frames: the log line `tune pick: draws D, fast misses M, hits H, ...` and
//! the black box's `amd.tune_pick` (813). At the fence, with the filter on: the line
//! `tune pick filter: R rows, B bits set` and the event once.
//!
//! Off (the default, and always on another card): no filter is built ([`FILTER`] stays empty), so
//! [`may_hold`] is true for every pipeline and the search runs exactly as before; the counters are
//! not written. No command, value or picture changes.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::super::Switch;
use super::super::w0::{self, Counter};

/// The switch.
pub static FILTER_SWITCH: Switch = Switch::new("CMAC_AMD_TUNE_PICK_FILTER");

/// `amd.tune_pick`. `aux` = part (bits 0-2: [`PART_WINDOW`], [`PART_FENCE`]) | filter on (bit 3) |
/// frames << 4 (a window's, at most 2047). Window `p` = `[picks, fast misses, slow misses, hits]`,
/// each ×10 a frame (`crate::cutdiag::x10`); fence `p` = `[rows, bits set, the filter's bits, 0]`.
pub const CODE_TUNE_PICK: u16 = 813;
pub const PART_WINDOW: u16 = 0;
pub const PART_FENCE: u16 = 1;

/// The filter's words (64 × 64 = 4096 bits, 512 bytes: eight cache lines).
pub const WORDS: usize = 64;
const BITS_LOG2: u32 = 12;
const _: () = assert!(WORDS * 64 == 1 << BITS_LOG2);

/// The bits of the frozen rows' stock pipeline addresses. Built once, at the fence; read only.
pub struct Filter {
    bits: [u64; WORDS],
}

/// The bit of pipeline address `pso` (pure): its high bits after a multiply (Fibonacci hashing;
/// the low four bits of a heap address carry nothing).
#[inline(always)]
pub const fn bit(pso: usize) -> u32 {
    (((pso as u64) >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - BITS_LOG2)) as u32
}

impl Filter {
    /// The filter of the rows' addresses `psos`.
    pub fn of(psos: impl IntoIterator<Item = usize>) -> Self {
        let mut bits = [0u64; WORDS];
        for pso in psos {
            let b = bit(pso);
            bits[(b >> 6) as usize] |= 1 << (b & 63);
        }
        Self { bits }
    }

    /// Whether `pso` may have a row: false only if it has none.
    #[inline(always)]
    pub fn may_hold(&self, pso: usize) -> bool {
        let b = bit(pso);
        self.bits[(b >> 6) as usize] & (1 << (b & 63)) != 0
    }

    pub fn bits_set(&self) -> u32 {
        self.bits.iter().map(|w| w.count_ones()).sum()
    }
}

/// Built at the fence while the switch is on; empty otherwise (every pipeline goes to the search).
static FILTER: OnceLock<Filter> = OnceLock::new();

/// Whether the filter is built for this run, `on`: the switch's answer at the fence. Pure.
pub const fn builds(on: bool, rows: usize) -> bool {
    on && rows > 0
}

/// `siblings::close_preparation`, with the frozen rows' addresses: builds the filter while the
/// switch is on, and says so (line and event). Off: nothing.
pub(crate) fn freeze(psos: impl ExactSizeIterator<Item = usize>) {
    let rows = psos.len();
    if !builds(FILTER_SWITCH.on(), rows) {
        return;
    }
    let f = Filter::of(psos);
    let set = f.bits_set();
    if FILTER.set(f).is_ok() {
        crate::overlay::record::logged(
            "TUNE_PICK",
            format!(
                "tune pick filter (sc-everything-08, CMAC_AMD_TUNE_PICK_FILTER): {rows} rows, {set} bits set of {}; \
                 a draw of another pipeline is refused before the search",
                WORDS * 64
            ),
        );
        if mudskipper_blackbox::running() {
            super::super::event(CODE_TUNE_PICK, PART_FENCE | 1 << 3, [rows as u64, u64::from(set), (WORDS * 64) as u64, 0]);
        }
    }
}

/// `siblings::pick_draw_at`, before the search: false only where the filter is built and `pso` has
/// no row (a fast miss, counted). With no filter: true, one load.
#[inline(always)]
pub(crate) fn may_hold(pso: usize) -> bool {
    match FILTER.get() {
        Some(f) if !f.may_hold(pso) => {
            FAST.add(1);
            false
        }
        _ => true,
    }
}

/// `siblings::pick_draw_at`: the search found no row (with or without the filter).
#[inline(always)]
pub(crate) fn slow_miss() {
    SLOW.add(1);
}

/// `inline_bind::pick_tuned_pair`, after the pick: a sibling bound or not. Then the window's
/// report, if it is due. Nothing while the counters are off.
#[inline]
pub(crate) fn picked(hit: bool) {
    if !w0::on() {
        return;
    }
    PICKS.add(1);
    if hit {
        HITS.add(1);
    }
    tick();
}

static PICKS: Counter = Counter::new();
static FAST: Counter = Counter::new();
static SLOW: Counter = Counter::new();
static HITS: Counter = Counter::new();

/// A window's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snap {
    pub picks: u64,
    pub fast: u64,
    pub slow: u64,
    pub hits: u64,
}

fn take() -> Snap {
    Snap { picks: PICKS.take(), fast: FAST.take(), slow: SLOW.take(), hits: HITS.take() }
}

/// The window's line (`None` with no pick). Pure.
pub fn line(s: &Snap, frames: u64, filter: bool) -> Option<String> {
    if s.picks == 0 {
        return None;
    }
    let f = frames.max(1) as f64;
    Some(format!(
        "tune pick (sc-everything-08, filter {}) over {frames} frames, a frame: draws {:.1}, fast misses {:.1}, hits {:.1}, \
         searched misses {:.1}, others (a row, no sibling bound) {:.1}",
        if filter { "on" } else { "off" },
        s.picks as f64 / f,
        s.fast as f64 / f,
        s.hits as f64 / f,
        s.slow as f64 / f,
        s.picks.saturating_sub(s.fast + s.slow + s.hits) as f64 / f,
    ))
}

/// The window's event: (`aux`, `p`). Pure.
pub fn window_event(s: &Snap, frames: u64, filter: bool) -> (u16, [u64; 4]) {
    use crate::cutdiag::x10;
    let aux = PART_WINDOW | u16::from(filter) << 3 | (frames.min(0x7FF) as u16) << 4;
    (aux, [x10(s.picks, frames), x10(s.fast, frames), x10(s.slow, frames), x10(s.hits, frames)])
}

/// The window's first frame + 1 (0: no window yet).
static WINDOW_AT: AtomicU64 = AtomicU64::new(0);

fn tick() {
    let now = crate::frame::current();
    let at = WINDOW_AT.load(Relaxed);
    if at == 0 {
        let _ = WINDOW_AT.compare_exchange(0, now + 1, Relaxed, Relaxed);
        return;
    }
    let frames = now.saturating_sub(at - 1);
    if frames >= super::WINDOW_FRAMES && WINDOW_AT.compare_exchange(at, now + 1, Relaxed, Relaxed).is_ok() {
        report(frames);
    }
}

fn report(frames: u64) {
    let s = take();
    let filter = FILTER.get().is_some();
    let Some(line) = line(&s, frames, filter) else { return };
    crate::overlay::record::logged("W0", line);
    if mudskipper_blackbox::running() {
        let (aux, p) = window_event(&s, frames, filter);
        super::super::event(CODE_TUNE_PICK, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_frozen_row_is_refused() {
        // Heap-like addresses, 16-aligned, some close together, some far apart.
        let rows: Vec<usize> = (0..400usize).map(|i| 0x1_2340_0000 + i * 0x1f0 + (i % 7) * 0x10_0000).collect();
        let f = Filter::of(rows.iter().copied());
        assert!(rows.iter().all(|&p| f.may_hold(p)), "every frozen row passes the filter");
        assert!(f.bits_set() <= 400 && f.bits_set() > 300, "{}", f.bits_set());
        // Most other pipelines are refused (400 rows of 4096 bits: about 10% pass).
        let others = (0..10_000usize).map(|i| 0x2_0000_0000 + i * 0x230);
        let passed = others.filter(|&p| f.may_hold(p)).count();
        assert!(passed < 2_000, "{passed} of 10000 others passed");
        // No rows: nothing passes, but then no filter is built at all.
        let empty = Filter::of(std::iter::empty());
        assert!(!empty.may_hold(0x1234_5670));
        assert!(!builds(true, 0));
    }

    #[test]
    fn line_and_event() {
        let s = Snap { picks: 6000, fast: 5800, slow: 20, hits: 150 };
        let l = line(&s, 300, true).unwrap();
        assert!(l.contains("filter on"), "{l}");
        assert!(l.contains("draws 20.0, fast misses 19.3, hits 0.5, searched misses 0.1, others (a row, no sibling bound) 0.1"), "{l}");
        assert_eq!(window_event(&s, 300, true), (1 << 3 | 300 << 4, [200, 193, 1, 5]));
        assert_eq!(window_event(&s, 300, false).0, 300 << 4);
        assert!(line(&Snap::default(), 300, false).is_none());
        assert!(super::super::super::plan_code(CODE_TUNE_PICK));
    }

    #[test]
    fn off_another_card_nothing_changes() {
        // The NVIDIA (any other card) path and the unset switch: no filter, every pipeline goes to
        // the search as today, nothing counted.
        for amd in [false, true] {
            super::super::super::test_card(amd, || {
                assert!(!FILTER_SWITCH.on(), "CMAC_AMD_TUNE_PICK_FILTER is never set in tests");
                assert!(!w0::on());
                assert!(!builds(FILTER_SWITCH.on(), 12));
                freeze([0x1000usize, 0x2000].into_iter());
                assert!(FILTER.get().is_none(), "off: no filter built");
                assert!((0..64usize).all(|i| may_hold(0x4000 + i * 0x10)), "off: every pipeline searched");
                picked(true);
                slow_miss();
                assert_eq!(take(), Snap::default(), "off: nothing counted");
            });
        }
        // Another card with the switch asked: still off.
        assert!(!crate::amd_speed::on_for(true, false));
    }
}
