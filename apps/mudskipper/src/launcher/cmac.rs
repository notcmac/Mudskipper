//! The CMAC Engine: how the launcher starts it, on every card. It started from CNF-Larp
//! and is built from its own source in `nvidia/cmac` (its own workspace).
//!
//! One engine since 2026-12-22 (PR #15): NVIDIA cards played it from 2026-12-05,
//! every other card but AMD's from 2026-12-06, and AMD cards played Mudskipper's
//! own engine until CMAC ran on Radeon cards too and that engine was taken out.
//! What differs by the card is said where it is chosen ([`Maker`]): DLSS and Reflex
//! on an NVIDIA RTX card; FSR, its frame generation and Anti-Lag 2 on an AMD one;
//! FSR elsewhere. `MUD_ENGINE` and `MUD_NV_ENGINE`, which picked the engine, are
//! read by nothing now. The launcher carries the engine built in ([`pack`]); one
//! built without it says so at Play.
//!
//! Cmac is started as its own package starts it (`launch.ps1`: `run <game>
//! --execute -- -skipToIIS`: straight to loading; see [`command`]), with the
//! launcher's choices given as cmac's
//! switches ([`cmac_env`]). Its cache and its saves are its own, under
//! `%LOCALAPPDATA%\mudskipper\cmac`: the saves are copied from Mudskipper's
//! the first time ([`seed_saves`]), and Mudskipper's are never written.
//!
//! CMAC Engine (2026-12-12, CMAC wherever the launcher named
//! the engine by its old name): what this module writes to the run's log and
//! the console names the engine CMAC. Later the same day the rest took the
//! name too: the exe (`cmac.exe`), its folders under `%LOCALAPPDATA%\mudskipper`,
//! the `CMAC_` switches and the marker files (`super::legacy` moves what an
//! older launcher kept). `mudskipper.exe` keeps its name.
//!
//! Before play, cmac's pipelines are made in passes of their own process
//! ([`preload`]): NVIDIA's shader compiler keeps what it took for each one
//! until the process ends, more than a PC can commit for the title's set.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::HWND;

// (`ANTILAG` went with CMAC for AMD's Anti-Lag 2, 2026-12-11, and is back since 2026-12-22.)
use super::settings_file;
use super::choices::{ANTILAG, Choices, DRAW, GRAPHICS, Maker, NEURAL, OUTPUTS, PERF_OVERLAY, PROFILE_SCALES, REFLEX, RT_LEVELS, SHARPEN};

// 2026-12-17. Ready Check may translate in advance. Play joins that pass
// before changing settings, importing saves or starting another engine.
mod drivertidy;
mod preparation;
pub(super) use preparation::{prepare_early, preparing_early, request_reprepare, stop_preparing};

/// CMAC Native, the second engine to choose (2026-12-28): this one with its native parts on.
pub(super) mod native;

// (Cache packs, 2026-12-22: Settings > Advanced.)
pub(super) mod cachepack;

// (The AMD speed plan's sc-barriers-19: Play's passes before the Benchmark flights, AMD only.)
pub(super) mod bench_drain;
// (The AMD speed plan's sc-streaming-25: the previous run's report written before the start.)
pub(super) mod bb_report;

/// What cmac needs to start: its program, beside it `D3D12\D3D12Core.dll`
/// (the Agility SDK runtime its exports name, `nvidia/cmac/apps/cmac/src/
/// agility.rs`), and its replacement shaders' folder.
pub(super) struct Cmac {
    // 2026-12-17. The Mods page derives its paths from the resolved engine.
    pub(super) exe: PathBuf,
    shaders: PathBuf,
}

/// Whether cmac's shaders are prepared in a pass of their own before play,
/// with the Full, Balanced and Fast choice (2026-12-17): on an NVIDIA RTX
/// card, and on an AMD card since 2026-12-22 (one engine for both makers).
/// The pass makes the real host device (`cmac-gpu` `prepare_shader_device`),
/// so its translations carry the AMD host's workarounds and cache keys, the
/// same as the game's.
pub(super) fn prepares_offline(maker: Maker) -> bool {
    matches!(maker, Maker::NvidiaRtx | Maker::Amd)
}

/// Why the game cannot start on this PC's AMD card, or `None` where it can
/// (2026-12-22, one engine for both makers): cmac needs an RDNA 2 or newer
/// Radeon (RX 6000, 7000, 9000, or a Ryzen's RDNA 2/3 graphics) for its mesh
/// shaders, enhanced barriers and DirectX 12 Ultimate features, and
/// Mudskipper's own AMD engine is no longer started in its place.
pub(super) fn amd_cannot_play(c: &Choices) -> Option<super::Refused> {
    if c.maker != Maker::Amd {
        return None;
    }
    let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, _)| name.clone()).unwrap_or_default();
    amd_card_refusal(&card)
}

/// [`amd_cannot_play`] for a card of `name`: refused where the name says it is
/// older than RDNA 2 (RX 5000 = RDNA 1; RX 400/500, Vega, Radeon VII, R9/R7/R5,
/// HD; Radeon Pro W5000); any other name, RDNA 2 on or not known, plays, and
/// cmac itself says what its device lacks.
fn amd_card_refusal(name: &str) -> Option<super::Refused> {
    let upper = name.to_ascii_uppercase();
    let rx_digits = upper.find("RX ").map(|at| upper[at + 3..].chars().take_while(char::is_ascii_digit).collect::<String>());
    let old = match rx_digits.as_deref() {
        // RX 5300 to 5700 (RDNA 1); RX 460 to 590, 550, 640 (Polaris and older).
        Some(d) if d.len() == 4 && d.starts_with('5') => true,
        Some(d) => d.len() == 3,
        None => false,
    } || upper.contains("VEGA")
        || upper.contains("RADEON VII")
        || upper.contains("PRO W5")
        || [" R9 ", " R7 ", " R5 ", " HD "].iter().any(|w| format!(" {upper} ").contains(w));
    old.then(|| super::Refused::new("launcher.pop.failed.play.old_card", name))
}

// Seen by the launcher too, for AMD's FidelityFX files it now carries in a
// pack (`launcher::fidelityfx`, 2026-12-08).
pub(super) mod pack;

/// Cmac's files: `MUD_CMAC_EXE`, else the ones built into this program,
/// unpacked under `%LOCALAPPDATA%\mudskipper\cmac-engine` ([`pack`]), else
/// `cmac\cmac.exe` beside this program, else the build tree's
/// (`..\..\nvidia\cmac\target\release\cmac.exe` from `target\release`). Why
/// not, where none is complete.
///
/// The built-in cmac first since 2026-12-07 (it came after the two folders
/// before). One PC still had a `cmac\cmac.exe` of 2026-12-06 beside
/// the launcher, from when cmac was copied into the game's folder by hand;
/// it was found first, so every new launcher ran that old cmac. It has no
/// play-while-compiling, so with "Always compile pipelines before playing"
/// off the launcher passed `CMAC_PLAY_COMPILE=1` and the old cmac ignored it,
/// holding the pad at the start screen until every pipeline was made.
/// The cmac built with this launcher always goes with it now;
/// `MUD_CMAC_EXE` still names another one.
pub(super) fn find(here: &Path) -> Result<Cmac, String> {
    let mut looked = Vec::new();
    if let Some(named) = std::env::var_os("MUD_CMAC_EXE").filter(|v| !v.is_empty()).map(PathBuf::from) {
        match complete(named) {
            Ok(cmac) => return Ok(cmac),
            Err(why) => looked.push(why),
        }
    }
    match super::home().and_then(|home| pack::unpacked(&home)) {
        Ok(Some(exe)) => match complete(exe) {
            Ok(cmac) => {
                // (Our own folder alone: a named or a built engine keeps its files as they are.)
                if let Some(Err(e)) = cmac.exe.parent().map(pack::vcrt_beside) {
                    tracing::warn!(error = %format!("{e:#}"), "Microsoft's Visual C++ runtime beside the engine");
                }
                return Ok(cmac);
            }
            Err(why) => looked.push(why),
        },
        Ok(None) => looked.push("no CMAC files built into this program".to_owned()),
        Err(e) => looked.push(format!("CMAC's files built into this program could not be unpacked: {e:#}")),
    }
    let beside = here.join("cmac").join("cmac.exe");
    let tree = here.join("..").join("..").join("nvidia").join("cmac").join("target").join("release").join("cmac.exe");
    for exe in [beside, tree] {
        match complete(exe) {
            Ok(cmac) => return Ok(cmac),
            Err(why) => looked.push(why),
        }
    }
    Err(looked.join("; "))
}


impl Cmac {
    /// Where its program and shaders are, in a line.
    pub(super) fn describe(&self) -> String {
        format!("{} (shaders: {})", self.exe.display(), self.shaders.display())
    }

    /// Its own folder under the launcher's `home`: its cache, saves and
    /// settings (`home\cmac`; CMAC for AMD's `home\larp-amd` went with it on
    /// 2026-12-11).
    fn own(&self, home: &Path) -> PathBuf {
        home.join("cmac")
    }
}

/// Cmac at `exe` with what it needs beside it; why not otherwise.
fn complete(exe: PathBuf) -> Result<Cmac, String> {
    let Some(dir) = exe.parent().filter(|_| exe.is_file()) else {
        return Err(format!("{}: not there", exe.display()));
    };
    if !dir.join("D3D12").join("D3D12Core.dll").is_file() {
        return Err(format!("{}: no D3D12\\D3D12Core.dll beside it (the Agility SDK runtime, 1.620)", exe.display()));
    }
    // Cmac's own search looks beside the program and two folders up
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
    Ok(Cmac { exe, shaders })
}

/// Cmac's frame-rate cap for the launcher's cap, and why: the same (30, 40,
/// 60), else `uncapped`, the default where cmac plays (2026-12-06:
/// no frame cap on NVIDIA, as an option). Merged 2026-12-06 from
/// both sides: Mudskipper(1)'s function with cmac's own word `uncapped`
/// (ours wrote `none`, which cmac's settings do not take, so the title's own
/// cap stayed), and ours' default of no cap where Mudskipper(1) had 60.
/// By the cap's rate since 2026-12-08, when 90, 120 and 144 came in
/// (`choices::CAPS`): cmac's own choices, which count the frames shown with frame
/// generation (`cmac_gpu::frame::cap`).
fn frame_rate(cap: &str) -> (&'static str, &'static str) {
    let rate = cap.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && *ms > 0.0).map(|ms| (1000.0 / ms).round() as u32);
    match rate {
        // 20, cmac's F1's lowest, read back from it since 2026-12-11 ([`follow_menu`]):
        // handed on as 20, not uncapped.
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

/// The `CMAC_*` names typed in the launcher's own settings (`NAME=value`
/// with `;` between), handed on as they are; Mudskipper's `MUD_` ones are
/// not cmac's.
///
/// A name typed under the engine's old prefix (from before 2026-12-12, when
/// every switch took the CMAC Engine's `CMAC_` name) is handed on as its
/// `CMAC_` name (`super::legacy::switch`); a `CMAC_` name wins over an old
/// one when both are typed.
fn typed(extra: &str) -> BTreeMap<String, String> {
    let pairs: Vec<(String, String)> = extra
        .split([';', '\n'])
        .filter_map(|part| part.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_owned()))
        .collect();
    let whole = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut out = BTreeMap::new();
    for (k, v) in pairs.iter().filter_map(|(k, v)| super::legacy::switch(k).map(|k| (k, v))) {
        out.insert(k, v.clone());
    }
    for (k, v) in pairs.iter().filter(|(k, _)| k.strip_prefix("CMAC_").is_some_and(whole)) {
        out.insert(k.clone(), v.clone());
    }
    out
}

/// The folder of NVIDIA's DLSS models (`nvngx_dlss.dll`, and
/// `nvngx_dlssg.dll` for frame generation): Mudskipper's DLSS folder, as
/// the launcher keeps it (`MUD_DLSS_DIR`, else `dlss` beside the program).
fn dlss_folder(c: &Choices) -> Option<PathBuf> {
    let named = c.settings(false).get("MUD_DLSS_DIR").cloned().or_else(|| std::env::var("MUD_DLSS_DIR").ok());
    let dir = named.filter(|v| !v.trim().is_empty()).map(PathBuf::from).or_else(crate::launcher::pc::dlss::folder)?;
    dir.join("nvngx_dlss.dll").is_file().then_some(dir)
}

/// NVIDIA's DLSS files carried in this program, unpacked under `home`
/// (`launcher::provide_dlss` points `MUD_DLSS_DIR` at them where the PC has
/// none; 2026-12-06).
pub(super) fn packed_dlss(home: &Path) -> Result<Option<PathBuf>> {
    pack::dlss_unpacked(home)
}

/// Cmac's upscaler mode (its `upscaler_mode` values) for the launcher's
/// upscaler profile `fsr` (an index into `PROFILES`): Quality, Balanced,
/// Performance, Ultra Quality by name (cmac's Ultra Quality renders at 0.77
/// of each side; offered again where cmac plays since 2026-12-07,
/// `choices::profiles_for`).
pub(super) fn upscaler_mode(fsr: usize) -> &'static str {
    match fsr {
        1 => "quality",
        2 => "balanced",
        3 => "performance",
        // Cmac's native and ultra performance (2026-12-08, `choices::NV_LADDER`).
        5 => "native",
        6 => "ultra performance",
        _ => "ultra quality",
    }
}

/// Cmac's `frame_generation` value for the launcher's frames shown to each of the game's
/// (`Choices::framegen_times`): `2x` to `6x`. 5x and 6x are values of cmac's row since
/// 2026-12-22; cmac holds what it generates to what the card and its driver give and says
/// so in the row's status line (F1). Anything under 3 is 2x, as before.
fn frame_generation_word(times: u8) -> &'static str {
    match times {
        6.. => "6x",
        5 => "5x",
        4 => "4x",
        3 => "3x",
        _ => "2x",
    }
}

#[cfg(test)]
#[test]
fn the_frames_shown_are_cmacs_words_up_to_six_times() {
    for (times, word) in [(0u8, "2x"), (1, "2x"), (2, "2x"), (3, "3x"), (4, "4x"), (5, "5x"), (6, "6x"), (7, "6x"), (255, "6x")] {
        assert_eq!(frame_generation_word(times), word, "{times}");
    }
}

/// One of the launcher's choices for cmac's own settings files (the F1
/// menu's): the file's key, the value (as the file writes it) and the
/// `CMAC_*` switch for the same thing, used when there is no file to write
/// yet.
struct ForMenu {
    key: &'static str,
    value: String,
    switch: &'static str,
    /// The switch's value for the same choice.
    switch_value: String,
    why: &'static str,
    /// Which of cmac's files holds the key.
    file: MenuFile,
}

/// Cmac's files of the F1 menu's choices, in each title's data folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MenuFile {
    /// `settings.ini`: the title's settings (under `[picture]`).
    Settings,
    /// `menu_style.ini` beside it: the menu's own choices, which cmac takes
    /// at its start (`apps/cmac` `run.rs` `menu_choices`: ray tracing, the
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

/// Cmac's switches for the launcher's choices `c`, what each came from (for
/// the run's output), and the choices the F1 menu can change in the game,
/// which go to cmac's settings file ([`hand_to_menu`]) instead of fixing
/// them by a switch (a `CMAC_*` variable wins over the file and greys the
/// menu's row out).
/// The `CMAC_*` switches and menu values the next run passes for `c`, as
/// `NAME=value`, for the launcher's Play help (2026-12-07, plan UI-11); the
/// folders it is given are left out.
pub(super) fn passed(c: &Choices) -> Vec<String> {
    let none = PathBuf::new();
    let cmac = Cmac { exe: none.clone(), shaders: none.clone() };
    let (env, _, menu) = cmac_env(c, &cmac, &none, &none);
    env.into_iter()
        .filter(|(k, _)| !k.ends_with("_DIR") && !k.ends_with("_PATH") && k != "CMAC_SHADER_REPLACE")
        .map(|(k, v)| format!("{k}={v}"))
        // (A choice with no switch of its own shows by its F1 key, 2026-12-19:
        // it showed as a bare "=".)
        .chain(menu.iter().map(|m| if m.switch.is_empty() { format!("{}={}", m.key, m.value) } else { format!("{}={}", m.switch, m.switch_value) }))
        .collect()
}

/// A start for `c` in the launcher's folder `home`, up to the engine itself: F1's files written
/// as Play writes them. The run's switches and the log's line of the preset.
#[cfg(test)]
pub(super) fn started(c: &Choices, home: &Path) -> (BTreeMap<String, String>, String) {
    let none = PathBuf::new();
    let own = home.join("cmac");
    let (mut env, _, menu) = cmac_env(c, &Cmac { exe: none.clone(), shaders: none.clone() }, home, &none);
    hand_to_menu(&own, &menu, &mut env);
    let line = preset_line(c, &own, &env, super::window::profiles::look_word(c));
    (env, line)
}

/// [`started`] with F1's two files in the settings store `store` (never the user's own).
#[cfg(test)]
pub(super) fn started_in_store(c: &Choices, home: &Path, store: &mudskipper_menu::store::Store) {
    let none = PathBuf::new();
    let (mut env, _, menu) = cmac_env(c, &Cmac { exe: none.clone(), shaders: none.clone() }, home, &none);
    hand_to(&home.join("cmac"), &menu, &mut env, Some(store.clone()));
}

// 2026-12-15: build every Rev 4 trial on the same Rev 3 mix. Hold the
// presented-frame controls constant. Keep profilers out of the scored runs.
fn rev4_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    let (wake, adaptive, rt, fit) = match mode {
        "r4-control" | "r4-reference-work" => (false, false, false, false),
        "r4-wake" => (true, false, false, false),
        "r4-adapt" => (false, true, false, false),
        "r4-rt" => (false, false, true, false),
        "r4-fit" => (false, false, false, true),
        "r4-cpu" => (true, true, false, false),
        "r4-no-rt-change" => (true, true, false, true),
        "r4-all" | "r4-60" | "r4-work" | "r4-dual" | "r4-one" | "r4-cache" => (true, true, true, true),
        _ => return None,
    };
    // 2026-12-15: the official 60 FPS comparison changes only the cap.
    let mut trial = vec![
        ("CMAC_FRAME_RATE", if mode == "r4-60" { "60" } else { "uncapped" }),
        ("CMAC_FRAME_GENERATION", "off"),
        ("CMAC_REFLEX", "on"),
        ("CMAC_VSYNC", "0"),
        ("CMAC_PERF_OVERLAY", "0"),
        ("CMAC_THIN_PRIORITY", "demand"),
        ("CMAC_THIN_LARGEST", "1"),
        ("CMAC_DESCRIPTOR_PARK", "1"),
        ("CMAC_DETILE_DRAIN", if fit { "fit" } else { "drain" }),
    ];
    for (enabled, key) in [
        (wake, "CMAC_THIN_EARLY_WAKE"),
        (adaptive, "CMAC_ADAPTIVE_SUBMIT"),
        (rt, "CMAC_RT_SCOPED"),
        (matches!(mode, "r4-reference-work" | "r4-work" | "r4-dual" | "r4-one"), "CMAC_TRACE_WORK"),
        (matches!(mode, "r4-dual" | "r4-one"), "CMAC_CARD_TIMES"),
        (mode == "r4-one", "CMAC_ONE_QUEUE"),
        (mode == "r4-cache", "CMAC_TRACE_PIPELINES"),
    ] {
        if enabled {
            trial.push((key, "1"));
        }
    }
    Some(trial)
}

// 2026-12-15: always start from the confirmed control. A trial lasts one
// process. Keep the CPU and sampled GPU recorders out of all scored pairs.
fn rev5_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    const CANDIDATE: &str = "guard,priority,pso,stream,index,bindings,packets,ranges,sweep,chain";
    let features = match mode {
        "r5-control" | "r5-40-control" | "r5-keys" => "",
        "r5-all" | "r5-60" | "r5-40" => CANDIDATE,
        "r5-reference" => "guard,pso,stream,index,bindings,packets,ranges,sweep,chain",
        "r5-lean" => "index,bindings,packets,ranges,sweep",
        "r5-priority" => "priority",
        "r5-pso" => "pso",
        "r5-stream" => "stream",
        "r5-index" => "index",
        "r5-draw" => "bindings",
        "r5-shadow" => "trace,predict",
        "r5-work" => "guard,priority,pso,stream,index,bindings,packets,ranges,sweep,chain,trace,predict",
        "r5-card-control" => "sample",
        "r5-card" => "guard,priority,pso,stream,index,bindings,packets,ranges,sweep,chain,sample",
        "r5-markers" => "trace,markers",
        "r5-guard" => "guard",
        "r5-order" => "guard,order",
        "r5-split" => "guard,split",
        "r5-chain" => "chain",
        "r5-packets" => "packets",
        "r5-ranges" => "ranges",
        "r5-sweep" => "sweep",
        _ => return None,
    };
    let mut trial = rev4_trial("r4-control")?;
    if let Some(rate) = match mode {
        "r5-60" => Some("60"),
        "r5-40" | "r5-40-control" => Some("40"),
        _ => None,
    } {
        trial.iter_mut().find(|(k, _)| *k == "CMAC_FRAME_RATE")?.1 = rate;
    }
    if !features.is_empty() {
        trial.push(("CMAC_REV5", features));
    }
    if matches!(mode, "r5-work" | "r5-shadow" | "r5-markers") {
        trial.push(("CMAC_TRACE_WORK", "1"));
    }
    if mode == "r5-keys" {
        trial.push(("CMAC_TRACE_PIPELINES", "1"));
    }
    Some(trial)
}

// 2026-12-15: build on Rev 5 option 24 without learned worker priority.
// Only the two diagnostic paths that request driver data read that data.
// Native DLSS Performance pairs compare pictures separately from the score.
fn rev6_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    let mut trial = rev5_trial("r5-reference")?;
    macro_rules! reference {
        ($extra:literal) => {
            concat!("guard,pso,stream,index,bindings,packets,ranges,sweep,chain", $extra)
        };
    }
    macro_rules! full {
        ($extra:literal) => {
            concat!(reference!(",samplers,recording,states,warmup,streaming,gaps,sizes"), $extra)
        };
    }
    let features = match mode {
        "r6-reference" => return Some(trial),
        "r6-all" | "r6-60" | "r6-perf-k" | "r6-perf-m" => full!(",boundaries,pad"),
        "r6-cpu" => reference!(",samplers,recording,states,warmup,pad"),
        "r6-rt" => reference!(",gaps,sizes,pad"),
        "r6-stream" => reference!(",streaming,pad"),
        "r6-upload" => full!(",boundaries,pad,upload"),
        "r6-native" => full!(",pad"),
        "r6-sl" => full!(",pad,slmarkers"),
        "r6-work" => full!(",boundaries,pad,trace,markers,driver"),
        "r6-gpu" => full!(",boundaries,pad,sample"),
        "r6-sl-work" => full!(",pad,slmarkers,trace,driver"),
        "r6-pad" => reference!(",pad"),
        _ => return None,
    };
    trial.iter_mut().find(|(k, _)| *k == "CMAC_REV5")?.1 = features;
    if mode == "r6-60" {
        trial.iter_mut().find(|(k, _)| *k == "CMAC_FRAME_RATE")?.1 = "60";
    }
    if matches!(mode, "r6-sl" | "r6-sl-work") {
        trial.extend([("CMAC_FG_BACKEND", "streamline"), ("CMAC_SL_BUFFERS", "2")]);
    }
    if matches!(mode, "r6-work" | "r6-sl-work") {
        trial.push(("CMAC_TRACE_WORK", "1"));
    }
    // 2026-12-15: full card timing suppresses the sparse recorder. Keep
    // only the sample token in the dedicated GPU mode.
    if matches!(mode, "r6-perf-k" | "r6-perf-m") {
        trial.push(("CMAC_UPSCALER_SCALE", "performance"));
        if mode == "r6-perf-m" {
            trial.push(("CMAC_DLSS_PRESET", "M"));
        }
    }
    Some(trial)
}

// 2026-12-15: the common benchmark preset is applied before the mode's overrides.
const TRIAL_PRESET: &str = "K";

// 2026-12-15: keep option 24 timing and the working Rev 6 controller.
// Only a requested local trial selects these PSOs and CPU/streaming paths.
// A single measured drive is enough to start. Extra modes isolate regressions.
fn rev7_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    const FULL: &str = "gi,tiles,stream,cpu,early";
    let (base, features) = match mode {
        "r7-all" | "r7-60" => ("r6-native", FULL),
        "r7-sl" => ("r6-sl", FULL),
        "r7-boundaries" => ("r6-all", FULL),
        "r7-render" => ("r6-pad", "gi,tiles"),
        "r7-host" => ("r6-native", "stream,cpu,early"),
        "r7-steady" => ("r6-native", "gi,tiles,stream,cpu"),
        "r7-work" | "r7-gpu" => ("r6-native", FULL),
        _ => return None,
    };
    let mut trial = rev6_trial(base)?;
    trial.push(("CMAC_REV7", features));
    if mode == "r7-60" {
        trial.iter_mut().find(|(key, _)| *key == "CMAC_FRAME_RATE")?.1 = "60";
    }
    if matches!(mode, "r7-work" | "r7-gpu") {
        // Keep the measured timing and swap chain intact in both probes.
        let control = trial.iter_mut().find(|(key, _)| *key == "CMAC_REV5")?;
        macro_rules! debug_features {
            ($extra:literal) => {
                concat!("guard,pso,stream,index,bindings,packets,ranges,sweep,chain,",
                    "samplers,recording,states,warmup,streaming,gaps,sizes,pad,", $extra)
            };
        }
        control.1 = if mode == "r7-work" { debug_features!("trace,driver") } else { debug_features!("sample") };
        if mode == "r7-work" { trial.push(("CMAC_TRACE_WORK", "1")); }
    }
    Some(trial)
}

// 2026-12-15. The public reference is the official 60 FPS executable.
// Match its Quality K input, sharpening and cap. Label the two lower
// internal resolutions as separate experiments, never as reference scores.
fn rev8_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    const FULL: &str = "tiles,compute,overlap,phases";
    let (parent, features, scale) = match mode {
        "r8-official" => ("r7-60", FULL, "quality"),
        "r8-open" => ("r7-all", FULL, "quality"),
        "r8-balanced" => ("r7-all", FULL, "balanced"),
        "r8-performance" => ("r7-all", FULL, "performance"),
        "r8-safe" => ("r7-60", "tiles,compute,overlap", "quality"),
        "r8-sl" => ("r7-sl", FULL, "quality"),
        "r8-work" => ("r7-work", FULL, "quality"),
        "r8-gpu" => ("r7-gpu", FULL, "quality"),
        _ => return None,
    };
    let mut trial = rev7_trial(parent)?;
    if mode == "r8-sl" {
        trial.iter_mut().find(|(key, _)| *key == "CMAC_FRAME_RATE")?.1 = "60";
    }
    trial.extend([
        ("CMAC_REV8", features),
        ("CMAC_SHADER_OPT", "rev8"),
        ("CMAC_UPSCALER_SCALE", scale),
        ("CMAC_SHARPENING", "0.2"),
    ]);
    Some(trial)
}

// 2026-12-16. Uncapped rendered FPS is compared with the
// unmodified public reference at 60. Keep the saved cap, scaling, frame
// generation and ordinary launches unchanged. The primary trial requests
// the same two-buffer Streamline path as the reference. The Rev 8 paired
// draw is isolated because it lost time on some filtered materials.
fn rev9_trial(mode: &str) -> Option<Vec<(&'static str, &'static str)>> {
    let (parent, shader) = match mode {
        "r9-open" | "r9-pair" | "r9-60" => ("r7-sl", "rev9"),
        "r9-strict" => ("r7-sl", "rev9-strict"),
        "r9-native" => ("r7-all", "rev9"),
        "r9-safe" => ("r7-all", "rev8"),
        _ => return None,
    };
    let mut trial = rev7_trial(parent)?;
    if mode == "r9-60" {
        trial.iter_mut().find(|(k, _)| *k == "CMAC_FRAME_RATE")?.1 = "60";
    }
    let paired = mode == "r9-pair";
    if !paired {
        trial.iter_mut().find(|(k, _)| *k == "CMAC_REV7")?.1 = "gi,stream,cpu,early";
    }
    let features = if paired { "tiles,compute,overlap,phases" }
        else if mode == "r9-safe" { "compute,overlap" }
        else { "compute,overlap,phases" };
    trial.extend([
        ("CMAC_REV8", features),
        ("CMAC_REV9", if mode == "r9-safe" { "demand,lead" } else { "demand,shadows,lead" }),
        ("CMAC_SHADER_OPT", shader),
        // 2026-12-16. Keep zero times a non-finite value correct in the
        // accelerated trial too. An explicit setting wins over the speed pack.
        ("CMAC_LEGACY_MUL", "off"),
        ("CMAC_UPSCALER_SCALE", "quality"),
        ("CMAC_SHARPENING", "0.2"),
    ]);
    if mode != "r9-safe" {
        trial.push(("CMAC_REV9_DEPTH", "1"));
        // 2026-12-16. Link oversized mesh outputs against their actual consumer.
        trial.push(("CMAC_REV9_MESH", "1"));
    }
    Some(trial)
}

// 2026-12-15: short-lived RTX benchmark choices. Only known names cross
// the clean child environment. Keep the menu, saved choices and other
// engines alone. K matches the reference run and Extra still wins.
mod trial16;
// 2026-12-18. Settings > Experimental and two Advanced start options.
pub(super) mod experimental;
// 2026-12-22. The rows for what is new in CMAC, the four group rows first.
pub(super) mod test_build;
/// The learning library and the self-tuning shaders' files, status and resets (2026-12-23).
pub(super) mod learning;
// The test tools' `MUD_` names as cmac's (2026-12-22, one engine).
mod twins;

/// 2026-12-18. The NVIDIA mode an RTX Play uses when none is named: build
/// 13d's promoted candidate (`trial16`). `MUD_NV_TRIAL` names another, from the environment (the trial
/// selector) or Extra settings; `MUD_NV_TRIAL=off` is the ordinary launch
/// with the saved settings alone, as before this default.
///
/// 2026-12-19: "r16-play", 13d's candidate without the switches that change
/// what its programs read (`trial16::PROMOTED_PICTURE`; a shimmer
/// on lit surfaces indoors). `MUD_NV_TRIAL=r16-promoted` runs 13d whole.
///
/// 2026-12-19, later: back to "r16-promoted". Two runs on
/// "r16-play" were GPU-bound at about 35% fewer fps at the same draws (33-40 fps
/// at about 10,000 draws a frame against 50-59 before), and DLSS Ray
/// Reconstruction now runs to clean ray-traced noise. `MUD_NV_TRIAL=r16-play`
/// keeps the shimmer-safe mode one word away.
pub(super) const DEFAULT_TRIAL: &str = "r16-promoted";

/// The game's detail distances for the launcher's Detail distance (an index
/// of [`DRAW`]; 2026-12-19). Console is the console's own values as the
/// title sets them on Series X (its "own values" line in a play log), so a
/// choice of it puts back what High or Ultra changed. High pushes the
/// distances out by half again, trees and their far stand-ins a level up,
/// four cars in high detail and a finer level of streamed textures, small props
/// culled at half the size; Ultra goes further. Each is an F1 option
/// (`cmac-game` settings), changed from there afterwards as any other.
///
/// One value of Console's is not the console's (2026-12-31): how many textures
/// may sharpen in a frame. The title's 5 is counted a frame, so a PC that draws
/// 25 frames a second sharpens 125 a second, and on a fast drive the road's
/// stay at the coarsest (a report from a 12 GB card whose processor was the
/// limit, 28 frames a second at 250 km/h, card memory to spare). 20, as High
/// and Ultra have it, draws nothing more and loads no finer level.
pub(super) fn draw_settings(draw: usize) -> [(&'static str, &'static str); 8] {
    match draw.min(DRAW.len() - 1) {
        0 => [
            ("object_detail_distance", "1"),
            ("grass_lod", "1"),
            ("tree_quality", "medium"),
            ("imposter_quality", "medium"),
            ("vehicle_hd_count", "2"),
            ("texture_streaming_quality", "medium"),
            ("texture_upgrades_a_frame", "20"),
            ("small_cull_threshold", "1"),
        ],
        1 => [
            ("object_detail_distance", "1.5"),
            ("grass_lod", "1.5"),
            ("tree_quality", "high"),
            // 2026-12-20 (trees still popped in, the card at 92-97%): the
            // far stand-ins and the textures' sharpening rate at Ultra's, which add no draws.
            ("imposter_quality", "ultra"),
            ("vehicle_hd_count", "4"),
            ("texture_streaming_quality", "high"),
            ("texture_upgrades_a_frame", "20"),
            ("small_cull_threshold", "0.5"),
        ],
        _ => [
            ("object_detail_distance", "2"),
            ("grass_lod", "2"),
            ("tree_quality", "ultra"),
            ("imposter_quality", "ultra"),
            ("vehicle_hd_count", "6"),
            ("texture_streaming_quality", "ultra"),
            ("texture_upgrades_a_frame", "20"),
            ("small_cull_threshold", "0.5"),
        ],
    }
}

/// Why a row of [`draw_settings`] is handed to F1's files.
const DRAW_WHY: &str = "the detail distance chosen";

/// Whether `key`, a row of [`draw_settings`], has one value at every distance.
fn same_at_every_distance(key: &str) -> bool {
    let at = |draw| draw_settings(draw).into_iter().find(|(k, _)| *k == key);
    (1..DRAW.len()).all(|draw| at(draw) == at(0))
}

/// 2026-12-19. `CMAC_REV9` for an ordinary Play: the default mode's own
/// without `shadows`, the packed local-light shadow traces (`cmac-gpu`
/// `shader_replace`, "rev9 packed shadow pair"). Players on RTX 40 and 50
/// cards saw square blocks in shadows with every shadow setting at the
/// NVIDIA fix's values; a quality cut a player notices stays opt-in
/// (`CMAC_REV9=demand,shadows,lead` in Extra settings, or a named mode).
const PLAY_REV9: &str = "demand,lead";

/// 2026-12-19. The default mode's memory switches that another port has no counterpart
/// of. Its MEMORY group's other two match the defaults, as do the alias pool's sharing,
/// tiles and overlap rules, which the launcher leaves to the engine. The priority
/// is no square blocks in shadows on RTX 4060 and 4070 class cards, and the rig (a 16 GB
/// RTX 50) cannot show an Ada driver's faults, so a card that is not a large RTX 50 runs
/// the layout. Runtime only: no pipeline or shader changes. A named benchmark mode still
/// pins the rig's set.
const OWN_MEMORY_TRIALS: &[&str] = &["CMAC_BIND_SPARE_TRIM"];

/// Whether the card (name, dedicated bytes) keeps [`OWN_MEMORY_TRIALS`]: none since
/// 2026-12-19. Blocks were seen on 12 GB and sometimes 16 GB cards, so
/// every card runs the memory layout. (Since 2026-12-20
/// a card with 16 GB or more, which reports a little under 16 GiB, keeps them and the
/// packed local-light shadow traces, [`PLAY_REV9`]'s `shadows`, as the 2.0-era runs had;
/// the blocks were seen mostly on 12 GB cards.)
fn keeps_memory_trials(card: Option<(&str, u64)>) -> bool {
    card.is_some_and(|(_, bytes)| bytes >= 15 << 30)
}

/// The mode the next RTX Play uses ([`DEFAULT_TRIAL`]); `None` for the
/// ordinary launch.
pub(super) fn trial_mode(c: &Choices) -> Option<String> {
    let typed = super::choices::extra(&c.extra).remove("MUD_NV_TRIAL");
    trial_mode_of(std::env::var("MUD_NV_TRIAL").ok().as_deref(), typed.as_deref())
}

/// 2026-12-18. The switches a player sets in Settings and in the F1 menu:
/// the frame cap, frame generation, Reflex, the upscaler and its quality,
/// sharpening, vsync, the DLSS preset and the performance panel. The
/// default mode leaves these to the player's choices; a mode named in
/// `MUD_NV_TRIAL` (a benchmark, `r16-best`) still pins them.
const PLAYER_SWITCHES: [&str; 10] = [
    "CMAC_FRAME_RATE",
    "CMAC_FRAME_GENERATION",
    "CMAC_FRAME_GENERATOR",
    "CMAC_REFLEX",
    "CMAC_UPSCALER",
    "CMAC_UPSCALER_SCALE",
    "CMAC_SHARPENING",
    "CMAC_VSYNC",
    "CMAC_DLSS_PRESET",
    "CMAC_PERF_OVERLAY",
];

/// Whether the next run's mode was named (the environment or Extra), so
/// that it pins the player's switches too ([`PLAYER_SWITCHES`]).
fn trial_named(c: &Choices) -> bool {
    let typed = super::choices::extra(&c.extra).remove("MUD_NV_TRIAL");
    std::env::var("MUD_NV_TRIAL").ok().or(typed).is_some_and(|v| !v.trim().is_empty())
}

fn trial_mode_of(env: Option<&str>, typed: Option<&str>) -> Option<String> {
    let named = env.or(typed).map(str::trim).filter(|v| !v.is_empty());
    match named {
        None => Some(DEFAULT_TRIAL.to_owned()),
        Some(v) if matches!(v.to_ascii_lowercase().as_str(), "off" | "0" | "none" | "ordinary") => None,
        Some(v) => Some(v.to_owned()),
    }
}

/// 2026-12-22. Whether the next Play's mode turns on the engine's own trigger pull for a
/// DualSense: `pad` among the words of its `CMAC_REV5`, which cmac's `trial_pad_feedback`
/// reads. The engine's `CMAC_DS_TRIGGER_PULL` follows that word while it is not set, so
/// Settings shows the switch's row, where not set reads On, only where this holds.
pub(super) fn trial_pad_pull(c: &Choices) -> bool {
    nv_trial(c.maker, trial_mode(c).as_deref())
        .is_some_and(|trial| trial.iter().any(|(name, value)| *name == "CMAC_REV5" && value.split(',').any(|word| word.trim() == "pad")))
}

// 2026-12-17. Restrict additional 1.6 selector modes to the same hardware gate.
fn nv_trial(maker: Maker, mode: Option<&str>) -> Option<Vec<(&'static str, &'static str)>> {
    if maker != Maker::NvidiaRtx {
        return None;
    }
    let mode = mode?;
    // 2026-12-15. Only this process inherits the selected local comparison.
    // 2026-12-16. Only explicitly named local choices on RTX.
    if mode.starts_with("r16-") { return trial16::profile(mode); }
    if mode.starts_with("r9-") {
        return rev9_trial(mode);
    }
    if mode.starts_with("r8-") {
        return rev8_trial(mode);
    }
    // 2026-12-15: local Rev 7 trials only, after validating the adapter.
    if mode.starts_with("r7-") {
        return rev7_trial(mode);
    }
    // 2026-12-15: Rev 6 stays local and RTX-only.
    if mode.starts_with("r6-") {
        return rev6_trial(mode);
    }
    if mode.starts_with("r5-") {
        return rev5_trial(mode);
    }
    if mode.starts_with("r4-") {
        return rev4_trial(mode);
    }
    let previous: &[(&str, &str)] = match mode {
        "control" => &[],
        "normal" => &[("CMAC_THIN_PRIORITY", "normal-unthrottled")],
        "demand" => &[("CMAC_THIN_PRIORITY", "demand")],
        "largest" => &[("CMAC_THIN_LARGEST", "1")],
        "park" => &[("CMAC_DESCRIPTOR_PARK", "1")],
        "frame" => &[("CMAC_DETILE_DRAIN", "frame")],
        "drain" => &[("CMAC_DETILE_DRAIN", "drain")],
        "storage" => &[("CMAC_DSTORAGE_PRIORITY", "below")],
        "bounded" => &[("CMAC_PIPELINE_BLOB_QUEUE_MB", "256")],
        "work" => &[("CMAC_TRACE_WORK", "1")],
        "card" => &[("CMAC_CARD_TIMES", "1")],
        "cache" => &[("CMAC_TRACE_PIPELINES", "1")],
        "combined" => &[
            ("CMAC_THIN_PRIORITY", "demand"),
            ("CMAC_THIN_LARGEST", "1"),
            ("CMAC_DESCRIPTOR_PARK", "1"),
            ("CMAC_DETILE_DRAIN", "drain"),
        ],
        _ => return None,
    };
    Some(previous.to_vec())
}

/// F1's frame generator word for Mud-Vision (`cmac-game` `settings`, AMD only; 2026-12-30).
const MUD_VISION_WORD: &str = "mud-vision";

/// The generators F1 offers on an AMD card beside its default ([`hand_to`]).
const F1S_OWN_GENERATORS: [&str; 3] = ["mvfg", "ditto", MUD_VISION_WORD];

/// The frame generator handed to CMAC while frame generation is on, and why: DLSS's where the card runs
/// it and its DLL is there, else GDFG, Mudskipper's own (an AMD card, an RTX 20 or 30 card, a GTX or
/// Intel card, no `nvngx_dlssg.dll`). Never FSR's (2026-12-22); CMAC_FRAME_GENERATOR=fsr in Extra still names it.
fn frame_generator(dlss_g: bool, amd: bool, rtx: bool, has_dll: bool) -> (&'static str, &'static str) {
    if dlss_g {
        ("dlss", "DLSS frame generation")
    } else if amd {
        ("gdfg", "GDFG, our own, on an AMD card")
    } else if !rtx {
        ("gdfg", "GDFG, our own: not an NVIDIA RTX card")
    } else if has_dll {
        ("gdfg", "GDFG, our own: an RTX 20 or 30 card has no DLSS frame generation")
    } else {
        ("gdfg", "GDFG, our own: no nvngx_dlssg.dll")
    }
}

fn cmac_env(c: &Choices, cmac: &Cmac, home: &Path, fsr: &Path) -> (BTreeMap<String, String>, Vec<String>, Vec<ForMenu>) {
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
    let own = home.join("cmac");
    set("CMAC_CACHE_DIR", own.join("cache").to_string_lossy().into_owned(), "CMAC's own cache");
    set("CMAC_DATA_DIR", own.join("data").to_string_lossy().into_owned(), "CMAC's own saves, first copied from Mudskipper's");
    set("CMAC_SHADER_REPLACE", cmac.shaders.to_string_lossy().into_owned(), "CMAC's replacement shaders");
    set("CMAC_FSR_PATH", fsr.to_string_lossy().into_owned(), "FidelityFX 2.4.0, the launcher's copy");
    // (The engine chosen in Settings, 2026-12-28: both are this program.)
    if native::chosen(c) {
        set(native::SWITCH, "1".to_owned(), "the engine chosen: CMAC Native");
    }
    if let Some(ids) = c.owned_ids() {
        set("CMAC_OWNED", ids, "the extras turned on as owned on Home");
    }
    // One settings store for the launcher and both engines (plan UI-2,
    // 2026-12-07): with MUD_SETTINGS_STORE=1 cmac keeps its settings there too.
    if mudskipper_menu::store::asked("MUD_SETTINGS_STORE") {
        set(STORE_SWITCH, "1".to_owned(), "the one settings store (MUD_SETTINGS_STORE)");
    }
    // The frame cap chosen in the launcher ([`frame_rate`]); CMAC_FRAME_RATE
    // in Extra still sets one.
    let (rate, why) = frame_rate(&c.cap);
    to_menu("frame_rate", rate, "CMAC_FRAME_RATE", why);
    if let Some(&(size, _)) = OUTPUTS.get(c.output_in_effect()).filter(|o| !o.0.is_empty()) {
        to_menu("resolution", size, "CMAC_RESOLUTION", "the output chosen");
    }
    // DLSS, its frame generation and Reflex on an NVIDIA RTX card only
    // (Mudskipper(1), merged 2026-12-06): an older NVIDIA card or Intel's gets
    // FSR and Reflex off. (An AMD card's FSR version, FSR frame generation and
    // Anti-Lag 2 went with CMAC for AMD on 2026-12-11, and are back since
    // 2026-12-22: one engine for both makers, `amd` below.)
    let rtx = c.maker == Maker::NvidiaRtx;
    // An AMD card (2026-12-22, as on 2026-12-10): FSR 4 or 3.1 as chosen, GDFG
    // frame generation (up to 4x; never FSR's), AMD Anti-Lag 2 in
    // Reflex's place, and device-removed data for the first runs.
    let amd = c.maker == Maker::Amd;
    // The PS5 Pro console profile (2026-12-22): named for the run's black box,
    // which keeps every `CMAC_*` set as a setting; cmac reads nothing of it (its
    // levels go as Settings > Experimental's, below).
    if super::window::profiles::pro_active(c) {
        set("CMAC_CONSOLE_PROFILE", "ps5pro".to_owned(), "the PS5 Pro console profile, for the black box");
    }
    let dlss = dlss_folder(c).filter(|_| rtx);
    // DLSS and its frame generation as a Series S too (2026-12-06, for 8 GB
    // cards: cmac's guide runs them with its Series S mode; every profile
    // here renders below the output, which that mode needs). Mudskipper(1)
    // still left them out as a Series S; ours is kept.
    let upscales = c.fsr != 0;
    // Intel XeSS where it is chosen and Ready Check installed it; never on an AMD card
    // (2026-12-29: an old saved XeSS upscaler there is FSR, `window::xess_sr_for`).
    let by_xess = upscales && c.xess_sr && !amd && super::addons::installed("xess").is_some();
    let by_dlss = upscales && !by_xess && c.uses_dlss() && dlss.is_some();
    if let Some(dir) = &dlss {
        set("CMAC_DLSS_PATH", dir.to_string_lossy().into_owned(), "NVIDIA's DLSS models");
    }
    to_menu(
        "upscaler",
        if !upscales { "off" } else if by_xess { "xess" } else if by_dlss { "dlss" } else { "fsr" },
        "CMAC_UPSCALER",
        if !upscales {
            "the game's own upscaler chosen"
        } else if by_xess {
            "Intel XeSS chosen"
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
    // FSR 4 or FSR 3.1 as chosen on an AMD card (2026-12-22, as 2026-12-10):
    // cmac's `CMAC_FSR_VERSION` (`cmac-gpu` `fsr.rs`; FSR 4 where the card and
    // driver have it, else it says so and the runtime's newest runs). Upscaling
    // by FSR only: XeSS takes no version.
    if amd && upscales && !by_xess {
        // (On a card not made for FSR 4 it is 3.1 whatever was chosen, 2026-12-26.)
        set("CMAC_FSR_VERSION", if c.uses_fsr4() { "4" } else { "3.1" }.to_owned(), "the FSR version chosen for the AMD card");
    }
    if upscales {
        to_menu("upscaler_mode", upscaler_mode(c.fsr), "CMAC_UPSCALER_SCALE", "the upscaler profile chosen");
    }
    // NVIDIA: DLSS frame generation, GDFG where DLSS's cannot run (the
    // rule: DLSS-G on NVIDIA; never FSR's, 2026-12-22).
    // Intel XeSS frame generation, the frame generation row's other generator on an AMD or
    // Intel card (2026-12-29): only one runs. Where it is chosen GDFG is off and
    // `CMAC_XESS_FG` is handed ([`menu_component_choices`]); where GDFG or Off is, it is 0.
    let xess_main = c.xess_fg_main() && upscales;
    let generates = c.framegen && upscales && !xess_main;
    to_menu(
        "frame_generation",
        // (5x and 6x: as another port offers them, 2026-12-22. The engine generates what
        // the card and its driver give.)
        if !generates { "off" } else { frame_generation_word(c.framegen_times_in_effect()) },
        "CMAC_FRAME_GENERATION",
        "frame generation chosen",
    );
    if generates {
        let has_dll = dlss.as_ref().is_some_and(|d| d.join("nvngx_dlssg.dll").is_file());
        // (FSR's there.)
        let card_runs_it = this_card_runs_dlss_g();
        let dlss_g = has_dll && card_runs_it;
        // (Never FSR's frame generation since 2026-12-22:
        // GDFG wherever DLSS's cannot run, [`frame_generator`].)
        let (generator, why) = frame_generator(dlss_g, amd, rtx, has_dll);
        // Mud-Vision (2026-12-29), GDFG with its extrapolation: chosen in Settings' frame generator
        // row, on an AMD card with GDFG generating only. Since 2026-12-30 it is F1's own choice, in
        // GDFG's place there, so one row holds one choice: handed as F1's
        // `frame_generator = mud-vision`, and the engine sets its master, the present queue and its
        // slides at the start (`cmac-hle` `settings::mud_vision_start`; typed switches win). Not
        // chosen, an AMD card's generator is F1's default, which is GDFG there (`cmac_gpu::dlssfg`
        // `auto_choice`), so F1 shows no GDFG beside Mud-Vision. (Not where the Extra settings type
        // GDFG off, as a scene flight does: the engine would run Mud-Vision's per-frame work with no
        // frame generation.) Another card is handed what it was before.
        if amd && generator == "gdfg" && c.mud_vision_main() && super::choices::gdfg_typed_off(&c.extra).is_none() {
            to_menu("frame_generator", MUD_VISION_WORD, "CMAC_FRAME_GENERATOR", "Mud-Vision chosen: GDFG with its extrapolation on an AMD card");
        } else if amd && generator == "gdfg" {
            to_menu("frame_generator", "default", "", "GDFG, our own, on an AMD card: F1's default there");
        } else {
            to_menu("frame_generator", generator, "CMAC_FRAME_GENERATOR", why);
        }
    } else if amd && upscales && !xess_main && c.mud_vision_main() && super::choices::gdfg_typed_off(&c.extra).is_none() {
        // (The row has frame generation off, but the Extra settings turn it on, as a Benchmark flight does
        // with `MUD_BENCH_KEEP_FG=1;CMAC_FRAME_GENERATION=2x`: the typed value is handed below and GDFG, the
        // engine's generator on an AMD card, generates; Mud-Vision follows it. The engine still keeps
        // Mud-Vision off unless GDFG really runs.)
        to_menu("frame_generator", MUD_VISION_WORD, "CMAC_FRAME_GENERATOR", "Mud-Vision chosen: GDFG with its extrapolation on an AMD card, frame generation typed in the Extra settings");
    }
    // (Said after the last `set`, as the generator's line.)
    let mud_vision_line = if !c.mud_vision_chosen() {
        None
    } else if !c.mud_vision_main() {
        Some(format!("{}: Mud-Vision chosen, but GDFG does not generate (frame generation off, no upscaler, or Intel XeSS chosen): off", super::choices::MUD_VISION))
    } else {
        super::choices::gdfg_typed_off(&c.extra)
            .map(|why| format!("{}: Mud-Vision chosen, but GDFG does not generate ({why}): off", super::choices::MUD_VISION))
    };
    // Reflex as chosen on an RTX card (Off, On, On + Boost: a row of its own
    // since 2026-12-08; it was always On); off on any other.
    let reflex = REFLEX[c.reflex.min(REFLEX.len() - 1)].0;
    to_menu("reflex", if rtx { reflex } else { "off" }, "CMAC_REFLEX", if rtx { "NVIDIA Reflex as chosen" } else { "Reflex: not an NVIDIA RTX card" });
    // AMD Anti-Lag 2 as chosen on an AMD card (2026-12-22, as 2026-12-10):
    // cmac's F1 row of the same name (`cmac_gpu::antilag`), which stands
    // aside while frame generation runs.
    if amd {
        to_menu("antilag2", ANTILAG[usize::from(c.antilag)].0, "CMAC_ANTILAG2", "AMD Anti-Lag 2 as chosen");
    }
    // Sharpening of the upscaled picture: cmac's F1 Picture row, by the
    // same names ("off", "0.1" to "1"). (Mudskipper(1), merged 2026-12-06.)
    let sharpen = SHARPEN[c.sharpen.min(SHARPEN.len() - 1)].0;
    to_menu("upscaler_sharpening", if sharpen == "0" { "off" } else { sharpen }, "CMAC_SHARPENING", "the sharpening chosen");
    // Detail distance (2026-12-19, players on RTX 40 cards saw trees, foliage and cars
    // pop in, shadows loading in beside a fast
    // car): the game's own distances, or further ([`draw_settings`]).
    for (key, value) in draw_settings(c.draw) {
        to_menu(key, value, "", DRAW_WHY);
    }
    // DLSS 5 neural rendering: F1's two Picture rows from the launcher's one, on an RTX
    // card upscaling by DLSS, with the runtimes Ready Check downloaded: NVIDIA's signed
    // one in the components' `dlss` folder (searched by NGX), the openNR one for RTX 20
    // to 40 in `dlss-nr-compat`. The runtimes' folders go to CMAC on any RTX card where
    // they are installed, whatever is chosen here: F1 can turn DLSS 5 on mid-game, and
    // NGX only searches the folders it is given at start (2026-12-19: in a 2.1
    // run turning it on in F1 found no DLSS 5).
    let neural = NEURAL[c.neural.min(NEURAL.len() - 1)].0;
    let neural_on = by_dlss && neural != "off";
    for (switch, dir, what) in neural_folders(rtx, &super::addons::root()) {
        set(switch, dir.to_string_lossy().into_owned(), what);
    }
    to_menu("neural_rendering", if neural_on { "on" } else { "off" }, "", if neural_on { "DLSS 5 chosen" } else { "DLSS 5 off, or not upscaling by DLSS" });
    if neural_on {
        to_menu("neural_rendering_scale", neural, "", "the DLSS 5 size chosen");
    }
    // DLSS 5's eight live controls: F1's rows by its own words, on an RTX card whether
    // DLSS 5 is on or not, so that what F1 changes there is followed back ([`FOLLOWED`])
    // and is not written over once DLSS 5 is turned on in the launcher.
    if rtx {
        for (n, row) in super::choices::NEURAL_ROWS.iter().enumerate() {
            to_menu(row.menu, c.neural_word(n), "", "the DLSS 5 control chosen");
        }
    }
    // DLSS Ray Reconstruction: the folder of NVIDIA's runtime, carried in this program or
    // installed by Ready Check, for NGX to search on an RTX card; the CMAC profile, F1's
    // and Settings' `ray_reconstruction` row turn it on.
    let rr_dir = super::addons::ray_reconstruction().filter(|d| rtx && d.join("nvngx_dlssd.dll").is_file());
    if let Some(dir) = &rr_dir {
        set("CMAC_RR_PATH", dir.to_string_lossy().into_owned(), "DLSS Ray Reconstruction");
    }
    // The optional components Ready Check installs (2026-12-19, the
    // components audit): each one's folder named to CMAC where it is there,
    // and its choice handed to F1's start row in CMAC's menu file
    // ([`menu_component_choices`]), where F1 can change it for the next start.
    let mut parts = component_folders(rtx);
    // Intel's XeSS files packed in this program where Ready Check's are not installed
    // (2026-12-29): Ready Check's copy first (the same files, by its pins), else the packed
    // one, unpacked before Play ([`provide_xess`]). Only where the row chose XeSS on an AMD
    // or Intel card: an NVIDIA card is handed what it was before.
    let mut generator_line = None;
    let xess_packed = xess_main && parts.xess.is_none();
    if xess_packed {
        parts.xess = pack::xess_folder_of(home);
    }
    let xess_from = if xess_packed { "Intel XeSS, the files packed in mudskipper.exe" } else { "Intel XeSS, installed in Ready Check" };
    if c.xess_fg_most() >= 2 {
        let generator = if xess_main && parts.xess.is_some() {
            format!("Intel XeSS {}x ({xess_from}); GDFG off", c.xess_fg_times())
        } else if xess_main {
            "none: Intel XeSS chosen, but its files are not unpacked (GDFG off)".to_owned()
        } else if generates && c.mud_vision_main() {
            "GDFG in its Mud-Vision mode; Intel XeSS off (CMAC_XESS_FG=0)".to_owned()
        } else if generates {
            "GDFG; Intel XeSS off (CMAC_XESS_FG=0)".to_owned()
        } else {
            "off; Intel XeSS off (CMAC_XESS_FG=0)".to_owned()
        };
        generator_line = Some(format!("frame generator: {generator} (one at a time, the frame generation row)"));
        if !xess_main {
            set("CMAC_XESS_FG", "0".to_owned(), "GDFG or Off chosen: Intel XeSS frame generation off");
        }
    }
    for (switch, dir, what) in [
        ("CMAC_XESS_PATH", &parts.xess, xess_from),
        ("CMAC_STREAMLINE_DIR", &parts.streamline, "NVIDIA Streamline, installed in Ready Check"),
        ("CMAC_MFG_UNLOCKER_DIR", &parts.mfg, "the MFG Unlocker, installed in Ready Check"),
        ("CMAC_DLSS_INT8_DIR", &parts.int8, "DLSS INT8, installed in Ready Check"),
    ] {
        if let Some(dir) = dir {
            set(switch, dir.to_string_lossy().into_owned(), what);
        }
    }
    // Reflex 2 Frame Warp's `nvngx_latewarp.dll`: its folder, on an RTX card.
    if rtx && let Some(dir) = super::addons::installed("dlss-latewarp") {
        set("CMAC_LATEWARP_PATH", dir.to_string_lossy().into_owned(), "Reflex 2 Frame Warp, installed in Ready Check");
    }
    // The game-graphics preset (Low, Medium, Console, High): cmac's F1
    // menu's own preset of the title's quality levels. (Mudskipper(1).)
    to_menu("graphics_preset", GRAPHICS[c.graphics.min(GRAPHICS.len() - 1)].0, "CMAC_GRAPHICS_PRESET", "the game-graphics preset chosen");
    menu.extend(menu_component_choices(c, &parts, upscales, by_dlss));
    // A card of under 10.5 GB (an RTX 4060 of 8 GB with an i7-13700KF and
    // 32 GB, 2026-12-06; less card memory is met with
    // optimisations, not presets): ray tracing off unless chosen, so no
    // structures and no 512 MB pool of positions on the card (`CMAC_RT=off`:
    // every ray misses). The title's streamed memory is lowered on the
    // command line ([`stream_budget`]).
    // Ray tracing by the launcher's level since 2026-12-06: Off is cmac's `CMAC_RT=off` on any
    // card (an unsaved choice is Off below 10.5 GB and High above, as
    // `Choices::read` has it, so a large card keeps the rays it had); Low
    // and Medium set the game's own ray tracing settings in cmac's settings
    // file ([`rt_settings`]), High puts the console's own back.
    // On and Off go to cmac's menu file since the Mudskipper(1) merge
    // (2026-12-06; cmac's `menu_choices` takes `ray_tracing = 0` as
    // `CMAC_RT=off` at its start), so the F1 menu's row can change it in the
    // game; with no title folder yet it is `CMAC_RT` for the run, as before.
    menu.push(ForMenu {
        key: "ray_tracing",
        value: if c.ray_tracing { "1" } else { "0" }.to_owned(),
        switch: "CMAC_RT",
        switch_value: if c.ray_tracing { "hardware" } else { "off" }.to_owned(),
        why: if c.ray_tracing { "the Ray tracing level chosen" } else { "Ray tracing Off chosen" },
        file: MenuFile::Menu,
    });
    if c.ray_tracing {
        for (key, value) in rt_settings(c.rt_level) {
            // On an NVIDIA RTX card the sun's and local lights' ray-traced
            // shadows stay at the console's own low whatever the level
            // (2026-12-08, seen in screenshots: square blocks along every
            // shadow edge, sunlit floor and body, at medium and at high; the
            // shadow-cascade fix loaded and the screen-space and soft shadow
            // settings changed nothing). Cmac's guide's fix for "coarse
            // square shadow blocks on sunlit surfaces" on NVIDIA and for
            // blocky shadows above 1080p: both at low ([`NVIDIA_RT_SHADOWS`]).
            // Cheaper too. The level
            // still sets moving objects' and distant lights' shadows, and the
            // game's F1 menu can raise them after.
            // (The same low on every card for the console presets, 2026-12-24: Low, Medium and
            // High were their consoles; Low and Medium alone since High has Medium ray
            // tracing.)
            let (value, why) = match NVIDIA_RT_SHADOWS.iter().find(|&&(k, _)| k == key) {
                Some(&(_, low)) if c.maker == Maker::NvidiaRtx => (low, "CMAC's fix for blocky shadows on NVIDIA: the console's own"),
                Some(&(_, low)) if console_rays(c) => (low, "the console preset's own"),
                Some(_) if amd_rays_follow_level(c) => (value, "the Ray tracing level chosen (AMD: Low and Medium follow it)"),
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
    // The sun's shadows on an NVIDIA card (2026-12-08, all shadows
    // were blocky): cmac's own documented workaround for coarse square shadow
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
                why: "CMAC's fix for blocky sun shadows on NVIDIA",
                file: MenuFile::Settings,
            });
        }
    }
    // Scrub of the acid-green specks stale light probes leave on the edges of leaves and
    // hair (2026-12-08, seen at sunset with ray tracing on).
    // Cmac's own switch, off by default there; on for every cmac run here,
    // with rays on too since cmac's scrub pass of that day (`cmac-gpu`
    // `light::scrub_after`). `CMAC_LIGHT_AMBIENT_CHROMA_SCRUB=0` in Extra turns it off.
    set("CMAC_LIGHT_AMBIENT_CHROMA_SCRUB", "1".to_owned(), "Darner's scrub of the green specks on leaves and hair");
    // Device-removed data on an AMD card (2026-12-22, one engine for both
    // makers): cmac has never been run on the user's AMD card, and the one AMD
    // run of this tree (an RX 9070 XT, 2026-12-11) lost the card with nothing
    // naming why. With it a lost card's log line carries the breadcrumbs (the
    // command each list stopped at, the program in flight) and the page fault
    // (`cmac-gpu` `host.rs` `removal_data`).
    // 2026-12-23: no longer set for players. A standing check priced it at ~0.8 ms of card
    // time a frame (19.9 -> 19.1 ms, 46.5 -> 48.0 fps): it is off
    // on every card unless typed (`CMAC_D3D12_DRED=1`, or `=hw` for the runtime's data only)
    // in the Extra box, for a tester chasing a lost card.
    // The window, which cmac takes at its start from its menu's own file
    // (each with its switch's own words). (Mudskipper(1).)
    let window = if c.borderless { "borderless" } else { "windowed" };
    menu.push(ForMenu {
        key: "display_mode",
        value: window.to_owned(),
        switch: "CMAC_DISPLAY_MODE",
        switch_value: window.to_owned(),
        why: if c.borderless { "borderless full screen chosen" } else { "a window chosen" },
        file: MenuFile::Menu,
    });
    // The performance panel from the start, cmac's own HUD-tab start row
    // (`perf_overlay`: 0, mini or 1; `CMAC_PERF_OVERLAY`). A launcher row
    // since 2026-12-08; Off unless chosen. F3 or F9 shows it in the game.
    let (_, panel, _) = PERF_OVERLAY[c.perf_overlay.min(PERF_OVERLAY.len() - 1)];
    menu.push(ForMenu {
        key: "perf_overlay",
        value: panel.to_owned(),
        switch: "CMAC_PERF_OVERLAY",
        switch_value: panel.to_owned(),
        why: "the performance overlay chosen",
        file: MenuFile::Menu,
    });
    // (HDR is no longer handed to cmac: Round 5 R5-5, 2026-12-07. Its lines
    // in cmac's files are dropped, [`hand_to_menu`].)
    // The upscaler mode's switch takes the render share itself.
    for m in menu.iter_mut().filter(|m| m.key == "upscaler_mode") {
        m.switch_value = format!("{:.3}", PROFILE_SCALES[c.fsr.min(PROFILE_SCALES.len() - 1)]);
    }
    // (Cmac's small-card protection, `CMAC_SMALL_CARD=1` on a card of 10 GB
    // or less unless `MUD_CMAC_SMALL_CARD=0`, and the RAM tier's settings,
    // `MUD_RAM_TIER=1` on 16 GB of memory or less, are no longer handed to
    // cmac since 2026-12-08: they starved the game and ruined its
    // textures. An RTX 3060 Ti of 8 GB showed every texture flat;
    // the protection's 2 GB texture level pool and its 5 GB of the card
    // counted on held the textures down. Typed in Extra, they still go.)
    // 2026-12-15: keep per-run comparisons out of the stored Extra field.
    // 2026-12-18. With none named, the default mode ([`trial_mode`]).
    // 2026-12-18. The default mode keeps its engine switches (promoted
    // bindings, translator, REV9, the scrub) and leaves the player's own
    // ([`PLAYER_SWITCHES`]) to Settings and the F1 menu, which no longer
    // greys them out; a named mode pins them as a benchmark should.
    if let Some(trial) = nv_trial(c.maker, trial_mode(c).as_deref()) {
        let pins = trial_named(c);
        if pins {
            set("CMAC_DLSS_PRESET", TRIAL_PRESET.to_owned(), "NVIDIA benchmark preset");
        }
        let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, bytes)| (name.as_str(), *bytes));
        let memory_trials = keeps_memory_trials(card);
        // 2026-12-24. The shaders this card was measured to run faster (`mudskipper tune`), beside
        // the translator they were compared with. A list typed in Extra wins.
        if trial.contains(&(TRANSLATOR, "vodka077")) && let Some(list) = super::benchmark::tune::saved(&own) {
            set(super::benchmark::tune::ONLY, list.to_string_lossy().into_owned(), "the shaders tuned for this card");
        }
        for (name, value) in trial {
            // 2026-12-19: the memory layout on every card but a large RTX 50
            // ([`OWN_MEMORY_TRIALS`]).
            if !pins && !memory_trials && OWN_MEMORY_TRIALS.contains(&name) {
                continue;
            }
            if pins || !PLAYER_SWITCHES.contains(&name) {
                // 2026-12-19: an ordinary Play keeps the game's own local-light
                // shadow traces ([`PLAY_REV9`]); a named benchmark still pins
                // the rig's packed ones.
                let value = if !pins && !memory_trials && name == "CMAC_REV9" { PLAY_REV9 } else { value };
                set(name, value.to_owned(), if pins { "NVIDIA benchmark trial" } else { "the RTX speed set, on by default" });
            }
        }
    }
    // 2026-12-18. The title's settings chosen in Settings > Experimental
    // (`ini.<key>=<value>`) go to cmac's settings file, after the ray
    // tracing levels so that a choice made there wins; the stream and card
    // budgets of Settings > Advanced (`start.<key>=<value>`) to its menu
    // file, which `cmac run` reads before the title starts.
    for (key, mut value) in experimental::chosen(&c.extra) {
        // DLSS Ray Reconstruction on only where it can run (2026-12-19): an
        // RTX card upscaling by DLSS with ray tracing and the component, as
        // Settings greys its row; else off, so F1 shows what is used.
        if key == "ray_reconstruction" && value == "on" && !(by_dlss && c.ray_tracing && rr_dir.is_some()) {
            value = "off".to_owned();
        }
        menu.push(ForMenu { key, value, switch: "", switch_value: String::new(), why: "chosen in Settings > Experimental", file: MenuFile::Settings });
    }
    for (key, value) in experimental::starts(&c.extra) {
        menu.push(ForMenu { key, value, switch: "", switch_value: String::new(), why: "chosen in Settings > Advanced", file: MenuFile::Menu });
    }
    // 2026-12-22. What is new in CMAC, each row with a twin in F1 (`test_build`): a choice
    // goes to the menu's file, or as its switch where there is none yet; no choice is no line
    // there, said each time so that one taken back here is taken out there.
    for row in test_build::ROWS {
        let value = test_build::handed(&c.extra, row);
        menu.push(ForMenu {
            key: row.key,
            value: value.to_owned(),
            switch: if value.is_empty() { "" } else { row.switch },
            switch_value: value.to_owned(),
            why: "chosen in Settings",
            file: MenuFile::Menu,
        });
    }
    // Beer RR: F1's start row on an RTX card, so that a change made there is followed back
    // ([`FOLLOWED`]); on, the default, is no line, as F1 keeps it. Whether it can run at this
    // start (DLSS, ray tracing, Ray Reconstruction) is CMAC's to say, which also knows what
    // F1 changed (`cmac-hle` `settings::beer_rr`).
    if rtx {
        let on = super::more_better::beer_row_on(c);
        // (What it is with nothing chosen is no line: on, or off while "New picture work" is.)
        let value = if on != test_build::off(&c.extra, test_build::PICTURE) { "" } else if on { "1" } else { "0" };
        menu.push(ForMenu {
            key: "rr_raw",
            value: value.to_owned(),
            switch: if value.is_empty() { "" } else { super::more_better::BEER },
            switch_value: value.to_owned(),
            why: if on { "Beer RR on" } else { "Beer RR turned off" },
            file: MenuFile::Menu,
        });
    }
    if let Some(preset) = super::more_better::of(c) {
        hand_preset(preset, c, &mut menu);
    }
    // 2026-12-22. F1's row of the shader translator shows what Settings > Advanced has, and a
    // choice made there comes back ([`follow_menu`]). The variable itself goes with what is
    // typed below, over the default mode's.
    if rtx {
        menu.push(ForMenu {
            key: "shader_translator",
            value: if lmb_translator(c) { LMB_TRANSLATOR } else { "standard" }.to_owned(),
            switch: "",
            switch_value: String::new(),
            why: "the shader translator of Settings > Advanced",
            file: MenuFile::Menu,
        });
    }
    // The test scripts' `MUD_` names (`MUD_KEYS`, `MUD_REC_AUTO`,
    // `MUD_TIME_OF_DAY`, ...) under cmac's names; on an AMD card also the
    // settings they type (2026-12-22, `twins`). A typed `CMAC_` one wins.
    for (k, v, why) in twins::of(&c.extra, c.maker) {
        set(&k, v, why);
    }
    for (k, v) in typed(&c.extra) {
        // (Beer RR's own row, handed over above; any other word is typed by hand.)
        if rtx && k == super::more_better::BEER && matches!(v.trim(), "0" | "1") {
            continue;
        }
        // (Mud-Vision's switch: the frame generator row's, handed above where GDFG generates on an
        // AMD card, and never on another card, 2026-12-29.)
        if k == super::choices::MUD_VISION {
            continue;
        }
        // (An older launcher's sharpness: said by today's row, `test_build`.)
        if test_build::replaced(&k, &v) {
            continue;
        }
        // 2026-12-17. This picture choice has no engine environment binding.
        // Use the ordinary menu handoff so later F1 changes survive. The
        // first launch without an ini is handled when CMAC creates it.
        if k == "CMAC_MOTION_BLUR" {
            let value = match v.trim().to_ascii_lowercase().as_str() {
                "0" | "off" => "off",
                "1" | "on" => "on",
                "default" => "default",
                _ => continue,
            };
            menu.push(ForMenu { key: "motion_blur", value: value.to_owned(), switch: "CMAC_MOTION_BLUR",
                switch_value: value.to_owned(), why: "motion blur chosen in the launcher", file: MenuFile::Settings });
            continue;
        }
        // (2026-12-31: the other effects' On goes into F1's file too, which may have them off. As a
        // switch it would lock F1's row and be a new name for the same shaders. Their Off is the
        // switch it always was.)
        if effect_on(&k, &v)
            && let Some(&(_, key)) = F1_EFFECTS.iter().find(|(switch, _)| *switch == k)
        {
            menu.push(ForMenu { key, value: "on".to_owned(), switch: "", switch_value: String::new(), why: "turned on in the launcher", file: MenuFile::Settings });
            continue;
        }
        // 2026-12-27 (the cold-cache flights). The cache folder as every other reader takes it
        // (`learning::cache_folder`): empty or quotes only keeps CMAC's own above (the engine
        // would fall back to a third folder), a relative one goes under `home`.
        if k == "CMAC_CACHE_DIR" {
            if let (dir, learning::CacheFrom::Typed) = learning::cache_folder(c, home) {
                set(&k, dir.to_string_lossy().into_owned(), "typed in the launcher");
            }
            continue;
        }
        set(&k, v, "typed in the launcher");
    }
    // 2026-12-23. "Adaptive Engine" turned off by hand (`CMAC_ADAPTIVE=0`, typed above): every
    // learning part's switch as `0` too, over anything typed or chosen, so the engine runs these
    // parts as the release before. Untouched (the card's default) nothing is written: another
    // card than AMD's starts exactly as before.
    if test_build::adaptive_off_by_hand(&c.extra) {
        for switch in test_build::LEARNING_SWITCHES {
            set(switch, "0".to_owned(), "Adaptive Engine off");
        }
    }
    // A switch typed in the launcher wins, as before.
    menu.retain(|m| !env.contains_key(m.switch));
    // (The frame generator chosen, for the black box: after the last `set`, 2026-12-29.)
    said.extend(generator_line);
    said.extend(mud_vision_line);
    // (The learning parts asked for, one line for the run's log and a tester's report.)
    said.push(learning::launch_line(&c.extra, c.maker));
    // (2026-12-28, AMD's Low and Medium ray-traced shadows: which way they went, for the run's
    // log and report.)
    if let Some(line) = amd_rays_line(c) {
        said.push(line);
    }
    (env, said, menu)
}

/// The engine's switch for the translator that makes its shaders, and its value for another
/// port's (2026-12-22, `cmac-gpu`'s `lmb081.rs`; Settings > Advanced and F1).
const TRANSLATOR: &str = "CMAC_SHADER_TRANSLATOR";
const LMB_TRANSLATOR: &str = "lmb081";

/// Whether the choices `c` ask for LMB's translator.
fn lmb_translator(c: &Choices) -> bool {
    typed(&c.extra).get(TRANSLATOR).is_some_and(|v| v.trim() == LMB_TRANSLATOR)
}

/// The optional components' folders where Ready Check installed them
/// (2026-12-19): XeSS on any card CMAC plays on, NVIDIA's on an RTX card,
/// the MFG Unlocker on one before RTX 50 and DLSS INT8 on an RTX 20 or 30
/// (so F1 shows their rows only there).
#[derive(Clone, Debug, Default)]
pub(super) struct Components {
    pub xess: Option<PathBuf>,
    pub streamline: Option<PathBuf>,
    pub mfg: Option<PathBuf>,
    pub int8: Option<PathBuf>,
}

/// DLSS 5's runtime folders under the components' `root`, for CMAC on an RTX
/// card: each one where its `nvngx_dlssnr.dll` is, whether or not DLSS 5 is
/// chosen before Play, since F1 can turn it on mid-game (2026-12-19).
fn neural_folders(rtx: bool, root: &Path) -> Vec<(&'static str, PathBuf, &'static str)> {
    if !rtx {
        return Vec::new();
    }
    [("CMAC_NR_PATH", "dlss", "DLSS 5's signed runtime, installed"), ("CMAC_NR_COMPAT_PATH", "dlss-nr-compat", "DLSS 5's openNR runtime, installed")]
        .into_iter()
        .map(|(switch, folder, what)| (switch, root.join(folder), what))
        .filter(|(_, dir, _)| dir.join("nvngx_dlssnr.dll").is_file())
        .collect()
}

/// Intel's XeSS files packed in this program, unpacked under `home\xess-files` before a
/// start that plays with XeSS frame generation as the frame generation row's generator on
/// an AMD or Intel card, where Ready Check's are not installed (2026-12-29); `cmac_env`
/// then names their folder (`pack::xess_folder_of`). Ready Check's copy, the same files
/// by its pins, stays first where it is installed.
fn provide_xess(c: &Choices, home: &Path) {
    if !c.xess_fg_main() || c.fsr == 0 || super::addons::installed("xess").is_some() {
        return;
    }
    match pack::xess_unpacked(home) {
        Ok(Some(dir)) => tracing::info!(dir = %dir.display(), "Intel XeSS frame generation: the files packed in mudskipper.exe"),
        Ok(None) => tracing::warn!("Intel XeSS frame generation chosen, but this launcher was built without Intel's XeSS files and Ready Check's are not installed"),
        Err(e) => tracing::warn!("Intel XeSS frame generation: unpacking Intel's files failed: {e:#}"),
    }
}

pub(super) fn component_folders(rtx: bool) -> Components {
    use super::addons::installed;
    Components {
        xess: installed("xess"),
        streamline: installed("streamline").filter(|_| rtx),
        mfg: installed("mfg").filter(|_| rtx && this_card_takes_mfg_unlocker()),
        int8: installed("dlss-int8").filter(|_| rtx && !this_card_runs_dlss_g()),
    }
}

/// What the rows of the optional components hand to CMAC's F1 start rows,
/// in its menu file (2026-12-19; `cmac run` turns each into its switch
/// before the title starts). A row is handed where its component is
/// installed, or where it was on, so that turning it off or removing the
/// component reaches the game. An off value goes without a switch: CMAC's
/// own default, and its F1 row not held by a variable.
/// - XeSS frame generation: Off, 2x, 3x, 4x, with CMAC's upscaler on (it
///   takes the frames' inputs from it; `cmac-gpu` `xefg.rs`).
/// - Frame generation backend: CMAC's own, or Streamline.
/// - The MFG Unlocker (third-party; at the player's own risk): with Streamline's frame
///   generation alone, as another port loads it.
/// - DLSS INT8 acceleration: on an RTX 20 or 30 card upscaling by DLSS.
fn menu_component_choices(c: &Choices, parts: &Components, upscales: bool, by_dlss: bool) -> Vec<ForMenu> {
    use super::choices::{FG_BACKEND, INT8, XESS_FG};
    let mut out = Vec::new();
    let mut hand = |key: &'static str, value: &str, switch: &'static str, on: bool, why: &'static str| {
        out.push(ForMenu {
            key,
            value: value.to_owned(),
            switch: if on { switch } else { "" },
            switch_value: if on { value.to_owned() } else { String::new() },
            why,
            file: MenuFile::Menu,
        });
    };
    // (As the frame generation row's other generator, 2026-12-29: within what the card is
    // offered, 2x on AMD.)
    let xess = if c.xess_fg_main() { XESS_FG[usize::from(c.xess_fg_times() - 1).min(XESS_FG.len() - 1)].0 } else { XESS_FG[c.xess_fg.min(XESS_FG.len() - 1)].0 };
    if parts.xess.is_some() || c.xess_fg != 0 {
        let on = parts.xess.is_some() && upscales && xess != "0";
        hand("xess_fg", if on { xess } else { "0" }, "CMAC_XESS_FG", on, if on { "XeSS frame generation chosen" } else { "XeSS frame generation off, not installed, or not upscaling" });
    }
    let streamline = parts.streamline.is_some() && FG_BACKEND[c.fg_backend.min(FG_BACKEND.len() - 1)].0 == "streamline";
    if parts.streamline.is_some() || c.fg_backend != 0 {
        hand(
            "fg_backend",
            if streamline { "streamline" } else { "ngx" },
            "CMAC_FG_BACKEND",
            streamline,
            if streamline { "Streamline chosen for frame generation" } else { "CMAC's own frame generation" },
        );
    }
    if parts.mfg.is_some() || c.mfg_unlocker {
        let on = c.mfg_unlocker && parts.mfg.is_some() && streamline && this_card_takes_mfg_unlocker();
        hand("mfg_unlocker", if on { "1" } else { "0" }, "CMAC_MFG_UNLOCKER", on, if on { "the MFG Unlocker chosen (third-party)" } else { "the MFG Unlocker off, not installed, or without Streamline" });
    }
    let int8 = INT8[c.int8.min(INT8.len() - 1)].0;
    if parts.int8.is_some() || c.int8 != 0 {
        let on = parts.int8.is_some() && by_dlss && int8 != "off" && !this_card_runs_dlss_g();
        hand("dlss_int8", if on { int8 } else { "off" }, "CMAC_DLSS_INT8", on, if on { "DLSS INT8 chosen" } else { "DLSS INT8 off, not installed, not upscaling by DLSS, or not an RTX 20 or 30 card" });
    }
    out
}


/// The game's own ray tracing settings for a level of `RT_LEVELS` above Off
/// (2026-12-06): Low, the sun's and local lights' ray-traced shadows at the
/// game's low and no rays for distant lights or moving objects; Medium,
/// both at medium with moving objects; High, both at high with moving
/// objects. The keys are cmac's settings file's (its "untested" section:
/// cmac writes them where the game reads them, while it runs).
///
/// (High was `default`, the game's own value, until 2026-12-08: on the
/// console graphics that is the sun's and local lights' shadows at low,
/// lower than Medium, so High gave the blockiest shadows ("rt_directional_
/// shadows medium (the title's low)" in the run's log). Distant
/// lights stay off, the console's own, for the frame rate.)
/// Cmac's workaround for blocky sun shadows on NVIDIA cards, from its
/// troubleshooting guide (upstream #1003, 2026-12-06): the sun's screen-space
/// shadows off and soft shadows at low (2026-12-08). Its third step,
/// ray-traced sun shadows at low, is [`NVIDIA_RT_SHADOWS`].
const SUN_SHADOW_FIX: [(&str, &str); 2] = [("directional_screen_space_shadow_quality", "0"), ("shadow_soft_shadows", "low")];

/// The ray-traced shadows an NVIDIA RTX card keeps at the console's own low
/// at any Ray tracing level (2026-12-08): above it they are drawn in square
/// blocks on NVIDIA (seen in screenshots at medium and high). The third
/// step of cmac's fix above, and its first for blocky shadows above 1080p.
/// It replaces, on NVIDIA, the earlier High (2026-12-08, set while the
/// blocks were taken to come from Medium).
const NVIDIA_RT_SHADOWS: [(&str, &str); 2] = [("rt_directional_shadows", "low"), ("rt_local_shadows", "low")];

/// Whether this start's preset is one of the two Xbox consoles (Low, Medium; 2026-12-24,
/// `Choices::preset`): their ray-traced sun and local-light shadows are the console's own low
/// ([`NVIDIA_RT_SHADOWS`]) on every card, not the Ray tracing level's. (Potato traces no rays;
/// Ultra is LARP More Better's preset as it is. High is the PS5 Pro with Medium rays, its
/// shadows the level's, 2026-12-24.)
///
/// On an AMD card (2026-12-28): not, unless
/// [`AMD_CONSOLE_RT_SHADOWS`] is typed in Extra. Low and Medium's sun and local-light shadows
/// then follow the Ray tracing level chosen, as High's do. NVIDIA and other cards as before.
fn console_rays(c: &Choices) -> bool {
    console_preset_rays(c) && (c.maker != Maker::Amd || amd_console_rt_shadows(&c.extra))
}

/// Low or Medium, the two Xbox consoles' presets.
fn console_preset_rays(c: &Choices) -> bool {
    matches!(c.preset, "low" | "medium")
}

/// The switch, typed in Extra (`=1`), that gives an AMD card Low and Medium's console low
/// ray-traced sun and local-light shadows back: the behaviour before 2026-12-28.
pub(super) const AMD_CONSOLE_RT_SHADOWS: &str = "MUD_AMD_CONSOLE_RT_SHADOWS";

fn amd_console_rt_shadows(extra: &str) -> bool {
    super::choices::extra(extra).get(AMD_CONSOLE_RT_SHADOWS).is_some_and(|v| bench_drain::word_on(v))
}

/// Whether this start's Low or Medium preset on an AMD card has its ray-traced sun and
/// local-light shadows at the Ray tracing level's, not the console's low (2026-12-28).
fn amd_rays_follow_level(c: &Choices) -> bool {
    c.maker == Maker::Amd && c.ray_tracing && console_preset_rays(c) && !amd_console_rt_shadows(&c.extra)
}

/// The launch line for the run's log and report where it matters: an AMD card, Low or Medium,
/// rays on. `None` elsewhere (NVIDIA and other cards say nothing new).
fn amd_rays_line(c: &Choices) -> Option<String> {
    if c.maker != Maker::Amd || !c.ray_tracing || !console_preset_rays(c) {
        return None;
    }
    let level = RT_LEVELS.get(c.rt_level).map_or("?", |(k, _)| k);
    Some(if amd_console_rt_shadows(&c.extra) {
        format!("amd.rt_shadows: the {} preset keeps the console's low sun and local-light shadows ({AMD_CONSOLE_RT_SHADOWS})", c.preset)
    } else {
        format!("amd.rt_shadows: the {} preset's sun and local-light shadows follow the Ray tracing level ({level})", c.preset)
    })
}

/// The console the command line names for `c`: the Series S where it is chosen; the Series X
/// for the presets that are one (Medium, High and Ultra, 2026-12-24: over the console the
/// in-game menu chose); else none, and the engine goes by F1's choice.
fn console_named(c: &Choices) -> Option<&'static str> {
    if c.series_s {
        Some("series-s")
    } else if matches!(c.preset, "medium" | "high" | "ultra") {
        Some("series-x")
    } else {
        None
    }
}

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

// (`stream_budget`, the title's streamed memory lowered on the command line
// on a card under 10.5 GB to what the memory plan found, 1.5 to 2.5 GB, and
// `MUD_CMAC_STREAM_BUDGET`; `small_card`, `small_ram` and
// `small_card_asked`: taken out 2026-12-08 with the card safety feature
// and the tier system. The game streams by its own
// budget on every card; cmac's own `stream_budget` option still sets one.)

/// What one of the graphics presets (2026-12-22, `more_better`) sets on F1's rows beside
/// those the launcher has a choice of its own for: the key, the value and its file. The
/// game's levels: the preset's, every other at `default`, the game's own. In the menu's
/// file an empty value is no line, the row's own first value. No effect of the picture
/// (`experimental::EFFECTS`): they are the player's.
fn preset_values(preset: &mudskipper_menu::lmb_presets::Preset) -> Vec<(&'static str, &'static str, MenuFile)> {
    let mut all: Vec<_> = preset.all_levels().into_iter().map(|(key, value)| (key, value, MenuFile::Settings)).collect();
    // (`rt_local_shadows` is the Ray tracing level's here, no row of its own.)
    let levels = experimental::ALL.iter().chain(experimental::PICTURE).filter(|f| !experimental::is_effect(f)).map(|f| f.key);
    for key in levels.chain(["rt_local_shadows", "scaling_mode"]) {
        if all.iter().all(|a| a.0 != key) {
            all.push((key, "default", MenuFile::Settings));
        }
    }
    all.push(("texture_detail", "full", MenuFile::Settings));
    all.push(("frame_warp", "default", MenuFile::Settings));
    for key in ["rt_quality", "stream_budget", "dlss_preset", "upscaler_sharpener", "rt_gi_ultra"] {
        all.push((key, "", MenuFile::Menu));
    }
    all
}

/// Puts [`preset_values`] among what is handed to F1's files (`menu`). A row the
/// launcher hands over already keeps its value unless the preset names it: so
/// cmac's fix for blocky sun shadows on NVIDIA stays with a preset that says
/// nothing of them, and none of the five says anything of them (2026-12-22,
/// `lmb_presets::KEPT_LOW`). A level chosen by hand in Settings, and a detail distance or
/// ray tracing level changed since the preset was chosen, go before it.
fn hand_preset(preset: &mudskipper_menu::lmb_presets::Preset, c: &Choices, menu: &mut Vec<ForMenu>) {
    let by_hand = experimental::chosen(&c.extra);
    let draw = if c.draw != 0 { draw_settings(c.draw).map(|d| d.0).to_vec() } else { Vec::new() };
    let rays = if super::more_better::rays_changed(c) { rt_settings(c.rt_level).map(|r| r.0).to_vec() } else { Vec::new() };
    for (key, value, file) in preset_values(preset) {
        let named = preset.all_levels().iter().any(|l| l.0 == key);
        let own = by_hand.iter().any(|(k, _)| *k == key) || draw.contains(&key) || rays.contains(&key);
        if menu.iter().any(|m| m.key == key) && (own || !named) {
            continue;
        }
        menu.retain(|m| m.key != key);
        menu.push(ForMenu { key, value: value.to_owned(), switch: "", switch_value: String::new(), why: PRESET_WHY, file });
    }
}

/// Why [`hand_preset`]'s rows are handed over.
const PRESET_WHY: &str = "the graphics preset chosen";

/// F1 reads it when another preset is chosen there, the launcher when one is chosen here.
const PRESET_BEFORE: &str = "preset_before";

/// Every row of F1's files one of those presets sets, with its file.
fn preset_rows(preset: &mudskipper_menu::lmb_presets::Preset) -> Vec<(&'static str, MenuFile)> {
    let mut all: Vec<_> = preset_values(preset).into_iter().map(|(key, _, file)| (key, file)).collect();
    for (key, file) in preset
        .options(true)
        .into_iter()
        .map(|(key, _)| (key, MenuFile::Settings))
        .chain(preset.starts().into_iter().map(|(key, _)| (key, MenuFile::Menu)))
        .chain([("rr_raw", MenuFile::Menu)])
    {
        if all.iter().all(|a| a.0 != key) {
            all.push((key, file));
        }
    }
    all
}

/// [`PRESET_BEFORE`]'s value for a title whose files hold `settings` and `menu`.
fn preset_before(preset: &mudskipper_menu::lmb_presets::Preset, settings: &str, menu: &str) -> String {
    let mut all: Vec<String> = preset_rows(preset)
        .into_iter()
        .filter_map(|(key, file)| {
            let start = file == MenuFile::Menu;
            let value = ini_value(if start { menu } else { settings }, key)?;
            (!value.is_empty() && !value.eq_ignore_ascii_case("default") && !value.contains('|'))
                .then(|| format!("{}{key}:{value}", if start { "+" } else { "" }))
        })
        .collect();
    // (Never empty: an empty line would not be kept.)
    all.push("kept:1".to_owned());
    all.join("|")
}

/// What the launcher last wrote into cmac's settings files, in cmac's own
/// folder (`key = value` lines).
const MENU_MARK: &str = "launcher-wrote-settings.txt";

/// The line of [`MENU_MARK`] that says a preset was picked since the last start: `1`, or `0` where
/// another profile was picked after it ([`preset_picked`]). A start takes it out; one that could not
/// write all of it leaves [`TRIED`], and the start after it is the last to try.
const PICKED: &str = "preset_picked";
const TRIED: &str = "2";

/// Whether the mark `last` says that a picked preset waits to be written whole.
fn waits_in(last: &BTreeMap<String, String>) -> bool {
    last.get(PICKED).is_some_and(|v| v == "1" || v == TRIED)
}

/// The rows of F1's files that change the picture or the speed, beside the game's own levels and
/// what the launcher hands over by itself ([`presets_rows`]), with what each rests at: the
/// engine's own default (empty: no line). Never one of the player's own ([`PLAYERS_ROWS`]). A new
/// row of F1's goes into one of the two lists (`every_row_of_f1_is_a_presets_or_the_players`).
const PRESET_SETS: [(&str, MenuFile, &str); 46] = [
    ("reflection_test", MenuFile::Settings, "default"),
    // (Best picture sets it.)
    ("rain_fix", MenuFile::Settings, "default"),
    ("graphics_quality_preset", MenuFile::Settings, "default"),
    ("sharpen_intensity", MenuFile::Settings, "default"),
    ("neural_rendering_scale", MenuFile::Settings, "default"),
    ("neural_rendering_passes", MenuFile::Settings, "default"),
    ("neural_rendering_style", MenuFile::Settings, "default"),
    ("neural_rendering_strength", MenuFile::Settings, "default"),
    ("neural_rendering_detail", MenuFile::Settings, "default"),
    ("neural_rendering_local_tone", MenuFile::Settings, "default"),
    ("neural_rendering_skin_detail", MenuFile::Settings, "default"),
    ("neural_rendering_auto_mask", MenuFile::Settings, "default"),
    ("neural_rendering_preset", MenuFile::Settings, "default"),
    ("rt_gi_ultra", MenuFile::Menu, ""),
    ("rt_experimental", MenuFile::Menu, ""),
    ("rt_q3_probes", MenuFile::Menu, ""),
    ("rt_probe_atlas_32", MenuFile::Menu, ""),
    ("rr_denoiser", MenuFile::Menu, ""),
    ("rt_gi_ultra_hold", MenuFile::Menu, ""),
    ("rr_raw", MenuFile::Menu, ""),
    ("full_reflections", MenuFile::Menu, ""),
    ("dlss_preset", MenuFile::Menu, ""),
    ("dlss_int8", MenuFile::Menu, ""),
    ("fsr_version", MenuFile::Menu, ""),
    ("upscaler_sharpener", MenuFile::Menu, ""),
    ("aniso16", MenuFile::Menu, ""),
    ("texture_sharpness", MenuFile::Menu, ""),
    ("hair_tile_shadows", MenuFile::Menu, ""),
    // (With `frame_generation`: another generator beside it.)
    ("xess_fg", MenuFile::Menu, ""),
    // (The console mode: each preset names its own on the command line, [`console_named`].)
    ("console", MenuFile::Menu, ""),
    ("texture_detail", MenuFile::Settings, "full"),
    ("draw_scale", MenuFile::Settings, "default"),
    ("crowd_density", MenuFile::Settings, "default"),
    ("traffic_density", MenuFile::Settings, "default"),
    ("rt_local_shadows", MenuFile::Settings, "default"),
    ("rt_quality", MenuFile::Menu, ""),
    // The engine's speed: its threads and how it draws. None of them prepares shaders again.
    ("thin_scheduler", MenuFile::Menu, ""),
    ("thin_threads", MenuFile::Menu, ""),
    ("thread_roles", MenuFile::Menu, ""),
    ("occlusion_avx512", MenuFile::Menu, ""),
    ("next_heap_ahead", MenuFile::Menu, ""),
    ("tls_direct", MenuFile::Menu, ""),
    ("job_futex", MenuFile::Menu, ""),
    ("sysdep_queue_wake", MenuFile::Menu, ""),
    ("lock_shard", MenuFile::Menu, ""),
    ("inline_compute_v2", MenuFile::Menu, ""),
];

/// The rows a preset sets that the launcher hands over by itself, most of them at every start, with
/// the same.
const PRESET_HANDS: [(&str, MenuFile, &str); 11] = [
    ("upscaler", MenuFile::Settings, "default"),
    ("upscaler_mode", MenuFile::Settings, "default"),
    ("upscaler_sharpening", MenuFile::Settings, "default"),
    ("neural_rendering", MenuFile::Settings, "default"),
    ("frame_generation", MenuFile::Settings, "default"),
    ("frame_generator", MenuFile::Settings, "default"),
    ("reflex", MenuFile::Settings, "default"),
    ("antilag2", MenuFile::Settings, "default"),
    ("graphics_preset", MenuFile::Settings, "default"),
    ("ray_reconstruction", MenuFile::Settings, "default"),
    ("ray_tracing", MenuFile::Menu, ""),
];

/// The player's own rows, which no pick of a preset writes over (2026-12-29). (A More Better preset
/// has a row for four of them; at rest there, F1's value stays.)
#[rustfmt::skip]
pub(super) const PLAYERS_ROWS: &[&str] = &[
    // The frame cap and how frames come to the screen; the output, the window and its shape.
    "frame_rate", "background_fps", "desired_fps", "vsync", "sync_interval",
    "resolution", "scaling_mode", "display_mode", "ultrawide", "no_letterbox", "stretch",
    // The screen's own brightness, and the picture's warm tint, which is taste.
    "gamma", "exposure", "yellow_cast",
    // The picture's effects (2026-12-31).
    "motion_blur", "motion_blur_limit", "motion_blur_scale", "depth_of_field", "vignette",
    "aim_vignette", "dark_edges", "film_grain", "lens_flares", "heat_haze",
    // How aiming feels (Reflex 2), and how frames are generated.
    "frame_warp", "frame_warp_reach", "fg_backend", "fg_camera", "mfg_unlocker", "sl_hudless",
    // The budgets.
    "stream_budget", "card_budget",
    // The shaders, their cache, what the engine learns of them, and the driver's threads: changing one
    // can mean preparing the shaders again, which no pick should start by itself.
    "nvapi_cvv", "driver_background", "cache_cleanup", "pipeline_wait", "shader_translator",
    "library", "library_prefetch", "shader_tuning", "const_learn", "lds_auto_trim", "rt_nvapi_native",
    // The camera, and the weather the game plays.
    "first_person", "fov_third_on_foot", "fov_third_vehicle", "fov_first_on_foot", "fov_first_vehicle",
    "weather_fix", "varied_weather",
    // The controls and the controller, its sound with it.
    "left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve",
    "sensitivity", "invert_y", "wheel_invert", "vehicle_auto_center", "controls", "prompts",
    "ds_triggers", "ds_trigger_strength", "ds_trigger_pull", "ds_trigger_rumble", "ds_lightbar",
    "ds_haptics", "haptics_gain", "ds_ps5_feel", "ds_speaker", "ds_speaker_gain", "ds_police_radio",
    "ds_rumble_hum", "ds_bt_haptics",
    // The language, the menu, the HUD, the counters and panels, the achievements' notes.
    "language", "text", "see", "menu_side", "show_vars", "hud_placement", "hud_scale", "ultrawide_hud",
    "fps_counter", "perf_overlay", "perf_alerts", "advisor", "rec_pictures",
    "panel_shown", "panel_corner", "panel_beside", "panel_scale", "panel_opacity", "panel_color", "panel_small_detail",
    "achievement_popup", "achievement_sound", "achievement_notes",
];

/// The effects Settings has a switch for, each with its row in F1's settings file (2026-12-31).
const F1_EFFECTS: [(&str, &str); 5] = [
    ("CMAC_MOTION_BLUR", "motion_blur"),
    ("CMAC_DEPTH_OF_FIELD", "depth_of_field"),
    ("CMAC_AIM_VIGNETTE", "aim_vignette"),
    ("CMAC_DARK_EDGES", "dark_edges"),
    ("CMAC_HEAT_HAZE", "heat_haze"),
];

/// Whether `switch` typed as `value` turns one of [`F1_EFFECTS`] on, which it is without it too.
fn effect_on(switch: &str, value: &str) -> bool {
    F1_EFFECTS.iter().any(|(s, _)| *s == switch) && matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "on")
}

/// Whether F1's file has the effect of `switch` off (false for any other switch): what Settings
/// shows where nothing is chosen there.
pub(super) fn effect_off_in_f1(switch: &str) -> bool {
    let row = F1_EFFECTS.iter().find(|(s, _)| *s == switch);
    row.and_then(|(_, key)| menu_value(key)).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "off" | "0" | "false"))
}

/// The rows of F1's files a picked preset writes over or takes off ([`preset_picked`]), with what
/// each rests at: every one that changes the picture or the speed, also those no preset names, so
/// that a preset's picture and speed never hang on an old choice of F1's. Not the player's own.
fn presets_rows() -> impl Iterator<Item = (&'static str, MenuFile, &'static str)> {
    experimental::ALL
        .iter()
        .chain(experimental::PICTURE)
        .map(|f| (f.key, MenuFile::Settings, "default"))
        .chain(PRESET_SETS)
        .chain(PRESET_HANDS)
        .filter(|(key, ..)| !PLAYERS_ROWS.contains(key))
}

/// Every row a picked preset writes whatever was written before.
pub(super) fn picked_rows() -> impl Iterator<Item = &'static str> {
    presets_rows().map(|(key, ..)| key)
}

/// Whether `key` is one of [`picked_rows`].
pub(super) fn presets_row(key: &str) -> bool {
    picked_rows().any(|k| k == key)
}

/// A preset picked in the launcher, or Reset pressed (2026-12-29: picking the same
/// preset again left what F1 had changed): the next start writes all of its settings, whatever
/// was written before ([`hand_to_menu`]). `on`: said, or taken back (another profile). What it
/// was. `home` is the launcher's folder. (Taken back it is kept as such until the next start:
/// [`preset_unpicked`] knows by it that there was none.)
pub(super) fn preset_picked(home: &Path, on: bool) -> bool {
    let own = home.join("cmac");
    // (The engine never ran here: there is nothing of F1's.)
    if !own.is_dir() {
        return false;
    }
    let mut last = written_last(&own);
    let waited = waits_in(&last);
    let now = if on { "1" } else { "0" };
    if last.insert(PICKED.to_owned(), now.to_owned()).as_deref() != Some(now) {
        write_mark(&own, &last);
    }
    waited
}

/// Whether no start came since a button last said whether a preset is written whole
/// ([`preset_picked`]).
pub(super) fn pick_untried(home: &Path) -> bool {
    written_last(&home.join("cmac")).get(PICKED).is_some_and(|v| v != TRIED)
}

/// Undo of a pick: whether a preset is to be written whole is again as it was before it (`was`).
/// Not after a start, which has written what was picked: F1 may have been used since
/// (2026-12-29).
pub(super) fn preset_unpicked(home: &Path, was: bool) {
    if written_last(&home.join("cmac")).contains_key(PICKED) {
        preset_picked(home, was);
    }
}

/// A start without F1's files: nothing picked waits any more.
fn picked_done(own: &Path) {
    let mut last = written_last(own);
    if last.remove(PICKED).is_some() {
        write_mark(own, &last);
    }
}

fn write_mark(own: &Path, last: &BTreeMap<String, String>) {
    let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
    if let Err(e) = settings_file::write(&own.join(MENU_MARK), &text) {
        tracing::warn!("{} not written ({e})", own.join(MENU_MARK).display());
    }
    forget_waiting();
}

/// What [`pick_waits`] read last, and when.
static WAITING: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);

fn forget_waiting() {
    *WAITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Whether a picked preset waits for the next start to be written whole ([`preset_picked`]): F1's
/// files hold what was there before it until then. Read at most every two seconds, as
/// [`menu_value`]: the page asks at every paint.
pub(super) fn pick_waits() -> bool {
    let mut kept = WAITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, waits)) = *kept
        && !f1_read_anew()
        && at.elapsed() <= std::time::Duration::from_secs(2)
    {
        return waits;
    }
    let waits = f1_home().is_some_and(|home| waits_in(&written_last(&home.join("cmac"))));
    *kept = Some((std::time::Instant::now(), waits));
    waits
}

/// What the next start gives F1's row `key` with the choices `c` while a picked preset waits for it,
/// `default` where that is the game's own. `None` where nothing waits, or the row is the player's:
/// F1's file says it then.
pub(super) fn waiting_value(c: &Choices, key: &str) -> Option<String> {
    // (The page asks for a row at a time, for the choices, the preset's own and the defaults.)
    type Handed = (Choices, Vec<(&'static str, String)>);
    thread_local! { static LAST: std::cell::RefCell<Vec<Handed>> = const { std::cell::RefCell::new(Vec::new()) }; }
    if !pick_waits() || !presets_row(key) {
        return None;
    }
    // (As Play names the preset in use.)
    let c = Choices { preset: super::window::profiles::preset_for_start(c), ..c.clone() };
    LAST.with_borrow_mut(|last| {
        let at = last.iter().position(|(of, _)| *of == c).unwrap_or_else(|| {
            let none = PathBuf::new();
            let menu = cmac_env(&c, &Cmac { exe: none.clone(), shaders: none.clone() }, &none, &none).2;
            if last.len() == 4 {
                last.remove(0);
            }
            last.push((c.clone(), menu.into_iter().map(|m| (m.key, m.value)).collect()));
            last.len() - 1
        });
        // (Named twice, the last counts: [`hand_to_menu`].)
        Some(last[at].1.iter().rev().find(|(k, _)| *k == key).map_or_else(|| "default".to_owned(), |(_, v)| v.clone()))
    })
}

/// The options CMAC puts into the settings file it makes at a first start,
/// `key=value;...` (2026-12-19, [`hand_to_menu`]).
const SEED_SWITCH: &str = "CMAC_SEED_SETTINGS";

/// Cmac's twin of `MUD_SETTINGS_STORE`: its two settings files kept in the
/// one settings store (plan UI-2, 2026-12-07; off by default).
const STORE_SWITCH: &str = "CMAC_SETTINGS_STORE";

/// Hands the launcher's choices `menu` to cmac's settings file of each
/// title in `own\data` (`<title id>\settings.ini`, what the F1 menu shows
/// and changes): a value is written only when the launcher's choice differs
/// from what it wrote last time ([`MENU_MARK`]), so a change made in the game's
/// F1 menu stays until the launcher's own choice changes. A preset picked since the last
/// start is written whole, over F1's changes too ([`preset_picked`], 2026-12-29). With no title
/// folder yet, they become switches for this run (`env`). What was done.
fn hand_to_menu(own: &Path, menu: &[ForMenu], env: &mut BTreeMap<String, String>) -> Vec<String> {
    // With the one settings store (CMAC_SETTINGS_STORE=1, which the launcher
    // passes on with MUD_SETTINGS_STORE=1; plan UI-2, 2026-12-07), cmac's
    // two files are the store's `[cmac]` and `[cmac-menu]` parts.
    let store = env
        .get(STORE_SWITCH)
        .map_or_else(|| mudskipper_menu::store::asked(STORE_SWITCH), |v| v.trim() == "1")
        .then(mudskipper_menu::store::Store::in_user_dir)
        .flatten();
    hand_to(own, menu, env, store)
}

/// [`hand_to_menu`] into the settings store `store`, or into each title's two files.
fn hand_to(own: &Path, menu: &[ForMenu], env: &mut BTreeMap<String, String>, store: Option<mudskipper_menu::store::Store>) -> Vec<String> {
    let files: Vec<PathBuf> = std::fs::read_dir(own.join("data"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().join("settings.ini"))
        .collect();
    let mut said = Vec::new();
    let stored = store.as_ref().is_some_and(|s| !s.read_or_take(mudskipper_menu::store::CMAC, &files).is_empty());
    if files.is_empty() && !stored {
        // A setting of the game's own (ray tracing's levels, the shadow fix,
        // the detail distances) has no switch: CMAC puts it into the
        // settings file it makes this run (`CMAC_SEED_SETTINGS`, 2026-12-19;
        // before, it waited for the second start).
        let mut seeds = Vec::new();
        for m in menu {
            if m.switch.is_empty() {
                if m.file == MenuFile::Settings {
                    seeds.push(format!("{}={}", m.key, m.value));
                    said.push(format!("{} = {} ({}; in CMAC's new settings file this run)", m.key, m.value, m.why));
                } else if !m.value.is_empty() {
                    // (An empty one is no line, as a new file has it: 2026-12-22.)
                    said.push(format!("{} = {} at the next start (CMAC writes its settings file this run)", m.key, m.value));
                }
                continue;
            }
            env.insert(m.switch.to_owned(), m.switch_value.clone());
            said.push(format!("{}={} ({}; no settings file yet, a switch this run)", m.switch, m.switch_value, m.why));
        }
        if !seeds.is_empty() {
            env.insert(SEED_SWITCH.to_owned(), seeds.join(";"));
        }
        // (No file, so nothing of F1's to write over: what F1 changes in this run stays.)
        picked_done(own);
        return said;
    }
    let mark = own.join(MENU_MARK);
    let mut last = written_last(own);
    let picked = waits_in(&last);
    let tried = last.remove(PICKED).as_deref() == Some(TRIED);
    // (What could not be written, 2026-12-29: a row no title's file took is not kept as written.)
    let mut failed = false;
    let mut left = true;
    // Graphics presets set many rows of F1's files the launcher has none for: what those
    // held is kept when one is chosen, and comes back when it is left
    // ([`PRESET_BEFORE`]).
    let mut entered = Vec::new();
    if let Some(m) = menu.iter().find(|m| m.key == "graphics_preset") {
        use mudskipper_menu::lmb_presets::by_key;
        let (from, to) = (last.get(m.key).and_then(|v| by_key(v)), by_key(&m.value));
        let places: Vec<Option<&PathBuf>> = if store.is_some() { vec![None] } else { files.iter().map(Some).collect() };
        match (from, to) {
            (None, Some(to)) => {
                for place in places {
                    let text = |file| read_kept(store.as_ref(), &files, place, file);
                    match text(MenuFile::Settings).and_then(|settings| Ok(preset_before(to, &settings, &text(MenuFile::Menu)?))) {
                        Ok(kept) => entered.push((place, kept)),
                        Err(e) => {
                            failed = true;
                            said.push(format!("what was there before the graphics preset is not kept ({e})"));
                        }
                    }
                }
            }
            (Some(from), None) => {
                for place in places {
                    if let Err(e) = leave_preset(from, menu, &last, store.as_ref(), &files, place) {
                        failed = true;
                        // (A pick's second start leaves it again, by what the mark still has of it.)
                        left = !picked || tried;
                        said.push(format!("the {} preset's values not all taken back ({e})", from.name));
                    }
                }
                said.push(format!("{} left: its values in F1's files taken back where they were still its own", from.name));
            }
            _ => {}
        }
        // (All of a preset newly chosen is written, whatever was written before.)
        if from != to && left {
            for (key, _) in from.into_iter().chain(to).flat_map(preset_rows) {
                last.remove(key);
            }
        }
    }
    // A level of the game's own chosen here before and no longer (2026-12-23): back at the
    // game's, where F1's file still has what was written. (It stayed as it was: a lighter
    // level of one profile went on in the next.)
    let gone: Vec<&'static str> = experimental::ALL
        .iter()
        .chain(experimental::PICTURE)
        .map(|f| f.key)
        .filter(|key| last.get(*key).is_some_and(|v| v != "default") && menu.iter().all(|m| m.key != *key))
        .collect();
    for key in gone {
        let wrote = last.insert(key.to_owned(), "default".to_owned()).unwrap_or_default();
        let places: Vec<Option<&PathBuf>> = if store.is_some() { vec![None] } else { files.iter().map(Some).collect() };
        let (all, mut refused) = (places.len(), 0);
        for place in places {
            let text = match read_kept(store.as_ref(), &files, place, MenuFile::Settings) {
                Ok(text) => text,
                Err(e) => {
                    failed = true;
                    refused += 1;
                    said.push(format!("{key} not put back at the game's own ({e})"));
                    continue;
                }
            };
            if ini_value(&text, key).is_some_and(|now| now.eq_ignore_ascii_case(&wrote)) {
                match write_kept(store.as_ref(), place, MenuFile::Settings, &set_ini(&text, key, "default")) {
                    Ok(()) => said.push(format!("{key} back at the game's own (no longer chosen in the launcher)")),
                    Err(e) => {
                        failed = true;
                        refused += 1;
                        said.push(format!("{key} not put back at the game's own ({e})"));
                    }
                }
            }
        }
        if refused == all {
            last.insert(key.to_owned(), wrote);
        }
    }
    // A preset picked: a row of the picture or the speed that neither it nor the launcher gives a
    // value is the engine's own in it, so what F1 has there goes back too (2026-12-29).
    if picked {
        let rests: Vec<_> = presets_rows().filter(|(key, ..)| menu.iter().all(|m| m.key != *key)).collect();
        let places: Vec<Option<&PathBuf>> = if store.is_some() { vec![None] } else { files.iter().map(Some).collect() };
        for file in [MenuFile::Settings, MenuFile::Menu] {
            let mut refused = 0;
            for &place in &places {
                let was = match read_kept(store.as_ref(), &files, place, file) {
                    Ok(was) => was,
                    Err(e) => {
                        failed = true;
                        refused += 1;
                        said.push(format!("CMAC's {} not written ({e})", file.name()));
                        continue;
                    }
                };
                let mut text = was.clone();
                for (key, _, rest) in rests.iter().filter(|r| r.1 == file) {
                    let Some(now) = ini_value(&text, key).filter(|now| ![rest, "default"].iter().any(|r| now.eq_ignore_ascii_case(r))) else { continue };
                    text = if rest.is_empty() { without_key(&text, key).unwrap_or(text) } else { set_ini(&text, key, rest) };
                    said.push(format!("{key} back at the game's own, F1 had {now} (a preset picked in the launcher)"));
                }
                if text != was && let Err(e) = write_kept(store.as_ref(), place, file, &text) {
                    failed = true;
                    refused += 1;
                    said.push(format!("CMAC's {} not written ({e})", file.name()));
                }
            }
            if refused == places.len() {
                continue;
            }
            for (key, _, rest) in rests.iter().filter(|r| r.1 == file) {
                if let Some(wrote) = last.get_mut(*key) {
                    (*rest).clone_into(wrote);
                }
            }
        }
    }
    // (An effect that is not chosen here is F1's alone: turned on here later, it is written
    // whatever was written before. 2026-12-31.)
    for (_, key) in F1_EFFECTS {
        if menu.iter().all(|m| m.key != key) {
            last.remove(key);
        }
    }
    // (The files that could not be opened or written: each is waited for once, not for every row.)
    let (mut shut, mut written): (Vec<PathBuf>, Vec<PathBuf>) = (Vec::new(), Vec::new());
    for (n, m) in menu.iter().enumerate() {
        // (Named twice, by the detail distance or the ray tracing level and then by hand: the
        // last one counts. Both were written at every Play, over a change made in F1. 2026-12-23.)
        if menu[n + 1..].iter().any(|later| later.key == m.key && later.file == m.file) {
            continue;
        }
        // (A row no pick writes that Best picture's More Better preset only sets to rest: F1's value
        // stays, as if changed there after it. The sync interval however that preset was chosen,
        // 2026-12-29.)
        if m.why == PRESET_WHY && matches!(m.value.as_str(), "" | "default") && (picked && !presets_row(m.key) || m.key == "sync_interval") {
            last.insert(m.key.to_owned(), m.value.clone());
            continue;
        }
        // (An AMD card's default over a generator picked in F1 before the launcher ever handed that
        // default: its mark has none, or the `gdfg` older launchers wrote. F1's choice stays.)
        if m.key == "frame_generator" && m.value == "default" && !picked && last.get(m.key).is_none_or(|v| v == "gdfg") {
            let places: Vec<Option<&PathBuf>> = if store.is_some() { vec![None] } else { files.iter().map(Some).collect() };
            let has = |place| read_kept(store.as_ref(), &files, place, m.file).ok().and_then(|text| ini_value(&text, m.key));
            if let Some(own) = places.into_iter().filter_map(has).find(|v| F1S_OWN_GENERATORS.iter().any(|g| g.eq_ignore_ascii_case(v))) {
                last.insert(m.key.to_owned(), m.value.clone());
                said.push(format!("{} kept as the game's F1 menu has it ({own})", m.key));
                continue;
            }
        }
        if last.get(m.key) == Some(&m.value) && !(picked && presets_row(m.key)) {
            // (Nothing chosen here, 2026-12-22: nothing to say.)
            if m.value.is_empty() {
                continue;
            }
            said.push(format!("{} kept as the game's F1 menu has it (the launcher's choice, {}, is unchanged)", m.key, m.value));
            continue;
        }
        // (A row with one value at every detail distance, and not the one written before: the
        // launcher's own value has changed, not what the player chose, so a value F1 has had since
        // stays, 2026-12-31.)
        let wrote = last.get(m.key).filter(|_| m.why == DRAW_WHY && same_at_every_distance(m.key) && !(picked && presets_row(m.key))).cloned();
        let f1s = |text: &str| ini_value(text, m.key).filter(|now| wrote.as_ref().is_some_and(|wrote| !now.eq_ignore_ascii_case(wrote)));
        // (The graphics preset's name even if it was not written: what was there before it is taken
        // once, never from files that hold some of it. Not over one that was not left yet.)
        let named = m.key == "graphics_preset";
        if let Some(store) = &store {
            use mudskipper_menu::store::{CMAC, CMAC_MENU};
            let ns = match m.file {
                MenuFile::Settings => CMAC,
                MenuFile::Menu => CMAC_MENU,
            };
            let old: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(m.file.name())).collect();
            let text = store.read_or_take(ns, &old);
            if let Some(own) = f1s(&text) {
                last.insert(m.key.to_owned(), m.value.clone());
                said.push(format!("{} kept as the game's F1 menu has it ({own})", m.key));
                continue;
            }
            let new = match m.file {
                MenuFile::Settings => set_ini(&text, m.key, &m.value),
                MenuFile::Menu if m.value.is_empty() => without_key(&text, m.key).unwrap_or(text),
                MenuFile::Menu => set_line(&text, m.key, &m.value),
            };
            let mut kept = true;
            if let Err(e) = store.write(ns, &new) {
                failed = true;
                kept = false;
                said.push(format!("{} not written to {} ({e})", m.key, store.path().display()));
            } else {
                said.push(format!("{} = {} ({}) written to the settings store's [{ns}]", m.key, m.value, m.why));
            }
            if if named { left } else { kept } {
                last.insert(m.key.to_owned(), m.value.clone());
            }
            continue;
        }
        let (mut refused, mut own) = (0, 0);
        for settings in &files {
            let file = settings.with_file_name(m.file.name());
            if shut.contains(&file) {
                refused += 1;
                continue;
            }
            // (One that cannot be opened now is left as it is, 2026-12-30: it was taken for an empty
            // one and written over.)
            let text = match settings_file::to_change(&file) {
                Ok(text) => text,
                Err(e) => {
                    failed = true;
                    refused += 1;
                    said.push(format!("{} could not be opened and is left as it is ({e})", file.display()));
                    shut.push(file);
                    continue;
                }
            };
            if let Some(now) = f1s(&text) {
                own += 1;
                said.push(format!("{} kept as the game's F1 menu has it ({now})", m.key));
                continue;
            }
            let new = match m.file {
                MenuFile::Settings => set_ini(&text, m.key, &m.value),
                // (An empty value: the row's own first, which is no line there.)
                MenuFile::Menu if m.value.is_empty() => match without_key(&text, m.key) {
                    Some(new) => new,
                    None => continue,
                },
                MenuFile::Menu => set_line(&text, m.key, &m.value),
            };
            match settings_file::write_of_many(&file, &new) {
                Ok(()) if written.contains(&file) => {}
                Ok(()) => written.push(file),
                Err(e) => {
                    failed = true;
                    refused += 1;
                    said.push(format!("{} not written to {} ({e})", m.key, file.display()));
                    shut.push(file);
                }
            }
        }
        let kept = refused < files.len();
        if refused + own < files.len() {
            said.push(format!("{} = {} ({}) written to CMAC's {}", m.key, m.value, m.why, m.file.name()));
        }
        if if named { left } else { kept } {
            last.insert(m.key.to_owned(), m.value.clone());
        }
    }
    for file in written {
        if let Err(e) = settings_file::settle(&file) {
            said.push(format!("{} may not be on the disk yet ({e})", file.display()));
        }
    }
    for (place, kept) in entered {
        let text = read_kept(store.as_ref(), &files, place, MenuFile::Menu);
        if let Err(e) = text.and_then(|text| write_kept(store.as_ref(), place, MenuFile::Menu, &set_line(&text, PRESET_BEFORE, &kept))) {
            failed = true;
            said.push(format!("what was there before the graphics preset is not kept ({e})"));
        }
    }
    // HDR removed as an option (Round 5 R5-5, 2026-12-07): the lines an
    // earlier launcher or cmac's F1 left are dropped, so cmac starts in SDR.
    for (file, key) in CMAC_HDR_KEYS {
        last.remove(key);
        if let Some(store) = &store {
            use mudskipper_menu::store::{CMAC, CMAC_MENU};
            let ns = match file {
                MenuFile::Settings => CMAC,
                MenuFile::Menu => CMAC_MENU,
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
            if shut.contains(&path) {
                continue;
            }
            let Some(new) = settings_file::to_change(&path).ok().and_then(|t| without_key(&t, key)) else { continue };
            match settings_file::write(&path, &new) {
                Ok(()) => said.push(format!("{key} dropped from CMAC's {} (HDR is no option)", file.name())),
                Err(e) => said.push(format!("{key} not dropped from {} ({e})", path.display())),
            }
        }
    }
    // (A preset picked and one of the files not written, 2026-12-29: it waits for one more start.
    // Not for ever: the other file's rows, changed in F1, would go back at every start.)
    if picked && failed {
        if tried {
            said.push("the preset picked is again not all in CMAC's files: not tried any more until one is picked".to_owned());
        } else {
            last.insert(PICKED.to_owned(), TRIED.to_owned());
            said.push("the preset picked is not all in CMAC's files: the next start writes it again".to_owned());
        }
    }
    let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
    if let Err(e) = settings_file::write(&mark, &text) {
        said.push(format!("{} not written ({e})", mark.display()));
    }
    forget_waiting();
    said
}

/// One of cmac's two files: the settings store's part, else the one beside
/// `place`, a title's settings file (2026-12-22). An error where that cannot be opened: it
/// must not be written then.
fn read_kept(store: Option<&mudskipper_menu::store::Store>, files: &[PathBuf], place: Option<&PathBuf>, file: MenuFile) -> Result<String, String> {
    if let Some(store) = store {
        let old: Vec<PathBuf> = files.iter().map(|f| f.with_file_name(file.name())).collect();
        return Ok(store.read_or_take(store_part(file), &old));
    }
    place.map_or(Ok(String::new()), |f| settings_file::to_change(&f.with_file_name(file.name())).map_err(|e| e.to_string()))
}

/// [`read_kept`]'s file written; why not, if it could not be.
fn write_kept(store: Option<&mudskipper_menu::store::Store>, place: Option<&PathBuf>, file: MenuFile, text: &str) -> Result<(), String> {
    match (store, place) {
        (Some(store), _) => store.write(store_part(file), text).map_err(|e| e.to_string()),
        (None, Some(f)) => settings_file::write(&f.with_file_name(file.name()), text).map_err(|e| e.to_string()),
        (None, None) => Ok(()),
    }
}

/// The settings store's part of one of cmac's two files.
fn store_part(file: MenuFile) -> &'static str {
    match file {
        MenuFile::Settings => mudskipper_menu::store::CMAC,
        MenuFile::Menu => mudskipper_menu::store::CMAC_MENU,
    }
}

/// One changed in F1 since stays.
fn leave_preset(
    preset: &mudskipper_menu::lmb_presets::Preset,
    menu: &[ForMenu],
    last: &BTreeMap<String, String>,
    store: Option<&mudskipper_menu::store::Store>,
    files: &[PathBuf],
    place: Option<&PathBuf>,
) -> Result<(), String> {
    let mut settings = read_kept(store, files, place, MenuFile::Settings)?;
    let mut starts = read_kept(store, files, place, MenuFile::Menu)?;
    let kept = ini_value(&starts, PRESET_BEFORE).unwrap_or_default();
    let was = |key: &str| kept.split('|').filter_map(|part| part.split_once(':')).find(|(k, _)| *k == key).map(|(_, v)| v.to_owned());
    for (key, file) in preset_rows(preset) {
        if menu.iter().any(|m| m.key == key) {
            continue;
        }
        let Some(wrote) = last.get(key) else { continue };
        let start = file == MenuFile::Menu;
        let now = ini_value(if start { &starts } else { &settings }, key).unwrap_or_default();
        if !now.eq_ignore_ascii_case(wrote) {
            continue;
        }
        let before = was(&if start { format!("+{key}") } else { key.to_owned() });
        if !start {
            settings = set_ini(&settings, key, before.as_deref().unwrap_or("default"));
        } else if let Some(before) = before {
            starts = set_line(&starts, key, &before);
        } else if let Some(new) = without_key(&starts, key) {
            starts = new;
        }
    }
    if let Some(new) = without_key(&starts, PRESET_BEFORE) {
        starts = new;
    }
    write_kept(store, place, MenuFile::Settings, &settings)?;
    write_kept(store, place, MenuFile::Menu, &starts)
}

/// Cmac's lines HDR left, by file (Round 5 R5-5, 2026-12-07): its F1
/// Picture row and its paper white start row.
const CMAC_HDR_KEYS: [(MenuFile, &str); 2] = [(MenuFile::Settings, "hdr"), (MenuFile::Menu, "hdr_paper_white")];

/// `text` (cmac's settings or menu file) without `key`'s lines, if it had
/// one; its other lines, line ends included, as they are (R5-5, 2026-12-07).
fn without_key(text: &str, key: &str) -> Option<String> {
    let is_key = |l: &str| {
        let body = l.split([';', '#']).next().unwrap_or("");
        body.split_once('=').is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key))
    };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines.iter().any(|l| is_key(l)).then(|| lines.into_iter().filter(|l| !is_key(l)).collect())
}

/// `text` (cmac's menu file: `key = value` lines, as cmac writes them) with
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
/// is, else added under `[picture]` (cmac's section of these keys), the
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

/// The settings the presets differ in, and the player's motion blur and depth of field, for
/// [`preset_line`]: F1's key, the switch that goes before F1's file, and the file.
const SAID_OF_PRESET: [(&str, &str, MenuFile); 17] = [
    ("graphics_preset", "CMAC_GRAPHICS_PRESET", MenuFile::Settings),
    ("upscaler", "CMAC_UPSCALER", MenuFile::Settings),
    ("upscaler_mode", "CMAC_UPSCALER_SCALE", MenuFile::Settings),
    ("ray_tracing", "CMAC_RT", MenuFile::Menu),
    ("rt_directional_shadows", "", MenuFile::Settings),
    ("rt_local_shadows", "", MenuFile::Settings),
    ("rt_dynamic_shadows", "", MenuFile::Settings),
    ("ray_reconstruction", "", MenuFile::Settings),
    ("rr_raw", "CMAC_RR_RAW", MenuFile::Menu),
    ("rt_quality", "CMAC_RT_QUALITY", MenuFile::Menu),
    ("texture_detail", "CMAC_TEXTURE_DETAIL", MenuFile::Settings),
    ("directional_shadow_quality", "", MenuFile::Settings),
    ("reflection_quality", "", MenuFile::Settings),
    ("motion_blur", "CMAC_MOTION_BLUR", MenuFile::Settings),
    ("depth_of_field", "CMAC_DEPTH_OF_FIELD", MenuFile::Settings),
    ("frame_generation", "CMAC_FRAME_GENERATION", MenuFile::Settings),
    ("reflex", "CMAC_REFLEX", MenuFile::Settings),
];

/// One line for a start's log (2026-12-29): the preset's name and what the launcher handed the
/// engine for this start, not what the engine then made of it. Read back after [`hand_to_menu`],
/// in the engine's own order: its switch where one is given, else F1's file, else what a new file
/// is made with; `default` where none says anything. `look` is the preset the choices are to the
/// letter (`own` where they are none's).
fn preset_line(c: &Choices, own: &Path, env: &BTreeMap<String, String>, look: &str) -> String {
    let name = |id: &str| match id {
        "potato" => "Potato",
        "low" => "Performance",
        "medium" => "Balanced",
        "high" => "Quality",
        "ultra" => "Best picture",
        _ => "own settings",
    };
    // (A flight from the command line names no preset in use: the one the settings are.)
    let picked = if c.preset.is_empty() { look } else { c.preset };
    let changed = if picked == look { "" } else { ", changed" };
    let files = title_settings(own);
    let store = env
        .get(STORE_SWITCH)
        .map_or_else(|| mudskipper_menu::store::asked(STORE_SWITCH), |v| v.trim() == "1")
        .then(mudskipper_menu::store::Store::in_user_dir)
        .flatten();
    let newest = files.iter().max_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok());
    let text = |file| read_kept(store.as_ref(), &files, newest, file).unwrap_or_default();
    let (settings, menu) = (text(MenuFile::Settings), text(MenuFile::Menu));
    let seeds = env.get(SEED_SWITCH).map_or("", String::as_str);
    let values = SAID_OF_PRESET.map(|(key, switch, file)| {
        let value = env
            .get(switch)
            .cloned()
            .or_else(|| ini_value(if file == MenuFile::Settings { &settings } else { &menu }, key))
            .or_else(|| seeds.split(';').filter_map(|s| s.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| v.to_owned()))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "default".to_owned());
        format!("{key}={value}")
    });
    format!("{} ({picked}{changed}), values handed to the engine: console={} {}", name(picked), console_named(c).unwrap_or("as F1 has it"), values.join(" "))
}

/// Each title's `settings.ini` in cmac's data folder `own\data` (the files
/// [`hand_to_menu`] writes; 2026-12-11).
pub(super) fn title_settings(own: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(own.join("data"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.path().join("settings.ini"))
        .collect()
}

/// What the launcher wrote last into cmac's files ([`MENU_MARK`]), by key
/// (read as [`hand_to_menu`] reads it; 2026-12-11).
fn written_last(own: &Path) -> BTreeMap<String, String> {
    settings_file::read(&own.join(MENU_MARK))
        .text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect()
}

/// The launcher's choices and the game's F1 menu as one setting each where
/// cmac plays (2026-12-11: F1's frame cap superseded the launcher's, and F1 had turned frame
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
/// and is written ([`hand_to_menu`]). CMAC's, in `home\cmac` (CMAC for
/// AMD's `home\larp-amd` went with it on 2026-12-11). Mudskipper's own engine
/// already shares its F1's (read back by `Choices::read`). Whether anything
/// changed.
pub(super) fn follow_menu(c: &mut Choices, home: &Path) -> bool {
    let own = home.join("cmac");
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
            use mudskipper_menu::store::{CMAC, CMAC_MENU};
            return store.read_or_take(if file == MenuFile::Settings { CMAC } else { CMAC_MENU }, &paths);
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
    // What the launcher had before F1's changes: what one of the presets chosen there is
    // left for again.
    let first = c.clone();
    // (The rows of `test_build` first, their groups before all: what Beer RR's row and the
    // others rest at goes by them. 2026-12-22.)
    // (A preset picked and not written yet, 2026-12-29: what F1's files hold of its rows is from
    // before it, no change made since.)
    let waits = waits_in(&last);
    for (key, file) in test_build::ROWS.iter().map(|r| (r.key, MenuFile::Menu)).chain(FOLLOWED) {
        if waits && presets_row(key) {
            continue;
        }
        let now = ini_value(if file == MenuFile::Settings { &settings } else { &menu }, key);
        // (Beer RR on is no line in F1's file, nor what any row of `test_build` rests at, 2026-12-22.)
        let now = if (key == "rr_raw" || test_build::row(key).is_some()) && !menu.trim().is_empty() {
            let usual = |v: &String| key == "rr_raw" && v == "1" && !test_build::off(&c.extra, test_build::PICTURE);
            Some(now.filter(|v| !usual(v)).unwrap_or_default())
        } else {
            now
        };
        // (The generator is written only while frame generation is on, so a launcher that never had
        // it on wrote none: F1's default then. Another card's generator is not followed, [`adopt`].)
        let wrote = last.get(key).cloned().or_else(|| (key == "frame_generator").then(|| "default".to_owned()));
        let (Some(now), Some(wrote)) = (now, wrote) else {
            continue;
        };
        if same_value(key, &now, &wrote) && !(with_it && key == "upscaler_mode") {
            continue;
        }
        let mut next = c.clone();
        if adopt(&mut next, key, &now) && handed(&next, home, key).is_some_and(|v| same_value(key, &v, &now)) {
            tracing::info!(key, menu = %now, launcher = %wrote, "changed in the game's F1 menu: the launcher's choice follows");
            with_it |= key == "upscaler" && c.fsr == 0 && next.fsr != 0;
            if key == "graphics_preset" {
                follow_preset(&first, &mut next, home, &menu, &wrote, &mut last);
            }
            *c = next;
            last.insert(key.to_owned(), now);
            followed = true;
        }
    }
    // (An effect changed in F1 since its row was written from here: F1's from now on, and Settings
    // shows what F1's file has, 2026-12-31.)
    for (switch, key) in F1_EFFECTS {
        let changed = ini_value(&settings, key).zip(last.get(key)).is_some_and(|(now, wrote)| !same_value(key, &now, wrote));
        if changed && typed(&c.extra).contains_key(switch) {
            c.extra = super::recommend::with_typed(&c.extra, switch, None);
            last.remove(key);
            followed = true;
        }
    }
    if followed {
        let mark = own.join(MENU_MARK);
        // (As [`hand_to_menu`] writes it.)
        let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
        if let Err(e) = settings_file::write(&mark, &text) {
            tracing::warn!("{} not written ({e})", mark.display());
        }
    }
    followed
}

/// What the launcher held `first` is kept for leaving it here, and what the launcher
/// would hand over for it counts as written (`last`), so that a row changed in F1 after
/// the preset stays as it was changed.
fn follow_preset(first: &Choices, c: &mut Choices, home: &Path, menu: &str, wrote: &str, last: &mut BTreeMap<String, String>) {
    let (from, to) = (mudskipper_menu::lmb_presets::by_key(wrote), super::more_better::of(c));
    if to.is_some() {
        super::more_better::keep_first(first, c, &ini_value(menu, "rt_quality").unwrap_or_default());
    }
    let rows: Vec<&str> = from.into_iter().chain(to).flat_map(preset_rows).map(|(key, _)| key).filter(|key| !SHARED.contains(key)).collect();
    for key in &rows {
        last.remove(*key);
    }
    let cmac = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
    for m in cmac_env(c, &cmac, home, Path::new("")).2 {
        if rows.contains(&m.key) {
            last.insert(m.key.to_owned(), m.value);
        }
    }
}

/// The rows of [`FOLLOWED`] a preset sets that are followed one by one.
const SHARED: [&str; 16] = [
    "upscaler",
    "upscaler_mode",
    "upscaler_sharpening",
    "neural_rendering",
    "neural_rendering_scale",
    "neural_rendering_passes",
    "neural_rendering_style",
    "neural_rendering_strength",
    "neural_rendering_detail",
    "neural_rendering_local_tone",
    "neural_rendering_skin_detail",
    "neural_rendering_auto_mask",
    "neural_rendering_preset",
    "frame_generation",
    "reflex",
    "ray_tracing",
];

/// The choices the launcher and cmac's F1 menu share, followed back from F1
/// ([`follow_menu`], 2026-12-11), by the key and file cmac keeps each in.
/// In this order: the upscaler before its mode, and both before frame
/// generation, which needs one. (CMAC for AMD's Anti-Lag 2 and FSR version
/// went with it on 2026-12-11.)
const FOLLOWED: [(&str, MenuFile); 33] = [
    ("resolution", MenuFile::Settings),
    ("upscaler", MenuFile::Settings),
    ("upscaler_mode", MenuFile::Settings),
    ("upscaler_sharpening", MenuFile::Settings),
    ("neural_rendering", MenuFile::Settings),
    ("neural_rendering_scale", MenuFile::Settings),
    // DLSS 5's eight live controls (2026-12-22, `choices::NEURAL_ROWS`).
    ("neural_rendering_passes", MenuFile::Settings),
    ("neural_rendering_style", MenuFile::Settings),
    ("neural_rendering_strength", MenuFile::Settings),
    ("neural_rendering_detail", MenuFile::Settings),
    ("neural_rendering_local_tone", MenuFile::Settings),
    ("neural_rendering_skin_detail", MenuFile::Settings),
    ("neural_rendering_auto_mask", MenuFile::Settings),
    ("neural_rendering_preset", MenuFile::Settings),
    ("frame_generation", MenuFile::Settings),
    // Mud-Vision or the default, on an AMD card only (2026-12-30, [`adopt`]): after frame generation,
    // which it needs.
    ("frame_generator", MenuFile::Settings),
    ("frame_rate", MenuFile::Settings),
    ("reflex", MenuFile::Settings),
    // AMD Anti-Lag 2 (back 2026-12-22, one engine for both makers).
    ("antilag2", MenuFile::Settings),
    ("graphics_preset", MenuFile::Settings),
    // (After the preset, which may turn them on: 2026-12-22.)
    ("ray_reconstruction", MenuFile::Settings),
    ("rr_raw", MenuFile::Menu),
    ("ray_tracing", MenuFile::Menu),
    ("display_mode", MenuFile::Menu),
    ("perf_overlay", MenuFile::Menu),
    // The optional components' start rows (2026-12-19): the backend before
    // the unlocker, which needs it.
    ("xess_fg", MenuFile::Menu),
    ("fg_backend", MenuFile::Menu),
    ("mfg_unlocker", MenuFile::Menu),
    ("dlss_int8", MenuFile::Menu),
    // The achievements' options (2026-12-22).
    ("achievement_popup", MenuFile::Menu),
    ("achievement_sound", MenuFile::Menu),
    ("achievement_notes", MenuFile::Menu),
    // The shader translator's row (2026-12-22, [`lmb_translator`]).
    ("shader_translator", MenuFile::Menu),
];

/// Whether F1's value `a` and `b` of `key` are the same choice (2026-12-11,
/// [`follow_menu`]): caps by their rate ([`cap_of_rate`]), the rest by word.
fn same_value(key: &str, a: &str, b: &str) -> bool {
    if key == "frame_rate" {
        return cap_of_rate(a) == cap_of_rate(b);
    }
    // (F1's own default for the two, by its word: 2026-12-22.)
    let word = |v: &str| match (key, v.trim()) {
        ("graphics_preset", "default") => "console".to_owned(),
        ("ray_reconstruction", "default") => "off".to_owned(),
        (_, v) => v.to_owned(),
    };
    let (a, b) = (word(a), word(b));
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The launcher's choices `c` changed to cmac's F1 value `v` of `key`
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
            "xess" => {
                // XeSS picked in F1 (2026-12-19): the launcher's XeSS choice.
                c.xess_sr = true;
                if c.fsr == 0 {
                    c.fsr = 1;
                }
                true
            }
            word @ ("dlss" | "fsr") => {
                c.xess_sr = false;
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
        // DLSS 5 (2026-12-19): on keeps the size chosen (full if none), off
        // turns it off; the size follows only while it is on.
        "neural_rendering" => {
            if is("off") {
                c.neural = 0;
                true
            } else if is("on") {
                c.neural = c.neural.max(1);
                true
            } else {
                false
            }
        }
        "neural_rendering_scale" if c.neural != 0 => NEURAL.iter().skip(1).position(|s| is(s.0)).map(|at| c.neural = at + 1).is_some(),
        "frame_generation" => match v.to_ascii_lowercase().as_str() {
            "off" => {
                c.framegen = false;
                true
            }
            "2x" | "3x" | "4x" | "5x" | "6x" => {
                c.framegen = true;
                c.framegen_times = v.as_bytes()[0] - b'0';
                true
            }
            _ => false,
        },
        // F1's Mud-Vision or its default on an AMD card (2026-12-30): Settings' frame generator row
        // (`CMAC_AMD_MUDVISION=1` in the Extra settings, or not). Any other card's or word: not followed.
        "frame_generator" if super::choices::mud_vision_offered(c.maker) => match v.to_ascii_lowercase().as_str() {
            MUD_VISION_WORD => {
                c.extra = super::choices::with_line(&c.extra, super::choices::MUD_VISION, "1");
                true
            }
            "default" => {
                c.extra = super::choices::without_line(&c.extra, super::choices::MUD_VISION);
                true
            }
            _ => false,
        },
        "frame_rate" => cap_of_rate(v).map(|cap| c.cap = cap).is_some(),
        "reflex" => REFLEX.iter().position(|r| is(r.0)).map(|at| c.reflex = at).is_some(),
        "graphics_preset" => {
            let left = is("default") && super::more_better::named(c.graphics).is_some();
            let at = if left { Some(super::choices::CONSOLE_GRAPHICS) } else { GRAPHICS.iter().position(|g| is(g.0)) };
            at.map(|at| super::more_better::follow(c, at)).is_some()
        }
        "ray_reconstruction" => match v.to_ascii_lowercase().as_str() {
            word @ ("on" | "off" | "default") => {
                super::more_better::set_ray_reconstruction(c, word == "on");
                true
            }
            _ => false,
        },
        "rr_raw" => match v {
            "" | "0" | "1" => {
                let on = if v.is_empty() { !test_build::off(&c.extra, test_build::PICTURE) } else { v == "1" };
                super::more_better::set_beer_row(c, on);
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
        "antilag2" => ANTILAG.iter().position(|a| is(a.0)).map(|at| c.antilag = at == 1).is_some(),
        // The optional components' start rows (2026-12-19).
        "xess_fg" => super::choices::XESS_FG.iter().position(|x| is(x.0)).map(|at| c.xess_fg = at).is_some(),
        "fg_backend" => super::choices::FG_BACKEND.iter().position(|b| is(b.0)).map(|at| c.fg_backend = at).is_some(),
        "mfg_unlocker" => match v {
            "0" | "1" => {
                c.mfg_unlocker = v == "1";
                true
            }
            _ => false,
        },
        "dlss_int8" => super::choices::INT8.iter().position(|m| is(m.0)).map(|at| c.int8 = at).is_some(),
        // The achievements' options (2026-12-22), kept in the Extra settings
        // as the start options are.
        key if experimental::start_usual(key).is_some() => {
            let known = is("0") || is("1");
            if known {
                c.extra = super::recommend::with_typed(&c.extra, &format!("{}{key}", experimental::START_PREFIX), Some(v));
            }
            known
        }
        // The rows of `test_build` (2026-12-22): F1's value, or none where it has no line.
        key if test_build::row(key).is_some() => test_build::row(key)
            .and_then(|row| test_build::adopt(&c.extra, row, v))
            .map(|extra| c.extra = extra)
            .is_some(),
        // The shader translator (2026-12-22): F1's choice typed as Settings types it, and only
        // that taken out again (another translator typed by hand stays).
        "shader_translator" => match v {
            LMB_TRANSLATOR => {
                c.extra = super::recommend::with_typed(&c.extra, TRANSLATOR, Some(LMB_TRANSLATOR));
                true
            }
            "standard" => {
                if lmb_translator(c) {
                    c.extra = super::recommend::with_typed(&c.extra, TRANSLATOR, None);
                }
                true
            }
            _ => false,
        },
        // DLSS 5's eight live controls (2026-12-22): a row of
        // `choices::NEURAL_ROWS` and one of its values, whether DLSS 5 is on
        // or not ([`cmac_env`] hands them on either way). Any other key: none.
        _ => super::choices::NEURAL_ROWS
            .iter()
            .enumerate()
            .find(|(_, row)| row.menu == key)
            .is_some_and(|(n, row)| row.values.iter().position(|&w| is(w)).map(|at| c.neural_more[n] = at).is_some()),
    }
}

/// The value of `key` the launcher would hand cmac's F1 menu for the choices
/// `c` (2026-12-11, [`follow_menu`]): as [`cmac_env`] makes them; none where
/// it hands none.
fn handed(c: &Choices, home: &Path, key: &str) -> Option<String> {
    let cmac = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
    cmac_env(c, &cmac, home, Path::new("")).2.into_iter().find(|m| m.key == key).map(|m| m.value)
}

/// The launcher's cap (`choices::CAPS`' milliseconds) for cmac's F1 frame
/// cap `rate` (2026-12-11, [`follow_menu`]): `uncapped` (or 0) none. Not a
/// rate: nothing. (CMAC for AMD's 240 as none went with it, 2026-12-11.)
fn cap_of_rate(rate: &str) -> Option<String> {
    let rate = rate.trim();
    if rate.eq_ignore_ascii_case("uncapped") {
        return Some(super::choices::UNCAPPED.to_owned());
    }
    let r = rate.parse::<f64>().ok().filter(|r| r.is_finite() && *r >= 0.0)?;
    Some(if r == 0.0 { super::choices::UNCAPPED.to_owned() } else { format!("{:.3}", 1000.0 / r) })
}

#[cfg(test)]
thread_local! {
    /// The launcher's folder whose F1 files a test's Settings show; none: no file of the PC the
    /// tests run on is read.
    pub(super) static F1_FOR_TEST: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// Whether they are kept for two seconds as the launcher keeps them (the search's timing),
    /// or read at every call.
    pub(super) static F1_KEPT_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether F1's files are read again at every call: in the tests, which change them in between.
fn f1_read_anew() -> bool {
    #[cfg(test)]
    {
        !F1_KEPT_FOR_TEST.get()
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// The launcher's folder, for what F1's files hold ([`menu_value`], [`pick_waits`]).
fn f1_home() -> Option<PathBuf> {
    #[cfg(test)]
    {
        F1_FOR_TEST.with_borrow(Clone::clone)
    }
    #[cfg(not(test))]
    {
        super::home().ok()
    }
}

/// What F1 holds for `key` in cmac's settings file, for the launcher's F1 rows
/// that have no value of their own (2026-12-20: no Auto row). The file is read at
/// most every two seconds: the page asks at every paint.
pub(crate) fn menu_value(key: &str) -> Option<String> {
    held(MenuFile::Settings).as_ref().and_then(|f| ini_value(&f.text, key))
}

/// The same for a start option, kept in the menu's own file (2026-12-22).
pub(crate) fn menu_start(key: &str) -> Option<String> {
    held(MenuFile::Menu).as_ref().and_then(|f| ini_value(&f.text, key))
}

/// What F1's files say, as numbers that change with it: how often each was found changed, and
/// whether a picked preset waits ([`pick_waits`]). For a page that keeps what it worked out.
pub(super) fn f1_turn() -> (u64, u64, bool) {
    let turn = |file| held(file).as_ref().map_or(0, |f| f.turn);
    (turn(MenuFile::Settings), turn(MenuFile::Menu), pick_waits())
}

/// One of F1's files as last read.
struct Held {
    at: std::time::Instant,
    text: String,
    /// One more each time it held something else than before.
    turn: u64,
}

fn held(file: MenuFile) -> std::sync::MutexGuard<'static, Option<Held>> {
    static KEPT: [std::sync::Mutex<Option<Held>>; 2] = [const { std::sync::Mutex::new(None) }; 2];
    let mut kept = KEPT[file as usize].lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if f1_read_anew() || kept.as_ref().is_none_or(|f| f.at.elapsed() > std::time::Duration::from_secs(2)) {
        let text = f1_home()
            .and_then(|home| title_settings(&home.join("cmac")).iter().find_map(|f| std::fs::read_to_string(f.with_file_name(file.name())).ok()))
            .unwrap_or_default();
        let turn = kept.as_ref().map_or(1, |f| f.turn + u64::from(f.text != text));
        *kept = Some(Held { at: std::time::Instant::now(), text, turn });
    }
    kept
}
/// `key`'s value in `text` (cmac's settings file: `key = value` lines in
/// sections, `;` and `#` comments), trimmed; none without the key
/// (2026-12-11, [`follow_menu`]).
fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let body = l.split([';', '#']).next().unwrap_or("");
        let (k, v) = body.split_once('=')?;
        k.trim().eq_ignore_ascii_case(key).then(|| v.trim().to_owned())
    })
}

/// Whether cmac keeps its files in the one settings store for the choices
/// `c` (as [`cmac_env`] and [`hand_to_menu`] decide it; 2026-12-11).
fn store_for(c: &Choices) -> Option<mudskipper_menu::store::Store> {
    let typed = typed(&c.extra);
    let on = match typed.get(STORE_SWITCH) {
        Some(v) => v.trim() == "1",
        None => mudskipper_menu::store::asked("MUD_SETTINGS_STORE") || mudskipper_menu::store::asked(STORE_SWITCH),
    };
    on.then(mudskipper_menu::store::Store::in_user_dir).flatten()
}

/// Copies Mudskipper's saves and the title's local storage into cmac's data
/// folder for each title cmac has none of yet, so a first cmac start goes on
/// from Mudskipper's progress. Mudskipper's files are only read. What was
/// copied. (Since 2026-12-31 a copy that fails stops the start once, so that
/// it is known before the game makes saves of its own, and is tried again at
/// every start after it, [`NOT_COPIED`]. A fresh game gets none.)
fn seed_saves(c: &Choices, home: &Path, to: &Path) -> Result<Vec<String>> {
    if c.fresh_game {
        return Ok(Vec::new());
    }
    let named = c.settings(false).get("MUD_DATA_DIR").cloned().or_else(|| std::env::var("MUD_DATA_DIR").ok());
    let from = named.filter(|v| !v.trim().is_empty()).map_or_else(|| home.join("data"), PathBuf::from);
    let mark = to.with_file_name(NOT_COPIED);
    let missed = std::fs::read_to_string(&mark).unwrap_or_default();
    let (mut done, mut left, mut failed) = (Vec::new(), String::new(), None);
    let Ok(titles) = std::fs::read_dir(&from) else { return Ok(done) };
    for title in titles.filter_map(Result::ok).filter(|e| e.path().is_dir()) {
        let name = title.file_name().to_string_lossy().into_owned();
        let target = to.join(title.file_name());
        let again = missed.lines().any(|title| title == name);
        if target.exists() && !again {
            continue;
        }
        match seed_title(&title.path(), &target, &name) {
            Ok(parts) => done.extend(parts),
            Err(e) => {
                let _ = std::fs::remove_dir_all(coming(&target, &name));
                left.push_str(&format!("{name}\n"));
                if !again {
                    failed.get_or_insert_with(|| format!("{name}: {e}"));
                }
                done.push(format!("{name}: its saves were not copied ({e})"));
            }
        }
    }
    // (Not written: this start is stopped again next time, or the title is looked at once more.)
    if left.is_empty() && !missed.is_empty() {
        let _ = std::fs::remove_file(&mark);
    } else if left != missed {
        let _ = settings_file::write(&mark, &left);
    }
    match failed {
        Some(why) => Err(super::Refused::new("launcher.pop.failed.play.copy", why).into()),
        None => Ok(done),
    }
}

/// The titles whose saves could not be copied at an earlier start
/// ([`seed_saves`]), each on a line of its own, in cmac's folder.
const NOT_COPIED: &str = "saves-not-copied.txt";

/// Where the saves of the title `name` are copied to, beside their place `target`.
fn coming(target: &Path, name: &str) -> PathBuf {
    target.with_file_name(format!("{name}.new"))
}

/// Copies the saves and the local storage in `from` to the title `name`'s
/// folder `target`. What was copied. A file the game has made there since an
/// earlier copy failed is never written over: with one in its saves nothing is
/// copied, with one in its storage only the saves are.
fn seed_title(from: &Path, target: &Path, name: &str) -> std::io::Result<Vec<String>> {
    // (What cannot be looked at counts as the game's.)
    let own = |part: &str| {
        let place = target.join(part);
        !matches!(place.try_exists(), Ok(false)) && walkdir::WalkDir::new(place).into_iter().any(|e| e.map_or(true, |e| !e.file_type().is_dir()))
    };
    if own("saves") {
        return Ok(vec![format!("{name}: nothing, the game has made saves of its own since the copy failed")]);
    }
    // Copied beside its place and then put there whole (2026-12-30): a copy that stopped
    // half-way counted as cmac's own saves for good.
    let coming = coming(target, name);
    if coming.exists() {
        std::fs::remove_dir_all(&coming)?;
    }
    let mut parts = Vec::new();
    for part in ["saves", "storage"] {
        let source = from.join(part);
        if source.is_dir() && !own(part) {
            parts.push(format!("{name} {part}: {} files", copy_tree(&source, &coming.join(part))?));
        }
    }
    if parts.is_empty() {
        return Ok(parts);
    }
    if !target.exists() {
        settings_file::patiently(|| std::fs::rename(&coming, target))?;
        return Ok(parts);
    }
    // The saves last: with them in place the copy counts as done.
    for part in ["storage", "saves"] {
        let (new, place) = (coming.join(part), target.join(part));
        if !new.is_dir() {
            continue;
        }
        // (Only folders with no file in them are in its way, and `remove_dir` takes no other.)
        if place.exists() {
            for dir in walkdir::WalkDir::new(&place).contents_first(true) {
                std::fs::remove_dir(dir?.path())?;
            }
        }
        settings_file::patiently(|| std::fs::rename(&new, &place))?;
    }
    let _ = std::fs::remove_dir(&coming);
    Ok(parts)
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

/// Plays the game with cmac for the choices `c`, its output in `log_path`;
/// cmac's exit code.
pub(super) fn play(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    if !preparation::wait_for_ready(c) {
        return Ok(super::CANCELLED_CODE);
    }
    let own = home.join("cmac");
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let seeded = seed_saves(c, home, &own.join("data"))?;
    let fsr = super::fidelityfx(home)?;
    provide_xess(c, home);
    let (mut env, said, menu) = cmac_env(c, cmac, home, &fsr);
    let handed = hand_to_menu(&own, &menu, &mut env);
    let mut out = std::fs::File::create(log_path)?;
    // The launcher's lines and then cmac's own output go straight into this
    // file: the Console page follows it as it grows, from here (the file is
    // new) until the game has ended (2026-12-10, the launcher rework;
    // `super::console::follow`). The file itself is as before.
    let _console = super::console::follow(log_path);
    writeln!(out, "{}", super::window::found().line)?;
    if c.maker == Maker::NvidiaRtx {
        let name = native::in_use(c);
        writeln!(out, "engine         {name}, NVIDIA RTX card (DLSS, Ray Reconstruction, Reflex): {}", cmac.exe.display())?;
    } else if c.maker == Maker::Amd {
        // (2026-12-22, one engine for both makers.)
        writeln!(out, "engine         CMAC (AMD card: FSR, our own frame generation, Anti-Lag 2): {}", cmac.exe.display())?;
    } else {
        let (line, then) = off_nvidia_line();
        tracing::warn!(maker = ?c.maker, "{line}");
        writeln!(out, "engine         {line}: {}", cmac.exe.display())?;
        writeln!(out, "               {then}")?;
    }
    // (For Home, which offers another of its three by how this play ran, 2026-12-23.)
    writeln!(out, "{}", super::window::picture_line(c))?;
    writeln!(out, "preset         {}", preset_line(c, &own, &env, super::window::profiles::look_word(c)))?;
    for line in &said {
        writeln!(out, "cmac switch    {line}")?;
    }
    // What this PC gives the game and what was set for it (2026-12-06).
    if let Some(p) = super::memory::this_pc(c, &[]) {
        writeln!(out, "card memory    {}", super::memory::advice(c, &p))?;
    }
    for line in &handed {
        writeln!(out, "cmac settings  {line}")?;
    }
    for line in &seeded {
        writeln!(out, "saves          copied from Mudskipper's for CMAC's first start: {line}")?;
    }
    // NVIDIA's shader heap raised before cmac's first pipeline (2026-12-08).
    if c.maker == Maker::NvidiaRtx {
        shader_heap(cmac, home, &mut out, window);
    }
    let prepared = preload(cmac, c, game, &own, &env, &mut out, window);
    // The passes' bar is taken down, whatever they came to, and their
    // countdown ended, what it learnt of this PC kept.
    super::window::progress(window, None);
    super::countdown::end();
    if !prepared? {
        return Ok(super::CANCELLED_CODE);
    }
    // Where the rest is made in the game (no passes, PLAY NOW, or "Always compile
    // pipelines before playing" off, as on Mudskipper: `job_env`), cmac's
    // play-while-compiling (`CMAC_PLAY_COMPILE`, S2.3): its menu is not held and the pad
    // answers at once, the rest made beside the game, paused over 85% of the memory
    // commit (2026-12-07: X did nothing at the start screen until every
    // pipeline was made). A `CMAC_PLAY_COMPILE` in Extra still wins. Since 2026-12-13, with "Always compile pipelines before
    // playing" on, the rest is never made beside the game, PLAY NOW or not, and the start
    // screen's input is held until every pipeline is made; a press there shows the
    // engine's "compile all" notice (`cmac_gpu::pipeline::start_pressed_while_held`).
    // Off, as before. Either one in Extra still wins. 2026-12-19: no
    // pipelines are compiled in the game. Beside it (`CMAC_PLAY_COMPILE`) only after an
    // explicit Play now; after the passes (or Fast, or passes that could make no more)
    // whatever is left is made before the world with every worker, the title waiting at
    // its render phases ([`start_switch`]).
    let made_in_game = MADE_IN_GAME.swap(false, std::sync::atomic::Ordering::AcqRel);
    match start_switch(c.compile_first, made_in_game) {
        Some((name, value)) if !env.contains_key(name) => {
            env.insert(name.to_owned(), value.to_owned());
            if c.compile_first {
                writeln!(
                    out,
                    "compile all    {name}={value}: the start screen waits until every pipeline is made (a press says why){}",
                    if made_in_game { "; the rest is made at the game's menu (PLAY NOW)" } else { "" }
                )?;
            } else {
                writeln!(out, "play compile   {name}={value}: the rest is made beside the game (Play now was chosen)")?;
            }
        }
        Some(_) => {}
        None => writeln!(
            out,
            "prepared       nothing is made beside the game: any pipeline left is made before its world, with every worker"
        )?,
    }
    // 2026-12-17. Lazy creation applies only to actual play. A full pass
    // must still record and build the complete known pipeline set.
    if c.lazy_pipelines {
        env.entry("CMAC_LAZY_PIPELINES".to_owned()).or_insert_with(|| "1".to_owned());
    }
    // Cancel pressed after the passes ended: the game is not started
    // (2026-12-22; it started all the same, and the Cancel was lost).
    if super::CANCELLED.load(std::sync::atomic::Ordering::Acquire) {
        writeln!(out, "stop           cancelled before the game was started")?;
        return Ok(super::CANCELLED_CODE);
    }
    super::window::status(window, mudskipper_core::i18n::text("launcher.pop.status.starting"));
    // 2026-12-17. Bridge the final cache acknowledgement to actual spawn.
    super::window::progress(window, Some(super::Progress {
        step: 1, steps: 1, title: mudskipper_core::i18n::text("launcher.pop.status.starting").trim_end_matches('.').to_owned(), done: 0, total: 0,
        detail: mudskipper_core::i18n::text("launcher.pop.status.starting_detail").to_owned(),
    }));
    let mut cmd = command(cmac, c, game, &own, &env);
    // sc-streaming-25 (the AMD speed plan): on an AMD card with CMAC_AMD_BB_REPORT_AT_START typed,
    // the previous run's missing report written now, and the game told so; nothing otherwise.
    let vendor = crate::launcher::pc::pc().card.as_ref().map(|(vendor, ..)| *vendor);
    if let Some(done) = bb_report::before_start(&c.extra, vendor) {
        writeln!(out, "black box      {}", done.line())?;
        cmd.env(bb_report::DONE, done.mark());
    }
    // 2026-12-17. Resolve the menu beside this launcher, outside the engine cache.
    // (2026-12-18: or the kit this launcher carries, `launcher::start`.)
    if let Some(dir) = crate::mods::vise_dir() {
        cmd.env("CMAC_VISE_DIR", dir);
    }
    // 2026-12-30: the game's menus and panels are painted in the theme picked here
    // (`window::skin`, whose files are in this folder).
    cmd.env("CMAC_THEME_DIR", home);
    // 2026-12-30: a key changed on the Info page while the game runs is taken there at once
    // (`window::page_info`). By its other name: `CMAC_CONTROLS_WATCH` counts among the switches
    // that have every pipeline prepared again.
    if !env.contains_key("CMAC_CONTROLS_WATCH") {
        cmd.env("MUD_CONTROLS_WATCH", "1");
    }
    // And the keys changed in F1 are kept where an update leaves them.
    if let Some(dir) = super::keys_file::lasting(home, &cmac.exe) {
        cmd.env("MUD_CONTROLS_DIR", dir);
    }
    cmd.stdout(out.try_clone()?).stderr(out.try_clone()?);
    // (Its bar stays until the game's window is there, `super::window::playing`, 2026-12-30.)
    let spawned = cmd.spawn();
    if spawned.is_err() {
        super::window::progress(window, None);
    }
    let mut child = spawned.with_context(|| format!("CMAC could not be started ({})", cmac.exe.display()))?;
    // The game writes CMAC's warm manifest for this profile as it runs
    // ([`MANIFEST_PROFILE`], 2026-12-19).
    let pipelines = pipelines_dir(c, &own);
    manifest_now_for(&pipelines, &format!("{}-{}", preparation::stamp(c, true), preparation::effects(c, &own)));
    // Open while the game runs, closed when it ends: the same as on
    // Mudskipper (`super::window::playing`, 2026-12-07).
    // (With cmac's process, for the fish's glow, 2026-12-12.)
    super::window::playing(window, child.id());
    // Until it ends, by itself or by Stop (2026-12-22, `super::stop`).
    // (Where the engine keeps its saves, for Stop's look at a save being
    // written before it ends a game by force: the review of 2026-12-22.)
    let data = env.get("CMAC_DATA_DIR").map_or_else(|| own.join("data"), PathBuf::from);
    super::stop::wait(&mut child, &mut out, window, &data)
}

/// The start Play makes for the choices `c`, not started: the Benchmark
/// page's scene tool starts the game with it (2026-12-22, `super::benchmark`).
pub(super) fn play_command(cmac: &Cmac, c: &Choices, game: &Path, home: &Path) -> Result<Command> {
    let own = home.join("cmac");
    let fsr = super::fidelityfx(home)?;
    provide_xess(c, home);
    let (mut env, _, menu) = cmac_env(c, cmac, home, &fsr);
    hand_to_menu(&own, &menu, &mut env);
    tracing::info!("preset         {}", preset_line(c, &own, &env, super::window::profiles::look_word(c)));
    Ok(command(cmac, c, game, &own, &env))
}

/// Cmac on `game` with the run's switches `env`, in its own folder `own`,
/// without a console. As cmac's own package starts it: this PC's
/// environment, none of Mudskipper's switches or cmac's from the shell, then
/// the run's.
fn command(cmac: &Cmac, c: &Choices, game: &Path, own: &Path, env: &BTreeMap<String, String>) -> Command {
    engine_command(cmac, c, game, own, env, true)
}

// 2026-12-17. Use the same switch filtering, working directory and console
// for offline translation. Never pass --execute or title arguments to it.
fn engine_command(cmac: &Cmac, c: &Choices, game: &Path, own: &Path, env: &BTreeMap<String, String>, execute: bool) -> Command {
    let mut cmd = Command::new(&cmac.exe);
    cmd.arg("run").arg(game);
    if execute {
        cmd.arg("--execute");
    }
    if let Some(console) = console_named(c) {
        cmd.args(["--console", console]);
    }
    // (`--stream-budget` from the memory plan on a small card: gone
    // 2026-12-08, the card safety feature removed.)
    // `-- -skipToIIS` (cmac's own package passes it) sends the title straight
    // to loading. Since 2026-12-07 only with `MUD_SKIP_INTRO=1`: the game
    // starts at its start screen, a press plays its intro video, then it
    // loads, as on Mudskipper's engine, which never passed it. On 6 Dec
    // an RTX 4060 PC sat at that screen waiting for a press, so the launcher now says to press X, A or Enter there
    // (`launcher.status.press_start`).
    if execute && super::choices::skip_intro(c) {
        cmd.args(["--", "-skipToIIS"]);
    }
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        // (The old prefix too since 2026-12-12, as in the preload above.)
        if !(upper.starts_with("CMAC_") || super::legacy::switch(&upper).is_some() || upper.starts_with("MUD_") || mudskipper_core::names::is_old(&upper)) {
            cmd.env(k, v);
        }
    }
    // 2026-12-17. Neither inherited nor typed menu paths belong in
    // preparation. Play alone resolves the menu beside this launcher.
    cmd.envs(env).env_remove("CMAC_VISE_DIR");
    cmd.current_dir(own);
    // (A run that only prepares gives way to the launcher's own window,
    // 2026-12-23: its workers take every core, and the bar stuttered.)
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    let class = if execute { 0 } else { BELOW_NORMAL_PRIORITY_CLASS };
    cmd.stdin(Stdio::null()).creation_flags(super::CREATE_NO_WINDOW | class);
    cmd
}

/// The shader heap was asked for once this time the launcher runs: a
/// player who says No to Windows' prompt is not asked again until the
/// launcher is started again.
static HEAP_ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Raises NVIDIA's shader heap for cmac where it is still the driver's
/// 512 MiB: `cmac.exe nv-profile --mb 2048` (1024 on a card under 10 GB, as
/// cmac's own notes say), run with an administrator's rights, so Windows
/// asks the player once; the driver keeps it in its profile for `cmac.exe`
/// from then on. Added 2026-12-08: an RTX 5080 run ended at 7.5
/// minutes with the device removed (`0x887A0005`, card memory 13.1 of
/// 14.7 GB) with the heap at 512 MiB; cmac's log said so and its own
/// release notes name that crash and that fix (its v1.2.6-rc.2). The doctor
/// already told players the launcher would offer this at the next start,
/// and nothing did. Said in the run's output either way.
fn shader_heap(cmac: &Cmac, home: &Path, out: &mut std::fs::File, window: HWND) {
    let Some(now) = heap_now(&cmac.exe) else {
        let _ = writeln!(out, "nvidia         shader heap: the driver's profiles cannot be read; left as it is");
        return;
    };
    if let Some(mb) = now.filter(|&mb| mb >= 1024) {
        let _ = writeln!(out, "nvidia         shader heap: {mb} MiB (the driver's profile for cmac.exe)");
        return;
    }
    if HEAP_ASKED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        let _ = writeln!(out, "nvidia         shader heap: still the driver's 512 MiB (No was said to Windows' prompt this time)");
        return;
    }
    let card_mb = crate::launcher::pc::pc().card.as_ref().map_or(0, |&(_, _, bytes)| bytes >> 20);
    let want = heap_for(card_mb);
    // (A toast since 2026-12-22: the preparation's bar stands where a status
    // line would be, so Windows' question came without a word.)
    super::window::toast(window, mudskipper_core::i18n::text("launcher.pop.toast.driver"));
    // (The profile is by the program's name: this launcher's own cmac.exe raises it for every other.)
    let ran = pack::checked(home).map_err(|e| format!("{e:#}")).and_then(|(exe, _held)| elevated(&exe, &format!("nv-profile --mb {want}"), window));
    let said = match ran {
        Ok(0) => match heap_now(&cmac.exe).flatten() {
            Some(mb) => format!("raised from the driver's 512 MiB to {mb} MiB (cmac.exe nv-profile --mb {want})"),
            None => format!("cmac.exe nv-profile --mb {want} ran, but the profile still reads 512 MiB"),
        },
        Ok(code) => format!("cmac.exe nv-profile --mb {want} failed (exit {code}); still the driver's 512 MiB"),
        Err(why) => format!("not raised ({why}); still the driver's 512 MiB, asked again at the launcher's next start"),
    };
    tracing::info!("shader heap: {said}");
    let _ = writeln!(out, "nvidia         shader heap: {said}");
}

/// The shader heap to set for a card of `card_mb`: 2048 MiB, 1024 under
/// 10 GB (cmac's notes: "`--mb 2048` (1024 on 8 GB cards)").
// (Seen by `pcchecks` too since 2026-12-10, for the PC Checks page's shader
// heap check and its fixes: this, `heap_now`, `elevated` and `runs_dlss_g`.)
pub(super) fn heap_for(card_mb: u64) -> u32 {
    if card_mb > 0 && card_mb < 10 * 1024 { 1024 } else { 2048 }
}

/// The shader heap the driver's profile gives `cmac.exe`: `Some(Some(mb))`
/// where it is set, `Some(None)` at the driver's 512 MiB, `None` where it
/// cannot be read (cmac's `nv-profile` status, run without a window).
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

/// [`heap_now`] from `cmac nv-profile`'s text: the `cmac.exe:` line says
/// `shader heap not set (the driver's 512 MiB)` or `shader heap 2048 MiB
/// (0x80000000)`.
fn heap_in(text: &str) -> Option<Option<u32>> {
    let line = text.lines().find(|l| l.trim_start().to_ascii_lowercase().starts_with("cmac.exe:"))?;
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
    // (No test ever puts Windows' question on the screen.)
    if cfg!(test) {
        return Err("a test asks for nothing".to_owned());
    }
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

/// The mark of finished preload passes, in cmac's pipeline cache: which
/// cmac, which driver, and the size of the title's list then ([`Mark`]).
const PRELOAD_MARK: &str = "preloaded-by-launcher.txt";
/// Growth of the title's list (`created-pipelines.bin`, about 630 bytes a
/// pipeline) since the mark that asks for passes again: about a hundred
/// new pipelines, which compiled in play would keep ~10 GB.
const PRELOAD_GROWN: u64 = 64 * 1024;
/// Passes at most before play starts anyway. 100 since 2026-12-06 (was
/// 24): a pass no longer boots the title (cmac's `preload_before_title`),
/// so a PC with a small commit limit goes on until all are made ("doesn't
/// load the game unless the pipelines are complete"); two passes that make
/// none still end the passes.
const PRELOAD_PASSES: u32 = 100;
/// Commit kept free below the system's limit: a pass is ended inside it.
const PRELOAD_ROOM: u64 = 14 << 30;

/// Why: NVIDIA's shader compiler keeps 70 to 130 MB of commit for each pipeline it
/// compiles fresh and gives it back only when the process ends. On an RTX 5070 Ti with 32
/// GB and a 128 GB page file, three starts of cmac reached the system's 160 GB limit with
/// ~9,000 of the title's 60,619 listed pipelines still to compile, and failed there
/// (`memory allocation ... failed`). A pass is ended before the commit comes within
/// [`PRELOAD_ROOM`] of the limit ([`commit_ceiling`]); the next passes over every
/// graphics pipeline whose blob is on disk and goes on. Done once for a cmac, a driver
/// and a list ([`PRELOAD_MARK`]); `MUD_CMAC_PRELOAD=0` leaves it out. The launcher's
/// status line says the pass; its Cancel ends the pass and the run (false).
#[allow(clippy::too_many_arguments)]
/// The switch the game's start gets for "Always compile pipelines before
/// playing" ([`play`]): off, the rest is made beside the game, its controls
/// not held (`CMAC_PLAY_COMPILE=1`, 2026-12-07); on, the start screen's input
/// is held until every pipeline is made (`CMAC_STARTUP_INPUT=0`) and a press
/// there shows the engine's "compile all" notice (2026-12-13). The Mudskipper engine's are
/// `super::compile_switch`'s, the same on both engines.
pub(super) fn compile_switch(compile_first: bool) -> (&'static str, &'static str) {
    if compile_first { ("CMAC_STARTUP_INPUT", "0") } else { ("CMAC_PLAY_COMPILE", "1") }
}

/// The switch the game's start gets (2026-12-19): [`compile_switch`]'s held
/// start screen with "Always compile pipelines before playing" on; the
/// rest made beside the game (`CMAC_PLAY_COMPILE=1`) only where Play now
/// left the passes out (`made_in_game`, [`MADE_IN_GAME`]); else none: the
/// engine's default, its menu answering while the title waits at its render
/// phases for anything left, made with every worker. Before this a prepared
/// start without that switch still got `CMAC_PLAY_COMPILE=1`, and what was
/// kept in memory at the start was made beside the world by two workers.
fn start_switch(compile_first: bool, made_in_game: bool) -> Option<(&'static str, &'static str)> {
    if compile_first || made_in_game { Some(compile_switch(compile_first)) } else { None }
}

/// What [`preload`] has to do for `c`, before it begins (2026-12-19, for
/// [`super::countdown`]): the shader stage (`shaders`, from
/// [`preparation::shader_stage`]), and the pipelines a pass goes through
/// unless their mark covers them, as [`preload`] decides, with those of them
/// that have no blob on disk.
fn countdown_plan(cmac: &Cmac, c: &Choices, own: &Path, shaders: Option<bool>, force: bool) -> super::countdown::Plan {
    // (Every processor, as the engine's preparation since 2026-12-20.)
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 24));
    let pipelines = pipelines_dir(c, own);
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    let fast = prepares_offline(c.maker) && c.prepare_mode == 2;
    let blobs = blob_count(&pipelines);
    let mark_path = pipelines.join(format!("{}-{}", preparation::stamp(c, true), preparation::effects(c, own)));
    let now = Mark::now(cmac, c.maker, listed, blobs);
    let covered = !force
        && manifest_is_for(&pipelines, &mark_name(&mark_path))
        && std::fs::read_to_string(&mark_path).ok().and_then(|t| Mark::parse(&t)).is_some_and(|done| done.covers(&now));
    let (all, missing) = if fast || covered { (0, 0) } else { pipelines_to_go(listed, blobs) };
    super::countdown::Plan { shaders, pipelines: all, missing, workers }
}

/// About how many seconds the shaders and pipelines take to prepare for `c`
/// on this PC (2026-12-22, the first setup): the count Play's bar starts from
/// ([`countdown_plan`], [`super::countdown`]), and whether it is by the list
/// of what the game used here before (else nothing is known of the pipelines
/// the first pass finds). Reads the cache folder: not for the window's thread.
pub(super) fn expected(cmac: &Cmac, c: &Choices, home: &Path) -> (f64, bool) {
    let own = home.join("cmac");
    let shaders = preparation::shader_stage(cmac, c, &own, false);
    let plan = countdown_plan(cmac, c, &own, shaders, false);
    let listed = pipelines_dir(c, &own).join("created-pipelines.bin");
    let counted = std::fs::metadata(listed).is_ok_and(|m| m.len() > 0);
    (super::countdown::Countdown::new(super::countdown::costs(&own), plan).left(0.0), counted)
}

/// The file in CMAC's pipeline folder naming the graphics profile (its
/// pipeline mark's name) CMAC's warm manifest was last written for
/// (2026-12-19). The marks are one a profile, the manifest one for all:
/// written by every pass and every game for the switches it ran with (the
/// engine's `pipeline/manifest.rs`). So after Play on profile A, then B,
/// A's mark still covered A while the manifest was B's, and A's game threw
/// it away and described every listed pipeline again at its menu
/// (83,548 in four and a half minutes, 2026-12-18).
const MANIFEST_PROFILE: &str = "warm-manifest-profile.txt";

/// A pipeline mark's file name, which names its profile.
fn mark_name(mark_path: &Path) -> String {
    mark_path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Whether CMAC's warm manifest was last written for `profile` ([`MANIFEST_PROFILE`]);
/// where it is not known (a launcher before 2026-12-19), it is taken to be.
fn manifest_is_for(pipelines: &Path, profile: &str) -> bool {
    std::fs::read_to_string(pipelines.join(MANIFEST_PROFILE)).map_or(true, |text| text.trim() == profile)
}

/// CMAC's warm manifest was written for `profile` (a pass ended, or a game).
fn manifest_now_for(pipelines: &Path, profile: &str) {
    if let Err(error) = std::fs::write(pipelines.join(MANIFEST_PROFILE), profile) {
        tracing::warn!("The warm manifest's profile was not kept ({error})");
    }
}

/// The longest the engine's answer is waited for ([`engine_inputs`]): it
/// comes in a second or two, before any device is made.
const INPUTS_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// What CMAC's warm manifest follows from before a device is made, as the
/// engine itself says it for this run's switches (2026-12-22;
/// `CMAC_PRELOAD_STAGE=inputs`, the engine's `pipeline/manifest.rs`
/// `inputs_now`: its cache folder, its program, the shader replacements and
/// the switches a pipeline or a translation follows from). The profile's
/// name ([`preparation::stamp`]) is of every setting, sharpening and frame
/// generation too, which no pipeline follows from: by this answer such
/// profiles are told to be the same to the engine ([`twin_mark`]). `None`
/// from an engine that does not answer (one before this stage starts no
/// title without `--execute` and says nothing), one that fails or one ended
/// after [`INPUTS_WAIT`]: the passes then run as before.
fn engine_inputs(cmac: &Cmac, c: &Choices, game: &Path, own: &Path, env: &BTreeMap<String, String>) -> Option<(u64, u64)> {
    let path = own.join("preload-inputs.log");
    let log = std::fs::File::create(&path).ok()?;
    let mut cmd = engine_command(cmac, c, game, own, env, false);
    cmd.env("CMAC_PRELOAD", "1").env("CMAC_PRELOAD_STAGE", "inputs").stdout(log.try_clone().ok()?).stderr(log);
    let mut child = cmd.spawn().ok()?;
    let began = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if began.elapsed() < INPUTS_WAIT => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    inputs_said(&said_since(&path, 0))
}

/// The engine's answer in what it `said`: `PROGRESS inputs <a> <b>`, two
/// numbers and no more.
fn inputs_said(said: &str) -> Option<(u64, u64)> {
    let line = said.lines().rev().find_map(|line| line.trim().strip_prefix("PROGRESS inputs "))?;
    let mut numbers = line.split_whitespace().map(str::parse::<u64>);
    match (numbers.next(), numbers.next(), numbers.next()) {
        (Some(Ok(a)), Some(Ok(b)), None) => Some((a, b)),
        _ => None,
    }
}

/// The identity CMAC's warm manifest on disk was written under, its first
/// sixteen bytes as two numbers: the file `warm-manifest-v1.bin` in the blob
/// folder written last ([`newest_blob_folder`]) begins with `VICMAN01` and
/// the identity (the engine's `pipeline/manifest.rs`, `encode`). `None`
/// without the file or where it is another kind's.
fn manifest_identity(pipelines: &Path) -> Option<(u64, u64)> {
    use std::io::Read as _;
    let mut head = [0u8; 24];
    std::fs::File::open(newest_blob_folder(pipelines)?.join("warm-manifest-v1.bin")).ok()?.read_exact(&mut head).ok()?;
    if !head.starts_with(b"VICMAN01") {
        return None;
    }
    let half = |at: usize| u64::from_le_bytes(std::array::from_fn(|i| head[at + i]));
    Some((half(8), half(16)))
}

/// A pipeline mark's name ([`mark_name`]) in its parts: the preparation
/// mode, the digest of the settings (twenty hex digits) and the screen
/// effects left out ([`preparation::stamp`], [`preparation::effects`]).
fn mark_parts(name: &str) -> Option<(&str, &str, &str)> {
    let rest = name.strip_prefix(PRELOAD_MARK)?.strip_prefix('-')?;
    let (mode, rest) = rest.split_once('-')?;
    let (digest, effects) = rest.split_once('-')?;
    (digest.len() == 20 && digest.bytes().all(|b| b.is_ascii_hexdigit())).then_some((mode, digest, effects))
}

/// The mark of the profile CMAC's warm manifest was last written for
/// ([`MANIFEST_PROFILE`]), where its passes left none to make for `profile`
/// either (2026-12-22). Before, any other profile ran a pass "described
/// again here, not at the game's menu": on this PC four of ten starts on
/// 2026-12-21 and 22 ran one of 37 to 60 s after sharpening or frame
/// generation was changed, in which the engine loaded its manifest as it was
/// ("pipeline warm manifest: loaded"), made its device, passed over every
/// listed pipeline and made none.
///
/// Told by all of these, or there is no twin and the passes run as before:
/// - the two names are the same but for the settings' digest: the same
///   preparation mode and the same screen effects left out ([`mark_parts`]);
/// - that profile's mark is of passes for what the engine says now
///   (`inputs`, [`engine_inputs`]: another program, cache folder,
///   replacement or switch a pipeline follows from is another answer);
/// - the manifest on disk is the one those passes left
///   ([`manifest_identity`]: one written anew since, under other switches,
///   is another);
/// - the mark covers `now` as it would for its own profile
///   ([`Mark::covers`]: the same program by its bytes, driver library and
///   Direct3D 12 runtime, the list not grown past its blobs), and the blobs
///   are not lost ([`Mark::blobs_lost`], here whatever
///   `MUD_DRIVER_CACHE_CHECK` says).
///
/// A twin told wrongly would cost what the passes were kept for, the
/// describing at the game's held start screen, and no more: nothing is left
/// to be made in play by it.
fn twin_mark(pipelines: &Path, profile: &str, now: &Mark, inputs: (u64, u64)) -> Option<Mark> {
    let owner = std::fs::read_to_string(pipelines.join(MANIFEST_PROFILE)).ok()?;
    let owner = owner.trim();
    let (mode, _, effects) = mark_parts(profile)?;
    let (their_mode, _, their_effects) = mark_parts(owner)?;
    if (mode, effects) != (their_mode, their_effects) {
        return None;
    }
    let mark = Mark::parse(&std::fs::read_to_string(pipelines.join(owner)).ok()?)?;
    let same = mark.inputs == Some(inputs) && mark.manifest.is_some() && mark.manifest == manifest_identity(pipelines);
    (same && mark.covers(now) && !mark.blobs_lost(now)).then_some(mark)
}

/// The pipelines a pass goes through for a list of `listed` bytes, and of
/// them those without a blob of `blobs` on disk ([`LISTED_EACH`] bytes each;
/// a first start, with no list yet, has its discovery's, about 60,000).
fn pipelines_to_go(listed: u64, blobs: u64) -> (u64, u64) {
    if listed == 0 {
        return (60_000, 60_000);
    }
    let all = (listed / LISTED_EACH).max(1);
    (all, all.saturating_sub(blobs))
}

/// np-r3fix (2026-12-27): CMAC's pipeline folder for `c` under its own folder `own`
/// (`home\cmac`): the cache folder Play's env names ([`learning::cache_folder`], a typed
/// `CMAC_CACHE_DIR` followed) and its `pipelines`, as `bench_drain`'s `counted()`. Every count,
/// done mark, manifest stamp and driver tidy of the passes reads or writes here, so a drain with a
/// typed folder no longer stamps the default cache. Pure.
fn pipelines_dir(c: &Choices, own: &Path) -> PathBuf {
    cache_dir_of(c, own).join("pipelines")
}

/// CMAC's cache folder for `c` under its own folder `own` ([`pipelines_dir`]). Pure.
fn cache_dir_of(c: &Choices, own: &Path) -> PathBuf {
    cache_of(c, own).0
}

/// [`cache_dir_of`] and what named it (typed or CMAC's own), for the prepare output's line
/// (2026-12-27). Pure.
fn cache_of(c: &Choices, own: &Path) -> (PathBuf, learning::CacheFrom) {
    match own.parent() {
        Some(home) => learning::cache_folder(c, home),
        None => (own.join("cache"), learning::CacheFrom::Default),
    }
}

/// Set where [`preload`] leaves the rest to the game (no passes, or PLAY
/// NOW): the run then plays while compiling (2026-12-07). (Since 2026-12-13
/// only with "Always compile pipelines before playing" off; on, it only names
/// PLAY NOW in the run's line, [`compile_switch`].)
static MADE_IN_GAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn preload(
    cmac: &Cmac,
    c: &Choices,
    game: &Path,
    own: &Path,
    env: &BTreeMap<String, String>,
    out: &mut std::fs::File,
    window: HWND,
) -> Result<bool> {
    use std::sync::atomic::Ordering;
    let force = preparation::force();
    let named = c.settings(false).get("MUD_CMAC_PRELOAD").cloned().or_else(|| std::env::var("MUD_CMAC_PRELOAD").ok());
    if !force && named.is_some_and(|v| v.trim() == "0") {
        writeln!(out, "preload        left out (MUD_CMAC_PRELOAD=0): pipelines are made beside the game")?;
        MADE_IN_GAME.store(true, Ordering::Release);
        return Ok(true);
    }
    // The compile-before-play question answered Play now (2026-12-06, the
    // plan's S2.2, `super::compile`): no passes; cmac makes the rest at the
    // game's menu, as it did before the passes existed.
    if super::PLAY_NOW.swap(false, Ordering::AcqRel) {
        writeln!(out, "preload        left out (Play now was chosen): CMAC makes the rest beside the game")?;
        MADE_IN_GAME.store(true, Ordering::Release);
        return Ok(true);
    }
    // 2026-12-17. Revalidate the chosen profile after Ready Check. When a
    // shader job fails, keep every valid cache entry and allow the ordinary
    // pipeline path to recover. Fast intentionally leaves PSOs to loading.
    let offline = prepares_offline(c.maker);
    // 2026-12-19. One countdown for all of it, the work known before it
    // begins (`super::countdown`; ended by the caller, `play` or `warm`).
    let shader_stage = if offline { preparation::shader_stage(cmac, c, own, force) } else { None };
    super::countdown::begin(own, countdown_plan(cmac, c, own, shader_stage, force));
    if offline {
        match preparation::shaders(cmac, c, own, env, window, force) {
            Ok(true) => writeln!(out, "preload        shader pass ready for this graphics profile")?,
            Ok(false) if super::PLAY_NOW.swap(false, Ordering::AcqRel) => {
                MADE_IN_GAME.store(true, Ordering::Release);
                return Ok(true);
            }
            Ok(false) => return Ok(false),
            Err(error) => writeln!(out, "preload        shader pass incomplete ({error:#}), missing entries remain for the pipeline compiler")?,
        }
        if c.prepare_mode == 2 {
            super::countdown::with(|cd, _| cd.pipelines_skipped());
            writeln!(out, "preload        Fast selected, pipelines will be made at load")?;
            return Ok(true);
        }
    }
    let pipelines = pipelines_dir(c, own);
    // The folder the passes count, mark, stamp and tidy, and what named it (2026-12-27).
    writeln!(out, "preload        pipelines folder {} ({})", pipelines.display(), cache_of(c, own).1.word())?;
    std::fs::create_dir_all(&pipelines)?;
    let listed = || std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    let mark_path = pipelines.join(format!("{}-{}",preparation::stamp(c,true),preparation::effects(c,own)));
    let blobs = || blob_count(&pipelines);
    let now = Mark::now(cmac, c.maker, listed(), blobs());
    let done = std::fs::read_to_string(&mark_path).ok().and_then(|t| Mark::parse(&t));
    let profile = mark_name(&mark_path);
    let manifest_ours = manifest_is_for(&pipelines, &profile);
    if !force && manifest_ours && done.as_ref().is_some_and(|done| done.covers(&now)) {
        super::countdown::with(|cd, _| cd.pipelines_skipped());
        writeln!(out, "preload        made before for this CMAC and driver: none to make")?;
        drivertidy::tidy(&cmac.exe, &pipelines, out);
        return Ok(true);
    }
    // 2026-12-22. Asked of the engine before any pass, a second or two with
    // no device made ([`engine_inputs`]): kept in the mark the passes below
    // end with, and where the manifest is another profile's whose passes
    // were for the same answer ([`twin_mark`]), that mark is this profile's
    // too and there is nothing to describe again. (Before, such a start ran
    // a pass of 37 to 60 s that made none.)
    let inputs = if offline { engine_inputs(cmac, c, game, own, env) } else { None };
    if !force
        && !manifest_ours
        && let Some(asked) = inputs
        && let Some(twin) = twin_mark(&pipelines, &profile, &now, asked)
    {
        std::fs::write(&mark_path, twin.text())?;
        manifest_now_for(&pipelines, &profile);
        super::countdown::with(|cd, _| cd.pipelines_skipped());
        writeln!(
            out,
            "preload        CMAC's warm manifest is another graphics profile's of the same pipelines (the engine's answer {} {}): none to describe, none to make",
            asked.0, asked.1
        )?;
        drivertidy::tidy(&cmac.exe, &pipelines, out);
        return Ok(true);
    }
    if let Some((a, b)) = inputs {
        writeln!(out, "preload        the engine's answer before the passes: {a} {b} (kept in their mark)")?;
    }
    if !manifest_ours {
        writeln!(
            out,
            "preload        CMAC's warm manifest was last written for another graphics profile: described again here, not at the game's menu"
        )?;
    }
    // (S1.3b, 2026-12-06: say why passes run again where the blobs went.)
    if let Some(done) = done.filter(|done| driver_cache_check() && done.blobs_lost(&now)) {
        writeln!(
            out,
            "preload        CMAC's pipeline blobs went from {} to {} since the last passes (cleared?): made again",
            done.blobs.unwrap_or(0),
            now.blobs.unwrap_or(0)
        )?;
    }
    let ceiling = commit_ceiling();
    writeln!(
        out,
        "preload        CMAC's pipelines made in passes, each ended {} GB below the commit limit ({} GB)",
        PRELOAD_ROOM >> 30,
        ceiling >> 30
    )?;
    // The passes' output in a file of its own in the logs folder,
    // `run-<date>_<time>-prepare.txt`, and `preload.log` a second name of it
    // (2026-12-12; before, every Play wrote over `preload.log`).
    let logs = own.parent().map_or_else(|| own.join("logs"), |home| home.join("logs"));
    let log_path = super::start_log(&logs, "prepare", &own.join("preload.log"));
    let log = std::fs::File::create(&log_path)?;
    // What cmac says in its passes goes to this file: the Console page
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
    // (PLAY NOW is offered as what is left fits, below; CMAC for AMD's
    // "always" went with it on 2026-12-11.)
    super::PLAY_NOW_FITS.store(false, Ordering::Release);
    // The time left on the bar, from the recent rate across the passes
    // (2026-12-11, `super::compile::Eta`).
    let mut eta = super::compile::Eta::default();
    let mut stage_eta = super::compile::StageEta::new(own, false, 0);
    let passes_began = std::time::Instant::now();
    let mut discovery = false;
    let mut attempted = false;
    for pass in 1..=PRELOAD_PASSES {
        let before = blobs();
        let began = std::time::Instant::now();
        // Where this pass's output begins in the log (what cmac says of how
        // it ended is read from there).
        let from = log.metadata().map_or(0, |m| m.len());
        super::window::status(window, mudskipper_core::i18n::text("launcher.pop.status.preparing"));
        // 2026-12-17. Try the engine's actual recipe path first, including
        // a custom pipeline directory. Only an explicit no-list response
        // permits a single hidden title pass. Memory retries stay headless.
        let stage = if discovery { "discovery" } else if c.prepare_mode == 1 { "balanced" } else { "full" };
        let mut cmd = engine_command(cmac, c, game, own, env, !offline || discovery);
        if offline {
            cmd.env("CMAC_PRELOAD_STAGE", stage);
            writeln!(out, "preload        stage={stage} pass={pass} title_discovery={discovery}")?;
        }
        cmd.env("CMAC_PRELOAD", "1").stdout(log.try_clone()?).stderr(log.try_clone()?);
        if !["CMAC_PRELOAD_THREADS", "CMAC_PRELOAD_CPU", "CMAC_PIPELINE_WORKERS"].iter().any(|key| env.contains_key(*key)) {
            cmd.env("CMAC_PRELOAD_THREADS", if offline { "adaptive" } else { "max" });
        }
        // No bound on the pipeline blob writer's queue while the launcher prepares them:
        // the user's preload of 89,700 pipelines on 2026-12-11 had one blob dropped by
        // its 256 MB bound, and a dropped blob is made again in the game, a hitch.
        // Nothing else runs during a pass, so the memory is free; in the game the bound
        // stays. `CMAC_PIPELINE_BLOB_QUEUE_MB` typed in Extra wins.
        if !env.contains_key("CMAC_PIPELINE_BLOB_QUEUE_MB") {
            cmd.env("CMAC_PIPELINE_BLOB_QUEUE_MB", "0");
        }
        let mut child = cmd.spawn().with_context(|| format!("CMAC could not be started ({})", cmac.exe.display()))?;
        super::countdown::with(|cd, at| cd.pass_began(at));
        let (mut still, mut last_bytes) = (0u32, from);
        super::window::progress(window, Some(super::Progress {
            step: 2, steps: 3, done: 0, total: 0, title: mudskipper_core::i18n::text("launcher.pop.job.title_card").to_owned(),
            detail: mudskipper_core::i18n::text(if discovery { "launcher.pop.job.finding" } else { "launcher.pop.job.saved" }).to_owned(),
        }));
        let mut stopped_at = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            // 2026-12-17. A hidden startup that cannot advance (focus,
            // missing runtime, modal dialog) must not trap Play indefinitely.
            // (2026-12-23: nor a pass that makes the listed pipelines, which was waited for
            // without end; it may be silent longer, over one large pipeline. Counted by the
            // looks, one a second, so that a PC put to sleep meanwhile ends none.)
            let bytes = log.metadata().map_or(last_bytes, |m| m.len());
            still = if bytes == last_bytes { still + 1 } else { 0 };
            last_bytes = bytes;
            if still >= if discovery { 180 } else { 600 } {
                let _ = child.kill();
                let _ = child.wait();
                let what = if discovery { "from hidden discovery" } else { "in this pass for ten minutes" };
                writeln!(out, "preload        no progress {what}, continuing at the loading screen")?;
                return Ok(true);
            }
            // The count cmac prints (`PROGRESS preload <made> <of>`) in the
            // launcher's bar: how many of the PC's listed pipelines are
            // ready (2026-12-06).
            // 2026-12-17. A long discovery log is read in full only once at
            // completion. Progress needs the most recent complete record.
            let tail = log.metadata().map_or(from, |m| m.len().saturating_sub(32768).max(from));
            let recent = said_since(&log_path, tail);
            if let Some(mut p) =
                preload_progress(&recent, pass, began.elapsed().as_secs(), &mut eta, passes_began.elapsed().as_secs_f64())
            {
                preparation::pipeline_banner(&recent, passes_began.elapsed().as_secs_f64(), &mut stage_eta, &mut p);
                // PLAY NOW is offered while what is left fits in the game's
                // own process (2026-12-06, `fits`).
                let left = p.total.saturating_sub(p.done) as u64;
                super::PLAY_NOW_FITS.store(fits(left, used_before).is_ok(), Ordering::Release);
                super::window::progress(window, Some(p));
            }
            if super::CANCELLED.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                writeln!(out, "preload        pass {pass}: cancelled")?;
                return Ok(false);
            }
            // PLAY NOW (2026-12-06, the plan's S2.2): the pass is ended and
            // the game starts; cmac makes the rest at its menu.
            if super::PLAY_NOW.swap(false, Ordering::AcqRel) {
                let _ = child.kill();
                let _ = child.wait();
                MADE_IN_GAME.store(true, Ordering::Release);
                writeln!(
                    out,
                    "preload        pass {pass}: ended by PLAY NOW after {:.0} s, {} pipelines made; CMAC makes the rest at the game's menu",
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
        // How cmac ended, from what it said (2026-12-06): it leaves with 0
        // both when the pass is done and when its window was closed, and
        // the launcher took a closed window for a finished pass, marked the
        // pipelines made and started the game again (on this PC at 04:13 a
        // pass closed after 35 s, 0 made, was logged "every listed pipeline
        // made"); a pass that ended short started the next, the game's
        // window opening again each time.
        let said = said_since(&log_path, from);
        if offline && said.lines().any(|line| line.trim() == "PROGRESS discover") {
            if attempted {
                writeln!(out, "preload        discovery did not produce usable recipes, leaving preparation to the loading screen")?;
                return Ok(true);
            }
            discovery = true;
            attempted = true;
            continue;
        }
        discovery = false;
        let finished = said.contains("pipelines: preload done");
        // (Any close of its window: "(window closed)" by its button, and
        // "(window closed (WM_CLOSE))" where Windows' Task Manager or another
        // program closed it, 2026-12-22: that one was taken for a pass that
        // ended short, and the next pass opened the window again.)
        let closed = !finished && said.contains("(window closed");
        let done = finished && status.is_some_and(|s| s.success());
        let how = match (done, closed, stopped_at, status) {
            (true, ..) => "every listed pipeline made".to_owned(),
            (_, true, ..) => "the game's window was closed".to_owned(),
            (_, _, Some(used), _) => format!("ended at {} GB of commit", used >> 30),
            (_, _, _, Some(status)) => format!("CMAC left by itself ({status})"),
            _ => String::new(),
        };
        writeln!(out, "preload        pass {pass}: {made} pipelines made in {:.0} s; {how}", began.elapsed().as_secs_f64())?;
        if done {
            let elapsed = passes_began.elapsed().as_secs_f64();
            if let Some(mut p) = preload_progress(&said,pass,began.elapsed().as_secs(),&mut eta,elapsed) {
                preparation::pipeline_banner(&said,elapsed,&mut stage_eta,&mut p);
                stage_eta.finish();
            }
            super::countdown::with(|cd, _| cd.pipelines_done(true));
            writeln!(out,"pipeline time  predicted at 10% {:?} s, actual {elapsed:.2} s", stage_eta.predicted)?;
            // (2026-12-22: with the engine's answer before these passes and the manifest they
            // left, for a profile that differs in no setting a pipeline follows from, [`twin_mark`].)
            let manifest = inputs.and_then(|_| manifest_identity(&pipelines));
            std::fs::write(&mark_path, Mark { inputs, manifest, ..Mark::now(cmac, c.maker, listed(), blobs()) }.text())?;
            manifest_now_for(&pipelines, &profile);
            drivertidy::tidy(&cmac.exe, &pipelines, out);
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
    /// Cmac's `cache\pipelines`, whose blobs are counted ([`blob_count`]).
    pipelines: PathBuf,
    from: u64,
    began: std::time::Instant,
}

impl Drop for PassRate {
    fn drop(&mut self) {
        if let Some(home) = &self.home {
            let made = blob_count(&self.pipelines).saturating_sub(self.from);
            super::compile::note(home, super::compile::Engine::Cmac, made, self.began.elapsed().as_secs_f64());
        }
    }
}

/// How many of cmac's listed pipelines are still to be made on this PC, for
/// the compile-before-play question (2026-12-06, the plan's S2.2): about one
/// a listed entry ([`LISTED_EACH`]) less the blobs on disk. None where
/// finished passes cover the list ([`Mark::covers`], as [`preload`] decides)
/// or there is no list yet: on a first start the title has to run to create
/// its set, which the first pass does as before.
pub(super) fn to_compile(cmac: &Cmac, c: &Choices, home: &Path) -> u64 {
    // (In the cache folder Play names, [`pipelines_dir`] since np-r3fix 2026-12-27; CMAC for AMD's count, 2026-12-11,
    // went with it the same day. `c` is kept for the callers.)
    if prepares_offline(c.maker) && c.prepare_mode == 2 {
        return 0;
    }
    let pipelines = pipelines_dir(c, &cmac.own(home));
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    if listed == 0 {
        return 0;
    }
    let blobs = blob_count(&pipelines);
    let now = Mark::now(cmac, c.maker, listed, blobs);
    let name = format!("{}-{}", preparation::stamp(c,true), preparation::effects(c,&cmac.own(home)));
    let done = std::fs::read_to_string(pipelines.join(name)).ok().and_then(|t| Mark::parse(&t));
    if done.is_some_and(|done| done.covers(&now)) {
        return 0;
    }
    (listed / LISTED_EACH).saturating_sub(blobs)
}

/// Cmac's own cache for the launcher's cache line on NVIDIA (2026-12-08).
/// The line read Mudskipper's cache,
/// which cmac never uses (cleared that day as unused), so it said cold while
/// cmac's own was full. Now: cmac's translated shaders, the title's listed
/// pipelines (about one a [`LISTED_EACH`]) and how many are still to make
/// ([`to_compile`]).
pub(super) fn cache_health(cmac: &Cmac, c: &Choices, home: &Path) -> super::CacheHealth {
    // The cache folder Play names ([`cache_dir_of`], np-r3fix 2026-12-27).
    let cache = cache_dir_of(c, &cmac.own(home));
    let pipelines = cache.join("pipelines");
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len()) / LISTED_EACH;
    let shaders = files_under(&cache.join("shaders"));
    let blobs = blob_count(&pipelines);
    let missing = to_compile(cmac, c, home);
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

/// Whether what Play prepares for `c` is made already, but for the few a play
/// adds or a changed setting asks for (`doctor::blocking`): the game has run
/// here, this CMAC and driver have finished a shader pass for some profile,
/// and the pipelines are marked as made or their blobs cover the list.
pub(super) fn prepared(cmac: &Cmac, c: &Choices, home: &Path) -> bool {
    let own = cmac.own(home);
    let pipelines = pipelines_dir(c, &own);
    let listed = std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    let new_shaders = preparation::enabled(c) && preparation::shader_stage(cmac, c, &own, false) == Some(true);
    listed > 0 && !new_shaders && (covered_by_blobs(listed, blob_count(&pipelines)) || to_compile(cmac, c, home) == 0)
}

/// Cmac's pipelines made ahead without the game: the launcher's Warm Used
/// and Warm All on NVIDIA (2026-12-08: the buttons did nothing there,
/// cmac's run passed them over). The same preload passes Play runs
/// first ([`preload`]), with the same switches and settings as a start.
pub(super) fn warm(cmac: &Cmac, c: &Choices, game: &Path, home: &Path, log_path: &Path, window: HWND) -> Result<u32> {
    if !preparation::wait_for_ready(c) {
        return Ok(super::CANCELLED_CODE);
    }
    // (CMAC for AMD's passes went with it on 2026-12-11.)
    let own = home.join("cmac");
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let fsr = super::fidelityfx(home)?;
    provide_xess(c, home);
    let (mut env, _, menu) = cmac_env(c, cmac, home, &fsr);
    let handed = hand_to_menu(&own, &menu, &mut env);
    let mut out = std::fs::File::create(log_path)?;
    // The Console page follows the warm's output as the file grows, until
    // the passes are over (2026-12-10; as in `play`).
    let _console = super::console::follow(log_path);
    writeln!(out, "{}", super::window::found().line)?;
    writeln!(out, "warm           CMAC's pipelines made ahead, without the game: {}", cmac.exe.display())?;
    for line in &handed {
        writeln!(out, "cmac settings  {line}")?;
    }
    let prepared = preload(cmac, c, game, &own, &env, &mut out, window);
    super::window::progress(window, None);
    super::countdown::end();
    // (A PLAY NOW here only ends the passes: no game follows a warm.)
    MADE_IN_GAME.store(false, std::sync::atomic::Ordering::Release);
    Ok(if prepared? { 0 } else { super::CANCELLED_CODE })
}

/// The commit a pipeline compiled fresh keeps in a cmac process until it
/// ends: NVIDIA's compiler, 70 to 130 MB each on an RTX 5070 Ti ([`preload`]);
/// the high end.
const FRESH_COMMIT: u64 = 130 << 20;

/// Whether `missing` pipelines can be compiled in the game's own process
/// (the question's Play now, or PLAY NOW during the passes) within this
/// PC's commit with [`PRELOAD_ROOM`] kept free; else why not, for the
/// question. Three starts of cmac that compiled at the game's menu reached
/// this PC's 160 GB limit with ~9,000 still to make and failed (2026-12-05),
/// which is what the passes are for. (2026-12-06, the plan's S2.2.)
pub(super) fn fits_in_play(missing: u64) -> Result<(), String> {
    fits(missing, commit().map(|(used, _)| used))
}

/// Why the compile-before-play question's Play now is not offered with
/// `missing` pipelines to make ([`fits_in_play`]), else `None`. (CMAC for
/// AMD's "always offered" went with it on 2026-12-11; `cmac` is kept for the
/// callers.)
pub(super) fn no_play_now(cmac: &Cmac, missing: u64) -> Option<String> {
    let _ = cmac;
    fits_in_play(missing).err()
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

/// What finished preload passes were for: cmac's program and NVIDIA's
/// driver (size and time of the driver's own library, [`driver_library`]:
/// `nvapi64.dll`, AMD's since the Mudskipper(1) merge; a driver install
/// replaces it and a new driver refuses the old blobs), the list's size and
/// the blobs on disk then.
///
/// Changed 2026-12-06 (preparing the pipelines took too long): cmac was told by its size and
/// time, and each launcher unpacks its cmac anew, so every new launcher
/// ran the passes again although cmac had not changed: now by
/// its size and a hash of its bytes (`hashed`; a mark written before is
/// taken by size). And the list grows with every play (the title's new
/// pipelines, about a hundred a session), which asked for passes on the
/// next start each time: those pipelines were made in play and their blobs
/// written, so the passes are now asked for only when the blobs on disk do
/// not cover the list ([`covered_by_blobs`]).
#[derive(Debug, PartialEq)]
struct Mark {
    cmac: (u64, u64),
    /// `cmac.1` is a hash of cmac's bytes (else its time, in older marks).
    hashed: bool,
    driver: (u64, u64),
    listed: u64,
    /// Cmac's pipeline blobs on disk (none in older marks).
    blobs: Option<u64>,
    /// Windows' Direct3D 12 runtime in `System32` (`d3d12.dll` and
    /// `D3D12Core.dll`: their sizes added, the later time; none in older
    /// marks). 2026-12-19: cmac's warm manifest is made for one runtime
    /// (`cmac-gpu` `pipeline/manifest.rs`, its `modules`), so a Windows update
    /// of it had the game describe every listed pipeline again at its menu
    /// while this mark still covered them.
    runtime: Option<(u64, u64)>,
    /// What cmac's warm manifest follows from before a device is made, as
    /// the engine said it before these passes ([`engine_inputs`]), and the
    /// identity the manifest on disk had when they ended
    /// ([`manifest_identity`]). None in older marks, in a shader stage's and
    /// from an engine that does not answer. 2026-12-22: by them a profile
    /// that differs only in settings no pipeline follows from is told
    /// ([`twin_mark`]).
    inputs: Option<(u64, u64)>,
    manifest: Option<(u64, u64)>,
}

/// Whether `blobs` on disk cover a list of `listed` bytes: about one blob a
/// listed pipeline, 2% (500 at least) short at most.
fn covered_by_blobs(listed: u64, blobs: u64) -> bool {
    let entries = listed / LISTED_EACH;
    blobs + (entries / 50).max(500) >= entries
}

impl Mark {
    fn now(cmac: &Cmac, maker: Maker, listed: u64, blobs: u64) -> Mark {
        let stamp = |path: &Path| {
            std::fs::metadata(path).map_or((0, 0), |m| {
                let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                (m.len(), at)
            })
        };
        let hashed = std::fs::read(&cmac.exe).map_or((0, 0), |bytes| {
            let hash = blake3::hash(&bytes);
            (bytes.len() as u64, u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap_or_default()))
        });
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let system32 = system.join("System32");
        let runtime = ["d3d12.dll", "D3D12Core.dll"]
            .iter()
            .map(|name| stamp(&system32.join(name)))
            .fold((0, 0), |(size, at), (s, t)| (size + s, at.max(t)));
        Mark {
            cmac: hashed,
            hashed: true,
            driver: stamp(&system32.join(driver_library(maker))),
            listed,
            blobs: Some(blobs),
            runtime: Some(runtime),
            // (Known only where passes ended, `preload`: a mark of now has none, and its
            // text is what it was, which the shader stage's mark is compared by.)
            inputs: None,
            manifest: None,
        }
    }

    fn text(&self) -> String {
        let mut text = format!(
            "cmac {} {}\ndriver {} {}\nlisted {}\n",
            self.cmac.0, self.cmac.1, self.driver.0, self.driver.1, self.listed
        );
        if self.hashed {
            text.push_str("hashed 1\n");
        }
        if let Some(blobs) = self.blobs {
            text.push_str(&format!("blobs {blobs}\n"));
        }
        if let Some((size, at)) = self.runtime {
            text.push_str(&format!("runtime {size} {at}\n"));
        }
        if let Some((a, b)) = self.inputs {
            text.push_str(&format!("inputs {a} {b}\n"));
        }
        if let Some((a, b)) = self.manifest {
            text.push_str(&format!("manifest {a} {b}\n"));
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
            cmac: pair("cmac")?,
            hashed: fields.contains_key("hashed"),
            driver: pair("driver")?,
            listed: *fields.get("listed")?.first()?,
            blobs: fields.get("blobs").and_then(|v| v.first().copied()),
            runtime: pair("runtime"),
            inputs: pair("inputs"),
            manifest: pair("manifest"),
        })
    }

    /// Whether passes finished as this mark says leave none to make `now`:
    /// the same cmac (by its bytes; by its size against an older mark) and
    /// driver, and a list grown by less than [`PRELOAD_GROWN`] or covered by
    /// the blobs on disk.
    fn covers(&self, now: &Mark) -> bool {
        let same_cmac = if self.hashed && now.hashed { self.cmac == now.cmac } else { self.cmac.0 == now.cmac.0 };
        // (An older mark, without the runtime, is taken at its word.)
        let same_runtime = self.runtime.is_none() || now.runtime.is_none() || self.runtime == now.runtime;
        same_cmac
            && self.driver == now.driver
            && same_runtime
            && (now.listed <= self.listed + PRELOAD_GROWN || now.blobs.is_some_and(|b| covered_by_blobs(now.listed, b)))
            && !(driver_cache_check() && self.blobs_lost(now))
    }

    /// The master plan's S1.3b on cmac (2026-12-06 evening), the twin of
    /// Mudskipper's lost driver cache (`warm.rs`, `driver-cache.txt`):
    /// cmac's pipeline blobs are its store of what the driver compiled, and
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

/// The launcher's bar for a preload pass, from the last count cmac printed
/// in `said` (`PROGRESS preload <made> <of>`, cmac's run before the title;
/// 2026-12-06): made of all listed, the pass, the time and about how long
/// is left. `None` before the first count (a first start, the title
/// creating its set, prints none).
///
/// The time left is `eta`'s, fed the count at `now` (seconds since the passes
/// began) since 2026-12-11: it was the pipelines left at the average rate since the pass
/// began, which the fast first seconds made far too short, so it climbed for
/// the whole compile. Now from the recent rate, steady, and "estimating"
/// until it can tell (`super::compile::Eta`).
fn preload_progress(said: &str, pass: u32, secs: u64, eta: &mut super::compile::Eta, now: f64) -> Option<super::Progress> {
    let line = said.lines().rev().find(|l| l.starts_with("PROGRESS preload "))?;
    let mut numbers = line["PROGRESS preload ".len()..].split_whitespace().map(|n| n.trim().parse::<usize>());
    let (Some(Ok(made)), Some(Ok(of))) = (numbers.next(), numbers.next()) else { return None };
    // Since 2026-12-12 the engine also says the programs translated and those
    // its list needs (`super::compile::Eta::update_programs`); an engine that does not, two numbers.
    // No time left is shown (2026-12-19, it was not reliable); the estimate is still made for the log.
    let _ = match (numbers.next(), numbers.next()) {
        (Some(Ok(translated)), Some(Ok(programs))) => eta.update_programs(now, made as u64, of as u64, translated as u64, programs as u64),
        _ => eta.update(now, made as u64, of as u64),
    };
    let detail = mudskipper_core::i18n::format("launcher.pop.job.all", &[&super::fmt_num(made), &super::fmt_num(of), &pass, &super::fmt_elapsed(secs)]);
    Some(super::Progress {
        step: 1,
        steps: 1,
        title: mudskipper_core::i18n::text("launcher.pop.job.title_all").to_owned(),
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

/// The launcher's lines for cmac started on a card not NVIDIA RTX (an older
/// NVIDIA card, Intel's) by the user's routing of 2026-12-06. (An AMD card has
/// a line of its own.)
fn off_nvidia_line() -> (String, &'static str) {
    (
        "CMAC on a card that is neither NVIDIA RTX nor AMD".to_owned(),
        "FSR in place of DLSS, Reflex off",
    )
}

/// The files under `dir`, in its folders too (cmac's blobs).
/// Cmac's compiled pipelines on disk: the files of the blob folder it writes
/// now, the `blobs*` folder under `pipelines` written last. Cmac scopes the
/// folder by card and driver (`blobs-windows-v1-<adapter>-<driver>-plain`,
/// `cmac-gpu` `pipeline/blobs.rs`); the launcher counted `blobs` alone, which
/// cmac no longer writes on Windows, until 2026-12-10: the count was always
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
pub(super) fn this_card_runs_dlss_g() -> bool {
    cfg!(test) || crate::launcher::pc::pc().card.as_ref().is_none_or(|(_, name, _)| runs_dlss_g(name))
}

/// Whether the MFG Unlocker does anything on this PC's card: an RTX 20, 30
/// or 40 (an RTX 50 has DLSS multi-frame generation itself); in the tests,
/// yes (2026-12-19).
pub(super) fn this_card_takes_mfg_unlocker() -> bool {
    cfg!(test) || crate::launcher::pc::pc().card.as_ref().is_none_or(|(_, name, _)| !is_rtx_50(name))
}

/// The DLSS 5 component this PC's card loads (2026-12-19, the add-ons audit): NVIDIA's
/// signed runtime on an RTX 50, the community openNR one on an RTX 20 to 40, as
/// `cmac-gpu`'s `dlss::nr::runtime` routes them.
pub(super) fn neural_component() -> &'static str {
    if this_card_takes_mfg_unlocker() { "dlss-nr-compat" } else { "dlss-nr" }
}

/// Whether either DLSS 5 runtime is installed in Ready Check (the engine
/// picks the one it can load).
pub(super) fn neural_installed() -> bool {
    super::addons::installed("dlss-nr").is_some() || super::addons::installed("dlss-nr-compat").is_some()
}

/// Whether an NVIDIA card of this name is an RTX 50 (Blackwell).
fn is_rtx_50(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if upper.contains("BLACKWELL") {
        return true;
    }
    let Some(at) = upper.find("RTX") else { return false };
    let digits: String = upper[at + 3..].trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.len() == 4 && digits.starts_with('5')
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
        // 2026-12-17. The shortcut file is not a translated shader.
        .filter(|e| !e.file_name().to_string_lossy().starts_with(PRELOAD_MARK))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-18. Unnamed, an RTX Play gets build 13d's promoted candidate;
    /// a named mode (environment first, then Extra) wins, and `off` is the
    /// ordinary launch.
    #[test]
    fn the_promoted_candidate_is_the_default_and_others_stay_selectable() {
        assert_eq!(trial_mode_of(None, None).as_deref(), Some("r16-promoted"));
        assert_eq!(trial_mode_of(Some(" "), None).as_deref(), Some("r16-promoted"));
        assert_eq!(trial_mode_of(None, Some("r16-play")).as_deref(), Some("r16-play"));
        assert_eq!(trial_mode_of(None, Some("r16-best")).as_deref(), Some("r16-best"));
        assert_eq!(trial_mode_of(Some("r16-control"), Some("r16-best")).as_deref(), Some("r16-control"));
        for off in ["off", "OFF", "0", "none", "ordinary"] {
            assert_eq!(trial_mode_of(None, Some(off)), None, "{off}");
        }
        assert!(nv_trial(Maker::NvidiaRtx, Some(DEFAULT_TRIAL)).is_some());
        assert!(nv_trial(Maker::Amd, Some(DEFAULT_TRIAL)).is_none());
        // What Play hands cmac (where no mode is named in this test's own environment).
        if std::env::var_os("MUD_NV_TRIAL").is_none() {
            let dir = tempfile::tempdir().unwrap();
            let shaders = dir.path().join("cmac-engine").join("0123456789abcdef").join("shader-replace");
            let cmac = Cmac { exe: shaders.with_file_name("cmac.exe"), shaders: shaders.clone() };
            // (Nothing typed in Extra: the CMAC profile's default types CMAC_DLSS_PRESET, 2026-12-20.)
            let c = Choices { maker: Maker::NvidiaRtx, extra: String::new(), ..Choices::default() };
            assert_eq!(trial_mode(&c).as_deref(), Some(DEFAULT_TRIAL));
            let (env, _, menu) = cmac_env(&c, &cmac, dir.path(), &dir.path().join("fsr"));
            let get = |k: &str| env.get(k).map(String::as_str);
            assert_eq!(get("CMAC_SHADER_REPLACE"), Some(shaders.to_str().unwrap()));
            // 2026-12-19, later. 13d whole again: the translator and promoted bindings.
            assert_eq!(get("CMAC_SHADER_TRANSLATOR"), Some("vodka077"));
            assert_eq!(get("CMAC_PROMOTE_REPLACED"), Some("1"));
            assert_eq!(get("CMAC_PROMOTE_BINDINGS"), Some("1"));
            assert_eq!(get("CMAC_SHADER_OPT"), Some("0xffffffff"));
            assert_eq!(get("CMAC_LIGHT_AMBIENT_CHROMA_SCRUB"), Some("1"));
            // 2026-12-18. The default mode leaves the player's switches to
            // Settings: none in the environment, each handed to the F1 menu,
            // whose rows stay live.
            for k in PLAYER_SWITCHES {
                assert_eq!(get(k), None, "{k}");
            }
            for k in ["CMAC_FRAME_RATE", "CMAC_REFLEX", "CMAC_UPSCALER", "CMAC_UPSCALER_SCALE", "CMAC_SHARPENING", "CMAC_FRAME_GENERATION"] {
                assert!(menu.iter().any(|m| m.switch == k), "{k}");
            }
            // A named mode pins them, as a benchmark should.
            let named = Choices { extra: "MUD_NV_TRIAL=r16-best".into(), ..c.clone() };
            let (env, _, menu) = cmac_env(&named, &cmac, dir.path(), &dir.path().join("fsr"));
            assert_eq!(env.get("CMAC_DLSS_PRESET").map(String::as_str), Some("K"));
            assert_eq!(env.get("CMAC_FRAME_RATE").map(String::as_str), Some("uncapped"));
            assert!(!menu.iter().any(|m| m.switch == "CMAC_FRAME_RATE" || m.switch == "CMAC_REFLEX"));
            // `off` in Extra: the ordinary launch, none of the trial's switches.
            let ordinary = Choices { extra: "MUD_NV_TRIAL=off".into(), ..c };
            let (env, _, _) = cmac_env(&ordinary, &cmac, dir.path(), &dir.path().join("fsr"));
            assert!(!env.contains_key("CMAC_SHADER_TRANSLATOR") && !env.contains_key("CMAC_DLSS_PRESET"));
        }
    }

    // 2026-12-15. The score cannot inherit an alternate scale or a trace.
    // 2026-12-16. Keep the main capture uncapped with the original
    // output quality. Isolate the control, fallback and optional reruns.
    #[test]
    fn rev9_scores_uncapped_and_keeps_a_separate_control() {
        for mode in ["r9-open", "r9-pair", "r9-strict", "r9-native", "r9-safe", "r9-60"] {
            let trial = nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
            assert!(nv_trial(Maker::Amd, Some(mode)).is_none());
            let get = |key| trial.iter().find(|(k, _)| *k == key).unwrap().1;
            for (i, (key, _)) in trial.iter().enumerate() {
                assert!(trial[..i].iter().all(|(other, _)| key != other));
            }
            assert_eq!(get("CMAC_FRAME_RATE"), if mode == "r9-60" { "60" } else { "uncapped" });
            assert_eq!(get("CMAC_FRAME_GENERATION"), "off");
            assert_eq!(get("CMAC_REFLEX"), "on");
            assert_eq!(get("CMAC_UPSCALER_SCALE"), "quality");
            assert_eq!(get("CMAC_SHARPENING"), "0.2");
            assert_eq!(get("CMAC_SHADER_OPT"), match mode {
                "r9-strict" => "rev9-strict",
                "r9-safe" => "rev8",
                _ => "rev9",
            });
            assert_eq!(get("CMAC_REV7").contains("tiles"), mode == "r9-pair");
            assert_eq!(get("CMAC_REV8").contains("tiles"), mode == "r9-pair");
            assert_eq!(get("CMAC_REV8").contains("phases"), mode != "r9-safe");
            assert_eq!(get("CMAC_REV9").contains("shadows"), mode != "r9-safe");
            assert_eq!(trial.contains(&("CMAC_REV9_DEPTH", "1")), mode != "r9-safe");
            assert_eq!(trial.contains(&("CMAC_REV9_MESH", "1")), mode != "r9-safe");
            assert_eq!(get("CMAC_LEGACY_MUL"), "off");
            let sl = !matches!(mode, "r9-native" | "r9-safe");
            assert_eq!(trial.contains(&("CMAC_FG_BACKEND", "streamline")), sl);
            assert_eq!(trial.contains(&("CMAC_SL_BUFFERS", "2")), sl);
            assert_eq!(get("CMAC_REV5").split(',').any(|s| s == "slmarkers"), sl);
            assert!(!get("CMAC_REV5").split(',').any(|k| matches!(k, "sample" | "driver" | "trace")));
        }
        assert!(nv_trial(Maker::NvidiaRtx, Some("r9-unknown")).is_none());
        assert!(!nv_trial(Maker::NvidiaRtx, Some("r8-open")).unwrap().iter()
            .any(|(k, _)| k.starts_with("CMAC_REV9")));
    }

    #[test]
    fn rev8_primary_matches_stock_and_separates_uncapped_and_smaller_inputs() {
        for mode in ["r8-official", "r8-open", "r8-balanced", "r8-performance",
                     "r8-safe", "r8-sl", "r8-work", "r8-gpu"] {
            let trial = nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
            assert!(nv_trial(Maker::Amd, Some(mode)).is_none());
            let cap = if matches!(mode, "r8-official" | "r8-safe" | "r8-sl") { "60" } else { "uncapped" };
            let scale = match mode {
                "r8-balanced" => "balanced",
                "r8-performance" => "performance",
                _ => "quality",
            };
            for pair in [
                ("CMAC_FRAME_RATE", cap), ("CMAC_UPSCALER_SCALE", scale), ("CMAC_SHARPENING", "0.2"),
                ("CMAC_FRAME_GENERATION", "off"), ("CMAC_REFLEX", "on"), ("CMAC_SHADER_OPT", "rev8"),
                ("CMAC_REV7", "gi,tiles,stream,cpu,early"),
            ] {
                assert!(trial.contains(&pair), "{mode} missing {pair:?}");
            }
            for (i, (k, _)) in trial.iter().enumerate() {
                assert!(trial[..i].iter().all(|(other, _)| k != other));
            }
            let flags = |key| trial.iter().find(|(k,_)| *k == key).unwrap().1;
            assert_eq!(flags("CMAC_REV8").contains("phases"), mode != "r8-safe");
            assert!(flags("CMAC_REV5").split(',').any(|s| s == "pad"));
            assert_eq!(flags("CMAC_REV5").split(',').any(|s| s == "sample"), mode == "r8-gpu");
            assert_eq!(flags("CMAC_REV5").split(',').any(|s| s == "trace"), mode == "r8-work");
            assert_eq!(trial.contains(&("CMAC_SL_BUFFERS","2")), mode == "r8-sl");
        }
        assert!(nv_trial(Maker::NvidiaRtx, Some("r8-other")).is_none());
        assert!(!nv_trial(Maker::NvidiaRtx, Some("r7-all")).unwrap().iter()
            .any(|(k,_)| *k == "CMAC_REV8" || *k == "CMAC_SHADER_OPT"));
    }

    // 2026-12-15: prove the scored route preserves picture, input and clocks.
    #[test]
    fn rev7_never_profiles_the_scored_drive_or_replaces_the_control() {
        let get = |mode| nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
        let mut full = get("r6-native");
        full.push(("CMAC_REV7", "gi,tiles,stream,cpu,early"));
        assert_eq!(get("r7-all"), full);
        assert!(nv_trial(Maker::NvidiaRtx, Some("r7-typo")).is_none());
        for mode in ["r7-all","r7-60","r7-sl","r7-boundaries","r7-render","r7-host","r7-steady","r7-work","r7-gpu"] {
            let trial = get(mode);
            assert!(trial.contains(&("CMAC_FRAME_RATE", if mode == "r7-60" { "60" } else { "uncapped" })));
            assert!(trial.contains(&("CMAC_REFLEX", "on")));
            assert!(trial.contains(&("CMAC_FRAME_GENERATION", "off")));
            // 2026-12-15: the mode inherits the shared preset, never overrides it.
            assert_eq!(trial.iter().find(|(k,_)| *k == "CMAC_DLSS_PRESET").map_or(TRIAL_PRESET, |x| x.1), "K");
            assert!(nv_trial(Maker::Amd, Some(mode)).is_none());
            assert!(!trial.iter().any(|(k,_)| *k == "CMAC_UPSCALER_SCALE"));
            let flags = trial.iter().find(|(k,_)| *k == "CMAC_REV5").unwrap().1;
            let has = |f| flags.split(',').any(|s| s == f);
            assert!(has("pad") && has("stream") && !has("priority"));
            assert_eq!(has("boundaries"), mode == "r7-boundaries");
            assert_eq!(has("trace") && has("driver"), mode == "r7-work");
            assert_eq!(has("sample"), mode == "r7-gpu");
            assert_eq!(trial.contains(&("CMAC_SL_BUFFERS","2")), mode == "r7-sl");
        }
    }

    // 2026-12-15: preserve control and timing settings across all scored
    // options and keep profiling and changed resolution off the main route.
    #[test]
    fn rev6_extends_24_and_isolates_picture_and_driver_experiments() {
        let trial = |mode| nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
        let value = |mode| trial(mode).into_iter().find(|(k, _)| *k == "CMAC_REV5").unwrap().1;
        assert_eq!(trial("r6-reference"), trial("r5-reference"));
        assert_eq!(value("r6-all"), format!("{},samplers,recording,states,warmup,streaming,gaps,sizes,boundaries,pad", value("r5-reference")));
        assert!(nv_trial(Maker::NvidiaRtx, Some("r6-bad")).is_none());
        for mode in ["r6-all", "r6-cpu", "r6-rt", "r6-stream", "r6-upload", "r6-native", "r6-sl", "r6-work", "r6-gpu", "r6-sl-work", "r6-perf-k", "r6-perf-m", "r6-60", "r6-pad", "r6-reference"] {
            let got = trial(mode);
            assert!(nv_trial(Maker::Amd, Some(mode)).is_none());
            assert!(got.contains(&("CMAC_FRAME_GENERATION", "off")));
            assert!(got.contains(&("CMAC_REFLEX", "on")));
            assert!(got.contains(&("CMAC_FRAME_RATE", if mode == "r6-60" { "60" } else { "uncapped" })));
            assert!(!value(mode).split(',').any(|s| s == "priority"));
            let trace = matches!(mode, "r6-work" | "r6-sl-work");
            assert_eq!(got.contains(&("CMAC_TRACE_WORK", "1")), trace);
            assert_eq!(value(mode).split(',').any(|s| s == "driver"), trace);
            assert!(!got.contains(&("CMAC_CARD_TIMES", "1")));
            assert_eq!(value(mode).split(',').any(|s| s == "sample"), mode == "r6-gpu");
            assert_eq!(got.contains(&("CMAC_SL_BUFFERS", "2")), matches!(mode, "r6-sl" | "r6-sl-work"));
            assert_eq!(got.contains(&("CMAC_UPSCALER_SCALE", "performance")), matches!(mode, "r6-perf-k" | "r6-perf-m"));
            assert_eq!(got.contains(&("CMAC_DLSS_PRESET", "M")), mode == "r6-perf-m");
        }
    }

    // 2026-12-15: every score uses one baseline, including the limited trials.
    #[test]
    fn rev5_profiles_preserve_the_control_and_never_trace_a_score() {
        let trial = |mode| nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
        assert_eq!(trial("r5-control"), trial("r4-control"));
        assert!(nv_trial(Maker::Amd, Some("r5-all")).is_none());
        assert!(nv_trial(Maker::NvidiaRtx, Some("r5-typo")).is_none());
        let candidate = trial("r5-all");
        let value = |mode| trial(mode).into_iter().find(|(k, _)| *k == "CMAC_REV5").unwrap().1;
        for key in ["trace", "predict", "sample", "markers", "order", "split"] {
            assert!(!value("r5-all").split(',').any(|k| k == key));
        }
        assert_eq!(value("r5-work"), format!("{},trace,predict", value("r5-all")));
        assert_eq!(value("r5-card"), format!("{},sample", value("r5-all")));
        assert_eq!(value("r5-reference"), value("r5-all").replace(",priority", ""));
        for (mode, rate) in [("r5-40", "40"), ("r5-60", "60")] {
            let mut capped = trial(mode);
            let cap = capped.iter_mut().find(|(key, _)| *key == "CMAC_FRAME_RATE").unwrap();
            assert_eq!(cap.1, rate);
            cap.1 = "uncapped";
            assert_eq!(capped, candidate);
        }
        for mode in ["r5-control", "r5-all", "r5-lean", "r5-order", "r5-split", "r5-guard", "r5-reference"] {
            let s = trial(mode);
            assert!(s.contains(&("CMAC_FRAME_GENERATION", "off")));
            assert!(s.contains(&("CMAC_FRAME_RATE", "uncapped")));
            assert!(!s.iter().any(|(k, _)| k.starts_with("CMAC_TRACE") || *k == "CMAC_CARD_TIMES"));
        }
    }

    // 2026-12-15: catch drift between the control, individual changes and the mix.
    #[test]
    fn rev4_isolates_each_experiment_and_keeps_profilers_out_of_scores() {
        let trial = |mode| nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap();
        let base = trial("r4-control");
        let all = trial("r4-all");
        assert!(nv_trial(Maker::Amd, Some("r4-all")).is_none());
        assert!(nv_trial(Maker::NvidiaRtx, Some("r4-typo")).is_none());
        assert!(base.contains(&("CMAC_PERF_OVERLAY", "0")));
        assert!(base.contains(&("CMAC_FRAME_GENERATION", "off")));
        assert!(base.contains(&("CMAC_FRAME_RATE", "uncapped")));
        for mode in ["r4-wake", "r4-adapt", "r4-rt", "r4-fit"] {
            let one = trial(mode);
            let changed: Vec<_> = one.iter().filter(|v| !base.contains(v)).collect();
            assert_eq!(changed.len(), 1);
            assert!(all.contains(changed[0]));
        }
        for mode in ["r4-control", "r4-all", "r4-wake", "r4-adapt", "r4-rt", "r4-fit", "r4-cpu", "r4-no-rt-change"] {
            let settings = trial(mode);
            assert_eq!(settings.len(), settings.iter().copied().collect::<BTreeMap<_, _>>().len());
            assert!(!settings.iter().any(|(k, _)| k.starts_with("CMAC_TRACE_") || matches!(*k, "CMAC_CARD_TIMES" | "CMAC_ONE_QUEUE")));
        }
        let mut capped = trial("r4-60");
        let rate = capped.iter_mut().find(|(k, _)| *k == "CMAC_FRAME_RATE").unwrap();
        assert_eq!(rate.1, "60");
        rate.1 = "uncapped";
        assert_eq!(capped, all);
        let mut dual = trial("r4-dual");
        dual.push(("CMAC_ONE_QUEUE", "1"));
        assert_eq!(dual, trial("r4-one"));
        for mode in ["r4-work", "r4-reference-work", "r4-cache"] {
            assert!(trial(mode).iter().any(|(k, _)| k.starts_with("CMAC_TRACE_")));
        }
    }

    // 2026-12-15: a misspelt or absent trial must leave every default alone.
    #[test]
    fn nv_trial_is_scoped_to_explicit_rtx_experiments() {
        assert!(nv_trial(Maker::Amd, Some("combined")).is_none());
        assert!(nv_trial(Maker::NvidiaRtx, None).is_none());
        assert!(nv_trial(Maker::NvidiaRtx, Some("demand;other")).is_none());
        assert!(nv_trial(Maker::NvidiaRtx, Some("control")).unwrap().is_empty());
        for mode in ["normal", "demand", "largest", "park", "frame", "drain", "storage", "bounded", "work", "card", "cache"] {
            assert_eq!(nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap().len(), 1);
        }
        let combined = nv_trial(Maker::NvidiaRtx, Some("combined")).unwrap();
        assert_eq!(combined.len(), 4);
        for mode in ["demand", "largest", "park", "drain"] {
            assert!(combined.contains(&nv_trial(Maker::NvidiaRtx, Some(mode)).unwrap()[0]));
        }
    }

    /// cmac's `nv-profile` text read for the shader heap, and the size asked
    /// for by card (2026-12-08: an RTX 5080's run removed at the driver's 512).
    #[test]
    fn the_shader_heap_is_read_from_cmacs_text_and_asked_by_card() {
        assert_eq!(heap_in("cmac.exe: in no profile, shader heap not set (the driver's 512 MiB)\n"), Some(None));
        assert_eq!(heap_in("cmac.exe: profile \"CMAC (shader heap)\", shader heap 2048 MiB (0x80000000)\r\n"), Some(Some(2048)));
        assert_eq!(heap_in("Cmac.exe: profile \"x\", shader heap 1024 MiB (0x40000000)"), Some(Some(1024)));
        assert_eq!(heap_in("Error: NVAPI not found\n"), None);
        assert_eq!(heap_for(16_303), 2048);
        assert_eq!(heap_for(12_282), 2048);
        assert_eq!(heap_for(7_956), 1024);
        assert_eq!(heap_for(0), 2048);
    }
    #[test]
    fn caps_map_to_cmacs_rates() {
        assert_eq!(frame_rate("33.333").0, "30");
        assert_eq!(frame_rate("25.000").0, "40");
        assert_eq!(frame_rate("16.667").0, "60");
        assert_eq!(frame_rate("0.000").0, "uncapped");
        // No cap by default where cmac plays (2026-12-06).
        assert_eq!(frame_rate("12").0, "uncapped");
        // 90, 120 and 144 too (2026-12-08): every cap the launcher offers
        // is one of cmac's, by its rate.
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

    // Round 5 R5-5 (2026-12-07): HDR's lines go from cmac's files, the rest
    // as it was; a file without one is not rewritten.
    #[test]
    fn hdrs_lines_are_dropped_from_cmacs_files() {
        let file = "[picture]\r\nhdr = on\r\nreflex = on ; note\r\nHDR_extra = 1\r\n";
        assert_eq!(without_key(file, "hdr").as_deref(), Some("[picture]\r\nreflex = on ; note\r\nHDR_extra = 1\r\n"));
        assert_eq!(without_key("reflex = on\r\n", "hdr"), None);
        assert_eq!(without_key("display_mode = borderless\nhdr_paper_white = 300\n", "hdr_paper_white").as_deref(), Some("display_mode = borderless\n"));
        assert_eq!(CMAC_HDR_KEYS.map(|(_, k)| k), ["hdr", "hdr_paper_white"]);
    }

    #[test]
    fn the_launcher_writes_a_setting_only_when_its_own_choice_changes() {
        let own = std::env::temp_dir().join(format!("mud-cmac-menu-{}", std::process::id()));
        let file = own.join("data").join("7952987A").join("settings.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[picture]\r\nupscaler_mode = default\r\n").unwrap();
        let pick = |v: &str| {
            vec![ForMenu {
                key: "upscaler_mode",
                value: v.to_owned(),
                switch: "CMAC_UPSCALER_SCALE",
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
        let none = std::env::temp_dir().join(format!("mud-cmac-menu-none-{}", std::process::id()));
        hand_to_menu(&none, &pick("quality"), &mut env);
        assert_eq!(env.get("CMAC_UPSCALER_SCALE").map(String::as_str), Some("0.667"));
    }

    /// F1's file held open by another program for a start is left as it is, and what was to be
    /// written comes at the next one; a damaged one is kept beside it (2026-12-30).
    #[test]
    fn a_settings_file_that_cannot_be_read_is_not_written_over() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let own = tempfile::tempdir().unwrap();
        let title = own.path().join("data").join("0000AAAA");
        std::fs::create_dir_all(&title).unwrap();
        let file = title.join("settings.ini");
        std::fs::write(&file, "[picture]\nmotion_blur = off\n").unwrap();
        let rows = |value: &str| {
            ["imposter_quality", "mirror_quality", "hair_simulation_quality"]
                .map(|key| ForMenu { key, value: value.to_owned(), switch: "", switch_value: String::new(), why: "a test", file: MenuFile::Settings })
        };
        let mut env = BTreeMap::from([(STORE_SWITCH.to_owned(), "0".to_owned())]);
        // (It may be written, and not read: what a scanner does. Read as empty, it was lost.)
        let held = std::fs::File::options().read(true).share_mode(2 | 4).open(&file).unwrap();
        let from = std::time::Instant::now();
        let said = hand_to_menu(own.path(), &rows("high"), &mut env);
        assert!(from.elapsed() < std::time::Duration::from_secs(5), "waited for once and not for each row");
        assert!(said.iter().any(|l| l.contains("is left as it is")), "{said:?}");
        drop(held);
        assert_eq!(std::fs::read(&file).unwrap(), b"[picture]\nmotion_blur = off\n");
        hand_to_menu(own.path(), &rows("high"), &mut env);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("motion_blur = off") && text.contains("mirror_quality = high"), "{text}");

        let bad = b"[picture]\nmotion_blur = off\nname = \xFF\n";
        std::fs::write(&file, bad).unwrap();
        hand_to_menu(own.path(), &rows("low"), &mut env);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("motion_blur = off") && text.contains("mirror_quality = low"), "{text}");
        assert_eq!(std::fs::read(title.join("settings.ini.bak")).unwrap(), bad);
    }

    /// A level of the game's own no longer chosen in the launcher goes back to the game's
    /// where F1's file still has what was written, and stays where F1 changed it; and of a
    /// row named twice the later value alone is written, once (2026-12-23).
    #[test]
    fn a_level_no_longer_chosen_goes_back_unless_f1_changed_it() {
        let own = tempfile::tempdir().unwrap();
        let title = own.path().join("data").join("0000AAAA");
        std::fs::create_dir_all(&title).unwrap();
        let file = title.join("settings.ini");
        std::fs::write(&file, "[picture]\n").unwrap();
        let rows = |all: &[(&'static str, &str)]| -> Vec<ForMenu> {
            all.iter()
                .map(|&(key, value)| ForMenu { key, value: value.to_owned(), switch: "", switch_value: String::new(), why: "a test", file: MenuFile::Settings })
                .collect()
        };
        let now = |key: &str| ini_value(&std::fs::read_to_string(&file).unwrap(), key);
        let mut env = BTreeMap::from([(STORE_SWITCH.to_owned(), "0".to_owned())]);
        let both = rows(&[("imposter_quality", "medium"), ("mirror_quality", "medium"), ("hair_simulation_quality", "medium"), ("imposter_quality", "ultra")]);
        hand_to_menu(own.path(), &both, &mut env);
        assert_eq!(now("imposter_quality").as_deref(), Some("ultra"), "the later one");
        // Changed in F1: neither Play after it, with the row or without, writes over it.
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, set_ini(&set_ini(&text, "hair_simulation_quality", "ultra"), "imposter_quality", "low")).unwrap();
        hand_to_menu(own.path(), &both, &mut env);
        assert_eq!(now("imposter_quality").as_deref(), Some("low"));
        hand_to_menu(own.path(), &rows(&[("imposter_quality", "ultra")]), &mut env);
        assert_eq!(now("mirror_quality").as_deref(), Some("default"));
        assert_eq!(now("hair_simulation_quality").as_deref(), Some("ultra"));
        // Chosen again: written again.
        hand_to_menu(own.path(), &both, &mut env);
        assert_eq!(now("mirror_quality").as_deref(), Some("medium"));
    }

    #[test]
    fn the_menu_file_keeps_one_line_a_key() {
        let out = set_line("display_mode = windowed\nlanguage = en\n", "display_mode", "borderless");
        assert_eq!(out, "display_mode = borderless\nlanguage = en\n");
        assert_eq!(set_line("", "ray_tracing", "0"), "ray_tracing = 0\n");
    }

    #[test]
    fn ray_tracing_the_window_and_the_preset_reach_cmac() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ray_tracing: false, borderless: true, graphics: 1, ..Choices::default() };
        c.extra.clear();
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
        let find = |k: &str| menu.iter().find(|m| m.key == k).unwrap_or_else(|| panic!("{k} not handed on"));
        let rt = find("ray_tracing");
        assert_eq!((rt.value.as_str(), rt.switch_value.as_str(), rt.file), ("0", "off", MenuFile::Menu));
        let window = find("display_mode");
        assert_eq!((window.value.as_str(), window.file), ("borderless", MenuFile::Menu));
        assert_eq!(find("graphics_preset").value, "medium");
        c.ray_tracing = true;
        let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
        assert_eq!(menu.iter().find(|m| m.key == "ray_tracing").unwrap().switch_value, "hardware");
    }

    /// 2026-12-27 (the cold-cache flights). Play's `CMAC_CACHE_DIR` is the folder every other
    /// reader takes (`learning::cache_folder`): an empty or quotes-only value keeps CMAC's own,
    /// a relative one goes under `home`, any other is handed on.
    #[test]
    fn play_hands_the_cache_folder_every_reader_takes() {
        let home = std::path::Path::new("C:\\home");
        let cmac = Cmac { exe: home.join("cmac.exe"), shaders: home.join("shaders") };
        let cache = |extra: &str| {
            let c = Choices { maker: Maker::Amd, extra: extra.to_owned(), ..Choices::default() };
            let (env, _, _) = cmac_env(&c, &cmac, home, &home.join("fsr"));
            (env.get("CMAC_CACHE_DIR").map(PathBuf::from), learning::cache_folder(&c, home).0)
        };
        let own = home.join("cmac").join("cache");
        for extra in ["", "CMAC_CACHE_DIR=", "CMAC_CACHE_DIR=\"\"", "CMAC_CACHE_DIR=  "] {
            assert_eq!(cache(extra), (Some(own.clone()), own.clone()), "{extra:?}: CMAC's own");
        }
        assert_eq!(cache("CMAC_CACHE_DIR=cold"), (Some(home.join("cold")), home.join("cold")));
        let typed = PathBuf::from("D:\\cache-a");
        assert_eq!(cache("CMAC_CACHE_DIR=D:\\cache-a"), (Some(typed.clone()), typed));
    }

    /// No card safety and no tier is handed to cmac (2026-12-08): no
    /// small-card protection, no RAM tier's pool, no lowered stream budget.
    #[test]
    fn no_card_safety_is_handed_to_cmac() {
        let mut c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        // The switches that asked for it went with it (2026-12-08): typed
        // in Extra they do nothing, so an old note cannot bring
        // the starved textures, animations, sound and menus back.
        c.extra = ["MUD_CMAC_SMALL_CARD", "MUD_CMAC_STREAM_BUDGET", "MUD_RAM_TIER"].map(|k| format!("{k}=1")).join(";");
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        // Every graphics level and output the launcher offers, at its default
        // and at each other: nothing that holds the textures or the card's
        // memory down goes to cmac unless typed in Extra.
        for graphics in 0..GRAPHICS.len() {
            for output in 0..OUTPUTS.len() {
                let c = Choices { graphics, output, ..c.clone() };
                let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
                for gone in [
                    "CMAC_SMALL_CARD",
                    "CMAC_TITLE_TEX_POOL_MB",
                    "CMAC_KEPT_MIPS_CEILING",
                    "CMAC_DSTORAGE_WORKERS",
                    "CMAC_TEXTURE_DETAIL",
                    "CMAC_MEMORY_GUARD",
                    "CMAC_CARD_WINDOWS_MB",
                ] {
                    assert!(!env.contains_key(gone), "{gone}");
                }
                let textures = |m: &&ForMenu| m.key == "texture_detail" || m.key == "texture_quality";
                if super::super::more_better::of(&c).is_some() {
                    assert!(menu.iter().filter(textures).all(|m| ["full", "default", "high", "ultra"].contains(&m.value.as_str())), "a lower texture setting");
                } else {
                    assert!(!menu.iter().any(|m| textures(&m)), "a texture setting handed to cmac");
                }
                let args: Vec<String> = command(&cmac, &c, &dir, &dir, &env).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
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
        // (2026-12-19: no time left is shown, only the time so far.)
        assert!(p.detail.contains("22,000 / 88,255") && p.detail.contains("pass 2") && p.detail.ends_with("so far"), "{}", p.detail);
        assert!(!p.detail.contains("left") && !p.detail.contains("estimating"), "{}", p.detail);
        // (2026-12-12: the pass's slow start, its first 3,530 here, then 30
        // seconds of counts: the time from 140 s; `compile::Eta`.)
        let mut made = 22_000;
        for s in 61..=140 {
            made += 100;
            let said = format!("PROGRESS preload {made} 88255\n");
            let p = preload_progress(&said, 2, s, &mut eta, s as f64).expect("a count");
            assert!(!p.detail.contains(" left"), "{}", p.detail);
        }
        assert!(preload_progress("title boots, no count yet\n", 1, 5, &mut eta, 101.0).is_none());
        assert!(preload_progress("PROGRESS preload x 3\n", 1, 5, &mut eta, 101.0).is_none());
        // (2026-12-12: the engine's programs too, four numbers; read as two by
        // the count, the last two for the time.)
        let mut eta = super::super::compile::Eta::default();
        let p = preload_progress("PROGRESS preload 3000 89746 9000 20000\n", 1, 5, &mut eta, 0.0).expect("a count");
        assert_eq!((p.done, p.total), (3_000, 89_746));
    }

    #[test]
    fn what_cmac_said_after_a_place_in_its_log_is_read() {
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
    fn a_preload_mark_covers_the_same_cmac_driver_and_list() {
        let done = Mark {
            cmac: (16_134_144, 0x1234_5678_9abc_def0),
            hashed: true,
            driver: (9_000_000, 1_760_000_000),
            listed: 38_380_959,
            blobs: Some(61_000),
            runtime: Some((4_200_000, 1_764_000_000)),
            inputs: None,
            manifest: None,
        };
        assert_eq!(Mark::parse(&done.text()), Some(Mark { ..done }));
        // 2026-12-22: the engine's answer and the manifest's identity are kept where passes
        // ended with them; a mark without them has the text it had (the shader stage's mark
        // is compared by its text), and they are no part of what a mark covers.
        assert_eq!(done.text(), "cmac 16134144 1311768467463790320\ndriver 9000000 1760000000\nlisted 38380959\nhashed 1\nblobs 61000\nruntime 4200000 1764000000\n");
        let asked = Mark { inputs: Some((7, u64::MAX)), manifest: Some((9, 10)), ..done };
        assert_eq!(Mark::parse(&asked.text()), Some(Mark { ..asked }));
        assert!(asked.text().ends_with("inputs 7 18446744073709551615\nmanifest 9 10\n"));
        assert!(asked.covers(&done) && done.covers(&asked));
        // 2026-12-19: a Windows update of Direct3D 12 needs passes again;
        // a mark from before the runtime was kept is taken at its word.
        assert!(!done.covers(&Mark { runtime: Some((4_300_000, 1_766_000_000)), ..done }), "another D3D12 runtime");
        assert!(Mark { runtime: None, ..done }.covers(&done), "an older mark without the runtime");
        assert!(done.covers(&Mark { listed: 38_380_959 + 1_000, ..done }), "a few new pipelines");
        // A hundred or more new ones: passes again, unless play wrote their
        // blobs (2026-12-06: the passes ran after every session).
        let grown = 38_380_959 + PRELOAD_GROWN + 1;
        assert!(!done.covers(&Mark { listed: grown, blobs: Some(100), ..done }), "a hundred or more without blobs");
        assert!(done.covers(&Mark { listed: grown, blobs: Some(61_200), ..done }), "a hundred or more with their blobs");
        assert!(!done.covers(&Mark { cmac: (16_134_144, 0x1111), ..done }), "another cmac");
        assert!(!done.covers(&Mark { driver: (9_100_000, 1_766_000_000), ..done }), "another driver");
        // A mark written before cmac was hashed: the same cmac by its size
        // (each launcher unpacks cmac anew, with a new time).
        let old = Mark::parse("cmac 16134144 1765000000\ndriver 9000000 1760000000\nlisted 38380959\n").unwrap();
        assert!(!old.hashed && old.blobs.is_none());
        assert!(old.covers(&Mark { listed: grown, ..done }), "an older mark, the same cmac, blobs that cover the list");
        assert!(!old.covers(&Mark { cmac: (16_200_000, 1), ..done }), "an older mark, another cmac");
        // S1.3b (2026-12-06): blobs cleared since the passes are lost; a few
        // gone, a mark without a count, or too few to tell, are not.
        assert!(done.blobs_lost(&Mark { blobs: Some(12), ..done }), "the blobs cleared");
        assert!(!done.blobs_lost(&Mark { blobs: Some(60_000), ..done }), "a few gone");
        assert!(!old.blobs_lost(&Mark { blobs: Some(0), ..done }), "an older mark has no count");
        assert!(!Mark { blobs: Some(400), ..done }.blobs_lost(&Mark { blobs: Some(0), ..done }), "too few to tell");
        // This PC's on 2026-12-06: 54,681,259 bytes listed, 88,255 blobs.
        assert!(covered_by_blobs(54_681_259, 88_255));
        assert!(!covered_by_blobs(54_681_259, 60_000));
        assert_eq!(Mark::parse("cmac 1 2\nlisted 3\n"), None, "no driver line");
        assert_eq!(Mark::parse("cmac x 2\ndriver 1 2\nlisted 3\n"), None);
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

    /// Cmac's blobs are counted in its scoped folder, which is all cmac
    /// writes on Windows (2026-12-10: the launcher counted `blobs` alone, 0).
    #[test]
    fn blobs_are_counted_in_cmacs_scoped_folder() {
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
        let cmac = Cmac { exe: home.path().join("cmac.exe"), shaders: home.path().join("shaders") };
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let pipelines = home.path().join("cmac").join("cache").join("pipelines");
        assert_eq!(to_compile(&cmac, &c, home.path()), 0, "no list: a first start");
        std::fs::create_dir_all(pipelines.join("blobs").join("ab")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 1000) as usize]).unwrap();
        for n in 0..10 {
            std::fs::write(pipelines.join("blobs").join("ab").join(n.to_string()), b"x").unwrap();
        }
        assert_eq!(to_compile(&cmac, &c, home.path()), 990);
        let mark = Mark::now(&cmac, c.maker, LISTED_EACH * 1000, 10);
        std::fs::write(pipelines.join(format!("{}-",preparation::stamp(&c, true))), mark.text()).unwrap();
        assert_eq!(to_compile(&cmac, &c, home.path()), 0, "covered by finished passes");
    }

    /// np-r3fix (2026-12-27): the passes' pipeline folder is the one Play's env names, a typed
    /// `CMAC_CACHE_DIR` followed (relative under `home`, absolute as typed), as the drain's
    /// `counted()`; nothing typed, CMAC's own.
    #[test]
    fn the_passes_count_and_mark_the_typed_cache_folder() {
        let home = Path::new("C:\\home");
        let own = home.join("cmac");
        let of = |extra: &str| Choices { maker: Maker::Amd, extra: extra.to_owned(), ..Choices::default() };
        assert_eq!(pipelines_dir(&of(""), &own), own.join("cache").join("pipelines"));
        assert_eq!(pipelines_dir(&of("CMAC_CACHE_DIR="), &own), own.join("cache").join("pipelines"));
        assert_eq!(pipelines_dir(&of("CMAC_CACHE_DIR=cold"), &own), home.join("cold").join("pipelines"));
        let typed = of("CMAC_AMD_BENCH_DRAIN=1;CMAC_CACHE_DIR=D:\\cache-a");
        assert_eq!(pipelines_dir(&typed, &own), Path::new("D:\\cache-a").join("pipelines"));
        assert_eq!(cache_dir_of(&typed, &own), PathBuf::from("D:\\cache-a"));
        assert_eq!(cache_of(&typed, &own).1, learning::CacheFrom::Typed);
        assert_eq!(cache_of(&of(""), &own).1, learning::CacheFrom::Default);
        let cmac = Cmac { exe: home.join("cmac.exe"), shaders: home.join("shaders") };
        for extra in ["", "CMAC_CACHE_DIR=cold", "CMAC_CACHE_DIR=D:\\x"] {
            let c = of(extra);
            assert_eq!(pipelines_dir(&c, &own), bench_drain::counted(&c, home), "{extra:?}: the drain's folder");
            let (env, _, _) = cmac_env(&c, &cmac, home, &home.join("fsr"));
            let play = env.get("CMAC_CACHE_DIR").map(|d| PathBuf::from(d).join("pipelines"));
            assert_eq!(Some(pipelines_dir(&c, &own)), play, "{extra:?}: Play's env");
        }
    }

    /// np-r3fix (2026-12-27): with a typed folder the count reads it, not CMAC's own; the
    /// default folder's list and blobs are not counted for it.
    #[test]
    fn the_count_to_compile_follows_a_typed_cache_folder() {
        let home = tempfile::tempdir().unwrap();
        let cmac = Cmac { exe: home.path().join("cmac.exe"), shaders: home.path().join("shaders") };
        let c = Choices { maker: Maker::NvidiaRtx, extra: "CMAC_CACHE_DIR=typed".to_owned(), ..Choices::default() };
        let default = home.path().join("cmac").join("cache").join("pipelines");
        std::fs::create_dir_all(&default).unwrap();
        std::fs::write(default.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 500) as usize]).unwrap();
        assert_eq!(to_compile(&cmac, &c, home.path()), 0, "the typed folder has no list yet");
        let typed = home.path().join("typed").join("pipelines");
        std::fs::create_dir_all(typed.join("blobs")).unwrap();
        std::fs::write(typed.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 100) as usize]).unwrap();
        std::fs::write(typed.join("blobs").join("1"), b"x").unwrap();
        assert_eq!(to_compile(&cmac, &c, home.path()), 99);
        let mark = Mark::now(&cmac, c.maker, LISTED_EACH * 100, 1);
        let name = format!("{}-{}", preparation::stamp(&c, true), preparation::effects(&c, &home.path().join("cmac")));
        std::fs::write(default.join(&name), mark.text()).unwrap();
        assert_eq!(to_compile(&cmac, &c, home.path()), 99, "a mark in the default folder does not cover the typed one");
        std::fs::write(typed.join(&name), mark.text()).unwrap();
        assert_eq!(to_compile(&cmac, &c, home.path()), 0, "its own mark covers it");
    }

    // (`cmac_plus_for_amd_counts_its_own_pipelines` went with CMAC for AMD
    // on 2026-12-11.)

    /// The launcher's cache line on NVIDIA reads cmac's own cache (2026-12-08,
    /// the user's (words left out) with cmac's full): cold with nothing, to
    /// make while pipelines are left, warm when finished passes cover the list.
    #[test]
    fn the_cache_line_reads_cmacs_own_cache() {
        use super::super::CacheHealth;
        let home = tempfile::tempdir().unwrap();
        let cmac = Cmac { exe: home.path().join("cmac.exe"), shaders: home.path().join("shaders") };
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        assert_eq!(cache_health(&cmac, &c, home.path()), CacheHealth::Cold, "a first start");
        let cache = home.path().join("cmac").join("cache");
        let pipelines = cache.join("pipelines");
        std::fs::create_dir_all(cache.join("shaders").join("fa")).unwrap();
        std::fs::write(cache.join("shaders").join("fa").join("1"), b"x").unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; (LISTED_EACH * 100) as usize]).unwrap();
        std::fs::write(pipelines.join("blobs").join("1"), b"x").unwrap();
        let CacheHealth::NeedsWork(left) = cache_health(&cmac, &c, home.path()) else { panic!("pipelines left to make") };
        assert_eq!((left.used_total, left.used_missing, left.shaders_count), (100, 99, 1));
        let mark = Mark::now(&cmac, c.maker, LISTED_EACH * 100, 1);
        std::fs::write(pipelines.join(format!("{}-",preparation::stamp(&c, true))), mark.text()).unwrap();
        let CacheHealth::Warm(all) = cache_health(&cmac, &c, home.path()) else { panic!("all made") };
        assert_eq!((all.used_total, all.used_missing), (100, 0));
    }

    /// What a nearly full drive stops Play for: a first start and a new CMAC or driver are still to
    /// be prepared; a changed setting, or the few pipelines a play adds, are not.
    #[test]
    fn a_game_is_prepared_once_its_shaders_and_pipelines_are_made() {
        let home = tempfile::tempdir().unwrap();
        let cmac = Cmac { exe: home.path().join("cmac.exe"), shaders: home.path().join("shaders") };
        std::fs::write(&cmac.exe, b"one").unwrap();
        let c = Choices { maker: Maker::NvidiaRtx, ..Choices::default() };
        let of = |c: &Choices| prepared(&cmac, c, home.path());
        assert!(!of(&c), "a first start");
        let own = home.path().join("cmac");
        let (shaders, pipelines) = (own.join("cache").join("shaders"), own.join("cache").join("pipelines"));
        std::fs::create_dir_all(&shaders).unwrap();
        std::fs::create_dir_all(pipelines.join("blobs")).unwrap();
        std::fs::write(shaders.join(format!("{}-", preparation::stamp(&c, false))), Mark::now(&cmac, c.maker, 0, 0).text()).unwrap();
        assert!(!of(&c), "its shaders alone: the game has not run here yet");
        let listed = LISTED_EACH * 1000;
        std::fs::write(pipelines.join("created-pipelines.bin"), vec![0u8; listed as usize]).unwrap();
        for n in 0..10 {
            std::fs::write(pipelines.join("blobs").join(n.to_string()), b"x").unwrap();
        }
        assert!(!of(&c), "990 pipelines to make");
        let mark = pipelines.join(format!("{}-", preparation::stamp(&c, true)));
        std::fs::write(&mark, Mark::now(&cmac, c.maker, listed, 10).text()).unwrap();
        assert!(of(&c), "made");
        let other = Choices { extra: "CMAC_CROWD_DENSITY=0.5".into(), ..c.clone() };
        assert!(!of(&other), "another profile's pipelines, 990 of them without a blob");
        for n in 10..600 {
            std::fs::write(pipelines.join("blobs").join(n.to_string()), b"x").unwrap();
        }
        assert!(of(&other), "a changed setting, the blobs there");
        std::fs::write(&cmac.exe, b"another").unwrap();
        assert!(!of(&c) && !of(&other), "a new CMAC translates anew");
        let off = Choices { extra: "MUD_CMAC_PRELOAD=0".into(), ..c.clone() };
        assert!(of(&off), "nothing is prepared ahead there");
    }

    /// The launcher's frame cap follows one the game's F1 menu changed since
    /// the launcher last wrote one, and then a cap changed in the launcher is
    /// written again (2026-12-11).
    #[test]
    fn the_launchers_frame_cap_follows_f1s() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        // (The ordinary launch: the default NVIDIA mode fixes the cap itself, 2026-12-18.)
        let mut c = Choices { maker: Maker::NvidiaRtx, cap: "16.667".into(), extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() };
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
        let (_, _, menu) = cmac_env(&c, &Cmac { exe: PathBuf::new(), shaders: PathBuf::new() }, home.path(), Path::new(""));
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
        // Mudskipper's own engine (an AMD card's alone since 2026-12-11) is
        // not cmac's: nothing read. (CMAC for AMD's own folder and its 240
        // went with it the same day.)
        let mut amd = Choices { maker: Maker::Amd, cap: "16.667".into(), ..Choices::default() };
        assert!(!follow_menu(&mut amd, home.path()));
        assert_eq!(amd.cap, "16.667");
        assert_eq!(cap_of_rate("40").as_deref(), Some("25.000"));
        assert_eq!(cap_of_rate("fast"), None);
    }

    /// 2026-12-31: a value the launcher itself has changed, one that is the same at every detail
    /// distance, goes where F1's file still has what was written, not over what F1 has had since.
    #[test]
    fn a_new_value_of_the_launchers_own_leaves_f1s() {
        const KEY: &str = "texture_upgrades_a_frame";
        assert!(same_at_every_distance(KEY) && !same_at_every_distance("grass_lod"));
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let files = ["A", "B"].map(|title| own.join("data").join(title).join("settings.ini"));
        // (The console's 5, as a launcher before wrote it.)
        let before = |held: [&str; 2]| {
            for (file, held) in files.iter().zip(held) {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, format!("[picture]\r\n{KEY} = {held}\r\ngrass_lod = 3\r\n")).unwrap();
            }
            std::fs::write(own.join(MENU_MARK), format!("{KEY} = 5\r\ngrass_lod = 2\r\n")).unwrap();
        };
        let start = |c: &Choices| {
            started(c, home.path());
            let held = |file: &PathBuf, key: &str| ini_value(&std::fs::read_to_string(file).unwrap(), key).unwrap();
            assert_eq!(files.each_ref().map(|file| held(file, "grass_lod")), ["1", "1"], "a distance chosen is written");
            files.each_ref().map(|file| held(file, KEY))
        };
        let c = plain_rtx();
        before(["10", "5"]);
        assert_eq!((start(&c), start(&c)), (["10", "20"].map(str::to_owned), ["10", "20"].map(str::to_owned)));
        assert_eq!(written_last(&own)[KEY], "20");
        // One typed in the launcher is the player's, and a picked preset writes all of its rows.
        before(["10", "5"]);
        assert_eq!(start(&Choices { extra: format!("{}; ini.{KEY}=40", c.extra), ..c.clone() }), ["40", "40"]);
        before(["10", "5"]);
        preset_picked(home.path(), true);
        assert_eq!(start(&c), ["20", "20"]);
    }

    /// An ordinary Play on an RTX card leaves out the packed local-light
    /// shadow traces (2026-12-19, square blocks in shadows on RTX 40 and 50
    /// cards); a named benchmark keeps the rig's, and Extra wins over both.
    #[test]
    fn an_ordinary_play_keeps_the_games_own_shadow_traces() {
        if std::env::var_os("MUD_NV_TRIAL").is_some() {
            return;
        }
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let rev9 = |extra: &str| {
            let c = Choices { maker: Maker::NvidiaRtx, extra: extra.into(), ..Choices::default() };
            cmac_env(&c, &none, Path::new(""), Path::new("")).0.get("CMAC_REV9").cloned()
        };
        let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, bytes)| (name.as_str(), *bytes));
        let own = if keeps_memory_trials(card) { "demand,shadows,lead" } else { PLAY_REV9 };
        assert_eq!(rev9("").as_deref(), Some(own));
        assert!(!PLAY_REV9.contains("shadows"));
        assert_eq!(rev9("MUD_NV_TRIAL=r16-promoted").as_deref(), Some("demand,shadows,lead"));
        assert_eq!(rev9("CMAC_REV9=demand,shadows,lead").as_deref(), Some("demand,shadows,lead"));
        assert_eq!(rev9("MUD_NV_TRIAL=off"), None);
    }

    /// DLSS 5 (2026-12-19): F1's two rows follow back to the launcher's one,
    /// the size only while it is on, and the launcher hands F1 "off" when
    /// the picture is not upscaled by DLSS, whatever was chosen.
    #[test]
    fn dlss_5_follows_f1_and_needs_dlss() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        // (DLSS upscaling, with a DLSS folder: F1's DLSS 5 is followed only
        // where the launcher would hand it on.)
        let dlss = home.path().join("dlss");
        std::fs::create_dir_all(&dlss).unwrap();
        std::fs::write(dlss.join("nvngx_dlss.dll"), b"x").unwrap();
        let extra = format!("MUD_NV_TRIAL=off;MUD_DLSS_DIR={}", dlss.display());
        let mut c = Choices { maker: Maker::NvidiaRtx, dlss: true, fsr: 1, extra, ..Choices::default() };
        std::fs::write(own.join(MENU_MARK), "neural_rendering = off\r\nneural_rendering_scale = 100%\r\n").unwrap();
        std::fs::write(&settings, "[picture]\r\nneural_rendering = on\r\nneural_rendering_scale = 50%\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(NEURAL[c.neural].0, "50%");
        std::fs::write(&settings, "[picture]\r\nneural_rendering = off\r\nneural_rendering_scale = 25%\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.neural, 0, "off, and the size not followed while off");
        // On with DLSS upscaling: F1 is told on and its size.
        c.neural = 2;
        let (_, _, menu) = cmac_env(&c, &Cmac { exe: PathBuf::new(), shaders: PathBuf::new() }, home.path(), Path::new(""));
        assert!(menu.iter().any(|m| m.key == "neural_rendering" && m.value == "on"));
        assert!(menu.iter().any(|m| m.key == "neural_rendering_scale" && m.value == "75%"));
        // Chosen, but the upscaler off: F1 is told off. The runtimes' folders
        // are still passed where installed ([`neural_folders`]): F1 can turn
        // DLSS 5 on mid-game (2026-12-19).
        c.neural = 1;
        c.fsr = 0;
        let (_, _, menu) = cmac_env(&c, &Cmac { exe: PathBuf::new(), shaders: PathBuf::new() }, home.path(), Path::new(""));
        assert!(menu.iter().any(|m| m.key == "neural_rendering" && m.value == "off"));
        assert!(!menu.iter().any(|m| m.key == "neural_rendering_scale"));
        assert!(passed(&c).iter().any(|p| p == "neural_rendering=off"), "{:?}", passed(&c));
    }

    /// The achievements' options (2026-12-22): handed to F1's own file where they are set in the
    /// launcher, and followed back from F1; where they are not set, F1's are left alone.
    #[test]
    fn the_achievements_options_go_to_f1_and_follow_it() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let handed = |c: &Choices| cmac_env(c, &none, home.path(), Path::new("")).2.into_iter().filter(|m| m.key.starts_with("achievement_")).map(|m| (m.key, m.value, m.file)).collect::<Vec<_>>();
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() };
        assert!(handed(&c).is_empty(), "nothing set");
        c.extra = "MUD_NV_TRIAL=off; start.achievement_popup=0; start.achievement_notes=1; start.achievement_sound=loud".into();
        assert_eq!(handed(&c), [("achievement_popup", "0".to_owned(), MenuFile::Menu), ("achievement_notes", "1".to_owned(), MenuFile::Menu)]);
        // The launcher wrote those; F1 turned the pop-ups on again, and the sound off.
        std::fs::write(own.join(MENU_MARK), "achievement_popup = 0\r\nachievement_notes = 1\r\n").unwrap();
        std::fs::write(title.join(MenuFile::Menu.name()), "achievement_popup = 1\nachievement_notes = 1\nachievement_sound = 0\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert!(c.extra.contains("start.achievement_popup=1") && c.extra.contains("start.achievement_notes=1") && c.extra.contains("MUD_NV_TRIAL=off"), "{}", c.extra);
        assert!(!follow_menu(&mut c, home.path()), "once");
        assert!(!adopt(&mut c, "achievement_popup", "perhaps"));
    }

    /// DLSS 5's eight controls: handed to F1's rows by its own words on an RTX card,
    /// whether DLSS 5 is on or not, and followed back from F1; none on another card.
    #[test]
    fn dlss_5s_controls_go_to_f1_and_follow_it() {
        use super::super::choices::NEURAL_ROWS;
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() };
        // The defaults, DLSS 5 off: each row's first value, F1's own default.
        let (_, _, menu) = cmac_env(&c, &none, home.path(), Path::new(""));
        for row in &NEURAL_ROWS {
            assert_eq!(menu.iter().find(|m| m.key == row.menu).map(|m| m.value.as_str()), Some(row.values[0]), "{}", row.menu);
        }
        // The launcher wrote those, F1 then changed every one: all followed.
        let mark: String = NEURAL_ROWS.iter().map(|row| format!("{} = {}\r\n", row.menu, row.values[0])).collect();
        std::fs::write(own.join(MENU_MARK), mark).unwrap();
        let f1: String = NEURAL_ROWS.iter().map(|row| format!("{} = {}\r\n", row.menu, row.values[row.values.len() - 1])).collect();
        std::fs::write(&settings, format!("[picture]\r\n{f1}")).unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.neural_more, [2, 2, 4, 4, 4, 5, 1, 2]);
        assert_eq!(c.neural, 0, "DLSS 5 itself is not turned on by them");
        assert!(!follow_menu(&mut c, home.path()), "once");
        // A value F1 does not have is not followed.
        std::fs::write(&settings, "[picture]\r\nneural_rendering_style = vivid\r\n").unwrap();
        assert!(!follow_menu(&mut c, home.path()));
        assert_eq!(c.neural_more[1], 2);
        // A choice changed in the launcher goes to F1's file by F1's word.
        c.neural_more[1] = 1;
        let (_, _, menu) = cmac_env(&c, &none, home.path(), Path::new(""));
        let mut env = BTreeMap::new();
        hand_to_menu(&own, &menu, &mut env);
        assert_eq!(ini_value(&std::fs::read_to_string(&settings).unwrap(), "neural_rendering_style").as_deref(), Some("standard"));
        // No DLSS 5 on another card: none handed.
        let other = Choices { maker: Maker::Other, ..c.clone() };
        let (_, _, menu) = cmac_env(&other, &none, home.path(), Path::new(""));
        assert!(!menu.iter().any(|m| NEURAL_ROWS.iter().any(|row| row.menu == m.key)));
    }

    /// DLSS 5's runtime folders go to CMAC on an RTX card wherever they are
    /// installed, chosen or not (F1 turns it on mid-game); none on other cards.
    #[test]
    fn neural_folders_are_passed_whenever_installed_on_rtx() {
        let root = tempfile::tempdir().unwrap();
        assert!(neural_folders(true, root.path()).is_empty(), "nothing installed");
        for folder in ["dlss", "dlss-nr-compat"] {
            std::fs::create_dir_all(root.path().join(folder)).unwrap();
            std::fs::write(root.path().join(folder).join("nvngx_dlssnr.dll"), b"x").unwrap();
        }
        let got: Vec<_> = neural_folders(true, root.path()).into_iter().map(|(s, d, _)| (s, d)).collect();
        assert_eq!(
            got,
            vec![("CMAC_NR_PATH", root.path().join("dlss")), ("CMAC_NR_COMPAT_PATH", root.path().join("dlss-nr-compat"))]
        );
        assert!(neural_folders(false, root.path()).is_empty(), "not an RTX card");
    }

    /// The optional components' rows (2026-12-19): handed to F1's start rows
    /// where their component is installed or they were on; on only with what
    /// each needs, its switch then set by `cmac run`, off with none.
    #[test]
    fn components_go_to_f1_only_with_what_they_need() {
        let dir = Some(PathBuf::from("x"));
        let all = Components { xess: dir.clone(), streamline: dir.clone(), mfg: dir.clone(), int8: dir };
        let value = |menu: &[ForMenu], key: &str| menu.iter().find(|m| m.key == key).map(|m| (m.value.clone(), m.switch, m.file));
        // Nothing installed, nothing chosen: nothing handed.
        let c = Choices { maker: Maker::NvidiaRtx, dlss: true, fsr: 1, ..Choices::default() };
        assert!(menu_component_choices(&c, &Components::default(), true, true).is_empty());
        // Installed, nothing chosen: each off, with no switch.
        let menu = menu_component_choices(&c, &all, true, true);
        assert_eq!(value(&menu, "xess_fg"), Some(("0".into(), "", MenuFile::Menu)));
        assert_eq!(value(&menu, "fg_backend"), Some(("ngx".into(), "", MenuFile::Menu)));
        assert_eq!(value(&menu, "mfg_unlocker"), Some(("0".into(), "", MenuFile::Menu)));
        assert_eq!(value(&menu, "dlss_int8"), Some(("off".into(), "", MenuFile::Menu)));
        // Chosen: XeSS 3x, Streamline and the unlocker with it. (INT8 stays
        // off: the tests' card runs DLSS-G, an RTX 40 or 50.)
        let c = Choices { xess_fg: 2, fg_backend: 1, mfg_unlocker: true, int8: 3, ..c };
        let menu = menu_component_choices(&c, &all, true, true);
        assert_eq!(value(&menu, "xess_fg"), Some(("3".into(), "CMAC_XESS_FG", MenuFile::Menu)));
        assert_eq!(value(&menu, "fg_backend"), Some(("streamline".into(), "CMAC_FG_BACKEND", MenuFile::Menu)));
        assert_eq!(value(&menu, "mfg_unlocker"), Some(("1".into(), "CMAC_MFG_UNLOCKER", MenuFile::Menu)));
        assert_eq!(value(&menu, "dlss_int8"), Some(("off".into(), "", MenuFile::Menu)));
        // The unlocker without Streamline, XeSS without an upscaler: off.
        let menu = menu_component_choices(&Choices { fg_backend: 0, ..c.clone() }, &all, false, false);
        assert_eq!(value(&menu, "mfg_unlocker"), Some(("0".into(), "", MenuFile::Menu)));
        assert_eq!(value(&menu, "xess_fg"), Some(("0".into(), "", MenuFile::Menu)));
        // Removed after being chosen: handed off, so the game hears of it.
        let menu = menu_component_choices(&c, &Components::default(), true, true);
        assert_eq!(value(&menu, "fg_backend"), Some(("ngx".into(), "", MenuFile::Menu)));
        assert_eq!(value(&menu, "mfg_unlocker"), Some(("0".into(), "", MenuFile::Menu)));
        // F1's values read back into the launcher's choices.
        let mut back = Choices::default();
        assert!(adopt(&mut back, "xess_fg", "4") && back.xess_fg == 3);
        assert!(adopt(&mut back, "fg_backend", "streamline") && back.fg_backend == 1);
        assert!(adopt(&mut back, "mfg_unlocker", "1") && back.mfg_unlocker);
        assert!(adopt(&mut back, "dlss_int8", "l-perf") && super::super::choices::INT8[back.int8].0 == "l-perf");
        assert!(!adopt(&mut back, "dlss_int8", "fast") && !adopt(&mut back, "mfg_unlocker", "maybe"));
        // The RTX 50 rule of the unlocker.
        assert!(is_rtx_50("NVIDIA GeForce RTX 5090") && is_rtx_50("NVIDIA RTX PRO 6000 Blackwell Workstation Edition"));
        assert!(!is_rtx_50("NVIDIA GeForce RTX 4070") && !is_rtx_50("NVIDIA GeForce RTX 3060 Ti") && !is_rtx_50("NVIDIA RTX A5000"));
    }

    /// 2026-12-19. No card keeps the engine's own memory trials in the default mode;
    /// every card runs the memory layout.
    #[test]
    fn only_16_gb_cards_keep_the_own_memory_trials() {
        const GIB: u64 = 1 << 30;
        for card in [
            ("NVIDIA GeForce RTX 5070 Ti", 16_303 << 20),
            ("NVIDIA GeForce RTX 5070 Ti", 15_995 << 20),
            ("NVIDIA GeForce RTX 5090", 32 * GIB),
            ("NVIDIA GeForce RTX 4080", 16 * GIB),
        ] {
            assert!(keeps_memory_trials(Some(card)), "{card:?}");
        }
        for card in [
            ("NVIDIA GeForce RTX 4060", 8 * GIB),
            ("NVIDIA GeForce RTX 4070", 12 * GIB),
            ("NVIDIA GeForce RTX 5060", 8 * GIB),
            ("NVIDIA GeForce RTX 5070", 12 * GIB),
        ] {
            assert!(!keeps_memory_trials(Some(card)), "{card:?}");
        }
        assert!(!keeps_memory_trials(None));
        assert_eq!(OWN_MEMORY_TRIALS, ["CMAC_BIND_SPARE_TRIM"]);
        // Each is one the default mode sets, so leaving it out changes what it says.
        let promoted = trial16::profile(DEFAULT_TRIAL).unwrap();
        assert!(OWN_MEMORY_TRIALS.iter().all(|k| promoted.iter().any(|p| p.0 == *k)));
    }

    /// The other choices the launcher shares with cmac's F1 menu follow it
    /// too (2026-12-11: F1 had turned frame generation
    /// off while the launcher still showed 2x); one the launcher cannot hold
    /// is left.
    #[test]
    fn the_launchers_shared_choices_follow_f1s() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let settings = title.join("settings.ini");
        // (The ordinary launch, as above, 2026-12-18.)
        let mut c = Choices {
            maker: Maker::NvidiaRtx,
            fsr: 1,
            framegen: true,
            framegen_times: 2,
            reflex: 1,
            extra: "MUD_NV_TRIAL=off".into(),
            ..Choices::default()
        };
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
        // 5x and 6x from F1 (2026-12-22): the launcher's, not turned back to 2x.
        for (word, times) in [("5x", 5), ("6x", 6)] {
            std::fs::write(&settings, format!("[picture]\r\nframe_generation = {word}\r\nupscaler_mode = balanced\r\nreflex = boost\r\n")).unwrap();
            assert!(follow_menu(&mut c, home.path()), "{word}");
            assert_eq!((c.framegen, c.framegen_times), (true, times), "{word}");
            assert_eq!(written_last(&own)["frame_generation"].as_str(), word);
        }
        std::fs::write(&settings, "[picture]\r\nframe_generation = 3x\r\nupscaler_mode = balanced\r\nreflex = boost\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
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

    /// Launcher choices on an RTX card with nothing in the Extra settings but the
    /// ordinary launch.
    fn plain_rtx() -> Choices {
        Choices { maker: Maker::NvidiaRtx, extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() }
    }

    fn graphics_at(key: &str) -> usize {
        GRAPHICS.iter().position(|g| g.0 == key).unwrap()
    }

    /// Beer RR: on, the default, no switch of its goes to CMAC and no line to its files;
    /// off, the switch where there is no title folder yet, else F1's line; another word
    /// typed by hand goes on as it is.
    #[test]
    fn beer_rr_reaches_cmac_only_when_it_is_off() {
        use super::super::more_better;
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let mut c = plain_rtx();
        let run = |c: &Choices| {
            let (mut env, _, menu) = cmac_env(c, &none, home.path(), Path::new(""));
            hand_to_menu(&own, &menu, &mut env);
            env
        };
        assert!(more_better::beer_row_on(&c));
        assert!(run(&c).keys().all(|k| !k.starts_with("CMAC_RR_RAW")));
        more_better::set_beer_row(&mut c, false);
        assert_eq!(run(&c).get("CMAC_RR_RAW").map(String::as_str), Some("0"), "no title folder yet");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::write(title.join("settings.ini"), "[picture]\r\n").unwrap();
        let line = title.join(MenuFile::Menu.name());
        std::fs::write(&line, "vsync = 1\n").unwrap();
        more_better::set_beer_row(&mut c, true);
        run(&c);
        assert!(!std::fs::read_to_string(&line).unwrap().contains("rr_raw"));
        more_better::set_beer_row(&mut c, false);
        assert!(run(&c).keys().all(|k| !k.starts_with("CMAC_RR_RAW")), "F1's file has it");
        assert!(std::fs::read_to_string(&line).unwrap().contains("rr_raw = 0\n"));
        // Turned on in F1: no line any more, and the launcher follows.
        let without = without_key(&std::fs::read_to_string(&line).unwrap(), "rr_raw").unwrap();
        std::fs::write(&line, without).unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert!(more_better::beer_row_on(&c));
        // And off in F1.
        std::fs::write(&line, "vsync = 1\nrr_raw = 0\n").unwrap();
        assert!(follow_menu(&mut c, home.path()) && !more_better::beer_row_on(&c));
        // The other words are for tests: typed, they go on.
        c.extra = "CMAC_RR_RAW=arm; CMAC_RR_RAW_TITLE=hooks".into();
        let env = run(&c);
        assert_eq!((env["CMAC_RR_RAW"].as_str(), env["CMAC_RR_RAW_TITLE"].as_str()), ("arm", "hooks"));
        assert!(!std::fs::read_to_string(&line).unwrap().contains("rr_raw"));
    }

    /// Each of another port's presets goes to F1's files whole, each row once: its
    /// levels, every other at the game's own, but for what CMAC's launcher itself hands
    /// over where the preset says nothing of it (the fix for blocky sun shadows). CMAC's
    /// own four hand over what they did.
    #[test]
    fn a_more_better_preset_is_handed_over_whole() {
        use super::super::more_better;
        let home = tempfile::tempdir().unwrap();
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        for preset in mudskipper_menu::lmb_presets::ALL {
            let mut c = plain_rtx();
            more_better::choose(&mut c, graphics_at(preset.key));
            let (env, _, menu) = cmac_env(&c, &none, home.path(), Path::new(""));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.as_str());
            for m in &menu {
                assert_eq!(menu.iter().filter(|o| o.key == m.key).count(), 1, "{}: {} twice", preset.key, m.key);
            }
            assert_eq!(value("graphics_preset"), Some(preset.key));
            for (key, level) in preset.all_levels() {
                assert_eq!(value(key), Some(level), "{}: {key}", preset.key);
            }
            for f in experimental::ALL {
                assert!(value(f.key).is_some(), "{}: {} says nothing", preset.key, f.key);
            }
            // The clamp (2026-12-22, `lmb_presets::KEPT_LOW`): no preset names the two rows of
            // cmac's fix for blocky sun shadows, so on an NVIDIA RTX card the fix stays under all
            // five, the source's PS5 Pro (2 and high) and High-End PC (3 and ultra) too.
            for (key, fix) in SUN_SHADOW_FIX {
                assert_eq!(value(key), Some(fix), "{}: {key}", preset.key);
                assert!(preset.all_levels().iter().all(|l| l.0 != key), "{} names {key}", preset.key);
            }
            // A card the fix is not handed to: the game's own (or no line), never raised.
            let mut other = Choices { maker: Maker::Other, ..plain_rtx() };
            more_better::choose(&mut other, graphics_at(preset.key));
            let (_, _, others) = cmac_env(&other, &none, home.path(), Path::new(""));
            for (key, _) in SUN_SHADOW_FIX {
                let handed = others.iter().find(|m| m.key == key).map(|m| m.value.as_str());
                assert!(matches!(handed, None | Some("default")), "{}: {key} is {handed:?} on another card", preset.key);
            }
            assert_eq!(value("mirror_quality"), Some(preset.levels.iter().find(|l| l.0 == "mirror_quality").map_or("default", |l| l.1)));
            assert_eq!(value("upscaler_mode"), Some(preset.upscaler_mode), "{}", preset.key);
            assert_eq!(value("reflex"), Some(if preset.boost { "boost" } else { "on" }));
            assert_eq!((value("rain_fix"), env.get("CMAC_WEATHER_FIX").map(String::as_str)), (Some("on"), Some("1")));
            assert_eq!(value("rr_raw"), Some(""), "{}: on by default", preset.key);
            assert_eq!(env.get("CMAC_RT_QUALITY").map(String::as_str), preset.ray_reconstruction.then_some("crisp"));
            assert_eq!(value("stream_budget"), Some(preset.stream_budget.unwrap_or("")));
            // A level chosen by hand in Settings goes before the preset's.
            c.extra.push_str("; ini.reflection_quality=low");
            let (_, _, menu) = cmac_env(&c, &none, home.path(), Path::new(""));
            let of: Vec<&str> = menu.iter().filter(|m| m.key == "reflection_quality").map(|m| m.value.as_str()).collect();
            assert_eq!(of, ["low"], "{}", preset.key);
        }
        for own in 0..mudskipper_menu::lmb_presets::FIRST {
            let c = Choices { graphics: own, ..plain_rtx() };
            let (_, _, menu) = cmac_env(&c, &none, home.path(), Path::new(""));
            assert!(!menu.iter().any(|m| m.key == "mirror_quality" || m.key == "bvh_quality" || m.key == "rt_quality"), "{own}");
        }
    }

    /// A preset left in the launcher: F1's files hold what they held before it,
    /// but for a row changed in F1 since.
    #[test]
    fn a_more_better_preset_left_gives_back_what_f1_held() {
        use super::super::more_better;
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let (settings, line) = (title.join("settings.ini"), title.join(MenuFile::Menu.name()));
        std::fs::write(&settings, "[picture]\r\nmirror_quality = low\r\ntree_quality = high\r\nmotion_blur = off\r\n").unwrap();
        std::fs::write(&line, "dlss_preset = K\nvsync = 1\n").unwrap();
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let run = |c: &Choices| {
            let (mut env, _, menu) = cmac_env(c, &none, home.path(), Path::new(""));
            hand_to_menu(&own, &menu, &mut env);
        };
        let f1 = |file: &Path, key: &str| ini_value(&std::fs::read_to_string(file).unwrap(), key);
        // (Ray tracing off: the level hands nothing of its own.)
        let mut c = Choices { ray_tracing: false, rt_level: 0, ..plain_rtx() };
        run(&c);
        assert_eq!(f1(&settings, "mirror_quality").as_deref(), Some("low"));
        more_better::choose(&mut c, graphics_at("high_end_pc"));
        run(&c);
        // (The clamp, 2026-12-22: F1's file keeps cmac's fix under the two that would raise it.)
        for (key, value) in SUN_SHADOW_FIX {
            assert_eq!(f1(&settings, key).as_deref(), Some(value), "{key}: under High-End PC");
        }
        more_better::choose(&mut c, graphics_at("ps5_pro"));
        run(&c);
        for (key, value) in SUN_SHADOW_FIX {
            assert_eq!(f1(&settings, key).as_deref(), Some(value), "{key}: under PS5 Pro");
        }
        assert_eq!((f1(&settings, "mirror_quality").as_deref(), f1(&settings, "bvh_quality").as_deref()), (Some("high"), Some("ultra")));
        assert_eq!((f1(&settings, "texture_distance_all").as_deref(), f1(&settings, "motion_blur").as_deref()), (Some("default"), Some("off")));
        assert_eq!((f1(&line, "rr_raw"), f1(&line, "dlss_preset"), f1(&line, "vsync").as_deref()), (None, None, Some("1")));
        assert!(f1(&line, PRESET_BEFORE).is_some_and(|v| v.contains("mirror_quality:low") && v.contains("+dlss_preset:K")));
        // F1 changes one of its rows; the launcher leaves it so at the next start.
        std::fs::write(&settings, set_ini(&std::fs::read_to_string(&settings).unwrap(), "reflection_quality", "low")).unwrap();
        run(&c);
        assert_eq!(f1(&settings, "reflection_quality").as_deref(), Some("low"));
        more_better::choose(&mut c, super::super::choices::CONSOLE_GRAPHICS);
        run(&c);
        for (key, value) in [("mirror_quality", "low"), ("bvh_quality", "default"), ("reflection_quality", "low"), ("motion_blur", "off"), ("graphics_preset", "console"), ("rt_dynamic_shadows", "default"), ("rain_fix", "default")] {
            assert_eq!(f1(&settings, key).as_deref(), Some(value), "{key}");
        }
        for (key, value) in SUN_SHADOW_FIX {
            assert_eq!(f1(&settings, key).as_deref(), Some(value), "{key}: the fix is back");
        }
        assert_eq!((f1(&line, "rr_raw"), f1(&line, "dlss_preset").as_deref(), f1(&line, PRESET_BEFORE)), (None, Some("K"), None));
        assert!(!written_last(&own).contains_key("bvh_quality"), "written anew when one is chosen again");
    }

    /// One of them chosen in F1, and left there again: the launcher follows, a row
    /// changed in F1 after it is not written over, and what the launcher had
    /// before is there again.
    #[test]
    fn a_more_better_preset_chosen_in_f1_is_followed() {
        use super::super::more_better;
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let (settings, line) = (title.join("settings.ini"), title.join(MenuFile::Menu.name()));
        std::fs::write(&settings, "[picture]\r\n").unwrap();
        std::fs::write(&line, "vsync = 1\n").unwrap();
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let run = |c: &Choices| {
            let (mut env, _, menu) = cmac_env(c, &none, home.path(), Path::new(""));
            hand_to_menu(&own, &menu, &mut env);
        };
        let change = |pairs: &[(&str, &str)]| {
            let text = pairs.iter().fold(std::fs::read_to_string(&settings).unwrap(), |text, (k, v)| set_ini(&text, k, v));
            std::fs::write(&settings, text).unwrap();
        };
        let first = Choices { fsr: 1, framegen: false, reflex: 1, ray_tracing: true, rt_level: 1, ..plain_rtx() };
        let mut c = first.clone();
        run(&c);
        assert!(!follow_menu(&mut c, home.path()), "nothing changed in F1");
        // As F1 puts PS5 Pro in, and one level changed by the player after it.
        change(&[("graphics_preset", "ps5_pro"), ("upscaler_mode", "balanced"), ("reflex", "boost"), ("frame_generation", "2x"), ("bvh_quality", "ultra"), ("reflection_quality", "low"), ("ray_reconstruction", "on")]);
        std::fs::write(&line, "ray_tracing = 1\nrt_quality = crisp\nvsync = 1\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((GRAPHICS[c.graphics].0, c.fsr, c.framegen, c.reflex, c.rt_level), ("ps5_pro", 2, true, 2, 1));
        assert!(more_better::ray_reconstruction_on(&c) && more_better::beer_row_on(&c));
        assert_eq!(typed(&c.extra).get("CMAC_RT_QUALITY").map(String::as_str), Some("crisp"));
        run(&c);
        let held = std::fs::read_to_string(&settings).unwrap();
        assert_eq!(ini_value(&held, "reflection_quality").as_deref(), Some("low"), "the player's own stays");
        assert_eq!(ini_value(&held, "bvh_quality").as_deref(), Some("ultra"));
        // Beer RR alone turned off in F1.
        std::fs::write(&line, "ray_tracing = 1\nrr_raw = 0\nvsync = 1\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert!(!more_better::beer_row_on(&c) && GRAPHICS[c.graphics].0 == "ps5_pro");
        // Back to the game's own there, with what F1 held before it.
        change(&[("graphics_preset", "default"), ("upscaler_mode", "quality"), ("reflex", "on"), ("frame_generation", "off"), ("bvh_quality", "default"), ("ray_reconstruction", "off")]);
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!((c.graphics, c.fsr, c.framegen, c.reflex, c.rt_level), (super::super::choices::CONSOLE_GRAPHICS, 1, false, 1, 1));
        assert!(!more_better::ray_reconstruction_on(&c) && !typed(&c.extra).contains_key("CMAC_RT_QUALITY"));
        assert!(c.before_preset.is_empty());
        run(&c);
        assert_eq!(ini_value(&std::fs::read_to_string(&settings).unwrap(), "bvh_quality").as_deref(), Some("default"));
    }

    /// The shader translator (2026-12-22, `cmac-gpu`'s `lmb081.rs`): chosen in Settings it
    /// takes the default mode's place in the environment and shows in F1; chosen or left in
    /// F1, the launcher follows; the two have preparation marks of their own.
    #[test]
    fn the_shader_translator_goes_to_the_engine_and_follows_f1() {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        let cmac = Cmac { exe: home.path().join("cmac.exe"), shaders: home.path().join("shaders") };
        let mut c = Choices { maker: Maker::NvidiaRtx, extra: "CMAC_VSYNC=1".into(), ..Choices::default() };
        let given = |c: &Choices| {
            let (env, _, menu) = cmac_env(c, &cmac, home.path(), home.path());
            let row = menu.iter().find(|m| m.key == "shader_translator").map(|m| m.value.clone());
            (env.get(TRANSLATOR).cloned(), row)
        };
        assert_eq!(given(&c).1.as_deref(), Some("standard"));
        assert_ne!(given(&c).0.as_deref(), Some(LMB_TRANSLATOR));
        let usual = preparation::stamp(&c, true);
        // From F1.
        std::fs::write(own.join(MENU_MARK), "shader_translator = standard\r\n").unwrap();
        std::fs::write(title.join("settings.ini"), "[picture]\r\n").unwrap();
        std::fs::write(title.join("menu_style.ini"), "shader_translator = lmb081\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.extra, "CMAC_VSYNC=1; CMAC_SHADER_TRANSLATOR=lmb081");
        assert_eq!(given(&c), (Some(LMB_TRANSLATOR.to_owned()), Some(LMB_TRANSLATOR.to_owned())));
        assert_ne!(preparation::stamp(&c, true), usual);
        // Back in F1, which keeps the usual one by its name too.
        std::fs::write(title.join("menu_style.ini"), "shader_translator = standard\r\n").unwrap();
        assert!(follow_menu(&mut c, home.path()));
        assert_eq!(c.extra, "CMAC_VSYNC=1");
        assert_eq!(preparation::stamp(&c, true), usual);
        // Another typed by hand is not F1's to take out.
        let mut typed_one = Choices { extra: "CMAC_SHADER_TRANSLATOR=cmac".into(), ..c.clone() };
        assert!(adopt(&mut typed_one, "shader_translator", "standard"));
        assert_eq!(typed_one.extra, "CMAC_SHADER_TRANSLATOR=cmac");
        // No other card has it.
        assert_eq!(given(&Choices { maker: Maker::Other, ..c }).1, None);
    }

    /// Cmac's fix for blocky sun shadows goes to its settings file on an
    /// NVIDIA RTX card, and only there (2026-12-08).
    #[test]
    fn an_nvidia_card_gets_cmacs_sun_shadow_fix() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        for (maker, fixed) in [(Maker::NvidiaRtx, true), (Maker::Other, false), (Maker::Amd, false)] {
            let mut c = Choices { maker, ..Choices::default() };
            c.extra.clear();
            let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            for (key, value) in SUN_SHADOW_FIX {
                let found = menu.iter().find(|m| m.key == key);
                assert_eq!(found.map(|m| m.value.as_str()), fixed.then_some(value), "{maker:?} {key}");
                assert!(found.is_none_or(|m| matches!(m.file, MenuFile::Settings)), "{key}: cmac's settings file");
            }
        }
        // Ray-traced sun and local shadows at the console's low on an NVIDIA
        // RTX card at any level (2026-12-08); as the level has them elsewhere.
        assert_eq!(rt_settings(3)[0], ("rt_directional_shadows", "high"));
        for (maker, sun) in [(Maker::NvidiaRtx, "low"), (Maker::Other, "high")] {
            let mut c = Choices { maker, ray_tracing: true, rt_level: 3, ..Choices::default() };
            c.extra.clear();
            let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.clone());
            assert_eq!(value("rt_directional_shadows").as_deref(), Some(sun), "{maker:?}");
            assert_eq!(value("rt_local_shadows").as_deref(), Some(sun), "{maker:?}");
            assert_eq!(value("rt_dynamic_shadows").as_deref(), Some("on"), "{maker:?}: the level's own");
        }
        // 2026-12-24: Low and Medium keep the console's own low on every card but AMD's
        // (2026-12-28); High (Medium rays), Custom, Ultra and
        // Potato go by the level as before.
        for maker in [Maker::Amd, Maker::Other, Maker::NvidiaRtx] {
            for (preset, low) in [("low", true), ("medium", true), ("high", false), ("ultra", false), ("potato", false), ("", false)] {
                let mut c = Choices { maker, ray_tracing: true, rt_level: 3, preset, ..Choices::default() };
                c.extra.clear();
                let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
                let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.clone());
                let sun = if (low && maker != Maker::Amd) || maker == Maker::NvidiaRtx { "low" } else { "high" };
                assert_eq!(value("rt_directional_shadows").as_deref(), Some(sun), "{maker:?} {preset}");
                assert_eq!(value("rt_local_shadows").as_deref(), Some(sun), "{maker:?} {preset}");
                assert_eq!(value("rt_dynamic_shadows").as_deref(), Some("on"), "{maker:?} {preset}: the level's own");
            }
        }
    }

    /// 2026-12-28: on an AMD card Low and Medium's ray-traced
    /// sun and local-light shadows are each Ray tracing level's own, as High's are, and say so in
    /// the launch lines; `MUD_AMD_CONSOLE_RT_SHADOWS=1` gives back the console's low. NVIDIA and
    /// other cards keep exactly what they had.
    #[test]
    fn amd_low_and_medium_rt_shadows_follow_the_level() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        let run = |maker: Maker, preset: &'static str, level: usize, extra: &str| {
            let mut c = Choices { maker, ray_tracing: true, rt_level: level, preset, ..Choices::default() };
            c.extra = extra.to_owned();
            let (_, said, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.clone());
            let line = said.iter().find(|l| l.starts_with("amd.rt_shadows:")).cloned();
            (value("rt_directional_shadows"), value("rt_local_shadows"), value("rt_dynamic_shadows"), line)
        };
        for preset in ["low", "medium"] {
            for level in 1..RT_LEVELS.len() {
                let own = rt_settings(level);
                let (sun, local, dynamic, line) = run(Maker::Amd, preset, level, "");
                assert_eq!(sun.as_deref(), Some(own[0].1), "AMD {preset} level {level}: the sun the level's");
                assert_eq!(local.as_deref(), Some(own[1].1), "AMD {preset} level {level}: the lamps the level's");
                assert_eq!(dynamic.as_deref(), Some(own[3].1), "AMD {preset} level {level}");
                let line = line.unwrap_or_else(|| panic!("AMD {preset} level {level}: no launch line"));
                assert!(line.contains("follow") && line.contains(RT_LEVELS[level].0) && line.contains(preset), "{line}");
                // The switch: the console's low back.
                let (sun, local, _, line) = run(Maker::Amd, preset, level, "MUD_AMD_CONSOLE_RT_SHADOWS=1");
                assert_eq!((sun.as_deref(), local.as_deref()), (Some("low"), Some("low")), "AMD {preset} level {level} switch");
                assert!(line.is_some_and(|l| l.contains(AMD_CONSOLE_RT_SHADOWS)), "AMD {preset} level {level} switch");
                // NVIDIA and other cards: the console's low, no new line, the switch or not.
                for maker in [Maker::NvidiaRtx, Maker::Other] {
                    for extra in ["", "MUD_AMD_CONSOLE_RT_SHADOWS=1"] {
                        let (sun, local, _, line) = run(maker, preset, level, extra);
                        assert_eq!((sun.as_deref(), local.as_deref()), (Some("low"), Some("low")), "{maker:?} {preset} {level} {extra:?}");
                        assert_eq!(line, None, "{maker:?} {preset} {level}");
                    }
                }
            }
        }
        // Not Low or Medium, or no rays: no line on AMD either.
        for preset in ["high", "ultra", "potato", ""] {
            assert_eq!(run(Maker::Amd, preset, 3, "").3, None, "{preset}");
        }
        let mut c = Choices { maker: Maker::Amd, ray_tracing: false, preset: "low", ..Choices::default() };
        c.extra.clear();
        assert_eq!(amd_rays_line(&c), None);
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

    /// 2026-12-19: the warm manifest is one for every profile, so a mark
    /// covers its profile only while the manifest was last written for it.
    #[test]
    fn the_warm_manifest_belongs_to_the_profile_that_wrote_it_last() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = ("preloaded-by-launcher.txt-0-aaaa-", "preloaded-by-launcher.txt-0-bbbb-");
        assert!(manifest_is_for(tmp.path(), a), "unknown (an older launcher): taken to be");
        manifest_now_for(tmp.path(), a);
        assert!(manifest_is_for(tmp.path(), a));
        manifest_now_for(tmp.path(), b);
        assert!(!manifest_is_for(tmp.path(), a), "profile B's game wrote it last");
        assert_eq!(mark_name(&tmp.path().join(b)), b);
        assert_eq!(pipelines_to_go(LISTED_EACH * 1_000, 400), (1_000, 600));
        assert_eq!(pipelines_to_go(LISTED_EACH * 1_000, 5_000), (1_000, 0));
        assert_eq!(pipelines_to_go(0, 0), (60_000, 60_000), "a first start's discovery");
    }

    /// 2026-12-22: a profile that differs from the manifest's only in
    /// settings no pipeline follows from takes that profile's mark for its
    /// own ([`twin_mark`]) and runs no pass; anything a pipeline follows
    /// from, and there is no twin.
    #[test]
    fn a_profile_of_the_same_pipelines_takes_the_manifests_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let pipelines = tmp.path();
        let (a, b) = ("preloaded-by-launcher.txt-0-0123456789abcdef0123-", "preloaded-by-launcher.txt-0-fedcba98765432100000-");
        assert_eq!(mark_parts(a), Some(("0", "0123456789abcdef0123", "")));
        assert_eq!(
            mark_parts("preloaded-by-launcher.txt-1-0123456789abcdef0123-dark_edges-heat_haze"),
            Some(("1", "0123456789abcdef0123", "dark_edges-heat_haze"))
        );
        assert_eq!(mark_parts("preloaded-by-launcher.txt-0-aaaa-"), None, "not a digest");
        assert_eq!(mark_parts("..\\preloaded-by-launcher.txt-0-0123456789abcdef0123-"), None, "not a mark's name");
        // The engine's line, among what else it says.
        assert_eq!(inputs_said("INFO cmac: identity\nPROGRESS inputs 7 18446744073709551615\n"), Some((7, u64::MAX)));
        assert_eq!(inputs_said("PROGRESS inputs 7\n"), None);
        assert_eq!(inputs_said("PROGRESS inputs 7 8 9\n"), None);
        assert_eq!(inputs_said("not executing (pass --execute to start the title)\n"), None, "an engine before the stage");
        // The manifest's identity, from the blob folder written last.
        assert_eq!(manifest_identity(pipelines), None, "no blob folder");
        let scoped = pipelines.join("blobs-windows-v1-0123abcd-0000000000000001-plain");
        std::fs::create_dir_all(&scoped).unwrap();
        assert_eq!(manifest_identity(pipelines), None, "no manifest");
        let write_manifest = |identity: u8| {
            let mut bytes = b"VICMAN01".to_vec();
            bytes.extend([identity; 32]);
            bytes.extend([0u8; 32]);
            std::fs::write(scoped.join("warm-manifest-v1.bin"), bytes).unwrap();
        };
        write_manifest(3);
        let three = u64::from_le_bytes([3; 8]);
        assert_eq!(manifest_identity(pipelines), Some((three, three)));
        std::fs::write(scoped.join("warm-manifest-v1.bin"), b"VICMAN02 another kind's file, long enough").unwrap();
        assert_eq!(manifest_identity(pipelines), None, "another kind's file");
        write_manifest(3);
        // Profile A's passes ended and its game ran; then profile B is played.
        let done = Mark {
            cmac: (16_134_144, 0x1234_5678_9abc_def0),
            hashed: true,
            driver: (9_000_000, 1_760_000_000),
            listed: 38_380_959,
            blobs: Some(61_000),
            runtime: Some((4_200_000, 1_764_000_000)),
            inputs: Some((7, 8)),
            manifest: Some((three, three)),
        };
        let now = Mark { inputs: None, manifest: None, ..done };
        std::fs::write(pipelines.join(a), done.text()).unwrap();
        assert_eq!(twin_mark(pipelines, b, &now, (7, 8)), None, "whose the manifest is, is not known");
        manifest_now_for(pipelines, a);
        assert_eq!(twin_mark(pipelines, b, &now, (7, 8)), Some(Mark { ..done }));
        // Anything a pipeline follows from, and the passes run as before.
        assert_eq!(twin_mark(pipelines, b, &now, (7, 9)), None, "another answer of the engine's");
        let mode = "preloaded-by-launcher.txt-1-fedcba98765432100000-";
        assert_eq!(twin_mark(pipelines, mode, &now, (7, 8)), None, "another preparation mode");
        let effect = "preloaded-by-launcher.txt-0-fedcba98765432100000-heat_haze";
        assert_eq!(twin_mark(pipelines, effect, &now, (7, 8)), None, "another screen effect left out");
        assert_eq!(twin_mark(pipelines, b, &Mark { cmac: (16_134_144, 0x1111), ..now }, (7, 8)), None, "another cmac");
        assert_eq!(twin_mark(pipelines, b, &Mark { driver: (9_100_000, 1_766_000_000), ..now }, (7, 8)), None, "another driver");
        let runtime = Mark { runtime: Some((4_300_000, 1_766_000_000)), ..now };
        assert_eq!(twin_mark(pipelines, b, &runtime, (7, 8)), None, "another D3D12 runtime");
        assert_eq!(twin_mark(pipelines, b, &Mark { blobs: Some(12), ..now }, (7, 8)), None, "the blobs cleared");
        write_manifest(4);
        assert_eq!(twin_mark(pipelines, b, &now, (7, 8)), None, "the manifest written anew since");
        write_manifest(3);
        assert_eq!(twin_mark(pipelines, b, &now, (7, 8)), Some(Mark { ..done }));
        std::fs::write(pipelines.join(a), now.text()).unwrap();
        assert_eq!(twin_mark(pipelines, b, &now, (7, 8)), None, "a mark from before the engine was asked");
    }

    /// 2026-12-19: a prepared start makes nothing beside the game; only an
    /// explicit Play now does, and the held start screen is kept.
    #[test]
    fn only_play_now_makes_pipelines_beside_the_game() {
        assert_eq!(start_switch(false, false), None);
        assert_eq!(start_switch(false, true), Some(("CMAC_PLAY_COMPILE", "1")));
        assert_eq!(start_switch(true, false), Some(("CMAC_STARTUP_INPUT", "0")));
        assert_eq!(start_switch(true, true), Some(("CMAC_STARTUP_INPUT", "0")));
    }

    #[test]
    fn only_cmac_names_are_handed_on() {
        let t = typed("MUD_NV_ENGINE=cmac; cmac_sharpening = 0.2\nCMAC_TEXTURE_DETAIL=1;CMAC_BAD-NAME=1; junk");
        assert_eq!(t.len(), 2);
        assert_eq!(t["CMAC_SHARPENING"], "0.2");
        assert_eq!(t["CMAC_TEXTURE_DETAIL"], "1");
    }

    /// Cmac on a card not NVIDIA RTX gets FSR and no Reflex. (An AMD card
    /// plays cmac again since 2026-12-22.)
    #[test]
    fn cmac_on_an_amd_card_gets_fsr_and_no_reflex() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        for maker in [Maker::Amd, Maker::Other] {
            let mut c = Choices { maker, fsr: 1, framegen: true, dlss: true, ..Choices::default() };
            c.extra.clear();
            c.series_s = false;
            let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| m.value.as_str());
            assert_eq!(value("upscaler"), Some("fsr"), "{maker:?}");
            assert_eq!(value("frame_generator"), Some(if maker == Maker::Amd { "default" } else { "gdfg" }), "{maker:?}: never FSR's frame generation");
            assert_eq!(value("reflex"), Some("off"), "{maker:?}");
            assert!(!env.contains_key("CMAC_DLSS_PATH"), "{maker:?}");
        }
        // (The ordinary launch: the default NVIDIA mode sets Reflex itself, 2026-12-18.)
        let c = Choices { maker: Maker::NvidiaRtx, extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() };
        let (_, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
        // (Reflex on by default again with the CMAC profile, 2026-12-20.)
        assert_eq!(menu.iter().find(|m| m.key == "reflex").map(|m| m.value.as_str()), Some("on"));
        assert_eq!(driver_library(Maker::Amd), "atiadlxx.dll");
        assert_eq!(driver_library(Maker::NvidiaRtx), "nvapi64.dll");
        let (line, then) = off_nvidia_line();
        assert!(line.contains("neither NVIDIA RTX nor AMD") && then.contains("FSR"));
    }

    /// 2026-12-22. The PS5 Pro's levels reach cmac's settings file on an AMD card as on
    /// an NVIDIA one, last of their keys, and the run's black box is told the profile.
    #[test]
    fn the_ps5_pro_reaches_cmac_on_both_makers() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        let mut pro = String::new();
        for (k, v) in super::super::window::profiles::PRO {
            pro.push_str(&format!("ini.{k}={v}; "));
        }
        for maker in [Maker::Amd, Maker::NvidiaRtx] {
            let c = Choices { maker, series_s: false, extra: pro.clone(), ..Choices::default() };
            let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            for (k, v) in super::super::window::profiles::PRO {
                let last = menu.iter().rev().find(|m| m.key == k && m.file == MenuFile::Settings).map(|m| m.value.as_str());
                assert_eq!(last, Some(v), "{maker:?}: {k}");
            }
            assert_eq!(env.get("CMAC_CONSOLE_PROFILE").map(String::as_str), Some("ps5pro"), "{maker:?}");
            let plain = Choices { maker, ..Choices::default() };
            assert!(!cmac_env(&plain, &cmac, &dir, &dir.join("fsr")).0.contains_key("CMAC_CONSOLE_PROFILE"), "{maker:?}");
        }
    }

    /// 2026-12-22. Cmac on an AMD card gets the FSR version chosen (4 or
    /// 3.1, upscaling by FSR only), GDFG frame generation up to 4x, the Anti-Lag 2
    /// row as chosen and device-removed data; an NVIDIA card or another maker's
    /// gets none of them (one engine for both makers).
    #[test]
    fn only_an_amd_card_gets_its_fsr_version_and_anti_lag() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let mut c = Choices { maker, fsr: 2, antilag: true, framegen: true, ..Choices::default() };
            c.extra.clear();
            let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            assert!(menu.iter().all(|m| m.key != "fsr_version" && m.key != "antilag2"), "{maker:?}");
            assert!(!env.contains_key("CMAC_FSR_VERSION") && !env.contains_key("CMAC_D3D12_DRED"), "{maker:?}");
        }
        for (fsr4, antilag, version, row) in [(true, true, "4", "on"), (false, false, "3.1", "off")] {
            let mut c = Choices { maker: Maker::Amd, fsr: 2, fsr4, antilag, framegen: true, framegen_times: 4, ..Choices::default() };
            c.extra.clear();
            c.xess_sr = false;
            let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            let value = |k: &str| menu.iter().find(|m| m.key == k).map(|m| (m.value.as_str(), m.switch));
            assert_eq!(env.get("CMAC_FSR_VERSION").map(String::as_str), Some(version));
            assert_eq!(value("antilag2"), Some((row, "CMAC_ANTILAG2")));
            assert_eq!(value("frame_generation").map(|v| v.0), Some("4x"), "GDFG goes to 4x");
            assert_eq!(value("frame_generator").map(|v| v.0), Some("default"), "GDFG, F1's default on AMD (2026-12-30)");
            assert_eq!(value("reflex").map(|v| v.0), Some("off"));
            assert!(!env.contains_key("CMAC_D3D12_DRED"), "crash recording is off for players (2026-12-23)");
            assert!(!env.contains_key("CMAC_DLSS_PATH"));
        }
        // A card not made for FSR 4 (2026-12-26): 3.1, whatever was chosen.
        for (card, version) in [("AMD Radeon RX 7900 XTX", "3.1"), ("AMD Radeon RX 9070 XT", "4")] {
            crate::launcher::choices::CARD_NAME.set(card.to_owned());
            let mut c = Choices { maker: Maker::Amd, fsr: 2, fsr4: true, xess_sr: false, ..Choices::default() };
            c.extra.clear();
            let (env, _, _) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            assert_eq!(env.get("CMAC_FSR_VERSION").map(String::as_str), Some(version), "{card}");
        }
        crate::launcher::choices::CARD_NAME.set(String::new());
        // Not upscaling: no FSR version.
        let mut c = Choices { maker: Maker::Amd, fsr: 0, ..Choices::default() };
        c.extra.clear();
        let (env, _, _) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
        assert!(!env.contains_key("CMAC_FSR_VERSION"));
    }

    /// 2026-12-29: Intel XeSS frame generation as the frame generation row's other
    /// generator on an AMD card, one generator at a time. XeSS chosen: GDFG off, `CMAC_XESS_FG`
    /// at 2 (Intel's cap on another maker's card, whatever was kept) and the packed files'
    /// folder named; GDFG or Off chosen: `CMAC_XESS_FG=0`. Never FSR's. An NVIDIA card's
    /// switches are what they were, and an AMD card's saved XeSS upscaler is FSR.
    #[test]
    fn an_amd_card_runs_one_frame_generator_xess_or_gdfg() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        let run = |c: &Choices| {
            let mut c = c.clone();
            c.extra.clear();
            cmac_env(&c, &cmac, &dir, &dir.join("fsr"))
        };
        let value = |menu: &[ForMenu], k: &str| menu.iter().find(|m| m.key == k).map(|m| (m.value.clone(), m.switch));
        // XeSS chosen (a 4x kept from F1 plays 2x on AMD).
        for xess_fg in [1, 3] {
            let c = Choices { maker: Maker::Amd, fsr: 2, framegen: true, framegen_times: 4, xess_fg, xess_sr: true, ..Choices::default() };
            let (env, said, menu) = run(&c);
            assert_eq!(value(&menu, "frame_generation"), Some(("off".into(), "CMAC_FRAME_GENERATION")), "GDFG off");
            assert_eq!(value(&menu, "frame_generator"), None);
            assert_eq!(value(&menu, "xess_fg"), Some(("2".into(), "CMAC_XESS_FG")));
            assert!(!env.contains_key("CMAC_XESS_FG"), "handed by the menu's start row only");
            assert_eq!(env.get("CMAC_XESS_PATH").map(PathBuf::from), Some(dir.join("xess-files").join("packed")));
            assert_eq!(value(&menu, "upscaler").map(|v| v.0), Some("fsr".into()), "no XeSS upscaler on AMD");
            assert!(said.iter().any(|l| l.starts_with("frame generator: Intel XeSS 2x")), "{said:?}");
        }
        // GDFG chosen, and Off.
        for framegen in [true, false] {
            let c = Choices { maker: Maker::Amd, fsr: 2, framegen, framegen_times: 3, ..Choices::default() };
            let (env, said, menu) = run(&c);
            assert_eq!(env.get("CMAC_XESS_FG").map(String::as_str), Some("0"));
            assert!(!env.contains_key("CMAC_XESS_PATH"));
            assert_eq!(value(&menu, "xess_fg"), None);
            assert_eq!(value(&menu, "frame_generation").map(|v| v.0), Some(if framegen { "3x" } else { "off" }.into()));
            assert_eq!(value(&menu, "frame_generator").map(|v| v.0), framegen.then(|| "default".into()));
            assert!(said.iter().any(|l| l.starts_with(if framegen { "frame generator: GDFG" } else { "frame generator: off" })), "{said:?}");
        }
        // Not upscaling: neither.
        let c = Choices { maker: Maker::Amd, fsr: 0, xess_fg: 1, ..Choices::default() };
        let (env, _, menu) = run(&c);
        assert_eq!((env.get("CMAC_XESS_FG").map(String::as_str), value(&menu, "frame_generation").map(|v| v.0)), (Some("0"), Some("off".into())));
        // NVIDIA: GDFG or DLSS's as before, no `CMAC_XESS_FG` of ours, no packed folder, no line.
        for xess_fg in [0, 2] {
            let c = Choices { maker: Maker::NvidiaRtx, fsr: 2, framegen: true, xess_fg, ..Choices::default() };
            let (env, said, menu) = run(&c);
            assert!(!env.contains_key("CMAC_XESS_FG") && !env.contains_key("CMAC_XESS_PATH"));
            assert_eq!(value(&menu, "frame_generation").map(|v| v.0), Some("2x".into()));
            assert!(value(&menu, "frame_generator").is_some());
            assert!(!said.iter().any(|l| l.starts_with("frame generator:")));
        }
    }

    /// 2026-12-29: Mud-Vision chosen in the frame generator row. Since 2026-12-30 it is F1's own
    /// choice in GDFG's place: on an AMD card with GDFG generating, F1's `frame_generator` is handed
    /// as `mud-vision` (the engine sets its master, the present queue and its slides) and the
    /// launcher sets no switch itself; not chosen (or 0), F1's default, which is GDFG there; with Off
    /// or XeSS chosen nothing; never on an NVIDIA or Intel card, whatever the Extra settings hold.
    #[test]
    fn mud_vision_is_f1s_choice_in_gdfgs_place_on_amd_only() {
        let dir = std::env::temp_dir();
        let cmac = Cmac { exe: dir.join("cmac.exe"), shaders: dir.join("shaders") };
        let switch = crate::launcher::choices::MUD_VISION;
        let value = |menu: &[ForMenu], k: &str| menu.iter().find(|m| m.key == k).map(|m| (m.value.clone(), m.switch));
        let mv = format!("{switch}=1");
        let amd = Choices { maker: Maker::Amd, fsr: 2, framegen: true, framegen_times: 3, extra: mv.clone(), ..Choices::default() };
        let (env, said, menu) = cmac_env(&amd, &cmac, &dir, &dir.join("fsr"));
        assert!(!env.contains_key(switch), "the engine sets it from F1's choice");
        assert_eq!(value(&menu, "frame_generator"), Some(("mud-vision".into(), "CMAC_FRAME_GENERATOR")), "Mud-Vision in GDFG's place");
        assert_eq!(value(&menu, "frame_generation").map(|v| v.0), Some("3x".into()), "the row's choice, though Mud-Vision's slides do not go by it");
        assert!(said.iter().any(|l| l.contains("Mud-Vision mode")), "{said:?}");
        // Not chosen (nothing typed, or 0): F1's default, GDFG there; no switch.
        for extra in [String::new(), format!("{switch}=0")] {
            let (env, _, menu) = cmac_env(&Choices { extra, ..amd.clone() }, &cmac, &dir, &dir.join("fsr"));
            assert!(!env.contains_key(switch));
            assert_eq!(value(&menu, "frame_generator"), Some(("default".into(), "")));
        }
        // Chosen, but GDFG does not generate: not handed, and said.
        for c in [
            Choices { framegen: false, ..amd.clone() },
            Choices { fsr: 0, ..amd.clone() },
            Choices { xess_fg: 1, ..amd.clone() },
        ] {
            let (env, said, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            assert!(!env.contains_key(switch), "{c:?}");
            assert_ne!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()), "{c:?}");
            assert!(said.iter().any(|l| l.starts_with(switch) && l.ends_with(": off")), "{said:?}");
        }
        // GDFG typed off in Extra (a scene flight), or "on" typed by hand.
        for typed in ["CMAC_XESS_FG=0;CMAC_FRAME_GENERATION=off", "CMAC_FRAME_GENERATOR=fsr"] {
            let c = Choices { extra: format!("{mv};{typed}"), ..amd.clone() };
            let (env, said, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            assert!(!env.contains_key(switch), "{typed}");
            assert_ne!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()), "{typed}");
            assert!(said.iter().any(|l| l.starts_with(switch) && l.ends_with(": off")), "{said:?}");
        }
        let (_, _, menu) = cmac_env(&Choices { extra: format!("{switch}=on"), ..amd.clone() }, &cmac, &dir, &dir.join("fsr"));
        assert_eq!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()), "the engine's on words");
        // A Benchmark flight's choices: the row's frame generation is off and
        // the Extra settings turn it on: Mud-Vision is handed with the typed frame generation.
        let flight = Choices {
            framegen: false,
            extra: format!("MUD_BENCH_KEEP_FG=1;CMAC_FRAME_GENERATION=2x;{switch}=1"),
            ..amd.clone()
        };
        let (env, said, menu) = cmac_env(&flight, &cmac, &dir, &dir.join("fsr"));
        assert_eq!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()), "{said:?}");
        assert_eq!(env.get("CMAC_FRAME_GENERATION").map(String::as_str), Some("2x"));
        assert!(!said.iter().any(|l| l.starts_with(switch) && l.ends_with(": off")), "{said:?}");
        // ... but not with the row on and the Extra settings turning it off, nor without an upscaler.
        for c in [
            Choices { framegen: true, extra: format!("{switch}=1;CMAC_FRAME_GENERATION=off"), ..amd.clone() },
            Choices { fsr: 0, ..flight.clone() },
            Choices { xess_fg: 1, ..flight.clone() },
        ] {
            let (env, _, menu) = cmac_env(&c, &cmac, &dir, &dir.join("fsr"));
            assert!(!env.contains_key(switch), "{c:?}");
            assert_ne!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()), "{c:?}");
        }
        // Never on another maker's card, even typed by hand (also the flight's typed frame generation),
        // and its generator as before Mud-Vision.
        for (maker, c) in [Maker::NvidiaRtx, Maker::Other].into_iter().flat_map(|m| [(m, amd.clone()), (m, flight.clone())]) {
            let (env, said, menu) = cmac_env(&Choices { maker, ..c.clone() }, &cmac, &dir, &dir.join("fsr"));
            let (_, plain_said, plain) = cmac_env(&Choices { maker, extra: c.extra.replace(&mv, ""), ..c }, &cmac, &dir, &dir.join("fsr"));
            assert!(!env.contains_key(switch), "{maker:?}");
            assert!(!said.iter().any(|l| l.contains("Mud-Vision")), "{maker:?}: {said:?}");
            assert_eq!(value(&menu, "frame_generator"), value(&plain, "frame_generator"), "{maker:?}");
            assert_ne!(value(&menu, "frame_generator").map(|v| v.0), Some("mud-vision".into()));
            assert_ne!(value(&menu, "frame_generator").map(|v| v.0), Some("default".into()), "{maker:?}: GDFG or DLSS by name, as before");
            assert_eq!(said.len(), plain_said.len(), "{maker:?}");
        }
    }

    /// F1's Mud-Vision or default followed back into Settings' row on an AMD card (2026-12-30);
    /// another card's launcher follows no frame generator.
    #[test]
    fn f1s_mud_vision_is_followed_on_amd_only() {
        let switch = crate::launcher::choices::MUD_VISION;
        let mut c = Choices { maker: Maker::Amd, ..Choices::default() };
        assert!(adopt(&mut c, "frame_generator", "mud-vision") && c.mud_vision_chosen(), "{}", c.extra);
        assert!(adopt(&mut c, "frame_generator", "default") && !c.mud_vision_chosen() && !c.extra.contains(switch), "{}", c.extra);
        assert!(!adopt(&mut c, "frame_generator", "dittosr") && !adopt(&mut c, "frame_generator", "gdfg"));
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            let mut c = Choices { maker, ..Choices::default() };
            let before = c.extra.clone();
            assert!(!adopt(&mut c, "frame_generator", "mud-vision") && !adopt(&mut c, "frame_generator", "default"), "{maker:?}");
            assert_eq!(c.extra, before);
        }
    }

    /// A launcher home for the frame generator's tests: the launcher's mark, and F1's settings
    /// file with frame generation at 2x by `generator`.
    fn home_with_generator(mark: &str, generator: &str) -> (tempfile::TempDir, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let own = home.path().join("cmac");
        let title = own.join("data").join("T");
        std::fs::create_dir_all(&title).unwrap();
        std::fs::write(own.join(MENU_MARK), mark).unwrap();
        let settings = title.join("settings.ini");
        std::fs::write(&settings, format!("[picture]\r\nframe_generation = 2x\r\nframe_generator = {generator}\r\n")).unwrap();
        (home, settings)
    }

    /// The generator in F1's file after a start with the choices `c`.
    fn generator_after_a_start(c: &Choices, home: &Path, settings: &Path) -> Option<String> {
        let none = Cmac { exe: PathBuf::new(), shaders: PathBuf::new() };
        let (_, _, menu) = cmac_env(c, &none, home, Path::new(""));
        hand_to_menu(&home.join("cmac"), &menu, &mut BTreeMap::new());
        ini_value(&std::fs::read_to_string(settings).unwrap(), "frame_generator")
    }

    /// Mud-Vision picked in F1 (which turns frame generation to 2x) where the launcher never had
    /// frame generation on, so its mark has no generator: both are followed, and stay at the
    /// next start. Another card's launcher follows and writes as before.
    #[test]
    fn mud_vision_picked_in_f1_is_followed_from_a_mark_without_a_generator() {
        let off = "upscaler = fsr\r\nframe_generation = off\r\n";
        let choices = |maker| Choices { maker, fsr: 2, framegen: false, dlss: false, extra: "MUD_NV_TRIAL=off".into(), ..Choices::default() };
        let (home, settings) = home_with_generator(off, "mud-vision");
        let mut c = choices(Maker::Amd);
        assert!(follow_menu(&mut c, home.path()));
        assert!(c.framegen && c.framegen_times == 2 && c.mud_vision_main(), "{}", c.extra);
        assert_eq!(written_last(&home.path().join("cmac")).get("frame_generator").map(String::as_str), Some("mud-vision"));
        assert!(!follow_menu(&mut c, home.path()), "once");
        assert_eq!(generator_after_a_start(&c, home.path(), &settings).as_deref(), Some("mud-vision"));
        // F1's default there: frame generation followed, no Mud-Vision.
        let (home, settings) = home_with_generator(off, "default");
        let mut c = choices(Maker::Amd);
        assert!(follow_menu(&mut c, home.path()));
        assert!(c.framegen && !c.mud_vision_chosen(), "{}", c.extra);
        assert_eq!(generator_after_a_start(&c, home.path(), &settings).as_deref(), Some("default"));
        // Another maker's card: frame generation followed, its generator written by name.
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            for picked in ["mud-vision", "mvfg"] {
                let (home, settings) = home_with_generator(off, picked);
                let mut c = choices(maker);
                assert!(follow_menu(&mut c, home.path()), "{maker:?}");
                assert!(c.framegen && !c.extra.contains(crate::launcher::choices::MUD_VISION), "{maker:?}: {}", c.extra);
                assert_eq!(generator_after_a_start(&c, home.path(), &settings).as_deref(), Some("gdfg"), "{maker:?}");
            }
        }
    }

    /// On an AMD card F1's MVFG, DittoSR or Mud-Vision is not written over by the default the
    /// launcher hands there since it no longer names `gdfg`: kept from an older launcher's mark
    /// and from one without a generator, now and at the start after it. A preset picked in the
    /// launcher, or Mud-Vision chosen there, still goes over it.
    #[test]
    fn f1s_own_generator_stays_over_an_older_launchers_mark_on_amd() {
        let amd = Choices { maker: Maker::Amd, fsr: 2, framegen: true, ..Choices::default() };
        for mark in ["frame_generation = 2x\r\nframe_generator = gdfg\r\n", "frame_generation = 2x\r\n"] {
            for own in F1S_OWN_GENERATORS {
                let (home, settings) = home_with_generator(mark, own);
                for start in 1..=2 {
                    assert_eq!(generator_after_a_start(&amd, home.path(), &settings).as_deref(), Some(own), "{mark}: start {start}");
                    assert_eq!(written_last(&home.path().join("cmac")).get("frame_generator").map(String::as_str), Some("default"));
                }
                let mv = Choices { extra: format!("{}=1", crate::launcher::choices::MUD_VISION), ..amd.clone() };
                assert_eq!(generator_after_a_start(&mv, home.path(), &settings).as_deref(), Some("mud-vision"), "chosen in the launcher");
            }
            // The launcher's own `gdfg`, or a generator F1 offers on no AMD card: the default.
            for other in ["gdfg", "fsr", "dlss"] {
                let (home, settings) = home_with_generator(mark, other);
                assert_eq!(generator_after_a_start(&amd, home.path(), &settings).as_deref(), Some("default"), "{mark}: {other}");
            }
            let (home, settings) = home_with_generator(&format!("{mark}{PICKED} = 1\r\n"), "mvfg");
            assert_eq!(generator_after_a_start(&amd, home.path(), &settings).as_deref(), Some("default"), "{mark}: a preset picked");
        }
    }

    /// 2026-12-22: DLSS's frame generation where the card runs it, GDFG everywhere else, FSR's
    /// nowhere.
    #[test]
    fn the_frame_generator_is_dlss_or_gdfg_never_fsr() {
        for amd in [false, true] {
            for rtx in [false, true] {
                for has_dll in [false, true] {
                    assert_eq!(frame_generator(true, amd, rtx, has_dll).0, "dlss");
                    assert_eq!(frame_generator(false, amd, rtx, has_dll).0, "gdfg");
                }
            }
        }
        assert!(frame_generator(false, true, false, false).1.contains("AMD"));
    }

    /// 2026-12-22. An AMD card older than RDNA 2 is refused at Play by its
    /// name; RDNA 2 on, and names not known, play.
    #[test]
    fn an_amd_card_older_than_rdna_2_is_refused() {
        for name in ["AMD Radeon RX 5700 XT", "Radeon RX 580", "Radeon RX Vega 64", "AMD Radeon R9 390", "AMD Radeon HD 7970"] {
            assert!(amd_card_refusal(name).is_some_and(|why| why.to_string().contains(name)), "{name}");
        }
        for name in ["AMD Radeon RX 6800", "AMD Radeon RX 7900 XTX", "AMD Radeon RX 9070 XT", "AMD Radeon RX 6500 XT", "AMD Radeon(TM) Graphics", "AMD Radeon 780M", ""] {
            assert_eq!(amd_card_refusal(name), None, "{name}");
        }
        for maker in [Maker::NvidiaRtx, Maker::Other] {
            assert_eq!(amd_cannot_play(&Choices { maker, ..Choices::default() }), None, "{maker:?}");
        }
    }

    // (`cmac_on_an_amd_card_starts_as_cmacs_amd_package`, cmac's official
    // AMD release's switches, went with CMAC for AMD on 2026-12-11.)

    #[test]
    fn saves_are_copied_once_and_only_read() {
        let home = tempfile::tempdir().unwrap();
        let save = home.path().join("data").join("7952987A").join("saves").join("u").join("v1");
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("0"), b"progress").unwrap();
        let to = home.path().join("cmac").join("data");
        let c = Choices::default();
        // A fresh game is one without them.
        assert!(seed_saves(&Choices { fresh_game: true, ..Choices::default() }, home.path(), &to).unwrap().is_empty() && !to.exists());
        let done = seed_saves(&c, home.path(), &to).unwrap();
        assert_eq!(done, ["7952987A saves: 1 files"]);
        assert_eq!(std::fs::read(to.join("7952987A").join("saves").join("u").join("v1").join("0")).unwrap(), b"progress");
        // Cmac's own now: not copied over again.
        std::fs::write(to.join("7952987A").join("saves").join("u").join("v1").join("0"), b"cmac's").unwrap();
        assert!(seed_saves(&c, home.path(), &to).unwrap().is_empty());
        assert_eq!(std::fs::read(save.join("0")).unwrap(), b"progress");
    }

    /// Mudskipper's saves (`a`) and storage (`b`) in a home of their own, and cmac's data folder.
    fn old_saves() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let home = tempfile::tempdir().unwrap();
        let title = home.path().join("data").join("7952987A");
        for (part, file) in [("saves", "a"), ("storage", "b")] {
            std::fs::create_dir_all(title.join(part)).unwrap();
            std::fs::write(title.join(part).join(file), b"progress").unwrap();
        }
        let to = home.path().join("cmac").join("data");
        std::fs::create_dir_all(&to).unwrap();
        (home, title, to)
    }

    fn hold(file: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt as _;
        std::fs::File::options().read(true).share_mode(0).open(file).unwrap()
    }

    /// A copy that stops half-way, by a fault or with the launcher, is no copy: it is made anew.
    #[test]
    fn half_copied_saves_are_copied_again() {
        let (home, title, to) = old_saves();
        let c = Choices::default();
        let held = hold(&title.join("storage").join("b"));
        assert!(seed_saves(&c, home.path(), &to).is_err());
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 0, "nothing that counts as cmac's");
        drop(held);
        // What a launcher that was stopped in the middle left.
        std::fs::create_dir_all(to.join("7952987A.new").join("saves")).unwrap();
        std::fs::write(to.join("7952987A.new").join("saves").join("stale"), b"half").unwrap();
        assert_eq!(seed_saves(&c, home.path(), &to).unwrap(), ["7952987A saves: 1 files", "7952987A storage: 1 files"]);
        assert_eq!(std::fs::read(to.join("7952987A").join("storage").join("b")).unwrap(), b"progress");
        assert!(!to.join("7952987A").join("saves").join("stale").exists() && !to.join("7952987A.new").exists());
        assert!(!to.with_file_name(NOT_COPIED).exists());
    }

    /// 2026-12-31: a copy that fails stops the first start with the reason, not the ones after it,
    /// and is made at the first start it can be, into the folder the game made meanwhile too.
    #[test]
    fn saves_that_were_not_copied_are_tried_again_at_each_start() {
        let (home, title, to) = old_saves();
        let c = Choices::default();
        let own = to.join("7952987A");
        let held = hold(&title.join("saves").join("a"));
        let why = seed_saves(&c, home.path(), &to).unwrap_err();
        let refused = why.downcast_ref::<super::super::Refused>().unwrap();
        assert!(refused.key == "launcher.pop.failed.play.copy" && refused.with.starts_with("7952987A: "), "{refused:?}");
        // The second start goes on, and the game makes its folder with files of its own but no save.
        let done = seed_saves(&c, home.path(), &to).unwrap();
        assert!(done.len() == 1 && done[0].contains("not copied"), "{done:?}");
        assert!(!own.exists());
        std::fs::create_dir_all(own.join("saves").join("u")).unwrap();
        std::fs::create_dir_all(own.join("storage")).unwrap();
        std::fs::write(own.join("storage").join("b"), b"the game's").unwrap();
        std::fs::write(own.join("settings.ini"), b"vsync = on").unwrap();
        assert!(seed_saves(&c, home.path(), &to).unwrap()[0].contains("not copied"));
        drop(held);
        assert_eq!(seed_saves(&c, home.path(), &to).unwrap(), ["7952987A saves: 1 files"]);
        assert_eq!(std::fs::read(own.join("saves").join("a")).unwrap(), b"progress");
        assert_eq!(std::fs::read(own.join("storage").join("b")).unwrap(), b"the game's");
        assert_eq!(std::fs::read(own.join("settings.ini")).unwrap(), b"vsync = on");
        assert_eq!(std::fs::read(title.join("saves").join("a")).unwrap(), b"progress", "only read");
        // Done: nothing is looked at again.
        assert!(!to.with_file_name(NOT_COPIED).exists() && !to.join("7952987A.new").exists());
        assert!(seed_saves(&c, home.path(), &to).unwrap().is_empty());
    }

    /// 2026-12-31: a save the game has made since the copy failed stays, and nothing is copied
    /// over or beside it, then or later.
    #[test]
    fn saves_made_since_a_failed_copy_are_never_written_over() {
        let (home, title, to) = old_saves();
        let c = Choices::default();
        let held = hold(&title.join("saves").join("a"));
        assert!(seed_saves(&c, home.path(), &to).is_err());
        drop(held);
        let own = to.join("7952987A").join("saves").join("u");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("a"), b"the game's").unwrap();
        let done = seed_saves(&c, home.path(), &to).unwrap();
        assert!(done.len() == 1 && done[0].contains("saves of its own"), "{done:?}");
        assert_eq!(std::fs::read(own.join("a")).unwrap(), b"the game's");
        assert!(!to.join("7952987A").join("saves").join("a").exists() && !to.join("7952987A").join("storage").exists());
        assert_eq!(std::fs::read(title.join("saves").join("a")).unwrap(), b"progress");
        assert!(!to.with_file_name(NOT_COPIED).exists());
        std::fs::remove_dir_all(to.join("7952987A").join("saves")).unwrap();
        assert!(seed_saves(&c, home.path(), &to).unwrap().is_empty());
    }

    /// 2026-12-23, the learning plan's A5 7.4: on another card than AMD's with nothing chosen,
    /// Play hands no learning switch and no learning row (the engine's own hold keeps every part
    /// off, as the release before); a row turned on is handed; "Adaptive Engine" turned off by
    /// hand writes every learning switch as `0`, over a row; turned on there it is the card's all.
    #[test]
    fn the_learning_parts_reach_the_engine_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let shaders = dir.path().join("cmac-engine").join("0123456789abcdef").join("shader-replace");
        let cmac = Cmac { exe: shaders.with_file_name("cmac.exe"), shaders: shaders.clone() };
        let learning = ["CMAC_LIBRARY", "CMAC_LIBRARY_PREFETCH", "CMAC_TUNE", "CMAC_CONST_LEARN", "CMAC_LDS_AUTO_TRIM", "CMAC_NVIDIA_NEW_WORK", "CMAC_ADAPTIVE"];
        for maker in [Maker::NvidiaRtx, Maker::Other, Maker::Amd] {
            let c = Choices { maker, extra: String::new(), ..Choices::default() };
            let (env, said, menu) = cmac_env(&c, &cmac, dir.path(), &dir.path().join("fsr"));
            for k in learning {
                assert_eq!(env.get(k), None, "{maker:?}: {k}");
            }
            for key in test_build::LEARNING {
                assert!(menu.iter().filter(|m| m.key == key).all(|m| m.value.is_empty() && m.switch.is_empty()), "{maker:?}: {key}");
            }
            assert!(said.iter().any(|l| l.starts_with("learning: ")), "{maker:?}");
        }
        // (In a test the rows rest by no card: a row set to off is a choice, `test_build`.)
        let r = test_build::row("lds_auto_trim").unwrap();
        let chosen = Choices { maker: Maker::NvidiaRtx, extra: test_build::set("", r, 1), ..Choices::default() };
        let (env, _, menu) = cmac_env(&chosen, &cmac, dir.path(), &dir.path().join("fsr"));
        assert!(menu.iter().any(|m| m.key == "lds_auto_trim" && m.value == "0" && m.switch == "CMAC_LDS_AUTO_TRIM") || env.contains_key("CMAC_LDS_AUTO_TRIM"));
        let off = Choices { maker: Maker::Amd, extra: format!("{};{}", test_build::set_adaptive("", Some(Maker::Amd), false), "CMAC_TUNE=1"), ..Choices::default() };
        let (env, _, menu) = cmac_env(&off, &cmac, dir.path(), &dir.path().join("fsr"));
        assert_eq!(env.get("CMAC_ADAPTIVE").map(String::as_str), Some("0"));
        for k in test_build::LEARNING_SWITCHES {
            assert_eq!(env.get(k).map(String::as_str), Some("0"), "{k}: off wins over a typed one");
            assert!(!menu.iter().any(|m| m.switch == k), "{k}");
        }
        let on = Choices { maker: Maker::NvidiaRtx, extra: test_build::set_adaptive("", Some(Maker::NvidiaRtx), true), ..Choices::default() };
        let (env, ..) = cmac_env(&on, &cmac, dir.path(), &dir.path().join("fsr"));
        assert_eq!(env.get("CMAC_ADAPTIVE").map(String::as_str), Some("1"));
        assert_eq!(env.get("CMAC_LIBRARY"), None, "the engine turns them on by itself");
    }

    /// 2026-12-24, the console presets: the command line names the Series S for Potato and Low
    /// (and wherever it is chosen), the Series X for Medium, High and Ultra (over a Series S
    /// chosen in the in-game menu, F1), and no console in Custom or with a saved profile (F1's
    /// choice then stands), on every maker. The engine reads `series-x` (`cmac run --console`).
    #[test]
    fn the_console_presets_name_their_console_on_the_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let cmac = Cmac { exe: dir.path().join("cmac.exe"), shaders: dir.path().join("shaders") };
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let cases = [
                ("potato", true, Some("series-s")),
                ("low", true, Some("series-s")),
                ("medium", false, Some("series-x")),
                ("high", false, Some("series-x")),
                ("ultra", false, Some("series-x")),
                ("", false, None),
                ("", true, Some("series-s")),
            ];
            for (preset, series_s, named) in cases {
                let c = Choices { maker, series_s, preset, fsr: 6, framegen: true, framegen_times: 4, ..Choices::default() };
                let (env, _, _) = cmac_env(&c, &cmac, dir.path(), &dir.path().join("fsr"));
                let args: Vec<String> = command(&cmac, &c, dir.path(), dir.path(), &env).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
                let at = args.iter().position(|a| a == "--console");
                assert_eq!(at.map(|i| args[i + 1].as_str()), named, "{maker:?} {preset}: {args:?}");
                assert_eq!(args.iter().filter(|a| *a == "--console").count(), usize::from(named.is_some()), "{maker:?} {preset}: {args:?}");
            }
        }
    }

    /// 2026-12-24, Potato's 4x: an RTX 20 or 30 card makes no DLSS frame generation, so it is
    /// GDFG's there, DLL or not; an RTX 40 or 50 with the DLL is DLSS's. GDFG makes 4x; DLSS's
    /// makes what the card gives (4x on an RTX 50, 2x on an RTX 40), hence "up to 4x".
    #[test]
    fn an_rtx_20_or_30_card_generates_by_gdfg() {
        for name in ["NVIDIA GeForce RTX 2070 SUPER", "NVIDIA GeForce RTX 3080", "NVIDIA GeForce RTX 3060 Ti"] {
            assert!(!runs_dlss_g(name), "{name}");
            assert_eq!(frame_generator(runs_dlss_g(name), false, true, true).0, "gdfg", "{name}");
        }
        for name in ["NVIDIA GeForce RTX 4070", "NVIDIA GeForce RTX 5090"] {
            assert!(runs_dlss_g(name), "{name}");
            assert_eq!(frame_generator(runs_dlss_g(name), false, true, true).0, "dlss", "{name}");
            assert_eq!(frame_generator(false, false, true, false).0, "gdfg", "{name}: no DLL");
        }
        for maker in [Maker::Amd, Maker::NvidiaRtx, Maker::Other] {
            let c = Choices { maker, framegen: true, framegen_times: 4, ..Choices::default() };
            assert_eq!(frame_generation_word(c.framegen_times_in_effect()), "4x", "{maker:?}");
        }
    }
}
