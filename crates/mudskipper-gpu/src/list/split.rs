//! One title list translated on several threads (fps survey B1, 2026-12-10;
//! the systems review's B1): stage 0, `MUD_THIN_SPLIT=verify`; stage 1,
//! `MUD_THIN_SPLIT=2`, on by default since 2026-12-10 (`MUD_THIN_SPLIT=0`
//! turns it off; `MUD_AB` can still turn it on and off).
//!
//! The heaviest list of a frame (6,000-9,000 calls) is translated on one
//! thread in 18-27 ms, and reaches the line 13-18 ms after its submission.
//! The plan: a light pass over the title's state calls alone, a step behind
//! its recording, knows at any call what the title has set
//! ([`crate::draw::title::TitleState`]); at a split point a new host list
//! takes that state ([`crate::draw::State::replay`], as after a cut at a
//! wait) and the rest of the list is translated on another thread.
//!
//! Stage 0 splits nothing: the light pass runs beside each list's own
//! translation (`crate::list::thin`), and at each place a list would be
//! split it is compared with the translator's state there. Its line says how
//! many split points a frame there would be and whether the light pass was
//! right at all of them, by field. Nothing drawn changes.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::draw::title::{FIELDS, TitleState};

/// `MUD_THIN_SPLIT`: 0 off; 1 `verify` (stage 0); 2 `split` (stage 1, the
/// default since 2026-12-10: the user's drive play-1796934104, split
/// against whole in 30 s phases with the scene held level, frame -2.6 ms,
/// p99 -9.2 ms, the card unchanged).
pub(crate) fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| mode_of(std::env::var("MUD_THIN_SPLIT").ok().as_deref()))
}

fn mode_of(value: Option<&str>) -> u8 {
    match value.map(str::trim) {
        Some("0") | Some("off") | Some("false") => 0,
        Some("verify") | Some("1") => 1,
        _ => 2,
    }
}

/// Stage 0's check runs ([`mode`] 1; not under `MUD_AB`).
pub(crate) fn verify_on() -> bool {
    mode() == 1 && ab_bit().is_none()
}

/// `MUD_THIN_SPLIT`'s number among `MUD_AB`'s switches, read once.
fn ab_bit() -> Option<u32> {
    static BIT: OnceLock<Option<u32>> = OnceLock::new();
    *BIT.get_or_init(|| crate::ab::bit("MUD_THIN_SPLIT"))
}

#[cfg(test)]
thread_local! {
    /// The tests: recordings begun on this thread are split ([`splitting`]).
    pub(crate) static SPLIT_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a recording begun now may be split (stage 1: [`mode`] 2, or
/// `MUD_AB` naming the switch and its phase on). The tests split only where
/// they ask ([`SPLIT_HERE`]), whatever the default.
pub(crate) fn splitting() -> bool {
    #[cfg(test)]
    {
        SPLIT_HERE.get()
    }
    #[cfg(not(test))]
    {
        splitting_of(ab_bit().map(crate::ab::on), mode())
    }
}

/// [`splitting`] from the `MUD_AB` phase's word on the switch, if it names
/// it, and [`mode`].
fn splitting_of(phase: Option<bool>, mode: u8) -> bool {
    phase.unwrap_or(mode == 2)
}

/// Calls of a list between split points, at least (`MUD_THIN_SPLIT_CALLS`,
/// 2,500 unless given), before [`half`].
pub(crate) fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("MUD_THIN_SPLIT_CALLS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2_500).max(64)
    })
}

/// Calls of a list between split points now: [`every`], halved while
/// [`half`] is on.
pub(crate) fn every_now() -> u64 {
    every_of(every(), half())
}

fn every_of(every: u64, half: bool) -> u64 {
    if half { (every / 2).max(64) } else { every }
}

#[cfg(test)]
thread_local! {
    /// The tests: split points on this thread come at half [`every`] ([`half`]).
    pub(crate) static HALF_HERE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `MUD_THIN_SPLIT_HALF` (off by default; A/B-able): segments of half the
/// size, split points every [`every`] / 2 calls (1,250), to see whether the
/// lists reach the line sooner still (the user's drive play-1796934104:
/// with 2,500 the longest list still took 13.1 ms to translate). Its walk
/// play-1796941715: no gain (the frame +0.3 ± 0.7 ms, the slowest 1% 3-5 ms
/// longer, the title 1.3 ms later with twice the segments); kept off.
pub(crate) fn half() -> bool {
    #[cfg(test)]
    {
        HALF_HERE.get()
    }
    #[cfg(not(test))]
    {
        static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
        match BIT.get_or_init(|| match crate::ab::bit("MUD_THIN_SPLIT_HALF") {
            Some(bit) => Err(bit),
            None => Ok(crate::switch::on("MUD_THIN_SPLIT_HALF")),
        }) {
            Ok(on) => *on,
            Err(bit) => crate::ab::on(*bit),
        }
    }
}

/// The light pass of one recording: what the title has set, and the calls
/// since its last split point (or its start).
#[derive(Default)]
pub(crate) struct Light {
    pub(crate) title: TitleState,
    since: u64,
    points: u32,
    /// Stage 1: the words of the last targets call (its records by value),
    /// for the segment that begins after a split point: the handles the
    /// translator takes are places in the stream.
    pub(crate) targets: Option<Vec<u64>>,
    /// Stage 1: its state calls on the title's thread, and their estimated
    /// nanoseconds (one in 64 timed); told when it goes ([`title_light_cost`]).
    pub(crate) calls: u64,
    pub(crate) ns: u64,
}

/// What a call is, to the split policy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// A call a list may be split before: a pipeline, targets, heaps or
    /// barriers set.
    Boundary,
    /// Any other.
    Other,
}

impl Light {
    /// Before a call of kind `kind`: whether the list would be split here
    /// (then the count begins again).
    pub(crate) fn split_here(&mut self, kind: Kind) -> bool {
        self.since += 1;
        if kind == Kind::Boundary && self.since > every_now() {
            self.since = 0;
            self.points += 1;
            return true;
        }
        false
    }

    /// The list was reset: its calls count from its start again.
    pub(crate) fn reset(&mut self, pipeline: crate::object::This) {
        self.title.reset(pipeline);
        self.since = 0;
        self.targets = None;
        self.count_split();
    }

    /// A list with a split point is counted once ([`LISTS_SPLIT`]); the
    /// light pass's cost so far told.
    fn count_split(&mut self) {
        if self.points > 0 {
            LISTS_SPLIT.fetch_add(1, Relaxed);
        }
        self.points = 0;
        if self.calls > 0 {
            title_light_cost(self.calls, self.ns);
            (self.calls, self.ns) = (0, 0);
        }
    }
}

impl Drop for Light {
    /// (A recording's light pass goes with it: each recording has its own,
    /// begun at its reset, so a list is counted here.)
    fn drop(&mut self) {
        self.count_split();
    }
}

/// Since the last line: split points, of them where the light pass matched
/// the translator, the light pass's state calls and nanoseconds; and the
/// split points where each field ([`FIELDS`]) differed.
static STATS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
const POINTS: usize = 0;
const MATCHED: usize = 1;
const LIGHT_CALLS: usize = 2;
const LIGHT_NS: usize = 3;
static BY_FIELD: [AtomicU64; FIELDS.len()] = [const { AtomicU64::new(0) }; FIELDS.len()];
/// Lists with a split point, counted when their light pass goes.
static LISTS_SPLIT: AtomicU64 = AtomicU64::new(0);
/// Stage 1, since the last line: segments begun (a list split in two has
/// one), and the light pass's state calls and nanoseconds on the title's
/// threads.
static SPLIT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Stage 1: a segment was begun.
pub(crate) fn segment_begun() {
    SPLIT[0].fetch_add(1, Relaxed);
}

/// Stage 1: the light pass on the title's thread did `calls` state calls in
/// `ns` nanoseconds.
pub(crate) fn title_light_cost(calls: u64, ns: u64) {
    SPLIT[1].fetch_add(calls, Relaxed);
    SPLIT[2].fetch_add(ns, Relaxed);
}

/// The light pass did `calls` state calls in `ns` nanoseconds.
pub(crate) fn light_cost(calls: u64, ns: u64) {
    STATS[LIGHT_CALLS].fetch_add(calls, Relaxed);
    STATS[LIGHT_NS].fetch_add(ns, Relaxed);
}

/// At a split point: the translator's state `real` against the light pass's
/// `light`; a difference counted by field, the first 24 logged with both.
pub(crate) fn compare(real: &TitleState, light: &TitleState, at_call: u64) {
    STATS[POINTS].fetch_add(1, Relaxed);
    let differs = real.differs(light);
    if differs.is_empty() {
        STATS[MATCHED].fetch_add(1, Relaxed);
        return;
    }
    static LOGGED: AtomicU64 = AtomicU64::new(0);
    for &at in &differs {
        BY_FIELD[at].fetch_add(1, Relaxed);
        if LOGGED.fetch_add(1, Relaxed) < 24 {
            tracing::warn!(
                field = FIELDS[at],
                at_call,
                translator = real.field_text(at),
                light = light.field_text(at),
                "list split check (MUD_THIN_SPLIT=verify): the light pass differs from the translator at a split point"
            );
        }
    }
}

/// The words of the line over `frames` frames from the sums `s` ([`STATS`]),
/// `by` ([`BY_FIELD`]) and `lists`.
fn words(s: [u64; 4], by: &[u64], lists: u64, frames: f64) -> String {
    let f = frames.max(1e-9);
    let missed: Vec<String> =
        FIELDS.iter().zip(by).filter(|(_, n)| **n > 0).map(|(name, n)| format!("{name} {n}")).collect();
    format!(
        "list split check (MUD_THIN_SPLIT=verify, every {} calls) per frame: {:.1} split points, in {:.1} lists; the light \
         pass matched the translator at {} of {} ({}); its state calls {:.0} in {:.2} ms",
        every_now(),
        s[POINTS] as f64 / f,
        lists as f64 / f,
        s[MATCHED],
        s[POINTS],
        if missed.is_empty() { "no field differed".to_owned() } else { format!("differing: {}", missed.join(", ")) },
        s[LIGHT_CALLS] as f64 / f,
        s[LIGHT_NS] as f64 / 1e6 / f,
    )
}

/// For the frame-rate line (with `MUD_THIN_SPLIT`).
pub(crate) fn line(frames: f64) {
    if mode() == 0 && ab_bit().is_none() {
        return;
    }
    let s = STATS.each_ref().map(|a| a.swap(0, Relaxed));
    let by: Vec<u64> = BY_FIELD.iter().map(|a| a.swap(0, Relaxed)).collect();
    let lists = LISTS_SPLIT.swap(0, Relaxed);
    if verify_on() {
        tracing::info!("{}", words(s, &by, lists, frames));
        return;
    }
    let split = SPLIT.each_ref().map(|a| a.swap(0, Relaxed));
    tracing::info!("{}", split_words(split, lists, frames, splitting()));
}

/// Stage 1's line: segments begun and lists split per frame, the light
/// pass on the title's threads, and whether recordings begun now split.
fn split_words(split: [u64; 3], lists: u64, frames: f64, on: bool) -> String {
    let f = frames.max(1e-9);
    format!(
        "lists translated on several threads (MUD_THIN_SPLIT, every {} calls) per frame: {:.1} segments begun after split \
         points, in {:.1} lists; the light pass on the title's threads {:.0} state calls in {:.2} ms; splitting now {}",
        every_now(),
        split[0] as f64 / f,
        lists as f64 / f,
        split[1] as f64 / f,
        split[2] as f64 / 1e6 / f,
        if on { "on" } else { "off" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mode_splits_unless_turned_off_or_asked_to_verify() {
        // On by default since 2026-12-10.
        assert_eq!(mode_of(None), 2);
        assert_eq!(mode_of(Some("0")), 0);
        assert_eq!(mode_of(Some(" off ")), 0);
        assert_eq!(mode_of(Some("false")), 0);
        assert_eq!(mode_of(Some("verify")), 1);
        assert_eq!(mode_of(Some(" 1 ")), 1);
        assert_eq!(mode_of(Some("split")), 2);
        assert_eq!(mode_of(Some("2")), 2);
    }

    #[test]
    fn an_ab_phase_overrides_the_mode_and_the_default_splits() {
        assert!(splitting_of(None, mode_of(None)));
        assert!(!splitting_of(None, 0));
        assert!(!splitting_of(None, 1));
        assert!(!splitting_of(Some(false), 2));
        assert!(splitting_of(Some(true), 0));
    }

    #[test]
    fn half_size_segments_split_at_half_the_calls() {
        assert_eq!(every_of(2_500, false), 2_500);
        assert_eq!(every_of(2_500, true), 1_250);
        assert_eq!(every_of(100, true), 64);
        HALF_HERE.set(true);
        let mut light = Light::default();
        let n = every();
        let mut first = None;
        for call in 1..=n + 10 {
            let kind = if call % 10 == 0 { Kind::Boundary } else { Kind::Other };
            if light.split_here(kind) && first.is_none() {
                first = Some(call);
            }
        }
        HALF_HERE.set(false);
        let first = first.expect("a split point within the calls");
        assert!(first > n / 2 && first <= n / 2 + 10, "{first} with every {n}");
    }

    #[test]
    fn the_split_line_tells_segments_and_the_light_pass_cost() {
        let text = split_words([12, 30_000, 2_000_000], 6, 2.0, true);
        assert!(text.contains("6.0 segments begun after split points, in 3.0 lists"), "{text}");
        assert!(text.contains("15000 state calls in 1.00 ms; splitting now on"), "{text}");
    }

    #[test]
    fn a_split_point_comes_at_the_first_boundary_after_the_calls() {
        let mut light = Light::default();
        let n = every();
        let mut points = Vec::new();
        for call in 1..=3 * (n + 10) {
            // Every tenth call a boundary.
            let kind = if call % 10 == 0 { Kind::Boundary } else { Kind::Other };
            if light.split_here(kind) {
                points.push(call);
            }
        }
        assert_eq!(points.len(), 3, "{points:?}");
        // The first boundary past `n` calls.
        assert!(points[0] > n && points[0] <= n + 10, "{points:?}");
        assert!(points[1] - points[0] > n);
        // A reset begins again.
        light.reset(std::ptr::null());
        assert!(!light.split_here(Kind::Boundary));
    }

    #[test]
    fn the_line_tells_points_matches_and_differing_fields() {
        let mut by = vec![0u64; FIELDS.len()];
        by[2] = 3;
        let text = words([20, 17, 4000, 2_000_000], &by, 4, 2.0);
        assert!(text.contains("10.0 split points, in 2.0 lists"), "{text}");
        assert!(text.contains("matched the translator at 17 of 20 (differing: graphics roots 3)"), "{text}");
        assert!(text.contains("state calls 2000 in 1.00 ms"), "{text}");
        let text = words([5, 5, 0, 0], &vec![0; FIELDS.len()], 1, 1.0);
        assert!(text.contains("(no field differed)"), "{text}");
    }
}
