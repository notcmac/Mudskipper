//! Two small things said or set once, on the loading screen, before the world
//! shows (`crate::pipeline`'s fence at the title's render phases):
//!
//! - `CMAC_D3D12_BG_MODE`: what the driver may do with shaders in the
//!   background. After pipelines are made or loaded, Windows' "D3D Background
//!   Thread"s have the driver measure them and compile some again, in play
//!   too. `no-work` stops that, `no-profiling` stops only the measuring,
//!   `allowed` asks for the ordinary behaviour outright. Unset, empty,
//!   `default`, `0` or `off`: nothing is called and the driver does as it
//!   always did. `no-work` and `no-profiling` need Windows' Developer Mode;
//!   without it Windows refuses the call, which the log says. vodka's notes
//!   say of `no-work`: a driver crash came in 9 of one player's 18 runs
//!   without it and in none of 12 with it, and that it may cost some frames.
//!   From vodka (skuza-oss/vodka, GPL-3.0-or-later) v0.9.0 15449c1 (#1176),
//!   `crates/larp-gpu/src/host.rs` `parse_bg_mode`, `apply_background_mode`.
//! - `CMAC_DRIVER_WORK`: the driver measures how shaders are used and compiles
//!   them again beside the game. NVIDIA's compiler can fail in that work while
//!   DLSS generates frames, inside the driver, and the game ends with it. While
//!   DLSS does, the driver is told every ten seconds that it has measured
//!   enough, and finishes. `commit` tells it always, `discard` that what it
//!   measured counts no more, `0` nothing. It needs no Developer Mode.
//!   (2026-12-27.)
//! - `CMAC_RTSS_HINT`: a line in the log where RivaTuner Statistics Server's
//!   overlay (`RTSSHooks64.dll`) is in this process while DLSS frame
//!   generation is asked for: vodka's players had crashes with the two
//!   together. On unless `0`. Only a line; no hook and no setting is touched.
//!   From vodka v0.9.0 e0a1e09 (#4897), `crates/larp-gpu/src/host.rs`, which
//!   says it as the swap chain is made; here it is said at the fence, where
//!   the settings are read and the overlay has had the whole menu to load.

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

/// Once a run, from the title's own thread at its loading screen: never in
/// play.
pub(crate) fn before_the_world() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // (2026-12-26: work that goes on can be kept beside the title's cores.)
        if !apply_background_mode() {
            crate::aside::start();
            tell_the_driver();
        }
        rtss_hint();
    });
}

/// `CMAC_D3D12_BG_MODE`'s mode; `None` leaves the driver as it is.
fn parse_bg_mode(value: &str) -> Option<D3D12_BACKGROUND_PROCESSING_MODE> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "0" | "off" => None,
        "allowed" => Some(D3D12_BACKGROUND_PROCESSING_MODE_ALLOWED),
        "no-work" => Some(D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK),
        "no-profiling" => Some(D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_PROFILING_BY_SYSTEM),
        _ => {
            tracing::warn!(value, "CMAC_D3D12_BG_MODE is none of default, allowed, no-work, no-profiling; the driver is left as it is");
            None
        }
    }
}

/// The optional setting of the driver's background work, only once the title's
/// pipeline jobs are done. Whether that work was turned off by it.
fn apply_background_mode() -> bool {
    let value = std::env::var("CMAC_D3D12_BG_MODE").unwrap_or_default();
    let Some(mode) = parse_bg_mode(&value) else {
        tracing::info!("driver background work: left to the driver (CMAC_D3D12_BG_MODE not set)");
        return false;
    };
    let Some(host) = crate::host::host_if_initialized() else { return false };
    let result = host.device.cast::<ID3D12Device6>().and_then(|device| {
        // SAFETY: a live device; no completion event and no output pointer.
        unsafe { device.SetBackgroundProcessingMode(mode, D3D12_MEASUREMENTS_ACTION_KEEP_ALL, None, None) }
    });
    match result {
        Ok(()) => tracing::info!(mode = %value, "driver background work: set (CMAC_D3D12_BG_MODE)"),
        Err(ref error) => tracing::warn!(
            mode = %value,
            hresult = ?error.code(),
            %error,
            "driver background work: not changed (CMAC_D3D12_BG_MODE); no-work and no-profiling need Windows' Developer Mode"
        ),
    }
    result.is_ok() && mode == D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK
}

/// What the driver is told of its measuring; `generated` while DLSS makes frames.
fn to_tell(asked: Option<&str>, generated: bool) -> Option<D3D12_MEASUREMENTS_ACTION> {
    let enough = D3D12_MEASUREMENTS_ACTION_COMMIT_RESULTS;
    match asked.map(str::trim) {
        Some("commit" | "1") => Some(enough),
        Some("discard") => Some(D3D12_MEASUREMENTS_ACTION_DISCARD_PREVIOUS),
        Some("0" | "off") => None,
        _ => generated.then_some(enough),
    }
}

/// How often it is told.
const TOLD_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Starts the thread that tells it, unless `CMAC_DRIVER_WORK` says never.
fn tell_the_driver() {
    let asked = std::env::var("CMAC_DRIVER_WORK").ok();
    if to_tell(asked.as_deref(), true).is_none() {
        tracing::info!("driver background work: never told that it has measured enough (CMAC_DRIVER_WORK=0)");
        return;
    }
    let telling = move || {
        let mut told = false;
        loop {
            std::thread::sleep(TOLD_EVERY);
            let by_dlss = crate::dlssfg::generating_now() != 0 && crate::dlssfg::running() == Some(crate::dlssfg::Generator::Dlss);
            let Some(what) = to_tell(asked.as_deref(), by_dlss) else { continue };
            let Some(host) = crate::host::host_if_initialized() else { continue };
            let result = host.device.cast::<ID3D12Device6>().and_then(|device| {
                // SAFETY: a live device; no completion event and no output pointer.
                unsafe { device.SetBackgroundProcessingMode(D3D12_BACKGROUND_PROCESSING_MODE_ALLOWED, what, None, None) }
            });
            match result {
                Ok(()) if !told => tracing::info!("driver background work: told every {} s that it has measured enough (CMAC_DRIVER_WORK)", TOLD_EVERY.as_secs()),
                Ok(()) => {}
                Err(error) => {
                    tracing::info!(%error, "driver background work: it cannot be told that it has measured enough");
                    return;
                }
            }
            told = true;
        }
    };
    if let Err(error) = std::thread::Builder::new().name("cmac-driver-work".into()).spawn(telling) {
        tracing::warn!(%error, "driver background work: the thread that tells the driver did not start");
    }
}

/// Whether the RTSS line is said: the switch, the overlay in this process, and
/// DLSS frame generation asked for.
fn rtss_said(switch: Option<&str>, overlay: bool, dlss_frames: bool) -> bool {
    let off = switch.map(str::trim).is_some_and(|v| ["0", "off", "false", "no"].iter().any(|o| v.eq_ignore_ascii_case(o)));
    !off && overlay && dlss_frames
}

fn rtss_hint() {
    let switch = std::env::var("CMAC_RTSS_HINT").ok();
    let overlay = loaded(windows_sys::w!("RTSSHooks64.dll"));
    // Streamline's backend is DLSS's alone; without it, whichever generator
    // would run.
    let dlss = crate::dlssfg::asked_count() != 0
        && (crate::slfg::backend_streamline()
            || matches!(crate::dlssfg::offered(), Ok((crate::dlssfg::Generator::Dlss, _))));
    tracing::info!(rtss_in_the_game = overlay, dlss_frames_asked = dlss, CMAC_RTSS_HINT = switch.as_deref().unwrap_or("on"), "overlay check");
    if rtss_said(switch.as_deref(), overlay, dlss) {
        tracing::warn!(
            "RivaTuner Statistics Server's overlay (RTSSHooks64.dll) is in the game together with DLSS frame generation. \
             If the game crashes, close RTSS, or set its Application detection level to None for cmac.exe, and start the \
             game again (CMAC_RTSS_HINT=0 leaves this line out)"
        );
    }
}

/// Whether this process has the module `name` (a terminated wide string).
fn loaded(name: *const u16) -> bool {
    // SAFETY: a terminated name; no reference is taken.
    !unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(name) }.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_driver_is_told_while_dlss_makes_frames_or_when_asked() {
        let (enough, no_more) = (Some(D3D12_MEASUREMENTS_ACTION_COMMIT_RESULTS), Some(D3D12_MEASUREMENTS_ACTION_DISCARD_PREVIOUS));
        assert_eq!([None, Some(""), Some("what")].map(|v| (to_tell(v, true), to_tell(v, false))), [(enough, None); 3]);
        for generated in [false, true] {
            assert_eq!([" commit ", "1", "discard", "0", "off"].map(|v| to_tell(Some(v), generated)), [enough, enough, no_more, None, None]);
        }
    }

    /// vodka's `bg_mode_only_overrides_the_driver_for_explicit_modes`, with this tree's off words.
    #[test]
    fn bg_mode_only_overrides_the_driver_for_explicit_modes() {
        for value in ["", " ", "default", "0", "off", "OFF", "invalid", "1"] {
            assert_eq!(parse_bg_mode(value), None, "{value:?}");
        }
        assert_eq!(parse_bg_mode("allowed"), Some(D3D12_BACKGROUND_PROCESSING_MODE_ALLOWED));
        assert_eq!(parse_bg_mode(" no-work "), Some(D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_BACKGROUND_WORK));
        assert_eq!(parse_bg_mode("No-Profiling"), Some(D3D12_BACKGROUND_PROCESSING_MODE_DISABLE_PROFILING_BY_SYSTEM));
    }

    #[test]
    fn the_rtss_line_needs_the_overlay_and_dlss_frames() {
        assert!(rtss_said(None, true, true));
        assert!(rtss_said(Some("1"), true, true));
        for off in ["0", " off ", "No", "false"] {
            assert!(!rtss_said(Some(off), true, true), "{off:?}");
        }
        assert!(!rtss_said(None, false, true), "no overlay");
        assert!(!rtss_said(None, true, false), "no DLSS frame generation");
    }

    #[test]
    fn a_module_is_found_only_where_it_is_loaded() {
        assert!(loaded(windows_sys::w!("kernel32.dll")));
        assert!(!loaded(windows_sys::w!("no-such-module-of-ours.dll")));
    }
}
