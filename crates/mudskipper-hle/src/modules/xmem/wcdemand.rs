//! The title's write-combined heap committed as it is used
//! (`MUD_WC_DEMAND=1`; unset: committed whole at its reservation, as before;
//! off by default since the 2026-12-06 evening merge, plan rule 1).
//! Ported from larp (`larp_gpu::wcdemand`).
//!
//! The title commits the whole heap at start (`xmem_init_memtype_heaps`,
//! the console's size for it) and its allocator hands out ranges of it. The
//! allocator keeps its books beside the heap, not in it, and takes and
//! frees through two entries of its class (`xmem_extheap_alloc_vfn`,
//! `xmem_extheap_free_vfn`; `mudskipper_game::hooks::Capacities`). Nothing of
//! the title's needs a byte of the heap outside a live allocation, and none
//! relies on an allocation's memory being cleared.
//!
//! So the heap is only reserved here ([`on_demand`], asked by
//! `XMemVirtualAlloc`), and the two entries are detoured (the app's
//! `hooks.rs`): an allocation's pages are committed when the allocator
//! hands it out ([`allocated`]), and when it is freed the pages no live
//! neighbour shares are given back ([`freeing`]). The process then holds
//! what the title has allocated, not the console's worst case: commit charge,
//! which a PC with 16 GB of RAM runs short of.
//!
//! The pages are given back before the allocator hears of the free: until
//! then no other allocation can be handed their range, and one handed a
//! neighbouring range meanwhile commits its own pages again before its
//! caller has the address.
//!
//! On the console a freed range stays readable. A read or write of the
//! heap outside a live allocation (the title's after a free, or one of
//! ours of a buffer just released) faults here; the handler commits the
//! page and has the instruction run again, counted and logged.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_DECOMMIT, VirtualAlloc, VirtualFree};

/// The host's page.
const PAGE: usize = 4096;

/// Whether it is wanted: `MUD_WC_DEMAND=1`. Mudskipper(1) had it on by
/// default after an A/B at one spot on an AMD card (no harm, less commit);
/// off by default again since the 2026-12-06 evening merge, plan rule 1: on
/// by default only once the NVIDIA card's A/B is in too. The detours are
/// placed only then; without them ([`arm`]) nothing here acts.
pub fn wanted() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
    *ON.get_or_init(|| std::env::var_os("MUD_WC_DEMAND").is_none_or(|v| v != "0"))
}

/// The title's allocator object for the heap, 0 until [`arm`].
static ALLOCATOR: AtomicUsize = AtomicUsize::new(0);
/// The heap's reservation and the protection its pages are committed with,
/// zeros until [`reserved`].
static RANGE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static PROTECT: AtomicUsize = AtomicUsize::new(0);
/// Live allocations by address: their lengths.
static LIVE: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
/// Bytes committed now and at most, pages committed by the handler, and
/// commits the host refused.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The detours on the allocator's entries are in place for the allocator
/// object at `allocator`: from now on the heap's reservation is not
/// committed. Call before the title runs.
pub fn arm(allocator: usize) {
    ALLOCATOR.store(allocator, Relaxed);
}

/// Whether the detours are in place ([`arm`]): a reservation of the heap
/// is then made without its commit.
pub(super) fn armed() -> bool {
    ALLOCATOR.load(Relaxed) != 0
}

/// The heap was reserved at `[base, base + len)`, its pages to be
/// committed with the host protection `protect`.
pub(super) fn reserved(base: usize, len: usize, protect: u32) {
    PROTECT.store(protect as usize, Relaxed);
    RANGE[1].store(base + len, Relaxed);
    RANGE[0].store(base, Relaxed);
    install();
    tracing::info!(
        at = format_args!("{base:#x}"),
        mb = len >> 20,
        "write-combined heap: reserved, its pages committed as the title allocates (MUD_WC_DEMAND)"
    );
}

fn in_range(at: usize) -> bool {
    let base = RANGE[0].load(Relaxed);
    base != 0 && base <= at && at < RANGE[1].load(Relaxed)
}

fn live() -> std::sync::MutexGuard<'static, BTreeMap<usize, usize>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The allocator object `allocator` handed out `[at, at + len)`: its pages
/// are committed before the caller has the address.
pub fn allocated(allocator: usize, at: usize, len: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let len = len.max(1);
    let (from, to) = (at & !(PAGE - 1), (at + len).next_multiple_of(PAGE));
    let mut live = live();
    live.insert(at, len);
    // (`MUD_TITLE_COMMIT_ON_TOUCH`: committed page by page at first touch
    // instead, `super::touch`.)
    if super::touch::on() {
        return;
    }
    // (It sets the protection of pages already committed: the GPU side's
    // quiet blocks there, read-only, opened first, `MUD_ASK_COLD`.)
    mudskipper_gpu::title_memory_recommitting(from, to - from);
    // SAFETY: pages of the heap's reservation; committing a committed page
    // leaves its contents as they are.
    let done = unsafe { VirtualAlloc(from as *const _, to - from, MEM_COMMIT, PROTECT.load(Relaxed) as u32) };
    if done.is_null() {
        let error = std::io::Error::last_os_error();
        COUNTS[3].fetch_add(1, Relaxed);
        tracing::error!(at = format_args!("{at:#x}"), len, %error, "write-combined heap: an allocation's pages could not be committed");
        return;
    }
    let now = COUNTS[0].fetch_add((to - from) as u64, Relaxed) + (to - from) as u64;
    let most = COUNTS[1].fetch_max(now, Relaxed).max(now);
    // Said at each new 128 MiB high.
    if now == most && now >> 27 != (now - (to - from) as u64) >> 27 {
        tracing::info!(
            mb = now >> 20,
            touched_pages = COUNTS[2].load(Relaxed),
            refused = COUNTS[3].load(Relaxed),
            "write-combined heap: committed for live allocations, a new high (MUD_WC_DEMAND)"
        );
    }
}

/// The allocator object `allocator` is about to free the allocation at
/// `at`: the pages no live neighbour shares are given back.
pub fn freeing(allocator: usize, at: usize) {
    if at == 0 || allocator != ALLOCATOR.load(Relaxed) || !in_range(at) {
        return;
    }
    let mut live = live();
    let Some(len) = live.remove(&at) else {
        return;
    };
    let (from, to) = pages_to_free(&live, at, len);
    // What the commit counted and this does not give back stays counted
    // with the neighbours that share it: the figure is pages, not bytes
    // asked for, and a page two allocations share was counted by each.
    COUNTS[0].fetch_sub(((at + len).next_multiple_of(PAGE) - (at & !(PAGE - 1))) as u64, Relaxed);
    if from < to {
        // (The GPU side's quiet blocks there, read-only, opened and forgotten
        // first: the pages committed again later are new, `MUD_ASK_COLD`.)
        mudskipper_gpu::title_memory_recommitting(from, to - from);
        // SAFETY: whole pages of the heap's reservation that no live
        // allocation reaches; the allocator has not freed the range yet,
        // so none is handed it meanwhile.
        unsafe { VirtualFree(from as *mut _, to - from, MEM_DECOMMIT) };
    }
}

/// The whole pages of `[at, at + len)` that no allocation of `live` (which
/// no longer holds it) reaches.
fn pages_to_free(live: &BTreeMap<usize, usize>, at: usize, len: usize) -> (usize, usize) {
    let below = live.range(..at).next_back().map_or(0, |(&a, &n)| a + n);
    let above = live.range(at..).next().map_or(usize::MAX, |(&a, _)| a);
    let from = (at & !(PAGE - 1)).max(below.next_multiple_of(PAGE));
    let to = (at + len).next_multiple_of(PAGE).min(above & !(PAGE - 1));
    (from, to)
}

/// Installs the handler for an access of the heap outside a live
/// allocation, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn outside(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        if what > 1 || !in_range(at) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // Only a page that is not committed: a committed one with a
        // protection another part of the layer set (its guards) is theirs.
        // One committed since the access faulted (another thread's touch, an
        // allocation, `touch`'s commit) that lets it be made: made again
        // (`touch::commit_page`: handed on, such a fault lost the title in
        // M9 of 2026-12-10).
        use windows_sys::Win32::System::Memory::{MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery};
        let page = at & !(PAGE - 1);
        // SAFETY: MEMORY_BASIC_INFORMATION is plain data.
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: queries the process's own address space into `mbi`.
        let known = unsafe { VirtualQuery(page as *const _, &mut mbi, size_of::<MEMORY_BASIC_INFORMATION>()) } != 0;
        if known && mbi.State == MEM_COMMIT && super::touch::allows(mbi.Protect, what == 1) {
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        if !known || mbi.State != MEM_RESERVE {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: a page of the heap's reservation. No lock is taken: a
        // free giving the same page back at this moment leaves it to fault
        // once more.
        if unsafe { VirtualAlloc(page as *const _, PAGE, MEM_COMMIT, PROTECT.load(Relaxed) as u32) }.is_null() {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let n = COUNTS[2].fetch_add(1, Relaxed) + 1;
        if n <= 8 || n.is_power_of_two() {
            tracing::warn!(
                n,
                at = format_args!("{at:#x}"),
                code = format_args!("{:#x}", r.ExceptionAddress as usize),
                write = what == 1,
                "write-combined heap: an access outside a live allocation, its page committed (MUD_WC_DEMAND)"
            );
        }
        EXCEPTION_CONTINUE_EXECUTION
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits
    // memory of ours.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(outside));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_gives_back_only_pages_no_live_neighbour_reaches() {
        let mut live = BTreeMap::new();
        // Neighbours ending inside the first page and starting in the last.
        live.insert(0x1000, 0x800);
        live.insert(0x5800, 0x100);
        assert_eq!(pages_to_free(&live, 0x1800, 0x4000), (0x2000, 0x5000));
        // Alone: every page it touches.
        assert_eq!(pages_to_free(&BTreeMap::new(), 0x1800, 0x10), (0x1000, 0x2000));
        // Inside one page shared with a neighbour: nothing.
        let mut live = BTreeMap::new();
        live.insert(0x1000, 0x10);
        let (from, to) = pages_to_free(&live, 0x1100, 0x10);
        assert!(from >= to);
    }
}
