//! Guards of the title's own code, each for one fault. All but the last are vodka's
//! (skuza-oss/vodka, GPL-3.0-or-later, v0.9.0, ported 2026-12-22) and off there; here
//! the parachute's and the instance list's are on unless `0` (the owner's word of
//! 2026-12-22), and so is the last; the others only when their switch asks:
//!
//! - `CMAC_TITLE_WATCHDOG=lock-retry` (`apps/larp/src/hooks.rs`, #1889): a worker
//!   that spins on the title's recursive lock sleeps 1 ms after 1,024 tries with
//!   nothing changed.
//! - `CMAC_TITLE_WATCHDOG=table-probe` (`apps/larp/src/hooks/watchdog_table.rs`,
//!   ee6a282, #4766): two table lookups that can run for ever end after one pass.
//! - `CMAC_PARACHUTE_GUARD` (`crates/larp-loader/src/parachute_guard.rs`,
//!   @switchboy): the parachute mission's missing object is skipped.
//! - `CMAC_INSTANCE_LIST_GUARD` (`apps/larp/src/hooks.rs`, f87f5a6, @0-afk620's
//!   #2700 and @sanleesam's #3217): the title's instance list is not written past
//!   its end.
//! - `CMAC_TITLE_DENOISERS=reflections` or `=0`: see [`denoisers`].
//! - `CMAC_GROUP_ROUND_GUARD`: ours, 2026-12-23, see [`rounds`].
//!
//! (`CMAC_TITLE_WATCHDOG=0` is `run.rs`'s: the 30 s watchdog itself told to quit.)

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const WATCHDOG_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `CMAC_TITLE_WATCHDOG`, trimmed.
fn watchdog_mode() -> String {
    std::env::var("CMAC_TITLE_WATCHDOG").map(|v| v.trim().to_owned()).unwrap_or_default()
}

/// Puts in the guards that are on or asked for, for the title image at `base` with
/// this hash. Call before the title runs, after every other hook: each compares
/// the bytes it changes first.
pub fn install(hash: &str, base: usize, size_of_image: usize) {
    let watchdog = watchdog_mode();
    let parachute = cmac_core::switch::on_unless_off("CMAC_PARACHUTE_GUARD");
    let instances = cmac_core::switch::on_unless_off("CMAC_INSTANCE_LIST_GUARD");
    let rounds = cmac_core::switch::on_unless_off("CMAC_GROUP_ROUND_GUARD");
    let denoisers = std::env::var("CMAC_TITLE_DENOISERS").unwrap_or_default();
    let denoisers = denoisers.trim();
    tracing::info!(
        watchdog = watchdog.as_str(),
        parachute,
        instances,
        rounds,
        denoisers,
        "title guards (CMAC_TITLE_WATCHDOG, CMAC_PARACHUTE_GUARD, CMAC_INSTANCE_LIST_GUARD, CMAC_GROUP_ROUND_GUARD, \
         CMAC_TITLE_DENOISERS; the three guards are on unless 0)"
    );
    match watchdog.as_str() {
        "lock-retry" => watchdog_lock::install(hash, base),
        "table-probe" => watchdog_table::install(hash, base),
        "" | "0" | "1" => {}
        other => tracing::warn!("CMAC_TITLE_WATCHDOG={other} is none of 0, lock-retry and table-probe: ignored"),
    }
    if parachute {
        if cmac_loader::enable_parachute_guard(hash, base) {
            tracing::info!("parachute mission guard enabled");
        } else {
            tracing::warn!("parachute mission guard unavailable for this title image");
        }
    }
    if instances {
        instance_list::install(hash, base, size_of_image);
    }
    if rounds {
        rounds::install(hash, base);
    }
    denoisers::install(hash, base, denoisers);
}

mod denoisers;
mod rounds;
mod watchdog_table;

/// #1889: the worker at +0x27efac enters the title's recursive lock. Its
/// contended path at +0xa7c3ee loops immediately when +0x6180 cannot retain
/// a semaphore slot. A failed compare normally updates the caller's snapshot
/// and the loop makes progress. An unchanged, unavailable slot can burn a
/// whole processor until the watchdog fires. Back off only in that case.
/// This cannot repair a stale object or replace a missing unlock.
mod watchdog_lock {
    use std::cell::Cell;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    const CALL: usize = 0xA7_C3EE;
    const WAIT: usize = 0x6180;
    const ORIGINAL: [u8; 5] = [0xE8, 0x8D, 0x9D, 0x58, 0xFF];
    type Wait = unsafe extern "system" fn(usize, u32, *mut u64) -> u8;
    static WAIT_FN: OnceLock<Wait> = OnceLock::new();

    pub(super) fn install(hash: &str, base: usize) {
        if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
            tracing::warn!("hook: lock retry unavailable for this build");
            return;
        }
        // SAFETY: this exact image is mapped before title execution. The
        // caller passes the semaphore, a count of one and a stack snapshot.
        let original = unsafe { std::mem::transmute::<usize, Wait>(base + WAIT) };
        if WAIT_FN.set(original).is_err() {
            return;
        }
        // SAFETY: the loader verifies the direct call and its destination.
        // No other call to the semaphore helper is redirected.
        match unsafe { cmac_loader::call_site(base + CALL, &ORIGINAL, wait as *const () as usize) } {
            Ok(()) => tracing::info!("hook: recursive lock retry backoff enabled"),
            Err(error) => tracing::warn!(%error, "hook: lock retry not installed"),
        }
    }

    const LIMIT: u32 = 1024;

    #[derive(Clone, Copy, Default)]
    struct Retries {
        semaphore: usize,
        snapshot: u64,
        repeats: u32,
    }

    impl Retries {
        fn pause(&mut self, semaphore: usize, before: u64, after: u64, result: u8) -> bool {
            // The low seven bits are the slot, 127 requests a new one.
            if result != 0 || before != after || after & 127 == 127 {
                self.repeats = 0;
                return false;
            }
            if self.semaphore != semaphore || self.snapshot != after {
                *self = Self { semaphore, snapshot: after, repeats: 0 };
            }
            self.repeats += 1;
            if self.repeats < LIMIT {
                return false;
            }
            self.repeats = 0;
            true
        }
    }

    unsafe extern "system" fn wait(semaphore: usize, count: u32, snapshot: *mut u64) -> u8 {
        thread_local! { static RETRIES: Cell<Retries> = Cell::default(); }
        let original = WAIT_FN.get().expect("published before the call site");
        // SAFETY: the snapshot belongs to this caller's stack. Only the
        // original function reads or modifies the shared semaphore.
        let (before, result, after) = unsafe {
            let before = snapshot.read();
            let result = original(semaphore, count, snapshot);
            (before, result, snapshot.read())
        };
        let mut retries = RETRIES.get();
        let pause = retries.pause(semaphore, before, after, result);
        RETRIES.set(retries);
        if pause {
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    slot = after & 127,
                    balance = (after as i64) >> 32,
                    "watchdog: recursive lock retried {LIMIT} times with unchanged semaphore"
                );
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        result
    }

    #[cfg(test)]
    pub(super) fn place() -> (usize, usize) {
        (CALL, ORIGINAL.len())
    }

    #[test]
    fn wrapper_forwards_the_count_result_and_changed_snapshot() {
        let rel = i32::from_le_bytes(ORIGINAL[1..].try_into().unwrap());
        assert_eq!((CALL + 5).wrapping_add_signed(rel as isize), WAIT);
        unsafe extern "system" fn mock(semaphore: usize, count: u32, word: *mut u64) -> u8 {
            // SAFETY: the test gives us a writable stack word.
            unsafe { word.write(semaphore as u64) };
            count as u8
        }
        assert!(WAIT_FN.set(mock).is_ok());
        let mut word = 7;
        // SAFETY: the mock accepts these arguments and lives through the test.
        assert_eq!(unsafe { wait(42, 1, &mut word) }, 1);
        assert_eq!(word, 42);
    }

    #[test]
    fn retries_only_back_off_on_the_same_failed_wait_without_progress() {
        let mut retries = Retries::default();
        for _ in 1..LIMIT {
            assert!(!retries.pause(10, 3, 3, 0));
        }
        assert!(retries.pause(10, 3, 3, 0));
        for (addr, before, after, result) in [
            (20, 3, 3, 0), (10, 4, 4, 0), (10, 3, 5, 0), (10, 3, 3, 1), (10, 127, 127, 0),
        ] {
            retries = Retries::default();
            for _ in 1..LIMIT {
                assert!(!retries.pause(10, 3, 3, 0));
            }
            assert!(!retries.pause(addr, before, after, result));
            assert!(!retries.pause(10, 3, 3, 0));
        }
    }
}

// @0-afk620 #2700, adapted from @sanleesam #3217. The
// reserve assumes this is the sole grower and resets do not race appends.
// Skipping also omits the flag at +0x33 and processing at +0x4f2ab60.
// Both known callers ignore the return. This cannot repair prior damage.
mod instance_list {
    use super::{AtomicU64, AtomicUsize, Ordering};
    use cmac_game::hooks::InstanceList;
    use std::sync::atomic::AtomicU8;
    use std::sync::OnceLock;
    use std::time::Instant;

    const STRIDE: usize = 32;
    const PERMITS: usize = 256;
    const CAPACITY: usize = 47_500;
    /// sc-everything-07 (`CMAC_AMD_INSTANCE_PERMIT_SKIP`, AMD only): the records an append's
    /// cursor must still have before the reserved ones for it to go on without a permit. Sixteen
    /// times the permits: past them every append takes its permit as before, so the list can only
    /// run over if more than this many appends that skipped are in flight at once (each writes
    /// one record, the guard's own assumption).
    const SKIP_HEADROOM: usize = 16 * PERMITS;

    #[derive(Clone, Copy)]
    struct Layout {
        add: usize,
        first: usize,
        end_at: usize,
        last: usize,
        /// Below this cursor an append may skip its permit (`SKIP_HEADROOM` before `last`).
        quiet_end: usize,
    }

    impl Layout {
        fn checked(base: usize, size: usize, list: InstanceList) -> Option<Self> {
            let image_end = base.checked_add(size)?;
            let add = base.checked_add(list.add.rva)?;
            let first = base.checked_add(list.first)?;
            let end_at = base.checked_add(list.end_at)?;
            let span = end_at.checked_sub(first)?;
            let capacity = span / STRIDE;
            if base == 0 || add.checked_add(list.add.entry.len())? > image_end
                || end_at.checked_add(size_of::<usize>())? > image_end
                || !first.is_multiple_of(align_of::<usize>())
                || !end_at.is_multiple_of(align_of::<AtomicUsize>())
                || !span.is_multiple_of(STRIDE) || capacity != CAPACITY || capacity <= PERMITS
            {
                return None;
            }
            let last = end_at.checked_sub(PERMITS.checked_mul(STRIDE)?)?;
            let quiet_end = last.checked_sub(SKIP_HEADROOM * STRIDE)?.max(first);
            Some(Self { add, first, end_at, last, quiet_end })
        }

        /// Whether an append at `end` may skip its permit: the cursor check passes and the cursor
        /// is `SKIP_HEADROOM` records or more before the reserved ones.
        fn far_from_end(self, end: usize) -> bool {
            end < self.quiet_end && self.check_cursor(end).is_ok()
        }

        fn check_cursor(self, end: usize) -> Result<(), Refusal> {
            let Self { first, last, end_at, .. } = self;
            if !(first..last).contains(&end) || (end - first) % 32 != 0 {
                return Err(if (last..=end_at).contains(&end) && (end - last).is_multiple_of(STRIDE) {
                    Refusal::Capacity
                } else {
                    Refusal::Cursor
                });
            }
            Ok(())
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Refusal {
        Capacity,
        Cursor,
        Permit,
    }

    struct Permit<'a>(&'a AtomicUsize);

    impl<'a> Permit<'a> {
        fn take(active: &'a AtomicUsize) -> Result<Self, Refusal> {
            active.fetch_update(Ordering::Acquire, Ordering::Relaxed, |n| {
                n.checked_add(1).filter(|&next| next <= PERMITS)
            }).map_err(|_| Refusal::Permit)?;
            Ok(Self(active))
        }
    }

    impl Drop for Permit<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Release);
        }
    }

    fn forward(
        layout: Layout, active: &AtomicUsize, cursor: impl FnOnce() -> usize,
        original: impl FnOnce(usize) -> usize, instance: usize,
    ) -> Result<usize, Refusal> {
        let _permit = Permit::take(active)?;
        layout.check_cursor(cursor())?;
        Ok(original(instance))
    }

    /// [`forward`], or with `skip` (`CMAC_AMD_INSTANCE_PERMIT_SKIP`, AMD only) and a cursor far
    /// from the end the original without a permit. The bool: the permit was skipped.
    fn append(
        layout: Layout, active: &AtomicUsize, skip: bool, cursor: impl Fn() -> usize,
        original: impl FnOnce(usize) -> usize, instance: usize,
    ) -> (Result<usize, Refusal>, bool) {
        if skip && layout.far_from_end(cursor()) {
            return (Ok(original(instance)), true);
        }
        (forward(layout, active, cursor, original, instance), false)
    }

    /// sc-everything-07's mode, set once at install before title code runs: bit 0 skip the
    /// permit far from the end, bit 1 count. 0 (the old way) unless asked for on an AMD card.
    static MODE: AtomicU8 = AtomicU8::new(0);
    const MODE_SKIP: u8 = 1;
    const MODE_COUNT: u8 = 2;
    static APPENDS: AtomicU64 = AtomicU64::new(0);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);

    /// The counts for `cmac_gpu::amd_speed::loader_title`: appends and permits skipped (taken
    /// with `take`), and the refusals since install.
    fn counts(take: bool) -> [u64; 3] {
        let read = |n: &AtomicU64| if take { n.swap(0, Ordering::Relaxed) } else { n.load(Ordering::Relaxed) };
        let refused = [&CAPACITY_DROPS, &CURSOR_DROPS, &PERMIT_DROPS].map(|n| n.load(Ordering::Relaxed));
        [read(&APPENDS), read(&SKIPPED), refused.iter().sum()]
    }

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static LAYOUT: OnceLock<Layout> = OnceLock::new();
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    static CAPACITY_DROPS: AtomicU64 = AtomicU64::new(0);
    static CURSOR_DROPS: AtomicU64 = AtomicU64::new(0);
    static PERMIT_DROPS: AtomicU64 = AtomicU64::new(0);

    fn log_due(next: &AtomicU64, now_ms: u64) -> bool {
        next.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |deadline| {
            (now_ms >= deadline).then(|| now_ms.saturating_add(1000))
        }).is_ok()
    }

    fn refused(reason: Refusal) -> usize {
        let count = match reason {
            Refusal::Capacity => &CAPACITY_DROPS,
            Refusal::Cursor => &CURSOR_DROPS,
            Refusal::Permit => &PERMIT_DROPS,
        };
        count.fetch_add(1, Ordering::Relaxed);
        static START: OnceLock<Instant> = OnceLock::new();
        static NEXT: AtomicU64 = AtomicU64::new(0);
        if log_due(&NEXT, START.get_or_init(Instant::now).elapsed().as_millis() as u64) {
            if MODE.load(Ordering::Relaxed) & MODE_COUNT != 0 {
                // sc-everything-07's counters (AMD only): the appends on the same line.
                let [appends, skipped, _] = counts(false);
                tracing::warn!(
                    ?reason, capacity = CAPACITY_DROPS.load(Ordering::Relaxed),
                    invalid_cursor = CURSOR_DROPS.load(Ordering::Relaxed),
                    permits = PERMIT_DROPS.load(Ordering::Relaxed),
                    appends, permits_skipped = skipped,
                    "instance list: skipped an append"
                );
                return 0;
            }
            tracing::warn!(
                ?reason, capacity = CAPACITY_DROPS.load(Ordering::Relaxed),
                invalid_cursor = CURSOR_DROPS.load(Ordering::Relaxed),
                permits = PERMIT_DROPS.load(Ordering::Relaxed),
                "instance list: skipped an append"
            );
        }
        0
    }

    extern "system" fn add(instance: usize) -> usize {
        let trampoline = ORIGINAL.load(Ordering::Acquire);
        if trampoline == 0 {
            return 0;
        }
        let Some(&layout) = LAYOUT.get() else { return 0 };
        // SAFETY: the loader published the displaced entry with this ABI.
        let original: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(trampoline) };
        let cursor = || {
            // SAFETY: exact image, checked bounds and alignment. The cursor
            // is a pointer-sized atomic, sampled while holding a permit, or with
            // CMAC_AMD_INSTANCE_PERMIT_SKIP to see that it is far from the end.
            unsafe { AtomicUsize::from_ptr(layout.end_at as *mut usize) }.load(Ordering::Acquire)
        };
        let mode = MODE.load(Ordering::Relaxed);
        if mode == 0 {
            return forward(layout, &ACTIVE, cursor, |arg| original(arg), instance).unwrap_or_else(refused);
        }
        let (result, skipped) = append(layout, &ACTIVE, mode & MODE_SKIP != 0, cursor, |arg| original(arg), instance);
        if mode & MODE_COUNT != 0 {
            APPENDS.fetch_add(1, Ordering::Relaxed);
            if skipped {
                SKIPPED.fetch_add(1, Ordering::Relaxed);
            }
        }
        result.unwrap_or_else(refused)
    }

    pub(super) fn install(hash: &str, base: usize, size: usize) {
        let Some(list) = cmac_game::hooks::hooks(hash).and_then(|h| h.instance_list) else {
            tracing::warn!("instance list: no guard for this build");
            return;
        };
        let Some(layout) = Layout::checked(base, size, list) else {
            tracing::warn!("instance list: invalid image layout");
            return;
        };
        // SAFETY: the full hash names this entry and its entire range is in the mapped image.
        let bytes = unsafe { std::slice::from_raw_parts(layout.add as *const u8, list.add.entry.len()) };
        if bytes != list.add.entry || LAYOUT.set(layout).is_err() {
            tracing::warn!("instance list: unexpected entry or already installed");
            return;
        }
        // sc-everything-07 (CMAC_AMD_INSTANCE_PERMIT_SKIP, CMAC_AMD_W0_COUNTERS; AMD only, off by
        // default): set before the detour's release store, so title code sees it from its first
        // append. (false, false), the old way, unless asked for.
        let plan = cmac_gpu::amd_speed::loader_title::instance_plan();
        if plan != (false, false) {
            MODE.store((u8::from(plan.0) * MODE_SKIP) | (u8::from(plan.1) * MODE_COUNT), Ordering::Relaxed);
            cmac_gpu::amd_speed::loader_title::instance_ready(plan, PERMITS, SKIP_HEADROOM, counts);
        }
        // SAFETY: before title threads start, with the layout published before
        // the loader's release store. The loader compares the bytes again.
        match unsafe {
            cmac_loader::detour(layout.add, list.add.entry, list.add.rip_relative, add as *const () as usize, &ORIGINAL)
        } {
            Ok(()) => tracing::info!("instance list: enabled guard with {PERMITS} reserved records"),
            Err(e) => tracing::warn!("instance list: guard unavailable ({e})"),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const HASH: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
        const BASE: usize = 0x7ffd1ea40000;
        const SIZE: usize = 0x957_f178;

        fn list() -> InstanceList {
            cmac_game::hooks::hooks(HASH).unwrap().instance_list.unwrap()
        }

        #[test]
        fn only_the_checked_span_and_full_entry_are_accepted() {
            let l = list();
            let layout = Layout::checked(BASE, SIZE, l).unwrap();
            assert_eq!(layout.first, 0x7ffd27e4bff0);
            assert_eq!(layout.last, 0x7ffd27fbd170);
            assert_eq!(layout.end_at, 0x7ffd27fbf170);
            assert_eq!((layout.last - layout.first) / STRIDE, 47_244);
            for (base, size) in [(0, SIZE), (BASE + 1, SIZE), (BASE, SIZE - 1), (usize::MAX - 7, SIZE)] {
                assert!(Layout::checked(base, size, l).is_none());
            }
            for first in [0, l.end_at + 32, l.end_at - 32, l.first + 8, l.first - 32, usize::MAX] {
                assert!(Layout::checked(BASE, SIZE, InstanceList { first, ..l }).is_none());
            }
            for rva in [SIZE - 7, usize::MAX] {
                let mut bad = l;
                bad.add.rva = rva;
                assert!(Layout::checked(BASE, SIZE, bad).is_none());
            }
            let mut bad = l;
            bad.end_at = usize::MAX;
            assert!(Layout::checked(BASE, SIZE, bad).is_none());
        }

        #[test]
        fn mismatched_code_is_left_alone() {
            let entry = [0_u64; 1];
            let base = entry.as_ptr() as usize - list().add.rva;
            install(HASH, base, SIZE);
            assert!(LAYOUT.get().is_none());
            assert_eq!(ORIGINAL.load(Ordering::Relaxed), 0);
            assert_eq!(entry, [0]);
        }

        #[test]
        fn corrupt_or_full_cursor_does_not_touch_instance_or_list() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, last, end_at, .. } = layout;
            let active = AtomicUsize::new(0);
            for end in [0, 0x2_6728_2200, first - 32, first - 1, first + 1, last - 1,
                last + 1, end_at + 32, usize::MAX, last, last + 32, end_at] {
                let cursor = AtomicUsize::new(end);
                let mut instance = 42;
                let mut record = 7;
                let result = forward(layout, &active, || cursor.load(Ordering::Relaxed), |_| {
                    cursor.store(0, Ordering::Relaxed);
                    instance = 0;
                    record = 0;
                    1
                }, 123);
                let expected = if [last, last + 32, end_at].contains(&end) { Refusal::Capacity } else { Refusal::Cursor };
                assert_eq!(result, Err(expected));
                assert_eq!(result.unwrap_or_else(refused), 0);
                assert_eq!((cursor.load(Ordering::Relaxed), instance, record), (end, 42, 7));
                assert_eq!(active.load(Ordering::Relaxed), 0);
            }
            for end in [first, first + 32, last - 32, first] {
                assert_eq!(forward(layout, &active, || end, |arg| arg + 1, 41), Ok(42));
            }
        }

        #[test]
        fn permits_precede_cursor_load_and_span_recursive_calls() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let active = AtomicUsize::new(0);
            let held: Vec<_> = (0..PERMITS).map(|_| Permit::take(&active).unwrap()).collect();
            for _ in 0..2 {
                assert_eq!(forward(layout, &active, || panic!(), |_| panic!(), 0), Err(Refusal::Permit));
            }
            drop(held);
            let result = forward(layout, &active, || layout.first, |arg| {
                assert_eq!(active.load(Ordering::Relaxed), 1);
                forward(layout, &active, || layout.first, |inner| {
                    assert_eq!(active.load(Ordering::Relaxed), 2);
                    inner
                }, arg).unwrap()
            }, usize::MAX);
            assert_eq!(result, Ok(usize::MAX));
            assert_eq!(active.load(Ordering::Relaxed), 0);
            active.store(usize::MAX, Ordering::Relaxed);
            assert!(Permit::take(&active).is_err());
        }

        /// sc-everything-07 off (any card but AMD, or unasked): `append` is `forward`, permit and
        /// all, for every cursor; the mode is 0 so `add` calls `forward` itself.
        #[test]
        fn permit_skip_off_is_the_old_guard() {
            assert_eq!(MODE.load(Ordering::Relaxed), 0);
            assert_eq!(cmac_gpu::amd_speed::loader_title::instance_plan(), (false, false));
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, last, end_at, quiet_end, .. } = layout;
            let active = AtomicUsize::new(0);
            for end in [first, first + 32, quiet_end - 32, quiet_end, last - 32, last, end_at, first + 1, 0] {
                let old = forward(layout, &active, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a permit is held");
                    arg + 1
                }, 41);
                let (new, skipped) = append(layout, &active, false, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a permit is held");
                    arg + 1
                }, 41);
                assert_eq!((new, skipped), (old, false));
                assert_eq!(active.load(Ordering::Relaxed), 0);
            }
        }

        /// sc-everything-07 on: far from the end the permit is skipped and the same record is
        /// written; within the headroom, at the reserve or on a bad cursor it is the old guard.
        #[test]
        fn permit_skip_only_far_from_the_end_and_keeps_the_cursor_check() {
            let layout = Layout::checked(BASE, SIZE, list()).unwrap();
            let Layout { first, last, end_at, quiet_end, .. } = layout;
            assert_eq!(quiet_end, last - SKIP_HEADROOM * STRIDE);
            assert_eq!((quiet_end - first) / STRIDE, 47_244 - 4_096);
            let active = AtomicUsize::new(0);
            for end in [first, first + 32, quiet_end - 32] {
                let (result, skipped) = append(layout, &active, true, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 0, "no permit taken");
                    arg + 1
                }, 41);
                assert_eq!((result, skipped), (Ok(42), true));
            }
            for end in [quiet_end, quiet_end + 32, last - 32] {
                let (result, skipped) = append(layout, &active, true, || end, |arg| {
                    assert_eq!(active.load(Ordering::Relaxed), 1, "a permit is held");
                    arg + 1
                }, 41);
                assert_eq!((result, skipped), (Ok(42), false));
            }
            for (end, refusal) in [(last, Refusal::Capacity), (end_at, Refusal::Capacity),
                (first + 1, Refusal::Cursor), (first - 32, Refusal::Cursor), (0, Refusal::Cursor)] {
                let (result, skipped) = append(layout, &active, true, || end, |_| panic!("not written"), 41);
                assert_eq!((result, skipped), (Err(refusal), false));
            }
            // Every permit near the end still counts: full, the append is refused as before.
            let held: Vec<_> = (0..PERMITS).map(|_| Permit::take(&active).unwrap()).collect();
            assert_eq!(append(layout, &active, true, || last - 32, |_| panic!(), 0), (Err(Refusal::Permit), false));
            assert_eq!(append(layout, &active, true, || first, |arg| arg, 7), (Ok(7), true));
            drop(held);
            assert_eq!(active.load(Ordering::Relaxed), 0);
        }

        #[test]
        fn counts_take_resets_the_appends_not_the_refusals() {
            APPENDS.store(5, Ordering::Relaxed);
            SKIPPED.store(3, Ordering::Relaxed);
            // (The refusals are other tests' too, so only the appends are compared.)
            assert_eq!(counts(false)[..2], [5, 3]);
            assert_eq!(counts(true)[..2], [5, 3]);
            assert_eq!(counts(false)[..2], [0, 0]);
        }

        #[test]
        fn log_first_drop_then_at_most_once_per_second() {
            let next = AtomicU64::new(0);
            assert!(log_due(&next, 0));
            assert!(!log_due(&next, 0));
            assert!(!log_due(&next, 999));
            assert!(log_due(&next, 1000));
            assert!(!log_due(&next, 1999));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each `const NAME: usize = 0x..;` of `source` that has a `const NAME_ENTRY: [u8; n]`, the bytes
    /// there: address and `n`.
    fn code_places(source: &str) -> Vec<(usize, usize)> {
        let constant = |name: &str, kind: &str| {
            let rest = source.split_once(&format!("const {name}: {kind}"))?.1;
            Some(rest.split([';', ']']).next()?.trim().replace('_', ""))
        };
        source
            .split("const ")
            .filter_map(|rest| rest.split_once("_ENTRY: ").map(|(name, _)| name))
            .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .filter_map(|name| {
                let at = constant(name, "usize = 0x")?;
                let bytes = constant(&format!("{name}_ENTRY"), "[u8; ")?;
                Some((usize::from_str_radix(&at, 16).ok()?, bytes.parse().ok()?))
            })
            .collect()
    }

    /// The guards change code no hook of ours changes: every place of the table
    /// (its address and the bytes the hook names there) lies apart from theirs,
    /// and theirs from each other, so none moves or hides another's.
    #[test]
    fn the_guards_and_the_hooks_lie_apart() {
        let table = cmac_game::hooks::hooks(WATCHDOG_BUILD).unwrap();
        let text = format!("{table:?}");
        let spans: Vec<(usize, usize, String)> = text
            .split("rva: ")
            .skip(1)
            .filter_map(|rest| {
                let (at, rest) = rest.split_once(", ")?;
                let (_, bytes) = rest.split_once(": [")?;
                let (bytes, _) = bytes.split_once(']')?;
                let at: usize = at.parse().ok()?;
                Some((at, bytes.split(", ").count(), format!("hook at {at:#x}")))
            })
            .collect();
        assert!(spans.len() > 100, "{}", spans.len());
        assert!(spans.iter().any(|&(at, len, _)| (at, len) == (0x25E_6310, 8)), "the instance list's");
        let mut own = watchdog_table::places();
        own.push(watchdog_lock::place());
        own.extend(denoisers::places());
        own.extend(rounds::places());
        assert_eq!(own.len(), 14);
        // The ray tracing guards' code too, where it was: `cmac_hle::rtguards` keeps its places to
        // itself, so they are read from its source.
        let rt = code_places(include_str!("../../../crates/cmac-hle/src/rtguards.rs"));
        for place in [(0x1ee_a9e0, 7), (0x358_d170, 16), (0x545_1e10, 21)] {
            assert!(rt.contains(&place), "{place:#x?} of {rt:#x?}");
        }
        own.extend(rt);
        for (i, &(at, len)) in own.iter().enumerate() {
            for (hook, bytes, name) in &spans {
                assert!(at + len <= *hook || hook + bytes <= at, "guard at {at:#x} meets the {name}");
            }
            for &(other, bytes) in &own[i + 1..] {
                assert!(at + len <= other || other + bytes <= at, "guards at {at:#x} and {other:#x}");
            }
        }
    }

    /// Review, 2026-12-22. The same against the places of today's other ports that stand nearest,
    /// which are not in this tree: copied from their patches (`beer-sites`, `rt-rest`,
    /// `lmb-parity`), each with the count of bytes it names. The only bytes a guard has in common
    /// with any of them are three places that Beer RR's arming writes too, whole and with the
    /// same bytes: with `CMAC_TITLE_DENOISERS` set, whichever of the two comes second finds them
    /// changed, leaves them and says so (and `rt-rest` reads the first of them, to the same end).
    #[test]
    fn the_guards_and_todays_other_ports_lie_apart() {
        const SHARED: [(usize, usize); 3] = [(0x15e_b674, 7), (0x1ee_d726, 6), (0x22_af09, 6)];
        const OTHERS: [(usize, usize, &str); 11] = [
            (0x22_af02, 7, "beer-sites: the camera cut's stub"),
            (0x22_aef9, 5, "beer-sites: the frame's hook"),
            (0x22_aee0, 6, "rt-rest: the frame's update"),
            (0x1ee_803f, 7, "rt-rest: the probe buffers' clamp"),
            (0x1ee_805e, 7, "rt-rest: the probe buffers' size"),
            (0x1ee_ce61, 7, "rt-rest: the tile lists"),
            (0x1ee_ce68, 7, "rt-rest: the tile lists"),
            (0x1ee_ce6f, 7, "rt-rest: the tile views"),
            (0x1ee_ce8a, 7, "rt-rest: the tile views"),
            (0x4b40, 12, "lmb-parity: the recursive lock"),
            (0x4d9_da60, 8, "lmb-parity: the job queue's pop"),
        ];
        let denoisers: Vec<(usize, usize)> = denoisers::places().collect();
        for shared in SHARED {
            assert!(denoisers.contains(&shared), "{shared:#x?}");
        }
        let mut own = watchdog_table::places();
        own.push(watchdog_lock::place());
        // The instance list's entry, and the two places the parachute guard compares (it writes none).
        own.extend([(0x25e_6310, 8), (0x3de_5cea, 9), (0x3de_5e47, 12)]);
        own.extend(denoisers);
        own.extend(rounds::places());
        assert_eq!(own.len(), 17);
        for &(at, len) in &own {
            for (other, bytes, name) in OTHERS {
                assert!(at + len <= other || other + bytes <= at, "guard at {at:#x} meets {name}");
            }
            for (other, bytes) in SHARED {
                assert!((at, len) == (other, bytes) || at + len <= other || other + bytes <= at, "guard at {at:#x}");
            }
        }
        // (`lmb-parity` calls the function the lock's retry lies in, at its entry, and changes
        // none of its bytes: the retry's call is 0xbe bytes in.)
        assert_eq!(watchdog_lock::place().0 - 0xa7_c330, 0xbe);
    }
}
