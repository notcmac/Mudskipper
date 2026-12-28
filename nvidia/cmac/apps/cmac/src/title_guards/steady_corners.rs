//! Small things near the player do not vanish for a picture (build 1.0.2.1).
//!
//! The title keeps things in full detail inside an area it finds from the four far corners of its view, some ten
//! thousand units away. A corner is a point of the screen taken back through the view's three matrices, all in single
//! precision. As the far plane is so much farther than the near one, what tells them apart in depth is five millionths of
//! the whole, about what single precision has left. So the corners jump by hundreds of units from one picture to the
//! next, with nothing but the jitter of the upscaler for a reason, the sides of the area swing with them, and a bottle
//! or a flower that a side goes over is gone for that picture.
//!
//! The eight calls that ask for those corners come here ([`CALLS`]). The title's function runs as before, and then the
//! far point is worked out once more, from the same matrices in double precision ([`taken_back`]). Whoever else calls
//! that function has it as it was.
//!
//! `CMAC_STEADY_CORNERS=0` leaves the title's own corners.
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};

use super::site;

/// `(view, x, y, near, far)`: where a point of the screen, in pixels, lies in the world on the near and on the far plane.
/// Its length and the sum of its bytes ([`site::compare_whole`]).
const CORNER: (usize, usize, u64) = (0x55C_A220, 964, 0x50f0_f85c_1e64_7a6c);
/// Four for a view with a lens, then four for one without.
const CALLS: [usize; 8] = [0xA1_C6C9, 0xA1_C6E6, 0xA1_C703, 0xA1_C720, 0xA1_C8AB, 0xA1_C8CD, 0xA1_C8EF, 0xA1_C914];
/// In a view, matrices of sixteen numbers for points written as rows: the world as the camera sees it, the lens, and
/// where the picture is in pixels.
const MATRICES: [usize; 3] = [0x40, 0x80, 0x200];
/// The log says how far off the title's were after so many corners, a minute or two.
const SAID_AFTER: u32 = 30_000;

type Corner = unsafe extern "system" fn(*const u8, f32, f32, *mut [f32; 4], *mut [f32; 4]);

static TITLES: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicU32 = AtomicU32::new(0);
/// The farthest off a corner was, in whole units.
static OFF: AtomicU32 = AtomicU32::new(0);

/// Four equations in four unknowns, a row each: the coefficients and what they come to. `None` where they have no answer.
fn solved(mut rows: [[f64; 5]; 4]) -> Option<[f64; 4]> {
    for k in 0..4 {
        let best = (k..4).max_by(|&a, &b| rows[a][k].abs().total_cmp(&rows[b][k].abs()))?;
        rows.swap(k, best);
        let lead = rows[k];
        if lead[k] == 0.0 || !lead[k].is_finite() {
            return None;
        }
        for (r, row) in rows.iter_mut().enumerate() {
            if r != k {
                let times = row[k] / lead[k];
                for c in k..5 {
                    row[c] -= times * lead[c];
                }
            }
        }
    }
    Some(std::array::from_fn(|k| rows[k][4] / rows[k][k]))
}

/// The point of the world that the three matrices, one after the other, take to (`x`, `y`) of the far plane.
fn taken_back(matrices: &[[[f32; 4]; 4]; 3], x: f32, y: f32) -> Option<[f32; 4]> {
    // (The last matrix is undone first. A point written as a row, times a matrix: so its columns are the equations.)
    let mut point = [f64::from(x), f64::from(y), 1.0, 1.0];
    for m in matrices.iter().rev() {
        let equation = |c: usize| [f64::from(m[0][c]), f64::from(m[1][c]), f64::from(m[2][c]), f64::from(m[3][c]), point[c]];
        point = solved(std::array::from_fn(equation))?;
    }
    let world = [0, 1, 2].map(|i| (point[i] / point[3]) as f32);
    world.iter().all(|v| v.is_finite()).then_some([world[0], world[1], world[2], 1.0])
}

/// In place of the title's function at the eight calls.
unsafe extern "system" fn corner(view: *const u8, x: f32, y: f32, near: *mut [f32; 4], far: *mut [f32; 4]) {
    // SAFETY: stored before the first call is changed; the title's own function with its own arguments. Then the view it has just read, and the
    // point it has just written.
    unsafe {
        std::mem::transmute::<usize, Corner>(TITLES.load(Acquire))(view, x, y, near, far);
        let matrices = MATRICES.map(|at| view.add(at).cast::<[[f32; 4]; 4]>().read_unaligned());
        let Some(point) = taken_back(&matrices, x, y) else { return };
        let its = far.read_unaligned();
        far.write_unaligned(point);
        let off = (0..3).map(|i| (its[i] - point[i]).abs()).fold(0.0, f32::max);
        if off.is_finite() {
            OFF.fetch_max(off as u32, Relaxed);
        }
        if ASKED.fetch_add(1, Relaxed) + 1 == SAID_AFTER {
            tracing::info!("steady corners: over {SAID_AFTER} of them the title's were up to {} units off", OFF.load(Relaxed));
        }
    }
}

fn call_at(at: usize) -> [u8; 5] {
    let distance = (CORNER.0 as i32 - (at + 5) as i32).to_le_bytes();
    [0xE8, distance[0], distance[1], distance[2], distance[3]]
}

/// For the known build's image at `base`, before the title runs.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_core::switch::on_unless_off("CMAC_STEADY_CORNERS") {
        tracing::info!("steady corners: left to the title (CMAC_STEADY_CORNERS=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("steady corners: left to the title: this is another build of it");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("steady corners: small things near the player stay in every picture"),
        Err(why) => tracing::warn!("steady corners: left to the title ({why})"),
    }
}

/// All eight, or none.
///
/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: inside the image, by the contract.
    unsafe { site::compare_whole(base, CORNER.0, CORNER.1, CORNER.2) }?;
    unsafe { calls(base) }
}

/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn calls(base: usize) -> Result<(), String> {
    for at in CALLS {
        // SAFETY: inside the image, by the contract.
        if unsafe { ((base + at) as *const [u8; 5]).read() } != call_at(at) {
            return Err(format!("+{at:#x} is not the call this was written for"));
        }
    }
    TITLES.store(base + CORNER.0, Release);
    for at in CALLS {
        // SAFETY: a call of this very program, compared above, by one with the same signature.
        unsafe { cmac_loader::call_site(base + at, &call_at(at), corner as *const () as usize) }.map_err(|e| format!("+{at:#x}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    const SIZE: [f64; 2] = [2560.0, 1440.0];
    const FAR: f64 = 10_000.0;

    /// The matrices of a camera at `eye` turned by `turn`, whose picture is moved by `jitter` pixels.
    fn view(eye: [f64; 3], turn: f64, jitter: [f64; 2]) -> [[[f32; 4]; 4]; 3] {
        let (sin, cos) = turn.sin_cos();
        let axes = [[cos, sin, 0.0], [0.0, 0.0, 1.0], [sin, -cos, 0.0]];
        let mut camera = [[0.0; 4]; 4];
        for (c, axis) in axes.iter().enumerate() {
            for r in 0..3 {
                camera[r][c] = axis[r];
                camera[3][c] -= axis[r] * eye[r];
            }
        }
        camera[3][3] = 1.0;
        let (near, deep) = (0.05, FAR / (0.05 - FAR));
        let moved = [2.0 * jitter[0] / SIZE[0], 2.0 * jitter[1] / SIZE[1]];
        let lens = [[1.25, 0.0, 0.0, 0.0], [0.0, 2.2, 0.0, 0.0], [moved[0], moved[1], deep, -1.0], [0.0, 0.0, deep * near, 0.0]];
        let half = SIZE.map(|v| v / 2.0);
        let screen = [[half[0], 0.0, 0.0, 0.0], [0.0, -half[1], 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [half[0], half[1], 0.0, 1.0]];
        [camera, lens, screen].map(|m: [[f64; 4]; 4]| m.map(|row| row.map(|v| v as f32)))
    }

    /// The same in single precision, as the title has it: how far a still camera's corner goes with the jitter alone.
    fn single(m: &[[[f32; 4]; 4]; 3], x: f32, y: f32) -> [f32; 4] {
        let times = |a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]| -> [[f32; 4]; 4] {
            std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
        };
        let all = times(&times(&m[0], &m[1]), &m[2]);
        let mut rows: [[f32; 5]; 4] = std::array::from_fn(|c| [all[0][c], all[1][c], all[2][c], all[3][c], [x, y, 1.0, 1.0][c]]);
        for k in 0..4 {
            let best = (k..4).max_by(|&a, &b| rows[a][k].abs().total_cmp(&rows[b][k].abs())).unwrap();
            rows.swap(k, best);
            let lead = rows[k];
            for (r, row) in rows.iter_mut().enumerate() {
                if r != k {
                    let t = row[k] / lead[k];
                    (k..5).for_each(|c| row[c] -= t * lead[c]);
                }
            }
        }
        let p: [f32; 4] = std::array::from_fn(|k| rows[k][4] / rows[k][k]);
        [p[0] / p[3], p[1] / p[3], p[2] / p[3], 1.0]
    }

    /// How far the corners go, along an axis, while the camera stands still.
    fn swing(of: impl Fn(&[[[f32; 4]; 4]; 3], f32, f32) -> [f32; 4]) -> f32 {
        let mut most = 0.0f32;
        for turn in [0.3, 1.9, 4.4] {
            for [x, y] in [[0.0, 0.0], [2560.0, 0.0], [2560.0, 1440.0], [0.0, 1440.0]] {
                let seen = [[0.0, 0.0], [0.25, -0.17], [-0.375, 0.28], [0.125, 0.39], [-0.44, -0.06]]
                    .map(|jitter| of(&view([-3805.5, -6096.5, 12.5], turn, jitter), x, y));
                for axis in 0..3 {
                    let along = seen.map(|p| p[axis]);
                    most = most.max(along.iter().copied().fold(f32::MIN, f32::max) - along.iter().copied().fold(f32::MAX, f32::min));
                }
            }
        }
        most
    }

    #[test]
    fn a_still_cameras_corners_stand_still() {
        // (The jitter itself is worth less than a pixel, some six units that far away.)
        let ours = swing(|m, x, y| taken_back(m, x, y).unwrap());
        assert!(ours < 12.0, "{ours}");
        let its = swing(single);
        assert!(its > 4.0 * ours, "{its} and {ours}");
    }

    #[test]
    fn it_is_the_point_the_view_shows_there() {
        let m = view([120.0, -40.0, 6.0], 0.8, [0.0, 0.0]);
        let p = taken_back(&m, 1900.0, 300.0).unwrap();
        let mut q = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2]), 1.0];
        for m in m {
            q = std::array::from_fn(|c| (0..4).map(|r| q[r] * f64::from(m[r][c])).sum());
        }
        assert!((q[0] / q[3] - 1900.0).abs() < 0.01 && (q[1] / q[3] - 300.0).abs() < 0.01, "{q:?}");
        // A view that shows nothing has no such point, and the title's stays.
        assert_eq!(taken_back(&[[[0.0; 4]; 4]; 3], 1.0, 1.0), None);
        assert_eq!(taken_back(&[[[f32::NAN; 4]; 4]; 3], 1.0, 1.0), None);
    }

    #[test]
    fn all_eight_calls_come_here_or_none() {
        let filled = || {
            let image = Image::new(&[]);
            CALLS.iter().for_each(|&at| image.write(at, &call_at(at)));
            image
        };
        let image = filled();
        // SAFETY: the code of the test's own image, which nothing runs.
        unsafe { calls(image.base) }.unwrap();
        assert!(CALLS.iter().all(|&at| image.read(at, 1) == [0xE8] && image.read(at, 5) != call_at(at)));
        let image = filled();
        image.write(CALLS[7] + 2, &[0]);
        // SAFETY: as above.
        assert!(unsafe { calls(image.base) }.is_err());
        assert!(CALLS[..7].iter().all(|&at| image.read(at, 5) == call_at(at)));
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_code_is_as_known() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for at in CALLS {
            assert_eq!(site::in_file(&file, at, 5), call_at(at), "{at:#x}");
        }
        let whole = site::in_file(&file, CORNER.0, CORNER.1);
        // SAFETY: bytes of the test's own.
        unsafe { site::compare_whole(whole.as_ptr() as usize, 0, CORNER.1, CORNER.2) }.unwrap();
    }
}
