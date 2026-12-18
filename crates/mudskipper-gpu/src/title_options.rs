//! The NVIDIA engine's F1 rows that hook the game, for this engine
//! (2026-12-18, the owner: "the f1 menu on nvidia is the same as amd ...
//! the exact same experience ... except for the engine"): the field of view,
//! the screen effects, the weather and rain fixes, the performance alerts and
//! the sticks. Their choices and defaults are the NVIDIA engine's
//! (`cmac-game` `settings.rs`, its `layer_default`), their words the shared
//! catalog's (`setting.<key>.label` / `.about`), their places the shared row
//! table's (`mudskipper_menu::rows::LAYOUT`).
//!
//! The menu (`overlay::shared_menu`) shows and sets them; the hooks read
//! them (`mudskipper_hle`'s `fov`, `screenfx`, `weather`; `gameinput`'s
//! sticks; the overlay's alerts). A value chosen is kept where the menu's
//! other values are (`overlay::save`: `overlay.txt` or the store's part), by
//! its settings key, read once at the first use.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// What places an option's effect: the hook that has to be in for the row
/// to do anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    Fov,
    ScreenEffects,
    Weather,
    Rain,
    Sticks,
    /// The aim and speed vignette's patch (placed at the start, when asked).
    AimVignette,
    /// The overlay's own, always there.
    None,
}

impl Hook {
    const ALL: [Hook; 6] = [Hook::Fov, Hook::ScreenEffects, Hook::Weather, Hook::Rain, Hook::Sticks, Hook::AimVignette];
}

/// A choice: its word (a number, or the catalog's `menu.choice.<word>`) and
/// its value.
pub type Choice = (&'static str, f32);

/// One option: its settings key (the shared table's), its choices, the
/// choice it has untouched (`None`: the title's own, no choice of ours), the
/// hook it needs, and whether it takes effect only at the next start.
pub struct Opt {
    pub key: &'static str,
    /// Its words' catalog keys: `setting.<key>.label` and `.about`.
    pub label: &'static str,
    pub about: &'static str,
    pub choices: &'static [Choice],
    pub default: Option<usize>,
    pub hook: Hook,
    pub next_start: bool,
}

const SWITCH: &[Choice] = &[("off", 0.0), ("on", 1.0)];
const FOV: &[Choice] = &[
    ("80", 80.0),
    ("85", 85.0),
    ("90", 90.0),
    ("95", 95.0),
    ("100", 100.0),
    ("105", 105.0),
    ("110", 110.0),
    ("115", 115.0),
    ("120", 120.0),
];
/// 70 to 120, as the NVIDIA engine's first-person views.
const FIRST_PERSON_FOV: &[Choice] = &{
    let mut out = [("", 0.0); 51];
    let mut i = 0;
    while i < 51 {
        out[i] = (DEGREES[i], 70.0 + i as f32);
        i += 1;
    }
    out
};
const DEGREES: [&str; 51] = [
    "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92",
    "93", "94", "95", "96", "97", "98", "99", "100", "101", "102", "103", "104", "105", "106", "107", "108", "109", "110", "111", "112", "113",
    "114", "115", "116", "117", "118", "119", "120",
];
const STICK_SCALES: &[Choice] = &[
    ("25%", 0.25),
    ("50%", 0.5),
    ("60%", 0.6),
    ("70%", 0.7),
    ("80%", 0.8),
    ("90%", 0.9),
    ("100%", 1.0),
    ("110%", 1.1),
    ("120%", 1.2),
    ("130%", 1.3),
    ("140%", 1.4),
    ("150%", 1.5),
    ("175%", 1.75),
    ("200%", 2.0),
];
const STICK_CURVES: &[Choice] = &[("linear", 0.0), ("quadratic", 1.0)];
const ALERTS: &[Choice] = &[("auto", 1.0), ("always", 2.0), ("off", 0.0)];

/// An option of the settings key `$key` with its catalog words.
macro_rules! opt {
    ($key:literal, $choices:expr, $default:expr, $hook:expr) => {
        opt!($key, $choices, $default, $hook, false)
    };
    ($key:literal, $choices:expr, $default:expr, $hook:expr, $next:expr) => {
        Opt {
            key: $key,
            label: concat!("setting.", $key, ".label"),
            about: concat!("setting.", $key, ".about"),
            choices: $choices,
            default: $default,
            hook: $hook,
            next_start: $next,
        }
    };
}

/// A choice's word's catalog key, for a word that is not a number.
pub fn choice_key(word: &str) -> Option<&'static str> {
    Some(match word {
        "off" => "menu.choice.off",
        "on" => "menu.choice.on",
        "auto" => "menu.choice.auto",
        "always" => "menu.choice.always",
        "linear" => "menu.choice.linear",
        "quadratic" => "menu.choice.quadratic",
        _ => return None,
    })
}

/// Every option, in the shared table's order.
pub const OPTS: &[Opt] = &[
    opt!("fov_third_on_foot", FOV, None, Hook::Fov),
    opt!("fov_third_vehicle", FOV, None, Hook::Fov),
    opt!("fov_first_on_foot", FIRST_PERSON_FOV, None, Hook::Fov),
    opt!("fov_first_vehicle", FIRST_PERSON_FOV, None, Hook::Fov),
    opt!("vignette", SWITCH, Some(1), Hook::ScreenEffects),
    opt!("film_grain", SWITCH, Some(1), Hook::ScreenEffects),
    opt!("lens_flares", SWITCH, Some(1), Hook::ScreenEffects),
    // The title's code is patched for it once, before it runs.
    opt!("aim_vignette", SWITCH, Some(1), Hook::AimVignette, true),
    opt!("rain_fix", SWITCH, Some(0), Hook::Rain),
    // The NVIDIA engine places this hook once, before the title runs.
    opt!("weather_fix", SWITCH, Some(0), Hook::Weather, true),
    opt!("perf_alerts", ALERTS, Some(2), Hook::None),
    opt!("left_stick_sensitivity", STICK_SCALES, Some(6), Hook::Sticks),
    opt!("left_stick_curve", STICK_CURVES, Some(0), Hook::Sticks),
    opt!("right_stick_sensitivity", STICK_SCALES, Some(6), Hook::Sticks),
    opt!("right_stick_curve", STICK_CURVES, Some(0), Hook::Sticks),
];

/// No choice of ours: the option's default.
const UNSET: u8 = u8::MAX;

/// Each option's choice now, by its place in [`OPTS`] (`UNSET`: its default).
static NOW: [AtomicU8; OPTS.len()] = [const { AtomicU8::new(UNSET) }; OPTS.len()];
/// The options changed in this run, by their place in [`OPTS`].
static CHANGED: [AtomicBool; OPTS.len()] = [const { AtomicBool::new(false) }; OPTS.len()];
/// The hooks that are in, by their place in [`Hook::ALL`].
static HOOKED: [AtomicBool; Hook::ALL.len()] = [const { AtomicBool::new(false) }; Hook::ALL.len()];

/// The option of `key`, and its place.
pub fn find(key: &str) -> Option<(usize, &'static Opt)> {
    OPTS.iter().enumerate().find(|(_, o)| o.key == key)
}

/// The kept choices read in, once (none in the tests).
fn loaded() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        if cfg!(test) {
            return;
        }
        for (i, o) in OPTS.iter().enumerate() {
            if let Some(word) = crate::overlay::saved(o.key)
                && let Some(at) = o.choices.iter().position(|c| c.0.eq_ignore_ascii_case(word.trim()))
            {
                NOW[i].store(at as u8, Ordering::Release);
            }
        }
    });
}

/// The choice of option `i` in effect: its own, else its default.
fn index_of(i: usize) -> Option<usize> {
    loaded();
    match NOW[i].load(Ordering::Acquire) {
        UNSET => OPTS[i].default,
        n => Some(n as usize),
    }
}

/// The place of `key`'s choice in effect among its choices (`None`: the
/// title's own), and whether it was chosen (else its default).
pub fn now(key: &str) -> Option<(Option<usize>, bool)> {
    let (i, _) = find(key)?;
    Some((index_of(i), NOW[i].load(Ordering::Acquire) != UNSET))
}

/// `key`'s value in effect (`None`: the title's own).
pub fn value(key: &str) -> Option<f32> {
    let (i, o) = find(key)?;
    index_of(i).map(|at| o.choices[at].1)
}

/// `key` set to its choice `at`, or back to its default (`None`), and kept.
pub fn set(key: &str, at: Option<usize>) {
    let Some((i, o)) = find(key) else { return };
    loaded();
    let at = at.filter(|&n| n < o.choices.len());
    NOW[i].store(at.map_or(UNSET, |n| n as u8), Ordering::Release);
    CHANGED[i].store(true, Ordering::Release);
    // (Back to its default: kept as `default`, so the row reads as untouched
    // at the next start too.)
    let word = at.map_or("default", |n| o.choices[n].0);
    if !cfg!(test) {
        crate::overlay::save(o.key, word);
    }
    tracing::info!(key, value = word, "menu: {key} = {word}");
}

/// Whether `key` was changed in this run (a next-start option waits then).
pub fn changed(key: &str) -> bool {
    find(key).is_some_and(|(i, _)| CHANGED[i].load(Ordering::Acquire))
}

/// The hook `hook` is in (said by whoever placed it).
pub fn hooked(hook: Hook) {
    if let Some(i) = Hook::ALL.iter().position(|h| *h == hook) {
        HOOKED[i].store(true, Ordering::Release);
    }
}

/// Whether the hook option `key` needs is in.
pub fn available(key: &str) -> bool {
    find(key).is_some_and(|(_, o)| o.hook == Hook::None || Hook::ALL.iter().position(|h| *h == o.hook).is_some_and(|i| HOOKED[i].load(Ordering::Acquire)))
}

/// The four views' field of view: horizontal degrees at 16:9 chosen for the
/// view (third person on foot, in a vehicle, first person on foot, in a
/// vehicle), `None` the title's own.
pub fn fov(view: usize) -> Option<f32> {
    ["fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle"].get(view).and_then(|k| value(k))
}

/// Whether a screen effect is left out: 0 the vignette, 1 the film grain,
/// 2 the lens flares.
pub fn effect_off(effect: usize) -> bool {
    ["vignette", "film_grain", "lens_flares"].get(effect).is_some_and(|k| value(k) == Some(0.0))
}

/// Whether the aim and speed vignette is left out (read once, before the
/// title runs).
pub fn aim_vignette_off() -> bool {
    value("aim_vignette") == Some(0.0)
}

/// Whether the rain fix is on.
pub fn rain_fix() -> bool {
    value("rain_fix") == Some(1.0)
}

/// Whether the weather fix is on (read once by its hook, before the title runs).
pub fn weather_fix() -> bool {
    value("weather_fix") == Some(1.0)
}

/// The performance alerts: 0 off, 1 auto, 2 always.
pub fn perf_alerts() -> u8 {
    value("perf_alerts").map_or(0, |v| v as u8)
}

/// A stick's sensitivity (1 at 100 %) and whether its curve is quadratic:
/// `right` the camera stick.
pub fn stick(right: bool) -> (f32, bool) {
    let (s, c) = if right { ("right_stick_sensitivity", "right_stick_curve") } else { ("left_stick_sensitivity", "left_stick_curve") };
    (value(s).unwrap_or(1.0), value(c) == Some(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_is_a_row_of_the_shared_table_with_its_words() {
        for o in OPTS {
            assert!(mudskipper_menu::rows::place(o.key).is_some(), "{} has no place", o.key);
            assert!(o.default.is_none_or(|d| d < o.choices.len()), "{}", o.key);
            assert!(o.choices.len() < UNSET as usize, "{}", o.key);
            assert!(o.choices.iter().all(|c| c.0.starts_with(|d: char| d.is_ascii_digit()) || choice_key(c.0).is_some()), "{}", o.key);
            assert_eq!((o.label, o.about), (format!("setting.{}.label", o.key).as_str(), format!("setting.{}.about", o.key).as_str()));
        }
        assert_eq!(FIRST_PERSON_FOV.first(), Some(&("70", 70.0)));
        assert_eq!(FIRST_PERSON_FOV.last(), Some(&("120", 120.0)));
    }

    #[test]
    fn defaults_are_the_nvidia_engines() {
        assert_eq!(fov(0), None);
        assert!(!effect_off(0) && !effect_off(1) && !effect_off(2));
        assert!(!rain_fix() && !weather_fix());
        assert_eq!(perf_alerts(), 0);
        assert_eq!(stick(true), (1.0, false));
    }

    #[test]
    fn a_choice_set_is_read_back_and_its_default_again() {
        set("fov_first_vehicle", Some(20));
        assert_eq!(fov(3), Some(90.0));
        assert_eq!(now("fov_first_vehicle"), Some((Some(20), true)));
        set("fov_first_vehicle", None);
        assert_eq!(fov(3), None);
        set("lens_flares", Some(0));
        assert!(effect_off(2));
        set("lens_flares", None);
        assert!(!effect_off(2));
    }
}
