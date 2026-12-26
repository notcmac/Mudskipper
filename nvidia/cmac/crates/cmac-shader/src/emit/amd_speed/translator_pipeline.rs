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

static KEPT: AtomicU64 = AtomicU64::new(0);

/// Whether the 32-lane forms treat this program on their own, so its second try may differ
/// from the first for any reason: a `by_hash` rule for it (`LocalWaves`, `LanePairs`,
/// `WaveWide`, ...), or a code replacement held on 32-lane hosts alone (`Code::every_host`
/// false), which changes the instructions the refusal is made from. Unreadable: `true`, so the
/// second try is kept on a guess. Pure (sc-gpu-23 review).
pub(in crate::emit) fn wave_sensitive(container: &[u8]) -> bool {
    use super::super::by_hash;
    let Ok(c) = crate::dxbc::Container::parse(container) else {
        return true;
    };
    if by_hash::rule(&c).is_some() {
        return true;
    }
    let Ok(program) = super::super::translated_program(&c) else {
        return true;
    };
    let (len, fnv) = (program.code.len(), by_hash::code_key(&program.code));
    by_hash::CODE.iter().any(|r| !r.every_host && r.len == len && r.fnv == fnv)
}

/// After [`super::super::wave32_retry`]'s first half: whether a skip just made for
/// `container` is given back because the program is [`wave_sensitive`] (the skip uncounted,
/// counted as kept, nothing pending). Nothing skipped (off: always): `false`, nothing read.
pub(in crate::emit) fn unskip(container: &[u8]) -> bool {
    let Some(Pending::Skipped(i)) = PENDING.get() else {
        return false;
    };
    if !wave_sensitive(container) {
        return false;
    }
    SKIPPED[i].fetch_sub(1, Relaxed);
    KEPT.fetch_add(1, Relaxed);
    PENDING.set(None);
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
    /// First tries with a skip reason kept for their second try ([`wave_sensitive`]).
    pub kept: u64,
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
        kept: KEPT.load(Relaxed),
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

// ## sc-gpu-24: the decoded program, once per container (`CMAC_AMD_RULES_MEMO`, 2026-12-26)
//
// A program found in the shader cache at a warm start is still decoded twice [read in code]:
// once by `cmac-gpu`'s `pipeline::translation_of` (for what the console programs say beside the
// translation) and once more by the rules digest of its cache key (`by_hash::rules_for` ->
// `emit::translated_program`); a program translated afresh a third time (`translate`), and a
// fourth with the wave32 second try. Each decode inflates the console blob (`native::unpack`).
// The decode is a pure function of the container's bytes (`native.rs` reads no thread-local,
// static or environment [read in code]), so with the memo on, `translation_of` keeps its one
// decode for this thread while the translator runs ([`with_decoded`]), and
// `translated_program` takes it from there ([`decoded`]) for the same bytes alone: same
// program, same key bytes, same translation. Off (no scope), [`decoded`] says `None` and every
// decode is made as before.

/// The memo's switch (read by `cmac-gpu` on an AMD card; off by default).
pub const MEMO_SWITCH: &str = "CMAC_AMD_RULES_MEMO";

/// One container's decoded program on this thread: the container by its bytes' address and
/// length (an immutable borrow alive for the whole scope, so the same address and length are
/// the same bytes), the program `translated_program` picks, and how often it was served.
// (Read by `decoded` alone, whose caller is the hook in `emit::translated_program`.)
struct Decoded {
    at: usize,
    len: usize,
    program: crate::native::NativeProgram,
    hits: u64,
}

thread_local! {
    static DECODED: std::cell::RefCell<Option<Decoded>> = const { std::cell::RefCell::new(None) };
}

/// The program `emit::translated_program` takes of a container's decoded programs: the first
/// vertex, pixel, compute or mesh one. Pure.
pub fn pick(programs: &[crate::native::NativeProgram]) -> Option<&crate::native::NativeProgram> {
    use crate::native::HwStage;
    programs
        .iter()
        .find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms))
}

/// Restores the scope that held before [`with_decoded`], also when the closure unwinds.
struct Restore(Option<Decoded>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        let _ = DECODED.try_with(|d| *d.borrow_mut() = previous);
    }
}

/// Runs `f` with `programs` (the decode of the container whose bytes are `raw`, `Container::raw`)
/// served to this thread's `translated_program` of the same bytes. Returns what `f` gave and
/// how many decodes were served. Without a program to pick, nothing is kept (a decode there
/// fails as before).
pub fn with_decoded<R>(
    raw: &[u8],
    programs: &[crate::native::NativeProgram],
    f: impl FnOnce() -> R,
) -> (R, u64) {
    let Some(program) = pick(programs) else {
        return (f(), 0);
    };
    let mine = Decoded {
        at: raw.as_ptr() as usize,
        len: raw.len(),
        program: program.clone(),
        hits: 0,
    };
    let restore = Restore(DECODED.with(|d| d.borrow_mut().replace(mine)));
    let out = f();
    let hits = DECODED.with(|d| d.borrow().as_ref().map_or(0, |d| d.hits));
    drop(restore);
    (out, hits)
}

/// `translated_program`'s answer for the container whose bytes are `raw`, if this thread's
/// [`with_decoded`] scope holds it (counted); `None` otherwise (off: always).
pub(in crate::emit) fn decoded(raw: &[u8]) -> Option<crate::native::NativeProgram> {
    DECODED.with(|d| {
        let mut d = d.borrow_mut();
        let d = d.as_mut()?;
        if d.at != raw.as_ptr() as usize || d.len != raw.len() {
            return None;
        }
        d.hits += 1;
        Some(d.program.clone())
    })
}

#[cfg(test)]
mod memo_tests {
    use super::*;
    use crate::{Container, FourCC};

    #[path = "../../../../../tests/page_boundaries/page_boundary_input.rs"]
    mod page_boundary_input;

    /// A compute program that stores v2 at the address in v[0:1] (`scalar_scc.rs`'s form).
    fn container() -> Vec<u8> {
        const NULL: u32 = 125;
        let v_mov = |dst: u32, src: u32| 0x7E00_0200 | dst << 17 | src;
        let mut code = vec![v_mov(0, 2), v_mov(1, 3), v_mov(2, 4)];
        code.extend([0xDC00_8000 | 0x1C << 18, NULL << 16 | 2 << 8]);
        code.push(0xBF81_0000); // s_endpgm
        page_boundary_input::boundary_container(&code, 3, 4 << 1, [1, 1, 1])
    }

    fn programs(c: &Container) -> Vec<crate::native::NativeProgram> {
        crate::native_programs(c.part(FourCC::DXIL).unwrap().data).unwrap()
    }

    #[test]
    fn the_memo_serves_what_translated_program_decodes() {
        let bytes = container();
        let c = Container::parse(&bytes).unwrap();
        let ps = programs(&c);
        let made = super::super::super::translated_program(&c).unwrap();
        assert_eq!(pick(&ps), Some(&made), "the same pick");
        let ((), hits) = with_decoded(c.raw, &ps, || {
            assert_eq!(decoded(c.raw).as_ref(), Some(&made));
            assert_eq!(decoded(c.raw).as_ref(), Some(&made));
            // Other bytes (a copy) are not served, even equal ones.
            let copy = c.raw.to_vec();
            assert_eq!(decoded(&copy), None);
            assert_eq!(decoded(&c.raw[..c.raw.len() - 4]), None);
        });
        assert_eq!(hits, 2);
        assert_eq!(decoded(c.raw), None, "nothing after the scope");
    }

    /// Off (no scope): nothing is served, so every decode is made as before.
    #[test]
    fn off_nothing_is_served() {
        let bytes = container();
        let c = Container::parse(&bytes).unwrap();
        assert_eq!(decoded(c.raw), None);
        let ((), hits) = with_decoded(c.raw, &[], || assert_eq!(decoded(c.raw), None));
        assert_eq!(hits, 0, "no program to pick: nothing kept");
    }

    #[test]
    fn scopes_nest_and_unwind() {
        let a = container();
        let b = container();
        let (ca, cb) = (Container::parse(&a).unwrap(), Container::parse(&b).unwrap());
        let (pa, pb) = (programs(&ca), programs(&cb));
        let ((), outer) = with_decoded(ca.raw, &pa, || {
            let ((), inner) = with_decoded(cb.raw, &pb, || {
                assert!(decoded(cb.raw).is_some());
                assert!(decoded(ca.raw).is_none(), "the inner scope holds b alone");
            });
            assert_eq!(inner, 1);
            assert!(decoded(ca.raw).is_some(), "a again after the inner scope");
            let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_decoded(cb.raw, &pb, || panic!("test unwind"))
            }));
            assert!(unwound.is_err());
            assert!(decoded(ca.raw).is_some(), "a again after an unwind");
        });
        assert_eq!(outer, 2);
    }

    /// sc-gpu-23 review: a plain program (no `by_hash` rule, no 32-lane code rule) is not
    /// wave-sensitive, so its skip stands; unreadable bytes are, so their second try is kept;
    /// with nothing skipped `unskip` reads nothing and gives nothing back.
    #[test]
    fn a_skip_stands_only_for_a_program_the_32_lane_forms_do_not_treat() {
        let bytes = container();
        assert!(!wave_sensitive(&bytes));
        assert!(wave_sensitive(b"not a container"));
        PENDING.set(None);
        assert!(!unskip(b"not a container"), "nothing skipped: nothing given back");
        PENDING.set(Some(Pending::Skipped(0)));
        SKIPPED[0].fetch_add(1, Relaxed);
        let kept = KEPT.load(Relaxed);
        assert!(unskip(b"not a container"), "a skip of an unreadable program is given back");
        assert_eq!(PENDING.get(), None);
        assert!(KEPT.load(Relaxed) > kept);
        PENDING.set(Some(Pending::Skipped(0)));
        SKIPPED[0].fetch_add(1, Relaxed);
        assert!(!unskip(&bytes), "a plain program's skip stands");
        assert_eq!(PENDING.take(), Some(Pending::Skipped(0)));
    }

    /// The digest the shader cache keys on and the translation are byte-equal with and without
    /// the memo (with the `translated_program` hook in, the scope serves its decode).
    #[test]
    fn the_key_and_the_translation_are_equal_with_and_without() {
        let bytes = container();
        let c = Container::parse(&bytes).unwrap();
        let ps = programs(&c);
        let off = (crate::emit::rules_for(&bytes), crate::emit::translate(&bytes));
        let (on, _) = with_decoded(c.raw, &ps, || (crate::emit::rules_for(&bytes), crate::emit::translate(&bytes)));
        assert_eq!(on.0, off.0, "the same key bytes");
        assert_eq!(format!("{:?}", on.1), format!("{:?}", off.1), "the same translation");
    }

    /// The hook in `emit/mod.rs` lies in a sibling + `new-work-begin keys` region: no key reads it,
    /// whatever is switched on (the stock code drops sibling lines before any later switch is read;
    /// the sibling and new-work digests leave out `keys` regions).
    #[test]
    fn no_key_reads_the_memo_hook() {
        let code = crate::baseline_code_of(include_str!("../mod.rs"));
        assert!(!code.contains("translator_pipeline::decoded"));
        assert!(!crate::stock_of(include_str!("../mod.rs")).contains("translator_pipeline::decoded"));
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
