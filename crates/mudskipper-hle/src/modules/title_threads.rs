//! The title's `CreateThread`: each thread it makes starts with denormal
//! floats flushed, then runs the title's own start routine
//! (`MUD_DENORMALS`; `mudskipper_core::float_mode`). Registered only with
//! the switch on ([`super::all`]), as it is by default since 2026-12-13 (the
//! user's stutter drive: 'yea i tested and its really good'; the user: make
//! them default); with `MUD_DENORMALS=0` (or `off`) the title's
//! `CreateThread` goes straight to the host, as before.
//!
//! Added 2026-12-13, ported from the CMAC Engine's `CreateThread` and
//! `title_start` (nvidia/cmac/crates/cmac-hle/src/modules/placement.rs,
//! `CMAC_DENORMALS`; there from vodka b766927). The title's own start
//! routine then ORs its 0x8900 into MXCSR as on the console, which keeps
//! the bits set here.
#![allow(non_snake_case)]

use std::ffi::c_void;

use crate::{HleModule, hle_export};

/// A title thread's start routine and its parameter, for [`title_start`].
struct Start {
    start: unsafe extern "system" fn(*mut c_void) -> u32,
    parameter: *mut c_void,
}

/// Where a thread the title makes starts: the float mode, then the
/// title's routine.
unsafe extern "system" fn title_start(start: *mut c_void) -> u32 {
    // SAFETY: made below by `Box::into_raw`, for this thread alone.
    let Start { start, parameter } = *unsafe { Box::from_raw(start.cast::<Start>()) };
    mudskipper_core::float_mode::flush_denormals();
    // SAFETY: the title's own routine with its own parameter.
    unsafe { start(parameter) }
}

/// The title's `CreateThread`, its routine wrapped by [`title_start`].
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    use windows_sys::Win32::System::Threading::CreateThread as host_create;
    if start.is_null() {
        // SAFETY: as the title asked (the host refuses a null routine).
        return unsafe { host_create(attributes.cast(), stack, None, parameter, flags, id) };
    }
    // SAFETY: the title passes a thread start routine of this signature.
    let routine = unsafe { std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(start) };
    let wrapped = Box::into_raw(Box::new(Start { start: routine, parameter }));
    // SAFETY: the title's arguments, its routine and parameter wrapped.
    let thread = unsafe { host_create(attributes.cast(), stack, Some(title_start), wrapped.cast(), flags, id) };
    if thread.is_null() {
        // SAFETY: no thread was made to take it.
        drop(unsafe { Box::from_raw(wrapped) });
    } else {
        // (Its time on the processor in the F2 recording's frame lines,
        // `mudskipper_gpu::threadcpu`; 2026-12-13.)
        mudskipper_gpu::threadcpu::title_thread_of(thread);
        // (Where it started, for the frame line's busiest thread, and its
        // handle a thread's, `mudskipper_gpu::titlewaits`; 2026-12-14.)
        mudskipper_gpu::titlewaits::thread_made(thread, start as usize);
    }
    thread
}

pub(crate) fn module() -> HleModule {
    tracing::info!(
        "the title's threads start with denormal floats flushed (flush-to-zero and denormals-are-zero; MUD_DENORMALS, on by default; 0 or off turns it off), \
         as do its main thread and our task-queue threads"
    );
    HleModule {
        name: "title_threads",
        dlls: &["kernel32.dll", "kernelbase.dll", "api-ms-win-core-processthreads-*"],
        exports: vec![hle_export!(CreateThread)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    unsafe extern "system" fn note(parameter: *mut c_void) -> u32 {
        SEEN.store(mudskipper_core::float_mode::mxcsr(), std::sync::atomic::Ordering::SeqCst);
        parameter as usize as u32
    }

    /// A thread made through the hook runs the routine with its parameter,
    /// denormals flushed.
    #[test]
    fn a_title_thread_starts_with_denormals_flushed() {
        use windows_sys::Win32::System::Threading::{GetExitCodeThread, INFINITE, WaitForSingleObject};
        let mut id = 0u32;
        let thread = CreateThread(std::ptr::null(), 0, note as *const c_void, 42 as *mut c_void, 0, &mut id);
        assert!(!thread.is_null() && id != 0);
        let mut code = 0u32;
        // SAFETY: our thread's handle.
        unsafe {
            WaitForSingleObject(thread, INFINITE);
            GetExitCodeThread(thread, &mut code);
            windows_sys::Win32::Foundation::CloseHandle(thread);
        }
        assert_eq!(code, 42);
        let csr = SEEN.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(csr & mudskipper_core::float_mode::FTZ_DAZ, mudskipper_core::float_mode::FTZ_DAZ, "{csr:#x}");
    }
}
