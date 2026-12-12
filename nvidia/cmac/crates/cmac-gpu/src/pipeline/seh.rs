//! A fault of the host driver's shader compiler inside `Create*PipelineState`, caught
//! (`CMAC_COMPILER_SEH`): the pipeline is named in the log and not made, and the run goes on,
//! instead of the process ending.
//!
//! From larp-amd (iceboerg00/larp-amd, GPL-3.0-or-later) fdfe2bd, by Gabriel (its pull request
//! 584), taken 2026-12-10. There it is `CMAC_COMPILER_GUARD`, on by default on AMD cards; that
//! name is this tree's other guard (`super::guard`), so this one has a name of its own, with the
//! source's default: on with an AMD card, `1` on for any card, `0` off. Caught live there on an
//! RX 9070 XT (the driver's compiler at +0x861b9f, compute program c1eee35dbc50a9ef): play went
//! on and 9,677 pipelines were made after it.
//!
//! What it takes: an access violation, an in-page error, an illegal or privileged instruction,
//! a divide by zero, a bounds or alignment fault, and a C++ exception that escapes the driver
//! (`d3d12ma/seh_guard.c`, MSVC's `__try`/`__except`, which is why that part is C).
//!
//! Beside `super::guard` (`CMAC_COMPILER_GUARD`): that one is a vectored handler, which the
//! system asks first. It takes a read or write of the first 64 KiB (a null pointer's) on a
//! worker inside a compile, and puts that worker to sleep for good, so such a fault never comes
//! here. This guard takes what that one passes on: a fault at any other address, the other
//! kinds, and any of them on a title thread that makes a pipeline itself. The creation then
//! answers `E_FAIL`, as when the driver refuses a pipeline: its draws are skipped.
//!
//! Left out of the port: `CMAC_LOG_PIPELINE_COMPILE` (a line flushed before every creation, to
//! find a crashing pipeline by hand; the caught fault's own line names it here).

use std::sync::OnceLock;

/// What `cmac_seh_call` says of a fault it caught (`CmacSehFault` in `seh_guard.c`).
#[repr(C)]
#[derive(Default)]
struct SehFault {
    code: u32,
    access_kind: u32,
    address: u64,
    access_address: u64,
}

unsafe extern "C" {
    /// Calls `f(ctx)` inside an SEH frame: 1 if it returned, 0 if a fault was caught (`fault`
    /// then says which).
    fn cmac_seh_call(f: unsafe extern "C-unwind" fn(*mut std::ffi::c_void), ctx: *mut std::ffi::c_void, fault: *mut SehFault) -> i32;
}

/// Whether creations are wrapped: `CMAC_COMPILER_SEH=1` on, `0` off; unset, on with an AMD
/// card. Read once, at the first creation (the host device is made by then).
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let amd = crate::host::host().is_some_and(|h| h.is_amd());
        let on = on_for(std::env::var("CMAC_COMPILER_SEH").ok().as_deref(), amd);
        if on {
            tracing::info!(
                "pipelines: a fault of the driver's compiler in a creation is caught and that pipeline left out (CMAC_COMPILER_SEH; on with an AMD card unless 0)"
            );
        }
        on
    })
}

/// [`on`] of the switch's value on a card that is AMD's (`amd`) or not.
fn on_for(value: Option<&str>, amd: bool) -> bool {
    match value.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") => false,
        _ => amd,
    }
}

/// `create` (a host `Create*PipelineState` of the pipeline `name`, a `kind` pipeline with
/// `shaders`, made from its blob or anew as `mode` says), with a fault of the driver's compiler
/// in it caught where [`on`]: then `E_FAIL`, and a line in the log.
pub(super) fn guarded<T>(
    name: &str,
    kind: &str,
    mode: &str,
    shaders: impl FnOnce() -> String,
    create: impl FnOnce() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    if !on() {
        return create();
    }
    match caught(create) {
        Ok(made) => made,
        Err(fault) => {
            tracing::error!(
                thread = crate::host::thread_id(),
                mode,
                kind,
                blob = name,
                shaders = %shaders(),
                exception = %format_args!("{:#010x}", fault.code),
                at = %locate(fault.address as usize),
                access = %access(&fault),
                "host pipeline: a fault of the driver's shader compiler was caught (CMAC_COMPILER_SEH); this pipeline is left out and its draws are skipped"
            );
            Err(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
        }
    }
}

/// Runs `f` inside the SEH frame: what it returned, or the fault caught in it.
fn caught<F: FnOnce() -> R, R>(f: F) -> Result<R, SehFault> {
    struct Ctx<F, R> {
        f: Option<F>,
        result: Option<R>,
    }
    /// Unwinding may pass through this frame (a fault below it is unwound to the C frame's
    /// handler), which a plain `extern "C"` function would not allow.
    unsafe extern "C-unwind" fn trampoline<F: FnOnce() -> R, R>(raw: *mut std::ffi::c_void) {
        // SAFETY: `raw` is the `Ctx` on `caught`'s stack, alive for this call.
        let ctx = unsafe { &mut *raw.cast::<Ctx<F, R>>() };
        if let Some(f) = ctx.f.take() {
            ctx.result = Some(f());
        }
    }
    let mut ctx = Ctx { f: Some(f), result: None };
    let mut fault = SehFault::default();
    // SAFETY: `trampoline` runs inside `cmac_seh_call`'s frame, with a pointer to `ctx`, which
    // outlives the call; `fault` has room for the answer.
    let returned = unsafe { cmac_seh_call(trampoline::<F, R>, (&raw mut ctx).cast(), &raw mut fault) };
    match ctx.result {
        Some(result) if returned != 0 => Ok(result),
        _ => Err(fault),
    }
}

/// What an access violation or an in-page error tried, for the log; empty for another fault.
fn access(fault: &SehFault) -> String {
    if !matches!(fault.code, 0xC000_0005 | 0xC000_0006) {
        return String::new();
    }
    let what = match fault.access_kind {
        0 => "read",
        1 => "write",
        _ => "execute",
    };
    format!("{what} {:#x}", fault.access_address)
}

/// `address` as the module it lies in and its offset there, for the log.
fn locate(address: usize) -> String {
    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };
    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: asks for the module that holds `address`, without taking a reference.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return format!("{address:#x}");
    }
    let mut path = [0u16; 260];
    // SAFETY: a loaded module and a buffer of the length given.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = String::from_utf16_lossy(&path[..len as usize]);
    let name = path.rsplit('\\').next().unwrap_or(&path);
    format!("{name}+{:#x}", address.saturating_sub(module as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_decides_and_an_amd_card_is_the_default() {
        for amd in [false, true] {
            for yes in ["1", " on ", "TRUE"] {
                assert!(on_for(Some(yes), amd), "{yes:?}");
            }
            for no in ["0", "off", " False "] {
                assert!(!on_for(Some(no), amd), "{no:?}");
            }
            for unset in [None, Some(""), Some("amd")] {
                assert_eq!(on_for(unset, amd), amd, "{unset:?}");
            }
        }
    }

    #[test]
    fn a_creation_that_returns_passes_through() {
        assert_eq!(caught(|| 42u32).ok(), Some(42));
        // A value with a destructor comes back whole.
        assert_eq!(caught(|| vec![1u8, 2, 3]).ok(), Some(vec![1, 2, 3]));
    }

    /// A null read below a Rust closure and a call, as the driver's compiler has done (larp-amd
    /// fdfe2bd's test, through the closure path the creations take): caught, with the address.
    #[cfg(target_env = "msvc")]
    #[test]
    fn a_null_read_in_a_creation_is_caught() {
        #[inline(never)]
        fn read(at: *const u64) -> u64 {
            // SAFETY: none; the fault is the test's point (a volatile read at 0x8).
            unsafe { std::ptr::read_volatile(at.byte_add(8)) }
        }
        let fault = caught(|| read(std::hint::black_box(std::ptr::null()))).expect_err("a fault");
        assert_eq!(fault.code, 0xC000_0005);
        assert_eq!(fault.access_kind, 0);
        assert_eq!(fault.access_address, 0x8);
        assert_ne!(fault.address, 0);
        assert_eq!(access(&fault), "read 0x8");
        // The fault lies in this test's own module.
        assert!(locate(fault.address as usize).contains("+0x"), "{}", locate(fault.address as usize));
        // And the guard works again after it.
        assert_eq!(caught(|| 7u32).ok(), Some(7));
    }

    /// Another kind it takes: an integer divide by zero raised by the processor.
    #[cfg(target_env = "msvc")]
    #[test]
    fn a_divide_fault_in_a_creation_is_caught() {
        let fault = caught(|| {
            // SAFETY: none; raises the processor's divide fault on purpose.
            unsafe {
                std::arch::asm!("xor edx, edx", "xor ecx, ecx", "div ecx", out("eax") _, out("edx") _, out("ecx") _);
            }
        })
        .expect_err("a fault");
        assert_eq!(fault.code, 0xC000_0094);
        assert_eq!(access(&fault), "");
    }
}
