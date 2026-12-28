//! The AMD speed plan's `submission` lane (`research/speed-plan/exec/lanes.md` section 4, row 4):
//! its black-box codes 801-808 (overflow 851-858) (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`]. Empty at the registry's step 0 (2026-12-26): the lane adds its logic here.

/// p11-s3 counter: which carrier limit stopped each fold (black-box 801, `amd.carrier_limit`).
pub mod carrier_limit;

/// p11-s3 (= p13-a4): the carrier limits raised by `CMAC_AMD_CARRIER_LIMITS` on AMD (black-box
/// 855, `amd.carrier_limits`).
pub mod carrier_raise;

/// sc-barriers-13 counter: each copy queue signal's bytes by class, sent->ended and the graphics
/// queue's wait (black-box 802-804, `amd.copy_signal*`).
pub mod copy_signal;

/// p11-s4 (= p09-a3 = p13-a5 fold): fewer barrier-only host lists by `CMAC_AMD_FOLD_BARRIER_LISTS`
/// on AMD (black-box 857, `amd.barrier_list_folded`).
pub mod fold_lists;

/// p07-s1 counter: the card's pipeline statistics per render phase and per list stretch, with the
/// `OPTIONS9` mesh-statistics check (black-box 808 and 851, `amd.w0.pipe_stats*`).
pub mod pipe_stats;

/// p11-s1 counter (merged with p11-a1): the title's submission boundaries by cause, the joinable
/// count J and the fence-reader audit (black-box 805-807, `amd.w0.submit_splits*`,
/// `amd.w0.fence_readers`).
pub mod submit_splits;

/// p14-a1 counter: copy queue timestamps (sent->started, started->ended), the title's ECL split,
/// its fence waits and the pacer's holds (black-box 852-854, `amd.w0.copy_times`,
/// `amd.w0.ecl_split`, `amd.w0.title_waits`).
pub mod syncs;

/// sc-barriers-06: the title thread's pins scratch and small barrier packets reused by
/// `CMAC_AMD_THIN_REUSE` on AMD, and their counter (black-box 856, `amd.thin_reuse`).
pub mod thin_reuse;

/// sc-barriers-04 (F0044): the copy queue's upload mark waits counted, and scoped to the buffers
/// they guard by `CMAC_AMD_UPLOAD_MARK_SCOPED` on AMD (black-box 858, `amd.upload_mark`).
pub mod upload_mark;

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}
