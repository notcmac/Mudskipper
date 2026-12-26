//! The AMD speed plan's `pieces-host` lane (`research/speed-plan/exec/lanes.md` section 4, row 10):
//! its black-box codes 764-771 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! - [`sweep_split`]: sc-barriers-08, the sweep's sub-steps on the "prep places" hitch line (code 764).
//! - [`value_watch`]: sc-barriers-12, the memory value watcher's met wakes and arm->met time (code 765).

pub mod sweep_split;
pub mod value_watch;

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}
