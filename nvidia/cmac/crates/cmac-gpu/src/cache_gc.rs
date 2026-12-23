//! Old files of the pipeline cache, cleaned up: `CMAC_CACHE_GC`.
//!
//! - unset, empty, `1` or `on`: what is old is deleted;
//! - `list`: what a clean-up would delete is counted and said in the log,
//!   nothing is deleted and nothing written;
//! - `0` or `off` (and any word it does not know, for it deletes): nothing is
//!   looked at and nothing deleted.
//!
//! On by default since 2026-12-22 (the owner's word), as vodka cleans by
//! itself. What it costs: a pipeline no kept list names today can still be
//! wanted tomorrow, by an older version of the engine started again or a
//! setting turned back after eight others, and making it again costs that
//! start its minutes. Nothing here can tell; the seven days are for that.
//!
//! When: at the end of a preparation run that finished (`CMAC_PRELOAD`,
//! `crate::pipeline::finish_preload`), whose lists and pipelines are on disk
//! and which then leaves. There is no world on screen in such a run and none
//! comes, so no file is touched while somebody plays. It stops after
//! [`LIMIT`] and goes on at the next one. Not after a preparation that left
//! listed pipelines for later: its manifest does not name them ([`asked`]).
//!
//! What, and only that:
//!
//! - a pipeline's file whose name a warm manifest had once (the names file,
//!   `crate::pipeline`'s `manifest/kept.rs`) and that neither this run's
//!   manifest nor any kept one has. A name no manifest ever had is never
//!   touched: its owner is not known. One unreadable or damaged manifest and
//!   nothing is deleted, for it may be the only one that names a file still
//!   in use. The file must also be older than `CMAC_CACHE_GC_GRACE_DAYS` (7)
//!   and be a pipeline's file by its header and length, and neither the
//!   pipelines' folder nor the file's own may be a link to elsewhere;
//! - a temporary file (`<name>.<process>.tmp`, `.tmp-<process>-<n>`) more
//!   than an hour old whose process is gone. Nothing ever opens one but the
//!   process that is writing it; it is renamed when whole.
//!
//! The translated shaders of other versions stay: their names are hashes that
//! say nothing of the version, and vodka's rule for them, by the format's
//! mark (`VSH1` to `VSH4` are old there), would delete every live entry here,
//! where `VSH1` is the format in use.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 6ab517f and 1cf1023,
//! `crates/larp-gpu/src/cache_gc.rs`: the refusal without a complete set of
//! live names, the names once seen in a manifest as the only ones that count,
//! the grace, the check and the deletion through one handle. When it runs,
//! that it must be asked for, the listing and the temporary files are ours
//! (2026-12-22).

use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    FileDispositionInfo, SetFileInformationByHandle,
};

/// A pipeline file's name: 32 hex digits, as bytes.
pub(crate) type Name = [u8; 16];

/// The longest a clean-up goes on before the run leaves.
const LIMIT: Duration = Duration::from_secs(20);
/// How old a temporary file must be.
const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    List,
    Delete,
}

/// `CMAC_CACHE_GC`, on where nothing is said; a word it does not know is off,
/// for it deletes.
fn mode_for(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        None | Some("" | "1" | "on" | "true" | "yes") => Mode::Delete,
        Some("list") => Mode::List,
        _ => Mode::Off,
    }
}

/// `CMAC_CACHE_GC_GRACE_DAYS`: seven unless it is a number; `None` for one
/// too large to reckon with (nothing is deleted then).
fn grace_for(days: Option<&str>) -> Option<Duration> {
    let days = days.and_then(|d| d.trim().parse::<u64>().ok()).unwrap_or(7);
    Some(Duration::from_secs(days.checked_mul(86_400)?))
}

/// What is known of the pipelines' files (`crate::pipeline`'s manifests).
pub(crate) struct Known {
    /// The folder of the pipelines' files.
    pub(crate) dir: PathBuf,
    /// The names this run's manifest or a kept one has.
    pub(crate) live: HashSet<Name>,
    /// The names a manifest had once and none has now.
    pub(crate) gone: Vec<Name>,
}

/// What a clean-up did, or would do ([`Mode::List`]).
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub(crate) pipelines: usize,
    pub(crate) leftovers: usize,
    pub(crate) bytes: u64,
    /// Of [`Known::gone`], those whose file is still there: too young, in
    /// use, another kind's, or not come to in the time.
    pub(crate) left: Vec<Name>,
    pub(crate) out_of_time: bool,
}

/// At the end of a finished preparation run, with no world: the clean-up
/// asked for, if one is. `known` reads the manifests, `cleaned` is told which
/// names still have a file. `left_for_later`: the listed pipelines this run
/// did not make ([`asked`]).
pub(crate) fn after_preparation(
    left_for_later: u64,
    known: fn() -> Result<Known, &'static str>,
    cleaned: fn(&Known, &[Name]),
) {
    let switch = std::env::var("CMAC_CACHE_GC").ok();
    let days = std::env::var("CMAC_CACHE_GC_GRACE_DAYS").ok();
    let mode = mode_for(switch.as_deref());
    tracing::info!(
        CMAC_CACHE_GC = switch.as_deref().unwrap_or("not set"),
        CMAC_CACHE_GC_GRACE_DAYS = days.as_deref().unwrap_or("not set"),
        ?mode,
        "cache clean-up"
    );
    asked(mode, left_for_later, days.as_deref(), known, cleaned);
}

/// [`after_preparation`] with its switches read: what it did, `None` where
/// it looked at nothing (neither `known` nor a folder is read then).
///
/// Nothing either after a preparation that left listed pipelines for later
/// (`CMAC_PRELOAD_STAGE=balanced`, or ones without a stored shader): its
/// manifest does not name them, so under a new build or setting, with no kept
/// manifest that does (`CMAC_KEEP_MANIFESTS=0`, or the ninth one dropped),
/// their files counted as nobody's and went, and the game made them again,
/// at their first draw where it makes them late (`CMAC_LAZY_PIPELINES`). A
/// full preparation cleans up (the review of 2026-12-22).
fn asked(
    mode: Mode,
    left_for_later: u64,
    days: Option<&str>,
    known: fn() -> Result<Known, &'static str>,
    cleaned: fn(&Known, &[Name]),
) -> Option<Done> {
    if mode == Mode::Off {
        return None;
    }
    if left_for_later != 0 {
        tracing::info!(
            left_for_later,
            "cache clean-up: nothing done, this preparation did not make every listed pipeline (a balanced one \
             leaves some for later; some have no stored shader) and its list does not name those; a preparation \
             that makes them all cleans up"
        );
        return None;
    }
    let Some(cutoff) = grace_for(days).and_then(|grace| SystemTime::now().checked_sub(grace)) else {
        tracing::warn!(?days, "cache clean-up: nothing done, CMAC_CACHE_GC_GRACE_DAYS is out of range");
        return None;
    };
    let began = Instant::now();
    let known = match known() {
        Ok(known) => known,
        Err(why) => {
            tracing::warn!("cache clean-up: nothing done, {why}");
            return None;
        }
    };
    let done = collect(&known, cutoff, mode, began + LIMIT);
    if mode == Mode::Delete {
        cleaned(&known, &done.left);
    }
    tracing::info!(
        ?mode,
        pipelines = done.pipelines,
        temporary_files = done.leftovers,
        mib = done.bytes >> 20,
        still_wanted = known.live.len(),
        old_ones_left = done.left.len(),
        out_of_time = done.out_of_time,
        ms = began.elapsed().as_millis() as u64,
        "cache clean-up: {}",
        if mode == Mode::Delete { "old files deleted" } else { "old files counted, nothing deleted (CMAC_CACHE_GC=1 deletes them)" }
    );
    Some(done)
}

/// The old pipelines of `known` older than `cutoff`, then the temporary files,
/// until `until`.
pub(crate) fn collect(known: &Known, cutoff: SystemTime, mode: Mode, until: Instant) -> Done {
    let mut done = Done::default();
    if mode == Mode::Off {
        return done;
    }
    // A folder that is a link leads out of the cache: no file behind one is taken, as in vodka
    // (its `collect` and `scan`; the temporary files below had the rule, the pipelines had not:
    // the review of 2026-12-22). Looked up once for each of the 256 folders.
    let linked_root = linked(&known.dir);
    let mut linked_folders = [None::<bool>; 256];
    for (i, name) in known.gone.iter().enumerate() {
        if Instant::now() >= until {
            done.out_of_time = true;
            done.left.extend_from_slice(&known.gone[i..]);
            return done;
        }
        // (Checked where they were put together; here once more, beside the deletion.)
        if known.live.contains(name) {
            continue;
        }
        let path = path_of(&known.dir, name);
        let folder = &mut linked_folders[usize::from(name[0])];
        if linked_root || *folder.get_or_insert_with(|| path.parent().is_some_and(linked)) {
            done.left.push(*name);
            continue;
        }
        match take(&path, mode, |file, meta| old_pipeline(file, meta, cutoff)) {
            Taken::Yes(bytes) => {
                done.pipelines += 1;
                done.bytes += bytes;
            }
            Taken::Absent => {}
            Taken::No => done.left.push(*name),
        }
    }
    // (The translated shaders lie in `shaders` beside `pipelines`, as the caches' folders are
    // laid out; a pipeline folder of the player's own has none beside it.)
    let shaders = known.dir.parent().filter(|p| p.ends_with("pipelines")).map(|p| p.with_file_name("shaders"));
    let young = SystemTime::now().checked_sub(LEFTOVER_AGE);
    for root in [Some(known.dir.clone()), shaders].into_iter().flatten() {
        if !leftovers(&root, young, mode, until, &mut done) {
            done.out_of_time = true;
            break;
        }
    }
    done
}

/// The temporary files of processes that are gone, in `root` and its folders
/// of two hex digits; `false` where the time was up.
fn leftovers(root: &Path, before: Option<SystemTime>, mode: Mode, until: Instant, done: &mut Done) -> bool {
    let Some(before) = before else { return true };
    // (Not behind a root that is a link: its folders would each look plain.)
    if linked(root) {
        return true;
    }
    let mut folders = vec![root.to_owned()];
    let Ok(entries) = std::fs::read_dir(root) else { return true };
    folders.extend(
        entries.flatten().filter(|e| e.file_name().to_str().is_some_and(|n| hex(n, 2))).map(|e| e.path()),
    );
    for folder in folders {
        if Instant::now() >= until {
            return false;
        }
        // (A link to elsewhere is not followed.)
        if !std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir() && ordinary(&m)) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let Some(process) = entry.file_name().to_str().and_then(leftover_of) else { continue };
            if !process_gone(process) {
                continue;
            }
            let old = |_: &mut File, meta: &Metadata| meta.modified().is_ok_and(|t| t < before);
            if let Taken::Yes(bytes) = take(&entry.path(), mode, old) {
                done.leftovers += 1;
                done.bytes += bytes;
            }
        }
    }
    true
}

/// The process whose temporary file `name` is: a pipeline's or a manifest's
/// (`<name>.<process>.tmp`), a translated shader's (`.tmp-<process>-<n>`).
/// `None` for every other name.
fn leftover_of(name: &str) -> Option<u32> {
    let number = |digits: &str| {
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse::<u32>().ok())?.filter(|n| *n != 0)
    };
    if let Some(rest) = name.strip_prefix(".tmp-") {
        let (process, count) = rest.split_once('-')?;
        return (!count.is_empty() && count.bytes().all(|b| b.is_ascii_digit())).then(|| number(process))?;
    }
    let (of, process) = name.strip_suffix(".tmp")?.rsplit_once('.')?;
    (hex(of, 30) || of == "warm-manifest-v1").then(|| number(process))?
}

/// Whether no process has the number `id`. One that runs under another user,
/// or a number in use again, counts as there.
fn process_gone(id: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, GetLastError};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: a plain query; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return GetLastError() == ERROR_INVALID_PARAMETER;
        }
        CloseHandle(process);
    }
    false
}

enum Taken {
    /// Deleted, or to be ([`Mode::List`]): its bytes.
    Yes(u64),
    Absent,
    No,
}

/// Deletes the file at `path` if `allowed` says so of it, through the handle
/// it is checked by, which lets nobody write to it or replace it meanwhile; a
/// link is not followed. [`Mode::List`] only checks.
fn take(path: &Path, mode: Mode, allowed: impl Fn(&mut File, &Metadata) -> bool) -> Taken {
    let access = if mode == Mode::Delete { GENERIC_READ | DELETE } else { GENERIC_READ };
    let opened = File::options()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path);
    let mut file = match opened {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Taken::Absent,
        Err(_) => return Taken::No,
    };
    let Ok(meta) = file.metadata() else { return Taken::No };
    if !meta.is_file() || !ordinary(&meta) || !allowed(&mut file, &meta) {
        return Taken::No;
    }
    if mode != Mode::Delete {
        return Taken::Yes(meta.len());
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: a live file opened for deletion, and the structure this class takes with its size.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            size_of_val(&disposition) as u32,
        )
    };
    if ok != 0 { Taken::Yes(meta.len()) } else { Taken::No }
}

fn ordinary(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

/// Whether `folder` is there and is no plain folder: a link or junction to
/// elsewhere, or a file. One that is not there is not linked (its files are
/// simply absent).
fn linked(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder).is_ok_and(|m| !m.is_dir() || !ordinary(&m))
}

/// A pipeline's file by its header and length (`crate::pipeline`'s
/// `blobs.rs`), last written before `cutoff`.
fn old_pipeline(file: &mut File, meta: &Metadata, cutoff: SystemTime) -> bool {
    let mut header = [0u8; 16];
    meta.modified().is_ok_and(|t| t < cutoff)
        && meta.len() > 32
        && file.read_exact(&mut header).is_ok()
        && &header[..8] == b"VICBLOB1"
        && header[8..] == (meta.len() - 32).to_le_bytes()
}

/// Where the pipeline named `name` lies (`blobs.rs` `path_of`).
fn path_of(dir: &Path, name: &Name) -> PathBuf {
    use std::fmt::Write;
    let text = name.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    });
    dir.join(&text[..2]).join(&text[2..])
}

/// `text` is `digits` lower-case hex digits.
fn hex(text: &str, digits: usize) -> bool {
    text.len() == digits && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary one, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(what: &str) -> Folder {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("cmac-cache-gc-{what}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn days_ago(days: u64) -> SystemTime {
        SystemTime::now() - Duration::from_secs(days * 86_400)
    }

    fn file(path: &Path, bytes: &[u8], written: SystemTime) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
        File::options().write(true).open(path).unwrap().set_modified(written).unwrap();
    }

    fn pipeline() -> Vec<u8> {
        let mut bytes = b"VICBLOB1".to_vec();
        bytes.extend(4u64.to_le_bytes());
        bytes.extend([0; 16 + 4]);
        bytes
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(60)
    }

    /// A process number that was in use a moment ago and is not now.
    fn ended_process() -> u32 {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        let id = child.id();
        child.wait().unwrap();
        drop(child);
        id
    }

    #[test]
    fn it_is_on_unless_told_otherwise_and_off_for_a_word_it_does_not_know() {
        for off in ["0", " OFF ", "no", "delete", "2"] {
            assert_eq!(mode_for(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode_for(Some(" List ")), Mode::List);
        for on in [None, Some(""), Some("1"), Some("on")] {
            assert_eq!(mode_for(on), Mode::Delete, "{on:?}");
        }
        // vodka's `opt_out_and_grace_days`.
        assert_eq!(grace_for(None), Some(Duration::from_secs(7 * 86_400)));
        assert_eq!(grace_for(Some("bad")), grace_for(None));
        assert_eq!(grace_for(Some("0")), Some(Duration::ZERO));
        assert_eq!(grace_for(Some(" 30 ")), Some(Duration::from_secs(30 * 86_400)));
        assert_eq!(grace_for(Some("18446744073709551615")), None);
    }

    fn never() -> Result<Known, &'static str> {
        panic!("the manifests were read")
    }

    fn never_told(_: &Known, _: &[Name]) {
        panic!("the names file was written")
    }

    /// (The review, 2026-12-22.) Off, and after a preparation that left listed
    /// pipelines for later, the manifests are not even read.
    #[test]
    fn nothing_is_read_when_off_or_after_a_preparation_that_left_pipelines_for_later() {
        fn damaged() -> Result<Known, &'static str> {
            Err("a kept warm manifest is damaged")
        }
        fn nothing_old() -> Result<Known, &'static str> {
            let dir = std::env::temp_dir().join(format!("cmac-cache-gc-no-folder-{}", std::process::id()));
            Ok(Known { dir, live: HashSet::new(), gone: Vec::new() })
        }
        assert_eq!(asked(Mode::Off, 0, None, never, never_told), None);
        for mode in [Mode::List, Mode::Delete] {
            assert_eq!(asked(mode, 1, None, never, never_told), None, "{mode:?}");
        }
        // A grace nobody can reckon with: neither.
        assert_eq!(asked(Mode::Delete, 0, Some("18446744073709551615"), never, never_told), None);
        // Asked for after a full preparation, the manifests are read. One of them damaged:
        // nothing more. The listing writes no names.
        assert_eq!(asked(Mode::Delete, 0, None, damaged, never_told), None);
        assert_eq!(asked(Mode::List, 0, None, nothing_old, never_told), Some(Done::default()));
    }

    #[test]
    fn only_the_writers_own_temporary_names_are_leftovers() {
        let blob = "ab".repeat(15);
        assert_eq!(leftover_of(&format!("{blob}.1234.tmp")), Some(1234));
        assert_eq!(leftover_of("warm-manifest-v1.77.tmp"), Some(77));
        assert_eq!(leftover_of(".tmp-4321-0"), Some(4321));
        for other in [
            blob.as_str(),
            &"cd".repeat(31),
            "warm-manifest-v1.bin",
            "created-pipelines.bin",
            "notes.12.tmp",
            "warm-manifest-v1.tmp",
            "warm-manifest-v1.0.tmp",
            "warm-manifest-v1.12x.tmp",
            ".tmp-12",
            ".tmp-12-",
            ".tmp-x-1",
            ".tmp--1",
            &format!("{blob}.99999999999.tmp"),
            &format!("{blob}.12.tmp.bin"),
        ] {
            assert_eq!(leftover_of(other), None, "{other}");
        }
    }

    // (Ignored: Windows may give an ended process's number to a new one at once, so the second line can fail on a busy PC.)
    #[test]
    #[ignore = "a process number can be in use again at once"]
    fn a_running_process_is_not_gone() {
        assert!(!process_gone(std::process::id()));
        assert!(process_gone(ended_process()));
    }

    #[test]
    fn only_old_pipelines_nobody_names_are_deleted_and_a_live_one_survives() {
        let folder = Folder::new("pipelines");
        let dir = folder.0.join("pipelines").join("blobs");
        let name = |n: u8| [n; 16];
        let path = |n: u8| path_of(&dir, &name(n));
        for n in 1..=3 {
            file(&path(n), &pipeline(), days_ago(30));
        }
        file(&path(4), &pipeline(), days_ago(1));
        file(&path(5), b"something else of thirty-two bytes and more", days_ago(30));
        let mut torn = pipeline();
        torn.pop();
        file(&path(6), &torn, days_ago(30));
        // 1 is live; 2 is live and, wrongly, also said to be gone; 3 is gone; 4 is too
        // young; 5 and 6 are no pipeline's; 7 has no file.
        let known = Known {
            dir: dir.clone(),
            live: HashSet::from([name(1), name(2)]),
            gone: (2..=7).map(name).collect(),
        };
        let bytes = pipeline().len() as u64;

        // Off and the listing leave every file.
        assert_eq!(collect(&known, days_ago(7), Mode::Off, soon()), Done::default());
        let listed = collect(&known, days_ago(7), Mode::List, soon());
        assert_eq!((listed.pipelines, listed.bytes, listed.left.len()), (1, bytes, 3));
        assert!((1..=6).all(|n| path(n).is_file()));

        // No time: nothing, and all of them left for the next one.
        let late = collect(&known, days_ago(7), Mode::Delete, Instant::now());
        assert_eq!((late.pipelines, late.left.len(), late.out_of_time), (0, 6, true));
        assert!((1..=6).all(|n| path(n).is_file()));

        // A file somebody is writing to stays, and so does its name.
        let busy = File::options().append(true).open(path(3)).unwrap();
        let done = collect(&known, days_ago(7), Mode::Delete, soon());
        assert_eq!((done.pipelines, done.left.contains(&name(3))), (0, true));
        assert!(path(3).is_file());
        drop(busy);

        let done = collect(&known, days_ago(7), Mode::Delete, soon());
        assert_eq!((done.pipelines, done.bytes), (1, bytes));
        assert_eq!(done.left, [name(4), name(5), name(6)]);
        assert!(!path(3).exists());
        assert!([1, 2, 4, 5, 6].into_iter().all(|n| path(n).is_file()));
    }

    /// A junction from `link` to the folder `to` (no right is needed for one).
    fn junction(link: &Path, to: &Path) {
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(to).output().unwrap();
        assert!(made.status.success(), "no junction: {}", String::from_utf8_lossy(&made.stderr));
    }

    /// (The review, 2026-12-22.) A folder of the cache that is a link to
    /// elsewhere: the file behind it is no file of the cache's and stays.
    #[test]
    fn a_pipeline_behind_a_linked_folder_stays() {
        let folder = Folder::new("linked");
        let dir = folder.0.join("pipelines").join("blobs");
        let elsewhere = folder.0.join("elsewhere");
        let name = |n: u8| [n; 16];
        // 3 lies in a plain folder of the cache; the folder of 4 is a junction to another place.
        file(&path_of(&dir, &name(3)), &pipeline(), days_ago(30));
        let behind = elsewhere.join("04".repeat(15));
        file(&behind, &pipeline(), days_ago(30));
        junction(&dir.join("04"), &elsewhere);
        assert!(path_of(&dir, &name(4)).is_file(), "the file is reached through the junction");
        let known = Known { dir: dir.clone(), live: HashSet::new(), gone: vec![name(3), name(4)] };
        assert_eq!(collect(&known, days_ago(7), Mode::List, soon()).pipelines, 1);
        let done = collect(&known, days_ago(7), Mode::Delete, soon());
        assert_eq!((done.pipelines, done.left), (1, vec![name(4)]));
        assert!(!path_of(&dir, &name(3)).exists() && behind.is_file());
        // The pipelines' folder itself a junction: nothing behind it is taken, a temporary
        // file of an ended run neither.
        file(&path_of(&dir, &name(5)), &pipeline(), days_ago(30));
        let stray = dir.join("05").join(format!("{}.{}.tmp", "ab".repeat(15), ended_process()));
        file(&stray, b"half", days_ago(2));
        let linked_dir = folder.0.join("linked-blobs");
        junction(&linked_dir, &dir);
        let known = Known { dir: linked_dir, live: HashSet::new(), gone: vec![name(5)] };
        let done = collect(&known, days_ago(7), Mode::Delete, soon());
        assert_eq!((done.pipelines, done.leftovers, done.left), (0, 0, vec![name(5)]));
        assert!(path_of(&dir, &name(5)).is_file() && stray.is_file());
    }

    #[test]
    fn temporary_files_go_only_with_their_process_and_their_hour() {
        let folder = Folder::new("leftovers");
        let dir = folder.0.join("pipelines").join("blobs");
        let shaders = folder.0.join("shaders");
        let (gone, here) = (ended_process(), std::process::id());
        let blob = "ab".repeat(15);
        let old = days_ago(2);
        let dead = [
            dir.join("ab").join(format!("{blob}.{gone}.tmp")),
            dir.join(format!("warm-manifest-v1.{gone}.tmp")),
            shaders.join("0f").join(format!(".tmp-{gone}-3")),
        ];
        let alive = [
            // A process that runs, a file of this minute, and what is no temporary file.
            dir.join("ab").join(format!("{blob}.{here}.tmp")),
            shaders.join("0f").join(format!(".tmp-{here}-4")),
            dir.join("ab").join(&blob),
            shaders.join("0f").join("cd".repeat(31)),
            dir.join("warm-manifest-v1.bin"),
            // Another folder than the caches' own two-digit ones.
            shaders.join("notes").join(format!(".tmp-{gone}-5")),
        ];
        for path in dead.iter().chain(&alive) {
            file(path, b"VSH1 or half of a pipeline", old);
        }
        let young = dir.join("cd").join(format!("{blob}.{gone}.tmp"));
        file(&young, b"half", SystemTime::now());
        let known = Known { dir, live: HashSet::new(), gone: Vec::new() };
        assert_eq!(collect(&known, days_ago(7), Mode::List, soon()).leftovers, 3);
        assert!(dead.iter().all(|p| p.is_file()));
        assert_eq!(collect(&known, days_ago(7), Mode::Delete, soon()).leftovers, 3);
        assert!(dead.iter().all(|p| !p.exists()));
        assert!(alive.iter().chain([&young]).all(|p| p.is_file()));
    }
}
