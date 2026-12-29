//! A CPU twin of the warp maths for the slide shader's tests (`slide.hlsl`; L30, used by L12, L13 and L27).
//! Test builds only (`mod.rs`: `#[cfg(test)] mod twin;`).
//!
//! What it mirrors, line for line in f32 (the HLSL of L12's `slide.hlsl`/`common.hlsl` as of the wave, 2026-12-29):
//! - the constants (`MvConst`, 62 words, matrices first, as their rows) and the flag bits;
//! - the helpers: point loads, a clamped bilinear `SampleLevel`, the Catmull-Rom `mv_cubic` from 9 bilinear taps,
//!   the stash's used share (`pad` as two unorm16), nearness of either depth, class and reactive level;
//! - `mv_find_next` (mode 0): x = q + (1 - a) m(q) by three fixed-point steps from six starts (x's own motion,
//!   none, the motion 8 pixels to each side); of the starts that land (within a pixel and a twentieth of the
//!   step), the nearest N+1 surface; the colour from N at q + m(q); with N's stash, a landing that N had covered
//!   is revealed (N around at 4..32 pixels, else the background carried on);
//! - `mv_find_own` (modes 1 and 2): x = q + a v(q), v N's stash motion or the camera override's for unclassed
//!   points;
//! - the per-pixel `slide`: the HUD rule (3 x 3 difference of N's final against its HUD-less picture past
//!   `ui_tol`), fill, the classed-not-landed rule, the reactive pull, then the HUD laid back.
//!
//! The fragments (shadow, reflect, fill, input camera) are the skeleton's: identity, with fill a caller-given
//! closure so L25 can test its rule here. Hardware bilinear weights carry 8 bits of sub-texel precision; the twin's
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
}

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
    /// The stash's used share; packed into `pad`.
    pub stash_share: [f32; 2],
}

impl Consts {
    /// Mode 0 at `a`, picture and render grid both `size`, motion in pixels, no extras.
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
            motion_scale: [1.0, 1.0],
            input_rot: [0.0, 0.0],
            stencil_mask: 0xFF,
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
        put(self.stencil_mask);
        put(pack_share(self.stash_share));
        w
    }

    fn has(&self, bit: u32) -> bool {
        self.flags & bit != 0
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
    pub c: Consts,
    /// The fill fragment (`mv_fill`), asked when FILL is set and the point did not land; the skeleton's is None.
    pub fill: Option<&'a dyn Fn([i32; 2]) -> Option<[f32; 3]>>,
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

    /// `mv_next_motion`: N+1's backward motion at uv, in shares.
    pub fn next_motion(&self, uv: [f32; 2]) -> [f32; 2] {
        let l = self.next_motion.map_or([0.0; 4], |t| t.load(self.next_px(uv)));
        let (s, r) = (self.c.motion_scale, self.c.render_size);
        clamp_half(finite_or_zero([l[0] * s[0] / r[0], l[1] * s[1] / r[1]]))
    }

    /// `mv_near_next`: N+1's nearness at uv.
    pub fn next_near(&self, uv: [f32; 2]) -> f32 {
        let d = self.next_depth.map_or(0.0, |t| t.load(self.next_px(uv))[0]);
        if d.is_nan() { 0.0 } else { self.near_next(d) }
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

    /// `mv_own_motion`: N's own motion at uv (mode 1 the stash's; mode 2 the camera override's for the unclassed).
    pub fn own_motion(&self, uv: [f32; 2]) -> [f32; 2] {
        let st = self.stash_at(uv);
        let mut v = [st[0], st[1]];
        if self.c.mode == 2 && class_of(st[3]) & self.c.stencil_mask == 0 {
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

    fn lands(&self, x: [f32; 2], q: [f32; 2], step: [f32; 2]) -> bool {
        let o = self.c.out_size;
        let e = (((q[0] + step[0] - x[0]) * o[0]).powi(2) + ((q[1] + step[1] - x[1]) * o[1]).powi(2)).sqrt();
        let sl = ((step[0] * o[0]).powi(2) + (step[1] * o[1]).powi(2)).sqrt();
        let inside = q.iter().all(|v| (0.0..=1.0).contains(v));
        inside && e < 1.0 + 0.05 * sl
    }

    /// `mv_find_next` (mode 0): (landed and seen in N, the source uv in N, N+1's nearness).
    pub fn find_next(&self, x: [f32; 2]) -> (bool, [f32; 2], f32) {
        let s = 1.0 - self.c.a;
        let off = self.offsets();
        let mut cand = [[0.0f32; 2]; 6];
        cand[0] = self.next_motion(x);
        let mut far = f32::MAX;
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
        let (mut found, mut bn, mut bq, mut bm) = (false, -f32::MAX, x, [0.0f32; 2]);
        for c in cand {
            let mut q = [x[0] - s * c[0], x[1] - s * c[1]];
            let mut m = self.next_motion(q);
            for _ in 0..3 {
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
        }
        let n1 = if found { bn } else { far };
        if found {
            let src = [bq[0] + bm[0], bq[1] + bm[1]];
            if !self.c.has(flag::STASH) {
                return (true, src, n1);
            }
            let seen = |t: [f32; 2]| self.near_stash(self.stash_at(t)[2]) <= bn * (1.0 + DEPTH_TOL) + 1e-6;
            if seen(src) {
                return (true, src, n1);
            }
            let px = [1.0 / self.c.out_size[0], 1.0 / self.c.out_size[1]];
            let dirs = [[-px[0], 0.0], [px[0], 0.0], [0.0, -px[1]], [0.0, px[1]]];
            let mut r = 4;
            while r <= 32 {
                for d in dirs {
                    let t = [src[0] + d[0] * r as f32, src[1] + d[1] * r as f32];
                    if t.iter().all(|v| (0.0..=1.0).contains(v)) && seen(t) {
                        return (false, t, n1);
                    }
                }
                r *= 2;
            }
        }
        let a = self.c.a;
        (false, sat2([x[0] + a * bg[0], x[1] + a * bg[1]]), n1)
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
        let (mut found, mut bn, mut bq) = (false, -f32::MAX, x);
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
        // (INPUT_CAM: the skeleton's `mv_input_rotate` is the identity.)
        let xs = x;
        let (found, src) = if self.c.mode == 0 {
            let (f, s, _) = self.find_next(xs);
            (f, s)
        } else {
            self.find_own(xs)
        };
        let filled = if !found && self.c.has(flag::FILL) { self.fill.and_then(|f| f(p)) } else { None };
        let mut c = filled.unwrap_or_else(|| self.cubic(src));
        if self.c.has(flag::STASH) {
            let w = self.stash_at(x)[3];
            let own = rgb(self.n.load(p));
            if !found && class_of(w) & self.c.stencil_mask != 0 {
                c = own;
            }
            c = lerp3(c, own, ((level_of(w) * 7.0 - 1.0) / 6.0).clamp(0.0, 1.0));
        }
        // (SHADOW, REFLECT: the skeleton's fragments are the identity.)
        Point { rgb: lerp3(c, fin, hud), src, found, hud }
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
        Inputs { n: z, fin: z, stash: None, next_motion: None, next_depth: None, c: Consts::plain([1, 1], 0.5, 0, 0), fill: None }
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
        assert_eq!(w[60], 0xFF);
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
        let i = Inputs { n: &s.n, fin: &s.n, stash: Some(&s.stash), next_motion: Some(&s.motion), next_depth: Some(&s.depth), c, fill: Some(&fill) };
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
}
