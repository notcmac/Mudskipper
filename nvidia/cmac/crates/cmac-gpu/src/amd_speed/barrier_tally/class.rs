//! p10-s3 (AMD speed plan, place 10): a barrier class on the `CMAC_CARD_TIMES` costs line.
//!
//! The card's times put each `Barrier` call's time inside the stretch of the work recorded before
//! it (`crate::cardzones`: a stretch runs to the next mark), so the line has no barrier class. Here,
//! on sampled frames, the layer's `Barrier` calls of `crate::barriers` take a mark of their own
//! ahead of the call ([`before`]) and one behind it ([`after`]): the stretch between the two is the
//! call's, under a name by whose call it is (the title's, our waits around a copy, our waits around
//! a copy on the card, our buffer barriers), and the stretch behind it runs to the next draw or
//! dispatch under [`AFTER`]. The rows come on the costs line by those names (all begin with
//! `barrier-tally:`), among the heaviest forty.
//!
//! Only in a diagnostics build, with `CMAC_CARD_TIMES` and `CMAC_AMD_W0_COUNTERS` on an AMD card
//! ([`on`]). A timestamp waits for the work before it, so the marks move time from the stretches
//! around a barrier into its own: one frame in [`EVERY`] is sampled, and the rows hold the sampled
//! frames' time over all frames (×[`EVERY`] for a frame). Off, in a release build and on every
//! other card, no mark, no count, no line and no event: the recorded commands are as before.
//!
//! Not covered: calls `crate::barriers::held` holds back (`CMAC_DEEP_BARRIERS`,
//! `CMAC_COPY_BATCH_BARRIERS`, `CMAC_AMD_COPY_RUNS`; all off on AMD by default), the zeros of
//! `CMAC_DISCARD_ZEROS`, and the legacy `ResourceBarrier` calls outside `crate::barriers`.
//!
//! Every report (`crate::cardzones::report`, through [`super::card_rows`]): the line
//! `barrier class: ...` and the black box's `barrier_class` (794).

use super::super::w0::{self, Counter};
use crate::host::HostList;

/// `barrier_class`: the window's calls a frame ×10, seen on every frame while [`on`]: p0 title (low
/// 32) / copy waits (high 32), p1 card-copy waits (low) / buffer barriers (high), p2 calls sampled
/// in the window (all kinds, low) / [`EVERY`] (high), p3 the window's frames. aux 0.
pub const BB_BARRIER_CLASS: u16 = 794;

/// One frame in so many is sampled.
pub const EVERY: u64 = 4;

/// Whose `Barrier` call it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A title call (`crate::barriers::title_groups`).
    Title = 0,
    /// A wait of ours (`crate::barriers::wait`, `wait_alone`): around copies, dumps and the like.
    Wait = 1,
    /// Our waits around a copy on the card (`crate::barriers::card_copy_before`, `_after`).
    CardCopy = 2,
    /// Our buffer barriers (`crate::barriers::record_buffers`).
    Buffers = 3,
}

const KINDS: usize = 4;

/// The marks' names, by [`Kind`].
pub(crate) const NAMES: [&str; KINDS] = [
    "barrier-tally: the title's Barrier calls (1 frame in 4 sampled; x4 for a frame)",
    "barrier-tally: our waits (1 frame in 4 sampled; x4 for a frame)",
    "barrier-tally: our waits around card copies (1 frame in 4 sampled; x4 for a frame)",
    "barrier-tally: our buffer barriers (1 frame in 4 sampled; x4 for a frame)",
];

/// The mark behind a sampled call: what is recorded from there to the next draw or dispatch
/// (clears, copies, state), which the stretch of the work before the barrier held otherwise.
pub(crate) const AFTER: &str = "barrier-tally: behind a sampled Barrier call, to the next draw or dispatch";

static SEEN: [Counter; KINDS] = [const { Counter::new() }; KINDS];
static SAMPLED: [Counter; KINDS] = [const { Counter::new() }; KINDS];

/// Whether the class is kept: `gate(diagnostics build, CMAC_CARD_TIMES, W0 counters on an AMD
/// card)`. Pure, for the tests ([`on`] is the same `&&`, read left to right).
#[cfg(test)]
pub(crate) const fn gate(diagnostics: bool, times: bool, w0: bool) -> bool {
    diagnostics && times && w0
}

/// Whether the frame `frame` (`crate::rev5::frame`, the presents) is sampled.
#[inline(always)]
pub(crate) const fn sampled_frame(frame: u64) -> bool {
    frame.is_multiple_of(EVERY)
}

/// Whether the class is kept in this run ([`gate`]). A release build answers `false` at compile
/// time and reads neither switch (the `&&` stops at the `cfg!`); a diagnostics build loads two
/// bytes.
#[inline(always)]
pub(crate) fn on() -> bool {
    cfg!(feature = "diagnostics") && crate::cardzones::times() && w0::on()
}

/// Ahead of a `Barrier` call of kind `kind` into `list`: counted, and on a sampled frame a mark
/// under the kind's name. Whether it was sampled, for [`after`]. Nothing when not [`on`].
#[inline(always)]
pub(crate) fn before(list: &HostList, kind: Kind) -> bool {
    if !on() {
        return false;
    }
    before_on(list, kind)
}

#[inline(never)]
fn before_on(list: &HostList, kind: Kind) -> bool {
    let k = kind as usize;
    SEEN[k].add(1);
    if !sampled_frame(crate::rev5::frame()) {
        return false;
    }
    SAMPLED[k].add(1);
    crate::cardzones::own(list, NAMES[k]);
    true
}

/// Behind the call [`before`] said was sampled: the mark [`AFTER`].
#[inline(always)]
pub(crate) fn after(list: &HostList, sampled: bool) {
    if sampled {
        crate::cardzones::own(list, AFTER);
    }
}

/// One report's counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) seen: [u64; KINDS],
    pub(crate) sampled: [u64; KINDS],
}

impl Counts {
    fn take() -> Counts {
        Counts { seen: SEEN.each_ref().map(Counter::take), sampled: SAMPLED.each_ref().map(Counter::take) }
    }

    fn x10(n: u64, frames: u64) -> u64 {
        let f = frames.max(1);
        (n * 10 + f / 2) / f
    }

    /// The log line: calls a frame by kind, with those sampled in the window.
    pub(crate) fn line(&self, frames: u64) -> String {
        let a = |n: u64| Self::x10(n, frames) as f64 / 10.0;
        let [t, w, c, b] = self.seen;
        let [st, sw, sc, sb] = self.sampled;
        format!(
            "barrier class: Barrier calls a frame: title {:.1}, our waits {:.1}, card-copy waits {:.1}, \
             buffer barriers {:.1}; sampled {st}/{sw}/{sc}/{sb} calls over {frames} frames (1 frame in {EVERY}); \
             the 'barrier-tally:' rows of the costs line hold the sampled frames' time over all frames \
             (x{EVERY} for a frame), their timestamps end the stretches around a barrier on those frames \
             (diagnostics build, CMAC_CARD_TIMES, CMAC_AMD_W0_COUNTERS)",
            a(t),
            a(w),
            a(c),
            a(b),
        )
    }

    /// `barrier_class` (794)'s four words.
    pub(crate) fn words(&self, frames: u64) -> [u64; 4] {
        use mudskipper_blackbox::payload::pack_u32x2;
        let x = |n: u64| Self::x10(n, frames);
        let [t, w, c, b] = self.seen;
        [
            pack_u32x2(x(t), x(w)),
            pack_u32x2(x(c), x(b)),
            pack_u32x2(self.sampled.iter().sum::<u64>(), EVERY),
            frames,
        ]
    }
}

/// At the card times' report (`frames` its frames): the line and the event. Nothing when not
/// [`on`]. The rows themselves are the marks' own on the costs line.
pub(crate) fn report(frames: f64) {
    if !on() {
        return;
    }
    let frames = frames.max(0.0).round() as u64;
    let counts = Counts::take();
    tracing::info!("{}", counts.line(frames));
    if mudskipper_blackbox::running() {
        super::super::event(BB_BARRIER_CLASS, 0, counts.words(frames));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off (another card, the counters unset, `CMAC_CARD_TIMES` off, or a release build): no mark,
    /// no count, so the recorded commands and the line are as before.
    #[test]
    fn off_nothing_is_kept() {
        for (diag, times, w0) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            assert!(!gate(diag, times, w0));
        }
        assert!(gate(true, true, true));
        crate::amd_speed::test_card(false, || {
            assert!(!w0::on());
            assert!(!on());
            report(100.0);
        });
        assert!(SEEN.iter().chain(SAMPLED.iter()).all(|c| c.get() == 0));
    }

    #[test]
    fn one_frame_in_four_is_sampled() {
        assert_eq!((0..400).filter(|&f| sampled_frame(f)).count(), 100);
        for name in NAMES.iter().chain([&AFTER]) {
            assert!(name.starts_with("barrier-tally: "), "{name}");
        }
        assert!(NAMES.iter().all(|n| n.contains(&format!("1 frame in {EVERY}")) && n.contains(&format!("x{EVERY}"))));
    }

    #[test]
    fn a_report_counts_a_frame_by_ten_and_packs_two_to_a_word() {
        let c = Counts { seen: [5000, 2500, 2100, 30], sampled: [1250, 625, 525, 8] };
        let w = c.words(100);
        assert_eq!(w[0], 500 | 250 << 32);
        assert_eq!(w[1], 210 | 3 << 32);
        assert_eq!(w[2], 2408 | EVERY << 32);
        assert_eq!(w[3], 100);
        let line = c.line(100);
        assert!(
            line.starts_with("barrier class: Barrier calls a frame: title 50.0, our waits 25.0, card-copy waits 21.0, buffer barriers 0.3; sampled 1250/625/525/8 calls over 100 frames (1 frame in 4)"),
            "{line}"
        );
        assert!(super::super::super::plan_code(BB_BARRIER_CLASS));
    }
}
