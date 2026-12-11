//! The detours that let the PC FSR profile change while the title runs
//! (`MUD_LIVE_UPSCALER=1`, `mudskipper_gpu::upscale_live`): its FidelityFX
//! render size, its frame reset's callback that sets the sizes, and its
//! render thread's posting of a frame's token. Ported from larp (cnf-amd
//! 2026.12.05-amd-4.2, `apps/larp/src/hooks.rs` `fsr_render_size`,
//! `reset_sizes`, `frame_token_posting`, GPL-3.0-or-later), less larp's
//! upscaler pick (the image's FSR patch picks here) and its Reflex marks.

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_game::hooks::Function;
use mudskipper_hle::upscale_live;

/// The functions as they were.
static RENDER_SIZE: AtomicUsize = AtomicUsize::new(0);
static RESET_SIZES: AtomicUsize = AtomicUsize::new(0);
static POST_FRAME_TOKEN: AtomicUsize = AtomicUsize::new(0);

/// In place of `frame_upscaler_fsr_render_size(fsr, *width, *height, output
/// width, output height)`: the function (with the start's FSR patch), then,
/// while another profile than the start's is taken, its scale of the output
/// over the two results (as larp, the height is returned then).
extern "system" fn render_size(fsr: usize, width: *mut i32, height: *mut i32, out_width: i32, out_height: i32) -> i32 {
    type Original = extern "system" fn(usize, *mut i32, *mut i32, i32, i32) -> i32;
    // SAFETY: what the detour stored before this could be reached: the
    // function as it was.
    let original: Original = unsafe { std::mem::transmute(RENDER_SIZE.load(Ordering::Acquire)) };
    let result = original(fsr, width, height, out_width, out_height);
    match upscale_live::render_size(out_width, out_height) {
        None => result,
        Some((w, h)) => {
            // SAFETY: the two results the title's function has just written.
            unsafe {
                width.write(w);
                height.write(h);
            }
            h
        }
    }
}

/// In place of `frame_reset_cb_output_render_size()`: what the menu asked
/// is taken, then the function, which asks the render size anew, as does
/// every callback of the reset after it.
extern "system" fn reset_sizes() {
    upscale_live::resetting();
    // SAFETY: the function as it was, which takes nothing and returns
    // nothing.
    let original: extern "system" fn() = unsafe { std::mem::transmute(RESET_SIZES.load(Ordering::Acquire)) };
    original()
}

/// In place of `frame_post_frame_token(token)`, which the render thread
/// calls as it begins a frame: a profile asked and not yet taken raises the
/// title's request for its frame reset, then the function.
extern "system" fn frame_token_posting(token: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(POST_FRAME_TOKEN.load(Ordering::Acquire)) };
    // The frame takes its Reflex number here when this detour is the one
    // placed (MUD_REFLEX, U8, 2026-12-07; one load when off).
    mudskipper_hle::reflex::frame_posted(token);
    mudskipper_hle::latency::frame_posted(token);
    upscale_live::render_frame_begins();
    original(token)
}

/// Whether the frame-token detour is placed (Reflex then places none of its
/// own on the same function: `crate::reflex_hooks`, 2026-12-07).
pub(crate) fn token_placed() -> bool {
    POST_FRAME_TOKEN.load(Ordering::Acquire) != 0
}

/// Places the three detours (`MUD_LIVE_UPSCALER=1`, in a run started with
/// an FSR profile) in the image at `base` (`size` bytes) of the build
/// `hash`: all of them or, where a function is not as the table says, none,
/// with one line; then the menu's profile is taken while the title runs.
/// The render size first (it answers nothing new until a reset takes a new
/// profile), the reset's callback, and the request's raise last.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    if upscale_live::start_scale().is_none() {
        println!("live FSR profile: off, this start has no FSR profile (MUD_LIVE_UPSCALER)");
        tracing::warn!("live FSR profile (MUD_LIVE_UPSCALER): off, this start has no FSR profile");
        return;
    }
    let hooks = mudskipper_game::hooks::hooks(hash);
    let (Some(mode), Some(post)) = (hooks.and_then(|h| h.upscaler_mode.as_ref()), hooks.and_then(|h| h.post_frame_token.as_ref()))
    else {
        println!("live FSR profile: off, no hooks for this build of the title (MUD_LIVE_UPSCALER)");
        tracing::warn!("live FSR profile (MUD_LIVE_UPSCALER): off, no hooks for this build of the title");
        return;
    };
    if mode.reset_request >= size {
        println!("live FSR profile: off, the reset request lies outside the image (MUD_LIVE_UPSCALER)");
        tracing::warn!("live FSR profile (MUD_LIVE_UPSCALER): off, the reset request lies outside the image");
        return;
    }
    let functions: [(&str, &Function, usize, &AtomicUsize); 3] = [
        ("frame_upscaler_fsr_render_size", &mode.render_size, render_size as *const () as usize, &RENDER_SIZE),
        ("frame_reset_cb_output_render_size", &mode.reset_sizes, reset_sizes as *const () as usize, &RESET_SIZES),
        ("frame_post_frame_token", post, frame_token_posting as *const () as usize, &POST_FRAME_TOKEN),
    ];
    let names: Vec<(&str, &Function)> = functions.iter().map(|(n, f, _, _)| (*n, *f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &names) } {
        // (`MUD_FFX_SCALE` patches where the render size begins.)
        println!("live FSR profile: off, {why} (MUD_LIVE_UPSCALER)");
        tracing::warn!("live FSR profile (MUD_LIVE_UPSCALER): off, nothing placed: {why}");
        return;
    }
    for (name, f, hook, original) in functions {
        // SAFETY: the table is for this exact image (its hash, and every
        // entry compared above), mapped at `base`, and no title code runs
        // yet; each hook has its function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // (What is placed before it changes nothing: no profile other
            // than the start's is taken without the request's raise.)
            println!("live FSR profile: {name} at title+{:#x} not placed: {e}; the rest is not placed (MUD_LIVE_UPSCALER)", f.rva);
            tracing::warn!("live FSR profile (MUD_LIVE_UPSCALER): {name} at title+{:#x} not placed: {e}; the rest is not placed", f.rva);
            return;
        }
    }
    upscale_live::hooked(base + mode.reset_request);
    println!("live FSR profile: on, the menu's profile is taken at the game's frame reset (MUD_LIVE_UPSCALER)");
    tracing::info!("live FSR profile (MUD_LIVE_UPSCALER): the title's render size, frame reset and frame begin detoured");
}

#[cfg(test)]
mod tests {
    /// The three functions are in the known build's table, each with entry
    /// bytes a detour can take, and the request inside the image's data.
    #[test]
    fn the_known_build_has_the_three_functions() {
        let hooks = mudskipper_game::hooks::hooks("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap();
        let mode = hooks.upscaler_mode.as_ref().unwrap();
        let post = hooks.post_frame_token.as_ref().unwrap();
        for f in [&mode.render_size, &mode.reset_sizes, post] {
            assert!(f.entry.len() >= 5 && f.rip_relative.iter().all(|&at| at + 4 <= f.entry.len()));
        }
        assert_eq!(mode.reset_request, 0x75D_E420);
        // The render size's detour takes its first five bytes; the start's FSR
        // patch begins after them (+0x1a).
        assert!(mode.render_size.rva + mode.render_size.entry.len() <= 0x028e_f69a);
    }
}
