//! Slide 1 (gap or camera mode) through `gapframe` (interfaces §1.10, L13).
//!
//! Slide 1 of real frame N is due before N+1's own motion is ready, so it is N carried on along N's own
//! motion: GDFG's gap frame (`crate::gdfg::gapframe`), `a` of a frame ahead.
//! - **Gap mode** (`CMAC_AMD_MUDVISION_SLIDE1=gap`, the default): exactly the gap frame.
//! - **Camera mode** (`=camera`): the same passes, but the camera's share of each surface's motion is N+1's
//!   exact camera (read on the CPU from N+1's velocity pass before N+1 is drawn, `camera::next_camera`) instead
//!   of N's camera motion carried on. What remains of N's motion once N's own camera move (N−1 → N) is taken off
//!   is the surface's own motion, carried on as before. Without N+1's, N's or N−1's camera (or a projection
//!   that makes no matrix) it falls back to the gap frame.
//! - **Even mode** (`=even`, opt-in until flown): the gap frame on steady frames, camera mode's passes on
//!   uneven ones ([`pick`]): where the camera's step N−1 → N and the step N → N+1 differ by more than
//!   [`UNEVEN_RATIO`] (the title's camera held still for one real frame, or caught up two at once). Slides 0-1
//!   then move along N+1's camera, the span slide 2 (`slide.hlsl` mode 0) already uses, instead of standing still
//!   and leaving slide 2 to jump. Without N+1's camera yet it is the gap frame, as in gap mode. Counted for the
//!   black box as 1021 aux [`EVEN_LINE`].
//! - **Edges** (`CMAC_AMD_MUDVISION_EDGES`, all parts on by default): either mode through the edge passes
//!   (`gapframe::record_edges`, `super::edges`): glass and like parts move with their mover, a mover no longer
//!   grows into what it reveals, and what it reveals comes from behind it.
//!
//! The matrices ([`reprojection`]) are made here on the CPU in f64 and handed to the shader as
//! [`gapframe::CameraOverride`]; [`crate::fgcamera::by_cameras`] is their reference (a test holds them to it).
//!
//! Only reached under Mud-Vision (`mudvision::on()`, AMD only): nothing here runs otherwise.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use super::frame::FrameId;
use super::switches::Slide1;
use crate::fgcamera::Camera;
use crate::gdfg::gapframe::{self, CameraOverride};

// The states `dlssfg`'s pictures (kept, generated[k]) and its HUD-less copy are in while a slide records.
use crate::dlssfg::{SLIDE_HUDLESS_STATE as HUDLESS_REST, SLIDE_KEPT_STATE as PICTURE_REST};

/// What slide 1 did, for the present side's `mudvision_slide1` (1021): [`counts`].
static MADE_CAMERA: AtomicU64 = AtomicU64::new(0);
static MADE_GAP: AtomicU64 = AtomicU64::new(0);
/// Camera mode asked, but a camera was missing: made as a gap frame.
static FELL_BACK: AtomicU64 = AtomicU64::new(0);
static NOT_MADE: AtomicU64 = AtomicU64::new(0);

/// Even mode (`CMAC_AMD_MUDVISION_SLIDE1=even`), slides made only: on an uneven step with N+1's camera; uneven
/// but made as the gap frame, because N+1's camera was not known yet, its matrices did not form, or N's or N−1's
/// camera was missing (so the rule could not be judged); steady (the gap frame); and of every made even-mode
/// slide, those that found N+1's camera known when they were recorded (the rule's coverage). [`even_case`].
static EVEN_USED: AtomicU64 = AtomicU64::new(0);
static EVEN_NO_NEXT: AtomicU64 = AtomicU64::new(0);
static EVEN_STEADY: AtomicU64 = AtomicU64::new(0);
static EVEN_NEXT_KNOWN: AtomicU64 = AtomicU64::new(0);

/// 1021's `aux` for the even line (the black box's `detect::mudvision::SLIDE1_EVEN`): [uneven with N+1's camera,
/// uneven (or not judged) but made as the gap frame, steady, N+1's camera known] over the window. Not the counts' line (aux 0).
pub(crate) const EVEN_LINE: u16 = 1;

/// Even mode's counts since the start ([`EVEN_LINE`]'s four words).
pub(crate) fn even_counts() -> [u64; 4] {
    [EVEN_USED.load(Relaxed), EVEN_NO_NEXT.load(Relaxed), EVEN_STEADY.load(Relaxed), EVEN_NEXT_KNOWN.load(Relaxed)]
}

/// One camera step over the other past this share is uneven ([`uneven`]).
pub(crate) const UNEVEN_RATIO: f32 = 1.5;
/// ...and only when the larger step is past this (metres; degrees): a camera standing still, or creeping, is steady.
pub(crate) const UNEVEN_FLOOR_M: f32 = 0.01;
pub(crate) const UNEVEN_FLOOR_DEG: f32 = 0.05;

/// Whether two consecutive camera steps (metres, degrees: [`super::camera::jump_between`]) are uneven: in
/// distance or in turn, the larger is past its floor and more than [`UNEVEN_RATIO`] times the smaller. Pure.
pub(crate) fn uneven(a: (f32, f32), b: (f32, f32)) -> bool {
    let part = |x: f32, y: f32, floor: f32| {
        let (lo, hi) = (x.min(y), x.max(y));
        hi.is_finite() && hi > floor && hi > UNEVEN_RATIO * lo
    };
    part(a.0, b.0, UNEVEN_FLOOR_M) || part(a.1, b.1, UNEVEN_FLOOR_DEG)
}

/// The camera override slide 1 records with, for frame `this` between its `last` frame's camera and `next` (N+1's,
/// when known). Pure.
/// - Camera mode: N+1's camera whenever all three are known ([`override_of`]).
/// - Gap mode: none (the gap frame).
/// - Even mode: none on steady steps (the gap frame, byte for byte); N+1's camera where the step N−1 → N and the
///   step N → N+1 are [`uneven`]; none without N+1's camera.
pub(crate) fn pick(mode: Slide1, this: Option<&Camera>, last: Option<&Camera>, next: Option<&Camera>) -> Option<CameraOverride> {
    let (this, last, next) = (this?, last?, next?);
    let wanted = match mode {
        Slide1::Gap => false,
        Slide1::Camera => true,
        Slide1::Even => uneven(super::camera::jump_between(last, this), super::camera::jump_between(this, next)),
    };
    if wanted { override_of(this, next, last) } else { None }
}

/// Slide 1 counts since the start: (made with the camera, made as a plain gap frame, of those camera mode
/// asked but fell back to gap, not made). The present side says them per window as 1021 `mudvision_slide1`
/// (1006's four words are taken).
pub(crate) fn counts() -> [u64; 4] {
    [MADE_CAMERA.load(Relaxed), MADE_GAP.load(Relaxed), FELL_BACK.load(Relaxed), NOT_MADE.load(Relaxed)]
}

/// Slide 1 of N: gap mode = gapframe ahead = a along N's stash; camera mode = the same with N+1's camera
/// (camera::next_camera) as the override. Falls back to gap when no camera. False: not made (no HUD-less
/// picture of N, no stash, sizes, the passes not built); the caller shows N again instead.
pub(crate) fn record(list: &ID3D12GraphicsCommandList, n: FrameId, src: &super::SlideSources, a: f32) -> bool {
    // (Without N's HUD-less picture the HUD cannot be told apart and would be moved: none made.)
    let Some(hudless) = src.hudless else {
        NOT_MADE.fetch_add(1, Relaxed);
        return false;
    };
    let request = gapframe::Request {
        list,
        game: src.stash_game,
        frame: (src.kept, PICTURE_REST),
        hudless: (hudless, HUDLESS_REST),
        ui: None,
        // (`dlssfg` opens the slide's picture to unordered access around the record: `SLIDE_OUT_STATE`.)
        out: (src.out, crate::dlssfg::SLIDE_OUT_STATE),
        ahead: a,
    };
    let mode = super::switches::config().slide1;
    let asked = mode == Slide1::Camera;
    let (camera, even) = match mode {
        Slide1::Gap => (None, None),
        Slide1::Camera => (camera_override(n), None),
        Slide1::Even => {
            let (camera, case) = even_override(n);
            (camera, Some(case))
        }
    };
    // (The edge parts, `super::edges`: on by default under the master; off, the gap passes as they are. Shadows
    // follow their caster, `CMAC_AMD_MUDVISION_SHADOW_FOLLOW`, only with an edge part on: N's follow field.)
    let edges = super::switches::config().edges;
    let follow = super::switches::config().shadow_follow.then_some(n.0);
    // (`CMAC_AMD_MUDVISION_BACK`: N's backward mask, the one slide 2 reads too.)
    let back = super::switches::config().back.then_some(n.0);
    let made = if edges.any() {
        gapframe::record_edges(&request, camera.as_ref(), edges, follow, back)
    } else {
        gapframe::record_with_camera(&request, camera.as_ref())
    };
    let counter = match (made, camera.is_some()) {
        (false, _) => &NOT_MADE,
        (true, true) => &MADE_CAMERA,
        (true, false) => &MADE_GAP,
    };
    counter.fetch_add(1, Relaxed);
    if made && asked && camera.is_none() {
        FELL_BACK.fetch_add(1, Relaxed);
    }
    // (Even mode's line counts made slides only, as aux 0's made ones: a slide not made is aux 0's `not made`.)
    if let (true, Some(case)) = (made, even) {
        let counter = match case.taken {
            EvenTaken::Used => &EVEN_USED,
            EvenTaken::Uneven => &EVEN_NO_NEXT,
            EvenTaken::Steady => &EVEN_STEADY,
        };
        counter.fetch_add(1, Relaxed);
        if case.next_known {
            EVEN_NEXT_KNOWN.fetch_add(1, Relaxed);
        }
    }
    made
}

/// N+1's, N's and N−1's cameras as the passes' matrices; None when any is missing or makes none.
fn camera_override(n: FrameId) -> Option<CameraOverride> {
    let next = super::camera::next_camera(n)?;
    let [this, last, _] = ring_cameras(n);
    pick(Slide1::Camera, this.as_ref(), last.as_ref(), Some(&next))
}

/// The ring's cameras of N, N−1 and N−2 (each None when not kept).
fn ring_cameras(n: FrameId) -> [Option<Camera>; 3] {
    let ring = super::frame::ring();
    std::array::from_fn(|back| n.0.checked_sub(back as u64).and_then(|id| ring.get(FrameId(id))?.camera))
}

/// Even mode's override for N ([`pick`]) and how to count it once the slide is made ([`even_case`]).
fn even_override(n: FrameId) -> (Option<CameraOverride>, EvenCase) {
    let next = super::camera::next_camera(n);
    let [this, last, before] = ring_cameras(n);
    let picked = pick(Slide1::Even, this.as_ref(), last.as_ref(), next.as_ref());
    let case = even_case(picked.is_some(), this.as_ref(), last.as_ref(), next.as_ref(), before.as_ref());
    (picked, case)
}

/// What even mode did with one slide ([`even_counts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvenTaken {
    /// Uneven, N+1's camera taken.
    Used,
    /// Uneven, or not judged (N's or N−1's camera missing), but the gap frame made: N+1's camera not known, or its
    /// matrices did not form.
    Uneven,
    /// Judged steady: the gap frame, as gap mode.
    Steady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EvenCase {
    taken: EvenTaken,
    next_known: bool,
}

/// How an even-mode slide counts (pure): `picked` whether [`pick`] gave an override; the cameras of N, N−1, N+1
/// (when known) and N−2. Without N+1's camera the step is judged from the two before it (N−2 → N−1 → N).
fn even_case(picked: bool, this: Option<&Camera>, last: Option<&Camera>, next: Option<&Camera>, before: Option<&Camera>) -> EvenCase {
    use super::camera::jump_between as jump;
    let steps = match (this, last, next, before) {
        (Some(t), Some(l), Some(x), _) => Some((jump(l, t), jump(t, x))),
        (Some(t), Some(l), None, Some(b)) => Some((jump(b, l), jump(l, t))),
        _ => None,
    };
    let taken = match (picked, steps) {
        (true, _) => EvenTaken::Used,
        (false, Some((a, b))) if !uneven(a, b) => EvenTaken::Steady,
        _ => EvenTaken::Uneven,
    };
    EvenCase { taken, next_known: next.is_some() }
}

/// The passes' matrices for frame `this` between its `last` frame's camera and its `next`'s. Pure.
pub(crate) fn override_of(this: &Camera, next: &Camera, last: &Camera) -> Option<CameraOverride> {
    Some(CameraOverride { next: reprojection(this, next)?, last: reprojection(this, last)? })
}

type M4 = [[f64; 4]; 4];

fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn f64s(v: [f32; 3]) -> [f64; 3] {
    v.map(f64::from)
}

/// The matrix taking a point of `from`'s picture, as the column (clip x, clip y, device depth, 1), to `to`'s
/// clip space: rows 0, 1 and 3 its x, y and w (x / w and y / w in `to`'s clip space, its projection's offset
/// left out as [`crate::fgcamera::by_cameras`] does without jitter), row 2 > 0 where the point lies ahead of `from`
/// (0 for a point at infinity: the sky of a reversed infinite projection). The point lies ahead of `to` where
/// row 3 is > 0 too. The whole matrix is scaled by the sign of `from`'s second depth term, so that one sign
/// test serves both depth directions (a point's homogeneous weight is its depth plus the first term). None
/// where the projection makes none (a zero scale or second depth term, a value not finite). Pure.
pub(crate) fn reprojection(from: &Camera, to: &Camera) -> Option<[[f32; 4]; 4]> {
    let (vu, sign) = view_of(from, to)?;
    let [tx, ty] = to.scale.map(f64::from);
    // `to`'s view point -> its clip x, y, w (no offset); row 2 the weight h, kept from the start.
    let project: M4 = [[tx, 0.0, 0.0, 0.0], [0.0, ty, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0], [0.0, 0.0, -1.0, 0.0]];
    let mut m = mul(&project, &vu);
    m[2] = [0.0, 0.0, 1.0, f64::from(from.depth[0])];
    let out: [[f32; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| (m[r][c] * sign) as f32));
    out.iter().flatten().all(|v| v.is_finite()).then_some(out)
}

/// TWOSIDED's matrix (`twosided.hlsl` `mv_two_cam`): as [`reprojection`], but row 2 gives `to`'s device depth times
/// the weight (row 3), so that z / w is the point's depth in `to` (as [`crate::fgcamera::by_cameras`]' second value).
/// The point lies ahead of `to` where row 3 is > 0. Pure.
pub(crate) fn depth_reprojection(from: &Camera, to: &Camera) -> Option<[[f32; 4]; 4]> {
    let (vu, sign) = view_of(from, to)?;
    let [tx, ty] = to.scale.map(f64::from);
    let [ta, tb] = to.depth.map(f64::from);
    // (A view point at z has the depth (z a + b) / -z, and w = -z: row 2 = a z + b, in the weighted coordinates.)
    let project: M4 = [[tx, 0.0, 0.0, 0.0], [0.0, ty, 0.0, 0.0], [0.0, 0.0, ta, tb], [0.0, 0.0, -1.0, 0.0]];
    let m = mul(&project, &vu);
    let out: [[f32; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| (m[r][c] * sign) as f32));
    out.iter().flatten().all(|v| v.is_finite()).then_some(out)
}

/// `from`'s picture point, the column (clip x, clip y, device depth, 1), to `to`'s view point times its weight
/// h = d + a (row 3: h), and the sign of `from`'s second depth term (the scale that makes h > 0 ahead of `from`).
/// None where the projection makes none (a zero scale or second depth term).
fn view_of(from: &Camera, to: &Camera) -> Option<(M4, f64)> {
    let [a, b] = from.depth.map(f64::from);
    let [sx, sy] = from.scale.map(f64::from);
    let [tx, ty] = to.scale.map(f64::from);
    if b == 0.0 || sx == 0.0 || sy == 0.0 || tx == 0.0 || ty == 0.0 {
        return None;
    }
    // (clip x, clip y, d, 1) -> the view point of `from` times its weight h = d + a: the view point is
    // (-z x / sx, -z y / sy, z) with z = -b / h.
    let unproject: M4 = [[b / sx, 0.0, 0.0, 0.0], [0.0, b / sy, 0.0, 0.0], [0.0, 0.0, 0.0, -b], [0.0, 0.0, 1.0, a]];
    // `from`'s view -> `to`'s view, in one step (the cameras' positions only as their difference, so that a
    // world far from its origin keeps its precision): rotation R_to R_from^T, then R_to (p_from - p_to).
    let rf = [f64s(from.right), f64s(from.up), f64s(from.back)];
    let rt = [f64s(to.right), f64s(to.up), f64s(to.back)];
    let gap: [f64; 3] = std::array::from_fn(|i| f64::from(from.position[i]) - f64::from(to.position[i]));
    let mut view: M4 = [[0.0; 4]; 4];
    for r in 0..3 {
        for c in 0..3 {
            // (Column c of R_from^T is `from`'s axis c in the world.)
            view[r][c] = dot3(rt[r], rf[c]);
        }
        view[r][3] = dot3(rt[r], gap);
    }
    view[3][3] = 1.0;
    Some((mul(&view, &unproject), b.signum()))
}

/// The shader's use of a [`reprojection`] matrix, on the CPU (tests): where the point at `p` (shares of the
/// picture: 0 left and top) of device depth `depth` lands in the other camera's picture; None where either
/// camera cannot see it. The same test and maths as `gapframe`'s `cam_motion`.
#[cfg(test)]
pub(crate) fn apply(m: &[[f32; 4]; 4], p: [f32; 2], depth: f32) -> Option<[f32; 2]> {
    let i = [p[0] * 2.0 - 1.0, 1.0 - p[1] * 2.0, depth, 1.0];
    let o: [f32; 4] = std::array::from_fn(|r| (0..4).map(|k| m[r][k] * i[k]).sum());
    if !(o[2] >= 0.0 && o[3] > 1e-20) {
        return None;
    }
    Some([o[0] / o[3] * 0.5 + 0.5, 0.5 - o[1] / o[3] * 0.5])
}

/// The reference: [`crate::fgcamera::by_cameras`] without jitter, its landing point only.
#[cfg(test)]
fn reference(this: &Camera, other: &Camera, p: [f32; 2], depth: f32) -> Option<[f32; 2]> {
    crate::fgcamera::by_cameras(this, other, p, depth, false).map(|(q, _)| q)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera at `position`, turned `yaw` radians about the world's up (y) axis, looking down its -back
    /// axis, with `depth` terms and a 16:9 projection.
    fn camera(position: [f32; 3], yaw: f32, depth: [f32; 2]) -> Camera {
        let (s, c) = yaw.sin_cos();
        Camera {
            position,
            right: [c, 0.0, -s],
            up: [0.0, 1.0, 0.0],
            back: [s, 0.0, c],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.0004, -0.0007],
            depth,
            viewport: [1920.0, 1080.0],
        }
    }

    /// Reversed infinite (near 0.1), reversed finite (0.1 to 1000), standard finite (0.1 to 1000).
    const DEPTHS: [[f32; 2]; 3] = [[0.0, 0.1], [-1.0001e-4, 0.1], [-1.0001, -0.10001]];

    #[test]
    fn the_matrix_lands_where_the_cameras_say() {
        for depth in DEPTHS {
            let this = camera([12.0, 3.5, -24.0], 0.3, depth);
            let others = [
                camera([12.0, 3.5, -24.0], 0.3, depth),
                camera([12.6, 3.6, -24.4], 0.32, depth),
                camera([11.0, 2.5, -25.5], 0.25, depth),
            ];
            for other in others {
                let m = reprojection(&this, &other).expect("a matrix");
                for (p, d) in [([0.5, 0.5], 0.5), ([0.1, 0.8], 0.05), ([0.9, 0.2], 0.9), ([0.3, 0.6], 0.2)] {
                    let want = reference(&this, &other, p, d);
                    let got = apply(&m, p, d);
                    match (want, got) {
                        (Some(w), Some(g)) => {
                            // (Off the picture too: a share of how far, as both are f32.)
                            let tol = |x: f32| 2e-4 * x.abs().max(1.0);
                            assert!((w[0] - g[0]).abs() < tol(w[0]) && (w[1] - g[1]).abs() < tol(w[1]), "{depth:?} {p:?} {d}: {w:?} vs {g:?}")
                        }
                        (None, None) => {}
                        _ => panic!("{depth:?} {p:?} {d}: reference {want:?}, matrix {got:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn the_same_camera_moves_nothing() {
        for depth in DEPTHS {
            let c = camera([10.0, 2.0, -5.0], 1.1, depth);
            let m = reprojection(&c, &c).unwrap();
            for p in [[0.25, 0.75], [0.5, 0.5], [0.99, 0.01]] {
                let q = apply(&m, p, 0.4).unwrap();
                assert!((q[0] - p[0]).abs() < 1e-5 && (q[1] - p[1]).abs() < 1e-5, "{depth:?} {p:?} -> {q:?}");
            }
        }
    }

    /// The sky of a reversed infinite projection (depth 0) moves with the camera's turn alone, however far
    /// the camera went; a point behind the other camera is refused.
    #[test]
    fn the_sky_turns_and_what_is_behind_is_refused() {
        let this = camera([0.0, 0.0, 0.0], 0.0, [0.0, 0.1]);
        let moved = camera([500.0, 0.0, 0.0], 0.0, [0.0, 0.1]);
        let q = apply(&reprojection(&this, &moved).unwrap(), [0.3, 0.4], 0.0).unwrap();
        assert!((q[0] - 0.3).abs() < 1e-5 && (q[1] - 0.4).abs() < 1e-5, "{q:?}");
        let turned = camera([0.0, 0.0, 0.0], 0.1, [0.0, 0.1]);
        let q = apply(&reprojection(&this, &turned).unwrap(), [0.5, 0.5], 0.0).unwrap();
        assert!(q[0] > 0.5 + 0.01, "the camera turned left: the sky ahead goes right in its picture {q:?}");
        // (A point 1 ahead of `this`; the other camera 5 ahead of it, looking the same way.)
        let ahead = camera([0.0, 0.0, -5.0], 0.0, [0.0, 0.1]);
        assert_eq!(apply(&reprojection(&this, &ahead).unwrap(), [0.5, 0.5], 0.1), None);
    }

    /// The title's camera stands still for one real frame (or catches up two): slides 0-1 (the gap path along
    /// N−1 → N) and slide 2 (N → N+1) used to move along different spans, so the shown pictures held, jumped or
    /// went back. In even mode an uneven step takes N+1's camera, and every shown picture of the cycle steps the
    /// same way; steady steps stay the gap frame (none), and so does a frame whose N+1 camera is not known.
    #[test]
    fn an_uneven_camera_step_slides_on_n1s_camera() {
        const D: f32 = 0.1;
        let c = |x: f32| camera([x * D, 0.0, 0.0], 0.0, [0.0, 0.1]);
        // 1) The choice.
        assert!(pick(Slide1::Even, Some(&c(0.0)), Some(&c(0.0)), Some(&c(2.0))).is_some(), "N stood still: N+1's camera");
        assert!(pick(Slide1::Even, Some(&c(0.0)), Some(&c(-1.0)), Some(&c(1.0))).is_none(), "steady: the gap frame");
        assert!(pick(Slide1::Even, Some(&c(0.0)), Some(&c(0.0)), None).is_none(), "no N+1 camera: the gap frame");
        assert!(pick(Slide1::Even, Some(&c(0.0)), Some(&c(0.0)), Some(&c(0.0))).is_none(), "no motion at all: steady");
        assert!(pick(Slide1::Gap, Some(&c(0.0)), Some(&c(0.0)), Some(&c(2.0))).is_none(), "gap mode is as it was");
        assert!(pick(Slide1::Camera, Some(&c(0.0)), Some(&c(-1.0)), Some(&c(1.0))).is_some(), "camera mode is as it was");
        // 2) The timeline of one ground point: real N (a = 0), slides 0 and 1 (a = 0.25, 0.5, slide 1's path), slide 2
        // (a = 0.75, N+1's motion) and real N+1 (a = 1).
        let (p, depth) = ([0.5f32, 0.65], 0.2);
        let shown = |mode: Slide1, last: f32, this: f32, next: f32| -> [f32; 5] {
            let (l, t, x) = (c(last), c(this), c(next));
            let landing = apply(&reprojection(&t, &x).unwrap(), p, depth).unwrap()[0];
            // (The gap frame carries N on along N's own motion: from where the point was in N−1 to where it is.)
            let was = apply(&reprojection(&t, &l).unwrap(), p, depth).unwrap()[0];
            let slide1 = |a: f32| match pick(mode, Some(&t), Some(&l), Some(&x)) {
                Some(o) => p[0] + a * (apply(&o.next, p, depth).unwrap()[0] - p[0]),
                None => p[0] + a * (p[0] - was),
            };
            let next = |a: f32| p[0] + a * (landing - p[0]);
            [p[0], slide1(0.25), slide1(0.5), next(0.75), next(1.0)]
        };
        let even = |x: [f32; 5]| {
            let steps: [f32; 4] = std::array::from_fn(|i| x[i + 1] - x[i]);
            let mean = steps.iter().sum::<f32>() / 4.0;
            if mean.abs() < 1e-6 {
                return steps.iter().all(|s| s.abs() < 1e-6);
            }
            steps.iter().all(|s| s * mean > 0.0 && (0.5..=1.5).contains(&(s / mean)))
        };
        // (N stood still and N+1 caught up two steps; N+1 will stand still; a double step, then a normal one.)
        let cycles = [(0.0, 0.0, 2.0), (-1.0, 0.0, 0.0), (-2.0, 0.0, 1.0)];
        for (last, this, next) in cycles {
            let x = shown(Slide1::Even, last, this, next);
            assert!(even(x), "even mode {last} {this} {next}: {x:?}");
            assert!(!even(shown(Slide1::Gap, last, this, next)), "gap mode held or went back here {last} {this} {next}");
        }
        // A steady cycle is the same picture either way.
        assert_eq!(shown(Slide1::Even, -1.0, 0.0, 1.0), shown(Slide1::Gap, -1.0, 0.0, 1.0));
        assert!(even(shown(Slide1::Gap, -1.0, 0.0, 1.0)));
    }

    /// Even mode's counts: an uneven step whose N+1 matrices did not form, or whose N / N−1 camera is missing, is
    /// not counted steady; without N+1's camera the step before decides.
    #[test]
    fn even_mode_counts_each_case() {
        const D: f32 = 0.1;
        let c = |x: f32| camera([x * D, 0.0, 0.0], 0.0, [0.0, 0.1]);
        let case = |picked, t: Option<f32>, l: Option<f32>, x: Option<f32>, b: Option<f32>| {
            let [t, l, x, b] = [t, l, x, b].map(|v| v.map(c));
            even_case(picked, t.as_ref(), l.as_ref(), x.as_ref(), b.as_ref())
        };
        let is = |taken, next_known| EvenCase { taken, next_known };
        assert_eq!(case(true, Some(0.0), Some(0.0), Some(2.0), None), is(EvenTaken::Used, true));
        assert_eq!(case(false, Some(0.0), Some(-1.0), Some(1.0), None), is(EvenTaken::Steady, true));
        assert_eq!(case(false, Some(0.0), Some(0.0), Some(2.0), None), is(EvenTaken::Uneven, true), "uneven, no matrix");
        assert_eq!(case(false, None, Some(0.0), Some(2.0), None), is(EvenTaken::Uneven, true), "N's camera missing");
        assert_eq!(case(false, Some(0.0), Some(0.0), None, Some(-1.0)), is(EvenTaken::Uneven, false), "no N+1: the step before");
        assert_eq!(case(false, Some(0.0), Some(-1.0), None, Some(-2.0)), is(EvenTaken::Steady, false));
        // (What pick gives is what is counted as used.)
        let (t, l, x) = (c(0.0), c(0.0), c(2.0));
        assert!(pick(Slide1::Even, Some(&t), Some(&l), Some(&x)).is_some());
    }

    /// Two steps are uneven past 1.5x in distance or in turn, the larger past its floor.
    #[test]
    fn uneven_steps_need_a_ratio_and_a_floor() {
        assert!(uneven((0.0, 0.0), (0.2, 0.0)));
        assert!(uneven((0.1, 0.0), (0.2, 0.0)));
        assert!(!uneven((0.1, 0.0), (0.14, 0.0)));
        assert!(!uneven((0.0, 0.0), (0.005, 0.01)), "creeping: under both floors");
        assert!(uneven((0.1, 0.0), (0.1, 1.0)), "the same distance but a turn begun");
        assert!(!uneven((0.0, 0.0), (0.0, 0.0)));
        assert!(!uneven((f32::NAN, 0.0), (0.0, 0.0)));
    }

    #[test]
    fn no_projection_no_matrix() {
        let good = camera([0.0; 3], 0.0, [0.0, 0.1]);
        assert!(reprojection(&camera([0.0; 3], 0.0, [0.0, 0.0]), &good).is_none());
        let mut flat = good;
        flat.scale = [0.0, 1.0];
        assert!(reprojection(&good, &flat).is_none());
        assert!(override_of(&good, &good, &flat).is_none());
        let o = override_of(&good, &good, &good).unwrap();
        assert_eq!(o.next, o.last);
    }
}
