//! One more try for memory of the card the system refused
//! (`CMAC_COMMIT_GIVE_BACK`): a heap, a texture or a buffer refused for want
//! of memory was missing from then on (a texture never made shows as nothing).
//! What nothing uses is given back first ([`give_back`]), then the call is made
//! once more, never oftener. Who still lacks something asks for it again later
//! ([`super::again`]); such a retry ([`retrying`]), and nothing else, gives
//! nothing back for a while after giving back did not help one ([`Rest`]).
//!
//! 2026-12-22, 2026-12-30.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::HRESULT;

/// `E_OUTOFMEMORY`, `ERROR_NOT_ENOUGH_MEMORY` and `ERROR_COMMITMENT_LIMIT` as
/// results of a call.
const NO_MEMORY: [i32; 3] = [0x8007_000E_u32 as i32, 0x8007_0008_u32 as i32, 0x8007_05AF_u32 as i32];

/// Whether `hr` refuses for want of memory (a removed device or an invalid
/// call never is).
pub(crate) fn no_memory(hr: HRESULT) -> bool {
    NO_MEMORY.contains(&hr.0)
}

/// `CMAC_COMMIT_GIVE_BACK`: on unless turned off, read once.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_COMMIT_GIVE_BACK");
        tracing::info!(on, "card memory: a refused allocation gives unused memory back and is made once more (CMAC_COMMIT_GIVE_BACK)");
        on
    })
}

thread_local! {
    /// This thread is giving back: an allocation refused inside of it is not
    /// tried again.
    static GIVING: Cell<bool> = const { Cell::new(false) };
    /// How often an allocation on this thread stayed refused for want of memory.
    static SHORT: Cell<u64> = const { Cell::new(0) };
    /// This thread asks again for what was refused before ([`retrying`]).
    static RETRYING: Cell<bool> = const { Cell::new(false) };
}

/// `make`, which a gate ([`super::again::Gate`]) let through: its allocations are
/// asked for again, not by the frame, and may give nothing back ([`Rest`]).
pub(crate) fn retrying<T>(make: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            RETRYING.with(|r| r.set(self.0));
        }
    }
    let _before = Before(RETRYING.with(|r| r.replace(true)));
    make()
}

/// `make`, and whether an allocation in it stayed refused for want of memory:
/// what gives nothing back may lack the memory or be wrong, and only the first
/// is worth asking for again.
pub(crate) fn short_of<T>(make: impl FnOnce() -> T) -> (T, bool) {
    let before = SHORT.with(Cell::get);
    let made = make();
    (made, SHORT.with(Cell::get) != before)
}

struct Giving;

impl Giving {
    fn enter() -> Option<Giving> {
        // (Not `then_some(Giving)`: that makes one and drops it at once, which ends the first.)
        GIVING.with(|g| if g.replace(true) { None } else { Some(Giving) })
    }
}

impl Drop for Giving {
    fn drop(&mut self) {
        GIVING.with(|g| g.set(false));
    }
}

/// Since the start: refused, made at the second try, refused again, bytes
/// given back.
static COUNT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub(crate) fn counts() -> [u64; 4] {
    std::array::from_fn(|i| COUNT[i].load(Relaxed))
}

/// Gives back what nothing uses: the kept command allocators
/// (`crate::host::relieve`), idle copies as over the budget
/// (`super::trim::trim_urgent`), empty heaps, and the memory kept for later
/// reads and copies (`crate::mips::readpool`, `crate::heapfeed::keep`). The
/// bytes known to have gone.
/// The caller holds no lock of the heaps' pools.
fn give_back() -> u64 {
    let Some(_giving) = Giving::enter() else { return 0 };
    crate::host::relieve();
    let trimmed = super::trim::trim_urgent();
    let heaps = crate::heaps::release_empty_card_heaps(0).saturating_add(crate::heaps::release_empty_geometry_heaps());
    crate::directslab::reclaim();
    crate::rt::trim_transients();
    crate::mips::readpool::empty();
    crate::heapfeed::keep::empty();
    GAVE_AT.store(crate::host::now_ms().max(1), Relaxed);
    trimmed.saturating_add(heaps)
}

/// When memory was last given back here ([`crate::host::now_ms`]); 0: never.
static GAVE_AT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn gave_at() -> Option<u64> {
    Some(GAVE_AT.load(Relaxed)).filter(|&at| at != 0)
}

/// How long a retry ([`retrying`]) gives nothing back after giving back did not
/// help one: 1 s, doubled up to 8 s while it goes on. Giving back takes empty
/// heaps and kept memory from whoever uses them next, which a thing that is
/// missing already is not worth at every try. What the frame itself asks for is
/// neither held back by this nor counted in it: refused, some of it (a target) is
/// missing for good.
struct Rest {
    ms: u64,
    until: u64,
}

static REST: Mutex<Rest> = Mutex::new(Rest { ms: 0, until: 0 });

impl Rest {
    fn over(&self, now: u64) -> bool {
        now >= self.until
    }

    fn gave(&mut self, now: u64, helped: bool) {
        self.ms = if helped { 0 } else { (self.ms * 2).clamp(1_000, 8_000) };
        self.until = now + self.ms;
    }
}

/// `attempt`, and where `refused` says its error is one of memory and `on`,
/// `give` once and `attempt` once more, unless this is a retry and `rest` says
/// not yet.
fn once_more<T, E>(
    on: bool,
    rest: &Mutex<Rest>,
    now: impl Fn() -> u64,
    what: &str,
    bytes: u64,
    refused: impl Fn(&E) -> bool,
    give: impl FnOnce() -> u64,
    mut attempt: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let error = match attempt() {
        Ok(made) => return Ok(made),
        Err(error) => error,
    };
    if !refused(&error) {
        return Err(error);
    }
    COUNT[0].fetch_add(1, Relaxed);
    let short = || SHORT.with(|s| s.set(s.get() + 1));
    let retry = RETRYING.with(Cell::get);
    let rest = || rest.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !on || GIVING.with(Cell::get) || retry && !rest().over(now()) {
        short();
        return Err(error);
    }
    let given = give();
    COUNT[3].fetch_add(given, Relaxed);
    let again = attempt();
    if retry {
        rest().gave(now(), again.is_ok());
    }
    if again.as_ref().is_err_and(&refused) {
        short();
    }
    COUNT[if again.is_ok() { 1 } else { 2 }].fetch_add(1, Relaxed);
    if say() {
        tracing::warn!(
            what,
            asked_mb = bytes >> 20,
            given_back_mb = given >> 20,
            made = again.is_ok(),
            "card memory: an allocation was refused for want of memory and made once more after unused memory was given back"
        );
    }
    again
}

/// At most one such line in five seconds.
fn say() -> bool {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if last.is_some_and(|at| at.elapsed() < Duration::from_secs(5)) {
        return false;
    }
    *last = Some(Instant::now());
    true
}

/// A call of D3D12 that makes `what` of `bytes`, made once more where the
/// system refused the memory ([`give_back`]'s rule for locks holds).
pub(crate) fn again<T>(
    what: &str,
    bytes: u64,
    mut attempt: impl FnMut() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    // (A test binary has no title whose memory could be given back.)
    let on = on() && !cfg!(test);
    let refused = |e: &windows::core::Error| no_memory(e.code());
    once_more(on, &REST, crate::host::now_ms, what, bytes, refused, give_back, || {
        #[cfg(test)]
        if tests::refusing() {
            return Err(HRESULT(NO_MEMORY[0]).into());
        }
        attempt()
    })
}

/// Every allocation of this thread that goes through [`again`], or that asks
/// [`refusing`], is refused while `run` runs (tests: with a card or without).
#[cfg(test)]
pub(crate) fn refusing_all<T>(run: impl FnOnce() -> T) -> T {
    tests::refuse(run)
}

#[cfg(test)]
pub(crate) fn refusing() -> bool {
    tests::refusing()
}

/// The end of the account's line (`super::line`), once anything was refused.
pub(crate) fn summary() -> String {
    let [refused, made, refused_again, bytes] = counts();
    if refused == 0 {
        return String::new();
    }
    format!(
        "; allocations refused for want of memory since the start: {refused}, {made} made at the second try, \
         {refused_again} refused again, {} MB given back (CMAC_COMMIT_GIVE_BACK)",
        bytes >> 20
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static REFUSING: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn refusing() -> bool {
        REFUSING.with(Cell::get)
    }

    pub(super) fn refuse<T>(run: impl FnOnce() -> T) -> T {
        struct Over;
        impl Drop for Over {
            fn drop(&mut self) {
                REFUSING.with(|r| r.set(false));
            }
        }
        REFUSING.with(|r| r.set(true));
        let _over = Over;
        run()
    }

    fn run(on: bool, errors: &[i32]) -> (Result<u32, i32>, u32, u32) {
        run_at(&Mutex::new(Rest { ms: 0, until: 0 }), 0, on, errors)
    }

    fn run_at(rest: &Mutex<Rest>, now: u64, on: bool, errors: &[i32]) -> (Result<u32, i32>, u32, u32) {
        let (mut calls, mut gave) = (0, 0);
        let out = once_more(
            on,
            rest,
            || now,
            "test",
            0,
            |&e: &i32| no_memory(HRESULT(e)),
            || {
                gave += 1;
                0
            },
            || {
                calls += 1;
                errors.get(calls as usize - 1).map_or(Ok(calls), |&e| Err(e))
            },
        );
        (out, calls, gave)
    }

    #[test]
    fn a_refusal_for_memory_is_tried_once_more_and_nothing_else_is() {
        let oom = NO_MEMORY[0];
        assert_eq!(run(true, &[]), (Ok(1), 1, 0));
        assert_eq!(run(true, &[oom]), (Ok(2), 2, 1));
        assert_eq!(run(true, &[NO_MEMORY[2], oom, oom]), (Err(oom), 2, 1), "never a third time");
        // DXGI_ERROR_DEVICE_REMOVED and E_INVALIDARG go back at once.
        for other in [0x887A_0005_u32 as i32, 0x8007_0057_u32 as i32] {
            assert_eq!(run(true, &[other]), (Err(other), 1, 0));
        }
        assert_eq!(run(false, &[oom]), (Err(oom), 1, 0), "CMAC_COMMIT_GIVE_BACK=0");
    }

    /// Retries refused for good, every 16 ms for a minute, and beside each a request of the
    /// frame's own: that one gets the give-back and the second try every time, whatever became
    /// of the retries, and neither lengthens nor ends their rest.
    #[test]
    fn retries_that_giving_back_did_not_help_rest_and_the_frames_requests_never_do() {
        let oom = NO_MEMORY[0];
        let rest = Mutex::new(Rest { ms: 0, until: 0 });
        let mut gave = 0;
        for now in (0..60_000).step_by(16) {
            let (out, calls, given) = retrying(|| run_at(&rest, now, true, &[oom, oom]));
            assert_eq!((out, calls), (Err(oom), 1 + given), "nothing given back: no second try");
            gave += given;
            assert_eq!(run_at(&rest, now, true, &[oom]), (Ok(2), 2, 1), "a target, made at the second try");
            assert_eq!(run_at(&rest, now, true, &[oom, oom]), (Err(oom), 2, 1), "both, though refused before");
        }
        // At 0, 1, 3, 7 and then every 8 seconds, not 3750 times.
        assert_eq!(gave, 10);
        // Memory again: the first call is made as ever, and what helps is not held back.
        assert_eq!(retrying(|| run_at(&rest, 60_000, true, &[])), (Ok(1), 1, 0));
        for now in [70_000, 70_016, 70_032] {
            assert_eq!(retrying(|| run_at(&rest, now, true, &[oom])), (Ok(2), 2, 1));
        }
        // One within another's making is a retry to its end, and the thread none after it.
        retrying(|| {
            retrying(|| ());
            assert!(RETRYING.with(Cell::get));
        });
        assert!(!RETRYING.with(Cell::get));
    }

    #[test]
    fn a_thread_knows_a_refusal_for_memory_from_another_error() {
        let oom = NO_MEMORY[0];
        assert!(short_of(|| run(true, &[oom, oom])).1 && short_of(|| run(false, &[oom])).1);
        assert!(!short_of(|| run(true, &[oom])).1, "made at the second try");
        assert!(!short_of(|| run(true, &[0x8007_0057_u32 as i32])).1);
        let made = |v: u32| again("a test's", 0, || Ok(v)).ok();
        assert_eq!(short_of(|| refusing_all(|| made(1))), (None, true));
        assert_eq!(short_of(|| made(1)), (Some(1), false));
    }

    /// Upload memory outside the heaps is asked for twice as well, above all while the heaps'
    /// pause runs (from the second round on): then nothing else gives anything back for it.
    #[test]
    fn an_upload_buffer_of_its_own_has_a_second_try() {
        if crate::pager::alone::run("cardmem::commit::tests::an_upload_buffer_of_its_own_has_a_second_try", &[]) {
            return;
        }
        let Some(host) = crate::host::host() else { return };
        let up = || host.upload_buffer(crate::hostmem::Pool::Upload, 64).is_some();
        for _ in 0..3 {
            assert_eq!(short_of(|| refusing_all(up)), (false, true));
        }
        assert_eq!(short_of(up), (true, false));
    }

    #[test]
    fn a_refusal_while_giving_back_is_not_tried_again() {
        let _giving = Giving::enter().unwrap();
        assert!(Giving::enter().is_none());
        assert_eq!(run(true, &[NO_MEMORY[0]]), (Err(NO_MEMORY[0]), 1, 0));
    }
}
