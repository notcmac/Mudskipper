//! `CMAC_MANY_DOORS` (on unless `0`): the doors in sight are gone through once, however many there are.
//!
//! For each picture the title goes through the doors and windows it sees, up to 350 of them, and counts them in
//! one byte. With more than 255 in sight the count is back at 0 before it reaches the last one: the loop has no
//! end, its thread never comes back and the picture stands still for good.
//!
//! The byte is the low part of a register whose rest is nought all the time, so the count is now read and raised
//! whole. With 255 or fewer nothing is different.

use std::sync::atomic::{AtomicU64, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_MANY_DOORS";

/// How many there are, as the loop's end is told later: `mov r12d, [the number]`.
const MANY: Site = Site { at: 0x4D_B3BC, bytes: &[0x44, 0x8B, 0x25, 0xF5, 0x74, 0x05, 0x07] };
/// The count begins, all of its register: `xor r14d, r14d`.
const BEGINS: Site = Site { at: 0x4D_B448, bytes: &[0x45, 0x31, 0xF6] };
/// `movzx eax, r14b; lea rcx, [the list]; mov rbx, [rcx+rax*8+0E08h]`: the door of this turn.
#[rustfmt::skip]
const DOOR: Site = Site {
    at: 0x4D_B4E2,
    bytes: &[
        0x41, 0x0F, 0xB6, 0xC6, 0x48, 0x8D, 0x0D, 0xD3, 0x5A, 0x05, 0x07, 0x48, 0x8B, 0x9C, 0xC1, 0x08, 0x0E, 0x00, 0x00,
    ],
};
/// Where the count is put aside, all of its register, while the title has another use for it: `mov [rsp+58h], r14d`.
const ASIDE: Site = Site { at: 0x4D_B549, bytes: &[0x44, 0x89, 0x74, 0x24, 0x58] };
/// `inc r14b; movzx eax, r14b; cmp [rsp+0ACh], eax; jg` to the next turn.
#[rustfmt::skip]
const NEXT: Site = Site {
    at: 0x4D_BD4E,
    bytes: &[
        0x41, 0xFE, 0xC6, 0x41, 0x0F, 0xB6, 0xC6, 0x39, 0x84, 0x24, 0xAC, 0x00, 0x00, 0x00, 0x0F, 0x8F, 0x6C, 0xF7, 0xFF, 0xFF,
    ],
};
/// What [`place`] compares; it changes the first instruction of [`DOOR`] and the first two of [`NEXT`].
pub(super) const SITES: [&Site; 5] = [&MANY, &BEGINS, &DOOR, &ASIDE, &NEXT];

/// `mov eax, r14d`, and a byte of nothing.
const WHOLE: [u8; 4] = [0x44, 0x89, 0xF0, 0x90];
/// How long the first two of [`NEXT`] are.
const RAISED: usize = 7;

static MORE: AtomicU64 = AtomicU64::new(0);

/// In place of those two: the same with the whole register, and where the count comes to 256 on to [`past_a_byte`].
fn raised_whole() -> Vec<u8> {
    // inc r14d; mov eax, r14d; cmp eax, 100h; je +1; ret; jmp
    let mut stub = vec![0x41, 0xFF, 0xC6, 0x44, 0x89, 0xF0, 0x3D, 0x00, 0x01, 0x00, 0x00, 0x74, 0x01, 0xC3];
    stub.extend(site::jump(past_a_byte as *const () as usize));
    stub
}

/// Says it and goes back to the title. What the loop still has in the other registers is not known, so all of them are
/// as they were, those a call may change too.
#[unsafe(naked)]
unsafe extern "system" fn past_a_byte() {
    core::arch::naked_asm!(
        "push rax",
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
        "call {more}",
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
        "pop rax",
        "ret",
        more = sym more,
    )
}

extern "system" fn more() {
    let times = MORE.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(times) {
        tracing::info!("doors in sight: more than 255, where the title went round for ever; {times} times so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares the loop's places, and then has the count read and raised whole.
///
/// # Safety
/// `base` is a mapped image that reaches past them, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // (The one alone changes nothing the title does: if the other fails, all is as it was.)
    // SAFETY: a whole instruction, compared above; the register's upper part is nought, as said at the top.
    unsafe { cmac_loader::patch(base + DOOR.at, &DOOR.bytes[..WHOLE.len()], &WHOLE) }.map_err(|e| e.to_string())?;
    // SAFETY: two whole instructions, compared above and entered at the first alone; the stub leaves the same in both
    // registers, and the title compares again behind it.
    unsafe { cmac_loader::call_stub(base + NEXT.at, &NEXT.bytes[..RAISED], &raised_whole()) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// Where the title has the doors' numbers.
    const LIST: usize = 0x753_0FC0 + 0xE08;
    /// Where the next turn begins: so many bytes before [`DOOR`].
    const TURN: usize = 0x4D_B4CE;
    /// The test gives up after so many turns.
    const MOST: u32 = 1000;

    #[repr(C)]
    #[derive(Debug, Default, PartialEq)]
    struct Seen {
        sum: u64,
        turns: u32,
        _none: u32,
        /// What two of the registers a call may change hold in the end.
        number: f64,
        word: u64,
    }

    /// The loop with a beginning, a body and an end of our own: `(how many, seen, 0.625, a word)`.
    fn round(image: &Image) -> impl Fn(u32) -> Seen {
        let to = |behind: usize, there: usize| (there as i64 - behind as i64) as i32;
        // push rbx; push r14; sub rsp, 108h; mov [rsp+0ACh], ecx; xor r14d, r14d; jmp to the first door
        let begin = 0x4D_B460;
        #[rustfmt::skip]
        let code = [
            0x53, 0x41, 0x56, 0x48, 0x81, 0xEC, 0x08, 0x01, 0x00, 0x00, 0x89, 0x8C, 0x24, 0xAC, 0x00, 0x00, 0x00, 0x45, 0x31, 0xF6,
            0xEB, (DOOR.at - begin - 22) as u8,
        ];
        image.write(begin, &code);
        image.write(TURN, &[0xEB, (DOOR.at - TURN - 2) as u8]);
        // add [rdx], rbx; inc dword [rdx+8]; cmp dword [rdx+8], MOST; je out; jmp on
        let body = DOOR.at + DOOR.bytes.len();
        let out = NEXT.at + NEXT.bytes.len();
        let mut code = vec![0x48, 0x01, 0x1A, 0xFF, 0x42, 0x08, 0x81, 0x7A, 0x08];
        code.extend(MOST.to_le_bytes());
        code.extend([0x0F, 0x84]);
        code.extend(to(body + code.len() + 4, out).to_le_bytes());
        code.push(0xE9);
        code.extend(to(body + code.len() + 4, NEXT.at).to_le_bytes());
        image.write(body, &code);
        // movsd [rdx+10h], xmm2; mov [rdx+18h], r9; add rsp, 108h; pop r14; pop rbx; ret
        #[rustfmt::skip]
        image.write(out, &[
            0xF2, 0x0F, 0x11, 0x52, 0x10, 0x4C, 0x89, 0x4A, 0x18, 0x48, 0x81, 0xC4, 0x08, 0x01, 0x00, 0x00, 0x41, 0x5E, 0x5B, 0xC3,
        ]);
        let doors: Vec<u8> = (1..=350u64).flat_map(u64::to_le_bytes).collect();
        image.write(LIST, &doors);
        // SAFETY: the code just written, for this signature.
        let run = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, *mut Seen, f64, u64)>(image.base + begin) };
        move |many| {
            let mut seen = Seen::default();
            run(many, &mut seen, 0.625, 0x1234_5678_9ABC_DEF0);
            seen
        }
    }

    #[test]
    fn every_door_has_one_turn() {
        // (Ours keeps the registers it has.)
        if !std::arch::is_x86_feature_detected!("avx") {
            return;
        }
        let image = Image::new(&SITES);
        let round = round(&image);
        let all = |many: u64| Seen { sum: many * (many + 1) / 2, turns: many as u32, number: 0.625, word: 0x1234_5678_9ABC_DEF0, _none: 0 };
        for many in [1, 7, 255] {
            assert_eq!(round(many as u32), all(many), "as the title has it");
        }
        assert_eq!([256, 350].map(|many| round(many).turns), [MOST; 2], "it went round for ever");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        for many in [1, 7, 255] {
            assert_eq!(round(many as u32), all(many), "as before");
        }
        assert_eq!(MORE.load(Ordering::Relaxed), 0);
        for many in [256, 257, 350] {
            assert_eq!(round(many as u32), all(many));
        }
        assert_eq!(MORE.load(Ordering::Relaxed), 3, "once for each picture");
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
