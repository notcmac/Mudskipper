//! The detours on the write-combined heap's allocator that let the heap be
//! committed as it is used (`MUD_WC_DEMAND`, on by default,
//! `mudskipper_hle::wcdemand`). Ported from larp (`apps/larp/src/hooks.rs`,
//! `wc_heap_alloc` and `wc_heap_free`).

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_hle::wcdemand;

/// `xmem_extheap_alloc_vfn` and `xmem_extheap_free_vfn` as they were.
static ALLOC: AtomicUsize = AtomicUsize::new(0);
static FREE: AtomicUsize = AtomicUsize::new(0);

/// In place of `xmem_extheap_alloc_vfn(allocator, size, align)`: the
/// function as it was, then the pages of what it handed out are committed
/// if the allocator is the write-combined heap's.
extern "system" fn alloc(allocator: u64, size: u64, align: u64) -> u64 {
    // SAFETY: the function as it was, with its arguments.
    let original: extern "system" fn(u64, u64, u64) -> u64 = unsafe { std::mem::transmute(ALLOC.load(Ordering::Acquire)) };
    let at = original(allocator, size, align);
    wcdemand::allocated(allocator as usize, at as usize, size as usize);
    at
}

/// In place of `xmem_extheap_free_vfn(allocator, address)`: the pages only
/// this allocation holds are given back, then the function as it was.
extern "system" fn free(allocator: u64, at: u64) -> u64 {
    wcdemand::freeing(allocator as usize, at as usize);
    // SAFETY: the function as it was, with its arguments; its `rax` is
    // passed back.
    let original: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(FREE.load(Ordering::Acquire)) };
    original(allocator, at)
}

/// Places both detours in the image at `base` (`size` bytes) of the build
/// `hash` and arms the heap's reservation, or nothing.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let Some(c) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.capacities.as_ref()) else {
        tracing::info!("write-combined heap on demand (MUD_WC_DEMAND): off, no hooks for this build of the title");
        return;
    };
    let names = [("xmem_extheap_alloc_vfn", &c.wc_heap_alloc), ("xmem_extheap_free_vfn", &c.wc_heap_free)];
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &names) } {
        tracing::warn!("write-combined heap on demand (MUD_WC_DEMAND): off, nothing placed: {why}");
        return;
    }
    // The alloc's detour first: alone it commits pages that are committed
    // already (nothing is armed until both are placed).
    let detours = [(&c.wc_heap_alloc, alloc as *const () as usize, &ALLOC), (&c.wc_heap_free, free as *const () as usize, &FREE)];
    for (f, hook, original) in detours {
        // SAFETY: the table is for this exact image (its hash, and the
        // entries compared above), mapped at `base`, and no title code runs
        // yet; each hook has its function's signature.
        if let Err(e) = unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, hook, original) } {
            tracing::warn!("write-combined heap on demand (MUD_WC_DEMAND): title+{:#x} not placed: {e}; the heap is committed whole", f.rva);
            return;
        }
    }
    wcdemand::arm(base + c.wc_heap_allocator);
    tracing::info!("write-combined heap on demand (MUD_WC_DEMAND): its allocator detoured, the heap reserved and committed as used");
}
