//! Varied weather (`varied_weather`, `CMAC_VARIED_WEATHER`; on at high unless chosen otherwise,
//! since 2026-12-22): more, and more varied, weather for the Xbox Series build 1.0.2.1.
//!
//! From LARP More Better v0.8.1 (commit 82a3657, GPL-3.0-or-later), its `LARP_WEATHER=varied`:
//! `crates/larp-weather` and the choice in `apps/larp/src/weather.rs`. It ported that from Beer
//! 0.13.0 by Foxhound (`crates/beer-weather`, GPL-3.0-or-later), which vendored GPL-3.0-or-later
//! source at its version 0.1.1. Ported here on 2026-12-22 with its logic, its times and its
//! defaults as they are. Different here: it is a module of this crate; one option holds both of
//! the reference's variables (`LARP_WEATHER=varied` and `LARP_WEATHER_VARIANCE`), as its strength;
//! and its C guard is compiled by `cmac-gpu`'s build script.
//!
//! The weather comes in **spells**, timed on the game's clock: fair spells (40% of the time) let go,
//! and the game plays its own weather for the chapter the save has reached; unsettled spells are
//! the brain's own weather (clouds to storms, never plain sun). A spell lasts 4 to 48 in-game
//! hours. Story missions keep their own weather.
//!
//! What it does to the title: one detour, on the `PLAYER_PED_ID` script command's handler (the
//! tick). Everything else is the game's own script commands, bound by their ids, and reads and
//! calls at verified sites ([`game::SITES`]), each checked byte for byte and left alone (with the
//! feature that needs it) when it does not match. Every call into the game is guarded
//! (`varied/guard.c`): a fault is logged, not a crash, and after 20 the varied weather stops itself.
//!
//! It never runs beside the weather fix ([`super`]), which lets go of the forced weather this one
//! lives by: where both are chosen this one runs ([`running`]), as in the reference, whose one
//! choice is off, fix or varied. The rain fix runs with either.
//!
//! Ours (2026-12-22): a weather picked with a mod (a mod menu) stays. Where a mod was started
//! ([`mods_are_in`]), it stands aside while such a pick holds (`brain::Idle::Picked`).
//!
//! Development mode (a fast clock, keys, a status line and a detailed log, the tour of the rain
//! types, a forced weather) exists only in the `diagnostics` build ([`Dev`]).

pub mod brain;
pub mod game;
pub mod hook;
mod runtime;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub use brain::{Kind, Variance};

/// The option's value (`crate::settings`): 0 off, else its strength, one more than its place in
/// [`STRENGTHS`].
static ASKED: AtomicU8 = AtomicU8::new(DEFAULT);
/// The option's own value: high, the reference's strength (on by default since 2026-12-22).
const DEFAULT: u8 = 3;
/// Whether a mod was started in this run ([`mods_are_in`]).
static MODS: AtomicBool = AtomicBool::new(false);
/// How it stands in this run: one of the `RUN_*`.
static RUN: AtomicU8 = AtomicU8::new(RUN_NOT_ASKED);
const RUN_NOT_ASKED: u8 = 0;
const RUN_YES: u8 = 1;
const RUN_LEFT_OFF: u8 = 2;
const RUN_OTHER_BUILD: u8 = 3;

/// The strengths the option offers, mildest first.
const STRENGTHS: [Variance; 4] = [Variance::Low, Variance::Medium, Variance::High, Variance::Extreme];

/// The option's value as the run starts, and as the menu changes it for the next start (`None`:
/// its default, [`usual`]).
pub fn set(value: Option<f64>) {
    let most = STRENGTHS.len() as f64;
    let usual = usual(crate::settings::groups::Group::Picture.is_off());
    ASKED.store(value.filter(|v| v.is_finite()).unwrap_or(f64::from(usual)).clamp(0.0, most) as u8, Ordering::Relaxed);
}

/// The default: high, but off where the whole group "New picture work" is turned off.
fn usual(picture_off: bool) -> u8 {
    if picture_off { 0 } else { DEFAULT }
}

/// A mod was started (`apps/cmac`'s `mods.rs`: a plugin, a proxy `winmm.dll`, VISE): from now on a
/// weather someone else sets may be the player's pick in a mod's menu, and it stays.
pub fn mods_are_in() {
    MODS.store(true, Ordering::Relaxed);
}

/// Whether a mod was started in this run.
fn mods_in() -> bool {
    MODS.load(Ordering::Relaxed)
}

/// The strength asked for; none: off.
fn asked() -> Option<Variance> {
    STRENGTHS.get(usize::from(ASKED.load(Ordering::Relaxed)).checked_sub(1)?).copied()
}

/// What `CMAC_VARIED_WEATHER` asks for, as the option's value: a strength by its name, `off`, or
/// `on` for the reference's own strength, high. Anything else is no choice.
pub fn parse(text: &str) -> Option<f64> {
    let t = text.trim().to_ascii_lowercase();
    match t.as_str() {
        "0" | "off" | "false" | "no" => Some(0.0),
        "1" | "on" | "true" | "yes" | "varied" => Some(3.0),
        _ => {
            let strength = Variance::parse(&t)?;
            STRENGTHS.iter().position(|s| *s == strength).map(|i| (i + 1) as f64)
        }
    }
}

/// Whether it runs in this run: the weather fix then stays out.
pub fn running() -> bool {
    RUN.load(Ordering::Relaxed) == RUN_YES
}

/// The option's line in the menu.
pub fn status() -> String {
    status_of(RUN.load(Ordering::Relaxed), asked().is_some()).to_owned()
}

fn status_of(run: u8, asked: bool) -> &'static str {
    match (run, asked) {
        (RUN_YES, true) => "active",
        (RUN_YES, false) => "off from the next start",
        (RUN_LEFT_OFF, _) => "left off: the game's code is not as expected (see the log)",
        (RUN_OTHER_BUILD, _) => "not for this game build (1.0.2.1 only)",
        (_, true) => "on from the next start",
        _ => "",
    }
}

/// What the start does with the option's value on the image it is given ([`plan`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// The option is off: nothing at all.
    Nothing,
    /// Asked for, on an image that is not the retail build: nothing is looked for and nothing
    /// placed.
    OtherBuild,
    /// Asked for on the retail build: [`start`], which places its one hook only where every
    /// step before it found what it looked for.
    Start(Variance),
}

/// 2026-12-22 (review). Off is off whatever the image; and on, the game's code is looked
/// through and hooked on the retail build alone (`retail`: the image is build 1.0.2.1 by its
/// BLAKE3, as the weather fix and the rain fix take it). The reference binds its commands by
/// their ids on any build; here a build nobody has seen is left alone, and the log says so.
fn plan(asked: Option<Variance>, retail: bool) -> Plan {
    match asked {
        None => Plan::Nothing,
        Some(_) if !retail => Plan::OtherBuild,
        Some(variance) => Plan::Start(variance),
    }
}

/// Starts it on the title image mapped at `base` where the option asks for it and the image is
/// the retail build (`retail`). Whether it runs. Call once, before the title runs.
pub fn install(retail: bool, base: usize) -> bool {
    install_as(asked(), retail, base)
}

/// [`install`] with the option's value given.
fn install_as(asked: Option<Variance>, retail: bool, base: usize) -> bool {
    let variance = match plan(asked, retail) {
        Plan::Nothing => {
            tracing::info!("weather: varied weather off (the varied_weather option or CMAC_VARIED_WEATHER)");
            return false;
        }
        Plan::OtherBuild => {
            tracing::warn!(
                "weather: varied weather left off: not for this game build (1.0.2.1 only), nothing looked for and nothing placed; the game's own weather"
            );
            RUN.store(RUN_OTHER_BUILD, Ordering::Relaxed);
            return false;
        }
        Plan::Start(variance) => variance,
    };
    let settings = Settings {
        variance,
        #[cfg(feature = "diagnostics")]
        dev: {
            let env = |k: &str| std::env::var(k).ok();
            Dev::parse(env("CMAC_WEATHER_DEV").as_deref(), env("CMAC_WEATHER_FORCE").as_deref())
        },
        ..Settings::default()
    };
    match start(base, settings) {
        Ok(()) => {
            tracing::info!("weather: varied weather on, strength {}; the weather fix stays out of this run", variance.name());
            RUN.store(RUN_YES, Ordering::Relaxed);
            true
        }
        Err(e) => {
            tracing::warn!("weather: varied weather left off: {}; the game's own weather", e.0);
            RUN.store(RUN_LEFT_OFF, Ordering::Relaxed);
            false
        }
    }
}

/// The version of the vendored source.
pub const UPSTREAM_VERSION: &str = "0.1.1";

/// What the varied weather does. The defaults are the original's.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Percent of the time in fair spells (the game's own weather for the chapter reached).
    pub fair_share: u64,
    /// In-game hours a spell lasts (min, max).
    pub spell_hours: (u64, u64),
    pub variance: Variance,
    /// A rare hurricane in storm systems.
    pub hurricanes: bool,
    /// Development mode.
    #[cfg(feature = "diagnostics")]
    pub dev: Dev,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            fair_share: 40,
            spell_hours: (4, 48),
            variance: Variance::High,
            hurricanes: true,
            #[cfg(feature = "diagnostics")]
            dev: Dev::default(),
        }
    }
}

/// Development mode, diagnostics builds only (`CMAC_WEATHER_DEV`, `CMAC_WEATHER_FORCE`).
#[cfg(feature = "diagnostics")]
#[derive(Clone, Debug, PartialEq)]
pub struct Dev {
    /// Keys, a status line every 30 s and the detailed log.
    pub on: bool,
    /// The spells' timing on a fast clock: an in-game hour lasts 60 real seconds.
    pub fast: bool,
    /// First a tour of the rain and storm types, measuring the rain at the camera.
    pub tour: bool,
    /// One weather all the time instead of the spells.
    pub force: Option<Kind>,
    /// Keys (virtual-key codes): next weather, storm system, new spell, on/off, status line.
    pub keys: [u32; 5],
    /// What the storm key starts with.
    pub storm: Kind,
}

#[cfg(feature = "diagnostics")]
impl Default for Dev {
    fn default() -> Self {
        Dev {
            on: false,
            fast: true,
            tour: false,
            force: None,
            // Page Up, Page Down, Home, End, Delete.
            keys: [0x21, 0x22, 0x24, 0x23, 0x2E],
            storm: Kind::TropicalStorm,
        }
    }
}

#[cfg(feature = "diagnostics")]
impl Dev {
    /// `CMAC_WEATHER_DEV`: a comma-separated list of `1` (development mode on), `tour` (on, with
    /// the tour first) and `real` (on, timed on the game's own clock); anything else, or unset, is
    /// off. `CMAC_WEATHER_FORCE`: a weather name (`Hurricane`, `Tropical storm`, `Rain`...) held
    /// all the time; `none` or unset for the spells.
    pub fn parse(dev: Option<&str>, force: Option<&str>) -> Dev {
        let mut d = Dev::default();
        for word in dev.unwrap_or("").split(',').map(|w| w.trim().to_ascii_lowercase()) {
            match word.as_str() {
                "1" | "on" | "true" | "yes" => d.on = true,
                "tour" => (d.on, d.tour) = (true, true),
                "real" => (d.on, d.fast) = (true, false),
                _ => {}
            }
        }
        d.force = force.and_then(Kind::parse);
        d
    }
}

/// Why [`start`] left the varied weather off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotStarted(pub String);

static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the varied weather on the title image mapped at `base`: binds the script commands,
/// checks the engine sites and detours `PLAYER_PED_ID` for the tick. Call once, after the image
/// is mapped and before the title runs. Nothing is written to the title unless every step before
/// the detour succeeded.
pub fn start(base: usize, settings: Settings) -> Result<(), NotStarted> {
    let fail = |why: &str| Err(NotStarted(why.to_owned()));
    if STARTED.swap(true, Ordering::SeqCst) {
        return fail("already started");
    }
    let Some(img) = game::Image::at(base) else { return fail("no PE image at the base given") };
    tracing::info!(
        "weather: varied weather (vendored {UPSTREAM_VERSION}): image at {:#x}, {} MB, build stamp {}{}",
        img.base,
        img.size >> 20,
        img.build,
        if img.build == game::KNOWN_BUILD {
            " (1.0.2.1)"
        } else {
            " (NOT 1.0.2.1: commands bind by id, engine sites will not match)"
        }
    );
    #[cfg(feature = "diagnostics")]
    if settings.dev.on {
        tracing::info!(
            "weather: DEVELOPMENT MODE: {}keys on (Page Up next weather, Page Down storm, Home new spell, End on/off, Delete status), detailed log{}",
            if settings.dev.fast { "fast clock, " } else { "" },
            if settings.dev.tour { ", the tour first" } else { "" }
        );
    }

    let natives = game::Natives::new(game::scan_natives(&img));
    tracing::info!("weather: script commands bound: {}", natives.len());
    let missing: Vec<&str> = game::id::ALL.iter().filter(|(i, _)| !natives.has(*i)).map(|(_, n)| *n).collect();
    if missing.is_empty() {
        tracing::info!("weather: all {} commands the varied weather uses are bound", game::id::ALL.len());
    } else {
        tracing::warn!("weather: commands not found: {}", missing.join(", "));
    }
    let Some(target) = natives.handler(game::id::PLAYER_PED_ID) else {
        return fail("PLAYER_PED_ID not found: no way to run on the game's script threads");
    };
    let eng = game::Engine::find(&img);

    // SAFETY: plain queries.
    let seed = unsafe {
        windows_sys::Win32::System::SystemInformation::GetTickCount64()
            ^ ((windows_sys::Win32::System::Threading::GetCurrentProcessId() as u64) << 32)
    };
    let mut rt = runtime::Runtime::new(settings, natives, eng, seed);
    if !rt.prepare() {
        return fail("nothing the varied weather can do in this build");
    }
    runtime::install(rt);
    if let Err(e) = hook::install(target) {
        runtime::uninstall();
        return Err(NotStarted(format!("the PLAYER_PED_ID hook did not go in: {e}")));
    }
    tracing::info!(
        "weather: varied weather hooked at title+{:#x}: running on the game's script threads from the first frame",
        target - base
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_originals() {
        let s = Settings::default();
        assert_eq!(s.fair_share, 40);
        assert_eq!(s.spell_hours, (4, 48));
        assert_eq!(s.variance, Variance::High);
        assert!(s.hurricanes);
        #[cfg(feature = "diagnostics")]
        assert!(!s.dev.on && s.dev.force.is_none());
    }

    #[test]
    fn variance_names() {
        assert_eq!(Variance::parse("low"), Some(Variance::Low));
        assert_eq!(Variance::parse(" Medium "), Some(Variance::Medium));
        assert_eq!(Variance::parse("HIGH"), Some(Variance::High));
        assert_eq!(Variance::parse("extreme"), Some(Variance::Extreme));
        assert_eq!(Variance::parse("wild"), None);
    }

    #[cfg(feature = "diagnostics")]
    #[test]
    fn development_switches() {
        assert_eq!(Dev::parse(None, None), Dev::default());
        assert_eq!(Dev::parse(Some("0"), None), Dev::default());
        let d = Dev::parse(Some("1"), Some("Tropical storm"));
        assert!(d.on && d.fast && !d.tour);
        assert_eq!(d.force, Some(Kind::TropicalStorm));
        let d = Dev::parse(Some("tour, real"), Some("none"));
        assert!(d.on && d.tour && !d.fast);
        assert_eq!(d.force, None);
    }

    /// The menu's values, the variable's words and the strengths are one list.
    #[test]
    fn the_option_and_its_variable_name_the_same_strengths() {
        for (i, strength) in STRENGTHS.iter().enumerate() {
            assert_eq!(parse(strength.name()), Some((i + 1) as f64), "{}", strength.name());
        }
        for off in ["0", "off", " OFF ", "false", "no"] {
            assert_eq!(parse(off), Some(0.0), "{off}");
        }
        // On by itself is the reference's own strength.
        for on in ["1", "on", "Varied"] {
            assert_eq!(parse(on), Some(3.0), "{on}");
        }
        assert_eq!(STRENGTHS[2], Settings::default().variance);
        assert_eq!(parse("wild"), None);
        let option = cmac_game::settings::SETTINGS.iter().find(|s| s.key == "varied_weather").expect("no option");
        assert_eq!(option.env, Some("CMAC_VARIED_WEATHER"));
        assert_eq!(option.choices.len(), STRENGTHS.len() + 1);
        for c in option.choices {
            assert_eq!(parse(c.text), Some(c.value), "{}", c.text);
        }
        assert_eq!(option.target.layer_default().and_then(parse), Some(f64::from(DEFAULT)));
    }

    /// One after another in one test: the option's value is the run's.
    #[test]
    fn high_unless_chosen_otherwise_and_every_value_is_one_the_menu_has() {
        assert_eq!(asked(), Some(Variance::High));
        assert!(!running());
        assert_eq!((usual(false), usual(true)), (DEFAULT, 0), "off by itself only with the new picture work off");
        for (value, want) in [
            (Some(1.0), Some(Variance::Low)),
            (Some(4.0), Some(Variance::Extreme)),
            (Some(9.0), Some(Variance::Extreme)),
            (Some(-1.0), None),
            (Some(0.0), None),
            (Some(f64::NAN), Some(Variance::High)),
            (Some(3.0), Some(Variance::High)),
            (None, Some(Variance::High)),
        ] {
            set(value);
            assert_eq!(asked(), want, "{value:?}");
        }
        assert_eq!(status_of(RUN_NOT_ASKED, false), "");
        assert_eq!(status_of(RUN_NOT_ASKED, true), "on from the next start");
        assert_eq!(status_of(RUN_YES, false), "off from the next start");
    }

    /// 2026-12-22 (review). Off is off: with the option off the start looks at nothing and
    /// places nothing, on the retail build as on any other. The image here is one page no
    /// access is allowed to, so a look at a single byte of it would end the test's process;
    /// the start never begins ([`STARTED`]), the run's state stays "not asked", and the weather
    /// fix is not told to stay out.
    #[cfg(windows)]
    #[test]
    fn off_looks_at_nothing_and_places_nothing() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc, VirtualFree};
        // SAFETY: a page of our own, never read or written.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_NOACCESS) };
        assert!(!page.is_null());
        for retail in [true, false] {
            assert_eq!(plan(None, retail), Plan::Nothing);
            assert!(!install_as(None, retail, page as usize));
        }
        assert!(!STARTED.load(Ordering::SeqCst), "the start began with the option off");
        assert_eq!(RUN.load(Ordering::Relaxed), RUN_NOT_ASKED);
        assert!(!running());
        // SAFETY: the page allocated above.
        unsafe { VirtualFree(page, 0, MEM_RELEASE) };
    }

    /// 2026-12-22 (review). On, the game's code is looked through and hooked on the retail
    /// build alone: on any other image nothing is looked for, whatever strength is asked, and
    /// the menu says why.
    #[test]
    fn on_another_game_build_it_stays_off_and_says_so() {
        for strength in STRENGTHS {
            assert_eq!(plan(Some(strength), false), Plan::OtherBuild, "{}", strength.name());
            assert_eq!(plan(Some(strength), true), Plan::Start(strength), "{}", strength.name());
        }
        for asked in [false, true] {
            assert_eq!(status_of(RUN_OTHER_BUILD, asked), "not for this game build (1.0.2.1 only)");
            assert_eq!(status_of(RUN_LEFT_OFF, asked), "left off: the game's code is not as expected (see the log)");
        }
    }
}