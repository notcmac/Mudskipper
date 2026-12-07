//! The Language row of the Game Settings tab's Display section: Auto
//! (Windows' display language) or one of the catalogs, by its own name
//! (`MUD_LANGUAGE`, [`crate::live::LANGUAGE`]). A change shows from the next
//! frame on and is kept in `overlay.txt` for the launcher and the next
//! start.

use mudskipper_core::i18n;

use super::{InspectorInfo, MenuState, ui_stepper, setting_row, t, tf, DIM, ROSE, TEXT};

/// The row's key among the menu's rows.
const KEY: &str = "menu.language";

/// What the row shows for `choice` (`None`: auto).
fn choice_name(choice: Option<usize>) -> String {
    match choice.and_then(|n| i18n::languages().nth(n)) {
        Some((_, name)) => name.to_owned(),
        None => tf("language.auto", &[&i18n::language_name(i18n::system_language()).unwrap_or("English")]),
    }
}

pub(super) fn language_row(ui: &mut egui::Ui, state: &mut MenuState, inspector: &mut InspectorInfo) {
    let choice = crate::live::LANGUAGE.get();
    // Auto first, then every catalog in its order.
    let count = 1 + i18n::count();
    let at = choice.map_or(0, |n| n + 1);
    let shown = choice_name(choice);
    let mut picked = None;
    let highlighted = setting_row(ui, state, KEY, t("language.row.label"), choice.is_some(), |ui, on_light| {
        let index = format!("{} / {}", at + 1, count);
        let delta = ui_stepper(ui, &shown, Some(&index), on_light, false, true);
        if delta != 0 {
            picked = Some((at as i32 + delta).rem_euclid(count as i32) as usize);
        }
    });
    if let Some(next) = picked {
        crate::live::LANGUAGE.set(next.checked_sub(1));
    }
    if highlighted {
        *inspector = InspectorInfo {
            title: t("language.row.label").to_owned(),
            body: t("language.row.about").to_owned(),
            meta: vec![
                (t("menu.meta.variable").to_owned(), i18n::LANGUAGE.to_owned(), DIM),
                (t("menu.meta.current").to_owned(), shown, if choice.is_some() { ROSE } else { TEXT }),
            ],
            reset_entry: None,
        };
    }
}

#[cfg(test)]
mod tests {
    use mudskipper_core::i18n;

    use crate::overlay::lang::{Script, entry_key};

    /// The rows' English in the catalog is the rows' text in `live.rs`, so
    /// the English menu reads as it did.
    #[test]
    fn the_rows_english_is_their_text() {
        for e in crate::live::entries() {
            assert_eq!(i18n::english(&entry_key(e.name(), "label")), Some(e.label), "{}", e.name());
            assert_eq!(i18n::english(&entry_key(e.name(), "about")), Some(e.description), "{}", e.name());
        }
    }

    /// Every catalog key the overlay's code names is in the catalog (a
    /// mistyped key would show as the key). The rows' own keys
    /// (`cheat.heal`, `menu.advanced`) only pick a row.
    #[test]
    fn every_key_the_menu_names_is_in_the_catalog() {
        const ROW_KEYS: [&str; 12] = [
            "cheat.cash",
            "cheat.clear_wanted",
            "cheat.god",
            "cheat.heal",
            "cheat.repair",
            "cheat.spawn",
            "cheat.time",
            "cheat.wanted_down",
            "cheat.wanted_up",
            "cheat.weather",
            "menu.advanced",
            "menu.language",
        ];
        let sources = [include_str!("../ui.rs"), include_str!("../lang.rs"), include_str!("lang_row.rs")];
        let mut seen = 0;
        for source in sources {
            for literal in source.split('"').skip(1).step_by(2) {
                let prefixed = ["menu.", "card.", "cheat.", "language."].iter().any(|p| literal.starts_with(p));
                let plain = literal.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.');
                if !prefixed || !plain || literal.ends_with('.') || ROW_KEYS.contains(&literal) {
                    continue;
                }
                seen += 1;
                assert!(i18n::english(literal).is_some(), "{literal} is not in locales/en.json");
            }
        }
        assert!(seen > 200, "{seen}");
    }

    /// Every catalog's text has its glyphs in the menu's fonts: Segoe UI
    /// and Bahnschrift (egui's own font after them), and for the Chinese
    /// catalogs Microsoft YaHei or JhengHei. Where Windows lacks a font the
    /// test says so and passes (egui's font draws boxes then).
    #[test]
    fn every_catalog_draws_with_the_menu_fonts() {
        let fonts_dir = std::env::var_os("WINDIR").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), Into::into).join("Fonts");
        for (tag, _) in i18n::languages() {
            let script = match tag {
                "zh-CN" => Some(Script::Simplified),
                "zh-TW" => Some(Script::Traditional),
                _ => None,
            };
            let needed = match script {
                Some(Script::Simplified) => "msyh.ttc",
                Some(Script::Traditional) => "msjh.ttc",
                None => "segoeui.ttf",
            };
            if !fonts_dir.join(needed).exists() || !fonts_dir.join("bahnschrift.ttf").exists() {
                eprintln!("{tag}: {needed} or bahnschrift.ttf is not in {}; not checked", fonts_dir.display());
                continue;
            }
            let ctx = egui::Context::default();
            ctx.set_fonts(super::super::fonts_for(script));
            let _ = ctx.run(egui::RawInput::default(), |_| {});
            let families = [egui::FontId::proportional(13.0), super::super::heading_font(13.0)];
            let messages = i18n::messages(tag).expect("catalog");
            let missing: Vec<String> = ctx.fonts_mut(|f| {
                let mut missing = Vec::new();
                // (The launcher's text is drawn by Windows' GDI, which links
                // fonts by itself.)
                for (key, text) in messages.iter().filter(|(key, _)| !key.starts_with("launcher.")) {
                    for font in &families {
                        for c in text.chars().filter(|c| !c.is_whitespace()) {
                            if !f.has_glyph(font, c) {
                                missing.push(format!("{key}: {c:?} ({:?})", font.family));
                            }
                        }
                    }
                }
                missing
            });
            assert!(missing.is_empty(), "{tag}: {} characters without a glyph, first {:?}", missing.len(), &missing[..missing.len().min(8)]);
        }
    }
}
