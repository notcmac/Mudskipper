//! The counting build: which of the engine's own code runs hot in the game, counted by the
//! compiler (`-C profile-generate`) for a second build laid out after it (`-C profile-use`).
//!
//! Only in a build made with `--cfg cmac_counting` beside that flag (2026-12-26). A flight's end
//! stops the process from outside, so nothing written at an exit would be there: once the world
//! has been drawn for [`STEADY`] seconds the counts start again from nought, without the start's
//! own work (programs prepared, files read), and from then on they are written every ten seconds
//! beside the engine, by turns into two files, of which one is always whole.
//! (LARP More Better, GPL-3.0-or-later, builds its releases so.)

use std::ffi::{CString, c_char, c_int};
use std::time::Duration;

unsafe extern "C" {
    fn __llvm_profile_reset_counters();
    fn __llvm_profile_set_filename(name: *const c_char);
    fn __llvm_profile_write_file() -> c_int;
}

/// Seconds in a row the world must be drawn before the counts begin.
const STEADY: u32 = 8;
/// Draws a second that only the world has.
const WORLD: u64 = 40_000;

/// Starts the thread that takes and writes the counts.
pub fn start() {
    let Some(folder) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_path_buf())) else { return };
    let names: Vec<CString> = (0..2)
        .filter_map(|i| CString::new(folder.join(format!("counts-{i}.profraw")).to_string_lossy().into_owned()).ok())
        .collect();
    if names.len() != 2 {
        return;
    }
    // (The names stay for good: the runtime keeps the pointer.)
    let names: &'static [CString] = Vec::leak(names);
    let _ = std::thread::Builder::new().name("cmac-counting".into()).spawn(move || {
        let (mut was, mut steady) = (crate::draw::drawn(), 0);
        while steady < STEADY {
            std::thread::sleep(Duration::from_secs(1));
            let now = crate::draw::drawn();
            steady = if now.saturating_sub(was) >= WORLD { steady + 1 } else { 0 };
            was = now;
        }
        // SAFETY: the compiler's own runtime, in this build by its flag.
        unsafe { __llvm_profile_reset_counters() };
        tracing::info!("counting: the world is drawn, counts from here");
        for name in names.iter().cycle() {
            std::thread::sleep(Duration::from_secs(10));
            // SAFETY: as above; a name that stays for good.
            let rc = unsafe {
                __llvm_profile_set_filename(name.as_ptr());
                __llvm_profile_write_file()
            };
            tracing::info!(rc, file = ?name, "counting: written");
        }
    });
}
