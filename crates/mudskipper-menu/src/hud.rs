//! One look for both engines' overlays (plan UI-8b, made 2026-12-07): the
//! panels' colours and where each panel goes, so that Mudskipper's panels
//! (egui, `mudskipper-gpu` `overlay/ui.rs`) and larp's (drawn into pixels,
//! `larp-gpu` `overlay.rs`) look and sit the same.
//!
//! The places, the same on both engines:
//! - top left: the performance panel (F3);
//! - top middle: the start-up card ("Compiling pipelines N / M") and the
//!   compile in play;
//! - top right: the one corner line (the recording, the timed test, the
//!   pictures) and the system specs (F5), as before UI-8b (put back on
//!   2026-12-07, the user's word: the fps and specs panels "as it was
//!   before"; bottom right is kept for a later panel, no engine uses it).

/// A panel's background (Mudskipper's HUD glass), and how solid it is
/// where the engine can blend (Mudskipper; larp's panels are solid).
pub const PANEL: [u8; 3] = [22, 13, 36];
pub const PANEL_ALPHA: u8 = 224;
/// The panels' hairline edge: white at 44 / 255 over [`PANEL`].
pub const EDGE: [u8; 3] = [62, 55, 74];
pub const TEXT: [u8; 3] = [246, 242, 250];
pub const DIM: [u8; 3] = [176, 162, 194];
pub const AMBER: [u8; 3] = [255, 198, 96];
pub const TEAL: [u8; 3] = [68, 218, 202];
/// The recording's mark.
pub const REC: [u8; 3] = [255, 70, 70];
/// Between a corner panel and the output's edges, in pixels.
pub const INSET: u32 = 16;

/// Where a panel goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The performance panel.
    TopLeft,
    /// The start-up card and the compile in play.
    TopMiddle,
    /// The corner line: the recording, the timed test, the pictures.
    TopRight,
    /// The system specs.
    BottomRight,
}

/// The top left pixel of a `size` panel at `spot` on a `screen` output,
/// `inset` from its edges; `None` where it does not fit.
pub fn at(spot: Spot, screen: (u32, u32), size: (u32, u32), inset: u32) -> Option<(u32, u32)> {
    let (sw, sh) = screen;
    let (w, h) = size;
    if w + inset > sw || h + inset > sh {
        return None;
    }
    Some(match spot {
        Spot::TopLeft => (inset, inset),
        Spot::TopMiddle => ((sw - w) / 2, inset),
        Spot::TopRight => (sw - w - inset, inset),
        Spot::BottomRight => (sw - w - inset, sh - h - inset),
    })
}

/// The recording's mark: "REC 01:23" after `seconds`.
pub fn rec_text(seconds: u64) -> String {
    format!("REC {:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_sit_in_their_places() {
        let screen = (1920, 1080);
        assert_eq!(at(Spot::TopLeft, screen, (200, 100), INSET), Some((16, 16)));
        assert_eq!(at(Spot::TopMiddle, screen, (300, 60), INSET), Some((810, 16)));
        assert_eq!(at(Spot::TopRight, screen, (200, 30), INSET), Some((1704, 16)));
        assert_eq!(at(Spot::BottomRight, screen, (300, 200), INSET), Some((1604, 864)));
        assert_eq!(at(Spot::BottomRight, (100, 100), (300, 200), INSET), None);
    }

    #[test]
    fn the_recording_reads_minutes_and_seconds() {
        assert_eq!(rec_text(83), "REC 01:23");
        assert_eq!(rec_text(0), "REC 00:00");
    }
}
