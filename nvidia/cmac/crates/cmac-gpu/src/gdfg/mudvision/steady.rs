//! Steady slides (`CMAC_AMD_MUDVISION_STEADY`, AMD only, under the master): the slides made with N+1's motion
//! (`slide.hlsl` mode 0) as steady as the real frames on thin wires, water and moving things' edges. The maths are
//! in `steady.hlsl`'s header; the CPU twin is `twin.rs` (`find_next`, `point`); the evidence and the measures are
//! in research `flicker-ghosting-2026-12-30.md`.
//!
//! Values: `all` (the default under the master), `off` (mode 0 as before, byte for byte), or one part alone for
//! A/B flights: `dilate` (a thin surface of N+1's 3 x 3 landed on: wires whole), `react` (no reactive pull in
//! mode 0, as the gap slides), `still` (a covered landing whose nearer surface moved with the landed one revealed
//! nothing: water, wires on a still view), `reveal` (a classed point keeps N's own only where nothing landed, not
//! where its landing was revealed: no copy of a near thing's trailing band), `sharp` (the resample's softening
//! given back, on the gap slides too; only with an edge part on: `CMAC_AMD_MUDVISION_EDGES=off` is the plain gap
//! frame, which has no sharpening, so the mode-0 slides are not sharpened either and every slide is as soft as
//! before: [`with_edges`]), `glass` (a covered landing judged against N's own phase-82 depth, copied before the glass
//! as N+1's is, where its copy is still held and done: a moving car's window not revealed; else the stash's test),
//! `halo` (with N's own depth: a landing covered only by the stash's 3 x 3, its surface moving with the landed one
//! within 15 %, not revealed: no outline round a treetop against the sky), `gaps` (with N's own depth: a landing seen
//! through a tiny gap takes the nearest N texel at its depth: the road through the leaves), `behind` (a landing whose
//! N surface is another mover only 1 % nearer is covered: no tyre smear behind a fast car), `across` (DIL's re-landing
//! also within half a render texel of a thin surface N+1's texels missed along its run: a drop wire's soft picture
//! lands on the wire, not the ground beside it), `step` (the stash motion, N-1 to N, scaled by the camera step N -> N+1
//! over N-1 -> N before every motion comparison: a receding car not shredded into bands at an uneven pace), `stay` (a
//! covered landing whose N surface is still beside it in N+1, moving with it there, not revealed: no sky dots along a
//! treetop or a car roof where the jitter put N's texel on the leaf and N+1's on the sky), `chase` (a chase camera's
//! subject over streaming ground), `needle` (with N's own depth: a landing in a jitter puncture of a nearer surface N
//! had, or on one no start found, is that surface's: no sand dots between pine needles), `motion` (GDFG's same-motion check:
//! a seen landing whose N surface moved unlike it is covered: no tailgate copy behind a chased car), `ground` (GDFG's
//! 0.35 edge guard: the reveal walk and search take only ground moving the landed way, the walk over the whole band),
//! `classmove` (a classed point that did not land takes N's point carried by its own motion, not N unmoved), `path` (a landing seen in N
//! read on its own path, curved across its motion by N-1 -> N against N -> N+1 and spaced by nearness, GDFG's `path_k`
//! and perspective timing: the near road ahead on slide 2 where its perspective puts it, not on the straight line).
//! `masks` (or `all+masks`) is asked for by name only: the game's reactive and transparency masks copied at the
//! upscaler's dispatch for N's stash (`masks.rs`), and what they mark never revealed. `nextstash` (or
//! `all+nextstash`) is asked for by name only too: N+1's early motion and depth stashed by GDFG's own stash pass (the
//! nearest of each 3 x 3, as N's) and landed on, N's covered test like with like (the twin: wires, needles and thin
//! limbs whole without DIL, ACROSS or NEEDLE; but every thick edge of N+1 dilated too, so the band of a departed car
//! beside a still pole that review 1 removed is back: the tests under "NEXT" below). The off words are the
//! sibling switches' (`0`, `off`, `false`, `no`). Any other card, or the master off: off.

use std::sync::OnceLock;

pub(crate) const STEADY: &str = "CMAC_AMD_MUDVISION_STEADY";

/// The shader's flag bits (`steady.hlsl`'s `MV_FLAG_STEADY_*`), high so they never meet the lanes' low bits.
pub(crate) mod flag {
    pub const DIL: u32 = 1 << 20;
    /// The stash motion (N-1 to N) scaled by the camera step N -> N+1 over N-1 -> N before it is compared with N+1's
    /// (`step_ratio`): like with like at an uneven pace (a receding car not shredded at a repeat/jump).
    /// Bit 19: below DIL, as bits 11-19 are free of the lanes' (`slide::flag`, 1 to 1024) and SURFACE has 21.
    pub const STEP: u32 = 1 << 19;
    /// With REVEAL: a classed point takes the reveal search's N point only where N's own phase-82 depth there is the
    /// landed surface's (within 10 %); else N's own point, as before REVEAL (leaves: the search lands on the sky,
    /// a billboard, the far hills beyond the bush, a speckle in the canopy).
    pub const SURFACE: u32 = 1 << 21;
    pub const REACT: u32 = 1 << 22;
    pub const STILL: u32 = 1 << 23;
    pub const SHARP: u32 = 1 << 24;
    /// The game's masks copied for the stash (`masks.rs`) and used: asked for by name only (its copies are
    /// not yet seen on the card in a flight).
    pub const MASKS: u32 = 1 << 25;
    /// A classed point keeps N's own only where nothing landed (or its revealed landing found no N point around).
    pub const REVEAL: u32 = 1 << 26;
    /// A covered landing is judged against N's own phase-82 depth (before the glass, as N+1's), where its copy is
    /// still held and done (`present::record_next`; else the stash's test as before): glass is not revealed.
    pub const GLASS: u32 = 1 << 27;
    /// A covered landing N's own phase-82 depth saw, whose stash surface moved with it within max(1 texel, 15 % of
    /// its motion), covered only by the stash's 3 x 3: not revealed (a treetop's halo against the sky).
    pub const HALO: u32 = 1 << 28;
    /// A covered landing seen through a tiny gap of N+1 (1 to 3 texels along its motion) takes the nearest N texel at
    /// its depth by N's own phase-82 depth (leaves over a moving road).
    pub const GAPS: u32 = 1 << 29;
    /// The parts that read N's own phase-82 depth (t5): its copy is made and bound when any is on.
    pub const OWN_DEPTH: u32 = GLASS | HALO | GAPS | SURFACE | STAY | NEEDLE;
    /// A landing whose N surface is another mover nearer by only 1 % (a tyre over its road) is covered too, and the
    /// reveal search skips such points.
    pub const BEHIND: u32 = 1 << 30;
    /// DIL's re-landing also within half a render texel across a thin surface N+1's texels missed along its run
    /// (under a texel wide: a drop wire's soft picture in N lands on the wire, not on the ground beside it).
    pub const ACROSS: u32 = 1 << 31;
    /// A covered landing whose N surface is still beside it in N+1 (N+1's nearest of the 3 x 3 around it, at that
    /// surface's nearness) moving with it there: not revealed (a leaf's or a car roof's edge texel jittered onto the sky
    /// in N+1 only; the reveal search took the sky: bright dots on slide 2). Bit 18, the free bit below STEP.
    pub const STAY: u32 = 1 << 18;
    /// A chase camera's subject still on the picture over a streaming background (the user's 2026-12-30 drive: the
    /// back of the car ghosty, a ring round the player running in a circle): mode 0's covered landing takes the first N
    /// point at its depth along its own motion line, and the gap slides' reveal and dilation (`gapframe.rs` ext.w bit 8,
    /// the mending pass's bit 4) leave the background moving. Bit 17, the free bit below STAY.
    pub const CHASE: u32 = 1 << 17;
    /// A landing in a jitter puncture of a nearer surface N+1 has on both sides of it (a hole of 1 or 2 render texels
    /// along a row, a column or a diagonal) that N had there by its own phase-82 depth, carried by that surface's motion:
    /// that surface's landing (thin pine needles over far sand: the reveal search pasted sand dots between them on
    /// slide 2). Bit 16, the free bit below CHASE.
    pub const NEEDLE: u32 = 1 << 16;
    /// GDFG's FG3c same-motion check (2026-12-02): a landing N saw, moving a mover's distance,
    /// whose N surface moved unlike it (N's at the landing's own place like it) is covered (under a chase camera the
    /// road behind the subject's rear is as near as its tailgate: "landed and seen" pasted the tailgate on slide 2).
    /// Bit 15, the first free bit below NEEDLE (bits 11-15 are none of the lanes').
    pub const MOTION: u32 = 1 << 15;
    /// GDFG's FG3e edge-motion guard (2026-12-04, its 0.35 rule): CHASE's walk and the reveal search take only ground
    /// that moves the landed ground's way at 0.35 of its speed or more (never the held subject's low body or tailgate),
    /// and the walk covers the whole band (up to x, never past it) in at most `MV_STEADY_CHASE_MOST` steps, with none
    /// by x x itself; the gap slides' CHASE walk the same
    /// (`gapframe.rs` ext.w bit 1024). Bit 14.
    pub const GROUND: u32 = 1 << 14;
    /// GDFG's classed rule, with REVEAL: a classed point that did not land and see takes N's point carried by its own motion
    /// (`mv_find_own`), never N's pixel unmoved (a revealed limb drawn where it used to be). Bit 13.
    pub const CLASSMOVE: u32 = 1 << 13;
    /// A landing seen in N read on the surface's own path (GDFG's `path_k` and perspective timing, a Mud-Vision copy):
    /// curved across its motion by N-1 -> N against N -> N+1, and spaced by nearness (a surface nearing the camera
    /// speeds up on the screen), not moved linearly in a (the road ahead's hold/jump feel). Bit 11, the lowest bit
    /// above the lanes' (`slide::flag`, 1 to 1024).
    pub const PATH: u32 = 1 << 11;
    /// N+1's early motion and depth stashed by GDFG's own stash pass (the nearest of each 3 x 3, as N's stash) when
    /// they are copied (`inputs::record_copy`, `crate::gdfg::stash` under `inputs::next_stash_game`), bound at t15:
    /// mode 0 lands on N+1's stash, not its raw texels, so N's covered test is like with like (a wire, a hair, a needle
    /// in only some of N+1's texels was landed past, then called covered by N's dilated stash and taken from 4 to 32
    /// pixels away: dashes and specks on slide 2). Bit 12 (bits 11-15 are free of the lanes'; 11 is the path item's).
    /// Asked for by name only (`nextstash`, `all+nextstash`), not in [`ALL`]: it dilates N+1's thick edges too, and the
    /// band review 1 removed (a departed car's pixels beside a still pole) is back with it (the twin tests under NEXT).
    pub const NEXT: u32 = 1 << 12;
    /// Unset, empty, `all`, `on`: these.
    pub const ALL: u32 = DIL | STEP | SURFACE | REACT | STILL | SHARP | REVEAL | GLASS | HALO | GAPS | BEHIND | ACROSS | STAY | CHASE | NEEDLE | MOTION | GROUND | CLASSMOVE | PATH;
}

/// The value's parts as flag bits (pure): unset or empty `all`; an unknown word warns (through the shared
/// `cmac_core::switch::word_in`) and keeps `all`. `master`: Mud-Vision asked for on an AMD card; without it none.
pub(crate) fn parse(raw: Option<&str>, master: bool) -> u32 {
    if !master {
        return 0;
    }
    // (The off words as the sibling switches' `value_on`: 0, off, false, no, any case.)
    const WORDS: [&str; 32] = ["all", "on", "1", "true", "yes", "off", "0", "false", "no", "dilate", "react", "still", "sharp", "masks", "all+masks", "reveal", "glass", "halo", "gaps", "behind", "across", "step", "surface", "stay", "chase", "needle", "motion", "ground", "classmove", "path", "nextstash", "all+nextstash"];
    const BITS: [u32; 32] = [flag::ALL, flag::ALL, flag::ALL, flag::ALL, flag::ALL, 0, 0, 0, 0, flag::DIL, flag::REACT, flag::STILL, flag::SHARP, flag::MASKS, flag::ALL | flag::MASKS, flag::REVEAL, flag::GLASS, flag::HALO, flag::GAPS, flag::BEHIND, flag::ACROSS, flag::STEP, flag::SURFACE, flag::STAY, flag::CHASE, flag::NEEDLE, flag::MOTION, flag::GROUND, flag::CLASSMOVE, flag::PATH, flag::NEXT, flag::ALL | flag::NEXT];
    let raw = raw.map(|r| {
        let t = r.trim();
        t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(t).trim()
    });
    match cmac_core::switch::word_in(STEADY, raw.map(std::ffi::OsStr::new), &WORDS) {
        Some(w) => WORDS.iter().position(|x| *x == w).map_or(flag::ALL, |i| BITS[i]),
        None => flag::ALL,
    }
}

/// `bits` with SHARP only while an edge part is on (pure; `edges`: `switches::Edges::any`). The gap slides are
/// sharpened by the edge passes alone (`gapframe.rs`' ext.w bit 4); with every edge part off they are GDFG's plain
/// gap frame, so the mode-0 slides drop SHARP too: the slides agree in sharpness and `EDGES=off` stays the
/// baseline of all the edge work (the plain gap path, shared with GDFG, is not touched).
pub(crate) fn with_edges(bits: u32, edges: bool) -> u32 {
    if edges { bits } else { bits & !flag::SHARP }
}

/// STEP: a camera step's size, metres over this depth plus radians turned (a time hitch scales both parts alike, so
/// the weighting moves the ratio little).
pub(crate) const STEP_DEPTH_M: f32 = 10.0;
/// STEP: steps with the larger below this (a camera standing still or creeping) say nothing: no ratio.
pub(crate) const STEP_FLOOR: f32 = 0.001;
/// STEP: a ratio within this factor of 1 is 1 (frame-time jitter: the slides as before, byte for byte).
pub(crate) const STEP_EVEN: f32 = 1.2;
/// STEP: the ratio held within 1 / this .. this (a step near nothing beside a whole one).
pub(crate) const STEP_MOST: f32 = 16.0;

/// STEP's ratio (pure): the camera's step N -> N+1 (`this` to `next`) over N-1 -> N (`last` to `this`), each as
/// `super::camera::jump_between`'s (metres, degrees) weighted by [`STEP_DEPTH_M`]. None: the larger step under
/// [`STEP_FLOOR`], the ratio within [`STEP_EVEN`] of 1, or not finite (the stash motion compared as it is).
pub(crate) fn step_ratio(last: (f32, f32), this: (f32, f32)) -> Option<f32> {
    let size = |j: (f32, f32)| j.0 / STEP_DEPTH_M + j.1.to_radians();
    let (s0, s1) = (size(last), size(this));
    if !(s0.is_finite() && s1.is_finite()) || s0.max(s1) < STEP_FLOOR {
        return None;
    }
    let r = (s1 / s0.max(1e-9)).clamp(1.0 / STEP_MOST, STEP_MOST);
    (r > STEP_EVEN || r < 1.0 / STEP_EVEN).then_some(r)
}

/// STEP's ratio for N's mode-0 slides: N-1's and N's cameras from the frame ring, N+1's as read
/// (`camera::next_camera`). None: STEP off, or a camera unknown.
pub(crate) fn step_of(n: super::frame::FrameId) -> Option<f32> {
    if flags() & flag::STEP == 0 {
        return None;
    }
    // (The ring's lock let go before the camera state's is taken.)
    let (last, this) = {
        let ring = super::frame::ring();
        (ring.get(super::frame::FrameId(n.0.checked_sub(1)?))?.camera?, ring.get(n)?.camera?)
    };
    let next = super::camera::next_camera(n)?;
    step_ratio(super::camera::jump_between(&last, &this), super::camera::jump_between(&this, &next))
}

static FLAGS: OnceLock<u32> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// The parts a card test asks of `slide::record` on its own thread (`twin.rs`' `the_twin_matches_the_card`); None:
    /// the run's.
    pub(crate) static TEST_FLAGS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// The parts on for this run (read once; said once in the log and the black box when the switch is set).
pub(crate) fn flags() -> u32 {
    #[cfg(test)]
    if let Some(f) = TEST_FLAGS.with(std::cell::Cell::get) {
        return f;
    }
    *FLAGS.get_or_init(|| {
        let cfg = super::switches::config();
        let raw = std::env::var(STEADY).ok();
        let bits = with_edges(parse(raw.as_deref(), cfg.master), cfg.edges.any());
        if let Some(raw) = &raw {
            let amd = crate::amd_speed::amd();
            tracing::info!(amd, bits, value = %raw, "{STEADY}: Mud-Vision's switch (AMD cards only)");
            crate::blackbox::note_speed_switch(STEADY, amd && bits != 0);
        }
        bits
    })
}

/// The second flag word, STEADY2 (`common.hlsl`'s `MV_STEADY2_*`): every one of `MvConst.flags`' 32 bits is taken
/// (the lanes' 0-10, the waves' 11-12, STEADY's 13-31) and the root signature holds 62 constants + 2 tables = 64
/// words, so STEADY2 rides in `stencil_mask`'s high 24 bits (the stencil classes are 8 bits: `MV_STENCIL`). Mode 0
/// only; the gap slides take EDGEMOTION as `gapframe.rs`' ext.w bit 2048.
pub(crate) mod flag2 {
    /// `CMAC_AMD_MUDVISION_CUTS`: the slide's own cut verdict (`cuts.hlsl`, t18): slide 2 shows N on a cut.
    pub const CUTS: u32 = 1 << 8;
    /// `CMAC_AMD_MUDVISION_EDGEMOTION`: GDFG's FG3e edge motion (`edgemotion.hlsl`).
    pub const EDGEMOTION: u32 = 1 << 9;
    /// Set by `slide::record`, not a switch: N's own phase-82 depth (t5) is bound for the cut pass, which then judges
    /// N's depth like with like (both copied before the glass and the water); without it no point is judged by depth.
    pub const CUTS_OWN: u32 = 1 << 10;
    /// The stencil classes' bits of `stencil_mask`.
    pub const STENCIL: u32 = 0xFF;
}

/// STEADY2's switch bits for this run (pure): CUTS and EDGEMOTION as the switches say (already under the master and
/// AMD only, `switches::config_for`).
pub(crate) fn parse2(cuts: bool, edge_motion: bool) -> u32 {
    (if cuts { flag2::CUTS } else { 0 }) | (if edge_motion { flag2::EDGEMOTION } else { 0 })
}

/// STEADY2's switch bits for this run (`switches::config`).
pub(crate) fn flags2() -> u32 {
    let cfg = super::switches::config();
    parse2(cfg.cuts, cfg.edge_motion)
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
        assert_eq!(parse(Some("sharp"), true), flag::SHARP);
        assert_eq!(parse(Some("masks"), true), flag::MASKS);
        assert_eq!(parse(Some("reveal"), true), flag::REVEAL);
        assert_ne!(flag::ALL & flag::REVEAL, 0, "reveal on by default");
        assert_eq!(parse(Some("glass"), true), flag::GLASS);
        assert_ne!(flag::ALL & flag::GLASS, 0, "glass on by default");
        assert_eq!(parse(Some("halo"), true), flag::HALO);
        assert_ne!(flag::ALL & flag::HALO, 0, "halo on by default");
        assert_eq!(parse(Some("gaps"), true), flag::GAPS);
        assert_ne!(flag::ALL & flag::GAPS, 0, "gaps on by default");
        assert_eq!(parse(Some("behind"), true), flag::BEHIND);
        assert_ne!(flag::ALL & flag::BEHIND, 0, "behind on by default");
        assert_eq!(parse(Some("across"), true), flag::ACROSS);
        assert_eq!(parse(Some("surface"), true), flag::SURFACE);
        assert_ne!(flag::ALL & flag::SURFACE, 0, "surface on by default");
        assert_ne!(flag::ALL & flag::ACROSS, 0, "across on by default");
        assert_eq!(parse(Some("step"), true), flag::STEP);
        assert_ne!(flag::ALL & flag::STEP, 0, "step on by default");
        assert_eq!(parse(Some("stay"), true), flag::STAY);
        assert_ne!(flag::ALL & flag::STAY, 0, "stay on by default");
        assert_eq!(parse(Some("chase"), true), flag::CHASE);
        assert_ne!(flag::ALL & flag::CHASE, 0, "chase on by default");
        assert_eq!(parse(Some("needle"), true), flag::NEEDLE);
        assert_ne!(flag::ALL & flag::NEEDLE, 0, "needle on by default");
        for (w, b) in [("motion", flag::MOTION), ("ground", flag::GROUND), ("classmove", flag::CLASSMOVE)] {
            assert_eq!(parse(Some(w), true), b, "{w}");
            assert_ne!(flag::ALL & b, 0, "{w} on by default");
        }
        assert_eq!(parse(Some("path"), true), flag::PATH);
        assert_ne!(flag::ALL & flag::PATH, 0, "path on by default");
        assert_eq!(parse(Some("nextstash"), true), flag::NEXT);
        assert_eq!(flag::ALL & flag::NEXT, 0, "nextstash not on by default");
        assert_eq!(parse(Some("all+nextstash"), true), flag::ALL | flag::NEXT);
        assert_eq!(parse(Some("all+masks"), true), flag::ALL | flag::MASKS);
        assert_eq!(flag::ALL & flag::MASKS, 0, "masks not on by default");
        for off in ["false", "no", "FALSE", "No", " off ", "\"0\""] {
            assert_eq!(parse(Some(off), true), 0, "{off}");
        }
        assert_eq!(parse(Some("sideways"), true), flag::ALL);
    }

    #[test]
    fn sharp_only_with_an_edge_part_so_every_slide_agrees() {
        // (EDGES=off: the gap slides are GDFG's plain gap frame, never sharpened; mode 0 drops SHARP too.)
        assert_eq!(with_edges(flag::ALL, true), flag::ALL);
        assert_eq!(with_edges(flag::ALL, false), flag::ALL & !flag::SHARP);
        assert_eq!(with_edges(flag::SHARP, false), 0);
        assert_eq!(with_edges(flag::ALL | flag::MASKS, false), (flag::ALL | flag::MASKS) & !flag::SHARP);
        assert_eq!(with_edges(0, true), 0);
    }

    #[test]
    fn the_bits_match_the_shader() {
        let src = include_str!("steady.hlsl");
        assert!(src.contains("#define MV_FLAG_STEADY_DIL (1u << 20)"));
        assert!(src.contains("#define MV_FLAG_STEADY_STEP (1u << 19)"));
        assert_eq!(flag::STEP, 1 << 19);
        assert!(src.contains("#define MV_FLAG_STEADY_REACT (1u << 22)"));
        assert!(src.contains("#define MV_FLAG_STEADY_STILL (1u << 23)"));
        assert!(src.contains("#define MV_FLAG_STEADY_SHARP (1u << 24)"));
        assert!(src.contains("#define MV_FLAG_STEADY_MASKS (1u << 25)"));
        assert!(src.contains("#define MV_FLAG_STEADY_REVEAL (1u << 26)"));
        assert!(src.contains("#define MV_FLAG_STEADY_GLASS (1u << 27)"));
        assert_eq!(flag::GLASS, 1 << 27);
        assert!(src.contains("#define MV_FLAG_STEADY_HALO (1u << 28)"));
        assert!(src.contains("#define MV_FLAG_STEADY_GAPS (1u << 29)"));
        assert_eq!(flag::HALO, 1 << 28);
        assert_eq!(flag::GAPS, 1 << 29);
        assert_eq!(flag::OWN_DEPTH, flag::GLASS | flag::HALO | flag::GAPS | flag::SURFACE | flag::STAY | flag::NEEDLE);
        assert!(src.contains("#define MV_FLAG_STEADY_SURFACE (1u << 21)"));
        assert_eq!(flag::SURFACE, 1 << 21);
        // (Every steady bit its own, and none among the lanes' bits 0-10.)
        assert!(src.contains("#define MV_FLAG_STEADY_STAY (1u << 18)"));
        assert_eq!(flag::STAY, 1 << 18);
        assert!(src.contains("#define MV_FLAG_STEADY_CHASE (1u << 17)"));
        assert_eq!(flag::CHASE, 1 << 17);
        assert!(src.contains("#define MV_FLAG_STEADY_NEEDLE (1u << 16)") && src.contains("#define MV_STEADY_NEEDLE_GAP 2"));
        assert_eq!(flag::NEEDLE, 1 << 16);
        // (follow.hlsl comes before steady.hlsl: its CHASE and STEP bits are written out.)
        assert!(include_str!("follow.hlsl").contains("((1u << 17) | (1u << 19))") && flag::CHASE == 1 << 17 && flag::STEP == 1 << 19);
        assert!(src.contains("#define MV_FLAG_STEADY_MOTION (1u << 15)") && flag::MOTION == 1 << 15);
        assert!(src.contains("#define MV_FLAG_STEADY_GROUND (1u << 14)") && flag::GROUND == 1 << 14);
        assert!(src.contains("#define MV_FLAG_STEADY_CLASSMOVE (1u << 13)") && flag::CLASSMOVE == 1 << 13);
        assert!(src.contains("#define MV_STEADY_GROUND_SPEED 0.35") && src.contains("#define MV_STEADY_GROUND_COS 0.7") && src.contains("#define MV_STEADY_GROUND_REACH 2.0"));
        assert!(src.contains("#define MV_STEADY_MOTION_TEXELS 2.0") && src.contains("#define MV_STEADY_MOTION_SHARE 0.3"));
        // (The gap slides' GROUND: ext.w bit 1024, above the gap-ahead rules' 16-256 and BACK's 512.)
        assert_eq!(crate::gdfg::gapframe::EDGE_GROUND_BIT, 1024);
        assert!(src.contains("#define MV_FLAG_STEADY_PATH (1u << 11)") && flag::PATH == 1 << 11);
        assert!(src.contains("#define MV_STEADY_PATH_CURVE 3.0") && src.contains("#define MV_STEADY_PATH_MOST 8.0") && src.contains("#define MV_STEADY_PATH_RATIO 2.0"));
        assert!(src.contains("#define MV_STEADY_PATH_SURF 0.12") && src.contains("#define MV_STEADY_PATH_MIN 0.5"));
        assert!(src.contains("#define MV_FLAG_STEADY_NEXT (1u << 12)") && src.contains("#define MvNextStash MvMaskN") && include_str!("shadow.hlsl").contains("Texture2D<float4> MvMaskN : register(t15)"));
        assert_eq!(flag::NEXT, 1 << 12);
        let bits = [flag::PATH, flag::NEXT, flag::CLASSMOVE, flag::GROUND, flag::MOTION, flag::NEEDLE, flag::CHASE, flag::STAY, flag::STEP, flag::DIL, flag::SURFACE, flag::REACT, flag::STILL, flag::SHARP, flag::MASKS, flag::REVEAL, flag::GLASS, flag::HALO, flag::GAPS, flag::BEHIND, flag::ACROSS];
        assert_eq!(bits.iter().fold(0, |m, b| m | b).count_ones(), bits.len() as u32);
        assert!(bits.iter().all(|b| b & 0x7FF == 0));
        // (HALO's and GAPS' constants are the twin's.)
        assert!(src.contains("#define MV_STEADY_HALO_SHARE 0.15") && src.contains("#define MV_STEADY_GAPS_TEXELS 3") && src.contains("#define MV_STEADY_GAPS_MIN 0.5"));
        assert!(src.contains("#define MV_FLAG_STEADY_BEHIND (1u << 30)"));
        assert_eq!(flag::BEHIND, 1 << 30);
        assert!(src.contains("#define MV_STEADY_MOVER_NEARER 0.01") && src.contains("#define MV_STEADY_BEHIND_SHARE 0.25"));
        assert!(src.contains("#define MV_FLAG_STEADY_ACROSS (1u << 31)"));
        assert_eq!(flag::ACROSS, 1 << 31);
        // (GLASS's tolerance is slide.hlsl's covered test's.)
        assert!(src.contains("#define MV_STEADY_GLASS_TOL 0.1") && include_str!("slide.hlsl").contains("#define MV_DEPTH_TOL 0.1"));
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
        /// N's own phase-82 depth (GLASS's t5); None: not held, the stash's test.
        n_depth: Option<Img>,
    }

    impl Scene {
        fn slide(&self, a: f32, flags: u32) -> Img {
            let c = consts(a, flags);
            // (STEADY's NEXT: N+1's stash, GDFG's pass over N+1's motion and depth, as `inputs::record_copy` makes it.)
            let ns = twin::gdfg_stash(&self.motion, &self.depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
            let i = Inputs {
                n: &self.n,
                fin: &self.n,
                stash: Some(&self.stash),
                next_motion: Some(&self.motion),
                next_depth: Some(&self.depth),
                n_depth: self.n_depth.as_ref(),
                next_stash: Some(&ns),
                c,
                ..Default::default()
            };
            i.slide()
        }
        /// The scene with N's own depth given.
        fn with_own(mut self, d: Img) -> Scene {
            self.n_depth = Some(d);
            self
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
            n_depth: None,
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
            n_depth: None,
        }
    }

    fn differ(a: &Img, b: &Img, rows: std::ops::Range<u32>, tol: f32) -> usize {
        (6..W - 6).flat_map(|x| rows.clone().map(move |y| (x, y))).filter(|&(x, y)| (0..3).any(|c| (a.at(x, y)[c] - b.at(x, y)[c]).abs() > tol)).count()
    }

    #[test]
    fn water_moves_with_its_surface_not_pasted_from_around() {
        // (The reference sharpened as the slide is: SHARP is weighed in its own test.)
        let reference = water(true).slide(0.75, BASE | flag::SHARP);
        let w = water(false);
        let before = differ(&w.slide(0.75, BASE), &reference, 12..H, 0.02);
        let after = differ(&w.slide(0.75, BASE | flag::ALL), &reference, 12..H, 0.02);
        eprintln!("water: wrong pixels before {before}, after {after} of {}", (W - 12) * 12);
        assert!(before > 100, "the scene shows the smears: {before}");
        assert_eq!(after, 0);
        // (The land above is as it was.)
        assert_eq!(differ(&w.slide(0.75, BASE | flag::ALL), &reference, 0..12, 0.02), 0);
        assert!(before > 100);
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
        BoxScene { scene: Scene { n, stash, motion, depth, n_depth: None } }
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
            // (A box is no thin surface: DIL leaves its soft edges as they were (the review's tears on a textured
            // road ahead of fast movers), so no worse; the soft edges' loss is the research note's.)
            assert!(after <= before, "a {a}: {after} > {before}");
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
        let ns = twin::gdfg_stash(&motion, &depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
        let i = Inputs { n: &n, fin: &n, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), next_stash: Some(&ns), c, ..Default::default() };
        let pt = i.point([9, 16]);
        assert!(!pt.found);
        assert!((pt.rgb[0] - 0.1).abs() < 1e-5, "{:?}", pt.rgb);
        for x in 11..17 {
            assert!((i.point([x, 16]).rgb[0] - 1.0).abs() < 1e-5, "x {x}");
        }
    }

    // ---- SHARP: the slide's detail against the real frame's. A grain picture (noise blurred 1-2-1, as an upscaled
    // picture's fine detail) and plain noise, carried half a pixel (the softest case) by each slide path.

    const G: u32 = 64;

    fn grain(blur: bool) -> Img {
        let mut s = 0x9E37_79B9u32;
        let noise: Vec<f32> = (0..G * G)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s % 1000) as f32 / 1000.0
            })
            .collect();
        let at = |x: i32, y: i32| noise[(y.clamp(0, G as i32 - 1) as u32 * G + x.clamp(0, G as i32 - 1) as u32) as usize];
        Img::new(G, G, |x, y| {
            let v = if blur {
                let mut a = 0.0;
                for dy in -1..=1i32 {
                    for dx in -1..=1i32 {
                        a += [1.0, 2.0, 1.0][(dx + 1) as usize] * [1.0, 2.0, 1.0][(dy + 1) as usize] * at(x as i32 + dx, y as i32 + dy);
                    }
                }
                a / 16.0
            } else {
                at(x as i32, y as i32)
            };
            [v, v, v, 1.0]
        })
    }

    /// Mean |pixel - mean of its 4 neighbours| over the inside (8 pixels in from the sides).
    fn detail(img: &Img) -> f32 {
        let (mut d, mut k) = (0.0, 0);
        for y in 8..img.h - 8 {
            for x in 8..img.w - 8 {
                let v = img.at(x, y)[0];
                let m = (img.at(x - 1, y)[0] + img.at(x + 1, y)[0] + img.at(x, y - 1)[0] + img.at(x, y + 1)[0]) / 4.0;
                d += (v - m).abs();
                k += 1;
            }
        }
        d / k as f32
    }

    /// Mode 0: the whole view panned `px` pixels a frame (N+1's motion), the slide at a = 0.5.
    fn mode0(pic: &Img, px: f32, flags: u32) -> Img {
        let motion = Img::fill(G, G, [-px, 0.0, 0.0, 0.0]);
        let depth = Img::fill(G, G, [0.5, 0.0, 0.0, 0.0]);
        let stash = Img::fill(G, G, [px / G as f32, 0.0, 0.5, 0.0]);
        let c = Consts::plain([G, G], 0.5, 0, BASE | flags);
        let ns = twin::gdfg_stash(&motion, &depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
        Inputs { n: pic, fin: pic, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), next_stash: Some(&ns), c, ..Default::default() }.slide()
    }

    /// The gap slides (`edges::twin`, as `gapframe.rs`'s edge passes): N carried half a frame along a pan of `px`.
    fn gap(pic: &Img, px: f32, sharp: bool) -> f32 {
        use crate::gdfg::mudvision::edges::twin as et;
        let stash = et::Img::new(G as usize, G as usize, |_, _| [px / G as f32, 0.0, 0.5, 0.0]);
        let p = et::Img::new(G as usize, G as usize, |x, y| pic.at(x as u32, y as u32));
        let out = et::slide(&stash, &p, 0.5, et::Parts { sharp, ..et::ALL });
        detail(&Img::new(G, G, |x, y| out.load(x as i32, y as i32)))
    }

    #[test]
    fn the_slides_keep_the_real_frames_detail() {
        for blur in [true, false] {
            let pic = grain(blur);
            let real = detail(&pic);
            let before = detail(&mode0(&pic, 1.0, 0)) / real;
            let after = detail(&mode0(&pic, 1.0, flag::SHARP)) / real;
            let gap_before = gap(&pic, 1.0, false) / real;
            let gap_after = gap(&pic, 1.0, true) / real;
            eprintln!("detail of the real frame's ({}): mode 0 {before:.3} -> {after:.3}, gap {gap_before:.3} -> {gap_after:.3}", if blur { "grain" } else { "noise" });
            assert!(after > before + 0.03 && gap_after > gap_before + 0.03, "sharper");
            assert!(after <= 1.06 && gap_after <= 1.06, "never sharper than the real frame by more than 6 %");
            if blur {
                assert!(before < 0.95 && (after - 1.0).abs() < 0.05 && (gap_after - 1.0).abs() < 0.05);
            }
        }
    }

    #[test]
    fn a_whole_pixel_move_is_left_as_it_was() {
        // (Two pixels a frame at a = 0.5: one whole pixel; the sample is the texel, nothing to give back.)
        let pic = grain(true);
        assert_eq!(mode0(&pic, 2.0, 0), mode0(&pic, 2.0, flag::SHARP));
    }

    // ---- Textured scenes (review 2026-12-30 of the first STEADY commit): layers across the picture, each its own
    // depth, motion and texture, so a pixel taken from the wrong place shows. Columns only (every row the same).
    // N's stash the nearest of its 3 x 3, as GDFG's; N+1's raw. Motion in render texels a frame (2 picture pixels).

    struct Layer {
        near: f32,
        vel: f32,
        /// Its picture pixels at N (None: the whole width).
        span: Option<(f32, f32)>,
        tex: fn(f32) -> f32,
    }

    fn road(u: f32) -> f32 {
        0.3 + 0.15 * (u * 1.3).sin() + 0.1 * (u * 2.9 + 1.0).sin()
    }
    fn pole(u: f32) -> f32 {
        0.05 + 0.03 * (u * 2.1).sin()
    }
    fn car(_: f32) -> f32 {
        1.0
    }

    /// The nearest layer over picture x at time t (frames after N), and its colour.
    fn top(layers: &[Layer], x: f32, t: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (k, l) in layers.iter().enumerate() {
            let u = x - 2.0 * l.vel * t;
            if l.span.is_none_or(|(a, b)| u >= a && u < b) && best.is_none_or(|(j, _)| l.near > layers[j].near) {
                best = Some((k, (l.tex)(u)));
            }
        }
        best
    }

    fn layered(layers: &[Layer]) -> Scene {
        let c = |x: u32| x as f32 + 0.5;
        let n = Img::new(W, H, |x, _| {
            let v = top(layers, c(x), 0.0).map_or(0.0, |t| t.1);
            [v, v, v, 1.0]
        });
        let raw = |tx: i32, t: f32| top(layers, (tx.clamp(0, RW as i32 - 1) * 2 + 1) as f32, t).map(|(k, _)| k).unwrap_or(0);
        let stash = Img::new(RW, RH, |tx, _| {
            let mut k = raw(tx as i32, 0.0);
            for d in [-1, 1] {
                let j = raw(tx as i32 + d, 0.0);
                if layers[j].near > layers[k].near {
                    k = j;
                }
            }
            [layers[k].vel / RW as f32, 0.0, layers[k].near, 0.0]
        });
        let motion = Img::new(RW, RH, |tx, _| [-layers[raw(tx as i32, 1.0)].vel, 0.0, 0.0, 0.0]);
        let depth = Img::new(RW, RH, |tx, _| [layers[raw(tx as i32, 1.0)].near, 0.0, 0.0, 0.0]);
        Scene { n, stash, motion, depth, n_depth: None }
    }

    /// Wrong pixels (|slide - truth| > 0.06) in picture columns `cols`, counting only those whose truth N shows
    /// (not revealed at a): (wrong, counted).
    fn wrong_seen(layers: &[Layer], s: &Img, a: f32, cols: std::ops::Range<u32>) -> (usize, usize) {
        let (mut bad, mut k) = (0, 0);
        for x in cols {
            let xc = x as f32 + 0.5;
            let Some((j, v)) = top(layers, xc, a) else { continue };
            if top(layers, xc - 2.0 * layers[j].vel * a, 0.0).map(|t| t.0) != Some(j) {
                continue;
            }
            k += 1;
            if (s.at(x, 12)[0] - v).abs() > 0.06 {
                bad += 1;
            }
        }
        (bad, k)
    }

    const NO_DIL: u32 = flag::ALL & !flag::DIL;

    /// (Review 1) A still pole beside where a car was: the car (mid depth) drives off left, 4 texels a frame, out of
    /// picture x 16-24 next to the pole (24-28). Between them at a = 0.5 the road shows again; N there had the car.
    /// With N+1's nearest of 3 x 3 for the covered test, the pole (nearer than the car) made that landing "not
    /// covered" and N's car was taken: a band of the departed car along the pole.
    #[test]
    fn a_car_that_left_a_still_pole_leaves_no_band_beside_it() {
        let layers = [
            Layer { near: 0.1, vel: 0.0, span: None, tex: road },
            Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
            Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
        ];
        let s = layered(&layers);
        for a in [0.5f32, 0.75] {
            let band = |img: &Img| (20..24).filter(|&x| img.at(x, 12)[0] > 0.8).count();
            let all = s.slide(a, BASE | flag::ALL);
            let (before, after) = (band(&s.slide(a, BASE)), band(&all));
            eprintln!("left pole a {a}: car pixels in the band before {before}, after {after} of 4");
            assert_eq!(after, 0, "a {a}");
            assert!(after <= before);
            // (The pole itself where it is.)
            assert!((24..28).all(|x| all.at(x, 12)[0] < 0.1), "a {a}");
        }
    }

    /// (Review 3) A thick pole (8 pixels) passing a textured wall under parallax: a camera strafe, the pole 3 texels a
    /// frame, the wall 1. DIL dragged the wall's texel beside each of the pole's edges with the pole.
    #[test]
    fn under_parallax_the_wall_beside_a_thick_pole_moves_as_the_wall() {
        let layers = [Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((16.0, 24.0)), tex: pole }];
        let s = layered(&layers);
        for a in [0.25f32, 0.5, 0.75] {
            let all = s.slide(a, BASE | flag::ALL);
            let nodil = s.slide(a, BASE | NO_DIL);
            let (w_all, k) = wrong_seen(&layers, &all, a, 6..W - 6);
            let (w_no, _) = wrong_seen(&layers, &nodil, a, 6..W - 6);
            eprintln!("parallax a {a}: wrong {w_all} with every part, {w_no} without DIL, of {k}");
            assert!(w_all <= w_no, "a {a}");
            assert_eq!(differ(&all, &nodil, 0..H, 1e-6), 0, "a {a}: DIL leaves a thick pole's edges");
        }
    }

    /// (Review 2 of 2026-12-30) A 1-texel pole (a near power-line pole, 2 picture pixels) passing a textured far wall
    /// under parallax: a camera strafe, the pole 3 texels a frame, the wall 1. The wall beside a thin pole must move
    /// as the wall, not land on the pole and be carried at its motion (a halo that snaps back on the real frames);
    /// the pole itself stays whole.
    #[test]
    fn under_parallax_the_wall_beside_a_thin_pole_moves_as_the_wall() {
        for span in [(16.0, 18.0), (17.0, 19.0)] {
            let layers = [Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some(span), tex: pole }];
            let s = layered(&layers);
            for a in [0.25f32, 0.5, 0.75] {
                let all = s.slide(a, BASE | flag::ALL);
                let nodil = s.slide(a, BASE | NO_DIL);
                // (The wall's pixels only, the pole's are weighed below; and of those, the ones whose point at N+1 along the
                // pole's motion is in no render texel of the pole: inside one, N+1 cannot tell the pole from the wall
                // beside it at its grid's size, and the pole is taken, as on a real frame's upscale.)
                let on_pole = |x: u32| top(&layers, x as f32 + 0.5, a).is_some_and(|t| t.0 == 1);
                let in_pole_texel = |x: u32| {
                    let t = ((x as f32 + 0.5 + 6.0 * (1.0 - a)) / 2.0).floor() as u32;
                    t < RW && s.depth.at(t, RH / 2)[0] > 0.3
                };
                let wall = |img: &Img| {
                    let (mut bad, mut k) = (0, 0);
                    for x in 6..W - 6 {
                        if on_pole(x) || in_pole_texel(x) {
                            continue;
                        }
                        let (w, n) = wrong_seen(&layers, img, a, x..x + 1);
                        bad += w;
                        k += n;
                    }
                    (bad, k)
                };
                let ((w_all, k), (w_no, _)) = (wall(&all), wall(&nodil));
                eprintln!("thin pole {span:?} a {a}: wall wrong {w_all} with every part, {w_no} without DIL, of {k}");
                assert!(w_all <= w_no, "{span:?} a {a}: the wall beside the pole carried at its motion ({w_all} > {w_no})");
                // (The pole as whole as without DIL: no pixel of it lost to the wall by the fix. Its pixels whose N
                // point is half a pixel inside it: one on its very edge samples the wall beside it too.)
                let deep = |x: u32| on_pole(x) && { let u = x as f32 + 0.5 - 6.0 * a; u >= span.0 + 0.5 && u <= span.1 - 0.5 };
                let lost = |img: &Img| (6..W - 6).filter(|&x| deep(x) && img.at(x, 12)[0] > 0.2).count();
                let (l_all, l_no, l_base) = (lost(&all), lost(&nodil), lost(&s.slide(a, BASE)));
                eprintln!("thin pole {span:?} a {a}: pole pixels lost {l_all} with every part, {l_no} without DIL, {l_base} with none");
                assert!(l_all <= l_no.min(l_base), "{span:?} a {a}: pole pixels lost ({l_all})");
            }
        }
    }

    /// (Review 2, finding 6) A wire on the grid's first or last row or column is thin: past the grid counts as
    /// farther (clamped, the wire was its own neighbour and never thin there).
    #[test]
    fn a_wire_on_the_grids_side_is_thin() {
        let n = Img::fill(W, H, [0.5, 0.5, 0.5, 1.0]);
        let still = Img::fill(RW, RH, [0.0; 4]);
        let thin = |depth: &Img, t: [i32; 2]| {
            let i = Inputs { n: &n, fin: &n, next_motion: Some(&still), next_depth: Some(depth), c: consts(0.5, BASE | flag::ALL), ..Default::default() };
            i.steady_thin(t, i.steady_dil([(t[0] as f32 + 0.5) / RW as f32, (t[1] as f32 + 0.5) / RH as f32]).0)
        };
        for row in [0u32, 5, RH - 1] {
            let d = Img::new(RW, RH, |_, y| [if y == row { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
            assert!(thin(&d, [10, row as i32]), "a level wire on row {row}");
        }
        for col in [0u32, 9, RW - 1] {
            let d = Img::new(RW, RH, |x, _| [if x == col { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
            assert!(thin(&d, [col as i32, 6]), "an upright wire in column {col}");
        }
        // (A thick surface on the side is still no wire.)
        let d = Img::new(RW, RH, |_, y| [if y <= 3 { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
        assert!(!thin(&d, [10, 0]));
    }

    /// (Review 5) A fast car (12 pixels, 4 texels a frame) on a textured road: the road just ahead of it is the road,
    /// not the car's motion's tear.
    #[test]
    fn the_road_ahead_of_a_fast_car_is_not_torn() {
        let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.5, vel: 4.0, span: Some((8.0, 20.0)), tex: car }];
        let s = layered(&layers);
        for a in [0.25f32, 0.5, 0.75] {
            let all = s.slide(a, BASE | flag::ALL);
            let nodil = s.slide(a, BASE | NO_DIL);
            let lead = (20.0 + 8.0 * a).ceil() as u32;
            let (w_all, k) = wrong_seen(&layers, &all, a, lead..lead + 10);
            let (w_no, _) = wrong_seen(&layers, &nodil, a, lead..lead + 10);
            eprintln!("road ahead a {a}: wrong {w_all} with every part, {w_no} without DIL, of {k}");
            assert!(w_all <= w_no, "a {a}");
            assert_eq!(differ(&all, &nodil, 0..H, 1e-6), 0, "a {a}: DIL leaves a thick car's edges");
        }
    }

    // ---- MASKS: the game's reactive and transparency masks in N's stash (level 0-7 in .w, as GDFG's stash writes
    // it: class * 8 + level).

    /// The water scene with the masks: the water (render rows 6-11) fully reactive (level 7), the bank none.
    fn water_masked() -> Scene {
        let mut s = water(false);
        s.stash = Img::new(RW, RH, |x, y| {
            let mut v = s.stash.at(x, y);
            v[3] = if y >= 6 { 7.0 } else { 0.0 };
            v
        });
        s
    }

    #[test]
    fn what_the_masks_call_water_is_never_revealed() {
        let reference = water(true).slide(0.75, BASE);
        let w = water_masked();
        let before = differ(&w.slide(0.75, BASE), &reference, 12..H, 0.02);
        // (MASKS with REACT, STILL off: the masks do it by themselves. Without REACT mode 0 pulls a level-7 point
        // fully to N's unmoved one, which the gap slides never do.)
        let after = differ(&w.slide(0.75, BASE | flag::MASKS | flag::REACT), &reference, 12..H, 0.02);
        eprintln!("masked water: wrong pixels before {before}, after {after} of {}", (W - 12) * 12);
        assert!(before > 100, "{before}");
        assert_eq!(after, 0);
        // (Level 1, what the stash holds with no masks: nothing changes.)
        let plain = water(false);
        let one = Scene { stash: Img::new(RW, RH, |x, y| { let mut v = plain.stash.at(x, y); v[3] = 1.0; v }), ..water(false) };
        assert_eq!(one.slide(0.75, BASE | flag::MASKS), one.slide(0.75, BASE));
    }

    /// An unmasked mover still reveals the floor with the masks part on (the departed car of review 1, with the
    /// road's level 0).
    #[test]
    fn with_the_masks_an_unmasked_mover_still_reveals() {
        let layers = [
            Layer { near: 0.1, vel: 0.0, span: None, tex: road },
            Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
            Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
        ];
        let s = layered(&layers);
        let all = s.slide(0.5, BASE | flag::ALL | flag::MASKS);
        assert_eq!((20..24).filter(|&x| all.at(x, 12)[0] > 0.8).count(), 0);
    }

    // ---- REVEAL (fix plan slide 2, 2026-12-30, C1).

    /// A car (class 1) driving off left 4 texels a frame over its own road, well nearer than the road (3x: its roof
    /// edge). Behind it at a the road shows again; N had the car there. (The 5 % case, a car's rear just nearer than
    /// its road, is the covered test's own and deferred.)
    #[test]
    fn a_car_leaves_no_copy_of_its_rear_behind_it() {
        let car_near = 0.3f32;
        let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: car_near, vel: -4.0, span: Some((16.0, 24.0)), tex: car }];
        let mut s = layered(&layers);
        s.stash = Img::new(RW, RH, |x, y| {
            let mut v = s.stash.at(x, y);
            if v[2] == car_near {
                v[3] = 8.0;
            }
            v
        });
        for a in [0.5f32, 0.75] {
            // (The revealed band [24 - 8a, 24).)
            let from = (24.0 - 8.0 * a).ceil() as u32;
            let ghost = |img: &Img| (from..24).filter(|&x| img.at(x, 12)[0] > 0.8).count();
            let all = s.slide(a, BASE | flag::ALL);
            let (before, after) = (ghost(&s.slide(a, BASE | (flag::ALL & !flag::REVEAL))), ghost(&all));
            eprintln!("classed car a {a}: car pixels behind the car before {before}, after {after} of {}", 24 - from);
            assert_eq!(after, 0, "a {a}");
            assert_eq!(before, (24 - from) as usize, "a {a}: without REVEAL the copy, as before");
            // (The car itself still where it is.)
            assert!(((16.0 - 8.0 * a) as u32 + 1..from - 1).all(|x| all.at(x, 12)[0] > 0.95), "a {a}");
        }
    }

    // ---- GLASS (fix plan slide 2, 2026-12-30, C5): N's own phase-82 depth (copied before the glass, as N+1's) for
    // the covered test, where it is held.

    /// N's own raw nearness of a layered scene at N (t = 0): no 3 x 3, as N+1's copy.
    fn own_of(layers: &[Layer]) -> Img {
        Img::new(RW, RH, |tx, _| {
            let k = top(layers, (tx * 2 + 1) as f32, 0.0).map(|(k, _)| k).unwrap_or(0);
            [layers[k].near, 0.0, 0.0, 0.0]
        })
    }

    const BODY: [f32; 3] = [1.0, 0.1, 0.1];
    const WINDOW: [f32; 3] = [0.1, 0.3, 0.8];

    /// A red car (class 1) driving right 4 texels a frame over a textured road: its body picture x [8, 32) at N, a
    /// side window [16, 24) in it. N's stash (after the glass) has the glass at the body's nearness (0.5); N+1's copy
    /// and N's own (phase 82, before the glass) have what is behind it, 20 % farther (0.5 / 1.2).
    fn glass_car() -> Scene {
        let behind = 0.5 / 1.2;
        let road_px = |x: f32| road(x);
        let on_car = |x: f32, t: f32| (8.0 + 8.0 * t..32.0 + 8.0 * t).contains(&x);
        let on_win = |x: f32, t: f32| (16.0 + 8.0 * t..24.0 + 8.0 * t).contains(&x);
        let n = Img::new(W, H, |x, _| {
            let c = x as f32 + 0.5;
            let v = if on_win(c, 0.0) { WINDOW } else if on_car(c, 0.0) { BODY } else { [road_px(c); 3] };
            [v[0], v[1], v[2], 1.0]
        });
        let raw = |tx: u32, t: f32, glass: bool| {
            let c = (tx * 2 + 1) as f32;
            if on_win(c, t) && !glass { behind } else if on_car(c, t) { 0.5 } else { 0.1 }
        };
        // (The stash: the nearest of 1 x 3 after the glass, with the car's motion and class on the car.)
        let stash = Img::new(RW, RH, |tx, _| {
            let near = (tx.saturating_sub(1)..=(tx + 1).min(RW - 1)).map(|t| raw(t, 0.0, true)).fold(0.0f32, f32::max);
            if near >= 0.5 { [4.0 / RW as f32, 0.0, near, 8.0] } else { [0.0, 0.0, near, 0.0] }
        });
        let motion = Img::new(RW, RH, |tx, _| if on_car((tx * 2 + 1) as f32, 1.0) { [-4.0, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(RW, RH, |tx, _| [raw(tx, 1.0, false), 0.0, 0.0, 0.0]);
        let own = Img::new(RW, RH, |tx, _| [raw(tx, 0.0, false), 0.0, 0.0, 0.0]);
        Scene { n, stash, motion, depth, n_depth: Some(own) }
    }

    /// Window pixels at a (half a pixel or more inside it) that are not the window's colour: (wrong, counted).
    fn window_wrong(s: &Img, a: f32) -> (usize, usize) {
        let (from, to) = (16.0 + 8.0 * a, 24.0 + 8.0 * a);
        let cols: Vec<u32> = (0..W).filter(|&x| x as f32 >= from && (x + 1) as f32 <= to).collect();
        let bad = cols.iter().filter(|&&x| (0..3).any(|c| (s.at(x, 12)[c] - WINDOW[c]).abs() > 0.06)).count();
        (bad, cols.len())
    }

    #[test]
    fn a_moving_cars_window_stays_its_window() {
        let s = glass_car();
        let old = Scene { n_depth: None, ..glass_car() };
        for a in [0.25f32, 0.5, 0.75] {
            // (Without every part that reads N's own depth: HALO, a looser GLASS, keeps the window too.)
            let reveal_on = flag::ALL & !flag::OWN_DEPTH;
            let reveal_off = reveal_on & !flag::REVEAL;
            let (on, k) = window_wrong(&s.slide(a, BASE | reveal_on), a);
            let (off, _) = window_wrong(&s.slide(a, BASE | reveal_off), a);
            let all = s.slide(a, BASE | flag::ALL);
            let (after, _) = window_wrong(&all, a);
            // (GLASS without N's depth held: the stash's test, as before.)
            let (unheld, _) = window_wrong(&old.slide(a, BASE | flag::ALL), a);
            eprintln!("glass a {a}: window wrong without GLASS {on} (REVEAL on), {off} (REVEAL off); with it {after}, not held {unheld}; of {k}");
            // (Without REVEAL and GLASS the scene shows the holes. With REVEAL on, its same-mover check (6af37fe5, the
            // review of C1) already keeps this classed car's window, as N's stash there moved with the car: GLASS is
            // then what keeps an unclassed window, or one whose stash point is another motion's.)
            assert!(off >= 1, "a {a}: the scene shows the holes ({on}, {off})");
            assert!(on <= off, "a {a}: REVEAL made the window worse ({on} > {off})");
            assert_eq!(after, 0, "a {a}");
            assert_eq!(unheld, on, "a {a}: not held is the stash's test");
            // (The body around it as it is, and the road the car left behind it is the road.)
            let body = |x: u32| (x as f32 >= 8.0 + 8.0 * a + 1.0 && (x + 1) as f32 <= 16.0 + 8.0 * a - 1.0) || (x as f32 >= 24.0 + 8.0 * a + 1.0 && (x + 1) as f32 <= 32.0 + 8.0 * a - 1.0);
            assert!((0..W).filter(|&x| body(x)).all(|x| (0..3).all(|c| (all.at(x, 12)[c] - BODY[c]).abs() < 0.06)), "a {a}: the body");
            // (Outside the window GLASS changes nothing here: the road behind is the reveal search's, as before.)
            let without = s.slide(a, BASE | reveal_on);
            assert!((0..W).filter(|&x| !((16.0 + 8.0 * a) as u32..(24.0 + 8.0 * a).ceil() as u32).contains(&x)).all(|x| all.at(x, 12) == without.at(x, 12)), "a {a}: only the window changes");
        }
    }

    // GLASS against every scene above, with N's own depth as a phase-82 copy has it (raw, no 3 x 3): no worse than
    // the stash's test on any of them.

    #[test]
    fn with_ns_own_depth_a_thin_wire_stays_whole() {
        for pan in [0.0, 1.0] {
            // (N's own copy has the wire in the other half of the columns, the same half, or every column.)
            for phase in [0u32, 1, 2] {
                let own = Img::new(RW, RH, |x, y| [if y == 5 && (phase == 2 || x % 2 == phase) { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
                let s = wire(pan).with_own(own);
                let a = s.slide(0.75, BASE | flag::ALL);
                let lost = wire_lost(&a);
                let dark = (4..W - 4).flat_map(|x| (0..H).map(move |y| (x, y))).filter(|&(x, y)| y != 11 && a.at(x, y)[0] < 0.85).count();
                eprintln!("wire pan {pan} own phase {phase}: lost {lost}, dark {dark}");
                assert_eq!(lost, 0, "pan {pan} phase {phase}");
                assert_eq!(dark, 0, "pan {pan} phase {phase}");
            }
        }
    }

    #[test]
    fn with_ns_own_depth_water_moves_with_its_surface() {
        let reference = water(true).slide(0.75, BASE | flag::SHARP);
        // (N's own copy, before the water: the bottom, as N+1's.)
        let own = water(false).depth.clone();
        let w = water(false).with_own(own);
        assert_eq!(differ(&w.slide(0.75, BASE | flag::ALL), &reference, 0..H, 0.02), 0);
        // (And GLASS alone, without STILL, already: N's own depth says nothing was covered.)
        let alone = differ(&w.slide(0.75, BASE | flag::SHARP | flag::GLASS), &reference, 12..H, 0.02);
        eprintln!("water, GLASS alone: wrong {alone}");
        assert_eq!(alone, 0);
    }

    #[test]
    fn with_ns_own_depth_a_fast_box_leaves_no_ghost() {
        let b = fast_box();
        let own = Img::new(RW, RH, |x, y| [if (6..12).contains(&x) && (2..10).contains(&y) { 0.5 } else { 0.01 }, 0.0, 0.0, 0.0]);
        let s = Scene { n_depth: Some(own), ..fast_box().scene };
        for a in [0.5, 0.75] {
            let ideal = box_ideal(a);
            let old = differ(&b.scene.slide(a, BASE | flag::ALL), &ideal, 6..18, 0.1);
            let all = s.slide(a, BASE | flag::ALL);
            let new = differ(&all, &ideal, 6..18, 0.1);
            let ghost = (6..18).flat_map(|y| (8..12).map(move |x| (x, y))).filter(|&(x, y)| all.at(x, y)[0] > 0.2).count();
            eprintln!("fast box a {a}: wrong with the stash's test {old}, with N's own depth {new}; ghost {ghost}");
            assert!(new <= old, "a {a}: {new} > {old}");
            assert_eq!(ghost, 0, "a {a}");
        }
    }

    #[test]
    fn with_ns_own_depth_the_layered_scenes_hold() {
        // (The departed car beside a still pole, the thick and thin poles under parallax, the road ahead of a fast
        // car, the classed car's rear: wrong pixels with N's own depth no more than with the stash's test.)
        let scenes: Vec<(&str, Vec<Layer>, bool)> = vec![
            ("left pole", vec![Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car }, Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole }], false),
            ("thick pole", vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((16.0, 24.0)), tex: pole }], false),
            ("thin pole 16", vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((16.0, 18.0)), tex: pole }], false),
            ("thin pole 17", vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((17.0, 19.0)), tex: pole }], false),
            ("fast car", vec![Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.5, vel: 4.0, span: Some((8.0, 20.0)), tex: car }], false),
            ("classed rear", vec![Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car }], true),
        ];
        for (name, layers, classed) in &scenes {
            let mut old = layered(layers);
            if *classed {
                old.stash = Img::new(RW, RH, |x, y| {
                    let mut v = old.stash.at(x, y);
                    if v[2] == 0.3 {
                        v[3] = 8.0;
                    }
                    v
                });
            }
            let new = Scene { n: old.n.clone(), stash: old.stash.clone(), motion: old.motion.clone(), depth: old.depth.clone(), n_depth: Some(own_of(layers)) };
            for a in [0.25f32, 0.5, 0.75] {
                let (o, k) = wrong_seen(layers, &old.slide(a, BASE | flag::ALL), a, 6..W - 6);
                let all = new.slide(a, BASE | flag::ALL);
                let (n, _) = wrong_seen(layers, &all, a, 6..W - 6);
                // (And the revealed pixels: every pixel against the truth at a.)
                let truth = |x: u32| top(layers, x as f32 + 0.5, a).map_or(0.0, |t| t.1);
                let off = |img: &Img| (6..W - 6).filter(|&x| (img.at(x, 12)[0] - truth(x)).abs() > 0.06).count();
                let (ro, rn) = (off(&old.slide(a, BASE | flag::ALL)), off(&all));
                eprintln!("{name} a {a}: seen wrong {o} -> {n} of {k}; all wrong {ro} -> {rn}");
                assert!(n <= o, "{name} a {a}: seen {n} > {o}");
                assert!(rn <= ro, "{name} a {a}: all {rn} > {ro}");
            }
        }
    }

    /// (Review of C1) The classed car driving off left is also pulling away: N+1's nearness on it 0.26 against N's
    /// 0.3 (13 % farther, past the covered test's 10 %). Its own pixels are that car, receded, not something it
    /// covered: never the road pasted into its rim; its trailing band still the road.
    #[test]
    fn a_receding_classed_car_keeps_its_own_pixels() {
        let (car_near, car_next) = (0.3f32, 0.26f32);
        let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: car_near, vel: -4.0, span: Some((16.0, 24.0)), tex: car }];
        let mut s = layered(&layers);
        s.stash = Img::new(RW, RH, |x, y| {
            let mut v = s.stash.at(x, y);
            if v[2] == car_near {
                v[3] = 8.0;
            }
            v
        });
        s.depth = Img::new(RW, RH, |x, y| {
            let mut v = s.depth.at(x, y);
            if v[0] == car_near {
                v[0] = car_next;
            }
            v
        });
        for a in [0.5f32, 0.75] {
            let (left, from) = ((16.0 - 8.0 * a) as u32 + 1, (24.0 - 8.0 * a).ceil() as u32);
            let lost = |img: &Img| (left..from - 1).filter(|&x| img.at(x, 12)[0] < 0.95).count();
            let all = s.slide(a, BASE | flag::ALL);
            let off = s.slide(a, BASE | (flag::ALL & !flag::REVEAL));
            eprintln!("receding car a {a}: car pixels lost {} with every part, {} without REVEAL, of {}", lost(&all), lost(&off), from - 1 - left);
            assert_eq!(lost(&all), 0, "a {a}: road pasted into the receding car");
            assert_eq!((from..24).filter(|&x| all.at(x, 12)[0] > 0.8).count(), 0, "a {a}: a copy of its rear");
        }
    }

    // ---- HALO and GAPS (the foliage regression of slide 2, 2026-12-30): leaves against the sky and over a road. On a
    // wider picture, 128 x 24 (render 64 x 12, 2x), N's own phase-82 depth held.

    const TW: u32 = 128;
    const TRW: u32 = 64;

    /// A scene on the wider picture.
    struct Wide(Scene);
    impl Wide {
        fn slide(&self, a: f32, flags: u32) -> Img {
            let s = &self.0;
            let mut c = Consts::plain([TW, H], a, 0, flags);
            c.render_size = [TRW as f32, RH as f32];
            c.motion_scale = [1.0 / TRW as f32, 1.0 / RH as f32];
            let ns = twin::gdfg_stash(&s.motion, &s.depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
            let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), next_stash: Some(&ns), n_depth: s.n_depth.as_ref(), c, ..Default::default() };
            i.slide()
        }
        /// The scene with N's own depth not held (as slide.rs drops the bits then).
        fn unheld(self) -> Wide {
            Wide(Scene { n_depth: None, ..self.0 })
        }
    }

    const PAN_N: f32 = 10.0;
    const PAN_N1: f32 = 11.5;
    fn sky(u: f32, y: f32) -> f32 {
        0.55 + 0.25 * (0.9 * y + 0.3 * u).sin()
    }

    /// A camera pan of a classed treetop against a textured sky: the canopy render rows 6-11, its ragged top row 5 in
    /// every other world column (so N+1, 11.5 texels on, has it in the other half of its columns: N+1 misses every
    /// other top texel N has). The pan speeds up: 10 texels N-1 to N (the stash's motion), 11.5 N to N+1 (N+1's), so
    /// STILL (a classed canopy), GLASS and REVEAL's same mover (1.5 texels apart) do not hold. N's stash the nearest of
    /// its 3 x 3 (the canopy, class 1, a row above the canopy's top: the halo); N+1's and N's own depth raw.
    fn treetop() -> Wide {
        // (Canopy at render texel (tx, ty), t frames after N: the world under it moved PAN_N1 t texels.)
        let canopy = |tx: i32, ty: i32, t: f32| ty >= 6 || (ty == 5 && ((tx as f32 + 0.5 - PAN_N1 * t).floor() as i32).rem_euclid(2) == 0);
        let near = |tx: i32, ty: i32, t: f32| if canopy(tx, ty, t) { 0.3 } else { 0.01 };
        let n = Img::new(TW, H, |x, y| {
            if canopy(x as i32 / 2, y as i32 / 2, 0.0) {
                [0.1, 0.3, 0.1, 1.0]
            } else {
                let v = sky(x as f32 + 0.5, y as f32 + 0.5);
                [v, v, v, 1.0]
            }
        });
        let stash = Img::new(TRW, RH, |tx, ty| {
            let mut best = 0.0f32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    best = best.max(near((tx as i32 + dx).clamp(0, TRW as i32 - 1), (ty as i32 + dy).clamp(0, RH as i32 - 1), 0.0));
                }
            }
            [PAN_N / TRW as f32, 0.0, best, if best >= 0.3 { 8.0 } else { 0.0 }]
        });
        let motion = Img::fill(TRW, RH, [-PAN_N1, 0.0, 0.0, 0.0]);
        let depth = Img::new(TRW, RH, |tx, ty| [near(tx as i32, ty as i32, 1.0), 0.0, 0.0, 0.0]);
        let own = Img::new(TRW, RH, |tx, ty| [near(tx as i32, ty as i32, 0.0), 0.0, 0.0, 0.0]);
        Wide(Scene { n, stash, motion, depth, n_depth: Some(own) })
    }

    /// Sky pixels above the canopy (picture rows 0-9, render rows 0-4) at a that are not the sky moved there: (bad,
    /// counted). Only where the sky's point was in N's picture and is in N+1's (6 pixels in).
    fn sky_wrong(s: &Img, a: f32) -> (usize, usize) {
        let (mut bad, mut k) = (0, 0);
        for y in 0..10 {
            for x in 6..TW - 6 {
                let u = x as f32 + 0.5 - 2.0 * PAN_N1 * a;
                if u < 6.0 || x as f32 + 0.5 + 2.0 * PAN_N1 * (1.0 - a) > (TW - 6) as f32 {
                    continue;
                }
                k += 1;
                if (s.at(x, y)[0] - sky(u, y as f32 + 0.5)).abs() > 0.06 {
                    bad += 1;
                }
            }
        }
        (bad, k)
    }

    #[test]
    fn a_treetop_against_the_sky_has_no_halo_in_slide_2() {
        let t = treetop();
        let unheld = treetop().unheld();
        for a in [0.25f32, 0.5, 0.75] {
            // (CHASE takes some of the halo away by itself where N's own depth is held: the before is without it.)
            let (before, k) = sky_wrong(&t.slide(a, BASE | (flag::ALL & !flag::HALO & !flag::CHASE)), a);
            let all = t.slide(a, BASE | flag::ALL);
            let (after, _) = sky_wrong(&all, a);
            let (alone, _) = sky_wrong(&t.slide(a, BASE | flag::HALO), a);
            // (CHASE reads N's own depth too: the not-held compare is made without it on both sides.)
            let (none, _) = sky_wrong(&unheld.slide(a, BASE | (flag::ALL & !flag::CHASE)), a);
            eprintln!("treetop a {a}: held without HALO, with CHASE {}", sky_wrong(&t.slide(a, BASE | (flag::ALL & !flag::HALO)), a).0);
            eprintln!("treetop a {a}: sky wrong without HALO {before}, with it {after} (HALO alone {alone}), not held {none}; of {k}");
            assert!(before >= 10, "a {a}: the scene shows the halo ({before})");
            assert_eq!(after, 0, "a {a}");
            assert_eq!(alone, 0, "a {a}");
            assert_eq!(none, before, "a {a}: not held, HALO does nothing");
            // (The canopy below its ragged top is the canopy.)
            assert!((6..TW - 6).flat_map(|x| (14..H).map(move |y| (x, y))).all(|(x, y)| all.at(x, y)[0] < 0.15), "a {a}: the canopy");
        }
    }

    /// Render columns of the leaf grid that are gaps: L L G L L L G G over and over (gaps of 1 and 2 texels).
    fn leaf_gap(tx: i32) -> bool {
        matches!(tx.rem_euclid(8), 2 | 6 | 7)
    }
    /// The road's texture at world picture x (gentle: a texel's shift changes it under 0.02).
    fn tarmac(u: f32) -> f32 {
        0.3 + 0.08 * (0.12 * u).sin()
    }
    const ROAD_VEL: f32 = 3.0;

    /// A still leaf grid (nearness 0.6, colour 0.9) over a textured road (0.2) moving right 3 texels a frame (6
    /// pixels). N's stash the nearest of its 1 x 3 (its leaves close every gap); N+1's and N's own depth raw.
    fn leaves() -> Wide {
        let n = Img::new(TW, H, |x, _| {
            let v = if leaf_gap(x as i32 / 2) { tarmac(x as f32 + 0.5) } else { 0.9 };
            [v, v, v, 1.0]
        });
        let raw = |tx: i32| if leaf_gap(tx) { 0.2 } else { 0.6 };
        let stash = Img::new(TRW, RH, |tx, _| {
            let near = (tx as i32 - 1..=tx as i32 + 1).map(|q| raw(q.clamp(0, TRW as i32 - 1))).fold(0.0f32, f32::max);
            if near >= 0.6 { [0.0, 0.0, near, 0.0] } else { [ROAD_VEL / TRW as f32, 0.0, near, 0.0] }
        });
        let motion = Img::new(TRW, RH, |tx, _| if leaf_gap(tx as i32) { [-ROAD_VEL, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(TRW, RH, |tx, _| [raw(tx as i32), 0.0, 0.0, 0.0]);
        Wide(Scene { n, stash, motion, depth: depth.clone(), n_depth: Some(depth) })
    }

    /// Gap pixels on row 12 at a that are not the moved road within 0.1, of those whose road point N+1 shows (in a
    /// gap 6 (1 - a) pixels on; elsewhere no N+1 surface lands there): (bad, counted).
    fn gap_wrong(s: &Img, a: f32) -> (usize, usize) {
        let (mut bad, mut k) = (0, 0);
        for x in 6..TW - 6 {
            let at_n1 = x as f32 + 0.5 + 2.0 * ROAD_VEL * (1.0 - a);
            if !leaf_gap(x as i32 / 2) || at_n1 >= TW as f32 || !leaf_gap((at_n1 / 2.0).floor() as i32) {
                continue;
            }
            k += 1;
            if (s.at(x, 12)[0] - tarmac(x as f32 + 0.5 - 2.0 * ROAD_VEL * a)).abs() > 0.1 {
                bad += 1;
            }
        }
        (bad, k)
    }

    #[test]
    fn leaf_gaps_over_a_moving_road_take_the_road_beside_them() {
        let s = leaves();
        let unheld = leaves().unheld();
        for a in [0.25f32, 0.5, 0.75] {
            // (CHASE takes the road along its motion line by itself where N's own depth is held: the before is
            // without it.)
            let (before, k) = gap_wrong(&s.slide(a, BASE | (flag::ALL & !flag::GAPS & !flag::CHASE)), a);
            let all = s.slide(a, BASE | flag::ALL);
            let (after, _) = gap_wrong(&all, a);
            // (CHASE reads N's own depth too: the not-held compare is made without it on both sides.)
            let (none, _) = gap_wrong(&unheld.slide(a, BASE | (flag::ALL & !flag::CHASE)), a);
            eprintln!("leaf gaps a {a}: held without GAPS, with CHASE {}", gap_wrong(&s.slide(a, BASE | (flag::ALL & !flag::GAPS)), a).0);
            eprintln!("leaf gaps a {a}: road wrong without GAPS {before}, with it {after}, not held {none}; of {k}");
            assert!(k >= 6, "a {a}: {k}");
            assert!(after <= 2, "a {a}: {after}");
            // (At a = 0.25 the road moved under a texel since N: its point mostly still in the same gap of N.)
            if a >= 0.5 {
                assert!(before >= after + 4, "a {a}: the scene shows the pasted leaves ({before} of {k})");
            }
            assert_eq!(none, before, "a {a}: not held, GAPS does nothing");
            // (The leaves stay leaves: no road pasted onto a leaf pixel whose neighbours are leaf too.)
            let leaf = |x: u32| (x - 1..=x + 1).all(|p| !leaf_gap(p as i32 / 2));
            assert!((6..TW - 6).filter(|&x| leaf(x)).all(|x| all.at(x, 12)[0] > 0.8), "a {a}: the leaves");
        }
    }

    /// (Review 2 of C1) The classed car starts off: still from N-1 to N (its stash motion 0, as the road's), 4 texels
    /// left from N to N+1. The road it uncovers is the road, not N's car left where it was: the stash motion is
    /// another frame's, so it matching the road's says nothing about this one.
    #[test]
    fn a_classed_car_starting_off_leaves_no_copy_of_its_rear() {
        let car_near = 0.3f32;
        let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: car_near, vel: -4.0, span: Some((16.0, 24.0)), tex: car }];
        let mut s = layered(&layers);
        s.stash = Img::new(RW, RH, |x, y| {
            let mut v = s.stash.at(x, y);
            if v[2] == car_near {
                v[0] = 0.0;
                v[3] = 8.0;
            }
            v
        });
        for a in [0.5f32, 0.75] {
            let from = (24.0 - 8.0 * a).ceil() as u32;
            let all = s.slide(a, BASE | flag::ALL);
            let ghost = (from..24).filter(|&x| all.at(x, 12)[0] > 0.8).count();
            eprintln!("starting car a {a}: car pixels behind the car {ghost} of {}", 24 - from);
            assert_eq!(ghost, 0, "a {a}");
            assert!(((16.0 - 8.0 * a) as u32 + 1..from - 1).all(|x| all.at(x, 12)[0] > 0.95), "a {a}");
        }
    }

    // ---- BEHIND (wheels and low bodywork of fast cars, slides 1-2): another mover only slightly nearer than the
    // landed surface.

    /// A fast car's low band (its tyres, 12 pixels) only 2 % nearer than the road under it, driving left 6 texels a
    /// frame. The road it uncovers at a lands, N there had the tyre: within the covered test's 10 % it read as seen
    /// and took N's tyre (the smear behind the wheels). With BEHIND: covered, the road. Classed and not.
    #[test]
    fn a_fast_cars_low_tyre_band_leaves_no_smear_on_the_road() {
        let tyre = 0.102f32;
        let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: tyre, vel: -6.0, span: Some((20.0, 32.0)), tex: car }];
        for classed in [false, true] {
            let mut s = layered(&layers);
            if classed {
                s.stash = Img::new(RW, RH, |x, y| {
                    let mut v = s.stash.at(x, y);
                    if v[2] == tyre {
                        v[3] = 8.0;
                    }
                    v
                });
            }
            for a in [0.5f32, 0.75] {
                // (The uncovered band [32 - 12a, 32) and the tyre itself [20 - 12a, 32 - 12a).)
                let from = (32.0 - 12.0 * a).ceil() as u32;
                let smear = |img: &Img| (from..32).filter(|&x| img.at(x, 12)[0] > 0.8).count();
                let all = s.slide(a, BASE | flag::ALL);
                let (before, after) = (smear(&s.slide(a, BASE | (flag::ALL & !flag::BEHIND))), smear(&all));
                eprintln!("tyre band classed {classed} a {a}: tyre pixels on the road before {before}, after {after} of {}", 32 - from);
                assert!(before >= (32 - from) as usize - 1, "classed {classed} a {a}: the smear without BEHIND ({before})");
                assert_eq!(after, 0, "classed {classed} a {a}");
                // (The tyre itself still where it is.)
                assert!(((20.0 - 12.0 * a) as u32 + 1..from - 1).all(|x| all.at(x, 12)[0] > 0.95), "classed {classed} a {a}");
            }
        }
    }

    /// BEHIND's guard: the same 2 %-nearer band moving with the road (a flat road's markings, a surface's own shadow,
    /// parked): never covered, byte for byte as without it; and the BEHIND bit with every other part off is mode 0
    /// as before on every scene where nothing is another mover.
    #[test]
    fn a_slightly_nearer_surface_moving_with_the_road_is_never_covered() {
        for vel in [0.0f32, 3.0] {
            let layers = [Layer { near: 0.1, vel, span: None, tex: road }, Layer { near: 0.102, vel, span: Some((20.0, 32.0)), tex: car }];
            let s = layered(&layers);
            for a in [0.25f32, 0.5, 0.75] {
                assert_eq!(s.slide(a, BASE | flag::ALL), s.slide(a, BASE | (flag::ALL & !flag::BEHIND)), "vel {vel} a {a}");
            }
        }
        let w = water(false);
        assert_eq!(w.slide(0.75, BASE | flag::ALL), w.slide(0.75, BASE | (flag::ALL & !flag::BEHIND)));
    }

    // ---- ACROSS: a near drop wire, diagonal and under a render texel wide, over a textured road under parallax (a
    // camera strafe: the wire `vw` texels a frame, the road 1). N's picture has the wire's soft footprint (the
    // coverage of each picture pixel, as an upscaler's accumulation of every jitter); N+1's raw depth holds the wire
    // only in the texels whose centre it covers (jitter dashes); N's stash the nearest of 3 x 3.

    const WIRE_W: f32 = 1.2;

    #[derive(Clone, Copy)]
    struct Drop {
        /// Texels a frame (the road: 1).
        vw: f32,
        /// Picture rows down per picture pixel across.
        slope: f32,
        /// The wire's row at picture x 0, at N.
        y0: f32,
    }

    impl Drop {
        /// The wire's distance (picture pixels, across it) from point (x, y) at time t.
        fn dist(&self, x: f32, y: f32, t: f32) -> f32 {
            let u = x - 2.0 * self.vw * t;
            (y - (self.y0 + self.slope * u)).abs() / (1.0 + self.slope * self.slope).sqrt()
        }
        /// The picture at time t: the wire's coverage of each pixel (4 x 4 samples) over the road.
        fn picture(&self, t: f32) -> Img {
            Img::new(W, H, |x, y| {
                let mut cov = 0.0;
                for j in 0..4 {
                    for i in 0..4 {
                        let (sx, sy) = (x as f32 + (i as f32 + 0.5) / 4.0, y as f32 + (j as f32 + 0.5) / 4.0);
                        if self.dist(sx, sy, t) < WIRE_W / 2.0 {
                            cov += 1.0 / 16.0;
                        }
                    }
                }
                let u = x as f32 + 0.5 - 2.0 * t;
                let v = (1.0 - cov) * (0.6 + 0.15 * (u * 0.9).sin() + 0.1 * (u * 0.4 + y as f32 * 0.7 + 1.0).sin());
                [v, v, v, 1.0]
            })
        }
        fn scene(&self) -> Scene {
            let on = |tx: i32, ty: i32, t: f32| {
                let (tx, ty) = (tx.clamp(0, RW as i32 - 1), ty.clamp(0, RH as i32 - 1));
                self.dist((tx * 2 + 1) as f32, (ty * 2 + 1) as f32, t) < WIRE_W / 2.0
            };
            let vw = self.vw;
            let stash = Img::new(RW, RH, |tx, ty| {
                let near = (-1..=1).any(|dy| (-1..=1).any(|dx| on(tx as i32 + dx, ty as i32 + dy, 0.0)));
                if near { [vw / RW as f32, 0.0, 0.5, 0.0] } else { [1.0 / RW as f32, 0.0, 0.1, 0.0] }
            });
            let motion = Img::new(RW, RH, |tx, ty| [if on(tx as i32, ty as i32, 1.0) { -vw } else { -1.0 }, 0.0, 0.0, 0.0]);
            let depth = Img::new(RW, RH, |tx, ty| [if on(tx as i32, ty as i32, 1.0) { 0.5 } else { 0.1 }, 0.0, 0.0, 0.0]);
            Scene { n: self.picture(0.0), stash, motion, depth, n_depth: None }
        }
        /// (gaps, lost, core): the wire's core pixels (centre on the wire at a) the slide shows as the road, and the
        /// runs of columns holding them along the wire; columns 6..42.
        fn gaps(&self, s: &Img, truth: &Img, a: f32) -> (usize, usize, usize) {
            let (mut gaps, mut lost, mut core, mut was) = (0, 0, 0, false);
            for x in 6..W - 6 {
                let mut hole = false;
                for y in 0..H {
                    if self.dist(x as f32 + 0.5, y as f32 + 0.5, a) < WIRE_W / 2.0 {
                        core += 1;
                        if s.at(x, y)[0] > truth.at(x, y)[0] + 0.2 {
                            lost += 1;
                            hole = true;
                        }
                    }
                }
                gaps += usize::from(hole && !was);
                was = hole;
            }
            (gaps, lost, core)
        }
        /// The road's pixels from `from` to `to` picture pixels past the wire's edge (at a, and at N along the road's
        /// motion) that the slide got wrong.
        fn road_wrong(&self, s: &Img, truth: &Img, a: f32, from: f32, to: f32) -> usize {
            (6..W - 6)
                .flat_map(|x| (2..H - 2).map(move |y| (x, y)))
                .filter(|&(x, y)| {
                    let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                    let d = self.dist(xc, yc, a).min(self.dist(xc - 2.0 * a, yc, 0.0)) - WIRE_W / 2.0;
                    d > from && d <= to
                })
                .filter(|&(x, y)| (s.at(x, y)[0] - truth.at(x, y)[0]).abs() > 0.06)
                .count()
        }
    }

    /// (Fix plan slide 2: near drop wires beaded and dashed on slide 2.) A diagonal wire under a render texel wide
    /// over a road under parallax, at slopes 0.3, 0.5 and 1.5, four phases on the grid and three slide times. With
    /// ACROSS the wire's soft footprint lands on the wire: the shallow (0.5) wire whole wherever it was dashed at phase
    /// 4 and 5 (`whole`), far fewer gaps over every scene, none more anywhere, and the road past 2 pixels of the wire's
    /// edge as it was (the half texel taken is next to the wire). The remaining gaps are points between two diagonal
    /// stair steps N+1 holds the wire in, more than half a texel from both (a gap check for the diagonal partner).
    #[test]
    fn a_diagonal_drop_wire_under_parallax_stays_whole() {
        let no_across = flag::ALL & !flag::ACROSS;
        let (mut gb_all, mut ga_all, mut nb_all, mut na_all, mut fb_all, mut fa_all, mut whole_before) = (0, 0, 0, 0, 0, 0, 0);
        for vw in [3.0f32, 2.0] {
            for slope in [0.5f32, 0.3, 1.5] {
                for y0 in [4.0f32, 4.5, 5.0, 5.5] {
                    let w = Drop { vw, slope, y0: if slope > 1.0 { y0 - 20.0 } else { y0 } };
                    let s = w.scene();
                    for a in [0.25f32, 0.5, 0.75] {
                        let truth = w.picture(a);
                        let before = s.slide(a, BASE | no_across);
                        let after = s.slide(a, BASE | flag::ALL);
                        let ((gb, lb, core), (ga, la, _)) = (w.gaps(&before, &truth, a), w.gaps(&after, &truth, a));
                        let (nb, na) = (w.road_wrong(&before, &truth, a, 0.0, 2.0), w.road_wrong(&after, &truth, a, 0.0, 2.0));
                        let (fb, fa) = (w.road_wrong(&before, &truth, a, 2.0, 99.0), w.road_wrong(&after, &truth, a, 2.0, 99.0));
                        eprintln!("drop wire vw {vw} slope {slope} y0 {y0} a {a}: gaps {gb} -> {ga}, core lost {lb} -> {la} of {core}; road wrong within 2 px {nb} -> {na}, past {fb} -> {fa}");
                        assert!(ga <= gb && la <= lb, "{vw} {slope} {y0} a {a}: more of the wire lost ({ga} > {gb} or {la} > {lb})");
                        if slope == 0.5 && (y0 == 4.0 || y0 == 5.0) {
                            whole_before += gb;
                            assert_eq!(ga, 0, "{vw} {slope} {y0} a {a}: the wire in dashes");
                        }
                        gb_all += gb;
                        ga_all += ga;
                        nb_all += nb;
                        na_all += na;
                        fb_all += fb;
                        fa_all += fa;
                    }
                }
            }
        }
        eprintln!(
            "drop wire totals: gaps {gb_all} -> {ga_all} (whole scenes {whole_before} -> 0); road wrong within 2 px {nb_all} -> {na_all}, past {fb_all} -> {fa_all}"
        );
        assert!(whole_before >= 10, "the scenes show the dashes: {whole_before}");
        assert!(ga_all * 3 <= gb_all, "gaps {gb_all} -> {ga_all}");
        assert!(na_all <= nb_all, "the road beside the wire: {nb_all} -> {na_all}");
        assert!(fa_all * 100 <= fb_all * 101, "the road past the wire: {fb_all} -> {fa_all}");
    }

    // ---- The car-rear ghost (2026-12-30 flight, a far car driving away): its rear only ~5 % nearer than the road
    // along the ray, inside the covered test's 10 %, so the road it uncovers read as seen and took N's car there.

    /// A far car driving away up the road, its rear 5 % nearer than the road under it (nearness 0.105 against 0.1),
    /// moving (-10, -10) 4K pixels a frame over a road the camera moves (+5, +3.5) (the flight's numbers; render
    /// texels at 2x: (-5, -5) and (+2.5, +1.75)). On a 96 x 64 picture (render 48 x 32), N's stash the nearest of
    /// its 3 x 3 in both axes. The road the car uncovers by a lands; N there had the car's rear, nearer by less
    /// than 10 %: without BEHIND it read as seen and the slide kept a copy of the rear on the road. With BEHIND
    /// (another mover, 5 % nearer): covered, the road. Classed and not.
    #[test]
    fn a_far_car_driving_away_leaves_no_copy_of_its_rear() {
        const PW: u32 = 96;
        const PH: u32 = 64;
        const QW: u32 = 48;
        const QH: u32 = 32;
        let (rn, cn) = (0.1f32, 0.105f32);
        // (Texels a frame: the car, the road.)
        let (cv, rv) = ([-5.0f32, -5.0], [2.5f32, 1.75]);
        // (The car's rear at N, picture pixels: x, y ranges.)
        let rear = ([48.0f32, 64.0], [32.0f32, 48.0]);
        let in_car = |x: f32, y: f32, t: f32| {
            let (u, v) = (x - 2.0 * cv[0] * t, y - 2.0 * cv[1] * t);
            u >= rear.0[0] && u < rear.0[1] && v >= rear.1[0] && v < rear.1[1]
        };
        let road2 = |x: f32, y: f32, t: f32| {
            let (u, v) = (x - 2.0 * rv[0] * t, y - 2.0 * rv[1] * t);
            0.3 + 0.15 * (u * 1.3).sin() + 0.1 * (v * 0.9 + u * 0.4 + 1.0).sin()
        };
        let truth = |x: f32, y: f32, t: f32| if in_car(x, y, t) { 1.0 } else { road2(x, y, t) };
        let raw = |tx: i32, ty: i32, t: f32| {
            let (tx, ty) = (tx.clamp(0, QW as i32 - 1), ty.clamp(0, QH as i32 - 1));
            in_car((tx * 2 + 1) as f32, (ty * 2 + 1) as f32, t)
        };
        let n = Img::new(PW, PH, |x, y| {
            let v = truth(x as f32 + 0.5, y as f32 + 0.5, 0.0);
            [v, v, v, 1.0]
        });
        let motion = Img::new(QW, QH, |tx, ty| {
            let v = if raw(tx as i32, ty as i32, 1.0) { cv } else { rv };
            [-v[0], -v[1], 0.0, 0.0]
        });
        let depth = Img::new(QW, QH, |tx, ty| [if raw(tx as i32, ty as i32, 1.0) { cn } else { rn }, 0.0, 0.0, 0.0]);
        for classed in [false, true] {
            let stash = Img::new(QW, QH, |tx, ty| {
                let near = (-1..=1).any(|dy| (-1..=1).any(|dx| raw(tx as i32 + dx, ty as i32 + dy, 0.0)));
                if near {
                    [cv[0] / QW as f32, cv[1] / QH as f32, cn, if classed { 8.0 } else { 0.0 }]
                } else {
                    [rv[0] / QW as f32, rv[1] / QH as f32, rn, 0.0]
                }
            });
            let slide = |a: f32, flags: u32| {
                let mut c = Consts::plain([PW, PH], a, 0, flags);
                c.render_size = [QW as f32, QH as f32];
                c.motion_scale = [1.0 / QW as f32, 1.0 / QH as f32];
                let ns = twin::gdfg_stash(&motion, &depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
                let i = Inputs { n: &n, fin: &n, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), next_stash: Some(&ns), c, ..Default::default() };
                i.slide()
            };
            // (With N's own depth held (N's raw depth), as on the card: SURFACE's search keeps the road it finds.)
            let own = Img::new(QW, QH, |tx, ty| [if raw(tx as i32, ty as i32, 0.0) { cn } else { rn }, 0.0, 0.0, 0.0]);
            let held = |a: f32, flags: u32| {
                let mut c = Consts::plain([PW, PH], a, 0, flags);
                c.render_size = [QW as f32, QH as f32];
                c.motion_scale = [1.0 / QW as f32, 1.0 / QH as f32];
                let ns = twin::gdfg_stash(&motion, &depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
                let i = Inputs { n: &n, fin: &n, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), next_stash: Some(&ns), n_depth: Some(&own), c, ..Default::default() };
                i.slide()
            };
            for a in [0.5f32, 0.75] {
                // (The road the car uncovered by a: road at a, its point at N (along the road's motion) the car's,
                // 2 pixels in from the picture's edge; and the car's own pixels at a, 3 in from its edge.)
                let pts = |f: &dyn Fn(f32, f32) -> bool| {
                    (2..PH - 2).flat_map(|y| (2..PW - 2).map(move |x| (x, y))).filter(|&(x, y)| f(x as f32 + 0.5, y as f32 + 0.5)).collect::<Vec<_>>()
                };
                let uncovered = pts(&|x, y| !in_car(x, y, a) && in_car(x - 2.0 * rv[0] * a, y - 2.0 * rv[1] * a, 0.0));
                let core = pts(&|x, y| (-3..=3).all(|d| in_car(x + d as f32, y, a) && in_car(x, y + d as f32, a)));
                let ghost = |img: &Img| uncovered.iter().filter(|&&(x, y)| img.at(x, y)[0] > 0.8).count();
                let all = slide(a, BASE | flag::ALL);
                let (before, after) = (ghost(&slide(a, BASE | (flag::ALL & !flag::BEHIND))), ghost(&all));
                let kept = core.iter().filter(|&&(x, y)| all.at(x, y)[0] > 0.95).count();
                eprintln!(
                    "far car classed {classed} a {a}: rear copied on the road without BEHIND {before}, with it {after} of {}; car kept {kept} of {}",
                    uncovered.len(),
                    core.len()
                );
                assert!(uncovered.len() >= 40, "a {a}: the scene uncovers road ({})", uncovered.len());
                assert!(before * 2 >= uncovered.len(), "classed {classed} a {a}: the ghost without BEHIND ({before} of {})", uncovered.len());
                assert_eq!(after, 0, "classed {classed} a {a}: a copy of the rear with BEHIND");
                assert_eq!(kept, core.len(), "classed {classed} a {a}: the car itself");
                let h = held(a, BASE | flag::ALL);
                assert_eq!(ghost(&h), 0, "classed {classed} a {a}: a copy of the rear, own depth held");
                assert_eq!(core.iter().filter(|&&(x, y)| h.at(x, y)[0] > 0.95).count(), core.len(), "classed {classed} a {a}: own depth held");
            }
        }
    }

    // ---- STEP (the hitch quads of the 2026-12-30 flight, 120513 00599/00603/00607): the title's step N-1 -> N near
    // nothing and N -> N+1 doubled, or the reverse. The stash motion (N-1 to N) and N+1's (N+1 to N) are over different
    // frames and disagreed on every surface: BEHIND called a receding car's own pixels another mover, and the reveal
    // search pasted the road into it in bands.

    #[test]
    fn step_ratio_is_the_camera_step_over_the_last() {
        // (A hitch scales the distance and the turn alike.)
        let r = step_ratio((0.1, 0.05), (1.0, 0.5)).expect("uneven");
        assert!((r - 10.0).abs() < 1e-3, "{r}");
        let r = step_ratio((1.0, 0.5), (0.1, 0.05)).expect("uneven");
        assert!((r - 0.1).abs() < 1e-4, "{r}");
        // (Even within 20 %, a still camera, a step from nothing (held), not finite: none or held.)
        assert_eq!(step_ratio((1.0, 0.5), (1.1, 0.55)), None);
        assert_eq!(step_ratio((0.0, 0.0), (0.001, 0.0)), None);
        assert_eq!(step_ratio((0.0, 0.0), (1.0, 0.0)), Some(STEP_MOST));
        assert_eq!(step_ratio((f32::NAN, 0.0), (1.0, 0.0)), None);
        // (Turning alone.)
        let r = step_ratio((0.0, 1.0), (0.0, 2.0)).expect("uneven");
        assert!((r - 2.0).abs() < 1e-4, "{r}");
    }

    /// A receding car (nearness 0.105 at N, 0.103 at N+1: 2 % farther, inside the covered test's 10 %) on a road the
    /// camera moves, at an uneven pace: the normal step is the car (-1, -1) and the road (+2, +1.5) render texels a
    /// frame; N's stash holds `k0` of it (N-1 -> N) and N+1's motion `k1` of it (N -> N+1). On a 96 x 64 picture
    /// (render 48 x 32), N's stash the nearest of its 3 x 3. Every core pixel of the car at a must stay the car, and the
    /// road it uncovers the road. With STEP (the ratio k1 / k0 sent): the stash motion compared like with like.
    #[test]
    fn a_receding_car_at_an_uneven_pace_is_not_shredded() {
        const PW: u32 = 96;
        const PH: u32 = 64;
        const QW: u32 = 48;
        const QH: u32 = 32;
        let (rn, cn0, cn1) = (0.1f32, 0.105f32, 0.103f32);
        let (cv, rv) = ([-1.0f32, -1.0], [2.0f32, 1.5]);
        let rear = ([40.0f32, 64.0], [24.0f32, 40.0]);
        let no_step = flag::ALL & !flag::STEP;
        let mut totals = [0usize; 3];
        for (k0, k1) in [(0.2f32, 2.0f32), (2.0, 0.2), (1.0, 1.0)] {
            // (Positions at t frames after N along N -> N+1's step.)
            let in_car = |x: f32, y: f32, t: f32| {
                let (u, v) = (x - 2.0 * k1 * cv[0] * t, y - 2.0 * k1 * cv[1] * t);
                u >= rear.0[0] && u < rear.0[1] && v >= rear.1[0] && v < rear.1[1]
            };
            let road2 = |x: f32, y: f32, t: f32| {
                let (u, v) = (x - 2.0 * k1 * rv[0] * t, y - 2.0 * k1 * rv[1] * t);
                0.3 + 0.15 * (u * 1.3).sin() + 0.1 * (v * 0.9 + u * 0.4 + 1.0).sin()
            };
            let truth = |x: f32, y: f32, t: f32| if in_car(x, y, t) { 1.0 } else { road2(x, y, t) };
            let raw = |tx: i32, ty: i32, t: f32| {
                let (tx, ty) = (tx.clamp(0, QW as i32 - 1), ty.clamp(0, QH as i32 - 1));
                in_car((tx * 2 + 1) as f32, (ty * 2 + 1) as f32, t)
            };
            let n = Img::new(PW, PH, |x, y| {
                let v = truth(x as f32 + 0.5, y as f32 + 0.5, 0.0);
                [v, v, v, 1.0]
            });
            let motion = Img::new(QW, QH, |tx, ty| {
                let v = if raw(tx as i32, ty as i32, 1.0) { cv } else { rv };
                [-k1 * v[0], -k1 * v[1], 0.0, 0.0]
            });
            let depth = Img::new(QW, QH, |tx, ty| [if raw(tx as i32, ty as i32, 1.0) { cn1 } else { rn }, 0.0, 0.0, 0.0]);
            for classed in [false, true] {
                let stash = Img::new(QW, QH, |tx, ty| {
                    let near = (-1..=1).any(|dy| (-1..=1).any(|dx| raw(tx as i32 + dx, ty as i32 + dy, 0.0)));
                    if near {
                        [k0 * cv[0] / QW as f32, k0 * cv[1] / QH as f32, cn0, if classed { 8.0 } else { 0.0 }]
                    } else {
                        [k0 * rv[0] / QW as f32, k0 * rv[1] / QH as f32, rn, 0.0]
                    }
                });
                let slide = |a: f32, flags: u32, ratio: f32| {
                    let mut c = Consts::plain([PW, PH], a, 0, flags);
                    c.render_size = [QW as f32, QH as f32];
                    c.motion_scale = [1.0 / QW as f32, 1.0 / QH as f32];
                    c.cam_override[0][0] = ratio;
                    let ns = twin::gdfg_stash(&motion, &depth, c.motion_scale, c.flags & twin::flag::INVERTED != 0, false);
                    let i = Inputs { n: &n, fin: &n, stash: Some(&stash), next_motion: Some(&motion), next_depth: Some(&depth), next_stash: Some(&ns), c, ..Default::default() };
                    i.slide()
                };
                let pts = |f: &dyn Fn(f32, f32) -> bool| {
                    (2..PH - 2).flat_map(|y| (2..PW - 2).map(move |x| (x, y))).filter(|&(x, y)| f(x as f32 + 0.5, y as f32 + 0.5)).collect::<Vec<_>>()
                };
                for a in [0.25f32, 0.5, 0.75] {
                    let core = pts(&|x, y| (-3..=3).all(|d| in_car(x + d as f32, y, a) && in_car(x, y + d as f32, a)));
                    // (The road a pixel or more clear of the car at a whose point at N, along the road's motion, was the car.)
                    let clear = |x: f32, y: f32| (-1..=1).all(|d| !in_car(x + d as f32, y, a) && !in_car(x, y + d as f32, a));
                    let uncovered = pts(&|x, y| clear(x, y) && in_car(x - 2.0 * k1 * rv[0] * a, y - 2.0 * k1 * rv[1] * a, 0.0));
                    let lost = |img: &Img| core.iter().filter(|&&(x, y)| img.at(x, y)[0] < 0.95).count();
                    let ghost = |img: &Img| uncovered.iter().filter(|&&(x, y)| img.at(x, y)[0] > 0.8).count();
                    let before = slide(a, BASE | no_step, 1.0);
                    let after = slide(a, BASE | flag::ALL, k1 / k0);
                    let (lb, la, gb, ga) = (lost(&before), lost(&after), ghost(&before), ghost(&after));
                    eprintln!(
                        "uneven pace k0 {k0} k1 {k1} classed {classed} a {a}: car pixels lost {lb} -> {la} of {}; rear copied on the road {gb} -> {ga} of {}",
                        core.len(),
                        uncovered.len()
                    );
                    assert!(core.len() >= 100, "the scene has a car ({})", core.len());
                    assert_eq!(la, 0, "k0 {k0} k1 {k1} classed {classed} a {a}: road pasted into the car");
                    assert!(ga <= gb, "k0 {k0} k1 {k1} classed {classed} a {a}: a copy of the rear ({gb} -> {ga})");
                    if k0 == k1 {
                        // (An even pace: no ratio is sent (`step_ratio`), and a ratio of 1 changes nothing.)
                        assert_eq!(before, after, "classed {classed} a {a}: an even pace as before");
                        assert_eq!(lb, 0, "classed {classed} a {a}: the even pace was whole");
                    } else {
                        totals[0] += lb;
                        totals[1] += la;
                    }
                    totals[2] += core.len();
                }
            }
        }
        eprintln!("uneven pace totals: car pixels lost {} -> {} (core pixels over every case {})", totals[0], totals[1], totals[2]);
        // (The base shreds the car at the hitch quads: the test fails there.)
        assert!(totals[0] >= 200, "the base loses the car at an uneven pace ({})", totals[0]);
    }

    // ---- SURFACE (the leaf speckles of slide 2, 2026-12-30 new build): a classed covered landing that HALO, GLASS,
    // STILL, REVEAL's same mover and GAPS all let through goes to the reveal search, and in foliage that search lands
    // on another surface (the far hills past the bush's edge, the billboard behind a canopy): one bright pixel of it
    // in the leaves. With SURFACE the search's point is taken only at the landed surface's own depth (N's phase-82
    // depth within 10 %); else N's own point, as before REVEAL. On the wide picture (render 64 x 12, 2x).

    /// A surface at a picture point: (nearness, x velocity in render texels a frame, the stash's class word, colour).
    type Surf = (f32, f32, f32, f32);

    /// The wide scene of `at` (every surface over picture point (x, y) at time t): N's picture the nearest's colour,
    /// N's stash the nearest of its 3 x 3 (motion, nearness, class), N+1's and N's own depth raw, N+1's motion the
    /// nearest's; at N+1 the texels `punct` says take the second nearest (jitter punctures through the leaves).
    fn wide2(at: &dyn Fn(f32, f32, f32) -> Vec<Surf>, punct: &dyn Fn(i32, i32) -> bool) -> Wide {
        let pick = |x: f32, y: f32, t: f32, second: bool| -> Surf {
            let mut v = at(x, y, t);
            v.sort_by(|a, b| b.0.total_cmp(&a.0));
            if second && v.len() > 1 { v[1] } else { v[0] }
        };
        let raw = |tx: i32, ty: i32, t: f32, second: bool| {
            let (tx, ty) = (tx.clamp(0, TRW as i32 - 1), ty.clamp(0, RH as i32 - 1));
            pick((tx * 2 + 1) as f32, (ty * 2 + 1) as f32, t, second)
        };
        let n = Img::new(TW, H, |x, y| {
            let v = pick(x as f32 + 0.5, y as f32 + 0.5, 0.0, false).3;
            [v, v, v, 1.0]
        });
        let stash = Img::new(TRW, RH, |tx, ty| {
            let mut b = raw(tx as i32, ty as i32, 0.0, false);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let s = raw(tx as i32 + dx, ty as i32 + dy, 0.0, false);
                    if s.0 > b.0 {
                        b = s;
                    }
                }
            }
            [b.1 / TRW as f32, 0.0, b.0, b.2]
        });
        let next = |tx: u32, ty: u32| raw(tx as i32, ty as i32, 1.0, punct(tx as i32, ty as i32));
        let motion = Img::new(TRW, RH, |tx, ty| [-next(tx, ty).1, 0.0, 0.0, 0.0]);
        let depth = Img::new(TRW, RH, |tx, ty| [next(tx, ty).0, 0.0, 0.0, 0.0]);
        let own = Img::new(TRW, RH, |tx, ty| [raw(tx as i32, ty as i32, 0.0, false).0, 0.0, 0.0, 0.0]);
        Wide(Scene { n, stash, motion, depth, n_depth: Some(own) })
    }

    /// Bright pixels (over 0.7: the hills, the billboard) inside a box of the picture (x from..to at a, y rows).
    fn bright_in(s: &Img, xs: std::ops::Range<f32>, ys: std::ops::Range<u32>) -> usize {
        ys.flat_map(|y| (0..TW).map(move |x| (x, y))).filter(|&(x, _)| xs.contains(&(x as f32 + 0.5))).filter(|&(x, y)| s.at(x, y)[0] > 0.7).count()
    }

    /// A classed bush beside the road under a camera strafe (parallax): the bush (nearness 0.6) 3 texels a frame, the
    /// verge right behind it (0.3) 1, the far hills (0.02, bright) still. N has the bush whole; N+1's raw depth has
    /// single-texel jitter punctures in it onto the verge. A punctured landing is covered (N had the bush there), its
    /// N surface the bush within GAPS' 3 texels around: the reveal search, which lands on the hills past the bush's
    /// edge (the verge beside the bush is inside the stash's 3 x 3 of it). Without SURFACE: bright speckles in the bush.
    #[test]
    fn a_bush_beside_the_road_under_parallax_has_no_far_speckles() {
        let at = |x: f32, y: f32, t: f32| {
            let mut v = vec![(0.02f32, 0.0f32, 0.0f32, 0.85 + 0.05 * (0.3 * x).sin())];
            let u = x - 2.0 * t;
            if (40.0..104.0).contains(&u) {
                v.push((0.3, 1.0, 0.0, 0.4 + 0.05 * (0.7 * u + 0.3 * y).sin()));
            }
            let u = x - 6.0 * t;
            if (48.0..96.0).contains(&u) && (4.0..20.0).contains(&y) {
                v.push((0.6, 3.0, 8.0, 0.12 + 0.05 * (1.1 * u + 0.8 * y).sin()));
            }
            v
        };
        let punct = |tx: i32, ty: i32| (4..=7).contains(&ty) && (tx * 7 + ty * 3).rem_euclid(5) == 0;
        let s = wide2(&at, &punct);
        let mut before_all = 0;
        for a in [0.5f32, 0.75] {
            // (The bush's inside at a: 3 texels in from its sides, picture rows 6-13.)
            let (l, r) = (48.0 + 6.0 * a + 6.0, 96.0 + 6.0 * a - 6.0);
            // (NEEDLE lands the punctures on the bush too: off with it, the scene as SURFACE first met it.)
            let off = s.slide(a, BASE | (flag::ALL & !flag::SURFACE & !flag::NEEDLE));
            let before = bright_in(&off, l..r, 6..14);
            let all = s.slide(a, BASE | flag::ALL);
            let after = bright_in(&all, l..r, 6..14);
            before_all += before;
            assert_eq!(after, 0, "a {a}");
            // (Everywhere else, 6 pixels in from the picture's sides: no more pixels off the true picture at a.)
            let wrong = |img: &Img| {
                (0..H)
                    .flat_map(|y| (6..TW - 6).map(move |x| (x, y)))
                    .filter(|&(x, y)| !((6..14).contains(&y) && (l..r).contains(&(x as f32 + 0.5))))
                    .filter(|&(x, y)| {
                        let mut v = at(x as f32 + 0.5, y as f32 + 0.5, a);
                        v.sort_by(|p, q| q.0.total_cmp(&p.0));
                        (img.at(x, y)[0] - v[0].3).abs() > 0.06
                    })
                    .count()
            };
            let (wo, wa) = (wrong(&off), wrong(&all));
            eprintln!("bush a {a}: far speckles in the bush without SURFACE {before}, with it {after}; wrong elsewhere {wo} -> {wa}");
            assert!(wa <= wo, "a {a}: elsewhere {wo} -> {wa}");
        }
        assert!(before_all >= 4, "the scene shows the speckles ({before_all})");
    }

    /// A lit classed canopy against a bright billboard at night, the view still, the wind swaying the front leaves 1.5
    /// texels a frame over the still back leaves 2 % farther. A landing on a back leaf where N had a front leaf is
    /// BEHIND's other mover: covered, the reveal search, and the stash's 3 x 3 of the canopy is the swaying front leaf
    /// everywhere (skipped), so it lands on the billboard past the canopy's edge. Without SURFACE: white speckles in the
    /// canopy (the night contrast makes each one show).
    #[test]
    fn a_lit_canopy_against_a_bright_billboard_has_no_billboard_speckles() {
        let at = |x: f32, y: f32, t: f32| {
            let mut v = vec![(0.001f32, 0.0f32, 0.0f32, 0.02f32)];
            if (16.0..112.0).contains(&x) {
                v.push((0.2, 0.0, 0.0, 1.0));
            }
            if (32.0..96.0).contains(&x) && (4.0..20.0).contains(&y) {
                v.push((0.49, 0.0, 8.0, 0.3 + 0.03 * (0.9 * x + 0.4 * y).sin()));
                let u = x - 3.0 * t;
                if ((u / 2.0).floor() as i32 + (y / 2.0).floor() as i32 * 3).rem_euclid(4) < 2 {
                    v.push((0.5, 1.5, 8.0, 0.55));
                }
            }
            v
        };
        let s = wide2(&at, &|_, _| false);
        let mut before_all = 0;
        for a in [0.25f32, 0.5, 0.75] {
            let before = bright_in(&s.slide(a, BASE | (flag::ALL & !flag::SURFACE)), 38.0..90.0, 6..18);
            let all = s.slide(a, BASE | flag::ALL);
            let after = bright_in(&all, 38.0..90.0, 6..18);
            eprintln!("canopy a {a}: billboard speckles in the canopy without SURFACE {before}, with it {after}");
            before_all += before;
            assert_eq!(after, 0, "a {a}");
            // (The billboard around the canopy is the billboard.)
            assert!((16..30).chain(98..110).all(|x| (0..H).all(|y| all.at(x, y)[0] > 0.95)), "a {a}: the billboard");
        }
        assert!(before_all >= 4, "the scene shows the speckles ({before_all})");
    }

    /// SURFACE's guards: the scenes whose reveal search finds the landed surface (the car-rear, the starting and the
    /// receding car, the pole beside a car, the tyre band) with N's own depth held are as without it, byte for byte;
    /// and without N's own depth (slide.rs drops the bit then) SURFACE does nothing.
    #[test]
    fn surface_keeps_the_reveals_that_find_the_landed_surface() {
        let road_car = |near: f32, vel: f32, span: (f32, f32)| [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near, vel, span: Some(span), tex: car }];
        let scenes: Vec<Vec<Layer>> = vec![
            road_car(0.3, -4.0, (16.0, 24.0)).into(),
            road_car(0.102, -6.0, (20.0, 32.0)).into(),
            vec![
                Layer { near: 0.1, vel: 0.0, span: None, tex: road },
                Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
                Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
            ],
            vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((20.0, 26.0)), tex: pole }],
        ];
        for layers in &scenes {
            for classed in [false, true] {
                let mut s = layered(layers);
                if classed {
                    s.stash = Img::new(RW, RH, |x, y| {
                        let mut v = s.stash.at(x, y);
                        if v[2] > 0.1 {
                            v[3] = 8.0;
                        }
                        v
                    });
                }
                let own = Img::new(RW, RH, |tx, _| [top(layers, (tx * 2 + 1) as f32, 0.0).map_or(0.0, |(k, _)| layers[k].near), 0.0, 0.0, 0.0]);
                let held = s.with_own(own);
                for a in [0.25f32, 0.5, 0.75] {
                    assert_eq!(held.slide(a, BASE | flag::ALL), held.slide(a, BASE | (flag::ALL & !flag::SURFACE)), "classed {classed} a {a}");
                }
            }
        }
        // (Not held: nothing.)
        let t = treetop().unheld();
        assert_eq!(t.slide(0.75, BASE | flag::ALL), t.slide(0.75, BASE | (flag::ALL & !flag::SURFACE)));
    }

    // ---- STAY (the sky dots of slide 2 along treetops and car roofs, 12-30 round 3, even on a still quad): N's jitter
    // put an edge texel on the leaf (or the roof), N+1's on the sky behind. On the wide picture (render 64 x 12, 2x).

    /// A classed near thing (nearness `near`, dark 0.1) against a far bright sky (0.01, 0.8 to 0.9) moving right `vel`
    /// render texels a frame (the view's pan; 0: still), its top edge at picture row 11 or 9 by world texel column (a
    /// ragged treetop or a roof line), over world columns `span`. N samples each render texel at its lower right
    /// quarter, N+1 at its upper left (the jitter): every top texel N has on the thing N+1 has on the sky. N's stash the
    /// nearest of its 3 x 3 (motion N-1 to N as N+1's: an even pace); N+1's and N's own depth raw.
    fn jittered(near: f32, vel: f32, span: (f32, f32)) -> (Wide, impl Fn(f32, f32, f32) -> f32) {
        let edge = |u: f32| if ((u / 2.0).floor() as i32).rem_euclid(3) == 0 { 9.0 } else { 11.0 };
        let on = move |x: f32, y: f32, t: f32| {
            let u = x - 2.0 * vel * t;
            (span.0..span.1).contains(&u) && y >= edge(u)
        };
        let colour = move |x: f32, y: f32, t: f32| if on(x, y, t) { 0.1 } else { 0.85 + 0.05 * (0.3 * (x - 2.0 * vel * t) + 0.9 * y).sin() };
        let raw = move |tx: i32, ty: i32, t: f32, d: f32| {
            let (tx, ty) = (tx.clamp(0, TRW as i32 - 1), ty.clamp(0, RH as i32 - 1));
            if on(tx as f32 * 2.0 + d, ty as f32 * 2.0 + d, t) { near } else { 0.01 }
        };
        let n = Img::new(TW, H, |x, y| {
            let v = colour(x as f32 + 0.5, y as f32 + 0.5, 0.0);
            [v, v, v, 1.0]
        });
        let stash = Img::new(TRW, RH, |tx, ty| {
            let mut b = 0.0f32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    b = b.max(raw(tx as i32 + dx, ty as i32 + dy, 0.0, 1.5));
                }
            }
            [vel / TRW as f32, 0.0, b, if b >= near { 8.0 } else { 0.0 }]
        });
        let motion = Img::fill(TRW, RH, [-vel, 0.0, 0.0, 0.0]);
        let depth = Img::new(TRW, RH, |tx, ty| [raw(tx as i32, ty as i32, 1.0, 0.5), 0.0, 0.0, 0.0]);
        let own = Img::new(TRW, RH, |tx, ty| [raw(tx as i32, ty as i32, 0.0, 1.5), 0.0, 0.0, 0.0]);
        (Wide(Scene { n, stash, motion, depth, n_depth: Some(own) }), colour)
    }

    /// The thing's dark pixels at a (by the true picture then) that the slide made bright (over 0.5), and every pixel
    /// off the true picture by more than 0.06; 6 pixels in from the picture's sides and the pan's reach.
    fn dots(s: &Img, truth: &dyn Fn(f32, f32, f32) -> f32, a: f32, vel: f32) -> (usize, usize) {
        let (mut bright, mut wrong) = (0, 0);
        let reach = (2.0 * vel).ceil() as u32 + 6;
        for y in 0..H {
            for x in reach..TW - reach {
                let t = truth(x as f32 + 0.5, y as f32 + 0.5, a);
                let v = s.at(x, y)[0];
                if t < 0.5 && v > 0.5 {
                    bright += 1;
                }
                if (v - t).abs() > 0.06 {
                    wrong += 1;
                }
            }
        }
        (bright, wrong)
    }

    /// The view still (round 3's still quad, 00569_slide2): N+1 is N with another jitter. Nothing moved, so the slide is
    /// N; without STAY the canopy's top edge texels went to the reveal search and took the sky 4 to 8 pixels above.
    #[test]
    fn a_still_canopy_against_the_sky_has_no_sky_dots() {
        let (s, truth) = jittered(0.3, 0.0, (24.0, 104.0));
        let mut before_all = 0;
        for a in [0.25f32, 0.5, 0.75] {
            // (NEEDLE lands the edge texels on the canopy too: off with it, the scene as STAY first met it.)
            let (before, wb) = dots(&s.slide(a, BASE | (flag::ALL & !flag::STAY & !flag::NEEDLE)), &truth, a, 0.0);
            let all = s.slide(a, BASE | flag::ALL);
            let (after, wa) = dots(&all, &truth, a, 0.0);
            let (alone, _) = dots(&s.slide(a, BASE | flag::REVEAL | flag::SURFACE | flag::STAY), &truth, a, 0.0);
            eprintln!("still canopy a {a}: sky dots without STAY {before}, with it {after} (with REVEAL and SURFACE {alone}); wrong {wb} -> {wa}");
            before_all += before;
            assert_eq!(after, 0, "a {a}");
            assert_eq!(alone, 0, "a {a}");
            assert_eq!(wa, 0, "a {a}: a still view's slide is N");
        }
        assert!(before_all >= 20, "the scene shows the dots ({before_all})");
    }

    /// A classed parked car's roof against a bright far wall, the view panning 2 texels a frame (steady quads, 00601's
    /// pickups): the roof's edge texels N+1 has on the wall moved with the roof, nothing uncovered.
    #[test]
    fn a_car_roof_against_a_bright_wall_in_a_pan_has_no_chips() {
        let vel = 2.0;
        let (s, truth) = jittered(0.3, vel, (36.0, 84.0));
        let mut before_all = 0;
        for a in [0.25f32, 0.5, 0.75] {
            let (before, wb) = dots(&s.slide(a, BASE | (flag::ALL & !flag::STAY & !flag::NEEDLE)), &truth, a, vel);
            let (after, wa) = dots(&s.slide(a, BASE | flag::ALL), &truth, a, vel);
            eprintln!("car roof pan a {a}: wall chips on the roof without STAY {before}, with it {after}; wrong {wb} -> {wa}");
            before_all += before;
            assert_eq!(after, 0, "a {a}");
            assert!(wa <= wb, "a {a}: wrong {wb} -> {wa}");
        }
        assert!(before_all >= 20, "the scene shows the chips ({before_all})");
    }

    /// STAY's guards: the scenes where the covering surface moved unlike the landed one (the starting, receding and
    /// driving cars, the tyre band, the pole beside a car, the poles under parallax) are as without it, byte for byte.
    #[test]
    fn stay_keeps_every_reveal_of_a_mover() {
        let road_car = |near: f32, vel: f32, span: (f32, f32)| [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near, vel, span: Some(span), tex: car }];
        let scenes: Vec<Vec<Layer>> = vec![
            road_car(0.3, -4.0, (16.0, 24.0)).into(),
            road_car(0.102, -6.0, (20.0, 32.0)).into(),
            vec![
                Layer { near: 0.1, vel: 0.0, span: None, tex: road },
                Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
                Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
            ],
            vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((20.0, 26.0)), tex: pole }],
        ];
        for layers in &scenes {
            for classed in [false, true] {
                let mut s = layered(layers);
                if classed {
                    s.stash = Img::new(RW, RH, |x, y| {
                        let mut v = s.stash.at(x, y);
                        if v[2] > 0.1 {
                            v[3] = 8.0;
                        }
                        v
                    });
                }
                let own = Img::new(RW, RH, |tx, _| [top(layers, (tx * 2 + 1) as f32, 0.0).map_or(0.0, |(k, _)| layers[k].near), 0.0, 0.0, 0.0]);
                let held = s.with_own(own);
                for a in [0.25f32, 0.5, 0.75] {
                    assert_eq!(held.slide(a, BASE | flag::ALL), held.slide(a, BASE | (flag::ALL & !flag::STAY)), "classed {classed} a {a}");
                }
            }
        }
        // (Not held: nothing.)
        let (t, _) = jittered(0.3, 0.0, (24.0, 104.0));
        let t = t.unheld();
        assert_eq!(t.slide(0.75, BASE | flag::ALL), t.slide(0.75, BASE | (flag::ALL & !flag::STAY)));
    }

    // ---- CHASE (the user's 2026-12-30 drive: the back of the followed car ghosty, never with the view still).

    /// A layered scene on the wider picture (as [`layered`]), N's own depth held, `class` written to the stash's
    /// .w of every layer nearer than the first (8: class 1).
    fn layered_wide(layers: &[Layer], class: bool) -> Wide {
        let c = |x: u32| x as f32 + 0.5;
        let n = Img::new(TW, H, |x, _| {
            let v = top(layers, c(x), 0.0).map_or(0.0, |t| t.1);
            [v, v, v, 1.0]
        });
        let raw = |tx: i32, t: f32| top(layers, (tx.clamp(0, TRW as i32 - 1) * 2 + 1) as f32, t).map(|(k, _)| k).unwrap_or(0);
        let stash = Img::new(TRW, RH, |tx, _| {
            let mut k = raw(tx as i32, 0.0);
            for d in [-1, 1] {
                let j = raw(tx as i32 + d, 0.0);
                if layers[j].near > layers[k].near {
                    k = j;
                }
            }
            [layers[k].vel / TRW as f32, 0.0, layers[k].near, if class && k > 0 { 8.0 } else { 0.0 }]
        });
        let motion = Img::new(TRW, RH, |tx, _| [-layers[raw(tx as i32, 1.0)].vel, 0.0, 0.0, 0.0]);
        let depth = Img::new(TRW, RH, |tx, _| [layers[raw(tx as i32, 1.0)].near, 0.0, 0.0, 0.0]);
        let own = Img::new(TRW, RH, |tx, _| [layers[raw(tx as i32, 0.0)].near, 0.0, 0.0, 0.0]);
        Wide(Scene { n, stash, motion, depth, n_depth: Some(own) })
    }

    /// A ramp along the road (0.05 at its point 0, 0.004 more a pixel): a slide's value names the road point it
    /// took, so how far it moved shows.
    fn ramp(u: f32) -> f32 {
        0.05 + 0.004 * u
    }

    /// Revealed road pixels in `cols` at a (the truth road, its point at N under the car) that ran back: the road
    /// point taken (by the ramp) more than half a pixel ahead of x along the motion, against the road around it (a
    /// copy from the search's points ahead). Of the band: (ran back, band).
    fn ran_back(layers: &[Layer], s: &Img, a: f32, cols: std::ops::Range<u32>) -> (usize, usize) {
        let (mut n, mut k) = (0, 0);
        for x in cols {
            let xc = x as f32 + 0.5;
            if top(layers, xc, a).map(|t| t.0) != Some(0) || top(layers, xc - 2.0 * layers[0].vel * a, 0.0).map(|t| t.0) == Some(0) {
                continue;
            }
            k += 1;
            let u = (s.at(x, 12)[0] - 0.05) / 0.004;
            if xc - u < -0.5 {
                n += 1;
            }
        }
        (n, k)
    }

    /// T1, slide 2: the player's car still on the picture (pixels 40-56), the road streaming right 4 texels a frame
    /// under a chase camera. Behind its rear the road lands, N had the car there: covered (or BEHIND's other mover for
    /// a car only 3 % nearer); GLASS, HALO, STILL, REVEAL and STAY all ask the car's motion to be the road's, so the
    /// reveal search's 4 directions copied the road from 4 or 8 pixels on: the road behind the rear ran back against
    /// the road around it. With CHASE the road is taken along its own motion line from the car's own edge (N's own
    /// depth): stretched out from under the car, never running back.
    #[test]
    fn a_chased_cars_rear_road_never_runs_back_in_slide_2() {
        for (car_near, class) in [(0.3f32, false), (0.3, true), (0.103, false), (0.103, true)] {
            let layers = [Layer { near: 0.1, vel: 4.0, span: None, tex: ramp }, Layer { near: car_near, vel: 0.0, span: Some((40.0, 56.0)), tex: car }];
            let w = layered_wide(&layers, class);
            for a in [0.25f32, 0.5, 0.75] {
                let all = w.slide(a, BASE | flag::ALL);
                let off = w.slide(a, BASE | (flag::ALL & !flag::CHASE));
                let ((sb, k), (sa, _)) = (ran_back(&layers, &off, a, 50..80), ran_back(&layers, &all, a, 50..80));
                let ((rb, rk), (ra, _)) = (wrong_seen(&layers, &off, a, 50..TW - 6), wrong_seen(&layers, &all, a, 50..TW - 6));
                eprintln!("chased car near {car_near} class {class} a {a}: band running back {sb} -> {sa} of {k}; seen road wrong {rb} -> {ra} of {rk}");
                assert!(sb * 2 >= k, "near {car_near} class {class} a {a}: the band runs back without CHASE ({sb} of {k})");
                assert_eq!(sa, 0, "near {car_near} class {class} a {a}: the band runs back with CHASE ({sa} of {k})");
                assert!(ra <= rb, "near {car_near} class {class} a {a}");
                assert!((42..54).all(|x| all.at(x, 12)[0] > 0.95), "near {car_near} class {class} a {a}: the car");
            }
        }
    }

    /// CHASE's guard: the still view's movers (a car driving off over a still road, classed or not, its tyre band)
    /// never walk (the road's landing does not move), byte for byte as without it.
    #[test]
    fn chase_leaves_the_still_views_movers_in_slide_2() {
        for near in [0.3f32, 0.102] {
            let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near, vel: -4.0, span: Some((40.0, 56.0)), tex: car }];
            for class in [false, true] {
                let w = layered_wide(&layers, class);
                for a in [0.25f32, 0.5, 0.75] {
                    assert_eq!(w.slide(a, BASE | flag::ALL), w.slide(a, BASE | (flag::ALL & !flag::CHASE)), "near {near} class {class} a {a}");
                }
            }
        }
    }


    /// CHASE's foliage guard (the other helper's needles, 2026-12-30): thin needles (2 pixels, near, moving bm) over
    /// far ground (0.6 bm), 2 to 5 texels a frame, classed or not. CHASE must not paste more ground into the needles
    /// (far pixels) nor more needle onto the ground than without it.
    #[test]
    fn chase_pastes_no_more_ground_between_needles() {
        for v in [2.0f32, 3.0, 4.0, 5.0] {
            let mut layers = vec![Layer { near: 0.1, vel: 0.6 * v, span: None, tex: road }];
            for k in 0..10 {
                let x0 = 30.0 + 7.0 * k as f32;
                layers.push(Layer { near: 0.4, vel: v, span: Some((x0, x0 + 2.0)), tex: car });
            }
            for class in [false, true] {
                let w = layered_wide(&layers, class);
                for a in [0.25f32, 0.5, 0.75] {
                    let count = |img: &Img| {
                        let (mut far, mut ghost) = (0, 0);
                        for x in 6..TW - 6 {
                            let Some((j, _)) = top(&layers, x as f32 + 0.5, a) else { continue };
                            let c = img.at(x, 12)[0];
                            if j > 0 && c < 0.8 {
                                far += 1;
                            }
                            if j == 0 && c > 0.8 {
                                ghost += 1;
                            }
                        }
                        (far, ghost)
                    };
                    let (on, off) = (count(&w.slide(a, BASE | flag::ALL)), count(&w.slide(a, BASE | (flag::ALL & !flag::CHASE))));
                    eprintln!("needles v {v} class {class} a {a}: (far, needle on the ground) without CHASE {off:?}, with {on:?}");
                    assert!(on.0 <= off.0 && on.1 <= off.1, "v {v} class {class} a {a}: {on:?} against {off:?}");
                }
            }
        }
    }

    // ---- NEEDLE (the sand dots between the pine needles of slide 2, 13:56 book quads 598/602).

    /// Pine needles (`wpx` picture pixels wide: 1 or 2 render texels; dark, nearness 0.4, `v` render texels a frame,
    /// class `class`) every 9 pixels over far sand (bright, 0.1, 0.6 v): a strafe's parallax. N+1's raw depth has
    /// jitter punctures through the needles onto the sand (`punct`, two texels tall), N has them whole.
    fn needles(v: f32, wpx: f32, class: f32, holes: bool) -> (Wide, impl Fn(f32, f32, f32) -> Vec<Surf>) {
        let at = move |x: f32, y: f32, t: f32| {
            let g = x - 2.0 * 0.6 * v * t;
            let mut s = vec![(0.1f32, 0.6 * v, 0.0f32, 0.8 + 0.05 * (0.5 * g + 0.3 * y).sin())];
            let u = x - 2.0 * v * t;
            if (2.0..22.0).contains(&y) && (20.0..110.0).contains(&u) && (u - 20.0).rem_euclid(9.0) < wpx {
                s.push((0.4, v, class, 0.15 + 0.03 * (0.7 * u + 0.4 * y).sin()));
            }
            s
        };
        let punct = move |tx: i32, ty: i32| holes && (tx * 5 + (ty / 2) * 3).rem_euclid(4) == 0;
        (wide2(&at, &punct), at)
    }

    /// Sand dots the punctures made: pixels the slide of the whole needles (no punctures, same flags) has dark and
    /// the punctured one bright; and the other way (needle pasted onto the sand). Rows 2..22, 12 pixels in.
    fn puncture_dots(holed: &Img, whole: &Img, at: &dyn Fn(f32, f32, f32) -> Vec<Surf>, a: f32, inner: bool) -> (usize, usize) {
        let (mut dots, mut ghost) = (0, 0);
        for y in 2..22 {
            for x in 12..TW - 12 {
                let (h, w) = (holed.at(x, y)[0], whole.at(x, y)[0]);
                let nd = |d: f32| at(x as f32 + 0.5 + d, y as f32 + 0.5, a).iter().any(|s| s.0 > 0.2);
                let needle = nd(0.0) && (!inner || (nd(-1.0) && nd(1.0)));
                if needle && w < 0.5 && h > 0.5 {
                    dots += 1;
                }
                if !needle && w > 0.5 && h < 0.5 {
                    ghost += 1;
                }
            }
        }
        (dots, ghost)
    }

    /// NEEDLE (the 13:56 book's quads 598/602: sand dots between the needles on slide 2, far copies 3.5x the
    /// morning's): needles 1 or 2 render texels wide over sand under a strafe of 2 to 5 texels a frame, classed or not.
    /// The dots the punctures make (against the same slide of whole needles), on every needle pixel and on the inner
    /// ones (both neighbours needle too), fall to under a third; no more needle pasted on the sand.
    #[test]
    fn pine_needles_over_sand_keep_no_sand_dots() {
        // (NEEDLE judged on the rules it was made on: without the GDFG ports (MOTION, GROUND, CLASSMOVE, 2026-12-31);
        // then the whole set against that.)
        let new = flag::MOTION | flag::GROUND | flag::CLASSMOVE;
        let (mut before, mut after, mut all) = ([0usize; 3], [0usize; 3], [0usize; 3]);
        for v in [2.0f32, 3.0, 4.0, 5.0] {
            for wpx in [2.0f32, 4.0] {
                for class in [0.0f32, 8.0] {
                    let (h, at) = needles(v, wpx, class, true);
                    let (w, _) = needles(v, wpx, class, false);
                    for a in [0.25f32, 0.5, 0.75] {
                        let count = |fl: u32| {
                            let (hs, ws) = (h.slide(a, BASE | fl), w.slide(a, BASE | fl));
                            let ((d, g), (i, _)) = (puncture_dots(&hs, &ws, &at, a, false), puncture_dots(&hs, &ws, &at, a, true));
                            [d, i, g]
                        };
                        let (b, n, f) = (count(flag::ALL & !flag::NEEDLE & !new), count(flag::ALL & !new), count(flag::ALL));
                        eprintln!("needles v {v} w {wpx} class {class} a {a}: (dots, inner dots, needle on the sand) without NEEDLE {b:?}, with it {n:?}");
                        assert!(n[0] <= b[0] && n[1] <= b[1], "v {v} w {wpx} class {class} a {a}: {b:?} -> {n:?}");
                        for k in 0..3 {
                            before[k] += b[k];
                            all[k] += f[k];
                            after[k] += n[k];
                        }
                    }
                }
            }
        }
        eprintln!("needles in all: without NEEDLE {before:?}, with it {after:?}; with the GDFG ports too {all:?}");
        assert!(before[0] >= 500 && before[1] >= 200, "the scene shows the dots ({before:?})");
        assert!(after[0] * 3 <= before[0] && after[1] * 3 <= before[1], "{before:?} -> {after:?}");
        assert!(after[2] <= before[2], "needle on the sand {} -> {}", before[2], after[2]);
        // (The ports: CLASSMOVE's carried classed needles a few more dots (720 -> 737 measured 2026-12-31), the inner
        // dots and the needle pasted on the sand fewer (130 -> 109, 1286 -> 758): no more than 5 % more dots, the rest
        // no more.)
        assert!(all[0] * 100 <= after[0] * 105 && all[1] <= after[1] && all[2] <= after[2], "the ports {after:?} -> {all:?}");
    }

    /// NEEDLE's guards: the movers' scenes (the car's rear, starting off, receding, the tyre band, the pole beside a
    /// car, the poles under parallax; classed or not) with N's own depth held are as without it, byte for byte; and
    /// without N's own depth (slide.rs drops the bit then) it does nothing.
    #[test]
    fn needle_keeps_every_reveal_of_a_mover() {
        let road_car = |near: f32, vel: f32, span: (f32, f32)| [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near, vel, span: Some(span), tex: car }];
        let scenes: Vec<Vec<Layer>> = vec![
            road_car(0.3, -4.0, (16.0, 24.0)).into(),
            road_car(0.102, -6.0, (20.0, 32.0)).into(),
            road_car(0.3, 4.0, (16.0, 24.0)).into(),
            vec![
                Layer { near: 0.1, vel: 0.0, span: None, tex: road },
                Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
                Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
            ],
            vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((20.0, 26.0)), tex: pole }],
            vec![Layer { near: 0.1, vel: 1.0, span: None, tex: road }, Layer { near: 0.5, vel: 3.0, span: Some((20.0, 22.0)), tex: pole }],
        ];
        for layers in &scenes {
            for classed in [false, true] {
                let mut s = layered(layers);
                if classed {
                    s.stash = Img::new(RW, RH, |x, y| {
                        let mut v = s.stash.at(x, y);
                        if v[2] > 0.1 {
                            v[3] = 8.0;
                        }
                        v
                    });
                }
                let own = Img::new(RW, RH, |tx, _| [top(layers, (tx * 2 + 1) as f32, 0.0).map_or(0.0, |(k, _)| layers[k].near), 0.0, 0.0, 0.0]);
                let held = s.with_own(own);
                for a in [0.25f32, 0.5, 0.75] {
                    assert_eq!(held.slide(a, BASE | flag::ALL), held.slide(a, BASE | (flag::ALL & !flag::NEEDLE)), "classed {classed} a {a}");
                }
            }
        }
        let (t, _) = needles(4.0, 4.0, 8.0, true);
        let t = t.unheld();
        assert_eq!(t.slide(0.75, BASE | flag::ALL), t.slide(0.75, BASE | (flag::ALL & !flag::NEEDLE)));
    }

    // ---- GDFG's MOTION (FG3c), GROUND (FG3e's 0.35 rule) and CLASSMOVE (its classed rule), ported 2026-12-31.

    /// One surface of a made 2D scene at a picture point: nearness, its motion N -> N+1 and N-1 -> N (picture pixels
    /// a frame, the render grid the picture's), its stash class word, its colour.
    #[derive(Clone, Copy)]
    struct Sf {
        near: f32,
        next: [f32; 2],
        last: [f32; 2],
        class: f32,
        col: f32,
    }

    /// A made scene at the picture's own size (render 1x): N's picture the nearest's colour (`soft` may change it),
    /// N's stash the nearest of its 3 x 3 (GDFG's), N+1's motion and depth and N's own depth raw.
    struct Made {
        s: Scene,
        w: u32,
        h: u32,
        /// N+1's tiles (`twin::Inputs::make_tiles`), and whether the slides read them (TILES).
        grid: Img,
        tiles: bool,
    }

    impl Made {
        fn new(w: u32, h: u32, at: &dyn Fn(f32, f32, f32) -> Vec<Sf>, soft: &dyn Fn(u32, u32, f32) -> f32) -> Made {
            let top = |x: f32, y: f32, t: f32| -> Sf {
                let mut v = at(x, y, t);
                v.sort_by(|a, b| b.near.total_cmp(&a.near));
                v[0]
            };
            let c = |p: u32| p as f32 + 0.5;
            let raw = |x: i32, y: i32, t: f32| top(c(x.clamp(0, w as i32 - 1) as u32), c(y.clamp(0, h as i32 - 1) as u32), t);
            let n = Img::new(w, h, |x, y| {
                let v = soft(x, y, top(c(x), c(y), 0.0).col);
                [v, v, v, 1.0]
            });
            let stash = Img::new(w, h, |x, y| {
                let mut b = raw(x as i32, y as i32, 0.0);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let s = raw(x as i32 + dx, y as i32 + dy, 0.0);
                        if s.near > b.near {
                            b = s;
                        }
                    }
                }
                [b.last[0] / w as f32, b.last[1] / h as f32, b.near, b.class]
            });
            let motion = Img::new(w, h, |x, y| {
                let s = raw(x as i32, y as i32, 1.0);
                [-s.next[0], -s.next[1], 0.0, 0.0]
            });
            let depth = Img::new(w, h, |x, y| [raw(x as i32, y as i32, 1.0).near, 0.0, 0.0, 0.0]);
            let own = Img::new(w, h, |x, y| [raw(x as i32, y as i32, 0.0).near, 0.0, 0.0, 0.0]);
            let s = Scene { n, stash, motion, depth, n_depth: Some(own) };
            // (N+1's tiles, as the tiles pass makes them: they read only N+1's motion and depth.)
            let grid = Inputs { n: &s.n, fin: &s.n, next_motion: Some(&s.motion), next_depth: Some(&s.depth), c: Consts::plain([w, h], 0.5, 0, BASE), ..Default::default() }.make_tiles();
            Made { s, w, h, grid, tiles: false }
        }
        /// Slide pixel (x, y) at a (mode 0), STEADY2 as the switches' defaults (EDGEMOTION).
        fn at(&self, x: u32, y: u32, a: f32, flags: u32) -> f32 {
            self.at_with(x, y, a, flags, twin::flag::STEADY2_EDGEMOTION)
        }
        /// [`Made::at`] with STEADY2 `steady2`.
        fn at_with(&self, x: u32, y: u32, a: f32, flags: u32, steady2: u32) -> f32 {
            self.inputs(a, flags, steady2).point([x as i32, y as i32]).rgb[0]
        }
        /// The whole slide at a (mode 0), the first channel, STEADY2 as the switches' defaults (EDGEMOTION).
        fn slide(&self, a: f32, flags: u32) -> Img {
            self.inputs(a, flags, twin::flag::STEADY2_EDGEMOTION).slide()
        }
        /// The twin's inputs at a with STEADY2 `steady2`; with `tiles` N+1's tiles bound and the steady2 word's TILES
        /// bit set (as `slide::record` with `CMAC_AMD_MUDVISION_TILES`).
        fn inputs(&self, a: f32, flags: u32, steady2: u32) -> Inputs<'_> {
            let mut c = Consts::plain([self.w, self.h], a, 0, flags);
            c.steady2 = steady2;
            let mut i = Inputs {
                n: &self.s.n,
                fin: &self.s.n,
                stash: Some(&self.s.stash),
                next_motion: Some(&self.s.motion),
                next_depth: Some(&self.s.depth),
                n_depth: self.s.n_depth.as_ref(),
                c,
                ..Default::default()
            };
            if self.tiles {
                i.c.steady2 |= twin::S2_TILES;
                i.tiles = Some(&self.grid);
            }
            i
        }
        /// The same scene with TILES on (`on`) or off.
        fn with_tiles(mut self, on: bool) -> Made {
            self.tiles = on;
            self
        }
    }

    /// The flags before the port (as at 50443946).
    const BEFORE: u32 = flag::ALL & !(flag::MOTION | flag::GROUND | flag::CLASSMOVE);

    /// A chase-camera drive: a still car (body nearness `near`, colour 1.0, its low 4 rows 0.45 near and 0.9 bright,
    /// the bumper and tyres just off the road's depth) in `car` (pixels x0 x1 y0 y1), the road streaming down the
    /// picture `v` pixels a frame (up when negative), its nearness `road_near` of the picture row. N's picture
    /// softens the road's first row past the car's bottom and top to half car (the upscaler's soft edge).
    #[derive(Clone, Copy)]
    struct Drive {
        w: u32,
        h: u32,
        car: [f32; 4],
        near: f32,
        v: f32,
        road_near: fn(f32) -> f32,
    }

    fn far_road(_: f32) -> f32 {
        0.1
    }
    /// The road nearing the camera down the picture: as near as a 0.3 car at row 60.
    fn near_road(y: f32) -> f32 {
        0.3 + 0.004 * (y - 60.0)
    }
    fn tex(x: f32, g: f32) -> f32 {
        0.3 + 0.15 * (g * 0.9).sin() + 0.08 * (x * 0.7 + g * 0.3).sin()
    }

    impl Drive {
        fn in_car(&self, x: f32, y: f32) -> bool {
            x >= self.car[0] && x < self.car[1] && y >= self.car[2] && y < self.car[3]
        }
        fn made(&self, body: f32) -> Made {
            let d = Drive { ..*self };
            let at = move |x: f32, y: f32, t: f32| -> Vec<Sf> {
                let mut v = vec![Sf { near: (d.road_near)(y), next: [0.0, d.v], last: [0.0, d.v], class: 0.0, col: tex(x, y - d.v * t) }];
                if d.in_car(x, y) {
                    let low = y >= d.car[3] - 4.0;
                    v.push(Sf { near: if low { 0.45f32.min(d.near) } else { d.near }, next: [0.0; 2], last: [0.0; 2], class: 8.0, col: if low { 0.9 * body } else { body } });
                }
                v
            };
            let soft = |x: u32, y: u32, c: f32| {
                let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                let edge = xc >= self.car[0] && xc < self.car[1] && (y as f32 == self.car[3] || y as f32 + 1.0 == self.car[2]);
                if edge && !self.in_car(xc, yc) { 0.5 * (c + body) } else { c }
            };
            Made::new(self.w, self.h, &at, &soft)
        }
        /// Of the band (road pixels in `cols` whose road point was under the car in N): (car's colour taken: a quarter
        /// of the way to it or more; N's own pixel kept where the truth moved off it; the band).
        fn score(&self, m: &(Made, Made), a: f32, flags: u32, cols: std::ops::Range<u32>) -> (usize, usize, usize) {
            self.score_with(m, a, flags, twin::flag::STEADY2_EDGEMOTION, cols)
        }
        /// [`Drive::score`] with STEADY2 `steady2`.
        fn score_with(&self, m: &(Made, Made), a: f32, flags: u32, steady2: u32, cols: std::ops::Range<u32>) -> (usize, usize, usize) {
            let (mut wrong, mut own, mut k) = (0, 0, 0);
            for y in 0..self.h {
                for x in cols.clone() {
                    let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                    // (Not the soft edge row beside the still car: half car in N+1 too.)
                    let soft = y as f32 == self.car[3] || y as f32 + 1.0 == self.car[2];
                    if self.in_car(xc, yc) || soft || !self.in_car(xc, yc - self.v * a) {
                        continue;
                    }
                    k += 1;
                    let truth = tex(xc, yc - self.v * a);
                    let (got, dark) = (m.0.at_with(x, y, a, BASE | flags, steady2), m.1.at_with(x, y, a, BASE | flags, steady2));
                    if got - dark > 0.25 {
                        wrong += 1;
                    }
                    let n = m.0.s.n.at(x, y)[0];
                    if (got - n).abs() < 0.02 && (truth - n).abs() > 0.06 {
                        own += 1;
                    }
                }
            }
            (wrong, own, k)
        }
    }

    /// (a) GROUND, slide 2: the chased car still on the picture (rows 30-60, near 0.5), the far road streaming past it
    /// 12 and 70 pixels a frame, down and up (the band past the soft edge row, half car in N+1 too). CHASE's walk
    /// took the first texel at the road's depth: the soft edge
    /// (half car) stretched over the band. A tall, wide car with the road at 100 a frame: the walk's 64 texels never got
    /// out from under it, the search's 32 pixels neither, and the fallback took the car. With GROUND no band pixel
    /// takes the car's colour.
    #[test]
    fn a_chased_cars_band_never_takes_the_cars_colour_in_slide_2() {
        let mut rows = Vec::new();
        let mut scenes = Vec::new();
        for v in [12.0f32, 70.0, -12.0, -70.0] {
            scenes.push((Drive { w: 32, h: 160, car: [6.0, 26.0, if v > 0.0 { 30.0 } else { 90.0 }, if v > 0.0 { 60.0 } else { 120.0 }], near: 0.5, v, road_near: far_road }, 6..26));
        }
        scenes.push((Drive { w: 160, h: 300, car: [8.0, 152.0, 20.0, 140.0], near: 0.5, v: 100.0, road_near: far_road }, 48..112));
        for (d, cols) in &scenes {
            let m = (d.made(1.0), d.made(0.0));
            for a in [0.25f32, 0.5, 0.75] {
                let (before, after) = (d.score(&m, a, BEFORE, cols.clone()), d.score(&m, a, flag::ALL, cols.clone()));
                rows.push((d.v, a, before, after));
                assert_eq!(after.0, 0, "v {} a {a}: band pixels with the car's colour {after:?} (before {before:?})", d.v);
            }
        }
        eprintln!("drive (v, a, (car colour, own, band) before, after): {rows:?}");
        assert!(rows.iter().any(|r| r.2.0 > 0), "the band took the car's colour before: {rows:?}");
    }

    /// (b) MOTION, slide 2: the tailgate case. The road nears the camera down the picture (as near as the 0.3 car at
    /// its bottom row), so behind the car the landed road is as near as the car N had there: not covered, "landed and
    /// seen", and N's tailgate was pasted below the car. With MOTION (the car still, the road streaming) it is covered,
    /// and GROUND's walk takes the road.
    #[test]
    fn a_chased_cars_tailgate_is_not_pasted_below_it_in_slide_2() {
        let mut rows = Vec::new();
        for v in [8.0f32, 12.0] {
            let d = Drive { w: 32, h: 120, car: [6.0, 26.0, 30.0, 60.0], near: 0.3, v, road_near: near_road };
            let m = (d.made(1.0), d.made(0.0));
            for a in [0.25f32, 0.5, 0.75] {
                let (before, after) = (d.score(&m, a, BEFORE, 6..26), d.score(&m, a, flag::ALL, 6..26));
                let no_motion = d.score(&m, a, flag::ALL & !flag::MOTION, 6..26);
                rows.push((v, a, before, no_motion, after));
                assert_eq!(after.0, 0, "v {v} a {a}: the tailgate below the car {after:?} (before {before:?})");
            }
        }
        eprintln!("tailgate (v, a, (car colour, own, band) before, without MOTION, after): {rows:?}");
        assert!(rows.iter().all(|r| r.2.0 > 0), "the tailgate was pasted before: {rows:?}");
    }

    // ---- GDFG's cuts (G6) and FG3e edge motion for slide 2, ported 2026-12-31 (STEADY2: CUTS, EDGEMOTION).

    /// The road nearing the camera down the picture, as near as the 0.3 car at its bottom row (96): the chase camera's
    /// bottom band, nearer than the car above it.
    fn bottom_road(y: f32) -> f32 {
        (0.3 + 0.004 * (y - 96.0)).max(0.05)
    }

    /// (a) EDGEMOTION, slide 2: the chased car near the picture's bottom (rows 64-96 of 112), the road under it nearing
    /// the camera and streaming out at the bottom 24 and 36 pixels a frame. Where every start leaves N+1's picture (the
    /// last s v rows) nothing lands, and past 8 pixels below the car (the starts' reach: the farthest of them the road)
    /// the fallback carried x back by the road's motion (x + a bg): into the car in N, its colour in the bottom band
    /// (batch 1's note: not fixed by MOTION or GROUND, which act on landings).
    /// With EDGEMOTION (GDFG's FG3e: only where N moved the edge's way at 0.35 of its speed, else the ground walked to)
    /// no band pixel takes the car's colour.
    #[test]
    fn a_chased_cars_bottom_band_never_takes_the_cars_colour_in_slide_2() {
        let mut rows = Vec::new();
        for v in [24.0f32, 36.0] {
            let d = Drive { w: 32, h: 112, car: [6.0, 26.0, 64.0, 96.0], near: 0.3, v, road_near: bottom_road };
            let m = (d.made(1.0), d.made(0.0));
            for a in [0.25f32, 0.5, 0.75] {
                let (before, after) = (d.score_with(&m, a, flag::ALL, 0, 6..26), d.score_with(&m, a, flag::ALL, twin::flag::STEADY2_EDGEMOTION, 6..26));
                rows.push((v, a, before, after));
                assert_eq!(after.0, 0, "v {v} a {a}: bottom band pixels with the car's colour {after:?} (before {before:?})");
            }
        }
        eprintln!("bottom band (v, a, (car colour, own, band) before, after): {rows:?}");
        assert!(rows.iter().any(|r| r.2.0 > 0), "the bottom band took the car's colour before: {rows:?}");
    }

    /// (b) EDGEMOTION leaves a plain streaming road (no subject) as it was, byte for byte: the edge's motion is the
    /// background's there and N moved that way.
    #[test]
    fn edge_motion_leaves_a_plain_streaming_road_as_it_was() {
        for v in [12.0f32, 24.0, -12.0] {
            let d = Drive { w: 32, h: 112, car: [0.0, 0.0, 0.0, 0.0], near: 0.3, v, road_near: bottom_road };
            let m = d.made(1.0);
            for a in [0.25f32, 0.5, 0.75] {
                let (on, off) = (m.inputs(a, BASE | flag::ALL, twin::flag::STEADY2_EDGEMOTION).slide(), m.inputs(a, BASE | flag::ALL, 0).slide());
                assert_eq!(on, off, "v {v} a {a}");
            }
        }
    }

    /// (c) CUTS, slide 2: N+1 another scene (a camera cut the title does not flag: its depth unlike N's own wherever
    /// its motion puts it, the motion a small pan). Without the verdict the slide is N warped toward a scene it is not; with it
    /// the slide is N, unmoved, every pixel. And with the motion past a quarter of the picture (a cut whose motion is
    /// garbage), the same.
    #[test]
    fn a_camera_cut_shows_n_on_slide_2() {
        let d = Drive { w: 32, h: 112, car: [6.0, 26.0, 30.0, 60.0], near: 0.3, v: 12.0, road_near: near_road };
        let m = d.made(1.0);
        let other = Img::new(32, 112, |_, y| [0.6 + 0.002 * y as f32, 0.0, 0.0, 0.0]);
        let wild = Img::new(32, 112, |_, _| [9.0, -40.0, 0.0, 0.0]);
        let own = twin::flag::STEADY2_CUTS | twin::flag::STEADY2_CUTS_OWN | twin::flag::STEADY2_EDGEMOTION;
        for (motion, depth, steady2, name) in [
            (Img::fill(32, 112, [3.0, -6.0, 0.0, 0.0]), &other, own, "depth"),
            (wild, &m.s.depth, twin::flag::STEADY2_CUTS | twin::flag::STEADY2_EDGEMOTION, "mean motion"),
        ] {
            for a in [0.25f32, 0.5, 0.75] {
                let mut i = m.inputs(a, BASE | flag::ALL, steady2);
                i.next_motion = Some(&motion);
                i.next_depth = Some(depth);
                assert_eq!(i.cut_verdict()[0], 1.0, "{name}: {:?}", i.cut_verdict());
                assert_eq!(i.slide(), Img::new(32, 112, |x, y| { let n = m.s.n.at(x, y); [n[0], n[1], n[2], 1.0] }), "{name} a {a}: N unmoved");
                i.c.steady2 &= !twin::flag::STEADY2_CUTS;
                let warped = i.slide();
                assert_ne!(warped, Img::new(32, 112, |x, y| { let n = m.s.n.at(x, y); [n[0], n[1], n[2], 1.0] }), "{name} a {a}: without CUTS N is warped");
            }
        }
    }

    /// (d) CUTS judges no cut on the moving scenes: the chase drives (the road streaming 12 to 60 pixels a frame, under a
    /// quarter of the picture: a whole picture streaming faster reads as GDFG's mean-motion cut), the bottom band, a running arm, the layered car and pole scenes; and without N's own depth bound only the
    /// mean motion is judged (no point by depth).
    #[test]
    fn the_cut_verdict_holds_no_cut_on_moving_scenes() {
        let own = twin::flag::STEADY2_CUTS | twin::flag::STEADY2_CUTS_OWN;
        let mut made = Vec::new();
        for v in [12.0f32, 24.0, -12.0, -24.0] {
            made.push(Drive { w: 32, h: 160, car: [6.0, 26.0, if v > 0.0 { 30.0 } else { 90.0 }, if v > 0.0 { 60.0 } else { 120.0 }], near: 0.5, v, road_near: far_road }.made(1.0));
        }
        made.push(Drive { w: 160, h: 300, car: [8.0, 152.0, 20.0, 140.0], near: 0.5, v: 60.0, road_near: far_road }.made(1.0));
        for v in [8.0f32, 12.0] {
            made.push(Drive { w: 32, h: 120, car: [6.0, 26.0, 30.0, 60.0], near: 0.3, v, road_near: near_road }.made(1.0));
            made.push(Drive { w: 32, h: 112, car: [6.0, 26.0, 64.0, 96.0], near: 0.3, v, road_near: bottom_road }.made(1.0));
        }
        made.push(limb(40.0, 40.0, 1.0));
        made.push(limb(40.0, -40.0, 1.0));
        for (k, m) in made.iter().enumerate() {
            let i = m.inputs(0.5, BASE | flag::ALL, own);
            let v = i.cut_verdict();
            assert_eq!(v[0], 0.0, "scene {k}: {v:?}");
            assert!(v[3] > 64.0 + 1.0, "scene {k}: points judged {v:?}");
            assert_eq!(m.inputs(0.5, BASE | flag::ALL, twin::flag::STEADY2_CUTS).cut_verdict()[3], 1.0, "scene {k}: none judged by depth");
        }
    }

    /// MOTION, GROUND and CLASSMOVE leave the still view as it was: the still road under a car driving off, classed
    /// or not, byte for byte (no landing moves a mover's distance there).
    #[test]
    fn the_ported_rules_leave_the_still_view_as_it_was() {
        for near in [0.3f32, 0.102] {
            let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near, vel: -4.0, span: Some((40.0, 56.0)), tex: car }];
            for class in [false, true] {
                let w = layered_wide(&layers, class);
                for a in [0.25f32, 0.5, 0.75] {
                    assert_eq!(w.slide(a, BASE | flag::ALL), w.slide(a, BASE | (flag::ALL & !(flag::MOTION | flag::GROUND))), "near {near} class {class} a {a}");
                }
            }
        }
    }


    /// A running player under a chase camera, at a scale the reveal search cannot get out of (the body over 64 pixels
    /// across around where the ground came from): the road streaming right 60 pixels a frame, the torso still (classed,
    /// x 20-100, every row), the arm (classed, nearer, x 100-160 in N) moving `next` pixels a frame from N to N+1 and
    /// `last` from N-1 to N (mid-swing the two alike; at the swing's turn opposite). `lit`: the arm's colour (a ramp along it, or 0:
    /// its share in the slide by the difference).
    fn limb(next: f32, last: f32, lit: f32) -> Made {
        let at = move |x: f32, y: f32, t: f32| -> Vec<Sf> {
            let mut v = vec![Sf { near: 0.1, next: [60.0, 0.0], last: [60.0, 0.0], class: 0.0, col: tex(y, x - 60.0 * t) }];
            if (20.0..100.0).contains(&x) {
                v.push(Sf { near: 0.4, next: [0.0; 2], last: [0.0; 2], class: 8.0, col: 0.6 });
            }
            if (100.0 + next * t..160.0 + next * t).contains(&x) {
                v.push(Sf { near: 0.5, next: [next, 0.0], last: [last, 0.0], class: 8.0, col: lit * (0.5 + 0.008 * (x - next * t - 100.0)) });
            }
            v
        };
        Made::new(256, 72, &at, &|_, _, c| c)
    }

    /// CLASSMOVE (GDFG's classed rule), slide 2, the swinging arm: of the pixels the arm is not on at a (columns 90 to
    /// 200), those with a quarter of its colour or more (the arm drawn where it is not: doubled), and of them N's own
    /// pixel unmoved. A revealed classed point that found no ground kept N's pixel: the arm where it used to be.
    #[test]
    fn a_swinging_arm_is_not_drawn_where_it_used_to_be_in_slide_2() {
        let mut rows = Vec::new();
        for (next, last) in [(-10.0f32, -10.0f32), (-10.0, 10.0)] {
            let (m, k) = (limb(next, last, 1.0), limb(next, last, 0.0));
            for a in [0.25f32, 0.5, 0.75] {
                let count = |flags: u32| {
                    let (mut ghost, mut own) = (0, 0);
                    for y in 0..72u32 {
                        for x in 90..200u32 {
                            let xc = x as f32 + 0.5;
                            if (100.0 + next * a..160.0 + next * a).contains(&xc) {
                                continue;
                            }
                            let got = m.at(x, y, a, BASE | flags);
                            if got - k.at(x, y, a, BASE | flags) > 0.25 {
                                ghost += 1;
                                if (got - m.s.n.at(x, y)[0]).abs() < 0.02 {
                                    own += 1;
                                }
                            }
                        }
                    }
                    (ghost, own)
                };
                let (before, after) = (count(flag::ALL & !flag::CLASSMOVE), count(flag::ALL));
                rows.push((next, last, a, before, after));
            }
        }
        eprintln!("swinging arm (next, last, a, (doubled, of them N's unmoved) before, after): {rows:?}");
        for r in &rows {
            assert_eq!(r.4.1, 0, "N's arm kept unmoved: {r:?}");
            // (Mid-swing: no more doubled; at the turn the arm's last motion carries it the wrong way, still never more
            // than N's unmoved arm drew.)
            assert!(r.4.0 <= r.3.0, "the arm doubled more: {r:?}");
        }
        assert!(rows.iter().any(|r| r.3.1 > 0), "N's arm kept unmoved before: {rows:?}");
    }

    // ---- PATH (plan #8, GDFG's path_k and perspective timing): a landing seen in N read on its own path, curved by
    // N-1 -> N against N -> N+1 and spaced by nearness. On a 128 x 64 picture (render 64 x 32, 2x), N's own depth
    // held. Each test measures the source error (picture pixels) against the scene's exact path: before (PATH off,
    // every other part on) and after.

    const PW2: u32 = 128;
    const PH2: u32 = 64;
    const QW2: u32 = 64;
    const QH2: u32 = 32;

    /// A scene of `to(x, y, from, t)` (where the surface at picture point (x, y) at time `from` is at time t; 0 N, 1
    /// N+1, -1 N-1) and `near(x, y, t)` (its nearness there), every texel one surface (`col` N's colour at a point).
    struct Path {
        n: Img,
        stash: Img,
        motion: Img,
        depth: Img,
        own: Img,
    }
    impl Path {
        fn of(to: &dyn Fn(f32, f32, f32, f32) -> [f32; 2], near: &dyn Fn(f32, f32) -> f32, col: &dyn Fn(f32, f32) -> f32) -> Path {
            let c = |t: u32| (t * 2 + 1) as f32;
            let n = Img::new(PW2, PH2, |x, y| {
                let v = col(x as f32 + 0.5, y as f32 + 0.5);
                [v, v, v, 1.0]
            });
            let stash = Img::new(QW2, QH2, |tx, ty| {
                let (x, y) = (c(tx), c(ty));
                let p = to(x, y, 0.0, -1.0);
                [(x - p[0]) / PW2 as f32, (y - p[1]) / PH2 as f32, near(x, y), 0.0]
            });
            let motion = Img::new(QW2, QH2, |tx, ty| {
                let (x, y) = (c(tx), c(ty));
                let p = to(x, y, 1.0, 0.0);
                // (Render texels: half the picture pixels.)
                [(p[0] - x) / 2.0, (p[1] - y) / 2.0, 0.0, 0.0]
            });
            let depth = Img::new(QW2, QH2, |tx, ty| [near(c(tx), c(ty)), 0.0, 0.0, 0.0]);
            let own = Img::new(QW2, QH2, |tx, ty| [near(c(tx), c(ty)), 0.0, 0.0, 0.0]);
            Path { n, stash, motion, depth, own }
        }
        fn inputs(&self, a: f32, flags: u32) -> Inputs<'_> {
            let mut c = Consts::plain([PW2, PH2], a, 0, flags);
            c.render_size = [QW2 as f32, QH2 as f32];
            c.motion_scale = [1.0 / QW2 as f32, 1.0 / QH2 as f32];
            Inputs { n: &self.n, fin: &self.n, stash: Some(&self.stash), next_motion: Some(&self.motion), next_depth: Some(&self.depth), n_depth: Some(&self.own), c, ..Default::default() }
        }
        /// Mean and largest source error (picture pixels) over the seen landings in the box, against `truth(x, y, a)`
        /// (where the surface at picture point (x, y) at time a was in N), and how many were seen.
        fn error(&self, a: f32, flags: u32, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, truth: &dyn Fn(f32, f32, f32) -> [f32; 2]) -> (f32, f32, usize) {
            let i = self.inputs(a, flags);
            let (mut sum, mut most, mut k) = (0.0f32, 0.0f32, 0usize);
            for y in ys {
                for x in xs.clone() {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let next = i.find_next_full([px / PW2 as f32, py / PH2 as f32]);
                    if !next.seen {
                        continue;
                    }
                    let t = truth(px, py, a);
                    let e = ((next.src[0] * PW2 as f32 - t[0]).powi(2) + (next.src[1] * PH2 as f32 - t[1]).powi(2)).sqrt();
                    sum += e;
                    most = most.max(e);
                    k += 1;
                }
            }
            (sum / k.max(1) as f32, most, k)
        }
    }

    const PATH_OFF: u32 = BASE | (flag::ALL & !flag::PATH);
    const PATH_ON: u32 = BASE | flag::ALL;

    /// The road ahead: the camera driving forward over flat ground (horizon 8 pixels above the picture, the vanishing
    /// point at x 64), DZ a frame. A ground point's screen place is exact perspective; N+1's motion, N's stash (N-1 to
    /// N) and both nearnesses (1 / distance) from it.
    const ROAD_K: f32 = 144.0;
    const ROAD_F: f32 = 72.0;
    const ROAD_DZ: f32 = 0.6;
    fn road_to(x: f32, y: f32, from: f32, t: f32) -> [f32; 2] {
        let z = ROAD_K / (y + 8.0);
        let side = (x - 64.0) * z / ROAD_F;
        let z2 = z - (t - from) * ROAD_DZ;
        [64.0 + ROAD_F * side / z2, ROAD_K / z2 - 8.0]
    }
    fn road_near(_: f32, y: f32) -> f32 {
        (y + 8.0) / ROAD_K
    }
    fn road_col(x: f32, y: f32) -> f32 {
        let z = ROAD_K / (y + 8.0);
        0.4 + 0.2 * ((x - 64.0) * z / ROAD_F * 3.0).sin() * (z * 4.0).cos()
    }

    #[test]
    fn the_road_ahead_is_spaced_by_nearness_in_slide_2() {
        let s = Path::of(&road_to, &road_near, &road_col);
        let truth = |x: f32, y: f32, a: f32| road_to(x, y, a, 0.0);
        for a in [0.25f32, 0.5, 0.75] {
            // (The near road, where it moves 8 to 16 pixels a frame and nears by 15 to 30 %.)
            let (mb, xb, kb) = s.error(a, PATH_OFF, 8..120, 36..60, &truth);
            let (ma, xa, ka) = s.error(a, PATH_ON, 8..120, 36..60, &truth);
            eprintln!("road ahead a {a}: source error mean {mb:.3} -> {ma:.3} px, largest {xb:.3} -> {xa:.3} px (seen {kb} -> {ka})");
            assert_eq!(kb, ka, "a {a}: PATH changes no verdict");
            assert!(kb > 1500, "a {a}: the road lands ({kb})");
            assert!(mb > 0.3, "a {a}: the straight line is off the road's path ({mb})");
            assert!(ma < 0.6 * mb, "a {a}: spaced by nearness ({mb} -> {ma})");
            assert!(xa < xb, "a {a}: the worst point nearer ({xb} -> {xa})");
            // (The far road, under a pixel a frame: as before within a hair.)
            let (fb, _, _) = s.error(a, PATH_OFF, 8..120, 2..12, &truth);
            let (fa, _, _) = s.error(a, PATH_ON, 8..120, 2..12, &truth);
            assert!(fa <= fb + 0.02, "a {a}: the far road no worse ({fb} -> {fa})");
        }
    }

    /// A turn: every point's motion N-1 -> N is (8, 0) render texels, N -> N+1 (8, 4): the path's acceleration (0, 4) a
    /// frame squared, one depth. The exact path from N: a b + a^2 c, b = (v0 + v1) / 2, c = (v1 - v0) / 2.
    fn turn() -> (Path, impl Fn(f32, f32, f32) -> [f32; 2]) {
        let (v0, v1) = ([16.0f32, 0.0], [16.0f32, 8.0]);
        let b = [(v0[0] + v1[0]) / 2.0, (v0[1] + v1[1]) / 2.0];
        let c = [(v1[0] - v0[0]) / 2.0, (v1[1] - v0[1]) / 2.0];
        // (From time `from` to t along the parabola through N-1, N and N+1.)
        let at = move |x: f32, y: f32, from: f32, t: f32| {
            let p = |s: f32| [s * b[0] + s * s * c[0], s * b[1] + s * s * c[1]];
            let (pf, pt) = (p(from), p(t));
            [x - pf[0] + pt[0], y - pf[1] + pt[1]]
        };
        let s = Path::of(&at, &|_, _| 0.3, &|x, y| 0.4 + 0.2 * (x * 0.37).sin() * (y * 0.29).cos());
        (s, move |x: f32, y: f32, a: f32| at(x, y, a, 0.0))
    }

    #[test]
    fn a_turn_is_curved_in_slide_2() {
        let (s, truth) = turn();
        for a in [0.25f32, 0.5, 0.75] {
            let (mb, _, kb) = s.error(a, PATH_OFF, 24..104, 16..48, &truth);
            let (ma, _, ka) = s.error(a, PATH_ON, 24..104, 16..48, &truth);
            eprintln!("turn a {a}: source error mean {mb:.3} -> {ma:.3} px (seen {kb} -> {ka})");
            assert_eq!(kb, ka, "a {a}: PATH changes no verdict");
            assert!(kb > 2000, "a {a}: the picture lands ({kb})");
            assert!(mb > 0.5, "a {a}: the straight line cuts the turn ({mb})");
            // (Only the part across the motion is taken: the part along it is the pace's, which an uneven pace fakes.)
            assert!(ma < 0.6 * mb, "a {a}: curved ({mb} -> {ma})");
        }
    }

    #[test]
    fn path_leaves_a_still_view_and_an_even_straight_move_byte_for_byte() {
        // (Still: no motion anywhere, the depths different.)
        let still = Path::of(&|x, y, _, _| [x, y], &|x, _| 0.1 + x / 256.0, &|x, y| 0.4 + 0.2 * (x * 0.37).sin() * (y * 0.29).cos());
        // (An even straight pan at one depth: 6 render texels a frame both frames.)
        let pan = Path::of(&|x, y, from, t| [x + 12.0 * (t - from), y + 3.0 * (t - from)], &|_, _| 0.3, &|x, y| 0.4 + 0.2 * (x * 0.37).sin() * (y * 0.29).cos());
        for s in [&still, &pan] {
            for a in [0.25f32, 0.5, 0.75] {
                assert_eq!(s.inputs(a, PATH_ON).slide(), s.inputs(a, PATH_OFF).slide(), "a {a}");
            }
        }
        // (And never at a = 0 or 1 (the real frames' places), nor past them.)
        let r = Path::of(&road_to, &road_near, &road_col);
        for a in [0.0f32, 1.0, 1.25] {
            assert_eq!(r.inputs(a, PATH_ON).slide(), r.inputs(a, PATH_OFF).slide(), "a {a}");
        }
    }

    #[test]
    fn path_pulls_no_still_subject_over_the_road_ahead() {
        // (The chase camera: a still subject (nearness 0.7, colour 1) over the road ahead's bottom middle, picture
        // x 48..80, y 40..60, at N-1, N and N+1 alike.)
        let inside = |x: f32, y: f32| (48.0..80.0).contains(&x) && (40.0..60.0).contains(&y);
        let to = |x: f32, y: f32, from: f32, t: f32| if inside(x, y) { [x, y] } else { road_to(x, y, from, t) };
        let near = |x: f32, y: f32| if inside(x, y) { 0.7 } else { road_near(x, y) };
        let col = |x: f32, y: f32| if inside(x, y) { 1.0 } else { road_col(x, y) };
        let s = Path::of(&to, &near, &col);
        for a in [0.25f32, 0.5, 0.75] {
            let count = |flags: u32| {
                let img = s.inputs(a, flags).slide();
                let (mut out, mut lost) = (0, 0);
                for y in 30..64 {
                    for x in 30..98 {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let v = img.at(x, y)[0];
                        let clear = (-1..=1).all(|d| !inside(px + d as f32, py) && !inside(px, py + d as f32));
                        if clear && v > 0.8 {
                            out += 1;
                        }
                        if (-2..=2).all(|d| inside(px + d as f32, py) && inside(px, py + d as f32)) && v < 0.95 {
                            lost += 1;
                        }
                    }
                }
                (out, lost)
            };
            let (b, f) = (count(PATH_OFF), count(PATH_ON));
            eprintln!("subject over the road ahead a {a}: (subject on the road, road in the subject) {b:?} -> {f:?}");
            assert!(f.0 <= b.0 && f.1 <= b.1, "a {a}: PATH pulled one side over the other ({b:?} -> {f:?})");
            assert_eq!(f.1, 0, "a {a}: the subject whole");
        }
    }

    // ---- NEXT (`nextstash`, plan #3 of research/lookahead/gdfg-for-mudvision.md): N+1's early motion and depth through
    // GDFG's own stash pass (`twin::gdfg_stash`, as `inputs::record_copy` makes it), mode 0 landing on that. Each test
    // measures STEADY off (50443946's mode 0), NEXT alone, the default set (`ALL`, 50443946's default) and the set with
    // NEXT, and the set with NEXT less the parts NEXT might stand in for (DIL, ACROSS, NEEDLE, HALO).

    const NX: u32 = flag::NEXT;
    const ALL_NX: u32 = flag::ALL | flag::NEXT;

    /// The power line of `a_thin_wire_stays_whole_in_the_slides`: N+1's stash holds the wire whole (its 3 x 3 nearest),
    /// so NEXT alone lands on it in every column; DIL and ACROSS add nothing on top.
    #[test]
    fn next_alone_keeps_a_thin_wire_whole() {
        for pan in [0.0, 1.0] {
            let s = wire(pan);
            let lost = |f: u32| wire_lost(&s.slide(0.75, BASE | f));
            let (off, next, all, both, no_dil) = (lost(0), lost(NX), lost(flag::ALL), lost(ALL_NX), lost(ALL_NX & !flag::DIL & !flag::ACROSS));
            eprintln!("NEXT wire pan {pan}: lost off {off}, NEXT alone {next}, ALL {all}, ALL+NEXT {both}, ALL+NEXT without DIL and ACROSS {no_dil} of 40");
            assert!(off >= 15, "the scene shows the dashes: {off}");
            assert_eq!((next, both, no_dil), (0, 0, 0));
            // (No sky pixel turned dark: the wire's dilated texels carry the sky beside it, N's sky.)
            let n = s.slide(0.75, BASE | NX);
            let dark = (4..W - 4).flat_map(|x| (0..H).map(move |y| (x, y))).filter(|&(x, y)| y != 11 && n.at(x, y)[0] < 0.85).count();
            assert_eq!(dark, 0);
        }
    }

    /// The diagonal drop wires of `a_diagonal_drop_wire_under_parallax_stays_whole`, every scene and slide time: the
    /// gaps in the wire and the road wrong beside it (within 2 pixels of its edge) and past it, summed per flag set.
    #[test]
    fn next_against_the_drop_wires() {
        let sets = [("off", 0), ("NEXT", NX), ("ALL", flag::ALL), ("ALL+NEXT", ALL_NX), ("ALL+NEXT-ACROSS", ALL_NX & !flag::ACROSS), ("ALL+NEXT-DIL-ACROSS", ALL_NX & !flag::DIL & !flag::ACROSS)];
        let mut sums = [[0usize; 3]; 6];
        for vw in [3.0f32, 2.0] {
            for slope in [0.5f32, 0.3, 1.5] {
                for y0 in [4.0f32, 4.5, 5.0, 5.5] {
                    let w = Drop { vw, slope, y0: if slope > 1.0 { y0 - 20.0 } else { y0 } };
                    let s = w.scene();
                    for a in [0.25f32, 0.5, 0.75] {
                        let truth = w.picture(a);
                        for (k, (_, f)) in sets.iter().enumerate() {
                            let img = s.slide(a, BASE | f);
                            sums[k][0] += w.gaps(&img, &truth, a).0;
                            sums[k][1] += w.road_wrong(&img, &truth, a, 0.0, 2.0);
                            sums[k][2] += w.road_wrong(&img, &truth, a, 2.0, 99.0);
                        }
                    }
                }
            }
        }
        for (k, (name, _)) in sets.iter().enumerate() {
            eprintln!("NEXT drop wires {name}: gaps {}, road wrong within 2 px {}, past {}", sums[k][0], sums[k][1], sums[k][2]);
        }
        let [off, next, all, both, no_across, no_dil] = sums;
        assert!(off[0] > 0 && all[0] < off[0], "the scenes show the gaps: {off:?} -> {all:?}");
        // (NEXT alone closes the gaps ACROSS closes, and ACROSS and DIL add nothing on top of it.)
        assert!(next[0] <= all[0] && both[0] <= all[0], "{all:?} -> {next:?} / {both:?}");
        assert_eq!((no_across[0], no_dil[0]), (both[0], both[0]));
    }

    /// The pine needles of `pine_needles_over_sand_keep_no_sand_dots`: (dots, inner dots, needle pasted on the sand)
    /// summed per flag set.
    #[test]
    fn next_against_the_pine_needles() {
        let sets = [("off", 0), ("NEXT", NX), ("ALL", flag::ALL), ("ALL+NEXT", ALL_NX), ("ALL+NEXT-NEEDLE", ALL_NX & !flag::NEEDLE), ("ALL-NEEDLE", flag::ALL & !flag::NEEDLE)];
        let mut sums = [[0usize; 3]; 6];
        for v in [2.0f32, 3.0, 4.0, 5.0] {
            for wpx in [2.0f32, 4.0] {
                for class in [0.0f32, 8.0] {
                    let (h, at) = needles(v, wpx, class, true);
                    let (w, _) = needles(v, wpx, class, false);
                    for a in [0.25f32, 0.5, 0.75] {
                        for (k, (_, f)) in sets.iter().enumerate() {
                            let (hs, ws) = (h.slide(a, BASE | f), w.slide(a, BASE | f));
                            let ((d, g), (i, _)) = (puncture_dots(&hs, &ws, &at, a, false), puncture_dots(&hs, &ws, &at, a, true));
                            sums[k][0] += d;
                            sums[k][1] += i;
                            sums[k][2] += g;
                        }
                    }
                }
            }
        }
        for (k, (name, _)) in sets.iter().enumerate() {
            eprintln!("NEXT needles {name}: dots {}, inner dots {}, needle on the sand {}", sums[k][0], sums[k][1], sums[k][2]);
        }
        let [off, next, all, both, _, no_needle] = sums;
        assert!(no_needle[0] > all[0], "the scene shows the dots without NEEDLE: {no_needle:?} -> {all:?}");
        // (NEXT alone takes most of the punctures away: N+1's stash closes a hole of 1 texel; ALL with it no worse.)
        assert!(next[0] * 3 <= off[0].max(1) * 2, "{off:?} -> {next:?}");
        assert!(both[0] <= all[0] && both[1] <= all[1], "{all:?} -> {both:?}");
    }

    /// The treetop of `a_treetop_against_the_sky_has_no_halo_in_slide_2`: sky pixels wrong over the canopy per flag set.
    #[test]
    fn next_against_the_treetop_halo() {
        let t = treetop();
        let sets = [("off", 0), ("NEXT", NX), ("ALL", flag::ALL), ("ALL+NEXT", ALL_NX), ("ALL+NEXT-HALO", ALL_NX & !flag::HALO), ("ALL-HALO-CHASE", flag::ALL & !flag::HALO & !flag::CHASE)];
        let mut sums = [0usize; 6];
        for a in [0.25f32, 0.5, 0.75] {
            for (k, (_, f)) in sets.iter().enumerate() {
                sums[k] += sky_wrong(&t.slide(a, BASE | f), a).0;
            }
        }
        for (k, (name, _)) in sets.iter().enumerate() {
            eprintln!("NEXT treetop {name}: sky wrong {}", sums[k]);
        }
        let [_, _, all, both, _, no_halo] = sums;
        assert!(no_halo > all, "the scene shows the halo without HALO: {no_halo} -> {all}");
        assert!(both <= all, "{all} -> {both}");
    }

    /// A thin limb (an arm, 2 picture pixels: one render texel) swinging right 3 texels a frame over a still textured
    /// floor; N's stash has it dilated (GDFG's 3 x 3), N+1's raw depth only on every other row (the jitter missed it on
    /// the rest). (Limb pixels lost to the floor where the limb is at a, floor pixels the limb's colour where it is not.)
    fn limb_scene() -> (Scene, impl Fn(f32, f32, f32) -> bool) {
        const VEL: f32 = 3.0;
        let on = |x: f32, y: f32, t: f32| (4.0..20.0).contains(&y) && (16.0..18.0).contains(&(x - 2.0 * VEL * t));
        let n = Img::new(W, H, |x, y| {
            let v = if on(x as f32 + 0.5, y as f32 + 0.5, 0.0) { 0.05 } else { road(x as f32 + 0.5) + 0.3 };
            [v, v, v, 1.0]
        });
        let raw = |tx: i32, ty: i32, t: f32| on((tx * 2 + 1) as f32, (ty * 2 + 1) as f32, t);
        let stash = Img::new(RW, RH, |tx, ty| {
            let hit = (-1..=1).any(|dx| (-1..=1).any(|dy| raw(tx as i32 + dx, ty as i32 + dy, 0.0)));
            if hit { [VEL / RW as f32, 0.0, 0.6, 0.0] } else { [0.0, 0.0, 0.1, 0.0] }
        });
        let seen = |tx: i32, ty: i32| raw(tx, ty, 1.0) && ty % 2 == 0;
        let motion = Img::new(RW, RH, |tx, ty| if seen(tx as i32, ty as i32) { [-VEL, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(RW, RH, |tx, ty| [if seen(tx as i32, ty as i32) { 0.6 } else { 0.1 }, 0.0, 0.0, 0.0]);
        (Scene { n, stash, motion, depth, n_depth: None }, on)
    }

    #[test]
    fn next_against_a_thin_limb() {
        let (s, on) = limb_scene();
        let sets = [("off", 0), ("NEXT", NX), ("ALL", flag::ALL), ("ALL+NEXT", ALL_NX), ("ALL+NEXT-DIL-ACROSS", ALL_NX & !flag::DIL & !flag::ACROSS)];
        let mut sums = [[0usize; 2]; 5];
        for a in [0.25f32, 0.5, 0.75] {
            for (k, (_, f)) in sets.iter().enumerate() {
                let img = s.slide(a, BASE | f);
                for y in 2..H - 2 {
                    for x in 4..W - 4 {
                        let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                        let c = img.at(x, y)[0];
                        if on(xc, yc, a) && c > 0.15 {
                            sums[k][0] += 1;
                        }
                        // (Floor not next to the limb's edge: the resample's softening there is no copy.)
                        if !on(xc, yc, a) && !on(xc - 1.0, yc, a) && !on(xc + 1.0, yc, a) && c < 0.12 {
                            sums[k][1] += 1;
                        }
                    }
                }
            }
        }
        for (k, (name, _)) in sets.iter().enumerate() {
            eprintln!("NEXT thin limb {name}: limb lost {}, limb copied on the floor {}", sums[k][0], sums[k][1]);
        }
        let [off, next, all, both, _] = sums;
        assert!(off[0] > 0, "the scene shows the limb in dashes: {off:?}");
        assert!(next[0] <= off[0] && both[0] <= all[0], "{off:?} -> {next:?}; {all:?} -> {both:?}");
    }

    /// Why NEXT is not in `ALL`: review 1's still pole beside where a car was. N+1's stash dilates the pole over the
    /// road the car uncovered, the covered test then finds N's stash (the pole, its own 3 x 3) as near and calls the road
    /// seen: N's car pasted in a band beside the pole, the band `a_car_that_left_a_still_pole_leaves_no_band_beside_it`
    /// keeps out (N+1's raw texels).
    #[test]
    fn next_brings_back_the_band_beside_a_still_pole() {
        let layers = [
            Layer { near: 0.1, vel: 0.0, span: None, tex: road },
            Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
            Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
        ];
        let s = layered(&layers);
        let band = |img: &Img| (20..24).filter(|&x| img.at(x, 12)[0] > 0.8).count();
        for a in [0.5f32, 0.75] {
            let (all, both) = (band(&s.slide(a, BASE | flag::ALL)), band(&s.slide(a, BASE | ALL_NX)));
            eprintln!("NEXT left pole a {a}: car pixels in the band ALL {all}, ALL+NEXT {both} of 4");
            assert_eq!(all, 0);
            if a == 0.5 {
                assert!(both > 0, "the band is back with NEXT: if this fails NEXT may go into ALL");
            }
        }
    }

    /// The guarded scenes' "after" counts with NEXT added to `ALL` (what a default-on NEXT would change): a moving
    /// car's window, a fast car's tyre band and a classed car's rear: none comes back.
    #[test]
    fn next_against_the_guarded_scenes() {
        let g = glass_car();
        let (mut win, mut tyre, mut rear) = ([0usize; 2], [0usize; 2], [0usize; 2]);
        for a in [0.25f32, 0.5, 0.75] {
            win[0] += window_wrong(&g.slide(a, BASE | flag::ALL), a).0;
            win[1] += window_wrong(&g.slide(a, BASE | ALL_NX), a).0;
        }
        let t = 0.102f32;
        let tyres = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: t, vel: -6.0, span: Some((20.0, 32.0)), tex: car }];
        let ts = layered(&tyres);
        let cars = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car }];
        let mut cs = layered(&cars);
        cs.stash = Img::new(RW, RH, |x, y| {
            let mut v = cs.stash.at(x, y);
            if v[2] == 0.3 {
                v[3] = 8.0;
            }
            v
        });
        for a in [0.5f32, 0.75] {
            for (k, f) in [flag::ALL, ALL_NX].into_iter().enumerate() {
                let from = (32.0 - 12.0 * a).ceil() as u32;
                let img = ts.slide(a, BASE | f);
                tyre[k] += (from..32).filter(|&x| img.at(x, 12)[0] > 0.8).count();
                let from = (24.0 - 8.0 * a).ceil() as u32;
                let img = cs.slide(a, BASE | f);
                rear[k] += (from..24).filter(|&x| img.at(x, 12)[0] > 0.8).count();
            }
        }
        eprintln!("NEXT guarded: window wrong ALL {}, ALL+NEXT {}; tyre smear {}, {}; classed car rear copy {}, {}", win[0], win[1], tyre[0], tyre[1], rear[0], rear[1]);
        assert_eq!((win[0], tyre[0], rear[0]), (0, 0, 0));
        assert_eq!((win[1], tyre[1], rear[1]), (0, 0, 0), "NEXT broke a guarded scene");
    }

    // ---- TILES (`CMAC_AMD_MUDVISION_TILES`, slide.rs, tiles.hlsl): GDFG's tiles over N+1's motion and depth, its
    // tile-maximum starts and wide search in mode 0, and x's tile's farthest surface as the background carried on.

    /// A fast thin bar (4 pixels wide, near 0.5, colour 1, classed or not) crossing a still textured wall (near 0.1) at
    /// `v` pixels a frame, from x0 in N.
    fn fast_bar(v: f32, x0: f32, class: f32) -> Made {
        let at = move |x: f32, _y: f32, t: f32| -> Vec<Sf> {
            let mut s = vec![Sf { near: 0.1, next: [0.0; 2], last: [0.0; 2], class: 0.0, col: 0.2 + 0.1 * (0.3 * x).sin() }];
            if (x0 + v * t..x0 + 4.0 + v * t).contains(&x) {
                s.push(Sf { near: 0.5, next: [v, 0.0], last: [v, 0.0], class, col: 1.0 });
            }
            s
        };
        Made::new(256, 16, &at, &|_, _, c| c)
    }

    /// Of a slide of [`fast_bar`] at a: (the bar's pixels at a not drawn bright, bright pixels off the bar at a).
    fn bar_wrong(s: &Img, v: f32, x0: f32, a: f32) -> (usize, usize) {
        let (mut missed, mut doubled) = (0, 0);
        for y in 0..s.h {
            for x in 0..s.w {
                let on = (x0 + v * a..x0 + 4.0 + v * a).contains(&(x as f32 + 0.5));
                let bright = s.at(x, y)[0] > 0.6;
                missed += usize::from(on && !bright);
                doubled += usize::from(!on && bright);
            }
        }
        (missed, doubled)
    }

    /// TILES' starts (GDFG's tile maxima and wide search, gdfg.hlsl:391-445), slide 2: a fast thin bar (a limb, a pole
    /// under a pan, a wire) moving 40 or 100 pixels a frame. No start of the seven had its motion (x's own and the
    /// points 8 pixels around are the wall's, N's own motion at x the wall's too), so every slide pixel landed on the
    /// wall: the bar gone from the slides (and so drawn at two places a cycle: N's and N+1's). The tiles' largest
    /// motion lands it; at 100 a frame, a quarter of the way, its N+1 place is three tiles off (past GDFG's 5 x 5 too):
    /// counted, not asked.
    #[test]
    fn a_fast_thin_bar_is_drawn_where_it_is_in_slide_2() {
        let mut rows = Vec::new();
        for (v, x0) in [(40.0f32, 100.0f32), (100.0, 60.0), (-40.0, 140.0)] {
            for class in [0.0f32, 8.0] {
                let m = fast_bar(v, x0, class);
                let on = fast_bar(v, x0, class).with_tiles(true);
                for a in [0.25f32, 0.5, 0.75] {
                    let before = bar_wrong(&m.slide(a, BASE | flag::ALL), v, x0, a);
                    let after = bar_wrong(&on.slide(a, BASE | flag::ALL), v, x0, a);
                    rows.push((v, class, a, before, after));
                    // (Within GDFG's reach: the N+1 place within two tiles of x's.)
                    let reach = ((x0 + 4.0 * 0.5 + v * a) / 32.0).floor() - ((x0 + 4.0 * 0.5 + v) / 32.0).floor();
                    if reach.abs() <= 2.0 {
                        assert_eq!(after, (0, 0), "v {v} class {class} a {a}: (missed, doubled) {after:?} (before {before:?})");
                    }
                    assert!(after.0 <= before.0 && after.1 <= before.1, "v {v} class {class} a {a}: worse {after:?} (before {before:?})");
                }
            }
        }
        eprintln!("fast bar (v, class, a, (missed, doubled) before, after): {rows:?}");
        assert!(rows.iter().all(|r| r.3.0 > 0), "the bar was missed before: {rows:?}");
    }

    /// A wide mover (60 pixels, every row, near 0.5) crossing a still textured wall at 24 pixels a frame, from 40 in N.
    fn wide_mover() -> Made {
        let at = |x: f32, _y: f32, t: f32| -> Vec<Sf> {
            let mut s = vec![Sf { near: 0.1, next: [0.0; 2], last: [0.0; 2], class: 0.0, col: wall(x) }];
            if (40.0 + 24.0 * t..100.0 + 24.0 * t).contains(&x) {
                s.push(Sf { near: 0.5, next: [24.0, 0.0], last: [24.0, 0.0], class: 0.0, col: 0.9 });
            }
            s
        };
        Made::new(192, 24, &at, &|_, _, c| c)
    }
    fn wall(x: f32) -> f32 {
        0.3 + 0.2 * (0.5 * x).sin()
    }

    /// TILES' background (GDFG's BACKFILL vb, gdfg.hlsl:636-646), slide 2: the wall ahead of a wide mover at a, which
    /// the mover covers in N+1 (nothing lands there; the wall carried on). The farthest of the 4 points 8 pixels around
    /// was the mover itself wherever both sides are under it in N+1 (a subject wider than 16 pixels), so the wall was
    /// carried at the mover's motion: shifted by a of it (6 pixels at a quarter). x's tile's farthest surface is the
    /// wall: in place. Of the band's pixels, those off the wall's truth by more than 0.05.
    #[test]
    fn the_wall_ahead_of_a_wide_mover_is_not_shifted_in_slide_2() {
        let (m, on) = (wide_mover(), wide_mover().with_tiles(true));
        let mut rows = Vec::new();
        for a in [0.25f32, 0.5, 0.75] {
            let count = |s: &Img| {
                let (mut wrong, mut k) = (0, 0);
                for y in 0..s.h {
                    for x in 0..s.w {
                        let xc = x as f32 + 0.5;
                        if (100.0 + 24.0 * a..124.0).contains(&xc) {
                            k += 1;
                            wrong += usize::from((s.at(x, y)[0] - wall(xc)).abs() > 0.05);
                        }
                    }
                }
                (wrong, k)
            };
            let (before, after) = (count(&m.slide(a, BASE | flag::ALL)), count(&on.slide(a, BASE | flag::ALL)));
            rows.push((a, before, after));
            assert_eq!(after.0, 0, "a {a}: the wall shifted {after:?} (before {before:?})");
        }
        eprintln!("wide mover's band (a, (wrong, band) before, after): {rows:?}");
        assert!(rows.iter().any(|r| r.1.0 > 0), "the wall was shifted before: {rows:?}");
    }

    /// TILES leave a still view and a uniform pan byte for byte (every tile start is x's own motion or none, and the
    /// tile's farthest surface moves as the 4 points around).
    #[test]
    fn tiles_leave_a_still_view_and_a_pan_as_they_were() {
        let box_at = |pan: f32| {
            move |x: f32, y: f32, _t: f32| -> Vec<Sf> {
                let mut s = vec![Sf { near: 0.1, next: [pan, 0.0], last: [pan, 0.0], class: 0.0, col: wall(x) + 0.1 * (0.7 * y).sin() }];
                if pan == 0.0 && (30.0..50.0).contains(&x) && (4.0..12.0).contains(&y) {
                    s.push(Sf { near: 0.5, next: [0.0; 2], last: [0.0; 2], class: 8.0, col: 0.9 });
                }
                s
            }
        };
        for pan in [0.0f32, 8.0, -12.0] {
            let f = box_at(pan);
            let m = Made::new(96, 24, &f, &|_, _, c| c);
            let on = Made::new(96, 24, &f, &|_, _, c| c).with_tiles(true);
            for a in [0.25f32, 0.5, 0.75] {
                for flags in [0, flag::ALL] {
                    assert_eq!(m.slide(a, BASE | flags), on.slide(a, BASE | flags), "pan {pan} a {a} flags {flags:#x}");
                }
            }
        }
    }

    /// TILES keep batch 1's chase-camera fixes: no band pixel takes the car's colour, no tailgate below it.
    #[test]
    fn tiles_keep_the_chase_band_and_tailgate_fixes() {
        let mut rows = Vec::new();
        let mut scenes = Vec::new();
        for v in [12.0f32, 70.0, -12.0, -70.0] {
            scenes.push((Drive { w: 32, h: 160, car: [6.0, 26.0, if v > 0.0 { 30.0 } else { 90.0 }, if v > 0.0 { 60.0 } else { 120.0 }], near: 0.5, v, road_near: far_road }, 6..26));
        }
        for v in [8.0f32, 12.0] {
            scenes.push((Drive { w: 32, h: 120, car: [6.0, 26.0, 30.0, 60.0], near: 0.3, v, road_near: near_road }, 6..26));
        }
        for (d, cols) in &scenes {
            let m = (d.made(1.0).with_tiles(true), d.made(0.0).with_tiles(true));
            for a in [0.25f32, 0.5, 0.75] {
                let after = d.score(&m, a, flag::ALL, cols.clone());
                rows.push((d.v, a, after));
                assert_eq!(after.0, 0, "v {} a {a}: band pixels with the car's colour {after:?}", d.v);
            }
        }
        eprintln!("chase with tiles (v, a, (car colour, own, band)): {rows:?}");
    }

    /// TILES and the swinging arm (batch 1's CLASSMOVE scene; the ground at 60 a frame, so wide): no more doubled.
    #[test]
    fn tiles_double_no_more_of_a_swinging_arm() {
        let mut rows = Vec::new();
        for (next, last) in [(-10.0f32, -10.0f32), (-10.0, 10.0)] {
            let (m, k) = (limb(next, last, 1.0), limb(next, last, 0.0));
            let (mt, kt) = (limb(next, last, 1.0).with_tiles(true), limb(next, last, 0.0).with_tiles(true));
            for a in [0.25f32, 0.5, 0.75] {
                let count = |m: &Made, k: &Made| {
                    let (s, z) = (m.slide(a, BASE | flag::ALL), k.slide(a, BASE | flag::ALL));
                    let mut ghost = 0;
                    for y in 0..72u32 {
                        for x in 90..200u32 {
                            let xc = x as f32 + 0.5;
                            if !(100.0 + next * a..160.0 + next * a).contains(&xc) && s.at(x, y)[0] - z.at(x, y)[0] > 0.25 {
                                ghost += 1;
                            }
                        }
                    }
                    ghost
                };
                let (before, after) = (count(&m, &k), count(&mt, &kt));
                rows.push((next, last, a, before, after));
                assert!(after <= before, "next {next} last {last} a {a}: doubled {after} (before {before})");
            }
        }
        eprintln!("swinging arm with tiles (next, last, a, doubled before, after): {rows:?}");
    }

    // ---- TWOSIDED (GDFG's two-sided same-surface test, gdfg.hlsl 230-290 and 468-488; twosided.hlsl), 2026-12-31.

    use crate::fgcamera::Camera;
    use crate::gdfg::mudvision::twosided::bit as two;

    const GW: u32 = 64;
    const GH: u32 = 48;
    const GROUND_SKY: f32 = 0.8;

    /// A camera 1.5 over the ground (y 0) at (x, z), looking down -z turned `yaw`; reversed infinite depth (near 0.1:
    /// depth 0.1 / distance), as the title's.
    fn ground_cam(p: [f32; 3]) -> Camera {
        let (s, c) = p[2].sin_cos();
        Camera {
            position: [p[0], 1.5, p[1]],
            right: [c, 0.0, -s],
            up: [0.0, 1.0, 0.0],
            back: [s, 0.0, c],
            scale: [1.0, 1.5],
            offset: [0.0; 2],
            depth: [0.0, 0.1],
            viewport: [GW as f32, GH as f32],
        }
    }
    /// The ground point camera `c` sees at uv and its view distance; None: the sky.
    fn ground_hit(c: &Camera, uv: [f32; 2]) -> Option<([f32; 3], f32)> {
        let v = [(uv[0] * 2.0 - 1.0) / c.scale[0], (1.0 - uv[1] * 2.0) / c.scale[1], -1.0];
        let d: [f32; 3] = std::array::from_fn(|i| v[0] * c.right[i] + v[1] * c.up[i] + v[2] * c.back[i]);
        if d[1] > -1e-3 {
            return None;
        }
        let t = -c.position[1] / d[1];
        Some((std::array::from_fn(|i| c.position[i] + t * d[i]), t))
    }
    /// Where camera `c` sees the world point p: uv; None behind it.
    fn ground_seen(c: &Camera, p: [f32; 3]) -> Option<[f32; 2]> {
        let r: [f32; 3] = std::array::from_fn(|i| p[i] - c.position[i]);
        let dot = |a: [f32; 3]| a[0] * r[0] + a[1] * r[1] + a[2] * r[2];
        let b = [dot(c.right), dot(c.up), dot(c.back)];
        if b[2] >= -1e-6 {
            return None;
        }
        let ndc = [b[0] * c.scale[0] / -b[2], b[1] * c.scale[1] / -b[2]];
        Some([ndc[0] * 0.5 + 0.5, 0.5 - ndc[1] * 0.5])
    }
    fn ground_col(p: [f32; 3]) -> f32 {
        0.4 + 0.2 * (3.1 * p[0]).sin() + 0.2 * (2.3 * p[2]).sin()
    }

    /// A drive over textured ground with real cameras: N-1, N and N+1 at `at` (x, z, yaw), the picture and the
    /// render grid GW x GH. N's picture the ground's colour at each pixel centre; N's stash the nearest of its 3 x 3
    /// (GDFG's) with its motion N-1 -> N; N+1's motion (to N) and depth, and N's own depth, raw. Depth larger near.
    struct Ground {
        n: Img,
        stash: Img,
        motion: Img,
        depth: Img,
        own: Img,
        at: [[f32; 3]; 3],
    }

    fn ground(at: [[f32; 3]; 3]) -> Ground {
        let cams = at.map(ground_cam);
        let uv = |x: i32, y: i32| [(x.clamp(0, GW as i32 - 1) as f32 + 0.5) / GW as f32, (y.clamp(0, GH as i32 - 1) as f32 + 0.5) / GH as f32];
        let near = |h: Option<([f32; 3], f32)>| h.map_or(0.0, |(_, t)| 0.1 / t);
        let n = Img::new(GW, GH, |x, y| {
            let v = ground_hit(&cams[1], uv(x as i32, y as i32)).map_or(GROUND_SKY, |(p, _)| ground_col(p));
            [v, v, v, 1.0]
        });
        let stash = Img::new(GW, GH, |x, y| {
            let mut best = ground_hit(&cams[1], uv(x as i32, y as i32));
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let h = ground_hit(&cams[1], uv(x as i32 + dx, y as i32 + dy));
                    if near(h) > near(best) {
                        best = h;
                    }
                }
            }
            match best {
                Some((p, t)) => {
                    let (now, last) = (ground_seen(&cams[1], p).unwrap(), ground_seen(&cams[0], p));
                    let v = last.map_or([0.0; 2], |l| [now[0] - l[0], now[1] - l[1]]);
                    [v[0], v[1], 0.1 / t, 0.0]
                }
                None => [0.0; 4],
            }
        });
        let motion = Img::new(GW, GH, |x, y| {
            let u = uv(x as i32, y as i32);
            match ground_hit(&cams[2], u).and_then(|(p, _)| ground_seen(&cams[1], p)) {
                Some(w) => [(w[0] - u[0]) * GW as f32, (w[1] - u[1]) * GH as f32, 0.0, 0.0],
                None => [0.0; 4],
            }
        });
        let depth = Img::new(GW, GH, |x, y| [near(ground_hit(&cams[2], uv(x as i32, y as i32))), 0.0, 0.0, 0.0]);
        let own = Img::new(GW, GH, |x, y| [near(ground_hit(&cams[1], uv(x as i32, y as i32))), 0.0, 0.0, 0.0]);
        Ground { n, stash, motion, depth, own, at }
    }

    impl Ground {
        /// Slide 2's picture at a with `flags` and STEADY2 `steady2` (with its CAM bit, N+1 -> N's matrix as
        /// `twosided::camera_of` makes it). A steady drive: no STEP ratio (slide.rs drops the bit).
        fn slide(&self, a: f32, flags: u32, steady2: u32) -> Img {
            self.slide_of(&self.stash, a, flags, steady2)
        }
        fn inputs<'a>(&'a self, stash: &'a Img, a: f32, flags: u32, steady2: u32) -> Inputs<'a> {
            let mut c = Consts::plain([GW, GH], a, 0, BASE | (flags & !flag::STEP));
            if steady2 & two::CAM != 0 {
                let [_, this, next] = self.at.map(ground_cam);
                let m = crate::gdfg::mudvision::slide1::depth_reprojection(&next, &this).expect("cameras");
                c.cam_override = crate::gdfg::mudvision::twosided::pack_camera(true, Some(m), None).1.expect("matrix");
            }
            c.steady2 = steady2;
            Inputs { n: &self.n, fin: &self.n, stash: Some(stash), next_motion: Some(&self.motion), next_depth: Some(&self.depth), n_depth: Some(&self.own), c, ..Default::default() }
        }
        fn slide_of(&self, stash: &Img, a: f32, flags: u32, steady2: u32) -> Img {
            self.inputs(stash, a, flags, steady2).slide()
        }
        /// Ground pixels of the slide at a off the reference by more than 0.02, of those whose landing N's picture shows
        /// (its point in N 2 pixels in): (wrong, counted). The reference is the same slide with no landing covered (N's
        /// stash as far as the sky): the open ground hides nothing, so each landing is its own surface in N, and only a
        /// covered verdict (a wrong source) counts, not the method's own straight-line path.
        fn wrong(&self, s: &Img, a: f32) -> (usize, usize) {
            let open = Img::new(GW, GH, |x, y| {
                let v = self.stash.at(x, y);
                [v[0], v[1], 0.0, v[3]]
            });
            let i = self.inputs(&open, a, flag::ALL & !flag::MOTION, 0);
            let reference = i.slide();
            let m = [2.0 / GW as f32, 2.0 / GH as f32];
            let (mut bad, mut k) = (0, 0);
            for y in 0..GH {
                for x in 4..GW - 4 {
                    let n = i.find_next_full([(x as f32 + 0.5) / GW as f32, (y as f32 + 0.5) / GH as f32]);
                    let q = n.src;
                    if !n.seen || n.n1 <= 0.0 || q[0] < m[0] || q[1] < m[1] || q[0] > 1.0 - m[0] || q[1] > 1.0 - m[1] {
                        continue;
                    }
                    k += 1;
                    if (s.at(x, y)[0] - reference.at(x, y)[0]).abs() > 0.02 {
                        bad += 1;
                    }
                }
            }
            (bad, k)
        }
    }

    /// The cameras of a straight drive at `v` metres a frame (backward when positive: the camera recedes from the
    /// ground it looks at, a reverse or a rear view), turning `turn` radians a frame.
    fn drive_at(v: f32, turn: f32) -> [[f32; 3]; 3] {
        [[0.0, -v, -turn], [0.0, 0.0, 0.0], [0.0, v, turn]]
    }

    /// (a) cam_same, slide 2: a camera backing away from the ground it looks at (0.6 and 1.0 m a frame). Under about
    /// 6 m the ground is over 10 % nearer in N than at its N+1 landing: the one-sided test calls it covered, STILL
    /// (its motion changes over 8 pixels and from N-1 -> N to N -> N+1) and the rest let it through, and CHASE took a
    /// point at the landing's depth along its motion line: the ground 0.6 m on, pasted in a band. With the cameras
    /// the two-sided test knows the ground is itself (the depth they give it, within 4 %): seen, carried as it is.
    /// Without them (`nocam`) the 12 % rule is no better than the one-sided one.
    #[test]
    fn a_backing_camera_carries_the_ground_as_itself_in_slide_2() {
        let mut rows = Vec::new();
        for (v, turn) in [(0.6f32, 0.0f32), (1.0, 0.0), (0.6, 0.01)] {
            let g = ground(drive_at(v, turn));
            for a in [0.25f32, 0.5, 0.75] {
                let before = g.wrong(&g.slide(a, flag::ALL, 0), a);
                let nocam = g.wrong(&g.slide(a, flag::ALL, two::ON), a);
                let after = g.wrong(&g.slide(a, flag::ALL, two::ON | two::CAM), a);
                rows.push((v, turn, a, before, nocam, after));
            }
        }
        eprintln!("backing (v, turn, a, (wrong, counted) before, nocam, after): {rows:?}");
        for &(v, turn, a, before, _, after) in &rows {
            assert!(after.0 * 50 <= after.1, "v {v} turn {turn} a {a}: {after:?} (before {before:?})");
            assert!(after.0 <= before.0, "v {v} turn {turn} a {a}: worse {after:?} > {before:?}");
        }
        assert!(rows.iter().all(|r| r.3.0 * 10 > r.3.1), "the band before: {rows:?}");
    }

    /// cam_same, slide 2: driving forward (the ground nearing the camera, over 12 % a frame below about 6 m) the
    /// two-sided test leaves the ground as the one-sided one did: seen, carried as itself, with the cameras or
    /// without them.
    #[test]
    fn a_forward_drive_keeps_the_ground_with_or_without_the_cameras() {
        let mut rows = Vec::new();
        for (v, turn) in [(-0.6f32, 0.0f32), (-1.0, 0.0), (-0.6, 0.01)] {
            let g = ground(drive_at(v, turn));
            for a in [0.25f32, 0.5, 0.75] {
                let before = g.wrong(&g.slide(a, flag::ALL, 0), a);
                let nocam = g.wrong(&g.slide(a, flag::ALL, two::ON), a);
                let after = g.wrong(&g.slide(a, flag::ALL, two::ON | two::CAM), a);
                rows.push((v, turn, a, before, nocam, after));
            }
        }
        eprintln!("forward (v, turn, a, (wrong, counted) before, nocam, after): {rows:?}");
        for &(v, turn, a, before, nocam, after) in &rows {
            assert!(after.0 <= before.0 && nocam.0 <= before.0, "v {v} turn {turn} a {a}: {before:?} {nocam:?} {after:?}");
        }
    }

    /// Every scene test above with TWOSIDED on beside all of STEADY's parts (`twin::with_two`; NEEDLE's keep test, one part
    /// off against on, `with_two_everywhere`; the slides that show
    /// the problem before, with fewer parts, as they were): each still holds.
    #[test]
    fn every_steady_scene_holds_with_twosided_on() {
        let tests: [(&str, fn()); 44] = [
            ("wire", a_thin_wire_stays_whole_in_the_slides),
            ("water", water_moves_with_its_surface_not_pasted_from_around),
            ("fast box", a_fast_box_keeps_its_soft_edges_and_leaves_no_ghost),
            ("mover reveals", a_mover_still_reveals_the_floor_with_every_part_on),
            ("detail", the_slides_keep_the_real_frames_detail),
            ("whole pixel", a_whole_pixel_move_is_left_as_it_was),
            ("left pole", a_car_that_left_a_still_pole_leaves_no_band_beside_it),
            ("thick pole", under_parallax_the_wall_beside_a_thick_pole_moves_as_the_wall),
            ("thin pole", under_parallax_the_wall_beside_a_thin_pole_moves_as_the_wall),
            ("wire side", a_wire_on_the_grids_side_is_thin),
            ("road ahead", the_road_ahead_of_a_fast_car_is_not_torn),
            ("masks water", what_the_masks_call_water_is_never_revealed),
            ("masks mover", with_the_masks_an_unmasked_mover_still_reveals),
            ("car rear", a_car_leaves_no_copy_of_its_rear_behind_it),
            ("window", a_moving_cars_window_stays_its_window),
            ("own wire", with_ns_own_depth_a_thin_wire_stays_whole),
            ("own water", with_ns_own_depth_water_moves_with_its_surface),
            ("own fast box", with_ns_own_depth_a_fast_box_leaves_no_ghost),
            ("own layered", with_ns_own_depth_the_layered_scenes_hold),
            ("receding", a_receding_classed_car_keeps_its_own_pixels),
            ("treetop", a_treetop_against_the_sky_has_no_halo_in_slide_2),
            ("leaf gaps", leaf_gaps_over_a_moving_road_take_the_road_beside_them),
            ("starting off", a_classed_car_starting_off_leaves_no_copy_of_its_rear),
            ("tyre band", a_fast_cars_low_tyre_band_leaves_no_smear_on_the_road),
            ("surface guard", a_slightly_nearer_surface_moving_with_the_road_is_never_covered),
            ("drop wire", a_diagonal_drop_wire_under_parallax_stays_whole),
            ("far car", a_far_car_driving_away_leaves_no_copy_of_its_rear),
            ("uneven pace", a_receding_car_at_an_uneven_pace_is_not_shredded),
            ("bush", a_bush_beside_the_road_under_parallax_has_no_far_speckles),
            ("canopy billboard", a_lit_canopy_against_a_bright_billboard_has_no_billboard_speckles),
            ("surface keeps", surface_keeps_the_reveals_that_find_the_landed_surface),
            ("still canopy", a_still_canopy_against_the_sky_has_no_sky_dots),
            ("car roof", a_car_roof_against_a_bright_wall_in_a_pan_has_no_chips),
            ("stay keeps", stay_keeps_every_reveal_of_a_mover),
            ("chase T1", a_chased_cars_rear_road_never_runs_back_in_slide_2),
            ("chase T2", chase_leaves_the_still_views_movers_in_slide_2),
            ("chase T3", chase_pastes_no_more_ground_between_needles),
            ("needles", pine_needles_over_sand_keep_no_sand_dots),
            ("needle keeps", needle_keeps_every_reveal_of_a_mover),
            ("chase band", a_chased_cars_band_never_takes_the_cars_colour_in_slide_2),
            ("tailgate", a_chased_cars_tailgate_is_not_pasted_below_it_in_slide_2),
            ("still view", the_ported_rules_leave_the_still_view_as_it_was),
            ("arm", a_swinging_arm_is_not_drawn_where_it_used_to_be_in_slide_2),
            ("backing", a_backing_camera_carries_the_ground_as_itself_in_slide_2),
        ];
        let mut failed = Vec::new();
        for (name, t) in tests {
            // (A test that holds a slide equal with one part off: TWOSIDED on both sides, not only where every part is.)
            let both = |t: fn()| if name == "needle keeps" { twin::with_two_everywhere(two::ON, t) } else { twin::with_two(two::ON, t) };
            if std::panic::catch_unwind(|| both(t)).is_err() {
                failed.push(name);
            }
        }
        assert!(failed.is_empty(), "with TWOSIDED on these fail: {failed:?}");
    }

    /// Whether GLASS, HALO, BEHIND, REVEAL and STILL still change anything with TWOSIDED on (could it replace them?):
    /// over a set of the scenes above, slides 2 at a 0.25, 0.5, 0.75, the pixels (any channel off by over 0.02) that
    /// differ with the part off, without TWOSIDED and with it. A table in the test's output (measured, not judged).
    #[test]
    fn what_glass_halo_behind_reveal_and_still_still_change_with_twosided_on() {
        type Slide = Box<dyn Fn(f32, u32, bool) -> Img>;
        let twin_two = |two_on: bool, f: &dyn Fn() -> Img| if two_on { twin::with_two_everywhere(two::ON, f) } else { f() };
        let made_img = |m: &Made, a: f32, flags: u32| {
            Img::new(m.w, m.h, |x, y| {
                let v = m.at(x, y, a, BASE | flags);
                [v, v, v, 1.0]
            })
        };
        let classed_car = {
            let layers = [Layer { near: 0.1, vel: 0.0, span: None, tex: road }, Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car }];
            let mut s = layered(&layers);
            s.stash = Img::new(RW, RH, |x, y| {
                let mut v = s.stash.at(x, y);
                if v[2] == 0.3 {
                    v[3] = 8.0;
                }
                v
            });
            s
        };
        let left_pole = layered(&[
            Layer { near: 0.1, vel: 0.0, span: None, tex: road },
            Layer { near: 0.3, vel: -4.0, span: Some((16.0, 24.0)), tex: car },
            Layer { near: 0.5, vel: 0.0, span: Some((24.0, 28.0)), tex: pole },
        ]);
        let drive_band = Drive { w: 32, h: 160, car: [6.0, 26.0, 30.0, 60.0], near: 0.5, v: 12.0, road_near: far_road }.made(1.0);
        let drive_tail = Drive { w: 32, h: 120, car: [6.0, 26.0, 30.0, 60.0], near: 0.3, v: 8.0, road_near: near_road }.made(1.0);
        let arm = limb(-10.0, -10.0, 1.0);
        let backing = ground(drive_at(0.6, 0.0));
        let forward = ground(drive_at(-0.6, 0.0));
        let scenes: Vec<(&str, Slide)> = vec![
            ("wire pan 1", Box::new(move |a, f, t| twin_two(t, &|| wire(1.0).slide(a, BASE | f)))),
            ("water", Box::new(move |a, f, t| twin_two(t, &|| water(false).slide(a, BASE | f)))),
            ("fast box", Box::new(move |a, f, t| twin_two(t, &|| fast_box().scene.slide(a, BASE | f)))),
            ("glass car", Box::new(move |a, f, t| twin_two(t, &|| glass_car().slide(a, BASE | f)))),
            ("left pole", Box::new(move |a, f, t| twin_two(t, &|| left_pole.slide(a, BASE | f)))),
            ("classed car", Box::new(move |a, f, t| twin_two(t, &|| classed_car.slide(a, BASE | f)))),
            ("treetop", Box::new(move |a, f, t| twin_two(t, &|| treetop().slide(a, BASE | f)))),
            ("leaf gaps", Box::new(move |a, f, t| twin_two(t, &|| leaves().slide(a, BASE | f)))),
            ("chase band", Box::new(move |a, f, t| twin_two(t, &|| made_img(&drive_band, a, f)))),
            ("tailgate", Box::new(move |a, f, t| twin_two(t, &|| made_img(&drive_tail, a, f)))),
            ("swinging arm", Box::new(move |a, f, t| twin_two(t, &|| made_img(&arm, a, f)))),
            ("backing ground", Box::new(move |a, f, t| backing.slide(a, f, if t { two::ON | two::CAM } else { 0 }))),
            ("forward ground", Box::new(move |a, f, t| forward.slide(a, f, if t { two::ON | two::CAM } else { 0 }))),
        ];
        let parts = [("GLASS", flag::GLASS), ("HALO", flag::HALO), ("BEHIND", flag::BEHIND), ("REVEAL", flag::REVEAL), ("STILL", flag::STILL)];
        let differ_px = |p: &Img, q: &Img| p.px.iter().zip(&q.px).filter(|(u, v)| (0..3).any(|c| (u[c] - v[c]).abs() > 0.02)).count();
        let mut table = Vec::new();
        for (name, s) in &scenes {
            let mut row = Vec::new();
            for (part, b) in parts {
                let mut counts = [0usize; 2];
                for (k, t) in [false, true].into_iter().enumerate() {
                    for a in [0.25f32, 0.5, 0.75] {
                        counts[k] += differ_px(&s(a, flag::ALL, t), &s(a, flag::ALL & !b, t));
                    }
                }
                row.push((part, counts));
            }
            // (And what TWOSIDED itself changes in the scene.)
            let own: usize = [0.25f32, 0.5, 0.75].iter().map(|&a| differ_px(&s(a, flag::ALL, false), &s(a, flag::ALL, true))).sum();
            table.push((*name, row, own));
        }
        eprintln!("part changes (scene, [(part, [pixels without TWOSIDED, with it])], pixels TWOSIDED changes):");
        for r in &table {
            eprintln!("  {r:?}");
        }
        assert_eq!(table.len(), scenes.len());
    }
}
