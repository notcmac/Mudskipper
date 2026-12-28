//! A crash of the host driver's shader compiler inside a `Create*PipelineState` call, caught
//! (`CMAC_COMPILER_SEH`): that one pipeline fails to be made (`E_FAIL`, as when the driver turns a
//! pipeline down, so its draws are skipped), the log and the black box name it, and the run goes
//! on instead of the process ending.
//!
//! Switch: `1`/`on`/`true`/`yes` on with any card, `0`/`off`/`false`/`no` off; unset (or any other
//! word) on with an AMD card and off with any other, so another card's creations run exactly as
//! they would with no guard. Read once, at the first creation (the host device is made by then).
//!
//! How: Rust cannot catch a Windows structured exception, so the creation runs inside a small C
//! frame (`seh_frame.c`, MSVC `__try`/`__except`). Its filter takes only what a crashing compiler
//! raises: an access violation, an in-page error, an illegal or privileged instruction, an integer
//! divide by zero, an array bounds fault, a misaligned access, and a C++ exception the driver let
//! escape. Everything else (a Rust panic of our own code included) searches on past it as if the
//! frame were not there.
//!
//! Beside `super::guard` (`CMAC_COMPILER_GUARD`): that one is a vectored handler, asked before any
//! frame, which puts a worker that faults on a null pointer inside a compile to sleep; such a fault
//! never reaches this frame. This one takes the rest: other addresses, other kinds, and a title
//! thread that makes a pipeline itself.
//!
//! Black box: each caught fault is a `compiler_fault` event (917): `aux` what the access was (0 none,
//! 1 read, 2 write, 9 execute), the text the pipeline's name, the note its kind, mode, module and
//! shaders; and meta `compiler_seh` (`on`/`off` and why) and `compiler_seh.caught` (faults so far).
//!
//! Written for this tree on 2026-12-28 (replacing the 2026-12-10 port), from Microsoft's
//! documentation of structured exception handling.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use mudskipper_blackbox as bb;

/// The switch's name.
const SWITCH: &str = "CMAC_COMPILER_SEH";

/// The black box's `compiler_fault` event code ([`bb::EventKind::CompilerFault`]).
const EVENT: bb::EventKind = bb::EventKind::CompilerFault;

/// What the C frame tells of a fault it took (`cmac_seh_fault` in `seh_frame.c`, field by field).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Fault {
    /// The exception code (`EXCEPTION_RECORD::ExceptionCode`).
    code: u32,
    /// 1 when the two access words below are filled (an access violation or an in-page error).
    has_access: u32,
    /// The instruction that faulted (`ExceptionAddress`).
    at: u64,
    /// 0 a read, 1 a write, 8 an execution (`ExceptionInformation[0]`).
    access_kind: u64,
    /// The address the access tried (`ExceptionInformation[1]`).
    access_address: u64,
}

type Body = unsafe extern "C-unwind" fn(*mut c_void);
type IsPanic = extern "C" fn() -> i32;

// `C-unwind`: an exception the filter passes on (a Rust panic) unwinds through the C frame.
unsafe extern "C-unwind" {
    /// Runs `body(arg)` in the SEH frame: 0 when it returned, 1 when a fault of a taken kind was
    /// raised under it (`out` then filled, and the frames below unwound).
    fn cmac_seh_run(body: Body, arg: *mut c_void, is_panic: Option<IsPanic>, out: *mut Fault) -> i32;
}

/// Asked by the C filter of a C++-coded exception: 1 when it is this thread's own Rust panic (the
/// panic count is raised before the exception is), which must go on to where it would have gone.
extern "C" fn rust_panicking() -> i32 {
    i32::from(std::thread::panicking())
}

/// Faults caught in this run.
static CAUGHT: AtomicU64 = AtomicU64::new(0);

/// Whether a value of the switch turns it on, on a card that is AMD's (`amd`) or not. Pure.
fn switch(value: Option<&str>, amd: bool) -> bool {
    let word = value.map(|v| v.trim().to_ascii_lowercase()).unwrap_or_default();
    match word.as_str() {
        "1" | "on" | "true" | "yes" => true,
        "0" | "off" | "false" | "no" => false,
        _ => amd,
    }
}

/// Whether creations run in the frame (the switch, read once with the card).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var(SWITCH).ok();
        let amd = crate::amd_speed::amd();
        let on = switch(value.as_deref(), amd);
        let why = if value.as_deref().is_some_and(|v| !v.trim().is_empty()) { "set" } else { "card default" };
        tracing::info!(on, amd, "{SWITCH}: driver compiler faults in pipeline creations {} ({why})", if on { "caught" } else { "not caught" });
        bb::set_meta("compiler_seh", &format!("{} ({why}, amd={amd})", if on { "on" } else { "off" }));
        on
    })
}

/// `create` (a host `Create*PipelineState` of the pipeline `name`, a `kind` pipeline whose shaders
/// `shaders` names, `mode` "load" from its blob or "make" anew), with a crash of the driver's
/// compiler in it caught where [`on`]: then `E_FAIL`, a log line and a black box event. Off, it is
/// `create()` and nothing else.
pub(super) fn guarded<T>(
    name: &str,
    kind: &str,
    mode: &str,
    shaders: impl FnOnce() -> String,
    create: impl FnOnce() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    guard(on(), name, kind, mode, shaders, create)
}

/// [`guarded`] with the switch given (for the tests).
fn guard<T>(
    on: bool,
    name: &str,
    kind: &str,
    mode: &str,
    shaders: impl FnOnce() -> String,
    create: impl FnOnce() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    if !on {
        return create();
    }
    match run(create) {
        Ok(made) => made,
        Err(fault) => {
            note(name, kind, mode, &shaders(), &fault);
            Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
        }
    }
}

/// Runs `f` in the C frame: its value, or the fault taken under it.
fn run<F: FnOnce() -> R, R>(f: F) -> Result<R, Fault> {
    struct Slot<F, R> {
        f: Option<F>,
        out: Option<R>,
    }
    unsafe extern "C-unwind" fn body<F: FnOnce() -> R, R>(arg: *mut c_void) {
        // SAFETY: `arg` is the `Slot` on `run`'s stack, alive and not otherwise borrowed for the
        // whole of the C call that passes it here.
        let slot = unsafe { &mut *arg.cast::<Slot<F, R>>() };
        if let Some(f) = slot.f.take() {
            slot.out = Some(f());
        }
    }
    let mut slot = Slot { f: Some(f), out: None };
    let mut fault = Fault::default();
    // SAFETY: `body::<F, R>` matches the `Slot` passed; `fault` is a valid `cmac_seh_fault` for the
    // call; `rust_panicking` cannot unwind.
    let taken = unsafe { cmac_seh_run(body::<F, R>, (&raw mut slot).cast(), Some(rust_panicking), &raw mut fault) };
    match (taken, slot.out.take()) {
        (0, Some(out)) => Ok(out),
        _ => Err(fault),
    }
}

/// The exception code's name, for the log.
fn code_name(code: u32) -> &'static str {
    match code {
        0xC000_0005 => "access violation",
        0xC000_0006 => "in-page error",
        0xC000_001D => "illegal instruction",
        0xC000_0096 => "privileged instruction",
        0xC000_0094 => "integer divide by zero",
        0xC000_008C => "array bounds exceeded",
        0x8000_0002 => "misaligned access",
        0xE06D_7363 => "C++ exception",
        _ => "fault",
    }
}

/// What an access fault tried (" (read 0x8)"), empty for a fault of another kind.
fn access_text(fault: &Fault) -> String {
    if fault.has_access == 0 {
        return String::new();
    }
    let what = match fault.access_kind {
        0 => "read",
        1 => "write",
        8 => "execute",
        _ => "access",
    };
    format!(" ({what} {:#x})", fault.access_address)
}

/// The black box's `aux` for an access: 0 none, else its kind + 1.
fn access_aux(fault: &Fault) -> u16 {
    if fault.has_access == 0 { 0 } else { u16::try_from(fault.access_kind.saturating_add(1)).unwrap_or(u16::MAX) }
}

/// The module that holds `address` (its file name) and the offset in it, if any does.
fn module_of(address: u64) -> Option<(String, u64)> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    // SAFETY: looks up the module containing `address` without taking a reference on it; `module`
    // is written on success only.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as usize as *const u16,
            &mut module,
        )
    };
    if found == 0 || module.is_null() {
        return None;
    }
    let mut buf = [0u16; 520];
    // SAFETY: a module handle just returned and a buffer of the length given.
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let path = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let file = path.rsplit(['\\', '/']).next().unwrap_or("").to_owned();
    let file = if file.is_empty() { "?".to_owned() } else { file };
    Some((file, address.wrapping_sub(module as usize as u64)))
}

/// `address` as `module+0xoffset`, or the bare address outside every module.
fn place(address: u64) -> String {
    match module_of(address) {
        Some((module, offset)) => format!("{module}+{offset:#x}"),
        None => format!("{address:#x}"),
    }
}

/// The caught fault into the log and the black box.
fn note(name: &str, kind: &str, mode: &str, shaders: &str, fault: &Fault) {
    let caught = CAUGHT.fetch_add(1, Relaxed) + 1;
    let at = place(fault.at);
    let access = access_text(fault);
    tracing::error!(
        pipeline = name,
        kind,
        mode,
        code = format_args!("{:#010x}", fault.code),
        caught,
        "{SWITCH}: the driver's compiler crashed making pipeline {name} ({kind}, {mode}): {} {:#010x} at {at}{access}; \
         that pipeline is left out and the run goes on. Shaders: {shaders}",
        code_name(fault.code),
        fault.code,
    );
    let offset = module_of(fault.at).map_or(fault.at, |(_, o)| o);
    let note = format!("{kind} {mode} at {at}{access}; shaders: {shaders}");
    bb::event_raw(
        EVENT as u16,
        access_aux(fault),
        bb::intern(name),
        [u64::from(fault.code), offset, fault.access_address, caught],
        Some(&note),
    );
    bb::set_meta("compiler_seh.caught", &caught.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seh_switch_words_then_the_card() {
        for amd in [false, true] {
            for v in ["1", "on", " ON ", "true", "Yes"] {
                assert!(switch(Some(v), amd), "{v:?}");
            }
            for v in ["0", "off", "FALSE", " no "] {
                assert!(!switch(Some(v), amd), "{v:?}");
            }
            for v in [None, Some(""), Some("  "), Some("amd"), Some("2")] {
                assert_eq!(switch(v, amd), amd, "{v:?}");
            }
        }
    }

    #[test]
    fn seh_a_returning_body_gives_its_value() {
        assert_eq!(run(|| 5u8), Ok(5));
        assert_eq!(run(|| String::from("kept")), Ok(String::from("kept")));
        assert_eq!(guard(true, "p", "compute", "make", String::new, || Ok::<_, windows::core::Error>(9)).ok(), Some(9));
    }

    #[test]
    fn seh_off_is_the_bare_call() {
        let e = guard::<u8>(false, "p", "graphics", "load", || unreachable!(), || Err(windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG)));
        assert_eq!(e.unwrap_err().code(), windows::Win32::Foundation::E_INVALIDARG);
    }

    #[inline(never)]
    fn touch(at: *mut u32, write: bool) -> u32 {
        // SAFETY: none: the tests fault on purpose.
        unsafe {
            if write {
                std::ptr::write_volatile(at, 1);
                0
            } else {
                std::ptr::read_volatile(at)
            }
        }
    }

    #[cfg(target_env = "msvc")]
    #[test]
    fn seh_a_null_read_and_write_are_taken() {
        let read = run(|| touch(std::hint::black_box(16usize as *mut u32), false)).unwrap_err();
        assert_eq!(read.code, 0xC000_0005);
        assert_eq!((read.has_access, read.access_kind, read.access_address), (1, 0, 16));
        assert_ne!(read.at, 0);
        assert_eq!(access_text(&read), " (read 0x10)");
        assert_eq!(access_aux(&read), 1);
        // The faulting instruction lies in this test binary.
        assert!(place(read.at).contains("+0x"), "{}", place(read.at));
        let write = run(|| touch(std::hint::black_box(32usize as *mut u32), true)).unwrap_err();
        assert_eq!((write.access_kind, write.access_address), (1, 32));
        assert_eq!(access_aux(&write), 2);
        // The frame works again afterwards.
        assert_eq!(run(|| 3u8), Ok(3));
    }

    #[cfg(target_env = "msvc")]
    #[test]
    fn seh_a_guarded_creation_that_crashes_fails_with_e_fail() {
        let r = guard::<u32>(true, "test-pipeline", "compute", "make", || "cs test".into(), || {
            Ok(touch(std::hint::black_box(8usize as *mut u32), false))
        });
        assert_eq!(r.unwrap_err().code(), windows::Win32::Foundation::E_FAIL);
        assert!(CAUGHT.load(Relaxed) >= 1);
    }

    #[cfg(target_env = "msvc")]
    #[test]
    fn seh_divide_and_illegal_instruction_are_taken() {
        let div = run(|| {
            // SAFETY: none: raises the processor's divide fault on purpose.
            unsafe { std::arch::asm!("xor edx, edx", "xor ecx, ecx", "div ecx", out("eax") _, out("edx") _, out("ecx") _) }
        })
        .unwrap_err();
        assert_eq!(div.code, 0xC000_0094);
        assert_eq!(access_text(&div), "");
        let ud = run(|| {
            // SAFETY: none: an undefined instruction on purpose.
            unsafe { std::arch::asm!("ud2") }
        })
        .unwrap_err();
        assert_eq!(ud.code, 0xC000_001D);
        assert_eq!(code_name(ud.code), "illegal instruction");
    }

    #[cfg(target_env = "msvc")]
    #[test]
    fn seh_a_foreign_cxx_exception_is_taken() {
        use windows_sys::Win32::System::Diagnostics::Debug::RaiseException;
        let f = run(|| {
            // SAFETY: raises an exception with the C++ code and no parameters; the frame takes it.
            unsafe { RaiseException(0xE06D_7363, 0, 0, std::ptr::null()) }
        })
        .unwrap_err();
        assert_eq!(f.code, 0xE06D_7363);
        assert_eq!(f.has_access, 0);
    }

    #[cfg(target_env = "msvc")]
    #[test]
    fn seh_a_rust_panic_passes_through() {
        let caught = std::panic::catch_unwind(|| run(|| -> u8 { panic!("ours") }));
        let payload = caught.expect_err("the panic reaches catch_unwind, not the frame");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"ours"));
        assert_eq!(run(|| 1u8), Ok(1));
    }
}
