//! The AMD speed plan's `shader-replace` lane (`research/speed-plan/exec/lanes.md` section 4, row 11):
//! its black-box codes 772-779 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}

/// p08-a1: the multi-record mesh `ExecuteIndirect` micro-test (test code only, never in the exe;
/// `#[ignore]`, run by hand on an AMD card). It gates p08-s7 (`CMAC_AMD_EI_MERGE`).
#[cfg(test)]
mod ei_micro;
