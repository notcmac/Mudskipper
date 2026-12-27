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
//! ([`fingerprint`]) and with the form its programs were translated in
//! ([`form_of`]), and later starts with the switch leave it out ([`is_bad`])
//! until either changes. The file's lines are Mudskipper's:
//! `<key> fp=<16 hex> form=<32 hex> <reason>`; a bare `<key> ...` line (added
//! by hand) applies to every fingerprint and every form, and `#` begins a
//! comment.
//!
//! The form (2026-12-27, the next plan's c11): the pipeline key names the
//! programs by the title's containers and the fingerprint the stock
//! translator, so neither tells an off-by-default translator experiment's
//! translation of a program from its stock one. A hang of the AMD driver's
//! compiler on dk-2's form of 5a51 (`CMAC_AMD_ROOT_VIEWS`) was written as
//! `<key> fp=<fp>`, and every later start left the stock 5a51 out too. The
//! form tag is the BLAKE3 of the host code (DXIL) of the pipeline's programs
//! as that run translated them, so a line leaves out only the exact form that
//! crashed or hung: the stock form, and another experiment's, are made.
//!
//! A line with `fp=` but no `form=` (written before the tag) is still honoured
//! for its key and every form, and said loudly at the start: it cannot tell
//! which form hung, and making a form that hangs again holds the world back
//! for good (c11's flight timed out after 16 minutes), where leaving one
//! pipeline out costs its pass. Delete the line to have the pipeline made
//! again.

use std::collections::{HashMap, HashSet};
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

/// The prefix of a line's form tag ([`form_of`], 32 hex digits).
const FORM: &str = "form=";

/// What the lines naming one key leave out.
#[derive(Debug, Default, PartialEq, Eq)]
struct Rule {
    /// Every form: a line by hand, or one written before the form tag.
    any: bool,
    /// Only these forms (32 lowercase hex digits).
    forms: HashSet<String>,
}

/// The file's lines that apply to this fingerprint, by key ([`parse`]), and
/// how many of them the guard wrote without a form (for the start's line).
#[derive(Debug, Default)]
struct Rules {
    keys: HashMap<String, Rule>,
    untagged: usize,
}

impl Rules {
    /// How the pipeline `key` in the form `form` gives (asked only when a
    /// line names the key with a form) is left out, if it is.
    fn skips(&self, key: &str, form: impl FnOnce() -> String) -> Option<Skip> {
        let rule = self.keys.get(key)?;
        if rule.any {
            return Some(Skip::AnyForm);
        }
        rule.forms.contains(&form()).then_some(Skip::Form)
    }

    /// How lines name `key`, before its form is known: `AnyForm` left out
    /// whatever its form, `Form` left out in some forms (only then is the
    /// pipeline's form needed, [`Rules::skips`]), `None` not named.
    fn listed(&self, key: &str) -> Option<Skip> {
        let rule = self.keys.get(key)?;
        if rule.any {
            Some(Skip::AnyForm)
        } else {
            (!rule.forms.is_empty()).then_some(Skip::Form)
        }
    }

    /// Adds `key` in `form` (every form with `None`); whether it was new.
    fn insert(&mut self, key: &str, form: Option<&str>) -> bool {
        let rule = self.keys.entry(key.to_owned()).or_default();
        if rule.any {
            return false;
        }
        match form {
            None => {
                rule.any = true;
                true
            }
            Some(form) => rule.forms.insert(form.to_ascii_lowercase()),
        }
    }

    fn len(&self) -> usize {
        self.keys.values().map(|r| usize::from(r.any) + r.forms.len()).sum()
    }
}

/// The lines of `text` (the file's) that apply to `fingerprint`.
fn parse(text: &str, fingerprint: &str) -> Rules {
    let mut rules = Rules::default();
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
        let fp = parts.next().and_then(|p| p.strip_prefix("fp=")).filter(|fp| is_hex(fp, 16));
        if fp.is_some_and(|fp| fp != fingerprint) {
            continue;
        }
        // (A form only after a fingerprint: a line by hand names neither.)
        let form = fp.and(parts.next()).and_then(|p| p.strip_prefix(FORM)).filter(|f| is_hex(f, 32));
        if fp.is_some() && form.is_none() {
            rules.untagged += 1;
        }
        rules.insert(key, form);
    }
    rules
}

/// A line of the file.
fn entry(key: &str, fingerprint: &str, form: Option<&str>, reason: &str) -> String {
    match form {
        Some(form) => format!("{key} fp={fingerprint} {FORM}{form} {reason}"),
        None => format!("{key} fp={fingerprint} {reason}"),
    }
}

/// The form tag of a pipeline's programs: the first 16 bytes (32 hex digits)
/// of the BLAKE3 of each stage's name and host code (`None`: not translated),
/// in the pipeline's order.
pub(super) fn form_of<'a>(stages: impl IntoIterator<Item = (&'a str, Option<&'a [u8]>)>) -> String {
    let mut h = blake3::Hasher::new();
    for (stage, code) in stages {
        h.update(&(stage.len() as u64).to_le_bytes());
        h.update(stage.as_bytes());
        match code {
            Some(code) => {
                h.update(&[1]);
                h.update(&(code.len() as u64).to_le_bytes());
                h.update(code);
            }
            None => {
                h.update(&[0]);
            }
        }
    }
    h.finalize().to_hex()[..32].to_owned()
}

/// The lines left out this run, read from the file on first use.
static BAD: Mutex<Option<Rules>> = Mutex::new(None);
/// Pipelines not made for being in the file (for the log).
static SKIPPED: AtomicU64 = AtomicU64::new(0);

fn bad<R>(f: impl FnOnce(&mut Rules) -> R) -> R {
    let mut rules = BAD.lock().unwrap_or_else(|e| e.into_inner());
    let rules = rules.get_or_insert_with(|| {
        let text = super::blobs::dir().and_then(|d| std::fs::read_to_string(d.join(BAD_FILE)).ok()).unwrap_or_default();
        let rules = parse(&text, fingerprint());
        if rules.len() != 0 {
            tracing::info!(
                count = rules.len(),
                "pipelines: those the driver's compiler crashed or hung on before are left out, each only in the form \
                 it crashed or hung in (CMAC_COMPILER_GUARD, {BAD_FILE})"
            );
        }
        if rules.untagged != 0 {
            tracing::warn!(
                lines = rules.untagged,
                "pipelines: lines of {BAD_FILE} written before the form tag leave out EVERY form of their pipeline, the \
                 stock one too, as they cannot tell which form crashed or hung; delete such a line to have its pipeline \
                 made again (CMAC_COMPILER_GUARD)"
            );
        }
        rules
    });
    f(rules)
}

/// How a pipeline was found in the file ([`is_bad`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// By a line with its own form.
    Form,
    /// By a line naming no form (by hand, or written before the form tag).
    AnyForm,
}

/// Whether, and how, the pipeline `key` is to be left out: the driver's
/// compiler crashed or hung on it in the form `form` gives (asked only when a
/// line names the key with a form), in an earlier run with this translator
/// and driver.
pub(super) fn is_bad(key: &str, form: impl FnOnce() -> String) -> Option<Skip> {
    if !on() {
        return None;
    }
    // (One look under the lock for the many pipelines no line names; the form
    // is made outside it, as it may translate the programs.)
    let skip = match bad(|rules| rules.listed(key)) {
        Some(Skip::Form) => {
            let form = form();
            bad(|rules| rules.skips(key, || form))
        }
        skip => skip,
    }?;
    SKIPPED.fetch_add(1, Ordering::Relaxed);
    Some(skip)
}

/// The driver's compiler crashed or hung (`reason`) on the pipeline `key` in
/// the form `form` (every form with `None`): into the file, once. Whether it
/// was new.
pub(super) fn note(key: &str, form: Option<&str>, reason: &str) -> bool {
    if !bad(|rules| rules.insert(key, form)) {
        return false;
    }
    let Some(dir) = super::blobs::dir() else {
        return true;
    };
    use std::io::Write;
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(BAD_FILE));
    match file {
        Ok(mut f) => {
            let _ = writeln!(f, "{}", entry(key, fingerprint(), form, reason));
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

    const FP: &str = "0123456789abcdef";

    fn keys(rules: &Rules) -> HashSet<&str> {
        rules.keys.keys().map(String::as_str).collect()
    }

    #[test]
    fn a_line_applies_to_its_own_fingerprint_and_a_bare_one_to_all() {
        let text = format!(
            "# comment\n\n{}\nk2 fp=fedcba9876543210 older driver\nk3 added by hand\nk4\n",
            entry("k1", FP, None, "crashed")
        );
        let rules = parse(&text, FP);
        assert_eq!(keys(&rules), HashSet::from(["k1", "k3", "k4"]), "k2: another fingerprint");
        for k in ["k1", "k3", "k4"] {
            assert_eq!(rules.skips(k, || unreachable!("no form asked of a line naming none")), Some(Skip::AnyForm));
        }
        assert_eq!(rules.skips("k2", String::new), None);
        assert_eq!(keys(&parse("\u{feff}k1 by hand\r\nk5\r\n", FP)), HashSet::from(["k1", "k5"]));
        assert!(parse("\u{feff}# comment\n", FP).keys.is_empty());
    }

    /// c11 (2026-12-27): dk-2's form of 5a51 hung the compiler; the stock form, and another
    /// experiment's, must still be made, and the hung form still be left out.
    #[test]
    fn only_the_form_that_hung_is_left_out() {
        let key = "4539ab0edf093fa25d31d5d196fdd065";
        let stock: &[u8] = b"DXBC stock 5a51";
        let dk2: &[u8] = b"DXBC dk-2 5a51 root views";
        let other: &[u8] = b"DXBC another experiment";
        let hung = form_of([("compute", Some(dk2))]);
        let rules = parse(&format!("{}\n", entry(key, FP, Some(&hung), "hung the compiler for 124 s: [compute 5a51983c7d66607b]")), FP);
        assert_eq!(rules.untagged, 0);
        assert_eq!(rules.listed(key), Some(Skip::Form));
        assert_eq!(rules.skips(key, || form_of([("compute", Some(stock))])), None, "the stock form is made");
        assert_eq!(rules.skips(key, || form_of([("compute", Some(other))])), None, "another experiment's form is made");
        assert_eq!(rules.skips(key, || form_of([("compute", Some(dk2))])), Some(Skip::Form), "the hung form is left out");
        assert_eq!(rules.skips("another key", || hung.clone()), None);
        assert_eq!(rules.listed("another key"), None);
        // Another fingerprint (translator or driver) still lets it be made again.
        assert!(parse(&entry(key, "fedcba9876543210", Some(&hung), "hung"), FP).keys.is_empty());
        // The form tag tells the stages, their code and an untranslated stage apart.
        assert_ne!(form_of([("compute", Some(stock))]), form_of([("pixel", Some(stock))]));
        assert_ne!(form_of([("vertex", Some(stock)), ("pixel", None)]), form_of([("vertex", Some(stock))]));
        let code = |s: &'static str| Some(s.as_bytes());
        assert_ne!(form_of([("vertex", code("ab")), ("pixel", code("c"))]), form_of([("vertex", code("a")), ("pixel", code("bc"))]));
        assert_eq!(hung.len(), 32);
    }

    /// A line the guard wrote before the form tag (`<key> fp=<fp> <reason>`) still leaves out its key
    /// in every form, and is counted for the start's warning; a form tag of an upper-case hand edit
    /// still matches; a malformed form tag counts as none.
    #[test]
    fn old_format_lines_leave_out_every_form_and_are_counted() {
        let key = "4539ab0edf093fa25d31d5d196fdd065";
        let old = format!("{key} fp={FP} hung the compiler for 124 s: [compute 5a51983c7d66607b]\n");
        let rules = parse(&old, FP);
        assert_eq!(rules.untagged, 1);
        assert_eq!(rules.listed(key), Some(Skip::AnyForm));
        assert_eq!(rules.skips(key, || unreachable!()), Some(Skip::AnyForm));
        // A hand-written bare line is no guard line: not counted.
        assert_eq!(parse(&format!("{key} by hand\n"), FP).untagged, 0);
        // An old line beside a tagged one: the old one wins, every form is left out.
        let form = form_of([("compute", Some(b"x".as_slice()))]);
        let both = parse(&format!("{}\n{old}", entry(key, FP, Some(&form), "hung")), FP);
        assert_eq!(both.skips(key, || unreachable!()), Some(Skip::AnyForm));
        let upper = parse(&entry(key, FP, Some(&form.to_ascii_uppercase()), "by hand"), FP);
        assert_eq!(upper.skips(key, || form.clone()), Some(Skip::Form));
        let short = parse(&format!("{key} fp={FP} form=abc hung\n"), FP);
        assert_eq!((short.untagged, short.listed(key)), (1, Some(Skip::AnyForm)));
    }

    #[test]
    fn a_form_once_noted_is_new_only_once() {
        let mut rules = Rules::default();
        assert!(rules.insert("k", Some("00112233445566778899aabbccddeeff")));
        assert!(!rules.insert("k", Some("00112233445566778899aabbccddeeff")));
        assert!(rules.insert("k", Some("ffeeddccbbaa99887766554433221100")));
        assert_eq!(rules.len(), 2);
        assert!(rules.insert("k", None));
        assert!(!rules.insert("k", Some("0123456789abcdef0123456789abcdef")), "every form is out already");
    }
}
