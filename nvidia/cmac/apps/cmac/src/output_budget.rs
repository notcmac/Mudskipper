//! Room for any output size in the title's back buffer pool (vodka v0.9.0's
//! output sizes and `backbuffer_budget`, skuza-oss/vodka, GPL-3.0-or-later;
//! 2026-12-22; `CMAC_OUTPUT_SIZES`, on unless `0`).
//!
//! The title keeps two buffers of the output and two of its interface plane
//! in one pool, sized for the console's own output, and stops at a break
//! when they do not fit or leave 2 MiB over. The sizes that ran before (the
//! title's own five and the three native wide ones) go the way they went:
//! `hooks::ui_pool_for_resolution` and `hooks::ultrawide_output`. New here:
//!
//! - any other size asked for turns the any-size edits on by itself
//!   ([`needs_edits`]), with the pool sized for it ([`sized`]);
//! - where those edits cannot go in, the listed size inside it runs
//!   ([`refused`]);
//! - where no size is asked for, the size of the title's own save is given
//!   its pool ([`titles_own`]).

use cmac_game::output_sizes;
use cmac_hle::settings::output_fit;

type Size = (u32, u32);

/// Whether this is on: `CMAC_OUTPUT_SIZES`, on unless `0` or `off`.
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("CMAC_OUTPUT_SIZES").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

/// `requested` where it is a size only the any-size edits can make.
pub fn needs_edits(requested: Option<Size>) -> Option<Size> {
    requested.filter(|&size| on() && output_sizes::needs_edits(size) && cmac_ultrawide::size_in_range(size))
}

/// The any-size edits went in for `size` and left the pools to us: the back
/// buffer pool for it and its interface plane of `ui`.
pub fn sized(hash: &str, base: usize, series_s: bool, size: Size, ui: Size) {
    crate::hooks::ui_pool_for_layout(hash, base, series_s, size, ui);
}

/// The any-size edits for `size` did not go in: the size it runs at instead.
pub fn refused(size: Size) -> Size {
    if !on() || !output_sizes::needs_edits(size) {
        return size;
    }
    let listed = output_sizes::listed_within(size.0, size.1);
    println!("resolution     {}x{} cannot be made on this game build: {}x{} instead", size.0, size.1, listed.0, listed.1);
    output_fit::hold(listed);
    listed
}

/// No size is asked for: the pool follows the title's own saved size, read
/// at its first settings apply, before it makes its back buffers. On the
/// console's own size nothing changes.
pub fn titles_own(hash: &str, base: usize, series_s: bool) {
    if !on() || hash != crate::hooks::RETAIL_BUILD {
        return;
    }
    let hash = hash.to_owned();
    output_fit::when_sized(move |size| crate::hooks::ui_pool_for_resolution(&hash, base, series_s, size));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::ui_pool_bytes_for_layout as pool;

    #[test]
    fn the_pool_holds_both_pairs_at_every_offered_size() {
        let row = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "resolution").expect("the resolution row");
        for c in row.choices {
            let size = cmac_game::settings::size_of(c.value);
            let ui = cmac_ultrawide::ui_size(&cmac_ultrawide::Options { res: Some(size), ..Default::default() }).unwrap_or(size);
            let pair = |(w, h): Size| u64::from(w.div_ceil(128)) * u64::from(h.div_ceil(128)) * 2 * 65_536;
            let (need, room) = (pair(size) + pair(ui), u64::from(pool(ui, size)));
            assert!(room >= need && room - need < 2 << 20 && room.is_multiple_of(2 << 20), "{}: {need:#x} in {room:#x}", c.text);
        }
        // The sizes of vodka's test, and the owner's as it was.
        assert_eq!(pool((3840, 2160), (2560, 1440)), 0x05E0_0000);
        assert_eq!(pool((3840, 2400), (2560, 1600)), 0x0680_0000);
        assert_eq!(pool((3840, 2400), (1920, 1200)), 0x05A0_0000);
    }

    #[test]
    fn only_sizes_without_a_way_of_their_own_take_the_edits() {
        for own in output_sizes::TITLE_SIZES.into_iter().chain(output_sizes::NATIVE_WIDE) {
            assert!(!output_sizes::needs_edits(own), "{own:?}");
        }
        assert!(output_sizes::needs_edits((2560, 1600)));
    }
}