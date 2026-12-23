//! The host driver's compiler crashing or hanging on a pipeline, caught and
//! remembered (`CMAC_COMPILER_GUARD=1`, read once; off by default). Ported
//! from Mudskipper (`mudskipper-gpu` `pipeline/make.rs` `guard_start`,
//! `pipeline/known.rs` `parse_bad_keys`, GPL-3.0-or-later), engine
//! exchange §4.4.
//!
//! Without it a compile that crashes the driver ends the run, at the
//! loading screen of every start, and one that hangs (the `191ecaed`
//! compile that held NVIDIA's compiler while the commit reached 87 GB) is
//! only named in the log ([`super::make`] `watch_slow`), to be left out by
//! hand (`CMAC_LEAVE_OUT`).
//!
//! With it:
//! - **Crashes:** a vectored handler takes an access of the first 64 KiB
//!   (a null pointer's, which is how the drivers' compilers have crashed)
//!   on a worker inside a host compile ([`Compile`]). It notes the worker,
//!   signals, and leaves that worker asleep for good: no allocation, no
//!   lock, no file there, as the crash may have been under any of them.
//!   The watch thread then has the pipeline left out and the worker
//!   replaced (`super::make` `lost`). Title threads that make a pipeline
//!   themselves are not covered: theirs is not ours to put to sleep.
//! - **Hangs:** a compile on a worker for [`hang_limit`] (120 s,
//!   `CMAC_COMPILER_GUARD_S`) is noted ([`note`]); it cannot be stopped,
//!   and the run goes on as before.
//!
//! Either way the pipeline's key goes into `warm-bad.txt` beside the
//! pipeline blobs, tagged with the translator and the driver
//! ([`fingerprint`]), and later starts with the switch leave it out
//! ([`is_bad`]) until either changes. The file's lines are Mudskipper's:
//! `<key> fp=<16 hex> <reason>`; a bare `<key> ...` line (added by hand)
//! applies to every fingerprint, and `#` begins a comment.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The file of the pipelines left out, in `super::blobs::dir()`.
const BAD_FILE: &str = "warm-bad.txt";

/// Worker slots the handler can tell apart (workers are at most 32).
pub(super) const SLOTS: usize = 64;

/// Whether the guard runs (`CMAC_COMPILER_GUARD=1`; Mudskipper(1) had it on
/// unless `0`, off unless set since the 2026-12-06 evening merge, plan rule
/// 1: on by default only after an A/B).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        // On by default again, as in the previous build (Mudskipper(1)), at the user's word: keep the previous build's switch settings on both engines (2026-12-07).
        let on = std::env::var_os("CMAC_COMPILER_GUARD").is_none_or(|v| v != "0");
        if on {
            tracing::info!(
                hang_s = hang_limit().as_secs(),
                "pipelines: the driver's compiler crashing or hanging is caught and remembered (CMAC_COMPILER_GUARD)"
            );
        }
        on
    })
}

/// How long a worker's compile runs before it is taken as hung
/// (`CMAC_COMPILER_GUARD_S`, 10 or more; 120 s).
pub(super) fn hang_limit() -> std::time::Duration {
    static S: OnceLock<u64> = OnceLock::new();
    let s = *S.get_or_init(|| {
        std::env::var("CMAC_COMPILER_GUARD_S").ok().and_then(|v| v.trim().parse::<u64>().ok()).map_or(120, |s| s.max(10))
    });
    std::time::Duration::from_secs(s)
}

/// What the compiles depend on besides the title's shaders: the translator
/// (its sources and version) and the driver (its user-mode version).
fn fingerprint() -> &'static str {
    static FP: OnceLock<String> = OnceLock::new();
    FP.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        for source in cmac_shader::sources() {
            // (2026-12-22: without the Beer RR siblings' lines, so what is remembered stays
            // remembered: they change no stock translation.)
            let source = cmac_shader::stock_of(source);
            h.update(&(source.len() as u64).to_le_bytes());
            h.update(source.as_bytes());
        }
        h.update(env!("CARGO_PKG_VERSION").as_bytes());
        let driver = crate::host::host().and_then(|host| host.adapter()).map_or(0, |a| {
            use windows::Win32::Graphics::Dxgi::IDXGIDevice;
            use windows::core::Interface;
            // SAFETY: a plain query.
            unsafe { a.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0)
        });
        h.update(&driver.to_le_bytes());
        h.finalize().to_hex()[..16].to_owned()
    })
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The keys of `text` (the file's lines) that apply to `fingerprint`.
fn parse(text: &str, fingerprint: &str) -> HashSet<String> {
    let mut keys = HashSet::new();
    // The file is meant to be edited by hand too: an editor's UTF-8
    // signature is no part of the first key (vodka v0.9.0 4a770ce's fault).
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        if let Some(fp) = parts.next().and_then(|p| p.strip_prefix("fp="))
            && is_hex(fp, 16)
            && fp != fingerprint
        {
            continue;
        }
        keys.insert(key.to_owned());
    }
    keys
}

/// A line of the file.
fn entry(key: &str, fingerprint: &str, reason: &str) -> String {
    format!("{key} fp={fingerprint} {reason}")
}

/// The keys left out this run, read from the file on first use.
static BAD: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Pipelines not made for being in the file (for the log).
static SKIPPED: AtomicU64 = AtomicU64::new(0);

fn bad<R>(f: impl FnOnce(&mut HashSet<String>) -> R) -> R {
    let mut keys = BAD.lock().unwrap_or_else(|e| e.into_inner());
    let keys = keys.get_or_insert_with(|| {
        let text = super::blobs::dir().and_then(|d| std::fs::read_to_string(d.join(BAD_FILE)).ok()).unwrap_or_default();
        let keys = parse(&text, fingerprint());
        if !keys.is_empty() {
            tracing::info!(count = keys.len(), "pipelines: those the driver's compiler crashed or hung on before are left out (CMAC_COMPILER_GUARD, {BAD_FILE})");
        }
        keys
    });
    f(keys)
}

/// Whether the pipeline `key` is to be left out: the driver's compiler
/// crashed or hung on it in an earlier run with this translator and driver.
pub(super) fn is_bad(key: &str) -> bool {
    if !on() || !bad(|keys| keys.contains(key)) {
        return false;
    }
    SKIPPED.fetch_add(1, Ordering::Relaxed);
    true
}

/// The driver's compiler crashed or hung (`reason`) on the pipeline `key`:
/// into the file, once. Whether it was new.
pub(super) fn note(key: &str, reason: &str) -> bool {
    if bad(|keys| !keys.insert(key.to_owned())) {
        return false;
    }
    let Some(dir) = super::blobs::dir() else {
        return true;
    };
    use std::io::Write;
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(BAD_FILE));
    match file {
        Ok(mut f) => {
            let _ = writeln!(f, "{}", entry(key, fingerprint(), reason));
        }
        Err(e) => tracing::warn!(error = %e, "pipelines: {BAD_FILE} not written (CMAC_COMPILER_GUARD)"),
    }
    true
}

/// Per worker slot: its compile crashed (set by the handler), and where.
static CRASHED: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];
static FAULT_ADDRESS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static FAULT_RIP: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// The event the handler signals (a Win32 handle; 0 until started).
static EVENT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// This worker's slot (`usize::MAX`: not a worker).
    static SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
    /// Whether this thread is inside a host compile now.
    static COMPILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// This thread is the worker at `slot`.
pub(super) fn worker(slot: usize) {
    SLOT.set(slot);
}

/// A host compile on this thread, marked while it lasts (on a worker, with
/// the guard on).
pub(super) struct Compile(bool);

impl Compile {
    pub(super) fn begin() -> Compile {
        let marked = EVENT.load(Ordering::Relaxed) != 0 && SLOT.get() < SLOTS && !COMPILING.replace(true);
        Compile(marked)
    }
}

impl Drop for Compile {
    fn drop(&mut self) {
        if self.0 {
            COMPILING.set(false);
        }
    }
}

/// Installs the handler and starts the watch thread, which calls `lost`
/// with a worker's slot when the compiler crashed under it.
pub(super) fn start(lost: fn(usize, u64, u64)) {
    use windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler;
    use windows_sys::Win32::System::Threading::CreateEventW;
    static ONCE: std::sync::Once = std::sync::Once::new();
    if !on() {
        return;
    }
    ONCE.call_once(|| {
        // SAFETY: an unnamed auto-reset event, no security attributes.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            tracing::warn!("pipelines: no event for the driver's compiler crashes, they are not caught (CMAC_COMPILER_GUARD)");
            return;
        }
        let spawned = std::thread::Builder::new().name("cmac-pipelines-guard".into()).spawn(move || watch(lost));
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "pipelines: no thread for the driver's compiler crashes, they are not caught (CMAC_COMPILER_GUARD)");
            return;
        }
        // SAFETY: a handler that lives as long as the process.
        unsafe { AddVectoredExceptionHandler(1, Some(crashed)) };
        EVENT.store(event as usize, Ordering::Release);
    });
}

/// The handler: a worker inside a compile read or wrote one of the first
/// pages ([`start`]).
unsafe extern "system" fn crashed(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    use windows_sys::Win32::System::Threading::{SetEvent, Sleep};
    const ACCESS_VIOLATION: i32 = 0xc000_0005_u32 as i32;
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: the system passes a live record.
    let record = unsafe { &*(*info).ExceptionRecord };
    if record.ExceptionCode != ACCESS_VIOLATION || record.NumberParameters < 2 || record.ExceptionInformation[1] >= 0x10000 {
        return CONTINUE_SEARCH;
    }
    if !COMPILING.try_with(|c| c.get()).unwrap_or(false) {
        return CONTINUE_SEARCH;
    }
    let slot = SLOT.try_with(|s| s.get()).unwrap_or(usize::MAX);
    if slot >= SLOTS {
        return CONTINUE_SEARCH;
    }
    let _ = COMPILING.try_with(|c| c.set(false));
    FAULT_ADDRESS[slot].store(record.ExceptionInformation[1] as u64, Ordering::Relaxed);
    #[cfg(target_arch = "x86_64")]
    // SAFETY: the system passes a live context.
    FAULT_RIP[slot].store(unsafe { (*(*info).ContextRecord).Rip }, Ordering::Relaxed);
    CRASHED[slot].store(true, Ordering::Release);
    // SAFETY: the event lives as long as the process (set before the
    // handler was added).
    unsafe { SetEvent(EVENT.load(Ordering::Acquire) as windows_sys::Win32::Foundation::HANDLE) };
    loop {
        // SAFETY: a plain sleep.
        unsafe { Sleep(u32::MAX - 1) };
    }
}

/// The watch thread ([`start`]).
fn watch(lost: fn(usize, u64, u64)) {
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    // (The event is stored after this thread starts.)
    let event = loop {
        let event = EVENT.load(Ordering::Acquire);
        if event != 0 {
            break event;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    loop {
        // SAFETY: the event lives as long as the process.
        unsafe { WaitForSingleObject(event as windows_sys::Win32::Foundation::HANDLE, INFINITE) };
        for slot in 0..SLOTS {
            if CRASHED[slot].swap(false, Ordering::AcqRel) {
                lost(slot, FAULT_RIP[slot].load(Ordering::Relaxed), FAULT_ADDRESS[slot].load(Ordering::Relaxed));
            }
        }
    }
}

/// Pipelines left out for being in the file (for the drained line).
pub(super) fn skipped() -> u64 {
    SKIPPED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_applies_to_its_own_fingerprint_and_a_bare_one_to_all() {
        let fp = "0123456789abcdef";
        let text = format!(
            "# comment\n\n{}\nk2 fp=fedcba9876543210 older driver\nk3 added by hand\nk4\n",
            entry("k1", fp, "crashed")
        );
        let keys = parse(&text, fp);
        assert!(keys.contains("k1"));
        assert!(!keys.contains("k2"), "another fingerprint");
        assert!(keys.contains("k3"));
        assert!(keys.contains("k4"));
        assert_eq!(keys.len(), 3);
        assert_eq!(parse(&format!("\u{feff}k1 by hand\r\nk5\r\n"), fp), HashSet::from(["k1".to_owned(), "k5".to_owned()]));
        assert!(parse("\u{feff}# comment\n", fp).is_empty());
    }
}
