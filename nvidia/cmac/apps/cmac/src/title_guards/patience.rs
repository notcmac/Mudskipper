//! The title waits for memory as long as on the console, however many frames that is (build 1.0.2.1).
//!
//! Before it saves, and at thirty other places, the title asks for a buffer and gives up when it is not there
//! after so many *frames*: a hundred for a save, more than three seconds at the console's thirty a second, and
//! less than one at a hundred and twenty. Then the save is not written.
//!
//! One function writes the frame up to which it waits, one asks whether that is past ([`READS`]); nobody else
//! knows that number. Both read the title's count of frames. Here they read a count of ours, which goes on by
//! a thirtieth of a second's step at a time and never by more than one step a frame: what is given up after a
//! hundred frames has had both a hundred frames and the time of a hundred of the console's.
//!
//! `CMAC_BUFFER_PATIENCE=0` leaves the title's own.

/// The title's count of frames.
const FRAMES: usize = 0xABB_EF44;
/// `mov eax, [the count]`: where the frame is worked out up to which it waits, and where it asks whether that is past.
const READS: [(usize, [u8; 6]); 2] =
    [(0x142_0EEB, [0x8B, 0x05, 0x53, 0xE0, 0x79, 0x09]), (0x259_67E7, [0x8B, 0x05, 0x57, 0x87, 0x62, 0x08])];
const _: () = assert!(READS[0].0 + 6 + 0x979_E053 == FRAMES && READS[1].0 + 6 + 0x862_8757 == FRAMES);

/// For the known build's image at `base`, before the title runs.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_core::switch::on_unless_off("CMAC_BUFFER_PATIENCE") {
        tracing::info!("buffers: the title waits for them by its own count of frames (CMAC_BUFFER_PATIENCE=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("buffers: the title waits for them by its own count of frames: this is another build of it");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    match unsafe { place(base) } {
        Ok(ours) => {
            cmac_gpu::patience::placed(ours);
            tracing::info!("buffers: the title waits for one to save as long as on the console, at any frame rate");
        }
        Err(why) => tracing::warn!("buffers: the title waits for them by its own count of frames ({why})"),
    }
}

/// Has both places read a count of ours, or neither. Where it is.
///
/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn place(base: usize) -> Result<usize, String> {
    for (at, code) in READS {
        // SAFETY: inside the image, by contract.
        if unsafe { ((base + at) as *const [u8; 6]).read() } != code {
            return Err(format!("+{at:#x} is not the code this was written for"));
        }
    }
    let ours = cmac_loader::near_data(base + READS[0].0, 4).map_err(|e| e.to_string())?;
    // (Both must reach it. Nothing is written before that is known.)
    let mut new = [READS[0].1; 2];
    for (new, (at, _)) in new.iter_mut().zip(READS) {
        let far = i32::try_from(ours as i64 - (base + at + 6) as i64).map_err(|_| format!("+{at:#x} is too far from our count"))?;
        new[2..].copy_from_slice(&far.to_le_bytes());
    }
    for k in 0..2 {
        let (at, code) = READS[k];
        // SAFETY: the instruction compared above, which reads four bytes as before.
        if let Err(e) = unsafe { cmac_loader::patch(base + at, &code, &new[k]) } {
            if k == 1 {
                // SAFETY: the one just written, back to what it was.
                let _ = unsafe { cmac_loader::patch(base + READS[0].0, &new[0], &READS[0].1) };
            }
            return Err(format!("+{at:#x}: {e}"));
        }
    }
    Ok(ours)
}

#[cfg(test)]
mod tests {
    use super::super::site::{self, image::Image};
    use super::*;

    fn both() -> Image {
        let image = Image::new(&[]);
        for (at, code) in READS {
            image.write(at, &code);
        }
        image
    }

    #[test]
    fn both_read_ours_or_neither() {
        let image = both();
        // SAFETY: the code of the test's own image, which nothing runs.
        let ours = unsafe { place(image.base) }.unwrap();
        for (at, _) in READS {
            let code = image.read(at, 6);
            let far = i32::from_le_bytes(code[2..6].try_into().unwrap());
            assert_eq!((&code[..2], (image.base + at + 6).wrapping_add_signed(far as isize)), (&[0x8B, 0x05][..], ours));
        }
        for wrong in READS {
            let image = both();
            image.write(wrong.0, &[0x90]);
            // SAFETY: as above.
            assert!(unsafe { place(image.base) }.is_err_and(|why| why.contains("not the code")));
            for (at, code) in READS.into_iter().filter(|r| r.0 != wrong.0) {
                assert_eq!(image.read(at, 6), code);
            }
        }
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_code_is_as_known() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        for (at, code) in READS {
            assert_eq!(site::in_file(&file, at, 6), code, "{at:#x}");
        }
        // The first is where the wait begins (`add eax, ebp`), the second where it is over (`cmp eax, [rsi+4]; jbe`).
        assert_eq!(site::in_file(&file, READS[0].0 + 6, 2), [0x01, 0xE8]);
        assert_eq!(site::in_file(&file, READS[1].0 + 6, 5), [0x3B, 0x46, 0x04, 0x76, 0x0C]);
    }
}
