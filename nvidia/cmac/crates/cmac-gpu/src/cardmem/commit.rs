//! One more try for memory of the card the system refused
//! (`CMAC_COMMIT_GIVE_BACK`): a heap, a texture or a buffer refused for want
//! of memory was missing from then on (a texture never made shows as nothing).
//! What nothing uses is given back first ([`give_back`]), then the call is made
//! once more, never oftener.
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-gpu/src/cardmem/commit.rs` (`LARP_COMMIT_GIVE_BACK`, on
//! there). 2026-12-22.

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
    let heaps = crate::heaps::release_empty_card_heaps(0);
    crate::directslab::reclaim();
    crate::rt::trim_transients();
    // (2026-12-22, at the merge: what More Better's other savings keep for a later use.)
    crate::mips::readpool::empty();
    crate::heapfeed::keep::empty();
    trimmed.saturating_add(heaps)
}

/// `attempt`, and where `refused` says its error is one of memory and `on`,
/// `give` once and `attempt` once more.
fn once_more<T, E>(
    on: bool,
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
    if !on || GIVING.with(Cell::get) {
        return Err(error);
    }
    let given = give();
    COUNT[3].fetch_add(given, Relaxed);
    let again = attempt();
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
    attempt: impl FnMut() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    // (A test binary has no title whose memory could be given back.)
    once_more(on() && !cfg!(test), what, bytes, |e: &windows::core::Error| no_memory(e.code()), give_back, attempt)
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

    fn run(on: bool, errors: &[i32]) -> (Result<u32, i32>, u32, u32) {
        let (mut calls, mut gave) = (0, 0);
        let out = once_more(
            on,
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

    #[test]
    fn a_refusal_while_giving_back_is_not_tried_again() {
        let _giving = Giving::enter().unwrap();
        assert!(Giving::enter().is_none());
        assert_eq!(run(true, &[NO_MEMORY[0]]), (Err(NO_MEMORY[0]), 1, 0));
    }
}
