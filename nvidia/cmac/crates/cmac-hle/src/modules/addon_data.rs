//! Add-on data packs served to the title (2026-12-19), read-only: a pack's
//! file is read where the title opens the same path on its package drive
//! (`G:`), and names packs add show in that drive's listings. The packs and
//! their order are `mudskipper_menu::addon_data`'s; this is the file layer's
//! side ([`super::files`] asks [`serve`] for every path on the drive).
//!
//! Mounted once at start ([`mount`]), before the title runs, and fixed for
//! the run. `CMAC_NO_ADDONS=1` mounts none. With none mounted, each path on
//! the drive costs one load of [`active`] and nothing else.
//!
//! A change to a path a pack serves (a write, a delete, a rename, new
//! attributes) is refused with "access denied" ([`super::files`]), so a pack
//! is never changed by the game, and neither is the game's own file under it.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use mudskipper_menu::addon_data as packs;
use windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW;

/// The switch that mounts no pack.
pub const OFF: &str = "CMAC_NO_ADDONS";

/// A file or folder a pack serves.
struct Entry {
    host: PathBuf,
    pack: usize,
    dir: bool,
}

struct Overlay {
    /// The drive the packs mirror (`letter - b'A'`).
    drive: usize,
    /// By `packs::key_of` the title's path: files, then folders only packs
    /// have.
    served: HashMap<String, Entry>,
    /// What packs add to each folder's listing, by the folder's key.
    extras: HashMap<String, Vec<packs::Extra>>,
    /// Folders a listing of which packs change (a file replaced or added).
    touched: HashSet<String>,
    mounted: Vec<packs::Mounted>,
}

static OVERLAY: OnceLock<Overlay> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether any pack serves a file.
#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Whether a value of [`OFF`] turns the packs off.
fn off_said(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Mounts the user's enabled packs over `G:`, whose folder is `title`,
/// unless [`OFF`] says not to. Lines for the run's output: which packs and
/// how many files each serves (logged too, with any clash or link left out).
pub fn mount(title: &Path) -> Vec<String> {
    if off_said(std::env::var(OFF).ok().as_deref()) {
        tracing::info!("add-on data: none mounted ({OFF}=1)");
        return vec![format!("none ({OFF}=1)")];
    }
    let Some(root) = packs::root() else { return Vec::new() };
    mount_from(b'G', &root, title)
}

/// [`mount`] from the packs in `root` over the drive `letter`.
pub(crate) fn mount_from(letter: u8, root: &Path, title: &Path) -> Vec<String> {
    let list = packs::list(root);
    let mut lines = Vec::new();
    for pack in &list {
        if pack.refused {
            tracing::warn!(pack = %pack.name, "add-on data: the pack's folder is a link (junction or symbolic link); not mounted");
            lines.push(format!("{}: not mounted, its folder is a link", pack.name));
        } else if !pack.enabled {
            tracing::info!(pack = %pack.name, "add-on data: pack turned off (its `disabled` file)");
        }
        for link in &pack.links {
            tracing::warn!(pack = %pack.name, path = %link, "add-on data: a link inside the pack is left out");
        }
        if pack.truncated {
            tracing::warn!(pack = %pack.name, "add-on data: the pack is too large or too deep; the rest of it is left out");
        }
    }
    let plan = packs::plan(&list, Some(title));
    for (i, c) in plan.collisions.iter().enumerate() {
        if i < 50 {
            tracing::warn!(path = %c.key, winner = %c.winner, loser = %c.loser, "add-on data: two packs have this file; the first is read");
        } else {
            tracing::warn!(more = plan.collisions.len() - 50, "add-on data: more files two packs have (first pack read)");
            break;
        }
    }
    for m in &plan.mounted {
        tracing::info!(
            pack = %m.name, files = m.files, replace = m.replaces, add = m.files - m.replaces, lost = m.lost,
            "add-on data: pack mounted"
        );
        let mut line = format!("{}: {} files ({} replace the game's, {} new)", m.name, m.files, m.replaces, m.files - m.replaces);
        if m.lost > 0 {
            line.push_str(&format!(", {} served by an earlier pack", m.lost));
        }
        lines.push(line);
    }
    let overlay = build(letter, plan);
    let any = !overlay.served.is_empty();
    if OVERLAY.set(overlay).is_ok() {
        ACTIVE.store(any, Ordering::Release);
    }
    lines
}

fn build(letter: u8, plan: packs::Plan) -> Overlay {
    let mut served = HashMap::new();
    let mut touched = HashSet::new();
    for f in &plan.files {
        touched.insert(parent(&f.key).to_owned());
        served.insert(f.key.clone(), Entry { host: f.host.clone(), pack: f.pack, dir: false });
    }
    for (key, host) in &plan.dirs {
        let pack = plan.mounted.iter().position(|m| host.starts_with(&m.dir)).unwrap_or(0);
        served.entry(key.clone()).or_insert(Entry { host: host.clone(), pack, dir: true });
    }
    touched.extend(plan.extras.keys().cloned());
    Overlay {
        drive: usize::from(letter.to_ascii_uppercase() - b'A'),
        served,
        extras: plan.extras.into_iter().collect(),
        touched,
        mounted: plan.mounted,
    }
}

/// The folder part of a key (`""` at the top).
fn parent(key: &str) -> &str {
    key.rsplit_once('\\').map_or("", |(p, _)| p)
}

/// The packs mounted: name, files served, of them those replacing the
/// game's (for the menu).
pub fn mounted() -> Vec<(String, usize, usize)> {
    OVERLAY.get().map(|o| o.mounted.iter().map(|m| (m.name.clone(), m.files, m.replaces)).collect()).unwrap_or_default()
}

/// A pack's name by its index.
pub(crate) fn pack_name(pack: usize) -> Option<&'static str> {
    OVERLAY.get()?.mounted.get(pack).map(|m| m.name.as_str())
}

/// The host path (NUL-terminated) and pack for the drive `drive`'s `tail`
/// (what follows `X:`), where a pack serves it. `verbatim`: the title asked
/// in the `\\?\` form, or the path is long; the host path takes that form.
pub(crate) fn serve(drive: usize, tail: &[u16], verbatim: bool) -> Option<(Vec<u16>, usize)> {
    let o = OVERLAY.get()?;
    if drive != o.drive {
        return None;
    }
    let key = packs::key_of(&String::from_utf16_lossy(tail));
    if key.is_empty() {
        return None;
    }
    let e = o.served.get(&key)?;
    let mut host: Vec<u16> = e.host.as_os_str().encode_wide().collect();
    if e.dir && tail.last().is_some_and(|c| *c == u16::from(b'\\') || *c == u16::from(b'/')) {
        host.push(u16::from(b'\\'));
    }
    if verbatim || host.len() >= 248 {
        host = long_form(&host);
    }
    host.push(0);
    Some((host, e.pack))
}

/// `path` (absolute) in the `\\?\` form.
fn long_form(path: &[u16]) -> Vec<u16> {
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    if path.starts_with(&prefix) {
        return path.to_vec();
    }
    if let Some(unc) = path.strip_prefix(&[u16::from(b'\\'); 2][..]) {
        let mut out: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        out.extend_from_slice(unc);
        return out;
    }
    [&prefix[..], path].concat()
}

// Listings. A `FindFirstFile` on the drive whose folder packs change is
// kept here: the host's names first (a file a pack replaces shown with the
// pack's size and times), then the names packs add.

const ERROR_NO_MORE_FILES: u32 = 18;

struct Find {
    /// The host's search; `None` when only packs have names here.
    host: Option<usize>,
    host_done: bool,
    /// The folder's key, to look a host name up.
    dir: String,
    pending: std::collections::VecDeque<packs::Extra>,
}

static FINDS: Mutex<Option<HashMap<usize, Find>>> = Mutex::new(None);
/// Handles of searches only packs answer: never a kernel handle's value.
static NEXT_OWN: AtomicUsize = AtomicUsize::new(0x4D55_0000_0000);

fn finds<R>(f: impl FnOnce(&mut HashMap<usize, Find>) -> R) -> R {
    let mut guard = FINDS.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// The folder key and the pattern of a search path's `tail` on the drive,
/// where its last part holds a wildcard.
fn search_of(tail: &str) -> Option<(String, String)> {
    let (dir, pattern) = match tail.rfind(['\\', '/']) {
        Some(at) => (&tail[..at], &tail[at + 1..]),
        None => ("", tail),
    };
    pattern.contains(['*', '?']).then(|| (packs::key_of(dir), pattern.to_owned()))
}

/// After the host's `FindFirstFile*` of `path` on drive `drive` (its
/// `tail`), which gave `handle` (`-1`: none) and filled `data`: the handle
/// the title gets, and how many names packs add. Searches of folders packs
/// do not change are left as they are.
pub(crate) fn find_first(drive: usize, tail: &[u16], handle: *mut c_void, data: *mut c_void) -> (*mut c_void, usize) {
    let Some(o) = OVERLAY.get().filter(|o| o.drive == drive) else { return (handle, 0) };
    let Some((dir, pattern)) = search_of(&String::from_utf16_lossy(tail)) else { return (handle, 0) };
    if !o.touched.contains(&dir) || data.is_null() {
        return (handle, 0);
    }
    let extras: std::collections::VecDeque<packs::Extra> = o
        .extras
        .get(&dir)
        .into_iter()
        .flatten()
        .filter(|e| packs::matches(&pattern, &e.name))
        .cloned()
        .collect();
    let added = extras.len();
    let data = data.cast::<WIN32_FIND_DATAW>();
    if handle as isize != -1 {
        // SAFETY: the host filled the title's struct.
        patch(o, &dir, unsafe { &mut *data });
        finds(|f| f.insert(handle as usize, Find { host: Some(handle as usize), host_done: false, dir, pending: extras }));
        return (handle, added);
    }
    let mut pending = extras;
    let Some(first) = pending.pop_front() else { return (handle, 0) };
    // SAFETY: the title's struct.
    if !fill(&first, unsafe { &mut *data }) {
        return (handle, 0);
    }
    let own = NEXT_OWN.fetch_add(4, Ordering::Relaxed);
    finds(|f| f.insert(own, Find { host: None, host_done: true, dir, pending }));
    // SAFETY: plain call; the search succeeded.
    unsafe { windows_sys::Win32::Foundation::SetLastError(0) };
    (own as *mut c_void, added)
}

/// `FindNextFileW` of a search kept here (`None`: not one; the host's).
pub(crate) fn find_next(handle: *mut c_void, data: *mut c_void) -> Option<i32> {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    let o = OVERLAY.get()?;
    let (host, host_done, dir) = finds(|f| f.get(&(handle as usize)).map(|s| (s.host, s.host_done, s.dir.clone())))?;
    let data = data.cast::<WIN32_FIND_DATAW>();
    if let (Some(h), false) = (host, host_done) {
        let next = super::files::host!("kernel32.dll", "FindNextFileW": extern "system" fn(*mut c_void, *mut c_void) -> i32);
        if next(h as *mut c_void, data.cast()) != 0 {
            // SAFETY: the host filled the title's struct.
            patch(o, &dir, unsafe { &mut *data });
            return Some(1);
        }
        // SAFETY: plain call.
        if unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
            return Some(0);
        }
        finds(|f| f.get_mut(&(handle as usize)).map(|s| s.host_done = true));
    }
    loop {
        let Some(extra) = finds(|f| f.get_mut(&(handle as usize)).and_then(|s| s.pending.pop_front())) else {
            // SAFETY: plain call.
            unsafe { SetLastError(ERROR_NO_MORE_FILES) };
            return Some(0);
        };
        // SAFETY: the title's struct.
        if fill(&extra, unsafe { &mut *data }) {
            return Some(1);
        }
    }
}

/// `FindClose` of a search kept here (`None`: not one; the host's).
pub(crate) fn find_close(handle: *mut c_void) -> Option<i32> {
    let search = finds(|f| f.remove(&(handle as usize)))?;
    Some(match search.host {
        Some(h) => super::files::host!("kernel32.dll", "FindClose": extern "system" fn(*mut c_void) -> i32)(h as *mut c_void),
        None => 1,
    })
}

/// A host entry of a file a pack replaces shows the pack's file.
fn patch(o: &Overlay, dir: &str, data: &mut WIN32_FIND_DATAW) {
    let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
    let name = String::from_utf16_lossy(&data.cFileName[..len]);
    let key = if dir.is_empty() { packs::key_of(&name) } else { packs::key_of(&format!("{dir}\\{name}")) };
    if let Some(e) = o.served.get(&key).filter(|e| !e.dir)
        && let Ok(meta) = std::fs::metadata(&e.host)
    {
        times(&meta, data);
    }
}

/// `data` for a name a pack adds; false if its file is gone.
fn fill(extra: &packs::Extra, data: &mut WIN32_FIND_DATAW) -> bool {
    let Ok(meta) = std::fs::metadata(&extra.host) else { return false };
    // SAFETY: a plain-data struct; all zeros is valid.
    *data = unsafe { std::mem::zeroed() };
    times(&meta, data);
    let name: Vec<u16> = extra.name.encode_utf16().take(data.cFileName.len() - 1).collect();
    data.cFileName[..name.len()].copy_from_slice(&name);
    true
}

fn times(meta: &std::fs::Metadata, data: &mut WIN32_FIND_DATAW) {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Foundation::FILETIME;
    let ft = |t: u64| FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    data.dwFileAttributes = meta.file_attributes();
    data.ftCreationTime = ft(meta.creation_time());
    data.ftLastAccessTime = ft(meta.last_access_time());
    data.ftLastWriteTime = ft(meta.last_write_time());
    let size = if meta.is_dir() { 0 } else { meta.file_size() };
    data.nFileSizeHigh = (size >> 32) as u32;
    data.nFileSizeLow = size as u32;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_off_switch_reads_one() {
        assert!(off_said(Some("1")) && off_said(Some("1 ")));
        assert!(!off_said(Some("0")) && !off_said(None));
    }

    #[test]
    fn searches_split_into_folder_and_pattern() {
        assert_eq!(search_of(r"\Data\*.rpf"), Some(("data".into(), "*.rpf".into())));
        assert_eq!(search_of("*"), Some((String::new(), "*".into())));
        assert_eq!(search_of(r"\data\exact.rpf"), None);
    }

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// The names a search of `pattern` lists, through the title's own calls.
    fn listing(pattern: &str) -> Vec<(String, u64)> {
        use super::super::files::{FindClose, FindFirstFileW, FindNextFileW};
        let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
        let name = |d: &WIN32_FIND_DATAW| {
            let len = d.cFileName.iter().position(|&c| c == 0).unwrap();
            (String::from_utf16_lossy(&d.cFileName[..len]), u64::from(d.nFileSizeHigh) << 32 | u64::from(d.nFileSizeLow))
        };
        let h = FindFirstFileW(w(pattern).as_ptr(), (&raw mut data).cast());
        if h as isize == -1 {
            return Vec::new();
        }
        let mut out = vec![name(&data)];
        while FindNextFileW(h, (&raw mut data).cast()) != 0 {
            out.push(name(&data));
        }
        assert_eq!(unsafe { windows_sys::Win32::Foundation::GetLastError() }, ERROR_NO_MORE_FILES);
        assert_ne!(FindClose(h), 0);
        out.retain(|(n, _)| n != "." && n != "..");
        out.sort();
        out
    }

    /// The whole path through the file layer, on dummy files in a fresh
    /// temporary folder (the only test that mounts: the overlay is set once
    /// a process). The drive is `P:`, not the package's `G:`.
    #[test]
    fn a_pack_is_read_listed_and_never_changed() {
        use super::super::files::{CreateFileW, DeleteFileW, _wfopen, mount_at, translate};
        use std::io::Read;
        use std::os::windows::io::FromRawHandle;
        let base = std::env::temp_dir().join(format!("addon-data-hle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let put = |rel: &str, bytes: &[u8]| {
            let p = base.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        };
        put(r"title\data\stock.bin", b"stock");
        put(r"title\data\keep.bin", b"keep");
        put(r"addons\one\Data\STOCK.bin", b"pack");
        put(r"addons\one\data\new.bin", b"new!!!");
        put(r"addons\one\newdir\f.bin", b"f");
        put(r"addons\two\data\stock.bin", b"two");
        put(r"addons\off\data\keep.bin", b"off");
        put(r"addons\off\disabled", b"");
        let title = base.join("title");
        mount_at('P', &title);
        let lines = mount_from(b'P', &base.join("addons"), &title);
        assert!(active());
        assert_eq!(lines[0], "one: 3 files (1 replace the game's, 2 new)");
        assert_eq!(lines[1], "two: 0 files (0 replace the game's, 0 new), 1 served by an earlier pack");
        assert_eq!(mounted(), [("one".to_owned(), 3, 1), ("two".to_owned(), 0, 0)]);

        // Read: the first pack's file, whatever the case or the `..`.
        let read = |path: &str| {
            let h = CreateFileW(w(path).as_ptr(), 0x8000_0000, 1, std::ptr::null(), 3, 0, std::ptr::null_mut());
            assert_ne!(h as isize, -1, "{path}");
            let mut text = String::new();
            unsafe { std::fs::File::from_raw_handle(h) }.read_to_string(&mut text).unwrap();
            text
        };
        assert_eq!(read(r"P:\data\stock.bin"), "pack");
        assert_eq!(read(r"p:/DATA/x/../Stock.BIN"), "pack");
        assert_eq!(read(r"P:\data\keep.bin"), "keep", "the turned-off pack is not read");
        assert_eq!(read(r"P:\newdir\f.bin"), "f");
        let host = translate(&w(r"P:\newdir")[..9]).unwrap();
        assert_eq!(String::from_utf16_lossy(&host[..host.len() - 1]), base.join(r"addons\one\newdir").display().to_string());

        // Never changed: writes, deletes and CRT writes are refused.
        let h = CreateFileW(w(r"P:\data\stock.bin").as_ptr(), 0x4000_0000, 0, std::ptr::null(), 3, 0, std::ptr::null_mut());
        assert_eq!(h as isize, -1);
        assert_eq!(unsafe { windows_sys::Win32::Foundation::GetLastError() }, 5);
        let h = CreateFileW(w(r"P:\data\new.bin").as_ptr(), 0x8000_0000, 0, std::ptr::null(), 2, 0, std::ptr::null_mut());
        assert_eq!(h as isize, -1, "CREATE_ALWAYS empties the file");
        assert_eq!(DeleteFileW(w(r"P:\data\stock.bin").as_ptr()), 0);
        assert!(_wfopen(w(r"P:\data\stock.bin").as_ptr(), w("wb").as_ptr()).is_null());
        assert_eq!(std::fs::read(base.join(r"addons\one\Data\STOCK.bin")).unwrap(), b"pack");
        assert_eq!(std::fs::read(base.join(r"title\data\stock.bin")).unwrap(), b"stock");
        // A path no pack serves is the game's own, writes and all.
        let h = CreateFileW(w(r"P:\data\made.tmp").as_ptr(), 0x4000_0000, 0, std::ptr::null(), 2, 0, std::ptr::null_mut());
        assert_ne!(h as isize, -1);
        drop(unsafe { std::fs::File::from_raw_handle(h) });
        assert!(title.join(r"data\made.tmp").is_file());
        assert_ne!(DeleteFileW(w(r"P:\data\made.tmp").as_ptr()), 0);

        // Listed: the replaced file at the pack's size, the new ones added.
        assert_eq!(listing(r"P:\data\*"), [("keep.bin".to_owned(), 4), ("new.bin".to_owned(), 6), ("stock.bin".to_owned(), 4)]);
        assert_eq!(listing(r"P:\data\n*.bin"), [("new.bin".to_owned(), 6)]);
        assert_eq!(listing(r"P:\newdir\*"), [("f.bin".to_owned(), 1)], "a folder only a pack has");
        assert!(listing(r"P:\*").iter().any(|(n, _)| n == "newdir"));
        assert!(listing(r"P:\data\zzz*").is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn long_paths_take_the_verbatim_form() {
        let w = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(long_form(&w(r"C:\a")), w(r"\\?\C:\a"));
        assert_eq!(long_form(&w(r"\\srv\share\a")), w(r"\\?\UNC\srv\share\a"));
        assert_eq!(long_form(&w(r"\\?\C:\a")), w(r"\\?\C:\a"));
    }
}
