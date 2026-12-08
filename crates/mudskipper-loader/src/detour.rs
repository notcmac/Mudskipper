//! Detours: our code in place of a title function, which stays callable.
//! Ported from larp (cnf-amd 2026.12.05-amd-4.2,
//! `larp-loader/src/detour.rs`, GPL-3.0-or-later), with tests of ours; the
//! per-build table of what is placed is `mudskipper_game::hooks`.
//!
//! ```text
//! function:  jmp relay              ; E9 rel32, over its first instructions
//! relay:     jmp [rip+0]; <hook>    ; FF 25 00000000, imm64
//! original:  <the instructions the jump displaced>
//!            jmp [rip+0]; <function + their length>
//! ```
//!
//! The relay and the copy lie in a page of ours within reach of a 32-bit
//! jump of the function (as the TLS thunks do, `crate::tls`); the hook may
//! lie anywhere. Calling `original` runs the function as it was: no
//! register is touched on either way, and from the end of the displaced
//! instructions on the function's frame and unwind data are its own (a
//! stack walk from inside it passes through the hook's frame to the
//! title's caller). The copy itself has no unwind data: a walk of a thread
//! caught in those few instructions reads it as a leaf.
//!
//! shortcut: there is no instruction decoder here. The caller names the
//! displaced bytes (whole instructions, five bytes or more, from the
//! disassembly of the one build the hook is for), and they are compared
//! with the image before anything is written, so another build is refused
//! and not broken. A moved instruction needs one thing changed, a
//! RIP-relative displacement, and the caller says where those lie.
//! Relative branches and calls cannot be displaced, nor can instructions
//! another branch of the function jumps to.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// `jmp [rip+0]`, followed by the address.
const JUMP: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
const JUMP_LEN: usize = JUMP.len() + 8;
/// The most bytes a detour displaces: a five-byte jump can end inside an
/// instruction of up to fifteen.
const MAX_DISPLACED: usize = 19;
/// One detour's room in a page: the relay, the copy and the jump back.
const SLOT: usize = (JUMP_LEN + MAX_DISPLACED + JUMP_LEN).next_multiple_of(16);
const PAGE: usize = 0x1000;
/// How far from a function a page of an earlier detour may lie to serve it
/// too. A new page lies within 1 GiB (`crate::tls::near`), and a 32-bit
/// displacement reaches 2 GiB: the rest is for what the displaced
/// instructions address, elsewhere in the function's image.
const REACH: usize = 0x6000_0000;

/// Our pages and how much of each is used.
static PAGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The title code a [`detour`] or [`replace`] of ours wrote its jump over:
/// where, and the bytes as they were. Added 2026-12-07 (Round 5, R5-1.1): the
/// mip pager's replacement of a title function made a later check of the same
/// function's first bytes (the stream pump's) take our own jump for another
/// build of the title; a check can now see the bytes as the title had them
/// ([`bytes_before_ours`]) or say that ours are there ([`ours_within`]).
static OURS: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());

/// Notes the bytes at `target` a jump of ours was written over.
fn note_ours(target: usize, was: &[u8]) {
    OURS.lock().unwrap_or_else(|e| e.into_inner()).push((target, was.to_vec()));
}

/// Puts the bytes each of `ours` was written over back into `bytes`, which
/// hold the code at `at` as it is now (2026-12-07, R5-1.1).
fn put_back(bytes: &mut [u8], at: usize, ours: &[(usize, Vec<u8>)]) {
    let end = at + bytes.len();
    for (target, was) in ours {
        for (i, &b) in was.iter().enumerate() {
            let a = target + i;
            if (at..end).contains(&a) {
                bytes[a - at] = b;
            }
        }
    }
}

/// `len` bytes of title code at `at` as the title had them before any jump of
/// ours was written there (2026-12-07, R5-1.1): what is there now, with what
/// our detours and replacements wrote over put back.
///
/// # Safety
/// `at..at + len` is mapped.
pub unsafe fn bytes_before_ours(at: usize, len: usize) -> Vec<u8> {
    // SAFETY: mapped, by contract.
    let mut bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec();
    put_back(&mut bytes, at, &OURS.lock().unwrap_or_else(|e| e.into_inner()));
    bytes
}

/// Whether a jump of ours was written over any of `at..at + len`
/// (2026-12-07, R5-1.1: said in the stream pump's warning).
pub fn ours_within(at: usize, len: usize) -> bool {
    OURS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|(target, was)| *target < at + len && at < target + was.len())
}

#[derive(Debug, thiserror::Error)]
pub enum DetourError {
    #[error("a detour displaces 5 to {MAX_DISPLACED} bytes and a patch as many as it replaces, not {0}")]
    Length(usize),
    #[error("a displacement at {0} is not inside the displaced bytes")]
    Displacement(usize),
    #[error("the code at {0:#x} is not the code the hook was written for")]
    OtherCode(usize),
    #[error("no free page near {0:#x}")]
    NoRoom(usize),
    #[error("{0:#x} is out of reach of a 32-bit displacement")]
    Reach(usize),
    #[error("the code at {0:#x} cannot be made writable")]
    Protect(usize),
}

/// Puts `hook` in place of the function at `target`, whose first bytes are
/// `displaced`, and stores in `original` what to call for the function as
/// it was (same signature), before the first call can reach the hook.
/// `rip_relative` holds the offsets in `displaced` of the 32-bit
/// displacements of RIP-relative operands. On an error the function is as
/// it was.
///
/// # Safety
/// `target` is the start of a function in mapped code whose first
/// `displaced.len()` bytes are whole instructions that no branch targets and
/// that hold no relative branch; `hook` has the function's signature and
/// lives as long as the process; no thread is executing those bytes (the
/// write over them is not atomic: detours go in before the title runs).
pub unsafe fn detour(
    target: usize,
    displaced: &[u8],
    rip_relative: &[usize],
    hook: usize,
    original: &AtomicUsize,
) -> Result<(), DetourError> {
    let len = displaced.len();
    if !(5..=MAX_DISPLACED).contains(&len) {
        return Err(DetourError::Length(len));
    }
    if let Some(&at) = rip_relative.iter().find(|&&at| at + 4 > len) {
        return Err(DetourError::Displacement(at));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, len) } != displaced {
        return Err(DetourError::OtherCode(target));
    }
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let serves = |&(page, used): &(usize, usize)| page.abs_diff(target) <= REACH && used + SLOT <= PAGE;
    let index = match pages.iter().position(serves) {
        Some(index) => index,
        None => {
            let page = crate::tls::near(target, 0).map_err(|_| DetourError::NoRoom(target))?;
            pages.push((page as usize, 0));
            pages.len() - 1
        }
    };
    let (page, used) = pages[index];
    let relay = page + used;
    let copy = relay + JUMP_LEN;

    let mut code = Vec::with_capacity(SLOT);
    code.extend_from_slice(&JUMP);
    code.extend_from_slice(&(hook as u64).to_le_bytes());
    code.extend_from_slice(displaced);
    for &at in rip_relative {
        // The operand is where it was; the instruction is not.
        let field = JUMP_LEN + at;
        let old = i32::from_le_bytes(code[field..field + 4].try_into().expect("four bytes"));
        let aimed = (target + at + 4).wrapping_add_signed(old as isize);
        let new = i32::try_from(aimed as i64 - (copy + at + 4) as i64)
            .map_err(|_| DetourError::Reach(aimed))?;
        code[field..field + 4].copy_from_slice(&new.to_le_bytes());
    }
    code.extend_from_slice(&JUMP);
    code.extend_from_slice(&((target + len) as u64).to_le_bytes());
    let jump = i32::try_from(relay as i64 - (target + 5) as i64)
        .map_err(|_| DetourError::Reach(relay))?;

    // SAFETY: our page, executable whenever a detour in it can run (other
    // slots of it may be running now); then the function's first bytes, by
    // contract, made writable for the jump and given their protection back.
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(page));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), relay as *mut u8, code.len());
        VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), relay as *const _, code.len());
        pages[index].1 = used + SLOT;
        original.store(copy, Ordering::Release);

        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(target));
        }
        let entry = std::slice::from_raw_parts_mut(target as *mut u8, len);
        // The jump, and traps over what is left of the last instruction.
        entry[0] = 0xE9;
        entry[1..5].copy_from_slice(&jump.to_le_bytes());
        entry[5..].fill(0xCC);
        VirtualProtect(target as *const _, len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    // What the jump went over, for later checks of these bytes (R5-1.1).
    note_ours(target, displaced);
    tracing::trace!(
        target = format_args!("{target:#x}"),
        relay = format_args!("{relay:#x}"),
        hook = format_args!("{hook:#x}"),
        "detour: placed"
    );
    Ok(())
}

/// The 32-bit displacement that takes a five-byte jump or call at `target`
/// to `hook`: to the hook itself where it is in reach, else to a relay
/// (`jmp [rip+0]; <hook>`) in a page of ours near `target`.
fn reach(target: usize, hook: usize) -> Result<i32, DetourError> {
    let aim = |to: usize| i32::try_from(to as i64 - (target + 5) as i64).ok();
    if let Some(jump) = aim(hook) {
        return Ok(jump);
    }
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let serves = |&(page, used): &(usize, usize)| page.abs_diff(target) <= REACH && used + SLOT <= PAGE;
    let index = match pages.iter().position(serves) {
        Some(index) => index,
        None => {
            let page = crate::tls::near(target, 0).map_err(|_| DetourError::NoRoom(target))?;
            pages.push((page as usize, 0));
            pages.len() - 1
        }
    };
    let (page, used) = pages[index];
    let relay = page + used;
    let jump = aim(relay).ok_or(DetourError::Reach(relay))?;
    let mut code = Vec::with_capacity(JUMP_LEN);
    code.extend_from_slice(&JUMP);
    code.extend_from_slice(&(hook as u64).to_le_bytes());
    // SAFETY: our page, executable whenever a detour in it can run.
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(page));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), relay as *mut u8, code.len());
        VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), relay as *const _, code.len());
    }
    pages[index].1 = used + SLOT;
    Ok(jump)
}

/// Puts `hook` in place of the function at `target` for good: the
/// function's entry jumps to the hook (directly, or through a relay in a
/// page of ours when the hook is out of a 32-bit jump's reach) and nothing
/// that can run the function as it was is kept. `entry` names the
/// function's first bytes, compared with the image before anything is
/// written, so another build is refused and not broken. On an error the
/// function is as it was.
///
/// The bytes the jump covers are never run again, so unlike [`detour`]'s
/// they may hold a relative call or branch, or a RIP-relative operand. What
/// is still required: `entry` is whole instructions of five bytes or more
/// (the jump's five, with traps over the rest of the last), no thread is
/// inside them while they are written, and the function is at least as long
/// as the jump.
///
/// # Safety
/// `target` is the start of a function in mapped code, at least five bytes
/// long, whose first bytes are `entry`; `hook` has the function's signature
/// and does all the function did that its callers rely on, and lives as long
/// as the process; no thread is executing those bytes (replacements go in
/// before the title runs).
pub unsafe fn replace(target: usize, entry: &[u8], hook: usize) -> Result<(), DetourError> {
    let len = entry.len();
    if !(5..=MAX_DISPLACED).contains(&len) {
        return Err(DetourError::Length(len));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, len) } != entry {
        return Err(DetourError::OtherCode(target));
    }
    let jump = reach(target, hook)?;
    // SAFETY: the function's first bytes, by contract, made writable for the
    // jump and given their protection back.
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(target));
        }
        let bytes = std::slice::from_raw_parts_mut(target as *mut u8, len);
        bytes[0] = 0xE9;
        bytes[1..5].copy_from_slice(&jump.to_le_bytes());
        bytes[5..].fill(0xCC);
        VirtualProtect(target as *const _, len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    // What the jump went over, for later checks of these bytes (R5-1.1).
    note_ours(target, entry);
    tracing::trace!(
        target = format_args!("{target:#x}"),
        hook = format_args!("{hook:#x}"),
        "replacement: placed"
    );
    Ok(())
}

/// Makes the call at `target` (the five bytes `old`: `E8` and a 32-bit
/// displacement) call `hook` in place of the function it named; the
/// arguments and the return are the instruction's own, so `hook` has the
/// signature of the function it stands in for at this one site. On an error
/// the code is as it was.
///
/// # Safety
/// `target` is a direct call in mapped code whose bytes are `old`; `hook`
/// may be called there and lives as long as the process; no thread is
/// executing those bytes (they go in before the title runs).
pub unsafe fn call_site(target: usize, old: &[u8; 5], hook: usize) -> Result<(), DetourError> {
    if old[0] != 0xE8 {
        return Err(DetourError::OtherCode(target));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, 5) } != old {
        return Err(DetourError::OtherCode(target));
    }
    let to = reach(target, hook)?;
    let mut new = [0xE8u8; 5];
    new[1..].copy_from_slice(&to.to_le_bytes());
    // SAFETY: as this function's contract.
    unsafe { patch(target, old, &new) }
}

/// `len` zeroed, writable bytes of ours that a 32-bit displacement in code
/// near `target` reaches, for a table of the title's moved out of its
/// image ([`patch`] then aims the instructions that address it). Never
/// freed.
pub fn near_data(target: usize, len: usize) -> Result<usize, DetourError> {
    crate::tls::near_block(target, 0, len).map(|p| p as usize).map_err(|_| DetourError::NoRoom(target))
}

/// Writes `new` over the bytes `old` of title code at `target` (whole
/// instructions of the same length). On an error the code is as it was.
///
/// # Safety
/// `target` is mapped code whose bytes `old` are whole instructions, and
/// `new` is code that may stand there; no thread is executing those bytes
/// (patches go in before the title runs).
pub unsafe fn patch(target: usize, old: &[u8], new: &[u8]) -> Result<(), DetourError> {
    let len = old.len();
    if len == 0 || new.len() != len {
        return Err(DetourError::Length(new.len()));
    }
    // SAFETY: mapped code, by contract; made writable for the write and
    // given its protection back.
    unsafe {
        if std::slice::from_raw_parts(target as *const u8, len) != old {
            return Err(DetourError::OtherCode(target));
        }
        let mut before = 0u32;
        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut before) == 0 {
            return Err(DetourError::Protect(target));
        }
        std::ptr::copy_nonoverlapping(new.as_ptr(), target as *mut u8, len);
        VirtualProtect(target as *const _, len, before, &mut before);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    // A jump of ours taken back (the pager's all-or-none, `replace_all`): it
    // is no longer ours there (2026-12-07, R5-1.1).
    OURS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(at, was)| !(*at == target && was.as_slice() == new));
    Ok(())
}

/// Puts `stub` (position-independent code that ends in `ret` and leaves
/// every register the title's code at `target` still needs) in a page of
/// ours near `target` and writes a call to it over the instructions `old`
/// there (whole instructions, five bytes or more; what is left of them
/// becomes no-ops). The stub does what `old` did, and more. On an error the
/// code is as it was.
///
/// # Safety
/// `target` is mapped code whose bytes `old` are whole instructions that no
/// branch enters but at their first; `stub` may run in their place; no
/// thread is executing those bytes (stubs go in before the title runs).
pub unsafe fn call_stub(target: usize, old: &[u8], stub: &[u8]) -> Result<(), DetourError> {
    if !(5..=MAX_DISPLACED).contains(&old.len()) {
        return Err(DetourError::Length(old.len()));
    }
    if stub.len() > SLOT {
        return Err(DetourError::Length(stub.len()));
    }
    let at = {
        let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        let serves = |&(page, used): &(usize, usize)| page.abs_diff(target) <= REACH && used + SLOT <= PAGE;
        let index = match pages.iter().position(serves) {
            Some(index) => index,
            None => {
                let page = crate::tls::near(target, 0).map_err(|_| DetourError::NoRoom(target))?;
                pages.push((page as usize, 0));
                pages.len() - 1
            }
        };
        let (page, used) = pages[index];
        // SAFETY: our page, executable whenever code in it can run.
        unsafe {
            let mut was = 0u32;
            if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READWRITE, &mut was) == 0 {
                return Err(DetourError::Protect(page));
            }
            std::ptr::copy_nonoverlapping(stub.as_ptr(), (page + used) as *mut u8, stub.len());
            VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut was);
            FlushInstructionCache(GetCurrentProcess(), (page + used) as *const _, stub.len());
        }
        pages[index].1 = used + SLOT;
        page + used
    };
    let to = i32::try_from(at as i64 - (target + 5) as i64).map_err(|_| DetourError::Reach(at))?;
    let mut new = vec![0x90u8; old.len()];
    new[0] = 0xE8;
    new[1..5].copy_from_slice(&to.to_le_bytes());
    // SAFETY: as this function's contract.
    unsafe { patch(target, old, &new) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::VirtualProtect;

    /// A page of code of ours (as title code would be), holding `code`.
    fn code_page(code: &[u8]) -> usize {
        let page = crate::tls::near_block(code_page as *const () as usize, 0, PAGE).unwrap() as usize;
        // SAFETY: our fresh page.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
            let mut old = 0;
            assert_ne!(VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut old), 0);
            FlushInstructionCache(GetCurrentProcess(), page as *const _, code.len());
        }
        page
    }

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn times_ten(x: u32) -> u32 {
        // SAFETY: the original, of the same signature.
        let original: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        original(x) * 10
    }

    #[test]
    fn a_detour_runs_the_hook_and_keeps_the_original() {
        // lea eax, [rcx + 1]; nop; nop; ret
        let page = code_page(&[0x8D, 0x41, 0x01, 0x90, 0x90, 0xC3]);
        // SAFETY: our function.
        let f: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(page) };
        assert_eq!(f(4), 5);
        // SAFETY: whole instructions, nothing running them.
        unsafe { detour(page, &[0x8D, 0x41, 0x01, 0x90, 0x90], &[], times_ten as *const () as usize, &ORIGINAL) }.unwrap();
        assert_eq!(f(4), 50);
    }

    static ORIGINAL_LOAD: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn plus_one() -> u32 {
        // SAFETY: the original, of the same signature.
        let original: extern "system" fn() -> u32 = unsafe { std::mem::transmute(ORIGINAL_LOAD.load(Ordering::Acquire)) };
        original() + 1
    }

    #[test]
    fn a_moved_rip_relative_operand_still_reads_its_data() {
        // mov eax, [rip + 0x7FA] (the page's 0x800, 6 bytes on); ret
        let mut code = vec![0x8B, 0x05, 0xFA, 0x07, 0, 0, 0xC3];
        code.resize(0x804, 0);
        code[0x800..].copy_from_slice(&41u32.to_le_bytes());
        let page = code_page(&code);
        // SAFETY: our function.
        let f: extern "system" fn() -> u32 = unsafe { std::mem::transmute(page) };
        assert_eq!(f(), 41);
        // SAFETY: as above; the displacement at 2.
        unsafe { detour(page, &code[..6], &[2], plus_one as *const () as usize, &ORIGINAL_LOAD) }.unwrap();
        assert_eq!(f(), 42);
    }

    #[test]
    fn other_code_is_refused_and_left_as_it_was() {
        let page = code_page(&[0x8D, 0x41, 0x01, 0x90, 0x90, 0xC3]);
        let original = AtomicUsize::new(0);
        // SAFETY: nothing is written: the bytes differ.
        let refused = unsafe { detour(page, &[0x8D, 0x41, 0x02, 0x90, 0x90], &[], times_ten as *const () as usize, &original) };
        assert!(matches!(refused, Err(DetourError::OtherCode(_))));
        // SAFETY: as above.
        assert!(matches!(unsafe { replace(page, &[0x90; 5], times_ten as *const () as usize) }, Err(DetourError::OtherCode(_))));
        assert!(matches!(unsafe { patch(page, &[0x90; 2], &[0xCC; 2]) }, Err(DetourError::OtherCode(_))));
        assert!(matches!(unsafe { detour(page, &[0x8D, 0x41, 0x01], &[], 0, &original) }, Err(DetourError::Length(3))));
        // SAFETY: our function, unchanged.
        let f: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(page) };
        assert_eq!(f(4), 5);
        assert_eq!(original.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_replacement_and_a_call_site_reach_a_far_hook() {
        // lea eax, [rcx + 1]; nop; nop; ret, then at 0x10: call the first; ret
        let mut code = vec![0x8D, 0x41, 0x01, 0x90, 0x90, 0xC3];
        code.resize(0x10, 0xCC);
        code.extend([0xE8, 0xEB, 0xFF, 0xFF, 0xFF, 0xC3]);
        let page = code_page(&code);
        // SAFETY: our functions.
        let caller: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(page + 0x10) };
        assert_eq!(caller(1), 2);
        extern "system" fn doubled(x: u32) -> u32 {
            x * 2
        }
        // SAFETY: the call's five bytes, nothing running them.
        unsafe { call_site(page + 0x10, &[0xE8, 0xEB, 0xFF, 0xFF, 0xFF], doubled as *const () as usize) }.unwrap();
        assert_eq!(caller(7), 14);
        extern "system" fn tripled(x: u32) -> u32 {
            x * 3
        }
        // SAFETY: as above, the function's first five bytes.
        unsafe { replace(page, &[0x8D, 0x41, 0x01, 0x90, 0x90], tripled as *const () as usize) }.unwrap();
        // SAFETY: our function.
        let f: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(page) };
        assert_eq!(f(5), 15);
    }

    // 2026-12-07 (Round 5, R5-1.1): what our jumps went over is kept, so a
    // later check of the same bytes (the stream pump's) sees the title's own.
    #[test]
    fn the_bytes_under_ours_are_put_back_where_asked() {
        let ours = vec![(0x100, vec![1, 2, 3, 4, 5]), (0x200, vec![9, 9])];
        // A window over the end of the first and none of the second.
        let mut bytes = [0xE9, 0xAA, 0xBB, 0xCC, 0xDD, 0x77];
        put_back(&mut bytes[2..], 0x102, &ours);
        assert_eq!(bytes, [0xE9, 0xAA, 3, 4, 5, 0x77]);
        let mut whole = [0u8; 8];
        put_back(&mut whole, 0xFE, &ours);
        assert_eq!(whole, [0, 0, 1, 2, 3, 4, 5, 0]);
    }

    #[test]
    fn a_replacement_is_seen_past_until_it_is_taken_back() {
        // lea eax, [rcx + 1]; nop; nop; ret
        let code = [0x8D, 0x41, 0x01, 0x90, 0x90, 0xC3];
        let page = code_page(&code);
        assert!(!ours_within(page, code.len()));
        extern "system" fn quadrupled(x: u32) -> u32 {
            x * 4
        }
        // SAFETY: the function's first five bytes, nothing running them.
        unsafe { replace(page, &code[..5], quadrupled as *const () as usize) }.unwrap();
        // SAFETY: our page, mapped.
        let now = unsafe { std::slice::from_raw_parts(page as *const u8, code.len()) }.to_vec();
        assert_eq!(now[0], 0xE9, "our jump is there");
        // SAFETY: as above.
        assert_eq!(unsafe { bytes_before_ours(page, code.len()) }, code, "the function's own bytes");
        assert!(ours_within(page + 4, 4));
        assert!(!ours_within(page + 5, 4), "the ret after it is the function's");
        // Taken back, as the pager does when one of its twelve fails.
        // SAFETY: the jump of ours, five bytes, nothing running them.
        unsafe { patch(page, &now[..5], &code[..5]) }.unwrap();
        assert!(!ours_within(page, code.len()));
    }
}
