//! `CMAC_CUTSCENE_QUESTION` (on unless `0`): whether a cutscene plays, asked where no script runs.
//!
//! The title answers by the script that runs on the thread that asks, and reads through what it has of it without a
//! look. While the world loads there is none, and the title ended there (`+0x1d7b3b0`); a mod that asks at every tick
//! does so some seconds after the start. Without a script no cutscene plays that the question could mean: no.
//!
//! Only the read itself is ours now. The two functions that find the script are not compared: they read the thread's
//! storage, and the loader has changed those reads by the time the guards are put in.

use std::sync::atomic::{AtomicU64, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_CUTSCENE_QUESTION";

/// The question, up to its first read of the script: with a certain thing there it answers "yes" at once; else it asks for
/// the script's number and by that for the script, and reads `mov ecx, [rax+248h]`.
#[rustfmt::skip]
const ASKED: Site = Site {
    at: 0x1D7_B380,
    bytes: &[
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x68, 0x48, 0x83, 0x3D, 0x4C, 0x17, 0xC7, 0x08, 0x00,
        0xB0, 0x01, 0x0F, 0x85, 0x3B, 0x5A, 0x00, 0x00, 0x48, 0x8D, 0x74, 0x24, 0x64, 0x48, 0x89, 0xF1, 0xE8, 0x57, 0x6B, 0x1E,
        0x03, 0x8B, 0x0E, 0xE8, 0x80, 0x6B, 0x1E, 0x03, 0x8B, 0x88, 0x48, 0x02, 0x00, 0x00,
    ],
};
/// Where the read is in it.
const READ: usize = 48;
/// Its end, with the answer in `al`: the stack and the registers given back, `ret`.
const ANSWERS: Site =
    Site { at: 0x1D8_0DD7, bytes: &[0x48, 0x83, 0xC4, 0x68, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5E, 0x41, 0x5F, 0xC3] };
/// What [`place`] compares; it changes the read alone.
pub(super) const SITES: [&Site; 2] = [&ASKED, &ANSWERS];

static NO_SCRIPT: AtomicU64 = AtomicU64::new(0);

/// In place of the read, called: the same, and with no script on to [`no_script`], which comes back at [`ANSWERS`].
fn reads_if_there() -> Vec<u8> {
    let back = (ANSWERS.at - (ASKED.at + READ + 5)) as u32;
    // test rax, rax; jz +7; mov ecx, [rax+248h]; ret; add qword [rsp], back; jmp
    let mut stub = vec![0x48, 0x85, 0xC0, 0x74, 0x07];
    stub.extend(&ASKED.bytes[READ..]);
    stub.extend([0xC3, 0x48, 0x81, 0x04, 0x24]);
    stub.extend(back.to_le_bytes());
    stub.extend(site::jump(no_script as *const () as usize));
    stub
}

/// The answer.
extern "system" fn no_script() -> u8 {
    let times = NO_SCRIPT.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(times) {
        tracing::info!("cutscene question: asked where no script runs, where the title ended; {times} times so far (said at 1, 2, 4, 8, ...)");
    }
    0
}

/// Compares the question, and then has it answer "no" without a script.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // SAFETY: one whole instruction behind a call, compared above, that no branch goes to; the stub reads the same, or goes
    // to the question's own end with the answer where that has it.
    unsafe { cmac_loader::call_stub(base + ASKED.at + READ, &ASKED.bytes[READ..], &reads_if_there()) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// What it looks at first, and the two functions it calls.
    const THERE: usize = 0xA9E_CAE0;
    const NUMBER: usize = 0x4F6_1F00;
    const SCRIPT: usize = 0x4F6_1F30;

    #[test]
    fn the_calls_are_for_the_number_and_the_script_and_the_read_is_behind_them() {
        assert_eq!((site::goes_to(&ASKED, 36), site::goes_to(&ASKED, 43)), (NUMBER, SCRIPT));
        assert_eq!((ASKED.bytes.len() - READ, ASKED.at + READ), (6, 0x1D7_B3B0));
        assert_eq!(ASKED.at + 28 + 0x5A3B, ANSWERS.at, "where it answers yes");
    }

    #[test]
    fn without_a_script_the_answer_is_no_and_with_one_it_is_the_titles() {
        let image = Image::new(&SITES);
        // Behind the read: mov al, cl; jmp to the end
        let behind = ASKED.at + ASKED.bytes.len();
        image.write(behind, &[0x88, 0xC8, 0xE9]);
        image.write(behind + 3, &((ANSWERS.at - behind - 7) as u32).to_le_bytes());
        // mov dword [rcx], 7; ret, and mov rax, script; ret where the number is that
        image.write(NUMBER, &[0xC7, 0x01, 0x07, 0x00, 0x00, 0x00, 0xC3]);
        let script = |at: usize| {
            // xor eax, eax; cmp ecx, 7; jne +10; mov rax, at; ret
            image.write(SCRIPT, &[0x31, 0xC0, 0x83, 0xF9, 0x07, 0x75, 0x0A, 0x48, 0xB8]);
            image.write(SCRIPT + 9, &at.to_le_bytes());
            image.write(SCRIPT + 17, &[0xC3]);
        };
        let there = |there: usize| image.write(THERE, &there.to_le_bytes());
        // SAFETY: the title's question, for its signature.
        let plays = unsafe { std::mem::transmute::<usize, extern "system" fn() -> u8>(image.base + ASKED.at) };
        let mut kept = [0xEEu8; 0x250];
        kept[0x248..0x24C].copy_from_slice(&5u32.to_le_bytes());
        there(0);
        script(kept.as_ptr() as usize);
        assert_eq!(plays(), 5, "as the title has it");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!((plays(), NO_SCRIPT.load(Ordering::Relaxed)), (5, 0), "as before");
        script(0);
        // Before, this read address 248h.
        assert_eq!((plays(), plays(), NO_SCRIPT.load(Ordering::Relaxed)), (0, 0, 2));
        there(1);
        assert_eq!((plays(), NO_SCRIPT.load(Ordering::Relaxed)), (1, 2), "no script is looked up then");
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
