//! The speed plan's counters (PLAN.md 2b, W0): on only with `CMAC_AMD_W0_COUNTERS` on an AMD card
//! (vendor 0x1002). Off, a [`Counter`] does no work (no atomic write) and no lane records a command
//! for a count, so the recorded commands are as they were.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_W0_COUNTERS";

static W0: super::Switch = super::Switch::new(SWITCH);

/// Whether the counters count: `CMAC_AMD_W0_COUNTERS` set to an on word and an AMD card. The
/// environment is read once; the card is fixed once the host device is made.
#[inline]
pub fn on() -> bool {
    W0.on()
}

/// A count a lane keeps: adds only while [`on`].
///
/// ```ignore
/// static TWINS: amd_speed::w0::Counter = amd_speed::w0::Counter::new();
/// TWINS.add(1);                     // per draw: nothing unless w0::on()
/// let n = TWINS.take();             // at the lane's report line
/// ```
pub struct Counter(AtomicU64);

impl Counter {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// Adds `n` while [`on`].
    #[inline]
    pub fn add(&self, n: u64) {
        self.add_if(on(), n);
    }

    /// Adds `n` when `on` (the caller's own reading of [`on`], for a loop).
    #[inline]
    pub fn add_if(&self, on: bool, n: u64) {
        if on {
            self.0.fetch_add(n, Relaxed);
        }
    }

    /// The count, without resetting it.
    pub fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }

    /// The count since the last take, reset to 0.
    pub fn take(&self) -> u64 {
        self.0.swap(0, Relaxed)
    }
}

impl Default for Counter {
    fn default() -> Self {
        Self::new()
    }
}
