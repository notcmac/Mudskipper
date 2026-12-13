//! Console-only instructions dealt with at load (the decompile plan's R1.9
//! and R1.10, chapter 6 P4 and P5, 2026-12-11; each off by default). The
//! title's executable 1.0.2.1, image offsets; every site's bytes are
//! compared before anything is written, and a site whose bytes differ is
//! left alone and said so (another build of the title).
//!
//! - `MUD_PATCH_AT_LOAD=1`: the four wait instructions of the GPU fence wait
//!   (+0x4fb0ad0) and the `clzero` loops of the context clear (+0x4e8aa10)
//!   are replaced before the title runs, as `console_insn` replaces them at
//!   their first fault: no fault storm at start, no first-fault races.
//! - `MUD_CLZERO_FAST=1|2`: the context clear (+0x4e8aa10, about 420 calls a
//!   frame on the recording threads, 0x7400 bytes each at ctx+0x40, then 32
//!   bytes at +0xda40 and +0xdac0 and the word at +0x20) becomes one `rep
//!   stosb` (1) or AVX2 non-temporal stores, as `clzero` is (2), for a
//!   context on 64 bytes; any other runs the title's own (its loops as
//!   `console_insn` makes them). Every register the title's leaves as it
//!   found them is left so; `rdi` is kept.
//! - `MUD_CLWB_SKIP=1`: the title's cache write-backs (`clwb` loops, which
//!   run natively on Zen 4 and 5 and push lines the title wrote for the GPU
//!   out to memory; Mudskipper reads that memory through the processor's
//!   caches) are skipped: +0x4e4b670, +0x50f75c0 and +0x532f140 return at
//!   once, +0x4ecc830 only where it writes back (its second argument 0; else
//!   its call of the device stays).
//!
//! `MUD_AB` can pick `MUD_CLZERO_FAST` and `MUD_CLWB_SKIP` in one run: the
//! code is then placed and looks at the switch's bit of `MUD_AB`'s word
//! (`mudskipper_gpu`'s `ab`, [`Ab`]) at each call, the title's own code
//! running in the phases without it.

use std::sync::atomic::AtomicUsize;

/// A switch's bit in `MUD_AB`'s word of the switches on now: the word's
/// address and the bit (`mudskipper_gpu`'s `ab::bit_word`).
pub type Ab = Option<(usize, u32)>;

/// Whether `name` is on: set and not `0` (or `off`).
fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !matches!(v.trim(), "" | "0" | "off"))
}

/// `MUD_CLZERO_FAST`: 1 (`rep stosb`), 2 (non-temporal stores), else off.
pub fn clzero_fast_asked() -> Option<u8> {
    parse_variant(std::env::var("MUD_CLZERO_FAST").ok().as_deref())
}

fn parse_variant(spec: Option<&str>) -> Option<u8> {
    match spec.map(str::trim) {
        Some("1") => Some(1),
        Some("2") => Some(2),
        _ => None,
    }
}

/// The wait instructions of the GPU fence wait (`monitorx`, `mwaitx`, twice).
pub const WAITS: [usize; 4] = [0x4fb0bd7, 0x4fb0c00, 0x4fb0d21, 0x4fb0d52];
/// The `clzero` loops of the context clear of the 12-byte form
/// `console_insn` replaces (the five of its usual way and the first of the
/// other; the other's others are single `clzero`s, still emulated).
pub const CLZERO_LOOPS: [usize; 6] = [0x4e8aa70, 0x4e8aa90, 0x4e8aab0, 0x4e8aad0, 0x4e8aaf0, 0x4e8ab2d];

/// The context clear (+0x4e8aa10).
pub const CLEAR: usize = 0x4e8aa10;
/// Its first bytes, through its first loop: the five ranges' ends
/// (+0x40, +0x39c0, +0x5540, +0x6200, +0x70c0 and the last +0x380), the
/// checks that none wraps, the first `clzero` loop.
const CLEAR_HEAD: [u8; 108] = [
    0x48, 0x8d, 0x41, 0x40, 0x4c, 0x8d, 0x91, 0xc0, 0x39, 0x00, 0x00, 0x4c, 0x8d, 0x89, 0x40, 0x55, 0x00, 0x00, 0x4c, 0x8d, 0x81, 0x00,
    0x62, 0x00, 0x00, 0x48, 0x8d, 0x91, 0xc0, 0x70, 0x00, 0x00, 0x48, 0x3d, 0x7f, 0xc6, 0xff, 0xff, 0x0f, 0x87, 0xe9, 0x00, 0x00, 0x00,
    0x49, 0x81, 0xfa, 0x7f, 0xe4, 0xff, 0xff, 0x0f, 0x87, 0xdc, 0x00, 0x00, 0x00, 0x49, 0x81, 0xf9, 0x3f, 0xf3, 0xff, 0xff, 0x0f, 0x87,
    0xcf, 0x00, 0x00, 0x00, 0x49, 0x81, 0xf8, 0x3f, 0xf1, 0xff, 0xff, 0x0f, 0x87, 0xc2, 0x00, 0x00, 0x00, 0x48, 0x81, 0xfa, 0x7f, 0xfc,
    0xff, 0xff, 0x0f, 0x87, 0xb5, 0x00, 0x00, 0x00, 0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xd0, 0x72, 0xf4,
];
/// Where its end is (+0x4e8aafc), and its bytes: `vxorps xmm0` ; `mov rax,
/// 0xffffffffff` ; `vmovaps [rcx+0DA40h], ymm0` ; `vmovaps [rcx+0DAC0h],
/// ymm0` ; `sfence` ; `mov [rcx+20h], rax` ; `vzeroupper` ; `ret`. Ours ends
/// with the same.
const CLEAR_TAIL_AT: usize = 0xec;
const CLEAR_TAIL: [u8; 41] = [
    0xc5, 0xf8, 0x57, 0xc0, 0x48, 0xb8, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0xc5, 0xfc, 0x29, 0x81, 0x40, 0xda, 0x00, 0x00,
    0xc5, 0xfc, 0x29, 0x81, 0xc0, 0xda, 0x00, 0x00, 0x0f, 0xae, 0xf8, 0x48, 0x89, 0x41, 0x20, 0xc5, 0xf8, 0x77, 0xc3,
];
/// The bytes the jump to ours goes over (`lea rax, [rcx+40h] ; lea r10,
/// [rcx+39C0h]`).
const CLEAR_DISPLACED: usize = 11;
/// The bytes zeroed from ctx+0x40.
const CLEARED: u32 = 0x7400;

/// The title's context clear as it was (the detour's copy).
static CLEAR_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// A routine whose write-backs are skipped: its offset, its first bytes
/// (compared; the detour's jump goes over them), the offsets in them of
/// RIP-relative displacements, and whether it is skipped only with its
/// second argument 0.
pub struct WriteBack {
    pub at: usize,
    pub entry: &'static [u8],
    pub rip_relative: &'static [usize],
    pub only_second_zero: bool,
}

/// The four routines.
pub const WRITE_BACKS: [WriteBack; 4] = [
    // lea rax, [rdx+rcx-1] ; and rcx, -40h  (then the clwb loop, ret)
    WriteBack { at: 0x4e4b670, entry: &[0x48, 0x8d, 0x44, 0x0a, 0xff, 0x48, 0x83, 0xe1, 0xc0], rip_relative: &[], only_second_zero: false },
    // sub rsp, 28h ; mov r9, rcx  (then test edx, edx ; jne the device's call)
    WriteBack { at: 0x4ecc830, entry: &[0x48, 0x83, 0xec, 0x28, 0x49, 0x89, 0xc9], rip_relative: &[], only_second_zero: true },
    // mov rax, [rip+4D264F9h]  (two words of the title's compared first)
    WriteBack { at: 0x50f75c0, entry: &[0x48, 0x8b, 0x05, 0xf9, 0x64, 0xd2, 0x04], rip_relative: &[3], only_second_zero: false },
    // push rsi ; push rdi ; push rbx ; sub rsp, 20h  (sizes and clwb loops)
    WriteBack { at: 0x532f140, entry: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20], rip_relative: &[], only_second_zero: false },
];

/// Each routine as it was (the detours' copies).
static WRITE_BACK_ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Code laid down in our pages: `ab`'s test first (where the switch's bit
/// is clear, on to `original`), then `body`, which jumps to the label
/// `ORIGINAL` by a `jnz`/`jnc` of eight bits whose displacement byte is
/// filled in at each of `to_original` (offsets in `body`). `original` is
/// where the function as it was is kept.
fn stub(ab: Ab, body: &[u8], to_original: &[usize], original: &AtomicUsize) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(body.len() + 32);
    let mut jumps = Vec::new();
    if let Some((word, bit)) = ab {
        code.extend([0x48, 0xb8]); // mov rax, word
        code.extend((word as u64).to_le_bytes());
        code.extend([0x0f, 0xba, 0x20, u8::try_from(bit).ok().filter(|b| *b < 32)?]); // bt dword [rax], bit
        code.extend([0x73, 0]); // jnc original
        jumps.push(code.len() - 1);
    }
    let start = code.len();
    code.extend(body);
    jumps.extend(to_original.iter().map(|at| start + at));
    let original_at = code.len();
    code.extend([0x48, 0xb8]); // mov rax, &original
    code.extend((original as *const AtomicUsize as u64).to_le_bytes());
    code.extend([0xff, 0x20]); // jmp [rax]
    for at in jumps {
        code[at] = u8::try_from(original_at - (at + 1)).ok().filter(|d| *d < 0x80)?;
    }
    Some(code)
}

/// The context clear of ours, `variant` 1 or 2: the body of [`stub`], its
/// `jnz` to the title's own at offset 4.
fn clear_body(variant: u8) -> Vec<u8> {
    let mut code = vec![
        0xf6, 0xc1, 0x3f, // test cl, 3Fh
        0x75, 0, // jnz original
    ];
    if variant == 2 {
        code.extend([
            0x48, 0x8d, 0x41, 0x40, // lea rax, [rcx+40h]
            0x48, 0x8d, 0x91, // lea rdx, [rcx+7440h]
        ]);
        code.extend((CLEARED + 0x40).to_le_bytes());
        code.extend([0xc5, 0xf8, 0x57, 0xc0]); // vxorps xmm0, xmm0, xmm0
        let top = code.len();
        code.extend([
            0xc5, 0xfd, 0xe7, 0x00, // vmovntdq [rax], ymm0
            0xc5, 0xfd, 0xe7, 0x40, 0x20, // vmovntdq [rax+20h], ymm0
            0x48, 0x83, 0xc0, 0x40, // add rax, 40h
            0x48, 0x39, 0xd0, // cmp rax, rdx
        ]);
        let back = top as i64 - (code.len() as i64 + 2);
        code.extend([0x72, back as i8 as u8]); // jb top
    } else {
        code.extend([
            0x57, // push rdi
            0x48, 0x8d, 0x79, 0x40, // lea rdi, [rcx+40h]
            0x49, 0x89, 0xc8, // mov r8, rcx
            0x31, 0xc0, // xor eax, eax
            0xb9, // mov ecx, 7400h
        ]);
        code.extend(CLEARED.to_le_bytes());
        code.extend([
            0xf3, 0xaa, // rep stosb
            0x4c, 0x89, 0xc1, // mov rcx, r8
            0x5f, // pop rdi
        ]);
    }
    code.extend(CLEAR_TAIL);
    code
}

/// A write-back routine's body of [`stub`]: return at once (with
/// `only_second_zero`, only where `edx` is 0; else on to the title's, by a
/// `jnz` at offset 3).
fn skip_body(only_second_zero: bool) -> (Vec<u8>, Vec<usize>) {
    if only_second_zero {
        (vec![0x85, 0xd2, 0x75, 0, 0xc3], vec![3]) // test edx, edx ; jnz original ; ret
    } else {
        (vec![0xc3], Vec::new())
    }
}

/// What became of a site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    Done,
    /// Its bytes are not the ones expected: left alone.
    Differs,
    Failed(&'static str),
}

/// `code` in a page of ours, run-only once written; where.
#[cfg(windows)]
fn lay_down(code: &[u8]) -> Option<usize> {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let len = code.len().next_multiple_of(4096);
    // SAFETY: fresh memory of our own, written and then made run-only.
    unsafe {
        let page = VirtualAlloc(std::ptr::null(), len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
        if page == 0 {
            return None;
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
        let mut old = 0;
        if VirtualProtect(page as *const _, len, PAGE_EXECUTE_READ, &mut old) == 0 {
            return None;
        }
        FlushInstructionCache(GetCurrentProcess(), page as *const _, code.len());
        Some(page)
    }
}

/// Puts `code` (a [`stub`] ending in the jump to `original`) in place of the
/// function at `target`, whose first bytes are `displaced`.
///
/// # Safety
/// As [`crate::detour::detour`]'s.
#[cfg(windows)]
unsafe fn place(target: usize, displaced: &[u8], rip_relative: &[usize], code: &[u8], original: &AtomicUsize) -> Placed {
    let Some(at) = lay_down(code) else {
        return Placed::Failed("no memory for our code");
    };
    // SAFETY: the caller's.
    match unsafe { crate::detour::detour(target, displaced, rip_relative, at, original) } {
        Ok(()) => Placed::Done,
        Err(crate::detour::DetourError::OtherCode(_)) => Placed::Differs,
        Err(_) => Placed::Failed("the detour could not be placed"),
    }
}

/// `MUD_CLZERO_FAST`: the context clear of ours (`variant` 1 or 2) in the
/// image of `size` bytes at `base`; `ab` where `MUD_AB` names it.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn clear_fast(base: usize, size: usize, variant: u8, ab: Ab) -> Placed {
    let done = (|| {
        if CLEAR + CLEAR_TAIL_AT + CLEAR_TAIL.len() > size {
            return Placed::Failed("outside the image");
        }
        // SAFETY: inside the mapped image (checked).
        let (head, tail) = unsafe {
            (
                std::slice::from_raw_parts((base + CLEAR) as *const u8, CLEAR_HEAD.len()),
                std::slice::from_raw_parts((base + CLEAR + CLEAR_TAIL_AT) as *const u8, CLEAR_TAIL.len()),
            )
        };
        if head != CLEAR_HEAD || tail != CLEAR_TAIL {
            return Placed::Differs;
        }
        let Some(code) = stub(ab, &clear_body(variant), &[4], &CLEAR_ORIGINAL) else {
            return Placed::Failed("no code");
        };
        // SAFETY: the clear's first two instructions (no branch, nothing
        // relative); the caller's contract.
        unsafe { place(base + CLEAR, &CLEAR_HEAD[..CLEAR_DISPLACED], &[], &code, &CLEAR_ORIGINAL) }
    })();
    match done {
        Placed::Done => tracing::info!(variant, ab = ab.is_some(), "the title's context clear: ours (MUD_CLZERO_FAST; 1 rep stosb, 2 non-temporal stores)"),
        Placed::Differs => tracing::warn!("MUD_CLZERO_FAST: not placed, the title's bytes there are not the ones expected (another build?)"),
        Placed::Failed(why) => tracing::warn!(why, "MUD_CLZERO_FAST: not placed"),
    }
    done
}

/// `MUD_CLWB_SKIP`: the write-back routines return at once; `ab` where
/// `MUD_AB` names it.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn clwb_skip(base: usize, size: usize, ab: Ab) -> Vec<Placed> {
    WRITE_BACKS
        .iter()
        .zip(&WRITE_BACK_ORIGINALS)
        .map(|(routine, original)| {
            let done = if routine.at + routine.entry.len() > size {
                Placed::Failed("outside the image")
            } else {
                let (body, to_original) = skip_body(routine.only_second_zero);
                match stub(ab, &body, &to_original, original) {
                    // SAFETY: the routine's first instructions, compared by
                    // the detour (no branch into them, their one RIP-relative
                    // operand named); the caller's contract.
                    Some(code) => unsafe { place(base + routine.at, routine.entry, routine.rip_relative, &code, original) },
                    None => Placed::Failed("no code"),
                }
            };
            let site = format_args!("{:#x}", routine.at);
            match done {
                Placed::Done => tracing::info!(%site, ab = ab.is_some(), "the title's cache write-backs skipped there (MUD_CLWB_SKIP)"),
                Placed::Differs => tracing::warn!(%site, "MUD_CLWB_SKIP: not placed, the title's bytes there are not the ones expected (another build?)"),
                Placed::Failed(why) => tracing::warn!(%site, why, "MUD_CLWB_SKIP: not placed"),
            }
            done
        })
        .collect()
}

/// All three as their switches ask (`clzero_ab`, `clwb_ab`: their bits where
/// `MUD_AB` names them, which places them too).
///
/// # Safety
/// The image stays mapped and no thread runs its code yet.
#[cfg(windows)]
pub unsafe fn apply_asked(base: usize, size: usize, clzero_ab: Ab, clwb_ab: Ab) {
    if on("MUD_PATCH_AT_LOAD") {
        // SAFETY: the caller's.
        let (waits, loops) = unsafe { crate::console_insn::patch_now(base, size, &WAITS, &CLZERO_LOOPS) };
        tracing::info!(
            waits,
            of_waits = WAITS.len(),
            loops,
            of_loops = CLZERO_LOOPS.len(),
            "console CPU instructions replaced at load (MUD_PATCH_AT_LOAD): the GPU fence wait's waits, the context clear's clzero loops"
        );
    }
    let variant = clzero_fast_asked().or(clzero_ab.map(|_| 1));
    if let Some(variant) = variant {
        // SAFETY: the caller's.
        unsafe { clear_fast(base, size, variant, clzero_ab) };
    }
    if on("MUD_CLWB_SKIP") || clwb_ab.is_some() {
        // SAFETY: the caller's.
        unsafe { clwb_skip(base, size, clwb_ab) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variant_is_one_or_two() {
        assert_eq!(parse_variant(Some("1")), Some(1));
        assert_eq!(parse_variant(Some(" 2 ")), Some(2));
        assert_eq!(parse_variant(Some("0")), None);
        assert_eq!(parse_variant(Some("3")), None);
        assert_eq!(parse_variant(None), None);
    }

    #[test]
    fn the_stubs_jump_to_the_original_by_its_word() {
        static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        let (body, to) = skip_body(true);
        let code = stub(Some((0x1000, 3)), &body, &to, &ORIGINAL).unwrap();
        // mov rax, word ; bt dword [rax], 3 ; jnc ; test edx, edx ; jnz ; ret ;
        // mov rax, &ORIGINAL ; jmp [rax]
        assert_eq!(&code[..2], &[0x48, 0xb8]);
        assert_eq!(&code[10..14], &[0x0f, 0xba, 0x20, 3]);
        assert_eq!(code[14], 0x73);
        let original_at = code.len() - 12;
        assert_eq!(16 + usize::from(code[15]), original_at, "jnc to the end");
        assert_eq!(&code[16..21], &[0x85, 0xd2, 0x75, (original_at - 20) as u8, 0xc3]);
        assert_eq!(&code[original_at..original_at + 2], &[0x48, 0xb8]);
        assert_eq!(&code[code.len() - 2..], &[0xff, 0x20]);
        // No bit: the body first.
        let code = stub(None, &[0xc3], &[], &ORIGINAL).unwrap();
        assert_eq!(code[0], 0xc3);
        assert!(stub(Some((0x1000, 40)), &[0xc3], &[], &ORIGINAL).is_none(), "a bit past the word");
    }

    #[cfg(windows)]
    mod run {
        use super::super::*;
        use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

        /// What the title's clear does to a context on 64 bytes at `i` in
        /// `buf`: its loops zero +0x40 to +0x7440, then 32 bytes at +0xda40
        /// and +0xdac0, and the word at +0x20.
        fn title_clear(buf: &mut [u8], i: usize) {
            buf[i + 0x40..i + 0x7440].fill(0);
            for off in [0xda40, 0xdac0] {
                buf[i + off..i + off + 32].fill(0);
            }
            buf[i + 0x20..i + 0x28].copy_from_slice(&0xff_ffff_ffffu64.to_le_bytes());
        }

        static CALLED: AtomicU64 = AtomicU64::new(0);
        static FALLBACK: AtomicUsize = AtomicUsize::new(0);

        /// The title's clear as a function of ours, for the fallback.
        extern "system" fn fallback(ctx: *mut u8) {
            CALLED.store(ctx as u64, Ordering::SeqCst);
        }

        /// Each variant, with and without `MUD_AB`'s bit, on an aligned
        /// context (ours: as the title's) and an unaligned one (the
        /// title's).
        #[test]
        fn the_clear_of_ours_does_what_the_title_s_does() {
            FALLBACK.store(fallback as *const () as usize, Ordering::SeqCst);
            let word = AtomicU32::new(0);
            for variant in [1, 2] {
                for ab in [None, Some((word.as_ptr() as usize, 5))] {
                    let code = stub(ab, &clear_body(variant), &[4], &FALLBACK).unwrap();
                    let at = lay_down(&code).unwrap();
                    // SAFETY: our code, of that signature.
                    let run: extern "system" fn(*mut u8) = unsafe { std::mem::transmute(at) };
                    let mut buf = vec![0xa5u8; 0xe000 + 128];
                    let base = buf.as_mut_ptr() as usize;
                    let ctx = base.next_multiple_of(64);
                    let mut want = buf.clone();
                    title_clear(&mut want, ctx - base);
                    word.store(1 << 5, Ordering::SeqCst);
                    CALLED.store(0, Ordering::SeqCst);
                    run(ctx as *mut u8);
                    assert!(buf == want, "variant {variant}, ab {}", ab.is_some());
                    assert_eq!(CALLED.load(Ordering::SeqCst), 0);
                    // Unaligned: the title's.
                    run((ctx + 8) as *mut u8);
                    assert_eq!(CALLED.load(Ordering::SeqCst), ctx as u64 + 8);
                    // The switch's phase off: the title's.
                    if ab.is_some() {
                        word.store(0, Ordering::SeqCst);
                        CALLED.store(0, Ordering::SeqCst);
                        run(ctx as *mut u8);
                        assert_eq!(CALLED.load(Ordering::SeqCst), ctx as u64);
                    }
                }
            }
        }

        static SKIPPED_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
        static WROTE_BACK: AtomicU64 = AtomicU64::new(0);
        extern "system" fn writes_back(_: usize, second: u32) -> u32 {
            WROTE_BACK.store(u64::from(second) + 1, Ordering::SeqCst);
            0
        }

        #[test]
        fn a_write_back_is_skipped_only_where_asked() {
            SKIPPED_ORIGINAL.store(writes_back as *const () as usize, Ordering::SeqCst);
            let (body, to) = skip_body(true);
            let code = stub(None, &body, &to, &SKIPPED_ORIGINAL).unwrap();
            let at = lay_down(&code).unwrap();
            // SAFETY: our code, of that signature.
            let run: extern "system" fn(usize, u32) -> u32 = unsafe { std::mem::transmute(at) };
            run(0x1000, 0);
            assert_eq!(WROTE_BACK.load(Ordering::SeqCst), 0, "skipped");
            run(0x1000, 1);
            assert_eq!(WROTE_BACK.load(Ordering::SeqCst), 2, "the device's call stays");
        }

        /// A detour of a fake clear (its first bytes the title's, then a
        /// mark and `ret`): ours for an aligned context, the copy of the
        /// title's (which marks) for another.
        #[test]
        fn the_clear_is_placed_over_the_title_s_entry() {
            static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
            // SAFETY: memory of our own, written and run within it.
            unsafe {
                let page = crate::tls::near(fallback as *const () as usize, 0).unwrap() as usize;
                let mut was = 0;
                assert_ne!(
                    windows_sys::Win32::System::Memory::VirtualProtect(
                        page as *const _,
                        4096,
                        windows_sys::Win32::System::Memory::PAGE_EXECUTE_READWRITE,
                        &mut was
                    ),
                    0
                );
                let mut f = CLEAR_HEAD[..CLEAR_DISPLACED].to_vec();
                f.extend([0x48, 0xc7, 0x41, 0x08, 0x07, 0x00, 0x00, 0x00]); // mov qword [rcx+8], 7
                f.push(0xc3);
                std::ptr::copy_nonoverlapping(f.as_ptr(), page as *mut u8, f.len());
                let code = stub(None, &clear_body(1), &[4], &ORIGINAL).unwrap();
                assert_eq!(place(page, &CLEAR_HEAD[..CLEAR_DISPLACED], &[], &code, &ORIGINAL), Placed::Done);
                assert_eq!(*(page as *const u8), 0xe9);
                let run: extern "system" fn(*mut u8) = std::mem::transmute(page);
                let mut buf = vec![0xa5u8; 0xe000 + 128];
                let base = buf.as_mut_ptr() as usize;
                let ctx = base.next_multiple_of(64);
                run(ctx as *mut u8);
                let i = ctx - base;
                assert!(buf[i + 0x40..i + 0x7440].iter().all(|&b| b == 0));
                assert_eq!(buf[i + 8], 0xa5, "ours, not the copy");
                run((ctx + 16) as *mut u8);
                assert_eq!(&buf[i + 24..i + 32], &7u64.to_le_bytes(), "the title's, by its copy");
            }
        }
    }
}
