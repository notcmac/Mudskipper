//! What Beer RR (Raw Reflections, [`crate::rrraw`]) takes from the stock side
//! of the reflections: whether they are traced at the render's full size, and
//! the camera in the left-handed form larp-more-better works in.
//!
//! Beer RR by Beer, as credited by larp-more-better. Ported in part from
//! larp-more-better v0.8.1, commit 82a3657 (GPL-3.0-or-later),
//! `crates/larp-gpu/src/rrhit.rs`, itself ported from rickestrickster/larp
//! v1.3.0-rr-release (GPL-3.0-or-later, `crates/larp-gpu/src/dlssrr.rs`
//! `snapshot_hit_distance`); 2026-12-22.
//!
//! LMB's file also copies the title's own hit distance out of its reflection
//! resolve and keeps rings of the camera for it. That part is left out: CMAC
//! has its own of vodka's (`crate::rr` `note_view`, `note_hit_distance`,
//! `rr/convert.rs`), which stays the stock path as it is, and with Beer RR on
//! LMB does not read that copy either (`rrraw::replaces_hit`): the hit
//! distance is the raw trace's ([`crate::rrraw::distance`]).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

type Matrix = [[f32; 4]; 4];

static FULL_RES_REFL: AtomicBool = AtomicBool::new(false);

/// Updates whether the title's stochastic reflections run at full render resolution
/// (`true` for GI-Ultra / tier 3 and with Beer RR; `false` for GI-High and below, where
/// reflections populate the top-left quarter of the hit-distance texture).
pub fn set_full_res_reflections(full: bool) {
    FULL_RES_REFL.store(full, Relaxed);
}

/// Whether the title's stochastic reflections were last published as running at full render resolution.
pub fn full_res_reflections() -> bool {
    FULL_RES_REFL.load(Relaxed)
}

/// A camera of the title's, converted from its right-handed basis (`-Z`
/// forward) into left-handed row-vector view space (`+Z` forward).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GpuCamera {
    pub(crate) world_to_view_lh: Matrix,
    pub(crate) scale: [f32; 2],
}

impl GpuCamera {
    /// The camera of the resolve's constants, which [`crate::rr::View`] reads.
    #[cfg(test)]
    pub(crate) fn of_constants(words: &[u32]) -> Option<Self> {
        let view = crate::rr::View::of_constants(words)?;
        Self::from_rh_pose(view.world_to_view, view.position, view.scale)
    }

    /// Both RR routes pass a world-space eye here, after decoding their own CBV.
    pub(crate) fn from_rh_pose(rotation: Matrix, position: [f32; 3], scale: [f32; 2]) -> Option<Self> {
        // Convert RH (`-Z` forward, column 2 = back) -> LH (`+Z` forward, column 2 = forward = -back),
        // then populate row 3 (`-pos * R_lh`) so `[pos, 1] * WTV_lh == [0, 0, 0, 1]`.
        let mut world_to_view_lh = rotation;
        for row in world_to_view_lh.iter_mut().take(3) {
            row[2] = -row[2];
        }
        for j in 0..3 {
            // Match the viewport inverse, which takes the dot product in f64.
            world_to_view_lh[3][j] = -(0..3)
                .map(|i| f64::from(position[i]) * f64::from(world_to_view_lh[i][j]))
                .sum::<f64>() as f32;
        }
        world_to_view_lh[3][3] = 1.0;
        if !world_to_view_lh.iter().flatten().all(|v| v.is_finite()) {
            return None;
        }
        Some(Self { world_to_view_lh, scale })
    }
}

/// CMAC's stock camera pair, both matrices right-handed (`rr::View` and
/// `dlss.rs` `view_to_clip`), as the left-handed pair LMB's stock camera is:
/// `[world_to_view, view_to_clip]`. Their product, world to clip, is the same.
/// The rule by which the tests measure the pair Beer RR falls back to for a frame
/// whose trace has no camera (`dlssfg::camera_matrices` through
/// `rrraw::hit::Camera::from_lh`). Never mix one of these with one of the
/// right-handed pair.
#[cfg(test)]
pub(crate) fn lh_matrices(view: &crate::rr::View, view_to_clip: Matrix) -> [Matrix; 2] {
    let world_to_view = view.world_to_view.map(|[x, y, z, w]| [x, y, -z, w]);
    let mut to_clip = view_to_clip;
    to_clip[2] = to_clip[2].map(|v| -v);
    [world_to_view, to_clip]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAMERA_CBV_WORDS: usize = 51;

    fn turned_camera() -> ([u32; CAMERA_CBV_WORDS], [f32; 3]) {
        // 90-deg yaw rotation around Z: view_to_world = inv, world_to_view_rh = r.
        let r = [
            [0.0f32, -1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let inv = [
            [0.0f32, 1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let pos = [12.5f32, -34.25, 7.75];
        let mut words = [0u32; CAMERA_CBV_WORDS];
        for row in 0..4 {
            for col in 0..4 {
                words[row * 4 + col] = r[row][col].to_bits();
                words[32 + row * 4 + col] = inv[row][col].to_bits();
            }
        }
        words[16] = 1.25f32.to_bits();
        words[21] = 2.222f32.to_bits();
        words[48] = pos[0].to_bits();
        words[49] = pos[1].to_bits();
        words[50] = pos[2].to_bits();
        (words, pos)
    }

    #[test]
    fn gpu_camera_of_constants_converts_rh_cbv_to_lh_world_to_view() {
        let (mut words, pos) = turned_camera();
        let cam = GpuCamera::of_constants(&words).expect("valid GPU camera CBV");
        assert_eq!(cam.scale, [1.25, 2.222]);
        // Camera position transforms to origin in view space.
        let p = [pos[0], pos[1], pos[2], 1.0f32];
        let origin: [f32; 4] = std::array::from_fn(|j| (0..4).map(|i| p[i] * cam.world_to_view_lh[i][j]).sum());
        for (a, e) in origin.iter().zip([0.0f32, 0.0, 0.0, 1.0]) {
            assert!((a - e).abs() < 1e-5, "origin mismatch: {origin:?}");
        }
        // Forward in the title's RH is -back = (0, 0, -1), which must map to +Z = (0, 0, +1) in LH view space!
        let ahead = [pos[0], pos[1], pos[2] - 1.0, 1.0f32];
        let ahead_view: [f32; 4] = std::array::from_fn(|j| (0..4).map(|i| ahead[i] * cam.world_to_view_lh[i][j]).sum());
        for (a, e) in ahead_view.iter().zip([0.0f32, 0.0, 1.0, 1.0]) {
            assert!((a - e).abs() < 1e-5, "forward +Z mismatch: {ahead_view:?}");
        }
        // Reject non-orthonormal garbage.
        words[0] = 5.0f32.to_bits();
        assert!(GpuCamera::of_constants(&words).is_none());
    }

    #[test]
    fn a_pose_that_is_not_finite_gives_no_camera() {
        let (words, _) = turned_camera();
        let view = crate::rr::View::of_constants(&words).unwrap();
        assert!(GpuCamera::from_rh_pose(view.world_to_view, [0.0, f32::INFINITY, 0.0], [1.0; 2]).is_none());
        assert!(GpuCamera::from_rh_pose(view.world_to_view, [0.0; 3], [1.0; 2]).is_some());
    }

    // The pair LMB hands on for a frame whose trace has no camera, from CMAC's
    // stock one: the trace camera it is read back as is the title's own.
    #[test]
    fn the_stock_pair_turned_left_handed_reads_back_as_the_titles_camera() {
        let (words, pos) = turned_camera();
        let view = crate::rr::View::of_constants(&words).unwrap();
        // As `dlss.rs` `view_to_clip` makes it: reversed depth, right-handed.
        let to_clip = [[1.25, 0.0, 0.0, 0.0], [0.0, 2.222, 0.0, 0.0], [0.0, 0.0, 0.0001, -1.0], [0.0, 0.0, 0.1, 0.0]];
        let [world_to_view_lh, to_clip_lh] = lh_matrices(&view, to_clip);
        // The same matrix LMB's own stock path makes of the constants.
        let ours = GpuCamera::of_constants(&words).unwrap();
        for (a, b) in ours.world_to_view_lh.iter().flatten().zip(world_to_view_lh.iter().flatten()) {
            assert!((a - b).abs() < 1e-5, "{ours:?} against {world_to_view_lh:?}");
        }
        assert_eq!((to_clip_lh[2][2], to_clip_lh[2][3], to_clip_lh[3][2]), (-0.0001, 1.0, 0.1));
        // World to clip is the same through either pair.
        let through = |to_view: &Matrix, to_clip: &Matrix| -> [f32; 4] {
            let at = [3.0f32, -2.0, 1.5, 1.0];
            let seen: [f32; 4] = std::array::from_fn(|j| (0..4).map(|i| at[i] * to_view[i][j]).sum());
            std::array::from_fn(|j| (0..4).map(|i| seen[i] * to_clip[i][j]).sum())
        };
        assert_eq!(through(&view.world_to_view, &to_clip), through(&world_to_view_lh, &to_clip_lh));
        // And read back as the trace's camera is.
        let camera = crate::rrraw::hit::Camera::from_lh([world_to_view_lh, to_clip_lh]);
        assert_eq!(camera.projection, to_clip);
        assert_eq!(camera.view_to_world, view.view_to_world);
        assert_eq!(camera.world_to_view[..3], view.world_to_view[..3]);
        for (a, b) in camera.position.iter().zip(pos) {
            assert!((a - b).abs() < 1e-4, "{:?}", camera.position);
        }
    }

    #[test]
    fn reflections_are_half_size_until_said_otherwise() {
        assert!(!full_res_reflections());
        set_full_res_reflections(true);
        assert!(full_res_reflections());
        set_full_res_reflections(false);
        assert!(!full_res_reflections());
    }
}
