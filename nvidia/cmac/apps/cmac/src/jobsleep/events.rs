//! The job workers' sleep on an event of ours: one record per slot of the title's pools (256, never
//! freed), each with an auto-reset event, a ticket and a generation.
//!
//! A worker about to sleep stores a ticket that is not zero and then reads its awake word; a waker
//! claims the awake word (0 to 1) and then reads the ticket. Both in one total order (`SeqCst`), so
//! one of the two sees the other: either the worker finds itself claimed and does not wait, or the
//! waker finds the ticket, takes it (to 0, compare-and-swap, so one waker signals) and sets the
//! event. A signal that comes after its sleep has ended stays in the event; the next sleep finds
//! it, sees it is not claimed and waits again for what is left of its time. Every wait has a
//! time limit (`super::sleep_limit_ms`).
//!
//! `CMAC_SYSDEP_WAIT_MODE`: `event` (unset), `hybrid` (looks at the awake word
//! `CMAC_SYSDEP_SPIN_ITERS` times, 128, before the ticket is stored) or `address` (`0`, `off`,
//! `futex`: no events, the worker waits on the address of its awake word).
//!
//! Credits. Ours: the sleep says how it ended ([`Park`]), for the count of time limits, and a wait
//! or a signal that fails is written to the log the first time and then at every doubling, not
//! each time. Ported 2026-12-22.

use std::sync::atomic::Ordering::{Acquire, Relaxed, Release, SeqCst};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize};
use std::time::{Duration, Instant};

use cmac_gpu::stagetimes;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject, WakeByAddressSingle};


/// The default of `CMAC_SYSDEP_WAIT_MODE`, ONE constant: the source's (`hooks.rs:1778`).
pub(super) const WAIT_MODE_DEFAULT: &str = "event";

pub(super) const DEFAULT_HYBRID_SPIN_ITERS: u32 = 128;
const MAX_HYBRID_SPIN_ITERS: u32 = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum WaitMode {
    Address = 0,
    Event = 1,
    Hybrid = 2,
}

impl WaitMode {
    #[inline]
    fn from_raw(raw: u8) -> Self {
        match raw {
            1 => Self::Event,
            2 => Self::Hybrid,
            _ => Self::Address,
        }
    }
}

/// How a sleep ended (ours; the source's functions say nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Park {
    /// A waker claimed the worker (its awake word is 1).
    Claimed,
    /// A job lies in the linked pool: the worker set its own awake word and goes back.
    Linked,
    /// The time limit, and nobody had claimed the worker.
    TimeLimit,
    /// The wait itself failed.
    Failed,
}

static MODE: AtomicU8 = AtomicU8::new(WaitMode::Address as u8);
static HYBRID_SPIN_ITERS: AtomicU32 = AtomicU32::new(DEFAULT_HYBRID_SPIN_ITERS);
static RECORDS: [Record; 256] = [const { Record::new() }; 256];
static WAIT_ERRORS: AtomicU64 = AtomicU64::new(0);
static SIGNAL_ERRORS: AtomicU64 = AtomicU64::new(0);

#[repr(align(64))]
struct Record {
    key: AtomicUsize,
    handle: AtomicUsize,
    ticket: AtomicU64,
    generation: AtomicU64,
    /// When the event was set for the ticket taken last; only with `CMAC_STAGE_TIMES`.
    set_at: AtomicU64,
}

impl Record {
    const fn new() -> Self {
        Self {
            key: AtomicUsize::new(0),
            handle: AtomicUsize::new(0),
            ticket: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            set_at: AtomicU64::new(0),
        }
    }

    fn handle(&self) -> HANDLE {
        self.handle.load(Relaxed) as HANDLE
    }

    // Only the worker owning this slot advances its generation.
    fn next_nonzero(&self) -> u64 {
        let t = self.generation.load(Relaxed).wrapping_add(1).max(1);
        self.generation.store(t, Relaxed);
        t
    }
}

fn requested(raw: Option<&str>, known: bool, futex: bool, linked: bool) -> WaitMode {
    let value = raw.unwrap_or_default().trim();
    let wanted = if value.eq_ignore_ascii_case("0")
        || value.eq_ignore_ascii_case("off")
        || value.eq_ignore_ascii_case("false")
        || value.eq_ignore_ascii_case("no")
        || value.eq_ignore_ascii_case("address")
        || value.eq_ignore_ascii_case("futex")
        || value.eq_ignore_ascii_case("default")
    {
        return WaitMode::Address;
    } else if value.is_empty()
        || value.eq_ignore_ascii_case("event")
        || value.eq_ignore_ascii_case("1")
        || value.eq_ignore_ascii_case("on")
        || value.eq_ignore_ascii_case("true")
        || value.eq_ignore_ascii_case("yes")
    {
        Some(WaitMode::Event)
    } else if value.eq_ignore_ascii_case("hybrid") {
        Some(WaitMode::Hybrid)
    } else {
        None
    };
    let reason = match wanted {
        Some(_) if !known => "unverified image",
        Some(_) if !futex => "job futex disabled",
        Some(_) if !linked => "linked recheck disabled",
        Some(mode) => return mode,
        None => "unknown mode",
    };
    tracing::warn!(
        value = if value.is_empty() { "event (default)" } else { value },
        reason,
        "job workers: CMAC_SYSDEP_WAIT_MODE falls back to address waits"
    );
    WaitMode::Address
}

/// The mode for the switch's word `raw`: an unset or empty word is [`WAIT_MODE_DEFAULT`].
fn wanted_mode(raw: Option<&str>, known: bool, futex: bool, linked: bool) -> WaitMode {
    let raw = raw.filter(|value| !value.trim().is_empty()).unwrap_or(WAIT_MODE_DEFAULT);
    requested(Some(raw), known, futex, linked)
}

fn parse_spin_iters(raw: Option<&str>) -> u32 {
    let Some(raw) = raw else {
        return DEFAULT_HYBRID_SPIN_ITERS;
    };
    let value = raw.trim();
    if value.is_empty() {
        return DEFAULT_HYBRID_SPIN_ITERS;
    }
    match value.parse::<u32>() {
        Ok(n) if n > MAX_HYBRID_SPIN_ITERS => {
            tracing::warn!(value, max = MAX_HYBRID_SPIN_ITERS, "CMAC_SYSDEP_SPIN_ITERS exceeds cap, clamping");
            MAX_HYBRID_SPIN_ITERS
        }
        Ok(n) => n,
        Err(_) => {
            tracing::warn!(
                value,
                default = DEFAULT_HYBRID_SPIN_ITERS,
                "CMAC_SYSDEP_SPIN_ITERS invalid, using default"
            );
            DEFAULT_HYBRID_SPIN_ITERS
        }
    }
}

fn prepare(records: &[Record], mut create: impl FnMut() -> HANDLE, close: impl Fn(HANDLE)) -> bool {
    for (i, record) in records.iter().enumerate() {
        let handle = create();
        if handle.is_null() {
            let error = std::io::Error::last_os_error();
            for prior in &records[..i] {
                close(prior.handle.swap(0, Relaxed) as HANDLE);
            }
            tracing::warn!(%error, "job workers: CreateEventW failed, using address waits");
            return false;
        }
        record.handle.store(handle as usize, Relaxed);
    }
    true
}

fn create_event() -> HANDLE {
    // SAFETY: an unnamed auto-reset event, not signalled, default security.
    unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) }
}

/// Reads the mode and makes the events, once. Only from `jobsleep::install` when the sleep goes
/// in (`known`: the build is the one the two sites are for), so with `CMAC_JOB_FUTEX=0` no event
/// is made.
pub(super) fn init(known: bool) {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let wanted = wanted_mode(
            std::env::var("CMAC_SYSDEP_WAIT_MODE").ok().as_deref(),
            known,
            true,
            super::policy::linked_recheck_enabled(),
        );
        if wanted != WaitMode::Address
            && prepare(&RECORDS, create_event, |handle| {
                // SAFETY: a handle `create_event` made that no record holds any more.
                unsafe { CloseHandle(handle) };
            })
        {
            let spin_iters = if wanted == WaitMode::Hybrid {
                let iters = parse_spin_iters(std::env::var("CMAC_SYSDEP_SPIN_ITERS").ok().as_deref());
                HYBRID_SPIN_ITERS.store(iters, Relaxed);
                iters
            } else {
                0
            };
            // Published handles, spin budget, and keys stay valid even for a delayed sender.
            MODE.store(wanted as u8, Release);
            match wanted {
                WaitMode::Event => tracing::info!("job workers: sleep on events of ours (CMAC_SYSDEP_WAIT_MODE=event)"),
                WaitMode::Hybrid => tracing::info!(
                    spin_iters,
                    "job workers: looks, then sleep on events of ours (CMAC_SYSDEP_WAIT_MODE=hybrid)"
                ),
                WaitMode::Address => unreachable!(),
            }
        }
    });
}

#[inline]
pub(super) fn mode() -> WaitMode {
    WaitMode::from_raw(MODE.load(Acquire))
}

#[inline]
pub(super) fn active() -> bool {
    mode() != WaitMode::Address
}

#[inline]
pub(super) fn hybrid_spin_iters() -> u32 {
    HYBRID_SPIN_ITERS.load(Relaxed)
}

fn lookup(records: &[Record], slot: usize, insert: bool) -> Option<&Record> {
    if slot == 0 {
        return None;
    }
    let mask = records.len() - 1;
    let start = (slot >> 6) & mask;
    for i in 0..records.len() {
        let r = &records[(start + i) & mask];
        match r.key.load(SeqCst) {
            0 if !insert => return None,
            0 => match r.key.compare_exchange(0, slot, SeqCst, Relaxed) {
                Ok(_) => return Some(r),
                Err(key) if key == slot => return Some(r),
                _ => {}
            },
            key if key == slot => return Some(r),
            _ => {}
        }
    }
    None
}

fn signal(r: &Record, a: &AtomicU32, set: impl FnOnce(HANDLE) -> i32) -> bool {
    let t = r.ticket.load(SeqCst);
    if t != 0 && a.load(SeqCst) == 1 && r.ticket.compare_exchange(t, 0, SeqCst, Relaxed).is_ok() {
        if set(r.handle()) == 0 {
            let errors = SIGNAL_ERRORS.fetch_add(1, Relaxed) + 1;
            if errors.is_power_of_two() {
                tracing::error!(errors, "job workers: SetEvent failed; the worker wakes at its time limit");
            }
            return false;
        }
        return true;
    }
    false
}

// Only the winner of the awake CAS may notify. A registered worker
// without an armed ticket (e.g. spinning in hybrid mode) observes the
// claim before entering the kernel, so both sides skip kernel syscalls.
pub(super) fn notify_claim(slot: usize, a: &AtomicU32) -> bool {
    if active()
        && let Some(r) = lookup(&RECORDS, slot, false)
    {
        let signalled = signal(r, a, |handle| {
            if stagetimes::on() {
                r.set_at.store(stagetimes::now(), Relaxed);
            }
            // SAFETY: the record's own event, never closed.
            unsafe { SetEvent(handle) }
        });
        stagetimes::woken(signalled);
        return signalled;
    }
    // SAFETY: the address of the slot's awake word, which a worker without a record waits on.
    unsafe { WakeByAddressSingle(a.as_ptr().cast()) };
    true
}

/// The sleep on the slot's record, or `None` where there are no events or no record is left for
/// this slot (the caller then waits on the address).
///
/// # Safety
/// `slot` is a slot of one of the title's pools (or a stand-in with the same layout) and `a` its
/// awake word.
pub(super) unsafe fn park_if_registered(slot: usize, a: &AtomicU32) -> Option<Park> {
    let current = mode();
    if current == WaitMode::Address {
        return None;
    }
    let r = lookup(&RECORDS, slot, true)?;
    let spin_iters = if current == WaitMode::Hybrid { hybrid_spin_iters() } else { 0 };
    // SAFETY: as this function's contract; the record's event is never closed.
    Some(unsafe { event_park(slot, a, r, spin_iters, |handle, ms| WaitForSingleObject(handle, ms)) })
}

unsafe fn event_park(
    slot: usize,
    a: &AtomicU32,
    r: &Record,
    spin_iters: u32,
    wait: impl FnMut(HANDLE, u32) -> u32,
) -> Park {
    unsafe { event_park_with_pause(slot, a, r, spin_iters, core::hint::spin_loop, wait) }
}

unsafe fn event_park_with_pause(
    slot: usize,
    a: &AtomicU32,
    r: &Record,
    spin_iters: u32,
    mut pause: impl FnMut(),
    mut wait: impl FnMut(HANDLE, u32) -> u32,
) -> Park {
    // Hybrid fast path: briefly poll `awake` in user space while `r.ticket`
    // remains 0. A producer claiming `a` during this window sees `ticket == 0`
    // and skips `SetEvent` completely (zero syscalls on both sides, zero
    // writes to `Record`). Any claim racing with spin -> park is caught by
    // the `SeqCst` ticket/awake Dekker handshake below.
    if a.load(Acquire) != 0 {
        return Park::Claimed;
    }
    for _ in 0..spin_iters {
        pause();
        if a.load(Acquire) != 0 {
            return Park::Claimed;
        }
    }

    let mut end: Option<Instant> = None;
    loop {
        if stagetimes::on() {
            r.set_at.store(0, Relaxed);
        }
        // The ticket store and predicate load must be ordered against
        // the producer's claim and ticket load on separate words.
        r.ticket.store(r.next_nonzero(), SeqCst);
        if a.load(SeqCst) != 0 {
            r.ticket.store(0, SeqCst);
            return Park::Claimed;
        }
        if unsafe { super::policy::linked_job_waiting(slot) } {
            a.store(1, SeqCst);
            r.ticket.store(0, SeqCst);
            super::policy::note_linked_recheck_hit();
            return Park::Linked;
        }
        if a.load(SeqCst) != 0 {
            r.ticket.store(0, SeqCst);
            return Park::Claimed;
        }
        let now = Instant::now();
        // SAFETY: as `park_if_registered`'s contract.
        let deadline = *end.get_or_insert_with(|| now + Duration::from_millis(unsafe { super::sleep_limit_ms(slot) }.into()));
        let left = deadline.saturating_duration_since(now).as_nanos().div_ceil(1_000_000) as u32;
        let rc = if left == 0 { WAIT_TIMEOUT } else { wait(r.handle(), left) };
        r.ticket.store(0, SeqCst);
        if a.load(SeqCst) != 0 {
            if stagetimes::on()
                && let set_at @ 1.. = r.set_at.swap(0, Relaxed)
            {
                stagetimes::ran(stagetimes::now().saturating_sub(set_at));
            }
            return Park::Claimed;
        }
        if rc == WAIT_OBJECT_0 {
            // A late sender left a token from an earlier park.
            continue;
        }
        if rc != WAIT_TIMEOUT {
            let errors = WAIT_ERRORS.fetch_add(1, Relaxed) + 1;
            if errors.is_power_of_two() {
                tracing::error!(errors, rc, "job workers: the wait on an event of ours failed; the worker goes back to its loop");
            }
            return Park::Failed;
        }
        return Park::TimeLimit;
    }
}

#[cfg(test)]
mod tests;
