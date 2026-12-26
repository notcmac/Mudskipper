//! The AMD speed plan's `translator-pipeline` lane, its translator part (`research/speed-plan/exec/lanes.md`
//! section 4, row 16; black-box codes 704-711, recorded by `cmac-gpu`'s
//! `amd_speed::translator_pipeline`, as this crate has no black box). Its switches through
//! [`super::switch`] or [`super::Switch`], on an AMD host only. In no translation's key
//! (`crate::amd_speed_sources`): code that changes a translation is keyed first
//! (`registry-step0.md`, "Translator keys").
//!
//! ## sc-gpu-23: the second try's reason filter (`CMAC_AMD_WAVE32_RETRY_FILTER`, 2026-12-26)
//!
//! The second try with 32-lane forms (`super::super::wave32_retry`, `CMAC_WAVE32_RETRY`, armed
//! on an AMD card of 64-lane waves) runs on any `Unsupported` first try. On every flight the same
//! five programs took it and none translated; all five for "a descriptor read only as data"
//! (`lower::ONLY_DATA`) both times [measured, gate-logs sc-gpu-23]. That refusal is made where a
//! descriptor load is matched to a view (its dword count, the view's kind and the measured-image
//! scope), none of which the lane forms touch [read in code, `lower.rs` `ONLY_DATA`], so the
//! second try can only fail the same way.
//!
//! - [`WAVE_FREE`]: the first-try reasons wave size does not touch. A deny list, so a reason not
//!   in it still takes the second try: no program that the second try could translate loses it.
//! - With the filter on ([`skips`]), a first try refused for one of them takes no second try: the
//!   first try's error is returned, as when both fail today. Output identical; worker time saved.
//! - Timed ([`Timed`]): each second try that runs while the filter or `CMAC_AMD_W0_COUNTERS` is
//!   on, so a flight with the filter off and the counters on measures what the filter saves.
//! - Told ([`set_note`], [`told`]): `cmac-gpu` logs "wave32 retry: tried T, skipped S by reason"
//!   and records black-box event 704 (`amd.wave32_retry`).
//! - Off (unset, or not an AMD host): no skip, no clock read, no count, no note; one
//!   thread-local read per program that took the second try.

use super::Switch;
use crate::ShaderError;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// The filter's switch (off by default; an AMD host only).
pub const FILTER_SWITCH: &str = "CMAC_AMD_WAVE32_RETRY_FILTER";
/// The plan's counters (`cmac-gpu` `amd_speed::w0`), as the translator reads them.
pub const COUNTERS_SWITCH: &str = "CMAC_AMD_W0_COUNTERS";

static FILTER: Switch = Switch::new(FILTER_SWITCH);
static COUNTERS: Switch = Switch::new(COUNTERS_SWITCH);

/// The first-try refusals (`ShaderError::Unsupported`'s `what`) that wave size does not touch:
/// the second try is skipped for these alone, with the filter on.
pub const WAVE_FREE: &[&str] = &[super::super::lower::ONLY_DATA];

static SKIPPED: [AtomicU64; WAVE_FREE.len()] = [const { AtomicU64::new(0) }; WAVE_FREE.len()];
static TIMED: AtomicU64 = AtomicU64::new(0);
static TIMED_NS: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    /// For tests on this thread: the filter and the counters on or off (else the switches').
    pub(crate) static TEST_ON: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
}

thread_local! {
    /// What this thread's last [`super::super::wave32_retry`] call did, for [`told`].
    static PENDING: Cell<Option<Pending>> = const { Cell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    /// Skipped for [`WAVE_FREE`]`[i]`.
    Skipped(usize),
    /// A second try ran in this many ns.
    Tried(u64),
}

fn switches() -> (bool, bool) {
    #[cfg(test)]
    if let Some(on) = TEST_ON.get() {
        return on;
    }
    (FILTER.on(), COUNTERS.on())
}

/// Whether the filter is on (set, and an AMD host).
pub fn filter_on() -> bool {
    switches().0
}

/// Whether second tries are timed and told: the filter or the counters on.
pub fn measuring() -> bool {
    let (filter, counters) = switches();
    filter || counters
}

/// The [`WAVE_FREE`] index of a first try's error, if it is one of them. Pure.
pub fn wave_free(e: &ShaderError) -> Option<usize> {
    match e {
        ShaderError::Unsupported { what, .. } => WAVE_FREE.iter().position(|w| w == what),
        _ => None,
    }
}

/// Whether a first try refused with `e` skips the second try, the filter as given. Pure.
pub fn skip_for(filter: bool, e: &ShaderError) -> Option<usize> {
    if filter { wave_free(e) } else { None }
}

/// Whether the second try is skipped for this first try's error (the filter on and a
/// [`WAVE_FREE`] reason); counted and kept for [`told`] when so.
pub(in crate::emit) fn skips(e: &ShaderError) -> bool {
    let Some(i) = skip_for(filter_on(), e) else {
        return false;
    };
    SKIPPED[i].fetch_add(1, Relaxed);
    PENDING.set(Some(Pending::Skipped(i)));
    true
}

/// A second try's clock: started only while [`measuring`]; on drop the try's time is added and
/// kept for [`told`].
pub(in crate::emit) struct Timed(Option<Instant>);

impl Timed {
    pub(in crate::emit) fn start() -> Self {
        Self(measuring().then(Instant::now))
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            let ns = u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX);
            TIMED.fetch_add(1, Relaxed);
            TIMED_NS.fetch_add(ns, Relaxed);
            PENDING.set(Some(Pending::Tried(ns)));
        }
    }
}

/// The filter's counts since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetryFilterCounts {
    /// Second tries that ran (`wave32_retry`'s own count, all of them).
    pub tried: u64,
    /// Of those, timed ([`measuring`]).
    pub timed: u64,
    /// Their time in all, ns.
    pub timed_ns: u64,
    /// Second tries skipped, every reason.
    pub skipped: u64,
}

/// One program the filter skipped or timed, for the host's note ([`set_note`]).
#[derive(Debug, Clone)]
pub struct RetryFilterNote {
    /// The program's hash (`by_hash`'s); 0 if not read.
    pub program: u64,
    /// The [`WAVE_FREE`] reason it was skipped for; `None`: its second try ran.
    pub skipped: Option<&'static str>,
    /// The second try's time, ns (0 when skipped).
    pub ns: u64,
    /// [`counts`] with this one counted.
    pub counts: RetryFilterCounts,
}

static NOTE: OnceLock<fn(&RetryFilterNote)> = OnceLock::new();

/// Who is told of each skip or timed second try (`cmac-gpu`: the log and the black box). Once.
pub fn set_note(note: fn(&RetryFilterNote)) {
    let _ = NOTE.set(note);
}

/// The skips by reason since the start ([`WAVE_FREE`]'s order).
pub fn skipped_by_reason() -> Vec<(&'static str, u64)> {
    WAVE_FREE
        .iter()
        .zip(&SKIPPED)
        .map(|(w, n)| (*w, n.load(Relaxed)))
        .collect()
}

/// The counts since the start.
pub fn counts() -> RetryFilterCounts {
    RetryFilterCounts {
        tried: super::super::wave32_retry::counts().tries,
        timed: TIMED.load(Relaxed),
        timed_ns: TIMED_NS.load(Relaxed),
        skipped: SKIPPED.iter().map(|n| n.load(Relaxed)).sum(),
    }
}

/// After one program's [`super::super::wave32_retry`] call: tells the note of its skip or timed
/// second try, if any (`program` is read only then). Nothing pending (off): nothing done.
pub(in crate::emit) fn told(program: impl FnOnce() -> u64) {
    let Some(pending) = PENDING.take() else {
        return;
    };
    let (skipped, ns) = match pending {
        Pending::Skipped(i) => (Some(WAVE_FREE[i]), 0),
        Pending::Tried(ns) => (None, ns),
    };
    if let Some(note) = NOTE.get() {
        note(&RetryFilterNote {
            program: program(),
            skipped,
            ns,
            counts: counts(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_on<R>(filter: bool, counters: bool, f: impl FnOnce() -> R) -> R {
        crate::scope::with_cell(&TEST_ON, Some((filter, counters)), f)
    }

    fn unsupported(what: &'static str) -> ShaderError {
        ShaderError::Unsupported {
            offset: 0x1d70,
            what,
        }
    }

    #[test]
    fn only_a_wave_free_reason_with_the_filter_on_is_skipped() {
        let only_data = unsupported(super::super::super::lower::ONLY_DATA);
        assert_eq!(wave_free(&only_data), Some(0));
        assert_eq!(skip_for(true, &only_data), Some(0));
        assert_eq!(
            skip_for(false, &only_data),
            None,
            "the filter off: the second try as before"
        );
        assert_eq!(
            skip_for(true, &unsupported("v_permlane64_b32")),
            None,
            "any other reason still takes it"
        );
        assert_eq!(skip_for(true, &ShaderError::Malformed("x")), None);
        // The measured refusal's text is the one the filter knows.
        assert!(
            only_data
                .to_string()
                .ends_with("a descriptor read only as data is not supported")
        );
    }

    /// Through `wave32_retry::second_try` on a 64-lane host: off (or another host), an
    /// only-as-data refusal takes the second try as before; the filter on, it is tried once.
    #[test]
    fn the_second_try_is_skipped_only_with_the_filter_on() {
        use super::super::super::{lower, wave32_retry};
        let only_data = || unsupported(lower::ONLY_DATA);
        crate::scope::with_cell(&lower::TEST_HOST_WAVE32, Some(false), || {
            for (filter, counters, calls_wanted) in
                [(false, false, 2), (false, true, 2), (true, false, 1)]
            {
                with_on(filter, counters, || {
                    let calls = Cell::new(0);
                    let (out, tried) = wave32_retry::second_try(|| {
                        calls.set(calls.get() + 1);
                        Err::<(), _>(only_data())
                    });
                    assert!(
                        matches!(out, Err(ShaderError::Unsupported { what, .. }) if what == lower::ONLY_DATA)
                    );
                    assert_eq!(
                        calls.get(),
                        calls_wanted,
                        "filter {filter}, counters {counters}"
                    );
                    assert_eq!(tried.is_some(), calls_wanted == 2);
                    assert_eq!(
                        PENDING.take().is_some(),
                        filter || counters,
                        "pending only while measured"
                    );
                    // another reason: the second try with the filter on too
                    calls.set(0);
                    let _ = wave32_retry::second_try(|| {
                        calls.set(calls.get() + 1);
                        Err::<(), _>(unsupported("needs 32"))
                    });
                    assert_eq!(calls.get(), 2);
                    PENDING.set(None);
                });
            }
        });
    }

    /// The new lines in `wave32_retry.rs` lie in added regions: its key (while armed) is the one
    /// it was, so no AMD translation is made again for them.
    #[test]
    fn the_second_trys_key_takes_none_of_the_filter() {
        let code = crate::baseline_code_of(include_str!("../wave32_retry.rs"));
        assert!(!code.contains("amd_speed") && !code.contains("_timed"));
    }

    #[test]
    fn unset_or_not_an_amd_host_is_off() {
        // The real switches: unset, off on an AMD host too.
        if std::env::var_os(FILTER_SWITCH).is_none() {
            super::super::test_host(true, || assert!(!FILTER.on()));
        }
        super::super::test_host(false, || {
            assert!(
                !FILTER.on() && !COUNTERS.on(),
                "never on another maker's host"
            );
        });
    }

    /// Off: nothing skipped, no clock, nothing pending, no note.
    #[test]
    fn off_nothing_is_skipped_timed_or_told() {
        with_on(false, false, || {
            assert!(!skips(&unsupported(super::super::super::lower::ONLY_DATA)));
            assert!(Timed::start().0.is_none());
            drop(Timed::start());
            assert_eq!(PENDING.get(), None);
            let read = Cell::new(false);
            told(|| {
                read.set(true);
                1
            });
            assert!(!read.get(), "the program is not even read");
            // (no count is compared: the counts are process-wide, other tests add to them)
        });
    }

    #[test]
    fn on_a_skip_and_a_timed_try_are_counted_and_told_once() {
        with_on(true, false, || {
            let before = counts();
            assert!(skips(&unsupported(super::super::super::lower::ONLY_DATA)));
            assert_eq!(PENDING.get(), Some(Pending::Skipped(0)));
            told(|| 7);
            assert_eq!(PENDING.get(), None, "told once");
            assert!(counts().skipped > before.skipped);
            assert!(
                !skips(&unsupported("other")),
                "another reason is not skipped"
            );
            drop(Timed::start());
            assert!(matches!(PENDING.get(), Some(Pending::Tried(_))));
            told(|| 7);
            assert!(counts().timed > before.timed);
        });
        // The counters alone time, and skip nothing.
        with_on(false, true, || {
            assert!(!skips(&unsupported(super::super::super::lower::ONLY_DATA)));
            assert!(Timed::start().0.is_some());
            PENDING.set(None);
        });
    }
}
