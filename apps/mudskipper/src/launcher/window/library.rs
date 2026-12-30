//! The Mods and Saves pages: the pages in the same sections, order, actions and messages,
//! drawn with our kit and mapped onto our engines' own mod loading and save folders.
//! Painted from a snapshot; a folder is only listed and read, never run or probed.
//!
//! Mods, plainer since 2026-12-25 (the owner: (words left out)): VISE on or off at the top,
//! then the player's own mods with one way in (a folder, a ZIP or a single file,
//! [`zipped`]) and a switch each, then the add-on data. What is left stands folded under
//! Advanced: the mods folders, the extra folder, VISE's plugins, scripts and update, the
//! log. Native mods are always on. A switched-off file is renamed to `name.disabled`, as
//! another port parks them, or moved to a `.disabled` folder (VISE's). Each file gets a
//! health word where something real is wrong: a name loaded from an earlier folder, a
//! file there both on and off, a file that is not a 64-bit Windows DLL, an empty file, a
//! runtime's own file, a changed stock VISE file. `MUD_MOD_INSTALLER=0` turns the two
//! off.
//!
//! Saves: the current saves (story slots, newest save, back up, start fresh)
//! and one way to import others; the backups and the Photo Mode pictures are
//! folded until pressed, and no path is shown (2026-12-25, the owner: (words left out)
//!). Ours are imported and restored when Play is next
//! pressed (`launcher::start`), after a backup, so a running game never has
//! its saves changed under it.
use super::super::{addons, amd_engine_saves, backup, cmac, local_stamp, saves, saves_place};
use super::*;
use kit::{Button, Icon, Row, SWITCH_H, SWITCH_W, Tone};
use std::cell::RefCell;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::result::Result::Ok;
use std::time::SystemTime;

mod vise_swap;
mod zipped;
pub(in crate::launcher) use zipped::shop;

include!("../../vise_pins.rs");

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Action {
    Refresh,
    Logs,
    /// A folded part opened or closed (2026-12-25, [`FOLDS`]).
    Fold(Fold),
    /// A mod: its folder and its place there.
    Toggle(usize, usize),
    OpenMods(usize),
    Browse,
    Clear,
    /// A mod of the player's own brought in (2026-12-24 from a ZIP file, since
    /// 2026-12-25 from a folder or a single file too), and one that is switched
    /// or removed as a whole.
    ModFolder,
    ModFile,
    ZipToggle(usize),
    ZipRemove(usize),
    Vise,
    /// VISE's own files changed for this program's, and back (2026-12-24).
    ViseUpdate,
    ViseBack,
    Plugin(usize),
    Script(usize),
    OpenPlugins,
    OpenScripts,
    /// The add-on data packs' folder.
    OpenAddons,
    OpenSaves,
    /// The Photo Mode pictures' folder (2026-12-22).
    OpenPhotos,
    Backup,
    Fresh,
    Cancel,
    Pick,
    Import(usize),
    Restore(usize),
    OpenBackup(usize),
}

/// The parts that stand folded until they are pressed (2026-12-25, the owner:
/// (words left out)).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Fold {
    /// The saves found on this PC, under "Import a save".
    Import,
    Backups,
    Photos,
    /// The Mods page's folders and VISE's parts.
    Advanced,
}

thread_local! {
    /// The open ones, for as long as the launcher runs.
    static FOLDS: std::cell::Cell<[bool; 4]> = const { std::cell::Cell::new([false; 4]) };
}

fn unfolded(f: Fold) -> bool {
    FOLDS.get()[f as usize]
}

fn fold(f: Fold, open: bool) {
    let mut all = FOLDS.get();
    all[f as usize] = open;
    FOLDS.set(all);
}

/// What is wrong with a mod, where something is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Health {
    /// The native loader is off.
    Inactive,
    /// The same name is loaded from an earlier folder: this copy is skipped.
    Shadowed,
    /// The same name is in this folder both on and off.
    Conflict,
    /// Not a 64-bit Windows DLL: Windows will not load it.
    Not64,
    Empty,
    /// A runtime's own file (VISE's, DLSS's, the system's), not a mod.
    Runtime,
}

impl Health {
    fn word(self) -> &'static str {
        t(match self {
            Health::Inactive => "launcher.mods.inactive",
            Health::Shadowed => "launcher.mods.shadowed",
            Health::Conflict => "launcher.mods.conflict",
            Health::Not64 => "launcher.mods.not64",
            Health::Empty => "launcher.mods.empty",
            Health::Runtime => "launcher.mods.runtime",
        })
    }

    /// The line under "Check your mod folders.", where it is a warning.
    fn warning(self) -> Option<&'static str> {
        Some(match self {
            Health::Inactive => return None,
            Health::Shadowed => "launcher.mods.warn.shadowed",
            Health::Conflict => "launcher.mods.warn.conflict",
            Health::Not64 => "launcher.mods.warn.not64",
            Health::Empty => "launcher.mods.warn.empty",
            Health::Runtime => "launcher.mods.warn.runtime",
        })
    }
}

#[derive(Clone, Debug, Default)]
struct ModFile {
    /// The name it loads as (without `.disabled`).
    name: String,
    path: PathBuf,
    on: bool,
    health: Option<Health>,
}

#[derive(Clone, Debug, Default)]
struct Folder {
    path: PathBuf,
    extra: bool,
    files: Vec<ModFile>,
}

#[derive(Clone, Debug, Default)]
struct Vise {
    dir: Option<PathBuf>,
    installed: bool,
    carried: bool,
    on: bool,
    changed: bool,
    /// The files an update replaced are kept ([`vise_swap`]).
    back: bool,
    plugins_dir: PathBuf,
    scripts_dir: PathBuf,
    plugins: Vec<(String, PathBuf, bool)>,
    scripts: Vec<(String, PathBuf, bool)>,
    luau: bool,
    watch: bool,
}

#[derive(Clone, Debug, Default)]
struct Place {
    label: String,
    path: PathBuf,
    slots: usize,
    newest: Option<SystemTime>,
    /// Backups: why it was made (a catalog key).
    reason: &'static str,
}

#[derive(Default)]
struct Library {
    slots: usize,
    newest: Option<SystemTime>,
    sources: Vec<Place>,
    backups: Vec<Place>,
    /// The folder the game's Photo Mode pictures are saved to and the pictures in it;
    /// `None` on the AMD engine, which saves none.
    photos: Option<(PathBuf, usize)>,
    folders: Vec<Folder>,
    native: bool,
    /// The switch that turned the loader off, where one did.
    forced: Option<&'static str>,
    extra: Option<PathBuf>,
    /// The folder imported mods go to ([`own_mods`]).
    own: Option<PathBuf>,
    /// ZIP mods and VISE's update are offered ([`installer_on`]).
    installer: bool,
    zipped: Vec<zipped::Zipped>,
    vise: Vise,
    warnings: Vec<String>,
}

thread_local! {
    static LIB: RefCell<Library> = RefCell::new(Library::default());
}

/// The mods that load on the next Play (Home's banner).
pub(super) fn mod_count() -> usize {
    LIB.with_borrow(|l| if l.native { loading(&l.folders) } else { 0 })
}

fn loading(folders: &[Folder]) -> usize {
    folders.iter().flat_map(|f| &f.files).filter(|m| m.on && m.health.is_none()).count()
}

/// How many mods Play with the choices `c` loads, for a flight with them (`benchmark --with-mods`,
/// 2026-12-30): those of the mods folders, and VISE's plugins and scripts. Files are only read.
/// An error where there are none, or where a typed switch says which are loaded: the scene tool,
/// a mod itself, needs those switches.
pub(in crate::launcher) fn mods_on(c: &Choices) -> Result<usize> {
    let config = config().ok_or_else(|| anyhow::anyhow!("the mods folders are not known"))?;
    let settings = c.settings(false);
    for name in ["CMAC_NO_MODS", "CMAC_MODS_DIR", "CMAC_MODS_DIR_ONLY"] {
        anyhow::ensure!(settings.get(name).is_none_or(|v| matches!(v.trim(), "" | "0")), "--with-mods does not go with {name}: take it out of Settings > Advanced first");
    }
    let folders = scan(&native_dirs(&config, extra_mods(&config).as_deref()), !config.join("native-mods.disabled").is_file());
    let n = loading(&folders) + vise_loading(&vise_state(crate::mods::vise_dir(), false));
    anyhow::ensure!(n > 0, "no mods are switched on: there is nothing to measure with --with-mods");
    Ok(n)
}

/// The plugins VISE starts, and the scripts where its script plugin is one of them.
fn vise_loading(v: &Vise) -> usize {
    let on = |all: &[(String, PathBuf, bool)]| all.iter().filter(|(_, _, on)| *on).count();
    if v.on { on(&v.plugins) + if v.luau { on(&v.scripts) } else { 0 } } else { 0 }
}

/// The extra mods folder the player chose.
fn extra_mods(config: &Path) -> Option<PathBuf> {
    fs::read_to_string(config.join("native-mods.txt")).ok().map(|s| PathBuf::from(s.trim())).filter(|d| d.is_absolute())
}

/// Every native mods folder in load order, and whether it is the player's extra one.
fn native_dirs(config: &Path, extra: Option<&Path>) -> Vec<(PathBuf, bool)> {
    folders(config).into_iter().map(|d| (d, false)).chain(extra.map(|d| (d.to_path_buf(), true))).collect()
}

fn config() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("mudskipper"))
}

/// The native mods folders of the engine that plays, in its load order
/// (`nvidia/cmac/apps/cmac/src/mods.rs`, `src/mods.rs`).
fn folders(config: &Path) -> Vec<PathBuf> {
    let mut list = vec![];
    if let Ok(engine) = cmac::find(&here())
        && let Some(bin) = engine.exe.parent()
    {
        if let Some(root) = bin.parent() {
            list.push(root.join("mods"))
        }
        list.push(bin.join("mods"));
    }
    list.extend(own_mods(config));
    list
}

/// The player's own mods folder, where a ZIP's mod goes too (2026-12-24): no
/// new version of the engine replaces it.
fn own_mods(config: &Path) -> Option<PathBuf> {
    config.parent().map(|local| local.join("cmac").join("mods"))
}

/// Whether mods are installed from a ZIP and VISE is updated here (2026-12-24):
/// on unless `MUD_MOD_INSTALLER` is `0`, `off`, `false` or `no` in the
/// launcher's settings or the environment. What is installed stays either way.
fn installer_on(settings: &std::collections::BTreeMap<String, String>) -> bool {
    let value = settings.get("MUD_MOD_INSTALLER").cloned().or_else(|| std::env::var("MUD_MOD_INSTALLER").ok());
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

const PARKED: [&str; 2] = [".disabled", ".off"];

/// The name a file loads as and whether it is on: `x.dll` on, `x.dll.disabled` off;
/// `None` for any other file.
fn mod_name(file: &str) -> Option<(String, bool)> {
    let lower = file.to_ascii_lowercase();
    let live = |n: &str| n.ends_with(".dll") || n.ends_with(".asi");
    if live(&lower) {
        return Some((file.to_owned(), true));
    }
    PARKED.iter().find_map(|p| lower.strip_suffix(p).filter(|n| live(n)).map(|n| (file[..n.len()].to_owned(), false)))
}

/// Files that are a runtime's own, never a mod (`vise_core.dll` belongs in
/// the VISE folder, the others beside the game or in Windows).
const RUNTIMES: [&str; 10] = [
    "vise_core.dll",
    "nvngx_dlss.dll",
    "nvngx_dlssg.dll",
    "sl.interposer.dll",
    "d3d12core.dll",
    "d3d12sdklayers.dll",
    "sdl3.dll",
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
    "xinput1_4.dll",
];

/// Whether `path` is a 64-bit Windows DLL by its headers (`None`: unreadable).
fn pe64(path: &Path) -> Option<bool> {
    use std::io::Read as _;
    let mut head = vec![0u8; 4096];
    let n = fs::File::open(path).ok()?.read(&mut head).ok()?;
    Some(is64(&head[..n]))
}

/// [`pe64`] of a file's first bytes.
fn is64(head: &[u8]) -> bool {
    let Some(at) = head.get(0x3c..0x40).filter(|_| head.starts_with(b"MZ")) else { return false };
    let pe = u32::from_le_bytes([at[0], at[1], at[2], at[3]]) as usize;
    head.get(pe..pe + 6).is_some_and(|h| h[..4] == *b"PE\0\0" && u16::from_le_bytes([h[4], h[5]]) == 0x8664)
}

/// Every folder's mods, with their health, in load order.
fn scan(dirs: &[(PathBuf, bool)], native: bool) -> Vec<Folder> {
    let mut seen = std::collections::HashSet::<String>::new();
    let mut out = vec![];
    for (dir, extra) in dirs {
        let mut files: Vec<ModFile> = vec![];
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            let Some((name, on)) = mod_name(&e.file_name().to_string_lossy()) else { continue };
            if !path.is_file() {
                continue;
            }
            files.push(ModFile { name, path, on, health: None });
        }
        files.sort_by_key(|f| (f.name.to_ascii_lowercase(), !f.on));
        let names: Vec<String> = files.iter().map(|f| f.name.to_ascii_lowercase()).collect();
        for (i, f) in files.iter_mut().enumerate() {
            let lower = &names[i];
            let len = f.path.metadata().map(|m| m.len()).unwrap_or(0);
            f.health = if names.iter().filter(|n| *n == lower).count() > 1 {
                Some(Health::Conflict)
            } else if RUNTIMES.contains(&lower.as_str()) {
                Some(Health::Runtime)
            } else if len == 0 {
                Some(Health::Empty)
            } else if pe64(&f.path) == Some(false) {
                Some(Health::Not64)
            } else if f.on && !seen.insert(lower.clone()) {
                Some(Health::Shadowed)
            } else if f.on && !native {
                Some(Health::Inactive)
            } else {
                None
            };
        }
        out.push(Folder { path: dir.clone(), extra: *extra, files });
    }
    out
}

/// A folder named in `vise.ini` relative to the VISE folder, where it is a plain one:
/// else the default.
fn ini_dir(ini: &str, key: &str, default: &str) -> String {
    ini.lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty() && !v.contains(':') && !v.starts_with(['\\', '/']) && !v.split(['\\', '/']).any(|p| p == ".." || p == "."))
        .unwrap_or_else(|| default.to_owned())
}

fn digest_is(path: &Path, pin: &str) -> bool {
    fs::read(path).is_ok_and(|b| blake3::hash(&b).to_hex().as_str() == pin)
}

/// The files of `dir` with `ext`, on, and those parked in `dir\.disabled`, off.
fn parked_list(dir: &Path, ext: &str) -> Vec<(String, PathBuf, bool)> {
    let mut out = vec![];
    for (folder, on) in [(dir.to_path_buf(), true), (dir.join(".disabled"), false)] {
        for e in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                out.push((e.file_name().to_string_lossy().into_owned(), p, on));
            }
        }
    }
    out.sort_by_key(|(n, _, on)| (n.to_ascii_lowercase(), !on));
    out
}

fn vise_state(dir: Option<PathBuf>, carried: bool) -> Vise {
    let Some(root) = dir.clone() else { return Vise { carried, ..Vise::default() } };
    let installed = root.join(VISE_CORE.0).is_file();
    let ini = fs::read_to_string(root.join("vise.ini")).unwrap_or_default();
    let plugins_dir = root.join(ini_dir(&ini, "plugins_dir", "plugins"));
    let scripts_dir = root.join(ini_dir(&ini, "scripts_dir", "scripts"));
    let watch = ini
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("enable_luau_watch"))
        .is_none_or(|(_, v)| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1");
    let changed = installed
        && (!digest_is(&root.join(VISE_CORE.0), VISE_CORE.1)
            || VISE_PLUGINS.iter().any(|(name, pin)| {
                let p = root.join("plugins").join(name);
                p.is_file() && !digest_is(&p, pin)
            }));
    Vise {
        installed,
        carried,
        on: installed && !root.join("disabled").exists(),
        changed,
        back: vise_swap::previous(&root, &vise_swap::stock()).is_some(),
        plugins: parked_list(&plugins_dir, "asi"),
        scripts: parked_list(&scripts_dir, "luau"),
        luau: plugins_dir.join("vise-luau.asi").is_file(),
        watch,
        plugins_dir,
        scripts_dir,
        dir,
    }
}

/// The story slots under a title's `saves` folder and the newest save.
fn story(saves_dir: &Path) -> (usize, Option<SystemTime>) {
    let mut containers = vec![];
    for user in fs::read_dir(saves_dir).into_iter().flatten().flatten() {
        for scid in fs::read_dir(user.path()).into_iter().flatten().flatten() {
            for c in fs::read_dir(scid.path()).into_iter().flatten().flatten() {
                if c.path().is_dir() {
                    containers.push(c.path());
                }
            }
        }
    }
    let story: Vec<&PathBuf> = containers.iter().filter(|c| c.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_uppercase().starts_with("SARC"))).collect();
    let counted: Vec<&PathBuf> = if story.is_empty() { containers.iter().collect() } else { story };
    let newest = counted
        .iter()
        .flat_map(|c| walk_times(c))
        .max();
    (counted.len(), newest)
}

fn walk_times(dir: &Path) -> Vec<SystemTime> {
    let mut out = vec![];
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk_times(&p));
        } else if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
            out.push(t);
        }
    }
    out
}

fn place_of(data: &Path) -> (usize, Option<SystemTime>) {
    backup::saves_of(data).iter().map(|(_, d)| story(d)).fold((0, None), |(n, t), (m, u)| (n + m, t.max(u)))
}

/// What the folders of the ports' data are named for. (The second line since 2026-12-28.)
const PORTS: [&str; 17] = [
    "larp", "vodka", "cmac", "mudskipper", "victory", "darner", "tequila", "yotikz", "kelvaroq",
    "suspect", "mandy", "coroq", "kestrel", "ravana", "clancy", "pengvin", "jinx",
];

fn of_a_port(folder: &str) -> bool {
    let lower = folder.to_ascii_lowercase();
    PORTS.iter().any(|port| lower.contains(port))
}

/// Other installs' saves: the other engine's data folder, then every `data` folder one or
/// two levels under a local folder named for a port ([`PORTS`]). Read only. The roaming
/// folder too since 2026-12-26: some ports keep theirs there.
fn sources(root: &Path, data: &Path, c: &Choices) -> Vec<Place> {
    let mut candidates = vec![(amd_engine_saves(c, root), "Mudskipper".to_owned())];
    let local = root.parent().map(Path::to_path_buf);
    // (Beside the local one, as Windows has them.)
    let roaming = local.as_deref().and_then(Path::parent).map(|p| p.join("Roaming"));
    for base in local.into_iter().chain(roaming) {
        for e in fs::read_dir(base).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !of_a_port(&name) || !e.path().is_dir() {
                continue;
            }
            candidates.push((e.path().join("data"), name.clone()));
            for sub in fs::read_dir(e.path()).into_iter().flatten().flatten() {
                if sub.path().is_dir() {
                    candidates.push((sub.path().join("data"), name.clone()));
                }
            }
        }
    }
    let mut out: Vec<Place> = vec![];
    for (path, label) in candidates {
        if path == data || out.iter().any(|p| p.path == path) || !path.is_dir() {
            continue;
        }
        let (slots, newest) = place_of(&path);
        if !backup::saves_of(&path).is_empty() {
            out.push(Place { label, path, slots, newest, reason: "" });
        }
    }
    out
}

fn backups(root: &Path, engine: &str) -> Vec<Place> {
    let mut out = vec![];
    for (base, marker, reason) in [
        ("manual-backups", Some("complete"), "launcher.saves.reason.manual"),
        ("save-backups", Some("fingerprint.txt"), "launcher.saves.reason.play"),
        ("save-backups/set-aside", None, "launcher.saves.reason.aside"),
    ] {
        for e in fs::read_dir(root.join(base).join(engine)).into_iter().flatten().flatten() {
            let p = e.path();
            if marker.is_none_or(|m| p.join(m).is_file()) && !backup::saves_of(&p).is_empty() {
                let (slots, newest) = place_of(&p);
                out.push(Place { label: e.file_name().to_string_lossy().into_owned(), path: p, slots, newest, reason });
            }
        }
    }
    out.sort_by(|a, b| b.label.cmp(&a.label));
    out
}

/// The folder of CMAC's data folder its Photo Mode pictures go to.
const PHOTO_FOLDER: &str = "screenshots";

/// The Photo Mode pictures' folder under `data` and the PNG files in it
/// (2026-12-22). Read only; the folder need not be there yet.
fn photos_of(data: &Path) -> (PathBuf, usize) {
    let dir = data.join(PHOTO_FOLDER);
    let pictures = fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("png"))).count();
    (dir, pictures)
}

pub(super) fn refresh(c: &Choices) {
    let (Ok(root), Some(config)) = (home(), config()) else {
        return;
    };
    let (engine, data) = saves_place(&root);
    let (slots, newest) = place_of(&data);
    let switch = "CMAC_NO_MODS";
    let settings = c.settings(false);
    let installer = installer_on(&settings);
    let zipped = own_mods(&config).filter(|_| installer).map(|mods| zipped::list(&config, &mods)).unwrap_or_default();
    let forced = settings.get(switch).cloned().or_else(|| std::env::var(switch).ok()).is_some_and(|v| v.trim() == "1").then_some(switch);
    // (Always on since 2026-12-25, the owner: (words left out)
    //; one turned off by an earlier version is on again.)
    if !cfg!(test) {
        let _ = fs::remove_file(config.join("native-mods.disabled"));
    }
    let native = forced.is_none();
    let extra = extra_mods(&config);
    let folders = scan(&native_dirs(&config, extra.as_deref()), native);
    let vise = vise_state(crate::mods::vise_dir(), super::super::cmac::pack::carries_vise());
    let mut warnings = vec![];
    for m in folders.iter().flat_map(|f| &f.files) {
        if let Some(key) = m.health.and_then(Health::warning) {
            warnings.push(mudskipper_core::i18n::format(key, &[&m.name]));
        }
    }
    if vise.changed {
        warnings.push(t("launcher.mods.warn.vise").to_owned());
    }
    LIB.set(Library {
        sources: sources(&root, &data, c),
        backups: backups(&root, engine),
        photos: Some(photos_of(&data)),
        slots,
        newest,
        folders,
        native,
        forced,
        extra,
        own: own_mods(&config),
        installer,
        zipped,
        vise,
        warnings,
    });
}

/// VISE ready for a play run (2026-12-18): the kit this program carries
/// copied into the VISE folder where a file is not there yet (the player's
/// own files, changed or parked, are left alone), and the menu's opening
/// keys written where VISE has no settings yet: Insert, and RB + D-pad
/// left on a controller (`vise-menu`'s `toggle_vk` 0x2D and `gamepad_combo`
/// 0, its own defaults, kept explicit). Quick once it is in place.
pub(in crate::launcher) fn vise_ready() {
    let Some(dir) = crate::mods::vise_dir() else { return };
    if let Err(e) = vise_kit(&dir) {
        tracing::warn!(error = %e, dir = %dir.display(), "VISE: the kit could not be put in place");
    }
}

/// The files of the `kit` put into `dir` where they are not there yet, the player's own left
/// alone. Each is written beside its place first and the runtime comes last (2026-12-30): where
/// the runtime is, all of it is. Not `new`: a kit that an earlier launcher put there only in part.
/// It wrote the files in the kit's order, so what comes after the last one there was never
/// written; one that is missing before it was taken out by the player and stays out.
fn put_kit(dir: &Path, kit: &[(String, Vec<u8>)], new: bool) -> Result<()> {
    // Parked plugins stay parked.
    let parked = |name: &str| name.strip_prefix("plugins/").is_some_and(|n| dir.join("plugins").join(".disabled").join(n).is_file());
    let there = |name: &str| under(dir, name).exists() || parked(name);
    let last = kit.iter().rposition(|(name, _)| there(name));
    let from = if new { 0 } else { last.map_or(0, |n| if is_cut(dir, &kit[n]) { n } else { n + 1 }) };
    let mut files: Vec<_> = kit[from..].iter().filter(|file| !there(&file.0) || (!new && is_cut(dir, file))).collect();
    files.sort_by_key(|(name, _)| name == VISE_CORE.0);
    files.into_iter().try_for_each(|(name, bytes)| put_whole(&under(dir, name), bytes))
}

/// Whether the kit's file is in `dir` with its first part alone.
fn is_cut(dir: &Path, (name, bytes): &(String, Vec<u8>)) -> bool {
    fs::read(under(dir, name)).is_ok_and(|have| have.len() < bytes.len() && bytes.starts_with(&have))
}

/// Writes the file `to`, all of it or nothing.
fn put_whole(to: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let done = fs::File::create(&part)
        .and_then(|mut file| {
            std::io::Write::write_all(&mut file, bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&part, to));
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    Ok(done?)
}

fn vise_kit(dir: &Path) -> Result<()> {
    // (Asked for by the launcher's start, by Play and by an install: one after the other.)
    static KIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = KIT.lock().unwrap_or_else(|e| e.into_inner());
    let new = !dir.join(VISE_CORE.0).is_file();
    // (2026-12-28: the version an earlier launcher put there goes on to this one's by itself.)
    if !new && super::super::cmac::pack::carries_vise() && vise_swap::ours_before(dir) {
        vise_swap::update(dir, &local_stamp(SystemTime::now()), &super::super::cmac::pack::vise_files()?, &vise_swap::stock())?;
        tracing::info!(dir = %dir.display(), "VISE: updated to the version this launcher comes with");
    }
    // (Its notices are the last files of the kit: a quick look, for the kit has to be unpacked.)
    if !new && !dir.join("notices").join("VISE.txt").is_file() && super::super::cmac::pack::carries_vise() {
        let kit = super::super::cmac::pack::vise_files()?;
        if digest_is(&dir.join(VISE_CORE.0), VISE_CORE.1) || kit.iter().any(|file| file.0 == VISE_CORE.0 && is_cut(dir, file)) {
            put_kit(dir, &kit, false)?;
        }
    }
    if !new && lacks_library(dir) && super::super::cmac::pack::carries_vise() {
        let lib = lib_dir(dir);
        fs::create_dir_all(&lib)?;
        for (name, bytes) in super::super::cmac::pack::vise_files()? {
            if let Some(to) = name.strip_prefix("scripts/lib/").map(|file| lib.join(file))
                && !to.exists()
            {
                put_whole(&to, &bytes)?;
            }
        }
    }
    if new && super::super::cmac::pack::carries_vise() {
        put_kit(dir, &super::super::cmac::pack::vise_files()?, true)?;
        fs::create_dir_all(dir.join("scripts"))?;
    }
    no_reminder(dir)?;
    seed_settings(dir)
}

/// VISE's own look for a newer version, at every start, off where nothing is said of it: this
/// launcher brings its versions, and the reminder in the game would send the player elsewhere.
/// (A VISE the player put there themselves is left as it is.)
fn no_reminder(dir: &Path) -> Result<()> {
    let file = dir.join("vise.ini");
    let Ok(ini) = fs::read_to_string(&file) else { return Ok(()) };
    let said = ini.lines().filter_map(|l| l.split_once('=')).any(|(k, _)| ["update_reminder", "check_updates"].iter().any(|key| k.trim().eq_ignore_ascii_case(key)));
    let Some(head) = ini.lines().find(|l| l.trim().eq_ignore_ascii_case("[vise]")).filter(|_| !said && digest_is(&dir.join(VISE_CORE.0), VISE_CORE.1)) else { return Ok(()) };
    let end = if ini.contains("\r\n") { "\r\n" } else { "\n" };
    put_whole(&file, ini.replacen(head, &format!("{head}{end}update_reminder = false"), 1).as_bytes())?;
    Ok(())
}

/// Where VISE's scripts find its library.
fn lib_dir(dir: &Path) -> PathBuf {
    let ini = fs::read_to_string(dir.join("vise.ini")).unwrap_or_default();
    dir.join(ini_dir(&ini, "scripts_dir", "scripts")).join("lib")
}

/// Whether the VISE in `dir` is the one this launcher carries, without all of its script library:
/// the launchers before 2.2.5-rc.9 left that out. (Another version's library is its own.)
fn lacks_library(dir: &Path) -> bool {
    let lib = lib_dir(dir);
    VISE_LIB.iter().any(|name| !lib.join(name).is_file()) && digest_is(&dir.join(VISE_CORE.0), VISE_CORE.1)
}

/// VISE's menu settings beside `vise-menu.asi`, where there are none yet.
fn seed_settings(dir: &Path) -> Result<()> {
    let plugins = dir.join("plugins");
    let file = plugins.join("vise-menu-settings.json");
    if dir.join(VISE_CORE.0).is_file() && plugins.is_dir() && !file.exists() {
        fs::write(file, br#"{"ui":{"toggle_vk":45,"gamepad_enabled":true,"gamepad_combo":0}}"#)?;
    }
    Ok(())
}

fn hit(a: Action) -> Own {
    Own::Hub(hub::Action::Library(a))
}

/// What sits at a row's right.
enum Ctl<'a> {
    None,
    Switch(bool, bool, Action),
    Buttons(Vec<(Button<'a>, Action)>),
    /// Buttons, and a switch at the right of them (2026-12-24).
    Both(Vec<(Button<'a>, Action)>, bool, bool, Action),
    /// The whole row opens or closes a part ([`Fold`]).
    Press(Fold),
}

/// A folded part's own row: its name, a word beside it, and the arrow.
fn fold_row<'a>(name: &'a str, tag: &'a str, f: Fold) -> (Row<'a>, Ctl<'a>) {
    let row = Row::new(name).chevron(unfolded(f));
    (if tag.is_empty() { row } else { row.tag(tag, Tone::Idle) }, Ctl::Press(f))
}

/// Rows in one card: measured, the card drawn, then the rows and their controls.
fn group(ui: &mut Ui, x: i32, at: &mut i32, w: i32, rows: Vec<(Row<'_>, Ctl<'_>)>) {
    let inner = w - 36;
    let rows: Vec<(Row<'_>, Ctl<'_>)> = rows
        .into_iter()
        .map(|(r, c)| {
            let wide = |b: &[(Button<'_>, Action)]| b.iter().map(|(b, _)| ui.button_w(b) + 8).sum::<i32>();
            let width = match &c {
                Ctl::None | Ctl::Press(_) => 0,
                Ctl::Switch(..) => SWITCH_W + 8,
                Ctl::Buttons(b) => wide(b),
                Ctl::Both(b, ..) => wide(b) + SWITCH_W + 8,
            };
            (if width > 0 { r.right(width) } else { r }, c)
        })
        .collect();
    let n = rows.len();
    let h: i32 = rows.iter().map(|(r, _)| ui.row_h(inner, r)).sum::<i32>() + 8;
    if ui.visible(*at, h) {
        ui.card([x, *at, w, h]);
    }
    let mut y = *at + 4;
    for (i, (r, c)) in rows.into_iter().enumerate() {
        let r = if i + 1 == n { r.last() } else { r };
        if let Ctl::Press(f) = c {
            let row_h = ui.row_h(inner, &r);
            let over = ui.hit([x, y, w, row_h], hit(Action::Fold(f)));
            ui.c.round_argb([x + 6, y, w - 12, row_h], 8, kit::with_alpha(0xffffff, 0.05 * over));
        }
        let p = ui.row(x + 18, y, inner, &r);
        let mut right = x + 18 + inner;
        if let Ctl::Switch(on, enabled, a) | Ctl::Both(_, on, enabled, a) = c {
            right -= SWITCH_W;
            ui.switch([right, y + (p.h - SWITCH_H) / 2, SWITCH_W, SWITCH_H], on, enabled, hit(a));
            right -= 8;
        }
        if let Ctl::Buttons(buttons) | Ctl::Both(buttons, ..) = c {
            for (b, a) in buttons.iter().rev() {
                right = ui.button_right(right, y + (p.h - kit::BUTTON_H) / 2, b, hit(*a));
            }
        }
        y += p.h;
    }
    *at += h + 14;
}

fn slots_text(n: usize) -> String {
    if n == 1 { t("launcher.saves.slot").to_owned() } else { mudskipper_core::i18n::format("launcher.saves.slots", &[&n]) }
}

fn date(time: Option<SystemTime>) -> String {
    time.map(local_stamp).unwrap_or_default()
}

/// [`date`] as a sentence has it, to the minute: "2026-12-18 05:46".
fn when(time: Option<SystemTime>) -> String {
    let stamp = date(time);
    match (stamp.get(..10), stamp.get(11..13), stamp.get(14..16)) {
        (Some(day), Some(hour), Some(minute)) => format!("{day} {hour}:{minute}"),
        _ => stamp.clone(),
    }
}

pub(super) fn draw(ui: &mut Ui, area: Rect, s: &State) {
    let mods = s.page == Page::Mods;
    let [x, y, w, h] = ui.page_header(
        area,
        t(if mods { "launcher.hub.mods" } else { "launcher.heading.saves" }),
        t(if mods { "launcher.mods.sub" } else { "launcher.saves.sub" }),
    );
    let idle = !BUSY.load(Ordering::Acquire);
    ui.button_right(x + w, area[1] + 18, &Button::secondary(t("launcher.mods.refresh")).icon(Icon::Refresh), hit(Action::Refresh));
    let top = ui.scroll_begin(if mods { "hub.mods" } else { "hub.saves" }, [x, y, w + 14, h - 12]);
    let mut at = top;
    LIB.with_borrow(|l| if mods { draw_mods(ui, x, &mut at, w, l, &s.choices, idle) } else { draw_saves(ui, x, &mut at, w, l, s, idle) });
    ui.scroll_end(at - top);
}

fn draw_mods(ui: &mut Ui, x: i32, at: &mut i32, w: i32, l: &Library, c: &Choices, idle: bool) {
    // (Banners since 2026-12-22, `kit::Ui::notice`: text of any length wraps.)
    if !idle {
        *at += ui.notice([x, *at, w], Tone::Busy, "", t("launcher.mods.busy")) + 12;
    }
    if let Some(switch) = l.forced {
        *at += ui.notice([x, *at, w], Tone::Warn, "", &tf("launcher.mods.forced", &[&switch])) + 14;
    }
    if !l.warnings.is_empty() {
        *at += ui.notice([x, *at, w], Tone::Warn, t("launcher.mods.check"), &l.warnings.join("\n")) + 14;
    }
    draw_vise(ui, x, at, w, &l.vise, idle);
    draw_own(ui, x, at, w, l, idle);
    // Add-on data packs (2026-12-19): files served over the game's own.
    super::addon_packs::draw_packs(ui, x, at, w, c, idle);
    draw_advanced(ui, x, at, w, l, idle);
}

/// VISE: on or off, and nothing else (2026-12-25, the owner: (words left out)
///). Its parts are under Advanced.
fn draw_vise(ui: &mut Ui, x: i32, at: &mut i32, w: i32, v: &Vise, idle: bool) {
    let state = if v.installed {
        t("launcher.mods.vise.keys")
    } else if v.carried {
        t("launcher.mods.vise.missing")
    } else {
        t("launcher.mods.vise.absent")
    };
    // (Not there yet: it goes on with the next Play, and shows so.)
    let on = v.on || (!v.installed && v.carried);
    let row = Row::new("VISE").dot(if on { Tone::Good } else { Tone::Idle }, false).text(state);
    group(ui, x, at, w, vec![(row, Ctl::Switch(on, idle && v.installed, Action::Vise))]);
}

/// The player's own mods: one way in, then each with a switch.
fn draw_own(ui: &mut Ui, x: i32, at: &mut i32, w: i32, l: &Library, idle: bool) {
    let mut ways = vec![(Button::secondary(t("launcher.mods.import.folder")).icon(Icon::Folder).enabled(idle), Action::ModFolder)];
    if l.installer {
        ways.push((Button::secondary(t("launcher.mods.import.file")).icon(Icon::Add).enabled(idle), Action::ModFile));
    }
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![(Row::new(t("launcher.mods.import")).text(t("launcher.mods.import.text")), Ctl::Buttons(ways))];
    let counts: Vec<String> = l.zipped.iter().map(|m| tf("launcher.mods.zip.files", &[&m.files.len()])).collect();
    for (i, (m, count)) in l.zipped.iter().zip(&counts).enumerate() {
        let mut r = Row::new(&m.name).tag(count, Tone::Idle);
        if m.on && !l.native {
            r = r.tag(t("launcher.mods.inactive"), Tone::Idle);
        }
        let remove = Button::quiet(t("launcher.pop.parts.remove_go")).enabled(idle);
        rows.push((r, Ctl::Both(vec![(remove, Action::ZipRemove(i))], m.on, idle, Action::ZipToggle(i))));
    }
    // Files put into a mods folder by hand (those of a mod above are its own).
    for (fi, f) in l.folders.iter().enumerate() {
        for (mi, m) in f.files.iter().enumerate() {
            if l.own.as_deref() == Some(f.path.as_path()) && l.zipped.iter().any(|z| z.files.iter().any(|rel| rel.eq_ignore_ascii_case(&m.name))) {
                continue;
            }
            let mut r = Row::new(&m.name);
            if let Some(hl) = m.health {
                r = r.tag(hl.word(), if hl == Health::Inactive { Tone::Idle } else { Tone::Warn });
            }
            let locked = m.health == Some(Health::Conflict);
            rows.push((r, Ctl::Switch(m.on, idle && !locked, Action::Toggle(fi, mi))));
        }
    }
    if rows.len() == 1 {
        rows.push((Row::new(t("launcher.mods.none")).enabled(false), Ctl::None));
    }
    group(ui, x, at, w, rows);
}

/// Everything few players need, folded at the page's end (2026-12-25, the
/// owner: (words left out)
///): the mods folders, the extra one, VISE's parts, the packs'
/// folder and the log.
fn draw_advanced(ui: &mut Ui, x: i32, at: &mut i32, w: i32, l: &Library, idle: bool) {
    group(ui, x, at, w, vec![fold_row(t("launcher.hub.advanced"), "", Fold::Advanced)]);
    if !unfolded(Fold::Advanced) {
        return;
    }
    let open = || Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder).enabled(idle);
    let paths: Vec<String> = l.folders.iter().map(|f| f.path.display().to_string()).collect();
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![];
    for (i, (_, path)) in l.folders.iter().zip(&paths).enumerate().filter(|(_, (f, _))| !f.extra) {
        rows.push((Row::new(t("launcher.mods.folder")).note(path), Ctl::Buttons(vec![(open(), Action::OpenMods(i))])));
    }
    // The extra folder: another port's "Optional. Mods here load first."; ours load it
    // last.
    let mut b = vec![];
    if l.extra.is_some() {
        b.push((Button::quiet(t("launcher.mods.clear")).enabled(idle), Action::Clear));
    }
    b.push((Button::secondary(t("launcher.mods.browse")).enabled(idle), Action::Browse));
    let extra_path = l.extra.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    rows.push((Row::new(t("launcher.mods.extra")).text(t("launcher.mods.extra_note")).note(&extra_path), Ctl::Buttons(b)));
    rows.push((Row::new(t("launcher.mods.addons")), Ctl::Buttons(vec![(open(), Action::OpenAddons)])));
    rows.push((Row::new(t("launcher.mods.footer")), Ctl::Buttons(vec![(Button::secondary(t("launcher.logs.button")).icon(Icon::Page), Action::Logs)])));
    group(ui, x, at, w, rows);
    draw_vise_parts(ui, x, at, w, &l.vise, l.installer, idle);
}

/// VISE's version, plugins and scripts (under Advanced since 2026-12-25).
fn draw_vise_parts(ui: &mut Ui, x: i32, at: &mut i32, w: i32, v: &Vise, installer: bool, idle: bool) {
    if !v.installed {
        return;
    }
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![];
    // Another version than ours can be updated, and an update taken back
    // (2026-12-24, `vise_swap`).
    let state = if v.changed { t("launcher.mods.warn.vise") } else { "" };
    if installer && v.changed && v.carried {
        let update = Button::secondary(t("launcher.mods.vise.update")).icon(Icon::Refresh).enabled(idle);
        rows.push((Row::new("VISE").text(state), Ctl::Buttons(vec![(update, Action::ViseUpdate)])));
    } else if installer && !v.changed && v.back {
        rows.push((Row::new("VISE"), Ctl::Buttons(vec![(Button::quiet(t("launcher.pop.undo.go")).enabled(idle), Action::ViseBack)])));
    } else if v.changed {
        rows.push((Row::new("VISE").text(state), Ctl::None));
    }
    let inactive = t("launcher.mods.inactive");
    let folder = || Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder).enabled(idle);
    let plugins = format!("VISE: {}", t("launcher.mods.plugins"));
    rows.push((Row::new(&plugins), Ctl::Buttons(vec![(folder(), Action::OpenPlugins)])));
    for (i, (name, _, on)) in v.plugins.iter().enumerate() {
        let mut r = Row::new(name);
        if *on && !v.on {
            r = r.tag(inactive, Tone::Idle);
        }
        rows.push((r, Ctl::Switch(*on, idle, Action::Plugin(i))));
    }
    let mut notes = vec![];
    if !v.luau {
        notes.push(t("launcher.mods.scripts_need"));
    }
    if !v.watch {
        notes.push(t("launcher.mods.watch_off"));
    }
    let notes = notes.join(" ");
    let scripts = format!("VISE: {}", t("launcher.mods.scripts"));
    rows.push((Row::new(&scripts).text(&notes), Ctl::Buttons(vec![(folder(), Action::OpenScripts)])));
    for (i, (name, _, on)) in v.scripts.iter().enumerate() {
        let mut r = Row::new(name);
        if *on && (!v.on || !v.luau) {
            r = r.tag(inactive, Tone::Idle);
        }
        rows.push((r, Ctl::Switch(*on, idle, Action::Script(i))));
    }
    group(ui, x, at, w, rows);
}

/// The Saves page: the saves in use, one way to import others, and the backups
/// and Photo Mode pictures folded under them. (Three sections with their
/// explanations and paths from 2026-12-19 to 2026-12-25; the owner: (words left out)
///, (words left out), (words left out)
///.)
fn draw_saves(ui: &mut Ui, x: i32, at: &mut i32, w: i32, l: &Library, s: &State, idle: bool) {
    let c = &s.choices;
    // What the next Play does, before anything else.
    if c.import_save || c.fresh_game {
        let what = t(if c.import_save { "launcher.saves.pending" } else { "launcher.fresh_game.short" });
        group(ui, x, at, w, vec![(
            Row::new(t("launcher.hub.pending")).dot(Tone::Busy, false).text(what),
            Ctl::Buttons(vec![(Button::secondary(t("launcher.recommend.review.cancel")).enabled(idle), Action::Cancel)]),
        )]);
    }
    // The newest save found elsewhere: named, and offered first where there are none here.
    let newest_source = l.sources.iter().enumerate().filter(|(_, p)| p.newest.is_some()).max_by_key(|(_, p)| p.newest).map(|(i, _)| i);
    let slots = slots_text(l.slots);
    let newest = tf("launcher.saves.newest", &[&when(l.newest)]);
    let open = (Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder), Action::OpenSaves);
    let mut rows: Vec<(Row<'_>, Ctl<'_>)> = vec![];
    if l.slots > 0 {
        rows.push((
            Row::new(t("launcher.saves.in_use")).dot(Tone::Good, false).tag(&slots, Tone::Accent).text(&newest),
            Ctl::Buttons(vec![open, (Button::secondary(t("launcher.hub.copy")).enabled(idle), Action::Backup)]),
        ));
        // (A fresh game only where there is something to set aside.)
        rows.push((
            Row::new(t("launcher.fresh_game.label")),
            Ctl::Buttons(vec![(Button::quiet(t("launcher.saves.fresh")).enabled(idle && !c.fresh_game), Action::Fresh)]),
        ));
    } else {
        rows.push((Row::new(t("launcher.saves.none")).dot(Tone::Idle, false).text(t("launcher.saves.none_text")), Ctl::Buttons(vec![open])));
    }
    let pending = |p: &Path| c.import_save && Path::new(&c.import_from) == p;
    // One button: it opens the saves found on this PC and the way to any other
    // folder; with none found it is the folder question itself.
    let listed = unfolded(Fold::Import) && !l.sources.is_empty();
    let button = if l.slots > 0 { Button::secondary(t("launcher.saves.import")) } else { Button::primary(t("launcher.saves.import")) };
    let way = if l.sources.is_empty() { Action::Pick } else { Action::Fold(Fold::Import) };
    rows.push((
        Row::new(t("launcher.saves.import_one")),
        Ctl::Buttons(vec![(button.icon(if listed { Icon::Up } else { Icon::Add }).enabled(idle), way)]),
    ));
    let texts: Vec<(String, String)> = l
        .sources
        .iter()
        .map(|p| {
            let mut line = tf("launcher.saves.newest", &[&when(p.newest)]);
            if p.newest.is_some() && p.newest < l.newest {
                line = format!("{line} · {}", t("launcher.saves.older"));
            }
            (slots_text(p.slots), line)
        })
        .collect();
    if listed {
        for (i, (p, (slots, line))) in l.sources.iter().zip(&texts).enumerate() {
            let mut r = Row::new(&p.label).dot(if p.newest.is_some() && p.newest < l.newest { Tone::Warn } else { Tone::Good }, false).tag(slots, Tone::Idle);
            if pending(&p.path) {
                r = r.tag(t("launcher.hub.pending"), Tone::Busy);
            } else if Some(i) == newest_source && l.sources.len() > 1 {
                r = r.tag(t("launcher.saves.newest_tag"), Tone::Accent);
            }
            rows.push((r.text(line), Ctl::Buttons(vec![(Button::secondary(t("launcher.saves.import_this")).enabled(idle && !pending(&p.path)), Action::Import(i))])));
        }
        // Any other folder: a USB drive, an old install, a copy sent by a friend.
        rows.push((Row::new(t("launcher.saves.other")), Ctl::Buttons(vec![(Button::secondary(t("launcher.saves.pick")).icon(Icon::Folder).enabled(idle), Action::Pick)])));
    }
    group(ui, x, at, w, rows);
    // Backups, newest first.
    let count = l.backups.len().to_string();
    let texts: Vec<String> = l.backups.iter().map(|b| format!("{} · {}", slots_text(b.slots), t(b.reason))).collect();
    let mut rows = vec![fold_row(t("launcher.saves.backups"), &count, Fold::Backups)];
    if unfolded(Fold::Backups) {
        for (i, (b, line)) in l.backups.iter().zip(&texts).enumerate() {
            let mut r = Row::new(&b.label);
            if pending(&b.path) {
                r = r.tag(t("launcher.hub.pending"), Tone::Busy);
            }
            rows.push((
                r.text(line),
                Ctl::Buttons(vec![
                    (Button::quiet("").icon(Icon::Folder), Action::OpenBackup(i)),
                    (Button::secondary(t("launcher.saves.restore")).enabled(idle && !pending(&b.path)), Action::Restore(i)),
                ]),
            ));
        }
        if l.backups.is_empty() {
            rows.push((Row::new(t("launcher.saves.no_backups")).enabled(false), Ctl::None));
        }
    }
    group(ui, x, at, w, rows);
    // The game's Photo Mode pictures.
    if let Some((_, pictures)) = &l.photos {
        let count = pictures.to_string();
        let mut rows = vec![fold_row(t("launcher.saves.photos"), &count, Fold::Photos)];
        if unfolded(Fold::Photos) {
            rows.push((
                Row::new(t("launcher.saves.photos_folder")),
                Ctl::Buttons(vec![(Button::secondary(t("launcher.runtimes.open_folder")).icon(Icon::Folder), Action::OpenPhotos)]),
            ));
        }
        group(ui, x, at, w, rows);
    }
}

// Reject junctions and symlinks before following a tree. A partial copy
// has no completion marker and is never offered as a restore point.
fn checked_tree(path: &Path) -> std::io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if m.file_attributes() & 0x400 != 0 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    if m.is_dir() {
        for e in fs::read_dir(path)? {
            checked_tree(&e?.path())?
        }
    }
    Ok(())
}

fn manual(root: &Path, engine: &str, data: &Path) -> Result<PathBuf> {
    let sources = backup::saves_of(data);
    anyhow::ensure!(!sources.is_empty(), "{}", t("launcher.hub.empty"));
    let parent = root.join("manual-backups").join(engine);
    fs::create_dir_all(&parent)?;
    let dir = parent.join(local_stamp(SystemTime::now()));
    fs::create_dir(&dir)?;
    let mut copied = 0;
    for (title, p) in sources {
        checked_tree(&p)?;
        copied += backup::copy_tree(&p, &dir.join(title).join("saves"))?;
    }
    anyhow::ensure!(copied > 0, "{}", t("launcher.hub.empty"));
    fs::write(dir.join("complete"), b"1")?;
    Ok(dir)
}

fn toggle(path: &Path) -> Result<()> {
    if path.is_file() {
        fs::remove_file(path)?
    } else {
        fs::File::create_new(path)?;
    }
    Ok(())
}

/// `from` moved to `to`, never over a file already there: the same name on and off is a
/// conflict to sort by hand.
fn move_new(from: &Path, to: &Path) -> Result<()> {
    anyhow::ensure!(!to.exists(), "{}", mudskipper_core::i18n::format("launcher.mods.warn.conflict", &[&to.display()]));
    anyhow::ensure!(fs::symlink_metadata(from)?.file_attributes() & 0x400 == 0, "{}", from.display());
    fs::rename(from, to)?;
    Ok(())
}

/// Each of `moves` in turn ([`move_new`]), or none: where one fails, those
/// before it are moved back (2026-12-24, [`zipped`] and [`vise_swap`]).
fn move_all(moves: &[(PathBuf, PathBuf)]) -> Result<()> {
    for (i, (from, to)) in moves.iter().enumerate() {
        if let Err(e) = move_new(from, to) {
            for (from, to) in moves[..i].iter().rev() {
                let _ = fs::rename(to, from);
            }
            return Err(e);
        }
    }
    Ok(())
}

/// `rel`, with `/` between its parts, under `dir`.
fn under(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(dir.to_path_buf(), |path, part| path.join(part))
}

/// A path in `dir` where nothing is yet: `name` and `end`, else with a number.
fn fresh(dir: &Path, name: &str, end: &str) -> PathBuf {
    let mut path = dir.join(format!("{name}{end}"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{name} ({n}){end}"));
    }
    path
}

/// Removes the folders that `files` (each a path under `dir`, as [`under`]
/// takes it) stood in, where nothing is left in them; never a link, nor `dir`.
fn tidy<'a>(dir: &Path, files: impl Iterator<Item = &'a str>) {
    for mut rel in files {
        while let Some((folder, _)) = rel.rsplit_once('/') {
            let at = under(dir, folder);
            if fs::symlink_metadata(&at).is_ok_and(|m| m.file_attributes() & 0x400 == 0) {
                let _ = fs::remove_dir(&at);
            }
            rel = folder;
        }
    }
}

/// A mod on or off: `name` and `name.disabled`.
fn flip_mod(m: &ModFile) -> Result<()> {
    let dir = m.path.parent().unwrap_or(Path::new("."));
    if m.on { move_new(&m.path, &dir.join(format!("{}.disabled", m.name))) } else { move_new(&m.path, &dir.join(&m.name)) }
}

/// A VISE plugin or script on or off: in its folder or in `.disabled` there.
fn flip_parked(dir: &Path, name: &str, path: &Path, on: bool) -> Result<()> {
    if on {
        fs::create_dir_all(dir.join(".disabled"))?;
        move_new(path, &dir.join(".disabled").join(name))
    } else {
        move_new(path, &dir.join(name))
    }
}

/// A folder of the player's own: no drive's top, and none of Windows' or the
/// programs'.
fn own_folder(dir: &Path) -> bool {
    let lower = dir.to_string_lossy().to_ascii_lowercase();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_ascii_lowercase();
    dir.is_absolute() && dir.parent().is_some() && !lower.starts_with(&windows) && !lower.contains(r"\program files")
}

/// An extra folder another port would refuse: a system folder, or one with the game or a
/// program in it.
fn extra_ok(dir: &Path) -> bool {
    own_folder(dir) && !fs::read_dir(dir).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")))
}

fn perform(window: HWND, a: Action) -> Result<()> {
    let root = home()?;
    let Some(config) = config() else {
        return Ok(());
    };
    let mut c = chosen(window);
    let (engine, data) = saves_place(&root);
    let open = |folder: PathBuf| -> Result<()> {
        fs::create_dir_all(&folder)?;
        if !open_folder(window, &folder) {
            ask::tell(window, folder_box(&folder))
        }
        Ok(())
    };
    match a {
        Action::Refresh => {}
        Action::Logs => open_logs(window),
        Action::Fold(f) => fold(f, !unfolded(f)),
        Action::Toggle(f, m) => {
            if let Some(m) = LIB.with_borrow(|l| l.folders.get(f).and_then(|f| f.files.get(m)).cloned()) {
                flip_mod(&m)?
            }
        }
        Action::OpenMods(f) => {
            if let Some(dir) = LIB.with_borrow(|l| l.folders.get(f).map(|f| f.path.clone())) {
                open(dir)?
            }
        }
        Action::Browse => {
            if let Some(dir) = pick_folder(window, t("launcher.mods.extra")) {
                anyhow::ensure!(extra_ok(Path::new(&dir)), "{}", t("launcher.mods.extra_bad"));
                if ask::yes(window, trust_box(&dir)) {
                    fs::create_dir_all(&config)?;
                    fs::write(config.join("native-mods.txt"), dir)?;
                }
            }
        }
        Action::Clear => {
            let _ = fs::remove_file(config.join("native-mods.txt"));
        }
        Action::ModFolder | Action::ModFile => {
            let Some(mods) = own_mods(&config) else { return Ok(()) };
            let from = if a == Action::ModFolder {
                pick_folder(window, t("launcher.mods.import"))
            } else {
                pick_file(window, "*.zip, *.asi, *.dll\0*.zip;*.asi;*.dll\0", t("launcher.mods.import"))
            };
            let Some(from) = from.map(PathBuf::from) else { return Ok(()) };
            // (What is shown is what is installed: it is read once.)
            let files = if a == Action::ModFolder {
                anyhow::ensure!(own_folder(&from), "{}", t("launcher.mods.extra_bad"));
                zipped::read_folder(&from)?
            } else if from.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")) {
                addons::read_zip(&from)?
            } else {
                vec![(from.file_name().unwrap_or_default().to_string_lossy().into_owned(), fs::read(&from)?)]
            };
            // (VISE's plugins and scripts go to VISE's folders, as from the Marketplace, 2026-12-29.)
            let (place, plan) = shop::look(&zipped::name_of(&from), files)?;
            if place == shop::Place::Mods {
                zipped::check_free(&plan, &mods)?;
            }
            if ask::yes(window, zip_box(&plan)) {
                shop::put_in(place, &plan, None)?;
                ask::toast(window, Tone::Good, &tf("launcher.mods.zip.installed", &[&plan.name]));
            }
        }
        Action::ZipToggle(i) => {
            if let (Some(m), Some(mods)) = (LIB.with_borrow(|l| l.zipped.get(i).cloned()), own_mods(&config)) {
                zipped::set(&m, &mods, !m.on)?
            }
        }
        Action::ZipRemove(i) => {
            if let (Some(m), Some(mods)) = (LIB.with_borrow(|l| l.zipped.get(i).cloned()), own_mods(&config))
                && ask::yes(window, zip_remove_box(&m.name))
            {
                zipped::remove(&m, &config, &mods, &local_stamp(SystemTime::now()))?;
                ask::toast(window, Tone::Good, &tf("launcher.mods.zip.removed", &[&m.name]));
            }
        }
        Action::Vise => {
            if let Some(dir) = LIB.with_borrow(|l| l.vise.dir.clone()) {
                toggle(&dir.join("disabled"))?
            }
        }
        Action::ViseUpdate => {
            if let Some(dir) = LIB.with_borrow(|l| l.vise.dir.clone())
                && ask::yes(window, vise_update_box())
            {
                vise_swap::update(&dir, &local_stamp(SystemTime::now()), &cmac::pack::vise_files()?, &vise_swap::stock())?;
                vise_swap::stay(&dir, false);
                ask::toast(window, Tone::Good, t("launcher.mods.vise.updated"));
            }
        }
        Action::ViseBack => {
            if let Some(dir) = LIB.with_borrow(|l| l.vise.dir.clone())
                && ask::yes(window, vise_back_box())
            {
                vise_swap::put_back(&dir, &local_stamp(SystemTime::now()), &cmac::pack::vise_files()?, &vise_swap::stock())?;
                vise_swap::stay(&dir, true);
            }
        }
        Action::Plugin(i) | Action::Script(i) => {
            let item = LIB.with_borrow(|l| {
                let (dir, list) = if matches!(a, Action::Plugin(_)) { (&l.vise.plugins_dir, &l.vise.plugins) } else { (&l.vise.scripts_dir, &l.vise.scripts) };
                list.get(i).map(|(n, p, on)| (dir.clone(), n.clone(), p.clone(), *on))
            });
            if let Some((dir, name, path, on)) = item {
                flip_parked(&dir, &name, &path, on)?
            }
        }
        Action::OpenPlugins => open(LIB.with_borrow(|l| l.vise.plugins_dir.clone()))?,
        Action::OpenScripts => open(LIB.with_borrow(|l| l.vise.scripts_dir.clone()))?,
        Action::OpenAddons => {
            if let Some(root) = mudskipper_menu::addon_data::root() {
                open(root)?
            }
        }
        Action::OpenSaves => open(data)?,
        // (Made where it is not there yet: `open` does, so the button shows
        // the folder before the first picture too.)
        Action::OpenPhotos => {
            if let Some(dir) = LIB.with_borrow(|l| l.photos.as_ref().map(|(dir, _)| dir.clone())) {
                open(dir)?
            }
        }
        Action::OpenBackup(i) => {
            if let Some(p) = LIB.with_borrow(|l| l.backups.get(i).map(|b| b.path.clone())) {
                open(p)?
            }
        }
        // (Said for a few seconds, not in a box: 2026-12-19, the owner's (words left out).)
        Action::Backup => {
            let made = manual(&root, engine, &data)?;
            ask::toast(window, Tone::Good, &tf("launcher.saves.backed_up", &[&made.file_name().unwrap_or(made.as_os_str()).to_string_lossy()]));
        }
        Action::Fresh => {
            if ask::yes(window, fresh_box()) {
                if !backup::saves_of(&data).is_empty() {
                    manual(&root, engine, &data)?;
                }
                // 2026-12-17. Use the same one-shot choice as earlier builds.
                toggle_saves(window, What::FreshGame);
                saved(window);
            }
        }
        Action::Cancel => {
            c.fresh_game = false;
            c.import_save = false;
            c.import_from.clear();
            show(window, c);
            saved(window)
        }
        Action::Restore(_) | Action::Import(_) | Action::Pick => {
            let (src, question) = match a {
                Action::Restore(i) => (LIB.with_borrow(|l| l.backups.get(i).map(|b| b.path.clone())), restore_box()),
                Action::Import(i) => {
                    let Some((path, asked)) = LIB.with_borrow(|l| l.sources.get(i).map(|p| (p.path.clone(), import_box(l, p)))) else { return Ok(()) };
                    (Some(path), asked)
                }
                _ => {
                    let Some(path) = pick_folder(window, t("launcher.pick.save_title")).map(PathBuf::from) else { return Ok(()) };
                    let (slots, newest) = place_of(&path);
                    let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
                    let asked = LIB.with_borrow(|l| import_box(l, &Place { label, path: path.clone(), slots, newest, ..Place::default() }));
                    (Some(path), asked)
                }
            };
            let Some(src) = src else { return Ok(()) };
            let titles = saves::sources(&src).map_err(anyhow::Error::msg)?;
            for (_, p) in &titles {
                checked_tree(p)?;
                anyhow::ensure!(fs::read_dir(p)?.next().is_some(), "{}", t("launcher.hub.empty"));
            }
            if ask::yes(window, question) {
                // Your current saves are backed up first; the move-aside and
                // rollback of `launcher::start` do the rest at the next Play.
                if !backup::saves_of(&data).is_empty() {
                    manual(&root, engine, &data)?;
                }
                c.fresh_game = false;
                c.import_save = true;
                c.import_from = src.display().to_string();
                show(window, c);
                saved(window);
                fold(Fold::Import, false)
            }
        }
    }
    Ok(())
}

/// "Import saves?" sheet as one question: where from, its slots and newest save, the
/// warning where it is older than yours, the backup first.
fn import_box(l: &Library, p: &Place) -> ask::Popup {
    let popup = ask::Popup::question(t("launcher.saves.ask_import"));
    let popup = if p.newest.is_some() && p.newest < l.newest { popup.text(tf("launcher.saves.ask_older", &[&when(l.newest)])) } else { popup };
    popup
        .line(if p.label.is_empty() { slots_text(p.slots) } else { format!("{}  \u{b7}  {}", p.label, slots_text(p.slots)) }, tf("launcher.saves.newest", &[&when(p.newest)]))
        .note(t("launcher.saves.ask_backup"))
        .yes(t("launcher.saves.import_head"))
        .cancel(t("launcher.pop.cancel"))
}

/// [`import_box`] for the sample's other installs ([`sample`] 1): one with
/// older saves than the player's, and one with newer.
#[cfg(test)]
pub(super) fn import_boxes() -> Vec<ask::Popup> {
    sample(1);
    let boxes = LIB.with_borrow(|l| l.sources.iter().map(|p| import_box(l, p)).collect());
    sample(0);
    boxes
}

/// Mods run code: only from a folder the player trusts.
pub(super) fn trust_box(dir: &str) -> ask::Popup {
    ask::Popup::warning(t("launcher.pop.trust.title")).text(t("launcher.hub.trust")).place(dir).yes(t("launcher.pop.trust.go")).cancel(t("launcher.pop.cancel"))
}

/// What a ZIP would put in the mods folder, before anything is written: what
/// loads, what else comes with it and what stays in the ZIP, every file by its
/// name under Details.
fn zip_box(plan: &zipped::Plan) -> ask::Popup {
    let few = |names: &[String]| {
        let more = if names.len() > 6 { ", \u{2026}" } else { "" };
        format!("{}{more}", names.iter().take(6).map(String::as_str).collect::<Vec<_>>().join(", "))
    };
    let mut popup = ask::Popup::question(tf("launcher.mods.zip.ask", &[&plan.name])).text(t("launcher.mods.zip.trust")).line(few(&plan.loads), t("launcher.mods.zip.loads"));
    let others = plan.files.len() - plan.loads.len();
    if others > 0 {
        popup = popup.line(tf("launcher.mods.zip.others", &[&others]), "");
    }
    if !plan.left_out.is_empty() {
        popup = popup.line(tf("launcher.mods.zip.left_out", &[&plan.left_out.len()]), few(&plan.left_out));
    }
    let all: Vec<&str> = plan.files.iter().map(|(rel, _)| rel.as_str()).collect();
    popup.details(all.join("\n")).yes(t("launcher.pop.parts.go")).cancel(t("launcher.pop.cancel"))
}

/// A ZIP's mod out of the mods folder: moved aside, never deleted.
fn zip_remove_box(name: &str) -> ask::Popup {
    ask::Popup::question(tf("launcher.mods.zip.remove", &[&name])).icon(Icon::Delete).text(t("launcher.mods.zip.remove_text")).yes(t("launcher.pop.parts.remove_go")).cancel(t("launcher.pop.cancel"))
}

fn vise_update_box() -> ask::Popup {
    ask::Popup::question(t("launcher.mods.vise.update_ask")).text(t("launcher.mods.vise.update_text")).yes(t("launcher.mods.vise.update")).cancel(t("launcher.pop.cancel"))
}

fn vise_back_box() -> ask::Popup {
    ask::Popup::question(t("launcher.mods.vise.back_ask")).icon(Icon::Clock).text(t("launcher.mods.vise.back_text")).yes(t("launcher.pop.undo.go")).cancel(t("launcher.pop.cancel"))
}

/// The four above for a ZIP with something of everything.
#[cfg(test)]
pub(super) fn mod_boxes() -> [ask::Popup; 4] {
    let file = |name: &str| (name.to_owned(), Vec::new());
    let plan = zipped::Plan {
        name: "Better Lamps 1.2".into(),
        loads: vec!["lamps.asi".into(), "lamps-helper.dll".into()],
        files: vec![file("lamps.ini"), file("lamps/textures/a-lamp-with-a-very-long-name-of-its-own.dds"), file("lamps.asi"), file("lamps-helper.dll")],
        left_out: vec!["Better Lamps/README.txt".into(), "Better Lamps/setup.exe".into()],
    };
    [zip_box(&plan), zip_remove_box(&plan.name), vise_update_box(), vise_back_box()]
}

/// A new story at the next Play: the saves are moved aside, never deleted.
pub(super) fn fresh_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.fresh.title")).text(t("launcher.fresh_game.short")).yes(t("launcher.saves.fresh")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn restore_box() -> ask::Popup {
    ask::Popup::question(t("launcher.pop.restore.title")).icon(Icon::Clock).text(t("launcher.pop.restore.text")).yes(t("launcher.saves.restore")).cancel(t("launcher.pop.cancel"))
}

pub(super) fn act(window: HWND, a: Action) {
    if BUSY.load(Ordering::Acquire) && a != Action::Refresh {
        return;
    }
    if let Err(e) = perform(window, a) {
        let mods = matches!(a, Action::Toggle(..) | Action::OpenMods(_) | Action::Browse | Action::Clear | Action::Vise | Action::Plugin(_) | Action::Script(_) | Action::OpenPlugins | Action::OpenScripts | Action::OpenAddons)
            || matches!(a, Action::ModFolder | Action::ModFile | Action::ZipToggle(_) | Action::ZipRemove(_) | Action::ViseUpdate | Action::ViseBack);
        ask::tell(window, ask::failed(t(if mods { "launcher.pop.failed.mods" } else { "launcher.pop.failed.saves" }), &e));
    }
    refresh(&chosen(window));
    again(window);
}

/// The pages' sample snapshots for the pictures (tests only): 0, nothing at
/// all; 1, several mods (on, off, warnings), VISE with plugins and scripts,
/// saves with other installs and backups; 2, a pending import.
#[cfg(test)]
pub(super) fn sample(n: u32) {
    // (0 as the pages open; else with every folded part open.)
    FOLDS.set([n > 0; 4]);
    let at = |s: &str| PathBuf::from(format!(r"C:\Users\Player\AppData\Local\{s}"));
    let file = |dir: &str, name: &str, on: bool, health: Option<Health>| ModFile { name: name.into(), path: at(dir).join(name), on, health };
    let day = |d: u64| Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_765_000_000 + d * 86_400));
    let lib = if n == 0 {
        Library {
            native: true,
            folders: vec![Folder { path: at(r"mudskipper\cmac-engine\mods"), ..Folder::default() }, Folder { path: at(r"cmac\mods"), ..Folder::default() }],
            installer: true,
            vise: Vise { carried: true, dir: Some(at(r"mudskipper\VISE")), ..Vise::default() },
            ..Library::default()
        }
    } else {
        let mods = r"mudskipper\cmac-engine\mods";
        Library {
            slots: 3,
            newest: day(9),
            native: true,
            folders: vec![
                Folder {
                    path: at(mods),
                    extra: false,
                    files: vec![
                        file(mods, "FPSUnlock.asi", true, None),
                        file(mods, "TrafficTweaks.dll", false, None),
                        file(mods, "OldTrainer.dll", true, Some(Health::Not64)),
                    ],
                },
                Folder { path: at(r"cmac\mods"), extra: false, files: vec![file(r"cmac\mods", "FPSUnlock.asi", true, Some(Health::Shadowed))] },
            ],
            extra: None,
            own: Some(at(r"cmac\mods")),
            installer: true,
            zipped: [("Better Lamps 1.2", true), ("Quiet Horns", false)]
                .map(|(name, on)| zipped::Zipped { name: name.into(), files: vec![format!("{name}.asi"), format!("{name}.ini")], on, ..zipped::Zipped::default() })
                .into(),
            vise: Vise {
                dir: Some(at(r"mudskipper\VISE")),
                installed: true,
                carried: true,
                on: true,
                back: true,
                plugins_dir: at(r"mudskipper\VISE\plugins"),
                scripts_dir: at(r"mudskipper\VISE\scripts"),
                plugins: vec![("vise-luau.asi".into(), PathBuf::new(), true), ("vise-menu.asi".into(), PathBuf::new(), true)],
                scripts: vec![("weather.luau".into(), PathBuf::new(), true), ("teleport.luau".into(), PathBuf::new(), false)],
                luau: true,
                watch: true,
                ..Vise::default()
            },
            warnings: vec![
                mudskipper_core::i18n::format("launcher.mods.warn.not64", &[&"OldTrainer.dll"]),
                mudskipper_core::i18n::format("launcher.mods.warn.shadowed", &[&"FPSUnlock.asi"]),
            ],
            sources: vec![
                Place { label: "vodka".into(), path: at(r"vodka\data"), slots: 2, newest: day(4), reason: "" },
                Place { label: "Mudskipper".into(), path: at(r"mudskipper\data"), slots: 1, newest: day(12), reason: "" },
            ],
            backups: vec![
                Place { label: "2026-12-17 21-04-11".into(), path: PathBuf::new(), slots: 3, newest: day(9), reason: "launcher.saves.reason.manual" },
                Place { label: "2026-12-16 18-30-02".into(), path: PathBuf::new(), slots: 3, newest: day(8), reason: "launcher.saves.reason.play" },
            ],
            photos: Some((at(r"mudskipper\cmac\data").join(PHOTO_FOLDER), 12)),
            forced: None,
        }
    };
    LIB.set(lib);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn manual_backups_copy_saves_and_finish_with_a_marker() {
        let root = temp();
        let root = root.path();
        fs::create_dir_all(root.join("a/saves")).unwrap();
        fs::write(root.join("a/saves/slot"), b"one").unwrap();
        let copy = manual(root, "test", root).unwrap();
        assert_eq!(fs::read(copy.join("a/saves/slot")).unwrap(), b"one");
        assert!(copy.join("complete").is_file());
    }

    #[test]
    fn photo_mode_pictures_are_found_in_the_data_folders_screenshots() {
        let root = temp();
        let data = root.path();
        // Before the first picture: the folder is named, not made, and holds none.
        assert_eq!(photos_of(data), (data.join("screenshots"), 0));
        assert!(!data.join("screenshots").exists());
        fs::create_dir_all(data.join("screenshots")).unwrap();
        fs::write(data.join("screenshots/photo-1-2-0.png"), b"one").unwrap();
        fs::write(data.join("screenshots/photo-3-2-1.PNG"), b"two").unwrap();
        fs::write(data.join("screenshots/notes.txt"), b"no picture").unwrap();
        assert_eq!(photos_of(data), (data.join("screenshots"), 2));
        // A folder of pictures is no save: backups and a fresh game leave it.
        assert!(backup::saves_of(data).is_empty());
    }

    /// A 64-bit DLL's first bytes.
    fn dll64() -> Vec<u8> {
        let mut b = vec![0u8; 0x100];
        b[..2].copy_from_slice(b"MZ");
        b[0x3c] = 0x80;
        b[0x80..0x84].copy_from_slice(b"PE\0\0");
        b[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        b
    }

    #[test]
    fn mods_are_named_parked_and_checked() {
        assert_eq!(mod_name("Menu.DLL"), Some(("Menu.DLL".into(), true)));
        assert_eq!(mod_name("menu.asi.disabled"), Some(("menu.asi".into(), false)));
        assert_eq!(mod_name("menu.dll.off"), Some(("menu.dll".into(), false)));
        assert_eq!(mod_name("notes.txt"), None);
        let root = temp();
        let (a, b) = (root.path().join("a"), root.path().join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let good = dll64();
        let mut x86 = dll64();
        x86[0x84..0x86].copy_from_slice(&0x14cu16.to_le_bytes());
        fs::write(a.join("one.dll"), &good).unwrap();
        fs::write(a.join("two.asi"), &good).unwrap();
        fs::write(a.join("two.asi.disabled"), &good).unwrap();
        fs::write(a.join("old.dll"), &x86).unwrap();
        fs::write(a.join("blank.asi"), b"").unwrap();
        fs::write(a.join("vise_core.dll"), &good).unwrap();
        fs::write(b.join("ONE.dll"), &good).unwrap();
        fs::write(b.join("off.dll.disabled"), &good).unwrap();
        let folders = scan(&[(a.clone(), false), (b.clone(), true)], true);
        let health = |f: usize, name: &str| folders[f].files.iter().find(|m| m.name == name).map(|m| (m.on, m.health));
        assert_eq!(loading(&folders), 1, "only one.dll of the first folder loads without a fault");
        assert_eq!(health(0, "one.dll"), Some((true, None)));
        assert_eq!(health(0, "two.asi"), Some((true, Some(Health::Conflict))));
        assert_eq!(health(0, "old.dll"), Some((true, Some(Health::Not64))));
        assert_eq!(health(0, "blank.asi"), Some((true, Some(Health::Empty))));
        assert_eq!(health(0, "vise_core.dll"), Some((true, Some(Health::Runtime))));
        assert_eq!(health(1, "ONE.dll"), Some((true, Some(Health::Shadowed))));
        assert_eq!(health(1, "off.dll"), Some((false, None)));
        assert!(folders[1].extra);
        // Off with the native loader off.
        let off = scan(&[(a.clone(), false)], false);
        assert_eq!(off[0].files.iter().find(|m| m.name == "one.dll").unwrap().health, Some(Health::Inactive));
        // On and off by renaming, never over another file.
        let one = folders[0].files.iter().find(|m| m.name == "one.dll").unwrap().clone();
        flip_mod(&one).unwrap();
        assert!(a.join("one.dll.disabled").is_file() && !a.join("one.dll").exists());
        let two = folders[0].files.iter().find(|m| m.name == "two.asi" && m.on).unwrap().clone();
        assert!(flip_mod(&two).is_err(), "two.asi.disabled is there already");
        assert!(a.join("two.asi").is_file());
    }

    /// (2026-12-24) ZIP mods and VISE's update are there unless turned off.
    #[test]
    fn the_mod_installer_has_a_switch() {
        let mut settings = std::collections::BTreeMap::new();
        assert!(installer_on(&settings) || std::env::var_os("MUD_MOD_INSTALLER").is_some());
        for (value, on) in [("0", false), (" Off ", false), ("no", false), ("1", true)] {
            settings.insert("MUD_MOD_INSTALLER".to_owned(), value.to_owned());
            assert_eq!(installer_on(&settings), on, "{value}");
        }
    }

    /// (2026-12-24) Several files are moved together or not at all, and the
    /// folders they leave empty go, with nothing else.
    #[test]
    fn files_are_moved_together_and_leave_no_empty_folders() {
        let root = temp();
        let dir = root.path();
        fs::create_dir_all(dir.join("a/b/c")).unwrap();
        fs::write(dir.join("a/b/c/one"), b"1").unwrap();
        fs::write(dir.join("a/two"), b"2").unwrap();
        fs::write(dir.join("there"), b"mine").unwrap();
        let (one, two) = (under(dir, "a/b/c/one"), under(dir, "a/two"));
        assert!(move_all(&[(one.clone(), dir.join("moved")), (two.clone(), dir.join("there"))]).is_err());
        assert!(one.is_file() && two.is_file() && !dir.join("moved").exists());
        assert_eq!(fs::read(dir.join("there")).unwrap(), b"mine");
        assert_eq!(fresh(dir, "there", ""), dir.join("there (2)"));
        move_all(&[(one, dir.join("moved"))]).unwrap();
        tidy(dir, ["a/b/c/one", "a/two", "there"].into_iter());
        assert!(!dir.join("a/b").exists() && two.is_file(), "a folder with something in it stays");
    }

    #[test]
    fn vise_plugins_and_scripts_park_and_its_kit_is_read() {
        let root = temp();
        let dir = root.path().join("VISE");
        fs::create_dir_all(dir.join("plugins")).unwrap();
        fs::create_dir_all(dir.join("lua")).unwrap();
        fs::write(dir.join("vise_core.dll"), b"not the real one").unwrap();
        fs::write(dir.join("vise.ini"), "[vise]\nscripts_dir = lua\nplugins_dir = ..\\evil\nenable_luau_watch = false\n").unwrap();
        fs::write(dir.join("plugins/extra.asi"), b"x").unwrap();
        fs::write(dir.join("lua/a.luau"), b"x").unwrap();
        let v = vise_state(Some(dir.clone()), false);
        assert!(v.installed && v.on && v.changed && !v.watch && !v.luau);
        assert_eq!((v.plugins_dir.clone(), v.scripts_dir.clone()), (dir.join("plugins"), dir.join("lua")));
        assert_eq!(v.plugins.len(), 1);
        // (No script plugin: the script does not run, and is not counted for a flight with mods.)
        assert_eq!((vise_loading(&v), vise_loading(&Vise { luau: true, ..v.clone() }), vise_loading(&Vise { on: false, ..v.clone() })), (1, 2, 0));
        flip_parked(&v.scripts_dir, "a.luau", &v.scripts[0].1, true).unwrap();
        assert!(dir.join("lua/.disabled/a.luau").is_file());
        let v = vise_state(Some(dir.clone()), false);
        assert!(!v.scripts[0].2);
        flip_parked(&v.scripts_dir, "a.luau", &v.scripts[0].1, false).unwrap();
        assert!(dir.join("lua/a.luau").is_file());
        // The menu's keys written once: Insert and RB + D-pad left.
        seed_settings(&dir).unwrap();
        let s = fs::read_to_string(dir.join("plugins/vise-menu-settings.json")).unwrap();
        assert!(s.contains("\"toggle_vk\":45") && s.contains("\"gamepad_combo\":0"), "{s}");
        fs::write(dir.join("plugins/vise-menu-settings.json"), b"{}").unwrap();
        seed_settings(&dir).unwrap();
        assert_eq!(fs::read(dir.join("plugins/vise-menu-settings.json")).unwrap(), b"{}");
        fs::write(dir.join("disabled"), b"").unwrap();
        assert!(!vise_state(Some(dir), false).on);
    }

    /// A kit put in place only in part is made whole, and what the player took out or changed
    /// stays so.
    #[test]
    fn a_half_written_vise_kit_is_made_whole() {
        let kit: Vec<(String, Vec<u8>)> = [VISE_CORE.0, "plugins/vise-menu.asi", "plugins/vise-luau.asi", "vise.ini", "scripts/lib/shop.luau", "notices/VISE.txt"]
            .iter()
            .map(|name| ((*name).to_owned(), format!("all of {name}").into_bytes()))
            .collect();
        let held = |dir: &Path| kit.iter().map(|(name, bytes)| fs::read(under(dir, name)).is_ok_and(|have| have == *bytes)).collect::<Vec<_>>();
        let root = temp();
        // New, with a fault on the way: no runtime, so the next start does the rest.
        let dir = root.path().join("new");
        fs::create_dir_all(dir.join("notices/VISE.txt.part")).unwrap();
        assert!(put_kit(&dir, &kit, true).is_err());
        assert!(!dir.join(VISE_CORE.0).exists() && dir.join("vise.ini").is_file());
        fs::remove_dir(dir.join("notices/VISE.txt.part")).unwrap();
        put_kit(&dir, &kit, true).unwrap();
        assert_eq!(held(&dir), [true; 6]);

        // An earlier launcher's, stopped in the middle of the third file; and of the first.
        for (n, whole) in [(2, "plugins/vise-luau.asi"), (0, VISE_CORE.0)] {
            let dir = root.path().join(format!("cut {n}"));
            fs::create_dir_all(dir.join("plugins")).unwrap();
            for (name, bytes) in &kit[..n] {
                fs::write(under(&dir, name), bytes).unwrap();
            }
            fs::write(under(&dir, whole), b"all").unwrap();
            put_kit(&dir, &kit, false).unwrap();
            assert_eq!(held(&dir), [true; 6], "{whole}");
        }

        // The player's own doing: a plugin gone, one off, a file changed.
        fs::remove_file(dir.join("plugins/vise-menu.asi")).unwrap();
        fs::create_dir_all(dir.join("plugins/.disabled")).unwrap();
        fs::rename(dir.join("plugins/vise-luau.asi"), dir.join("plugins/.disabled/vise-luau.asi")).unwrap();
        fs::write(dir.join("vise.ini"), b"mine").unwrap();
        fs::remove_file(dir.join("notices/VISE.txt")).unwrap();
        put_kit(&dir, &kit, false).unwrap();
        assert_eq!(held(&dir), [true, false, false, false, true, true]);
        assert_eq!(fs::read(dir.join("vise.ini")).unwrap(), b"mine");
    }

    /// A new install (2026-12-23, 2.2.1's had no mod menu): no VISE folder
    /// yet, and the launcher puts the whole kit there when it opens.
    #[test]
    fn a_new_install_gets_the_whole_vise_kit() {
        use super::super::super::cmac::pack;
        if !pack::carries_vise() {
            return;
        }
        let root = temp();
        let dir = root.path().join("VISE");
        assert!(!vise_state(Some(dir.clone()), true).installed);
        vise_kit(&dir).unwrap();
        let v = vise_state(Some(dir.clone()), true);
        assert!(v.installed && v.on && v.luau);
        assert_eq!(v.plugins.len(), VISE_PLUGINS.len());
        for (name, bytes) in pack::vise_files().unwrap() {
            assert_eq!(fs::read(dir.join(&name)).unwrap(), bytes, "{name}");
        }
        assert!(dir.join("scripts").is_dir() && dir.join("plugins/vise-menu-settings.json").is_file());

        // One put there by an earlier launcher, without the library: it gets that and nothing else.
        fs::remove_dir_all(dir.join("scripts/lib")).unwrap();
        fs::create_dir_all(dir.join("scripts/lib")).unwrap();
        fs::write(dir.join("scripts/lib/shop.luau"), b"mine").unwrap();
        fs::remove_file(dir.join("plugins/vise-menu.asi")).unwrap();
        vise_kit(&dir).unwrap();
        assert!(VISE_LIB.iter().all(|name| dir.join("scripts/lib").join(name).is_file()));
        assert_eq!(fs::read(dir.join("scripts/lib/shop.luau")).unwrap(), b"mine");
        assert!(!dir.join("plugins/vise-menu.asi").exists());

        // Its look for a newer version is off, unless the player says otherwise.
        let ini = dir.join("vise.ini");
        assert!(fs::read_to_string(&ini).unwrap().contains("update_reminder = false"));
        fs::write(&ini, "[vise]\r\ntick_hz = 60\r\n").unwrap();
        vise_kit(&dir).unwrap();
        assert_eq!(fs::read_to_string(&ini).unwrap(), "[vise]\r\nupdate_reminder = false\r\ntick_hz = 60\r\n");
        fs::write(&ini, "[vise]\ncheck_updates = true\n").unwrap();
        vise_kit(&dir).unwrap();
        assert_eq!(fs::read_to_string(&ini).unwrap(), "[vise]\ncheck_updates = true\n");

        // Another version of VISE has its own.
        fs::write(dir.join(VISE_CORE.0), b"another version").unwrap();
        fs::write(&ini, "[vise]\n").unwrap();
        fs::remove_dir_all(dir.join("scripts/lib")).unwrap();
        vise_kit(&dir).unwrap();
        assert!(!dir.join("scripts/lib").exists());
        assert_eq!(fs::read_to_string(&ini).unwrap(), "[vise]\n");
    }

    /// A player's folder with the VISE of an earlier launcher and mods in it, `MUD_VISE_BEFORE_DIR`
    /// (it is copied): the launcher opens, the player goes back, and opens it again.
    #[test]
    #[ignore = "needs a folder with the earlier VISE, and this launcher's kit"]
    fn an_earlier_launchers_vise_goes_on_by_itself() {
        use super::super::super::cmac::pack;
        let from = PathBuf::from(std::env::var_os("MUD_VISE_BEFORE_DIR").expect("MUD_VISE_BEFORE_DIR"));
        assert!(pack::carries_vise(), "built without the kit");
        let root = temp();
        let dir = root.path().join("VISE");
        let mut all = Vec::new();
        for e in walkdir::WalkDir::new(&from).into_iter().map(|e| e.unwrap()).filter(|e| e.file_type().is_file()) {
            let name = e.path().strip_prefix(&from).unwrap().to_path_buf();
            fs::create_dir_all(dir.join(&name).parent().unwrap()).unwrap();
            fs::copy(e.path(), dir.join(&name)).unwrap();
            all.push(name);
        }
        let kit = pack::vise_files().unwrap();
        let ours = |name: &Path| kit.iter().any(|(n, _)| Path::new(n) == name);
        let theirs_kept = || {
            for name in all.iter().filter(|name| !ours(name)) {
                assert_eq!(fs::read(dir.join(name)).unwrap(), fs::read(from.join(name)).unwrap(), "{}", name.display());
            }
        };
        let on = |pin: &str| digest_is(&dir.join(VISE_CORE.0), pin);
        assert!(on(VISE_BEFORE[0].1), "not the earlier VISE");

        vise_kit(&dir).unwrap();
        for (name, bytes) in kit.iter().filter(|(n, _)| n != "vise.ini" && !n.starts_with("notices/")) {
            assert!(fs::read(dir.join(name)).unwrap() == *bytes, "{name}");
        }
        assert!(fs::read_to_string(dir.join("vise.ini")).unwrap().contains("update_reminder = false"));
        assert!(dir.join("notices/ViceHook.txt").is_file());
        theirs_kept();
        println!("updated: {} files of the player's own stayed", all.iter().filter(|name| !ours(name)).count());

        vise_swap::put_back(&dir, "back", &kit, &vise_swap::stock()).unwrap();
        vise_swap::stay(&dir, true);
        vise_kit(&dir).unwrap();
        assert!(on(VISE_BEFORE[0].1), "put in again after the player went back");
        theirs_kept();
        vise_swap::stay(&dir, false);
        vise_kit(&dir).unwrap();
        assert!(on(VISE_CORE.1));
        theirs_kept();
    }

    #[test]
    fn story_slots_are_counted_with_the_newest_save() {
        let root = temp();
        let saves = root.path().join("saves");
        for c in ["SARC0~1", "SARC1~2", "settings~3"] {
            let d = saves.join("u").join("s").join(c).join("v1");
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("0"), b"x").unwrap();
        }
        let (n, newest) = story(&saves);
        assert_eq!(n, 2);
        assert!(newest.is_some());
        assert_eq!(story(&root.path().join("none")), (0, None));
    }

    #[test]
    fn extra_folders_that_hold_programs_are_refused() {
        let root = temp();
        assert!(extra_ok(root.path()));
        fs::write(root.path().join("game.exe"), b"").unwrap();
        assert!(!extra_ok(root.path()));
        assert!(!extra_ok(Path::new(r"C:\Windows\System32")));
    }
}
