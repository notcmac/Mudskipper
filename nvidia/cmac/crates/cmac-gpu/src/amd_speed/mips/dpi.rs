//! **sc-gpu-01 (2026-12-26): per-monitor DPI awareness for the process, AMD only.**
//!
//! cmac never declares a DPI awareness of its own, so the process is DPI-unaware: at a Windows
//! scaling other than 100 % the compositor scales its windows (1.5x at 150 %), and every present
//! of the world is "Composed: Flip" (PresentMon, gate-present 1). A window the compositor has to
//! scale cannot take Independent Flip. The layer already asks as a per-monitor thread around its
//! own size queries (`host.rs` `client_size`, `shown_dpi`, the oversize check), so the sizes it
//! reads are the physical ones either way.
//!
//! `CMAC_AMD_DPI_AWARE` (off by default; AMD cards only, vendor 0x1002): at the start of a run
//! (`cmac run --execute`, before any window is made, `apps/cmac/src/main.rs`) the process
//! declares itself per-monitor aware (v2). The process's other unaware reads then return physical
//! pixels too: `host.rs` `shown_client_size`, the window pick, the erase-background fill and the
//! Alt+Enter borderless switch; each of those reads and sets in the one coordinate space, so they
//! stay consistent with each other. The title's own client-rect queries change as well, so its
//! internal render size may change: that is a picture change, the user's call (PLAN.md row
//! sc-gpu-01, picdiff). Frame generation's code is not touched; its pacing follows the present
//! mode and is checked in one FG-on flight.
//!
//! Off (unset, or any card not AMD's): no call, no card read, no line, no meta; the process stays
//! as it was. The switch is read first, so an unset switch does not even look for the card.
//!
//! Black box: the meta `amd.dpi_aware` (the log line's text), set at the session watch's first
//! minute (`super::minute`), because the black box starts after this call (`run.rs`). No event
//! code: the lane's 817-824 are all used. The seam's `speed.CMAC_AMD_DPI_AWARE` is set again then,
//! for the same reason. Log line, once: `dpi awareness: per-monitor v2 (AMD), was unaware; screen
//! scaling 150 % (144 dpi) (CMAC_AMD_DPI_AWARE)`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::Switch;

/// The switch (AMD cards only, off by default).
pub(crate) static SWITCH: Switch = Switch::new("CMAC_AMD_DPI_AWARE");

/// The process's DPI awareness, as `GetAwarenessFromDpiAwarenessContext` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Awareness {
    Unaware,
    System,
    PerMonitor,
    /// Anything else (`DPI_AWARENESS_INVALID`, or not read).
    Unknown,
}

impl Awareness {
    const fn of(value: i32) -> Self {
        match value {
            0 => Awareness::Unaware,
            1 => Awareness::System,
            2 => Awareness::PerMonitor,
            _ => Awareness::Unknown,
        }
    }

    /// Its number in the black box's `amd.dpi_aware` (0 unaware, 1 system, 2 per-monitor, 3 not known).
    const fn code(self) -> u64 {
        match self {
            Awareness::Unaware => 0,
            Awareness::System => 1,
            Awareness::PerMonitor => 2,
            Awareness::Unknown => 3,
        }
    }

    const fn text(self) -> &'static str {
        match self {
            Awareness::Unaware => "unaware",
            Awareness::System => "system aware",
            Awareness::PerMonitor => "per-monitor aware",
            Awareness::Unknown => "not known",
        }
    }
}

/// What [`apply`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Off: the switch unset, or not an AMD card. Nothing called, nothing said.
    Off,
    /// The process is per-monitor aware (v2) now. `was`: before; `dpi`: the primary monitor's
    /// effective DPI (0 when not read).
    Set { was: Awareness, dpi: u32 },
    /// Windows refused (`error`: `GetLastError`; 5 = the awareness was set already).
    Refused { was: Awareness, dpi: u32, error: u32 },
}

/// Whether the call is made, pure: the switch's answer ([`super::super::on_for`]).
pub(crate) const fn wanted(asked: bool, amd: bool) -> bool {
    super::super::on_for(asked, amd)
}

/// The scaling in percent for an effective DPI (96 = 100 %); 0 when not read.
pub(crate) const fn scaling(dpi: u32) -> u32 {
    (dpi * 100 + 48) / 96
}

/// The log line and the meta's text (`None` when off: nothing is said).
pub(crate) fn said(outcome: Outcome) -> Option<String> {
    let screen = |dpi: u32| {
        if dpi == 0 {
            "screen scaling not read".to_owned()
        } else if scaling(dpi) == 100 {
            format!("screen scaling 100 % ({dpi} dpi): nothing for the compositor to scale, the saving is 0")
        } else {
            format!("screen scaling {} % ({dpi} dpi)", scaling(dpi))
        }
    };
    Some(match outcome {
        Outcome::Off => return None,
        Outcome::Set { was, dpi } => {
            format!("dpi awareness: per-monitor v2 (AMD), was {}; {} (CMAC_AMD_DPI_AWARE)", was.text(), screen(dpi))
        }
        Outcome::Refused { was, dpi, error } => format!(
            "dpi awareness: per-monitor v2 refused (error {error}), stays {}; {} (CMAC_AMD_DPI_AWARE)",
            was.text(),
            screen(dpi)
        ),
    })
}

/// What [`apply`] did, for the black box's meta once it runs.
static DONE: OnceLock<Outcome> = OnceLock::new();
/// The meta still to set ([`note`]): one atomic load a minute when off.
static PENDING: AtomicBool = AtomicBool::new(false);

/// The start of a play run, before any window is made (`apps/cmac/src/main.rs`): declares the
/// process per-monitor aware (v2) when the switch is on an AMD card. Off: nothing happens (the
/// card is not even looked for). Once only.
pub fn apply() {
    if !SWITCH.asked() {
        return;
    }
    let outcome = *DONE.get_or_init(|| if wanted(true, SWITCH.on()) { declare() } else { Outcome::Off });
    if let Some(text) = said(outcome) {
        tracing::info!("{text}");
        PENDING.store(true, Ordering::Release);
    }
}

/// The session watch's minute (`super::minute`): the meta `amd.dpi_aware` and the seam's
/// `speed.CMAC_AMD_DPI_AWARE`, once, now that the black box runs. Off: one atomic load.
pub(crate) fn note() {
    if !PENDING.swap(false, Ordering::AcqRel) {
        return;
    }
    let done = DONE.get().copied();
    if let Some(text) = done.and_then(said) {
        mudskipper_blackbox::set_meta("amd.dpi_aware", &text);
        let (aux, was, dpi, error) = match done {
            Some(Outcome::Set { was, dpi }) => (1, was, dpi, 0),
            Some(Outcome::Refused { was, dpi, error }) => (2, was, dpi, error),
            _ => (0, Awareness::Unknown, 0, 0),
        };
        super::super::event(super::EV_DPI_AWARE, aux, [was.code(), u64::from(dpi), u64::from(scaling(dpi)), u64::from(error)]);
        crate::blackbox::note_speed_switch(SWITCH.name(), true);
    }
}

#[cfg(windows)]
fn declare() -> Outcome {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SetProcessDpiAwarenessContext(context: isize) -> i32;
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
        fn GetThreadDpiAwarenessContext() -> isize;
        fn GetAwarenessFromDpiAwarenessContext(context: isize) -> i32;
    }
    #[link(name = "shcore")]
    unsafe extern "system" {
        fn GetDpiForMonitor(monitor: *mut std::ffi::c_void, kind: u32, x: *mut u32, y: *mut u32) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }
    /// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
    const PER_MONITOR: isize = -4;
    /// `MDT_EFFECTIVE_DPI`.
    const EFFECTIVE: u32 = 0;
    // SAFETY: plain process and thread queries on the main thread before any window exists; the
    // thread's context is put back as it was around the monitor read.
    unsafe {
        let was = Awareness::of(GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()));
        let dpi = {
            let before = SetThreadDpiAwarenessContext(PER_MONITOR);
            let (mut x, mut y) = (0u32, 0u32);
            let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let read = GetDpiForMonitor(monitor.0, EFFECTIVE, &mut x, &mut y);
            if before != 0 {
                SetThreadDpiAwarenessContext(before);
            }
            if read >= 0 { y } else { 0 }
        };
        if SetProcessDpiAwarenessContext(PER_MONITOR) != 0 {
            Outcome::Set { was, dpi }
        } else {
            Outcome::Refused { was, dpi, error: GetLastError() }
        }
    }
}

#[cfg(not(windows))]
fn declare() -> Outcome {
    Outcome::Off
}

#[cfg(test)]
mod tests {
    use super::super::super::test_card;
    use super::*;

    /// Off, or on any card not AMD's, no call is made and nothing is said: the process stays as
    /// it was (NVIDIA's path unchanged).
    #[test]
    fn off_and_on_another_card_nothing_is_called() {
        for asked in [false, true] {
            assert!(!wanted(asked, false), "another card: never, whatever is set");
        }
        assert!(!wanted(false, true), "unset on AMD: off");
        assert!(wanted(true, true));
        assert_eq!(said(Outcome::Off), None);
        // The switch is never set in tests: apply does nothing on either card.
        for amd in [false, true] {
            test_card(amd, || {
                assert!(!SWITCH.on());
                apply();
                note();
            });
        }
        assert!(DONE.get().is_none(), "off: declare was never reached");
        assert!(!PENDING.load(Ordering::Acquire), "off: no meta pending");
    }

    #[test]
    fn the_line_says_what_was_done() {
        assert_eq!(scaling(96), 100);
        assert_eq!(scaling(144), 150);
        assert_eq!(scaling(120), 125);
        assert_eq!(
            said(Outcome::Set { was: Awareness::Unaware, dpi: 144 }).unwrap(),
            "dpi awareness: per-monitor v2 (AMD), was unaware; screen scaling 150 % (144 dpi) (CMAC_AMD_DPI_AWARE)"
        );
        assert!(said(Outcome::Set { was: Awareness::Unaware, dpi: 96 }).unwrap().contains("the saving is 0"));
        assert!(said(Outcome::Refused { was: Awareness::System, dpi: 0, error: 5 }).unwrap().contains("refused (error 5), stays system aware"));
        assert_eq!(Awareness::of(0), Awareness::Unaware);
        assert_eq!(Awareness::of(2), Awareness::PerMonitor);
        assert_eq!(Awareness::of(-1), Awareness::Unknown);
    }
}
