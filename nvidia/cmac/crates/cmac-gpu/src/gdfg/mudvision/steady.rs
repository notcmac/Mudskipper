//! Steady slides (`CMAC_AMD_MUDVISION_STEADY`, AMD only, under the master): the slides made with N+1's motion
//! (`slide.hlsl` mode 0) as steady as the real frames on thin wires, water and moving things' edges. The maths are
//! in `steady.hlsl`'s header; the CPU twin is `twin.rs` (`find_next`, `point`); the evidence and the measures are
//! in research `flicker-ghosting-2026-12-30.md`.
//!
//! Values: `all` (the default under the master), `off` (mode 0 as before, byte for byte), or one part alone for
//! A/B flights: `dilate` (N+1's nearest of 3 x 3 for the landing and the covered test: wires whole, a mover's
//! soft edge goes with it), `react` (no reactive pull in mode 0, as the
//! gap slides), `still` (a covered landing whose nearer surface moved with the landed one revealed nothing:
//! water, wires on a still view). Any other card, or the master off: off.

use std::sync::OnceLock;

pub(crate) const STEADY: &str = "CMAC_AMD_MUDVISION_STEADY";

/// The shader's flag bits (`steady.hlsl`'s `MV_FLAG_STEADY_*`), high so they never meet the lanes' low bits.
pub(crate) mod flag {
    pub const DIL: u32 = 1 << 20;
    pub const REACT: u32 = 1 << 22;
    pub const STILL: u32 = 1 << 23;
    pub const ALL: u32 = DIL | REACT | STILL;
}

/// The value's parts as flag bits (pure): unset or empty `all`; an unknown word warns (through the shared
/// `cmac_core::switch::word_in`) and keeps `all`. `master`: Mud-Vision asked for on an AMD card; without it none.
pub(crate) fn parse(raw: Option<&str>, master: bool) -> u32 {
    if !master {
        return 0;
    }
    const WORDS: [&str; 8] = ["all", "on", "1", "off", "0", "dilate", "react", "still"];
    const BITS: [u32; 8] = [flag::ALL, flag::ALL, flag::ALL, 0, 0, flag::DIL, flag::REACT, flag::STILL];
    let raw = raw.map(|r| {
        let t = r.trim();
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t)
    });
    match cmac_core::switch::word_in(STEADY, raw.map(std::ffi::OsStr::new), &WORDS) {
        Some(w) => WORDS.iter().position(|x| *x == w).map_or(flag::ALL, |i| BITS[i]),
        None => flag::ALL,
    }
}

static FLAGS: OnceLock<u32> = OnceLock::new();

/// The parts on for this run (read once; said once in the log and the black box when the switch is set).
pub(crate) fn flags() -> u32 {
    *FLAGS.get_or_init(|| {
        let cfg = super::switches::config();
        let raw = std::env::var(STEADY).ok();
        let bits = parse(raw.as_deref(), cfg.master);
        if let Some(raw) = &raw {
            let amd = crate::amd_speed::amd();
            tracing::info!(amd, bits, value = %raw, "{STEADY}: Mud-Vision's switch (AMD cards only)");
            crate::blackbox::note_speed_switch(STEADY, amd && bits != 0);
        }
        bits
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_by_default_under_the_master_and_none_without_it() {
        assert_eq!(parse(None, true), flag::ALL);
        assert_eq!(parse(Some(""), true), flag::ALL);
        assert_eq!(parse(Some("all"), true), flag::ALL);
        assert_eq!(parse(None, false), 0);
        assert_eq!(parse(Some("all"), false), 0);
    }

    #[test]
    fn each_part_alone_and_off() {
        assert_eq!(parse(Some("off"), true), 0);
        assert_eq!(parse(Some(" 0 "), true), 0);
        assert_eq!(parse(Some("dilate"), true), flag::DIL);
        assert_eq!(parse(Some("DILATE"), true), flag::DIL);
        assert_eq!(parse(Some("\"react\""), true), flag::REACT);
        assert_eq!(parse(Some("still"), true), flag::STILL);
        assert_eq!(parse(Some("sideways"), true), flag::ALL);
    }

    #[test]
    fn the_bits_match_the_shader() {
        let src = include_str!("steady.hlsl");
        assert!(src.contains("#define MV_FLAG_STEADY_DIL (1u << 20)"));
        assert!(src.contains("#define MV_FLAG_STEADY_REACT (1u << 22)"));
        assert!(src.contains("#define MV_FLAG_STEADY_STILL (1u << 23)"));
        // (No other flag of the slide shader is that high.)
        let common = include_str!("common.hlsl");
        assert!(!common.contains("<< 20") && !common.contains("1048576"));
    }

    // ---- Made scenes through the CPU twin (`twin.rs`, line for line `slide.hlsl` mode 0): the picture 48 x 24,
    // the render grid 24 x 12 (2x, the user's 1080p -> 4K), N+1's depth larger near, N's stash nearness, both raw
    // here except where a scene says the stash is the nearest of its 3 x 3 (as GDFG's is). Motion texels in render
    // pixels. Each test counts the wrong pixels before (STEADY off) and after.

    use crate::gdfg::mudvision::twin::{self, Consts, Img, Inputs};

    const W: u32 = 48;
    const H: u32 = 24;
    const RW: u32 = 24;
    const RH: u32 = 12;
    const BASE: u32 = twin::flag::INVERTED | twin::flag::STASH | twin::flag::STASH_NEAR;

    fn consts(a: f32, flags: u32) -> Consts {
        let mut c = Consts::plain([W, H], a, 0, flags);
        c.render_size = [RW as f32, RH as f32];
        c.motion_scale = [1.0 / RW as f32, 1.0 / RH as f32];
        c
    }

    struct Scene {
        n: Img,
        stash: Img,
        motion: Img,
        depth: Img,
    }

    impl Scene {
        fn slide(&self, a: f32, flags: u32) -> Img {
            let i = Inputs { n: &self.n, fin: &self.n, stash: Some(&self.stash), next_motion: Some(&self.motion), next_depth: Some(&self.depth), c: consts(a, flags), ..Default::default() };
            i.slide()
        }
    }

    /// A still view with a power line: sky 0.9, the wire one picture pixel tall (row 11, 0.2). N's stash has the
    /// wire whole (render row 5, the nearest of 3 x 3: rows 4-6); N+1's raw depth has it only in every other
    /// column (the jitter moved it off the texel centres in the others). `pan`: the view pans right by that many
    /// render texels a frame (the wire is level, so it stays on its row).
    fn wire(pan: f32) -> Scene {
        Scene {
            n: Img::new(W, H, |_, y| if y == 11 { [0.2, 0.2, 0.2, 1.0] } else { [0.9, 0.9, 0.9, 1.0] }),
            stash: Img::new(RW, RH, |_, y| [pan / RW as f32, 0.0, if (4..=6).contains(&y) { 0.5 } else { 0.01 }, 0.0]),
            motion: Img::fill(RW, RH, [-pan, 0.0, 0.0, 0.0]),
            depth: Img::new(RW, RH, |x, y| [if y == 5 && x % 2 == 0 { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]),
        }
    }

    /// Wire pixels (row 11) the slide lost to the sky, columns 4..44 (clear of the picture's sides).
    fn wire_lost(s: &Img) -> usize {
        (4..W - 4).filter(|&x| s.at(x, 11)[0] > 0.5).count()
    }

    #[test]
    fn a_thin_wire_stays_whole_in_the_slides() {
        for pan in [0.0, 1.0] {
            let s = wire(pan);
            let before = wire_lost(&s.slide(0.75, BASE));
            let after = wire_lost(&s.slide(0.75, BASE | flag::ALL));
            let dil = wire_lost(&s.slide(0.75, BASE | flag::DIL));
            let still = wire_lost(&s.slide(0.75, BASE | flag::STILL));
            eprintln!("wire pan {pan}: lost before {before}, after {after} (dilate alone {dil}, still alone {still}) of 40");
            assert!(before >= 15, "the scene shows the dashes: {before}");
            assert_eq!(after, 0);
            assert_eq!(dil, 0);
            // (And no sky pixel turned dark: the wire is not thickened beyond its picture pixels.)
            let a = s.slide(0.75, BASE | flag::ALL);
            let dark = (4..W - 4).flat_map(|x| (0..H).map(move |y| (x, y))).filter(|&(x, y)| y != 11 && a.at(x, y)[0] < 0.85).count();
            assert_eq!(dark, 0);
        }
    }

    /// Water panned 1 render texel a frame below a far bank (nearness 0.1): a pattern everywhere; on the water (render rows 6-11) N's stash has the
    /// water's surface (0.5) while N+1's depth, copied before the water is drawn, has the bottom (0.2). `same`: N+1's
    /// depth has the surface too (what a slide of a consistent frame does: the reference).
    fn water(same: bool) -> Scene {
        let pat = |x: u32, y: u32| 0.5 + 0.4 * ((x as f32) * 0.7 + (y as f32) * 1.3).sin();
        Scene {
            n: Img::new(W, H, |x, y| {
                let v = pat(x, y);
                [v, v * 0.8, 0.3, 1.0]
            }),
            stash: Img::new(RW, RH, |_, y| [1.0 / RW as f32, 0.0, if y >= 6 { 0.5 } else { 0.1 }, 0.0]),
            motion: Img::fill(RW, RH, [-1.0, 0.0, 0.0, 0.0]),
            depth: Img::new(RW, RH, |_, y| [if y >= 6 { if same { 0.5 } else { 0.2 } } else { 0.1 }, 0.0, 0.0, 0.0]),
        }
    }

    fn differ(a: &Img, b: &Img, rows: std::ops::Range<u32>, tol: f32) -> usize {
        (6..W - 6).flat_map(|x| rows.clone().map(move |y| (x, y))).filter(|&(x, y)| (0..3).any(|c| (a.at(x, y)[c] - b.at(x, y)[c]).abs() > tol)).count()
    }

    #[test]
    fn water_moves_with_its_surface_not_pasted_from_around() {
        let reference = water(true).slide(0.75, BASE);
        let w = water(false);
        let before = differ(&w.slide(0.75, BASE), &reference, 12..H, 0.02);
        let after = differ(&w.slide(0.75, BASE | flag::ALL), &reference, 12..H, 0.02);
        eprintln!("water: wrong pixels before {before}, after {after} of {}", (W - 12) * 12);
        assert!(before > 100, "the scene shows the smears: {before}");
        assert_eq!(after, 0);
        // (The land above is as it was.)
        assert_eq!(differ(&w.slide(0.75, BASE | flag::ALL), &reference, 0..12, 0.02), 0);
    }

    /// A fast box: 8 picture pixels (4 texels) right a frame over a still dark floor; its picture 1 pixel wider on
    /// each side than its motion (the upscaler's soft edge, 0.55). N's stash the nearest of 3 x 3 (as GDFG's), with
    /// the box's motion; N+1's raw. `ideal`: N's box and soft edges moved by a.
    struct BoxScene {
        scene: Scene,
    }
    fn fast_box() -> BoxScene {
        let box_n = |x: u32| (12..24).contains(&x);
        let rows = |y: u32| (4..20).contains(&y);
        let n = Img::new(W, H, |x, y| {
            let v = if rows(y) && box_n(x) {
                1.0
            } else if rows(y) && (x == 11 || x == 24) {
                0.55
            } else {
                0.1
            };
            [v, v, v, 1.0]
        });
        let stash = Img::new(RW, RH, |x, y| if (5..13).contains(&x) && (1..11).contains(&y) { [4.0 / RW as f32, 0.0, 0.5, 0.0] } else { [0.0, 0.0, 0.01, 0.0] });
        let on1 = |x: u32, y: u32| (10..16).contains(&x) && (2..10).contains(&y);
        let motion = Img::new(RW, RH, |x, y| if on1(x, y) { [-4.0, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(RW, RH, |x, y| [if on1(x, y) { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
        BoxScene { scene: Scene { n, stash, motion, depth } }
    }
    fn box_ideal(a: f32) -> Img {
        let shift = (8.0 * a).round() as i32;
        Img::new(W, H, |x, y| {
            let x0 = x as i32 - shift;
            let rows = (4..20).contains(&y);
            let v = if rows && (12..24).contains(&x0) {
                1.0
            } else if rows && (x0 == 11 || x0 == 24) {
                0.55
            } else {
                0.1
            };
            [v, v, v, 1.0]
        })
    }

    #[test]
    fn a_fast_box_keeps_its_soft_edges_and_leaves_no_ghost() {
        let b = fast_box();
        for a in [0.5, 0.75] {
            let ideal = box_ideal(a);
            let before = differ(&b.scene.slide(a, BASE), &ideal, 6..18, 0.1);
            let after = differ(&b.scene.slide(a, BASE | flag::ALL), &ideal, 6..18, 0.1);
            eprintln!("fast box a {a}: wrong pixels before {before}, after {after}");
            // (The leading soft edge now goes with the box; the trailing one is still lost: research note.)
            assert!(after < before, "a {a}: {after} >= {before}");
            // (Where the box was, the floor: no ghost of it, before or after.)
            let s = b.scene.slide(a, BASE | flag::ALL);
            let ghost = (6..18).flat_map(|y| (8..12).map(move |x| (x, y))).filter(|&(x, y)| s.at(x, y)[0] > 0.2).count();
            assert_eq!(ghost, 0, "a {a}");
        }
    }

    /// The square of `twin`'s tests with its true motion in the stash: what it revealed is still revealed with
    /// every part on (the still part does not hold a mover's colour behind it).
    #[test]
    fn a_mover_still_reveals_the_floor_with_every_part_on() {
        const S: u32 = 32;
        let on_n = |x: u32, y: u32| (8..16).contains(&x) && (8..24).contains(&y);
        let on_n1 = |x: u32, y: u32| (12..20).contains(&x) && (8..24).contains(&y);
        let n = Img::new(S, S, |x, y| if on_n(x, y) { [1.0, 1.0, 1.0, 1.0] } else { [0.1, 0.2, 0.3, 1.0] });
        let motion = Img::new(S, S, |x, y| if on_n1(x, y) { [-4.0, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(S, S, |x, y| if on_n1(x, y) { [0.9, 0.0, 0.0, 0.0] } else { [0.1, 0.0, 0.0, 0.0] });
        let stash = Img::new(S, S, |x, y| if on_n(x, y) { [4.0 / S as f32, 0.0, 0.9, 0.0] } else { [0.0, 0.0, 0.1, 0.0] });
        let c = Consts::plain([S, S], 0.5, 0, BASE | flag::ALL);
        let i = Inputs { n: &n, fin: &n, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), c, ..Default::default() };
        let pt = i.point([9, 16]);
        assert!(!pt.found);
        assert!((pt.rgb[0] - 0.1).abs() < 1e-5, "{:?}", pt.rgb);
        for x in 11..17 {
            assert!((i.point([x, 16]).rgb[0] - 1.0).abs() < 1e-5, "x {x}");
        }
    }
}
