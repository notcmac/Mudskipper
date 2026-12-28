//! The AMD speed plan's `barrier-tally` lane (`research/speed-plan/exec/lanes.md` section 4, row 3):
//! its black-box codes 793-800 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! sc-barriers-15 (F0127; with sc-gpu-08 step 0 and the sc-gpu-18 count, one counter): what the
//! layer widens in the title's `Barrier` calls (`crate::barriers`), counted only while
//! `CMAC_AMD_W0_COUNTERS` is on an AMD card. Nothing is changed: off, and on every other card, no
//! count is kept, no line logged and no event recorded.
//! - global barriers `Read::host_access` gives any access (COMMON both sides) because D3D12 takes
//!   no global barrier of their access pair, split by where the global came from: a texture entry
//!   with a colour twin (`Read::texture`'s twin global, the sc-gpu-18 count) or a buffer entry;
//! - entries made [`crate::barriers::FULL`] (an unknown group or value, too many groups or records);
//! - terminal texture entries (SyncAfter NONE, a defined layout) that `after_side` widens to
//!   COMMON access and SYNC_ALL (sc-gpu-08 step 0);
//! - depth texture entries into or out of UNORDERED_ACCESS that `side` maps to LAYOUT_COMMON, and
//!   the DEPTH_STENCIL_WRITE pairs `depth_written` makes around a twin's pass into its plane.
//!
//! Every 5 s with the layer's own `barriers ours over` line (`crate::barriers::tally::line`):
//! `barriers ours: any_access T/B, full F, terminal X, depth-common D (+ depth_written pairs P)`, a
//! frame, and the black box's `barriers_widened` (793).
//!
//! p10-s3 ([`class`]): a barrier class on the `CMAC_CARD_TIMES` costs line, sampled marks around
//! the layer's `Barrier` calls; diagnostics build only; the black box's `barrier_class` (794).
//!
//! sc-gpu-18 ([`twin_narrow`], `CMAC_AMD_TWIN_GLOBAL_NARROW`): the twin global narrowed from any
//! access to the twin's own accesses; the black box's `twin_global_narrow` (795).
//!
//! np-narrow ([`close_fail`]): a host list that did not close says so with its last title globals
//! and texture barriers (kept only while `CMAC_AMD_TWIN_GLOBAL_NARROW` is on); the black box's
//! `lists_not_closed` (759).
//!
//! sc-barriers-10 ([`shards`], `CMAC_AMD_COUNTER_SHARDS`): the tally's counters and the draw and
//! dispatch counts kept per thread, summed at each read; the black box's `counter_shards` (796).
//!
//! sc-gpu-20 ([`twin_batch`], `CMAC_AMD_TWIN_BARRIER_BATCH`): adjacent legacy transitions of a
//! twin's copies and plane pass in one `ResourceBarrier` call; the black box's
//! `twin_barrier_batch` (797).
//!
//! sc-gpu-08 step 1 ([`terminal_keep`], `CMAC_AMD_TERMINAL_KEEP`): a terminal texture entry keeps
//! the title's own after side (SyncAfter NONE) where nothing of the layer's touches the texture
//! after it in the list; the black box's `terminal_keep` (798).

pub mod class;
pub mod close_fail;
pub mod shards;
pub mod terminal_keep;
pub mod twin_batch;
/// np-n1risk: which sync bits kept a twin global COMMON (counts only).
pub mod twin_blocked;
pub mod twin_narrow;

use super::w0::{self, Counter};

/// `barriers_widened`: the window's counts, a frame ×10. p0 any-access twin (low 32) / buffer
/// (high 32), p1 FULL (low) / terminal (high), p2 depth-common (low) / depth_written pairs (high),
/// p3 the window's frames. aux 0.
pub const BB_BARRIERS_WIDENED: u16 = 793;

static ANY_TWIN: Counter = Counter::new();
static ANY_BUFFER: Counter = Counter::new();
static FULLS: Counter = Counter::new();
static TERMINAL: Counter = Counter::new();
static DEPTH_COMMON: Counter = Counter::new();
static DEPTH_WRITTEN: Counter = Counter::new();

/// Whether this lane counts (the plan's W0 counters: `CMAC_AMD_W0_COUNTERS` on an AMD card).
#[inline]
pub(crate) fn on() -> bool {
    w0::on()
}

/// `Read::host_access` gave any access to `twin` global barriers from texture entries with a twin
/// and `buffer` from buffer entries (`count`: the caller's [`on`]).
#[inline]
pub(crate) fn any_access(count: bool, twin: u64, buffer: u64) {
    if count && (twin | buffer) != 0 {
        ANY_TWIN.add_if(true, twin);
        ANY_BUFFER.add_if(true, buffer);
    }
}

/// An entry (or a group, or a call) was made `FULL`.
#[inline]
pub(crate) fn full(count: bool) {
    FULLS.add_if(count, 1);
}

/// A title texture entry: `terminal_widened`, a SyncAfter NONE entry `after_side` gave COMMON
/// access and SYNC_ALL; `depth_common`, a depth entry `side` took to LAYOUT_COMMON.
#[inline]
pub(crate) fn texture_entry(count: bool, terminal_widened: bool, depth_common: bool) {
    if count {
        TERMINAL.add_if(terminal_widened, 1);
        DEPTH_COMMON.add_if(depth_common, 1);
    }
}

/// `crate::barriers::depth_written` made its pair of barriers.
#[inline]
pub(crate) fn depth_written_pair() {
    DEPTH_WRITTEN.add(1);
}

/// One window's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) any_twin: u64,
    pub(crate) any_buffer: u64,
    pub(crate) full: u64,
    pub(crate) terminal: u64,
    pub(crate) depth_common: u64,
    pub(crate) depth_written: u64,
}

impl Counts {
    fn take() -> Counts {
        Counts {
            any_twin: ANY_TWIN.take(),
            any_buffer: ANY_BUFFER.take(),
            full: FULLS.take(),
            terminal: TERMINAL.take(),
            depth_common: DEPTH_COMMON.take(),
            depth_written: DEPTH_WRITTEN.take(),
        }
    }

    /// A frame ×10, rounded.
    fn x10(n: u64, frames: u64) -> u64 {
        let f = frames.max(1);
        (n * 10 + f / 2) / f
    }

    /// The log line, a frame.
    pub(crate) fn line(&self, frames: u64) -> String {
        let a = |n: u64| Self::x10(n, frames) as f64 / 10.0;
        format!(
            "barriers ours: any_access {:.1}/{:.1}, full {:.1}, terminal {:.1}, depth-common {:.1} \
             (+ {:.1} depth_written pairs), a frame over {frames} frames (any_access: twin globals/buffer \
             globals given COMMON access; terminal: SyncAfter NONE entries widened to SYNC_ALL; \
             CMAC_AMD_W0_COUNTERS)",
            a(self.any_twin),
            a(self.any_buffer),
            a(self.full),
            a(self.terminal),
            a(self.depth_common),
            a(self.depth_written),
        )
    }

    /// `barriers_widened` (793)'s four words.
    pub(crate) fn words(&self, frames: u64) -> [u64; 4] {
        use mudskipper_blackbox::payload::pack_u32x2;
        let x = |n: u64| Self::x10(n, frames);
        [
            pack_u32x2(x(self.any_twin), x(self.any_buffer)),
            pack_u32x2(x(self.full), x(self.terminal)),
            pack_u32x2(x(self.depth_common), x(self.depth_written)),
            frames,
        ]
    }
}

/// The 5 s window of `crate::barriers::tally::line` (`frames` its frames, not 0): the line and
/// the event. Nothing while the counters are off.
pub(crate) fn window(frames: u64) {
    twin_narrow::window(frames);
    shards::window(frames);
    twin_batch::window(frames);
    terminal_keep::window(frames);
    if !on() {
        return;
    }
    let counts = Counts::take();
    tracing::info!("{}", counts.line(frames));
    if mudskipper_blackbox::running() {
        super::event(BB_BARRIERS_WIDENED, 0, counts.words(frames));
    }
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none of its own.
/// p10-s3's barrier class ([`class`]) comes as marks of the card's times under their names; here
/// its line and event, in a diagnostics build with the W0 counters on an AMD card only.
pub fn card_rows(frames: f64, _rows: &mut Vec<super::CardRow>) {
    class::report(frames);
}

/// For tests: the tests that count into this lane's process-wide counters take turns.
#[cfg(test)]
pub(crate) static TEST_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// Off (another card, or the counters unset): nothing is counted, so no line and no event.
    #[test]
    fn off_amd_nothing_is_counted() {
        // (The counters are process-wide: a test that counts on purpose takes turns with this one,
        // and what earlier tests left is read first, not taken to be 0.)
        let _turn = TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        let all = [&ANY_TWIN, &ANY_BUFFER, &FULLS, &TERMINAL, &DEPTH_COMMON, &DEPTH_WRITTEN];
        let before = all.map(Counter::get);
        super::super::test_card(false, || {
            assert!(!on());
            any_access(on(), 3, 4);
            full(on());
            texture_entry(on(), true, true);
            depth_written_pair();
            assert_eq!(all.map(Counter::get), before);
        });
    }

    #[test]
    fn a_window_counts_a_frame_by_ten_and_packs_two_to_a_word() {
        let c = Counts { any_twin: 250, any_buffer: 50, full: 0, terminal: 1000, depth_common: 120, depth_written: 60 };
        let w = c.words(100);
        assert_eq!(w[0], 25 | 5 << 32);
        assert_eq!(w[1], 100 << 32);
        assert_eq!(w[2], 12 | 6 << 32);
        assert_eq!(w[3], 100);
        let line = c.line(100);
        assert!(
            line.starts_with("barriers ours: any_access 2.5/0.5, full 0.0, terminal 10.0, depth-common 1.2 (+ 0.6 depth_written pairs)"),
            "{line}"
        );
        assert!(super::super::plan_code(BB_BARRIERS_WIDENED));
    }
}
