//! A pool that has nothing left to give answers "none" instead of stopping the game.
//!
//! The function at `+0xc32580` takes an element from a pool. It has a way out for "there is none",
//! which its callers know, but stops the game (`int3`) when the pool is used up or was never made. The
//! stop is now a jump to that way out.

use super::site::{self, Site};

/// `xor edi, edi; jmp` to [`LEAVE`], the way out for "none"; the stop; `xor edi, edi`.
const STOP: Site = Site { at: 0xC3_263B, bytes: &[0x31, 0xFF, 0xE9, 0xA6, 0x00, 0x00, 0x00, 0xCC, 0x31, 0xFF] };
/// Where the stop is in it. The byte after it is only ever reached from the stop.
const AT: usize = 7;
/// A jump of two bytes to the beginning of [`STOP`].
const JUMP: [u8; 2] = [0xEB, 0xF7];
/// The function's end: `mov rax, rdi`, the stack and the registers given back, `ret`.
#[rustfmt::skip]
const LEAVE: Site = Site {
    at: 0xC3_26E8,
    bytes: &[0x48, 0x89, 0xF8, 0x48, 0x83, 0xC4, 0x28, 0x5B, 0x5D, 0x5F, 0x5E, 0x41, 0x5E, 0x41, 0x5F, 0xC3],
};
/// What [`place`] compares; it changes two bytes of the first.
pub(super) const SITES: [&Site; 2] = [&STOP, &LEAVE];

/// Compares the stop and the way out, and then puts the jump in place of the stop.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // SAFETY: the stop, compared above, and the first byte of what only it leads to.
    unsafe { cmac_loader::patch(base + STOP.at + AT, &STOP.bytes[AT..AT + JUMP.len()], &JUMP) }
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    #[test]
    fn the_stop_becomes_the_way_out_for_none() {
        assert_eq!(STOP.bytes[AT], 0xCC);
        assert_eq!((AT + 2).wrapping_add_signed(JUMP[1] as i8 as isize), 0, "to the beginning of the site");
        assert_eq!(site::goes_to(&STOP, 2), LEAVE.at);
        let image = Image::new(&SITES);
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!(image.read(STOP.at, 10), [0x31, 0xFF, 0xE9, 0xA6, 0x00, 0x00, 0x00, 0xEB, 0xF7, 0xFF]);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
