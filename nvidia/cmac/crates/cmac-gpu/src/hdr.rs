//! HDR10 presentation, on by default where the Windows display is in HDR
//! mode (`CMAC_HDR=0` or the menu's `hdr = off` turns it off, for the next
//! start): queries the host display's HDR luminance
//! via `IDXGIOutput6::GetDesc1` for `XDisplayTryEnableHdrMode` and configures
//! the swap chain color space (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`).
//!
//! Ported from Darner (`host/hdr.rs`, GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3,
};
use windows::core::Interface;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// The menu's choice (`hdr` in `settings.ini`): 0 not given, 1 off, 2 on.
static ASKED: AtomicU8 = AtomicU8::new(0);

/// The menu's choice for this start (`cmac_hle::settings`), before the
/// title asks for HDR mode.
pub fn ask(on: bool) {
    ASKED.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}

/// cmac's HDR rows (`hdr`, `hdr_paper_white`, `hdr_peak_nits`, its v1.3.1
/// release candidate) are not offered here: HDR stays removed on both
/// engines (Round 5 R5-5, 2026-12-07). These keep cmac's settings code
/// building and do nothing (merged 2026-12-09).
pub fn ask_hdr(_on: Option<bool>) {}

/// See [`ask_hdr`]: not offered (2026-12-09).
pub fn ask_paper_white(_nits: Option<f32>) {}

/// See [`ask_hdr`]: not offered (2026-12-09).
pub fn ask_max_nits(_nits: Option<f32>) {}

/// Whether HDR10 is wanted where the display has it. HDR removed as an option
/// (Round 5 R5-5, 2026-12-07, with Mudskipper's `MUD_HDR`): off, and the
/// menu's choice no longer reaches it; `CMAC_HDR=1` (or `DARNER_HDR=1`) is
/// read only in diagnostics builds, so the code stays compiled but no player
/// reaches it until the user decides on deleting it. (Before: `CMAC_HDR`
/// `0`/`1` if set, else the menu's choice, else on.)
pub fn hdr_enabled() -> bool {
    let var = |name| std::env::var(name).ok();
    hdr_asked(cfg!(feature = "diagnostics"), var("CMAC_HDR").or_else(|| var("DARNER_HDR")).as_deref())
}

/// Whether HDR10 is asked for: only in a diagnostics build, and only by `1`
/// (R5-5, 2026-12-07; the twin of Mudskipper's `live::hdr_asked`).
fn hdr_asked(diagnostics: bool, said: Option<&str>) -> bool {
    // (Upstream's `asked_on` reads the value since the R5-3 merge, 2026-12-07.)
    diagnostics && said.is_some_and(asked_on)
}

/// The menu's line for the option.
pub fn status() -> String {
    if hdr_active() {
        "HDR10 is shown.".to_owned()
    } else if PICTURE_SDR.load(Ordering::Relaxed) || remembered() {
        // (2026-12-07: the picture stayed SDR though the game was told HDR.)
        "SDR: the game's picture here is not HDR10, so it is shown in SDR.".to_owned()
    } else if !hdr_enabled() {
        "Off: SDR.".to_owned()
    } else {
        "SDR now (the display is not in HDR mode, or the game started without it).".to_owned()
    }
}

/// Whether a `CMAC_HDR` value asks for HDR10: `1`, the spaces around it
/// left out (a cmd line's `set CMAC_HDR=1 && ...` leaves `1 `, which kept
/// HDR off with nothing said), as `CMAC_HDR_PAPER_WHITE` is read.
fn asked_on(value: &str) -> bool {
    value.trim() == "1"
}

#[cfg(test)]
mod tests {
    use super::asked_on;

    #[test]
    fn hdr_is_asked_for_by_1_with_spaces_around_it() {
        // `set CMAC_HDR=1 && cmac.exe ...` in cmd leaves `1 `.
        for v in ["1", "1 ", " 1", "\t1\r\n"] {
            assert!(asked_on(v), "{v:?} asks for HDR");
        }
        for v in ["", "0", " 0 ", "10", "on"] {
            assert!(!asked_on(v), "{v:?} does not");
        }
    }
}

/// Whether the swap chain is currently presenting in HDR10 (PQ / BT.2020).
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

/// The paper white DLSS 5 neural rendering works to (`crate::dlss::nr`):
/// the run's own, never a live change, so the model's input and history
/// keep one exposure (vodka 0.7.7, 2026-12-19).
pub(crate) fn scene_paper_white() -> f32 {
    paper_white()
}

/// SDR UI paper white brightness in nits on an HDR10 output (`CMAC_HDR_PAPER_WHITE`, 80..=500, default 150).
pub fn paper_white() -> f32 {
    static NITS: OnceLock<f32> = OnceLock::new();
    *NITS.get_or_init(|| {
        std::env::var("CMAC_HDR_PAPER_WHITE")
            .or_else(|_| std::env::var("DARNER_HDR_PAPER_WHITE"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(150.0)
            .clamp(80.0, 500.0)
    })
}

fn output_desc() -> Option<DXGI_OUTPUT_DESC1> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = factory.EnumAdapters1(0).ok()?;
        let output = adapter.EnumOutputs(0).ok()?;
        let output6: IDXGIOutput6 = output.cast().ok()?;
        output6.GetDesc1().ok()
    }
}

/// Host display HDR luminance `[min, max, max_full_frame]` in nits when
/// HDR10 is wanted ([`hdr_enabled`]) and the Windows display is in HDR mode.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc() else {
            tracing::warn!("HDR: could not query DXGI output; falling back to SDR");
            return None;
        };
        tracing::info!(
            color_space = d.ColorSpace.0,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR display output queried via DXGI"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::info!(
                color_space = d.ColorSpace.0,
                "HDR: Windows display is not in HDR mode; falling back to SDR"
            );
            return None;
        }
        let override_max = std::env::var("CMAC_HDR_MAX_NITS")
            .or_else(|_| std::env::var("DARNER_HDR_MAX_NITS"))
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map(|n| n.clamp(200.0, 10_000.0));
        let min = if d.MinLuminance > 0.0 && d.MinLuminance.is_finite() {
            d.MinLuminance
        } else {
            0.001
        };
        let mut max = if d.MaxLuminance > 100.0 && d.MaxLuminance.is_finite() {
            d.MaxLuminance
        } else {
            1000.0
        };
        let mut max_full = if d.MaxFullFrameLuminance > 100.0 && d.MaxFullFrameLuminance.is_finite() {
            d.MaxFullFrameLuminance
        } else {
            max
        };
        if let Some(m) = override_max {
            max = m;
            max_full = max_full.min(m);
        }
        Some([min, max, max_full])
    })
}

// The title told HDR while its picture stays SDR (added 2026-12-07, both
// engines alike: Mudskipper's `hdr.rs` has the same). On the user's PC the
// display is in HDR mode, so the title was told HDR10 and made its picture
// for it, but it presented an 8-bit picture (R8G8B8A8) all along: the swap
// chain never took HDR10 (that needs 10-bit buffers, `apply_swap_chain`) and
// the HDR-made picture was shown as SDR, flat and grey ("why does the game
// look so washed out"). The older cmac had no HDR and looked right.

/// How long the title may present a picture that is not 10-bit after being
/// told HDR before it is told SDR instead: long enough for a start-up
/// picture before an HDR one.
const SDR_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// Since when the title, told HDR, has presented only pictures that are not
/// 10-bit ([`presented`]).
static NOT_TEN_BIT_SINCE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// The title's picture stayed SDR though it was told HDR ([`presented`]).
static PICTURE_SDR: AtomicBool = AtomicBool::new(false);

/// One step of [`presented`]: since when the pictures were not 10-bit, and
/// whether that has gone on for [`SDR_FOR`].
fn sdr_step(since: Option<std::time::Instant>, ten_bit: bool, now: std::time::Instant) -> (Option<std::time::Instant>, bool) {
    if ten_bit {
        return (None, false);
    }
    let since = since.unwrap_or(now);
    (Some(since), now.duration_since(since) >= SDR_FOR)
}

/// Called with every presented picture's format. Where the title was told
/// HDR and its pictures are still not 10-bit after [`SDR_FOR`], the title
/// is told SDR from then on ([`for_title`]; it asks again as it runs) and so
/// is every later start of this cmac ([`remember`]).
pub(crate) fn presented(format: DXGI_FORMAT) {
    if PICTURE_SDR.load(Ordering::Relaxed) || display_info().is_none() {
        return;
    }
    let mut since = NOT_TEN_BIT_SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let (now_since, sdr) = sdr_step(*since, format == DXGI_FORMAT_R10G10B10A2_UNORM, std::time::Instant::now());
    *since = now_since;
    if sdr && !PICTURE_SDR.swap(true, Ordering::Relaxed) {
        remember();
        tracing::warn!(
            format = format.0,
            "HDR: the game was told HDR10 but its picture is not 10-bit, so it would look washed out; it is told SDR from now on, and on later starts"
        );
    }
}

/// What the title is told when it asks for HDR mode: [`display_info`],
/// unless its picture stayed SDR in this start or an earlier one of this
/// cmac ([`presented`]); then SDR (`None`).
pub fn for_title() -> Option<[f32; 3]> {
    if PICTURE_SDR.load(Ordering::Relaxed) || remembered() {
        return None;
    }
    display_info()
}

/// Where an earlier start noted that the picture stayed SDR: beside this
/// cmac (the launcher unpacks each cmac build into a folder of its own).
fn marker() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("hdr-picture-sdr.txt"))
}

/// This cmac build: its size and time, so a new build asks again.
fn this_build() -> String {
    std::env::current_exe()
        .and_then(std::fs::metadata)
        .map(|m| format!("{} {:?}", m.len(), m.modified().ok()))
        .unwrap_or_default()
}

fn remember() {
    if let Some(path) = marker() {
        let _ = std::fs::write(path, this_build());
    }
}

/// Whether an earlier start of this cmac build saw the picture stay SDR.
fn remembered() -> bool {
    static SEEN: OnceLock<bool> = OnceLock::new();
    *SEEN.get_or_init(|| {
        let seen = marker().and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|b| !b.is_empty() && b == this_build());
        if seen {
            tracing::info!("HDR: an earlier start saw the game's picture stay SDR though told HDR10; the game is told SDR");
        }
        seen
    })
}

/// Configures the swap chain color space for HDR10 when it is wanted
/// and the back buffer is 10-bit (`DXGI_FORMAT_R10G10B10A2_UNORM`).
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    let want_hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let cs = if want_hdr {
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
    } else {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
    };
    let ok = unsafe { swap_chain.SetColorSpace1(cs) }.is_ok();
    HDR_ACTIVE.store(want_hdr && ok, Ordering::Relaxed);
    if want_hdr {
        if ok {
            tracing::info!("swap chain: HDR10 (DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) active");
        } else {
            tracing::warn!("swap chain: SetColorSpace1(HDR10) failed; presenting SDR");
        }
    }
}

#[cfg(test)]
// (Named apart from upstream's `tests` in the R5-3 merge, 2026-12-07.)
mod our_tests {
    use super::*;

    /// HDR is no option (Round 5 R5-5, 2026-12-07): off, whatever the menu
    /// said; only a diagnostics build with `CMAC_HDR=1` asks for it.
    #[test]
    fn hdr_is_asked_for_only_in_a_diagnostics_build() {
        assert!(!hdr_asked(false, None));
        assert!(!hdr_asked(false, Some("1")), "a player's build never shows HDR");
        assert!(!hdr_asked(true, None));
        assert!(!hdr_asked(true, Some("0")));
        assert!(hdr_asked(true, Some(" 1 ")));
    }

    /// A title told HDR gets SDR once its pictures have stayed 8-bit for
    /// [`SDR_FOR`]; a 10-bit picture starts the count again (2026-12-07).
    #[test]
    fn a_title_told_hdr_gets_sdr_once_its_picture_stays_8_bit() {
        let t0 = std::time::Instant::now();
        let (since, sdr) = sdr_step(None, false, t0);
        assert_eq!((since, sdr), (Some(t0), false));
        assert!(!sdr_step(since, false, t0 + SDR_FOR / 2).1, "not yet");
        assert!(sdr_step(since, false, t0 + SDR_FOR).1, "8-bit for the whole time: SDR");
        assert_eq!(sdr_step(since, true, t0 + SDR_FOR), (None, false), "a 10-bit picture: HDR shown, count again");
    }
}
