//! NVIDIA: the game played by larp's engine in place of Mudskipper's (the
//! user's choice of 2026-12-05, after larp ran at 38 to 40 frames a second
//! on an NVIDIA card against Mudskipper's 25). Larp is CNF-Larp, GPL-3.0-or-
//! later like Mudskipper, built from its source in `nvidia/larp` (its own
//! workspace; see `nvidia/larp-port-notes.md`).
//!
//! On every card but an AMD one ([`Maker::plays_mudskipper`]; the user,
//! 2026-12-06: NVIDIA's, RTX or not, Intel's and any other). An AMD card
//! plays Mudskipper exactly as before: nothing here runs for it. Elsewhere
//! Mudskipper's own NVIDIA work stays the fallback:
//! - `MUD_NV_ENGINE=mudskipper` (in the environment or the launcher's own
//!   settings) plays Mudskipper;
//! - so does a PC where larp's program, its D3D12 runtime or its replacement
//!   shaders are not found, said so first in the run's output. The launcher
//!   carries them built in ([`pack`]), so only a launcher built without
//!   larp's release build falls back so.
//!
//! Larp is started as its own package starts it (`launch.ps1`: `run <game>
//! --execute -- -skipToIIS`), with the launcher's choices given as larp's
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

use super::choices::{Choices, Maker, OUTPUTS, PROFILE_SCALES};

/// What larp needs to start: its program, beside it `D3D12\D3D12Core.dll`
/// (the Agility SDK runtime its exports name, `nvidia/larp/apps/larp/src/
/// agility.rs`), and its replacement shaders' folder.
pub(super) struct Larp {
    exe: PathBuf,
    shaders: PathBuf,
}

/// Whether this run is larp's: any card but an AMD one
/// ([`Maker::plays_mudskipper`]), and not switched off.
pub(super) fn chosen(c: &Choices) -> bool {
    if c.maker.plays_mudskipper() {
        return false;
    }
    let named = c.settings(false).get("MUD_NV_ENGINE").cloned().or_else(|| std::env::var("MUD_NV_ENGINE").ok());
    !named.is_some_and(|v| v.trim().eq_ignore_ascii_case("mudskipper"))
}

mod pack;

/// Larp's files: `MUD_LARP_EXE`, else `larp\larp.exe` beside this program,
/// else the build tree's (`..\..\nvidia\larp\target\release\larp.exe` from
/// `target\release`), else the ones built into this program, unpacked under
/// `%LOCALAPPDATA%\mudskipper\larp-engine` ([`pack`]). Why not, where none
/// is complete.
pub(super) fn find(here: &Path) -> Result<Larp, String> {
    let mut looked = Vec::new();
    let named = std::env::var_os("MUD_LARP_EXE").filter(|v| !v.is_empty()).map(PathBuf::from);
    let beside = here.join("larp").join("larp.exe");
    let tree = here.join("..").join("..").join("nvidia").join("larp").join("target").join("release").join("larp.exe");
    for exe in named.into_iter().chain([beside, tree]) {
        match complete(exe) {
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
    Err(looked.join("; "))
}

impl Larp {
    /// Where its program and shaders are, in a line.
    pub(super) fn describe(&self) -> String {
        format!("{} (shaders: {})", self.exe.display(), self.shaders.display())
    }
}

/// Larp at `exe` with what it needs beside it; why not otherwise.
fn complete(exe: PathBuf) -> Result<Larp, String> {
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
    Ok(Larp { exe, shaders })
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

/// Larp's upscaler mode (its `upscaler_mode` values) for the launcher's
/// upscaler profile `fsr` (an index into `PROFILES`): Quality, Balanced,
/// Performance, Ultra Quality by name (larp's Ultra Quality renders at 0.77
/// of each side where the launcher's shows 0.75).
fn upscaler_mode(fsr: usize) -> &'static str {
    match fsr {
        1 => "quality",
        2 => "balanced",
        3 => "performance",
        _ => "ultra quality",
    }
}

/// One of the launcher's choices for larp's own settings file
/// (`settings.ini`, the F1 menu's): the file's key, the value (as the file
/// writes it) and the `LARP_*` switch for the same thing, used when there is
/// no file to write yet.
struct ForMenu {
    key: &'static str,
    value: String,
    switch: &'static str,
    /// The switch's value for the same choice.
    switch_value: String,
    why: &'static str,
}

/// Larp's switches for the launcher's choices `c`, what each came from (for
/// the run's output), and the choices the F1 menu can change in the game,
/// which go to larp's settings file ([`hand_to_menu`]) instead of fixing
/// them by a switch (a `LARP_*` variable wins over the file and greys the
/// menu's row out).
fn larp_env(c: &Choices, larp: &Larp, home: &Path, fsr: &Path) -> (BTreeMap<String, String>, Vec<String>, Vec<ForMenu>) {
    let mut env = BTreeMap::new();
    let mut said = Vec::new();
    let mut menu = Vec::new();
    let mut set = |k: &str, v: String, why: &str| {
        said.push(format!("{k}={v} ({why})"));
        env.insert(k.to_owned(), v);
    };
    let mut to_menu = |key: &'static str, value: &str, switch: &'static str, why: &'static str| {
        menu.push(ForMenu { key, value: value.to_owned(), switch, switch_value: value.to_owned(), why });
    };
    let own = home.join("larp");
    set("LARP_CACHE_DIR", own.join("cache").to_string_lossy().into_owned(), "larp's own cache");
    set("LARP_DATA_DIR", own.join("data").to_string_lossy().into_owned(), "larp's own saves, first copied from Mudskipper's");
    set("LARP_SHADER_REPLACE", larp.shaders.to_string_lossy().into_owned(), "larp's replacement shaders");
    set("LARP_FSR_PATH", fsr.to_string_lossy().into_owned(), "FidelityFX 2.4.0, the launcher's copy");
    // The frame cap chosen in the launcher, Uncapped by default where larp
    // plays (the user, 2026-12-06: no frame cap on NVIDIA, as an option);
    // LARP_FRAME_RATE in Extra still sets one.
    let (rate, why) = match c.cap.as_str() {
        "33.333" => ("30", "a cap of 30 fps chosen"),
        "25.000" => ("40", "a cap of 40 fps chosen"),
        "16.667" => ("60", "a cap of 60 fps chosen"),
        _ => ("none", "no frame cap"),
    };
    to_menu("frame_rate", rate, "LARP_FRAME_RATE", why);
    if let Some(&(size, _)) = OUTPUTS.get(c.output_in_effect()).filter(|o| !o.0.is_empty()) {
        to_menu("resolution", size, "LARP_RESOLUTION", "the output chosen");
    }
    let dlss = dlss_folder(c);
    // DLSS and its frame generation as a Series S too (2026-12-06, for 8 GB
    // cards: larp's guide runs them with its Series S mode; every profile
    // here renders below the output, which that mode needs).
    let upscales = c.fsr != 0;
    let by_dlss = upscales && c.uses_dlss() && dlss.is_some();
    if let Some(dir) = &dlss {
        set("LARP_DLSS_PATH", dir.to_string_lossy().into_owned(), "NVIDIA's DLSS models");
    }
    to_menu(
        "upscaler",
        if !upscales { "off" } else if by_dlss { "dlss" } else { "fsr" },
        "LARP_UPSCALER",
        if !upscales { "the game's own upscaler chosen" } else if by_dlss { "DLSS on an RTX card" } else { "FSR: no DLSS models found" },
    );
    if upscales {
        to_menu("upscaler_mode", upscaler_mode(c.fsr), "LARP_UPSCALER_SCALE", "the upscaler profile chosen");
    }
    // NVIDIA: DLSS frame generation, FSR's only where DLSS's model is not
    // there (the user's rule: DLSS-G on NVIDIA).
    let generates = c.framegen && upscales;
    to_menu(
        "frame_generation",
        if !generates { "off" } else if c.framegen_times >= 3 { "3x" } else { "2x" },
        "LARP_FRAME_GENERATION",
        "frame generation chosen",
    );
    if generates {
        let dlss_g = dlss.as_ref().is_some_and(|d| d.join("nvngx_dlssg.dll").is_file());
        to_menu(
            "frame_generator",
            if dlss_g { "dlss" } else { "fsr" },
            "LARP_FRAME_GENERATOR",
            if dlss_g { "DLSS frame generation" } else { "FSR's: no nvngx_dlssg.dll" },
        );
    }
    to_menu("reflex", "on", "LARP_REFLEX", "NVIDIA Reflex");
    // A card of under 10.5 GB (an RTX 4060 of 8 GB with an i7-13700KF and
    // 32 GB, 2026-12-06; the user: account for less card memory with
    // optimisations, not presets): ray tracing off unless chosen, so no
    // structures and no 512 MB pool of positions on the card (`LARP_RT=off`:
    // every ray misses). The title's streamed memory is lowered on the
    // command line ([`stream_budget`]).
    if let Some(mb) = small_card_mb().filter(|_| !c.ray_tracing) {
        set("LARP_RT", "off".to_owned(), &format!("ray tracing off on a card of {mb} MB (the Ray tracing choice turns it on)"));
    }
    // The upscaler mode's switch takes the render share itself.
    for m in menu.iter_mut().filter(|m| m.key == "upscaler_mode") {
        m.switch_value = format!("{:.3}", PROFILE_SCALES[c.fsr.min(PROFILE_SCALES.len() - 1)]);
    }
    for (k, v) in typed(&c.extra) {
        set(&k, v, "typed in the launcher");
    }
    // A switch typed in the launcher wins, as before.
    menu.retain(|m| !env.contains_key(m.switch));
    (env, said, menu)
}

/// The card the game runs on in MB when it has under 10.5 GB (10,752 MB,
/// the launcher's line for a small card), else `None`.
fn small_card_mb() -> Option<u64> {
    mudskipper_hle::maker::pc().card.as_ref().map(|&(_, _, bytes)| bytes >> 20).filter(|&mb| mb < 10_752)
}

/// The title's budget for streamed memory (texture levels, geometry) in MB
/// on a small card: 2,500, or 2,000 under 7.5 GB (larp's guide's figures
/// for 8 GB and smaller cards). The title drops texture levels to fit,
/// rather than the system moving what is over the card's budget to the
/// PC's memory, which made an RTX 4060 run at 3 fps (2026-12-06).
/// `MUD_LARP_STREAM_BUDGET=<MB>` in Extra sets another (0: the title's own).
fn stream_budget(c: &Choices) -> Option<u64> {
    let typed = c.settings(false).get("MUD_LARP_STREAM_BUDGET").cloned().or_else(|| std::env::var("MUD_LARP_STREAM_BUDGET").ok());
    if let Some(v) = typed {
        return v.trim().parse::<u64>().ok().filter(|&mb| mb > 0);
    }
    small_card_mb().map(|mb| if mb < 7_680 { 2_000 } else { 2_500 })
}

/// What the launcher last wrote into larp's settings files, in larp's own
/// folder (`key = value` lines).
const MENU_MARK: &str = "launcher-wrote-settings.txt";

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
    if files.is_empty() {
        for m in menu {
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
        for file in &files {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            if let Err(e) = std::fs::write(file, set_ini(&text, m.key, &m.value)) {
                said.push(format!("{} not written to {} ({e})", m.key, file.display()));
            }
        }
        said.push(format!("{} = {} ({}) written to larp's settings file", m.key, m.value, m.why));
        last.insert(m.key.to_owned(), m.value.clone());
    }
    let text: String = last.iter().map(|(k, v)| format!("{k} = {v}\r\n")).collect();
    if let Err(e) = std::fs::write(&mark, text) {
        said.push(format!("{} not written ({e})", mark.display()));
    }
    said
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
    let own = home.join("larp");
    std::fs::create_dir_all(own.join("cache"))?;
    std::fs::create_dir_all(own.join("data"))?;
    let seeded = seed_saves(c, home, &own.join("data"));
    let fsr = super::fidelityfx(home)?;
    let (mut env, said, menu) = larp_env(c, larp, home, &fsr);
    let handed = hand_to_menu(&own, &menu, &mut env);
    let mut out = std::fs::File::create(log_path)?;
    writeln!(out, "{}", super::window::found().line)?;
    writeln!(out, "engine         larp (NVIDIA RTX card): {}", larp.exe.display())?;
    writeln!(out, "               MUD_NV_ENGINE=mudskipper plays Mudskipper instead")?;
    for line in &said {
        writeln!(out, "larp switch    {line}")?;
    }
    for line in &handed {
        writeln!(out, "larp settings  {line}")?;
    }
    for line in &seeded {
        writeln!(out, "saves          copied from Mudskipper's for larp's first start: {line}")?;
    }
    if !preload(larp, c, game, &own, &env, &mut out, window)? {
        return Ok(super::CANCELLED_CODE);
    }
    super::window::status(window, "The game ...");
    let mut cmd = command(larp, c, game, &own, &env);
    cmd.stdout(out.try_clone()?).stderr(out);
    let mut child = cmd.spawn().with_context(|| format!("larp could not be started ({})", larp.exe.display()))?;
    super::window::hide(window);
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
    if let Some(mb) = stream_budget(c) {
        cmd.arg("--stream-budget").arg(mb.to_string());
    }
    cmd.args(["--", "-skipToIIS"]);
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

/// The mark of finished preload passes, in larp's pipeline cache: which
/// larp, which driver, and the size of the title's list then ([`Mark`]).
const PRELOAD_MARK: &str = "preloaded-by-launcher.txt";
/// Growth of the title's list (`created-pipelines.bin`, about 630 bytes a
/// pipeline) since the mark that asks for passes again: about a hundred
/// new pipelines, which compiled in play would keep ~10 GB.
const PRELOAD_GROWN: u64 = 64 * 1024;
/// Passes at most before play starts anyway.
const PRELOAD_PASSES: u32 = 24;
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
        return Ok(true);
    }
    let pipelines = own.join("cache").join("pipelines");
    std::fs::create_dir_all(&pipelines)?;
    let listed = || std::fs::metadata(pipelines.join("created-pipelines.bin")).map_or(0, |m| m.len());
    let mark_path = pipelines.join(PRELOAD_MARK);
    let now = Mark::now(larp, listed());
    if std::fs::read_to_string(&mark_path).ok().and_then(|t| Mark::parse(&t)).is_some_and(|done| done.covers(&now)) {
        writeln!(out, "preload        made before for this larp and driver: none to make")?;
        return Ok(true);
    }
    let ceiling = commit_ceiling();
    writeln!(
        out,
        "preload        larp's pipelines made in passes, each ended {} GB below the commit limit ({} GB)",
        PRELOAD_ROOM >> 30,
        ceiling >> 30
    )?;
    let log = std::fs::File::create(own.join("preload.log"))?;
    let mut idle = 0;
    for pass in 1..=PRELOAD_PASSES {
        let before = files_under(&pipelines.join("blobs"));
        let began = std::time::Instant::now();
        super::window::status(
            window,
            &format!("Making larp's shader pipelines before play, pass {pass} (once; the game's window opens and closes) ..."),
        );
        let mut cmd = command(larp, c, game, own, env);
        cmd.env("LARP_PRELOAD", "1").stdout(log.try_clone()?).stderr(log.try_clone()?);
        let mut child = cmd.spawn().with_context(|| format!("larp could not be started ({})", larp.exe.display()))?;
        let mut stopped_at = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if super::CANCELLED.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                writeln!(out, "preload        pass {pass}: cancelled")?;
                return Ok(false);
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
        let made = files_under(&pipelines.join("blobs")).saturating_sub(before);
        let done = status.is_some_and(|s| s.success());
        let how = match (done, stopped_at, status) {
            (true, ..) => "every listed pipeline made".to_owned(),
            (_, Some(used), _) => format!("ended at {} GB of commit", used >> 30),
            (_, _, Some(status)) => format!("larp left by itself ({status})"),
            _ => String::new(),
        };
        writeln!(out, "preload        pass {pass}: {made} pipelines made in {:.0} s; {how}", began.elapsed().as_secs_f64())?;
        if done {
            std::fs::write(&mark_path, Mark::now(larp, listed()).text())?;
            return Ok(true);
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

/// What finished preload passes were for: larp's program and NVIDIA's
/// driver (size and time of `larp.exe` and of `nvapi64.dll`, which a driver
/// install replaces; a new driver refuses the old blobs) and the list's size.
#[derive(Debug, PartialEq)]
struct Mark {
    larp: (u64, u64),
    driver: (u64, u64),
    listed: u64,
}

impl Mark {
    fn now(larp: &Larp, listed: u64) -> Mark {
        let stamp = |path: &Path| {
            std::fs::metadata(path).map_or((0, 0), |m| {
                let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                (m.len(), at)
            })
        };
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        Mark { larp: stamp(&larp.exe), driver: stamp(&system.join("System32").join("nvapi64.dll")), listed }
    }

    fn text(&self) -> String {
        format!(
            "larp {} {}\ndriver {} {}\nlisted {}\n",
            self.larp.0, self.larp.1, self.driver.0, self.driver.1, self.listed
        )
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
        Some(Mark { larp: pair("larp")?, driver: pair("driver")?, listed: *fields.get("listed")?.first()? })
    }

    /// Whether passes finished as this mark says leave none to make `now`.
    fn covers(&self, now: &Mark) -> bool {
        self.larp == now.larp && self.driver == now.driver && now.listed <= self.listed + PRELOAD_GROWN
    }
}

/// The files under `dir`, in its folders too (larp's blobs).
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
        return 0;
    }
    buffer.truncate(size as usize / 2);
    let Some(page_mb) = page_files_most(&String::from_utf16_lossy(&buffer)) else { return 0 };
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
    tracing::warn!(why, "NVIDIA: larp's engine not found, Mudskipper plays (MUD_LARP_EXE names larp.exe)");
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_launcher_writes_a_setting_only_when_its_own_choice_changes() {
        let own = std::env::temp_dir().join(format!("mud-larp-menu-{}", std::process::id()));
        let file = own.join("data").join("7952987A").join("settings.ini");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[picture]\r\nupscaler_mode = default\r\n").unwrap();
        let pick = |v: &str| vec![ForMenu { key: "upscaler_mode", value: v.to_owned(), switch: "LARP_UPSCALER_SCALE", switch_value: "0.667".to_owned(), why: "test" }];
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
    fn page_files_at_their_largest() {
        assert_eq!(page_files_most("c:\\pagefile.sys 81920 131072\0\0"), Some(131_072));
        assert_eq!(page_files_most("c:\\pagefile.sys 81920 131072\0d:\\pagefile.sys 1024 65536\0"), Some(196_608));
        assert_eq!(page_files_most("?:\\pagefile.sys\0"), None, "the system sizes it");
        assert_eq!(page_files_most("c:\\pagefile.sys 0 0\0"), None, "the system sizes it");
        assert_eq!(page_files_most("c:\\pagefile.sys\0"), None);
        assert_eq!(page_files_most(""), Some(0), "no page file");
    }

    #[test]
    fn a_preload_mark_covers_the_same_larp_driver_and_list() {
        let done = Mark { larp: (16_134_144, 1_765_000_000), driver: (9_000_000, 1_760_000_000), listed: 38_380_959 };
        assert_eq!(Mark::parse(&done.text()), Some(Mark { ..done }));
        assert!(done.covers(&Mark { listed: 38_380_959 + 1_000, ..done }), "a few new pipelines");
        assert!(!done.covers(&Mark { listed: 38_380_959 + PRELOAD_GROWN + 1, ..done }), "a hundred or more");
        assert!(!done.covers(&Mark { larp: (16_134_144, 1_765_000_999), ..done }), "another larp");
        assert!(!done.covers(&Mark { driver: (9_100_000, 1_766_000_000), ..done }), "another driver");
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
