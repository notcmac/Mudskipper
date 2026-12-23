//! Static TLS of an executable mapped as a DLL.
//!
//! An exe always gets TLS index 0, so title code reaches its thread-local
//! block as `mov r64, gs:[0x58]` (the thread's TLS array) followed by
//! `[r64]`, without reading `_tls_index`. Mapped as a DLL, the image gets
//! another index. Every such load is turned into a call to a thunk that
//! yields `&array[index]` instead, and the image's `_tls_index` (which CRT
//! code does read, and adds to the array pointer) is set to 0.
//!
//! What the redirect changed can be told apart (`title_code_before_tls`), so
//! that a check of the title's code can be made against the bytes its image
//! was built with. This part (`Rewrite`, `rewrites_between`,
//! `before_rewrites`, `title_code_before_tls`, `redirect_loads`,
//! `dirty_page_runs` and their tests) is ported from LARP More Better v0.8.1
//! (commit 82a3657, crates/larp-loader/src/tls.rs, GPL-3.0-or-later;
//! 2026-12-22): Beer RR's check of the title's code asks it. Changed: LARP
//! More Better copies every code section (100 MB) at each start and keeps a
//! log of the title's 53,246 loads; here nothing is copied or kept but the
//! thunks' address, and the loads are found again in the bytes asked about.
//!
//! [`direct`] turns the calls it can prove back into plain loads, unless
//! `CMAC_TLS_DIRECT=0`.

pub(crate) mod direct;

use std::ffi::c_void;
use std::ops::Range;

use anyhow::{Result, bail};
use cmac_pe::ImageInfo;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE,
    VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const TLS64_ADDRESS_OF_INDEX: usize = 16;
/// `mov r64, gs:[0x58]` is `65 REX 8B ModRM 25 58 00 00 00`.
const LOAD_LEN: usize = 9;
const THUNK_SIZE: usize = 32;
const CODE_PAGE: usize = 4096;

/// The TLS index the OS gave the title's image (`u32::MAX`: none yet).
static TITLE_INDEX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// The thunks the title's loads were turned to ([`redirect`]); 0 where none was.
static THUNKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One run of title code [`redirect`] changed: the bytes it found at `at` and the bytes it wrote there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    pub at: usize,
    pub original: Box<[u8]>,
    pub written: Box<[u8]>,
}

/// The runs where `now` differs from `orig` (both mapped at `at`), runs closer than one load apart joined into one.
pub fn rewrites_between(at: usize, orig: &[u8], now: &[u8]) -> Vec<Rewrite> {
    assert_eq!(orig.len(), now.len());
    let mut runs: Vec<Range<usize>> = Vec::new();
    for page in dirty_page_runs(orig, now, CODE_PAGE) {
        for i in page.filter(|&i| orig[i] != now[i]) {
            match runs.last_mut() {
                Some(run) if i - run.end < LOAD_LEN => run.end = i + 1,
                _ => runs.push(i..i + 1),
            }
        }
    }
    runs.into_iter()
        .map(|run| Rewrite { at: at + run.start, original: orig[run.clone()].into(), written: now[run].into() })
        .collect()
}

/// `live` (mapped at `at`) with every run of the sorted `log` whose written bytes still stand put back to its original bytes.
pub fn before_rewrites(at: usize, live: &[u8], log: &[Rewrite]) -> Vec<u8> {
    let end = at + live.len();
    let mut view = live.to_vec();
    let first = log.partition_point(|r| r.at + r.written.len() <= at);
    for r in log[first..].iter().take_while(|r| r.at < end) {
        let (lo, hi) = (r.at.max(at), (r.at + r.written.len()).min(end));
        let (logged, here) = (lo - r.at..hi - r.at, lo - at..hi - at);
        if live[here.clone()] == r.written[logged.clone()] {
            view[here].copy_from_slice(&r.original[logged]);
        }
    }
    view
}

/// The title's code at `at` as its image held it before [`redirect`] rewrote its TLS loads, read from the `live` bytes there.
pub fn title_code_before_tls(at: usize, live: &[u8]) -> Vec<u8> {
    // (First what the direct reads, `CMAC_TLS_DIRECT`, wrote over the redirect's calls, taken back out; without it, `live` itself.
    // Merged 2026-12-22.)
    let live = direct::title_code_as_loaded(at, live);
    before_rewrites(at, &live, &loads_redirected(at, &live, THUNKS.load(std::sync::atomic::Ordering::Relaxed)))
}

/// The loads [`patch`] turned into calls to `thunks` that lie whole in `live` (mapped at `at`): which
/// thunk is called says which register was loaded, and so the bytes that stood there. (This engine's
/// own, in place of a log of every load; 2026-12-22.)
fn loads_redirected(at: usize, live: &[u8], thunks: usize) -> Vec<Rewrite> {
    let mut log = Vec::new();
    let mut i = 0;
    while thunks != 0 && i + LOAD_LEN <= live.len() {
        let here = &live[i..i + LOAD_LEN];
        let to = (at + i + 5).wrapping_add_signed(i32::from_le_bytes([here[1], here[2], here[3], here[4]]) as isize);
        let into = to.wrapping_sub(thunks);
        let reg = (into / THUNK_SIZE) as u8;
        if here[0] == 0xE8 && here[5..] == [0x0F, 0x1F, 0x40, 0x00] && into < 16 * THUNK_SIZE && into % THUNK_SIZE == 0 && reg != 4 {
            let load = [0x65, 0x48 | (reg >> 3) << 2, 0x8B, (reg & 7) << 3 | 4, 0x25, 0x58, 0, 0, 0];
            log.push(Rewrite { at: at + i, original: load.into(), written: here.into() });
            i += LOAD_LEN;
        } else {
            i += 1;
        }
    }
    log
}

/// Rewrites every `mov r64, gs:[0x58]` in `code` (mapped at `at`) as a call into `thunks`, as the
/// zero-index redirect does, and returns the loads patched with the runs it changed. For tests of
/// what reads the title's code: it copies `code`, which [`redirect`] does not.
pub fn redirect_loads(code: &mut [u8], at: usize, thunks: usize) -> Result<(usize, Vec<Rewrite>)> {
    let orig = code.to_vec();
    let patched = patch(code, at, thunks)?;
    Ok((patched, rewrites_between(at, &orig, code)))
}

/// Coalesces adjacent changed pages, clipping the last run to the section size.
fn dirty_page_runs(orig: &[u8], planned: &[u8], page_size: usize) -> Vec<Range<usize>> {
    assert_eq!(orig.len(), planned.len());
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (page, (before, after)) in orig.chunks(page_size).zip(planned.chunks(page_size)).enumerate() {
        if before == after {
            continue;
        }
        let start = page * page_size;
        let end = start + before.len();
        if let Some(last) = runs.last_mut().filter(|last| last.end == start) {
            last.end = end;
        } else {
            runs.push(start..end);
        }
    }
    runs
}

/// The slot of the thread's TLS array that holds the title's static TLS
/// block (`gs:[0x58]` then `[index]`): what the title's `[gs:58h][0]`
/// reads once its loads are redirected. `None` before the image is mapped,
/// or if it has no static TLS.
pub fn title_tls_index() -> Option<u32> {
    let index = TITLE_INDEX.load(std::sync::atomic::Ordering::Relaxed);
    (index != u32::MAX).then_some(index)
}

/// The calling thread's block of the title's static TLS: what the title's
/// redirected `[gs:58h][0]` loads reach, taken from the slot
/// [`title_tls_index`] names. `None` before the image is mapped, if it has
/// no static TLS, or on a thread whose TLS array or block is not allocated;
/// never another slot, since slot 0 belongs to another module and a title
/// offset there lands past that module's block. (From LARP More Better
/// v0.8.1, 82a3657, GPL-3.0-or-later, `crates/larp-loader/src/tls.rs`; for
/// `cmac_hle::water_order`, 2026-12-22.)
pub fn title_tls_block() -> Option<usize> {
    let index = title_tls_index()?;
    let array: usize;
    // SAFETY: the thread's TLS array pointer (TEB+0x58), a plain load.
    unsafe {
        std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags))
    };
    if array == 0 {
        return None;
    }
    // SAFETY: the array has a slot for every TLS index of the process, and
    // `index` is the one the OS gave the title's image.
    let block = unsafe { ((array + index as usize * 8) as *const usize).read() };
    (block != 0).then_some(block)
}

/// Redirects the image's TLS-array loads if the OS gave it an index other
/// than 0. Returns the number of loads patched.
///
/// # Safety
/// `base` is the image `info` describes, mapped and not yet running.
pub(crate) unsafe fn redirect(base: usize, info: &ImageInfo) -> Result<usize> {
    let Some(tls) = &info.tls else { return Ok(0) };
    // SAFETY: the TLS directory and the index it points to are in the image;
    // the OS relocated the pointer and wrote the index.
    let index_at = unsafe {
        ((base + tls.directory_rva as usize + TLS64_ADDRESS_OF_INDEX) as *const usize).read()
    } as *mut u32;
    // SAFETY: as above.
    let index = unsafe { index_at.read() };
    TITLE_INDEX.store(index, std::sync::atomic::Ordering::Relaxed);
    if index == 0 {
        return Ok(0);
    }
    let thunks = thunks(near(base, info.size_of_image as usize)?, index)?;
    let mut patched = 0;
    for section in info
        .sections
        .iter()
        .filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0)
    {
        let start = base + section.rva as usize;
        let len = section.virtual_size as usize;
        let mut old = 0;
        // SAFETY: the section is part of the mapped image.
        if unsafe { VirtualProtect(start as _, len, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
            bail!(
                "VirtualProtect(code) failed: {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: writable now, and no title code runs yet.
        let code = unsafe { std::slice::from_raw_parts_mut(start as *mut u8, len) };
        let patched_here = patch(code, start, thunks);
        // SAFETY: restoring the protection we changed; flushing our own code.
        unsafe {
            VirtualProtect(start as _, len, old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), start as _, len);
        }
        patched += patched_here?;
    }
    THUNKS.store(thunks, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: see `index_at`; `.data` is writable.
    unsafe { index_at.write(0) };
    tracing::debug!(index, patched, "static TLS: redirected");
    Ok(patched)
}

/// Rewrites each `mov r64, gs:[0x58]` in `code` (at address `at`) as
/// `call thunks[r]; nop4`. `thunks` must be within 2 GiB of `code`; if a
/// thunk is out of `rel32` reach, bails before writing that site's bytes
/// (sites patched earlier in `code` stay patched).
fn patch(code: &mut [u8], at: usize, thunks: usize) -> Result<usize> {
    let mut count = 0;
    let mut i = 0;
    while i + LOAD_LEN <= code.len() {
        let c = &code[i..i + LOAD_LEN];
        let rex = c[1];
        let reg = usize::from((c[3] >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
        // shortcut: a byte match, not a decode. In the title all
        // 53,246 hits are instruction starts and none is missed (checked
        // against a full disassembly); decode .text if a title shows one.
        if c[0] == 0x65
            && (rex == 0x48 || rex == 0x4C)
            && c[2] == 0x8B
            && c[3] & 0xC7 == 0x04
            && c[4..] == [0x25, 0x58, 0, 0, 0]
            && reg != 4
        {
            let rel = (thunks + reg * THUNK_SIZE) as i64 - (at + i + 5) as i64;
            let Ok(rel) = i32::try_from(rel) else {
                bail!("TLS thunk out of rel32 reach");
            };
            code[i] = 0xE8;
            code[i + 1..i + 5].copy_from_slice(&rel.to_le_bytes());
            code[i + 5..i + 9].copy_from_slice(&[0x0F, 0x1F, 0x40, 0x00]);
            count += 1;
            i += LOAD_LEN;
        } else {
            i += 1;
        }
    }
    Ok(count)
}

/// Fills `block` with one thunk per register: `mov r, gs:[0x58];
/// lea r, [r + index * 8]; ret` (flags untouched, like the load it replaces).
fn thunks(block: *mut u8, index: u32) -> Result<usize> {
    let disp = (index * 8).to_le_bytes();
    for reg in 0..16u8 {
        let (r, low) = (reg >> 3, reg & 7);
        let mut code = vec![0x65, 0x48 | r << 2, 0x8B, low << 3 | 4, 0x25, 0x58, 0, 0, 0];
        code.extend([0x48 | r << 2 | r, 0x8D, 0x80 | low << 3 | low]);
        if low == 4 {
            code.push(0x24); // SIB: [r12 + disp32]
        }
        code.extend(disp);
        code.push(0xC3);
        // SAFETY: `block` holds 16 thunks and is still writable.
        unsafe {
            std::ptr::copy_nonoverlapping(
                code.as_ptr(),
                block.add(usize::from(reg) * THUNK_SIZE),
                code.len(),
            )
        };
    }
    let mut old = 0;
    // SAFETY: `block` is our allocation of one page.
    if unsafe { VirtualProtect(block as _, 4096, PAGE_EXECUTE_READ, &mut old) } == 0 {
        bail!(
            "VirtualProtect(TLS thunks) failed: {}",
            std::io::Error::last_os_error()
        );
    }
    // The block now contains executable code; flush it before the first call.
    unsafe {
        FlushInstructionCache(GetCurrentProcess(), block as _, 4096);
    }
    Ok(block as usize)
}

/// One writable page within `rel32` reach of `[base, base + size)`. Leaked:
/// title code calls into it for the life of the process (these thunks, and
/// the blocks of `crate::detour`).
pub(crate) fn near(base: usize, size: usize) -> Result<*mut u8> {
    near_block(base, size, 4096)
}

/// `len` writable, zeroed bytes within `rel32` reach of `[base, base +
/// size)`, leaked like [`near`]'s page.
pub(crate) fn near_block(base: usize, size: usize, len: usize) -> Result<*mut u8> {
    const GRANULE: usize = 0x1_0000;
    // The search spans 1 GiB each side, so every call site stays in reach.
    if size >= 1 << 30 {
        bail!("image too large for a page of ours within rel32 reach");
    }
    let above = (base + size).next_multiple_of(GRANULE);
    for k in 0..(1usize << 14) {
        for hint in [
            base.checked_sub(len.next_multiple_of(GRANULE) + k * GRANULE),
            Some(above + k * GRANULE),
        ] {
            let Some(hint) = hint else { continue };
            // SAFETY: a fresh allocation at a free address, or null.
            let p = unsafe {
                VirtualAlloc(
                    hint as *const c_void,
                    len,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if !p.is_null() {
                return Ok(p.cast());
            }
        }
    }
    bail!("no free page near the image")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mov rax, gs:[0x58]` (REX.W), the load `patch` rewrites.
    const LOAD: [u8; LOAD_LEN] = [0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0];

    fn buffer() -> Vec<u8> {
        let mut code = vec![0xCC; 16];
        code[..LOAD_LEN].copy_from_slice(&LOAD);
        code
    }

    #[test]
    fn patch_rewrites_load_within_reach() {
        let at = 0x0000_7FF6_8000_0000;
        let thunks = 0x0000_7FF6_9000_0000;
        let mut code = buffer();
        let count = patch(&mut code, at, thunks).unwrap();
        assert_eq!(count, 1);
        assert_eq!(code[0], 0xE8);
        let rel = thunks as i64 - (at + 5) as i64;
        assert_eq!(code[1..5], i32::try_from(rel).unwrap().to_le_bytes());
        assert_eq!(code[5..9], [0x0F, 0x1F, 0x40, 0x00]);
    }

    #[test]
    fn patch_targets_register_specific_thunk_slot_and_skips_rsp() {
        let at = 0x0000_7FF6_8000_0000;
        let thunks = 0x0000_7FF6_9000_0000;
        let rcx_load = [0x65, 0x48, 0x8B, 0x0C, 0x25, 0x58, 0, 0, 0]; // reg = 1
        let rsp_load = [0x65, 0x48, 0x8B, 0x24, 0x25, 0x58, 0, 0, 0]; // reg = 4 (skipped)
        let r8_load = [0x65, 0x4C, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0]; // reg = 8
        let mut code = vec![0xCC; 32];
        code[0..9].copy_from_slice(&rcx_load);
        code[9..18].copy_from_slice(&rsp_load);
        code[18..27].copy_from_slice(&r8_load);

        let count = patch(&mut code, at, thunks).unwrap();
        assert_eq!(count, 2);

        let rel_rcx = (thunks + THUNK_SIZE) as i64 - (at + 5) as i64;
        assert_eq!(code[0], 0xE8);
        assert_eq!(code[1..5], i32::try_from(rel_rcx).unwrap().to_le_bytes());
        assert_eq!(code[5..9], [0x0F, 0x1F, 0x40, 0x00]);

        assert_eq!(code[9..18], rsp_load);

        let rel_r8 = (thunks + 8 * THUNK_SIZE) as i64 - (at + 18 + 5) as i64;
        assert_eq!(code[18], 0xE8);
        assert_eq!(code[19..23], i32::try_from(rel_r8).unwrap().to_le_bytes());
        assert_eq!(code[23..27], [0x0F, 0x1F, 0x40, 0x00]);
    }

    #[test]
    fn patch_bails_without_writing_when_thunk_out_of_reach() {
        let at = 0x0000_7FF6_8000_0000;
        let thunks = 0x0000_01A0_0000_0000; // |rel| > 2^31
        let mut code = buffer();
        let before = code.clone();
        let err = patch(&mut code, at, thunks).unwrap_err();
        assert!(err.to_string().contains("rel32"), "{err}");
        assert_eq!(code, before, "code must be untouched on bail");
    }

    #[test]
    fn dirty_page_runs_skip_unchanged_pages() {
        let orig = vec![0; 3 * CODE_PAGE];
        let mut planned = orig.clone();
        assert!(dirty_page_runs(&[], &[], CODE_PAGE).is_empty());
        assert!(dirty_page_runs(&orig, &planned, CODE_PAGE).is_empty());
        planned[CODE_PAGE + 3] = 1;
        assert_eq!(
            dirty_page_runs(&orig, &planned, CODE_PAGE),
            vec![CODE_PAGE..2 * CODE_PAGE],
        );
    }

    #[test]
    fn dirty_page_runs_coalesce_and_clip_the_tail() {
        let orig = vec![0; 3 * CODE_PAGE + 17];
        let mut planned = orig.clone();
        planned[CODE_PAGE - 1] = 1;
        planned[CODE_PAGE] = 2;
        planned[orig.len() - 1] = 3;
        assert_eq!(
            dirty_page_runs(&orig, &planned, CODE_PAGE),
            vec![0..2 * CODE_PAGE, 3 * CODE_PAGE..orig.len()],
        );
        planned[2 * CODE_PAGE] = 4;
        assert_eq!(dirty_page_runs(&orig, &planned, CODE_PAGE), vec![0..orig.len()]);
    }

    /// `mov rax, gs:[0x58]`
    const LOAD_RAX: [u8; LOAD_LEN] = [0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0, 0, 0];

    #[test]
    fn the_zero_index_redirect_logs_each_load_it_rewrites() {
        let at = 0x7ff6_1000_0000;
        let loads = [5, CODE_PAGE - 4, 2 * CODE_PAGE + 100];
        let mut code = vec![0x90; 3 * CODE_PAGE];
        for off in loads {
            code[off..off + LOAD_LEN].copy_from_slice(&LOAD_RAX);
        }
        let orig = code.clone();
        let (patched, log) = redirect_loads(&mut code, at, at + 4 * CODE_PAGE).unwrap();
        assert_eq!(patched, loads.len());
        assert_eq!(log.iter().map(|r| r.at).collect::<Vec<_>>(), loads.map(|off| at + off));
        for r in &log {
            assert_eq!(r.written[0], 0xE8);
            assert_eq!(&r.original[..], &LOAD_RAX[..r.original.len()]);
        }
        assert_ne!(code, orig);
        assert_eq!(before_rewrites(at, &code, &log), orig);
    }

    /// (This engine's own, 2026-12-22.) Every register's load is found again without a log; a call
    /// elsewhere, a changed byte and a load cut by the window's edge stay as they are.
    #[test]
    fn a_redirected_load_is_told_by_the_thunk_it_calls() {
        let (at, thunks) = (0x7ff6_3000_0000, 0x7ff6_2fff_0000);
        let mut code = vec![0x90; 16 * 20];
        for reg in 0..16u8 {
            let off = usize::from(reg) * 20 + 3;
            let load = [0x65, 0x48 | (reg >> 3) << 2, 0x8B, (reg & 7) << 3 | 4, 0x25, 0x58, 0, 0, 0];
            code[off..off + LOAD_LEN].copy_from_slice(&load);
        }
        let orig = code.clone();
        // `rsp` is never loaded so, and is left alone.
        assert_eq!(patch(&mut code, at, thunks).unwrap(), 15);
        let log = loads_redirected(at, &code, thunks);
        assert_eq!(log.len(), 15);
        assert_eq!(before_rewrites(at, &code, &log), orig);

        assert!(loads_redirected(at, &code, 0).is_empty());
        assert!(loads_redirected(at, &code, thunks + 1).is_empty());
        assert!(loads_redirected(at, &code[4..12], thunks).is_empty());
        for byte in 3..3 + LOAD_LEN {
            let mut other = code.clone();
            other[byte] ^= 0x5A;
            assert_ne!(before_rewrites(at, &other, &loads_redirected(at, &other, thunks)), orig, "{byte}");
        }
        // No image was redirected in this test: nothing to put back.
        assert_eq!(title_code_before_tls(at, &code), code);
    }

    #[test]
    fn the_rewrite_log_gives_back_the_original_code_and_nothing_a_later_write_changed() {
        let at = 0x7ff6_2000_0000;
        let mut orig: Vec<u8> = (0..3 * CODE_PAGE).map(|i| (i * 7 % 251) as u8).collect();
        for off in [5, CODE_PAGE - 4, 2 * CODE_PAGE + 100] {
            orig[off..off + LOAD_LEN].copy_from_slice(&LOAD_RAX);
        }
        let mut planned = orig.clone();
        redirect_loads(&mut planned[..2 * CODE_PAGE], at, at + 4 * CODE_PAGE).unwrap();
        planned[CODE_PAGE + 40..CODE_PAGE + 45].copy_from_slice(&[0x0F, 0x1F, 0x44, 0x00, 0x00]);
        planned[2 * CODE_PAGE + 100] = 0xE8;
        planned[2 * CODE_PAGE + 3000] ^= 0x01;
        let log = rewrites_between(at, &orig, &planned);
        assert_eq!(before_rewrites(at, &planned, &log), orig);
        for lo in (0..planned.len()).step_by(37) {
            let hi = (lo + 85).min(planned.len());
            assert_eq!(before_rewrites(at + lo, &planned[lo..hi], &log), orig[lo..hi], "{lo:#x}");
        }
        let near_a_run = |i: usize| log.iter().any(|r| i + 4 >= r.at - at && i < r.at - at + r.written.len() + 4);
        for i in (0..planned.len()).filter(|&i| near_a_run(i) || i % 509 == 0) {
            let mut tampered = planned.clone();
            tampered[i] ^= 0x5A;
            let view = before_rewrites(at, &tampered, &log);
            assert_ne!(view, orig, "a write at {i:#x} slipped through");
        }
    }
}
