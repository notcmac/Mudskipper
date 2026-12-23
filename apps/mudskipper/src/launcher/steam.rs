//! "Add to Steam" (2026-12-22, the owner: "add an 'Add to Steam' option to
//! the Mudskipper launcher like LARP More Better"). Settings > Launcher >
//! Steam library puts this launcher in the player's Steam library as a
//! non-Steam game, so that Steam starts it (with its overlay and its
//! controller settings).
//!
//! It follows LARP More Better v0.8.1 (larp-more-better, GPL-3.0-or-later),
//! `launcher/apps/larp-launcher/src/steam_shortcut.rs` and `discover.rs`
//! (`steam_roots`): Steam's folder from `HKCU\Software\Valve\Steam`, its
//! users from the folders of `userdata`, the list of non-Steam games read
//! strictly from `userdata\<user>\config\shortcuts.vdf` (a missing file is an
//! empty list), the new entry's fields, its id (the CRC-32 of the quoted
//! path and the name with the top bit set), nothing written while Steam
//! runs (Steam writes the list again as it closes), the list looked at once
//! more just before the write, and the new list put in place in one step.
//!
//! Mudskipper's own, and why:
//!
//! - No entry already in the list is written again: the new entry's bytes
//!   are put in before the byte that ends the list and every other byte of
//!   the file stays where it was (LMB reads the list into a tree and writes
//!   the tree back, after checking that an unchanged tree gives the same
//!   bytes). An entry that already starts this launcher is left as it is and
//!   the player is told it is there (LMB brings such an entry up to date).
//! - One copy of the list as it was before Mudskipper's first change stays
//!   beside it (`shortcuts.vdf.mudskipper-backup`), never written over (LMB
//!   keeps its last three copies in its own folder).
//! - Steam is not closed for the player: they are asked to close it (LMB has
//!   a "Close Steam for me" switch that runs `steam.exe -shutdown`).
//! - With several Steam users the entry goes to the one who signed in last
//!   (`config\loginusers.vdf`), and the player is told whose library it is
//!   (LMB shows "Steam account 1 of 3" and takes the first until changed).
//! - The entry starts the launcher itself, with no launch options: the
//!   launcher has no way to start playing at once (LMB's entry passes
//!   `--play`). Its icon is the launcher's own; no pictures are written to
//!   Steam's `grid` folder (LMB draws five).
//!
//! Nothing here needs administrator rights: the registry is only read, and
//! the files are the player's own.

use std::fs;
use std::io::{Read as _, Write as _};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use mudskipper_core::i18n::{format as tf, text as t};

/// The entry's name in Steam.
const NAME: &str = "Mudskipper";
/// Steam's list of non-Steam games, in a user's `config` folder.
const FILE: &str = "shortcuts.vdf";
/// The list as it was before Mudskipper's first change, beside it.
const BACKUP: &str = "shortcuts.vdf.mudskipper-backup";
/// The new list, and the copy of the old one, while they are written: files
/// beside the list for the moment before they are moved to their names.
const NEW: &str = "shortcuts.vdf.mudskipper-new";
const BACKUP_NEW: &str = "shortcuts.vdf.mudskipper-backup-new";
/// The most a list may hold to be read (LMB's bounds).
const MAX: usize = 16 << 20;
const MAX_FIELDS: usize = 200_000;
const MAX_DEPTH: u8 = 32;
/// A list without entries: what a missing file stands for (LMB's `EMPTY`).
const EMPTY: &[u8] = b"\0shortcuts\0\x08\x08";

/// CRC-32 as zip files have it (LMB's `crc32fast::hash`).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// The id Steam knows a non-Steam game by (its pictures and controller
/// settings are kept under it): the CRC-32 of the quoted path and the name,
/// the top bit set (LMB's `upsert`).
fn id_of(exe: &str, name: &str) -> u32 {
    crc32(format!("\"{exe}\"{name}").as_bytes()) | 0x8000_0000
}

/// A number written with digits alone (an entry's place, a user's folder).
fn number(text: &[u8]) -> Option<u32> {
    let all_digits = !text.is_empty() && text.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(text).ok().filter(|_| all_digits)?.parse().ok()
}

/// One entry of the list, as it stands in the file.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    /// Its place in the list (its name in the file: "0", "1" ...).
    key: u32,
    /// Its bytes: from its type byte to the byte that ends it.
    at: Range<usize>,
    appid: Option<u32>,
    /// `AppName` and `Exe` where they are texts (not ended by their NUL).
    name: Option<Vec<u8>>,
    exe: Option<Vec<u8>>,
}

/// The list: its entries, and where a new one goes (the byte that ends it).
#[derive(Debug, PartialEq)]
struct List {
    entries: Vec<Entry>,
    end: usize,
}

/// Reads Steam's binary lists: a field is a type byte, its name up to a NUL
/// and its value. 0 is a group (fields up to a byte 8), 1 a text up to a
/// NUL, 2, 3, 4 and 6 four bytes, 7 eight; anything else is not read (LMB's
/// `object`).
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    fields: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&end| end <= self.data.len());
        let end = end.ok_or_else(|| format!("it ends in the middle of a value (byte {})", self.at))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    /// A text up to its NUL, which is passed over.
    fn text(&mut self) -> Result<&'a [u8], String> {
        let rest = &self.data[self.at..];
        let n = rest.iter().position(|&b| b == 0).ok_or_else(|| format!("a text has no end (byte {})", self.at))?;
        self.at += n + 1;
        Ok(&rest[..n])
    }

    /// One field after its type byte: its name and its value's bytes.
    fn field(&mut self, kind: u8, depth: u8) -> Result<(&'a [u8], &'a [u8]), String> {
        self.fields += 1;
        if self.fields > MAX_FIELDS {
            return Err("it holds too many fields".to_owned());
        }
        let name = self.text()?;
        let from = self.at;
        match kind {
            0 => self.group(depth + 1)?,
            1 => {
                self.text()?;
            }
            2 | 3 | 4 | 6 => {
                self.take(4)?;
            }
            7 => {
                self.take(8)?;
            }
            other => return Err(format!("it holds a field of a kind not known here ({other}, byte {from})")),
        }
        Ok((name, &self.data[from..self.at]))
    }

    /// The rest of a group: its fields up to the byte that ends it.
    fn group(&mut self, depth: u8) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("its groups are nested too deep".to_owned());
        }
        loop {
            let kind = self.byte()?;
            if kind == 8 {
                return Ok(());
            }
            self.field(kind, depth)?;
        }
    }
}

/// The list in `data`, read whole: `Err` with what is wrong where anything
/// is not as Steam writes it (then nothing is to be written).
fn parse(data: &[u8]) -> Result<List, String> {
    if data.len() > MAX {
        return Err("it is larger than 16 MB".to_owned());
    }
    let mut r = Reader { data, at: 0, fields: 0 };
    if r.byte()? != 0 || !r.text()?.eq_ignore_ascii_case(b"shortcuts") {
        return Err("it does not start with the list of shortcuts".to_owned());
    }
    let mut entries: Vec<Entry> = Vec::new();
    let mut numbers = std::collections::BTreeSet::new();
    let end = loop {
        let from = r.at;
        let kind = r.byte()?;
        if kind == 8 {
            break from;
        }
        if kind != 0 {
            return Err(format!("the entry at byte {from} is not a group"));
        }
        // (An entry counts as a field too, as in LMB's `object`.)
        r.fields += 1;
        if r.fields > MAX_FIELDS {
            return Err("it holds too many fields".to_owned());
        }
        let key = number(r.text()?).ok_or_else(|| format!("the entry at byte {from} has no number"))?;
        if !numbers.insert(key) {
            return Err(format!("two entries have the number {key}"));
        }
        let mut entry = Entry { key, at: from..from, appid: None, name: None, exe: None };
        let mut seen = [false; 3];
        loop {
            let kind = r.byte()?;
            if kind == 8 {
                break;
            }
            let (name, value) = r.field(kind, 2)?;
            // (The names as Steam writes them now, and in small letters as it
            // did before: LMB's `get` reads both.)
            let Some(which) = [&b"appid"[..], b"AppName", b"Exe"].iter().position(|n| name.eq_ignore_ascii_case(n)) else { continue };
            if std::mem::replace(&mut seen[which], true) {
                return Err(format!("entry {key} has two fields named {}", String::from_utf8_lossy(name)));
            }
            let text = (kind == 1).then(|| value[..value.len() - 1].to_vec());
            match which {
                // (An id that is no number is another tool's: the entry
                // stays as it is, and is taken to have none.)
                0 => entry.appid = (kind == 2).then(|| u32::from_le_bytes([value[0], value[1], value[2], value[3]])),
                1 => entry.name = text,
                _ => entry.exe = text,
            }
        }
        entry.at = from..r.at;
        entries.push(entry);
    };
    if r.byte()? != 8 {
        return Err("it does not end where the list ends".to_owned());
    }
    if r.at != data.len() {
        return Err(format!("{} bytes follow its end", data.len() - r.at));
    }
    Ok(List { entries, end })
}

/// The program an `Exe` value starts: what stands between its quotes (as
/// Steam wrote it for years, and LMB does), or all of it (as Steam writes it
/// now).
fn place_of(value: &[u8]) -> &[u8] {
    let value = value.trim_ascii();
    match value.strip_prefix(b"\"") {
        Some(rest) => rest.split(|&b| b == b'"').next().unwrap_or(rest),
        None => value,
    }
}

/// Whether an `Exe` value starts the program at `path`: Windows' paths, so
/// either slash and letters of either case (LMB compares without case).
fn same_place(value: &[u8], path: &str) -> bool {
    let plain = |bytes: &[u8]| bytes.iter().map(|&b| if b == b'/' { b'\\' } else { b.to_ascii_lowercase() }).collect::<Vec<u8>>();
    plain(place_of(value)) == plain(path.as_bytes())
}

fn text_field(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(1);
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(value.as_bytes());
    out.push(0);
}

fn number_field(out: &mut Vec<u8>, name: &str, value: u32) {
    out.push(2);
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    out.extend_from_slice(&value.to_le_bytes());
}

/// The new entry's bytes: LMB's fields in LMB's order (`upsert`), with no
/// launch options (the launcher is started as from Explorer) and the
/// launcher's own icon.
fn entry_bytes(key: u32, id: u32, exe: &str, dir: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(key.to_string().as_bytes());
    out.push(0);
    number_field(&mut out, "appid", id);
    text_field(&mut out, "AppName", NAME);
    text_field(&mut out, "Exe", &format!("\"{exe}\""));
    text_field(&mut out, "StartDir", &format!("\"{dir}\""));
    text_field(&mut out, "LaunchOptions", "");
    number_field(&mut out, "AllowOverlay", 1);
    number_field(&mut out, "AllowDesktopConfig", 1);
    number_field(&mut out, "IsHidden", 0);
    text_field(&mut out, "icon", exe);
    out.extend_from_slice(b"\0tags\0\x08");
    number_field(&mut out, "LastPlayTime", 0);
    text_field(&mut out, "ShortcutPath", "");
    out.push(8);
    out
}

/// The launcher's place and its folder as Steam is given them; `Err` where
/// Steam could not start it from there (LMB's checks in `upsert`).
fn target(exe: &Path) -> Result<(String, String), String> {
    let is_exe = exe.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let dir = exe.parent().and_then(Path::to_str).filter(|dir| !dir.is_empty());
    match (exe.to_str(), dir) {
        (Some(path), Some(dir)) if exe.is_absolute() && is_exe && !path.contains(['"', '\0', '\n', '\r']) => Ok((path.to_owned(), dir.to_owned())),
        _ => Err(format!("Steam cannot start the launcher from where it is: {}", exe.display())),
    }
}

/// What a click is to do with the list `old`.
#[derive(Debug, PartialEq)]
enum Plan {
    /// An entry starts this launcher already: nothing is written.
    Already,
    /// The list with the new entry at its end; and the program an older
    /// entry named Mudskipper starts, where there is one.
    Add { bytes: Vec<u8>, older: Option<String> },
}

/// The list `old` with an entry for the launcher at `path` (in `dir`), where
/// none starts it yet. Every byte of `old` is in the new list, in its place
/// before or after the new entry; the new list is read again before it is
/// given back, and has to hold every old entry as it was and the new one.
fn plan(old: &[u8], path: &str, dir: &str) -> Result<Plan, String> {
    let list = parse(old)?;
    if list.entries.iter().any(|e| e.exe.as_deref().is_some_and(|v| same_place(v, path))) {
        return Ok(Plan::Already);
    }
    let id = id_of(path, NAME);
    if list.entries.iter().any(|e| e.appid == Some(id)) {
        return Err("another entry has this launcher's id already".to_owned());
    }
    // (After the last: the entries stay in their order.)
    let key = match list.entries.iter().map(|e| e.key).max() {
        None => 0,
        Some(last) => last.checked_add(1).ok_or("its last entry has the highest number there is")?,
    };
    let mut bytes = Vec::with_capacity(old.len() + 256);
    bytes.extend_from_slice(&old[..list.end]);
    bytes.extend_from_slice(&entry_bytes(key, id, path, dir));
    bytes.extend_from_slice(&old[list.end..]);
    let new = parse(&bytes)?;
    let kept = new.entries.len() == list.entries.len() + 1 && new.entries.iter().zip(&list.entries).all(|(now, was)| now == was && bytes[now.at.clone()] == old[was.at.clone()]);
    let ours = new.entries.last().is_some_and(|e| e.key == key && e.appid == Some(id) && e.name.as_deref() == Some(NAME.as_bytes()) && e.exe.as_deref().is_some_and(|v| same_place(v, path)));
    if !kept || !ours || bytes.len() > MAX {
        return Err("the new list did not read back as it was written".to_owned());
    }
    let older = list
        .entries
        .iter()
        .filter(|e| e.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(NAME.as_bytes())))
        .find_map(|e| e.exe.as_deref())
        .map(|v| String::from_utf8_lossy(place_of(v)).into_owned());
    Ok(Plan::Add { bytes, older })
}

/// Why nothing was added. Nothing of Steam's was changed in any of them.
#[derive(Debug, PartialEq)]
enum Refusal {
    /// No Steam on this PC.
    NoSteam,
    /// Steam has no user's folder yet.
    NoUser,
    /// Steam is running: it would write its own list over ours as it closes.
    Running,
    /// The list is not as Steam writes it, or changed while it was read:
    /// the file and what is wrong, in English (a bug report's words).
    Unreadable(String),
    /// The launcher cannot be started from where it is, or a file could not
    /// be written: what failed, in English.
    Failed(String),
}

/// What was done to one user's list.
#[derive(Debug, PartialEq)]
enum Change {
    Already,
    Added { older: Option<String> },
}

/// The list's bytes as they are now, `None` where Steam has made no list
/// yet; `Err` where it is not a plain file of a size a list has (a link is
/// not followed, as LMB's `clean` has it).
fn read_list(file: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::os::windows::fs::MetadataExt as _;
    const REPARSE_POINT: u32 = 0x400;
    let meta = match fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if !meta.is_file() || meta.file_attributes() & REPARSE_POINT != 0 {
        return Err("it is not a plain file".to_owned());
    }
    if meta.len() > MAX as u64 {
        return Err("it is larger than 16 MB".to_owned());
    }
    let mut bytes = Vec::new();
    fs::File::open(file).and_then(|f| f.take(MAX as u64 + 1).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    Ok(Some(bytes))
}

/// Moves `temp` to `file` in one step, the data on the disk before it
/// returns: the old file or the new one is there, never a part of either
/// (LMB's `replace_existing`). With `over` the file that is there is
/// replaced; without, one that is there stays and the move fails.
fn move_to(temp: &Path, file: &Path, over: bool) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |path: &Path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from, to) = (wide(temp), wide(file));
    let how = if over { MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH } else { MOVEFILE_WRITE_THROUGH };
    // SAFETY: two NUL-ended paths of ours, read by Windows during the call.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), how) };
    if moved == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

/// `bytes` as the file `file`, whole or not at all: written to a new file
/// beside it (`temp`) and on the disk, moved to its name in one step
/// ([`move_to`]) and read back. A failure leaves what was at `file` as it
/// was and no new file behind.
fn put(file: &Path, temp: &str, bytes: &[u8], over: bool) -> std::io::Result<()> {
    let temp = file.with_file_name(temp);
    // (One of ours left by a launcher that was ended half way.)
    let _ = fs::remove_file(&temp);
    let moved = (|| {
        let mut new = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        new.write_all(bytes)?;
        new.sync_all()?;
        drop(new);
        move_to(&temp, file, over)
    })();
    if moved.is_err() {
        let _ = fs::remove_file(&temp);
    }
    moved?;
    if fs::read(file)? != bytes {
        return Err(std::io::Error::other("it did not read back as written"));
    }
    Ok(())
}

/// The list as it was before Mudskipper's first change, kept beside it:
/// made once and never written over, whole or not at all.
fn keep_backup(backup: &Path, old: &[u8]) -> std::io::Result<()> {
    if fs::symlink_metadata(backup).is_ok() {
        return Ok(());
    }
    put(backup, BACKUP_NEW, old, false)
}

/// The new list in the place of the old one, in one step.
fn replace_with(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    put(file, NEW, bytes, true)
}

/// Adds the launcher at `exe` to the list in a Steam user's `config`
/// folder, in LMB's order (`apply_with_state`): not while Steam runs
/// (`steam_runs`, asked before the list is read, before the copy and again
/// before the write); the list read whole or nothing done; the list looked
/// at again before the copy and before the write, and nothing done where it
/// changed meanwhile; the copy of the old list kept ([`keep_backup`]); then
/// the new list in its place in one step ([`replace_with`]).
fn add_at(config: &Path, exe: &Path, steam_runs: &dyn Fn() -> bool) -> Result<Change, Refusal> {
    let (path, dir) = target(exe).map_err(Refusal::Failed)?;
    if steam_runs() {
        return Err(Refusal::Running);
    }
    let file = config.join(FILE);
    let unreadable = |why: String| Refusal::Unreadable(format!("{}: {why}", file.display()));
    let before = read_list(&file).map_err(unreadable)?;
    let (new, older) = match plan(before.as_deref().unwrap_or(EMPTY), &path, &dir).map_err(unreadable)? {
        Plan::Already => return Ok(Change::Already),
        Plan::Add { bytes, older } => (bytes, older),
    };
    // Steam still closed, and the list still the one that was read.
    let as_it_was = || -> Result<(), Refusal> {
        if steam_runs() {
            return Err(Refusal::Running);
        }
        if read_list(&file).map_err(unreadable)? != before {
            return Err(unreadable("it changed while it was read".to_owned()));
        }
        Ok(())
    };
    let failed = |what: &str, e: std::io::Error| Refusal::Failed(format!("{what} ({}): {e}", file.display()));
    as_it_was()?;
    if let Some(old) = &before {
        keep_backup(&config.join(BACKUP), old).map_err(|e| failed("the copy of Steam's list could not be made", e))?;
    }
    as_it_was()?;
    replace_with(&file, &new).map_err(|e| failed("Steam's list could not be written", e))?;
    Ok(Change::Added { older })
}

/// Steam's folder: `SteamPath` of `HKCU\Software\Valve\Steam`, where it is a
/// folder (LMB's `discover::steam_roots`). Read only.
fn steam_root() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, name) = (super::wide(r"Software\Valve\Steam"), super::wide("SteamPath"));
    let mut buffer = vec![0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: names NUL-ended; the buffer and its size in bytes are ours.
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut size) };
    if read != 0 {
        return None;
    }
    buffer.truncate(size as usize / 2);
    // (Steam keeps it with forward slashes.)
    let root = PathBuf::from(String::from_utf16_lossy(&buffer).trim_end_matches('\0').replace('/', "\\"));
    (root.is_absolute() && root.is_dir()).then_some(root)
}

/// Whether Steam runs now: a process named `steam.exe` (LMB's `client`).
fn steam_runs() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    let mut found = false;
    // SAFETY: a snapshot of ours, read with an entry sized as Windows asks
    // and closed here.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
        let mut more = Process32FirstW(snap, &mut entry) != 0;
        while more && !found {
            let n = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            found = String::from_utf16_lossy(&entry.szExeFile[..n]).eq_ignore_ascii_case("steam.exe");
            more = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

/// A Steam user of this PC: the account number its folder in `userdata` is
/// named by, and when Steam last wrote its settings there.
#[derive(Debug, PartialEq)]
struct User {
    id: u32,
    seen: Option<SystemTime>,
}

/// The Steam users of this PC: the folders of `userdata` named by an
/// account number that hold a `config` folder (LMB's `accounts` takes every
/// numbered folder, `0` too, which is no user's), lowest number first.
fn users(root: &Path) -> Vec<User> {
    let mut all: Vec<User> = fs::read_dir(root.join("userdata"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|folder| {
            let name = folder.file_name();
            let id = number(name.to_str()?.as_bytes()).filter(|&id| id != 0 && name.to_str() == Some(id.to_string().as_str()))?;
            let config = folder.path().join("config");
            config.is_dir().then(|| User { id, seen: fs::metadata(config.join("localconfig.vdf")).and_then(|m| m.modified()).ok() })
        })
        .collect();
    all.sort_by_key(|user| user.id);
    all
}

/// One of the users Steam remembers signing in (`config\loginusers.vdf`).
#[derive(Debug, PartialEq)]
struct Login {
    account: u32,
    /// The name others see in Steam.
    name: String,
    /// The one who signed in last.
    most_recent: bool,
    /// When they last signed in (seconds since 1970).
    at: u64,
}

/// The users in the text of Steam's `loginusers.vdf`: a group named by each
/// user's 64-bit id, whose low half is the account number, with `PersonaName`,
/// `MostRecent` and `Timestamp` among its fields. Read as far as it is as
/// expected; nothing is written from it.
fn logins(text: &str) -> Vec<Login> {
    #[derive(PartialEq)]
    enum Token {
        Text(String),
        Open,
        Close,
    }
    let mut tokens = Vec::new();
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' => tokens.push(Token::Open),
            '}' => tokens.push(Token::Close),
            // A text in quotes: `\"` and `\\` are the sign itself.
            '"' => {
                let mut word = String::new();
                loop {
                    match chars.next() {
                        None | Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n' | 't') => word.push(' '),
                            Some(c) => word.push(c),
                            None => break,
                        },
                        Some(c) => word.push(c),
                    }
                }
                tokens.push(Token::Text(word));
            }
            '/' if chars.peek() == Some(&'/') => while chars.next().is_some_and(|c| c != '\n') {},
            c if c.is_whitespace() => {}
            c => {
                let mut word = String::from(c);
                while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !matches!(*c, '{' | '}' | '"')) {
                    word.push(c);
                }
                tokens.push(Token::Text(word));
            }
        }
    }
    let mut all = Vec::new();
    let mut tokens = tokens.into_iter();
    if !(matches!(tokens.next(), Some(Token::Text(_))) && tokens.next() == Some(Token::Open)) {
        return all;
    }
    // Each user: an id, then a group of names and values.
    while let (Some(Token::Text(id)), Some(Token::Open)) = (tokens.next(), tokens.next()) {
        let mut login = Login { account: 0, name: String::new(), most_recent: false, at: 0 };
        loop {
            let Some(Token::Text(name)) = tokens.next() else { break };
            match tokens.next() {
                Some(Token::Text(value)) => match name.to_ascii_lowercase().as_str() {
                    "personaname" => login.name = value.chars().filter(|c| !c.is_control()).collect(),
                    "mostrecent" => login.most_recent = value.trim() == "1",
                    "timestamp" => login.at = value.trim().parse().unwrap_or(0),
                    _ => {}
                },
                // (A group among the fields: passed over whole.)
                Some(Token::Open) => {
                    let mut depth = 1;
                    while depth > 0 {
                        match tokens.next() {
                            Some(Token::Open) => depth += 1,
                            Some(Token::Close) => depth -= 1,
                            Some(Token::Text(_)) => {}
                            None => return all,
                        }
                    }
                }
                _ => return all,
            }
        }
        // (A person's id: the account number under Steam's mark for people.)
        if let Ok(id) = id.trim().parse::<u64>()
            && id >> 32 == 0x0110_0001
            && id as u32 != 0
        {
            login.account = id as u32;
            all.push(login);
        }
    }
    all
}

/// The user whose library gets the entry.
#[derive(Debug, PartialEq)]
struct Chosen {
    id: u32,
    /// Who it is, said where Steam has several users: the name others see
    /// in Steam, else the account's number.
    name: Option<String>,
}

/// The user of `users` to add to: the only one; of several the one who
/// signed in last (`logins`), else the one whose settings Steam wrote last,
/// else the lowest number. `None` without users.
fn choose(users: &[User], logins: &[Login]) -> Option<Chosen> {
    match users {
        [] => None,
        [only] => Some(Chosen { id: only.id, name: None }),
        _ => {
            let login = |id: u32| logins.iter().find(|l| l.account == id);
            let last = users
                .iter()
                .filter_map(|user| login(user.id))
                .max_by_key(|l| (l.most_recent, l.at))
                .map(|l| l.account)
                .or_else(|| users.iter().max_by_key(|user| (user.seen, std::cmp::Reverse(user.id))).map(|user| user.id))?;
            let name = login(last).map(|l| l.name.trim()).filter(|name| !name.is_empty()).map_or_else(|| last.to_string(), str::to_owned);
            Some(Chosen { id: last, name: Some(name) })
        }
    }
}

/// What a click came to, for the player's words ([`words`]).
#[derive(Debug, PartialEq)]
enum Outcome {
    Added { user: Option<String>, older: Option<String> },
    Already { user: Option<String> },
}

/// The Steam user of the Steam at `root` to add to, and its `config` folder.
fn library(root: &Path) -> Option<(Chosen, PathBuf)> {
    // (A list of users too large to be one is not read: the choice falls
    // back on the folders' dates.)
    let file = root.join("config").join("loginusers.vdf");
    let text = fs::metadata(&file).ok().filter(|m| m.len() <= 1 << 20).and_then(|_| fs::read(&file).ok());
    let remembered = text.map(|bytes| logins(&String::from_utf8_lossy(&bytes))).unwrap_or_default();
    let chosen = choose(&users(root), &remembered)?;
    let config = root.join("userdata").join(chosen.id.to_string()).join("config");
    Some((chosen, config))
}

/// What the first setup says of Steam before its button is pressed
/// (2026-12-22, `window::setup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    NoSteam,
    NotYet,
    /// This launcher is in the library.
    There,
}

/// Whether this launcher is in the Steam library. Only reads.
pub(super) fn seen() -> Seen {
    let Some(root) = steam_root() else { return Seen::NoSteam };
    let there = (|| {
        let (path, dir) = target(&std::env::current_exe().ok()?).ok()?;
        let list = read_list(&library(&root)?.1.join(FILE)).ok()??;
        Some(plan(&list, &path, &dir).ok()? == Plan::Already)
    })();
    if there == Some(true) { Seen::There } else { Seen::NotYet }
}

/// This launcher added to the Steam library of this PC's Steam user.
fn add() -> Result<Outcome, Refusal> {
    let exe = std::env::current_exe().map_err(|e| Refusal::Failed(format!("the launcher's own place is not known: {e}")))?;
    let root = steam_root().ok_or(Refusal::NoSteam)?;
    let (chosen, config) = library(&root).ok_or(Refusal::NoUser)?;
    Ok(match add_at(&config, &exe, &steam_runs)? {
        Change::Already => Outcome::Already { user: chosen.name },
        Change::Added { older } => Outcome::Added { user: chosen.name, older },
    })
}

/// What the player is told, in their language: what was done and what to
/// do next (LMB's "Added to Steam · Start Steam again"), or why nothing was
/// done and that nothing was changed.
fn words(result: &Result<Outcome, Refusal>) -> String {
    match result {
        Ok(Outcome::Added { user, older }) => {
            let mut said = match user {
                Some(user) => tf("launcher.steam.added_for", &[user]),
                None => t("launcher.steam.added").to_owned(),
            };
            if let Some(older) = older {
                said.push_str("\n\n");
                said.push_str(&tf("launcher.steam.older", &[older]));
            }
            said
        }
        Ok(Outcome::Already { user: Some(user) }) => tf("launcher.steam.already_for", &[user]),
        Ok(Outcome::Already { user: None }) => t("launcher.steam.already").to_owned(),
        Err(Refusal::NoSteam) => t("launcher.steam.not_found").to_owned(),
        Err(Refusal::NoUser) => t("launcher.steam.no_user").to_owned(),
        Err(Refusal::Running) => t("launcher.steam.running").to_owned(),
        Err(Refusal::Unreadable(why)) => tf("launcher.steam.refused", &[why]),
        Err(Refusal::Failed(why)) => tf("launcher.steam.failed", &[why]),
    }
}

/// Settings > Launcher > Steam library's button: adds this launcher to
/// Steam and gives back what to tell the player: that it is there (`Ok`), or
/// why nothing was changed (2026-12-22: told apart, for a box needs to be read
/// only for the second).
pub(super) fn add_this_launcher() -> Result<String, String> {
    let result = add();
    let said = words(&result);
    if result.is_ok() { Ok(said) } else { Err(said) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Where the installer puts the launcher.
    const HERE: &str = r"C:\Users\Pat\AppData\Local\Programs\Mudskipper\mudskipper.exe";
    const HERE_DIR: &str = r"C:\Users\Pat\AppData\Local\Programs\Mudskipper";

    /// An entry as Steam itself writes one: its fields in its order, the
    /// program and its folder in quotes, a tag.
    fn steam_entry(key: u32, id: u32, name: &str, exe: &str) -> Vec<u8> {
        let mut out = vec![0];
        out.extend_from_slice(key.to_string().as_bytes());
        out.push(0);
        number_field(&mut out, "appid", id);
        text_field(&mut out, "AppName", name);
        text_field(&mut out, "Exe", &format!("\"{exe}\""));
        text_field(&mut out, "StartDir", "\"C:\\Games\\\"");
        text_field(&mut out, "icon", "");
        text_field(&mut out, "ShortcutPath", "");
        text_field(&mut out, "LaunchOptions", "-windowed");
        for name in ["IsHidden", "AllowDesktopConfig", "AllowOverlay", "OpenVR", "Devkit"] {
            number_field(&mut out, name, u32::from(name.starts_with("Allow")));
        }
        text_field(&mut out, "DevkitGameID", "");
        number_field(&mut out, "DevkitOverrideAppID", 0);
        number_field(&mut out, "LastPlayTime", 1_797_000_000);
        text_field(&mut out, "FlatpakAppID", "");
        out.extend_from_slice(b"\0tags\0\x010\0favorite\0\x08\x08");
        out
    }

    /// An entry of an older Steam, or another tool's: names in small
    /// letters, the program without quotes, and fields of every kind that is
    /// read (a float, a pointer, a colour, eight bytes, a group in a group).
    fn other_entry(key: u32, exe: &str) -> Vec<u8> {
        let mut out = vec![0];
        out.extend_from_slice(key.to_string().as_bytes());
        out.push(0);
        text_field(&mut out, "appname", "\u{c4}lteres Spiel");
        text_field(&mut out, "exe", exe);
        for (kind, name, width) in [(3u8, "volume", 4usize), (4, "handle", 4), (6, "colour", 4), (7, "played", 8)] {
            out.push(kind);
            out.extend_from_slice(name.as_bytes());
            out.push(0);
            out.extend(std::iter::repeat_n(0xff, width));
        }
        out.extend_from_slice(b"\0tags\0\0more\0\x01a\0b\0\x08\x010\0x\0\x08\x08");
        out
    }

    fn list_of(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"\0shortcuts\0".to_vec();
        for entry in entries {
            out.extend_from_slice(entry);
        }
        out.extend_from_slice(&[8, 8]);
        out
    }

    /// A list of two entries that are not Mudskipper's.
    fn sample() -> Vec<u8> {
        list_of(&[steam_entry(0, 0x9234_5678, "Some Game", r"C:\Games\Some Game\game.exe"), other_entry(1, r"D:\old\tool.exe")])
    }

    fn added(old: &[u8], exe: &str) -> (Vec<u8>, Option<String>) {
        let dir = Path::new(exe).parent().unwrap().to_str().unwrap().to_owned();
        match plan(old, exe, &dir).unwrap() {
            Plan::Add { bytes, older } => (bytes, older),
            Plan::Already => panic!("already there"),
        }
    }

    /// The names of what a folder holds, sorted.
    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// The id is LMB's: the CRC-32 of the quoted path and the name with the
    /// top bit set (its test `id_and_preservation` checks the same sum, and
    /// names no fixed value). The fixed values here were worked out with
    /// Windows' own CRC-32 (`RtlComputeCrc32` of ntdll), not with this code.
    #[test]
    fn the_id_is_the_crc_of_the_quoted_path_and_the_name() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        assert_eq!(id_of(HERE, NAME), crc32(format!("\"{HERE}\"{NAME}").as_bytes()) | 0x8000_0000);
        assert_eq!(id_of(HERE, NAME), 0xFB33_5207);
        // (A path with a letter outside ASCII: its UTF-8 bytes.)
        assert_eq!(id_of("C:\\Spiele\\M\u{fc}nchen\\mudskipper.exe", NAME), 0xD896_1DCC);
        // LMB's own entry by the same sum: its name, a path of its kind.
        assert_eq!(id_of(r"C:\LMB\larp-launcher.exe", "LMB Launcher (Larp More Better)"), 0xC618_E67E);
        // The top bit is set whatever the sum.
        for exe in [r"C:\a.exe", r"D:\Games\Mudskipper\mudskipper.exe", r"E:\x\y\z.exe"] {
            assert!(id_of(exe, NAME) & 0x8000_0000 != 0, "{exe}");
        }
    }

    /// A list built here reads back: every entry with its place, its bytes,
    /// its id, its name and its program; and the entry this launcher writes
    /// reads back as what was asked for.
    #[test]
    fn a_list_reads_back_as_it_was_built() {
        let (first, second) = (steam_entry(0, 0x9234_5678, "Some Game", r"C:\Games\Some Game\game.exe"), other_entry(7, r"D:\old\tool.exe"));
        let data = list_of(&[first.clone(), second.clone()]);
        let list = parse(&data).unwrap();
        assert_eq!(list.end, data.len() - 2);
        assert_eq!(list.entries.len(), 2);
        let (a, b) = (&list.entries[0], &list.entries[1]);
        assert_eq!((a.key, a.appid, a.name.as_deref(), a.exe.as_deref()), (0, Some(0x9234_5678), Some(&b"Some Game"[..]), Some(&b"\"C:\\Games\\Some Game\\game.exe\""[..])));
        assert_eq!(&data[a.at.clone()], &first[..]);
        assert_eq!((b.key, b.appid, b.name.as_deref(), b.exe.as_deref()), (7, None, Some("\u{c4}lteres Spiel".as_bytes()), Some(&b"D:\\old\\tool.exe"[..])));
        assert_eq!(&data[b.at.clone()], &second[..]);
        assert_eq!(a.at.end, b.at.start);
        assert_eq!(b.at.end, list.end);

        // A list without entries, as a missing file is taken.
        assert_eq!(parse(EMPTY).unwrap(), List { entries: Vec::new(), end: EMPTY.len() - 2 });

        // What this launcher writes: one entry, read back field by field.
        let ours = entry_bytes(3, 0xFB33_5207, HERE, HERE_DIR);
        let data = list_of(&[ours.clone()]);
        let list = parse(&data).unwrap();
        assert_eq!(list.entries, [Entry { key: 3, at: 11..11 + ours.len(), appid: Some(0xFB33_5207), name: Some(b"Mudskipper".to_vec()), exe: Some(format!("\"{HERE}\"").into_bytes()) }]);
        let has = |field: &[u8]| ours.windows(field.len()).any(|w| w == field);
        assert!(has(format!("\x01StartDir\0\"{HERE_DIR}\"\0").as_bytes()), "its folder, in quotes");
        assert!(has(b"\x01LaunchOptions\0\0"), "no launch options: the launcher as from Explorer");
        assert!(has(format!("\x01icon\0{HERE}\0").as_bytes()), "the launcher's own icon");
        assert!(has(b"\x02AllowOverlay\0\x01\0\0\0") && has(b"\x02IsHidden\0\0\0\0\0") && has(b"\0tags\0\x08"));
        assert_eq!(ours.last(), Some(&8));
    }

    /// The new entry goes in before the list's end, and every byte that was
    /// in the file is still there in its place: the entries that were there
    /// come out as they went in.
    #[test]
    fn every_entry_already_there_keeps_its_bytes() {
        let old = sample();
        let was = parse(&old).unwrap();
        let (new, older) = added(&old, HERE);
        assert_eq!(older, None);
        let ours = entry_bytes(2, id_of(HERE, NAME), HERE, HERE_DIR);
        assert_eq!(new.len(), old.len() + ours.len());
        assert_eq!(&new[..was.end], &old[..was.end], "all that was before the list's end");
        assert_eq!(&new[was.end..was.end + ours.len()], &ours[..], "then the new entry");
        assert_eq!(&new[was.end + ours.len()..], &[8, 8], "then the end as it was");
        let now = parse(&new).unwrap();
        assert_eq!(now.entries.len(), 3);
        for (n, e) in was.entries.iter().enumerate() {
            assert_eq!(&now.entries[n], e);
            assert_eq!(&new[e.at.clone()], &old[e.at.clone()], "entry {n}");
        }
        assert_eq!((now.entries[2].key, now.entries[2].appid), (2, Some(id_of(HERE, NAME))), "numbered after the last");

        // Into an empty list: the first entry, number 0.
        let (new, _) = added(EMPTY, HERE);
        assert_eq!(new, list_of(&[entry_bytes(0, id_of(HERE, NAME), HERE, HERE_DIR)]));
        // After a gap in the numbers: still after the last.
        let (new, _) = added(&list_of(&[other_entry(0, "a.exe"), other_entry(5, "b.exe")]), HERE);
        assert_eq!(parse(&new).unwrap().entries.iter().map(|e| e.key).collect::<Vec<_>>(), [0, 5, 6]);
    }

    /// A second click adds no second entry: an entry that starts this
    /// launcher is found however its path is written (in quotes or not, with
    /// either slash, in either case, by Steam's older names), and nothing is
    /// to be written.
    #[test]
    fn a_second_click_adds_no_second_entry() {
        let (once, _) = added(&sample(), HERE);
        assert_eq!(plan(&once, HERE, HERE_DIR), Ok(Plan::Already));
        assert_eq!(plan(&once, &HERE.to_ascii_uppercase(), HERE_DIR), Ok(Plan::Already));
        assert_eq!(plan(&once, &HERE.replace('\\', "/"), HERE_DIR), Ok(Plan::Already));
        // One the player added in Steam by hand, or an older Steam wrote.
        for exe in [HERE.to_owned(), format!("\"{HERE}\""), format!("\"{}\" --something", HERE.to_ascii_lowercase()), format!("  {}  ", HERE.replace('\\', "/"))] {
            let by_hand = list_of(&[other_entry(0, &exe)]);
            assert_eq!(plan(&by_hand, HERE, HERE_DIR), Ok(Plan::Already), "{exe}");
        }
        // Another program in the same folder, or the same name elsewhere, is not this one.
        for exe in [r"C:\Users\Pat\AppData\Local\Programs\Mudskipper\other.exe", r"D:\mudskipper.exe"] {
            assert!(matches!(plan(&list_of(&[other_entry(0, exe)]), HERE, HERE_DIR), Ok(Plan::Add { .. })), "{exe}");
        }
    }

    /// An older entry named Mudskipper that starts another copy is left as
    /// it is and named, so that the player can be told of it.
    #[test]
    fn an_older_mudskipper_entry_is_left_and_named() {
        let old = list_of(&[steam_entry(0, 0x9000_0001, "mudskipper", r"D:\Old Place\mudskipper.exe"), steam_entry(1, 0x9000_0002, "Some Game", r"C:\g.exe")]);
        let (new, older) = added(&old, HERE);
        assert_eq!(older.as_deref(), Some(r"D:\Old Place\mudskipper.exe"));
        assert_eq!(&new[..old.len() - 2], &old[..old.len() - 2]);
        assert_eq!(parse(&new).unwrap().entries.len(), 3);
    }

    /// A list that is not whole, or not as Steam writes it, is not read:
    /// cut short anywhere, with bytes after its end, a field of a kind not
    /// known, another name at its start, an entry that is no group or has no
    /// number, a number twice, a field twice, an id that is no number.
    #[test]
    fn a_damaged_list_is_not_read() {
        let good = sample();
        assert!(parse(&good).is_ok());
        for n in 0..good.len() {
            assert!(parse(&good[..n]).is_err(), "cut at byte {n}");
            assert!(plan(&good[..n], HERE, HERE_DIR).is_err(), "cut at byte {n}");
        }
        let mut long = good.clone();
        long.push(8);
        assert!(parse(&long).unwrap_err().contains("follow its end"));
        // (A wide text, 5, is not read; nor is anything past 8.)
        for kind in [5u8, 9, 10, 11, 0x7f, 0xff] {
            let mut odd = b"\0shortcuts\0\x000\0".to_vec();
            odd.extend_from_slice(&[kind, b'x', 0, 1, 2, 3, 4, 0, 8, 8, 8]);
            assert!(parse(&odd).unwrap_err().contains("kind not known"), "{kind}");
        }
        for bad in [
            &b"\0shortcutz\0\x08\x08"[..],
            b"\x01shortcuts\0x\0\x08",
            b"\0shortcuts\0\x010\0text\0\x08\x08",
            b"\0shortcuts\0\0first\0\x08\x08\x08",
            b"\0shortcuts\0\0+1\0\x08\x08\x08",
            b"\0shortcuts\0\x000\0\x08\x000\0\x08\x08\x08",
            b"\0shortcuts\0\x000\0\x01Exe\0a\0\x01exe\0b\0\x08\x08\x08",
            b"\0shortcuts\0\x08",
            b"",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
            assert!(plan(bad, HERE, HERE_DIR).is_err(), "{bad:?}");
        }
        // An id written as a text (another tool's) is whole: the entry has
        // no id here, and stays as it is.
        let texted = b"\0shortcuts\0\x000\0\x01appid\0x\0\x08\x08\x08";
        assert_eq!(parse(texted).unwrap().entries[0].appid, None);
        assert_eq!(&added(texted, HERE).0[..texted.len() - 2], &texted[..texted.len() - 2]);
        // Groups nested deeper than any list of Steam's.
        let mut deep = b"\0shortcuts\0\x000\0".to_vec();
        deep.extend(std::iter::repeat_n(&b"\0g\0"[..], 40).flatten());
        deep.extend(std::iter::repeat_n(8u8, 43));
        assert!(parse(&deep).unwrap_err().contains("too deep"));
        // More entries than any list of Steam's.
        let mut many = b"\0shortcuts\0".to_vec();
        for n in 0..=MAX_FIELDS {
            many.extend_from_slice(format!("\0{n}\0\x08").as_bytes());
        }
        many.extend_from_slice(&[8, 8]);
        assert!(parse(&many).unwrap_err().contains("too many"));
        // An entry with the highest number there is leaves none for a new one.
        let full = b"\0shortcuts\0\x004294967295\0\x08\x08\x08";
        assert_eq!(parse(full).unwrap().entries[0].key, u32::MAX);
        assert!(plan(full, HERE, HERE_DIR).unwrap_err().contains("highest number"));
        // Another entry with this launcher's id: not added beside it.
        let taken = list_of(&[steam_entry(0, id_of(HERE, NAME), "Other", r"C:\other.exe")]);
        assert!(plan(&taken, HERE, HERE_DIR).unwrap_err().contains("id already"));
    }

    /// Only a program Steam can start is added: a whole path to an `.exe`,
    /// with nothing in it that would end its quotes.
    #[test]
    fn only_a_program_steam_can_start_is_added() {
        assert_eq!(target(Path::new(HERE)), Ok((HERE.to_owned(), HERE_DIR.to_owned())));
        assert_eq!(target(Path::new(r"D:\Mudskipper.EXE")), Ok((r"D:\Mudskipper.EXE".to_owned(), "D:\\".to_owned())));
        for bad in ["mudskipper.exe", r"folder\mudskipper.exe", r"C:\Games\mudskipper", r"C:\Games\mudskipper.txt", "C:\\Ga\nmes\\mudskipper.exe"] {
            assert!(target(Path::new(bad)).is_err(), "{bad}");
        }
        let config = tempfile::tempdir().unwrap();
        assert!(matches!(add_at(config.path(), Path::new("mudskipper.exe"), &|| false), Err(Refusal::Failed(_))));
        assert!(names_in(config.path()).is_empty());
    }

    /// In a folder of the test's: the first change keeps one copy of the
    /// list as it was beside it, the new list takes its place whole with no
    /// other file left behind, a second click changes nothing, and a later
    /// change does not write over the copy.
    #[test]
    fn the_first_change_keeps_one_backup_and_the_list_is_replaced_whole() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("userdata").join("42").join("config");
        fs::create_dir_all(&config).unwrap();
        let (file, backup) = (config.join(FILE), config.join(BACKUP));
        let old = sample();
        fs::write(&file, &old).unwrap();
        fs::write(config.join("localconfig.vdf"), "\"UserLocalConfigStore\"\n{\n}\n").unwrap();
        let exe = Path::new(HERE);

        assert_eq!(add_at(&config, exe, &|| false), Ok(Change::Added { older: None }));
        let (expected, _) = added(&old, HERE);
        assert_eq!(fs::read(&file).unwrap(), expected);
        assert_eq!(fs::read(&backup).unwrap(), old, "the list as it was");
        assert_eq!(names_in(&config), ["localconfig.vdf", FILE, BACKUP], "the list, its one copy, and what was there");
        assert_eq!(fs::read_to_string(config.join("localconfig.vdf")).unwrap(), "\"UserLocalConfigStore\"\n{\n}\n");

        // A second click: said to be there, nothing written.
        let stamp = fs::metadata(&file).unwrap().modified().unwrap();
        assert_eq!(add_at(&config, exe, &|| false), Ok(Change::Already));
        assert_eq!(fs::read(&file).unwrap(), expected);
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), stamp);
        assert_eq!(names_in(&config).len(), 3);

        // A launcher somewhere else, later: added too, the older one named;
        // the copy is still the list of before the first change.
        let moved = r"D:\Games\Mudskipper\mudskipper.exe";
        assert_eq!(add_at(&config, Path::new(moved), &|| false), Ok(Change::Added { older: Some(HERE.to_owned()) }));
        let (twice, _) = added(&expected, moved);
        assert_eq!(fs::read(&file).unwrap(), twice);
        assert_eq!(&twice[..expected.len() - 2], &expected[..expected.len() - 2]);
        assert_eq!(fs::read(&backup).unwrap(), old);
        assert_eq!(names_in(&config).len(), 3);

        // A user with no list yet: one is made with the entry alone, and
        // there is nothing to keep a copy of.
        let fresh = folder.path().join("userdata").join("43").join("config");
        fs::create_dir_all(&fresh).unwrap();
        assert_eq!(add_at(&fresh, exe, &|| false), Ok(Change::Added { older: None }));
        assert_eq!(fs::read(fresh.join(FILE)).unwrap(), list_of(&[entry_bytes(0, id_of(HERE, NAME), HERE, HERE_DIR)]));
        assert_eq!(names_in(&fresh), [FILE]);
        assert_eq!(add_at(&fresh, exe, &|| false), Ok(Change::Already));
    }

    /// The one step: a new file beside the list takes its place, whatever
    /// the list held; a file of ours left half way by an ended launcher is
    /// in no one's way; and where the new file cannot take the list's place
    /// the list stays as it was and nothing is left behind.
    #[test]
    fn the_list_is_replaced_in_one_step_or_left_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE);
        fs::write(&file, b"old").unwrap();
        fs::write(folder.path().join(NEW), b"half").unwrap();
        replace_with(&file, b"new list").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new list");
        assert_eq!(names_in(folder.path()), [FILE]);

        // A folder stands where the list should be: it cannot be replaced.
        let taken = folder.path().join("taken");
        fs::create_dir_all(taken.join(FILE).join("inside")).unwrap();
        assert!(replace_with(&taken.join(FILE), b"new list").is_err());
        assert_eq!(names_in(&taken), [FILE], "no file of ours left behind");
        assert!(taken.join(FILE).join("inside").is_dir());

        // The copy: made once, whole, and never written over (a half
        // written one of an ended launcher is in no one's way either).
        let backup = folder.path().join(BACKUP);
        fs::write(folder.path().join(BACKUP_NEW), b"half").unwrap();
        keep_backup(&backup, b"first").unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"first");
        keep_backup(&backup, b"second").unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"first");
        assert_eq!(names_in(folder.path()), [FILE, BACKUP, "taken"]);
        // Moving without replacing leaves what is there, and fails.
        fs::write(folder.path().join("other"), b"other").unwrap();
        assert!(move_to(&folder.path().join("other"), &backup, false).is_err());
        assert_eq!(fs::read(&backup).unwrap(), b"first");
        assert_eq!(fs::read(folder.path().join("other")).unwrap(), b"other");
    }

    /// A damaged list is refused with the file and what is wrong, and
    /// nothing is changed: the file as it was, no copy, no other file.
    #[test]
    fn a_damaged_file_is_refused_and_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path();
        let good = sample();
        for damaged in [&good[..good.len() - 1], &good[..40], b"not a list at all", b""] {
            fs::write(config.join(FILE), damaged).unwrap();
            let refused = add_at(config, Path::new(HERE), &|| false).unwrap_err();
            let Refusal::Unreadable(why) = &refused else { panic!("{refused:?}") };
            assert!(why.contains(FILE) && why.len() > FILE.len() + 4, "{why}");
            assert_eq!(fs::read(config.join(FILE)).unwrap(), damaged);
            assert_eq!(names_in(config), [FILE]);
            assert!(words(&Err(refused)).starts_with("Steam's list of non-Steam games could not be read safely, so nothing was changed."));
        }
        // A folder by the list's name is no list either.
        fs::remove_file(config.join(FILE)).unwrap();
        fs::create_dir(config.join(FILE)).unwrap();
        assert!(matches!(add_at(config, Path::new(HERE), &|| false), Err(Refusal::Unreadable(_))));
        assert_eq!(names_in(config), [FILE]);
    }

    /// Nothing is written while Steam runs: not where it runs at the click,
    /// not where it starts between the look and the write; nor where the
    /// list changes between the look and the write.
    #[test]
    fn nothing_is_written_while_steam_runs_or_the_list_changes() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path();
        let old = sample();
        fs::write(config.join(FILE), &old).unwrap();
        let exe = Path::new(HERE);

        assert_eq!(add_at(config, exe, &|| true), Err(Refusal::Running));
        let asked = Cell::new(0);
        let started_meanwhile = || {
            asked.set(asked.get() + 1);
            asked.get() > 1
        };
        assert_eq!(add_at(config, exe, &started_meanwhile), Err(Refusal::Running));
        assert_eq!(asked.get(), 2, "asked at the click and again before anything is written");
        assert_eq!(fs::read(config.join(FILE)).unwrap(), old);
        assert_eq!(names_in(config), [FILE]);
        // Steam starts after the copy was made, just before the write: the
        // list stays as it was (its copy is there, and is the same list).
        let asked = Cell::new(0);
        let started_last = || {
            asked.set(asked.get() + 1);
            asked.get() > 2
        };
        assert_eq!(add_at(config, exe, &started_last), Err(Refusal::Running));
        assert_eq!(asked.get(), 3, "and once more just before the write");
        assert_eq!(fs::read(config.join(FILE)).unwrap(), old);
        assert_eq!(names_in(config), [FILE, BACKUP]);
        assert_eq!(fs::read(config.join(BACKUP)).unwrap(), old);
        fs::remove_file(config.join(BACKUP)).unwrap();

        // Something else writes the list after it was read (here: at the
        // second look for Steam): what it wrote stays, nothing of ours.
        let other = list_of(&[other_entry(0, r"C:\written\meanwhile.exe")]);
        let asked = Cell::new(0);
        let written_meanwhile = || {
            asked.set(asked.get() + 1);
            if asked.get() == 2 {
                fs::write(config.join(FILE), &other).unwrap();
            }
            false
        };
        let refused = add_at(config, exe, &written_meanwhile).unwrap_err();
        assert!(matches!(&refused, Refusal::Unreadable(why) if why.contains("changed while")), "{refused:?}");
        assert_eq!(fs::read(config.join(FILE)).unwrap(), other);
        assert_eq!(names_in(config), [FILE]);
    }

    /// The users are the numbered folders of `userdata` that hold a `config`
    /// folder; of several, the one who signed in last gets the entry and is
    /// named; one alone is not named.
    #[test]
    fn of_several_steam_users_the_one_who_signed_in_last_is_chosen() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for user in ["0", "ac", "111", "222", "anonymous"] {
            fs::create_dir_all(root.join("userdata").join(user).join("config")).unwrap();
        }
        fs::create_dir_all(root.join("userdata").join("333")).unwrap();
        fs::write(root.join("userdata").join("444"), "a file").unwrap();
        let found = users(root);
        assert_eq!(found.iter().map(|u| u.id).collect::<Vec<_>>(), [111, 222]);
        assert!(users(&root.join("no such folder")).is_empty());

        // Steam's own file of the users it remembers, as it writes it.
        let id = |account: u64| 0x0110_0001_0000_0000u64 + account;
        let text = format!(
            "\"users\"\n{{\n\t\"{}\"\n\t{{\n\t\t\"AccountName\"\t\t\"first\"\n\t\t\"PersonaName\"\t\t\"Pat \\\"the\\\" First\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t\t\"Timestamp\"\t\t\"1797000900\"\n\t}}\n\t\"{}\"\n\t{{\n\t\t\"AccountName\"\t\t\"second\"\n\t\t\"PersonaName\"\t\t\"Sam\"\n\t\t\"more\"\n\t\t{{\n\t\t\t\"a\"\t\"b\"\n\t\t}}\n\t\t\"MostRecent\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"1797000100\"\n\t}}\n\t// a group that is no person's\n\t\"12345\"\n\t{{\n\t\t\"PersonaName\"\t\t\"Nobody\"\n\t}}\n}}\n",
            id(111),
            id(222)
        );
        let remembered = logins(&text);
        assert_eq!(
            remembered,
            [
                Login { account: 111, name: "Pat \"the\" First".to_owned(), most_recent: false, at: 1_797_000_900 },
                Login { account: 222, name: "Sam".to_owned(), most_recent: true, at: 1_797_000_100 },
            ]
        );
        assert_eq!(choose(&found, &remembered), Some(Chosen { id: 222, name: Some("Sam".to_owned()) }));
        // None marked: the one who signed in latest.
        let unmarked = logins(&text.replace("\"MostRecent\"\t\t\"1\"", "\"MostRecent\"\t\t\"0\""));
        assert_eq!(choose(&found, &unmarked), Some(Chosen { id: 111, name: Some("Pat \"the\" First".to_owned()) }));
        // One Steam does not remember is not chosen over one it does.
        let only_first = &remembered[..1];
        assert_eq!(choose(&found, only_first).map(|c| c.id), Some(111));

        // Nothing remembered: the one whose settings Steam wrote last, by
        // its number where it has no name; with no dates the lowest number.
        let hour = std::time::Duration::from_secs(3600);
        let now = SystemTime::now();
        let dated = [User { id: 111, seen: Some(now - hour) }, User { id: 222, seen: Some(now) }, User { id: 333, seen: None }];
        assert_eq!(choose(&dated, &[]), Some(Chosen { id: 222, name: Some("222".to_owned()) }));
        assert_eq!(choose(&found, &[]).map(|c| c.id), Some(111));
        // A file that is not Steam's reads as no one, and breaks nothing.
        for odd in ["", "{", "\"users\"", "\"users\" { \"1\" { \"a\" {", "users { x { PersonaName } }", "\u{feff}\0\0\0"] {
            assert!(logins(odd).is_empty(), "{odd:?}");
        }

        // One user alone: theirs, not named. None: no one.
        assert_eq!(choose(&found[..1], &remembered), Some(Chosen { id: 111, name: None }));
        assert_eq!(choose(&[], &remembered), None);
    }

    /// What the player is told: each outcome in plain words from the
    /// catalog, with what to do next.
    #[test]
    fn the_player_is_told_what_was_done_and_what_to_do_next() {
        let said = |result| words(&result);
        assert_eq!(said(Ok(Outcome::Added { user: None, older: None })), "Mudskipper was added to your Steam library. Start Steam to see it.");
        let for_sam = said(Ok(Outcome::Added { user: Some("Sam".to_owned()), older: Some(r"D:\Old\mudskipper.exe".to_owned()) }));
        assert!(for_sam.starts_with("Mudskipper was added to the Steam library of Sam. Start Steam to see it."), "{for_sam}");
        assert!(for_sam.ends_with(r"starts another copy (D:\Old\mudskipper.exe). You can remove it in Steam."), "{for_sam}");
        assert_eq!(said(Ok(Outcome::Already { user: None })), "Mudskipper is already in your Steam library.");
        assert_eq!(said(Ok(Outcome::Already { user: Some("Sam".to_owned()) })), "Mudskipper is already in the Steam library of Sam.");
        assert_eq!(said(Err(Refusal::NoSteam)), "Steam was not found on this PC.");
        assert!(said(Err(Refusal::NoUser)).contains("Sign in to Steam once"));
        let running = said(Err(Refusal::Running));
        assert!(running.contains("Close Steam") && running.contains("Add to Steam"), "{running}");
        assert!(said(Err(Refusal::Unreadable("the file: why".to_owned()))).ends_with("nothing was changed.\n\nthe file: why"));
        assert!(said(Err(Refusal::Failed("what failed".to_owned()))).ends_with("Nothing was changed.\n\nwhat failed"));
        // Every text is in the catalog: none shows its key.
        for key in [
            "launcher.steam.label",
            "launcher.steam.help",
            "launcher.steam.button",
            "launcher.steam.added",
            "launcher.steam.added_for",
            "launcher.steam.already",
            "launcher.steam.already_for",
            "launcher.steam.older",
            "launcher.steam.not_found",
            "launcher.steam.no_user",
            "launcher.steam.running",
            "launcher.steam.refused",
            "launcher.steam.failed",
        ] {
            assert!(mudskipper_core::i18n::english(key).is_some_and(|text| !text.trim().is_empty()), "{key}");
            for (tag, _) in mudskipper_core::i18n::languages() {
                let text = mudskipper_core::i18n::messages(tag).and_then(|all| all.iter().find(|(k, _)| *k == key)).map(|(_, text)| *text);
                assert!(text.is_some_and(|text| !text.trim().is_empty()), "{tag}: {key}");
            }
        }
    }

    /// Looking for Steam and for whether it runs only reads, and ends with
    /// an answer on a PC with Steam or without (no file of Steam's is opened
    /// here: the tests' lists are the ones they build).
    #[test]
    fn looking_for_steam_only_reads() {
        if let Some(root) = steam_root() {
            assert!(root.is_absolute() && root.is_dir());
        }
        let _ = steam_runs();
    }
}
