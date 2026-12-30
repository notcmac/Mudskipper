//! `CMAC_LIGHT_CACHE_CLEAR` (on unless `0`): the light cache is cleared after a change of the graphics settings.
//!
//! A change of the settings in play has the title make the buffers and pictures of its light cache again, with
//! whatever their memory held before, and ask for them to be cleared: it sets a flag. But each frame's preparation
//! writes that flag anew before anybody reads it, and only from whether a loading screen has just gone. So the request
//! is lost, and light keeps colours that were never there.
//!
//! The request now goes where the preparation looks: into the byte that says that the last frame had a loading screen,
//! right behind the flag. The next frame has none, so its preparation finds that one has just gone and sets the flag
//! itself.

use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

use super::site::{self, Site};

pub(super) const SWITCH: &str = "CMAC_LIGHT_CACHE_CLEAR";

/// The end of such a change, a function that answers nothing: two calls and `mov byte [the flag], 1`.
#[rustfmt::skip]
const CHANGED: Site = Site {
    at: 0x570_97C0,
    bytes: &[
        0x48, 0x83, 0xEC, 0x28, 0xE8, 0xE7, 0x29, 0x94, 0xFF, 0x8B, 0x48, 0x58, 0xE8, 0x6F, 0xA3, 0x5C, 0xFB, 0xC6, 0x05, 0x00,
        0x47, 0x44, 0x01, 0x01, 0x48, 0x83, 0xC4, 0x28, 0xC3,
    ],
};
/// Where the request is in it, and how long it is.
const ASKS: usize = 17;
const ASKS_LEN: usize = 7;
/// The preparation: `cmp [the last frame's], bl` (this frame has a loading screen), and from there on up to
/// `mov [the flag], dil` (the last one had, this one has not).
#[rustfmt::skip]
const DECIDES: Site = Site {
    at: 0x22_CCDE,
    bytes: &[
        0x38, 0x1D, 0xF5, 0x11, 0x92, 0x06, 0x89, 0xDF, 0x0F, 0x95, 0xC0, 0x40, 0x80, 0xF7, 0x01, 0x40, 0x20, 0xC7, 0x89, 0xF8,
        0x40, 0x88, 0x3D, 0xDF, 0x11, 0x92, 0x06,
    ],
};
/// What [`place`] compares; it changes the request alone.
pub(super) const SITES: [&Site; 2] = [&CHANGED, &DECIDES];

/// The byte that says that the last frame had a loading screen. (The flag is the one before it.)
const LAST_FRAME: usize = 0x6B4_DED9;

static LAST_FRAME_AT: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicU64 = AtomicU64::new(0);

/// In place of the request.
extern "system" fn asks() {
    // SAFETY: the title's own byte, which its threads write as a whole; its address was stored before this could be called.
    unsafe { AtomicU8::from_ptr(LAST_FRAME_AT.load(Ordering::Relaxed) as *mut u8) }.store(1, Ordering::Relaxed);
    let asked = ASKED.fetch_add(1, Ordering::Relaxed) + 1;
    if site::to_say(asked) {
        tracing::info!("light cache: cleared after a change of the graphics settings; {asked} times so far (said at 1, 2, 4, 8, ...)");
    }
}

/// Compares the request and the preparation, and then puts ours in place of the request.
///
/// # Safety
/// `base` is a mapped image that reaches past both, and no title code runs yet.
pub(super) unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: by the contract.
    unsafe { site::compare(base, &SITES) }?;
    LAST_FRAME_AT.store(base + LAST_FRAME, Ordering::Relaxed);
    let (at, old) = (base + CHANGED.at + ASKS, &CHANGED.bytes[ASKS..ASKS + ASKS_LEN]);
    // SAFETY: one whole instruction, compared above; behind it the function only returns, and answers nothing.
    unsafe { cmac_loader::call_stub(at, old, &site::jump(asks as *const () as usize)) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::image::Image;
    use super::*;

    const FLAG: usize = LAST_FRAME - 1;

    #[test]
    fn the_request_is_the_flags_and_the_preparation_reads_the_byte_behind_it() {
        let to = |site: &Site, at: usize, behind: usize| {
            (site.at + behind).wrapping_add_signed(i32::from_le_bytes(site.bytes[at..at + 4].try_into().unwrap()) as isize)
        };
        assert_eq!((CHANGED.bytes[ASKS..ASKS + 2].to_vec(), CHANGED.bytes[ASKS + 6]), (vec![0xC6, 0x05], 1));
        assert_eq!(to(&CHANGED, ASKS + 2, ASKS + ASKS_LEN), FLAG);
        assert_eq!((to(&DECIDES, 2, 6), to(&DECIDES, 23, 27)), (LAST_FRAME, FLAG));
    }

    #[test]
    fn the_frame_after_a_change_clears_it() {
        let image = Image::new(&SITES);
        // The two calls: mov rax, rsp; ret (something that can be read), and ret
        image.write(0x504_C1B0, &[0x48, 0x89, 0xE0, 0xC3]);
        image.write(0xCD_3B40, &[0xC3]);
        // push rbx; push rdi; mov ebx, ecx
        image.write(DECIDES.at - 4, &[0x53, 0x57, 0x89, 0xCB]);
        // mov [the last frame's], bl; pop rdi; pop rbx; ret
        let behind = DECIDES.at + DECIDES.bytes.len();
        image.write(behind, &[0x88, 0x1D]);
        image.write(behind + 2, &((LAST_FRAME - behind - 6) as u32).to_le_bytes());
        image.write(behind + 6, &[0x5F, 0x5B, 0xC3]);
        image.write(FLAG, &[0, 0]);
        // SAFETY: the code just written, for these signatures.
        let (change, prepare) = unsafe {
            (
                std::mem::transmute::<usize, extern "system" fn()>(image.base + CHANGED.at),
                std::mem::transmute::<usize, extern "system" fn(u8)>(image.base + DECIDES.at - 4),
            )
        };
        // Whether each of these frames clears it, by whether it has a loading screen.
        let frames = |loading: &[u8]| {
            loading.iter().map(|&loading| { prepare(loading); image.read(FLAG, 1)[0] }).collect::<Vec<_>>()
        };
        assert_eq!(frames(&[1, 1, 0, 0]), [0, 0, 1, 0], "as a loading screen goes");
        change();
        assert_eq!((image.read(FLAG, 1), frames(&[0, 0])), (vec![1], vec![0, 0]), "the title's request is lost");

        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        assert_eq!(frames(&[1, 1, 0, 0]), [0, 0, 1, 0], "as before");
        assert_eq!(ASKED.load(Ordering::Relaxed), 0);
        change();
        assert_eq!(frames(&[0, 0, 0]), [1, 0, 0], "once");
        assert_eq!(ASKED.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
