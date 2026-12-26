//! The AMD speed plan's `pieces-host` lane (`research/speed-plan/exec/lanes.md` section 4, row 10):
//! its black-box codes 764-771 (`mudskipper_blackbox::schema::reserved_events`), recorded through
//! [`super::event`]; its switches through [`super::switch`] or [`super::Switch`], its counters behind
//! [`super::w0::on`].
//!
//! - [`sweep_split`]: sc-barriers-08, the sweep's sub-steps on the "prep places" hitch line (code 764).
//! - [`value_watch`]: sc-barriers-12, the memory value watcher's met wakes and arm->met time (code 765).
//! - [`whole_first_fit`]: sc-diagnostics-06, first fit with no chunk counts on streamed geometry's
//!   buffers committed whole (`CMAC_AMD_WHOLE_FIRST_FIT`, code 766).
//! - [`card_clock_off`]: sc-barriers-21, the card's clock left out for an optional Potato A/B
//!   (`CMAC_AMD_CARD_CLOCK_OFF`, code 767).
//! - [`tiles_first`]: sc-cpu-01, the map-only tile sends first in a folded graphics submission's
//!   preparing (`CMAC_AMD_TILES_FIRST`, code 768).
//! - [`warp_passes_late`]: sc-diagnostics-07, the native camera-warp passes made after the world
//!   shows, off the title's hold, with Frame Warp off (`CMAC_AMD_WARP_PASSES_LATE`, code 769).
//! - [`make_unlocked`]: sc-streaming-06, a new large geometry buffer made with the pieces' lock let
//!   go, and one spare made ahead on a worker (`CMAC_AMD_PIECES_MAKE_UNLOCKED`, code 770).
//! - [`pieces_lock`]: sc-barriers-17, the pieces' lock's waits measured, and the address lookups on
//!   a read lock (`CMAC_AMD_PIECES_RWLOCK`, code 771).
//! - [`remap_wait`]: sc-streaming-11, title memory's mapping changes' wait for reads in place
//!   measured, and waited for with the mapping table let go (`CMAC_AMD_REMAP_WAIT_UNLOCKED`; no
//!   code left: the meta `amd.remap_wait`, a spare code asked for).

pub mod card_clock_off;
pub mod make_unlocked;
pub mod pieces_lock;
pub mod remap_wait;
pub mod sweep_split;
pub mod tiles_first;
pub mod value_watch;
pub mod warp_passes_late;
pub mod whole_first_fit;

/// This lane's rows on the `CMAC_CARD_TIMES` costs line ([`super::card_rows`]): none yet.
pub fn card_rows(_frames: f64, _rows: &mut Vec<super::CardRow>) {}
