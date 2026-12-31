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
//! - **gap-ahead** (`CMAC_AMD_MUDVISION_GAPAHEAD`, `super::gapahead`): GDFG's classed, reactive and thin rules: a
//!   classed, reactive or thin point whose own surface is still at x - s v(x) keeps it, never a farther surface
//!   (the hair specks on slides 0-1); a reactive one is pulled toward N's own point as mode 0 pulls.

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
        /// Shadows follow their caster (`CMAC_AMD_MUDVISION_SHADOW_FOLLOW`): the ahead pass's bit 2 with N's
        /// follow field ([`follow_field`]).
        pub shadow: bool,
        /// `CMAC_AMD_MUDVISION_STEADY`'s sharp (the ahead pass's ext.w bit 4, `gapframe.rs`'s `mv_sharp`).
        pub sharp: bool,
        /// `CMAC_AMD_MUDVISION_STEADY`'s chase (the ahead pass's ext.w bit 8 with `reveal`, the mending pass's
        /// prm.w bit 4 with `dilate`): a chase camera's subject still on the picture over a streaming background.
        pub chase: bool,
        /// `CMAC_AMD_MUDVISION_STEADY`'s ground (the ahead pass's ext.w bit 1024, with `chase`): the CHASE walk takes
        /// only a texel moving the background's way (GDFG's 0.35 edge guard), over the whole band.
        pub ground: bool,
        /// `CMAC_AMD_MUDVISION_GAPAHEAD`'s class (ext.w bit 16, `gapframe.rs`' hold): a classed point still on its
        /// surface along its own motion keeps it, never a farther surface.
        pub class: bool,
        /// Its react (bit 32): a reactive point (half or more) holds as a classed one, and is pulled toward N's own
        /// point by its level. Sent only while mode 0 pulls (STEADY's REACT off), so not in [`ALL`].
        pub react: bool,
        /// Its thin (bit 64): a point on a thin run of the stash (1 + 2 rims or fewer) holds as a classed one.
        pub thin: bool,
        /// Its point read (bit 128, by name only): a thin source read as one point of the picture.
        pub point: bool,
        /// `CMAC_AMD_MUDVISION_EDGEMOTION` (the ahead pass's ext.w bit 2048): GDFG's FG3e edge motion, where every start
        /// left the picture a fallback source that does not go x's own way (the 0.35 rule) walked off toward x, the
        /// reveal's pick and CHASE not asked.
        pub edge_motion: bool,
    }

    /// `MV_GROUND_SPEED` and `MV_GROUND_COS`: GROUND's share of the background's speed and its angle's cosine.
    const GROUND_SPEED: f32 = 0.35;
    const GROUND_COS: f32 = 0.7;
    /// `MV_GROUND_REACH`: GROUND's 4 points around, pixels off.
    const GROUND_REACH: f32 = 2.0;
    /// `mv_ground`: motion v goes background motion g's way (size: texels a share).
    fn ground_way(v: [f32; 2], g: [f32; 2], size: [f32; 2]) -> bool {
        let (a, b) = (mul(v, size), mul(g, size));
        let (la, lb) = (len(a), len(b));
        a[0] * b[0] + a[1] * b[1] > GROUND_COS * la * lb && la >= GROUND_SPEED * lb
    }

    pub(crate) const NONE: Parts = Parts {
        holes: false,
        dilate: false,
        reveal: false,
        shadow: false,
        sharp: false,
        chase: false,
        ground: false,
        class: false,
        react: false,
        thin: false,
        point: false,
        edge_motion: false,
    };
    /// What the slides get by default (STEADY's REACT on, so no react).
    pub(crate) const ALL: Parts = Parts {
        holes: true,
        dilate: true,
        reveal: true,
        shadow: false,
        sharp: false,
        chase: true,
        ground: true,
        class: true,
        react: false,
        thin: true,
        point: false,
        edge_motion: true,
    };

    const SHADOW_DARK: f32 = 0.5;
    const SHADOW_RING: f32 = 40.0;
    const SHADOW_PLANE: f32 = 0.03;
    const SHADOW_MOVED: f32 = 0.6;
    const SHADOW_STILL: f32 = 0.85;
    const SHADOW_PENUMBRA: f32 = 0.92;
    const SHADOW_RISE: f32 = 1.02;

    /// `mv_same`: the same motion within a texel or a fifth of the larger.
    fn same(a: [f32; 2], b: [f32; 2], size: [f32; 2]) -> bool {
        len(mul(sub(a, b), size)) <= 1.0f32.max(0.2 * len(mul(a, size)).max(len(mul(b, size))))
    }

    /// The three brightest so far (`a`, brightest first; 0 for none yet) with `l` taken in, as `follow_field`'s.
    fn top3(a: &mut [f32; 3], l: f32) {
        if l > a[0] {
            *a = [l, a[0], a[1]];
        } else if l > a[1] {
            *a = [a[0], l, a[1]];
        } else if l > a[2] {
            a[2] = l;
        }
    }

    /// `mv_mover`: off the ground's motion by more than 2 texels and half the ground's.
    fn mover(v: [f32; 2], ground: [f32; 2], size: [f32; 2]) -> bool {
        len(mul(sub(v, ground), size)) > 2.0f32.max(0.5 * len(mul(ground, size)))
    }

    /// `mv_follow_code`: 2 a moving shadow, 3 its soft trailing end (`follow_spread`'s trail), 1 beside one, 0
    /// neither.
    pub(crate) fn code(z: f32) -> f32 {
        ((z + 8.0) / 16.0).floor()
    }

    /// `follow_lum`: a picture's light at each stash texel.
    fn light(stash: &Img, pic: &Img) -> Img {
        let size = [stash.w as f32, stash.h as f32];
        Img::new(stash.w, stash.h, |x, y| {
            let l = pic.linear([(x as f32 + 0.5) / size[0], (y as f32 + 0.5) / size[1]])[0];
            [l, 0.0, 0.0, 1.0]
        })
    }

    /// N's follow field (`gapframe.rs`'s `FOLLOW_HLSL`: `follow_lum`, `follow_tiles`, `follow_grow`,
    /// `follow_field`, `follow_spread`), from N's stash and picture and the last frame's picture (None: no
    /// evidence, nothing moves); `k` the scale (render height / 1440 on the card).
    pub(crate) fn follow_field(stash: &Img, pic: &Img, last: Option<&Img>, k: f32) -> Img {
        follow_field_by(stash, pic, last, k, true)
    }

    /// [`follow_field`]; `gates` false: without its cheap gates and early stops (the light of all 16 ring texels,
    /// the motion bounds, and here the search's first hits too), as before they were added: the same field.
    pub(crate) fn follow_field_by(stash: &Img, pic: &Img, last: Option<&Img>, k: f32, gates: bool) -> Img {
        follow_field_with(stash, pic, last, k, gates, true)
    }

    /// [`follow_field_by`]; `chase` (STEADY's CHASE, the field pass's prm.x): an evidence point whose ground point a
    /// frame ago is not on the ground in N's stash (under a still caster: a chase camera's own car) votes in the
    /// caster's frame instead.
    pub(crate) fn follow_field_with(stash: &Img, pic: &Img, last: Option<&Img>, k: f32, gates: bool, chase: bool) -> Img {
        follow_field_back(stash, pic, last, k, gates, chase, None)
    }

    /// [`follow_field_with`] with N's BACK mask (`back::twin::mask` at the stash's size, the field pass's T5 with prm.y
    /// 1): an edge's vote is moved only where the mask's change detector says its light changed the right way
    /// (lighter behind, darker ahead), and still where it says unchanged.
    pub(crate) fn follow_field_back(stash: &Img, pic: &Img, last: Option<&Img>, k: f32, gates: bool, chase: bool, mask: Option<&Img>) -> Img {
        let now = light(stash, pic);
        let prev = last.map(|l| light(stash, l));
        let grown = bounds(stash, k);
        let raw = Img::new(stash.w, stash.h, |x, y| field_texel(stash, &now, prev.as_ref(), &grown, k, [x as i32, y as i32], gates, chase, mask));
        zone(&raw, &now, k)
    }

    /// `follow_tiles` then `follow_grow`: the least (0, 1) and most (2, 3) motion of each 32 x 32 tile's texels,
    /// then of every tile within the search's reach of each.
    fn bounds(stash: &Img, k: f32) -> Img {
        const TILE: usize = 32;
        let (tw, th) = (stash.w.div_ceil(TILE), stash.h.div_ceil(TILE));
        let tiles = Img::new(tw, th, |tx, ty| {
            let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
            for y in ty * TILE..((ty + 1) * TILE).min(stash.h) {
                for x in tx * TILE..((tx + 1) * TILE).min(stash.w) {
                    let v = stash.load(x as i32, y as i32);
                    b = [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])];
                }
            }
            b
        });
        let g = (1.max((192.0 * k + 0.5) as i32) + 32) / 32;
        // (`MV_GROW_MOST`: past it, every motion.)
        if g > 16 {
            return Img::new(tw, th, |_, _| [f32::NEG_INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::INFINITY]);
        }
        Img::new(tw, th, |tx, ty| {
            let mut b = tiles.load(tx as i32, ty as i32);
            for j in -g..=g {
                for i in -g..=g {
                    let n = tiles.load(tx as i32 + i, ty as i32 + j);
                    b = [b[0].min(n[0]), b[1].min(n[1]), b[2].max(n[2]), b[3].max(n[3])];
                }
            }
            b
        })
    }

    const RING: [[i32; 2]; 8] = [[-1, -1], [0, -1], [1, -1], [-1, 0], [1, 0], [-1, 1], [0, 1], [1, 1]];

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    fn field_texel(stash: &Img, now: &Img, prev: Option<&Img>, grown: &Img, k: f32, p: [i32; 2], gates: bool, chase: bool, mask: Option<&Img>) -> [f32; 4] {
        let size = [stash.w as f32, stash.h as f32];
        let m = [stash.w as i32 - 1, stash.h as i32 - 1];
        let clamp = |q: [i32; 2]| [q[0].clamp(0, m[0]), q[1].clamp(0, m[1])];
        let v2 = |t: [f32; 4]| [t[0], t[1]];
        let at = |img: &Img, t: [f32; 2]| img.linear([t[0] / size[0], t[1] / size[1]])[0];
        let none = [0.0f32; 4];
        if gates && prev.is_none() {
            return none;
        }
        let r1 = 8.max((SHADOW_RING * k + 0.5) as i32);
        let lp = now.load(p[0], p[1])[0];
        let mut rq = [[0i32; 2]; 16];
        let mut rl = [0.0f32; 16];
        let mut lmax = 0.0f32;
        let mut a = [0.0f32; 3];
        for j in 0..16 {
            let r = if j < 8 { r1 } else { 3 * r1 };
            rq[j] = clamp([p[0] + RING[j & 7][0] * r, p[1] + RING[j & 7][1] * r]);
            rl[j] = now.load(rq[j][0], rq[j][1])[0];
            lmax = lmax.max(rl[j]);
            top3(&mut a, rl[j]);
        }
        // (With the gates: below half the third brightest of all 16, as lp < lit needs.)
        if !(lp < SHADOW_DARK * if gates { a[2] } else { lmax }) {
            return none;
        }
        if gates {
            // (No two motions in reach a mover's distance apart, the ring within that reach: whatever the ground.)
            let b = grown.load(p[0] / 32, p[1] / 32);
            let reach = 32 * ((1.max((192.0 * k + 0.5) as i32) + 32) / 32) - 31;
            let span = [(b[2] - b[0]) * size[0], (b[3] - b[1]) * size[1]];
            let low = [b[0].max(-b[2]).max(0.0) * size[0], b[1].max(-b[3]).max(0.0) * size[1]];
            if 3 * r1 <= reach && len(span) * 1.001 < 2.0f32.max(0.5 * len(low) * 0.999) {
                return none;
            }
        }
        let c = stash.load(p[0], p[1]);
        let rt: Vec<[f32; 4]> = rq.iter().map(|q| stash.load(q[0], q[1])).collect();
        let (mut bk, mut bn) = (0usize, -1i32);
        for k1 in 0..8 {
            let n = (0..8).filter(|&j| same(v2(rt[k1]), v2(rt[j]), size)).count() as i32;
            if n > bn {
                bn = n;
                bk = k1;
            }
        }
        let vg = v2(rt[bk]);
        let (mut l1, mut l2, mut l3) = (0.0f32, 0.0f32, 0.0f32);
        let mut grounds = 0;
        for k2 in 0..16 {
            if same(v2(rt[k2]), vg, size) {
                grounds += 1;
                let l = rl[k2];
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
        for k3 in 0..4 {
            let (ta, tb) = (rt[k3], rt[7 - k3]);
            if same(v2(ta), vg, size) && same(v2(tb), vg, size) {
                let pred = 0.5 * (ta[2] + tb[2]);
                if (c[2] - pred).abs() <= SHADOW_PLANE * pred.max(1e-30) {
                    plane = true;
                }
            }
        }
        let lit = SHADOW_DARK * l3;
        let Some(prev) = prev else { return none };
        if !(grounds >= 3 && plane && same(v2(c), vg, size) && lp < lit) {
            return none;
        }
        if gates {
            // (No motion within the search's reach can be a mover's.)
            let b = grown.load(p[0] / 32, p[1] / 32);
            let far = [(b[0] - vg[0]).abs().max((b[2] - vg[0]).abs()) * size[0], (b[1] - vg[1]).abs().max((b[3] - vg[1]).abs()) * size[1]];
            if len(far) * 1.001 < 2.0f32.max(0.5 * len(mul(vg, size))) {
                return none;
            }
        }
        let (mut bd, mut vo, mut bq) = (1e9f32, [0.0f32; 2], p);
        let (mut bdv, mut blo, mut bhi) = ([0i32; 2], 0i32, 0i32);
        for dir in RING {
            let mut hit = false;
            let mut rlo = 0;
            for r in [2, 4, 8, 16, 32, 64, 128, 192] {
                let rr = 1.max((r as f32 * k + 0.5) as i32);
                let q = clamp([p[0] + dir[0] * rr, p[1] + dir[1] * rr]);
                let t = stash.load(q[0], q[1]);
                let dq = (((q[0] - p[0]).pow(2) + (q[1] - p[1]).pow(2)) as f32).sqrt();
                // (With the gates: nothing nearer further out, nor after the first hit.)
                if gates && (hit || !(dq < bd)) {
                    break;
                }
                if !hit && mover(v2(t), vg, size) {
                    hit = true;
                    if dq < bd {
                        bd = dq;
                        vo = v2(t);
                        bq = q;
                        (bdv, blo, bhi) = (dir, rlo, rr);
                    }
                }
                if !hit {
                    rlo = rr;
                }
            }
        }
        if bd > 1e8 {
            return none;
        }
        // (The mover's edge between the last miss and the hit.)
        for _ in 0..5 {
            let mid = (blo + bhi) / 2;
            let q = clamp([p[0] + bdv[0] * mid, p[1] + bdv[1] * mid]);
            if mover(v2(stash.load(q[0], q[1])), vg, size) {
                bhi = mid;
                bq = q;
            } else {
                blo = mid;
            }
        }
        // (HLSL's int division truncates toward zero, as Rust's.)
        let h = [p[0] + (bq[0] - p[0]) / 2, p[1] + (bq[1] - p[1]) / 2];
        if !(mover(v2(stash.load(h[0], h[1])), vg, size) || now.load(h[0], h[1])[0] < lit) {
            return none;
        }
        let d = sub(vo, vg);
        let dt = mul(d, size);
        let u = xs(dt, 1.0 / len(dt));
        let stp = 6.0 * r1 as f32 / 24.0;
        let pc = [p[0] as f32 + 0.5, p[1] as f32 + 0.5];
        let (mut moved, mut still) = (0, 0);
        // (How far the dark run reaches behind p: the leading edge's evidence point stays within it.)
        let mut back = 0.0f32;
        for side in 0..2 {
            let sg = if side == 0 { -1.0 } else { 1.0 };
            let along = |t: f32| [pc[0] + sg * u[0] * t, pc[1] + sg * u[1] * t];
            let (mut lo, mut hi) = (0.0f32, -1.0f32);
            for i in 1..=24 {
                if hi < 0.0 {
                    let t = i as f32 * stp;
                    if at(now, along(t)) >= lit {
                        hi = t;
                    } else {
                        lo = t;
                    }
                }
            }
            if hi > 0.0 {
                for _ in 0..4 {
                    let mid = 0.5 * (lo + hi);
                    if at(now, along(mid)) >= lit {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                let off = (0.5 * len(dt)).clamp(0.75, 0.25 * r1 as f32);
                let e = along(if side == 0 { hi + off } else { (lo - off).max(-back) });
                let te = stash.load(e[0].floor() as i32, e[1].floor() as i32);
                let el = sub(e, mul(vg, size));
                // (CHASE: the same ground point a frame ago, e - vg, not on the ground in N's stash: under a still
                // caster (a chase camera's own car) its light is the caster's. Then the caster's frame instead: a
                // shadow moving with its caster has at e - vo a frame ago the light it has at e now (lit past its
                // trailing edge, dark inside its leading one); a shadow still on the ground had there its other side,
                // up to |d| away. e - vo is never under the caster (e is the ground). The two lights are of other
                // ground points, so the ground's own texture tells them apart too: alike within SHADOW_MOVED.)
                let hidden = chase && !same(v2(stash.load(el[0].floor() as i32, el[1].floor() as i32)), vg, size);
                if same(v2(te), vg, size) && hidden {
                    let (n, l) = (at(now, e), at(prev, sub(e, mul(vo, size))));
                    if n.min(l) >= SHADOW_MOVED * n.max(l) {
                        moved += 1;
                    } else {
                        still += 1;
                    }
                } else if same(v2(te), vg, size) {
                    let (n, l) = (at(now, e), at(prev, el));
                    let (lighter, darker) = if side == 0 { (n, l) } else { (l, n) };
                    // (BACK: the change detector at e; none given, 24: every vote as before.)
                    let sh = mask.map_or(24, |mk| mk.load(e[0].floor() as i32, e[1].floor() as i32)[0] as u32);
                    let want = if side == 0 { 16 } else { 8 };
                    let changed = sh & want != 0;
                    if darker < SHADOW_MOVED * lighter && changed {
                        moved += 1;
                    } else if darker > SHADOW_STILL * lighter || sh & 24 == 0 {
                        still += 1;
                    }
                }
            }
            if side == 0 {
                back = lo;
            }
        }
        if moved > 0 && still == 0 { [d[0], d[1], vg[0] + 32.0, vg[1]] } else { none }
    }

    /// `follow_spread`: each shadow texel (code 2) marks the ground ahead of it (code 1), then walks back along
    /// its motion over the shadow's soft trailing end, marking it as the trail (code 3, moved as the shadow is),
    /// texels in order, in place as on the card. The card's order is any: the codes come out the same (a texel a
    /// trail reaches is 3 whichever write lands first; the trail reads only the light and the shadow's own codes).
    fn zone(raw: &Img, now: &Img, k: f32) -> Img {
        let size = [raw.w as f32, raw.h as f32];
        let m = [raw.w as i32 - 1, raw.h as i32 - 1];
        let mut out = raw.clone();
        let r1 = 8.max((SHADOW_RING * k + 0.5) as i32);
        let w = 2.max((0.25 * SHADOW_RING * k + 0.5) as i32);
        let shadow = |c: f32| c > 1.5 && c < 2.5;
        for y in 0..raw.h as i32 {
            for x in 0..raw.w as i32 {
                let c = raw.load(x, y);
                if !shadow(code(c[2])) {
                    continue;
                }
                let dt = mul([c[0], c[1]], size);
                let n = (2.0 * len(dt) + 2.0).ceil().min(64.0);
                let u = xs(dt, 1.0 / len(dt));
                let at = |t: f32| {
                    [((x as f32 + 0.5 + u[0] * t).floor() as i32).clamp(0, m[0]), ((y as f32 + 0.5 + u[1] * t).floor() as i32).clamp(0, m[1])]
                };
                let mut t = 1.0f32;
                while t <= n {
                    let q = at(t);
                    let i = q[1] as usize * raw.w + q[0] as usize;
                    if code(out.px[i][2]) < 1.5 {
                        out.px[i] = [c[0], c[1], c[2] - 16.0, c[3]];
                    }
                    t += 1.0;
                }
                // (The trail: the lit ground's light the third brightest of the 16 ring texels, as follow_field's
                // first gate; behind the texel, past the shadow's own texels, each texel darker than that by the
                // margin and lighter than the one before it (a penumbra brightens outward; a still shadow or a
                // dark patch beside it does not), up to a quarter of the ring.)
                let mut a = [0.0f32; 3];
                for j in 0..16 {
                    let r = if j < 8 { r1 } else { 3 * r1 };
                    let q = [(x + RING[j & 7][0] * r).clamp(0, m[0]), (y + RING[j & 7][1] * r).clamp(0, m[1])];
                    top3(&mut a, now.load(q[0], q[1])[0]);
                }
                let top = SHADOW_PENUMBRA * a[2];
                let mut prev = now.load(x, y)[0];
                for i in 1..=w {
                    let q = at(-(i as f32));
                    let l = now.load(q[0], q[1])[0];
                    let j = q[1] as usize * raw.w + q[0] as usize;
                    let cq = code(out.px[j][2]);
                    if shadow(cq) {
                        prev = l;
                        continue;
                    }
                    if !(l < top && l >= SHADOW_RISE * prev) {
                        break;
                    }
                    prev = l;
                    if cq < 1.5 {
                        out.px[j] = [c[0], c[1], c[2] + 16.0, c[3]];
                    }
                }
            }
        }
        out
    }

    const REVEAL_FARTHER: f32 = 0.95;
    const HOLE_MOTION: f32 = 1.0;
    const HOLE_DEPTH: f32 = 0.1;
    const DILATE_NEARER: f32 = 0.02;
    /// `MV_CHASE_MOVER`: a motion more than this many stash texels from none is a mover's (`mv_mover` against a
    /// still one).
    const CHASE_MOVER: f32 = 2.0;
    /// `MV_CHASE_STILL`: under this many stash texels a frame, still on the picture.
    const CHASE_STILL: f32 = 1.0;
    /// `MV_CHASE_MOST`: the chase walk's most texels.
    const CHASE_MOST: i32 = 64;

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
    /// The dilation keeps the chosen texel's mended motion (a texel taking a glass texel moves with the glass's car).
    pub(crate) fn mend(stash: &Img, holes: bool, dilate: bool) -> Img {
        mend_by(stash, holes, dilate, false)
    }

    /// [`mend`]; `chase` (bit 4): the dilation never takes a surface still on the picture (under a texel a frame)
    /// over a texel whose own motion is a mover's distance from it (a chase camera's subject over its streaming
    /// ground: one more texel of that ground would stand still with it).
    pub(crate) fn mend_by(stash: &Img, holes: bool, dilate: bool, chase: bool) -> Img {
        let size = [stash.w as f32, stash.h as f32];
        Img::new(stash.w, stash.h, |x, y| {
            let mut c = stash.load(x as i32, y as i32);
            let nc = c[2];
            [c[0], c[1]] = mend_xy(stash, holes, (x as i32, y as i32), c);
            if dilate {
                let mut best = c;
                let mut bq = (x as i32, y as i32);
                let mut nb = nc * (1.0 + DILATE_NEARER);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let q = ((x as i32 + i).clamp(0, stash.w as i32 - 1), (y as i32 + j).clamp(0, stash.h as i32 - 1));
                        let t = stash.load(q.0, q.1);
                        if t[2] > nb && !(chase && chase_still_over(t, c, size)) {
                            nb = t[2];
                            best = t;
                            bq = q;
                        }
                    }
                }
                if bq != (x as i32, y as i32) {
                    [best[0], best[1]] = mend_xy(stash, holes, bq, best);
                }
                c = best;
            }
            c
        })
    }

    /// `mv_chase_still_over`: t still on the picture (under `CHASE_STILL` texels a frame) and c's motion more than a
    /// mover's distance from it.
    fn chase_still_over(t: [f32; 4], c: [f32; 4], size: [f32; 2]) -> bool {
        len(mul([t[0], t[1]], size)) < CHASE_STILL && len(mul(sub([c[0], c[1]], [t[0], t[1]]), size)) > CHASE_MOVER
    }

    /// `mv_mend_xy`: the holes walk at texel (x, y), whose stash value is c (c's own motion without `holes`).
    fn mend_xy(stash: &Img, holes: bool, (x, y): (i32, i32), c: [f32; 4]) -> [f32; 2] {
        let size = [stash.w as f32, stash.h as f32];
        let nc = c[2];
        let dirs = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        let mut hit = [[0.0f32; 2]; 4];
        let mut got = [false; 4];
        for (d, (dx, dy)) in dirs.iter().enumerate() {
            let mut stop = false;
            for r in [2, 4, 8, 16, 24] {
                let q = (x + dx * r, y + dy * r);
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
        v.unwrap_or([c[0], c[1]])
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

    /// `mv_sharp`: c plus what it has over the bilinear sample at uv, within the 2 x 2 texels around uv.
    pub(crate) fn sharp(pic: &Img, uv: [f32; 2], c: f32) -> f32 {
        let b = pic.linear(uv)[0].max(0.0);
        let (x0, y0) = ((uv[0] * pic.w as f32 - 0.5).floor() as i32, (uv[1] * pic.h as f32 - 0.5).floor() as i32);
        let q = [pic.load(x0, y0)[0], pic.load(x0 + 1, y0)[0], pic.load(x0, y0 + 1)[0], pic.load(x0 + 1, y0 + 1)[0]].map(|v| v.max(0.0));
        let (lo, hi) = (q.iter().copied().fold(f32::MAX, f32::min), q.iter().copied().fold(f32::MIN, f32::max));
        (c + 1.0 * (c - b)).clamp(lo, hi)
    }

    /// `MV_SAME_SURFACE`: GDFG's same surface, nearness within 12 % of the larger.
    const SAME_SURFACE: f32 = 0.12;
    /// `mv_rim`: the texels the stash grew things by, 1 (the stash pass's 3 x 3), 2 with the mending pass's dilation.
    fn rim(parts: Parts) -> i32 {
        if parts.dilate { 2 } else { 1 }
    }

    /// `mv_nearness` for the twin's depth form (larger near, not log2: ext.y 0, ext.z 1): the stash's depth itself.
    /// Called where the shader calls it, so the twin reads line for line.
    fn nearness(z: f32) -> f32 {
        z
    }

    /// `mv_same_surface`: on nearness, as the shader.
    fn same_surface(za: f32, zb: f32) -> bool {
        let (a, b) = (nearness(za), nearness(zb));
        (a - b).abs() <= SAME_SURFACE * a.max(b) + 1e-7
    }
    /// `mv_class_w` and `mv_level_w`: the stash's fourth channel, class x 8 + level (0 to 7).
    pub(crate) fn class_w(w: f32) -> u32 {
        ((w + 0.5) / 8.0).floor() as u32
    }
    pub(crate) fn level_w(w: f32) -> f32 {
        ((w - 8.0 * ((w + 0.5) / 8.0).floor()) / 7.0).clamp(0.0, 1.0)
    }

    /// `mv_thin_at`: the stash texel at uv in a run of one surface at most 1 + 2 `rim` texels long along its row or
    /// column (a step or the side past both ends).
    pub(crate) fn thin_at(stash: &Img, uv: [f32; 2], rim: i32) -> bool {
        let most = 1 + 2 * rim;
        let m = [stash.w as i32 - 1, stash.h as i32 - 1];
        let t = [
            ((uv[0].clamp(0.0, 1.0) * stash.w as f32).floor() as i32).clamp(0, m[0]),
            ((uv[1].clamp(0.0, 1.0) * stash.h as f32).floor() as i32).clamp(0, m[1]),
        ];
        let z = stash.load(t[0], t[1])[2];
        [[1, 0], [0, 1]].iter().any(|d| {
            let mut run = 1;
            for sd in [1, -1] {
                for k in 1..=most {
                    let q = [t[0] + sd * d[0] * k, t[1] + sd * d[1] * k];
                    if q[0] < 0 || q[1] < 0 || q[0] > m[0] || q[1] > m[1] || !same_surface(stash.load(q[0], q[1])[2], z) {
                        break;
                    }
                    run += 1;
                }
            }
            run <= most
        })
    }

    /// `mv_whole_at`: the stash texels within `rim` of uv's all of its surface (same_surface): no rim the stash grew a
    /// thing by (its picture is what lies beside the thing).
    pub(crate) fn whole_at(stash: &Img, uv: [f32; 2], rim: i32) -> bool {
        let t = [(uv[0].clamp(0.0, 1.0) * stash.w as f32).floor() as i32, (uv[1].clamp(0.0, 1.0) * stash.h as f32).floor() as i32];
        let z = stash.load(t[0], t[1])[2];
        (-rim..=rim).all(|j| (-rim..=rim).all(|i| same_surface(stash.load(t[0] + i, t[1] + j)[2], z)))
    }

    /// [`ahead_back`] without N's BACK mask (the ahead pass with ext.w bit 512 unset).
    pub(crate) fn ahead_with(stash: &Img, pic: &Img, s: f32, parts: Parts, field: Option<&Img>) -> Img {
        ahead_back(stash, pic, s, parts, field, None)
    }

    /// The `ahead` pass: `pic` (one channel in .0) carried on `s` of a frame along `stash` (raw, or mended by
    /// the caller with `parts.holes`), with N's follow field when given (the shadows' step, with `parts.shadow`), and
    /// N's BACK mask when given (`back::twin::mask`, the stash's size; the ahead pass's T5 with ext.w bit 512): a
    /// STATIC point N's own, unmoved, no shadow step on it.
    pub(crate) fn ahead_back(stash: &Img, pic: &Img, s: f32, parts: Parts, field: Option<&Img>, mask: Option<&Img>) -> Img {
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
                if inside(p) && e < 1.0 + 0.05 * len(xs(mul([st[0], st[1]], rs), s)) && (!found || d > bd) {
                    found = true;
                    bd = d;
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
            // (EDGEMOTION: every start off the picture and the fallback source not going x's own way: x itself; then no
            // pick and no CHASE.)
            let mut em = false;
            if !found && parts.edge_motion {
                let el = len(mul(own_v, rs));
                let o = [GROUND_REACH / pic.w as f32, GROUND_REACH / pic.h as f32];
                let five = |q: [f32; 2]| {
                    let way = |p: [f32; 2]| {
                        let b = at_b(p);
                        ground_way([b[0], b[1]], own_v, rs)
                    };
                    way(q) && way([q[0] + o[0], q[1]]) && way([q[0] - o[0], q[1]]) && way([q[0], q[1] + o[1]]) && way([q[0], q[1] - o[1]])
                };
                // (Every start off the picture: the 11 after their 3 steps, the 9 background ones.)
                let off = |p: [f32; 2]| !inside(p);
                let out = cand.iter().all(|&v0| {
                    let mut p = sub(x, xs(v0, s));
                    let mut st = at_b(p);
                    for _ in 0..3 {
                        p = sub(x, xs([st[0], st[1]], s));
                        st = at_b(p);
                    }
                    off(p)
                }) && back.iter().all(|&b| off(sub(x, xs(b, s))));
                if out && el > CHASE_MOVER && !five(bp) {
                    em = true;
                    bp = x;
                }
            }
            if !found && !em && parts.reveal {
                let nb = nearness(at_b(bp)[2]) * REVEAL_FARTHER;
                let (mut pick, mut pd) = (bp, f32::MAX);
                for &v in cand.iter().chain(back.iter()) {
                    let q = sub(x, xs(v, s));
                    let dq = len(mul(sub(q, x), rs));
                    if inside(q) && dq < pd && nearness(at_b(q)[2]) < nb {
                        pd = dq;
                        pick = q;
                    }
                }
                bp = pick;
                // (CHASE: the farthest surface's motion of x's tile a mover's: its source x - s vb lies under the
                // occluder; stepped along vb a texel at a time, out of it, the first farther texel: the background
                // stretched over the band, never x itself unmoved (the background frozen behind a still subject).)
                let vb = back[4];
                let vt = mul(vb, rs);
                let lv = len(vt);
                if parts.chase && lv > CHASE_MOVER {
                    let q0 = sub(x, xs(vb, s));
                    let mut stp = [vt[0] / lv / rs[0], vt[1] / lv / rs[1]];
                    // (GROUND: only a texel moving the background's way, it and the 4 points GROUND_REACH pixels
                    // around it; up to x, never past it; past the most, longer steps; none by x, x itself at depth.)
                    let mut most = ((s * lv).ceil() as i32 + 2).min(CHASE_MOST);
                    if parts.ground {
                        most = ((s * lv + 1e-3).floor() as i32).min(CHASE_MOST);
                        if s * lv > CHASE_MOST as f32 {
                            stp = xs(stp, s * lv / CHASE_MOST as f32);
                        }
                    }
                    let o = [GROUND_REACH / pic.w as f32, GROUND_REACH / pic.h as f32];
                    let way = |p: [f32; 2]| {
                        let b = at_b(p);
                        ground_way([b[0], b[1]], vb, rs)
                    };
                    let mut got = false;
                    for k in 0..=most {
                        let q = [q0[0] + k as f32 * stp[0], q0[1] + k as f32 * stp[1]];
                        if !inside(q) {
                            break;
                        }
                        let ok = nearness(at_b(q)[2]) < nb
                            && (!parts.ground
                                || (way(q) && way([q[0] + o[0], q[1]]) && way([q[0] - o[0], q[1]]) && way([q[0], q[1] + o[1]]) && way([q[0], q[1] - o[1]])));
                        if ok {
                            bp = q;
                            got = true;
                            break;
                        }
                    }
                    if parts.ground && !got && at_b(x)[2] < nb {
                        bp = x;
                    }
                }
            }
            // (The gap-ahead hold: x's own surface still at x - s v(x), bp a farther one: that point instead.)
            if parts.class || parts.react || parts.thin {
                let q = sub(x, xs(own_v, s));
                let (o, b) = (at_b(q), at_b(bp));
                if inside(q) && same_surface(o[2], own[2]) && nearness(b[2]) < nearness(own[2]) && !same_surface(b[2], own[2]) && whole_at(stash, x, rim(parts)) {
                    let keep = (parts.class && class_w(own[3]) != 0 && class_w(o[3]) == class_w(own[3]))
                        || (parts.react && level_w(own[3]) >= 0.5)
                        || (parts.thin && thin_at(stash, x, rim(parts)));
                    if keep {
                        bp = q;
                    }
                }
            }
            // (BACK's STATIC: N's own point, unmoved; not where the follow field moves x, `mv_follow_q` at x.)
            let moves = |p: [f32; 2]| {
                field.filter(|_| parts.shadow).is_some_and(|f| {
                    let fa = |uv: [f32; 2]| f.point(sat(uv));
                    let fp = fa(p);
                    let cp = code(fp[2]);
                    let q = sub(p, xs([fp[0], fp[1]], s));
                    !(cp < 0.5 || !inside(q)) && (cp > 1.5 || code(fa(q)[2]) > 1.5)
                })
            };
            let held = mask.is_some_and(|mk| mk.point(x)[0] as u32 & 1 != 0) && !moves(x);
            if held {
                bp = x;
            }
            if let Some(f) = field.filter(|_| parts.shadow && !held) {
                let fa = |uv: [f32; 2]| f.point(sat(uv));
                let fp = fa(bp);
                let cp = code(fp[2]);
                let q = sub(bp, xs([fp[0], fp[1]], s));
                let ground = [fp[2] - 16.0 * cp, fp[3]];
                let ok = !(cp < 0.5 || !inside(q)) && (cp > 1.5 || code(fa(q)[2]) > 1.5);
                if ok && same([at_b(q)[0], at_b(q)[1]], ground, rs) && same([at_b(bp)[0], at_b(bp)[1]], ground, rs) {
                    bp = q;
                }
            }
            let mut c = cubic(pic, bp);
            if parts.sharp {
                c = sharp(pic, bp, c);
            }
            if parts.point && thin_at(stash, bp, rim(parts)) {
                c = pic.point(bp)[0].max(0.0);
            }
            if parts.react {
                let k = ((level_w(own[3]) * 7.0 - 1.0) / 6.0).clamp(0.0, 1.0);
                c += (pic.load(px as i32, py as i32)[0].max(0.0) - c) * k;
            }
            [c, c, c, 1.0]
        })
    }

    /// The slide: mended first with `parts.holes` or `parts.dilate`.
    pub(crate) fn slide(stash: &Img, pic: &Img, s: f32, parts: Parts) -> Img {
        slide_with(stash, pic, s, parts, None)
    }

    /// [`slide`] with N's follow field (the shadows' step, with `parts.shadow`).
    pub(crate) fn slide_with(stash: &Img, pic: &Img, s: f32, parts: Parts, field: Option<&Img>) -> Img {
        slide_back(stash, pic, s, parts, field, None)
    }

    /// [`slide_with`] with N's BACK mask.
    pub(crate) fn slide_back(stash: &Img, pic: &Img, s: f32, parts: Parts, field: Option<&Img>, mask: Option<&Img>) -> Img {
        if parts.holes || parts.dilate {
            ahead_back(&mend_by(stash, parts.holes, parts.dilate, parts.chase), pic, s, parts, field, mask)
        } else {
            ahead_back(stash, pic, s, parts, field, mask)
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
        /// The stash's fourth channel on the car (class x 8 + level; 1.0: no class, as GDFG's stash without the
        /// stencil plane).
        car_w: f32,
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
                car_w: 1.0,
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
                    Part::Glass => [self.bg[0], self.bg[1], 0.5, self.car_w],
                    _ => [self.car[0], self.car[1], 0.5, self.car_w],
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

    /// Glass 4 % nearer than its car (drawn after the motion pass, the camera's motion only): the dilation's
    /// body texels beside it take the glass (nearer by more than 2 %), and with it the glass's mended motion, the
    /// car's, not the camera's (the 2026-12-30 flight's glass and dash blocks on moving cars).
    #[test]
    fn glass_nearer_than_its_car_moves_with_it() {
        let scene = Scene::flight_like();
        let (car, bg) = (scene.car, scene.bg);
        let near = 0.5 * 1.04;
        let stash = scene.stash();
        let glass = Img::new(stash.w, stash.h, |x, y| {
            let mut s = stash.load(x as i32, y as i32);
            if s[2] == 0.5 && s[0] == bg[0] && s[1] == bg[1] {
                s[2] = near;
            }
            s
        });
        let size = [glass.w as f32, glass.h as f32];
        let off = |v: [f32; 4]| (((v[0] - car[0]) * size[0]).powi(2) + ((v[1] - car[1]) * size[1]).powi(2)).sqrt();
        let m = twin::mend(&glass, true, true);
        let (mut car_texels, mut beside, mut wrong) = (0, 0, Vec::new());
        for y in 0..glass.h {
            for x in 0..glass.w {
                let s = glass.load(x as i32, y as i32);
                if s[2] < 0.5 {
                    continue;
                }
                car_texels += 1;
                // (An interior body texel beside the glass: the dilation takes the glass there.)
                let by_glass = s[2] == 0.5 && (-1..=1).any(|j| (-1..=1).any(|i| glass.load(x as i32 + i, y as i32 + j)[2] == near));
                if by_glass {
                    beside += 1;
                }
                if off(m.load(x as i32, y as i32)) > 1.0 {
                    wrong.push((x, y, by_glass));
                }
            }
        }
        assert!(beside > 20, "body texels beside the glass {beside}");
        assert!(wrong.is_empty(), "{} of {car_texels} car texels ({beside} beside the glass) kept the camera's motion: {:?}", wrong.len(), &wrong[..wrong.len().min(8)]);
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

    /// A made scene like the 2026-12-30 flight's pickup: a box (bright, nearness 0.5) moving up `car` a frame over
    /// a road (textured, nearness 0.2, a plane) that the camera moves down `bg`, its shadow on the road right below
    /// it (`shadow_len` pixels, 0.3 of the road's light) moving with it. The stash has the road's motion at the
    /// shadow (as the title's: a shadow is lighting, not a surface). Extras, all still on the road: `tree`, a long
    /// shadow strip 4 pixels right of the box's path (the box drives along its edge); `parked`, a parked car (its
    /// own box, still, nearness 0.5) with its shadow, left of the box; `patch`, a dark patch of road far left;
    /// `line`, a bright lane line 12 pixels right of the box.
    #[derive(Clone)]
    struct ShadowScene {
        out: [usize; 2],
        render: [usize; 2],
        bg: [f32; 2],
        car: [f32; 2],
        /// The box at time 0 (pixels): x, y, width, height.
        bx: [f32; 4],
        shadow_len: f32,
        /// The shadow's light, a share of the road's (0.3).
        core: f32,
        /// A lighter band (0.6 of the road) this many pixels tall right under the box (the gap under a bumper; 0
        /// none).
        band: f32,
        /// The shadow's trailing end fades from `core` to the road's light over this many pixels (0 none).
        ramp: f32,
        /// The box's bottom this many pixels tall carries `spin` times its own motion over the road in the stash
        /// (its wheels: a turning tyre's motion, not the body's; 0 none), its picture the box's.
        wheels: f32,
        spin: f32,
        tree: bool,
        parked: bool,
        patch: bool,
        line: bool,
        /// The box's light (0.85; a dark car 0.1).
        body: f32,
    }

    impl ShadowScene {
        fn new() -> ShadowScene {
            let out = [240, 136];
            ShadowScene {
                out,
                render: [160, 91],
                bg: [0.0, 2.0 / out[1] as f32],
                car: [0.0, -8.0 / out[1] as f32],
                bx: [96.0, 40.0, 60.0, 30.0],
                shadow_len: 36.0,
                core: 0.3,
                band: 0.0,
                ramp: 0.0,
                wheels: 0.0,
                spin: 1.0,
                tree: false,
                parked: false,
                patch: false,
                line: false,
                body: 0.85,
            }
        }

        /// A large near caster (a chase camera's own car): 200 x 100 pixels, its shadow 140 long, on a bigger
        /// picture.
        fn large() -> ShadowScene {
            let out = [480, 272];
            ShadowScene {
                out,
                render: [320, 181],
                bg: [0.0, 2.0 / out[1] as f32],
                car: [0.0, -8.0 / out[1] as f32],
                bx: [140.0, 20.0, 200.0, 100.0],
                shadow_len: 140.0,
                ..ShadowScene::new()
            }
        }

        /// [`ShadowScene::large`] as the 2026-12-30 flight's van: 24 pixels a frame (16 render texels), its
        /// shadow 0.45 of the road's light, a band 0.6 of it 12 pixels tall under the box, and a soft 24-pixel
        /// trailing end.
        fn van() -> ShadowScene {
            let large = ShadowScene::large();
            ShadowScene { car: [0.0, -24.0 / large.out[1] as f32], core: 0.45, band: 12.0, ramp: 24.0, ..large }
        }

        /// [`ShadowScene::large`] under a chase camera (the player's own car): the box still on the picture, the road
        /// streaming down `speed` pixels a frame under it, its shadow `len` long (still on the picture with it), the
        /// box `body` light.
        fn chase(len: f32, body: f32, speed: f32) -> ShadowScene {
            let large = ShadowScene::large();
            ShadowScene { bg: [0.0, speed / large.out[1] as f32], car: [0.0, 0.0], shadow_len: len, body, ..large }
        }

        fn px(&self) -> [f32; 2] {
            [self.out[0] as f32, self.out[1] as f32]
        }

        /// The box's and its shadow's rectangles at time t, in pixels: (x0, x1, y0, y1).
        fn rects(&self, t: f32) -> ([f32; 4], [f32; 4]) {
            let p = self.px();
            let x0 = self.bx[0] + t * self.car[0] * p[0];
            let y0 = self.bx[1] + t * self.car[1] * p[1];
            let b = [x0, x0 + self.bx[2], y0, y0 + self.bx[3]];
            (b, [b[0], b[1], b[3], b[3] + self.shadow_len])
        }

        /// The still things' rectangles on the road (road pixels at time 0): the tree's shadow, the parked car and
        /// its shadow.
        fn still(&self) -> ([f32; 4], [f32; 4], [f32; 4]) {
            let (b, _) = self.rects(0.0);
            let tree = [b[1] + 4.0, b[1] + 40.0, 12.0, 124.0];
            let parked = [40.0, 76.0, 30.0, 50.0];
            (tree, parked, [parked[0], parked[1], parked[3], parked[3] + 24.0])
        }

        fn colour(&self, px: [f32; 2], t: f32) -> f32 {
            let (b, sh) = self.rects(t);
            let inr = |r: [f32; 4], q: [f32; 2]| q[0] >= r[0] && q[0] < r[1] && q[1] >= r[2] && q[1] < r[3];
            if inr(b, px) {
                return self.body;
            }
            // (The road's own point: where it was at time 0.)
            let g = [px[0] - t * self.bg[0] * self.px()[0], px[1] - t * self.bg[1] * self.px()[1]];
            let (tree, parked, parked_shadow) = self.still();
            if self.parked && inr(parked, g) {
                return 0.7;
            }
            let mut c = 0.55 + 0.08 * (g[0] * 0.7).sin() * (g[1] * 0.45).cos();
            if self.line && (self.bx[0] + self.bx[2] + 12.0..self.bx[0] + self.bx[2] + 15.0).contains(&g[0]) {
                c = 0.95;
            }
            if self.patch && (10.0..30.0).contains(&g[0]) && (70.0..100.0).contains(&g[1]) {
                c = 0.12;
            }
            if inr(sh, px) {
                let y = px[1] - sh[2];
                let fade = self.shadow_len - self.ramp;
                let s = if y < self.band {
                    0.6
                } else if y >= fade {
                    self.core + (1.0 - self.core) * (y - fade) / self.ramp
                } else {
                    self.core
                };
                return c * s;
            }
            let shade = (self.tree && inr(tree, g)) || (self.parked && inr(parked_shadow, g));
            if shade { c * 0.3 } else { c }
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
            let (_, parked, _) = self.still();
            let raw = Img::new(w, h, |x, y| {
                let px = [(x as f32 + 0.75) / w as f32 * self.px()[0], (y as f32 + 0.25) / h as f32 * self.px()[1]];
                let inr = |r: [f32; 4]| px[0] >= r[0] && px[0] < r[1] && px[1] >= r[2] && px[1] < r[3];
                if inr(b) && self.wheels > 0.0 && px[1] >= b[3] - self.wheels {
                    let v = [self.bg[0] + self.spin * (self.car[0] - self.bg[0]), self.bg[1] + self.spin * (self.car[1] - self.bg[1])];
                    [v[0], v[1], 0.5, 1.0]
                } else if inr(b) {
                    [self.car[0], self.car[1], 0.5, 1.0]
                } else if self.parked && inr(parked) {
                    [self.bg[0], self.bg[1], 0.5, 1.0]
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

        /// The slide at a: every edge part, with or without the shadows' step (N's follow field from N and N-1,
        /// scale 1 as at a 1440p render).
        fn slide(&self, a: f32, follow: bool) -> (Img, Img) {
            let (stash, pic) = (self.stash(), self.picture(0.0));
            let field = twin::follow_field(&stash, &pic, Some(&self.picture(-1.0)), 1.0);
            let parts = Parts { shadow: follow, ..twin::ALL };
            (twin::slide_with(&stash, &pic, a, parts, Some(&field)), field)
        }

        /// Wrong pixels (off by more than 0.12) inside `r` (pixels) of `got` against the truth at time a.
        fn wrong_in(&self, got: &Img, a: f32, r: [f32; 4]) -> usize {
            let truth = self.picture(a);
            let [w, h] = self.out;
            let mut n = 0;
            for y in (r[2].max(0.0) as usize)..(r[3].min(h as f32) as usize) {
                for x in (r[0].max(0.0) as usize)..(r[1].min(w as f32) as usize) {
                    if (got.px[y * w + x][0] - truth.px[y * w + x][0]).abs() > 0.12 {
                        n += 1;
                    }
                }
            }
            n
        }

        /// Field texels marked a moving shadow inside `r` (pixels).
        fn marked(&self, field: &Img, r: [f32; 4]) -> usize {
            let s = [self.render[0] as f32 / self.px()[0], self.render[1] as f32 / self.px()[1]];
            let mut n = 0;
            for y in (r[2] * s[1]).ceil() as i32..(r[3] * s[1]) as i32 {
                for x in (r[0] * s[0]).ceil() as i32..(r[1] * s[0]) as i32 {
                    n += usize::from(twin::code(field.load(x, y)[2]) > 1.5);
                }
            }
            n
        }

        /// Around the shadow at 0 and at a, 4 pixels more.
        fn around(&self, a: f32) -> [f32; 4] {
            let (_, s0) = self.rects(0.0);
            let (_, sa) = self.rects(a);
            [s0[0].min(sa[0]) - 4.0, s0[1].max(sa[1]) + 4.0, s0[2].min(sa[2]) - 4.0, s0[3].max(sa[3]) + 4.0]
        }
    }

    /// The shadows follow their caster (the flight's "shadows at a lower fps"): without the step the slide keeps
    /// the shadow on the road where N had it (wrong pixels at its ends, growing with a, past 1 too: a late
    /// slide); with it the shadow moves with the box.
    #[test]
    fn the_shadow_moves_with_its_caster() {
        let scene = ShadowScene::new();
        for a in [0.25f32, 0.5, 0.75, 1.5] {
            let (before, _) = scene.slide(a, false);
            let (after, field) = scene.slide(a, true);
            let (b, a_) = (scene.wrong_in(&before, a, scene.around(a)), scene.wrong_in(&after, a, scene.around(a)));
            eprintln!("a {a}: wrong pixels around the shadow before {b}, after {a_}");
            assert!(b >= 60, "a {a}: the shadow is wrong without the step ({b})");
            assert!(a_ * 4 <= b, "a {a}: after {a_} against before {b}");
            let (_, sh) = scene.rects(0.0);
            assert!(scene.marked(&field, [sh[0] + 4.0, sh[1] - 4.0, sh[2] + 4.0, sh[3] - 4.0]) > 100, "the shadow is marked");
        }
        // (Without the last frame there is no evidence: nothing is marked, the slide is as without the step.)
        let (stash, pic) = (scene.stash(), scene.picture(0.0));
        let field = twin::follow_field(&stash, &pic, None, 1.0);
        assert!(field.px.iter().all(|t| twin::code(t[2]) == 0.0));
    }

    /// A large near caster (a chase camera's own car) with a long shadow: it moves as a whole, not only its rim.
    #[test]
    fn a_large_near_shadow_moves_whole() {
        let scene = ShadowScene::large();
        let a = 0.75;
        let (before, _) = scene.slide(a, false);
        let (after, field) = scene.slide(a, true);
        let (b, a_) = (scene.wrong_in(&before, a, scene.around(a)), scene.wrong_in(&after, a, scene.around(a)));
        eprintln!("large: wrong pixels around the shadow before {b}, after {a_}");
        assert!(a_ * 3 <= b, "after {a_} against before {b}");
        // (Its middle, far from every edge, is marked too: the whole shadow moves.)
        let (_, sh) = scene.rects(0.0);
        let mid = [sh[0] + 60.0, sh[1] - 60.0, sh[2] + 50.0, sh[3] - 50.0];
        let r = scene.render[0] as f32 / scene.px()[0];
        let area = ((mid[1] - mid[0]) * r * (mid[3] - mid[2]) * r) as usize;
        let m = scene.marked(&field, mid);
        assert!(m * 10 >= area * 9, "the middle is marked: {m} of about {area}");
    }

    /// The flight's van (2026-12-30): its long shadow's far half and tip are marked and move with it. Without the
    /// edge search, the mover search's first hit lay deep inside the box (radius 64 or 128), so the half-way
    /// texel landed in the light band under the bumper and whole strips were left on the road (down to 16 % marked);
    /// with the trailing evidence point only 2 texels past the soft end, the last frame there was neither darker
    /// nor as light. Left as it is (the veto and penumbra change, deferred): the soft end itself, lighter than
    /// half the road (never marked), and single texels where the road's texture lifts the half-way texel or the
    /// shadow over that line.
    #[test]
    fn the_van_shadow_tip_moves_whole() {
        let scene = ShadowScene::van();
        let a = 0.75;
        let (before, _) = scene.slide(a, false);
        let (after, field) = scene.slide(a, true);
        let (_, sh) = scene.rects(0.0);
        let s = [scene.render[0] as f32 / scene.px()[0], scene.render[1] as f32 / scene.px()[1]];
        let span = |a: f32, b: f32, s: f32| ((b * s) as i32 - (a * s).ceil() as i32).max(0) as usize;
        let texels = |r: [f32; 4]| span(r[0], r[1], s[0]) * span(r[2], r[3], s[1]);
        // (The core of the far half, 8 pixels in from the sides, up to the soft end, in 4-row strips.)
        let (x0, x1) = (sh[0] + 8.0, sh[1] - 8.0);
        let fade = sh[3] - scene.ramp;
        let mut y = sh[2] + 0.5 * scene.shadow_len;
        let (mut far_m, mut far_n, mut short) = (0, 0, Vec::new());
        while y + 4.0 <= fade {
            let r = [x0, x1, y, y + 4.0];
            let (m, n) = (scene.marked(&field, r), texels(r));
            if m * 100 < n * 60 {
                short.push((y, m, n));
            }
            (far_m, far_n) = (far_m + m, far_n + n);
            y += 4.0;
        }
        // (The tip: the core's last 30 pixels before the soft end.)
        let tip = [x0, x1, fade - 30.0, fade];
        let (tm, tn) = (scene.marked(&field, tip), texels(tip));
        let (wb, wa) = (scene.wrong_in(&before, a, scene.around(a)), scene.wrong_in(&after, a, scene.around(a)));
        eprintln!("van: far half marked {far_m} of {far_n}, tip {tm} of {tn}; wrong pixels before {wb} after {wa}");
        assert!(short.is_empty(), "far-half strips under 60 % marked (first row, marked, texels): {short:?}");
        assert!(far_m * 10 >= far_n * 9, "the far half is marked: {far_m} of {far_n}");
        assert!(tm * 10 >= tn * 9, "the tip is marked: {tm} of {tn}");
        assert!(wa * 10 <= wb * 6, "the shadow moves: after {wa} against before {wb}");
    }

    /// A car's shadow with a soft trailing end (6 render texels, from the core to the road's light) moving 5
    /// texels a frame over its ground (the 2026-12-30 flip books' lagging penumbra): the soft end is lighter than
    /// half the road, so `follow_field` never marks it; without the trail walk (`follow_spread`) it held where N
    /// had it and then jumped. With it the soft end is marked (as the trail, code 3) and moves with the shadow.
    #[test]
    fn a_shadows_soft_end_moves_with_it() {
        let scene = ShadowScene { car: [0.0, -5.5 / 136.0], ramp: 9.0, ..ShadowScene::new() };
        let (_, sh0) = scene.rects(0.0);
        let fade = sh0[3] - scene.ramp;
        // (The soft end's lighter half at time 0, 4 pixels in from the sides: none of it below half the road.)
        let soft = [sh0[0] + 4.0, sh0[1] - 4.0, fade + 0.5 * scene.ramp, sh0[3]];
        let s = [scene.render[0] as f32 / scene.px()[0], scene.render[1] as f32 / scene.px()[1]];
        let span = |a: f32, b: f32, s: f32| ((b * s) as i32 - (a * s).ceil() as i32).max(0) as usize;
        let texels = span(soft[0], soft[1], s[0]) * span(soft[2], soft[3], s[1]);
        for a in [0.5f32, 0.75] {
            let (_, sha) = scene.rects(a);
            let (after, field) = scene.slide(a, true);
            let (before, _) = scene.slide(a, false);
            let m = scene.marked(&field, soft);
            // (Around the soft end at 0 and at a, 2 pixels more along the motion.)
            let band = [sh0[0] + 4.0, sh0[1] - 4.0, sha[3] - scene.ramp - 2.0, sh0[3] + 2.0];
            let (wb, wa) = (scene.wrong_in(&before, a, band), scene.wrong_in(&after, a, band));
            eprintln!("soft end a {a}: marked {m} of {texels}; wrong pixels without the step {wb}, with it {wa}");
            assert!(m * 10 >= texels * 8, "a {a}: the soft end is marked: {m} of {texels}");
            assert!(wa * 4 <= wb, "a {a}: the soft end moves: with the step {wa} against without {wb}");
        }
    }

    /// The 2026-12-30 flight's oncoming van (book 102539, 00535-00537 and every third real frame after): its short
    /// shadow ahead of it, moving with it 3 pixels a frame over a road the camera moves 2, and its bottom (the
    /// wheels) carrying 8 times that motion over the road in the stash (the flight's dark rectangles stood 20-30
    /// pixels a frame ahead against the shadow's 3-4, measured in the book). The mover search's nearest hit from
    /// the shadow's back rows is that bottom, so their d is 8 times the shadow's step. Those rows lay nearer the
    /// leading edge than the evidence point's offset (half of d), which was clamped onto the texel itself: lit in
    /// the last frame, it voted moved, and the slide laid dark copies of them far ahead on the lit road. Now the
    /// point stays half of d behind the edge, within the dark run: dark in the last frame too, so those rows are
    /// not marked, and the slide adds no dark pixel ahead of the shadow (those left are the gap frame's own, the
    /// same with the step off). With the bottom's honest motion the shadow is still marked and moves.
    #[test]
    fn an_oncoming_vans_shadow_leaves_no_blocks_ahead() {
        let px = 136.0f32;
        let van = ShadowScene { bg: [0.0, 2.0 / px], car: [0.0, 5.0 / px], shadow_len: 9.0, wheels: 3.0, spin: 8.0, ..ShadowScene::new() };
        // (Darkened pixels on the lit road ahead of the shadow's true place at a.)
        let blocks = |scene: &ShadowScene, got: &Img, a: f32| {
            let (_, sh) = scene.rects(a);
            let truth = scene.picture(a);
            let w = scene.out[0];
            let mut n = 0;
            for y in (sh[3] + 2.0) as usize..(sh[3] + 40.0) as usize {
                for x in (sh[0] - 4.0) as usize..(sh[1] + 4.0) as usize {
                    n += usize::from(truth.px[y * w + x][0] - got.px[y * w + x][0] > 0.12);
                }
            }
            n
        };
        // (Marked with more than twice the shadow's own step over the road.)
        let step = 3.0 / px;
        let (stash, pic) = (van.stash(), van.picture(0.0));
        let field = twin::follow_field(&stash, &pic, Some(&van.picture(-1.0)), 1.0);
        let wrong_d = field.px.iter().filter(|t| twin::code(t[2]) > 1.5 && t[1].abs() > 2.0 * step).count();
        let mut added = Vec::new();
        for a in [0.25f32, 0.5, 0.75] {
            let (on, _) = van.slide(a, true);
            let (off, _) = van.slide(a, false);
            added.push((a, blocks(&van, &on, a), blocks(&van, &off, a)));
        }
        eprintln!("van: texels marked with the wheels' d {wrong_d}; dark pixels ahead (a, step on, off) {added:?}");
        assert_eq!(wrong_d, 0, "the shadow is marked with the wheels' motion");
        assert!(added.iter().all(|&(_, on, off)| on <= off), "the step laid dark copies ahead of the shadow: {added:?}");
        let honest = ShadowScene { spin: 1.0, ..van.clone() };
        let (_, sh) = honest.rects(0.0);
        for a in [0.5f32, 0.75] {
            let (before, _) = honest.slide(a, false);
            let (after, field) = honest.slide(a, true);
            let (b, a_) = (honest.wrong_in(&before, a, honest.around(a)), honest.wrong_in(&after, a, honest.around(a)));
            let m = honest.marked(&field, sh);
            eprintln!("honest a {a}: wrong before {b} after {a_}, ahead {}, marked {m}", blocks(&honest, &after, a));
            assert!(m >= 100, "the honest shadow is marked ({m})");
            assert!(a_ * 2 <= b, "the honest shadow moves: after {a_} against before {b}");
            assert_eq!(blocks(&honest, &after, a), 0);
        }
    }

    /// Still shadows stay: a tree's shadow the box drives along, a parked car's shadow beside its path, a dark
    /// patch of road and a lane line; none is marked and none has more wrong pixels with the step. The moving
    /// box's own shadow still moves.
    #[test]
    fn still_shadows_and_road_marks_stay_with_the_road() {
        let scene = ShadowScene { tree: true, parked: true, patch: true, line: true, ..ShadowScene::new() };
        let a = 0.75;
        let (before, _) = scene.slide(a, false);
        let (after, field) = scene.slide(a, true);
        let (tree, parked, parked_shadow) = scene.still();
        let lane = [scene.bx[0] + scene.bx[2] + 8.0, scene.bx[0] + scene.bx[2] + 20.0, 0.0, 136.0];
        let patch = [6.0, 34.0, 66.0, 104.0];
        for (name, r) in [("tree", tree), ("parked", parked), ("parked shadow", parked_shadow), ("patch", patch), ("line", lane)] {
            let (wb, wa) = (scene.wrong_in(&before, a, r), scene.wrong_in(&after, a, r));
            eprintln!("{name}: before {wb}, after {wa}, marked {}", scene.marked(&field, r));
            assert!(wa <= wb, "{name}: after {wa} against before {wb}");
        }
        assert_eq!(scene.marked(&field, tree), 0, "the tree's shadow is not marked");
        assert_eq!(scene.marked(&field, parked_shadow), 0, "the parked car's shadow is not marked");
        assert_eq!(scene.marked(&field, patch), 0, "the patch is not marked");
        let (b, a_) = (scene.wrong_in(&before, a, scene.around(a)), scene.wrong_in(&after, a, scene.around(a)));
        eprintln!("own shadow beside them: before {b}, after {a_}");
        assert!(a_ * 2 <= b, "the box's own shadow still moves: after {a_} against before {b}");
    }

    /// The follow field's cheap gates and early stops (`follow_field_by`; the card's order) change nothing: on
    /// every shadow scene, still or with the road and the box panning 3 pixels a frame, at two scales, the field is
    /// the one without them bit for bit (the shadows still marked), as is the field without a last frame.
    #[test]
    fn the_follow_gates_keep_the_field_bit_for_bit() {
        let scenes = [
            ShadowScene::new(),
            ShadowScene::large(),
            ShadowScene::van(),
            ShadowScene { tree: true, parked: true, patch: true, line: true, ..ShadowScene::new() },
            // (A bigger picture: most of the road beyond the mover search's reach, where the bounds stop it.)
            ShadowScene { out: [960, 544], render: [640, 362], ..ShadowScene::new() },
        ];
        let bits = |f: &Img| f.px.iter().flat_map(|t| t.map(f32::to_bits)).collect::<Vec<u32>>();
        for (i, base) in scenes.iter().enumerate() {
            for pan in [0.0f32, 3.0] {
                let px = base.out[0] as f32;
                let scene = ShadowScene { bg: [pan / px, base.bg[1]], car: [base.car[0] + pan / px, base.car[1]], ..base.clone() };
                let (stash, pic, last) = (scene.stash(), scene.picture(0.0), scene.picture(-1.0));
                for k in [1.0f32, 0.75] {
                    let gated = twin::follow_field_by(&stash, &pic, Some(&last), k, true);
                    let plain = twin::follow_field_by(&stash, &pic, Some(&last), k, false);
                    let marked = gated.px.iter().filter(|t| twin::code(t[2]) > 1.5).count();
                    eprintln!("scene {i} pan {pan} scale {k}: {marked} marked");
                    assert!(bits(&gated) == bits(&plain), "scene {i} pan {pan} scale {k}: the gates changed the field");
                    if pan == 0.0 && k == 1.0 {
                        assert!(marked > 100, "scene {i}: the shadow is marked ({marked})");
                    }
                }
                let none = twin::follow_field_by(&stash, &pic, None, 1.0, true);
                assert!(bits(&none) == bits(&twin::follow_field_by(&stash, &pic, None, 1.0, false)));
            }
        }
    }

    // ---- CHASE (the user's 2026-12-30 drive: (words left out) and (words left out)
    // when the camera follows them, never with the view still): the subject still on the picture, the
    // ground streaming past it.

    /// A chase camera's made scene: the subject (nearness 0.5, a bright body) still on the picture inside `body`
    /// (pixels, x0 x1 y0 y1), the ground (0.2, textured) streaming past it with `flow` (pixels a frame at picture
    /// point p, from the last frame to this one). The picture 4 x 4 samples a pixel, the stash at the render texel's
    /// centre, the nearest of 3 x 3 (the stash pass).
    struct Chase {
        out: [usize; 2],
        render: [usize; 2],
        body: [f32; 4],
        /// A disc instead of the box: centre and radius (pixels).
        disc: Option<([f32; 2], f32)>,
        /// The ground's motion: translation (pixels a frame) and a turn (radians a frame) about `body`'s centre.
        flow: [f32; 2],
        turn: f32,
    }

    impl Chase {
        fn road() -> Chase {
            Chase { out: [128, 24], render: [64, 12], body: [40.0, 56.0, -1.0, 99.0], disc: None, flow: [8.0, 0.0], turn: 0.0 }
        }
        fn orbit() -> Chase {
            Chase { out: [160, 160], render: [80, 80], body: [0.0; 4], disc: Some(([80.0, 80.0], 14.0)), flow: [8.0, 0.0], turn: 0.12 }
        }
        fn subject(&self, p: [f32; 2]) -> bool {
            match self.disc {
                Some((c, r)) => (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) < r * r,
                None => p[0] >= self.body[0] && p[0] < self.body[1] && p[1] >= self.body[2] && p[1] < self.body[3],
            }
        }
        fn centre(&self) -> [f32; 2] {
            self.disc.map_or([0.5 * (self.body[0] + self.body[1]), 0.5 * (self.body[2] + self.body[3])], |d| d.0)
        }
        /// The ground's motion at p, pixels a frame.
        fn motion(&self, p: [f32; 2]) -> [f32; 2] {
            let c = self.centre();
            let (sn, cs) = self.turn.sin_cos();
            let d = [p[0] - c[0], p[1] - c[1]];
            [cs * d[0] - sn * d[1] - d[0] + self.flow[0], sn * d[0] + cs * d[1] - d[1] + self.flow[1]]
        }
        /// The ground point (where it is at time 0) seen at p at time t: g + t v(g) = p.
        fn ground_at(&self, p: [f32; 2], t: f32) -> [f32; 2] {
            let mut g = p;
            for _ in 0..12 {
                let v = self.motion(g);
                g = [p[0] - t * v[0], p[1] - t * v[1]];
            }
            g
        }
        fn ground(&self, g: [f32; 2]) -> f32 {
            0.45 + 0.15 * (g[0] * 0.9).sin() * (g[1] * 0.31 + 0.4).cos() + 0.1 * (g[0] * 0.37 + g[1] * 0.53 + 1.0).sin()
        }
        fn colour(&self, p: [f32; 2], t: f32) -> f32 {
            if self.subject(p) { 0.95 } else { self.ground(self.ground_at(p, t)) }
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
            let k = [self.out[0] as f32 / w as f32, self.out[1] as f32 / h as f32];
            let raw = Img::new(w, h, |x, y| {
                let p = [(x as f32 + 0.5) * k[0], (y as f32 + 0.5) * k[1]];
                if self.subject(p) {
                    [0.0, 0.0, 0.5, 1.0]
                } else {
                    let v = self.motion(p);
                    [v[0] / self.out[0] as f32, v[1] / self.out[1] as f32, 0.2, 1.0]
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
        /// Of the ground's pixels at s within `near` pixels of the subject (`near` .. `far`): (frozen: N's own
        /// pixel kept where the truth moved off it; wrong: off the truth by more than 0.06 where N showed that
        /// ground point; counted wrong of).
        fn measure(&self, got: &Img, s: f32, near: f32, far: f32) -> (usize, usize, usize) {
            let (n, truth) = (self.picture(0.0), self.picture(s));
            let w = self.out[0];
            let (mut frozen, mut wrong, mut seen) = (0, 0, 0);
            for y in 0..self.out[1] {
                for x in 0..w {
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    let d = self.gap(p);
                    if self.subject(p) || !(near..far).contains(&d) {
                        continue;
                    }
                    let (g, t, o) = (got.px[y * w + x][0], truth.px[y * w + x][0], n.px[y * w + x][0]);
                    if (g - o).abs() < 0.02 && (t - o).abs() > 0.06 {
                        frozen += 1;
                    }
                    // (Seen: the truth's ground point at time 0 clear of the subject by 2 pixels.)
                    let g0 = self.ground_at(p, s);
                    if self.gap(g0) >= 2.0 && !self.subject(g0) {
                        seen += 1;
                        if (g - t).abs() > 0.06 {
                            wrong += 1;
                        }
                    }
                }
            }
            (frozen, wrong, seen)
        }
        /// How far p is outside the subject (pixels; 0 inside).
        fn gap(&self, p: [f32; 2]) -> f32 {
            match self.disc {
                Some((c, r)) => (((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt() - r).max(0.0),
                None => (self.body[0] - p[0]).max(p[0] - self.body[1]).max(self.body[2] - p[1]).max(p[1] - self.body[3]).max(0.0),
            }
        }
    }

    /// T1, the gap path: the player's car still on the picture, the road streaming right 8 pixels a frame. Behind
    /// its rear (the right side) the road comes out from under it; the reveal took x itself, unmoved (the road
    /// frozen in a band s x 8 pixels wide behind the rear), and the 3 x 3 rings (the stash's and the mending
    /// pass's dilation) carried the car's motion, none, onto the road beside it. With CHASE the band is the road
    /// stretched out of the car, and the mending pass's ring of road moves with the road.
    #[test]
    fn a_chased_cars_rear_leaves_no_frozen_road() {
        let scene = Chase::road();
        let (stash, pic) = (scene.stash(), scene.picture(0.0));
        for s in [0.25f32, 0.5, 0.75] {
            let before = twin::slide(&stash, &pic, s, Parts { chase: false, ..twin::ALL });
            let after = twin::slide(&stash, &pic, s, twin::ALL);
            let (rb, ra) = (scene.measure(&before, s, 0.0, 12.0), scene.measure(&after, s, 0.0, 12.0));
            let (fb, fa) = (scene.measure(&before, s, 12.0, 60.0), scene.measure(&after, s, 12.0, 60.0));
            eprintln!("chased car s {s}: near (frozen, wrong seen, seen) before {rb:?} after {ra:?}; farther before {fb:?} after {fa:?}");
            assert!(ra.0 * 3 <= rb.0 * 2, "s {s}: the road frozen beside the car: after {ra:?} against before {rb:?}");
            assert!(ra.1 * 2 <= rb.1, "s {s}: wrong seen road beside the car: after {ra:?} against before {rb:?}");
            assert!(fa.1 <= fb.1, "s {s}: the road farther off: after {fa:?} against before {fb:?}");
            // (The car itself as it was.)
            let w = scene.out[0];
            assert!((0..scene.out[1]).all(|y| (42..54).all(|x| after.px[y * w + x][0] > 0.9)), "s {s}: the car");
        }
    }

    /// T3, the gap path: the player running in a circle, the camera orbiting them: the ground turns about them and
    /// slides (walking: 3 pixels and 0.06 radians a frame; running: 8 and 0.12), the player a still disc in the
    /// middle. The ring of ground around them stood still with them before (the dilation's ring of their motion);
    /// with CHASE it moves with the ground where the ground moves a mover's distance (running).
    #[test]
    fn a_player_orbited_leaves_no_frozen_ring() {
        for (flow, turn) in [(3.0f32, 0.06f32), (8.0, 0.12)] {
            let scene = Chase { flow: [flow, 0.0], turn, ..Chase::orbit() };
            let (stash, pic) = (scene.stash(), scene.picture(0.0));
            for s in [0.25f32, 0.5, 0.75] {
                let before = twin::slide(&stash, &pic, s, Parts { chase: false, ..twin::ALL });
                let after = twin::slide(&stash, &pic, s, twin::ALL);
                let (rb, ra) = (scene.measure(&before, s, 0.0, 8.0), scene.measure(&after, s, 0.0, 8.0));
                let (fb, fa) = (scene.measure(&before, s, 8.0, 60.0), scene.measure(&after, s, 8.0, 60.0));
                eprintln!("orbit {flow} {turn} s {s}: ring (frozen, wrong seen, seen) before {rb:?} after {ra:?}; farther before {fb:?} after {fa:?}");
                assert!(ra.0 <= rb.0 && ra.1 <= rb.1, "s {s}: the ring: after {ra:?} against before {rb:?}");
                assert!(fa.1 <= fb.1, "s {s}: farther off: after {fa:?} against before {fb:?}");
            }
        }
    }

    /// CHASE leaves the still view's movers as they were: the flight-like car (the camera nearly still) and the
    /// shadow scenes, byte for byte, where no tile's background moves by a mover's distance; and a still subject
    /// over still ground is no chase.
    #[test]
    fn chase_leaves_the_still_views_movers() {
        let bits = |f: &Img| f.px.iter().flat_map(|t| t.map(f32::to_bits)).collect::<Vec<u32>>();
        for shrink in [0.0f32, 1.0, 2.0] {
            let scene = Scene { shrink, ..Scene::flight_like() };
            for a in [0.25f32, 0.5, 0.75] {
                let on = run(&scene, a, twin::ALL).1;
                let off = run(&scene, a, Parts { chase: false, ..twin::ALL }).1;
                assert!(bits(&on) == bits(&off), "shrink {shrink} a {a}");
            }
        }
        let still = Chase { flow: [0.0, 0.0], ..Chase::road() };
        let (stash, pic) = (still.stash(), still.picture(0.0));
        let on = twin::slide(&stash, &pic, 0.5, twin::ALL);
        assert!(bits(&on) == bits(&twin::slide(&stash, &pic, 0.5, Parts { chase: false, ..twin::ALL })));
    }

    /// T2: the player's car's shadow under a chase camera ("the shadow flicks back and forward"): the box and its
    /// shadow still on the picture, the road streaming under them 6 to 12 pixels a frame. The leading edge's evidence
    /// point (the last dark point, under the box) looked up the last frame at e - vg, the same road point a frame
    /// ago: on the box there (the box is still), so the box's light voted (a dark car's "still"), and by speed the
    /// shadow went from marked to unmarked. The evidence counts only where N's stash at e - vg is the ground. Marked
    /// must hold at every speed and body light.
    #[test]
    fn a_chased_cars_shadow_is_marked_at_every_speed() {
        for len in [6.0f32, 140.0] {
            let mut row = Vec::new();
            for body in [0.85f32, 0.1] {
                for speed in [6.0f32, 8.0, 10.0, 12.0] {
                    let scene = ShadowScene::chase(len, body, speed);
                    let (stash, pic) = (scene.stash(), scene.picture(0.0));
                    let last = scene.picture(-1.0);
                    let field = twin::follow_field(&stash, &pic, Some(&last), 1.0);
                    let old = twin::follow_field_with(&stash, &pic, Some(&last), 1.0, true, false);
                    let (_, sh) = scene.rects(0.0);
                    let inset = if len > 20.0 { 4.0 } else { 0.0 };
                    let r = [sh[0] + inset, sh[1] - inset, sh[2] + inset, sh[3] - inset];
                    let s = [scene.render[0] as f32 / scene.px()[0], scene.render[1] as f32 / scene.px()[1]];
                    let span = |a: f32, b: f32, s: f32| ((b * s) as i32 - (a * s).ceil() as i32).max(0) as usize;
                    row.push((body, speed, scene.marked(&field, r), span(r[0], r[1], s[0]) * span(r[2], r[3], s[1]), scene.marked(&old, r)));
                }
            }
            eprintln!("chased shadow {len}: (body, speed, marked, of, marked without CHASE) {row:?}");
            let (lo, hi) = (row.iter().map(|t| t.2).min().unwrap_or(0), row.iter().map(|t| t.2).max().unwrap_or(0));
            assert!(lo * 10 >= hi * 9, "len {len}: marked from {lo} to {hi} by speed and light: {row:?}");
            // (Its rows whose texel is not yet half dark, at the rectangle's ends, are never marked.)
            assert!(row.iter().all(|t| t.2 * 10 >= t.3 * 6), "len {len}: the shadow marked: {row:?}");
        }
    }

    /// With every part off the twin is the plain gap frame: a still scene stays as it is.
    #[test]
    fn nothing_moving_nothing_changes() {
        let scene = Scene { bg: [0.0, 0.0], car: [0.0, 0.0], ..Scene::flight_like() };
        for parts in [twin::NONE, twin::ALL] {
            let (n, ..) = run(&scene, 0.5, parts);
            assert_eq!(n.0, 0, "{parts:?}");
        }
    }

    // ---- STEADY's GROUND on the gap path (GDFG's FG3e 0.35 edge guard, ported 2026-12-31).

    /// A chase-camera drive for the gap slides: a still car (body nearness 0.5, its low 4 rows 0.45 and 0.9 bright:
    /// the bumper and tyres, 5 % farther, which the walk's depth test took for the road) in `car` (pixels x0 x1 y0
    /// y1), the far road (0.2) streaming down `v` pixels a frame (up when negative). The picture's first road row past
    /// the car's bottom and top half car (the upscaler's soft edge); the stash at the picture's size, the nearest of
    /// 3 x 3. `body`: the car's colour (1 or 0: its share in a slide by the difference).
    struct Drive {
        w: usize,
        h: usize,
        car: [f32; 4],
        v: f32,
        /// The road's nearness by picture row; None: the far road (0.2).
        road_near: Option<fn(f32) -> f32>,
    }

    impl Drive {
        fn in_car(&self, x: f32, y: f32) -> bool {
            x >= self.car[0] && x < self.car[1] && y >= self.car[2] && y < self.car[3]
        }
        fn road(x: f32, g: f32) -> f32 {
            0.3 + 0.15 * (g * 0.9).sin() + 0.08 * (x * 0.7 + g * 0.3).sin()
        }
        fn picture(&self, body: f32) -> Img {
            Img::new(self.w, self.h, |x, y| {
                let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                let c = if self.in_car(xc, yc) {
                    if yc >= self.car[3] - 4.0 { 0.9 * body } else { body }
                } else {
                    let r = Self::road(xc, yc);
                    let edge = xc >= self.car[0] && xc < self.car[1] && (y as f32 == self.car[3] || y as f32 + 1.0 == self.car[2]);
                    if edge { 0.5 * (r + body) } else { r }
                };
                [c, c, c, 1.0]
            })
        }
        fn stash(&self) -> Img {
            let raw = |x: i32, y: i32| {
                let (xc, yc) = (x.clamp(0, self.w as i32 - 1) as f32 + 0.5, y.clamp(0, self.h as i32 - 1) as f32 + 0.5);
                if self.in_car(xc, yc) {
                    [0.0, 0.0, if yc >= self.car[3] - 4.0 { 0.45 } else { 0.5 }, 1.0]
                } else {
                    [0.0, self.v / self.h as f32, self.road_near.map_or(0.2, |f| f(yc)), 1.0]
                }
            };
            Img::new(self.w, self.h, |x, y| {
                let mut best = raw(x as i32, y as i32);
                for j in -1..=1 {
                    for i in -1..=1 {
                        let s = raw(x as i32 + i, y as i32 + j);
                        if s[2] > best[2] {
                            best = s;
                        }
                    }
                }
                best
            })
        }
        /// Of the band (road pixels in `cols` whose road point was under the car in N, past the stash's ring round
        /// the car, which lands as the car: the mending pass's, not the reveal's), those with a quarter of the
        /// car's colour or more, and N's own pixel kept where the truth moved off it: (car colour, own, band).
        fn score(&self, s: f32, parts: Parts, cols: std::ops::Range<usize>) -> (usize, usize, usize) {
            let stash = self.stash();
            let (lit, dark) = (twin::slide(&stash, &self.picture(1.0), s, parts), twin::slide(&stash, &self.picture(0.0), s, parts));
            let n = self.picture(1.0);
            let (mut wrong, mut own, mut k) = (0, 0, 0);
            for y in 0..self.h {
                for x in cols.clone() {
                    let (xc, yc) = (x as f32 + 0.5, y as f32 + 0.5);
                    // (Not the stash's ring round the car: those land, as the still car, not revealed.)
                    if self.in_car(xc, yc) || !self.in_car(xc, yc - self.v * s) || stash.load(x as i32, y as i32)[2] > 0.3 {
                        continue;
                    }
                    k += 1;
                    let i = y * self.w + x;
                    if lit.px[i][0] - dark.px[i][0] > 0.25 {
                        wrong += 1;
                    }
                    let truth = Self::road(xc, yc - self.v * s);
                    if (lit.px[i][0] - n.px[i][0]).abs() < 0.02 && (truth - n.px[i][0]).abs() > 0.06 {
                        own += 1;
                    }
                }
            }
            (wrong, own, k)
        }
    }

    /// (a) GROUND, slides 0-1: the chased car still on the picture, the road streaming past it 12 and 70 pixels a
    /// frame, down and up; and a tall, wide car with the road at 100 a frame (the walk's 64 texels short of the band).
    /// The CHASE walk took the first texel 5 % farther than the car's body: its bumper and tyres (the car's own
    /// motion), stretched over the band. With GROUND no band pixel takes the car's colour.
    #[test]
    fn a_chased_cars_band_never_takes_the_cars_colour_on_the_gap_slides() {
        let mut rows = Vec::new();
        let mut scenes = Vec::new();
        for v in [12.0f32, 70.0, -12.0, -70.0] {
            scenes.push((Drive { w: 32, h: 160, car: [6.0, 26.0, if v > 0.0 { 30.0 } else { 90.0 }, if v > 0.0 { 60.0 } else { 120.0 }], v, road_near: None }, 6..26));
        }
        scenes.push((Drive { w: 160, h: 300, car: [8.0, 152.0, 20.0, 140.0], v: 100.0, road_near: None }, 48..112));
        for (d, cols) in &scenes {
            for s in [0.25f32, 0.5, 0.75] {
                let (before, after) = (d.score(s, Parts { ground: false, ..twin::ALL }, cols.clone()), d.score(s, twin::ALL, cols.clone()));
                rows.push((d.v, s, before, after));
                assert_eq!(after.0, 0, "v {} s {s}: band pixels with the car's colour {after:?} (before {before:?})", d.v);
            }
        }
        eprintln!("gap drive (v, s, (car colour, own, band) before, after): {rows:?}");
        assert!(rows.iter().any(|r| r.2.0 > 0), "the band took the car's colour before: {rows:?}");
    }

    // ---- GAPAHEAD (`super::super::gapahead`): GDFG's classed, reactive and thin rules on the gap slides.

    /// A made scene for the gap-ahead rules: `w` x `h` pixels, the stash at the same size; a far background
    /// (nearness 0.2, no class), textured, panning `pan` pixels a frame; a still near thing (0.6) where `thing` says,
    /// coloured by `ink`, its fourth channel `word`, whose stash motion is noise of `noise` pixels a frame, its sign
    /// texel by texel (the game's motion on hair strands, or on a thing thinner than a texel, differs texel to
    /// texel). The stash is dilated 3 x 3 by the nearest after, as the stash pass does.
    struct Noisy {
        w: usize,
        h: usize,
        pan: f32,
        noise: f32,
        word: f32,
        /// The noise spread evenly over -noise .. noise (else either sign of it).
        spread: bool,
        thing: fn(f32, f32) -> bool,
        ink: fn(f32, f32) -> f32,
    }

    impl Noisy {
        fn back(&self, x: f32, y: f32, t: f32) -> f32 {
            let u = x - t * self.pan;
            0.75 + 0.08 * (0.9 * u).sin() * (0.6 * y).cos()
        }
        fn colour(&self, x: f32, y: f32, t: f32) -> f32 {
            if (self.thing)(x, y) { (self.ink)(x, y) } else { self.back(x, y, t) }
        }
        fn picture(&self, t: f32) -> Img {
            Img::new(self.w, self.h, |x, y| {
                let mut c = 0.0;
                for j in 0..4 {
                    for i in 0..4 {
                        c += self.colour(x as f32 + (i as f32 + 0.5) / 4.0, y as f32 + (j as f32 + 0.5) / 4.0, t);
                    }
                }
                [c / 16.0, c / 16.0, c / 16.0, 1.0]
            })
        }
        fn stash(&self) -> Img {
            let raw = Img::new(self.w, self.h, |x, y| {
                if (self.thing)(x as f32 + 0.5, y as f32 + 0.5) {
                    let h = ((x as f32 * 12.9898 + y as f32 * 78.233).sin() * 43758.547).fract().abs();
                    let sign = if self.spread { 2.0 * h - 1.0 } else if h < 0.5 { 1.0 } else { -1.0 };
                    [sign * self.noise / self.w as f32, 0.0, 0.6, self.word]
                } else {
                    [self.pan / self.w as f32, 0.0, 0.2, 1.0]
                }
            });
            Img::new(self.w, self.h, |x, y| {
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
        /// Cuts: pixels whose truth at a is dark (the thing, 0.25 or less) shown 0.3 or more lighter (what lies behind
        /// it); and of how many such pixels.
        fn cuts(&self, got: &Img, a: f32) -> (usize, usize) {
            let truth = self.picture(a);
            let dark: Vec<usize> = (0..truth.px.len()).filter(|&i| truth.px[i][0] <= 0.25).collect();
            (dark.iter().filter(|&&i| got.px[i][0] >= truth.px[i][0] + 0.3).count(), dark.len())
        }

        /// Wrong pixels (by more than 0.12 against the truth at a) whose truth is the thing, of all such pixels; and
        /// wrong pixels elsewhere.
        fn wrong(&self, got: &Img, a: f32) -> (usize, usize, usize) {
            let truth = self.picture(a);
            let (mut on, mut of, mut off) = (0, 0, 0);
            for y in 0..self.h {
                for x in 0..self.w {
                    let bad = (got.load(x as i32, y as i32)[0] - truth.load(x as i32, y as i32)[0]).abs() > 0.12;
                    if (self.thing)(x as f32 + 0.5, y as f32 + 0.5) {
                        of += 1;
                        on += usize::from(bad);
                    } else {
                        off += usize::from(bad);
                    }
                }
            }
            (on, of, off)
        }
    }

    /// Hair (stencil class 0x45) standing still over a background the view pans past at 10 pixels a frame, the
    /// game's motion on the strands 3 pixels either way texel by texel: no start lands on the hair, and the
    /// background's start lands past the hair's edge, so on base the hair along that edge took the background (the
    /// hair specks of slides 0-1). With the class rule the hair keeps its own point.
    fn hair() -> Noisy {
        Noisy {
            w: 128,
            h: 64,
            pan: -30.0,
            noise: 3.0,
            word: (0x45 * 8) as f32,
            spread: false,
            thing: |x, y| (40.0..80.0).contains(&x) && (16.0..48.0).contains(&y),
            ink: |x, _| 0.15 + 0.04 * (1.3 * x).sin(),
        }
    }

    #[test]
    fn hair_with_noisy_motion_keeps_no_background_specks() {
        let scene = hair();
        let (stash, pic) = (scene.stash(), scene.picture(0.0));
        for a in [0.25f32, 0.5, 0.75] {
            let before = scene.wrong(&twin::slide(&stash, &pic, a, Parts { class: false, thin: false, ..twin::ALL }), a);
            let after = scene.wrong(&twin::slide(&stash, &pic, a, twin::ALL), a);
            let class = scene.wrong(&twin::slide(&stash, &pic, a, Parts { thin: false, ..twin::ALL }), a);
            let cut = |p: Parts| scene.cuts(&twin::slide(&stash, &pic, a, p), a);
            eprintln!("hair a {a}: cuts base {:?} all {:?}", cut(Parts { class: false, thin: false, ..twin::ALL }), cut(twin::ALL));
            eprintln!("hair a {a}: (wrong on the hair, of, wrong elsewhere) base {before:?} class {class:?} all {after:?}");
            assert!(before.0 >= 40, "a {a}: the base shows the specks {before:?}");
            assert!(class.0 * 2 <= before.0, "a {a}: the class rule keeps the hair {class:?} against {before:?}");
            assert!(after.0 <= class.0 && after.2 <= before.2, "a {a}: and nothing else worse {after:?} {before:?}");
        }
    }

    /// The same hair without a class: the class rule changes nothing (and it is no thin thing).
    #[test]
    fn unclassed_noise_is_left_as_it_was() {
        let scene = Noisy { word: 1.0, ..hair() };
        let (stash, pic) = (scene.stash(), scene.picture(0.0));
        let base = twin::slide(&stash, &pic, 0.5, Parts { class: false, thin: false, ..twin::ALL });
        let all = twin::slide(&stash, &pic, 0.5, twin::ALL);
        assert!(base.px == all.px, "unclassed and thick: as before");
    }

    /// A wire 2 pixels wide, still, over a background the view pans past at 30 pixels a frame, its stash (as the
    /// ahead pass reads it: grown to 5 texels by the stash pass's and the mending pass's dilation) with the game's
    /// motion on it 3 pixels one way on its left two texels and the other way on its right three (a thing under a
    /// texel wide: its motion differs texel to texel). No start lands on the wire's middle, the background's start
    /// lands 7 pixels on, and the wire is cut. The thin rule keeps the wire's own point there.
    fn wire() -> (Noisy, Img) {
        let scene = Noisy { w: 128, h: 64, pan: -30.0, noise: 3.0, spread: false, word: 1.0, thing: |x, _| (63.5..65.5).contains(&x), ink: |_, _| 0.1 };
        let stash = Img::new(scene.w, scene.h, |x, _| match x {
            62 | 63 => [-3.0 / 128.0, 0.0, 0.6, 1.0],
            64..=66 => [3.0 / 128.0, 0.0, 0.6, 1.0],
            _ => [-30.0 / 128.0, 0.0, 0.2, 1.0],
        });
        (scene, stash)
    }

    #[test]
    fn a_thin_wire_whose_motion_differs_texel_to_texel_is_not_cut() {
        let (scene, stash) = wire();
        let pic = scene.picture(0.0);
        assert!(twin::thin_at(&stash, [64.5 / 128.0, 0.5], 2) && twin::whole_at(&stash, [64.5 / 128.0, 0.5], 2));
        assert!(!twin::thin_at(&stash, [30.5 / 128.0, 0.5], 2) && !twin::whole_at(&stash, [63.5 / 128.0, 0.5], 2));
        let a = 0.25;
        // (The stash as the ahead pass reads it: mended already.)
        let slide = |p: Parts| twin::ahead_with(&stash, &pic, a, p, None);
        let (base, thin, point) = (slide(Parts { class: false, thin: false, ..twin::ALL }), slide(twin::ALL), slide(Parts { point: true, ..twin::ALL }));
        let truth = scene.picture(a);
        let cut = |s: &Img| (0..64).filter(|&y| s.load(64, y)[0] >= truth.load(64, y)[0] + 0.3).count();
        let (b, t, p) = (scene.wrong(&base, a), scene.wrong(&thin, a), scene.wrong(&point, a));
        eprintln!("wire: cut rows base {} thin {} thin+point {}; (wrong on, of, elsewhere) base {b:?} thin {t:?} thin+point {p:?}", cut(&base), cut(&thin), cut(&point));
        assert_eq!(cut(&base), 64, "the base cuts the wire's middle in every row");
        assert_eq!(cut(&thin), 0, "the thin rule keeps it");
        assert!(t.2 <= b.2, "nothing else worse {t:?} {b:?}");
    }

    /// The car scene with the car classed (vehicles, 0x42): its trailing band still reveals the road (x's own motion
    /// steps off the car there), so every count is the unclassed car's.
    #[test]
    fn a_classed_car_still_reveals_its_road() {
        for shrink in [0.0f32, 1.0, 2.0] {
            let plain = Scene { shrink, ..Scene::flight_like() };
            let classed = Scene { shrink, car_w: (0x42 * 8) as f32, ..Scene::flight_like() };
            for a in [0.25f32, 0.5, 0.75] {
                let (base, ..) = run(&classed, a, Parts { class: false, thin: false, ..twin::ALL });
                let (with, ..) = run(&classed, a, twin::ALL);
                let (unclassed, ..) = run(&plain, a, twin::ALL);
                eprintln!("classed car shrink {shrink} a {a}: base {base:?} class {with:?} unclassed {unclassed:?}");
                assert!(with.0 <= base.0 + 2, "shrink {shrink} a {a}: {with:?} against {base:?}");
            }
        }
    }

    /// Water marked fully reactive by the game's masks (level 7 of 7), moving 4 pixels a frame: with the reactive
    /// part (sent only while mode 0 pulls) the gap slide is N's own point there, as mode 0's pull makes it; level 1
    /// (the stash without masks) is never pulled.
    #[test]
    fn reactive_water_is_pulled_to_ns_own_point_as_mode_0_pulls() {
        for (word, pulled) in [(7.0f32, true), (1.0, false)] {
            let scene = Noisy { pan: 4.0, noise: 4.0, word, thing: |_, y| y >= 32.0, ink: |x, y| 0.4 + 0.1 * (0.7 * x + 0.2 * y).sin(), ..hair() };
            // (The water moves with the background here: one motion, no noise.)
            let stash = Img::new(scene.w, scene.h, |_, y| [4.0 / scene.w as f32, 0.0, if y >= 32 { 0.6 } else { 0.2 }, if y >= 32 { word } else { 1.0 }]);
            let pic = scene.picture(0.0);
            let off = twin::slide(&stash, &pic, 0.5, twin::ALL);
            let on = twin::slide(&stash, &pic, 0.5, Parts { react: true, ..twin::ALL });
            let moved = (40..60).filter(|&y| (0..128).any(|x| (off.load(x, y)[0] - pic.load(x, y)[0]).abs() > 0.02)).count();
            let kept = (40..60).filter(|&y| (0..128).all(|x| (on.load(x, y)[0] - pic.load(x, y)[0]).abs() < 1e-4)).count();
            assert_eq!(moved, 20, "word {word}: without the part the water moves");
            if pulled {
                assert_eq!(kept, 20, "level 7: N's own point");
            } else {
                assert!(on.px == off.px, "level 1: never pulled");
            }
            assert_eq!(twin::level_w(word) >= 0.5, pulled);
        }
    }

    // ---- Mud-Vision's BACK on the gap path (`back.rs`; `gapframe.rs`'s ahead pass ext.w bit 512, the follow field's
    // prm.y): N's backward mask from N, N-1 and N's stash (`back::twin::mask`, the card's maths).

    /// BACK's mask of N (`back::twin::mask` over N-1 kept at the stash's size), in this twin's pictures.
    fn back_mask(stash: &Img, n: &Img, last: &Img) -> Img {
        use crate::gdfg::mudvision::{back, twin as slide_twin};
        let to = |i: &Img| slide_twin::Img::new(i.w as u32, i.h as u32, |x, y| i.load(x as i32, y as i32));
        let s = to(stash);
        let m = back::twin::mask(&s, &to(n), Some(&back::twin::keep(&to(last), [s.w, s.h])));
        Img::new(m.w as usize, m.h as usize, |x, y| m.at(x as u32, y as u32))
    }

    /// A minimap drawn into the HUD-less picture (pixels 20-80 x 20-60, its own texture, fixed on the screen) over
    /// the road of [`ShadowScene::new`] streaming down 2 pixels a frame, the motion pass's road motion under it:
    /// the gap slides carried it down with the road. BACK's STATIC holds it; the road and the box as before.
    #[test]
    fn a_panel_stays_put_on_the_gap_path() {
        let scene = ShadowScene { bg: [0.0, 6.0 / 136.0], ..ShadowScene::new() };
        let on = |x: usize, y: usize| (20..80).contains(&x) && (20..60).contains(&y);
        let pic = |t: f32| {
            let p = scene.picture(t);
            Img::new(p.w, p.h, |x, y| if on(x, y) { let v = 0.8 + 0.12 * (0.7 * x as f32 + 0.45 * y as f32).sin(); [v, v, v, 1.0] } else { p.load(x as i32, y as i32) })
        };
        let (stash, n) = (scene.stash(), pic(0.0));
        let mask = back_mask(&stash, &n, &pic(-1.0));
        // (With N's follow field, on by default: the base's, and BACK's with its change detector.)
        let last = pic(-1.0);
        let (field_before, field_after) = (twin::follow_field(&stash, &n, Some(&last), 1.0), twin::follow_field_back(&stash, &n, Some(&last), 1.0, true, true, Some(&mask)));
        for a in [0.25f32, 0.5, 0.75] {
            let truth = pic(a);
            let before = twin::slide_with(&stash, &n, a, twin::ALL, Some(&field_before));
            let after = twin::slide_back(&stash, &n, a, twin::ALL, Some(&field_after), Some(&mask));
            let count = |got: &Img, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
                ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| (got.load(x as i32, y as i32)[0] - truth.load(x as i32, y as i32)[0]).abs() > 0.05).count()
            };
            let (wb, wa) = (count(&before, 24..76, 24..56), count(&after, 24..76, 24..56));
            eprintln!("gap panel a {a}: wrong panel pixels {wb} -> {wa} of {}", 52 * 32);
            assert!(wb >= 52 * 32 / 2, "a {a}: the base moves the panel with the road ({wb})");
            assert!(wa * 20 <= wb, "a {a}: the panel held ({wb} -> {wa})");
            // (The road and the box away from the panel: about as before. Known cost: the lit band of faint road a
            // moving shadow just left, where N-1 and N agree at the point and not along the road's motion, is held: its
            // texture stands for the slide; up to 5 % more pixels off by 0.05 there.)
            let (rb, ra) = (count(&before, 90..240, 0..136), count(&after, 90..240, 0..136));
            eprintln!("gap panel a {a}: wrong pixels beside it {rb} -> {ra}");
            assert!(ra <= rb + rb / 20, "a {a}: beside the panel {rb} -> {ra}");
        }
    }

    /// The follow field with BACK's change detector (fgshadow v4's, the field pass's prm.y): N-1 drawn half a pixel
    /// off (the title's jitter left in the HUD-less picture) on the still-shadow scene. The still shadows stay
    /// unmarked, and the box's own shadow is still marked and still moves.
    #[test]
    fn the_change_detector_keeps_still_shadows_still_and_moving_ones_marked() {
        let scene = ShadowScene { tree: true, parked: true, patch: true, line: true, ..ShadowScene::new() };
        let (tree, parked, parked_shadow) = scene.still();
        let jittered = |t: f32, j: [f32; 2]| {
            let [w, h] = scene.out;
            Img::new(w, h, |x, y| {
                let mut c = 0.0;
                for jy in 0..4 {
                    for jx in 0..4 {
                        c += scene.colour([x as f32 + (jx as f32 + 0.5) / 4.0 + j[0], y as f32 + (jy as f32 + 0.5) / 4.0 + j[1]], t);
                    }
                }
                [c / 16.0, c / 16.0, c / 16.0, 1.0]
            })
        };
        let (stash, pic) = (scene.stash(), scene.picture(0.0));
        for j in [[0.0f32, 0.0], [0.5, 0.0], [0.0, 0.5], [0.5, 0.5]] {
            let last = jittered(-1.0, j);
            let mask = back_mask(&stash, &pic, &last);
            let before = twin::follow_field(&stash, &pic, Some(&last), 1.0);
            let after = twin::follow_field_back(&stash, &pic, Some(&last), 1.0, true, true, Some(&mask));
            let still = |f: &Img| scene.marked(f, tree) + scene.marked(f, parked) + scene.marked(f, parked_shadow);
            let (_, own) = scene.rects(0.0);
            let (ob, oa) = (scene.marked(&before, own), scene.marked(&after, own));
            eprintln!("jitter {j:?}: still shadows marked {} -> {}, own shadow marked {ob} -> {oa}", still(&before), still(&after));
            assert_eq!(still(&after), 0, "jitter {j:?}: the still shadows unmarked");
            assert!(still(&after) <= still(&before), "jitter {j:?}");
            assert!(oa * 10 >= ob * 9, "jitter {j:?}: the own shadow still marked ({ob} -> {oa})");
            let slide = |f: &Img| twin::slide_with(&stash, &pic, 0.75, twin::ALL, Some(f));
            let (wb, wa) = (scene.wrong_in(&slide(&before), 0.75, scene.around(0.75)), scene.wrong_in(&slide(&after), 0.75, scene.around(0.75)));
            eprintln!("jitter {j:?}: wrong round the own shadow {wb} -> {wa}");
            assert!(wa <= wb + wb / 10 + 4, "jitter {j:?}: the own shadow still moves ({wb} -> {wa})");
        }
    }

    /// The road nearing the camera down the picture, as near as the 0.5 car at its bottom row (104): a chase camera's
    /// bottom band, nearer than the car above it.
    fn bottom_road(y: f32) -> f32 {
        0.5 + 0.004 * (y - 104.0)
    }

    /// (b) EDGEMOTION on the gap slides (0-1): GDFG's edge case is a point every start of which left the picture. A
    /// chased car cut by the picture's bottom (its last 8 rows, 104-112), the road streaming up past it 24 and 36 pixels
    /// a frame (in from the bottom). The road above the car came from below the picture; with the far road the reveal's
    /// pick takes it (no car colour before or after); with the road beside the car as near as it, the car's colour
    /// there is a landing on the stash's mend (the nearer road's motion spread over the car's rows, a start that lands:
    /// not GDFG's edge case, batch 1's). EDGEMOTION is GDFG's guard for the fallback only: never worse here, the
    /// numbers kept (the walk slide 2 takes made it worse here, 48 to 60 of 60: the gap path holds x instead).
    #[test]
    fn a_car_at_the_bottom_edge_is_never_stretched_more_on_the_gap_slides() {
        let mut rows = Vec::new();
        for (road, v) in [(None, -24.0f32), (None, -36.0), (Some(bottom_road as fn(f32) -> f32), -24.0), (Some(bottom_road as fn(f32) -> f32), -36.0)] {
            let d = Drive { w: 32, h: 112, car: [6.0, 26.0, 104.0, 112.0], v, road_near: road };
            let stash = d.stash();
            let score = |s: f32, parts: Parts| {
                let (lit, dark) = (twin::slide(&stash, &d.picture(1.0), s, parts), twin::slide(&stash, &d.picture(0.0), s, parts));
                let (mut wrong, mut k) = (0, 0);
                // (The road above the car, short of its soft edge row (103), that came from below the picture.)
                for y in (112.0 + s * v).ceil().max(0.0) as usize..103 {
                    for x in 6..26 {
                        k += 1;
                        if lit.px[y * d.w + x][0] - dark.px[y * d.w + x][0] > 0.25 {
                            wrong += 1;
                        }
                    }
                }
                (wrong, k)
            };
            for s in [0.25f32, 0.5, 0.75] {
                let (before, after) = (score(s, Parts { edge_motion: false, ..twin::ALL }), score(s, twin::ALL));
                rows.push((road.is_some(), v, s, before, after));
                assert!(after.0 <= before.0, "near road {} v {v} s {s}: road pixels with the car's colour {after:?} (before {before:?})", road.is_some());
                if road.is_none() {
                    assert_eq!(after.0, 0, "far road v {v} s {s}: {after:?}");
                }
            }
        }
        eprintln!("gap bottom edge (near road, v, s, (car colour, road) before, after): {rows:?}");
    }

    /// (c) EDGEMOTION changes nothing where a start stays on the picture: the chased car above the bottom edge (the
    /// road streaming down to the edge comes from above, on the picture; the car's colour in its bottom band there is
    /// the stash's 3 x 3 ring, a landing: batch 1's), the road streaming up past it, plain roads, the still view. With
    /// the car touching the edge, past the road above it (b) only the car's 2 side columns, where the stash's ring gave
    /// them the nearer road's motion, walk to the road beside (a mix, at most 0.11 off N's car there).
    #[test]
    fn edge_motion_changes_nothing_on_the_gap_slides_where_a_start_stays_on() {
        let mut ring = Vec::new();
        for v in [12.0f32, 24.0, -12.0, -24.0, 0.0] {
            for car in [[6.0, 26.0, 74.0, 104.0], [6.0, 26.0, 104.0, 112.0], [0.0, 0.0, 0.0, 0.0]] {
                let d = Drive { w: 32, h: 112, car, v, road_near: Some(bottom_road) };
                let (stash, pic) = (d.stash(), d.picture(1.0));
                for s in [0.25f32, 0.5, 0.75] {
                    let (on, off) = (twin::slide(&stash, &pic, s, twin::ALL), twin::slide(&stash, &pic, s, Parts { edge_motion: false, ..twin::ALL }));
                    let (mut n, mut most) = (0, 0.0f32);
                    for y in 0..d.h {
                        for x in 0..d.w {
                            let dv = (on.px[y * d.w + x][0] - off.px[y * d.w + x][0]).abs();
                            let above = car[3] == 112.0 && (6..26).contains(&x) && (y as f32) < 103.0 && (y as f32) >= (112.0 + s * v).ceil();
                            if dv > 0.0 && !above {
                                n += 1;
                                most = most.max(dv);
                                let side = d.in_car(x as f32 + 0.5, y as f32 + 0.5) && !(8..24).contains(&x);
                                assert!(car[3] == 112.0 && v < 0.0 && side, "v {v} car {car:?} s {s}: ({x}, {y}) {dv}");
                            }
                        }
                    }
                    assert!(most <= 0.11, "v {v} car {car:?} s {s}: {most}");
                    if n > 0 {
                        ring.push((v, s, n, most));
                    }
                }
            }
        }
        eprintln!("gap EDGEMOTION changes past (b) (v, s, pixels, most): {ring:?}");
    }
}
