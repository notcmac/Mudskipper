//! Darner's lighting as the NVIDIA path's lighting (`MUD_NV_LIGHTING=darner`).
//!
//! The user chose it on 2026-12-05 ("we liked this repo way of using
//! lighting"): the lighting of the Darner tree (`nvidia_support_and_lighting`).
//! Once in, it is not changed or removed unless the user asks.
//!
//! It runs beside this tree's own lighting (`crate::ambient`), never in place
//! of it in the code: both follow the same programs of the title, so on an
//! NVIDIA card with `MUD_NV_LIGHTING=darner` the draw code asks [`after`]
//! first, and this tree's stand-ins for those programs do not run. On an AMD
//! or Intel card [`on`] is false and nothing here runs.
//!
//! Which of this tree's roles Darner follows:
//! - the diffuse resolve (`CS_ScreenProbes_TemporalResolve*`, the `_CB`
//!   variant at its own place), the light visible surfaces send out
//!   (`CS_CacheScreenSpaceRadiance`), the air (`CS_AccumulateLocal...`) and
//!   the see-through volume (`CS_SpatialFilterAlpha`): Darner's estimate;
//! - the reflections' and this tree's other light stand-ins (ray misses,
//!   reflections by kind, secondary views, local lights): none, as in Darner
//!   (its reflection estimate is off by default): the title's own output;
//! - the laser and particle stand-ins, which are not lighting: this tree's,
//!   as before.

pub(crate) mod estimate;

use mudskipper_shader::ResourceType;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
};

use crate::host::HostList;

/// Whether Darner's lighting is the run's: an NVIDIA card and
/// `MUD_NV_LIGHTING=darner`. Read once.
pub(crate) fn on() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    super::nvidia()
        && *ON.get_or_init(|| {
            let on = std::env::var("MUD_NV_LIGHTING").is_ok_and(|v| v.trim().eq_ignore_ascii_case("darner"));
            if on {
                tracing::info!("lighting: Darner's (MUD_NV_LIGHTING=darner; NVIDIA path)");
            }
            on
        })
}

/// Larp's interior light on an AMD card (`MUD_AMD_LARP_LIGHT`; on by default
/// since the user's word on 2026-12-07, `0` or `off` turns it off). Larp's stand-in for the light rays find nothing for
/// (`nvidia/larp/crates/larp-gpu/src/light.rs`) is this module's estimate:
/// it was taken whole from [`estimate`] on 2026-12-06 and only its glue
/// differs (larp's views, heap and `LARP_LIGHT_*` names). So on an AMD card
/// this switch runs [`estimate`] for the light the title writes: the diffuse
/// resolve, the air and the see-through volume ([`amd_owns`]), with larp's
/// defaults (0.8 of the estimate, air bounded at 1; tuned by the same
/// `MUD_NV_DARNER_AMBIENT*` knobs). This tree's own stand-in still runs
/// beside it for everything larp leaves to the title or does not have:
/// its estimate's gather (the reflections' stand-ins read it), reflections,
/// sky misses, secondary views, lamps off screen, lasers and particles; only
/// its raise of the diffuse light, its air and its see-through bound are
/// left out (`crate::ambient`). With the title's rays on, nothing changes
/// (neither stand-in runs). Read once; the user's 2026-12-07 ask, AMD
/// engine only.
pub(crate) fn amd_larp() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    super::amd()
        && *ON.get_or_init(|| {
            let on = super::switch("MUD_AMD_LARP_LIGHT", true);
            if on {
                tracing::info!("lighting: larp's interior light stand-in (MUD_AMD_LARP_LIGHT, on by default; AMD card)");
            }
            on
        })
}

/// Whether larp's light ([`amd_larp`]) writes the light after the title's
/// programs this frame: this tree's stand-in then leaves its raise of the
/// diffuse light, its air and its see-through bound out
/// (`crate::ambient::after`). False on every card but AMD and with
/// `MUD_AMD_LARP_LIGHT=0`, at the cost of one load.
pub(crate) fn amd_owns() -> bool {
    amd_larp() && estimate::lights() && estimate::on(estimate::Role::Resolve)
}

/// On an AMD card with [`amd_larp`], after this tree's own stand-in ran for
/// the title's program of `role`: larp's estimate for it, where it is one of
/// the programs larp follows (the diffuse resolve, the surfaces' light, the
/// air, the see-through volume). Whether it recorded anything.
pub(crate) fn after_amd(
    list: &HostList,
    role: crate::ambient::Role,
    entry: impl Fn(ResourceType, (u8, u32)) -> Option<(D3D12_RESOURCE_DESC, D3D12_GPU_DESCRIPTOR_HANDLE)>,
) -> bool {
    use crate::ambient::Role as Ours;
    if !matches!(role, Ours::Resolve { .. } | Ours::Radiance | Ours::Air | Ours::Alpha) || !amd_owns() {
        return false;
    }
    after(list, role, entry).unwrap_or(false)
}

/// After a dispatch of the title's program of this tree's `role`, with the
/// program's tables bound: `entry` gives the view at a table place (its
/// resource and descriptor). `None`: not Darner's to follow, this tree's own
/// stand-in runs as before. `Some(recorded)` otherwise (false: the title's
/// own output stays).
pub(crate) fn after(
    list: &HostList,
    role: crate::ambient::Role,
    entry: impl Fn(ResourceType, (u8, u32)) -> Option<(D3D12_RESOURCE_DESC, D3D12_GPU_DESCRIPTOR_HANDLE)>,
) -> Option<bool> {
    use crate::ambient::Role as Ours;
    use estimate::Role as Darner;
    let (darner, at) = match role {
        Ours::Resolve { cb: false } => (Darner::Resolve, estimate::LIGHT),
        Ours::Resolve { cb: true } => (Darner::Resolve, crate::ambient::LIGHT_CB),
        Ours::Radiance => (Darner::Radiance, estimate::RADIANCE),
        Ours::Air => (Darner::Air, estimate::AIR),
        Ours::Alpha => (Darner::Alpha, estimate::ALPHA),
        Ours::Laser | Ours::Particle => return None,
        Ours::RayMiss | Ours::Secondary | Ours::Lights | Ours::Reflect(_) => return Some(false),
    };
    if !estimate::on(darner) {
        return Some(false);
    }
    let image = entry(ResourceType::Uav, at);
    let depth = match darner {
        Darner::Resolve => entry(ResourceType::Srv, estimate::DEPTH),
        _ => image,
    };
    let (Some((of, image)), Some((seen, depth))) = (image, depth) else {
        once("no stand-in for the indirect light: other tables");
        return Some(false);
    };
    // As Darner's draw code checks: R32_UINT holding R9G9B9E5 for the
    // resolve, R11G11B10_FLOAT otherwise; the air and the see-through light
    // are volumes; the depth is the image's size.
    let format = if darner == Darner::Resolve { 42 } else { 26 };
    let volume = of.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D;
    if of.Format.0 != format
        || (seen.Width, seen.Height) != (of.Width, of.Height)
        || volume != matches!(darner, Darner::Air | Darner::Alpha)
        || (!volume && of.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D)
    {
        once("no stand-in for the indirect light: another image");
        return Some(false);
    }
    let size = [of.Width as u32, of.Height];
    Some(estimate::after(list, darner, &estimate::Views {
        image,
        depth,
        size,
        slices: u32::from(of.DepthOrArraySize),
        depth_size: [seen.Width as u32, seen.Height],
    }))
}

/// A line once for each reason the estimate was not put in.
fn once(why: &'static str) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SAID: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    if SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(why) {
        tracing::info!(why, "Darner's lighting (MUD_NV_LIGHTING=darner)");
    }
}
