//! The title's GPU fence wait sleeps (`MUD_FENCE_WAIT=1`; off by default,
//! `MUD_AB` can pick it; the decompile plan's R1.8, chapter 6 P1,
//! 2026-12-11).
//!
//! The title waits for its GPU sync points in title+0x4fb0ad0 with
//! `monitorx`/`mwaitx` on the fence's value, our `Fence.value` (its
//! `gpu_address`, vtable +0x60). The loader makes `monitorx` a no-op and
//! `mwaitx` a `pause` at their first fault (`mudskipper_loader`'s
//! `console_insn`), so the frame's "two frames in flight" throttle
//! (title+0x2474740) spins on `pause` and `Sleep(0)` on the frame-end thread
//! for as long as the card is behind; the wait's other form sleeps a whole
//! `Sleep(1)` after each look.
//!
//! With the switch the loader makes both sleeps (`Sleep(0)` at
//! title+0x4fb0c22, `Sleep(1)` at +0x4fb0d8e) calls of [`title_wait_spin`]
//! and [`title_wait_poll`] (`mudskipper_loader::fence_wait`), with the
//! fence's word (`rdi` there), the value waited for (`rsi`), and the wait's
//! context and test (`r14`, `r12`). With the title's own test and no context
//! (the frame throttle's; else the title's sleep, as larp's detour of the
//! same wait does), a call returns at once where the value is reached (the
//! 56-bit difference not negative, or a lost device), else looks at the word
//! for `MUD_FENCE_SPIN_US` (20 by default, 0 to 1000), then sleeps on it with
//! `WaitOnAddress` until it moves, at most `MUD_FENCE_WAIT_MS` (25 by default,
//! 1 to 1000; larp's safety net, whose 1 ms woke a GPU-bound frame's thread
//! every millisecond). The title looks again after it, as after its sleep,
//! and runs its stall timer. Whatever stores a fence's word wakes those
//! asleep on it ([`wake`]: `crate::fence::set` and the lists' bottom-of-pipe
//! writes, `crate::queue::Written`). In a `MUD_AB` phase with it off the
//! calls sleep as the title's did.
//!
//! Every 5 s a line (`fence wait`): the calls, those that found the value
//! reached, those the spin ended, the sleeps (woken; timed out; timed out
//! with the value moved, a store that woke nobody), the wakes, the time
//! asleep and the calls that slept as the title's.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{Sleep, WaitOnAddress, WakeByAddressAll};

/// What the switch says: on or off for the run, or `MUD_AB`'s bit.
fn bit() -> &'static Result<bool, u32> {
    static BIT: OnceLock<Result<bool, u32>> = OnceLock::new();
    BIT.get_or_init(|| match crate::ab::bit("MUD_FENCE_WAIT") {
        Some(bit) => Err(bit),
        None => Ok(crate::switch::on("MUD_FENCE_WAIT")),
    })
}

/// Whether the loader is to place the calls: the switch is on, or `MUD_AB`
/// may turn it on.
pub fn asked() -> bool {
    !matches!(bit(), Ok(false))
}

/// Whether the calls sleep on the fence now (else as the title's).
fn on() -> bool {
    #[cfg(test)]
    if FORCE_ON.with(std::cell::Cell::get) {
        return true;
    }
    match bit() {
        Ok(on) => *on,
        Err(bit) => crate::ab::on(*bit),
    }
}

/// How long a call looks at the word before it sleeps (`MUD_FENCE_SPIN_US`).
fn spin() -> Duration {
    static US: OnceLock<u64> = OnceLock::new();
    Duration::from_micros(*US.get_or_init(|| parse_spin(std::env::var("MUD_FENCE_SPIN_US").ok().as_deref())))
}

/// Microseconds from 0 to 1000; 20 when unset or not that.
fn parse_spin(spec: Option<&str>) -> u64 {
    spec.and_then(|s| s.trim().parse::<u64>().ok()).filter(|us| *us <= 1000).unwrap_or(20)
}

/// The longest a call sleeps (`MUD_FENCE_WAIT_MS`).
fn sleep_most_ms() -> u32 {
    static MS: OnceLock<u32> = OnceLock::new();
    *MS.get_or_init(|| parse_sleep_ms(std::env::var("MUD_FENCE_WAIT_MS").ok().as_deref()))
}

/// Milliseconds from 1 to 1000; 25 when unset or not that.
fn parse_sleep_ms(spec: Option<&str>) -> u32 {
    spec.and_then(|s| s.trim().parse::<u32>().ok()).filter(|ms| (1..=1000).contains(ms)).unwrap_or(25)
}

/// The title's test of a sync point (title+0x10a330): `value` has reached
/// `wanted` when their difference, as 56 bits, is not negative. All ones is
/// a lost device, which the title looks at first.
pub(crate) fn reached(value: u64, wanted: u64) -> bool {
    value == u64::MAX || value.wrapping_sub(wanted) & 1 << 55 == 0
}

/// The title's own test's code (title+0x10a330): `sub rcx, rdx ; bt rcx,
/// 37h ; setae al ; ret`.
static TITLE_TEST: [u8; 12] = [0x48, 0x29, 0xd1, 0x48, 0x0f, 0xba, 0xe1, 0x37, 0x0f, 0x93, 0xc0, 0xc3];

/// Whether the wait's test at `test` is the title's own (its code read once
/// and the address kept): [`reached`] is then the title's answer too.
fn title_test(test: usize) -> bool {
    static KNOWN: AtomicUsize = AtomicUsize::new(0);
    if test == 0 {
        return false;
    }
    if KNOWN.load(Ordering::Relaxed) == test {
        return true;
    }
    // SAFETY: the function the title's wait calls for its test: code of the
    // title's image, mapped and readable.
    let same = unsafe { std::slice::from_raw_parts(test as *const u8, TITLE_TEST.len()) } == TITLE_TEST;
    if same {
        KNOWN.store(test, Ordering::Relaxed);
    }
    same
}

/// The calls have been placed and one has come: stores wake.
static PLACED: AtomicBool = AtomicBool::new(false);
/// Threads asleep in [`wait`] now (or about to be).
static ASLEEP: AtomicU32 = AtomicU32::new(0);

/// In place of the title's `Sleep(0)` in the spinning form of its GPU fence
/// wait (title+0x4fb0c22): `word` the fence's value, `wanted` the value
/// waited for, `context` and `test` the wait's (`r14`, `r12`). Must not
/// unwind.
pub extern "system" fn title_wait_spin(word: *const u64, wanted: u64, context: usize, test: usize) {
    // (Timed as a GPU fence wait for the F2 recording, `crate::titlewaits`;
    // 2026-12-14.)
    crate::titlewaits::timed(crate::titlewaits::Kind::Fence, word as usize, || wait(word, wanted, context, test, 0));
}

/// In place of the title's `Sleep(1)` in the other form (title+0x4fb0d8e).
pub extern "system" fn title_wait_poll(word: *const u64, wanted: u64, context: usize, test: usize) {
    crate::titlewaits::timed(crate::titlewaits::Kind::Fence, word as usize, || wait(word, wanted, context, test, 1));
}

/// Waits a little for the fence's `word` to move towards `wanted`, and
/// returns; the title looks again. As the title's `Sleep(title_ms)` where it
/// is off, or the wait is not the throttle's kind (a context, a test of its
/// own).
fn wait(word: *const u64, wanted: u64, context: usize, test: usize, title_ms: u32) {
    if !on() || context != 0 || word.is_null() || !word.cast::<AtomicU64>().is_aligned() || !title_test(test) {
        COUNTS[AS_TITLE].fetch_add(1, Ordering::Relaxed);
        // SAFETY: plain sleep.
        unsafe { Sleep(title_ms) };
        return;
    }
    PLACED.store(true, Ordering::Relaxed);
    COUNTS[CALLS].fetch_add(1, Ordering::Relaxed);
    // SAFETY: the title's fence word: our `Fence.value`, an aligned atomic
    // (checked) that lives while the title waits on it.
    let atomic = unsafe { &*word.cast::<AtomicU64>() };
    let seen = atomic.load(Ordering::Acquire);
    if reached(seen, wanted) {
        COUNTS[QUICK].fetch_add(1, Ordering::Relaxed);
        line_due();
        return;
    }
    let began = Instant::now();
    let spin = spin();
    if !spin.is_zero() {
        loop {
            for _ in 0..32 {
                std::hint::spin_loop();
            }
            if atomic.load(Ordering::Acquire) != seen {
                COUNTS[SPUN].fetch_add(1, Ordering::Relaxed);
                line_due();
                return;
            }
            if began.elapsed() >= spin {
                break;
            }
        }
    }
    let asleep = Instant::now();
    // (A locked add: the store a waker made before it looked at `ASLEEP`
    // is seen by the compare in `WaitOnAddress`, else the waker sees this.)
    ASLEEP.fetch_add(1, Ordering::SeqCst);
    // SAFETY: the word as above, and the value it was seen at.
    let woke = unsafe { WaitOnAddress(word.cast(), (&raw const seen).cast(), 8, sleep_most_ms()) } != 0;
    ASLEEP.fetch_sub(1, Ordering::SeqCst);
    COUNTS[ASLEEP_US].fetch_add(asleep.elapsed().as_micros() as u64, Ordering::Relaxed);
    let outcome = if woke {
        WOKE
    } else if atomic.load(Ordering::Acquire) != seen {
        MISSED
    } else {
        TIMED_OUT
    };
    COUNTS[outcome].fetch_add(1, Ordering::Relaxed);
    line_due();
}

/// A fence's `word` was stored (`crate::fence::set`, a list's bottom-of-pipe
/// write): those asleep on it wake. A load when the calls are not placed; a
/// barrier and a load while nobody sleeps.
pub(crate) fn wake(word: *const u64) {
    if !PLACED.load(Ordering::Relaxed) {
        return;
    }
    // The store before this is seen before `ASLEEP` is looked at.
    std::sync::atomic::fence(Ordering::SeqCst);
    if ASLEEP.load(Ordering::SeqCst) == 0 {
        return;
    }
    // SAFETY: any address may be woken; nothing is read there.
    unsafe { WakeByAddressAll(word.cast()) };
    COUNTS[WAKES].fetch_add(1, Ordering::Relaxed);
}

/// The counts since the last line, by these indices.
const CALLS: usize = 0;
const QUICK: usize = 1;
const SPUN: usize = 2;
const WOKE: usize = 3;
const TIMED_OUT: usize = 4;
const MISSED: usize = 5;
const WAKES: usize = 6;
const ASLEEP_US: usize = 7;
const AS_TITLE: usize = 8;
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// A line every 5 s, by the thread that finds it due.
fn line_due() {
    static LAST_MS: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms().max(1);
    let last = LAST_MS.load(Ordering::Relaxed);
    if last == 0 {
        let _ = LAST_MS.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
        return;
    }
    if now < last + 5000 || LAST_MS.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let [calls, quick, spun, woke, timed_out, missed, wakes, asleep_us, as_title] =
        std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    tracing::info!(
        calls,
        quick,
        spun,
        slept = woke + timed_out + missed,
        woke,
        timed_out,
        missed,
        wakes,
        asleep_ms = format_args!("{:.1}", asleep_us as f64 / 1e3),
        as_title,
        spin_us = spin().as_micros() as u64,
        sleep_most_ms = sleep_most_ms(),
        "fence wait (MUD_FENCE_WAIT): in 5 s, the title's sleeps at its GPU fence wait: found the value reached, ended in the spin, slept (woken, timed out, timed out with the value moved: a store that woke nobody); the stores' wakes, the time asleep, the calls that slept as the title's"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_title_s_test_of_a_sync_point() {
        assert!(reached(5, 5));
        assert!(reached(6, 5));
        assert!(!reached(4, 5));
        // 56 bits: the queue's byte above them does not count, and values
        // wrap.
        assert!(reached(0x00ff_ffff_ffff_ffff + 1, 0x00ff_ffff_ffff_fff0));
        assert!(!reached(0x00ff_ffff_ffff_fff0, 0x0100_0000_0000_0000));
        assert!(reached(u64::MAX, 7), "a lost device");
    }

    #[test]
    fn the_switches_read_their_numbers() {
        assert_eq!(parse_spin(None), 20);
        assert_eq!(parse_spin(Some(" 0 ")), 0);
        assert_eq!(parse_spin(Some("1000")), 1000);
        assert_eq!(parse_spin(Some("1001")), 20);
        assert_eq!(parse_spin(Some("short")), 20);
        assert_eq!(parse_sleep_ms(None), 25);
        assert_eq!(parse_sleep_ms(Some(" 1 ")), 1);
        assert_eq!(parse_sleep_ms(Some("0")), 25);
        assert_eq!(parse_sleep_ms(Some("1001")), 25);
    }

    #[test]
    fn only_the_title_s_own_test_is_taken_for_ours() {
        assert!(title_test(TITLE_TEST.as_ptr() as usize));
        // (Kept: the second time by its address.)
        assert!(title_test(TITLE_TEST.as_ptr() as usize));
        let mut other = TITLE_TEST;
        other[10] = 0xc1;
        assert!(!title_test(other.as_ptr() as usize));
        assert!(!title_test(0));
    }

    /// The title's loop (look, then our call) on one thread against a fake
    /// fence that another thread stores and wakes: it sleeps, it is woken,
    /// and it ends once the value is reached.
    #[test]
    fn a_wait_sleeps_and_a_store_wakes_it() {
        let fence = Arc::new(AtomicU64::new(1));
        let word = fence.as_ptr().cast_const();
        PLACED.store(true, Ordering::Relaxed);
        let signaller = {
            let fence = fence.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                fence.store(3, Ordering::Release);
                wake(fence.as_ptr());
            })
        };
        let began = Instant::now();
        let mut calls = 0;
        // As the title: until reached, its sleep (ours, on).
        while !reached(fence.load(Ordering::Acquire), 3) {
            sleep_on(word, 3);
            calls += 1;
            assert!(began.elapsed() < Duration::from_secs(5), "never woken");
        }
        signaller.join().unwrap();
        assert!(began.elapsed() >= Duration::from_millis(25));
        // A few sleeps of up to 25 ms, not a spin of thousands.
        assert!(calls < 200, "{calls} calls");
        // At once once reached.
        let began = Instant::now();
        sleep_on(word, 2);
        assert!(began.elapsed() < Duration::from_millis(500));
    }

    /// A store that wakes the sleeper on another thread.
    #[test]
    fn a_sleeper_is_woken_by_the_store() {
        let fence = Arc::new(AtomicU64::new(0));
        let calls = Arc::new(AtomicU32::new(0));
        PLACED.store(true, Ordering::Relaxed);
        let sleeper = {
            let (fence, calls) = (fence.clone(), calls.clone());
            std::thread::spawn(move || {
                let word = fence.as_ptr().cast_const();
                while !reached(fence.load(Ordering::Acquire), 1) {
                    calls.fetch_add(1, Ordering::SeqCst);
                    sleep_on(word, 1);
                }
            })
        };
        // Until it has gone to sleep at least once, then the store: its
        // wait ends and it sees the value.
        let began = Instant::now();
        while calls.load(Ordering::SeqCst) == 0 {
            assert!(began.elapsed() < Duration::from_secs(5), "the sleeper never began");
            std::hint::spin_loop();
        }
        fence.store(1, Ordering::Release);
        wake(fence.as_ptr());
        sleeper.join().unwrap();
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    /// A store that never comes: each call returns after its longest sleep
    /// (the title runs its stall timer between them).
    #[test]
    fn a_wait_without_a_store_times_out() {
        let fence = AtomicU64::new(0);
        let word = fence.as_ptr().cast_const();
        for _ in 0..3 {
            let began = Instant::now();
            sleep_on(word, 9);
            assert!(began.elapsed() < Duration::from_millis(1000), "{:?}", began.elapsed());
        }
    }

    #[test]
    fn a_wake_with_nobody_asleep_does_nothing() {
        let fence = AtomicU64::new(0);
        PLACED.store(true, Ordering::Relaxed);
        wake(fence.as_ptr());
    }

    /// The spinning form's call as if the switch were on (it is off in
    /// tests), with the title's own test and no context.
    fn sleep_on(word: *const u64, wanted: u64) {
        FORCE_ON.with(|f| f.set(true));
        title_wait_spin(word, wanted, 0, TITLE_TEST.as_ptr() as usize);
        FORCE_ON.with(|f| f.set(false));
    }

    #[test]
    fn off_it_sleeps_as_the_title() {
        if std::env::var_os("MUD_FENCE_WAIT").is_none() && std::env::var_os("MUD_AB").is_none() {
            assert!(!asked() && !on());
            // `Sleep(0)`, as the title's.
            let fence = AtomicU64::new(0);
            let began = Instant::now();
            title_wait_spin(fence.as_ptr(), 9, 0, TITLE_TEST.as_ptr() as usize);
            assert!(began.elapsed() < Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the calls as if the switch were on.
    static FORCE_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
