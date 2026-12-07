//! The PC FSR profile changed while the title runs
//! (`MUD_LIVE_UPSCALER=1`, off by default; from larp's `dlss.rs`
//! `ask_scale`/`resetting`/`render_frame_begins`/`render_size`, cnf-amd
//! 2026.12.05-amd-4.2, GPL-3.0-or-later).
//!
//! Without it the menu's "PC FSR upscaler" is for the next start: the
//! profile's render scale is written into the title's image before it runs
//! (`apps/mudskipper` `fsr_4k`). With it, in a run started with a profile,
//! another profile (not off) is taken where the title takes up its own
//! settings: at its frame reset, which makes the render-size targets and
//! the FidelityFX context again from the sizes it asks for anew. Three of
//! the title's functions are detoured (`apps/mudskipper` `hooks`), each
//! keeping the function as it was:
//!
//! - its FidelityFX render size: the function, then, only while a scale
//!   other than the start's is taken, that scale of the output over its
//!   results ([`render_size`]: `None` leaves the title's own);
//! - the reset's callback that sets the sizes: what is asked is taken there
//!   ([`resetting`]), so every size the reset reads is the new one and none
//!   read before it is;
//! - the render thread's posting of its frame's token, at each frame's
//!   begin: while what is asked is not what was taken, the title's own
//!   request for the reset (`g_frame_reset_request`, the byte its settings
//!   set) is raised there ([`render_frame_begins`]). The thread and the
//!   moment matter: the render thread tests the request twice at a frame's
//!   end, and only a reset found at the first runs while the update thread
//!   waits (larp's notes); raised at the frame's begin, it is there at the
//!   first.
//!
//! Off, or not hooked (another build, `MUD_FFX_SCALE`'s patch where the
//! render size begins, a run without a profile), nothing is placed and the
//! menu's choice is for the next start, as before. The FidelityFX quality
//! mode the image was given stays the start profile's (it already differs
//! from the scale for Ultra Quality, 3/4 with Quality's mode).

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::OnceLock;

/// Whether the switch asks (`MUD_LIVE_UPSCALER=1`).
pub fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUD_LIVE_UPSCALER").is_some_and(|v| v == "1"))
}

/// The start profile's scale, and what is asked and taken (each an `f32`'s
/// bits of the render size a side as a part of the output's); 0 for no
/// profile at the start.
static START: AtomicU32 = AtomicU32::new(0);
static ASKED: AtomicU32 = AtomicU32::new(0);
static TAKEN: AtomicU32 = AtomicU32::new(0);

/// The title's `g_frame_reset_request` byte, as an address; 0 until the
/// three detours are placed.
static REQUEST: AtomicUsize = AtomicUsize::new(0);

/// The render scale of a profile the menu offers (its saved name), as the
/// start's (`apps/mudskipper` `fsr_4k::FsrPreset::render_scale`).
pub fn scale_of(profile: &str) -> Option<f32> {
    match profile {
        "quality" => Some(2.0 / 3.0),
        "balanced" => Some(1.0 / 1.7),
        "performance" => Some(0.5),
        "ultra_quality" => Some(ultra_quality_scale()),
        _ => None,
    }
}

/// Ultra Quality's render scale: 0.75, or 0.77 as larp's (the ratio follows
/// the upscaler, AMD's for FSR) with `MUD_UPSCALER_RATIOS=1` (2026-12-07,
/// plan UI-7 and decision UI-D6: a picture change, off until the A/B).
pub fn ultra_quality_scale() -> f32 {
    static SCALE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *SCALE.get_or_init(|| {
        let on = std::env::var("MUD_UPSCALER_RATIOS").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("Ultra Quality renders at 0.77 of the output (MUD_UPSCALER_RATIOS=1)");
        }
        if on { 0.77 } else { 0.75 }
    })
}

/// The run started with a profile of `scale`: what is asked and taken until
/// the menu asks another.
pub fn started_with(scale: f32) {
    let bits = scale.to_bits();
    START.store(bits, Relaxed);
    ASKED.store(bits, Relaxed);
    TAKEN.store(bits, Relaxed);
}

/// The start's scale, if the run started with a profile.
pub fn start_scale() -> Option<f32> {
    match START.load(Relaxed) {
        0 => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// The three detours are placed; the request is the byte at `request`.
pub fn hooked(request: usize) {
    REQUEST.store(request, Relaxed);
}

/// Whether a profile asked now is taken while the title runs.
pub fn live() -> bool {
    REQUEST.load(Relaxed) != 0 && START.load(Relaxed) != 0
}

/// Asks for `profile` (the menu's saved name): true where it is taken while
/// the title runs (at its next frame reset), false where it waits for the
/// next start (not live, or off or unknown: the image's patch is the
/// start's).
pub fn ask_profile(profile: &str) -> bool {
    match scale_of(profile) {
        Some(scale) if live() => {
            ASKED.store(scale.to_bits(), Relaxed);
            true
        }
        _ => false,
    }
}

/// For the menu: what the live change is doing; `None` when not live.
pub fn status() -> Option<&'static str> {
    live().then(|| {
        if TAKEN.load(Relaxed) == ASKED.load(Relaxed) {
            "Changes while the game runs (MUD_LIVE_UPSCALER); Off is for the next launch."
        } else {
            "Waits for the game's frame reset (MUD_LIVE_UPSCALER)."
        }
    })
}

/// The render thread begins a frame: while what is asked is not what was
/// taken, the title's request for its frame reset is raised (module
/// comment), at every frame until the reset has taken it.
pub fn render_frame_begins() {
    let request = REQUEST.load(Relaxed);
    if request != 0 && TAKEN.load(Relaxed) != ASKED.load(Relaxed) {
        // SAFETY: the title's global in its mapped image, a byte its own
        // code sets to 1 and reads on its update and render threads.
        unsafe { (request as *mut u8).write_volatile(1) };
    }
}

/// The title's frame reset is about to set its output and render size, the
/// first thing it makes again: what is asked is taken from here on.
pub fn resetting() {
    let asked = ASKED.load(Relaxed);
    let was = TAKEN.swap(asked, Relaxed);
    if was != asked {
        tracing::info!(
            scale = f32::from_bits(asked),
            was = f32::from_bits(was),
            "FSR profile taken at the game's frame reset (MUD_LIVE_UPSCALER)"
        );
    }
}

/// The render size for an output of `width` x `height`, over the title's
/// own: `None` while the start's scale is taken (the title's results stand,
/// as without the switch), else each side the taken scale of the output's,
/// as the start's patch makes them (the product, truncated).
pub fn render_size(width: i32, height: i32) -> Option<(i32, i32)> {
    let taken = TAKEN.load(Relaxed);
    if taken == START.load(Relaxed) || taken == 0 {
        return None;
    }
    let scale = f32::from_bits(taken);
    let side = |output: i32| ((output as f32 * scale) as i32).clamp(1, output.max(1));
    Some((side(width), side(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the state is the process's.
    #[test]
    fn a_profile_asked_is_taken_at_the_reset_and_the_start_leaves_the_titles() {
        assert!(!live() && !ask_profile("performance") && status().is_none());
        assert_eq!(render_size(3840, 2160), None);
        started_with(scale_of("quality").unwrap());
        assert!(!live() && !ask_profile("performance"));
        let mut byte = 0u8;
        hooked(std::ptr::addr_of_mut!(byte) as usize);
        assert!(live());
        // Nothing asked: no request, the title's sizes.
        render_frame_begins();
        assert_eq!((byte, render_size(3840, 2160)), (0, None));
        // Off and unknown names wait for the next start.
        assert!(!ask_profile("off") && !ask_profile("ultra"));
        assert!(ask_profile("performance"));
        // Not taken before the reset: the request is raised at each frame.
        assert_eq!(render_size(3840, 2160), None);
        render_frame_begins();
        assert_eq!(byte, 1);
        byte = 0;
        resetting();
        render_frame_begins();
        assert_eq!(byte, 0);
        assert_eq!(render_size(3840, 2160), Some((1920, 1080)));
        assert!(ask_profile("balanced"));
        resetting();
        assert_eq!(render_size(3840, 2160), Some((2258, 1270)));
        assert!(ask_profile("ultra_quality"));
        resetting();
        assert_eq!(render_size(2560, 1440), Some((1920, 1080)));
        // Back to the start's: the title's own results again.
        assert!(ask_profile("quality"));
        resetting();
        assert_eq!(render_size(3840, 2160), None);
        REQUEST.store(0, Relaxed);
    }
}
