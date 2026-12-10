//! `insertq` done natively: where it first faults, the instruction becomes a
//! call to a thunk of SSE2 code that does its work, so it no longer raises
//! an exception at every execution (larp upstream #5559's insertq thunk,
//! ported to Mudskipper 2026-12-10).
//!
//! The title runs `insertq` (SSE4a, the console's processor has it) in code
//! that runs every frame: on a host without SSE4a (every Intel processor)
//! each execution was an illegal-instruction exception that
//! [`super::emulate`] stepped over, thousands a second (larp measured about
//! 7,500 a second in play on an i9-13900K), each microseconds long. The
//! immediate form is 6 or 7 bytes, so a 5-byte `call rel32` and a NOP fit in
//! its own bytes: no other instruction changes, and nothing can jump into the
//! middle of the replacement that could not before.
//!
//! A site is patched where it faults, never found by scanning: the fault's
//! address is an instruction the processor ran, where a scan would have to
//! trust bytes or unwind data to find instruction starts (the title's
//! `.pdata` does not cover all of its `insertq`s: larp found 2 of its 19
//! sites outside it). The bytes change in one compare-exchange of the
//! aligned 8 or 16 bytes holding them, so another thread running the code
//! sees the old instruction or the call, never a mix; a thread that faulted
//! on the old one and then reads the call resumes at the same address
//! ([`resumes`]). A site whose bytes no compare-exchange covers, or anything
//! else that fails, stays emulated, as before.
//!
//! Each thunk is a function with unwind data ([`Layout`]), so a stack walk
//! by Windows' unwinder (an exception, a debugger, a minidump, a profiler)
//! inside one finds the title's frame. (Mudskipper's own checked walk,
//! `crash::unwind_into`, looks up no unwind data outside an image: inside a
//! thunk it takes its first frame as a leaf, and may stop a frame early.)
//! `MUD_PATCH_INSERTQ=0` emulates every execution instead; it is the twin of
//! larp's `LARP_PATCH_INSERTQ`.
//!
//! Where this differs from larp's:
//! - larp's `REPLACING` flag is [`super::PATCHING`] here, the lock every code
//!   change of `console_insn` takes. It is only tried, as larp's flag is, so
//!   no thread waits for it inside the exception handler: one that finds it
//!   held emulates, and the site is tried again at its next fault.
//! - A thunk page keeps its execute right while a thunk is written into it
//!   (execute-read-write, then execute-read again). larp's makes the page
//!   read-write for the write, while another thread may be running an
//!   earlier thunk in the same page, which would then fault (DEP).
//! - A site past the table ([`SITES`]) gets no thunk: the table is looked at
//!   before one is placed, not after.
//! - [`resumes`] also asks that the bytes there begin with the call, which
//!   cannot fault as the `insertq` did, so resuming never faults at the same
//!   place again.
//! - The first site patched is logged at info, once (release builds log no
//!   debug lines), besides each site at debug as larp logs it.

/// The switch that turns the patch off.
const SWITCH: &str = "MUD_PATCH_INSERTQ";

/// Bytes of a thunk page one thunk, its constant and its unwind data take.
const SLOT: usize = 128;

/// Sites remembered (patched or refused); past this, sites stay emulated.
const SITES: usize = 64;

/// The prolog: `lea rsp, [rsp - 16]`, which moves the stack pointer
/// without touching the flags.
const PROLOG: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0xF0];
/// `lea rsp, [rsp + 16]`.
const EPILOG: [u8; 5] = [0x48, 0x8D, 0x64, 0x24, 0x10];

/// What a value of [`SWITCH`] says, read as larp reads its switch words
/// (`larp_core::switch`): `1`, `on`, `true` and `yes` are on; `0`, `off`,
/// `false`, `no` and an empty value are off; in any case, and with spaces
/// around (cmd keeps them: `set MUD_PATCH_INSERTQ=0 && ...` stores `"0 "`).
/// Unset, the patch is on; any other value is on too, with a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Unset,
    Off,
    On,
    Unknown,
}

fn said(value: Option<&std::ffi::OsStr>) -> Said {
    let Some(value) = value else {
        return Said::Unset;
    };
    match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Said::On,
        "" | "0" | "off" | "false" | "no" => Said::Off,
        _ => Said::Unknown,
    }
}

/// Where a thunk's parts sit in its slot, from the slot's start (aligned to
/// 16, as the constant must be for `pand`). The slot ends with room for its
/// two RUNTIME_FUNCTION entries, written when it is placed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Layout {
    /// The slot's bytes: code, constant, unwind data.
    bytes: Vec<u8>,
    /// The `ret`, the last byte of code: the first function ends there, a
    /// second (no unwind codes: the return address is at the stack pointer
    /// again) covers it.
    ret: usize,
    /// The unwind data of the code before `ret` (16 bytes allocated by its
    /// 5-byte prolog), and of the `ret`.
    unwind: usize,
    unwind_ret: usize,
    /// The two 12-byte RUNTIME_FUNCTION entries.
    functions: usize,
}

/// The slot of the thunk for `insertq xmm<dst>, xmm<src>, len, index`:
/// called in place of it, it leaves `dst` as [`super::decode::insertq`] and
/// [`super::emulate`] do (the field replaced, the high quadword zeroed) and
/// every other register and the flags as they were. Its scratch XMM
/// register is kept in the 16 bytes its prolog takes off the stack. None for
/// a field that runs past bit 63 (the emulator drops its high bits; such
/// sites stay emulated).
fn layout(dst: usize, src: usize, len: u8, index: u8) -> Option<Layout> {
    let len = match len & 63 {
        0 => 64u32,
        n => u32::from(n),
    };
    let index = u32::from(index & 63);
    if dst > 15 || src > 15 || len + index > 64 {
        return None;
    }
    let scratch = (0..16u8).find(|&r| usize::from(r) != dst && usize::from(r) != src)?;
    let (d, s, from) = (dst as u8, scratch, src as u8);
    // `prefix [REX] 0F op ModRM`, with `reg` in ModRM.reg and `rm` in ModRM.rm.
    let sse = |code: &mut Vec<u8>, prefix: u8, op: u8, reg: u8, rm: u8, mode: u8| {
        code.push(prefix);
        let rex = 0x40 | (reg >> 3) << 2 | rm >> 3;
        if rex != 0x40 {
            code.push(rex);
        }
        code.extend_from_slice(&[0x0F, op, mode | (reg & 7) << 3 | (rm & 7)]);
    };
    let mut code = Vec::with_capacity(SLOT);
    code.extend_from_slice(&PROLOG);
    // movdqu [rsp], xmm<s>
    sse(&mut code, 0xF3, 0x7F, s, 4, 0x00);
    code.push(0x24);
    // xmm<s> = src's low `len` bits at `index`, nothing else:
    // movdqa xmm<s>, xmm<src>; psllq xmm<s>, 64 - len; psrlq xmm<s>, 64 - len - index; movq xmm<s>, xmm<s>
    sse(&mut code, 0x66, 0x6F, s, from, 0xC0);
    sse(&mut code, 0x66, 0x73, 6, s, 0xC0);
    code.push((64 - len) as u8);
    sse(&mut code, 0x66, 0x73, 2, s, 0xC0);
    code.push((64 - len - index) as u8);
    sse(&mut code, 0xF3, 0x7E, s, s, 0xC0);
    // pand xmm<dst>, [rip + keep]; por xmm<dst>, xmm<s>
    sse(&mut code, 0x66, 0xDB, d, 5, 0x00);
    let keep_disp = code.len();
    code.extend_from_slice(&[0; 4]);
    sse(&mut code, 0x66, 0xEB, d, s, 0xC0);
    // movdqu xmm<s>, [rsp]
    sse(&mut code, 0xF3, 0x6F, s, 4, 0x00);
    code.push(0x24);
    code.extend_from_slice(&EPILOG);
    let ret = code.len();
    code.push(0xC3);
    // keep: the bits of dst outside the field; its high quadword is cleared.
    code.resize(code.len().next_multiple_of(16), 0xCC);
    let keep = code.len();
    let field = if len == 64 {
        u64::MAX
    } else {
        ((1u64 << len) - 1) << index
    };
    code.extend_from_slice(&(!field).to_le_bytes());
    code.extend_from_slice(&0u64.to_le_bytes());
    let disp = (keep - (keep_disp + 4)) as i32;
    code[keep_disp..keep_disp + 4].copy_from_slice(&disp.to_le_bytes());
    // UNWIND_INFO, version 1: the prolog allocates 16 bytes (UWOP_ALLOC_SMALL,
    // (16 - 8) / 8 = 1, at the prolog's end); the codes are padded to an even count.
    let unwind = code.len();
    code.extend_from_slice(&[
        0x01,
        PROLOG.len() as u8,
        1,
        0,
        PROLOG.len() as u8,
        0x12,
        0,
        0,
    ]);
    // The ret's: nothing to undo.
    let unwind_ret = code.len();
    code.extend_from_slice(&[0x01, 0, 0, 0]);
    let functions = code.len();
    (functions + 2 * 12 <= SLOT).then_some(Layout {
        bytes: code,
        ret,
        unwind,
        unwind_ret,
        functions,
    })
}

/// The bytes a site of `n` bytes becomes: `call rel32` to the thunk, then a
/// NOP over the rest, where the thunk returns.
fn site_bytes(rel: i32, n: usize) -> Option<[u8; 8]> {
    let mut new = [0u8; 8];
    new[0] = 0xE8;
    new[1..5].copy_from_slice(&rel.to_le_bytes());
    match n {
        6 => new[5] = 0x90,
        7 => new[5..7].copy_from_slice(&[0x66, 0x90]),
        _ => return None,
    }
    Some(new)
}

/// The naturally aligned 8 or 16 bytes holding `n` bytes at `at`: `(start,
/// width)`. None when they cross a 16-byte boundary.
fn span(at: u64, n: usize) -> Option<(u64, usize)> {
    [8usize, 16].into_iter().find_map(|width| {
        let start = at & !(width as u64 - 1);
        (at + n as u64 <= start + width as u64).then_some((start, width))
    })
}

pub(super) use host::{configure, patch, resumes};

/// The Windows side (`console_insn`, this module's parent, is compiled for
/// Windows only).
mod host {
    use super::{Layout, SITES, SLOT, SWITCH, Said, layout, said, site_bytes, span};
    use std::sync::TryLockError;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        FlushInstructionCache, IMAGE_RUNTIME_FUNCTION_ENTRY, IMAGE_RUNTIME_FUNCTION_ENTRY_0,
        RtlAddFunctionTable,
    };
    use windows_sys::Win32::System::Memory::{
        MEM_IMAGE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
        PAGE_EXECUTE_WRITECOPY, VirtualProtect, VirtualQuery,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// Whether sites are patched (read once, before the title runs).
    static ON: AtomicBool = AtomicBool::new(false);
    /// Sites tried: the address shifted left by one, the low bit set when
    /// its bytes are (being) replaced by the call; 0 when free. Only the
    /// thread holding `PATCHING` writes it.
    static TRIED: [AtomicU64; SITES] = [const { AtomicU64::new(0) }; SITES];
    /// The thunk page in use, and the bytes of it taken (only the thread
    /// holding `PATCHING` touches them).
    static PAGE: AtomicU64 = AtomicU64::new(0);
    static USED: AtomicU64 = AtomicU64::new(0);
    /// A site was patched: the first one is logged at info.
    static ANY: AtomicBool = AtomicBool::new(false);

    /// Reads [`SWITCH`] once: on unless it says off. `crash::report_crashes`
    /// calls it before it installs the vectored handler that reaches
    /// `console_insn::emulate`; until then nothing is patched.
    pub(in super::super) fn configure() {
        let value = std::env::var_os(SWITCH);
        let said = said(value.as_deref());
        if said == Said::Unknown {
            let value = value.unwrap_or_default();
            tracing::warn!("{SWITCH}: {value:?} is not a switch word, read as on; use 1 or 0");
        }
        ON.store(said != Said::Off, Relaxed);
    }

    fn tried(at: u64) -> Option<bool> {
        TRIED
            .iter()
            .map(|s| s.load(Relaxed))
            .find(|v| v >> 1 == at)
            .map(|v| v & 1 == 1)
    }

    fn remember(at: u64, patched: bool) -> bool {
        let value = at << 1 | u64::from(patched);
        TRIED
            .iter()
            .any(|s| s.compare_exchange(0, value, Relaxed, Relaxed).is_ok())
    }

    fn forget_patch(at: u64) {
        for s in &TRIED {
            let _ = s.compare_exchange(at << 1 | 1, at << 1, Relaxed, Relaxed);
        }
    }

    /// Whether every place of [`TRIED`] is taken: past that, sites stay
    /// emulated, and no thunk is placed for them.
    fn full() -> bool {
        TRIED.iter().all(|s| s.load(Relaxed) != 0)
    }

    /// Whether the undecodable instruction at `at`, whose bytes begin with
    /// `code`, is a site this module patched: a thread that faulted on its
    /// `insertq` and read the bytes after they changed runs the call by
    /// resuming there. Only where they begin with the call (`E8`), which
    /// cannot fault as the `insertq` did.
    pub(in super::super) fn resumes(at: u64, code: &[u8]) -> bool {
        ON.load(Relaxed) && code.first() == Some(&0xE8) && tried(at) == Some(true)
    }

    /// Replaces the `insertq xmm<dst>, xmm<src>, len, index` at `at`, ending
    /// at `next`, with a call to its thunk ([`layout`]). Tried once per site
    /// (again at its next fault where another thread was changing code):
    /// whether this call replaced it.
    ///
    /// # Safety
    /// `at` is the address of an instruction the processor ran, `next` the
    /// address after it.
    pub(in super::super) unsafe fn patch(
        at: u64,
        next: u64,
        dst: usize,
        src: usize,
        len: u8,
        index: u8,
    ) -> bool {
        if !ON.load(Relaxed) || tried(at).is_some() || full() {
            return false;
        }
        // Tried, never waited for (larp's `REPLACING` swap).
        let one = match super::super::PATCHING.try_lock() {
            Ok(one) => one,
            Err(TryLockError::Poisoned(held)) => held.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        let done = if tried(at).is_none() {
            // SAFETY: forwarded from the caller; this thread holds `PATCHING`.
            let done = unsafe { replace(at, next, dst, src, len, index) };
            if done.is_err() && tried(at).is_none() {
                remember(at, false);
            }
            Some(done)
        } else {
            None
        };
        // Logged with the lock let go: no code change waits for the log.
        drop(one);
        match done {
            Some(Ok(())) => {
                if !ANY.swap(true, Relaxed) {
                    tracing::info!(
                        at = format_args!("{at:#x}"),
                        "console CPU instruction: insertq runs as native code where it \
                         faulted first, not emulated each time (MUD_PATCH_INSERTQ=0 \
                         emulates every one; logged once)"
                    );
                }
                tracing::debug!(
                    at = format_args!("{at:#x}"),
                    "console instruction: insertq calls a native thunk"
                );
                true
            }
            Some(Err(why)) => {
                tracing::debug!(
                    at = format_args!("{at:#x}"),
                    "console instruction: insertq left to emulation: {why}"
                );
                false
            }
            None => false,
        }
    }

    /// [`patch`]'s work, `PATCHING` held.
    ///
    /// # Safety
    /// As [`patch`]'s; the caller holds `PATCHING`.
    unsafe fn replace(
        at: u64,
        next: u64,
        dst: usize,
        src: usize,
        len: u8,
        index: u8,
    ) -> Result<(), &'static str> {
        if full() {
            return Err("no slot left to remember it");
        }
        let n = next.wrapping_sub(at) as usize;
        let (start, width) = span(at, n).ok_or("its bytes cross a 16-byte boundary")?;
        if width == 16 && !std::arch::is_x86_feature_detected!("cmpxchg16b") {
            return Err("no 16-byte compare-exchange");
        }
        if !in_image_code(at) {
            return Err("not code of a mapped image");
        }
        let slot = layout(dst, src, len, index).ok_or("a field past bit 63")?;
        // SAFETY: this thread holds `PATCHING`.
        let thunk = unsafe { place(at, &slot) }?;
        let rel =
            i32::try_from(thunk as i64 - (at as i64 + 5)).map_err(|_| "its thunk out of reach")?;
        let new = site_bytes(rel, n).ok_or("not 6 or 7 bytes")?;
        let mut old = [0u8; 8];
        // SAFETY: the instruction's bytes, which the processor fetched.
        unsafe { std::ptr::copy_nonoverlapping(at as *const u8, old.as_mut_ptr(), n) };
        // Remembered before the bytes change, so that a thread reading them
        // after resumes ([`resumes`]).
        if !remember(at, true) {
            return Err("no slot left to remember it");
        }
        // SAFETY: `start..start + width` holds the site, in an image's code;
        // this thread holds `PATCHING`.
        let written =
            unsafe { exchange(start, width, (at - start) as usize, &old[..n], &new[..n]) };
        if written.is_err() {
            forget_patch(at);
        }
        written
    }

    /// Whether `at` is in executable pages of an image the Windows loader
    /// mapped: the title's and its DLLs are (`crate::windows::load` maps
    /// them as modules), memory of ours (stubs, thunks) is not.
    fn in_image_code(at: u64) -> bool {
        // SAFETY: MEMORY_BASIC_INFORMATION is plain data.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a writable MEMORY_BASIC_INFORMATION.
        let got = unsafe {
            VirtualQuery(
                at as *const _,
                &mut info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        got != 0
            && info.Type == MEM_IMAGE
            && matches!(
                info.Protect & 0xFF,
                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
            )
    }

    /// Writes `slot` into a thunk page within `rel32` reach of `at`, and
    /// registers its two functions' unwind data. Returns the thunk's address.
    ///
    /// # Safety
    /// The caller holds `PATCHING`.
    unsafe fn place(at: u64, slot: &Layout) -> Result<u64, &'static str> {
        let reach = |page: u64| (page as i64 - at as i64).unsigned_abs() < (1 << 31) - 4096;
        let mut page = PAGE.load(Relaxed);
        let mut used = USED.load(Relaxed) as usize;
        if page == 0 || !reach(page) || used + SLOT > 4096 {
            let fresh = crate::tls::near_block(at as usize & !0xFFFF, 0x1_0000, 4096)
                .map_err(|_| "no free page near it")?;
            page = fresh as u64;
            used = 0;
            PAGE.store(page, Relaxed);
        }
        let thunk = page + used as u64;
        let rva = |offset: usize| (thunk - page) as u32 + offset as u32;
        let entry = |begin: usize, end: usize, unwind: usize| IMAGE_RUNTIME_FUNCTION_ENTRY {
            BeginAddress: rva(begin),
            EndAddress: rva(end),
            Anonymous: IMAGE_RUNTIME_FUNCTION_ENTRY_0 {
                UnwindInfoAddress: rva(unwind),
            },
        };
        let table = [
            entry(0, slot.ret, slot.unwind),
            entry(slot.ret, slot.ret + 1, slot.unwind_ret),
        ];
        // The entries live in the slot, as long as the code they describe
        // (the page is never freed: the title calls into it to the end).
        let functions = (thunk + slot.functions as u64) as *mut IMAGE_RUNTIME_FUNCTION_ENTRY;
        let mut was = 0;
        // SAFETY: our page; the slot from `used` on is unused, and
        // `functions` is 4-aligned within it. The page stays executable while
        // it is written (other threads may be running its earlier thunks);
        // nothing runs the new slot before the site's bytes change.
        unsafe {
            if VirtualProtect(page as _, 4096, PAGE_EXECUTE_READWRITE, &mut was) == 0 {
                return Err("its thunk page cannot be written");
            }
            std::ptr::copy_nonoverlapping(slot.bytes.as_ptr(), thunk as *mut u8, slot.bytes.len());
            std::ptr::copy_nonoverlapping(table.as_ptr(), functions, 2);
            VirtualProtect(page as _, 4096, PAGE_EXECUTE_READ, &mut was);
            FlushInstructionCache(GetCurrentProcess(), thunk as _, SLOT);
        }
        USED.store((used + SLOT) as u64, Relaxed);
        // SAFETY: the entries stay in the page, which holds their code.
        if !unsafe { RtlAddFunctionTable(functions, 2, page) } {
            return Err("its unwind data was refused");
        }
        Ok(thunk)
    }

    /// Replaces `old` with `new` at `offset` in the aligned `width` bytes at
    /// `start`, in one compare-exchange.
    ///
    /// # Safety
    /// `start..start + width` is code of the process; the caller holds
    /// `PATCHING` (another code change would take this one's loosened
    /// protection for the page's own).
    unsafe fn exchange(
        start: u64,
        width: usize,
        offset: usize,
        old: &[u8],
        new: &[u8],
    ) -> Result<(), &'static str> {
        use std::sync::atomic::Ordering::SeqCst;
        let word = start as *mut u8;
        let mut was = 0;
        // SAFETY: code of the process (whole pages are protected).
        if unsafe { VirtualProtect(word.cast(), width, PAGE_EXECUTE_READWRITE, &mut was) } == 0 {
            return Err("its protection cannot be changed");
        }
        let swap = |now: u128, next: u128| -> u128 {
            if width == 8 {
                // SAFETY: aligned, mapped and now writable.
                let cell = unsafe { AtomicU64::from_ptr(word.cast()) };
                u128::from(
                    cell.compare_exchange(now as u64, next as u64, SeqCst, SeqCst)
                        .unwrap_or_else(|v| v),
                )
            } else {
                // SAFETY: as above, aligned to 16.
                unsafe { std::arch::x86_64::cmpxchg16b(word.cast(), now, next, SeqCst, SeqCst) }
            }
        };
        // Exchanging 0 for 0 reads the span whole.
        let now = swap(0, 0);
        let mut bytes = now.to_le_bytes();
        let result = if bytes[offset..offset + old.len()] != *old {
            Err("its bytes are not the instruction's")
        } else {
            bytes[offset..offset + new.len()].copy_from_slice(new);
            if swap(now, u128::from_le_bytes(bytes)) == now {
                Ok(())
            } else {
                Err("its bytes changed meanwhile")
            }
        };
        // SAFETY: restoring the protection found; flushing what changed.
        unsafe {
            VirtualProtect(word.cast(), width, was, &mut was);
            FlushInstructionCache(GetCurrentProcess(), word.cast(), width);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{EPILOG, PROLOG, SLOT, Said, layout, said, site_bytes, span};

    #[test]
    fn a_site_becomes_a_call_and_a_nop_of_its_length() {
        assert_eq!(
            site_bytes(0x1234, 6),
            Some([0xE8, 0x34, 0x12, 0, 0, 0x90, 0, 0])
        );
        assert_eq!(
            site_bytes(-5, 7),
            Some([0xE8, 0xFB, 0xFF, 0xFF, 0xFF, 0x66, 0x90, 0])
        );
        assert_eq!(site_bytes(0, 5), None);
        assert_eq!(site_bytes(0, 8), None);
    }

    #[test]
    fn a_span_holds_the_site_or_there_is_none() {
        assert_eq!(span(0x1000, 7), Some((0x1000, 8)));
        assert_eq!(span(0x1003, 6), Some((0x1000, 16)));
        assert_eq!(span(0x1006, 6), Some((0x1000, 16)));
        assert_eq!(span(0x100A, 6), Some((0x1008, 8)));
        assert_eq!(span(0x100B, 6), None);
    }

    #[test]
    fn fields_past_bit_63_are_left_to_emulation() {
        assert!(layout(1, 2, 16, 56).is_none());
        assert!(layout(1, 2, 0, 1).is_none());
        assert!(layout(1, 2, 0, 0).is_some());
        assert!(layout(16, 2, 8, 0).is_none());
    }

    /// The switch reads as larp's switch words: on unless it says off.
    #[test]
    fn the_switch_is_on_unless_it_says_off() {
        use std::ffi::OsStr;
        assert_eq!(said(None), Said::Unset);
        for off in ["0", "off", "FALSE", "no", "", " 0 "] {
            assert_eq!(said(Some(OsStr::new(off))), Said::Off, "{off:?}");
        }
        for on in ["1", "on", "True", "yes", " yes "] {
            assert_eq!(said(Some(OsStr::new(on))), Said::On, "{on:?}");
        }
        assert_eq!(said(Some(OsStr::new("2"))), Said::Unknown);
    }

    /// The unwind data says what the thunk does to the stack: 16 bytes
    /// allocated by a 5-byte prolog, nothing at the `ret`.
    #[test]
    fn the_unwind_data_matches_the_prolog() {
        for (dst, src) in [(1, 2), (9, 14), (0, 0)] {
            let slot = layout(dst, src, 8, 0).expect("a thunk");
            assert_eq!(slot.bytes[..5], PROLOG);
            assert_eq!(slot.bytes[slot.ret], 0xC3);
            assert_eq!(slot.bytes[slot.ret - 5..slot.ret], EPILOG);
            assert_eq!(
                slot.bytes[slot.unwind..slot.unwind + 8],
                [0x01, 5, 1, 0, 5, 0x12, 0, 0]
            );
            assert_eq!(
                slot.bytes[slot.unwind_ret..slot.unwind_ret + 4],
                [0x01, 0, 0, 0]
            );
            assert_eq!(
                (slot.unwind % 4, slot.unwind_ret % 4, slot.functions % 4),
                (0, 0, 0)
            );
            assert!(slot.functions + 24 <= SLOT);
        }
    }

    /// Runs each thunk natively, for the title's fields and the edges, with
    /// register pairs across xmm0..xmm15, against the emulator's `insertq`:
    /// every other XMM register, the flags and the stack pointer unchanged.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn thunks_do_what_the_emulator_does_and_keep_everything_else() {
        use std::arch::x86_64::__m128i;
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        // The title's fields (1.0.2.1), a whole quadword, and the edges.
        let fields = [
            (8u8, 0u8),
            (0x18, 0),
            (0x10, 0x10),
            (0x10, 0x30),
            (8, 8),
            (8, 0x10),
            (8, 0x18),
            (0, 0),
            (1, 63),
            (63, 1),
        ];
        // (dst, src): the title's, src == dst, and REX on either side.
        let pairs = [
            (1usize, 2usize),
            (0, 0),
            (9, 7),
            (14, 13),
            (0, 1),
            (8, 12),
            (5, 5),
            (15, 0),
        ];
        let (d0, s0) = (0x0123_4567_89AB_CDEFu64, 0xFEDC_BA98_7654_3210u64);
        // SAFETY: one RWX test page.
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as *mut u8;
        assert!(!page.is_null());
        let m = |v: [u64; 2]| -> __m128i {
            // SAFETY: both are 16 bytes of plain data.
            unsafe { std::mem::transmute(v) }
        };
        let back = |v: __m128i| -> [u64; 2] {
            // SAFETY: as above.
            unsafe { std::mem::transmute(v) }
        };
        for &(len, index) in &fields {
            for &(dst, src) in &pairs {
                let slot = layout(dst, src, len, index).expect("a thunk");
                // SAFETY: the slot fits the page.
                unsafe {
                    std::ptr::copy_nonoverlapping(slot.bytes.as_ptr(), page, slot.bytes.len())
                };
                let mut regs = [[0u64; 2]; 16];
                for (r, v) in regs.iter_mut().enumerate() {
                    *v = [0x0101_0101_0101_0101 * (r as u64 + 1), !(r as u64)];
                }
                regs[src] = [s0, 0x7777];
                if dst != src {
                    regs[dst] = [d0, 0x5555];
                }
                let want = super::super::decode::insertq(regs[dst][0], regs[src][0], len, index);
                let mut x = regs.map(m);
                let (flags_in, flags_out, rsp_in, rsp_out): (u64, u64, u64, u64);
                // SAFETY: the thunk is called, uses 16 bytes of stack below
                // its return address, and returns.
                unsafe {
                    std::arch::asm!(
                        "stc",
                        "pushfq", "pop {fi}",
                        "mov {ri}, rsp",
                        "call {thunk}",
                        "mov {ro}, rsp",
                        "pushfq", "pop {fo}",
                        thunk = in(reg) page,
                        fi = out(reg) flags_in, fo = out(reg) flags_out,
                        ri = out(reg) rsp_in, ro = out(reg) rsp_out,
                        inout("xmm0") x[0], inout("xmm1") x[1], inout("xmm2") x[2], inout("xmm3") x[3],
                        inout("xmm4") x[4], inout("xmm5") x[5], inout("xmm6") x[6], inout("xmm7") x[7],
                        inout("xmm8") x[8], inout("xmm9") x[9], inout("xmm10") x[10], inout("xmm11") x[11],
                        inout("xmm12") x[12], inout("xmm13") x[13], inout("xmm14") x[14], inout("xmm15") x[15],
                    );
                }
                for (r, v) in x.into_iter().map(back).enumerate() {
                    let expected = if r == dst { [want, 0] } else { regs[r] };
                    assert_eq!(
                        v, expected,
                        "xmm{r} after insertq xmm{dst}, xmm{src}, {len}, {index}"
                    );
                }
                assert_eq!(flags_out, flags_in, "flags");
                assert_eq!(rsp_out, rsp_in, "stack pointer");
            }
        }
        // SAFETY: frees the test page.
        unsafe { VirtualFree(page as _, 0, MEM_RELEASE) };
    }

    /// What one `insertq` costs emulated (its `#UD` through a vectored
    /// handler into `console_insn::emulate`, as in the title) and as a call
    /// to its thunk, on this host. Only meaningful without SSE4a. Run with
    /// `cargo test -p mudskipper-loader --release -- --ignored --nocapture insertq_cost`.
    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn insertq_cost_emulated_and_as_a_thunk() {
        use std::time::Instant;
        use windows_sys::Win32::Foundation::EXCEPTION_ILLEGAL_INSTRUCTION;
        use windows_sys::Win32::System::Diagnostics::Debug::{
            AddVectoredExceptionHandler, EXCEPTION_POINTERS, RemoveVectoredExceptionHandler,
        };
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
            // SAFETY: the system passes the exception being dispatched.
            unsafe {
                if (*(*info).ExceptionRecord).ExceptionCode != EXCEPTION_ILLEGAL_INSTRUCTION {
                    return 0;
                }
                super::super::emulate(&mut *(*info).ContextRecord)
            }
        }
        let sse4a = std::arch::x86_64::__cpuid(0x8000_0001).ecx & 1 << 6 != 0;
        if sse4a {
            eprintln!("insertq cost: this host has SSE4a, nothing faults");
            return;
        }
        // SAFETY: one RWX test page.
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as *mut u8;
        assert!(!page.is_null());
        // The title's `insertq xmm1, xmm2, 8, 0x18` (as at +0x55B1811, there xmm1, xmm1), then `ret`.
        let site: [u8; 7] = [0xF2, 0x0F, 0x78, 0xCA, 0x08, 0x18, 0xC3];
        let slot = layout(1, 2, 8, 0x18).expect("a thunk");
        // SAFETY: both fit the page: the site at 0, the thunk at 0x100.
        unsafe {
            std::ptr::copy_nonoverlapping(site.as_ptr(), page, site.len());
            std::ptr::copy_nonoverlapping(slot.bytes.as_ptr(), page.add(0x100), slot.bytes.len());
        }
        let run = |target: u64, n: u32| -> f64 {
            let start = Instant::now();
            for _ in 0..n {
                // SAFETY: each target is a callable leaf ending in `ret`; xmm1 and xmm2 are declared clobbered.
                unsafe {
                    std::arch::asm!("call {t}", t = in(reg) target, out("xmm1") _, out("xmm2") _);
                }
            }
            start.elapsed().as_secs_f64() * 1e9 / f64::from(n)
        };
        // SAFETY: first in the chain, removed below.
        let veh = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
        assert!(!veh.is_null());
        let (emulated, thunk) = (page as u64, page as u64 + 0x100);
        run(emulated, 1_000);
        run(thunk, 100_000);
        for round in 1..=5 {
            let e = run(emulated, 20_000);
            let t = run(thunk, 2_000_000);
            eprintln!(
                "insertq cost round {round}: emulated {e:.0} ns, thunk {t:.2} ns, {:.0}x",
                e / t
            );
        }
        // SAFETY: the handler added above; the test page.
        unsafe {
            RemoveVectoredExceptionHandler(veh);
            VirtualFree(page as _, 0, MEM_RELEASE);
        }
    }
}
