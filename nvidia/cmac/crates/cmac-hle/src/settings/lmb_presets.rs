//! Graphics presets in the F1 menu: what each sets is the shared table's
//! (`mudskipper_menu::lmb_presets`), put in and taken back here.
//!
//! Beside the source: choosing one keeps what its rows held before, in one line
//! of the menu's own file ([`BEFORE`]), and choosing one of cmac's own presets (or
//! the default) after it puts that back, on every row that still holds the
//! preset's value; a row the player changed since stays as it was set. Cmac's own
//! presets cover fewer rows than these, so without it their levels would stay
//! mixed with what is left of these.
//!
//! The levels are applied like cmac's own presets' (`super::preset_picks`), at
//! once. The rest are other rows of the menu, changed as the player would change
//! them; some of those take effect at the next start and say so on their own row.

use mudskipper_menu::lmb_presets::{Preset, by_key, by_value};

use super::extra::{self, STARTS};
use super::{Opt, Pick, State, menu, parse};
use cmac_game::settings::Page;

/// The menu's file's line with what the rows held before the first of these
/// presets: `key:value` parted by `|`, `+key` a start row's, `*console` the
/// console; a row that is not named was at its default.
pub(super) const BEFORE: &str = "preset_before";

/// Cmac's fix for blocky sun shadows on NVIDIA cards, as Mudskipper's launcher
/// hands it over (its `SUN_SHADOW_FIX`): a preset that says nothing of the two
/// rows leaves them at it. None of the five says anything of them
/// (`mudskipper_menu::lmb_presets::KEPT_LOW`, 2026-12-22: the source's PS5 Pro
/// and High-End PC would raise them).
const SUN_SHADOW_FIX: [(&str, &str); 2] = [("directional_screen_space_shadow_quality", "0"), ("shadow_soft_shadows", "low")];

/// The levels the preset of number `value` sets: the option's index and pick;
/// `None` for one of cmac's own presets.
pub(super) fn levels(opts: &[Opt], value: f64) -> Option<Vec<(usize, Pick)>> {
    Some(picks(opts, &by_value(value as usize)?.all_levels()))
}

/// `pairs` as option indices and picks; one the table does not know is passed over.
fn picks(opts: &[Opt], pairs: &[(&str, &str)]) -> Vec<(usize, Pick)> {
    pairs
        .iter()
        .filter_map(|&(key, value)| {
            let o = opts.iter().position(|o| o.def.key == key)?;
            Some((o, parse(opts[o].def, value)?))
        })
        .collect()
}

/// Everything `preset` puts into the options: its own values, and every other
/// quality level of the title's at the title's own.
fn options_of(opts: &[Opt], preset: &Preset, dlss: bool) -> Vec<(usize, Pick)> {
    let mut all = picks(opts, &preset.options(dlss));
    all.extend(picks(opts, &preset.all_levels()));
    let rest: Vec<(usize, Pick)> = opts
        .iter()
        .enumerate()
        .filter(|(o, opt)| opt.def.page == Page::Untested && all.iter().all(|a| a.0 != *o))
        .map(|(o, _)| (o, None))
        .collect();
    all.extend(rest);
    all
}

/// Its start rows by index and place among the row's values; a row this build
/// does not have, or a value it does not offer, is passed over.
fn starts_of(preset: &Preset) -> Vec<(usize, usize)> {
    preset
        .starts()
        .into_iter()
        .filter_map(|(key, value)| {
            let i = extra::start(key)?;
            let at = if value.is_empty() { 0 } else { STARTS[i].values.iter().position(|v| v.0 == value)? };
            Some((i, at))
        })
        .collect()
}

fn console_word(series_s: bool) -> &'static str {
    if series_s { "series-s" } else { "series-x" }
}

/// What the rows `preset` changes hold now, as [`BEFORE`] keeps it.
fn before(s: &State, preset: &Preset, dlss: bool) -> String {
    let mut out: Vec<String> = options_of(&s.opts, preset, dlss)
        .into_iter()
        .filter_map(|(o, _)| s.opts[o].wanted.map(|i| format!("{}:{}", s.opts[o].def.key, s.opts[o].def.choices[i].text)))
        .collect();
    out.extend(starts_of(preset).into_iter().filter_map(|(i, _)| Some(format!("+{}:{}", STARTS[i].key, menu::value(s, STARTS[i].key)?))));
    if let Some(console) = menu::value(s, "console") {
        out.push(format!("*console:{console}"));
    }
    // (Never empty: an empty line would not be kept.)
    out.push("kept:1".to_owned());
    out.join("|")
}

/// The preset row changed from `from` to `to` (their texts; `None` the
/// default): takes back what a preset of these put in, or puts it in.
pub(super) fn switched(s: &mut State, from: Option<&str>, to: Option<&str>) {
    let (from, to) = (from.and_then(by_key), to.and_then(by_key));
    // (Set at least once a run: whether this card runs DLSS does not change.)
    let dlss = cmac_gpu::dlss::dlss_can_upscale();
    switched_with(s, from, to, dlss);
}

fn switched_with(s: &mut State, from: Option<&'static Preset>, to: Option<&'static Preset>, dlss: bool) {
    match (from, to) {
        (None, Some(to)) => {
            let kept = before(s, to, dlss);
            menu::set_value(s, BEFORE, Some(&kept));
            put_in(s, to, dlss);
        }
        // From one to another: what was there before the first stays kept.
        (Some(_), Some(to)) => put_in(s, to, dlss),
        (Some(from), None) => take_back(s, from, dlss),
        (None, None) => {}
    }
}

fn put_in(s: &mut State, preset: &Preset, dlss: bool) {
    let kept = menu::value(s, BEFORE).unwrap_or_default();
    for (o, pick) in options_of(&s.opts, preset, dlss) {
        let def = s.opts[o].def;
        let pick = pick.or_else(|| {
            let fix = SUN_SHADOW_FIX.iter().find(|f| f.0 == def.key)?;
            kept.split('|').any(|p| p.split_once(':') == Some(*fix)).then(|| parse(def, fix.1)).flatten().flatten()
        });
        if s.opts[o].env.is_none() {
            menu::change(s, o, pick);
        }
    }
    for (i, at) in starts_of(preset) {
        if !extra::fixed(i) && extra::current(s, i) != at {
            extra::set(s, i, at);
        }
    }
    if !menu::console_fixed() && menu::series_s(s) != preset.series_s {
        menu::switch_console(s);
    }
    s.menu.note = Some(cmac_core::i18n::text("look.preset.more_better.applied").to_owned());
}

/// Puts back what [`BEFORE`] kept, on the rows that still hold `preset`'s
/// value. With nothing kept (the launcher chose the preset for the first start,
/// before there was a file to keep it in) the levels go to the title's own and
/// the other rows stay.
fn take_back(s: &mut State, preset: &Preset, dlss: bool) {
    let kept = menu::value(s, BEFORE);
    let was = |key: &str| -> Option<String> {
        kept.as_deref()?.split('|').filter_map(|p| p.split_once(':')).find(|(k, _)| *k == key).map(|(_, v)| v.to_owned())
    };
    for (o, pick) in options_of(&s.opts, preset, dlss) {
        let opt = &s.opts[o];
        if opt.env.is_some() || opt.wanted != pick || (kept.is_none() && opt.def.page != Page::Untested) {
            continue;
        }
        let to = was(opt.def.key).and_then(|v| parse(opt.def, &v)).flatten();
        menu::change(s, o, to);
    }
    if kept.is_none() {
        return;
    }
    for (i, at) in starts_of(preset) {
        if extra::fixed(i) || extra::current(s, i) != at {
            continue;
        }
        let o = &STARTS[i];
        let to = was(&format!("+{}", o.key)).and_then(|v| o.values.iter().position(|x| x.0 == v)).unwrap_or(0);
        if to != at {
            extra::set(s, i, to);
        }
    }
    if !menu::console_fixed() && menu::series_s(s) == preset.series_s {
        let to = was("*console");
        if to.as_deref() != Some(console_word(preset.series_s)) {
            menu::set_value(s, "console", to.as_deref());
        }
    }
    menu::set_value(s, BEFORE, None);
    s.menu.note = Some(cmac_core::i18n::text("look.preset.more_better.restored").to_owned());
}

#[cfg(test)]
mod tests {
    use super::super::{SETTINGS, file};
    use super::*;
    use mudskipper_menu::lmb_presets::ALL;

    fn state_in(name: &str) -> (std::path::PathBuf, State) {
        let dir = std::env::temp_dir().join(format!("cmac-lmb-preset-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let s = State {
            path: dir.join("settings.ini"),
            file: file::File::parse(""),
            opts: SETTINGS.iter().map(|def| Opt { def, wanted: None, running: None, queued: None, title: None, env: None, typed: None }).collect(),
            menu: menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        };
        (dir, s)
    }

    fn text(s: &State, key: &str) -> &'static str {
        let o = s.opts.iter().find(|o| o.def.key == key).unwrap_or_else(|| panic!("{key}"));
        o.wanted.map_or("default", |i| o.def.choices[i].text)
    }

    /// Whether the environment the tests run in fixes one of the rows.
    fn fixed_here() -> bool {
        ["rt_quality", "rr_raw", "stream_budget", "ray_tracing", "dlss_preset"].iter().any(|k| extra::start(k).is_some_and(extra::fixed))
    }

    fn choose(s: &mut State, key: Option<&str>) {
        let o = s.opts.iter().position(|o| o.def.key == "graphics_preset").expect("the preset's row");
        let to = key.map(|k| s.opts[o].def.choices.iter().position(|c| c.text == k).expect("a preset"));
        menu::change(s, o, to);
    }

    /// Each preset leaves every one of its rows at the source's value, and every
    /// other quality level at the title's own.
    #[test]
    fn a_preset_sets_every_value_it_names_and_resets_the_other_levels() {
        let _held = super::super::test_globals();
        if fixed_here() {
            return;
        }
        for p in ALL {
            let (dir, mut s) = state_in(p.key);
            // A level the preset does not name, set by hand before.
            let tree = s.opts.iter().position(|o| o.def.key == "tree_quality").expect("tree_quality");
            menu::change(&mut s, tree, Some(0));
            choose(&mut s, Some(p.key));
            for (key, value) in p.all_levels() {
                assert_eq!(text(&s, key), value, "{}: {key}", p.key);
            }
            for (key, value) in p.options(cmac_gpu::dlss::dlss_can_upscale()) {
                assert_eq!(text(&s, key), value, "{}: {key}", p.key);
            }
            for opt in s.opts.iter().filter(|o| o.def.page == Page::Untested && p.all_levels().iter().all(|l| l.0 != o.def.key)) {
                assert!(opt.wanted.is_none(), "{}: {} is not the title's own", p.key, opt.def.key);
            }
            for (key, value) in p.starts().into_iter().filter(|(k, _)| extra::start(k).is_some()) {
                let expected = (!value.is_empty()).then(|| value.to_owned());
                assert_eq!(menu::value(&s, key), expected, "{}: {key}", p.key);
            }
            assert_eq!(menu::series_s(&s), p.series_s, "{}", p.key);
            let written = std::fs::read_to_string(&s.path).unwrap_or_default();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(written.contains(&format!("graphics_preset = {}", p.key)), "{written}");
        }
    }

    /// The picture's effects are the player's (2026-12-31): whatever each is at, it stays
    /// through every value of the preset's row, cmac's own and these.
    #[test]
    fn no_preset_touches_an_effect() {
        let _held = super::super::test_globals();
        const EFFECTS: [&str; 10] = [
            "motion_blur", "motion_blur_limit", "motion_blur_scale", "depth_of_field", "vignette",
            "aim_vignette", "dark_edges", "film_grain", "lens_flares", "heat_haze",
        ];
        let (dir, mut s) = state_in("effects");
        let at = |s: &State, key: &str| s.opts.iter().position(|o| o.def.key == key).unwrap_or_else(|| panic!("{key}"));
        let presets = s.opts[at(&s, "graphics_preset")].def.choices;
        let mut wrong = Vec::new();
        for last in [false, true] {
            for key in EFFECTS {
                let o = at(&s, key);
                let to = if last { s.opts[o].def.choices.len() - 1 } else { 0 };
                menu::change(&mut s, o, Some(to));
            }
            let was = EFFECTS.map(|key| text(&s, key));
            for preset in presets.iter().map(|c| Some(c.text)).chain([None]) {
                choose(&mut s, preset);
                let now = EFFECTS.map(|key| text(&s, key));
                if now != was {
                    wrong.push(format!("{preset:?}: {now:?}, not {was:?}"));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Choosing one of cmac's own presets after one of these brings back what was
    /// there, but for a row the player changed in between; going from one of
    /// these to another keeps what was there before the first.
    #[test]
    fn leaving_brings_back_what_was_there() {
        let _held = super::super::test_globals();
        if fixed_here() {
            return;
        }
        let (dir, mut s) = state_in("leave");
        let at = |s: &State, key: &str| s.opts.iter().position(|o| o.def.key == key).unwrap();
        let pick = |s: &State, key: &str, v: &str| s.opts[at(s, key)].def.choices.iter().position(|c| c.text == v);
        for (key, value) in [("upscaler", "fsr"), ("upscaler_mode", "performance"), ("texture_distance_all", "1.5"), ("reflex", "off")] {
            let (o, to) = (at(&s, key), pick(&s, key, value));
            menu::change(&mut s, o, to);
        }
        let rt = extra::start("rt_quality").expect("rt_quality");
        choose(&mut s, Some("high_end_pc"));
        assert_eq!((text(&s, "texture_distance_all"), text(&s, "bvh_quality")), ("4", "ultra+"));
        choose(&mut s, Some("ps5_pro"));
        assert_eq!((text(&s, "texture_distance_all"), text(&s, "bvh_quality")), ("default", "ultra"));
        assert_eq!(STARTS[rt].values[extra::current(&s, rt)].0, "crisp");
        // The player's own change since.
        let (o, to) = (at(&s, "weather_fix"), pick(&s, "weather_fix", "off"));
        menu::change(&mut s, o, to);
        choose(&mut s, Some("console"));
        let now: Vec<&str> = ["upscaler", "upscaler_mode", "texture_distance_all", "reflex", "bvh_quality", "ray_reconstruction", "frame_generation", "weather_fix"]
            .iter()
            .map(|k| text(&s, k))
            .collect();
        let (rt_now, raw_now, kept) = (extra::current(&s, rt), menu::value(&s, "rr_raw"), menu::value(&s, BEFORE));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(now, ["fsr", "performance", "1.5", "off", "default", "default", "default", "off"]);
        assert_eq!((rt_now, raw_now, kept), (0, None, None));
    }

    /// The launcher's fix for blocky sun shadows stays under every one of the five
    /// (2026-12-22, the clamp: none names its two rows, the source's PS5 Pro and
    /// High-End PC, which would raise them, neither), from one to the next, and
    /// after leaving them.
    #[test]
    fn the_sun_shadow_fix_stays_under_every_preset() {
        let _held = super::super::test_globals();
        if fixed_here() {
            return;
        }
        let (dir, mut s) = state_in("sun");
        for (key, value) in SUN_SHADOW_FIX {
            let o = s.opts.iter().position(|o| o.def.key == key).expect("a row");
            let to = s.opts[o].def.choices.iter().position(|c| c.text == value);
            assert!(to.is_some(), "{key} has no {value}");
            menu::change(&mut s, o, to);
        }
        let now = |s: &State| SUN_SHADOW_FIX.map(|(key, _)| text(s, key));
        let mut seen = Vec::new();
        for key in ["series_x", "high_end_pc", "low_spec_8gb", "ps5_pro", "series_s", "console", "ps5_pro", "console"] {
            choose(&mut s, Some(key));
            seen.push((key, now(&s)));
        }
        let _ = std::fs::remove_dir_all(&dir);
        for (key, rows) in seen {
            assert_eq!(rows, ["0", "low"], "after {key}");
        }
    }

    /// Without the fix in (a card it is not handed to, or a row the player
    /// set): the two rows are like every level a preset does not name, at the
    /// title's own under the preset and back at the player's value after it.
    /// Never at the source's 2 and high, 3 and ultra.
    #[test]
    fn no_preset_raises_the_two_sun_shadow_levels() {
        let _held = super::super::test_globals();
        if fixed_here() {
            return;
        }
        let now = |s: &State| SUN_SHADOW_FIX.map(|(key, _)| text(s, key));
        for p in ALL {
            let (dir, mut s) = state_in(&format!("sun-none-{}", p.key));
            choose(&mut s, Some(p.key));
            let under = now(&s);
            choose(&mut s, Some("console"));
            let after = now(&s);
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!((under, after), (["default", "default"], ["default", "default"]), "{}", p.key);
        }
        // The player's own value, not the fix's: the title's own under the
        // preset, his again after it.
        let (dir, mut s) = state_in("sun-own");
        let o = s.opts.iter().position(|o| o.def.key == "shadow_soft_shadows").expect("a row");
        let medium = s.opts[o].def.choices.iter().position(|c| c.text == "medium");
        assert!(medium.is_some());
        menu::change(&mut s, o, medium);
        choose(&mut s, Some("high_end_pc"));
        let under = now(&s);
        choose(&mut s, Some("console"));
        let after = now(&s);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((under, after), (["default", "default"], ["default", "medium"]));
    }

    /// With nothing kept (a first start's) only the levels go back.
    #[test]
    fn a_preset_of_the_launchers_gives_back_its_levels_only() {
        let _held = super::super::test_globals();
        if fixed_here() {
            return;
        }
        let (dir, mut s) = state_in("launcher");
        choose(&mut s, Some("ps5_pro"));
        menu::set_value(&mut s, BEFORE, None);
        choose(&mut s, None);
        let (levels, mode, raw) = (text(&s, "reflection_quality"), text(&s, "upscaler_mode"), menu::value(&s, "rr_raw"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((levels, mode, raw.as_deref()), ("default", "balanced", None));
    }

    /// Cmac's own four are not touched by any of this.
    #[test]
    fn cmacs_own_presets_keep_nothing_and_change_no_other_row() {
        let _held = super::super::test_globals();
        let (dir, mut s) = state_in("own");
        for own in ["low", "medium", "high", "console"] {
            choose(&mut s, Some(own));
            assert_eq!(menu::value(&s, BEFORE), None, "{own}");
            for key in ["upscaler", "upscaler_mode", "frame_generation", "reflex", "ray_reconstruction", "weather_fix", "texture_distance_all"] {
                assert_eq!(text(&s, key), "default", "{own}: {key}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        for value in 0..4 {
            assert!(levels(&s.opts, f64::from(value)).is_none());
        }
    }
}
