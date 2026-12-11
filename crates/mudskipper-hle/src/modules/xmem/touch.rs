//! The title's memory the GPU reaches committed page by page at first
//! touch (`MUD_TITLE_COMMIT_ON_TOUCH`: on by default since 2026-12-10; `0`:
//! off, committed whole as the title asks).
//!
//! The title commits its GPU-reached memory whole when it reserves it (the
//! console's way: commit is physical memory there). On the host a committed
//! page nothing touched costs commit charge and no working set: in the run of
//! 2026-12-10 (play-1796871107) 1,252 MB of the write-combined heap's 2,197
//! MB and 1,214 MB of the other GPU-reached memory's 2,492 MB were out of
//! the working set. With the switch:
//!
//! - such a reservation is made without its commit ([`wanted`],
//!   `XMemVirtualAlloc`), and the write-combined heap's allocations
//!   (`wcdemand`, `MUD_WC_DEMAND`) are no longer committed when handed out;
//! - the first access of a page there, by any thread, faults into a handler
//!   ([`fault`], first in the chain, and asked first by the GPU side's own,
//!   `mudskipper_gpu::reservations::commit_on_touch`) that commits it (64
//!   KiB at a time, the reservation's protection) and has the access made
//!   again: a page committed reads zeros, as on the console a page the
//!   title committed and never wrote;
//! - what the kernel reads or writes there (file reads and writes,
//!   DirectStorage's reads straight into a destination, sockets, device
//!   calls: `xmem::before_kernel_write` and `before_kernel_read`) is
//!   committed first ([`precommit`]): the kernel does not fault into a
//!   handler, it fails the call;
//! - what the GPU side opens in place for the card (`crate::port`,
//!   `crate::inplace`) is committed first too
//!   (`mudskipper_gpu::reservations::precommit`).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::RwLock;

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualAlloc, VirtualQuery};

/// The host's page, and what a fault commits at once.
const PAGE: usize = 4096;
const STEP: usize = 64 << 10;

/// The least reservation made so (smaller ones are committed as asked).
const LEAST: usize = 1 << 20;

/// Whether it is on (`MUD_TITLE_COMMIT_ON_TOUCH`, on unless `0`).
///
/// Measured 2026-12-10, a scripted walk of 240 s (release, host ray tracing
/// on), play-1796930645 with it against play-1796928821 without: the title's
/// GPU-reached memory committed 2,213 MB (median) against 4,367 (the
/// write-combined heap 949 against 1,885, the rest about 1,250 against
/// 2,482); 6 reservations of 4,581 MB made without their commit, 1,712 MB of
/// them committed at a touch and 421 MB ahead of the kernel or the card;
/// 1,402 faults found their page committed by another meanwhile (made again,
/// no harm); no access violation. The process's private commit less the
/// card's own memory: 15.3 GB (median, 15.7 at the most) against 21.5 (22.6),
/// of which about 1.9 to 2.2 GB this (the run without held 4.3 GB more of
/// Rust's big blocks). Before, in M8 (standing still, RT off, 2026-12-10)
/// with the allocator pool: 17.4 GB against 21.4, no errors.
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if FORCED.get() {
        return true;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| on_of(std::env::var_os("MUD_TITLE_COMMIT_ON_TOUCH").as_deref()))
}

/// [`on`] for the variable's value: unset or anything but `0`, on.
fn on_of(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|v| v != "0")
}

#[cfg(test)]
thread_local! {
    /// Tests: on for this thread.
    pub(super) static FORCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a reservation of `size` bytes the title asks to have committed
/// with the console protection `asked` (its GPU bits: 0x800 to 0x40000) is
/// made without its commit.
pub(crate) fn wanted(asked: u32, size: usize) -> bool {
    on() && asked & 0x7_f800 != 0 && size >= LEAST
}

/// The ranges: start, end, the reservation's base and the host protection
/// its pages are committed with.
static RANGES: RwLock<Vec<(usize, usize, usize, u32)>> = RwLock::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);

/// `[base, base + len)`, reserved, is committed at first touch with `protect`.
pub(crate) fn reserved(base: usize, len: usize, protect: u32) {
    if base == 0 || len == 0 {
        return;
    }
    {
        let mut ranges = RANGES.write().unwrap_or_else(|e| e.into_inner());
        ranges.retain(|r| r.1 <= base || r.0 >= base + len);
        ranges.push((base, base + len, base, protect));
    }
    ANY.store(true, Relaxed);
    install();
    let c = &mudskipper_gpu::reservations::TOUCH_COUNTS;
    c[4].fetch_add(1, Relaxed);
    c[5].fetch_add(len as u64, Relaxed);
    tracing::info!(
        at = format_args!("{base:#x}"),
        mb = len >> 20,
        "title memory reserved, its pages committed at first touch (MUD_TITLE_COMMIT_ON_TOUCH)"
    );
}

/// `[at, at + len)` is something else now (a new reservation there, or the
/// title released it): no range of it is committed at touch any more.
pub(crate) fn gone(at: usize, len: usize) {
    if !ANY.load(Relaxed) {
        return;
    }
    let end = at.saturating_add(len.max(1));
    RANGES.write().unwrap_or_else(|e| e.into_inner()).retain(|r| r.1 <= at || r.0 >= end);
}

/// The range holding `at`: its base and protection.
fn range_of(at: usize) -> Option<(usize, usize, usize, u32)> {
    if !ANY.load(Relaxed) {
        return None;
    }
    // (Blocking: no writer touches title memory under the lock.)
    let ranges = RANGES.read().unwrap_or_else(|e| e.into_inner());
    ranges.iter().find(|r| r.0 <= at && at < r.1).copied()
}

/// Commits the reserved pages of `[from, to)` (in one range of base `base`)
/// with `protect`; how many bytes were committed anew.
fn commit(base: usize, from: usize, to: usize, protect: u32) -> usize {
    let mut at = from;
    let mut done = 0;
    while at < to {
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of its size.
        if unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
            break;
        }
        let end = (info.BaseAddress as usize).saturating_add(info.RegionSize).min(to);
        if info.AllocationBase as usize != base {
            break;
        }
        if info.State == MEM_RESERVE {
            // SAFETY: reserved pages of the title's reservation.
            if unsafe { VirtualAlloc(at as *const _, end - at, MEM_COMMIT, protect) }.is_null() {
                break;
            }
            done += end - at;
        }
        at = end;
    }
    done
}

/// The page at `at` (`write`: the access a write) is reserved in a range
/// committed at touch: commits its 64 KiB; whether the access can be made
/// again.
///
/// The page may be committed already: by another thread's first touch of
/// the same 64 KiB at the same moment, or a precommit (the kernel's, the
/// card's, our copies' reads of title memory), between this access's fault
/// and this handler, or between the look and the commit here. The access
/// is made again then too, when the page lets it be made: M9 of 2026-12-10
/// (play-1796877489, `MUD_WINDOW_KB=1024`) lost the title to such a fault
/// handed on, a read of the title's own code at a page committed by then
/// ("read-write" in the crash report). A committed page that does not let
/// the access be made faulted for another reason (another part of the
/// layer's guards): not ours.
pub fn commit_page(at: usize, write: bool) -> bool {
    let Some((start, end, base, protect)) = range_of(at) else {
        return false;
    };
    let from = (at & !(STEP - 1)).max(start);
    let to = ((at & !(STEP - 1)) + STEP).min(end);
    let page = at & !(PAGE - 1);
    let Some(info) = query(page) else {
        return false;
    };
    if info.AllocationBase as usize != base {
        return false;
    }
    let c = &mudskipper_gpu::reservations::TOUCH_COUNTS;
    let mut done = 0;
    if info.State == MEM_RESERVE {
        done = commit(base, from, to, protect);
        c[0].fetch_add((done / PAGE) as u64, Relaxed);
        c[1].fetch_add(done as u64, Relaxed);
    }
    // The page itself decides (a commit that stopped short of it leaves it
    // to fault on to the next handler, not again and again here).
    let made = query(page).is_some_and(|i| i.State == MEM_COMMIT && i.AllocationBase as usize == base && allows(i.Protect, write));
    if made && done == 0 {
        // Committed by another meanwhile (or before: then it faulted for a
        // protection that has changed back since).
        c[6].fetch_add(1, Relaxed);
    }
    made
}

/// The page at `page`, as the system tells it.
fn query(page: usize) -> Option<MEMORY_BASIC_INFORMATION> {
    // SAFETY: plain data the query fills in.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of its size.
    let known = unsafe { VirtualQuery(page as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
    known.then_some(info)
}

/// Whether a committed page of protection `protect` lets a read (or a
/// write: `write`) be made.
pub(crate) fn allows(protect: u32, write: bool) -> bool {
    use windows_sys::Win32::System::Memory::{
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE,
        PAGE_WRITECOPY,
    };
    if protect & PAGE_GUARD != 0 {
        return false;
    }
    let p = protect & 0xff;
    let writable = matches!(p, PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY);
    writable || (!write && matches!(p, PAGE_READONLY | PAGE_EXECUTE_READ))
}

/// What the kernel (or the card, opened in place) is about to read or write
/// at `[at, at + len)`: its pages in ranges committed at touch are committed
/// now.
pub fn precommit(at: usize, len: usize) {
    if len == 0 || !ANY.load(Relaxed) {
        return;
    }
    let end = at.saturating_add(len);
    let hits: Vec<(usize, usize, usize, u32)> = {
        let ranges = RANGES.read().unwrap_or_else(|e| e.into_inner());
        ranges.iter().filter(|r| r.0 < end && at < r.1).copied().collect()
    };
    for (start, stop, base, protect) in hits {
        let from = (at.max(start)) & !(PAGE - 1);
        let to = end.min(stop).next_multiple_of(PAGE).min(stop);
        let done = commit(base, from, to, protect);
        let c = &mudskipper_gpu::reservations::TOUCH_COUNTS;
        c[2].fetch_add(1, Relaxed);
        c[3].fetch_add(done as u64, Relaxed);
    }
}

/// Installs the handler and tells the GPU side, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn fault(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 || r.ExceptionInformation[0] > 1 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        if commit_page(r.ExceptionInformation[1], r.ExceptionInformation[0] == 1) {
            EXCEPTION_CONTINUE_EXECUTION
        } else {
            EXCEPTION_CONTINUE_SEARCH
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        mudskipper_gpu::reservations::set_commit_on_touch(commit_page, precommit);
        // SAFETY: a handler that reads the record it is given and commits
        // reserved pages of the title's.
        unsafe { AddVectoredExceptionHandler(1, Some(fault)) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On unless the variable says `0` (on by default since 2026-12-10).
    #[test]
    fn it_is_on_unless_told_off() {
        use std::ffi::OsStr;
        assert!(on_of(None));
        assert!(on_of(Some(OsStr::new("1"))));
        assert!(!on_of(Some(OsStr::new("0"))));
    }

    /// Protections that let reads and writes be made.
    #[test]
    fn protections_tell_what_they_let_be_made() {
        use windows_sys::Win32::System::Memory::{PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOMBINE};
        assert!(allows(PAGE_READWRITE | PAGE_WRITECOMBINE, true));
        assert!(allows(PAGE_READONLY, false) && !allows(PAGE_READONLY, true));
        assert!(!allows(PAGE_NOACCESS, false) && !allows(PAGE_READWRITE | PAGE_GUARD, false));
    }

    /// A page reserved so is committed by its first touch and reads zeros;
    /// what the kernel is about to write is committed before; a release
    /// forgets the range.
    #[test]
    fn a_page_is_committed_at_its_first_touch() {
        use windows_sys::Win32::System::Memory::{MEM_RELEASE, PAGE_READONLY, PAGE_READWRITE, VirtualFree, VirtualProtect};
        const LEN: usize = 4 << 20;
        // SAFETY: a fresh reservation of ours.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        reserved(base, LEN, PAGE_READWRITE);
        let state = |at: usize| {
            // SAFETY: plain query.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
            info.State
        };
        assert_eq!(state(base + 0x1_0000), MEM_RESERVE);
        // SAFETY: a page of the range: the handler commits it.
        unsafe {
            let p = (base + 0x1_0010) as *mut u32;
            assert_eq!(p.read_volatile(), 0, "a page committed reads zeros");
            p.write_volatile(7);
            assert_eq!(p.read_volatile(), 7);
        }
        assert_eq!(state(base + 0x1_0000), MEM_COMMIT);
        assert_eq!(state(base + 0x2_0000), MEM_RESERVE, "64 KiB at a time");
        // What the kernel will write: committed first, written bytes kept.
        precommit(base + 0x1_0000, 0x4_0000);
        assert_eq!(state(base + 0x4_0000), MEM_COMMIT);
        // SAFETY: as above.
        assert_eq!(unsafe { ((base + 0x1_0010) as *const u32).read_volatile() }, 7);
        // Committed by another between a fault and its handler (two first
        // touches of one 64 KiB at once, or a precommit): the access is made
        // again all the same, if the page lets it be made.
        precommit(base + 0x8_0000, 0x1000);
        assert_eq!(state(base + 0x8_0000), MEM_COMMIT);
        assert!(commit_page(base + 0x8_0010, false), "read: made again");
        assert!(commit_page(base + 0x8_0010, true), "write: made again");
        // A page a guard made read-only: a write fault is the guard's.
        let mut old = 0;
        // SAFETY: a committed page of ours.
        assert_ne!(unsafe { VirtualProtect((base + 0x8_0000) as *const _, 0x1000, PAGE_READONLY, &mut old) }, 0);
        assert!(!commit_page(base + 0x8_0010, true), "a write to a guarded page is not ours");
        assert!(commit_page(base + 0x8_0010, false));
        // Outside every range: not ours.
        assert!(!commit_page(base + LEN + 0x10, false));
        gone(base, LEN);
        assert!(range_of(base).is_none());
        // SAFETY: our reservation.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
