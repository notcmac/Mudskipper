//! `CMAC_KEEP_DRAWN_SHADER` (off unless asked for): a shader that a frame may still draw with is not freed.
//!
//! When a graphics option changes, the title makes what it draws with anew. One of its shaders it empties
//! and frees at once and then makes another. But a frame takes that shader's address along when it is put
//! together and is recorded later, by other threads: one that is on its way at that moment draws with
//! memory that is somebody else's by then (`+0x5387667`).
//!
//! The old one stays as it is now: some kilobytes for each such change, and nothing in play.

use std::sync::atomic::{AtomicU64, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_KEEP_DRAWN_SHADER";

/// `mov rcx, rsi; call` (the shader is emptied); `mov edx, 40h; mov rcx, rsi; call` (its 64 bytes are given
/// back to the title's memory).
#[rustfmt::skip]
const FREED: Site = Site {
    at: 0x328_F9A1,
    bytes: &[
        0x48, 0x89, 0xF1, 0xE8, 0x87, 0x06, 0xD2, 0x01, 0xBA, 0x40, 0x00, 0x00, 0x00, 0x48, 0x89, 0xF1, 0xE8, 0x7A, 0xC7, 0xB0,
        0x01,
    ],
};
/// Where the first call is in it.
const EMPTY: usize = 3;
const EMPTY_BYTES: [u8; 5] = [0xE8, 0x87, 0x06, 0xD2, 0x01];
/// Where the second one begins to be made ready, and a jump of two bytes from there past it.
const GIVE_BACK: usize = 8;
const PAST: [u8; 2] = [0xEB, 0x0B];
/// What [`place`] compares and changes.
pub(super) const SITES: [&Site; 1] = [&FREED];

static KEPT: AtomicU64 = AtomicU64::new(0);

/// In place of the function that empties it.
extern "system" fn kept(_shader: usize) {
    let kept = KEPT.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(kept) {
        tracing::info!("drawn shader: {kept} that a frame may still have drawn with were kept instead of freed so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares the place, and then has the shader neither given back nor emptied.
///
/// # Safety
/// `base` is a mapped image that reaches past it, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    // SAFETY: the beginning of a whole instruction, compared above; the jump ends behind the call, and what is left of
    // the instruction is not run.
    unsafe { cmac_loader::patch(base + FREED.at + GIVE_BACK, &FREED.bytes[GIVE_BACK..GIVE_BACK + PAST.len()], &PAST) }
        .map_err(|e| e.to_string())?;
    // (If this fails the shader is emptied as it always was; its 64 bytes stay.)
    // SAFETY: a direct call, compared above; ours takes the same, and the title asks for no answer.
    unsafe { cmac_loader::call_site(base + FREED.at + EMPTY, &EMPTY_BYTES, kept as *const () as usize) }
        .map_err(|e| format!("it is still emptied: {e}"))
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    /// What the title calls: the one that empties the shader, and the one that gives memory back.
    const EMPTIES: usize = 0x4FB_0030;
    const FREES: usize = 0x4D9_C130;

    #[test]
    fn the_calls_are_the_two_and_the_jump_ends_behind_them() {
        assert_eq!(FREED.bytes[EMPTY..EMPTY + 5], EMPTY_BYTES);
        assert_eq!(site::goes_to(&FREED, EMPTY), EMPTIES);
        assert_eq!(site::goes_to(&FREED, 16), FREES);
        assert_eq!(GIVE_BACK, EMPTY + EMPTY_BYTES.len());
        assert_eq!(GIVE_BACK + PAST.len() + usize::from(PAST[1]), FREED.bytes.len());
    }

    #[test]
    fn the_old_shader_stays_as_it_is() {
        let image = Image::new(&SITES);
        // push rsi; sub rsp, 20h; mov rsi, rcx
        let begin = [0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE];
        image.write(FREED.at - begin.len(), &begin);
        // add rsp, 20h; pop rsi; ret
        image.write(FREED.at + FREED.bytes.len(), &[0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3]);
        // mov byte [rcx], 1; ret, and mov [rcx+1], dl; ret
        image.write(EMPTIES, &[0xC6, 0x01, 0x01, 0xC3]);
        image.write(FREES, &[0x88, 0x51, 0x01, 0xC3]);
        // SAFETY: the code just written, for this signature.
        let change = unsafe {
            std::mem::transmute::<usize, extern "system" fn(*mut [u8; 64])>(image.base + FREED.at - begin.len())
        };
        let changed = || {
            let mut shader = [0u8; 64];
            change(&mut shader);
            (shader[0], shader[1])
        };
        assert_eq!(changed(), (1, 0x40), "as the title has it");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        let before = KEPT.load(Ordering::Relaxed);
        assert_eq!(changed(), (0, 0), "neither emptied nor given back");
        assert_eq!(KEPT.load(Ordering::Relaxed) - before, 1);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
