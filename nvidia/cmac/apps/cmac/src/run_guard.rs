//! The master plan's S1.3c (added 2026-12-06 evening): no warm or compile
//! process beside a play run, on either engine. The twin of Mudskipper's
//! `apps/mudskipper/src/run_guard.rs`, with the same mutex names, so a cmac
//! preload pass and a Mudskipper play run (or a Mudskipper warm and a cmac
//! play run) see each other too.
//!
//! A cmac run started with `CMAC_PRELOAD` is a compile pass, any other a
//! play run. Each holds its kind's named mutex for its life (Windows closes
//! it with the process) and looks for the other kind's at its start. A clash
//! is only logged by default (the parity rule: on only after an A/B on an
//! AMD and an NVIDIA card); `CMAC_RUN_GUARD=1`, or Mudskipper's
//! `MUD_RUN_GUARD=1` that the launcher's environment hands down, refuses to
//! start instead.

use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Play,
    Compile,
}

impl Role {
    /// The mutex this kind holds: the same names as Mudskipper's.
    fn name(self) -> &'static str {
        match self {
            Role::Play => "Local\\mudskipper-run-guard-play",
            Role::Compile => "Local\\mudskipper-run-guard-compile",
        }
    }

    fn other(self) -> Role {
        match self {
            Role::Play => Role::Compile,
            Role::Compile => Role::Play,
        }
    }

    /// This run's kind: a preload pass (`CMAC_PRELOAD`) compiles.
    pub fn of_this_run() -> Role {
        if std::env::var_os("CMAC_PRELOAD").is_some_and(|v| v != "0") { Role::Compile } else { Role::Play }
    }
}

fn blocks() -> bool {
    ["CMAC_RUN_GUARD", "MUD_RUN_GUARD"].iter().any(|n| std::env::var_os(n).is_some_and(|v| v == "1"))
}

/// Whether some process holds `role`'s mutex now (created and closed again
/// at once: it existed already only if one does).
fn held(role: Role) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = role.name().encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; the handle is closed here.
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        CloseHandle(handle);
        existed
    }
}

/// Holds `role`'s mutex until the process ends.
fn hold(role: Role) {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = role.name().encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; the handle is kept on purpose.
    let _ = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

fn clash(role: Role) -> &'static str {
    match role {
        Role::Play => {
            "a warm or shader compile (Mudskipper's or cmac's) is running beside this run: it takes the processor \
             and memory the game needs. Let it finish or close it, then play"
        }
        Role::Compile => {
            "the game is being played (Mudskipper or cmac): a compile beside it takes the processor and memory the \
             game needs. Run it after playing"
        }
    }
}

/// The launcher's PLAY NOW ends a preload pass and starts the game at once:
/// the ended pass can hold its mark a moment longer.
const GONE_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// At the start of a run of `role`: holds its mark and looks for the other
/// kind's. Logged by default; an error with the guard on.
pub fn begin(role: Role) -> Result<()> {
    hold(role);
    let began = std::time::Instant::now();
    while held(role.other()) && began.elapsed() < GONE_WITHIN {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if held(role.other()) {
        if blocks() {
            anyhow::bail!("{} (CMAC_RUN_GUARD=1)", clash(role));
        }
        tracing::warn!(role = ?role, "{} (CMAC_RUN_GUARD=1 refuses to start)", clash(role));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_mark_is_seen_and_the_names_are_mudskippers() {
        hold(Role::Compile);
        assert!(held(Role::Compile));
        assert_eq!(Role::Play.other(), Role::Compile);
        // The same names as Mudskipper's guard: the two engines see each other.
        assert_eq!(Role::Play.name(), "Local\\mudskipper-run-guard-play");
        assert_eq!(Role::Compile.name(), "Local\\mudskipper-run-guard-compile");
    }
}
