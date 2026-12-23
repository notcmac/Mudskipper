//! One lock of ours around the three detours of the vehicles' buffer pool (`vehfree.rs`), so that they
//! run one at a time whoever calls them (`CMAC_VEH_LOCK`, on unless `0`, `off`, `false` or `no`).
//!
//! The title's own callers of the pool's two allocs and its free hold the pool's lock (title+0x76B8E70)
//! already, and `hooks::range_allocator` holds it across the whole of the grow function
//! (title+0xBC0380) since 2026-12-06. This lock is the belt beside those braces: should a caller ever
//! reach one of the three functions without the title's lock, the guard's walk and the title's own
//! still see lists nobody else is writing. It is taken inside the detours only and nothing in them
//! waits for a lock of the title's, so it cannot reverse the title's lock order. A thread may take it
//! again inside itself (the alloc's free-first calls the guarded free). It touches no byte of the
//! title: with `CMAC_VEH_LOCK=0` the detours run as they are, one inside another thread's or not.
//!
//! Credits. Ported from LARP More Better v0.8.1 (larp-more-better/larp-more-better, commit 82a3657,
//! GPL-3.0-or-later), `apps/larp/src/vehlock.rs` (`LARP_VEH_LOCK`) with its three tests; its default
//! (on) is kept. Ported 2026-12-22.

use std::cell::{Cell, UnsafeCell};
use std::sync::OnceLock;

use windows_sys::Win32::System::Threading::{AcquireSRWLockExclusive, ReleaseSRWLockExclusive, SRWLOCK, SRWLOCK_INIT};

struct PoolLock(UnsafeCell<SRWLOCK>);

// SAFETY: an SRWLOCK is made to be shared between threads; it is only used through its API.
unsafe impl Sync for PoolLock {}

static POOL: PoolLock = PoolLock(UnsafeCell::new(SRWLOCK_INIT));

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Whether the detours run one at a time: `CMAC_VEH_LOCK`, read once, said once.
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::vehfree::on(std::env::var("CMAC_VEH_LOCK").ok().as_deref(), true);
        tracing::info!(on, "veh pool: the pool's alloc and free detours run one at a time (CMAC_VEH_LOCK)");
        on
    })
}

/// Runs `f` with the lock held, if the switch is on.
pub(crate) fn held<R>(f: impl FnOnce() -> R) -> R {
    if !enabled() {
        return f();
    }
    let _held = Held::take();
    f()
}

struct Held {
    outer: bool,
}

impl Held {
    fn take() -> Self {
        let outer = DEPTH.with(|d| {
            let depth = d.get();
            d.set(depth + 1);
            depth == 0
        });
        if outer {
            // SAFETY: the static lock, taken once by this thread (its depth was 0).
            unsafe { AcquireSRWLockExclusive(POOL.0.get()) };
        }
        Held { outer }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get() - 1));
        if self.outer {
            // SAFETY: taken by this thread in `take`.
            unsafe { ReleaseSRWLockExclusive(POOL.0.get()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    // The three tests take the lock itself (`Held`), not through the switch: what `CMAC_VEH_LOCK` is in
    // the environment of a test run must not decide whether they test anything.

    #[test]
    fn a_thread_takes_the_lock_again_inside_itself() {
        let got = {
            let _a = Held::take();
            let _b = Held::take();
            let _c = Held::take();
            assert_eq!(DEPTH.with(Cell::get), 3);
            7
        };
        assert_eq!(got, 7);
        assert_eq!(DEPTH.with(Cell::get), 0);
        // And through the switch, whatever it is: the value comes back and nothing stays held.
        assert_eq!(held(|| held(|| held(|| 7))), 7);
        assert_eq!(DEPTH.with(Cell::get), 0);
    }

    #[test]
    fn detours_on_different_threads_never_overlap() {
        let inside = Arc::new(AtomicBool::new(false));
        let overlaps = Arc::new(AtomicU32::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let inside = inside.clone();
                let overlaps = overlaps.clone();
                std::thread::spawn(move || {
                    for _ in 0..500 {
                        let _outer = Held::take();
                        if inside.swap(true, Ordering::SeqCst) {
                            overlaps.fetch_add(1, Ordering::SeqCst);
                        }
                        {
                            let _inner = Held::take();
                            std::hint::spin_loop();
                        }
                        inside.store(false, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(overlaps.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_panic_inside_gives_the_lock_back() {
        let caught = std::panic::catch_unwind(|| {
            let _held = Held::take();
            panic!("inside");
        });
        assert!(caught.is_err());
        assert_eq!(DEPTH.with(Cell::get), 0);
        let other = std::thread::spawn(|| {
            let _held = Held::take();
            1
        })
        .join()
        .unwrap();
        assert_eq!(other, 1);
    }
}
