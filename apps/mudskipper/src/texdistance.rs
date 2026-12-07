//! Texture detail by distance on cards of 12 GB or less
//! (`MUD_TEXTURE_DISTANCE=1`, off by default): the title's band choice of
//! streamed textures replaced by `mudskipper_hle::texdistance::band`.
//! Ported from larp (`apps/larp` `hooks.rs` `stream_band`). The table:
//! `mudskipper_game::hooks::Hooks::stream_band`.

/// In place of `tex_stream_band_from_thresholds(d2, thresholds, n, scale)`:
/// the title's band, less the levels taken off on a card of 12 GB or less
/// (`mudskipper_hle::texdistance::levels`; 0 on any other card, which then
/// gets the title's band exactly).
extern "system" fn stream_band(d2: f32, thresholds: *const f32, n: u32, scale: f32) -> u32 {
    let thresholds: &[f32] = if n == 0 || thresholds.is_null() {
        // With none the title reads nothing (the pointer need not be one).
        &[]
    } else {
        // SAFETY: the title's `n` thresholds, as the function it replaces
        // reads them.
        unsafe { std::slice::from_raw_parts(thresholds, n as usize) }
    };
    mudskipper_hle::texdistance::band(d2, thresholds, scale, mudskipper_hle::texdistance::levels())
}

/// Replaces the title's band choice of streamed textures in the image at
/// `base` (`size` bytes) of the build `hash`, with a line; only on a PC
/// whose card of the most memory is of 12 GB or less.
///
/// # Safety
/// The image is mapped at `base`, `size` long, and none of its code has run.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) {
    if !mudskipper_hle::texdistance::pc_card_fits() {
        println!("texture detail by distance: not placed, the card has more than 12 GB (MUD_TEXTURE_DISTANCE)");
        return;
    }
    let Some(f) = mudskipper_game::hooks::hooks(hash).and_then(|h| h.stream_band.as_ref()) else {
        println!("texture detail by distance: not placed, no hook for this build of the title (MUD_TEXTURE_DISTANCE)");
        return;
    };
    // SAFETY: the image is mapped at `base`, by the contract.
    if let Err(why) = unsafe { crate::hooks::all_match(base, size, &[("tex_stream_band_from_thresholds", f)]) } {
        println!("texture detail by distance: not placed, {why} (MUD_TEXTURE_DISTANCE)");
        return;
    }
    // SAFETY: the table is for this exact image (its hash and the entry
    // compared above), mapped at `base`, and no title code runs yet; the
    // replacement has the function's signature and does all it did.
    match unsafe { mudskipper_loader::replace(base + f.rva, f.entry, stream_band as *const () as usize) } {
        Ok(()) => {
            println!(
                "texture detail by distance: placed, streamed textures a level coarser once the run's card is known \
                 to be of 12 GB or less (MUD_TEXTURE_DISTANCE)"
            );
            tracing::info!("texture detail by distance (MUD_TEXTURE_DISTANCE): tex_stream_band_from_thresholds replaced");
        }
        Err(e) => println!(
            "texture detail by distance: not placed, tex_stream_band_from_thresholds at title+{:#x}: {e} (MUD_TEXTURE_DISTANCE)",
            f.rva
        ),
    }
}
