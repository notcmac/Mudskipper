//! The Runtimes page's list: what each engine and card needs beside or inside
//! `mudskipper.exe` on this PC, and whether it is there (2026-12-10, the
//! launcher rework; the user: "add the runtimes tab before console, add the
//! ones that we need for each thing, make it cleaner than vodkas that looks
//! messy"; the page is called Components where a player sees it, the user's
//! later word). The layout idea is vodka's Runtimes page (skuza-oss/vodka,
//! GPL-3.0-or-later, `launcher/src-tauri/src/runtimes.rs`); nothing of its
//! downloads, its mod loader or its frame-generation unlocker is here.
//!
//! What is on the list was read from the two engines' code:
//!
//! - **The engine.** Cmac's (`cmac.exe` and its replacement shaders, packed
//!   in this program by `build.rs`, else a `cmac` folder beside it:
//!   `launcher::cmac::find`), or Mudskipper's own, which is this program.
//! - **Direct3D 12 Agility SDK.** Cmac will not start without
//!   `D3D12\D3D12Core.dll` beside it (`cmac::complete`; it rides in cmac's
//!   pack). Mudskipper's engine asks for release 1.621 only on Windows 10
//!   (`crate::agility`, `MUD_AGILITY`), from an `agility` folder the player
//!   fills.
//! - **NVIDIA DLSS** (`nvngx_dlss.dll`) and **DLSS frame generation**
//!   (`nvngx_dlssg.dll`, RTX 40 and 50 cards) on an NVIDIA RTX card: cmac
//!   calls NGX in the driver and needs only these two models in the DLSS
//!   folder (`cmac-gpu` `dlss.rs`, `dlssfg.rs`); without them FSR does the
//!   work. Streamline's `sl.*.dll` are loaded only where a switch asks
//!   (`CMAC_FG_BACKEND=streamline`, or Mudskipper's engine on an NVIDIA
//!   card with `MUD_NV_NGX=0`), so they have no row.
//! - **AMD FidelityFX** (FSR 4 and 3.1 and FSR frame generation) on every
//!   card: a run does not start without its folder (`launcher::fidelityfx`),
//!   and it is the upscaler of every card but an RTX one. Packed in this
//!   program.
//! - **AMD ray tracing shaders** on an AMD card (2026-12-14): host ray
//!   tracing's replacement shaders, packed in this program
//!   (`build.rs`'s `rt_pack`) or a `shader-replace` folder beside it; a row
//!   only where neither has them, as ray tracing then stays off.
//! - **SDL3** where cmac plays: PlayStation controllers (`cmac-hle`
//!   `gameinput/sdl.rs`); without it XInput's pads still work. In cmac's pack.
//! - **NVIDIA Reflex** and **AMD Anti-Lag 2** come from the card's driver
//!   (`nvapi64.dll`, `amdxc64.dll`): nothing to add, shown so each card sees
//!   its own.
//! - **Microsoft Visual C++ runtime** in Windows: both engines bind the
//!   game's own imports of it to System32's (`*-hle` `host.rs`), and AMD's
//!   and NVIDIA's files import `msvcp140.dll`, `vcruntime140.dll` and
//!   `vcruntime140_1.dll`.
//!
//! Not on the list, as nothing loads them: DirectStorage (both engines
//! answer the game's storage calls themselves), `dxil.dll` (a developer's
//! check), Aftermath and PIX (diagnostics).
//!
//! Nothing is downloaded here. Since 2026-12-18 (the launcher revamp) its
//! page is folded into Ready Check, whose Components card
//! (`super::addons`) verifies, installs and removes vodka 0.7.7's
//! components; this look still colours the bottom bar's chips.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(test)]
use mudskipper_core::i18n::{format as tf, text as t};
use windows_sys::Win32::Foundation::HWND;

use super::choices::{Choices, Maker};
use super::health::Summary;

const DLSS: &str = "nvngx_dlss.dll";
const DLSS_G: &str = "nvngx_dlssg.dll";
/// AMD's three files: cmac loads the loader, which takes the two beside it
/// (`cmac-gpu` `ffx.rs`); Mudskipper's engine loads those two itself.
const FSR: [&str; 3] =
    ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"];
/// The FidelityFX SDK release packed in this program (`build.rs`'s `fsr_pack`).
const FSR_RELEASE: &str = "2.4.0";
const CORE: &str = "D3D12Core.dll";
const SDL: &str = "SDL3.dll";
/// The Visual C++ runtime's files the engines and AMD's and NVIDIA's files use.
const VC: [&str; 3] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

/// A row of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    /// Cmac's engine: `cmac.exe` and its replacement shaders.
    Cmac,
    /// Mudskipper's own engine: this program.
    Mudskipper,
    /// Microsoft's Direct3D 12 Agility SDK runtime (`D3D12Core.dll`).
    Agility,
    /// NVIDIA's DLSS model.
    Dlss,
    /// NVIDIA's DLSS frame generation model.
    DlssFrameGen,
    /// AMD's FidelityFX files: FSR and its frame generation.
    FidelityFx,
    /// SDL3, cmac's controllers.
    Sdl,
    /// NVIDIA Reflex, in the card's driver.
    Reflex,
    /// AMD Anti-Lag 2, in the card's driver.
    AntiLag,
    /// Microsoft's Visual C++ runtime, in Windows.
    VcRuntime,
    /// Host ray tracing's replacement shaders on an AMD card (2026-12-14).
    RtShaders,
}

impl Id {
    /// Its name: a product's own, or ours in the display language (the
    /// tests'; the page that showed it is folded into Ready Check).
    #[cfg(test)]
    pub(super) fn name(self) -> &'static str {
        match self {
            Id::Cmac => t("launcher.runtimes.name.cmac"),
            Id::Mudskipper => t("launcher.runtimes.name.mudskipper"),
            Id::Agility => "Direct3D 12 Agility SDK",
            Id::Dlss => "NVIDIA DLSS",
            Id::DlssFrameGen => "NVIDIA DLSS Frame Generation",
            Id::FidelityFx => "AMD FidelityFX",
            Id::Sdl => "SDL3",
            Id::Reflex => "NVIDIA Reflex",
            Id::AntiLag => "AMD Anti-Lag 2",
            Id::VcRuntime => t("launcher.runtimes.name.vc"),
            Id::RtShaders => t("launcher.runtimes.name.rt"),
        }
    }
}

/// A row's state, as its chip says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// Its files are there.
    Ready,
    /// Not there, and the game wants it.
    Missing,
    /// Packed in this program: nothing to do.
    BuiltIn,
    /// Not there, and the game plays well without it.
    Optional,
}

/// How much a run wants an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Need {
    /// A run does not start, or will very likely break, without it.
    Required,
    /// The game plays without it, worse (FSR in DLSS's place).
    Recommended,
    /// The game plays well without it.
    Optional,
}

/// A row's colour: green, grey, amber or red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Good,
    Quiet,
    Recommended,
    Problem,
}

/// Where an item is. (Since 2026-12-18 only the tests read where: the page
/// that showed it is folded into Ready Check, whose Components card has its
/// own look, `super::addons`.)
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) enum Place {
    /// Packed in this program.
    Inside,
    /// In this folder.
    Folder(PathBuf),
    /// Not there: it goes in this folder.
    GoesIn(PathBuf),
    /// Part of the card's driver.
    Driver,
    /// Part of Windows (System32).
    Windows,
}

/// One row of the list. (Its tag, place, folder and "Add files" are read by
/// the tests alone since 2026-12-18, as [`Place`].)
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct Item {
    pub(super) id: Id,
    /// Read from its file, where it has one ("310.9.16").
    pub(super) version: Option<String>,
    /// The catalog key of what it is for, in a few words.
    tag: &'static str,
    pub(super) state: State,
    pub(super) need: Need,
    pub(super) place: Place,
    /// Its files that are not there (shown only then).
    pub(super) missing: Vec<&'static str>,
    /// The catalog key of what the game does without it and what to do, and
    /// what goes into its `{0}`.
    why: (&'static str, String),
    /// "Add files..." was offered (the folded page's).
    pub(super) add: bool,
    /// Its own folder, where it has one.
    pub(super) folder: Option<PathBuf>,
}

impl Item {
    /// Its name with its version ("NVIDIA DLSS 310.9.16").
    #[cfg(test)]
    pub(super) fn title(&self) -> String {
        match &self.version {
            Some(version) => format!("{} {version}", self.id.name()),
            None => self.id.name().to_owned(),
        }
    }

    /// For a row that is not ready: the files missing and, in a plain
    /// sentence, what the game does without them and what to do. `None` for
    /// a ready one (the page stays clean).
    #[cfg(test)]
    pub(super) fn detail(&self) -> Option<String> {
        if matches!(self.state, State::Ready | State::BuiltIn) {
            return None;
        }
        let why = tf(self.why.0, &[&self.why.1]);
        if self.missing.is_empty() {
            return Some(why);
        }
        Some(format!("{} {why}", tf("launcher.runtimes.detail.missing", &[&self.missing.join(", ")])))
    }

    /// Its colour.
    pub(super) fn level(&self) -> Level {
        match (self.state, self.need) {
            (State::Ready | State::BuiltIn, _) => Level::Good,
            (State::Optional, _) | (State::Missing, Need::Optional) => Level::Quiet,
            (State::Missing, Need::Required) => Level::Problem,
            (State::Missing, Need::Recommended) => Level::Recommended,
        }
    }
}


/// What a look found of one item.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct Found {
    /// Packed in this program.
    inside: bool,
    /// All its files are there (also where it is inside).
    there: bool,
    version: Option<String>,
    /// The folder it is in, or goes in.
    folder: Option<PathBuf>,
    /// Its files that are not there.
    missing: Vec<&'static str>,
}

/// What a look found on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Facts {
    maker: Maker,
    /// Cmac's engine is chosen for the next run (`cmac::chosen`).
    cmac: bool,
    /// DLSS is chosen on an RTX card (`Choices::uses_dlss`).
    dlss_chosen: bool,
    /// The card runs DLSS frame generation (`cmac::runs_dlss_g`).
    card_runs_dlss_g: bool,
    /// Cmac's engine, where chosen.
    engine: Found,
    /// The Agility SDK's runtime: cmac's beside it, or the one Mudskipper's
    /// engine takes.
    agility: Found,
    /// Mudskipper's engine asks for the Agility SDK's runtime
    /// (`MUD_AGILITY`): `Some(true)` by itself, as on Windows 10, where the
    /// game needs it; `Some(false)` by the switch set by hand.
    agility_asked: Option<bool>,
    dlss: Found,
    dlss_g: Found,
    fsr: Found,
    sdl: Found,
    /// The card driver's library Reflex or Anti-Lag 2 is asked from.
    driver: Found,
    vc: Found,
    /// Host ray tracing's replacement shaders (2026-12-14): packed in this
    /// program, or a `shader-replace` folder beside it.
    rt: Found,
}

/// The rows for what a look found: only what this card and engine use, the
/// engine first.
fn build(f: &Facts) -> Vec<Item> {
    let (rtx, amd) = (f.maker == Maker::NvidiaRtx, f.maker == Maker::Amd);
    // Cmac plays where it is chosen and found; Mudskipper's engine plays
    // otherwise, also in cmac's place (`launcher::one`).
    let cmac_plays = f.cmac && f.engine.there;
    let row = |id: Id, found: &Found, need: Need, tag: &'static str, why: &'static str| {
        let state = match (found.inside, found.there, need) {
            (true, ..) => State::BuiltIn,
            (_, true, _) => State::Ready,
            (.., Need::Optional) => State::Optional,
            _ => State::Missing,
        };
        let place = match (&found.folder, state) {
            (_, State::BuiltIn) => Place::Inside,
            (Some(dir), State::Ready) => Place::Folder(dir.clone()),
            (Some(dir), _) => Place::GoesIn(dir.clone()),
            (None, _) => Place::Inside,
        };
        Item {
            id,
            version: found.version.clone(),
            tag,
            state,
            need,
            place,
            missing: found.missing.clone(),
            why: (why, String::new()),
            add: false,
            folder: found.folder.clone().filter(|dir| dir.is_dir()),
        }
    };
    let mut items = Vec::new();
    if f.cmac {
        items.push(row(Id::Cmac, &f.engine, Need::Required, "launcher.runtimes.use.engine", "launcher.runtimes.why.engine"));
    } else {
        let own = Found { inside: true, there: true, version: Some(env!("CARGO_PKG_VERSION").to_owned()), ..Found::default() };
        items.push(row(Id::Mudskipper, &own, Need::Required, "launcher.runtimes.use.engine", "launcher.runtimes.why.engine"));
    }
    if cmac_plays {
        items.push(row(Id::Agility, &f.agility, Need::Required, "launcher.runtimes.use.direct3d", "launcher.runtimes.why.agility"));
    } else if let Some(by_itself) = f.agility_asked {
        let need = if by_itself { Need::Required } else { Need::Recommended };
        // A file of another release is there: said so in place of "missing".
        // Else why it is wanted: Windows 10 needs it, or the switch asks.
        let why = match (f.agility.missing.is_empty(), by_itself) {
            (true, _) => "launcher.runtimes.why.agility_version",
            (false, true) => "launcher.runtimes.why.agility",
            (false, false) => "launcher.runtimes.why.agility_asked",
        };
        let mut item = row(Id::Agility, &f.agility, need, "launcher.runtimes.use.direct3d", why);
        item.why.1 = format!("1.{}", crate::agility::SDK_VERSION);
        item.add = item.state == State::Missing;
        items.push(item);
    }
    if rtx {
        // FSR upscales and makes the frames where the files are not there
        // (`cmac::cmac_env`): worth fixing where DLSS is chosen, no more.
        let need = if f.dlss_chosen { Need::Recommended } else { Need::Optional };
        let mut item = row(Id::Dlss, &f.dlss, need, "launcher.runtimes.use.upscaling", "launcher.runtimes.why.dlss");
        item.add = !f.dlss.there;
        items.push(item);
        if f.card_runs_dlss_g {
            let mut item = row(Id::DlssFrameGen, &f.dlss_g, need, "launcher.runtimes.use.framegen", "launcher.runtimes.why.dlss_fg");
            item.add = !f.dlss_g.there;
            items.push(item);
        }
    }
    // On an RTX card FSR stands behind DLSS; on every other it is the upscaler.
    let fsr_tag = if rtx { "launcher.runtimes.use.fsr_backup" } else { "launcher.runtimes.use.fsr" };
    items.push(row(Id::FidelityFx, &f.fsr, Need::Required, fsr_tag, "launcher.runtimes.why.fsr"));
    // Host ray tracing's replacement shaders on an AMD card (2026-12-14): a
    // row only where this exe carries none and no folder beside it has them
    // (release 1.5.4 shipped so), as ray tracing then stays off on the card.
    if amd && !cmac_plays && !f.rt.there {
        items.push(row(Id::RtShaders, &f.rt, Need::Recommended, "launcher.runtimes.use.ray_tracing", "launcher.runtimes.why.rt"));
    }
    if cmac_plays {
        items.push(row(Id::Sdl, &f.sdl, Need::Optional, "launcher.runtimes.use.controllers", "launcher.runtimes.why.sdl"));
    }
    if rtx || amd {
        let id = if rtx { Id::Reflex } else { Id::AntiLag };
        let mut item = row(id, &f.driver, Need::Optional, "launcher.runtimes.use.latency", "launcher.runtimes.why.driver");
        (item.place, item.folder) = (Place::Driver, None);
        // (A driver's file name tells a player nothing: the row says to
        // install the driver.)
        item.missing.clear();
        items.push(item);
    }
    let mut item = row(Id::VcRuntime, &f.vc, Need::Required, "launcher.runtimes.use.windows", "launcher.runtimes.why.vc");
    (item.place, item.folder) = (Place::Windows, None);
    items.push(item);
    items
}

/// A page's items in short: a missing needed one is a problem, a missing one
/// the game plays worse without is "recommended", an optional one nothing.
fn count(items: &[Item]) -> Summary {
    let of = |level: Level| items.iter().filter(|i| i.level() == level).count() as u32;
    Summary { known: true, problems: of(Level::Problem), recommended: of(Level::Recommended) }
}

/// The file version in a program file's bytes (a DLL's version resource):
/// its `VS_FIXEDFILEINFO`, found by its signature with the structure version
/// 1.0 behind it. As cmac reads `nvngx_dlssg.dll`'s (`cmac-gpu` `dlssfg.rs`
/// `file_version`: the signature alone is also in some files' code).
fn file_version(bytes: &[u8]) -> Option<[u16; 4]> {
    let start = [0xFEEF_04BD_u32.to_le_bytes(), 0x0001_0000_u32.to_le_bytes()].concat();
    let at = memchr::memmem::find(bytes, &start)?;
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (most, least) = (u32_at(at + 8)?, u32_at(at + 12)?);
    Some([(most >> 16) as u16, most as u16, (least >> 16) as u16, least as u16])
}

/// A file version as the page shows it: its first `parts` numbers, without
/// zeros at the end past the second ("310.9.16", "14.51").
fn dotted(version: [u16; 4], parts: usize) -> String {
    let mut shown = &version[..parts.clamp(2, 4)];
    while shown.len() > 2 && shown.last() == Some(&0) {
        shown = &shown[..shown.len() - 1];
    }
    shown.iter().map(u16::to_string).collect::<Vec<_>>().join(".")
}

/// The file version of the program file at `path`: looked for in its last
/// megabytes, where the resources are, then in all of it (not the whole of
/// a 60 MB model at every look).
fn version_of(path: &Path) -> Option<[u16; 4]> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    const TAIL: u64 = 4 << 20;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut bytes = Vec::new();
    if len > TAIL {
        file.seek(SeekFrom::Start(len - TAIL)).ok()?;
        file.read_to_end(&mut bytes).ok()?;
        if let Some(version) = file_version(&bytes) {
            return Some(version);
        }
        // (No pack of ours holds a file near this size.)
        if len > 512 << 20 {
            return None;
        }
        file.seek(SeekFrom::Start(0)).ok()?;
        bytes.clear();
    }
    file.read_to_end(&mut bytes).ok()?;
    file_version(&bytes)
}

/// `files` in `dir`: there or missing, with the first one's version.
fn in_folder(dir: &Path, files: &[&'static str], parts: usize) -> Found {
    let missing: Vec<&'static str> = files.iter().copied().filter(|f| !dir.join(f).is_file()).collect();
    Found {
        inside: false,
        there: missing.is_empty(),
        version: files.first().and_then(|f| version_of(&dir.join(f))).map(|v| dotted(v, parts)),
        folder: Some(dir.to_path_buf()),
        missing,
    }
}

/// The folder of cmac at `exe` where it has what it needs beside it, as
/// `cmac::complete` asks: its Agility runtime and its replacement shaders.
fn cmac_folder(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent().filter(|_| exe.is_file())?;
    let shaders = [dir.join("shader-replace"), dir.join("..").join("shader-replace"), dir.join("..").join("..").join("shader-replace")];
    (dir.join("D3D12").join(CORE).is_file() && shaders.iter().any(|s| s.is_dir())).then(|| dir.to_path_buf())
}

/// Cmac's engine as `cmac::find` looks for it, without unpacking anything
/// (a run may be unpacking beside this look): the one `MUD_CMAC_EXE` names,
/// the one packed in this program (`carried`, and its folder once
/// unpacked), a `cmac` folder beside the program, the build tree's.
fn cmac_found(here: &Path, named: Option<&Path>, carried: (bool, Option<PathBuf>)) -> Found {
    let there = |dir: PathBuf| Found { there: true, folder: Some(dir), ..Found::default() };
    if let Some(dir) = named.and_then(cmac_folder) {
        return there(dir);
    }
    if carried.0 {
        let version = Some(env!("CARGO_PKG_VERSION").to_owned());
        return Found { inside: true, there: true, version, folder: carried.1, missing: Vec::new() };
    }
    let beside = here.join("cmac");
    let tree = here.join("..").join("..").join("nvidia").join("cmac").join("target").join("release");
    match [beside.clone(), tree].iter().find_map(|dir| cmac_folder(&dir.join("cmac.exe"))) {
        Some(dir) => there(dir),
        None => Found { folder: Some(beside), missing: vec!["cmac.exe"], ..Found::default() },
    }
}

/// One of cmac's own files beside it (`D3D12\D3D12Core.dll`, `SDL3.dll`):
/// inside where cmac is, else as its folder has it.
fn beside_cmac(engine: &Found, file: &'static str, under: &str) -> Found {
    let dir = engine.folder.as_ref().map(|dir| if under.is_empty() { dir.clone() } else { dir.join(under) });
    let mut found = dir.as_deref().map(|dir| in_folder(dir, &[file], 3)).unwrap_or_default();
    if engine.inside {
        // Cmac's pack always holds both (`build.rs`'s `cmac_pack`).
        (found.inside, found.there, found.missing) = (true, true, Vec::new());
    }
    found
}

/// The Agility SDK's runtime Mudskipper's engine takes next to the program
/// (`crate::agility::source`): there where it is release `wanted`, as the
/// engine checks it.
fn agility_found(here: &Path, wanted: u32) -> Found {
    let dll = crate::agility::source(here);
    let dir = dll.parent().unwrap_or(here);
    let mut found = in_folder(dir, &[CORE], 3);
    found.there = crate::agility::version_of(&dll) == Some(wanted);
    found
}

/// AMD's FidelityFX files as `launcher::fidelityfx` takes them: the folder
/// `MUD_FIDELITYFX_DIR` names, a `fidelityfx` folder beside the program
/// with the upscaler in it, else the ones packed in this program.
fn fsr_found(here: &Path, named: Option<&Path>, carried: (bool, Option<PathBuf>)) -> Found {
    let beside = here.join("fidelityfx");
    if let Some(dir) = named.or(beside.join(FSR[1]).is_file().then_some(beside.as_path())) {
        return Found { version: None, ..in_folder(dir, &FSR, 3) };
    }
    if carried.0 {
        return Found { inside: true, there: true, version: Some(FSR_RELEASE.to_owned()), folder: carried.1, missing: Vec::new() };
    }
    Found { version: None, ..in_folder(&beside, &FSR, 3) }
}

/// Host ray tracing's replacement shaders as a run looks for them
/// (`mudskipper_gpu::rt::replace::found_in`, 2026-12-14): a `shader-replace`
/// folder beside the program holding a compiled one, else the ones packed
/// in it (`carried`). (The build's own folder, the run's last place, is
/// beside the program wherever it was built.)
fn rt_found(here: &Path, carried: (bool, Option<PathBuf>)) -> Found {
    let beside = here.join("shader-replace");
    let compiled = std::fs::read_dir(&beside)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".dxil"));
    if compiled {
        return Found { there: true, folder: Some(beside), ..Found::default() };
    }
    if carried.0 {
        return Found { inside: true, there: true, folder: carried.1, ..Found::default() };
    }
    Found { folder: Some(beside), ..Found::default() }
}

/// The DLSS folder a run reads (`cmac::dlss_folder`): `MUD_DLSS_DIR` typed
/// in the launcher's own settings, else the environment's (the launcher
/// points it at the files it carries: `launcher::provide_dlss`), else `dlss`
/// beside the program.
fn dlss_dir(c: &Choices) -> Option<PathBuf> {
    let typed = super::choices::extra(&c.extra).remove("MUD_DLSS_DIR").filter(|v| !v.trim().is_empty());
    typed.map(PathBuf::from).or_else(mudskipper_hle::modules::dlss::folder)
}

/// Windows' System32.
fn system32() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join("System32")
}

/// Looks at this PC for the choices `c`. Read only.
fn gather(c: &Choices) -> Facts {
    let here = super::here();
    let home = super::home().unwrap_or_default();
    // (An AMD card's own cmac, LarpCity's official AMD release, went with CMAC
    // for AMD on 2026-12-11: an AMD card plays Mudskipper's engine alone.)
    let [cmac_pack, dlss_pack, fsr_pack, rt_pack] = super::cmac::pack::carried(&home);
    let cmac = super::cmac::chosen(c);
    let named = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let engine = if cmac { cmac_found(&here, named("MUD_CMAC_EXE").as_deref(), cmac_pack) } else { Found::default() };
    let cmac_plays = cmac && engine.there;
    let asked = crate::agility::asked();
    let (agility, agility_asked) = if cmac_plays {
        (beside_cmac(&engine, CORE, "D3D12"), None)
    } else if asked {
        // By the switch set to 1 by hand, or by itself (Windows 10).
        let by_hand = std::env::var(crate::agility::SWITCH).is_ok_and(|v| v.trim() == "1");
        (agility_found(&here, crate::agility::SDK_VERSION), Some(!by_hand))
    } else {
        (Found::default(), None)
    };
    let rtx = c.maker == Maker::NvidiaRtx;
    let dlss_in = |file: &'static str| {
        let Some(dir) = dlss_dir(c).filter(|_| rtx) else { return Found::default() };
        let mut found = in_folder(&dir, &[file], 3);
        // The launcher's own, unpacked from this program.
        found.inside = found.there && dlss_pack.0 && dlss_pack.1.as_deref() == Some(dir.as_path());
        found
    };
    let card = mudskipper_hle::maker::pc().card.as_ref().map(|(_, name, _)| name.as_str());
    let sdl = if cmac_plays { beside_cmac(&engine, SDL, "") } else { Found::default() };
    let driver = match c.maker {
        Maker::NvidiaRtx => in_folder(&system32(), &["nvapi64.dll"], 3),
        Maker::Amd => in_folder(&system32(), &["amdxc64.dll"], 3),
        Maker::Other => Found::default(),
    };
    Facts {
        maker: c.maker,
        cmac,
        dlss_chosen: c.uses_dlss(),
        card_runs_dlss_g: rtx && card.is_none_or(super::cmac::runs_dlss_g),
        agility,
        agility_asked,
        dlss: dlss_in(DLSS),
        dlss_g: dlss_in(DLSS_G),
        fsr: fsr_found(&here, named("MUD_FIDELITYFX_DIR").as_deref(), fsr_pack),
        sdl,
        // (A driver's version says nothing of Reflex or Anti-Lag 2.)
        driver: Found { version: None, ..driver },
        vc: in_folder(&system32(), &VC, 2),
        rt: rt_found(&here, rt_pack),
        engine,
    }
}

/// The last look's rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct List {
    /// False until the first look is done.
    pub(super) known: bool,
    /// A look is running (the page's pulse).
    pub(super) looking: bool,
    pub(super) items: Vec<Item>,
}

impl List {
    /// The header's "5 of 6 ready": the rows that are ready or built in, of
    /// those the game wants (an optional one that is not there is in neither).
    #[cfg(test)]
    pub(super) fn ready(&self) -> (usize, usize) {
        let ready = self.items.iter().filter(|i| i.level() == Level::Good).count();
        (ready, self.items.iter().filter(|i| i.level() != Level::Quiet).count())
    }
}

/// What a look depends on: another one is due when it changes.
type Key = (Maker, bool, bool, String);

struct Cache {
    list: List,
    /// What the last look was for.
    key: Option<Key>,
    /// Choices to look at again once the look that runs is done.
    next: Option<Choices>,
}

static CACHE: Mutex<Cache> =
    Mutex::new(Cache { list: List { known: false, looking: false, items: Vec::new() }, key: None, next: None });

fn cache() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Tells the window there is something new to show.
fn refresh(window: HWND) {
    if !window.is_null() {
        // SAFETY: a message to our window (gone: not delivered).
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(window, super::window::REFRESH, 0, 0) };
    }
}

/// The last look in short; never blocks (the window asks at every paint).
pub(super) fn summary() -> Summary {
    let cache = cache();
    if cache.list.known { count(&cache.list.items) } else { Summary::default() }
}

/// The last look's rows; never blocks (the tests').
#[cfg(test)]
pub(super) fn list() -> List {
    cache().list.clone()
}

/// The colour of the row `id` as the last look found it; `None` before the
/// first look, or where the list has no such row (another card's or
/// engine's, or the look for new choices is not done). Never blocks.
// (2026-12-10, the launcher rework, the shell's joins: the bottom bar's
// "Engine" and "DLSS files" or "FSR files" chips take their colour from
// this page's rows, so they say what the page says; the DLSS chip looked
// at the files on its own before and could disagree with it.)
pub(super) fn level_of(id: Id) -> Option<Level> {
    let cache = cache();
    let list = &cache.list;
    list.items.iter().find(|i| i.id == id).filter(|_| list.known).map(Item::level)
}

/// The window the looks tell ([`look`] was given it as the window opened),
/// for [`follow`], which the page calls without one.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// Looks again where the choices `c` are for another engine, another DLSS
/// choice or other typed settings than the last look's (the page calls this
/// as it draws, so the rows it shows are the next run's). Nothing where
/// they are the same, and nothing before the first [`look`]. (The tests';
/// the page that called it as it drew is folded into Ready Check.)
#[cfg(test)]
pub(super) fn follow(c: &Choices) {
    let window = WINDOW.load(Ordering::Relaxed);
    if window != 0 {
        look(window as HWND, c, false);
    }
}

/// Looks on a worker thread (once, or again where `again`), and posts
/// `super::window::REFRESH` to `window` when the look is done. A look is
/// also made again where the card's engine or the DLSS choice changed.
pub(super) fn look(window: HWND, c: &Choices, again: bool) {
    if !window.is_null() {
        WINDOW.store(window as usize, Ordering::Relaxed);
    }
    let key: Key = (c.maker, super::cmac::chosen(c), c.uses_dlss(), c.extra.clone());
    {
        let mut cache = cache();
        if !again && cache.key.as_ref() == Some(&key) {
            return;
        }
        cache.key = Some(key);
        if cache.list.looking {
            cache.next = Some(c.clone());
            return;
        }
        cache.list.looking = true;
    }
    let (target, mut c) = (window as usize, c.clone());
    let looked = std::thread::Builder::new().name("runtimes".into()).spawn(move || {
        loop {
            let items = build(&gather(&c));
            let mut cache = cache();
            (cache.list.items, cache.list.known) = (items, true);
            match cache.next.take() {
                Some(next) => c = next,
                None => {
                    cache.list.looking = false;
                    break;
                }
            }
        }
        refresh(target as HWND);
    });
    if looked.is_err() {
        cache().list.looking = false;
    }
}

/// What a look would have found on sample PCs, for the tests and for the
/// page's pictures (tests only).
#[cfg(test)]
pub(super) mod samples {
    use super::*;

    pub(super) fn there(dir: &str) -> Found {
        Found { there: true, folder: Some(PathBuf::from(dir)), ..Found::default() }
    }

    pub(super) fn inside(version: &str) -> Found {
        Found { inside: true, there: true, version: Some(version.to_owned()), ..Found::default() }
    }

    pub(super) fn lacking(dir: &str, files: &[&'static str]) -> Found {
        Found { folder: Some(PathBuf::from(dir)), missing: files.to_vec(), ..Found::default() }
    }

    /// An NVIDIA RTX 40 card with cmac and everything in the exe.
    pub(super) fn nvidia() -> Facts {
        Facts {
            maker: Maker::NvidiaRtx,
            cmac: true,
            dlss_chosen: true,
            card_runs_dlss_g: true,
            engine: inside("1.3.0"),
            agility: inside("1.620.2"),
            agility_asked: None,
            dlss: inside("310.9.16"),
            dlss_g: inside("310.9.16"),
            fsr: inside(FSR_RELEASE),
            sdl: inside("3.4.20"),
            driver: there("s"),
            vc: Found { version: Some("14.51".into()), ..there("s") },
            rt: Found { inside: true, there: true, ..Found::default() },
        }
    }

    /// An AMD card with Mudskipper's own engine.
    pub(super) fn amd() -> Facts {
        Facts {
            maker: Maker::Amd,
            cmac: false,
            dlss_chosen: false,
            card_runs_dlss_g: false,
            engine: Found::default(),
            agility: Found::default(),
            dlss: Found::default(),
            dlss_g: Found::default(),
            sdl: Found::default(),
            ..nvidia()
        }
    }

    /// Cmac on any other card than NVIDIA's or AMD's, everything in the exe.
    /// (CMAC on an AMD card, `cmac_plus`, went with CMAC for AMD on
    /// 2026-12-11.)
    pub(super) fn other_card() -> Facts {
        Facts { maker: Maker::Other, dlss: Found::default(), dlss_g: Found::default(), dlss_chosen: false, ..nvidia() }
    }

}

#[cfg(test)]
mod tests {
    use super::samples::{amd, lacking, nvidia, other_card, there};
    use super::*;

    /// The page follows the choices only once a look has been given the
    /// window: before that nothing is looked at (the tests have no window).
    #[test]
    fn nothing_is_followed_before_the_first_look() {
        follow(&Choices::default());
        assert_eq!(WINDOW.load(Ordering::Relaxed), 0);
        assert!(!list().looking);
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
    }

    /// A `VS_FIXEDFILEINFO` up to its file version.
    fn fixed(structure: u32, version: [u16; 4]) -> Vec<u8> {
        let [a, b, c, d] = version.map(u32::from);
        [0xFEEF_04BD, structure, (a << 16) | b, (c << 16) | d].into_iter().flat_map(u32::to_le_bytes).collect()
    }

    fn ids(items: &[Item]) -> Vec<Id> {
        items.iter().map(|i| i.id).collect()
    }

    #[test]
    fn each_card_and_engine_lists_only_its_own() {
        use Id::*;
        assert_eq!(ids(&build(&nvidia())), [Cmac, Agility, Dlss, DlssFrameGen, FidelityFx, Sdl, Reflex, VcRuntime]);
        // An RTX 20 or 30 card has no DLSS frame generation.
        assert_eq!(ids(&build(&Facts { card_runs_dlss_g: false, ..nvidia() })), [Cmac, Agility, Dlss, FidelityFx, Sdl, Reflex, VcRuntime]);
        assert_eq!(ids(&build(&amd())), [Mudskipper, FidelityFx, AntiLag, VcRuntime]);
        // (CMAC on an AMD card's row went with CMAC for AMD, 2026-12-11.)
        // Any other card plays cmac with FSR, and has no driver row.
        assert_eq!(ids(&build(&other_card())), [Cmac, Agility, FidelityFx, Sdl, VcRuntime]);
        // Windows 10 with Mudskipper's engine: the Agility SDK's runtime too.
        let ten = Facts { agility_asked: Some(true), agility: lacking("agility", &[CORE]), ..amd() };
        assert_eq!(ids(&build(&ten)), [Mudskipper, Agility, FidelityFx, AntiLag, VcRuntime]);
    }

    #[test]
    fn all_in_the_exe_is_built_in_and_nothing_to_fix() {
        let items = build(&nvidia());
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
        assert!(items[..6].iter().all(|i| i.state == State::BuiltIn && i.place == Place::Inside && i.detail().is_none() && !i.add));
        assert_eq!((items[6].state, &items[6].place), (State::Ready, &Place::Driver));
        assert_eq!((items[7].state, &items[7].place, items[7].folder.as_ref()), (State::Ready, &Place::Windows, None));
        assert_eq!(items[2].title(), "NVIDIA DLSS 310.9.16");
        let list = List { known: true, items, ..List::default() };
        assert_eq!(list.ready(), (8, 8));
    }

    #[test]
    fn missing_needed_is_a_problem_and_missing_optional_at_most_recommended() {
        // No DLSS files on an RTX card: FSR plays, worth fixing, and a folder can be added.
        let f = Facts { dlss: lacking("dlss", &[DLSS]), dlss_g: lacking("dlss", &[DLSS_G]), ..nvidia() };
        let items = build(&f);
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 2 });
        let dlss = &items[2];
        assert_eq!((dlss.state, dlss.level(), dlss.add), (State::Missing, Level::Recommended, true));
        assert_eq!(dlss.place, Place::GoesIn("dlss".into()));
        assert!(dlss.detail().unwrap().contains(DLSS));
        assert_eq!(List { known: true, items, ..List::default() }.ready(), (6, 8));
        // FSR chosen on that card: the same rows, nothing asked of the player.
        let items = build(&Facts { dlss_chosen: false, ..f.clone() });
        assert_eq!((items[2].state, items[2].level(), items[2].add), (State::Optional, Level::Quiet, true));
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
        // The C++ runtime and the engine are needed: red.
        let items = build(&Facts { vc: lacking("s", &["msvcp140.dll"]), ..amd() });
        assert_eq!(count(&items), Summary { known: true, problems: 1, recommended: 0 });
        assert_eq!((items[3].level(), items[3].add, &items[3].place), (Level::Problem, false, &Place::Windows));
        // Cmac chosen and not found: Mudskipper's engine plays in its place,
        // so cmac's own files have no rows.
        let items = build(&Facts { engine: lacking("cmac", &["cmac.exe"]), ..nvidia() });
        assert_eq!(ids(&items), [Id::Cmac, Id::Dlss, Id::DlssFrameGen, Id::FidelityFx, Id::Reflex, Id::VcRuntime]);
        assert_eq!(count(&items).problems, 1);
        // No driver library, no controllers' file: optional, counted nowhere.
        let beside = Facts { engine: there("cmac"), sdl: lacking("cmac", &[SDL]), driver: lacking("s", &["nvapi64.dll"]), ..nvidia() };
        let items = build(&beside);
        assert_eq!((items[5].state, items[6].state), (State::Optional, State::Optional));
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
        assert_eq!(List { known: true, items, ..List::default() }.ready(), (6, 6));
    }

    /// An AMD card whose exe carries no ray tracing shaders, with none
    /// beside it (release 1.5.4): a row says so, amber, where they go
    /// (2026-12-14). Carried or beside, there is no row.
    #[test]
    fn an_amd_exe_without_ray_tracing_shaders_says_so() {
        let here = tempfile::tempdir().unwrap();
        let beside = here.path().join("shader-replace");
        let f = Facts { rt: rt_found(here.path(), (false, None)), ..amd() };
        let items = build(&f);
        assert_eq!(ids(&items), [Id::Mudskipper, Id::FidelityFx, Id::RtShaders, Id::AntiLag, Id::VcRuntime]);
        let rt = &items[2];
        assert_eq!((rt.state, rt.level(), rt.add), (State::Missing, Level::Recommended, false));
        assert_eq!(rt.place, Place::GoesIn(beside.clone()));
        assert_eq!(rt.why.0, "launcher.runtimes.why.rt");
        assert!(rt.detail().is_some());
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 1 });
        // Packed in the exe.
        assert_eq!(rt_found(here.path(), (true, None)), Found { inside: true, there: true, ..Found::default() });
        assert_eq!(ids(&build(&Facts { rt: rt_found(here.path(), (true, None)), ..amd() })), ids(&build(&amd())));
        // A folder beside the exe with a compiled shader (the build's own).
        touch(&beside.join("0123456789abcdef.compute.dxil"));
        let found = rt_found(here.path(), (false, None));
        assert_eq!((found.there, found.inside, found.folder.as_deref()), (true, false, Some(beside.as_path())));
        assert!(!ids(&build(&Facts { rt: found, ..amd() })).contains(&Id::RtShaders));
        // An NVIDIA card plays cmac, which traces with its own.
        assert!(!ids(&build(&Facts { rt: Found::default(), ..nvidia() })).contains(&Id::RtShaders));
    }

    #[test]
    fn windows_10_needs_the_agility_runtime_of_the_engines_release() {
        let ten = Facts { agility_asked: Some(true), agility: lacking("agility", &[CORE]), ..amd() };
        let item = build(&ten).remove(1);
        assert_eq!((item.state, item.level(), item.add), (State::Missing, Level::Problem, true));
        assert_eq!(item.why, ("launcher.runtimes.why.agility", "1.621".to_owned()));
        // Another release's file is there: not "missing", the wrong one.
        let other = Facts { agility: Found { there: false, version: Some("1.618.1".into()), ..there("agility") }, ..ten.clone() };
        let item = build(&other).remove(1);
        assert_eq!((item.state, item.why.0), (State::Missing, "launcher.runtimes.why.agility_version"));
        // Asked by hand on Windows 11: the game plays without it.
        let item = build(&Facts { agility_asked: Some(false), ..ten }).remove(1);
        assert_eq!((item.level(), item.why.0), (Level::Recommended, "launcher.runtimes.why.agility_asked"));
        // A driver's row names no file.
        let item = build(&Facts { driver: lacking("s", &["amdxc64.dll"]), ..amd() }).remove(2);
        assert_eq!((item.id, item.state, item.missing.is_empty()), (Id::AntiLag, State::Optional, true));
    }

    #[test]
    fn a_file_version_is_read_and_shown_short() {
        let mut file = fixed(0x00D8_850F, [442, 0, 18432, 0]);
        file.extend([0xCC; 3]);
        file.extend(fixed(0x0001_0000, [310, 9, 16, 0]));
        assert_eq!(file_version(&file), Some([310, 9, 16, 0]));
        assert_eq!(file_version(b"MZ, and nothing of a version"), None);
        assert_eq!(file_version(&fixed(0x0001_0000, [1, 2, 3, 4])[..12]), None);
        assert_eq!(dotted([310, 9, 16, 0], 3), "310.9.16");
        assert_eq!(dotted([1, 620, 2, 0], 3), "1.620.2");
        assert_eq!(dotted([14, 51, 36247, 0], 2), "14.51");
        assert_eq!(dotted([3, 0, 0, 0], 3), "3.0");
        // From a file: its end first, then all of it.
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.dll");
        let mut bytes = fixed(0x0001_0000, [2, 14, 16, 0]);
        bytes.resize(5 << 20, 0);
        std::fs::write(&big, &bytes).unwrap();
        assert_eq!(version_of(&big), Some([2, 14, 16, 0]));
        bytes.extend(fixed(0x0001_0000, [3, 4, 20, 0]));
        std::fs::write(&big, &bytes).unwrap();
        assert_eq!(version_of(&big), Some([3, 4, 20, 0]));
        assert_eq!(version_of(&dir.path().join("none.dll")), None);
    }

    #[test]
    fn cmac_is_found_as_the_launcher_finds_it_without_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("game");
        // Nothing: it would go beside the program.
        let none = cmac_found(&here, None, (false, None));
        assert_eq!((none.there, none.folder.clone(), none.missing.clone()), (false, Some(here.join("cmac")), vec!["cmac.exe"]));
        // A cmac folder beside the program, complete only with its runtime and shaders.
        touch(&here.join("cmac").join("cmac.exe"));
        assert!(!cmac_found(&here, None, (false, None)).there);
        touch(&here.join("cmac").join("D3D12").join(CORE));
        std::fs::create_dir_all(here.join("cmac").join("shader-replace")).unwrap();
        let beside = cmac_found(&here, None, (false, None));
        assert_eq!((beside.inside, beside.there, beside.folder.clone()), (false, true, Some(here.join("cmac"))));
        // Its own files beside it: the runtime there, SDL3 not.
        assert!(beside_cmac(&beside, CORE, "D3D12").there);
        let sdl = beside_cmac(&beside, SDL, "");
        assert_eq!((sdl.there, sdl.missing), (false, vec![SDL]));
        // The one in the exe goes before it, unpacked yet or not.
        let packed = cmac_found(&here, None, (true, None));
        assert_eq!((packed.inside, packed.there, packed.folder.clone()), (true, true, None));
        let sdl = beside_cmac(&packed, SDL, "");
        assert_eq!((sdl.inside, sdl.there, sdl.missing.is_empty()), (true, true, true));
        // And a named one before both.
        let named = dir.path().join("own").join("cmac.exe");
        touch(&named);
        touch(&dir.path().join("own").join("D3D12").join(CORE));
        std::fs::create_dir_all(dir.path().join("shader-replace")).unwrap();
        assert_eq!(cmac_found(&here, Some(&named), (true, None)).folder, Some(dir.path().join("own")));
    }

    #[test]
    fn fidelityfx_is_the_packed_one_unless_a_folder_stands_in() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path();
        let packed = fsr_found(here, None, (true, Some(here.join("unpacked"))));
        assert_eq!((packed.inside, packed.there, packed.version.as_deref()), (true, true, Some(FSR_RELEASE)));
        // A folder beside the program with the upscaler is taken, whole or not.
        touch(&here.join("fidelityfx").join(FSR[1]));
        let beside = fsr_found(here, None, (true, None));
        assert_eq!((beside.inside, beside.there, beside.missing), (false, false, vec![FSR[0], FSR[2]]));
        // A named folder before both.
        let named = here.join("named");
        for file in FSR {
            touch(&named.join(file));
        }
        let found = fsr_found(here, Some(&named), (true, None));
        assert_eq!((found.there, found.folder), (true, Some(named)));
    }

    #[test]
    fn the_agility_runtime_is_there_only_in_the_engines_release() {
        let dir = tempfile::tempdir().unwrap();
        let none = agility_found(dir.path(), 621);
        assert_eq!((none.there, none.folder, none.missing), (false, Some(dir.path().join("agility")), vec![CORE]));
        // A file that is no runtime of that release: there, and not taken.
        touch(&dir.path().join("agility").join(CORE));
        let other = agility_found(dir.path(), 621);
        assert_eq!((other.there, other.missing.is_empty()), (false, true));
        // The player's own in `D3D12\` goes before the `agility` folder's.
        touch(&dir.path().join("D3D12").join(CORE));
        assert_eq!(agility_found(dir.path(), 621).folder, Some(dir.path().join("D3D12")));
    }

    /// Every text the list can show is in the English catalog (and so, by
    /// `mudskipper-core`'s test, in all nine).
    #[test]
    fn every_text_of_the_list_is_in_the_catalogs() {
        use mudskipper_core::i18n::english;
        let lists = [build(&nvidia()), build(&amd()), build(&Facts { agility_asked: Some(true), agility: lacking("a", &[CORE]), ..amd() })];
        for item in lists.iter().flatten() {
            assert!(english(item.tag).is_some(), "{}", item.tag);
            assert!(english(item.why.0).is_some(), "{}", item.why.0);
        }
        for key in [
            "launcher.runtimes.name.cmac",
            "launcher.runtimes.name.mudskipper",
            "launcher.runtimes.name.vc",
            "launcher.runtimes.state.ready",
            "launcher.runtimes.state.missing",
            "launcher.runtimes.state.built_in",
            "launcher.runtimes.state.optional",
            "launcher.runtimes.place.inside",
            "launcher.runtimes.place.beside",
            "launcher.runtimes.place.goes_in",
            "launcher.runtimes.place.driver",
            "launcher.runtimes.place.windows",
            "launcher.runtimes.detail.missing",
            "launcher.runtimes.why.agility_version",
            "launcher.runtimes.why.agility_asked",
            "launcher.runtimes.why.dlss_fg",
            "launcher.runtimes.why.sdl",
            "launcher.runtimes.why.driver",
            "launcher.runtimes.use.fsr",
            "launcher.runtimes.use.fsr_backup",
            "launcher.runtimes.pick.dlss",
            "launcher.runtimes.pick.agility",
            "launcher.runtimes.said.copied",
            "launcher.runtimes.said.already",
            "launcher.runtimes.said.not_there",
            "launcher.runtimes.said.failed",
            "launcher.runtimes.said.no_picker",
            "launcher.runtimes.sub",
            "launcher.runtimes.count",
            "launcher.runtimes.all_ready",
            "launcher.runtimes.to_fix",
            "launcher.runtimes.checking",
            "launcher.runtimes.checking_text",
            "launcher.runtimes.check_again",
            "launcher.runtimes.open_folder",
            "launcher.runtimes.add_files",
        ] {
            assert!(english(key).is_some(), "{key}");
        }
    }

    /// A look at this PC itself ends and tells of its engine and the C++ runtime.
    #[test]
    fn a_look_at_this_pc_lists_an_engine_and_the_runtime() {
        let items = build(&gather(&Choices::for_this_pc()));
        assert!(matches!(items[0].id, Id::Cmac | Id::Mudskipper));
        assert_eq!(items.last().map(|i| i.id), Some(Id::VcRuntime));
        assert!(items.iter().any(|i| i.id == Id::FidelityFx && i.state != State::Missing));
    }
}
