//! NVIDIA: the game played by larp's engine in place of Mudskipper's (the
//! user's choice of 2026-12-05, after larp ran at 38 to 40 frames a second
//! on an NVIDIA card against Mudskipper's 25). Larp is CNF-Larp, GPL-3.0-or-
//! later like Mudskipper, built from its source in `nvidia/larp` (its own
//! workspace; see `nvidia/larp-port-notes.md`).
//!
//! On every card but an AMD one ([`Maker::plays_mudskipper`]; the user,
//! 2026-12-06: NVIDIA's, RTX or not, Intel's and any other). An AMD card
//! plays Mudskipper exactly as before unless Home's Engine choice is Larp
//! (`Choices::amd_larp`, 2026-12-10: the same larp, F1 and F11 menus as on
//! NVIDIA, with FSR 4 or 3.1, FSR frame generation and AMD Anti-Lag 2 in
//! place of DLSS and Reflex) or `MUD_ENGINE=larp`. Elsewhere
//! Mudskipper's own NVIDIA work stays the fallback:
//! - `MUD_NV_ENGINE=mudskipper` (in the environment or the launcher's own
//!   settings) plays Mudskipper;
//! - so does a PC where larp's program, its D3D12 runtime or its replacement
//!   shaders are not found, said so first in the run's output. The launcher
//!   carries them built in ([`pack`]), so only a launcher built without
//!   larp's release build falls back so.
//!
//! `MUD_ENGINE` (off by default; plan-hardware-unlocks Phase 7) picks the
//! engine on any card and goes before `MUD_NV_ENGINE`: `larp` plays larp on
//! any card maker (FSR in place of DLSS and Reflex off where the card is not
//! an NVIDIA RTX one), `mudskipper` plays Mudskipper on any card ([`decide`]).
//!
//! Larp is started as its own package starts it (`launch.ps1`: `run <game>
//! --execute -- -skipToIIS`: straight to loading; see [`command`]), with the
//! launcher's choices given as larp's
//! switches ([`larp_env`]). Its cache and its saves are its own, under
//! `%LOCALAPPDATA%\mudskipper\larp`: the saves are copied from Mudskipper's
//! the first time ([`seed_saves`]), and Mudskipper's are never written.
//!
//! Before play, larp's pipelines are made in passes of their own process
//! ([`preload`]): NVIDIA's shader compiler keeps what it took for each one
//! until the process ends, more than a PC can commit for the title's set.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::HWND;

use super::choices::{ANTILAG, Choices, GRAPHICS, Maker, OUTPUTS, PERF_OVERLAY, PROFILE_SCALES, REFLEX, RT_LEVELS, SHARPEN};

/// What larp needs to start: its program, beside it `D3D12\D3D12Core.dll`
/// (the Agility SDK runtime its exports name, `nvidia/larp/apps/larp/src/
/// agility.rs`), and its replacement shaders' folder.
pub(super) struct Larp {
    exe: PathBuf,
    shaders: PathBuf,
    /// Larp's official AMD release (2026-12-11, [`find_for`]): started as its
    /// own `launch.ps1` starts it ([`play_amd`]), none of our NVIDIA build's
    /// switches, menu files or preload passes.
    official_amd: bool,
}

/// Whether this run is larp's: `MUD_ENGINE` where it names an engine, else
/// on an AMD card Home's Engine choice (`Choices::amd_larp`, 2026-12-10),
/// else any other card not switched off by `MUD_NV_ENGINE` ([`decide`]).
pub(super) fn chosen(c: &Choices) -> bool {
    let settings = c.settings(false);
    let named = |name: &str| settings.get(name).cloned().or_else(|| std::env::var(name).ok());
    decide(c.maker, c.amd_larp, named("MUD_ENGINE").as_deref(), named("MUD_NV_ENGINE").as_deref())
}

/// Whether larp plays on a card of `maker` with `MUD_ENGINE` as `engine`
/// and `MUD_NV_ENGINE` as `nv_engine`: `MUD_ENGINE=larp` on any card,
/// `MUD_ENGINE=mudskipper` never; otherwise (unset or another word) as
/// before it: every card but an AMD one unless `MUD_NV_ENGINE=mudskipper`,
/// and an AMD card where Home's Engine choice is Larp (`amd_larp`,
/// 2026-12-10; `MUD_NV_ENGINE` is NVIDIA's side's and not read there).
/// `MUD_ENGINE` came with Mudskipper(1) (off by default; merged 2026-12-06,
/// master plan I-D's engine choice); the default stays the user's routing
/// of 2026-12-06 (Mudskipper(1) still had NVIDIA RTX alone).
fn decide(maker: Maker, amd_larp: bool, engine: Option<&str>, nv_engine: Option<&str>) -> bool {
    let is = |v: Option<&str>, word: &str| v.is_some_and(|v| v.trim().eq_ignore_ascii_case(word));
    if is(engine, "larp") {
        return true;
    }
    if is(engine, "mudskipper") {
        return false;
    }
    if maker == Maker::Amd {
        return amd_larp;
    }
    !maker.plays_mudskipper() && !is(nv_engine, "mudskipper")
}

// Seen by the launcher too, for AMD's FidelityFX files it now carries in a
// pack (`launcher::fidelityfx`, 2026-12-08).
pub(super) mod pack;

/// Larp's files: `MUD_LARP_EXE`, else the ones built into this program,
/// unpacked under `%LOCALAPPDATA%\mudskipper\larp-engine` ([`pack`]), else
/// `larp\larp.exe` beside this program, else the build tree's
/// (`..\..\nvidia\larp\target\release\larp.exe` from `target\release`). Why
/// not, where none is complete.
///
/// The built-in larp first since 2026-12-07 (it came after the two folders
/// before). The user's PC still had a `larp\larp.exe` of 2026-12-06 beside
/// the launcher, from when larp was copied into the game's folder by hand;
/// it was found first, so every new launcher ran that old larp. It has no
/// play-while-compiling, so with "Always compile pipelines before playing"
/// off the launcher passed `LARP_PLAY_COMPILE=1` and the old larp ignored it,
/// holding the pad at the start screen until every pipeline was made ("i
/// still cant click player when im in game and compiling piplines with the
/// toggle off"). The larp built with this launcher always goes with it now;
/// `MUD_LARP_EXE` still names another one.
pub(super) fn find(here: &Path) -> Result<Larp, String> {
    let mut looked = Vec::new();
    if let Some(named) = std::env::var_os("MUD_LARP_EXE").filter(|v| !v.is_empty()).map(PathBuf::from) {
        match complete(named) {
            Ok(larp) => return Ok(larp),
            Err(why) => looked.push(why),
        }
    }
    match super::home().and_then(|home| pack::unpacked(&home)) {
        Ok(Some(exe)) => match complete(exe) {
            Ok(larp) => return Ok(larp),
            Err(why) => looked.push(why),
        },
        Ok(None) => looked.push("no larp files built into this program".to_owned()),
        Err(e) => looked.push(format!("larp's files built into this program could not be unpacked: {e:#}")),
    }
    let beside = here.join("larp").join("larp.exe");
    let tree = here.join("..").join("..").join("nvidia").join("larp").join("target").join("release").join("larp.exe");
    for exe in [beside, tree] {
        match complete(exe) {
            Ok(larp) => return Ok(larp),
            Err(why) => looked.push(why),
        }
    }
    Err(looked.join("; "))
}

/// Larp's engine for the card of `c` (2026-12-11): on an AMD card larp's
/// official AMD release ([`find_amd`]), on every other card our build
/// ([`find`]). The user, after a tester's RX 9070 XT lost the device twice on
/// our NVIDIA-built larp: "larp+ amd IS LARP AMD", "keep the larp+ thing the
/// same and all thast just change the engine it uses in the background". The
/// launcher's Larp+ choice, pages and words are unchanged.
pub(super) fn find_for(here: &Path, c: &Choices) -> Result<Larp, String> {
    if c.maker == Maker::Amd { find_amd(here) } else { find(here) }
}

/// Larp's official AMD release (2026-12-11): `MUD_LARP_AMD_EXE`, else the one
/// built into this program (`build.rs`'s `larp_amd_pack`, unpacked under
/// `%LOCALAPPDATA%\mudskipper\larp-amd-engine`), else `larp-amd\larp.exe`
/// beside this program. Why not, where none is complete; an AMD card then
/// plays Mudskipper's engine, never our NVIDIA build.
fn find_amd(here: &Path) -> Result<Larp, String> {
    let mut looked = Vec::new();
    if let Some(named) = std::env::var_os("MUD_LARP_AMD_EXE").filter(|v| !v.is_empty()).map(PathBuf::from) {
        match complete_as(named, true) {
            Ok(larp) => return Ok(larp),
            Err(why) => looked.push(why),
        }
    }
    match super::home().and_then(|home| pack::amd_unpacked(&home)) {
        Ok(Some(exe)) => match complete_as(exe, true) {
            Ok(larp) => return Ok(larp),
            Err(why) => looked.push(why),
        },
        Ok(None) => looked.push("no larp AMD files built into this program".to_owned()),
        Err(e) => looked.push(format!("larp AMD's files built into this program could not be unpacked: {e:#}")),
    }
    match complete_as(here.join("larp-amd").join("larp.exe"), true) {
        Ok(larp) => return Ok(larp),
        Err(why) => looked.push(why),
    }
    Err(looked.join("; "))
}

impl Larp {
    /// Where its program and shaders are, in a line.
    pub(super) fn describe(&self) -> String {
        let which = if self.official_amd { "larp's official AMD release: " } else { "" };
        format!("{which}{} (shaders: {})", self.exe.display(), self.shaders.display())
    }

    /// Its own folder under the launcher's `home`: its cache, saves and
    /// settings. The AMD release's are apart from our build's (2026-12-11):
    /// its cache and settings files are its own.
    fn own(&self, home: &Path) -> PathBuf {
        home.join(if self.official_amd { "larp-amd" } else { "larp" })
    }
}

/// Larp at `exe` with what it needs beside it; why not otherwise.
fn complete(exe: PathBuf) -> Result<Larp, String> {
    complete_as(exe, false)
}

/// [`complete`], for larp's official AMD release where `official_amd`
/// (2026-12-11).
fn complete_as(exe: PathBuf, official_amd: bool) -> Result<Larp, String> {
    let Some(dir) = exe.parent().filter(|_| exe.is_file()) else {
        return Err(format!("{}: not there", exe.display()));
    };
    if !dir.join("D3D12").join("D3D12Core.dll").is_file() {
        return Err(format!("{}: no D3D12\\D3D12Core.dll beside it (the Agility SDK runtime, 1.620)", exe.display()));
    }
    // Larp's own search looks beside the program and two folders up
    // (its cross-built `target\<triple>\release`); a native build's
    // shaders are one folder up (`target\shader-replace`).
    let shaders = [dir.join("shader-replace"), dir.join("..").join("shader-replace"), dir.join("..").join("..").join("shader-replace")]
        .into_iter()
        .find(|d| d.is_dir());
    let Some(shaders) = shaders else {
        return Err(format!("{}: no shader-replace folder beside it or above it", exe.display()));
    };
    let exe = std::path::absolute(&exe).unwrap_or(exe);
    let shaders = std::path::absolute(&shaders).unwrap_or(shaders);
    Ok(Larp { exe, shaders, official_amd })
}

/// Larp's frame-rate cap for the launcher's cap, and why: the same (30, 40,
/// 60), else `uncapped`, the default where larp plays (the user,
/// 2026-12-06: no frame cap on NVIDIA, as an option). Merged 2026-12-06 from
/// both sides: Mudskipper(1)'s function with larp's own word `uncapped`
/// (ours wrote `none`, which larp's settings do not take, so the title's own
/// cap stayed), and ours' default of no cap where Mudskipper(1) had 60.
/// By the cap's rate since 2026-12-08, when 90, 120 and 144 came in
/// (`choices::CAPS`): larp's own choices, which count the frames shown with frame
/// generation (`larp_gpu::frame::cap`).
fn frame_rate(cap: &str) -> (&'static str, &'static str) {
    let rate = cap.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && *ms > 0.0).map(|ms| (1000.0 / ms).round() as u32);
    match rate {
        // 20, larp's F1's lowest (vodka's), read back from it since
        // 2026-12-11 ([`follow_menu`]): handed on as 20, not uncapped.
        Some(20) => ("20", "a cap of 20 fps chosen"),
        Some(30) => ("30", "a cap of 30 fps chosen"),
        Some(40) => ("40", "a cap of 40 fps chosen"),
        Some(60) => ("60", "a cap of 60 fps chosen"),
        Some(90) => ("90", "a cap of 90 fps chosen"),
        Some(120) => ("120", "a cap of 120 fps chosen"),
        Some(144) => ("144", "a cap of 144 fps chosen"),
        _ => ("uncapped", "no frame cap"),
    }
}

/// The `LARP_*` names typed in the launcher's own settings (`NAME=value`
/// with `;` between), handed on as they are; Mudskipper's `MUD_` ones are
/// not larp's.
fn typed(extra: &str) -> BTreeMap<String, String> {
    extra
        .split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_owned()))
        .filter(|(k, _)| k.starts_with("LARP_") && k[5..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

/// The folder of NVIDIA's DLSS models (`nvngx_dlss.dll`, and
/// `nvngx_dlssg.dll` for frame generation): Mudskipper's DLSS folder, as
/// the launcher keeps it (`MUD_DLSS_DIR`, else `dlss` beside the program).
fn dlss_folder(c: &Choices) -> Option<PathBuf> {
    let named = c.settings(false).get("MUD_DLSS_DIR").cloned().or_else(|| std::env::var("MUD_DLSS_DIR").ok());
    let dir = named.filter(|v| !v.trim().is_empty()).map(PathBuf::from).or_else(mudskipper_hle::modules::dlss::folder)?;
    dir.join("nvngx_dlss.dll").is_file().then_some(dir)
}

/// NVIDIA's DLSS files carried in this program, unpacked under `home`
/// (`launcher::provide_dlss` points `MUD_DLSS_DIR` at them where the PC has
/// none; 2026-12-06).
pub(super) fn packed_dlss(home: &Path) -> Result<Option<PathBuf>> {
    pack::dlss_unpacked(home)
}

/// Larp's upscaler mode (its `upscaler_mode` values) for the launcher's
/// upscaler profile `fsr` (an index into `PROFILES`): Quality, Balanced,
/// Performance, Ultra Quality by name (larp's Ultra Quality renders at 0.77
/// of each side; offered again where larp plays since 2026-12-07, the user's
/// word, `choices::profiles_for`).
fn upscaler_mode(fsr: usize) -> &'static str {
    match fsr {
        1 => "quality",
        2 => "balanced",
        3 => "performance",
        // Larp's native and ultra performance (2026-12-08, `choices::NV_LADDER`).
        5 => "native",
        6 => "ultra performance",
        _ => "ultra quality",
    }
}

/// One of the launcher's choices for larp's own settings files (the F1
/// menu's): the file's key, the value (as the file writes it) and the
/// `LARP_*` switch for the same thing, used when there is no file to write
/// yet.
struct ForMenu {
    key: &'static str,
    value: String,
    switch: &'static str,
    /// The switch's value for the same choice.
    switch_value: String,
    why: &'static str,
    /// Which of larp's files holds the key.
    file: MenuFile,
}

/// Larp's files of the F1 menu's choices, in each title's data folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuFile {
    /// `settings.ini`: the title's settings (under `[picture]`).
    Settings,
    /// `menu_style.ini` beside it: the menu's own choices, which larp takes
    /// at its start (`apps/larp` `run.rs` `menu_choices`: ray tracing, the
    /// display mode), plain `key = value` lines.
    Menu,
}

impl MenuFile {
    fn name(self) -> &'static str {
        match self {
            MenuFile::Settings => "settings.ini",
            MenuFile::Menu => "menu_style.ini",
        }
    }
}

/// Larp's switches for the launcher's choices `c`, what each came from (for
/// the run's output), and the choices the F1 menu can change in the game,
/// which go to larp's settings file ([`hand_to_menu`]) instead of fixing
/// them by a switch (a `LARP_*` variable wins over the file and greys the
/// menu's row out).
/// The `LARP_*` switches and menu values the next run passes for `c`, as
/// `NAME=value`, for the launcher's Play help (2026-12-07, plan UI-11); the
/// folders it is given are left out.
pub(super) fn passed(c: &Choices) -> Vec<String> {
    let none = PathBuf::new();
    // On an AMD card the switches larp's official AMD release starts with
    // (2026-12-11, [`amd_env`]).
    if c.maker == Maker::Amd {
        return amd_env(c, &none, &none, "")
            .0
            .into_iter()
            .filter(|(k, _)| !k.ends_with("_DIR") && !k.ends_with("_PATH"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
    }
    let larp = Larp { exe: none.clone(), shaders: none.clone(), official_amd: false };
    let (env, _, menu) = larp_env(c, &larp, &none, &none);
    env.into_iter()
        .filter(|(k, _)| !k.ends_with("_DIR") && !k.ends_with("_PATH") && k != "LARP_SHADER_REPLACE")
        .map(|(k, v)| format!("{k}={v}"))
        .chain(menu.iter().map(|m| format!("{}={}", m.switch, m.switch_value)))
        .collect()
}

fn larp_env(c: &Choices, larp: &Larp, home: &Path, fsr: &Path) -> (BTreeMap<String, String>, Vec<String>, Vec<ForMenu>) {
    let mut env = BTreeMap::new();
    let mut said = Vec::new();
    let mut menu = Vec::new();
    let mut set = |k: &str, v: String, why: &str| {
        said.push(format!("{k}={v} ({why})"));
        env.insert(k.to_owned(), v);
    };
    let mut to_menu = |key: &'static str, value: &str, switch: &'static str, why: &'static str| {
        menu.push(ForMenu { key, value: value.to_owned(), switch, switch_value: value.to_owned(), why, file: MenuFile::Settings });
    };
    let own = home.join("larp");
    set("LARP_CACHE_DIR", own.join("cache").to_string_lossy().into_owned(), "larp's own cache");
    set("LARP_DATA_DIR", own.join("data").to_string_lossy().into_owned(), "larp's own saves, first copied from Mudskipper's");
    set("LARP_SHADER_REPLACE", larp.shaders.to_string_lossy().into_owned(), "larp's replacement shaders");
    set("LARP_FSR_PATH", fsr.to_string_lossy().into_owned(), "FidelityFX 2.4.0, the launcher's copy");
    // One settings store for the launcher and both engines (plan UI-2,
    // 2026-12-07): with MUD_SETTINGS_STORE=1 larp keeps its settings there too.
    if mudskipper_menu::store::asked("MUD_SETTINGS_STORE") {
        set(STORE_SWITCH, "1".to_owned(), "the one settings store (MUD_SETTINGS_STORE)");
    }
    // The frame cap chosen in the launcher ([`frame_rate`]); LARP_FRAME_RATE
    // in Extra still sets one.
    let (rate, why) = frame_rate(&c.cap);
    to_menu("frame_rate", rate, "LARP_FRAME_RATE", why);
    if let Some(&(size, _)) = OUTPUTS.get(c.output_in_effect()).filter(|o| !o.0.is_empty()) {
        to_menu("resolution", size, "LARP_RESOLUTION", "the output chosen");
    }
    // DLSS, its frame generation and Reflex on an NVIDIA RTX card only
    // (Mudskipper(1), merged 2026-12-06): an older NVIDIA card, Intel's or an
    // AMD one by `MUD_ENGINE=larp` gets FSR and Reflex off.
    let rtx = c.maker == Maker::NvidiaRtx;
    // An AMD card (Home's Engine choice, 2026-12-10): FSR 4 or 3.1 as chosen,
    // FSR's frame generation (one frame to each of the game's), AMD Anti-Lag
    // 2 in Reflex's place.
    let amd = c.maker == Maker::Amd;
    let dlss = dlss_folder(c).filter(|_| rtx);
    // DLSS and its frame generation as a Series S too (2026-12-06, for 8 GB
    // cards: larp's guide runs them with its Series S mode; every profile
    // here renders below the output, which that mode needs). Mudskipper(1)
    // still left them out as a Series S; ours is kept.
    let upscales = c.fsr != 0;
    let by_dlss = upscales && c.uses_dlss() && dlss.is_some();
    if let Some(dir) = &dlss {
        set("LARP_DLSS_PATH", dir.to_string_lossy().into_owned(), "NVIDIA's DLSS models");
    }
    to_menu(
        "upscaler",
        if !upscales { "off" } else if by_dlss { "dlss" } else { "fsr" },
        "LARP_UPSCALER",
        if !upscales {
            "the game's own upscaler chosen"
        } else if by_dlss {
            "DLSS on an RTX card"
        } else if amd {
            "FSR on an AMD card"
        } else if !rtx {
            "FSR: not an NVIDIA RTX card"
        } else {
            "FSR: no DLSS models found"
        },
    );
    // FSR 4 or FSR 3.1 as chosen on an AMD card (2026-12-10): larp's F1 start
    // row of the same name, in its menu's file (`LARP_FSR_VERSION` where there
    // is none yet). FSR 4 where the card has it; the runtime's FSR 3.1 where
    // it does not (larp's `fsr.rs` says so in its log). Handed over with the
    // menu file's others, below.
    let fsr_version = (amd && upscales).then(|| {
        let version = if c.fsr4 { "4" } else { "3.1" };
        ForMenu {
            key: "fsr_version",
            value: version.to_owned(),
            switch: "LARP_FSR_VERSION",
            switch_value: version.to_owned(),
            why: "the FSR version chosen for the AMD card",
            file: MenuFile::Menu,
        }
    });
    if upscales {
        to_menu("upscaler_mode", upscaler_mode(c.fsr), "LARP_UPSCALER_SCALE", "the upscaler profile chosen");
    }
    // NVIDIA: DLSS frame generation, FSR's only where DLSS's model is not
    // there (the user's rule: DLSS-G on NVIDIA).
    let generates = c.framegen && upscales;
    to_menu(
        "frame_generation",
        if !generates {
            "off"
        } else if amd {
            // (FSR's frame generation makes one frame to each of the game's,
            // `larp_gpu::dlssfg::FSR_MOST`, 2026-12-10.)
            "2x"
        } else {
            match c.framegen_times {
                4.. => "4x",
                3 => "3x",
                _ => "2x",
            }
        },
        "LARP_FRAME_GENERATION",
        "frame generation chosen",
    );
    if generates {
        let has_dll = dlss.as_ref().is_some_and(|d| d.join("nvngx_dlssg.dll").is_file());
        // (An RTX 20 or 30 card has no DLSS frame generation, and larp does
        // not fall back to FSR's from a generator it was told to use
        // (`larp-gpu` `dlssfg.rs`): with the DLL there such a card made no
        // frames at all until 2026-12-10, the day's audit of stock larp
        // against ours. FSR's there.)
        let card_runs_it = this_card_runs_dlss_g();
        let dlss_g = has_dll && card_runs_it;
        to_menu(
            "frame_generator",
            if dlss_g { "dlss" } else { "fsr" },
            "LARP_FRAME_GENERATOR",
            if dlss_g {
                "DLSS frame generation"
            } else if amd {
                "FSR's on an AMD card"
            } else if !rtx {
                "FSR's: not an NVIDIA RTX card"
            } else if has_dll {
                "FSR's: an RTX 20 or 30 card has no DLSS frame generation"
            } else {
                "FSR's: no nvngx_dlssg.dll"
            },
        );
    }
    // Reflex as chosen on an RTX card (Off, On, On + Boost: a row of its own
    // since 2026-12-08; it was always On); off on any other.
    let reflex = REFLEX[c.reflex.min(REFLEX.len() - 1)].0;
    to_menu("reflex", if rtx { reflex } else { "off" }, "LARP_REFLEX", if rtx { "NVIDIA Reflex as chosen" } else { "Reflex: not an NVIDIA RTX card" });
    // AMD Anti-Lag 2 as chosen on an AMD card (2026-12-10): larp's F1 row of
    // the same name (`larp_gpu::antilag`), which stands aside while frame
    // generation runs.
    if amd {
        to_menu("antilag2", ANTILAG[usize::from(c.antilag)].0, "LARP_ANTILAG2", "AMD Anti-Lag 2 as chosen");
    }
    // Sharpening of the upscaled picture: larp's F1 Picture row, by the
    // same names ("off", "0.1" to "1"). (Mudskipper(1), merged 2026-12-06.)
    let sharpen = SHARPEN[c.sharpen.min(SHARPEN.len() - 1)].0;
    to_menu("upscaler_sharpening", if sharpen == "0" { "off" } else { sharpen }, "LARP_SHARPENING", "the sharpening chosen");
    // The game-graphics preset (Low, Medium, Console, High): larp's F1
    // menu's own preset of the title's quality levels. (Mudskipper(1).)
    to_menu("graphics_preset", GRAPHICS[c.graphics.min(GRAPHICS.len() - 1)].0, "LARP_GRAPHICS_PRESET", "the game-graphics preset chosen");
    // A card of under 10.5 GB (an RTX 4060 of 8 GB with an i7-13700KF and
    // 32 GB, 2026-12-06; the user: account for less card memory with
    // optimisations, not presets): ray tracing off unless chosen, so no
    // structures and no 512 MB pool of positions on the card (`LARP_RT=off`:
    // every ray misses). The title's streamed memory is lowered on the
    // command line ([`stream_budget`]).
    // Ray tracing by the launcher's level since 2026-12-06 (the user: "rt
    // profiles so like low medium high"): Off is larp's `LARP_RT=off` on any
    // card (an unsaved choice is Off below 10.5 GB and High above, as
    // `Choices::read` has it, so a large card keeps the rays it had); Low
    // and Medium set the game's own ray tracing settings in larp's settings
    // file ([`rt_settings`]), High puts the console's own back.
    // On and Off go to larp's menu file since the Mudskipper(1) merge
    // (2026-12-06; larp's `menu_choices` takes `ray_tracing = 0` as
    // `LARP_RT=off` at its start), so the F1 menu's row can change it in the
    // game; with no title folder yet it is `LARP_RT` for the run, as before.
    let rt_off_why = if small_card_mb().is_some() {
        "Ray tracing Off (a card under 10.5 GB: it does not fit beside the textures)"
    } else {
        "Ray tracing Off chosen"
    };
    // (An AMD card's FSR version, above.)
    menu.extend(fsr_version);
    menu.push(ForMenu {
        key: "ray_tracing",
        value: if c.ray_tracing { "1" } else { "0" }.to_owned(),
        switch: "LARP_RT",
        switch_value: if c.ray_tracing { "hardware" } else { "off" }.to_owned(),
        why: if c.ray_tracing { "the Ray tracing level chosen" } else { rt_off_why },
        file: MenuFile::Menu,
    });
    if c.ray_tracing {
        for (key, value) in rt_settings(c.rt_level) {
            // On an NVIDIA RTX card the sun's and local lights' ray-traced
            // shadows stay at the console's own low whatever the level
            // (2026-12-08, the user's screenshots: square blocks along every
            // shadow edge, sunlit floor and body, at medium and at high; the
            // shadow-cascade fix loaded and the screen-space and soft shadow
            // settings changed nothing). Larp's guide's fix for "coarse
            // square shadow blocks on sunlit surfaces" on NVIDIA and for
            // blocky shadows above 1080p: both at low ([`NVIDIA_RT_SHADOWS`]).
            // Cheaper too: the frame rate the user also asked for. The level
            // still sets moving objects' and distant lights' shadows, and the
            // game's F1 menu can raise them after.
            let (value, why) = match NVIDIA_RT_SHADOWS.iter().find(|&&(k, _)| k == key) {
                Some(&(_, low)) if c.maker == Maker::NvidiaRtx => (low, "larp's fix for blocky shadows on NVIDIA: the console's own"),
                _ => (value, "the Ray tracing level chosen"),
            };
            menu.push(ForMenu {
                key,
                value: value.to_owned(),
                switch: "",
                switch_value: String::new(),
                why,
                file: MenuFile::Settings,
            });
        }
    }
    // The sun's shadows on an NVIDIA card (2026-12-08, the user: "all shadows
    // were blocky like it was pretty bad, had the issue earlier but it fixed
    // itself"): larp's own documented workaround for coarse square shadow
    // blocks on sunlit surfaces on NVIDIA cards (its troubleshooting guide,
    // upstream #1003), [`SUN_SHADOW_FIX`]. The run's log showed every other
    // cause it lists already ruled out: the shadow-cascade fix loaded (its
    // `-Od` variant on this driver), ray-traced shadows at high, no pipeline
    // left to make. Written once as the launcher's choice; the game's F1
    // menu can change them after, as for the rest.
    if c.maker == Maker::NvidiaRtx {
        for (key, value) in SUN_SHADOW_FIX {
            menu.push(ForMenu {
                key,
                value: value.to_owned(),
                switch: "",
                switch_value: String::new(),
                why: "larp's fix for blocky sun shadows on NVIDIA",
                file: MenuFile::Settings,
            });
        }
    }
    // Darner's scrub of the acid-green specks stale light probes leave on the
    // edges of leaves and hair (2026-12-08, the user's screenshots at sunset
    // with ray tracing on: "fix this green shit"). Larp's own switch, off by
    // default there; on for every larp run here, with rays on too since
    // larp's scrub pass of that day (`larp-gpu` `light::scrub_after`).
    // `LARP_LIGHT_AMBIENT_CHROMA_SCRUB=0` in Extra turns it off.
    set("LARP_LIGHT_AMBIENT_CHROMA_SCRUB", "1".to_owned(), "Darner's scrub of the green specks on leaves and hair");
    // The window, which larp takes at its start from its menu's own file
    // (each with its switch's own words). (Mudskipper(1).)
    let window = if c.borderless { "borderless" } else { "windowed" };
    menu.push(ForMenu {
        key: "display_mode",
        value: window.to_owned(),
        switch: "LARP_DISPLAY_MODE",
        switch_value: window.to_owned(),
        why: if c.borderless { "borderless full screen chosen" } else { "a window chosen" },
        file: MenuFile::Menu,
    });
    // The performance panel from the start, larp's own HUD-tab start row
    // (`perf_overlay`: 0, mini or 1; `LARP_PERF_OVERLAY`). A launcher row
    // since 2026-12-08; Off unless chosen. F3 or F9 shows it in the game.
    let (_, panel, _) = PERF_OVERLAY[c.perf_overlay.min(PERF_OVERLAY.len() - 1)];
    menu.push(ForMenu {
        key: "perf_overlay",
        value: panel.to_owned(),
        switch: "LARP_PERF_OVERLAY",
        switch_value: panel.to_owned(),
        why: "the performance overlay chosen",
        file: MenuFile::Menu,
    });
    // (HDR is no longer handed to larp: Round 5 R5-5, 2026-12-07. Its lines
    // in larp's files are dropped, [`hand_to_menu`].)
    // The upscaler mode's switch takes the render share itself.
    for m in menu.iter_mut().filter(|m| m.key == "upscaler_mode") {
        m.switch_value = format!("{:.3}", PROFILE_SCALES[c.fsr.min(PROFILE_SCALES.len() - 1)]);
    }
    // (Larp's small-card protection, `LARP_SMALL_CARD=1` on a card of 10 GB
    // or less unless `MUD_LARP_SMALL_CARD=0`, and the RAM tier's settings,
    // `MUD_RAM_TIER=1` on 16 GB of memory or less, are no longer handed to
    // larp since 2026-12-08, the user's word: "remove the card safety feature
    // and the tier system, looks like it might starve game and ruin
    // textures". A friend's RTX 3060 Ti of 8 GB showed every texture flat;
    // the protection's 2 GB texture level pool and its 5 GB of the card
    // counted on held the textures down. Typed in Extra, they still go.)
    for (k, v) in typed(&c.extra) {
        set(&k, v, "typed in the launcher");
    }
    // A switch typed in the launcher wins, as before.
    menu.retain(|m| !env.contains_key(m.switch));
    (env, said, menu)
}

/// The switches larp's official AMD release starts with (2026-12-11), as its
/// own `bin\launch.ps1` sets them, and what each came from: its cache and data
/// folders (`own`), its frame-rate cap from `options.ini` (30, 40 or 60; 60
/// where the launcher's cap is another), its FSR files (`fsr` beside its
/// program), DualSense triggers, prompts that follow the last device and its
/// trainer. `LARP_FSR_FG_VERSION=3.1` on an RX 9000 card (`card` is the card's
/// name): its own `options.ini` says "If frame generation loses the card or
/// misbehaves on an RX 9000 card, try 3.1", and the tester's RX 9070 XT lost
/// the device 1.2 s after FSR 4.0's frame generation began (MiniXS and
/// larp-amd pin 3.1 there for the same hang). `LARP_*` typed in Extra last, as
/// its `user.env`.
/// `fsr` is the FSR folder: larp's own beside its program where there is one,
/// else the launcher's ([`amd_fsr`]).
fn amd_env(c: &Choices, own: &Path, fsr: &Path, card: &str) -> (BTreeMap<String, String>, Vec<String>) {
    let mut env = BTreeMap::new();
    let mut said = Vec::new();
    let mut set = |k: &str, v: String, why: &str| {
        said.push(format!("{k}={v} ({why})"));
        env.insert(k.to_owned(), v);
    };
    set("LARP_CACHE_DIR", own.join("cache").display().to_string(), "its shader and pipeline cache");
    set("LARP_DATA_DIR", own.join("data").display().to_string(), "its saves and settings");
    let rate = match frame_rate(&c.cap).0 {
        r @ ("30" | "40") => r,
        // (20, from Larp+'s F1 since 2026-12-11: its nearest, 30.)
        "20" => "30",
        _ => "60",
    };
    set("LARP_FRAME_RATE", rate.to_owned(), "its options.ini: 30, 40 or 60");
    set("LARP_FSR_PATH", fsr.display().to_string(), "AMD's FSR files, the same as its package's");
    set("LARP_DS_TRIGGERS", "1".to_owned(), "as its launch.ps1");
    set("LARP_PROMPTS", "auto".to_owned(), "as its launch.ps1");
    set("LARP_TRAINER", "1".to_owned(), "as its launch.ps1");
    if rx9000(card) {
        set("LARP_FSR_FG_VERSION", "3.1".to_owned(), "an RX 9000 card: its options.ini's advice for frame generation that loses the card");
    }
    for (k, v) in typed(&c.extra) {
        set(&k, v, "typed in the launcher");
    }
    (env, said)
}

/// The FSR folder larp's official AMD release is given (2026-12-11): its own
/// `fsr` beside its program where it has one (a whole package named by
/// `MUD_LARP_AMD_EXE`), else the launcher's FidelityFX files, which are the
/// same files (version 2.4.0, byte for byte), so the exe carries them once.
fn amd_fsr(larp: &Larp, home: &Path) -> Result<PathBuf> {
    let own = larp.exe.parent().map(|d| d.join("fsr")).filter(|d| d.join("amd_fidelityfx_upscaler_dx12.dll").is_file());
    match own {
        Some(dir) => Ok(dir),
        None => super::fidelityfx(home),
    }
}

/// The F1 menu's values Larp+ for AMD reads, of the launcher's choices
/// (2026-12-11): NVIDIA's ([`larp_env`]) less what that build has no row for
/// (Reflex, ray tracing's rows: its port left them out, `amd/larp-port-notes.md`),
/// with the frame cap at one of its rows (30, 40, 60, 120 or 240: 90 is
/// 60, 144 is 120, uncapped 240).
const AMD_MENU_KEYS: [&str; 12] = [
    "frame_rate",
    "resolution",
    "upscaler",
    "upscaler_mode",
    "frame_generation",
    "frame_generator",
    "antilag2",
    "upscaler_sharpening",
    "graphics_preset",
    "fsr_version",
    "display_mode",
    "perf_overlay",
];

fn amd_menu(c: &Choices, larp: &Larp, home: &Path, fsr: &Path) -> Vec<ForMenu> {
    let (_, _, menu) = larp_env(c, larp, home, fsr);
    menu.into_iter()
        .filter(|m| AMD_MENU_KEYS.contains(&m.key))
        .map(|mut m| {
            if m.key == "frame_rate" {
                let rate = match m.value.as_str() {
                    r @ ("30" | "40" | "60" | "120") => r.to_owned(),
                    // (20, from NVIDIA's F1 list since 2026-12-11: this
                    // build's lowest, 30.)
                    "20" => "30".to_owned(),
                    "90" => "60".to_owned(),
                    "144" => "120".to_owned(),
                    _ => "240".to_owned(),
                };
                m.switch_value.clone_from(&rate);
                m.value = rate;
            }
            m
        })
        .collect()
}

/// Whether the card named `card` is an AMD RX 9000 one (RDNA 4), by its name
/// ("AMD Radeon RX 9070 XT"; 2026-12-11).
fn rx9000(card: &str) -> bool {
    let upper = card.to_ascii_uppercase();
    upper.split("RX ").skip(1).any(|rest| rest.starts_with('9') && rest[1..].starts_with(|c: char| c.is_ascii_digit()))
}

/// Plays the game with larp's official AMD release (2026-12-11): as its own
/// `bin\launch.ps1` does (`run <game> --execute`, `--console series-s` for a
/// Series S, `-- -skipToIIS` where the intro is skipped), with [`amd_env`]'s
/// switches only, in its own folder `home\larp-amd` with Mudskipper's saves
/// copied in on its first start. Its pipelines compiled first in the
/// launcher's preload passes since 2026-12-11 where many are left (below), no
/// menu files of our NVIDIA build and none of its switches. Its exit code.
fn play_amd(larp: &Larp, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    let own = larp.own(home);
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let seeded = seed_saves(c, home, &own.join("data"));
    let (env, said, handed) = amd_switches(larp, c, home, &own)?;
    let mut out = std::fs::File::create(log_path)?;
    let _console = super::console::follow(log_path);
    writeln!(out, "{}", super::window::found().line)?;
    let build = larp.exe.parent().and_then(|d| std::fs::read_to_string(d.join("BUILD.txt")).ok()).and_then(|t| t.lines().next().map(str::to_owned));
    writeln!(out, "engine         Larp+ on an AMD card: larp's official AMD release, {}: {}", build.as_deref().unwrap_or("its build line not found"), larp.exe.display())?;
    // Built from its source with our menus added, where it was (2026-12-11,
    // `build.rs`'s `larp_amd_pack`).
    if let Some(note) = larp.exe.parent().and_then(|d| std::fs::read_to_string(d.join("LARP-PLUS.txt")).ok()) {
        writeln!(out, "engine         {}", note.trim())?;
    }
    for line in &said {
        writeln!(out, "larp switch    {line}")?;
    }
    for line in &seeded {
        writeln!(out, "saves          copied from Mudskipper's for larp's first start: {line}")?;
    }
    for line in &handed {
        writeln!(out, "larp menu      {line}")?;
    }
    // The pipelines compiled first in the launcher, in passes of its preload
    // mode, with the bar, CANCEL and PLAY NOW, as on NVIDIA (2026-12-11, the
    // user's note: "on larp+ for amd the compiling pipelines, do it in
    // launcher like nvidia does"; [`preload`]). Only where the compile-before-
    // play question would ask (`compile::ASK_FROM` or more to make): with
    // fewer, or "Always compile pipelines before playing" off (PLAY_NOW,
    // `window::go`), the game makes them at its menu as before.
    if to_compile(larp, c, home) >= super::compile::ASK_FROM {
        let prepared = preload(larp, c, game, &own, &env, &mut out, window);
        super::window::progress(window, None);
        // (Its game has no play-while-compiling switch: what is left is made
        // at its menu, as always.)
        MADE_IN_GAME.store(false, std::sync::atomic::Ordering::Release);
        if !prepared? {
            return Ok(super::CANCELLED_CODE);
        }
    }
    super::window::status(window, "The game ...");
    let mut cmd = amd_command(larp, c, game, &own, &env);
    cmd.stdout(out.try_clone()?).stderr(out);
    let mut child = cmd.spawn().with_context(|| format!("larp could not be started ({})", larp.exe.display()))?;
    super::window::playing(window);
    Ok(child.wait()?.code().unwrap_or(-1) as u32)
}

/// Larp's official AMD release's switches for a start in `own` and what was
/// said of them: [`amd_env`]'s, and the launcher's choices handed to Larp+ for
/// AMD's F1 menu. Taken out of [`play_amd`] 2026-12-11 for the launcher's
/// warm too ([`warm`]; the user's note: "on larp+ for amd the compiling
/// pipelines, do it in launcher like nvidia does"); unchanged.
#[allow(clippy::type_complexity)]
fn amd_switches(larp: &Larp, c: &Choices, home: &Path, own: &Path) -> Result<(BTreeMap<String, String>, Vec<String>, Vec<String>)> {
    let card = mudskipper_hle::maker::pc().card.as_ref().map(|(_, name, _)| name.clone()).unwrap_or_default();
    let fsr = amd_fsr(larp, home)?;
    let (mut env, said) = amd_env(c, own, &fsr, &card);
    // Larp+ for AMD (built with our F1, F3 and F11 menus, `build.rs`'s
    // `larp_amd_pack`, 2026-12-11): the launcher's choices go to its F1 menu
    // as on NVIDIA ([`amd_menu`], [`hand_to_menu`]), so the menu can change
    // them in the game. The frame cap then too, not as a switch (a switch
    // greys the menu's row out), unless typed in Extra.
    let ours = larp.exe.parent().is_some_and(|d| d.join("LARP-PLUS.txt").is_file());
    let handed = if ours {
        if !typed(&c.extra).contains_key("LARP_FRAME_RATE") {
            env.remove("LARP_FRAME_RATE");
        }
        if mudskipper_menu::store::asked("MUD_SETTINGS_STORE") {
            env.insert(STORE_SWITCH.to_owned(), "1".to_owned());
        }
        hand_to_menu(own, &amd_menu(c, larp, home, &fsr), &mut env)
    } else {
        Vec::new()
    };
    Ok((env, said, handed))
}

/// Larp's official AMD release on `game` with the run's switches `env`, in its
/// own folder `own`, without a console, as its `bin\launch.ps1` starts it
/// ([`play_amd`]). Taken out of `play_amd` 2026-12-11 for its preload passes
/// too ([`preload`]; the user's note: "on larp+ for amd the compiling
/// pipelines, do it in launcher like nvidia does"); unchanged.
fn amd_command(larp: &Larp, c: &Choices, game: &Path, own: &Path, env: &BTreeMap<String, String>) -> Command {
    let mut cmd = Command::new(&larp.exe);
    cmd.arg("run").arg(game).arg("--execute");
    if c.series_s {
        cmd.args(["--console", "series-s"]);
    }
    cmd.arg("--");
    if super::choices::skip_intro(c) {
        cmd.arg("-skipToIIS");
    }
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if !(upper.starts_with("LARP_") || upper.starts_with("MUD_") || mudskipper_core::names::is_old(&upper)) {
            cmd.env(k, v);
        }
    }
    cmd.envs(env);
    cmd.current_dir(own);
    cmd.stdin(Stdio::null()).creation_flags(super::CREATE_NO_WINDOW);
    cmd
}

/// The game's own ray tracing settings for a level of `RT_LEVELS` above Off
/// (2026-12-06): Low, the sun's and local lights' ray-traced shadows at the
/// game's low and no rays for distant lights or moving objects; Medium,
/// both at medium with moving objects; High, both at high with moving
/// objects. The keys are larp's settings file's (its "untested" section:
/// larp writes them where the game reads them, while it runs).
///
/// (High was `default`, the game's own value, until 2026-12-08: on the
/// console graphics that is the sun's and local lights' shadows at low,
/// lower than Medium, so High gave the blockiest shadows ("rt_directional_
/// shadows medium (the title's low)" in the run's log). The user: "blocky
/// shadows is from the medium ray tracing setting so set to high". Distant
/// lights stay off, the console's own, for the frame rate.)
/// Larp's workaround for blocky sun shadows on NVIDIA cards, from its
/// troubleshooting guide (upstream #1003, 2026-12-06): the sun's screen-space
/// shadows off and soft shadows at low (2026-12-08, the user's blocky
/// shadows). Its third step, ray-traced sun shadows at low, is left to the
/// launcher's Ray tracing level: the user chose High.
const SUN_SHADOW_FIX: [(&str, &str); 2] = [("directional_screen_space_shadow_quality", "0"), ("shadow_soft_shadows", "low")];

/// The ray-traced shadows an NVIDIA RTX card keeps at the console's own low
/// at any Ray tracing level (2026-12-08): above it they are drawn in square
/// blocks on NVIDIA (the user's screenshots at medium and high). The third
/// step of larp's fix above, and its first for blocky shadows above 1080p.
/// It replaces, on NVIDIA, the user's earlier "set to high" (2026-12-08,
/// given while the blocks were taken to come from Medium).
const NVIDIA_RT_SHADOWS: [(&str, &str); 2] = [("rt_directional_shadows", "low"), ("rt_local_shadows", "low")];

fn rt_settings(level: usize) -> [(&'static str, &'static str); 4] {
    match level {
        1 => [("rt_directional_shadows", "low"), ("rt_local_shadows", "low"), ("rt_lod_light_shadows", "off"), ("rt_dynamic_shadows", "off")],
        2 => [
            ("rt_directional_shadows", "medium"),
            ("rt_local_shadows", "medium"),
            ("rt_lod_light_shadows", "off"),
            ("rt_dynamic_shadows", "on"),
        ],
        _ => [
            ("rt_directional_shadows", "high"),
            ("rt_local_shadows", "high"),
            ("rt_lod_light_shadows", "off"),
            ("rt_dynamic_shadows", "on"),
        ],
    }
}

/// The card the game runs on in MB when it has under 10.5 GB (10,752 MB,
/// the launcher's line for a small card), else `None`.
fn small_card_mb() -> Option<u64> {
    mudskipper_hle::maker::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20).filter(|&mb| mb < 10_752)
}

// (`stream_budget`, the title's streamed memory lowered on the command line
// on a card under 10.5 GB to what the memory plan found, 1.5 to 2.5 GB, and
// `MUD_LARP_STREAM_BUDGET`; `small_card`, `small_ram` and
// `small_card_asked`: taken out 2026-12-08 with the card safety feature
// and the tier system, at the user's word. The game streams by its own
// budget on every card; larp's own `stream_budget` option still sets one.)

/// What the launcher last wrote into larp's settings files, in larp's own
/// folder (`key = value` lines).
const MENU_MARK: &str = "launcher-wrote-settings.txt";

/// Larp's twin of `MUD_SETTINGS_STORE`: its two settings files kept in the
/// one settings store (plan UI-2, 2026-12-07; off by default).
const STORE_SWITCH: &str = "LARP_SETTINGS_STORE";

/// Hands the launcher's choices `menu` to larp's settings file of each
/// title in `own\data` (`<title id>\settings.ini`, what the F1 menu shows
/// and changes): a value is written only when the launcher's choice differs
/// from what it wrote last time ([`MENU_MARK`]), so a change made in the game's
/// F1 menu stays until the launcher's own choice changes. With no title
/// folder yet, they become switches for this run (`env`). What was done.
fn hand_to_menu(own: &Path, menu: &[ForMenu], env: &mut BTreeMap<String, String>) -> Vec<String> {
    let files: Vec<PathBuf> = std::fs::read_dir(own.join("data"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().join("settings.ini"))
        .collect();
    let mut said = Vec::new();
    // With the one settings store (LARP_SETTINGS_STORE=1, which the launcher
    // passes on with MUD_SETTINGS_STORE=1; plan UI-2, 2026-12-07), larp's
    // two files are the store's `[larp]` and `[larp-menu]` parts.
    let store = env
        .get(STORE_SWITCH)
        .map_or_else(|| mudskipper_menu::store::asked(STORE_SWITCH), |v| v.trim() == "1")
        .then(mudskipper_menu::store::Store::in_user_dir)
        .flatten();
    let stored = store.as_ref().is_some_and(|s| !s.read_or_take(mudskipper_menu::store::LARP, &files).is_empty());
    if files.is_empty() && !stored {
        for m in menu {
            // A setting of the game's own (ray tracing's levels) has no
            // switch: it is written once the file is there (2026-12-06).
            if m.switch.is_empty() {
                said.push(format!("{} = {} at the next start (larp writes its settings file this run)", m.key, m.value));
                continue;
            }
            env.insert(m.switch.to_owned(), m.switch_value.clone());
            said.push(format!("{}={} ({}; no settings file yet, a switch this run)", m.switch, m.switch_value, m.why));
        }
        return said;
    }
    let mark = own.join(MENU_MARK);
    let mut last: BTreeMap<String, String> = std::fs::read_to_string(&mark)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    for m in menu {
        if last.get(m.key) == Some(&m.value) {
            said.push(format!("{} kept as the game's F1 menu has it (the launcher's choice, {}, is unchanged)", m.key, m.value));
            continue;
        }
        if let Some(store) = &store {
            use mudskipper_menu::store::{LARP, LARP_MENU};
            let ns = match m.file {
                MenuFile::Settings => LARP,
                MenuFile::Menu => LARP_MENU,
            };
            let old: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(m.file.name())).collect();
            let text = store.read_or_take(ns, &old);
            let new = match m.file {
                MenuFile::Settings => set_ini(&text, m.key, &m.value),
                MenuFile::Menu => set_line(&text, m.key, &m.value),
            };
            if let Err(e) = store.write(ns, &new) {
                said.push(format!("{} not written to {} ({e})", m.key, store.path().display()));
            }
            said.push(format!("{} = {} ({}) written to the settings store's [{ns}]", m.key, m.value, m.why));
            last.insert(m.key.to_owned(), m.value.clone());
            continue;
        }
        for settings in &files {
            let file = settings.with_file_name(m.file.name());
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let new = match m.file {
                MenuFile::Settings => set_ini(&text, m.key, &m.value),
                MenuFile::Menu => set_line(&text, m.key, &m.value),
            };
            if let Err(e) = std::fs::write(&file, new) {
                said.push(format!("{} not written to {} ({e})", m.key, file.display()));
            }
        }
        said.push(format!("{} = {} ({}) written to larp's {}", m.key, m.value, m.why, m.file.name()));
        last.insert(m.key.to_owned(), m.value.clone());
    }
    // HDR removed as an option (Round 5 R5-5, 2026-12-07): the lines an
    // earlier launcher or larp's F1 left are dropped, so larp starts in SDR.
    for (file, key) in LARP_HDR_KEYS {
        last.remove(key);
        if let Some(store) = &store {
            use mudskipper_menu::store::{LARP, LARP_MENU};
            let ns = match file {
                MenuFile::Settings => LARP,
                MenuFile::Menu => LARP_MENU,
            };
            let old: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(file.name())).collect();
            if let Some(new) = without_key(&store.read_or_take(ns, &old), key) {
                match store.write(ns, &new) {
                    Ok(()) => said.push(format!("{key} dropped from the settings store's [{ns}] (HDR is no option)")),
                    Err(e) => said.push(format!("{key} not dropped from {} ({e})", store.path().display())),
                }
            }
            continue;
        }
        for settings in &files {
            let path = settings.with_file_name(file.name());
            let Some(new) = std::fs::read_to_string(&path).ok().and_then(|t| without_key(&t, key)) else { continue };
            match std::fs::write(&path, new) {
                Ok(()) => said.push(format!("{key} dropped from larp's {} (HDR is no option)", file.name())),
                Err(e) => said.push(format!("{key} not dropped from {} ({e})", path.display())),
            }
        }
    }
    let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
    if let Err(e) = std::fs::write(&mark, text) {
        said.push(format!("{} not written ({e})", mark.display()));
    }
    said
}

/// Larp's lines HDR left, by file (Round 5 R5-5, 2026-12-07): its F1
/// Picture row and its paper white start row.
const LARP_HDR_KEYS: [(MenuFile, &str); 2] = [(MenuFile::Settings, "hdr"), (MenuFile::Menu, "hdr_paper_white")];

/// `text` (larp's settings or menu file) without `key`'s lines, if it had
/// one; its other lines, line ends included, as they are (R5-5, 2026-12-07).
fn without_key(text: &str, key: &str) -> Option<String> {
    let is_key = |l: &str| {
        let body = l.split([';', '#']).next().unwrap_or("");
        body.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines.iter().any(|l| is_key(l)).then(|| lines.into_iter().filter(|l| !is_key(l)).collect())
}

/// `text` (larp's menu file: `key = value` lines, as larp writes them) with
/// `key = value`: the key's line replaced where it is, else added.
fn set_line(text: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key)))
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    lines.push(format!("{key} = {value}"));
    lines.sort();
    lines.iter().map(|l| format!("{l}\n")).collect()
}

/// `text` (an ini file) with `key = value`: the key's line replaced where it
/// is, else added under `[picture]` (larp's section of these keys), the
/// section added if missing.
fn set_ini(text: &str, key: &str, value: &str) -> String {
    let line = format!("{key} = {value}");
    let is_key = |l: &str| {
        let body = l.split([';', '#']).next().unwrap_or("");
        body.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if let Some(at) = lines.iter().position(|l| is_key(l)) {
        lines[at] = line;
    } else if let Some(at) = lines.iter().position(|l| l.trim().eq_ignore_ascii_case("[picture]")) {
        lines.insert(at + 1, line);
    } else {
        lines.push("[picture]".to_owned());
        lines.push(line);
    }
    lines.join("\r\n") + "\r\n"
}

// ---- Recommended settings for lower-end PCs (2026-12-11) ----------------
//
// The PC Checks page's "Recommended settings for lower-end PCs"
// (`super::recommend`) asks larp's own `recommend --json` for the proposal
// of larp's table (larp's, built from the LarpCity community's
// settings-by-spec reports: `nvidia/larp/docs/recommended-settings.md`), so
// it is exactly larp's logic. What the launcher itself writes at every
// start is given to it as `--now`; what the player applies goes into the
// launcher's own choices where the launcher owns the setting, and into
// larp's files where larp's own apply would put it.

/// The keys larp's table proposes that the launcher's own choices write at
/// every start ([`larp_env`]'s `ForMenu`): the next start has the
/// launcher's value for them, so it is their value now (2026-12-11). The
/// console is the launcher's too (`--console series-s`, [`command`]).
pub(super) const RECOMMEND_OWN: [&str; 3] = ["resolution", "upscaler_mode", "frame_generation"];

/// Each title's `settings.ini` in larp's data folder `own\data` (the files
/// [`hand_to_menu`] writes; 2026-12-11).
fn title_settings(own: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(own.join("data"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().join("settings.ini"))
        .collect()
}

/// What the launcher wrote last into larp's files ([`MENU_MARK`]), by key
/// (read as [`hand_to_menu`] reads it; 2026-12-11).
fn written_last(own: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(own.join(MENU_MARK))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// The launcher's choices and the game's F1 menu as one setting each where
/// larp plays (2026-12-11, the user: "the frame cap in nvidia launcher needs
/// to behave same as f1 menu frame cap as right now f1 superseeds launcher,
/// needs to be on same switch"; then, the same evening, "the fps cap in the f1
/// menu doesnt work needs to be same switch as launcher": F1 had turned frame
/// generation off while the launcher still showed 2x, so the game ran at about
/// 33 frames a second where a cap of 60 had made 60 with 2x before). Before, a
/// choice changed in F1 stayed in the game while the launcher kept showing its
/// own, and choosing that same value again in the launcher changed nothing.
/// Now, when the launcher reads its choices (at its start and when a run is
/// over, before its window can be used), each of [`FOLLOWED`] that F1 changed
/// since the launcher last wrote it ([`MENU_MARK`]) becomes the launcher's
/// choice where the launcher can hold it (it would hand the same value on
/// again: [`handed`]), and the mark is set to it. So the launcher shows what
/// the game plays, and a choice changed in the launcher differs from the mark
/// and is written ([`hand_to_menu`]). Both Larp+ builds (NVIDIA's in
/// `home\larp`, Larp+ for AMD's in `home\larp-amd`). Mudskipper's own engine
/// already shares its F1's (read back by `Choices::read`). Whether anything
/// changed.
pub(super) fn follow_menu(c: &mut Choices, home: &Path) -> bool {
    if !chosen(c) {
        return false;
    }
    let own = home.join(if c.maker == Maker::Amd { "larp-amd" } else { "larp" });
    let mut last = written_last(&own);
    if last.is_empty() {
        // Nothing written yet: the launcher's choices go to the game at the
        // next start, as before.
        return false;
    }
    let files = title_settings(&own);
    let store = store_for(c);
    // A file's text: the settings store's part, else the title's file F1
    // wrote last (one per title folder).
    let text = |file: MenuFile| -> String {
        let paths: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(file.name())).collect();
        if let Some(store) = &store {
            use mudskipper_menu::store::{LARP, LARP_MENU};
            return store.read_or_take(if file == MenuFile::Settings { LARP } else { LARP_MENU }, &paths);
        }
        paths
            .iter()
            .filter_map(|f| Some((std::fs::metadata(f).and_then(|m| m.modified()).ok()?, f)))
            .max_by_key(|(when, _)| *when)
            .and_then(|(_, f)| std::fs::read_to_string(f).ok())
            .unwrap_or_default()
    };
    let (settings, menu) = (text(MenuFile::Settings), text(MenuFile::Menu));
    let mut followed = false;
    // The upscaler turned back on in F1: its mode as F1 has it, changed or
    // not (the launcher had none while it was off).
    let mut with_it = false;
    for &(key, file) in &FOLLOWED {
        let now = ini_value(if file == MenuFile::Settings { &settings } else { &menu }, key);
        let (Some(now), Some(wrote)) = (now, last.get(key).cloned()) else {
            continue;
        };
        if same_value(key, &now, &wrote, c.maker) && !(with_it && key == "upscaler_mode") {
            continue;
        }
        let mut next = c.clone();
        if adopt(&mut next, key, &now) && handed(&next, home, key).is_some_and(|v| same_value(key, &v, &now, c.maker)) {
            tracing::info!(key, menu = %now, launcher = %wrote, "changed in the game's F1 menu: the launcher's choice follows");
            with_it |= key == "upscaler" && c.fsr == 0 && next.fsr != 0;
            *c = next;
            last.insert(key.to_owned(), now);
            followed = true;
        }
    }
    if followed {
        let mark = own.join(MENU_MARK);
        // (As [`hand_to_menu`] writes it.)
        let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
        if let Err(e) = std::fs::write(&mark, text) {
            tracing::warn!("{} not written ({e})", mark.display());
        }
    }
    followed
}

/// The choices the launcher and larp's F1 menu share, followed back from F1
/// ([`follow_menu`], 2026-12-11), by the key and file larp keeps each in.
/// In this order: the upscaler before its mode, and both before frame
/// generation, which needs one.
const FOLLOWED: [(&str, MenuFile); 13] = [
    ("resolution", MenuFile::Settings),
    ("upscaler", MenuFile::Settings),
    ("upscaler_mode", MenuFile::Settings),
    ("upscaler_sharpening", MenuFile::Settings),
    ("frame_generation", MenuFile::Settings),
    ("frame_rate", MenuFile::Settings),
    ("reflex", MenuFile::Settings),
    ("antilag2", MenuFile::Settings),
    ("graphics_preset", MenuFile::Settings),
    ("fsr_version", MenuFile::Menu),
    ("ray_tracing", MenuFile::Menu),
    ("display_mode", MenuFile::Menu),
    ("perf_overlay", MenuFile::Menu),
];

/// Whether F1's value `a` and `b` of `key` are the same choice (2026-12-11,
/// [`follow_menu`]): caps by their rate ([`cap_of_rate`]), the rest by word.
fn same_value(key: &str, a: &str, b: &str, maker: Maker) -> bool {
    if key == "frame_rate" {
        return cap_of_rate(a, maker) == cap_of_rate(b, maker);
    }
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The launcher's choices `c` changed to larp's F1 value `v` of `key`
/// (2026-12-11, [`follow_menu`]); false for a value the launcher has no
/// choice for. [`follow_menu`] then checks that the launcher would hand the
/// same value on ([`handed`]) before it keeps the change.
fn adopt(c: &mut Choices, key: &str, v: &str) -> bool {
    let v = v.trim();
    let is = |k: &str| k.eq_ignore_ascii_case(v);
    match key {
        "resolution" => OUTPUTS.iter().position(|o| !o.0.is_empty() && is(o.0)).map(|at| c.output = at).is_some(),
        "upscaler" => match v.to_ascii_lowercase().as_str() {
            "off" => {
                c.fsr = 0;
                true
            }
            word @ ("dlss" | "fsr") => {
                c.dlss = word == "dlss";
                // (Its mode follows, next: quality until then.)
                if c.fsr == 0 {
                    c.fsr = 1;
                }
                true
            }
            _ => false,
        },
        // (Only with the upscaler on: a mode left in F1's file with it off
        // does not turn it back on.)
        "upscaler_mode" if c.fsr != 0 => (1..PROFILE_SCALES.len()).find(|&at| is(upscaler_mode(at))).map(|at| c.fsr = at).is_some(),
        "upscaler_sharpening" => {
            let v = if is("off") { "0" } else { v };
            SHARPEN.iter().position(|s| s.0 == v).map(|at| c.sharpen = at).is_some()
        }
        "frame_generation" => match v.to_ascii_lowercase().as_str() {
            "off" => {
                c.framegen = false;
                true
            }
            "2x" | "3x" | "4x" => {
                c.framegen = true;
                c.framegen_times = v.as_bytes()[0] - b'0';
                true
            }
            _ => false,
        },
        "frame_rate" => cap_of_rate(v, c.maker).map(|cap| c.cap = cap).is_some(),
        "reflex" => REFLEX.iter().position(|r| is(r.0)).map(|at| c.reflex = at).is_some(),
        "antilag2" => ANTILAG.iter().position(|a| is(a.0)).map(|at| c.antilag = at == 1).is_some(),
        "graphics_preset" => GRAPHICS.iter().position(|g| is(g.0)).map(|at| c.graphics = at).is_some(),
        "fsr_version" => match v {
            "4" | "3.1" => {
                c.fsr4 = v == "4";
                true
            }
            _ => false,
        },
        "ray_tracing" => match v {
            "0" => {
                c.ray_tracing = false;
                c.rt_level = 0;
                true
            }
            "1" => {
                c.ray_tracing = true;
                // (On from off: High, as an unsaved large card's.)
                if c.rt_level == 0 {
                    c.rt_level = RT_LEVELS.len() - 1;
                }
                true
            }
            _ => false,
        },
        "display_mode" => match v.to_ascii_lowercase().as_str() {
            "borderless" => {
                c.borderless = true;
                true
            }
            "windowed" => {
                c.borderless = false;
                true
            }
            _ => false,
        },
        "perf_overlay" => PERF_OVERLAY.iter().position(|p| is(p.1)).map(|at| c.perf_overlay = at).is_some(),
        _ => false,
    }
}

/// The value of `key` the launcher would hand larp's F1 menu for the choices
/// `c` (2026-12-11, [`follow_menu`]): as [`larp_env`] makes them, or
/// [`amd_menu`] for Larp+ for AMD; none where it hands none.
fn handed(c: &Choices, home: &Path, key: &str) -> Option<String> {
    let larp = Larp { exe: PathBuf::new(), shaders: PathBuf::new(), official_amd: c.maker == Maker::Amd };
    let menu = if larp.official_amd { amd_menu(c, &larp, home, Path::new("")) } else { larp_env(c, &larp, home, Path::new("")).2 };
    menu.into_iter().find(|m| m.key == key).map(|m| m.value)
}

/// The launcher's cap (`choices::CAPS`' milliseconds) for larp's F1 frame
/// cap `rate` on a card of `maker` (2026-12-11, [`follow_menu`]):
/// `uncapped` (or 0) none; on an AMD card 240, Larp+ for AMD's highest, none
/// too, as [`amd_menu`] hands none on as 240. Not a rate: nothing.
fn cap_of_rate(rate: &str, maker: Maker) -> Option<String> {
    let rate = rate.trim();
    if rate.eq_ignore_ascii_case("uncapped") || (maker == Maker::Amd && rate == "240") {
        return Some(super::choices::UNCAPPED.to_owned());
    }
    let r = rate.parse::<f64>().ok().filter(|r| r.is_finite() && *r >= 0.0)?;
    Some(if r == 0.0 { super::choices::UNCAPPED.to_owned() } else { format!("{:.3}", 1000.0 / r) })
}

/// `key`'s value in `text` (larp's settings file: `key = value` lines in
/// sections, `;` and `#` comments), trimmed; none without the key
/// (2026-12-11, [`follow_menu`]).
fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let body = l.split([';', '#']).next().unwrap_or("");
        let (k, v) = body.split_once('=')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim().to_owned())
    })
}

/// Whether larp keeps its files in the one settings store for the choices
/// `c` (as [`larp_env`] and [`hand_to_menu`] decide it; 2026-12-11).
fn store_for(c: &Choices) -> Option<mudskipper_menu::store::Store> {
    let typed = typed(&c.extra);
    let on = match typed.get(STORE_SWITCH) {
        Some(v) => v.trim() == "1",
        None => mudskipper_menu::store::asked("MUD_SETTINGS_STORE") || mudskipper_menu::store::asked(STORE_SWITCH),
    };
    on.then(mudskipper_menu::store::Store::in_user_dir).flatten()
}

/// The `--now` pairs for larp's `recommend` where larp plays with the
/// choices `c` (2026-12-11): each of [`RECOMMEND_OWN`] as the next start
/// will have it. A key the launcher wrote last time with the same value is
/// left out: [`hand_to_menu`] leaves it as the game's F1 menu has it, and
/// larp reads that from its file itself. With no upscaling chosen no mode
/// is used ("off"); the console is Series S where the launcher names it.
pub(super) fn recommend_now(c: &Choices, home: &Path) -> Vec<(String, String)> {
    let none = PathBuf::new();
    let larp = Larp { exe: none.clone(), shaders: none.clone(), official_amd: false };
    let (_, _, menu) = larp_env(c, &larp, home, &none);
    let own = home.join("larp");
    let has_files = !title_settings(&own).is_empty();
    let last = written_last(&own);
    let mut now = Vec::new();
    for key in RECOMMEND_OWN {
        match menu.iter().find(|m| m.key == key) {
            Some(m) if has_files && last.get(key) == Some(&m.value) => {}
            Some(m) => now.push((key.to_owned(), m.value.clone())),
            None if key == "upscaler_mode" && c.fsr == 0 => now.push((key.to_owned(), "off".to_owned())),
            None => {}
        }
    }
    if c.series_s {
        now.push(("console".to_owned(), "series-s".to_owned()));
    }
    now
}

/// Larp's `recommend --json` for the choices `c` with `now` (2026-12-11): as
/// [`command`] starts larp (this PC's environment without Mudskipper's or
/// larp's switches, no console window), with larp's own data folder, so it
/// reads the same `settings.ini` a launcher run plays with, and the game's
/// executable, so it finds the title's. It reads and prints; nothing is
/// written (no `--apply`).
pub(super) fn recommend_command(larp: &Larp, c: &Choices, home: &Path, now: &[(String, String)]) -> Command {
    let own = home.join("larp");
    let mut cmd = Command::new(&larp.exe);
    cmd.args(["recommend", "--json"]);
    for (key, value) in now {
        cmd.arg("--now").arg(format!("{key}={value}"));
    }
    let game = c.exe.trim();
    if !game.is_empty() {
        cmd.arg(game);
    }
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if !(upper.starts_with("LARP_") || upper.starts_with("MUD_") || mudskipper_core::names::is_old(&upper)) {
            cmd.env(k, v);
        }
    }
    cmd.env("LARP_DATA_DIR", own.join("data"));
    cmd.env("LARP_CACHE_DIR", own.join("cache"));
    if store_for(c).is_some() {
        cmd.env(STORE_SWITCH, "1");
    }
    if own.is_dir() {
        cmd.current_dir(&own);
    }
    cmd.stdin(Stdio::null()).creation_flags(super::CREATE_NO_WINDOW);
    cmd
}

/// Forgets what the launcher wrote last for `keys` ([`MENU_MARK`]), so the
/// next start writes the launcher's choice for each into larp's files even
/// where it is the same as before (2026-12-11: a recommended setting applied
/// to the launcher's choices also puts right a value the game's F1 menu had
/// changed). Nothing to do where nothing was written yet.
pub(super) fn forget_written(home: &Path, keys: &[&str]) -> std::io::Result<()> {
    let mark = home.join("larp").join(MENU_MARK);
    let Ok(text) = std::fs::read_to_string(&mark) else { return Ok(()) };
    let kept: String = text
        .lines()
        .filter(|l| !l.split_once('=').is_some_and(|(k, _)| keys.contains(&k.trim())))
        .map(|l| format!("{l}\r\n"))
        .collect();
    std::fs::write(&mark, kept)
}

/// Writes recommended lines the launcher does not own into larp's files, as
/// larp's own `recommend --apply` does (2026-12-11): `(menu, key, value)`,
/// `menu` for its menu's file (`menu_style.ini`, where `default` takes the
/// line out) and else `settings.ini`. Into each title's files under larp's
/// data folder, or the one settings store where larp keeps them there; no
/// title folder is made (the first start copies the saves into a new one,
/// [`seed_saves`]). The number written; why not, where a file could not be.
pub(super) fn write_recommended(c: &Choices, home: &Path, lines: &[(bool, String, String)]) -> std::result::Result<usize, String> {
    let files = title_settings(&home.join("larp"));
    let store = store_for(c);
    let mut n = 0;
    for (menu, key, value) in lines {
        let file = if *menu { MenuFile::Menu } else { MenuFile::Settings };
        let edit = |text: &str| match (file, value.as_str()) {
            (MenuFile::Menu, "default") => without_key(text, key),
            (MenuFile::Menu, v) => Some(set_line(text, key, v)),
            (MenuFile::Settings, v) => Some(set_ini(text, key, v)),
        };
        if let Some(store) = &store {
            use mudskipper_menu::store::{LARP, LARP_MENU};
            let ns = if *menu { LARP_MENU } else { LARP };
            let old: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(file.name())).collect();
            if let Some(new) = edit(&store.read_or_take(ns, &old)) {
                store.write(ns, &new).map_err(|e| format!("{}: {e}", store.path().display()))?;
            }
            n += 1;
            continue;
        }
        if files.is_empty() {
            continue;
        }
        for settings in &files {
            let path = settings.with_file_name(file.name());
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            if let Some(new) = edit(&text) {
                std::fs::write(&path, new).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        n += 1;
    }
    Ok(n)
}

/// Copies Mudskipper's saves and the title's local storage into larp's data
/// folder for each title larp has none of yet, so a first larp start goes on
/// from Mudskipper's progress. Mudskipper's files are only read. What was
/// copied.
fn seed_saves(c: &Choices, home: &Path, to: &Path) -> Vec<String> {
    let named = c.settings(false).get("MUD_DATA_DIR").cloned().or_else(|| std::env::var("MUD_DATA_DIR").ok());
    let from = named.filter(|v| !v.trim().is_empty()).map_or_else(|| home.join("data"), PathBuf::from);
    let mut done = Vec::new();
    let Ok(titles) = std::fs::read_dir(&from) else { return done };
    for title in titles.filter_map(Result::ok).filter(|e| e.path().is_dir()) {
        let target = to.join(title.file_name());
        if target.exists() {
            continue;
        }
        for part in ["saves", "storage"] {
            let source = title.path().join(part);
            if source.is_dir() {
                match copy_tree(&source, &target.join(part)) {
                    Ok(n) => done.push(format!("{} {part}: {n} files", title.file_name().to_string_lossy())),
                    Err(e) => done.push(format!("{} {part}: not copied ({e})", title.file_name().to_string_lossy())),
                }
            }
        }
    }
    done
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut n = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            n += copy_tree(&path, &to.join(entry.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(entry.file_name()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Plays the game with larp for the choices `c`, its output in `log_path`;
/// larp's exit code.
pub(super) fn play(larp: &Larp, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    // Larp's official AMD release on an AMD card, as its own package starts it
    // (2026-12-11, [`play_amd`]).
    if larp.official_amd {
        return play_amd(larp, c, game, home, log_path, window);
    }
    let own = home.join("larp");
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let seeded = seed_saves(c, home, &own.join("data"));
    let fsr = super::fidelityfx(home)?;
    let (mut env, said, menu) = larp_env(c, larp, home, &fsr);
    let handed = hand_to_menu(&own, &menu, &mut env);
    let mut out = std::fs::File::create(log_path)?;
    // The launcher's lines and then larp's own output go straight into this
    // file: the Console page follows it as it grows, from here (the file is
    // new) until the game has ended (2026-12-10, the launcher rework;
    // `super::console::follow`). The file itself is as before.
    let _console = super::console::follow(log_path);
    writeln!(out, "{}", super::window::found().line)?;
    if c.maker == Maker::NvidiaRtx {
        writeln!(out, "engine         larp (NVIDIA RTX card): {}", larp.exe.display())?;
        writeln!(out, "               MUD_NV_ENGINE=mudskipper or MUD_ENGINE=mudskipper plays Mudskipper instead")?;
    } else {
        let (line, then) = off_nvidia_line(c.maker, c.amd_larp);
        tracing::warn!(maker = ?c.maker, "{line}");
        writeln!(out, "engine         {line}: {}", larp.exe.display())?;
        writeln!(out, "               {then}")?;
    }
    for line in &said {
        writeln!(out, "larp switch    {line}")?;
    }
    // What this PC gives the game and what was set for it (2026-12-06).
    if let Some(p) = super::memory::this_pc(c, &[]) {
        writeln!(out, "card memory    {}", super::memory::advice(c, &p))?;
    }
    for line in &handed {
        writeln!(out, "larp settings  {line}")?;
    }
    for line in &seeded {
        writeln!(out, "saves          copied from Mudskipper's for larp's first start: {line}")?;
    }
    // NVIDIA's shader heap raised before larp's first pipeline (2026-12-08).
    if c.maker == Maker::NvidiaRtx {
        shader_heap(larp, &mut out, window);
    }
    let prepared = preload(larp, c, game, &own, &env, &mut out, window);
    // The passes' bar is taken down, whatever they came to.
    super::window::progress(window, None);
    if !prepared? {
        return Ok(super::CANCELLED_CODE);
    }
    // Where the rest is made in the game (no passes, PLAY NOW, or "Always
    // compile pipelines before playing" off, as on Mudskipper: `job_env`),
    // larp's play-while-compiling (`LARP_PLAY_COMPILE`, S2.3): its menu is
    // not held and the pad answers at once, the rest made beside the game,
    // paused over 85% of the memory commit (2026-12-07, the user's word: X
    // did nothing at the start screen until every pipeline was made). A
    // `LARP_PLAY_COMPILE` in Extra still wins.
    if (MADE_IN_GAME.swap(false, std::sync::atomic::Ordering::AcqRel) || !c.compile_first) && !env.contains_key("LARP_PLAY_COMPILE") {
        env.insert("LARP_PLAY_COMPILE".to_owned(), "1".to_owned());
        writeln!(out, "play compile   LARP_PLAY_COMPILE=1: the rest is made beside the game, its controls not held")?;
    }
    super::window::status(window, "The game ...");
    let mut cmd = command(larp, c, game, &own, &env);
    cmd.stdout(out.try_clone()?).stderr(out);
    let mut child = cmd.spawn().with_context(|| format!("larp could not be started ({})", larp.exe.display()))?;
    // Open while the game runs, closed when it ends: the same as on
    // Mudskipper (`super::window::playing`, 2026-12-07, the user's word).
    super::window::playing(window);
    Ok(child.wait()?.code().unwrap_or(-1) as u32)
}

/// Larp on `game` with the run's switches `env`, in its own folder `own`,
/// without a console. As larp's own package starts it: this PC's
/// environment, none of Mudskipper's switches or larp's from the shell, then
/// the run's.
fn command(larp: &Larp, c: &Choices, game: &Path, own: &Path, env: &BTreeMap<String, String>) -> Command {
    let mut cmd = Command::new(&larp.exe);
    cmd.arg("run").arg(game).arg("--execute");
    if c.series_s {
        cmd.args(["--console", "series-s"]);
    }
    // (`--stream-budget` from the memory plan on a small card: gone
    // 2026-12-08, the card safety feature removed at the user's word.)
    // `-- -skipToIIS` (larp's own package passes it) sends the title straight
    // to loading. Since 2026-12-07, at the user's word ("keep it as intended
    // so when you click x on ps5 controller it loads the video instead of
    // cutting straight to loading"), only with `MUD_SKIP_INTRO=1`: the game
    // starts at its start screen, a press plays its intro video, then it
    // loads, as on Mudskipper's engine, which never passed it. On 6 Dec a
    // friend's RTX 4060 sat at that screen waiting for a press ("he cant even
    // launch"), so the launcher now says to press X, A or Enter there
    // (`launcher.status.press_start`).
    if super::choices::skip_intro(c) {
        cmd.args(["--", "-skipToIIS"]);
    }
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if !(upper.starts_with("LARP_") || upper.starts_with("MUD_") || mudskipper_core::names::is_old(&upper)) {
            cmd.env(k, v);
        }
    }
    cmd.envs(env);
    cmd.current_dir(own);
    cmd.stdin(Stdio::null()).creation_flags(super::CREATE_NO_WINDOW);
    cmd
}

/// The shader heap was asked for once this time the launcher runs: a
/// player who says No to Windows' prompt is not asked again until the
/// launcher is started again.
static HEAP_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Raises NVIDIA's shader heap for larp where it is still the driver's
/// 512 MiB: `larp.exe nv-profile --mb 2048` (1024 on a card under 10 GB, as
/// larp's own notes say), run with an administrator's rights, so Windows
/// asks the player once; the driver keeps it in its profile for `larp.exe`
/// from then on. Added 2026-12-08: a friend's RTX 5080 run ended at 7.5
/// minutes with the device removed (`0x887A0005`, card memory 13.1 of
/// 14.7 GB) with the heap at 512 MiB; larp's log said so and its own
/// release notes name that crash and that fix (its v1.2.6-rc.2). The doctor
/// already told players the launcher would offer this at the next start,
/// and nothing did. Said in the run's output either way.
fn shader_heap(larp: &Larp, out: &mut std::fs::File, window: HWND) {
    let Some(now) = heap_now(&larp.exe) else {
        let _ = writeln!(out, "nvidia         shader heap: the driver's profiles cannot be read; left as it is");
        return;
    };
    if let Some(mb) = now.filter(|&mb| mb >= 1024) {
        let _ = writeln!(out, "nvidia         shader heap: {mb} MiB (the driver's profile for larp.exe)");
        return;
    }
    if HEAP_ASKED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = writeln!(out, "nvidia         shader heap: still the driver's 512 MiB (No was said to Windows' prompt this time)");
        return;
    }
    let card_mb = mudskipper_hle::maker::pc().card.as_ref().map_or(0, |&(_, _, bytes)| bytes >> 20);
    let want = heap_for(card_mb);
    super::window::status(window, "Windows asks once: let Mudskipper raise NVIDIA's shader heap (stops device-lost crashes)");
    let said = match elevated(&larp.exe, &format!("nv-profile --mb {want}"), window) {
        Ok(0) => match heap_now(&larp.exe).flatten() {
            Some(mb) => format!("raised from the driver's 512 MiB to {mb} MiB (larp.exe nv-profile --mb {want})"),
            None => format!("larp.exe nv-profile --mb {want} ran, but the profile still reads 512 MiB"),
        },
        Ok(code) => format!("larp.exe nv-profile --mb {want} failed (exit {code}); still the driver's 512 MiB"),
        Err(why) => format!("not raised ({why}); still the driver's 512 MiB, asked again at the launcher's next start"),
    };
    tracing::info!("shader heap: {said}");
    let _ = writeln!(out, "nvidia         shader heap: {said}");
}

/// The shader heap to set for a card of `card_mb`: 2048 MiB, 1024 under
/// 10 GB (larp's notes: "`--mb 2048` (1024 on 8 GB cards)").
// (Seen by `pcchecks` too since 2026-12-10, for the PC Checks page's shader
// heap check and its fixes: this, `heap_now`, `elevated` and `runs_dlss_g`.)
pub(super) fn heap_for(card_mb: u64) -> u32 {
    if card_mb > 0 && card_mb < 10 * 1024 { 1024 } else { 2048 }
}

/// The shader heap the driver's profile gives `larp.exe`: `Some(Some(mb))`
/// where it is set, `Some(None)` at the driver's 512 MiB, `None` where it
/// cannot be read (larp's `nv-profile` status, run without a window).
pub(super) fn heap_now(exe: &Path) -> Option<Option<u32>> {
    let output = Command::new(exe)
        .arg("nv-profile")
        .stdin(Stdio::null())
        .creation_flags(super::CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    heap_in(&String::from_utf8_lossy(&output.stdout))
}

/// [`heap_now`] from `larp nv-profile`'s text: the `larp.exe:` line says
/// `shader heap not set (the driver's 512 MiB)` or `shader heap 2048 MiB
/// (0x80000000)`.
fn heap_in(text: &str) -> Option<Option<u32>> {
    let line = text.lines().find(|l| l.trim_start().to_ascii_lowercase().starts_with("larp.exe:"))?;
    if line.contains("not set") {
        return Some(None);
    }
    let after = &line[line.find("shader heap ")? + "shader heap ".len()..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().map(Some)
}

/// Runs `exe` with `args` as an administrator, hidden, and waits for it: its
/// exit code, or why it did not run (Windows' prompt answered No).
pub(super) fn elevated(exe: &Path, args: &str, window: HWND) -> std::result::Result<u32, String> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (verb, file, params) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(args.as_ref()));
    // SAFETY: plain data, zero is each field's empty value; the strings
    // live until the call returns.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.hwnd = window;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: `info` is filled in as above.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        // SAFETY: no arguments.
        let error = unsafe { GetLastError() };
        return Err(if error == 1223 { "No was said to Windows' prompt".to_owned() } else { format!("Windows error {error}") });
    }
    if info.hProcess.is_null() {
        return Err("no process to wait for".to_owned());
    }
    let mut code = 1u32;
    // SAFETY: the process handle Windows gave us, closed once.
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Ok(code)
}

/// The mark of finished preload passes, in larp's pipeline cache: which
/// larp, which driver, and the size of the title's list then ([`Mark`]).
const PRELOAD_MARK: &str = "preloaded-by-launcher.txt";
/// Growth of the title's list (`created-pipelines.bin`, about 630 bytes a
/// pipeline) since the mark that asks for passes again: about a hundred
/// new pipelines, which compiled in play would keep ~10 GB.
const PRELOAD_GROWN: u64 = 64 * 1024;
/// Passes at most before play starts anyway. 100 since 2026-12-06 (was
/// 24): a pass no longer boots the title (larp's `preload_before_title`),
/// so a PC with a small commit limit goes on until all are made ("doesn't
/// load the game unless the pipelines are complete"); two passes that make
/// none still end the passes.
const PRELOAD_PASSES: u32 = 100;
/// Commit kept free below the system's limit: a pass is ended inside it.
const PRELOAD_ROOM: u64 = 14 << 30;

/// Larp's pipelines made before play, in passes of larp's own preload mode
/// (`LARP_PRELOAD=1`: the pipelines of the title's list are made, their
/// blobs written, and larp leaves), the way the original Darner makes them
/// in a separate preload process (its `preload_gate`; `darner_larp_merge`
/// reviewed 2026-12-05). Why: NVIDIA's shader compiler keeps 70 to 130 MB
/// of commit for each pipeline it compiles fresh and gives it back only when
/// the process ends. On an RTX 5070 Ti with 32 GB and a 128 GB page file,
/// three starts of larp reached the system's 160 GB limit with ~9,000 of the
/// title's 60,619 listed pipelines still to compile, and failed there
/// (`memory allocation ... failed`). A pass is ended before the commit
/// comes within [`PRELOAD_ROOM`] of the limit ([`commit_ceiling`]); the next
/// passes over every graphics pipeline whose blob is on disk and goes on.
/// Done once for a larp, a driver and a list ([`PRELOAD_MARK`]);
/// `MUD_LARP_PRELOAD=0` leaves it out. The launcher's status line says the
/// pass; its Cancel ends the pass and the run (false).
#[allow(clippy::too_many_arguments)]
/// Set where [`preload`] leaves the rest to the game (no passes, or PLAY
/// NOW): the run then plays while compiling (2026-12-07).
static MADE_IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn preload(
    larp: &Larp,
    c: &Choices,
    game: &Path,
    own: &Path,
    env: &BTreeMap<String, String>,
    out: &mut std::fs::File,
    window: HWND,
) -> Result<bool> {
    use std::sync::atomic::Ordering;
    let named = c.settings(false).get("MUD_LARP_PRELOAD").cloned().or_else(|| std::env::var("MUD_LARP_PRELOAD").ok());
    if named.is_some_and(|v| v.trim() == "0") {
        writeln!(out, "preload        left out (MUD_LARP_PRELOAD=0): pipelines are made beside the game")?;
        MADE_IN_GAME.store(true, Ordering::Release);
        return Ok(true);
    }
    // The compile-before-play question answered Play now (2026-12-06, the
    // plan's S2.2, `super::compile`): no passes; larp makes the rest at the
    // game's menu, as it did before the passes existed.
    if super::PLAY_NOW.swap(false, Ordering::AcqRel) {
        writeln!(out, "preload        left out (Play now was chosen): larp makes the rest beside the game")?;
        MADE_IN_GAME.store(true, Ordering::Release);
        return Ok(true);
    }
    let pipelines = own.join("cache").join("pipelines");
    std::fs::create_dir_all(&pipelines)?;
    let listed = || std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    let mark_path = pipelines.join(PRELOAD_MARK);
    let blobs = || blob_count(&pipelines);
    let now = Mark::now(larp, c.maker, listed(), blobs());
    let done = std::fs::read_to_string(&mark_path).ok().and_then(|t| Mark::parse(&t));
    if done.as_ref().is_some_and(|done| done.covers(&now)) {
        writeln!(out, "preload        made before for this larp and driver: none to make")?;
        return Ok(true);
    }
    // (S1.3b, 2026-12-06: say why passes run again where the blobs went.)
    if let Some(done) = done.filter(|done| driver_cache_check() && done.blobs_lost(&now)) {
        writeln!(
            out,
            "preload        larp's pipeline blobs went from {} to {} since the last passes (cleared?): made again",
            done.blobs.unwrap_or(0),
            now.blobs.unwrap_or(0)
        )?;
    }
    let ceiling = commit_ceiling();
    writeln!(
        out,
        "preload        larp's pipelines made in passes, each ended {} GB below the commit limit ({} GB)",
        PRELOAD_ROOM >> 30,
        ceiling >> 30
    )?;
    let log_path = own.join("preload.log");
    let log = std::fs::File::create(&log_path)?;
    // What larp says in its passes goes to this file: the Console page
    // follows it too, for as long as the passes run (2026-12-10, the
    // launcher rework; `super::console::follow`).
    let _console = super::console::follow(&log_path);
    let mut idle = 0;
    // This PC's compile rate, kept however the passes end, for the
    // compile-before-play question's time (2026-12-06, `super::compile`).
    let _rate = PassRate { home: own.parent().map(Path::to_path_buf), pipelines: pipelines.clone(), from: blobs(), began: std::time::Instant::now() };
    // The commit before the passes: what PLAY NOW's game would start from
    // (a pass's own commit is given back when it is ended).
    let used_before = commit().map(|(used, _)| used);
    // Larp+ for AMD (2026-12-11, below): PLAY NOW may always end the passes:
    // its game has always made the rest at its menu, and the commit NVIDIA's
    // compiler keeps (`fits`) is not AMD's.
    super::PLAY_NOW_FITS.store(larp.official_amd, Ordering::Release);
    // The time left on the bar, from the recent rate across the passes
    // (2026-12-11, the user's note: "need a decent eta for time to do that for
    // both amd and nvidia"; `super::compile::Eta`).
    let mut eta = super::compile::Eta::default();
    let passes_began = std::time::Instant::now();
    for pass in 1..=PRELOAD_PASSES {
        let before = blobs();
        let began = std::time::Instant::now();
        // Where this pass's output begins in the log (what larp says of how
        // it ended is read from there).
        let from = log.metadata().map_or(0, |m| m.len());
        super::window::status(
            window,
            &format!(
                "Preparing the game's pipelines, pass {pass}: the game starts when they are all ready (closing this \
                 launcher stops it) ..."
            ),
        );
        // Larp+ for AMD's passes (2026-12-11, the user's note: "on larp+ for
        // amd the compiling pipelines, do it in launcher like nvidia does"):
        // its program started as `play_amd` starts it ([`amd_command`]), with
        // its own preload mode (`LARP_PRELOAD=1`: the title held at its menu
        // while the listed pipelines are made, then it leaves). Neither switch
        // below: its compiler's worker cap (8, larp #208) stays, and it has no
        // blob queue bound.
        let mut cmd = if larp.official_amd { amd_command(larp, c, game, own, env) } else { command(larp, c, game, own, env) };
        cmd.env("LARP_PRELOAD", "1").stdout(log.try_clone()?).stderr(log.try_clone()?);
        // Every processor for the compiles (2026-12-06): with a list the
        // title does not start in a pass (larp's `preload_before_title`), so
        // nothing else needs them; larp's own default is three quarters.
        if !larp.official_amd && !env.contains_key("LARP_PRELOAD_THREADS") {
            cmd.env("LARP_PRELOAD_THREADS", "max");
        }
        // No bound on the pipeline blob writer's queue while the launcher prepares
        // them (2026-12-11): the user's preload of 89,700 pipelines on 2026-12-11 had
        // one blob dropped by its 256 MB bound (vodka's ByteGate, which keeps the
        // queue small while the game runs), and a dropped blob is made again in the
        // game, a hitch. Nothing else runs during a pass, so the memory is free; in
        // the game the bound stays. `LARP_PIPELINE_BLOB_QUEUE_MB` typed in Extra wins.
        if !larp.official_amd && !env.contains_key("LARP_PIPELINE_BLOB_QUEUE_MB") {
            cmd.env("LARP_PIPELINE_BLOB_QUEUE_MB", "0");
        }
        let mut child = cmd.spawn().with_context(|| format!("larp could not be started ({})", larp.exe.display()))?;
        let mut stopped_at = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            // The count larp prints (`PROGRESS preload <made> <of>`) in the
            // launcher's bar: how many of the PC's listed pipelines are
            // ready (2026-12-06, "it shows you ... how many are available").
            if let Some(p) =
                preload_progress(&said_since(&log_path, from), pass, began.elapsed().as_secs(), &mut eta, passes_began.elapsed().as_secs_f64())
            {
                // PLAY NOW is offered while what is left fits in the game's
                // own process (2026-12-06, `fits`); always on AMD (above).
                let left = p.total.saturating_sub(p.done) as u64;
                super::PLAY_NOW_FITS.store(larp.official_amd || fits(left, used_before).is_ok(), Ordering::Release);
                super::window::progress(window, Some(p));
            }
            if super::CANCELLED.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                writeln!(out, "preload        pass {pass}: cancelled")?;
                return Ok(false);
            }
            // PLAY NOW (2026-12-06, the plan's S2.2): the pass is ended and
            // the game starts; larp makes the rest at its menu.
            if super::PLAY_NOW.swap(false, Ordering::AcqRel) {
                let _ = child.kill();
                let _ = child.wait();
                MADE_IN_GAME.store(true, Ordering::Release);
                writeln!(
                    out,
                    "preload        pass {pass}: ended by PLAY NOW after {:.0} s, {} pipelines made; larp makes the rest at the game's menu",
                    began.elapsed().as_secs_f64(),
                    blobs().saturating_sub(before)
                )?;
                return Ok(true);
            }
            if let Some((used, limit)) = commit()
                && used + PRELOAD_ROOM > ceiling.max(limit)
            {
                let _ = child.kill();
                let _ = child.wait();
                stopped_at = Some(used);
                break None;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        };
        let made = blobs().saturating_sub(before);
        // How larp ended, from what it said (2026-12-06): it leaves with 0
        // both when the pass is done and when its window was closed, and
        // the launcher took a closed window for a finished pass, marked the
        // pipelines made and started the game again (on this PC at 04:13 a
        // pass closed after 35 s, 0 made, was logged "every listed pipeline
        // made"); a pass that ended short started the next, the game's
        // window opening again each time: "when you exit it relaunches the
        // game and recompiles the pipelines again ... don't do this".
        let said = said_since(&log_path, from);
        let finished = said.contains("pipelines: preload done");
        let closed = !finished && said.contains("(window closed)");
        let done = finished && status.is_some_and(|s| s.success());
        let how = match (done, closed, stopped_at, status) {
            (true, ..) => "every listed pipeline made".to_owned(),
            (_, true, ..) => "the game's window was closed".to_owned(),
            (_, _, Some(used), _) => format!("ended at {} GB of commit", used >> 30),
            (_, _, _, Some(status)) => format!("larp left by itself ({status})"),
            _ => String::new(),
        };
        writeln!(out, "preload        pass {pass}: {made} pipelines made in {:.0} s; {how}", began.elapsed().as_secs_f64())?;
        if done {
            std::fs::write(&mark_path, Mark::now(larp, c.maker, listed(), blobs()).text())?;
            return Ok(true);
        }
        // The player closed it: stopped, no other pass and no game. What
        // was made is kept on disk, so the next Play goes on from there.
        if closed {
            writeln!(out, "preload        stopped: the game's window was closed (the pipelines made are kept)")?;
            return Ok(false);
        }
        idle = if made == 0 { idle + 1 } else { 0 };
        if idle >= 2 {
            writeln!(out, "preload        two passes made none: play starts, the rest is made beside the game")?;
            return Ok(true);
        }
    }
    writeln!(out, "preload        {PRELOAD_PASSES} passes: play starts, the rest is made beside the game")?;
    Ok(true)
}

/// Keeps the preload passes' rate (new blobs in their time) for the
/// compile-before-play question's estimate when they end, however they end
/// (2026-12-06, `super::compile::note`).
struct PassRate {
    home: Option<PathBuf>,
    /// Larp's `cache\pipelines`, whose blobs are counted ([`blob_count`]).
    pipelines: PathBuf,
    from: u64,
    began: std::time::Instant,
}

impl Drop for PassRate {
    fn drop(&mut self) {
        if let Some(home) = &self.home {
            let made = blob_count(&self.pipelines).saturating_sub(self.from);
            super::compile::note(home, super::compile::Engine::Larp, made, self.began.elapsed().as_secs_f64());
        }
    }
}

/// How many of larp's listed pipelines are still to be made on this PC, for
/// the compile-before-play question (2026-12-06, the plan's S2.2): about one
/// a listed entry ([`LISTED_EACH`]) less the blobs on disk. None where
/// finished passes cover the list ([`Mark::covers`], as [`preload`] decides)
/// or there is no list yet: on a first start the title has to run to create
/// its set, which the first pass does as before.
pub(super) fn to_compile(larp: &Larp, c: &Choices, home: &Path) -> u64 {
    // Larp+ for AMD's too since 2026-12-11 (the user's note: "on larp+ for amd
    // the compiling pipelines, do it in launcher like nvidia does"), in its
    // own folder ([`Larp::own`]); it was none, its pipelines made only while
    // the title was held at its menu. Its list is the same kind of file as
    // NVIDIA's larp's (records of the title's creations), so the count is
    // read the same way ([`LISTED_EACH`]).
    let pipelines = larp.own(home).join("cache").join("pipelines");
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    if listed == 0 {
        return 0;
    }
    let blobs = blob_count(&pipelines);
    let now = Mark::now(larp, c.maker, listed, blobs);
    let done = std::fs::read_to_string(pipelines.join(PRELOAD_MARK)).ok().and_then(|t| Mark::parse(&t));
    if done.is_some_and(|done| done.covers(&now)) {
        return 0;
    }
    (listed / LISTED_EACH).saturating_sub(blobs)
}

/// Larp's own cache for the launcher's cache line on NVIDIA (2026-12-08, the
/// user: "launcher said cache is cold and when i click translate or any of
/// those buttons it just does nothing"). The line read Mudskipper's cache,
/// which larp never uses (cleared that day as unused), so it said cold while
/// larp's own was full. Now: larp's translated shaders, the title's listed
/// pipelines (about one a [`LISTED_EACH`]) and how many are still to make
/// ([`to_compile`]).
pub(super) fn cache_health(larp: &Larp, c: &Choices, home: &Path) -> super::CacheHealth {
    // The engine's own folder: larp's official AMD release keeps its cache
    // apart (2026-12-11, [`Larp::own`]).
    let cache = larp.own(home).join("cache");
    let pipelines = cache.join("pipelines");
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len()) / LISTED_EACH;
    let shaders = files_under(&cache.join("shaders"));
    let blobs = blob_count(&pipelines);
    let missing = to_compile(larp, c, home);
    super::CacheHealth::from_counts(super::CacheCounts {
        shaders_fresh: true,
        shaders_any: shaders > 0 || blobs > 0,
        shaders_count: shaders as usize,
        used_total: listed as usize,
        used_missing: missing as usize,
        known_total: listed as usize,
        known_missing: missing as usize,
        driver_cache_lost: false,
    })
}

/// Larp's pipelines made ahead without the game: the launcher's Warm Used
/// and Warm All on NVIDIA (2026-12-08, the user's buttons that "did
/// nothing": larp's run passed them over). The same preload passes Play runs
/// first ([`preload`]), with the same switches and settings as a start.
pub(super) fn warm(larp: &Larp, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    // Larp+ for AMD's pipelines made ahead too, in the same passes as its
    // Play ([`play_amd`]; 2026-12-11, the user's note: "on larp+ for amd the
    // compiling pipelines, do it in launcher like nvidia does"). It said
    // "nothing to do here" before: its game made them at its menu only.
    if larp.official_amd {
        let own = larp.own(home);
        std::fs::create_dir_all(own.join("cache"))?;
        std::fs::create_dir_all(own.join("data"))?;
        let (env, _, handed) = amd_switches(larp, c, home, &own)?;
        let mut out = std::fs::File::create(log_path)?;
        let _console = super::console::follow(log_path);
        writeln!(out, "{}", super::window::found().line)?;
        writeln!(out, "warm           Larp+ for AMD's pipelines made ahead, without play: {}", larp.exe.display())?;
        for line in &handed {
            writeln!(out, "larp menu      {line}")?;
        }
        let prepared = preload(larp, c, game, &own, &env, &mut out, window);
        super::window::progress(window, None);
        MADE_IN_GAME.store(false, std::sync::atomic::Ordering::Release);
        return Ok(if prepared? { 0 } else { super::CANCELLED_CODE });
    }
    let own = home.join("larp");
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let fsr = super::fidelityfx(home)?;
    let (mut env, _, menu) = larp_env(c, larp, home, &fsr);
    let handed = hand_to_menu(&own, &menu, &mut env);
    let mut out = std::fs::File::create(log_path)?;
    // The Console page follows the warm's output as the file grows, until
    // the passes are over (2026-12-10; as in `play`).
    let _console = super::console::follow(log_path);
    writeln!(out, "{}", super::window::found().line)?;
    writeln!(out, "warm           larp's pipelines made ahead, without the game: {}", larp.exe.display())?;
    for line in &handed {
        writeln!(out, "larp settings  {line}")?;
    }
    let prepared = preload(larp, c, game, &own, &env, &mut out, window);
    super::window::progress(window, None);
    // (A PLAY NOW here only ends the passes: no game follows a warm.)
    MADE_IN_GAME.store(false, std::sync::atomic::Ordering::Release);
    Ok(if prepared? { 0 } else { super::CANCELLED_CODE })
}

/// The commit a pipeline compiled fresh keeps in a larp process until it
/// ends: NVIDIA's compiler, 70 to 130 MB each on an RTX 5070 Ti ([`preload`]);
/// the high end.
const FRESH_COMMIT: u64 = 130 << 20;

/// Whether `missing` pipelines can be compiled in the game's own process
/// (the question's Play now, or PLAY NOW during the passes) within this
/// PC's commit with [`PRELOAD_ROOM`] kept free; else why not, for the
/// question. Three starts of larp that compiled at the game's menu reached
/// this PC's 160 GB limit with ~9,000 still to make and failed (2026-12-05),
/// which is what the passes are for. (2026-12-06, the plan's S2.2.)
pub(super) fn fits_in_play(missing: u64) -> Result<(), String> {
    fits(missing, commit().map(|(used, _)| used))
}

/// Why the compile-before-play question's Play now is not offered for `larp`
/// with `missing` pipelines to make ([`fits_in_play`]), else `None`. Always
/// offered on Larp+ for AMD (2026-12-11, with its passes, the user's note: "on
/// larp+ for amd the compiling pipelines, do it in launcher like nvidia
/// does"): its game has always made them at its menu, and the commit NVIDIA's
/// compiler keeps for each ([`FRESH_COMMIT`]) is not AMD's.
pub(super) fn no_play_now(larp: &Larp, missing: u64) -> Option<String> {
    if larp.official_amd { None } else { fits_in_play(missing).err() }
}

/// [`fits_in_play`] with the commit in use `used` (`None`: not known).
fn fits(missing: u64, used: Option<u64>) -> Result<(), String> {
    let Some(used) = used else {
        return Err("Play now is not offered: this PC's memory could not be read. Compile now makes them in passes.".to_owned());
    };
    let most = commit_ceiling().max(commit().map_or(0, |(_, limit)| limit));
    let room = most.saturating_sub(used + PRELOAD_ROOM);
    let need = missing.saturating_mul(FRESH_COMMIT);
    if need <= room {
        return Ok(());
    }
    Err(format!(
        "Play now is not offered: compiling {} pipelines in the game needs about {} GB of memory, and this PC has about {} GB \
         to spare. Compile now makes them in passes that give it back.",
        super::fmt_num(missing as usize),
        need.div_ceil(1 << 30),
        room >> 30
    ))
}

/// About the bytes of one pipeline in the title's list (`created-pipelines.bin`;
/// 54,681,259 bytes for 88,255 blobs on an RTX 5070 Ti, 2026-12-06).
const LISTED_EACH: u64 = 630;

/// What finished preload passes were for: larp's program and NVIDIA's
/// driver (size and time of the driver's own library, [`driver_library`]:
/// `nvapi64.dll`, AMD's since the Mudskipper(1) merge; a driver install
/// replaces it and a new driver refuses the old blobs), the list's size and
/// the blobs on disk then.
///
/// Changed 2026-12-06 ("huge amount of complaints about the length of time
/// it takes to compile / preload pipelines"): larp was told by its size and
/// time, and each launcher unpacks its larp anew, so every launcher sent to
/// the friends ran the passes again although larp had not changed: now by
/// its size and a hash of its bytes (`hashed`; a mark written before is
/// taken by size). And the list grows with every play (the title's new
/// pipelines, about a hundred a session), which asked for passes on the
/// next start each time: those pipelines were made in play and their blobs
/// written, so the passes are now asked for only when the blobs on disk do
/// not cover the list ([`covered_by_blobs`]).
#[derive(Debug, PartialEq)]
struct Mark {
    larp: (u64, u64),
    /// `larp.1` is a hash of larp's bytes (else its time, in older marks).
    hashed: bool,
    driver: (u64, u64),
    listed: u64,
    /// Larp's pipeline blobs on disk (none in older marks).
    blobs: Option<u64>,
}

/// Whether `blobs` on disk cover a list of `listed` bytes: about one blob a
/// listed pipeline, 2% (500 at least) short at most.
fn covered_by_blobs(listed: u64, blobs: u64) -> bool {
    let entries = listed / LISTED_EACH;
    blobs + (entries / 50).max(500) >= entries
}

impl Mark {
    fn now(larp: &Larp, maker: Maker, listed: u64, blobs: u64) -> Mark {
        let stamp = |path: &Path| {
            std::fs::metadata(path).map_or((0, 0), |m| {
                let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                (m.len(), at)
            })
        };
        let hashed = std::fs::read(&larp.exe).map_or((0, 0), |bytes| {
            let hash = blake3::hash(&bytes);
            (bytes.len() as u64, u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap_or_default()))
        });
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        Mark {
            larp: hashed,
            hashed: true,
            driver: stamp(&system.join("System32").join(driver_library(maker))),
            listed,
            blobs: Some(blobs),
        }
    }

    fn text(&self) -> String {
        let mut text = format!(
            "larp {} {}\ndriver {} {}\nlisted {}\n",
            self.larp.0, self.larp.1, self.driver.0, self.driver.1, self.listed
        );
        if self.hashed {
            text.push_str("hashed 1\n");
        }
        if let Some(blobs) = self.blobs {
            text.push_str(&format!("blobs {blobs}\n"));
        }
        text
    }

    fn parse(text: &str) -> Option<Mark> {
        let mut fields = BTreeMap::new();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let Some(name) = words.next() else { continue };
            let numbers = words.map(str::parse::<u64>).collect::<Result<Vec<_>, _>>().ok()?;
            fields.insert(name.to_owned(), numbers);
        }
        let pair = |name: &str| fields.get(name).and_then(|v| Some((*v.first()?, *v.get(1)?)));
        Some(Mark {
            larp: pair("larp")?,
            hashed: fields.contains_key("hashed"),
            driver: pair("driver")?,
            listed: *fields.get("listed")?.first()?,
            blobs: fields.get("blobs").and_then(|v| v.first().copied()),
        })
    }

    /// Whether passes finished as this mark says leave none to make `now`:
    /// the same larp (by its bytes; by its size against an older mark) and
    /// driver, and a list grown by less than [`PRELOAD_GROWN`] or covered by
    /// the blobs on disk.
    fn covers(&self, now: &Mark) -> bool {
        let same_larp = if self.hashed && now.hashed { self.larp == now.larp } else { self.larp.0 == now.larp.0 };
        same_larp
            && self.driver == now.driver
            && (now.listed <= self.listed + PRELOAD_GROWN || now.blobs.is_some_and(|b| covered_by_blobs(now.listed, b)))
            && !(driver_cache_check() && self.blobs_lost(now))
    }

    /// The master plan's S1.3b on larp (2026-12-06 evening), the twin of
    /// Mudskipper's lost driver cache (`warm.rs`, `driver-cache.txt`):
    /// larp's pipeline blobs are its store of what the driver compiled, and
    /// one cleared by hand or a cleanup tool leaves a mark that still
    /// covers a list of the same size. Lost: 500 or more blobs when the
    /// passes finished, under half of them now.
    fn blobs_lost(&self, now: &Mark) -> bool {
        matches!((self.blobs, now.blobs), (Some(then), Some(now)) if then >= 500 && now < then / 2)
    }
}

/// Whether a lost store of compiled pipelines asks for passes again
/// ([`Mark::blobs_lost`]): `MUD_DRIVER_CACHE_CHECK=1`, the same switch as
/// Mudskipper's, off by default until the A/B (the parity rule).
fn driver_cache_check() -> bool {
    std::env::var_os("MUD_DRIVER_CACHE_CHECK").is_some_and(|v| v == "1")
}

/// The launcher's bar for a preload pass, from the last count larp printed
/// in `said` (`PROGRESS preload <made> <of>`, larp's run before the title;
/// 2026-12-06): made of all listed, the pass, the time and about how long
/// is left. `None` before the first count (a first start, the title
/// creating its set, prints none).
///
/// The time left is `eta`'s, fed the count at `now` (seconds since the passes
/// began) since 2026-12-11 (the user's note: "the eta for pipelines needs to
/// be updated, so right now it says like 181mins and that not true cuz it will
/// shoot up so need a decent eta for time to do that for both amd and
/// nvidia"): it was the pipelines left at the average rate since the pass
/// began, which the fast first seconds made far too short, so it climbed for
/// the whole compile. Now from the recent rate, steady, and "estimating"
/// until it can tell (`super::compile::Eta`).
fn preload_progress(said: &str, pass: u32, secs: u64, eta: &mut super::compile::Eta, now: f64) -> Option<super::Progress> {
    let line = said.lines().rev().find(|l| l.starts_with("PROGRESS preload "))?;
    let mut numbers = line["PROGRESS preload ".len()..].split_whitespace().map(|n| n.trim().parse::<usize>());
    let (Some(Ok(made)), Some(Ok(of))) = (numbers.next(), numbers.next()) else { return None };
    let left = eta.update(now, made as u64, of as u64);
    let detail = format!(
        "{} / {} pipelines ready  \u{00b7}  pass {pass}  \u{00b7}  {}{}",
        super::fmt_num(made),
        super::fmt_num(of),
        super::fmt_elapsed(secs),
        if of > made { format!("  \u{00b7}  {}", super::compile::time_left(left)) } else { String::new() }
    );
    Some(super::Progress {
        step: 1,
        steps: 1,
        title: "Preparing the game's pipelines (the game starts when all are ready)".to_owned(),
        done: made,
        total: of,
        detail,
    })
}

/// What was written to the file at `path` after its first `from` bytes, as
/// text (bad bytes replaced; nothing where it cannot be read).
fn said_since(path: &Path, from: u64) -> String {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut text = Vec::new();
    if let Ok(mut file) = std::fs::File::open(path)
        && file.seek(SeekFrom::Start(from)).is_ok()
    {
        let _ = file.read_to_end(&mut text);
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// The card driver's library in `System32` that a driver install replaces:
/// NVIDIA's `nvapi64.dll`, AMD's `atiadlxx.dll` (its ADL). (Mudskipper(1),
/// merged 2026-12-06.)
fn driver_library(maker: Maker) -> &'static str {
    if maker == Maker::Amd { "atiadlxx.dll" } else { "nvapi64.dll" }
}

/// The launcher's lines for larp started on a card not NVIDIA RTX: an AMD
/// card by Home's Engine choice (`amd_larp`, 2026-12-10) or `MUD_ENGINE=larp`;
/// any other (an older NVIDIA card, Intel's) by the user's routing of
/// 2026-12-06. (Mudskipper(1)'s line, merged 2026-12-06, with the routing's
/// case added.)
fn off_nvidia_line(maker: Maker, amd_larp: bool) -> (String, &'static str) {
    if maker == Maker::Amd && amd_larp {
        (
            "larp on an AMD card (Home's Engine choice: Larp+)".to_owned(),
            "FSR 4 or FSR 3.1 in place of DLSS, FSR frame generation, AMD Anti-Lag 2 in place of Reflex; Home's Engine choice Mudskipper plays Mudskipper",
        )
    } else if maker == Maker::Amd {
        (
            "larp on an AMD card (MUD_ENGINE=larp; larp has not been tried on such a card here)".to_owned(),
            "FSR in place of DLSS, Reflex off; unset MUD_ENGINE for Mudskipper",
        )
    } else {
        (
            "larp on a card not NVIDIA RTX (every card but an AMD one plays larp)".to_owned(),
            "FSR in place of DLSS, Reflex off; MUD_ENGINE=mudskipper plays Mudskipper instead",
        )
    }
}

/// The files under `dir`, in its folders too (larp's blobs).
/// Larp's compiled pipelines on disk: the files of the blob folder it writes
/// now, the `blobs*` folder under `pipelines` written last. Larp scopes the
/// folder by card and driver (`blobs-windows-v1-<adapter>-<driver>-plain`,
/// `larp-gpu` `pipeline/blobs.rs`); the launcher counted `blobs` alone, which
/// larp no longer writes on Windows, until 2026-12-10: the count was always
/// 0, so preload passes ran again whenever the list grew and the compile
/// question's numbers were too high. A driver update starts a new folder,
/// whose count is then the one that matters.
fn blob_count(pipelines: &Path) -> u64 {
    newest_blob_folder(pipelines).map_or(0, |dir| files_under(&dir))
}

/// The `blobs*` folder under `pipelines` written last ([`last_written`]).
fn newest_blob_folder(pipelines: &Path) -> Option<PathBuf> {
    std::fs::read_dir(pipelines)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_string_lossy().starts_with("blobs"))
        .filter_map(|e| Some((last_written(&e.path())?, e.path())))
        .max_by_key(|(when, _)| *when)
        .map(|(_, dir)| dir)
}

/// When a blob folder was last written: its own time or that of the newest
/// of its subfolders (a blob goes into the subfolder of its name's first two
/// digits, which changes that subfolder's time and not the folder's).
fn last_written(dir: &Path) -> Option<std::time::SystemTime> {
    let own = std::fs::metadata(dir).and_then(|m| m.modified()).ok()?;
    let subfolders = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).filter_map(|e| e.metadata().ok()?.modified().ok());
    Some(subfolders.fold(own, std::cmp::max))
}

/// Whether this PC's card runs DLSS frame generation ([`runs_dlss_g`] of its
/// name); in the tests, as every RTX card did before 2026-12-10.
fn this_card_runs_dlss_g() -> bool {
    cfg!(test) || mudskipper_hle::maker::pc().card.as_ref().is_none_or(|(_, name, _)| runs_dlss_g(name))
}

/// Whether an NVIDIA card of this name runs DLSS frame generation: RTX 40
/// and 50 (Ada and Blackwell, the workstation cards by those names too);
/// not RTX 20 and 30 (Turing and Ampere). A name the rule does not read is
/// given the benefit of the doubt, as before.
// (Seen by the launcher's Runtimes page too, which lists DLSS frame
// generation's file only for a card that runs it: `launcher::runtimes`,
// 2026-12-10, the launcher rework; and by `pcchecks`, see `heap_for`.)
pub(super) fn runs_dlss_g(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if upper.contains("ADA") || upper.contains("BLACKWELL") {
        return true;
    }
    // Quadro RTX 4000 ... 8000 are Turing, whatever their number, and every
    // TITAN (TITAN RTX: Turing) is older than RTX 40.
    if upper.contains("QUADRO") || upper.contains("TITAN") {
        return false;
    }
    let Some(at) = upper.find("RTX") else { return true };
    let digits: String = upper[at + 3..].trim_start().chars().take_while(char::is_ascii_digit).collect();
    match digits.len() {
        // GeForce RTX 2060 ... 5090: the generation is the first digit.
        4 => !matches!(digits.as_bytes()[0], b'2' | b'3'),
        // RTX A2000 ... A6000 (Ampere) have a letter first: no digits here.
        _ => !upper[at + 3..].trim_start().starts_with('A'),
    }
}

fn files_under(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { files_under(&e.path()) } else { 1 })
        .sum()
}

/// The system's commit now and its limit now, in bytes.
fn commit() -> Option<(u64, u64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: a plain structure of numbers, its length set as the call asks.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `m` is ours and of the stated length.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then(|| (m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile), m.ullTotalPageFile))
}

/// The most the system can commit: its memory and its page files at their
/// largest (`PagingFiles`, which Windows grows them to as commit rises). 0
/// where a page file is the system's to size or the setting cannot be read:
/// then the limit of the moment is the one kept below.
fn commit_ceiling() -> u64 {
    let Some(setting) = paging_files() else { return 0 };
    let Some(page_mb) = page_files_most(&setting) else { return 0 };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: as in `commit`.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: as in `commit`.
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return 0;
    }
    m.ullTotalPhys + (page_mb << 20)
}

/// The page files Windows is set to make (`PagingFiles`, NUL between the
/// entries), `None` where the setting cannot be read. Taken out of
/// [`commit_ceiling`] on 2026-12-06 so the check before play reads the same
/// (`doctor::system_now`, the master plan's S3.6).
pub(super) fn paging_files() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ, RegGetValueW};
    let key: Vec<u16> = "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Memory Management\0".encode_utf16().collect();
    let value: Vec<u16> = "PagingFiles\0".encode_utf16().collect();
    let mut buffer = vec![0u16; 4096];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: names NUL-ended; the buffer and its size in bytes are ours.
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_MULTI_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size)
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size as usize / 2);
    Some(String::from_utf16_lossy(&buffer))
}

/// The page files' largest sizes in MB, from `PagingFiles` (entries
/// `c:\pagefile.sys 81920 131072`, NUL between); `None` where one is the
/// system's to size (`?:\pagefile.sys`, or sizes of 0) or cannot be read.
fn page_files_most(setting: &str) -> Option<u64> {
    let mut total = 0;
    for entry in setting.split('\0').map(str::trim).filter(|e| !e.is_empty()) {
        if entry.starts_with('?') {
            return None;
        }
        let words: Vec<&str> = entry.split_whitespace().collect();
        let most: u64 = words.get(2)?.parse().ok()?;
        if most == 0 {
            return None;
        }
        total += most;
    }
    Some(total)
}

/// Says, in the launcher's own log, why Mudskipper plays on an NVIDIA RTX
/// card where larp was to (the run's output is Mudskipper's then).
pub(super) fn not_found(why: &str) {
    tracing::warn!(why, "larp's engine not found, Mudskipper plays (MUD_LARP_EXE names larp.exe)");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// larp's `nv-profile` text read for the shader heap, and the size asked
    /// for by card (2026-12-08: an RTX 5080's run removed at the driver's 512).
    #[test]
    fn the_shader_heap_is_read_from_larps_text_and_asked_by_card() {
        assert_eq!(heap_in("larp.exe: in no profile, shader heap not set (the driver's 512 MiB)\n"), Some(None));
        assert_eq!(heap_in("larp.exe: profile \"Larp (shader heap)\", shader heap 2048 MiB (0x80000000)\r\n"), Some(Some(2048)));
        assert_eq!(heap_in("Larp.exe: profile \"x\", shader heap 1024 MiB (0x40000000)"), Some(Some(1024)));
        assert_eq!(heap_in("Error: NVAPI not found\n"), None);
        assert_eq!(heap_for(16_303), 2048);
        assert_eq!(heap_for(12_282), 2048);
        assert_eq!(heap_for(7_956), 1024);
        assert_eq!(heap_for(0), 2048);
    }
    #[test]
    fn caps_map_to_larps_rates() {
        assert_eq!(frame_rate("33.333").0, "30");
        assert_eq!(frame_rate("25.000").0, "40");
        assert_eq!(frame_rate("16.667").0, "60");
        assert_eq!(frame_rate("0.000").0, "uncapped");
        // No cap by default where larp plays (the user, 2026-12-06).
        assert_eq!(frame_rate("12").0, "uncapped");
        // 90, 120 and 144 too (2026-12-08): every cap the launcher offers
        // is one of larp's, by its rate.
        assert_eq!(frame_rate("11.111").0, "90");
        assert_eq!(frame_rate("8.333").0, "120");
        assert_eq!(frame_rate("6.944").0, "144");
        for (ms, name) in super::super::choices::CAPS {
            let rate = frame_rate(ms).0;
            assert!(name.starts_with(rate) || (rate == "uncapped" && name == "Uncapped"), "{ms} {name} {rate}");
        }
    }

    #[test]
    fn a_setting_is_replaced_where_it_is_or_added_under_picture() {
        let file = "; comment\r\n[picture]\r\n\r\n; Upscaler.\r\nupscaler = default\r\nreflex = off ; note\r\n[untested]\r\n";
        let out = set_ini(file, "upscaler", "dlss");
        assert!(out.contains("upscaler = dlss\r\n") && !out.contains("upscaler = default"));
        assert!(out.starts_with("; comment\r\n[picture]\r\n"), "the rest kept");
        let out = set_ini(&out, "reflex", "on");
        assert!(out.contains("reflex = on\r\n") && !out.contains("reflex = off"));
        let out = set_ini(&out, "frame_rate", "60");
        assert!(out.contains("[picture]\r\nframe_rate = 60\r\n"), "a new key under [picture]");
        assert_eq!(set_ini("", "reflex", "on"), "[picture]\r\nreflex = on\r\n");
    }

    // Round 5 R5-5 (2026-12-07): HDR's lines go from larp's files, the rest
    // as it was; a file without one is not rewritten.
    #[test]
    fn hdrs_lines_are_dropped_from_larps_files() {
        let file = "[picture]\r\nhdr = on\r\nreflex = on ; note\r\nHDR_extra = 1\r\n";
        assert_eq!(without_key(file, "hdr").as_deref(), Some("[picture]\r\nreflex = on ; note\r\nHDR_extra = 1\r\n"));
        assert_eq!(without_key("reflex = on\r\n", "hdr"), None);
        assert_eq!(without_key("display_mode = borderless\nhdr_paper_white = 300\n", "hdr_paper_white").as_deref(), Some("display_mode = borderless\n"));
        assert_eq!(LARP_HDR_KEYS.map(|(_, k)| k), ["hdr", "hdr_paper_white"]);
    }

    #[test]
    fn the_launcher_writes_a_setting_only_when_its_own_choice_changes() {
        let own = std::env::temp_dir().join(format!("mud-larp-menu-{}", std::process::id()));
        let file = own.join("data").join("7952987A").join("settings.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[picture]\r\nupscaler_mode = default\r\n").unwrap();
        let pick = |v: &str| {
            vec![ForMenu {
                key: "upscaler_mode",
                value: v.to_owned(),
                switch: "LARP_UPSCALER_SCALE",
                switch_value: "0.667".to_owned(),
                why: "test",
                file: MenuFile::Settings,
            }]
        };
        let mut env = BTreeMap::new();
        hand_to_menu(&own, &pick("ultra quality"), &mut env);
        assert!(std::fs::read_to_string(&file).unwrap().contains("upscaler_mode = ultra quality"));
        // Changed in the game's F1 menu; the launcher's choice the same: kept.
        std::fs::write(&file, "[picture]\r\nupscaler_mode = quality\r\n").unwrap();
        hand_to_menu(&own, &pick("ultra quality"), &mut env);
        assert!(std::fs::read_to_string(&file).unwrap().contains("upscaler_mode = quality\r\n"));
        // The launcher's choice changed: written.
        hand_to_menu(&own, &pick("balanced"), &mut env);
        assert!(std::fs::read_to_string(&file).unwrap().contains("upscaler_mode = balanced"));
        assert!(env.is_empty(), "no switch while there is a file");
        let _ = std::fs::remove_dir_all(&own);
        // No title folder yet: a switch for this run.
        let none = std::env::temp_dir().join(format!("mud-larp-menu-none-{}", std::process::id()));
        hand_to_menu(&none, &pick("quality"), &mut env);
        assert_eq!(env.get("LARP_UPSCALER_SCALE").map(String::as_str), Some("0.667"));
    }

    #[test]
    fn the_menu_file_keeps_one_line_a_key() {
        let out = set_line("display_mode = windowed\nlanguage = en\n", "display_mode", "borderless");
        assert_eq!(out, "display_mode = borderless\nlanguage = en\n");
        assert_eq!(set_line("", "ray_tracing", "0"), "ray_tracing = 0\n");
    }

    #[test]
    fn ray_tracing_the_window_and_the_preset_reach_larp() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ray_tracing: false, borderless: true, graphics: 1, ..Choices::default() };
        c.extra.clear();
        let dir = std::env::temp_dir();
        let larp = Larp { exe: dir.join("larp.exe"), shaders: dir.join("shaders"), official_amd: false };
        let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
        let find = |k: &str| menu.iter().find(|m| m.key == k).unwrap_or_else(|| panic!("{k} not handed on"));
        let rt = find("ray_tracing");
        assert_eq!((rt.value.as_str(), rt.switch_value.as_str(), rt.file), ("0", "off", MenuFile::Menu));
        let window = find("display_mode");
        assert_eq!((window.value.as_str(), window.file), ("borderless", MenuFile::Menu));
        assert_eq!(find("graphics_preset").value, "medium");
        c.ray_tracing = true;
        let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
        assert_eq!(menu.iter().find(|m| m.key == "ray_tracing").unwrap().switch_value, "hardware");
    }

    /// No card safety and no tier is handed to larp (2026-12-08, the user's
    /// word: "remove the card safety feature and the tier system"): no
    /// small-card protection, no RAM tier's pool, no lowered stream budget.
    #[test]
    fn no_card_safety_is_handed_to_larp() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        // The switches that asked for it went with it (2026-12-08): typed
        // in Extra they do nothing, so an old note to a friend cannot bring
        // the starved textures, animations, sound and menus back.
        c.extra = ["MUD_LARP_SMALL_CARD", "MUD_LARP_STREAM_BUDGET", "MUD_RAM_TIER"].map(|k| format!("{k}=1")).join(";");
        let dir = std::env::temp_dir();
        let larp = Larp { exe: dir.join("larp.exe"), shaders: dir.join("shaders"), official_amd: false };
        // Every graphics level and output the launcher offers, at its default
        // and at each other: nothing that holds the textures or the card's
        // memory down goes to larp unless typed in Extra (the user: "make
        // sure this will never happen again, needs to be like larp").
        for graphics in 0..GRAPHICS.len() {
            for output in 0..OUTPUTS.len() {
                let c = Choices { graphics, output, ..c.clone() };
                let (env, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
                for gone in [
                    "LARP_SMALL_CARD",
                    "LARP_TITLE_TEX_POOL_MB",
                    "LARP_KEPT_MIPS_CEILING",
                    "LARP_DSTORAGE_WORKERS",
                    "LARP_TEXTURE_DETAIL",
                    "LARP_MEMORY_GUARD",
                    "LARP_CARD_WINDOWS_MB",
                ] {
                    assert!(!env.contains_key(gone), "{gone}");
                }
                assert!(!menu.iter().any(|m| m.key == "texture_detail" || m.key == "texture_quality"), "a texture setting handed to larp");
                let args: Vec<String> = command(&larp, &c, &dir, &dir, &env).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
                assert!(!args.iter().any(|a| a == "--stream-budget" || a == "--card-budget"), "{args:?}");
            }
        }
    }

    #[test]
    fn page_files_at_their_largest() {
        assert_eq!(page_files_most("c:\\pagefile.sys 81920 131072\0\0"), Some(131_072));
        assert_eq!(page_files_most("c:\\pagefile.sys 81920 131072\0d:\\pagefile.sys 1024 65536\0"), Some(196_608));
        assert_eq!(page_files_most("?:\\pagefile.sys\0"), None, "the system sizes it");
        assert_eq!(page_files_most("c:\\pagefile.sys 0 0\0"), None, "the system sizes it");
        assert_eq!(page_files_most("c:\\pagefile.sys\0"), None);
        assert_eq!(page_files_most(""), Some(0), "no page file");
    }

    #[test]
    fn a_preload_pass_shows_how_many_pipelines_are_ready() {
        let said = "pipelines      made before the title\nPROGRESS preload 1000 88255\nnoise\nPROGRESS preload 22000 88255\n";
        let mut eta = super::super::compile::Eta::default();
        let p = preload_progress(said, 2, 60, &mut eta, 60.0).expect("a count");
        assert_eq!((p.done, p.total), (22_000, 88_255));
        // (2026-12-11: no time from one count, "estimating" until there are
        // 30 seconds of counts; `compile::Eta`.)
        assert!(p.detail.contains("22,000 / 88,255") && p.detail.contains("pass 2") && p.detail.contains("estimating"), "{}", p.detail);
        let mut made = 22_000;
        for s in 61..=100 {
            made += 100;
            let said = format!("PROGRESS preload {made} 88255\n");
            let p = preload_progress(&said, 2, s, &mut eta, s as f64).expect("a count");
            if s == 100 {
                // 62,255 left at 100 a second: about 10 minutes.
                assert!(p.detail.ends_with("about 10 min left"), "{}", p.detail);
            }
        }
        assert!(preload_progress("title boots, no count yet\n", 1, 5, &mut eta, 101.0).is_none());
        assert!(preload_progress("PROGRESS preload x 3\n", 1, 5, &mut eta, 101.0).is_none());
    }

    #[test]
    fn what_larp_said_after_a_place_in_its_log_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preload.log");
        std::fs::write(&path, "pass 1: pipelines: preload done, leaving\n").unwrap();
        let from = std::fs::metadata(&path).unwrap().len();
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut file, b"INFO title: suspending (window closed) routines=2\n").unwrap();
        drop(file);
        let said = said_since(&path, from);
        assert!(said.contains("(window closed)") && !said.contains("preload done"), "{said}");
        assert_eq!(said_since(&dir.path().join("none.log"), 0), "");
    }

    #[test]
    fn a_preload_mark_covers_the_same_larp_driver_and_list() {
        let done = Mark {
            larp: (16_134_144, 0x1234_5678_9abc_def0),
            hashed: true,
            driver: (9_000_000, 1_760_000_000),
            listed: 38_380_959,
            blobs: Some(61_000),
        };
        assert_eq!(Mark::parse(&done.text()), Some(Mark { ..done }));
        assert!(done.covers(&Mark { listed: 38_380_959 + 1_000, ..done }), "a few new pipelines");
        // A hundred or more new ones: passes again, unless play wrote their
        // blobs (2026-12-06: the passes ran after every session).
        let grown = 38_380_959 + PRELOAD_GROWN + 1;
        assert!(!done.covers(&Mark { listed: grown, blobs: Some(100), ..done }), "a hundred or more without blobs");
        assert!(done.covers(&Mark { listed: grown, blobs: Some(61_200), ..done }), "a hundred or more with their blobs");
        assert!(!done.covers(&Mark { larp: (16_134_144, 0x1111), ..done }), "another larp");
        assert!(!done.covers(&Mark { driver: (9_100_000, 1_766_000_000), ..done }), "another driver");
        // A mark written before larp was hashed: the same larp by its size
        // (each launcher unpacks larp anew, with a new time).
        let old = Mark::parse("larp 16134144 1765000000\ndriver 9000000 1760000000\nlisted 38380959\n").unwrap();
        assert!(!old.hashed && old.blobs.is_none());
        assert!(old.covers(&Mark { listed: grown, ..done }), "an older mark, the same larp, blobs that cover the list");
        assert!(!old.covers(&Mark { larp: (16_200_000, 1), ..done }), "an older mark, another larp");
        // S1.3b (2026-12-06): blobs cleared since the passes are lost; a few
        // gone, a mark without a count, or too few to tell, are not.
        assert!(done.blobs_lost(&Mark { blobs: Some(12), ..done }), "the blobs cleared");
        assert!(!done.blobs_lost(&Mark { blobs: Some(60_000), ..done }), "a few gone");
        assert!(!old.blobs_lost(&Mark { blobs: Some(0), ..done }), "an older mark has no count");
        assert!(!Mark { blobs: Some(400), ..done }.blobs_lost(&Mark { blobs: Some(0), ..done }), "too few to tell");
        // This PC's on 2026-12-06: 54,681,259 bytes listed, 88,255 blobs.
        assert!(covered_by_blobs(54_681_259, 88_255));
        assert!(!covered_by_blobs(54_681_259, 60_000));
        assert_eq!(Mark::parse("larp 1 2\nlisted 3\n"), None, "no driver line");
        assert_eq!(Mark::parse("larp x 2\ndriver 1 2\nlisted 3\n"), None);
    }

    #[test]
    fn blobs_are_counted_in_their_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("ab")).unwrap();
        std::fs::write(dir.path().join("ab").join("1"), b"x").unwrap();
        std::fs::write(dir.path().join("2"), b"x").unwrap();
        assert_eq!(files_under(dir.path()), 2);
        assert_eq!(files_under(&dir.path().join("none")), 0);
    }

    /// DLSS frame generation by the card's name: RTX 40 and 50 run it, RTX
    /// 20 and 30 do not (2026-12-10).
    #[test]
    fn dlss_frame_generation_by_the_cards_name() {
        for yes in ["NVIDIA GeForce RTX 4060", "NVIDIA GeForce RTX 5070 Ti", "NVIDIA GeForce RTX 4090 Laptop GPU", "NVIDIA RTX 4000 Ada Generation", "NVIDIA RTX PRO 6000 Blackwell", "Some future card"] {
            assert!(runs_dlss_g(yes), "{yes}");
        }
        for no in ["NVIDIA GeForce RTX 3060", "NVIDIA GeForce RTX 3080 Ti", "NVIDIA GeForce RTX 2070 SUPER", "NVIDIA GeForce RTX 3070 Laptop GPU", "NVIDIA RTX A4000", "Quadro RTX 6000", "NVIDIA TITAN RTX"] {
            assert!(!runs_dlss_g(no), "{no}");
        }
    }

    /// Larp's blobs are counted in its scoped folder, which is all larp
    /// writes on Windows (2026-12-10: the launcher counted `blobs` alone, 0).
    #[test]
    fn blobs_are_counted_in_larps_scoped_folder() {
        let pipelines = tempfile::tempdir().unwrap();
        assert_eq!(blob_count(pipelines.path()), 0, "no blob folder yet");
        let scoped = pipelines.path().join("blobs-windows-v1-0123abcd-0000000000000001-plain");
        std::fs::create_dir_all(scoped.join("ab")).unwrap();
        std::fs::create_dir_all(scoped.join("cd")).unwrap();
        std::fs::write(scoped.join("ab").join("1"), b"x").unwrap();
        std::fs::write(scoped.join("cd").join("2"), b"x").unwrap();
        std::fs::write(pipelines.path().join("created-pipelines.bin"), b"x").unwrap();
        assert_eq!(blob_count(pipelines.path()), 2);
        assert_eq!(newest_blob_folder(pipelines.path()), Some(scoped));
    }

    /// The compile-before-play question's count (2026-12-06): the list's
    /// entries less the blobs on disk; none without a list or where a mark
    /// of finished passes covers it.
    #[test]
    fn the_pipelines_to_compile_are_the_list_less_the_blobs() {
        let home = tempfile::tempdir().unwrap();
        let larp = Larp { exe: home.path().join("larp.exe"), shaders: home.path().join("shaders"), official_amd: false };
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let pipelines = home.path().join("larp").join("cache").join("pipelines");
        assert_eq!(to_compile(&larp, &c, home.path()), 0, "no list: a first start");
        std::fs::create_dir_all(pipelines.join("blobs").join("ab")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 1000) as usize]).unwrap();
        for n in 0..10 {
            std::fs::write(pipelines.join("blobs").join("ab").join(n.to_string()), b"x").unwrap();
        }
        assert_eq!(to_compile(&larp, &c, home.path()), 990);
        let mark = Mark::now(&larp, c.maker, LISTED_EACH * 1000, 10);
        std::fs::write(pipelines.join(PRELOAD_MARK), mark.text()).unwrap();
        assert_eq!(to_compile(&larp, &c, home.path()), 0, "covered by finished passes");
    }

    /// Larp+ for AMD's pipelines are counted too, in its own folder, and its
    /// Play now is always offered (2026-12-11, the user's note: "on larp+ for
    /// amd the compiling pipelines, do it in launcher like nvidia does").
    #[test]
    fn larp_plus_for_amd_counts_its_own_pipelines() {
        let home = tempfile::tempdir().unwrap();
        let larp = Larp { exe: home.path().join("larp.exe"), shaders: home.path().join("shaders"), official_amd: true };
        let c = Choices { maker: Maker::Amd, amd_larp: true, ..Choices::default() };
        assert_eq!(to_compile(&larp, &c, home.path()), 0, "no list: a first start");
        // NVIDIA's folder is not AMD's.
        let nvidia = home.path().join("larp").join("cache").join("pipelines");
        std::fs::create_dir_all(&nvidia).unwrap();
        std::fs::write(nvidia.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 1000) as usize]).unwrap();
        assert_eq!(to_compile(&larp, &c, home.path()), 0);
        let pipelines = home.path().join("larp-amd").join("cache").join("pipelines");
        std::fs::create_dir_all(pipelines.join("blobs-windows-v1-amd").join("ab")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 500) as usize]).unwrap();
        for n in 0..20 {
            std::fs::write(pipelines.join("blobs-windows-v1-amd").join("ab").join(n.to_string()), b"x").unwrap();
        }
        assert_eq!(to_compile(&larp, &c, home.path()), 480);
        assert_eq!(no_play_now(&larp, 1_000_000), None);
        let mark = Mark::now(&larp, c.maker, LISTED_EACH * 500, 20);
        std::fs::write(pipelines.join(PRELOAD_MARK), mark.text()).unwrap();
        assert_eq!(to_compile(&larp, &c, home.path()), 0, "covered by finished passes");
    }

    /// The launcher's cache line on NVIDIA reads larp's own cache (2026-12-08,
    /// the user's "cache is cold" with larp's full): cold with nothing, to
    /// make while pipelines are left, warm when finished passes cover the list.
    #[test]
    fn the_cache_line_reads_larps_own_cache() {
        use super::super::CacheHealth;
        let home = tempfile::tempdir().unwrap();
        let larp = Larp { exe: home.path().join("larp.exe"), shaders: home.path().join("shaders"), official_amd: false };
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!(cache_health(&larp, &c, home.path()), CacheHealth::Cold, "a first start");
        let cache = home.path().join("larp").join("cache");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(cache.join("shaders").join("fa")).unwrap();
        std::fs::write(cache.join("shaders").join("fa").join("1"), b"x").unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 100) as usize]).unwrap();
        std::fs::write(pipelines.join("blobs").join("1"), b"x").unwrap();
        let CacheHealth::NeedsWork(left) = cache_health(&larp, &c, home.path()) else { panic!("pipelines left to make") };
        assert_eq!((left.used_total, left.used_missing, left.shaders_count), (100, 99, 1));
        let mark = Mark::now(&larp, c.maker, LISTED_EACH * 100, 1);
        std::fs::write(pipelines.join(PRELOAD_MARK), mark.text()).unwrap();
        let CacheHealth::Warm(all) = cache_health(&larp, &c, home.path()) else { panic!("all made") };
        assert_eq!((all.used_total, all.used_missing), (100, 0));
    }

    /// The launcher's frame cap follows one the game's F1 menu changed since
    /// the launcher last wrote one, and then a cap changed in the launcher is
    /// written again (2026-12-11, the user: "needs to be on same switch").
    #[test]
    fn the_launchers_frame_cap_follows_f1s() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("larp");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        let mut c = Choices { maker: Maker::NvidiaRtx, cap: "16.667".into(), ..Choices::default() };
        // Nothing written by the launcher yet: its own cap stands.
        std::fs::write(&settings, "[picture]\r\nframe_rate = 120\r\n").unwrap();
        assert!(!follow_menu(&mut c, home.path()));
        assert_eq!(c.cap, "16.667");
        // The launcher wrote 60, F1 then chose 120: the launcher shows 120.
        std::fs::write(own.join(MENU_MARK), "frame_rate = 60\r\nresolution = 1920x1080\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.cap, "8.333");
        assert_eq!(written_last(&own).get("frame_rate").map(String::as_str), Some("120"));
        assert_eq!(written_last(&own).get("resolution").map(String::as_str), Some("1920x1080"), "the other keys kept");
        assert!(!follow_menu(&mut c, home.path()), "once");
        // Choosing 60 in the launcher again now differs from the mark, so
        // it is written to the game's file.
        c.cap = "16.667".into();
        let (_, _, menu) = larp_env(&c, &Larp { exe: PathBuf::new(), shaders: PathBuf::new(), official_amd: false }, home.path(), Path::new(""));
        let mut env = BTreeMap::new();
        hand_to_menu(&own, &menu, &mut env);
        assert_eq!(ini_value(&std::fs::read_to_string(&settings).unwrap(), "frame_rate").as_deref(), Some("60"));
        // F1's 20 and uncapped.
        std::fs::write(&settings, "[picture]\r\nframe_rate = 20\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((c.cap.as_str(), frame_rate(&c.cap).0), ("50.000", "20"));
        std::fs::write(&settings, "[picture]\r\nframe_rate = uncapped\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.cap, super::super::choices::UNCAPPED);
        // Mudskipper's own engine is not larp's: nothing read.
        let mut amd = Choices { maker: Maker::Amd, amd_larp: false, cap: "16.667".into(), ..Choices::default() };
        assert!(!follow_menu(&mut amd, home.path()));
        // Larp+ for AMD: its own folder, and its 240 is uncapped.
        let amd_own = home.path().join("larp-amd");
        std::fs::create_dir_all(amd_own.join("data").join("T")).unwrap();
        std::fs::write(amd_own.join(MENU_MARK), "frame_rate = 60\r\n").unwrap();
        std::fs::write(amd_own.join("data").join("T").join("settings.ini"), "[picture]\r\nframe_rate = 240\r\n").unwrap();
        amd.amd_larp = true;
        assert!(follow_menu(&mut amd, home.path()));
        assert_eq!(amd.cap, super::super::choices::UNCAPPED);
        assert_eq!(cap_of_rate("40", Maker::Amd).as_deref(), Some("25.000"));
        assert_eq!(cap_of_rate("fast", Maker::NvidiaRtx), None);
    }

    /// The other choices the launcher shares with larp's F1 menu follow it
    /// too (2026-12-11, the user: "the fps cap in the f1 menu doesnt work
    /// needs to be same switch as launcher": F1 had turned frame generation
    /// off while the launcher still showed 2x); one the launcher cannot hold
    /// is left.
    #[test]
    fn the_launchers_shared_choices_follow_f1s() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("larp");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        let mut c = Choices { maker: Maker::NvidiaRtx, fsr: 1, framegen: true, framegen_times: 2, reflex: 1, ..Choices::default() };
        std::fs::write(own.join(MENU_MARK), "frame_generation = 2x\r\nupscaler_mode = quality\r\nreflex = on\r\n").unwrap();
        std::fs::write(&settings, "[picture]\r\nframe_generation = off\r\nupscaler_mode = balanced\r\nreflex = boost\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((c.framegen, c.fsr, c.reflex), (false, 2, 2));
        let last = written_last(&own);
        assert_eq!(
            (last["frame_generation"].as_str(), last["upscaler_mode"].as_str(), last["reflex"].as_str()),
            ("off", "balanced", "boost")
        );
        // 3x from F1: the launcher's 3x.
        std::fs::write(&settings, "[picture]\r\nframe_generation = 3x\r\nupscaler_mode = balanced\r\nreflex = boost\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((c.framegen, c.framegen_times), (true, 3));
        // A word the launcher has no choice for: left as it is.
        std::fs::write(&settings, "[picture]\r\nframe_generation = 3x\r\nupscaler_mode = balanced\r\nreflex = sometimes\r\n").unwrap();
        assert!(!follow_menu(&mut c, home.path()));
        assert_eq!(c.reflex, 2);
        // The upscaler off in F1: off in the launcher, and the mode left in
        // F1's file does not turn it back on.
        std::fs::write(own.join(MENU_MARK), "upscaler = fsr\r\nupscaler_mode = performance\r\n").unwrap();
        std::fs::write(&settings, "[picture]\r\nupscaler = off\r\nupscaler_mode = balanced\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.fsr, 0);
        // Back on in F1: its mode with it, though the mode is the one the
        // launcher last wrote.
        std::fs::write(&settings, "[picture]\r\nupscaler = fsr\r\nupscaler_mode = performance\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((c.fsr, c.dlss), (3, false));
    }

    /// Larp's fix for blocky sun shadows goes to its settings file on an
    /// NVIDIA RTX card, and only there (2026-12-08).
    #[test]
    fn an_nvidia_card_gets_larps_sun_shadow_fix() {
        let dir = std::env::temp_dir();
        let larp = Larp { exe: dir.join("larp.exe"), shaders: dir.join("shaders"), official_amd: false };
        for (maker, fixed) in [(Maker::NvidiaRtx, true), (Maker::Other, false), (Maker::Amd, false)] {
            let mut c = Choices { maker, ..Choices::default() };
            c.extra.clear();
            let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
            for (key, value) in SUN_SHADOW_FIX {
                let found = menu.iter().find(|m| m.key == key);
                assert_eq!(found.map(|m| m.value.as_str()), fixed.then_some(value), "{maker:?} {key}");
                assert!(found.is_none_or(|m| matches!(m.file, MenuFile::Settings)), "{key}: larp's settings file");
            }
        }
        // Ray-traced sun and local shadows at the console's low on an NVIDIA
        // RTX card at any level (2026-12-08); as the level has them elsewhere.
        assert_eq!(rt_settings(3)[0], ("rt_directional_shadows", "high"));
        for (maker, sun) in [(Maker::NvidiaRtx, "low"), (Maker::Other, "high")] {
            let mut c = Choices { maker, ray_tracing: true, rt_level: 3, ..Choices::default() };
            c.extra.clear();
            let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.clone());
            assert_eq!(value("rt_directional_shadows").as_deref(), Some(sun), "{maker:?}");
            assert_eq!(value("rt_local_shadows").as_deref(), Some(sun), "{maker:?}");
            assert_eq!(value("rt_dynamic_shadows").as_deref(), Some("on"), "{maker:?}: the level's own");
        }
    }

    /// Play now's memory check: room for the pipelines at [`FRESH_COMMIT`]
    /// each, or why not; never offered where the commit cannot be read.
    #[test]
    fn play_now_is_offered_only_where_the_pipelines_fit() {
        assert!(fits(0, Some(0)).is_ok());
        let why = fits(u64::MAX / FRESH_COMMIT, Some(0)).unwrap_err();
        assert!(why.starts_with("Play now is not offered") && why.contains("Compile now"), "{why}");
        assert!(fits(1, None).is_err());
    }

    #[test]
    fn only_larp_names_are_handed_on() {
        let t = typed("MUD_NV_ENGINE=larp; larp_sharpening = 0.2\nLARP_TEXTURE_DETAIL=1;LARP_BAD-NAME=1; junk");
        assert_eq!(t.len(), 2);
        assert_eq!(t["LARP_SHARPENING"], "0.2");
        assert_eq!(t["LARP_TEXTURE_DETAIL"], "1");
    }

    #[test]
    fn only_an_amd_card_plays_mudskipper() {
        let c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(!chosen(&c), "an AMD card keeps Mudskipper");
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, ..Choices::default() };
            assert!(chosen(&c), "{maker:?} plays larp");
        }
        // The cards of the friends' PCs, as their names read.
        for (vendor, name, larp) in [
            (0x10de, "NVIDIA GeForce RTX 4070", true),
            (0x10de, "NVIDIA GeForce RTX 4070 Laptop GPU", true),
            (0x10de, "NVIDIA GeForce GTX 1660 SUPER", true),
            (0x8086, "Intel(R) Arc(TM) A770 Graphics", true),
            (0x1002, "AMD Radeon RX 9070 XT", false),
            (0x1002, "AMD Radeon RX 7900 XTX", false),
        ] {
            let c = Choices { maker: Maker::of(vendor, name), ..Choices::default() };
            assert_eq!(chosen(&c), larp, "{name}");
        }
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert!(chosen(&c));
        let c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_NV_ENGINE=mudskipper".into(), ..Choices::default() };
        assert!(!chosen(&c), "switched off");
    }

    /// Home's Engine choice on an AMD card (2026-12-10): Larp plays larp,
    /// Mudskipper (the default) Mudskipper; no other card reads it.
    #[test]
    fn an_amd_card_plays_the_engine_chosen() {
        if std::env::var_os("MUD_ENGINE").is_some() {
            return;
        }
        let amd = |amd_larp| Choices { maker: Maker::Amd, amd_larp, ..Choices::default() };
        assert!(chosen(&amd(true)), "Larp chosen");
        assert!(!chosen(&amd(false)), "Mudskipper chosen");
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            assert!(chosen(&Choices { maker, amd_larp: false, ..Choices::default() }), "{maker:?}");
        }
        // MUD_ENGINE still goes first; MUD_NV_ENGINE is NVIDIA's side's alone.
        assert!(!decide(Maker::Amd, true, Some("mudskipper"), None));
        assert!(decide(Maker::Amd, false, Some("larp"), None));
        assert!(decide(Maker::Amd, true, None, Some("mudskipper")));
        assert!(!decide(Maker::NvidiaRtx, true, None, Some("mudskipper")));
    }

    #[test]
    fn mud_engine_picks_the_engine_on_any_card() {
        use Maker::{Amd, NvidiaRtx, Other};
        // (maker, MUD_ENGINE, MUD_NV_ENGINE) -> larp plays
        let cases = [
            // Unset: as before, larp on every card but an AMD one (the
            // user's routing of 2026-12-06).
            (Amd, None, None, false),
            (Other, None, None, true),
            (Other, None, Some("mudskipper"), false),
            (NvidiaRtx, None, None, true),
            (Amd, None, Some("mudskipper"), false),
            (NvidiaRtx, None, Some("mudskipper"), false),
            (NvidiaRtx, None, Some("larp"), true),
            // MUD_ENGINE=larp: larp on any card, over MUD_NV_ENGINE.
            (Amd, Some("larp"), None, true),
            (Other, Some(" LARP "), None, true),
            (NvidiaRtx, Some("larp"), None, true),
            (NvidiaRtx, Some("larp"), Some("mudskipper"), true),
            (Amd, Some("larp"), Some("mudskipper"), true),
            // MUD_ENGINE=mudskipper: Mudskipper on any card.
            (NvidiaRtx, Some("mudskipper"), None, false),
            (NvidiaRtx, Some("Mudskipper"), Some("larp"), false),
            (Amd, Some("mudskipper"), None, false),
            (Other, Some("mudskipper"), None, false),
            // Another word: as unset.
            (NvidiaRtx, Some("junk"), None, true),
            (Amd, Some(""), None, false),
            (NvidiaRtx, Some("junk"), Some("mudskipper"), false),
        ];
        for (maker, engine, nv, larp) in cases {
            assert_eq!(decide(maker, false, engine, nv), larp, "{maker:?} MUD_ENGINE={engine:?} MUD_NV_ENGINE={nv:?}");
        }
        // Typed in the launcher's own settings.
        if std::env::var_os("MUD_ENGINE").is_none() && std::env::var_os("MUD_NV_ENGINE").is_none() {
            let c = Choices { maker: Amd, extra: "MUD_ENGINE=larp".into(), ..Choices::default() };
            assert!(chosen(&c));
            let c = Choices { maker: NvidiaRtx, extra: "MUD_ENGINE=mudskipper".into(), ..Choices::default() };
            assert!(!chosen(&c));
        }
    }

    #[test]
    fn larp_on_an_amd_card_gets_fsr_and_no_reflex() {
        let dir = std::env::temp_dir();
        let larp = Larp { exe: dir.join("larp.exe"), shaders: dir.join("shaders"), official_amd: false };
        for maker in [Maker::Amd, Maker::Other] {
            let mut c = Choices { maker, fsr: 1, framegen: true, dlss: true, ..Choices::default() };
            c.extra.clear();
            c.series_s = false;
            let (env, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.as_str());
            assert_eq!(value("upscaler"), Some("fsr"), "{maker:?}");
            assert_eq!(value("frame_generator"), Some("fsr"), "{maker:?}");
            assert_eq!(value("reflex"), Some("off"), "{maker:?}");
            assert!(!env.contains_key("LARP_DLSS_PATH"), "{maker:?}");
        }
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        c.extra.clear();
        let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
        assert_eq!(menu.iter().find(|m| m.key == "reflex").map(|m| m.value.as_str()), Some("on"));
        assert_eq!(driver_library(Maker::Amd), "atiadlxx.dll");
        assert_eq!(driver_library(Maker::NvidiaRtx), "nvapi64.dll");
        assert!(off_nvidia_line(Maker::Amd, false).0.contains("AMD"));
        assert!(off_nvidia_line(Maker::Amd, true).0.contains("Engine choice"));
        assert!(off_nvidia_line(Maker::Other, false).1.contains("MUD_ENGINE=mudskipper"));
    }

    /// Larp on an AMD card by Home's Engine choice (2026-12-10): FSR 4 or 3.1
    /// as chosen in larp's menu file, FSR's frame generation at 2x at most,
    /// AMD Anti-Lag 2 as chosen, Reflex off; no NVIDIA fix for shadows.
    #[test]
    fn larp_on_an_amd_card_gets_its_fsr_version_and_anti_lag() {
        let dir = std::env::temp_dir();
        let larp = Larp { exe: dir.join("larp.exe"), shaders: dir.join("shaders"), official_amd: false };
        let mut c = Choices { maker: Maker::Amd, amd_larp: true, fsr: 2, framegen: true, framegen_times: 4, antilag: true, ..Choices::default() };
        c.extra.clear();
        c.series_s = false;
        for (fsr4, version) in [(true, "4"), (false, "3.1")] {
            c.fsr4 = fsr4;
            let (env, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
            let entry = |k: &str| menu.iter().find(|m| m.key == k);
            let fsr_version = entry("fsr_version").expect("the FSR version");
            assert_eq!((fsr_version.value.as_str(), fsr_version.switch, fsr_version.file), (version, "LARP_FSR_VERSION", MenuFile::Menu));
            assert_eq!(entry("frame_generation").map(|m| m.value.as_str()), Some("2x"));
            assert_eq!(entry("frame_generator").map(|m| m.value.as_str()), Some("fsr"));
            assert_eq!(entry("antilag2").map(|m| (m.value.as_str(), m.switch)), Some(("on", "LARP_ANTILAG2")));
            assert_eq!(entry("reflex").map(|m| m.value.as_str()), Some("off"));
            assert!(!env.contains_key("LARP_DLSS_PATH"));
            assert!(SUN_SHADOW_FIX.iter().all(|(k, _)| entry(k).is_none()), "NVIDIA's shadow fix");
        }
        c.antilag = false;
        let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
        assert_eq!(menu.iter().find(|m| m.key == "antilag2").map(|m| m.value.as_str()), Some("off"));
        // Upscaler off: no FSR version handed over.
        c.fsr = 0;
        let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
        assert!(menu.iter().all(|m| m.key != "fsr_version"));
        // NVIDIA's runs hand over neither (2026-12-10: unchanged there).
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let mut c = Choices { maker, fsr: 2, ..Choices::default() };
            c.extra.clear();
            let (_, _, menu) = larp_env(&c, &larp, &dir, &dir.join("fsr"));
            assert!(menu.iter().all(|m| m.key != "fsr_version" && m.key != "antilag2"), "{maker:?}");
        }
    }

    /// Larp+ on an AMD card is larp's official AMD release (2026-12-11): its
    /// `launch.ps1`'s switches only, 3.1 frame generation on an RX 9000 card,
    /// Extra last; nothing of our build's (`LARP_SHADER_OPT`, menu values).
    #[test]
    fn larp_on_an_amd_card_starts_as_larps_amd_package() {
        let dir = std::env::temp_dir();
        let fsr = dir.join("fidelityfx");
        let mut c = Choices { maker: Maker::Amd, amd_larp: true, ..Choices::default() };
        c.extra.clear();
        let own = dir.join("larp-amd");
        let (env, said) = amd_env(&c, &own, &fsr, "AMD Radeon RX 9070 XT");
        let get = |k: &str| env.get(k).map(String::as_str);
        assert_eq!(get("LARP_CACHE_DIR"), Some(own.join("cache").to_str().unwrap()));
        assert_eq!(get("LARP_DATA_DIR"), Some(own.join("data").to_str().unwrap()));
        assert_eq!(get("LARP_FSR_PATH"), Some(fsr.to_str().unwrap()));
        for (k, v) in [("LARP_DS_TRIGGERS", "1"), ("LARP_PROMPTS", "auto"), ("LARP_TRAINER", "1"), ("LARP_FSR_FG_VERSION", "3.1")] {
            assert_eq!(get(k), Some(v), "{k}");
        }
        assert!(matches!(get("LARP_FRAME_RATE"), Some("30" | "40" | "60")));
        assert_eq!(env.len(), 8, "{env:?}");
        assert_eq!(said.len(), env.len());
        assert!(!env.contains_key("LARP_SHADER_OPT") && !env.contains_key("LARP_SHADER_REPLACE"));
        // Not an RX 9000: the newest frame generation, as its options.ini's default.
        let (env, _) = amd_env(&c, &own, &fsr, "AMD Radeon RX 7900 XTX");
        assert!(!env.contains_key("LARP_FSR_FG_VERSION"));
        // Extra wins.
        c.extra = "LARP_FSR_FG_VERSION=default; LARP_HDR=1".to_owned();
        let (env, _) = amd_env(&c, &own, &fsr, "AMD Radeon RX 9070");
        assert_eq!(env.get("LARP_FSR_FG_VERSION").map(String::as_str), Some("default"));
        assert_eq!(env.get("LARP_HDR").map(String::as_str), Some("1"));
        // The names: RX 9000 by its four digits.
        for (name, is) in [("AMD Radeon RX 9070 XT", true), ("AMD Radeon RX 9060 XT", true), ("AMD Radeon RX 7900 XT", false), ("AMD Radeon RX 6800", false), ("AMD Radeon(TM) Graphics", false), ("", false)] {
            assert_eq!(rx9000(name), is, "{name}");
        }
        // The Play help shows these switches on an AMD card.
        assert!(passed(&Choices { maker: Maker::Amd, amd_larp: true, ..Choices::default() }).iter().any(|s| s == "LARP_TRAINER=1"));
    }

    #[test]
    fn saves_are_copied_once_and_only_read() {
        let home = tempfile::tempdir().unwrap();
        let save = home.path().join("data").join("7952987A").join("saves").join("u").join("v1");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("0"), b"progress").unwrap();
        let to = home.path().join("larp").join("data");
        let c = Choices::default();
        let done = seed_saves(&c, home.path(), &to);
        assert_eq!(done, ["7952987A saves: 1 files"]);
        assert_eq!(std::fs::read(to.join("7952987A").join("saves").join("u").join("v1").join("0")).unwrap(), b"progress");
        // Larp's own now: not copied over again.
        std::fs::write(to.join("7952987A").join("saves").join("u").join("v1").join("0"), b"larp's").unwrap();
        assert!(seed_saves(&c, home.path(), &to).is_empty());
        assert_eq!(std::fs::read(save.join("0")).unwrap(), b"progress");
    }
}
