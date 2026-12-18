//! Discord Rich Presence while a game started by Play runs (2026-12-17).
//!
//! What: an opt-in "Playing" status with the elapsed time, told to a Discord
//! client running on this machine through its local `discord-ipc-N` named
//! pipe. Why: the brief (2026-12-17) asked for it, opt-in only, with no
//! networking. The case: an operator who has registered a Discord
//! application named "Mudskipper" puts its numeric application id in
//! `%LOCALAPPDATA%\mudskipper\discord-app-id.txt` and turns on the
//! `MUD_DISCORD_PRESENCE=1` switch. Without both, nothing happens.
//!
//! Sent, and nothing else: the handshake (protocol version 1 and the
//! application id from that file), then one `SET_ACTIVITY` with the
//! launcher's process id, the fixed details "Playing" and the start time.
//! Discord shows the registered application's name (Mudskipper) itself. No
//! user name, path, game title, machine name or other personal detail is
//! read or sent. Only the ten fixed pipe names below are tried; no socket,
//! no HTTP, no path from settings.
//!
//! Never waits on the main thread: [`playing`] only starts a worker thread
//! and returns a [`Guard`]. The worker never blocks on a read (it only reads
//! what `PeekNamedPipe` says is already there), gives up on a Discord that
//! does not answer the handshake within a few seconds, and tries again later
//! where Discord is absent. Dropping the guard (when Play's game finishes)
//! wakes the worker at once through its channel; the worker clears the
//! status and closes the pipe on its own, and nothing joins it.
//!
//! Sources, credited: the IPC framing (little-endian opcode and length, then
//! JSON), the opcodes, the handshake and the `SET_ACTIVITY` shape follow
//! Discord's public `discord-rpc` library (github.com/discord/discord-rpc,
//! MIT: `src/connection_win.cpp`, `src/rpc_connection.cpp`,
//! `src/serialization.cpp`) and Discord's RPC documentation; written here
//! from that description, no code copied. `PeekNamedPipe` and the
//! `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` flags follow
//! Microsoft's Win32 documentation (`PeekNamedPipe`, `CreateFileW`) and
//! Rust's `std::os::windows::fs::OpenOptionsExt::security_qos_flags`. The
//! switch is read as `update::test_builds` reads `MUD_UPDATE_TEST_BUILDS`.
//! Not from vodka. No new crate and no new `windows-sys` feature:
//! `PeekNamedPipe` is declared here (`raw-dylib`), as `update::seal`
//! declares WinTrust.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The opt-in switch's name (2026-12-17): `MUD_DISCORD_PRESENCE=1` in Extra
/// settings or the environment. Off by default.
pub(super) const SWITCH: &str = "MUD_DISCORD_PRESENCE";

/// The fixed status line (2026-12-17, the brief: fixed "Playing", no title).
const DETAILS: &str = "Playing";

/// Frame opcodes (discord-rpc, `rpc_connection.h`).
const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// How many `discord-ipc-N` pipes are tried (discord-rpc tries 0 to 9).
const PIPES: u8 = 10;
/// `SECURITY_IDENTIFICATION` (winbase.h): the pipe's server may learn who
/// connects but may not act as this user. std adds `SECURITY_SQOS_PRESENT`.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// The id file's largest accepted size, in bytes (a 20-digit id, a byte
/// order mark, a line end and some spaces).
const MAX_ID_FILE: u64 = 64;
/// The largest frame accepted from Discord, and the most kept unread.
const MAX_FRAME: usize = 64 << 10;
const MAX_BUFFER: usize = 2 * MAX_FRAME;

/// How long Discord has to answer the handshake.
const READY_WAIT: Duration = Duration::from_secs(5);
/// How often the pipe is looked at while waiting for that answer.
const POLL: Duration = Duration::from_millis(100);
/// How often an established connection is drained (pings, a close).
const KEEP: Duration = Duration::from_secs(2);
/// How long before trying again where Discord was absent or went away.
const RETRY: Duration = Duration::from_secs(15);

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn PeekNamedPipe(
        pipe: *mut c_void,
        buffer: *mut c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
}

/// Whether the switch is on (2026-12-17). Set by the launcher before Play
/// ([`set_enabled`]); off until then, so nothing is sent by default.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns the presence on or off for later Plays (2026-12-17).
pub(super) fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Release);
}

/// Whether the player asked for the presence: [`SWITCH`] set to `1` in Extra
/// settings or the environment (2026-12-17, read as `update::test_builds`
/// reads its switch). Off by default.
pub(super) fn wanted(c: &super::choices::Choices) -> bool {
    c.settings(false)
        .get(SWITCH)
        .cloned()
        .or_else(|| std::env::var(SWITCH).ok())
        .is_some_and(|v| v.trim() == "1")
}

/// Keeps the presence up while it lives (2026-12-17). Dropping it (when
/// Play's game finishes) wakes the worker, which clears the status and
/// closes the pipe; the drop itself never waits.
#[must_use = "the presence ends when the guard is dropped"]
pub(super) struct Guard {
    /// Never sent on: dropping it is the worker's signal to stop.
    _stop: Sender<()>,
}

/// Starts the presence for a game just started by Play (2026-12-17): `None`
/// where the switch is off or no thread could be started. The id file and
/// the pipe are only touched by the worker thread, never here.
pub(super) fn playing() -> Option<Guard> {
    if !ENABLED.load(Ordering::Acquire) {
        return None;
    }
    let start = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs());
    let (stop, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("presence".into())
        .spawn(move || run(&rx, start))
        .ok()?;
    Some(Guard { _stop: stop })
}

/// How a connection ended.
#[derive(Debug, PartialEq)]
enum End {
    /// The guard was dropped, or Discord refused the application id.
    Stop,
    /// Discord was absent, did not answer, or went away: try again later.
    Retry,
}

/// The worker: the id, then connections until the guard is dropped.
fn run(rx: &Receiver<()>, start: Option<u64>) {
    let Some(id) = app_id_path().and_then(|p| read_app_id(&p)) else {
        return;
    };
    let pid = std::process::id();
    loop {
        if session(rx, &id, pid, start) == End::Stop || wait(rx, RETRY) {
            return;
        }
    }
}

/// Waits up to `d`; `true` where the guard was dropped meanwhile (or, which
/// it never does, sent something).
fn wait(rx: &Receiver<()>, d: Duration) -> bool {
    !matches!(rx.recv_timeout(d), Err(RecvTimeoutError::Timeout))
}

/// One connection: the handshake, Discord's READY, the activity, then kept
/// open (answering pings) until the guard is dropped or Discord goes away.
fn session(rx: &Receiver<()>, id: &str, pid: u32, start: Option<u64>) -> End {
    let Some(mut pipe) = connect() else {
        return End::Retry;
    };
    let mut buffer = Vec::new();
    if send(&mut pipe, OP_HANDSHAKE, &handshake(id)).is_err() {
        return End::Retry;
    }
    let deadline = Instant::now() + READY_WAIT;
    loop {
        match drain(&mut pipe, &mut buffer) {
            Ok(Heard::Ready) => break,
            // A close before READY: the id was refused (discord-rpc's 4000).
            Ok(Heard::Closed) => return End::Stop,
            Ok(Heard::Nothing) => {}
            Err(_) => return End::Retry,
        }
        if Instant::now() >= deadline {
            return End::Retry;
        }
        if wait(rx, POLL) {
            return End::Stop;
        }
    }
    if send(&mut pipe, OP_FRAME, &activity(pid, start, 1)).is_err() {
        return End::Retry;
    }
    loop {
        if wait(rx, KEEP) {
            // Best effort: closing the pipe clears it as well.
            let _ = send(&mut pipe, OP_FRAME, &clear(pid, 2));
            return End::Stop;
        }
        match drain(&mut pipe, &mut buffer) {
            Ok(Heard::Closed) | Err(_) => return End::Retry,
            Ok(_) => {}
        }
    }
}

/// The first `discord-ipc-N` pipe that opens; never waits (a busy or absent
/// pipe fails at once).
fn connect() -> Option<File> {
    (0..PIPES).find_map(|n| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe_name(n))
            .ok()
    })
}

fn pipe_name(n: u8) -> String {
    format!(r"\\.\pipe\discord-ipc-{n}")
}

/// `%LOCALAPPDATA%\mudskipper\discord-app-id.txt`, where `LOCALAPPDATA` is
/// an absolute path.
fn app_id_path() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    base.is_absolute()
        .then(|| base.join("mudskipper").join("discord-app-id.txt"))
}

/// The application id in `path`: a regular file of at most [`MAX_ID_FILE`]
/// bytes holding one id ([`parse_app_id`]).
fn read_app_id(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_ID_FILE + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX_ID_FILE {
        return None;
    }
    parse_app_id(&text)
}

/// A Discord application id: 17 to 20 digits, no leading zero, fitting a
/// `u64` (a Discord snowflake). Surrounding spaces, a line end and a byte
/// order mark are allowed; nothing else.
fn parse_app_id(text: &str) -> Option<String> {
    let id = text.trim_start_matches('\u{feff}').trim();
    let digits = (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
    (digits && !id.starts_with('0') && id.parse::<u64>().is_ok()).then(|| id.to_owned())
}

/// The handshake's JSON (`id` is digits only: nothing to escape).
fn handshake(id: &str) -> String {
    format!(r#"{{"v":1,"client_id":"{id}"}}"#)
}

/// `SET_ACTIVITY`'s JSON: the launcher's process id, "Playing" and, where
/// the clock allows, the start time in seconds. Nothing else.
fn activity(pid: u32, start: Option<u64>, nonce: u64) -> String {
    let timestamps = start
        .map(|s| format!(r#","timestamps":{{"start":{s}}}"#))
        .unwrap_or_default();
    format!(
        r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid},"activity":{{"details":"{DETAILS}"{timestamps}}}}},"nonce":"{nonce}"}}"#
    )
}

/// `SET_ACTIVITY` without an activity: clears the status.
fn clear(pid: u32, nonce: u64) -> String {
    format!(r#"{{"cmd":"SET_ACTIVITY","args":{{"pid":{pid}}},"nonce":"{nonce}"}}"#)
}

/// One frame: opcode and length (little-endian `u32`s), then the JSON.
fn frame(op: u32, json: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + json.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(json.as_bytes());
    out
}

fn send(pipe: &mut File, op: u32, json: &str) -> io::Result<()> {
    pipe.write_all(&frame(op, json))
}

/// The first whole frame in `buffer`, taken out of it: `Ok(None)` where it
/// has not all arrived, an error where it is larger than [`MAX_FRAME`].
fn take_frame(buffer: &mut Vec<u8>) -> io::Result<Option<(u32, Vec<u8>)>> {
    let Some(header) = buffer.get(..8) else {
        return Ok(None);
    };
    let op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    if buffer.len() < 8 + len {
        return Ok(None);
    }
    let body = buffer[8..8 + len].to_vec();
    buffer.drain(..8 + len);
    Ok(Some((op, body)))
}

/// Reads only what is already in the pipe, so never blocks; an error where
/// the pipe is broken or too much is left unread.
fn fill(pipe: &mut File, buffer: &mut Vec<u8>) -> io::Result<()> {
    let mut available = 0u32;
    // SAFETY: the handle is the open pipe `pipe` owns; no buffer is passed
    // (null, size 0), only `available` is written, a live local.
    let ok = unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut available,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let want = (available as usize).min(MAX_BUFFER.saturating_sub(buffer.len()));
    if available > 0 && want == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "too much unread",
        ));
    }
    if want == 0 {
        return Ok(());
    }
    let at = buffer.len();
    buffer.resize(at + want, 0);
    let read = pipe.read(&mut buffer[at..]);
    buffer.truncate(at + *read.as_ref().unwrap_or(&0));
    match read {
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
}

/// What the frames read so far said.
#[derive(Debug, PartialEq)]
enum Heard {
    Nothing,
    Ready,
    Closed,
}

/// Reads what is there and handles every whole frame: answers pings, notes
/// READY and a close.
fn drain(pipe: &mut File, buffer: &mut Vec<u8>) -> io::Result<Heard> {
    fill(pipe, buffer)?;
    let mut heard = Heard::Nothing;
    while let Some((op, body)) = take_frame(buffer)? {
        match op {
            OP_PING => pipe.write_all(&pong(&body))?,
            OP_CLOSE => return Ok(Heard::Closed),
            OP_FRAME if event(&body) == Some("READY") => heard = Heard::Ready,
            _ => {}
        }
    }
    Ok(heard)
}

/// The PONG answering a PING: the same body back (discord-rpc).
fn pong(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&OP_PONG.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// The `"evt"` of a frame's JSON, where it is a plain string; enough to see
/// READY without a JSON reader.
fn event(body: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(body).ok()?;
    let rest = text[text.find(r#""evt""#)? + 5..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    rest.get(..rest.find('"')?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "123456789012345678";

    #[test]
    fn app_id_accepts_a_snowflake() {
        assert_eq!(parse_app_id(ID).as_deref(), Some(ID));
        assert_eq!(
            parse_app_id(&format!("\u{feff} {ID}\r\n")).as_deref(),
            Some(ID)
        );
        assert_eq!(
            parse_app_id("18446744073709551615").as_deref(),
            Some("18446744073709551615")
        );
    }

    #[test]
    fn app_id_refuses_anything_else() {
        for bad in [
            "",
            "   ",
            "1234567890123456",
            "123456789012345678901",
            "18446744073709551616",
            "012345678901234567",
            "12345678901234567a",
            "-12345678901234567",
            "+12345678901234567",
            "123456789 012345678",
            "123456789012345678\n1",
            "１２３４５６７８９０１２３４５６７８",
        ] {
            assert_eq!(parse_app_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn app_id_file_is_read_with_a_size_limit() {
        let dir = std::env::temp_dir();
        let good = dir.join(format!(
            "mudskipper-presence-test-good-{}.txt",
            std::process::id()
        ));
        let large = dir.join(format!(
            "mudskipper-presence-test-large-{}.txt",
            std::process::id()
        ));
        std::fs::write(&good, format!("{ID}\r\n")).unwrap();
        std::fs::write(&large, format!("{ID}{}", " ".repeat(MAX_ID_FILE as usize))).unwrap();
        assert_eq!(read_app_id(&good).as_deref(), Some(ID));
        assert_eq!(read_app_id(&large), None);
        assert_eq!(read_app_id(&dir), None);
        assert_eq!(
            read_app_id(&dir.join("mudskipper-presence-test-absent.txt")),
            None
        );
        let _ = std::fs::remove_file(good);
        let _ = std::fs::remove_file(large);
    }

    #[test]
    fn only_the_fixed_pipes_are_tried() {
        let names: Vec<String> = (0..PIPES).map(pipe_name).collect();
        assert_eq!(
            names.first().map(String::as_str),
            Some(r"\\.\pipe\discord-ipc-0")
        );
        assert_eq!(
            names.last().map(String::as_str),
            Some(r"\\.\pipe\discord-ipc-9")
        );
        assert!(
            names
                .iter()
                .all(|n| n.starts_with(r"\\.\pipe\discord-ipc-") && n.len() == 22)
        );
    }

    #[test]
    fn messages_carry_only_the_fixed_fields() {
        assert_eq!(handshake(ID), r#"{"v":1,"client_id":"123456789012345678"}"#);
        assert_eq!(
            activity(4242, Some(1_800_000_000), 1),
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":4242,"activity":{"details":"Playing","timestamps":{"start":1800000000}}},"nonce":"1"}"#
        );
        assert_eq!(
            activity(7, None, 3),
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":7,"activity":{"details":"Playing"}},"nonce":"3"}"#
        );
        assert_eq!(
            clear(7, 2),
            r#"{"cmd":"SET_ACTIVITY","args":{"pid":7},"nonce":"2"}"#
        );
    }

    #[test]
    fn frames_are_little_endian_opcode_length_body() {
        assert_eq!(frame(OP_FRAME, "{}"), [1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
        assert_eq!(pong(b"{}"), [4, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
    }

    #[test]
    fn frames_are_taken_only_when_whole() {
        let mut buffer = frame(OP_FRAME, r#"{"evt":"READY"}"#);
        buffer.extend(frame(OP_PING, "x"));
        let whole = buffer.clone();
        let mut part = whole[..5].to_vec();
        assert_eq!(take_frame(&mut part).unwrap(), None);
        part = whole[..12].to_vec();
        assert_eq!(take_frame(&mut part).unwrap(), None);
        assert_eq!(part.len(), 12);
        assert_eq!(
            take_frame(&mut buffer).unwrap(),
            Some((OP_FRAME, br#"{"evt":"READY"}"#.to_vec()))
        );
        assert_eq!(
            take_frame(&mut buffer).unwrap(),
            Some((OP_PING, b"x".to_vec()))
        );
        assert_eq!(take_frame(&mut buffer).unwrap(), None);
        assert!(buffer.is_empty());
    }

    #[test]
    fn an_oversized_frame_is_refused() {
        let mut buffer = Vec::new();
        buffer.extend_from_slice(&OP_FRAME.to_le_bytes());
        buffer.extend_from_slice(&(MAX_FRAME as u32 + 1).to_le_bytes());
        assert!(take_frame(&mut buffer).is_err());
    }

    #[test]
    fn ready_is_seen() {
        assert_eq!(
            event(br#"{"cmd":"DISPATCH","data":{},"evt":"READY","nonce":null}"#),
            Some("READY")
        );
        assert_eq!(event(br#"{ "evt" : "ERROR" }"#), Some("ERROR"));
        assert_eq!(event(br#"{"evt":null}"#), None);
        assert_eq!(event(br#"{"cmd":"SET_ACTIVITY"}"#), None);
        assert_eq!(event(b"\xff\xfe"), None);
        assert_eq!(event(br#"{"evt":"READY"#), None);
    }

    #[test]
    fn a_dropped_guard_wakes_the_wait_at_once() {
        let (stop, rx) = mpsc::channel::<()>();
        assert!(!wait(&rx, Duration::from_millis(1)));
        drop(stop);
        let before = Instant::now();
        assert!(wait(&rx, Duration::from_secs(60)));
        assert!(before.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn off_by_default() {
        assert!(!ENABLED.load(Ordering::Acquire));
        assert!(playing().is_none());
    }
}
