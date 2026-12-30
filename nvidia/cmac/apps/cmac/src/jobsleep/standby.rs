//! Ours, 2026-12-30: job workers that stay ready while the game ticks (`CMAC_JOB_STANDBY`, how
//! many, 1 to 4; off unless set).
//!
//! Where the processor sets the pace, the title's tick is the frame's longest chain, and it runs
//! from job worker to job worker. In 12 s of a recorded city drive it went through 96 hand-overs a
//! frame and made 335 wakes itself (the recorder on, which makes both dearer). A wake of a sleeper
//! costs whoever wakes about 1 us in the kernel, and the sleeper runs about 3 us later at the best;
//! one that still looks at its awake word costs nothing and runs at once (measured on one PC).
//!
//! The looks before a sleep (`policy::sysdep_spin_iters`) do not reach that: they last about 2 us,
//! most of the sleeps 10 to 100, and there are none while the frame before is recorded, which lies
//! beside the tick for most of its length. Longer looks by all of them would take the processors
//! from the work itself. So a few of the first pool's sleepers look for up to [`LOOK`] and the rest
//! sleep as before, and a wake takes those that look first. Outside a tick, and in our own wait
//! before one, nobody looks.
//!
//! Nothing else of the sleep changes: a worker on standby has its awake word 0 and no ticket, as
//! one on its way to sleep has, so a wake claims it by the same compare-and-swap and makes no
//! kernel call; when its time is over it goes to sleep by the way every worker does.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SWITCH: &str = "CMAC_JOB_STANDBY";
/// The most that may be asked for.
const MOST: u32 = 4;
/// How long one looks before it sleeps after all.
const LOOK: Duration = Duration::from_micros(200);
/// Looks between two readings of the clock.
const LOOKS: u32 = 32;

const SLOT_POOL: usize = 0x08;
const POOL_INDEX: usize = 0x10;
const SLOT_SIZE: usize = 0x40;

/// The seats of the first pool: how many are taken, and a bit for each slot that has one.
pub(super) struct Seats {
    taken: AtomicU32,
    slots: AtomicU64,
}

impl Seats {
    pub(super) const fn new() -> Self {
        Self { taken: AtomicU32::new(0), slots: AtomicU64::new(0) }
    }

    /// A seat for the worker of `slot`, about to sleep, if it is one of the first pool's and
    /// fewer than `most` are taken.
    ///
    /// # Safety
    /// `slot` is a slot of one of the title's pools, or a stand-in with its layout.
    pub(super) unsafe fn take(&self, slot: usize, most: u32) -> Option<Seat<'_>> {
        // SAFETY: as this function's contract.
        let (first, at) = unsafe { place(slot) }?;
        if !first || at >= 64 {
            return None;
        }
        self.taken.fetch_update(Ordering::AcqRel, Ordering::Relaxed, |n| (n < most).then_some(n + 1)).ok()?;
        self.slots.fetch_or(1 << at, Ordering::AcqRel);
        Some(Seat { seats: self, bit: 1 << at })
    }

    /// The slots whose workers have one.
    #[inline]
    pub(super) fn ready(&self) -> u64 {
        self.slots.load(Ordering::Acquire)
    }
}

/// Whether `slot` is one of the first pool's, and which of its pool's; `None` where it has none yet.
///
/// # Safety
/// As [`Seats::take`].
pub(super) unsafe fn place(slot: usize) -> Option<(bool, usize)> {
    // SAFETY: as this function's contract.
    let (first, slots) = unsafe {
        let pool = ((slot + SLOT_POOL) as *const usize).read_volatile();
        if pool == 0 {
            return None;
        }
        (first_pool(pool), (pool as *const usize).read_volatile())
    };
    Some((first, slot.checked_sub(slots)? / SLOT_SIZE))
}

/// Whether `pool` is the one the frame's jobs go to.
///
/// # Safety
/// `pool` is one of the title's pools, or a stand-in with its layout.
pub(super) unsafe fn first_pool(pool: usize) -> bool {
    // SAFETY: as this function's contract.
    unsafe { ((pool + POOL_INDEX) as *const u32).read_volatile() == 0 }
}

/// A worker on standby, until dropped.
pub(super) struct Seat<'a> {
    seats: &'a Seats,
    bit: u64,
}

impl Seat<'_> {
    /// Looks at `awake` until a wake claims the worker (true), `most` is over or `ticking` says no.
    pub(super) fn look(self, awake: &AtomicU32, most: Duration, ticking: impl Fn() -> bool) -> bool {
        let began = Instant::now();
        loop {
            for _ in 0..LOOKS {
                if awake.load(Ordering::Acquire) != 0 {
                    return true;
                }
                std::hint::spin_loop();
            }
            if !ticking() || began.elapsed() >= most {
                return false;
            }
        }
    }
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        self.seats.slots.fetch_and(!self.bit, Ordering::AcqRel);
        self.seats.taken.fetch_sub(1, Ordering::AcqRel);
    }
}

static SEATS: Seats = Seats::new();
static TICKING: AtomicBool = AtomicBool::new(false);

fn asked(raw: Option<&str>) -> u32 {
    raw.and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0).min(MOST)
}

/// How many may be on standby (0: off), read once.
#[inline]
fn most() -> u32 {
    static MOST: OnceLock<u32> = OnceLock::new();
    *MOST.get_or_init(|| asked(std::env::var(SWITCH).ok().as_deref()))
}

/// Says in the log that it is on. Only from `policy::start`.
pub(super) fn start() {
    if most() != 0 {
        tracing::info!(most = most(), "job workers: so many stay ready while the game ticks ({SWITCH})");
    }
}

/// The game's tick begins, behind our own waits, or has returned.
#[inline]
pub(crate) fn ticking(now: bool) {
    if most() != 0 {
        TICKING.store(now, Ordering::Release);
    }
}

/// Whether anyone is to stand ready now: asked for, and a tick runs.
#[inline]
pub(super) fn wanted() -> bool {
    most() != 0 && TICKING.load(Ordering::Acquire)
}

/// Whether the worker of `slot`, about to sleep, was claimed by a wake while it stood ready.
/// False also where it has no seat: it then sleeps as ever.
///
/// # Safety
/// As [`Seats::take`]; `awake` is the slot's awake word.
pub(super) unsafe fn claimed(slot: usize, awake: &AtomicU32) -> bool {
    // SAFETY: as this function's contract.
    unsafe { SEATS.take(slot, most()) }.is_some_and(|seat| seat.look(awake, LOOK, wanted))
}

/// The slots of the first pool whose workers are on standby now.
#[inline]
pub(super) fn ready() -> u64 {
    if most() == 0 { 0 } else { SEATS.ready() }
}

/// The order a wake goes through a pool's `n` slots (at most 64) in: those of `ready` first, then
/// the others, each from the first slot on.
pub(super) fn order(ready: u64, n: usize) -> [u8; 64] {
    let mut order = [0; 64];
    let is_ready = |i: &usize| ready >> i & 1 != 0;
    let slots = (0..n).filter(is_ready).chain((0..n).filter(|i| !is_ready(i)));
    for (place, slot) in order.iter_mut().zip(slots) {
        *place = slot as u8;
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_a_number_is_asked_for() {
        for (raw, n) in [(None, 0), (Some(""), 0), (Some("on"), 0), (Some("0"), 0), (Some(" 2 "), 2), (Some("99"), MOST)] {
            assert_eq!(asked(raw), n, "{raw:?}");
        }
    }

    #[test]
    fn a_wake_goes_through_every_slot_once_those_on_standby_first() {
        assert_eq!(order(0b0100_1000, 7)[..7], [3, 6, 0, 1, 2, 4, 5]);
        assert_eq!(order(0, 3)[..3], [0, 1, 2]);
        // A bit of a slot the pool has not.
        assert_eq!(order(0b1000, 3)[..3], [0, 1, 2]);
        for ready in [0, 1, u64::MAX, 1 << 63, 0xA5A5_5A5A_0F0F_F0F0] {
            for n in [1, 13, 63, 64] {
                let mut all = order(ready, n)[..n].to_vec();
                all.sort_unstable();
                assert!(all.iter().map(|&i| usize::from(i)).eq(0..n), "{ready:#x} of {n}");
            }
        }
    }
}
