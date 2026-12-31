// "Beer RR (Raw Reflections)" is by Beer, as credited.
//! Five graphics presets and its one-click Beer RR in the launcher.
//!
//! What a preset sets is the shared table's (`mudskipper_menu::lmb_presets`),
//! which cmac's F1 menu reads too; here it becomes the launcher's own choices.
//! The game's quality levels are no choices of the launcher: `cmac::cmac_env`
//! hands them over while a preset is chosen.
//!
//! Beside the source: a preset, or the one click, keeps what its rows held
//! before (in the launcher's file: `Choices::before_preset`,
//! `Choices::before_beer`), and leaving it puts that back on every row that
//! still holds what it set. A row changed by hand since stays as it was set.

use mudskipper_menu::lmb_presets::{ALL, FIRST, Preset};

use super::choices::{Choices, Maker, NEURAL_ROWS, PROFILE_SCALES, RT_MEDIUM, rt_level_on};
use super::cmac::{self, experimental};

/// Beer RR's row in the Extra settings, by cmac's switch.
pub(super) const BEER: &str = "CMAC_RR_RAW";
/// The ray tracing quality row's.
const RT_QUALITY: &str = "CMAC_RT_QUALITY";
/// Ray Reconstruction's.
const RR: &str = "ini.ray_reconstruction";

/// The rows a preset sets that F1 has too and the launcher follows one by one
/// (`cmac::follow_menu`).
const SHARED: [&str; 10] =
    ["fsr", "dlss", "xess_sr", "framegen", "framegen_times", "reflex", "sharpen", "neural", "neural_more", "ray_tracing"];
/// Those a profile of the launcher carries beside them.
const CARRIED: [&str; 4] = ["series_s", "draw", "CMAC_TEXTURE_DETAIL", "CMAC_DLSS_PRESET"];
/// Those no profile carries.
const REST: [&str; 9] = [
    RR,
    "ini.rain_fix",
    "ini.frame_warp",
    RT_QUALITY,
    BEER,
    "CMAC_WEATHER_FIX",
    "CMAC_SHARPENER",
    "CMAC_RT_GI_ULTRA",
    "start.stream_budget",
];
/// What the one click sets.
const CLICK: [&str; 7] = ["fsr", "dlss", "xess_sr", "ray_tracing", RR, RT_QUALITY, BEER];

/// The preset chosen: one of the five, or none.
pub(super) fn of(c: &Choices) -> Option<&'static Preset> {
    named(c.graphics)
}

/// The one of the five at `at` of the launcher's presets, if it is one.
pub(super) fn named(at: usize) -> Option<&'static Preset> {
    mudskipper_menu::lmb_presets::by_value(at)
}

/// How many graphics presets the launcher offers, these five with them (on
/// every card since 2026-12-23: one engine for both makers).
pub(super) fn offered(_: &Choices) -> usize {
    FIRST + ALL.len()
}

/// `key`'s value in the Extra settings, or an empty text (the last one named
/// counts, as at Play).
fn typed<'a>(c: &'a Choices, key: &str) -> &'a str {
    c.extra
        .split([';', '\n'])
        .rev()
        .filter_map(|part| part.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map_or("", |(_, v)| v.trim())
}

/// `key` set to `value` in the Extra settings (empty: taken out), everything
/// else there as it is.
fn set_typed(c: &mut Choices, key: &str, value: &str) {
    if typed(c, key) == value {
        return;
    }
    let mut parts: Vec<String> = c
        .extra
        .split([';', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
        .map(str::to_owned)
        .collect();
    if !value.is_empty() {
        parts.push(format!("{key}={value}"));
    }
    c.extra = parts.join("; ");
}

/// The Ray tracing level, 0 while it is off.
fn rays(c: &Choices) -> usize {
    if c.ray_tracing { rt_level_on(c.maker, c.rt_level) } else { 0 }
}

fn bit(b: bool) -> String {
    usize::from(b).to_string()
}

/// What `row` holds in `c`, as it is kept.
fn held(c: &Choices, row: &str) -> String {
    match row {
        "series_s" => bit(c.series_s),
        "fsr" => c.fsr.to_string(),
        "dlss" => bit(c.dlss),
        "xess_sr" => bit(c.xess_sr),
        "framegen" => bit(c.framegen),
        "framegen_times" => c.framegen_times.to_string(),
        "reflex" => c.reflex.to_string(),
        "sharpen" => c.sharpen.to_string(),
        "neural" => c.neural.to_string(),
        "neural_more" => c.neural_more.map(|n| n.to_string()).join(","),
        "draw" => c.draw.to_string(),
        // (Its level, 0 while it is off.)
        "ray_tracing" => rays(c).to_string(),
        // (Said even where the launcher has no choice: taken back as "not set"
        // F1's row would stay as it is.)
        RR => if ray_reconstruction_on(c) { "on" } else { "off" }.to_owned(),
        key => typed(c, key).to_owned(),
    }
}

/// `row` set to `value`, as [`held`] keeps it; a value it cannot be changes
/// nothing.
fn hold(c: &mut Choices, row: &str, value: &str) {
    let number = value.parse::<usize>().ok();
    match (row, number) {
        ("series_s", Some(n)) => c.series_s = n == 1,
        ("fsr", Some(n)) if n < PROFILE_SCALES.len() => c.fsr = n,
        ("dlss", Some(n)) => c.dlss = n == 1,
        ("xess_sr", Some(n)) => c.xess_sr = n == 1,
        ("framegen", Some(n)) => c.framegen = n == 1,
        ("framegen_times", Some(n @ 2..=6)) => c.framegen_times = n as u8,
        ("reflex", Some(n)) => c.reflex = n,
        ("sharpen", Some(n)) => c.sharpen = n,
        ("neural", Some(n)) => c.neural = n,
        ("neural_more", _) => {
            for (n, at) in value.split(',').enumerate().take(NEURAL_ROWS.len()) {
                c.neural_more[n] = at.parse().ok().filter(|&at| at < NEURAL_ROWS[n].values.len()).unwrap_or(0);
            }
        }
        ("draw", Some(n)) => c.draw = n,
        ("ray_tracing", Some(n)) => {
            c.ray_tracing = n > 0;
            c.rt_level = rt_level_on(c.maker, n);
        }
        ("series_s" | "fsr" | "dlss" | "xess_sr" | "framegen" | "framegen_times" | "reflex" | "sharpen" | "neural" | "draw" | "ray_tracing", _) => {}
        (key, _) => set_typed(c, key, value),
    }
}

/// The game's own settings chosen by hand in Settings, by their Extra names; not the effects, which
/// are the player's (2026-12-31).
fn levels() -> impl Iterator<Item = String> {
    experimental::ALL.iter().chain(experimental::PICTURE).filter(|f| !experimental::is_effect(f)).map(|f| format!("{}{}", experimental::PREFIX, f.key))
}

/// Every row a preset sets.
fn rows() -> Vec<String> {
    SHARED.iter().chain(&CARRIED).chain(&REST).map(|&row| row.to_owned()).chain(levels()).collect()
}

/// What `rows` hold in `c`, in one line: `row:value` parted by `|`, one that is
/// not set left out. Never empty.
fn keep(c: &Choices, rows: &[String]) -> String {
    let all: Vec<String> = rows
        .iter()
        .map(|row| (row, held(c, row)))
        // (A value typed by hand that would break the line is not kept.)
        .filter(|(_, v)| !v.is_empty() && !v.contains(['|', '\r', '\n']))
        .map(|(row, v)| format!("{row}:{v}"))
        .collect();
    if all.is_empty() { "kept:1".to_owned() } else { all.join("|") }
}

/// What a preset's rows hold in `c`: what leaving the preset brings back.
pub(super) fn before(c: &Choices) -> String {
    keep(c, &rows())
}

/// What `row` held, by [`keep`]'s line.
fn was<'a>(kept: &'a str, row: &str) -> &'a str {
    kept.split('|').filter_map(|part| part.split_once(':')).find(|(k, _)| *k == row).map_or("", |(_, v)| v)
}

/// Takes back what `set` put into `rows`, by what they held before (`kept`,
/// [`keep`]'s line): each row that still holds what `set` gave it.
fn take_back(c: &mut Choices, kept: &str, rows: &[String], set: impl Fn(&mut Choices)) {
    let mut then = c.clone();
    for row in rows {
        hold(&mut then, row, was(kept, row));
    }
    let mut after = then.clone();
    set(&mut after);
    for row in rows {
        if held(c, row) == held(&after, row) {
            hold(c, row, &held(&then, row));
        }
    }
}

/// The value `preset` gives `row`; `None` where it leaves it.
fn value(preset: &Preset, c: &Choices, row: &str) -> Option<String> {
    let rtx = c.maker == Maker::NvidiaRtx;
    Some(match row {
        "series_s" => bit(preset.series_s),
        "fsr" => (1..PROFILE_SCALES.len()).find(|&at| cmac::upscaler_mode(at) == preset.upscaler_mode)?.to_string(),
        // (DLSS where the card has it, else FSR, as in the source.)
        "dlss" => bit(rtx),
        "framegen" => "1".to_owned(),
        "framegen_times" => "2".to_owned(),
        "reflex" => if preset.boost { "2" } else { "1" }.to_owned(),
        "xess_sr" | "sharpen" | "neural" | "draw" => "0".to_owned(),
        "neural_more" => [0; NEURAL_ROWS.len()].map(|n: usize| n.to_string()).join(","),
        // Ray Reconstruction cleans up ray-traced light: it needs it on.
        "ray_tracing" if preset.ray_reconstruction && !c.ray_tracing => RT_MEDIUM.to_string(),
        "ray_tracing" => return None,
        RR if rtx => if preset.ray_reconstruction { "on" } else { "off" }.to_owned(),
        RT_QUALITY if preset.ray_reconstruction => "crisp".to_owned(),
        "CMAC_WEATHER_FIX" => "1".to_owned(),
        "ini.rain_fix" => "on".to_owned(),
        "start.stream_budget" => preset.stream_budget.unwrap_or("").to_owned(),
        // Every other quality row back to the engine's own, as in the source; Beer RR's
        // is on there (CMAC leaves it out of a start without Ray Reconstruction).
        _ => String::new(),
    })
}

fn put<'a>(c: &mut Choices, preset: &Preset, rows: impl IntoIterator<Item = &'a str>) {
    for row in rows {
        if let Some(value) = value(preset, c, row) {
            hold(c, row, &value);
        }
    }
}

/// The graphics preset `at` chosen. One of the five sets its rows after keeping
/// what they held; any choice after one of them first brings that back.
pub(super) fn choose(c: &mut Choices, at: usize) {
    leave(c);
    if let Some(preset) = named(at) {
        c.before_preset = before(c);
        put(c, preset, rows().iter().map(String::as_str));
    }
    c.graphics = at;
}

/// Leaves the preset, if one of the five is chosen: its rows as they were
/// before it, the graphics the console's own.
pub(super) fn leave(c: &mut Choices) {
    let kept = std::mem::take(&mut c.before_preset);
    let Some(preset) = named(c.graphics) else { return };
    c.graphics = super::choices::CONSOLE_GRAPHICS;
    if !kept.is_empty() {
        let rows = rows();
        take_back(c, &kept, &rows, |c| put(c, preset, rows.iter().map(String::as_str)));
    }
}

/// One of the five came with a profile, which carries the preset's name and
/// not all of its rows: the rest set as the preset has them, `before` kept for
/// leaving it.
pub(super) fn fill(c: &mut Choices, before: String) {
    if let Some(preset) = of(c) {
        c.before_preset = before;
        put(c, preset, REST);
    }
}

/// The graphics preset `at` chosen in F1, which has put its values in by
/// itself: the launcher's rows F1 does not tell of follow the preset. (What
/// they held before is kept by the caller, `cmac::follow_menu`.)
pub(super) fn follow(c: &mut Choices, at: usize) {
    match named(at) {
        Some(preset) => {
            put(c, preset, CARRIED.into_iter().chain(REST));
            for level in levels() {
                set_typed(c, &level, "");
            }
            c.graphics = at;
        }
        None => {
            leave(c);
            c.graphics = at;
        }
    }
}

/// One of the five was chosen in F1 ([`follow`] has put it into `c`), where the
/// launcher held `first` before: that is kept for leaving it, unless the first
/// of the five was chosen before. Crisp reflections as F1 has it now
/// (`rt_quality`), where F1 could change it: the launcher's own choice of it is
/// a switch, which F1 shows as fixed.
pub(super) fn keep_first(first: &Choices, c: &mut Choices, rt_quality: &str) {
    if of(first).is_none() {
        c.before_preset = before(first);
    }
    if typed(first, RT_QUALITY).is_empty() {
        set_typed(c, RT_QUALITY, rt_quality);
    }
}

/// Whether the Ray tracing level was changed since the preset was chosen: then
/// it goes before the preset's own levels of it.
pub(super) fn rays_changed(c: &Choices) -> bool {
    let Some(preset) = of(c).filter(|_| !c.before_preset.is_empty()) else { return false };
    let before = was(&c.before_preset, "ray_tracing").parse().unwrap_or(0);
    // (What an older file kept as Medium is High on an RTX card, 2026-12-29: no change.)
    rays(c) != rt_level_on(c.maker, if before == 0 && preset.ray_reconstruction { RT_MEDIUM } else { before })
}

/// Whether the Extra setting `key` is Ray Reconstruction or the ray tracing quality that
/// goes with it.
pub(super) fn is_ray_reconstructions(key: &str) -> bool {
    key == RR || key == RT_QUALITY
}

/// Ray Reconstruction on with Crisp ray tracing (another quality chosen stays), or both off.
pub(super) fn set_ray_reconstruction_whole(c: &mut Choices, on: bool) {
    set_ray_reconstruction(c, on);
    if !on {
        set_typed(c, RT_QUALITY, "");
    } else if matches!(typed(c, RT_QUALITY), "" | "off") {
        set_typed(c, RT_QUALITY, "crisp");
    }
}

pub(super) fn set_ray_reconstruction(c: &mut Choices, on: bool) {
    set_typed(c, RR, if on { "on" } else { "off" });
}

/// Beer RR's own row turned on or off, and nothing else. (On is not set: cmac's
/// default since 2026-12-22.)
pub(super) fn set_beer_row(c: &mut Choices, on: bool) {
    // (What it is with nothing chosen is not typed: on, or off while "New picture work" is.)
    let usual = !cmac::test_build::off(&c.extra, cmac::test_build::PICTURE);
    set_typed(c, BEER, if on == usual { "" } else if on { "1" } else { "0" });
}

/// Whether Ray Reconstruction is chosen on `c`: in the launcher, or in F1 where
/// the launcher has no choice of its own.
pub(super) fn ray_reconstruction_on(c: &Choices) -> bool {
    match typed(c, RR) {
        // (Not while a picked preset waits for the next start: F1 has its old value until then.)
        "" => !cmac::pick_waits() && cmac::menu_value("ray_reconstruction").is_some_and(|v| v.eq_ignore_ascii_case("on")),
        v => v.eq_ignore_ascii_case("on"),
    }
}

/// Whether Beer RR's own row is on: unless it was turned off (2026-12-22), or
/// "New picture work" is off and it was not turned on by hand.
pub(super) fn beer_row_on(c: &Choices) -> bool {
    match typed(c, BEER).to_ascii_lowercase().as_str() {
        "" => !cmac::test_build::off(&c.extra, cmac::test_build::PICTURE),
        "0" | "off" | "false" | "no" => false,
        _ => true,
    }
}

/// Whether all that the one click sets is on (the source's lit pill).
pub(super) fn beer_on(c: &Choices) -> bool {
    c.fsr != 0
        && c.uses_dlss()
        && !c.xess_sr
        && c.ray_tracing
        && ray_reconstruction_on(c)
        && !matches!(typed(c, RT_QUALITY), "" | "off")
        && beer_row_on(c)
}

fn click(c: &mut Choices) {
    if c.fsr == 0 {
        c.fsr = 1;
    }
    c.dlss = true;
    c.xess_sr = false;
    if !c.ray_tracing {
        hold(c, "ray_tracing", &RT_MEDIUM.to_string());
    }
    set_typed(c, RR, "on");
    // (Another quality chosen stays, as in the source.)
    if matches!(typed(c, RT_QUALITY), "" | "off") {
        set_typed(c, RT_QUALITY, "crisp");
    }
    set_beer_row(c, true);
}

/// The one click: on sets DLSS, ray tracing, Ray Reconstruction, ray tracing
/// quality (Crisp where it was off) and Beer RR; off brings back what they were
/// on every one that still holds the click's value. With nothing kept (all five
/// were chosen by hand, or by a preset) off turns Beer RR alone off, as in the
/// source; and it does so with the rest too, for the row is on by itself.
pub(super) fn beer(c: &mut Choices, on: bool) {
    if on == beer_on(c) {
        return;
    }
    let rows: Vec<String> = CLICK.iter().map(|&row| row.to_owned()).collect();
    let kept = std::mem::take(&mut c.before_beer);
    if on {
        c.before_beer = keep(c, &rows);
        click(c);
    } else {
        if !kept.is_empty() {
            take_back(c, &kept, &rows, click);
        }
        set_beer_row(c, false);
    }
}

#[cfg(test)]
mod tests {
    use super::super::choices::{CONSOLE_GRAPHICS, GRAPHICS, REFLEX};
    use super::*;

    fn rtx() -> Choices {
        Choices::default().for_maker(Maker::NvidiaRtx)
    }

    fn at(key: &str) -> usize {
        GRAPHICS.iter().position(|g| g.0 == key).unwrap_or_else(|| panic!("no preset {key}"))
    }

    /// The launcher's list ends with the source's five, by the names cmac's F1
    /// row has for them, and offers them only where cmac plays.
    #[test]
    fn the_five_presets_follow_the_launchers_own_four() {
        assert_eq!(GRAPHICS.len(), FIRST + ALL.len());
        for (n, preset) in ALL.iter().enumerate() {
            assert_eq!((GRAPHICS[FIRST + n].0, GRAPHICS[FIRST + n].1), (preset.key, preset.name));
            assert_eq!(named(FIRST + n), Some(preset));
            assert!(GRAPHICS[FIRST + n].2.is_empty(), "nothing for Mudskipper's engine");
        }
        assert!(named(CONSOLE_GRAPHICS).is_none());
        // (On every card since one engine plays on all, 2026-12-22.)
        for maker in [Maker::NvidiaRtx, Maker::Amd, Maker::Other] {
            assert_eq!(offered(&Choices::default().for_maker(maker)), FIRST + ALL.len());
        }
    }

    /// Every level the presets name is one the launcher's own table offers, with
    /// that value, so that Settings shows what a preset set.
    #[test]
    fn every_level_of_a_preset_is_one_of_settings() {
        for preset in ALL {
            for (key, value) in preset.all_levels() {
                let field = experimental::field(key).unwrap_or_else(|| panic!("{}: no row for {key}", preset.key));
                assert!(field.values.contains(&value), "{}: {key} has no {value}", preset.key);
            }
            if let Some(mb) = preset.stream_budget {
                assert!(experimental::STARTS.iter().any(|(k, v)| *k == "stream_budget" && v.contains(&mb)), "{mb}");
            }
        }
    }

    /// Each preset as the source has it (`BUILTIN_PRESETS`), in the launcher's
    /// own choices.
    #[test]
    fn a_preset_sets_the_launchers_rows() {
        for (key, series_s, fsr, reflex, beer) in [
            ("ps5_pro", false, 2, "boost", true),
            ("series_x", false, 1, "boost", false),
            ("series_s", true, 2, "on", false),
            ("low_spec_8gb", true, 1, "on", false),
            ("high_end_pc", false, 2, "boost", true),
        ] {
            let mut c = Choices { sharpen: 3, neural: 1, xess_sr: true, draw: 2, framegen: false, ..rtx() };
            c.extra = "SECRET=1; ini.mirror_quality=low; ini.frame_warp=on; CMAC_TEXTURE_DETAIL=2; CMAC_HEAT_HAZE=0; CMAC_VSYNC=1".into();
            choose(&mut c, at(key));
            assert_eq!((c.series_s, c.fsr, REFLEX[c.reflex].0), (series_s, fsr, reflex), "{key}");
            assert!(c.dlss && !c.xess_sr && c.framegen && c.framegen_times == 2, "{key}");
            assert_eq!((c.sharpen, c.neural, c.draw), (0, 0, 0), "{key}");
            assert_eq!(typed(&c, RR), if beer { "on" } else { "off" }, "{key}");
            assert_eq!((typed(&c, RT_QUALITY), typed(&c, BEER)), if beer { ("crisp", "") } else { ("", "") }, "{key}");
            assert_eq!((typed(&c, "CMAC_WEATHER_FIX"), typed(&c, "ini.rain_fix")), ("1", "on"), "{key}");
            assert_eq!(typed(&c, "start.stream_budget"), if key == "low_spec_8gb" { "3600" } else { "" });
            assert_eq!((typed(&c, "ini.mirror_quality"), typed(&c, "ini.frame_warp"), typed(&c, "CMAC_TEXTURE_DETAIL")), ("", "", ""), "{key}");
            assert_eq!((typed(&c, "SECRET"), typed(&c, "CMAC_VSYNC"), typed(&c, "CMAC_HEAT_HAZE")), ("1", "1", "0"), "{key}: the player's own stay");
            assert_eq!(beer_on(&c), beer, "{key}: the one click shows it");
        }
        // Ray tracing off is turned on by the two that need it, and by no other.
        for (key, on) in [("ps5_pro", true), ("series_x", false)] {
            let mut c = Choices { ray_tracing: false, rt_level: 0, ..rtx() };
            choose(&mut c, at(key));
            assert_eq!((c.ray_tracing, c.rt_level), (on, if on { rt_level_on(c.maker, RT_MEDIUM) } else { 0 }), "{key}");
        }
    }

    /// 2026-12-29: an RTX card has no Medium rays: a preset, and an older file's Medium, are High (3)
    /// there, and that is no change of the level; a Radeon keeps Medium (2).
    #[test]
    fn medium_rays_are_high_on_an_rtx_card() {
        for (maker, level) in [(Maker::NvidiaRtx, 3), (Maker::Amd, 2)] {
            // Turned on by the preset.
            let mut c = Choices { maker, ray_tracing: false, rt_level: 0, ..rtx() };
            choose(&mut c, at("ps5_pro"));
            assert_eq!((c.ray_tracing, c.rt_level, rays_changed(&c)), (true, level, false), "{maker:?}");
            // Kept as Medium by an older launcher, under the preset and before it.
            let mut c = Choices { maker, ray_tracing: true, rt_level: 2, ..rtx() };
            choose(&mut c, at("ps5_pro"));
            assert_eq!(held(&c, "ray_tracing"), level.to_string(), "{maker:?}");
            let rays = format!("ray_tracing:{level}");
            assert!(c.before_preset.contains(&rays), "{maker:?}: {}", c.before_preset);
            c.before_preset = c.before_preset.replace(&rays, "ray_tracing:2");
            assert!(!rays_changed(&c), "{maker:?}");
            c.rt_level = 1;
            assert!(rays_changed(&c), "{maker:?}");
            hold(&mut c, "ray_tracing", "2");
            assert_eq!(c.rt_level, level, "{maker:?}");
        }
    }

    /// A preset left brings back what its rows held, whichever of the five was
    /// gone through; a row changed by hand since stays; the launcher's own four
    /// change nothing beside the graphics, as before.
    #[test]
    fn leaving_a_preset_brings_back_what_was_there() {
        let mut first = Choices { fsr: 3, framegen: false, reflex: 0, sharpen: 2, ray_tracing: false, rt_level: 0, graphics: 1, ..rtx() };
        first.extra = "CMAC_VSYNC=1; ini.mirror_quality=ultra; CMAC_SHARPENER=nis; start.stream_budget=4000".into();
        let same = |a: &Choices, b: &Choices| {
            for row in rows() {
                assert_eq!(held(a, &row), held(b, &row), "{row}");
            }
        };
        let mut c = first.clone();
        for key in ["ps5_pro", "low_spec_8gb", "high_end_pc", "series_x"] {
            choose(&mut c, at(key));
            assert!(!c.before_preset.is_empty(), "{key}");
        }
        choose(&mut c, 1);
        same(&c, &first);
        assert_eq!((c.graphics, c.before_preset.as_str(), typed(&c, "CMAC_VSYNC")), (1, "", "1"));
        // Changed by hand under the preset: it stays.
        choose(&mut c, at("ps5_pro"));
        c.fsr = 1;
        set_typed(&mut c, RT_QUALITY, "");
        set_typed(&mut c, "ini.mirror_quality", "low");
        choose(&mut c, CONSOLE_GRAPHICS);
        assert_eq!((c.fsr, typed(&c, RT_QUALITY), typed(&c, "ini.mirror_quality")), (1, "", "low"));
        assert!(!c.framegen && typed(&c, BEER).is_empty(), "the rest is back");
        // Every number of frames there is comes back, 5x and 6x too (2026-12-31).
        for times in 2..=6 {
            let mut c = Choices { framegen: true, framegen_times: times, ..first.clone() };
            choose(&mut c, at("ps5_pro"));
            assert_eq!(c.framegen_times, 2);
            choose(&mut c, 1);
            assert_eq!((c.framegen, c.framegen_times), (true, times));
        }
        // The launcher's own presets set the graphics alone.
        let mut own = first.clone();
        for n in [0, 3, 2, 1] {
            choose(&mut own, n);
            assert_eq!(own, Choices { graphics: n, ..first.clone() });
        }
    }

    /// The one click, as the source's pill sets it; again, everything is as it was.
    #[test]
    fn one_click_turns_beer_rr_on_and_a_second_brings_back_what_was_there() {
        let mut first = Choices { fsr: 0, dlss: false, xess_sr: true, ray_tracing: false, rt_level: 0, ..rtx() };
        first.extra = "SECRET=1; ini.ray_reconstruction=off".into();
        assert!(!beer_on(&first));
        let mut c = first.clone();
        beer(&mut c, false);
        assert_eq!(c, first, "off already: nothing changes");
        beer(&mut c, true);
        assert!(beer_on(&c));
        assert_eq!((c.fsr, c.dlss, c.xess_sr, c.ray_tracing, c.rt_level), (1, true, false, true, rt_level_on(c.maker, RT_MEDIUM)));
        assert_eq!((typed(&c, RR), typed(&c, RT_QUALITY), typed(&c, BEER)), ("on", "crisp", ""));
        let on = c.clone();
        beer(&mut c, true);
        assert_eq!(c, on, "on already: nothing changes");
        beer(&mut c, false);
        for row in CLICK.into_iter().filter(|&row| row != BEER) {
            assert_eq!(held(&c, row), held(&first, row), "{row}");
        }
        assert!(!beer_row_on(&c), "off means off");
        assert_eq!((c.before_beer.as_str(), typed(&c, "SECRET")), ("", "1"));
        // Another quality chosen before stays, on and off.
        let mut c = rtx();
        set_typed(&mut c, RT_QUALITY, "max");
        beer(&mut c, true);
        assert_eq!(typed(&c, RT_QUALITY), "max");
        beer(&mut c, false);
        assert_eq!((typed(&c, RT_QUALITY), typed(&c, BEER)), ("max", "0"));
        // Chosen by hand, or by a preset: only Beer RR goes off.
        let mut c = rtx();
        choose(&mut c, at("ps5_pro"));
        beer(&mut c, false);
        assert_eq!((typed(&c, RR), typed(&c, RT_QUALITY), typed(&c, BEER)), ("on", "crisp", "0"));
    }

    /// What was there before is kept in the launcher's own file, with the
    /// preset, and survives the launcher being closed.
    #[test]
    fn what_was_there_is_kept_over_a_restart_of_the_launcher() {
        let mut c = Choices { fsr: 3, framegen: false, ..rtx() };
        choose(&mut c, at("high_end_pc"));
        beer(&mut c, false);
        beer(&mut c, true);
        assert!(!c.before_preset.is_empty() && !c.before_beer.is_empty());
        assert!(c.own().lines().any(|l| l == "graphics=high_end_pc"), "{}", c.own());
        // (The tests read a file as an AMD card's, whatever PC runs them: the preset
        // is one there too since one engine plays on all, 2026-12-22.)
        let back = Choices::read(&c.own(), "");
        assert_eq!((&back.before_preset, &back.before_beer), (&c.before_preset, &c.before_beer));
        assert_eq!((back.maker, back.graphics), (Maker::Amd, at("high_end_pc")));
        assert_eq!(c.for_maker(Maker::Amd).graphics, CONSOLE_GRAPHICS);
    }
}
