//! `CMAC_NO_MODEL` (on unless `0`): whether a model is there, asked with the number that means no model.
//!
//! The title looks the model up in a table by its number. For "no model" it takes the largest number there is
//! instead, reads 16 GB behind the table, and ends there. The answer is now the one for a model that is not
//! loaded: no.

use std::sync::atomic::{AtomicU64, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_NO_MODEL";

/// The question's beginning: the number without its upper four bits, `je` to [`NONE`] where that is all ones; the
/// table; `jne` to [`ANSWERS`] with "yes" where the model's place in it is taken.
#[rustfmt::skip]
const ASKED: Site = Site {
    at: 0x4E6_8560,
    bytes: &[
        0x56, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xC8, 0x89, 0xCE, 0x25, 0xFF, 0xFF, 0xFF, 0x0F, 0x3D, 0xFF, 0xFF, 0xFF, 0x0F,
        0x74, 0x4B, 0x48, 0x8B, 0x0D, 0x1B, 0x40, 0xD6, 0x05, 0x89, 0xC0, 0xB3, 0x01, 0x66, 0x83, 0x3C, 0x81, 0xFF, 0x75, 0x0B,
    ],
};
/// Its end: `mov eax, ebx`, the stack and the registers given back, `ret`.
const ANSWERS: Site = Site { at: 0x4E6_8593, bytes: &[0x89, 0xD8, 0x48, 0x83, 0xC4, 0x28, 0x5B, 0x5E, 0xC3] };
/// Where it goes for "no model": `mov eax, -1; jmp` back to the table. Nothing else comes here.
const NONE: Site = Site { at: 0x4E6_85C1, bytes: &[0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0xEB, 0xAE] };
/// What [`place`] compares; it changes the last.
pub(super) const SITES: [&Site; 3] = [&ASKED, &ANSWERS, &NONE];

static ASKED_OF_NONE: AtomicU64 = AtomicU64::new(0);

/// In place of [`NONE`], called: `xor ebx, ebx; add qword [rsp], ..`, by which it comes back at [`ANSWERS`]; and on to
/// what says it.
fn answers_no() -> Vec<u8> {
    let back = ANSWERS.at as i64 - (NONE.at as i64 + 5);
    let mut stub = vec![0x31, 0xDB, 0x48, 0x83, 0x04, 0x24, i8::try_from(back).expect("both lie in one function") as u8];
    stub.extend(site::jump(asked_of_none as *const () as usize));
    stub
}

extern "system" fn asked_of_none() {
    let times = ASKED_OF_NONE.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(times) {
        tracing::info!("no model: asked whether it is there, where the title ended; {times} times so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares the question, and then has it answer "no" for no model.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // SAFETY: two whole instructions, compared above and entered at the first alone; the stub goes to the question's own
    // end with its answer where that takes it, and what a call may change is not looked at any more there.
    unsafe { cmac_loader::call_stub(base + NONE.at, NONE.bytes, &answers_no()) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// Where the title keeps the table's address.
    const TABLE: usize = 0xABC_C598;

    #[test]
    fn no_model_is_not_there_and_the_others_answer_as_before() {
        let image = Image::new(&SITES);
        // A place that is not taken, which the title looks at more closely, is "no" here: xor ebx, ebx; jmp to the end
        image.write(ASKED.at + ASKED.bytes.len(), &[0x31, 0xDB, 0xEB, 0x07]);
        let table: [[u16; 2]; 3] = [[4, 9], [u16::MAX, 9], [0, 9]];
        image.write(TABLE, &(table.as_ptr() as usize).to_le_bytes());
        // SAFETY: the title's question, for its signature.
        let is_there = unsafe { std::mem::transmute::<usize, extern "system" fn(u32) -> u8>(image.base + ASKED.at) };
        let all = || [0, 1, 2, 0x3000_0002].map(|model| is_there(model));
        assert_eq!(all(), [1, 0, 1, 1], "as the title has it");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!((all(), ASKED_OF_NONE.load(Ordering::Relaxed)), ([1, 0, 1, 1], 0), "as before");
        // Before, this read 16 GB behind the table.
        assert_eq!([0x0FFF_FFFF, u32::MAX].map(|model| is_there(model)), [0, 0]);
        assert_eq!(ASKED_OF_NONE.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
