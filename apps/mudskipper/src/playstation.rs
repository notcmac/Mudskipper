//! PlayStation button pictures and DualSense adaptive triggers, placed
//! before the title runs, on every graphics card.
//!
//! Ported from larp (GPL-3.0), https://github.com/gamingwithhomie/larp at
//! commit deb2a0d, `apps/larp/src/run.rs` (the prompt style and the two hook
//! calls). The redraw is `mudskipper_game::prompts`, the pads and triggers
//! `mudskipper_hle::modules::gameinput` (`playstation.rs`), both from larp.
//!
//! With no PlayStation pad connected at the start and no `MUD_PROMPTS`,
//! neither hook is placed: the game plays as before.

use mudskipper_game::prompts::{self, Style};

/// The button pictures `MUD_PROMPTS` asks for:
/// - `xbox`: the title's own;
/// - `playstation` (`ps`, `dualsense`): a PlayStation pad's symbols;
/// - `keys` (`keycaps`, `keyboard`, `kb`): the keys of the keyboard's
///   stand-in pad (its buttons, not `MUD_KBM_GAME`'s keys);
/// - unset or `auto`: PlayStation symbols where a PlayStation pad is
///   connected now and is the pad read (no Xbox pad connected, or
///   `MUD_DUALSENSE=1`), else the title's own Xbox ones.
fn style() -> Option<Style> {
    let asked = std::env::var("MUD_PROMPTS").ok().map(|s| s.trim().to_ascii_lowercase());
    style_for(asked.as_deref(), mudskipper_hle::modules::gameinput::playstation_pad_plays)
}

fn style_for(asked: Option<&str>, playstation_pad: impl FnOnce() -> bool) -> Option<Style> {
    match asked {
        Some("xbox") => None,
        Some("playstation" | "ps" | "dualsense") => Some(Style::PlayStation),
        Some("keys" | "keycaps" | "keyboard" | "kb") => Some(Style::KeyCaps),
        _ => playstation_pad().then_some(Style::PlayStation),
    }
}

/// Places the button-picture hook (where a style is asked for or a
/// PlayStation pad is connected, and the build is the one its offsets are
/// for) and the adaptive-trigger hook (where they are on).
///
/// # Safety
/// `image` is the mapped title image with its imports bound, and no title
/// thread runs yet.
pub unsafe fn install(image: &mudskipper_loader::LoadedImage, hash: &str) {
    if let Some(style) = style() {
        let label = match style {
            Style::PlayStation => "PlayStation symbols",
            Style::KeyCaps => "keyboard key caps",
        };
        match prompts::offsets_for(hash) {
            None => println!("prompts        {label}: not placed, another build of the game"),
            Some(offsets) => {
                let info = image.info();
                let sections = info
                    .sections
                    .iter()
                    .map(|s| prompts::image::Section {
                        rva: s.rva,
                        virtual_size: s.virtual_size,
                        characteristics: s.characteristics,
                    })
                    .collect();
                let title = prompts::image::LoadedImage::new(image.base(), info.size_of_image, sections);
                // SAFETY: the image and the build are the offsets', and no
                // title thread runs, per the caller.
                match unsafe { prompts::hook::install(&title, offsets, style) } {
                    Ok(()) => println!("prompts        {label}: hook placed"),
                    Err(refused) => println!("prompts        {label}: not placed, {refused}"),
                }
            }
        }
    }
    mudskipper_hle::modules::gameinput::install_dualsense_triggers();
}

#[cfg(test)]
mod tests {
    use super::{Style, style_for};

    #[test]
    fn asked_styles_win_over_the_pad() {
        assert_eq!(style_for(Some("xbox"), || true), None);
        assert_eq!(style_for(Some("ps"), || false), Some(Style::PlayStation));
        assert_eq!(style_for(Some("keys"), || true), Some(Style::KeyCaps));
    }

    #[test]
    fn auto_follows_a_playstation_pad() {
        assert_eq!(style_for(None, || true), Some(Style::PlayStation));
        assert_eq!(style_for(Some("auto"), || false), None);
        assert_eq!(style_for(None, || false), None);
    }
}
