//! The AMD speed plan's `descriptors` lane (`research/speed-plan/exec/lanes.md` section 4, row 9):
//! its black-box codes 841-848 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! Codes used so far:
//! - 841 `amd.fill_sample_off` (sc-diagnostics-04): the frame heaps' 1-in-64 fill sample is off.
//!   aux = 0; p = [frame-heap fills held for a close and not counted (total), lists that held
//!   them (total), 0, 0]. Recorded at the first list and then at each power of two of the fills.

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
}
