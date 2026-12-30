//! `CMAC_UPLOAD_LIST_END` (off unless asked for): a job that goes round a list ends with its own list.
//!
//! One of the title's jobs collects the queues that still have work of the card's, 64 at most, and
//! goes round them until each is through. One that is through is taken out, and what is behind it
//! moves up. Whether to go round once more it asks of a count that all threads share. Where another
//! thread gives a queue work just as the last one is taken out, the job goes on with an empty list:
//! it takes a queue out once more, moves up eight bytes less than none, and writes past the end of
//! its stack. Players met it shortly after a teleport, when very much is loaded at once.
//!
//! The job now ends when its own list is empty. The queue that got work meanwhile is the next job's.
//!
//! The log cannot say when this saved a game: only the count that the threads share tells such an end
//! from every other end of the job, and where the title keeps that count is not known here.

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_UPLOAD_LIST_END";

/// A queue is out: `mov eax, [rsi+4]; dec eax; mov [rsi+4], eax; jmp` on. The job's end is right behind.
const ON: Site = Site { at: 0x53F_EB7B, bytes: &[0x8B, 0x46, 0x04, 0xFF, 0xC8, 0x89, 0x46, 0x04, 0xEB, 0xAF] };
/// `dec dword [rsi+4]; mov eax, [rsi+4]; jnz` on, and two bytes of nothing.
const ENDS: [u8; 10] = [0xFF, 0x4E, 0x04, 0x8B, 0x46, 0x04, 0x75, 0xB1, 0x66, 0x90];
/// What [`place`] compares and changes.
pub(super) const SITES: [&Site; 1] = [&ON];

/// Compares the place, and then has the job end there with its list.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // SAFETY: whole instructions, compared above; ours are as long, leave the same in eax and in the list, and go on
    // where the title's went or to the job's end behind them.
    unsafe { cmac_loader::patch(base + ON.at, ON.bytes, &ENDS) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// Where the test's job begins, and where the title's goes on: so many bytes before the place.
    const BEGIN: usize = 0x80;
    const GOES_ON: usize = 0x47;

    /// The place with a beginning and two ways out of our own.
    fn job() -> Image {
        let image = Image::new(&SITES);
        // push rsi; mov rsi, rcx; jmp to the place
        image.write(ON.at - BEGIN, &[0x56, 0x48, 0x89, 0xCE, 0xEB, (BEGIN - 6) as u8]);
        // It goes on: bts rax, 32; pop rsi; ret
        image.write(ON.at - GOES_ON, &[0x48, 0x0F, 0xBA, 0xE8, 0x20, 0x5E, 0xC3]);
        // It ends: pop rsi; ret
        image.write(ON.at + ON.bytes.len(), &[0x5E, 0xC3]);
        image
    }

    /// One queue taken out of a list of `count`: whether the job goes on, what it has in eax, and what the list says.
    fn one_out(image: &Image, count: u32) -> (bool, u32, u32) {
        // SAFETY: the code of `job`, for this signature.
        let run = unsafe {
            std::mem::transmute::<usize, extern "system" fn(*mut [u32; 2]) -> u64>(image.base + ON.at - BEGIN)
        };
        let mut list = [64, count];
        let said = run(&mut list);
        assert_eq!(list[0], 64);
        (said >> 32 == 1, said as u32, list[1])
    }

    #[test]
    fn the_job_ends_when_the_last_queue_is_out() {
        let image = job();
        for count in [64, 3, 2, 1] {
            assert_eq!(one_out(&image, count), (true, count - 1, count - 1), "as the title has it");
        }
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        for count in [64, 3, 2] {
            assert_eq!(one_out(&image, count), (true, count - 1, count - 1), "as before");
        }
        assert_eq!(one_out(&image, 1), (false, 0, 0));
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
