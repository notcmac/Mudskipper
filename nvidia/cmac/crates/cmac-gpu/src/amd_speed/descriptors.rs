//! The AMD speed plan's `descriptors` lane (`research/speed-plan/exec/lanes.md` section 4, row 9):
//! its black-box codes 841-848 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 841 `amd.fill_sample_off` (sc-diagnostics-04): the frame heaps' 1-in-64 fill sample is off.
//!   aux = 0; p = [frame-heap fills held for a close and not counted (total), lists that held
//!   them (total), 0, 0]. Recorded at the first list and then at each power of two of the fills.
//! - 842 `amd.released_sweep` (sc-streaming-21): one heap's sparse pass over released targets.
//!   aux = 0; p = [slots asked under their lock, slots skipped by their bit, microseconds, slots
//!   made null]. Recorded every pass (every 2 s at most, once a heap); logged at powers of two.
//! - 843 `amd.slot_batch` (sc-barriers-11): one timed give-back of freed view slots to the
//!   title's pool. aux = 1 with `CMAC_AMD_SLOT_BATCH` on, 0 for the timer alone (W0 counters);
//!   p = [slots given back, locked looks skipped by the bit, nanoseconds, give-backs so far].
//!   Recorded each timed give-back; logged at powers of two.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// sc-diagnostics-04's black-box code: `amd.fill_sample_off`.
pub const FILL_SAMPLE_OFF_CODE: u16 = 841;

/// sc-diagnostics-04 (2026-12-26): `CMAC_AMD_FILL_SAMPLE_OFF` on an AMD card turns off the frame
/// heaps' 1-in-64 fill sample of `crate::fillclose` (the shared `FRAME_FILLS` add on every held
/// frame-heap fill, the copy at the close, the compare at the submission). The sample is a
/// read-only copy whose only result is a log line, so the picture does not change. Off by
/// default and on every other card: the sample runs as before. Unset it to turn the check back
/// on for a soak run; its counters are kept.
pub static FILL_SAMPLE_OFF: super::Switch = super::Switch::new("CMAC_AMD_FILL_SAMPLE_OFF");

/// Whether this held frame-heap fill is sampled: with the sample on (`off` false) one in
/// `one_in` of them, counted on `fills`, exactly as `crate::fillclose` did before the switch;
/// with it off, none, and `fills` is not touched.
#[inline]
pub(crate) fn sample_this(off: bool, fills: &AtomicU64, one_in: u64) -> bool {
    !off && fills.fetch_add(1, Relaxed).is_multiple_of(one_in)
}

/// With the sample off: frame-heap fills held for a close and not counted, and the lists that
/// held them. Added once a list (at its fills' run), not once a fill.
static UNCOUNTED: AtomicU64 = AtomicU64::new(0);
static LISTS: AtomicU64 = AtomicU64::new(0);

/// Whether a running total that went from `was` to `now` passed a power of two (or is the first).
fn passed_power_of_two(was: u64, now: u64) -> bool {
    now > was && (was == 0 || (was + 1..=now).any(u64::is_power_of_two))
}

/// With [`FILL_SAMPLE_OFF`] on, at a list's fills' run: its `n` frame-heap fills that were not
/// counted. Says so in the log and the black box at the first list and at each power of two of
/// the total ("frame fills sampling: off (fills F not counted)"). Nothing when `n` is 0.
pub(crate) fn fills_not_counted(n: u64) {
    if n == 0 {
        return;
    }
    let was = UNCOUNTED.fetch_add(n, Relaxed);
    let lists = LISTS.fetch_add(1, Relaxed) + 1;
    let now = was + n;
    if passed_power_of_two(was, now) {
        tracing::info!(
            fills = now,
            lists,
            "frame fills sampling: off (fills {now} not counted; CMAC_AMD_FILL_SAMPLE_OFF, said at powers of two)"
        );
        super::event(FILL_SAMPLE_OFF_CODE, 0, [now, lists, 0, 0]);
    }
}

/// sc-streaming-21's black-box code: `amd.released_sweep`.
pub const RELEASED_SWEEP_CODE: u16 = 842;

/// sc-streaming-21 (2026-12-26): `CMAC_AMD_SPARSE_SWEEP` on an AMD card makes the pass over
/// released render targets (`crate::descriptor::host::HostHeap::unmake_released`, on the
/// released-slots thread every 2 s at most) skip, with no lock, every title slot whose bit says it
/// keeps nothing, as `CMAC_REV5=sweep` does; the full pass takes each slot's lock to find that
/// out. A slot with nothing kept shows no released target, so the same slots are made null (unit
/// test `the_sparse_sweep_meets_the_slots_the_full_sweep_meets`) and the picture does not change.
/// Off by default and on every other card: the full pass, as before.
pub static SPARSE_SWEEP: super::Switch = super::Switch::new("CMAC_AMD_SPARSE_SWEEP");

/// What one heap's pass over released targets asked: slots asked under their lock, and slots
/// skipped by their bit with no lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepAsked {
    pub locked: u64,
    pub skipped: u64,
}

/// With [`SPARSE_SWEEP`] on: heaps' passes over released targets so far.
static SWEEPS: AtomicU64 = AtomicU64::new(0);

/// With [`SPARSE_SWEEP`] on, after one heap's pass over released targets: what it asked, how many
/// slots it made null, how long it took. A black-box event each pass (code 842
/// `amd.released_sweep`, p = [slots locked, slots skipped, microseconds, slots made null]), and
/// the log line "released sweep: slots locked N, skipped M, T ms" at the first pass and at each
/// power of two of the passes.
pub(crate) fn released_sweep(asked: SweepAsked, nulled: u32, took: std::time::Duration) {
    let passes = SWEEPS.fetch_add(1, Relaxed) + 1;
    let micros = took.as_micros().min(u128::from(u64::MAX)) as u64;
    super::event(RELEASED_SWEEP_CODE, 0, [asked.locked, asked.skipped, micros, u64::from(nulled)]);
    if passes.is_power_of_two() {
        let ms = micros as f64 / 1000.0;
        tracing::info!(
            locked = asked.locked,
            skipped = asked.skipped,
            nulled,
            passes,
            "released sweep: slots locked {}, skipped {}, {ms:.3} ms (CMAC_AMD_SPARSE_SWEEP, said at powers of two)",
            asked.locked,
            asked.skipped
        );
    }
}

/// sc-barriers-11's black-box code: `amd.slot_batch`.
pub const SLOT_BATCH_CODE: u16 = 843;

/// sc-barriers-11 (2026-12-26): `CMAC_AMD_SLOT_BATCH` on an AMD card makes the give-back of freed
/// view slots to the title's pool (`crate::slotfree` `finish_send`) ask each slot's "keeps a host
/// resource" by its bit, with no lock, and take the slot's lock only for a slot whose bit is set
/// ([`returning_look`]). `crate::texevents::slot_returning` runs just before on the same thread
/// and, for a slot it held, makes it null and lets its resource go, so the old locked look then
/// finds nothing (the duplicate null mirror the plan row names is already never made [read in
/// code]; what is left of it is this lock). The bit is written under the same lock the old look
/// takes, so a slot is made null exactly where it was (unit test
/// `the_bit_look_mirrors_the_slots_the_locked_look_mirrors`) and the picture does not change.
/// Off by default and on every other card: every slot is asked under its lock, as before.
pub static SLOT_BATCH: super::Switch = super::Switch::new("CMAC_AMD_SLOT_BATCH");

/// What the give-back did with one slot's host slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Returning {
    /// It keeps a host resource: made from its record (null), as before.
    Mirror,
    /// It keeps nothing, found under its lock (the old look).
    Nothing,
    /// It keeps nothing, found by its bit with no lock ([`SLOT_BATCH`] on).
    SkippedByBit,
}

/// The look `crate::descriptor` makes at a returning slot: with `batch` off, `keeps_locked`
/// alone, exactly as before (the bit is not read); with it on, the bit first, and the lock only
/// for a slot whose bit says it keeps something.
#[inline]
pub(crate) fn returning_look(
    batch: bool,
    keeps_bit: impl FnOnce() -> bool,
    keeps_locked: impl FnOnce() -> bool,
) -> Returning {
    if batch && !keeps_bit() {
        Returning::SkippedByBit
    } else if keeps_locked() {
        Returning::Mirror
    } else {
        Returning::Nothing
    }
}

/// Whether `finish_send` times its give-back: [`SLOT_BATCH`] on, or the W0 counters on (the
/// timer alone, the old look: the baseline the switch is judged against). Both off, and on every
/// other card: false, and nothing is timed or counted.
#[inline]
pub(crate) fn slot_batch_timed(batch: bool, w0: bool) -> bool {
    batch || w0
}

/// Timed give-backs so far, for the log line's powers of two.
static BATCHES: AtomicU64 = AtomicU64::new(0);
static FREES: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static MICROS: AtomicU64 = AtomicU64::new(0);

/// After one timed give-back of `frees` freed view slots (`crate::slotfree` `finish_send`), of
/// which `skipped` were found keeping nothing by their bit, in `took`. A black-box event each
/// give-back (code 843 `amd.slot_batch`, aux = 1 with [`SLOT_BATCH`] on, 0 for the timer alone;
/// p = [slots given back, locked looks skipped, nanoseconds, give-backs so far]), and the log line
/// "slot frees N, duplicate mirrors skipped M, finish_send T µs" (totals) at the first give-back
/// and at each power of two of them.
pub(crate) fn slot_batch(batch: bool, frees: u64, skipped: u64, took: std::time::Duration) {
    let nanos = took.as_nanos().min(u128::from(u64::MAX)) as u64;
    let batches = BATCHES.fetch_add(1, Relaxed) + 1;
    let all_frees = FREES.fetch_add(frees, Relaxed) + frees;
    let all_skipped = SKIPPED.fetch_add(skipped, Relaxed) + skipped;
    let all_micros = MICROS.fetch_add(nanos / 1000, Relaxed) + nanos / 1000;
    super::event(SLOT_BATCH_CODE, u16::from(batch), [frees, skipped, nanos, batches]);
    if batches.is_power_of_two() {
        tracing::info!(
            frees = all_frees,
            skipped = all_skipped,
            micros = all_micros,
            batches,
            batch,
            "slot frees {all_frees}, duplicate mirrors skipped {all_skipped}, finish_send {all_micros} µs \
             (in {batches} give-backs; CMAC_AMD_SLOT_BATCH {}, said at powers of two)",
            if batch { "on" } else { "off, timer only" }
        );
    }
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The off path (switch unset, or another card than AMD's): every held frame-heap fill is
    /// counted and one in 64 is sampled, the first included, as before the switch.
    #[test]
    fn with_the_switch_off_every_fill_is_counted_and_one_in_64_sampled() {
        let fills = AtomicU64::new(0);
        let sampled: Vec<u64> = (0..200u64).filter(|_| sample_this(false, &fills, 64)).collect();
        assert_eq!(sampled.len(), 4, "fills 0, 64, 128 and 192");
        assert_eq!(fills.load(Relaxed), 200, "the shared counter counts every fill");
    }

    #[test]
    fn with_the_switch_on_nothing_is_sampled_or_counted() {
        let fills = AtomicU64::new(7);
        assert!((0..200).all(|_| !sample_this(true, &fills, 64)));
        assert_eq!(fills.load(Relaxed), 7, "the shared counter is not touched");
    }

    #[test]
    fn the_switch_is_off_unset_and_on_another_card() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                // Never set in the tests.
                assert!(!FILL_SAMPLE_OFF.on());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the sample stays on");
        assert_eq!(FILL_SAMPLE_OFF.name(), "CMAC_AMD_FILL_SAMPLE_OFF");
        assert!(crate::amd_speed::plan_code(FILL_SAMPLE_OFF_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(FILL_SAMPLE_OFF_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(848),
            "the lane's own range"
        );
    }

    #[test]
    fn said_at_the_first_list_and_at_powers_of_two() {
        assert!(passed_power_of_two(0, 3));
        assert!(passed_power_of_two(3, 4));
        assert!(!passed_power_of_two(4, 7));
        assert!(passed_power_of_two(7, 9));
        assert!(passed_power_of_two(9, 40));
        assert!(!passed_power_of_two(40, 40));
    }

    /// sc-streaming-21: unset, or on another card than AMD's, the pass over released targets is
    /// the full one it was (`descriptor::host` tests the slots met are the same either way).
    #[test]
    fn the_sparse_sweep_is_off_unset_and_on_another_card() {
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || {
                // Never set in the tests.
                assert!(!SPARSE_SWEEP.on());
            });
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the full pass");
        assert_eq!(SPARSE_SWEEP.name(), "CMAC_AMD_SPARSE_SWEEP");
        assert!(crate::amd_speed::plan_code(RELEASED_SWEEP_CODE));
        assert_ne!(RELEASED_SWEEP_CODE, FILL_SAMPLE_OFF_CODE);
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(RELEASED_SWEEP_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(841),
            "the lane's own range"
        );
    }

    /// sc-barriers-11, the off path (switch unset, or another card): the look is the locked one
    /// alone, the bit is never read, and every slot is mirrored or left exactly as before.
    #[test]
    fn with_the_slot_batch_off_the_look_is_the_locked_one() {
        for locked in [false, true] {
            let mut bit_read = false;
            let mut lock_taken = false;
            let look = returning_look(
                false,
                || {
                    bit_read = true;
                    !locked
                },
                || {
                    lock_taken = true;
                    locked
                },
            );
            assert_eq!(look, if locked { Returning::Mirror } else { Returning::Nothing });
            assert!(!bit_read, "the bit is not read with the switch off");
            assert!(lock_taken, "every slot is asked under its lock");
        }
        assert!(!slot_batch_timed(false, false), "nothing timed or counted with both off");
        for amd in [false, true] {
            crate::amd_speed::test_card(amd, || assert!(!SLOT_BATCH.on()));
        }
        assert!(!crate::amd_speed::on_for(true, false), "set, on another card: the locked look");
        assert_eq!(SLOT_BATCH.name(), "CMAC_AMD_SLOT_BATCH");
    }

    #[test]
    fn with_the_slot_batch_on_a_clear_bit_takes_no_lock() {
        let mut lock_taken = false;
        assert_eq!(
            returning_look(true, || false, || {
                lock_taken = true;
                true
            }),
            Returning::SkippedByBit
        );
        assert!(!lock_taken);
        assert_eq!(returning_look(true, || true, || true), Returning::Mirror);
        assert_eq!(returning_look(true, || true, || false), Returning::Nothing);
        assert!(slot_batch_timed(true, false) && slot_batch_timed(false, true));
        assert!(crate::amd_speed::plan_code(SLOT_BATCH_CODE));
        assert!(![FILL_SAMPLE_OFF_CODE, RELEASED_SWEEP_CODE].contains(&SLOT_BATCH_CODE));
        assert_eq!(
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(SLOT_BATCH_CODE),
            mudskipper_blackbox::schema::reserved_events::speed_plan_lane(848),
            "the lane's own range"
        );
    }
}
