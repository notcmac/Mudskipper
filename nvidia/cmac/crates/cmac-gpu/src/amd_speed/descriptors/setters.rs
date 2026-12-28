//! sc-memory-10 (2026-12-26): the material setter registry of the app's heap events
//! (`apps/cmac/src/heap_events.rs`: `Setters`, `Setting`, `setters_done`).
//!
//! Step 1, the counters: with `CMAC_AMD_W0_COUNTERS` (or [`SETTER_STRIPES`]) on an AMD card, the
//! material sets, the takes of the registry's lock that found it held (contended), and the binds
//! that waited for a setter of their own material. Once a second at most while flips come, a
//! black-box event (code 846 `amd.setter_stripes`) and, at the first second and each power of two
//! of them, the log line "material setters: material sets S, contended C, binds waited W".
//!
//! Step 2, the stripes: `CMAC_AMD_SETTER_STRIPES` on an AMD card splits the one registry (one
//! lock, one list, one condition variable) into [`STRIPES`] registries chosen by the material's
//! address. A bind waits only for setters of its own material, and all of them sit in that
//! material's stripe under that stripe's lock, so it waits for exactly what it waited for before.
//! The global count `SETTING` stays one count, raised inside the stripe's lock after the push and
//! lowered inside it after the removal, both `SeqCst`, so the ordering argument of
//! `material_binding` (its comment: a setter the count's load does not see had not entered when
//! the bind's stamps were stored) holds unchanged: it rests only on the count's increment being a
//! locked instruction before the title's function, and on the bind taking the lock of the list
//! that holds its material after the load. Off by default and on every other card: the app uses
//! its one global registry exactly as before (NVIDIA keeps it).
//!
//! Which registry is used is latched at the first ask ([`stripes`]) for the whole process, so a
//! setter never enters one registry and leaves the other.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};

/// sc-memory-10's black-box code: `amd.setter_stripes`.
pub const SETTER_STRIPES_CODE: u16 = 846;

/// The switch's name. Read through [`stripes`] (latched once), not through a [`super::super::Switch`],
/// whose answer can still change before the host device is made.
pub const SETTER_STRIPES: &str = "CMAC_AMD_SETTER_STRIPES";

/// How many stripes the registry is split into with the switch on.
pub const STRIPES: usize = 16;

/// Whether the stripes are used: `CMAC_AMD_SETTER_STRIPES` on an AMD card, asked once and kept.
#[inline]
pub fn stripes() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| super::super::switch(SETTER_STRIPES))
}

/// Whether the counters count: the W0 counters, or the stripes (whose event needs them).
#[inline]
fn counting() -> bool {
    super::super::w0::on() || stripes()
}

/// The stripe of `material`: its address without the low bits (materials are not packed closer
/// than 64 bytes), spread by a multiply so neighbours fall in different stripes.
#[inline]
pub(crate) fn stripe_of(material: usize, n: usize) -> usize {
    debug_assert!(n.is_power_of_two());
    let h = ((material as u64) >> 6).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (h >> 32) as usize & (n - 1)
}

/// The current second's counts.
#[derive(Default)]
pub(crate) struct Counts {
    sets: AtomicU64,
    contended: AtomicU64,
    waited: AtomicU64,
    flips: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Self {
        Self {
            sets: AtomicU64::new(0),
            contended: AtomicU64::new(0),
            waited: AtomicU64::new(0),
            flips: AtomicU64::new(0),
        }
    }

    fn take(&self) -> [u64; 4] {
        [&self.sets, &self.contended, &self.waited, &self.flips].map(|c| c.swap(0, Ordering::Relaxed))
    }
}

static COUNTS: Counts = Counts::new();

/// Takes `m`'s lock. With `count` false (the off path): `lock()`, as the app did. With it true:
/// `try_lock()` first, and a held lock is counted as contended on `counts` before the wait; a set
/// (`set`) is counted too. A poisoned lock is taken as the app takes it (its data is a list of
/// addresses that stays whole).
pub(crate) fn lock_on<'a, T>(m: &'a Mutex<T>, set: bool, count: bool, counts: &Counts) -> MutexGuard<'a, T> {
    if !count {
        return m.lock().unwrap_or_else(PoisonError::into_inner);
    }
    if set {
        counts.sets.fetch_add(1, Ordering::Relaxed);
    }
    match m.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(p)) => p.into_inner(),
        Err(TryLockError::WouldBlock) => {
            counts.contended.fetch_add(1, Ordering::Relaxed);
            m.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }
}

/// For the app's global registry (switch off): takes its lock, counting while [`counting`].
/// `set` is true at a setter's entry. Off, exactly `m.lock().unwrap_or_else(into_inner)`.
#[inline]
pub fn lock<T>(m: &Mutex<T>, set: bool) -> MutexGuard<'_, T> {
    lock_on(m, set, counting(), &COUNTS)
}

/// For the app's global registry: a bind waited for a setter of its material.
#[inline]
pub fn waited() {
    if counting() {
        COUNTS.waited.fetch_add(1, Ordering::Relaxed);
    }
}

/// One stripe: what the app's `Setters` is, for the materials that fall in it.
struct Stripe {
    materials: Mutex<Vec<usize>>,
    done: Condvar,
}

/// The registry split by material ([`stripe_of`]).
pub(crate) struct Registry<const N: usize> {
    stripes: [Stripe; N],
}

impl<const N: usize> Registry<N> {
    pub(crate) const fn new() -> Self {
        Self {
            stripes: [const {
                Stripe {
                    materials: Mutex::new(Vec::new()),
                    done: Condvar::new(),
                }
            }; N],
        }
    }

    fn of(&self, material: usize) -> &Stripe {
        &self.stripes[stripe_of(material, N)]
    }

    /// A setter of `material` enters (`Setting::new`): pushed, then the count raised, both in
    /// the stripe's lock, as the app does in its one lock.
    pub(crate) fn enter(&self, material: usize, setting: &AtomicUsize, count: bool, counts: &Counts) {
        let mut materials = lock_on(&self.of(material).materials, true, count, counts);
        materials.push(material);
        setting.fetch_add(1, Ordering::SeqCst);
    }

    /// The setter leaves (`Setting::drop`): removed, the count lowered, then its stripe's
    /// waiters woken.
    pub(crate) fn leave(&self, material: usize, setting: &AtomicUsize, count: bool, counts: &Counts) {
        let stripe = self.of(material);
        let mut materials = lock_on(&stripe.materials, false, count, counts);
        if let Some(i) = materials.iter().position(|&m| m == material) {
            materials.swap_remove(i);
        }
        setting.fetch_sub(1, Ordering::SeqCst);
        drop(materials);
        stripe.done.notify_all();
    }

    /// A bind of `material` ends with a setter in flight somewhere (`setters_done`): waits until
    /// no setter of `material` is. True when it had to wait.
    pub(crate) fn wait(&self, material: usize, count: bool, counts: &Counts) -> bool {
        let stripe = self.of(material);
        let mut materials = lock_on(&stripe.materials, false, count, counts);
        if !materials.contains(&material) {
            return false;
        }
        if count {
            counts.waited.fetch_add(1, Ordering::Relaxed);
        }
        while materials.contains(&material) {
            materials = stripe.done.wait(materials).unwrap_or_else(PoisonError::into_inner);
        }
        true
    }
}

static REGISTRY: Registry<STRIPES> = Registry::new();

/// At `Setting::new`, before the app's global lock: with the stripes on, enters the setter in its
/// stripe (raising `setting`) and returns true, so the app skips its own registry. Off: false,
/// nothing done.
#[inline]
pub fn enter(material: usize, setting: &AtomicUsize) -> bool {
    if !stripes() {
        return false;
    }
    REGISTRY.enter(material, setting, true, &COUNTS);
    true
}

/// At `Setting::drop`: with the stripes on, the setter leaves its stripe; true. Off: false.
#[inline]
pub fn leave(material: usize, setting: &AtomicUsize) -> bool {
    if !stripes() {
        return false;
    }
    REGISTRY.leave(material, setting, true, &COUNTS);
    true
}

/// At `setters_done`, before the app's global lock: with the stripes on, waits for the setters
/// of `material` in its stripe and says whether it waited (`Some`). Off: `None`, nothing done.
#[inline]
pub fn wait(material: usize) -> Option<bool> {
    stripes().then(|| REGISTRY.wait(material, true, &COUNTS))
}

/// When the current second began ([`super::view_clock`]; 0: none) and the seconds reported.
static SINCE_MS: AtomicU64 = AtomicU64::new(0);
static SECONDS: AtomicU64 = AtomicU64::new(0);

/// At each frame-heap flip (the app's `flipping`, on the update thread): while counting, once a
/// second at most, the event and (at powers of two of the seconds) the log line. Off: nothing.
#[inline]
pub fn flipped() {
    if counting() {
        second(stripes());
    }
}

fn second(on: bool) {
    COUNTS.flips.fetch_add(1, Ordering::Relaxed);
    let now = super::view_clock();
    let since = SINCE_MS.load(Ordering::Relaxed);
    if since == 0 {
        let _ = SINCE_MS.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    if !super::second_over(since, now)
        || SINCE_MS.compare_exchange(since, now, Ordering::Relaxed, Ordering::Relaxed).is_err()
    {
        return;
    }
    let [sets, contended, waited, flips] = COUNTS.take();
    let seconds = SECONDS.fetch_add(1, Ordering::Relaxed) + 1;
    super::super::event(SETTER_STRIPES_CODE, u16::from(on), [sets, contended, waited, flips]);
    if seconds.is_power_of_two() {
        let per_frame = sets as f64 / flips.max(1) as f64;
        tracing::info!(
            sets,
            contended,
            waited,
            flips,
            seconds,
            stripes = on,
            "material setters: material sets {sets}, contended {contended}, binds waited {waited} \
             ({per_frame:.1} sets a frame over {flips} flips, {:.1} s; {SETTER_STRIPES} {}, said at powers of two)",
            (now - since) as f64 / 1000.0,
            if on { "on" } else { "off" },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    /// The off path (switches unset in the tests, or another card than AMD's): the app's own
    /// registry is used and nothing is counted or recorded.
    #[test]
    fn off_the_app_keeps_its_own_registry_and_nothing_counts() {
        assert!(!stripes(), "unset in the tests");
        assert!(!counting());
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: off");
        let setting = AtomicUsize::new(0);
        assert!(!enter(0x1000, &setting));
        assert!(!leave(0x1000, &setting));
        assert_eq!(wait(0x1000), None);
        assert_eq!(setting.load(Ordering::SeqCst), 0, "the count is the app's alone");
        let m = Mutex::new(vec![1usize]);
        let before = [&COUNTS.sets, &COUNTS.contended, &COUNTS.waited].map(|c| c.load(Ordering::Relaxed));
        {
            let g = lock(&m, true);
            assert_eq!(*g, vec![1]);
        }
        waited();
        flipped();
        let after = [&COUNTS.sets, &COUNTS.contended, &COUNTS.waited].map(|c| c.load(Ordering::Relaxed));
        assert_eq!(before, after, "nothing counted off");
        assert_eq!(COUNTS.flips.load(Ordering::Relaxed), 0);
        assert_eq!(SINCE_MS.load(Ordering::Relaxed), 0, "no second begun, so no event or line");
    }

    #[test]
    fn the_code_is_the_lanes() {
        assert!(crate::amd_speed::plan_code(SETTER_STRIPES_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(SETTER_STRIPES_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841),
        );
        assert!(SETTER_STRIPES.starts_with(crate::amd_speed::PREFIX));
    }

    #[test]
    fn counted_locks_count_sets_and_contention() {
        let counts = Counts::new();
        let m = Mutex::new(());
        drop(lock_on(&m, true, true, &counts));
        drop(lock_on(&m, false, true, &counts));
        assert_eq!(counts.sets.load(Ordering::Relaxed), 1);
        assert_eq!(counts.contended.load(Ordering::Relaxed), 0);
        let m = Arc::new(Mutex::new(()));
        let held = m.lock().unwrap();
        let (m2, counts) = (Arc::clone(&m), Arc::new(counts));
        let c2 = Arc::clone(&counts);
        let t = std::thread::spawn(move || drop(lock_on(&m2, false, true, &c2)));
        while counts.contended.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        drop(held);
        t.join().unwrap();
        assert_eq!(counts.contended.load(Ordering::Relaxed), 1);
        let off = Counts::new();
        drop(lock_on(&m, true, false, &off));
        assert_eq!(off.take(), [0; 4], "uncounted takes count nothing");
    }

    #[test]
    fn stripes_spread_neighbours_and_stay_in_range() {
        let mut used = [0usize; STRIPES];
        for k in 0..256usize {
            let s = stripe_of(0x7ff6_1234_0000 + k * 0x140, STRIPES);
            used[s] += 1;
        }
        assert!(used.iter().all(|&n| n > 0), "every stripe used: {used:?}");
        assert_eq!(stripe_of(0x5000, STRIPES), stripe_of(0x5000, STRIPES));
    }

    /// The wait-for-own-material test: a bind of material A waits for A's setter and only for
    /// it; a bind of another material (in its own stripe, or in A's stripe) does not wait.
    #[test]
    fn a_bind_waits_for_its_own_material_only() {
        static R: Registry<STRIPES> = Registry::new();
        let counts = Arc::new(Counts::new());
        let setting = Arc::new(AtomicUsize::new(0));
        let a = 0x10_0000usize;
        let other = (1..).map(|k| a + k * 64).find(|&m| stripe_of(m, STRIPES) != stripe_of(a, STRIPES)).unwrap();
        let same = (1..).map(|k| a + k * 64).find(|&m| stripe_of(m, STRIPES) == stripe_of(a, STRIPES)).unwrap();

        R.enter(a, &setting, true, &counts);
        assert_eq!(setting.load(Ordering::SeqCst), 1);
        assert!(!R.wait(other, true, &counts), "another stripe's material: no wait");
        assert!(!R.wait(same, true, &counts), "another material of A's stripe: no wait");

        let left = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (c, l) = (Arc::clone(&counts), Arc::clone(&left));
        let binder = std::thread::spawn(move || {
            let waited = R.wait(a, true, &c);
            (waited, l.load(Ordering::SeqCst))
        });
        while counts.waited.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(20));
        assert!(!binder.is_finished(), "the bind of A waits while A's setter is in flight");
        left.store(true, Ordering::SeqCst);
        R.leave(a, &setting, true, &counts);
        let (waited, after_leave) = binder.join().unwrap();
        assert!(waited && after_leave, "it waited, and returned only after the setter left");
        assert_eq!(setting.load(Ordering::SeqCst), 0);
        assert!(!R.wait(a, true, &counts), "with A's setter gone: no wait");
        assert_eq!(counts.sets.load(Ordering::Relaxed), 1);
        assert_eq!(counts.waited.load(Ordering::Relaxed), 1);
    }

    /// Two setters of the same material: the bind waits until both have left, as with the one
    /// registry.
    #[test]
    fn two_setters_of_one_material_both_hold_the_bind() {
        static R: Registry<STRIPES> = Registry::new();
        let counts = Counts::new();
        let setting = AtomicUsize::new(0);
        let a = 0x20_0040usize;
        R.enter(a, &setting, false, &counts);
        R.enter(a, &setting, false, &counts);
        R.leave(a, &setting, false, &counts);
        assert_eq!(setting.load(Ordering::SeqCst), 1);
        assert!(R.stripes[stripe_of(a, STRIPES)].materials.lock().unwrap().contains(&a), "one still in flight");
        R.leave(a, &setting, false, &counts);
        assert!(!R.wait(a, false, &counts));
        assert_eq!(counts.take(), [0; 4], "uncounted: nothing");
    }
}
