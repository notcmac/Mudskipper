//! HDR10 presentation where the display is in HDR mode, with `MUD_HDR=1`,
//! the launcher's HDR row or F1 Display "HDR" for the next start (on by default again since 2026-12-07 at the user's word, as in the previous build; off from the 2026-12-06 evening merge, plan rule 1:
//! Mudskipper(1) had it on by itself).
//! Ported from larp
//! (`larp_gpu::hdr`, after Darner's `host/hdr.rs`, GPL-3.0-or-later) and
//! cnf-amd (`planes.rs`, the interface plane's paper white).
//!
//! The title asks the system for HDR mode (`XDisplayTryEnableHdrMode`,
//! `mudskipper_hle`'s display module): with the switch on (`MUD_HDR=1`) and the Windows
//! display in HDR (its colour space PQ / BT.2020), it is told yes, with the
//! display's luminance ([`display_info`]), and renders its picture in HDR10
//! (PQ-encoded BT.2020, 10 bits a channel). The swap chain then takes that
//! colour space ([`apply_swap_chain`]) when its buffers are 10-bit. On an
//! SDR display the title is told no, whatever the switch says, and nothing
//! changes.
//!
//! What we draw over the title's picture is SDR (sRGB): our overlay and a
//! second interface plane are put into PQ at the paper white
//! ([`paper_white`], `MUD_HDR_PAPER_WHITE`, F1 Display, live), the
//! brightness of SDR white on the HDR screen. The exposure pass is left out
//! while HDR is shown (its factor is for gamma-encoded light).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;

use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether HDR10 is wanted where the display has it (`MUD_HDR=1`, or the
/// menu turned it on for this start; off by default, plan rule 1).
pub fn wanted() -> bool {
    crate::live::HDR.start()
}

/// Whether the swap chain shows HDR10 now (PQ / BT.2020).
pub fn active() -> bool {
    ACTIVE.load(Relaxed)
}

/// SDR white on the HDR screen, in nits (`MUD_HDR_PAPER_WHITE`, 80 to
/// 500, 200 by default; F1 Display, live).
pub(crate) fn paper_white() -> f32 {
    crate::live::HDR_PAPER_WHITE.get().clamp(80.0, 500.0)
}

/// The output the title's window is on, else the first adapter's first.
fn output() -> Option<IDXGIOutput6> {
    // SAFETY: plain DXGI calls.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let window = crate::host::title_window();
        let monitor = window.map(|w| {
            windows::Win32::Graphics::Gdi::MonitorFromWindow(w, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY)
        });
        let mut first = None;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                if let Ok(desc) = output.GetDesc()
                    && monitor.is_some_and(|m| m == desc.Monitor)
                {
                    return output.cast().ok();
                }
                if first.is_none() {
                    first = output.cast().ok();
                }
                o += 1;
            }
            a += 1;
        }
        first
    }
}

/// The display's luminance `[min, max, max over the whole frame]` in nits
/// for the title, when HDR10 is wanted and the Windows display is in
/// HDR mode; `None` otherwise (SDR, as without the switch). Asked once.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !wanted() {
            return None;
        }
        // SAFETY: a plain query.
        let Some(d) = output().and_then(|o| unsafe { o.GetDesc1() }.ok()) else {
            tracing::warn!("HDR (MUD_HDR): the display could not be asked; SDR");
            return None;
        };
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::info!(
                color_space = d.ColorSpace.0,
                "HDR (MUD_HDR): the Windows display is not in HDR mode (Settings, Display, Use HDR); SDR"
            );
            return None;
        }
        let info = luminance(d.MinLuminance, d.MaxLuminance, d.MaxFullFrameLuminance, max_override());
        tracing::info!(
            min_nits = info[0],
            peak_nits = info[1],
            full_frame_nits = info[2],
            paper_white = paper_white(),
            "HDR (MUD_HDR): the display is in HDR mode; the game is told it may render HDR10"
        );
        Some(info)
    })
}

/// `MUD_HDR_MAX_NITS`: the peak to tell the title instead of the display's
/// (200 to 10,000).
fn max_override() -> Option<f32> {
    std::env::var("MUD_HDR_MAX_NITS").ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).map(|n| n.clamp(200.0, 10_000.0))
}

/// The luminance the title is told: the display's where it says something
/// usable, else 0.001, 1,000 and the peak; a peak asked for caps both.
fn luminance(min: f32, max: f32, full: f32, asked: Option<f32>) -> [f32; 3] {
    let min = if min > 0.0 && min.is_finite() { min } else { 0.001 };
    let mut max = if max > 100.0 && max.is_finite() { max } else { 1000.0 };
    let mut full = if full > 100.0 && full.is_finite() { full } else { max };
    if let Some(m) = asked {
        max = m;
        full = full.min(m);
    }
    [min, max, full]
}

/// The swap chain's colour space for buffers of `format`: HDR10 when the
/// title was told HDR and the buffers are 10-bit, else SDR (as without the
/// switch). Called when the swap chain is made and when its buffers change.
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    if !wanted() {
        return;
    }
    let hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let space = if hdr { DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 } else { DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 };
    // SAFETY: a plain call on a live swap chain.
    let set = unsafe { swap_chain.SetColorSpace1(space) }.is_ok();
    let was = ACTIVE.swap(hdr && set, Relaxed);
    if was != (hdr && set) || (hdr && !set) {
        if hdr && set {
            tracing::info!("HDR (MUD_HDR): the swap chain shows HDR10 (PQ, BT.2020)");
        } else if hdr {
            tracing::warn!("HDR (MUD_HDR): the swap chain refused HDR10; SDR");
        } else {
            tracing::info!(format = format.0, "HDR (MUD_HDR): the swap chain's buffers are not 10-bit; SDR");
        }
    }
}

/// HLSL: sRGB-encoded colour (BT.709) to PQ-encoded BT.2020 at
/// `paper_white` nits for white, and PQ to nits and back (for `concat!`).
#[macro_export]
#[doc(hidden)]
macro_rules! pq_hlsl {
    () => {
        r#"
float3 pq_to_nits(float3 pq) {
    float3 p = pow(max(pq, 0.0), 1.0 / 78.84375);
    float3 num = max(p - 0.8359375, 0.0);
    float3 den = max(18.8515625 - 18.6875 * p, 1e-6);
    return pow(num / den, 1.0 / 0.1593017578125) * 10000.0;
}
float3 nits_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
float3 srgb_to_linear(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}
float3 bt709_to_bt2020(float3 c) {
    return float3(
        0.6274039 * c.r + 0.3292830 * c.g + 0.0433131 * c.b,
        0.0690973 * c.r + 0.9195404 * c.g + 0.0113623 * c.b,
        0.0163914 * c.r + 0.0880133 * c.g + 0.8955953 * c.b);
}
float3 sdr_nits(float3 srgb, float paper_white) {
    return bt709_to_bt2020(srgb_to_linear(saturate(srgb))) * paper_white;
}
"#
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_is_told_usable_luminance() {
        assert_eq!(luminance(0.05, 1500.0, 600.0, None), [0.05, 1500.0, 600.0]);
        // A display that says nothing usable.
        assert_eq!(luminance(0.0, 0.0, 0.0, None), [0.001, 1000.0, 1000.0]);
        // A peak asked for caps both.
        assert_eq!(luminance(0.05, 1500.0, 1200.0, Some(800.0)), [0.05, 800.0, 800.0]);
    }
}
