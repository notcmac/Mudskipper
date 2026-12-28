//! A thing that was only just made has not moved, for the sun's shadows (build 1.0.2.1).
//!
//! For each thing it draws the title works out how far it moved since the frame before, and the traced
//! shadows of the sun use that to find what they knew of the place. Of a thing that is new the title
//! has no older place: it takes the middle of the world for it, the way becomes hundreds of metres long,
//! and the shadow around such a thing is noise for some frames. Where people and cars come and go all the
//! time that is seen as dots along the street.
//!
//! The one store of that way (`+0x8fbd8`) now writes "has not moved" where there is no older place, and
//! where the way is 64 metres or more, which nothing goes in one frame. `CMAC_STILL_THINGS=0` leaves it.

/// `mov [rdi+0F4h], eax`: the way, packed into 32 bits.
const STORE: (usize, [u8; 6]) = (0x8_FBD8, [0x89, 0x87, 0xF4, 0x00, 0x00, 0x00]);
/// What comes before it: the way's parts put together in eax.
const BEFORE: (usize, [u8; 16]) = (
    0x8_FBC8,
    [0x45, 0x09, 0xC2, 0x45, 0x09, 0xD3, 0x41, 0x81, 0xE3, 0x00, 0xFC, 0xFB, 0xFF, 0x44, 0x09, 0xD8],
);

/// A packed way of 64 metres: its topmost 5 bits are the power of two of the largest part, 24 more than that of a
/// part's 9 bits.
const FAR: u32 = 22 << 27;

/// Called in place of the store: eax is the way, rdi the thing, and `rsi + 30h` its older place, four words that are
/// all 0 where it has none. All registers but the way's memory stay as they are, and so do the flags.
#[rustfmt::skip]
const STUB: [u8; 40] = {
    let far = FAR.to_le_bytes();
    [
        0x9C, // pushfq
        0x3D, far[0], far[1], far[2], far[3], // cmp eax, FAR
        0x73, 0x0C, // jae still
        0x50, // push rax
        0x48, 0x8B, 0x46, 0x30, // mov rax, [rsi+30h]
        0x48, 0x0B, 0x46, 0x38, // or rax, [rsi+38h]
        0x58, // pop rax
        0x75, 0x0C, // jnz moved
        // still:
        0xC7, 0x87, 0xF4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // mov dword [rdi+0F4h], 0
        0x9D, 0xC3, // popfq; ret
        // moved:
        0x89, 0x87, 0xF4, 0x00, 0x00, 0x00, // mov [rdi+0F4h], eax
        0x9D, 0xC3, // popfq; ret
    ]
};

/// For the known build's image at `base`, before the title runs.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_core::switch::on_unless_off("CMAC_STILL_THINGS") {
        tracing::info!("still things: the title's own way of a new thing (CMAC_STILL_THINGS=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("still things: left as they are: this is another build of the title");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("still things: a thing just made counts as standing still for the sun's shadows"),
        Err(why) => tracing::warn!("still things: left as they are ({why})"),
    }
}
/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    // SAFETY: inside the image, by the contract.
    if unsafe { std::slice::from_raw_parts((base + BEFORE.0) as *const u8, BEFORE.1.len()) } != BEFORE.1 {
        return Err(format!("+{:#x} is not the code this was written for", BEFORE.0));
    }
    // SAFETY: one whole instruction, which is compared first; the stub stores as it does, or 0.
    unsafe { cmac_loader::call_stub(base + STORE.0, &STORE.1, &STUB) }.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::site::{Site, image::Image};
    use super::*;

    const SITES: [&Site; 2] = [&Site { at: BEFORE.0, bytes: &BEFORE.1 }, &Site { at: STORE.0, bytes: &STORE.1 }];

    /// The title's store as a function of the way, the thing and its older matrix.
    #[test]
    fn a_new_thing_and_one_that_jumped_stand_still_and_all_else_moves() {
        let image = Image::new(&SITES);
        // SAFETY: the code of the test's own image, which nothing runs now.
        unsafe { place(image.base) }.unwrap();
        const BEGIN: usize = STORE.0 - 0x40;
        #[rustfmt::skip]
        let mut begin = vec![
            0x57, 0x56, 0x48, 0x83, 0xEC, 0x28, // push rdi; push rsi; sub rsp, 28h
            0x89, 0xC8, // mov eax, ecx
            0x48, 0x89, 0xD7, // mov rdi, rdx
            0x4C, 0x89, 0xC6, // mov rsi, r8
            0xE9, // jmp the store
        ];
        begin.extend((STORE.0 as i32 - (BEGIN + begin.len() + 4) as i32).to_le_bytes());
        image.write(BEGIN, &begin);
        // add rsp, 28h; pop rsi; pop rdi; ret
        image.write(STORE.0 + STORE.1.len(), &[0x48, 0x83, 0xC4, 0x28, 0x5E, 0x5F, 0xC3]);
        // SAFETY: the code just written, for this signature.
        let store = unsafe {
            std::mem::transmute::<usize, extern "system" fn(u32, *mut u32, *const u32) -> u32>(image.base + BEGIN)
        };
        let ask = |way: u32, older: [u32; 4]| {
            let (mut thing, mut matrix) = ([0xAAAA_AAAAu32; 64], [7u32; 16]);
            matrix[0x30 / 4..].copy_from_slice(&older);
            assert_eq!(store(way, thing.as_mut_ptr(), matrix.as_ptr()), way, "eax stays");
            assert!(thing.iter().enumerate().all(|(n, &word)| n == 0xF4 / 4 || word == 0xAAAA_AAAA));
            thing[0xF4 / 4]
        };
        let near = 21 << 27 | 0x3FFFF;
        for n in 0..4 {
            let mut older = [0; 4];
            older[n] = 5;
            assert_eq!(ask(near, older), near, "one word is a place");
        }
        assert_eq!(ask(near, [0; 4]), 0);
        assert_eq!(ask(FAR, [5; 4]), 0);
        assert_eq!(ask(u32::MAX, [5; 4]), 0);
        assert_eq!(ask(0, [5; 4]), 0);
    }

    #[test]
    fn other_code_is_left_as_it_is() {
        Image::new(&SITES).refuses_other_code(&SITES, place);
    }
}
