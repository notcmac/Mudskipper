//! A stand-in for the indirect light the title traces rays for.
//!
//! With the ray-tracing structure builder off (`crate::pipeline::builder_runs`)
//! the title's rays find nothing. Its program that resolves the diffuse light
//! of its screen probes (`CS_ScreenProbes_TemporalResolve_*`) then leaves the
//! sky's light outdoors, nothing indoors (walls are black where no lamp or
//! sun reaches) and, in blocks of the picture's tiles, what the probes'
//! memory held. Right after that program the light is raised where the
//! title's is missing and bounded where it stands out (below).
//!
//! That a stand-in can be put there, and in which of the program's images,
//! is beloooo's find (VIctory-Belobug-AMD, 06031237, 4f45ab88, cd9f78ce,
//! GPL-3.0-or-later), which puts a constant there, shaded in creases from the
//! scene's depth. The estimate here is worked out from the frame instead, so
//! it follows the hour, the room and its lamps by itself: the light the
//! visible surfaces send out (the title keeps it for its own screen traces:
//! `CS_CacheScreenSpaceRadiance`, the frame before) is averaged in 64x36
//! cells, and every point gets the mean of the cells weighted by the share of
//! its surroundings they cover, as a directional value (first-order harmonics
//! at 160x90 points, taken between them by depth).
//!
//! What it assumes: what is not on screen sends out what is (with a slow
//! mean of the last seconds, so that turning into a dark corner is not black
//! at once). No occlusion but the creases'.
//!
//! Bright regions light their surroundings, not the whole view. At night a
//! lit sign or sculpture coming into view is tens of times brighter than
//! the street; counted in full it lifted the light everywhere, and the slow
//! mean let it sink back ("pumping"). So no cell counts for more than the
//! tenth brightest of the cells or four times the middle one, whichever is
//! more; what it has above that lights only points near it (weighted by
//! closeness on top of the share of the surroundings). And rises are slow:
//! the slow mean follows rises four times slower than falls, and while the
//! cells as they are now are brighter than it, they are scaled down to it,
//! so the light rises as the slow mean does and falls at once.
//!
//! That fails when the screen shows little of what lights the place: out of
//! doors, looking down at the road, the screen is dark asphalt and the
//! estimate falls to a fraction of the sky's light, which the title's probes
//! hold whichever way the camera looks. So the estimate never darkens what
//! the title computed; its own light decides. Each frame its resolve's
//! output is tallied at the 160x90 points (four places each, not the sky,
//! not the magenta garbage) and its median taken: the title's typical light
//! (0 indoors, where it leaves black; the sky's light out of doors). Then:
//! - bound: what it left counts up to `most` (4) times the estimate or its
//!   typical light, whichever is more. Only what stands out of both is
//!   garbage (blocks of other memory); out of doors nothing it computed is
//!   bounded by a view that changed.
//! - raise: by the share of the estimate its typical light does not give
//!   (indoors all of it, as before), and at pixels far below its typical
//!   light (blocks it left black). Out of doors the sky's light already
//!   there is not raised.
//! - for `fresh` seconds after a jump of the light around (below), its
//!   typical light counts for nothing at first, as its history holds the
//!   place before.
//!
//! Indoors the typical light is 0 and all is as the estimate alone made it.
//! The reflections and the air use it too (below).
//!
//! `MUD_AMBIENT`:
//! - unset or `0`/`off`: the title's own output.
//! - a number: that share of the estimate (1: all of it).
//! - `constant:<level>`: the constant, as beloooo's fork has it.
//!
//! `MUD_AMBIENT_SHADE=<strength>,<radius in metres>` sets the creases.
//!
//! The air of a room is lit by the same probes: without rays they hold the
//! sky's light indoors too, a brown veil at sunset. `MUD_AMBIENT_AIR`
//! bounds what the air scatters by a multiple of the light around, or of the
//! title's typical light if that is more.
//!
//! Reflections. The light surfaces reflect is one image of the picture's
//! size (R9G9B9E5): the probes' resolve writes it for rough surfaces, then
//! the title traces reflection rays for smooth ones (`CS_RayPrePass_Opaque_SSR`,
//! `CS_RaytraceVBuffer_*`, `CS_RaytracingResolve` for the hits, `CS_RayMiss`
//! and `CS_ResolveScreenSpace`), filters them (`CS_SpatialFilter*`) and
//! resolves them over time (`CS_TemporalResolve2_Opaque_FrameStatistics`),
//! which writes that image; it is copied to the one lighting reads and kept
//! for the next frame. Without rays every miss is the sky's light: indoors a
//! wooden floor shows a bright, speckled blue-white sky. Right after that
//! resolve, `MUD_REFLECT_STANDIN=<share>` bounds what each pixel
//! reflects by a multiple (`MUD_REFLECT_STANDIN_MOST`, 2) of the light
//! that comes from the reflected direction, by the same estimate as above
//! (its harmonics taken in that direction instead of the normal's), except
//! the share of that direction where the sky is seen (cells at the far
//! plane; for directions back towards the eye, by bands of height of the
//! whole view), where the title's value stays. A view out of doors keeps the
//! title's reflections altogether: one with sky in more than a few
//! hundredths of it, or, whichever way the camera looks, one where the
//! title's typical diffuse light (above) is a fair part of the light the
//! screen shows (from a tenth to a quarter of the cells' slow mean; 1.40
//! by day in capture-3, 0.40 at night in capture-1, about 0 indoors, where
//! it leaves black). Looking down at the road has no sky in the view, but
//! the title's light is still the sky's. Nor is the bound ever below `most`
//! times the typical light. `MUD_REFLECT_STANDIN_LEAST`
//! (0) raises what is darker than that share of the estimate. It needs the
//! estimate (`MUD_AMBIENT=<share>`, not a constant) and is off while
//! the builder runs.
//!
//! Out of doors only where the title's light is the sky's
//! (`MUD_REFLECT_SKYLIT`, on). Glowing eyes in cutscenes (capture-1 of
//! D:, a dim, warm room with a window): eyes are lit in the title's tiled
//! lighting by their own material program
//! (`TL_PS_NoDir_PBR_MATERIAL_EYE_WETNESS`, list 200) and then
//! `PS_SSSResolve`; the first reads, at its pixel, the reflections the
//! lighting reads (#2335, copied from the resolve's #2930) and the diffuse
//! light (#2345). The eye is smooth, so its reflection is a traced ray's,
//! and without rays a miss: the resolve left (3.56, 8.44, 21.6) at the left
//! eye, the sky, while the diffuse light there was a warm (0.13, 0.11,
//! 0.09). The bound above did not act: the title's typical light was 0.094
//! against a screen's slow mean of 0.245 (ratio 0.38: its screen traces find
//! the lamp-lit room), so the view counted as out of doors. A view's own
//! light against the screen's does not tell a lit room from out of doors;
//! against the sky it does: out of doors the title's probes' rays that miss
//! see the sky, so their light is a fair part of its sky probe's (the cube
//! `CS_RayMiss` samples, at `SKY_PROBE` of the resolve's table; its robust
//! mean over all directions). Capture-2 (street at sunset): 0.75 against a
//! probe of 1.64, 0.46; the cutscene: 0.094 against 50.4, 0.0019. So both
//! "out of doors" rules (sky in the view, the title's light) count only by
//! that share (from 0.02 to 0.06: `sky_lit` in the passes). In the cutscene
//! the eye's reflection is bounded to (0.22, 0.52, 1.34), its lit value
//! goes from (0.30, 0.37, 0.84) to (0.11, 0.10, 0.11), and the street at
//! sunset is as before (the replayer's `--reflect 1` and `1,2,0,1,0`). The
//! direction's own share of sky (the window) still keeps the title's value.
//! `0` or `off` (and the overlay's "Reflections: sky-lit test") gives the
//! rules as before; with no probe found in the table the test is left out.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

/// Which surface's reflections a resolve writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReflectTarget {
    /// Opaque smooth surfaces (`MUD_REFLECT_STANDIN`).
    Opaque,
    /// Glass and alpha surfaces (`MUD_REFLECT_GLASS`).
    Glass,
    /// Water surface (`MUD_REFLECT_WATER`).
    Water,
}

/// Which reflection resolve variant a pipeline is, and where its reflections
/// image and depth sit in the compute tables.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ReflectKind {
    pub(crate) target: ReflectTarget,
    /// Candidate `(root parameter, dwords into table)` places for the
    /// reflections image (the same image twice, the second if the first is not
    /// read).
    pub(crate) slots: [(u8, u32); 2],
    /// Where the surface's depth SRV sits in the compute table.
    pub(crate) depth: (u8, u32),
}

/// Programs of the title the stand-in follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    /// Resolves the diffuse light (`CS_ScreenProbes_TemporalResolve*`;
    /// `cb`: checkerboard `_CB` variant, whose diffuse output is at `(1, 184)`
    /// instead of `(1, 176)`).
    Resolve { cb: bool },
    /// Keeps the light visible surfaces send out.
    Radiance,
    /// Adds the lamps' light to what the air scatters (the last program
    /// that writes that volume before it is summed up along the view).
    Air,
    /// Spatially filters the alpha light froxels (`CS_SpatialFilterAlpha`,
    /// 32x16x64 R11G11B10F read by glass, smoke, particles, air and water
    /// volumetrics): bounded indoors by `MUD_AMBIENT_ALPHA`.
    Alpha,
    /// Samples the title's sky probe cube (`CS_RayMiss`, `SKY_PROBE` at
    /// `(0, 832)`) and optionally bounds missed reflection rays in-place at
    /// half-res `(1, 104)` before spatial/temporal denoising using the ray's
    /// own packed direction (`MUD_REFLECT_RAYMISS`).
    RayMiss,
    /// Resolves reflections over time (opaque, glass, or water, run
    /// indirectly): `MUD_REFLECT_STANDIN`, `MUD_REFLECT_GLASS`, and
    /// `MUD_REFLECT_WATER`.
    Reflect(ReflectKind),
    /// Secondary views where screen probes do not run (`CS_ApplyProbeIrradiance`:
    /// pause menu, wardrobe, mirrors): `MUD_AMBIENT_SECONDARY`.
    Secondary,
    /// Captures nearby off-screen local lights from the title's uploaded light
    /// list (`CS_ShadowTileBalanceRTCost`, `(0, 88)` + `(0, 104)` + `(1, 32)`)
    /// so behind-camera lamps and neon signs contribute to the ambient estimate
    /// (`MUD_AMBIENT_LIGHTS`).
    Lights,
    /// Depth-buffer ray march for laser sights after
    /// `CS_LaserLightShadowRaytracing` (`MUD_LASER_DEPTH`).
    Laser,
    /// Depth-buffer collision stand-in for GPU particles after
    /// `CS_CollisionRaytraced` (`MUD_PARTICLE_DEPTH`).
    Particle,
}

impl Role {
    pub(crate) const fn is_reflect(self) -> bool {
        matches!(self, Self::Reflect(_))
    }

    /// Where the title's 288-byte view constants SRV sits in the compute table
    /// for roles that reconstruct view-space positions from depth.
    pub(crate) const fn view_slot(self) -> Option<(u8, u32)> {
        match self {
            Self::Resolve { .. } => Some(VIEW_RESOLVE),
            Self::Reflect(_) => Some(VIEW_REFLECT),
            Self::RayMiss => Some(VIEW_RAYMISS),
            Self::Secondary => Some(VIEW_SECONDARY),
            Self::Lights => Some(VIEW_LIGHTS),
            Self::Radiance | Self::Air | Self::Alpha | Self::Laser | Self::Particle => None,
        }
    }
}

/// The program's part in this, by its name in the container.
pub(crate) fn role(container: &[u8]) -> Option<Role> {
    let has = |name: &[u8]| container.windows(name.len()).any(|w| w == name);
    if has(b"CS_ScreenProbes_TemporalResolve_CB") {
        Some(Role::Resolve { cb: true })
    } else if has(b"CS_ScreenProbes_TemporalResolve") {
        Some(Role::Resolve { cb: false })
    } else if has(b"CS_CacheScreenSpaceRadiance") {
        Some(Role::Radiance)
    } else if has(b"CS_AccumulateLocalLightInscatteringVolume") {
        Some(Role::Air)
    } else if has(b"CS_SpatialFilterAlpha") {
        Some(Role::Alpha)
    } else if has(b"CS_RayMiss") && !has(b"CS_RayMiss_Volumetrics") {
        Some(Role::RayMiss)
    } else if has(b"CS_ApplyProbeIrradiance") {
        Some(Role::Secondary)
    } else if has(b"CS_ShadowTileBalanceRTCost") {
        Some(Role::Lights)
    } else if has(b"CS_LaserLightShadowRaytracing") {
        Some(Role::Laser)
    } else if has(b"CS_CollisionRaytraced") {
        Some(Role::Particle)
    } else if has(b"CS_TemporalResolve2_Opaque") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED, depth: REFLECT_DEPTH }))
    } else if has(b"CS_TemporalResolve1_Opaque") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_1, depth: REFLECT_DEPTH }))
    } else if has(b"CS_TemporalResolveOpaque") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_PLAIN, depth: REFLECT_DEPTH }))
    } else if has(b"CS_TemporalResolve1_Alpha") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Glass, slots: REFLECTED_1, depth: REFLECT_DEPTH }))
    } else if has(b"CS_TemporalResolve2_Water") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED, depth: WATER_DEPTH }))
    } else if has(b"CS_TemporalResolve1_Water") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED_1, depth: WATER_DEPTH }))
    } else if has(b"CS_TemporalResolveWater") {
        Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED_WATER_PLAIN, depth: WATER_DEPTH }))
    } else {
        None
    }
}

/// Where the resolve writes the diffuse light (R9G9B9E5 as 32-bit integers)
/// and reads the scene's depth, and where the other writes the light of
/// visible surfaces: root parameter and place in its table, in dwords.
pub(crate) const LIGHT: (u8, u32) = (1, 176);
/// Diffuse light output of the checkerboard `_CB` resolve variants (their
/// `(1, 176)` holds another image).
pub(crate) const LIGHT_CB: (u8, u32) = (1, 184);
/// Current-frame pre-temporal diffuse probe radiance SRV (`R9G9B9E5`,
/// `lower_bound: 365`) read by `CS_ScreenProbes_TemporalResolve*` before
/// blending with previous frame's temporal history (`#2356`, which carries our
/// own `raise` output from the previous frame). Tallying this instead of
/// `LIGHT` breaks the `raise -> history -> tally` feedback loop that made
/// brightly lit interiors look outdoors/sky-lit to the reflection bounds.
pub(crate) const RAW_LIGHT: (u8, u32) = (1, 120);
pub(crate) const RAW_LIGHT_CB: (u8, u32) = (1, 128);
/// (The depth plane's view: at (0, 464) the title has its stencil's, which
/// read as depth put every point at the far plane: no normals, creases or
/// places, until 2026-11-28.)
pub(crate) const DEPTH: (u8, u32) = (0, 688);
pub(crate) const RADIANCE: (u8, u32) = (1, 16);
/// Where the light the air scatters is.
pub(crate) const AIR: (u8, u32) = (1, 32);
/// Where `CS_SpatialFilterAlpha` writes the filtered alpha light froxels
/// (32x16x64, R11G11B10F; also becomes next frame's history).
pub(crate) const ALPHA: (u8, u32) = (1, 24);
/// Where the reflections' resolve writes them (R9G9B9E5 as 32-bit integers,
/// the picture's size; the same image twice, the second if the first is not
/// read) and where it reads the scene's depth (capture-2, list 218).
pub(crate) const REFLECTED: [(u8, u32); 2] = [(1, 128), (1, 144)];
pub(crate) const REFLECTED_1: [(u8, u32); 2] = [(1, 136), (1, 152)];
pub(crate) const REFLECTED_PLAIN: [(u8, u32); 2] = [(1, 120), (1, 136)];
pub(crate) const REFLECTED_WATER_PLAIN: [(u8, u32); 2] = [(1, 80), (1, 88)];
pub(crate) const REFLECT_DEPTH: (u8, u32) = (0, 752);
/// Where the water reflection resolves read the water surface's depth
/// (R32_FLOAT, `lower_bound: 395`, capture-2 list 213).
pub(crate) const WATER_DEPTH: (u8, u32) = (1, 32);
/// Where the reflections' resolve has the title's sky probe (a cube,
/// R9G9B9E5; the program for the rays that miss, `CS_RayMiss`, reads it at
/// the same place of its table): capture-1 of D:, list 189, #3156.
pub(crate) const SKY_PROBE: (u8, u32) = (0, 832);
/// Where the title's 288-byte view constants raw buffer SRV sits in table 1.
pub(crate) const VIEW_RESOLVE: (u8, u32) = (1, 0);
pub(crate) const VIEW_REFLECT: (u8, u32) = (1, 8);
pub(crate) const VIEW_RAYMISS: (u8, u32) = (1, 64);
pub(crate) const VIEW_SECONDARY: (u8, u32) = (1, 16);
pub(crate) const VIEW_LIGHTS: (u8, u32) = (1, 32);
/// `CS_RayMiss` half-resolution reflection buffers (1280x720): packed ray
/// metadata/direction (`R32_UINT`), half-res depth (`R32_FLOAT`), and missed
/// ray radiance output (`R11G11B10_FLOAT`).
pub(crate) const RAYMISS_META: (u8, u32) = (1, 88);
pub(crate) const RAYMISS_DEPTH: (u8, u32) = (1, 96);
pub(crate) const RAYMISS_OUT: (u8, u32) = (1, 104);
/// `CS_ApplyProbeIrradiance` (secondary views: pause menu, wardrobe, mirrors):
/// packed `R9G9B9E5` (`R32_UINT`) output at `(1, 32)` or float RGB output at
/// `(1, 24)`.
pub(crate) const SECONDARY_U32: (u8, u32) = (1, 32);
pub(crate) const SECONDARY_F32: (u8, u32) = (1, 24);
/// `CS_ShadowTileBalanceRTCost` uploaded local light buffers: 384 x 512 B
/// light descriptors at `(0, 88)` and 384 x 16 B linear RGB+luma colors at
/// `(0, 104)`.
pub(crate) const LIGHT_LIST: (u8, u32) = (0, 88);
pub(crate) const LIGHT_COLORS: (u8, u32) = (0, 104);
/// `CS_LaserLightShadowRaytracing` bindings: 512 B laser/light descriptors at
/// `(0, 40)`, active laser bitmask (`Buffer<uint>`) at `(1, 0)`, and 8 B hit
/// distance output UAV at `(1, 16)`.
pub(crate) const LASER_LIST: (u8, u32) = (0, 40);
pub(crate) const LASER_MASK: (u8, u32) = (1, 0);
pub(crate) const LASER_OUT: (u8, u32) = (1, 16);
/// `CS_CollisionRaytraced` bindings: active particle count (`Buffer<uint>`) at
/// `(1, 16)`, 12 B emitter descriptor table at `(1, 40)`, and 96 B particle
/// state UAV at `(1, 80)`.
pub(crate) const PARTICLE_COUNTS: (u8, u32) = (1, 16);
pub(crate) const PARTICLE_EMITTERS: (u8, u32) = (1, 40);
pub(crate) const PARTICLE_STATE: (u8, u32) = (1, 80);
/// Fallback `[near, tan_y]` when `MUD_AMBIENT_CAMERA` is off or a view's
/// constants cannot be read.
pub(crate) const FALLBACK_CAMERA: [f32; 2] = [0.1, 0.45];

/// Full camera frame decoded from the title's 288-byte view constants buffer
/// (basis vectors, world camera position solved from frustum planes 0..2, and
/// perspective parameters). Mirrors `decode_view288` in `SOURCE_EXT`.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
struct CameraFrame {
    pos: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    tan_x: f32,
    tan_y: f32,
    near: f32,
    far: f32,
}

#[cfg(test)]
fn camera_frame_from_view(bytes: &[u8]) -> Option<CameraFrame> {
    if bytes.len() < 224 {
        return None;
    }
    let _ = camera_from_view(bytes)?;
    let w = |i: usize| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    let tan_x = w(0);
    let tan_y = w(1);
    let near = w(13);
    let far = w(14);
    let norm = |v: [f32; 3]| -> Option<[f32; 3]> {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (len.is_finite() && len > 1e-4).then(|| [v[0] / len, v[1] / len, v[2] / len])
    };
    let right = norm([w(4) / tan_x, w(7) / tan_x, w(10) / tan_x])?;
    let up = norm([w(5) / tan_y, w(8) / tan_y, w(11) / tan_y])?;
    let forward = norm([w(6), w(9), w(12)])?;
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let p = |base: usize| ([w(base), w(base + 1), w(base + 2)], w(base + 3));
    let (n0, d0) = p(40);
    let (n1, d1) = p(44);
    let (n2, d2) = p(48);
    let (n3, d3) = p(52);
    let c12 = cross(n1, n2);
    let c20 = cross(n2, n0);
    let c01 = cross(n0, n1);
    let det = dot(n0, c12);
    if !det.is_finite() || det.abs() < 1e-6 {
        return None;
    }
    let pos = [
        (-d0 * c12[0] - d1 * c20[0] - d2 * c01[0]) / det,
        (-d0 * c12[1] - d1 * c20[1] - d2 * c01[1]) / det,
        (-d0 * c12[2] - d1 * c20[2] - d2 * c01[2]) / det,
    ];
    if !pos.into_iter().all(f32::is_finite) || (dot(n3, pos) + d3).abs() > 0.05 {
        return None;
    }
    Some(CameraFrame { pos, right, up, forward, tan_x, tan_y, near, far })
}

/// Extracts `[near, tan_y]` from the title's 288-byte view constants buffer
/// (words 0, 1: `tan_x`, `tan_y`; word 2: `-near * far / (far - near)`;
/// words 13, 14: `near`, `far`). Returns `None` if the bytes do not look like
/// a valid perspective view so callers fall back to [`FALLBACK_CAMERA`].
pub(crate) fn camera_from_view(bytes: &[u8]) -> Option<[f32; 2]> {
    if bytes.len() < 60 {
        return None;
    }
    let word = |i: usize| -> Option<f32> { Some(f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().ok()?)) };
    let tan_x = word(0)?;
    let tan_y = word(1)?;
    let proj_a = word(2)?;
    let near = word(13)?;
    let far = word(14)?;
    if ![tan_x, tan_y, proj_a, near, far].into_iter().all(f32::is_finite) {
        return None;
    }
    if !(0.01..10.0).contains(&tan_x) || !(0.01..10.0).contains(&tan_y) {
        return None;
    }
    if !(1e-4..100.0).contains(&near) || far <= near * 2.0 || far >= 1e7 {
        return None;
    }
    let expected_a = -near * far / (far - near);
    if (proj_a - expected_a).abs() > 0.01 * near {
        return None;
    }
    Some([near, tan_y])
}

/// The world's up (its third axis) in the view's axes (right, up, forward:
/// those of `seen` in the passes) from the title's view constants: the third
/// part of each of the camera's axes (words 4 to 12: right times `tan_x`, up
/// times `tan_y`, forward, as columns). `None` where they are not a view's
/// ([`camera_from_view`]) or the axes are not at right angles.
pub(crate) fn up_from_view(bytes: &[u8]) -> Option<[f32; 3]> {
    camera_from_view(bytes)?;
    let w = |i: usize| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    let (tan_x, tan_y) = (w(0), w(1));
    let norm = |v: [f32; 3]| -> Option<[f32; 3]> {
        let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (len.is_finite() && len > 1e-4).then(|| [v[0] / len, v[1] / len, v[2] / len])
    };
    let right = norm([w(4) / tan_x, w(7) / tan_x, w(10) / tan_x])?;
    let up = norm([w(5) / tan_y, w(8) / tan_y, w(11) / tan_y])?;
    let forward = norm([w(6), w(9), w(12)])?;
    let v = [right[2], up[2], forward[2]];
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (len > 0.9 && len < 1.1).then(|| [v[0] / len, v[1] / len, v[2] / len])
}

/// Out of doors, the reflections the way below the horizon
/// ([`crate::live::REFLECT_BELOW`]): the world's up in the view's axes in
/// the opaque reflections' third, fourth and ninth words (`strength`,
/// `radius`, `follow`, unused by `mirror` and `sky_bands`), the share in the
/// sixteenth (`floor_light`).
fn below_words(words: &mut [u32; 16], up: [f32; 3], below: f32) {
    words[2] = up[0].to_bits();
    words[3] = up[1].to_bits();
    words[8] = up[2].to_bits();
    words[15] = below.clamp(0.0, 1.0).to_bits();
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Set {
    Off,
    Estimate(f32),
    Constant(f32),
}

fn parse(set: &str) -> Set {
    let set = set.trim();
    let number = |t: &str| t.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    match set.strip_prefix("constant:") {
        Some(level) => number(level).map_or(Set::Off, Set::Constant),
        None => number(set).map_or(Set::Off, Set::Estimate),
    }
}

fn set() -> Set {
    static SET: OnceLock<Set> = OnceLock::new();
    *SET.get_or_init(|| parse(&std::env::var("MUD_AMBIENT").unwrap_or_default()))
}

/// Whether the stand-in is on: set, and the title's light rays find nothing
/// (the builder off, and host ray tracing, `MUD_RT_HOST=1`, off or leaving
/// the light alone: `MUD_RT_PARTS`, 2026-12-11).
pub(crate) fn standing_in() -> bool {
    set() != Set::Off && !crate::pipeline::builder_runs() && !crate::rt::parts::light()
}

/// Whether [`after`] is called after the programs of a [`role`]: while the
/// stand-in is on, and with ray tracing on while the builder runs too, to
/// keep the traced light for the frames it rests ([`hold`]). Never while host
/// ray tracing traces the light: its rays find the host's structures every
/// frame. With host ray tracing leaving the light alone (`MUD_RT_PARTS`,
/// unset: reflections and shadows traced) the light's rays all miss, as with
/// ray tracing off, and the stand-in lights as then; its reflections stay
/// out while host ray tracing traces those ([`after_timed`]).
pub(crate) fn on() -> bool {
    set() != Set::Off && !crate::rt::parts::light() && (hold::asked() || !crate::pipeline::builder_runs())
}

/// Whether the run asks for the stand-in at all (`MUD_AMBIENT` set and not
/// off). Read once, so off stays off for the run: [`on`] is never true, the
/// menu cannot turn it on, and nothing asks a program for its [`role`].
pub(crate) fn asked() -> bool {
    set() != Set::Off
}

/// Whether F6, Shift+F6, F8 and Shift+F9 are the stand-in's (its keys on,
/// the stand-in asked). F7 is the first-person view's either way
/// (`crate::firstperson`; master plan UI-D4, 2026-12-07). Since 2026-12-11
/// F6 is the mouse's where the PC-style keys are on and F8 the vehicle
/// camera's where its hook is placed (`crate::playkeys`, larp's keys).
pub(crate) fn keys_taken() -> bool {
    asked() && live::keys()
}

/// The reflections' stand-in for the run's start
/// (`MUD_REFLECT_STANDIN`): the estimate's share, 0 off.
pub(crate) fn reflect_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_REFLECT_STANDIN").ok().as_deref())
}

/// Unset: [`REFLECT_DEFAULT`]; `on`: 1; `off` or 0: off; a number: that share.
fn reflect_parse(set: Option<&str>) -> f32 {
    match set.map(str::trim) {
        None | Some("") => REFLECT_DEFAULT,
        Some("on") => 1.0,
        Some(v) => v.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0),
    }
}

/// The reflections' stand-in when `MUD_REFLECT_STANDIN` is not set: on
/// (the user's runs with it at 1 looked right indoors; `0` or `off` turns
/// it off). It acts only while the title's own rays find nothing ([`on`]).
const REFLECT_DEFAULT: f32 = 1.0;

/// Whether the reflections' stand-in acts now: the estimate is on and the
/// menu's level is above 0.
fn reflect_level() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::REFLECT_LEVEL.get().max(0.0) } else { 0.0 }
}

/// The glass reflections' stand-in for the run's start (`MUD_REFLECT_GLASS`):
/// unset: [`REFLECT_DEFAULT`] (1); `on`: 1; `0` or `off`: off; a positive number:
/// that share.
pub(crate) fn glass_reflect_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_REFLECT_GLASS").ok().as_deref())
}

/// The water reflections' stand-in for the run's start (`MUD_REFLECT_WATER`):
/// unset: [`REFLECT_DEFAULT`] (1); `on`: 1; `0` or `off`: off; a positive number:
/// that share.
pub(crate) fn water_reflect_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_REFLECT_WATER").ok().as_deref())
}

fn glass_reflect_level() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::REFLECT_GLASS.get().max(0.0) } else { 0.0 }
}

/// `MUD_REFLECT_WATER_EDGES` (on by default since 2026-12-07, AMD cards
/// only; `0`: off, as before): the water reflections' stand-in leaves the
/// edges of the water alone and keeps the estimate's colour. At the edge of
/// a bridge over the sea at night, the water's direction worked out from
/// depth took in the bridge's pixels and swung from pixel to pixel, and red,
/// green and blue were bounded each on its own, so the error showed as a
/// rainbow shimmer along the edge. With it: a water pixel whose neighbours'
/// depth differs by more than a twentieth is left as the game made it; the
/// light the estimate has for the reflected way is bounded by its
/// brightness only, keeping the colour of the light around; and leftover
/// memory (magenta, or no number) is replaced by that light.
/// One-frame white flash guard (`MUD_AMBIENT_FLASH_GUARD`, on unless 0 or
/// off, AMD cards only): the raise never writes a non-finite light, nor one
/// brighter than 8 times the larger of what the game left and the screen's
/// slow mean; such a pixel keeps the game's own light that frame.
fn flash_guard(device: &ID3D12Device) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var_os("MUD_AMBIENT_FLASH_GUARD").is_none_or(|v| v != "0" && v != "off");
        asked && crate::indirect::amd(device)
    })
}

fn water_edges() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var_os("MUD_REFLECT_WATER_EDGES").is_none_or(|v| v != "0" && v != "off");
        asked && crate::host::host().is_some_and(|h| crate::indirect::amd(&h.device))
    })
}

fn water_reflect_level() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::REFLECT_WATER.get().max(0.0) } else { 0.0 }
}

/// The post-`CS_RayMiss` reflection bound's share for the run's start
/// (`MUD_REFLECT_RAYMISS`): unset or `on`: [`REFLECT_DEFAULT`] (1); `0` or
/// `off`: off; a positive number: that share.
pub(crate) fn raymiss_reflect_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_REFLECT_RAYMISS").ok().as_deref())
}

fn raymiss_reflect_level() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::REFLECT_RAYMISS.get().max(0.0) } else { 0.0 }
}

/// The secondary views' ambient stand-in for the run's start
/// (`MUD_AMBIENT_SECONDARY`, pause menu / wardrobe / mirrors): unset or
/// `on`: 1; `0` or `off`: off; a positive number: that share.
pub(crate) fn secondary_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_AMBIENT_SECONDARY").ok().as_deref())
}

fn secondary_level() -> f32 {
    crate::live::AMBIENT_SECONDARY.get().max(0.0)
}

/// The off-screen local light gathering strength for the run's start
/// (`MUD_AMBIENT_LIGHTS`): unset or `on`: 1; `0` or `off`: off; a positive
/// number: that strength multiplier.
pub(crate) fn lights_at_start() -> f32 {
    reflect_parse(std::env::var("MUD_AMBIENT_LIGHTS").ok().as_deref())
}

fn lights_level() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::AMBIENT_LIGHTS.get().max(0.0) } else { 0.0 }
}

fn laser_depth_on() -> bool {
    crate::live::LASER_DEPTH.get()
}

fn particle_depth_on() -> bool {
    crate::live::PARTICLE_DEPTH.get()
}

/// Default upper-bound multiple for the alpha light froxels when
/// `MUD_AMBIENT_ALPHA` is not set (`0` or `off` turns it off).
const ALPHA_DEFAULT: f32 = 2.0;

/// The alpha froxels' stand-in for the run's start (`MUD_AMBIENT_ALPHA`):
/// upper-bound multiple of the light around (unset or `on`: [`ALPHA_DEFAULT`];
/// `0` or `off`: off).
pub(crate) fn alpha_at_start() -> f32 {
    alpha_parse(std::env::var("MUD_AMBIENT_ALPHA").ok().as_deref())
}

fn alpha_parse(set: Option<&str>) -> f32 {
    match set.map(str::trim) {
        None | Some("") | Some("on") => ALPHA_DEFAULT,
        Some("0") | Some("off") => 0.0,
        Some(v) => v.parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(0.0),
    }
}

/// Whether the alpha froxels' stand-in acts now: the estimate is on and the
/// menu's bound multiple is above 0.
fn alpha_limit() -> f32 {
    if matches!(set(), Set::Estimate(_)) { crate::live::AMBIENT_ALPHA.get().max(0.0) } else { 0.0 }
}

/// The stand-in's level for the run's start: the estimate's share or the
/// constant (0: off).
pub(crate) fn level_at_start() -> f32 {
    match set() {
        Set::Off => 0.0,
        Set::Estimate(level) | Set::Constant(level) => level,
    }
}

/// The stand-in's level and the creases' shade changed while playing: by
/// the overlay's menu (`crate::live::AMBIENT_*`), and by keys
/// (`MUD_AMBIENT_KEYS`, on; `0`: the menu only). While the title's
/// window has the focus and the menu is closed: F6 lowers the level by 0.1,
/// Shift+F6 raises it (F7 until 2026-12-07, now the first-person view's on
/// both engines: master plan UI-D4), F8 turns the creases' shade off and on, Shift+F9 puts back
/// what the run started with (F9 alone is the performance HUD's). Each change is logged ("ambient: ..."; "menu: ..."
/// from the menu). The level is the estimate's share (`MUD_AMBIENT=<n>`)
/// or the constant (`constant:<n>`); at 0 the title's own output is left
/// alone. Only with the stand-in on at the start (`MUD_AMBIENT` set).
mod live {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

    use mudskipper_menu::keys::{self, Action, vk};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use crate::live::{AMBIENT_LEVEL, AMBIENT_SHADED, AMBIENT_STRENGTH};

    /// When the keys were last looked at (ms), and which were down.
    static LOOKED: AtomicU64 = AtomicU64::new(0);
    static DOWN: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];

    pub(super) fn keys() -> bool {
        crate::toggled!("MUD_AMBIENT_KEYS")
    }

    /// The level to use now.
    pub(super) fn level() -> f32 {
        if keys() {
            poll();
        }
        AMBIENT_LEVEL.get()
    }

    /// The creases' shade strength to use now.
    pub(super) fn strength() -> f32 {
        if AMBIENT_SHADED.get() { AMBIENT_STRENGTH.get() } else { 0.0 }
    }

    /// Looks at the keys at most every 50 ms; a key acts when pressed.
    fn poll() {
        let now = crate::host::coarse_ms();
        let last = LOOKED.load(Relaxed);
        if now < last + 50 || LOOKED.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
            return;
        }
        let mut process = 0;
        // SAFETY: plain queries; room for the answer.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
        // (The menu has the keyboard while it is open.)
        let focused = process == std::process::id() && !crate::overlay::captured();
        // (F7 left the list on 2026-12-07: Shift+F6 raises the level now,
        // and F7 is the first-person view's on both engines, master plan
        // UI-D4.)
        // The shared hotkey table's keys (`mudskipper_menu::keys`, plan
        // UI-9, 2026-12-07): F6 lower, Shift+F6 higher, F8 the creases,
        // Shift+F9 the reset, each with exactly its modifiers.
        // SAFETY: plain queries.
        let held: Vec<u8> = [vk::F6, vk::F8, vk::F9, vk::SHIFT, vk::CONTROL, vk::ALT]
            .into_iter()
            .filter(|&k| unsafe { GetAsyncKeyState(i32::from(k)) } < 0)
            .collect();
        for (i, act) in [Action::LightDown, Action::LightUp, Action::Crease, Action::ResetLighting].into_iter().enumerate() {
            let down = keys::pressed(act, &held);
            if DOWN[i].swap(down, Relaxed) || !down || !focused {
                continue;
            }
            // F6 and F8 give way to larp's keys (2026-12-11, the user's
            // request to bring larp's keys to the Mudskipper AMD build): F6
            // frees or locks the mouse where the PC-style keys are on, F8
            // goes through the vehicle camera's centring where its hook is
            // placed (`crate::playkeys`). Only which key reaches the stand-in
            // changes: Shift+F6, Shift+F9 and the F1 Lighting tab are as
            // before, and nothing of the light itself.
            if (act == Action::LightDown && crate::playkeys::f6_is_mouse())
                || (act == Action::Crease && crate::playkeys::f8_is_camera())
            {
                continue;
            }
            let level = AMBIENT_LEVEL.get();
            match act {
                Action::LightDown | Action::LightUp => {
                    let step = if act == Action::LightUp { 0.1 } else { -0.1 };
                    let to = ((level + step) * 10.0).round().clamp(0.0, 30.0) / 10.0;
                    AMBIENT_LEVEL.store(to);
                    tracing::info!(level = to, "ambient: the stand-in's level (F6 lower, Shift+F6 higher)");
                }
                Action::Crease => {
                    let shaded = !AMBIENT_SHADED.get();
                    AMBIENT_SHADED.store(shaded);
                    tracing::info!(creases_shaded = shaded, "ambient: the creases' shade (F8)");
                }
                // Shift+F9 (F9 alone shows the performance HUD).
                _ => {
                    reset();
                    tracing::info!(level = AMBIENT_LEVEL.get(), "ambient: back to what the run started with (Shift+F9)");
                }
            }
        }
    }

    /// Everything back to what the run started with (Shift+F9, and the menu's
    /// button).
    pub(crate) fn reset() {
        use crate::live::{
            AMBIENT_AIR, AMBIENT_ALPHA, AMBIENT_CAMERA, AMBIENT_JUMP, AMBIENT_LIGHTS, AMBIENT_LOCAL_GATE,
            AMBIENT_RADIUS, AMBIENT_SECONDARY, AMBIENT_SETTLE_MS, LASER_DEPTH, PARTICLE_DEPTH,
        };
        use crate::live::{
            REFLECT_GLASS, REFLECT_LEAST, REFLECT_LEVEL, REFLECT_MOST, REFLECT_RAYMISS, REFLECT_SKYLIT, REFLECT_WATER,
        };
        AMBIENT_LEVEL.store(AMBIENT_LEVEL.start());
        AMBIENT_SHADED.store(AMBIENT_SHADED.start());
        AMBIENT_CAMERA.store(AMBIENT_CAMERA.start());
        AMBIENT_LOCAL_GATE.store(AMBIENT_LOCAL_GATE.start());
        REFLECT_SKYLIT.store(REFLECT_SKYLIT.start());
        LASER_DEPTH.store(LASER_DEPTH.start());
        PARTICLE_DEPTH.store(PARTICLE_DEPTH.start());
        for v in [
            &AMBIENT_STRENGTH,
            &AMBIENT_RADIUS,
            &AMBIENT_AIR,
            &AMBIENT_ALPHA,
            &AMBIENT_LIGHTS,
            &AMBIENT_SECONDARY,
            &AMBIENT_SETTLE_MS,
            &AMBIENT_JUMP,
            &REFLECT_LEVEL,
            &REFLECT_GLASS,
            &REFLECT_WATER,
            &REFLECT_RAYMISS,
            &REFLECT_MOST,
            &REFLECT_LEAST,
        ] {
            v.store(v.start());
        }
    }
}

pub(crate) use live::reset;

/// The most the air scatters, as a multiple of the light around
/// (`MUD_AMBIENT_AIR=<multiple>`; unset or 0: what the title has; the
/// menu changes it).
fn air() -> f32 {
    crate::live::AMBIENT_AIR.get()
}

/// How the slow mean of the light around follows the frames
/// (`MUD_AMBIENT_SETTLE=<time constant in ms>[,<jump factor>[,<fresh
/// seconds>]]`; unset: 250,3; 0: 0.04 of the way a frame, as before, which is 25
/// frames: 0.8 s at the console's 30 frames a second, 2-4 s at 7-13). Set,
/// it is the same share of the way a second whatever the frame rate, and a
/// change by more than the jump factor (default 3; 0: none) is taken at
/// once. Rises (not jumps) take four times the time constant. Fresh seconds
/// (default 0: none): for that long after such a jump the light the title's
/// own resolve left is bounded by the estimate, not four times it, rising
/// back to four times by the end.
#[derive(Clone, Copy)]
struct Settle {
    ms: f32,
    jump: f32,
    fresh: f32,
}

fn settle() -> Option<Settle> {
    // The fresh seconds are read once; the time constant and the jump
    // factor are the menu's (`crate::live::AMBIENT_SETTLE_MS`, `_JUMP`,
    // which read the same variable at first).
    static FRESH: OnceLock<f32> = OnceLock::new();
    let fresh = *FRESH.get_or_init(|| {
        // Default on (250 ms, jump factor 3: reports/LIGHT-POPIN.md); `0`
        // gives the old 0.04 of the way a frame.
        let set = std::env::var("MUD_AMBIENT_SETTLE").unwrap_or_else(|_| "250,3".to_owned());
        let fresh = set.split(',').nth(2).and_then(|p| p.trim().parse::<f32>().ok());
        let fresh = fresh.filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
        tracing::info!(
            ms = crate::live::AMBIENT_SETTLE_MS.get(),
            jump = crate::live::AMBIENT_JUMP.get(),
            fresh,
            "the stand-in's mean of the light around settles by the clock (MUD_AMBIENT_SETTLE; 0 ms: by the frame)"
        );
        fresh
    });
    let ms = crate::live::AMBIENT_SETTLE_MS.get();
    let jump = crate::live::AMBIENT_JUMP.get().max(0.0);
    (ms > 0.0).then_some(Settle { ms, jump, fresh })
}

/// The share of the way the slow mean goes at this frame's keeping
/// ([`Role::Radiance`]; the other passes do not read it).
fn follow(role: Role) -> f32 {
    match settle() {
        Some(settle) if role == Role::Radiance => 1.0 - (-frame_ms(role) / settle.ms).exp(),
        _ => 0.04,
    }
}

/// Milliseconds since the last keeping ([`Role::Radiance`], once a frame);
/// the first, and after a pause of over a second, as a frame of 30. Other
/// roles: the last answer.
fn frame_ms(role: Role) -> f32 {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    static DT: AtomicU32 = AtomicU32::new(0x4204_0000); // 33.0
    if role != Role::Radiance {
        return f32::from_bits(DT.load(Relaxed));
    }
    // (Asked twice in a keeping: the words and the share.)
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    if ASKED.swap(now, Relaxed) == now {
        return f32::from_bits(DT.load(Relaxed));
    }
    let last = LAST.swap(now, Relaxed);
    let dt = match now.saturating_sub(last) {
        0 => 1.0,
        dt if last == 0 || dt > 1000 => 33.0,
        dt => dt as f32,
    };
    DT.store(dt.to_bits(), Relaxed);
    dt
}

/// Strength (0 with the shade off) and radius of the creases' shade, as the
/// menu and the keys have them (`MUD_AMBIENT_SHADE` at first).
/// Whether the points are gathered with each point's cells split four ways
/// (`gather_split`; `MUD_AMBIENT_GATHER_SPLIT`, on; `0`: `gather`).
/// The same sums rounded in another order, in a third of the time on an RX
/// 7900 XTX (`bench`).
fn gather_split() -> bool {
    crate::toggled!("MUD_AMBIENT_GATHER_SPLIT")
}

fn shade() -> [f32; 2] {
    [live::strength(), crate::live::AMBIENT_RADIUS.get().max(0.01)]
}

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2), UAV(u3), UAV(u4), DescriptorTable(SRV(t1)), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90
#define BANDS 8
// Per-point local title diffuse light in `sky` after the 8 elevation bands:
// LOCAL_RAW (written by `tally`): float4(local_luma, valid_count, center_z, 0)
// LOCAL_AT  (written by `sky_share`, depth-aware spatial filter over LOCAL_RAW):
//   float4(smoothed_luma, valid, 0, 0)
#define LOCAL_RAW (PX * PY + BANDS)
#define LOCAL_AT  (LOCAL_RAW + PX * PY)
// Where in `stats` the title's own light is tallied, in how many octaves,
// and where its median is.
#define TALLY 64
#define BINS 32
#define TITLE_AT 192
// Where in `stats` the scale of the cells as they are now to the slow mean
// is (`mean`, `gather`).
#define SCALE_AT 200
// The title's own light against the screen's from which on it is out of
// doors, and from which on altogether (outdoors 1.40 by day, capture-3, and
// 0.40 at night, capture-1; indoors it leaves black).
#define OUT_FROM 0.1
#define OUT_TO 0.25
// Where in `stats` the light of the title's sky probe is (`sky_share`: its
// robust mean as RGB, and 1 when it was read), and the title's own light
// against it from which on that light is the sky's, and from which on
// altogether (`sky_lit`).
#define PROBE_AT 208
#define PROBE_N 256
#define LIT_FROM 0.02
#define LIT_TO 0.06
// Where in `stats` the screen's bright light is (`mean`: the cells' 97th
// part as they are now, before their bound; `raise`'s floor with
// `MUD_AMBIENT_FLOOR_BRIGHT`).
#define BRIGHT_AT 224
// Where in `stats` how long the sky has been out of the view is (`shut`),
// and in how many seconds without it a view counts as a room.
#define SHUT_AT 228
#define SHUT_SECONDS 6.0
// Where in `stats` the bright light kept in a room is (`mean`, for `raise`'s
// floor), and the seconds in which it lets go of a brighter view.
#define KEPT_AT 232
#define KEEP_SECONDS 15.0
// Where in `stats` the game's own light out under the sky is kept (`sky_bands`,
// for `shut`).
#define SKYREF_AT 236
// Where in `stats` the passes say what they decided at the centre of the
// picture (`mirror`: 16 floats; `raise`: 16 more), for the overlay's readout
// (`MUD_AMBIENT_READOUT`).
#define DIAG_AT 256
cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; float air; uint probe;
    float jump; float fresh; float dt; float floor_light;
};
// (`floor_light`: the least light `raise` leaves with the estimate,
// `MUD_AMBIENT_FLOOR`; 0 in the other passes.)
// (The reflections' passes have no use for `fresh`: there it is 1 when the
// sky probe is read and the sky-lit test is on, `MUD_REFLECT_SKYLIT`.)
Texture2D<float> depth : register(t0);
// Cells: the light they send out (then, at CELLS, the slow mean), from
// CELLS + 1 on where they are.
RWStructuredBuffer<float4> cells : register(u1);
// Three a point: red, green and blue, each a mean and a direction.
RWStructuredBuffer<float4> points : register(u2);
// For the light probe (`crate::lightprobe`): sampled pixels, and the sums of
// what the title's resolve left, what was found and what was written (bytes
// 0 to 15); the title's own light (TALLY, TITLE_AT).
RWByteAddressBuffer stats : register(u3);
// A point: the share of its surroundings that is sky (cells at the far
// plane), a mean and a direction.
RWStructuredBuffer<float4> sky : register(u4);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

// Effective brightness that matches `LUMA` for neutral and warm colors
// (`0.65 * max <= LUMA`) while not under-counting saturated purple/violet/blue
// twilight sky where green (71.5% of `LUMA`) is near zero.
float energy(float3 c) {
    return max(dot(c, LUMA), 0.65 * max(c.r, max(c.g, c.b)));
}

// The title's own light this frame: the median of what its resolve left on
// the surfaces seen (0 indoors, where it leaves black; out of doors the
// sky's light, whichever way the camera looks).
float title_light() {
    return asfloat(stats.Load(TITLE_AT));
}

// Out of doors, as a share: the title's own light is a fair part of the
// light the screen shows (the slow mean of the cells), not the black it
// leaves indoors.
float outdoors_of(float t) {
    float shown = max(dot(cells[CELLS].rgb, LUMA), 1e-6);
    return smoothstep(OUT_FROM, OUT_TO, t / shown);
}
// No sky in the view for a while, as a share (`sky_bands` keeps it,
// `MUD_AMBIENT_SKY_MEMORY`): 0 while the sky is seen, rising to 1 over
// SHUT_SECONDS without it, as in a room; 0 with the memory off (as before).
// A bedroom at sunset counted as out of doors by both tests of the light:
// its title light was most of the dim screen's, and the sky probe was not
// read.
float shut() {
    return saturate(asfloat(stats.Load(SHUT_AT)));
}
float outdoors() {
    return outdoors_of(title_light()) * (1.0 - shut());
}

// The title's own light is the sky's, as a share: a fair part of the light
// its sky probe gives (what every ray that misses returns, scaled), as out
// of doors, where its probes' rays that miss see the sky (0.46 at sunset,
// capture-2). Indoors its resolve leaves black, or only what its screen
// traces find of the room and its lamps: 0.0019 in the cutscene of
// capture-1 (D:), whose room counted as out of doors by `outdoors()` and
// kept the sky in its reflections (glowing blue eyes). 1 when the probe was
// not read (the test off, or no probe found in the resolve's table).
float sky_lit_of(float t) {
    float4 sky_probe = asfloat(stats.Load4(PROBE_AT));
    if (sky_probe.w <= 0.0) return 1.0;
    return smoothstep(LIT_FROM, LIT_TO, t / max(energy(sky_probe.rgb), 1e-6));
}
float sky_lit() {
    return sky_lit_of(title_light());
}
// The same for the reflections' bound (`mirror`), where no sky in the view
// for a while counts as a room too (`shut`). Not for the light missed rays
// return (`bound_raymiss`) nor the froxels' (`bound_alpha`): bounded by the
// screen's own light with no window in view, a room's light fell frame by
// frame until the screen was black.
float room_sky_lit_of(float t) {
    return min(1.0 - shut(), sky_lit_of(t));
}

// The garbage of the probes' memory on AMD: pure hot magenta (R ~= B, G ~= 0).
// Kept narrow enough that real violet/purple twilight sky light is not flagged.
bool garbage(float3 c) {
    float lo = min(c.r, c.b);
    float hi = max(c.r, c.b);
    return c.g < 0.1 * lo && lo > 0.35 * hi && hi > 0.15;
}

// The octave of a brightness among BINS (0: black, below 2^-16).
uint octave(float l) {
    return l < exp2(-16.0) ? 0 : uint(clamp(floor(log2(l)) + 17.0, 1.0, BINS - 1.0));
}

// The brightness below which that share of what was tallied by octaves
// is, within the octave by the share below it (the lowest is black).
float quantile(uint bins[BINS], float share) {
    uint all = 0;
    for (uint i = 0; i < BINS; i++) all += bins[i];
    float middle = float(all) * share, before = 0.0;
    for (uint j = 0; j < BINS; j++) {
        float n = float(bins[j]);
        if (n > 0.0 && before + n >= middle) {
            return j == 0 ? 0.0 : exp2(float(j) - 17.0 + saturate((middle - before) / n));
        }
        before += n;
    }
    return 0.0;
}

// The point seen at a texel, in metres from the eye (x right, y up, z away).
float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}

// The surface's normal at a texel, towards the eye, from the depth around;
// `c` the point seen there.
float3 normal_at(int2 p, float2 size, out float3 c) {
    c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    return n;
}

// A little noise of a texel's place, 0 to 1.
float noise_at(int2 p) {
    return frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
}

// The four points around a texel (of the 160x90) and their weights, those
// at its own depth `z` first; which four is dithered a little.
void around(int2 p, float2 size, float z, float noise, out uint q[4], out float w[4]) {
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    for (int k = 0; k < 4; k++) {
        int2 at = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float there = seen(int2((float2(at) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        w[k] = (b.x * b.y + 1e-3) / (0.02 + abs(there - z) / z);
        q[k] = uint(at.y * PX + at.x);
    }
}

float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}

#ifdef KEEP
RWTexture2D<float3> radiance : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void keep(uint3 at : SV_DispatchThreadID) {
    uint w, h;
    radiance.GetDimensions(w, h);
    float3 sum = 0;
    for (uint y = 0; y < 5; y++) for (uint x = 0; x < 5; x++) {
        uint2 p = uint2((float2(at.xy) + (float2(x, y) + 0.5) / 5.0) * float2(w, h) / float2(CX, CY));
        float3 c = max(radiance[p], 0.0);
        c = any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
        // Lamps and glints count, but not for everything.
        sum += c / max(1.0, dot(c, LUMA) / 20.0);
    }
    float3 cell = sum / 25.0;
    // (constant below 0, never so in a run: a bright region of that light,
    // 24 cells right of the middle (1 % of the screen), as a sign coming
    // into view, for the frame replayer's comparisons.)
    if (constant < 0.0 && at.x >= 40 && at.x < 46 && at.y >= 14 && at.y < 18) cell += -constant;
    cells[at.y * CX + at.x] = float4(cell, 1.0);
}
groupshared uint gs_mbins[BINS];
groupshared float gs_mcap;
groupshared float4 gs_msum[64];
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void mean(uint3 gtid : SV_GroupThreadID) {
    // A few bright cells (a sign, a lamp, a lit window coming into view)
    // do not lift the light everywhere: no cell counts for more than the
    // tenth brightest of them or four times the middle one, whichever is
    // more; what it has above that it keeps for its surroundings alone
    // (`gather`), as the share above it in its fourth part. (strength below
    // 0, never so in a run: the rule before, for the replayer's
    // comparisons.)
    uint tid = gtid.x;
    bool robust = strength >= 0.0;
    if (tid < BINS) gs_mbins[tid] = 0u;
    GroupMemoryBarrierWithGroupSync();
    for (uint i = tid; i < CELLS; i += 64u) {
        uint ig;
        InterlockedAdd(gs_mbins[octave(energy(cells[i].rgb))], 1u, ig);
    }
    GroupMemoryBarrierWithGroupSync();
    if (tid == 0u) {
        uint bins[BINS];
        for (uint o = 0u; o < BINS; o++) bins[o] = gs_mbins[o];
        gs_mcap = robust ? max(max(quantile(bins, 0.9), 4.0 * quantile(bins, 0.5)), 1e-6) : 3.4e38;
        float bright = quantile(bins, 0.97);
        stats.Store(BRIGHT_AT, asuint(bright));
        // In a room (`shut`, half on), the bright light is kept as the
        // brightest of the last seconds (`probe`'s bit 1,
        // `MUD_AMBIENT_FLOOR_KEEP`; otherwise as it is now): facing a
        // bare wall the screen shows little light, and the floor bounded by
        // it fell with the game's light until the screen was nearly black.
        float kept = bright;
        if ((probe & 2u) != 0u && shut() >= 0.5) {
            float was_kept = asfloat(stats.Load(KEPT_AT));
            if (!(was_kept >= 0.0 && was_kept < 1e30)) was_kept = 0.0;
            kept = max(bright, was_kept * exp(-max(dt, 0.0) / KEEP_SECONDS));
        }
        stats.Store(KEPT_AT, asuint(kept));
    }
    GroupMemoryBarrierWithGroupSync();
    float cap = gs_mcap;
    float3 sum = 0;
    float wsum = 0;
    for (uint j = tid; j < CELLS; j += 64u) {
        float3 c = cells[j].rgb;
        float l = energy(c);
        float k = l > cap ? cap / l : 1.0;
        cells[j] = float4(c * k, 1.0 / k);
        // Down-weight cells at the far plane (previous frame's depth) so a
        // bright purple/blue sky strip above a roof or through a doorway does
        // not tint the slow room mean.
        float w = (robust && cells[CELLS + 1 + j].z > 900.0) ? 0.1 : 1.0;
        sum += c * k * w;
        wsum += w;
    }
    gs_msum[tid] = float4(sum, wsum);
    GroupMemoryBarrierWithGroupSync();
    for (uint stride = 32u; stride > 0u; stride >>= 1u) {
        if (tid < stride) gs_msum[tid] += gs_msum[tid + stride];
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid != 0u) return;
    float4 tot = gs_msum[0];
    float4 was = cells[CELLS];
    float3 now = tot.rgb / max(tot.a, 1.0);
    // (`jump` > 0: a change of more than that factor either way is
    // followed at once, as a new room is.)
    float a = max(dot(now, LUMA), 1e-5), b = max(dot(was.rgb, LUMA), 1e-5);
    // Steady (`probe`'s bit 2, `MUD_AMBIENT_STEADY`): only a change of
    // twice that factor (at least 6) is taken at once, and falls are
    // followed as slowly as rises, so turning the camera does not pulse
    // the lights.
    bool steady = (probe & 4u) != 0u;
    float jump_at = steady ? max(2.0 * jump, 6.0) : jump;
    bool jumped = jump > 0.0 && max(a / b, b / a) > jump_at;
    // Rises are followed four times slower than falls: lights coming into
    // view do not pump the scene.
    float share = robust && (a > b || steady) ? 1.0 - pow(1.0 - follow, 0.25) : follow;
    // Its fourth part: seconds since the light around last jumped (from
    // 0.001; 0: nothing kept yet).
    float age = was.a > 0.0 && !jumped ? was.a + dt : 0.001;
    float3 slow = was.a > 0.0 ? lerp(was.rgb, now, jumped ? 1.0 : share) : now;
    cells[CELLS] = float4(slow, age);
    // The cells as they are now, brighter than the slow mean, are scaled
    // down to it (`gather`): the light rises as the slow mean does, and
    // falls at once.
    // (Steady: darker cells are raised to it too, by at most 4.)
    float to_slow = max(dot(slow, LUMA), 1e-9) / a;
    stats.Store(SCALE_AT, asuint(robust ? (steady ? clamp(to_slow, 0.25, 4.0) : min(1.0, to_slow)) : 1.0));
}
#endif

#ifdef PLACE
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void place(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(CX, CY)), size);
    cells[CELLS + 1 + at.y * CX + at.x] = float4(p, p.z * p.z);
}
#endif

#ifdef GATHER
groupshared float4 gs_gpos[64];
groupshared float4 gs_gcol[64];
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void gather(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    bool valid = at.x < PX && at.y < PY;
    float2 size = float2(width, height);
    float3 p = valid ? seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size) : float3(0, 0, 1);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    // Compute directional sky-share SH in the same LDS-tiled loop so live
    // reflections do not repeat the 2,304-cell gather.
    float sky_whole = 0, sky_share_acc = 0;
    float3 sky_toward = 0, sky_open = 0;
    for (uint base = 0u; base < CELLS; base += 64u) {
        gs_gpos[gi] = cells[CELLS + 1 + base + gi];
        gs_gcol[gi] = cells[base + gi];
        GroupMemoryBarrierWithGroupSync();
        if (valid) {
            for (uint k = 0u; k < 64u; k++) {
                float4 c = gs_gpos[k];
                float4 cell = gs_gcol[k];
                float3 d = c.xyz - p;
                float dd = dot(d, d);
                float inv_dr = rcp(dd + r2);
                bool is_sky = c.z > 900.0;
                // What a bright cell has above the others' (`mean`) lights only
                // what is near it. Distant sky cells (`c.z > 900`) are down-weighted so
                // a patch of bright twilight/daylight sky seen through a doorway or
                // window does not flood indoor room bounce with sky color.
                float3 L = cell.rgb * (1.0 + max(cell.a - 1.0, 0.0) * (r2 * inv_dr));
                float w_raw = c.w * inv_dr;
                float w = is_sky ? (w_raw * 0.1) : w_raw;
                float3 dir = d * rsqrt(dd + 0.25 * r2);
                whole += w;
                toward += w * dir;
                light += w * L;
                red += w * L.r * dir;
                green += w * L.g * dir;
                blue += w * L.b * dir;
                sky_whole += w_raw;
                sky_toward += w_raw * dir;
                if (is_sky) {
                    sky_share_acc += w_raw;
                    sky_open += w_raw * dir;
                }
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (!valid) return;
    // Scaled to the slow mean while the light rises (`mean`; 0: not yet
    // written).
    float scale = asfloat(stats.Load(SCALE_AT));
    scale = scale > 0.0 && scale <= 4.0 ? scale : 1.0;
    whole = max(whole, 1e-6);
    toward /= whole;
    whole /= scale;
    light /= whole;
    uint idx = at.y * PX + at.x;
    uint at0 = idx * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
    sky_whole = max(sky_whole, 1e-6);
    float sh = sky_share_acc / sky_whole;
    sky[idx] = float4(sky_open / sky_whole - sh * (sky_toward / sky_whole), sh);
}

// `gather` with each point's cells split four ways: four threads of a point
// take a quarter of the cells each, and the first adds the others' sums to
// its own in a fixed order before writing (MUD_AMBIENT_GATHER_SPLIT).
// The 240 groups of `gather` left the card waiting on each thread's 2,304
// cells one after the other; four times the waves hide that. The sums are
// rounded in another order: a relative difference of about 1e-6.
#define SPLIT 4
#define SPLIT_CELLS (CELLS / SPLIT)
#define SUMS 24
groupshared float4 gs_spos[SPLIT][64];
groupshared float4 gs_scol[SPLIT][64];
groupshared float gs_sums[SPLIT - 1][SUMS][64];
[RootSignature(RS)]
[numthreads(8, 8, SPLIT)]
void gather_split(uint3 at : SV_DispatchThreadID, uint3 gt : SV_GroupThreadID) {
    uint gi = gt.y * 8u + gt.x;
    uint part = gt.z;
    bool valid = at.x < PX && at.y < PY;
    float2 size = float2(width, height);
    float3 p = valid ? seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size) : float3(0, 0, 1);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0;
    float3 toward = 0, light = 0, red = 0, green = 0, blue = 0;
    float sky_whole = 0, sky_share_acc = 0;
    float3 sky_toward = 0, sky_open = 0;
    // (The same number of tiles for every thread: the syncs are met by all.)
    for (uint tile = 0u; tile < SPLIT_CELLS / 64u; tile++) {
        uint base = part * SPLIT_CELLS + tile * 64u;
        gs_spos[part][gi] = cells[CELLS + 1 + base + gi];
        gs_scol[part][gi] = cells[base + gi];
        GroupMemoryBarrierWithGroupSync();
        if (valid) {
            for (uint k = 0u; k < 64u; k++) {
                float4 c = gs_spos[part][k];
                float4 cell = gs_scol[part][k];
                float3 d = c.xyz - p;
                float dd = dot(d, d);
                float inv_dr = rcp(dd + r2);
                bool is_sky = c.z > 900.0;
                float3 L = cell.rgb * (1.0 + max(cell.a - 1.0, 0.0) * (r2 * inv_dr));
                float w_raw = c.w * inv_dr;
                float w = is_sky ? (w_raw * 0.1) : w_raw;
                float3 dir = d * rsqrt(dd + 0.25 * r2);
                whole += w;
                toward += w * dir;
                light += w * L;
                red += w * L.r * dir;
                green += w * L.g * dir;
                blue += w * L.b * dir;
                sky_whole += w_raw;
                sky_toward += w_raw * dir;
                if (is_sky) {
                    sky_share_acc += w_raw;
                    sky_open += w_raw * dir;
                }
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    float sums[SUMS] = {
        whole, toward.x, toward.y, toward.z, light.x, light.y, light.z,
        red.x, red.y, red.z, green.x, green.y, green.z, blue.x, blue.y, blue.z,
        sky_whole, sky_share_acc, sky_toward.x, sky_toward.y, sky_toward.z,
        sky_open.x, sky_open.y, sky_open.z
    };
    if (part != 0u) {
        [unroll]
        for (uint j = 0u; j < SUMS; j++) gs_sums[part - 1u][j][gi] = sums[j];
    }
    GroupMemoryBarrierWithGroupSync();
    if (part != 0u || !valid) return;
    [unroll]
    for (uint o = 0u; o < SPLIT - 1u; o++) {
        [unroll]
        for (uint j = 0u; j < SUMS; j++) sums[j] += gs_sums[o][j][gi];
    }
    whole = sums[0];
    toward = float3(sums[1], sums[2], sums[3]);
    light = float3(sums[4], sums[5], sums[6]);
    red = float3(sums[7], sums[8], sums[9]);
    green = float3(sums[10], sums[11], sums[12]);
    blue = float3(sums[13], sums[14], sums[15]);
    sky_whole = sums[16];
    sky_share_acc = sums[17];
    sky_toward = float3(sums[18], sums[19], sums[20]);
    sky_open = float3(sums[21], sums[22], sums[23]);
    // As `gather` from here on.
    float scale = asfloat(stats.Load(SCALE_AT));
    scale = scale > 0.0 && scale <= 4.0 ? scale : 1.0;
    whole = max(whole, 1e-6);
    toward /= whole;
    whole /= scale;
    light /= whole;
    uint idx = at.y * PX + at.x;
    uint at0 = idx * 3;
    points[at0] = float4(red / whole - light.r * toward, light.r);
    points[at0 + 1] = float4(green / whole - light.g * toward, light.g);
    points[at0 + 2] = float4(blue / whole - light.b * toward, light.b);
    sky_whole = max(sky_whole, 1e-6);
    float sh = sky_share_acc / sky_whole;
    sky[idx] = float4(sky_open / sky_whole - sh * (sky_toward / sky_whole), sh);
}
#endif

#ifdef TITLE
// The title's own light: what its resolve left, tallied by octaves of
// brightness at four places around each of the 160x90 points (not the sky,
// not the garbage), in `stats` from TALLY; then its median at TITLE_AT, with
// how many places were tallied, and the tally cleared for the next frame.
RWTexture2D<uint> light : register(u0);
groupshared uint gs_tbins[BINS];
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void tally(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < BINS) gs_tbins[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    if (at.x < PX && at.y < PY) {
        float2 size = float2(width, height);
        float2 cell = size / float2(PX, PY);
        float lsum = 0.0, lmax = 0.0, zsum = 0.0;
        uint valid = 0;
        for (uint k = 0; k < 4; k++) {
            int2 p = int2((float2(at.xy) + float2(k & 1, k >> 1) * 0.5 + 0.25) * cell);
            float z = seen(p, size).z;
            if (z > 900.0) continue;
            float3 c = unpack(light[p]);
            if (garbage(c)) continue;
            float l = dot(c, LUMA);
            lsum += l;
            lmax = max(lmax, l);
            zsum += z;
            valid += 1;
            uint ignored;
            InterlockedAdd(gs_tbins[octave(l)], 1u, ignored);
        }
        // Keep a robust per-point local title light (dropping the single brightest
        // sample when 3+ are valid) for the per-place outdoors gate.
        float local_l = valid >= 3 ? (lsum - lmax) / float(valid - 1) : (valid > 0 ? lsum / float(valid) : 0.0);
        float local_z = valid > 0 ? zsum / float(valid) : 1000.0;
        sky[LOCAL_RAW + at.y * PX + at.x] = float4(local_l, float(valid), local_z, 0.0);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi < BINS) {
        uint cnt = gs_tbins[gi];
        if (cnt > 0u) {
            uint ignored;
            stats.InterlockedAdd(TALLY + 4u * gi, cnt, ignored);
        }
    }
}
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void typical() {
    uint bins[BINS];
    uint all = 0;
    for (uint i = 0; i < BINS; i++) {
        bins[i] = stats.Load(TALLY + 4 * i);
        all += bins[i];
    }
    // (Fewer than 64 places: the view is sky, or nothing is known.)
    float t = all >= 64 ? quantile(bins, 0.5) : 0.0;
    stats.Store2(TITLE_AT, uint2(asuint(t), all));
    for (uint k = 0; k < BINS; k++) stats.Store(TALLY + 4 * k, 0);
}
#endif

#ifdef AIR
RWTexture3D<float3> scattered : register(u0);
// No more than a multiple of the light around: of the room as the last
// seconds showed it, and of the surface seen in this direction (towards a
// window the air outside may be as bright as the sky is).
[RootSignature(RS)]
[numthreads(8, 8, 2)]
void clear_air(uint3 at : SV_DispatchThreadID) {
    uint w, h, d;
    scattered.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    uint2 q = min(uint2((float2(at.xy) + 0.5) / float2(w, h) * float2(PX, PY)), uint2(PX - 1, PY - 1));
    uint at0 = (q.y * PX + q.x) * 3;
    float3 seen_there = float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
    float far = float(at.z) / float(d);
    // (Nor less than a multiple of the title's own light: out of doors the
    // sky's, which the screen may not show.)
    float cap = air * max(lerp(dot(cells[CELLS].rgb, LUMA), dot(seen_there, LUMA), far), title_light());
    float3 c = scattered[at];
    float has = energy(c);
    if (has > cap) scattered[at] = c * (cap / has);
}
#endif

#ifdef ALPHA
RWTexture3D<float3> alpha_light : register(u0);
groupshared float gs_alpha_sky;
// Bound the alpha light froxels (32x16x64, R11G11B10F) after
// `CS_SpatialFilterAlpha`: without rays every missed froxel gets the sky
// probe's light, making indoor glass, smoke, particles and haze glow sky-blue.
// Out of doors (same sky-lit test as `mirror`), near real windows (local sky
// share from `sky_share`), and zero froxels are left alone.
[RootSignature(RS)]
[numthreads(8, 4, 2)]
void bound_alpha(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi == 0u) {
        float clear = 0, counted = 0;
        for (uint b = 0; b < BANDS; b++) {
            float4 band = sky[PX * PY + b];
            clear += max(band.x, 0.0) * band.y;
            counted += band.y;
        }
        gs_alpha_sky = smoothstep(0.03, 0.15, clear / max(counted, 1.0));
    }
    GroupMemoryBarrierWithGroupSync();
    uint w, h, d;
    alpha_light.GetDimensions(w, h, d);
    if (at.x >= w || at.y >= h || at.z >= d) return;
    float3 c = alpha_light[at];
    float has = energy(c);
    if (has <= 0.0) return;

    // Bilinearly sample the 160x90 diffuse points, sky shares, and local title
    // light around this froxel's screen column.
    float2 g = (float2(at.xy) + 0.5) / float2(w, h) * float2(PX, PY) - 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    float3 seen_there = 0;
    float local_sky = 0;
    float local_sum = 0, local_w = 0;
    for (int k = 0; k < 4; k++) {
        int2 pt = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float bw = (k & 1 ? f.x : 1.0 - f.x) * (k >> 1 ? f.y : 1.0 - f.y);
        uint q = uint(pt.y * PX + pt.x);
        uint at0 = q * 3;
        seen_there += bw * float3(points[at0].w, points[at0 + 1].w, points[at0 + 2].w);
        local_sky += bw * saturate(sky[q].w);
        if ((probe & ~4u) != 0) {
            float4 lt = sky[LOCAL_AT + q];
            if (lt.y > 0.0) {
                local_sum += bw * lt.x;
                local_w += bw;
            }
        }
    }

    float place_title = local_w > 0.0 ? local_sum / local_w : title_light();
    float lit = sky_lit_of(place_title);
    float view_open = max(lit * gs_alpha_sky, lit * outdoors_of(place_title));
    if (view_open >= 1.0) return;

    // Near the camera (inside the room) follow the slow room mean; further
    // along the ray blend toward the surface seen in that direction and allow
    // window light where sky cells sit in that direction.
    float far = (float(at.z) + 0.5) / float(d);
    float3 est = lerp(cells[CELLS].rgb, seen_there, far);
    float est_luma = dot(est, LUMA);
    float cap = most * max(est_luma, place_title);
    float open = max(view_open, local_sky * far);
    float top = lerp(cap, max(has, cap), open);
    if (has > top) {
        float scale = top / max(has, 1e-6);
        float3 clamped = c * scale;
        // When heavily clamped (sky miss indoors), shift the sky's blue/red
        // tint toward the room's own ambient hue.
        if (est_luma > 1e-5) {
            float3 room_tint = est * (top / est_luma);
            clamped = lerp(clamped, room_tint, saturate(1.0 - scale));
        }
        alpha_light[at] = clamped;
    }
}
#endif

#ifdef RAISE
RWTexture2D<uint> light : register(u0);
// A shade `s` (1: none) taken `k` far: mixed in up to 1, then raised to `k`
// (0.5 at 2: 0.25; 1.5 at 2: 2.25), within 0.02 to 4.
float stronger(float s, float k) {
    return k <= 1.0 ? lerp(1.0, s, k) : clamp(pow(max(s, 1e-4), k), 0.02, 4.0);
}

// The surface's normal across about 10 cm (2 to 24 texels) rather than one
// texel, each axis on the side nearer in depth; the texel's own `n` where
// both sides of an axis are off its surface (a silhouette). From the depth
// alone a low-poly surface (a shirt's back) has each triangle's flat normal,
// and the creases' shade and the facing, raised to a power, drew its
// triangles.
float3 wide_normal(int2 p, float2 size, float3 c, float3 n) {
    int s = int(clamp(0.1 * size.y / (2.0 * tan_y * max(c.z, 1e-3)), 2.0, 24.0));
    float3 l = seen(p + int2(-s, 0), size), r = seen(p + int2(s, 0), size);
    float3 u = seen(p + int2(0, -s), size), d = seen(p + int2(0, s), size);
    float tol = 0.1 * c.z;
    float el = abs(l.z - c.z), er = abs(r.z - c.z), eu = abs(u.z - c.z), ed = abs(d.z - c.z);
    if (min(el, er) > tol || min(eu, ed) > tol) return n;
    float3 dx = el < er ? c - l : r - c;
    float3 dy = eu < ed ? c - u : d - c;
    float3 w = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    return dot(w, c) > 0.0 ? -w : w;
}
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void raise(uint3 at : SV_DispatchThreadID) {
    float2 size = float2(width, height);
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 c;
    float3 n = normal_at(p, size, c);
    float noise = noise_at(p);
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 128.0);
    if (constant > 0.0) {
        float open = 1.0;
        if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
            float sum = 0.0;
            const int N = 12;
            for (int i = 0; i < N; i++) {
                float a = i * 2.399963 + noise * 6.2831853;
                float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
                float3 v = seen(p + int2(round(o)), size) - c;
                float vv = dot(v, v);
                float over = dot(v, n) - 0.004 * c.z - 0.005;
                sum += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
            }
            open = saturate(1.0 - strength * 2.0 * sum / N);
        }
        light[p] = pack(float3(1.0, 0.98, 0.94) * constant * open);
        return;
    }
    // How much the game's own light is shaded indoors (`probe`'s second
    // byte, `MUD_AMBIENT_SHADE_INDOORS`; 0: not, as before), by how far
    // this is indoors (0 to 3.98 in 64ths: up to 1 mixed in, above it a
    // power, more contrast); with it, the normal across a wider span
    // (`wide_normal`).
    float shade_in = float((probe >> 8) & 255u) / 64.0;
    if (shade_in > 0.0) shade_in *= 1.0 - outdoors();
    // Out of doors the same for the creases alone (`probe`'s fourth byte,
    // `MUD_AMBIENT_SHADE_OUTDOORS`; 0: not, as before): with ray tracing
    // off every ray of the game's misses, so its light in the shade is the
    // sky's on every surface, with no corner, wall foot or underside darker.
    float shade_out = float(probe >> 24) / 64.0;
    if (shade_out > 0.0) shade_out *= outdoors();
    if (shade_in > 0.0 || shade_out > 0.0) n = wide_normal(p, size, c, n);
    // Between the four points around, those at its own depth first.
    uint q[4];
    float w[4];
    around(p, size, c.z, noise, q, w);
    float4 sr = 0, sg = 0, sb = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        uint at0 = q[k] * 3;
        sr += w[k] * points[at0];
        sg += w[k] * points[at0 + 1];
        sb += w[k] * points[at0 + 2];
        sum += w[k];
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found_u = all + 1.2 * float3(dot(sr.xyz, n), dot(sg.xyz, n), dot(sb.xyz, n)) / sum;
    found_u = clamp(found_u, 0.2 * all, 2.5 * all);
    found_u = lerp(found_u, cells[CELLS].rgb, 0.2) * level;

    float3 was = unpack(light[p]);
    bool is_bad = garbage(was);
    if (is_bad) was = 0.0;
    float left = dot(was, LUMA);
    float has = left;
    float ramp = fresh > 0.0 ? saturate(cells[CELLS].a / fresh) : 1.0;
    float typical = title_light() * ramp;
    float hole = typical > 0.0 ? 1.0 - smoothstep(0.05, 0.25, has / typical) : 1.0;
    float est_u = max(dot(found_u, LUMA), 1e-6);
    float most_r = lerp(1.0, most, ramp);
    bool is_probe = (probe & 1u) != 0 && (at.x & 15) == 0 && (at.y & 15) == 0;

    // Since 0 <= open <= 1, `estimate <= est_u`: when `typical >= est_u`,
    // `hole == 0`, and `typical * most >= est_u * most_r`, crease AO cannot
    // change `lack`, `top`, or `written` (outdoors: skips 12-tap SSAO).
    float open = 1.0;
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0
        && (is_probe || shade_in > 0.0 || shade_out > 0.0 || typical < est_u || hole > 0.0 || typical * most < est_u * most_r))
    {
        float ao_sum = 0.0;
        const int N = 12;
        float inv_r2 = rcp(radius * radius);
        for (int i = 0; i < N; i++) {
            float a = i * 2.399963 + noise * 6.2831853;
            float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            ao_sum += max(over, 0.0) * rsqrt(vv + 1e-6) * saturate(1.0 - vv * inv_r2);
        }
        open = saturate(1.0 - strength * 2.0 * ao_sum / N);
    }
    float3 found = found_u * open;
    float estimate = max(dot(found, LUMA), 1e-6);
    float top = max(estimate * most_r, typical * most);
    // Indoors, the game's own light at most `room_most` times the estimate
    // (`probe`'s third byte / 32, `MUD_AMBIENT_INDOOR_MOST`; 0: as
    // above), by how far this is indoors: there its light is the sky's its
    // missed rays return, noisy, and beside a window 4 to 6 times the
    // room's (a red bed lit 1.75 against the estimate's 0.31 showed white).
    // (The floor below keeps a room from falling dark by it.)
    float room_most = float((probe >> 16) & 255u) / 32.0;
    if (room_most > 0.0) top = lerp(top, estimate * room_most, 1.0 - outdoors());
    float lack = saturate(1.0 - typical / estimate);
    float lift = max(lack, hole);
    bool clamped = has > top;
    if (clamped) {
        was *= top / max(has, 1e-6);
    }
    float3 written = lift > 0.0 ? max(was, found * lift) : was;
    // The game's own light here before its history: the points' around
    // (`LOCAL_RAW`, those at this depth first), or its typical light.
    float ref_sum = 0.0, ref_w = 0.0;
    if (shade_in > 0.0 || shade_out > 0.0) {
        for (int k = 0; k < 4; k++) {
            float4 lr = sky[LOCAL_RAW + q[k]];
            if (lr.y > 0.0) {
                ref_sum += w[k] * lr.x;
                ref_w += w[k];
            }
        }
    }
    float ref_l = ref_w > 0.0 ? ref_sum / ref_w : typical;
    // Both shadings below are bounds on what is written, not products: it
    // is the history the game's resolve blends the next frame from, and a
    // product is taken again each frame. Standing still that settles; moving,
    // the last frame's shade lands on other pixels and is multiplied in
    // again, and its pattern built up and crawled (indoors at 2, 2026-12-04).
    bool shaded = false;
    // Indoors the game's own light shaded as the estimate's (`shade_in`):
    // with its rays all missing (no ray tracing) it is the same sky light on
    // every surface, flat (walls, doors, the characters); here darker in the
    // creases (`open`) and on surfaces facing away from the light the
    // estimate found, brighter facing it (0.5 to 1.5 of its mean), as far as
    // the estimate found light against it. Darker: no lighter than that share
    // of the light without history (the estimate lifted, or the game's own
    // before its history within `top`); brighter: no darker than it.
    if (shade_in > 0.0) {
        float mean = dot(all, LUMA) * level;
        float facing = clamp(est_u / max(mean, 1e-6), 0.5, 1.5);
        float base = max(est_u * lift, min(ref_l, top));
        float shade = open * lerp(1.0, facing, saturate(mean / max(base, 1e-6)));
        float target = base * stronger(shade, shade_in);
        float now_l = dot(written, LUMA);
        if (now_l > target && target < base) {
            written *= target / max(now_l, 1e-6);
            shaded = true;
        } else if (now_l < target && target > base) {
            written = now_l > 1e-6 ? written * (target / now_l) : found_u * (target / est_u);
            shaded = true;
        }
    }
    // Out of doors (`shade_out`): the creases take away their share of the
    // game's light here before its history (`ref_l`), and no more: no
    // lighter than that share of it, and what is above it stays. Where the
    // creases leave all open, or nothing is known of that light (0: a room,
    // or with ray tracing on a frame its builder rests, the points from
    // long before), nothing changes. (Bounded by that share alone, a light
    // of 0 made whole walls and the player black, 2026-12-04.)
    if (shade_out > 0.0 && open < 1.0 && ref_l > 0.0 && ref_l < 1e30) {
        float s = stronger(open, shade_out);
        float now_l = dot(written, LUMA);
        float target = max(ref_l * s, now_l - ref_l * (1.0 - s));
        if (now_l > target) {
            written *= target / max(now_l, 1e-6);
            shaded = true;
        }
    }
    // Never darker than the floor (`MUD_AMBIENT_FLOOR`), the creases
    // shaded as the estimate's: where direct light alone left black indoors
    // the light of a constant, while out of doors the title's own light,
    // above it, stays (the constant alone, `constant:<level>`, takes its
    // place there too).
    // (Above 0 the floor is shaded as the estimate: brighter where a
    // surface faces the light the estimate found, darker where it faces
    // away, by its light against its mean (0.5 to 1.5), as far as it found
    // light against the floor, and flat where it found none. Below 0: flat,
    // `MUD_AMBIENT_FLOOR_SHAPED=0`.)
    // Scaled to the place: none out of doors, by day or by night (the
    // title's own light is the place's there: a floor lifted the night into
    // a flat grey), and never above the light the screen shows (its slow
    // mean), so that a room at night stays as dark as it is.
    // (`MUD_AMBIENT_FLOOR_BRIGHT`, its magnitude 8 above the floor's:
    // never above the screen's bright light, its 97th part, rather than its
    // mean. A room lit through its windows by day shows little but them,
    // and its mean held the floor at a fraction of what was asked: dark at
    // any setting. A room at night with no lamp has no bright light either.)
    bool floored = false;
    float floor_at = abs(floor_light);
    bool by_bright = floor_at >= 8.0;
    if (by_bright) floor_at -= 8.0;
    float floor_ref = dot(cells[CELLS].rgb, LUMA);
    if (by_bright) floor_ref = max(floor_ref, asfloat(stats.Load(KEPT_AT)));
    float f = min(floor_at, floor_ref) * (1.0 - outdoors());
    if (floor_light != 0.0 && f > 0.0) {
        float shape = 1.0;
        if (floor_light > 0.0) {
            float mean = dot(all, LUMA) * level;
            float facing = clamp(dot(found_u, LUMA) / max(mean, 1e-6), 0.5, 1.5);
            shape = lerp(1.0, facing, saturate(mean / f));
        }
        // Indoors with the shading (`shade_in`) the floor also follows the
        // estimate's spread over the room, its light here against the
        // screen's mean (0.25 to 2), with the facing in full: at one level it
        // lifted every wall away from the windows to the same light, the
        // facing let go of where the estimate was below the floor (the dark
        // parts), and rooms looked flat.
        if (shade_in > 0.0) {
            float mean = dot(all, LUMA) * level;
            float facing = clamp(dot(found_u, LUMA) / max(mean, 1e-6), 0.5, 1.5);
            float spread = clamp(mean / max(dot(cells[CELLS].rgb, LUMA), 1e-6), 0.25, 2.0);
            shape = shade_in <= 1.0 ? lerp(shape, facing * spread, shade_in) : stronger(facing * spread, shade_in);
        }
        float3 least = float3(1.0, 0.98, 0.94) * f * shape * open;
        floored = any(written < least);
        written = max(written, least);
    }
    if (p.x == int(width / 2u) && p.y == int(height / 2u)) {
        stats.Store4(DIAG_AT + 64, asuint(float4(typical, estimate, dot(cells[CELLS].rgb, LUMA), asfloat(stats.Load(KEPT_AT)))));
        stats.Store4(DIAG_AT + 80, asuint(float4(outdoors(), f, dot(written, LUMA), lift)));
        stats.Store3(DIAG_AT + 96, asuint(float3(has, floor_at, by_bright ? 1.0 : 0.0)));
        float4 sky_probe = asfloat(stats.Load4(PROBE_AT));
        stats.Store4(DIAG_AT + 112, asuint(float4(asfloat(stats.Load(SKYREF_AT)), sky_probe.w, shut(), 1.0)));
    }
#ifdef FLASH_GUARD
    // A one-frame white flash (2026-12-07): whatever above blew up, a
    // non-finite or far too bright light is not written this frame.
    {
        bool bad_w = any(isnan(written)) || any(isinf(written));
        float wl = bad_w ? 0.0 : dot(written, LUMA);
        float bound = 8.0 * max(max(left, dot(cells[CELLS].rgb, LUMA)), 1e-3);
        if (bad_w) written = was;
        else if (wl > bound) written *= bound / wl;
        if (any(isnan(written)) || any(isinf(written))) written = 0.0;
    }
#endif
    if (is_bad || clamped || lift > 0.0 || floored || shaded) {
        light[p] = pack(written);
    }
    if (is_probe) {
        uint ignored;
        stats.InterlockedAdd(0, 1, ignored);
        stats.InterlockedAdd(4, uint(min(left, 1000.0) * 256.0), ignored);
        stats.InterlockedAdd(8, uint(min(dot(found, LUMA), 1000.0) * 256.0), ignored);
        stats.InterlockedAdd(12, uint(min(dot(written, LUMA), 1000.0) * 256.0), ignored);
    }
}
#endif

#ifdef SKY
// The title's sky probe (R9G9B9E5 cube): what its program for the rays that
// miss (`CS_RayMiss`) returns, more or less.
TextureCube<float3> sky_probe : register(t1);
SamplerState smooth : register(s0);

// Directions spread evenly over the sphere (a Fibonacci spiral).
float3 probe_dir(uint i) {
    float z = 1.0 - (float(i) + 0.5) * (2.0 / PROBE_N);
    float r = sqrt(saturate(1.0 - z * z));
    float a = float(i) * 2.399963;
    return float3(r * cos(a), z, r * sin(a));
}
float3 probe_at(uint i) {
    float3 c = max(sky_probe.SampleLevel(smooth, probe_dir(i), 0.0), 0.0);
    return any(isnan(c)) || any(isinf(c)) ? 0.0 : c;
}

groupshared float4 gs_spos[64];
groupshared float gs_lo[64];
groupshared float gs_hi[64];
groupshared uint gs_bcnt[BANDS];
groupshared uint gs_bclr[BANDS];
groupshared uint gs_pbins[BINS];
groupshared float gs_ptop;
groupshared float3 gs_psum[64];

// Standalone 1-group pass that computes the 8 elevation sky bands (used by
// live runs where `gather` already populated `sky[0..PX*PY]`).
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void sky_bands(uint3 gtid : SV_GroupThreadID) {
    uint tid = gtid.x;
    float lo = 1.0, hi = -1.0;
    for (uint i = tid; i < CELLS; i += 64u) {
        float y = normalize(cells[CELLS + 1 + i].xyz + float3(0, 0, 1e-6)).y;
        lo = min(lo, y);
        hi = max(hi, y);
    }
    gs_lo[tid] = lo;
    gs_hi[tid] = hi;
    if (tid < BANDS) {
        gs_bcnt[tid] = 0u;
        gs_bclr[tid] = 0u;
    }
    GroupMemoryBarrierWithGroupSync();
    for (uint s = 32u; s > 0u; s >>= 1u) {
        if (tid < s) {
            gs_lo[tid] = min(gs_lo[tid], gs_lo[tid + s]);
            gs_hi[tid] = max(gs_hi[tid], gs_hi[tid + s]);
        }
        GroupMemoryBarrierWithGroupSync();
    }
    float low = gs_lo[0], high = gs_hi[0];
    float tall = max(high - low, 1e-4) / BANDS;
    for (uint j = tid; j < CELLS; j += 64u) {
        float4 c = cells[CELLS + 1 + j];
        float y = normalize(c.xyz + float3(0, 0, 1e-6)).y;
        uint b = min(uint((y - low) / tall), BANDS - 1u);
        uint ig;
        InterlockedAdd(gs_bcnt[b], 1u, ig);
        if (c.z > 900.0) InterlockedAdd(gs_bclr[b], 1u, ig);
    }
    GroupMemoryBarrierWithGroupSync();
    if (tid < BANDS) {
        float counted = float(gs_bcnt[tid]);
        float clear = float(gs_bclr[tid]);
        sky[PX * PY + tid] = float4(counted > 0.0 ? clear / counted : -1.0, counted, low, high);
    }
    // How long the sky has been out of the view (`shut`): back to 0 as the
    // sky is seen (as the mirror's `gs_msky_open` counts it), otherwise up
    // by the frame's seconds (`dt`; 0: the memory off, kept at 0); and no
    // further than the game's own light has fallen below what it was out
    // under the sky (`SKYREF_AT`: followed while the sky is in view, kept
    // otherwise). Without rays the game's light out of doors is the sky's
    // whichever way the camera looks (its probes' rays go up, off the
    // screen, and miss): looking down at the road in a shadow, no sky in
    // view, counted as a room, and the indoor limit bounded the light by the
    // dark ground's until the screen was dark. In a room its light is the
    // room's (its rays meet the walls on screen), a fraction of it.
    if (tid == 0u) {
        float clear = 0.0, counted = 0.0;
        for (uint k = 0u; k < BANDS; k++) {
            clear += float(gs_bclr[k]);
            counted += float(gs_bcnt[k]);
        }
        float seen = smoothstep(0.03, 0.15, clear / max(counted, 1.0));
        float t = title_light();
        float ref = asfloat(stats.Load(SKYREF_AT));
        if (!(ref >= 0.0 && ref < 1e30)) ref = 0.0;
        if (dt > 0.0 && seen >= 0.5 && t > 0.0) ref = ref > 0.0 ? lerp(ref, t, 0.1) : t;
        stats.Store(SKYREF_AT, asuint(ref));
        // (Nothing seen yet out under the sky: the room as before.)
        float darker = ref > 0.0 ? 1.0 - smoothstep(0.35, 0.6, t / ref) : 1.0;
        float was = shut();
        stats.Store(SHUT_AT, asuint(dt > 0.0 ? min(was + dt / SHUT_SECONDS, min(1.0 - seen, darker)) : 0.0));
    }
}

// Fast local-gate smoothing for live runs where `gather` already wrote
// `sky[0..PX*PY]` and `sky_bands` wrote `sky[PX*PY..PX*PY+BANDS]`.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void sky_local(uint3 at : SV_DispatchThreadID) {
    if (at.x >= PX || at.y >= PY) return;
    float2 size = float2(width, height);
    float4 raw_here = sky[LOCAL_RAW + at.y * PX + at.x];
    float ref_z = raw_here.y > 0.0 ? raw_here.z : seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size).z;
    float local_sum = 0.0, local_w = 0.0;
    for (int dy = -4; dy <= 4; dy += 2) {
        for (int dx = -4; dx <= 4; dx += 2) {
            int2 nb = clamp(int2(at.xy) + int2(dx, dy), int2(0, 0), int2(PX, PY) - 1);
            float4 s = sky[LOCAL_RAW + uint(nb.y * PX + nb.x)];
            if (s.y <= 0.0) continue;
            float dz = abs(s.z - ref_z) / max(ref_z, 0.1);
            float w = s.y / (0.15 + dz);
            local_sum += w * s.x;
            local_w += w;
        }
    }
    sky[LOCAL_AT + at.y * PX + at.x] = local_w > 0.0 ? float4(local_sum / local_w, 1.0, 0.0, 0.0) : float4(0.0, 0.0, 0.0, 0.0);
}

// Full standalone sky pass (for the frame replayer's `--reflect`): LDS-tiled
// sky share at 160x90, depth-aware LOCAL_AT filter, parallel 8 elevation bands,
// and optional sky probe sampling when `fresh > 0`.
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void sky_share(uint3 at : SV_DispatchThreadID, uint3 gid : SV_GroupID, uint gi : SV_GroupIndex) {
    bool valid = at.x < PX && at.y < PY;
    float2 size = float2(width, height);
    float3 p = valid ? seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size) : float3(0, 0, 1);
    float r2 = 0.25 + 0.0025 * p.z * p.z;
    float whole = 0, share = 0;
    float3 toward = 0, open = 0;
    for (uint base = 0u; base < CELLS; base += 64u) {
        gs_spos[gi] = cells[CELLS + 1 + base + gi];
        GroupMemoryBarrierWithGroupSync();
        if (valid) {
            for (uint k = 0u; k < 64u; k++) {
                float4 c = gs_spos[k];
                float3 d = c.xyz - p;
                float dd = dot(d, d);
                float w = c.w * rcp(dd + r2);
                float3 dir = d * rsqrt(dd + 0.25 * r2);
                whole += w;
                toward += w * dir;
                if (c.z > 900.0) {
                    share += w;
                    open += w * dir;
                }
            }
        }
        GroupMemoryBarrierWithGroupSync();
    }
    if (valid) {
        whole = max(whole, 1e-6);
        share /= whole;
        sky[at.y * PX + at.x] = float4(open / whole - share * (toward / whole), share);
        float4 raw_here = sky[LOCAL_RAW + at.y * PX + at.x];
        float ref_z = raw_here.y > 0.0 ? raw_here.z : p.z;
        float local_sum = 0.0, local_w = 0.0;
        for (int dy = -4; dy <= 4; dy += 2) {
            for (int dx = -4; dx <= 4; dx += 2) {
                int2 nb = clamp(int2(at.xy) + int2(dx, dy), int2(0, 0), int2(PX, PY) - 1);
                float4 s = sky[LOCAL_RAW + uint(nb.y * PX + nb.x)];
                if (s.y <= 0.0) continue;
                float dz = abs(s.z - ref_z) / max(ref_z, 0.1);
                float w = s.y / (0.15 + dz);
                local_sum += w * s.x;
                local_w += w;
            }
        }
        sky[LOCAL_AT + at.y * PX + at.x] = local_w > 0.0 ? float4(local_sum / local_w, 1.0, 0.0, 0.0) : float4(0.0, 0.0, 0.0, 0.0);
    }
    // Group (0, 0) computes the 8 elevation bands (and sky probe if `fresh > 0`)
    // in parallel across its 64 threads (uniform control flow for the group).
    if (gid.x == 0u && gid.y == 0u) {
        float lo = 1.0, hi = -1.0;
        for (uint i = gi; i < CELLS; i += 64u) {
            float y = normalize(cells[CELLS + 1 + i].xyz + float3(0, 0, 1e-6)).y;
            lo = min(lo, y);
            hi = max(hi, y);
        }
        gs_lo[gi] = lo;
        gs_hi[gi] = hi;
        if (gi < BANDS) {
            gs_bcnt[gi] = 0u;
            gs_bclr[gi] = 0u;
        }
        GroupMemoryBarrierWithGroupSync();
        for (uint s = 32u; s > 0u; s >>= 1u) {
            if (gi < s) {
                gs_lo[gi] = min(gs_lo[gi], gs_lo[gi + s]);
                gs_hi[gi] = max(gs_hi[gi], gs_hi[gi + s]);
            }
            GroupMemoryBarrierWithGroupSync();
        }
        float low = gs_lo[0], high = gs_hi[0];
        float tall = max(high - low, 1e-4) / BANDS;
        for (uint j = gi; j < CELLS; j += 64u) {
            float4 c = cells[CELLS + 1 + j];
            float y = normalize(c.xyz + float3(0, 0, 1e-6)).y;
            uint b = min(uint((y - low) / tall), BANDS - 1u);
            uint ig;
            InterlockedAdd(gs_bcnt[b], 1u, ig);
            if (c.z > 900.0) InterlockedAdd(gs_bclr[b], 1u, ig);
        }
        GroupMemoryBarrierWithGroupSync();
        if (gi < BANDS) {
            float counted = float(gs_bcnt[gi]);
            float clear = float(gs_bclr[gi]);
            sky[PX * PY + gi] = float4(counted > 0.0 ? clear / counted : -1.0, counted, low, high);
        }
        if (fresh > 0.0) {
            if (gi < BINS) gs_pbins[gi] = 0u;
            GroupMemoryBarrierWithGroupSync();
            float3 samples[4];
            for (uint k = 0u; k < 4u; k++) {
                float3 sc = probe_at(gi + k * 64u);
                samples[k] = sc;
                uint ig;
                InterlockedAdd(gs_pbins[octave(dot(sc, LUMA))], 1u, ig);
            }
            GroupMemoryBarrierWithGroupSync();
            if (gi == 0u) {
                uint bins[BINS];
                for (uint o = 0u; o < BINS; o++) bins[o] = gs_pbins[o];
                gs_ptop = 8.0 * max(quantile(bins, 0.5), 1e-6);
            }
            GroupMemoryBarrierWithGroupSync();
            float top = gs_ptop;
            float3 psum = 0;
            for (uint k = 0u; k < 4u; k++) {
                float3 sc = samples[k];
                float l = dot(sc, LUMA);
                psum += l > top ? sc * (top / l) : sc;
            }
            gs_psum[gi] = psum;
            GroupMemoryBarrierWithGroupSync();
            for (uint s = 32u; s > 0u; s >>= 1u) {
                if (gi < s) gs_psum[gi] += gs_psum[gi + s];
                GroupMemoryBarrierWithGroupSync();
            }
            if (gi == 0u) {
                stats.Store4(PROBE_AT, asuint(float4(gs_psum[0] / PROBE_N, 1.0)));
            }
        }
    }
}

// Parallel 64-thread sky probe sampler run after `CS_RayMiss` (4 cached
// cube fetches per lane instead of 512 serial fetches on 1 thread).
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void sample_probe(uint3 gtid : SV_GroupThreadID) {
    uint tid = gtid.x;
    if (fresh <= 0.0) {
        if (tid == 0u) stats.Store4(PROBE_AT, asuint(float4(0, 0, 0, 0)));
        return;
    }
    if (tid < BINS) gs_pbins[tid] = 0u;
    GroupMemoryBarrierWithGroupSync();
    float3 samples[4];
    for (uint k = 0u; k < 4u; k++) {
        float3 sc = probe_at(tid + k * 64u);
        samples[k] = sc;
        uint ig;
        InterlockedAdd(gs_pbins[octave(dot(sc, LUMA))], 1u, ig);
    }
    GroupMemoryBarrierWithGroupSync();
    if (tid == 0u) {
        uint bins[BINS];
        for (uint o = 0u; o < BINS; o++) bins[o] = gs_pbins[o];
        gs_ptop = 8.0 * max(quantile(bins, 0.5), 1e-6);
    }
    GroupMemoryBarrierWithGroupSync();
    float top = gs_ptop;
    float3 psum = 0;
    for (uint k = 0u; k < 4u; k++) {
        float3 sc = samples[k];
        float l = dot(sc, LUMA);
        psum += l > top ? sc * (top / l) : sc;
    }
    gs_psum[tid] = psum;
    GroupMemoryBarrierWithGroupSync();
    for (uint s = 32u; s > 0u; s >>= 1u) {
        if (tid < s) gs_psum[tid] += gs_psum[tid + s];
        GroupMemoryBarrierWithGroupSync();
    }
    if (tid == 0u) {
        stats.Store4(PROBE_AT, asuint(float4(gs_psum[0] / PROBE_N, 1.0)));
    }
}
#endif

#ifdef MIRROR
// The reflections the title resolved: what a pixel reflects is no more
// than `most` times the light the estimate has for the reflected direction,
// except where the sky is seen that way; `air` (`least`) times it at least.
RWTexture2D<uint> light : register(u0);
groupshared float4 gs_mbands[BANDS];
groupshared float gs_msky_open;
groupshared float gs_mglobal_open;
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void mirror(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < BANDS) gs_mbands[gi] = sky[PX * PY + gi];
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u) {
        float clear = 0, counted = 0;
        for (uint k = 0u; k < BANDS; k++) {
            float4 band = gs_mbands[k];
            clear += max(band.x, 0.0) * band.y;
            counted += band.y;
        }
        gs_msky_open = smoothstep(0.03, 0.15, clear / max(counted, 1.0));
        float gt = title_light();
        float gl = room_sky_lit_of(gt);
        float go = 0.0;
        if (constant >= 0.0) go = max(go, gl * gs_msky_open);
        if (constant > -1.5) go = max(go, gl * outdoors_of(gt));
        gs_mglobal_open = go;
    }
    GroupMemoryBarrierWithGroupSync();
    // (The readout, `DIAG_AT`: at the centre of the picture, what the view
    // says and how far this pixel got; the last float of the second four is
    // the stage: 1 the whole view out of doors, 2 sky, 3 the place out of
    // doors, 4 sky the reflected way, 5 bounded, 6 under the bound.)
    bool diag = at.x == width / 2u && at.y == height / 2u;
    if (diag) {
        float gt = title_light();
        stats.Store4(DIAG_AT, asuint(float4(gs_mglobal_open, gs_msky_open, gt, room_sky_lit_of(gt))));
        stats.Store4(DIAG_AT + 16, asuint(float4(outdoors_of(gt), 0.0, 0.0, 1.0)));
        stats.Store4(DIAG_AT + 32, asuint(float4(0.0, 0.0, 0.0, 0.0)));
        stats.Store4(DIAG_AT + 48, asuint(float4(0.0, 0.0, 0.0, jump)));
    }
    // Out of doors, the reflections the way below the horizon (`below`, the
    // sixteenth word, `MUD_REFLECT_BELOW`; 0: off, as before), by the
    // world's up in the view's axes (the third, fourth and ninth words,
    // unused here otherwise). With it every pixel is looked at, out of doors
    // too.
    float3 up_view = float3(strength, radius, follow);
    float below = level > 0.0 && dot(up_view, up_view) > 0.5 ? saturate(floor_light) : 0.0;
    // Global-gate outdoor fast path: entire workgroup exits before any depth
    // or texture reads.
    if (probe == 0u && air <= 0.0 && below <= 0.0 && gs_mglobal_open >= 1.0) return;
    if (at.x >= width || at.y >= height) return;
    float2 size = float2(width, height);
    int2 p = int2(at.xy);
    float3 c = seen(p, size);
    // The sky itself (checked before loading 4 neighbor depths in `normal_at`).
    if (diag) stats.Store(DIAG_AT + 28, asuint(2.0));
    if (c.z > 900.0) return;

    uint q[4];
    float w[4];
    around(p, size, c.z, noise_at(p), q, w);
    float local_sum = 0, local_w = 0;
    if (probe != 0u) {
        for (int k = 0; k < 4; k++) {
            float4 lt = sky[LOCAL_AT + q[k]];
            if (lt.y > 0.0) {
                local_sum += w[k] * lt.x;
                local_w += w[k];
            }
        }
    }
    float place_title = local_w > 0.0 ? local_sum / local_w : title_light();
    float lit = room_sky_lit_of(place_title);
    float view_open = 0.0;
    if (constant >= 0.0) view_open = max(view_open, lit * gs_msky_open);
    if (constant > -1.5) view_open = max(view_open, lit * outdoors_of(place_title));
    if (diag) {
        stats.Store3(DIAG_AT + 20, asuint(float3(place_title, lit, 3.0)));
        stats.Store(DIAG_AT + 32, asuint(view_open));
    }
    // Local-gate outdoor fast path: skip neighbor depths, SH, unpack, and write.
    if (view_open >= 1.0 && air <= 0.0 && below <= 0.0) return;

    float3 l = seen(p + int2(-1, 0), size), r_nb = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d_nb = seen(p + int2(0, 1), size);
    // Water with its edges kept (`MUD_REFLECT_WATER_EDGES`, the sixteenth
    // word at -1): a pixel at the edge of the water (a bridge, a pier, a
    // boat) is left as the game made it.
    bool water_edges = floor_light < -0.5;
    if (water_edges) {
        float edge = max(max(abs(l.z - c.z), abs(r_nb.z - c.z)), max(abs(u.z - c.z), abs(d_nb.z - c.z)));
        if (edge > 0.05 * c.z) return;
    }
    float3 dx = abs(l.z - c.z) < abs(r_nb.z - c.z) ? c - l : r_nb - c;
    float3 dy = abs(u.z - c.z) < abs(d_nb.z - c.z) ? c - u : d_nb - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    float3 r = reflect(normalize(c), n);

    float4 sr = 0, sg = 0, sb = 0, so = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        uint at0 = q[k] * 3;
        sr += w[k] * points[at0];
        sg += w[k] * points[at0 + 1];
        sb += w[k] * points[at0 + 2];
        so += w[k] * sky[q[k]];
        sum += w[k];
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = all + 1.5 * float3(dot(sr.xyz, r), dot(sg.xyz, r), dot(sb.xyz, r)) / sum;
    if (water_edges) {
        // (Bounded by brightness only: the colour of the light around.)
        float la = dot(all, LUMA);
        float lf = dot(found, LUMA);
        found = la > 1e-6 ? all * clamp(lf / la, 0.1, 3.0) * level : all * level;
    } else {
        found = clamp(found, 0.1 * all, 3.0 * all) * level;
    }
    // Where the sky is seen that way: by the points around for directions
    // into the picture, by the view's bands of height for those back
    // towards the eye (which the screen does not show).
    float near_open = saturate(so.w / sum + 2.0 * dot(so.xyz, r) / sum);
    float4 lowest = gs_mbands[0];
    float b = saturate((r.y - lowest.z) / max(lowest.w - lowest.z, 1e-4)) * BANDS - 0.5;
    uint b0 = uint(clamp(floor(b), 0.0, BANDS - 1.0)), b1 = min(b0 + 1, BANDS - 1);
    float s0 = gs_mbands[b0].x, s1 = gs_mbands[b1].x;
    s0 = s0 < 0.0 ? max(s1, 0.0) : s0;
    s1 = s1 < 0.0 ? s0 : s1;
    float far_open = lerp(s0, s1, saturate(b - float(b0)));
    // Indoors (`jump` > 0, `MUD_REFLECT_ROOM`; the view's own light not
    // the sky's, the gate of the whole view): neither the sky around the
    // place in any direction (a bed beside a window) nor the bands of height
    // (directions off the top of the view: a ceiling indoors, not the sky,
    // while a window high in the view showed sky there) keep the title's
    // reflection; only the sky the reflected direction meets on screen does,
    // and that by `jump` - 1 (`MUD_REFLECT_INDOOR_SKY`; 0: none, the
    // room's light then: a floor facing a window, rough as most are, showed
    // the sky's speckled white).
    float enclosed = 0.0;
    if (jump > 0.0) {
        enclosed = 1.0 - saturate(gs_mglobal_open);
        near_open = lerp(near_open, saturate(jump - 1.0) * saturate(2.0 * dot(so.xyz, r) / sum), enclosed);
        far_open *= 1.0 - enclosed;
    }
    float open = max(lerp(far_open, near_open, saturate(r.z * 2.0)), view_open);
    // Out of doors (`below`): without traced rays the title's reflection is
    // the sky's whichever way its ray went, where on the console it met the
    // ground, the road or the underside of a bridge the way below the
    // horizon (a painted girder facing the road under it showed the sky's
    // blue). There it goes toward the light the estimate has for that way
    // (`found`), never brighter than the title's: from the horizon to about
    // 11 degrees under it, by `below`.
    float height = dot(r, up_view);
    float under = 0.0;
    if (below > 0.0) {
        float dn = saturate(-height * 5.0);
        under = below * (1.0 - enclosed) * dn * dn * (3.0 - 2.0 * dn);
    }
    if (diag) stats.Store3(DIAG_AT + 36, asuint(float3(near_open, far_open, open)));
    if (diag) stats.Store(DIAG_AT + 28, asuint(4.0));
    if (diag) stats.Store(DIAG_AT + 108, asuint(below > 0.0 ? height : -9.0));
    if (open >= 1.0 && air <= 0.0 && under <= 0.0) return;

    float3 was = unpack(light[p]);
    bool scrubbed = false;
    if (water_edges && (garbage(was) || any(isnan(was)) || any(isinf(was)))) {
        was = found;
        scrubbed = true;
    }
    float has = energy(was);
    float had = has;
    float that_way = dot(found, LUMA);
    bool turned = false;
    if (under > 0.0 && that_way > 1e-5) {
        float3 toward = found * min(1.0, has / that_way);
        was = lerp(was, toward, under);
        has = energy(was);
        turned = true;
    }
    // No less than `most` times this place's title light either; but
    // indoors (the room rule) by the room's light alone: there the title's
    // light is the sky's its missed rays return, and a bed beside a window,
    // its bound at twice that (2.1 against the room's 0.13), shone white.
    float cap = most * lerp(max(dot(found, LUMA), place_title), dot(found, LUMA), enclosed);
    float top = lerp(cap, max(has, cap), open);
    if (diag) {
        stats.Store4(DIAG_AT + 48, asuint(float4(has, top, dot(found, LUMA), jump)));
        stats.Store(DIAG_AT + 28, asuint(has > top ? 5.0 : 6.0));
        // (Turned the way below the horizon: what the game had, what it
        // became, the light that way.)
        if (turned) {
            stats.Store3(DIAG_AT + 48, asuint(float3(had, has, that_way)));
            stats.Store(DIAG_AT + 28, asuint(7.0));
        }
    }
    bool modified = turned || scrubbed;
    if (has > top) {
        float scale = top / max(has, 1e-6);
        was *= scale;
        // When heavily clamped (sky miss indoors, not a nearby colored SSR
        // hit), shift the sky's blue/purple tint toward the directional room
        // color.
        float fl = dot(found, LUMA);
        if (fl > 1e-5) {
            float3 room_tint = found * (top / fl);
            was = lerp(was, room_tint, smoothstep(0.45, 0.1, scale));
        }
        modified = true;
    }
    if (air > 0.0) {
        float3 floor_v = air * found;
        if (any(floor_v > was)) {
            was = max(was, floor_v);
            modified = true;
        }
    }
    if (modified) {
        light[p] = pack(was);
    }
}
#endif
"#;

/// Extended stand-in passes sharing `RS_EXT` and the `extra` buffer (`u5`:
/// cached `CameraFrame`, up to 32 off-screen local lights, and `640x360` linear
/// depth). Kept separate from [`SOURCE`] / `RS` so the frame replayer's
/// `ambient_pipelines` and `reflect_pipelines` keep their exact root signature.
const SOURCE_EXT: &str = r#"
#define RS_EXT "RootConstants(num32BitConstants=16, b0), DescriptorTable(SRV(t0)), DescriptorTable(SRV(t1)), DescriptorTable(SRV(t2)), DescriptorTable(UAV(u0)), UAV(u1), UAV(u2), UAV(u3), UAV(u4), UAV(u5), StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR)"
#define CX 64
#define CY 36
#define CELLS (CX * CY)
#define PX 160
#define PY 90
#define BANDS 8
#define LOCAL_RAW (PX * PY + BANDS)
#define LOCAL_AT  (LOCAL_RAW + PX * PY)
#define TITLE_AT 192
#define TALLY 64
#define BINS 32
#define PROBE_AT 208
#define SHUT_AT 228
#define OUT_FROM 0.1
#define OUT_TO 0.25
#define LIT_FROM 0.02
#define LIT_TO 0.06
#define CACHED_W 640
#define CACHED_H 360
#define EXTRA_LIGHTS 128
#define MAX_LIGHTS 32
#define EXTRA_DEPTH 1152

cbuffer Set : register(b0) {
    float level; float constant; float strength; float radius;
    float near; float tan_y; uint width; uint height;
    float follow; float most; float air; uint probe;
    float jump; float fresh; float rays_room; uint extra_u;
};
RWStructuredBuffer<float4> cells : register(u1);
RWStructuredBuffer<float4> points : register(u2);
RWByteAddressBuffer stats : register(u3);
RWStructuredBuffer<float4> sky : register(u4);
RWByteAddressBuffer extra : register(u5);
static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

float energy(float3 c) {
    return max(dot(c, LUMA), 0.65 * max(c.r, max(c.g, c.b)));
}

bool ok1(float v) { return !(isnan(v) || isinf(v)); }
bool ok3(float3 v) { return !(any(isnan(v)) || any(isinf(v))); }

bool garbage(float3 c) {
    float lo = min(c.r, c.b);
    float hi = max(c.r, c.b);
    return c.g < 0.1 * lo && lo > 0.35 * hi && hi > 0.15;
}

float title_light() { return asfloat(stats.Load(TITLE_AT)); }

float outdoors_of(float t) {
    float shown = max(dot(cells[CELLS].rgb, LUMA), 1e-6);
    return smoothstep(OUT_FROM, OUT_TO, t / shown);
}

float sky_lit_of(float t) {
    float4 sky_probe = asfloat(stats.Load4(PROBE_AT));
    if (sky_probe.w <= 0.0) return 1.0;
    return smoothstep(LIT_FROM, LIT_TO, t / max(energy(sky_probe.rgb), 1e-6));
}

// The sky-lit test for the light missed rays return (`bound_raymiss`):
// with `rays_room` above 0 (its fifteenth word; `MUD_REFLECT_RAYMISS_ROOM`,
// off; no other pass of these reads that word) a view with no sky in it for
// a while counts as a room here too (`SOURCE`'s `shut`), as for the
// reflections' bound. Off by default: bounded by the screen's light, a room
// once fell to black facing a wall (before the floor kept the room's light).
float rays_sky_lit_of(float t) {
    float lit = sky_lit_of(t);
    return rays_room > 0.0 ? min(lit, 1.0 - saturate(asfloat(stats.Load(SHUT_AT)))) : lit;
}

float noise_at(int2 p) {
    return frac(52.9829189 * frac(dot(float2(p), float2(0.06711056, 0.00583715))));
}

float3 unpack(uint v) {
    return float3(v & 511, (v >> 9) & 511, (v >> 18) & 511) * exp2(float(v >> 27) - 24.0);
}
uint pack(float3 c) {
    c = clamp(c, 0.0, 65408.0);
    float top = max(c.r, max(c.g, c.b));
    int e = clamp(int(floor(log2(max(top, 1e-9)))) + 16, 0, 31);
    float scale = exp2(float(24 - e));
    if (top * scale >= 511.5) { e = min(e + 1, 31); scale = exp2(float(24 - e)); }
    uint3 m = min(uint3(c * scale + 0.5), 511u);
    return m.r | (m.g << 9) | (m.b << 18) | (uint(e) << 27);
}

struct CamFrame {
    float3 pos;
    float near_z;
    float3 right;
    float tan_x;
    float3 up;
    float tan_y;
    float3 forward;
    float far_z;
    bool valid;
};

CamFrame decode_view288(ByteAddressBuffer view_buf) {
    CamFrame cf;
    cf.pos = 0; cf.right = float3(1, 0, 0); cf.up = float3(0, 1, 0); cf.forward = float3(0, 0, 1);
    cf.near_z = 0.1; cf.far_z = 10000.0; cf.tan_x = 0.8; cf.tan_y = 0.45; cf.valid = false;
    float4 d0 = asfloat(view_buf.Load4(0));
    float4 d4 = asfloat(view_buf.Load4(16));
    float4 d8 = asfloat(view_buf.Load4(32));
    float4 d12 = asfloat(view_buf.Load4(48));
    float tx = d0.x, ty = d0.y, pa = d0.z, nz = d12.y, fz = d12.z;
    if (!ok1(tx) || !ok1(ty) || !ok1(pa) || !ok1(nz) || !ok1(fz)) return cf;
    if (tx < 0.01 || tx > 10.0 || ty < 0.01 || ty > 10.0 || nz < 1e-4 || nz > 100.0 || fz <= nz * 2.0 || fz >= 1e7) return cf;
    if (abs(pa - (-nz * fz / (fz - nz))) > 0.01 * nz) return cf;
    float3 r = float3(d4.x, d4.w, d8.z) / tx;
    float3 u = float3(d4.y, d8.x, d8.w) / ty;
    float3 f = float3(d4.z, d8.y, d12.x);
    float rl = length(r), ul = length(u), fl = length(f);
    if (!ok3(r) || !ok3(u) || !ok3(f) || rl < 1e-4 || ul < 1e-4 || fl < 1e-4) return cf;
    cf.right = r / rl;
    cf.up = u / ul;
    cf.forward = f / fl;
    cf.tan_x = tx;
    cf.tan_y = ty;
    cf.near_z = nz;
    cf.far_z = fz;
    // Solve world camera position from frustum side planes 0, 1, 2 (d[40..51])
    // and verify against plane 3 (d[52..55]).
    float4 p0 = asfloat(view_buf.Load4(160));
    float4 p1 = asfloat(view_buf.Load4(176));
    float4 p2 = asfloat(view_buf.Load4(192));
    float4 p3 = asfloat(view_buf.Load4(208));
    float3 c12 = cross(p1.xyz, p2.xyz);
    float3 c20 = cross(p2.xyz, p0.xyz);
    float3 c01 = cross(p0.xyz, p1.xyz);
    float det = dot(p0.xyz, c12);
    if (!ok1(det) || abs(det) < 1e-6) return cf;
    float3 pos = (-p0.w * c12 - p1.w * c20 - p2.w * c01) / det;
    if (!ok3(pos) || abs(dot(p3.xyz, pos) + p3.w) > 0.05) return cf;
    cf.pos = pos;
    cf.valid = true;
    return cf;
}

CamFrame load_cam() {
    CamFrame cf;
    float4 a = asfloat(extra.Load4(0));
    float4 b = asfloat(extra.Load4(16));
    float4 c = asfloat(extra.Load4(32));
    float4 d = asfloat(extra.Load4(48));
    uint4 m = extra.Load4(64);
    cf.pos = a.xyz; cf.near_z = a.w;
    cf.right = b.xyz; cf.tan_x = b.w;
    cf.up = c.xyz; cf.tan_y = c.w;
    cf.forward = d.xyz; cf.far_z = d.w;
    cf.valid = m.z != 0u;
    return cf;
}

float3 world_to_view(CamFrame cf, float3 wp) {
    float3 rel = wp - cf.pos;
    return float3(dot(rel, cf.right), dot(rel, cf.up), dot(rel, cf.forward));
}

float2 view_to_uv(CamFrame cf, float3 vp) {
    float inv_z = 1.0 / max(vp.z, 1e-4);
    float nx = vp.x * inv_z / cf.tan_x;
    float ny = vp.y * inv_z / cf.tan_y;
    return float2(nx * 0.5 + 0.5, 0.5 - ny * 0.5);
}

float cached_z_at(int2 p) {
    int2 q = clamp(p, int2(0, 0), int2(CACHED_W - 1, CACHED_H - 1));
    return asfloat(extra.Load(EXTRA_DEPTH + uint(q.y * CACHED_W + q.x) * 4u));
}

float3 cached_pos_vs(CamFrame cf, int2 p) {
    float z = cached_z_at(p);
    float2 ndc = (float2(p) + 0.5) / float2(CACHED_W, CACHED_H) * 2.0 - 1.0;
    return float3(ndc.x * cf.tan_x * z, -ndc.y * cf.tan_y * z, z);
}

float3 cached_normal_ws(CamFrame cf, int2 p) {
    float3 c = cached_pos_vs(cf, p);
    float3 l = cached_pos_vs(cf, p + int2(-1, 0));
    float3 r = cached_pos_vs(cf, p + int2(1, 0));
    float3 u = cached_pos_vs(cf, p + int2(0, -1));
    float3 d = cached_pos_vs(cf, p + int2(0, 1));
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n_vs = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n_vs, c) > 0.0) n_vs = -n_vs;
    return normalize(n_vs.x * cf.right + n_vs.y * cf.up + n_vs.z * cf.forward);
}

#if defined(RAYMISS) || defined(SECONDARY_U32) || defined(SECONDARY_F32) || defined(SECONDARY_F16) || defined(ADD_LIGHTS) || defined(CACHE_DEPTH) || defined(TALLY_RAW)
Texture2D<float> depth : register(t0);

float3 seen(int2 p, float2 size) {
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    float2 ndc = (float2(p) + 0.5) / size * 2.0 - 1.0;
    return float3(ndc.x * tan_y * size.x / size.y * z, -ndc.y * tan_y * z, z);
}

float3 normal_at(int2 p, float2 size, out float3 c) {
    c = seen(p, size);
    float3 l = seen(p + int2(-1, 0), size), r = seen(p + int2(1, 0), size);
    float3 u = seen(p + int2(0, -1), size), d = seen(p + int2(0, 1), size);
    float3 dx = abs(l.z - c.z) < abs(r.z - c.z) ? c - l : r - c;
    float3 dy = abs(u.z - c.z) < abs(d.z - c.z) ? c - u : d - c;
    float3 n = normalize(cross(dy, dx) + float3(0, 0, -1e-9));
    if (dot(n, c) > 0.0) n = -n;
    return n;
}

void around(int2 p, float2 size, float z, float noise, out uint q[4], out float w[4]) {
    float2 g = (float2(p) + 0.5) / size * float2(PX, PY) - 0.5 + (noise - 0.5) * 0.5;
    int2 g0 = int2(floor(g));
    float2 f = g - float2(g0);
    for (int k = 0; k < 4; k++) {
        int2 at = clamp(g0 + int2(k & 1, k >> 1), int2(0, 0), int2(PX, PY) - 1);
        float there = seen(int2((float2(at) + 0.5) * size / float2(PX, PY)), size).z;
        float2 b = float2(k & 1 ? f.x : 1 - f.x, k >> 1 ? f.y : 1 - f.y);
        w[k] = (b.x * b.y + 1e-3) / (0.02 + abs(there - z) / z);
        q[k] = uint(at.y * PX + at.x);
    }
}
#endif

#ifdef TALLY_RAW
// Pre-temporal diffuse tally: reads the current frame's un-temporalized diffuse
// probe radiance SRV (`RAW_LIGHT` at (1, 120) or `RAW_LIGHT_CB` at (1, 128),
// R9G9B9E5) so previous frames' `raise` output in the temporal history cannot
// contaminate `TITLE_AT` or `LOCAL_RAW` indoors.
Texture2D<float3> raw_light : register(t1);
groupshared uint gs_rbins[BINS];

uint octave(float l) {
    return l < exp2(-16.0) ? 0u : uint(clamp(floor(log2(l)) + 17.0, 1.0, BINS - 1.0));
}

[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void tally_raw(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < BINS) gs_rbins[gi] = 0u;
    GroupMemoryBarrierWithGroupSync();
    if (at.x < PX && at.y < PY) {
        float2 size = float2(width, height);
        float2 cell = size / float2(PX, PY);
        float lsum = 0.0, lmax = 0.0, zsum = 0.0;
        uint valid = 0u;
        for (uint k = 0u; k < 4u; k++) {
            int2 p = int2((float2(at.xy) + float2(k & 1u, k >> 1u) * 0.5 + 0.25) * cell);
            float z = seen(p, size).z;
            if (z > 900.0) continue;
            float3 c = max(raw_light.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0)), 0.0);
            if (!ok3(c) || garbage(c)) continue;
            float l = dot(c, LUMA);
            lsum += l;
            lmax = max(lmax, l);
            zsum += z;
            valid += 1u;
            uint ignored;
            InterlockedAdd(gs_rbins[octave(l)], 1u, ignored);
        }
        float local_l = valid >= 3u ? (lsum - lmax) / float(valid - 1u) : (valid > 0u ? lsum / float(valid) : 0.0);
        float local_z = valid > 0u ? zsum / float(valid) : 1000.0;
        sky[LOCAL_RAW + at.y * PX + at.x] = float4(local_l, float(valid), local_z, 0.0);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi < BINS) {
        uint cnt = gs_rbins[gi];
        if (cnt > 0u) {
            uint ignored;
            stats.InterlockedAdd(TALLY + 4u * gi, cnt, ignored);
        }
    }
}
#endif

#ifdef RAYMISS
// Rank 3a: bound missed reflection rays in-place after CS_RayMiss (1280x720
// R11G11B10F at (1, 104)) before spatial/temporal denoising, using each ray's
// own 12+12-bit octahedral world direction from (1, 88).
Texture2D<uint> ray_meta : register(t1);
ByteAddressBuffer view_buf : register(t2);
RWTexture2D<float3> ray_out : register(u0);
groupshared CamFrame gs_rcf;
groupshared float4 gs_rbands[BANDS];
groupshared float gs_rsky_open;
groupshared float gs_rglobal_open;

[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void bound_raymiss(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi < BANDS) gs_rbands[gi] = sky[PX * PY + gi];
    if (gi == 0u) gs_rcf = decode_view288(view_buf);
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0u) {
        float clear = 0, counted = 0;
        for (uint band = 0u; band < BANDS; band++) {
            float4 bd = gs_rbands[band];
            clear += max(bd.x, 0.0) * bd.y;
            counted += bd.y;
        }
        gs_rsky_open = smoothstep(0.03, 0.15, clear / max(counted, 1.0));
        float gt = title_light();
        float gl = rays_sky_lit_of(gt);
        gs_rglobal_open = max(gl * gs_rsky_open, gl * outdoors_of(gt));
    }
    GroupMemoryBarrierWithGroupSync();
    if (probe == 0u && air <= 0.0 && gs_rglobal_open >= 1.0) return;
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    uint packed = ray_meta.Load(int3(p, 0));
    // (packed >> 30) == 1 marks an SSR hit; only missed rays are bounded.
    if ((packed >> 30) == 1u) return;
    float2 size = float2(width, height);
    float3 c = seen(p, size);
    if (c.z > 900.0) return;

    uint q[4];
    float w[4];
    around(p, size, c.z, noise_at(p), q, w);
    float local_sum = 0, local_w = 0;
    if (probe != 0u) {
        for (int k = 0; k < 4; k++) {
            float4 lt = sky[LOCAL_AT + q[k]];
            if (lt.y > 0.0) {
                local_sum += w[k] * lt.x;
                local_w += w[k];
            }
        }
    }
    float place_title = local_w > 0.0 ? local_sum / local_w : title_light();
    float lit = rays_sky_lit_of(place_title);
    float view_open = max(lit * gs_rsky_open, lit * outdoors_of(place_title));
    if (view_open >= 1.0 && air <= 0.0) return;

    // Unpack CS_RayMiss's exact 12+12-bit octahedral world ray direction.
    float ox = float(packed & 0xfffu) * (2.0 / 4095.0) - 1.0;
    float oy = float((packed >> 12) & 0xfffu) * (2.0 / 4095.0) - 1.0;
    float oz = 1.0 - abs(ox) - abs(oy);
    float t = saturate(-oz);
    ox += (ox >= 0.0) ? -t : t;
    oy += (oy >= 0.0) ? -t : t;
    float3 world_dir = normalize(float3(ox, oy, oz));

    CamFrame cf = gs_rcf;
    float3 r = cf.valid
        ? normalize(float3(dot(world_dir, cf.right), dot(world_dir, cf.up), dot(world_dir, cf.forward)))
        : normalize(c);

    float4 sr = 0, sg = 0, sb = 0, so = 0;
    float sum = 0;
    for (int k = 0; k < 4; k++) {
        uint at0 = q[k] * 3;
        sr += w[k] * points[at0];
        sg += w[k] * points[at0 + 1];
        sb += w[k] * points[at0 + 2];
        so += w[k] * sky[q[k]];
        sum += w[k];
    }
    float3 all = float3(sr.w, sg.w, sb.w) / sum;
    float3 found = all + 1.5 * float3(dot(sr.xyz, r), dot(sg.xyz, r), dot(sb.xyz, r)) / sum;
    found = clamp(found, 0.1 * all, 3.0 * all) * level;

    float near_open = saturate(so.w / sum + 2.0 * dot(so.xyz, r) / sum);
    float4 lowest = gs_rbands[0];
    float b = saturate((r.y - lowest.z) / max(lowest.w - lowest.z, 1e-4)) * BANDS - 0.5;
    uint b0 = uint(clamp(floor(b), 0.0, BANDS - 1.0)), b1 = min(b0 + 1, BANDS - 1);
    float s0 = gs_rbands[b0].x, s1 = gs_rbands[b1].x;
    s0 = s0 < 0.0 ? max(s1, 0.0) : s0;
    s1 = s1 < 0.0 ? s0 : s1;
    float far_open = lerp(s0, s1, saturate(b - float(b0)));
    // Indoors (`jump` > 0, `MUD_REFLECT_ROOM`; the view's own light not
    // the sky's, the gate of the whole view): neither the sky around the
    // place in any direction (a bed beside a window) nor the bands of height
    // (directions off the top of the view: a ceiling indoors, not the sky,
    // while a window high in the view showed sky there) keep the title's
    // reflection; only the sky the reflected direction meets on screen does,
    // and that by `jump` - 1 (`MUD_REFLECT_INDOOR_SKY`; 0: none, the
    // room's light then: a floor facing a window, rough as most are, showed
    // the sky's speckled white).
    if (jump > 0.0) {
        float enclosed = 1.0 - saturate(gs_rglobal_open);
        near_open = lerp(near_open, saturate(jump - 1.0) * saturate(2.0 * dot(so.xyz, r) / sum), enclosed);
        far_open *= 1.0 - enclosed;
    }
    float open = max(lerp(far_open, near_open, saturate(r.z * 2.0)), view_open);
    if (open >= 1.0 && air <= 0.0) return;

    float3 raw_was = ray_out[p];
    bool bad = !ok3(raw_was) || any(raw_was < 0.0);
    float3 was = bad ? float3(0, 0, 0) : raw_was;
    float has = energy(was);
    float cap = most * max(dot(found, LUMA), place_title);
    float top = lerp(cap, max(has, cap), open);
    bool modified = bad;
    if (has > top) {
        float scale = top / max(has, 1e-6);
        was *= scale;
        float fl = dot(found, LUMA);
        if (fl > 1e-5) {
            float3 room_tint = found * (top / fl);
            was = lerp(was, room_tint, smoothstep(0.45, 0.1, scale));
        }
        modified = true;
    }
    if (air > 0.0) {
        float3 floor_v = air * found;
        if (any(floor_v > was)) {
            was = max(was, floor_v);
            modified = true;
        }
    }
    if (modified) {
        ray_out[p] = was;
    }
}
#endif

#if defined(SECONDARY_U32) || defined(SECONDARY_F32) || defined(SECONDARY_F16)
// Secondary views (CS_ApplyProbeIrradiance: pause menu, wardrobe, mirrors)
// where screen probes do not run: depth-based crease AO + neutral/room fill
// for black probe misses and indoor sky-blue clamp.
float3 secondary_shade(int2 p, float3 was) {
    float2 size = float2(width, height);
    float3 c;
    float3 n = normal_at(p, size, c);
    if (c.z > 900.0) return was;
    float open = 1.0;
    float px = min(radius * size.y / (2.0 * tan_y * c.z), 96.0);
    float noise = noise_at(p);
    if (strength > 0.0 && px >= 1.5 && c.z < 400.0) {
        float sum = 0.0;
        const int N = 12;
        for (int i = 0; i < N; i++) {
            float a = i * 2.399963 + noise * 6.2831853;
            float2 o = float2(cos(a), sin(a)) * (sqrt((i + 0.5) / N) * px);
            float3 v = seen(p + int2(round(o)), size) - c;
            float vv = dot(v, v);
            float over = dot(v, n) - 0.004 * c.z - 0.005;
            sum += max(over, 0.0) / sqrt(vv + 1e-6) * saturate(1.0 - vv / (radius * radius));
        }
        open = saturate(1.0 - strength * 2.0 * sum / N);
    }
    float4 slow = cells[CELLS];
    float3 neutral = float3(0.16, 0.15, 0.14);
    float3 base = slow.a > 0.0 ? lerp(clamp(slow.rgb, 0.04, 1.5), neutral, 0.35) : neutral;
    float3 fill = base * level * open;
    if (!ok3(was) || garbage(was)) was = 0.0;
    float has = dot(was, LUMA);
    float fl = max(dot(fill, LUMA), 1e-5);
    // Raise black/near-black probe misses without washing out direct lighting.
    float miss = 1.0 - smoothstep(0.005, 0.03, has);
    was = max(was, fill * miss);
    // Bound extreme sky-blue probe misses indoors when clearly blue-shifted.
    if (has > 4.0 * fl && was.b > 1.35 * max(was.r, was.g)) {
        float top = 4.0 * fl;
        float scale = top / max(has, 1e-6);
        float3 room_tint = fill * (top / fl);
        was = lerp(was * scale, room_tint, smoothstep(0.35, 0.1, scale));
    }
    return was;
}
#endif

#ifdef SECONDARY_U32
RWTexture2D<uint> light : register(u0);
[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void secondary_u32(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 was = unpack(light[p]);
    light[p] = pack(secondary_shade(p, was));
}
#endif

#ifdef SECONDARY_F32
RWTexture2D<float3> light_f32 : register(u0);
[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void secondary_f32(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float3 was = max(light_f32[p], 0.0);
    light_f32[p] = secondary_shade(p, was);
}
#endif

#ifdef SECONDARY_F16
RWTexture2D<float4> light_f16 : register(u0);
[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void secondary_f16(uint3 at : SV_DispatchThreadID) {
    if (at.x >= width || at.y >= height) return;
    int2 p = int2(at.xy);
    float4 was = light_f16[p];
    light_f16[p] = float4(secondary_shade(p, max(was.rgb, 0.0)), was.a);
}
#endif

#ifdef LIGHTS
// Rank 8: extract up to 32 nearby off-screen local lights from the title's
// uploaded 384 x 512 B light list ((0, 88)) + 384 x 16 B color table ((0, 104))
// using view288 ((1, 32)), storing view-space entries in `extra`.
ByteAddressBuffer light_list : register(t0);
ByteAddressBuffer light_colors : register(t1);
ByteAddressBuffer view_buf : register(t2);
groupshared uint gs_count;
groupshared CamFrame gs_lcf;
groupshared float4 gs_pos[MAX_LIGHTS];
groupshared float4 gs_col[MAX_LIGHTS];

[RootSignature(RS_EXT)]
[numthreads(64, 1, 1)]
void gather_lights(uint3 gtid : SV_GroupThreadID) {
    uint tid = gtid.x;
    if (tid == 0u) {
        gs_count = 0u;
        gs_lcf = decode_view288(view_buf);
    }
    GroupMemoryBarrierWithGroupSync();

    CamFrame cf = gs_lcf;
    if (cf.valid) {
        for (uint idx = tid; idx < 384u; idx += 64u) {
            uint base = idx * 512u;
            uint4 w03 = light_list.Load4(base);
            float3 lpos = asfloat(w03.xyz);
            float inv_r2 = f16tof32(w03.w & 0xffffu);
            float lrad = f16tof32(w03.w >> 16u);
            if (!ok3(lpos) || !ok1(inv_r2) || !ok1(lrad)) continue;
            if (lrad < 0.25 || lrad > 80.0 || inv_r2 < 1e-6 || inv_r2 > 100.0) continue;

            uint4 w47 = light_list.Load4(base + 16u);
            uint cidx = w47.x & 0x1ffu;
            if (cidx >= 384u) continue;
            uint ltype = w47.z >> 30u;

            float3 rel = lpos - cf.pos;
            float dist = length(rel);
            float reach = min(lrad + 10.0, 28.0);
            if (dist < 0.05 || dist > reach) continue;

            float3 pos_vs = float3(dot(rel, cf.right), dot(rel, cf.up), dot(rel, cf.forward));
            // Only gather off-screen / behind-camera lights; on-screen lamps
            // are already represented in the 64x36 radiance cells.
            float offscreen = 1.0;
            if (pos_vs.z > 0.2) {
                float nx = abs(pos_vs.x / (pos_vs.z * cf.tan_x));
                float ny = abs(pos_vs.y / (pos_vs.z * cf.tan_y));
                offscreen = smoothstep(0.85, 1.15, max(nx, ny));
            }
            if (offscreen <= 0.02) continue;

            float4 col4 = asfloat(light_colors.Load4(cidx * 16u));
            float3 col = max(col4.rgb, 0.0);
            if (!ok3(col)) continue;
            float luma = dot(col, LUMA);
            if (luma < 0.05) continue;
            // Attenuate narrow spotlights and cap extreme single-light intensity
            // to keep behind-wall lights from blowing out dark rooms.
            float scale = offscreen * (ltype == 1u ? 0.5 : 1.0);
            if (luma * scale > 15.0) scale = 15.0 / luma;
            col *= scale;

            uint slot;
            InterlockedAdd(gs_count, 1u, slot);
            if (slot < MAX_LIGHTS) {
                gs_pos[slot] = float4(pos_vs, lrad);
                gs_col[slot] = float4(col, inv_r2);
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();

    uint total = min(gs_count, MAX_LIGHTS);
    if (tid == 0u) {
        extra.Store(76u, total);
    }
    if (tid < total) {
        uint off = EXTRA_LIGHTS + tid * 32u;
        extra.Store4(off, asuint(gs_pos[tid]));
        extra.Store4(off + 16u, asuint(gs_col[tid]));
    }
}
#endif

#ifdef ADD_LIGHTS
// Rank 8: add the gathered off-screen local lights into the 160x90 spherical
// harmonic `points` right after `gather`, bounded relative to room luma to
// limit wall-leak.
groupshared uint gs_nlights;
groupshared float4 gs_alp[MAX_LIGHTS];
groupshared float4 gs_alc[MAX_LIGHTS];
[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void add_lights(uint3 at : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    if (gi == 0u) {
        gs_nlights = level > 0.0 ? min(extra.Load(76u), MAX_LIGHTS) : 0u;
    }
    GroupMemoryBarrierWithGroupSync();
    uint n = gs_nlights;
    if (n == 0u) return;
    if (gi < n) {
        uint off = EXTRA_LIGHTS + gi * 32u;
        gs_alp[gi] = asfloat(extra.Load4(off));
        gs_alc[gi] = asfloat(extra.Load4(off + 16u));
    }
    GroupMemoryBarrierWithGroupSync();
    if (at.x >= PX || at.y >= PY) return;

    float2 size = float2(width, height);
    float3 p = seen(int2((float2(at.xy) + 0.5) * size / float2(PX, PY)), size);
    if (p.z > 900.0) return;

    float3 add_rgb = 0;
    float3 add_r = 0, add_g = 0, add_b = 0;
    for (uint i = 0u; i < n; i++) {
        float4 lp = gs_alp[i];
        float4 lc = gs_alc[i];
        float3 d = lp.xyz - p;
        float dd = dot(d, d);
        float fall = saturate(1.0 - dd * lc.w);
        fall *= fall;
        if (fall <= 1e-4) continue;
        float atten = fall / (1.0 + dd * 0.5);
        float3 dir = d * rsqrt(dd + 0.25);
        float3 contrib = lc.rgb * atten;
        add_rgb += contrib;
        add_r += contrib.r * dir;
        add_g += contrib.g * dir;
        add_b += contrib.b * dir;
    }
    float gain = level * 0.35;
    add_rgb *= gain;
    add_r *= gain;
    add_g *= gain;
    add_b *= gain;
    float add_luma = dot(add_rgb, LUMA);
    if (add_luma <= 1e-6) return;
    float base_luma = max(dot(cells[CELLS].rgb, LUMA), 0.02);
    float cap = 2.5 * base_luma + 0.35;
    if (add_luma > cap) {
        float k = cap / add_luma;
        add_rgb *= k;
        add_r *= k;
        add_g *= k;
        add_b *= k;
    }
    uint at0 = (at.y * PX + at.x) * 3u;
    points[at0] += float4(add_r, add_rgb.r);
    points[at0 + 1u] += float4(add_g, add_rgb.g);
    points[at0 + 2u] += float4(add_b, add_rgb.b);
}
#endif

#ifdef CACHE_DEPTH
// Rank 9 shared cache: downsample scene depth to 640x360 linear view-space z
// and store the solved `CamFrame` in `extra` for laser sights and particles.
ByteAddressBuffer view_buf : register(t2);

[RootSignature(RS_EXT)]
[numthreads(8, 8, 1)]
void cache_depth(uint3 at : SV_DispatchThreadID) {
    if (at.x >= CACHED_W || at.y >= CACHED_H) return;
    if (at.x == 0u && at.y == 0u) {
        CamFrame cf = decode_view288(view_buf);
        extra.Store4(0u, asuint(float4(cf.pos, cf.near_z)));
        extra.Store4(16u, asuint(float4(cf.right, cf.tan_x)));
        extra.Store4(32u, asuint(float4(cf.up, cf.tan_y)));
        extra.Store4(48u, asuint(float4(cf.forward, cf.far_z)));
        extra.Store3(64u, uint3(CACHED_W, CACHED_H, cf.valid ? 1u : 0u));
    }
    float2 size = float2(width, height);
    int2 p = int2((float2(at.xy) + 0.5) * size / float2(CACHED_W, CACHED_H));
    float d = depth.Load(int3(clamp(p, int2(0, 0), int2(size) - 1), 0));
    float z = min(near / max(d, 1e-7), 1000.0);
    extra.Store(EXTRA_DEPTH + (at.y * CACHED_W + at.x) * 4u, asuint(z));
}
#endif

#ifdef LASER
// Rank 9a: screen-space depth march for CS_LaserLightShadowRaytracing so laser
// sights stop at walls and obstacles instead of passing through geometry.
ByteAddressBuffer laser_list : register(t0);
Buffer<uint> laser_mask : register(t1);
RWByteAddressBuffer laser_out : register(u0);

[RootSignature(RS_EXT)]
[numthreads(32, 1, 1)]
void march_laser(uint3 at : SV_DispatchThreadID) {
    uint idx = at.x;
    if (idx >= 384u) return;
    if (((laser_mask[idx >> 5u] >> (idx & 31u)) & 1u) == 0u) return;

    CamFrame cf = load_cam();
    if (!cf.valid) return;

    uint base = idx * 512u;
    uint4 w03 = laser_list.Load4(base);
    float3 origin = asfloat(w03.xyz);
    float max_dist = f16tof32(w03.w >> 16u);
    if (!ok3(origin) || !ok1(max_dist) || max_dist <= 0.05) return;

    float cur_dist = asfloat(laser_out.Load(idx * 8u));
    if (ok1(cur_dist) && cur_dist < max_dist * 0.99) return;

    uint4 w47 = laser_list.Load4(base + 16u);
    float3 raw_dir = float3(
        f16tof32(w47.y & 0xffffu),
        f16tof32(w47.y >> 16u),
        f16tof32(w47.z & 0xffffu)
    );
    float dl = length(raw_dir);
    if (!ok3(raw_dir) || dl < 1e-4) return;
    float3 dir = raw_dir / dl;

    float limit = min(max_dist, 120.0);
    bool had_front = false;
    float prev_t = 0.05;
    const uint STEPS = 48u;
    for (uint s = 1u; s <= STEPS; s++) {
        float frac_s = float(s) / float(STEPS);
        float t = 0.05 + frac_s * frac_s * (limit - 0.05);
        float3 vp = world_to_view(cf, origin + dir * t);
        if (vp.z <= cf.near_z) {
            had_front = false;
            prev_t = t;
            continue;
        }
        float2 uv = view_to_uv(cf, vp);
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
            had_front = false;
            prev_t = t;
            continue;
        }
        int2 pix = int2(uv * float2(CACHED_W, CACHED_H));
        float sz = cached_z_at(pix);
        if (sz > 900.0) {
            had_front = true;
            prev_t = t;
            continue;
        }
        float diff = vp.z - sz;
        float thick = max(0.35, 0.08 * sz);
        if (diff > 0.0) {
            if (had_front && diff < thick) {
                // Binary search refinement between prev_t (in front) and t (behind).
                float lo = prev_t, hi = t;
                for (uint b = 0u; b < 4u; b++) {
                    float mid = 0.5 * (lo + hi);
                    float3 mp = world_to_view(cf, origin + dir * mid);
                    float2 muv = view_to_uv(cf, mp);
                    float msz = cached_z_at(int2(muv * float2(CACHED_W, CACHED_H)));
                    if (mp.z > msz) hi = mid; else lo = mid;
                }
                laser_out.Store(idx * 8u, asuint(hi + 0.04));
                return;
            }
            had_front = false;
        } else {
            had_front = true;
        }
        prev_t = t;
    }
}
#endif

#ifdef PARTICLE
// Rank 9b: depth-buffer collision stand-in for CS_CollisionRaytraced so sparks
// and debris bounce off floors and walls using the cached 640x360 scene depth.
Buffer<uint> particle_counts : register(t0);
ByteAddressBuffer particle_emitters : register(t1);
RWByteAddressBuffer particle_state : register(u0);

[RootSignature(RS_EXT)]
[numthreads(64, 1, 1)]
void collide_particles(uint3 at : SV_DispatchThreadID) {
    uint tid = at.x;
    uint emitter_idx = extra_u;
    uint count = particle_counts[emitter_idx];
    if (tid >= count) return;

    CamFrame cf = load_cam();
    if (!cf.valid) return;

    uint base = particle_emitters.Load(emitter_idx * 12u + 8u);
    uint off = (base + tid) * 96u;
    float3 pos = asfloat(particle_state.Load3(off));
    float4 vel4 = asfloat(particle_state.Load4(off + 36u));
    float3 vel_dir = vel4.xyz;
    float speed = vel4.w;
    uint flags = particle_state.Load(off + 76u);

    if (!ok3(pos) || !ok3(vel_dir) || !ok1(speed) || speed <= 1e-4 || (flags & 8u) != 0u) return;

    float3 vp = world_to_view(cf, pos);
    if (vp.z <= cf.near_z || vp.z > 400.0) return;
    float2 uv = view_to_uv(cf, vp);
    if (uv.x <= 0.01 || uv.x >= 0.99 || uv.y <= 0.01 || uv.y >= 0.99) return;

    int2 pix = int2(uv * float2(CACHED_W, CACHED_H));
    float sz = cached_z_at(pix);
    if (sz > 900.0) return;

    float pen = vp.z - sz;
    float thick = clamp(0.15 + speed * 0.04, 0.2, 1.2);
    if (pen <= 0.0 || pen >= thick) return;

    float3 n_ws = cached_normal_ws(cf, pix);
    float vn = dot(vel_dir, n_ws);
    if (vn >= -0.05) return;

    pos += n_ws * (pen + 0.02);
    float3 refl = vel_dir - 2.0 * vn * n_ws;
    float rl = length(refl);
    if (rl > 1e-4) vel_dir = refl / rl;
    speed *= 0.45;
    if (speed < 0.15) {
        speed = 0.0;
        flags |= 6u;
    }
    particle_state.Store3(off, asuint(pos));
    particle_state.Store4(off + 36u, asuint(float4(vel_dir, speed)));
    particle_state.Store(off + 76u, flags);
}
#endif
"#;

/// Bytes of the cells' buffer and of the points'.
const CELLS: u64 = 64 * 36;
const CELL_BYTES: u64 = (2 * CELLS + 1) * 16;
const POINT_BYTES: u64 = 160 * 90 * 48;
/// Group dimensions for the 160x90 points passes (`[numthreads(8, 8, 1)]`).
pub(crate) const POINTS_GROUPS: [u32; 3] = [160u32.div_ceil(8), 90u32.div_ceil(8), 1];
/// Bytes of the points' sky shares and per-point local title light (raw +
/// smoothed, `PX * PY * 3 + BANDS` float4s).
pub(crate) const SKY_BYTES: u64 = (160 * 90 * 3 + 8) * 16;
/// Dimensions of the cached linear depth buffer inside `extra` (`640x360`).
const CACHED_W: u32 = 640;
const CACHED_H: u32 = 360;
/// Bytes of the shared `extra` UAV buffer (`CameraFrame` 128 B + 32 off-screen
/// lights * 32 B = 1024 B + `640x360` linear depth = 921,600 B).
const EXTRA_BYTES: u64 = 1152 + (CACHED_W as u64) * (CACHED_H as u64) * 4;
/// Where the slow mean is among the cells (float4s).
pub(crate) const CELLS_AT: u32 = CELLS as u32;

struct Pass {
    root: ID3D12RootSignature,
    ext_root: ID3D12RootSignature,
    keep: ID3D12PipelineState,
    mean: ID3D12PipelineState,
    place: ID3D12PipelineState,
    gather: ID3D12PipelineState,
    gather_split: ID3D12PipelineState,
    tally: ID3D12PipelineState,
    typical: ID3D12PipelineState,
    raise: ID3D12PipelineState,
    air: ID3D12PipelineState,
    alpha: ID3D12PipelineState,
    sky_bands: ID3D12PipelineState,
    sky_local: ID3D12PipelineState,
    probe: ID3D12PipelineState,
    mirror: ID3D12PipelineState,
    raymiss: ID3D12PipelineState,
    tally_raw: ID3D12PipelineState,
    secondary_u32: ID3D12PipelineState,
    secondary_f32: ID3D12PipelineState,
    secondary_f16: ID3D12PipelineState,
    lights: ID3D12PipelineState,
    add_lights: ID3D12PipelineState,
    cache_depth: ID3D12PipelineState,
    laser: ID3D12PipelineState,
    particle: ID3D12PipelineState,
    cells: ID3D12Resource,
    points: ID3D12Resource,
    stats: ID3D12Resource,
    skies: ID3D12Resource,
    extra: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// The root signature of the passes and those of `parts` (the part's
/// definition and entry point), compiled from `source`.
fn pipelines_from<const N: usize>(
    device: &ID3D12Device,
    source: &str,
    parts: [(&str, windows::core::PCSTR); N],
) -> windows::core::Result<(ID3D12RootSignature, [ID3D12PipelineState; N])> {
    let mut root: Option<ID3D12RootSignature> = None;
    let mut made = Vec::with_capacity(N);
    for (part, entry) in parts {
        let guard = if flash_guard(device) { "#define FLASH_GUARD\n" } else { "" };
        let code = crate::host::compile(&format!("#define {part}\n{guard}{source}"), entry, s!("cs_5_1"))?;
        // SAFETY: the root signature is inside the shader; plain creations.
        unsafe {
            if root.is_none() {
                root = Some(device.CreateRootSignature(0, &code)?);
            }
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            made.push(device.CreateComputePipelineState(&desc)?);
        }
    }
    let root = root.ok_or_else(windows::core::Error::empty)?;
    let made: [ID3D12PipelineState; N] = made.try_into().map_err(|_| windows::core::Error::empty())?;
    Ok((root, made))
}

fn pipelines<const N: usize>(
    device: &ID3D12Device,
    parts: [(&str, windows::core::PCSTR); N],
) -> windows::core::Result<(ID3D12RootSignature, [ID3D12PipelineState; N])> {
    pipelines_from(device, SOURCE, parts)
}

/// The reflections' passes alone (for the frame replayer's `--reflect`):
/// the root signature, the sky shares' pass (dispatched 20x45) and the
/// bound (8x8 pixels a group). Root constants as [`after`] sets them for
/// [`Role::Reflect`]; tables of the depth and the reflections; the cells,
/// the points, the probe's sums and the sky shares as root views.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn reflect_pipelines(
    device: &ID3D12Device,
) -> windows::core::Result<(ID3D12RootSignature, ID3D12PipelineState, ID3D12PipelineState)> {
    let (root, [sky, mirror]) = pipelines(device, [("SKY", s!("sky_share")), ("MIRROR", s!("mirror"))])?;
    Ok((root, sky, mirror))
}

/// The diffuse light's passes as a run has them (for the frame replayer's
/// `--ambient`): the root signature; after the light of visible surfaces is
/// kept ([`Role::Radiance`]) the cells (dispatched 8x9) and their mean
/// (1x1); after the resolve ([`Role::Resolve`]) the cells' places (8x9), the
/// points (20x45), the tally of the title's own light (20x45), its median
/// (1x1) and the raise (8x8 pixels a group). Bound as [`after`] binds them.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn ambient_pipelines(
    device: &ID3D12Device,
) -> windows::core::Result<(ID3D12RootSignature, [ID3D12PipelineState; 7])> {
    pipelines(device, [
        ("KEEP", s!("keep")),
        ("KEEP", s!("mean")),
        ("PLACE", s!("place")),
        ("GATHER", s!("gather")),
        ("TITLE", s!("tally")),
        ("TITLE", s!("typical")),
        ("RAISE", s!("raise")),
    ])
}

/// Where the title's own light (its median, `f32`) and the number of places
/// it was taken from (`u32`) are in the probe's sums: the replayer's report.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) const TITLE_AT: usize = 192;
/// Where the scale of the cells as they are now to the slow mean is (`f32`;
/// below 1 while the light rises).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) const SCALE_AT: usize = 200;
/// Where the light of the title's sky probe is (`f32` red, green, blue, and
/// 1 when it was read): the replayer's report.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) const PROBE_AT: usize = 208;

/// The root constants of the reflections' passes: the estimate's share,
/// the most and the least, for a picture of that size.
#[cfg(test)]
pub(crate) fn reflect_words(level: f32, most: f32, least: f32, size: [u32; 2]) -> [u32; 15] {
    reflect_words_gated(level, most, least, size, FALLBACK_CAMERA, 1.0, true, true, None)
}

/// The same, with the view's camera `[near, tan_y]` and what says the view is
/// out of doors, where the title's reflections stay: above 0 (always so in a
/// run) sky in the view or the title's own light; 0 only the title's own light
/// (as when looking down at the road); below 0 nothing (what the bound does
/// indoors). `skylit`: either counts only where the title's own light is the
/// sky's (`sky_lit` in the passes; the sky probe must be bound at root
/// parameter 7). `local_gate`: evaluate the outdoors/sky-lit gate per place
/// from the smoothed local title light (`MUD_AMBIENT_LOCAL_GATE`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn reflect_words_gated(
    level: f32,
    most: f32,
    least: f32,
    size: [u32; 2],
    camera: [f32; 2],
    outdoors: f32,
    skylit: bool,
    local_gate: bool,
    room: Option<f32>,
) -> [u32; 15] {
    let mut words = [0u32; 15];
    let gate = if outdoors > 0.0 {
        0.0
    } else if outdoors == 0.0 {
        -1.0
    } else {
        -2.0
    };
    for (to, v) in words.iter_mut().zip([level, gate, 0.0, 1.0, camera[0], camera[1]]) {
        *to = v.to_bits();
    }
    words[6] = size[0];
    words[7] = size[1];
    words[9] = most.to_bits();
    words[10] = least.to_bits();
    words[11] = u32::from(local_gate);
    // (Indoors, how much sky the reflected direction keeps, 1 more; 0: the
    // rule off.)
    words[12] = room.map_or(0.0f32, |sky| 1.0 + sky.clamp(0.0, 1.0)).to_bits();
    words[13] = if skylit { 1.0f32 } else { 0.0 }.to_bits();
    words
}

fn make(device: &ID3D12Device, buffer: impl Fn(u64) -> Option<ID3D12Resource>) -> windows::core::Result<Pass> {
    let (root, [keep, mean, place, gather, gather_split, tally, typical, raise, air, alpha, sky_bands, sky_local, probe, mirror]) = pipelines(device, [
        ("KEEP", s!("keep")),
        ("KEEP", s!("mean")),
        ("PLACE", s!("place")),
        ("GATHER", s!("gather")),
        ("GATHER", s!("gather_split")),
        ("TITLE", s!("tally")),
        ("TITLE", s!("typical")),
        ("RAISE", s!("raise")),
        ("AIR", s!("clear_air")),
        ("ALPHA", s!("bound_alpha")),
        ("SKY", s!("sky_bands")),
        ("SKY", s!("sky_local")),
        ("SKY", s!("sample_probe")),
        ("MIRROR", s!("mirror")),
    ])?;
    let (
        ext_root,
        [raymiss, tally_raw, secondary_u32, secondary_f32, secondary_f16, lights, add_lights, cache_depth, laser, particle],
    ) = pipelines_from(device, SOURCE_EXT, [
        ("RAYMISS", s!("bound_raymiss")),
        ("TALLY_RAW", s!("tally_raw")),
        ("SECONDARY_U32", s!("secondary_u32")),
        ("SECONDARY_F32", s!("secondary_f32")),
        ("SECONDARY_F16", s!("secondary_f16")),
        ("LIGHTS", s!("gather_lights")),
        ("ADD_LIGHTS", s!("add_lights")),
        ("CACHE_DEPTH", s!("cache_depth")),
        ("LASER", s!("march_laser")),
        ("PARTICLE", s!("collide_particles")),
    ])?;
    let made = |bytes| buffer(bytes).ok_or_else(windows::core::Error::empty);
    Ok(Pass {
        root,
        ext_root,
        keep,
        mean,
        place,
        gather,
        gather_split,
        tally,
        typical,
        raise,
        air,
        alpha,
        sky_bands,
        sky_local,
        probe,
        mirror,
        raymiss,
        tally_raw,
        secondary_u32,
        secondary_f32,
        secondary_f16,
        lights,
        add_lights,
        cache_depth,
        laser,
        particle,
        cells: made(CELL_BYTES)?,
        points: made(POINT_BYTES)?,
        // (256 bytes the passes' own, then the readout's, `DIAG_AT`.)
        stats: made(DIAG_AT as u64 + DIAG_BYTES)?,
        skies: made(SKY_BYTES)?,
        extra: made(EXTRA_BYTES)?,
    })
}

fn pass() -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        let host = host()?;
        make(&host.device, |bytes| host.uav_buffer(bytes))
            .inspect_err(|e| tracing::warn!(error = %e, "no stand-in for the indirect light"))
            .ok()
    })
    .as_ref()
}

/// The probe's sums and the cells (with the slow mean), once the passes are
/// made and the stand-in is on.
pub(crate) fn probe_buffers() -> Option<(ID3D12Resource, ID3D12Resource)> {
    if !standing_in() {
        return None;
    }
    pass().map(|p| (p.stats.clone(), p.cells.clone()))
}

fn uav_barrier(list: &crate::host::rec::Rec) {
    let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
    // SAFETY: an open list; the barrier names no resource.
    unsafe { list.barriers(&[barrier]) };
}

fn uav_barriers(list: &crate::host::rec::Rec, resources: &[&ID3D12Resource]) {
    if resources.is_empty() {
        return;
    }
    let mut barriers = [const {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        }
    }; 5];
    let n = resources.len().min(barriers.len());
    for (dst, &res) in barriers[..n].iter_mut().zip(resources[..n].iter()) {
        // SAFETY: `res` is a `'static` Pass resource kept alive on `list` via `list.keep`;
        // `ManuallyDrop` borrows the COM pointer without releasing it.
        let p = unsafe { std::mem::transmute_copy::<ID3D12Resource, ID3D12Resource>(res) };
        *dst = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(Some(p)),
                }),
            },
        };
    }
    // SAFETY: an open list; every resource is alive for the list's lifetime.
    unsafe { list.barriers(&barriers[..n]) };
}

/// Whether the light of a frame has been kept: the estimate has something
/// to begin with.
static KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the passes read and write, as views in the heap the list has set.
pub(crate) struct Views {
    /// Primary UAV (`u0`): output image or buffer the title's program wrote.
    pub(crate) image: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// Primary SRV (`t0`): scene depth (or light list / laser list / particle counts).
    pub(crate) depth: D3D12_GPU_DESCRIPTOR_HANDLE,
    /// Secondary SRV (`t1`): ray metadata / light colors / laser mask / particle emitters.
    pub(crate) aux0: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    /// Tertiary SRV (`t2`): title's 288-byte view constants buffer (`view288`).
    pub(crate) aux1: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    /// Output format (used by [`Role::Secondary`] to pick `u32` vs `f32` vs `f16` UAV).
    pub(crate) format: u32,
    /// The size of the image (or `[groups_x, emitter_idx]` for [`Role::Particle`]).
    pub(crate) size: [u32; 2],
    pub(crate) slices: u32,
    /// The title's sky probe, for [`Role::RayMiss`] (and replayer's [`Role::Reflect`]).
    pub(crate) probe: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
    /// The view's camera `[near, tan_y]` read from the title's view constants
    /// (`MUD_AMBIENT_CAMERA`); none: [`FALLBACK_CAMERA`].
    pub(crate) camera: Option<[f32; 2]>,
    /// The world's up in the view's axes, for the opaque reflections
    /// ([`up_from_view`]); none: not read.
    pub(crate) up: Option<[f32; 3]>,
}

/// The floor `raise` keeps the light above ([`crate::live::AMBIENT_FLOOR`]):
/// with the estimate, for the resolve of the indirect light; none otherwise
/// (the constant is a floor everywhere already). Negative: a flat floor of
/// that size, not shaded as the estimate (`shaped` false).
fn floor_of(set: Set, role: Role, floor: f32, shaped: bool) -> f32 {
    match (set, role) {
        (Set::Estimate(_), Role::Resolve { .. }) if floor.is_finite() && floor > 0.0 => {
            if shaped {
                floor
            } else {
                -floor
            }
        }
        _ => 0.0,
    }
}

/// The floor's word for `raise` ([`floor_of`]'s `floor`): with `bright`
/// (`MUD_AMBIENT_FLOOR_BRIGHT`), its magnitude 8 more (the floor itself
/// is at most 1 in the menu, below 8 here), which `raise` takes as a floor
/// bounded by the screen's bright light rather than its mean.
fn floor_word(floor: f32, bright: bool) -> f32 {
    if bright && floor != 0.0 { floor.signum() * (floor.abs().min(7.5) + 8.0) } else { floor }
}

/// The main passes' `probe` word: the light probe's sums (bit 0, `raise`),
/// the bright light kept in a room (bit 1, `mean`;
/// [`crate::live::AMBIENT_FLOOR_KEEP`]), how much the game's own light is
/// shaded indoors (`shade`, 0 to 3.98 in 64ths in the second byte, `raise`;
/// [`crate::live::AMBIENT_SHADE_INDOORS`]) and the most of it indoors as a
/// multiple of the estimate (`room_most`, 0 to 7.97 in 32nds, the third
/// byte; 0 off; [`crate::live::AMBIENT_INDOOR_MOST`]).
fn probe_word(probe: bool, keep: bool, shade: f32, room_most: f32) -> u32 {
    let byte = (shade.clamp(0.0, 255.0 / 64.0) * 64.0).round() as u32;
    let most = (room_most.clamp(0.0, 255.0 / 32.0) * 32.0).round() as u32;
    u32::from(probe) | (u32::from(keep) << 1) | (byte << 8) | (most << 16)
}

/// The `probe` word's fourth byte: how much the game's own light is shaded
/// by the creases out of doors (`raise`'s `shade_out`, 0 to 3.98 in 64ths;
/// [`crate::live::AMBIENT_SHADE_OUTDOORS`]).
fn outdoor_shade_byte(shade: f32) -> u32 {
    ((shade.clamp(0.0, 255.0 / 64.0) * 64.0).round() as u32) << 24
}

/// Whether the light around follows the screen steadily
/// (`MUD_AMBIENT_STEADY`, on unless `0`/`off`; AMD cards only): falls as
/// slow as rises, darker views raised to the slow mean (at most 4 times),
/// and only changes of twice the jump factor (at least 6) taken at once, so
/// lights do not pulse as the camera moves. Read once.
fn steady() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("MUD_AMBIENT_STEADY").map_or(true, |v| !matches!(v.trim(), "0" | "off"))
            && crate::host::host().is_some_and(|h| crate::indirect::amd(&h.device))
    })
}

/// Whether the floor is shaded as the estimate (`MUD_AMBIENT_FLOOR_SHAPED`,
/// on; `0`: flat, the same light on every surface).
fn floor_shaped() -> bool {
    crate::toggled!("MUD_AMBIENT_FLOOR_SHAPED")
}

/// After the title's program of that role, in `list` with the program's view
/// heap set. Replaces the list's compute root signature and pipeline; false
/// if it recorded nothing. Timed as ours while the card's costs are
/// measured (`crate::host::costs`).
pub(crate) fn after(list: &HostList, role: Role, views: &Views) -> bool {
    let resolve = matches!(role, Role::Resolve { .. });
    let restore = match hold::step(hold::asked(), crate::pipeline::builder_runs()) {
        // Traced: the stand-in does not run; the resolve's light is kept.
        hold::Step::Keep => {
            if !resolve {
                return false;
            }
            let at = list.own_begin("traced light kept");
            let kept = hold::keep(list, role, views);
            list.cost_end(at);
            return kept;
        }
        hold::Step::StandIn { restore } => restore && resolve,
    };
    let at = list.own_begin("stand-in lighting and reflections");
    let mut recorded = after_timed(list, role, views);
    // A rest frame of the builder: the last traced light where it fits.
    if restore {
        recorded |= hold::restore(list, role, views);
    }
    list.cost_end(at);
    // Our own indirect light, shown beside it (`gi`, off by default).
    let ours = gi::after(list, role, views);
    recorded || ours
}

fn after_timed(list: &HostList, role: Role, views: &Views) -> bool {
    use std::sync::atomic::Ordering;
    let Some(pass) = pass() else {
        return false;
    };
    let (level, constant) = match set() {
        Set::Off => return false,
        Set::Estimate(_) => (live::level(), 0.0f32),
        Set::Constant(_) => (0.0, live::level()),
    };
    // The reflections' and alpha froxels' stand-ins need the estimate's cells,
    // points and sky shares even with the indirect light's turned down.
    let reflect = reflect_level();
    let glass = glass_reflect_level();
    let water = water_reflect_level();
    let raymiss = raymiss_reflect_level();
    // Larp's interior light on an AMD card (`MUD_AMD_LARP_LIGHT`, on by default;
    // `crate::nv::darner_light::amd_larp`) writes the diffuse light, the air
    // and the see-through volume after this: ours leaves its raise, air and
    // see-through bound out and keeps the rest (the estimate's gather for the
    // reflections, which reads the title's own resolve before larp's raise).
    let larp = crate::nv::darner_light::amd_owns();
    let alpha = if larp { 0.0 } else { alpha_limit() };
    let secondary = secondary_level();
    let lights = lights_level();
    let laser_depth = laser_depth_on();
    let particle_depth = particle_depth_on();
    // Host ray tracing traces the reflections (`MUD_RT_PARTS`, unset:
    // reflections and shadows) while the stand-in lights: the title's own
    // reflections, none of ours (no resolve stand-in, no bound of the
    // missed rays, and no gather for them); the light's own passes as with
    // ray tracing off. As so for the lasers and the particles' collisions
    // when it traces those.
    let traced = crate::rt::parts::reflections();
    let (reflect, glass, water, raymiss) = if traced { (0.0, 0.0, 0.0, 0.0) } else { (reflect, glass, water, raymiss) };
    let (laser_depth, particle_depth) =
        if crate::rt::parts::others() { (false, false) } else { (laser_depth, particle_depth) };
    let any_extra = reflect > 0.0 || glass > 0.0 || water > 0.0 || raymiss > 0.0 || alpha > 0.0;
    let lit = !larp && (level > 0.0 || constant > 0.0);
    let need_depth_cache = laser_depth || particle_depth;
    // Turned down to nothing while playing: the title's own output.
    let wanted = match role {
        Role::Reflect(_) if traced => false,
        Role::Reflect(k) => match k.target {
            ReflectTarget::Opaque => any_extra && GATHERED.load(Ordering::Relaxed),
            ReflectTarget::Glass => glass > 0.0 && GATHERED.load(Ordering::Relaxed) && SKY_READY.load(Ordering::Relaxed),
            ReflectTarget::Water => water > 0.0 && GATHERED.load(Ordering::Relaxed) && SKY_READY.load(Ordering::Relaxed),
        },
        Role::Radiance => lit || any_extra,
        Role::Resolve { .. } => lit || any_extra || need_depth_cache,
        Role::Air => lit,
        Role::Alpha => alpha > 0.0 && GATHERED.load(Ordering::Relaxed),
        Role::RayMiss => {
            (any_extra && views.probe.is_some())
                || (raymiss > 0.0
                    && GATHERED.load(Ordering::Relaxed)
                    && SKY_READY.load(Ordering::Relaxed)
                    && views.aux0.is_some()
                    && views.aux1.is_some()
                    && views.size[0] > 0
                    && views.size[1] > 0)
        }
        Role::Secondary => secondary > 0.0 && matches!(views.format, 42 | 26 | 10),
        Role::Lights => lights > 0.0 && views.aux0.is_some() && views.aux1.is_some(),
        Role::Laser => laser_depth && DEPTH_CACHED.load(Ordering::Relaxed) && views.aux0.is_some(),
        Role::Particle => particle_depth && DEPTH_CACHED.load(Ordering::Relaxed) && views.aux0.is_some(),
    };
    if !wanted {
        return false;
    }
    let kept = KEPT.load(Ordering::Relaxed);
    if !matches!(
        role,
        Role::Radiance | Role::RayMiss | Role::Secondary | Role::Lights | Role::Laser | Role::Particle | Role::Resolve { .. }
    ) && constant == 0.0
        && !kept
    {
        return false;
    }
    if matches!(role, Role::Resolve { .. }) && constant == 0.0 && !kept && !need_depth_cache {
        return false;
    }
    if role == Role::Air && (constant > 0.0 || air() == 0.0) {
        return false;
    }
    if role.is_reflect() && views.size != GATHERED_SIZE.lock().map_or([0; 2], |s| *s) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(size = ?views.size, "no stand-in for the reflections: another size than the diffuse light's");
        });
        return false;
    }
    let camera = if crate::live::AMBIENT_CAMERA.get() {
        views.camera.unwrap_or(FALLBACK_CAMERA)
    } else {
        FALLBACK_CAMERA
    };
    static SAID: Mutex<u32> = Mutex::new(0);
    {
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if *said < 12 {
            *said += 1;
            tracing::info!(
                ?role,
                size = ?views.size,
                near = camera[0],
                tan_y = camera[1],
                level,
                constant,
                reflect,
                glass,
                water,
                raymiss,
                alpha,
                secondary,
                lights,
                laser_depth,
                particle_depth,
                "a stand-in for the indirect light"
            );
        }
    }
    list.keep(&pass.cells);
    list.keep(&pass.points);
    list.keep(&pass.stats);
    list.keep(&pass.skies);
    list.keep(&pass.extra);
    let local_gate = crate::live::AMBIENT_LOCAL_GATE.get();
    let l = &list.list;
    // Helper to bind the shared root UAVs (u1..u5) of `pass.ext_root`.
    // Uses `l.quiet()` so held barriers stay coalesced until the next `Dispatch`.
    // SAFETY: called inside the unsafe block below with an open list.
    let bind_ext = |words: &[u32; 16],
                    t0: D3D12_GPU_DESCRIPTOR_HANDLE,
                    t1: D3D12_GPU_DESCRIPTOR_HANDLE,
                    t2: D3D12_GPU_DESCRIPTOR_HANDLE,
                    u0: D3D12_GPU_DESCRIPTOR_HANDLE| unsafe {
        let s = l.quiet();
        s.SetComputeRootSignature(&pass.ext_root);
        s.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
        s.SetComputeRootDescriptorTable(1, t0);
        s.SetComputeRootDescriptorTable(2, t1);
        s.SetComputeRootDescriptorTable(3, t2);
        s.SetComputeRootDescriptorTable(4, u0);
        s.SetComputeRootUnorderedAccessView(5, pass.cells.GetGPUVirtualAddress());
        s.SetComputeRootUnorderedAccessView(6, pass.points.GetGPUVirtualAddress());
        s.SetComputeRootUnorderedAccessView(7, pass.stats.GetGPUVirtualAddress());
        s.SetComputeRootUnorderedAccessView(8, pass.skies.GetGPUVirtualAddress());
        s.SetComputeRootUnorderedAccessView(9, pass.extra.GetGPUVirtualAddress());
    };
    let dispatch = |pso: &ID3D12PipelineState, x, y, z| unsafe {
        l.quiet().SetPipelineState(pso);
        l.Dispatch(x, y, z);
    };
    // SAFETY: an open list with the heap of the views set; the title's
    // program has just used its views, so their resources are in the states
    // these views need; internal buffers are kept alive by `list.keep`.
    unsafe {
        match role {
            Role::RayMiss => {
                // `sample_probe` only reads the sky probe SRV and writes `stats`,
                // so it can overlap with the title's `CS_RayMiss` finishing `u0`.
                if let Some(probe) = views.probe {
                    let mut pwords = [0u32; 16];
                    pwords[13] = if crate::live::REFLECT_SKYLIT.get() { 1.0f32 } else { 0.0 }.to_bits();
                    let s = l.quiet();
                    s.SetComputeRootSignature(&pass.root);
                    s.SetComputeRoot32BitConstants(0, 16, pwords.as_ptr().cast(), 0);
                    s.SetComputeRootUnorderedAccessView(5, pass.stats.GetGPUVirtualAddress());
                    s.SetComputeRootDescriptorTable(7, probe);
                    dispatch(&pass.probe, 1, 1, 1);
                }
                if raymiss > 0.0
                    && GATHERED.load(Ordering::Relaxed)
                    && SKY_READY.load(Ordering::Relaxed)
                    && let (Some(meta), Some(view_buf)) = (views.aux0, views.aux1)
                    && views.size[0] > 0
                    && views.size[1] > 0
                {
                    use crate::live::{REFLECT_LEAST, REFLECT_MOST, REFLECT_SKYLIT};
                    let base = reflect_words_gated(
                        raymiss,
                        REFLECT_MOST.get().max(0.0),
                        REFLECT_LEAST.get().max(0.0),
                        views.size,
                        camera,
                        1.0,
                        REFLECT_SKYLIT.get(),
                        local_gate,
                        crate::live::reflect_room(),
                    );
                    let mut words = [0u32; 16];
                    words[..15].copy_from_slice(&base);
                    // (The fifteenth: the room rule for the missed rays too,
                    // `rays_room`.)
                    if crate::live::REFLECT_RAYMISS_ROOM.get() {
                        words[14] = 1.0f32.to_bits();
                    }
                    // Wait for both `CS_RayMiss` (`u0`) and `sample_probe` (`stats`).
                    uav_barrier(l);
                    bind_ext(&words, views.depth, meta, view_buf, views.image);
                    dispatch(&pass.raymiss, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
                    uav_barrier(l);
                } else if views.probe.is_some() {
                    uav_barriers(l, &[&pass.stats]);
                }
                return true;
            }
            Role::Secondary => {
                let [strength, radius] = shade();
                let mut words = [0u32; 16];
                for (to, v) in words.iter_mut().zip([secondary, 0.0, strength, radius, camera[0], camera[1]]) {
                    *to = v.to_bits();
                }
                words[6] = views.size[0];
                words[7] = views.size[1];
                uav_barrier(l);
                bind_ext(&words, views.depth, views.depth, views.depth, views.image);
                let pso = match views.format {
                    42 => &pass.secondary_u32,
                    26 => &pass.secondary_f32,
                    _ => &pass.secondary_f16,
                };
                dispatch(pso, views.size[0].div_ceil(8), views.size[1].div_ceil(8), 1);
                uav_barrier(l);
                return true;
            }
            Role::Lights => {
                // Only reads SRVs and writes `pass.extra` (never touches `u0`).
                let words = [0u32; 16];
                bind_ext(&words, views.depth, views.aux0.unwrap(), views.aux1.unwrap(), views.image);
                dispatch(&pass.lights, 1, 1, 1);
                uav_barriers(l, &[&pass.extra]);
                LIGHTS_READY.store(true, Ordering::Relaxed);
                return true;
            }
            Role::Laser => {
                let words = [0u32; 16];
                uav_barrier(l);
                bind_ext(&words, views.depth, views.aux0.unwrap(), views.depth, views.image);
                dispatch(&pass.laser, 12, 1, 1);
                uav_barrier(l);
                return true;
            }
            Role::Particle => {
                let mut words = [0u32; 16];
                words[15] = views.size[1]; // emitter_idx
                let groups_x = if views.size[0] > 0 { views.size[0].min(1024) } else { 256 };
                uav_barrier(l);
                bind_ext(&words, views.depth, views.aux0.unwrap(), views.depth, views.image);
                dispatch(&pass.particle, groups_x, 1, 1);
                uav_barrier(l);
                return true;
            }
            _ => {}
        }

        let reflect_skylit = crate::live::REFLECT_SKYLIT.get() && views.probe.is_some();
        let words = if let Role::Reflect(k) = role {
            use crate::live::{REFLECT_LEAST, REFLECT_MOST};
            let share = match k.target {
                ReflectTarget::Opaque => reflect,
                ReflectTarget::Glass => glass,
                ReflectTarget::Water => water,
            };
            let fifteen = reflect_words_gated(
                share,
                REFLECT_MOST.get().max(0.0),
                REFLECT_LEAST.get().max(0.0),
                views.size,
                camera,
                1.0,
                reflect_skylit,
                local_gate,
                crate::live::reflect_room(),
            );
            // (The sixteenth, the floor, is the resolve's alone: 0.)
            let mut words = [0u32; 16];
            words[..15].copy_from_slice(&fifteen);
            // (The fifteenth: the frame's seconds, by which `sky_bands` keeps
            // how long the sky has been out of the view; 0: not kept,
            // `MUD_AMBIENT_SKY_MEMORY` off.)
            if crate::live::AMBIENT_SKY_MEMORY.get() {
                words[14] = (frame_ms(role) / 1000.0).to_bits();
            }
            // (Out of doors the way below the horizon, opaque surfaces only.)
            let below = crate::live::REFLECT_BELOW.get();
            if below > 0.0
                && matches!(k.target, ReflectTarget::Opaque)
                && let Some(up) = views.up
            {
                below_words(&mut words, up, below);
            }
            // (Water, `MUD_REFLECT_WATER_EDGES`: the sixteenth word, unused
            // for water, at -1; `below` reads it saturated, so 0.)
            if matches!(k.target, ReflectTarget::Water) && water_edges() {
                words[15] = (-1.0f32).to_bits();
            }
            words
        } else {
            let [strength, radius] = shade();
            let floats = [level, constant, strength, radius, camera[0], camera[1]];
            let mut words = [0u32; 16];
            for (to, v) in words.iter_mut().zip(floats) {
                *to = v.to_bits();
            }
            words[6] = views.size[0];
            words[7] = views.size[1];
            words[8] = follow(role).to_bits();
            words[9] = if role == Role::Alpha { alpha } else { 4.0f32 }.to_bits();
            words[10] = air().to_bits();
            words[11] = if role == Role::Alpha {
                u32::from(local_gate)
            } else {
                probe_word(
                    crate::lightprobe::on(),
                    crate::live::AMBIENT_FLOOR_KEEP.get(),
                    crate::live::AMBIENT_SHADE_INDOORS.get(),
                    crate::live::AMBIENT_INDOOR_MOST.get(),
                ) | outdoor_shade_byte(crate::live::AMBIENT_SHADE_OUTDOORS.get())
                    | if steady() { 4 } else { 0 }
            };
            words[12] = settle().map_or(0.0, |s| s.jump).to_bits();
            words[13] = settle().map_or(0.0, |s| s.fresh).to_bits();
            words[14] = (frame_ms(role) / 1000.0).to_bits();
            words[15] = floor_word(
                floor_of(set(), role, crate::live::AMBIENT_FLOOR.get(), floor_shaped()),
                crate::live::AMBIENT_FLOOR_BRIGHT.get(),
            )
            .to_bits();
            words
        };
        let bind_main = || {
            let s = l.quiet();
            s.SetComputeRootSignature(&pass.root);
            s.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
            s.SetComputeRootDescriptorTable(1, views.depth);
            s.SetComputeRootDescriptorTable(2, views.image);
            s.SetComputeRootUnorderedAccessView(3, pass.cells.GetGPUVirtualAddress());
            s.SetComputeRootUnorderedAccessView(4, pass.points.GetGPUVirtualAddress());
            s.SetComputeRootUnorderedAccessView(5, pass.stats.GetGPUVirtualAddress());
            s.SetComputeRootUnorderedAccessView(6, pass.skies.GetGPUVirtualAddress());
            if role.is_reflect() {
                s.SetComputeRootDescriptorTable(7, views.probe.unwrap_or(views.depth));
            }
        };
        let [w, h] = [views.size[0].div_ceil(8), views.size[1].div_ceil(8)];
        let [px, py, pz] = POINTS_GROUPS;
        match role {
            Role::RayMiss | Role::Secondary | Role::Lights | Role::Laser | Role::Particle => unreachable!(),
            Role::Radiance => {
                // `keep` reads title's `u0` radiance; neither pass writes `u0`.
                uav_barrier(l);
                bind_main();
                dispatch(&pass.keep, 8, 9, 1);
                uav_barriers(l, &[&pass.cells]);
                dispatch(&pass.mean, 1, 1, 1);
                uav_barriers(l, &[&pass.cells, &pass.stats]);
                KEPT.store(true, Ordering::Relaxed);
            }
            Role::Air => {
                uav_barrier(l);
                bind_main();
                dispatch(&pass.air, w, h, views.slices.div_ceil(2));
                uav_barrier(l);
            }
            Role::Alpha => {
                uav_barrier(l);
                bind_main();
                dispatch(
                    &pass.alpha,
                    views.size[0].div_ceil(8),
                    views.size[1].div_ceil(4),
                    views.slices.div_ceil(2),
                );
                uav_barrier(l);
            }
            Role::Resolve { .. } => {
                let do_estimate = (lit || any_extra) && constant == 0.0 && kept;
                let use_raw_tally = do_estimate && views.aux0.is_some();
                let do_add_lights = do_estimate && lights > 0.0 && LIGHTS_READY.load(Ordering::Relaxed);
                let do_cache_depth = need_depth_cache && views.aux1.is_some();
                let do_raise = lit && (constant > 0.0 || kept);
                let bind_ext_resolve = || {
                    let mut ewords = [0u32; 16];
                    ewords[..15].copy_from_slice(&words[..15]);
                    ewords[0] = lights.to_bits();
                    bind_ext(
                        &ewords,
                        views.depth,
                        views.aux0.unwrap_or(views.depth),
                        views.aux1.unwrap_or(views.depth),
                        views.image,
                    );
                };
                // When `use_raw_tally` is true, none of Phase 1/2/3 touches `u0`,
                // so they overlap with the title's resolve until `raise` needs `u0`.
                let mut u0_synced = false;
                if do_estimate && !use_raw_tally {
                    uav_barrier(l);
                    u0_synced = true;
                }
                bind_main();
                // Phase 1: `place` (writes `cells`), `tally`/`tally_raw` (writes
                // `skies[LOCAL_RAW..]` + `stats[TALLY..]`), and `cache_depth`
                // (writes `extra[0..76]` + `extra[EXTRA_DEPTH..]`) are disjoint.
                if do_estimate || do_cache_depth {
                    if do_estimate {
                        dispatch(&pass.place, 8, 9, 1);
                        if !use_raw_tally {
                            dispatch(&pass.tally, px, py, pz);
                        }
                    }
                    if use_raw_tally || do_cache_depth {
                        bind_ext_resolve();
                        if use_raw_tally {
                            dispatch(&pass.tally_raw, px, py, pz);
                        }
                        if do_cache_depth {
                            dispatch(&pass.cache_depth, CACHED_W.div_ceil(8), CACHED_H.div_ceil(8), 1);
                            DEPTH_CACHED.store(true, Ordering::Relaxed);
                        }
                    }
                    match (do_estimate, do_cache_depth) {
                        (true, true) => uav_barriers(l, &[&pass.cells, &pass.stats, &pass.skies, &pass.extra]),
                        (true, false) => uav_barriers(l, &[&pass.cells, &pass.stats, &pass.skies]),
                        (false, true) => uav_barriers(l, &[&pass.extra]),
                        (false, false) => {}
                    }
                    if (use_raw_tally || do_cache_depth) && (do_estimate || do_raise) {
                        bind_main();
                    }
                }
                // Phase 2: `gather` (writes `points` + `skies[0..PX*PY]`) and
                // `typical` (reads/clears `stats[TALLY..]`, writes `stats[TITLE_AT]`)
                // write disjoint regions and run concurrently.
                if do_estimate {
                    dispatch(if gather_split() { &pass.gather_split } else { &pass.gather }, px, py, pz);
                    dispatch(&pass.typical, 1, 1, 1);
                    GATHERED.store(true, Ordering::Relaxed);
                    if let Ok(mut size) = GATHERED_SIZE.lock() {
                        *size = views.size;
                    }
                    if do_add_lights {
                        uav_barriers(l, &[&pass.points, &pass.stats, &pass.skies]);
                        bind_ext_resolve();
                        dispatch(&pass.add_lights, px, py, pz);
                        if do_raise {
                            if !u0_synced {
                                uav_barrier(l);
                                u0_synced = true;
                            } else {
                                uav_barriers(l, &[&pass.points]);
                            }
                            bind_main();
                        } else {
                            uav_barriers(l, &[&pass.points]);
                        }
                    } else if do_raise && !u0_synced {
                        uav_barrier(l);
                        u0_synced = true;
                    } else {
                        uav_barriers(l, &[&pass.points, &pass.stats, &pass.skies]);
                    }
                }
                if do_raise {
                    if !u0_synced {
                        uav_barrier(l);
                    }
                    dispatch(&pass.raise, w, h, 1);
                    uav_barrier(l);
                }
            }
            Role::Reflect(k) => {
                if k.target == ReflectTarget::Opaque {
                    // `gather` already populated `sky[0..PX*PY]`; only the 8
                    // elevation bands, `LOCAL_AT` smoothing, and (if present)
                    // sky probe remain, and none touches `u0`.
                    bind_main();
                    dispatch(&pass.sky_bands, 1, 1, 1);
                    dispatch(&pass.sky_local, px, py, pz);
                    if reflect_skylit {
                        dispatch(&pass.probe, 1, 1, 1);
                    }
                    SKY_READY.store(true, Ordering::Relaxed);
                    if reflect > 0.0 {
                        uav_barrier(l);
                        dispatch(&pass.mirror, w, h, 1);
                        uav_barrier(l);
                        readout_copy(l, &pass.stats);
                    } else if reflect_skylit {
                        uav_barriers(l, &[&pass.skies, &pass.stats]);
                    } else {
                        uav_barriers(l, &[&pass.skies]);
                    }
                } else {
                    uav_barrier(l);
                    bind_main();
                    dispatch(&pass.mirror, w, h, 1);
                    uav_barrier(l);
                }
            }
        }
    }
    true
}

/// Where in the passes' `stats` the readout is (`DIAG_AT` in their source),
/// and its bytes: what `mirror` and `raise` decided at the centre of the
/// picture (`MUD_AMBIENT_READOUT`).
pub(crate) const DIAG_AT: usize = 256;
const DIAG_BYTES: u64 = 128;
/// Frames' readouts kept for the processor; one is read when the card is
/// sure to be past it.
const DIAG_SLOTS: usize = 8;

struct Readback {
    buffer: ID3D12Resource,
    /// Per slot, the frame it was copied in, 1 more (0: never).
    frames: Mutex<[u64; DIAG_SLOTS]>,
}

fn readback() -> Option<&'static Readback> {
    static MADE: OnceLock<Option<Readback>> = OnceLock::new();
    MADE.get_or_init(|| {
        let buffer = crate::host::host()?.read_back_buffer(DIAG_BYTES * DIAG_SLOTS as u64)?;
        Some(Readback { buffer, frames: Mutex::new([0; DIAG_SLOTS]) })
    })
    .as_ref()
}

/// With the readout on, the passes' readout of this frame copied out.
fn readout_copy(l: &crate::host::rec::Rec, stats: &ID3D12Resource) {
    if !crate::live::AMBIENT_READOUT.get() {
        return;
    }
    let Some(r) = readback() else { return };
    let frame = crate::frame::current();
    let slot = (frame % DIAG_SLOTS as u64) as usize;
    // SAFETY: an open list; `stats` is the passes' buffer, which they left
    // in unordered access, and the read-back buffer ours.
    unsafe {
        l.barriers(&[crate::host::transition(stats, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        l.CopyBufferRegion(&r.buffer, slot as u64 * DIAG_BYTES, stats, DIAG_AT as u64, DIAG_BYTES);
        l.barriers(&[crate::host::transition(stats, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
    r.frames.lock().unwrap_or_else(|e| e.into_inner())[slot] = frame + 1;
}

/// What the passes decided at the centre of the picture, of the newest
/// frame the card is past (three frames back at least), as 32 floats
/// (`DIAG_AT` in their source); none with the readout off or before one.
pub(crate) fn readout() -> Option<[f32; 32]> {
    if !crate::live::AMBIENT_READOUT.get() {
        return None;
    }
    let r = readback()?;
    let now = crate::frame::current();
    let frames = *r.frames.lock().unwrap_or_else(|e| e.into_inner());
    let slot = (0..DIAG_SLOTS)
        .filter(|&s| frames[s] != 0 && frames[s] - 1 + 3 <= now)
        .max_by_key(|&s| frames[s])?;
    let start = slot * DIAG_BYTES as usize;
    let range = D3D12_RANGE { Begin: start, End: start + DIAG_BYTES as usize };
    let mut data = std::ptr::null_mut();
    // SAFETY: a read-back buffer; the range is one slot, read whole.
    unsafe {
        r.buffer.Map(0, Some(&range), Some(&mut data)).ok()?;
        let words = std::slice::from_raw_parts(data.cast::<u8>().add(start).cast::<f32>(), 32);
        let out: [f32; 32] = words.try_into().ok()?;
        r.buffer.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Some(out)
    }
}

/// Whether the points have been gathered (by [`Role::Resolve`]) since the
/// start, and for a picture of what size: the reflections' stand-in reads
/// them and the cells' places.
static GATHERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GATHERED_SIZE: Mutex<[u32; 2]> = Mutex::new([0; 2]);
/// Whether `sky_share` has run (during opaque reflections' resolve) and
/// populated `skies` and `stats[PROBE_AT]` for glass/water reflections.
static SKY_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether `gather_lights` has populated `extra`'s local light list.
static LIGHTS_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether `cache_depth` has populated `extra`'s `CameraFrame` and `640x360` depth.
static DEPTH_CACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the passes cost the card (ignored by default).
/// Our own indirect light (docs/render-cost-plan.md 3.5, R3a to R3c),
/// beside the light as it is or in its place, off by default (`MUD_OUR_LIGHT`).
pub(crate) mod front;
pub(crate) mod gi;
/// With ray tracing on, the builder's rest frames keep the last traced
/// light (`MUD_AMBIENT_RT_HOLD`).
pub(crate) mod hold;

#[cfg(test)]
mod bench;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings() {
        assert_eq!(parse(""), Set::Off);
        assert_eq!(parse("off"), Set::Off);
        assert_eq!(parse("0"), Set::Off);
        assert_eq!(parse("0.8"), Set::Estimate(0.8));
        assert_eq!(parse("constant:0.3"), Set::Constant(0.3));
        // The floor: with the estimate, for the resolve only.
        let resolve = Role::Resolve { cb: false };
        assert_eq!(floor_of(Set::Estimate(1.1), resolve, 0.2, true), 0.2);
        // Flat: the same size, below 0.
        assert_eq!(floor_of(Set::Estimate(1.1), resolve, 0.2, false), -0.2);
        assert_eq!(floor_of(Set::Estimate(1.1), resolve, -1.0, true), 0.0);
        assert_eq!(floor_of(Set::Estimate(1.1), resolve, f32::NAN, true), 0.0);
        assert_eq!(floor_of(Set::Constant(0.2), resolve, 0.2, true), 0.0);
        assert_eq!(floor_of(Set::Off, resolve, 0.2, true), 0.0);
        assert_eq!(floor_of(Set::Estimate(1.1), Role::Air, 0.2, true), 0.0);
        // Bounded by the screen's bright light: 8 more, its sign kept; no
        // floor stays none.
        assert_eq!(floor_word(0.2, true), 8.2);
        assert_eq!(floor_word(-0.2, true), -8.2);
        assert_eq!(floor_word(0.2, false), 0.2);
        assert_eq!(floor_word(0.0, true), 0.0);
        assert_eq!(floor_word(20.0, true), 15.5);
        assert_eq!(parse("constant:nan"), Set::Off);
    }

    #[test]
    fn roles_by_name() {
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_a911b49c_Wrapped.."), Some(Role::Resolve { cb: false }));
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_ReflectiveCaustics.."), Some(Role::Resolve { cb: false }));
        assert_eq!(role(b"..CS_ScreenProbes_TemporalResolve_CB_1234.."), Some(Role::Resolve { cb: true }));
        assert_eq!(
            role(b"..CS_ScreenProbes_TemporalResolve_CB_ReflectiveCaustics.."),
            Some(Role::Resolve { cb: true })
        );
        assert_eq!(role(b"..CS_CacheScreenSpaceRadiance_eed2fc35.."), Some(Role::Radiance));
        assert_eq!(role(b"CS_AccumulateLocalLightInscatteringVolume_7e2f5eef"), Some(Role::Air));
        assert_eq!(role(b"..CS_SpatialFilterAlpha_0b922bb7.."), Some(Role::Alpha));
        assert_eq!(role(b"..CS_RayMiss_06bb6e72.."), Some(Role::RayMiss));
        assert_eq!(role(b"..CS_RayMiss_Volumetrics_47ab71a3.."), None);
        assert_eq!(role(b"..CS_ScreenProbe_RayMiss_b48d48f8.."), None);
        assert_eq!(role(b"..CS_ApplyProbeIrradiance_f433b6fd.."), Some(Role::Secondary));
        assert_eq!(role(b"..CS_ShadowTileBalanceRTCost_7b2c3c1d.."), Some(Role::Lights));
        assert_eq!(role(b"..CS_LaserLightShadowRaytracing_32ed072b.."), Some(Role::Laser));
        assert_eq!(role(b"..CS_CollisionRaytraced_caf96a32.."), Some(Role::Particle));
        assert_eq!(role(b"CS_TemporalResolve"), None);
        assert_eq!(
            role(b"..CS_TemporalResolve2_Opaque_FrameStatistics_357e0818_Wrapped.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"..CS_TemporalResolve1_Opaque_6547aeeef562cc81.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_1, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"..CS_TemporalResolve1_Opaque_FrameStatistics_0ffd.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_1, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"..CS_TemporalResolveOpaque_81c535cf.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_PLAIN, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"..CS_TemporalResolveOpaque2_3c9d.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_PLAIN, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"..CS_TemporalResolveOpaque_FrameStatistics_4031.."),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Opaque, slots: REFLECTED_PLAIN, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"CS_TemporalResolve1_Alpha_34992f2b"),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Glass, slots: REFLECTED_1, depth: REFLECT_DEPTH }))
        );
        assert_eq!(
            role(b"CS_TemporalResolve2_Water_9a33a94e"),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED, depth: WATER_DEPTH }))
        );
        assert_eq!(
            role(b"CS_TemporalResolve1_Water_cdaa46da"),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED_1, depth: WATER_DEPTH }))
        );
        assert_eq!(
            role(b"CS_TemporalResolveWater_441c0b39"),
            Some(Role::Reflect(ReflectKind { target: ReflectTarget::Water, slots: REFLECTED_WATER_PLAIN, depth: WATER_DEPTH }))
        );
        assert_eq!(role(b"CS_TemporalResolveAlpha_0687"), None);
    }

    #[test]
    fn camera_constants_validate_and_decode() {
        let pack_view = |tan_x: f32, tan_y: f32, near: f32, far: f32| {
            let mut words = [0.0f32; 15];
            words[0] = tan_x;
            words[1] = tan_y;
            words[2] = -near * far / (far - near);
            words[3] = -far / (far - near);
            words[13] = near;
            words[14] = far;
            let mut bytes = [0u8; 60];
            for (i, w) in words.into_iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
            }
            bytes
        };
        let play = pack_view(0.820513, 0.461538, 0.05, 10000.0);
        assert_eq!(camera_from_view(&play), Some([0.05, 0.461538]));
        let closeup = pack_view(0.328205, 0.184615, 0.15, 10000.0);
        assert_eq!(camera_from_view(&closeup), Some([0.15, 0.184615]));
        // Truncated or mismatched projection bytes are rejected.
        assert_eq!(camera_from_view(&play[..56]), None);
        let mut bad = play;
        bad[8..12].copy_from_slice(&0.0f32.to_le_bytes());
        assert_eq!(camera_from_view(&bad), None);
        assert_eq!(camera_from_view(&[0u8; 60]), None);
        let nan = pack_view(f32::NAN, 0.45, 0.05, 10000.0);
        assert_eq!(camera_from_view(&nan), None);
    }

    /// The views the stand-in takes are among those the title's programs
    /// read (`MUD_TEST_CONTAINERS`: a folder of containers by hash,
    /// as the frame replayer keeps them: `C:\mudskipper-captures\containers`).
    #[test]
    #[ignore = "needs the title's containers"]
    fn the_views_are_read_by_the_programs() {
        use mudskipper_shader::{Container, FourCC, ResourceType, RootType};
        let folder = std::env::var("MUD_TEST_CONTAINERS").unwrap_or_else(|_| r"C:\mudskipper-captures\containers".into());
        let used = |hash: &str| {
            let bytes = std::fs::read(format!("{folder}\\{hash}.cdxil")).expect("the container");
            let c = Container::parse(&bytes).expect("a container");
            let part = c.part(FourCC::DXIL).or(c.part(FourCC::ACCC)).expect("a program");
            let programs = mudskipper_shader::native_programs(part.data).expect("programs");
            programs.into_iter().flat_map(|p| p.used).collect::<Vec<_>>()
        };
        let has = |used: &[mudskipper_shader::UsedResource], kind: ResourceType, (slot, at): (u8, u32)| {
            used.iter().any(|u| u.kind == kind && u.root == RootType::Table && (u.slot, u.table_offset_dwords) == (slot, at))
        };
        // CS_ScreenProbes_TemporalResolve_ReflectiveCaustics.
        let resolve = used("34fb51b8a0312e82");
        for u in resolve.iter().filter(|u| u.slot == 0) {
            eprintln!("resolve {:?} {:?} slot {} at {}", u.kind, u.root, u.slot, u.table_offset_dwords);
        }
        assert!(has(&resolve, ResourceType::Uav, LIGHT) && has(&resolve, ResourceType::Srv, DEPTH));
        // CS_TemporalResolve2_Opaque_FrameStatistics.
        let reflect = used("71883e40620a567a");
        for u in &reflect {
            eprintln!("{:?} {:?} slot {} at {}", u.kind, u.root, u.slot, u.table_offset_dwords);
        }
        assert!(REFLECTED.iter().any(|&at| has(&reflect, ResourceType::Uav, at)), "the reflections");
        assert!(has(&reflect, ResourceType::Srv, REFLECT_DEPTH), "the depth");
    }

    /// Every pass compiles with the system's compiler (no device needed).
    #[test]
    fn the_passes_compile() {
        for (part, entry) in [
            ("KEEP", s!("keep")),
            ("KEEP", s!("mean")),
            ("PLACE", s!("place")),
            ("GATHER", s!("gather")),
            ("GATHER", s!("gather_split")),
            ("TITLE", s!("tally")),
            ("TITLE", s!("typical")),
            ("RAISE", s!("raise")),
            ("AIR", s!("clear_air")),
            ("ALPHA", s!("bound_alpha")),
            ("SKY", s!("sky_share")),
            ("SKY", s!("sky_bands")),
            ("SKY", s!("sky_local")),
            ("SKY", s!("sample_probe")),
            ("MIRROR", s!("mirror")),
        ] {
            crate::host::compile(&format!("#define {part}\n{SOURCE}"), entry, s!("cs_5_1"))
                .unwrap_or_else(|e| panic!("{part}: {e}"));
        }
        for (part, entry) in [
            ("RAYMISS", s!("bound_raymiss")),
            ("TALLY_RAW", s!("tally_raw")),
            ("SECONDARY_U32", s!("secondary_u32")),
            ("SECONDARY_F32", s!("secondary_f32")),
            ("SECONDARY_F16", s!("secondary_f16")),
            ("LIGHTS", s!("gather_lights")),
            ("ADD_LIGHTS", s!("add_lights")),
            ("CACHE_DEPTH", s!("cache_depth")),
            ("LASER", s!("march_laser")),
            ("PARTICLE", s!("collide_particles")),
        ] {
            crate::host::compile(&format!("#define {part}\n{SOURCE_EXT}"), entry, s!("cs_5_1"))
                .unwrap_or_else(|e| panic!("EXT/{part}: {e}"));
        }
        // The replayer reads the title's own light where the passes put it,
        // past the light probe's sums, in the 256 bytes they have.
        assert!(SOURCE.contains(&format!("#define TITLE_AT {TITLE_AT}\n")));
        assert!(SOURCE.contains(&format!("#define SCALE_AT {SCALE_AT}\n")));
        assert!(SOURCE.contains(&format!("#define PROBE_AT {PROBE_AT}\n")));
        const { assert!(TITLE_AT >= 16 && TITLE_AT + 8 <= SCALE_AT && SCALE_AT + 4 <= PROBE_AT && PROBE_AT + 16 <= 256) };
        // How long the sky has been out of the view: past the bright light
        // (224) and before the readout; not read by the missed rays' pass
        // (`room_sky_lit_of`).
        assert!(SOURCE.contains("#define SHUT_AT 228\n") && SOURCE_EXT.contains("#define SHUT_AT 228\n"));
        assert!(SOURCE.contains("#define BRIGHT_AT 224\n") && 228 + 4 <= DIAG_AT);
        // The bright light kept in a room, next to it.
        assert!(SOURCE.contains("#define KEPT_AT 232\n") && 232 + 4 <= DIAG_AT && !SOURCE_EXT.contains("KEPT_AT"));
        // The game's light out under the sky, next to it.
        assert!(SOURCE.contains("#define SKYREF_AT 236\n") && 236 + 4 <= DIAG_AT && !SOURCE_EXT.contains("SKYREF_AT"));
    }

    /// The light probe's bit stays bit 0; the shading's share is the second
    /// byte, 0 with it off (the word as before).
    #[test]
    fn the_probe_word_carries_the_indoor_shading() {
        assert_eq!(probe_word(false, false, 0.0, 0.0), 0);
        assert_eq!(probe_word(true, false, 0.0, 0.0), 1);
        assert_eq!(probe_word(false, true, 0.0, 0.0), 2);
        assert_eq!(probe_word(false, false, 1.0, 0.0), 64 << 8);
        assert_eq!(probe_word(true, true, 0.5, 0.0), 1 | 2 | (32 << 8));
        assert_eq!(probe_word(false, false, 3.0, 0.0), 192 << 8);
        assert_eq!(probe_word(true, false, 7.0, 0.0), 1 | (255 << 8));
        assert_eq!(probe_word(false, false, -1.0, 0.0), 0);
        // The indoor limit in 32nds in the third byte (1.5: 48), at most 255.
        assert_eq!(probe_word(false, false, 0.0, 1.5), 48 << 16);
        assert_eq!(probe_word(true, true, 4.0, 100.0), 1 | 2 | (255 << 8) | (255 << 16));
        assert_eq!(probe_word(false, false, 0.0, -2.0), 0);
        assert_eq!(outdoor_shade_byte(0.0), 0);
        assert_eq!(outdoor_shade_byte(1.0), 64 << 24);
        assert_eq!(outdoor_shade_byte(9.0), 255 << 24);
        assert_eq!(outdoor_shade_byte(-1.0), 0);
        // (The fourth byte leaves the others alone.)
        let all = probe_word(true, true, 4.0, 100.0) | outdoor_shade_byte(4.0);
        assert_eq!(all, 1 | 2 | (255 << 8) | (255 << 16) | (255 << 24));
    }

    /// The world's up in the view's axes: straight up for a level camera,
    /// leaning towards the eye as it looks down; the opaque reflections'
    /// words carry it.
    #[test]
    fn the_worlds_up_is_read_in_the_views_axes() {
        let view = |right: [f32; 3], up: [f32; 3], forward: [f32; 3]| {
            let (tan_x, tan_y, near, far) = (0.820513f32, 0.461538f32, 0.15f32, 10000.0f32);
            let mut words = [0.0f32; 15];
            words[0] = tan_x;
            words[1] = tan_y;
            words[2] = -near * far / (far - near);
            words[3] = -far / (far - near);
            words[4] = right[0] * tan_x;
            words[7] = right[1] * tan_x;
            words[10] = right[2] * tan_x;
            words[5] = up[0] * tan_y;
            words[8] = up[1] * tan_y;
            words[11] = up[2] * tan_y;
            words[6] = forward[0];
            words[9] = forward[1];
            words[12] = forward[2];
            words[13] = near;
            words[14] = far;
            let mut bytes = [0u8; 60];
            for (i, w) in words.into_iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
            }
            bytes
        };
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        let level = view([0.8, 0.6, 0.0], [0.0, 0.0, 1.0], [0.6, -0.8, 0.0]);
        assert!(close(up_from_view(&level).unwrap(), [0.0, 1.0, 0.0]));
        // Looking 30 degrees down: up is 0.87 of the view's up, and half
        // of it points back at the eye.
        let (s, c) = (0.5f32, 0.8660254f32);
        let down = view([0.8, 0.6, 0.0], [0.6 * s, -0.8 * s, c], [0.6 * c, -0.8 * c, -s]);
        let up = up_from_view(&down).unwrap();
        assert!(close(up, [0.0, c, -s]), "{up:?}");
        // A reflection off a wall facing the eye, seen from there, goes back
        // and down: 30 degrees under the horizon, as the eye looks down.
        let r = [0.0f32, -c * s * 2.0, -(c * c - s * s)];
        let height = r[0] * up[0] + r[1] * up[1] + r[2] * up[2];
        assert!((height + 0.5).abs() < 1e-4, "{height}");
        // Not a view's constants, or axes not at right angles: none.
        assert_eq!(up_from_view(&[0u8; 60]), None);
        let skew = view([0.8, 0.6, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
        assert_eq!(up_from_view(&skew), None);
        let mut words = [7u32; 16];
        below_words(&mut words, up, 2.0);
        assert_eq!(f32::from_bits(words[2]), 0.0);
        assert_eq!(f32::from_bits(words[3]), c);
        assert_eq!(f32::from_bits(words[8]), -s);
        assert_eq!(f32::from_bits(words[15]), 1.0);
        assert_eq!(words[0], 7);
    }

    /// The mirror turns only with the slider on, and the indirect light's
    /// readout leaves the reflections' float alone.
    #[test]
    fn the_mirror_turns_below_the_horizon_only_when_asked() {
        assert!(SOURCE.contains("float below = level > 0.0 && dot(up_view, up_view) > 0.5 ? saturate(floor_light) : 0.0;"));
        assert!(SOURCE.contains("if (probe == 0u && air <= 0.0 && below <= 0.0 && gs_mglobal_open >= 1.0) return;"));
        assert!(SOURCE.contains("if (open >= 1.0 && air <= 0.0 && under <= 0.0) return;"));
        assert!(SOURCE.contains("bool modified = turned || scrubbed;"));
        assert!(!SOURCE.contains("by_bright ? 1.0 : 0.0, level)"));
    }

    #[test]
    fn camera_frame_solves_position_from_planes() {
        let pos = [-1292.0f32, 399.6, 2.15];
        let right = [0.8f32, 0.6, 0.0];
        let up = [0.0f32, 0.0, 1.0];
        let forward = [0.6f32, -0.8, 0.0];
        let (tan_x, tan_y, near, far) = (0.820513f32, 0.461538f32, 0.15f32, 10000.0f32);
        let mut words = [0.0f32; 72];
        words[0] = tan_x;
        words[1] = tan_y;
        words[2] = -near * far / (far - near);
        words[3] = -far / (far - near);
        // Columns: right * tan_x, up * tan_y, forward.
        words[4] = right[0] * tan_x;
        words[7] = right[1] * tan_x;
        words[10] = right[2] * tan_x;
        words[5] = up[0] * tan_y;
        words[8] = up[1] * tan_y;
        words[11] = up[2] * tan_y;
        words[6] = forward[0];
        words[9] = forward[1];
        words[12] = forward[2];
        words[13] = near;
        words[14] = far;
        // 4 frustum side planes passing through `pos`.
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let norm = |v: [f32; 3]| {
            let l = dot(v, v).sqrt();
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let planes = [
            norm([forward[0] * tan_x + right[0], forward[1] * tan_x + right[1], forward[2] * tan_x + right[2]]),
            norm([forward[0] * tan_x - right[0], forward[1] * tan_x - right[1], forward[2] * tan_x - right[2]]),
            norm([forward[0] * tan_y + up[0], forward[1] * tan_y + up[1], forward[2] * tan_y + up[2]]),
            norm([forward[0] * tan_y - up[0], forward[1] * tan_y - up[1], forward[2] * tan_y - up[2]]),
        ];
        for (i, n) in planes.into_iter().enumerate() {
            let base = 40 + i * 4;
            words[base] = n[0];
            words[base + 1] = n[1];
            words[base + 2] = n[2];
            words[base + 3] = -dot(n, pos);
        }
        let mut bytes = [0u8; 288];
        for (i, w) in words.into_iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        let cf = camera_frame_from_view(&bytes).expect("valid camera frame");
        for k in 0..3 {
            assert!((cf.pos[k] - pos[k]).abs() < 1e-3, "pos[{k}] = {} vs {}", cf.pos[k], pos[k]);
            assert!((cf.right[k] - right[k]).abs() < 1e-5);
            assert!((cf.up[k] - up[k]).abs() < 1e-5);
            assert!((cf.forward[k] - forward[k]).abs() < 1e-5);
        }
        assert!((cf.near - near).abs() < 1e-6 && (cf.far - far).abs() < 1e-3);
        assert!((cf.tan_x - tan_x).abs() < 1e-6 && (cf.tan_y - tan_y).abs() < 1e-6);
    }

    #[test]
    fn alpha_settings() {
        assert_eq!(alpha_parse(None), ALPHA_DEFAULT);
        assert_eq!(alpha_parse(Some("")), ALPHA_DEFAULT);
        assert_eq!(alpha_parse(Some("off")), 0.0);
        assert_eq!(alpha_parse(Some("0")), 0.0);
        assert_eq!(alpha_parse(Some("on")), ALPHA_DEFAULT);
        assert_eq!(alpha_parse(Some("1.5")), 1.5);
        assert_eq!(alpha_parse(Some("-1")), 0.0);
    }

    #[test]
    fn reflect_settings() {
        assert_eq!(reflect_parse(None), REFLECT_DEFAULT);
        assert_eq!(reflect_parse(Some("")), REFLECT_DEFAULT);
        assert_eq!(reflect_parse(Some("on")), 1.0);
        assert_eq!(reflect_parse(Some("0.5")), 0.5);
        assert_eq!(reflect_parse(Some("off")), 0.0);
        assert_eq!(reflect_parse(Some("0")), 0.0);
        let words = reflect_words(0.7, 2.0, 0.25, [2560, 1440]);
        assert_eq!(f32::from_bits(words[0]), 0.7);
        assert_eq!((f32::from_bits(words[4]), f32::from_bits(words[5])), (0.1, 0.45));
        assert_eq!((words[6], words[7]), (2560, 1440));
        assert_eq!((f32::from_bits(words[9]), f32::from_bits(words[10])), (2.0, 0.25));
        assert_eq!(words[11], 1);
        assert_eq!(f32::from_bits(words[13]), 1.0);
        assert_eq!(f32::from_bits(words[12]), 0.0);
        let old = reflect_words_gated(0.7, 2.0, 0.25, [2560, 1440], [0.15, 0.1846], 1.0, false, false, None);
        assert_eq!((f32::from_bits(old[4]), f32::from_bits(old[5])), (0.15, 0.1846));
        assert_eq!(old[11], 0);
        assert_eq!(f32::from_bits(old[13]), 0.0);
        // Indoors, the sky that only the reflected direction meets.
        let room = reflect_words_gated(0.7, 2.0, 0.25, [2560, 1440], [0.15, 0.1846], 1.0, true, true, Some(0.25));
        assert_eq!(f32::from_bits(room[12]), 1.25);
        let none = reflect_words_gated(0.7, 2.0, 0.25, [2560, 1440], [0.15, 0.1846], 1.0, true, true, Some(-3.0));
        assert_eq!(f32::from_bits(none[12]), 1.0);
    }

    /// The passes compile with the system's compiler and the host takes them.
    #[test]
    fn the_passes_build() {
        let Some(host) = host() else {
            return;
        };
        make(&host.device, |bytes| host.uav_buffer(bytes)).expect("the passes");
    }
}
