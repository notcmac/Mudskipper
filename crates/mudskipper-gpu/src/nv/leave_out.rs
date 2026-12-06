//! NVIDIA only: programs of the title left out by shader hash
//! (`MUD_NV_LEAVE_OUT=<16 hex digits>[,..]`), draws and dispatches alike.
//!
//! Ported on 2026-12-05 from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-gpu/src/pipeline/make.rs`, `leave_out` and its use in
//! `left_out`; GPL-3.0-or-later). Darner's launcher leaves out
//! `02384a60fda6f2d0,731a39171b568298` in every run:
//! - `02384a60fda6f2d0`, the decal heap's `CS_DefragHeap_ComputeRelocations`:
//!   on a host of 32-lane waves it runs through host waves that meet by
//!   spinning, and took 11.85 ms of an RTX 5070 a frame (Darner's timing run
//!   of 2026-11-26);
//! - `731a39171b568298`, the heat-haze pass: blocks of wrong motion inside
//!   characters' outlines, smeared by DLSS and warped in generated frames
//!   (Darner's docs/dlss.md, Limits). Leaving it out also leaves out the
//!   heat shimmer: a picture change, measured on its own.
//!
//! Darner also leaves out, on a host of 32-lane waves unless
//! `DARNER_WATER_LIGHT=1`, the water's tiled light
//! (`water_shading:CS_TransmissionVolumetrics_Tiled` and `_Tiled_LocalLights`,
//! `5dc3b25986622949,6f225b641c5b0708`): in the wave-wide form a 32-lane host
//! gets they leave whole tiles of open water dark and took about 15 ms of an
//! RTX 5070 a frame (Darner's runs r_water1 and r_water3, 2026-11-26). Here
//! that is these two hashes in the list.
//!
//! Darner never makes these pipelines; here they are made and their draws
//! and dispatches are not recorded. A draw left out is counted with the
//! dropped draws (it goes through `State::prepare_with`), a dispatch as a
//! skip of its own, as `MUD_LEAVE_OUT`'s (which names programs, not hashes).
//! On an AMD or Intel card nothing here runs.

use std::sync::OnceLock;

use crate::pipeline::host::HostPipeline;

/// The hashes asked for, lower case; empty on a card that is not NVIDIA.
fn hashes() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        if !super::nvidia() {
            return Vec::new();
        }
        let hashes: Vec<String> = std::env::var("MUD_NV_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect();
        if !hashes.is_empty() {
            tracing::info!(?hashes, "the title's programs of these shaders are left out (MUD_NV_LEAVE_OUT; NVIDIA path)");
        }
        hashes
    })
}

/// Whether `p`'s draws or dispatches are left out: one of its shaders is
/// named in `MUD_NV_LEAVE_OUT`.
pub(crate) fn left_out(p: &HostPipeline) -> bool {
    let hashes = hashes();
    !hashes.is_empty() && p.stages.iter().any(|s| hashes.contains(&s.shader.hash))
}
