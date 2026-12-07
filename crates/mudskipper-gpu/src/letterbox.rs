//! Black bars in a framed window whose proportions are not the picture's
//! (`MUD_LETTERBOX_WINDOW=1`, off by default: the picture is stretched to
//! the window, as before). From larp's `aspect_viewport_for` (larp-github
//! deb2a0d, `larp-gpu/src/planes.rs`, GPL-3.0-or-later), done here with the
//! borderless path's buffers (`host.rs` `pillarbox`) in place of a scaled
//! draw.
//!
//! The swap chain's buffers take the window's proportions, the picture at
//! its own size in their middle and black around it; the window stretches
//! the buffers to its client area evenly, so a 16:9 picture keeps square
//! pixels with bars on a 16:10, 21:9 or 32:9 window. The buffers are then
//! larger than the picture (7680x2160 for a 4K picture in a 32:9 window):
//! more memory for them, only with the switch on.

use std::sync::OnceLock;

/// Whether a framed window's picture keeps its proportions.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("MUD_LETTERBOX_WINDOW").is_some_and(|v| v == "1");
        if on {
            tracing::info!("a framed window's picture keeps its proportions, with black bars (MUD_LETTERBOX_WINDOW)");
        }
        on
    })
}

/// The largest side of a texture.
const MAX_SIDE: u64 = 16_384;

/// For the picture `image` in a window of client area `client`: the
/// buffers' size, of the window's proportions, and where the picture's top
/// left corner goes in them; `None` where the proportions are the same to
/// 1% (every 16:9 window), the window has no client area, or the buffers
/// would be larger than a texture can be.
pub(crate) fn framed(image: (u32, u32), client: (u32, u32)) -> Option<((u32, u32), (u32, u32))> {
    let (iw, ih) = (u64::from(image.0), u64::from(image.1));
    let (cw, ch) = (u64::from(client.0), u64::from(client.1));
    if iw == 0 || ih == 0 || cw == 0 || ch == 0 {
        return None;
    }
    // The proportions' difference, relative to the picture's: cw/ch against iw/ih.
    let (window, picture) = (cw * ih, iw * ch);
    if window.abs_diff(picture) * 100 < picture {
        return None;
    }
    let (bw, bh) = if window > picture {
        // Wider (21:9, 32:9): bars left and right.
        ((ih * cw).div_ceil(ch).max(iw), ih)
    } else {
        // Taller (16:10): bars above and below.
        (iw, (iw * ch).div_ceil(cw).max(ih))
    };
    if bw > MAX_SIDE || bh > MAX_SIDE {
        return None;
    }
    let at = ((bw - iw) / 2, (bh - ih) / 2);
    Some(((bw as u32, bh as u32), (at.0 as u32, at.1 as u32)))
}

#[cfg(test)]
mod tests {
    use super::framed;

    #[test]
    fn the_buffers_take_the_windows_proportions() {
        // 16:10.
        assert_eq!(framed((3840, 2160), (1920, 1200)), Some(((3840, 2400), (0, 120))));
        // 21:9 (3440x1440).
        assert_eq!(framed((3840, 2160), (3440, 1440)), Some(((5160, 2160), (660, 0))));
        // 32:9.
        assert_eq!(framed((3840, 2160), (5120, 1440)), Some(((7680, 2160), (1920, 0))));
        // 16:9 at any size, and within 1%.
        assert_eq!(framed((3840, 2160), (1920, 1080)), None);
        assert_eq!(framed((3840, 2160), (2560, 1430)), None);
        // Minimized.
        assert_eq!(framed((3840, 2160), (0, 0)), None);
        // Too large for a texture.
        assert_eq!(framed((7680, 4320), (5120, 1080)), None);
    }
}
