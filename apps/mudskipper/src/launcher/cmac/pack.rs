//! Cmac's files built into this program (`build.rs` packs them from cmac's
//! build tree: `cmac.exe`, `SDL3.dll`, `D3D12\D3D12Core.dll` and the
//! replacement shaders), so that `mudskipper.exe` alone is enough on an
//! NVIDIA card. A PC given only the launcher had no `cmac` folder beside it:
//! Mudskipper played in cmac's place and overfilled the card's 8 GB, 3 frames
//! a second (play log of an RTX 4060, 2026-12-06). They are unpacked under
//! `%LOCALAPPDATA%\mudskipper\cmac-engine\<hash>` the first time they are
//! needed, and a launcher with other files unpacks its own beside them and
//! clears the older ones.
//!
//! NVIDIA's DLSS files are carried the same way (2026-12-06: a launcher sent
//! on its own gave an NVIDIA card FSR in DLSS's place), unpacked under
//! `%LOCALAPPDATA%\mudskipper\dlss-files\<hash>` where the PC has none
//! (`launcher::provide_dlss`).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail, ensure};

use crate::launcher::runtimes;

/// The pack `build.rs` wrote: `CMACPACK`, the number of files (u32), then for
/// each its path with `/` (u16 length, UTF-8) and its bytes (u64 length).
static PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cmac-pack.bin"));
/// NVIDIA's DLSS files, in the same format (`build.rs`'s `dlss_pack`).
static DLSS_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dlss-pack.bin"));
/// AMD's FidelityFX files, in the same format (`build.rs`'s `fsr_pack`,
/// 2026-12-08; they were four `include_bytes!` in `launcher.rs`).
static FSR_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fsr-pack.bin"));
/// The packs by the name `mudskipper.exe packs` gives them, with the folder
/// under `%LOCALAPPDATA%\mudskipper` each is unpacked into.
const PACKS: [(&str, &[u8], &str); 3] = [
    ("cmac", PACK, "cmac-engine"),
    ("dlss", DLSS_PACK, "dlss-files"),
    ("fsr", FSR_PACK, "fidelityfx-files"),
];
const MAGIC: &[u8; 8] = b"CMACPACK";
/// A compressed pack (`build.rs`'s `write_pack`, 2026-12-08): `MUDPACKZ`,
/// the plain pack's length (u64), the LZMA2 dictionary size (u32), then the
/// plain pack in LZMA2. Packs with files are built this way, which took the
/// exe from 214 MB to about a third of that.
const PACKED: &[u8; 8] = b"MUDPACKZ";
/// The same with the x86 branch filter before LZMA2 (2026-12-11, `build.rs`'s
/// `compressed`, for a smaller exe): `MUDPACKX`.
const PACKED_X86: &[u8; 8] = b"MUDPACKX";
/// Written last in an unpacked folder: its files are all there.
const DONE: &str = "unpacked.txt";

/// A pack's folder name: the first 16 hex digits of its hash.
fn name_of(pack: &'static [u8], cell: &'static OnceLock<String>) -> &'static str {
    cell.get_or_init(|| blake3::hash(pack).to_hex().as_str()[..16].to_owned())
}

/// Cmac's program unpacked from this one into `home\cmac-engine`; `None`
/// where this launcher was built without cmac's files.
pub(in crate::launcher) fn unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    Ok(unpack(PACK, name_of(PACK, &NAME), &home.join("cmac-engine"))?.map(|dir| dir.join("cmac.exe")))
}


/// The folder of NVIDIA's DLSS files unpacked from this program into
/// `home\dlss-files`; `None` where it was built without them.
pub(in crate::launcher) fn dlss_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    unpack(DLSS_PACK, name_of(DLSS_PACK, &NAME), &home.join("dlss-files"))
}

/// The folder of AMD's FidelityFX files unpacked from this program into
/// `home\fidelityfx-files` (2026-12-08; written to `home\fidelityfx-2.4.0`
/// on every start before, and compared byte by byte).
pub(in crate::launcher) fn fsr_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    static NAME: OnceLock<String> = OnceLock::new();
    unpack(FSR_PACK, name_of(FSR_PACK, &NAME), &home.join("fidelityfx-files"))
}

/// VISE's stock kit, in the same format (`build.rs`'s `vise_pack`,
/// 2026-12-18). Not one of [`PACKS`]: it is not unpacked into a folder of
/// its own, which would clear the player's plugins and scripts, but copied
/// file by file where none is yet (`window::mods_page::vise_kit`).
static VISE_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vise-pack.bin"));

/// Intel's XeSS 3.0.2 files, in the same format (`build.rs`'s `xess_pack`, 2026-12-29):
/// XeSS frame generation on an AMD or Intel card without Ready Check's download. Not one
/// of [`PACKS`], like VISE's kit (their order and number are Ready Check's and the Runtimes
/// page's): unpacked under `home\xess-files` where it is used ([`xess_unpacked`]).
static XESS_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/xess-pack.bin"));

/// Whether this program carries Intel's XeSS files, without unpacking them.
pub(in crate::launcher) fn carries_xess() -> bool {
    holds_files(XESS_PACK)
}

/// The folder of Intel's XeSS files unpacked from this program into `home\xess-files`;
/// `None` where it was built without them.
pub(in crate::launcher) fn xess_unpacked(home: &Path) -> Result<Option<PathBuf>> {
    unpack(XESS_PACK, name_of(XESS_PACK, &XESS_NAME), &home.join("xess-files"))
}

static XESS_NAME: OnceLock<String> = OnceLock::new();

/// The folder [`xess_unpacked`] has unpacked Intel's XeSS files into under `home`, once it
/// has; read only (`cmac_env` names it to CMAC, also for the Play help with no home). A
/// test's: a folder of its own, never written.
pub(in crate::launcher) fn xess_folder_of(home: &Path) -> Option<PathBuf> {
    if cfg!(test) {
        return Some(home.join("xess-files").join("packed"));
    }
    if !carries_xess() || home.as_os_str().is_empty() {
        return None;
    }
    let dir = home.join("xess-files").join(name_of(XESS_PACK, &XESS_NAME));
    whole(&dir).then_some(dir)
}

/// Microsoft's Visual C++ runtime, in the same format (`build.rs`'s `vcrt_pack`): the three DLLs
/// `cmac.exe` cannot start without. Not one of [`PACKS`]: it has no folder of its own, its files
/// go beside `cmac.exe` ([`vcrt_beside`]).
static VCRT_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vcrt-pack.bin"));

/// Whether this program carries the Visual C++ runtime, without unpacking it.
pub(in crate::launcher) fn carries_vcrt() -> bool {
    holds_files(VCRT_PACK)
}

/// Puts the carried Visual C++ runtime into `dir`, beside `cmac.exe`, where Windows has not all
/// of it, and takes it away again once Windows has: the folder of a program comes before
/// System32, so an old copy there would win over Windows' newer one, for the mods' DLLs too.
pub(in crate::launcher) fn vcrt_beside(dir: &Path) -> Result<()> {
    vcrt_into(VCRT_PACK, dir, &runtimes::system32())
}

/// Whether Windows itself has the whole runtime.
fn windows_has_vc(system32: &Path) -> bool {
    runtimes::VC.iter().all(|name| system32.join(name).is_file())
}

fn vcrt_into(pack: &[u8], dir: &Path, system32: &Path) -> Result<()> {
    // One at a time: the early shader pass and the window both ask for the engine.
    static PLACING: Mutex<()> = Mutex::new(());
    let _one = PLACING.lock().unwrap_or_else(|e| e.into_inner());
    if windows_has_vc(system32) {
        for path in runtimes::VC.iter().map(|name| dir.join(name)).filter(|path| path.is_file()) {
            // (A game that runs with it holds it: then the next start does this.)
            std::fs::remove_file(&path).with_context(|| format!("taking {} away", path.display()))?;
        }
        return Ok(());
    }
    let plain = plain(pack)?;
    for (parts, bytes) in entries(&plain)? {
        let to = parts.iter().fold(dir.to_path_buf(), |p, s| p.join(s));
        if std::fs::read(&to).ok().as_deref() != Some(bytes) {
            std::fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
        }
    }
    Ok(())
}

/// Whether this program carries VISE's kit, without unpacking it.
pub(in crate::launcher) fn carries_vise() -> bool {
    holds_files(VISE_PACK)
}

/// VISE's kit as carried: each file's path under the VISE folder (with `/`)
/// and its bytes; empty where this program was built without it.
pub(in crate::launcher) fn vise_files() -> Result<Vec<(String, Vec<u8>)>> {
    let plain = plain(VISE_PACK).context("the vise pack")?;
    Ok(entries(&plain)?.into_iter().map(|(parts, bytes)| (parts.join("/"), bytes.to_vec())).collect())
}

/// Whether `pack` holds files, without unpacking it.
fn holds_files(pack: &[u8]) -> bool {
    is_compressed(pack) || entries(pack).is_ok_and(|files| !files.is_empty())
}

/// For cmac's files, NVIDIA's DLSS files, AMD's FidelityFX files and host
/// ray tracing's replacement shaders (2026-12-14) in turn: whether this
/// program carries them, and the folder under `home` they were unpacked
/// into, once they have been. Read only: nothing is unpacked here, so it can
/// be asked beside a run that is unpacking (2026-12-10, the launcher rework:
/// the Runtimes page says "Built in" for what rides in the exe,
/// `launcher::runtimes`). (An AMD card's own cmac, 2026-12-11, went with
/// CMAC for AMD the same day.)
pub(in crate::launcher) fn carried(home: &Path) -> [(bool, Option<PathBuf>); 3] {
    PACKS.map(|(_, pack, root)| {
        let has = holds_files(pack);
        let unpacked = || std::fs::read_dir(home.join(root)).ok()?.flatten().map(|e| e.path()).find(|dir| dir.join(DONE).is_file());
        (has, if has { unpacked() } else { None })
    })
}

/// What one of this program's packs holds (`mudskipper.exe packs`,
/// 2026-12-14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::launcher) struct Listed {
    /// `cmac`, `dlss`, `fsr`, `vise`, `xess` or `vcrt`.
    pub(in crate::launcher) name: &'static str,
    pub(in crate::launcher) files: usize,
    /// Its files' bytes together.
    pub(in crate::launcher) bytes: u64,
    /// What it takes in this program.
    pub(in crate::launcher) packed: u64,
}

/// What each of this program's packs holds, read through (a compressed one
/// unpacked in memory, so a few seconds); names only, never what a file holds.
pub(in crate::launcher) fn listing() -> Result<Vec<Listed>> {
    // VISE's kit last (2026-12-23): not one of `PACKS`, but a release needs it. Intel's
    // XeSS files after it (2026-12-29), the same, and the Visual C++ runtime.
    PACKS.iter().map(|&(name, pack, _)| (name, pack)).chain([("vise", VISE_PACK), ("xess", XESS_PACK), ("vcrt", VCRT_PACK)]).map(|(name, pack)| listed(name, pack)).collect()
}

fn listed(name: &'static str, pack: &[u8]) -> Result<Listed> {
    let plain = plain(pack).with_context(|| format!("the {name} pack"))?;
    let files = entries(&plain).with_context(|| format!("the {name} pack"))?;
    Ok(Listed { name, files: files.len(), bytes: files.iter().map(|(_, b)| b.len() as u64).sum(), packed: pack.len() as u64 })
}

/// The names of the packs this program carries files in, without unpacking
/// any (the launcher's first log line, 2026-12-14).
pub(in crate::launcher) fn inside() -> Vec<&'static str> {
    PACKS.iter().filter(|(_, pack, _)| holds_files(pack)).map(|(name, ..)| *name).chain(carries_vise().then_some("vise")).chain(carries_xess().then_some("xess")).chain(carries_vcrt().then_some("vcrt")).collect()
}

/// Ready Check (2026-12-18, the launcher revamp): the pack `name` (`cmac`,
/// `dlss`, `fsr` or `rt`) by its index in [`PACKS`], or `None`.
fn pack_of(name: &str) -> Option<usize> {
    PACKS.iter().position(|(n, ..)| *n == name)
}

/// Ready Check (2026-12-18): each file of the pack `name` given to `each`
/// with its path (`/` between parts) and bytes, read through (a compressed
/// one unpacked in memory first, so a few seconds). Nothing is written.
pub(in crate::launcher) fn visit(name: &str, each: &mut dyn FnMut(&str, &[u8])) -> Result<()> {
    let at = pack_of(name).with_context(|| format!("no pack named {name}"))?;
    let pack = PACKS[at].1;
    if !holds_files(pack) {
        return Ok(());
    }
    let plain = plain(pack)?;
    for (parts, bytes) in entries(&plain)? {
        each(&parts.join("/"), bytes);
    }
    Ok(())
}

/// How an unpacked folder of a pack compares with the pack: under the path `under` (`""`:
/// all), the files changed, missing and not the pack's (`foreign`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::launcher) struct Audit {
    pub(in crate::launcher) folder: PathBuf,
    pub(in crate::launcher) files: usize,
    pub(in crate::launcher) changed: Vec<String>,
    pub(in crate::launcher) missing: Vec<String>,
    pub(in crate::launcher) foreign: Vec<String>,
}

impl Audit {
    /// Whether the folder is the pack's, file for file.
    fn whole(&self) -> bool {
        self.changed.is_empty() && self.missing.is_empty() && self.foreign.is_empty()
    }
}

/// The pack `name`'s files under `under` by their path, each with its
/// blake3 hash: read through once a run (a few seconds), then kept.
fn expected(name: &'static str, under: &str) -> Result<Vec<(String, [u8; 32])>> {
    static KEPT: std::sync::Mutex<Vec<(String, Vec<(String, [u8; 32])>)>> = std::sync::Mutex::new(Vec::new());
    let key = format!("{name}:{under}");
    if let Some((_, files)) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return Ok(files.clone());
    }
    let mut files = Vec::new();
    visit(name, &mut |path, bytes| {
        if let Some(rest) = if under.is_empty() { Some(path) } else { path.strip_prefix(under).and_then(|r| r.strip_prefix('/')) } {
            files.push((rest.to_owned(), *blake3::hash(bytes).as_bytes()));
        }
    })?;
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).push((key, files.clone()));
    Ok(files)
}

/// `folder` (an unpacked pack's `under` folder) against `files`, the pack's
/// paths and hashes there. Read only.
fn compare(folder: &Path, files: &[(String, [u8; 32])]) -> Audit {
    let mut audit = Audit { folder: folder.to_path_buf(), files: files.len(), ..Audit::default() };
    for (path, hash) in files {
        let on_disk = path.split('/').fold(folder.to_path_buf(), |p, s| p.join(s));
        match std::fs::read(&on_disk) {
            Ok(bytes) if blake3::hash(&bytes).as_bytes() == hash => {}
            Ok(_) => audit.changed.push(path.clone()),
            Err(_) => audit.missing.push(path.clone()),
        }
    }
    for entry in walkdir::WalkDir::new(folder).into_iter().flatten().filter(|e| e.file_type().is_file()) {
        let Ok(rest) = entry.path().strip_prefix(folder) else { continue };
        let path = rest.to_string_lossy().replace('\\', "/");
        if path != DONE && !files.iter().any(|(p, _)| p.eq_ignore_ascii_case(&path)) {
            audit.foreign.push(path);
        }
    }
    audit
}

/// Ready Check's look at the replacement shaders the engine reads
/// (2026-12-18): cmac's (`shader-replace` in its unpacked folder). `Ok(None)` where this
/// program carries none, or they are not unpacked yet (the first Play
/// unpacks them whole).
pub(in crate::launcher) fn audit_shaders(home: &Path) -> Result<Option<Audit>> {
    let Some(dir) = carried(home)[0].1.clone() else { return Ok(None) };
    let folder = dir.join("shader-replace");
    let files = expected("cmac", "shader-replace")?;
    if files.is_empty() {
        return Ok(None);
    }
    Ok(Some(compare(&folder, &files)))
}

/// Ready Check's Restore and Repair (2026-12-18): the pack `name` written out
/// again whole from this program, its unpacked folder replaced only once
/// the new one is complete ([`unpack`]'s own way). The folder it is in.
pub(in crate::launcher) fn restore(home: &Path, name: &str) -> Result<Option<PathBuf>> {
    let at = pack_of(name).with_context(|| format!("no pack named {name}"))?;
    if let Some(dir) = carried(home)[at].1.clone() {
        // Without its mark the folder is written again, beside it first.
        std::fs::remove_file(dir.join(DONE)).with_context(|| format!("restoring {}", dir.display()))?;
    }
    match at {
        0 => {
            let dir = unpacked(home)?.and_then(|exe| exe.parent().map(Path::to_path_buf));
            // (Ready Check starts `cmac.exe` right after, before any Play puts it there.)
            dir.as_deref().map_or(Ok(()), vcrt_beside)?;
            Ok(dir)
        }
        1 => dlss_unpacked(home),
        _ => fsr_unpacked(home),
    }
}

/// Cmac's program to run with an administrator's rights (2026-12-30): this
/// program's own, its folder compared with the pack right before, file for
/// file, and written anew where it is another. Anybody's program may write
/// into that folder, and would have been given those rights. The files that
/// run stay open with the answer: until they are closed nobody can change
/// them, also not while Windows asks the player.
pub(in crate::launcher) fn checked(home: &Path) -> Result<(PathBuf, Vec<std::fs::File>)> {
    let exe = unpacked(home)?.context("this launcher was built without the CMAC Engine's files")?;
    let folder = exe.parent().context("a program without a folder")?.to_path_buf();
    let held = proven_with_vcrt(&folder, expected("cmac", "")?, VCRT_PACK, &runtimes::system32(), &mut || {
        std::fs::remove_file(folder.join(DONE)).with_context(|| format!("restoring {}", folder.display()))?;
        unpacked(home).map(drop)
    })?;
    Ok((exe, held))
}

/// [`proven`] where `vcrt` may stand beside the program ([`vcrt_into`]): while Windows lacks the
/// runtime its files are the folder's own, compared and held like the rest, and put back after
/// `restore`. (They were taken for foreign ones: the folder was written anew without them, and
/// the game did not start.)
fn proven_with_vcrt(folder: &Path, mut files: Vec<(String, [u8; 32])>, vcrt: &[u8], system32: &Path, restore: &mut dyn FnMut() -> Result<()>) -> Result<Vec<std::fs::File>> {
    if !windows_has_vc(system32) {
        let plain = plain(vcrt)?;
        files.extend(entries(&plain)?.iter().map(|(parts, bytes)| (parts.join("/"), *blake3::hash(bytes).as_bytes())));
    }
    proven(folder, &files, &mut || {
        restore()?;
        vcrt_into(vcrt, folder, system32)
    })
}

/// The programs in `folder`, held open, once it is `files` and nothing else;
/// `restore` is tried once.
fn proven(folder: &Path, files: &[(String, [u8; 32])], restore: &mut dyn FnMut() -> Result<()>) -> Result<Vec<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_SHARE_READ: u32 = 1;
    ensure!(!files.is_empty(), "nothing to compare {} with", folder.display());
    if !compare(folder, files).whole() {
        tracing::warn!(dir = %folder.display(), "the CMAC Engine's files are not this launcher's: written anew");
        restore()?;
    }
    let runs = |name: &str| [".exe", ".dll"].iter().any(|end| name.to_ascii_lowercase().ends_with(end));
    let hold = |name: &str| std::fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(folder.join(name)).with_context(|| format!("holding {name}"));
    let held = files.iter().filter(|(name, _)| runs(name)).map(|(name, _)| hold(name)).collect::<Result<_>>()?;
    let audit = compare(folder, files);
    ensure!(
        audit.whole(),
        "the files in {} are not this launcher's ({} changed, {} missing, {} not its own)",
        folder.display(),
        audit.changed.len(),
        audit.missing.len(),
        audit.foreign.len()
    );
    Ok(held)
}

/// Whether `pack` is a compressed one, either kind (2026-12-11: `MUDPACKX`
/// joined `MUDPACKZ`). A compressed pack always holds files (`build.rs`).
fn is_compressed(pack: &[u8]) -> bool {
    pack.starts_with(PACKED) || pack.starts_with(PACKED_X86)
}

/// The plain pack of `pack`: itself, or unpacked where it is compressed
/// (2026-12-08).
fn plain(pack: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    use std::io::Read as _;
    let x86 = pack.starts_with(PACKED_X86);
    let Some(mut at) = pack.strip_prefix(PACKED.as_slice()).or_else(|| pack.strip_prefix(PACKED_X86.as_slice())) else {
        return Ok(std::borrow::Cow::Borrowed(pack));
    };
    let len = u64::from_le_bytes(take(&mut at, 8)?.try_into()?);
    let dict = u32::from_le_bytes(take(&mut at, 4)?.try_into()?);
    // This program's own packs are a few hundred MB at most.
    if len > 1 << 31 {
        bail!("mudskipper.exe's packed files say {len} bytes");
    }
    let mut out = Vec::with_capacity(usize::try_from(len)?);
    let mut lzma = lzma_rust2::Lzma2Reader::new(at, dict, None);
    // The x86 branch filter undone after LZMA2 where it was used (2026-12-11).
    let read = if x86 { lzma_rust2::filter::bcj::BcjReader::new_x86(lzma, 0).read_to_end(&mut out) } else { lzma.read_to_end(&mut out) };
    read.context("unpacking mudskipper.exe's packed files")?;
    if out.len() as u64 != len {
        bail!("mudskipper.exe's packed files are cut short ({} of {len} bytes)", out.len());
    }
    Ok(std::borrow::Cow::Owned(out))
}

fn take<'a>(at: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    if at.len() < n {
        bail!("cmac's pack is cut short");
    }
    let (head, rest) = at.split_at(n);
    *at = rest;
    Ok(head)
}

/// The files of `pack`: each one's path parts and bytes.
fn entries(pack: &[u8]) -> Result<Vec<(Vec<&str>, &[u8])>> {
    let mut at = pack.strip_prefix(MAGIC.as_slice()).context("not cmac's pack")?;
    let count = u32::from_le_bytes(take(&mut at, 4)?.try_into()?);
    let mut files = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let len = u16::from_le_bytes(take(&mut at, 2)?.try_into()?);
        let name = std::str::from_utf8(take(&mut at, usize::from(len))?).context("a name in cmac's pack")?;
        let parts: Vec<&str> = name.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':'])) {
            bail!("a name in cmac's pack is not a plain path: {name}");
        }
        let size = u64::from_le_bytes(take(&mut at, 8)?.try_into()?);
        let bytes = take(&mut at, usize::try_from(size)?)?;
        files.push((parts, bytes));
    }
    Ok(files)
}

/// Unpacks `pack` into `root\name` (through a folder of its own, renamed
/// when complete) unless it is there already; that folder.
fn unpack(pack: &[u8], name: &str, root: &Path) -> Result<Option<PathBuf>> {
    // A plain pack is read first (an empty one is no folder, a bad one an
    // error); a compressed one always has files (`build.rs`), and is only
    // unpacked when its folder is not there yet (2026-12-08).
    if !is_compressed(pack) && entries(pack)?.is_empty() {
        return Ok(None);
    }
    let dir = root.join(name);
    if whole(&dir) {
        return Ok(Some(dir));
    }
    // One at a time in this program (2026-12-25): the early shader pass and the look at the cache
    // both ask for the engine as the launcher opens, and wrote into one folder between them. The
    // second waits, and finds it whole.
    static UNPACKING: Mutex<()> = Mutex::new(());
    let _one = UNPACKING.lock().unwrap_or_else(|e| e.into_inner());
    if whole(&dir) {
        return Ok(Some(dir));
    }
    let plain = plain(pack)?;
    let files = entries(&plain)?;
    if files.is_empty() {
        return Ok(None);
    }
    let part = root.join(format!("{name}.part-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&part);
    let mut tops: Vec<&str> = Vec::new();
    for (parts, bytes) in &files {
        let to = parts.iter().fold(part.clone(), |p, s| p.join(s));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        }
        std::fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
        if !tops.contains(&parts[0]) {
            tops.push(parts[0]);
        }
    }
    std::fs::write(part.join(DONE), done_text(files.len(), &tops))?;
    // The keys set in an engine that goes now are taken along (2026-12-30).
    let holds_keys = crate::launcher::keys_file::keep_controls(root);
    // An earlier start that did not finish, or a folder another launcher
    // half cleared: its mark first, so it is never trusted half gone.
    let moved = if holds_keys.as_ref().is_some_and(|keys| keys.starts_with(&dir)) {
        // (Not where the only copy of the player's keys is in it, 2026-12-31: the files go in
        // beside them.)
        let _ = std::fs::remove_file(dir.join(DONE));
        Err(std::io::ErrorKind::AlreadyExists.into())
    } else {
        clear(&dir);
        move_folder(&part, &dir, MOVE_WAIT)
    };
    if let Err(e) = moved {
        let done = if whole(&dir) { Ok(()) } else { write_into(&dir, &files, &tops).with_context(|| format!("moving the unpacked files to {} ({e}), and writing them there", dir.display())) };
        let _ = std::fs::remove_dir_all(&part);
        done?;
    }
    // Other launchers' files: given back where nothing holds them.
    if let Ok(read) = std::fs::read_dir(root) {
        for entry in read.flatten() {
            let other = entry.file_name().to_string_lossy().into_owned();
            // (Not another process's unpacking of the same pack, 2026-12-14:
            // the shader jobs and a play run may both unpack the ray tracing
            // shaders at their first start.)
            // (Nor the only copy of the player's keys.)
            if other != name && !other.starts_with(&format!("{name}.part-")) && !holds_keys.as_ref().is_some_and(|dir| dir.starts_with(entry.path())) {
                clear(&entry.path());
            }
        }
    }
    Ok(Some(dir))
}

/// How long [`move_folder`] waits for a program that reads the new files.
const MOVE_WAIT: std::time::Duration = std::time::Duration::from_secs(6);

/// Moves the folder `from` to `to`, tried again for `wait` while another program holds a file in
/// it: a virus scanner reads new programs as they are written, and Windows refuses to move the
/// folder until it is done. (2026-12-25: a first start gave up at once, "Access is denied", and
/// the shaders were not prepared ahead.)
fn move_folder(from: &Path, to: &Path, wait: std::time::Duration) -> std::io::Result<()> {
    /// "Access denied", "in use by another program" and "a part of it is locked".
    const HELD: [i32; 3] = [5, 32, 33];
    let began = std::time::Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if began.elapsed() < wait && !whole(to) && e.raw_os_error().is_some_and(|code| HELD.contains(&code)) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// `files` written straight into `dir`, the mark [`DONE`] last, where the finished folder could
/// not be moved there.
fn write_into(dir: &Path, files: &[(Vec<&str>, &[u8])], tops: &[&str]) -> Result<()> {
    for (parts, bytes) in files {
        let to = parts.iter().fold(dir.to_path_buf(), |p, s| p.join(s));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        }
        std::fs::write(&to, bytes).with_context(|| format!("writing {}", to.display()))?;
    }
    std::fs::write(dir.join(DONE), done_text(files.len(), tops))?;
    Ok(())
}

/// The mark [`DONE`] of a folder of `count` files: its first line says so,
/// each line after it names one of the folder's top-level files or folders
/// (2026-12-22), which [`whole`] checks are there.
fn done_text(count: usize, tops: &[&str]) -> String {
    let mut text = format!("{count} files, unpacked from mudskipper.exe\r\n");
    for top in tops {
        text.push_str(top);
        text.push_str("\r\n");
    }
    text
}

/// Whether the unpacked folder `dir` can be used as it is: its mark
/// [`DONE`] is there and so is every top-level file and folder the mark
/// names (2026-12-22: two launchers of different builds open at once cleared
/// each other's folders; with files held the clearing stopped part-way and
/// left the mark behind with `cmac.exe` gone, and the next start trusted it,
/// "The CMAC engine's files were not found"). A mark of before that names
/// nothing is trusted as before, but in cmac's folders only with `cmac.exe`
/// beside it (the check `pcchecks` uses): the same pack's folder of an older
/// launcher may be in use by its run, so it is not unpacked again for want
/// of a newer mark.
fn whole(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join(DONE)) else { return false };
    let tops: Vec<&str> = text.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).collect();
    if tops.is_empty() {
        let cmac = dir.parent().and_then(Path::file_name).is_some_and(|n| n == "cmac-engine");
        return !cmac || dir.join("cmac.exe").is_file();
    }
    tops.iter().all(|t| !t.contains(['/', '\\', ':']) && *t != ".." && dir.join(t).exists())
}

/// Clears the unpacked folder `dir`: its mark [`DONE`] first, so a clearing
/// that stops part-way (a file held by a running program) never leaves a
/// folder that looks whole (2026-12-22).
fn clear(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(DONE));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&(files.len() as u32).to_le_bytes());
        for (name, bytes) in files {
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        out
    }

    #[test]
    fn a_pack_is_unpacked_once_and_older_ones_are_cleared() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cmac-engine");
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&old).unwrap();
        // (The player's keys, which F1 wrote into the engine's own folder: they are taken along.)
        std::fs::write(old.join("controls.ini"), "hotkey_specs = F7\n").unwrap();
        let p = pack(&[("cmac.exe", b"MZ"), ("D3D12/D3D12Core.dll", b"core"), ("shader-replace/a.compute.dxil", b"dxil")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(dir, root.join("1111222233334444"));
        let exe = dir.join("cmac.exe");
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ");
        assert_eq!(std::fs::read(root.join("1111222233334444").join("D3D12").join("D3D12Core.dll")).unwrap(), b"core");
        assert!(root.join("1111222233334444").join("shader-replace").join("a.compute.dxil").is_file());
        assert!(!old.exists(), "an older launcher's files are cleared");
        assert_eq!(std::fs::read_to_string(root.join("controls.ini")).unwrap(), "hotkey_specs = F7\n");
        // A second time: kept as it is.
        std::fs::write(&exe, b"kept").unwrap();
        assert_eq!(unpack(&p, "1111222233334444", &root).unwrap().unwrap(), dir);
        assert_eq!(std::fs::read(&exe).unwrap(), b"kept");
    }

    /// 2026-12-31: a repair of the folder the player's keys are in, when they could not be taken
    /// along first, leaves them there.
    #[test]
    fn a_repair_leaves_keys_that_could_not_be_taken_along() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cmac-engine");
        let dir = root.join("1111222233334444");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("controls.ini"), "hotkey_specs = F7\n").unwrap();
        // (Without its program, and with the place their copy is written to taken.)
        std::fs::write(dir.join(DONE), done_text(2, &["cmac.exe", "D3D12"])).unwrap();
        std::fs::create_dir_all(root.join("controls.ini.new")).unwrap();
        let p = pack(&[("cmac.exe", b"MZ"), ("D3D12/D3D12Core.dll", b"core")]);
        assert_eq!(unpack(&p, "1111222233334444", &root).unwrap().unwrap(), dir);
        assert!(whole(&dir) && !root.join("controls.ini").exists());
        assert_eq!(std::fs::read(dir.join("cmac.exe")).unwrap(), b"MZ");
        assert_eq!(std::fs::read_to_string(dir.join("controls.ini")).unwrap(), "hotkey_specs = F7\n");
        assert!(std::fs::read_dir(&root).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".part-")));
    }

    #[test]
    fn a_program_is_proven_before_it_gets_rights() {
        let dir = tempfile::tempdir().unwrap();
        let whole = || {
            std::fs::write(dir.path().join("cmac.exe"), b"ours").unwrap();
            let _ = std::fs::remove_file(dir.path().join("version.dll"));
        };
        let files = vec![("cmac.exe".to_owned(), *blake3::hash(b"ours").as_bytes())];
        let never = &mut || -> Result<()> { panic!("nothing to restore") };
        whole();
        let held = proven(dir.path(), &files, never).unwrap();
        assert_eq!(held.len(), 1);
        assert!(std::fs::write(dir.path().join("cmac.exe"), b"other").is_err(), "nobody changes it now");
        drop(held);
        // Another program, or a library beside it that it would load.
        for (name, bytes) in [("cmac.exe", b"evil"), ("version.dll", b"evil")] {
            std::fs::write(dir.path().join(name), bytes).unwrap();
            let mut times = 0;
            let restored = proven(dir.path(), &files, &mut || {
                times += 1;
                whole();
                Ok(())
            });
            assert!(restored.is_ok() && times == 1, "{name}");
            drop(restored);
            std::fs::write(dir.path().join(name), bytes).unwrap();
            assert!(proven(dir.path(), &files, &mut || Ok(())).is_err(), "{name}: could not be restored");
            whole();
        }
        assert!(proven(dir.path(), &[], never).is_err(), "nothing to compare with");
    }

    /// 2026-12-25: the early shader pass and the look at the cache ask for the engine at once.
    #[test]
    fn several_threads_unpack_one_pack_and_all_have_it() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cmac-engine");
        let big = vec![7u8; 1 << 20];
        let p = pack(&[("cmac.exe", b"MZ"), ("a.bin", &big), ("b/c.bin", &big), ("b/d.bin", &big)]);
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..6).map(|_| scope.spawn(|| unpack(&p, "1111222233334444", &root))).collect();
            for thread in threads {
                assert!(whole(&thread.join().unwrap().unwrap().unwrap()));
            }
        });
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "nothing half done is left beside it");
    }

    /// 2026-12-25: a scanner that still reads a new file holds the folder where it is; it is
    /// waited for, and where it never lets go the files are written in place.
    #[test]
    fn a_folder_with_a_file_held_is_moved_once_it_is_free() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let home = tempfile::tempdir().unwrap();
        let (from, to) = (home.path().join("from"), home.path().join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("cmac.exe"), b"MZ").unwrap();
        let hold = || std::fs::OpenOptions::new().read(true).share_mode(1).open(from.join("cmac.exe")).unwrap();
        let held = hold();
        let none = std::time::Duration::ZERO;
        assert!(move_folder(&from, &to, none).is_err(), "held: not moved");
        let free = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            drop(held);
        });
        move_folder(&from, &to, MOVE_WAIT).unwrap();
        free.join().unwrap();
        assert_eq!(std::fs::read(to.join("cmac.exe")).unwrap(), b"MZ");
        let at = home.path().join("written");
        write_into(&at, &[(vec!["cmac.exe"], b"MZ"), (vec!["b", "c.bin"], b"c")], &["cmac.exe", "b"]).unwrap();
        assert!(whole(&at) && at.join("b").join("c.bin").is_file());
    }

    /// 2026-12-22: a folder whose mark is there but whose files another
    /// launcher half cleared is unpacked again, not trusted.
    #[test]
    fn a_half_cleared_folder_is_unpacked_again() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cmac-engine");
        let p = pack(&[("cmac.exe", b"MZ"), ("SDL3.dll", b"sdl"), ("D3D12/D3D12Core.dll", b"core")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        let mark = std::fs::read_to_string(dir.join(DONE)).unwrap();
        assert!(mark.lines().any(|l| l == "cmac.exe") && mark.lines().any(|l| l == "D3D12"), "{mark}");
        std::fs::remove_file(dir.join("cmac.exe")).unwrap();
        assert!(!whole(&dir));
        assert_eq!(unpack(&p, "1111222233334444", &root).unwrap().unwrap(), dir);
        assert_eq!(std::fs::read(dir.join("cmac.exe")).unwrap(), b"MZ");
        std::fs::remove_dir_all(dir.join("D3D12")).unwrap();
        assert!(!whole(&dir));
        // A mark of before (no names): in cmac's folders trusted only with cmac.exe.
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(DONE), "3 files, unpacked from mudskipper.exe\r\n").unwrap();
        assert!(!whole(&old));
        std::fs::write(old.join("cmac.exe"), b"MZ").unwrap();
        assert!(whole(&old));
        let fsr = home.path().join("fidelityfx-files").join("0000000000000000");
        std::fs::create_dir_all(&fsr).unwrap();
        std::fs::write(fsr.join(DONE), "4 files, unpacked from mudskipper.exe\r\n").unwrap();
        assert!(whole(&fsr));
    }

    /// 2026-12-22: clearing another launcher's folder takes its mark first,
    /// so a clearing that stops part-way leaves no folder that looks whole.
    #[test]
    fn clearing_takes_the_mark_first() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("cmac-engine").join("0000000000000000");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(DONE), done_text(1, &["cmac.exe"])).unwrap();
        std::fs::write(dir.join("cmac.exe"), b"MZ").unwrap();
        assert!(whole(&dir));
        // A file held open without delete sharing stops `remove_dir_all` part-way on Windows.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::write(dir.join("held.dll"), b"x").unwrap();
            let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(dir.join("held.dll")).unwrap();
            clear(&dir);
            assert!(!dir.join(DONE).exists(), "the mark goes first");
            assert!(!whole(&dir));
            drop(held);
        }
        clear(&dir);
        assert!(!dir.exists());
    }

    #[test]
    fn this_launchers_dlss_pack_reads() {
        // Unpacked first where compressed (2026-12-08).
        let plain = plain(DLSS_PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            assert!(names.iter().any(|n| n.eq_ignore_ascii_case("nvngx_dlss.dll")), "the DLSS model in the pack");
        }
    }

    include!("../../vise_pins.rs");

    include!("../../cmac_pack_list.rs");

    /// np-narrow (2026-12-27): the build's cmac list is today's three unless a test build asks for
    /// the debug layer and has it; asked without the file, or there but not asked, still three.
    #[test]
    fn the_cmac_pack_carries_the_debug_layer_only_when_asked_and_there() {
        let three = vec!["cmac.exe", "SDL3.dll", "D3D12/D3D12Core.dll"];
        assert_eq!(cmac_release_files(false, false), three);
        assert_eq!(cmac_release_files(false, true), three);
        assert_eq!(cmac_release_files(true, false), three);
        let mut four = three.clone();
        four.push("D3D12/d3d12SDKLayers.dll");
        assert_eq!(cmac_release_files(true, true), four);
        for on in ["1", "on", " YES ", "true"] {
            assert!(cmac_pack_debug_layer_asked(Some(on)), "{on}");
        }
        for off in [None, Some(""), Some("0"), Some("off")] {
            assert!(!cmac_pack_debug_layer_asked(off), "{off:?}");
        }
    }

    /// np-narrow review (2026-12-27): the layer is packed only with the pinned hash, whatever the
    /// case or spacing it was read with; another hash, or none read, leaves it out. The pin is
    /// cmac's own (its build places the layer by it).
    #[test]
    fn the_debug_layer_is_packed_only_with_its_pinned_hash() {
        assert!(cmac_debug_layer_hash_ok(Some(CMAC_DEBUG_LAYER_SHA256)));
        assert!(cmac_debug_layer_hash_ok(Some(&format!(" {} \r\n", CMAC_DEBUG_LAYER_SHA256.to_ascii_uppercase()))));
        assert!(!cmac_debug_layer_hash_ok(None));
        assert!(!cmac_debug_layer_hash_ok(Some("")));
        assert!(!cmac_debug_layer_hash_ok(Some("70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0")));
        let cmac_pins =
            include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../nvidia/cmac/apps/cmac/build_support/runtimes.rs"));
        let pinned = cmac_pins
            .split("pub(crate) const DEBUG_LAYER")
            .nth(1)
            .and_then(|rest| rest.split("sha256: \"").nth(1))
            .and_then(|rest| rest.split('"').next());
        assert_eq!(pinned, Some(CMAC_DEBUG_LAYER_SHA256));
    }

    /// VISE's kit (2026-12-18): where carried, the runtime, both stock
    /// plugins, its settings and its licence.
    #[test]
    fn this_launchers_vise_pack_reads() {
        let files = vise_files().unwrap();
        assert_eq!(carries_vise(), !files.is_empty());
        if files.is_empty() {
            return;
        }
        let has = |name: &str| files.iter().any(|(n, b)| n == name && !b.is_empty());
        assert!(has(VISE_CORE.0));
        for (name, _) in VISE_PLUGINS {
            assert!(has(&format!("plugins/{name}")), "{name}");
        }
        assert!(has("vise.ini") && has("notices/VISE.txt"));
        for name in VISE_LIB {
            assert!(has(&format!("scripts/lib/{name}")), "{name}");
        }
    }

    #[test]
    fn an_empty_pack_is_none_and_a_bad_one_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(unpack(&pack(&[]), "x", home.path()).unwrap().is_none());
        assert!(unpack(&pack(&[("../evil.exe", b"x")]), "x", home.path()).is_err());
        assert!(unpack(&pack(&[("cmac.exe", b"MZ")])[..20], "x", home.path()).is_err());
        assert!(unpack(b"nonsense", "x", home.path()).is_err());
    }

    /// AMD's files are always in this program, compressed, and unpack whole
    /// into their own folder (2026-12-08).
    #[test]
    fn this_launchers_fsr_pack_reads_and_unpacks() {
        // Through the x86 branch filter since 2026-12-11 (`MUDPACKX`).
        assert!(FSR_PACK.starts_with(PACKED_X86), "AMD's files are compressed");
        let plain = plain(FSR_PACK).unwrap();
        let files = entries(&plain).unwrap();
        let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
        for needed in ["LICENSE.txt", "amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"] {
            assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
        }
        let upscaler = files.iter().find(|(p, _)| p.join("/") == "amd_fidelityfx_upscaler_dx12.dll").unwrap().1;
        let home = tempfile::tempdir().unwrap();
        let dir = fsr_unpacked(home.path()).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("amd_fidelityfx_upscaler_dx12.dll")).unwrap(), upscaler);
        assert!(dir.join(DONE).is_file());
    }

    /// A compressed pack cut short or holding nothing is an error, not a
    /// half-written folder (2026-12-08).
    #[test]
    fn a_bad_compressed_pack_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        let mut short = PACKED.to_vec();
        short.extend_from_slice(&[1, 2, 3]);
        assert!(unpack(&short, "x", home.path()).is_err());
        let mut empty = PACKED.to_vec();
        empty.extend_from_slice(&10u64.to_le_bytes());
        empty.extend_from_slice(&(1u32 << 20).to_le_bytes());
        assert!(unpack(&empty, "y", home.path()).is_err());
        assert!(!home.path().join("x").join(DONE).exists() && !home.path().join("y").join(DONE).exists());
    }

    /// The Visual C++ runtime goes beside the engine only where Windows lacks part of it, a
    /// damaged copy is written again, and it goes away once Windows has it, whatever else is there.
    #[test]
    fn the_runtime_stands_beside_the_engine_only_where_windows_lacks_it() {
        let home = tempfile::tempdir().unwrap();
        let (dir, windows) = (home.path().join("engine"), home.path().join("System32"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&windows).unwrap();
        std::fs::write(dir.join("SDL3.dll"), b"sdl").unwrap();
        let files: Vec<(&str, &[u8])> = runtimes::VC.iter().map(|name| (*name, name.as_bytes())).collect();
        let p = pack(&files);
        let there = || runtimes::VC.iter().filter(|name| std::fs::read(dir.join(name)).is_ok_and(|b| b == name.as_bytes())).count();
        // Windows with an older runtime, which has only two of the three.
        std::fs::write(windows.join(runtimes::VC[0]), b"old").unwrap();
        std::fs::write(windows.join(runtimes::VC[1]), b"old").unwrap();
        vcrt_into(&p, &dir, &windows).unwrap();
        assert_eq!(there(), 3);
        std::fs::write(dir.join(runtimes::VC[1]), b"cut").unwrap();
        vcrt_into(&p, &dir, &windows).unwrap();
        assert_eq!(there(), 3);
        std::fs::write(windows.join(runtimes::VC[2]), b"new").unwrap();
        vcrt_into(&p, &dir, &windows).unwrap();
        assert!(runtimes::VC.iter().all(|name| !dir.join(name).exists()));
        assert!(dir.join("SDL3.dll").is_file());
        // Built without it: nothing is put there, and it is no error.
        std::fs::remove_file(windows.join(runtimes::VC[2])).unwrap();
        vcrt_into(&pack(&[]), &dir, &windows).unwrap();
        assert_eq!(there(), 0);
    }

    /// Play puts the runtime beside the engine and then has the folder proven for an
    /// administrator's run: the DLLs stay, come back with a folder written anew, and a changed or
    /// a foreign one goes.
    #[test]
    fn the_runtime_beside_the_engine_is_proven_with_it() {
        let home = tempfile::tempdir().unwrap();
        let (root, windows) = (home.path().join("cmac-engine"), home.path().join("System32"));
        std::fs::create_dir_all(&windows).unwrap();
        let engine = pack(&[("cmac.exe", b"ours"), ("D3D12/D3D12Core.dll", b"core")]);
        let files: Vec<(String, [u8; 32])> =
            [("cmac.exe", b"ours"), ("D3D12/D3D12Core.dll", b"core")].map(|(name, bytes)| (name.to_owned(), *blake3::hash(bytes).as_bytes())).into();
        let dlls: Vec<(&str, &[u8])> = runtimes::VC.iter().map(|name| (*name, name.as_bytes())).collect();
        let vcrt = pack(&dlls);
        let dir = unpack(&engine, "1111222233334444", &root).unwrap().unwrap();
        let there = || runtimes::VC.iter().filter(|name| std::fs::read(dir.join(name)).is_ok_and(|b| b == name.as_bytes())).count();
        // As `checked` does it: how often the folder was written anew, and how many files are held.
        let prove = || {
            let mut times = 0;
            let held = proven_with_vcrt(&dir, files.clone(), &vcrt, &windows, &mut || {
                times += 1;
                std::fs::remove_file(dir.join(DONE))?;
                unpack(&engine, "1111222233334444", &root).map(drop)
            });
            let held = held.unwrap().len();
            (times, held)
        };
        vcrt_into(&vcrt, &dir, &windows).unwrap();
        assert_eq!((prove(), there()), ((0, 5), 3), "nothing to restore");
        for name in [runtimes::VC[0], "version.dll"] {
            std::fs::write(dir.join(name), b"evil").unwrap();
            assert_eq!((prove(), there()), ((1, 5), 3), "{name}");
            assert!(!dir.join("version.dll").exists(), "{name}");
        }
        std::fs::remove_file(dir.join(runtimes::VC[1])).unwrap();
        assert_eq!((prove(), there()), ((1, 5), 3), "one of them gone");
        // Windows has it by now: a copy left beside the engine is a foreign file again.
        for name in runtimes::VC {
            std::fs::write(windows.join(name), b"new").unwrap();
        }
        assert_eq!((prove(), there()), ((1, 2), 0));
    }

    /// The carried runtime is the three x64 DLLs, named as the engine asks for them.
    #[test]
    fn this_launchers_runtime_pack_reads() {
        let plain = plain(VCRT_PACK).unwrap();
        let files = entries(&plain).unwrap();
        if carries_vcrt() {
            assert_eq!(files.iter().map(|(p, _)| p.join("/")).collect::<Vec<_>>(), runtimes::VC);
            assert!(files.iter().all(|(_, b)| b.starts_with(b"MZ")));
        }
    }

    /// `mudskipper.exe packs` lists the six packs (the Visual C++ runtime last) in their order, by name;
    /// AMD's FidelityFX files are always among them (2026-12-14).
    #[test]
    fn every_pack_is_listed_by_name() {
        let listed = listing().unwrap();
        let names: Vec<&str> = listed.iter().map(|l| l.name).collect();
        assert_eq!(names, ["cmac", "dlss", "fsr", "vise", "xess", "vcrt"]);
        let fsr = &listed[2];
        assert_eq!(fsr.files, 4);
        assert!(fsr.bytes > fsr.packed, "compressed");
        assert!(inside().contains(&"fsr"));
        for l in &listed {
            assert_eq!(l.files > 0, inside().contains(&l.name), "{}", l.name);
        }
    }

    /// Another process's unpacking of the same pack is not cleared as an
    /// older launcher's files (2026-12-14).
    #[test]
    fn another_unpacking_of_the_same_pack_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("shader-replace");
        let theirs = root.join("1111222233334444.part-99999");
        let old = root.join("0000000000000000");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::create_dir_all(&old).unwrap();
        let p = pack(&[("0123456789abcdef.compute.dxil", b"dxil"), ("wide/0123456789abcdef.compute.dxil", b"wide")]);
        let dir = unpack(&p, "1111222233334444", &root).unwrap().unwrap();
        assert_eq!(std::fs::read(dir.join("wide").join("0123456789abcdef.compute.dxil")).unwrap(), b"wide");
        assert!(theirs.is_dir(), "the other process's folder stays");
        assert!(!old.exists(), "an older launcher's files are cleared");
    }

    /// Ready Check's shader audit (2026-12-18): a changed, a missing and a
    /// foreign file are each told; the mark of a whole folder is not foreign.
    #[test]
    fn an_unpacked_folder_is_compared_with_its_pack() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("x");
        std::fs::create_dir_all(dir.join("wide")).unwrap();
        let files = vec![
            ("a.compute.dxil".to_owned(), *blake3::hash(b"a").as_bytes()),
            ("wide/b.compute.dxil".to_owned(), *blake3::hash(b"b").as_bytes()),
            ("c.pixel.dxil".to_owned(), *blake3::hash(b"c").as_bytes()),
        ];
        std::fs::write(dir.join("a.compute.dxil"), b"a").unwrap();
        std::fs::write(dir.join("wide").join("b.compute.dxil"), b"changed").unwrap();
        std::fs::write(dir.join("mine.compute.dxil"), b"x").unwrap();
        std::fs::write(dir.join(DONE), b"1").unwrap();
        let audit = compare(&dir, &files);
        assert_eq!((audit.changed, audit.missing, audit.foreign), (vec!["wide/b.compute.dxil".to_owned()], vec!["c.pixel.dxil".to_owned()], vec!["mine.compute.dxil".to_owned()]));
        std::fs::write(dir.join("wide").join("b.compute.dxil"), b"b").unwrap();
        std::fs::write(dir.join("c.pixel.dxil"), b"c").unwrap();
        std::fs::remove_file(dir.join("mine.compute.dxil")).unwrap();
        assert!(compare(&dir, &files).whole());
    }

    #[test]
    fn this_launchers_pack_reads() {
        // Unpacked first where compressed (2026-12-08).
        let plain = plain(PACK).unwrap();
        let files = entries(&plain).unwrap();
        if !files.is_empty() {
            let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
            for needed in ["cmac.exe", "D3D12/D3D12Core.dll"] {
                assert!(names.iter().any(|n| n == needed), "{needed} in the pack");
            }
            assert!(names.iter().any(|n| n.starts_with("shader-replace/")), "shaders in the pack");
            promoted_programs_are_packed_compiled(&files);
        }
    }

    /// 2026-12-18. Every promoted program of `nvidia/cmac/shaders/promoted`
    /// is in the pack compiled, with its `.promoted` beside it, and no shader
    /// source is (an earlier build carried the `.hlsl` files, and cmac loaded
    /// none of them). `build.rs` refuses such a pack too (`check_promoted`).
    fn promoted_programs_are_packed_compiled(files: &[(Vec<&str>, &[u8])]) {
        let names: Vec<String> = files.iter().map(|(p, _)| p.join("/")).collect();
        assert!(!names.iter().any(|n| n.ends_with(".hlsl") || n.ends_with(".hlsli")), "a shader source in the pack");
        let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../nvidia/cmac/shaders/promoted");
        let mut declared = 0;
        for source in std::fs::read_dir(&sources).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()) {
            let Some(stem) = source.strip_suffix(".hlsl") else { continue };
            declared += 1;
            let program = files.iter().find(|(p, _)| p.join("/") == format!("shader-replace/promoted/{stem}.dxil"));
            assert!(program.is_some_and(|(_, b)| b.starts_with(b"DXBC")), "{stem}.dxil compiled in the pack");
            assert!(names.contains(&format!("shader-replace/promoted/{stem}.promoted")), "{stem}.promoted in the pack");
        }
        assert!(declared > 0, "no promoted program in {}", sources.display());
        let packed = names.iter().filter(|n| n.starts_with("shader-replace/promoted/")).count();
        assert_eq!(packed, 2 * declared, "only the promoted programs and their declarations: {names:?}");
    }
}
