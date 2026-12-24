//! Three hot spots of the title's own threads on build 1.0.2.1, answered by the layer
//! (`CMAC_TTAS_SPINFIX`, on unless `0`, `off`, `false` or `no`):
//!
//! - its recursive lock (`sysCriticalSectionToken::Lock`, +0x4b40) spins with a locked
//!   compare-and-swap up to a thousand times, so every waiting thread keeps pulling the lock's cache
//!   line from the one that holds it. Here a waiting thread only reads until the lock looks free,
//!   with a pause between the reads, then goes to the title's own slow wait as before
//!   (`CMAC_TTAS_SPIN_CAP`, 0 to 16384: the most reads; 1024, or 512 where Intel's pause is long);
//! - its job queue's pop (+0x4d9da60) tries again at once when another thread was first; here with
//!   a pause;
//! - its frame heap's allocation (+0x31e30) works its alignment out with 64-bit divisions; here
//!   without. What it cannot answer goes to the title's own function. A thread that asks before the
//!   title laid the heap out waits for it instead of stopping the title (ours, 2026-12-24,
//!   [`frameheap_awaited`]).
//!
//! Each site's bytes are compared first; one that differs is left alone, the other two still go in.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `apps/larp/src/hooks.rs` (`LARP_TTAS_SPINFIX`), with its addresses
//! (`crates/larp-game/src/hooks.rs` `SpinFixes`), the processor test of
//! `crates/larp-core/src/thread_policy.rs` and its tests; its default (on) is kept. Not taken: the
//! opt-in spin floor (`LARP_CS_SPIN_FLOOR`). What it is worth in frame time or processor use was
//! not measured here. Ported 2026-12-22.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use cmac_game::hooks::Function;

/// The sites and data of build 1.0.2.1 (offsets in its image).
#[derive(Debug, Clone, Copy)]
struct SpinFixes {
    /// `sysCriticalSectionToken::Lock`: the recursive critical section.
    critical_lock: Function,
    /// Its slow wait, called once the spinning is over.
    critical_slow_wait: usize,
    /// The `GetCurrentThreadId` thunk, and where the title keeps its answer in its thread block.
    get_current_tid: usize,
    tls_tid_at: usize,
    /// The 2048-slot job queue's pop.
    mpmc_pop: Function,
    /// The frame heap's allocation and its data.
    frameheap_alloc: Function,
    frameheap_align_table: usize,
    frameheap_bias: usize,
    frameheap_base: usize,
    frameheap_buffers: usize,
    frameheap_buffer_stride: usize,
    frameheap_state: usize,
}

const FIXES: SpinFixes = SpinFixes {
    // push r15, r14, rsi, rdi, rbp, rbx; sub rsp, 28h.
    critical_lock: Function {
        rva: 0x4B40,
        entry: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28],
        rip_relative: &[],
    },
    critical_slow_wait: 0xA7_C330,
    get_current_tid: 0x10D_65A0,
    tls_tid_at: 0x1454,
    // mov eax, [rcx+4]; mov r8d, eax; mov edx, eax.
    mpmc_pop: Function { rva: 0x4D9_DA60, entry: &[0x8B, 0x41, 0x04, 0x41, 0x89, 0xC0, 0x89, 0xC2], rip_relative: &[] },
    // push r15..rbx; sub rsp, 38h.
    frameheap_alloc: Function {
        rva: 0x3_1E30,
        entry: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38],
        rip_relative: &[],
    },
    frameheap_align_table: 0x620_85C0,
    frameheap_bias: 0x77A_E2A0,
    frameheap_base: 0x77A_E310,
    frameheap_buffers: 0x77A_E1D0,
    frameheap_buffer_stride: 0x18,
    frameheap_state: 0x77A_E340,
};
const TTAS_SPINFIX_OPT: &str = "CMAC_TTAS_SPINFIX";
const CS_FREE_OWNER: u64 = 0xFFFF_FFFF_0000_0000;
const CS_TTAS_SPIN_CAP_DEFAULT: u32 = 1024;
/// Calibrated default on Intel hybrid / 12th-gen+ P-cores where `PAUSE`
/// stalls ~140 cycles (~2.2x AMD Zen 4/5's ~65 cycles).
const CS_TTAS_SPIN_CAP_INTEL_DEFAULT: u32 = 512;

#[inline]
fn resolve_cs_ttas_spin_cap(override_raw: Option<&str>, intel_long_pause: bool) -> (Option<u32>, u32) {
    let explicit = override_raw
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v <= 16_384);
    let default = if intel_long_pause {
        CS_TTAS_SPIN_CAP_INTEL_DEFAULT
    } else {
        CS_TTAS_SPIN_CAP_DEFAULT
    };
    (explicit, default)
}

#[inline]
fn cs_ttas_spin_cap() -> (Option<u32>, u32) {
    static CAP: std::sync::OnceLock<(Option<u32>, u32)> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        resolve_cs_ttas_spin_cap(
            std::env::var("CMAC_TTAS_SPIN_CAP").ok().as_deref(),
            intel_long_pause(),
        )
    })
}

/// Whether this processor is one of Intel's whose `pause` takes about twice as long as AMD's: a
/// hybrid, or the 12th generation and later.
fn intel_long_pause() -> bool {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    let leaf0 = __cpuid(0);
    // "GenuineIntel", as ebx, edx, ecx hold it.
    if (leaf0.ebx, leaf0.edx, leaf0.ecx) != (0x756e_6547, 0x4965_6e69, 0x6c65_746e) {
        return false;
    }
    let leaf1 = if leaf0.eax >= 1 { __cpuid(1).eax } else { 0 };
    let leaf7 = if leaf0.eax >= 7 { __cpuid_count(7, 0).edx } else { 0 };
    is_intel_hybrid_or_12th_plus(leaf1, leaf7)
}

/// The rule by itself, for an Intel processor's CPUID leaves 1 (`eax`) and 7 (`edx`).
fn is_intel_hybrid_or_12th_plus(leaf1_eax: u32, leaf7_edx: u32) -> bool {
    // CPUID.(EAX=07H, ECX=0):EDX[15] marks hybrid Intel parts.
    if leaf7_edx & (1 << 15) != 0 {
        return true;
    }
    let base_family = (leaf1_eax >> 8) & 0xF;
    let family = if base_family == 0xF { base_family + ((leaf1_eax >> 20) & 0xFF) } else { base_family };
    if family != 6 {
        return family > 6;
    }
    let model = (((leaf1_eax >> 16) & 0xF) << 4) | ((leaf1_eax >> 4) & 0xF);
    // The 12th generation and later (Alder Lake 0x97, 0x9A and 0xBE to Panther Lake's 0xCC and up);
    // not the 10th and 11th (0xA5, 0xA7).
    matches!(model, 0x97 | 0x9A | 0xAA | 0xAC | 0xB5 | 0xB7 | 0xBA | 0xBD | 0xBE | 0xBF | 0xC5 | 0xC6 | 0xCC..=0xFF)
}

const MPMC_RING_MASK: u32 = 0x7FF;
const MPMC_RING_STRIDE: u32 = 0x800;

// Initialized once before any title entry is patched. Only the installer
// needs the duplicate-install guard.
static SPIN_CLAIMED: AtomicBool = AtomicBool::new(false);
static TLS_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);
static TID_OFFSET: AtomicUsize = AtomicUsize::new(0);
static GET_TID: AtomicUsize = AtomicUsize::new(0);
static SLOW_WAIT: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_ALIGN_TABLE: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_BIAS: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_BASE: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_BUFFERS: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_STATE: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_BUFFER_STRIDE: AtomicUsize = AtomicUsize::new(0);
static FRAMEHEAP_ALLOC_ORIG: AtomicUsize = AtomicUsize::new(0);

fn ttas_spinfix_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let parse_opt = |name: &str| -> Option<bool> {
            let v = std::env::var(name).ok()?;
            match v.trim().to_ascii_lowercase().as_str() {
                "0" | "false" | "off" | "no" => Some(false),
                "1" | "true" | "on" | "yes" => Some(true),
                _ => None,
            }
        };
        parse_opt(TTAS_SPINFIX_OPT).unwrap_or(true)
    })
}

#[cfg(all(target_arch = "x86_64", target_os = "windows"))]
#[inline]
fn current_tls_array() -> usize {
    let array: usize;
    // SAFETY: reads ThreadLocalStoragePointer from Win64 TEB `gs:[0x58]`.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly)) };
    array
}

#[cfg(not(all(target_arch = "x86_64", target_os = "windows")))]
#[inline]
fn current_tls_array() -> usize {
    0
}

#[cold]
#[inline(never)]
fn fetch_title_tid(slot: *mut u32, thunk: &AtomicUsize) -> u32 {
    // SAFETY: the installer publishes the title's thread ID thunk and
    // only a mapped, thread-local cache field is passed for writeback.
    let get_tid: extern "system" fn() -> u32 =
        unsafe { std::mem::transmute(thunk.load(Ordering::Relaxed)) };
    let tid = get_tid();
    if !slot.is_null() {
        unsafe { slot.write(tid) };
    }
    tid
}

#[inline(always)]
fn resolve_title_tid(
    index: u32,
    array: impl FnOnce() -> usize,
    offset: &AtomicUsize,
    thunk: &AtomicUsize,
) -> u32 {
    if index != u32::MAX {
        let tls = array();
        if tls != 0 {
            // SAFETY: the OS-assigned title TLS index selects this thread's block.
            let block = unsafe { *((tls as *const usize).add(index as usize)) };
            if block != 0 {
                let slot = (block + offset.load(Ordering::Relaxed)) as *mut u32;
                let cached = unsafe { slot.read() };
                if cached != u32::MAX {
                    return cached;
                }
                return fetch_title_tid(slot, thunk);
            }
        }
    }
    fetch_title_tid(std::ptr::null_mut(), thunk)
}

#[inline(always)]
fn try_cs(lock: usize, tid: u32) -> Result<(), u64> {
    // SAFETY: the guest token is aligned and only the owner writes depth.
    let owner = unsafe { &*(lock as *const AtomicU64) };
    let depth = (lock + 0x10) as *mut u32;
    let seen = owner.load(Ordering::Relaxed);
    if (seen >> 32) as u32 == tid {
        unsafe { depth.write(depth.read().wrapping_add(1)) };
        return Ok(());
    }
    if seen != CS_FREE_OWNER {
        return Err(seen);
    }
    owner.compare_exchange(
        CS_FREE_OWNER,
        ((tid as u64) << 32) | 1,
        Ordering::Acquire,
        Ordering::Relaxed,
    )?;
    unsafe { depth.write(1) };
    Ok(())
}

#[inline(always)]
fn acquire_critical_section_ttas(
    lock: usize,
    tid: u32,
    slow_wait: impl FnMut(usize, u32, u64) -> u64,
) {
    if let Err(observed) = try_cs(lock, tid) {
        contended(lock, tid, observed, slow_wait);
    }
}

#[cold]
#[inline(never)]
fn contended(
    lock: usize,
    tid: u32,
    mut observed: u64,
    mut slow_wait: impl FnMut(usize, u32, u64) -> u64,
) {
    let owner_word = unsafe { &*(lock as *const AtomicU64) };
    let recursion = (lock + 0x10) as *mut u32;
    let spin_cap = unsafe { *((lock + 0x1c) as *const u32) };
    let desired = ((tid as u64) << 32) | 1;
    let (cap, default_cap) = cs_ttas_spin_cap();
    let mut rem = spin_cap.min(cap.unwrap_or(default_cap));
    let mut backoff = 1u32;
    while rem > 0 {
        if observed == CS_FREE_OWNER {
            match owner_word.compare_exchange_weak(
                CS_FREE_OWNER,
                desired,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    // SAFETY: lock just acquired by this thread.
                    unsafe { *recursion = 1 };
                    return;
                }
                Err(cur) => observed = cur,
            }
        } else {
            for _ in 0..backoff {
                std::hint::spin_loop();
            }
            if backoff < 4 {
                backoff <<= 1;
            }
            observed = owner_word.load(Ordering::Relaxed);
            rem -= 1;
        }
    }

    loop {
        while observed != CS_FREE_OWNER {
            let waited = slow_wait(lock, tid, observed);
            if (waited as u8) != 0 {
                return;
            }
            observed = owner_word.load(Ordering::Relaxed);
        }
        match owner_word.compare_exchange(
            CS_FREE_OWNER,
            desired,
            Ordering::Acquire,
            Ordering::Relaxed,
        ) {
            Ok(_) => {
                // SAFETY: lock just acquired by this thread.
                unsafe { *recursion = 1 };
                return;
            }
            Err(cur) => observed = cur,
        }
    }
}

extern "system" fn critical_lock_hook(lock: usize) {
    let tid = resolve_title_tid(
        TLS_INDEX.load(Ordering::Acquire),
        current_tls_array,
        &TID_OFFSET,
        &GET_TID,
    );
    acquire_critical_section_ttas(lock, tid, |l, t, obs| {
        // SAFETY: verified title slow waiter returns completion in AL.
        let slow_wait: extern "system" fn(usize, u32, u64) -> u64 =
            unsafe { std::mem::transmute(SLOW_WAIT.load(Ordering::Relaxed)) };
        slow_wait(l, t, obs)
    });
}

/// Bounded 2048-slot Vyukov MPMC queue pop matching `0x4D9DA60`, adding `PAUSE` on contention retries.
#[inline]
extern "system" fn mpmc_pop_hook(queue: usize) -> u64 {
    // SAFETY: `queue` layout verified at `0x4D9DA60`.
    let dequeue_pos = unsafe { &*((queue + 0x04) as *const std::sync::atomic::AtomicU32) };
    let seqs = (queue + 0x08) as *const std::sync::atomic::AtomicU32;
    let items = (queue + 0x2008) as *const u64;

    let mut pos = dequeue_pos.load(Ordering::Relaxed);
    loop {
        let idx = (pos & MPMC_RING_MASK) as usize;
        // SAFETY: `idx < 2048`.
        let seq_cell = unsafe { &*seqs.add(idx) };
        let expected = pos.wrapping_add(1);
        let seq = seq_cell.load(Ordering::Acquire);
        let diff = seq.wrapping_sub(expected) as i32;
        if diff == 0 {
            match dequeue_pos.compare_exchange_weak(
                pos,
                expected,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    // SAFETY: slot `idx` is exclusively claimed by this consumer until `seq_cell` store.
                    let item = unsafe { *items.add(idx) };
                    seq_cell.store(pos.wrapping_add(MPMC_RING_STRIDE), Ordering::Release);
                    return item;
                }
                Err(new_pos) => {
                    std::hint::spin_loop();
                    pos = new_pos;
                }
            }
        } else if diff < 0 {
            return 0;
        } else {
            std::hint::spin_loop();
            pos = dequeue_pos.load(Ordering::Relaxed);
        }
    }
}

#[inline]
fn binary_gcd_u64(mut u: u64, mut v: u64) -> u64 {
    if u == 0 {
        return v;
    }
    if v == 0 {
        return u;
    }
    let shift = (u | v).trailing_zeros();
    u >>= u.trailing_zeros();
    loop {
        v >>= v.trailing_zeros();
        if u > v {
            std::mem::swap(&mut u, &mut v);
        }
        v -= u;
        if v == 0 {
            return u << shift;
        }
    }
}

#[inline]
fn frameheap_lcm_exact(table_align: u64, caller_align: u64) -> Option<u64> {
    if table_align == 0 || caller_align == 0 {
        return None;
    }
    if table_align.is_power_of_two()
        && caller_align.is_power_of_two()
        && (table_align.trailing_zeros() + caller_align.trailing_zeros() < 64)
    {
        return Some(table_align.max(caller_align));
    }
    if table_align == 0x30 && caller_align.is_power_of_two() && caller_align <= (1u64 << 57) {
        return Some(if caller_align <= 16 { 0x30 } else { caller_align * 3 });
    }
    let g = binary_gcd_u64(table_align, caller_align);
    let lcm = table_align.wrapping_mul(caller_align) / g;
    (lcm != 0).then_some(lcm)
}

#[inline]
fn rem_fast_u64(x: u64, align: u64) -> u64 {
    if align.is_power_of_two() {
        x & (align - 1)
    } else if align == 0x30 {
        x % 0x30
    } else if align == 0x60 {
        x % 0x60
    } else if align == 0xC0 {
        x % 0xC0
    } else {
        x % align
    }
}

#[inline]
fn frameheap_align_up_exact(off: u64, delta: u64, align: u64) -> u64 {
    let sum = delta.wrapping_add(off);
    if rem_fast_u64(sum, align) == 0 {
        off
    } else {
        let a = align.wrapping_add(sum).wrapping_sub(1);
        let b = align.wrapping_add(off).wrapping_sub(1);
        b.wrapping_sub(rem_fast_u64(a, align))
    }
}

#[inline]
fn frameheap_align_down_exact(off: u64, delta: u64, align: u64) -> u64 {
    let sum = delta.wrapping_add(off);
    off.wrapping_sub(rem_fast_u64(sum, align))
}

#[inline]
fn frameheap_bump_cas(
    state_slot: &std::sync::atomic::AtomicU64,
    size32: u32,
    is_reverse: bool,
    delta: u64,
    lcm: u64,
) -> Option<u32> {
    let mut state = state_slot.load(Ordering::Relaxed);
    if !is_reverse {
        loop {
            let low32 = state as u32 as u64;
            let high32 = (state >> 32) as u32;
            let aligned = frameheap_align_up_exact(low32, delta, lcm) as u32;
            let end = aligned.wrapping_add(size32);
            if (end as i32) > (high32 as i32) {
                return None;
            }
            let next = (end as i32 as i64 as u64) | (state & 0xFFFF_FFFF_0000_0000);
            match state_slot.compare_exchange_weak(
                state,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(aligned),
                Err(cur) => {
                    std::hint::spin_loop();
                    state = cur;
                }
            }
        }
    } else {
        loop {
            let top = ((state >> 32) as u32).wrapping_sub(size32) & 0xFFFF_FF80;
            let aligned = frameheap_align_down_exact(top as u64, delta, lcm) as u32;
            if (state as i32) > (aligned as i32) {
                return None;
            }
            let next = (state as i32 as i64 as u64) | ((aligned as u64) << 32);
            match state_slot.compare_exchange_weak(
                state,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(aligned),
                Err(cur) => {
                    std::hint::spin_loop();
                    state = cur;
                }
            }
        }
    }
}

#[cold]
#[inline(never)]
fn frameheap_fallback(size: u64, reverse: u64, class: u64, align: u64, heap: u64) -> u64 {
    let trampoline = FRAMEHEAP_ALLOC_ORIG.load(Ordering::Acquire);
    assert_ne!(trampoline, 0, "missing frameheap trampoline");
    // SAFETY: installed before title execution with the stock five-argument ABI.
    let original: extern "system" fn(u64, u64, u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(trampoline) };
    original(size, reverse, class, align, heap)
}

extern "system" fn frameheap_alloc_hook(
    size: u64,
    is_reverse: u64,
    class_idx: u64,
    caller_align: u64,
    heap_idx: u64,
) -> u64 {
    let class = (class_idx as u32) as usize;
    // SAFETY: `frameheap_align_table` holds `u64` alignment entries indexed by `class_idx`.
    let table_align =
        unsafe { *((FRAMEHEAP_ALIGN_TABLE.load(Ordering::Relaxed) + class * 8) as *const u64) };
    let Some(lcm) = frameheap_lcm_exact(table_align, caller_align) else {
        return frameheap_fallback(size, is_reverse, class_idx, caller_align, heap_idx);
    };

    let heap = (heap_idx as u32) as usize;
    // SAFETY: `g_frameheap` arrays are indexed by `heap_idx` (`u32`).
    let (delta, heap_base, state_slot) = unsafe {
        let bias = *((FRAMEHEAP_BIAS.load(Ordering::Relaxed) + heap * 4) as *const u32) as u64;
        let heap_base = *((FRAMEHEAP_BASE.load(Ordering::Relaxed) + heap * 8) as *const u64);
        let buf_base = *((FRAMEHEAP_BUFFERS.load(Ordering::Relaxed)
            + heap * FRAMEHEAP_BUFFER_STRIDE.load(Ordering::Relaxed))
            as *const u64);
        let state_slot = &*((FRAMEHEAP_STATE.load(Ordering::Relaxed) + heap * 8)
            as *const std::sync::atomic::AtomicU64);
        (
            bias.wrapping_add(heap_base).wrapping_sub(buf_base),
            heap_base,
            state_slot,
        )
    };

    match frameheap_bump_cas(state_slot, size as u32, (is_reverse as u8) != 0, delta, lcm) {
        Some(offset) => (offset as u64).wrapping_add(heap_base),
        // (Laid out meanwhile: the title's own function then takes from it.)
        None if heap_base == 0 && !frameheap_awaited(|| frameheap_laid_out(heap)) => {
            tracing::error!(heap, size, "frame heap: still not laid out, the title stops here");
            frameheap_fallback(size, is_reverse, class_idx, caller_align, heap_idx)
        }
        None => frameheap_fallback(size, is_reverse, class_idx, caller_align, heap_idx),
    }
}

/// Whether the title has given frame heap `heap` its memory: its buffers, its base and its room.
fn frameheap_laid_out(heap: usize) -> bool {
    // SAFETY: as in [`frameheap_alloc_hook`], read anew each time: another thread writes them.
    unsafe {
        let base = (FRAMEHEAP_BASE.load(Ordering::Relaxed) + heap * 8) as *const u64;
        let buffer = (FRAMEHEAP_BUFFERS.load(Ordering::Relaxed)
            + heap * FRAMEHEAP_BUFFER_STRIDE.load(Ordering::Relaxed)) as *const u64;
        let state = &*((FRAMEHEAP_STATE.load(Ordering::Relaxed) + heap * 8) as *const std::sync::atomic::AtomicU64);
        base.read_volatile() != 0 && buffer.read_volatile() != 0 && state.load(Ordering::Acquire) != 0
    }
}

/// 2026-12-24 (ours). The title draws its loading screen on one thread for about two seconds before
/// another lays the frame heaps out. A draw of that time whose shared block needs memory of them
/// asks a heap with no room, and the title stops itself (`int3` at +0x31f50): seen in one start of
/// 128, with every heap still zero in the dump. Such a thread waits here for the heap instead, for
/// a bounded time: should the other thread be waiting for this one, it ends as it did before.
/// Whether the heap was there in time.
#[cold]
#[inline(never)]
fn frameheap_awaited(laid_out: impl Fn() -> bool) -> bool {
    const MOST: std::time::Duration = std::time::Duration::from_secs(15);
    let began = std::time::Instant::now();
    tracing::warn!("frame heap: asked for memory before the title laid it out; this thread waits for it");
    while !laid_out() {
        if began.elapsed() >= MOST {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // (Its fields are written one after another.)
    std::thread::sleep(std::time::Duration::from_millis(5));
    tracing::info!(ms = began.elapsed().as_millis() as u64, "frame heap: laid out, the thread goes on");
    true
}

/// Puts the three in, unless `CMAC_TTAS_SPINFIX=0`. Call before the title runs, and after whatever
/// compares the lock's first bytes (`cmac_hle::water_order`, `cmac_hle::weather`).
pub fn install(blake3_hex: &str, base: usize) {
    if !ttas_spinfix_enabled() {
        tracing::info!("hook: the title's lock, job queue and frame heap left as they are ({TTAS_SPINFIX_OPT}=0)");
        return;
    }
    if blake3_hex != crate::title_opt::TITLE_IMAGE_BLAKE3 {
        tracing::warn!("hook: none for this build ({TTAS_SPINFIX_OPT})");
        return;
    }
    let fixes = FIXES;
    if SPIN_CLAIMED
        .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        tracing::warn!("hook: {TTAS_SPINFIX_OPT} already initialized");
        return;
    }
    TID_OFFSET.store(fixes.tls_tid_at, Ordering::Relaxed);
    GET_TID.store(base + fixes.get_current_tid, Ordering::Relaxed);
    SLOW_WAIT.store(base + fixes.critical_slow_wait, Ordering::Relaxed);
    FRAMEHEAP_ALIGN_TABLE.store(base + fixes.frameheap_align_table, Ordering::Relaxed);
    FRAMEHEAP_BIAS.store(base + fixes.frameheap_bias, Ordering::Relaxed);
    FRAMEHEAP_BASE.store(base + fixes.frameheap_base, Ordering::Relaxed);
    FRAMEHEAP_BUFFERS.store(base + fixes.frameheap_buffers, Ordering::Relaxed);
    FRAMEHEAP_STATE.store(base + fixes.frameheap_state, Ordering::Relaxed);
    FRAMEHEAP_BUFFER_STRIDE.store(fixes.frameheap_buffer_stride, Ordering::Relaxed);
    TLS_INDEX.store(
        cmac_loader::title_tls_index().unwrap_or(u32::MAX),
        Ordering::Release,
    );

    // SAFETY: known mapped image, before title execution. State is published above.
    let [lock_ok, mpmc_ok, heap_ok] = unsafe { install_spin_sites(base, &fixes, &FRAMEHEAP_ALLOC_ORIG) };
    match (&lock_ok, &mpmc_ok, &heap_ok) {
        (Ok(()), Ok(()), Ok(())) => tracing::info!(
            "hook: {TTAS_SPINFIX_OPT} active (0x{:x} TTAS lock, 0x{:x} MPMC pause, 0x{:x} DIV-free frameheap)",
            fixes.critical_lock.rva,
            fixes.mpmc_pop.rva,
            fixes.frameheap_alloc.rva
        ),
        _ => tracing::warn!(
            "hook: {TTAS_SPINFIX_OPT} partial status: lock={lock_ok:?}, mpmc={mpmc_ok:?}, frameheap={heap_ok:?}"
        ),
    }
}

/// Each loader call compares its own exact entry bytes before writing. A mismatch
/// returns OtherCode for that site and leaves the other two independent.
///
/// # Safety
/// The three sites must be mapped and idle. Publish the hook state and the
/// frameheap trampoline slot before allowing any title code to run.
unsafe fn install_spin_sites(
    base: usize,
    fixes: &SpinFixes,
    original: &AtomicUsize,
) -> [Result<(), cmac_loader::DetourError>; 3] {
    // SAFETY: mapped title sites with matching hook signatures, as required above.
    unsafe {
        [
            cmac_loader::replace(
                base + fixes.critical_lock.rva,
                fixes.critical_lock.entry,
                critical_lock_hook as *const () as usize,
            ),
            cmac_loader::replace(
                base + fixes.mpmc_pop.rva,
                fixes.mpmc_pop.entry,
                mpmc_pop_hook as *const () as usize,
            ),
            cmac_loader::detour(
                base + fixes.frameheap_alloc.rva,
                fixes.frameheap_alloc.entry,
                fixes.frameheap_alloc.rip_relative,
                frameheap_alloc_hook as *const () as usize,
                original,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spin_sites_skip_only_the_mismatched_prologue() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };

        let mut fixes = FIXES;
        fixes.critical_lock.rva = 0x100;
        fixes.mpmc_pop.rva = 0x200;
        fixes.frameheap_alloc.rva = 0x300;
        let sites = [fixes.critical_lock, fixes.mpmc_pop, fixes.frameheap_alloc];
        // SAFETY: all synthetic sites fit in this private page. Never execute
        // the jumps or publish the test trampoline to the live hooks.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 4096, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).cast::<u8>();
            assert!(!page.is_null());
            for bad in sites {
                for site in sites {
                    std::ptr::copy_nonoverlapping(site.entry.as_ptr(), page.add(site.rva), site.entry.len());
                }
                *page.add(bad.rva + bad.entry.len() - 1) ^= 1;
                let original = AtomicUsize::new(0);
                let results = install_spin_sites(page as usize, &fixes, &original);
                for (site, result) in sites.into_iter().zip(results) {
                    if site.rva == bad.rva {
                        assert!(matches!(result, Err(cmac_loader::DetourError::OtherCode(_))));
                        assert_eq!(*page.add(site.rva), site.entry[0]);
                    } else {
                        result.unwrap();
                        assert_eq!(*page.add(site.rva), 0xe9);
                    }
                }
                assert_eq!(original.load(Ordering::Acquire) != 0, bad.rva != fixes.frameheap_alloc.rva);
            }
            VirtualFree(page.cast(), 0, MEM_RELEASE);
        }
    }

    #[repr(C, align(8))]
    struct MockCritSec {
        owner: AtomicU64,
        wait_sema: u64,
        recursion: u32,
        pad: [u32; 2],
        spin_cap: u32,
    }

    #[test]
    fn ttas_critical_section_recursion_and_slow_wait() {
        let mut cs = MockCritSec {
            owner: AtomicU64::new(CS_FREE_OWNER),
            wait_sema: 0,
            recursion: 0,
            pad: [0; 2],
            spin_cap: 16,
        };
        let addr = (&raw mut cs) as usize;
        acquire_critical_section_ttas(addr, 42, |_, _, _| unreachable!());
        assert_eq!(cs.owner.load(Ordering::Relaxed), (42u64 << 32) | 1);
        assert_eq!(cs.recursion, 1);
        acquire_critical_section_ttas(addr, 42, |_, _, _| unreachable!());
        assert_eq!(cs.recursion, 2);

        cs.owner.store((42u64 << 32) | 0x1234, Ordering::Relaxed);
        cs.recursion = u32::MAX;
        assert_eq!(try_cs(addr, 42), Ok(()));
        assert_eq!(cs.recursion, 0);
        assert_eq!(cs.owner.load(Ordering::Relaxed), (42u64 << 32) | 0x1234);

        let mut contended = MockCritSec {
            owner: AtomicU64::new((99u64 << 32) | 1),
            wait_sema: 0,
            recursion: 1,
            pad: [0; 2],
            spin_cap: 4,
        };
        let c_addr = (&raw mut contended) as usize;
        let mut slow_calls = 0u32;
        acquire_critical_section_ttas(c_addr, 77, |lock_ptr, tid, obs| {
            slow_calls += 1;
            assert_eq!(obs, (99u64 << 32) | 1);
            unsafe {
                (&*(lock_ptr as *const AtomicU64)).store(((tid as u64) << 32) | 1, Ordering::Release);
                *((lock_ptr + 0x10) as *mut u32) = 1;
            }
            0x101
        });
        assert_eq!(slow_calls, 1);
        acquire_critical_section_ttas(c_addr, 78, |_, _, _| {
            contended.owner.store(CS_FREE_OWNER, Ordering::Release);
            0x100
        });
        assert_eq!(contended.owner.load(Ordering::Relaxed), (78u64 << 32) | 1);
        assert_eq!(contended.recursion, 1);
    }

    #[test]
    fn frameheap_lcm_and_bump_cas_match_exact() {
        assert_eq!(frameheap_lcm_exact(0x10, 0x100), Some(0x100));
        assert_eq!(frameheap_lcm_exact(0x30, 0x10), Some(0x30));
        assert_eq!(frameheap_lcm_exact(0x30, 0x20), Some(0x60));
        assert_eq!(frameheap_lcm_exact(0, 0x10), None);

        let slot = AtomicU64::new((4096u64 << 32) | 0x10);
        let off = frameheap_bump_cas(&slot, 0x40, false, 0, 0x100).unwrap();
        assert_eq!(off, 0x100);
        assert_eq!(slot.load(Ordering::Relaxed) as u32, 0x140);
        assert_eq!(frameheap_bump_cas(&slot, 8192, false, 0, 0x100), None);
    }

    /// 2026-12-24. A thread that asks a frame heap for memory before another laid it out goes on
    /// once it is there.
    #[test]
    fn a_draw_before_the_frame_heaps_waits_until_they_are_laid_out() {
        let there = AtomicBool::new(false);
        let asked = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| {
                frameheap_awaited(|| {
                    asked.fetch_add(1, Ordering::Relaxed);
                    there.load(Ordering::Acquire)
                }) && there.load(Ordering::Acquire)
            });
            while asked.load(Ordering::Relaxed) < 3 {
                std::thread::yield_now();
            }
            assert!(!waits.is_finished(), "it went on without the heap");
            there.store(true, Ordering::Release);
            assert!(waits.join().unwrap());
        });
    }

    #[test]
    fn mpmc_pop_wraps_both_position_and_sequence() {
        let mut q = vec![0u64; 0x6008 / 8];
        let ptr = q.as_mut_ptr() as usize;
        unsafe {
            ((ptr + 4) as *mut u32).write(u32::MAX);
            ((ptr + 8 + 2047 * 4) as *mut u32).write(0);
            ((ptr + 0x2008 + 2047 * 8) as *mut u64).write(17);
            ((ptr + 8) as *mut u32).write(1);
            ((ptr + 0x2008) as *mut u64).write(19);
            assert_eq!(mpmc_pop_hook(ptr), 17);
            assert_eq!(((ptr + 8 + 2047 * 4) as *const u32).read(), 2047);
            assert_eq!(mpmc_pop_hook(ptr), 19);
            assert_eq!(mpmc_pop_hook(ptr), 0);
        }
    }

    #[test]
    fn mpmc_concurrent_producers_and_consumers_recycle_every_slot() {
        const JOBS: usize = 8192;
        let mut q = vec![0u64; 0x6008 / 8];
        let ptr = q.as_mut_ptr() as usize;
        let seq = |i: usize| unsafe { &*((ptr + 8 + 4 * i) as *const AtomicU32) };
        for i in 0..2048 {
            seq(i).store(i as u32, Ordering::Relaxed);
        }
        let next = AtomicU32::new(0);
        let seen = (0..JOBS)
            .map(|_| AtomicBool::new(false))
            .collect::<Vec<_>>();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    for _ in 0..JOBS / 2 {
                        let pos = next.fetch_add(1, Ordering::Relaxed);
                        let i = (pos & MPMC_RING_MASK) as usize;
                        while seq(i).load(Ordering::Acquire) != pos {
                            assert!(std::time::Instant::now() < deadline);
                            std::thread::yield_now();
                        }
                        unsafe { ((ptr + 0x2008 + i * 8) as *mut u64).write(pos as u64 + 1) };
                        seq(i).store(pos + 1, Ordering::Release);
                    }
                });
                scope.spawn(|| {
                    for _ in 0..JOBS / 2 {
                        loop {
                            let job = mpmc_pop_hook(ptr);
                            if job != 0 {
                                assert!(!seen[job as usize - 1].swap(true, Ordering::Relaxed));
                                break;
                            }
                            assert!(std::time::Instant::now() < deadline);
                            std::thread::yield_now();
                        }
                    }
                });
            }
        });
        assert!(seen.iter().all(|s| s.load(Ordering::Relaxed)));
        assert_eq!(mpmc_pop_hook(ptr), 0);
    }

    #[test]
    fn mpmc_pop_hook_drains_and_returns_zero_when_empty() {
        #[repr(C)]
        struct MockQueue {
            enqueue_pos: AtomicU32,
            dequeue_pos: AtomicU32,
            seqs: [AtomicU32; 2048],
            items: [u64; 2048],
        }
        let mut q = Box::new(MockQueue {
            enqueue_pos: AtomicU32::new(1),
            dequeue_pos: AtomicU32::new(0),
            seqs: std::array::from_fn(|i| AtomicU32::new(i as u32)),
            items: [0u64; 2048],
        });
        q.items[0] = 0xDEAD_BEEF;
        q.seqs[0].store(1, Ordering::Release);
        let ptr = (&raw mut *q) as usize;
        assert_eq!(mpmc_pop_hook(ptr), 0xDEAD_BEEF);
        assert_eq!(q.seqs[0].load(Ordering::Acquire), MPMC_RING_STRIDE);
        assert_eq!(mpmc_pop_hook(ptr), 0);
    }

    #[test]
    fn ttas_spin_cap_calibrates_intel_pause_and_honors_override() {
        // AMD / non-hybrid pre-12th-gen Intel keeps 1024.
        assert_eq!(resolve_cs_ttas_spin_cap(None, false), (None, CS_TTAS_SPIN_CAP_DEFAULT));
        assert_eq!(CS_TTAS_SPIN_CAP_DEFAULT, 1024);
        // Intel hybrid / 12th+ gen defaults to 512.
        assert_eq!(resolve_cs_ttas_spin_cap(None, true), (None, CS_TTAS_SPIN_CAP_INTEL_DEFAULT));
        assert_eq!(CS_TTAS_SPIN_CAP_INTEL_DEFAULT, 512);
        // Explicit CMAC_TTAS_SPIN_CAP overrides both.
        assert_eq!(resolve_cs_ttas_spin_cap(Some("1024"), true), (Some(1024), 512));
        assert_eq!(resolve_cs_ttas_spin_cap(Some(" 256 "), false), (Some(256), 1024));
        assert_eq!(resolve_cs_ttas_spin_cap(Some("0"), true), (Some(0), 512));
        // Out-of-range or invalid values fall back to the CPU default.
        assert_eq!(resolve_cs_ttas_spin_cap(Some("20000"), true), (None, 512));
        assert_eq!(resolve_cs_ttas_spin_cap(Some("bad"), false), (None, 1024));
    }

    /// The processor rule: hybrids and the 12th generation on; not the 10th and 11th, nor older.
    #[test]
    fn the_long_pause_is_a_hybrids_and_the_12th_generations() {
        assert!(is_intel_hybrid_or_12th_plus(0, 1 << 15));
        assert!(is_intel_hybrid_or_12th_plus(0x000B_0671, 0), "Raptor Lake");
        assert!(!is_intel_hybrid_or_12th_plus(0x000A_0671, 0), "Rocket Lake");
        assert!(!is_intel_hybrid_or_12th_plus(0x0009_06ED, 0), "Coffee Lake");
    }
}
