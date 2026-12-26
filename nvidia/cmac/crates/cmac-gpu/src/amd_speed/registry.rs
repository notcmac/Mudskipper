//! The AMD speed plan's `registry` lane (`research/speed-plan/exec/lanes.md` section 4, row 1):
//! its black-box codes 970-974, 976-978 (spares 712-719, 737-739, 758-759, 933-939) (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.
//!
//! - sc-diagnostics-08 (2026-12-26): [`before_bb_stop`]. The black box's stop flushes the slot
//!   coalescer (`mudskipper_blackbox::slots::flush_global`), which made it (about 12 MB of atomic
//!   words, touched once) even when nothing used it, just to flush zero counts. With
//!   [`EXIT_SLOTS`] on an AMD card the flush leaves an unmade coalescer unmade. Off (the default,
//!   and always on another card) nothing here runs and the exit is today's, byte for byte.

/// sc-diagnostics-08's switch: the black box's exit flush leaves an unused slot coalescer unmade.
pub const EXIT_SLOTS: &str = "CMAC_AMD_BB_EXIT_SLOTS";

/// Black-box code 970 `RegistryExitSlots`: the stop's slot flush under [`EXIT_SLOTS`]. aux: 1 the
/// coalescer was never made (flush skipped), 0 it was made (flushed as before); p0 the bytes not
/// made (0 when made), p1..p3 0.
pub const EV_EXIT_SLOTS: u16 = 970;

/// The bytes the coalescer's tables take ([`mudskipper_blackbox::slots::SLOTS`] words of 8 and 4
/// bytes).
pub const COALESCER_BYTES: u64 = (mudskipper_blackbox::slots::SLOTS as u64) * 12;

/// What [`before_bb_stop`] does (pure): `None` while the switch is off, else the event's aux and
/// p0 for whether the coalescer was made.
pub const fn exit_slots_plan(on: bool, set_up: bool) -> Option<(u16, u64)> {
    match (on, set_up) {
        (false, _) => None,
        (true, true) => Some((0, 0)),
        (true, false) => Some((1, COALESCER_BYTES)),
    }
}

/// Just before the black box's stop (`crate::blackbox::stop`): under [`EXIT_SLOTS`] on an AMD
/// card, asks the stop's slot flush to leave an unmade coalescer unmade, says so in the log and
/// records event 970. Off: does nothing.
pub fn before_bb_stop() {
    let Some((aux, bytes)) = exit_slots_plan(
        super::switch(EXIT_SLOTS),
        mudskipper_blackbox::slots::global_set_up(),
    ) else {
        return;
    };
    mudskipper_blackbox::slots::set_exit_lazy(true);
    if aux == 1 {
        tracing::info!(bytes, "slots: coalescer never set up, flush skipped");
    }
    super::event(EV_EXIT_SLOTS, aux, [bytes, 0, 0, 0]);
}

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_slots_is_off_unless_asked_on_an_amd_card() {
        // Not an AMD card, asked or not: no plan, so the exit is today's.
        assert!(!super::super::on_for(true, false));
        assert_eq!(
            exit_slots_plan(super::super::on_for(true, false), false),
            None
        );
        assert_eq!(exit_slots_plan(false, true), None);
        // Unset, on any card: off, and the black box's flush stays today's.
        super::super::test_card(false, before_bb_stop);
        super::super::test_card(true, before_bb_stop);
        assert!(
            !mudskipper_blackbox::slots::exit_lazy(),
            "unset: the stop's flush is today's"
        );
        // On: skipped with the bytes when never made, flushed when made.
        assert_eq!(exit_slots_plan(true, false), Some((1, COALESCER_BYTES)));
        assert_eq!(exit_slots_plan(true, true), Some((0, 0)));
        assert_eq!(COALESCER_BYTES, 12 << 20);
        assert!(super::super::plan_code(EV_EXIT_SLOTS));
    }
}
