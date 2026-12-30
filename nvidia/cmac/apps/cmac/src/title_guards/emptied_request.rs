//! `CMAC_EMPTIED_REQUEST` (off unless asked for): a request that was emptied while it was waited for is
//! passed over.
//!
//! The title goes through the open requests of its objects again and again: once what one asks for is
//! there, it is given to the object. It looks first whether the request holds something, then tells who
//! listens that it is in work and waits for the object's lock. Meanwhile the request can be emptied, by
//! the one who was told or by another thread, and the title goes on with what it no longer holds: a
//! read at 28h.
//!
//! The last look at it now comes by here. A request that holds nothing goes the way of one that is not
//! to be touched, on to the next, and the next round finds it empty at once, which the title knows.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_EMPTIED_REQUEST";

/// The last look: `mov rax, [rdi+10h]; mov r12, 0FFFFFFFF00000000h; cmp byte [rax+28h], 0; js` to the next
/// request.
#[rustfmt::skip]
const LOOK: Site = Site {
    at: 0x1EC_8C2F,
    bytes: &[
        0x48, 0x8B, 0x47, 0x10, 0x49, 0xBC, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x80, 0x78, 0x28, 0x00, 0x0F, 0x88,
        0x0C, 0x01, 0x00, 0x00,
    ],
};
/// Where its `js` is, which stays. A jump to [`looked_at`] is put over all before it.
const PASS: usize = 18;
/// What [`place`] compares.
pub(super) const SITES: [&Site; 1] = [&LOOK];

static PASS_AT: AtomicUsize = AtomicUsize::new(0);
static EMPTIED: AtomicU64 = AtomicU64::new(0);

/// In place of the look, up to its `js`: the same, but where the request holds nothing the sign is set
/// without a read, and the `js` goes on to the next. What the title still has in the other registers is
/// not known, so all of them are as they were, those a call may change too.
#[unsafe(naked)]
unsafe extern "system" fn looked_at() {
    core::arch::naked_asm!(
        "mov rax, [rdi + 0x10]",
        "mov r12d, -1",
        "shl r12, 32",
        "test rax, rax",
        "jz 2f",
        "cmp byte ptr [rax + 0x28], 0",
        "jmp qword ptr [rip + {pass}]",
        "2:",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push rbp",
        "mov rbp, rsp",
        "sub rsp, 0xE0",
        "and rsp, -32",
        "vmovups ymmword ptr [rsp + 0x20], ymm0",
        "vmovups ymmword ptr [rsp + 0x40], ymm1",
        "vmovups ymmword ptr [rsp + 0x60], ymm2",
        "vmovups ymmword ptr [rsp + 0x80], ymm3",
        "vmovups ymmword ptr [rsp + 0xA0], ymm4",
        "vmovups ymmword ptr [rsp + 0xC0], ymm5",
        "call {emptied}",
        "vmovups ymm0, ymmword ptr [rsp + 0x20]",
        "vmovups ymm1, ymmword ptr [rsp + 0x40]",
        "vmovups ymm2, ymmword ptr [rsp + 0x60]",
        "vmovups ymm3, ymmword ptr [rsp + 0x80]",
        "vmovups ymm4, ymmword ptr [rsp + 0xA0]",
        "vmovups ymm5, ymmword ptr [rsp + 0xC0]",
        "mov rsp, rbp",
        "pop rbp",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "xor eax, eax",
        "cmp rax, 1", // One less than nothing: the sign.
        "jmp qword ptr [rip + {pass}]",
        pass = sym PASS_AT,
        emptied = sym emptied,
    )
}

extern "system" fn emptied() {
    let emptied = EMPTIED.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(emptied) {
        tracing::info!("emptied requests: {emptied} were emptied while they were waited for and passed over so far (said at 1, 2, 4, 8, ...)");
    }
}

/// The jump to `ours`, as long as what it stands for: `jmp [rip+0]`, the address, four bytes of nothing.
fn jump(ours: usize) -> [u8; PASS] {
    let mut code = [0; PASS];
    code[..6].copy_from_slice(&[0xFF, 0x25, 0x00, 0x00, 0x00, 0x00]);
    code[6..14].copy_from_slice(&(ours as u64).to_le_bytes());
    code[14..].copy_from_slice(&[0x0F, 0x1F, 0x40, 0x00]);
    code
}

/// Compares the look, and then puts the jump to ours over all of it but its last instruction.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    PASS_AT.store(base + LOOK.at + PASS, Ordering::Release);
    // SAFETY: three whole instructions, compared above; ours does the same and comes back to the one behind them.
    unsafe { cmac_loader::patch(base + LOOK.at, &LOOK.bytes[..PASS], &jump(looked_at as *const () as usize)) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// What the title has in some registers after the look.
    #[repr(C)]
    #[derive(Debug, Default, PartialEq)]
    struct Left {
        mask: u64,
        number: f64,
        word: u64,
    }

    type Round = extern "system" fn(*const [usize; 3], *mut Left, f64, u64) -> u32;

    /// The look with a beginning of our own and an end that notes what is in r12, xmm2 and r9: `round(request, ..) ->
    /// 1` if the request is passed over.
    fn round(image: &Image) -> Round {
        // push rdi; push r12; mov rdi, rcx
        let begin = [0x57, 0x41, 0x54, 0x48, 0x89, 0xCF];
        image.write(LOOK.at - begin.len(), &begin);
        // mov ecx, 0 (or 1); mov [rdx], r12; movsd [rdx+8], xmm2; mov [rdx+10h], r9; mov eax, ecx; pop r12; pop rdi; ret
        #[rustfmt::skip]
        let end = |passed| [
            0xB9, passed, 0x00, 0x00, 0x00, 0x4C, 0x89, 0x22, 0xF2, 0x0F, 0x11, 0x52, 0x08, 0x4C, 0x89, 0x4A, 0x10, 0x89, 0xC8,
            0x41, 0x5C, 0x5F, 0xC3,
        ];
        let behind = LOOK.at + LOOK.bytes.len();
        image.write(behind, &end(0));
        let next = i32::from_le_bytes(LOOK.bytes[PASS + 2..].try_into().unwrap());
        image.write(behind.wrapping_add_signed(next as isize), &end(1));
        // SAFETY: the code just written, for this signature.
        unsafe { std::mem::transmute::<usize, Round>(image.base + LOOK.at - begin.len()) }
    }

    #[test]
    fn an_emptied_request_is_passed_over_and_the_others_go_as_before() {
        // (Ours keeps the registers it has.)
        if !std::arch::is_x86_feature_detected!("avx") {
            return;
        }
        let image = Image::new(&SITES);
        let round = round(&image);
        let look = |request: &[usize; 3]| {
            let mut left = Left::default();
            let passed = round(request, &mut left, 0.625, 0x1234_5678_9ABC_DEF0);
            assert_eq!(left, Left { mask: 0xFFFF_FFFF_0000_0000, number: 0.625, word: 0x1234_5678_9ABC_DEF0 });
            passed == 1
        };
        let holding = || {
            [0x00u8, 0x01, 0x7F, 0x80, 0xFF].map(|state| {
                // (The bytes beside it say the other thing.)
                let mut held = [!state; 0x40];
                held[0x28] = state;
                look(&[0, 0, held.as_ptr() as usize])
            })
        };
        let expected = [false, false, false, true, true];
        assert_eq!(holding(), expected, "as the title has it");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!(image.read(LOOK.at + PASS, 6), LOOK.bytes[PASS..], "the way to the next is the title's own");
        assert_eq!(holding(), expected, "as before");
        assert_eq!(EMPTIED.load(Ordering::Relaxed), 0);
        // Before, this read address 28h.
        assert!(look(&[0, 0, 0]) && look(&[0, 0, 0]));
        assert_eq!(EMPTIED.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn the_jump_is_as_long_as_what_it_stands_for() {
        let code = jump(0x1122_3344_5566_7788);
        assert_eq!(code[..6], [0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(code[6..14], [0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]);
        assert_eq!(LOOK.bytes[PASS..PASS + 2], [0x0F, 0x88], "`js` is behind it");
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
