//! The title's job workers sleep and wake by the layer on build 1.0.2.1 (`CMAC_JOB_FUTEX`; on
//! unless `0`, `off`, `false` or `no`).
//!
//! The title keeps its job workers in four pools. A worker that finds no job clears its awake word
//! and waits on an event with no time limit (+0x221c3b9); whoever queues a job calls the wake
//! (+0x4da4240), which counts the awake words with plain reads and, for each sleeper it still
//! wants, stores the word and sets the event: two kernel calls a wake, and two wakers may spend
//! their wakes on one sleeper. Here:
//!
//! - the wake is ours: it claims a sleeper by compare-and-swap, so each wake goes to another
//!   worker, and signals only a worker that really waits (`policy::wake_exact_with_stats`);
//! - the sleep is ours: the worker first looks at its awake word a few times (128 while the frame
//!   is updated, none while it is rendered: `policy::sysdep_spin_iters`), then waits on an event of
//!   ours (`events`), after one more look at the pool it is linked to, which the title does not
//!   take (its last look at +0x221c3a0 is at its own pool only);
//! - EVERY sleep ends by itself, and the title's loop then goes on as after any wake: it looks at
//!   both pools again before it sleeps again. In each pool the sleeper that a wake would claim last
//!   keeps watch and looks again after 1 ms ([`WATCH_MS`]); the others rest up to 16 ms
//!   ([`SYSDEP_WAIT_TIMEOUT_MS`]). So a wake that did not come costs about a millisecond, 16 at the
//!   most, and never a hang ([`sleep_limit_ms`]). The time limits are counted; the ones that found
//!   a job waiting with no worker awake that takes from its pool (which the title's own wake never
//!   leaves so) are counted apart and warned of once.
//!
//! The two places are compared with the build's bytes before anything is written (the whole wake
//! function, its caller, and the worker loop's way to its sleep): one byte that differs leaves the
//! title untouched, and the log says which place. With `CMAC_JOB_FUTEX=0` nothing of the title is
//! read, written or made. Until both places are in, our wake hands every call to the title's code;
//! if the second cannot be written, the first is taken out again.
//!
//! Order: after `cmac_hle::joinwake::install`, which compares the wake's bytes as the title has
//! them and calls the wake by its address (its wakes then go through ours, as in the source).
//!
//! What the title's shutdown does (+0x221c3f0: it clears the pool's running word and sets every
//! worker's own event, not through the wake) our sleep does not hear: a worker leaves at its next
//! time limit, so leaving the game takes up to 16 ms longer for each pool.
//!
//! Credits. On, as there; the defaults are one constant each (`policy` says which two differ). Ours:
//! the watch of 1 ms and the limit of 16 (the source: 50 for everyone); nothing at all is installed
//! when the switch is off (the source installs hooks that pass through); the comparison of the whole of
//! both places before the first write and the taking out of the first when the second fails; a worker
//! that leaves its sleep by the time limit sets its awake word, as a worker the title wakes has it (the
//! source leaves it 0, and the next wake then counts a busy worker as a sleeper); the counts of time
//! limits and the warning. Not taken: its trace of wakes (`tupdate_trace`, a measuring tool). What it
//! is worth in frame time or processor use was not measured here. Ported 2026-12-22.

mod events;
pub(crate) mod phases;
mod policy;
pub(crate) mod standby;

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use cmac_hle::modules::placement::raise;
use windows_sys::Win32::System::Threading::WaitOnAddress;

use events::{Park, WaitMode};

const JOB_FUTEX_OPT: &str = "CMAC_JOB_FUTEX";
/// The default of the whole, ONE constant: on, as the source ships it (`hooks.rs:1691`).
const JOB_FUTEX_DEFAULT: bool = true;

/// The longest a job worker sleeps before the title's loop looks at its queues again, in ms (the
/// source: 50).
const SYSDEP_WAIT_TIMEOUT_MS: u32 = 16;
/// Ours. The same for the one sleeper of a pool that keeps watch ([`sleep_limit_ms`]).
const WATCH_MS: u32 = 1;
/// The watch in use: [`WATCH_MS`], unless `CMAC_AMD_JOB_WATCH_MS` asks another on an AMD card
/// (sc-everything-04, `cmac_gpu::amd_speed::registry::job_watch_ms`), set once at [`install_with`]
/// before the first write. Unset, or on another card, it stays [`WATCH_MS`].
static WATCH: AtomicU32 = AtomicU32::new(WATCH_MS);

/// Ours. How long the worker of `slot`, about to sleep, may sleep: [`WATCH`] when no worker with
/// a higher slot sleeps, else [`SYSDEP_WAIT_TIMEOUT_MS`]. Every wake claims the sleepers from the
/// first slot on, so the highest sleeper is the last to be called away: while anyone of a pool
/// sleeps one of them looks at the queues every millisecond, and the rest are left in peace. Two
/// that go to sleep together may both keep watch, or a watcher may take a job itself; the first
/// ends a millisecond later, the second with the next worker's sleep or the longer limit.
///
/// # Safety
/// As [`worker_sleep`].
unsafe fn sleep_limit_ms(slot: usize) -> u32 {
    // SAFETY: as this function's contract.
    if unsafe { policy::keeps_watch(slot) } { WATCH.load(Ordering::Relaxed) } else { SYSDEP_WAIT_TIMEOUT_MS }
}

/// The places of build 1.0.2.1 (offsets in its image) and the bytes the build has there.
#[derive(Debug, Clone, Copy)]
struct Sites {
    /// The wake `(pool, ask)`: the whole function. Its first [`WAKE_ENTRY`] bytes are displaced.
    wake: usize,
    wake_bytes: &'static [u8],
    /// The wake's only caller `(pool, count)`, which works out how many workers to ask for.
    signal: usize,
    signal_bytes: &'static [u8],
    /// The worker loop from its look at the linked pool to its end; the sleep is [`WAIT_AT`] in.
    sleep_path: usize,
    sleep_bytes: &'static [u8],
}

/// push r14, rsi, rdi, rbp, rbx; sub rsp, 20h; mov esi, [rcx+14h]; test rsi, rsi: whole
/// instructions, none a branch or a branch's target (the first branch follows them).
const WAKE_ENTRY: usize = 16;
/// `mov rcx, [rsi+18h]; call WaitForSingleObject's thunk (edx = INFINITE)` at +0x221c3b9: the first
/// of the two is a branch's target (from +0x221c3a8), the second is not.
const WAIT_AT: usize = 0x38;
const WAIT_LEN: usize = 9;

const SITES: Sites = Sites {
    wake: 0x4DA_4240,
    wake_bytes: &[
        0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x20, 0x8b, 0x71, 0x14, 0x48, 0x85, 0xf6, //
        0x74, 0x79, 0x48, 0x8b, 0x01, 0x39, 0xf2, 0x49, 0x89, 0xf0, 0x0f, 0x4d, 0xd6, 0x49, 0xc1, 0xe0, //
        0x06, 0x45, 0x31, 0xc9, 0x66, 0x66, 0x66, 0x2e, 0x0f, 0x1f, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, //
        0x46, 0x8b, 0x54, 0x08, 0x10, 0x49, 0x83, 0xc1, 0x40, 0x44, 0x29, 0xd2, 0x4d, 0x39, 0xc8, 0x75, //
        0xef, 0x85, 0xd2, 0x7e, 0x46, 0xbf, 0x01, 0x00, 0x00, 0x00, 0xbb, 0x10, 0x00, 0x00, 0x00, 0x48, //
        0x8b, 0x01, 0x44, 0x8b, 0x04, 0x18, 0x45, 0x85, 0xc0, 0x75, 0x20, 0xc7, 0x04, 0x18, 0x01, 0x00, //
        0x00, 0x00, 0xff, 0xca, 0x49, 0x89, 0xce, 0x48, 0x8b, 0x44, 0x18, 0x08, 0x89, 0xd5, 0x48, 0x89, //
        0xc1, 0xe8, 0x7a, 0x16, 0x26, 0xfb, 0x4c, 0x89, 0xf1, 0x89, 0xea, 0x48, 0x39, 0xf7, 0x73, 0x0b, //
        0x48, 0xff, 0xc7, 0x48, 0x83, 0xc3, 0x40, 0x85, 0xd2, 0x7f, 0xc4, 0x48, 0x83, 0xc4, 0x20, 0x5b, //
        0x5d, 0x5f, 0x5e, 0x41, 0x5e, 0xc3,
    ],
    signal: 0x4DA_4200,
    signal_bytes: &[
        0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd6, 0x48, 0x89, 0xcf, 0x83, 0xc6, 0x0f, 0xc1, 0xee, //
        0x04, 0x89, 0xf2, 0xe8, 0x28, 0x00, 0x00, 0x00, 0x2b, 0x77, 0x14, 0x85, 0xf6, 0x7e, 0x09, 0x48, //
        0x8b, 0x4f, 0x28, 0x48, 0x85, 0xc9, 0x75, 0x07, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xc3, 0x89, //
        0xf2, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xe9, 0x04, 0x00, 0x00, 0x00,
    ],
    sleep_path: 0x221_C381,
    sleep_bytes: &[
        0x48, 0x8b, 0x4f, 0x30, 0x48, 0x85, 0xc9, 0x74, 0x0e, 0xe8, 0x61, 0x16, 0xb8, 0x02, 0x48, 0x85, //
        0xc0, 0x0f, 0x85, 0xd2, 0xfe, 0xff, 0xff, 0x31, 0xc0, 0x87, 0x46, 0x10, 0x48, 0x89, 0xf9, 0xe8, //
        0x4b, 0x16, 0xb8, 0x02, 0x48, 0x85, 0xc0, 0x74, 0x0f, 0x48, 0x89, 0xc3, 0xc7, 0x46, 0x10, 0x01, //
        0x00, 0x00, 0x00, 0xe9, 0x9b, 0xfe, 0xff, 0xff, 0x48, 0x8b, 0x4e, 0x18, 0xe8, 0x0e, 0xc1, 0xf5, //
        0xfd, 0x8b, 0x47, 0x20, 0xbb, 0x00, 0x00, 0x00, 0x00, 0x85, 0xc0, 0x0f, 0x85, 0x82, 0xfe, 0xff, //
        0xff, 0x48, 0x81, 0xc4, 0x38, 0x01, 0x00, 0x00, 0x5b, 0x5d, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, //
        0x41, 0x5e, 0x41, 0x5f, 0xe9, 0x96, 0xed, 0xff, 0xff,
    ],
};

impl Sites {
    /// What is compared before anything is written: name, offset, bytes.
    fn compared(&self) -> [(&'static str, usize, &'static [u8]); 3] {
        [
            ("the wake", self.wake, self.wake_bytes),
            ("the wake's caller", self.signal, self.signal_bytes),
            ("the worker's sleep", self.sleep_path, self.sleep_bytes),
        ]
    }

    /// The bytes that are written over: offset and length (the wake's entry, the sleep's two
    /// instructions).
    #[cfg(test)]
    fn written(&self) -> [(usize, usize); 2] {
        [(self.wake, WAKE_ENTRY), (self.sleep_path + WAIT_AT, WAIT_LEN)]
    }
}

/// The wake as the title has it, callable (the detour's copy of its entry).
static ORIG_SYSDEP_WAKE: AtomicUsize = AtomicUsize::new(0);
/// Both places are in: our wake does the waking. Until then it hands every call to the title's.
static SYSDEP_FUTEX_READY: AtomicBool = AtomicBool::new(false);
/// One install a process.
static CLAIMED: AtomicBool = AtomicBool::new(false);

/// Sleeps that ended by the time limit with nobody having claimed the worker (an idle worker's all
/// do), and those of them that found a job waiting which no awake worker takes.
static TIME_LIMITS: AtomicU64 = AtomicU64::new(0);
static STRANDED: AtomicU64 = AtomicU64::new(0);
/// Pauses between the two looks that call a job stranded: a wake on its way (the job is queued just
/// before it) has reached its worker by then, unless the waking thread was put aside.
const STRANDED_PAUSES: u32 = 256;

fn parse_job_futex(raw: Option<&str>) -> bool {
    match raw.map(|value| value.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "false" | "off" | "no") => false,
        Some("1" | "true" | "on" | "yes") => true,
        _ => JOB_FUTEX_DEFAULT,
    }
}

fn job_futex_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| parse_job_futex(std::env::var(JOB_FUTEX_OPT).ok().as_deref()))
}

struct WakeCounters {
    published: AtomicU64,
    extras: AtomicU64,
    failed: AtomicU64,
    signals: AtomicU64,
}

fn note_wake_counts(stats: policy::WakeStats, signals: u64) {
    static COUNTERS: WakeCounters = WakeCounters {
        published: AtomicU64::new(0),
        extras: AtomicU64::new(0),
        failed: AtomicU64::new(0),
        signals: AtomicU64::new(0),
    };
    use Ordering::Relaxed;
    let c = &COUNTERS;
    if stats.published != 0 {
        c.published.fetch_add(stats.published as u64, Relaxed);
    }
    if stats.extra != 0 {
        c.extras.fetch_add(stats.extra.into(), Relaxed);
    }
    if stats.failed != 0 {
        c.failed.fetch_add(stats.failed.into(), Relaxed);
    }
    if signals != 0 {
        let total = c.signals.fetch_add(signals, Relaxed) + signals;
        // At every doubling (the source: every 4096, which would be a line a second in play).
        if total >= 4096 && (total - signals).checked_ilog2() != total.checked_ilog2() {
            tracing::info!(
                signals = total,
                published = c.published.load(Relaxed),
                extras = c.extras.load(Relaxed),
                failed_cas = c.failed.load(Relaxed),
                "job workers: exact wakes on pool 0 (CMAC_SYSDEP_QUEUE_WAKE)"
            );
        }
    }
}

/// In place of the title's wake `(pool, ask)` at +0x4da4240.
extern "system" fn sysdep_wake_workers(pool: usize, count: i32) {
    if !SYSDEP_FUTEX_READY.load(Ordering::Acquire) || pool == 0 {
        // SAFETY: the address the detour stored before its jump was written: the title's own
        // function, same arguments.
        let orig: extern "system" fn(usize, i32) =
            unsafe { std::mem::transmute(ORIG_SYSDEP_WAKE.load(Ordering::Acquire)) };
        orig(pool, count);
        return;
    }
    // SAFETY: `pool` is one of the title's job pools, as its own wake reads it.
    unsafe { wake_workers(pool, count) };
}

/// Wake only slots successfully claimed with the remaining wake budget.
///
/// # Safety
/// `pool` has the title's pool layout: `+0x00` its slots (0x40 bytes each, the awake word at
/// `+0x10`), `+0x10` its index, `+0x14` how many slots.
unsafe fn wake_workers(pool: usize, count: i32) {
    // SAFETY: as this function's contract.
    unsafe { wake_workers_first(pool, count, standby::ready()) }
}

/// [`wake_workers`], in the first pool those of the slots `ready` before the others ([`standby`]).
///
/// # Safety
/// As [`wake_workers`].
unsafe fn wake_workers_first(pool: usize, count: i32, ready: u64) {
    // SAFETY: as this function's contract.
    unsafe {
        let n = ((pool + 0x14) as *const u32).read() as usize;
        if n == 0 {
            return;
        }
        let slots = (pool as *const usize).read();
        if slots == 0 {
            return;
        }
        let slot = |i: usize| slots + i * 0x40;
        let word = |i| &*((slot(i) + 0x10) as *const AtomicU32);
        if policy::exact_wake_enabled() && n <= 64 {
            use policy::QueueWake;
            let queue_wake = policy::queue_wake();
            let first = standby::first_pool(pool);
            let main = queue_wake != QueueWake::Off && first;
            let mut signals = 0;
            // (`CMAC_JOB_STANDBY`: the same rule over the same slots, gone through in another order.)
            let order = (first && ready != 0).then(|| standby::order(ready, n));
            let at = |i: usize| order.as_ref().map_or(i, |order| usize::from(order[i]));
            let word = |i| word(at(i));
            if let Some(stats) = policy::wake_exact_with_stats(
                n,
                count,
                if main { queue_wake } else { QueueWake::Off },
                false,
                word,
                |i| signals += u64::from(events::notify_claim(slot(at(i)), word(i))),
                |limit| policy::published_prefix(pool, limit),
            ) {
                if main && stats.sleepers > 0 {
                    note_wake_counts(stats, signals);
                }
                return;
            }
        }
        fallback_wake(n, count, events::active(), word, |i| {
            events::notify_claim(slot(i), word(i));
        });
    }
}

fn fallback_wake<'a>(
    n: usize,
    ask: i32,
    event: bool,
    word: impl Fn(usize) -> &'a AtomicU32,
    mut notify: impl FnMut(usize),
) {
    let mut need = i64::from(ask).min(n as i64);
    std::sync::atomic::fence(Ordering::SeqCst);
    for i in 0..n {
        need -= i64::from(word(i).load(if event { Ordering::SeqCst } else { Ordering::Acquire }));
    }
    for i in 0..n {
        if need <= 0 {
            break;
        }
        let a = word(i);
        if a.load(if event { Ordering::SeqCst } else { Ordering::Relaxed }) == 0
            && a.compare_exchange(0, 1, Ordering::SeqCst, Ordering::Relaxed).is_ok()
        {
            notify(i);
            need -= 1;
        }
    }
}

/// In place of the title's `mov rcx, [rsi+18h]; call WaitForSingleObject(event, INFINITE)` at
/// +0x221c3b9: the sleep, and what a sleep that nobody ended has to do before the title's loop
/// goes on.
extern "system" fn sysdep_worker_wait(slot: usize) {
    // SAFETY: the slot the title's worker loop holds in rsi there.
    unsafe {
        if raise::on() {
            make_known(slot);
        }
        if matches!(worker_sleep(slot), Park::TimeLimit | Park::Failed) {
            time_limit(slot);
        }
    }
}

/// `CMAC_JOB_RAISE`: this thread, the worker of `slot`, is told of once if it is one of the first pool's.
///
/// # Safety
/// As [`worker_sleep`].
unsafe fn make_known(slot: usize) {
    thread_local! {
        static KNOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if KNOWN.try_with(std::cell::Cell::get).unwrap_or(true) {
        return;
    }
    // SAFETY: as this function's contract.
    if let Some((first, at)) = unsafe { standby::place(slot) } {
        let _ = KNOWN.try_with(|known| known.set(true));
        if first {
            raise::worker(at);
        }
    }
}

/// The sleep as the source has it (`sysdep_worker_wait`): a spin that goes by the frame's phase,
/// then the event of ours, or the address where there is none for this slot.
///
/// # Safety
/// `slot` is a slot of one of the title's pools, or a stand-in with its layout.
unsafe fn worker_sleep(slot: usize) -> Park {
    // SAFETY: as this function's contract.
    unsafe {
        let awake = &*((slot + 0x10) as *const AtomicU32);
        if standby::wanted() {
            // (The look at the linked pool that every way to sleep takes, ahead of the longer stay.)
            if policy::linked_recheck_enabled() && policy::linked_job_waiting(slot) {
                awake.store(1, Ordering::SeqCst);
                policy::note_linked_recheck_hit();
                return Park::Linked;
            }
            if standby::claimed(slot, awake) {
                return Park::Claimed;
            }
        }
        if events::mode() == WaitMode::Hybrid {
            if let Some(end) = events::park_if_registered(slot, awake) {
                return end;
            }
        } else {
            for _ in 0..policy::sysdep_spin_iters() {
                if awake.load(Ordering::Acquire) != 0 {
                    return Park::Claimed;
                }
                std::hint::spin_loop();
            }
            if let Some(end) = events::park_if_registered(slot, awake) {
                return end;
            }
        }
        if policy::linked_recheck_enabled() && policy::linked_job_waiting(slot) {
            awake.store(1, Ordering::SeqCst);
            policy::note_linked_recheck_hit();
            return Park::Linked;
        }
        let zero: u32 = 0;
        let _ = WaitOnAddress(awake.as_ptr().cast(), (&raw const zero).cast(), 4, sleep_limit_ms(slot));
        // Ours: how it ended. Anything but a claim (the time limit, or a wake the address gave for
        // no reason) leaves the awake word 0.
        if awake.load(Ordering::SeqCst) != 0 { Park::Claimed } else { Park::TimeLimit }
    }
}

/// Ours. A sleep ended and nobody had claimed the worker: counted, and the worker goes back into
/// the title's loop as a worker the title's wake has woken does, with its awake word set (so the
/// next wake counts it as awake while it takes jobs; the loop clears the word again before its
/// next sleep, at +0x221c39a, and looks at its pool once more after that).
///
/// # Safety
/// As [`worker_sleep`].
unsafe fn time_limit(slot: usize) {
    let limits = TIME_LIMITS.fetch_add(1, Ordering::Relaxed) + 1;
    // SAFETY: as this function's contract.
    let (awake, stranded) = unsafe {
        let stranded = policy::stranded_job(slot) && {
            (0..STRANDED_PAUSES).for_each(|_| std::hint::spin_loop());
            policy::stranded_job(slot)
        };
        (&*((slot + 0x10) as *const AtomicU32), stranded)
    };
    if awake.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        // Claimed just now: a wake like any other.
        return;
    }
    if stranded {
        let stranded = STRANDED.fetch_add(1, Ordering::Relaxed) + 1;
        if stranded == 1 {
            tracing::warn!(
                "job workers: a worker's sleep ended by its time limit and found a job waiting that no awake worker \
                 takes: a wake did not come (one such can be a wake still on its way). The game went on. Said \
                 once; the count follows in this log. {JOB_FUTEX_OPT}=0 gives the title's own sleep and wake"
            );
        } else if stranded.is_power_of_two() {
            tracing::info!(stranded, time_limits = limits, "job workers: time limits that found a job nobody was awake for");
        }
    }
    if limits >= 1024 && limits.is_power_of_two() {
        tracing::info!(
            time_limits = limits,
            stranded = STRANDED.load(Ordering::Relaxed),
            limit_ms = SYSDEP_WAIT_TIMEOUT_MS,
            watch_ms = WATCH.load(Ordering::Relaxed),
            "job workers: sleeps ended by the time limit so far (an idle worker's do), and those that found a job \
             nobody was awake for"
        );
    }
}

/// What [`install`] did.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Switched off: nothing read, written or made.
    Off,
    /// Not build 1.0.2.1: nothing read, written or made.
    OtherBuild,
    /// The bytes at a place (its name and offset) are not the build's: nothing written or made.
    OtherCode(&'static str, usize),
    /// Asked for twice.
    Twice,
    /// A place could not be written (which, and why); the title's code is as it was unless the
    /// text says otherwise.
    NotPlaced(&'static str, String),
    Installed,
}

/// The first place whose bytes are not the build's, if any. Reads only.
///
/// # Safety
/// `base` is a mapped image at least as long as the places of `sites` reach.
unsafe fn verify(base: usize, sites: &Sites) -> Result<(), (&'static str, usize)> {
    for (what, rva, bytes) in sites.compared() {
        // SAFETY: mapped, by contract.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } != bytes {
            return Err((what, rva));
        }
    }
    Ok(())
}

/// Writes the two places: the wake's entry first (`wake` must hand its calls to `original` until
/// the caller says both are in), the sleep second. If the sleep cannot be written, the wake's
/// entry is put back.
///
/// # Safety
/// The places of `sites` are mapped at `base` with the bytes [`verify`] compared, no thread runs
/// them, and `wake` and `wait` have the signatures of [`sysdep_wake_workers`] and
/// [`sysdep_worker_wait`].
unsafe fn place(
    base: usize,
    sites: &Sites,
    wake: usize,
    wait: usize,
    original: &AtomicUsize,
) -> Result<(), (&'static str, String)> {
    let wake_at = base + sites.wake;
    let entry = &sites.wake_bytes[..WAKE_ENTRY];
    // SAFETY: as this function's contract; the entry holds no relative operand.
    unsafe { cmac_loader::detour(wake_at, entry, &[], wake, original) }.map_err(|e| ("the wake", e.to_string()))?;
    // mov rcx, rsi; jmp [rip+0]; <our wait>. It returns to the no-ops after the call, where the
    // title reads the pool's running word as after its own wait.
    let mut stub = vec![0x48, 0x89, 0xF1, 0xFF, 0x25, 0, 0, 0, 0];
    stub.extend((wait as u64).to_le_bytes());
    let wait_at = base + sites.sleep_path + WAIT_AT;
    let old = &sites.sleep_bytes[WAIT_AT..WAIT_AT + WAIT_LEN];
    // SAFETY: as this function's contract; the stub keeps every register the loop still needs
    // (it reads rsi and writes rcx, as the two instructions it stands for).
    if let Err(e) = unsafe { cmac_loader::call_stub(wait_at, old, &stub) } {
        let mut ours = [0u8; WAKE_ENTRY];
        // SAFETY: the entry the detour has just written; no thread runs it yet.
        let back = unsafe {
            std::ptr::copy_nonoverlapping(wake_at as *const u8, ours.as_mut_ptr(), WAKE_ENTRY);
            cmac_loader::patch(wake_at, &ours, entry)
        };
        let state = match back {
            Ok(()) => "the wake's entry was put back".to_owned(),
            Err(back) => format!("the wake's entry keeps a jump to code of ours that calls the title's ({back})"),
        };
        return Err(("the worker's sleep", format!("{e}; {state}")));
    }
    Ok(())
}

/// [`verify`], then [`place`]: nothing is written unless every place has the build's bytes.
///
/// # Safety
/// As [`verify`] and [`place`].
#[cfg(test)]
unsafe fn install_sites(
    base: usize,
    sites: &Sites,
    wake: usize,
    wait: usize,
    original: &AtomicUsize,
) -> Result<(), Outcome> {
    // SAFETY: as this function's contract.
    unsafe {
        verify(base, sites).map_err(|(what, rva)| Outcome::OtherCode(what, rva))?;
        place(base, sites, wake, wait, original).map_err(|(what, why)| Outcome::NotPlaced(what, why))
    }
}

/// # Safety
/// With `on` and `known`: `base` is the title's image, mapped, and no title code runs yet.
unsafe fn install_with(on: bool, known: bool, base: usize, sites: &Sites) -> Outcome {
    if !on {
        return Outcome::Off;
    }
    if !known {
        return Outcome::OtherBuild;
    }
    // SAFETY: as this function's contract.
    if let Err((what, rva)) = unsafe { verify(base, sites) } {
        return Outcome::OtherCode(what, rva);
    }
    if CLAIMED.swap(true, Ordering::AcqRel) {
        return Outcome::Twice;
    }
    // Before the first write: the switches, the count of the render half, the events.
    policy::start();
    WATCH.store(cmac_gpu::amd_speed::registry::job_watch_ms(WATCH_MS), Ordering::Relaxed);
    events::init(true);
    let (wake, wait) = (sysdep_wake_workers as *const () as usize, sysdep_worker_wait as *const () as usize);
    // SAFETY: as this function's contract; the bytes were compared just now.
    match unsafe { place(base, sites, wake, wait, &ORIG_SYSDEP_WAKE) } {
        Ok(()) => {
            SYSDEP_FUTEX_READY.store(true, Ordering::Release);
            Outcome::Installed
        }
        Err((what, why)) => Outcome::NotPlaced(what, why),
    }
}

/// Puts the job workers' sleep and wake in, unless `CMAC_JOB_FUTEX=0`. Call before the title
/// runs, and AFTER `cmac_hle::joinwake::install` (it compares the wake's bytes as the title has
/// them).
pub fn install(blake3_hex: &str, base: usize) {
    let known = blake3_hex == crate::title_opt::TITLE_IMAGE_BLAKE3;
    // SAFETY: the caller's image, before the title runs.
    let outcome = unsafe { install_with(job_futex_enabled(), known, base, &SITES) };
    raise::start(outcome == Outcome::Installed);
    match outcome {
        Outcome::Off => {
            tracing::info!("hook: the job workers' sleep and wake left as the title has them ({JOB_FUTEX_OPT}=0)");
        }
        Outcome::OtherBuild => tracing::warn!(
            "hook: none for this build ({JOB_FUTEX_OPT}): the job workers sleep and wake as the title has them"
        ),
        Outcome::OtherCode(what, rva) => tracing::warn!(
            "hook: {JOB_FUTEX_OPT}: the code of {what} at title+{rva:#x} is not the build's (another hook, or \
             another build): nothing was written, the job workers sleep and wake as the title has them"
        ),
        Outcome::Twice => tracing::warn!("hook: {JOB_FUTEX_OPT} asked for twice"),
        Outcome::NotPlaced(what, why) => tracing::warn!(
            "hook: {JOB_FUTEX_OPT}: {what} not placed: {why}; the job workers sleep and wake as the title has them"
        ),
        Outcome::Installed => tracing::info!(
            mode = ?events::mode(),
            watch_ms = WATCH.load(Ordering::Relaxed),
            limit_ms = SYSDEP_WAIT_TIMEOUT_MS,
            "hook: {JOB_FUTEX_OPT} active: the job workers' wake (title+{:#x}) and sleep (title+{:#x}) are the \
             layer's; every sleep ends by itself, the watching worker's after watch_ms",
            SITES.wake,
            SITES.sleep_path + WAIT_AT
        ),
    }
}

#[cfg(test)]
mod tests;
