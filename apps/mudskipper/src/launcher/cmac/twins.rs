//! The test tools' `MUD_` names typed in Extra settings, handed to the CMAC
//! Engine under its `CMAC_` names (2026-12-22, one engine for both card
//! makers): `claude-tools\test-run.ps1` and the chain scripts type Mudskipper's
//! AMD engine's names, and with these the same scripts drive cmac unchanged.
//!
//! - The test tools, on any card (no player types them):
//!   `MUD_KEYS` -> `CMAC_KEYS` (the stand-in pad's scripted presses; with it
//!   `CMAC_LOG_PLAIN=1`, the scripts' patterns read the log),
//!   `MUD_REC_AUTO` -> `CMAC_REC_AUTO` (the F2 recording at the world, the
//!   `rec-stop` file), `MUD_REC_PICTURES`/`_EVERY`/`_GB` -> `CMAC_REC_PICTURES`/
//!   `_EVERY`/`_GB`, `MUD_TIME_OF_DAY` -> `CMAC_TIME_OF_DAY` (the noon lock),
//!   `MUD_TITLE_STREAM_PROBE` -> `CMAC_VIEW_PROBE` (the "field of view" line).
//! - Settings the launcher's own choices give otherwise, on an AMD card only
//!   (so an NVIDIA player's run is as before, whatever an old Extra line
//!   holds): `MUD_RT_HOST` -> `CMAC_RT` (`1` hardware, `0` off),
//!   `MUD_FSR_FRAMEGEN` -> `CMAC_FRAME_GENERATION` (`0` off, else 2x),
//!   `MUD_PANEL` -> `CMAC_PERF_OVERLAY` (`small`, `0`/`off`, else medium),
//!   `MUD_LOG` -> `CMAC_LOG` (the AMD engine's `mudskipper_` targets as
//!   `cmac_`), and `CMAC_LOG_PLAIN=1` (logs without colour codes, as
//!   Mudskipper's own on that card).
//!
//! A `CMAC_` name typed beside wins (it is set after these).

use super::super::choices::{Maker, extra};

/// The `CMAC_` switches the typed `MUD_` names give on a card of `maker`:
/// name, value, why (for the launcher's output).
pub(super) fn of(text: &str, maker: Maker) -> Vec<(String, String, &'static str)> {
    let typed = extra(text);
    let mut out: Vec<(String, String, &'static str)> = Vec::new();
    let mut put = |k: &str, v: String, why: &'static str| {
        out.retain(|(n, _, _)| n != k);
        out.push((k.to_owned(), v, why));
    };
    const TOOL: &str = "a test tool's MUD_ name typed in the launcher";
    for (mud, cmac) in [
        ("MUD_KEYS", "CMAC_KEYS"),
        ("MUD_REC_AUTO", "CMAC_REC_AUTO"),
        ("MUD_REC_PICTURES", "CMAC_REC_PICTURES"),
        ("MUD_REC_PICTURES_EVERY", "CMAC_REC_PICTURES_EVERY"),
        ("MUD_REC_PICTURES_GB", "CMAC_REC_PICTURES_GB"),
        ("MUD_TIME_OF_DAY", "CMAC_TIME_OF_DAY"),
        ("MUD_TITLE_STREAM_PROBE", "CMAC_VIEW_PROBE"),
    ] {
        if let Some(v) = typed.get(mud) {
            put(cmac, v.clone(), TOOL);
        }
    }
    if typed.get("MUD_KEYS").is_some_and(|v| !v.is_empty()) {
        put("CMAC_LOG_PLAIN", "1".to_owned(), "scripted keys: a test run, its log read by the scripts");
    }
    if maker != Maker::Amd {
        return out;
    }
    const AMD: &str = "a MUD_ setting typed in the launcher, on an AMD card";
    put("CMAC_LOG_PLAIN", "1".to_owned(), "an AMD card: logs as Mudskipper's");
    if let Some(v) = typed.get("MUD_RT_HOST") {
        put("CMAC_RT", if off(v) { "off" } else { "hardware" }.to_owned(), AMD);
    }
    if let Some(v) = typed.get("MUD_FSR_FRAMEGEN") {
        put("CMAC_FRAME_GENERATION", if off(v) { "off" } else { "2x" }.to_owned(), AMD);
    }
    if let Some(v) = typed.get("MUD_PANEL") {
        let size = match v.trim().to_ascii_lowercase().as_str() {
            "small" | "mini" => "small",
            s if off(s) => "0",
            _ => "medium",
        };
        put("CMAC_PERF_OVERLAY", size.to_owned(), AMD);
    }
    if let Some(v) = typed.get("MUD_LOG").filter(|v| !v.trim().is_empty()) {
        put("CMAC_LOG", v.replace("mudskipper_", "cmac_"), AMD);
    }
    out
}

/// `0`, `off`, `false`, `no` or empty.
fn off(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "off" | "false" | "no")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(out: &'a [(String, String, &'static str)], k: &str) -> Option<&'a str> {
        out.iter().find(|(n, _, _)| n == k).map(|(_, v, _)| v.as_str())
    }

    /// The Extra line test-run.ps1 writes for a standing -Sway run.
    #[test]
    fn the_test_scripts_line_reaches_cmac() {
        let line = "MUD_SKIP_INTRO=1; MUD_KEYS=20:Enter,24:Enter,68-70:RightStickRight*0.25; MUD_PANEL=small; \
                    MUD_TIME_OF_DAY=12:00; MUD_REC_AUTO=1; MUD_REC_PICTURES=1; MUD_RT_HOST=1; MUD_FSR_FRAMEGEN=0; \
                    MUD_LOG=info,mudskipper_gpu::host=debug; MUD_TITLE_STREAM_PROBE=1";
        let amd = of(line, Maker::Amd);
        assert_eq!(get(&amd, "CMAC_KEYS"), Some("20:Enter,24:Enter,68-70:RightStickRight*0.25"));
        assert_eq!(get(&amd, "CMAC_TIME_OF_DAY"), Some("12:00"));
        assert_eq!(get(&amd, "CMAC_REC_AUTO"), Some("1"));
        assert_eq!(get(&amd, "CMAC_REC_PICTURES"), Some("1"));
        assert_eq!(get(&amd, "CMAC_VIEW_PROBE"), Some("1"));
        assert_eq!(get(&amd, "CMAC_LOG_PLAIN"), Some("1"));
        assert_eq!(get(&amd, "CMAC_RT"), Some("hardware"));
        assert_eq!(get(&amd, "CMAC_FRAME_GENERATION"), Some("off"));
        assert_eq!(get(&amd, "CMAC_PERF_OVERLAY"), Some("small"));
        assert_eq!(get(&amd, "CMAC_LOG"), Some("info,cmac_gpu::host=debug"));
        // Each once.
        assert_eq!(amd.iter().filter(|(n, _, _)| n == "CMAC_LOG_PLAIN").count(), 1);
    }

    /// On an NVIDIA card only the test tools: a player's run is as before.
    #[test]
    fn an_nvidia_card_gets_only_the_test_tools() {
        let nv = of("MUD_RT_HOST=0; MUD_PANEL=small; MUD_FSR_FRAMEGEN=0; MUD_LOG=debug; MUD_TIME_OF_DAY=12:00", Maker::NvidiaRtx);
        assert_eq!(nv.len(), 1);
        assert_eq!(get(&nv, "CMAC_TIME_OF_DAY"), Some("12:00"));
        assert!(of("", Maker::NvidiaRtx).is_empty());
        assert!(of("MUD_KEYS=", Maker::Other).iter().all(|(n, _, _)| n != "CMAC_LOG_PLAIN"));
    }
}
