//! Reads of title memory in place, without a call into the system (x86_64
//! builds), where we know the pages are readable before touching them.
//!
//! A refresh reads title memory through the kernel
//! (`crate::host::copy_mapped`, `ReadProcessMemory` of our own process) so
//! that a page that is not there (the runtime remapping it, a streamed
//! texture's missing mips) makes the read fail instead of faulting. That is
//! a system call per range: 19,592 a frame in the refresh phase of one run,
//! 75.9 ms with their bytes, and under Wine each one also takes the lock
//! over the process's memory map.
//!
//! Here the bytes are copied by an unrolled SSE2 leaf routine up to 1 KiB
//! (LarpCity #4774; `CMAC_SAFECOPY_SMALL`), above that by vodka's AVX2
//! routine (`CMAC_SAFECOPY_AVX2`) or one `rep movsb`, only where the source is
//! known readable from our own notes, decided before the copy
//! (`crate::watch::read_only_why`): every 64 KiB block of the range is
//! view memory we made read-only ourselves and the runtime has not remapped
//! since, and the copy runs while the runtime cannot remap it
//! (`crate::watch::title_memory_reading_now`). Only into memory of ours
//! (`crate::host::read_to`). Anything else (write-watched heaps, whose
//! protection is the title's; blocks open for writing; memory that is no
//! title memory, such as the thread stack beside title memory that one run
//! read through its guard page) goes through the kernel, as before.
//!
//! Two kinds of memory are read in place with the guards not asked:
//! - a range that lies whole in one of the title's heaps committed at their
//!   reservation, the write-combined heap and the coherent heaps
//!   (`crate::regions::in_committed_heap`), with nothing asked at all: the
//!   title makes each with one call that reserves and commits it readable
//!   and writable, the runtime answers the call with plain committed memory
//!   and maps no view into it (`cmac_hle`, `XMemVirtualAlloc`), the
//!   title has no call that changes a protection, and it frees them only as
//!   it ends. Buffer objects' and taken buffers' bytes are read from them
//!   at every close of a lock;
//! - a range that views the runtime mapped show whole
//!   (`crate::titleviews::shown`), asked while the mapping holds still, for
//!   every reader ([`read`] says why such a view is readable).
//!
//! A vectored handler stays as a backstop: an access violation or in-page
//! error within a copy routine's load/store range sends the thread to the
//! failure return, and the kernel then reads the range. The reads above
//! expect none; one reader relies on it ([`copy_known`] of memory that
//! may be gone). Guard pages and stack overflows are not taken.

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".section .text,\"xr\"",
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774 (8c61cff6,
    // shreezzz): a leaf SSE2 forward copy for reads in place of up to
    // 1 KiB (64-byte then 16-byte moves, then 8/4/2/1-byte tails), with no
    // `rep` start-up and no saved registers. Every instruction from
    // `cmac_read_in_place_small_start` to `cmac_read_in_place_small_end`
    // may fault on the source; the handler sends such a fault to
    // `cmac_read_in_place_small_fault` (2026-12-11, round 6 upstream sync).
    ".p2align 4",
    ".globl cmac_read_in_place_small",
    ".def cmac_read_in_place_small; .scl 2; .type 32; .endef",
    ".seh_proc cmac_read_in_place_small",
    "cmac_read_in_place_small:",
    ".seh_endprologue",
    ".globl cmac_read_in_place_small_start",
    "cmac_read_in_place_small_start:",
    "cmp r8, 64",
    "jb 2f",
    "1:",
    "movdqu xmm0, xmmword ptr [rdx]",
    "movdqu xmm1, xmmword ptr [rdx + 16]",
    "movdqu xmm2, xmmword ptr [rdx + 32]",
    "movdqu xmm3, xmmword ptr [rdx + 48]",
    "movdqu xmmword ptr [rcx], xmm0",
    "movdqu xmmword ptr [rcx + 16], xmm1",
    "movdqu xmmword ptr [rcx + 32], xmm2",
    "movdqu xmmword ptr [rcx + 48], xmm3",
    "add rdx, 64",
    "add rcx, 64",
    "sub r8, 64",
    "cmp r8, 64",
    "jae 1b",
    "2:",
    "cmp r8, 16",
    "jb 4f",
    "3:",
    "movdqu xmm0, xmmword ptr [rdx]",
    "movdqu xmmword ptr [rcx], xmm0",
    "add rdx, 16",
    "add rcx, 16",
    "sub r8, 16",
    "cmp r8, 16",
    "jae 3b",
    "4:",
    "test r8, r8",
    "jz 8f",
    "test r8, 8",
    "jz 5f",
    "mov rax, qword ptr [rdx]",
    "mov qword ptr [rcx], rax",
    "add rdx, 8",
    "add rcx, 8",
    "5:",
    "test r8, 4",
    "jz 6f",
    "mov eax, dword ptr [rdx]",
    "mov dword ptr [rcx], eax",
    "add rdx, 4",
    "add rcx, 4",
    "6:",
    "test r8, 2",
    "jz 7f",
    "movzx eax, word ptr [rdx]",
    "mov word ptr [rcx], ax",
    "add rdx, 2",
    "add rcx, 2",
    "7:",
    "test r8, 1",
    "jz 8f",
    "mov al, byte ptr [rdx]",
    "mov byte ptr [rcx], al",
    "8:",
    ".globl cmac_read_in_place_small_end",
    "cmac_read_in_place_small_end:",
    "xor eax, eax",
    "ret",
    ".globl cmac_read_in_place_small_fault",
    "cmac_read_in_place_small_fault:",
    "mov eax, 1",
    "ret",
    ".seh_endproc",
    ".p2align 4",
    ".globl cmac_read_in_place",
    ".def cmac_read_in_place; .scl 2; .type 32; .endef",
    ".seh_proc cmac_read_in_place",
    "cmac_read_in_place:",
    "push rdi",
    ".seh_pushreg rdi",
    "push rsi",
    ".seh_pushreg rsi",
    ".seh_endprologue",
    "mov rdi, rcx",
    "mov rsi, rdx",
    "mov rcx, r8",
    ".globl cmac_read_in_place_at",
    "cmac_read_in_place_at:",
    "rep movsb",
    "xor eax, eax",
    "pop rsi",
    "pop rdi",
    "ret",
    ".globl cmac_read_in_place_fault",
    "cmac_read_in_place_fault:",
    "mov eax, 1",
    "pop rsi",
    "pop rdi",
    "ret",
    ".seh_endproc",
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: the
    // same read as above with 128-byte unrolled AVX2 moves (four 32-byte
    // loads, then four stores), then 32-byte moves, then `rep movsq` and
    // `rep movsb` for the last 31 bytes. Every instruction from
    // `cmac_read_in_place_avx2_at` to `cmac_read_in_place_avx2_end` may
    // fault on the source; the handler sends such a fault to
    // `cmac_read_in_place_avx2_fault`, which clears the upper vector halves
    // as the normal return does. `CMAC_SAFECOPY_AVX2` (2026-12-10).
    ".p2align 4",
    ".globl cmac_read_in_place_avx2",
    ".def cmac_read_in_place_avx2; .scl 2; .type 32; .endef",
    ".seh_proc cmac_read_in_place_avx2",
    "cmac_read_in_place_avx2:",
    "push rdi",
    ".seh_pushreg rdi",
    "push rsi",
    ".seh_pushreg rsi",
    ".seh_endprologue",
    "mov rdi, rcx",
    "mov rsi, rdx",
    "mov rcx, r8",
    "shr rcx, 7",
    "jz 3f",
    ".globl cmac_read_in_place_avx2_at",
    "cmac_read_in_place_avx2_at:",
    "4:",
    "vmovdqu ymm0, ymmword ptr [rsi]",
    "vmovdqu ymm1, ymmword ptr [rsi + 32]",
    "vmovdqu ymm2, ymmword ptr [rsi + 64]",
    "vmovdqu ymm3, ymmword ptr [rsi + 96]",
    "vmovdqu ymmword ptr [rdi], ymm0",
    "vmovdqu ymmword ptr [rdi + 32], ymm1",
    "vmovdqu ymmword ptr [rdi + 64], ymm2",
    "vmovdqu ymmword ptr [rdi + 96], ymm3",
    "add rsi, 128",
    "add rdi, 128",
    "dec rcx",
    "jnz 4b",
    "3:",
    "mov rcx, r8",
    "and rcx, 127",
    "shr rcx, 5",
    "jz 5f",
    "1:",
    "vmovdqu ymm0, ymmword ptr [rsi]",
    "vmovdqu ymmword ptr [rdi], ymm0",
    "add rsi, 32",
    "add rdi, 32",
    "dec rcx",
    "jnz 1b",
    "5:",
    "vzeroupper",
    "mov rcx, r8",
    "and rcx, 31",
    "shr rcx, 3",
    "rep movsq",
    "mov rcx, r8",
    "and rcx, 7",
    "rep movsb",
    ".globl cmac_read_in_place_avx2_end",
    "cmac_read_in_place_avx2_end:",
    "xor eax, eax",
    "pop rsi",
    "pop rdi",
    "ret",
    ".globl cmac_read_in_place_avx2_fault",
    "cmac_read_in_place_avx2_fault:",
    "vzeroupper",
    "mov eax, 1",
    "pop rsi",
    "pop rdi",
    "ret",
    ".seh_endproc",
);

// From vodka 0.8.0 (skuza-oss/vodka, GPL-3.0-or-later) 7ce22e1 / 5be1e92:
// the AVX2 read with two 128-byte halves per loop turn (prefetching the
// next 256 bytes only while they lie in the source), then one 128, 64 and
// 32-byte step each as the length's bits ask, then the last 1-31 bytes as
// one 32-byte move that backs into bytes already copied (the entry is 64
// bytes or more, so it stays inside the range). The Windows x64 arguments
// stay in volatile registers, so there is no prologue to undo on a fault:
// every instruction from `cmac_read_in_place_avx2w` to
// `cmac_read_in_place_avx2w_end` may fault on the source, and the handler
// sends such a fault to `cmac_read_in_place_avx2w_fault`.
// `CMAC_SAFECOPY_AVX2_256` (2026-12-19).
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".p2align 4",
    ".globl cmac_read_in_place_avx2w",
    ".def cmac_read_in_place_avx2w; .scl 2; .type 32; .endef",
    ".seh_proc cmac_read_in_place_avx2w",
    "cmac_read_in_place_avx2w:",
    ".seh_endprologue",
    // (A label, not the function's address: an incremental link may give
    // that as a jump stub.)
    ".globl cmac_read_in_place_avx2w_start",
    "cmac_read_in_place_avx2w_start:",
    "cmp r8, 256",
    "jb 3f",
    "2:",
    "cmp r8, 512",
    "jb 8f",
    "prefetcht0 [rdx + 256]",
    "prefetcht0 [rdx + 384]",
    "8:",
    "vmovdqu ymm0, [rdx]",
    "vmovdqu ymm1, [rdx + 32]",
    "vmovdqu ymm2, [rdx + 64]",
    "vmovdqu ymm3, [rdx + 96]",
    "vmovdqu [rcx], ymm0",
    "vmovdqu [rcx + 32], ymm1",
    "vmovdqu [rcx + 64], ymm2",
    "vmovdqu [rcx + 96], ymm3",
    "vmovdqu ymm0, [rdx + 128]",
    "vmovdqu ymm1, [rdx + 160]",
    "vmovdqu ymm2, [rdx + 192]",
    "vmovdqu ymm3, [rdx + 224]",
    "vmovdqu [rcx + 128], ymm0",
    "vmovdqu [rcx + 160], ymm1",
    "vmovdqu [rcx + 192], ymm2",
    "vmovdqu [rcx + 224], ymm3",
    "add rdx, 256",
    "add rcx, 256",
    "sub r8, 256",
    "cmp r8, 256",
    "jae 2b",
    "test r8, r8",
    "jz 6f",
    "3:",
    "test r8b, 128",
    "jz 4f",
    "vmovdqu ymm0, [rdx]",
    "vmovdqu ymm1, [rdx + 32]",
    "vmovdqu ymm2, [rdx + 64]",
    "vmovdqu ymm3, [rdx + 96]",
    "vmovdqu [rcx], ymm0",
    "vmovdqu [rcx + 32], ymm1",
    "vmovdqu [rcx + 64], ymm2",
    "vmovdqu [rcx + 96], ymm3",
    "add rdx, 128",
    "add rcx, 128",
    "4:",
    "test r8b, 64",
    "jz 5f",
    "vmovdqu ymm0, [rdx]",
    "vmovdqu ymm1, [rdx + 32]",
    "vmovdqu [rcx], ymm0",
    "vmovdqu [rcx + 32], ymm1",
    "add rdx, 64",
    "add rcx, 64",
    "5:",
    "test r8b, 32",
    "jz 7f",
    "vmovdqu ymm0, [rdx]",
    "vmovdqu [rcx], ymm0",
    "add rdx, 32",
    "add rcx, 32",
    "7:",
    "and r8, 31",
    "jz 6f",
    "vmovdqu ymm0, [rdx + r8 - 32]",
    "vmovdqu [rcx + r8 - 32], ymm0",
    "6:",
    "vzeroupper",
    "xor eax, eax",
    "ret",
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 304bc04,
    // `safecopy.rs`: another entry for long reads, for 256 bytes or more only,
    // in the same leaf and in the range the handler answers for. The pointers
    // sit half a block on, so every displacement fits a signed byte; no
    // software prefetch, one branch a block; the same loads and stores in the
    // same order, and the tail and both ways out are the ones above.
    // `CMAC_SAFECOPY_COMPACT` (2026-12-22).
    ".p2align 4",
    ".globl cmac_read_in_place_avx2c",
    ".def cmac_read_in_place_avx2c; .scl 2; .type 32; .endef",
    "cmac_read_in_place_avx2c:",
    "sub r8, 256",
    "lea rdx, [rdx + 128]",
    "lea rcx, [rcx + 128]",
    "9:",
    "vmovdqu ymm0, [rdx - 128]",
    "vmovdqu ymm1, [rdx - 96]",
    "vmovdqu ymm2, [rdx - 64]",
    "vmovdqu ymm3, [rdx - 32]",
    "vmovdqu [rcx - 128], ymm0",
    "vmovdqu [rcx - 96], ymm1",
    "vmovdqu [rcx - 64], ymm2",
    "vmovdqu [rcx - 32], ymm3",
    "vmovdqu ymm0, [rdx]",
    "vmovdqu ymm1, [rdx + 32]",
    "vmovdqu ymm2, [rdx + 64]",
    "vmovdqu ymm3, [rdx + 96]",
    "vmovdqu [rcx], ymm0",
    "vmovdqu [rcx + 32], ymm1",
    "vmovdqu [rcx + 64], ymm2",
    "vmovdqu [rcx + 96], ymm3",
    "add rdx, 256",
    "add rcx, 256",
    "sub r8, 256",
    "jae 9b",
    "add rdx, -128",
    "add rcx, -128",
    "add r8, 256",
    "jz 6b",
    "jmp 3b",
    ".globl cmac_read_in_place_avx2w_end",
    "cmac_read_in_place_avx2w_end:",
    ".globl cmac_read_in_place_avx2w_fault",
    "cmac_read_in_place_avx2w_fault:",
    "vzeroupper",
    "mov eax, 1",
    "ret",
    ".seh_endproc",
);

/// From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774 (8c61cff6, shreezzz):
/// up to 1 KiB, the SSE2 leaf routine avoids `rep movsb` start-up and
/// callee-saved register push/pop overhead across alignments; above 1 KiB,
/// vodka's AVX2 routine or `rep movsb` (2026-12-11, round 6 upstream sync).
#[cfg(target_arch = "x86_64")]
const SMALL_COPY_MAX: usize = 1024;

#[cfg(target_arch = "x86_64")]
unsafe extern "C" {
    // From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774 (8c61cff6,
    // shreezzz): the SSE2 leaf read, and the range of its instructions that
    // may fault with where such a fault goes on (2026-12-11, round 6
    // upstream sync).
    /// Leaf SSE2 forward copy for `<= SMALL_COPY_MAX` bytes; 0 if done, 1 if
    /// a page faulted (part of `dst` may be written). `src` and `dst` must not
    /// overlap (forward copy, not `memmove`-safe).
    fn cmac_read_in_place_small(dst: *mut u8, src: *const u8, len: usize) -> u32;
    static cmac_read_in_place_small_start: u8;
    static cmac_read_in_place_small_end: u8;
    static cmac_read_in_place_small_fault: u8;
    /// Copies `len` bytes from `src` to `dst` with `rep movsb`; 0 if done, 1
    /// if a page faulted (part of `dst` may be written). `src` and `dst` must
    /// not overlap (forward copy, not `memmove`-safe).
    fn cmac_read_in_place(dst: *mut u8, src: *const u8, len: usize) -> u32;
    /// The copy instruction, and where a fault in it goes on.
    static cmac_read_in_place_at: u8;
    static cmac_read_in_place_fault: u8;
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: the
    // AVX2 read, as `cmac_read_in_place` answers, and the range of its
    // instructions that may fault with where such a fault goes on
    // (2026-12-10).
    fn cmac_read_in_place_avx2(dst: *mut u8, src: *const u8, len: usize) -> u32;
    static cmac_read_in_place_avx2_at: u8;
    static cmac_read_in_place_avx2_end: u8;
    static cmac_read_in_place_avx2_fault: u8;
    // From vodka 0.8.0 7ce22e1: the 256-byte AVX2 read, its whole body
    // (from its entry to its end label) the range that may fault (2026-12-19).
    /// As `cmac_read_in_place_avx2`, for 64 bytes or more only.
    fn cmac_read_in_place_avx2w(dst: *mut u8, src: *const u8, len: usize) -> u32;
    /// As `cmac_read_in_place_avx2w`, for 256 bytes or more only.
    fn cmac_read_in_place_avx2c(dst: *mut u8, src: *const u8, len: usize) -> u32;
    static cmac_read_in_place_avx2w_start: u8;
    static cmac_read_in_place_avx2w_end: u8;
    static cmac_read_in_place_avx2w_fault: u8;
}

/// From vodka 0.8.0 (skuza-oss/vodka, GPL-3.0-or-later) 7ce22e1: whether
/// the AVX2 reads go through the 256-byte routine
/// (`cmac_read_in_place_avx2w`; `CMAC_SAFECOPY_AVX2_256`, on unless
/// `0`/`off`/`false`/`no`) or the 128-byte one as before (2026-12-19).
#[cfg(target_arch = "x86_64")]
fn avx2_wide() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_SAFECOPY_AVX2_256")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 304bc04,
/// `safecopy.rs`: `CMAC_SAFECOPY_COMPACT`: reads of 512 bytes or more by the
/// 256-byte routine enter it at its compact loop. Off in vodka; on here unless
/// `0`, by the owner's word (2026-12-22).
#[cfg(target_arch = "x86_64")]
fn avx2_compact() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = cmac_core::switch::on_unless_off("CMAC_SAFECOPY_COMPACT");
        tracing::info!(on, "title memory read in place: long reads by the compact loop (CMAC_SAFECOPY_COMPACT)");
        on
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: whether
/// reads in place of 64 bytes or more use the AVX2 routine
/// (`CMAC_SAFECOPY_AVX2`, on unless `0`/`off`/`false`/`no`, and only on a
/// processor with AVX2). Vodka always uses it; the switch is ours, to
/// compare (2026-12-10).
#[cfg(target_arch = "x86_64")]
fn avx2_reads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("CMAC_SAFECOPY_AVX2")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true);
        asked && std::arch::is_x86_feature_detected!("avx2")
    })
}

/// From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774 (8c61cff6,
/// shreezzz): whether reads in place of up to [`SMALL_COPY_MAX`] bytes use
/// the SSE2 leaf routine (`CMAC_SAFECOPY_SMALL`, on unless
/// `0`/`off`/`false`/`no`). LarpCity always uses it; the switch is ours, to
/// compare (2026-12-11, round 6 upstream sync).
#[cfg(target_arch = "x86_64")]
fn small_reads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("CMAC_SAFECOPY_SMALL")
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
            .unwrap_or(true)
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 (e71f45a), commit
/// 16e2d10, `crates/larp-gpu/src/safecopy.rs` `sse2_cutoff`: the length from
/// which a read in place leaves the SSE2 leaf routine for the AVX2 one.
/// What: 256 as in vodka, or what `CMAC_SAFECOPY_SSE2_CUTOFF` names; `0`:
/// `SMALL_COPY_MAX + 1`, every read of up to 1 KiB by the leaf routine
/// (LarpCity's choice, as before 2026-12-22; vodka reads `0` as 64). No
/// drive has compared the two here.
/// Case: never under 64 (the AVX2 tail backs up into a previous vector, so
/// tiny copies are never sent there, even with an out-of-range override),
/// never over what the leaf routine takes, and only where the AVX2 routine
/// is used at all (`avx2`). 2026-12-22.
#[cfg(target_arch = "x86_64")]
fn sse2_cutoff(value: Option<&str>, avx2: bool) -> usize {
    let before = SMALL_COPY_MAX + 1;
    if !avx2 {
        return before;
    }
    match value.and_then(|v| v.trim().parse::<usize>().ok()) {
        None => 256,
        Some(0) => before,
        Some(n) => n.clamp(64, before),
    }
}

/// Reads in place shorter than this go by the SSE2 leaf routine: none with
/// `CMAC_SAFECOPY_SMALL=0`, else those under [`sse2_cutoff`] (read once,
/// said once). 2026-12-22.
#[cfg(target_arch = "x86_64")]
fn small_below() -> usize {
    static BELOW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *BELOW.get_or_init(|| {
        if !small_reads() {
            return 0;
        }
        let below = sse2_cutoff(std::env::var("CMAC_SAFECOPY_SSE2_CUTOFF").ok().as_deref(), avx2_reads());
        tracing::info!(
            "title memory read in place: reads shorter than {below} bytes by the SSE2 leaf routine \
             (CMAC_SAFECOPY_SSE2_CUTOFF; 0: those of up to {SMALL_COPY_MAX})"
        );
        below
    })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: a read
/// in place by the AVX2 routine where it is on and the read is 64 bytes or
/// more, else by `rep movsb` as before (2026-12-10). LarpCity #4774
/// (8c61cff6, shreezzz) goes first: up to [`SMALL_COPY_MAX`] bytes by the
/// SSE2 leaf routine, as LarpCity's main build does (`CMAC_SAFECOPY_SMALL`;
/// 2026-12-11, round 6 upstream sync).
///
/// # Safety
/// As [`cmac_read_in_place`]: `dst` writable for `len` bytes and not
/// overlapping `[src, src + len)` (a forward copy, not `memmove`-safe), the
/// handler installed.
#[cfg(target_arch = "x86_64")]
#[inline]
unsafe fn read_in_place(dst: *mut u8, src: *const u8, len: usize) -> u32 {
    // (vodka v0.9.0 16e2d10: 256 unless `CMAC_SAFECOPY_SSE2_CUTOFF` says otherwise, [`small_below`].)
    if len < small_below() {
        // SAFETY: the caller's.
        unsafe { cmac_read_in_place_small(dst, src, len) }
    } else if len >= 64 && avx2_reads() {
        if avx2_wide() {
            if len >= 512 && avx2_compact() {
                // SAFETY: the caller's, and 256 bytes or more.
                return unsafe { cmac_read_in_place_avx2c(dst, src, len) };
            }
            // SAFETY: the caller's, and 64 bytes or more.
            return unsafe { cmac_read_in_place_avx2w(dst, src, len) };
        }
        // SAFETY: the caller's.
        unsafe { cmac_read_in_place_avx2(dst, src, len) }
    } else {
        // SAFETY: the caller's.
        unsafe { cmac_read_in_place(dst, src, len) }
    }
}

#[cfg(target_arch = "x86_64")]
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn on_fault(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched and the
        // faulting thread's context.
        unsafe {
            let r = &*(*info).ExceptionRecord;
            let code = r.ExceptionCode;
            if code != EXCEPTION_ACCESS_VIOLATION as NTSTATUS && code != EXCEPTION_IN_PAGE_ERROR as NTSTATUS {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            let context = &mut *(*info).ContextRecord;
            // From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: a
            // fault anywhere in the AVX2 routine's copy goes to its own
            // failure return (2026-12-10).
            let rip = context.Rip as usize;
            let avx2_at = std::ptr::addr_of!(cmac_read_in_place_avx2_at) as usize;
            let avx2_end = std::ptr::addr_of!(cmac_read_in_place_avx2_end) as usize;
            if (avx2_at..avx2_end).contains(&rip) {
                context.Rip = std::ptr::addr_of!(cmac_read_in_place_avx2_fault) as u64;
                return EXCEPTION_CONTINUE_EXECUTION;
            }
            // From vodka 0.8.0 7ce22e1: the 256-byte AVX2 routine pushes
            // nothing, so a fault anywhere in it goes straight to its
            // failure return (2026-12-19).
            let wide_at = std::ptr::addr_of!(cmac_read_in_place_avx2w_start) as usize;
            let wide_end = std::ptr::addr_of!(cmac_read_in_place_avx2w_end) as usize;
            if (wide_at..wide_end).contains(&rip) {
                context.Rip = std::ptr::addr_of!(cmac_read_in_place_avx2w_fault) as u64;
                return EXCEPTION_CONTINUE_EXECUTION;
            }
            // From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774
            // (8c61cff6, shreezzz): a fault anywhere in the SSE2 leaf
            // routine's copy goes to its own failure return (2026-12-11,
            // round 6 upstream sync).
            let small_start = std::ptr::addr_of!(cmac_read_in_place_small_start) as usize;
            let small_end = std::ptr::addr_of!(cmac_read_in_place_small_end) as usize;
            if (small_start..small_end).contains(&rip) {
                context.Rip = std::ptr::addr_of!(cmac_read_in_place_small_fault) as u64;
                return EXCEPTION_CONTINUE_EXECUTION;
            }
            if context.Rip as usize != std::ptr::addr_of!(cmac_read_in_place_at) as usize {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            // Not expected (the source is known readable, the destination
            // is ours): the kernel reads the range, as it would have.
            context.Rip = std::ptr::addr_of!(cmac_read_in_place_fault) as u64;
            EXCEPTION_CONTINUE_EXECUTION
        }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: the handler reads the exception and moves only a thread that
    // faulted within our copy routines to that routine's failure return.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(on_fault));
    });
}

/// Since the last frame-rate line, reads of title memory that went through
/// the kernel, by why, as (reads, bytes): 0 into title memory (a title
/// buffer copy), 1 unused, 2 the runtime was changing the
/// range's mapping, 3 the guards' lock was held, 4 view memory the guards
/// know but do not hold read-only now, 5 memory the guards do not keep.
pub(crate) static NOT_IN_PLACE: [[std::sync::atomic::AtomicU64; 2]; 6] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; 6];

/// Counts a read the kernel does, `why` as in [`NOT_IN_PLACE`].
pub(crate) fn not_in_place(why: usize, len: usize) {
    NOT_IN_PLACE[why][0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    NOT_IN_PLACE[why][1].fetch_add(len as u64, std::sync::atomic::Ordering::Relaxed);
}

/// How a copy or fill step's first read of title memory went
/// ([`step`]); the index of a row of [`STEPS`].
pub(crate) mod how {
    /// In place: views the runtime mapped show every byte ([`super::read`]).
    pub(crate) const VIEWS: u8 = 0;
    /// In place by the guards' rule (blocks read-only by our hand).
    pub(crate) const GUARDS: u8 = 1;
    /// Done on the card (`host::copy_late`, `host::fill_late`): no
    /// read on the CPU.
    #[cfg(feature = "diagnostics")]
    pub(crate) const CARD: u8 = 2;
    /// Through the kernel: the destination is title memory (a title buffer
    /// copy on the CPU), which is only written through it.
    pub(crate) const TITLE_DST: u8 = 3;
    /// Through the kernel: views do not show every byte and the guards'
    /// rule says no.
    pub(crate) const NOT_SHOWN: u8 = 4;
    /// Through the kernel: the runtime was changing the range's mapping.
    pub(crate) const CHANGING: u8 = 5;
    /// Through the kernel: the copy in place faulted (expected never).
    pub(crate) const FAULTED: u8 = 6;
    /// In place: the source lies whole in a heap of the title's committed
    /// at its reservation, for the run ([`super::read`]).
    pub(crate) const HEAPS: u8 = 7;
    /// No read of title memory (nothing to copy, or a diagnostics copy
    /// mode).
    pub(crate) const NONE: u8 = 8;
    #[cfg(feature = "diagnostics")]
    pub(crate) const N: usize = 9;
}

/// Outside a step.
const NOT_STEP: u8 = u8::MAX;

thread_local! {
    /// In a copy or fill step: [`how::NONE`] until its first read says how
    /// it went; [`NOT_STEP`] outside one.
    static STEP: std::cell::Cell<u8> = const { std::cell::Cell::new(NOT_STEP) };
}

/// While it lives, reads of title memory on this thread are a copy or
/// fill step's ([`step`]).
pub(crate) struct Step(());

impl Step {
    /// How the step's first read went ([`how`]).
    #[cfg(feature = "diagnostics")]
    pub(crate) fn how(&self) -> u8 {
        STEP.with(|s| s.get())
    }
}

impl Drop for Step {
    fn drop(&mut self) {
        STEP.with(|s| s.set(NOT_STEP));
    }
}

/// Reads of title memory on this thread are a copy or fill step's until
/// what it returns is dropped.
pub(crate) fn step() -> Step {
    STEP.with(|s| s.set(how::NONE));
    Step(())
}

/// Notes how a read went, if it is a step's first.
pub(crate) fn step_read(how: u8) {
    STEP.with(|s| {
        if s.get() == how::NONE {
            s.set(how);
        }
    });
}

/// Diagnostics: copy and fill steps since the last line, by producer
/// (`crate::host::StepFrom`) and [`how`] their first read went, as
/// (steps, bytes).
#[cfg(feature = "diagnostics")]
static STEPS: [[[std::sync::atomic::AtomicU64; 2]; how::N]; crate::host::StepFrom::N] =
    [const { [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; how::N] }; crate::host::StepFrom::N];

/// Diagnostics: counts a step of `from` of `len` bytes that went `how`.
#[cfg(feature = "diagnostics")]
pub(crate) fn count_step(from: crate::host::StepFrom, how: u8, len: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    let row = &STEPS[from as usize][usize::from(how).min(how::N - 1)];
    row[0].fetch_add(1, Relaxed);
    row[1].fetch_add(len as u64, Relaxed);
}

/// Diagnostics: the steps' lines, one per producer that made steps, per
/// frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn steps_line(frames: f64) {
    use std::sync::atomic::Ordering::Relaxed;
    for from in crate::host::StepFrom::ALL {
        let r: Vec<[f64; 2]> = STEPS[from as usize]
            .iter()
            .map(|r| [r[0].swap(0, Relaxed) as f64 / frames, r[1].swap(0, Relaxed) as f64 / 1e6 / frames])
            .collect();
        let (steps, mb) = r.iter().fold((0.0, 0.0), |(n, b), r| (n + r[0], b + r[1]));
        if steps == 0.0 {
            continue;
        }
        let kernel: f64 = [how::TITLE_DST, how::NOT_SHOWN, how::CHANGING, how::FAULTED]
            .iter()
            .map(|&h| r[usize::from(h)][0])
            .sum();
        let f = |h: u8| {
            let r = r[usize::from(h)];
            format!("{:.0} ({:.2} MB)", r[0], r[1])
        };
        tracing::debug!(
            "  copy and fill steps per frame, {}: {steps:.0} steps, {mb:.2} MB; in place by the runtime's views {}, \
             by the guards' rule {}, in a heap committed at its reservation {}; on the card {}; through the kernel {kernel:.0}: the destination title memory {}, \
             views not showing every byte {}, the runtime changing the mapping {}, the copy in place faulted {}; \
             no read {}",
            from.name(),
            f(how::VIEWS),
            f(how::GUARDS),
            f(how::HEAPS),
            f(how::CARD),
            f(how::TITLE_DST),
            f(how::NOT_SHOWN),
            f(how::CHANGING),
            f(how::FAULTED),
            f(how::NONE),
        );
    }
}

/// Copies `len` bytes of title memory at `src` to `dst` with the in-place
/// copy routine and nothing asked first: for a source the caller knows
/// committed (the fed heap's memory, `crate::heapfeed`, shown whole by the
/// runtime's views when its card buffer was made, and reserved for the
/// run), or for one that may be gone, where a failed read is the answer
/// (a piece's system copy in the streaming allocator's arena, read by the
/// rectangle expansion at submission: `crate::draw`). False if a page
/// faulted (the vectored handler's backstop; part of `dst` may be
/// written): the caller then reads through the kernel or gives up. `dst`
/// is mapped writable memory of ours of `len` bytes that does not overlap
/// `[src, src + len)` (forward copy, not `memmove`-safe; LarpCity #4774,
/// 2026-12-11).
pub(crate) fn copy_known(src: *const u8, dst: *mut u8, len: usize) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        install();
        // SAFETY: `dst` is the caller's mapped writable memory of `len`
        // bytes; a fault reading the source goes to the failure return.
        unsafe { read_in_place(dst, src, len) == 0 }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (src, dst, len);
        false
    }
}

/// Copies `len` bytes of title memory at `src` to `dst` in place; false if
/// it did not (the source is not known readable, the runtime is changing
/// the range's mapping, or reads in place are off): the caller then reads
/// through the kernel. `dst` is mapped writable memory of ours of `len`
/// bytes that does not overlap `[src, src + len)` (forward copy, not
/// `memmove`-safe; LarpCity #4774, 2026-12-11).
///
/// A source that views the runtime mapped show whole is read in place,
/// whoever reads it. The guards' rule
/// ([`crate::watch::read_only_why`]) knows readable only what they made
/// read-only themselves; memory nothing guards would go to the kernel. A
/// view the runtime mapped and told of (`crate::titleviews::title_memory_view`) is
/// committed (`xmem` commits a reserved section's pages before it tells;
/// under Wine the section is committed whole) and read-write, or read-only
/// by the guards' hand; it stays so until the runtime changes the mapping,
/// which it does only under [`crate::watch::title_memory_remapping`] and
/// after taking the view out of the table
/// ([`crate::watch::title_memory_remapped`]). The read holds
/// [`crate::watch::title_memory_reading_now`] across the question and the
/// copy, so a view found there stays mapped until the bytes are read.
///
/// What it assumes, as the guards do: the title changes view memory's
/// mapping and protection only through the runtime. If not, the copy
/// faults, the vectored handler sends it to the failure return, and the
/// kernel reads the range (counted as "the copy faulted").
pub(crate) fn read(src: *const u8, dst: *mut u8, len: usize) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        install();
        // A heap the title committed at its reservation: no view of the
        // runtime's, so nothing there is remapped or guarded and neither is
        // asked.
        if crate::regions::in_committed_heap(src as usize, len) {
            // SAFETY: `dst` is the caller's mapped writable memory of `len`
            // bytes; the source is committed readable memory of the
            // title's for the run (a fault goes to the failure return).
            let done = crate::vmcalls::timed(
                || unsafe { read_in_place(dst, src, len) } == 0,
                |_| crate::vmcalls::Vm::ReadInPlace,
            );
            step_read(if done { how::HEAPS } else { how::FAULTED });
            return done;
        }
        // While the runtime cannot change what the range shows; if it is
        // changing it now, the kernel reads it (and waits for it there).
        let Some(_held) = crate::watch::title_memory_reading_now(src as usize, len) else {
            not_in_place(2, len);
            step_read(how::CHANGING);
            return false;
        };
        // A source that views the runtime mapped show whole, asked while
        // the mapping holds still: a step's or any other reader's.
        let shown = crate::titleviews::shown(src as usize, len);
        let taken = if shown {
            how::VIEWS
        } else {
            // Known readable, asked while the mapping holds still.
            let why = crate::watch::read_only_why(src as usize, len);
            if why != 0 {
                not_in_place(2 + usize::from(why), len);
                step_read(how::NOT_SHOWN);
                return false;
            }
            how::GUARDS
        };
        // SAFETY: `dst` is the caller's mapped writable memory of `len`
        // bytes; the source's pages are committed and read-only by our
        // hand, or shown by views the runtime mapped committed, and stay
        // committed while `_held` is held.
        let done = crate::vmcalls::timed(
            || unsafe { read_in_place(dst, src, len) } == 0,
            |_| crate::vmcalls::Vm::ReadInPlace,
        );
        step_read(if done { taken } else { how::FAULTED });
        done
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (src, dst, len);
        false
    }
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) a6ec222: tests of the
/// AVX2 read in place, ours (vodka has none): every length and alignment
/// copies the same bytes as the `rep movsb` routine, and a source that runs
/// into a page with no memory behind it gives the failure return
/// (2026-12-10).
#[cfg(all(test, target_arch = "x86_64"))]
mod avx2_tests {
    use super::*;

    #[test]
    fn avx2_read_copies_every_length_and_alignment() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        install();
        let src: Vec<u8> = (0..1024u32).map(|i| (i.wrapping_mul(37) ^ (i >> 3)) as u8).collect();
        for offset in [0usize, 1, 7, 31, 33] {
            for len in (0..520).chain([640, 777, 1000 - 33]) {
                if offset + len > src.len() {
                    continue;
                }
                let mut plain = vec![0xEEu8; len + 8];
                let mut wide = vec![0xEEu8; len + 8];
                // SAFETY: both destinations hold `len` bytes and more; the
                // source is ours and readable.
                unsafe {
                    assert_eq!(cmac_read_in_place(plain.as_mut_ptr(), src[offset..].as_ptr(), len), 0);
                    assert_eq!(cmac_read_in_place_avx2(wide.as_mut_ptr(), src[offset..].as_ptr(), len), 0);
                }
                assert_eq!(&wide[..len], &src[offset..offset + len], "offset {offset} len {len}");
                assert_eq!(plain, wide, "offset {offset} len {len}");
                assert!(wide[len..].iter().all(|&b| b == 0xEE), "wrote past the end: offset {offset} len {len}");
            }
        }
    }

    #[test]
    fn avx2_read_into_a_missing_page_fails() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        install();
        // SAFETY: two pages reserved, the first committed; the second has
        // no memory behind it.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x2000, MEM_RESERVE, PAGE_READWRITE) }.cast::<u8>();
        assert!(!base.is_null());
        // SAFETY: as above.
        assert!(!unsafe { VirtualAlloc(base.cast(), 0x1000, MEM_COMMIT, PAGE_READWRITE) }.is_null());
        let mut dst = vec![0u8; 0x400];
        for start in [0x1000 - 0x200, 0x1000 - 40, 0x1000 - 1] {
            // SAFETY: `dst` holds the length; the source runs past the
            // committed page, which the routine's handler catches.
            let failed = unsafe { cmac_read_in_place_avx2(dst.as_mut_ptr(), base.add(start), 0x400) };
            assert_eq!(failed, 1, "start {start:#x}");
        }
        // SAFETY: inside the two reserved pages.
        let late = unsafe { base.add(0x1000 - 0x80) };
        assert!(!copy_known(late, dst.as_mut_ptr(), 0x100));
        assert!(copy_known(base, dst.as_mut_ptr(), 0x400));
        // SAFETY: ours, released whole.
        unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) };
    }

    /// vodka 0.8.0 7ce22e1: the 256-byte routine copies exactly the range
    /// for every length from 64 bytes, past several loop turns, at odd
    /// source and destination offsets, and writes nothing around it.
    #[test]
    fn avx2_256_exact_tails_across_multiple_blocks() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        install();
        let src: Vec<u8> = (0..2048u32).map(|i| (i ^ (i >> 7)) as u8).collect();
        let mut dst = [0xccu8; 2048];
        for len in 64..=1536 {
            let from = len % 31;
            let to = 1 + len % 37;
            dst.fill(0xcc);
            // SAFETY: the handler installed, AVX2, 64 bytes or more, and
            // both buffers hold the whole range.
            let result = unsafe { cmac_read_in_place_avx2w(dst[to..].as_mut_ptr(), src[from..].as_ptr(), len) };
            assert_eq!(result, 0);
            assert_eq!(&dst[to..to + len], &src[from..from + len], "len {len}");
            assert!(dst[..to].iter().chain(&dst[to + len..]).all(|&b| b == 0xcc), "len {len}");
        }
    }

    /// From vodka v0.9.0, 304bc04 (2026-12-22).
    #[test]
    fn compact_avx2_parallel_copies_preserve_every_tail_and_guard_byte() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        install();
        let src: Vec<u8> = (0..(128 << 10)).map(|i| (i ^ (i >> 7) ^ (i >> 14)) as u8).collect();
        std::thread::scope(|scope| {
            for worker in 0..6 {
                let src = &src;
                scope.spawn(move || {
                    let mut dst = vec![0xcc; src.len()];
                    for len in (256..=1536).chain(65535..=65792) {
                        let from = (worker * 11 + len) % 64;
                        let to = 1 + (worker * 13 + len * 3) % 64;
                        let dst = &mut dst[..len + 128];
                        dst.fill(0xcc);
                        // SAFETY: disjoint live ranges, 256 bytes or more, AVX2 and the
                        // handler installed.
                        let result = unsafe { cmac_read_in_place_avx2c(dst[to..].as_mut_ptr(), src[from..].as_ptr(), len) };
                        assert_eq!(result, 0);
                        assert_eq!(&dst[to..to + len], &src[from..from + len]);
                        assert!(dst[..to].iter().chain(&dst[to + len..]).all(|&b| b == 0xcc));
                    }
                });
            }
        });
    }

    #[test]
    fn avx2_256_read_into_a_missing_page_fails() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        install();
        // SAFETY: two pages reserved, the first committed.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x2000, MEM_RESERVE, PAGE_READWRITE) }.cast::<u8>();
        assert!(!base.is_null());
        // SAFETY: as above.
        assert!(!unsafe { VirtualAlloc(base.cast(), 0x1000, MEM_COMMIT, PAGE_READWRITE) }.is_null());
        let mut dst = vec![0u8; 0x400];
        for start in [0x1000 - 0x200, 0x1000 - 0x101, 0x1000 - 40, 0x1000 - 1] {
            // SAFETY: `dst` holds the length; the source runs past the
            // committed page, which the routine's handler catches.
            let failed = unsafe { cmac_read_in_place_avx2w(dst.as_mut_ptr(), base.add(start), 0x400) };
            assert_eq!(failed, 1, "start {start:#x}");
            // SAFETY: as above.
            let failed = unsafe { cmac_read_in_place_avx2c(dst.as_mut_ptr(), base.add(start), 0x400) };
            assert_eq!(failed, 1, "the compact loop, start {start:#x}");
        }
        // The tail alone runs into the missing page.
        // SAFETY: as above.
        let failed = unsafe { cmac_read_in_place_avx2w(dst.as_mut_ptr(), base.add(0x1000 - 0x60), 0x61) };
        assert_eq!(failed, 1);
        // SAFETY: inside the committed page.
        assert_eq!(unsafe { cmac_read_in_place_avx2w(dst.as_mut_ptr(), base.add(0x1000 - 0x61), 0x61) }, 0);
        // The compact loop's body whole and its (shared) tail one byte too long, then inside.
        // SAFETY: as above.
        unsafe {
            assert_eq!(cmac_read_in_place_avx2c(dst.as_mut_ptr(), base.add(0x1000 - 0x200), 0x201), 1);
            assert_eq!(cmac_read_in_place_avx2c(dst.as_mut_ptr(), base.add(0x1000 - 0x201), 0x201), 0);
        }
        // SAFETY: ours, released whole.
        unsafe { VirtualFree(base.cast(), 0, MEM_RELEASE) };
    }
}

// From LarpCity (larpcity/larp, GPL-3.0-or-later) #4774 (8c61cff6, shreezzz): its tests of the SSE2 leaf read
// and of both routines' fault returns, as upstream has them; `copy_known` of more than 1 KiB takes vodka's AVX2
// routine here where the processor has it (2026-12-11, round 6 upstream sync).
#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::{SMALL_COPY_MAX, copy_known, install, cmac_read_in_place, cmac_read_in_place_small, read_in_place};

    #[test]
    fn small_copy_matches_exact_bytes_across_lengths_and_alignments() {
        install();
        let mut src = vec![0u8; SMALL_COPY_MAX + 256];
        for (i, b) in src.iter_mut().enumerate() {
            *b = ((i * 73 + 19) & 0xff) as u8;
        }
        let mut dst = vec![0xA5u8; SMALL_COPY_MAX + 256];
        let lengths = [
            0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 63, 64, 65, 95, 96, 127, 128, 129, 255, 256,
            512, 1023, SMALL_COPY_MAX, SMALL_COPY_MAX + 1, SMALL_COPY_MAX + 137,
        ];
        for len in lengths {
            for src_off in [0usize, 1, 7, 15, 31] {
                for dst_off in [0usize, 1, 3, 15, 31] {
                    dst.fill(0xA5);
                    assert!(copy_known(
                        src[src_off..].as_ptr(),
                        dst[dst_off..].as_mut_ptr(),
                        len,
                    ));
                    assert!(dst[..dst_off].iter().all(|&b| b == 0xA5));
                    assert_eq!(&dst[dst_off..dst_off + len], &src[src_off..src_off + len]);
                    assert_eq!(dst[dst_off + len], 0xA5);
                }
            }
        }
    }

    #[test]
    fn small_and_large_copy_recover_cleanly_from_faults() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc, VirtualFree,
            VirtualProtect,
        };
        let mut dst = vec![0u8; SMALL_COPY_MAX + 128];
        // Null source hits 64B/16B loops, 8/4/2/1 scalar tails, and >SMALL_COPY_MAX rep movsb.
        for len in [1, 2, 4, 8, 15, 16, 32, 64, 128, 256, SMALL_COPY_MAX, SMALL_COPY_MAX + 64] {
            assert!(!copy_known(std::ptr::null(), dst.as_mut_ptr(), len));
        }
        // Cross a readable page into a PAGE_NOACCESS page so the fault occurs mid-copy.
        // SAFETY: allocating two pages for this test and freeing them before return.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 8192, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        assert!(!base.is_null());
        let mut old = 0u32;
        // SAFETY: second page lies within the 8192-byte allocation.
        let ok = unsafe { VirtualProtect((base as *mut u8).add(4096).cast(), 4096, PAGE_NOACCESS, &mut old) };
        assert_ne!(ok, 0);
        for back in [1usize, 4, 8, 16, 32, 64, 100, 128, 200] {
            // SAFETY: `base + 4096 - back` starts inside the readable page and crosses into PAGE_NOACCESS.
            let src = unsafe { (base as *const u8).add(4096 - back) };
            let len = back + 32;
            assert!(!copy_known(src, dst.as_mut_ptr(), len));
            // SAFETY: VEH is installed by `copy_known` above; `dst` is writable for `len` bytes.
            assert_ne!(unsafe { cmac_read_in_place_small(dst.as_mut_ptr(), src, len) }, 0);
            // SAFETY: VEH is installed by `copy_known` above; `dst` is writable for `len` bytes.
            assert_ne!(unsafe { cmac_read_in_place(dst.as_mut_ptr(), src, len) }, 0);
        }
        // Verify >SMALL_COPY_MAX (`rep movsb`) mid-copy fault recovery through `copy_known`.
        // SAFETY: `base + 4096 - 64` crosses into PAGE_NOACCESS.
        let src_large = unsafe { (base as *const u8).add(4096 - 64) };
        assert!(!copy_known(src_large, dst.as_mut_ptr(), SMALL_COPY_MAX + 64));
        // SAFETY: matches the VirtualAlloc above.
        unsafe {
            VirtualFree(base, 0, MEM_RELEASE);
        }
    }

    #[test]
    #[ignore = "microbenchmark: run with --release -- --ignored --nocapture"]
    fn bench_safecopy_vs_rep_movsb() {
        use std::hint::black_box;
        use std::time::Instant;

        install();
        let max_len = 65_536usize;
        let src = vec![0x5Au8; max_len + 64];
        let mut dst = vec![0u8; max_len + 64];
        println!("off |      size |  rep movsb (ns / GB/s) | read_in_place (ns / GB/s) | speedup");
        for &off in &[0usize, 16] {
            for &len in &[16usize, 64, 128, 256, 512, 1024, 4096, 16_384, 65_536] {
                let iters = (64_000_000usize / len.max(64)).clamp(400, 1_000_000);
                let s = src[off..].as_ptr();
                let d = dst[off..].as_mut_ptr();

                for _ in 0..64 {
                    // SAFETY: `d` and `s` are valid for `len` bytes and VEH is installed.
                    unsafe { cmac_read_in_place(d, s, len) };
                }
                let t0 = Instant::now();
                for _ in 0..iters {
                    // SAFETY: exact baseline `rep movsb` routine.
                    let rc = unsafe { cmac_read_in_place(black_box(d), black_box(s), black_box(len)) };
                    black_box(rc);
                }
                let rep_ns = t0.elapsed().as_secs_f64() * 1e9 / iters as f64;

                let t1 = Instant::now();
                for _ in 0..iters {
                    // SAFETY: `d` and `s` are valid for `len` bytes and VEH is installed.
                    let ok = unsafe { read_in_place(black_box(d), black_box(s), black_box(len)) };
                    black_box(ok);
                }
                let disp_ns = t1.elapsed().as_secs_f64() * 1e9 / iters as f64;

                let gbps = |ns: f64| (len as f64) / ns;
                println!(
                    "{off:>3} | {len:>9} | {:>8.1} ns ({:>5.1} GB/s) | {:>11.1} ns ({:>5.1} GB/s) | {:>6.2}x",
                    rep_ns,
                    gbps(rep_ns),
                    disp_ns,
                    gbps(disp_ns),
                    rep_ns / disp_ns,
                );
            }
        }
    }
}

// From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 (e71f45a), commit 16e2d10: its test of `sse2_cutoff`,
// with `0` as the leaf routine's whole range, as before the port (2026-12-22).
#[cfg(all(test, target_arch = "x86_64"))]
mod cutoff_tests {
    use super::{SMALL_COPY_MAX, sse2_cutoff};

    #[test]
    fn cutoff_respects_rollback_and_requires_avx2() {
        let before = SMALL_COPY_MAX + 1;
        assert_eq!(sse2_cutoff(None, true), 256);
        assert_eq!(sse2_cutoff(Some("invalid"), true), 256);
        assert_eq!(sse2_cutoff(Some("0"), true), before);
        assert_eq!(sse2_cutoff(Some(" 64 "), true), 64);
        assert_eq!(sse2_cutoff(Some("1"), true), 64);
        assert_eq!(sse2_cutoff(Some("256"), true), 256);
        assert_eq!(sse2_cutoff(Some("513"), true), 513);
        // Never past what the leaf routine takes.
        assert_eq!(sse2_cutoff(Some("4096"), true), before);
        // Without the AVX2 routine there is nothing to send the reads to.
        assert_eq!(sse2_cutoff(Some("64"), false), before);
        assert_eq!(sse2_cutoff(None, false), before);
    }

    /// Turned off, or without the AVX2 routine, every length takes the routine it took before
    /// (`len <= SMALL_COPY_MAX` by the leaf routine).
    #[test]
    fn turned_off_every_length_takes_the_routine_it_took() {
        for (avx2, values) in [(false, [None, Some("0"), Some("256")]), (true, [Some("0"), Some(" 0 "), Some("1025")])] {
            for value in values {
                let below = sse2_cutoff(value, avx2);
                for len in 0..=4 * SMALL_COPY_MAX {
                    assert_eq!(len < below, len <= SMALL_COPY_MAX, "{value:?} {len}");
                }
            }
        }
    }

    /// With it, only lengths the AVX2 routines take (64 and more) leave the
    /// leaf routine, and none it did not take before joins it.
    #[test]
    fn with_the_switch_only_reads_of_64_bytes_and_more_move() {
        for value in ["1", "64", "100", "256", "512", "1024", "1025", "99999"] {
            let below = sse2_cutoff(Some(value), true);
            assert!((64..=SMALL_COPY_MAX + 1).contains(&below), "{value}");
            for len in 0..=4 * SMALL_COPY_MAX {
                let (now, before) = (len < below, len <= SMALL_COPY_MAX);
                assert!(!now || before, "{value} {len}: joined the leaf routine");
                assert!(now == before || len >= 64, "{value} {len}: a tiny read left the leaf routine");
            }
        }
    }
}
