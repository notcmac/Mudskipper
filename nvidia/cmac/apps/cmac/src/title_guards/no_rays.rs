//! With ray tracing off, the title does not work for rays that find nothing (build 1.0.2.1).
//!
//! Nothing is built for rays then (`cmac_gpu::rays_off`), but the title does not know: it sorts
//! its rays, picks a material for each, runs a dispatch for every material of the game, filters what came
//! back, and leaves its shadow maps out where a ray should have told. It has a way without all of that,
//! which it takes in its menus and while a world loads: it asks one function whether a scene has anything
//! to trace, and goes around where the answer is no. Here that answer is no for the whole run, at these:
//! - the light kept in the world's probes,
//! - the probes of the picture (the title's own program without structures answers them all),
//! - the lamps by tile,
//! - the traced shadows (its shadow maps come back).
//!
//! And the dispatches for each material are gone around, at the probes of the picture and at the
//! reflections: they run over lists that no ray fills. The reflections keep their yes for the rest, for a no
//! takes those of the screen away with them, and so do the title's waits between its passes.
//!
//! One pass over the world's probes (+0x3584193) keeps its yes as well: it goes on to the program that measures
//! the light, and without it the screen of the player's phone is black.
//!
//! The estimate of the light (`cmac_gpu` `light.rs`) stands behind passes that run either way.
//! `CMAC_RT_OFF_SKIP=0` leaves all of it. With ray tracing on nothing here is done.

/// `(scene) -> bool`: whether it has a structure to trace. Its beginning, `mov edx, ecx; mov rcx, [the scenes]`.
const ASKED: (usize, [u8; 9]) = (0x4FD_8550, [0x89, 0xCA, 0x48, 0x8B, 0x0D, 0x6F, 0xF8, 0x54, 0x03]);

/// Where it is asked for something that is of no use without rays.
#[rustfmt::skip]
const CALLS: [usize; 26] = [
    // The light kept in the world's probes.
    0x0AD_5717, 0x202_FA3F, 0x27F_D0C, 0x357_4686, 0x357_502F, 0x357_5D36, 0x357_995D, 0x357_9CCD, 0x357_A9A8,
    0x357_AF80, 0x357_B9B2, 0x358_0E33, 0x358_192E, 0x358_20E7, 0x358_2BD0, 0x358_320F,
    // The probes of the picture.
    0x356_7DD6, 0x356_8393, 0x356_B770, 0x356_B8D3, 0x356_C0C4, 0x356_F381,
    // The lamps by tile.
    0x16C_9518,
    // The traced shadows.
    0x06B_6EC3, 0x06B_6ED0, 0x537_5000,
];
/// `xor eax, eax; nop`: no, in the place of a call.
const NO: [u8; 5] = [0x31, 0xC0, 0x0F, 0x1F, 0x00];

/// The branches around the dispatches for each material: where, what is there, and what comes there.
const AROUND: [(usize, [u8; 6], [u8; 6]); 2] = [
    // At the probes of the picture, `jne [each material]`: never.
    (0x356_C296, [0x0F, 0x85, 0x65, 0x01, 0x00, 0x00], [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00]),
    // At the reflections, `je [past them]`: always. (`nop; jmp`, to the same place.)
    (0x359_4F13, [0x0F, 0x84, 0x5C, 0x02, 0x00, 0x00], [0x90, 0xE9, 0x5C, 0x02, 0x00, 0x00]),
];

/// `call` of the question, at `at`.
fn call_at(at: usize) -> [u8; 5] {
    let distance = (ASKED.0 as i32 - (at + 5) as i32).to_le_bytes();
    [0xE8, distance[0], distance[1], distance[2], distance[3]]
}

/// For the known build's image at `base`, before the title runs and once the settings are read.
pub(super) fn install(hash: &str, base: usize) {
    if !cmac_gpu::rays_off() {
        return;
    }
    if !cmac_core::switch::on_unless_off("CMAC_RT_OFF_SKIP") {
        tracing::info!("no rays: the title works for them all the same (CMAC_RT_OFF_SKIP=0)");
        return;
    }
    if !super::WATCHDOG_BUILD.eq_ignore_ascii_case(hash) {
        tracing::warn!("no rays: the title works for them all the same: this is another build of it");
        return;
    }
    // SAFETY: the known image is mapped for good and the title's threads have not started.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("no rays: the title goes its own way without them for the light of the world and the picture, the lamps and the shadows"),
        Err(why) => tracing::warn!("no rays: the title works for them all the same ({why})"),
    }
}
/// Every place, or none.
///
/// # Safety
/// `base` is where the known build of the title is mapped, and none of its code runs yet.
unsafe fn place(base: usize) -> Result<(), String> {
    let changes: Vec<(usize, Vec<u8>, Vec<u8>)> = CALLS
        .iter()
        .map(|&at| (at, call_at(at).to_vec(), NO.to_vec()))
        .chain(AROUND.iter().map(|(at, old, new)| (*at, old.to_vec(), new.to_vec())))
        .collect();
    let as_known = std::iter::once((ASKED.0, &ASKED.1[..])).chain(changes.iter().map(|(at, old, _)| (*at, &old[..])));
    for (at, bytes) in as_known {
        // SAFETY: inside the image, by the contract.
        if unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) } != bytes {
            return Err(format!("+{at:#x} is not the code this was written for"));
        }
    }
    for (at, old, new) in &changes {
        // SAFETY: whole instructions, compared above, in whose place whole ones come.
        unsafe { cmac_loader::patch(base + at, old, new) }.map_err(|e| format!("+{at:#x}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::site::{self, image::Image};
    use super::*;

    fn all() -> Image {
        let image = Image::new(&[]);
        image.write(ASKED.0, &ASKED.1);
        for at in CALLS {
            image.write(at, &call_at(at));
        }
        for (at, old, _) in AROUND {
            image.write(at, &old);
        }
        image
    }

    #[test]
    fn every_place_is_answered() {
        let image = all();
        // SAFETY: the code of the test's own image, which nothing runs.
        unsafe { place(image.base) }.unwrap();
        assert!(CALLS.iter().all(|&at| image.read(at, 5) == NO));
        assert!(AROUND.iter().all(|&(at, _, new)| image.read(at, 6) == new));
        assert_eq!(image.read(ASKED.0, 9), ASKED.1, "whoever else asks hears what is so");
    }

    #[test]
    fn or_none_of_them() {
        for at in [ASKED.0 + 8, CALLS[0], CALLS[25] + 4, AROUND[1].0 + 5] {
            let image = all();
            let was = image.read(at, 1)[0];
            image.write(at, &[was ^ 1]);
            // SAFETY: as above.
            assert!(unsafe { place(image.base) }.is_err_and(|why| why.contains("not the code")));
            image.write(at, &[was]);
            assert!(CALLS.iter().all(|&at| image.read(at, 5) == call_at(at)), "{at:#x}");
            assert!(AROUND.iter().all(|&(at, old, _)| image.read(at, 6) == old), "{at:#x}");
        }
    }

    #[test]
    fn the_places_do_not_touch_and_the_kept_answers_are_not_among_them() {
        let mut at: Vec<usize> = CALLS.into_iter().chain(AROUND.iter().map(|a| a.0)).collect();
        at.sort_unstable();
        assert!(at.windows(2).all(|w| w[1] - w[0] >= 6));
        // The pass that lights the phone, the reflections, whose no takes those of the screen away too, and the waits between the passes.
        for kept in [0x358_4193, 0x359_A329, 0x359_A3A8, 0x557_98EB, 0x358_EF4F, 0x359_3CB6, 0x359_3D9A, 0x6B_6CF8, 0x6B_6D56, 0xC4_CF8B, 0x15B_4E0F] {
            assert!(!at.contains(&kept), "{kept:#x}");
        }
    }

    /// `CMAC_OCCLUSION_VERIFY_EXE`: the player's own program, which is only read.
    #[test]
    #[ignore = "needs the player's own program"]
    fn the_titles_own_code_is_as_known() {
        let path = std::env::var_os("CMAC_OCCLUSION_VERIFY_EXE").expect("CMAC_OCCLUSION_VERIFY_EXE");
        let file = std::fs::read(path).unwrap();
        assert_eq!(site::in_file(&file, ASKED.0, 9), ASKED.1);
        for at in CALLS {
            assert_eq!(site::in_file(&file, at, 5), call_at(at), "{at:#x}");
        }
        for (at, old, _) in AROUND {
            assert_eq!(site::in_file(&file, at, 6), old, "{at:#x}");
        }
    }
}
