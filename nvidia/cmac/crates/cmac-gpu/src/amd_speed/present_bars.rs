//! Order 66 roadmap row 9 (T12-P2, 2026-12-28): the present clears only the bars.
//!
//! Where the window is of another aspect than the picture (a framed window, or a 16:10 or 21:9
//! client), `crate::planes`'s scene draw puts the picture inside a viewport with black bars
//! around it, and clears the whole back buffer black first [read in code, `planes::draw`]. The
//! draw then writes every pixel inside the viewport, so clearing those is work thrown away. With
//! `CMAC_AMD_PRESENT_BARS` (AMD cards only, off by default) the clear covers only the two bars
//! ([`bars`]), each widened by a pixel into the picture so the rasterizer's own edge rule can never
//! leave an uncleared pixel (the draw writes over the widened pixel).
//!
//! Borderless or fullscreen at the picture's aspect has no bars: nothing here runs there, and the
//! item gains nothing there [read in code: `aspect_viewport` is `None` within 1%].
//!
//! Pricing (the roadmap's "cardzones split first"): with `CMAC_AMD_W0_COUNTERS` and
//! `CMAC_CARD_TIMES` on, the present's copy layer is split at the clear into [`CLEAR_ROW`] (the
//! clear alone) and [`AFTER_ROW`] (the picture's draw and what follows), whether this switch is on
//! or off, so an off and an on flight price the whole clear against the bars' clear. The three
//! rows together are the whole layer as before. A rect clear may lose the card's fast clear on
//! the bars [estimate, REPORT.md section D]: hence the switch stays off until a flight shows it.
//!
//! Black box: event `amd.present_bars` (926) and meta `present_bars.clears`, one a 5 s window with
//! a present that had bars, while the switch or the counters are on; the same as a log line.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use super::Switch;

/// The switch.
pub const SWITCH: &str = "CMAC_AMD_PRESENT_BARS";

static BARS: Switch = Switch::new(SWITCH);

/// Black-box code `amd.present_bars` (a spare of twin-frame's range).
pub const EV_PRESENT_BARS: u16 = 926;

/// The present's copy layer's row for its clear (`crate::cardzones::layer_mark`).
pub const CLEAR_ROW: &str = "layer: the present's copy: the bars' clear";
/// The row of what follows the clear: the picture's draw, the planes over it.
pub const AFTER_ROW: &str = "layer: the present's copy: the picture after the clear";

/// Whether the present clears only the bars (asked and an AMD card).
#[inline]
pub fn on() -> bool {
    BARS.on()
}

/// Whether the present's copy layer is split at the clear: the AMD counters on (an AMD card).
#[inline]
pub fn split_on() -> bool {
    super::w0::on()
}

/// The bars a viewport `vp` (`[x, y, width, height]`) leaves in a target of `size`, as two
/// `[left, top, right, bottom]` rects, each one pixel wider into the picture than the viewport's
/// edge (so no pixel the draw leaves is left uncleared). `None` when the viewport is not a
/// letterbox or a pillarbox over the whole other side, or the picture is too small to hold the
/// widened bars apart: then the whole target is cleared, as before. Pure.
pub fn bars(size: [u32; 2], vp: [f32; 4]) -> Option<[[i32; 4]; 2]> {
    let (w, h) = (i32::try_from(size[0]).ok()?, i32::try_from(size[1]).ok()?);
    let [x, y, vw, vh] = vp;
    if w == 0 || h == 0 || ![x, y, vw, vh].iter().all(|v| v.is_finite()) || vw <= 0.0 || vh <= 0.0 {
        return None;
    }
    let full_w = x <= 0.0 && x + vw >= w as f32;
    let full_h = y <= 0.0 && y + vh >= h as f32;
    let near = |v: f32| v.ceil() as i32 + 1;
    let far = |v: f32| v.floor() as i32 - 1;
    if full_w && !full_h {
        let (top, bottom) = (near(y).clamp(0, h), far(y + vh).clamp(0, h));
        (top < bottom).then_some([[0, 0, w, top], [0, bottom, w, h]])
    } else if full_h && !full_w {
        let (left, right) = (near(x).clamp(0, w), far(x + vw).clamp(0, w));
        (left < right).then_some([[0, 0, left, h], [right, 0, w, h]])
    } else {
        None
    }
}

/// The pixels of two rects.
pub fn pixels(rects: &[[i32; 4]; 2]) -> u64 {
    rects.iter().map(|r| u64::from((r[2] - r[0]).max(0) as u32) * u64::from((r[3] - r[1]).max(0) as u32)).sum()
}

static BARS_CLEARS: AtomicU64 = AtomicU64::new(0);
static WHOLE_CLEARS: AtomicU64 = AtomicU64::new(0);
static LAST_PIXELS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static WINDOW: Mutex<Option<Instant>> = Mutex::new(None);

/// A present's clear around a viewport: of the bars only (`bar_pixels` `Some`) or of the whole
/// target. Counted, and the 5 s line said, only while the switch or the counters are on.
pub fn cleared(bar_pixels: Option<u64>) {
    let switch = on();
    if !switch && !split_on() {
        return;
    }
    match bar_pixels {
        Some(p) => {
            BARS_CLEARS.fetch_add(1, Relaxed);
            LAST_PIXELS.store(p, Relaxed);
        }
        None => {
            WHOLE_CLEARS.fetch_add(1, Relaxed);
        }
    }
    let frames = FRAMES.fetch_add(1, Relaxed) + 1;
    let now = Instant::now();
    let due = {
        let mut at = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        match *at {
            Some(t) if now.duration_since(t) < Duration::from_secs(5) => false,
            _ => {
                *at = Some(now);
                true
            }
        }
    };
    if due {
        FRAMES.store(0, Relaxed);
        let (b, wh, px) = (BARS_CLEARS.load(Relaxed), WHOLE_CLEARS.load(Relaxed), LAST_PIXELS.load(Relaxed));
        let text = line(switch, b, wh, px, frames);
        tracing::info!("{text}");
        super::event(EV_PRESENT_BARS, u16::from(switch), [b, wh, px, frames]);
        super::meta("present_bars.clears", &text);
    }
}

/// The 5 s line. Pure.
pub fn line(switch: bool, bars: u64, whole: u64, pixels: u64, frames: u64) -> String {
    format!(
        "present bars ({SWITCH} {}): clears of the bars only {bars}, of the whole target {whole}, \
         last bars {pixels} px, {frames} presents with bars this window (card ms: the cardzones rows \
         \"{CLEAR_ROW}\" and \"{AFTER_ROW}\")",
        if switch { "on" } else { "off" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_bars_are_widened_by_a_pixel() {
        // 16:9 picture in a 16:10 window: y 108, height 1944 of 2160.
        let r = bars([3840, 2160], [0.0, 108.0, 3840.0, 1944.0]).unwrap();
        assert_eq!(r, [[0, 0, 3840, 109], [0, 2051, 3840, 2160]]);
        // Fractional edges: every row whose centre is outside [y, y + h) is inside a bar.
        let (y, vh) = (0.9f32, 16.2f32);
        let r = bars([32, 18], [0.0, y, 32.0, vh]).unwrap();
        for row in 0..18 {
            let centre = row as f32 + 0.5;
            if centre < y || centre >= y + vh {
                assert!(row < r[0][3] || row >= r[1][1], "row {row} left uncleared");
            }
        }
    }

    #[test]
    fn pillarbox_bars_and_whole_fallbacks() {
        let r = bars([3840, 2160], [520.0, 0.0, 2800.0, 2160.0]).unwrap();
        assert_eq!(r, [[0, 0, 521, 2160], [3319, 0, 3840, 2160]]);
        assert_eq!(pixels(&r), (521 + 521) * 2160);
        // The whole target, an inset on both sides, a tiny picture: whole clear.
        assert_eq!(bars([100, 100], [0.0, 0.0, 100.0, 100.0]), None);
        assert_eq!(bars([100, 100], [10.0, 10.0, 80.0, 80.0]), None);
        assert_eq!(bars([100, 100], [0.0, 49.5, 100.0, 1.0]), None);
        assert_eq!(bars([0, 100], [0.0, 10.0, 0.0, 80.0]), None);
    }

    #[test]
    fn off_on_another_card_whatever_is_asked() {
        // NVIDIA no-change: the switch is never on on another card, so the whole clear stays.
        assert!(!super::super::on_for(true, false));
        assert!(super::super::test_card(false, || !on()));
        assert!(super::super::plan_code(EV_PRESENT_BARS));
    }

    #[test]
    fn the_line_names_its_switch_and_rows() {
        let l = line(true, 3, 1, 100, 300);
        assert!(l.contains(SWITCH) && l.contains(CLEAR_ROW) && l.contains(AFTER_ROW) && l.contains(" on)"));
    }
}
