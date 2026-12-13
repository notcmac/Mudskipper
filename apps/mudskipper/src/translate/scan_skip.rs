//! The Translate step's scan of the game's files passed over when nothing
//! its outcome depends on changed (B1 of the loading review, 2026-12-12).
//!
//! `mudskipper shaders` read every game file under 2 GB on each Play (44 GB,
//! some 41 s) to find the title's shader containers, though all 25,985 of
//! them were in the cache already. A full scan now leaves a record beside
//! the cache ([`STAMP`]): a key of what the outcome depends on, how it went,
//! and the cache entry each container's translation is kept in. The next
//! scan with the same key, while every one of those entries is still there,
//! is passed over: it would only have found each of them in the cache.
//!
//! The key holds:
//! - each game file's name, size, times (written, created, changed) and its
//!   file system identity (volume and file index), so a file written,
//!   replaced, added or taken away changes it; any file or folder that
//!   cannot be looked at gives no key, and the scan runs;
//! - the translator's side (`mudskipper_gpu::shader_cache::scan_key`): the
//!   key its translations are kept by (its version, its settings, what it
//!   was told of the card), the probe's, and the build of the translator
//!   (a full scan translates again what an earlier build made);
//! - the scanner's own code (what finds the containers in the files);
//! - the size limit of files read.
//!
//! A full scan that met a file it could not read, or a container whose
//! translation failed for another reason than the translator's (the cache
//! could not be written), or that kept a translation outside the cache,
//! leaves no record: the next one scans again. `MUD_SCAN_SKIP=0` scans
//! every time (and still leaves the record).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The record of the last full scan, in the shader cache's folder.
pub(crate) const STAMP: &str = "scan-stamp.txt";
/// The form of the record and of its key.
const FORM: &str = "mudskipper shader scan 1";

/// The scanner's own code: what finds the containers in a file
/// (`crate::shader::sources`, SGD5's records), the walk, and what is done
/// with them (`super::precompile`). The translator's code is in its key.
const SCANNER: [&[u8]; 4] = [
    include_bytes!("../shader.rs"),
    include_bytes!("../shader/scan.rs"),
    include_bytes!("../translate.rs"),
    include_bytes!("../../../../crates/mudskipper-game/src/sgd5.rs"),
];

/// `MUD_SCAN_SKIP` (on unset; `0`: every Translate scans the game's files).
pub(crate) fn on() -> bool {
    std::env::var_os("MUD_SCAN_SKIP").is_none_or(|v| v != "0")
}

/// The key of a scan of `roots` (files up to `limit` bytes read) by the
/// translator whose side is `translator`; `None` where a file or folder
/// could not be looked at.
pub(crate) fn key(roots: &[PathBuf], translator: &str, limit: u64) -> Option<String> {
    let mut h = blake3::Hasher::new();
    h.update(FORM.as_bytes());
    h.update(&[0]);
    h.update(translator.as_bytes());
    h.update(&[0]);
    for code in SCANNER {
        h.update(&(code.len() as u64).to_le_bytes());
        h.update(code);
    }
    h.update(&limit.to_le_bytes());
    for root in roots {
        h.update(&[1]);
        h.update(root.as_os_str().as_encoded_bytes());
        h.update(&[0]);
        for entry in walkdir::WalkDir::new(root).sort_by_file_name() {
            let entry = entry.ok()?;
            let kind = entry.file_type();
            h.update(&[2, u8::from(kind.is_file()) | (u8::from(kind.is_dir()) << 1) | (u8::from(kind.is_symlink()) << 2)]);
            h.update(entry.path().as_os_str().as_encoded_bytes());
            h.update(&[0]);
            if kind.is_file() {
                h.update(&identity(entry.path()).ok()?);
            }
        }
    }
    Some(h.finalize().to_hex().to_string())
}

/// What tells a file apart from the same file changed or replaced: its size,
/// its times (written, created, and changed, which a write sets even where
/// the written time is put back) and its file system identity.
#[cfg(windows)]
fn identity(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileBasicInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    };
    // (Its attributes only: no read of what it holds.)
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)?;
    let handle = file.as_raw_handle();
    // SAFETY: an open handle of ours and structures of the sizes the calls are given.
    let (info, basic) = unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(handle, &mut info) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut basic: FILE_BASIC_INFO = std::mem::zeroed();
        if GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        ) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
        (info, basic)
    };
    let time = |t: windows_sys::Win32::Foundation::FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let words = [
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow),
        time(info.ftCreationTime),
        time(info.ftLastWriteTime),
        basic.ChangeTime as u64,
    ];
    Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect())
}

#[cfg(not(windows))]
fn identity(path: &Path) -> std::io::Result<Vec<u8>> {
    let m = std::fs::metadata(path)?;
    let written = m.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    Ok([u128::from(m.len()), written].iter().flat_map(|w| w.to_le_bytes()).collect())
}

/// The record of a full scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) key: String,
    /// Files read.
    pub(crate) files: usize,
    /// Translations in the cache.
    pub(crate) shaders: usize,
    /// Reason, how many, and the first one's hash, of those that do not
    /// translate.
    pub(crate) failed: Vec<(String, usize, String)>,
    /// The cache entry of each translation.
    pub(crate) entries: Vec<PathBuf>,
}

/// One line of the record: tabs and line ends made spaces.
fn flat(text: &str) -> String {
    text.replace(['\t', '\r', '\n'], " ")
}

impl Stamp {
    pub(crate) fn text(&self) -> String {
        let mut out = format!("{FORM}\nkey {}\nfiles {}\nshaders {}\n", self.key, self.files, self.shaders);
        for (why, n, hash) in &self.failed {
            out += &format!("failed\t{n}\t{}\t{}\n", flat(hash), flat(why));
        }
        for entry in &self.entries {
            out += &format!("entry\t{}\n", flat(&entry.to_string_lossy()));
        }
        out + "end\n"
    }

    pub(crate) fn parse(text: &str) -> Option<Stamp> {
        let mut lines = text.lines();
        if lines.next()? != FORM {
            return None;
        }
        let mut field = |name: &str| lines.next()?.strip_prefix(name)?.strip_prefix(' ').map(str::to_owned);
        let key = field("key")?;
        let files = field("files")?.parse().ok()?;
        let shaders = field("shaders")?.parse().ok()?;
        let mut stamp = Stamp { key, files, shaders, failed: Vec::new(), entries: Vec::new() };
        for line in lines {
            if line == "end" {
                return Some(stamp);
            }
            let mut parts = line.split('\t');
            match parts.next()? {
                "failed" => {
                    let n = parts.next()?.parse().ok()?;
                    let hash = parts.next()?.to_owned();
                    stamp.failed.push((parts.next()?.to_owned(), n, hash));
                }
                "entry" => stamp.entries.push(PathBuf::from(parts.next()?)),
                _ => return None,
            }
        }
        // (Cut short: no record.)
        None
    }
}

/// The record in `dir` where its key is `key` and every translation it
/// lists is still in the cache; else why the scan runs.
pub(crate) fn fresh(dir: &Path, key: &str) -> Result<Stamp, String> {
    let text = std::fs::read_to_string(dir.join(STAMP)).map_err(|_| "no record of an earlier full scan".to_owned())?;
    let stamp = Stamp::parse(&text).ok_or_else(|| "the record of the last full scan does not read".to_owned())?;
    if stamp.key != key {
        return Err("the game's files, the translator or its settings changed since the last full scan".to_owned());
    }
    let gone = missing(&stamp.entries);
    if gone > 0 {
        return Err(format!("{gone} translations of the last full scan are no longer in the cache"));
    }
    Ok(stamp)
}

/// How many of `entries` are not files, looked at on a few threads.
fn missing(entries: &[PathBuf]) -> usize {
    let gone = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    std::thread::scope(|s| {
        for part in entries.chunks(entries.len().div_ceil(threads).max(1)) {
            let gone = &gone;
            s.spawn(move || {
                let n = part.iter().filter(|p| !p.is_file()).count();
                gone.fetch_add(n, Ordering::Relaxed);
            });
        }
    });
    gone.into_inner()
}

/// Keeps `stamp` in `dir` (written whole, then put in place).
pub(crate) fn write(dir: &Path, stamp: &Stamp) -> std::io::Result<()> {
    let tmp = dir.join(format!("{STAMP}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, stamp.text())?;
    std::fs::rename(&tmp, dir.join(STAMP)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// No record in `dir`: the next Translate scans.
pub(crate) fn remove(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(STAMP));
}

/// Whether a failure `why` of `precompile` is the translator's (the same
/// next time): the cache's converter failed. Others (the cache could not
/// be written) may not happen again.
pub(crate) fn translator_failure(why: &str) -> bool {
    why.starts_with("converter ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp() -> Stamp {
        Stamp {
            key: "abc".into(),
            files: 93,
            shaders: 2,
            failed: vec![("resources: odd\tthing\nhere".into(), 3, "0123456789abcdef".into())],
            entries: vec![PathBuf::from(r"C:\cache\shaders\ab\cdef"), PathBuf::from(r"C:\cache\shaders\01\2345")],
        }
    }

    #[test]
    fn the_record_reads_back_and_a_torn_one_does_not() {
        let s = stamp();
        let text = s.text();
        let back = Stamp::parse(&text).unwrap();
        assert_eq!(back.failed[0].0, "resources: odd thing here", "tabs and line ends made spaces");
        assert_eq!(Stamp { failed: s.failed.clone(), ..back.clone() }, s);
        // Cut anywhere before its end: no record.
        for cut in [0, 10, text.len() / 2, text.len() - 4] {
            assert_eq!(Stamp::parse(&text[..cut]), None, "cut at {cut}");
        }
        assert_eq!(Stamp::parse(&text.replace(FORM, "mudskipper shader scan 0")), None, "another form");
    }

    #[test]
    fn the_key_follows_the_files_the_translator_and_the_limit() {
        let root = tempfile::tempdir().unwrap();
        let roots = vec![root.path().to_path_buf()];
        std::fs::create_dir(root.path().join("sub")).unwrap();
        std::fs::write(root.path().join("sub").join("a.bin"), b"one").unwrap();
        let first = key(&roots, "translator", 4).unwrap();
        assert_eq!(key(&roots, "translator", 4), Some(first.clone()), "the same files: the same key");
        assert_ne!(key(&roots, "translator 2", 4).unwrap(), first, "another translator");
        assert_ne!(key(&roots, "translator", 5).unwrap(), first, "another limit");
        // A file written (even of the same size and put back to its written time).
        let a = root.path().join("sub").join("a.bin");
        let written = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&a, b"two").unwrap();
        std::fs::File::options().write(true).open(&a).unwrap().set_modified(written).unwrap();
        let rewritten = key(&roots, "translator", 4).unwrap();
        assert_ne!(rewritten, first, "a file written");
        // One added, then taken away again.
        std::fs::write(root.path().join("b.bin"), b"").unwrap();
        let added = key(&roots, "translator", 4).unwrap();
        assert_ne!(added, rewritten, "a file added");
        std::fs::remove_file(root.path().join("b.bin")).unwrap();
        assert_eq!(key(&roots, "translator", 4).unwrap(), rewritten, "and taken away");
        // A root that is not there: no key.
        assert_eq!(key(&[root.path().join("missing")], "translator", 4), None);
    }

    #[test]
    fn a_record_is_fresh_only_with_its_key_and_all_its_entries() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("ab").join("cdef");
        std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
        std::fs::write(&entry, b"VSH2").unwrap();
        assert_eq!(fresh(dir.path(), "abc").unwrap_err(), "no record of an earlier full scan");
        let s = Stamp { entries: vec![entry.clone()], failed: Vec::new(), ..stamp() };
        write(dir.path(), &s).unwrap();
        assert_eq!(fresh(dir.path(), "abc"), Ok(s.clone()));
        assert!(fresh(dir.path(), "abd").unwrap_err().contains("changed since the last full scan"));
        std::fs::remove_file(&entry).unwrap();
        assert_eq!(fresh(dir.path(), "abc").unwrap_err(), "1 translations of the last full scan are no longer in the cache");
        remove(dir.path());
        assert!(fresh(dir.path(), "abc").is_err());
        std::fs::write(dir.path().join(STAMP), "torn").unwrap();
        assert_eq!(fresh(dir.path(), "abc").unwrap_err(), "the record of the last full scan does not read");
    }

    #[test]
    fn only_the_translators_own_failures_keep_a_record() {
        assert!(translator_failure("converter shader.dxil v1: resources: an odd load"));
        assert!(!translator_failure("Access is denied. (os error 5)"));
    }

    #[test]
    fn many_entries_are_counted_on_threads() {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = Vec::new();
        for n in 0..50 {
            let p = dir.path().join(format!("{n}"));
            if n % 7 != 0 {
                std::fs::write(&p, b"x").unwrap();
            }
            entries.push(p);
        }
        assert_eq!(missing(&entries), 8);
        assert_eq!(missing(&[]), 0);
    }
}
