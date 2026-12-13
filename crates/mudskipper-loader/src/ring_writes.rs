//! The title's constant ring: its contexts' list closes and page takes told
//! to the GPU side (`MUD_RING_FROM_TITLE`; off unless asked or `MUD_AB` names
//! it; `mudskipper_gpu::ringwrites`, 2026-12-12).
//!
//! A graphics or compute context allocates from the ring top down; the bytes
//! between its cursor at one list close and its cursor at the next (or
//! before it takes another page) are what it wrote for that list. Four
//! entries are hooked (the title's executable 1.0.2.1; each compared first
//! over a longer window, whole instructions moved):
//! - +0x7270 and +0x10e0b0, the graphics and compute contexts' list close
//!   (`push rsi; push rdi; push rbx; sub rsp, 20h`, the context in `rcx`):
//!   the routine is called when it returns, so that whatever its own flush
//!   allocated first is counted;
//! - +0x49b0 and +0x31b90, the graphics and compute contexts' page take
//!   (`push r15; push r14; push rsi; push rdi; push rbp; push rbx; sub rsp,
//!   58h`, the renderer in `rcx`, the context at +0x12780 or +0x12300): the
//!   routine is called before it, while the context still holds the page it
//!   leaves.
//!
//! Another build of the title, and nothing is hooked, and it says so.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::callhook::Regs;
use crate::frame_rate::Patched;
use crate::resolution::Site;

/// The graphics context's list close.
pub const CLOSE_GRAPHICS: Site = Site {
    at: 0x7270,
    what: "the graphics context's list close (+0x7270)",
    bytes: &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0xe8, 0x91, 0xcd, 0xe2, 0x04, 0x48, 0x8b, 0x5e, 0x48, 0x48, 0x85,
        0xdb, 0x0f, 0x84, 0x8f, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x4e, 0x58,
    ],
};

/// The compute context's list close.
pub const CLOSE_COMPUTE: Site = Site {
    at: 0x10_e0b0,
    what: "the compute context's list close (+0x10e0b0)",
    bytes: &[
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0xe8, 0xd1, 0x80, 0xc9, 0x04, 0x48, 0x8b, 0x5e, 0x48, 0x48, 0x85,
        0xdb, 0x0f, 0x84, 0x8f, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x4e, 0x58,
    ],
};

/// The bytes of a close the hook moves: the three pushes and the `sub`.
pub const CLOSE_PROLOGUE: usize = 7;

/// The graphics context's page take.
pub const TAKE_GRAPHICS: Site = Site {
    at: 0x49b0,
    what: "the graphics context's ring page take (+0x49b0)",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58, 0x48, 0x8b, 0xb9, 0x98, 0x21, 0x01, 0x00, 0x48, 0x89,
        0xce, 0x4c, 0x89, 0xc3, 0x49, 0x89, 0xd6, 0xbd, 0xff, 0x00, 0x00,
    ],
};

/// The compute context's page take.
pub const TAKE_COMPUTE: Site = Site {
    at: 0x3_1b90,
    what: "the compute context's ring page take (+0x31b90)",
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58, 0x48, 0x8b, 0xb9, 0x98, 0x21, 0x01, 0x00, 0x48, 0x89,
        0xce, 0x4c, 0x89, 0xc3, 0x49, 0x89, 0xd6, 0xbd, 0xff, 0x00, 0x00,
    ],
};

/// The bytes of a page take the hook moves: the six pushes and the `sub`.
pub const TAKE_PROLOGUE: usize = 12;

/// Where a renderer's graphics and compute contexts are.
pub const GRAPHICS_CONTEXT: u64 = 0x1_2780;
pub const COMPUTE_CONTEXT: u64 = 0x1_2300;

/// The routines the runtime gave: `extern "system" fn(context)` for a close
/// and for a page take.
static CLOSED: AtomicUsize = AtomicUsize::new(0);
static TAKEN: AtomicUsize = AtomicUsize::new(0);
/// The stub a close returns to ([`crate::callhook::after_stub`]).
static STUB: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Of each close under way on this thread: where it returns, and its context.
    static CLOSES: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

/// Calls routine `at` (an `extern "system" fn(u64)`) with `ctx`.
fn tell(at: &AtomicUsize, ctx: u64) {
    let routine = at.load(Relaxed);
    if routine == 0 {
        return;
    }
    // SAFETY: `apply_asked`'s caller gave a routine of this signature that
    // lives as long as the image and does not unwind.
    let routine: extern "system" fn(u64) = unsafe { std::mem::transmute(routine) };
    routine(ctx);
}

/// A close's entry: its return taken, so that [`close_returned`] runs first.
unsafe extern "C" fn close_entered(regs: *mut Regs) {
    let stub = STUB.load(Relaxed);
    if stub == 0 {
        return;
    }
    // SAFETY: the thunk's saved registers.
    let regs = unsafe { &mut *regs };
    CLOSES.with(|c| c.borrow_mut().push((regs.ret, regs.rcx)));
    regs.ret = stub as u64;
}

/// A close returned: the context told, then on to where it was called from.
unsafe extern "C" fn close_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, ctx)) = CLOSES.with(|c| c.borrow_mut().pop()) else {
        // (Cannot be: each return taken is pushed first.)
        std::process::abort();
    };
    tell(&CLOSED, ctx);
    // SAFETY: the stub's slot for the return address.
    unsafe { *slot = ret };
}

unsafe extern "C" fn graphics_take(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers: the renderer.
    let renderer = unsafe { (*regs).rcx };
    tell(&TAKEN, renderer.wrapping_add(GRAPHICS_CONTEXT));
}

unsafe extern "C" fn compute_take(regs: *mut Regs) {
    // SAFETY: as above.
    let renderer = unsafe { (*regs).rcx };
    tell(&TAKEN, renderer.wrapping_add(COMPUTE_CONTEXT));
}

/// Hooks the four entries if `asked` (the GPU side's `asked`), with
/// `closed` and `taken` called as the module says. All four or none: a site
/// that differs leaves every one alone.
///
/// # Safety
/// The image of `size` bytes at `base` stays mapped and no thread runs its
/// code yet; `closed` and `taken` are `extern "system" fn(u64)` that live as
/// long as the image and do not unwind.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize, asked: bool, closed: usize, taken: usize) {
    if !asked {
        return;
    }
    let sites: [(&Site, usize, crate::callhook::Before); 4] = [
        (&CLOSE_GRAPHICS, CLOSE_PROLOGUE, close_entered),
        (&CLOSE_COMPUTE, CLOSE_PROLOGUE, close_entered),
        (&TAKE_GRAPHICS, TAKE_PROLOGUE, graphics_take),
        (&TAKE_COMPUTE, TAKE_PROLOGUE, compute_take),
    ];
    for (site, _, _) in &sites {
        // SAFETY: the caller's promise.
        let found = unsafe { crate::resolution::matches(base, size, site) };
        if found != Patched::Done {
            tracing::warn!(what = site.what, ?found, "the ring's closes and page takes: nothing hooked (MUD_RING_FROM_TITLE)");
            println!("ring writes (MUD_RING_FROM_TITLE): not hooked: {}: {found:?}", site.what);
            return;
        }
    }
    let stub = match crate::callhook::after_stub(close_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(%e, "the ring's closes: no return stub; nothing hooked (MUD_RING_FROM_TITLE)");
            return;
        }
    };
    STUB.store(stub, Relaxed);
    CLOSED.store(closed, Relaxed);
    TAKEN.store(taken, Relaxed);
    let mut hooked = 0;
    for (site, prologue, routine) in sites {
        // SAFETY: compared just now; nothing runs the image yet, and no code
        // jumps into a function's first instructions.
        match unsafe { crate::callhook::hook_entry(base + site.at, &site.bytes[..prologue], routine) } {
            Ok(()) => hooked += 1,
            Err(e) => tracing::warn!(%e, what = site.what, "the ring: not hooked (MUD_RING_FROM_TITLE)"),
        }
    }
    tracing::info!(hooked, "the ring's list closes and page takes told to the GPU side (MUD_RING_FROM_TITLE)");
    println!("ring writes (MUD_RING_FROM_TITLE): {hooked} of 4 hooked");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prologues_are_whole_instructions_at_the_start_of_each_window() {
        // push rsi; push rdi; push rbx; sub rsp, 20h
        for close in [&CLOSE_GRAPHICS, &CLOSE_COMPUTE] {
            assert_eq!(&close.bytes[..CLOSE_PROLOGUE], &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20]);
            // (then `mov rsi, rcx`: the context kept, read at +0x48.)
            assert_eq!(&close.bytes[CLOSE_PROLOGUE..CLOSE_PROLOGUE + 3], &[0x48, 0x89, 0xce]);
        }
        // push r15; push r14; push rsi; push rdi; push rbp; push rbx; sub rsp, 58h
        for take in [&TAKE_GRAPHICS, &TAKE_COMPUTE] {
            assert_eq!(&take.bytes[..TAKE_PROLOGUE], &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58]);
            // (then `mov rdi, [rcx+12198h]`: the renderer in rcx.)
            assert_eq!(&take.bytes[TAKE_PROLOGUE..TAKE_PROLOGUE + 7], &[0x48, 0x8b, 0xb9, 0x98, 0x21, 0x01, 0x00]);
        }
        assert_eq!((GRAPHICS_CONTEXT, COMPUTE_CONTEXT), (0x12780, 0x12300));
    }

    #[test]
    fn nothing_is_hooked_unless_asked() {
        // (A null image: refused before any byte is read.)
        // SAFETY: not asked, so nothing is read.
        unsafe { apply_asked(0, 0, false, 0, 0) };
        assert_eq!(STUB.load(Relaxed), 0);
    }
}
