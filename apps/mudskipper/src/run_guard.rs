//! The master plan's S1.3c (added 2026-12-06 evening): no warm or compile
//! process beside a play run, on either engine.
//!
//! Why: a warm or a shader translation takes every core and gigabytes of
//! commit, and the driver's compiler holds its cache parts while it lives
//! (`known::DRIVER_CACHE_PARTS`); beside a play run that is stutter, and on a
//! PC with a small commit limit a run that ends for want of memory. The
//! launcher already runs them one after the other; this covers what it does
//! not see: a second launcher, or `mudskipper warm` started by hand while the
//! game plays.
//!
//! How: each kind of process holds a named mutex for its life (Windows
//! closes it with the process, however it ends), and at its start looks for
//! the other kind's. The names are shared with larp's twin
//! (`nvidia/larp/apps/larp/src/run_guard.rs`), so a Mudskipper warm and a larp
//! play run see each other too. The guard only logs the clash by default
//! (the parity rule: on only after an A/B on an AMD and an NVIDIA card);
//! `MUD_RUN_GUARD=1` refuses to start instead.

use anyhow::Result;

/// What a process is, for the guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A run that plays the game.
    Play,
    /// A warm, a shader translation, or larp's preload pass.
    Compile,
}

impl Role {
    /// The mutex this kind holds (per Windows session).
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
}

/// `MUD_RUN_GUARD=1`: a clash stops the process starting (off by default).
pub fn blocks() -> bool {
    std::env::var_os("MUD_RUN_GUARD").is_some_and(|v| v == "1")
}

/// Whether some process holds `role`'s mutex now: created and closed again
/// at once, it existed already only if one does.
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

/// Holds `role`'s mutex for the rest of the process (its handle is never
/// closed: Windows closes it when the process ends).
fn hold(role: Role) {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = role.name().encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name; the handle is kept on purpose.
    let _ = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
}

/// What a process of `role` is told when the other kind runs.
pub fn clash(role: Role) -> &'static str {
    match role {
        Role::Play => {
            "a warm or shader compile (Mudskipper's or larp's) is running beside this run: it takes the processor \
             and memory the game needs. Let it finish or close it, then play"
        }
        Role::Compile => {
            "the game is being played (Mudskipper or larp): a warm or compile beside it takes the processor and \
             memory the game needs. Run it after playing"
        }
    }
}

/// How long a start waits for the other kind's mark to go before it calls
/// it a clash: PLAY NOW ends the launcher's warm and starts the game at
/// once, and the ended process can hold its mark a moment longer.
const GONE_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// At the start of a process of `role`: holds its mark, and looks for the
/// other kind (waiting up to [`GONE_WITHIN`] for it to go). A clash is
/// logged; with `MUD_RUN_GUARD=1` it is an error and the process does not
/// start.
pub fn begin(role: Role) -> Result<()> {
    // Held before looking: two starting at once each see the other.
    hold(role);
    let began = std::time::Instant::now();
    while held(role.other()) && began.elapsed() < GONE_WITHIN {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if held(role.other()) {
        if blocks() {
            anyhow::bail!("{} (MUD_RUN_GUARD=1)", clash(role));
        }
        tracing::warn!(role = ?role, "{} (MUD_RUN_GUARD=1 refuses to start)", clash(role));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark is seen while held, and the kinds are told apart. (Only the
    /// compile mark is held here: whether a play mark is held depends on
    /// whether the game is being played on this PC.)
    #[test]
    fn a_held_mark_is_seen_and_the_kinds_are_told_apart() {
        hold(Role::Compile);
        assert!(held(Role::Compile));
        assert_eq!(Role::Play.other(), Role::Compile);
        assert_eq!(Role::Compile.other(), Role::Play);
        assert_ne!(Role::Play.name(), Role::Compile.name());
        assert!(clash(Role::Play).contains("Let it finish"));
        assert!(clash(Role::Compile).contains("after playing"));
    }
}
