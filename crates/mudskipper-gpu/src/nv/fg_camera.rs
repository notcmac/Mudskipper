//! NVIDIA only: the title's camera for DLSS frame generation
//! ([`super::dlssg`]), read from the constants of its fullscreen velocity
//! pass (shader `4adcfeaa24ae6450`): the view rotation, its inverse and the
//! camera's position, which the upscaler's dispatch does not carry.
//!
//! Ported on 2026-12-05 from the Darner tree (`nvidia_support_and_lighting`,
//! `crates/darner-gpu/src/streamline/fsr/camera.rs` and
//! `draw.rs` `record_framegen_camera`), itself "ported from
//! Marvisak/VIctory PR #2751", GPL-3.0-or-later. Darner keeps the samples by
//! host list in submission order; here the samples go to one short line,
//! and the upscaler dispatch takes the newest that matches it: the render
//! size is the velocity pass's viewport and the jitter its projection's
//! offset (Darner's `matches`), which tells one frame from the next. The
//! velocity pass of a frame is recorded before its upscaling.
//!
//! What it gives is CNF's camera (`crates/larp-gpu/src/dlssfg.rs`
//! `Camera`): rows right, up, back and position; CNF reads it through a hook
//! of the title's viewport record, which this tree has not.

use std::sync::Mutex;

use crate::pipeline::host::HostPipeline;

/// The velocity pass's shader.
const VELOCITY: &str = "4adcfeaa24ae6450";
/// Its constant buffer's size.
const BUFFER_SIZE: u32 = 480;
/// Samples kept.
const KEPT: usize = 16;

/// A camera read from a velocity pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sample {
    pub(crate) position: [f32; 3],
    pub(crate) right: [f32; 3],
    pub(crate) up: [f32; 3],
    pub(crate) back: [f32; 3],
    /// The projection's two scales (x, y): aspect = y / x.
    pub(crate) scale: [f32; 2],
    viewport: [f32; 2],
    projection_offset: [f32; 2],
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

fn vec3(words: &[f32; 52], at: usize) -> [f32; 3] {
    [words[at], words[at + 1], words[at + 2]]
}

impl Sample {
    /// Darner's `Sample::decode`.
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
        // The buffer contains view rotation and its inverse. World-space
        // camera axes are the rows of the inverse.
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
            viewport,
            projection_offset: [words[24], words[25]],
        })
    }

    /// Darner's `matches`: the viewport is the render size and the
    /// projection's offset the jitter (clip space against pixels; the two
    /// paths may use different signs).
    fn matches(&self, render: [u32; 2], jitter: [f32; 2]) -> bool {
        (0..2).all(|axis| {
            let extent = render[axis] as f32;
            let projected = self.projection_offset[axis].abs() * extent * 0.5;
            (self.viewport[axis] - extent).abs() < 0.5 && (projected - jitter[axis].abs()).abs() < 0.015
        })
    }
}

static SAMPLES: Mutex<Vec<Sample>> = Mutex::new(Vec::new());

/// A fullscreen triangle of `p` was drawn with root table 1 at `table` and
/// the first viewport `viewport`: if it is the velocity pass, its camera is
/// kept.
pub(crate) fn draw(p: &HostPipeline, table: u64, viewport: [f32; 2]) {
    if !p.stages.iter().any(|s| s.shader.hash == VELOCITY) {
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
    let Some(sample) = Sample::decode(&words, viewport) else { return };
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| tracing::info!(?viewport, "DLSS frame generation: the first camera read from the velocity pass"));
    let mut samples = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    if samples.len() >= KEPT {
        samples.remove(0);
    }
    samples.push(sample);
}

/// The newest camera that matches an upscaling of `render` with `jitter`;
/// it and those before it are let go.
pub(crate) fn take(render: [u32; 2], jitter: [f32; 2]) -> Option<Sample> {
    let mut samples = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    let at = samples.iter().rposition(|s| s.matches(render, jitter))?;
    let sample = samples[at];
    samples.drain(..=at);
    Some(sample)
}

/// Whether cameras are read: DLSS frame generation in place of
/// Mudskipper's own.
pub(crate) fn wanted() -> bool {
    super::dlssg::in_place()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn decodes_world_axes_and_rejects_non_inverse_matrices() {
        let mut words = words();
        let sample = Sample::decode(&words, [1920.0, 1080.0]).unwrap();
        assert_eq!(sample.position, [20.0, 40.0, -10.0]);
        assert_eq!(sample.right, [0.0, 1.0, 0.0]);
        assert_eq!(sample.up, [-1.0, 0.0, 0.0]);
        assert_eq!(sample.back, [0.0, 0.0, 1.0]);
        words[4] = -1.0;
        assert!(Sample::decode(&words, [1920.0, 1080.0]).is_none());
    }

    #[test]
    fn the_newest_match_is_taken() {
        let sample = Sample::decode(&words(), [1920.0, 1080.0]).unwrap();
        assert!(sample.matches([1920, 1080], [0.25, -0.375]));
        assert!(!sample.matches([2560, 1440], [0.25, -0.375]));
        assert!(!sample.matches([1920, 1080], [0.0, 0.0]));
    }
}
