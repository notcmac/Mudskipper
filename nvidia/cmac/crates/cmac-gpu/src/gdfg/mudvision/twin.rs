//! A CPU twin of the warp maths for the slide shader's tests (`slide.hlsl`; L30, used by L12, L13 and L27).
//! Test builds only (`mod.rs`: `#[cfg(test)] mod twin;`).
//!
//! What it mirrors, line for line in f32 (the HLSL of L12's `slide.hlsl`/`common.hlsl` as of the wave, 2026-12-29):
//! - the constants (`MvConst`, 62 words, matrices first, as their rows) and the flag bits;
//! - the helpers: point loads, a clamped bilinear `SampleLevel`, the Catmull-Rom `mv_cubic` from 9 bilinear taps,
//!   the stash's used share (`pad` as two unorm16), nearness of either depth, class and reactive level;
//! - `mv_find_next` (mode 0): x = q + (1 - a) m(q) by three fixed-point steps from seven starts (x's own motion,
//!   none, the motion 8 pixels to each side, and with the stash N's own motion at x turned back); of the starts
//!   that land (within a pixel and a twentieth of the step), the nearest N+1 surface; the colour from N at
//!   q + m(q); with N's stash, a landing that N had covered is revealed (N around at 4..32 pixels, else the
//!   background carried on). N+1's motion in shares is its texel times `motion_scale` (L12 note 2);
//! - `mv_find_own` (modes 1 and 2): x = q + a v(q), v N's stash motion or the camera override's for unclassed
//!   points;
//! - the per-pixel `slide`: the HUD rule (3 x 3 difference of N's final against its HUD-less picture past
//!   `ui_tol`), the input camera's uv offset (`mv_input_rotate`), fill, the classed-not-landed rule, the reactive
//!   pull, shadow, reflections (`mv_reflect`, mirrored here), then the HUD laid back.
//!
//! Fill and shadow are caller-given closures (their lanes test their own maths; with none given they are what an
//! unbound fragment gives: no fill, colour unchanged). The card comparison (`tests::the_twin_matches_the_card`)
//! runs the real joined shader and this twin on the same inputs. Hardware bilinear weights carry 8 bits of sub-texel precision; the twin's
//! are exact, so compare card output with a small tolerance (or at texel centres, where both are exact).
//!
//! Conventions: uv in shares of the picture, (0, 0) the top left corner; motion textures hold the title's
//! vectors, scaled by `motion_scale` to pixels of the render grid; N+1's motion is backward (N+1 to N).

// (A library for other lanes' tests: not every item has a caller in this file.)
#![allow(dead_code)]

/// `common.hlsl`'s `MV_FLAG_*`.
pub(crate) mod flag {
    pub const SHADOW: u32 = 1;
    pub const SHADOW_MASK: u32 = 2;
    pub const REFLECT: u32 = 4;
    pub const FILL: u32 = 8;
    pub const INPUT_CAM: u32 = 16;
    pub const INVERTED: u32 = 32;
    pub const HUDLESS: u32 = 64;
    pub const STASH: u32 = 128;
    pub const STASH_LOG: u32 = 256;
    pub const STASH_NEAR: u32 = 512;
    /// `follow.hlsl`'s.
    pub const FOLLOW: u32 = 1024;
    /// `steady.hlsl`'s (`steady::flag`).
    pub const STEADY_DIL: u32 = crate::gdfg::mudvision::steady::flag::DIL;
    pub const STEADY_STEP: u32 = crate::gdfg::mudvision::steady::flag::STEP;
    pub const STEADY_STAY: u32 = crate::gdfg::mudvision::steady::flag::STAY;
    pub const STEADY_SURFACE: u32 = crate::gdfg::mudvision::steady::flag::SURFACE;
    pub const STEADY_REACT: u32 = crate::gdfg::mudvision::steady::flag::REACT;
    pub const STEADY_STILL: u32 = crate::gdfg::mudvision::steady::flag::STILL;
    pub const STEADY_SHARP: u32 = crate::gdfg::mudvision::steady::flag::SHARP;
    pub const STEADY_MASKS: u32 = crate::gdfg::mudvision::steady::flag::MASKS;
    pub const STEADY_REVEAL: u32 = crate::gdfg::mudvision::steady::flag::REVEAL;
    pub const STEADY_GLASS: u32 = crate::gdfg::mudvision::steady::flag::GLASS;
    pub const STEADY_HALO: u32 = crate::gdfg::mudvision::steady::flag::HALO;
    pub const STEADY_GAPS: u32 = crate::gdfg::mudvision::steady::flag::GAPS;
    pub const STEADY_BEHIND: u32 = crate::gdfg::mudvision::steady::flag::BEHIND;
    pub const STEADY_ACROSS: u32 = crate::gdfg::mudvision::steady::flag::ACROSS;
    pub const STEADY_CHASE: u32 = crate::gdfg::mudvision::steady::flag::CHASE;
    pub const STEADY_NEEDLE: u32 = crate::gdfg::mudvision::steady::flag::NEEDLE;
    pub const STEADY_MOTION: u32 = crate::gdfg::mudvision::steady::flag::MOTION;
    pub const STEADY_GROUND: u32 = crate::gdfg::mudvision::steady::flag::GROUND;
    pub const STEADY_CLASSMOVE: u32 = crate::gdfg::mudvision::steady::flag::CLASSMOVE;
    pub const STEADY_PATH: u32 = crate::gdfg::mudvision::steady::flag::PATH;
    pub const STEADY_NEXT: u32 = crate::gdfg::mudvision::steady::flag::NEXT;
    /// STEADY2's (`steady::flag2`, in `stencil_mask`'s high bits: [`Consts::steady2`]).
    pub const STEADY2_CUTS: u32 = crate::gdfg::mudvision::steady::flag2::CUTS;
    pub const STEADY2_EDGEMOTION: u32 = crate::gdfg::mudvision::steady::flag2::EDGEMOTION;
    pub const STEADY2_CUTS_OWN: u32 = crate::gdfg::mudvision::steady::flag2::CUTS_OWN;
}

/// GDFG's `stash` pass (gdfg.hlsl, unchanged; depth as it is, no classes) over a frame's motion (title's vectors, times
/// `motion_scale` in shares) and raw depth at the render size: each texel the motion and depth of the nearest texel of
/// its 3 x 3 (the first in reading order on a tie, as the pass), the motion turned to "from the last frame" (xy), the
/// depth (z, 0 for NaN), w 1. What STEADY's NEXT binds at t15 for N+1 (`inputs::record_copy`).
pub(crate) fn gdfg_stash(motion: &Img, depth: &Img, motion_scale: [f32; 2], inverted: bool, log: bool) -> Img {
    let (w, h) = (depth.w, depth.h);
    Img::new(w, h, |x, y| {
        let (mut best, mut at) = (-3.4e38f32, [x as i32, y as i32]);
        for dy in -1..=1i32 {
            for dx in -1..=1i32 {
                let q = [(x as i32 + dx).clamp(0, w as i32 - 1), (y as i32 + dy).clamp(0, h as i32 - 1)];
                let d = depth.load(q)[0];
                let k = if inverted { d } else { -d };
                if k > best {
                    best = k;
                    at = q;
                }
            }
        }
        let m = motion.load(at);
        let v = finite_or_zero([-(m[0] * motion_scale[0]), -(m[1] * motion_scale[1])]);
        let d = depth.load(at)[0];
        let v = clamp_half(v);
        let z = if d.is_nan() { 0.0 } else { d };
        let z = if log { (if inverted { z } else { 1.0 - z }).max(1e-30).log2() } else { z };
        [v[0], v[1], z, 1.0]
    })
}

/// `cuts.hlsl`'s grid, same-surface share, failing share, points needed and mean-motion bound.
const CUTS_GRID: [u32; 2] = [32, 18];
const CUTS_SAME: f32 = 0.12;
const CUTS_FAIL: f32 = 0.6;
const CUTS_SEEN: f32 = 64.0;
const CUTS_MEAN: f32 = 0.25;

/// `steady.hlsl`'s `MV_STEADY_GROUND_SPEED` and `MV_STEADY_GROUND_COS`: GROUND's share of the ground's speed and the
/// cosine of the angle off its way (GDFG's edge-motion guard).
const STEADY_GROUND_SPEED: f32 = 0.35;
const STEADY_GROUND_COS: f32 = 0.7;
/// `steady.hlsl`'s `MV_STEADY_GROUND_REACH`: GROUND's 4 points around, this many output pixels off.
const STEADY_GROUND_REACH: f32 = 2.0;
/// `steady.hlsl`'s `MV_STEADY_MOTION_TEXELS`, `MV_STEADY_MOTION_SHARE`: MOTION's same motion
/// (GDFG's `same_motion`).
const STEADY_MOTION_TEXELS: f32 = 2.0;
const STEADY_MOTION_SHARE: f32 = 0.3;

/// `steady.hlsl`'s `MV_STEADY_HALO_SHARE`: HALO's motion tolerance, this share of the landing's motion (at least a texel).
const STEADY_HALO_SHARE: f32 = 0.15;
/// `steady.hlsl`'s `MV_STEADY_GAPS_TEXELS`: GAPS' sides looked for within this many texels, its rings as far.
const STEADY_GAPS_TEXELS: i32 = 3;
/// `steady.hlsl`'s `MV_STEADY_GAPS_MIN`: a landing moving less (texels) has no direction for GAPS.
const STEADY_GAPS_MIN: f32 = 0.5;

/// `steady.hlsl`'s `MV_STEADY_NEARER`: how much nearer N+1's nearest of 3 x 3 must be to be taken.
const STEADY_NEARER: f32 = 1.02;
/// `steady.hlsl`'s `MV_STEADY_STILL_TEXELS`: relative motion over a frame below which nothing was revealed.
const STEADY_STILL_TEXELS: f32 = 1.0;
/// `steady.hlsl`'s `MV_STEADY_SAME_TOL`: REVEAL's same mover, N's nearness at most this much over the landing's.
const STEADY_SAME_TOL: f32 = 0.3;
/// `steady.hlsl`'s `MV_STEADY_MOVER_NEARER` and `MV_STEADY_BEHIND_SHARE`: BEHIND's other mover.
const STEADY_MOVER_NEARER: f32 = 0.01;
const STEADY_BEHIND_SHARE: f32 = 0.25;
/// `steady.hlsl`'s `MV_STEADY_CHASE_MOVER` and `MV_STEADY_CHASE_MOST`: CHASE walks a landing moving more render texels
/// than this, at most that many.
const STEADY_CHASE_MOVER: f32 = 2.0;
const STEADY_CHASE_MOST: i32 = 64;
/// `steady.hlsl`'s `MV_STEADY_NEEDLE_GAP`: NEEDLE's puncture at most this many render texels long.
const STEADY_NEEDLE_GAP: i32 = 2;
/// `steady.hlsl`'s `MV_STEADY_PATH_*`: PATH's curve and whole offset caps (render texels), the nearness ratio and
/// surface tolerance it holds to, and the least landing motion (texels) it acts on.
const STEADY_PATH_CURVE: f32 = 3.0;
const STEADY_PATH_MOST: f32 = 8.0;
const STEADY_PATH_RATIO: f32 = 2.0;
const STEADY_PATH_SURF: f32 = 0.12;
const STEADY_PATH_MIN: f32 = 0.5;
/// `steady.hlsl`'s `MV_STEADY_SHARP`: how much of the resample's softening is given back.
const STEADY_SHARP: f32 = 1.0;
/// `twosided.hlsl`'s STEADY2 bits and `MV_TWO_SURFACE`, `MV_TWO_CAM_TOL`, `MV_TWO_CAM_TEXELS`, `MV_TWO_OWN_TOL`.
use crate::gdfg::mudvision::twosided::bit as two;
pub(crate) const TWO_SURFACE: f32 = 0.12;
pub(crate) const TWO_CAM_TOL: f32 = 0.04;
pub(crate) const TWO_CAM_TEXELS: f32 = 1.0;
pub(crate) const TWO_OWN_TOL: f32 = 0.02;
/// `steady.hlsl`'s `MV_STEADY_MASK_LEVEL`.
const STEADY_MASK_LEVEL: f32 = 2.0 / 7.0;

/// The shader's "far" and "none yet" bounds (`3.4e38` in `mv_find_next`/`mv_find_own`).
const BIG: f32 = 3.4e38;

/// `slide.hlsl`'s `MV_S2_TILES` (`slide::S2_TILES`): the steady2 word's TILES bit, in `stencil_mask`'s upper half.
pub(crate) const S2_TILES: u32 = 1 << 17;
/// `slide.hlsl`'s `MV_TILE_PX`: the tiles' side in output pixels.
const TILE_PX: f32 = 32.0;

/// `slide.hlsl`'s `MV_DEPTH_TOL`: how much nearer N's surface may be before a landing counts as covered in N.
pub(crate) const DEPTH_TOL: f32 = 0.1;
/// Root constants (`common.hlsl`, "L00 changes" 2).
pub(crate) const CONSTANTS: usize = 62;
pub(crate) const UNIT: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// The cbuffer's fields in order, with their size in words (the layout the HLSL must keep; checked against
/// `common.hlsl` by a test).
pub(crate) const FIELDS: [(&str, usize); 14] = [
    ("cam_override", 16),
    ("shadow_n1", 16),
    ("shadow_n", 16),
    ("a", 1),
    ("mode", 1),
    ("flags", 1),
    ("ui_tol", 1),
    ("out_size", 2),
    ("render_size", 2),
    ("motion_scale", 2),
    ("input_rot", 2),
    ("stencil_mask", 1),
    ("pad", 1),
    ("", 0),
];

/// An RGBA32F picture, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Img {
    pub w: u32,
    pub h: u32,
    pub px: Vec<[f32; 4]>,
}

impl Img {
    pub fn new(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 4]) -> Img {
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                px.push(f(x, y));
            }
        }
        Img { w, h, px }
    }
    pub fn fill(w: u32, h: u32, v: [f32; 4]) -> Img {
        Img::new(w, h, |_, _| v)
    }
    /// `Texture2D.Load`: outside reads 0, as a D3D12 out-of-range load.
    pub fn load(&self, p: [i32; 2]) -> [f32; 4] {
        if p[0] < 0 || p[1] < 0 || p[0] >= self.w as i32 || p[1] >= self.h as i32 {
            return [0.0; 4];
        }
        self.px[(p[1] as u32 * self.w + p[0] as u32) as usize]
    }
    pub fn at(&self, x: u32, y: u32) -> [f32; 4] {
        self.load([x as i32, y as i32])
    }
    /// `SampleLevel(MvLin, uv, 0)`: bilinear, clamped addressing.
    pub fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let sx = uv[0] * self.w as f32 - 0.5;
        let sy = uv[1] * self.h as f32 - 0.5;
        let (fx, fy) = (sx.floor(), sy.floor());
        let (tx, ty) = (sx - fx, sy - fy);
        let cl = |v: f32, n: u32| (v as i32).clamp(0, n as i32 - 1);
        let (x0, x1, y0, y1) = (cl(fx, self.w), cl(fx + 1.0, self.w), cl(fy, self.h), cl(fy + 1.0, self.h));
        let (a, b, c, d) = (self.load([x0, y0]), self.load([x1, y0]), self.load([x0, y1]), self.load([x1, y1]));
        let mut o = [0.0; 4];
        for i in 0..4 {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bot = c[i] + (d[i] - c[i]) * tx;
            o[i] = top + (bot - top) * ty;
        }
        o
    }
}

/// What `MvConst` holds, before packing (the same fields as L12's `slide::Consts`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Consts {
    pub cam_override: [[f32; 4]; 4],
    pub shadow_n1: [[f32; 4]; 4],
    pub shadow_n: [[f32; 4]; 4],
    pub a: f32,
    pub mode: u32,
    pub flags: u32,
    pub ui_tol: f32,
    pub out_size: [f32; 2],
    pub render_size: [f32; 2],
    pub motion_scale: [f32; 2],
    pub input_rot: [f32; 2],
    pub stencil_mask: u32,
    /// STEADY2 (`steady::flag2`, `twosided::bit`, `back::S2_BACK`, `S2_TILES`; bits 8 and up), packed into `stencil_mask`'s
    /// high 24 bits.
    pub steady2: u32,
    /// The stash's used share; packed into `pad`.
    pub stash_share: [f32; 2],
}

thread_local! {
    /// Tests only: STEADY2 bits added to every slide whose flags hold all of STEADY's default parts (`with_two`).
    static FORCE2: std::cell::Cell<(u32, bool)> = const { std::cell::Cell::new((0, false)) };
}

/// Runs `f` with `bits` added to STEADY2 of every slide made with all of STEADY's default parts on (`steady::flag::ALL`):
/// TWOSIDED on by default beside them, while the slides made to show the problem before (fewer parts) stay as they
/// were. For running the existing scenes with TWOSIDED on.
pub(crate) fn with_two<R>(bits: u32, f: impl FnOnce() -> R) -> R {
    forced(bits, false, f)
}

/// As [`with_two`], on every slide whatever its flags (to weigh one part against the rest with TWOSIDED on).
pub(crate) fn with_two_everywhere<R>(bits: u32, f: impl FnOnce() -> R) -> R {
    forced(bits, true, f)
}

fn forced<R>(bits: u32, everywhere: bool, f: impl FnOnce() -> R) -> R {
    let was = FORCE2.with(|c| c.replace((bits, everywhere)));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    FORCE2.with(|c| c.set(was));
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

impl Consts {
    /// Mode 0 at `a`, picture and render grid both `size`, motion texels in pixels (scale 1/size), no extras.
    pub fn plain(size: [u32; 2], a: f32, mode: u32, flags: u32) -> Consts {
        let s = [size[0] as f32, size[1] as f32];
        Consts {
            cam_override: UNIT,
            shadow_n1: UNIT,
            shadow_n: UNIT,
            a,
            mode,
            flags,
            ui_tol: 0.02,
            out_size: s,
            render_size: s,
            motion_scale: [1.0 / s[0], 1.0 / s[1]],
            input_rot: [0.0, 0.0],
            stencil_mask: 0xFF,
            // (EDGEMOTION on, as the switch's default: every made scene runs with it; CUTS asked for by the tests.)
            steady2: flag::STEADY2_EDGEMOTION,
            stash_share: [1.0, 1.0],
        }
    }

    /// The 62 words in `common.hlsl`'s order (matrices as their rows).
    pub fn pack(&self) -> [u32; CONSTANTS] {
        let mut w = [0u32; CONSTANTS];
        let mut at = 0;
        let mut put = |v: u32| {
            w[at] = v;
            at += 1;
        };
        for m in [&self.cam_override, &self.shadow_n1, &self.shadow_n] {
            for row in m {
                for v in row {
                    put(v.to_bits());
                }
            }
        }
        put(self.a.to_bits());
        put(self.mode);
        put(self.flags);
        put(self.ui_tol.to_bits());
        for pair in [self.out_size, self.render_size, self.motion_scale, self.input_rot] {
            put(pair[0].to_bits());
            put(pair[1].to_bits());
        }
        put((self.stencil_mask & 0xFF) | (self.steady2 & !0xFF));
        put(pack_share(self.stash_share));
        w
    }

    fn has(&self, bit: u32) -> bool {
        self.flags & bit != 0
    }
    /// `mv_has2`: a STEADY2 bit (with `with_two`'s on a slide with all of STEADY's default parts).
    fn has2(&self, bit: u32) -> bool {
        let all = crate::gdfg::mudvision::steady::flag::ALL;
        let (bits, everywhere) = FORCE2.with(|c| c.get());
        let forced = if everywhere || self.flags & all == all { bits } else { 0 };
        (self.steady2 | forced) & bit != 0
    }
    /// `MV_STENCIL`: the stencil classes.
    fn stencil(&self) -> u32 {
        self.stencil_mask & 0xFF
    }
}

/// The stash's used share as two unorm16 in one word (x low, y high).
pub(crate) fn pack_share(share: [f32; 2]) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u32;
    q(share[0]) | (q(share[1]) << 16)
}

/// `mv_stash_share`: the share back from `pad`'s bits.
pub(crate) fn unpack_share(u: u32) -> [f32; 2] {
    [(u & 0xFFFF) as f32 / 65535.0, (u >> 16) as f32 / 65535.0]
}

/// `mul(v, M)` in the shader with M sent as its rows (column-major packing reads the transpose): M·v.
pub(crate) fn mul_sent(m: &[[f32; 4]; 4], v: [f32; 4]) -> [f32; 4] {
    let mut o = [0.0; 4];
    for (r, row) in m.iter().enumerate() {
        o[r] = row[0] * v[0] + row[1] * v[1] + row[2] * v[2] + row[3] * v[3];
    }
    o
}

/// `mv_class_of` / `mv_level_of` (GDFG's `class_of` / `level_of`): class x 8 + level (0..7).
pub(crate) fn class_of(w: f32) -> u32 {
    ((w + 0.5) / 8.0).floor() as u32
}
pub(crate) fn level_of(w: f32) -> f32 {
    ((w - 8.0 * ((w + 0.5) / 8.0).floor()) / 7.0).clamp(0.0, 1.0)
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
fn maxc(v: [f32; 3]) -> f32 {
    v[0].max(v[1]).max(v[2])
}
fn rgb(v: [f32; 4]) -> [f32; 3] {
    [v[0].max(0.0), v[1].max(0.0), v[2].max(0.0)]
}
fn sat2(v: [f32; 2]) -> [f32; 2] {
    [v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0)]
}
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn finite_or_zero(v: [f32; 2]) -> [f32; 2] {
    if v.iter().all(|c| c.is_finite()) { v } else { [0.0, 0.0] }
}
fn clamp_half(v: [f32; 2]) -> [f32; 2] {
    [v[0].clamp(-0.5, 0.5), v[1].clamp(-0.5, 0.5)]
}

/// The shader's inputs (the SRVs it reads; a missing one reads 0, as a null descriptor).
#[derive(Clone, Copy)]
pub(crate) struct Inputs<'a> {
    /// t0: N's HUD-less picture (N's final where none is given), out size.
    pub n: &'a Img,
    /// t1: N's final picture (with the HUD), out size.
    pub fin: &'a Img,
    /// t2: N's GDFG stash: xy motion N-1 to N in shares, z depth as stashed, w class x 8 + level.
    pub stash: Option<&'a Img>,
    /// t3: N+1's motion (title's vectors), render size.
    pub next_motion: Option<&'a Img>,
    /// t4: N+1's raw depth (r), render size.
    pub next_depth: Option<&'a Img>,
    /// t5: N's own raw depth (r) copied at phase 82 as N+1's is (before the glass), render size; read with
    /// STEADY_GLASS. None: unbound, and (as `slide::record` drops the bit then) GLASS does nothing.
    pub n_depth: Option<&'a Img>,
    /// t15: N+1's stash (`gdfg_stash` of its early motion and depth), read with STEADY_NEXT (and N's stash, whose depth
    /// form it shares). None: unbound, and (as `slide::record` drops the bit then) NEXT does nothing.
    pub next_stash: Option<&'a Img>,
    /// t13: N+1's reflection layer (`mv_reflect`), read when REFLECT is set; none reads 0 (no change).
    pub reflect: Option<&'a Img>,
    /// t17: N+1's tiles (`tiles.hlsl`; [`Inputs::make_tiles`]), read with the steady2 word's [`S2_TILES`] in mode 0;
    /// none reads 0.
    pub tiles: Option<&'a Img>,
    pub c: Consts,
    /// The fill fragment (`mv_fill`), asked when FILL is set and the point did not land; None: not filled.
    pub fill: Option<&'a dyn Fn([i32; 2]) -> Option<[f32; 3]>>,
    /// The shadow fragment (`mv_shadow_adjust(c, p, N+1's raw depth at the landing)`), when SHADOW is set; None:
    /// the colour unchanged.
    pub shadow: Option<&'a dyn Fn([f32; 3], [i32; 2], f32) -> [f32; 3]>,
    /// The follow fragment (`mv_follow_src`: N's point moved with its shadow's caster), when FOLLOW is set; None:
    /// the point unchanged.
    pub follow: Option<&'a dyn Fn([f32; 2]) -> [f32; 2]>,
    /// t16: BACK's mask of N (`back::twin::mask`: its bits in channel 0), the stash's size; read with the steady2 word's
    /// BACK bit in `stencil_mask` (`back::S2_BACK`). None: 0 everywhere.
    pub back: Option<&'a Img>,
}

/// Where one point's colour came from (for tests to check the path, not only the colour).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Point {
    pub rgb: [f32; 3],
    /// The uv N was read at (or x where the HUD was laid whole).
    pub src: [f32; 2],
    pub found: bool,
    /// The HUD weight (1: N's final, unmoved).
    pub hud: f32,
}

/// `mv_find_next`'s answer with its out arguments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Next {
    /// Landed and seen in N (the shader's return value).
    pub seen: bool,
    pub src: [f32; 2],
    pub n1: f32,
    /// A start landed (after DIL), seen in N or not.
    pub landed: bool,
    /// Landed, covered in N, and no N point at its depth within 32 pixels (src the background carried on), or (SURFACE)
    /// only one not of the landed surface by N's own depth (src that point).
    pub kept_far: bool,
}

impl Inputs<'_> {
    fn zero() -> Img {
        Img::fill(1, 1, [0.0; 4])
    }

    /// `mv_cubic`: N at uv, Catmull-Rom from 9 bilinear taps (ts = out_size).
    pub fn cubic(&self, uv: [f32; 2]) -> [f32; 3] {
        let ts = self.c.out_size;
        let mut acc = [0.0f32; 3];
        let mut w = [[0.0f32; 3]; 2];
        let mut pos = [[0.0f32; 3]; 2];
        for i in 0..2 {
            let sp = uv[i] * ts[i];
            let p1 = (sp - 0.5).floor() + 0.5;
            let f = sp - p1;
            let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
            let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
            let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
            let w3 = f * f * (-0.5 + 0.5 * f);
            let w12 = w1 + w2;
            w[i] = [w0, w12, w3];
            pos[i] = [(p1 - 1.0) / ts[i], (p1 + w2 / w12) / ts[i], (p1 + 2.0) / ts[i]];
        }
        for (yi, py) in pos[1].iter().enumerate() {
            for (xi, px) in pos[0].iter().enumerate() {
                let s = self.n.sample([*px, *py]);
                let k = w[0][xi] * w[1][yi];
                for ch in 0..3 {
                    acc[ch] += s[ch] * k;
                }
            }
        }
        [acc[0].max(0.0), acc[1].max(0.0), acc[2].max(0.0)]
    }

    fn next_px(&self, uv: [f32; 2]) -> [i32; 2] {
        let r = self.c.render_size;
        let u = sat2(uv);
        [((u[0] * r[0]).floor() as i32).clamp(0, r[0] as i32 - 1), ((u[1] * r[1]).floor() as i32).clamp(0, r[1] as i32 - 1)]
    }

    /// `mv_next_motion`: N+1's backward motion at uv, in shares (texel x `motion_scale`).
    pub fn next_motion(&self, uv: [f32; 2]) -> [f32; 2] {
        if let Some(e) = self.next_stash_on() {
            let l = e.load(self.next_px(uv));
            return clamp_half(finite_or_zero([-l[0], -l[1]]));
        }
        let l = self.next_motion.map_or([0.0; 4], |t| t.load(self.next_px(uv)));
        let s = self.c.motion_scale;
        clamp_half(finite_or_zero([l[0] * s[0], l[1] * s[1]]))
    }

    /// `mv_next_near`: N+1's nearness at uv.
    pub fn next_near(&self, uv: [f32; 2]) -> f32 {
        if let Some(e) = self.next_stash_on() {
            let z = e.load(self.next_px(uv))[2];
            return if z.is_nan() { 0.0 } else { self.near_stash(z) };
        }
        let d = self.next_depth.map_or(0.0, |t| t.load(self.next_px(uv))[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
    }

    /// STEADY's NEXT as `slide::record` sends it: the bit, N's stash and N+1's bound.
    fn next_stash_on(&self) -> Option<&Img> {
        self.next_stash.filter(|_| self.c.has(flag::STEADY_NEXT) && self.c.has(flag::STASH) && self.c.mode == 0)
    }

    pub fn near_next(&self, d: f32) -> f32 {
        if self.c.has(flag::INVERTED) { d } else { 1.0 - d }
    }
    pub fn near_stash(&self, z: f32) -> f32 {
        if self.c.has(flag::STASH_LOG) {
            z.exp2()
        } else if self.c.has(flag::STASH_NEAR) {
            z
        } else {
            1.0 - z
        }
    }
    pub fn raw_stash(&self, z: f32) -> f32 {
        let n = self.near_stash(z);
        if self.c.has(flag::STASH_NEAR) { n } else { 1.0 - n }
    }

    /// `mv_stash_at`: point read of the stash's used part.
    pub fn stash_at(&self, uv: [f32; 2]) -> [f32; 4] {
        let Some(t) = self.stash else { return [0.0; 4] };
        let share = unpack_share(pack_share(self.c.stash_share));
        let used = [(share[0] * t.w as f32).max(1.0), (share[1] * t.h as f32).max(1.0)];
        let u = sat2(uv);
        let q = [((u[0] * used[0]).floor() as i32).clamp(0, used[0] as i32 - 1), ((u[1] * used[1]).floor() as i32).clamp(0, used[1] as i32 - 1)];
        t.load(q)
    }

    /// `mv_back_at`: BACK's mask bits at uv (the stash's used share of the mask's size), with the steady2 word's BACK
    /// bit; else 0.
    pub fn back_at(&self, uv: [f32; 2]) -> u32 {
        let Some(t) = self.back.filter(|_| self.c.has2(crate::gdfg::mudvision::back::S2_BACK)) else { return 0 };
        let share = unpack_share(pack_share(self.c.stash_share));
        let u = sat2(uv);
        let q = [((u[0] * share[0] * t.w as f32).floor() as i32).clamp(0, t.w as i32 - 1), ((u[1] * share[1] * t.h as f32).floor() as i32).clamp(0, t.h as i32 - 1)];
        t.load(q)[0] as u32
    }

    /// `mv_own_motion`: N's own motion at uv (mode 1 the stash's; mode 2 the camera override's for the unclassed).
    pub fn own_motion(&self, uv: [f32; 2]) -> [f32; 2] {
        let st = self.stash_at(uv);
        let mut v = [st[0], st[1]];
        if self.c.mode == 2 && class_of(st[3]) & self.c.stencil() == 0 {
            let h = mul_sent(&self.c.cam_override, [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0, self.raw_stash(st[2]), 1.0]);
            v = if h[3] > 1e-6 {
                let t = [h[0] / h[3], h[1] / h[3]];
                [t[0] * 0.5 + 0.5 - uv[0], 0.5 - t[1] * 0.5 - uv[1]]
            } else {
                [0.0, 0.0]
            };
        }
        clamp_half(finite_or_zero(v))
    }

    fn offsets(&self) -> [[f32; 2]; 4] {
        let px = [1.0 / self.c.out_size[0], 1.0 / self.c.out_size[1]];
        [[-8.0 * px[0], 0.0], [8.0 * px[0], 0.0], [0.0, -8.0 * px[1]], [0.0, 8.0 * px[1]]]
    }

    /// `mv_steady_near_at`: N+1's nearness at render texel t (clamped).
    fn steady_near_at(&self, t: [i32; 2]) -> f32 {
        let r = self.c.render_size;
        let t = [t[0].clamp(0, r[0].max(1.0) as i32 - 1), t[1].clamp(0, r[1].max(1.0) as i32 - 1)];
        let d = self.next_depth.map_or(0.0, |img| img.load(t)[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
    }

    /// `mv_steady_dil`: N+1's nearest texel of the 3 x 3 around uv (the centre first): (nearness, motion in shares,
    /// the texel).
    pub fn steady_dil(&self, uv: [f32; 2]) -> (f32, [f32; 2], [i32; 2]) {
        let r = self.c.render_size;
        let last = [r[0].max(1.0) as i32 - 1, r[1].max(1.0) as i32 - 1];
        let c = self.next_px(uv);
        let (mut bn, mut bt) = (self.steady_near_at(c), c);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let t = [(c[0] + dx).clamp(0, last[0]), (c[1] + dy).clamp(0, last[1])];
                let n = self.steady_near_at(t);
                if n > bn {
                    bn = n;
                    bt = t;
                }
            }
        }
        let l = self.next_motion.map_or([0.0; 4], |img| img.load(bt));
        let s = self.c.motion_scale;
        (bn, clamp_half(finite_or_zero([l[0] * s[0], l[1] * s[1]])), bt)
    }

    /// `mv_steady_side`: N+1's nearness at t as a side of a surface; past the grid, farther than anything (-1).
    fn steady_side(&self, t: [i32; 2]) -> f32 {
        let r = self.c.render_size;
        let size = [r[0].max(1.0) as i32, r[1].max(1.0) as i32];
        if t[0] < 0 || t[1] < 0 || t[0] >= size[0] || t[1] >= size[1] {
            return -1.0;
        }
        self.steady_near_at(t)
    }

    /// `mv_steady_thin`: both texels beside t, across or down, farther by 2 % (past the grid: farther).
    pub fn steady_thin(&self, t: [i32; 2], n: f32) -> bool {
        let f = n / STEADY_NEARER;
        let at = |dx: i32, dy: i32| self.steady_side([t[0] + dx, t[1] + dy]);
        (at(-1, 0) < f && at(1, 0) < f) || (at(0, -1) < f && at(0, 1) < f)
    }

    /// `mv_steady_across`: q within half a render texel of a texel beside its own (toward q's corner), as near as n
    /// within 2 %, thin, and whose run N+1's texels missed beside it (under a texel wide, or a diagonal's stair step).
    fn steady_across(&self, q: [f32; 2], n: f32) -> bool {
        let rs = self.c.render_size;
        let qs = sat2(q);
        let p = [qs[0] * rs[0], qs[1] * rs[1]];
        let c = self.next_px(q);
        let sx = if p[0] - c[0] as f32 >= 0.5 { 1 } else { -1 };
        let sy = if p[1] - c[1] as f32 >= 0.5 { 1 } else { -1 };
        [[c[0] + sx, c[1]], [c[0], c[1] + sy], [c[0] + sx, c[1] + sy]].into_iter().any(|t| {
            let tn = self.steady_side(t);
            let f = tn / STEADY_NEARER;
            let far = |dx: i32, dy: i32| self.steady_side([t[0] + dx, t[1] + dy]) < f;
            let (l, r, u, b) = (far(-1, 0), far(1, 0), far(0, -1), far(0, 1));
            let thin_missed = (l && r && (u || b)) || (u && b && (l || r));
            let o = |k: usize| (t[k] as f32 - p[k]).max(p[k] - (t[k] + 1) as f32).max(0.0);
            let (ox, oy) = (o(0), o(1));
            tn * STEADY_NEARER >= n && thin_missed && (ox * ox + oy * oy).sqrt() <= 0.5
        })
    }

    /// `mv_steady_on`: q (N+1's uv) in the surface's texel t (nearness n), or in a one-texel gap of it, or (ACROSS)
    /// within half a texel across a surface under a texel wide.
    fn steady_on(&self, q: [f32; 2], t: [i32; 2], n: f32) -> bool {
        let c = self.next_px(q);
        let d = [t[0] - c[0], t[1] - c[1]];
        d == [0, 0]
            || (self.c.has(flag::STEADY_ACROSS) && self.steady_across(q, n))
            || self.steady_side([c[0] - d[0], c[1] - d[1]]) * STEADY_NEARER >= n
    }

    /// `mv_steady_land`: the landing moved onto a thin surface of N+1 around it where that one lands x too, and on it.
    fn steady_land(&self, x: [f32; 2], s: f32, found: &mut bool, q: &mut [f32; 2], m: &mut [f32; 2], n: &mut f32) {
        let at = if *found { *q } else { x };
        let (dn, dm, dt) = self.steady_dil(at);
        if (!*found || dn > *n * STEADY_NEARER + 1e-6) && self.steady_thin(dt, dn) {
            let q2 = [x[0] - s * dm[0], x[1] - s * dm[1]];
            let (dn2, dm2, dt2) = self.steady_dil(q2);
            if self.lands(x, q2, [s * dm2[0], s * dm2[1]]) && (!*found || dn2 > *n * STEADY_NEARER + 1e-6) && self.steady_on(q2, dt2, dn2) {
                *found = true;
                *q = q2;
                *m = dm2;
                *n = dn2;
            }
        }
    }
    /// `mv_steady_needle`: N+1's nearest of the 3 x 3 around `anchor` (the landing, or where N's own motion at x turned
    /// back puts x), nearer than the landing (`floor`) by DEPTH_TOL: carried by its motion, x lands on it (no start
    /// had its motion), or is in a puncture of it (a farther texel with that surface on both sides along a row, a
    /// column or a diagonal within 1 to STEADY_NEEDLE_GAP texels, a hole at most that long); and N's own phase-82
    /// depth where that puts x in N is that surface's within DEPTH_TOL (N had it: the hole is N+1's jitter, not a gap
    /// that moved with the surface). Some: that landing (q, its motion, its nearness).
    fn steady_needle(&self, x: [f32; 2], s: f32, anchor: [f32; 2], floor: f32) -> Option<([f32; 2], [f32; 2], f32)> {
        let (dn, dm, _) = self.steady_dil(anchor);
        if !(dn > floor * (1.0 + DEPTH_TOL) + 1e-6) {
            return None;
        }
        let q2 = [x[0] - s * dm[0], x[1] - s * dm[1]];
        if !q2.iter().all(|v| (0.0..=1.0).contains(v)) {
            return None;
        }
        let c = self.next_px(q2);
        let nc = self.steady_near_at(c);
        let one = |t: [i32; 2]| (self.steady_side(t) - dn).abs() <= dn * DEPTH_TOL + 1e-6;
        // (On it: that texel the surface, and its motion lands x as the starts land.)
        let m2 = self.next_motion(q2);
        let on = one(c) && self.lands(x, q2, [s * m2[0], s * m2[1]]);
        // (In a hole of it.)
        const DIRS: [[i32; 2]; 4] = [[1, 0], [0, 1], [1, 1], [1, -1]];
        let hole = nc * (1.0 + DEPTH_TOL) < dn
            && DIRS.iter().any(|d| {
                let first = |sg: i32| (1..=STEADY_NEEDLE_GAP).find(|&k| one([c[0] + sg * d[0] * k, c[1] + sg * d[1] * k]));
                matches!((first(1), first(-1)), (Some(kp), Some(km)) if kp + km - 1 <= STEADY_NEEDLE_GAP)
            });
        let was = [q2[0] + dm[0], q2[1] + dm[1]];
        ((on || hole) && (self.steady_own_near(was) - dn).abs() <= dn * DEPTH_TOL + 1e-6).then_some((q2, dm, dn))
    }
    /// `mv_steady_v`: a stash point's motion (N-1 to N), with STEP in mode 0 scaled by the step ratio (cam_override's
    /// first word); else as stashed.
    fn steady_v(&self, st: [f32; 4]) -> [f32; 2] {
        if self.c.has(flag::STEADY_STEP) && self.c.mode == 0 {
            let k = self.c.cam_override[0][0];
            [st[0] * k, st[1] * k]
        } else {
            [st[0], st[1]]
        }
    }
    /// `mv_steady_same_mover`: N's nearer surface at `was` classed, moved with the landed one (within a texel), and
    /// its nearness within STEADY_SAME_TOL of the landing's (bn).
    fn steady_same_mover(&self, was: [f32; 2], bm: [f32; 2], bn: f32) -> bool {
        let (r, st) = (self.c.render_size, self.stash_at(was));
        let v = self.steady_v(st);
        let d = [(v[0] + bm[0]) * r[0], (v[1] + bm[1]) * r[1]];
        class_of(st[3]) & self.c.stencil() != 0
            && (d[0] * d[0] + d[1] * d[1]).sqrt() < STEADY_STILL_TEXELS
            && self.near_stash(st[2]) <= bn * (1.0 + STEADY_SAME_TOL) + 1e-6
    }

    /// `mv_steady_chase`: from `was` toward x (along -bm), a render texel at a time up to a |bm| + 2 (bm over
    /// STEADY_CHASE_MOVER texels), the first point at the landing's depth (bn): with N's own depth held and a part
    /// that reads it on (as slide.rs binds it), that depth not nearer than bn by STEADY_NEARER; else `seen` (the
    /// stash's covered test, not BEHIND's other mover).
    fn steady_chase(&self, was: [f32; 2], bm: [f32; 2], bn: f32, seen: &dyn Fn([f32; 2]) -> bool) -> Option<[f32; 2]> {
        let own = self.n_depth.is_some()
            && self.c.has(flag::STEADY_GLASS | flag::STEADY_HALO | flag::STEADY_GAPS | flag::STEADY_SURFACE | flag::STEADY_STAY | flag::STEADY_NEEDLE);
        let at_depth = |t: [f32; 2]| if own { self.steady_own_near(t) <= bn * STEADY_NEARER + 1e-6 } else { seen(t) };
        let r = self.c.render_size;
        let mt = [bm[0] * r[0], bm[1] * r[1]];
        let l = (mt[0] * mt[0] + mt[1] * mt[1]).sqrt();
        if l <= STEADY_CHASE_MOVER {
            return None;
        }
        let mut stp = [-mt[0] / l / r[0], -mt[1] / l / r[1]];
        let ground = self.c.has(flag::STEADY_GROUND);
        let a = self.c.a;
        let mut most = ((a * l).ceil() as i32 + 2).min(STEADY_CHASE_MOST);
        // (GROUND: up to x, never past it; past the most, longer steps over the whole band.)
        if ground {
            most = ((a * l + 1e-3).floor() as i32).min(STEADY_CHASE_MOST);
            if a * l > STEADY_CHASE_MOST as f32 {
                let k = a * l / STEADY_CHASE_MOST as f32;
                stp = [stp[0] * k, stp[1] * k];
            }
        }
        for k in 1..=most {
            let t = [was[0] + k as f32 * stp[0], was[1] + k as f32 * stp[1]];
            if t.iter().any(|v| !(0.0..=1.0).contains(v)) {
                if ground {
                    break;
                }
                return None;
            }
            if at_depth(t) && self.steady_ground(t, bm) {
                return Some(t);
            }
        }
        // (GROUND: none moving the ground's way by x, x itself at the ground's depth: the subject's soft edge beside
        // it, there in N+1 too, as the walk took it before.)
        let x = [was[0] - a * bm[0], was[1] - a * bm[1]];
        (ground && x.iter().all(|v| (0.0..=1.0).contains(v)) && at_depth(x)).then_some(x)
    }

    /// `mv_steady_ground`: N's surface at t moves the landed ground's way (-bm): its stash motion (STEP-scaled) within
    /// about 45 degrees of it and at least STEADY_GROUND_SPEED of its speed. True for a landing under a mover's
    /// distance, or with GROUND off.
    fn steady_ground(&self, t: [f32; 2], bm: [f32; 2]) -> bool {
        let r = self.c.render_size;
        let g = [-bm[0] * r[0], -bm[1] * r[1]];
        let lg = (g[0] * g[0] + g[1] * g[1]).sqrt();
        if !self.c.has(flag::STEADY_GROUND) || lg <= STEADY_CHASE_MOVER {
            return true;
        }
        let one = |p: [f32; 2]| {
            let sv = self.steady_v(self.stash_at(p));
            let v = [sv[0] * r[0], sv[1] * r[1]];
            let lv = (v[0] * v[0] + v[1] * v[1]).sqrt();
            v[0] * g[0] + v[1] * g[1] > STEADY_GROUND_COS * lv * lg && lv >= STEADY_GROUND_SPEED * lg
        };
        // (And the 4 points the resample's reach around it.)
        let o = [STEADY_GROUND_REACH / self.c.out_size[0], STEADY_GROUND_REACH / self.c.out_size[1]];
        one(t) && one([t[0] + o[0], t[1]]) && one([t[0] - o[0], t[1]]) && one([t[0], t[1] + o[1]]) && one([t[0], t[1] - o[1]])
    }

    /// `mv_steady_same_motion`: GDFG's same motion of N's stash motion at t (STEP-scaled) and the landed one's (-bm).
    fn steady_same_motion(&self, t: [f32; 2], bm: [f32; 2]) -> bool {
        let r = self.c.render_size;
        let sv = self.steady_v(self.stash_at(t));
        let (v, g) = ([sv[0] * r[0], sv[1] * r[1]], [-bm[0] * r[0], -bm[1] * r[1]]);
        let len = |p: [f32; 2]| (p[0] * p[0] + p[1] * p[1]).sqrt();
        len([v[0] - g[0], v[1] - g[1]]) <= STEADY_MOTION_TEXELS + STEADY_MOTION_SHARE * len(v).max(len(g))
    }

    /// `mv_steady_motion`: a landing N saw is covered after all: it moves a mover's distance,
    /// N's surface at `was` moved unlike it and N's at bq like it.
    fn steady_motion(&self, bq: [f32; 2], bm: [f32; 2], _bn: f32, was: [f32; 2]) -> bool {
        let r = self.c.render_size;
        if ((bm[0] * r[0]).powi(2) + (bm[1] * r[1]).powi(2)).sqrt() <= STEADY_CHASE_MOVER {
            return false;
        }
        // (With STEADY's NEXT, bm and bn are N+1's stash, the nearest of each 3 x 3: on a rim the dilation added they
        // are a neighbour's. MOTION only where N+1's raw texel at the landing is that surface, as PATH.)
        if !self.next_own(bq, bm, _bn) {
            return false;
        }
        // (GDFG's 4 around, a render texel off.)
        let o = [1.0 / r[0], 1.0 / r[1]];
        let same = [was, [was[0] + o[0], was[1]], [was[0] - o[0], was[1]], [was[0], was[1] + o[1]], [was[0], was[1] - o[1]]].iter().all(|&p| self.steady_same_motion(p, bm));
        !same && self.steady_same_motion(bq, bm)
    }

    /// `mv_steady_behind`: N's surface at t another mover than the landed one (bm, bn): its stash motion off bm by
    /// more than a render texel and a quarter of bm, and nearer by STEADY_MOVER_NEARER.
    fn steady_behind(&self, t: [f32; 2], bm: [f32; 2], bn: f32) -> bool {
        let (r, st) = (self.c.render_size, self.stash_at(t));
        let v = self.steady_v(st);
        let d = [(v[0] + bm[0]) * r[0], (v[1] + bm[1]) * r[1]];
        let b = [bm[0] * r[0], bm[1] * r[1]];
        let lim = STEADY_STILL_TEXELS.max(STEADY_BEHIND_SHARE * (b[0] * b[0] + b[1] * b[1]).sqrt());
        self.near_stash(st[2]) > bn * (1.0 + STEADY_MOVER_NEARER) + 1e-6 && (d[0] * d[0] + d[1] * d[1]).sqrt() > lim
    }

    /// `mv_steady_stay`: N+1's nearest of the 3 x 3 around the landing bq nearer than it (bn) by the tolerance, N's
    /// own surface at `was` by N's own phase-82 nearness (within the tolerance), and moving with the landed one (bm) within
    /// max(a texel, STEADY_HALO_SHARE of bm).
    fn steady_stay(&self, bq: [f32; 2], bm: [f32; 2], bn: f32, was: [f32; 2]) -> bool {
        let r = self.c.render_size;
        let (dn, dm, _) = self.steady_dil(bq);
        let ns = self.steady_own_near(was);
        let mt = [bm[0] * r[0], bm[1] * r[1]];
        let tol = STEADY_STILL_TEXELS.max(STEADY_HALO_SHARE * (mt[0] * mt[0] + mt[1] * mt[1]).sqrt());
        let d = [(dm[0] - bm[0]) * r[0], (dm[1] - bm[1]) * r[1]];
        dn > bn * (1.0 + DEPTH_TOL) + 1e-6 && (dn - ns).abs() <= ns * DEPTH_TOL + 1e-6 && (d[0] * d[0] + d[1] * d[1]).sqrt() < tol
    }

    /// `mv_steady_still`: N's nearer surface at `was` (and 8 output pixels to each side of it) moved with the landed
    /// one (bm, N+1's backward motion) to within a render texel over the frame, and is of no class: nothing can
    /// have been revealed there.
    fn steady_still(&self, was: [f32; 2], bm: [f32; 2]) -> bool {
        let r = self.c.render_size;
        let px = [1.0 / self.c.out_size[0], 1.0 / self.c.out_size[1]];
        let pts = [was, [was[0] - 8.0 * px[0], was[1]], [was[0] + 8.0 * px[0], was[1]], [was[0], was[1] - 8.0 * px[1]], [was[0], was[1] + 8.0 * px[1]]];
        if class_of(self.stash_at(was)[3]) & self.c.stencil() != 0 {
            return false;
        }
        pts.iter().all(|&p| {
            let st = self.stash_at(p);
            let v = self.steady_v(st);
            let d = [(v[0] + bm[0]) * r[0], (v[1] + bm[1]) * r[1]];
            (d[0] * d[0] + d[1] * d[1]).sqrt() < STEADY_STILL_TEXELS
        })
    }

    /// `mv_steady_own_near`: N's own phase-82 nearness at uv (render grid, clamped).
    pub fn steady_own_near(&self, uv: [f32; 2]) -> f32 {
        let r = self.c.render_size;
        let u = sat2(uv);
        let t = [((u[0] * r[0]).floor() as i32).clamp(0, r[0].max(1.0) as i32 - 1), ((u[1] * r[1]).floor() as i32).clamp(0, r[1].max(1.0) as i32 - 1)];
        let d = self.n_depth.map_or(0.0, |img| img.load(t)[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
    }

    /// `mv_steady_glass`: a landing the stash calls covered at `was` that N's own phase-82 depth does not.
    fn steady_glass(&self, was: [f32; 2], bm: [f32; 2], bn: f32) -> bool {
        let r = self.c.render_size;
        let st = self.stash_at(was);
        let v = self.steady_v(st);
        let d = [(v[0] + bm[0]) * r[0], (v[1] + bm[1]) * r[1]];
        self.steady_own_near(was) <= bn * (1.0 + DEPTH_TOL) + 1e-6 && (d[0] * d[0] + d[1] * d[1]).sqrt() < STEADY_STILL_TEXELS
    }

    /// `mv_steady_own_near_at`: N's own phase-82 nearness at render texel t (clamped).
    fn steady_own_near_at(&self, t: [i32; 2]) -> f32 {
        let r = self.c.render_size;
        let t = [t[0].clamp(0, r[0].max(1.0) as i32 - 1), t[1].clamp(0, r[1].max(1.0) as i32 - 1)];
        let d = self.n_depth.map_or(0.0, |img| img.load(t)[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
    }

    /// `mv_steady_halo`: N's own depth at `was` saw the landed surface, and the stash's surface there moved with the
    /// landed one within max(a texel, STEADY_HALO_SHARE of bm).
    fn steady_halo(&self, was: [f32; 2], bm: [f32; 2], bn: f32) -> bool {
        let r = self.c.render_size;
        let st = self.stash_at(was);
        let v = self.steady_v(st);
        let d = [(v[0] + bm[0]) * r[0], (v[1] + bm[1]) * r[1]];
        let mt = [bm[0] * r[0], bm[1] * r[1]];
        let tol = STEADY_STILL_TEXELS.max(STEADY_HALO_SHARE * (mt[0] * mt[0] + mt[1] * mt[1]).sqrt());
        self.steady_own_near(was) <= bn * (1.0 + DEPTH_TOL) + 1e-6 && (d[0] * d[0] + d[1] * d[1]).sqrt() < tol
    }

    /// `mv_steady_surface`: N's own phase-82 nearness at t is the landed surface's (bn) within the tolerance.
    fn steady_surface(&self, t: [f32; 2], bn: f32) -> bool {
        (self.steady_own_near(t) - bn).abs() <= bn * DEPTH_TOL + 1e-6
    }

    /// `mv_steady_gaps`: the landing bq in a tiny gap of N+1 (nearer by 2 % on both sides within 1 to 3 texels along
    /// bm): the centre of the nearest render texel of N around `was` (its own, then rings of 1 to 3, 8 directions)
    /// whose own depth is bn's within the tolerance; None: not tiny, or none such.
    fn steady_gaps(&self, bq: [f32; 2], bm: [f32; 2], bn: f32, was: [f32; 2]) -> Option<[f32; 2]> {
        let r = self.c.render_size;
        let mt = [bm[0] * r[0], bm[1] * r[1]];
        let l = (mt[0] * mt[0] + mt[1] * mt[1]).sqrt();
        if !(l >= STEADY_GAPS_MIN) {
            return None;
        }
        let dir = [mt[0] / l, mt[1] / l];
        let b = sat2(bq);
        let c = [b[0] * r[0], b[1] * r[1]];
        let f = bn * STEADY_NEARER + 1e-6;
        let side = |k: f32| self.steady_side([(c[0] + dir[0] * k).floor() as i32, (c[1] + dir[1] * k).floor() as i32]) > f;
        let plus = (1..=STEADY_GAPS_TEXELS).any(|k| side(k as f32));
        let minus = (1..=STEADY_GAPS_TEXELS).any(|k| side(-(k as f32)));
        if !(plus && minus) {
            return None;
        }
        let size = [r[0].max(1.0) as i32, r[1].max(1.0) as i32];
        let u = sat2(was);
        let w = [((u[0] * r[0]).floor() as i32).clamp(0, size[0] - 1), ((u[1] * r[1]).floor() as i32).clamp(0, size[1] - 1)];
        let tol = bn * DEPTH_TOL + 1e-6;
        let at_depth = |q: [i32; 2]| (self.steady_own_near_at(q) - bn).abs() <= tol;
        let centre = |t: [i32; 2]| [(t[0] as f32 + 0.5) / r[0], (t[1] as f32 + 0.5) / r[1]];
        if at_depth(w) {
            return Some(centre(w));
        }
        const DIRS: [[i32; 2]; 8] = [[-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [1, -1], [-1, 1], [1, 1]];
        for k in 1..=STEADY_GAPS_TEXELS {
            for d in DIRS {
                let q = [w[0] + d[0] * k, w[1] + d[1] * k];
                if q[0] >= 0 && q[1] >= 0 && q[0] < size[0] && q[1] < size[1] && at_depth(q) {
                    return Some(centre(q));
                }
            }
        }
        None
    }

    /// `mv_steady_sharp`: c (the Catmull-Rom sample at uv) plus what it has over the bilinear one, within the 2 x 2
    /// texels of N around uv.
    pub fn steady_sharp(&self, uv: [f32; 2], c: [f32; 3]) -> [f32; 3] {
        let o = self.c.out_size;
        let last = [o[0] as i32 - 1, o[1] as i32 - 1];
        let b = self.n.sample(uv);
        let i0 = [(uv[0] * o[0] - 0.5).floor() as i32, (uv[1] * o[1] - 0.5).floor() as i32];
        let t = |dx: i32, dy: i32| rgb(self.n.load([(i0[0] + dx).clamp(0, last[0]), (i0[1] + dy).clamp(0, last[1])]));
        let q = [t(0, 0), t(1, 0), t(0, 1), t(1, 1)];
        std::array::from_fn(|ch| {
            let v = |k: usize| q[k][ch].max(0.0);
            let (lo, hi) = (v(0).min(v(1)).min(v(2).min(v(3))), v(0).max(v(1)).max(v(2).max(v(3))));
            (c[ch] + STEADY_SHARP * (c[ch] - b[ch].max(0.0))).clamp(lo, hi)
        })
    }

    /// `mv_steady_motions_same`: GDFG's same_motion on render texels (2 texels and 30 % of the faster).
    fn steady_motions_same(&self, u: [f32; 2], v: [f32; 2]) -> bool {
        let r = self.c.render_size;
        let (ur, vr) = ([u[0] * r[0], u[1] * r[1]], [v[0] * r[0], v[1] * r[1]]);
        let len = |p: [f32; 2]| (p[0] * p[0] + p[1] * p[1]).sqrt();
        len([ur[0] - vr[0], ur[1] - vr[1]]) <= 2.0 + 0.3 * len(ur).max(len(vr))
    }

    /// `mv_steady_path_on`: the stash point at uv the same surface as `st` (nearness `ns`).
    fn steady_path_on(&self, uv: [f32; 2], st: [f32; 4], ns: f32) -> bool {
        let sq = self.stash_at(uv);
        let nq = self.near_stash(sq[2]);
        uv.iter().all(|v| (0.0..=1.0).contains(v))
            && (nq - ns).abs() <= STEADY_PATH_SURF * nq.max(ns) + 1e-7
            && self.steady_motions_same([sq[0], sq[1]], [st[0], st[1]])
    }

    /// `mv_steady_next_own`: without STEADY's NEXT true; with it, N+1's raw texel at the landing bq is the landed
    /// surface (nearness within PATH's surface share, the same motion): not a rim the stash's dilation added.
    fn next_own(&self, bq: [f32; 2], bm: [f32; 2], bn: f32) -> bool {
        if self.next_stash_on().is_none() {
            return true;
        }
        let p = self.next_px(bq);
        let d = self.next_depth.map_or(0.0, |t| t.load(p)[0]);
        let rn = if d.is_nan() { 0.0 } else { self.near_next(d) };
        let l = self.next_motion.map_or([0.0; 4], |t| t.load(p));
        let s = self.c.motion_scale;
        let rm = clamp_half(finite_or_zero([l[0] * s[0], l[1] * s[1]]));
        (rn - bn).abs() <= STEADY_PATH_SURF * rn.max(bn) + 1e-7 && self.steady_motions_same(rm, bm)
    }

    /// `mv_steady_path`: PATH's source offset (shares) for a landing seen in N at `was` (bm N+1's backward motion, bn
    /// its nearness): GDFG's path_k across the motion plus the nearness timing, capped, held on the surface.
    pub fn steady_path(&self, was: [f32; 2], bm: [f32; 2], bn: f32) -> [f32; 2] {
        // (With STEADY's NEXT, bm and bn are N+1's stash, the nearest of each 3 x 3: on a rim the dilation added they
        // are a neighbour's. PATH only where N+1's raw texel at the landing is that surface, nearness and motion.)
        if self.next_stash_on().is_some() {
            let p = self.next_px([was[0] - bm[0], was[1] - bm[1]]);
            let d = self.next_depth.map_or(0.0, |t| t.load(p)[0]);
            let rn = if d.is_nan() { 0.0 } else { self.near_next(d) };
            let l = self.next_motion.map_or([0.0; 4], |t| t.load(p));
            let s = self.c.motion_scale;
            let rm = clamp_half(finite_or_zero([l[0] * s[0], l[1] * s[1]]));
            if !((rn - bn).abs() <= STEADY_PATH_SURF * rn.max(bn) + 1e-7 && self.steady_motions_same(rm, bm)) {
                return [0.0, 0.0];
            }
        }
        let a = self.c.a;
        let r = self.c.render_size;
        let st = self.stash_at(was);
        let v1 = [-bm[0], -bm[1]];
        let u0 = self.steady_v(st);
        let vr = [v1[0] * r[0], v1[1] * r[1]];
        let lv = (vr[0] * vr[0] + vr[1] * vr[1]).sqrt();
        if !(a > 0.0 && a < 1.0 && lv >= STEADY_PATH_MIN && self.steady_motions_same(u0, v1)) {
            return [0.0, 0.0];
        }
        let t = a * (1.0 - a);
        let dir = [vr[0] / lv, vr[1] / lv];
        let dr = [0.5 * (v1[0] - u0[0]) * r[0], 0.5 * (v1[1] - u0[1]) * r[1]];
        let along = dr[0] * dir[0] + dr[1] * dir[1];
        let mut kr = [(dr[0] - along * dir[0]) * t, (dr[1] - along * dir[1]) * t];
        let lk = (kr[0] * kr[0] + kr[1] * kr[1]).sqrt();
        if lk > STEADY_PATH_CURVE {
            kr = [kr[0] * (STEADY_PATH_CURVE / lk), kr[1] * (STEADY_PATH_CURVE / lk)];
        }
        let own = self.n_depth.is_some()
            && self.c.has(flag::STEADY_GLASS | flag::STEADY_HALO | flag::STEADY_GAPS | flag::STEADY_SURFACE | flag::STEADY_STAY | flag::STEADY_NEEDLE);
        let n0 = if own { self.steady_own_near(was) } else { self.near_stash(st[2]) };
        let n1 = bn;
        if n0 > 0.0 && n1 > 0.0 && n0.max(n1) <= STEADY_PATH_RATIO * n0.min(n1) {
            let w = t * (n1 - n0) / ((1.0 - a) * n1 + a * n0);
            kr = [kr[0] + w * vr[0], kr[1] + w * vr[1]];
        }
        let lt = (kr[0] * kr[0] + kr[1] * kr[1]).sqrt();
        if lt > STEADY_PATH_MOST {
            kr = [kr[0] * (STEADY_PATH_MOST / lt), kr[1] * (STEADY_PATH_MOST / lt)];
        }
        let k = [kr[0] / r[0], kr[1] / r[1]];
        if k == [0.0, 0.0] {
            return k;
        }
        let ns = self.near_stash(st[2]);
        if self.steady_path_on([was[0] + k[0], was[1] + k[1]], st, ns) {
            k
        } else if self.steady_path_on([was[0] + 0.5 * k[0], was[1] + 0.5 * k[1]], st, ns) {
            [0.5 * k[0], 0.5 * k[1]]
        } else {
            [0.0, 0.0]
        }
    }

    /// `mv_tiles_on`: mode 0 with the steady2 word's TILES bit.
    fn tiles_on(&self) -> bool {
        self.c.mode == 0 && self.c.has2(S2_TILES)
    }
    /// `mv_tile_of`: the tile of uv.
    fn tile_of(&self, uv: [f32; 2]) -> [i32; 2] {
        let (u, o) = (sat2(uv), self.c.out_size);
        [(u[0] * o[0] / TILE_PX).floor() as i32, (u[1] * o[1] / TILE_PX).floor() as i32]
    }
    /// `mv_tile_at`: a tile's texel, clamped to the grid (none bound: 0).
    fn tile_at(&self, t: [i32; 2]) -> [f32; 4] {
        self.tiles.map_or([0.0; 4], |g| g.load([t[0].clamp(0, g.w as i32 - 1), t[1].clamp(0, g.h as i32 - 1)]))
    }

    /// `tiles.hlsl`'s `mv_tiles`: N+1's tiles for these inputs (one texel a 32 x 32 tile of the picture: xy the largest
    /// motion of 8 x 8 points of it by render texels, zw the farthest surface's motion; backward, in shares).
    pub fn make_tiles(&self) -> Img {
        let o = self.c.out_size;
        let r = self.c.render_size;
        let grid = [(o[0] / TILE_PX).ceil() as u32, (o[1] / TILE_PX).ceil() as u32];
        let tsz = [TILE_PX / o[0], TILE_PX / o[1]];
        Img::new(grid[0], grid[1], |tx, ty| {
            let (mut best, mut far) = (-1.0f32, BIG);
            let (mut bv, mut fv) = ([0.0f32; 2], [0.0f32; 2]);
            for y in 0..8 {
                for x in 0..8 {
                    let pu = [(tx as f32 + (x as f32 + 0.5) / 8.0) * tsz[0], (ty as f32 + (y as f32 + 0.5) / 8.0) * tsz[1]];
                    let m = self.next_motion(pu);
                    let mt = [m[0] * r[0], m[1] * r[1]];
                    let l = mt[0] * mt[0] + mt[1] * mt[1];
                    if l > best {
                        best = l;
                        bv = m;
                    }
                    let nk = self.next_near(pu);
                    if nk < far {
                        far = nk;
                        fv = m;
                    }
                }
            }
            [bv[0], bv[1], fv[0], fv[1]]
        })
    }

    /// `cuts.hlsl`'s `mv_cut_motion`: N+1's raw motion copy at uv in shares (never N+1's stash: the cut pass binds only
    /// t3-t5, so STEADY's NEXT does not reach it).
    fn cut_motion(&self, uv: [f32; 2]) -> [f32; 2] {
        let l = self.next_motion.map_or([0.0; 4], |t| t.load(self.next_px(uv)));
        let s = self.c.motion_scale;
        clamp_half(finite_or_zero([l[0] * s[0], l[1] * s[1]]))
    }

    /// `cuts.hlsl`'s `mv_cut_near`: N+1's nearness from its raw depth copy (never N+1's stash).
    fn cut_near(&self, uv: [f32; 2]) -> f32 {
        let d = self.next_depth.map_or(0.0, |t| t.load(self.next_px(uv))[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
    }

    /// `cuts.hlsl`'s `mv_cuts`: the verdict texel [cut, N+1's mean motion, share failed, 1 + points judged], summed
    /// as the card does (each of 64 lanes over every 64th grid point, then the lanes in order).
    pub fn cut_verdict(&self) -> [f32; 4] {
        let own = self.c.has2(flag::STEADY2_CUTS_OWN);
        let [gx, gy] = CUTS_GRID;
        let mut t = [0.0f32; 4];
        for li in 0..64u32 {
            let mut lane = [0.0f32; 4];
            let mut g = li;
            while g < gx * gy {
                let pt = [((g % gx) as f32 + 0.5) / gx as f32, ((g / gx) as f32 + 0.5) / gy as f32];
                let m = self.cut_motion(pt);
                lane[0] += (m[0] * m[0] + m[1] * m[1]).sqrt();
                lane[1] += 1.0;
                let q = [pt[0] + m[0], pt[1] + m[1]];
                if own && q.iter().all(|v| (0.0..=1.0).contains(v)) {
                    let (kn, ks) = (self.cut_near(pt), self.steady_own_near(q));
                    lane[3] += 1.0;
                    if (ks - kn).abs() > CUTS_SAME * ks.max(kn) + 1e-7 {
                        lane[2] += 1.0;
                    }
                }
                g += 64;
            }
            for k in 0..4 {
                t[k] += lane[k];
            }
        }
        let m = t[0] / t[1].max(1.0);
        let fr = t[2] / t[3].max(1.0);
        let cut = (t[3] > CUTS_SEEN && fr > CUTS_FAIL) || m > CUTS_MEAN;
        [if cut { 1.0 } else { 0.0 }, m, fr, 1.0 + t[3]]
    }

    /// `mv_cut`: a cut judged for this slide (mode 0, STEADY2's CUTS: `slide::record` sets it only with N's stash
    /// and N+1's copies).
    pub fn cut(&self) -> bool {
        self.c.mode == 0 && self.c.has2(flag::STEADY2_CUTS) && self.cut_verdict()[0] > 0.5
    }

    /// `edgemotion.hlsl`'s `mv_edge_ground`: the 5 points around t move the edge's way (g, render texels; lg its length).
    fn edge_ground(&self, t: [f32; 2], g: [f32; 2], lg: f32) -> bool {
        let r = self.c.render_size;
        let one = |p: [f32; 2]| {
            let sv = self.steady_v(self.stash_at(p));
            let v = [sv[0] * r[0], sv[1] * r[1]];
            let lv = (v[0] * v[0] + v[1] * v[1]).sqrt();
            v[0] * g[0] + v[1] * g[1] > STEADY_GROUND_COS * lv * lg && lv >= STEADY_GROUND_SPEED * lg
        };
        let o = [STEADY_GROUND_REACH / self.c.out_size[0], STEADY_GROUND_REACH / self.c.out_size[1]];
        one(t) && one([t[0] + o[0], t[1]]) && one([t[0] - o[0], t[1]]) && one([t[0], t[1] + o[1]]) && one([t[0], t[1] - o[1]])
    }

    /// `mv_edge_motion`: the fallback's source `src` where every start left the picture (edge motion `em`).
    pub fn edge_motion(&self, x: [f32; 2], em: [f32; 2], src: [f32; 2]) -> [f32; 2] {
        let (a, r) = (self.c.a, self.c.render_size);
        let mt = [em[0] * r[0], em[1] * r[1]];
        let l = (mt[0] * mt[0] + mt[1] * mt[1]).sqrt();
        if l <= STEADY_CHASE_MOVER {
            return src;
        }
        let g = [-mt[0], -mt[1]];
        let ub = [x[0] + a * em[0], x[1] + a * em[1]];
        let on = |t: [f32; 2]| t.iter().all(|v| (0.0..=1.0).contains(v));
        if on(ub) && self.edge_ground(ub, g, l) {
            return ub;
        }
        let mut stp = [-mt[0] / l / r[0], -mt[1] / l / r[1]];
        let most = ((a * l + 1e-3).floor() as i32).min(STEADY_CHASE_MOST);
        if a * l > STEADY_CHASE_MOST as f32 {
            let k = a * l / STEADY_CHASE_MOST as f32;
            stp = [stp[0] * k, stp[1] * k];
        }
        for k in 1..=most {
            let t = [ub[0] + k as f32 * stp[0], ub[1] + k as f32 * stp[1]];
            if on(t) && self.edge_ground(t, g, l) {
                return t;
            }
        }
        x
    }

    /// `mv_two_own`: N's own phase-82 depth bound (a part that reads it on, as slide.rs binds it).
    fn two_own(&self) -> bool {
        self.n_depth.is_some()
            && self.c.has(flag::STEADY_GLASS | flag::STEADY_HALO | flag::STEADY_GAPS | flag::STEADY_SURFACE | flag::STEADY_STAY | flag::STEADY_NEEDLE)
    }

    /// `mv_two_own_lin`: N's own phase-82 nearness at uv, bilinear over its render texels.
    fn two_own_lin(&self, uv: [f32; 2]) -> f32 {
        let r = self.c.render_size;
        let u = sat2(uv);
        let p = [u[0] * r[0] - 0.5, u[1] * r[1] - 0.5];
        let i = [p[0].floor() as i32, p[1].floor() as i32];
        let f = [p[0] - i[0] as f32, p[1] - i[1] as f32];
        let at = |dx: i32, dy: i32| self.steady_own_near_at([i[0] + dx, i[1] + dy]);
        let (a0, a1, b0, b1) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
        let (top, bot) = (a0 + (a1 - a0) * f[0], b0 + (b1 - b0) * f[0]);
        top + (bot - top) * f[1]
    }

    /// `mv_two_cam`: cam_same at the landing bq's N+1 texel (its centre, raw depth and motion): 1, 0, or -1 unknown.
    fn two_cam(&self, bq: [f32; 2], own: bool) -> f32 {
        if !self.c.has2(two::CAM) {
            return -1.0;
        }
        let r = self.c.render_size;
        let px = self.next_px(bq);
        let c = [(px[0] as f32 + 0.5) / r[0], (px[1] as f32 + 0.5) / r[1]];
        let d = self.next_depth.map_or(0.0, |t| t.load(px)[0]);
        let mt = self.next_motion.map_or([0.0; 4], |t| t.load(px));
        let m = [mt[0] * self.c.motion_scale[0], mt[1] * self.c.motion_scale[1]];
        if d.is_nan() || !(self.near_next(d) > 1e-6) || m.iter().any(|v| !v.is_finite()) {
            return -1.0;
        }
        let m = clamp_half(m);
        let h = mul_sent(&self.c.cam_override, [c[0] * 2.0 - 1.0, 1.0 - c[1] * 2.0, d, 1.0]);
        if !(h[3] > 1e-8) {
            return -1.0;
        }
        let t = [h[0] / h[3], h[1] / h[3], h[2] / h[3]];
        let q = [t[0] * 0.5 + 0.5, 0.5 - t[1] * 0.5];
        let e = (((q[0] - c[0] - m[0]) * r[0]).powi(2) + ((q[1] - c[1] - m[1]) * r[1]).powi(2)).sqrt();
        if q.iter().any(|v| v.is_nan() || !(0.0..=1.0).contains(v)) || e > TWO_CAM_TEXELS {
            return -1.0;
        }
        let kp = self.near_next(t[2]);
        let kn = if own { self.two_own_lin(q) } else { self.near_stash(self.stash_at(q)[2]) };
        if (kp - kn).abs() <= TWO_CAM_TOL * kp.max(kn) + 1e-7 { 1.0 } else { 0.0 }
    }

    /// `mv_two_own_texel`: the stash's surface at uv is the texel's own by N's own depth (or taken as it is).
    fn two_own_texel(&self, uv: [f32; 2], own: bool) -> bool {
        if !own {
            return true;
        }
        let (ks, ko) = (self.near_stash(self.stash_at(uv)[2]), self.steady_own_near(uv));
        (ks - ko).abs() <= TWO_OWN_TOL * ks.max(ko) + 1e-7
    }

    /// `mv_two_same`: the landing (bq, bm, bn) is the surface N had at `was` by depth (the cameras, or 12 % on the near side),
    /// class (where known) and motion (where N at bq moved like it): (seen, the cameras said so).
    fn two_same(&self, bq: [f32; 2], bm: [f32; 2], bn: f32, was: [f32; 2]) -> (bool, bool) {
        let own = self.two_own();
        let sw = self.stash_at(was);
        let kn = if own { self.steady_own_near(was) } else { self.near_stash(sw[2]) };
        let cs = self.two_cam(bq, own);
        let mut same = if cs >= 0.0 { cs > 0.5 } else { kn <= bn * (1.0 + TWO_SURFACE) + 1e-7 };
        let like = self.steady_same_motion(bq, bm);
        if same && like && self.two_own_texel(was, own) && self.two_own_texel(bq, own) {
            same = class_of(sw[3]) & self.c.stencil_mask & 0xFF == class_of(self.stash_at(bq)[3]) & self.c.stencil_mask & 0xFF;
        }
        if same && like {
            // (Where the cameras said so, moving a mover's distance: GDFG's 0.35 edge guard in place of its 30 %.)
            let r = self.c.render_size;
            let g = [-bm[0] * r[0], -bm[1] * r[1]];
            let lg = (g[0] * g[0] + g[1] * g[1]).sqrt();
            let way = cs > 0.5 && lg > STEADY_CHASE_MOVER;
            let ground_way = |p: [f32; 2]| {
                let sv = self.steady_v(self.stash_at(p));
                let v = [sv[0] * r[0], sv[1] * r[1]];
                let lv = (v[0] * v[0] + v[1] * v[1]).sqrt();
                v[0] * g[0] + v[1] * g[1] > STEADY_GROUND_COS * lv * lg && lv >= STEADY_GROUND_SPEED * lg
            };
            let o = [1.0 / r[0], 1.0 / r[1]];
            same = [was, [was[0] + o[0], was[1]], [was[0] - o[0], was[1]], [was[0], was[1] + o[1]], [was[0], was[1] - o[1]]]
                .iter()
                .all(|&p| if way { ground_way(p) } else { self.steady_same_motion(p, bm) });
        }
        (same, cs > 0.5)
    }

    fn lands(&self, x: [f32; 2], q: [f32; 2], step: [f32; 2]) -> bool {
        let o = self.c.out_size;
        let e = (((q[0] + step[0] - x[0]) * o[0]).powi(2) + ((q[1] + step[1] - x[1]) * o[1]).powi(2)).sqrt();
        let sl = ((step[0] * o[0]).powi(2) + (step[1] * o[1]).powi(2)).sqrt();
        let inside = q.iter().all(|v| (0.0..=1.0).contains(v));
        inside && e < 1.0 + 0.05 * sl
    }

    /// `mv_find_next` (mode 0): (landed and seen in N, the source uv in N, N+1's nearness).
    pub fn find_next(&self, x: [f32; 2]) -> (bool, [f32; 2], f32) {
        let n = self.find_next_full(x);
        (n.seen, n.src, n.n1)
    }

    /// `mv_find_next` with its out arguments `landed` and `kept_far`.
    pub fn find_next_full(&self, x: [f32; 2]) -> Next {
        let s = 1.0 - self.c.a;
        let off = self.offsets();
        let mut cand = [[0.0f32; 2]; 7];
        cand[0] = self.next_motion(x);
        // (N's own motion turned back: where a fast surface came from, beyond the starts around.)
        if self.c.has(flag::STASH) {
            let st = self.stash_at(x);
            cand[6] = [-st[0], -st[1]];
        }
        let mut far = BIG;
        let mut bg = cand[0];
        for k in 0..4 {
            let at = [x[0] + off[k][0], x[1] + off[k][1]];
            cand[k + 2] = self.next_motion(at);
            let nk = self.next_near(at);
            if nk < far {
                far = nk;
                bg = cand[k + 2];
            }
        }
        // (TILES: x's tile's farthest surface's motion is the background's; wide where a tile within two moves more
        // than a tile a frame.)
        let tl = self.tiles_on();
        let tc = self.tile_of(x);
        let mut wide = false;
        if tl {
            let t = self.tile_at(tc);
            bg = [t[2], t[3]];
            let o = self.c.out_size;
            let mut big = 0.0f32;
            for j in -2..=2 {
                for i in -2..=2 {
                    let t = self.tile_at([tc[0] + i, tc[1] + j]);
                    big = big.max(((t[0] * o[0] / TILE_PX).powi(2) + (t[1] * o[1] / TILE_PX).powi(2)).sqrt());
                }
            }
            wide = big > 1.0;
        }
        let (mut found, mut bn, mut bq, mut bm) = (false, -BIG, x, [0.0f32; 2]);
        // (EDGEMOTION: whether any start stayed on the picture; the motion of the start that left it missing least.)
        let (mut any_in, mut be, mut em) = (false, BIG, cand[0]);
        let mut start = |v0: [f32; 2]| {
            let mut q = [x[0] - s * v0[0], x[1] - s * v0[1]];
            let mut m = self.next_motion(q);
            for _ in 0..if wide { 6 } else { 3 } {
                q = [x[0] - s * m[0], x[1] - s * m[1]];
                m = self.next_motion(q);
            }
            let n = self.next_near(q);
            if self.lands(x, q, [s * m[0], s * m[1]]) && (!found || n > bn) {
                found = true;
                bn = n;
                bq = q;
                bm = m;
            }
            let o = self.c.out_size;
            let e = (((q[0] + s * m[0] - x[0]) * o[0]).powi(2) + ((q[1] + s * m[1] - x[1]) * o[1]).powi(2)).sqrt();
            if q.iter().all(|v| (0.0..=1.0).contains(v)) {
                any_in = true;
            } else if e < be {
                be = e;
                em = m;
            }
        };
        for c in cand {
            start(c);
        }
        // (TILES: the 3 x 3 tiles' largest motions, then (wide) the 5 x 5 ring's; none within half a render texel of x's
        // own motion or of none.)
        if tl {
            let r = self.c.render_size;
            let len = |v: [f32; 2]| ((v[0] * r[0]).powi(2) + (v[1] * r[1]).powi(2)).sqrt();
            for ring in [false, true] {
                for j in -2..=2i32 {
                    for i in -2..=2i32 {
                        let on_ring = i.abs() == 2 || j.abs() == 2;
                        if on_ring != ring || (on_ring && !wide) {
                            continue;
                        }
                        let t = self.tile_at([tc[0] + i, tc[1] + j]);
                        let v0 = [t[0], t[1]];
                        if len([v0[0] - cand[0][0], v0[1] - cand[0][1]]) >= 0.5 && len(v0) >= 0.5 {
                            start(v0);
                        }
                    }
                }
            }
        }
        // (STEADY's DIL: onto a thin surface of N+1 around the landing.)
        if self.c.has(flag::STEADY_DIL) {
            self.steady_land(x, s, &mut found, &mut bq, &mut bm, &mut bn);
        }
        // (STEADY's NEEDLE: a landing in a jitter puncture of a nearer surface N had is that surface's.)
        // (Around the landing, else (or nothing landed) around where N's own motion at x turned back puts x in N+1.)
        if self.c.has(flag::STEADY_NEEDLE) && self.c.has(flag::STASH) && self.n_depth.is_some() {
            let floor = if found { bn } else { 0.0 };
            let at_land = if found { self.steady_needle(x, s, bq, floor) } else { None };
            let six = [x[0] - s * cand[6][0], x[1] - s * cand[6][1]];
            if let Some((q2, m2, n2)) = at_land.or_else(|| self.steady_needle(x, s, six, floor)) {
                found = true;
                bq = q2;
                bm = m2;
                bn = n2;
            }
        }
        let n1 = if found { bn } else { far };
        if found {
            let src = [bq[0] + bm[0], bq[1] + bm[1]];
            if !self.c.has(flag::STASH) {
                return Next { seen: true, src, n1, landed: true, kept_far: false };
            }
            // (As the shader: "covered" is `>`, the search's "seen" is `<=`; they differ only on NaN.)
            let limit = bn * (1.0 + DEPTH_TOL) + 1e-6;
            let mut covered = self.near_stash(self.stash_at(src)[2]) > limit;
            // (TWOSIDED: GDFG's two-sided test in its place.)
            let mut by_cam = false;
            if self.c.has2(two::ON) {
                let (same, cam) = self.two_same(bq, bm, bn, src);
                covered = !same;
                by_cam = cam;
            }
            // (STEADY's BEHIND: another mover there, nearer by less than the tolerance (a tyre over its road): covered;
            // not where TWOSIDED's cameras said it is N's surface there.)
            let behind = self.c.has(flag::STEADY_BEHIND);
            if !covered && behind && !by_cam && self.steady_behind(src, bm, bn) {
                covered = true;
            }
            // (STEADY's STILL: a nearer surface that moved with the landed one revealed nothing.)
            // (STEADY's GLASS: N's own depth from before the glass says what N covered.)
            if covered && self.c.has(flag::STEADY_GLASS) && self.n_depth.is_some() && self.steady_glass(src, bm, bn) {
                covered = false;
            }
            // (STEADY's HALO: covered only by the stash's 3 x 3, its surface moving with the landed one within 15 %.)
            if covered && self.c.has(flag::STEADY_HALO) && self.n_depth.is_some() && self.steady_halo(src, bm, bn) {
                covered = false;
            }
            if covered && self.c.has(flag::STEADY_STILL) && self.steady_still(src, bm) {
                covered = false;
            }
            if covered && self.c.has(flag::STEADY_MASKS) && level_of(self.stash_at(src)[3]) >= STEADY_MASK_LEVEL - 1e-4 {
                covered = false;
            }
            // (STEADY's REVEAL: a classed nearer surface that moved with the landed one is that mover, receded.)
            if covered && self.c.has(flag::STEADY_REVEAL) && self.steady_same_mover(src, bm, bn) {
                covered = false;
            }
            // (STEADY's STAY: N's nearer surface still beside the landing in N+1, moving with it: it uncovered nothing.)
            if covered && self.c.has(flag::STEADY_STAY) && self.n_depth.is_some() && self.steady_stay(bq, bm, bn, src) {
                covered = false;
            }
            // (STEADY's MOTION, last (the rules above read the stash at `was` alone, fooled at a subject's edge): N's surface
            // at `was` (or a texel around) moved unlike the landing, N's at bq like it.)
            if !covered && !by_cam && self.c.has(flag::STEADY_MOTION) && self.steady_motion(bq, bm, bn, src) {
                covered = true;
            }
            let seen = |t: [f32; 2]| self.near_stash(self.stash_at(t)[2]) <= limit && !(behind && self.steady_behind(t, bm, bn));
            // (BACK's GHOST: N's colour at src moved with another surface: revealed. Last: nothing above clears it.)
            if !covered && self.back_at(src) & crate::gdfg::mudvision::back::bit::GHOST != 0 {
                covered = true;
            }
            if !covered {
                // (STEADY's PATH: the source on the surface's curved, nearness-timed path; 0 where it does not apply.)
                let src = if self.c.has(flag::STEADY_PATH) {
                    let k = self.steady_path(src, bm, bn);
                    if k != [0.0, 0.0] { [src[0] + k[0], src[1] + k[1]] } else { src }
                } else {
                    src
                };
                return Next { seen: true, src, n1, landed: true, kept_far: false };
            }
            // (STEADY's GAPS: seen through a tiny gap, the nearest N texel at its depth by N's own depth.)
            // (BEHIND's skip is not asked of GAPS' rings, as the shader: the stash at the gap is the 3 x 3 of the leaves.)
            if self.c.has(flag::STEADY_GAPS)
                && self.n_depth.is_some()
                && let Some(g) = self.steady_gaps(bq, bm, bn, src)
            {
                return Next { seen: false, src: g, n1, landed: true, kept_far: false };
            }
            let surface_kept = |t: [f32; 2]| self.c.has(flag::STEADY_SURFACE) && self.n_depth.is_some() && !self.steady_surface(t, bn);
            // (STEADY's CHASE: first along the landing's own motion line, out from under what covered it.)
            if self.c.has(flag::STEADY_CHASE)
                && let Some(t) = self.steady_chase(src, bm, bn, &seen)
            {
                return Next { seen: false, src: t, n1, landed: true, kept_far: surface_kept(t) };
            }
            let px = [1.0 / self.c.out_size[0], 1.0 / self.c.out_size[1]];
            let dirs = [[-px[0], 0.0], [px[0], 0.0], [0.0, -px[1]], [0.0, px[1]]];
            let mut r = 4;
            while r <= 32 {
                for d in dirs {
                    let t = [src[0] + d[0] * r as f32, src[1] + d[1] * r as f32];
                    if t.iter().all(|v| (0.0..=1.0).contains(v)) && seen(t) && self.steady_ground(t, bm) && self.back_at(t) & crate::gdfg::mudvision::back::bit::GHOST == 0 {
                        // (STEADY's SURFACE: a point not of the landed surface by N's own depth is no N point at its
                        // depth: kept_far, so a classed point keeps N's own; src stays t for the rest, as before.)
                        let other = self.c.has(flag::STEADY_SURFACE) && self.n_depth.is_some() && !self.steady_surface(t, bn);
                        return Next { seen: false, src: t, n1, landed: true, kept_far: other };
                    }
                }
                r *= 2;
            }
        }
        // (Landed and covered with no N point at its depth around: kept_far; or nothing landed.)
        let a = self.c.a;
        let mut src = sat2([x[0] + a * bg[0], x[1] + a * bg[1]]);
        // (EDGEMOTION: every start left the picture.)
        if !found && !any_in && self.c.has(flag::STASH) && self.c.has2(flag::STEADY2_EDGEMOTION) {
            src = self.edge_motion(x, em, src);
        }
        Next { seen: false, src, n1, landed: found, kept_far: found }
    }

    /// `mv_find_own` (modes 1 and 2): (landed, the source uv in N).
    pub fn find_own(&self, x: [f32; 2]) -> (bool, [f32; 2]) {
        let a = self.c.a;
        let off = self.offsets();
        let mut cand = [[0.0f32; 2]; 6];
        cand[0] = self.own_motion(x);
        for k in 0..4 {
            cand[k + 2] = self.own_motion([x[0] + off[k][0], x[1] + off[k][1]]);
        }
        let (mut found, mut bn, mut bq) = (false, -BIG, x);
        for c in cand {
            let mut q = [x[0] - a * c[0], x[1] - a * c[1]];
            let mut v = self.own_motion(q);
            for _ in 0..3 {
                q = [x[0] - a * v[0], x[1] - a * v[1]];
                v = self.own_motion(q);
            }
            let n = self.near_stash(self.stash_at(q)[2]);
            if self.lands(x, q, [a * v[0], a * v[1]]) && (!found || n > bn) {
                found = true;
                bn = n;
                bq = q;
            }
        }
        if found { (true, bq) } else { (false, sat2([x[0] - a * cand[0][0], x[1] - a * cand[0][1]])) }
    }

    /// The `slide` entry for one target pixel.
    pub fn point(&self, p: [i32; 2]) -> Point {
        let o = self.c.out_size;
        let last = [o[0] as i32 - 1, o[1] as i32 - 1];
        let x = [(p[0] as f32 + 0.5) / o[0], (p[1] as f32 + 0.5) / o[1]];
        let fin = rgb(self.fin.load(p));
        // (CUTS: N, unmoved, with its HUD.)
        if self.cut() {
            return Point { rgb: fin, src: x, found: true, hud: 1.0 };
        }
        let mut hud = 0.0f32;
        if self.c.has(flag::HUDLESS) {
            for hy in -1..=1 {
                for hx in -1..=1 {
                    let q = [(p[0] + hx).clamp(0, last[0]), (p[1] + hy).clamp(0, last[1])];
                    let (cq, hq) = (rgb(self.fin.load(q)), rgb(self.n.load(q)));
                    let d = maxc([(cq[0] - hq[0]).abs(), (cq[1] - hq[1]).abs(), (cq[2] - hq[2]).abs()]) / (maxc(hq) + 0.1);
                    hud = hud.max(smoothstep(self.c.ui_tol, self.c.ui_tol + 0.04, d));
                }
            }
        }
        if hud > 0.999 {
            return Point { rgb: fin, src: x, found: true, hud };
        }
        // (`mv_input_rotate`: the input camera's uv offset.)
        let r = self.c.input_rot;
        let xs = if self.c.has(flag::INPUT_CAM) { [x[0] + r[0], x[1] + r[1]] } else { x };
        // (BACK's STATIC: N's own point, unmoved; not where the follow moves x.)
        let moves = |p: [f32; 2]| matches!(self.follow, Some(f) if self.c.has(flag::FOLLOW) && f(p) != p);
        let held = self.back_at(x) & crate::gdfg::mudvision::back::bit::STATIC != 0 && !moves(x);
        let (found, own_src, n1, landed, kept_far) = if held {
            (true, x, 0.0, true, false)
        } else if self.c.mode == 0 {
            let n = self.find_next_full(xs);
            (n.seen, n.src, n.n1, n.landed, n.kept_far)
        } else {
            let (f, s) = self.find_own(xs);
            (f, s, 0.0, f, false)
        };
        let src = match self.follow {
            Some(f) if self.c.has(flag::FOLLOW) && !held => f(own_src),
            _ => own_src,
        };
        let followed = src != own_src;
        let filled = if !found && self.c.has(flag::FILL) { self.fill.and_then(|f| f(p)) } else { None };
        let mut c = filled.unwrap_or_else(|| {
            let c = self.cubic(src);
            if self.c.has(flag::STEADY_SHARP) { self.steady_sharp(src, c) } else { c }
        });
        if self.c.has(flag::STASH) {
            let w = self.stash_at(x)[3];
            let own = rgb(self.n.load(p));
            // (STEADY's REVEAL: only where nothing landed, or a revealed landing found no N point around.)
            let none = if self.c.has(flag::STEADY_REVEAL) { !landed || kept_far } else { !found };
            if none && class_of(w) & self.c.stencil() != 0 {
                // (STEADY's CLASSMOVE, with REVEAL: N's point carried by its own motion, as slides 0-1, never N unmoved at p.)
                c = if self.c.has(flag::STEADY_REVEAL) && self.c.has(flag::STEADY_CLASSMOVE) {
                    let (_, o) = self.find_own(xs);
                    let k = self.cubic(o);
                    if self.c.has(flag::STEADY_SHARP) { self.steady_sharp(o, k) } else { k }
                } else {
                    own
                };
            }
            if !self.c.has(flag::STEADY_REACT) {
                c = lerp3(c, own, ((level_of(w) * 7.0 - 1.0) / 6.0).clamp(0.0, 1.0));
            }
        }
        if self.c.has(flag::SHADOW)
            && !followed
            && !held
            && let Some(f) = self.shadow
        {
            // (slide.hlsl: `mv_shadow_adjust_at` at the landing when mode 0 found it, else `mv_shadow_adjust`
            // finding its own; the closure stands for both, handed the depth at the landing or 0.)
            let depth = if found && self.c.mode == 0 { if self.c.has(flag::INVERTED) { n1 } else { 1.0 - n1 } } else { 0.0 };
            c = f(c, p, depth);
        }
        if self.c.has(flag::REFLECT) {
            c = self.reflect_at(c, p, src);
        }
        Point { rgb: lerp3(c, fin, hud), src, found, hud }
    }

    /// `mv_reflect`: the change of N+1's reflection layer between where the surface was (src, shares) and where
    /// it is now (p), weighted by `a` and by how much reflection is at p; never below 0.
    pub fn reflect_at(&self, c: [f32; 3], p: [i32; 2], src: [f32; 2]) -> [f32; 3] {
        if !self.c.has(flag::REFLECT) {
            return c;
        }
        let o = self.c.out_size;
        let uv_p = [(p[0] as f32 + 0.5) / o[0], (p[1] as f32 + 0.5) / o[1]];
        if src.iter().any(|v| !(0.0..=1.0).contains(v)) {
            return c;
        }
        let read = |uv: [f32; 2]| self.reflect.map_or([0.0; 3], |t| {
            let v = t.sample(uv);
            [v[0], v[1], v[2]]
        });
        let (rp, rs) = (read(uv_p), read(src));
        let w = (maxc(rp) * 4.0).clamp(0.0, 1.0);
        let k = self.c.a.clamp(0.0, 1.0) * w;
        [(c[0] + k * (rp[0] - rs[0])).max(0.0), (c[1] + k * (rp[1] - rs[1])).max(0.0), (c[2] + k * (rp[2] - rs[2])).max(0.0)]
    }

    /// The whole slide (alpha 1).
    pub fn slide(&self) -> Img {
        let (w, h) = (self.c.out_size[0] as u32, self.c.out_size[1] as u32);
        Img::new(w, h, |x, y| {
            let c = self.point([x as i32, y as i32]).rgb;
            [c[0], c[1], c[2], 1.0]
        })
    }
}

impl Default for Inputs<'_> {
    fn default() -> Self {
        // (Only for struct update syntax in tests; the pictures are a leaked 1 x 1 black.)
        let z: &'static Img = Box::leak(Box::new(Inputs::zero()));
        Inputs {
            n: z,
            fin: z,
            stash: None,
            next_motion: None,
            next_depth: None,
            n_depth: None,
            next_stash: None,
            reflect: None,
            tiles: None,
            c: Consts::plain([1, 1], 0.5, 0, 0),
            fill: None,
            shadow: None,
            follow: None,
            back: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u32 = 32;

    /// A picture whose every pixel is different (so any wrong source shows), smooth enough for exact centres.
    fn ramp() -> Img {
        Img::new(S, S, |x, y| [x as f32 / 31.0, y as f32 / 31.0, ((x * 7 + y * 3) % 32) as f32 / 31.0, 1.0])
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn layout_follows_the_cbuffer_in_common_hlsl() {
        // Parse `cbuffer MvConst` and lay it out with HLSL's packing (no field straddles a 16-byte row).
        let src = include_str!("common.hlsl");
        let body = src.split("cbuffer MvConst").nth(1).expect("cbuffer MvConst");
        let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
        let mut got = Vec::new();
        let mut at = 0usize;
        for decl in body.split(';').map(str::trim).filter(|d| !d.is_empty()) {
            let (ty, names) = decl.split_once(char::is_whitespace).unwrap();
            let words = match ty {
                "float4x4" => 16,
                "float4" | "uint4" => 4,
                "float2" | "uint2" => 2,
                "float" | "uint" | "int" => 1,
                t => panic!("type {t}"),
            };
            for n in names.split(',').map(str::trim) {
                if words >= 4 || at / 4 != (at + words - 1) / 4 {
                    at = at.div_ceil(4) * 4;
                }
                got.push((n.to_string(), at, words));
                at += words;
            }
        }
        assert_eq!(at, CONSTANTS, "62 words");
        let mut want = 0;
        for ((name, off, words), (f, n)) in got.iter().zip(FIELDS.iter().filter(|f| f.1 > 0)) {
            assert_eq!((name.as_str(), *off, *words), (*f, want, *n));
            want += n;
        }
        assert!(src.contains(&format!("num32BitConstants={CONSTANTS}")));
    }

    #[test]
    fn constants_pack_in_order() {
        let mut c = Consts::plain([S, S], 0.25, 2, flag::STASH | flag::HUDLESS);
        c.cam_override[0][3] = 7.0;
        c.stash_share = [1.0, 0.5];
        let w = c.pack();
        assert_eq!(w[3], 7.0f32.to_bits(), "rows sent in order");
        assert_eq!(w[48], 0.25f32.to_bits());
        assert_eq!(w[49], 2);
        assert_eq!(w[50], flag::STASH | flag::HUDLESS);
        assert_eq!(w[52], 32.0f32.to_bits());
        // (The classes in the low 8 bits, STEADY2 above: `plain` sets EDGEMOTION, the switches' default.)
        assert_eq!(w[60], 0xFF | flag::STEADY2_EDGEMOTION);
        assert_eq!(w[61], 0xFFFF | (32768 << 16));
        let back = unpack_share(w[61]);
        assert!((back[1] - 0.5).abs() < 1.0 / 65535.0);
    }

    #[test]
    fn a_sent_matrix_multiplies_as_m_times_v() {
        let mut m = UNIT;
        m[0][3] = 0.25; // x += 0.25 w
        m[3][3] = 2.0;
        assert_eq!(mul_sent(&m, [1.0, 2.0, 3.0, 1.0]), [1.25, 2.0, 3.0, 2.0]);
    }

    #[test]
    fn class_and_level_decode_as_gdfg() {
        for cls in 0..32u32 {
            for lvl in 0..8u32 {
                let w = (cls * 8 + lvl) as f32;
                assert_eq!(class_of(w), cls);
                assert!((level_of(w) - lvl as f32 / 7.0).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn samplers_are_exact_at_texel_centres() {
        let n = ramp();
        let i = Inputs { n: &n, c: Consts::plain([S, S], 0.5, 0, 0), ..Default::default() };
        for (x, y) in [(0, 0), (5, 9), (31, 31), (16, 3)] {
            let uv = [(x as f32 + 0.5) / 32.0, (y as f32 + 0.5) / 32.0];
            let want = rgb(n.at(x, y));
            assert!(close(rgb(n.sample(uv)), want));
            assert!(close(i.cubic(uv), want));
        }
        // Halfway between two texels the bilinear read is their mean.
        let m = n.sample([6.0 / 32.0, 3.5 / 32.0]);
        assert!((m[0] - (5.0 + 6.0) / 2.0 / 31.0).abs() < 1e-6);
    }

    /// N+1 with every point moved by `d` pixels from N (its backward motion -d).
    fn uniform_next(d: [f32; 2]) -> Img {
        Img::fill(S, S, [-d[0], -d[1], 0.0, 0.0])
    }

    #[test]
    fn no_motion_shows_n_at_any_time() {
        let n = ramp();
        let mo = uniform_next([0.0, 0.0]);
        for a in [0.0, 0.25, 0.5, 1.0] {
            let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c: Consts::plain([S, S], a, 0, 0), ..Default::default() };
            assert_eq!(i.slide().px.iter().map(|p| rgb(*p)).collect::<Vec<_>>(), n.px.iter().map(|p| rgb(*p)).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_pan_moves_the_scene_by_a_of_the_motion() {
        // Every point moves 8 px right and 4 down from N to N+1: at a the slide is N moved by a of that, so the
        // target x reads N at x - a d (points whose N+1 partner x + (1 - a) d is inside the picture).
        let n = ramp();
        let mo = uniform_next([8.0, 4.0]);
        for a in [0.25f32, 0.5, 0.75, 1.0] {
            let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c: Consts::plain([S, S], a, 0, 0), ..Default::default() };
            for (x, y) in [(12i32, 12i32), (20, 16), (22, 24)] {
                let pt = i.point([x, y]);
                assert!(pt.found);
                let sx = x as f32 - a * 8.0;
                let sy = y as f32 - a * 4.0;
                assert!((pt.src[0] * 32.0 - 0.5 - sx).abs() < 1e-4 && (pt.src[1] * 32.0 - 0.5 - sy).abs() < 1e-4, "a {a} at {x},{y}: {:?}", pt.src);
                if sx.fract() == 0.0 && sy.fract() == 0.0 {
                    assert!(close(pt.rgb, rgb(n.at(sx as u32, sy as u32))));
                }
            }
        }
    }

    #[test]
    fn at_a_one_the_slide_is_n_moved_onto_n1() {
        let n = ramp();
        let mo = uniform_next([4.0, 0.0]);
        let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c: Consts::plain([S, S], 1.0, 0, 0), ..Default::default() };
        let out = i.slide();
        for x in 4..S {
            assert!(close(rgb(out.at(x, 10)), rgb(n.at(x - 4, 10))));
        }
    }

    /// A bright square 8 px wide moving 4 px right (N at x 8..16, N+1 at 12..20, rows 8..24) over a still,
    /// far, dark floor. N+1's depth larger near (INVERTED); the stash's depth too (STASH_NEAR).
    struct Square {
        n: Img,
        motion: Img,
        depth: Img,
        stash: Img,
    }
    fn square() -> Square {
        let on_n = |x: u32, y: u32| (8..16).contains(&x) && (8..24).contains(&y);
        let on_n1 = |x: u32, y: u32| (12..20).contains(&x) && (8..24).contains(&y);
        Square {
            n: Img::new(S, S, |x, y| if on_n(x, y) { [1.0, 1.0, 1.0, 1.0] } else { [0.1, 0.2, 0.3, 1.0] }),
            motion: Img::new(S, S, |x, y| if on_n1(x, y) { [-4.0, 0.0, 0.0, 0.0] } else { [0.0; 4] }),
            depth: Img::new(S, S, |x, y| if on_n1(x, y) { [0.9, 0.0, 0.0, 0.0] } else { [0.1, 0.0, 0.0, 0.0] }),
            stash: Img::new(S, S, |x, y| if on_n(x, y) { [0.0, 0.0, 0.9, 0.0] } else { [0.0, 0.0, 0.1, 0.0] }),
        }
    }

    #[test]
    fn a_moving_square_is_halfway_at_half() {
        let s = square();
        let c = Consts::plain([S, S], 0.5, 0, flag::INVERTED | flag::STASH | flag::STASH_NEAR);
        let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, ..Default::default() };
        // Inside the square at a = 0.5 (x 10..18): N's square.
        for x in 11..17 {
            let pt = i.point([x, 16]);
            assert!(pt.found, "x {x}");
            assert!(close(pt.rgb, [1.0, 1.0, 1.0]), "x {x}: {:?}", pt.rgb);
        }
        // Just left of it (x 8..10): the floor N's square covered; revealed, read from the floor around.
        let pt = i.point([9, 16]);
        assert!(!pt.found);
        assert!(close(pt.rgb, [0.1, 0.2, 0.3]), "{:?}", pt.rgb);
        // Far away: the floor, unmoved.
        assert!(close(i.point([28, 16]).rgb, [0.1, 0.2, 0.3]));
    }

    /// The square classed (a car, class 1: stash w 8) in N's stash, mode 0 with every STEADY part (`flags`).
    fn classed_square(flags: u32) -> (Square, Consts) {
        let mut s = square();
        s.stash = Img::new(S, S, |x, y| {
            let mut v = s.stash.at(x, y);
            if v[2] == 0.9 {
                // (Its true motion, N-1 to N: 4 px right.)
                v[0] = 4.0 / S as f32;
                v[3] = 8.0;
            }
            v
        });
        (s, Consts::plain([S, S], 0.5, 0, flag::INVERTED | flag::STASH | flag::STASH_NEAR | flags))
    }

    #[test]
    fn a_revealed_point_beside_a_classed_mover_shows_the_floor() {
        // (The doubled crossarm, the copy of a car's rear: the floor the classed square uncovered landed and was
        // revealed; it is the floor, not N's square left where it was.)
        let (s, c) = classed_square(crate::gdfg::mudvision::steady::flag::ALL);
        let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, ..Default::default() };
        let pt = i.point([9, 16]);
        assert!(!pt.found);
        assert!(close(pt.rgb, [0.1, 0.2, 0.3]), "{:?}", pt.rgb);
        for x in 11..17 {
            assert!(close(i.point([x, 16]).rgb, [1.0, 1.0, 1.0]), "x {x}");
        }
        assert!(close(i.point([28, 16]).rgb, [0.1, 0.2, 0.3]));
    }

    #[test]
    fn without_reveal_a_revealed_classed_point_keeps_n_as_before() {
        let (s, c) = classed_square(crate::gdfg::mudvision::steady::flag::ALL & !flag::STEADY_REVEAL);
        let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, ..Default::default() };
        assert!(close(i.point([9, 16]).rgb, [1.0, 1.0, 1.0]));
    }

    #[test]
    fn a_classed_point_where_nothing_lands_keeps_n_in_mode_0() {
        // (The scene moves 16 px left: at the left columns every start lands left of the picture; a classed point
        // there keeps N's own pixel with REVEAL and without, never the background carried on.)
        let n = ramp();
        let mo = uniform_next([-16.0, 0.0]);
        let depth = Img::fill(S, S, [0.5, 0.0, 0.0, 0.0]);
        let st = Img::fill(S, S, [0.0, 0.0, 0.5, 8.0]);
        let all = crate::gdfg::mudvision::steady::flag::ALL;
        for steady in [all, all & !flag::STEADY_REVEAL, 0] {
            let c = Consts::plain([S, S], 0.5, 0, flag::INVERTED | flag::STASH | flag::STASH_NEAR | steady);
            let i = Inputs { n: &n, fin: &n, stash: Some(&st), next_motion: Some(&mo), next_depth: Some(&depth), c, ..Default::default() };
            let next = i.find_next_full([2.5 / S as f32, 4.5 / S as f32]);
            assert!(!next.landed && !next.seen, "{steady:#x}");
            assert!(close(i.point([2, 4]).rgb, rgb(n.at(2, 4))), "{steady:#x}");
        }
    }

    #[test]
    fn without_the_stash_the_covered_floor_shows_ns_square() {
        // The ghost the stash's depth test exists for: with no stash, N at the landing is taken as it is.
        let s = square();
        let c = Consts::plain([S, S], 0.5, 0, flag::INVERTED);
        let i = Inputs { n: &s.n, fin: &s.n, next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, ..Default::default() };
        let pt = i.point([9, 16]);
        assert!(pt.found);
        assert!(close(pt.rgb, [1.0, 1.0, 1.0]));
    }

    #[test]
    fn the_fill_takes_revealed_points_when_asked() {
        let s = square();
        let fill = |_: [i32; 2]| Some([0.0, 1.0, 0.0]);
        let c = Consts::plain([S, S], 0.5, 0, flag::INVERTED | flag::STASH | flag::STASH_NEAR | flag::FILL);
        let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, fill: Some(&fill), ..Default::default() };
        assert_eq!(i.point([9, 16]).rgb, [0.0, 1.0, 0.0]);
        assert!(close(i.point([14, 16]).rgb, [1.0, 1.0, 1.0]), "landed points are not filled");
    }

    #[test]
    fn gap_mode_carries_n_on_along_its_own_motion() {
        // Mode 1: N's stash says everything moved 4 px right from N-1 to N; at a the slide reads N at x - a v.
        let n = ramp();
        let st = Img::fill(S, S, [4.0 / 32.0, 0.0, 0.5, 0.0]);
        for a in [0.5f32, 1.0] {
            let c = Consts::plain([S, S], a, 1, flag::STASH);
            let i = Inputs { n: &n, fin: &n, stash: Some(&st), c, ..Default::default() };
            for x in 6..S as i32 {
                let pt = i.point([x, 7]);
                assert!(pt.found);
                let sx = x as f32 - a * 4.0;
                assert!((pt.src[0] * 32.0 - 0.5 - sx).abs() < 1e-4);
                if sx.fract() == 0.0 {
                    assert!(close(pt.rgb, rgb(n.at(sx as u32, 7))));
                }
            }
        }
    }

    #[test]
    fn camera_mode_moves_the_world_but_not_classed_surfaces() {
        // Mode 2: a camera override that shifts every point 0.25 NDC right (= 4 px at 32) gives the world the
        // motion of the gap test; class 1 (a car) keeps the stash's own motion (none here).
        let n = ramp();
        let st = Img::new(S, S, |x, _| if x >= 24 { [0.0, 0.0, 0.5, 8.0] } else { [0.0, 0.0, 0.5, 0.0] });
        let mut c = Consts::plain([S, S], 1.0, 2, flag::STASH);
        c.cam_override[0][3] = 0.25;
        c.stencil_mask = 1;
        let i = Inputs { n: &n, fin: &n, stash: Some(&st), c, ..Default::default() };
        let pt = i.point([12, 5]);
        assert!((pt.src[0] * 32.0 - 0.5 - 8.0).abs() < 1e-4, "{:?}", pt.src);
        assert!(close(pt.rgb, rgb(n.at(8, 5))));
        let car = i.point([28, 5]);
        assert!((car.src[0] * 32.0 - 0.5 - 28.0).abs() < 1e-4, "{:?}", car.src);
    }

    #[test]
    fn the_hud_stays_put() {
        // N's final has a HUD block at x 2..6 that its HUD-less picture lacks: there the slide is N's final,
        // unmoved, whatever the motion; one pixel past the block's 3 x 3 the scene moves.
        let n = ramp();
        let fin = Img::new(S, S, |x, y| if (2..6).contains(&x) && (2..6).contains(&y) { [1.0, 0.0, 1.0, 1.0] } else { n.at(x, y) });
        let mo = uniform_next([4.0, 0.0]);
        let i = Inputs { n: &n, fin: &fin, next_motion: Some(&mo), c: Consts::plain([S, S], 0.5, 0, flag::HUDLESS), ..Default::default() };
        let p = i.point([3, 3]);
        assert_eq!((p.rgb, p.hud), ([1.0, 0.0, 1.0], 1.0));
        assert_eq!(i.point([6, 3]).hud, 1.0, "the 3 x 3 reaches one pixel out");
        let q = i.point([10, 3]);
        assert_eq!(q.hud, 0.0);
        assert!(close(q.rgb, rgb(n.at(8, 3))));
        // Without the flag there is no HUD rule.
        let i2 = Inputs { c: Consts::plain([S, S], 0.5, 0, 0), ..i };
        assert_eq!(i2.point([3, 3]).hud, 0.0);
    }

    #[test]
    fn reactive_points_pull_toward_n() {
        let n = ramp();
        let mo = uniform_next([4.0, 0.0]);
        // Level 7 (full), 4 (half of 2..7 → (4-1)/6), 1 (none: what the stash holds with no masks).
        for (lvl, pull) in [(7.0f32, 1.0f32), (4.0, 0.5), (1.0, 0.0)] {
            let st = Img::fill(S, S, [0.0, 0.0, 0.5, lvl]);
            let i = Inputs { n: &n, fin: &n, stash: Some(&st), next_motion: Some(&mo), c: Consts::plain([S, S], 0.5, 0, flag::STASH), ..Default::default() };
            let moved = rgb(n.at(18, 9));
            let own = rgb(n.at(20, 9));
            assert!(close(i.point([20, 9]).rgb, lerp3(moved, own, pull)), "level {lvl}");
        }
    }

    #[test]
    fn a_classed_point_that_does_not_land_keeps_n() {
        // Mode 1 with motion that leaves the picture: nothing lands at the left edge; a classed point there
        // keeps N's own pixel, an unclassed one stretches the edge.
        let n = ramp();
        for (w, want_own) in [(8.0f32, true), (0.0, false)] {
            let st = Img::fill(S, S, [0.4, 0.0, 0.5, w]);
            let i = Inputs { n: &n, fin: &n, stash: Some(&st), c: Consts::plain([S, S], 1.0, 1, flag::STASH), ..Default::default() };
            let pt = i.point([2, 4]);
            assert!(!pt.found);
            assert_eq!(close(pt.rgb, rgb(n.at(2, 4))), want_own, "class word {w}");
        }
    }

    /// `mv_tiles` (GDFG's `tiles`): per 32 x 32 tile, the largest motion of its 8 x 8 points (by render texels) and the
    /// farthest surface's; a part tile past the picture's edge reads its last texels.
    #[test]
    fn the_tiles_hold_the_largest_and_the_farthest_motion() {
        let (w, h) = (80u32, 32u32);
        // (Render texels 2x: 40 x 16. The wall 1 texel a frame left; a near spot 6 right in tile 1; a far patch 3 up
        // in tile 0; nearness larger near.)
        let mo = Img::new(w / 2, h / 2, |x, y| {
            if (20..22).contains(&x) && (4..6).contains(&y) {
                [6.0, 0.0, 0.0, 0.0]
            } else if x < 4 && y < 4 {
                [0.0, -3.0, 0.0, 0.0]
            } else {
                [-1.0, 0.0, 0.0, 0.0]
            }
        });
        let dp = Img::new(w / 2, h / 2, |x, y| {
            let n = if (20..22).contains(&x) && (4..6).contains(&y) {
                0.6
            } else if x < 4 && y < 4 {
                0.05
            } else {
                0.2
            };
            [n, 0.0, 0.0, 0.0]
        });
        let n = Img::fill(w, h, [0.0; 4]);
        let mut c = Consts::plain([w, h], 0.5, 0, flag::INVERTED);
        c.render_size = [(w / 2) as f32, (h / 2) as f32];
        c.motion_scale = [1.0 / (w / 2) as f32, 1.0 / (h / 2) as f32];
        let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), next_depth: Some(&dp), c, ..Default::default() };
        let t = i.make_tiles();
        assert_eq!((t.w, t.h), (3, 1));
        let sh = |v: [f32; 2]| [v[0] * (1.0 / 40.0f32), v[1] * (1.0 / 16.0f32)];
        assert_eq!(t.at(0, 0), [sh([0.0, -3.0])[0], sh([0.0, -3.0])[1], sh([0.0, -3.0])[0], sh([0.0, -3.0])[1]]);
        assert_eq!(t.at(1, 0), [sh([6.0, 0.0])[0], 0.0, sh([-1.0, 0.0])[0], 0.0]);
        // (The part tile: x 64-79 of the picture, its points past 80 clamped to the last texel.)
        assert_eq!(t.at(2, 0), [sh([-1.0, 0.0])[0], 0.0, sh([-1.0, 0.0])[0], 0.0]);
        // (Mode 0 without the steady2 bit never reads them; with it and none bound they read 0.)
        assert!(!i.tiles_on());
        let mut on = i;
        on.c.steady2 |= S2_TILES;
        assert!(on.tiles_on() && on.tile_at([0, 0]) == [0.0; 4]);
        on.c.mode = 1;
        assert!(!on.tiles_on());
    }

    #[test]
    fn bad_motion_reads_as_none() {
        let n = ramp();
        let mo = Img::fill(S, S, [f32::NAN, f32::INFINITY, 0.0, 0.0]);
        let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c: Consts::plain([S, S], 0.5, 0, 0), ..Default::default() };
        assert_eq!(i.next_motion([0.5, 0.5]), [0.0, 0.0]);
        assert!(close(i.point([7, 7]).rgb, rgb(n.at(7, 7))));
    }

    #[test]
    fn render_size_motion_scales_to_shares() {
        // Motion at half the out size: 2 render pixels with scale 1 is 4 out pixels.
        let n = ramp();
        let mo = Img::fill(S / 2, S / 2, [-2.0, 0.0, 0.0, 0.0]);
        let mut c = Consts::plain([S, S], 1.0, 0, 0);
        c.render_size = [16.0, 16.0];
        c.motion_scale = [1.0 / 16.0, 1.0 / 16.0];
        let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c, ..Default::default() };
        assert!(close(i.point([20, 3]).rgb, rgb(n.at(16, 3))));
    }

    #[test]
    fn depth_conventions() {
        let mut i = Inputs::default();
        i.c.flags = 0;
        assert_eq!((i.near_next(0.25), i.near_stash(0.25), i.raw_stash(0.25)), (0.75, 0.75, 0.25));
        i.c.flags = flag::INVERTED | flag::STASH_NEAR;
        assert_eq!((i.near_next(0.25), i.near_stash(0.25), i.raw_stash(0.25)), (0.25, 0.25, 0.25));
        i.c.flags = flag::STASH_LOG;
        assert_eq!(i.near_stash(-1.0), 0.5);
        assert_eq!(i.raw_stash(-1.0), 0.5);
    }

    /// A square 16 px wide (rows 8..24) that moved 16 px right from N-1 to N (N at x 16..32) and moves 16 more to
    /// N+1 (x 32..48), on a 64-wide picture: at a = 0 the target x = 16 is the square's left edge, whose N+1
    /// partner (x 32) is 16 px off, beyond the starts 8 px around. Only the seventh start (N's own motion turned
    /// back) finds it.
    #[test]
    fn the_seventh_start_finds_a_fast_surface_at_small_a() {
        const W: u32 = 64;
        let on = |x: u32, y: u32, from: u32| (from..from + 16).contains(&x) && (8..24).contains(&y);
        let n = Img::new(W, W, |x, y| if on(x, y, 16) { [1.0, 1.0, 1.0, 1.0] } else { [0.1, 0.2, 0.3, 1.0] });
        let motion = Img::new(W, W, |x, y| if on(x, y, 32) { [-16.0, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let depth = Img::new(W, W, |x, y| if on(x, y, 32) { [0.9, 0.0, 0.0, 0.0] } else { [0.1, 0.0, 0.0, 0.0] });
        let stash = Img::new(W, W, |x, y| if on(x, y, 16) { [16.0 / W as f32, 0.0, 0.9, 0.0] } else { [0.0, 0.0, 0.1, 0.0] });
        let x = [16.5 / W as f32, 16.5 / W as f32];
        let with = Inputs {
            n: &n,
            fin: &n,
            next_motion: Some(&motion),
            next_depth: Some(&depth),
            stash: Some(&stash),
            c: Consts::plain([W, W], 0.0, 0, flag::INVERTED | flag::STASH | flag::STASH_NEAR),
            ..Default::default()
        };
        let (found, src, n1) = with.find_next(x);
        assert!(found, "the square's edge lands");
        assert_eq!(n1, 0.9, "on the square, not the floor");
        assert!((src[0] * W as f32 - 16.5).abs() < 1e-4, "{src:?}");
        // Without the stash there is no seventh start: the floor at x lands (and nothing says it was covered).
        let without = Inputs { stash: None, c: Consts::plain([W, W], 0.0, 0, flag::INVERTED), ..with };
        let (found, _, n1) = without.find_next(x);
        assert!(found);
        assert_eq!(n1, 0.1, "the floor");
        // The joined shader has the same seven starts and texel x scale motion (the card test checks the pixels).
        let hlsl = include_str!("slide.hlsl");
        assert!(hlsl.contains("float2 cand[7];") && hlsl.contains("cand[6] = mv_has(MV_FLAG_STASH) ? -mv_stash_at(x).xy"));
        assert!(hlsl.contains("MvNextMotion.Load(int3(mv_next_px(uv), 0)).xy * motion_scale;"), "texel x scale");
    }

    #[test]
    fn reflections_add_the_layers_change_in_shares() {
        // A layer bright on the right half only: a point now at the right (p) whose surface came from the left
        // (src) gets a of the difference; with no change (both on the right) nothing; off, nothing.
        let layer = Img::new(S, S, |x, _| if x >= 16 { [0.5, 0.25, 0.0, 1.0] } else { [0.0; 4] });
        let mut i = Inputs { reflect: Some(&layer), c: Consts::plain([S, S], 0.5, 0, flag::REFLECT), ..Default::default() };
        let c = [0.2, 0.2, 0.2];
        let left = [4.5 / 32.0, 0.5];
        let right = [24.5 / 32.0, 0.5];
        let got = i.reflect_at(c, [24, 16], left);
        assert!(close(got, [0.2 + 0.25, 0.2 + 0.125, 0.2]), "{got:?}");
        assert!(close(i.reflect_at(c, [24, 16], right), c), "the same reflection: no change");
        assert!(close(i.reflect_at(c, [4, 16], right), c), "no reflection at p: weight 0");
        // src is in shares: a pixel-valued src (the reviewed bug) is outside the picture and changes nothing.
        assert!(close(i.reflect_at(c, [24, 16], [4.5, 16.5]), c));
        // Never below 0.
        let dark = Img::new(S, S, |x, _| if x < 16 { [1.0, 1.0, 1.0, 1.0] } else { [0.3, 0.3, 0.3, 1.0] });
        i.reflect = Some(&dark);
        assert_eq!(i.reflect_at([0.1, 0.1, 0.1], [24, 16], left), [0.0, 0.0, 0.0]);
        i.c.flags = 0;
        assert_eq!(i.reflect_at(c, [24, 16], left), c, "off: unchanged");
        // The fragment reads src as shares (review fix) and the slide hands it src from the search.
        assert!(include_str!("reflect.hlsl").contains("float2 uv_s = src;"));
        assert!(include_str!("slide.hlsl").contains("c = mv_reflect(c, p, src);"));
    }

    #[test]
    fn input_camera_and_shadow_fragments_take_their_inputs() {
        let n = ramp();
        let mo = uniform_next([0.0, 0.0]);
        let mut c = Consts::plain([S, S], 0.5, 0, flag::INPUT_CAM);
        c.input_rot = [4.0 / 32.0, 0.0];
        let i = Inputs { n: &n, fin: &n, next_motion: Some(&mo), c, ..Default::default() };
        assert!(close(i.point([10, 5]).rgb, rgb(n.at(14, 5))), "the turn moves the read 4 px");
        // Shadow: handed the colour, the pixel and N+1's raw depth at the landing (1 - nearness, not inverted).
        let depth = Img::fill(S, S, [0.25, 0.0, 0.0, 0.0]);
        let seen = std::cell::Cell::new(None);
        let shadow = |c: [f32; 3], p: [i32; 2], d: f32| {
            seen.set(Some((p, d)));
            [c[0] * 0.5, c[1] * 0.5, c[2] * 0.5]
        };
        let i = Inputs {
            n: &n,
            fin: &n,
            next_motion: Some(&mo),
            next_depth: Some(&depth),
            c: Consts::plain([S, S], 0.5, 0, flag::SHADOW),
            shadow: Some(&shadow),
            ..Default::default()
        };
        let own = rgb(n.at(7, 9));
        assert!(close(i.point([7, 9]).rgb, [own[0] * 0.5, own[1] * 0.5, own[2] * 0.5]));
        assert_eq!(seen.get(), Some(([7, 9], 0.25)));
        // Shadow with the follow step: where the point was carried with its shadow's caster the shadow fragment
        // is not asked (the colour is already the moved shadow's); where it was not, it is, as before.
        let follow = |s: [f32; 2]| if s[1] > 0.25 { [s[0], s[1] - 2.0 / S as f32] } else { s };
        seen.set(None);
        let i = Inputs { c: Consts::plain([S, S], 0.5, 0, flag::SHADOW | flag::FOLLOW), follow: Some(&follow), ..i };
        let moved = i.point([7, 12]);
        assert!(seen.get().is_none(), "no shadow change where followed");
        assert!(close(moved.rgb, i.cubic(moved.src)), "the moved point's own colour");
        assert!(close(i.point([7, 3]).rgb, { let o = rgb(n.at(7, 3)); [o[0] * 0.5, o[1] * 0.5, o[2] * 0.5] }));
        assert_eq!(seen.get().map(|s| s.0), Some([7, 3]));
    }

    // ---- The twin against the card: the real joined shader (`slide::SOURCE`, through `slide::record`) and the
    // twin on the same inputs, every pixel compared ----

    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::Interface;

    const CW: u32 = 128;
    const CH: u32 = 64;

    #[derive(Clone, Copy, Debug)]
    struct Case {
        mode: u32,
        stash: bool,
        a: f32,
        reflect: bool,
        /// STEADY's NEXT: N+1's stash made by GDFG's pass (as `inputs::record_copy`) and bound at t15.
        next: bool,
        /// TILES: N+1's tiles made by the tiles pass and read by mode 0.
        tiles: bool,
        /// STEADY2 asked of `slide::record` (`Extra::steady2`); with CUTS, N's own depth (N's depth) bound too.
        steady2: u32,
        /// N+1 another scene (a camera cut): its depth 0.5 everywhere, no motion.
        cut: bool,
        /// STEADY's other parts asked of `slide::record` (NEXT aside): with any of `OWN_DEPTH` N's own depth is bound
        /// at t5, with STEP the ratio [`STEP_R`].
        steady: u32,
        /// BACK's mask ([`back_bits`]) bound at t16.
        back: bool,
        /// TWOSIDED asked (`twosided::asked`'s on, through `TEST_ASKED`): its ON bit in STEADY2.
        two: bool,
        /// With `two`, N+1 -> N's camera given (`Extra::two_cam`, the unit matrix: no camera move): its CAM bit and the
        /// matrix in cam_override.
        two_cam: bool,
        /// The floor panning in N+1's motion (24 pixels a frame, N's own still): at the picture's left edge every start
        /// of slide 2 leaves the picture, where EDGEMOTION fires.
        pan: bool,
    }

    /// The card cases' N+1 motion (texels in shares): [`motion_n1`], the floor panning with `pan` (not on a cut).
    fn motion_of(x: u32, y: u32, case: Case) -> [f32; 2] {
        if case.pan && !case.cut && !on_sq(x, y, 56) { [24.0 / CW as f32, 0.0] } else { motion_n1(x, y, case.cut) }
    }

    /// The camera a TWOSIDED card case gives (`Extra::two_cam`).
    fn two_cam_of(case: Case) -> Option<[[f32; 4]; 4]> {
        (case.two && case.two_cam).then_some(UNIT)
    }

    /// What `slide::record` makes of a case's STEADY2 (mode 0 with N+1's copies; CUTS only with N's stash; CUTS_OWN
    /// with N's own depth bound for the cut pass).
    fn steady2_of(case: Case) -> u32 {
        if case.mode != 0 {
            return 0;
        }
        let mut b = case.steady2 & (flag::STEADY2_CUTS | flag::STEADY2_EDGEMOTION);
        if !case.stash {
            b &= !flag::STEADY2_CUTS;
        }
        if b & flag::STEADY2_CUTS != 0 {
            b |= flag::STEADY2_CUTS_OWN;
        }
        b
    }

    /// STEP's ratio in the card cases that ask for it.
    const STEP_R: f32 = 1.5;

    /// The card cases' BACK mask (by stash texel: the stash's used part, top left, is the render grid): STATIC over the square's left
    /// half where N had it (held there: N's own, the square, not the revealed floor) and over the floor just ahead of it
    /// (x 56..60: held floor where the gap mode carries the square), GHOST on the floor beside it on both sides (a
    /// landing there revealed, and the reveal search skips it).
    fn back_bits(x: u32, y: u32) -> u8 {
        use crate::gdfg::mudvision::back::bit;
        if ((40..48).contains(&x) || (56..60).contains(&x)) && (20..44).contains(&y) {
            bit::STATIC as u8
        } else if ((24..40).contains(&x) || (72..88).contains(&x)) && (16..48).contains(&y) {
            bit::GHOST as u8
        } else {
            0
        }
    }

    /// N's own phase-82 depth as the card cases bind it (N's stash's depth: the square at x 40..56 near).
    fn depth_n(x: u32, y: u32) -> f32 {
        if on_sq(x, y, 40) { 0.9 } else { 0.1 }
    }

    /// The stash as read back, with what `with_stash` said of it.
    struct StashBack {
        img: Img,
        share: [f32; 2],
        near_larger: bool,
        log_depth: bool,
    }

    fn half(h: u16) -> f32 {
        let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
        let e = i32::from((h >> 10) & 0x1F);
        let m = f32::from(h & 0x3FF);
        match e {
            0 => sign * m * 2f32.powi(-24),
            31 if m == 0.0 => sign * f32::INFINITY,
            31 => f32::NAN,
            _ => sign * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
        }
    }

    #[test]
    fn halves_decode() {
        assert_eq!(half(0x3C00), 1.0);
        assert_eq!(half(0xC000), -2.0);
        assert_eq!(half(0x3800), 0.5);
        assert_eq!(half(0x0001), 2f32.powi(-24));
        assert!(half(0x7C01).is_nan());
    }

    // The scene (by pixel): a square of N at x 40..56, rows 20..44, that moved 16 px right from N-1 and moves 16
    // more to N+1 (x 56..72), over a smooth floor; a HUD box at x 100..110, rows 4..10 in N's final picture only.
    fn on_sq(x: u32, y: u32, from: u32) -> bool {
        (from..from + 16).contains(&x) && (20..44).contains(&y)
    }
    fn scene_rgba(hud: bool) -> Vec<u8> {
        let mut v = Vec::with_capacity((CW * CH * 4) as usize);
        for y in 0..CH {
            for x in 0..CW {
                let px = if hud && (100..110).contains(&x) && (4..10).contains(&y) {
                    [255, 0, 0, 255]
                } else if on_sq(x, y, 40) {
                    [230, 220, 210, 255]
                } else {
                    let f = 0.45 + 0.2 * (x as f32 * 0.21).sin() + 0.15 * (y as f32 * 0.17).cos();
                    let g = (f * 255.0).round() as u8;
                    [g, g / 2 + 20, 255 - g, 255]
                };
                v.extend(px);
            }
        }
        v
    }
    fn layer_rgba() -> Vec<u8> {
        let mut v = Vec::with_capacity((CW * CH * 4) as usize);
        for y in 0..CH {
            for x in 0..CW {
                let r = if x >= 64 { (x * 2) as u8 } else { 0 };
                v.extend([r, (y * 2) as u8, 0, 255]);
            }
        }
        v
    }
    fn img_of_rgba8(b: &[u8], w: u32, h: u32) -> Img {
        Img::new(w, h, |x, y| {
            let at = ((y * w + x) * 4) as usize;
            [b[at] as f32 / 255.0, b[at + 1] as f32 / 255.0, b[at + 2] as f32 / 255.0, b[at + 3] as f32 / 255.0]
        })
    }
    fn floats(f: &dyn Fn(u32, u32) -> Vec<f32>) -> Vec<u8> {
        (0..CH).flat_map(|y| (0..CW).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).flat_map(f32::to_le_bytes).collect()
    }
    fn motion_n1(x: u32, y: u32, cut: bool) -> [f32; 2] {
        if on_sq(x, y, 56) && !cut { [-16.0 / CW as f32, 0.0] } else { [0.0, 0.0] }
    }
    fn depth_n1(x: u32, y: u32, cut: bool) -> f32 {
        if cut {
            0.5
        } else if on_sq(x, y, 56) {
            0.9
        } else {
            0.1
        }
    }
    /// The camera override of mode 2: every point 0.125 NDC right (8 px at 128).
    fn cam() -> [[f32; 4]; 4] {
        let mut m = UNIT;
        m[0][3] = 0.125;
        m
    }

    /// The slide (RGBA8), N's stash and N+1's (NEXT) as the slide read them.
    type CardOut = (Img, Option<StashBack>, Option<StashBack>);

    /// The case on the card: the slide (RGBA8) and N's stash as the slide read it. None without a card.
    fn card(case: Case, game: u64) -> Option<CardOut> {
        let _one = crate::gdfg::mudvision::slide::CARD_STASH.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(game % 4, 0);
        for attempt in 0..8u64 {
            if let Some(got) = card_once(case, game + 4 * 1000 * attempt)? {
                return Some(got);
            }
        }
        panic!("N's stash taken every time");
    }

    fn card_once(case: Case, game: u64) -> Option<Option<CardOut>> {
        use crate::gdfg::mudvision::slide;
        let host = crate::host::host()?;
        let device = &host.device;
        let (w, h) = (CW, CH);
        // SAFETY: plain creations; the list is waited for before reading.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
            let resource = |desc: D3D12_RESOURCE_DESC, kind: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let mut made: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
                    .ok()?;
                made
            };
            let tex_desc = |format: DXGI_FORMAT, uav: bool| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: u64::from(w),
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: if uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
                ..Default::default()
            };
            let buf_desc = |bytes: u64| D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let footprint = |r: &ID3D12Resource, f: D3D12_PLACED_SUBRESOURCE_FOOTPRINT| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            };
            let placed = |format: DXGI_FORMAT, texel: u32| D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: w * texel },
            };
            let at = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut held = Vec::new();
            let mut filled = |format: DXGI_FORMAT, texel: u32, bytes: &[u8], state: D3D12_RESOURCE_STATES| -> Option<ID3D12Resource> {
                let t = resource(tex_desc(format, false), D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST)?;
                let up = resource(buf_desc(bytes.len() as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).ok()?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                up.Unmap(0, None);
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &footprint(&up, placed(format, texel)), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, state)]);
                held.push(up);
                Some(t)
            };
            let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let common = D3D12_RESOURCE_STATE_COMMON;
            let fin = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &scene_rgba(true), common)?;
            let hudless = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &scene_rgba(false), common)?;
            let mv_n = filled(
                DXGI_FORMAT_R32G32_FLOAT,
                8,
                &floats(&|x, y| if on_sq(x, y, 40) { vec![-16.0 / w as f32, 0.0] } else { vec![0.0, 0.0] }),
                read,
            )?;
            let dp_n = filled(DXGI_FORMAT_R32_FLOAT, 4, &floats(&|x, y| vec![depth_n(x, y)]), read)?;
            // (BACK's mask, R8_UINT, at the stash texture's size (a ring texture may be larger than the render: its
            // used part the share), as `back::mask_for` makes it; with its upload, kept until the list has run. Rows
            // padded to the copy's 256-byte pitch.)
            let make_mask = |size: [u32; 2]| -> Option<(ID3D12Resource, ID3D12Resource)> {
                let pitch = size[0].div_ceil(256) * 256;
                let desc = D3D12_RESOURCE_DESC { Width: u64::from(size[0]), Height: size[1], ..tex_desc(crate::gdfg::mudvision::back::MASK_FORMAT, false) };
                let t = resource(desc, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST)?;
                let bytes: Vec<u8> = (0..size[1]).flat_map(|y| (0..pitch).map(move |x| if x < size[0] { back_bits(x, y) } else { 0 })).collect();
                let up = resource(buf_desc(bytes.len() as u64), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                up.Map(0, None, Some(&mut data)).ok()?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
                up.Unmap(0, None);
                let fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: crate::gdfg::mudvision::back::MASK_FORMAT, Width: size[0], Height: size[1], Depth: 1, RowPitch: pitch },
                };
                list.CopyTextureRegion(&at(&t), 0, 0, 0, &footprint(&up, fp), None);
                list.ResourceBarrier(&[crate::host::transition(&t, D3D12_RESOURCE_STATE_COPY_DEST, read)]);
                Some((t, up))
            };
            let mut mask: Option<(ID3D12Resource, ID3D12Resource)> = None;
            let mv_n1 = filled(DXGI_FORMAT_R32G32_FLOAT, 8, &floats(&|x, y| motion_of(x, y, case).to_vec()), read)?;
            let dp_n1 = filled(DXGI_FORMAT_R32_FLOAT, 4, &floats(&|x, y| vec![depth_n1(x, y, case.cut)]), read)?;
            let layer = filled(DXGI_FORMAT_R8G8B8A8_UNORM, 4, &layer_rgba(), read)?;
            let out = resource(tex_desc(DXGI_FORMAT_R8G8B8A8_UNORM, true), D3D12_HEAP_TYPE_DEFAULT, common)?;
            let back = resource(buf_desc(u64::from(w * h * 4)), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let stashed = crate::gdfg::stash(&crate::gdfg::GameMotion {
                list: &list,
                frame: game,
                motion: (&mv_n, read),
                depth: (&dp_n, read),
                render: [w, h],
                grid: [w, h],
                scale: [w as f32, h as f32],
                inverted: true,
                reactive: None,
                transparency: None,
                camera: None,
            });
            assert!(stashed, "stashed");
            // (STEADY's NEXT: N+1's motion and depth through GDFG's same pass, under an N+1 number, as
            // `inputs::record_copy` does: the texels are UV offsets, so the scale is the size.)
            let egame = crate::gdfg::mudvision::inputs::next_stash_game(crate::gdfg::mudvision::frame::FrameId(game));
            if case.next {
                let made = crate::gdfg::stash(&crate::gdfg::GameMotion {
                    list: &list,
                    frame: egame,
                    motion: (&mv_n1, read),
                    depth: (&dp_n1, read),
                    render: [w, h],
                    grid: [w, h],
                    scale: [w as f32, h as f32],
                    inverted: true,
                    reactive: None,
                    transparency: None,
                    camera: None,
                });
                assert!(made, "N+1 stashed");
            }
            let next = crate::gdfg::mudvision::inputs::NextMotion {
                depth: dp_n1.clone(),
                motion: mv_n1.clone(),
                render: [w, h],
                scale: [1.0, 1.0], // (The texels are UV offsets already.)
                inverted: true,
                ready: crate::gdfg::mudvision::frame::Sent { queue: 0, value: 0 },
            };
            // (A stash's read-back, at its own size: R16G16B16A16_FLOAT.)
            type Back = (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, [f32; 2], bool, bool);
            let back_of = |st: &crate::gdfg::StashRead| -> Back {
                let desc = st.tex.GetDesc();
                let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                let mut total = 0u64;
                device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total));
                let buf = resource(buf_desc(total), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST).expect("read-back");
                list.ResourceBarrier(&[crate::host::transition(&st.tex, read, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                list.CopyTextureRegion(&footprint(&buf, fp), 0, 0, 0, &at(&st.tex), None);
                list.ResourceBarrier(&[crate::host::transition(&st.tex, D3D12_RESOURCE_STATE_COPY_SOURCE, read)]);
                (buf, fp, st.share, st.near_larger, st.log_depth)
            };
            let mut stash_back: Option<Back> = None;
            let mut next_back: Option<Back> = None;
            let copy = |st: &crate::gdfg::StashRead| crate::gdfg::StashRead { tex: st.tex.clone(), share: st.share, near_larger: st.near_larger, log_depth: st.log_depth };
            let flags = Some(case.steady | if case.next { crate::gdfg::mudvision::steady::flag::NEXT } else { 0 });
            crate::gdfg::mudvision::steady::TEST_FLAGS.with(|t| t.set(flags));
            crate::gdfg::mudvision::twosided::TEST_ASKED.with(|t| t.set(Some((case.two, case.two))));
            let made = crate::gdfg::with_stash_pair(&list, game, if case.next { egame } else { 0 }, |st, e| {
                let st = st?;
                if case.next && e.is_none() {
                    return None;
                }
                let m = if case.back {
                    let d = st.tex.GetDesc();
                    make_mask([d.Width as u32, d.Height])
                } else {
                    None
                };
                let made = slide::record(&slide::SlideInputs {
                    list: &list,
                    n_hudless: (&hudless, common),
                    n_final: (&fin, common),
                    n_stash: case.stash.then(|| copy(st)),
                    next: (case.mode == 0).then_some(&next),
                    out: (&out, common),
                    a: case.a,
                    mode: case.mode,
                    cam_override: (case.mode == 2).then(cam),
                    extra: slide::Extra {
                        shadow: None,
                        surfaces: None,
                        reflect: case.reflect.then_some(&layer),
                        rot: None,
                        follow: None,
                        n_depth: (case.steady2 & flag::STEADY2_CUTS != 0 || case.steady & crate::gdfg::mudvision::steady::flag::OWN_DEPTH != 0).then_some(&dp_n),
                        step: (case.steady & crate::gdfg::mudvision::steady::flag::STEP != 0).then_some(STEP_R),
                        next_stash: e.map(copy),
                        back: m.as_ref().map(|(t, _)| t),
                        tiles: case.tiles,
                        two_cam: two_cam_of(case),
                        steady2: Some(case.steady2),
                    },
                });
                mask = m;
                if case.stash {
                    stash_back = Some(back_of(st));
                }
                next_back = e.map(back_of);
                Some(made)
            });
            crate::gdfg::mudvision::steady::TEST_FLAGS.with(|t| t.set(None));
            crate::gdfg::mudvision::twosided::TEST_ASKED.with(|t| t.set(None));
            let Some(made) = made else {
                // (N's stash taken by another test's since: made again.)
                return Some(None);
            };
            assert!(made, "a slide recorded");
            list.ResourceBarrier(&[crate::host::transition(&out, common, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&footprint(&back, placed(DXGI_FORMAT_R8G8B8A8_UNORM, 4)), 0, 0, 0, &at(&out), None);
            list.Close().ok()?;
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().ok()?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            queue.Signal(&fence, 1).ok()?;
            let event = CreateEventW(None, false, false, None).ok()?;
            fence.SetEventOnCompletion(1, event).ok()?;
            WaitForSingleObject(event, INFINITE);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).ok()?;
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), (w * h * 4) as usize).to_vec();
            back.Unmap(0, None);
            let read_out = |(buf, fp, share, near_larger, log_depth): Back| {
                let (sw, sh, pitch) = (fp.Footprint.Width, fp.Footprint.Height, fp.Footprint.RowPitch as usize);
                let mut data = std::ptr::null_mut();
                buf.Map(0, None, Some(&mut data)).expect("map");
                let raw = std::slice::from_raw_parts(data.cast::<u8>(), pitch * sh as usize);
                let img = Img::new(sw, sh, |x, y| {
                    let at = y as usize * pitch + x as usize * 8;
                    let c = |k: usize| half(u16::from_le_bytes([raw[at + 2 * k], raw[at + 2 * k + 1]]));
                    [c(0), c(1), c(2), c(3)]
                });
                buf.Unmap(0, None);
                StashBack { img, share, near_larger, log_depth }
            };
            let stash = stash_back.map(read_out);
            let next_stash = next_back.map(read_out);
            drop((fin, hudless, mv_n, dp_n, mv_n1, dp_n1, layer, out, held, next, mask));
            Some(Some((img_of_rgba8(&bytes, w, h), stash, next_stash)))
        }
    }

    /// The twin on the case's inputs (the same bytes the card was given, and the stash it read).
    fn twin_of(case: Case, stash: Option<&StashBack>, next: Option<&StashBack>) -> Img {
        let hudless = img_of_rgba8(&scene_rgba(false), CW, CH);
        let fin = img_of_rgba8(&scene_rgba(true), CW, CH);
        let layer = img_of_rgba8(&layer_rgba(), CW, CH);
        let motion = Img::new(CW, CH, |x, y| {
            let m = motion_of(x, y, case);
            [m[0], m[1], 0.0, 0.0]
        });
        let depth = Img::new(CW, CH, |x, y| [depth_n1(x, y, case.cut), 0.0, 0.0, 0.0]);
        // (What `slide::record` sets: the flags from its inputs, GDFG's tolerance, every class.)
        let mut c = Consts::plain([CW, CH], case.a.clamp(0.0, 1.0 + crate::gdfg::gapframe::MOST_AHEAD), case.mode, 0);
        let mut flags = flag::HUDLESS;
        if case.mode == 0 {
            flags |= flag::INVERTED;
            c.motion_scale = [1.0, 1.0];
        } else {
            c.render_size = [1.0, 1.0];
            c.motion_scale = [0.0, 0.0];
        }
        c.stash_share = [0.0, 0.0];
        if let Some(st) = stash {
            flags |= flag::STASH;
            if st.log_depth {
                flags |= flag::STASH_LOG;
            }
            if st.near_larger {
                flags |= flag::STASH_NEAR;
            }
            c.stash_share = st.share;
        }
        if next.is_some() {
            flags |= flag::STEADY_NEXT;
        }
        if case.reflect {
            flags |= flag::REFLECT;
        }
        if case.mode == 2 {
            c.cam_override = cam();
        }
        // (STEADY's other parts, mode 0 only, as `slide::record` keeps them: N's own depth and STEP's ratio bound.)
        use crate::gdfg::mudvision::steady::flag as steady;
        // (N's own depth as the card binds it (`depth_n`): for the cut pass (CUTS_OWN) or STEADY's parts that read it.)
        let own = Img::new(CW, CH, |x, y| [depth_n(x, y), 0.0, 0.0, 0.0]);
        // (TWOSIDED as `slide::record` packs it: its bits, and the camera (or STEP's unit matrix) in cam_override.)
        let mut two_bits = 0;
        if case.mode == 0 {
            flags |= case.steady & !steady::NEXT;
            let step = (case.steady & steady::STEP != 0).then_some(STEP_R);
            let (bits, m) = crate::gdfg::mudvision::twosided::pack_camera(case.two, two_cam_of(case), step);
            if let Some(m) = m {
                c.cam_override = m;
            }
            two_bits = bits;
        }
        // (BACK: the mask bound only with N's stash, as `slide::record` binds it.)
        let mask = stash.filter(|_| case.back).map(|s| Img::new(s.img.w, s.img.h, |x, y| [f32::from(back_bits(x, y)), 0.0, 0.0, 0.0]));
        c.flags = flags;
        c.steady2 = steady2_of(case) | two_bits;
        if mask.is_some() {
            c.steady2 |= crate::gdfg::mudvision::back::S2_BACK;
        }
        let own_bound = c.steady2 & flag::STEADY2_CUTS_OWN != 0 || (case.mode == 0 && case.steady & steady::OWN_DEPTH != 0);
        let i = Inputs {
            n: &hudless,
            fin: &fin,
            stash: stash.map(|s| &s.img),
            next_motion: (case.mode == 0).then_some(&motion),
            next_depth: (case.mode == 0).then_some(&depth),
            n_depth: own_bound.then_some(&own),
            reflect: case.reflect.then_some(&layer),
            next_stash: next.map(|s| &s.img),
            back: mask.as_ref(),
            c,
            ..Default::default()
        };
        // (TILES, mode 0 only, as `slide::record`: the tiles made from the same inputs, the steady2 bit set.)
        if case.tiles && case.mode == 0 {
            let mut i = i;
            i.c.steady2 |= S2_TILES;
            let tiles = i.make_tiles();
            return Inputs { tiles: Some(&tiles), ..i }.slide();
        }
        i.slide()
    }

    /// `twin_of` without BACK's mask, to show a BACK case's mask changes the slide (so the card compare checks it).
    fn twin_without_back(case: Case, stash: Option<&StashBack>, next: Option<&StashBack>) -> Img {
        twin_of(Case { back: false, ..case }, stash, next)
    }

    /// N+1's stash as the card's GDFG pass made it (`card`) is `gdfg_stash` of the same motion and depth, to a half
    /// float's precision (the texels are UV offsets: scale 1).
    fn next_stash_is_gdfgs(back: &StashBack, cut: bool) {
        let card = &back.img;
        let motion = Img::new(CW, CH, |x, y| {
            let m = motion_n1(x, y, cut);
            [m[0], m[1], 0.0, 0.0]
        });
        let depth = Img::new(CW, CH, |x, y| [depth_n1(x, y, cut), 0.0, 0.0, 0.0]);
        let want = gdfg_stash(&motion, &depth, [1.0, 1.0], back.near_larger, back.log_depth);
        for y in 0..CH {
            for x in 0..CW {
                let (g, t) = (card.at(x, y), want.at(x, y));
                for k in 0..3 {
                    assert!((g[k] - t[k]).abs() <= 1e-3 * t[k].abs().max(1.0), "N+1's stash at {x}, {y}: card {g:?}, twin {t:?}");
                }
            }
        }
    }

    /// The card scene's NEXT cases take another path than the raw copies (the dilated square's edge), so the card
    /// comparison checks the stash read, not the raw one again.
    #[test]
    fn the_card_scenes_next_stash_changes_the_slide() {
        let motion = Img::new(CW, CH, |x, y| {
            let m = motion_n1(x, y, false);
            [m[0], m[1], 0.0, 0.0]
        });
        let depth = Img::new(CW, CH, |x, y| [depth_n1(x, y, false), 0.0, 0.0, 0.0]);
        // (N's stash: the square at x 40..56 that moved 16 px right, as `card` stashes it.)
        let mv_n = Img::new(CW, CH, |x, y| if on_sq(x, y, 40) { [-16.0 / CW as f32, 0.0, 0.0, 0.0] } else { [0.0; 4] });
        let dp_n = Img::new(CW, CH, |x, y| [if on_sq(x, y, 40) { 0.9 } else { 0.1 }, 0.0, 0.0, 0.0]);
        let n_stash = StashBack { img: gdfg_stash(&mv_n, &dp_n, [1.0, 1.0], true, false), share: [1.0, 1.0], near_larger: true, log_depth: false };
        let next = StashBack { img: gdfg_stash(&motion, &depth, [1.0, 1.0], true, false), share: [1.0, 1.0], near_larger: true, log_depth: false };
        let case = Case { mode: 0, stash: true, a: 0.5, reflect: false, next: true, tiles: false, steady2: 0, cut: false, steady: 0, back: false, two: false, two_cam: false, pan: false };
        let (with, without) = (twin_of(case, Some(&n_stash), Some(&next)), twin_of(case, Some(&n_stash), None));
        let changed = with.px.iter().zip(&without.px).filter(|(a, b)| a != b).count();
        assert!(changed > 0, "NEXT changes nothing in the card scene");
    }

    /// Every pixel of the card's slide against the twin's (RGBA8): mode 0 with and without N's stash (the seventh
    /// start at a = 0, the reveal at a = 0.25 and 0.5), with N+1's stash (STEADY's NEXT), reflections, the gap mode
    /// and the camera mode; STEADY's ALL with and without NEXT (PATH and the parts reading N's own depth); BACK's mask
    /// bound (t16: STATIC held, GHOST), alone, under ALL and in the gap mode; TWOSIDED with and without N+1 -> N's
    /// camera; CUTS with TILES and with NEXT; EDGEMOTION where it fires (the panning floor's left edge).
    #[test]
    fn the_twin_matches_the_card() {
        const E: u32 = flag::STEADY2_EDGEMOTION;
        const C: u32 = flag::STEADY2_CUTS;
        const ALL: u32 = crate::gdfg::mudvision::steady::flag::ALL;
        let plain = Case { mode: 0, stash: true, a: 0.5, reflect: false, next: false, tiles: false, steady2: 0, cut: false, steady: 0, back: false, two: false, two_cam: false, pan: false };
        let cases = [
            plain,
            Case { a: 0.0, ..plain },
            Case { a: 0.25, ..plain },
            Case { stash: false, ..plain },
            Case { reflect: true, ..plain },
            Case { mode: 1, ..plain },
            Case { mode: 2, ..plain },
            // (STEADY2: the edge motion, the cut pass judging no cut, the cut pass judging a cut: N unmoved.)
            Case { steady2: E, ..plain },
            Case { steady2: C | E, ..plain },
            Case { steady2: C | E, cut: true, ..plain },
            Case { steady2: E, cut: true, ..plain },
            // (STEADY's NEXT: N+1's stash bound at t15.)
            Case { next: true, ..plain },
            Case { a: 0.25, next: true, ..plain },
            // (TILES: the tiles pass ahead of the slide.)
            Case { tiles: true, ..plain },
            Case { a: 0.25, tiles: true, ..plain },
            Case { stash: false, tiles: true, ..plain },
            // (TILES in another mode: nothing made or read.)
            Case { mode: 1, tiles: true, ..plain },
            // (STEADY's ALL: PATH and the rest; N's own depth and STEP's ratio bound so no part is dropped.)
            Case { steady: ALL, ..plain },
            Case { a: 0.25, steady: ALL, ..plain },
            Case { next: true, steady: ALL, ..plain },
            // (BACK's mask bound: STATIC held, GHOST landings revealed and skipped by the reveal search.)
            Case { back: true, ..plain },
            Case { steady: ALL, back: true, ..plain },
            Case { a: 0.25, next: true, steady: ALL, back: true, ..plain },
            Case { mode: 1, back: true, ..plain },
            // (TWOSIDED: the two-sided test alone (the 12 % rule), with N+1 -> N's camera (the unit: the still floor's
            // cameras known, the square's motion past a texel unknown), and with the camera under STEADY's ALL (STEP's
            // ratio scaling the matrix, N's own depth read).)
            Case { two: true, ..plain },
            Case { two: true, two_cam: true, ..plain },
            Case { a: 0.25, two: true, two_cam: true, steady: ALL, ..plain },
            // (CUTS with TILES: the tiles pass, then the cut pass, then the slide, on one list.)
            Case { steady2: C | E, tiles: true, ..plain },
            Case { steady2: C | E, tiles: true, cut: true, ..plain },
            // (EDGEMOTION firing: the floor panning in N+1's motion, N still: at the left edge every start leaves.)
            Case { steady2: E, pan: true, ..plain },
            Case { a: 0.25, steady2: E, pan: true, ..plain },
            // (CUTS with STEADY's NEXT: the cut pass reads N+1's raw copies, the slide N+1's stash.)
            Case { next: true, steady2: C, ..plain },
            Case { next: true, steady2: C, cut: true, ..plain },
        ];
        for (k, case) in cases.into_iter().enumerate() {
            let Some((got, stash, next)) = card(case, 930_000 + 4 * k as u64) else {
                return; // (No card.)
            };
            assert_eq!(next.is_some(), case.next, "{case:?}: N+1's stash held");
            if let Some(e) = &next {
                next_stash_is_gdfgs(e, case.cut);
            }
            let want = twin_of(case, stash.as_ref(), next.as_ref());
            if case.back {
                let plain = twin_without_back(case, stash.as_ref(), next.as_ref());
                let st = stash.as_ref().map(|s| (s.img.at(44, 30), s.img.at(58, 30), s.share, s.near_larger, s.log_depth, s.img.w, s.img.h));
                assert!(
                    want.px.iter().zip(&plain.px).any(|(a, b)| a != b),
                    "{case:?}: BACK's mask changes nothing in the card scene (stash {st:?}; card at 58,30 {:?}, twin {:?})",
                    got.at(58, 30),
                    want.at(58, 30)
                );
            }
            // (The parts these cases are for change the twin's slide in the card scene, so the compare checks them.)
            if case.pan && case.steady2 & E != 0 {
                let plain = twin_of(Case { steady2: case.steady2 & !E, ..case }, stash.as_ref(), next.as_ref());
                assert!(want.px.iter().zip(&plain.px).any(|(a, b)| a != b), "{case:?}: EDGEMOTION fires nowhere in the panning scene");
            }
            if case.two {
                let plain = twin_of(Case { two: false, two_cam: false, ..case }, stash.as_ref(), next.as_ref());
                eprintln!("{case:?}: TWOSIDED changes {} pixels", want.px.iter().zip(&plain.px).filter(|(a, b)| a != b).count());
            }
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as i32;
            let mut off = Vec::new();
            let mut worst = 0;
            for y in 0..CH {
                for x in 0..CW {
                    let (g, t) = (got.at(x, y), want.at(x, y));
                    let d = (0..3).map(|c| (q(g[c]) - q(t[c])).abs()).max().unwrap_or(0);
                    worst = worst.max(d);
                    if d > 2 {
                        off.push((x, y, [q(g[0]), q(g[1]), q(g[2])], [q(t[0]), q(t[1]), q(t[2])]));
                    }
                }
            }
            assert!(
                off.is_empty(),
                "{case:?}: {} pixels differ by more than 2/255 (worst {worst}); first: {:?}",
                off.len(),
                &off[..off.len().min(8)]
            );
        }
    }
}
