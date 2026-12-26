//! The AMD speed plan's `submission` lane (`research/speed-plan/exec/lanes.md` section 4, row 4):
//! its black-box codes 801-808 (overflow 851-858) (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.

/// p11-s3 counter: which carrier limit stopped each fold (black-box 801, `amd.carrier_limit`).
pub mod carrier_limit;

/// sc-barriers-13 counter: each copy queue signal's bytes by class, sent->ended and the graphics
/// queue's wait (black-box 802-804, `amd.copy_signal*`).
pub mod copy_signal;

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}
