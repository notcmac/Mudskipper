//! The title's screen probes left out while our indirect light is in their
//! place (docs/render-cost-plan.md 7.9, step R3b): `MUD_OUR_LIGHT` at 3.
//!
//! With ours written over the resolve's diffuse light every frame, what the
//! title's screen probes compute before their resolve (placing the probes,
//! choosing and binning their rays, tracing them, their missed rays, putting
//! the results in and filtering them) and the two final gathers that read
//! them run only at one resolve in [`every`]; at the others their dispatches
//! are left out, direct and indirect (`crate::draw`).
//!
//! What stays, every frame:
//! - **The resolve** (`CS_ScreenProbes_TemporalResolve*`): its other
//!   outputs feed the reflections' rays, the bent cones and the main
//!   temporal resolve's statistics (7.4), and its history goes on. Between
//!   refreshes it reads the gathers' last results (their own textures, not
//!   placed memory another pass may reuse) and keeps its outputs aligned
//!   with the frame; ours is written over its diffuse light after it.
//! - **`CS_CacheScreenSpaceRadiance`**: the screen's light ours bounces.
//! - **The irradiance cache, ray and shader binning shared with the other
//!   ray passes, and the shared ray resolves:** read beyond the probes.
//!
//! What goes stale between refreshes (at most `every - 1` resolves; twice
//! that for buffers the title alternates frame by frame): the resolve's
//! inputs from the gathers, the probes' light the see-through materials
//! read (`BLURTRANSMISSION`), and the cache cells the probes' rays ask for.
//! [`every`] is odd so that refreshes alternate between the title's
//! even and odd frames, and each of its alternating buffers is refreshed.
//!
//! The title's chain runs in full whenever ours did not write in place at
//! the resolve before (the switch just turned on, the stand-in's estimate
//! off, a table not found): nothing is left out unless ours is there.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::pipeline::host::HostPipeline;

/// The value of `MUD_OUR_LIGHT` that puts ours in place.
pub(crate) const IN_PLACE: u32 = 3;

/// The most resolves between refreshes the switch takes.
const EVERY_MOST: f32 = 15.0;

/// Whether the title's program `name` (as the recording prints it) is one
/// left out between refreshes: the screen probes' passes before their
/// resolve, their missed rays and the final gathers.
pub(crate) fn of_front(name: &str) -> bool {
    (name.starts_with("CS_ScreenProbes_") && !name.starts_with("CS_ScreenProbes_TemporalResolve"))
        || name.starts_with("CS_ScreenProbe_RayMiss")
        || name.starts_with("CS_FinalGather_")
}

/// The title's resolves seen while ours could be in place (counted at
/// [`resolved`]).
static RESOLVES: AtomicU64 = AtomicU64::new(0);
/// One more than the frame (`crate::frame::current`) at whose resolve ours
/// last wrote in place; 0: not since it was asked.
static WROTE: AtomicU64 = AtomicU64::new(0);

/// After the title's resolve and ours: whether ours wrote its light in
/// place of the title's.
pub(crate) fn resolved(wrote: bool) {
    RESOLVES.fetch_add(1, Relaxed);
    WROTE.store(if wrote { crate::frame::current() + 1 } else { 0 }, Relaxed);
}

/// The title's front end runs at one resolve in this many
/// (`MUD_OUR_LIGHT_EVERY`, rounded, 1 to 15): always odd, an even
/// number taken as the odd one above it; 1, every resolve (nothing left
/// out).
pub(crate) fn every() -> u64 {
    every_of(crate::live::OUR_LIGHT_EVERY.get())
}

fn every_of(v: f32) -> u64 {
    let n = if v.is_finite() { v.round().clamp(1.0, EVERY_MOST) as u64 } else { 1 };
    n | 1
}

/// What `MUD_OUR_LIGHT_EVERY` asks for at launch: 1 to 15 (rounded),
/// 5 when not set or not a number (step R3c, docs/render-cost-plan.md
/// 7.11; R3b's recording measured 5 at −1.4 ms net, 3 at −1.1).
pub(crate) fn every_at_start() -> f32 {
    parse_every(std::env::var("MUD_OUR_LIGHT_EVERY").ok().as_deref())
}

fn parse_every(set: Option<&str>) -> f32 {
    set.and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .map_or(5.0, |v| v.round().clamp(1.0, EVERY_MOST))
}

/// Whether a dispatch of the title's program `p` is left out now: ours in
/// place, `p` of the front end, and this not a refresh.
pub(crate) fn left_out(p: &HostPipeline) -> bool {
    if super::gi::view() != IN_PLACE {
        return false;
    }
    if !*p.probe_front.get_or_init(|| {
        let name = crate::host::costs::name_of(p);
        let front = of_front(&name);
        if front {
            tracing::info!(program = &*name, "left out between refreshes while ours is in place (MUD_OUR_LIGHT=3)");
        }
        front
    }) {
        return false;
    }
    skip_now(every(), RESOLVES.load(Relaxed), WROTE.load(Relaxed), crate::frame::current())
}

/// Whether the front end is left out before the next resolve, the
/// `resolves`-th: not at every `every`-th (a refresh), and only while ours
/// wrote in place at a resolve of this frame or the one or two before
/// (`wrote`, as [`WROTE`]).
fn skip_now(every: u64, resolves: u64, wrote: u64, frame: u64) -> bool {
    every > 1 && wrote != 0 && (frame + 1).saturating_sub(wrote) <= 2 && !resolves.is_multiple_of(every)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The front end, by the names R1's and R3a's recordings print; not
    /// the resolve, the screen's light, the cache, the shared binning and
    /// ray resolves, nor the air's gathers.
    #[test]
    fn the_front_end_is_the_probes_before_their_resolve_and_the_final_gathers() {
        for name in [
            "CS_ScreenProbes_ActivateProbes",
            "CS_ScreenProbes_ActivateRays",
            "CS_ScreenProbes_DownsampleDepthCoordMinMaxBuffer",
            "CS_ScreenProbes_EvaluateRayRequests_RayBinning",
            "CS_ScreenProbes_GenerateRayBins",
            "CS_ScreenProbes_GenerateShaderBins",
            "CS_ScreenProbes_Inject",
            "CS_ScreenProbes_PrefilterRadianceMips",
            "CS_ScreenProbes_RadianceSpatialFilter",
            "CS_ScreenProbes_ResponsivenessSpatialFilter",
            "CS_ScreenProbes_TraceRays_RayBinning_BVH_Mixed_ShaderBinning_WithFar",
            "CS_ScreenProbe_RayMiss",
            "CS_FinalGather_0_1_1_0",
            "CS_FinalGather_1_1_1_0",
        ] {
            assert!(of_front(name), "{name}");
        }
        for name in [
            "CS_ScreenProbes_TemporalResolve_ReflectiveCaustics",
            "CS_ScreenProbes_TemporalResolve_CB",
            "CS_CacheScreenSpaceRadiance",
            "CS_IrradianceCache_UpdateActivation",
            "CS_GenerateShaderBinOffsets",
            "CS_GenerateRayBinOffsets",
            "CS_ClearShaderBins",
            "CS_RaytracingResolve",
            "CS_DummyResolve",
            "CS_RayMiss",
            "CS_Gather_Classified_3",
            "CS_GatherRaymarchedLocalLightsClassified16",
            "VS_TiledLighting + TL_PS_PBR_MATERIAL_BLURTRANSMISSION",
        ] {
            assert!(!of_front(name), "{name}");
        }
    }

    /// Odd, 1 to 15; 3 unless asked.
    #[test]
    fn every_is_odd() {
        assert_eq!(every_of(1.0), 1);
        assert_eq!(every_of(2.0), 3);
        assert_eq!(every_of(3.0), 3);
        assert_eq!(every_of(4.4), 5);
        assert_eq!(every_of(0.0), 1);
        assert_eq!(every_of(-7.0), 1);
        assert_eq!(every_of(99.0), 15);
        assert_eq!(every_of(f32::NAN), 1);
        assert_eq!(parse_every(None), 5.0);
        assert_eq!(parse_every(Some(" 3 ")), 3.0);
        assert_eq!(parse_every(Some("40")), 15.0);
        assert_eq!(parse_every(Some("x")), 5.0);
    }

    /// One resolve in `every` refreshes, and the refreshes alternate
    /// between even and odd resolves.
    #[test]
    fn the_front_end_runs_one_resolve_in_every() {
        let ran: Vec<u64> = (0..15).filter(|&r| !skip_now(3, r, 10, 9)).collect();
        assert_eq!(ran, [0, 3, 6, 9, 12]);
        assert!(ran.windows(2).all(|w| w[0] % 2 != w[1] % 2));
        // 1: every resolve.
        assert!((0..10).all(|r| !skip_now(1, r, 10, 9)));
    }

    /// Nothing is left out unless ours wrote in place at a resolve of this
    /// frame or the two before.
    #[test]
    fn nothing_is_left_out_unless_ours_wrote_lately() {
        assert!(!skip_now(5, 1, 0, 0), "never wrote");
        assert!(skip_now(5, 1, 10, 9), "this frame");
        assert!(skip_now(5, 1, 10, 10), "the frame before");
        assert!(skip_now(5, 1, 10, 11), "two before");
        assert!(!skip_now(5, 1, 10, 12), "three before");
        assert!(skip_now(5, 1, 10, 3), "a frame counted before the write");
    }
}
