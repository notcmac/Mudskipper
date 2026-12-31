//! What each engine and card needs beside or inside `mudskipper.exe` on this
//! PC, and whether it is there (2026-12-10, the launcher rework).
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
//!   `vcruntime140_1.dll`. Where Windows lacks one, this program's own copies go
//!   beside `cmac.exe` (`cmac::pack::vcrt_beside`): loaded with it, they answer
//!   for System32's too.
//!
//! Not on the list, as nothing loads them: DirectStorage (both engines
//! answer the game's storage calls themselves), `dxil.dll` (a developer's
//! check), Aftermath and PIX (diagnostics).
//!
//! Nothing is downloaded or shown here: Ready Check's Components card
//! (`super::addons`) verifies, installs and removes the components, and this
//! look colours the checks under PLAY.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::HWND;

use super::choices::{Choices, Maker};
use super::health::Summary;

const DLSS: &str = "nvngx_dlss.dll";
const DLSS_G: &str = "nvngx_dlssg.dll";
/// AMD's three files: cmac loads the loader, which takes the two beside it
/// (`cmac-gpu` `ffx.rs`); Mudskipper's engine loads those two itself.
const FSR: [&str; 3] =
    ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"];
const CORE: &str = "D3D12Core.dll";
const SDL: &str = "SDL3.dll";
/// The Visual C++ runtime's files the engines and AMD's and NVIDIA's files use.
pub(super) const VC: [&str; 3] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

/// A row of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Id {
    /// Cmac's engine: `cmac.exe` and its replacement shaders.
    Cmac,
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
}

/// A row's state.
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

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) id: Id,
    pub(super) state: State,
    pub(super) need: Need,
}

impl Item {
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
    /// The folder it is in, or goes in.
    folder: Option<PathBuf>,
}

/// What a look found on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Facts {
    maker: Maker,
    /// DLSS is chosen on an RTX card (`Choices::uses_dlss`).
    dlss_chosen: bool,
    /// The card runs DLSS frame generation (`cmac::runs_dlss_g`).
    card_runs_dlss_g: bool,
    /// Cmac's engine.
    engine: Found,
    /// The Agility SDK's runtime beside cmac.
    agility: Found,
    dlss: Found,
    dlss_g: Found,
    fsr: Found,
    sdl: Found,
    /// The card driver's library Reflex or Anti-Lag 2 is asked from.
    driver: Found,
    vc: Found,
}

/// The rows for what a look found: only what this card and engine use, the
/// engine first.
fn build(f: &Facts) -> Vec<Item> {
    let (rtx, amd) = (f.maker == Maker::NvidiaRtx, f.maker == Maker::Amd);
    // Cmac plays where it is found (one engine for every card since 2026-12-22).
    let cmac_plays = f.engine.there;
    let row = |id: Id, found: &Found, need: Need| {
        let state = match (found.inside, found.there, need) {
            (true, ..) => State::BuiltIn,
            (_, true, _) => State::Ready,
            (.., Need::Optional) => State::Optional,
            _ => State::Missing,
        };
        Item { id, state, need }
    };
    let mut items = Vec::new();
    items.push(row(Id::Cmac, &f.engine, Need::Required));
    if cmac_plays {
        items.push(row(Id::Agility, &f.agility, Need::Required));
    }
    if rtx {
        // FSR upscales and makes the frames where the files are not there
        // (`cmac::cmac_env`): worth fixing where DLSS is chosen, no more.
        let need = if f.dlss_chosen { Need::Recommended } else { Need::Optional };
        items.push(row(Id::Dlss, &f.dlss, need));
        if f.card_runs_dlss_g {
            items.push(row(Id::DlssFrameGen, &f.dlss_g, need));
        }
    }
    // On an RTX card FSR stands behind DLSS; on every other it is the upscaler.
    items.push(row(Id::FidelityFx, &f.fsr, Need::Required));
    if cmac_plays {
        items.push(row(Id::Sdl, &f.sdl, Need::Optional));
    }
    if rtx || amd {
        items.push(row(if rtx { Id::Reflex } else { Id::AntiLag }, &f.driver, Need::Optional));
    }
    items.push(row(Id::VcRuntime, &f.vc, Need::Required));
    items
}

/// A page's items in short: a missing needed one is a problem, a missing one
/// the game plays worse without is "recommended", an optional one nothing.
fn count(items: &[Item]) -> Summary {
    let of = |level: Level| items.iter().filter(|i| i.level() == level).count() as u32;
    Summary { known: true, problems: of(Level::Problem), recommended: of(Level::Recommended) }
}

/// `files` in `dir`: all there, or not.
fn in_folder(dir: &Path, files: &[&str]) -> Found {
    Found { inside: false, there: files.iter().all(|f| dir.join(f).is_file()), folder: Some(dir.to_path_buf()) }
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
        return Found { inside: true, there: true, folder: carried.1 };
    }
    let beside = here.join("cmac");
    let tree = here.join("..").join("..").join("nvidia").join("cmac").join("target").join("release");
    match [beside.clone(), tree].iter().find_map(|dir| cmac_folder(&dir.join("cmac.exe"))) {
        Some(dir) => there(dir),
        None => Found { folder: Some(beside), ..Found::default() },
    }
}

/// One of cmac's own files beside it (`D3D12\D3D12Core.dll`, `SDL3.dll`):
/// inside where cmac is, else as its folder has it.
fn beside_cmac(engine: &Found, file: &str, under: &str) -> Found {
    let dir = engine.folder.as_ref().map(|dir| if under.is_empty() { dir.clone() } else { dir.join(under) });
    let mut found = dir.as_deref().map(|dir| in_folder(dir, &[file])).unwrap_or_default();
    if engine.inside {
        // Cmac's pack always holds both (`build.rs`'s `cmac_pack`).
        (found.inside, found.there) = (true, true);
    }
    found
}

/// AMD's FidelityFX files as `launcher::fidelityfx` takes them: the folder
/// `MUD_FIDELITYFX_DIR` names, a `fidelityfx` folder beside the program
/// with the upscaler in it, else the ones packed in this program.
fn fsr_found(here: &Path, named: Option<&Path>, carried: (bool, Option<PathBuf>)) -> Found {
    let beside = here.join("fidelityfx");
    if let Some(dir) = named.or(beside.join(FSR[1]).is_file().then_some(beside.as_path())) {
        return in_folder(dir, &FSR);
    }
    if carried.0 {
        return Found { inside: true, there: true, folder: carried.1 };
    }
    in_folder(&beside, &FSR)
}

/// The DLSS folder a run reads (`cmac::dlss_folder`): `MUD_DLSS_DIR` typed
/// in the launcher's own settings, else the environment's (the launcher
/// points it at the files it carries: `launcher::provide_dlss`), else `dlss`
/// beside the program.
fn dlss_dir(c: &Choices) -> Option<PathBuf> {
    let typed = super::choices::extra(&c.extra).remove("MUD_DLSS_DIR").filter(|v| !v.trim().is_empty());
    typed.map(PathBuf::from).or_else(crate::launcher::pc::dlss::folder)
}

/// Windows' System32.
pub(super) fn system32() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&windows).join("System32")
}

/// Looks at this PC for the choices `c`. Read only.
fn gather(c: &Choices) -> Facts {
    let here = super::here();
    let home = super::home().unwrap_or_default();
    let [cmac_pack, dlss_pack, fsr_pack] = super::cmac::pack::carried(&home);
    let named = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let engine = cmac_found(&here, named("MUD_CMAC_EXE").as_deref(), cmac_pack);
    let cmac_plays = engine.there;
    let agility = if cmac_plays { beside_cmac(&engine, CORE, "D3D12") } else { Found::default() };
    let rtx = c.maker == Maker::NvidiaRtx;
    let dlss_in = |file: &str| {
        let Some(dir) = dlss_dir(c).filter(|_| rtx) else { return Found::default() };
        let mut found = in_folder(&dir, &[file]);
        // The launcher's own, unpacked from this program.
        found.inside = found.there && dlss_pack.0 && dlss_pack.1.as_deref() == Some(dir.as_path());
        found
    };
    let card = crate::launcher::pc::pc().card.as_ref().map(|(_, name, _)| name.as_str());
    let sdl = if cmac_plays { beside_cmac(&engine, SDL, "") } else { Found::default() };
    let driver = match c.maker {
        Maker::NvidiaRtx => in_folder(&system32(), &["nvapi64.dll"]),
        Maker::Amd => in_folder(&system32(), &["amdxc64.dll"]),
        Maker::Other => Found::default(),
    };
    let mut vc = in_folder(&system32(), &VC);
    // The packed engine gets this program's copies where Windows lacks them.
    if !vc.there && engine.inside && super::cmac::pack::carries_vcrt() {
        (vc.inside, vc.there) = (true, true);
    }
    Facts {
        maker: c.maker,
        dlss_chosen: c.uses_dlss(),
        card_runs_dlss_g: rtx && card.is_none_or(super::cmac::runs_dlss_g),
        agility,
        dlss: dlss_in(DLSS),
        dlss_g: dlss_in(DLSS_G),
        fsr: fsr_found(&here, named("MUD_FIDELITYFX_DIR").as_deref(), fsr_pack),
        sdl,
        driver,
        vc,
        engine,
    }
}

/// The last look's rows.
struct List {
    /// False until the first look is done.
    known: bool,
    /// A look is running.
    looking: bool,
    items: Vec<Item>,
}

/// What a look depends on: another one is due when it changes.
type Key = (Maker, bool, String);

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

/// The colour of the row `id` as the last look found it; `None` before the
/// first look, or where the list has no such row (another card's or
/// engine's, or the look for new choices is not done). Never blocks.
// (2026-12-10, the launcher rework, the shell's joins: under PLAY the
// "Engine" and "DLSS files" or "FSR files" chips take their colour from
// these rows.)
pub(super) fn level_of(id: Id) -> Option<Level> {
    let cache = cache();
    let list = &cache.list;
    list.items.iter().find(|i| i.id == id).filter(|_| list.known).map(Item::level)
}

/// Looks on a worker thread (once, or again where `again`), and posts
/// `super::window::REFRESH` to `window` when the look is done. A look is
/// also made again where the card's engine or the DLSS choice changed.
pub(super) fn look(window: HWND, c: &Choices, again: bool) {
    let key: Key = (c.maker, c.uses_dlss(), c.extra.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn there(dir: &str) -> Found {
        Found { there: true, folder: Some(PathBuf::from(dir)), ..Found::default() }
    }

    fn inside() -> Found {
        Found { inside: true, there: true, ..Found::default() }
    }

    fn lacking(dir: &str) -> Found {
        Found { folder: Some(PathBuf::from(dir)), ..Found::default() }
    }

    /// An NVIDIA RTX 40 card with cmac and everything in the exe.
    fn nvidia() -> Facts {
        Facts {
            maker: Maker::NvidiaRtx,
            dlss_chosen: true,
            card_runs_dlss_g: true,
            engine: inside(),
            agility: inside(),
            dlss: inside(),
            dlss_g: inside(),
            fsr: inside(),
            sdl: inside(),
            driver: there("s"),
            vc: there("s"),
        }
    }

    /// An AMD card with cmac and everything in the exe (one engine for every
    /// card since 2026-12-22).
    fn amd() -> Facts {
        Facts { maker: Maker::Amd, dlss_chosen: false, card_runs_dlss_g: false, dlss: Found::default(), dlss_g: Found::default(), ..nvidia() }
    }

    /// Cmac on any other card than NVIDIA's or AMD's, everything in the exe.
    fn other_card() -> Facts {
        Facts { maker: Maker::Other, dlss: Found::default(), dlss_g: Found::default(), dlss_chosen: false, ..nvidia() }
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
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
        // An AMD card plays cmac too (one engine for both makers, 2026-12-22).
        assert_eq!(ids(&build(&amd())), [Cmac, Agility, FidelityFx, Sdl, AntiLag, VcRuntime]);
        // Any other card plays cmac with FSR, and has no driver row.
        assert_eq!(ids(&build(&other_card())), [Cmac, Agility, FidelityFx, Sdl, VcRuntime]);
    }

    #[test]
    fn all_in_the_exe_is_built_in_and_nothing_to_fix() {
        let items = build(&nvidia());
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
        assert!(items[..6].iter().all(|i| i.state == State::BuiltIn));
        assert_eq!((items[6].state, items[7].state), (State::Ready, State::Ready));
    }

    #[test]
    fn missing_needed_is_a_problem_and_missing_optional_at_most_recommended() {
        // No DLSS files on an RTX card: FSR plays, worth fixing.
        let f = Facts { dlss: lacking("dlss"), dlss_g: lacking("dlss"), ..nvidia() };
        let items = build(&f);
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 2 });
        assert_eq!((items[2].state, items[2].level()), (State::Missing, Level::Recommended));
        // FSR chosen on that card: the same rows, nothing asked of the player.
        let items = build(&Facts { dlss_chosen: false, ..f.clone() });
        assert_eq!((items[2].state, items[2].level()), (State::Optional, Level::Quiet));
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
        // The C++ runtime and the engine are needed: red.
        let items = build(&Facts { vc: lacking("s"), ..amd() });
        assert_eq!(count(&items), Summary { known: true, problems: 1, recommended: 0 });
        assert_eq!(items[5].level(), Level::Problem);
        // Cmac not found: the game cannot start, and cmac's own files have no rows.
        let items = build(&Facts { engine: lacking("cmac"), ..nvidia() });
        assert_eq!(ids(&items), [Id::Cmac, Id::Dlss, Id::DlssFrameGen, Id::FidelityFx, Id::Reflex, Id::VcRuntime]);
        assert_eq!(count(&items).problems, 1);
        // No driver library, no controllers' file: optional, counted nowhere.
        let beside = Facts { engine: there("cmac"), sdl: lacking("cmac"), driver: lacking("s"), ..nvidia() };
        let items = build(&beside);
        assert_eq!((items[5].state, items[6].state), (State::Optional, State::Optional));
        assert_eq!(count(&items), Summary { known: true, problems: 0, recommended: 0 });
    }

    #[test]
    fn cmac_is_found_as_the_launcher_finds_it_without_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("game");
        // Nothing: it would go beside the program.
        let none = cmac_found(&here, None, (false, None));
        assert_eq!((none.there, none.folder), (false, Some(here.join("cmac"))));
        // A cmac folder beside the program, complete only with its runtime and shaders.
        touch(&here.join("cmac").join("cmac.exe"));
        assert!(!cmac_found(&here, None, (false, None)).there);
        touch(&here.join("cmac").join("D3D12").join(CORE));
        std::fs::create_dir_all(here.join("cmac").join("shader-replace")).unwrap();
        let beside = cmac_found(&here, None, (false, None));
        assert_eq!((beside.inside, beside.there, beside.folder.clone()), (false, true, Some(here.join("cmac"))));
        // Its own files beside it: the runtime there, SDL3 not.
        assert!(beside_cmac(&beside, CORE, "D3D12").there);
        assert!(!beside_cmac(&beside, SDL, "").there);
        // The one in the exe goes before it, unpacked yet or not.
        let packed = cmac_found(&here, None, (true, None));
        assert_eq!((packed.inside, packed.there, packed.folder.clone()), (true, true, None));
        let sdl = beside_cmac(&packed, SDL, "");
        assert_eq!((sdl.inside, sdl.there), (true, true));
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
        assert_eq!((packed.inside, packed.there), (true, true));
        // A folder beside the program with the upscaler is taken, whole or not.
        touch(&here.join("fidelityfx").join(FSR[1]));
        let beside = fsr_found(here, None, (true, None));
        assert_eq!((beside.inside, beside.there), (false, false));
        // A named folder before both.
        let named = here.join("named");
        for file in FSR {
            touch(&named.join(file));
        }
        let found = fsr_found(here, Some(&named), (true, None));
        assert_eq!((found.there, found.folder), (true, Some(named)));
    }

    /// A look at this PC itself ends and tells of its engine and the C++ runtime.
    #[test]
    fn a_look_at_this_pc_lists_an_engine_and_the_runtime() {
        let items = build(&gather(&Choices::for_this_pc()));
        assert_eq!(items[0].id, Id::Cmac);
        assert_eq!(items.last().map(|i| i.id), Some(Id::VcRuntime));
        assert!(items.iter().any(|i| i.id == Id::FidelityFx && i.state != State::Missing));
    }
}
