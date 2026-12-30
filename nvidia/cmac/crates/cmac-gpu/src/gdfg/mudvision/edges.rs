//! Moving things' edges in the slides along N's own motion (`CMAC_AMD_MUDVISION_EDGES`, AMD only, under the
//! master; all parts on by default, `off` for GDFG's gap passes as they are). The passes are
//! `gapframe::record_edges` (its `EDGE_EDITS` and `MEND_SOURCE`); this file holds their CPU twin and the tests
//! that measure them on a made scene (research `car-edges-2026-12-29.md`).
//!
//! What the 2026-12-29 22:15 slide pictures showed around moving cars, and the part for each:
//! - **holes**: a car's glass kept still while the car moved (its top edge in place in every slide, the roof
//!   sliding over it in strips: the white tears). Glass is drawn after the motion pass, at the car's depth, with
//!   the camera's motion only. A stash-mending pass gives a texel the motion of the surfaces at its own depth on
//!   both sides of it (left and right, or above and below, within 24 texels) when those agree and differ from
//!   its own; a texel whose first other-motion neighbour is at another depth (a see-through hole, an edge) keeps
//!   its own.
//! - **dilate**: the car's colour 2-3 output pixels wide was left behind at its trailing side. The upscaled
//!   picture's edge is softer and wider than the motion's (one stash texel of dilation by the stash pass): those
//!   pixels carry the road's motion and stay. The mending pass takes the nearest of the 3 x 3 around once more
//!   where it is nearer by more than 2 %. (Landing within half a texel instead of a whole one was tried in the
//!   twin first: it changed nothing on any made scene, so it is not a part.)
//! - **reveal**: a revealed point (no surface and no background landing) took `x - s v(x)`; where x's own motion
//!   is the background's and the mover lies that way, that is the mover, pulled out over what it reveals (the
//!   dark specks beyond the trailing side). Now of the starts' sources the nearest to x whose surface is clearly
//!   farther (by 5 %) than that fallback's; none, the fallback as before.

#[cfg(test)]
pub(crate) mod twin {
    //! The edge passes in f32 on the CPU, line for line as `gapframe.rs`'s `SOURCE` with `EDGE_EDITS` and
    //! `MEND_SOURCE` (the plain gap frame with every part off), for one picture without HUD or UI layer.
    //! Depth: larger near (the stash's nearness is its depth).

    /// A picture or a stash: w x h of four channels.
    #[derive(Clone)]
    pub(crate) struct Img {
        pub w: usize,
        pub h: usize,
        pub px: Vec<[f32; 4]>,
    }

    impl Img {
        pub fn new(w: usize, h: usize, f: impl Fn(usize, usize) -> [f32; 4]) -> Img {
            Img { w, h, px: (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect() }
        }
        pub fn load(&self, x: i32, y: i32) -> [f32; 4] {
            let x = x.clamp(0, self.w as i32 - 1) as usize;
            let y = y.clamp(0, self.h as i32 - 1) as usize;
            self.px[y * self.w + x]
        }
        /// Point sample at uv (the static point sampler, clamped).
        fn point(&self, uv: [f32; 2]) -> [f32; 4] {
            self.load((uv[0] * self.w as f32).floor() as i32, (uv[1] * self.h as f32).floor() as i32)
        }
        /// Bilinear sample at uv (clamped).
        fn linear(&self, uv: [f32; 2]) -> [f32; 4] {
            let sx = uv[0] * self.w as f32 - 0.5;
            let sy = uv[1] * self.h as f32 - 0.5;
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let (x0, y0) = (x0 as i32, y0 as i32);
            let (a, b, c, d) = (self.load(x0, y0), self.load(x0 + 1, y0), self.load(x0, y0 + 1), self.load(x0 + 1, y0 + 1));
            std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
        }
    }

    /// The parts (as the switch's `Edges`).
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Parts {
        pub holes: bool,
        pub dilate: bool,
        pub reveal: bool,
        /// Shadows follow their caster (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`): mending bit 4, ahead bit 2.
        pub shadow: bool,
    }

    pub(crate) const NONE: Parts = Parts { holes: false, dilate: false, reveal: false, shadow: false };
    pub(crate) const ALL: Parts = Parts { holes: true, dilate: true, reveal: true, shadow: false };

    const SHADOW_MARK: f32 = -1.0;
    const SHADOW_DARK: f32 = 0.5;
    const SHADOW_RING: i32 = 40;
    const SHADOW_PLANE: f32 = 0.03;
    const SHADOW_WIN: f32 = 0.05;

    /// `mv_same`: the same motion within a texel or a fifth of the larger.
    fn same(a: [f32; 2], b: [f32; 2], size: [f32; 2]) -> bool {
        len(mul(sub(a, b), size)) <= 1.0f32.max(0.2 * len(mul(a, size)).max(len(mul(b, size))))
    }

    /// `mv_mover`: off the ground's motion by more than 2 texels and half the ground's.
    fn mover(v: [f32; 2], ground: [f32; 2], size: [f32; 2]) -> bool {
        len(mul(sub(v, ground), size)) > 2.0f32.max(0.5 * len(mul(ground, size)))
    }

    const REVEAL_FARTHER: f32 = 0.95;
    const HOLE_MOTION: f32 = 1.0;
    const HOLE_DEPTH: f32 = 0.1;
    const DILATE_NEARER: f32 = 0.02;

    fn len(v: [f32; 2]) -> f32 {
        (v[0] * v[0] + v[1] * v[1]).sqrt()
    }
    fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
        [a[0] - b[0], a[1] - b[1]]
    }
    fn mul(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
        [a[0] * b[0], a[1] * b[1]]
    }
    fn xs(v: [f32; 2], s: f32) -> [f32; 2] {
        [v[0] * s, v[1] * s]
    }
    fn inside(p: [f32; 2]) -> bool {
        p[0] >= 0.0 && p[0] <= 1.0 && p[1] >= 0.0 && p[1] <= 1.0
    }
    fn sat(p: [f32; 2]) -> [f32; 2] {
        [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)]
    }

    /// The `mend` pass over the whole stash (`holes`: bit 1, `dilate`: bit 2).
    pub(crate) fn mend(stash: &Img, holes: bool, dilate: bool) -> Img {
        mend_with(stash, None, holes, dilate)
    }

    /// The `mend` pass with the shadows' part (bit 4) when `pic` (the frame's picture, T1) is given.
    pub(crate) fn mend_with(stash: &Img, pic: Option<&Img>, holes: bool, dilate: bool) -> Img {
        let size = [stash.w as f32, stash.h as f32];
        Img::new(stash.w, stash.h, |x, y| {
            let mut c = stash.load(x as i32, y as i32);
            let nc = c[2];
            let dirs = [(-1, 0), (1, 0), (0, -1), (0, 1)];
            let mut hit = [[0.0f32; 2]; 4];
            let mut got = [false; 4];
            for (d, (dx, dy)) in dirs.iter().enumerate() {
                let mut stop = false;
                for r in [2, 4, 8, 16, 24] {
                    let q = (x as i32 + dx * r, y as i32 + dy * r);
                    if q.0 < 0 || q.1 < 0 || q.0 >= stash.w as i32 || q.1 >= stash.h as i32 {
                        stop = true;
                    }
                    if !stop && !got[d] && holes {
                        let t = stash.load(q.0, q.1);
                        if len(mul(sub([t[0], t[1]], [c[0], c[1]]), size)) > HOLE_MOTION {
                            let nt = t[2];
                            if (nt - nc).abs() <= HOLE_DEPTH * nt.max(nc).max(1e-30) {
                                hit[d] = [t[0], t[1]];
                                got[d] = true;
                            } else {
                                stop = true;
                            }
                        }
                    }
                }
            }
            let lr = got[0] && got[1] && len(mul(sub(hit[0], hit[1]), size)) <= HOLE_MOTION;
            let ud = got[2] && got[3] && len(mul(sub(hit[2], hit[3]), size)) <= HOLE_MOTION;
            let avg = |ks: &[usize]| -> [f32; 2] {
                let n = ks.len() as f32;
                [ks.iter().map(|&k| hit[k][0]).sum::<f32>() / n, ks.iter().map(|&k| hit[k][1]).sum::<f32>() / n]
            };
            let v = if lr && ud {
                Some(avg(&[0, 1, 2, 3]))
            } else if lr {
                Some(avg(&[0, 1]))
            } else if ud {
                Some(avg(&[2, 3]))
            } else {
                None
            };
            if let Some(v) = v {
                c[0] = v[0];
                c[1] = v[1];
            }
            let mut dilated = false;
            if dilate {
                let mut best = c;
                let mut nb = nc * (1.0 + DILATE_NEARER);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let t = stash.load(x as i32 + i, y as i32 + j);
                        if t[2] > nb {
                            nb = t[2];
                            best = t;
                            dilated = true;
                        }
                    }
                }
                c = best;
            }
            if let Some(pic) = pic
                && !dilated
            {
                c = shadow_texel(stash, pic, [x as i32, y as i32], c);
            }
            c
        })
    }

    /// The mending pass's shadows part for texel p (as `MEND_SOURCE`'s bit 4).
    fn shadow_texel(stash: &Img, pic: &Img, p: [i32; 2], mut c: [f32; 4]) -> [f32; 4] {
        let size = [stash.w as f32, stash.h as f32];
        let m = [stash.w as i32 - 1, stash.h as i32 - 1];
        let clamp = |q: [i32; 2]| [q[0].clamp(0, m[0]), q[1].clamp(0, m[1])];
        let lum = |q: [i32; 2]| pic.linear([(q[0] as f32 + 0.5) / size[0], (q[1] as f32 + 0.5) / size[1]])[0];
        let ring = [[-1, -1], [0, -1], [1, -1], [-1, 0], [1, 0], [-1, 1], [0, 1], [1, 1]];
        let mut rt = [[0.0f32; 4]; 8];
        let mut rl = [0.0f32; 8];
        for k in 0..8 {
            let q = clamp([p[0] + ring[k][0] * SHADOW_RING, p[1] + ring[k][1] * SHADOW_RING]);
            rt[k] = stash.load(q[0], q[1]);
            rl[k] = lum(q);
        }
        let v2 = |t: [f32; 4]| [t[0], t[1]];
        let (mut bk, mut bn) = (0usize, -1i32);
        for k in 0..8 {
            let n = (0..8).filter(|&j| same(v2(rt[k]), v2(rt[j]), size)).count() as i32;
            if n > bn {
                bn = n;
                bk = k;
            }
        }
        let vg = v2(rt[bk]);
        let (mut l1, mut l2, mut l3) = (0.0f32, 0.0f32, 0.0f32);
        let mut grounds = 0;
        for k in 0..8 {
            if same(v2(rt[k]), vg, size) {
                grounds += 1;
                let l = rl[k];
                if l > l1 {
                    l3 = l2;
                    l2 = l1;
                    l1 = l;
                } else if l > l2 {
                    l3 = l2;
                    l2 = l;
                } else if l > l3 {
                    l3 = l;
                }
            }
        }
        let mut plane = false;
        for k in 0..4 {
            let (ta, tb) = (rt[k], rt[7 - k]);
            if same(v2(ta), vg, size) && same(v2(tb), vg, size) {
                let pred = 0.5 * (ta[2] + tb[2]);
                if (c[2] - pred).abs() <= SHADOW_PLANE * pred.max(1e-30) {
                    plane = true;
                }
            }
        }
        let lp = lum(p);
        if !(grounds >= 3 && plane && same(v2(c), vg, size) && lp < SHADOW_DARK * l3) {
            return c;
        }
        let (mut bd, mut vo, mut bq) = (1e9f32, [0.0f32; 2], p);
        for dir in ring {
            let mut hit = false;
            for r in [2, 4, 8, 16, 24, 32] {
                let q = clamp([p[0] + dir[0] * r, p[1] + dir[1] * r]);
                let t = stash.load(q[0], q[1]);
                let dq = (((q[0] - p[0]) * (q[0] - p[0]) + (q[1] - p[1]) * (q[1] - p[1])) as f32).sqrt();
                if !hit && mover(v2(t), vg, size) {
                    hit = true;
                    if dq < bd {
                        bd = dq;
                        vo = v2(t);
                        bq = q;
                    }
                }
            }
        }
        if bd < 1e8 {
            // (HLSL's int division truncates toward zero, as Rust's.)
            let h = [p[0] + (bq[0] - p[0]) / 2, p[1] + (bq[1] - p[1]) / 2];
            let th = stash.load(h[0], h[1]);
            if mover(v2(th), vg, size) || lum(h) < SHADOW_DARK * l3 {
                c[0] = vo[0];
                c[1] = vo[1];
                c[3] = SHADOW_MARK;
            }
        }
        c
    }

    /// The `tiles` pass: per 32 output pixels, the largest motion (xy) and the farthest surface's (zw).
    fn tiles(stash: &Img, out: [usize; 2]) -> Img {
        let grid = [out[0].div_ceil(32), out[1].div_ceil(32)];
        Img::new(grid[0], grid[1], |tx, ty| {
            let (mut best, mut far) = (-1.0f32, f32::MAX);
            let (mut bv, mut fv) = ([0.0f32; 2], [0.0f32; 2]);
            for y in 0..8 {
                for x in 0..8 {
                    let pu = [(tx as f32 + (x as f32 + 0.5) / 8.0) / grid[0] as f32, (ty as f32 + (y as f32 + 0.5) / 8.0) / grid[1] as f32];
                    let s = stash.point(pu);
                    let l = s[0] * s[0] + s[1] * s[1];
                    if l > best {
                        best = l;
                        bv = [s[0], s[1]];
                    }
                    if s[2] < far {
                        far = s[2];
                        fv = [s[0], s[1]];
                    }
                }
            }
            [bv[0], bv[1], fv[0], fv[1]]
        })
    }

    /// The Catmull-Rom sample of `pic` at uv (9 bilinear taps, as `cubic`).
    fn cubic(pic: &Img, uv: [f32; 2]) -> f32 {
        let ts = [pic.w as f32, pic.h as f32];
        let mut w = [[0.0f32; 2]; 3];
        let mut p = [[0.0f32; 2]; 3];
        for i in 0..2 {
            let sp = uv[i] * ts[i];
            let p1 = (sp - 0.5).floor() + 0.5;
            let f = sp - p1;
            let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
            let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
            let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
            let w3 = f * f * (-0.5 + 0.5 * f);
            let w12 = w1 + w2;
            w[0][i] = w0;
            w[1][i] = w12;
            w[2][i] = w3;
            p[0][i] = (p1 - 1.0) / ts[i];
            p[1][i] = (p1 + w2 / w12) / ts[i];
            p[2][i] = (p1 + 2.0) / ts[i];
        }
        let mut r = 0.0;
        for j in 0..3 {
            for i in 0..3 {
                r += pic.linear([p[i][0], p[j][1]])[0] * w[i][0] * w[j][1];
            }
        }
        r.max(0.0)
    }

    /// The `ahead` pass: `pic` (one channel in .0) carried on `s` of a frame along `stash` (raw, or mended by
    /// the caller with `parts.holes`).
    pub(crate) fn ahead(stash: &Img, pic: &Img, s: f32, parts: Parts) -> Img {
        let t = tiles(stash, [pic.w, pic.h]);
        let rs = [stash.w as f32, stash.h as f32];
        let at_b = |pu: [f32; 2]| stash.point(sat(pu));
        Img::new(pic.w, pic.h, |px, py| {
            let x = [(px as f32 + 0.5) / pic.w as f32, (py as f32 + 0.5) / pic.h as f32];
            let tc = [
                ((x[0] * t.w as f32).floor() as i32).clamp(0, t.w as i32 - 1),
                ((x[1] * t.h as f32).floor() as i32).clamp(0, t.h as i32 - 1),
            ];
            let own = at_b(x);
            let own_v = [own[0], own[1]];
            let mut cand = [[0.0f32; 2]; 11];
            let mut back = [[0.0f32; 2]; 9];
            cand[0] = own_v;
            let mut n = 2;
            for j in -1..=1 {
                for i in -1..=1 {
                    let tt = t.load(tc[0] + i, tc[1] + j);
                    back[n - 2] = [tt[2], tt[3]];
                    cand[n] = [tt[0], tt[1]];
                    n += 1;
                }
            }
            let (mut found, mut bd, mut bp) = (false, f32::MIN, x);
            let (mut bsh, mut bn) = (false, 0.0f32);
            for (c, &v0) in cand.iter().enumerate() {
                if c == 1 && len(xs(mul(own_v, rs), s)) < 0.5 {
                    continue;
                }
                if c >= 2 && (len(xs(mul(sub(v0, own_v), rs), s)) < 0.5 || len(xs(mul(v0, rs), s)) < 0.5) {
                    continue;
                }
                let mut p = sub(x, xs(v0, s));
                let mut st = at_b(p);
                for _ in 0..3 {
                    p = sub(x, xs([st[0], st[1]], s));
                    st = at_b(p);
                }
                let e = len(mul(sub([p[0] + s * st[0], p[1] + s * st[1]], x), rs));
                let d = st[2];
                let sh = parts.shadow && st[3] < -0.5;
                let mut better = !found || d > bd;
                if found && sh != bsh {
                    better = if sh { d * (1.0 + SHADOW_WIN) > bn } else { d > bn * (1.0 + SHADOW_WIN) };
                }
                if inside(p) && e < 1.0 + 0.05 * len(xs(mul([st[0], st[1]], rs), s)) && better {
                    found = true;
                    bd = d;
                    bsh = sh;
                    bn = d;
                    bp = p;
                }
            }
            if !found {
                let mut fd = f32::MAX;
                for &b in &back {
                    let p = sub(x, xs(b, s));
                    let st = at_b(p);
                    let d = st[2];
                    if inside(p) && len(mul(sub([p[0] + s * st[0], p[1] + s * st[1]], x), rs)) < 1.0 + 0.05 * len(xs(mul([st[0], st[1]], rs), s)) && d < fd {
                        fd = d;
                        bp = p;
                        found = true;
                    }
                }
            }
            if !found {
                bp = sat(sub(x, xs(own_v, s)));
            }
            if !found && parts.reveal {
                let nb = at_b(bp)[2] * REVEAL_FARTHER;
                let (mut pick, mut pd) = (bp, f32::MAX);
                for &v in cand.iter().chain(back.iter()) {
                    let q = sub(x, xs(v, s));
                    let dq = len(mul(sub(q, x), rs));
                    if inside(q) && dq < pd && at_b(q)[2] < nb {
                        pd = dq;
                        pick = q;
                    }
                }
                bp = pick;
            }
            let c = cubic(pic, bp);
            [c, c, c, 1.0]
        })
    }

    /// The slide: mended first with `parts.holes` or `parts.dilate`.
    pub(crate) fn slide(stash: &Img, pic: &Img, s: f32, parts: Parts) -> Img {
        if parts.holes || parts.dilate || parts.shadow {
            ahead(&mend_with(stash, parts.shadow.then_some(pic), parts.holes, parts.dilate), pic, s, parts)
        } else {
            ahead(stash, pic, s, parts)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::twin::{self, Img, Parts};

    /// A made scene like the 22:15 flight's sedan: a road (far, nearness 0.2, textured) under a camera that
    /// moves it `bg` a frame, and a car (near, 0.5) moving `car` a frame: a body (0.30), a bright roof (0.85)
    /// on its top quarter, and a dark glass band (0.08) below the roof drawn at the car's depth with the
    /// camera's motion only (as the title's glass). Output `out` pixels; the stash at the render size `render`,
    /// sampled at each texel's centre with a jitter of a quarter texel, then dilated 3 x 3 by the nearest (the
    /// stash pass). Motion in shares of the picture, from the last frame to this one.
    struct Scene {
        out: [usize; 2],
        render: [usize; 2],
        bg: [f32; 2],
        car: [f32; 2],
        /// The car's top left corner and size at time 0, in shares.
        at: [f32; 2],
        size: [f32; 2],
        /// Stash texels the motion edge lies inside the visible one (the upscaler's soft, lagging edge).
        shrink: f32,
    }

    #[derive(PartialEq, Clone, Copy)]
    enum Part {
        Road,
        Body,
        Roof,
        Glass,
    }

    impl Scene {
        fn flight_like() -> Scene {
            let out = [240, 136];
            Scene {
                out,
                render: [160, 91],
                bg: [1.0 / out[0] as f32, 1.0 / out[1] as f32],
                car: [-6.0 / out[0] as f32, -4.0 / out[1] as f32],
                at: [0.4, 0.4],
                size: [72.0 / out[0] as f32, 40.0 / out[1] as f32],
                shrink: 0.0,
            }
        }

        /// What is at uv at time t (frames after N).
        fn part(&self, uv: [f32; 2], t: f32) -> Part {
            self.part_in(uv, t, 0.0)
        }

        /// [`Scene::part`] with the car `inset` shares smaller on each side.
        fn part_in(&self, uv: [f32; 2], t: f32, inset: f32) -> Part {
            let c = [self.at[0] + t * self.car[0] + inset, self.at[1] + t * self.car[1] + inset];
            let l = [(uv[0] - c[0]) / (self.size[0] - 2.0 * inset), (uv[1] - c[1]) / (self.size[1] - 2.0 * inset)];
            if !(0.0..1.0).contains(&l[0]) || !(0.0..1.0).contains(&l[1]) {
                return Part::Road;
            }
            if l[1] < 0.25 {
                Part::Roof
            } else if l[1] < 0.55 && (0.12..0.88).contains(&l[0]) {
                Part::Glass
            } else {
                Part::Body
            }
        }

        fn road(&self, uv: [f32; 2], t: f32) -> f32 {
            let w = [(uv[0] - t * self.bg[0]) * self.out[0] as f32, (uv[1] - t * self.bg[1]) * self.out[1] as f32];
            0.55 + 0.08 * (w[0] * 0.7).sin() * (w[1] * 0.45).cos()
        }

        fn colour(&self, uv: [f32; 2], t: f32) -> f32 {
            match self.part(uv, t) {
                Part::Road => self.road(uv, t),
                Part::Body => 0.30,
                Part::Roof => 0.85,
                Part::Glass => 0.08,
            }
        }

        /// The picture at time t, 4 x 4 samples a pixel (the upscaler's smooth edges).
        fn picture(&self, t: f32) -> Img {
            let [w, h] = self.out;
            Img::new(w, h, |x, y| {
                let mut c = 0.0;
                for j in 0..4 {
                    for i in 0..4 {
                        c += self.colour([(x as f32 + (i as f32 + 0.5) / 4.0) / w as f32, (y as f32 + (j as f32 + 0.5) / 4.0) / h as f32], t);
                    }
                }
                [c / 16.0, c / 16.0, c / 16.0, 1.0]
            })
        }

        /// N's stash (time 0).
        fn stash(&self) -> Img {
            let [w, h] = self.render;
            let raw = Img::new(w, h, |x, y| {
                let uv = [(x as f32 + 0.75) / w as f32, (y as f32 + 0.25) / h as f32];
                match self.part_in(uv, 0.0, self.shrink / w as f32) {
                    Part::Road => [self.bg[0], self.bg[1], 0.2, 1.0],
                    Part::Glass => [self.bg[0], self.bg[1], 0.5, 1.0],
                    _ => [self.car[0], self.car[1], 0.5, 1.0],
                }
            });
            Img::new(w, h, |x, y| {
                let mut best = raw.load(x as i32, y as i32);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let s = raw.load(x as i32 + i, y as i32 + j);
                        if s[2] > best[2] {
                            best = s;
                        }
                    }
                }
                best
            })
        }
    }

    /// Wrong pixels of `got` against `want`: off by more than 0.12, (all, darker, lighter).
    fn wrong(got: &Img, want: &Img) -> (usize, usize, usize) {
        let mut n = (0, 0, 0);
        for (g, w) in got.px.iter().zip(&want.px) {
            let d = g[0] - w[0];
            if d.abs() > 0.12 {
                n.0 += 1;
                if d < 0.0 {
                    n.1 += 1;
                } else {
                    n.2 += 1;
                }
            }
        }
        n
    }

    fn run(scene: &Scene, a: f32, parts: Parts) -> ((usize, usize, usize), Img, Img) {
        let out = twin::slide(&scene.stash(), &scene.picture(0.0), a, parts);
        let truth = scene.picture(a);
        (wrong(&out, &truth), out, truth)
    }

    /// The default (every part) against the plain gap frame on the made car, its motion edge 0, 1 and 2 stash
    /// texels inside its visible edge, at a quarter, half and three quarters of a frame: at most a third of the
    /// wrong pixels everywhere (the counts per part are printed; the research note has them).
    #[test]
    fn the_edges_make_the_car_slides_right() {
        for shrink in [0.0f32, 1.0, 2.0] {
            let scene = Scene { shrink, ..Scene::flight_like() };
            for a in [0.25f32, 0.5, 0.75] {
                let (plain, ..) = run(&scene, a, twin::NONE);
                let (all, ..) = run(&scene, a, twin::ALL);
                let one = |p: Parts| run(&scene, a, p).0;
                eprintln!(
                    "shrink {shrink} a {a}: plain {plain:?} holes {:?} dilate {:?} reveal {:?} holes+dilate {:?} all {all:?}",
                    one(Parts { holes: true, ..twin::NONE }),
                    one(Parts { dilate: true, ..twin::NONE }),
                    one(Parts { reveal: true, ..twin::NONE }),
                    one(Parts { holes: true, dilate: true, ..twin::NONE }),
                );
                assert!(all.0 * 3 <= plain.0, "shrink {shrink} a {a}: all {all:?} against plain {plain:?}");
                assert!(all.1 * 10 <= plain.1.max(10), "shrink {shrink} a {a}: dark wrong pixels {all:?} against plain {plain:?}");
            }
        }
    }

    /// The glass's bottom edge: plain, it stays where it was in N (the car slides past its own glass);
    /// with the holes mended it moves with the car, as at time a.
    #[test]
    fn the_glass_moves_with_its_car() {
        let scene = Scene::flight_like();
        let a = 0.75;
        let [w, h] = scene.out;
        // (The glass's top edge at time a, in the middle of the car's width: N's edge moved by a of the car's motion.)
        let top0 = (scene.at[1] + 0.55 * scene.size[1]) * h as f32;
        let top_a = top0 + a * scene.car[1] * h as f32;
        let mid = ((scene.at[0] + 0.5 * scene.size[0] + a * scene.car[0]) * w as f32) as usize;
        let row = |img: &Img, y: f32| img.px[(y as usize) * w + mid][0];
        let (_, plain, truth) = run(&scene, a, twin::NONE);
        let (_, all, _) = run(&scene, a, twin::ALL);
        // (Between N's and time a's bottom edge of the glass: the body at time a (the car moves up); the plain
        // carry kept the glass there, still.)
        let y = (top_a + top0) * 0.5;
        assert!(top0 - top_a >= 2.0, "the edge moves at least 2 pixels: {top0} -> {top_a}");
        assert!((row(&truth, y) - 0.30).abs() < 0.05, "the body there at time a {}", row(&truth, y));
        assert!(row(&plain, y) < 0.15, "plain: the glass stayed {}", row(&plain, y));
        assert!((row(&all, y) - row(&truth, y)).abs() < 0.12, "mended: the body {} vs {}", row(&all, y), row(&truth, y));
    }

    /// A see-through hole (its depth the road's) keeps its own motion: the mending pass leaves it.
    #[test]
    fn a_see_through_hole_keeps_its_own_motion() {
        let (w, h) = (64, 32);
        let car = [-4.0 / w as f32, 0.0];
        let road = [0.5 / w as f32, 0.0];
        let stash = Img::new(w, h, |x, y| {
            let hole = (28..36).contains(&x) && (12..20).contains(&y);
            let body = (16..48).contains(&x) && (8..24).contains(&y);
            if body && !hole { [car[0], car[1], 0.5, 1.0] } else { [road[0], road[1], 0.2, 1.0] }
        });
        let m = twin::mend(&stash, true, false);
        assert_eq!(m.load(31, 15)[0], road[0], "the hole kept the road's motion");
        // (The same hole at the car's depth is glass: it takes the car's.)
        let glass = Img::new(w, h, |x, y| {
            let mut s = stash.load(x as i32, y as i32);
            if (28..36).contains(&x) && (12..20).contains(&y) {
                s[2] = 0.5;
            }
            s
        });
        let m = twin::mend(&glass, true, false);
        assert!((m.load(31, 15)[0] - car[0]).abs() < 1e-6, "the glass took the car's motion {}", m.load(31, 15)[0]);
        // (The road beside the car is no hole: untouched.)
        assert_eq!(m.load(4, 4)[0], road[0]);
        assert_eq!(m.load(31, 2)[0], road[0]);
    }

    /// A made scene like the 2026-12-30 flight's pickup: a box (bright, nearness 0.5) moving up 8 pixels a frame
    /// over a road (textured, nearness 0.2, a plane) that the camera moves down 2, and its shadow on the road
    /// right below it (36 pixels long, 0.3 of the road's light), moving with it. The stash has the road's motion
    /// at the shadow (as the title's: a shadow is lighting, not a surface). With `line`, a bright lane line
    /// (0.95) on the road 12 pixels right of the box; with `patch`, a dark patch of road (0.12) far left.
    struct ShadowScene {
        out: [usize; 2],
        render: [usize; 2],
        bg: [f32; 2],
        car: [f32; 2],
        line: bool,
        patch: bool,
    }

    impl ShadowScene {
        fn new() -> ShadowScene {
            let out = [240, 136];
            ShadowScene { out, render: [160, 91], bg: [0.0, 2.0 / out[1] as f32], car: [0.0, -8.0 / out[1] as f32], line: false, patch: false }
        }

        /// The box's and its shadow's rectangles at time t, in pixels: (x0, x1, y0, y1).
        fn rects(&self, t: f32) -> ([f32; 4], [f32; 4]) {
            let [w, h] = [self.out[0] as f32, self.out[1] as f32];
            let y0 = 0.35 * h + t * self.car[1] * h;
            let x0 = 0.4 * w + t * self.car[0] * w;
            let b = [x0, x0 + 60.0, y0, y0 + 30.0];
            (b, [b[0], b[1], b[3], b[3] + 36.0])
        }

        fn colour(&self, px: [f32; 2], t: f32) -> f32 {
            let (b, sh) = self.rects(t);
            let inr = |r: [f32; 4]| px[0] >= r[0] && px[0] < r[1] && px[1] >= r[2] && px[1] < r[3];
            if inr(b) {
                return 0.85;
            }
            // (The road's own point: where it was at time 0.)
            let g = [px[0] - t * self.bg[0] * self.out[0] as f32, px[1] - t * self.bg[1] * self.out[1] as f32];
            let mut c = 0.55 + 0.08 * (g[0] * 0.7).sin() * (g[1] * 0.45).cos();
            if self.line && (b[1] + 12.0..b[1] + 15.0).contains(&g[0]) {
                c = 0.95;
            }
            if self.patch && (10.0..30.0).contains(&g[0]) && (50.0..80.0).contains(&g[1]) {
                c = 0.12;
            }
            if inr(sh) { c * 0.3 } else { c }
        }

        fn picture(&self, t: f32) -> Img {
            let [w, h] = self.out;
            Img::new(w, h, |x, y| {
                let mut c = 0.0;
                for j in 0..4 {
                    for i in 0..4 {
                        c += self.colour([x as f32 + (i as f32 + 0.5) / 4.0, y as f32 + (j as f32 + 0.5) / 4.0], t);
                    }
                }
                [c / 16.0, c / 16.0, c / 16.0, 1.0]
            })
        }

        fn stash(&self) -> Img {
            let [w, h] = self.render;
            let (b, _) = self.rects(0.0);
            let raw = Img::new(w, h, |x, y| {
                let px = [(x as f32 + 0.75) / w as f32 * self.out[0] as f32, (y as f32 + 0.25) / h as f32 * self.out[1] as f32];
                if px[0] >= b[0] && px[0] < b[1] && px[1] >= b[2] && px[1] < b[3] {
                    [self.car[0], self.car[1], 0.5, 1.0]
                } else {
                    [self.bg[0], self.bg[1], 0.2, 1.0]
                }
            });
            Img::new(w, h, |x, y| {
                let mut best = raw.load(x as i32, y as i32);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let s = raw.load(x as i32 + i, y as i32 + j);
                        if s[2] > best[2] {
                            best = s;
                        }
                    }
                }
                best
            })
        }

        /// Wrong pixels (off by more than 0.12) inside `r` (pixels) of `got` against the truth at time a.
        fn wrong_in(&self, got: &Img, a: f32, r: [f32; 4]) -> usize {
            let truth = self.picture(a);
            let mut n = 0;
            for y in (r[2].max(0.0) as usize)..(r[3].min(self.out[1] as f32) as usize) {
                for x in (r[0].max(0.0) as usize)..(r[1].min(self.out[0] as f32) as usize) {
                    if (got.px[y * self.out[0] + x][0] - truth.px[y * self.out[0] + x][0]).abs() > 0.12 {
                        n += 1;
                    }
                }
            }
            n
        }
    }

    /// The shadows follow their caster (the flight's "shadows at a lower fps"): without the part, the slide
    /// keeps the shadow on the road where N had it (wrong pixels at its ends, growing with a); with it, the
    /// shadow moves with the box. Counted around the shadow (its rectangle at time 0 and at a, 4 pixels more).
    #[test]
    fn the_shadow_moves_with_its_caster() {
        let scene = ShadowScene::new();
        let follow = Parts { shadow: true, ..twin::ALL };
        for a in [0.25f32, 0.5, 0.75] {
            let (_, s0) = scene.rects(0.0);
            let (_, sa) = scene.rects(a);
            let around = [s0[0].min(sa[0]) - 4.0, s0[1].max(sa[1]) + 4.0, s0[2].min(sa[2]) - 4.0, s0[3].max(sa[3]) + 4.0];
            let pic = scene.picture(0.0);
            let before = scene.wrong_in(&twin::slide(&scene.stash(), &pic, a, twin::ALL), a, around);
            let after = scene.wrong_in(&twin::slide(&scene.stash(), &pic, a, follow), a, around);
            eprintln!("a {a}: wrong pixels around the shadow before {before}, after {after}");
            assert!(before >= 60, "a {a}: the shadow is wrong without the part ({before})");
            assert!(after * 4 <= before, "a {a}: after {after} against before {before}");
        }
    }

    /// The part moves only shadows: a bright lane line beside the box and a dark patch of road far from it stay
    /// with the road (no more wrong pixels there than without the part); the whole picture is no worse.
    #[test]
    fn lines_and_dark_road_stay_with_the_road() {
        let scene = ShadowScene { line: true, patch: true, ..ShadowScene::new() };
        let follow = Parts { shadow: true, ..twin::ALL };
        let a = 0.75;
        let pic = scene.picture(0.0);
        let stash = scene.stash();
        let before = twin::slide(&stash, &pic, a, twin::ALL);
        let after = twin::slide(&stash, &pic, a, follow);
        let (b, _) = scene.rects(0.0);
        let line = [b[1] + 8.0, b[1] + 20.0, 0.0, 136.0];
        let patch = [6.0, 34.0, 46.0, 84.0];
        for (name, r) in [("line", line), ("patch", patch)] {
            let (wb, wa) = (scene.wrong_in(&before, a, r), scene.wrong_in(&after, a, r));
            eprintln!("{name}: before {wb}, after {wa}");
            assert!(wa <= wb, "{name}: after {wa} against before {wb}");
        }
        let all = [0.0, 240.0, 0.0, 136.0];
        assert!(scene.wrong_in(&after, a, all) < scene.wrong_in(&before, a, all));
        // (The mending pass marked shadow texels and nothing on the line or the patch.)
        let m = twin::mend_with(&stash, Some(&pic), true, true);
        let marked = |x0: f32, x1: f32, y0: f32, y1: f32| {
            let (sx, sy) = (160.0 / 240.0, 91.0 / 136.0);
            let mut n = 0;
            for y in (y0 * sy) as i32..(y1 * sy) as i32 {
                for x in (x0 * sx) as i32..(x1 * sx) as i32 {
                    n += usize::from(m.load(x, y)[3] < -0.5);
                }
            }
            n
        };
        let (_, sh) = scene.rects(0.0);
        assert!(marked(sh[0] + 4.0, sh[1] - 4.0, sh[2] + 4.0, sh[3] - 4.0) > 100, "the shadow is marked");
        assert_eq!(marked(line[0], line[1], 0.0, 136.0), 0, "the line is not");
        assert_eq!(marked(patch[0], patch[1], patch[2], patch[3]), 0, "the patch is not");
    }

    /// With every part off the twin is the plain gap frame: a still scene stays as it is.
    #[test]
    fn nothing_moving_nothing_changes() {
        let scene = Scene { bg: [0.0, 0.0], car: [0.0, 0.0], ..Scene::flight_like() };
        for parts in [twin::NONE, twin::ALL, Parts { shadow: true, ..twin::ALL }] {
            let (n, ..) = run(&scene, 0.5, parts);
            assert_eq!(n.0, 0, "{parts:?}");
        }
    }
}
