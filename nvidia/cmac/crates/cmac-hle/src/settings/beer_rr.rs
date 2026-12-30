// "Beer RR (Raw Reflections)" is by Beer, as credited.
//! Beer RR's boot gate (2026-12-22).
//!
//! The row "Beer RR (Raw Reflections)" (`rr_raw`, `super::extra::STARTS`) is read
//! once, before the title starts: `cmac run` turns it into two variables, which
//! the engine's side of it (`cmac_gpu::rrraw`) and the title's side
//! (`crate::rrtitle`) read. It is all or nothing, as in the source: both are set
//! where DLSS is the upscaler and Ray Reconstruction is on, else neither, and the
//! run says in one line why it is not used. On by default (the source has it off;
//! the owner's word, 2026-12-22): only the row at Off, or `CMAC_RR_RAW=0`, sets nothing.
//!
//! Beside the source: the launcher hands its own row over under the same name
//! (`CMAC_RR_RAW=1`), so that value is a request like the row's and passes the
//! same gate. A test run's words (`CMAC_RR_RAW=arm`, `CMAC_RR_RAW_TITLE=hooks`,
//! `full` or `off`) are left as they were typed. Whether the card can run it is
//! asked later, by the engine, which then stays with the stock reflections and
//! says so (`CMAC_RR_RAW_ARM`).

use std::path::Path;

/// The request: the engine's side reads the raw reflections.
pub const RAW: &str = "CMAC_RR_RAW";
/// The title's side: which of the title's own switches are held for it.
pub const TITLE: &str = "CMAC_RR_RAW_TITLE";

/// What the start does with the two variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Turned off: neither is set.
    Off,
    /// Both are set.
    On,
    /// On, and something it needs is missing: neither is set.
    Held(&'static str),
    /// A test run's own words: left as typed.
    Typed,
}

/// The gate's rule. `raw` and `title` are the variables as they are, `row` the
/// F1 row as kept; then whether DLSS is the upscaler, Ray Reconstruction is on
/// and ray tracing is on for this start.
pub fn beer_rr_env(raw: Option<&str>, title: Option<&str>, row: Option<&str>, dlss: bool, ray_reconstruction: bool, ray_tracing: bool) -> Gate {
    let word = |v: Option<&str>| v.map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    if word(title).is_some_and(|t| t != "beer") {
        return Gate::Typed;
    }
    let asked = match word(raw).as_deref() {
        Some("1" | "on" | "true" | "yes") => true,
        Some("0" | "off" | "false" | "no") => false,
        Some(_) => return Gate::Typed,
        // (On unless the row was turned off: `0`, the only value it keeps in the menu's file.)
        None => row.is_none_or(|r| r.trim() != "0"),
    };
    if !asked {
        Gate::Off
    } else if !dlss {
        Gate::Held("DLSS is not the upscaler")
    } else if !ray_reconstruction {
        Gate::Held("Ray Reconstruction is off")
    } else if !ray_tracing {
        Gate::Held("ray tracing is off")
    } else {
        Gate::On
    }
}

/// The number the option `key` starts with: the environment's, else the one kept
/// in the settings file `text`; `None` at its default.
fn starting(text: &str, key: &str) -> Option<f64> {
    let def = super::SETTINGS.iter().find(|s| s.key == key)?;
    if let Some((_, v)) = super::env(def) {
        return Some(v);
    }
    let file = super::file::File::parse(text);
    let kept = file.entries().filter(|e| e.key == key).last().and_then(|e| super::parse(def, e.value))??;
    Some(def.choices[kept].value)
}

/// Whether DLSS upscales and Ray Reconstruction is on, as the settings file
/// `text` and the environment have them. The upscaler at its default counts: it
/// is DLSS wherever the card has it, and where it has not, the engine says so.
fn needs(text: &str) -> (bool, bool) {
    (starting(text, "upscaler").is_none_or(|v| v == 1.0), starting(text, "ray_reconstruction") == Some(1.0))
}

/// What the menu has for the option `key`: the environment's value, else the one chosen.
fn chosen(s: &super::State, key: &str) -> Option<f64> {
    let opt = s.opts.iter().find(|o| o.def.key == key)?;
    opt.env.as_ref().map(|(_, v)| *v).or_else(|| Some(opt.def.choices[opt.wanted?].value))
}

/// Whether Ray Reconstruction is not on in the menu: the row is grey then, and says that
/// it needs it, whether it is on or off itself.
pub(super) fn needs_rr(s: &super::State) -> bool {
    chosen(s, "ray_reconstruction") != Some(1.0)
}

/// Whether the row is on in the menu and something it runs on is not, so that it
/// would do nothing at the next start: F1 says so under the row's help.
pub(super) fn idle(s: &super::State) -> bool {
    let on = |key: &str| super::extra::start(key).map(|i| super::extra::current(s, i));
    // (The first of the row's values, `super::extra::STARTS`.)
    on("rr_raw") == Some(0)
        && (chosen(s, "upscaler").is_some_and(|v| v != 1.0)
            || needs_rr(s)
            || super::menu::value(s, "ray_tracing").as_deref() == Some("0"))
}

/// Whether this start puts ray-traced reflections on the full grid, so that the four
/// reflection programs need their full-resolution translations
/// (`cmac_gpu::shader_cache::ask_full_res_reflections`, kept under keys of their own):
/// Beer RR asked for, or the Ultra GI (`CMAC_RT_GI_ULTRA`). Asked here because the game's
/// run and the launcher's preparation passes both come by before any shader is looked up.
/// With both off nothing is asked, and every translation is the stock one.
fn full_res_reflections(gate: Gate, raw: Option<&str>, gi_ultra: Option<&str>) -> bool {
    let word = |v: Option<&str>| v.unwrap_or_default().trim().to_ascii_lowercase();
    let beer = match gate {
        Gate::On => true,
        Gate::Typed => !matches!(word(raw).as_str(), "" | "0" | "off" | "false" | "no"),
        Gate::Off | Gate::Held(_) => false,
    };
    beer || matches!(word(gi_ultra).as_str(), "1" | "on" | "true" | "yes")
}

/// Runs the gate for this start, after the menu's rows became variables: sets
/// both, or takes both away, and says what it did. For `cmac run` and the
/// launcher's preparation passes, before any thread reads the environment.
pub fn boot(settings: &Path) {
    // With no settings file yet, what the run is about to write into it
    // (`super::load`).
    let text = super::read_text(settings).unwrap_or_else(|_| {
        let first = super::file::default_text();
        std::env::var("CMAC_SEED_SETTINGS").map_or(first.clone(), |seeds| super::seeded(&first, &seeds))
    });
    let (dlss, ray_reconstruction) = needs(&text);
    let ray_tracing = std::env::var("CMAC_RT").map_or(true, |v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"));
    let (raw, title) = (std::env::var(RAW).ok(), std::env::var(TITLE).ok());
    let row = super::menu_value(settings, "rr_raw");
    let gate = beer_rr_env(raw.as_deref(), title.as_deref(), row.as_deref(), dlss, ray_reconstruction, ray_tracing);
    if full_res_reflections(gate, raw.as_deref(), std::env::var("CMAC_RT_GI_ULTRA").ok().as_deref()) {
        cmac_gpu::shader_cache::ask_full_res_reflections();
    }
    match gate {
        Gate::Typed => {}
        Gate::On => {
            // (Taken from the row: the row is not fixed by it, and a restart from F1
            // reads the row again. Named by the launcher or typed: it stays so.)
            let typed = raw.as_deref().is_some_and(|v| !v.trim().is_empty());
            for (var, value) in [(RAW, "1"), (TITLE, "beer")] {
                // SAFETY: at the start, before any thread of ours reads the environment.
                unsafe { std::env::set_var(var, value) };
                if !(typed && var == RAW) {
                    super::set_by_menu(var);
                }
            }
            println!("settings       Beer RR: {RAW}=1 {TITLE}=beer");
        }
        gate => {
            for (var, was) in [(RAW, &raw), (TITLE, &title)] {
                // (`CMAC_RR_RAW=0` as typed is off already: it keeps the row fixed.)
                if was.is_some() && !(gate == Gate::Off && var == RAW) {
                    // SAFETY: as above.
                    unsafe { std::env::remove_var(var) };
                }
            }
            if let Gate::Held(why) = gate {
                println!("settings       Beer RR: on, not used in this run, the game's own reflections stay: {why}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On unless turned off: with the row untouched or on both variables are set, with it
    /// off, or `0` typed, neither, whatever else is on.
    #[test]
    fn it_is_on_until_the_row_or_the_variable_turns_it_off() {
        for row in [None, Some(""), Some("1"), Some("on")] {
            assert_eq!(beer_rr_env(None, None, row, true, true, true), Gate::On, "{row:?}");
        }
        for row in ["0", " 0 "] {
            assert_eq!(beer_rr_env(None, None, Some(row), true, true, true), Gate::Off, "{row:?}");
        }
        for raw in ["0", "off", " OFF ", "false", "no"] {
            assert_eq!(beer_rr_env(Some(raw), None, Some("1"), true, true, true), Gate::Off, "{raw}");
        }
        // Blank is unset, as for every start row: the row counts.
        assert_eq!(beer_rr_env(Some(" "), Some(""), Some("0"), true, true, true), Gate::Off);
        // The title's half alone is not half a Beer RR.
        assert_eq!(beer_rr_env(None, Some("beer"), Some("0"), true, true, true), Gate::Off);
    }

    /// The source's `beer_rr_presets_arm_only_with_resolved_dlss_rr`: on with DLSS
    /// and Ray Reconstruction, else held, and the reason is the first thing missing.
    #[test]
    fn beer_rr_arms_only_with_dlss_and_ray_reconstruction() {
        for (raw, row) in [(None, None), (None, Some("1")), (Some("1"), None), (Some("on"), Some("0"))] {
            assert_eq!(beer_rr_env(raw, None, row, true, true, true), Gate::On);
            assert_eq!(beer_rr_env(raw, None, row, false, true, true), Gate::Held("DLSS is not the upscaler"));
            assert_eq!(beer_rr_env(raw, None, row, true, false, true), Gate::Held("Ray Reconstruction is off"));
            assert_eq!(beer_rr_env(raw, None, row, true, true, false), Gate::Held("ray tracing is off"));
            assert_eq!(beer_rr_env(raw, None, row, false, false, false), Gate::Held("DLSS is not the upscaler"));
        }
    }

    /// The full-resolution reflection programs are asked for with Beer RR or Ultra
    /// GI, and with both off never: the stock translations stay as they are.
    #[test]
    fn full_resolution_reflections_only_with_beer_rr_or_ultra_gi() {
        for gate in [Gate::Off, Gate::Held("Ray Reconstruction is off")] {
            for gi in [None, Some(""), Some("0"), Some("off")] {
                assert!(!full_res_reflections(gate, Some("1"), gi), "{gate:?} {gi:?}");
            }
            assert!(full_res_reflections(gate, None, Some("1")));
        }
        assert!(full_res_reflections(Gate::On, None, None));
        assert!(full_res_reflections(Gate::Typed, Some("arm"), None));
        for raw in [None, Some("0"), Some("off")] {
            assert!(!full_res_reflections(Gate::Typed, raw, None), "{raw:?}");
        }
    }

    /// A test run's own words win, as the source's overrides do.
    #[test]
    fn typed_test_words_are_left_alone() {
        assert_eq!(beer_rr_env(Some("arm"), None, None, false, false, true), Gate::Typed);
        for title in ["hooks", "full", "off"] {
            assert_eq!(beer_rr_env(Some("1"), Some(title), Some("1"), true, true, true), Gate::Typed, "{title}");
        }
    }

    /// The two needs as `settings.ini` has them: DLSS chosen or at default, never
    /// another upscaler; Ray Reconstruction only where it is on.
    #[test]
    fn the_needs_are_read_from_the_settings_file() {
        if ["CMAC_UPSCALER", "CMAC_RR"].iter().any(|v| std::env::var_os(v).is_some()) {
            return; // fixed where the tests run
        }
        for (upscaler, dlss) in [("default", true), ("dlss", true), ("off", false), ("fsr", false), ("xess", false), ("nonsense", true)] {
            for (rr, on) in [("default", false), ("off", false), ("on", true)] {
                let text = format!("[picture]\nupscaler = {upscaler}\nray_reconstruction = {rr}\n");
                assert_eq!(needs(&text), (dlss, on), "{text}");
            }
        }
        assert_eq!(needs(""), (true, false));
        // The first start's file, as the launcher seeds it.
        let first = super::super::seeded(&super::super::file::default_text(), "ray_reconstruction=on;upscaler=dlss");
        assert_eq!(needs(&first), (true, true));
    }
}
