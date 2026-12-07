//! The engine's root view setters detoured, so that binds know a view's size
//! (`MUD_ROOT_SIZES=1`, read once; off by default). Ported from larp
//! (`apps/larp` `pieces.rs` `graphics_root_view`, `compute_root_view`,
//! GPL-3.0-or-later), engine exchange §3.7. Larp replaces the two setters
//! whole (its pieces); here each runs as it was and then tells
//! `mudskipper_hle::rootsize` what it stored. Title-side detours only: the
//! same on every card.
//!
//! Also the detour of the view pool's free that holds freed slots back
//! (`MUD_SLOT_HOLD=1`, [`install_slot_hold`]).

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_game::hooks::Function;

/// The two setters as they were (graphics, compute).
static SETTERS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// In place of `gctx_set_root_srv` / `cctx_set_root_srv(context, address,
/// size) -> size`: the setter, then the size it stored passed on.
fn stored<const N: usize>(context: u64, address: u64, size: u64) -> u64 {
    // SAFETY: the function as it was, three integer arguments, returning
    // the size.
    let original: extern "system" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(SETTERS[N].load(Ordering::Acquire)) };
    let result = original(context, address, size);
    // (The setters keep the size's low dword.)
    mudskipper_hle::rootsize::learned(N == 1, address, u64::from(size as u32));
    result
}

extern "system" fn stored_graphics(context: u64, address: u64, size: u64) -> u64 {
    stored::<0>(context, address, size)
}

extern "system" fn stored_compute(context: u64, address: u64, size: u64) -> u64 {
    stored::<1>(context, address, size)
}

/// Places both detours in the image at `base` (`size` bytes) of the build
/// `hash`, or neither, with one line.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let Some(pieces) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.pieces.as_ref()) else {
        println!("root view sizes: off, no hooks for this build of the title (MUD_ROOT_SIZES)");
        return;
    };
    let setters: [(&str, &Function, usize); 2] = [
        ("gctx_set_root_srv", &pieces.graphics_root_view, stored_graphics as *const () as usize),
        ("cctx_set_root_srv", &pieces.compute_root_view, stored_compute as *const () as usize),
    ];
    let names: Vec<(&str, &Function)> = setters.iter().map(|(n, f, _)| (*n, *f)).collect();
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &names) } {
        println!("root view sizes: off, {why} (MUD_ROOT_SIZES)");
        return;
    }
    for ((name, f, hook), original) in setters.into_iter().zip(&SETTERS) {
        // SAFETY: the table is for this exact image (its hash and the
        // entries compared above), mapped at `base`, and no title code runs
        // yet; the hook has the function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            // (A bind takes a size only once both are in: one placed alone
            // stores sizes nothing reads.)
            println!("root view sizes: off, {name} at title+{:#x} not placed: {e} (MUD_ROOT_SIZES)", f.rva);
            return;
        }
    }
    mudskipper_hle::rootsize::hooked();
    println!("root view sizes: on, both setters detoured (MUD_ROOT_SIZES)");
    tracing::info!("root view sizes (MUD_ROOT_SIZES): both setters detoured");
}

/// `desc_view_pool_free` as it was (`MUD_SLOT_HOLD`).
static VIEW_POOL_FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `desc_view_pool_free(slot)`: the slot is held back from the
/// title's pool until no list in flight can name it, when the function as it
/// was pushes it (`mudskipper_hle::slotfree`). Its `rax` was its
/// compare-and-exchange's leftover, which no caller reads (larp).
extern "system" fn view_pool_freed(slot: u64) -> u64 {
    mudskipper_hle::slotfree::defer(slot);
    0
}

/// Detours `desc_view_pool_free` in the image at `base` (`size` bytes) of
/// the build `hash` (`MUD_SLOT_HOLD=1`), with one line. Ported from larp
/// (`apps/larp` `hooks.rs` `view_pool_free`), engine exchange §3.8.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install_slot_hold(hash: &str, base: usize, size: usize) {
    let Some(f) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.view_pool_free.as_ref()) else {
        println!("freed view slots: not held, no hook for this build of the title (MUD_SLOT_HOLD)");
        return;
    };
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &[("desc_view_pool_free", f)]) } {
        println!("freed view slots: not held, {why} (MUD_SLOT_HOLD)");
        return;
    }
    // SAFETY: the table is for this exact image (its hash and the entry
    // compared above), mapped at `base`, and no title code runs yet; the
    // hook has the function's signature.
    match unsafe {
        mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, view_pool_freed as *const () as usize, &VIEW_POOL_FREE)
    } {
        Ok(()) => {
            mudskipper_hle::slotfree::placed(VIEW_POOL_FREE.load(Ordering::Acquire));
            println!("freed view slots: held back until their lists have finished (MUD_SLOT_HOLD)");
            tracing::info!("freed view slots (MUD_SLOT_HOLD): desc_view_pool_free detoured");
        }
        Err(e) => println!("freed view slots: not held, desc_view_pool_free at title+{:#x} not placed: {e} (MUD_SLOT_HOLD)", f.rva),
    }
}
