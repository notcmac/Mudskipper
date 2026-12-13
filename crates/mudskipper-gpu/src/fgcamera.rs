//! GDFG (game data frame generation): the title's camera for our in-between
//! frames (`MUD_FRAMEGEN_CAMERA`, on unless `0`; 2026-12-12, the user's
//! "use more of what the game already has"), read from the constants of its
//! fullscreen velocity pass, as `crate::nv::fg_camera` reads them for DLSS
//! frame generation on NVIDIA cards (the same layout, kept apart here: the
//! NVIDIA side is not changed for the AMD one).
//!
//! The velocity pass (shader `4adcfeaa24ae6450`) fills the motion of the
//! pixels nothing moved but the camera; its constant buffer (480 bytes)
//! holds the view rotation, its inverse (whose rows are the camera's right,
//! up and back axes in the world), the camera's position and the
//! projection's two scales and offset (the jitter). One is kept per frame
//! by the upscaler's render size and jitter ([`take`]), which the stash of
//! the game's motion is made with (`crate::interp`'s prepare pass): with
//! two frames' cameras, where a pixel's surface is in the last frame follows
//! from its depth alone, exactly, for everything only the camera moved.

use std::sync::{Mutex, OnceLock};

use crate::pipeline::host::HostPipeline;

/// The velocity pass's shader.
const VELOCITY: &str = "4adcfeaa24ae6450";
/// Its constant buffer's size.
const BUFFER_SIZE: u32 = 480;
/// Cameras kept, not yet taken.
const KEPT: usize = 16;

/// A camera read from a velocity pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Camera {
    pub(crate) position: [f32; 3],
    pub(crate) right: [f32; 3],
    pub(crate) up: [f32; 3],
    pub(crate) back: [f32; 3],
    /// The projection's two scales (x, y).
    pub(crate) scale: [f32; 2],
    /// The projection's offset (clip space): the jitter.
    pub(crate) offset: [f32; 2],
    /// The projection's depth terms (row 2's and row 3's third): a view
    /// point at z (negative ahead) has the depth (z a + b) / -z.
    pub(crate) depth: [f32; 2],
    viewport: [f32; 2],
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn vec3(words: &[f32; 52], at: usize) -> [f32; 3] {
    [words[at], words[at + 1], words[at + 2]]
}

impl Camera {
    /// The camera in the velocity pass's constants `words`, drawn with
    /// `viewport`: none unless the layout holds (a projection, the rotation
    /// and its inverse each other's transpose, orthonormal). Pure.
    fn decode(words: &[f32; 52], viewport: [f32; 2]) -> Option<Self> {
        if !words.iter().all(|x| x.is_finite())
            || !viewport.iter().all(|&x| x.is_finite() && x > 0.0)
            || words[16] <= 0.0
            || words[21] <= 0.0
            || words[27] != -1.0
            || words[31] != 0.0
            || words[51] != 1.0
        {
            return None;
        }
        let axes = [vec3(words, 32), vec3(words, 36), vec3(words, 40)];
        for (i, axis) in axes.iter().enumerate() {
            for (j, other) in axes.iter().enumerate() {
                let expected = if i == j { 1.0 } else { 0.0 };
                if (dot(*axis, *other) - expected).abs() > 0.001 || (axis[j] - words[j * 4 + i]).abs() > 0.001 {
                    return None;
                }
            }
        }
        Some(Self {
            position: vec3(words, 48),
            right: axes[0],
            up: axes[1],
            back: axes[2],
            scale: [words[16], words[21]],
            offset: [words[24], words[25]],
            depth: [words[26], words[30]],
            viewport,
        })
    }

    /// Whether it is of an upscaling of `render` with `jitter` (pixels): the
    /// viewport is the render size and the projection's offset the jitter
    /// (the two may differ in sign). Pure.
    fn matches(&self, render: [u32; 2], jitter: [f32; 2]) -> bool {
        (0..2).all(|axis| {
            let extent = render[axis] as f32;
            let projected = self.offset[axis].abs() * extent * 0.5;
            (self.viewport[axis] - extent).abs() < 0.5 && (projected - jitter[axis].abs()).abs() < 0.015
        })
    }

    /// The camera as six vectors of four for a shader (`crate::interp`'s
    /// `Cams`): right, up and back (each with a fourth 0), the position and 1,
    /// the scales (x, y) and the offset (x, y), the depth terms and two 0.
    pub(crate) fn words(&self) -> [f32; 24] {
        let [r, u, b, p] = [self.right, self.up, self.back, self.position];
        [
            r[0], r[1], r[2], 0.0, u[0], u[1], u[2], 0.0, b[0], b[1], b[2], 0.0, p[0], p[1], p[2], 1.0, self.scale[0], self.scale[1],
            self.offset[0], self.offset[1], self.depth[0], self.depth[1], 0.0, 0.0,
        ]
    }
}

/// Whether the camera is read and used (`MUD_FRAMEGEN_CAMERA`, on unless
/// `0` or `off`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !matches!(std::env::var("MUD_FRAMEGEN_CAMERA").ok().as_deref().map(str::trim), Some("0" | "off"));
        tracing::info!(on, "frame generation: the title's camera read from its velocity pass (MUD_FRAMEGEN_CAMERA)");
        on
    })
}

static CAMERAS: Mutex<Vec<Camera>> = Mutex::new(Vec::new());

/// A fullscreen triangle of `p` was drawn with root table 1 at `table` and
/// the first viewport `viewport` (`crate::draw`): if it is the velocity
/// pass, its camera is kept.
pub(crate) fn draw(p: &HostPipeline, table: u64, viewport: [f32; 2]) {
    if !on() || !p.stages.iter().any(|s| s.shader.hash == VELOCITY) {
        return;
    }
    let Some(handle) = table.checked_add(8 * 4) else { return };
    let Some(crate::descriptor::View::Constant(address, size)) = crate::descriptor::view(handle) else { return };
    if size != BUFFER_SIZE {
        return;
    }
    let mut bytes = [0u8; 52 * 4];
    if !crate::host::read_into(address as *const u8, &mut bytes) {
        return;
    }
    let words: [f32; 52] = std::array::from_fn(|i| f32::from_le_bytes([bytes[4 * i], bytes[4 * i + 1], bytes[4 * i + 2], bytes[4 * i + 3]]));
    let Some(camera) = Camera::decode(&words, viewport) else { return };
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(?viewport, "frame generation: the first camera read from the velocity pass (MUD_FRAMEGEN_CAMERA)"));
    let mut cameras = CAMERAS.lock().unwrap_or_else(|e| e.into_inner());
    if cameras.len() >= KEPT {
        cameras.remove(0);
    }
    cameras.push(camera);
}

/// The newest camera that matches an upscaling of `render` with `jitter`;
/// it and those before it are let go.
pub(crate) fn take(render: [u32; 2], jitter: [f32; 2]) -> Option<Camera> {
    let mut cameras = CAMERAS.lock().unwrap_or_else(|e| e.into_inner());
    let at = cameras.iter().rposition(|c| c.matches(render, jitter))?;
    let camera = cameras[at];
    cameras.drain(..=at);
    Some(camera)
}

/// Where a surface at `p` (shares of the picture: 0 left and top) of device
/// depth `depth` in `this` camera's picture was in the `last` camera's
/// picture, and its device depth there; `jitter`: with the projections'
/// offsets. None where it cannot be told (the sky, behind either camera).
/// The shaders' `by_cameras` (`crate::interp`) does the same; this is its
/// reference for the tests. Pure.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn by_cameras(this: &Camera, last: &Camera, p: [f32; 2], depth: f32, jitter: bool) -> Option<([f32; 2], f32)> {
    let j = if jitter { 1.0 } else { 0.0 };
    let den = depth + this.depth[0];
    if den.abs() < 1e-12 {
        return None;
    }
    let z = -this.depth[1] / den;
    if z >= 0.0 || !z.is_finite() {
        return None;
    }
    let ndc = [p[0] * 2.0 - 1.0, 1.0 - p[1] * 2.0];
    let v = [-z * (ndc[0] + j * this.offset[0]) / this.scale[0], -z * (ndc[1] + j * this.offset[1]) / this.scale[1], z];
    let w: [f32; 3] = std::array::from_fn(|i| this.position[i] + v[0] * this.right[i] + v[1] * this.up[i] + v[2] * this.back[i]);
    let r: [f32; 3] = std::array::from_fn(|i| w[i] - last.position[i]);
    let b = [dot(r, last.right), dot(r, last.up), dot(r, last.back)];
    if b[2] >= 0.0 {
        return None;
    }
    let iw = -1.0 / b[2];
    let nb = [(b[0] * last.scale[0] + j * b[2] * last.offset[0]) * iw, (b[1] * last.scale[1] + j * b[2] * last.offset[1]) * iw];
    let d = (b[2] * last.depth[0] + last.depth[1]) * iw;
    Some(([nb[0] * 0.5 + 0.5, 0.5 - nb[1] * 0.5], d))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera at `position` looking down -z (right x, up y, back z), with
    /// an infinite reversed depth (near 0.1: depth = 0.1 / distance).
    fn ahead(position: [f32; 3]) -> Camera {
        Camera {
            position,
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            back: [0.0, 0.0, 1.0],
            scale: [1.0, 16.0 / 9.0],
            offset: [0.0, 0.0],
            depth: [0.0, 0.1],
            viewport: [1920.0, 1080.0],
        }
    }

    #[test]
    fn the_same_camera_puts_a_surface_where_it_is() {
        let c = ahead([5.0, 2.0, -3.0]);
        for (p, d) in [([0.5, 0.5], 0.05), ([0.1, 0.8], 0.01), ([0.9, 0.2], 0.4)] {
            let (q, e) = by_cameras(&c, &c, p, d, false).expect("in front");
            assert!((q[0] - p[0]).abs() < 1e-5 && (q[1] - p[1]).abs() < 1e-5, "{p:?} -> {q:?}");
            assert!((e - d).abs() < 1e-5 * d.max(1e-3), "{d} -> {e}");
        }
    }

    #[test]
    fn a_camera_moved_forward_sees_the_road_nearer_and_further_out() {
        // The last frame's camera 1 m behind this one: a point 2 m ahead (depth
        // 0.05) was 3 m ahead then, and one off the middle was nearer the
        // middle.
        let (this, last) = (ahead([0.0, 0.0, 0.0]), ahead([0.0, 0.0, 1.0]));
        let (q, d) = by_cameras(&this, &last, [0.5, 0.5], 0.05, false).expect("in front");
        assert!((q[0] - 0.5).abs() < 1e-6 && (q[1] - 0.5).abs() < 1e-6);
        assert!((d - 0.1 / 3.0).abs() < 1e-6, "{d}");
        let (q, _) = by_cameras(&this, &last, [0.75, 0.5], 0.05, false).expect("in front");
        assert!(q[0] > 0.5 && q[0] < 0.75, "{q:?}");
        // The sky (depth 0) and a point behind the last camera: not told.
        assert!(by_cameras(&this, &last, [0.5, 0.5], 0.0, false).is_none());
        let behind = ahead([0.0, 0.0, -5.0]);
        assert!(by_cameras(&this, &behind, [0.5, 0.5], 0.05, false).is_none());
    }

    #[test]
    fn the_jitter_moves_a_point_by_its_offset() {
        let mut this = ahead([0.0, 0.0, 0.0]);
        this.offset = [2.0 / 1920.0, 0.0];
        let last = ahead([0.0, 0.0, 0.0]);
        let (q, _) = by_cameras(&this, &last, [0.5, 0.5], 0.05, true).expect("in front");
        // The middle of this picture, offset by two thousandths of its clip
        // width (a pixel), is a pixel to the right in the last.
        assert!(((q[0] - 0.5) * 1920.0 - 1.0).abs() < 1e-3, "{q:?}");
    }

    /// A velocity pass's constants: a camera turned a quarter about its back
    /// axis, at (20, 40, -10), jittered.
    fn words() -> [f32; 52] {
        let mut words = [0.0; 52];
        words[..16].copy_from_slice(&[0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        words[16] = 1.2;
        words[21] = 2.0;
        words[24] = -0.5 / 1920.0;
        words[25] = 0.75 / 1080.0;
        words[27] = -1.0;
        words[32..48].copy_from_slice(&[0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        words[48..].copy_from_slice(&[20.0, 40.0, -10.0, 1.0]);
        words
    }

    #[test]
    fn the_camera_is_read_and_a_wrong_layout_refused() {
        let mut w = words();
        let c = Camera::decode(&w, [1920.0, 1080.0]).expect("a camera");
        assert_eq!((c.position, c.right, c.up, c.back), ([20.0, 40.0, -10.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
        assert_eq!(c.words()[12..16], [20.0, 40.0, -10.0, 1.0]);
        assert_eq!(c.words()[16..20], [1.2, 2.0, -0.5 / 1920.0, 0.75 / 1080.0]);
        assert_eq!(c.words()[20..], [0.0, 0.0, 0.0, 0.0], "no depth terms in this one");
        // The rotation and the inverse disagree: not this layout.
        w[4] = -1.0;
        assert!(Camera::decode(&w, [1920.0, 1080.0]).is_none());
        // No projection there.
        let mut w = words();
        w[27] = 0.0;
        assert!(Camera::decode(&w, [1920.0, 1080.0]).is_none());
    }

    #[test]
    fn a_camera_is_of_the_upscaling_with_its_size_and_jitter() {
        let c = Camera::decode(&words(), [1920.0, 1080.0]).expect("a camera");
        assert!(c.matches([1920, 1080], [0.25, -0.375]));
        assert!(!c.matches([2560, 1440], [0.25, -0.375]), "another size");
        assert!(!c.matches([1920, 1080], [0.0, 0.0]), "another jitter");
    }
}
