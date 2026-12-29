//! GDFG (game data frame generation): the title's camera for our in-between frames, read
//! from the constants of its fullscreen velocity pass. Ported from Mudskipper's AMD
//! engine on 2026-12-22, for the one engine's frame generation (lane gdfg's
//! `Generator::Gdfg` in `crate::dlssfg`).
//!
//! The velocity pass (shader `4adcfeaa24ae6450`, the content hash of
//! `crate::pipeline`, the same in both engines) fills the motion of the
//! pixels nothing moved but the camera; its constant buffer (480 bytes, the
//! second view of root table 1) holds the view rotation, its inverse (whose
//! rows are the camera's right, up and back axes in the world), the camera's
//! position and the projection's two scales, offset (the jitter) and depth
//! terms. With two frames' cameras, where a pixel's surface was in the last
//! frame follows from its depth alone ([`by_cameras`]), exactly, for
//! everything only the camera moved.
//!
//! What `crate::dlssfg::Camera` has, against this: the same extrinsics (its
//! `matrix` rows are right, up, back and position: [`Camera::to_dlssfg`]
//! makes one) plus near, far, field of view and aspect, read from the
//! title's viewport record on the thread that records the upscaler dispatch
//! (`apps/cmac` `hooks::camera`, only for builds whose records are known).
//! It has no jitter, no projection offsets or scales as the shaders used
//! them, no depth terms and no last frame's camera, so it is kept as it is
//! and this module stands beside it.
//!
//! The draw hook: `crate::draw`'s draw of one triangle, one instance, calls
//! [`draw`] while [`wanted`]. Cameras read are kept in a short line; the
//! upscaler dispatch takes the newest that matches its render size and
//! jitter ([`take`], the AMD engine's rule, which tells one frame from the
//! next); [`latest`] and [`pair`] give the newest reads without a dispatch.
//!
//! Switch: `MUD_FRAMEGEN_CAMERA` (the AMD engine's name): unset = on on an
//! AMD card, off on any other (NVIDIA stays exactly as it was); `1`/`on`
//! on any card, `0`/`off` off. Read only while frame generation is on
//! (`crate::dlssfg::generated_each`). Black box: event `fg_camera` (850),
//! the first read at once, then at most once a second.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::pipeline::host::HostPipeline;

/// The velocity pass's shader.
pub(crate) const VELOCITY: &str = "4adcfeaa24ae6450";
/// Its constant buffer's size.
const BUFFER_SIZE: u32 = 480;
/// Its constant buffer: the second view of the table (descriptors of 32 bytes).
const BUFFER_VIEW: u64 = 8 * 4;
/// Cameras kept, not yet taken.
const KEPT: usize = 16;

/// A camera read from a velocity pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub position: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub back: [f32; 3],
    /// The projection's two scales (x, y).
    pub scale: [f32; 2],
    /// The projection's offset (clip space): the jitter.
    pub offset: [f32; 2],
    /// The projection's depth terms (row 2's and row 3's third): a view
    /// point at z (negative ahead) has the depth (z a + b) / -z.
    pub depth: [f32; 2],
    /// The pass's first viewport (width, height): the render size.
    pub viewport: [f32; 2],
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
    pub(crate) fn decode(words: &[f32; 52], viewport: [f32; 2]) -> Option<Self> {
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

    /// [`Camera::decode`] of the buffer's bytes (little-endian floats).
    pub(crate) fn decode_bytes(bytes: &[u8; 52 * 4], viewport: [f32; 2]) -> Option<Self> {
        let words: [f32; 52] = std::array::from_fn(|i| f32::from_le_bytes([bytes[4 * i], bytes[4 * i + 1], bytes[4 * i + 2], bytes[4 * i + 3]]));
        Self::decode(&words, viewport)
    }

    /// Whether it is of an upscaling of `render` with `jitter` (pixels): the
    /// viewport is the render size and the projection's offset the jitter
    /// (the two may differ in sign). Pure.
    pub fn matches(&self, render: [u32; 2], jitter: [f32; 2]) -> bool {
        (0..2).all(|axis| {
            let extent = render[axis] as f32;
            let projected = self.offset[axis].abs() * extent * 0.5;
            (self.viewport[axis] - extent).abs() < 0.5 && (projected - jitter[axis].abs()).abs() < 0.015
        })
    }

    /// The jitter in pixels of the viewport (the projection's offset; the
    /// sign as the shaders have it). Pure.
    pub fn jitter_pixels(&self) -> [f32; 2] {
        [self.offset[0] * self.viewport[0] * 0.5, self.offset[1] * self.viewport[1] * 0.5]
    }

    /// The near and far planes' distances from the depth terms, nearer
    /// first; infinite for a plane at infinity (the reversed infinite
    /// projection's far). Either depth direction: the planes are where the
    /// depth is 1 (b / (1 + a)) and 0 (b / a). None when the terms make no
    /// projection (both zero, or a plane behind the camera). Pure.
    pub fn near_far(&self) -> Option<(f32, f32)> {
        let [a, b] = self.depth;
        let plane = |den: f32| if den == 0.0 { f32::INFINITY } else { b / den };
        let (one, zero) = (plane(1.0 + a), plane(a));
        if b == 0.0 || !(one > 0.0 && zero > 0.0) {
            return None;
        }
        Some(if one <= zero { (one, zero) } else { (zero, one) })
    }

    /// The vertical field of view (radians), from the y scale. Pure.
    pub fn fov_y(&self) -> f32 {
        2.0 * (1.0 / self.scale[1]).atan()
    }

    /// Width over height, from the two scales. Pure.
    pub fn aspect(&self) -> f32 {
        self.scale[1] / self.scale[0]
    }

    /// This camera as `crate::dlssfg::Camera` (rows right, up, back and
    /// position, as the title's viewport record has them), its planes and
    /// field of view from the projection (0 and 0 when the depth terms give
    /// none). Pure.
    pub fn to_dlssfg(&self) -> crate::dlssfg::Camera {
        let [r, u, b, p] = [self.right, self.up, self.back, self.position];
        let (near, far) = self.near_far().unwrap_or((0.0, 0.0));
        crate::dlssfg::Camera {
            matrix: [[r[0], r[1], r[2], 0.0], [u[0], u[1], u[2], 0.0], [b[0], b[1], b[2], 0.0], [p[0], p[1], p[2], 1.0]],
            near,
            far,
            fov_degrees: self.fov_y().to_degrees(),
            aspect: self.aspect(),
        }
    }

    /// The camera as six vectors of four for a shader (the AMD engine's
    /// `interp` `Cams`): right, up and back (each with a fourth 0), the
    /// position and 1, the scales (x, y) and the offset (x, y), the depth
    /// terms and two 0. Pure.
    pub fn words(&self) -> [f32; 24] {
        let [r, u, b, p] = [self.right, self.up, self.back, self.position];
        [
            r[0], r[1], r[2], 0.0, u[0], u[1], u[2], 0.0, b[0], b[1], b[2], 0.0, p[0], p[1], p[2], 1.0, self.scale[0], self.scale[1],
            self.offset[0], self.offset[1], self.depth[0], self.depth[1], 0.0, 0.0,
        ]
    }
}

/// `MUD_FRAMEGEN_CAMERA`'s value: unset or blank leaves the card's default
/// (on only on an AMD card); `0`/`off`/`false`/`no` off; anything else on.
fn switch_on(value: Option<&str>, amd: impl FnOnce() -> bool) -> bool {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => !(v == "0" || ["off", "false", "no"].iter().any(|o| v.eq_ignore_ascii_case(o))),
        None => amd(),
    }
}

/// Whether the camera is read at all (`MUD_FRAMEGEN_CAMERA`, read once).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var("MUD_FRAMEGEN_CAMERA").ok();
        let on = switch_on(value.as_deref(), crate::hwinfo::amd_card);
        tracing::info!(on, set = value.is_some(), "frame generation: the title's camera read from its velocity pass (MUD_FRAMEGEN_CAMERA; default on only on an AMD card)");
        on
    })
}

/// Whether draws are looked at for the camera: frame generation is on
/// and so is [`on`]. Cheap: one atomic load while frame generation is off.
#[inline]
pub(crate) fn wanted() -> bool {
    crate::dlssfg::generated_each() != 0 && on()
}

/// What happened to the cameras (the black box's `fg_camera` event).
#[derive(Default)]
struct Counts {
    /// Velocity passes whose constants made a camera.
    read: AtomicU64,
    /// Velocity passes whose constants did not (wrong size, unreadable,
    /// in a buffer the card owns, or not the layout).
    refused: AtomicU64,
    /// Dispatches that took a camera ([`take`]).
    taken: AtomicU64,
    /// Dispatches that found none that matched.
    missed: AtomicU64,
}

static COUNTS: Counts =
    Counts { read: AtomicU64::new(0), refused: AtomicU64::new(0), taken: AtomicU64::new(0), missed: AtomicU64::new(0) };

/// The cameras read and not yet taken, oldest first.
static CAMERAS: Mutex<Vec<Camera>> = Mutex::new(Vec::new());
/// The last two cameras read (last, newest): [`pair`].
static READ: Mutex<[Option<Camera>; 2]> = Mutex::new([None, None]);
/// The last two cameras taken by a dispatch (last, newest): [`taken_pair`].
static TAKEN: Mutex<[Option<Camera>; 2]> = Mutex::new([None, None]);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The black box's word: the first read at once, then at most once a
/// second (on the thread that reads or takes).
fn note(first: bool) {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static LAST_US: AtomicU64 = AtomicU64::new(0);
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1;
    let last = LAST_US.load(Relaxed);
    if !first && now.saturating_sub(last) < 1_000_000 {
        return;
    }
    if LAST_US.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    let c = &COUNTS;
    let aux = u16::from(crate::hwinfo::amd_card()) | (u16::from(first) << 1);
    mudskipper_blackbox::event_with(
        mudskipper_blackbox::EventKind::FgCamera,
        aux,
        mudskipper_blackbox::StrId::NONE,
        [c.read.load(Relaxed), c.refused.load(Relaxed), c.taken.load(Relaxed), c.missed.load(Relaxed)],
    );
}

/// A camera read from a velocity pass is kept.
fn keep(camera: Camera) {
    let first = COUNTS.read.fetch_add(1, Relaxed) == 0;
    if first {
        tracing::info!(viewport = ?camera.viewport, "frame generation: the first camera read from the velocity pass (MUD_FRAMEGEN_CAMERA)");
    }
    {
        let mut cameras = lock(&CAMERAS);
        if cameras.len() >= KEPT {
            cameras.remove(0);
        }
        cameras.push(camera);
    }
    {
        let mut read = lock(&READ);
        *read = [read[1], Some(camera)];
    }
    note(first);
}

/// A fullscreen triangle of `p` was drawn with root table 1 at `table` and
/// the first viewport `viewport` (`crate::draw`): if it is the velocity
/// pass, its camera is kept. Call only while [`wanted`].
pub(crate) fn draw(p: &HostPipeline, table: u64, viewport: [f32; 2]) {
    if !p.stages.iter().any(|s| s.shader.hash == VELOCITY) {
        return;
    }
    match read(table, viewport) {
        Some(camera) => keep(camera),
        None => {
            if COUNTS.refused.fetch_add(1, Relaxed) == 0 {
                tracing::warn!(?viewport, "frame generation: the velocity pass's constants made no camera (MUD_FRAMEGEN_CAMERA)");
            }
            note(false);
        }
    }
}

/// The camera in the velocity pass's constant buffer at `table`'s second view.
fn read(table: u64, viewport: [f32; 2]) -> Option<Camera> {
    let handle = table.checked_add(BUFFER_VIEW)?;
    let Some(crate::descriptor::View::Constant(address, size)) = crate::descriptor::view(handle) else { return None };
    let mut bytes = [0u8; 52 * 4];
    // In a buffer the card owns its bytes here are not current.
    if size != BUFFER_SIZE || crate::regions::touches_taken(address as usize, bytes.len()) {
        return None;
    }
    if !crate::host::read_into(address as *const u8, &mut bytes) {
        return None;
    }
    let camera = Camera::decode_bytes(&bytes, viewport);
    // Mud-Vision (AMD only, off by default): when the camera reached the processor.
    if let Some(c) = &camera
        && (crate::gdfg::mudvision::switches::measuring() || crate::gdfg::mudvision::on())
    {
        crate::gdfg::mudvision::camera::read_at(crate::gdfg::mudvision::camera::qpc_now(), c);
    }
    camera
}

/// The newest camera that matches an upscaling of `render` with `jitter`
/// (pixels); it and those before it are let go, and it becomes the newest
/// of [`taken_pair`]. The AMD engine's rule (its `framegen::prepare`): call
/// at the upscaler dispatch (`crate::dlssfg::dispatched`'s inputs).
pub fn take(render: [u32; 2], jitter: [f32; 2]) -> Option<Camera> {
    let found = take_from(&mut lock(&CAMERAS), render, jitter);
    match found {
        Some(camera) => {
            COUNTS.taken.fetch_add(1, Relaxed);
            let mut taken = lock(&TAKEN);
            *taken = [taken[1], Some(camera)];
        }
        None => {
            COUNTS.missed.fetch_add(1, Relaxed);
        }
    }
    note(false);
    found
}

/// [`take`]'s choice in `cameras`. Pure but for `cameras`.
fn take_from(cameras: &mut Vec<Camera>, render: [u32; 2], jitter: [f32; 2]) -> Option<Camera> {
    let at = cameras.iter().rposition(|c| c.matches(render, jitter))?;
    let camera = cameras[at];
    cameras.drain(..=at);
    Some(camera)
}

/// The newest camera read from a velocity pass, if any.
pub fn latest() -> Option<Camera> {
    lock(&READ)[1]
}

/// The last two cameras read (the one before, the newest): the last
/// frame's and this frame's where the title draws one velocity pass a frame.
pub fn pair() -> (Option<Camera>, Option<Camera>) {
    let read = lock(&READ);
    (read[0], read[1])
}

/// The last two cameras [`take`] gave (the one before, the newest): the
/// cameras of the last two upscaled frames, the AMD engine's pair.
pub fn taken_pair() -> (Option<Camera>, Option<Camera>) {
    let taken = lock(&TAKEN);
    (taken[0], taken[1])
}

/// Where a surface at `p` (shares of the picture: 0 left and top) of device
/// depth `depth` in `this` camera's picture was in the `last` camera's
/// picture, and its device depth there; `jitter`: with the projections'
/// offsets. None where it cannot be told (the sky, behind either camera).
/// The AMD engine's shaders' `by_cameras` does the same; this is its
/// reference. Pure.
pub fn by_cameras(this: &Camera, last: &Camera, p: [f32; 2], depth: f32, jitter: bool) -> Option<([f32; 2], f32)> {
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
        // Not a number, or no viewport.
        let mut w = words();
        w[3] = f32::NAN;
        assert!(Camera::decode(&w, [1920.0, 1080.0]).is_none());
        assert!(Camera::decode(&words(), [0.0, 1080.0]).is_none());
        // Axes not of unit length (the inverse still the transpose).
        let mut w = words();
        for i in [1, 4, 33, 36] {
            w[i] *= 2.0;
        }
        assert!(Camera::decode(&w, [1920.0, 1080.0]).is_none());
    }

    #[test]
    fn the_bytes_are_little_endian_floats() {
        let w = words();
        let mut bytes = [0u8; 52 * 4];
        for (i, x) in w.iter().enumerate() {
            bytes[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes());
        }
        assert_eq!(Camera::decode_bytes(&bytes, [1920.0, 1080.0]), Camera::decode(&w, [1920.0, 1080.0]));
        assert!(Camera::decode_bytes(&bytes, [1920.0, 1080.0]).is_some());
    }

    #[test]
    fn a_camera_is_of_the_upscaling_with_its_size_and_jitter() {
        let c = Camera::decode(&words(), [1920.0, 1080.0]).expect("a camera");
        assert!(c.matches([1920, 1080], [0.25, -0.375]));
        assert!(!c.matches([2560, 1440], [0.25, -0.375]), "another size");
        assert!(!c.matches([1920, 1080], [0.0, 0.0]), "another jitter");
        assert_eq!(c.jitter_pixels(), [-0.25, 0.375]);
    }

    #[test]
    fn the_newest_match_is_taken_with_those_before_it() {
        let a = Camera::decode(&words(), [1920.0, 1080.0]).expect("a camera");
        let mut b = a;
        b.position = [0.0; 3];
        let mut other = a;
        other.viewport = [2560.0, 1440.0];
        let mut cameras = vec![a, b, other];
        assert_eq!(take_from(&mut cameras, [1920, 1080], [0.25, 0.375]), Some(b), "the newest of the two that match");
        assert_eq!(cameras, vec![other], "it and those before it let go");
        assert_eq!(take_from(&mut cameras, [1920, 1080], [0.25, 0.375]), None);
        assert_eq!(cameras.len(), 1, "nothing let go without a match");
    }

    #[test]
    fn the_planes_from_the_depth_terms() {
        // Reversed, infinite: near 0.1, no far plane.
        let (near, far) = ahead([0.0; 3]).near_far().expect("planes");
        assert!((near - 0.1).abs() < 1e-6 && far.is_infinite(), "{near} {far}");
        // Reversed, finite (near 0.5, far 1000): a = n / (f - n), b = f n / (f - n).
        let (n, f) = (0.5f32, 1000.0f32);
        let mut c = ahead([0.0; 3]);
        c.depth = [n / (f - n), f * n / (f - n)];
        let (near, far) = c.near_far().expect("planes");
        assert!((near - n).abs() < 1e-4 && (far - f).abs() < 0.5, "{near} {far}");
        // Standard D3D (depth 0 near, 1 far): a = f / (n - f), b = n f / (n - f).
        c.depth = [f / (n - f), n * f / (n - f)];
        let (near, far) = c.near_far().expect("planes");
        assert!((near - n).abs() < 1e-4 && (far - f).abs() < 0.5, "{near} {far}");
        // No terms (the test layout above): none.
        assert!(Camera::decode(&words(), [1920.0, 1080.0]).unwrap().near_far().is_none());
    }

    #[test]
    fn the_dlssfg_camera_has_the_same_axes_and_the_projection() {
        let c = ahead([5.0, 2.0, -3.0]);
        let d = c.to_dlssfg();
        assert_eq!(d.matrix, [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [5.0, 2.0, -3.0, 1.0]]);
        assert!((d.near - 0.1).abs() < 1e-6 && d.far.is_infinite());
        assert!((d.aspect - 16.0 / 9.0).abs() < 1e-6);
        // scale y 16/9: tan(fov/2) = 9/16.
        assert!((d.fov_degrees - 2.0 * (9.0f32 / 16.0).atan().to_degrees()).abs() < 1e-4, "{}", d.fov_degrees);
    }

    #[test]
    fn the_switch_is_on_by_default_only_on_an_amd_card() {
        assert!(switch_on(None, || true));
        assert!(!switch_on(None, || false));
        assert!(!switch_on(Some(" "), || false));
        assert!(switch_on(Some("1"), || panic!("not asked")));
        assert!(!switch_on(Some(" OFF "), || true));
        assert!(!switch_on(Some("0"), || true));
        assert!(!switch_on(Some("no"), || true));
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
        let (this, last) = (ahead([0.0, 0.0, 0.0]), ahead([0.0, 0.0, 1.0]));
        let (q, d) = by_cameras(&this, &last, [0.5, 0.5], 0.05, false).expect("in front");
        assert!((q[0] - 0.5).abs() < 1e-6 && (q[1] - 0.5).abs() < 1e-6);
        assert!((d - 0.1 / 3.0).abs() < 1e-6, "{d}");
        let (q, _) = by_cameras(&this, &last, [0.75, 0.5], 0.05, false).expect("in front");
        assert!(q[0] > 0.5 && q[0] < 0.75, "{q:?}");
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
        assert!(((q[0] - 0.5) * 1920.0 - 1.0).abs() < 1e-3, "{q:?}");
    }
}
