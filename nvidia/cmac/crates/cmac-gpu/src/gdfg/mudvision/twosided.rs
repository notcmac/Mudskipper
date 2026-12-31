//! Two-sided covered test (`CMAC_AMD_MUDVISION_TWOSIDED`, AMD only, under the master; on by default there): the
//! slides made with N+1's motion (`slide.hlsl` mode 0) judge a landing covered as GDFG does (`gdfg.hlsl`
//! `same_surface`, `cam_same`, `same_motion` and its class rule), not by the one-sided depth test. The maths are in
//! `twosided.hlsl`'s header; the CPU twin is `twin.rs`; the tests are `steady.rs`'s.
//!
//! Values: on (unset, empty, `on`, `1`, `true`, `yes`, `all`), `nocam` (without the cameras' depth: the 12 % rule
//! everywhere), or off (`0`, `off`, `false`, `no`: mode 0 as before, byte for byte). Any other card, or the master
//! off: off.
//!
//! The bits (11 and 12) travel in the second flag word STEADY2, the high 24 bits of the slide's `stencil_mask` constant
//! (`common.hlsl`: the root signature has 62 constants and 2 tables, no room for a 63rd word). With the cameras,
//! N+1 -> N's [`super::slide1::depth_reprojection`] goes in `cam_override` (unused in mode 0 but for STEP's ratio in
//! its first word): scaled so that word is the ratio when STEP is on ([`pack_camera`]; the projection is the same at
//! any scale).

use std::sync::OnceLock;

pub(crate) const TWOSIDED: &str = "CMAC_AMD_MUDVISION_TWOSIDED";

/// STEADY2's bits (`twosided.hlsl`'s `MV_TWO_*`).
pub(crate) mod bit {
    /// The two-sided test in place of the one-sided one.
    pub const ON: u32 = 1 << 11;
    /// N+1 -> N's camera matrix is in cam_override (set by `slide::record` only when it is given).
    pub const CAM: u32 = 1 << 12;
}

/// What the switch asks (pure): `(on, cameras wanted)`; `master`: Mud-Vision asked for on an AMD card.
pub(crate) fn parse(raw: Option<&str>, master: bool) -> (bool, bool) {
    if !master {
        return (false, false);
    }
    const WORDS: [&str; 10] = ["on", "1", "true", "yes", "all", "nocam", "off", "0", "false", "no"];
    let raw = raw.map(|r| {
        let t = r.trim();
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t).trim()
    });
    match cmac_core::switch::word_in(TWOSIDED, raw.map(std::ffi::OsStr::new), &WORDS) {
        Some("nocam") => (true, false),
        Some("off" | "0" | "false" | "no") => (false, false),
        _ => (true, true),
    }
}

static ASKED: OnceLock<(bool, bool)> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// What a card test asks of `slide::record` on its own thread (`twin.rs`' `the_twin_matches_the_card`); None: the
    /// run's.
    pub(crate) static TEST_ASKED: std::cell::Cell<Option<(bool, bool)>> = const { std::cell::Cell::new(None) };
}

/// The switch for this run (read once; said once in the log and the black box when it is set).
pub(crate) fn asked() -> (bool, bool) {
    #[cfg(test)]
    if let Some(a) = TEST_ASKED.with(std::cell::Cell::get) {
        return a;
    }
    *ASKED.get_or_init(|| {
        let cfg = super::switches::config();
        let raw = std::env::var(TWOSIDED).ok();
        let got = parse(raw.as_deref(), cfg.master);
        if let Some(raw) = &raw {
            let amd = crate::amd_speed::amd();
            tracing::info!(amd, on = got.0, cameras = got.1, value = %raw, "{TWOSIDED}: Mud-Vision's switch (AMD cards only)");
            crate::blackbox::note_speed_switch(TWOSIDED, amd && got.0);
        }
        got
    })
}

/// STEADY2 and cam_override for a mode-0 slide (pure): `on` the switch, `camera` N+1 -> N's matrix when known (and
/// wanted), `step` STEP's ratio when it goes in cam_override's first word. With a camera: the matrix scaled so that
/// its first word is the ratio (its first word must be clearly positive, else the camera is left out); with none:
/// STEP's matrix (the unit with the ratio first) as before. `(STEADY2, cam_override)`.
pub(crate) fn pack_camera(on: bool, camera: Option<[[f32; 4]; 4]>, step: Option<f32>) -> (u32, Option<[[f32; 4]; 4]>) {
    let unit_with = |r: f32| {
        let mut m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        m[0][0] = r;
        m
    };
    if !on {
        return (0, step.map(unit_with));
    }
    let scaled = camera.and_then(|m| match step {
        None => Some(m),
        Some(r) if m[0][0] > 1e-6 && m[0][0].is_finite() => {
            let k = r / m[0][0];
            let s = m.map(|row| row.map(|v| v * k));
            s.iter().flatten().all(|v| v.is_finite()).then_some(s)
        }
        Some(_) => None,
    });
    match scaled {
        Some(m) => (bit::ON | bit::CAM, Some(m)),
        None => (bit::ON, step.map(unit_with)),
    }
}

/// N+1 -> N's camera matrix for N's mode-0 slides ([`super::slide1::depth_reprojection`]): N's camera from the
/// frame ring, N+1's as read (`camera::next_camera`). None: off, `nocam`, or a camera unknown.
pub(crate) fn camera_of(n: super::frame::FrameId) -> Option<[[f32; 4]; 4]> {
    let (on, cams) = asked();
    if !(on && cams) {
        return None;
    }
    let this = super::frame::ring().get(n)?.camera?;
    let next = super::camera::next_camera(n)?;
    super::slide1::depth_reprojection(&next, &this)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fgcamera::Camera;

    #[test]
    fn on_by_default_under_the_master_and_off_without_it() {
        assert_eq!(parse(None, true), (true, true));
        assert_eq!(parse(Some(""), true), (true, true));
        assert_eq!(parse(Some(" ON "), true), (true, true));
        assert_eq!(parse(Some("nocam"), true), (true, false));
        for off in ["0", "off", "false", "No", "\"off\""] {
            assert_eq!(parse(Some(off), true), (false, false), "{off}");
        }
        assert_eq!(parse(Some("sideways"), true), (true, true));
        assert_eq!(parse(None, false), (false, false));
        assert_eq!(parse(Some("on"), false), (false, false));
    }

    #[test]
    fn the_bits_match_the_shader() {
        let src = include_str!("twosided.hlsl");
        assert!(src.contains("#define MV_TWO_ON (1u << 11)") && bit::ON == 1 << 11);
        assert!(src.contains("#define MV_TWO_CAM (1u << 12)") && bit::CAM == 1 << 12);
        // (STEADY2 is one word for every part, each bit its own, none among the stencil classes' 8.)
        let others = [crate::gdfg::mudvision::steady::flag2::CUTS, crate::gdfg::mudvision::steady::flag2::EDGEMOTION, crate::gdfg::mudvision::steady::flag2::CUTS_OWN, crate::gdfg::mudvision::back::S2_BACK, crate::gdfg::mudvision::slide::S2_TILES];
        let every = [bit::ON, bit::CAM].into_iter().chain(others).collect::<Vec<u32>>();
        assert_eq!(every.iter().fold(0, |m, b| m | b).count_ones(), every.len() as u32);
        assert!(every.iter().all(|b| b & 0xFF == 0));
        // (The twin's constants are the shader's.)
        use super::super::twin::{TWO_CAM_TEXELS, TWO_CAM_TOL, TWO_OWN_TOL, TWO_SURFACE};
        assert!(src.contains("#define MV_TWO_SURFACE 0.12") && TWO_SURFACE == 0.12);
        assert!(src.contains("#define MV_TWO_CAM_TOL 0.04") && TWO_CAM_TOL == 0.04);
        assert!(src.contains("#define MV_TWO_CAM_TEXELS 1.0") && TWO_CAM_TEXELS == 1.0);
        assert!(src.contains("#define MV_TWO_OWN_TOL 0.02") && TWO_OWN_TOL == 0.02);
        let common = include_str!("common.hlsl");
        assert!(common.contains("uint stencil_mask;") && common.contains("bool mv_has2(uint bit) { return (stencil_mask & bit) != 0u; }"));
        // (Joined after steady.hlsl, whose helpers it reads, and before slide.hlsl, which calls it.)
        let s = super::super::slide::SOURCE;
        let (st, two, sl) = (s.find("Steady slides (").unwrap(), s.find("Two-sided covered test").unwrap(), s.find("The warp (L12").unwrap());
        assert!(st < two && two < sl);
    }

    #[test]
    fn off_leaves_steps_matrix_as_it_was() {
        assert_eq!(pack_camera(false, None, None), (0, None));
        let (b, m) = pack_camera(false, Some([[2.0; 4]; 4]), Some(1.5));
        assert_eq!(b, 0);
        assert_eq!(m.unwrap()[0][0], 1.5);
        assert_eq!(m.unwrap()[1], [0.0, 1.0, 0.0, 0.0]);
        // (On without a camera: the bit alone, STEP's matrix as before.)
        let (b, m) = pack_camera(true, None, Some(1.5));
        assert_eq!(b, bit::ON);
        assert_eq!(m.unwrap()[0][0], 1.5);
    }

    fn camera(position: [f32; 3], yaw: f32, depth: [f32; 2]) -> Camera {
        let (s, c) = yaw.sin_cos();
        Camera {
            position,
            right: [c, 0.0, -s],
            up: [0.0, 1.0, 0.0],
            back: [s, 0.0, c],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.0, 0.0],
            depth,
            viewport: [1920.0, 1080.0],
        }
    }

    /// The shader's use (`mv_two_cam`): the point of N+1 at p, depth d, in N: (uv, device depth); None behind.
    fn apply(m: &[[f32; 4]; 4], p: [f32; 2], d: f32) -> Option<([f32; 2], f32)> {
        let i = [p[0] * 2.0 - 1.0, 1.0 - p[1] * 2.0, d, 1.0];
        let o: [f32; 4] = std::array::from_fn(|r| (0..4).map(|k| m[r][k] * i[k]).sum());
        (o[3] > 1e-8).then(|| ([o[0] / o[3] * 0.5 + 0.5, 0.5 - o[1] / o[3] * 0.5], o[2] / o[3]))
    }

    /// The matrix gives the point's place and depth in N as the cameras' reference does, for every depth
    /// convention; and scaled for STEP, its first word is the ratio and the point lands the same.
    #[test]
    fn the_depth_matrix_lands_where_the_cameras_say() {
        for depth in [[0.0f32, 0.1], [-1.0001e-4, 0.1], [-1.0001, -0.10001]] {
            let next = camera([12.0, 3.5, -24.0], 0.3, depth);
            for this in [camera([12.0, 3.5, -24.0], 0.3, depth), camera([12.6, 3.6, -23.4], 0.32, depth), camera([11.0, 2.5, -25.5], 0.25, depth)] {
                let m = super::super::slide1::depth_reprojection(&next, &this).expect("matrix");
                let (_, sm) = pack_camera(true, Some(m), Some(2.5));
                let sm = sm.unwrap();
                assert!((sm[0][0] - 2.5).abs() < 1e-5);
                for p in [[0.5f32, 0.5], [0.2, 0.7], [0.9, 0.1]] {
                    for dist in [3.0f32, 20.0, 200.0] {
                        // (The device depth of a point `dist` ahead of N+1's camera.)
                        let d = (-dist * depth[0] + depth[1]) / dist;
                        let want = crate::fgcamera::by_cameras(&next, &this, p, d, false);
                        let got = apply(&m, p, d);
                        let scaled = apply(&sm, p, d);
                        match (want, got, scaled) {
                            (Some((wq, wd)), Some((gq, gd)), Some((sq, sd))) => {
                                for (a, b) in [(wq[0], gq[0]), (wq[1], gq[1]), (gq[0], sq[0]), (gq[1], sq[1])] {
                                    assert!((a - b).abs() < 2e-4, "{depth:?} {p:?} {dist}: {a} {b}");
                                }
                                assert!((wd - gd).abs() <= 2e-4 * wd.abs().max(1e-3), "{depth:?} {p:?} {dist}: depth {wd} {gd}");
                                assert!((gd - sd).abs() <= 1e-5 * gd.abs().max(1e-3));
                            }
                            (None, None, None) => {}
                            other => panic!("{depth:?} {p:?} {dist}: {other:?}"),
                        }
                    }
                }
            }
        }
    }
}
