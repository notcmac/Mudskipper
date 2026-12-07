//! The overlay's text in the display language (`mudskipper_core::i18n`,
//! `MUD_LANGUAGE`): the menu rows' names and help looked up once per
//! language and kept, the cheats' and the game's quality levels' names,
//! and the fonts that draw the Chinese catalogs.
//!
//! The English catalog holds the text the code had (a test keeps the rows'
//! English equal to `crate::live::entries`), so English shows as before.
//! Log lines and recordings keep using the English in the code.

use std::sync::OnceLock;

use egui::FontFamily;
use mudskipper_core::i18n;

use super::feed::Cheat;
use crate::live::Entry;

/// The text of `key` in the display language.
pub(crate) fn t(key: &'static str) -> &'static str {
    i18n::text(key)
}

/// The text of `key` with `{0}`, `{1}` ... put in from `args`.
pub(crate) fn tf(key: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    i18n::format(key, args)
}

/// The catalog key of a menu row's `part` (`label`, `about`): `row.` and the
/// row's variable in lower case, `_` for anything not a letter or digit
/// (`MUD_AMBIENT_SHADE on` is `row.mud_ambient_shade_on.label`).
pub(crate) fn entry_key(name: &str, part: &str) -> String {
    let mut key = String::with_capacity(name.len() + 16);
    key.push_str("row.");
    let mut gap = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !key.ends_with('.') {
                key.push('_');
            }
            gap = false;
            key.push(c.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    key.push('.');
    key.push_str(part);
    key
}

/// The rows' names and help in each language, in the order of
/// [`crate::live::entries`], made once per language when first shown.
fn entry_texts() -> &'static [(&'static str, &'static str)] {
    const MOST: usize = 16;
    static TEXTS: [OnceLock<Vec<(&'static str, &'static str)>>; MOST] = [const { OnceLock::new() }; MOST];
    let Some(slot) = TEXTS.get(i18n::index()) else { return &[] };
    slot.get_or_init(|| {
        crate::live::entries()
            .iter()
            .map(|e| {
                let label = i18n::lookup(&entry_key(e.name(), "label")).unwrap_or(e.label);
                let about = i18n::lookup(&entry_key(e.name(), "about")).unwrap_or(e.description);
                (label, about)
            })
            .collect()
    })
}

fn entry_text(e: &Entry) -> Option<(&'static str, &'static str)> {
    let at = crate::live::entries().iter().position(|x| std::ptr::eq(x, e))?;
    entry_texts().get(at).copied()
}

/// What the menu calls row `e` in the display language.
pub(crate) fn entry_label(e: &Entry) -> &'static str {
    entry_text(e).map_or(e.label, |(label, _)| label)
}

/// Row `e`'s help in the display language.
pub(crate) fn entry_about(e: &Entry) -> &'static str {
    entry_text(e).map_or(e.description, |(_, about)| about)
}

/// The catalog keys of a cheat's name and help.
fn cheat_keys(cheat: Cheat) -> (&'static str, &'static str) {
    match cheat {
        Cheat::Heal => ("cheat.heal.label", "cheat.heal.about"),
        Cheat::ClearWanted => ("cheat.clear_wanted.label", "cheat.clear_wanted.about"),
        Cheat::WantedUp => ("cheat.wanted_up.label", "cheat.wanted_up.about"),
        Cheat::WantedDown => ("cheat.wanted_down.label", "cheat.wanted_down.about"),
        Cheat::RepairVehicle => ("cheat.repair_vehicle.label", "cheat.repair_vehicle.about"),
        Cheat::NextWeather => ("cheat.next_weather.label", "cheat.next_weather.about"),
        Cheat::SetHour(_) => ("cheat.set_hour.label", "cheat.set_hour.about"),
        Cheat::SpawnVehicle(_) => ("cheat.spawn_vehicle.label", "cheat.spawn_vehicle.about"),
        Cheat::AddCash => ("cheat.add_cash.label", "cheat.add_cash.about"),
        Cheat::GodMode(_) => ("cheat.god_mode.label", "cheat.god_mode.about"),
    }
}

/// What the menu calls `cheat` (the log keeps [`Cheat::label`]).
pub(crate) fn cheat_label(cheat: Cheat) -> &'static str {
    t(cheat_keys(cheat).0)
}

/// What `cheat` does, for the inspector.
pub(crate) fn cheat_about(cheat: Cheat) -> &'static str {
    t(cheat_keys(cheat).1)
}

/// The catalog keys of the name and (where there is one) the help of one
/// of the game's quality levels, by its name in the game's settings.
pub(crate) fn knob_keys(name: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match name {
        "ambientLightingQuality" => ("menu.knob.ambient_lighting_quality.label", Some("menu.knob.ambient_lighting_quality.about")),
        "directionalShadowQuality" => ("menu.knob.directional_shadow_quality.label", Some("menu.knob.directional_shadow_quality.about")),
        "globalIlluminationQuality" => ("menu.knob.global_illumination_quality.label", Some("menu.knob.global_illumination_quality.about")),
        "hairQuality" => ("menu.knob.hair_quality.label", None),
        "lightingQuality" => ("menu.knob.lighting_quality.label", None),
        "localShadowQuality" => ("menu.knob.local_shadow_quality.label", Some("menu.knob.local_shadow_quality.about")),
        "mirrorQuality" => ("menu.knob.mirror_quality.label", None),
        "particleQuality" => ("menu.knob.particle_quality.label", None),
        "reflectionQuality" => ("menu.knob.reflection_quality.label", Some("menu.knob.reflection_quality.about")),
        "tessellation" => ("menu.knob.tessellation.label", None),
        "textureQuality" => ("menu.knob.texture_quality.label", Some("menu.knob.texture_quality.about")),
        "volumetricsQuality" => ("menu.knob.volumetrics_quality.label", Some("menu.knob.volumetrics_quality.about")),
        "waterQuality" => ("menu.knob.water_quality.label", Some("menu.knob.water_quality.about")),
        "decalQuality" => ("menu.knob.decal_quality.label", None),
        "particleLightingQuality" => ("menu.knob.particle_lighting_quality.label", None),
        "scatteringVolumeQuality" => ("menu.knob.scattering_volume_quality.label", None),
        "terrainQuality" => ("menu.knob.terrain_quality.label", None),
        "terrainShadowQuality" => ("menu.knob.terrain_shadow_quality.label", None),
        "treeQuality" => ("menu.knob.tree_quality.label", Some("menu.knob.tree_quality.about")),
        "imposterQuality" => ("menu.knob.imposter_quality.label", Some("menu.knob.imposter_quality.about")),
        "volumetricsLightingQuality" => ("menu.knob.volumetrics_lighting_quality.label", None),
        "waterLightingQuality" => ("menu.knob.water_lighting_quality.label", None),
        "waterReflectionQuality" => ("menu.knob.water_reflection_quality.label", None),
        "waterRefractionQuality" => ("menu.knob.water_refraction_quality.label", None),
        "waterSimulationQuality" => ("menu.knob.water_simulation_quality.label", None),
        "waterTessellationQuality" => ("menu.knob.water_tessellation_quality.label", None),
        _ => return None,
    })
}

/// Which Chinese font the overlay's fonts fall back to first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Script {
    Simplified,
    Traditional,
}

/// The Chinese font the display language needs; `None` where Segoe UI and
/// Bahnschrift draw it (every catalog but the Chinese ones: the fonts stay
/// as they were).
pub(crate) fn script_needed() -> Option<Script> {
    match i18n::language() {
        "zh-CN" => Some(Script::Simplified),
        "zh-TW" => Some(Script::Traditional),
        _ => None,
    }
}

const YAHEI_FILE: &str = "msyh.ttc";
const JHENGHEI_FILE: &str = "msjh.ttc";
static YAHEI: OnceLock<Option<&'static [u8]>> = OnceLock::new();
static JHENGHEI: OnceLock<Option<&'static [u8]>> = OnceLock::new();

/// A font collection from the Windows fonts folder, read on first use and
/// kept for the process's life (egui draws from it there, without a copy);
/// with `read` false, only one already read.
fn windows_font(file: &'static str, read: bool) -> Option<&'static [u8]> {
    let cell = if file == YAHEI_FILE { &YAHEI } else { &JHENGHEI };
    if !read {
        return cell.get().copied().flatten();
    }
    *cell.get_or_init(|| {
        let dir = std::env::var_os("WINDIR").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), Into::into).join("Fonts");
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => Some(&*Box::leak(bytes.into_boxed_slice())),
            Err(e) => {
                tracing::info!(file, error = %e, "overlay: a Chinese font is missing; Chinese text shows as boxes");
                None
            }
        }
    })
}

/// Adds the Chinese fonts `script` needs at the end of `families` (after
/// Segoe UI and Bahnschrift, so only what those lack is drawn with them):
/// Microsoft YaHei for Simplified, Microsoft JhengHei for Traditional, and
/// the other one after it where it was read already (no second 20 MB read).
pub(crate) fn add_chinese(fonts: &mut egui::FontDefinitions, script: Script, families: &[FontFamily]) {
    let order = match script {
        Script::Simplified => [(YAHEI_FILE, "Microsoft YaHei"), (JHENGHEI_FILE, "Microsoft JhengHei")],
        Script::Traditional => [(JHENGHEI_FILE, "Microsoft JhengHei"), (YAHEI_FILE, "Microsoft YaHei")],
    };
    for (n, (file, name)) in order.into_iter().enumerate() {
        let Some(bytes) = windows_font(file, n == 0) else { continue };
        // The collection's first face: the regular weight.
        fonts.font_data.insert(name.to_owned(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
        for family in families {
            fonts.families.entry(family.clone()).or_default().push(name.to_owned());
        }
    }
}
