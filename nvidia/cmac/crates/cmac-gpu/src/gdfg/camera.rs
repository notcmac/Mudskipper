//! GDFG's camera: the title's camera of a frame as its velocity pass drew with it (Mudskipper's AMD engine,
//! `fgcamera.rs`), which the passes use to move what only the camera moved (the shaders' `Cams`, b1).
//!
//! The velocity pass's camera is ported into cmac by its own lane (`crate::fgcamera`, a draw hook on the
//! velocity pass). Until that is merged, [`take`] reads none, and GDFG's passes run as the AMD engine's do
//! without a camera (`MUD_FRAMEGEN_CAMERA=0` there): the motion from the game's vectors alone. Once merged,
//! [`Camera`] becomes `crate::fgcamera::Camera` and [`take`] calls `crate::fgcamera::take` (both have the AMD
//! engine's shape, so nothing else here changes).

/// A camera read from a velocity pass (the AMD engine's `fgcamera::Camera`, its fields as there).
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
    /// The projection's depth terms: a view point at z (negative ahead) has the depth (z a + b) / -z.
    pub(crate) depth: [f32; 2],
}

impl Camera {
    /// The camera as six vectors of four for a shader: right, up and back (each with a fourth 0), the position
    /// and 1, the scales (x, y) and the offset (x, y), the depth terms and two 0.
    pub(crate) fn words(&self) -> [f32; 24] {
        let [r, u, b, p] = [self.right, self.up, self.back, self.position];
        [
            r[0], r[1], r[2], 0.0, u[0], u[1], u[2], 0.0, b[0], b[1], b[2], 0.0, p[0], p[1], p[2], 1.0, self.scale[0], self.scale[1],
            self.offset[0], self.offset[1], self.depth[0], self.depth[1], 0.0, 0.0,
        ]
    }
}

/// The camera the velocity pass drew the frame of an upscaling of `render` with `jitter` with, if read (none
/// until the velocity-pass hook is merged).
pub(crate) fn take(_render: [u32; 2], _jitter: [f32; 2]) -> Option<Camera> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_the_amd_engines_layout() {
        let c = Camera {
            position: [1.0, 2.0, 3.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            back: [0.0, 0.0, 1.0],
            scale: [1.5, 2.0],
            offset: [0.01, -0.02],
            depth: [0.0, 0.1],
        };
        let w = c.words();
        assert_eq!(&w[12..16], &[1.0, 2.0, 3.0, 1.0]);
        assert_eq!(&w[16..22], &[1.5, 2.0, 0.01, -0.02, 0.0, 0.1]);
    }
}
