//! `MUD_STANDIN_TITLE` (off unless set; A/B-able; the decompile plan's R3.1,
//! chapter 10 P4, 2026-12-12): a slot that would show nothing while its
//! texture waits (no copy of its own to keep: its first upload not run, or
//! its memory away with `MUD_KEEP_DATA_AWAY` off or past its cap) gets the
//! stand-in the title itself puts in for a texture it lacks, by channels,
//! instead of the null view (zeros, black) or the gray one:
//!
//! - one channel (R8 and BC4 unorm, R16 unorm): white, 1.0, the title's
//!   default for masks and occlusion (`DAT_149f361d0`, slot 31);
//! - two channels (R8G8 and BC5 unorm, R16G16 unorm): (0.5, 0.5), its flat
//!   normal (`DAT_148770144`, slot 42, FFFF8080);
//! - four-channel floats (R16G16B16A16, R32G32B32A32, R32G32B32): left null
//!   as before, counted (data the title reads as numbers: no default fits).
//!
//! What the title does (1.0.2.1): materials resolve a streamed texture that
//! is not resident to no view, and the caller puts in its own default
//! (`FUN_144ee0570`): white for base colour and masks, the flat normal for
//! normals, zero or black for the rest. Never a texture of zeros where a
//! mask is read: the shaded side of car paint went black where a mask read
//! zeros (chapter 10, H3).
//!
//! `=2` also gives white to one-channel floats (R16 and R32 float). Off by
//! default within the switch: those are heights, distances and depths (the
//! occlusion image `CS_InitDepthPyramidWithCpuOcclusion3x3` reads is an
//! R32 float of linear depths, where 1.0 is one metre away and would hide
//! what lies behind it).
//!
//! Kept apart from `super` (its file stays under the size the asset policy
//! allows).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Dxgi::Common::*;

use super::{Stand, make_neutral, NEUTRALS};

/// The title's stand-ins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Title {
    /// 1.0 in every channel.
    White = 0,
    /// (0.5, 0.5, 1, 1).
    Flat = 1,
}

impl Title {
    const fn texel(self) -> [u8; 4] {
        match self {
            Title::White => [0xff, 0xff, 0xff, 0xff],
            Title::Flat => [0x80, 0x80, 0xff, 0xff],
        }
    }
}

/// The switch's modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    /// One- and two-channel unorms.
    On,
    /// One-channel floats too (`=2`).
    Floats,
}

/// The mode from the switch's text. Pure.
pub(super) fn parse(text: Option<&str>) -> Mode {
    match text.map(str::trim) {
        Some("1" | "on") => Mode::On,
        Some("2") => Mode::Floats,
        _ => Mode::Off,
    }
}

/// `MUD_STANDIN_TITLE` now (the A/B turns it off, or on as set: `=1` when
/// set to neither).
fn mode() -> Mode {
    static ASKED: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();
    let asked = *ASKED.get_or_init(|| parse(std::env::var("MUD_STANDIN_TITLE").ok().as_deref()));
    match crate::ab::pick("MUD_STANDIN_TITLE") {
        Some(false) => Mode::Off,
        Some(true) if asked == Mode::Off => Mode::On,
        _ => asked,
    }
}

/// Which stand-in a host `format` (the host's DXGI numbering) gets in
/// `mode`, if one. Pure.
pub(super) fn pick_for(mode: Mode, format: u32) -> Option<Title> {
    if mode == Mode::Off {
        return None;
    }
    match DXGI_FORMAT(format as i32) {
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_BC4_UNORM | DXGI_FORMAT_R16_UNORM => Some(Title::White),
        DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R32_FLOAT if mode == Mode::Floats => Some(Title::White),
        DXGI_FORMAT_R8G8_UNORM | DXGI_FORMAT_BC5_UNORM | DXGI_FORMAT_R16G16_UNORM => Some(Title::Flat),
        _ => None,
    }
}

/// Whether a host `format` is a four-channel float one (left null, counted).
fn four_floats(format: u32) -> bool {
    matches!(
        DXGI_FORMAT(format as i32),
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32B32_FLOAT
    )
}

/// Since the start: white, flat normal given; four-channel floats left null.
static GIVEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LAST_LINE: AtomicU64 = AtomicU64::new(0);

/// For a slot of the title's view `format` that waits (`integer`, `data`:
/// as `null_stand` says): the title's stand-in, if the switch gives one.
pub(super) fn pick(format: u32, integer: bool, data: bool) -> Option<Title> {
    let mode = mode();
    if mode == Mode::Off || integer {
        return None;
    }
    let host = crate::resource::pc_format(format);
    let title = pick_for(mode, host);
    match title {
        Some(t) => {
            GIVEN[t as usize].fetch_add(1, Relaxed);
            if data {
                // (Its upload is still wanted soon, as for a null one.)
                crate::texture::ahead::data_due();
            }
        }
        None if data && four_floats(host) => {
            GIVEN[2].fetch_add(1, Relaxed);
        }
        None => {}
    }
    line();
    title
}

/// The 1x1 texture of `title`'s texel in shape `stand`, made at its first use.
pub(super) fn neutral(stand: Stand, title: Title) -> Option<&'static windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
    NEUTRALS[8 + 4 * title as usize + stand as usize].get_or_init(|| make_neutral(stand, false, Some(title.texel()))).as_ref()
}

/// Every 10 s at most: the counts.
fn line() {
    let now = crate::host::now_ms() / 10_000;
    let last = LAST_LINE.load(Relaxed);
    if now == last || LAST_LINE.compare_exchange(last, now, Relaxed, Relaxed).is_err() {
        return;
    }
    tracing::info!(
        white = GIVEN[0].load(Relaxed),
        flat_normal = GIVEN[1].load(Relaxed),
        four_floats_left_null = GIVEN[2].load(Relaxed),
        "stand-ins: the title's own defaults given to waiting slots by channels since the start (one channel white, two the flat normal; four-channel floats null, counted) (MUD_STANDIN_TITLE)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_read() {
        assert_eq!(parse(None), Mode::Off);
        assert_eq!(parse(Some("0")), Mode::Off);
        assert_eq!(parse(Some(" 1 ")), Mode::On);
        assert_eq!(parse(Some("on")), Mode::On);
        assert_eq!(parse(Some("2")), Mode::Floats);
    }

    #[test]
    fn formats_get_the_titles_default_by_channels() {
        let f = |d: DXGI_FORMAT| d.0 as u32;
        for one in [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_BC4_UNORM, DXGI_FORMAT_R16_UNORM] {
            assert_eq!(pick_for(Mode::On, f(one)), Some(Title::White), "{one:?}");
        }
        for two in [DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_BC5_UNORM, DXGI_FORMAT_R16G16_UNORM] {
            assert_eq!(pick_for(Mode::On, f(two)), Some(Title::Flat), "{two:?}");
        }
        // One-channel floats only with `=2`.
        for float in [DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_R32_FLOAT] {
            assert_eq!(pick_for(Mode::On, f(float)), None);
            assert_eq!(pick_for(Mode::Floats, f(float)), Some(Title::White));
        }
        // Four-channel floats, signed and colour formats: as before.
        for other in [
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            DXGI_FORMAT_BC5_SNORM,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_BC7_UNORM,
        ] {
            assert_eq!(pick_for(Mode::Floats, f(other)), None, "{other:?}");
        }
        assert!(four_floats(f(DXGI_FORMAT_R32G32B32A32_FLOAT)));
        assert!(!four_floats(f(DXGI_FORMAT_R16G16_FLOAT)));
        assert_eq!(pick_for(Mode::Off, f(DXGI_FORMAT_R8_UNORM)), None);
    }

    #[test]
    fn the_texels_are_the_titles() {
        // White (slot 31, FFFFFFFF) and the flat normal (slot 42, FFFF8080,
        // bytes R G B A = 80 80 FF FF).
        assert_eq!(Title::White.texel(), [0xff; 4]);
        assert_eq!(Title::Flat.texel(), [0x80, 0x80, 0xff, 0xff]);
    }
}
