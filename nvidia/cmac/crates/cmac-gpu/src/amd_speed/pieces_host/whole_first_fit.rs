//! sc-diagnostics-06 (PLAN.md F0056): streamed geometry's large buffers committed whole take the
//! first fit, with no chunk bookkeeping (`CMAC_AMD_WHOLE_FIRST_FIT`, AMD cards only, off by default).
//!
//! A large buffer of pieces (`crate::pieces`) is a reserved one where the host can, its memory
//! mapped in chunks where pieces lie; there the fullest-chunk-first search (`pieces::pick_place`)
//! keeps lightly used chunks emptying, and each piece made or released updates the chunks' counts.
//! A buffer committed whole (`crate::sparse::Sparse::new` gives none: a card with at least 14 GiB
//! of dedicated memory, or `CMAC_GEOMETRY_WHOLE`) holds all its memory whatever the chunks hold, so
//! the search and the counts buy nothing there. With this switch on, such a buffer is made
//! "untracked": its pieces go to the first free run that fits (the lowest buffer first, as
//! `CMAC_GEOMETRY_FULLEST_FIRST=0` places them), and its chunk counts are not kept. Reserved
//! buffers keep the fullest-first search and their counts. Placement only: the bytes, the views
//! and the commands made from them are the same, at other offsets.
//!
//! NVIDIA cards with at least 14 GiB commit whole too, so the vendor check (0x1002, through
//! [`super::super::Switch`]) is what keeps them as they are.
//!
//! The black box: code 766 `whole_first_fit`, at most once a second when anything was placed, with
//! the line `geometry placement: first-fit on whole buffers, pieces P ...`. With the plan's counters
//! (`CMAC_AMD_W0_COUNTERS` on an AMD card) the placement search is also timed (µs, under the
//! pieces' lock), whichever way it places, so the switch's off and on runs can be compared.
//! Off (and on every other card): no clock read, no atomic write, no line and no event.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// This item's black-box code (the lane's 764-771): `whole_first_fit`.
pub const CODE: u16 = 766;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_WHOLE_FIRST_FIT";

static ON: super::super::Switch = super::super::Switch::new(SWITCH);

/// Whether the switch is on (set and an AMD card).
#[inline]
pub fn on() -> bool {
    ON.on()
}

/// Whether a new large buffer goes untracked: committed whole (`sparse_none`) and the switch on.
/// A reserved buffer never does; the switch is not read for one.
#[inline]
pub fn untracked(sparse_none: bool) -> bool {
    untracked_for(sparse_none, || on())
}

/// [`untracked`] with the switch's reading given (pure, for the tests).
pub fn untracked_for(sparse_none: bool, on: impl FnOnce() -> bool) -> bool {
    sparse_none && on()
}

/// The counts since the last line; a type so the tests can keep their own.
pub(crate) struct Counts {
    /// Pieces placed by the first fit in an untracked buffer.
    first_fit: AtomicU64,
    /// Pieces placed by the fullest-first search (counted with the plan's counters only).
    fullest: AtomicU64,
    /// Untracked buffers made, since the start (not reset).
    whole: AtomicU64,
    /// Timed placement searches, their µs and the longest (the plan's counters only).
    searches: AtomicU64,
    search_ns: AtomicU64,
    max_ns: AtomicU64,
    /// `pieces`' clock (ms) at the last line, + 1; 0 before the first.
    said_ms: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            first_fit: AtomicU64::new(0),
            fullest: AtomicU64::new(0),
            whole: AtomicU64::new(0),
            searches: AtomicU64::new(0),
            search_ns: AtomicU64::new(0),
            max_ns: AtomicU64::new(0),
            said_ms: AtomicU64::new(0),
        }
    }

    fn made_whole(&self) {
        self.whole.fetch_add(1, Relaxed);
    }

    /// A placement: by the first fit in an untracked buffer, or by the search (`w0`: the plan's
    /// counters, which count those too), `ns` its time when timed.
    fn placed(&self, by_first_fit: bool, w0: bool, ns: Option<u64>) {
        if by_first_fit {
            self.first_fit.fetch_add(1, Relaxed);
        } else if w0 {
            self.fullest.fetch_add(1, Relaxed);
        }
        if let Some(ns) = ns {
            self.searches.fetch_add(1, Relaxed);
            self.search_ns.fetch_add(ns, Relaxed);
            self.max_ns.fetch_max(ns, Relaxed);
        }
    }

    /// The counts, reset, when a second has passed since the last take at `now_ms` and anything
    /// was counted.
    fn take_if_due(&self, now_ms: u64) -> Option<Taken> {
        let said = self.said_ms.load(Relaxed);
        if said != 0 && now_ms + 1 < said + 1000 {
            return None;
        }
        if self.first_fit.load(Relaxed) + self.fullest.load(Relaxed) + self.searches.load(Relaxed) == 0 {
            return None;
        }
        if self.said_ms.compare_exchange(said, now_ms + 1, Relaxed, Relaxed).is_err() {
            return None;
        }
        Some(Taken {
            first_fit: self.first_fit.swap(0, Relaxed),
            fullest: self.fullest.swap(0, Relaxed),
            whole: self.whole.load(Relaxed),
            searches: self.searches.swap(0, Relaxed),
            search_us: self.search_ns.swap(0, Relaxed) / 1000,
            max_us: self.max_ns.swap(0, Relaxed) / 1000,
            interval_ms: if said == 0 { 0 } else { (now_ms + 1).saturating_sub(said) },
        })
    }
}

static COUNTS: Counts = Counts::new();

/// Hook (`pieces::State::new_buffer`): an untracked large buffer was made.
pub fn made_whole() {
    COUNTS.made_whole();
}

/// A placement search's timer: running only with the plan's counters.
pub struct Timer(Option<Instant>);

impl Timer {
    #[inline]
    pub fn start() -> Self {
        Self(super::super::w0::on().then(Instant::now))
    }
}

/// Hook (`pieces::State::room`, after the search): a piece was placed, by the first fit in an
/// untracked buffer or not. Nothing unless the switch placed it or the plan's counters are on.
#[inline]
pub fn placed(timer: Timer, by_first_fit: bool) {
    let w0 = timer.0.is_some();
    if !by_first_fit && !w0 {
        return;
    }
    COUNTS.placed(by_first_fit, w0, timer.0.map(|t| t.elapsed().as_nanos() as u64));
}

/// A second's counts, as [`Counts::take_if_due`] gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Taken {
    pub first_fit: u64,
    pub fullest: u64,
    pub whole: u64,
    pub searches: u64,
    pub search_us: u64,
    pub max_us: u64,
    /// ms since the last line; 0 for the first.
    pub interval_ms: u64,
}

/// The black box's four words: (first-fit pieces, untracked buffers), (timed searches, their µs),
/// (longest search µs, interval ms), (fullest-first pieces, 0). `aux`: 1 with the switch on.
pub fn words(on: bool, t: &Taken) -> (u16, [u64; 4]) {
    let pack = mudskipper_blackbox::payload::pack_u32x2;
    let c = |v: u64| v.min(u64::from(u32::MAX));
    (
        u16::from(on),
        [
            pack(c(t.first_fit), c(t.whole)),
            pack(c(t.searches), c(t.search_us)),
            pack(c(t.max_us), c(t.interval_ms)),
            pack(c(t.fullest), 0),
        ],
    )
}

/// The line's text.
pub fn line(on: bool, t: &Taken) -> String {
    let mean = t.search_us.checked_div(t.searches).unwrap_or(0);
    format!(
        "geometry placement: {}, pieces {} (whole untracked buffers {}; by fullest-first {}); placement searches \
         timed {} in {} µs, mean {} µs, max {} µs, over {} ms ({SWITCH}, CMAC_AMD_W0_COUNTERS; sc-diagnostics-06)",
        if on { "first-fit on whole buffers" } else { "fullest-first (first-fit on whole buffers off)" },
        t.first_fit,
        t.whole,
        t.fullest,
        t.searches,
        t.search_us,
        mean,
        t.max_us,
        t.interval_ms,
    )
}

/// Hook (`pieces::make`, after the pieces' lock is let go): the line and the black box's
/// `whole_first_fit` (766), at most once a second, when anything was counted. Off: two atomic
/// loads.
pub fn say() {
    let on = on();
    if !on && !super::super::w0::on() {
        return;
    }
    let Some(t) = COUNTS.take_if_due(crate::host::now_ms()) else { return };
    tracing::info!(first_fit = t.first_fit, whole = t.whole, max_us = t.max_us, "{}", line(on, &t));
    if mudskipper_blackbox::running() {
        let (aux, p) = words(on, &t);
        super::super::event(CODE, aux, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_or_on_another_card_no_buffer_goes_untracked() {
        // Another card: off whatever the environment says.
        assert!(!crate::amd_speed::test_card(false, on));
        assert!(!crate::amd_speed::test_card(false, || untracked(true)));
        // A reserved buffer never, and the switch is not even read for one.
        assert!(!untracked_for(false, || panic!("read for a reserved buffer")));
        assert!(!untracked_for(true, || false));
        assert!(untracked_for(true, || true));
        // The vendor gate: asked on another card stays off.
        assert!(!crate::amd_speed::on_for(true, false));
    }

    #[test]
    fn off_nothing_is_counted() {
        let c = Counts::new();
        // A search placement with neither the switch's first fit nor the counters: nothing.
        c.placed(false, false, None);
        assert_eq!(c.take_if_due(5_000), None);
        for a in [&c.first_fit, &c.fullest, &c.whole, &c.searches, &c.search_ns, &c.max_ns, &c.said_ms] {
            assert_eq!(a.load(Relaxed), 0);
        }
    }

    #[test]
    fn counts_once_a_second() {
        let c = Counts::new();
        c.made_whole();
        c.placed(true, true, Some(3_000));
        c.placed(true, false, None);
        c.placed(false, true, Some(9_000));
        let t = c.take_if_due(10_000).unwrap();
        assert_eq!(
            t,
            Taken { first_fit: 2, fullest: 1, whole: 1, searches: 2, search_us: 12, max_us: 9, interval_ms: 0 }
        );
        c.placed(true, false, None);
        assert_eq!(c.take_if_due(10_500), None, "not a second yet");
        let t = c.take_if_due(11_000).unwrap();
        assert_eq!((t.first_fit, t.whole, t.searches, t.interval_ms), (1, 1, 0, 1000));
        assert_eq!(c.take_if_due(13_000), None, "nothing counted");
    }

    #[test]
    fn words_and_line() {
        let t = Taken { first_fit: 40, fullest: 2, whole: 3, searches: 42, search_us: 84, max_us: 7, interval_ms: 1004 };
        let (aux, p) = words(true, &t);
        let un = mudskipper_blackbox::payload::unpack_u32x2;
        assert_eq!(aux, 1);
        assert_eq!(un(p[0]), [40, 3]);
        assert_eq!(un(p[1]), [42, 84]);
        assert_eq!(un(p[2]), [7, 1004]);
        assert_eq!(un(p[3]), [2, 0]);
        assert_eq!(words(false, &t).0, 0);
        assert_eq!(
            line(true, &t),
            "geometry placement: first-fit on whole buffers, pieces 40 (whole untracked buffers 3; by fullest-first \
             2); placement searches timed 42 in 84 µs, mean 2 µs, max 7 µs, over 1004 ms (CMAC_AMD_WHOLE_FIRST_FIT, \
             CMAC_AMD_W0_COUNTERS; sc-diagnostics-06)"
        );
        assert!(SWITCH.starts_with(crate::amd_speed::PREFIX));
        assert!(crate::amd_speed::plan_code(CODE));
        assert_eq!(mudskipper_blackbox::schema::reserved_events::speed_plan_lane(CODE), Some("speed plan: pieces-host"));
    }
}
