//! p11-s3 counter (speed plan section 2b, W0; 2026-12-26): which carrier limit stopped each fold.
//!
//! A *fold* is a free title recording placed behind another in one host list (`list::carrier`'s
//! `plan`). When one is not, the placing says why here: the list before it is of another kind,
//! it has `CMAC_CARRIER_MAX_SEGMENTS` recordings, adding it would pass `CMAC_CARRIER_MAX_WORDS`,
//! or the run is at its target (`CMAC_CARRIER_RUN_WORDS`, or the threads' share of the
//! submission's words when that is larger). A recording closed whole at translation because it
//! reached `MAX_WORDS` (or `MAX_SEGMENTS` is 1) leaves no list open for the next submission: that
//! is counted too. p11-s3 (`CMAC_AMD_CARRIER_LIMITS`, proposed) raises the limit this names.
//!
//! Counts only with [`w0::on`] (`CMAC_AMD_W0_COUNTERS` on an AMD card, vendor 0x1002). Off, and on
//! every other card, the placing passes no [`Stops`], no counter is written and nothing is said:
//! the placing, the recorded commands and the log are as they were.
//!
//! 2026-12-30: and on any card with `CMAC_CARD_DRY_COUNTS=1` ([`on`]).
//!
//! Each window (`host::carrying::line`): black-box event 801 `amd.carrier_limit` ([`payload`])
//! and the log line "carriers: folded N a frame, stopped by limit L ..." ([`text`]).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::super::w0::{self, Counter};

/// The lane's black-box code for the window (`amd.carrier_limit`).
pub const CODE: u16 = 801;

/// What happened to one free recording at the placing, or to one at its close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Stop {
    /// Placed behind another in its host list (a run's later one, or onto a list left open).
    Folded = 0,
    /// Began a list with nothing before it to go on (first, or after one that stands alone).
    First,
    /// The list before it is of another kind: not a limit.
    Kind,
    /// The list before it holds `CMAC_CARRIER_MAX_SEGMENTS` recordings.
    MaxSegments,
    /// The list before it would pass `CMAC_CARRIER_MAX_WORDS` with it.
    MaxWords,
    /// The run is at its target, which is `CMAC_CARRIER_RUN_WORDS` here.
    RunWords,
    /// The run is at its target, which is the threads' share of the submission's words here.
    Share,
    /// More than one of the limits above at once.
    Several,
    /// Closed whole at translation at `MAX_WORDS` (or `MAX_SEGMENTS` 1): no list left open.
    Whole,
    /// A submission placed with a list for each recording (`refused_now`): its stops not counted.
    Refused,
}

const N: usize = Stop::Refused as usize + 1;

static COUNTS: [Counter; N] = [const { Counter::new() }; N];
/// The limits the last counted placing ran with: max_words | max_segments << 32 (16 bits) |
/// run_words << 48 (16 bits), each held at its field's most.
static LIMITS: AtomicU64 = AtomicU64::new(0);

/// Whether the stops are counted: with the plan's counters, or on any card with
/// `CMAC_CARD_DRY_COUNTS`.
fn on() -> bool {
    w0::on() || crate::host::sendprep::dry::on()
}

/// The placing's stops of one submission, kept on its stack and added at the end
/// ([`Stops::commit`]). The placing makes one only while [`on`] ([`Stops::if_on`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stops([u64; N]);

impl Stops {
    /// One to count into, while the counters count and the submission is not refused.
    pub fn if_on(refused: bool) -> Option<Stops> {
        if refused {
            COUNTS[Stop::Refused as usize].add_if(on(), 1);
        }
        (on() && !refused).then(Stops::default)
    }

    pub fn note(&mut self, stop: Stop) {
        self.0[stop as usize] += 1;
    }

    pub fn get(&self, stop: Stop) -> u64 {
        self.0[stop as usize]
    }

    /// Adds them to the window, with the limits they ran with.
    pub fn commit(self, max_words: u64, max_segments: u32, run_words: u64) {
        let on = on();
        if !on {
            return;
        }
        for (count, n) in COUNTS.iter().zip(self.0) {
            if n != 0 {
                count.add_if(on, n);
            }
        }
        LIMITS.store(limits_word(max_words, max_segments, run_words), Relaxed);
    }
}

/// Why a free recording does not go on in the open run before it: the run's kind, then the
/// limits that fail (one: that one; more: [`Stop::Several`]). `target`: the run's target words
/// (`(free / parts).max(run_words).min(max_words)`), `run_words` and `share` what it was made of.
/// Pure: the placing's own tests, in the order it checks them.
#[allow(clippy::too_many_arguments)]
pub fn why_not_run(
    same_kind: bool,
    run_words: u64,
    list_words: u64,
    list_segments: u32,
    words: u64,
    target: u64,
    max_words: u64,
    max_segments: u32,
    limit_run_words: u64,
    share: u64,
) -> Stop {
    if !same_kind {
        return Stop::Kind;
    }
    let by_target = run_words + words > target;
    let by_words = list_words + words > max_words;
    let by_segments = list_segments >= max_segments;
    match (by_target, by_words, by_segments) {
        (false, false, true) => Stop::MaxSegments,
        (false, true, false) => Stop::MaxWords,
        (true, false, false) if limit_run_words >= share => Stop::RunWords,
        (true, false, false) => Stop::Share,
        (false, false, false) => Stop::Folded,
        _ => Stop::Several,
    }
}

/// Why a free recording does not go on in the open list left before it by a recording
/// translated before (a tail).
pub fn why_not_tail(same_kind: bool, tail_words: u64, words: u64, max_words: u64, max_segments: u32) -> Stop {
    if !same_kind {
        return Stop::Kind;
    }
    match (tail_words + words > max_words, max_segments <= 1) {
        (true, true) => Stop::Several,
        (true, false) => Stop::MaxWords,
        (false, true) => Stop::MaxSegments,
        (false, false) => Stop::Folded,
    }
}

/// A recording closed whole at its translation because of a limit (`list::carrier`'s `close_as`).
#[inline]
pub fn closed_whole_at_limit() {
    COUNTS[Stop::Whole as usize].add_if(on(), 1);
}

fn limits_word(max_words: u64, max_segments: u32, run_words: u64) -> u64 {
    max_words.min(0xFFFF_FFFF) | u64::from(max_segments.min(0xFFFF)) << 32 | run_words.min(0xFFFF) << 48
}

/// The limit that stopped the most folds, by its switch's name (`none` where none did):
/// `MAX_SEGMENTS`, `MAX_WORDS` (with those closed whole), `RUN_WORDS` or the threads' share.
pub fn binding(counts: &[u64; N]) -> (u16, &'static str) {
    let c = |s: Stop| counts[s as usize];
    let candidates = [
        (1, "CMAC_CARRIER_MAX_SEGMENTS", c(Stop::MaxSegments)),
        (2, "CMAC_CARRIER_MAX_WORDS", c(Stop::MaxWords) + c(Stop::Whole)),
        (3, "CMAC_CARRIER_RUN_WORDS", c(Stop::RunWords)),
        (4, "the threads' share", c(Stop::Share)),
    ];
    let mut best = (0, "none", 0);
    for candidate in candidates {
        if candidate.2 > best.2 {
            best = candidate;
        }
    }
    (best.0, best.1)
}

/// Event 801's words: each count ×10 a frame in 16 bits, four to a word —
/// p0 folded | first << 16 | kind << 32 | max_segments << 48; p1 max_words | run_words << 16 |
/// share << 32 | several << 48; p2 whole | refused << 16 | the binding limit's number
/// ([`binding`]: 0 none, 1 MAX_SEGMENTS, 2 MAX_WORDS, 3 RUN_WORDS, 4 share) << 32; p3 the limits
/// (max_words | max_segments << 32 | run_words << 48). `aux`: the window's frames.
pub fn payload(counts: &[u64; N], frames: f64, limits: u64) -> [u64; 4] {
    let frames = frames.max(1.0);
    let x10 = |s: Stop| ((counts[s as usize] as f64 / frames * 10.0).round() as u64).min(0xFFFF);
    let four = |a: u64, b: u64, c: u64, d: u64| a | b << 16 | c << 32 | d << 48;
    [
        four(x10(Stop::Folded), x10(Stop::First), x10(Stop::Kind), x10(Stop::MaxSegments)),
        four(x10(Stop::MaxWords), x10(Stop::RunWords), x10(Stop::Share), x10(Stop::Several)),
        four(x10(Stop::Whole), x10(Stop::Refused), u64::from(binding(counts).0), 0),
        limits,
    ]
}

/// The window's log line.
pub fn text(counts: &[u64; N], frames: f64, limits: u64) -> String {
    let frames = frames.max(1.0);
    let a = |s: Stop| counts[s as usize] as f64 / frames;
    let (_, limit) = binding(counts);
    format!(
        "carriers: folded {:.1} a frame, stopped by limit {limit}; a frame: {:.1} at MAX_SEGMENTS {}, {:.1} at \
         MAX_WORDS {}, {:.1} at RUN_WORDS {}, {:.1} at the threads' share, {:.1} at several, {:.1} closed whole at \
         a limit; not limits: {:.1} another list kind, {:.1} with nothing before; {:.1} submissions refused \
         (p11-s3 counter, CMAC_AMD_W0_COUNTERS)",
        a(Stop::Folded),
        a(Stop::MaxSegments),
        limits >> 32 & 0xFFFF,
        a(Stop::MaxWords),
        limits & 0xFFFF_FFFF,
        a(Stop::RunWords),
        limits >> 48,
        a(Stop::Share),
        a(Stop::Several),
        a(Stop::Whole),
        a(Stop::Kind),
        a(Stop::First),
        a(Stop::Refused),
    )
}

/// `host::carrying::line`, each window: the event and the line, then the counts start again.
/// `report`: carriers are on and lists went out. Nothing at all unless [`on`].
pub fn window(frames: f64, report: bool) {
    if !on() {
        return;
    }
    let counts: [u64; N] = std::array::from_fn(|i| COUNTS[i].take());
    if !report || counts.iter().all(|&n| n == 0) {
        return;
    }
    let limits = LIMITS.load(Relaxed);
    let aux = frames.max(1.0).min(f64::from(mudskipper_blackbox::AUX_FRAMES)) as u16;
    super::super::event(CODE, aux, payload(&counts, frames, limits));
    tracing::info!("{}", text(&counts, frames, limits));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_stop_is_the_limit_that_failed() {
        // same kind; run 900 + 200 > target 1000 only: the target, at RUN_WORDS (1536 >= share 0).
        assert_eq!(why_not_run(true, 900, 900, 2, 200, 1000, 8192, 32, 1536, 0), Stop::RunWords);
        assert_eq!(why_not_run(true, 900, 900, 2, 200, 1000, 8192, 32, 500, 1000), Stop::Share);
        assert_eq!(why_not_run(true, 100, 8100, 2, 200, 1536, 8192, 32, 1536, 0), Stop::MaxWords);
        assert_eq!(why_not_run(true, 100, 100, 32, 10, 1536, 8192, 32, 1536, 0), Stop::MaxSegments);
        assert_eq!(why_not_run(true, 1500, 8100, 32, 200, 1536, 8192, 32, 1536, 0), Stop::Several);
        assert_eq!(why_not_run(false, 0, 0, 1, 10, 1536, 8192, 32, 1536, 0), Stop::Kind);
        assert_eq!(why_not_tail(true, 8100, 200, 8192, 32), Stop::MaxWords);
        assert_eq!(why_not_tail(true, 100, 200, 8192, 1), Stop::MaxSegments);
        assert_eq!(why_not_tail(false, 100, 200, 8192, 32), Stop::Kind);
        assert_eq!(why_not_tail(true, 100, 200, 8192, 32), Stop::Folded);
    }

    #[test]
    fn the_window_names_the_limit_that_bound_most() {
        let mut counts = [0u64; N];
        assert_eq!(binding(&counts), (0, "none"));
        counts[Stop::Folded as usize] = 700;
        counts[Stop::RunWords as usize] = 30;
        counts[Stop::MaxWords as usize] = 10;
        counts[Stop::Whole as usize] = 25;
        assert_eq!(binding(&counts), (2, "CMAC_CARRIER_MAX_WORDS"));
        let limits = limits_word(8192, 32, 1536);
        let p = payload(&counts, 10.0, limits);
        assert_eq!(p[0] & 0xFFFF, 700);
        assert_eq!(p[1] & 0xFFFF, 10);
        assert_eq!(p[1] >> 16 & 0xFFFF, 30);
        assert_eq!(p[2] & 0xFFFF, 25);
        assert_eq!(p[2] >> 32 & 0xFFFF, 2);
        assert_eq!(p[3], 8192 | 32 << 32 | 1536 << 48);
        let line = text(&counts, 10.0, limits);
        assert!(line.starts_with("carriers: folded 70.0 a frame, stopped by limit CMAC_CARRIER_MAX_WORDS;"), "{line}");
        assert!(line.contains("3.0 at RUN_WORDS 1536"), "{line}");
    }

    /// NVIDIA (any card but 0x1002), and AMD with the counters unset: the placing gets no stops,
    /// nothing is counted and the window says nothing.
    #[test]
    fn off_and_on_other_cards_nothing_is_counted() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                if amd && w0::on() {
                    return; // CMAC_AMD_W0_COUNTERS set in this test's environment: not the off path.
                }
                assert!(Stops::if_on(false).is_none());
                closed_whole_at_limit();
                let mut stops = Stops::default();
                stops.note(Stop::MaxWords);
                stops.commit(8192, 32, 1536);
                assert!(COUNTS.iter().all(|c| c.get() == 0));
                assert_eq!(LIMITS.load(Relaxed), 0);
                window(60.0, true);
            });
        }
    }
}
