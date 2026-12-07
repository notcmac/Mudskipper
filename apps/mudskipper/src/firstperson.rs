//! The detour of the title's camera selector for its first-person view
//! (`mudskipper_gpu::firstperson`: F1 Display, First-person view, or F7).
//! Ported from larp (larp-github deb2a0d, `apps/larp/src/hooks.rs`
//! `first_person`, GPL-3.0-or-later). Placed only with `MUD_FIRST_PERSON=1` (on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1);
//! while the view is not asked for, the hook only reads the view mode.

use std::sync::atomic::{AtomicUsize, Ordering};

use mudskipper_hle::firstperson;

/// The title's camera selector as it was, the accessor of the object that
/// holds the view mode, and the mode's offset in it
/// (`mudskipper_game::hooks::FirstPerson`).
static SELECT: AtomicUsize = AtomicUsize::new(0);
static STATE: AtomicUsize = AtomicUsize::new(0);
static MODE_AT: AtomicUsize = AtomicUsize::new(0);

/// At the entry of the title's camera selector, on its camera thread: the
/// view mode is held at first person or given back.
extern "C" fn selecting() {
    // SAFETY: the title's own accessor, which takes no arguments, called on
    // the camera thread as the title calls it.
    let state = unsafe { std::mem::transmute::<usize, extern "C" fn() -> usize>(STATE.load(Ordering::Acquire)) }();
    if state != 0 {
        // SAFETY: the live object whose view mode the title's own test reads.
        unsafe { firstperson::selecting((state + MODE_AT.load(Ordering::Acquire)) as *mut u32) };
    }
}

/// In place of the camera selector, whose arguments are not known: the
/// flags and every register a caller may pass something in are kept over
/// [`selecting`] (called with its shadow space, the stack on 16 bytes),
/// then the selector as it was runs with them.
#[unsafe(naked)]
extern "C" fn select() {
    core::arch::naked_asm!(
        "pushfq",
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 0x88",
        "movups [rsp + 0x20], xmm0",
        "movups [rsp + 0x30], xmm1",
        "movups [rsp + 0x40], xmm2",
        "movups [rsp + 0x50], xmm3",
        "movups [rsp + 0x60], xmm4",
        "movups [rsp + 0x70], xmm5",
        "call {selecting}",
        "movups xmm0, [rsp + 0x20]",
        "movups xmm1, [rsp + 0x30]",
        "movups xmm2, [rsp + 0x40]",
        "movups xmm3, [rsp + 0x50]",
        "movups xmm4, [rsp + 0x60]",
        "movups xmm5, [rsp + 0x70]",
        "add rsp, 0x88",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "popfq",
        "jmp qword ptr [rip + {original}]",
        selecting = sym selecting,
        original = sym SELECT,
    )
}

/// Detours the title's camera selector in the image at `base` (`size`
/// bytes) of the build `hash`, if the table has it.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    let Some(p) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.first_person.as_ref()) else {
        tracing::info!("first-person view: no hook for this build of the title; the menu's row does nothing");
        return;
    };
    if p.view_state >= size || p.select.rva >= size {
        tracing::warn!("first-person view: the table's addresses lie outside the image; not placed");
        return;
    }
    STATE.store(base + p.view_state, Ordering::Release);
    MODE_AT.store(p.view_mode_at, Ordering::Release);
    let f = &p.select;
    // SAFETY: the table is for this exact image (its hash; the entry is
    // compared before the write), mapped at `base`, and no title code runs
    // yet; the hook keeps the selector's registers and stack.
    match unsafe { mudskipper_loader::detour(base + f.rva, f.entry, f.rip_relative, select as *const () as usize, &SELECT) } {
        Ok(()) => {
            firstperson::hooked();
            tracing::info!("first-person view: the camera selector at title+{:#x} detoured (F1 Display, or F7)", f.rva);
        }
        Err(e) => tracing::warn!("first-person view: the camera selector at title+{:#x} not placed: {e}; the menu's row does nothing", f.rva),
    }
}
