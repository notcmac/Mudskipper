//! `CMAC_TRACE_FILES=1` (off by default; 2026-12-19): every game file the
//! title opens and every read it makes, written as it happens to
//! `%LOCALAPPDATA%\mudskipper\logs\files-<date>_<time>-<pid>.jsonl`, one JSON
//! object a line, from the first open on.
//!
//! The title does all its file work through this runtime (`files`,
//! `dstorage`), so nothing is missed the way a system-wide trace can miss
//! early or mapped reads. Each line has `t` (seconds since the process
//! started), `ev` and `tid` (the thread), then:
//!
//! - `open`: `api`, `path` (the title's), `host` (the file read, a pack's
//!   where one serves it), `addon` (that pack), `handle`, `access`,
//!   `disposition`, `ok`, and `err` where it failed;
//! - `read`: `api`, `handle`, `path`, `offset` (where the read starts, when
//!   the host can tell), `len` (asked), `got`, `ok`, `err`;
//! - `find`: `api`, `path` (the pattern), `ok`, `added` (names packs added);
//! - `refused`: `api`, `path`: a change to a file a pack serves, refused;
//! - `ds_open` and `ds_read`: DirectStorage's opens and requests (`path`,
//!   `offset`, `size` read, `out` decoded, `options`, `name`), at enqueue.
//!
//! Off, each hook asks [`on`] once (a load after the first call) and does
//! nothing more. The file is flushed at least every quarter second, so a
//! crash loses at most that much.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The switch.
pub const SWITCH: &str = "CMAC_TRACE_FILES";

/// Whether the trace is on (read once).
#[inline]
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| said(std::env::var(SWITCH).ok().as_deref()))
}

/// Whether a value of the switch turns it on.
fn said(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

struct Out {
    file: std::io::BufWriter<std::fs::File>,
    flushed: Instant,
}

static OUT: OnceLock<Option<Mutex<Out>>> = OnceLock::new();

/// The trace's file, opened at the first line.
fn out() -> Option<&'static Mutex<Out>> {
    OUT.get_or_init(|| {
        let path = file_path()?;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::File::create(&path) {
            Ok(file) => {
                tracing::info!(path = %path.display(), "file trace: every game file open and read is written here ({SWITCH}=1)");
                println!("file trace     {}", path.display());
                Some(Mutex::new(Out { file: std::io::BufWriter::with_capacity(256 << 10, file), flushed: Instant::now() }))
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "file trace: its file could not be made; no trace");
                None
            }
        }
    })
    .as_ref()
}

/// `%LOCALAPPDATA%\mudskipper\logs\files-<date>_<time>-<pid>.jsonl`.
fn file_path() -> Option<PathBuf> {
    let logs = mudskipper_menu::store::user_dir()?.join("logs");
    Some(logs.join(format!("files-{}-{}.jsonl", stamp(), std::process::id())))
}

/// The local time as `YYYY-MM-DD_HH-MM-SS`.
fn stamp() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: writes the struct it is given.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Seconds since the process was made.
fn since_start() -> f64 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let ticks = |f: FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    static START: OnceLock<u64> = OnceLock::new();
    let start = *START.get_or_init(|| {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the current process's pseudo handle and four out structs.
        let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user) };
        if ok != 0 { ticks(made) } else { 0 }
    });
    let mut now = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: writes the struct it is given.
    unsafe { GetSystemTimePreciseAsFileTime(&mut now) };
    ticks(now).saturating_sub(start) as f64 / 1e7
}

/// A line's fields after `t`, `ev` and `tid`.
pub(crate) struct Rec(String);

impl Rec {
    pub(crate) fn str(&mut self, key: &str, value: &str) -> &mut Self {
        let _ = write!(self.0, ",\"{key}\":");
        quote(&mut self.0, value);
        self
    }

    pub(crate) fn opt(&mut self, key: &str, value: Option<&str>) -> &mut Self {
        match value {
            Some(v) => self.str(key, v),
            None => self,
        }
    }

    pub(crate) fn num(&mut self, key: &str, value: u64) -> &mut Self {
        let _ = write!(self.0, ",\"{key}\":{value}");
        self
    }

    pub(crate) fn hex(&mut self, key: &str, value: u64) -> &mut Self {
        let _ = write!(self.0, ",\"{key}\":\"{value:#x}\"");
        self
    }

    pub(crate) fn flag(&mut self, key: &str, value: bool) -> &mut Self {
        let _ = write!(self.0, ",\"{key}\":{value}");
        self
    }
}

/// `value` as a JSON string.
fn quote(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The line of event `ev` with the fields `fill` gives.
fn line(ev: &str, t: f64, tid: u32, fill: impl FnOnce(&mut Rec)) -> String {
    let mut rec = Rec(String::with_capacity(192));
    let _ = write!(rec.0, "{{\"t\":{t:.6},\"ev\":\"{ev}\",\"tid\":{tid}");
    fill(&mut rec);
    rec.0.push_str("}\n");
    rec.0
}

/// Writes one line of event `ev`. The thread's last error is kept as the
/// title left it.
pub(crate) fn emit(ev: &str, fill: impl FnOnce(&mut Rec)) {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    // SAFETY: plain calls.
    let (error, tid) = unsafe { (GetLastError(), GetCurrentThreadId()) };
    if let Some(out) = out() {
        let text = line(ev, since_start(), tid, fill);
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = out.file.write_all(text.as_bytes());
        if out.flushed.elapsed() >= Duration::from_millis(250) {
            let _ = out.file.flush();
            out.flushed = Instant::now();
        }
    }
    // SAFETY: plain call.
    unsafe { SetLastError(error) };
}

/// What a handle or a C runtime stream was opened as.
static OPENED: OnceLock<Mutex<HashMap<(bool, usize), Arc<str>>>> = OnceLock::new();

fn opened() -> std::sync::MutexGuard<'static, HashMap<(bool, usize), Arc<str>>> {
    OPENED.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// A handle (`stream` false) or a C runtime stream (`stream` true) the
/// title opened as `path`: its reads name it. A value used again takes the
/// new path.
pub(crate) fn remember(stream: bool, value: usize, path: &str) {
    opened().insert((stream, value), path.into());
}

/// The path a handle or stream was opened as.
pub(crate) fn path_of(stream: bool, value: usize) -> Option<Arc<str>> {
    opened().get(&(stream, value)).cloned()
}

/// Where a `ReadFile` of `file` starts: the `OVERLAPPED`'s offset, else the
/// file pointer now (`None` where the host cannot tell).
pub(crate) fn read_offset(file: *mut std::ffi::c_void, overlapped: *const std::ffi::c_void) -> Option<u64> {
    if !overlapped.is_null() {
        // SAFETY: the title's OVERLAPPED: `Offset` and `OffsetHigh` at 16.
        let (low, high) = unsafe {
            let p = overlapped.cast::<u8>().add(16).cast::<u32>();
            (p.read_unaligned(), p.add(1).read_unaligned())
        };
        return Some(u64::from(high) << 32 | u64::from(low));
    }
    use windows_sys::Win32::Storage::FileSystem::{FILE_CURRENT, SetFilePointerEx};
    let mut at = 0i64;
    // SAFETY: a handle of the title's; moves the pointer by nothing.
    (unsafe { SetFilePointerEx(file, 0, &mut at, FILE_CURRENT) } != 0).then_some(at as u64)
}

/// A read's line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn read(api: &str, stream: bool, value: usize, offset: Option<u64>, len: u64, got: u64, ok: bool, error: u32) {
    let path = path_of(stream, value);
    emit("read", |r| {
        r.str("api", api).hex("handle", value as u64).opt("path", path.as_deref());
        if let Some(at) = offset {
            r.num("offset", at);
        }
        r.num("len", len).num("got", got).flag("ok", ok);
        if !ok {
            r.num("err", u64::from(error));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_one_with_spaces() {
        assert!(said(Some("1")) && said(Some(" 1\r\n")));
        assert!(!said(Some("0")) && !said(Some("")) && !said(None) && !said(Some("yes")));
    }

    #[test]
    fn a_line_is_one_json_object_with_escaped_text() {
        let text = line("open", 1.5, 7, |r| {
            r.str("path", "G:\\data\\\"x\".rpf\n").num("offset", 4096).hex("handle", 0x1a4).flag("ok", true);
        });
        assert_eq!(
            text,
            "{\"t\":1.500000,\"ev\":\"open\",\"tid\":7,\"path\":\"G:\\\\data\\\\\\\"x\\\".rpf\\n\",\"offset\":4096,\"handle\":\"0x1a4\",\"ok\":true}\n"
        );
    }

    #[test]
    fn an_overlapped_read_names_its_offset_and_a_plain_one_the_file_pointer() {
        use std::io::{Seek, SeekFrom, Write};
        use std::os::windows::io::AsRawHandle;
        let mut ov = [0u8; 32];
        ov[16..20].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        ov[20..24].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(read_offset(std::ptr::null_mut(), ov.as_ptr().cast()), Some(0x2_1234_5678));
        let path = std::env::temp_dir().join(format!("filetrace-offset-{}.bin", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&[0u8; 100]).unwrap();
        file.seek(SeekFrom::Start(37)).unwrap();
        assert_eq!(read_offset(file.as_raw_handle(), std::ptr::null()), Some(37));
        drop(file);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn handles_and_streams_are_named_apart() {
        remember(false, 0x40, "G:\\a.bin");
        remember(true, 0x40, "G:\\b.bin");
        assert_eq!(path_of(false, 0x40).as_deref(), Some("G:\\a.bin"));
        assert_eq!(path_of(true, 0x40).as_deref(), Some("G:\\b.bin"));
        remember(false, 0x40, "G:\\c.bin");
        assert_eq!(path_of(false, 0x40).as_deref(), Some("G:\\c.bin"));
    }
}
