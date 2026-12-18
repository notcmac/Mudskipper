//! 2026-12-17. Use the same taskbar identity in both hosts. Log the actual
//! privilege of the process to diagnose hotkeys when launched as admin.
#[cfg(windows)]
pub(crate) fn apply() {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(name: *const u16) -> i32;
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(proc: Handle, access: u32, token: *mut Handle) -> i32;
        fn GetTokenInformation(
            token: Handle,
            class: i32,
            data: *mut c_void,
            len: u32,
            written: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn CloseHandle(h: Handle) -> i32;
    }
    let id: Vec<u16> = "Mudskipper.Desktop.Play\0".encode_utf16().collect();
    // SAFETY: NUL terminated identifier. Only query TOKEN_QUERY (0x8).
    // TOKEN_ELEVATION (class 20) contains one DWORD. The pseudo process
    // handle is borrowed, the returned access token is closed once.
    unsafe {
        let hr = SetCurrentProcessExplicitAppUserModelID(id.as_ptr());
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), 8, &mut token) != 0 {
            let mut elevated = 0_u32;
            let mut written = 0;
            let ok = GetTokenInformation(token, 20, (&raw mut elevated).cast(), 4, &mut written);
            CloseHandle(token);
            if ok != 0 && written == 4 {
                tracing::info!(
                    elevated = elevated != 0,
                    app_id = hr,
                    "Mudskipper process identity"
                );
            }
        }
    }
}
