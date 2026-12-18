//! The gameplay camera's field of view, build 1.0.2.1 only: F1's four
//! `fov_*` rows (third and first person, on foot and in a vehicle;
//! `mudskipper_gpu::title_options`).
//!
//! Ported 2026-12-18 from the NVIDIA engine's `cmac-hle` `fov.rs` (the
//! owner: the same F1 menu on both engines), which has it from LarpCity
//! (larpcity/larp, GPL-3.0-or-later). The title keeps the frame of the
//! camera it renders (matrix, then at `+0x50` the vertical field of view in
//! degrees, near and far), copies it each tick and makes the main viewport
//! from the copy. The one call that does that is redirected and the copy's
//! field of view widened: the projection, culling and the upscaler's camera
//! all follow from the viewport, and the title's own frame is not written,
//! so nothing compounds. Cutscenes and cinematic cameras are left alone.
//!
//! A value chosen is the horizontal field of view at 16:9 that the title's
//! normal view ([`TITLE_VERTICAL`]) becomes; other views are changed by the
//! same factor on the tangent of the half angle, less the more the title has
//! zoomed in (none from [`ZOOM_VERTICAL`] down, a weapon's scope).
//! `MUD_FOV=0` places no hook (the rows then say so).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use mudskipper_loader::callhook::{self, Regs};

use crate::vehicle;

/// The first 16 hex digits of build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";

/// `0x144a24896: call 0x140874e80`, the viewport made from a camera frame
/// (`rcx` the viewport, `rdx` the frame).
const VIEWPORT_CALL_SITE: usize = 0x04a2_4896;
const VIEWPORT_FROM_FRAME: usize = 0x0087_4e80;
/// The vertical field of view in a camera frame, degrees (`f32`).
const FRAME_FOV: usize = 0x50;

/// The title's normal gameplay field of view, vertical degrees (third person
/// on foot, 49.6 read in play).
const TITLE_VERTICAL: f32 = 50.0;
/// At and below this the title is zoomed in: not changed.
const ZOOM_VERTICAL: f32 = 20.0;
/// No view is made wider than this, vertical degrees.
const WIDEST_VERTICAL: f32 = 130.0;
/// The time constant of the change from one view's factor to another's.
const EASE_SECONDS: f32 = 0.15;

/// The views, by their place in `title_options::fov`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    ThirdOnFoot = 0,
    ThirdVehicle = 1,
    FirstOnFoot = 2,
    FirstVehicle = 3,
}

/// Whether the hook is to be placed (`MUD_FOV`, on unless `0`).
pub fn wanted() -> bool {
    std::env::var_os("MUD_FOV").is_none_or(|v| v != "0")
}

/// The factor on the tangent of the half angle that makes the title's
/// normal view `horizontal` degrees wide at 16:9 (70 to 120).
fn factor_of(horizontal: Option<f32>) -> f32 {
    let Some(horizontal) = horizontal.filter(|h| (70.0..=120.0).contains(h)) else {
        return 1.0;
    };
    let wanted = (horizontal.to_radians() / 2.0).tan() * 9.0 / 16.0;
    wanted / (TITLE_VERTICAL.to_radians() / 2.0).tan()
}

/// `fov` changed by `factor`, a scoped view kept.
fn widened(fov: f32, factor: f32) -> f32 {
    if factor == 1.0 || !(1.0..WIDEST_VERTICAL).contains(&fov) {
        return fov;
    }
    let weight = ((fov - ZOOM_VERTICAL) / (TITLE_VERTICAL - ZOOM_VERTICAL)).clamp(0.0, 1.0);
    if weight == 0.0 {
        return fov;
    }
    let factor = 1.0 + (factor - 1.0) * weight;
    let wide = 2.0 * ((fov.to_radians() / 2.0).tan() * factor).atan();
    wide.to_degrees().min(WIDEST_VERTICAL)
}

fn view_of(first_person: bool, in_vehicle: bool) -> View {
    match (first_person, in_vehicle) {
        (false, false) => View::ThirdOnFoot,
        (false, true) => View::ThirdVehicle,
        (true, false) => View::FirstOnFoot,
        (true, true) => View::FirstVehicle,
    }
}

struct Eased {
    /// The view in play last seen, held while a menu or pause is up.
    view: Option<View>,
    factor: f32,
    at: Option<Instant>,
}

impl Eased {
    /// The factor for this tick: eased from one view to another, at once
    /// into and out of a camera that is not ours (a cut).
    fn step(&mut self, view: Option<View>, wanted: f32, seconds: f32) -> f32 {
        let cut = self.view.is_none() || view.is_none();
        self.view = view;
        let part = if cut { 1.0 } else { 1.0 - (-seconds / EASE_SECONDS).exp() };
        self.factor += (wanted - self.factor) * part;
        if (self.factor - wanted).abs() < 0.001 {
            self.factor = wanted;
        }
        self.factor
    }
}

static EASED: Mutex<Eased> = Mutex::new(Eased { view: None, factor: 1.0, at: None });
/// The factor has settled at the title's own view.
static SETTLED: AtomicBool = AtomicBool::new(true);

fn any_chosen() -> bool {
    (0..4).any(|v| mudskipper_gpu::title_options::fov(v).is_some())
}

/// The view the title renders now; `None` for a cutscene or cinematic
/// camera.
fn current_view(held: Option<View>) -> Option<View> {
    if !vehicle::playing() {
        return held;
    }
    if vehicle::is_cinematic_camera_active() {
        return None;
    }
    Some(view_of(mudskipper_gpu::firstperson::on(), vehicle::in_vehicle()))
}

fn adjusted(fov: f32) -> f32 {
    let mut eased = EASED.lock().unwrap_or_else(PoisonError::into_inner);
    let view = current_view(eased.view);
    let wanted = view.map_or(1.0, |v| factor_of(mudskipper_gpu::title_options::fov(v as usize)));
    let now = Instant::now();
    let seconds = eased.at.replace(now).map_or(0.0, |was| now.duration_since(was).as_secs_f32());
    let factor = eased.step(view, wanted, seconds);
    if factor == 1.0 {
        eased.at = None;
        SETTLED.store(true, Ordering::Release);
    } else {
        SETTLED.store(false, Ordering::Release);
    }
    widened(fov, factor)
}

/// Before the viewport is made: the camera frame's field of view changed.
unsafe extern "C" fn making_viewport(regs: *mut Regs) {
    // Nothing chosen and the factor at the title's own: nothing to do.
    if SETTLED.load(Ordering::Acquire) && !any_chosen() {
        return;
    }
    // SAFETY: `callhook`'s saved registers.
    let frame = unsafe { (*regs).rdx } as usize;
    if frame == 0 {
        return;
    }
    let at = (frame + FRAME_FOV) as *mut f32;
    // SAFETY: the call's second argument, the title's copy of the camera frame.
    let fov = unsafe { at.read_unaligned() };
    if let Ok(made) = std::panic::catch_unwind(|| adjusted(fov))
        && made != fov
    {
        // SAFETY: as above.
        unsafe { at.write_unaligned(made) };
    }
}

/// Redirects the call that makes the main viewport, if the image is build
/// 1.0.2.1 (`blake3_hex`).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if !wanted() {
        return;
    }
    if !blake3_hex.to_ascii_lowercase().starts_with(BUILD_1_0_2_1) {
        tracing::info!("field of view: not for this build, the FOV rows do nothing");
        return;
    }
    // SAFETY: the caller's promise; the bytes are checked to be that call first.
    match unsafe { callhook::redirect_call(base + VIEWPORT_CALL_SITE, base + VIEWPORT_FROM_FRAME, making_viewport) } {
        Ok(()) => {
            // SAFETY: the caller's image, of the build checked above.
            unsafe { vehicle::know_image(base) };
            mudskipper_gpu::title_options::hooked(mudskipper_gpu::title_options::Hook::Fov);
            tracing::info!("field of view: hook installed (F1, the four FOV rows)");
        }
        Err(e) => tracing::warn!(error = %e, "field of view: not hooked, the FOV rows do nothing"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn horizontal_at_16_by_9(vertical: f32) -> f32 {
        (2.0 * ((vertical.to_radians() / 2.0).tan() * 16.0 / 9.0).atan()).to_degrees()
    }

    #[test]
    fn the_titles_normal_view_becomes_the_width_chosen() {
        for chosen in [70.0, 74.0, 80.0, 100.0, 120.0] {
            let made = widened(TITLE_VERTICAL, factor_of(Some(chosen)));
            assert!((horizontal_at_16_by_9(made) - chosen).abs() < 0.01, "{chosen}: {made}");
        }
    }

    #[test]
    fn the_titles_own_and_a_scope_are_kept() {
        assert_eq!(widened(TITLE_VERTICAL, factor_of(None)), TITLE_VERTICAL);
        assert_eq!(widened(TITLE_VERTICAL, factor_of(Some(60.0))), TITLE_VERTICAL);
        assert_eq!(widened(ZOOM_VERTICAL, factor_of(Some(120.0))), ZOOM_VERTICAL);
        let aiming = widened(35.0, factor_of(Some(120.0)));
        assert!(aiming > 35.0 && aiming < widened(TITLE_VERTICAL, factor_of(Some(120.0))), "{aiming}");
    }

    #[test]
    fn the_factor_eases_between_views_and_cuts_to_a_cutscene() {
        let mut eased = Eased { view: None, factor: 1.0, at: None };
        assert_eq!(eased.step(Some(View::ThirdOnFoot), 1.5, 0.0), 1.5);
        let next = eased.step(Some(View::ThirdVehicle), 2.0, 0.016);
        assert!(next > 1.5 && next < 2.0, "{next}");
        assert_eq!(eased.step(None, 1.0, 0.016), 1.0);
    }

    #[test]
    fn each_view_has_its_own_row() {
        assert_eq!(view_of(false, false), View::ThirdOnFoot);
        assert_eq!(view_of(false, true), View::ThirdVehicle);
        assert_eq!(view_of(true, false), View::FirstOnFoot);
        assert_eq!(view_of(true, true), View::FirstVehicle);
    }
}
