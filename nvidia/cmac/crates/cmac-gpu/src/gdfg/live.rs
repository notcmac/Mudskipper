//! GDFG's switches (ported from Mudskipper's AMD engine, its `live` frame-generation switches): the same names
//! and defaults as there (`MUD_FRAMEGEN_*`, each also as `CMAC_GDFG_*` with the same suffix, which wins), read
//! once at first use. Every rule is on by default as in the AMD engine's release the user called perfect; the
//! debug view (`MUD_FRAMEGEN_VIEW`) is 0. What each does is said where the passes read it (`crate::gdfg`).

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};

/// The value of `MUD_FRAMEGEN_<suffix>`, or of `CMAC_GDFG_<suffix>` where that is set.
fn value(name: &str) -> Option<String> {
    let suffix = name.strip_prefix("MUD_FRAMEGEN_").unwrap_or(name);
    std::env::var(format!("CMAC_GDFG_{suffix}")).ok().or_else(|| std::env::var(name).ok())
}

/// An on/off switch, on unless `0` or `off`.
pub(crate) struct LiveBool {
    pub(crate) name: &'static str,
    /// 0 not read; 1 off; 2 on.
    state: AtomicU8,
}

impl LiveBool {
    pub(crate) const fn new(name: &'static str) -> LiveBool {
        LiveBool { name, state: AtomicU8::new(0) }
    }

    pub(crate) fn get(&self) -> bool {
        match self.state.load(Relaxed) {
            0 => {
                let on = value(self.name).is_none_or(|v| !matches!(v.trim(), "0" | "off"));
                self.state.store(1 + u8::from(on), Relaxed);
                on
            }
            s => s == 2,
        }
    }
}

/// A number, with its default and range.
pub(crate) struct LiveF32 {
    pub(crate) name: &'static str,
    parse: fn(&str) -> Option<f32>,
    default: f32,
    /// The f32's bits; `u32::MAX`: not read.
    bits: AtomicU32,
}

impl LiveF32 {
    pub(crate) const fn new(name: &'static str, parse: fn(&str) -> Option<f32>, default: f32) -> LiveF32 {
        LiveF32 { name, parse, default, bits: AtomicU32::new(u32::MAX) }
    }

    pub(crate) fn get(&self) -> f32 {
        match self.bits.load(Relaxed) {
            u32::MAX => {
                let v = value(self.name).and_then(|v| (self.parse)(v.trim())).unwrap_or(self.default);
                self.bits.store(v.to_bits(), Relaxed);
                v
            }
            bits => f32::from_bits(bits),
        }
    }
}

/// A stencil mask: decimal or `0x` hex, 0 to 255.
fn parse_mask(v: &str) -> Option<f32> {
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16).ok(),
        None => v.parse().ok(),
    }
    .map(f32::from)
}

fn parse_view(v: &str) -> Option<f32> {
    v.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 7.0).round())
}

/// The in-between frames by the game's motion vectors (on: GDFG generates; off: the frames as they are).
pub(crate) static FRAMEGEN_VECTORS: LiveBool = LiveBool::new("MUD_FRAMEGEN_VECTORS");
/// Depth checks (FG3).
pub(crate) static FRAMEGEN_DEPTH: LiveBool = LiveBool::new("MUD_FRAMEGEN_DEPTH");
/// Motion checks with the depth checks (FG3c).
pub(crate) static FRAMEGEN_SAME_MOTION: LiveBool = LiveBool::new("MUD_FRAMEGEN_SAME_MOTION");
/// The edge light correction (FG3d).
pub(crate) static FRAMEGEN_EDGE_LIGHT: LiveBool = LiveBool::new("MUD_FRAMEGEN_EDGE_LIGHT");
/// Picture checks (FG3e).
pub(crate) static FRAMEGEN_PICTURE: LiveBool = LiveBool::new("MUD_FRAMEGEN_PICTURE");
/// The edge band moved by this frame's motion at the edge (FG3e).
pub(crate) static FRAMEGEN_EDGE_MOTION: LiveBool = LiveBool::new("MUD_FRAMEGEN_EDGE_MOTION");
/// The motion path (a curve, not a line).
pub(crate) static FRAMEGEN_PATH: LiveBool = LiveBool::new("MUD_FRAMEGEN_PATH");
/// Stencil classes.
pub(crate) static FRAMEGEN_STENCIL: LiveBool = LiveBool::new("MUD_FRAMEGEN_STENCIL");
/// The stencil bits that make a class (0x47 by default, as the AMD engine's since 2026-12-12).
pub(crate) static FRAMEGEN_STENCIL_MASK: LiveF32 = LiveF32::new("MUD_FRAMEGEN_STENCIL_MASK", parse_mask, 71.0);
/// The reactive and transparency masks (where given).
pub(crate) static FRAMEGEN_REACTIVE: LiveBool = LiveBool::new("MUD_FRAMEGEN_REACTIVE");
/// Stricter blending with speed.
pub(crate) static FRAMEGEN_SPEED_STRICT: LiveBool = LiveBool::new("MUD_FRAMEGEN_SPEED_STRICT");
/// The background filled behind fast things.
pub(crate) static FRAMEGEN_BACKFILL: LiveBool = LiveBool::new("MUD_FRAMEGEN_BACKFILL");
/// The wide search for fast motion.
pub(crate) static FRAMEGEN_WIDE_SEARCH: LiveBool = LiveBool::new("MUD_FRAMEGEN_WIDE_SEARCH");
/// The stash's depth as log2 of nearness.
pub(crate) static FRAMEGEN_DEPTH_LOG: LiveBool = LiveBool::new("MUD_FRAMEGEN_DEPTH_LOG");
/// The perspective-correct place at the in-between time.
pub(crate) static FRAMEGEN_PERSPECTIVE: LiveBool = LiveBool::new("MUD_FRAMEGEN_PERSPECTIVE");
/// Three real frames.
pub(crate) static FRAMEGEN_THREE: LiveBool = LiveBool::new("MUD_FRAMEGEN_THREE");
/// Camera cuts the game does not flag.
pub(crate) static FRAMEGEN_CUT_DETECT: LiveBool = LiveBool::new("MUD_FRAMEGEN_CUT_DETECT");
/// A debug view in place of the in-between frames (0 off; 1 to 7 as the AMD engine's).
pub(crate) static FRAMEGEN_VIEW: LiveF32 = LiveF32::new("MUD_FRAMEGEN_VIEW", parse_view, 0.0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mask_reads_hex_and_decimal() {
        assert_eq!(parse_mask("0x47"), Some(71.0));
        assert_eq!(parse_mask("255"), Some(255.0));
        assert_eq!(parse_mask("256"), None);
        assert_eq!(parse_view("9"), Some(7.0));
    }
}
