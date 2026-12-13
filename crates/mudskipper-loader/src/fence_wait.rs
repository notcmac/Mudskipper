//! The title's GPU fence wait made to sleep (`MUD_FENCE_WAIT=1`; off by
//! default; the decompile plan's R1.8, chapter 6 P1, 2026-12-11): its two
//! sleeps become calls of hooks of ours (`mudskipper_gpu`'s `fence::wait`,
//! `title_wait_spin` and `title_wait_poll`) with the fence's word, the value
//! waited for and the wait's context and test, placed at load.
//!
//! What the title does (the title's executable 1.0.2.1, image offsets):
//! +0x4fb0ad0 waits for a sync point. It asks the fence for its value's
//! address (vtable +0x60), keeps it in `rdi`, the value waited for in `rsi`,
//! and its description's context and test (`[r8]`, `[r8+8]`: the title's
//! own test +0x10a330 and no context for the frame throttle) in `r14` and
//! `r12`, and loops: `monitorx [rdi]`, a look (`mov rdx, [rdi]`, all ones
//! for a lost device, its test `(rdx - rsi) & 1 << 55`), `mwaitx`, a look
//! again and `call +0x4fb0e90` (`Sleep(0)`) at +0x4fb0c22, then its stall
//! timer. Its other form (no spin) calls `Sleep(1)` (+0x92eca0) at +0x4fb0d8e
//! after each look. Mudskipper makes `monitorx` and `mwaitx` a no-op and a
//! `pause` at their first fault (`console_insn`), so the first form spins.
//!
//! Each call becomes a call of a stub of ours near it, `mov rcx, rdi ; mov
//! rdx, rsi ; mov r8, r14 ; mov r9, r12 ; mov rax, hook ; jmp rax`: the hook
//! is a plain Win64 function of (word, wanted, context, test) and returns to
//! the title as its sleep did. A sleep's call leaves every volatile register
//! as it likes, and the hook keeps the others, `rdi`, `rsi`, `r12` and `r14`
//! among them; the title's frame holds the shadow space its call needs. The bytes from the
//! look before each call to the uses of `rdi` and `rsi` around it are
//! compared before anything is written; a site whose bytes differ is left
//! alone and said so (another build of the title).

/// A sleep to replace: the offset of its call in the image, the bytes from
/// `from` on (compared first; the call among them), and which hook it calls
/// (0: the spinning form's, for `Sleep(0)`; 1: the other's, for `Sleep(1)`).
pub struct Site {
    pub from: usize,
    pub call: usize,
    pub bytes: &'static [u8],
    pub hook: usize,
}

/// The two sleeps (the title's executable 1.0.2.1).
pub const SITES: [Site; 2] = [
    // +0x4fb0c03: mov rdx,[rdi] ; cmp rdx,-1 ; je ; test r14,r14 ; jne ;
    // cmp r12,rbp ; jne ; sub rdx,rsi ; test rdx,r13 ; je ; call Sleep(0)
    Site {
        from: 0x4fb0c03,
        call: 0x4fb0c22,
        bytes: &[
            0x48, 0x8b, 0x17, 0x48, 0x83, 0xfa, 0xff, 0x74, 0x58, 0x4d, 0x85, 0xf6, 0x75, 0x69, 0x49, 0x39, 0xec, 0x75, 0x76, 0x48, 0x29,
            0xf2, 0x4c, 0x85, 0xea, 0x0f, 0x84, 0x19, 0xff, 0xff, 0xff, 0xe8, 0x69, 0x02, 0x00, 0x00,
        ],
        hook: 0,
    },
    // +0x4fb0d7c: lea rbx,[rsp+20h] ; mov rcx,rbx ; call (stall timer) ;
    // mov ecx,1 ; call Sleep ; mov rdx,[rdi] ; cmp rdx,-1 ; je ; test r14,r14
    // ; je ; mov rcx,r14 ; mov r8,rsi ; call r12
    Site {
        from: 0x4fb0d7c,
        call: 0x4fb0d8e,
        bytes: &[
            0x48, 0x8d, 0x5c, 0x24, 0x20, 0x48, 0x89, 0xd9, 0xe8, 0x37, 0x93, 0x15, 0xfb, 0xb9, 0x01, 0x00, 0x00, 0x00, 0xe8, 0x0d, 0xdf,
            0x97, 0xfb, 0x48, 0x8b, 0x17, 0x48, 0x83, 0xfa, 0xff, 0x74, 0x17, 0x4d, 0x85, 0xf6, 0x74, 0x28, 0x4c, 0x89, 0xf1, 0x49, 0x89,
            0xf0, 0x41, 0xff, 0xd4,
        ],
        hook: 1,
    },
];

/// The stub a site's call goes to: the fence's word, the value waited for,
/// the wait's context and its test as the hook's arguments, and on to the
/// hook (which returns to the title).
pub fn stub(hook: usize) -> Vec<u8> {
    let mut code = vec![
        0x48, 0x89, 0xf9, // mov rcx, rdi
        0x48, 0x89, 0xf2, // mov rdx, rsi
        0x4d, 0x89, 0xf0, // mov r8, r14
        0x4d, 0x89, 0xe1, // mov r9, r12
        0x48, 0xb8, // mov rax, hook
    ];
    code.extend((hook as u64).to_le_bytes());
    code.extend([0xff, 0xe0]); // jmp rax
    code
}

/// The five bytes of `site`'s call, as compared.
pub fn call_bytes(site: &Site) -> Option<[u8; 5]> {
    let at = site.call.checked_sub(site.from)?;
    site.bytes.get(at..at + 5)?.try_into().ok().filter(|b: &[u8; 5]| b[0] == 0xe8)
}

/// What became of a site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patched {
    Done,
    /// Its bytes are not the ones expected: left alone.
    Differs,
    Failed(&'static str),
}

/// Makes each sleep of `sites` in the image of `size` bytes at `base` a
/// call of its hook of `hooks`. What became of each, said in the log too.
///
/// # Safety
/// The image stays mapped and no thread runs its code yet; each of `hooks`
/// is an `extern "system" fn(*const u64, u64, usize, usize)` that lives as
/// long as the process and does not unwind.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize, hooks: [usize; 2], sites: &[Site]) -> Vec<Patched> {
    sites
        .iter()
        .map(|site| {
            let done = (|| {
                let (Some(call), Some(&hook)) = (call_bytes(site), hooks.get(site.hook)) else {
                    return Patched::Failed("no call among its bytes, or no such hook");
                };
                if site.from.checked_add(site.bytes.len()).is_none_or(|end| end > size) {
                    return Patched::Failed("outside the image");
                }
                // SAFETY: inside the mapped image (checked above).
                let there = unsafe { std::slice::from_raw_parts((base + site.from) as *const u8, site.bytes.len()) };
                if there != site.bytes {
                    return Patched::Differs;
                }
                // SAFETY: a direct call in the image whose bytes were
                // compared; the stub runs in its place (see the module's
                // words); nothing runs the image yet.
                match unsafe { crate::detour::call_stub(base + site.call, &call, &stub(hook)) } {
                    Ok(()) => Patched::Done,
                    Err(_) => Patched::Failed("no room for the stub near it, or Windows would not make it writable"),
                }
            })();
            let offset = format_args!("{:#x}", site.call);
            match done {
                Patched::Done => tracing::info!(site = %offset, hook = site.hook, "fence wait: the title's sleep at its GPU fence wait calls ours (MUD_FENCE_WAIT)"),
                Patched::Differs => tracing::warn!(site = %offset, "fence wait: not placed, the title's bytes there are not the ones expected (another build?)"),
                Patched::Failed(why) => tracing::warn!(site = %offset, why, "fence wait: not placed"),
            }
            done
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_site_holds_its_call() {
        for site in &SITES {
            let call = call_bytes(site).expect("a call");
            assert_eq!(call[0], 0xe8);
            // The look at the word before it and the value's register.
            assert!(site.bytes.windows(3).any(|w| w == [0x48, 0x8b, 0x17]), "mov rdx, [rdi]");
            assert!(site.bytes.windows(3).any(|w| w == [0x48, 0x29, 0xf2] || w == [0x49, 0x89, 0xf0]), "a use of rsi");
        }
        // The calls' targets: +0x4fb0e90 (Sleep(0)) and +0x92eca0 (Sleep).
        let target = |site: &Site| {
            let c = call_bytes(site).unwrap();
            (site.call as i64 + 5 + i64::from(i32::from_le_bytes([c[1], c[2], c[3], c[4]]))) as usize
        };
        assert_eq!(target(&SITES[0]), 0x4fb0e90);
        assert_eq!(target(&SITES[1]), 0x92eca0);
        // Site 1's `mov ecx, 1` just before its call.
        assert_eq!(&SITES[1].bytes[13..18], &[0xb9, 0x01, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn the_stub_hands_the_registers_on() {
        let code = stub(0x1122_3344_5566_7788);
        assert_eq!(code.len(), 24);
        assert_eq!(&code[..12], &[0x48, 0x89, 0xf9, 0x48, 0x89, 0xf2, 0x4d, 0x89, 0xf0, 0x4d, 0x89, 0xe1]);
        assert_eq!(&code[12..14], &[0x48, 0xb8]);
        assert_eq!(u64::from_le_bytes(code[14..22].try_into().unwrap()), 0x1122_3344_5566_7788);
        assert_eq!(&code[22..], &[0xff, 0xe0]);
        assert_eq!(SITES.map(|s| s.hook), [0, 1]);
    }

    /// The hook the test's code calls: what it was given.
    #[cfg(windows)]
    static GIVEN: std::sync::Mutex<Vec<(usize, u64, usize, usize)>> = std::sync::Mutex::new(Vec::new());

    #[cfg(windows)]
    extern "system" fn hook(word: *const u64, wanted: u64, context: usize, test: usize) {
        GIVEN.lock().unwrap().push((word as usize, wanted, context, test));
    }

    /// A function laid out as the title's first site (its bytes at their
    /// offsets in a page of code near ours), run after the patch: the call
    /// reaches the hook with `rdi`, `rsi`, `r14` and `r12`, and they are kept.
    #[cfg(windows)]
    #[test]
    fn a_placed_call_reaches_the_hook_with_the_word_and_the_value() {
        use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
        let site = &SITES[0];
        // SAFETY: memory of our own, written and run within it.
        unsafe {
            let page = crate::tls::near(hook as *const () as usize, 0).expect("a page near the code") as usize;
            let mut was = 0;
            assert_ne!(VirtualProtect(page as *const _, 4096, PAGE_EXECUTE_READWRITE, &mut was), 0);
            // A fake image: its base `page - from + 64`, the site's bytes at
            // `page + 64`. A wrong byte first: refused.
            let base = page + 64 - site.from;
            let size = site.from + site.bytes.len();
            let at = page + 64;
            std::ptr::copy_nonoverlapping(site.bytes.as_ptr(), at as *mut u8, site.bytes.len());
            *(at as *mut u8).add(1) = 0x8c;
            let hooks = [hook as *const () as usize, 0];
            assert_eq!(apply(base, size, hooks, std::slice::from_ref(site)), [Patched::Differs]);
            *(at as *mut u8).add(1) = 0x8b;
            assert_eq!(apply(base, size, hooks, std::slice::from_ref(site)), [Patched::Done]);
            let call = at + (site.call - site.from);
            assert_eq!(*(call as *const u8), 0xe8);
            // A function of (word, wanted, context, test) at `page`: rdi,
            // rsi, r14 and r12 set, then on to the patched call in its own
            // frame, as the title's function reaches it, and back after it
            // with rdi as it returns (kept by the hook).
            let mut f = vec![
                0x57, // push rdi
                0x56, // push rsi
                0x41, 0x56, // push r14
                0x41, 0x54, // push r12
                0x48, 0x83, 0xec, 0x28, // sub rsp, 28h (shadow space, aligned)
                0x48, 0x89, 0xcf, // mov rdi, rcx
                0x48, 0x89, 0xd6, // mov rsi, rdx
                0x4d, 0x89, 0xc6, // mov r14, r8
                0x4d, 0x89, 0xcc, // mov r12, r9
            ];
            let from_here = page + f.len() + 5;
            f.push(0xe9); // jmp to the patched call
            f.extend(i32::try_from(call as i64 - from_here as i64).unwrap().to_le_bytes());
            assert!(f.len() < 64);
            std::ptr::copy_nonoverlapping(f.as_ptr(), page as *mut u8, f.len());
            // After the call: mov rax, rdi ; add rsp, 28h ; pop r12 ; pop r14 ;
            // pop rsi ; pop rdi ; ret.
            let tail = [0x48, 0x89, 0xf8, 0x48, 0x83, 0xc4, 0x28, 0x41, 0x5c, 0x41, 0x5e, 0x5e, 0x5f, 0xc3];
            std::ptr::copy_nonoverlapping(tail.as_ptr(), (call + 5) as *mut u8, tail.len());
            let run: extern "system" fn(usize, u64, usize, usize) -> usize = std::mem::transmute(page);
            let word = 0u64;
            let at_word = &raw const word as usize;
            assert_eq!(run(at_word, 0x77, 0, 0x1234), at_word, "rdi kept");
            assert_eq!(GIVEN.lock().unwrap().as_slice(), &[(at_word, 0x77, 0, 0x1234)]);
        }
    }
}
