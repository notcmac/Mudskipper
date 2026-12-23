//! The ray tracing structure pool of `bvh_quality` `ultra+` (value 4).
//!
//! The title gives level 3 a pool of 1,024 structures and 700 MiB and every other level
//! 384 and 500 MiB, by a compare for "is 3"; the value past `ultra` therefore ran with the
//! small pool. One byte turns it into "3 or more". Levels 0 to 3 go where they went, so
//! nothing changes unless `ultra+` is chosen, and there is no switch, as in the source.
//!
//! Credits. Ported from LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later),
//! `apps/larp/src/hooks.rs` `ultra_plus_structures`, with its tests. The pool sizes are its
//! reading of the title's code; not measured here. Ported 2026-12-22.

/// `cmp ecx, 3; je` (+0x325e744, build 1.0.2.1), and the same with `jge`.
const POOL_AT: usize = 0x0325_e744;
const POOL_OLD: [u8; 5] = [0x83, 0xf9, 0x03, 0x74, 0x3e];
const POOL_NEW: [u8; 5] = [0x83, 0xf9, 0x03, 0x7d, 0x3e];

/// # Safety
/// `base` is the mapped title image with at least `POOL_AT + 5` bytes, and no title thread runs yet.
unsafe fn place(base: usize) -> Result<(), cmac_loader::DetourError> {
    // SAFETY: the caller's; `patch` changes nothing where the bytes differ.
    unsafe { cmac_loader::patch(base + POOL_AT, &POOL_OLD, &POOL_NEW) }
}

/// Before the title runs, build 1.0.2.1 only.
pub fn install(blake3_hex: &str, base: usize) {
    if !blake3_hex.eq_ignore_ascii_case(crate::title_opt::TITLE_IMAGE_BLAKE3) {
        // (Said, as every other part says it; review, 2026-12-22.)
        tracing::info!("hook: ray tracing structure quality ultra+ keeps the small pool: not for this game build (1.0.2.1 only)");
        return;
    }
    // SAFETY: the known build's mapped image; `run` installs before the title runs.
    match unsafe { place(base) } {
        Ok(()) => tracing::info!("hook: ray tracing structure quality ultra+ gets ultra's pool (1,024 entries, 700 MiB)"),
        Err(e) => tracing::warn!("hook: ray tracing structure quality ultra+ keeps the small pool (384 entries, 500 MiB): {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_edit_sends_level_3_and_above_where_level_3_went() {
        let differing: Vec<usize> = (0..POOL_OLD.len()).filter(|&i| POOL_OLD[i] != POOL_NEW[i]).collect();
        assert_eq!(differing, vec![3]);
        assert_eq!(POOL_NEW[3], 0x7d);
        assert_eq!(POOL_AT, 0x0325_e740 + 4);
        assert_eq!(POOL_AT + POOL_NEW.len() + usize::from(POOL_NEW[4]), 0x0325_e787);
    }

    #[test]
    fn a_title_whose_code_differs_is_left_untouched() {
        let mut image = vec![0x90u8; POOL_AT + 16];
        let before = image.clone();
        // SAFETY: the test's own buffer, longer than the place.
        assert!(unsafe { place(image.as_mut_ptr() as usize) }.is_err());
        assert!(image == before);
    }
}