//! The launcher's settings in CMAC Windows' words. Most have the same key and the same values in both engines' files ([`super::known`]); where they
//! differ, or where one engine takes a variable and the other a line of a file, it is said here. What this engine has nothing for is named in the
//! run's log.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::known::{Known, MENU, SETTINGS};
use crate::launcher::choices::{Choices, GRAPHICS, skip_intro};
use crate::launcher::cmac::{ForMenu, MenuFile, cap_of_rate, ini_value, set_ini, set_line, without_key};

/// A line for one of the engine's two files. (An empty value: no line, which is the row's first value.)
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) file: MenuFile,
    pub(super) key: &'static str,
    pub(super) value: String,
}

/// Everything the engine is told for a start.
#[derive(Default)]
pub(super) struct Said {
    pub(super) rows: Vec<Row>,
    pub(super) env: BTreeMap<String, String>,
    /// Choices it has nothing for.
    pub(super) not_here: Vec<String>,
}

/// Rows the engine reads from the menu's file as it begins, also where its other file has a setting of that name.
const MENU_FIRST: [&str; 20] = [
    "hdr_paper_white",
    "hdr_max_nits",
    "perf_overlay",
    "cutscene_bars",
    "aniso",
    "tearing",
    "achievements",
    "pause_entries",
    "record_guard",
    "recording_threads",
    "stream_budget",
    "prompts",
    "pc_controls",
    "dualsense",
    "ds_triggers",
    "ds_haptics",
    "map_key_speed",
    "mfg_unlocker",
    "force_mfg_rtx40",
    "fg_backend",
];

/// Where a key is, and what it takes.
fn place(key: &str) -> Option<(MenuFile, &'static Known)> {
    let of = |all: &'static [Known]| all.iter().find(|k| k.0 == key);
    let menu = || of(MENU).map(|k| (MenuFile::Menu, k));
    if MENU_FIRST.contains(&key) {
        return menu();
    }
    of(SETTINGS).map(|k| (MenuFile::Settings, k)).or_else(menu)
}

/// The value as the file writes it, if the key takes it.
fn taken((file, known): (MenuFile, &'static Known), value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return Some(if file == MenuFile::Menu { String::new() } else { "default".to_owned() });
    }
    if value.eq_ignore_ascii_case("default") {
        return Some(if file == MenuFile::Menu && !known.2.contains(&"default") { String::new() } else { "default".to_owned() });
    }
    // (A number with its unit there and without it here: "1.9" and "1.9°".)
    let plain = |v: &str| v.trim_end_matches(['%', '°']).to_owned();
    let same = |v: &&&str| v.eq_ignore_ascii_case(value);
    known.2.iter().find(same).or_else(|| known.2.iter().find(|v| plain(v) != **v && plain(v) == value)).map(|v| (*v).to_owned())
}

/// CMAC's row in this engine's words; `None`: it has the same.
fn other_words(key: &str, value: &str) -> Option<(&'static str, &'static str)> {
    let on = |v: &str| !matches!(v, "0" | "off");
    Some(match (key, value) {
        ("frame_rate", "uncapped") => ("frame_rate", "unlimited"),
        ("ray_tracing", v) => ("ray_tracing", if on(v) { "hardware" } else { "off" }),
        // (On is no line in CMAC's file.)
        ("rr_raw", v) => ("rr_raw", if on(v) { "on" } else { "off" }),
        ("ray_reconstruction", "default") => ("ray_reconstruction", "off"),
        ("upscaler", "xess") => ("upscaler", "dlss"),
        ("aniso16", v) => ("aniso", if on(v) { "16" } else { "0" }),
        // (Off unless chosen: the controller speaks up unasked otherwise.)
        ("ds_speaker", v) => ("ds_speaker", if v == "1" { "pad" } else { "0" }),
        ("texture_sharpness", "soft") => ("mip_bias", "auto-soft"),
        ("texture_sharpness", "off") => ("mip_bias", "off"),
        ("texture_sharpness", _) => ("mip_bias", "auto"),
        ("fg_backend", "ngx") => ("fg_backend", "cmacw"),
        // (Auto is Crisp there; what the last two leave to Ray Reconstruction is "raw reflections" here, a row of its own.)
        ("rt_quality", "auto") => ("rt_quality", "crisp"),
        ("rt_quality", "raw" | "rr") => ("rt_quality", "off"),
        _ => return None,
    })
}

/// The game's levels a graphics preset sets (`cmac-game` `settings.rs`, `GRAPHICS_PRESETS`), in this order.
const LEVELS: [&str; 10] = [
    "directional_shadow_quality",
    "local_shadow_quality",
    "mirror_quality",
    "tessellation",
    "texture_quality",
    "volumetrics_quality",
    "water_quality",
    "decal_quality",
    "water_lighting_quality",
    "water_simulation_quality",
];
/// Those High raises to high where the game has them lower.
const RAISED: [&str; 20] = [
    "ambient_lighting_quality",
    "global_illumination_quality",
    "lighting_quality",
    "particle_quality",
    "reflection_quality",
    "subsurface_scatter_quality",
    "fur_display_quality",
    "texture_streaming_quality",
    "pom_quality",
    "terrain_quality",
    "terrain_shadow_quality",
    "tree_quality",
    "imposter_quality",
    "volumetrics_lighting_quality",
    "timecycle_quality",
    "shadow_alpha_shadow_quality",
    "shadow_grass_shadows",
    "scattering_volume_quality",
    "water_reflection_quality",
    "water_refraction_quality",
];

/// What the preset of this name sets. (One with more than levels brings its rows itself.)
fn levels(preset: &str) -> Vec<(&'static str, &'static str)> {
    const D: &str = "default";
    let of: [&str; 10] = match preset {
        "low" => ["medium", "low", "low", "low", "low", "low", "low", "low", "low", "low"],
        "medium" => ["medium", "medium", "medium", "medium", D, "medium", "medium", "medium", "medium", "medium"],
        "high" => ["ultra", "ultra", "ultra", "ultra", "ultra", D, D, "ultra", "ultra", "ultra"],
        "console" => [D; 10],
        _ => return Vec::new(),
    };
    LEVELS.into_iter().zip(of).chain(RAISED.map(|key| (key, if preset == "high" { "high" } else { D }))).collect()
}

/// Folders with files of NVIDIA's, in the order they count.
const NVIDIA: [&str; 5] = ["CMAC_DLSS_PATH", "CMAC_RR_PATH", "CMAC_NR_PATH", "CMAC_LATEWARP_PATH", "CMAC_NR_COMPAT_PATH"];
/// Variables without a row that mean the same in both engines.
const SAME: [&str; 12] =
    ["FSR_PATH", "STREAMLINE_DIR", "OWNED", "GAME_LANGUAGE", "LANGUAGE", "VSYNC", "NO_TEARING", "DSTORAGE_CACHE_GB", "SKIP_INTRO", "NO_MODS", "MODS_DIR", "HOST_NAME"];

/// A variable of CMAC's as this engine's.
fn variable(name: &str, value: &str) -> Option<(String, String)> {
    let to = |name: &str, value: &str| Some((format!("CMACW_{name}"), value.to_owned()));
    let off = matches!(value.trim(), "0" | "off");
    match name.strip_prefix("CMAC_")? {
        "DRAW_SCALE" => to("DRAW_DISTANCE", value),
        "RT" => to("RAY_TRACING", if off { "off" } else { "hardware" }),
        "NO_LETTERBOX" => to("CUTSCENE_BARS", if off { "1" } else { "0" }),
        "LIGHT_AMBIENT_CHROMA_SCRUB" => to("AMBIENT_CHROMA_SCRUB", value),
        "MFG_UNLOCKER_DIR" => ["winmm.dll", "MFGUnlocker.dll"].iter().map(|f| Path::new(value).join(f)).find(|f| f.is_file()).and_then(|f| to("MFG_UNLOCKER_DLL", &f.to_string_lossy())),
        same => {
            let here = format!("CMACW_{same}");
            (SAME.contains(&same) || SETTINGS.iter().chain(MENU).any(|k| k.1 == here)).then(|| (here, value.to_owned()))
        }
    }
}

/// A variable of CMAC's this engine has a row for: a row can still be changed in F1, a variable cannot.
fn row_of(name: &str, value: &str) -> Option<(&'static str, String)> {
    let name = name.strip_prefix("CMAC_")?;
    if SAME.contains(&name) {
        return None;
    }
    let key = match name {
        "DRAW_SCALE" => "draw_distance".to_owned(),
        "RT" => "ray_tracing".to_owned(),
        "UNFOCUSED_FPS" => "background_fps".to_owned(),
        other => other.to_ascii_lowercase(),
    };
    let at = place(&key)?;
    let (_, known) = at;
    let value = other_words(&key, value.trim()).filter(|here| here.0 == key).map_or(value.trim(), |here| here.1);
    let has = |word: &str| known.2.contains(&word);
    let switch = match value {
        "0" | "off" => Some("off"),
        "1" | "on" => Some("on"),
        _ => None,
    };
    let level = value.parse::<f64>().ok();
    let said = match (switch, level) {
        (Some(word), _) if has("off") && (has("on") || word == "off") => word.to_owned(),
        (Some("on"), _) if has("hardware") => "hardware".to_owned(),
        // (The levels one after the other: 0, 1, 2.)
        (_, Some(n)) if key == "texture_detail" => (*known.2.get(n as usize)?).to_owned(),
        (_, Some(n)) if known.2.iter().any(|v| v.ends_with('%')) => format!("{}%", (n * 100.0).round()),
        _ => value.to_owned(),
    };
    Some((known.0, taken(at, &said)?))
}

/// The choices `c`, which CMAC gets as `theirs` (its variables) and `menu` (its rows), for this engine.
pub(super) fn said(c: &Choices, theirs: &BTreeMap<String, String>, menu: &[ForMenu]) -> Said {
    let mut said = Said::default();
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    for row in menu {
        if row.key == "graphics_preset" {
            rows.extend(levels(&row.value).into_iter().map(|(key, value)| (key, value.to_owned())));
            continue;
        }
        match other_words(row.key, &row.value) {
            Some((key, value)) => rows.push((key, value.to_owned())),
            None => rows.push((row.key, row.value.clone())),
        }
    }
    for (name, value) in theirs {
        rows.extend(row_of(name, value));
    }
    // Only DLSS makes frames here: never FSR's, and none of our own yet.
    if menu.iter().any(|m| m.key == "frame_generator" && m.value != "dlss") {
        rows.retain(|r| r.0 != "frame_generator");
        rows.push(("frame_generation", "off".to_owned()));
        said.not_here.push("frame generation on this card (DLSS's needs an RTX 40 or newer)".to_owned());
    }
    if menu.iter().any(|m| m.key == "upscaler" && m.value == "xess") {
        said.not_here.push("Intel XeSS (DLSS is used)".to_owned());
    }
    for (n, (key, value)) in rows.iter().enumerate() {
        // (Named twice: the last one counts.)
        if rows[n + 1..].iter().any(|later| later.0 == *key) {
            continue;
        }
        match place(key).and_then(|at| Some((at.0, taken(at, value)?))) {
            Some((file, value)) => said.rows.push(Row { file, key, value }),
            // (Any rate can be said by the variable.)
            None if *key == "frame_rate" && value.parse::<u32>().is_ok() => {
                said.env.insert("CMACW_FRAME_RATE".to_owned(), value.clone());
            }
            None if matches!(value.as_str(), "" | "0" | "off" | "default" | "standard") => {}
            None => said.not_here.push(format!("{key} = {value}")),
        }
    }
    let nvidia: Vec<PathBuf> = NVIDIA.iter().filter_map(|name| theirs.get(*name)).map(PathBuf::from).collect();
    if let Ok(all) = std::env::join_paths(&nvidia)
        && !nvidia.is_empty()
    {
        said.env.insert("CMACW_DLSS_PATH".to_owned(), all.to_string_lossy().into_owned());
    }
    for (name, value) in theirs.iter().filter(|(name, value)| !NVIDIA.contains(&name.as_str()) && row_of(name, value).is_none()) {
        if let Some((name, value)) = variable(name, value) {
            said.env.insert(name, value);
        }
    }
    // (Said for both: with nothing said the engine is the smaller one on a small card.)
    said.rows.push(Row { file: MenuFile::Menu, key: "console", value: if c.series_s { "series-s" } else { "series-x" }.to_owned() });
    if skip_intro(c) {
        said.env.insert("CMACW_SKIP_INTRO".to_owned(), "1".to_owned());
    }
    said.env.entry("CMACW_LANGUAGE".to_owned()).or_insert_with(|| mudskipper_core::i18n::language().to_owned());
    // Its own variables, typed in Extra, go before everything.
    for (name, value) in c.extra.split([';', '\n']).filter_map(|part| part.split_once('=')) {
        let name = name.trim().to_ascii_uppercase();
        if name.strip_prefix("CMACW_").is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
            said.env.insert(name, value.trim().to_owned());
        }
    }
    said
}

/// Rows that are the player's whatever preset is chosen: the screen, the sound, the controller, the menus.
fn is_the_players(row: &Row) -> bool {
    let kept = ["resolution", "display_mode", "frame_rate", "sync_interval", "perf_overlay", "language", "prompts", "tearing", "adapter", "cutscene_bars", "skip_intro"];
    kept.contains(&row.key) || ["ds_", "vibration", "hud_", "menu_", "panel_"].iter().any(|of| row.key.starts_with(of))
}

/// What each of the launcher's presets (its name in files, and the choices with it put in) sets here, for F1: `[name]`, then the rows.
/// Each names every row any of them sets, or one would leave its mark on the next; nothing after the sign is the row's own default.
pub(super) fn presets(all: impl IntoIterator<Item = (&'static str, Vec<Row>)>) -> String {
    let all: Vec<(&str, std::collections::BTreeMap<String, String>)> = all
        .into_iter()
        .map(|(name, rows)| (name, rows.into_iter().filter(|row| !is_the_players(row)).map(|row| (mark_key(row.file, row.key), row.value)).collect()))
        .collect();
    let keys: std::collections::BTreeSet<&String> = all.iter().flat_map(|(_, rows)| rows.keys()).collect();
    let mut text = String::new();
    for (name, rows) in &all {
        text += &format!("[{name}]\r\n");
        for key in &keys {
            text += &format!("{key} = {}\r\n", rows.get(*key).map_or("", String::as_str));
        }
    }
    text
}

/// What the launcher wrote last into the engine's files, `file:key = value` lines.
const MARK: &str = "launcher-wrote-settings.txt";

fn mark(own: &Path) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(own.join(MARK)).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect()
}

fn mark_key(file: MenuFile, key: &str) -> String {
    format!("{}:{key}", file.name())
}

/// `text` with the row in it.
fn with(text: &str, row: &Row) -> String {
    match row.file {
        MenuFile::Settings => set_ini(text, row.key, &row.value),
        MenuFile::Menu if row.value.is_empty() => without_key(text, row.key).unwrap_or_else(|| text.to_owned()),
        MenuFile::Menu => set_line(text, row.key, &row.value),
    }
}

/// CMAC's file (`text`) with what this engine takes of it: what a first start begins with.
fn first(file: MenuFile, text: &str) -> String {
    let mut out = String::new();
    for (key, value) in text.lines().filter(|l| !l.trim_start().starts_with([';', '#', '['])).filter_map(|l| l.split_once('=')) {
        let (key, value) = (key.trim(), value.split([';', '#']).next().unwrap_or("").trim());
        let (key, value) = other_words(key, value).unwrap_or((key, value));
        if let Some(at) = place(key).filter(|at| at.0 == file)
            && let Some(value) = taken(at, value).filter(|v| !v.is_empty())
        {
            out = with(&out, &Row { file, key: at.1.0, value });
        }
    }
    out
}

/// Puts `rows` into the engine's files in `title`: a value is written only where the launcher's choice differs from what it wrote last, so that a
/// change made in F1 stays. `theirs`: CMAC's folder of the title, whose files a first start begins with. What was done.
pub(super) fn write(rows: &[Row], title: &Path, theirs: &Path, own: &Path) -> std::io::Result<Vec<String>> {
    let mut last = mark(own);
    let (mut said, mut kept) = (Vec::new(), 0);
    let mut texts = BTreeMap::new();
    for file in [MenuFile::Settings, MenuFile::Menu] {
        let at = title.join(file.name());
        let text = match std::fs::read_to_string(&at) {
            Ok(text) => text,
            Err(_) => {
                said.push(format!("{} begins with what CMAC's has", file.name()));
                first(file, &std::fs::read_to_string(theirs.join(file.name())).unwrap_or_default())
            }
        };
        texts.insert(file.name(), text);
    }
    let gone: Vec<(String, String)> = last.iter().filter(|(k, _)| rows.iter().all(|r| mark_key(r.file, r.key) != **k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (name, wrote) in gone {
        last.remove(&name);
        // A choice taken back here: back at the engine's own, where its file still has what was written.
        let Some((file, key)) = name.split_once(':') else { continue };
        let Some(text) = texts.get_mut(file) else { continue };
        if ini_value(text, key).is_some_and(|now| now.eq_ignore_ascii_case(&wrote))
            && let Some(new) = without_key(text, key)
        {
            *text = new;
            said.push(format!("{key} back at the engine's own"));
        }
    }
    for row in rows {
        let name = mark_key(row.file, row.key);
        if last.get(&name) == Some(&row.value) {
            kept += 1;
            continue;
        }
        let text = texts.get_mut(row.file.name()).expect("both files are read");
        *text = with(text, row);
        said.push(format!("{} = {}", row.key, if row.value.is_empty() { "(its first)" } else { &row.value }));
        last.insert(name, row.value.clone());
    }
    for (name, text) in &texts {
        std::fs::write(title.join(name), text)?;
    }
    let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
    std::fs::write(own.join(MARK), text)?;
    if kept > 0 {
        said.push(format!("{kept} as F1 has them (the launcher's choice is unchanged)"));
    }
    Ok(said)
}

/// The engine's files, and what the launcher wrote last, for a measurement: `from` and `to` are the folder of the files and the one of the mark each.
/// `always`: rows whose value is the launcher's, whatever F1 has.
pub(super) fn copied(from: (&Path, &Path), to: (&Path, &Path), always: &[&str]) -> std::io::Result<()> {
    for file in [MenuFile::Settings, MenuFile::Menu] {
        let at = from.0.join(file.name());
        if at.is_file() {
            std::fs::copy(at, to.0.join(file.name()))?;
        }
    }
    let kept = mark(from.1).into_iter().filter(|(name, _)| name.split_once(':').is_none_or(|(_, key)| !always.contains(&key)));
    std::fs::write(to.1.join(MARK), kept.map(|(k, v)| format!("{k} = {v}\r\n")).collect::<String>())
}

/// What the launcher shows and F1 can change: carried back into CMAC's files after a game, where the launcher finds it (`cmac::follow_menu`).
const FOLLOWED: [&str; 14] = [
    "resolution",
    "upscaler",
    "upscaler_mode",
    "upscaler_sharpening",
    "neural_rendering",
    "neural_rendering_scale",
    "frame_generation",
    "frame_rate",
    "reflex",
    "ray_reconstruction",
    "rr_raw",
    "ray_tracing",
    "display_mode",
    "perf_overlay",
];

/// This engine's value of a followed key as a line of CMAC's; `None`: CMAC has no such value.
fn theirs_words(key: &'static str, value: &str) -> Option<(MenuFile, &'static str, String)> {
    let on = !value.eq_ignore_ascii_case("off");
    Some(match key {
        "frame_rate" if value.eq_ignore_ascii_case("unlimited") => (MenuFile::Settings, key, "uncapped".to_owned()),
        "frame_rate" => {
            cap_of_rate(value)?;
            (MenuFile::Settings, key, value.to_owned())
        }
        "ray_tracing" => (MenuFile::Menu, key, if on { "1" } else { "0" }.to_owned()),
        "rr_raw" => (MenuFile::Menu, key, if on { "" } else { "0" }.to_owned()),
        "display_mode" | "perf_overlay" => (MenuFile::Menu, key, value.to_owned()),
        _ => (MenuFile::Settings, key, value.to_owned()),
    })
}

/// After a game: what was changed in this engine's F1 and the launcher has too goes into CMAC's files.
pub(super) fn back(title: &Path, theirs: &Path, own: &Path, out: &mut std::fs::File) -> std::io::Result<()> {
    let last = mark(own);
    for key in FOLLOWED {
        let Some((file, _)) = place(key) else { continue };
        let Some(now) = std::fs::read_to_string(title.join(file.name())).ok().and_then(|text| ini_value(&text, key)) else { continue };
        if now.eq_ignore_ascii_case("default") || last.get(&mark_key(file, key)).is_none_or(|wrote| wrote.eq_ignore_ascii_case(&now)) {
            continue;
        }
        let Some((file, key, value)) = theirs_words(key, &now) else { continue };
        let at = theirs.join(file.name());
        // (Without CMAC's file there is nothing the launcher follows yet; the choice stays in this engine's.)
        let Ok(text) = std::fs::read_to_string(&at) else { continue };
        std::fs::write(&at, with(&text, &Row { file, key, value: value.clone() }))?;
        writeln!(out, "settings       {key} was changed in F1: {now}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::choices::Maker;
    use crate::launcher::cmac::{Cmac, cmac_env};

    fn of(c: &Choices) -> Said {
        let none = PathBuf::new();
        let (env, _, menu) = cmac_env(c, &Cmac { exe: none.clone(), shaders: none.clone() }, &none, &none);
        said(c, &env, &menu)
    }

    fn value<'a>(said: &'a Said, key: &str) -> Option<&'a str> {
        said.rows.iter().find(|r| r.key == key).map(|r| r.value.as_str())
    }

    fn rtx() -> Choices {
        Choices { maker: Maker::NvidiaRtx, ..Choices::default() }
    }

    #[test]
    fn the_lists_are_the_engines() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("engines").join("cmac-windows").join("native").join("crates");
        let settings = std::fs::read_to_string(source.join("cmacw-game").join("src").join("settings.rs")).unwrap();
        for (key, variable, values) in SETTINGS {
            assert!(settings.contains(&format!("\"{key}\"")), "{key}");
            assert!(variable.is_empty() || settings.contains(&format!("\"{variable}\"")), "{variable}");
            assert!(!values.is_empty(), "{key}");
        }
        let menu = std::fs::read_to_string(source.join("cmacw-pc").join("src").join("panels").join("f1").join("extra.rs")).unwrap();
        for (key, variable, values) in MENU {
            assert!(menu.contains(&format!("key: \"{key}\"")), "{key}");
            assert!(variable.is_empty() || menu.contains(&format!("\"{variable}\"")), "{variable}");
            assert!(!values.is_empty(), "{key}");
        }
        for key in MENU_FIRST {
            assert_eq!(place(key).map(|p| p.0), Some(MenuFile::Menu), "{key}");
        }
        for key in LEVELS.iter().chain(&RAISED) {
            assert_eq!(place(key).map(|p| p.0), Some(MenuFile::Settings), "{key}");
        }
        for key in FOLLOWED {
            assert!(place(key).is_some(), "{key}");
        }
    }

    #[test]
    fn every_choice_of_settings_reaches_the_engine_or_is_named() {
        let said = of(&rtx());
        assert_eq!(value(&said, "frame_rate"), Some("unlimited"));
        assert!(matches!(value(&said, "ray_tracing"), Some("hardware" | "off")));
        assert_eq!(value(&said, "display_mode"), Some(if rtx().borderless { "borderless" } else { "windowed" }));
        assert_eq!(value(&said, "ds_speaker"), Some("0"), "the controller is quiet until asked");
        assert_eq!(value(&said, "aniso"), Some("16"));
        assert_eq!(value(&said, "mip_bias"), Some("auto"));
        assert!(said.env.keys().all(|k| k.starts_with("CMACW_")), "{:?}", said.env);
        // (One of each key.)
        for (n, row) in said.rows.iter().enumerate() {
            assert!(said.rows[..n].iter().all(|r| r.key != row.key), "{} twice", row.key);
        }
    }

    #[test]
    fn a_graphics_preset_becomes_the_games_levels() {
        for (n, (name, ..)) in GRAPHICS.iter().enumerate().take(4) {
            let said = of(&Choices { graphics: n, ..rtx() });
            let shadows = match *name {
                "low" | "medium" => "medium",
                "high" => "ultra",
                _ => "default",
            };
            assert_eq!(value(&said, "directional_shadow_quality"), Some(shadows), "{name}");
            assert_eq!(value(&said, "reflection_quality"), Some(if *name == "high" { "high" } else { "default" }), "{name}");
        }
        // One of the larger presets brings its own rows.
        assert!(levels(GRAPHICS[4].0).is_empty());
        assert!(value(&of(&Choices { graphics: 4, ..rtx() }), "directional_shadow_quality").is_some());
    }

    #[test]
    fn the_presets_of_the_launcher_are_f1s() {
        let all: Vec<(&str, Vec<Row>)> = crate::launcher::window::profiles::presets_of(&rtx()).map(|(name, c)| (name, of(&c).rows)).collect();
        let value = |name: &str, key: &str| all.iter().find(|p| p.0 == name).and_then(|p| p.1.iter().find(|r| r.key == key)).map(|r| r.value.as_str());
        assert_eq!(all.iter().map(|p| p.0).collect::<Vec<_>>(), ["potato", "low", "medium", "high", "ultra"]);
        assert_eq!(value("potato", "console"), Some("series-s"));
        assert_eq!(value("medium", "console"), Some("series-x"));
        assert_eq!(value("potato", "ray_tracing"), Some("off"));
        assert_eq!(value("ultra", "ray_tracing"), Some("hardware"));
        assert_eq!(value("potato", "texture_detail"), Some("2 levels down"));
        assert_eq!((value("potato", "crowd_density"), value("potato", "draw_distance")), (Some("10%"), Some("20%")));
        assert_eq!((value("potato", "motion_blur"), value("potato", "heat_haze")), (Some("off"), Some("off")));
        assert_eq!((value("low", "upscaler_mode"), value("high", "upscaler_mode")), (Some("balanced"), Some("quality")));
        assert_eq!(value("high", "rt_quality"), Some("crisp"));
        let text = presets(all.clone());
        if std::env::var_os("MUD_SHOW_PRESETS").is_some() {
            println!("{text}");
        }
        assert!(text.starts_with("[potato]\r\n") && !text.contains(":resolution =") && !text.contains(":frame_rate ="));
        // Every preset names the same rows, or one would leave its mark on the next.
        let named: Vec<Vec<&str>> = text.split('[').skip(1).map(|part| part.lines().skip(1).filter_map(|line| line.split_once(" = ")).map(|(key, _)| key).collect()).collect();
        assert!(named.len() == 5 && !named[0].is_empty() && named.iter().all(|keys| *keys == named[0]), "{named:?}");
    }

    #[test]
    fn typed_switches_go_along() {
        let said = of(&Choices { extra: "CMAC_TRAFFIC_DENSITY=0.5; CMAC_DRAW_SCALE=0.8; CMACW_PACE=2; CMAC_JOB_FUTEX=0; CMAC_NO_LETTERBOX=1".into(), ..rtx() });
        // (What F1 has a row for stays to be changed there.)
        assert_eq!((value(&said, "traffic_density"), value(&said, "draw_distance")), (Some("50%"), Some("80%")));
        assert!(!said.env.contains_key("CMACW_TRAFFIC_DENSITY"));
        assert_eq!(value(&of(&Choices { extra: "CMAC_TRAFFIC_DENSITY=0.52".into(), ..rtx() }), "traffic_density"), None);
        assert_eq!(said.env.get("CMACW_PACE").map(String::as_str), Some("2"));
        assert_eq!(said.env.get("CMACW_CUTSCENE_BARS").map(String::as_str), Some("0"));
        assert!(!said.env.contains_key("CMACW_JOB_FUTEX"), "one of CMAC's own parts");
        let said = of(&Choices { extra: "CMAC_RT_QUALITY=auto; CMAC_UNFOCUSED_FPS=30; ini.fov_first_vehicle=100; ini.left_stick_curve=quadratic; ini.right_stick_sensitivity=120%".into(), ..rtx() });
        assert_eq!((value(&said, "rt_quality"), value(&said, "background_fps")), (Some("crisp"), Some("30")));
        assert_eq!((value(&said, "fov_first_vehicle"), value(&said, "left_stick_curve"), value(&said, "right_stick_sensitivity")), (Some("100"), Some("quadratic"), Some("120%")));
        assert_eq!(value(&of(&Choices { extra: "CMAC_RT_QUALITY=raw".into(), ..rtx() }), "rt_quality"), Some("off"));
    }

    #[test]
    fn what_f1_changed_stays_until_the_launcher_chooses_again() {
        let home = tempfile::tempdir().unwrap();
        let (own, title, theirs) = (home.path().join("own"), home.path().join("own").join("title"), home.path().join("theirs"));
        std::fs::create_dir_all(&title).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("settings.ini"), "[picture]\r\nfov_first_on_foot = 95\r\nframe_rate = uncapped\r\ngraphics_preset = high\r\n").unwrap();
        std::fs::write(theirs.join("menu_style.ini"), "ray_tracing = 1\nprompts = xbox\n").unwrap();
        let row = |key: &str, value: &str| {
            let at = place(key).unwrap();
            Row { file: at.0, key: at.1.0, value: value.to_owned() }
        };
        let read = |file: &str, key: &str| ini_value(&std::fs::read_to_string(title.join(file)).unwrap(), key);
        write(&[row("frame_rate", "60"), row("reflex", "on")], &title, &theirs, &own).unwrap();
        assert_eq!(read("settings.ini", "fov_first_on_foot").as_deref(), Some("95"), "a first start begins with CMAC's");
        assert_eq!(read("settings.ini", "graphics_preset"), None);
        assert_eq!(read("menu_style.ini", "prompts").as_deref(), Some("xbox"));
        assert_eq!(read("settings.ini", "frame_rate").as_deref(), Some("60"));
        // F1 changes it: it stays, and goes back to CMAC's file for the launcher to follow.
        let text = std::fs::read_to_string(title.join("settings.ini")).unwrap();
        std::fs::write(title.join("settings.ini"), set_ini(&text, "frame_rate", "unlimited")).unwrap();
        write(&[row("frame_rate", "60"), row("reflex", "on")], &title, &theirs, &own).unwrap();
        assert_eq!(read("settings.ini", "frame_rate").as_deref(), Some("unlimited"));
        let mut log = std::fs::File::create(home.path().join("log.txt")).unwrap();
        std::fs::write(theirs.join("settings.ini"), "[picture]\r\nframe_rate = 60\r\n").unwrap();
        back(&title, &theirs, &own, &mut log).unwrap();
        assert_eq!(ini_value(&std::fs::read_to_string(theirs.join("settings.ini")).unwrap(), "frame_rate").as_deref(), Some("uncapped"));
        // Another choice in the launcher is written; one taken back goes to the engine's own.
        write(&[row("frame_rate", "120")], &title, &theirs, &own).unwrap();
        assert_eq!(read("settings.ini", "frame_rate").as_deref(), Some("120"));
        assert_eq!(read("settings.ini", "reflex"), None);
    }
}
