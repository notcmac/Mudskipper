//! Virtual drives over host folders: on the console, title storage is a
//! drive of its own, and titles build paths on that assumption.
//!
//! Every title import that takes a path is bound here. A path on a virtual
//! drive (`X:\..`, `X:/..`, `X:`, `\\?\X:\..`) is rewritten to the host
//! folder behind it and handed to the host's own function; any other path
//! goes to the host unchanged. A rewritten narrow path goes to the host's
//! wide twin, so host folders outside the ANSI code page work; never to our
//! wide wrapper, which would rewrite the host path a second time when its
//! drive letter is mounted too. Letters are chosen among those the host
//! does not use, so no host drive is hidden.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

use crate::{HleExport, HleModule, hle_export};

/// The host's own function: what the import would have been bound to.
macro_rules! host {
    ($dll:literal, $name:literal: $ty:ty) => {{
        static ADDRESS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let address = *ADDRESS.get_or_init(|| {
            crate::host::function($dll, $name)
                .unwrap_or_else(|| panic!("the host lacks {}!{}", $dll, $name))
        });
        // SAFETY: the host exports this function with this signature.
        unsafe { std::mem::transmute::<usize, $ty>(address) }
    }};
}
pub(crate) use host;

/// Mounted drives indexed by `letter - b'A'` (`0..26`): host root (UTF-16,
/// no trailing separator except for a bare drive root, no NUL).
static DRIVES: RwLock<[Option<Vec<u16>>; 26]> = RwLock::new([const { None }; 26]);
/// Bitmask of mounted drive letters (`1 << (letter - b'A')`), checked without
/// locking so non-virtual host paths (`C:\...`) take zero locks and zero
/// ANSI-to-UTF-16 conversions.
static MOUNTED_MASK: AtomicU32 = AtomicU32::new(0);

fn drives_read() -> RwLockReadGuard<'static, [Option<Vec<u16>>; 26]> {
    DRIVES.read().unwrap_or_else(|e| e.into_inner())
}

fn drives_write() -> RwLockWriteGuard<'static, [Option<Vec<u16>>; 26]> {
    DRIVES.write().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn drive_index(letter: u8) -> Option<usize> {
    letter
        .is_ascii_alphabetic()
        .then(|| usize::from(letter.to_ascii_uppercase() - b'A'))
}

#[inline]
fn is_mounted(index: usize) -> bool {
    MOUNTED_MASK.load(Ordering::Acquire) & (1u32 << index) != 0
}

/// Gives the host folder `root` a drive letter (the same one if it already
/// has one): the highest letter neither the host nor another mount uses.
pub fn mount(root: &Path) -> Option<char> {
    let wide = root_wide(root);
    let mut drives = drives_write();
    if let Some(idx) = drives.iter().position(|r| r.as_ref() == Some(&wide)) {
        return Some((b'A' + idx as u8) as char);
    }
    // SAFETY: no arguments.
    let host = unsafe { GetLogicalDrives() };
    let letter = (b'D'..=b'Z').rev().find(|&l| {
        let idx = usize::from(l - b'A');
        host >> idx & 1 == 0 && drives[idx].is_none()
    })?;
    let idx = usize::from(letter - b'A');
    tracing::debug!(drive = %char::from(letter), root = %root.display(), "virtual drive: mounted");
    drives[idx] = Some(wide);
    MOUNTED_MASK.fetch_or(1u32 << idx, Ordering::Release);
    Some(letter.into())
}

/// Gives the host folder `root` a drive letter the console fixes (titles
/// open their package as `G:\..` and temporary files as `T:\..`). A host
/// drive of that letter is hidden from the title.
pub fn mount_at(letter: char, root: &Path) {
    let letter = letter.to_ascii_uppercase();
    let Some(index) = u32::from(letter)
        .checked_sub(u32::from('A'))
        .filter(|i| *i < 26)
    else {
        return;
    };
    // SAFETY: no arguments.
    let hides_host_drive = unsafe { GetLogicalDrives() } >> index & 1 != 0;
    tracing::debug!(drive = %letter, root = %root.display(), hides_host_drive, "virtual drive: mounted");
    let mut drives = drives_write();
    drives[index as usize] = Some(root_wide(root));
    MOUNTED_MASK.fetch_or(1u32 << index, Ordering::Release);
}

/// `root` as UTF-16, absolute, without trailing separators (a drive root
/// keeps its own).
fn root_wide(root: &Path) -> Vec<u16> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
    let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
    while wide.len() > 3 && wide.last().is_some_and(|c| SEPARATORS.contains(c)) {
        wide.pop();
    }
    wide
}

const SEPARATORS: [u16; 2] = [b'\\' as u16, b'/' as u16];
const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];

/// Host paths from this length on take the `\\?\` form, which lifts the
/// host's MAX_PATH limit (248 characters for a directory, 260 for a file).
const LONG: usize = 248;

/// `root` and the title's `tail` as a `\\?\` path. That form turns off the
/// host's own clean-up, so `/` becomes `\` and `.` and `..` are resolved
/// here (`..` stops at the root).
fn verbatim(root: &[u16], tail: &[u16]) -> Vec<u16> {
    let backslash = u16::from(b'\\');
    let mut out = if root.starts_with(&VERBATIM) {
        root.to_vec()
    } else if let Some(unc) = root.strip_prefix(&[backslash; 2][..]) {
        let mut out = VERBATIM.to_vec();
        out.extend("UNC\\".encode_utf16());
        out.extend_from_slice(unc);
        out
    } else {
        [&VERBATIM[..], root].concat()
    };
    while out.last() == Some(&backslash) {
        out.pop();
    }
    out.extend(clean_tail(tail));
    out
}

/// The title's `tail` (what follows `X:` on a virtual drive) as
/// `\part\part`, `/` turned to `\`, with `.` and `..` resolved here and `..`
/// stopping at the root: left to the host, `X:\..\..` would climb out of the
/// folder the drive stands for. A trailing separator stays (a directory
/// asked for as one); nothing left is the root, `\`.
fn clean_tail(tail: &[u16]) -> Vec<u16> {
    let backslash = u16::from(b'\\');
    let dot = u16::from(b'.');
    let mut parts: Vec<&[u16]> = Vec::new();
    for part in tail.split(|c| SEPARATORS.contains(c)) {
        match part {
            [] => {}
            [d] if *d == dot => {}
            [d, e] if [*d, *e] == [dot; 2] => drop(parts.pop()),
            _ => parts.push(part),
        }
    }
    let mut out = Vec::with_capacity(tail.len() + 1);
    for part in &parts {
        out.push(backslash);
        out.extend_from_slice(part);
    }
    if out.is_empty() || (tail.last().is_some_and(|c| SEPARATORS.contains(c))) {
        out.push(backslash);
    }
    out
}

/// Rewrites the title's `tail` against the host `root`, returning a
/// NUL-terminated UTF-16 host path. The tail is cleaned either way
/// ([`clean_tail`], [`verbatim`]): `X:\..\..` stays inside the folder the
/// drive stands for.
fn rewrite_with_root(root: &[u16], is_verbatim: bool, tail: &[u16]) -> Vec<u16> {
    let mut base = root;
    while let [rest @ .., last] = base
        && SEPARATORS.contains(last)
    {
        base = rest;
    }
    let clean = clean_tail(tail);
    if is_verbatim || base.len() + clean.len() >= LONG {
        let mut out = verbatim(root, tail);
        out.push(0);
        return out;
    }
    let mut out = Vec::with_capacity(base.len() + clean.len() + 1);
    out.extend_from_slice(base);
    // `X:` and `X:name` are relative to the root, as `X:\name` is.
    out.extend(clean);
    out.push(0);
    out
}

/// The host path, NUL-terminated, for `path` (without its NUL) if it is on
/// a virtual drive.
pub(crate) fn translate(path: &[u16]) -> Option<Vec<u16>> {
    translate_served(path).map(|(host, _)| host)
}

/// `path`'s virtual drive (an index, `letter - b'A'`, of a mounted one), the
/// part after `X:`, and whether it came in the `\\?\` form.
fn on_drive(path: &[u16]) -> Option<(usize, &[u16], bool)> {
    let (is_verbatim, rest) = match path.strip_prefix(&VERBATIM[..]) {
        Some(rest) => (true, rest),
        None => (false, path),
    };
    let &[letter, colon, ..] = rest else {
        return None;
    };
    if colon != u16::from(b':') {
        return None;
    }
    let index = u8::try_from(letter).ok().and_then(drive_index)?;
    is_mounted(index).then(|| (index, &rest[2..], is_verbatim))
}

/// [`translate`], and the add-on data pack that serves the path, if one
/// does (`super::addon_data`; 2026-12-19).
fn translate_served(path: &[u16]) -> Option<(Vec<u16>, Option<usize>)> {
    let (index, tail, is_verbatim) = on_drive(path)?;
    if super::addon_data::active()
        && let Some((host, pack)) = super::addon_data::serve(index, tail, is_verbatim)
    {
        return Some((host, Some(pack)));
    }
    let drives = drives_read();
    let root = drives[index].as_deref()?;
    Some((rewrite_with_root(root, is_verbatim, tail), None))
}

/// The host file an add-on data pack serves for the title's `path` (without
/// its NUL), if one does: what DirectStorage's decoded-result store tells
/// the pack's file apart from the game's by.
pub(crate) fn served_by_pack(path: &[u16]) -> Option<String> {
    if !super::addon_data::active() {
        return None;
    }
    match translate_served(path)? {
        (host, Some(_)) => Some(String::from_utf16_lossy(&host[..host.len() - 1])),
        _ => None,
    }
}

/// A title's wide path: the host path when it is on a virtual drive, else
/// the title's own pointer; and the add-on data pack serving it, if one
/// does.
struct Wide {
    title: *const u16,
    host: Option<Vec<u16>>,
    pack: Option<usize>,
}

impl Wide {
    fn ptr(&self) -> *const u16 {
        self.host.as_ref().map_or(self.title, |p| p.as_ptr())
    }

    /// The title's path as text (for the log and the file trace).
    fn title_text(&self) -> String {
        if self.title.is_null() {
            return String::new();
        }
        // SAFETY: the title passes a NUL-terminated path.
        unsafe {
            let len = (0..).take_while(|&i| *self.title.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(self.title, len))
        }
    }

    fn host_text(&self) -> Option<String> {
        self.host.as_ref().map(|h| String::from_utf16_lossy(&h[..h.len() - 1]))
    }
}

fn wide(path: *const u16) -> Wide {
    if path.is_null() {
        return Wide { title: path, host: None, pack: None };
    }
    // SAFETY: the title passes a NUL-terminated path.
    let path_slice = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        std::slice::from_raw_parts(path, len)
    };
    let (host, pack) = translate_served(path_slice).map_or((None, None), |(h, p)| (Some(h), p));
    trace(path_slice, host.as_deref());
    Wide { title: path, host, pack }
}

/// A narrow path on a virtual drive, as a wide host path: the host path
/// (NUL-terminated), the pack serving it, and the title's path where a pack
/// serves it or the file trace is on.
pub(crate) struct Host {
    path: Vec<u16>,
    pack: Option<usize>,
    title: Option<String>,
}

impl Host {
    fn as_ptr(&self) -> *const u16 {
        self.path.as_ptr()
    }

    fn text(&self) -> String {
        String::from_utf16_lossy(&self.path[..self.path.len().saturating_sub(1)])
    }
}

/// The title's narrow path as text (for the log and the file trace).
fn narrow_text(path: *const c_char) -> String {
    if path.is_null() {
        return String::new();
    }
    // SAFETY: the title passes a NUL-terminated path.
    String::from_utf8_lossy(unsafe { CStr::from_ptr(path) }.to_bytes()).into_owned()
}

// Add-on data packs are read-only (2026-12-19, `super::addon_data`): a change
// to a path a pack serves is refused with "access denied".

const ERROR_ACCESS_DENIED: u32 = 5;
/// `EACCES`, the C runtime's word for it.
const EACCES: i32 = 13;
const INVALID_HANDLE: Handle = -1isize as Handle;

/// An access mask's rights that change a file or what it is.
const WRITE_RIGHTS: u32 = 0x4000_0000 // GENERIC_WRITE
    | 0x1000_0000 // GENERIC_ALL
    | 0x0200_0000 // MAXIMUM_ALLOWED
    | 0x0008_0000 // WRITE_OWNER
    | 0x0004_0000 // WRITE_DAC
    | 0x0001_0000 // DELETE
    | 0x0000_0100 // FILE_WRITE_ATTRIBUTES
    | 0x0000_0010 // FILE_WRITE_EA
    | 0x0000_0004 // FILE_APPEND_DATA
    | 0x0000_0002; // FILE_WRITE_DATA
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// Whether a `CreateFile` with these arguments may change the file: write
/// rights, a disposition that makes or empties it, or delete on close.
fn changes(access: u32, disposition: u32, flags: u32) -> bool {
    // CREATE_NEW 1, CREATE_ALWAYS 2, TRUNCATE_EXISTING 5.
    access & WRITE_RIGHTS != 0 || matches!(disposition, 1 | 2 | 5) || flags & FILE_FLAG_DELETE_ON_CLOSE != 0
}

/// Whether a C runtime mode string (`"rb"`, `"w+"`, `"a, ccs=UTF-8"`) may
/// change the file.
fn mode_changes(mode: impl IntoIterator<Item = u16>) -> bool {
    mode.into_iter()
        .take_while(|&c| c != 0 && c != u16::from(b','))
        .any(|c| matches!(u8::try_from(c), Ok(b'w' | b'a' | b'+')))
}

/// A NUL-terminated wide mode string's units.
fn mode_units(mode: *const u16) -> Vec<u16> {
    if mode.is_null() {
        return Vec::new();
    }
    // SAFETY: the title passes a NUL-terminated mode string.
    unsafe { (0..).map(|i| *mode.add(i)).take_while(|&c| c != 0).collect() }
}

/// `_open` flags that change a file: `_O_WRONLY`, `_O_RDWR`, `_O_APPEND`,
/// `_O_CREAT`, `_O_TRUNC`.
const OPEN_CHANGES: i32 = 0x1 | 0x2 | 0x8 | 0x100 | 0x200;
/// `ios_base::openmode` bits that change a file: `out`, `app`, `trunc`.
const IOS_CHANGES: i32 = 0x02 | 0x08 | 0x10;

/// Refuses `api`'s change to `title` where `pack` serves it: logged, the
/// file trace told, the last error "access denied". Whether it was refused.
fn refused(api: &str, pack: Option<usize>, title: impl FnOnce() -> String) -> bool {
    let Some(pack) = pack else { return false };
    let title = title();
    let name = super::addon_data::pack_name(pack).unwrap_or("?");
    tracing::warn!(api, path = %title, pack = name, "add-on data: a change to a file a pack serves is refused (packs are read-only)");
    if super::filetrace::on() {
        super::filetrace::emit("refused", |r| {
            r.str("api", api).str("path", &title).str("addon", name);
        });
    }
    // SAFETY: plain call.
    unsafe { windows_sys::Win32::Foundation::SetLastError(ERROR_ACCESS_DENIED) };
    true
}

/// [`refused`] for the C runtime: `errno` set to `EACCES`.
fn refused_crt(api: &str, pack: Option<usize>, title: impl FnOnce() -> String) -> bool {
    if !refused(api, pack, title) {
        return false;
    }
    host!("ucrtbase.dll", "_set_errno": extern "C" fn(i32) -> i32)(EACCES);
    true
}

/// The file trace's line for an open (`super::filetrace`), and its handle
/// or stream remembered for its reads.
fn trace_open(api: &str, stream: bool, title: &str, host: Option<&str>, pack: Option<usize>, value: usize, ok: bool, access: u32, disposition: u32) {
    use windows_sys::Win32::Foundation::GetLastError;
    // SAFETY: plain call (the trace keeps the last error as it is).
    let error = unsafe { GetLastError() };
    if ok {
        super::filetrace::remember(stream, value, title);
    }
    let addon = pack.and_then(super::addon_data::pack_name);
    super::filetrace::emit("open", |r| {
        r.str("api", api).str("path", title).opt("host", host).opt("addon", addon).hex("handle", value as u64);
        r.hex("access", u64::from(access)).num("disposition", u64::from(disposition)).flag("ok", ok);
        if !ok {
            r.num("err", u64::from(error));
        }
    });
}

/// Every title path at trace level, with the host path if rewritten.
fn trace(path: &[u16], host: Option<&[u16]>) {
    tracing::trace!(
        path = %String::from_utf16_lossy(path),
        host = host.map(|h| String::from_utf16_lossy(&h[..h.len() - 1])),
        "title path: passed to the host"
    );
}

/// A narrow path (ANSI code page, as the host decodes it) on a virtual
/// drive, as a wide host path.
fn narrow(path: *const c_char) -> Option<Host> {
    if path.is_null() {
        return None;
    }
    // SAFETY: the title passes a NUL-terminated path.
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    // The drive part is ASCII in every code page; skip Win32 conversion and
    // allocation unless the drive letter is actually mounted.
    match bytes.strip_prefix(br"\\?\").unwrap_or(bytes) {
        [letter, b':', ..] if drive_index(*letter).is_some_and(is_mounted) => {}
        _ => {
            tracing::trace!(path = %String::from_utf8_lossy(bytes), "title path: passed to the host");
            return None;
        }
    }
    let len = i32::try_from(bytes.len()).ok()?;
    // SAFETY: sizing call, then a call with room for `n` units.
    let wide = unsafe {
        let n = MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
        let mut wide = vec![0u16; usize::try_from(n).ok()?];
        MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), n);
        wide
    };
    let (host, pack) = translate_served(&wide)?;
    trace(&wide, Some(&host));
    let title = (pack.is_some() || super::filetrace::on()).then(|| String::from_utf16_lossy(&wide));
    Some(Host { path: host, pack, title })
}

/// An ASCII mode string (`"rb"`, `"w, ccs=UTF-8"`) for a wide CRT call.
fn widen(mode: *const c_char) -> Vec<u16> {
    if mode.is_null() {
        return vec![0];
    }
    // SAFETY: a NUL-terminated mode string.
    let bytes = unsafe { CStr::from_ptr(mode) }.to_bytes();
    bytes.iter().map(|&b| u16::from(b)).chain([0]).collect()
}

type Handle = *mut c_void;
type File = *mut c_void;

// kernel32 and its file API sets.

pub extern "system" fn CreateFileW(
    path: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: Handle,
) -> Handle {
    let p = wide(path);
    if changes(access, disposition, flags) && refused("CreateFileW", p.pack, || p.title_text()) {
        return INVALID_HANDLE;
    }
    let handle = host!("kernel32.dll", "CreateFileW": extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
        p.ptr(),
        access,
        share,
        security,
        disposition,
        flags,
        template,
    );
    if super::filetrace::on() {
        let host = p.host_text();
        trace_open("CreateFileW", false, &p.title_text(), host.as_deref(), p.pack, handle as usize, handle != INVALID_HANDLE, access, disposition);
    }
    handle
}

pub extern "system" fn CreateFileA(
    path: *const c_char,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: Handle,
) -> Handle {
    let host = narrow(path);
    let pack = host.as_ref().and_then(|h| h.pack);
    if changes(access, disposition, flags) && refused("CreateFileA", pack, || narrow_text(path)) {
        return INVALID_HANDLE;
    }
    let handle = match &host {
        Some(p) => {
            host!("kernel32.dll", "CreateFileW": extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
                p.as_ptr(),
                access,
                share,
                security,
                disposition,
                flags,
                template,
            )
        }
        None => {
            host!("kernel32.dll", "CreateFileA": extern "system" fn(*const c_char, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
                path,
                access,
                share,
                security,
                disposition,
                flags,
                template,
            )
        }
    };
    if super::filetrace::on() {
        let text = host.as_ref().map(Host::text);
        trace_open("CreateFileA", false, &narrow_text(path), text.as_deref(), pack, handle as usize, handle != INVALID_HANDLE, access, disposition);
    }
    handle
}

/// Used by Bink.
pub extern "system" fn CreateFile2(
    path: *const u16,
    access: u32,
    share: u32,
    disposition: u32,
    params: *const c_void,
) -> Handle {
    let p = wide(path);
    // `CREATEFILE2_EXTENDED_PARAMETERS`: its `dwFileFlags` at 8.
    // SAFETY: the title's parameters, when it gives them.
    let flags = if params.is_null() { 0 } else { unsafe { params.cast::<u8>().add(8).cast::<u32>().read_unaligned() } };
    if changes(access, disposition, flags) && refused("CreateFile2", p.pack, || p.title_text()) {
        return INVALID_HANDLE;
    }
    let handle = host!("kernel32.dll", "CreateFile2": extern "system" fn(*const u16, u32, u32, u32, *const c_void) -> Handle)(
        p.ptr(),
        access,
        share,
        disposition,
        params,
    );
    if super::filetrace::on() {
        let host = p.host_text();
        trace_open("CreateFile2", false, &p.title_text(), host.as_deref(), p.pack, handle as usize, handle != INVALID_HANDLE, access, disposition);
    }
    handle
}

pub extern "system" fn DeleteFileA(path: *const c_char) -> i32 {
    match narrow(path) {
        Some(p) => {
            if refused("DeleteFileA", p.pack, || p.title.clone().unwrap_or_default()) {
                return 0;
            }
            host!("kernel32.dll", "DeleteFileW": extern "system" fn(*const u16) -> i32)(p.as_ptr())
        }
        None => {
            host!("kernel32.dll", "DeleteFileA": extern "system" fn(*const c_char) -> i32)(path)
        }
    }
}

pub extern "system" fn DeleteFileW(path: *const u16) -> i32 {
    let p = wide(path);
    if refused("DeleteFileW", p.pack, || p.title_text()) {
        return 0;
    }
    host!("kernel32.dll", "DeleteFileW": extern "system" fn(*const u16) -> i32)(p.ptr())
}

pub extern "system" fn RemoveDirectoryW(path: *const u16) -> i32 {
    let p = wide(path);
    if refused("RemoveDirectoryW", p.pack, || p.title_text()) {
        return 0;
    }
    host!("kernel32.dll", "RemoveDirectoryW": extern "system" fn(*const u16) -> i32)(p.ptr())
}

pub extern "system" fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32 {
    let p = wide(path);
    if refused("SetFileAttributesW", p.pack, || p.title_text()) {
        return 0;
    }
    host!("kernel32.dll", "SetFileAttributesW": extern "system" fn(*const u16, u32) -> i32)(
        p.ptr(),
        attributes,
    )
}

pub extern "system" fn GetFileAttributesA(path: *const c_char) -> u32 {
    match narrow(path) {
        Some(p) => {
            host!("kernel32.dll", "GetFileAttributesW": extern "system" fn(*const u16) -> u32)(
                p.as_ptr(),
            )
        }
        None => {
            host!("kernel32.dll", "GetFileAttributesA": extern "system" fn(*const c_char) -> u32)(
                path,
            )
        }
    }
}

pub extern "system" fn CreateDirectoryW(path: *const u16, security: *const c_void) -> i32 {
    let p = wide(path);
    if refused("CreateDirectoryW", p.pack, || p.title_text()) {
        return 0;
    }
    host!("kernel32.dll", "CreateDirectoryW": extern "system" fn(*const u16, *const c_void) -> i32)(
        p.ptr(),
        security,
    )
}

pub extern "system" fn GetFileAttributesExW(
    path: *const u16,
    level: i32,
    info: *mut c_void,
) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "GetFileAttributesExW": extern "system" fn(*const u16, i32, *mut c_void) -> i32)(
        p.ptr(),
        level,
        info,
    )
}

pub extern "system" fn GetFileAttributesW(path: *const u16) -> u32 {
    let p = wide(path);
    host!("kernel32.dll", "GetFileAttributesW": extern "system" fn(*const u16) -> u32)(p.ptr())
}

pub extern "system" fn GetDiskFreeSpaceExW(
    path: *const u16,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "GetDiskFreeSpaceExW": extern "system" fn(*const u16, *mut u64, *mut u64, *mut u64) -> i32)(
        p.ptr(),
        available,
        total,
        free,
    )
}

/// Wants a volume root: a virtual drive answers for the host volume its
/// folder is on.
pub extern "system" fn GetDiskFreeSpaceW(
    root: *const u16,
    sectors_per_cluster: *mut u32,
    bytes_per_sector: *mut u32,
    free_clusters: *mut u32,
    clusters: *mut u32,
) -> i32 {
    let mut p = wide(root);
    if let Some(host) = &mut p.host {
        let slice = host.strip_prefix(&VERBATIM[..]).unwrap_or(&host[..]);
        if let [letter, colon, sep, ..] = *slice
            && colon == u16::from(b':')
            && SEPARATORS.contains(&sep)
        {
            *host = vec![letter, colon, sep, 0];
        }
    }
    host!("kernel32.dll", "GetDiskFreeSpaceW": extern "system" fn(*const u16, *mut u32, *mut u32, *mut u32, *mut u32) -> i32)(
        p.ptr(),
        sectors_per_cluster,
        bytes_per_sector,
        free_clusters,
        clusters,
    )
}

pub extern "system" fn FindFirstFileW(path: *const u16, data: *mut c_void) -> Handle {
    let p = wide(path);
    let handle = host!("kernel32.dll", "FindFirstFileW": extern "system" fn(*const u16, *mut c_void) -> Handle)(
        p.ptr(),
        data,
    );
    found("FindFirstFileW", &p, handle, data)
}

pub extern "system" fn FindFirstFileExW(
    path: *const u16,
    level: i32,
    data: *mut c_void,
    search: i32,
    filter: *mut c_void,
    flags: u32,
) -> Handle {
    let p = wide(path);
    let handle = host!("kernel32.dll", "FindFirstFileExW": extern "system" fn(*const u16, i32, *mut c_void, i32, *mut c_void, u32) -> Handle)(
        p.ptr(),
        level,
        data,
        search,
        filter,
        flags,
    );
    found("FindFirstFileExW", &p, handle, data)
}

/// A search's first answer: with the names add-on data packs add to the
/// folder where they change it (`super::addon_data::find_first`), and its
/// line in the file trace.
fn found(api: &str, p: &Wide, handle: Handle, data: *mut c_void) -> Handle {
    let mut added = 0;
    let mut handle = handle;
    if super::addon_data::active() && !p.title.is_null() {
        // SAFETY: the title passes a NUL-terminated path.
        let path = unsafe {
            let len = (0..).take_while(|&i| *p.title.add(i) != 0).count();
            std::slice::from_raw_parts(p.title, len)
        };
        if let Some((drive, tail, _)) = on_drive(path) {
            (handle, added) = super::addon_data::find_first(drive, tail, handle, data);
        }
    }
    if super::filetrace::on() {
        let title = p.title_text();
        let ok = handle != INVALID_HANDLE;
        super::filetrace::emit("find", |r| {
            r.str("api", api).str("path", &title).flag("ok", ok).num("added", added as u64);
        });
    }
    handle
}

/// Goes on with a search that `found` keeps (add-on data packs' names),
/// else the host's.
pub extern "system" fn FindNextFileW(handle: Handle, data: *mut c_void) -> i32 {
    if super::addon_data::active()
        && let Some(done) = super::addon_data::find_next(handle, data)
    {
        return done;
    }
    host!("kernel32.dll", "FindNextFileW": extern "system" fn(Handle, *mut c_void) -> i32)(handle, data)
}

/// Ends a search that `found` keeps, else the host's.
pub extern "system" fn FindClose(handle: Handle) -> i32 {
    if super::addon_data::active()
        && let Some(done) = super::addon_data::find_close(handle)
    {
        return done;
    }
    host!("kernel32.dll", "FindClose": extern "system" fn(Handle) -> i32)(handle)
}

pub extern "system" fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("MoveFileExW", from.pack, || from.title_text()) || refused("MoveFileExW", to.pack, || to.title_text()) {
        return 0;
    }
    host!("kernel32.dll", "MoveFileExW": extern "system" fn(*const u16, *const u16, u32) -> i32)(
        from.ptr(),
        to.ptr(),
        flags,
    )
}

pub extern "system" fn SetCurrentDirectoryA(path: *const c_char) -> i32 {
    match narrow(path) {
        Some(p) => {
            host!("kernel32.dll", "SetCurrentDirectoryW": extern "system" fn(*const u16) -> i32)(
                p.as_ptr(),
            )
        }
        None => {
            host!("kernel32.dll", "SetCurrentDirectoryA": extern "system" fn(*const c_char) -> i32)(
                path,
            )
        }
    }
}

// The C runtime (ucrtbase, which the title's CRT imports bind to).

/// The file trace's line for a C runtime open of `p` (a stream, or with
/// `fd` a descriptor, whose reads are not followed).
fn trace_crt(api: &str, title: &str, host: Option<&str>, pack: Option<usize>, value: usize, ok: bool, write: bool, fd: bool) {
    // (`access` as GENERIC_READ, with GENERIC_WRITE for a changing mode.)
    let access = 0x8000_0000u32 | if write { 0x4000_0000 } else { 0 };
    trace_open(api, !fd, title, host, pack, value, ok, access, 0);
}

pub extern "C" fn _wfopen(path: *const u16, mode: *const u16) -> File {
    let p = wide(path);
    let write = mode_changes(mode_units(mode));
    if write && refused_crt("_wfopen", p.pack, || p.title_text()) {
        return std::ptr::null_mut();
    }
    let file = host!("ucrtbase.dll", "_wfopen": extern "C" fn(*const u16, *const u16) -> File)(p.ptr(), mode);
    if super::filetrace::on() {
        trace_crt("_wfopen", &p.title_text(), p.host_text().as_deref(), p.pack, file as usize, !file.is_null(), write, false);
    }
    file
}

pub extern "C" fn _wfopen_s(out: *mut File, path: *const u16, mode: *const u16) -> i32 {
    let p = wide(path);
    let write = mode_changes(mode_units(mode));
    if write && refused_crt("_wfopen_s", p.pack, || p.title_text()) {
        if !out.is_null() {
            // SAFETY: the title's out pointer.
            unsafe { *out = std::ptr::null_mut() };
        }
        return EACCES;
    }
    let error = host!("ucrtbase.dll", "_wfopen_s": extern "C" fn(*mut File, *const u16, *const u16) -> i32)(
        out,
        p.ptr(),
        mode,
    );
    if super::filetrace::on() {
        // SAFETY: the title's out pointer, written by the host.
        let file = if out.is_null() { std::ptr::null_mut() } else { unsafe { *out } };
        trace_crt("_wfopen_s", &p.title_text(), p.host_text().as_deref(), p.pack, file as usize, error == 0, write, false);
    }
    error
}

pub extern "C" fn _wfsopen(path: *const u16, mode: *const u16, share: i32) -> File {
    let p = wide(path);
    let write = mode_changes(mode_units(mode));
    if write && refused_crt("_wfsopen", p.pack, || p.title_text()) {
        return std::ptr::null_mut();
    }
    let file = host!("ucrtbase.dll", "_wfsopen": extern "C" fn(*const u16, *const u16, i32) -> File)(
        p.ptr(),
        mode,
        share,
    );
    if super::filetrace::on() {
        trace_crt("_wfsopen", &p.title_text(), p.host_text().as_deref(), p.pack, file as usize, !file.is_null(), write, false);
    }
    file
}

// Kernel reads into title memory. The GPU side leaves blocks of title GPU
// buffers read-only to see the title's next write, and the kernel's writes
// fail there instead of faulting into its handler; the title's
// synchronous reads (title+0x313fc0) read straight into 4 KiB-aligned
// destinations and retry a failed `ReadFile` forever. So the destination
// is opened first. A block guarded again before the kernel writes it (the
// guard over all the views of a page protects other views from other
// threads) fails that `ReadFile`, and the title's retry opens it again;
// `fread` has no such retry and reads beside instead (see there).

pub extern "system" fn ReadFile(
    file: *mut c_void,
    buffer: *mut u8,
    len: u32,
    read: *mut u32,
    overlapped: *mut c_void,
) -> i32 {
    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, GetLastError, SetLastError};
    // Where the read starts, for the file trace (`CMAC_TRACE_FILES`).
    let traced = super::filetrace::on().then(|| super::filetrace::read_offset(file, overlapped));
    // Opened before the read; the consumers of the bytes are told once they
    // are in, whether the read succeeded or failed (part may be written).
    cmac_gpu::kernel_write_begins(buffer as usize, len as usize);
    let (done, error) = {
        // The kernel's write into a page that is not mapped fails the read
        // with no fault a handler could wait out: no change of the runtime's
        // takes a view under these bytes away meanwhile (a view is taken
        // away whole and mapped again to change one page of it, `xmem.rs`).
        // A read that completes later (overlapped) is not held.
        let _held = cmac_gpu::title_memory_reading(buffer as usize, len as usize);
        let done = host!("kernel32.dll", "ReadFile": extern "system" fn(*mut c_void, *mut u8, u32, *mut u32, *mut c_void) -> i32)(
            file, buffer, len, read, overlapped,
        );
        // SAFETY: plain call.
        (done, unsafe { GetLastError() })
    };
    // An overlapped read still under way gets its bytes later, and nothing
    // here sees it end: its consumers are told now, before the bytes are in.
    // The title's callers read synchronously, so any such read says that
    // premise is wrong (said with their count, at each power of two).
    if done == 0 && error == ERROR_IO_PENDING {
        static PENDING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = PENDING.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if n.is_power_of_two() {
            tracing::warn!(
                n,
                len,
                buffer = format_args!("{:#x}", buffer as usize),
                "ReadFile: an overlapped read into title memory completes later; its consumers are told before its bytes are in"
            );
        }
    }
    cmac_gpu::kernel_wrote(buffer as usize, len as usize);
    if let Some(offset) = traced {
        // SAFETY: the title's count, written by the host where it gave one.
        let got = if read.is_null() || done == 0 { 0 } else { unsafe { *read } };
        super::filetrace::read("ReadFile", false, file as usize, offset, u64::from(len), u64::from(got), done != 0, error);
    }
    // The title reads the read's own error, not one of the telling's.
    // SAFETY: plain call.
    unsafe { SetLastError(error) };
    done
}

/// The bytes a `fread` of `count` items of `size` asks for, or `None`
/// where the product overflows `usize`.
fn fread_total(size: usize, count: usize) -> Option<usize> {
    size.checked_mul(count)
}

/// The host CRT reads large requests straight into the caller's buffer
/// through the kernel, whose write fails on a guarded block instead of
/// faulting into the guard. So the bytes are read beside, a chunk at a time
/// (a caller may ask for far more than the file holds), and copied in from
/// user mode, where a guarded block faults into the guard like the title's
/// own writes. Returns the items read, as the CRT does; the bytes of a
/// partial last item are copied too, as the CRT leaves them.
pub extern "C" fn fread(buffer: *mut u8, size: usize, count: usize, stream: File) -> usize {
    if super::filetrace::on() {
        // Where the read starts, then the read, then its line.
        let tell = host!("ucrtbase.dll", "_ftelli64": extern "C" fn(File) -> i64);
        let at = if stream.is_null() { -1 } else { tell(stream) };
        let n = fread_untraced(buffer, size, count, stream);
        let asked = fread_total(size, count).unwrap_or(usize::MAX) as u64;
        let got = (n as u64).saturating_mul(size as u64);
        super::filetrace::read("fread", true, stream as usize, u64::try_from(at).ok(), asked, got, n == count, 0);
        return n;
    }
    fread_untraced(buffer, size, count, stream)
}

fn fread_untraced(buffer: *mut u8, size: usize, count: usize, stream: File) -> usize {
    let read = host!("ucrtbase.dll", "fread": extern "C" fn(*mut u8, usize, usize, File) -> usize);
    // An overflowing request goes to the CRT as-is, like the null-buffer
    // case below, never through the chunked copy with a saturated total:
    // saturating to `usize::MAX` would stream the whole file past the
    // caller's buffer where the CRT's own arithmetic wraps instead.
    let Some(total) = fread_total(size, count) else {
        return read(buffer, size, count, stream);
    };
    if buffer.is_null() || total == 0 {
        // The CRT's own checks and answer (EINVAL, or nothing to read).
        return read(buffer, size, count, stream);
    }
    const CHUNK: usize = 1 << 20;
    thread_local! {
        static BESIDE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let cap = total.min(CHUNK);
    let read_into = |beside: &mut Vec<u8>| {
        if beside.len() < cap {
            if beside.capacity() < cap {
                let extra = cap - beside.len();
                beside.reserve_exact(extra);
            }
            beside.resize(cap, 0);
        }
        let mut done = 0;
        while done < total {
            let want = (total - done).min(CHUNK);
            let n = read(beside.as_mut_ptr(), 1, want, stream);
            if n > 0 {
                // Opened before the copy; the consumers are told once the bytes
                // are in.
                cmac_gpu::kernel_write_begins(buffer as usize + done, n);
                // SAFETY: the caller's buffer holds `size * count` bytes, and
                // `done + n` is at most that.
                unsafe { std::ptr::copy_nonoverlapping(beside.as_ptr(), buffer.add(done), n) };
                cmac_gpu::kernel_wrote(buffer as usize + done, n);
                done += n;
            }
            if n < want {
                break;
            }
        }
        if beside.capacity() > CHUNK {
            beside.clear();
            beside.shrink_to(CHUNK);
        }
        done / size
    };
    BESIDE
        .try_with(|cell| match cell.try_borrow_mut() {
            Ok(mut beside) => read_into(&mut beside),
            Err(_) => read_into(&mut vec![0u8; cap]),
        })
        .unwrap_or_else(|_| read_into(&mut vec![0u8; cap]))
}

pub extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> File {
    let host = narrow(path);
    let pack = host.as_ref().and_then(|h| h.pack);
    let wide_mode = widen(mode);
    let write = mode_changes(wide_mode.iter().copied());
    if write && refused_crt("fopen", pack, || narrow_text(path)) {
        return std::ptr::null_mut();
    }
    let file = match &host {
        Some(p) => host!("ucrtbase.dll", "_wfopen": extern "C" fn(*const u16, *const u16) -> File)(
            p.as_ptr(),
            wide_mode.as_ptr(),
        ),
        None => {
            host!("ucrtbase.dll", "fopen": extern "C" fn(*const c_char, *const c_char) -> File)(
                path, mode,
            )
        }
    };
    if super::filetrace::on() {
        let text = host.as_ref().map(Host::text);
        trace_crt("fopen", &narrow_text(path), text.as_deref(), pack, file as usize, !file.is_null(), write, false);
    }
    file
}

pub extern "C" fn fopen_s(out: *mut File, path: *const c_char, mode: *const c_char) -> i32 {
    let host = narrow(path);
    let pack = host.as_ref().and_then(|h| h.pack);
    let wide_mode = widen(mode);
    let write = mode_changes(wide_mode.iter().copied());
    if write && refused_crt("fopen_s", pack, || narrow_text(path)) {
        if !out.is_null() {
            // SAFETY: the title's out pointer.
            unsafe { *out = std::ptr::null_mut() };
        }
        return EACCES;
    }
    let error = match &host {
        Some(p) => {
            host!("ucrtbase.dll", "_wfopen_s": extern "C" fn(*mut File, *const u16, *const u16) -> i32)(
                out,
                p.as_ptr(),
                wide_mode.as_ptr(),
            )
        }
        None => {
            host!("ucrtbase.dll", "fopen_s": extern "C" fn(*mut File, *const c_char, *const c_char) -> i32)(
                out, path, mode,
            )
        }
    };
    if super::filetrace::on() {
        // SAFETY: the title's out pointer, written by the host.
        let file = if out.is_null() { std::ptr::null_mut() } else { unsafe { *out } };
        let text = host.as_ref().map(Host::text);
        trace_crt("fopen_s", &narrow_text(path), text.as_deref(), pack, file as usize, error == 0, write, false);
    }
    error
}

/// `_open(path, flags[, mode])` is variadic; on x64 the optional integer
/// travels in the same register either way, so it is passed on as is.
pub extern "C" fn _open(path: *const c_char, flags: i32, mode: i32) -> i32 {
    let host = narrow(path);
    let pack = host.as_ref().and_then(|h| h.pack);
    let write = flags & OPEN_CHANGES != 0;
    if write && refused_crt("_open", pack, || narrow_text(path)) {
        return -1;
    }
    let fd = match &host {
        Some(p) => host!("ucrtbase.dll", "_wopen": extern "C" fn(*const u16, i32, i32) -> i32)(
            p.as_ptr(),
            flags,
            mode,
        ),
        None => host!("ucrtbase.dll", "_open": extern "C" fn(*const c_char, i32, i32) -> i32)(
            path, flags, mode,
        ),
    };
    if super::filetrace::on() {
        let text = host.as_ref().map(Host::text);
        trace_crt("_open", &narrow_text(path), text.as_deref(), pack, fd as usize, fd != -1, write, true);
    }
    fd
}

/// See [`_open`]; used by the title's HTTP client.
pub extern "C" fn _wopen(path: *const u16, flags: i32, mode: i32) -> i32 {
    let p = wide(path);
    let write = flags & OPEN_CHANGES != 0;
    if write && refused_crt("_wopen", p.pack, || p.title_text()) {
        return -1;
    }
    let fd = host!("ucrtbase.dll", "_wopen": extern "C" fn(*const u16, i32, i32) -> i32)(
        p.ptr(),
        flags,
        mode,
    );
    if super::filetrace::on() {
        trace_crt("_wopen", &p.title_text(), p.host_text().as_deref(), p.pack, fd as usize, fd != -1, write, true);
    }
    fd
}

pub extern "C" fn _wstat64(path: *const u16, stat: *mut c_void) -> i32 {
    let p = wide(path);
    host!("ucrtbase.dll", "_wstat64": extern "C" fn(*const u16, *mut c_void) -> i32)(p.ptr(), stat)
}

pub extern "C" fn _stat64i32(path: *const c_char, stat: *mut c_void) -> i32 {
    match narrow(path) {
        Some(p) => {
            host!("ucrtbase.dll", "_wstat64i32": extern "C" fn(*const u16, *mut c_void) -> i32)(
                p.as_ptr(),
                stat,
            )
        }
        None => {
            host!("ucrtbase.dll", "_stat64i32": extern "C" fn(*const c_char, *mut c_void) -> i32)(
                path, stat,
            )
        }
    }
}

pub extern "C" fn remove(path: *const c_char) -> i32 {
    match narrow(path) {
        Some(p) => {
            if refused_crt("remove", p.pack, || p.title.clone().unwrap_or_default()) {
                return -1;
            }
            host!("ucrtbase.dll", "_wremove": extern "C" fn(*const u16) -> i32)(p.as_ptr())
        }
        None => host!("ucrtbase.dll", "remove": extern "C" fn(*const c_char) -> i32)(path),
    }
}

pub extern "C" fn _wchmod(path: *const u16, mode: i32) -> i32 {
    let p = wide(path);
    if refused_crt("_wchmod", p.pack, || p.title_text()) {
        return -1;
    }
    host!("ucrtbase.dll", "_wchmod": extern "C" fn(*const u16, i32) -> i32)(p.ptr(), mode)
}

pub extern "C" fn _wutime64(path: *const u16, times: *mut c_void) -> i32 {
    let p = wide(path);
    if refused_crt("_wutime64", p.pack, || p.title_text()) {
        return -1;
    }
    host!("ucrtbase.dll", "_wutime64": extern "C" fn(*const u16, *mut c_void) -> i32)(
        p.ptr(),
        times,
    )
}

// The C++ library: `std::basic_filebuf::open` goes through `_Fiopen`.

const FIOPEN: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z";
const FIOPEN_WIDE: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z";

/// `_Fiopen(const wchar_t* path, ios_base::openmode, int protection)`.
extern "C" fn fiopen_wide(path: *const u16, mode: i32, protection: i32) -> File {
    let p = wide(path);
    let write = mode & IOS_CHANGES != 0;
    if write && refused_crt("_Fiopen", p.pack, || p.title_text()) {
        return std::ptr::null_mut();
    }
    let file = host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z": extern "C" fn(*const u16, i32, i32) -> File)(
        p.ptr(),
        mode,
        protection,
    );
    if super::filetrace::on() {
        trace_crt("_Fiopen", &p.title_text(), p.host_text().as_deref(), p.pack, file as usize, !file.is_null(), write, false);
    }
    file
}

/// `_Fiopen(const char* path, ios_base::openmode, int protection)`.
extern "C" fn fiopen(path: *const c_char, mode: i32, protection: i32) -> File {
    let host = narrow(path);
    let pack = host.as_ref().and_then(|h| h.pack);
    let write = mode & IOS_CHANGES != 0;
    if write && refused_crt("_Fiopen", pack, || narrow_text(path)) {
        return std::ptr::null_mut();
    }
    let file = match &host {
        Some(p) => {
            host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z": extern "C" fn(*const u16, i32, i32) -> File)(
                p.as_ptr(),
                mode,
                protection,
            )
        }
        None => {
            host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z": extern "C" fn(*const c_char, i32, i32) -> File)(
                path, mode, protection,
            )
        }
    };
    if super::filetrace::on() {
        let text = host.as_ref().map(Host::text);
        trace_crt("_Fiopen", &narrow_text(path), text.as_deref(), pack, file as usize, !file.is_null(), write, false);
    }
    file
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "files",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-file-*",
            "api-ms-win-core-processenvironment-*",
            "ucrtbase.dll",
            "api-ms-win-crt-stdio-*",
            "api-ms-win-crt-filesystem-*",
            "api-ms-win-crt-time-*",
            "msvcp140.dll",
        ],
        exports: vec![
            hle_export!(ReadFile),
            hle_export!(fread),
            hle_export!(CreateFileW),
            hle_export!(CreateFileA),
            hle_export!(CreateFile2),
            hle_export!(DeleteFileA),
            hle_export!(DeleteFileW),
            hle_export!(RemoveDirectoryW),
            hle_export!(SetFileAttributesW),
            hle_export!(GetFileAttributesA),
            hle_export!(CreateDirectoryW),
            hle_export!(GetFileAttributesW),
            hle_export!(GetFileAttributesExW),
            hle_export!(GetDiskFreeSpaceExW),
            hle_export!(GetDiskFreeSpaceW),
            hle_export!(FindFirstFileW),
            hle_export!(FindFirstFileExW),
            hle_export!(FindNextFileW),
            hle_export!(FindClose),
            hle_export!(MoveFileExW),
            hle_export!(SetCurrentDirectoryA),
            hle_export!(_wfopen),
            hle_export!(_wfopen_s),
            hle_export!(_wfsopen),
            hle_export!(fopen),
            hle_export!(fopen_s),
            hle_export!(_open),
            hle_export!(_wopen),
            hle_export!(_wstat64),
            hle_export!(_stat64i32),
            hle_export!(remove),
            hle_export!(_wchmod),
            hle_export!(_wutime64),
            HleExport {
                name: FIOPEN,
                address: fiopen as *const () as usize,
            },
            HleExport {
                name: FIOPEN_WIDE,
                address: fiopen_wide as *const () as usize,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn dot_dot_stops_at_the_root() {
        assert_eq!(
            clean_tail(&w(r"\..\..\Windows\win.ini")),
            w(r"\Windows\win.ini")
        );
        assert_eq!(clean_tail(&w("..")), w(r"\"));
        assert_eq!(clean_tail(&w(r"\a\..\..\b")), w(r"\b"));
    }

    #[test]
    fn separators_and_dots_are_cleaned() {
        assert_eq!(clean_tail(&w("a/./b/../c")), w(r"\a\c"));
        assert_eq!(clean_tail(&w(r"\\a\\\b")), w(r"\a\b"));
    }

    #[test]
    fn the_root_and_trailing_separators() {
        assert_eq!(clean_tail(&w("")), w(r"\"));
        assert_eq!(clean_tail(&w(r"\")), w(r"\"));
        assert_eq!(clean_tail(&w(r"\dir\")), w(r"\dir\"));
        assert_eq!(clean_tail(&w("name")), w(r"\name"));
    }

    #[test]
    fn verbatim_paths_clean_the_same_way() {
        assert_eq!(
            verbatim(&w(r"C:\games\title\"), &w(r"\..\x")),
            w(r"\\?\C:\games\title\x")
        );
        assert_eq!(
            verbatim(&w(r"\\server\share"), &w(r"a\..\b")),
            w(r"\\?\UNC\server\share\b")
        );
    }

    /// A short path's `..` stops at the drive's root, as a verbatim one's
    /// does: it does not reach the host folders above the root.
    #[test]
    fn a_short_path_cannot_climb_out_of_its_root() {
        let root = w(r"C:\games\title");
        let mut want = w(r"C:\games\title\Windows\win.ini");
        want.push(0);
        assert_eq!(
            rewrite_with_root(&root, false, &w(r"\..\..\Windows\win.ini")),
            want
        );
        let mut want = w(r"C:\games\title\x");
        want.push(0);
        assert_eq!(rewrite_with_root(&root, false, &w(r"a\..\..\x")), want);
    }

    /// Components of dots and spaces other than exactly `.` and `..` (`.. `,
    /// `.. .`, `...`, `. `) are names to `clean_tail`. Win32's own parsing
    /// of the short path does not take them for a parent either: in the
    /// middle they stay names, at the end their trailing dots and spaces go
    /// and they name the folder they are in. Either way the host path stays
    /// in the drive's folder; the verbatim form, which Win32 does not parse,
    /// keeps them as the same names.
    #[test]
    fn dots_and_spaces_do_not_climb_out_in_win32_parsing() {
        use windows_sys::Win32::Storage::FileSystem::GetFullPathNameW;
        let full = |path: &[u16]| {
            let mut buf = vec![0u16; 1024];
            // SAFETY: `path` is NUL-terminated and `buf` holds its length.
            let n = unsafe {
                GetFullPathNameW(
                    path.as_ptr(),
                    buf.len() as u32,
                    buf.as_mut_ptr(),
                    std::ptr::null_mut(),
                )
            };
            assert!(n > 0 && (n as usize) < buf.len());
            String::from_utf16(&buf[..n as usize]).unwrap()
        };
        let root = r"C:\games\title";
        for tail in [
            r"\.. \x",
            r"\.. .\x",
            r"\...\x",
            r"\. \x",
            r"\.. \.. \.. \x",
            r"\.. ",
            r"\.. .",
            r"\...",
            r"\a\.. \..\..\x",
            r"\..\.. \..\x",
        ] {
            let host = full(&rewrite_with_root(&w(root), false, &w(tail)));
            assert!(
                host.eq_ignore_ascii_case(root)
                    || host
                        .to_ascii_lowercase()
                        .starts_with(&format!("{}\\", root.to_ascii_lowercase())),
                "{tail:?} became {host:?}"
            );
            let verbatim = String::from_utf16(&verbatim(&w(root), &w(tail))).unwrap();
            assert!(
                verbatim.starts_with(r"\\?\C:\games\title"),
                "{tail:?} became {verbatim:?}"
            );
            assert!(
                !verbatim.split('\\').skip(4).any(|p| p == "." || p == ".."),
                "{verbatim:?}"
            );
        }
    }

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn from_zutf16(w: &[u16]) -> String {
        assert_eq!(w.last(), Some(&0), "translated path must be NUL-terminated");
        String::from_utf16_lossy(&w[..w.len() - 1])
    }

    #[test]
    fn rewrite_normal_and_relative_paths() {
        let root = utf16(r"C:\Games\Title");
        assert_eq!(
            from_zutf16(&rewrite_with_root(&root, false, &utf16(r"\data\foo.pak"))),
            r"C:\Games\Title\data\foo.pak"
        );
        assert_eq!(
            from_zutf16(&rewrite_with_root(&root, false, &utf16("foo.pak"))),
            r"C:\Games\Title\foo.pak"
        );
        assert_eq!(
            from_zutf16(&rewrite_with_root(&root, false, &utf16(""))),
            r"C:\Games\Title\"
        );
        // Bare drive root already ends with `\`, so relative `G:foo` must not double it.
        let drive_root = utf16(r"C:\");
        assert_eq!(
            from_zutf16(&rewrite_with_root(&drive_root, false, &utf16("foo.pak"))),
            r"C:\foo.pak"
        );
    }

    #[test]
    fn rewrite_verbatim_and_unc_roots_without_double_prefix() {
        // Already-verbatim host root must not become `\\?\\\?\C:\...`.
        let vroot = utf16(r"\\?\C:\Games\Title");
        assert_eq!(
            from_zutf16(&rewrite_with_root(
                &vroot,
                true,
                &utf16(r"\data/sub\file.bin")
            )),
            r"\\?\C:\Games\Title\data\sub\file.bin"
        );

        // UNC host root must become `\\?\UNC\server\share\...`, not `\\?\\\server\...`.
        let unc_root = utf16(r"\\server\share\Title");
        assert_eq!(
            from_zutf16(&rewrite_with_root(
                &unc_root,
                true,
                &utf16(r"\data\file.bin")
            )),
            r"\\?\UNC\server\share\Title\data\file.bin"
        );

        // Bare drive root in verbatim mode must preserve the trailing `\` so it names
        // the root directory rather than the raw volume device `\\?\C:`.
        let drive_root = utf16(r"C:\");
        assert_eq!(
            from_zutf16(&rewrite_with_root(&drive_root, true, &utf16(""))),
            r"\\?\C:\"
        );
        assert_eq!(
            from_zutf16(&rewrite_with_root(&drive_root, true, &utf16(r"\"))),
            r"\\?\C:\"
        );

        // `..` resolves inside the virtual drive root without escaping above it.
        let root = utf16(r"C:\Games\Title");
        assert_eq!(
            from_zutf16(&rewrite_with_root(&root, true, &utf16(r"\a\..\b/./c"))),
            r"\\?\C:\Games\Title\b\c"
        );
        assert_eq!(
            from_zutf16(&rewrite_with_root(&root, true, &utf16(r"\..\..\escape"))),
            r"\\?\C:\Games\Title\escape"
        );
    }

    #[test]
    fn long_path_boundary_accounts_for_inserted_separator() {
        let root = utf16(r"C:\Games\Title");
        // Without a leading separator, rewriting inserts `\`, reaching exactly `LONG`.
        let tail_len = LONG - root.len() - 1;
        let tail_str = "a".repeat(tail_len);
        let rewritten = from_zutf16(&rewrite_with_root(&root, false, &utf16(&tail_str)));
        assert!(
            rewritten.starts_with(r"\\?\"),
            "expected verbatim prefix at length {}, got {rewritten}",
            root.len() + 1 + tail_len
        );
        assert_eq!(rewritten, format!(r"\\?\C:\Games\Title\{tail_str}"));
    }

    #[test]
    fn mount_at_translates_wide_and_narrow_and_skips_unmounted() {
        // Use a dedicated drive letter unlikely to collide with host drives.
        mount_at('Q', Path::new(r"C:\CmacTestRoot"));
        assert!(translate(&utf16(r"A:\windows\win.ini")).is_none());
        let wide_out = translate(&utf16(r"q:\data\pack.pak")).expect("mounted Q:");
        assert_eq!(from_zutf16(&wide_out), r"C:\CmacTestRoot\data\pack.pak");

        let unmounted = std::ffi::CString::new(r"A:\windows\win.ini").unwrap();
        assert!(narrow(unmounted.as_ptr()).is_none());
        let mounted = std::ffi::CString::new(r"Q:\data\pack.pak").unwrap();
        let narrow_out = narrow(mounted.as_ptr()).expect("narrow Q:");
        assert_eq!(from_zutf16(&narrow_out.path), r"C:\CmacTestRoot\data\pack.pak");
    }

    #[test]
    #[ignore = "benchmark"]
    fn benchmark_translate_and_narrow_fast_path() {
        use std::sync::Mutex;
        use std::time::Instant;

        mount_at('Q', Path::new(r"C:\CmacTestRoot"));
        let threads = 8usize;
        let iters = 200_000usize;
        let unmounted_w = utf16(r"A:\Windows\System32\kernel32.dll");
        let mounted_w = utf16(r"Q:\data\levels\world\textures.pak");
        let unmounted_a = std::ffi::CString::new(r"A:\Windows\System32\kernel32.dll").unwrap();

        // Simulate previous Mutex<Vec<(u16, Vec<u16>)>> lookup for baseline comparison.
        let old_drives: Mutex<Vec<(u16, Vec<u16>)>> = Mutex::new(vec![
            (u16::from(b'G'), utf16(r"C:\CmacGame")),
            (u16::from(b'T'), utf16(r"C:\CmacTemp")),
            (u16::from(b'Q'), utf16(r"C:\CmacTestRoot")),
        ]);
        let old_translate = |path: &[u16]| -> Option<Vec<u16>> {
            let &[letter, colon, ..] = path else {
                return None;
            };
            if colon != u16::from(b':') {
                return None;
            }
            let letter = u16::from(
                u8::try_from(letter)
                    .ok()
                    .filter(u8::is_ascii_alphabetic)?
                    .to_ascii_uppercase(),
            );
            let drives = old_drives.lock().unwrap();
            let (_, root) = drives.iter().find(|(l, _)| *l == letter)?;
            Some(rewrite_with_root(root, false, &path[2..]))
        };
        let old_narrow = |cstr: *const c_char| -> Option<Vec<u16>> {
            let bytes = unsafe { CStr::from_ptr(cstr) }.to_bytes();
            match bytes.strip_prefix(br"\\?\").unwrap_or(bytes) {
                [letter, b':', ..] if letter.is_ascii_alphabetic() => {}
                _ => return None,
            }
            let len = i32::try_from(bytes.len()).ok()?;
            let wide = unsafe {
                let n =
                    MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
                let mut wide = vec![0u16; usize::try_from(n).ok()?];
                MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), n);
                wide
            };
            old_translate(&wide)
        };

        let run_mt = |f: &(dyn Fn() -> usize + Sync)| -> std::time::Duration {
            let t0 = Instant::now();
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| {
                        let mut acc = 0usize;
                        for _ in 0..iters {
                            acc = acc.wrapping_add(f());
                        }
                        std::hint::black_box(acc);
                    });
                }
            });
            t0.elapsed()
        };

        let old_unmounted_w = run_mt(&|| usize::from(old_translate(&unmounted_w).is_some()));
        let new_unmounted_w = run_mt(&|| usize::from(translate(&unmounted_w).is_some()));

        let old_mounted_w = run_mt(&|| old_translate(&mounted_w).map_or(0, |v| v.len()));
        let new_mounted_w = run_mt(&|| translate(&mounted_w).map_or(0, |v| v.len()));

        let old_unmounted_a = run_mt(&|| usize::from(old_narrow(unmounted_a.as_ptr()).is_some()));
        let new_unmounted_a = run_mt(&|| usize::from(narrow(unmounted_a.as_ptr()).is_some()));

        eprintln!(
            "8T x {iters} calls:\n\
             wide   unmounted: old={:.2} ms -> new={:.2} ms, speedup={:.2}x\n\
             wide   mounted:   old={:.2} ms -> new={:.2} ms, speedup={:.2}x\n\
             narrow unmounted: old={:.2} ms -> new={:.2} ms, speedup={:.2}x",
            old_unmounted_w.as_secs_f64() * 1e3,
            new_unmounted_w.as_secs_f64() * 1e3,
            old_unmounted_w.as_secs_f64() / new_unmounted_w.as_secs_f64(),
            old_mounted_w.as_secs_f64() * 1e3,
            new_mounted_w.as_secs_f64() * 1e3,
            old_mounted_w.as_secs_f64() / new_mounted_w.as_secs_f64(),
            old_unmounted_a.as_secs_f64() * 1e3,
            new_unmounted_a.as_secs_f64() * 1e3,
            old_unmounted_a.as_secs_f64() / new_unmounted_a.as_secs_f64(),
        );
    }

    #[test]
    fn an_overflowing_fread_request_has_no_total() {
        assert_eq!(super::fread_total(4, 1024), Some(4096));
        assert_eq!(super::fread_total(0, usize::MAX), Some(0));
        assert_eq!(super::fread_total(usize::MAX, 2), None);
        assert_eq!(super::fread_total(usize::MAX / 2 + 1, 2), None);
    }
}
