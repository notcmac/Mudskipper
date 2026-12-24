//! Cache packs: the player's own finished cache written to one file, and a pack the player put
//! there read into the cache, checked whole first (2026-12-22).
//!
//! The file is `cmac_pipeline::packfile`'s, whose layout is ported from LARP More Better v0.8.1
//! (larp-more-better/larp-more-better, commit 82a3657, GPL-3.0-or-later),
//! `crates/larp-pipeline/src/packfile.rs`. More Better keeps its cache in such files; cmac keeps
//! one file per entry and uses the layout only to carry a cache: to a new install, a second PC,
//! or over a reinstall. Nothing is fetched and no pack is shipped: a pack is made here, from
//! this player's cache, and read only where the player put it.
//!
//! Two switches, both off unless set, read once at the start:
//! - `CMAC_CACHE_PACK_WRITE=<file>`: the cache is written to that file when the game ends
//!   ([`write_at_exit`]) and by the preparation stage `pack` ([`stage`]);
//! - `CMAC_CACHE_PACK_READ=<file>`: that file is read into the cache by the preparation stages
//!   `pack` and `shaders` ([`read_at_start`]), right after the device is made and before the
//!   stage reads anything of the cache. Not by a start of the game and not by the pipeline
//!   stages: the static samplers' order is taken from its list when the device is made
//!   (`pipeline/static_samplers.rs`, `prime`), so the list a pack brings must be in place before
//!   the process that makes pipelines begins.
//!
//! With neither set nothing here opens, reads or writes a file.
//!
//! What is compared before one byte of a pack is used (`packfile::fit`): the game's build and the
//! translator's identity ([`translator`]), or the whole pack is refused; and for its compiled
//! pipelines also the card (PCI vendor, device, subsystem, revision), the driver's version and
//! the capture mode, or they are left out and compiled here. The warm manifest is never carried:
//! every start makes its own from its own identity (`pipeline/manifest.rs`).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use cmac_pipeline::packfile::{self, BlobFit, Card, Identity, Places, Refusal};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIFactory4};

/// The file the cache is written to at the end of a run.
pub const WRITE_ENV: &str = "CMAC_CACHE_PACK_WRITE";
/// The file read into the cache by a preparation stage.
pub const READ_ENV: &str = "CMAC_CACHE_PACK_READ";
/// Beside the lists: the seal of the pack read last, so that it is read once.
const READ_MARK: &str = "cache-pack-read.txt";

struct Switches {
    read: Option<PathBuf>,
    write: Option<PathBuf>,
}

/// A switch's file: unset, empty, `0` or `off` is none.
fn file_of(value: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let value = value?.to_string_lossy();
    let text = value.trim().trim_matches('"').trim();
    (!text.is_empty() && text != "0" && !text.eq_ignore_ascii_case("off")).then(|| PathBuf::from(text))
}

/// Both switches, read once, with the start's line of what they are set to.
fn switches() -> &'static Switches {
    static SWITCHES: OnceLock<Switches> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        let read = file_of(std::env::var_os(READ_ENV).as_deref());
        let write = file_of(std::env::var_os(WRITE_ENV).as_deref());
        if read.is_none() && write.is_none() {
            tracing::info!("cache pack: off ({READ_ENV} and {WRITE_ENV} are unset: no pack is read or written)");
        } else {
            tracing::info!(
                read = read.as_ref().map_or("off".to_owned(), |file| file.display().to_string()),
                write = write.as_ref().map_or("off".to_owned(), |file| file.display().to_string()),
                "cache pack: {READ_ENV} is read by the preparation stages `pack` and `shaders`, once, before they \
                 read the cache; {WRITE_ENV} is written when the game ends and by the stage `pack` (0 or unset: off)"
            );
        }
        Switches { read, write }
    })
}

struct Dirs {
    shaders: PathBuf,
    pipelines: PathBuf,
}

static DIRS: OnceLock<Dirs> = OnceLock::new();
static GAME: OnceLock<[u8; 32]> = OnceLock::new();
static GAME_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// This run's driver version and capture mode where the native device has an identity, and where
/// its blobs are kept (`pipeline::blobs`).
type HostNote = (Option<(u64, bool)>, fn() -> Option<PathBuf>);
static HOST: OnceLock<HostNote> = OnceLock::new();

/// The caches' folders, as the run was given them: the translations' and the pipelines'. Says
/// the switches once.
pub fn use_dirs(shaders: &Path, pipelines: &Path) {
    let _ = DIRS.set(Dirs { shaders: shaders.to_owned(), pipelines: pipelines.to_owned() });
    switches();
}

/// The game's build as a run names it: the BLAKE3 of the title's executable
/// (`cmac_loader::prepare`'s `original_hash`).
pub fn set_game(hash: [u8; 32]) {
    let _ = GAME.set(hash);
}

/// The title's executable, for a preparation pass that does not load it: hashed only if a pack
/// is read or written.
pub fn set_game_file(exe: &Path) {
    *GAME_FILE.lock().unwrap_or_else(PoisonError::into_inner) = Some(exe.to_owned());
}

fn game() -> Result<[u8; 32], String> {
    if let Some(game) = GAME.get() {
        return Ok(*game);
    }
    let file = GAME_FILE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let file = file.ok_or("this run does not know the game's build")?;
    let bytes = std::fs::read(&file).map_err(|e| format!("the game's executable {} cannot be read ({e})", file.display()))?;
    Ok(*GAME.get_or_init(|| *blake3::hash(&bytes).as_bytes()))
}

/// From `pipeline::blobs`, once the native device and its capture mode are chosen: the driver's
/// version and the capture mode (`None`: the device has no identity, its blobs no folder), and
/// how to ask for the blobs' folder.
pub(crate) fn note_host(windows: Option<(u64, bool)>, blob_folder: fn() -> Option<PathBuf>) {
    let _ = HOST.set((windows, blob_folder));
}

/// What identifies the translator, for a pack: the shader cache's own key
/// (`crate::shader_cache::translator_identity`) and the build's kind, under a name of its own.
/// Asked once the host is made, as that key is.
fn translator() -> [u8; 32] {
    // 2026-12-23. The learning parts key translations (`crate::new_work`): resolved as in the
    // game (at the host, which is made by now; else with the card found), so a pack's identity
    // equals the game's.
    crate::new_work::ensure_resolved(crate::hwinfo::amd_card);
    cmac_shader::emit::set_new_work(crate::new_work::bits());
    let mut hash = blake3::Hasher::new();
    hash.update(b"cmac-cache-pack-translator-v2");
    hash.update(&[u8::from(cfg!(feature = "diagnostics"))]);
    hash.update(&crate::shader_cache::translator_identity());
    *hash.finalize().as_bytes()
}

/// The card the host device is on, by its PCI numbers; all zero where it cannot be asked.
fn card(host: &crate::host::Host) -> Card {
    // SAFETY: plain calls on live objects; the description is copied out.
    let desc = unsafe {
        CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter1>(host.device.GetAdapterLuid()))
            .and_then(|adapter| adapter.GetDesc1())
    };
    desc.map_or(Card::default(), |d| Card { vendor: d.VendorId, device: d.DeviceId, subsys: d.SubSysId, revision: d.Revision })
}

fn no_folder() -> Option<PathBuf> {
    None
}

/// What this run is to a pack, and this run's blob folder. Only once the host device is made:
/// asked before, it would make it.
fn here() -> Result<(Identity, Option<PathBuf>), String> {
    let game = game()?;
    let Some(host) = crate::host::host() else {
        return Err("there is no graphics device".to_owned());
    };
    let (windows, blob_folder) = HOST.get().copied().unwrap_or((None, no_folder));
    let (driver, pix) = windows.unwrap_or((0, false));
    let folder = windows.and_then(|_| blob_folder());
    let card = if folder.is_some() { card(host) } else { Card::default() };
    let engine = format!("cmac-gpu {}", env!("CARGO_PKG_VERSION"));
    Ok((Identity { game, translator: translator(), card, driver, pix, engine }, folder))
}

/// Tells the launcher how far a reading or a writing is (`PROGRESS pack <percent> 100`), a line
/// per percent: this is part `part` of `parts` equal parts, and `done` of `of` within it.
fn progress(stage: bool, part: u64, parts: u64) -> impl FnMut(u64, u64) {
    let mut said = u64::MAX;
    move |done, of| {
        let within = if of == 0 { 100 } else { done.min(of).saturating_mul(100) / of };
        let percent = (part * 100 + within) / parts;
        if stage && percent != said {
            said = percent;
            println!("PROGRESS pack {percent} 100");
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Reads the pack `CMAC_CACHE_PACK_READ` names into the cache, if it is set, the file is there
/// and it was not read into this cache before. `Err`: it was asked for and not used; why is in
/// the log (and on the stage's output), and the cache is as it was unless the text says
/// otherwise.
fn read(switches: &Switches, stage: bool) -> Result<(), String> {
    let Some(file) = &switches.read else { return Ok(()) };
    let say = |text: &str| {
        if stage {
            println!("pack           {text}");
        }
    };
    let refuse = |why: String| {
        let text = format!("cache pack NOT USED: {}: {why}", file.display());
        tracing::error!("{text}");
        say(&text);
        Err(text)
    };
    let Some(dirs) = DIRS.get() else {
        return refuse("the caches' folders are not set".to_owned());
    };
    if !file.is_file() {
        return refuse(format!("{READ_ENV} names a file that is not there; nothing is read"));
    }
    let mark = dirs.pipelines.join(READ_MARK);
    if let Ok(seal) = packfile::seal_of(file)
        && std::fs::read_to_string(&mark).is_ok_and(|text| text.lines().next() == Some(hex(&seal).as_str()))
    {
        let text = format!(
            "cache pack: {} was read into this cache before; nothing to do (delete {} to read it again)",
            file.display(),
            mark.display()
        );
        tracing::info!("{text}");
        say(&text);
        return Ok(());
    }
    let (identity, folder) = match here() {
        Ok(here) => here,
        Err(why) => return refuse(why),
    };
    let began = Instant::now();
    let places = Places { shaders: Some(&dirs.shaders), blobs: folder.as_deref(), lists: Some(&dirs.pipelines) };
    let imported = match packfile::import_pack(file, &identity, &places, &mut progress(stage, 0, 1)) {
        Ok(imported) => imported,
        Err(Refusal::Io(e)) => {
            return refuse(format!(
                "reading stopped ({e}); what was already written to the cache is whole and was checked, the rest is made on this PC"
            ));
        }
        Err(refusal) => {
            return refuse(format!(
                "{refusal}. Nothing of it was written to the cache; this PC makes its own (this run: {})",
                identity.describe()
            ));
        }
    };
    let text = format!(
        "cache pack read: {}: {} translations written ({} were there), {} compiled pipelines written ({} were there), \
         {} lists written ({} not used: this cache has its own), in {:.0} s",
        file.display(),
        imported.shaders,
        imported.shaders_kept,
        imported.blobs,
        imported.blobs_kept,
        imported.lists,
        imported.lists_kept,
        began.elapsed().as_secs_f64()
    );
    tracing::info!("{text}");
    say(&text);
    let pipelines = match imported.blob_fit {
        BlobFit::Fits => None,
        BlobFit::NoCard => Some("the pack or this run has no card identity"),
        BlobFit::OtherCard => Some("they were made on another card"),
        BlobFit::OtherDriver => Some("they were made with another driver version"),
        BlobFit::OtherCapture => Some("they were made in another capture mode"),
    };
    if let Some(why) = pipelines {
        let text = format!(
            "cache pack: its {} compiled pipelines are NOT used: {why}. They are compiled on this PC (this run: {})",
            imported.blobs_refused,
            identity.describe()
        );
        tracing::warn!("{text}");
        say(&text);
    }
    if imported.sampler_order_differs {
        let text = "cache pack: this cache has a sampler list of its own that is not the pack's; the pack's pipelines \
                    with fixed samplers have other names here and are compiled on this PC";
        tracing::warn!("{text}");
        say(text);
    }
    if let Err(e) = std::fs::write(&mark, format!("{}\n{}\n", hex(&imported.seal), file.display())) {
        tracing::warn!(error = %e, "cache pack: {} is not written; the pack is read again at the next pass", mark.display());
    }
    Ok(())
}

/// Writes the cache to the file `CMAC_CACHE_PACK_WRITE` names, if it is set, then reads the
/// file back whole and checks it. The cache is not changed.
fn write(switches: &Switches, stage: bool) -> Result<(), String> {
    let Some(file) = &switches.write else { return Ok(()) };
    let say = |text: &str| {
        if stage {
            println!("pack           {text}");
        }
    };
    let fail = |why: String| {
        let text = format!("cache pack NOT WRITTEN: {}: {why}", file.display());
        tracing::error!("{text}");
        say(&text);
        Err(text)
    };
    let Some(dirs) = DIRS.get() else {
        return fail("the caches' folders are not set".to_owned());
    };
    let (identity, folder) = match here() {
        Ok(here) => here,
        Err(why) => return fail(why),
    };
    let began = Instant::now();
    let places = Places { shaders: Some(&dirs.shaders), blobs: folder.as_deref(), lists: Some(&dirs.pipelines) };
    let written = match packfile::write_pack(file, &identity, &places, &mut progress(stage, 0, 2)) {
        Ok(written) => written,
        Err(e) => return fail(e.to_string()),
    };
    // What was written is read back before it is called a pack.
    match packfile::check_pack(file, &mut progress(stage, 1, 2)) {
        Ok(checked) if (checked.shaders, checked.blobs, checked.lists) == (written.shaders, written.blobs, written.lists) => {}
        Ok(_) => {
            let _ = std::fs::remove_file(file);
            return fail("the file read back holds other counts than were written; it is removed".to_owned());
        }
        Err(refusal) => {
            let _ = std::fs::remove_file(file);
            return fail(format!("the file read back fails its checks ({refusal}); it is removed"));
        }
    }
    let text = format!(
        "cache pack written: {}: {} translations, {} compiled pipelines, {} lists, {} bytes ({} entries left out: torn \
         or gone), read back and checked, in {:.0} s ({})",
        file.display(),
        written.shaders,
        written.blobs,
        written.lists,
        written.bytes,
        written.skipped,
        began.elapsed().as_secs_f64(),
        identity.describe()
    );
    tracing::info!("{text}");
    say(&text);
    if folder.is_none() {
        let text = "cache pack: this run has no card identity or keeps no blobs: the pack holds no compiled pipelines";
        tracing::warn!("{text}");
        say(text);
    }
    Ok(())
}

/// In the preparation stage `shaders`, right after the device is made: a pack the player put
/// there is read into the cache before the stage reads it. Nothing unless `CMAC_CACHE_PACK_READ`
/// is set. A pack that is not used is said in the log; the stage goes on either way.
pub fn read_at_start() {
    let _ = read(switches(), true);
}

/// When the game ends, after the pipelines' blobs and lists are saved
/// (`pipeline::save_pipeline_cache`): the cache is written to a pack. Nothing unless
/// `CMAC_CACHE_PACK_WRITE` is set.
pub fn write_at_exit() {
    let switches = switches();
    if switches.write.is_some() {
        let _ = write(switches, false);
    }
}

/// The preparation stage `pack` (`CMAC_PRELOAD_STAGE=pack`), after the device is made: a pack is
/// read into the cache, then the cache is written to a pack, each if its switch is set; then the
/// stage ends. `Err`: what was asked for was not done.
pub fn stage() -> Result<(), String> {
    let switches = switches();
    if switches.read.is_none() && switches.write.is_none() {
        return Err(format!("the stage `pack` needs {READ_ENV} or {WRITE_ENV}: neither is set"));
    }
    read(switches, true)?;
    write(switches, true)?;
    println!("pack: done");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_names_a_file_or_is_off() {
        let of = |text: &str| file_of(Some(std::ffi::OsStr::new(text)));
        assert_eq!(file_of(None), None);
        for off in ["", " ", "0", " 0 ", "off", "OFF", "\"\"", "\"0\""] {
            assert_eq!(of(off), None, "{off:?}");
        }
        assert_eq!(of("D:\\packs\\mine.cmacpack"), Some(PathBuf::from("D:\\packs\\mine.cmacpack")));
        assert_eq!(of(" \"D:\\my packs\\mine.cmacpack\" "), Some(PathBuf::from("D:\\my packs\\mine.cmacpack")));
        assert_eq!(of("1"), Some(PathBuf::from("1")), "any other text is a file's name");
    }

    /// With both switches off nothing of the caches is read, written or made: neither function
    /// gets as far as the folders, the game's build or the device.
    #[test]
    fn with_the_switches_off_nothing_is_touched() {
        let dir = std::env::temp_dir().join(format!("cmac-cachepack-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (shaders, pipelines) = (dir.join("shaders"), dir.join("pipelines"));
        std::fs::create_dir_all(shaders.join("ab")).unwrap();
        std::fs::create_dir_all(&pipelines).unwrap();
        std::fs::write(shaders.join("ab").join("cd"), b"a translation").unwrap();
        std::fs::write(pipelines.join("drawn-pipelines.txt"), b"0123\n").unwrap();
        let listing = |root: &Path| {
            let mut files = Vec::new();
            let mut folders = vec![root.to_owned()];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(&folder).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        folders.push(path);
                    } else {
                        files.push((path.clone(), std::fs::read(&path).unwrap()));
                    }
                }
            }
            files.sort();
            files
        };
        let before = listing(&dir);
        let off = Switches { read: None, write: None };
        // The folders are not even set: with a switch on, each would fail for that.
        assert_eq!(read(&off, true), Ok(()));
        assert_eq!(write(&off, true), Ok(()));
        let on = Switches { read: Some(dir.join("absent.cmacpack")), write: None };
        if DIRS.get().is_none() {
            assert!(read(&on, false).unwrap_err().contains("NOT USED"));
        }
        assert_eq!(listing(&dir), before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
