//! The title's render-target aliasing pool without memory behind it
//! (`MUD_ALIAS_RESERVE=1`; unset: its pages are committed when mapped, as
//! before). Mudskipper(1) had it on unless `0` after checklist test 21 of
//! the 08:18 build of 2026-12-06 (one card); off by default again since the
//! 2026-12-06 evening merge, plan rule 1: on by default only after an A/B on
//! an AMD and an NVIDIA card.
//!
//! The pool is one reservation the title labels GPU-only (its protection,
//! kind and flags, `GPU_ONLY_*` in `xmem.rs`), and the physical pages it
//! maps there (0x2C60 of 64 KiB on a Series X, 711 MiB) hold render targets
//! and pass-lifetime buffers that only its GPU reads and writes. With
//! `MUD_GPU_ONLY=1` (the launcher's) the GPU side keeps those bytes in host
//! copies of its own and never reads or writes them in title memory
//! (`mudskipper_gpu::title_memory_gpu_only`), so committing the pages is RAM
//! (and commit charge) nothing uses. Larp does the same for its pool
//! (`larp_hle` `alias_pool_pages`).
//!
//! Here a view mapped wholly inside such a reservation is left reserved
//! ([`holds`], asked by `show`). The same physical pages mapped anywhere
//! else are committed there as before: the section's committed bits are not
//! set for a view left reserved, so the next view commits them. An access
//! of a reserved pool page all the same (a part of the layer that still
//! reads it, or the title) commits that page and goes on ([`touched`],
//! counted and logged), so nothing faults for good.
//!
//! Only on Windows (under Wine sections are committed whole), and only
//! with `MUD_GPU_ONLY=1`: without it the pool is watched and copied like
//! other title memory.

use std::ffi::c_void;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Whether pool views are left reserved: the switch, `MUD_GPU_ONLY=1`, and
/// not Wine. Read once.
pub(super) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        // `=1` only (plan rule 1, 2026-12-06 evening).
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let asked = std::env::var_os("MUD_ALIAS_RESERVE").is_none_or(|v| v != "0");
        let on = asked && mudskipper_gpu::title_memory_gpu_only_wanted() && !super::on_wine();
        if asked {
            tracing::info!(
                on,
                "alias pool: its pages left reserved, not committed (MUD_ALIAS_RESERVE; needs MUD_GPU_ONLY=1, not under Wine)"
            );
        }
        on
    })
}

/// The pool's reservations: start, end.
static POOL: RwLock<Vec<(usize, usize)>> = RwLock::new(Vec::new());
/// Whether [`POOL`] holds any range: the way out for every other view.
static ANY: AtomicBool = AtomicBool::new(false);
/// Bytes of views left reserved, so far.
static LEFT: AtomicU64 = AtomicU64::new(0);
/// Pool pages (4 KiB) committed because something touched them.
static TOUCHED: AtomicU64 = AtomicU64::new(0);

fn pool() -> std::sync::RwLockReadGuard<'static, Vec<(usize, usize)>> {
    POOL.read().unwrap_or_else(|e| e.into_inner())
}

/// The title reserved `[at, at + len)` for its alias pool.
pub(super) fn reserved(at: usize, len: usize) {
    if !on() || len == 0 {
        return;
    }
    // Before the first view is mapped there: the handler for touches.
    install();
    let mut pool = POOL.write().unwrap_or_else(|e| e.into_inner());
    // (A reservation over the addresses of an old one: the old is gone.)
    pool.retain(|&(s, e)| e <= at || at + len <= s);
    pool.push((at, at + len));
    ANY.store(true, Ordering::Release);
}

/// `[at, at + len)` is no longer the pool's: freed (`len` 0: the whole
/// reservation starting at `at`), or reserved again for something else.
pub(super) fn gone(at: usize, len: usize) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let mut pool = POOL.write().unwrap_or_else(|e| e.into_inner());
    if len == 0 {
        pool.retain(|&(s, _)| s != at);
    } else {
        pool.retain(|&(s, e)| e <= at || at + len <= s);
    }
}

/// Whether all of `[base, base + len)` lies in one pool reservation: a view
/// mapped there is left reserved (counted).
pub(super) fn holds(base: usize, len: usize) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    let inside = pool().iter().any(|&(s, e)| s <= base && base + len <= e);
    if inside {
        let so_far = LEFT.fetch_add(len as u64, Ordering::Relaxed) + len as u64;
        // Said at each 64 MiB more.
        if so_far >> 26 != (so_far - len as u64) >> 26 {
            tracing::info!(
                mb = so_far >> 20,
                touched_pages = TOUCHED.load(Ordering::Relaxed),
                "alias pool: views left reserved so far (MUD_ALIAS_RESERVE)"
            );
        }
    }
    inside
}

/// Bytes of pool views left reserved so far, and 4 KiB pages of them
/// committed since because something touched them.
#[allow(dead_code)]
pub(crate) fn so_far() -> (u64, u64) {
    (LEFT.load(Ordering::Relaxed), TOUCHED.load(Ordering::Relaxed))
}

/// Installs [`touched`] once.
fn install() {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits pages
    // of views of ours.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(touched));
    });
}

/// An access of a reserved page of a pool view: the page is committed and
/// the access done again. Anything else is passed on.
///
/// Only a page that is a mapped view's (`MEM_MAPPED`), reserved, and in a
/// pool reservation: a fault in the gap of a change of mapping (a
/// placeholder there) is the GPU side's handler's to wait out, and a
/// committed page with a protection another part of the layer set is not
/// this handler's either.
unsafe extern "system" fn touched(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_MAPPED, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualAlloc, VirtualQuery,
    };
    if !ANY.load(Ordering::Acquire) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the system passes the exception being dispatched.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 || r.ExceptionInformation[0] > 1 {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let at = r.ExceptionInformation[1];
    let page = at & !0xFFF;
    // (The pool's ranges change only in the title's reservations and frees,
    // which touch no title memory while they hold the lock.)
    if !pool().iter().any(|&(s, e)| s <= page && page < e) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: MEMORY_BASIC_INFORMATION is plain data.
    let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: queries the process's own address space into `mbi`.
    let known = unsafe { VirtualQuery(page as *const c_void, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
    if !known || mbi.Type != MEM_MAPPED || mbi.State != MEM_RESERVE {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: a reserved page of a view of one of our reserved sections.
    if unsafe { VirtualAlloc(page as *const c_void, 0x1000, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let n = TOUCHED.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= 8 || n.is_power_of_two() {
        tracing::warn!(
            n,
            at = format_args!("{at:#x}"),
            code = format_args!("{:#x}", r.ExceptionAddress as usize),
            write = r.ExceptionInformation[0] == 1,
            "alias pool: its memory was touched, the page committed (MUD_ALIAS_RESERVE)"
        );
    }
    EXCEPTION_CONTINUE_EXECUTION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_views_wholly_inside_a_pool_reservation_are_held_and_a_free_ends_it() {
        // (Straight into the table: `reserved` also asks the switches.)
        POOL.write().unwrap().push((0x10_0000, 0x50_0000));
        ANY.store(true, Ordering::Release);
        assert!(holds(0x10_0000, 0x10_0000));
        assert!(holds(0x40_0000, 0x10_0000));
        assert!(!holds(0x48_0000, 0x10_0000), "a view past the end");
        assert!(!holds(0x8_0000, 0x10_0000), "a view before the start");
        gone(0x20_0000, 0x1_0000);
        assert!(!holds(0x10_0000, 0x10_0000), "reserved again for something else");
        POOL.write().unwrap().push((0x60_0000, 0x70_0000));
        gone(0x60_0000, 0);
        assert!(!holds(0x60_0000, 0x1_0000), "freed whole");
    }
}
