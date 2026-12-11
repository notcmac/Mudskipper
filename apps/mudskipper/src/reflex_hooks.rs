//! Reflex's places in the title (`MUD_REFLEX=on` or `=boost`; off unless
//! set): its in-game tick, where the driver's sleep and the simulation's
//! markers stand, and, where no other detour of ours is on the same
//! function, its render thread's posting of a frame's token and its update
//! thread's flip of the frame heaps, where a frame's number goes on to its
//! present (`mudskipper_gpu::reflex`). The latency's times
//! (`MUD_LATENCY`, `mudskipper_gpu::latency`) take the same places, placed
//! for either.
//!
//! Added 2026-12-07 for the master plan's U8, ported from larp's
//! `apps/larp/src/hooks.rs` `reflex` (cnf-amd, GPL-3.0-or-later). The token
//! and flip detours of `crate::live_upscaler` (`MUD_LIVE_UPSCALER`) and
//! `crate::heap_events` (`MUD_HEAP_FEED`) tell Reflex too; this places its
//! own only where those are not placed, as one function takes one detour.

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_game::hooks::Function;
use mudskipper_hle::{latency, reflex};

/// The functions as they were.
static INGAME_TICK: AtomicUsize = AtomicUsize::new(0);
static POST_FRAME_TOKEN: AtomicUsize = AtomicUsize::new(0);
static FLIP: AtomicUsize = AtomicUsize::new(0);

/// In place of the title's in-game tick (`state`): the function, between
/// the driver's sleep with the start of a frame's simulation and that
/// simulation's end.
extern "system" fn ingame_ticking(state: usize) -> usize {
    // SAFETY: the function as it was; its caller passes the state alone.
    let original: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(INGAME_TICK.load(Ordering::Acquire)) };
    reflex::tick_begin();
    latency::tick_begin();
    let result = original(state);
    latency::tick_end();
    reflex::tick_end();
    result
}

/// In place of the render thread's posting of a frame's token item: the
/// frame takes its number, then the function.
extern "system" fn frame_token_posting(token: u64) -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(POST_FRAME_TOKEN.load(Ordering::Acquire)) };
    reflex::frame_posted(token);
    latency::frame_posted(token);
    original(token)
}

/// In place of the frame heaps' flip: the tick's frame is built, then the
/// function.
extern "system" fn flipping() -> u64 {
    // SAFETY: the function as it was.
    let original: extern "system" fn() -> u64 = unsafe { std::mem::transmute(FLIP.load(Ordering::Acquire)) };
    reflex::frame_built();
    latency::frame_built();
    original()
}

/// Places the detours Reflex needs in the image at `base` (`size` bytes) of
/// the build `hash`, after `crate::live_upscaler` and `crate::heap_events`
/// had their turn. Each is placed or said not to be on its own: without the
/// tick there is no sleep; without the other two, presents carry numbers of
/// their own.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let hooks = mudskipper_game::hooks::hooks(hash);
    const NO_TICK: &str = "Reflex's markers have no simulation and its sleep is not called";
    const NO_POST: &str = "no present carries its tick's frame number";
    let token = (!crate::live_upscaler::token_placed()).then(|| hooks.and_then(|h| h.post_frame_token));
    let flip = (!crate::heap_events::flip_placed()).then(|| hooks.and_then(|h| h.heap_events.map(|e| e.flip)));
    let places: [(&str, Option<Option<Function>>, usize, &AtomicUsize, &str); 3] = [
        ("frame_game_state_ingame_tick_q", Some(hooks.and_then(|h| h.ingame_tick)), ingame_ticking as *const () as usize, &INGAME_TICK, NO_TICK),
        ("frame_post_frame_token", token, frame_token_posting as *const () as usize, &POST_FRAME_TOKEN, NO_POST),
        ("frameheap_flip", flip, flipping as *const () as usize, &FLIP, NO_POST),
    ];
    for (name, function, hook, original, without) in places {
        // Placed already by another detour of ours, which tells Reflex.
        let Some(function) = function else { continue };
        let Some(f) = function else {
            tracing::warn!("Reflex (MUD_REFLEX): no {name} for this build of the title; {without}");
            continue;
        };
        // SAFETY: by the contract.
        if let Err(why) = unsafe { crate::hooks::all_match(base, size, &[(name, &f)]) } {
            tracing::warn!("Reflex (MUD_REFLEX): {why}; {without}");
            continue;
        }
        // SAFETY: the table is for this exact image (its hash), mapped at
        // `base`, and no title code runs yet.
        match unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            Ok(()) => tracing::debug!("Reflex (MUD_REFLEX): {name} at title+{:#x} detoured", f.rva),
            Err(e) => tracing::warn!("Reflex (MUD_REFLEX): {name} at title+{:#x} not placed: {e}; {without}", f.rva),
        }
    }
}
