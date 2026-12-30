//! The rules of the job workers' sleep and wake (`jobsleep`): how long a worker looks at its awake
//! word before it sleeps, which sleepers a wake claims, and the look at the linked pool before a
//! sleep. All of it works on the title's own pools and slots of build 1.0.2.1:
//!
//! - pool: `+0x08` its queues, `+0x18` the highest priority (queues - 1), `+0x30` the pool whose
//!   jobs this pool's workers take too;
//! - slot: `+0x08` its pool, `+0x10` the awake word;
//! - queue (0x6008 bytes each, 2048 places): `+0x04` where the next job is taken, `+0x08` a
//!   sequence number per place; a place holds a job a worker can take when its number is the
//!   take position + 1 (the title's pop at +0x4d9da60 reads the same).
//!
//! Switches, each read once: `CMAC_PHASE_AWARE_SPIN` (on), `CMAC_SYSDEP_EXACT_WAKE` (on),
//! `CMAC_SYSDEP_LINKED_RECHECK` (on), `CMAC_SYSDEP_QUEUE_WAKE` (`1`; `0`, `cap2`, `exact`),
//! `CMAC_SYSDEP_RENDER_PARK` (on; it says something only with `CMAC_PHASE_AWARE_SPIN=0`). None is
//! read with `CMAC_JOB_FUTEX=0`.
//!
//! Credits. The last two of the switches are off there and on here (the owner's word of
//! 2026-12-22: everything on); the other defaults are its own. Not taken: its call of the
//! processor policy (`larp_core::thread_policy::init`, another part). Ported 2026-12-22.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};

/// The defaults, ONE constant each: the source's values (`thread_policy.rs:46-70`) but for the
/// last two, which it keeps off.
pub(crate) const PHASE_AWARE_SPIN_DEFAULT: bool = true;
pub(crate) const EXACT_WAKE_DEFAULT: bool = true;
pub(crate) const LINKED_RECHECK_DEFAULT: bool = true;
pub(crate) const RENDER_PARK_DEFAULT: bool = true;
pub(crate) const QUEUE_WAKE_DEFAULT: QueueWake = QueueWake::One;

const SYSDEP_SPIN_ITERS: u32 = 16;
const UPDATE_SPIN_ITERS: u32 = 128;
const MAX_EXACT_SLOTS: usize = 64;
const SLOT_POOL: usize = 0x08;
const POOL_QUEUES: usize = 0x08;
const POOL_TOP_PRIORITY: usize = 0x18;
const POOL_LINKED: usize = 0x30;
const QUEUE_STRIDE: usize = 0x6008;
const QUEUE_DEQUEUE: usize = 0x04;
const QUEUE_SEQS: usize = 0x08;
const QUEUE_MASK: u32 = 0x7FF;
// Ours, for `stranded_job`: the pool's slots and how many, the pool its wakes go on to, a slot.
const POOL_SLOTS: usize = 0x00;
const POOL_WORKERS: usize = 0x14;
const POOL_SPILL: usize = 0x28;
const SLOT_SIZE: usize = 0x40;
const SLOT_AWAKE: usize = 0x10;

fn parse_render_park(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| {
        let value = value.trim();
        value == "1" || value.eq_ignore_ascii_case("on")
    })
}

fn parse_default_on(raw: Option<&str>) -> bool {
    !raw.is_some_and(|value| matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// A switch's word, read as the source reads one with that default: a switch that is on by
/// default hears only the words for off, one that is off only `1` and `on`.
fn switch(raw: Option<&str>, default: bool) -> bool {
    if default { parse_default_on(raw) } else { parse_render_park(raw) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueueWake {
    Off,
    One,
    Cap2,
    Exact,
}

fn parse_queue_wake(raw: Option<&str>) -> QueueWake {
    match raw.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => QueueWake::One,
        "cap2" => QueueWake::Cap2,
        "exact" => QueueWake::Exact,
        _ => QueueWake::Off,
    }
}

fn render_park_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED
        .get_or_init(|| switch(std::env::var("CMAC_SYSDEP_RENDER_PARK").ok().as_deref(), RENDER_PARK_DEFAULT))
}

fn phase_aware_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED
        .get_or_init(|| switch(std::env::var("CMAC_PHASE_AWARE_SPIN").ok().as_deref(), PHASE_AWARE_SPIN_DEFAULT))
}

pub(crate) fn exact_wake_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| switch(std::env::var("CMAC_SYSDEP_EXACT_WAKE").ok().as_deref(), EXACT_WAKE_DEFAULT))
}

pub(crate) fn linked_recheck_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED
        .get_or_init(|| switch(std::env::var("CMAC_SYSDEP_LINKED_RECHECK").ok().as_deref(), LINKED_RECHECK_DEFAULT))
}

pub(crate) fn queue_wake() -> QueueWake {
    static MODE: OnceLock<QueueWake> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("CMAC_SYSDEP_QUEUE_WAKE").ok() {
        Some(raw) if !raw.trim().is_empty() => parse_queue_wake(Some(&raw)),
        _ => QUEUE_WAKE_DEFAULT,
    })
}

unsafe fn queue_head_published(queue: usize) -> bool {
    let dequeue = unsafe { &*((queue + QUEUE_DEQUEUE) as *const AtomicU32) }.load(Ordering::Acquire);
    let seq = unsafe { &*((queue + QUEUE_SEQS + 4 * (dequeue & QUEUE_MASK) as usize) as *const AtomicU32) };
    seq.load(Ordering::Acquire) == dequeue.wrapping_add(1)
}

pub(crate) unsafe fn pool_has_published_job(pool: usize) -> bool {
    if pool == 0 {
        return false;
    }
    let top = unsafe { ((pool + POOL_TOP_PRIORITY) as *const i32).read_volatile() };
    let queues = unsafe { ((pool + POOL_QUEUES) as *const usize).read_volatile() };
    if top < 0 || queues == 0 {
        return false;
    }
    (0..=top as usize)
        .rev()
        .any(|priority| unsafe { queue_head_published(queues + priority * QUEUE_STRIDE) })
}

/// A reserved tail says nothing about how much work a consumer can take.
/// Count only a contiguous published prefix of each stable ring.
pub(crate) unsafe fn published_prefix(pool: usize, limit: usize) -> usize {
    if pool == 0 || limit == 0 {
        return 0;
    }
    let top = unsafe { ((pool + POOL_TOP_PRIORITY) as *const i32).read_volatile() };
    let queues = unsafe { ((pool + POOL_QUEUES) as *const usize).read_volatile() };
    if top < 0 || queues == 0 {
        return 0;
    }
    let mut total = 0;
    for level in (0..=top as usize).rev() {
        let q = queues + level * QUEUE_STRIDE;
        let d = unsafe { &*((q + QUEUE_DEQUEUE) as *const AtomicU32) };
        total += stable_prefix(d, limit - total, |pos| {
            let offset = QUEUE_SEQS + 4 * (pos & QUEUE_MASK) as usize;
            unsafe { &*((q + offset) as *const AtomicU32) }.load(Ordering::Acquire)
        });
        if total == limit {
            break;
        }
    }
    total
}

#[inline]
fn stable_prefix(d: &AtomicU32, limit: usize, seq: impl Fn(u32) -> u32) -> usize {
    let start = d.load(Ordering::Acquire);
    let mut k = 0;
    while k < limit {
        let pos = start.wrapping_add(k as u32);
        if seq(pos) != pos.wrapping_add(1) {
            break;
        }
        k += 1;
    }
    if d.load(Ordering::Acquire) == start {
        k
    } else {
        0
    }
}

pub(crate) unsafe fn linked_job_waiting(slot: usize) -> bool {
    fence(Ordering::SeqCst);
    let pool = unsafe { ((slot + SLOT_POOL) as *const usize).read_volatile() };
    if pool == 0 {
        return false;
    }
    let linked = unsafe { &*((pool + POOL_LINKED) as *const AtomicUsize) }.load(Ordering::Acquire);
    unsafe { pool_has_published_job(linked) }
}

/// Ours: whether any worker of `pool` has its awake word set. A pool whose slots cannot be read
/// (none yet) counts as awake: nothing is claimed about it.
unsafe fn any_awake(pool: usize) -> bool {
    if pool == 0 {
        return false;
    }
    let slots = unsafe { ((pool + POOL_SLOTS) as *const usize).read_volatile() };
    let n = unsafe { ((pool + POOL_WORKERS) as *const u32).read_volatile() } as usize;
    if slots == 0 {
        return n != 0;
    }
    (0..n).any(|i| unsafe { &*((slots + i * SLOT_SIZE + SLOT_AWAKE) as *const AtomicU32) }.load(Ordering::SeqCst) != 0)
}

/// Ours, for `jobsleep::sleep_limit_ms`: no worker of the slot's pool with a higher slot sleeps. A
/// pool whose slots cannot be read (none yet) leaves the watch to whoever asks; a slot without a
/// pool keeps none.
pub(crate) unsafe fn keeps_watch(slot: usize) -> bool {
    unsafe { keeps_watch_beside(slot, super::standby::ready()) }
}

/// The same with the first pool's workers of the slots `ready` on standby: they are called before
/// every sleeper, so none of them can keep the watch.
pub(crate) unsafe fn keeps_watch_beside(slot: usize, ready: u64) -> bool {
    let pool = unsafe { ((slot + SLOT_POOL) as *const usize).read_volatile() };
    if pool == 0 {
        return false;
    }
    let slots = unsafe { ((pool + POOL_SLOTS) as *const usize).read_volatile() };
    let n = unsafe { ((pool + POOL_WORKERS) as *const u32).read_volatile() } as usize;
    let ready = if ready != 0 && unsafe { super::standby::first_pool(pool) } { ready } else { 0 };
    slots == 0
        || (0..n)
            .rev()
            .filter(|&i| i >= 64 || ready >> i & 1 == 0)
            .map(|i| slots + i * SLOT_SIZE)
            .take_while(|&other| other > slot)
            .all(|other| unsafe { &*((other + SLOT_AWAKE) as *const AtomicU32) }.load(Ordering::SeqCst) != 0)
}

/// Ours, for the count of time limits (`jobsleep::time_limit`): whether a job that the worker of
/// `slot` could take waits while no worker that takes from the job's pool is awake. The title's
/// own wake never leaves it so for longer than the wake itself takes: whoever queues a job asks
/// for at least one awake worker of that pool (+0x4da4200), and where the pool has none, of the
/// pool its wakes go on to.
///
/// - a job in the slot's own pool: its takers are its own workers and those of the pool its wakes
///   go on to (`+0x28`);
/// - a job in the pool it is linked to (`+0x30`): that pool's workers and its own.
///
/// The worker that asks is at the end of its sleep, its own awake word 0, so it does not count
/// itself.
pub(crate) unsafe fn stranded_job(slot: usize) -> bool {
    fence(Ordering::SeqCst);
    let pool = unsafe { ((slot + SLOT_POOL) as *const usize).read_volatile() };
    if pool == 0 {
        return false;
    }
    let linked = unsafe { &*((pool + POOL_LINKED) as *const AtomicUsize) }.load(Ordering::Acquire);
    let spill = unsafe { &*((pool + POOL_SPILL) as *const AtomicUsize) }.load(Ordering::Acquire);
    unsafe {
        (pool_has_published_job(pool) && !any_awake(pool) && !any_awake(spill))
            || (pool_has_published_job(linked) && !any_awake(linked) && !any_awake(pool))
    }
}

pub(crate) fn note_linked_recheck_hit() -> u64 {
    static HITS: AtomicU64 = AtomicU64::new(0);
    let hits = HITS.fetch_add(1, Ordering::Relaxed) + 1;
    if hits.is_power_of_two() {
        tracing::info!(hits, "job workers: the look at the linked pool kept a worker awake for a job queued there");
    }
    hits
}

fn spin_iters(phase_aware: bool, render_park: bool, in_run_phases: bool) -> u32 {
    match (phase_aware, in_run_phases) {
        (true, true) => 0,
        (true, false) => UPDATE_SPIN_ITERS,
        (false, true) if render_park => 0,
        _ => SYSDEP_SPIN_ITERS,
    }
}

#[inline]
pub(crate) fn sysdep_spin_iters() -> u32 {
    // Ours: only once the render half has been seen; else (its hook is not in, or the title still
    // starts) the source's short budget, not the long one in every phase.
    let phase_aware = phase_aware_enabled() && super::phases::seen();
    let render_park = render_park_enabled();
    spin_iters(
        phase_aware,
        render_park,
        (phase_aware || render_park) && super::phases::in_run_phases(),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WakeStats {
    pub(crate) woken: u32,
    pub(crate) awake: usize,
    pub(crate) sleepers: usize,
    pub(crate) published: usize,
    pub(crate) extra: u32,
    pub(crate) failed: u32,
}

#[cfg(test)]
pub(crate) fn wake_exact<'a>(
    n: usize,
    ask: i32,
    slot: impl Fn(usize) -> &'a AtomicU32,
    wake: impl FnMut(usize),
) -> Option<u32> {
    wake_exact_with_stats(
        n,
        ask,
        QueueWake::Off,
        false,
        slot,
        wake,
        |_| unreachable!(),
    )
    .map(|stats| stats.woken)
}

pub(crate) fn wake_exact_with_stats<'a>(
    n: usize,
    ask: i32,
    policy: QueueWake,
    traced: bool,
    slot: impl Fn(usize) -> &'a AtomicU32,
    mut wake: impl FnMut(usize),
    snapshot: impl FnOnce(usize) -> usize,
) -> Option<WakeStats> {
    if n > MAX_EXACT_SLOTS {
        return None;
    }
    fence(Ordering::SeqCst);
    let mut need = i64::from(ask).min(n as i64);
    let mut asleep = [0u8; MAX_EXACT_SLOTS];
    let mut sleepers = 0;
    for i in 0..n {
        if slot(i).load(Ordering::SeqCst) != 0 {
            need -= 1;
        } else {
            asleep[sleepers] = i as u8;
            sleepers += 1;
        }
    }
    // A notified worker can consume the last job before the producer logs it.
    let covered = need <= 0;
    let limit = match policy {
        QueueWake::Cap2 if covered => sleepers.min(2),
        QueueWake::Exact if covered => sleepers,
        QueueWake::Off if !traced => 0,
        _ => sleepers.min(1),
    };
    let published = if limit == 0 {
        0
    } else {
        snapshot(limit).min(limit)
    };
    let mut failed = 0;
    let mut claim = |i: u8| {
        let i = usize::from(i);
        let claimed = slot(i)
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok();
        if claimed {
            wake(i);
        } else {
            failed += 1;
        }
        claimed
    };
    let mut woken = 0u32;
    for &i in &asleep[..sleepers] {
        if need <= 0 {
            break;
        }
        if claim(i) {
            woken += 1;
        }
        need -= 1;
    }
    let extra = match policy {
        // The one-worker policy skips contested slots until one claim wins.
        QueueWake::One if covered && woken == 0 && published != 0 => {
            u32::from(asleep[..sleepers].iter().any(|&i| claim(i)))
        }
        // Here another producer's claim spends one unit of the budget.
        QueueWake::Cap2 | QueueWake::Exact if covered => {
            asleep[..published].iter().filter(|&&i| claim(i)).count() as u32
        }
        _ => 0,
    };
    Some(WakeStats {
        woken: woken + extra,
        awake: n - sleepers,
        sleepers,
        published,
        extra,
        failed,
    })
}

/// Reads the switches, starts the count of the render half where a switch needs it, and says in
/// the log what is on. Only from `jobsleep::install`, once the sleep is going in.
pub(crate) fn start() {
    let phase_aware = phase_aware_enabled();
    let render_park = render_park_enabled();
    if phase_aware || render_park {
        super::phases::enable_tracking();
    }
    if phase_aware {
        tracing::info!(
            update = UPDATE_SPIN_ITERS,
            render = 0,
            "job workers: the looks before a sleep go by run_phases (CMAC_PHASE_AWARE_SPIN=0: always {SYSDEP_SPIN_ITERS})"
        );
    } else if render_park {
        tracing::info!("job workers: no look before a sleep while the frame is rendered (CMAC_SYSDEP_RENDER_PARK=1)");
    }
    tracing::info!(
        exact = exact_wake_enabled(),
        linked_recheck = linked_recheck_enabled(),
        queue_wake = ?queue_wake(),
        "job workers: wake rules (CMAC_SYSDEP_EXACT_WAKE, CMAC_SYSDEP_LINKED_RECHECK, CMAC_SYSDEP_QUEUE_WAKE)"
    );
    super::standby::start();
}

#[cfg(test)]
pub(crate) mod sysdep_fake;

#[cfg(test)]
mod tests;
