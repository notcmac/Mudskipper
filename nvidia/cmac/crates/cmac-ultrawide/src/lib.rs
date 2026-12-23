//! Ultrawide and any-resolution output for the title, build 1.0.2.1: the edits of its code that make it draw
//! at an output size and shape of the player's choosing, with its HUD and menus laid out for it.
//!
//! This is VI-Ultrawide v0.1.9 by outcome (github.com/outcome/VI-Ultrawide, commit 2368fc4), as vodka built it
//! in (skuza-oss/vodka, GPL-3.0-or-later, 0e0b3ca and e414efc, its `cmac-ultrawide` crate), ported 2026-12-10.
//! Thanks to outcome for the mod. See `CREDITS.txt`.
//!
//! What is different here, by this project's rules:
//!
//! - Nothing reads or writes a file: no options file, no look at the game's folder, and the executable on disk
//!   is never touched (the source could restore one an older version of it had patched).
//! - Nothing is loaded and no thread looks for the image: [`plan`] is given the mapped image by the runner
//!   (`apps/cmac`), compares every byte it would change, and hands back the list; the runner writes it before
//!   the title starts, after its own hooks, or writes nothing.
//! - The options are the runner's ([`Options`]): `CMAC_ULTRAWIDE` and the F1 menu's rows.
//! - Left out: the source's borderless window watcher (the layer has its own borderless mode and stretch), its
//!   upscaler switches (the layer's upscaler rows), and its lighting fix past 4096 render pixels, which rewrote
//!   the title's shaders as they were handed to the device.
//!
//! Off unless asked for: nothing of this crate runs without `CMAC_ULTRAWIDE=1`.

// The edits are outcome's code, kept in its layout and its one-line style so that a later VI-Ultrawide can be
// compared with it line by line; this tree's lints are not applied to it.
#[allow(clippy::all)]
mod patches;

pub use patches::{HUD_MEM, PAGES_MEM, Patch, Plan, Read, Refused, host_covers, plan, ui_size};

/// What is asked of the edits.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options {
    /// The output size the title is made to draw at, in pixels; `None`: nothing is changed.
    pub res: Option<(u32, u32)>,
    /// A multiplier of the camera's field of view (0.5 to 2); `None`: unchanged. The F1 menu has field of view
    /// rows of its own, so the runner asks for none.
    pub fov: Option<f64>,
    /// The size of the HUD and the menus on top of their 4K proportions (0.8 to 2; 0.8 is a fifth smaller);
    /// `None`: 1.
    pub hud_scale: Option<f64>,
    /// Loading screen art zoomed to fill a screen that is not 16:9 (the title's own way, top and bottom cut
    /// off) instead of shown whole with bars at the sides.
    pub loading_fill: bool,
    /// The title renders at the output's size, not at two thirds of it: its render pools are sized for that.
    pub native_render: bool,
    /// The runner sizes the render-target heap, the page pool and the back buffers' pool itself, at places it
    /// compares with the stock bytes: the edits leave those alone (vodka v0.9.0's `hosted`, 2026-12-22).
    pub hosted: bool,
}

/// The sizes [`Options::res`] takes: 640 to 7680 wide, 360 to 4320 high, as VI-Ultrawide's options do.
pub fn size_in_range((w, h): (u32, u32)) -> bool {
    (640..=7680).contains(&w) && (360..=4320).contains(&h)
}

/// A HUD scale as VI-Ultrawide takes it: a number from 0.8 to 2 (below 0.8 the menus' panels shrink but their
/// text does not); `None` for anything else.
pub fn hud_scale_from(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| (0.8..=2.0).contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_hud_scales_are_held_to_the_sources_ranges() {
        assert!(size_in_range((3440, 1440)) && size_in_range((640, 360)) && size_in_range((7680, 4320)));
        assert!(!size_in_range((639, 360)) && !size_in_range((7681, 1440)) && !size_in_range((3440, 4321)));
        assert_eq!(hud_scale_from(" 1.2 "), Some(1.2));
        assert_eq!(hud_scale_from("0.8"), Some(0.8));
        assert_eq!(hud_scale_from("2"), Some(2.0));
        assert_eq!(hud_scale_from("0.5"), None);
        assert_eq!(hud_scale_from("big"), None);
    }
}
