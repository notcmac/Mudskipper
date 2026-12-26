//! 2026-12-15. Subrender scheduling adapted from vodka v0.7.5
//! at 926b76c, apps/larp/src/subrender.rs, GPL-3.0-or-later. On by default
//! since 2026-12-20 with vodka 0.8.1's split hardening (see `wanted`).
//! Adopt the private viewport, dependency wait and cleanup fixes from
//! vodka PR #3051 (4328c11, GPL-3.0-or-later) for the lighting and P11 races.
//! The phase splits and ready-aware scheduling originate in larp-more-better
//! and larp-frontier. Preserve the upstream identity, byte and TLS guards,
//! FIFO reserve and recovery of partially installed groups. CMAC keeps
//! its worker policy, TLS caches and the unmodified path outside the trial.
//! This is an internal trial profile. Never inherit another port's switches.
use super::{BUILT, Subrender, RUN_PHASES};
use std::cell::{Cell, UnsafeCell};
use std::sync::{Condvar, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

// 2026-12-15. Local settings for the verified split path. Keep two FIFO
// workers free, including when a machine has fewer recording workers.
//
// 2026-12-20. Vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, 86feda4)
// turns fast pop and the hardened lighting and Phase 11 splits on, each
// with its own rollback switch. Keep the same three rollbacks here.
fn rollback(name: &str) -> bool {
    let var = match name {
        "LIGHTING_SPLIT" => std::env::var("CMAC_LIGHTING_SPLIT"),
        "P11_SPLIT" => std::env::var("CMAC_P11_SPLIT"),
        "SUBRENDER_FAST_POP" => std::env::var("CMAC_SUBRENDER_FAST_POP"),
        _ => return false,
    };
    !default_on(var.ok().as_deref())
}

fn default_on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|s| v.trim().eq_ignore_ascii_case(s)))
}


fn profile(name: &str) -> Result<&'static str, ()> {
    if rollback(name) {
        return Ok("0");
    }
    match name {
        "SUBRENDER_LPT" => Ok("dynamic"),
        "LPT_HOIST_DEP" => Ok("cap6"),
        "SUBRENDER_FAST_POP" => Ok("1"),
        "SUBRENDER_A2_FIRST" | "LIGHTING_PROF" => Ok("0"),
        "SUBRENDER_BOOST_PRIORITY" => Ok("1"),
        "LIGHTING_3WAY_SYNC" => Ok("past46"),
        "LIGHTING_SPLIT_4WAY" if LPT_THREADS.load(Ordering::Relaxed) < 8 => Ok("0"),
        "LIGHTING_SPLIT_3WAY" if LPT_THREADS.load(Ordering::Relaxed) < 7 => Ok("0"),
        "LPT_DYNAMIC_POP" | "LIGHTING_BOOST" | "RT_PHASE_BOOST" | "LIGHTING_SPLIT"
        | "LIGHTING_SPLIT_3WAY" | "LIGHTING_SPLIT_4WAY" | "P11_SPLIT" => Ok("1"),
        _ => Err(()),
    }
}

/// 2026-12-20. Vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, 86feda4)
/// runs its subrender scheduler and the hardened lighting and Phase 11
/// splits by default. Run this port by default too: the `phases` trial bit
/// of `CMAC_REV8` still selects it, and each group keeps its own rollback
/// (`CMAC_LIGHTING_SPLIT`, `CMAC_P11_SPLIT`, `CMAC_SUBRENDER_FAST_POP`).
pub(super) fn wanted() -> bool {
    true
}

// 2026-12-15. Only installed schedules enter this branch. Confirm a
// real split separately from successful installation.
pub(super) fn run(original: extern "system" fn(usize, usize, usize, usize) -> u64,
    list: usize, b: usize, c: usize, d: usize) -> u64 {
    let base = LPT_BASE.load(Ordering::Acquire);
    let run = next_render_run();
    let (split, split_3way, split_4way) = if base != 0 && lighting_split_installed() {
        inject_lighting_split(list, base)
    } else {
        (false, false, false)
    };
    if !split_3way {
        PRODUCER_HISTORY.set(ProducerHistory::default());
    }
    let p11_split = if base != 0 && p11_split_installed() {
        inject_p11_split(list, base)
    } else {
        false
    };
    if split || p11_split {
        static FIRST_SPLIT: std::sync::Once = std::sync::Once::new();
        FIRST_SPLIT.call_once(|| tracing::info!(split, split_3way, split_4way, p11_split, "rev8 first recording split"));
    }
    SPLIT_ACTIVE_THIS_FRAME.store(split, Ordering::Release);
    SPLIT_3WAY_ACTIVE_THIS_FRAME.store(split_3way, Ordering::Release);
    SPLIT_4WAY_ACTIVE_THIS_FRAME.store(split_4way, Ordering::Release);
    P11_SPLIT_ACTIVE_THIS_FRAME.store(p11_split, Ordering::Release);
    let before = LATE_PRODUCER_BIASES.get();
    let result = original(list, b, c, d);
    // Wake any worker whose start was still deferred before the frame's
    // flags go. Split roles do not depend on these flags (a part is known by
    // its address or exact source instance, its tier fixed at injection),
    // and the next frame splits only once every part has finished
    // (`LIGHT_IN_FLIGHT` / `P11_IN_FLIGHT`); the flags only weigh the
    // scheduling of this frame's waves.
    lpt_flush_deferred_wakes();
    lpt_flush_pending_wakes();
    SPLIT_ACTIVE_THIS_FRAME.store(false, Ordering::Release);
    SPLIT_3WAY_ACTIVE_THIS_FRAME.store(false, Ordering::Release);
    SPLIT_4WAY_ACTIVE_THIS_FRAME.store(false, Ordering::Release);
    P11_SPLIT_ACTIVE_THIS_FRAME.store(false, Ordering::Release);
    // Report weight adjustments outside the title queue lock. A bias need
    // not change the final order (for example, A1 may hold the only credit).
    let biases = LATE_PRODUCER_BIASES.get();
    if biases != before && (before == 0 || biases % 120 == 0) {
        tracing::info!(run, late_producer_biases = biases, "subrender: applied late producer weight bias");
    }
    result
}
// ============================================================================
// Dynamic LPT Scheduler, 4-Way Lighting Split, P11 Split & RT P78 Boost
// Adapted from `larp-more-better` / `larp-frontier`
// (GPL-3.0-or-later), strictly gated and byte-verified against retail 1.0.2.1.
// ============================================================================

/// Retail `1.0.2.1` executable BLAKE3 digest (`cmac_game::hooks`).
const RETAIL_1_0_2_1_BLAKE3: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const RETAIL_RUN_PHASES_RVA: usize = 0x43C_38A0;

const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
const THREAD_PRIORITY_HIGHEST: i32 = 2;
const THREAD_PRIORITY_TIME_CRITICAL: i32 = 15;
const THREAD_PRIORITY_ERROR_RETURN: i32 = i32::MAX;

#[cfg(windows)]
#[repr(C)]
struct MemoryBasicInformation {
    base_address: usize,
    allocation_base: usize,
    allocation_protect: u32,
    partition_id: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> isize;
    fn GetThreadPriority(thread: isize) -> i32;
    fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    fn VirtualQuery(
        address: *const core::ffi::c_void,
        buffer: *mut MemoryBasicInformation,
        length: usize,
    ) -> usize;
}

/// Returns true only for the exact byte-verified retail `1.0.2.1` executable.
fn is_retail_1_0_2_1(blake3_hex: &str, run_phases_rva: usize) -> bool {
    blake3_hex.eq_ignore_ascii_case(RETAIL_1_0_2_1_BLAKE3) && run_phases_rva == RETAIL_RUN_PHASES_RVA
}

#[derive(Clone, Copy)]
struct ByteCheck {
    name: &'static str,
    rva: usize,
    expected: &'static [u8],
}

#[derive(Clone, Copy)]
struct CallSitePatch {
    name: &'static str,
    rva: usize,
    expected: [u8; 5],
}

/// Formats bytes as lowercase hex for mismatch diagnostics.
fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Verifies every expected byte signature at `base + rva` before any patch is
/// written. Fails closed with a descriptive error on the first mismatch.
///
/// # Safety
/// Every `[base + check.rva .. base + check.rva + check.expected.len()]` range
/// must point to readable mapped memory.
unsafe fn verify_byte_checks(base: usize, checks: &[ByteCheck]) -> Result<(), String> {
    for check in checks {
        // SAFETY: caller guarantees readable mapped memory for this image.
        let actual = unsafe { std::slice::from_raw_parts((base + check.rva) as *const u8, check.expected.len()) };
        if actual != check.expected {
            return Err(format!(
                "{} at title+{:#x} byte mismatch (expected {}, got {})",
                check.name,
                check.rva,
                hex_bytes(check.expected),
                hex_bytes(actual),
            ));
        }
    }
    Ok(())
}

/// Verifies every 5-byte `E8 rel32` call site at `base + rva` before any hook
/// in the group is installed.
///
/// # Safety
/// Every `[base + site.rva .. base + site.rva + 5]` range must point to
/// readable mapped memory.
unsafe fn verify_call_sites(base: usize, sites: &[CallSitePatch]) -> Result<(), String> {
    for site in sites {
        if site.expected[0] != 0xE8 {
            return Err(format!("{} at title+{:#x} is not a direct call (E8)", site.name, site.rva));
        }
        // SAFETY: caller guarantees readable mapped memory for this image.
        let actual = unsafe { std::slice::from_raw_parts((base + site.rva) as *const u8, 5) };
        if actual != site.expected {
            return Err(format!(
                "{} at title+{:#x} byte mismatch (expected {}, got {})",
                site.name,
                site.rva,
                hex_bytes(&site.expected),
                hex_bytes(actual),
            ));
        }
    }
    Ok(())
}

// Retail 1.0.2.1 byte-verified call sites and target prologues.
const SITE_LOCK: CallSitePatch = CallSitePatch { name: "lpt_lock_and_wake", rva: 0x43C_3B41, expected: [0xE8, 0xFA, 0x7A, 0xAD, 0x00] };
const SITE_WAKE: CallSitePatch = CallSitePatch { name: "lpt_defer_wake", rva: 0x43C_407A, expected: [0xE8, 0xB1, 0x18, 0xC4, 0xFB] };
const SITE_POP_LOCK: CallSitePatch = CallSitePatch { name: "lpt_worker_lock_and_pick", rva: 0x43C_42AC, expected: [0xE8, 0x8F, 0x73, 0xAD, 0x00] };
const SITE_EXEC: CallSitePatch = CallSitePatch { name: "lpt_exec_task", rva: 0x43C_430F, expected: [0xE8, 0x5C, 0x00, 0x00, 0x00] };

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, 0a27c42),
// `apps/larp/src/subrender.rs`. Off unless asked for.
// After unlocking the queue, only a NULL pop branches to the worker's
// done event. The call returns to the run flag check before park or exit.
const SITE_WORKER_DONE: CallSitePatch = CallSitePatch {
    name: "lpt_worker_done", rva: 0x43C_4346, expected: [0xE8, 0xE5, 0x15, 0xC4, 0xFB],
};
const WORKER_DONE_CHECKS: [ByteCheck; 4] = [
    ByteCheck {
        name: "pop unlock and sentinel branch", rva: 0x43C_42DC,
        expected: &[0xE8, 0x4F, 0x73, 0xAD, 0x00, 0x4D, 0x85, 0xF6, 0x74, 0x5C],
    },
    ByteCheck {
        name: "task done and next pop", rva: 0x43C_4314,
        expected: &[0x49, 0x8B, 0x4E, 0x18, 0xE8, 0x13, 0x16, 0xC4, 0xFB, 0xE9, 0xFC, 0xFE, 0xFF, 0xFF],
    },
    ByteCheck { name: "worker done event", rva: 0x43C_4342, expected: &[0x49, 0x8B, 0x4F, 0x10] },
    ByteCheck {
        name: "worker continue or exit", rva: 0x43C_434B,
        expected: &[0x41, 0x8A, 0x47, 0x38, 0xA8, 0x01, 0x0F, 0x85, 0xBE, 0xFE, 0xFF, 0xFF],
    },
];

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, 0f7180a,
// on by default since 06fb0ae), `apps/larp/src/subrender.rs`.
// The end of a wave in `run_phases` (`CMAC_SUBRENDER_DEFER_WAKE`). For each
// worker it woke, the render thread takes the queue mutex (`SITE_LOCK`),
// queues one NULL sentinel, leaves the mutex and releases the queue's
// semaphore (`0x43c3b3e..0x43c3bf1`); a full ring skips the sentinel. Then
// it waits for each task's done event (`0x43c3d48..`) and for each worker's.
const SITE_WAVE_WAIT: CallSitePatch = CallSitePatch { name: "lpt_wave_wait", rva: 0x43C_3D58, expected: [0xE8, 0x73, 0x47, 0xDB, 0xFB] };
/// `mov edx, INFINITE; jmp [WaitForSingleObject]`.
const WAVE_WAIT_RVA: usize = 0x0017_84D0;
/// The workers the title woke for the wave in flight: its sentinel loop's bound.
const WAVE_WORKERS_RVA: usize = 0x09C3_D7DC;
/// The entries of the workers' task ring.
const QUEUE_RING_LEN: usize = 128;
const DEFER_WAKE_CHECKS: [ByteCheck; 5] = [
    // cmp dword [workers], 0; movabs rdi, 1 << 32; je 0x43c3d3b;
    // xor r14d, r14d; mov rcx, rbx (then `SITE_LOCK`)
    ByteCheck {
        name: "sentinel loop entry",
        rva: 0x043C_3B24,
        expected: &[
            0x83, 0x3D, 0xB1, 0x9C, 0x87, 0x05, 0x00, 0x48, 0xBF, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x0F, 0x84, 0x00, 0x02, 0x00, 0x00, 0x45, 0x31, 0xF6, 0x48, 0x89, 0xD9,
        ],
    },
    // mov eax, [count]; cmp eax, 0x80; je 0x43c3c05; mov eax, [write];
    // inc eax; mov [write], eax; cmp eax, 0x80; je 0x43c3bf6;
    // mov eax, [write]; lea rcx, [ring]; cdqe; mov qword [rcx + rax*8], 0;
    // mov rcx, rbx; mov eax, [write]; inc dword [count]; call 0x4e9b630
    ByteCheck {
        name: "sentinel push",
        rva: 0x043C_3B46,
        expected: &[
            0x8B, 0x05, 0x04, 0x83, 0x87, 0x05, 0x3D, 0x80, 0x00, 0x00, 0x00, 0x0F, 0x84, 0xAE, 0x00, 0x00, 0x00,
            0x8B, 0x05, 0xEB, 0x82, 0x87, 0x05, 0xFF, 0xC0, 0x89, 0x05, 0xE3, 0x82, 0x87, 0x05, 0x3D, 0x80, 0x00,
            0x00, 0x00, 0x0F, 0x84, 0x86, 0x00, 0x00, 0x00, 0x8B, 0x05, 0xD2, 0x82, 0x87, 0x05, 0x48, 0x8D, 0x0D,
            0xB3, 0x7E, 0x87, 0x05, 0x48, 0x98, 0x48, 0xC7, 0x04, 0xC1, 0x00, 0x00, 0x00, 0x00, 0x48, 0x89, 0xD9,
            0x8B, 0x05, 0xB8, 0x82, 0x87, 0x05, 0xFF, 0x05, 0xBA, 0x82, 0x87, 0x05, 0xE8, 0x95, 0x7A, 0xAD, 0x00,
        ],
    },
    // inc r14d; cmp r14d, [workers]; jb 0x43c3b3e; jmp 0x43c3d3b
    ByteCheck {
        name: "sentinel loop end",
        rva: 0x043C_3BE1,
        expected: &[
            0x41, 0xFF, 0xC6, 0x44, 0x3B, 0x35, 0xF1, 0x9B, 0x87, 0x05, 0x0F, 0x82, 0x4D, 0xFF, 0xFF, 0xFF, 0xE9,
            0x45, 0x01, 0x00, 0x00,
        ],
    },
    // mov rdi, rbp; mov r12d, r12d; lea r14, [tasks + 0x28]; mov rcx, r14;
    // lea rbp, [r14 - 0x28]; call 0x55acf10; mov rcx, [r14 - 0x10]
    // (then `SITE_WAVE_WAIT`)
    ByteCheck {
        name: "wave completion wait",
        rva: 0x043C_3D3B,
        expected: &[
            0x48, 0x89, 0xEF, 0x45, 0x89, 0xE4, 0x4C, 0x8D, 0x35, 0x40, 0x81, 0x87, 0x05, 0x4C, 0x89, 0xF1, 0x49,
            0x8D, 0x6E, 0xD8, 0xE8, 0xBC, 0x91, 0x1E, 0x01, 0x49, 0x8B, 0x4E, 0xF0,
        ],
    },
    ByteCheck {
        name: "wait wrapper",
        rva: WAVE_WAIT_RVA,
        expected: &[0xBA, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0xFF, 0x25, 0x44, 0xB6, 0x61, 0x06],
    },
];

const FREE_PHASE_RVA: usize = 0x04EA_5B20;
const FREE_PHASE_ENTRY: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20];
const FREE_PHASE_CHECKS: [ByteCheck; 2] = [
    ByteCheck { name: "free_phase entry", rva: FREE_PHASE_RVA, expected: &FREE_PHASE_ENTRY },
    // `mov qword ptr [rax + 0x10e8], 0` replicated in `safe_free_phase`.
    ByteCheck {
        name: "free_phase tls clear",
        rva: 0x04EA_5B43,
        expected: &[0x48, 0xC7, 0x80, 0xE8, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    },
];

const SITE_LIGHT_VP: CallSitePatch = CallSitePatch { name: "light_vp", rva: 0x015B_4B3A, expected: [0xE8, 0xA1, 0xF3, 0xA4, 0x03] };
const SITE_LIGHT_3F: CallSitePatch = CallSitePatch { name: "light_at_3f", rva: 0x015B_4B71, expected: [0xE8, 0xDA, 0x4E, 0xDB, 0xFE] };
const SITE_LIGHT_5120: CallSitePatch = CallSitePatch { name: "light_at_5120", rva: 0x015B_5120, expected: [0xE8, 0x4B, 0x7A, 0xB1, 0x03] };
const SITE_LIGHT_47: CallSitePatch = CallSitePatch { name: "light_at_47", rva: 0x015B_58AE, expected: [0xE8, 0x9D, 0x41, 0xDB, 0xFE] };
const SITE_LIGHT_48: CallSitePatch = CallSitePatch { name: "light_at_48", rva: 0x015B_5C14, expected: [0xE8, 0x37, 0x3E, 0xDB, 0xFE] };
const SITE_LIGHT_49: CallSitePatch = CallSitePatch { name: "light_at_49", rva: 0x015B_5C66, expected: [0xE8, 0xE5, 0x3D, 0xDB, 0xFE] };
const SITE_LIGHT_49B: CallSitePatch = CallSitePatch { name: "light_at_49b", rva: 0x015B_6207, expected: [0xE8, 0x04, 0x23, 0xCE, 0x01] };
// 2026-12-22. vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, 7de8424, #5123 by @Baboi2).
const SITE_LIGHT_62EB: CallSitePatch = CallSitePatch { name: "light_at_62eb", rva: 0x015B_62EB, expected: [0xE8, 0x30, 0x40, 0xFE, 0x01] };
const SITE_LIGHT_63B4: CallSitePatch = CallSitePatch { name: "light_at_63b4", rva: 0x015B_63B4, expected: [0xE8, 0x27, 0xBF, 0xD1, 0x03] };
const SITE_LIGHT_4E: CallSitePatch = CallSitePatch { name: "light_at_4e", rva: 0x015B_644A, expected: [0xE8, 0x01, 0x36, 0xDB, 0xFE] };

// 2026-12-20. Mirror filter weights across split lighting, vodka #3543 by
// @CHampppppppp via vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, 7fc1ea0).
const SITE_MIRROR_WEIGHTS: CallSitePatch =
    CallSitePatch { name: "mirror_weights", rva: 0x025E_852E, expected: [0xE8, 0x2D, 0x4F, 0x85, 0x02] };
// Both mirror helpers are short wrappers. Check each entire entry, including
// the final jump, before installing any part of the lighting split.
const MIRROR_UPLOAD: ByteCheck = ByteCheck {
    name: "mirror weights upload",
    rva: 0x04E3_D460,
    expected: &[0x48, 0x81, 0xC1, 0x80, 0x27, 0x01, 0x00, 0xE9, 0x54, 0xA4, 0x1F, 0xFB],
};
const MIRROR_NOTIFY: ByteCheck = ByteCheck {
    name: "mirror weights notify",
    rva: 0x04DA_8E20,
    expected: &[0x0F, 0xB7, 0xD2, 0x41, 0xB1, 0x01, 0xC1, 0xEA, 0x02, 0xE9, 0xE2, 0xDC, 0x25, 0xFB],
};
const LIGHT_2WAY_TARGET_CHECKS: [ByteCheck; 7] = [
    MIRROR_UPLOAD,
    MIRROR_NOTIFY,
    // The title uploads the 48-byte mirror constants from the stack, then
    // notifies the context with the returned pointer and clears its slot flag.
    ByteCheck {
        name: "mirror weights upload arguments",
        rva: 0x025E_851B,
        expected: &[
            0x4C, 0x8D, 0x44, 0x24, 0x20, 0x41, 0xB9, 0x30, 0x00, 0x00, 0x00,
            0x89, 0xF2, 0xC1, 0xEB, 0x02, 0x48, 0x89, 0xF9,
        ],
    },
    ByteCheck {
        name: "mirror weights notify and clear",
        rva: 0x025E_8533,
        expected: &[
            0x48, 0x89, 0xF9, 0x89, 0xF2, 0x49, 0x89, 0xC0, 0xE8, 0xE0, 0x08, 0x7C, 0x02,
            0x66, 0xC7, 0x84, 0x5F, 0xC0, 0x70, 0x00, 0x00, 0x00, 0x00,
        ],
    },
    ByteCheck { name: "lighting body", rva: 0x015B_4AB0, expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54] },
    // `lea rcx, [rbx + 0x780]; mov qword ptr [rsp + 0x98], rcx` immediately before `SITE_LIGHT_VP` (`0x15b4b3a`).
    ByteCheck {
        name: "lighting prolog vp",
        rva: 0x015B_4B2B,
        expected: &[0x48, 0x8D, 0x8B, 0x80, 0x07, 0x00, 0x00, 0x48, 0x89, 0x8C, 0x24, 0x98, 0x00, 0x00, 0x00],
    },
    ByteCheck { name: "lighting epilog", rva: 0x015B_6D84, expected: &[0xE8, 0xF7, 0x65, 0xA7, 0x00, 0xE8, 0xD2, 0xD3, 0xA4, 0x03] },
];
/// `0x15b5c3c`: `mov eax, [rip + 0x5852eea]` (strict), then the title's TLS
/// array load at `0x15b5c42`, which `cmac_loader::tls` rewrites when the
/// image's TLS index is not 0.
const LIGHT_49_TARGET_CHECK: TlsLoadCheck =
    TlsLoadCheck { name: "lighting 0x49 target", rva: 0x015B_5C3C, prefix: &[0x8B, 0x05, 0xEA, 0x2E, 0x85, 0x05] };

/// A strict byte prefix followed by one 9-byte `mov r64, gs:[0x58]`.
#[derive(Clone, Copy)]
struct TlsLoadCheck {
    name: &'static str,
    rva: usize,
    prefix: &'static [u8],
}

/// Length of `mov rcx, gs:[0x58]` (`65 48 8B 0C 25 58 00 00 00`).
const TLS_LOAD_LEN: usize = 9;
/// Exact retail `mov rcx, gs:[0x58]` at `0x15b5c42`.
const TLS_RCX_LOAD: [u8; TLS_LOAD_LEN] = [0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00];
/// What `cmac_loader::tls::patch` leaves after its `call thunks[1]` (`nop4`).
const TLS_LOAD_RELOCATED_TAIL: [u8; 4] = [0x0F, 0x1F, 0x40, 0x00];
/// `lea rcx, [rcx + disp32]` emitted by `cmac_loader::tls::thunks` for `rcx` (`reg = 1`).
const TLS_RCX_THUNK_LEA: [u8; 3] = [0x48, 0x8D, 0x89];
/// Exact length of the `rcx` thunk: `mov rcx, gs:[0x58]` (9) + `lea rcx, [rcx + disp32]` (7) + `ret` (1).
const TLS_RCX_THUNK_LEN: usize = 17;

/// True when `[addr .. addr + len]` lies inside one committed, readable page range.
#[cfg(windows)]
fn is_readable_range(addr: usize, len: usize) -> bool {
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_GUARD: u32 = 0x100;
    const PAGE_READ_MASK: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    let mut mbi = core::mem::MaybeUninit::<MemoryBasicInformation>::zeroed();
    // SAFETY: `VirtualQuery` probes process address-space metadata without dereferencing `addr`.
    let got = unsafe {
        VirtualQuery(
            addr as *const core::ffi::c_void,
            mbi.as_mut_ptr(),
            core::mem::size_of::<MemoryBasicInformation>(),
        )
    };
    if got < core::mem::size_of::<MemoryBasicInformation>() {
        return false;
    }
    // SAFETY: `VirtualQuery` initialized `mbi` when returning `>= size_of`.
    let mbi = unsafe { mbi.assume_init() };
    let Some(region_end) = mbi.base_address.checked_add(mbi.region_size) else {
        return false;
    };
    mbi.state == MEM_COMMIT
        && (mbi.protect & (PAGE_NOACCESS | PAGE_GUARD)) == 0
        && (mbi.protect & PAGE_READ_MASK) != 0
        && addr >= mbi.base_address
        && end <= region_end
}

#[cfg(not(windows))]
fn is_readable_range(_addr: usize, _len: usize) -> bool {
    false
}

/// 2026-12-15: require the actual slot used by `read_tls_base`. An otherwise
/// valid thunk for a different module must not authorize split recording.
/// The displacement in the loader's 64-bit LEA is sign extended.
fn is_tls_rcx_thunk(bytes: &[u8], slot: u32) -> bool {
    let Ok(bytes) = <&[u8; TLS_RCX_THUNK_LEN]>::try_from(bytes) else {
        return false;
    };
    let disp = i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    bytes[..TLS_LOAD_LEN] == TLS_RCX_LOAD
        && bytes[TLS_LOAD_LEN..TLS_LOAD_LEN + 3] == TLS_RCX_THUNK_LEA
        && disp > 0
        && slot.checked_mul(8) == Some(disp as u32)
        && bytes[16] == 0xC3
}

/// True for the exact retail `mov rcx, gs:[0x58]` or for `cmac_loader::tls::patch`'s
/// `call thunks[rcx]; nop4` pointing to a validated `rcx` TLS thunk.
fn is_tls_rcx_load_at(load_addr: usize, bytes: &[u8], slot: u32) -> bool {
    let Ok(bytes) = <&[u8; TLS_LOAD_LEN]>::try_from(bytes) else {
        return false;
    };
    // 2026-12-15: CMAC leaves an unmodified array load only for index zero.
    if slot == 0 {
        return *bytes == TLS_RCX_LOAD;
    }
    if bytes[0] != 0xE8 || bytes[5..] != TLS_LOAD_RELOCATED_TAIL {
        return false;
    }
    let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    if rel == 0 {
        return false;
    }
    let Some(next_ip) = load_addr.checked_add(5) else {
        return false;
    };
    let Some(target) = next_ip.checked_add_signed(rel as isize) else {
        return false;
    };
    if !is_readable_range(target, TLS_RCX_THUNK_LEN) {
        return false;
    }
    // SAFETY: `is_readable_range` confirmed `[target .. target + TLS_RCX_THUNK_LEN]` is committed and readable.
    let thunk = unsafe { std::slice::from_raw_parts(target as *const u8, TLS_RCX_THUNK_LEN) };
    is_tls_rcx_thunk(thunk, slot)
}

/// Verifies `check.prefix` byte for byte and the `rcx` TLS array load after it in
/// either of its two forms (see [`is_tls_rcx_load_at`]).
///
/// # Safety
/// `[base + check.rva .. + prefix.len() + 9]` must be readable mapped memory.
unsafe fn verify_tls_load_check(base: usize, check: &TlsLoadCheck, slot: u32) -> Result<(), String> {
    let len = check.prefix.len() + TLS_LOAD_LEN;
    let site_addr = base + check.rva;
    // SAFETY: caller guarantees readable mapped memory for this image.
    let actual = unsafe { std::slice::from_raw_parts(site_addr as *const u8, len) };
    let (prefix, load) = actual.split_at(check.prefix.len());
    if prefix != check.prefix || !is_tls_rcx_load_at(site_addr + check.prefix.len(), load, slot) {
        return Err(format!(
            "{} at title+{:#x} byte mismatch (expected {} and TLS load for slot {slot}, got {})",
            check.name,
            check.rva,
            hex_bytes(check.prefix),
            hex_bytes(actual),
        ));
    }
    Ok(())
}
const LIGHT_3WAY_TARGET_CHECKS: [ByteCheck; 1] = [
    ByteCheck { name: "lighting 0x63ab target", rva: 0x015B_63AB, expected: &[0x49, 0x8B, 0x4D, 0x00, 0xBA, 0x01, 0x00, 0x00, 0x00] },
];
/// `0x15b4dd8..0x15b4e0c`: Part A1 computes `dil = (*(u64*)(p + 0x248) != 0) && (*(u32*)(p + 8) != 0)`
/// where `p = *(u64*)(base + 0x8fdc570)`. Part A2 tests `dil` at `0x15b57e8`, `0x15b5875`, and
/// `0x15b59ea` before `0x15b59ed: mov rdi, rbx`.
const LIGHT_A2_STATE_PTR_RVA: usize = 0x08FD_C570;
const LIGHT_4WAY_TARGET_CHECKS: [ByteCheck; 2] = [
    ByteCheck {
        name: "lighting a2 dil load",
        rva: 0x015B_4DD8,
        expected: &[
            0x48, 0x8B, 0x05, 0x91, 0x77, 0xA2, 0x07, // mov rax, [rip + 0x7a27791] ; [0x8fdc570]
            0x48, 0x83, 0xB8, 0x48, 0x02, 0x00, 0x00, 0x00, // cmp qword ptr [rax + 0x248], 0
            0x40, 0x0F, 0x95, 0xC7, // setne dil
            0x83, 0x78, 0x08, 0x00, // cmp dword ptr [rax + 8], 0
            0x40, 0x0F, 0x95, 0xC6, // setne sil
        ],
    },
    ByteCheck { name: "lighting a2 dil and", rva: 0x015B_4E09, expected: &[0x40, 0x20, 0xF7] },
];

const GCTX_RT_ACTIVE_OFFSET: usize = 0x1237C;
const SITE_P11_58: CallSitePatch = CallSitePatch { name: "p11_at_58", rva: 0x0125_8B62, expected: [0xE8, 0xE9, 0x0E, 0x11, 0xFF] };
const SITE_P11_6D: CallSitePatch = CallSitePatch { name: "p11_at_6d", rva: 0x0125_90BA, expected: [0xE8, 0x91, 0x09, 0x11, 0xFF] };
const P11_TARGET_CHECKS: [ByteCheck; 7] = [
    // 2026-12-20. Part B's scene colour UAV request (`p11_track_scene_uav`,
    // vodka #3186 by @iPixzl via vodka 0.8.1, GPL-3.0-or-later): the UAV
    // getter, the tracker, and the title's own request in B
    // (0x1259248..0x1259295) whose arguments it copies.
    ByteCheck { name: "p11 scene UAV getter", rva: 0x0542_5710, expected: &[0x48, 0x8B, 0x05, 0x41, 0x04, 0x24, 0x02, 0xC3] },
    ByteCheck { name: "p11 track request", rva: 0x04DB_CE00, expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53] },
    ByteCheck {
        name: "p11 scene UAV request",
        rva: 0x0125_9248,
        expected: &[
            0x49, 0x8B, 0x3F, 0xE8, 0xC0, 0xC4, 0x1C, 0x04, 0x48, 0x85, 0xC0, 0x74, 0x40, 0x4C, 0x8B, 0x40, 0x08, 0x41, 0x0F, 0xB7, 0x48, 0x12, 0xFF,
            0xC9, 0x66, 0x3B, 0x0D, 0x51, 0xA8, 0x6E, 0x09, 0x73, 0x2C, 0x0F, 0xB7, 0x48, 0x16, 0x4C, 0x8D, 0x4C, 0x24, 0x48, 0xB2, 0x01, 0x66, 0x41,
            0x89, 0x49, 0x04, 0x48, 0x89, 0xF9, 0x8B, 0x40, 0x12, 0x41, 0x89, 0x01, 0xC6, 0x87, 0xA4, 0x21, 0x01, 0x00, 0x01, 0x66, 0xC7, 0x44, 0x24,
            0x20, 0x05, 0x01, 0xE8, 0x6B, 0x3B, 0xB6, 0x03,
        ],
    },
    ByteCheck { name: "p11 body", rva: 0x0125_8AE0, expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57] },
    ByteCheck { name: "p11 0x6d target", rva: 0x0125_90B2, expected: &[0x49, 0x8B, 0x0F, 0xBA, 0x6D, 0x00, 0x00, 0x00] },
    // `0x1259370: call 0x200f610` (clears `tls[0x12b8]`, `tls[0x972]`, `0x9c3b750[worker]`,
    // and flushes `0x1405f0` batch state) immediately followed by epilog `0x1259375`.
    ByteCheck {
        name: "p11 cleanup and epilog",
        rva: 0x0125_9370,
        expected: &[0xE8, 0x9B, 0x62, 0xDB, 0x00, 0x48, 0x89, 0xF1, 0xBA, 0xCA, 0x33, 0x36, 0x2F],
    },
    // `0x4addf0` (`EndRenderTargets`): clears `gctx + 0x1237c` from 1 to 0, mirrored in `on_p11_at_6d`.
    ByteCheck {
        name: "p11 end_render_targets",
        rva: 0x004A_DDF0,
        expected: &[0x80, 0xB9, 0x7C, 0x23, 0x01, 0x00, 0x01, 0x75, 0x07, 0xC6, 0x81, 0x7C, 0x23, 0x01, 0x00, 0x00, 0xC3],
    },
];

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, d16acab),
// `apps/larp/src/subrender.rs`. Off there; on here unless `0`.
// The recording task's `Sleep(0)` (`CMAC_SUBRENDER_SKIP_YIELD`). A phase
// function (`0x986af0`) begins with `call 0x11fa20(1)`, which stores the
// index in the thread's TLS block, claims byte 1 of a flag table with
// `lock cmpxchg` and, when it took the flag, tail-jumps to `0x4fb0e90`:
// `xor ecx, ecx; jmp [Sleep]`. The worker that takes the flag so gives up
// its time slice in the middle of a recording task, while the render thread
// waits for that task. With the switch that one `Sleep(0)` returns at once
// (`cmac_hle::modules::waits`): it is known by its return address and
// honoured only inside `lpt_exec_task`. The TLS store, the claim and the
// phase run as the title wrote them.

/// Where that `Sleep(0)` returns: the instruction after
/// `0x986afe: call 0x11fa20`, reached through two tail jumps.
const TASK_YIELD_RETURN: usize = 0x0098_6B03;
const TASK_YIELD_CHECKS: [ByteCheck; 3] = [
    // push rsi; push rdi; sub rsp, 0x28; mov rsi, rcx; mov ecx, 1;
    // call 0x11fa20; mov edx, [rsi + 8]; mov rcx, rsi; mov r8b, 1
    ByteCheck {
        name: "task yield caller",
        rva: 0x0098_6AF0,
        expected: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0xB9, 0x01, 0x00, 0x00, 0x00,
            0xE8, 0x1D, 0x8F, 0x79, 0xFF, 0x8B, 0x56, 0x08, 0x48, 0x89, 0xF1, 0x41, 0xB0, 0x01,
        ],
    },
    // `0x11fa20` after its TLS array load (9 bytes, which `cmac_loader::tls`
    // rewrites when the image's TLS index is not 0):
    // lea rdx, [rip + 0x987a6ec]; mov r8b, 1; mov rax, [rax];
    // mov [rax + 0xff0], ecx; mov ecx, ecx; xor eax, eax;
    // lock cmpxchg [rcx + rdx], r8b; je 0x4fb0e90; ret
    ByteCheck {
        name: "task yield flag claim",
        rva: 0x0011_FA29,
        expected: &[
            0x48, 0x8D, 0x15, 0xEC, 0xA6, 0x87, 0x09, 0x41, 0xB0, 0x01, 0x48, 0x8B, 0x00, 0x89, 0x88, 0xF0, 0x0F, 0x00,
            0x00, 0x89, 0xC9, 0x31, 0xC0, 0xF0, 0x44, 0x0F, 0xB0, 0x04, 0x11, 0x0F, 0x84, 0x44, 0x14, 0xE9, 0x04, 0xC3,
        ],
    },
    // xor ecx, ecx; jmp [rip + 0x17e2cff]: the import slot of `Sleep` (`0x6793b98`).
    ByteCheck {
        name: "task yield sleep",
        rva: 0x04FB_0E90,
        expected: &[0x31, 0xC9, 0x48, 0xFF, 0x25, 0xFF, 0x2C, 0x7E, 0x01],
    },
];
/// The checks passed and `waits` has the place: `lpt_exec_task` marks its scope.
static SKIP_YIELD_ARMED: AtomicBool = AtomicBool::new(false);

/// Subrender worker-queue scheduling mode (`SUBRENDER_LPT`):
/// - `Off`: passthrough FIFO (baseline).
/// - `TopN(n)`: hoist the `n` heaviest ready phases to the front of the
///   parallel batch while keeping remaining tasks in original FIFO order.
/// - `Dynamic`: hoist ready phases with live EMA >= 1.2 ms descending by EMA
///   duration (capped to keep >= 2 FIFO workers), keeping tiny tasks in FIFO
///   order so GPU submission stays fed.
/// - `All`: full dynamic LPT (same heavy-threshold hoist under the worker room
///   cap).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LptMode {
    Off,
    TopN(usize),
    Dynamic,
    All,
}

fn parse_lpt_mode(val: Option<&str>) -> LptMode {
    let Some(val) = val else {
        return LptMode::Dynamic;
    };
    let s = val.trim().to_ascii_lowercase();
    match s.as_str() {
        "0" | "off" | "false" | "no" => LptMode::Off,
        "all" | "full" => LptMode::All,
        "dyn" | "dynamic" | "auto" => LptMode::Dynamic,
        "top6" => LptMode::TopN(6),
        "1" | "on" | "true" | "top4" => LptMode::TopN(4),
        _ => match s.parse::<usize>() {
            Ok(0) => LptMode::Off,
            Ok(n) => LptMode::TopN(n.min(32)),
            Err(_) => LptMode::Dynamic,
        },
    }
}

fn lpt_mode() -> LptMode {
    static MODE: OnceLock<LptMode> = OnceLock::new();
    *MODE.get_or_init(|| parse_lpt_mode(profile("SUBRENDER_LPT").ok()))
}

/// Parses `LPT_HOIST_DEP`:
/// - `"0"` / `"off"` -> never hoist `dep_sem != 0` phases
/// - `"cap5"` / `"cap6"` (default) / `"cap7"` -> hoist ready `dep_sem != 0`
///   phases up to the hoist cap (further bounded by `workers - 2` so at least
///   2 workers always drain strict FIFO)
/// - `"ready"` -> hoist all ready (`sem_val < 0`) `dep_sem != 0` phases up to
///   the worker room bound
fn parse_hoist_dep_mode(val: Option<&str>) -> (bool, usize, &'static str) {
    let s = val.unwrap_or("cap6").trim().to_ascii_lowercase();
    match s.as_str() {
        "0" | "off" | "false" | "no" => (false, 128, "off"),
        "cap5" => (true, 5, "cap5"),
        "cap7" => (true, 7, "cap7"),
        "ready" => (true, 128, "ready"),
        _ => (true, 6, "cap6"),
    }
}

/// `LPT_HOIST_DEP` as parsed once, shared by the wave reorder
/// (`lpt_lock_and_wake`) and the dynamic worker pop (`lpt_worker_lock_and_pick`).
fn hoist_dep_cfg() -> (bool, usize, &'static str) {
    static DEP_CFG: OnceLock<(bool, usize, &'static str)> = OnceLock::new();
    *DEP_CFG.get_or_init(|| parse_hoist_dep_mode(profile("LPT_HOIST_DEP").ok()))
}

/// Whether a ready phase may be moved ahead of FIFO order: a phase with a
/// dependency semaphore only when dependency hoisting is allowed.
#[inline]
fn dep_hoistable(ready: bool, has_dep_sem: bool, allow_dep: bool) -> bool {
    ready && (!has_dep_sem || allow_dep)
}

static LPT_BASE: AtomicUsize = AtomicUsize::new(0);
static LPT_PENDING_LEN: AtomicUsize = AtomicUsize::new(0);
static LPT_PENDING_EVENTS: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
// 2026-12-22. vodka v0.9.0, 0f7180a (`CMAC_SUBRENDER_DEFER_WAKE`).
/// The first events of `LPT_PENDING_EVENTS` that `lpt_wake_wave` held back
/// for `lpt_wave_wait`. Not pending any more: the sentinel loop's later
/// locks find no wave to order.
static LPT_DEFERRED_LEN: AtomicUsize = AtomicUsize::new(0);
/// `lpt_wave_wait` is placed, so a held wake is always made before a wait.
static DEFER_WAKE_READY: AtomicBool = AtomicBool::new(false);
static DEFERRED_WAVES: AtomicU64 = AtomicU64::new(0);
static DEFER_WAKE_FALLBACKS: AtomicU64 = AtomicU64::new(0);

/// Lock-free EMA duration table (microseconds) for dynamic full-wave LPT.
/// Slots `0..499` = mixed `(pid, fn_rva)` (or `pid & 0x7F` when `LPT_DYNAMIC_POP=0`);
/// `500..506` = split sub-phases.
const EMA_LIGHT_A: usize = 500;
const EMA_LIGHT_A2: usize = 501;
const EMA_LIGHT_B: usize = 502;
const EMA_LIGHT_C: usize = 503;
const EMA_P11_A: usize = 504;
const EMA_P11_B: usize = 505;
const LPT_HEAVY_US: u32 = 1_200;
const LPT_EMA_CLAMP_US: u32 = 50_000;
static LPT_EMA_US: [AtomicU32; 512] = [const { AtomicU32::new(0) }; 512];

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, ae805e0, 60eb7f5),
// `apps/larp/src/subrender.rs`. Off unless asked for.
// B can only be waiting on the exact split A (or A2 in four-way mode).
// Measure until the producer publishes, excluding B's subsequent ready
// time. Require two consecutive late render calls before breaking a close tie.
const LATE_TIE_US: u32 = 200;

#[derive(Clone, Copy, Default)]
struct ProducerHistory {
    run: u64,
    tier: u8,
    streak: u8,
}

impl ProducerHistory {
    fn advance(self, run: u64, tier: u8, previous_delay_us: u64) -> Self {
        let consecutive = self.run.checked_add(1) == Some(run) && self.tier == tier && matches!(tier, 3 | 4);
        let streak = if consecutive && previous_delay_us >= u64::from(LATE_TIE_US) {
            (self.streak + 1).min(2)
        } else {
            0
        };
        Self { run, tier, streak }
    }

    fn rank(self, producer: usize, tasks: &mut [(usize, u32, u8)], phase_of: impl Fn(usize) -> usize) -> bool {
        if self.streak == 2
            && let Some(j) = tasks.iter().position(|task| task.1 != 0 && phase_of(task.0) == producer)
            && tasks[j].1 >= LPT_HEAVY_US
        {
            tasks[j].1 = tasks[j].1.saturating_add(LATE_TIE_US);
            return true;
        }
        false
    }
}

thread_local! {
    // Render alone resets the split and orders the wave. Never update the
    // worker EMA, readiness or the fast-pop bound with a scheduling bias.
    static RENDER_RUNS: Cell<u64> = const { Cell::new(0) };
    static LATE_PRODUCER_BIASES: Cell<u64> = const { Cell::new(0) };
    static PRODUCER_HISTORY: Cell<ProducerHistory> = const {
        Cell::new(ProducerHistory { run: 0, tier: 0, streak: 0 })
    };
}

// GPU frame publication can repeat or skip between calls to run_phases.
// Count every Render invocation, including ones that cannot inject a split.
fn next_render_run() -> u64 {
    let run = RENDER_RUNS.get().wrapping_add(1);
    RENDER_RUNS.set(run);
    run
}

static LPT_WAVE_POPS: AtomicU32 = AtomicU32::new(0);
static ACTIVE_DYN_HOISTED: AtomicU32 = AtomicU32::new(0);
static DYN_HOIST_COUNT: AtomicU64 = AtomicU64::new(0);
static DYN_UNREADY_SKIP: AtomicU64 = AtomicU64::new(0);

static INITIAL_HOISTS: AtomicU32 = AtomicU32::new(0);
static WAVE_WORKERS: AtomicU32 = AtomicU32::new(8);
static LPT_THREADS: AtomicU32 = AtomicU32::new(BUILT as u32);
static CREDIT_HOOKS_READY: AtomicBool = AtomicBool::new(false);
static WEIGHT_REVISION: AtomicU64 = AtomicU64::new(0);
static SEGMENT_BOUND: AtomicU64 = AtomicU64::new(0);
const EMA_WRITE_DONE: u64 = 1 << 16;

fn fast_pop_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    CREDIT_HOOKS_READY.load(Ordering::Relaxed)
        && *ENABLED.get_or_init(|| profile("SUBRENDER_FAST_POP") == Ok("1") && lpt_dynamic_pop_enabled())
}

fn a2_first_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| profile("SUBRENDER_A2_FIRST") == Ok("1"))
}

fn order_lighting_producer(tasks: &mut [usize], a2: usize, b: usize) {
    order_lighting_producer_before(tasks, a2, &[b]);
}

/// Ensures `producer` is placed ahead of the earliest entry in `consumers`
/// present in `tasks`, using at most one swap.
fn order_lighting_producer_before(tasks: &mut [usize], producer: usize, consumers: &[usize]) {
    let Some(prod_at) = tasks.iter().position(|&task| task == producer) else {
        return;
    };
    let earliest_consumer = consumers
        .iter()
        .filter_map(|&consumer| tasks.iter().position(|&task| task == consumer))
        .min();
    if let Some(cons_at) = earliest_consumer
        && cons_at < prod_at
    {
        tasks.swap(cons_at, prod_at);
    }
}

/// 2026-12-22. A ready Part A1 (`a1_at`, the index of its task in the wave)
/// takes the first of the wave's hoists. Part C waits for A1's exit
/// (`light_wait_part_c_for`), so A1 is started first. It gets there inside
/// the hoist limit: the other winners share what is left, and no task
/// leaves FIFO order without a credit. With no hoist to give, A1 keeps its
/// place, which injection put ahead of C's. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 186799e (`lpt_order_wave`).
fn hoist_part_a1_first(tasks: &mut [(usize, u32, u8)], a1_at: Option<usize>) {
    if let Some(j) = a1_at
        && tasks[j].1 != 0
    {
        // Above every measured weight (the EMA is clamped to 50 ms).
        tasks[j].1 = u32::MAX;
    }
}

/// 2026-12-22. Puts the entries behind a wave's `hoisted` hoists back in the
/// order they were queued in. A producer that takes its hoisted consumer's
/// place leaves the consumer in its own, ahead of tasks queued before the
/// consumer. FIFO order has every producer before its consumers, so the
/// workers without a credit get strict FIFO. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) a6563a8.
fn fifo_behind_hoists(tasks: &[(usize, u32, u8)], hoisted: usize, out: &mut [usize]) {
    let (hoists, rest) = out.split_at_mut(hoisted);
    // A wave's tasks are distinct records, so the two run out together.
    // (Ours: were they not, the order chosen so far stands.)
    if tasks.iter().filter(|task| !hoists.contains(&task.0)).count() != rest.len() {
        return;
    }
    let unhoisted = tasks.iter().map(|task| task.0).filter(|task| !hoists.contains(task));
    for (slot, task) in rest.iter_mut().zip(unhoisted) {
        *slot = task;
    }
}

/// 2026-12-22. The ring index a pop with a hoist credit takes: `pick` (0 is
/// the head), unless that is Part C while Part A1 is still queued at
/// `a1_at`. C waits for A1's exit, so A1 is started in its place. From vodka
/// (skuza-oss/vodka, GPL-3.0-or-later) a3d61e3 (`LightingOrder::worker_pick`).
fn pick_a1_before_c(pick: usize, picked_phase: usize, a1_at: Option<usize>) -> usize {
    match a1_at {
        Some(j) if picked_phase == PART_C_PHASE.addr() => j,
        _ => pick,
    }
}

/// Whether the current lighting split tier + sync settings benefit from
/// ordering the `PAST_46` producer ahead of its waiting consumers (`Part B`,
/// and `Part C` when `sync != ThreeWaySync::None`).
#[inline]
fn lighting_producer_priority_active(split_3way: bool, split_4way: bool, sync: ThreeWaySync, a2_first: bool) -> bool {
    if split_4way {
        a2_first || sync != ThreeWaySync::None
    } else {
        split_3way && sync != ThreeWaySync::None
    }
}

fn hoist_room(workers: u32, active: u32) -> usize {
    workers.saturating_sub(2).saturating_sub(active) as usize
}

fn wave_workers(pending: usize, threads: u32) -> u32 {
    pending.min(threads as usize).min(8) as u32
}

fn begin_wave_credits(
    active: &AtomicU32,
    initial: &AtomicU32,
    wave_workers_slot: &AtomicU32,
    previous_pops: u32,
    workers: u32,
    credit_tracking: bool,
) -> (usize, usize) {
    wave_workers_slot.store(workers, Ordering::Relaxed);
    if !credit_tracking {
        initial.store(0, Ordering::Relaxed);
        active.store(0, Ordering::Release);
        return (0, 0);
    }
    let carried = initial.load(Ordering::Relaxed).saturating_sub(previous_pops);
    initial.store(carried, Ordering::Relaxed);
    (hoist_room(workers, active.load(Ordering::Acquire)), carried as usize)
}

fn initial_hoist_limit(mode: LptMode, cap_hoist: usize, room: usize) -> usize {
    match mode {
        LptMode::Off => 0,
        LptMode::TopN(n) => n.min(room),
        LptMode::Dynamic | LptMode::All => cap_hoist.min(room),
    }
}

fn grant_initial_credits(active: &AtomicU32, initial: &AtomicU32, hoisted: u32, credit_tracking: bool) {
    if credit_tracking && hoisted > 0 {
        initial.fetch_add(hoisted, Ordering::Relaxed);
        active.fetch_add(hoisted, Ordering::AcqRel);
    }
}

fn release_credit(active: &AtomicU32) {
    let mut current = active.load(Ordering::Acquire);
    while current > 0 {
        match active.compare_exchange_weak(current, current - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(next) => current = next,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PopCredit {
    InheritInitial,
    Fifo,
    MayHoist,
}

fn pop_credit(pop_idx: u32, initial: u32, workers: u32, active: u32, count: usize) -> PopCredit {
    if pop_idx < initial {
        PopCredit::InheritInitial
    } else if count <= 1 || count > 120 || pop_idx < workers || hoist_room(workers, active) == 0 {
        PopCredit::Fifo
    } else {
        PopCredit::MayHoist
    }
}

fn segment_prefix_bound(cached: u64, wave: u64, head: usize) -> Option<u32> {
    if cached == 0 || cached >> 30 != wave {
        return None;
    }
    let start = (cached >> 23) as usize & 127;
    let end = (cached >> 16) as usize & 127;
    let distance = |slot: usize| slot.wrapping_sub(start) & 127;
    (distance(head) < distance(end)).then_some((cached & 0xffff) as u32)
}

// 2026-12-20. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, 86feda4).
// The low 16 bits count concurrent EMA writers. The packed bound has
// room for 27 bits of completed updates and the 7-bit queue tail.
// Each wave clears SEGMENT_BOUND, so a wrapped stamp cannot reuse an old bound.
fn segment_stamp(revision: u64, write_idx: u32) -> Option<u64> {
    let completed = (revision / EMA_WRITE_DONE) & ((1 << 27) - 1);
    let stamp = completed << 7 | u64::from(write_idx & 127);
    revision.is_multiple_of(EMA_WRITE_DONE).then_some(stamp)
}

/// Orders a wave slice of `(task_ptr, weight_us, fifo_index)` into `out`
/// according to `mode` and hoist `limit`, returning the number of hoisted tasks
/// placed ahead of the FIFO remainder.
///
/// Unready/dependent phases must be passed with `weight_us == 0` so they are
/// never hoisted ahead of their producers. Equal weights always break ties by
/// original FIFO index.
fn lpt_schedule_wave(tasks: &[(usize, u32, u8)], mode: LptMode, limit: usize, out: &mut [usize]) -> usize {
    let count = tasks.len();
    debug_assert!(count <= 128 && out.len() >= count);
    // 2026-12-20. Bounded selection from vodka 0.8.1 (skuza-oss/vodka,
    // GPL-3.0-or-later, 86feda4): at most six credits in a wave. Keep just
    // the winning FIFO indices in the output prefix while scanning, instead
    // of sorting up to 128 heavy tasks under the queue mutex. Insert after
    // ties, so equal weights keep their FIFO order.
    let threshold = match mode {
        LptMode::Off => {
            for (dst, task) in out.iter_mut().zip(tasks) {
                *dst = task.0;
            }
            return 0;
        }
        LptMode::TopN(_) => 1,
        LptMode::Dynamic | LptMode::All => LPT_HEAVY_US,
    };
    let mut selected = 0;
    for (j, &(_, weight, _)) in tasks.iter().enumerate() {
        if weight < threshold {
            continue;
        }
        let mut pos = selected;
        while pos > 0 && weight > tasks[out[pos - 1]].1 {
            pos -= 1;
        }
        if pos < limit {
            selected = (selected + 1).min(limit);
            out.copy_within(pos..selected - 1, pos + 1);
            out[pos] = j;
        }
    }
    let mut chosen = 0u128;
    for index in &mut out[..selected] {
        chosen |= 1u128 << *index;
        *index = tasks[*index].0;
    }
    let mut next = selected;
    for (j, task) in tasks.iter().enumerate() {
        if chosen & (1u128 << j) == 0 {
            out[next] = task.0;
            next += 1;
        }
    }
    selected
}

thread_local! {
    static TLS_DYN_HOISTED: Cell<bool> = const { Cell::new(false) };
    static TLS_B_BLOCKED_US: Cell<u64> = const { Cell::new(0) };
    static TLS_C_BLOCKED_US: Cell<u64> = const { Cell::new(0) };
}

fn lpt_dynamic_pop_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !matches!(
            profile("LPT_DYNAMIC_POP").ok().map(str::trim),
            Some("0" | "false" | "off" | "no")
        );
        tracing::info!("perf: dynamic ready-aware subrender pop + collision-free EMA (LPT_DYNAMIC_POP) on={on}");
        on
    })
}

/// Computes the next 7/8-smoothed EMA duration (microseconds), clamped to 50 ms.
/// Cold start (`old == 0`) seeds directly with the clamped sample.
#[inline]
fn ema_blend(old: u32, dt_us: u32) -> u32 {
    let clamped = dt_us.min(LPT_EMA_CLAMP_US);
    if old == 0 {
        clamped
    } else {
        ((old as u64 * 7 + clamped as u64) >> 3) as u32
    }
}

#[inline]
fn lpt_ema_update(slot: usize, dt_us: u32) {
    let cell = &LPT_EMA_US[slot & 0x1FF];
    let old = cell.load(Ordering::Relaxed);
    let next = ema_blend(old, dt_us);
    let fast = fast_pop_enabled();
    if fast {
        WEIGHT_REVISION.fetch_add(1, Ordering::AcqRel);
    }
    cell.store(next, Ordering::Relaxed);
    if fast {
        WEIGHT_REVISION.fetch_add(EMA_WRITE_DONE - 1, Ordering::Release);
    }
}

#[inline]
fn lpt_ema_slot(phase: usize, base: usize, fn_ptr: usize, pid: u32) -> usize {
    if phase == PART_A2_PHASE.addr() {
        EMA_LIGHT_A2
    } else if phase == PART_B_PHASE.addr() {
        EMA_LIGHT_B
    } else if phase == PART_C_PHASE.addr() {
        EMA_LIGHT_C
    } else if phase == P11_B_PHASE.addr() {
        EMA_P11_B
    } else if is_split_source(&LIGHT_SRC_PHASE, phase) {
        EMA_LIGHT_A
    } else if is_split_source(&P11_SRC_PHASE, phase) {
        EMA_P11_A
    } else {
        let fn_rva = fn_ptr.wrapping_sub(base);
        if lpt_dynamic_pop_enabled() {
            let h = ((pid as usize).wrapping_mul(0x9E37_79B9) ^ (fn_rva >> 4).wrapping_mul(0x85EB_CA6B)) >> 4;
            h % 499
        } else {
            (pid as usize) & 0x7F
        }
    }
}

/// Empirical open-world CPU weights (units of ~0.1 ms, used as frame-0 seed
/// before live EMA populates) for ready parallel phases.
#[inline]
fn lpt_phase_weight(pid: u32, fn_rva: usize) -> u16 {
    match fn_rva {
        0x015b_4aa0 => 230, // pid=1  lighting
        0x0125_8ad0 => 100, // pid=11 scene/water/SSR (~9.96 ms unsplit)
        0x00f0_8d20 => 95,  // pid=76 (~9.48 ms)
        0x0111_c540 => match pid {
            25 => 92, // pid=25 (~9.17 ms)
            24 => 62, // pid=24 (~6.19 ms)
            _ => 37,  // pid=23 (~3.66 ms)
        },
        0x0093_cd10 => 79,  // pid=78 (~7.90 ms)
        0x00dc_0120 => 59,  // pid=69 (~5.93 ms)
        0x00fd_2d80 => 57,  // pid=67 (~5.73 ms)
        0x0047_df60 => if pid == 84 { 55 } else { 25 },
        0x004a_db60 => 41,  // pid=15 postfx (~4.13 ms)
        0x0135_3d40 => 36,  // pid=65 (~3.62 ms)
        0x00d3_ac60 => 34,  // pid=36 (~3.43 ms)
        0x00c0_2530 => 30,  // pid=58
        0x0130_4dd0 => 28,  // pid=14
        0x011c_e190 => 25,  // pid=74
        0x0107_cbb0 => 24,  // pid=18
        0x0115_44b0 => 22,  // pid=13
        0x0122_d9c0 => 20,  // pid=42
        0x00d0_1b10 => 19,  // pid=81
        0x0065_7280 => 14,  // pid=21 paraboloid shadows
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PhaseSeedKind {
    /// The exact `phase=1` instance split this frame (Part A / A1).
    LightA,
    LightA2,
    LightB,
    LightC,
    /// The exact `phase=11` instance split this frame (P11 Part A).
    P11A,
    P11B,
    Normal,
}

/// Resolves a phase's scheduling weight in microseconds: prefers live EMA when
/// non-zero, otherwise falls back to cold-start empirical seed weights.
#[inline]
fn lpt_resolve_weight(
    ema: u32,
    kind: PhaseSeedKind,
    split_3way: bool,
    split_4way: bool,
    p11_split: bool,
    pid: u32,
    fn_rva: usize,
) -> u32 {
    if ema > 0 {
        return ema;
    }
    match kind {
        PhaseSeedKind::LightA if split_4way => 5_000,
        PhaseSeedKind::LightA if split_3way => 11_000,
        PhaseSeedKind::LightA2 => 6_000,
        PhaseSeedKind::LightB => if split_3way { 7_500 } else { 22_500 },
        PhaseSeedKind::LightC => 5_500,
        PhaseSeedKind::P11A if p11_split => 4_800,
        PhaseSeedKind::P11B => 5_200,
        // A duplicate instance of a split phase's function is weighed unsplit.
        PhaseSeedKind::LightA | PhaseSeedKind::P11A | PhaseSeedKind::Normal => {
            u32::from(lpt_phase_weight(pid, fn_rva)) * 100
        }
    }
}

#[inline]
fn phase_seed_kind(phase: usize) -> PhaseSeedKind {
    if phase == PART_A2_PHASE.addr() {
        PhaseSeedKind::LightA2
    } else if phase == PART_B_PHASE.addr() {
        PhaseSeedKind::LightB
    } else if phase == PART_C_PHASE.addr() {
        PhaseSeedKind::LightC
    } else if phase == P11_B_PHASE.addr() {
        PhaseSeedKind::P11B
    } else if is_split_source(&LIGHT_SRC_PHASE, phase) {
        PhaseSeedKind::LightA
    } else if is_split_source(&P11_SRC_PHASE, phase) {
        PhaseSeedKind::P11A
    } else {
        PhaseSeedKind::Normal
    }
}

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, 0f7180a,
// on by default since 06fb0ae), `apps/larp/src/subrender.rs`.
/// Retires the first `len` buffered wakes and makes each of them, once.
fn take_wakes(len: &AtomicUsize, events: &[AtomicUsize], mut wake: impl FnMut(usize)) -> usize {
    // Only Render consumes this prefix. Resetting the length already
    // retired it, and the next push overwrites the slot (vodka 0.8.1,
    // skuza-oss/vodka, GPL-3.0-or-later, 86feda4).
    let n = len.swap(0, Ordering::AcqRel).min(events.len());
    for slot in &events[..n] {
        let ev = slot.load(Ordering::Relaxed);
        if ev != 0 {
            wake(ev);
        }
    }
    n
}

/// Holds a wave's buffered wakes back: they are no longer pending, and
/// stay buffered until `deferred` is taken.
fn defer_wakes(pending: &AtomicUsize, deferred: &AtomicUsize) -> usize {
    let n = pending.swap(0, Ordering::AcqRel);
    deferred.store(n, Ordering::Release);
    n
}

/// Whether a wave's wakes can be held until its sentinels are queued: one
/// buffered wake for each worker the title woke, a consistent ring, and
/// room in it for a sentinel for every one of them (the workers sleep until
/// then, so nothing is popped meanwhile and the loop never finds it full).
fn may_defer_wake(pending: usize, workers: usize, count: usize, read_idx: usize, write_idx: usize) -> bool {
    pending != 0
        && pending <= LPT_PENDING_EVENTS.len()
        && pending == workers
        && read_idx < QUEUE_RING_LEN
        && write_idx < QUEUE_RING_LEN
        && count + workers <= QUEUE_RING_LEN
        && (read_idx + count) % QUEUE_RING_LEN == write_idx
}

fn lpt_flush_wakes(len: &AtomicUsize) -> usize {
    let base = LPT_BASE.load(Ordering::Acquire);
    take_wakes(len, &LPT_PENDING_EVENTS, |event| {
        if base != 0 {
            // SAFETY: `base + 0x5930` is the title's `SetEvent` wrapper; only
            // written and flushed on the Render thread inside `run_phases`.
            let set_event: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x5930) };
            set_event(event);
        }
    })
}

#[inline]
fn lpt_flush_pending_wakes() {
    lpt_flush_wakes(&LPT_PENDING_LEN);
}

/// Makes the wakes `lpt_wake_wave` held back, if any.
#[inline]
fn lpt_flush_deferred_wakes() {
    if LPT_DEFERRED_LEN.load(Ordering::Relaxed) == 0 || lpt_flush_wakes(&LPT_DEFERRED_LEN) == 0 {
        return;
    }
    let n = DEFERRED_WAVES.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 || (n >= 4096 && n.is_power_of_two()) {
        tracing::info!(
            "subrender wake: workers woken after the wave's sentinels (waves={n} fallbacks={})",
            DEFER_WAKE_FALLBACKS.load(Ordering::Relaxed),
        );
    }
}

/// Wakes the wave's workers. As the title's wave was hooked so far, that is
/// here, inside the queue mutex the sentinel loop has just taken for its
/// first sentinel: every worker wakes into that mutex, and the render
/// thread takes it again against them for each further sentinel. With
/// `CMAC_SUBRENDER_DEFER_WAKE` the wakes are held until the loop has queued
/// its last sentinel and left the mutex (`lpt_wave_wait`), when the queue
/// is seen to take them all ([`may_defer_wake`]); any other wave wakes here.
fn lpt_wake_wave(base: usize, pending: usize) {
    if DEFER_WAKE_READY.load(Ordering::Relaxed) {
        // SAFETY: the title's queue words, read under its queue mutex; the
        // workers' count is the render thread's own.
        let (workers, count, read_idx, write_idx) = unsafe {
            (
                ((base + WAVE_WORKERS_RVA) as *const u32).read_volatile() as usize,
                ((base + 0x9C3_BE50) as *const u32).read_volatile() as usize,
                ((base + 0x9C3_BE4C) as *const u32).read_volatile() as usize,
                ((base + 0x9C3_BE48) as *const u32).read_volatile() as usize,
            )
        };
        if may_defer_wake(pending, workers, count, read_idx, write_idx) {
            defer_wakes(&LPT_PENDING_LEN, &LPT_DEFERRED_LEN);
            return;
        }
        let n = DEFER_WAKE_FALLBACKS.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 1 || (n >= 64 && n.is_power_of_two()) {
            tracing::warn!(
                "subrender wake: not deferred, woken under the queue lock (pending={pending} workers={workers} count={count} read={read_idx} write={write_idx} fallbacks={n})"
            );
        }
    }
    lpt_flush_pending_wakes();
}

/// Replaces `0x43c3d58: call 0x1784d0`, the render thread's wait for the
/// done event of a wave's task: the first thing it waits for after the
/// sentinel loop, whose every path ends here with the queue mutex left.
/// Makes the wakes `lpt_wake_wave` held back, then waits as the title does.
extern "system" fn lpt_wave_wait(event: usize) -> usize {
    lpt_flush_deferred_wakes();
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x1784d0` is the byte-verified wait the call named.
    let wait: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + WAVE_WAIT_RVA) };
    wait(event)
}

/// Replaces `0x43c407a: call 0x5930` (`SetEvent(worker[i].start_event)` on the
/// first parallel task of a batch). Defers worker wakeups until all parallel
/// tasks of the batch have been pushed into the ring queue.
extern "system" fn lpt_defer_wake(event: usize) -> usize {
    let base = LPT_BASE.load(Ordering::Relaxed);
    if lpt_mode() == LptMode::Off || base == 0 {
        // SAFETY: `base + 0x5930` is the title's `SetEvent` wrapper.
        let set_event: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x5930) };
        return set_event(event);
    }
    // A held batch is made before its wave's first wait, long before the
    // next wave's first wake. Were one left, it goes out before its slots
    // are written again.
    lpt_flush_deferred_wakes();
    let idx = LPT_PENDING_LEN.load(Ordering::Relaxed);
    if idx < 16 {
        LPT_PENDING_EVENTS[idx].store(event, Ordering::Relaxed);
        LPT_PENDING_LEN.store(idx + 1, Ordering::Release);
        1
    } else {
        // SAFETY: `base + 0x5930` is the title's `SetEvent` wrapper.
        let set_event: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x5930) };
        set_event(event)
    }
}

/// Replaces `0x43c3b41: call 0x4e9b640` (`lock(queue_mutex)` at the start of
/// the NULL-sentinel flush loop). While holding the queue mutex (before any
/// worker has popped a task), reorders the queued parallel batch in-place
/// (without changing the GPU submission array order) and wakes the deferred
/// worker `start_event`s, or leaves them to `lpt_wave_wait` (`lpt_wake_wave`).
/// The loop calls this once for each sentinel; only the first call finds
/// a pending wave.
extern "system" fn lpt_lock_and_wake(mutex: usize) -> usize {
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x4e9b640` is the queue mutex lock function.
    let lock_fn: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x4E9_B640) };
    let res = lock_fn(mutex);

    let pending = LPT_PENDING_LEN.load(Ordering::Acquire);
    if pending == 0 || base == 0 {
        return res;
    }
    // Both the reset and every pop run inside the same title queue
    // mutex. The active-credit counter also has out-of-lock completions
    // and still requires atomic read-modify-write (vodka 0.8.1, 86feda4).
    let previous_pops = LPT_WAVE_POPS.load(Ordering::Relaxed);
    LPT_WAVE_POPS.store(0, Ordering::Relaxed);
    let credit_tracking = CREDIT_HOOKS_READY.load(Ordering::Relaxed);
    let fast = fast_pop_enabled();
    let workers = wave_workers(pending, LPT_THREADS.load(Ordering::Relaxed));
    let (room, carried) = begin_wave_credits(
        &ACTIVE_DYN_HOISTED,
        &INITIAL_HOISTS,
        &WAVE_WORKERS,
        previous_pops,
        workers,
        credit_tracking,
    );
    if fast {
        SEGMENT_BOUND.store(0, Ordering::Relaxed);
    }

    let mode = lpt_mode();
    let split_active = SPLIT_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
    let split_3way_now = split_active && SPLIT_3WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
    let split_4way_now = split_3way_now && SPLIT_4WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
    let sync_mode = lighting_3way_sync();
    let order_producer = lighting_producer_priority_active(split_3way_now, split_4way_now, sync_mode, a2_first_enabled());
    // 2026-12-20. Vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later, 86feda4):
    // injection already queues the producer (Part A, or A2 in four ways)
    // before its consumers. Without any hoist credits the unpinned suffix
    // stays FIFO, so avoid scanning every semaphore and rewriting the same
    // ring under the queue lock.
    if room == 0 {
        lpt_wake_wave(base, pending);
        return res;
    }
    if mode != LptMode::Off {        // SAFETY: we exclusively hold `queue_mutex` and workers have not yet been woken.
        unsafe {
            let ring = (base + 0x9C3_BA30) as *mut usize;
            let write_idx = ((base + 0x9C3_BE48) as *const u32).read_volatile() as usize;
            let read_idx = ((base + 0x9C3_BE4C) as *const u32).read_volatile() as usize;
            let count = ((base + 0x9C3_BE50) as *const u32).read_volatile() as usize;

            if count > 1 && count <= 120 && (read_idx + count) % 128 == write_idx % 128 {
                let bounded = (0..count).take_while(|&j| ring.add((read_idx + 1 + j) & 127).read() != 0).count();
                let pinned = carried.min(bounded);
                let read_idx = read_idx + pinned;
                let count = bounded - pinned;
                let mut tasks: [(usize, u32, u8); 128] = [(0, 0, 0); 128];
                let use_ema = matches!(mode, LptMode::Dynamic | LptMode::All);
                let (allow_dep, cap_hoist, dep_mode_name) = hoist_dep_cfg();
                let limit = initial_hoist_limit(mode, cap_hoist, room);
                let split_3way = SPLIT_3WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
                let split_4way = SPLIT_4WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
                let p11_split = P11_SPLIT_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
                let mut dep_total = 0u32;
                let mut dep_ready = 0u32;
                let mut dep_neg = 0u32;
                let mut dep_zero = 0u32;
                let mut dep_pos = 0u32;
                // 2026-12-22. Where the exact Part A1 instance stands in this
                // wave, while Part C waits for it (`queued_part_a1`).
                let a1 = queued_part_a1();
                let mut a1_at = None;
                for j in 0..count {
                    let ptr = ring.add((read_idx + 1 + j) % 128).read();
                    let weight: u32 = if ptr != 0 {
                        let phase = (ptr as *const usize).read();
                        if a1 != 0 && phase == a1 {
                            a1_at = Some(j);
                        }
                        if phase != 0 {
                            let dep_sem = (phase as *const usize).read();
                            let is_ready = if dep_sem == 0 {
                                true
                            } else {
                                dep_total += 1;
                                let sem_val = (*(dep_sem as *const AtomicI32)).load(Ordering::Acquire);
                                if sem_val < 0 {
                                    dep_neg += 1;
                                    dep_ready += 1;
                                    allow_dep
                                } else if sem_val == 0 {
                                    dep_zero += 1;
                                    false
                                } else {
                                    dep_pos += 1;
                                    false
                                }
                            };
                            if is_ready {
                                let fn_ptr = ((phase + 0x08) as *const usize).read();
                                let pid = ((phase + 0x1C) as *const u32).read();
                                if phase == P11_B_PHASE.addr() && !P11_READY_FAST.load(Ordering::Acquire) {
                                    0
                                } else {
                                    let ema = if use_ema {
                                        let slot = lpt_ema_slot(phase, base, fn_ptr, pid);
                                        LPT_EMA_US[slot].load(Ordering::Relaxed)
                                    } else {
                                        0
                                    };
                                    let fn_rva = fn_ptr.wrapping_sub(base);
                                    lpt_resolve_weight(
                                        ema,
                                        phase_seed_kind(phase),
                                        split_3way,
                                        split_4way,
                                        p11_split,
                                        pid,
                                        fn_rva,
                                    )
                                }
                            } else {
                                0
                            }
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    tasks[j] = (ptr, weight, j as u8);
                }
                static DEP_LOG_N: AtomicU64 = AtomicU64::new(0);
                if dep_total > 0 {
                    let n = DEP_LOG_N.fetch_add(1, Ordering::Relaxed) + 1;
                    if n == 1 || n == 5 || n == 200 || n == 2000 {
                        tracing::info!(
                            "subrender LPT dep_sem stats (wave {n}): count={count} dep_total={dep_total} neg={dep_neg} zero={dep_zero} pos={dep_pos} ready={dep_ready} p11_split={p11_split} mode={dep_mode_name} dyn_hoists={} unready_skips={}",
                            DYN_HOIST_COUNT.load(Ordering::Relaxed),
                            DYN_UNREADY_SKIP.load(Ordering::Relaxed),
                        );
                    }
                }

                // 2026-12-22. `CMAC_SUBRENDER_LATE_PRODUCER`: the streak is 0
                // unless the switch is on.
                if use_ema && split_3way_now {
                    let producer = if split_4way_now { PART_A2_PHASE.addr() } else { LIGHT_SRC_PHASE.load(Ordering::Acquire) };
                    // Weighed above 0: a live task record with a live phase.
                    if producer != 0
                        && PRODUCER_HISTORY.get().rank(producer, &mut tasks[..count], |task| (task as *const usize).read())
                    {
                        LATE_PRODUCER_BIASES.set(LATE_PRODUCER_BIASES.get().wrapping_add(1));
                    }
                }
                let mut out: [usize; 128] = [0; 128];
                hoist_part_a1_first(&mut tasks[..count], a1_at);
                let initial = lpt_schedule_wave(&tasks[..count], mode, limit, &mut out[..count]);

                if order_producer {
                    let producer_phase = if split_4way {
                        PART_A2_PHASE.addr()
                    } else {
                        LIGHT_SRC_PHASE.load(Ordering::Acquire)
                    };
                    let mut producer_task = None;
                    let mut b_task = None;
                    let mut c_task = None;
                    for &(task, weight, _) in &tasks[..count] {
                        if weight == 0 {
                            continue;
                        }
                        let phase = (task as *const usize).read();
                        if producer_phase != 0 && phase == producer_phase {
                            producer_task = Some(task);
                        } else if phase == PART_B_PHASE.addr() {
                            b_task = Some(task);
                        } else if phase == PART_C_PHASE.addr() {
                            c_task = Some(task);
                        }
                    }
                    if let Some(prod) = producer_task {
                        let mut consumers = [0usize; 2];
                        let mut cn = 0usize;
                        if let Some(b) = b_task {
                            consumers[cn] = b;
                            cn += 1;
                        }
                        if sync_mode != ThreeWaySync::None
                            && let Some(c) = c_task
                        {
                            consumers[cn] = c;
                            cn += 1;
                        }
                        if cn > 0 {
                            order_lighting_producer_before(&mut out[..count], prod, &consumers[..cn]);
                        }
                    }
                    if sync_mode == ThreeWaySync::Full
                        && let (Some(b), Some(c)) = (b_task, c_task)
                    {
                        order_lighting_producer(&mut out[..count], b, c);
                    }
                    // 2026-12-22. vodka a6563a8: strict FIFO behind the hoists.
                    fifo_behind_hoists(&tasks[..count], initial, &mut out[..count]);
                }
                grant_initial_credits(&ACTIVE_DYN_HOISTED, &INITIAL_HOISTS, initial as u32, credit_tracking);

                for j in 0..count {
                    // Rewrite only the slots that moved (vodka 0.8.1, 86feda4).
                    if tasks[j].0 != out[j] {
                        ring.add((read_idx + 1 + j) % 128).write(out[j]);
                    }
                }
            }
        }
    }

    lpt_wake_wave(base, pending);
    res
}

/// Computes the ready status, whether it may be hoisted (`LPT_HOIST_DEP`
/// honored: with `off` a phase with a dependency semaphore is never hoisted),
/// and the EMA/seed weight (microseconds) for a queued phase object.
///
/// # Safety
/// `phase` is 0 or a live `RenderPhase` whose `dep_sem` is 0 or a live semaphore.
#[inline]
unsafe fn lpt_eval_phase(phase: usize, base: usize, use_ema: bool, weigh_blocked: bool, allow_dep: bool) -> (bool, bool, u32) {
    unsafe {
        if phase == 0 {
            return (true, true, 0);
        }
        let dep_sem = (phase as *const usize).read();
        let ready = (if dep_sem == 0 {
            true
        } else {
            (*(dep_sem as *const AtomicI32)).load(Ordering::Acquire) < 0
        }) && (phase != P11_B_PHASE.addr() || P11_READY_FAST.load(Ordering::Acquire));
        let hoistable = dep_hoistable(ready, dep_sem != 0, allow_dep);
        if !ready && !weigh_blocked {
            return (false, false, 0);
        }
        let fn_ptr = ((phase + 0x08) as *const usize).read();
        let pid = ((phase + 0x1C) as *const u32).read();
        let ema = if use_ema {
            let slot = lpt_ema_slot(phase, base, fn_ptr, pid);
            LPT_EMA_US[slot].load(Ordering::Relaxed)
        } else {
            0
        };
        // Most phases already have a weight. Skip the second split-source
        // lookup and three frame flag loads while holding the queue lock
        // (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 86feda4).
        if ema != 0 {
            return (ready, hoistable, ema);
        }
        let fn_rva = fn_ptr.wrapping_sub(base);
        let w = lpt_resolve_weight(
            ema,
            phase_seed_kind(phase),
            SPLIT_3WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire),
            SPLIT_4WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire),
            P11_SPLIT_ACTIVE_THIS_FRAME.load(Ordering::Acquire),
            pid,
            fn_rva,
        );
        (ready, hoistable, w)
    }
}

/// Replaces `0x43c42ac: call 0x4e9b640` (`lock(queue_mutex)` in the subrender worker pop loop).
/// While holding `queue_mutex`, if a heavy phase whose `dep_sem` was still unready at wave start
/// (e.g. RT BVH `phase=78`, `phase=67/69/76`, `phase=11`) has now become ready (`*dep_sem < 0`),
/// rotates it to the ring head so this worker pops it immediately instead of leaving it stranded
/// at the tail of FIFO. Keeps at least 2 workers draining strict FIFO (`hoist_room > 0`)
/// and never swaps across a NULL wave sentinel.
extern "system" fn lpt_worker_lock_and_pick(mutex: usize) -> usize {
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x4e9b640` is the queue mutex lock function.
    let lock_fn: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x4E9_B640) };
    let res = lock_fn(mutex);

    if base == 0 || lpt_mode() == LptMode::Off || !CREDIT_HOOKS_READY.load(Ordering::Relaxed) {
        return res;
    }

    // SAFETY: we exclusively hold `queue_mutex` right before `0x43c42b1` pops `ring[(read_idx + 1) % 128]`.
    unsafe {
        let count = ((base + 0x9C3_BE50) as *const u32).read_volatile() as usize;
        if count == 0 {
            return res;
        }
        let read_idx = ((base + 0x9C3_BE4C) as *const u32).read_volatile() as usize;
        let ring = (base + 0x9C3_BA30) as *mut usize;
        let slot0 = (read_idx + 1) & 127;
        let head_ptr = ring.add(slot0).read();
        if head_ptr == 0 {
            return res;
        }

        let pop_idx = LPT_WAVE_POPS.load(Ordering::Relaxed);
        LPT_WAVE_POPS.store(pop_idx.wrapping_add(1), Ordering::Relaxed);
        match pop_credit(
            pop_idx,
            INITIAL_HOISTS.load(Ordering::Relaxed),
            WAVE_WORKERS.load(Ordering::Relaxed),
            ACTIVE_DYN_HOISTED.load(Ordering::Acquire),
            count,
        ) {
            PopCredit::InheritInitial => {
                TLS_DYN_HOISTED.with(|c| c.set(true));
                return res;
            }
            PopCredit::Fifo => return res,
            PopCredit::MayHoist if !lpt_dynamic_pop_enabled() => return res,
            PopCredit::MayHoist => {}
        }

        const DYN_HEAVY_US: u32 = 3_000;
        let use_ema = matches!(lpt_mode(), LptMode::Dynamic | LptMode::All);
        let (allow_dep, _, _) = hoist_dep_cfg();
        let head_phase = (head_ptr as *const usize).read();
        let split_3way_now = SPLIT_3WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
        let split_4way_now = split_3way_now && SPLIT_4WAY_ACTIVE_THIS_FRAME.load(Ordering::Acquire);
        let sync_mode = lighting_3way_sync();
        let favor_producer = SPLIT_ACTIVE_THIS_FRAME.load(Ordering::Acquire)
            && lighting_producer_priority_active(split_3way_now, split_4way_now, sync_mode, a2_first_enabled());
        let producer = if split_4way_now {
            PART_A2_PHASE.addr()
        } else {
            LIGHT_SRC_PHASE.load(Ordering::Acquire)
        };
        let b = PART_B_PHASE.addr();
        let c = if sync_mode != ThreeWaySync::None { PART_C_PHASE.addr() } else { 0 };
        let is_consumer = |phase: usize| phase == b || (c != 0 && phase == c);
        // 2026-12-20. Vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later,
        // 86feda4): while a producer can override a weight-based pick, a
        // bound alone cannot skip the scan. Avoid the extra reads and
        // blocked weights.
        let cache = if !favor_producer && fast_pop_enabled() {
            let revision = WEIGHT_REVISION.load(Ordering::Acquire);
            let write_idx = ((base + 0x9C3_BE48) as *const u32).read_volatile();
            segment_stamp(revision, write_idx).map(|stamp| (revision, stamp))
        } else {
            None
        };
        // The head runs next either way: its real readiness decides whether
        // it is skipped. Its weight only matters when it is ready; a cached
        // bound covers the tail, including tasks that may become ready later.
        let (head_ready, _, head_w) = lpt_eval_phase(head_phase, base, use_ema, false, allow_dep);
        if let Some((revision, stamp)) = cache
            && head_ready
            && let Some(bound) = segment_prefix_bound(SEGMENT_BOUND.load(Ordering::Relaxed), stamp, slot0)
            && (bound < DYN_HEAVY_US || bound <= head_w)
            && revision == WEIGHT_REVISION.load(Ordering::Acquire)
        {
            return res;
        }

        let mut best_j = 0usize;
        let mut best_w = 0u32;
        let mut bound = 0u32;
        let mut segment_end = (slot0 + count) & 127;
        let mut prod_pick = None;
        let mut best_is_consumer = false;
        // 2026-12-22. Where Part A1 is still queued, while Part C waits for it.
        let a1 = queued_part_a1();
        let mut a1_j = None;
        for j in 1..count {
            let ptr = ring.add((read_idx + 1 + j) & 127).read();
            if ptr == 0 {
                segment_end = (slot0 + j) & 127;
                break;
            }
            let phase = (ptr as *const usize).read();
            let (_, hoistable, w) = lpt_eval_phase(phase, base, use_ema, cache.is_some(), allow_dep);
            bound = bound.max(w);
            if hoistable {
                if favor_producer && producer != 0 && phase == producer {
                    prod_pick = Some((j, w));
                }
                if a1 != 0 && phase == a1 {
                    a1_j = Some(j);
                }
                if w > best_w {
                    best_w = w;
                    best_j = j;
                    best_is_consumer = favor_producer && is_consumer(phase);
                }
            }
        }
        if let Some((revision, stamp)) = cache
            && revision == WEIGHT_REVISION.load(Ordering::Acquire)
            && let Ok(bound) = u16::try_from(bound)
        {
            // A later pop must still be inside the same scanned segment.
            let packed = stamp << 30 | (slot0 as u64) << 23 | (segment_end as u64) << 16 | u64::from(bound);
            SEGMENT_BOUND.store(packed, Ordering::Relaxed);
        }

        let mut prioritize_producer = false;
        if let Some((prod_j, prod_w)) = prod_pick {
            prioritize_producer = head_ready && is_consumer(head_phase);
            if prioritize_producer || best_is_consumer {
                best_j = prod_j;
                if prioritize_producer {
                    best_w = prod_w;
                }
            }
        } else if favor_producer && head_ready && producer != 0 && head_phase == producer && best_is_consumer {
            return res;
        }
        let should_hoist = best_j > 0
            && (prioritize_producer || !head_ready || (best_w >= DYN_HEAVY_US && best_w > head_w));
        // 2026-12-22. Part C is not started ahead of a Part A1 still queued,
        // at the head or at `a1_j`: C waits for A1's exit, and a worker that
        // took C first would only stand in that wait (vodka a3d61e3). With
        // no A1 queued the pick is as before.
        let pick = if should_hoist { best_j } else { 0 };
        let best_j = if a1 == 0 {
            pick
        } else {
            let picked = (ring.add((read_idx + 1 + pick) & 127).read() as *const usize).read();
            pick_a1_before_c(pick, picked, if head_phase == a1 { Some(0) } else { a1_j })
        };
        let should_hoist = best_j > 0;
        if should_hoist {
            let best_ptr = ring.add((read_idx + 1 + best_j) & 127).read();
            // Rotate ring[0..=best_j] right by 1 so all remaining tasks preserve exact FIFO order.
            for k in (1..=best_j).rev() {
                let src = (read_idx + 1 + k - 1) & 127;
                let dst = (read_idx + 1 + k) & 127;
                ring.add(dst).write(ring.add(src).read());
            }
            ring.add(slot0).write(best_ptr);
            ACTIVE_DYN_HOISTED.fetch_add(1, Ordering::AcqRel);
            TLS_DYN_HOISTED.with(|c| c.set(true));
            if !head_ready {
                DYN_UNREADY_SKIP.fetch_add(1, Ordering::Relaxed);
            } else {
                DYN_HOIST_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    res
}

/// `CMAC_SUBRENDER_SKIP_YIELD` (on unless `0`): the `Sleep(0)` at
/// [`TASK_YIELD_RETURN`] returns at once inside a recording task.
fn subrender_skip_yield_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| default_on(std::env::var("CMAC_SUBRENDER_SKIP_YIELD").ok().as_deref()))
}

/// `CMAC_SUBRENDER_DEFER_WAKE` (on unless `0` / `off`, as vodka 0.9.0): a wave's
/// workers are woken after its sentinels are queued, outside the queue mutex
/// (`lpt_wake_wave`). 2026-12-22.
fn subrender_defer_wake_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| default_on(std::env::var("CMAC_SUBRENDER_DEFER_WAKE").ok().as_deref()))
}

fn lighting_boost_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            profile("LIGHTING_BOOST").ok().map(str::trim),
            Some("0" | "false" | "off" | "no")
        )
    })
}

fn lighting_split_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            profile("LIGHTING_SPLIT").ok().map(str::trim),
            Some("0" | "false" | "off" | "no")
        )
    })
}

fn lighting_split_3way_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        lighting_split_enabled()
            && !matches!(
                profile("LIGHTING_SPLIT_3WAY").ok().map(str::trim),
                Some("0" | "false" | "off" | "no")
            )
    })
}

fn lighting_split_4way_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        lighting_split_3way_enabled()
            && !matches!(
                profile("LIGHTING_SPLIT_4WAY").ok().map(str::trim),
                Some("0" | "false" | "off" | "no")
            )
    })
}

fn rt_phase_boost_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !matches!(
            profile("RT_PHASE_BOOST").ok().map(str::trim),
            Some("0" | "false" | "off" | "no")
        );
        tracing::info!("perf: critical-path priority boost for RT phase=78 (RT_PHASE_BOOST) on={on}");
        on
    })
}

fn p11_split_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            profile("P11_SPLIT").ok().map(str::trim),
            Some("0" | "false" | "off" | "no")
        )
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ThreeWaySync {
    None,
    Past46,
    Past47,
    Full,
}

/// Parses `LIGHTING_3WAY_SYNC`. Defaults to `Past46` so Part C (`0x14280c0`,
/// `0x3564a30`, `0x1429220`, `0x142a430`) waits until Part A / A2 passes `0x47`,
/// preventing data races on the deferred-lighting globals `0x08769dc4`, `0x08769d2c`,
/// `0x08d422a0`, and `0x08d422b0` written/read by `0x16c8260` and `0x35d89f0`.
fn parse_three_way_sync(val: Option<&str>) -> ThreeWaySync {
    let Some(val) = val else {
        return ThreeWaySync::Past46;
    };
    match val.trim().to_ascii_lowercase().as_str() {
        "none" | "0" | "off" => ThreeWaySync::None,
        "past46" | "46" => ThreeWaySync::Past46,
        "past47" | "47" => ThreeWaySync::Past47,
        "full" | "all" => ThreeWaySync::Full,
        _ => ThreeWaySync::Past46,
    }
}

fn lighting_3way_sync() -> ThreeWaySync {
    static MODE: OnceLock<ThreeWaySync> = OnceLock::new();
    *MODE.get_or_init(|| parse_three_way_sync(profile("LIGHTING_3WAY_SYNC").ok()))
}

fn lighting_prof_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        matches!(
            profile("LIGHTING_PROF").ok().map(str::trim),
            Some("1" | "true" | "on" | "yes")
        )
    })
}

// ============================================================================
// Parallel Split of Lighting Phase (`phase=1`, `0x15b4aa0`/`0x15b4ab0`) &
// Phase 11 (`phase=11`, `0x1258ad0`/`0x1258ae0`)
// ============================================================================
// Splits `0x15b4ab0` at exact RT-depth=0, crossing-branches=0 boundaries:
//   - Part A1 (`0x3e..0x15b511b`): depth copy + `UnlockRT`, jumps to Epilog.
//   - Part A2 (`0x15b5120..0x48`): binds per-thread `gctx` globals, signals
//     `PAST_46` at `0x47`, `PAST_47` at `0x48`, `PART_A_DONE` at `0x49`, then
//     jumps to Epilog (`0x15b6d84`).
//   - Part B (`0x49..0x4b`): injected right after Part A/A2 in `run_phases`'s
//     ring so the title allocates adjacent GPU command lists in exact submission
//     order with native `texture tracking` cross-list barrier resolution. Waits
//     for `PAST_46` before `49b` (`0x15b6207`, only with a mirror on screen)
//     and before the reflection lighting (`0x15b62eb`, always unless
//     `CMAC_LIGHT_62EB=0`), signals `PART_B_DONE` at `0x15b63b4`, and jumps to
//     Epilog (or finishes `0x4e..0x53` in 2-way mode).
//   - Part C (`0x15b63ab..0x53`): runs `LockRT(1)` + `0x4e..0x53` + Epilog.

#[repr(C, align(64))]
struct RenderPhase {
    dep_sem: usize,  // +0x00
    fn_ptr: usize,   // +0x08
    this_ptr: usize, // +0x10
    arg_u32: u32,    // +0x18
    phase_id: u32,   // +0x1C
    _pad: [u64; 4],  // +0x20..+0x40
}

#[repr(transparent)]
struct StaticPhase(UnsafeCell<RenderPhase>);

// SAFETY: Written exclusively on the single Render thread inside `run_phases`
// before subrender workers are woken for the wave, and only after the previous
// split set has drained (`claim_split_set` on `LIGHT_IN_FLIGHT` /
// `P11_IN_FLIGHT`); read-only by workers while the set is in flight.
unsafe impl Sync for StaticPhase {}

impl StaticPhase {
    const fn new(phase_id: u32) -> Self {
        Self(UnsafeCell::new(RenderPhase {
            dep_sem: 0,
            fn_ptr: 0,
            this_ptr: 0,
            arg_u32: 0,
            phase_id,
            _pad: [0; 4],
        }))
    }

    #[inline]
    fn addr(&self) -> usize {
        self.0.get() as usize
    }

    /// # Safety
    /// Must only be called on the Render thread after `claim_split_set`
    /// succeeded for this phase's group (no worker is executing it and it is
    /// not queued).
    #[inline]
    unsafe fn write(&self, fn_ptr: usize, this_ptr: usize, arg_u32: u32, phase_id: u32) {
        // SAFETY: exclusive Render-thread access before wave dispatch.
        let p = unsafe { &mut *self.0.get() };
        p.dep_sem = 0;
        p.fn_ptr = fn_ptr;
        p.this_ptr = this_ptr;
        p.arg_u32 = arg_u32;
        p.phase_id = phase_id;
    }
}

static PART_A2_PHASE: StaticPhase = StaticPhase::new(1);
static PART_B_PHASE: StaticPhase = StaticPhase::new(1);
static PART_C_PHASE: StaticPhase = StaticPhase::new(1);
static P11_B_PHASE: StaticPhase = StaticPhase::new(0x0B);

/// Size of the title's `grcViewport` struct (`this_ptr + 0x780` in Lighting,
/// copied verbatim by the title and `slot_viewports()` with no self-pointers).
const LIGHT_VIEWPORT_SIZE: usize = 0x730;
/// One private `grcViewport` copy per Lighting split role (`1 = A/A1`, `2 = B`,
/// `3 = C`, `4 = A2`), 64-byte aligned so each slot satisfies 16-byte SIMD
/// loads (`vmovaps`) and occupies disjoint cache lines.
const LIGHT_VIEWPORT_SLOTS: usize = 4;

#[repr(C, align(64))]
struct StaticViewport(UnsafeCell<[u8; LIGHT_VIEWPORT_SIZE]>);

// SAFETY: Slot `role - 1` is written and mutated exclusively by the single
// worker running Lighting split `role` (`1..=4`) during the active frame.
// `claim_split_set` / `release_split_part` on `LIGHT_IN_FLIGHT` guarantees all
// roles finish (`0x15b6d84` -> `0x202d380` -> `0x5003f30(NULL)` clearing
// `tls[0x12b8]`) before the next frame can claim a new split set.
unsafe impl Sync for StaticViewport {}

static LIGHT_VIEWPORTS: [StaticViewport; LIGHT_VIEWPORT_SLOTS] =
    [const { StaticViewport(UnsafeCell::new([0u8; LIGHT_VIEWPORT_SIZE])) }; LIGHT_VIEWPORT_SLOTS];

/// The exact title `RenderPhase` split this frame (Part A / A1 of lighting, Part
/// A of `phase=11`); 0 when none is pending. Set at injection, taken by the
/// worker that starts it (`take_split_source`), so a second instance of the
/// same phase function runs unsplit.
static LIGHT_SRC_PHASE: AtomicUsize = AtomicUsize::new(0);
static P11_SRC_PHASE: AtomicUsize = AtomicUsize::new(0);
/// Tier of the lighting split set now in flight (2, 3 or 4 ways), set with it.
static LIGHT_TIER: AtomicU8 = AtomicU8::new(0);

/// Parts of the current split set not yet finished (`lpt_exec_task` clears
/// each part's bit after its last signal). A new frame splits only once the
/// previous set has fully drained, so the static phases and the sync state
/// are never reused under a running part.
static LIGHT_IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
static P11_IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
const LIGHT_PART_A: u32 = 1 << 0;
const LIGHT_PART_A2: u32 = 1 << 1;
const LIGHT_PART_B: u32 = 1 << 2;
const LIGHT_PART_C: u32 = 1 << 3;
const P11_PART_A: u32 = 1 << 0;
const P11_PART_B: u32 = 1 << 1;
static LIGHT_UNDRAINED_SKIPS: AtomicU64 = AtomicU64::new(0);
static P11_UNDRAINED_SKIPS: AtomicU64 = AtomicU64::new(0);

/// Marks the parts in `mask` in flight if the previous set has drained;
/// false (and nothing changed) while any part of it still runs or is queued.
#[inline]
fn claim_split_set(in_flight: &AtomicU32, mask: u32) -> bool {
    in_flight.compare_exchange(0, mask, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

/// Marks one part finished. Idempotent.
#[inline]
fn release_split_part(in_flight: &AtomicU32, part: u32) {
    in_flight.fetch_and(!part, Ordering::Release);
}

#[inline]
fn is_split_source(src: &AtomicUsize, phase: usize) -> bool {
    phase != 0 && src.load(Ordering::Acquire) == phase
}

/// Takes the frame's split source if `phase` is that exact instance: true at
/// most once per injection, never for another instance of the same function.
#[inline]
fn take_split_source(src: &AtomicUsize, phase: usize) -> bool {
    // Most tasks are unrelated. Avoid two locked compare-exchanges on
    // every such task. Only the exact source still needs an atomic claim
    // (vodka 0.8.1, skuza-oss/vodka, GPL-3.0-or-later, 86feda4).
    is_split_source(src, phase) && src.compare_exchange(phase, 0, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

/// Logs (rate-limited) a frame that stayed unsplit because the previous
/// split set had not drained.
fn note_undrained(group: &str, skips: &AtomicU64, in_flight: &AtomicU32) {
    let n = skips.fetch_add(1, Ordering::Relaxed) + 1;
    if n == 1 || (n >= 64 && n.is_power_of_two()) {
        tracing::warn!(
            "{group} split: previous split set not drained (parts in flight {:#x}); frame left unsplit (skips={n})",
            in_flight.load(Ordering::Acquire),
        );
    }
}

static SPLIT_INSTALLED: AtomicBool = AtomicBool::new(false);
static SPLIT_3WAY_INSTALLED: AtomicBool = AtomicBool::new(false);
static SPLIT_4WAY_INSTALLED: AtomicBool = AtomicBool::new(false);
static SPLIT_ACTIVE_THIS_FRAME: AtomicBool = AtomicBool::new(false);
static SPLIT_3WAY_ACTIVE_THIS_FRAME: AtomicBool = AtomicBool::new(false);
static SPLIT_4WAY_ACTIVE_THIS_FRAME: AtomicBool = AtomicBool::new(false);
static P11_SPLIT_INSTALLED: AtomicBool = AtomicBool::new(false);
static P11_SPLIT_ACTIVE_THIS_FRAME: AtomicBool = AtomicBool::new(false);
static P11_EPOCH: AtomicU64 = AtomicU64::new(0);
static P11_READY_FAST: AtomicBool = AtomicBool::new(true);
static P11_SYNC: (Mutex<(u64, bool)>, Condvar) = (Mutex::new((0, true)), Condvar::new());
static P11_PROF_FRAMES: AtomicU64 = AtomicU64::new(0);
static P11_PROF_A_US: AtomicU64 = AtomicU64::new(0);
static P11_PROF_B_US: AtomicU64 = AtomicU64::new(0);
static SPLIT_EPOCH: AtomicU64 = AtomicU64::new(0);
static PAST_46_FAST: AtomicBool = AtomicBool::new(true);
static PAST_47_FAST: AtomicBool = AtomicBool::new(true);
static PART_A_DONE_FAST: AtomicBool = AtomicBool::new(true);
static PART_B_DONE_FAST: AtomicBool = AtomicBool::new(true);
/// 2026-12-22. Part A1 (four-way) has left the title, epilog included. Stays
/// true in a set that has no A1. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) a3d61e3, 186799e, a6563a8, its adaptation of vodka
/// #3666 and larp-more-better #245 (iPixzl, ZakME); no switch here.
static PART_A1_DONE_FAST: AtomicBool = AtomicBool::new(true);
// 2026-12-22. The state and who waits for what, from vodka v0.9.0
// (skuza-oss/vodka, GPL-3.0-or-later, 2a8ce1a). Only with
// `CMAC_SUBRENDER_TARGETED_WAKE` are B and C woken apart; without it every
// waiter waits on the first event and is woken as before.
// A split has exactly one B and at most one C. A1's exit cannot release
// B, and the earlier marker cannot release C in Past47 or Full mode.
// Register the precise condition under the same mutex as its publication.
#[derive(Clone, Copy)]
enum LightWait {
    Past46,
    A,
    C(ThreeWaySync),
    A1,
}

#[derive(Clone, Copy)]
struct LightProgress {
    epoch: u64,
    past_46: bool,
    past_47: bool,
    a_done: bool,
    b_done: bool,
    a1_done: bool,
    a1_claimed: bool,
    targeted: bool,
    waiting: [Option<LightWait>; 2],
    measure_producer: bool,
    b_since: Option<(LightWait, u64)>,
    producer_delay_us: u64,
}

impl LightProgress {
    const fn new(epoch: u64, wait_for_a1: bool, targeted: bool) -> Self {
        Self {
            epoch, past_46: false, past_47: false, a_done: false, b_done: false,
            a1_done: !wait_for_a1, a1_claimed: false, targeted, waiting: [None; 2],
            measure_producer: false, b_since: None, producer_delay_us: 0,
        }
    }

    fn synced(&self, mode: ThreeWaySync) -> bool {
        match mode {
            ThreeWaySync::None | ThreeWaySync::Past46 => self.past_46,
            ThreeWaySync::Past47 => self.past_47,
            ThreeWaySync::Full => self.a_done && self.b_done,
        }
    }

    fn register(&mut self, wait: LightWait) -> &'static Condvar {
        if self.measure_producer && matches!(wait, LightWait::Past46 | LightWait::A) {
            self.b_since.get_or_insert_with(|| (wait, light_prof_now_us()));
        }
        if !self.targeted {
            return &LIGHT_WAKE[0];
        }
        let index = usize::from(matches!(wait, LightWait::C(_) | LightWait::A1));
        self.waiting[index] = Some(wait);
        &LIGHT_WAKE[index]
    }

    fn take_wakes(&mut self, broadcast: bool) -> [bool; 2] {
        if let Some((wait, since)) = self.b_since
            && match wait {
                LightWait::Past46 => self.past_46,
                LightWait::A => self.a_done,
                _ => false,
            }
        {
            self.producer_delay_us = self.producer_delay_us.saturating_add(light_prof_now_us().saturating_sub(since));
            self.b_since = None;
        }
        if !self.targeted {
            return [broadcast, false];
        }
        std::array::from_fn(|i| {
            let ready = match self.waiting[i] {
                Some(LightWait::Past46) => self.past_46,
                Some(LightWait::A) => self.a_done,
                // An unclaimed A1 needs a wake at the sync point to
                // start the timeout. A claimed one must finish first.
                Some(LightWait::C(mode)) => self.synced(mode) && (self.a1_done || !self.a1_claimed),
                Some(LightWait::A1) => self.a1_done,
                None => false,
            };
            if ready {
                self.waiting[i] = None;
            }
            ready
        })
    }
}

static LIGHT_SYNC: Mutex<LightProgress> = Mutex::new(LightProgress::new(0, false, false));
static LIGHT_WAKE: [Condvar; 2] = [const { Condvar::new() }; 2];

fn publish_light(mut g: std::sync::MutexGuard<'_, LightProgress>, broadcast: bool) {
    let wakes = g.take_wakes(broadcast);
    drop(g);
    for (wake, event) in wakes.into_iter().zip(&LIGHT_WAKE) {
        if wake {
            event.notify_all();
        }
    }
}
/// The longest Part C waits for a Part A1 that no worker has started. Once
/// one has (`light_claim_part_a1`), C waits for its exit however long that
/// takes: A1 signals when it leaves `lpt_exec_task` by any path.
const A1_WAIT_CAP: std::time::Duration = std::time::Duration::from_millis(100);
static A1_WAIT_TIMEOUTS: AtomicU64 = AtomicU64::new(0);

static ORIG_FREE_PHASE: AtomicUsize = AtomicUsize::new(0);
static TITLE_TLS_INDEX: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_SET_VP_TARGET: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_MARKER_TARGET: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_5120_TARGET: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_63B4_TARGET: AtomicUsize = AtomicUsize::new(0);
// Where each jumped-to split stub resumes the title after it has made the
// call it stands in for (the patched call site + 5).
#[unsafe(no_mangle)]
static LIGHT_3F_RESUME: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_5120_RESUME: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_49_RESUME: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static LIGHT_63B4_RESUME: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static P11_58_RESUME: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static P11_6D_RESUME: AtomicUsize = AtomicUsize::new(0);

// Lightweight optional profiler counters (`LIGHTING_PROF=1`)
static LIGHT_PROF_FRAMES: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_A_US: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_A2_US: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_B_US: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_C_US: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_B_WAIT_US: AtomicU64 = AtomicU64::new(0);
static LIGHT_PROF_C_WAIT_US: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// 0 = normal/unsplit, 1 = Part A / A1, 2 = Part B, 3 = Part C, 4 = Part A2 (4-way)
    static TLS_LIGHT_ROLE: Cell<u8> = const { Cell::new(0) };
    static TLS_LIGHT_EPOCH: Cell<u64> = const { Cell::new(0) };
    /// Tier (2, 3 or 4 ways) of the split set this worker's part belongs to,
    /// fixed when the part starts so it never depends on frame-global flags.
    static TLS_LIGHT_TIER: Cell<u8> = const { Cell::new(0) };
    /// 0 = normal/unsplit, 1 = P11 Part A (0x58..0x6c), 2 = P11 Part B (0x6d..0x6f)
    static TLS_P11_ROLE: Cell<u8> = const { Cell::new(0) };
}

#[inline]
fn lighting_split_installed() -> bool {
    SPLIT_INSTALLED.load(Ordering::Acquire)
}

#[inline]
fn p11_split_installed() -> bool {
    P11_SPLIT_INSTALLED.load(Ordering::Acquire)
}

#[inline]
fn light_prof_now_us() -> u64 {
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

#[inline]
unsafe fn read_tls_base() -> usize {
    let idx = TITLE_TLS_INDEX.load(Ordering::Relaxed);
    let table: *const usize;
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) table, options(nostack, readonly, preserves_flags));
        *table.add(idx)
    }
}

/// Starts a split set's sync state. `wait_for_a1` (2026-12-22, vodka
/// a3d61e3): the set is four-way, with a Part A1 that Part C must not
/// overtake.
fn light_sync_reset(wait_for_a1: bool) -> u64 {
    static TARGETED: OnceLock<bool> = OnceLock::new();
    let targeted = *TARGETED.get_or_init(|| {
        let on = default_on(std::env::var("CMAC_SUBRENDER_TARGETED_WAKE").ok().as_deref());
        tracing::info!(on, "subrender: targeted split wakes (CMAC_SUBRENDER_TARGETED_WAKE)");
        on
    });
    light_sync_reset_with(wait_for_a1, targeted)
}

fn light_sync_reset_with(wait_for_a1: bool, targeted: bool) -> u64 {
    static LATE: OnceLock<bool> = OnceLock::new();
    let measure = *LATE.get_or_init(|| {
        let on = default_on(std::env::var("CMAC_SUBRENDER_LATE_PRODUCER").ok().as_deref());
        tracing::info!(on, "subrender: rank repeatedly late split producers (CMAC_SUBRENDER_LATE_PRODUCER)");
        on
    });
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    let epoch = g.epoch.wrapping_add(1);
    let wakes = if g.targeted { g.waiting.map(|wait| wait.is_some()) } else { [true, false] };
    if measure {
        let tier = LIGHT_TIER.load(Ordering::Relaxed);
        PRODUCER_HISTORY.set(PRODUCER_HISTORY.get().advance(RENDER_RUNS.get(), tier, g.producer_delay_us));
    }
    *g = LightProgress::new(epoch, wait_for_a1, targeted);
    g.measure_producer = measure;
    SPLIT_EPOCH.store(epoch, Ordering::Release);
    PAST_46_FAST.store(false, Ordering::Release);
    PAST_47_FAST.store(false, Ordering::Release);
    PART_A_DONE_FAST.store(false, Ordering::Release);
    PART_B_DONE_FAST.store(false, Ordering::Release);
    PART_A1_DONE_FAST.store(!wait_for_a1, Ordering::Release);
    // A waiter of an older epoch (none once the set has drained) must see it.
    // 2026-12-20. Notify after unlocking, as vodka 0.8.1 (skuza-oss/vodka,
    // GPL-3.0-or-later, 86feda4) does, so a woken waiter never blocks again
    // on the lock still held here.
    drop(g);
    if BLOCK_ORDER_ARMED.load(Ordering::Relaxed) == 2 {
        BLOCK_ORDER.next_set();
    }
    for (wake, event) in wakes.into_iter().zip(&LIGHT_WAKE) {
        if wake {
            event.notify_all();
        }
    }
    epoch
}

fn light_signal_past_46() {
    if PAST_46_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    g.past_46 = true;
    publish_light(g, true);
}

fn light_signal_past_47() {
    PAST_46_FAST.store(true, Ordering::Release);
    if PAST_47_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    // Past46 waiters only need this fallback if the earlier marker was
    // skipped. Full waits require both completions (vodka 0.8.1, 86feda4).
    let missed_46 = !g.past_46;
    g.past_46 = true;
    g.past_47 = true;
    publish_light(g, missed_46 || lighting_3way_sync() == ThreeWaySync::Past47);
}

fn light_signal_part_a_done() {
    PAST_46_FAST.store(true, Ordering::Release);
    PAST_47_FAST.store(true, Ordering::Release);
    if PART_A_DONE_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    block_order_wake();
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    g.past_46 = true;
    g.past_47 = true;
    g.a_done = true;
    publish_light(g, true);
}

fn light_signal_part_b_done() {
    if PART_B_DONE_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    block_order_wake();
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    g.b_done = true;
    // Only a Full Part C wait needs B; it also needs A (vodka 0.8.1, 86feda4).
    let both_done = g.a_done;
    publish_light(g, both_done && lighting_3way_sync() == ThreeWaySync::Full);
}

fn light_wait_past_46() {
    light_wait_past_46_for(None);
}

/// [`light_wait_past_46`], given up after `cap` where there is one. False when
/// it gave up: Part A / A2 is then not past its marker and the caller goes on
/// as if it had not waited. Ours (2026-12-22), for the wait at `0x15b62eb`,
/// which is new in every frame of play; the wait at `0x15b6207` has no cap,
/// as before.
fn light_wait_past_46_for(cap: Option<std::time::Duration>) -> bool {
    if PAST_46_FAST.load(Ordering::Acquire) {
        return true;
    }
    let my_epoch = TLS_LIGHT_EPOCH.with(Cell::get);
    let prof = lighting_prof_enabled();
    let start = light_prof_now_us();
    let deadline = cap.map(|cap| std::time::Instant::now() + cap);
    let mut gave_up = false;
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    while g.epoch == my_epoch && !g.past_46 {
        let Some(deadline) = deadline else {
            g = g.register(LightWait::Past46).wait(g).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        // Looked at under the lock the marker is published under, so a
        // marker that came in time is never taken for a give-up.
        let now = std::time::Instant::now();
        if now >= deadline {
            gave_up = true;
            // Part B waits no longer: no targeted wake is kept for it.
            g.waiting[0] = None;
            break;
        }
        g = g.register(LightWait::Past46).wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
    }
    drop(g);
    let elapsed = light_prof_now_us().saturating_sub(start);
    TLS_B_BLOCKED_US.with(|wait| wait.set(wait.get().saturating_add(elapsed)));
    if prof {
        LIGHT_PROF_B_WAIT_US.fetch_add(elapsed, Ordering::Relaxed);
    }
    !gave_up
}

/// 2026-12-22. The exact Part A1 instance (four-way) while it is still
/// queued and Part C waits for its exit, 0 otherwise. The worker that starts
/// it takes it (`take_split_source`).
#[inline]
fn queued_part_a1() -> usize {
    if PART_A1_DONE_FAST.load(Ordering::Acquire) {
        0
    } else {
        LIGHT_SRC_PHASE.load(Ordering::Acquire)
    }
}

/// A worker is about to run Part A1 (four-way). From here Part C's wait for
/// it has no cap: an A1 that is slow or preempted still unlocks the render
/// targets, and C must not lock them under it (vodka 186799e, 2026-12-22).
fn light_claim_part_a1() {
    // A set that does not wait for A1 has nothing to tell C.
    if PART_A1_DONE_FAST.load(Ordering::Acquire) {
        return;
    }
    LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner()).a1_claimed = true;
}

/// Part A1 (four-way) left `lpt_exec_task`: its depth copy, `UnlockRT` and
/// epilog are done, so Part C may take the render target lock (vodka
/// a3d61e3, 2026-12-22).
fn light_signal_part_a1_done() {
    if PART_A1_DONE_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    block_order_wake();
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    g.a1_done = true;
    publish_light(g, true);
}

fn light_wait_part_c() {
    light_wait_part_c_for(lighting_3way_sync(), A1_WAIT_CAP);
}

/// 2026-12-22. Holds Part C until the configured sync point of A / A2 and,
/// in a four-way set, until Part A1 has left the title. Part A1 unlocks the
/// render targets (`0x15b511b`) that Part C locks again right after this
/// wait (`0x15b63b4`), and by vodka's account both go through the title's
/// shared lock state: a Part C that overtook Part A1 showed as flickering
/// shadows. An A1 a worker has started is waited for without a limit. Only
/// the wait for an A1 nobody has started ends after `a1_cap`, so a set whose
/// A1 never reaches a worker costs one late frame and no hang. Returns false
/// on that timeout. From vodka (skuza-oss/vodka, GPL-3.0-or-later) a3d61e3
/// and 186799e.
fn light_wait_part_c_for(mode: ThreeWaySync, a1_cap: std::time::Duration) -> bool {
    // 2026-12-20. A Part C never runs unsynchronized: no wait asked turns
    // the three-way split off (`allow_three_way`), and a stray None waits
    // for past 46 (vodka 0.8.1, f202b48).
    let ready_fast = || {
        PART_A1_DONE_FAST.load(Ordering::Acquire)
            && match mode {
                ThreeWaySync::None | ThreeWaySync::Past46 => PAST_46_FAST.load(Ordering::Acquire),
                ThreeWaySync::Past47 => PAST_47_FAST.load(Ordering::Acquire),
                ThreeWaySync::Full => PART_A_DONE_FAST.load(Ordering::Acquire) && PART_B_DONE_FAST.load(Ordering::Acquire),
            }
    };
    if ready_fast() {
        return true;
    }
    let start = light_prof_now_us();
    let my_epoch = TLS_LIGHT_EPOCH.with(Cell::get);
    let mut a1_deadline = None;
    let mut timed_out = false;
    let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
    while g.epoch == my_epoch {
        if !g.synced(mode) {
            g = g.register(LightWait::C(mode)).wait(g).unwrap_or_else(|e| e.into_inner());
        } else if g.a1_done {
            break;
        } else if g.a1_claimed {
            // A1 is running and signals at its exit. Going on now would
            // lock the targets it has yet to unlock.
            g = g.register(LightWait::A1).wait(g).unwrap_or_else(|e| e.into_inner());
        } else {
            // Only an A1 nobody has started is outstanding. The cap runs
            // from here, and is looked at again under this lock, so an A1
            // claimed before it expires is waited for.
            let now = std::time::Instant::now();
            let deadline = *a1_deadline.get_or_insert(now + a1_cap);
            if now >= deadline {
                timed_out = true;
                break;
            }
            g = g.register(LightWait::A1).wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
    }
    if g.epoch == my_epoch {
        g.waiting[1] = None;
    }
    drop(g);
    if timed_out {
        let n = A1_WAIT_TIMEOUTS.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 1 || (n >= 64 && n.is_power_of_two()) {
            tracing::warn!(
                "lighting split: Part C went on after {} ms, no worker had started Part A1 (timeouts={n})",
                a1_cap.as_millis(),
            );
        }
    }
    let elapsed = light_prof_now_us().saturating_sub(start);
    TLS_C_BLOCKED_US.with(|wait| wait.set(wait.get().saturating_add(elapsed)));
    if lighting_prof_enabled() {
        LIGHT_PROF_C_WAIT_US.fetch_add(elapsed, Ordering::Relaxed);
    }
    !timed_out
}

fn light_wait_at_4e(role: u8) {
    if role != 2 {
        return;
    }
    if !PART_A_DONE_FAST.load(Ordering::Acquire) {
        let start = light_prof_now_us();
        let my_epoch = TLS_LIGHT_EPOCH.with(Cell::get);
        let mut g = LIGHT_SYNC.lock().unwrap_or_else(|e| e.into_inner());
        while g.epoch == my_epoch && !g.a_done {
            g = g.register(LightWait::A).wait(g).unwrap_or_else(|e| e.into_inner());
        }
        drop(g);
        let elapsed = light_prof_now_us().saturating_sub(start);
        TLS_B_BLOCKED_US.with(|wait| wait.set(wait.get().saturating_add(elapsed)));
        if lighting_prof_enabled() {
            LIGHT_PROF_B_WAIT_US.fetch_add(elapsed, Ordering::Relaxed);
        }
    }
}

static PART_A2_CALLS: AtomicU64 = AtomicU64::new(0);
static PART_B_CALLS: AtomicU64 = AtomicU64::new(0);
static PART_C_CALLS: AtomicU64 = AtomicU64::new(0);
static P11_B_CALLS: AtomicU64 = AtomicU64::new(0);

/// Entry point of the injected Part A2 `RenderPhase` (4-way lighting): invokes
/// `0x15b4ab0` directly so Prolog runs on Part A2's worker thread and
/// `cmac_light_at_3f` redirects to `0x15b5120` (after depth copy + `UnlockRT`).
#[inline(never)]
extern "system" fn lighting_part_a2_entry(this_ptr: usize, arg_u32: u32) -> u64 {
    PART_A2_CALLS.fetch_add(1, Ordering::Relaxed);
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x015B_4AB0` is the byte-verified lighting body entry.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base + 0x015B_4AB0) };
    body(this_ptr, arg_u32)
}

/// Entry point of the injected Part B `RenderPhase`: invokes `0x15b4ab0` directly
/// so Prolog runs on Part B's worker thread and `cmac_light_at_3f` redirects to
/// `0x15b5c3c` (`Marker 0x49`). Distinct static counter prevents `/OPT:ICF`
/// folding with `lighting_part_c_entry`.
#[inline(never)]
extern "system" fn lighting_part_b_entry(this_ptr: usize, arg_u32: u32) -> u64 {
    PART_B_CALLS.fetch_add(1, Ordering::Relaxed);
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x015B_4AB0` is the byte-verified lighting body entry.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base + 0x015B_4AB0) };
    body(this_ptr, arg_u32)
}

/// Entry point of the injected Part C `RenderPhase`: invokes `0x15b4ab0` directly
/// so Prolog runs on Part C's worker thread and `cmac_light_at_3f` redirects to
/// `0x15b63ab` (`LockRT(1)` + `Marker 0x4e..0x53`).
#[inline(never)]
extern "system" fn lighting_part_c_entry(this_ptr: usize, arg_u32: u32) -> u64 {
    PART_C_CALLS.fetch_add(1, Ordering::Relaxed);
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x015B_4AB0` is the byte-verified lighting body entry.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base + 0x015B_4AB0) };
    body(this_ptr, arg_u32)
}

/// Entry point of the injected `phase=11` Part B `RenderPhase`: invokes `0x1258ae0`
/// directly so Prolog runs on Part B's worker thread and `cmac_p11_at_58`
/// redirects to `0x12590b2` (`Marker 0x6d..0x6f` + Epilog).
#[inline(never)]
extern "system" fn p11_part_b_entry(this_ptr: usize, arg_u32: u32) -> u64 {
    P11_B_CALLS.fetch_add(1, Ordering::Relaxed);
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: `base + 0x0125_8AE0` is the byte-verified P11 body entry.
    let body: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(base + 0x0125_8AE0) };
    body(this_ptr, arg_u32)
}

/// Detour of `0x4ea5b20(mgr, phase)` (returns a completed `RenderPhase` to the
/// title's intrusive free list). Prevents our static injected phases from ever
/// entering the title's pool while still clearing `tls[0x10e8] = 0`.
extern "system" fn safe_free_phase(mgr: usize, phase: usize) -> u64 {
    if phase == PART_A2_PHASE.addr()
        || phase == PART_B_PHASE.addr()
        || phase == PART_C_PHASE.addr()
        || phase == P11_B_PHASE.addr()
    {
        // SAFETY: matches byte-verified `0x4ea5b43: mov qword ptr [rax + 0x10e8], 0`.
        unsafe {
            let tls = read_tls_base();
            *((tls + 0x10E8) as *mut usize) = 0;
        }
        return 0;
    }
    // SAFETY: original trampoline stored by `cmac_loader::detour`.
    let orig: extern "system" fn(usize, usize) -> u64 = unsafe { std::mem::transmute(ORIG_FREE_PHASE.load(Ordering::Acquire)) };
    orig(mgr, phase)
}

/// Scans `run_phases(list)`'s 128-entry ring buffer and inserts Lighting split
/// phases (`PART_A2_PHASE`, `PART_B_PHASE`, `PART_C_PHASE`) immediately after
/// `phase=1` (`0x15b4aa0`, `dep_sem == 0`, parallel flag set).
/// Returns `(split_active, three_way_active, four_way_active)`.
fn inject_lighting_split(list: usize, base: usize) -> (bool, bool, bool) {
    if list == 0 || !lighting_split_enabled() {
        return (false, false, false);
    }
    let want_3way = SPLIT_3WAY_INSTALLED.load(Ordering::Acquire) && lighting_split_3way_enabled();
    let want_4way = want_3way && SPLIT_4WAY_INSTALLED.load(Ordering::Acquire) && lighting_split_4way_enabled();
    let add_n = if want_4way { 3usize } else if want_3way { 2usize } else { 1usize };
    // SAFETY: called on the single Render thread at entry of `run_phases(list)`
    // before `run_phases` pops from the ring buffer.
    unsafe {
        let entries = (list + 0x50) as *mut usize;
        let write_ptr = (list + 0x450) as *mut u32;
        let read_idx = *((list + 0x454) as *const u32) as usize;
        let count_ptr = (list + 0x458) as *mut u32;
        let write_idx = write_ptr.read() as usize;
        let count = count_ptr.read() as usize;

        if count < 4 || count + add_n > 121 || (read_idx + count) % 128 != write_idx % 128 {
            return (false, false, false);
        }
        let flags = *((list + 0x530) as *const usize);
        if flags == 0 || *((flags + 4) as *const u32) == 0x8000_0000 {
            return (false, false, false);
        }

        let target_fn = base + 0x015B_4AA0;
        let part_a2_addr = PART_A2_PHASE.addr();
        let part_b_addr = PART_B_PHASE.addr();
        let part_c_addr = PART_C_PHASE.addr();
        let mut found_j: Option<usize> = None;
        for j in 0..count {
            let slot = (read_idx + 1 + j) % 128;
            let phase = entries.add(slot).read();
            if phase == 0 || phase == part_a2_addr || phase == part_b_addr || phase == part_c_addr {
                continue;
            }
            let dep_sem = (phase as *const usize).read();
            let fn_ptr = ((phase + 0x08) as *const usize).read();
            let phase_id = ((phase + 0x1C) as *const u32).read();
            if dep_sem == 0 && fn_ptr == target_fn && phase_id == 1 {
                found_j = Some(j);
                break;
            }
        }
        let Some(lj) = found_j else {
            return (false, false, false);
        };

        // The previous frame's parts must have finished before the static
        // phases and the sync state are reused; otherwise this frame runs unsplit.
        let mask = LIGHT_PART_A
            | LIGHT_PART_B
            | if want_3way { LIGHT_PART_C } else { 0 }
            | if want_4way { LIGHT_PART_A2 } else { 0 };
        if !claim_split_set(&LIGHT_IN_FLIGHT, mask) {
            note_undrained("lighting", &LIGHT_UNDRAINED_SKIPS, &LIGHT_IN_FLIGHT);
            return (false, false, false);
        }

        let src_phase = entries.add((read_idx + 1 + lj) % 128).read();
        let src_this = ((src_phase + 0x10) as *const usize).read();
        let src_arg = ((src_phase + 0x18) as *const u32).read();

        LIGHT_TIER.store(if want_4way { 4 } else if want_3way { 3 } else { 2 }, Ordering::Relaxed);
        // 2026-12-22. A four-way set's Part C waits for its Part A1.
        light_sync_reset(want_4way);
        // Only this exact instance becomes Part A (`lpt_exec_task`).
        LIGHT_SRC_PHASE.store(src_phase, Ordering::Release);

        if want_4way {
            PART_A2_PHASE.write(lighting_part_a2_entry as *const () as usize, src_this, src_arg, 1);
        }
        PART_B_PHASE.write(lighting_part_b_entry as *const () as usize, src_this, src_arg, 1);
        if want_3way {
            PART_C_PHASE.write(lighting_part_c_entry as *const () as usize, src_this, src_arg, 1);
        }

        for j in (lj + 1..count).rev() {
            let from = (read_idx + 1 + j) % 128;
            let to = (read_idx + 1 + j + add_n) % 128;
            entries.add(to).write(entries.add(from).read());
        }
        if want_4way {
            entries.add((read_idx + 1 + lj + 1) % 128).write(part_a2_addr);
            entries.add((read_idx + 1 + lj + 2) % 128).write(part_b_addr);
            entries.add((read_idx + 1 + lj + 3) % 128).write(part_c_addr);
        } else {
            entries.add((read_idx + 1 + lj + 1) % 128).write(part_b_addr);
            if want_3way {
                entries.add((read_idx + 1 + lj + 2) % 128).write(part_c_addr);
            }
        }
        write_ptr.write(((write_idx + add_n) % 128) as u32);
        count_ptr.write((count + add_n) as u32);

        (true, want_3way, want_4way)
    }
}

fn p11_sync_reset(already_ready: bool) {
    let mut g = P11_SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    g.0 = g.0.wrapping_add(1);
    g.1 = already_ready;
    P11_EPOCH.store(g.0, Ordering::Release);
    P11_READY_FAST.store(already_ready, Ordering::Release);
    // A waiter of an older epoch (none once the set has drained) must see it.
    drop(g);
    P11_SYNC.1.notify_all();
}

fn p11_signal_ready() {
    if P11_READY_FAST.swap(true, Ordering::AcqRel) {
        return;
    }
    let mut g = P11_SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    g.1 = true;
    drop(g);
    P11_SYNC.1.notify_all();
}

fn p11_wait_ready() {
    if P11_READY_FAST.load(Ordering::Acquire) {
        return;
    }
    let my_epoch = P11_EPOCH.load(Ordering::Acquire);
    let mut g = P11_SYNC.0.lock().unwrap_or_else(|e| e.into_inner());
    while g.0 == my_epoch && !g.1 {
        g = P11_SYNC.1.wait(g).unwrap_or_else(|e| e.into_inner());
    }
}

/// Scans `run_phases(list)`'s 128-entry ring buffer and inserts `P11_B_PHASE`
/// immediately after `phase=11` (`0x1258ad0`, parallel flag set) so the title
/// submits `P11-A` (`0x58..0x6c`) and `P11-B` (`0x6d..0x6f`) as adjacent GPU
/// command lists with native `texture tracking` barriers. When `phase=11` has a
/// non-null `dep_sem`, `P11-A` keeps it and signals `P11_READY` immediately
/// upon passing the semaphore wait (`lpt_exec_task` entry), while `P11-B`
/// waits on `P11_READY` if `dep_sem` wasn't already signaled.
fn inject_p11_split(list: usize, base: usize) -> bool {
    if list == 0 || !p11_split_enabled() {
        return false;
    }
    // SAFETY: called on the single Render thread at entry of `run_phases(list)`.
    unsafe {
        let entries = (list + 0x50) as *mut usize;
        let write_ptr = (list + 0x450) as *mut u32;
        let read_idx = *((list + 0x454) as *const u32) as usize;
        let count_ptr = (list + 0x458) as *mut u32;
        let write_idx = write_ptr.read() as usize;
        let count = count_ptr.read() as usize;

        if count < 4 || count + 1 > 121 || (read_idx + count) % 128 != write_idx % 128 {
            return false;
        }
        let flags = *((list + 0x530) as *const usize);
        if flags == 0 || *((flags + 0x0B * 4) as *const u32) == 0x8000_0000 {
            return false;
        }

        let target_fn = base + 0x0125_8AD0;
        let p11_b_addr = P11_B_PHASE.addr();
        let mut found_j: Option<usize> = None;
        for j in 0..count {
            let slot = (read_idx + 1 + j) % 128;
            let phase = entries.add(slot).read();
            if phase == 0 || phase == p11_b_addr {
                continue;
            }
            let fn_ptr = ((phase + 0x08) as *const usize).read();
            let phase_id = ((phase + 0x1C) as *const u32).read();
            if fn_ptr == target_fn && phase_id == 0x0B {
                found_j = Some(j);
                break;
            }
        }
        let Some(pj) = found_j else {
            return false;
        };

        // The previous frame's P11 parts must have finished before
        // `P11_B_PHASE` and `P11_SYNC` are reused; otherwise run unsplit.
        if !claim_split_set(&P11_IN_FLIGHT, P11_PART_A | P11_PART_B) {
            note_undrained("phase=11", &P11_UNDRAINED_SKIPS, &P11_IN_FLIGHT);
            return false;
        }

        let src_phase = entries.add((read_idx + 1 + pj) % 128).read();
        let src_dep_sem = (src_phase as *const usize).read();
        let src_this = ((src_phase + 0x10) as *const usize).read();
        let src_arg = ((src_phase + 0x18) as *const u32).read();
        let already_ready = if src_dep_sem == 0 {
            true
        } else {
            (*(src_dep_sem as *const AtomicI32)).load(Ordering::Acquire) < 0
        };

        p11_sync_reset(already_ready);
        // Only this exact instance becomes P11 Part A (`lpt_exec_task`).
        P11_SRC_PHASE.store(src_phase, Ordering::Release);
        P11_B_PHASE.write(p11_part_b_entry as *const () as usize, src_this, src_arg, 0x0B);

        for j in (pj + 1..count).rev() {
            let from = (read_idx + 1 + j) % 128;
            let to = (read_idx + 1 + j + 1) % 128;
            entries.add(to).write(entries.add(from).read());
        }
        entries.add((read_idx + 1 + pj + 1) % 128).write(p11_b_addr);
        write_ptr.write(((write_idx + 1) % 128) as u32);
        count_ptr.write((count + 1) as u32);
        true
    }
}

/// Binds a static global CBV (`base + cbv_rva`) into `gctx + 0x5540` under the
/// engine's global var ID at `base + id_rva`, matching `0x3574440` / `0x1d9c50`.
#[inline]
unsafe fn bind_static_cbv(base: usize, gctx: usize, id_rva: usize, cbv_rva: usize) {
    // `gctx + 0x5540` holds 8-byte CBV pointers up to `gctx + 0x70C0` (`0x1B80 / 8 = 880` slots).
    const MAX_GLOBAL_CBV_SLOTS: usize = (0x70C0 - 0x5540) / 8;
    unsafe {
        let id = *((base + id_rva) as *const u16) as u32;
        let slot = (id >> 2) as usize;
        if id == 0 || slot >= MAX_GLOBAL_CBV_SLOTS {
            return;
        }
        let cbv = (base + cbv_rva) as u64;
        let cell = (gctx + 0x5540 + slot * 8) as *mut u64;
        if cell.read() != cbv {
            cell.write(cbv);
            let dirty = (gctx + 0x20) as *mut u64;
            dirty.write(dirty.read() | (0x1000u64 << (id & 3)));
            let notify: extern "system" fn(usize, u32, u32) = std::mem::transmute(base + 0x04DA_8E20);
            notify(gctx, id, 0);
            *((gctx + 0x70C0 + slot * 2) as *mut u16) = 0;
        }
    }
}

/// Called by `cmac_light_vp` (`0x15b4b3a: call 0x5003ee0`, right after
/// `lea rcx, [rbx + 0x780]; mov [rsp + 0x98], rcx`).
///
/// Lighting (`0x15b4ab0`) was authored single-threaded and holds only one
/// `grcViewport` (`0x730` bytes) at `this_ptr + 0x780`, which every part
/// mutates in place via `tls[0x12b8]` (`0x4e3d5c0` SetWorldMtx, `0x146c320` ->
/// `0x4fa0510` TAA jitter zero/restore + projection recompute, `0x35d4260`,
/// `0x20cf4a0`). For each split role (`1..=4`), snapshots the read-only source
/// `grcViewport` into that role's private copy so concurrent Lighting parts
/// never race on matrices or clip planes. Returns 0 on unsplit passthrough.
extern "C" fn on_light_vp(orig_vp: usize) -> usize {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if orig_vp == 0 || role == 0 || usize::from(role) > LIGHT_VIEWPORT_SLOTS {
        return 0;
    }
    let dst = LIGHT_VIEWPORTS[(role - 1) as usize].0.get().cast::<u8>();
    // SAFETY: `orig_vp` is the live `grcViewport` at `this_ptr + 0x780` (`0x730`
    // bytes), which stays strictly read-only once every split role redirects
    // away from it, and `dst` is this role's exclusive aligned buffer.
    unsafe {
        std::ptr::copy_nonoverlapping(orig_vp as *const u8, dst, LIGHT_VIEWPORT_SIZE);
    }
    dst as usize
}

/// Replicates retail `0x15b4dd8..0x15b4e0c`: Part A1 computes
/// `dil = (*(u64*)(p + 0x248) != 0) && (*(u32*)(p + 8) != 0)` where
/// `p = *(u64*)(base + 0x8fdc570)`. Part A2 tests `dil` at `0x15b57e8`,
/// `0x15b5875`, and `0x15b59ea` before `0x15b59ed: mov rdi, rbx`.
///
/// # Safety
/// `state_slot` must be readable and hold either 0 or a pointer to a live state
/// object covering offsets `+0x8..+0x250`.
#[inline]
unsafe fn read_light_a2_dil(state_slot: *const usize) -> usize {
    // SAFETY: caller guarantees `state_slot` is readable.
    let p = unsafe { state_slot.read() };
    if p == 0 {
        return 0;
    }
    // SAFETY: caller guarantees non-null `p` covers `+0x8..+0x250`.
    let has_target = unsafe { ((p + 0x248) as *const u64).read() != 0 };
    let enabled = unsafe { ((p + 0x08) as *const u32).read() != 0 };
    usize::from(has_target && enabled)
}

#[cfg(test)]
static TEST_3F_REDIRECT: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
static TEST_A2_STATE_SLOT: AtomicUsize = AtomicUsize::new(0);

/// Called by `cmac_light_at_3f` (`0x15b4b71`). For Part A2 (`role == 4`),
/// Part B (`role == 2`), or Part C (`role == 3`), binds the pure per-thread
/// `gctx` deferred lighting globals (zero draws), writes the expected entry
/// `rdi` into `out_rdi` (`dil` boolean for Part A2, `this_ptr` for Part B/C),
/// and returns the target jump address.
extern "C" fn on_light_at_3f(this_ptr: usize, out_rdi: *mut usize) -> usize {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role != 2 && role != 3 && role != 4 {
        return 0;
    }
    #[cfg(test)]
    {
        let redirect = TEST_3F_REDIRECT.load(Ordering::Acquire);
        if redirect != 0 {
            let new_rdi = match role {
                4 => {
                    let slot = TEST_A2_STATE_SLOT.load(Ordering::Acquire) as *const usize;
                    // SAFETY: test sets `TEST_A2_STATE_SLOT` to a readable pointer before redirect.
                    unsafe { read_light_a2_dil(slot) }
                }
                _ => this_ptr,
            };
            if !out_rdi.is_null() {
                // SAFETY: `cmac_light_at_3f` passes a valid writable stack slot.
                unsafe { out_rdi.write(new_rdi) };
            }
            return redirect;
        }
    }
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: called on Part A2/B/C's subrender worker after Prolog initialized TLS
    // and `gctx`; these helpers are verified pure per-thread `gctx` bindings
    // with zero draws and zero shared global writes.
    unsafe {
        let tls = read_tls_base();
        let gctx = *((tls + 0x12A8) as *const usize);
        // Depth copy (`0x11018c0`) is executed by Part A1 on GPU before Part A2/B/C submits.
        *((tls + 0x973) as *mut u8) = 1;
        *((tls + 0x974) as *mut u32) = 0;
        if role != 4 {
            // Stochastic RT Reflections per-thread TLS state set by Part A2 (`0x15b5723` ->
            // `0x358f5a0(0)` and `0x15b5728` -> `0x3598ef0`) and read by Part B & C.
            *((tls + 0x9A0) as *mut u32) = 0;
            *((tls + 0x9A4) as *mut u8) = 1;
            *((tls + 0x9A5) as *mut u8) = 0;
        }

        let bind_gbuffers: extern "system" fn(usize) = std::mem::transmute(base + 0x050D_0D10);
        if gctx != 0 {
            bind_gbuffers(gctx);
            bind_static_cbv(base, gctx, 0x0876_A790, 0x0876_A750);
            bind_static_cbv(base, gctx, 0x0876_F2E0, 0x0876_F2A0);
        }
        if role != 4 {
            let bind_depth_srv: extern "system" fn() = std::mem::transmute(base + 0x050C_CB70);
            let bind_cbv_1: extern "system" fn() = std::mem::transmute(base + 0x001D_9C50);
            let bind_cbv_2: extern "system" fn() = std::mem::transmute(base + 0x001D_9CF0);
            let bind_gi_cbv: extern "system" fn() = std::mem::transmute(base + 0x0357_4440);
            bind_depth_srv();
            bind_cbv_1();
            bind_cbv_2();
            bind_gi_cbv();
        }
        let new_rdi = match role {
            4 => read_light_a2_dil((base + LIGHT_A2_STATE_PTR_RVA) as *const usize),
            _ => this_ptr,
        };
        if !out_rdi.is_null() {
            out_rdi.write(new_rdi);
        }
    }
    match role {
        4 => base + 0x015B_5120,
        3 => base + 0x015B_63AB,
        _ => base + 0x015B_5C3C,
    }
}

/// Called by `cmac_light_at_5120` (`0x15b5120: call 0x50ccb70`, right after
/// depth copy + `UnlockRT(0x4fa7ab0)`, at exact RT-depth=0, crossing=0).
/// In 4-way split mode, Part A1 (`role == 1`) jumps directly to Epilog.
extern "C" fn on_light_at_5120() -> usize {
    if TLS_LIGHT_TIER.with(Cell::get) != 4 {
        return 0;
    }
    if TLS_LIGHT_ROLE.with(Cell::get) == 1 {
        return LPT_BASE.load(Ordering::Relaxed) + 0x015B_6D84;
    }
    0
}

/// Called by `cmac_light_at_49` (`0x15b5c66`). For Part A (`role == 1` in 2/3-way)
/// or Part A2 (`role == 4` in 4-way), signals `PART_A_DONE` and returns Epilog.
extern "C" fn on_light_at_49() -> usize {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role != 1 && role != 4 {
        return 0;
    }
    light_signal_part_a_done();
    LPT_BASE.load(Ordering::Relaxed) + 0x015B_6D84
}

/// Called by `cmac_p11_at_58` (`0x1258b62: call 0x369a50`, Marker `0x58`).
/// For P11 Part B (`role == 2`), binds the per-worker viewport (`0x5003ee0`)
/// and depth/color global (`0x50cc3c0(0)`), then jumps to `0x12590b2` (`0x6d`).
extern "C" fn on_p11_at_58(this_ptr: usize) -> usize {
    if TLS_P11_ROLE.with(Cell::get) != 2 {
        return 0;
    }
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: called on P11 Part B's worker after Prolog set `r15 = tls+0x12a8`,
    // `rsi = gctx`, `rdi = this_ptr`. Replays the exact per-worker viewport and
    // global binding active at `0x12590b2`.
    unsafe {
        let tls = read_tls_base();
        let gctx = *((tls + 0x12A8) as *const usize);
        let worker_idx = *((tls + 0x1294) as *const u8) as usize;
        let vp_ptr = this_ptr + 0x7C0 + worker_idx * 0x730;
        let set_vp: extern "system" fn(usize) = std::mem::transmute(base + 0x0500_3EE0);
        let bind_g0: extern "system" fn(u32) = std::mem::transmute(base + 0x050C_C3C0);
        let bind_gbuffers: extern "system" fn(usize) = std::mem::transmute(base + 0x050D_0D10);
        let bind_depth_srv: extern "system" fn() = std::mem::transmute(base + 0x050C_CB70);
        let bind_cbv_1: extern "system" fn() = std::mem::transmute(base + 0x001D_9C50);
        let bind_cbv_2: extern "system" fn() = std::mem::transmute(base + 0x001D_9CF0);
        let bind_gi_cbv: extern "system" fn() = std::mem::transmute(base + 0x0357_4440);
        if gctx != 0 {
            bind_gbuffers(gctx);
            bind_static_cbv(base, gctx, 0x0876_A790, 0x0876_A750);
            bind_static_cbv(base, gctx, 0x0876_F2E0, 0x0876_F2A0);
        }
        set_vp(vp_ptr);
        bind_g0(0);
        bind_depth_srv();
        bind_cbv_1();
        bind_cbv_2();
        bind_gi_cbv();
        if gctx != 0 {
            let scene_uav: extern "system" fn() -> usize = std::mem::transmute(base + 0x0542_5710);
            let track: TrackScene = std::mem::transmute(base + 0x04DB_CE00);
            let limit = *((base + 0x0A94_3AB8) as *const u16);
            p11_track_scene_uav(gctx, scene_uav(), limit, track);
        }
    }
    base + 0x0125_90B2
}

type TrackScene = extern "system" fn(usize, u8, usize, *const u8, u16);

/// 2026-12-20. Adapted from @iPixzl's vodka #3186 (e3c339c), as vodka 0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later, f202b48) has it.
/// The sky dispatch at 0x1185f13 writes scene colour without tracking it.
/// Its preceding UAV request (0x93d998) ends up on A's list. Repeat the
/// title's request at 0x1259248 on B so the list fixup cannot move the
/// later UAV-to-RT transition ahead of the sky.
///
/// # Safety
/// B's list is open, gctx is its context, and view is null or the live
/// scene UAV. The byte-checked tracker consumes the range during this call.
unsafe fn p11_track_scene_uav(gctx: usize, view: usize, limit: u16, track: TrackScene) {
    if view == 0 {
        return;
    }
    // SAFETY: the view, texture and context layouts are checked at
    // 0x1259248..0x1259295 before the Phase 11 hooks can be installed.
    unsafe {
        let tex = *((view + 8) as *const usize);
        if tex == 0 || (*((tex + 0x12) as *const u16)).wrapping_sub(1) >= limit {
            return;
        }
        let mut range = 0u64;
        let bytes = (&raw mut range).cast::<u8>();
        std::ptr::copy_nonoverlapping((view + 0x12) as *const u8, bytes, 6);
        *((gctx + 0x121A4) as *mut u8) = 1;
        track(gctx, 1, tex, bytes, 0x105);
    }
}

/// Replicates `0x4addf0` (`EndRenderTargets`): clears `gctx + 0x1237c` from 1
/// to 0 when P11 Part A exits at `0x12590ba` before `0x12590f7: call 0x4addf0`.
///
/// # Safety
/// `gctx` must be 0 or a live worker graphics context covering `+0x1237c`.
#[inline]
unsafe fn clear_p11_rt_active_flag(gctx: usize) {
    if gctx == 0 {
        return;
    }
    // SAFETY: caller guarantees `gctx + 0x1237c` is writable.
    let active = (gctx + GCTX_RT_ACTIVE_OFFSET) as *mut u8;
    if unsafe { active.read() } == 1 {
        unsafe { active.write(0) };
    }
}

/// Called by `cmac_p11_at_6d` (`0x12590ba: call 0x369a50`, Marker `0x6d`).
/// For P11 Part A (`role == 1`), mirrors `0x12590f7: call 0x4addf0` (clears
/// `gctx + 0x1237c`) and returns `0x1259370` (`call 0x200f610` + Epilog
/// `0x1259375`) so `tls[0x12b8]`, `tls[0x972]`, `0x9c3b750[worker]`, and
/// `0x1405f0` batch state are cleaned up without running Part B's `0x35984b0`.
extern "C" fn on_p11_at_6d() -> usize {
    if TLS_P11_ROLE.with(Cell::get) != 1 {
        return 0;
    }
    // SAFETY: called on P11 Part A's worker after Prolog initialized TLS and
    // `gctx`; `0x4addf0` and `0x1259370` are byte-verified in `P11_TARGET_CHECKS`.
    unsafe {
        let tls = read_tls_base();
        let gctx = *((tls + 0x12A8) as *const usize);
        clear_p11_rt_active_flag(gctx);
    }
    LPT_BASE.load(Ordering::Relaxed) + 0x0125_9370
}

/// Called by `cmac_light_at_63b4` (`0x15b63b4: call 0x52d22e0`, right before
/// `LockRT(1)` + `Marker 0x4e..0x53`, at exact RT-depth=0).
/// - In 3/4-way split mode, Part B (`role == 2`) signals `PART_B_DONE` and jumps
///   directly to Epilog (`0x15b6d84`).
/// - Part C (`role == 3`) waits for the configured sync point before calling
///   `0x52d22e0` (`LockRT(1)`) and executing `0x4e..0x53`.
extern "C" fn on_light_at_63b4() -> usize {
    if TLS_LIGHT_TIER.with(Cell::get) < 3 {
        return 0;
    }
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role == 2 {
        light_signal_part_b_done();
        return LPT_BASE.load(Ordering::Relaxed) + 0x015B_6D84;
    }
    if role == 3 {
        light_wait_part_c();
    }
    0
}

/// Replaces `0x15b58ae: call 0x369a50` (`Marker 0x47`). Part A / A2 signals `PAST_46`.
extern "system" fn light_at_47(ctx: usize, marker_id: u32) -> u64 {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role == 1 || role == 4 {
        light_signal_past_46();
    }
    // SAFETY: `LIGHT_MARKER_TARGET` points to `base + 0x0036_9A50`.
    let f: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(LIGHT_MARKER_TARGET.load(Ordering::Relaxed)) };
    f(ctx, marker_id)
}

/// Replaces `0x15b5c14: call 0x369a50` (`Marker 0x48`). Part A / A2 signals `PAST_47`.
extern "system" fn light_at_48(ctx: usize, marker_id: u32) -> u64 {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role == 1 || role == 4 {
        light_signal_past_47();
    }
    // SAFETY: `LIGHT_MARKER_TARGET` points to `base + 0x0036_9A50`.
    let f: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(LIGHT_MARKER_TARGET.load(Ordering::Relaxed)) };
    f(ctx, marker_id)
}

// 2026-12-20. Vodka #3543 by @CHampppppppp, as vodka 0.8.1 (skuza-oss/vodka,
// GPL-3.0-or-later, 7fc1ea0) has it.
// The mirror setup at 0x15b5532 uploads the temporal filter weights to
// A's (four-way: A2's) context. The resolve at 0x15b621b runs on B.
// Carry just the constants across the existing past-46 handoff. The upload
// allocation and descriptor belong to their worker and cannot be shared.
const MIRROR_BYTES: usize = 48;
type UploadConstants = extern "system" fn(usize, u32, *const u8, usize) -> usize;
type NotifyConstants = extern "system" fn(usize, u32, usize);

#[derive(Clone, Copy)]
struct MirrorWeights {
    epoch: u64,
    id: u32,
    bytes: [u8; MIRROR_BYTES],
}

static MIRROR_WEIGHTS: Mutex<Option<MirrorWeights>> = Mutex::new(None);

impl MirrorWeights {
    fn capture(role: u8, epoch: u64, id: u32, data: &[u8]) -> Option<Self> {
        // Same global CBV array as bind_static_cbv. Only A/A2 run this setup.
        if !matches!(role, 1 | 4) || id == 0 || (id >> 2) >= (0x70C0 - 0x5540) / 8 {
            return None;
        }
        Some(Self { epoch, id, bytes: data.try_into().ok()? })
    }

    fn take_for(pending: &mut Option<Self>, epoch: u64) -> Option<Self> {
        pending.take().filter(|w| w.epoch == epoch)
    }

    /// SAFETY: gctx is B's active context. The two functions must implement
    /// the title's upload and notification ABI checked at 0x25e851b..0x25e854a.
    unsafe fn bind(&self, gctx: usize, upload: UploadConstants, notify: NotifyConstants) {
        let slot = (self.id >> 2) as usize;
        let data = upload(gctx, self.id, self.bytes.as_ptr(), MIRROR_BYTES);
        notify(gctx, self.id, data);
        // SAFETY: same global id and context layout as the original upload.
        unsafe { ((gctx + 0x70C0 + slot * 2) as *mut u16).write(0) };
    }
}

fn record_mirror_weights(role: u8, id: u32, data: &[u8]) {
    if let Some(weights) = MirrorWeights::capture(role, TLS_LIGHT_EPOCH.with(Cell::get), id, data) {
        *MIRROR_WEIGHTS.lock().unwrap_or_else(|e| e.into_inner()) = Some(weights);
    }
}

/// Replaces `0x25e852e: call 0x4e3d460` (the mirror weights upload).
extern "system" fn light_mirror_weights(ctx: usize, id: u32, src: *const u8, len: usize) -> usize {
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: the original call and its stack source are checked before installation.
    let upload: UploadConstants = unsafe { std::mem::transmute(base + MIRROR_UPLOAD.rva) };
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role != 0 && len == MIRROR_BYTES && !src.is_null() {
        // SAFETY: the checked caller initializes the entire block at rsp + 0x20.
        let data = unsafe { std::slice::from_raw_parts(src, len) };
        record_mirror_weights(role, id, data);
    }
    upload(ctx, id, src, len)
}

fn take_mirror_weights() -> Option<MirrorWeights> {
    if TLS_LIGHT_ROLE.with(Cell::get) != 2 {
        return None;
    }
    light_wait_past_46();
    let epoch = TLS_LIGHT_EPOCH.with(Cell::get);
    MirrorWeights::take_for(&mut MIRROR_WEIGHTS.lock().unwrap_or_else(|e| e.into_inner()), epoch)
}

fn bind_mirror_weights(weights: MirrorWeights) {
    let base = LPT_BASE.load(Ordering::Relaxed);
    // SAFETY: called on B's worker inside the mirror block with live TLS.
    unsafe {
        let gctx = *((read_tls_base() + 0x12A8) as *const usize);
        if gctx != 0 {
            let upload: UploadConstants = std::mem::transmute(base + MIRROR_UPLOAD.rva);
            let notify: NotifyConstants = std::mem::transmute(base + MIRROR_NOTIFY.rva);
            weights.bind(gctx, upload, notify);
        }
    }
}

/// Replaces `0x15b6207: call 0x3298510` (`49b`). Part B waits for `PAST_46`
/// before `0x25eed00` could touch ping-pong history `0x076b9000`, then binds
/// the mirror filter weights A / A2 uploaded to its own context.
extern "system" fn light_at_49b(a: usize, b: usize, c: usize, d: usize) -> u64 {
    if let Some(weights) = take_mirror_weights() {
        bind_mirror_weights(weights);
    }
    // SAFETY: `base + 0x0329_8510` is the byte-verified `49b` target.
    let f: extern "system" fn(usize, usize, usize, usize) -> u64 =
        unsafe { std::mem::transmute(LPT_BASE.load(Ordering::Relaxed) + 0x0329_8510) };
    f(a, b, c, d)
}

// ============================================================================
// Part B's reflection lighting waits for Part A / A2's bind of the same block
// ============================================================================
// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later), commit
// 7de8424 (#5123, cause traced by @Baboi2), `apps/larp/src/subrender.rs`
// `light_at_62eb` and `reflection_lighting_in_order`. Ours are the switch, the
// counts (vodka has two, only with its profiler) and the line a minute.
//
// Read in the title's code (build b99f876b, 2026-12-22):
//   - `0x52d22b0(ctx)` binds global block 0x2F, 0x30 or 0x31 by the thread's
//     reflection mode (`tls + 0x9a0`), 0x2F for the mode of these passes.
//   - Part A2 makes that bind first, at `0x358f643` (from `0x15b5723`), before
//     marker 0x47. Part B makes it at `0x359519c`, inside the pass that
//     `0x15b62eb` calls: after the pass bound the reflection rays' own views
//     and before the dispatch that lights the rays with them.
//   - The first bind of a frame (`0x4d5880`) runs the block's setter
//     (`0x41ca10`), which rebinds the shadow, light, depth and G-buffer views
//     on the binding thread's context (`ctx + 0x40`, `+ 0x39c0`, `+ 0x5540`),
//     then fills the block's shared table from that context (`0x4fd29e0`).
//   - `0x15b61f4` jumps past Part B's older wait (`0x15b6207`) unless a mirror
//     is on screen.
//
// A Part B that came first would run the setter inside its own open pass, and
// Part A2, finding the block written, would never have its views bound on its
// own context.

/// The global block the lighting phase's reflection passes bind.
const REFLECTION_BLOCK: usize = 0x2F;
const REFLECTION_LIGHTING_RVA: usize = 0x0359_A320;

/// `CMAC_LIGHT_62EB`: what the hook at `0x15b62eb` does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReflectionOrder {
    /// `0`, `off`, `false`, `no`: the hook is not placed.
    Off,
    /// `count`: placed, counts, does not wait (what happens without the fix).
    Count,
    /// Anything else, and the default: Part B waits.
    Wait,
}

fn parse_reflection_order(value: Option<&str>) -> ReflectionOrder {
    if !default_on(value) {
        ReflectionOrder::Off
    } else if value.is_some_and(|v| v.trim().eq_ignore_ascii_case("count")) {
        ReflectionOrder::Count
    } else {
        ReflectionOrder::Wait
    }
}

fn reflection_order() -> ReflectionOrder {
    static MODE: OnceLock<ReflectionOrder> = OnceLock::new();
    *MODE.get_or_init(|| parse_reflection_order(std::env::var("CMAC_LIGHT_62EB").ok().as_deref()))
}

/// What became of Part B's reflection lighting, by the order it came in.
#[derive(Default)]
struct ReflectionCounts {
    /// Passes of Part B, and those that came before Part A / A2 was past its bind.
    passes: AtomicU64,
    early: AtomicU64,
    /// Early ones that found the block not set yet, though it was set when the
    /// pass ended: without the wait, the setter can run inside the open pass
    /// (it does if Part A2 is not there before the pass binds the block).
    at_risk: AtomicU64,
    /// Times the setter did run in Part B's pass. The wait is there for 0.
    set_in_pass: AtomicU64,
    waited_us: AtomicU64,
    longest_us: AtomicU64,
    /// Waits given up at [`REFLECTION_WAIT_CAP`] since the last line, and
    /// since the start (for the warning).
    gave_up: AtomicU64,
    gave_up_ever: AtomicU64,
}

/// The longest Part B waits at `0x15b62eb` (ours, 2026-12-22; vodka's wait has
/// no limit). Part A / A2 ends the wait at its marker or when it leaves
/// `lpt_exec_task` by any path, and reading found no way for it to be held up
/// by the waiting Part B. The limit is for what reading did not find: a frame
/// in which Part A2 takes a quarter of a second is a hitch already, and going
/// on then is what the engine did before this wait existed (the pass may have
/// its views replaced in that one frame), where waiting on would freeze the
/// picture.
const REFLECTION_WAIT_CAP: std::time::Duration = std::time::Duration::from_millis(250);

impl ReflectionCounts {
    const fn new() -> Self {
        Self {
            passes: AtomicU64::new(0),
            early: AtomicU64::new(0),
            at_risk: AtomicU64::new(0),
            set_in_pass: AtomicU64::new(0),
            waited_us: AtomicU64::new(0),
            longest_us: AtomicU64::new(0),
            gave_up: AtomicU64::new(0),
            gave_up_ever: AtomicU64::new(0),
        }
    }

    /// Runs `run`, in Part B only once Part A / A2 is past its bind of
    /// [`REFLECTION_BLOCK`] when `wait` names how long to wait for that at
    /// most. `block_set` reads whether the block is written this frame.
    #[inline]
    fn in_order(&self, wait: Option<std::time::Duration>, block_set: impl Fn() -> bool, run: impl FnOnce() -> u64) -> u64 {
        if TLS_LIGHT_ROLE.with(Cell::get) != 2 {
            return run();
        }
        self.passes.fetch_add(1, Ordering::Relaxed);
        let early = !PAST_46_FAST.load(Ordering::Acquire);
        let unset = early && !block_set();
        if early {
            self.early.fetch_add(1, Ordering::Relaxed);
            if let Some(cap) = wait {
                let blocked = TLS_B_BLOCKED_US.with(Cell::get);
                if !light_wait_past_46_for(Some(cap)) {
                    self.gave_up.fetch_add(1, Ordering::Relaxed);
                    let n = self.gave_up_ever.fetch_add(1, Ordering::Relaxed) + 1;
                    if n == 1 || (n >= 64 && n.is_power_of_two()) {
                        tracing::warn!(
                            "lighting split: Part B went on to its reflection lighting after {} ms without Part A2 past its \
                             bind of the shared reflection views (times so far: {n}); the frame is a long one, and its \
                             reflections may flicker once",
                            cap.as_millis(),
                        );
                    }
                }
                let waited = TLS_B_BLOCKED_US.with(Cell::get).saturating_sub(blocked);
                self.waited_us.fetch_add(waited, Ordering::Relaxed);
                self.longest_us.fetch_max(waited, Ordering::Relaxed);
            }
        }
        let (result, sets) = crate::hooks::global_table_sets(REFLECTION_BLOCK, run);
        if sets != 0 {
            self.set_in_pass.fetch_add(u64::from(sets), Ordering::Relaxed);
        }
        // With ray-traced reflections off nobody sets the block, and the
        // pass returns at once: nothing was at risk.
        if unset && block_set() {
            self.at_risk.fetch_add(1, Ordering::Relaxed);
        }
        result
    }
}

static REFLECTIONS: ReflectionCounts = ReflectionCounts::new();

/// Replaces `0x15b62eb: call 0x359a320`, which lights the reflection rays. It
/// takes no arguments and the title ignores what it returns.
extern "system" fn light_at_62eb() -> u64 {
    // SAFETY: `base + REFLECTION_LIGHTING_RVA` is the byte-verified target of this call.
    let f: extern "system" fn() -> u64 =
        unsafe { std::mem::transmute(LPT_BASE.load(Ordering::Relaxed) + REFLECTION_LIGHTING_RVA) };
    REFLECTIONS.in_order(
        (reflection_order() == ReflectionOrder::Wait).then_some(REFLECTION_WAIT_CAP),
        || crate::hooks::global_table_written(REFLECTION_BLOCK),
        || f(),
    )
}

/// How often each split lighting part ran each global block's setter since the
/// last line: `[part][block]`, the parts by `TLS_LIGHT_ROLE` (1 A / A1, 2 B,
/// 3 C, 4 A2). Off the split no thread has a role and nothing is counted.
///
/// The title sets every block of the lighting phase on one thread, so the
/// parts after the first find it set. The line a minute names each block that is
/// set now by one part and now by a later one. That is a place to look and no
/// fault by itself: here it did harm because the setter ran in an open pass.
static LIGHT_BLOCK_SETS: [[AtomicU32; 64]; 4] = [const { [const { AtomicU32::new(0) }; 64] }; 4];

/// Global block `block`'s setter ran on this thread (`crate::hooks`).
pub(super) fn block_set(block: usize) {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if let Some(blocks) = usize::from(role).checked_sub(1).and_then(|part| LIGHT_BLOCK_SETS.get(part))
        && let Some(count) = blocks.get(block)
    {
        count.fetch_add(1, Ordering::Relaxed);
    }
    let armed = BLOCK_ORDER_ARMED.load(Ordering::Relaxed);
    if armed != 0 && role != 0 {
        BLOCK_ORDER.set(block, role, TLS_LIGHT_EPOCH.with(Cell::get), armed == 2);
    }
    if armed == 2 {
        // Whoever set it, a later part may be waiting for just this. The
        // title's byte is a plain store: the fence puts it before the look
        // at the waiters, as their count's increment is before their look
        // at the byte.
        std::sync::atomic::fence(Ordering::SeqCst);
        BLOCK_ORDER.wake();
    }
}

/// The lighting parts by their place in `LIGHT_BLOCK_SETS` (`TLS_LIGHT_ROLE`
/// less one), in the title's own order of the phase.
const LIGHT_PARTS: [(usize, &str); 4] = [(0, "A1"), (3, "A2"), (1, "B"), (2, "C")];

// ============================================================================
// 2026-12-22. Ours (CMAC): the order in which the parts of the split lighting
// phase set the title's shared blocks, counted, and kept on request.
//
// The title runs the lighting phase on one thread, so of two binds of a block
// the one earlier in its code is the frame's first and runs the setter; the
// later one binds the address alone. The split runs the parts side by side,
// and the first bind is then whichever part comes first. A setter rebinds
// views on the binding thread's context (`0x4d5880`: the block's function from
// the table at `0x146202af0`, then `0x4fd29e0` copies them into the shared
// table), so a later part that comes first runs it at a place where the title
// never does. Two such cases were found by eye and fixed one by one in vodka:
// block 0x01 (Part C before Part A1, "flickering shadows", a3d61e3) and block
// 0x2F (Part B before Part A2, the flickering glass at night, 7de8424, above).
//
// Read in the title's code (build b99f876b, 2026-12-22) for block 0x2B, whose
// setter is `0xc6f5f0`: Part A2 binds it at `0x3589eca`, at the START of the
// pass called from `0x15b5550`, before that pass binds its own views. Part B
// binds it at `0x357d309`, in its first call (`0x15b5c6b`), AFTER that pass
// has bound some twenty views of its own (`0x4dbce00`). Both passes run only
// with the title's byte `0x14876d283` set; the reflection passes go by another
// (`0x14876e10c`). Neither vodka v0.9.0 nor LARP More Better v0.8.1 has a
// guard for it.
//
// What is here does not say that any of this shows on screen. It counts the
// one event that is out of the title's order: a part set a block and a part
// EARLIER in the title's code bound it afterwards in the same frame. And
// unless `CMAC_LIGHT_BLOCK_ORDER` says otherwise, a later part does not set
// such a block before the earlier parts have set it or are done (on by
// default since 2026-12-22, the owner's word: everything on).

/// `CMAC_LIGHT_BLOCK_ORDER`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BlockOrder {
    /// `0`, `off`, `false`, `no`: nothing is looked at.
    Off,
    /// `count`: what is out of order is counted, and no part waits.
    Count,
    /// Unset, `1`, `on`, `wait` and anything else: Part B and Part C wait as well.
    Wait,
}

fn parse_block_order(value: Option<&str>) -> BlockOrder {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => BlockOrder::Off,
        Some("count") => BlockOrder::Count,
        _ => BlockOrder::Wait,
    }
}

fn block_order() -> BlockOrder {
    static MODE: OnceLock<BlockOrder> = OnceLock::new();
    *MODE.get_or_init(|| parse_block_order(std::env::var("CMAC_LIGHT_BLOCK_ORDER").ok().as_deref()))
}

/// What [`block_order`] asks for once the lighting split is placed: 0 nothing
/// (also before that, and without the split), 1 counts, 2 waits as well.
static BLOCK_ORDER_ARMED: AtomicU8 = AtomicU8::new(0);

/// The longest a part waits for an earlier part to set a block. An earlier
/// part reaches its bind within its own run, a fraction of a millisecond in a
/// frame that is not a hitch; a part that waits this long goes on and sets the
/// block itself, as it does without the switch.
const BLOCK_ORDER_CAP: std::time::Duration = std::time::Duration::from_millis(2);

/// A part's place in the title's own order of the lighting phase.
fn part_rank(role: u8) -> Option<u8> {
    match role {
        1 => Some(0),
        4 => Some(1),
        2 => Some(2),
        3 => Some(3),
        _ => None,
    }
}

/// The order of the parts' block setters in a split set: who set what, what
/// was out of the title's order, and the wait that keeps the order.
struct BlockOrderState {
    /// Which part ran each block's setter in its split set, until an earlier
    /// part's bind has been counted against it: `(epoch << 3) | role`, 0 none.
    setter: [AtomicU64; 64],
    /// `[setter's part][block]`: split sets in which an earlier part bound
    /// the block after this part had set it, since the last line.
    late: [[AtomicU32; 64]; 4],
    late_ever: AtomicU64,
    /// Setters the parts ran since the last line: a minute with none has no line.
    sets: AtomicU64,
    /// The blocks Part A / A1 / A2 (0) and Part B (1) have bound in this
    /// split set and bound in the last one. Only kept while parts wait.
    bound_now: [AtomicU64; 2],
    bound_last: [AtomicU64; 2],
    /// Waits by block since the last line, those given up at the cap, and
    /// their time.
    waits: [AtomicU32; 64],
    gave_up: AtomicU64,
    waited_us: AtomicU64,
    longest_us: AtomicU64,
    lock: Mutex<()>,
    wake: Condvar,
    waiters: AtomicU32,
    /// sc-barriers-05 (AMD, `CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS`): the blocks a
    /// later part still waits for; all of them unless the switch is on an AMD
    /// card. A wait for a block outside it is skipped and counted here.
    mask: AtomicU64,
    skipped: [AtomicU32; 64],
}

impl BlockOrderState {
    const fn new() -> Self {
        Self {
            setter: [const { AtomicU64::new(0) }; 64],
            late: [const { [const { AtomicU32::new(0) }; 64] }; 4],
            late_ever: AtomicU64::new(0),
            sets: AtomicU64::new(0),
            bound_now: [const { AtomicU64::new(0) }; 2],
            bound_last: [const { AtomicU64::new(0) }; 2],
            waits: [const { AtomicU32::new(0) }; 64],
            gave_up: AtomicU64::new(0),
            waited_us: AtomicU64::new(0),
            longest_us: AtomicU64::new(0),
            lock: Mutex::new(()),
            wake: Condvar::new(),
            waiters: AtomicU32::new(0),
            mask: AtomicU64::new(cmac_gpu::amd_speed::registry::BLOCK_ORDER_ALL),
            skipped: [const { AtomicU32::new(0) }; 64],
        }
    }

    /// Part `role` bound `block` in this split set (for the next set's waits).
    #[inline]
    fn learn(&self, block: usize, role: u8) {
        let now = match role {
            1 | 4 => &self.bound_now[0],
            2 => &self.bound_now[1],
            _ => return,
        };
        let bit = 1u64 << block;
        if now.load(Ordering::Relaxed) & bit == 0 {
            now.fetch_or(bit, Ordering::Relaxed);
        }
    }

    /// Part `role` of split set `epoch` ran `block`'s setter.
    fn set(&self, block: usize, role: u8, epoch: u64, learn: bool) {
        let Some(setter) = self.setter.get(block) else {
            return;
        };
        setter.store((epoch << 3) | u64::from(role), Ordering::Relaxed);
        self.sets.fetch_add(1, Ordering::Relaxed);
        if learn {
            self.learn(block, role);
        }
    }

    /// Part `role` of split set `epoch` bound `block` and found it set.
    /// Counted once a set and block if a part later in the title's order had
    /// set it. The setter's record is written before its bind lets go of the
    /// block's lock, which this bind has passed.
    #[inline]
    fn bound(&self, block: usize, role: u8, epoch: u64, learn: bool) {
        let Some(setter) = self.setter.get(block) else {
            return;
        };
        let by = setter.load(Ordering::Relaxed);
        let by_role = (by & 7) as u8;
        if by != 0
            && by >> 3 == (epoch << 3) >> 3
            && let (Some(set_at), Some(bound_at)) = (part_rank(by_role), part_rank(role))
            && set_at > bound_at
            && setter.compare_exchange(by, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok()
        {
            self.late[usize::from(by_role) - 1][block].fetch_add(1, Ordering::Relaxed);
        }
        if learn {
            self.learn(block, role);
        }
    }

    /// A new split set begins: what the parts bound in the last one is what
    /// the next one's waits go by.
    fn next_set(&self) {
        for (last, now) in self.bound_last.iter().zip(&self.bound_now) {
            last.store(now.swap(0, Ordering::Relaxed), Ordering::Relaxed);
        }
        std::sync::atomic::fence(Ordering::SeqCst);
        self.wake();
    }

    /// Lets every waiting part look again. For the caller to have made what
    /// it waits for visible first (a locked instruction or a fence).
    fn wake(&self) {
        if self.waiters.load(Ordering::SeqCst) != 0 {
            drop(self.lock.lock().unwrap_or_else(|e| e.into_inner()));
            self.wake.notify_all();
        }
    }

    /// Before Part B's or Part C's bind of `block`, which is not set yet:
    /// waits until `ready` (the block is set, the earlier parts are done, or
    /// the split set is over), at most `cap`, if an earlier part bound the
    /// block in the last split set. Returns the microseconds waited.
    ///
    /// The caller holds no lock of the bind gate, so the earlier part is free
    /// to set the block; nothing an earlier part waits for comes from a later
    /// one.
    fn in_order(&self, block: usize, role: u8, cap: std::time::Duration, ready: impl Fn() -> bool) -> u64 {
        let earlier = match role {
            2 => self.bound_last[0].load(Ordering::Relaxed),
            3 => self.bound_last[0].load(Ordering::Relaxed) | self.bound_last[1].load(Ordering::Relaxed),
            _ => 0,
        };
        if block >= 64 || earlier & (1u64 << block) == 0 || ready() {
            return 0;
        }
        // sc-barriers-05: all blocks unless the AMD switch names some.
        if self.mask.load(Ordering::Relaxed) & (1u64 << block) == 0 {
            self.skipped[block].fetch_add(1, Ordering::Relaxed);
            return 0;
        }
        let start = std::time::Instant::now();
        let deadline = start + cap;
        let mut g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let in_time = loop {
            if ready() {
                break true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                break false;
            }
            g = self.wake.wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        };
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        drop(g);
        let waited = start.elapsed().as_micros() as u64;
        self.waits[block].fetch_add(1, Ordering::Relaxed);
        self.waited_us.fetch_add(waited, Ordering::Relaxed);
        self.longest_us.fetch_max(waited, Ordering::Relaxed);
        if !in_time {
            self.gave_up.fetch_add(1, Ordering::Relaxed);
        }
        waited
    }

    /// The line written with each minute's of the session watch. None in a
    /// minute in which no part set a block (no split lighting).
    fn minute(&self, mode: BlockOrder) -> Option<String> {
        let mut late = String::new();
        let mut events = 0u64;
        for block in 0..64 {
            let by: Vec<String> = LIGHT_PARTS
                .iter()
                .filter_map(|&(part, name)| {
                    let n = self.late[part][block].swap(0, Ordering::Relaxed);
                    events += u64::from(n);
                    (n != 0).then(|| format!("{name} {n}"))
                })
                .collect();
            if !by.is_empty() {
                if !late.is_empty() {
                    late.push_str(", ");
                }
                late.push_str(&format!("{block:#04x} ({})", by.join(", ")));
            }
        }
        let mut waits = String::new();
        let mut waited = 0u64;
        for (block, count) in self.waits.iter().enumerate() {
            let n = count.swap(0, Ordering::Relaxed);
            if n != 0 {
                waited += u64::from(n);
                if !waits.is_empty() {
                    waits.push_str(", ");
                }
                waits.push_str(&format!("{block:#04x} {n}"));
            }
        }
        let take = |c: &AtomicU64| c.swap(0, Ordering::Relaxed);
        let (gave_up, waited_us, longest_us) = (take(&self.gave_up), take(&self.waited_us), take(&self.longest_us));
        let sets = take(&self.sets);
        // sc-barriers-05: nothing is ever skipped with every block waiting.
        let mut skipped_text = String::new();
        let mut skipped = 0u64;
        for (block, count) in self.skipped.iter().enumerate() {
            let n = count.swap(0, Ordering::Relaxed);
            if n != 0 {
                skipped += u64::from(n);
                if !skipped_text.is_empty() {
                    skipped_text.push_str(", ");
                }
                skipped_text.push_str(&format!("{block:#04x} {n}"));
            }
        }
        if sets == 0 && events == 0 && waited == 0 && skipped == 0 {
            return None;
        }
        let ever = self.late_ever.fetch_add(events, Ordering::Relaxed) + events;
        let mut line = format!(
            "light split (CMAC_LIGHT_BLOCK_ORDER, {mode:?}): the parts set shared blocks {sets} times this minute; set before \
             an earlier part of the same frame bound them, by the part that set them: {} ({ever} since the start)",
            if late.is_empty() { "none" } else { &late },
        );
        if waited != 0 {
            line.push_str(&format!(
                "; a later part waited {waited} times for an earlier one to set a block ({waits}), {:.1} ms in all, {:.2} ms \
                 at most, and went on without it after {} ms {gave_up} times",
                waited_us as f64 / 1000.0,
                longest_us as f64 / 1000.0,
                BLOCK_ORDER_CAP.as_millis(),
            ));
        }
        let mask = self.mask.load(Ordering::Relaxed);
        if mask != cmac_gpu::amd_speed::registry::BLOCK_ORDER_ALL {
            line.push_str("; ");
            line.push_str(&cmac_gpu::amd_speed::registry::block_order_minute(
                mask,
                waited_us,
                skipped,
                &skipped_text,
                events,
                &late,
            ));
        }
        Some(line)
    }
}

static BLOCK_ORDER: BlockOrderState = BlockOrderState::new();

/// After a part's done flag is set (by a locked exchange): a part that waits
/// for a block may go on.
#[inline]
fn block_order_wake() {
    if BLOCK_ORDER_ARMED.load(Ordering::Relaxed) == 2 {
        BLOCK_ORDER.wake();
    }
}

/// This thread bound global block `block` and found it set (`crate::hooks`).
#[inline]
pub(super) fn block_bound(block: usize) {
    let armed = BLOCK_ORDER_ARMED.load(Ordering::Relaxed);
    if armed == 0 {
        return;
    }
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role != 0 {
        BLOCK_ORDER.bound(block, role, TLS_LIGHT_EPOCH.with(Cell::get), armed == 2);
    }
}

/// Whether a bind that finds its block not set has to ask [`block_in_order`].
#[inline]
pub(super) fn block_order_waits() -> bool {
    BLOCK_ORDER_ARMED.load(Ordering::Relaxed) == 2
}

/// The parts earlier in the title's order than `role` (Part B or Part C) have
/// left the title.
fn earlier_parts_done(role: u8) -> bool {
    PART_A_DONE_FAST.load(Ordering::SeqCst)
        && PART_A1_DONE_FAST.load(Ordering::SeqCst)
        && (role != 3 || PART_B_DONE_FAST.load(Ordering::SeqCst))
}

/// Before this thread's bind of global block `block`, which `written` says is
/// not set yet (`crate::hooks`, with no lock of the bind gate held, unless
/// `CMAC_LIGHT_BLOCK_ORDER` is `0` or `count`): Part B and Part C let the earlier parts set
/// it first ([`BlockOrderState::in_order`]).
pub(super) fn block_in_order(block: usize, written: impl Fn() -> bool) {
    block_in_order_for(block, written, BLOCK_ORDER_CAP);
}

fn block_in_order_for(block: usize, written: impl Fn() -> bool, cap: std::time::Duration) {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role != 2 && role != 3 {
        return;
    }
    let epoch = TLS_LIGHT_EPOCH.with(Cell::get);
    let waited = BLOCK_ORDER.in_order(block, role, cap, || {
        SPLIT_EPOCH.load(Ordering::SeqCst) != epoch || earlier_parts_done(role) || written()
    });
    if waited != 0 {
        // Not the part's own work: kept out of its weight, as its other waits.
        let blocked = if role == 2 { &TLS_B_BLOCKED_US } else { &TLS_C_BLOCKED_US };
        blocked.with(|wait| wait.set(wait.get().saturating_add(waited)));
    }
}

fn block_order_minute() -> Option<String> {
    BLOCK_ORDER.minute(block_order())
}

/// The blocks more than one part set, with each part's count: `0x34 (A2 3500, B 2)`.
fn blocks_set_by_several(sets: &[[u32; 64]; 4]) -> String {
    const PARTS: [(usize, &str); 4] = LIGHT_PARTS;
    let mut out = String::new();
    for block in 0..64 {
        let by: Vec<String> = PARTS
            .iter()
            .filter(|&&(part, _)| sets[part][block] != 0)
            .map(|&(part, name)| format!("{name} {}", sets[part][block]))
            .collect();
        if by.len() > 1 {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(&format!("{block:#04x} ({})", by.join(", ")));
        }
    }
    out
}

/// The line written with each minute's of the session watch. None in a minute
/// with no split lighting.
fn reflection_minute(counts: &ReflectionCounts, sets: &[[AtomicU32; 64]; 4], totals: &AtomicU64, mode: ReflectionOrder) -> Option<String> {
    let take = |c: &AtomicU64| c.swap(0, Ordering::Relaxed);
    let sets: [[u32; 64]; 4] = std::array::from_fn(|part| std::array::from_fn(|b| sets[part][b].swap(0, Ordering::Relaxed)));
    let (passes, early, at_risk, set_in_pass) = (take(&counts.passes), take(&counts.early), take(&counts.at_risk), take(&counts.set_in_pass));
    let (waited, longest, gave_up) = (take(&counts.waited_us), take(&counts.longest_us), take(&counts.gave_up));
    if passes == 0 {
        return None;
    }
    let total = totals.fetch_add(at_risk, Ordering::Relaxed) + at_risk;
    let several = blocks_set_by_several(&sets);
    Some(format!(
        "light split (CMAC_LIGHT_62EB, {mode:?}): {passes} reflection passes of Part B this minute, {early} came before Part A2 \
         had set the shared views, {at_risk} of them so early that without the wait their views could be replaced in the open \
         pass ({total} since the start); replaced: {set_in_pass}; Part B waited {:.1} ms in all, {:.2} ms at most, and went on \
         without Part A2 after {} ms {gave_up} times; shared blocks set by more than one part: {}",
        waited as f64 / 1000.0,
        longest as f64 / 1000.0,
        REFLECTION_WAIT_CAP.as_millis(),
        if several.is_empty() { "none" } else { &several },
    ))
}

fn light_minute() -> Option<String> {
    static TOTAL: AtomicU64 = AtomicU64::new(0);
    reflection_minute(&REFLECTIONS, &LIGHT_BLOCK_SETS, &TOTAL, reflection_order())
}

/// Replaces `0x15b644a: call 0x369a50` (`Marker 0x4e`). In 2-way mode, Part B
/// waits for `PART_A_DONE`; in 3/4-way mode, Part C syncs at `0x15b63b4` via
/// `LIGHTING_3WAY_SYNC` (default `past46`).
extern "system" fn light_at_4e(ctx: usize, marker_id: u32) -> u64 {
    let role = TLS_LIGHT_ROLE.with(Cell::get);
    if role == 2 || role == 3 {
        light_wait_at_4e(role);
    }
    // SAFETY: `LIGHT_MARKER_TARGET` points to `base + 0x0036_9A50`.
    let f: extern "system" fn(usize, u32) -> u64 = unsafe { std::mem::transmute(LIGHT_MARKER_TARGET.load(Ordering::Relaxed)) };
    f(ctx, marker_id)
}

unsafe extern "C" {
    fn cmac_light_vp();
    fn cmac_light_at_3f();
    fn cmac_light_at_5120();
    fn cmac_light_at_49();
    fn cmac_light_at_63b4();
    fn cmac_p11_at_58();
    fn cmac_p11_at_6d();
}

// `cmac_light_vp` is entered by a `call` written over `0x15b4b3a: call 0x5003ee0`
// (`SiteHook::Call`), so `[rsp + 0x00]` is the return address `0x15b4b3f` and
// `[rsp + 0xa0]` is Lighting's saved viewport slot `[rsp + 0x98]`. When a split
// role is active, it swaps both `rcx` and `[rsp + 0xa0]` to that role's private
// `grcViewport` copy and tail-jumps to `0x5003ee0`, keeping the call/ret pair
// (and CET shadow stack) balanced.
//
// The six split stubs are entered by a `jmp` written over a title `call`
// (`install_sites`, `SiteHook::Jump`), so no return address is pushed on
// either the stack or a CET shadow stack. Each stub keeps the call's
// integer and float argument registers, asks its Rust helper (a normal
// `call` that returns with `ret`) where to go, and then either jumps into
// the title (a split part's redirect: the stack is exactly as it was at the
// call site) or makes the original call itself, at the call site's stack
// pointer so the callee sees the same frame, and jumps back to the
// instruction after the patched call. Every `call` here is matched by its
// `ret`, so a shadow stack stays balanced on every path.
//
// Stack: the title's call site has rsp 16-aligned; four pushes keep it so,
// and `sub rsp, 0x60` (or `0x70` in `cmac_light_at_3f` with an 8-byte `out_rdi`
// slot) reserves the 32-byte shadow space plus xmm0..xmm3.
std::arch::global_asm!(
    "
    .globl cmac_light_vp
cmac_light_vp:
    push rcx
    sub rsp, 0x20
    call {on_vp}
    add rsp, 0x20
    pop rcx
    test rax, rax
    jz 1f
    mov rcx, rax
    mov [rsp + 0xa0], rax
1:
    jmp qword ptr [rip + {set_vp_target}]

    .globl cmac_light_at_3f
cmac_light_at_3f:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x70
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    mov [rsp + 0x60], rdi
    mov rcx, rbx
    lea rdx, [rsp + 0x60]
    call {on_3f}
    mov r10, [rsp + 0x60]
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x70
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {marker_target}]
    jmp qword ptr [rip + {resume_3f}]
1:
    mov rdi, r10
    jmp rax

    .globl cmac_light_at_5120
cmac_light_at_5120:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x60
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    call {on_5120}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x60
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {target_5120}]
    jmp qword ptr [rip + {resume_5120}]
1:
    jmp rax

    .globl cmac_light_at_49
cmac_light_at_49:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x60
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    call {on_49}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x60
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {marker_target}]
    jmp qword ptr [rip + {resume_49}]
1:
    jmp rax

    .globl cmac_light_at_63b4
cmac_light_at_63b4:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x60
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    call {on_63b4}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x60
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {target_63b4}]
    jmp qword ptr [rip + {resume_63b4}]
1:
    jmp rax

    .globl cmac_p11_at_58
cmac_p11_at_58:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x60
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    mov rcx, rdi
    call {on_p11_58}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x60
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {marker_target}]
    jmp qword ptr [rip + {resume_p11_58}]
1:
    jmp rax

    .globl cmac_p11_at_6d
cmac_p11_at_6d:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x60
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    call {on_p11_6d}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    add rsp, 0x60
    pop r9
    pop r8
    pop rdx
    pop rcx
    test rax, rax
    jnz 1f
    call qword ptr [rip + {marker_target}]
    jmp qword ptr [rip + {resume_p11_6d}]
1:
    jmp rax
    ",
    on_vp = sym on_light_vp,
    on_3f = sym on_light_at_3f,
    on_5120 = sym on_light_at_5120,
    on_49 = sym on_light_at_49,
    on_63b4 = sym on_light_at_63b4,
    on_p11_58 = sym on_p11_at_58,
    on_p11_6d = sym on_p11_at_6d,
    set_vp_target = sym LIGHT_SET_VP_TARGET,
    marker_target = sym LIGHT_MARKER_TARGET,
    target_5120 = sym LIGHT_5120_TARGET,
    target_63b4 = sym LIGHT_63B4_TARGET,
    resume_3f = sym LIGHT_3F_RESUME,
    resume_5120 = sym LIGHT_5120_RESUME,
    resume_49 = sym LIGHT_49_RESUME,
    resume_63b4 = sym LIGHT_63B4_RESUME,
    resume_p11_58 = sym P11_58_RESUME,
    resume_p11_6d = sym P11_6D_RESUME,
);

/// Parses `SUBRENDER_BOOST_PRIORITY`, the priority critical-path phases
/// (lighting parts, RT `phase=78`) run at. Defaults to `above` (+1) so
/// critical recording stays ahead of background work while staying strictly
/// below Opus/DSP audio workers (`HIGHEST`, +2) and XMA/mixer (`TIME_CRITICAL`,
/// +15), and without preempting `Host::submit` / `thin` on <=16T CPUs.
/// Set `0`/`off` to disable, or `highest` (+2) / `critical` (+15) on request.
fn parse_boost_priority(val: Option<&str>) -> Option<i32> {
    match val.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "none" | "normal") => None,
        Some("above" | "above_normal" | "1") => Some(THREAD_PRIORITY_ABOVE_NORMAL),
        Some("highest" | "2") => Some(THREAD_PRIORITY_HIGHEST),
        Some("critical" | "time_critical" | "15") => Some(THREAD_PRIORITY_TIME_CRITICAL),
        _ => Some(THREAD_PRIORITY_ABOVE_NORMAL),
    }
}

fn boost_priority() -> Option<i32> {
    static PRIORITY: OnceLock<Option<i32>> = OnceLock::new();
    *PRIORITY.get_or_init(|| {
        let priority = parse_boost_priority(profile("SUBRENDER_BOOST_PRIORITY").ok());
        tracing::info!(?priority, "perf: critical-path subrender priority boost (SUBRENDER_BOOST_PRIORITY)");
        priority
    })
}

/// The priority to restore after a boost to `target`, or `None` when no
/// boost is due: the old priority is unknown (`GetThreadPriority` failed) or
/// already at least `target` (never lowered).
fn boost_from(old: i32, target: i32) -> Option<i32> {
    (old != THREAD_PRIORITY_ERROR_RETURN && old < target).then_some(old)
}

/// Boosts the current thread to [`boost_priority`] if it runs lower, returning
/// its previous priority only when the boost took effect, so the caller
/// restores exactly what it changed.
#[inline]
fn boost_current_thread_priority() -> Option<i32> {
    #[cfg(windows)]
    // SAFETY: Win32 pseudo-handle for the calling thread.
    unsafe {
        let target = boost_priority()?;
        let h = GetCurrentThread();
        let old = boost_from(GetThreadPriority(h), target)?;
        if SetThreadPriority(h, target) != 0 {
            Some(old)
        } else {
            static FAILED: AtomicBool = AtomicBool::new(false);
            if !FAILED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "subrender: SetThreadPriority({target}) failed: {}; critical-path boost skipped",
                    std::io::Error::last_os_error()
                );
            }
            None
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[inline]
fn restore_current_thread_priority(old: Option<i32>) {
    #[cfg(windows)]
    if let Some(old) = old {
        // SAFETY: Win32 pseudo-handle for the calling thread.
        let ok = unsafe { SetThreadPriority(GetCurrentThread(), old) } != 0;
        if !ok {
            static FAILED: AtomicBool = AtomicBool::new(false);
            if !FAILED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "subrender: restoring thread priority {old} failed: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
    }
    #[cfg(not(windows))]
    let _ = old;
}

// 2026-12-22. From vodka v0.9.0 (skuza-oss/vodka, GPL-3.0-or-later, 0a27c42),
// `apps/larp/src/subrender.rs`. Off unless asked for.
// The exec hook returns *before* the title signals the task's done event.
// Dropping priority there can deschedule the producer with Render still
// waiting. A verified sentinel hook lets the worker keep +1 through its
// remaining pops and restore after signaling completion, outside all locks.
// Higher explicit priorities stay confined to their original task.
static WAVE_BOOST_ARMED: AtomicBool = AtomicBool::new(false);
thread_local! {
    static WAVE_PRIORITY: Cell<Option<i32>> = const { Cell::new(None) };
}

fn begin_wave_boost(saved: &Cell<Option<i32>>, boost: impl FnOnce() -> Option<i32>) {
    if saved.get().is_none() {
        saved.set(boost());
    }
}

fn finish_wave_boost<R>(saved: &Cell<Option<i32>>, signal: impl FnOnce() -> R, restore: impl FnOnce(i32)) -> R {
    let result = signal();
    if let Some(old) = saved.take() {
        restore(old);
    }
    result
}

extern "system" fn lpt_worker_done(event: usize) -> usize {
    let base = LPT_BASE.load(Ordering::Acquire);
    // SAFETY: SITE_WORKER_DONE calls this same verified SetEvent wrapper.
    let signal: extern "system" fn(usize) -> usize = unsafe { std::mem::transmute(base + 0x5930) };
    WAVE_PRIORITY.with(|saved| {
        finish_wave_boost(saved, || signal(event), |old| restore_current_thread_priority(Some(old)))
    })
}

/// What a worker is about to run.
/// `light`: 0 = other, 1 = Part A / A1, 2 = Part B, 3 = Part C, 4 = lighting unsplit, 5 = Part A2 (4-way).
/// `p11`:   0 = other, 1 = P11 Part A, 2 = P11 Part B, 3 = P11 unsplit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ExecKind {
    light: u8,
    p11: u8,
    rt_bvh: bool,
}

/// Classifies the phase a worker is about to run: the injected parts by
/// their static address, and Part A of either split only for the exact
/// instance injected this frame (taken here, so at most once). Any other
/// instance of the same phase function runs unsplit: it neither skips its
/// second half nor signals the split's waiters.
fn classify_exec_phase(phase: usize, fn_rva: usize, pid: u32) -> ExecKind {
    let mut kind = ExecKind::default();
    if phase == PART_A2_PHASE.addr() {
        kind.light = 5;
    } else if phase == PART_B_PHASE.addr() {
        kind.light = 2;
    } else if phase == PART_C_PHASE.addr() {
        kind.light = 3;
    } else if phase == P11_B_PHASE.addr() {
        kind.p11 = 2;
    } else if take_split_source(&LIGHT_SRC_PHASE, phase) {
        kind.light = 1;
    } else if take_split_source(&P11_SRC_PHASE, phase) {
        kind.p11 = 1;
    } else if fn_rva == 0x015B_4AA0 {
        kind.light = 4;
    } else if fn_rva == 0x0125_8AD0 {
        kind.p11 = 3;
    } else if pid == 0x4E && fn_rva == 0x0093_CD10 {
        kind.rt_bvh = true;
    }
    kind
}

/// The `LIGHT_IN_FLIGHT` / `P11_IN_FLIGHT` bit of a split part (0 if none).
fn split_part_bits(kind: ExecKind) -> (u32, u32) {
    let light = match kind.light {
        1 => LIGHT_PART_A,
        2 => LIGHT_PART_B,
        3 => LIGHT_PART_C,
        5 => LIGHT_PART_A2,
        _ => 0,
    };
    let p11 = match kind.p11 {
        1 => P11_PART_A,
        2 => P11_PART_B,
        _ => 0,
    };
    (light, p11)
}

/// Replaces `0x43c430f: call 0x43c4370` in the subrender worker loop so the
/// critical-path lighting phase (`Part A1/A2/B`) and RT BVH phase (`phase=78`)
/// run at the boost priority (`THREAD_PRIORITY_ABOVE_NORMAL` by default), track
/// split roles / profiling cleanly, release each split part's in-flight bit
/// after its last signal, and feed the live dynamic EMA LPT table.
extern "system" fn lpt_exec_task(task: usize, gctx: usize, async_ctx: usize) -> u64 {
    let base = LPT_BASE.load(Ordering::Relaxed);
    let mut kind = ExecKind::default();
    let mut ema_slot: Option<usize> = None;
    if task != 0 && base != 0 {
        // SAFETY: `task` is a live record in `[0x9c3be60..]`; `[task]` is the phase object.
        unsafe {
            let phase = (task as *const usize).read();
            if phase != 0 {
                let fn_ptr = ((phase + 0x08) as *const usize).read();
                let pid = ((phase + 0x1C) as *const u32).read();
                kind = classify_exec_phase(phase, fn_ptr.wrapping_sub(base), pid);
                ema_slot = Some(match (kind.light, kind.p11) {
                    (1, _) => EMA_LIGHT_A,
                    (_, 1) => EMA_P11_A,
                    _ => lpt_ema_slot(phase, base, fn_ptr, pid),
                });
            }
        }
    }
    let (light_kind, p11_kind, is_rt_bvh) = (kind.light, kind.p11, kind.rt_bvh);
    let (light_part, p11_part) = split_part_bits(kind);
    let is_lighting = light_kind != 0;
    let rt_boost = is_rt_bvh && rt_phase_boost_enabled();
    // The tier of the set this part belongs to, fixed when the set was injected.
    let tier = if light_part != 0 { LIGHT_TIER.load(Ordering::Acquire) } else { 0 };
    let is_4way = tier == 4;
    let prev_prio = if rt_boost || (is_lighting && lighting_boost_enabled() && light_kind != 3) {
        if WAVE_BOOST_ARMED.load(Ordering::Acquire) {
            WAVE_PRIORITY.with(|saved| begin_wave_boost(saved, boost_current_thread_priority));
            None
        } else {
            boost_current_thread_priority()
        }
    } else {
        None
    };

    if is_lighting {
        let tls_role = match light_kind {
            1 => 1,
            2 => 2,
            3 => 3,
            5 => 4,
            _ => 0,
        };
        TLS_LIGHT_ROLE.with(|c| c.set(tls_role));
        TLS_LIGHT_TIER.with(|c| c.set(tier));
        TLS_LIGHT_EPOCH.with(|c| c.set(SPLIT_EPOCH.load(Ordering::Acquire)));
        if light_kind == 1 && is_4way {
            // 2026-12-22. Before A1 enters the title: Part C now waits for
            // its exit (vodka 186799e).
            light_claim_part_a1();
        }
    } else if p11_kind != 0 {
        if p11_kind == 1 {
            // `subrender_exec_task` runs right after `0x43c42f1` cleared `dep_sem`.
            p11_signal_ready();
        } else if p11_kind == 2 {
            p11_wait_ready();
        }
        let p11_role = if p11_kind == 1 || p11_kind == 2 { p11_kind } else { 0 };
        TLS_P11_ROLE.with(|c| c.set(p11_role));
    }

    let track_ema = ema_slot.is_some() && matches!(lpt_mode(), LptMode::Dynamic | LptMode::All);
    let t0 = if track_ema || ((is_lighting || p11_kind != 0) && lighting_prof_enabled()) {
        light_prof_now_us()
    } else {
        0
    };

    if light_kind == 2 {
        TLS_B_BLOCKED_US.with(|wait| wait.set(0));
    } else if light_kind == 3 {
        TLS_C_BLOCKED_US.with(|wait| wait.set(0));
    }

    // SAFETY: `base + 0x43c4370` is `subrender_exec_task`.
    let exec: extern "system" fn(usize, usize, usize) -> u64 = unsafe { std::mem::transmute(base + 0x43C_4370) };
    let res = {
        // The scope in which `waits` skips the task's `Sleep(0)` (vodka v0.9.0,
        // d16acab, 2026-12-22; only with `CMAC_SUBRENDER_SKIP_YIELD`).
        let _task = SKIP_YIELD_ARMED.load(Ordering::Relaxed).then(cmac_hle::modules::waits::RecordingTask::enter);
        // 2026-12-22 (`CMAC_THIN_BACKGROUND_PHASE`; vodka v0.9.0): the
        // title's threads record now.
        let _recording = cmac_gpu::list::enter_recording_task();
        exec(task, gctx, async_ctx)
    };

    let dt = if t0 != 0 { light_prof_now_us().saturating_sub(t0) } else { 0 };
    if track_ema
        && let Some(slot) = ema_slot
    {
        let blocked = match light_kind {
            2 => TLS_B_BLOCKED_US.with(Cell::get),
            3 => TLS_C_BLOCKED_US.with(Cell::get),
            _ => 0,
        };
        let elapsed = dt.saturating_sub(blocked);
        lpt_ema_update(slot, elapsed.min(u64::from(u32::MAX)) as u32);
    }

    if is_lighting {
        // Deadlock-proof safety net: if Part A/A2 or Part B exits by any path, always unblock waiters.
        if (light_kind == 1 && !is_4way) || light_kind == 5 {
            light_signal_part_a_done();
        } else if light_kind == 2 {
            light_signal_part_b_done();
        } else if light_kind == 1 && is_4way {
            // 2026-12-22. Part A1's depth copy, `UnlockRT` and epilog are
            // done on every path: Part C may lock the targets (vodka a3d61e3).
            light_signal_part_a1_done();
        }
        TLS_LIGHT_ROLE.with(|c| c.set(0));
        TLS_LIGHT_TIER.with(|c| c.set(0));
        if light_part != 0 {
            // Last: every signal of this part is out, so the next frame may
            // reuse the static phases and reset the sync state.
            release_split_part(&LIGHT_IN_FLIGHT, light_part);
        }

        if lighting_prof_enabled() && dt >= 1000 {
            if light_kind == 5 {
                LIGHT_PROF_A2_US.fetch_add(dt, Ordering::Relaxed);
            } else if light_kind == 2 {
                LIGHT_PROF_B_US.fetch_add(dt, Ordering::Relaxed);
            } else if light_kind == 3 {
                LIGHT_PROF_C_US.fetch_add(dt, Ordering::Relaxed);
            } else {
                LIGHT_PROF_A_US.fetch_add(dt, Ordering::Relaxed);
                let fr = LIGHT_PROF_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
                if fr.is_multiple_of(120) {
                    let a_ms = LIGHT_PROF_A_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let a2_ms = LIGHT_PROF_A2_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let b_ms = LIGHT_PROF_B_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let c_ms = LIGHT_PROF_C_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let wb_ms = LIGHT_PROF_B_WAIT_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let wc_ms = LIGHT_PROF_C_WAIT_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    tracing::info!(
                        "LIGHTING_SPLIT_PROF (120fr): partA1={a_ms:.2}ms partA2={a2_ms:.2}ms partB={b_ms:.2}ms(wait={wb_ms:.2}ms) partC={c_ms:.2}ms(wait4e={wc_ms:.2}ms)"
                    );
                }
            }
        }
    } else if p11_kind != 0 {
        if p11_kind == 1 {
            p11_signal_ready();
        }
        TLS_P11_ROLE.with(|c| c.set(0));
        if p11_part != 0 {
            release_split_part(&P11_IN_FLIGHT, p11_part);
        }
        if lighting_prof_enabled() && dt >= 500 {
            if p11_kind == 2 {
                P11_PROF_B_US.fetch_add(dt, Ordering::Relaxed);
            } else {
                P11_PROF_A_US.fetch_add(dt, Ordering::Relaxed);
                let fr = P11_PROF_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
                if fr.is_multiple_of(120) {
                    let a_ms = P11_PROF_A_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    let b_ms = P11_PROF_B_US.swap(0, Ordering::Relaxed) as f64 / 120_000.0;
                    tracing::info!("P11_SPLIT_PROF (120fr): p11A={a_ms:.2}ms p11B={b_ms:.2}ms");
                }
            }
        }
    }
    // 2026-12-22. The credit first, as vodka v0.9.0 (0a27c42): lowered to its
    // old priority this thread can lose its core, and no other worker could
    // hoist until it was back.
    if TLS_DYN_HOISTED.with(|c| c.replace(false)) {
        release_credit(&ACTIVE_DYN_HOISTED);
    }
    restore_current_thread_priority(prev_prio);
    res
}

/// Installs the Dynamic LPT scheduler, 4-way Lighting split, P11 split, and
/// RT P78 / Lighting priority boost on retail `1.0.2.1`. Every feature group
/// pre-verifies all its byte signatures before patching any site and fails
/// closed cleanly on any mismatch.
pub(super) fn install_lpt_scheduler(blake3_hex: &str, s: &Subrender, base: usize, threads: usize) {
    if !is_retail_1_0_2_1(blake3_hex, s.run_phases) {
        tracing::info!("subrender LPT/splits: skipping (build is not byte-verified retail 1.0.2.1)");
        return;
    }
    let mode = lpt_mode();
    let want_lpt = mode != LptMode::Off;
    let want_light_split = lighting_split_enabled();
    let want_p11_split = p11_split_enabled();
    let want_light_boost = lighting_boost_enabled();
    let want_rt_boost = rt_phase_boost_enabled();
    let want_skip_yield = subrender_skip_yield_enabled();
    let want_exec = want_lpt
        || want_light_split
        || want_p11_split
        || want_light_boost
        || want_rt_boost
        || want_skip_yield
        || lighting_prof_enabled()
        // (`CMAC_THIN_BACKGROUND_PHASE`; 2026-12-22.)
        || cmac_gpu::list::background_phase_requested();
    if !want_exec {
        tracing::info!("subrender LPT/splits: all features disabled by environment");
        return;
    }

    LPT_THREADS.store(threads as u32, Ordering::Relaxed);
    LPT_BASE.store(base, Ordering::Release);
    LIGHT_SET_VP_TARGET.store(base + 0x0500_3EE0, Ordering::Release);
    LIGHT_MARKER_TARGET.store(base + 0x0036_9A50, Ordering::Release);
    LIGHT_5120_TARGET.store(base + 0x050C_CB70, Ordering::Release);
    LIGHT_63B4_TARGET.store(base + 0x052D_22E0, Ordering::Release);
    LIGHT_3F_RESUME.store(base + SITE_LIGHT_3F.rva + 5, Ordering::Release);
    LIGHT_5120_RESUME.store(base + SITE_LIGHT_5120.rva + 5, Ordering::Release);
    LIGHT_49_RESUME.store(base + SITE_LIGHT_49.rva + 5, Ordering::Release);
    LIGHT_63B4_RESUME.store(base + SITE_LIGHT_63B4.rva + 5, Ordering::Release);
    P11_58_RESUME.store(base + SITE_P11_58.rva + 5, Ordering::Release);
    P11_6D_RESUME.store(base + SITE_P11_6D.rva + 5, Ordering::Release);

    let call = |f: usize| SiteHook::Call(f);
    let jump = |f: usize| SiteHook::Jump(f);

    // SAFETY: image is retail `1.0.2.1` mapped at `base`, before any title thread runs.
    // Every group pre-verifies all expected bytes before patching any site and
    // is placed whole or not at all (`install_sites`).
    unsafe {
        // 1. Exec wrapper (feeds live EMA, thread priority boosts, and split TLS roles).
        let exec_ok = match install_sites(base, &[(SITE_EXEC, call(lpt_exec_task as *const () as usize))]) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("subrender LPT: exec hook not placed, disabling LPT/boosts/splits: {e}");
                false
            }
        };
        if exec_ok && cmac_gpu::list::background_phase_requested() {
            cmac_gpu::list::enable_background_phase();
        }

        if exec_ok && (want_light_boost || want_rt_boost)
            && default_on(std::env::var("CMAC_SUBRENDER_WAVE_BOOST").ok().as_deref())
            && boost_priority() == Some(THREAD_PRIORITY_ABOVE_NORMAL)
        {
            let placed = verify_byte_checks(base, &WORKER_DONE_CHECKS)
                .and_then(|()| install_sites(base, &[(SITE_WORKER_DONE, call(lpt_worker_done as *const () as usize))]));
            match placed {
                Ok(()) => {
                    WAVE_BOOST_ARMED.store(true, Ordering::Release);
                    tracing::info!("subrender: restore +1 boosts after worker completion (CMAC_SUBRENDER_WAVE_BOOST)");
                }
                Err(e) => tracing::warn!("subrender: worker completion hook unavailable, retaining task boosts: {e}"),
            }
        }

        // 2. Wave-level LPT reordering + dynamic ready-aware worker pop. The
        //    credits hoisted tasks take are released by the exec wrapper, so
        //    without it no wave hook goes in.
        let mut lpt_wave_ok = false;
        if want_lpt && exec_ok {
            match install_sites(
                base,
                &[
                    (SITE_LOCK, call(lpt_lock_and_wake as *const () as usize)),
                    (SITE_WAKE, call(lpt_defer_wake as *const () as usize)),
                ],
            ) {
                Ok(()) => lpt_wave_ok = true,
                Err(e) => tracing::warn!("subrender LPT: wave hooks not placed, falling back to FIFO: {e}"),
            }
        } else if want_lpt {
            tracing::warn!("subrender LPT: exec hook missing, wave hooks not placed (FIFO)");
        }

        if lpt_wave_ok {
            match install_sites(base, &[(SITE_POP_LOCK, call(lpt_worker_lock_and_pick as *const () as usize))]) {
                Ok(()) => CREDIT_HOOKS_READY.store(true, Ordering::Release),
                Err(e) => tracing::warn!("subrender LPT: worker pop-lock hook not placed: {e}"),
            }
        }

        //    Waking a wave's workers after its sentinels: the wait hook
        //    makes the wakes the wave lock holds back, so without it none is
        //    held (`DEFER_WAKE_READY`).
        if lpt_wave_ok && subrender_defer_wake_enabled() {
            let placed = verify_byte_checks(base, &DEFER_WAKE_CHECKS)
                .and_then(|()| install_sites(base, &[(SITE_WAVE_WAIT, call(lpt_wave_wait as *const () as usize))]));
            match placed {
                Ok(()) => {
                    DEFER_WAKE_READY.store(true, Ordering::Release);
                    tracing::info!("subrender wake: a wave's workers wake after its sentinels (CMAC_SUBRENDER_DEFER_WAKE)");
                }
                Err(e) => tracing::warn!("subrender wake: not deferred, workers wake under the queue lock as before: {e}"),
            }
        } else if subrender_defer_wake_enabled() {
            tracing::warn!("subrender wake: wave hooks missing, workers wake as the title wakes them");
        }

        // 3. Phase splitting prerequisites: `run_phases` detour, `lpt_exec_task`
        //    hook, known title TLS index, and byte-verified `safe_free_phase`.
        // 2026-12-15: both splits and their shared free hook use the same
        // title TLS. If the mapped image and loader disagree, skip all three
        // before any of those sites change. FIFO and LPT do not need this slot.
        let tls_ok = match cmac_loader::title_tls_index() {
            Some(slot) => match verify_tls_load_check(base, &LIGHT_49_TARGET_CHECK, slot) {
                Ok(()) => {
                    TITLE_TLS_INDEX.store(slot as usize, Ordering::Release);
                    true
                }
                Err(e) => {
                    tracing::warn!("subrender splits: TLS verification failed, skipping both splits: {e}");
                    false
                }
            },
            None => false,
        };
        let splits_eligible = exec_ok && tls_ok && RUN_PHASES.load(Ordering::Acquire) != 0;
        let free_ok = if splits_eligible && (want_light_split || want_p11_split) {
            match verify_byte_checks(base, &FREE_PHASE_CHECKS) {
                Ok(()) => match cmac_loader::detour(
                    base + FREE_PHASE_RVA,
                    &FREE_PHASE_ENTRY,
                    &[],
                    safe_free_phase as *const () as usize,
                    &ORIG_FREE_PHASE,
                ) {
                    Ok(()) => true,
                    Err(e) => {
                        tracing::warn!("subrender splits: safe_free_phase detour failed, splits disabled: {e}");
                        false
                    }
                },
                Err(e) => {
                    tracing::warn!("subrender splits: free_phase signature check failed, splits disabled: {e}");
                    false
                }
            }
        } else {
            false
        };

        // 4. Lighting split (2-way -> 3-way -> 4-way). Each tier is verified
        //    and placed whole or not at all; a later tier failing leaves the
        //    earlier, complete tiers in use. The split stubs are entered by
        //    `jmp` (CET shadow-stack balanced, see the stubs' comment).
        if free_ok && want_light_split {
            let order = reflection_order();
            let mut sites = vec![
                (SITE_LIGHT_VP, call(cmac_light_vp as *const () as usize)),
                (SITE_LIGHT_3F, jump(cmac_light_at_3f as *const () as usize)),
                (SITE_MIRROR_WEIGHTS, call(light_mirror_weights as *const () as usize)),
                (SITE_LIGHT_47, call(light_at_47 as *const () as usize)),
                (SITE_LIGHT_49, jump(cmac_light_at_49 as *const () as usize)),
                (SITE_LIGHT_49B, call(light_at_49b as *const () as usize)),
                (SITE_LIGHT_4E, call(light_at_4e as *const () as usize)),
            ];
            // 2026-12-22. With the others, as in vodka: where the title's
            // bytes at this call differ, none is placed and the phase runs
            // unsplit, which has no such race.
            if order != ReflectionOrder::Off {
                sites.push((SITE_LIGHT_62EB, call(light_at_62eb as *const () as usize)));
            }
            let two_way = verify_byte_checks(base, &LIGHT_2WAY_TARGET_CHECKS).and_then(|()| install_sites(base, &sites));
            match two_way {
                Ok(()) => {
                    SPLIT_INSTALLED.store(true, Ordering::Release);
                    tracing::info!(
                        "lighting split: Part B's reflection lighting {} (CMAC_LIGHT_62EB={order:?})",
                        match order {
                            ReflectionOrder::Wait => "waits until Part A2 has set the shared reflection views",
                            ReflectionOrder::Count => "does not wait for Part A2; what comes too early is counted",
                            ReflectionOrder::Off => "is not hooked and does not wait for Part A2",
                        },
                    );
                    if order != ReflectionOrder::Off {
                        cmac_gpu::also_each_minute(light_minute);
                    }
                    // 2026-12-22 (ours). Only with the split placed: without
                    // it no thread is a part and nothing is out of order.
                    let blocks = block_order();
                    let armed = match blocks {
                        BlockOrder::Off => 0,
                        BlockOrder::Count => 1,
                        BlockOrder::Wait => 2,
                    };
                    // sc-barriers-05: read only when parts wait; every block
                    // unless `CMAC_AMD_LIGHT_BLOCK_ORDER_BLOCKS` is on an AMD card.
                    if armed == 2 {
                        BLOCK_ORDER.mask.store(cmac_gpu::amd_speed::registry::block_order_mask(), Ordering::Relaxed);
                    }
                    BLOCK_ORDER_ARMED.store(armed, Ordering::Release);
                    tracing::info!(
                        "lighting split: a shared block that a later part sets before an earlier part of the frame binds it {} \
                         (CMAC_LIGHT_BLOCK_ORDER={blocks:?})",
                        match blocks {
                            BlockOrder::Off => "is not looked for",
                            BlockOrder::Count => "is counted; no part waits for another to set a block",
                            BlockOrder::Wait =>
                                "is counted, and Part B and Part C wait up to 2 ms for the earlier parts to set a block they \
                                 bound in the frame before",
                        },
                    );
                    if blocks != BlockOrder::Off {
                        cmac_gpu::also_each_minute(block_order_minute);
                    }
                    let mut three_way_ok = false;
                    let mut four_way_ok = false;
                    if lighting_split_3way_enabled() {
                        let three_way = verify_byte_checks(base, &LIGHT_3WAY_TARGET_CHECKS).and_then(|()| {
                            install_sites(
                                base,
                                &[
                                    (SITE_LIGHT_48, call(light_at_48 as *const () as usize)),
                                    (SITE_LIGHT_63B4, jump(cmac_light_at_63b4 as *const () as usize)),
                                ],
                            )
                        });
                        match three_way {
                            Ok(()) => {
                                SPLIT_3WAY_INSTALLED.store(true, Ordering::Release);
                                three_way_ok = true;
                            }
                            Err(e) => tracing::warn!("lighting split: 3-way not placed ({e}); falling back to 2-way"),
                        }
                    }
                    if three_way_ok && lighting_split_4way_enabled() {
                        let four_way = verify_byte_checks(base, &LIGHT_4WAY_TARGET_CHECKS)
                            .and_then(|()| install_sites(base, &[(SITE_LIGHT_5120, jump(cmac_light_at_5120 as *const () as usize))]));
                        match four_way {
                            Ok(()) => {
                                SPLIT_4WAY_INSTALLED.store(true, Ordering::Release);
                                four_way_ok = true;
                            }
                            Err(e) => tracing::warn!("lighting split: 4-way not placed ({e}); falling back to 3-way"),
                        }
                    }
                    tracing::info!(
                        "lighting split: installed (3-way={three_way_ok} 4-way={four_way_ok} sync={:?}: A1=0x3e..0x15b511b, A2=0x15b5120..0x48, B=0x49..0x4b, C=0x15b63ab..0x53)",
                        lighting_3way_sync(),
                    );
                }
                Err(e) => tracing::warn!("lighting split: not placed, falling back to unsplit: {e}"),
            }
        }

        // 5. Phase 11 split (verified and placed whole or not at all).
        if free_ok && want_p11_split {
            let p11 = verify_byte_checks(base, &P11_TARGET_CHECKS).and_then(|()| {
                install_sites(
                    base,
                    &[
                        (SITE_P11_58, jump(cmac_p11_at_58 as *const () as usize)),
                        (SITE_P11_6D, jump(cmac_p11_at_6d as *const () as usize)),
                    ],
                )
            });
            match p11 {
                Ok(()) => {
                    P11_SPLIT_INSTALLED.store(true, Ordering::Release);
                    tracing::info!("phase=11 split: installed (Part A=0x58..0x6c, Part B=0x6d..0x6f)");
                }
                Err(e) => tracing::warn!("phase=11 split: not placed, falling back to unsplit: {e}"),
            }
        }

        // 6. The recording task's `Sleep(0)`. The exec wrapper marks the
        //    task's scope, so without it nothing is armed.
        if want_skip_yield && exec_ok {
            match verify_byte_checks(base, &TASK_YIELD_CHECKS) {
                Ok(()) => {
                    cmac_hle::modules::waits::skip_task_yield_at(TASK_YIELD_RETURN);
                    SKIP_YIELD_ARMED.store(true, Ordering::Release);
                    tracing::info!(
                        "subrender yield skip: Sleep(0) at title+{TASK_YIELD_RETURN:#x} returns at once inside recording tasks (CMAC_SUBRENDER_SKIP_YIELD)"
                    );
                }
                Err(e) => tracing::warn!("subrender yield skip: not armed, the title's Sleep(0) stays: {e}"),
            }
        } else if want_skip_yield {
            tracing::warn!("subrender yield skip: exec hook missing, the title's Sleep(0) stays");
        }

        tracing::info!(
            "subrender LPT: mode={mode:?} wave_lpt={lpt_wave_ok} dyn_pop={} workers={threads} lighting_boost={want_light_boost} rt_p78_boost={want_rt_boost} skip_yield={} defer_wake={}",
            CREDIT_HOOKS_READY.load(Ordering::Relaxed) && lpt_dynamic_pop_enabled(),
            SKIP_YIELD_ARMED.load(Ordering::Relaxed),
            DEFER_WAKE_READY.load(Ordering::Relaxed),
        );
    }
}

/// How a verified 5-byte `E8 rel32` call site is hooked.
#[derive(Clone, Copy, Debug)]
enum SiteHook {
    /// Still a call, now to this function, which stands in for the callee
    /// at this site (same signature) and returns with `ret`.
    Call(usize),
    /// A `jmp` to this stub in place of the call: no return address is
    /// pushed (nor a shadow-stack entry). The stub makes the original call
    /// itself and jumps back to the site + 5, or jumps elsewhere in the
    /// title as a split part's redirect.
    Jump(usize),
}

/// Writes one hook over a verified call site.
///
/// # Safety
/// As [`install_sites`].
unsafe fn place_site(base: usize, site: &CallSitePatch, hook: SiteHook) -> Result<(), cmac_loader::DetourError> {
    let at = base + site.rva;
    match hook {
        // SAFETY: as this function's contract.
        SiteHook::Call(f) => unsafe { cmac_loader::call_site(at, &site.expected, f) },
        // `replace` writes `jmp rel32` (through a relay of its own when the
        // stub is out of reach) over exactly these five bytes after
        // comparing them: one whole instruction that no branch enters but at
        // its first byte, never run again, which is all it needs. The
        // jumped-to stub replays the call.
        // SAFETY: as this function's contract.
        SiteHook::Jump(f) => unsafe { cmac_loader::replace(at, &site.expected, f) },
    }
}

/// Puts the original call back over a site placed by [`place_site`].
///
/// # Safety
/// As [`install_sites`]; the site holds what `place_site` wrote.
unsafe fn restore_site(base: usize, site: &CallSitePatch) -> Result<(), cmac_loader::DetourError> {
    let at = base + site.rva;
    // SAFETY: the five bytes `place_site` wrote, in mapped code.
    let now: [u8; 5] = unsafe { std::ptr::read_unaligned(at as *const [u8; 5]) };
    // SAFETY: as this function's contract.
    unsafe { cmac_loader::patch(at, &now, &site.expected) }
}

/// Places every hook of one feature tier, or none: all its call sites are
/// verified before the first write, and if one cannot be placed (no relay
/// room in reach, protection) those already placed are restored to the
/// title's call. A restore that itself fails is logged: those hooks then
/// stay and pass straight through, as no split role or tier flag of a tier
/// that was not installed is ever set.
///
/// # Safety
/// `base` is the mapped retail image the sites are for, and no title thread
/// runs yet (hooks go in before the title runs).
unsafe fn install_sites(base: usize, sites: &[(CallSitePatch, SiteHook)]) -> Result<(), String> {
    let checks: Vec<CallSitePatch> = sites.iter().map(|&(site, _)| site).collect();
    // SAFETY: as this function's contract.
    unsafe { verify_call_sites(base, &checks)? };
    for (n, (site, hook)) in sites.iter().enumerate() {
        // SAFETY: verified above; as this function's contract.
        if let Err(e) = unsafe { place_site(base, site, *hook) } {
            for (placed, _) in sites[..n].iter().rev() {
                // SAFETY: placed above by `place_site`.
                if let Err(undo) = unsafe { restore_site(base, placed) } {
                    tracing::error!(
                        "subrender: {} at title+{:#x} could not be restored ({undo}); it stays as a pass-through hook",
                        placed.name,
                        placed.rva,
                    );
                }
            }
            return Err(format!("{} at title+{:#x}: {e}", site.name, site.rva));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-20. The tests below to `split_defaults_...` are vodka 0.8.1's
    // (skuza-oss/vodka, GPL-3.0-or-later, 86feda4 and 7fc1ea0), adapted.
    #[test]
    fn split_defaults_have_independent_kill_switches() {
        assert!(default_on(None));
        for v in ["1", " TrUe ", "on", "\tYES\n", "", "unknown"] {
            assert!(default_on(Some(v)));
        }
        for v in ["0", " off ", "FaLsE", "\tNO\n"] {
            assert!(!default_on(Some(v)));
        }
        assert!(wanted());
    }

    #[test]
    fn bounded_selection_matches_stable_sort_across_all_wave_sizes() {
        for count in 0..=128usize {
            let tasks: Vec<(usize, u32, u8)> = (0..count)
                .map(|j| (j + 1, [0, 1199, 1200, 1600, 0, 7000, 1200][(j * 3 + count) % 7], j as u8))
                .collect();
            for (mode, threshold) in [(LptMode::Dynamic, 1200), (LptMode::All, 1200), (LptMode::TopN(6), 1)] {
                for limit in 0..=6 {
                    let mut sorted: Vec<_> = tasks.iter().copied().filter(|t| t.1 >= threshold).collect();
                    sorted.sort_by_key(|t| std::cmp::Reverse(t.1));
                    sorted.truncate(limit);
                    let mut expected: Vec<_> = sorted.iter().map(|t| t.0).collect();
                    expected.extend(tasks.iter().filter(|t| !sorted.contains(t)).map(|t| t.0));
                    let mut out = [0; 128];
                    assert_eq!(lpt_schedule_wave(&tasks, mode, limit, &mut out[..count]), sorted.len());
                    assert_eq!(out[..count], expected);
                }
            }
        }
    }

    #[test]
    fn fast_pop_requires_a_stable_weight_revision_and_same_queue_tail() {
        let revision = 3 * EMA_WRITE_DONE;
        let stamp = segment_stamp(revision, 127).unwrap();
        assert_eq!(segment_stamp(revision + 1, 127), None);
        assert_eq!(segment_stamp(revision + EMA_WRITE_DONE + 1, 127), None);
        let cached = stamp << 30 | 120 << 23 | 127 << 16 | 2500;
        assert_eq!(segment_prefix_bound(cached, stamp, 123), Some(2500));
        for next in [segment_stamp(revision, 0), segment_stamp(revision + EMA_WRITE_DONE, 127)] {
            assert_eq!(segment_prefix_bound(cached, next.unwrap(), 123), None);
        }
        let wrap = (1 << 27) * EMA_WRITE_DONE;
        assert_eq!(segment_stamp(wrap - EMA_WRITE_DONE, 127), Some((1 << 34) - 1));
        assert_eq!(segment_stamp(wrap, 127), Some(127));
    }

    #[test]
    fn mirror_weights_are_copied_once_for_the_current_split() {
        for role in [1, 4] {
            let mut src = std::array::from_fn::<u8, MIRROR_BYTES, _>(|i| i as u8);
            let original = src;
            let mut pending = MirrorWeights::capture(role, 23, 9, &src);
            src.fill(0);
            let weights = MirrorWeights::take_for(&mut pending, 23).unwrap();
            assert_eq!(weights.id, 9);
            assert_eq!(weights.bytes, original);
            assert!(MirrorWeights::take_for(&mut pending, 23).is_none());
            // B skipped the mirror block last frame. Never reuse the old taps.
            let mut skipped = Some(weights);
            assert!(MirrorWeights::take_for(&mut skipped, 24).is_none());
        }
        let data = [0; MIRROR_BYTES];
        for role in [0, 2, 3] {
            assert!(MirrorWeights::capture(role, 23, 9, &data).is_none());
        }
        assert!(MirrorWeights::capture(1, 23, 0, &data).is_none());
        assert!(MirrorWeights::capture(1, 23, u32::MAX, &data).is_none());
        assert!(MirrorWeights::capture(1, 23, 9, &data[..47]).is_none());
    }

    // 2026-12-22. vodka's (v0.9.0, 7fc1ea0): the weights of a set whose Part B
    // is still to come, over a frame that could not be split.
    #[test]
    fn mirror_weights_survive_an_unsplit_frame_while_b_is_pending() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let in_flight = AtomicU32::new(0);
        let two = LIGHT_PART_A | LIGHT_PART_B;
        let three = two | LIGHT_PART_C;
        for (role, mask) in [(1, two), (1, three), (4, three | LIGHT_PART_A2)] {
            assert!(claim_split_set(&in_flight, mask));
            let epoch = light_sync_reset(false);
            TLS_LIGHT_EPOCH.set(epoch);
            TLS_LIGHT_ROLE.set(role);
            record_mirror_weights(role, 9, &[role; MIRROR_BYTES]);
            light_signal_past_46();
            assert!(take_mirror_weights().is_none(), "only B may consume the weights");
            release_split_part(&in_flight, mask & !LIGHT_PART_B);

            // Delay B until the next frame has tried to split and uploaded
            // different weights on the unsplit path (role 0).
            assert!(!claim_split_set(&in_flight, mask));
            TLS_LIGHT_ROLE.set(0);
            record_mirror_weights(0, 10, &[0xFF; MIRROR_BYTES]);
            let b = std::thread::spawn(move || {
                TLS_LIGHT_ROLE.set(2);
                TLS_LIGHT_EPOCH.set(epoch);
                let first = take_mirror_weights().unwrap();
                assert!(take_mirror_weights().is_none());
                first
            });
            let weights = b.join().unwrap();
            assert_eq!(weights.id, 9);
            assert_eq!(weights.bytes, [role; MIRROR_BYTES]);
            release_split_part(&in_flight, LIGHT_PART_B);
        }
    }

    #[test]
    fn mirror_checks_cover_the_upload_block_and_resolve_their_targets() {
        let before = LIGHT_2WAY_TARGET_CHECKS.iter().find(|c| c.rva == 0x025E_851B).unwrap();
        let after = LIGHT_2WAY_TARGET_CHECKS.iter().find(|c| c.rva == 0x025E_8533).unwrap();
        assert_eq!(before.rva + before.expected.len(), SITE_MIRROR_WEIGHTS.rva);
        assert_eq!(SITE_MIRROR_WEIGHTS.rva + 5, after.rva);
        assert_eq!(after.expected[8], 0xE8);
        let rel = i32::from_le_bytes(after.expected[9..13].try_into().unwrap());
        assert_eq!((after.rva + 13).wrapping_add_signed(rel as isize), MIRROR_NOTIFY.rva);
        let rel = i32::from_le_bytes(SITE_MIRROR_WEIGHTS.expected[1..5].try_into().unwrap());
        assert_eq!((SITE_MIRROR_WEIGHTS.rva + 5).wrapping_add_signed(rel as isize), MIRROR_UPLOAD.rva);
        // Together with the call itself, the checks cover the whole block.
        assert_eq!(after.rva + after.expected.len(), 0x025E_854A);

        // 2026-12-22. From vodka's test (v0.9.0, 7fc1ea0): one changed byte in any
        // of the four is enough to refuse the hook.
        for helper in [&MIRROR_UPLOAD, &MIRROR_NOTIFY, before, after] {
            let check = LIGHT_2WAY_TARGET_CHECKS.iter().find(|c| c.rva == helper.rva).unwrap();
            let local = ByteCheck { rva: 0, ..*check };
            let mut image = helper.expected.to_vec();
            let verify = |bytes: &[u8]| {
                assert_eq!(bytes.len(), local.expected.len());
                // SAFETY: the fixture maps the entire range at offset zero.
                unsafe { verify_byte_checks(bytes.as_ptr() as usize, &[local]) }
            };
            verify(&image).unwrap();
            for i in 0..image.len() {
                image[i] ^= 1;
                assert!(verify(&image).unwrap_err().contains(helper.name));
                image[i] ^= 1;
            }
        }
    }

    #[test]
    fn mirror_weights_reupload_and_notify_the_consuming_context() {
        extern "system" fn upload(ctx: usize, id: u32, src: *const u8, size: usize) -> usize {
            // SAFETY: the fixture reserves the first 64 bytes for the call trace.
            unsafe {
                (ctx as *mut u32).write(id);
                if size == MIRROR_BYTES {
                    std::ptr::copy_nonoverlapping(src, (ctx + 16) as *mut u8, size);
                }
            }
            ctx + 16
        }
        extern "system" fn notify(ctx: usize, id: u32, data: usize) {
            // SAFETY: as in upload, the trace is in the fixture's first 64 bytes.
            unsafe {
                ((ctx + 4) as *mut u32).write(id);
                ((ctx + 8) as *mut usize).write(data);
            }
        }
        let mut context = vec![u64::MAX; 0x7100 / 8];
        let ctx = context.as_mut_ptr() as usize;
        let weights = MirrorWeights::capture(4, 23, 9, &[0xAB; MIRROR_BYTES]).unwrap();
        // SAFETY: context covers the slot flags and is live throughout both calls.
        unsafe { weights.bind(ctx, upload, notify) };
        assert_eq!(context[0], 9 | (9 << 32));
        assert_eq!(context[1], (ctx + 16) as u64);
        assert_eq!(&context[2..8], &[0xABAB_ABAB_ABAB_ABAB; 6]);
        assert_eq!(context[0x70C0 / 8], 0xFFFF_0000_FFFF_FFFF);
    }

    #[test]
    fn p11_scene_tracking_uses_view_range_and_valid_texture_ids_only() {
        extern "system" fn record(ctx: usize, write: u8, tex: usize, range: *const u8, code: u16) {
            // SAFETY: the test context starts with four aligned scratch words.
            unsafe {
                let saved = ctx as *mut [usize; 4];
                *saved = [tex, write as usize, code as usize, range.cast::<u64>().read_unaligned() as usize];
            }
        }
        let mut context = vec![0usize; 0x12200 / 8];
        let ctx = context.as_mut_ptr() as usize;
        let mut texture = [0u16; 10];
        let tex = texture.as_mut_ptr() as usize;
        let mut view = [0usize, 0, 0x0605_0403_0201_FFFF];
        let vp = view.as_mut_ptr() as usize;
        // SAFETY: the fixtures cover every field in the verified request.
        unsafe {
            p11_track_scene_uav(ctx, 0, 7, record);
            p11_track_scene_uav(ctx, vp, 7, record);
            *((vp + 8) as *mut usize) = tex;
            for id in [0, 8, u16::MAX] {
                *((tex + 0x12) as *mut u16) = id;
                p11_track_scene_uav(ctx, vp, 7, record);
            }
            assert!(context.iter().all(|&word| word == 0));
            *((tex + 0x12) as *mut u16) = 7;
            p11_track_scene_uav(ctx, vp, 7, record);
            assert_eq!(context[..4], [tex, 1, 0x105, 0x0605_0403_0201]);
            assert_eq!(*((ctx + 0x121A4) as *const u8), 1);
        }
    }

    #[test]
    fn lpt_mode_and_hoist_dep_parsing_defaults_and_opt_out() {
        assert_eq!(parse_lpt_mode(None), LptMode::Dynamic);
        assert_eq!(parse_lpt_mode(Some("dynamic")), LptMode::Dynamic);
        assert_eq!(parse_lpt_mode(Some("dyn")), LptMode::Dynamic);
        assert_eq!(parse_lpt_mode(Some("auto")), LptMode::Dynamic);
        assert_eq!(parse_lpt_mode(Some("0")), LptMode::Off);
        assert_eq!(parse_lpt_mode(Some("off")), LptMode::Off);
        assert_eq!(parse_lpt_mode(Some("false")), LptMode::Off);
        assert_eq!(parse_lpt_mode(Some("all")), LptMode::All);
        assert_eq!(parse_lpt_mode(Some("top4")), LptMode::TopN(4));
        assert_eq!(parse_lpt_mode(Some("top6")), LptMode::TopN(6));
        assert_eq!(parse_lpt_mode(Some("10")), LptMode::TopN(10));
        assert_eq!(parse_lpt_mode(Some("99")), LptMode::TopN(32));
        assert_eq!(parse_lpt_mode(Some("garbage")), LptMode::Dynamic);

        assert_eq!(parse_hoist_dep_mode(None), (true, 6, "cap6"));
        assert_eq!(parse_hoist_dep_mode(Some("cap6")), (true, 6, "cap6"));
        assert_eq!(parse_hoist_dep_mode(Some("cap5")), (true, 5, "cap5"));
        assert_eq!(parse_hoist_dep_mode(Some("cap7")), (true, 7, "cap7"));
        assert_eq!(parse_hoist_dep_mode(Some("ready")), (true, 128, "ready"));
        assert_eq!(parse_hoist_dep_mode(Some("off")), (false, 128, "off"));
        assert_eq!(parse_hoist_dep_mode(Some("0")), (false, 128, "off"));
    }

    #[test]
    fn dynamic_lpt_orders_heavy_descending_breaks_ties_fifo_and_never_hoists_unready() {
        // (task_ptr, weight_us, fifo_idx)
        // task 100: tiny (400 us), task 101: unready dep (0 us),
        // task 102: 5000 us, task 103: 9000 us, task 104: 5000 us (tie with 102),
        // task 105: 7500 us, task 106: 1200 us (exact threshold), task 107: 1199 us (below threshold).
        let tasks = [
            (100, 400, 0),
            (101, 0, 1),
            (102, 5_000, 2),
            (103, 9_000, 3),
            (104, 5_000, 4),
            (105, 7_500, 5),
            (106, 1_200, 6),
            (107, 1_199, 7),
        ];
        let mut out = [0usize; 8];

        // Dynamic with limit=4 (e.g. 6 workers -> hoist_room=4, keeping 2 FIFO workers):
        // Hoists 103 (9000), 105 (7500), 102 (5000, fifo 2), 104 (5000, fifo 4).
        // Remainder preserves exact FIFO order: 100, 101 (unready), 106, 107.
        let hoisted = lpt_schedule_wave(&tasks, LptMode::Dynamic, 4, &mut out);
        assert_eq!(hoisted, 4);
        assert_eq!(out, [103, 105, 102, 104, 100, 101, 106, 107]);

        // Dynamic with cap6 (limit=6, e.g. 8 workers): only 5 tasks meet >= 1200 us.
        let hoisted = lpt_schedule_wave(&tasks, LptMode::Dynamic, 6, &mut out);
        assert_eq!(hoisted, 5);
        assert_eq!(out, [103, 105, 102, 104, 106, 100, 101, 107]);

        // TopN(2): hoists top 2 strictly by weight with FIFO tie-breaking.
        let hoisted = lpt_schedule_wave(&tasks, LptMode::TopN(2), 2, &mut out);
        assert_eq!(hoisted, 2);
        assert_eq!(out, [103, 105, 100, 101, 102, 104, 106, 107]);

        // Off: strict FIFO identity.
        let hoisted = lpt_schedule_wave(&tasks, LptMode::Off, 6, &mut out);
        assert_eq!(hoisted, 0);
        assert_eq!(out, [100, 101, 102, 103, 104, 105, 106, 107]);
    }

    #[test]
    fn ema_timing_update_and_cold_start_weight_fallback() {
        // Cold start seeds directly with clamped sample.
        assert_eq!(ema_blend(0, 6_400), 6_400);
        assert_eq!(ema_blend(0, 120_000), LPT_EMA_CLAMP_US);

        // Steady-state 7/8 smoothing converges monotonically without overshoot.
        let mut ema = ema_blend(0, 8_000);
        assert_eq!(ema, 8_000);
        ema = ema_blend(ema, 4_000);
        assert_eq!(ema, 7_500); // (8000*7 + 4000) / 8
        for _ in 0..40 {
            ema = ema_blend(ema, 4_000);
        }
        assert!((4_000..=4_050).contains(&ema));

        // Extreme spike is clamped to 50 ms before blending.
        assert_eq!(ema_blend(8_000, u32::MAX), ((8_000u64 * 7 + 50_000) >> 3) as u32);

        // Cold-start fallback weights (ema == 0).
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, false, false, false, 1, 0x015b_4aa0), 23_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightA, false, false, false, 1, 0x015b_4aa0), 23_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightA, true, false, false, 1, 0x015b_4aa0), 11_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightA, true, true, false, 1, 0x015b_4aa0), 5_000);
        // A duplicate instance of the lighting function is weighed unsplit.
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, true, true, false, 1, 0x015b_4aa0), 23_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightA2, true, true, false, 1, 0), 6_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightB, false, false, false, 1, 0), 22_500);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightB, true, true, false, 1, 0), 7_500);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::LightC, true, true, false, 1, 0), 5_500);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, false, false, false, 11, 0x0125_8ad0), 10_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::P11A, false, false, true, 11, 0x0125_8ad0), 4_800);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::P11A, false, false, false, 11, 0x0125_8ad0), 10_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, false, false, true, 11, 0x0125_8ad0), 10_000);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::P11B, false, false, true, 11, 0), 5_200);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, false, false, false, 78, 0x0093_cd10), 7_900);
        assert_eq!(lpt_resolve_weight(0, PhaseSeedKind::Normal, false, false, false, 99, 0xDEAD_BEEF), 0);

        // Live non-zero EMA overrides cold-start seed weights.
        assert_eq!(lpt_resolve_weight(3_456, PhaseSeedKind::LightB, true, true, false, 1, 0), 3_456);
        assert_eq!(lpt_resolve_weight(9_876, PhaseSeedKind::Normal, false, false, false, 78, 0x0093_cd10), 9_876);
    }

    #[test]
    fn byte_signature_verification_fails_closed_on_mismatched_bytes_and_non_retail_builds() {
        assert!(is_retail_1_0_2_1(RETAIL_1_0_2_1_BLAKE3, RETAIL_RUN_PHASES_RVA));
        assert!(is_retail_1_0_2_1(&RETAIL_1_0_2_1_BLAKE3.to_ascii_uppercase(), RETAIL_RUN_PHASES_RVA));
        assert!(!is_retail_1_0_2_1("0000000000000000000000000000000000000000000000000000000000000000", RETAIL_RUN_PHASES_RVA));
        assert!(!is_retail_1_0_2_1(RETAIL_1_0_2_1_BLAKE3, RETAIL_RUN_PHASES_RVA + 0x10));

        // Synthetic image buffer exercising `verify_call_sites` and `verify_byte_checks`.
        let mut image = vec![0x90u8; 0x100];
        let site_a = CallSitePatch { name: "site_a", rva: 0x10, expected: [0xE8, 0x11, 0x22, 0x33, 0x44] };
        let site_b = CallSitePatch { name: "site_b", rva: 0x30, expected: [0xE8, 0xAA, 0xBB, 0xCC, 0xDD] };
        image[0x10..0x15].copy_from_slice(&site_a.expected);
        image[0x30..0x35].copy_from_slice(&site_b.expected);
        image[0x50..0x57].copy_from_slice(&FREE_PHASE_ENTRY);
        let check = ByteCheck { name: "free_entry", rva: 0x50, expected: &FREE_PHASE_ENTRY };
        let base = image.as_ptr() as usize;

        // SAFETY: `image` covers offsets 0..0x100.
        unsafe {
            assert!(verify_call_sites(base, &[site_a, site_b]).is_ok());
            assert!(verify_byte_checks(base, &[check]).is_ok());
        }

        // Flip a single byte in the second call site: group check must fail closed cleanly.
        image[0x34] ^= 0x01;
        let err = unsafe { verify_call_sites(base, &[site_a, site_b]) }.unwrap_err();
        assert!(err.contains("site_b"), "unexpected error: {err}");
        assert!(err.contains("0x30"), "unexpected error: {err}");

        // Flip a single byte in the prologue check: must fail closed cleanly.
        image[0x53] ^= 0xFF;
        let err = unsafe { verify_byte_checks(base, &[check]) }.unwrap_err();
        assert!(err.contains("free_entry"), "unexpected error: {err}");
        assert!(err.contains("0x50"), "unexpected error: {err}");
    }

    #[test]
    fn retail_call_site_displacements_resolve_to_expected_targets() {
        let target_of = |site: CallSitePatch| -> usize {
            assert_eq!(site.expected[0], 0xE8, "{} must be E8 call rel32", site.name);
            let rel = i32::from_le_bytes(site.expected[1..5].try_into().unwrap());
            (site.rva + 5).wrapping_add_signed(rel as isize)
        };
        assert_eq!(target_of(SITE_WAKE), 0x0000_5930);
        assert_eq!(target_of(SITE_LOCK), 0x04E9_B640);
        assert_eq!(target_of(SITE_POP_LOCK), 0x04E9_B640);
        assert_eq!(target_of(SITE_EXEC), 0x043C_4370);
        assert_eq!(target_of(SITE_LIGHT_VP), 0x0500_3EE0);
        assert_eq!(target_of(SITE_LIGHT_3F), 0x0036_9A50);
        assert_eq!(target_of(SITE_LIGHT_5120), 0x050C_CB70);
        assert_eq!(target_of(SITE_LIGHT_47), 0x0036_9A50);
        assert_eq!(target_of(SITE_LIGHT_48), 0x0036_9A50);
        assert_eq!(target_of(SITE_LIGHT_49), 0x0036_9A50);
        assert_eq!(target_of(SITE_LIGHT_49B), 0x0329_8510);
        assert_eq!(target_of(SITE_LIGHT_62EB), REFLECTION_LIGHTING_RVA);
        assert_eq!(target_of(SITE_LIGHT_63B4), 0x052D_22E0);
        assert_eq!(target_of(SITE_LIGHT_4E), 0x0036_9A50);
        assert_eq!(target_of(SITE_P11_58), 0x0036_9A50);
        assert_eq!(target_of(SITE_P11_6D), 0x0036_9A50);
    }

    struct Credits {
        active: AtomicU32,
        initial: AtomicU32,
        workers: AtomicU32,
        pops: u32,
    }

    impl Credits {
        fn new() -> Self {
            Self { active: AtomicU32::new(0), initial: AtomicU32::new(0), workers: AtomicU32::new(8), pops: 0 }
        }

        fn start_wave(&mut self, mode: LptMode, cap_hoist: usize, workers: u32, tracking: bool) -> usize {
            let (room, _) = begin_wave_credits(&self.active, &self.initial, &self.workers, self.pops, workers, tracking);
            self.pops = 0;
            let hoisted = initial_hoist_limit(mode, cap_hoist, room);
            grant_initial_credits(&self.active, &self.initial, hoisted as u32, tracking);
            hoisted
        }

        fn pop(&mut self, count: usize) -> PopCredit {
            let credit = pop_credit(
                self.pops,
                self.initial.load(Ordering::Relaxed),
                self.workers.load(Ordering::Relaxed),
                self.active.load(Ordering::Acquire),
                count,
            );
            self.pops += 1;
            if credit == PopCredit::MayHoist {
                self.active.fetch_add(1, Ordering::AcqRel);
            }
            credit
        }

        fn finish_hoisted(&self) {
            release_credit(&self.active);
        }

        fn active(&self) -> u32 {
            self.active.load(Ordering::Acquire)
        }
    }

    #[test]
    fn fifo_workers_cannot_hoist_while_initial_hoists_fill_room() {
        // 8 workers: cap6 leaves 2 FIFO workers.
        let mut c = Credits::new();
        assert_eq!(c.start_wave(LptMode::Dynamic, 6, 8, true), 6);
        for _ in 0..6 {
            assert_eq!(c.pop(40), PopCredit::InheritInitial);
        }
        assert_eq!(c.pop(34), PopCredit::Fifo);
        assert_eq!(c.pop(33), PopCredit::Fifo);
        assert_eq!(c.active(), 6);
        assert_eq!(hoist_room(8, c.active()), 0);
        assert_eq!(c.pop(32), PopCredit::Fifo);
        assert_eq!(c.active(), 6);

        // 6 workers (6C/12T default): cap6 clamps to room=4, leaving 2 FIFO workers.
        let mut c6 = Credits::new();
        assert_eq!(c6.start_wave(LptMode::Dynamic, 6, 6, true), 4);
        for _ in 0..4 {
            assert_eq!(c6.pop(40), PopCredit::InheritInitial);
        }
        assert_eq!(c6.pop(36), PopCredit::Fifo);
        assert_eq!(c6.pop(35), PopCredit::Fifo);
        assert_eq!(c6.active(), 4);
        assert_eq!(hoist_room(6, c6.active()), 0);
    }

    #[test]
    fn finished_initial_hoist_frees_one_dynamic_hoist_and_unpopped_credits_carry() {
        let mut c = Credits::new();
        c.start_wave(LptMode::Dynamic, 6, 8, true);
        for _ in 0..8 {
            c.pop(40);
        }
        c.finish_hoisted();
        assert_eq!(c.active(), 5);
        assert_eq!(hoist_room(8, c.active()), 1);
        assert_eq!(c.pop(30), PopCredit::MayHoist);
        assert_eq!(c.active(), 6);
        assert_eq!(c.pop(29), PopCredit::Fifo);
        assert_eq!(c.active(), 6);

        // Unpopped initial hoists keep their credits across wave boundaries.
        let mut u = Credits::new();
        u.start_wave(LptMode::Dynamic, 6, 8, true);
        for _ in 0..4 {
            assert_eq!(u.pop(40), PopCredit::InheritInitial);
        }
        u.finish_hoisted();
        u.finish_hoisted();
        assert_eq!(u.active(), 4);
        assert_eq!(u.start_wave(LptMode::Dynamic, 6, 8, true), 2);
        assert_eq!(u.active(), 6);
        assert_eq!(u.initial.load(Ordering::Relaxed), 4);
        for _ in 0..4 {
            assert_eq!(u.pop(40), PopCredit::InheritInitial);
        }
        for _ in 4..10 {
            assert_eq!(u.pop(30), PopCredit::Fifo);
        }
        assert_eq!(u.active(), 6);
    }

    #[test]
    fn every_mode_and_worker_count_keeps_two_fifo_workers_for_cycle_safety() {
        let modes = [LptMode::TopN(4), LptMode::TopN(6), LptMode::TopN(32), LptMode::Dynamic, LptMode::All];
        for workers in 5..=8u32 {
            for mode in modes {
                for cap_hoist in [5, 6, 7, 128] {
                    for tracking in [true, false] {
                        let mut c = Credits::new();
                        c.active.store(3, Ordering::Release);
                        let hoisted = c.start_wave(mode, cap_hoist, workers, tracking) as u32;
                        if tracking {
                            assert!(3 + hoisted <= workers - 2, "{mode:?} cap={cap_hoist} workers={workers}");
                        } else {
                            assert_eq!(hoisted, 0, "{mode:?} cap={cap_hoist} workers={workers}");
                        }
                        for _ in 0..3 * workers {
                            c.pop(60);
                            assert!(c.active() <= workers - 2, "{mode:?} cap={cap_hoist} workers={workers}");
                        }
                    }
                }
            }
        }
        assert_eq!(wave_workers(3, 8), 3);
        assert_eq!(wave_workers(12, 6), 6);
        assert_eq!(initial_hoist_limit(LptMode::Off, 128, 6), 0);
        assert_eq!(initial_hoist_limit(LptMode::All, 128, 6), 6);

        // Release and wave boundary never underflow.
        let d = Credits::new();
        d.finish_hoisted();
        assert_eq!(d.active(), 0);
        d.active.store(1, Ordering::Release);
        d.finish_hoisted();
        d.finish_hoisted();
        assert_eq!(d.active(), 0);
    }

    #[test]
    fn segment_bound_stops_at_wrapped_sentinel_and_producer_ordering_swaps_a2_first() {
        let bound = 42 << 30 | 126 << 23 | 3 << 16 | 2900;
        for head in [126, 127, 0, 1, 2] {
            assert_eq!(segment_prefix_bound(bound, 42, head), Some(2900));
        }
        for head in [125, 3, 4] {
            assert_eq!(segment_prefix_bound(bound, 42, head), None);
        }
        assert_eq!(segment_prefix_bound(bound, 43, 1), None);

        let mut tasks = [13, 22, 17, 12, 93];
        order_lighting_producer(&mut tasks, 12, 22);
        assert_eq!(tasks, [13, 12, 17, 22, 93]);
        order_lighting_producer(&mut tasks, 12, 27);
        assert_eq!(tasks, [13, 12, 17, 22, 93]);
    }

    #[test]
    fn lighting_49_target_accepts_original_and_tls_relocated_load_and_fails_closed_otherwise() {
        // The old 8-byte check began with the same strict 6-byte `mov eax, [rip + ..]`.
        assert_eq!(LIGHT_49_TARGET_CHECK.prefix, &[0x8B, 0x05, 0xEA, 0x2E, 0x85, 0x05]);
        let check = TlsLoadCheck { name: "light_49", rva: 0x10, prefix: LIGHT_49_TARGET_CHECK.prefix };
        let original = TLS_RCX_LOAD;
        let mut image = vec![0xCCu8; 0x80];
        image[0x10..0x16].copy_from_slice(check.prefix);
        image[0x16..0x1F].copy_from_slice(&original);
        // Valid `cmac_loader::tls::thunks` entry for `rcx` (index = 2 -> disp = 16) at offset 0x40.
        let mut rcx_thunk = [0u8; TLS_RCX_THUNK_LEN];
        rcx_thunk[..TLS_LOAD_LEN].copy_from_slice(&TLS_RCX_LOAD);
        rcx_thunk[TLS_LOAD_LEN..TLS_LOAD_LEN + 3].copy_from_slice(&TLS_RCX_THUNK_LEA);
        rcx_thunk[12..16].copy_from_slice(&16u32.to_le_bytes());
        rcx_thunk[16] = 0xC3;
        image[0x40..0x40 + TLS_RCX_THUNK_LEN].copy_from_slice(&rcx_thunk);
        // 2026-12-15: avoid mutating the process-wide TLS slot in tests.
        // SAFETY: each synthetic image covers the prefix and the full load.
        let verify = |image: &[u8], slot| unsafe {
            verify_tls_load_check(image.as_ptr() as usize, &check, slot)
        };
        assert!(verify(&image, 0).is_ok());
        assert!(verify(&image, 2).is_err());

        // Relocated exactly as `cmac_loader::tls::patch` rewrites it: `call thunks[rcx]; nop4`.
        let rel = ((0x40isize - (0x16isize + 5)) as i32).to_le_bytes();
        image[0x16] = 0xE8;
        image[0x17..0x1B].copy_from_slice(&rel);
        image[0x1B..0x1F].copy_from_slice(&TLS_LOAD_RELOCATED_TAIL);
        assert!(verify(&image, 2).is_ok());
        // Correctly formed thunks for other modules must also fail.
        for wrong in [0, 1, 3, 0x2000_0002, u32::MAX] {
            assert!(verify(&image, wrong).is_err(), "unexpected slot {wrong}");
        }
        image[0x4C..0x50].copy_from_slice(&0x8000_0000u32.to_le_bytes());
        assert!(verify(&image, 0x1000_0000).is_err());
        image[0x4C..0x50].copy_from_slice(&16u32.to_le_bytes());

        // Zero displacement must fail closed even with a valid tail.
        image[0x17..0x1B].copy_from_slice(&0i32.to_le_bytes());
        assert!(verify(&image, 2).is_err());

        // Relocated call targeting a wrong-register or zero-disp thunk must fail closed.
        image[0x17..0x1B].copy_from_slice(&rel);
        image[0x40 + 3] = 0x04; // `mov rax, gs:[0x58]` instead of `rcx`
        assert!(verify(&image, 2).is_err());
        image[0x40 + 3] = 0x0C;
        image[0x40 + 12..0x40 + 16].copy_from_slice(&0u32.to_le_bytes());
        assert!(verify(&image, 2).is_err());
        image[0x40 + 12..0x40 + 16].copy_from_slice(&16u32.to_le_bytes());
        assert!(verify(&image, 2).is_ok());

        // Corrupted relocation tail.
        image[0x1E] = 0x01;
        let err = verify(&image, 2).unwrap_err();
        assert!(err.contains("light_49") && err.contains("0x10"), "unexpected error: {err}");
        image[0x16..0x1F].copy_from_slice(&original);
        assert!(verify(&image, 0).is_ok());

        // Corrupted strict prefix.
        image[0x12] ^= 0x01;
        assert!(verify(&image, 0).is_err());
        image[0x12] ^= 0x01;

        // Wrong register (`mov rax, gs:[0x58]`) and other corrupt forms must fail closed.
        for bad in [
            [0x90; 9],
            [0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00],
            [0x65, 0x48, 0x8B, 0x0C, 0x25, 0x59, 0x00, 0x00, 0x00],
            [0x65, 0x48, 0x8B, 0x24, 0x25, 0x58, 0x00, 0x00, 0x00],
            [0x65, 0x4C, 0x8B, 0x0C, 0x25, 0x58, 0x00, 0x00, 0x00],
            [0xE9, 0x00, 0x00, 0x00, 0x00, 0x0F, 0x1F, 0x40, 0x00],
            [0xE8, 0x00, 0x00, 0x00, 0x00, 0x90, 0x90, 0x90, 0x90],
        ] {
            image[0x16..0x1F].copy_from_slice(&bad);
            assert!(verify(&image, 0).is_err(), "{bad:02x?}");
            assert!(verify(&image, 2).is_err(), "{bad:02x?}");
        }
        assert!(!is_tls_rcx_load_at(image.as_ptr() as usize + 0x16, &original[..8], 0));
    }

    #[test]
    fn dependency_hoist_off_also_disables_hoisting_in_dynamic_pop() {
        let (allow_off, _, name) = parse_hoist_dep_mode(Some("off"));
        assert_eq!((allow_off, name), (false, "off"));
        let (allow_default, _, _) = parse_hoist_dep_mode(None);
        assert!(allow_default);

        let sem = AtomicI32::new(-1);
        let phase_with = |dep_sem: usize| RenderPhase { dep_sem, fn_ptr: 0, this_ptr: 0, arg_u32: 0, phase_id: 78, _pad: [0; 4] };
        let dep = phase_with(std::ptr::from_ref(&sem) as usize);
        let free = phase_with(0);
        let dep_at = std::ptr::from_ref(&dep) as usize;
        let free_at = std::ptr::from_ref(&free) as usize;

        // SAFETY: both phases are live `RenderPhase`s; `dep_sem` is 0 or `sem`.
        unsafe {
            // Ready dependent phase: runs normally, never hoisted with `off`.
            let (ready, hoistable, _) = lpt_eval_phase(dep_at, 0, false, false, allow_off);
            assert!(ready && !hoistable);
            let (ready, hoistable, _) = lpt_eval_phase(dep_at, 0, false, true, allow_off);
            assert!(ready && !hoistable);
            // Default cap mode may hoist it.
            let (ready, hoistable, _) = lpt_eval_phase(dep_at, 0, false, false, allow_default);
            assert!(ready && hoistable);
            // No dependency: hoistable either way.
            assert!(lpt_eval_phase(free_at, 0, false, false, allow_off).1);
            // Unready: neither.
            sem.store(0, Ordering::Release);
            let (ready, hoistable, _) = lpt_eval_phase(dep_at, 0, false, true, allow_default);
            assert!(!ready && !hoistable);
        }
        assert!(!dep_hoistable(true, true, false));
        assert!(dep_hoistable(true, true, true));
        assert!(dep_hoistable(true, false, false));
        assert!(!dep_hoistable(false, false, true));
    }

    #[test]
    fn critical_path_boost_defaults_to_above_normal_and_never_lowers_or_restores_unknown() {
        assert_eq!(parse_boost_priority(None), Some(THREAD_PRIORITY_ABOVE_NORMAL));
        assert_eq!(parse_boost_priority(Some("garbage")), Some(THREAD_PRIORITY_ABOVE_NORMAL));
        assert_eq!(parse_boost_priority(Some("0")), None);
        assert_eq!(parse_boost_priority(Some(" off ")), None);
        assert_eq!(parse_boost_priority(Some(" Above ")), Some(THREAD_PRIORITY_ABOVE_NORMAL));
        assert_eq!(parse_boost_priority(Some("highest")), Some(THREAD_PRIORITY_HIGHEST));
        assert_eq!(parse_boost_priority(Some("2")), Some(THREAD_PRIORITY_HIGHEST));
        assert_eq!(parse_boost_priority(Some("critical")), Some(THREAD_PRIORITY_TIME_CRITICAL));
        const { assert!(THREAD_PRIORITY_ABOVE_NORMAL < THREAD_PRIORITY_HIGHEST); }
        const { assert!(THREAD_PRIORITY_HIGHEST < THREAD_PRIORITY_TIME_CRITICAL); }

        assert_eq!(boost_from(0, THREAD_PRIORITY_ABOVE_NORMAL), Some(0));
        assert_eq!(boost_from(-2, THREAD_PRIORITY_ABOVE_NORMAL), Some(-2));
        assert_eq!(boost_from(THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_ABOVE_NORMAL), None);
        assert_eq!(boost_from(THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_ABOVE_NORMAL), None);
        assert_eq!(boost_from(THREAD_PRIORITY_TIME_CRITICAL, THREAD_PRIORITY_HIGHEST), None);
        assert_eq!(boost_from(THREAD_PRIORITY_ERROR_RETURN, THREAD_PRIORITY_ABOVE_NORMAL), None);

        // A real boost on this thread restores exactly the old priority.
        #[cfg(windows)]
        {
            // SAFETY: pseudo-handle of the calling thread.
            let before = unsafe { GetThreadPriority(GetCurrentThread()) };
            let old = boost_current_thread_priority();
            restore_current_thread_priority(old);
            // SAFETY: as above.
            assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, before);
        }
    }

    #[test]
    fn split_set_reuse_is_skipped_while_any_part_is_in_flight() {
        let in_flight = AtomicU32::new(0);
        assert!(claim_split_set(&in_flight, LIGHT_PART_A | LIGHT_PART_B | LIGHT_PART_C));
        assert!(!claim_split_set(&in_flight, LIGHT_PART_A | LIGHT_PART_B));
        release_split_part(&in_flight, LIGHT_PART_A);
        release_split_part(&in_flight, LIGHT_PART_A);
        release_split_part(&in_flight, LIGHT_PART_B);
        assert!(!claim_split_set(&in_flight, LIGHT_PART_A | LIGHT_PART_B), "Part C still running");
        assert_eq!(in_flight.load(Ordering::Relaxed), LIGHT_PART_C);
        release_split_part(&in_flight, LIGHT_PART_C);
        assert!(claim_split_set(&in_flight, LIGHT_PART_A | LIGHT_PART_B));
    }

    /// A fake `run_phases` list: the 128-entry ring at `+0x50`, its indices
    /// at `+0x450..`, and the per-phase parallel flags at `[+0x530]`.
    struct FakeList {
        words: Vec<u64>,
        flags: Vec<u32>,
    }

    impl FakeList {
        fn new(ring: &[usize]) -> Self {
            let mut list = Self { words: vec![0; 0x540 / 8], flags: vec![1; 128] };
            for (j, &phase) in ring.iter().enumerate() {
                list.words[0x50 / 8 + 1 + j] = phase as u64;
            }
            list.set_u32(0x450, ring.len() as u32);
            list.set_u32(0x454, 0);
            list.set_u32(0x458, ring.len() as u32);
            list.words[0x530 / 8] = list.flags.as_ptr() as u64;
            list
        }

        fn set_u32(&mut self, at: usize, v: u32) {
            let w = &mut self.words[at / 8];
            let shift = (at % 8) * 8;
            *w = *w & !(0xFFFF_FFFFu64 << shift) | u64::from(v) << shift;
        }

        fn addr(&self) -> usize {
            self.words.as_ptr() as usize
        }

        fn count(&self) -> usize {
            (self.words[0x458 / 8] & 0xFFFF_FFFF) as usize
        }

        fn ring(&self) -> Vec<usize> {
            (0..self.count()).map(|j| self.words[0x50 / 8 + 1 + j] as usize).collect()
        }
    }

    fn fake_phase(dep_sem: usize, fn_ptr: usize, phase_id: u32) -> Box<RenderPhase> {
        Box::new(RenderPhase { dep_sem, fn_ptr, this_ptr: 0x7700, arg_u32: 3, phase_id, _pad: [0; 4] })
    }

    /// 2026-12-22. One at a time for the tests that start or signal a
    /// lighting split set: they share `LIGHT_SYNC` and its epoch (vodka
    /// a3d61e3).
    static LIGHT_SPLIT_TEST: Mutex<()> = Mutex::new(());

    #[test]
    fn lighting_split_tracks_exact_source_instance_and_waits_for_drain() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let base = 0x10_0000_0000usize;
        let light_fn = base + 0x015B_4AA0;
        let others: Vec<_> = (0..3).map(|n| fake_phase(0, base + 0x100 * n, 40 + n as u32)).collect();
        let first = fake_phase(0, light_fn, 1);
        let dup = fake_phase(0, light_fn, 1);
        let at = |p: &RenderPhase| std::ptr::from_ref(p) as usize;
        let ring = [at(&others[0]), at(&first), at(&others[1]), at(&dup), at(&others[2])];

        let list = FakeList::new(&ring);
        assert_eq!(inject_lighting_split(list.addr(), base), (true, false, false));
        assert_eq!(list.ring(), [ring[0], ring[1], PART_B_PHASE.addr(), ring[2], ring[3], ring[4]]);
        assert_eq!(LIGHT_SRC_PHASE.load(Ordering::Acquire), at(&first));
        assert_eq!(LIGHT_IN_FLIGHT.load(Ordering::Acquire), LIGHT_PART_A | LIGHT_PART_B);
        assert_eq!(phase_seed_kind(at(&first)), PhaseSeedKind::LightA);
        assert_eq!(phase_seed_kind(at(&dup)), PhaseSeedKind::Normal);
        // 2026-12-22. Below four-way there is no Part A1 to wait for.
        assert!(PART_A1_DONE_FAST.load(Ordering::Acquire));
        assert_eq!(queued_part_a1(), 0);

        // The duplicate instance is not Part A: it runs unsplit.
        let kind = classify_exec_phase(at(&dup), 0x015B_4AA0, 1);
        assert_eq!(kind, ExecKind { light: 4, p11: 0, rt_bvh: false });
        assert_eq!(split_part_bits(kind), (0, 0));
        // The injected instance is Part A exactly once.
        let kind = classify_exec_phase(at(&first), 0x015B_4AA0, 1);
        assert_eq!(kind.light, 1);
        assert_eq!(split_part_bits(kind), (LIGHT_PART_A, 0));
        assert_eq!(classify_exec_phase(at(&first), 0x015B_4AA0, 1).light, 4);
        assert_eq!(classify_exec_phase(PART_B_PHASE.addr(), 0, 1).light, 2);

        // Part A finished, Part B still in flight: the next frame stays unsplit
        // and its ring is left alone.
        release_split_part(&LIGHT_IN_FLIGHT, LIGHT_PART_A);
        let next = FakeList::new(&ring);
        assert_eq!(inject_lighting_split(next.addr(), base), (false, false, false));
        assert_eq!(next.ring(), ring);
        assert_eq!(LIGHT_SRC_PHASE.load(Ordering::Acquire), 0);

        // Drained: the next frame splits again.
        release_split_part(&LIGHT_IN_FLIGHT, LIGHT_PART_B);
        assert_eq!(inject_lighting_split(next.addr(), base), (true, false, false));
        assert_eq!(LIGHT_SRC_PHASE.load(Ordering::Acquire), at(&first));
        assert!(take_split_source(&LIGHT_SRC_PHASE, at(&first)));
        LIGHT_IN_FLIGHT.store(0, Ordering::Release);
    }

    // 2026-12-22. The tests below to `a1_wait_ends_at_its_cap_...` are
    // vodka's (skuza-oss/vodka, GPL-3.0-or-later, a3d61e3, 186799e and
    // a6563a8), adapted to this tree's wave order.

    /// One wave as `lpt_lock_and_wake` orders it: a ready Part A1 first
    /// among the hoists, the heaviest within `limit`, the producer before
    /// its consumers, FIFO behind the hoists. `fifo` is `(task, weight)`.
    fn ordered_wave<const N: usize>(
        fifo: [(usize, u32); N],
        a1_at: Option<usize>,
        producer: usize,
        consumers: &[usize],
        limit: usize,
    ) -> (usize, [usize; N]) {
        let mut tasks: [(usize, u32, u8); N] = std::array::from_fn(|j| (fifo[j].0, fifo[j].1, j as u8));
        let mut out: [usize; N] = [0; N];
        hoist_part_a1_first(&mut tasks, a1_at);
        let hoisted = lpt_schedule_wave(&tasks, LptMode::Dynamic, limit, &mut out);
        order_lighting_producer_before(&mut out, producer, consumers);
        fifo_behind_hoists(&tasks, hoisted, &mut out);
        (hoisted, out)
    }

    #[test]
    fn lighting_wave_starts_a1_first_inside_the_hoist_budget() {
        // Six workers leave four hoists (two always drain FIFO).
        let mut credits = Credits::new();
        let limit = credits.start_wave(LptMode::Dynamic, 6, 6, true);
        assert_eq!(limit, 4);
        // (task, weight) in FIFO order. A1 is task 3, A2 4, B 5 and C 6:
        // four tasks outweigh A1.
        let fifo: [(usize, u32); 9] =
            [(1, 400), (2, 300), (3, 5_000), (4, 6_000), (5, 7_500), (6, 5_500), (7, 9_500), (8, 9_200), (9, 7_900)];
        let wave = |a1_at: Option<usize>, limit: usize| ordered_wave(fifo, a1_at, 4, &[5, 6], limit);
        // A1 is one of the four, not a fifth ahead of them: B, the lightest
        // of the four winners, stays in FIFO order behind A2.
        let (hoisted, out) = wave(Some(2), limit);
        assert_eq!(hoisted, 4);
        assert_eq!(out, [3, 7, 8, 9, 1, 2, 4, 5, 6]);
        // The four credited pops take the hoists, and the two FIFO workers
        // the head of the untouched FIFO order.
        for _ in 0..hoisted {
            assert_eq!(credits.pop(9), PopCredit::InheritInitial);
        }
        assert_eq!([credits.pop(5), credits.pop(4)], [PopCredit::Fifo; 2]);
        assert_eq!(out[hoisted..hoisted + 2], [1, 2]);
        // Without an A1 to wait for, the four heaviest are the hoists, and
        // A2 takes the place of B, the consumer among them.
        assert_eq!(wave(None, limit), (4, [7, 8, 9, 4, 1, 2, 3, 5, 6]));

        // Whatever the budget: never more hoists than it, A1 first whenever
        // there is one to give, and every task behind the hoists in FIFO order.
        for limit in 0..=7usize {
            let (hoisted, out) = wave(Some(2), limit);
            assert_eq!(hoisted, limit.min(7), "limit={limit}");
            if limit > 0 {
                assert_eq!(out[0], 3, "limit={limit}");
            }
            assert!(out[hoisted..].is_sorted(), "limit={limit} out={out:?}");
            let mut all = out;
            all.sort_unstable();
            assert_eq!(all, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        }
        // No hoist to give: FIFO, where injection has A1 ahead of C.
        assert_eq!(wave(Some(2), 0), (0, [1, 2, 3, 4, 5, 6, 7, 8, 9]));

        // An A1 that is not ready in this wave takes no hoist.
        let mut unready = fifo;
        unready[2].1 = 0;
        assert_eq!(ordered_wave(unready, Some(2), 4, &[5, 6], 4), (4, [7, 8, 9, 4, 1, 2, 3, 5, 6]));
    }

    #[test]
    fn producer_taking_a_consumers_hoist_leaves_the_rest_in_fifo_order() {
        // FIFO: A1 (task 1), A2, B, C, X, Y. B and C are the consumers.
        let wave = |weights: [u32; 6], a1_at: Option<usize>, producer: usize, limit: usize| {
            let fifo: [(usize, u32); 6] = std::array::from_fn(|j| (j + 1, weights[j]));
            ordered_wave(fifo, a1_at, producer, &[3, 4], limit)
        };
        // Six workers, four credits: A1, X, Y and C win. A2 takes C's hoist,
        // and C goes back behind B instead of into A2's place ahead of it.
        assert_eq!(wave([5_000, 6_000, 7_500, 8_000, 9_500, 9_200], Some(0), 2, 4), (4, [1, 5, 6, 2, 3, 4]));
        // Three-way: the source is the producer and takes C's hoist the same way.
        assert_eq!(wave([5_000, 6_000, 7_500, 8_000, 400, 300], None, 1, 1), (1, [1, 2, 3, 4, 5, 6]));

        // Every order of these weights, every budget: no more hoists than
        // the budget, A1 first, the producer ahead of its consumers, strict
        // FIFO behind the hoists.
        let weights: [u32; 6] = [5_000, 6_000, 7_500, 8_000, 9_500, 9_200];
        for n in 0..720usize {
            // The `n`th permutation, by its factorial digits.
            let mut left = weights.to_vec();
            let mut code = n;
            let permuted: [u32; 6] = std::array::from_fn(|j| {
                let radix = 6 - j;
                let pick = code % radix;
                code /= radix;
                left.remove(pick)
            });
            for limit in 0..=6usize {
                let (hoisted, out) = wave(permuted, Some(0), 2, limit);
                let at = |task: usize| out.iter().position(|&t| t == task).unwrap();
                let case = format!("weights={permuted:?} limit={limit} out={out:?}");
                assert_eq!(hoisted, limit, "{case}");
                assert_eq!(at(1), 0, "{case}");
                assert!(at(2) < at(3) && at(2) < at(4), "{case}");
                assert!(out[hoisted..].is_sorted(), "{case}");
                let mut all = out;
                all.sort_unstable();
                assert_eq!(all, [1, 2, 3, 4, 5, 6], "{case}");
            }
        }
    }

    #[test]
    fn lighting_worker_never_starts_c_ahead_of_a_queued_a1() {
        let c = PART_C_PHASE.addr();
        // C is the weight pick or the head, A1 is queued at 3.
        assert_eq!(pick_a1_before_c(1, c, Some(3)), 3);
        assert_eq!(pick_a1_before_c(0, c, Some(3)), 3);
        // A1 at the head stays the pop even when C outweighs it.
        assert_eq!(pick_a1_before_c(2, c, Some(0)), 0);
        // Other picks are left alone, and so is C once no A1 is queued.
        assert_eq!(pick_a1_before_c(1, 77, Some(3)), 1);
        assert_eq!(pick_a1_before_c(0, 99, Some(3)), 0);
        assert_eq!(pick_a1_before_c(2, c, None), 2);
    }

    #[test]
    fn queued_a1_is_the_split_source_only_while_part_c_waits_for_it() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let phase = fake_phase(0, 0, 1);
        let at = std::ptr::from_ref(&*phase) as usize;
        // Below four-way the source is Part A, which C does not wait for.
        light_sync_reset(false);
        LIGHT_SRC_PHASE.store(at, Ordering::Release);
        assert_eq!(queued_part_a1(), 0);
        light_sync_reset(true);
        assert_eq!(queued_part_a1(), at);
        // A worker took it: it is no longer in the queue.
        assert!(take_split_source(&LIGHT_SRC_PHASE, at));
        assert_eq!(queued_part_a1(), 0);
        // Nor is it looked for once A1 has left.
        LIGHT_SRC_PHASE.store(at, Ordering::Release);
        light_signal_part_a1_done();
        assert_eq!(queued_part_a1(), 0);
        LIGHT_SRC_PHASE.store(0, Ordering::Release);
        light_sync_reset(false);
    }

    #[test]
    fn part_c_is_held_until_a1_and_the_sync_point_in_either_order() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let pause = std::time::Duration::from_millis(20);
        let orders: [[fn(); 2]; 2] = [
            [light_signal_part_a1_done, light_signal_past_46],
            [light_signal_past_46, light_signal_part_a1_done],
        ];
        for [first, second] in orders {
            let epoch = light_sync_reset(true);
            let released = std::sync::Arc::new(AtomicBool::new(false));
            let seen = released.clone();
            let c = std::thread::spawn(move || {
                TLS_LIGHT_EPOCH.with(|e| e.set(epoch));
                let in_time = light_wait_part_c_for(ThreeWaySync::Past46, std::time::Duration::from_secs(60));
                seen.store(true, Ordering::Release);
                in_time
            });
            std::thread::sleep(pause);
            assert!(!released.load(Ordering::Acquire));
            first();
            std::thread::sleep(pause);
            assert!(!released.load(Ordering::Acquire), "one signal alone released Part C");
            second();
            assert!(c.join().unwrap());
            assert!(released.load(Ordering::Acquire));
        }
        light_sync_reset(false);
    }

    #[test]
    fn two_and_three_way_sets_never_wait_for_a1() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        // With no time at all for A1, any wait for it would time out.
        let cases: [(ThreeWaySync, &[fn()]); 3] = [
            (ThreeWaySync::Past46, &[light_signal_past_46]),
            (ThreeWaySync::Past47, &[light_signal_past_47]),
            (ThreeWaySync::Full, &[light_signal_part_a_done, light_signal_part_b_done]),
        ];
        for (mode, signals) in cases {
            let epoch = light_sync_reset(false);
            TLS_LIGHT_EPOCH.with(|e| e.set(epoch));
            assert!(PART_A1_DONE_FAST.load(Ordering::Acquire));
            for signal in signals {
                signal();
            }
            assert!(light_wait_part_c_for(mode, std::time::Duration::ZERO), "{mode:?}");
        }
    }

    #[test]
    fn a1_exit_signal_is_idempotent_and_reset_rearms_it() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let a1_done = || (PART_A1_DONE_FAST.load(Ordering::Acquire), LIGHT_SYNC.lock().unwrap().a1_done);
        let a1_claimed = || LIGHT_SYNC.lock().unwrap().a1_claimed;
        // A set that does not wait for A1 records no claim.
        light_sync_reset(false);
        light_claim_part_a1();
        assert!(!a1_claimed());
        let epoch = light_sync_reset(true);
        assert_eq!(a1_done(), (false, false));
        light_claim_part_a1();
        assert!(a1_claimed());
        light_signal_part_a1_done();
        light_signal_part_a1_done();
        assert_eq!(a1_done(), (true, true));
        // It is A1's alone: no other waiter's condition changed.
        let g = *LIGHT_SYNC.lock().unwrap();
        assert_eq!((g.epoch, g.past_46, g.past_47, g.a_done, g.b_done), (epoch, false, false, false, false));
        assert_eq!(light_sync_reset(true), epoch.wrapping_add(1));
        assert_eq!(a1_done(), (false, false));
        assert!(!a1_claimed(), "the next set's A1 has not started");
        light_sync_reset(false);
        assert_eq!(a1_done(), (true, true));
    }

    #[test]
    fn a1_wait_has_no_cap_once_a_worker_runs_a1() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let cap = std::time::Duration::from_millis(20);
        let timeouts = A1_WAIT_TIMEOUTS.load(Ordering::Relaxed);
        // A1 claimed before C waits, and claimed while C's cap is running.
        for claim_first in [true, false] {
            let epoch = light_sync_reset(true);
            light_signal_past_46();
            if claim_first {
                light_claim_part_a1();
            }
            let released = std::sync::Arc::new(AtomicBool::new(false));
            let seen = released.clone();
            let c = std::thread::spawn(move || {
                TLS_LIGHT_EPOCH.with(|e| e.set(epoch));
                let in_time = light_wait_part_c_for(ThreeWaySync::Past46, if claim_first { cap } else { cap * 10 });
                seen.store(true, Ordering::Release);
                in_time
            });
            if !claim_first {
                std::thread::sleep(cap);
                light_claim_part_a1();
            }
            // Far past the cap, A1 still runs: C stays out of the lock.
            std::thread::sleep(cap * 15);
            assert!(!released.load(Ordering::Acquire), "Part C went on under a running Part A1");
            light_signal_part_a1_done();
            assert!(c.join().unwrap(), "a wait that A1's exit ended is no timeout");
        }
        assert_eq!(A1_WAIT_TIMEOUTS.load(Ordering::Relaxed), timeouts);
        light_sync_reset(false);
    }

    #[test]
    fn a1_wait_ends_at_its_cap_when_no_worker_starts_a1() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = light_sync_reset(true);
        TLS_LIGHT_EPOCH.with(|e| e.set(epoch));
        light_signal_past_46();
        let timeouts = A1_WAIT_TIMEOUTS.load(Ordering::Relaxed);
        let cap = std::time::Duration::from_millis(30);
        let began = std::time::Instant::now();
        assert!(!light_wait_part_c_for(ThreeWaySync::Past46, cap));
        assert!(began.elapsed() >= cap);
        assert_eq!(A1_WAIT_TIMEOUTS.load(Ordering::Relaxed), timeouts + 1);
        // A late A1 exit still settles the set.
        light_signal_part_a1_done();
        assert!(light_wait_part_c_for(ThreeWaySync::Past46, std::time::Duration::ZERO));
        assert_eq!(A1_WAIT_TIMEOUTS.load(Ordering::Relaxed), timeouts + 1);
        light_sync_reset(false);
    }

    // 2026-12-22. The four tests below are vodka's (skuza-oss/vodka v0.9.0,
    // GPL-3.0-or-later, 0f7180a).
    #[test]
    fn deferred_wakes_are_made_once_after_the_sentinels() {
        let (pending, deferred) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let events: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
        for (slot, event) in events.iter().zip([0x10, 0x20, 0, 0x40, 0x50, 0x60]) {
            slot.store(event, Ordering::Relaxed);
        }
        pending.store(6, Ordering::Relaxed);
        let mut woken = Vec::new();

        // The first sentinel's lock holds the wave's wakes back.
        assert_eq!(defer_wakes(&pending, &deferred), 6);
        // The later sentinels' locks find no pending wave and wake nobody.
        assert_eq!(pending.load(Ordering::Relaxed), 0);
        assert_eq!(take_wakes(&pending, &events, |event| woken.push(event)), 0);
        assert!(woken.is_empty());
        // The completion wait makes them all, in order, null events left out.
        assert_eq!(take_wakes(&deferred, &events, |event| woken.push(event)), 6);
        assert_eq!(woken, [0x10, 0x20, 0x40, 0x50, 0x60]);
        // Once: the waits for the wave's other tasks make none again.
        assert_eq!(take_wakes(&deferred, &events, |event| woken.push(event)), 0);
        assert_eq!(woken.len(), 5);
        // A length past the buffer cannot read past it.
        deferred.store(99, Ordering::Relaxed);
        assert_eq!(take_wakes(&deferred, &events, |_| {}), events.len());
    }

    #[test]
    fn wake_deferral_falls_back_on_tight_malformed_or_uncertain_queues() {
        // Eight workers, forty tasks queued.
        assert!(may_defer_wake(8, 8, 40, 10, 50));
        assert!(may_defer_wake(8, 8, 30, 120, 22), "a wrapped ring");
        // The sentinels must all fit: the title drops one it has no room for.
        assert!(may_defer_wake(8, 8, 120, 0, 120));
        assert!(!may_defer_wake(8, 8, 121, 0, 121));
        assert!(may_defer_wake(6, 6, 122, 100, 94));
        assert!(!may_defer_wake(6, 6, 123, 100, 95));
        assert!(!may_defer_wake(1, 1, 128, 5, 5), "a full ring");
        // Indices that do not describe the ring.
        assert!(!may_defer_wake(8, 8, 40, 10, 51));
        assert!(!may_defer_wake(8, 8, 40, 128, 40));
        assert!(!may_defer_wake(8, 8, 40, 10, 178));
        assert!(!may_defer_wake(8, 8, u32::MAX as usize, 10, 9));
        // Buffered wakes that are not one for each of the wave's workers.
        assert!(!may_defer_wake(5, 8, 40, 10, 50));
        assert!(!may_defer_wake(8, 5, 40, 10, 50));
        assert!(!may_defer_wake(17, 17, 40, 10, 50), "wakes past the buffer were made at once");
    }

    #[test]
    fn waves_without_workers_or_wakes_have_nothing_to_defer() {
        assert!(!may_defer_wake(0, 0, 40, 10, 50));
        assert!(!may_defer_wake(0, 8, 40, 10, 50));
        assert!(!may_defer_wake(8, 0, 40, 10, 50));
        let (pending, deferred) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let events: [AtomicUsize; 16] = [const { AtomicUsize::new(0x77) }; 16];
        assert_eq!(defer_wakes(&pending, &deferred), 0);
        assert_eq!(deferred.load(Ordering::Relaxed), 0);
        assert_eq!(take_wakes(&deferred, &events, |_| panic!("no worker to wake")), 0);
        // Nothing is ever held without the wait hook, and a wait with
        // nothing held is the title's wait alone.
        assert!(!DEFER_WAKE_READY.load(Ordering::Relaxed));
        assert_eq!(LPT_DEFERRED_LEN.load(Ordering::Relaxed), 0);
        lpt_flush_deferred_wakes();
        assert_eq!(DEFERRED_WAVES.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn defer_wake_checks_pin_the_sentinel_loop_and_its_queue_words() {
        let [entry, push, end, wait, wrapper] = &DEFER_WAKE_CHECKS;
        // The address a rip-relative operand or branch at `at` names, its
        // instruction ending `tail` bytes after the displacement.
        let rel32 = |check: &ByteCheck, at: usize, tail: usize| {
            let rel = i32::from_le_bytes(check.expected[at..at + 4].try_into().unwrap());
            (check.rva + at + 4 + tail).wrapping_add_signed(rel as isize)
        };
        // No workers: straight to the waits. Else the loop, which begins
        // with the hooked lock and is checked from right behind it.
        assert_eq!(rel32(entry, 2, 1), WAVE_WORKERS_RVA);
        assert_eq!(rel32(entry, 19, 0), wait.rva);
        assert_eq!(entry.rva + entry.expected.len(), SITE_LOCK.rva);
        assert_eq!(push.rva, SITE_LOCK.rva + 5);
        // The queue words `lpt_wake_wave` reads, and the ring's length.
        assert_eq!(rel32(push, 2, 0), 0x09C3_BE50);
        assert_eq!(push.expected[6..11], [0x3D, 0x80, 0x00, 0x00, 0x00]);
        assert_eq!(u32::from_le_bytes(push.expected[7..11].try_into().unwrap()) as usize, QUEUE_RING_LEN);
        assert_eq!(rel32(push, 19, 0), 0x09C3_BE48);
        assert_eq!(rel32(push, 51, 0), 0x09C3_BA30);
        assert_eq!(rel32(push, 76, 0), 0x09C3_BE50);
        // It leaves the mutex after every sentinel.
        assert_eq!(push.expected[80], 0xE8);
        assert_eq!(rel32(push, 81, 0), 0x04E9_B630);
        // One sentinel for each worker, then the waits.
        assert_eq!(rel32(end, 6, 0), WAVE_WORKERS_RVA);
        assert_eq!(rel32(end, 12, 0), SITE_LOCK.rva - 3);
        assert_eq!(rel32(end, 17, 0), wait.rva);
        assert_eq!(wait.rva + wait.expected.len(), SITE_WAVE_WAIT.rva);
        // The wait the hook goes on to: forever, on the event alone.
        assert_eq!(wrapper.expected[..5], [0xBA, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(rel32(wrapper, 8, 0), 0x0679_3B20);
    }

    // 2026-12-22. The tests below to `worker_done_is_...` are vodka's (skuza-oss/vodka
    // v0.9.0, GPL-3.0-or-later, d16acab, 2a8ce1a, ae805e0, 60eb7f5, 0a27c42), the
    // one of the late producer's ties adapted to this tree's wave order.
    #[test]
    fn the_schedule_s_switches_are_on_until_an_off_word() {
        // (Off in vodka; on here by the owner's word of 2026-12-22.)
        assert!(default_on(None));
        for v in ["0", " off ", "NO", "\tFalse\n"] {
            assert!(!default_on(Some(v)), "{v:?}");
        }
        for v in ["", "1", " on ", "TRUE", "\tYes\n"] {
            assert!(default_on(Some(v)), "{v:?}");
        }
    }

    #[test]
    fn task_yield_checks_cover_the_call_the_claim_and_the_sleep_tail() {
        let [caller, claim, tail] = &TASK_YIELD_CHECKS;
        let rel32 = |check: &ByteCheck, at: usize| {
            let rel = i32::from_le_bytes(check.expected[at..at + 4].try_into().unwrap());
            (check.rva + at + 4).wrapping_add_signed(rel as isize)
        };
        // The call whose return address the `Sleep` hook sees.
        let call = TASK_YIELD_RETURN - 5 - caller.rva;
        assert_eq!(caller.expected[call], 0xE8);
        let callee = rel32(caller, call + 1);
        assert_eq!(callee, 0x0011_FA20);
        assert!(caller.rva + caller.expected.len() > TASK_YIELD_RETURN);
        // The claim is checked from the end of the callee's TLS load to its
        // `ret`: the flag taken (`je`) goes on to the tail without a call.
        assert_eq!(claim.rva, callee + TLS_LOAD_LEN);
        let n = claim.expected.len();
        assert_eq!(claim.expected[n - 13..n - 7], [0xF0, 0x44, 0x0F, 0xB0, 0x04, 0x11]);
        assert_eq!(claim.expected[n - 7..n - 5], [0x0F, 0x84]);
        assert_eq!(rel32(claim, n - 5), tail.rva);
        assert_eq!(claim.expected[n - 1], 0xC3);
        // The tail: `Sleep(0)` by a jump through the import slot.
        assert_eq!(tail.expected[..5], [0x31, 0xC9, 0x48, 0xFF, 0x25]);
        assert_eq!(rel32(tail, 5), 0x0679_3B98);

        // Any changed byte leaves the title's yield alone.
        for check in &TASK_YIELD_CHECKS {
            let local = ByteCheck { rva: 0, ..*check };
            let mut image = check.expected.to_vec();
            // SAFETY: the fixture maps the entire range at offset zero.
            let verify = |bytes: &[u8]| unsafe { verify_byte_checks(bytes.as_ptr() as usize, &[local]) };
            verify(&image).unwrap();
            for i in 0..image.len() {
                image[i] ^= 1;
                assert!(verify(&image).unwrap_err().contains(check.name));
                image[i] ^= 1;
            }
        }
    }

    #[test]
    fn late_producer_tracks_render_calls_without_gpu_frame_progress() {
        let first = ProducerHistory::default().advance(next_render_run(), 4, 500);
        let once = first.advance(next_render_run(), 4, 200);
        let twice = once.advance(next_render_run(), 4, 201);
        assert_eq!([first.streak, once.streak, twice.streak], [0, 1, 2]);
        let next = next_render_run();
        assert_eq!(twice.advance(next, 4, 199).streak, 0);
        assert_eq!(twice.advance(next, 3, 900).streak, 0);
        assert_eq!(twice.advance(next, 4, 900).streak, 2);
        assert_eq!(twice.advance(twice.run, 4, 900).streak, 0);
        assert_eq!(twice.advance(next_render_run(), 4, 900).streak, 0, "one unsplit render call");
        for targeted in [false, true] {
            let mut g = LightProgress::new(1, true, targeted);
            g.measure_producer = true;
            g.register(LightWait::C(ThreeWaySync::Full));
            assert!(g.b_since.is_none(), "C can also be blocked on B or A1");
            g.register(LightWait::A);
            g.past_46 = true;
            g.take_wakes(true);
            assert!(g.b_since.is_some(), "B is waiting for completion");
            g.a_done = true;
            g.take_wakes(true);
            assert!(g.b_since.is_none(), "exposure ends at publication");
        }
    }

    #[test]
    fn targeted_wakes_only_release_satisfied_split_dependencies() {
        for mode in [ThreeWaySync::Past46, ThreeWaySync::Past47, ThreeWaySync::Full] {
            let mut g = LightProgress::new(1, true, true);
            g.a1_claimed = true;
            g.register(LightWait::Past46);
            g.register(LightWait::C(mode));
            g.past_46 = true;
            assert_eq!(g.take_wakes(true), [true, false]);
            g.register(LightWait::A);
            g.past_47 = true;
            assert_eq!(g.take_wakes(true), [false, false]);
            g.a1_done = true;
            assert_eq!(g.take_wakes(true), [false, mode != ThreeWaySync::Full]);
            g.a_done = true;
            assert_eq!(g.take_wakes(true), [true, false]);
            g.b_done = true;
            assert_eq!(g.take_wakes(false), [false, mode == ThreeWaySync::Full]);
            assert_eq!(g.take_wakes(true), [false, false]);
        }
        let mut g = LightProgress::new(1, true, true);
        g.register(LightWait::C(ThreeWaySync::Past47));
        g.past_47 = true;
        assert_eq!(g.take_wakes(false), [false, true], "start the unclaimed A1 cap");
        g.register(LightWait::A1);
        g.a1_claimed = true;
        assert_eq!(g.take_wakes(true), [false, false]);
        g.a1_done = true;
        assert_eq!(g.take_wakes(true), [false, true]);
    }

    #[test]
    fn targeted_wakes_handle_skipped_markers_and_epoch_changes_with_b_and_c_parked() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        for reset in [false, true] {
            let epoch = light_sync_reset_with(true, true);
            light_claim_part_a1();
            let b = std::thread::spawn(move || {
                TLS_LIGHT_EPOCH.set(epoch);
                light_wait_past_46();
                light_wait_at_4e(2);
            });
            let c = std::thread::spawn(move || {
                TLS_LIGHT_EPOCH.set(epoch);
                light_wait_part_c_for(ThreeWaySync::Full, std::time::Duration::ZERO)
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !LIGHT_SYNC.lock().unwrap().waiting.iter().all(Option::is_some) {
                assert!(std::time::Instant::now() < deadline, "split consumers did not park");
                std::thread::yield_now();
            }
            if reset {
                light_sync_reset_with(false, false);
            } else {
                light_signal_part_b_done();
                light_signal_part_a1_done();
                light_signal_part_a_done(); // exceptional exit without either marker
            }
            b.join().unwrap();
            assert!(c.join().unwrap());
        }
        light_sync_reset(false);
    }

    #[test]
    fn wave_boost_signals_before_one_restore_and_retries_failed_boosts() {
        let saved = Cell::new(None);
        let signals = Cell::new(0);
        begin_wave_boost(&saved, || None);
        assert_eq!(saved.get(), None);
        begin_wave_boost(&saved, || Some(-1));
        for _ in 0..8 {
            begin_wave_boost(&saved, || panic!("already boosted"));
        }
        let result = finish_wave_boost(&saved, || {
            signals.set(signals.get() + 1);
            0 // even a failed SetEvent must restore the original priority
        }, |old| {
            assert_eq!(signals.get(), 1);
            assert_eq!(old, -1);
        });
        assert_eq!(result, 0);
        assert_eq!(saved.get(), None);
        assert_eq!(finish_wave_boost(&saved, || 7, |_| panic!("empty wave")), 7);
        begin_wave_boost(&saved, || Some(0));
        finish_wave_boost(&saved, || (), |old| assert_eq!(old, 0));
    }

    #[test]
    fn worker_done_is_the_unlocked_sentinel_exit_before_park_or_shutdown() {
        let [branch, task, event, exit] = WORKER_DONE_CHECKS;
        assert_eq!(branch.rva + branch.expected.len() + usize::from(branch.expected[9]), event.rva);
        assert_eq!(branch.expected[8], 0x74);
        assert_eq!(task.rva, SITE_EXEC.rva + 5);
        assert_eq!(event.rva + event.expected.len(), SITE_WORKER_DONE.rva);
        assert_eq!(SITE_WORKER_DONE.rva + 5, exit.rva);
        let rel = i32::from_le_bytes(exit.expected[8..12].try_into().unwrap());
        assert_eq!((exit.rva + 12).wrapping_add_signed(rel as isize), 0x043C_4215);
    }

    #[test]
    fn late_producer_only_breaks_heavy_ready_ties_inside_the_a1_budget() {
        // Tasks 1 to 6 in FIFO order, each its own phase: 2 is A1, 4 the
        // producer A2, 5 and 6 are B and C.
        let wave = |streak, weight, limit| {
            let fifo: [(usize, u32); 6] = [(1, 3000), (2, 500), (3, 3140), (4, weight), (5, 2000), (6, 1700)];
            let mut tasks: [(usize, u32, u8); 6] = std::array::from_fn(|j| (fifo[j].0, fifo[j].1, j as u8));
            let biased = ProducerHistory { run: 42, tier: 4, streak }.rank(4, &mut tasks, |task| task);
            assert_eq!(biased, streak == 2);
            let (count, out) = ordered_wave(tasks.map(|(task, weight, _)| (task, weight)), Some(1), 4, &[5, 6], limit);
            assert!(count <= limit);
            assert!(out[count..].is_sorted());
            out
        };
        assert_eq!(wave(1, 3000, 2), [2, 3, 1, 4, 5, 6]);
        assert_eq!(wave(2, 3000, 2), [2, 4, 1, 3, 5, 6]);
        assert_eq!(wave(2, 2900, 2), [2, 3, 1, 4, 5, 6]);
        assert_eq!(wave(2, 3000, 1), [2, 1, 3, 4, 5, 6]);
        assert_eq!(wave(2, 3000, 0), [1, 2, 3, 4, 5, 6]);
        for weight in [0, LPT_HEAVY_US - 1] {
            let mut tasks = [(1, weight, 0)];
            assert!(!ProducerHistory { run: 42, tier: 4, streak: 2 }.rank(1, &mut tasks, |task| task));
            assert_eq!(tasks[0].1, weight);
        }
        // A task that is not ready has no weight, and its record is not read.
        assert!(!ProducerHistory { run: 42, tier: 4, streak: 2 }.rank(1, &mut [(0, 0, 0)], |_| panic!("read")));
    }
    // 2026-12-22. The reflection lighting's order. The four tests from
    // `reflection_block_is_set_once_...` to `only_part_b_waits_...` and what
    // they use are vodka's (skuza-oss/vodka v0.9.0, GPL-3.0-or-later,
    // 7de8424), on counts of their own in place of its profiler's.

    /// Runs `f` as a split part of `epoch` on this thread.
    fn as_light_part<R>(role: u8, epoch: u64, f: impl FnOnce() -> R) -> R {
        TLS_LIGHT_ROLE.set(role);
        TLS_LIGHT_EPOCH.set(epoch);
        let result = f();
        TLS_LIGHT_ROLE.set(0);
        result
    }

    /// Lets every part of the test go when dropped, waiting now or later, so
    /// that a failed assertion does not leave a scope joining a parked thread.
    struct EndsLightWaits;

    impl Drop for EndsLightWaits {
        fn drop(&mut self) {
            light_sync_reset(false);
            light_signal_part_a_done();
        }
    }

    fn wait_until_b_parks() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while LIGHT_SYNC.lock().unwrap().waiting[0].is_none() {
            assert!(std::time::Instant::now() < deadline, "Part B did not wait for Part A / A2");
            std::thread::yield_now();
        }
    }

    /// What `part` returned. Fails if it is still waiting after five seconds.
    fn finished<T>(part: std::thread::ScopedJoinHandle<'_, T>) -> T {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !part.is_finished() {
            assert!(std::time::Instant::now() < deadline, "the lighting part did not return");
            std::thread::yield_now();
        }
        part.join().unwrap()
    }

    /// The reflection block of one frame behind the title's bind: only the
    /// first bind runs the setter.
    struct ReflectionBlock {
        gate: crate::hooks::GlobalTableGate,
        written: AtomicBool,
        setters: Mutex<Vec<u8>>,
    }

    impl ReflectionBlock {
        fn new() -> Self {
            Self {
                gate: crate::hooks::GlobalTableGate::new(),
                written: AtomicBool::new(false),
                setters: Mutex::new(Vec::new()),
            }
        }

        fn is_set(&self) -> bool {
            self.written.load(Ordering::Acquire)
        }

        fn bind(&self, role: u8) -> u64 {
            self.gate.bind(REFLECTION_BLOCK, || self.is_set(), || (), || {
                if !self.written.swap(true, Ordering::AcqRel) {
                    self.setters.lock().unwrap().push(role);
                }
                7
            })
        }

        /// Part B's pass, whose bind of the block is all it does here.
        fn pass(&self, counts: &ReflectionCounts, wait: bool) -> u64 {
            counts.in_order(wait.then_some(NO_CAP_IN_A_TEST), || self.is_set(), || self.bind(2))
        }
    }

    /// A cap no test reaches: `finished` fails a part that is still waiting
    /// after five seconds.
    const NO_CAP_IN_A_TEST: std::time::Duration = std::time::Duration::from_secs(600);

    /// Passes, early ones, those at risk, and setters run in the pass.
    fn seen(counts: &ReflectionCounts) -> [u64; 4] {
        [&counts.passes, &counts.early, &counts.at_risk, &counts.set_in_pass].map(|c| c.load(Ordering::Relaxed))
    }

    #[test]
    fn reflection_block_is_set_once_by_part_a_when_b_skips_the_mirror_and_arrives_first() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        // Part A sets the block in two-way and three-way, A2 in four-way.
        for producer in [1, 4] {
            let epoch = light_sync_reset_with(false, true);
            let (block, counts) = (ReflectionBlock::new(), ReflectionCounts::new());
            std::thread::scope(|scope| {
                let _ends = EndsLightWaits;
                // No mirror on screen: B gets here without the wait at 0x15b6207.
                let b = scope.spawn(|| as_light_part(2, epoch, || block.pass(&counts, true)));
                wait_until_b_parks();
                std::thread::sleep(std::time::Duration::from_millis(2));
                block.bind(producer);
                light_signal_past_46();
                assert_eq!(finished(b), 7);
            });
            assert_eq!(*block.setters.lock().unwrap(), [producer]);
            assert_eq!(seen(&counts), [1, 1, 1, 0]);
            assert!(counts.waited_us.load(Ordering::Relaxed) > 0);
            assert_eq!(counts.waited_us.load(Ordering::Relaxed), counts.longest_us.load(Ordering::Relaxed));
        }
    }

    #[test]
    fn reflection_wait_ends_when_part_a_exits_without_its_marker_and_counts_only_b_as_the_setter() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = light_sync_reset_with(false, true);
        let counts = ReflectionCounts::new();
        let by_b = || counts.set_in_pass.load(Ordering::Relaxed);
        let (block, contested) = (ReflectionBlock::new(), ReflectionBlock::new());
        std::thread::scope(|scope| {
            let _ends = EndsLightWaits;
            let pass = || as_light_part(2, epoch, || block.pass(&counts, true));
            let b = scope.spawn(pass);
            wait_until_b_parks();
            // `lpt_exec_task` signals this at any exit, bound or not.
            light_signal_part_a_done();
            assert_eq!(finished(b), 7);
            assert_eq!(by_b(), 1);
            // The block is written now, so a second pass is not another setter.
            assert_eq!(finished(scope.spawn(pass)), 7);
            assert_eq!(by_b(), 1);
            // Nor is a pass that finds the block unset and loses it to another thread.
            let lost = scope.spawn(|| {
                as_light_part(2, epoch, || {
                    counts.in_order(
                        Some(NO_CAP_IN_A_TEST),
                        || contested.is_set(),
                        || {
                            std::thread::scope(|other| other.spawn(|| contested.bind(0)).join().unwrap());
                            contested.bind(2)
                        },
                    )
                })
            });
            assert_eq!(finished(lost), 7);
        });
        assert_eq!(*block.setters.lock().unwrap(), [2]);
        assert_eq!(*contested.setters.lock().unwrap(), [0]);
        assert_eq!(by_b(), 1);
    }

    #[test]
    fn reflection_wait_returns_for_a_stale_epoch() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let counts = ReflectionCounts::new();
        let pass = |epoch| as_light_part(2, epoch, || counts.in_order(Some(NO_CAP_IN_A_TEST), || false, || 7));
        let old = light_sync_reset_with(false, true);
        let epoch = light_sync_reset_with(false, true);
        std::thread::scope(|scope| {
            let _ends = EndsLightWaits;
            // Already stale on arrival, with the new set's marker still to come.
            assert_eq!(finished(scope.spawn(|| pass(old))), 7);
            assert!(!PAST_46_FAST.load(Ordering::Acquire));
            // Made stale while it waits.
            let b = scope.spawn(|| pass(epoch));
            wait_until_b_parks();
            light_sync_reset_with(false, true);
            assert_eq!(finished(b), 7);
            assert!(!PAST_46_FAST.load(Ordering::Acquire));
        });
        // The block was never set (ray-traced reflections off): no risk.
        assert_eq!(seen(&counts), [2, 2, 0, 0]);
    }

    #[test]
    fn only_part_b_waits_before_the_reflection_lighting() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = light_sync_reset_with(false, true);
        let counts = ReflectionCounts::new();
        std::thread::scope(|scope| {
            let _ends = EndsLightWaits;
            // 0 is an unsplit phase. None of these has a signal to wait for here.
            for role in [0, 1, 3, 4] {
                let part = scope.spawn({
                    let counts = &counts;
                    move || {
                        let block = ReflectionBlock::new();
                        as_light_part(role, epoch, || {
                            counts.in_order(Some(NO_CAP_IN_A_TEST), || block.is_set(), || block.bind(role))
                        })
                    }
                });
                assert_eq!(finished(part), 7, "role {role}");
            }
            assert!(!PAST_46_FAST.load(Ordering::Acquire));
        });
        assert_eq!(seen(&counts), [0; 4]);
    }

    /// `CMAC_LIGHT_62EB=count`: the race as it was, and seen.
    #[test]
    fn reflection_count_mode_does_not_wait_and_counts_the_setter_in_the_pass() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = light_sync_reset(false);
        let (block, counts) = (ReflectionBlock::new(), ReflectionCounts::new());
        assert_eq!(as_light_part(2, epoch, || block.pass(&counts, false)), 7);
        // Part A2 comes later and finds the block set: its setter never runs.
        block.bind(4);
        assert_eq!(*block.setters.lock().unwrap(), [2]);
        assert_eq!(seen(&counts), [1, 1, 1, 1]);
        // In order, nothing is at risk and nothing is waited for.
        let epoch = light_sync_reset(false);
        let block = ReflectionBlock::new();
        block.bind(4);
        light_signal_past_46();
        assert_eq!(as_light_part(2, epoch, || block.pass(&counts, false)), 7);
        assert_eq!(seen(&counts), [2, 1, 1, 1]);
        assert_eq!(counts.waited_us.load(Ordering::Relaxed), 0);
        light_sync_reset(false);
    }

    #[test]
    fn reflection_switch_is_on_unless_told_otherwise() {
        for off in ["0", "off", "false", "no"] {
            assert_eq!(parse_reflection_order(Some(off)), ReflectionOrder::Off, "{off}");
        }
        for wait in [None, Some(""), Some("1"), Some("on")] {
            assert_eq!(parse_reflection_order(wait), ReflectionOrder::Wait, "{wait:?}");
        }
        for count in ["count", " Count "] {
            assert_eq!(parse_reflection_order(Some(count)), ReflectionOrder::Count);
        }
    }

    #[test]
    fn reflection_minute_says_what_happened_once_and_starts_again() {
        let counts = ReflectionCounts::new();
        let sets: [[AtomicU32; 64]; 4] = [const { [const { AtomicU32::new(0) }; 64] }; 4];
        let total = AtomicU64::new(0);
        let line = || reflection_minute(&counts, &sets, &total, ReflectionOrder::Wait);
        // No split lighting (a menu, a loading screen): no line.
        assert_eq!(line(), None);
        let fill = |values: [u64; 6]| {
            let all = [&counts.passes, &counts.early, &counts.at_risk, &counts.set_in_pass, &counts.waited_us, &counts.longest_us];
            for (count, value) in all.into_iter().zip(values) {
                count.store(value, Ordering::Relaxed);
            }
        };
        fill([3600, 40, 12, 0, 2500, 310]);
        // One part alone is the title's order; two are worth a word.
        sets[3][0x2F].store(3600, Ordering::Relaxed);
        sets[3][0x34].store(3598, Ordering::Relaxed);
        sets[1][0x34].store(2, Ordering::Relaxed);
        assert_eq!(
            line().unwrap(),
            "light split (CMAC_LIGHT_62EB, Wait): 3600 reflection passes of Part B this minute, 40 came before Part A2 had set the \
             shared views, 12 of them so early that without the wait their views could be replaced in the open pass (12 since the \
             start); replaced: 0; Part B waited 2.5 ms in all, 0.31 ms at most, and went on without Part A2 after 250 ms 0 \
             times; shared blocks set by more than one part: 0x34 (A2 3598, B 2)"
        );
        assert_eq!(line(), None);
        fill([3600, 1, 1, 0, 20, 20]);
        counts.gave_up.store(2, Ordering::Relaxed);
        let second = line().unwrap();
        assert!(second.contains(", 1 of them so early"), "{second}");
        assert!(second.contains("(13 since the start)"), "{second}");
        assert!(second.contains("after 250 ms 2 times;"), "{second}");
        assert!(second.ends_with("set by more than one part: none"), "{second}");
        // The give-ups are a minute's, like the rest.
        fill([1, 0, 0, 0, 0, 0]);
        assert!(line().unwrap().contains("after 250 ms 0 times;"));
    }

    // 2026-12-22. Ours: the cap on the wait at 0x15b62eb, the parts' order of
    // the shared blocks, and the sites' all-or-none placing with that site.

    #[test]
    fn reflection_wait_gives_up_at_its_cap_and_part_b_goes_on() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let cap = std::time::Duration::from_millis(30);
        // With the wakes aimed at the waiter and with every waiter woken.
        for targeted in [true, false] {
            let epoch = light_sync_reset_with(false, targeted);
            let counts = ReflectionCounts::new();
            std::thread::scope(|scope| {
                let _ends = EndsLightWaits;
                // Part A2 never signals: nothing ends this wait but its cap.
                let began = std::time::Instant::now();
                let b = scope.spawn(|| as_light_part(2, epoch, || counts.in_order(Some(cap), || false, || 7)));
                assert_eq!(finished(b), 7);
                assert!(began.elapsed() >= cap, "went on before the cap");
                assert_eq!(counts.gave_up.load(Ordering::Relaxed), 1);
                assert_eq!(counts.gave_up_ever.load(Ordering::Relaxed), 1);
                assert!(counts.waited_us.load(Ordering::Relaxed) >= cap.as_micros() as u64);
                // Still this set, Part A2 still not past its bind, and no wake kept for a Part B that left.
                assert!(!PAST_46_FAST.load(Ordering::Acquire));
                let g = LIGHT_SYNC.lock().unwrap();
                assert_eq!(g.epoch, epoch);
                assert!(g.waiting[0].is_none());
                drop(g);
                // A marker that comes in time is no give-up, however short the cap's rest.
                let b = scope.spawn(|| as_light_part(2, epoch, || counts.in_order(Some(NO_CAP_IN_A_TEST), || false, || 7)));
                if targeted {
                    wait_until_b_parks();
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
                light_signal_past_46();
                assert_eq!(finished(b), 7);
                assert_eq!(counts.gave_up.load(Ordering::Relaxed), 1);
            });
        }
        // The older wait, at 0x15b6207, has no cap and says so.
        let epoch = light_sync_reset_with(false, true);
        std::thread::scope(|scope| {
            let _ends = EndsLightWaits;
            let b = scope.spawn(|| as_light_part(2, epoch, || light_wait_past_46_for(None)));
            wait_until_b_parks();
            std::thread::sleep(cap);
            assert!(!b.is_finished());
            light_signal_past_46();
            assert!(finished(b));
        });
        light_sync_reset(false);
    }

    #[test]
    fn block_order_switch_waits_unless_told_to_count_or_to_look_away() {
        for off in ["0", "off", " OFF ", "false", "no"] {
            assert_eq!(parse_block_order(Some(off)), BlockOrder::Off, "{off}");
        }
        for wait in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("yes"), Some(" Wait "), Some("anything")] {
            assert_eq!(parse_block_order(wait), BlockOrder::Wait, "{wait:?}");
        }
        for count in ["count", " COUNT "] {
            assert_eq!(parse_block_order(Some(count)), BlockOrder::Count, "{count:?}");
        }
        // Nothing is looked at until the split is placed, whatever the switch says.
        assert_eq!(BlockOrderState::new().minute(BlockOrder::Count), None);
    }

    /// Out-of-order sets counted so far, by `[setter's role][block]`.
    fn late(state: &BlockOrderState, role: u8, block: usize) -> u32 {
        state.late[usize::from(role) - 1][block].load(Ordering::Relaxed)
    }

    #[test]
    fn a_block_set_by_a_later_part_and_then_bound_by_an_earlier_one_is_counted_once_a_set() {
        let state = BlockOrderState::new();
        // Part B sets 0x2B, Part A2 binds it afterwards: out of the title's order.
        state.set(0x2B, 2, 7, false);
        state.bound(0x2B, 4, 7, false);
        assert_eq!(late(&state, 2, 0x2B), 1);
        // The same set's further binds are the same event.
        state.bound(0x2B, 4, 7, false);
        state.bound(0x2B, 1, 7, false);
        assert_eq!(late(&state, 2, 0x2B), 1);
        // The next set's is another.
        state.set(0x2B, 2, 8, false);
        state.bound(0x2B, 1, 8, false);
        assert_eq!(late(&state, 2, 0x2B), 2);
        // In the title's order: the earlier part set it, later ones bind it.
        for (setter, binder) in [(1, 4), (1, 2), (1, 3), (4, 2), (4, 3), (2, 3)] {
            state.set(0x10, setter, 9, false);
            state.bound(0x10, binder, 9, false);
            state.bound(0x10, setter, 9, false);
        }
        assert_eq!((1..=4).map(|role| late(&state, role, 0x10)).sum::<u32>(), 0);
        // Every pair out of it is counted under the part that set the block.
        for (n, (setter, binder)) in [(4, 1), (2, 1), (2, 4), (3, 1), (3, 4), (3, 2)].into_iter().enumerate() {
            state.set(0x11, setter, 20 + n as u64, false);
            state.bound(0x11, binder, 20 + n as u64, false);
        }
        assert_eq!([4, 2, 3].map(|role| late(&state, role, 0x11)), [1, 2, 3]);
        // A record of an older set says nothing about this one (the frame's
        // bytes were cleared in between), nor does a block past the table.
        state.set(0x12, 3, 30, false);
        state.bound(0x12, 1, 31, false);
        state.set(64, 2, 31, false);
        state.bound(64, 1, 31, false);
        state.bound(usize::MAX, 1, 31, false);
        assert_eq!((1..=4).map(|role| late(&state, role, 0x12)).sum::<u32>(), 0);
        // Nothing was learned for a wait that nobody asked for.
        assert_eq!(state.bound_now.each_ref().map(|m| m.load(Ordering::Relaxed)), [0, 0]);
    }

    #[test]
    fn block_order_minute_names_the_blocks_once_and_starts_again() {
        let state = BlockOrderState::new();
        assert_eq!(state.minute(BlockOrder::Count), None);
        for epoch in 0..3 {
            state.set(0x2B, 2, epoch, false);
            state.bound(0x2B, 4, epoch, false);
            state.set(0x2F, 4, epoch, false);
            state.bound(0x2F, 2, epoch, false);
        }
        state.set(0x01, 3, 3, false);
        state.bound(0x01, 1, 3, false);
        assert_eq!(
            state.minute(BlockOrder::Count).unwrap(),
            "light split (CMAC_LIGHT_BLOCK_ORDER, Count): the parts set shared blocks 7 times this minute; set before an \
             earlier part of the same frame bound them, by the part that set them: 0x01 (C 1), 0x2b (B 3) (4 since the start)"
        );
        // A minute without split lighting has no line; one in order says so.
        assert_eq!(state.minute(BlockOrder::Count), None);
        state.set(0x2F, 4, 4, false);
        assert_eq!(
            state.minute(BlockOrder::Wait).unwrap(),
            "light split (CMAC_LIGHT_BLOCK_ORDER, Wait): the parts set shared blocks 1 times this minute; set before an \
             earlier part of the same frame bound them, by the part that set them: none (4 since the start)"
        );
        // The waits, when parts wait.
        state.waits[0x2B].store(3600, Ordering::Relaxed);
        state.waits[0x04].store(2, Ordering::Relaxed);
        state.gave_up.store(1, Ordering::Relaxed);
        state.waited_us.store(41_000, Ordering::Relaxed);
        state.longest_us.store(2_000, Ordering::Relaxed);
        let line = state.minute(BlockOrder::Wait).unwrap();
        assert!(
            line.ends_with(
                "none (4 since the start); a later part waited 3602 times for an earlier one to set a block (0x04 2, 0x2b \
                 3600), 41.0 ms in all, 2.00 ms at most, and went on without it after 2 ms 1 times"
            ),
            "{line}"
        );
        assert_eq!(state.minute(BlockOrder::Wait), None);
    }

    /// Until `state` has a part waiting. Fails after five seconds.
    fn wait_until_a_part_waits_for_a_block(state: &BlockOrderState) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.waiters.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "no part waited for its block");
            std::thread::yield_now();
        }
    }

    #[test]
    fn block_order_mask_is_every_block_off_and_skips_only_the_unlisted_blocks_on() {
        use cmac_gpu::amd_speed::registry::{BLOCK_ORDER_ALL, BLOCK_ORDER_DEFAULT_MASK};
        // Off (the default, and every non-AMD card): every block, and the
        // minute line is today's, with nothing skipped.
        let off = BlockOrderState::new();
        assert_eq!(off.mask.load(Ordering::Relaxed), BLOCK_ORDER_ALL);
        off.bound(0x34, 1, 1, true);
        off.next_set();
        let written = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let part = scope.spawn(|| off.in_order(0x34, 2, NO_CAP_IN_A_TEST, || written.load(Ordering::SeqCst)));
            wait_until_a_part_waits_for_a_block(&off);
            written.store(true, Ordering::SeqCst);
            off.wake();
            assert!(finished(part) > 0, "off: 0x34 still waits");
        });
        assert_eq!(off.skipped.each_ref().map(|n| n.load(Ordering::Relaxed)).iter().sum::<u32>(), 0);
        off.set(0x34, 1, 2, false);
        let line = off.minute(BlockOrder::Wait).unwrap();
        assert!(!line.contains("amd.block_order_mask"), "{line}");
        // On (AMD, default list): 0x34 is skipped at once and counted; 0x2b waits.
        let on = BlockOrderState::new();
        on.mask.store(BLOCK_ORDER_DEFAULT_MASK, Ordering::Relaxed);
        on.bound(0x34, 1, 1, true);
        on.bound(0x2B, 1, 1, true);
        on.next_set();
        assert_eq!(on.in_order(0x34, 2, NO_CAP_IN_A_TEST, || false), 0);
        assert_eq!(on.in_order(0x34, 3, NO_CAP_IN_A_TEST, || false), 0);
        assert_eq!(on.skipped[0x34].load(Ordering::Relaxed), 2);
        assert_eq!(on.waits[0x34].load(Ordering::Relaxed), 0);
        assert!(on.in_order(0x2B, 2, std::time::Duration::from_millis(1), || false) > 0);
        assert_eq!(on.waits[0x2B].load(Ordering::Relaxed), 1);
        // Out-of-order sets are still counted for a skipped block.
        on.set(0x34, 2, 2, false);
        on.bound(0x34, 1, 2, false);
        assert_eq!(late(&on, 2, 0x34), 1);
        let line = on.minute(BlockOrder::Wait).unwrap();
        assert!(line.contains("; amd.block_order_mask (0x01, 0x2b, 0x2f): block order: waited "), "{line}");
        assert!(line.ends_with(" ms, skipped by mask 2 (0x34 2), out-of-order sets per block: 0x34 (B 1)"), "{line}");
        assert_eq!(on.skipped[0x34].load(Ordering::Relaxed), 0, "the minute starts the count again");
    }

    #[test]
    fn a_later_part_waits_for_an_earlier_one_to_set_a_block_it_bound_in_the_last_set() {
        let state = BlockOrderState::new();
        let never = || -> bool { panic!("looked at a block that needs no wait") };
        // Nothing learned yet: nobody waits, the first set runs as it always has.
        assert_eq!(state.in_order(0x2B, 2, NO_CAP_IN_A_TEST, never), 0);
        // Part A2 bound 0x2B and Part B bound 0x04 in this set; the next set goes by that.
        state.bound(0x2B, 4, 1, true);
        state.set(0x04, 2, 1, true);
        assert_eq!(state.in_order(0x2B, 2, NO_CAP_IN_A_TEST, never), 0);
        state.next_set();
        // Part A / A2 wait for nobody, no part waits for a block only it binds
        // or one that only a later part bound, and none for a block past the table.
        for (block, role) in [(0x2B, 1), (0x2B, 4), (0x2B, 0), (0x04, 2), (0x05, 2), (0x05, 3), (64, 2), (usize::MAX, 3)] {
            assert_eq!(state.in_order(block, role, NO_CAP_IN_A_TEST, never), 0, "block {block:#x} role {role}");
        }
        // A block already set, or earlier parts already done, costs no wait.
        assert_eq!(state.in_order(0x2B, 2, NO_CAP_IN_A_TEST, || true), 0);
        assert_eq!(state.waits[0x2B].load(Ordering::Relaxed), 0);
        // Part B before 0x2B and Part C before 0x04 (Part B's) and 0x2B wait
        // until the block is set, and are told so by the setter.
        for (block, role) in [(0x2B, 2), (0x04, 3), (0x2B, 3)] {
            let written = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let part = scope.spawn(|| state.in_order(block, role, NO_CAP_IN_A_TEST, || written.load(Ordering::SeqCst)));
                wait_until_a_part_waits_for_a_block(&state);
                // A wake with nothing new leaves it waiting.
                state.wake();
                std::thread::sleep(std::time::Duration::from_millis(5));
                assert!(!part.is_finished());
                written.store(true, Ordering::SeqCst);
                state.wake();
                assert!(finished(part) > 0, "block {block:#x} role {role}");
            });
        }
        assert_eq!(state.waits[0x2B].load(Ordering::Relaxed), 2);
        assert_eq!(state.waits[0x04].load(Ordering::Relaxed), 1);
        assert_eq!(state.gave_up.load(Ordering::Relaxed), 0);
        assert_eq!(state.waiters.load(Ordering::SeqCst), 0);
        assert!(state.longest_us.load(Ordering::Relaxed) >= 5_000);
        // A set in which the earlier parts bound nothing is forgotten by the one after.
        state.next_set();
        assert_eq!(state.in_order(0x2B, 2, NO_CAP_IN_A_TEST, never), 0);
    }

    #[test]
    fn the_wait_for_a_block_ends_at_its_cap_and_without_a_wake() {
        let state = BlockOrderState::new();
        state.bound(0x2B, 1, 1, true);
        state.next_set();
        let cap = std::time::Duration::from_millis(20);
        // The earlier part never sets it and nobody wakes: the cap alone ends the wait.
        let began = std::time::Instant::now();
        let waited = state.in_order(0x2B, 2, cap, || false);
        assert!(began.elapsed() >= cap);
        assert!(waited >= cap.as_micros() as u64);
        assert_eq!(state.gave_up.load(Ordering::Relaxed), 1);
        assert_eq!(state.waits[0x2B].load(Ordering::Relaxed), 1);
        assert_eq!(state.waiters.load(Ordering::SeqCst), 0);
        assert_eq!(state.longest_us.load(Ordering::Relaxed), waited);
    }

    /// `BLOCK_ORDER_ARMED` back to nothing when a test that armed it ends.
    struct DisarmsBlockOrder;

    impl Drop for DisarmsBlockOrder {
        fn drop(&mut self) {
            BLOCK_ORDER_ARMED.store(0, Ordering::Release);
        }
    }

    #[test]
    fn the_parts_done_signals_and_a_new_set_end_the_wait_for_a_block() {
        let _guard = LIGHT_SPLIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let _disarm = DisarmsBlockOrder;
        BLOCK_ORDER_ARMED.store(2, Ordering::Release);
        const BLOCK: usize = 0x3D;
        let learned = || {
            BLOCK_ORDER.bound_last[0].fetch_or(1 << BLOCK, Ordering::Relaxed);
            BLOCK_ORDER.bound_last[1].fetch_or(1 << BLOCK, Ordering::Relaxed);
        };
        let waits =
            |role: u8, epoch: u64| as_light_part(role, epoch, || block_in_order_for(BLOCK, || false, NO_CAP_IN_A_TEST));
        // A four-way set: Part B waits for Part A1 and Part A2, Part C for Part B as well.
        for role in [2u8, 3] {
            let epoch = light_sync_reset_with(true, false);
            learned();
            assert!(!earlier_parts_done(role));
            std::thread::scope(|scope| {
                let _ends = EndsLightWaits;
                let part = scope.spawn(move || {
                    waits(role, epoch);
                    if role == 2 { TLS_B_BLOCKED_US.get() } else { TLS_C_BLOCKED_US.get() }
                });
                wait_until_a_part_waits_for_a_block(&BLOCK_ORDER);
                light_signal_part_a_done();
                std::thread::sleep(std::time::Duration::from_millis(3));
                assert!(!part.is_finished(), "role {role} went on with Part A1 still in the title");
                if role == 3 {
                    light_signal_part_a1_done();
                    std::thread::sleep(std::time::Duration::from_millis(3));
                    assert!(!part.is_finished(), "Part C went on with Part B still in the title");
                    light_signal_part_b_done();
                } else {
                    light_signal_part_a1_done();
                }
                // Its wait is kept out of the part's own time.
                assert!(finished(part) >= 3_000, "role {role}");
                assert!(earlier_parts_done(role));
            });
        }
        // A wait left over from a set that is gone ends with the new set.
        let epoch = light_sync_reset_with(false, false);
        learned();
        std::thread::scope(|scope| {
            let _ends = EndsLightWaits;
            let part = scope.spawn(move || waits(2, epoch));
            wait_until_a_part_waits_for_a_block(&BLOCK_ORDER);
            light_sync_reset_with(false, false);
            finished(part);
        });
        // Part A / A2 and a thread that is no part do not wait, nor does a part of a set long gone.
        let epoch = light_sync_reset_with(false, false);
        learned();
        for role in [1u8, 4, 0] {
            as_light_part(role, epoch, || block_in_order(BLOCK, || panic!("role {role} looked at the block")));
        }
        let waited = BLOCK_ORDER.waits[BLOCK].load(Ordering::Relaxed);
        as_light_part(2, epoch.wrapping_sub(1), || block_in_order_for(BLOCK, || false, NO_CAP_IN_A_TEST));
        assert_eq!(BLOCK_ORDER.waits[BLOCK].load(Ordering::Relaxed), waited);
        assert_eq!(BLOCK_ORDER.gave_up.swap(0, Ordering::Relaxed), 0);
        BLOCK_ORDER.waits[BLOCK].store(0, Ordering::Relaxed);
        BLOCK_ORDER.waited_us.store(0, Ordering::Relaxed);
        BLOCK_ORDER.longest_us.store(0, Ordering::Relaxed);
        BLOCK_ORDER.bound_last[0].store(0, Ordering::Relaxed);
        BLOCK_ORDER.bound_last[1].store(0, Ordering::Relaxed);
        light_sync_reset(false);
    }

    #[test]
    fn a_mismatch_at_the_reflection_site_leaves_every_site_of_its_group_as_it_was() {
        // The group's sites as the title has them, moved to the start of a
        // buffer that stands for the image.
        let at = |site: CallSitePatch, rva: usize| CallSitePatch { rva, ..site };
        let (before, reflection) = (at(SITE_LIGHT_49B, 0x20), at(SITE_LIGHT_62EB, 0x40));
        let after = at(SITE_LIGHT_4E, 0x60);
        let mut image = vec![0xCCu8; 0x100];
        for site in [before, reflection, after] {
            image[site.rva..site.rva + 5].copy_from_slice(&site.expected);
        }
        // Another build's bytes at 0x15b62eb: one byte of the call's target differs.
        image[reflection.rva + 2] ^= 0x01;
        let untouched = image.clone();
        let hooks = [
            (before, SiteHook::Call(light_at_49b as *const () as usize)),
            (reflection, SiteHook::Call(light_at_62eb as *const () as usize)),
            (after, SiteHook::Call(light_at_4e as *const () as usize)),
        ];
        // SAFETY: `image` covers every site, and the check fails before any write.
        let err = unsafe { install_sites(image.as_ptr() as usize, &hooks) }.unwrap_err();
        assert!(err.contains("light_at_62eb"), "{err}");
        assert!(err.contains("0x40"), "{err}");
        // Not the site before it either: the group is placed whole or not at all.
        assert_eq!(image, untouched);
    }

    #[test]
    fn p11_split_tracks_exact_source_instance_and_waits_for_drain() {
        let base = 0x20_0000_0000usize;
        let p11_fn = base + 0x0125_8AD0;
        let others: Vec<_> = (0..3).map(|n| fake_phase(0, base + 0x100 * n, 50 + n as u32)).collect();
        let first = fake_phase(0, p11_fn, 0x0B);
        let dup = fake_phase(0, p11_fn, 0x0B);
        let at = |p: &RenderPhase| std::ptr::from_ref(p) as usize;
        let ring = [at(&others[0]), at(&first), at(&others[1]), at(&dup), at(&others[2])];

        let list = FakeList::new(&ring);
        assert!(inject_p11_split(list.addr(), base));
        assert_eq!(list.ring(), [ring[0], ring[1], P11_B_PHASE.addr(), ring[2], ring[3], ring[4]]);
        assert_eq!(P11_SRC_PHASE.load(Ordering::Acquire), at(&first));
        assert_eq!(P11_IN_FLIGHT.load(Ordering::Acquire), P11_PART_A | P11_PART_B);

        assert_eq!(classify_exec_phase(at(&dup), 0x0125_8AD0, 0x0B).p11, 3);
        assert_eq!(classify_exec_phase(at(&first), 0x0125_8AD0, 0x0B).p11, 1);
        assert_eq!(classify_exec_phase(at(&first), 0x0125_8AD0, 0x0B).p11, 3);
        assert_eq!(classify_exec_phase(P11_B_PHASE.addr(), 0, 0x0B).p11, 2);

        // P11 Part B still in flight: no reuse of `P11_B_PHASE` this frame.
        release_split_part(&P11_IN_FLIGHT, P11_PART_A);
        let next = FakeList::new(&ring);
        assert!(!inject_p11_split(next.addr(), base));
        assert_eq!(next.ring(), ring);

        release_split_part(&P11_IN_FLIGHT, P11_PART_B);
        assert!(inject_p11_split(next.addr(), base));
        assert!(take_split_source(&P11_SRC_PHASE, at(&first)));
        P11_IN_FLIGHT.store(0, Ordering::Release);
    }

    // Stands in for a title function whose `call cmac_light_at_5120_target`
    // was replaced by a `jmp` to the split stub (`SiteHook::Jump`): the stub
    // must make the call itself, with the arguments and stack of the call
    // site, and come back to the instruction after it with the result.
    std::arch::global_asm!(
        "
        .globl cmac_test_site_5120
    cmac_test_site_5120:
        push rbx
        sub rsp, 0x20
        mov rbx, rsp
        jmp cmac_light_at_5120
        .globl cmac_test_resume_5120
    cmac_test_resume_5120:
        cmp rbx, rsp
        jne 2f
        add rsp, 0x20
        pop rbx
        ret
    2:
        ud2
        "
    );

    unsafe extern "C" {
        fn cmac_test_site_5120(a: u64, b: u64) -> u64;
        fn cmac_test_resume_5120();
    }

    extern "C" fn fake_5120_callee(a: u64, b: u64) -> u64 {
        a.wrapping_mul(3) ^ b
    }

    #[test]
    fn jumped_split_stub_makes_the_original_call_and_resumes_after_the_site() {
        LIGHT_5120_TARGET.store(fake_5120_callee as *const () as usize, Ordering::Release);
        LIGHT_5120_RESUME.store(cmac_test_resume_5120 as *const () as usize, Ordering::Release);
        assert_eq!(TLS_LIGHT_TIER.with(Cell::get), 0);
        for (a, b) in [(1u64, 2u64), (0xDEAD_BEEF, 0x1234_5678_9ABC), (u64::MAX, 7)] {
            // SAFETY: the stub passes through (no split tier on this thread).
            assert_eq!(unsafe { cmac_test_site_5120(a, b) }, a.wrapping_mul(3) ^ b);
        }
    }

    #[test]
    fn three_way_sync_defaults_to_past46_and_honors_overrides() {
        assert_eq!(parse_three_way_sync(None), ThreeWaySync::Past46);
        assert_eq!(parse_three_way_sync(Some("garbage")), ThreeWaySync::Past46);
        assert_eq!(parse_three_way_sync(Some("none")), ThreeWaySync::None);
        assert_eq!(parse_three_way_sync(Some("0")), ThreeWaySync::None);
        assert_eq!(parse_three_way_sync(Some(" OFF ")), ThreeWaySync::None);
        assert_eq!(parse_three_way_sync(Some("past46")), ThreeWaySync::Past46);
        assert_eq!(parse_three_way_sync(Some("46")), ThreeWaySync::Past46);
        assert_eq!(parse_three_way_sync(Some("past47")), ThreeWaySync::Past47);
        assert_eq!(parse_three_way_sync(Some("47")), ThreeWaySync::Past47);
        assert_eq!(parse_three_way_sync(Some("full")), ThreeWaySync::Full);
        assert_eq!(parse_three_way_sync(Some(" ALL ")), ThreeWaySync::Full);
    }

    #[test]
    fn producer_ordering_places_producer_before_all_waiting_consumers() {
        let mut tasks = [13, 27, 22, 12, 93];
        order_lighting_producer_before(&mut tasks, 12, &[22, 27]);
        assert_eq!(tasks, [13, 12, 22, 27, 93]);

        let mut tasks = [13, 22, 17, 27, 12];
        order_lighting_producer_before(&mut tasks, 12, &[22, 27]);
        assert_eq!(tasks, [13, 12, 17, 27, 22]);

        let mut tasks = [13, 12, 22, 27];
        order_lighting_producer_before(&mut tasks, 12, &[22, 27]);
        assert_eq!(tasks, [13, 12, 22, 27]);

        assert!(lighting_producer_priority_active(true, true, ThreeWaySync::Past46, false));
        assert!(lighting_producer_priority_active(true, false, ThreeWaySync::Past46, false));
        assert!(!lighting_producer_priority_active(true, true, ThreeWaySync::None, false));
        assert!(lighting_producer_priority_active(true, true, ThreeWaySync::None, true));
        assert!(!lighting_producer_priority_active(false, false, ThreeWaySync::Past46, true));
    }

    #[test]
    fn read_light_a2_dil_matches_retail_conjunction_and_null_safety() {
        let null_slot: usize = 0;
        // SAFETY: `null_slot` is a live readable `usize` holding 0.
        assert_eq!(unsafe { read_light_a2_dil(&raw const null_slot) }, 0);

        let mut obj = vec![0u64; 0x260 / 8];
        let slot: usize = obj.as_ptr() as usize;
        // SAFETY: `slot` points to `obj`, which covers `+0x08..+0x250`.
        assert_eq!(unsafe { read_light_a2_dil(&raw const slot) }, 0);

        obj[0x248 / 8] = 0x1234;
        // SAFETY: as above.
        assert_eq!(unsafe { read_light_a2_dil(&raw const slot) }, 0);

        obj[0x248 / 8] = 0;
        obj[1] = 1; // +0x08 low u32 = 1
        // SAFETY: as above.
        assert_eq!(unsafe { read_light_a2_dil(&raw const slot) }, 0);

        obj[0x248 / 8] = 0x1234;
        // SAFETY: as above.
        assert_eq!(unsafe { read_light_a2_dil(&raw const slot) }, 1);
    }

    #[test]
    fn clear_p11_rt_active_flag_matches_end_render_targets() {
        // SAFETY: 0 is explicitly ignored.
        unsafe { clear_p11_rt_active_flag(0) };

        let mut gctx = vec![0u8; GCTX_RT_ACTIVE_OFFSET + 8];
        let addr = gctx.as_mut_ptr() as usize;
        gctx[GCTX_RT_ACTIVE_OFFSET] = 1;
        // SAFETY: `gctx` covers `GCTX_RT_ACTIVE_OFFSET`.
        unsafe { clear_p11_rt_active_flag(addr) };
        assert_eq!(gctx[GCTX_RT_ACTIVE_OFFSET], 0);

        // Matches retail `cmp byte ptr [rcx + 0x1237c], 1; jne`: non-1 values are untouched.
        gctx[GCTX_RT_ACTIVE_OFFSET] = 2;
        // SAFETY: as above.
        unsafe { clear_p11_rt_active_flag(addr) };
        assert_eq!(gctx[GCTX_RT_ACTIVE_OFFSET], 2);
    }

    std::arch::global_asm!(
        "
        .globl cmac_test_site_vp
    cmac_test_site_vp:
        push rbx
        push rsi
        push rdi
        sub rsp, 0xa0
        mov rbx, rsp
        mov rsi, rdx
        mov [rsp + 0x98], rcx
        call cmac_light_vp
        cmp rbx, rsp
        jne 2f
        mov rdx, [rsp + 0x98]
        mov [rsi], rdx
        add rsp, 0xa0
        pop rdi
        pop rsi
        pop rbx
        ret
    2:
        ud2

        .globl cmac_test_site_3f
    cmac_test_site_3f:
        push rbp
        push rbx
        push rdi
        push rsi
        sub rsp, 0x28
        mov rbp, rsp
        mov rbx, 0x0000123456789A55
        mov rdi, r8
        mov rsi, r9
        jmp cmac_light_at_3f
        .globl cmac_test_resume_3f
    cmac_test_resume_3f:
        cmp rbp, rsp
        jne 2f
        mov [rsi], rdi
        add rsp, 0x28
        pop rsi
        pop rdi
        pop rbx
        pop rbp
        ret
    2:
        ud2
        "
    );

    unsafe extern "C" {
        fn cmac_test_site_vp(orig_vp: usize, out_saved_slot: *mut usize) -> usize;
        fn cmac_test_site_3f(a: u64, b: u64, init_rdi: usize, out_rdi: *mut usize) -> u64;
        fn cmac_test_resume_3f();
    }

    extern "system" fn fake_set_vp(vp: usize) -> usize {
        vp
    }

    #[test]
    fn light_vp_stub_isolates_split_roles_and_updates_caller_slot() {
        LIGHT_SET_VP_TARGET.store(fake_set_vp as *const () as usize, Ordering::Release);
        let mut orig = [0u8; LIGHT_VIEWPORT_SIZE];
        for (i, b) in orig.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37)) ^ 0xA5) as u8;
        }
        let orig_ptr = orig.as_ptr() as usize;

        // Unsplit passthrough (`TLS_LIGHT_ROLE == 0`): keeps `orig_ptr` and caller slot intact.
        TLS_LIGHT_ROLE.with(|c| c.set(0));
        let mut saved_slot = 0usize;
        // SAFETY: `orig` is `LIGHT_VIEWPORT_SIZE` bytes and `saved_slot` is writable.
        let passed = unsafe { cmac_test_site_vp(orig_ptr, &raw mut saved_slot) };
        assert_eq!(passed, orig_ptr);
        assert_eq!(saved_slot, orig_ptr);

        // Each split role `1..=4` gets its own 64-byte-aligned private copy, updates `[rsp+0x98]`,
        // and mutating one role's copy never affects `orig` or any other role.
        let mut role_ptrs = [0usize; LIGHT_VIEWPORT_SLOTS];
        for role in 1..=(LIGHT_VIEWPORT_SLOTS as u8) {
            TLS_LIGHT_ROLE.with(|c| c.set(role));
            let mut slot = 0usize;
            // SAFETY: as above.
            let vp = unsafe { cmac_test_site_vp(orig_ptr, &raw mut slot) };
            assert_ne!(vp, orig_ptr);
            assert_eq!(slot, vp, "caller [rsp + 0x98] must mirror role {role}'s private viewport");
            assert_eq!(vp % 64, 0, "private viewport must stay 64-byte aligned for SIMD");
            // SAFETY: `vp` points to `LIGHT_VIEWPORTS[role - 1]` (`LIGHT_VIEWPORT_SIZE` bytes).
            let copied = unsafe { std::slice::from_raw_parts(vp as *const u8, LIGHT_VIEWPORT_SIZE) };
            assert_eq!(copied, &orig[..]);
            // Mutate this role's private copy to verify isolation.
            // SAFETY: exclusive test access to `LIGHT_VIEWPORTS[role - 1]`.
            unsafe { *(vp as *mut u8) = role };
            role_ptrs[(role - 1) as usize] = vp;
        }
        TLS_LIGHT_ROLE.with(|c| c.set(0));

        // Source viewport untouched, all 4 private viewports disjoint and retained their distinct mutations.
        assert_eq!(orig[0], 0xA5);
        for i in 0..LIGHT_VIEWPORT_SLOTS {
            // SAFETY: `role_ptrs[i]` is `LIGHT_VIEWPORTS[i]`.
            assert_eq!(unsafe { *(role_ptrs[i] as *const u8) }, (i + 1) as u8);
            for j in (i + 1)..LIGHT_VIEWPORT_SLOTS {
                assert!(
                    role_ptrs[i].abs_diff(role_ptrs[j]) >= LIGHT_VIEWPORT_SIZE,
                    "role viewports {i} and {j} overlap",
                );
            }
        }
    }

    #[test]
    fn light_3f_stub_handles_passthrough_and_split_role_rdi_redirects() {
        const FAKE_THIS_PTR: usize = 0x0000_1234_5678_9A55;
        LIGHT_MARKER_TARGET.store(fake_5120_callee as *const () as usize, Ordering::Release);
        LIGHT_3F_RESUME.store(cmac_test_resume_3f as *const () as usize, Ordering::Release);
        TEST_3F_REDIRECT.store(0, Ordering::Release);
        TLS_LIGHT_ROLE.with(|c| c.set(0));

        // Unsplit passthrough (`role == 0`): preserves `rdi` and forwards args.
        let sentinel_rdi = 0x1357_9BDF_2468_ACE0usize;
        let mut after_rdi = 0usize;
        // SAFETY: passthrough forwards to `fake_5120_callee` and resumes at `cmac_test_resume_3f`.
        let got = unsafe { cmac_test_site_3f(0x1122, 0x3344, sentinel_rdi, &raw mut after_rdi) };
        assert_eq!(got, 0x1122u64.wrapping_mul(3) ^ 0x3344);
        assert_eq!(after_rdi, sentinel_rdi);

        // Redirect path (`cmac_light_at_3f` -> `mov rdi, r10; jmp rax`): Part A2 (`role == 4`)
        // receives the evaluated `dil` boolean (not `this_ptr`), while Parts B/C receive `this_ptr`.
        let mut obj = vec![0u64; 0x260 / 8];
        let slot: usize = obj.as_ptr() as usize;
        TEST_A2_STATE_SLOT.store((&raw const slot) as usize, Ordering::Release);
        TEST_3F_REDIRECT.store(cmac_test_resume_3f as *const () as usize, Ordering::Release);

        TLS_LIGHT_ROLE.with(|c| c.set(4));
        // SAFETY: redirect jumps to `cmac_test_resume_3f`, storing the redirected `rdi`.
        unsafe { cmac_test_site_3f(0, 0, sentinel_rdi, &raw mut after_rdi) };
        assert_eq!(after_rdi, 0, "Part A2 redirect must load dil=0, not this_ptr");

        obj[0x248 / 8] = 0x1234;
        obj[1] = 1;
        // SAFETY: as above.
        unsafe { cmac_test_site_3f(0, 0, sentinel_rdi, &raw mut after_rdi) };
        assert_eq!(after_rdi, 1, "Part A2 redirect must load dil=1, not this_ptr");

        for role in [2u8, 3u8] {
            TLS_LIGHT_ROLE.with(|c| c.set(role));
            // SAFETY: as above.
            unsafe { cmac_test_site_3f(0, 0, sentinel_rdi, &raw mut after_rdi) };
            assert_eq!(after_rdi, FAKE_THIS_PTR, "role {role} redirect must load rdi = this_ptr");
        }

        TLS_LIGHT_ROLE.with(|c| c.set(0));
        TEST_3F_REDIRECT.store(0, Ordering::Release);
        TEST_A2_STATE_SLOT.store(0, Ordering::Release);
    }
}
