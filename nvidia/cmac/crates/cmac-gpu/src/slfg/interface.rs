//! The picture without the interface, for DLSS-G through Streamline: what is
//! only in the back buffer (the title's interface, our own panel, card and
//! notices) is left where it is in the generated frames instead of being
//! moved with the scene behind it.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0,
//! `larp-gpu/src/dlssfg.rs` `streamline_frame` and `sl_stretched` (the
//! HUD-less copy at the back buffer's size and format) and `streamline.rs`
//! `normalize_dlssg_formats` (vodka names larp-more-better v0.8.0, b72e757,
//! GPL-3.0-or-later, as its source), ported 2026-12-22. The copy is recorded
//! on the host's present list (`crate::host` `Host::present`), before the
//! interface planes and our panel are drawn, and tagged for that present
//! (`super::before_present`). `CMAC_SL_HUDLESS=0`: neither the copy nor the
//! formats, as before.
//!
//! Kept ours: the tag is valid until the present, as our other tags are, so
//! Streamline makes no copy of its own (vodka's is valid at the tag only and
//! copied).
//!
//! Ours beyond vodka, and off unless asked for (`CMAC_SL_HUDLESS=title`,
//! [`Mode::Title`]; set so in review, 2026-12-22, until it has been seen in
//! the game): where the title draws its interface into the picture it
//! presents, with no plane of its own, the copy `crate::hudless` takes in
//! front of that draw is given. Unset, that picture is given with the
//! title's interface in it, as vodka's Streamline path gives it, and
//! `crate::hudless` takes no copy and makes no texture for Streamline.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// What `CMAC_SL_HUDLESS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `0`, `off`, `false`, `no`: DLSS-G is given no such picture and told no
    /// formats, as before 2026-12-22.
    Off,
    /// Unset, `1` and every other value: as vodka v0.9.0. What is laid over
    /// the picture at the present is left out: interface planes, our panel,
    /// card and notices. An interface the title drew into its picture is in.
    Standard,
    /// `title` (or `clean`): also without the interface the title draws into
    /// its picture ([`crate::hudless`]'s copy in front of that draw). Ours,
    /// not vodka's; not yet seen in the game.
    Title,
}

fn parse(value: Option<&str>) -> Mode {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("title" | "clean") => Mode::Title,
        _ => Mode::Standard,
    }
}

/// `CMAC_SL_HUDLESS`, read once and said once (with the swap chain,
/// `super::swap_chain_made`).
pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse(std::env::var("CMAC_SL_HUDLESS").ok().as_deref());
        tracing::info!(
            ?mode,
            "Streamline: the picture without the interface for DLSS Frame Generation (CMAC_SL_HUDLESS): 0 none, as before; \
             unset or 1 standard, as vodka (without interface planes and our panels); title also without the interface \
             the title draws into its picture (experimental)"
        );
        mode
    })
}

/// Whether DLSS-G is given a picture without the interface at all.
pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// Whether the title's own interface is left out too ([`Mode::Title`]).
pub(crate) fn title() -> bool {
    mode() == Mode::Title
}

/// The state our textures rest in, and are tagged in.
pub(crate) const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// Two in turn: the frame before may still be generated from while this one
/// is written.
struct Ring {
    size: [u32; 2],
    format: i32,
    textures: [ID3D12Resource; 2],
    next: usize,
}

struct Slot {
    ring: Option<Ring>,
    /// Recorded for the present about to be made.
    recorded: Option<ID3D12Resource>,
    /// Could not be made at this size and format: not tried at each present.
    refused: Option<([u32; 2], i32)>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot { ring: None, recorded: None, refused: None });

fn slot() -> std::sync::MutexGuard<'static, Slot> {
    SLOT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The texture the picture without the interface of the present about to be
/// made goes to, of the back buffer's size and format, in [`REST`] (and to
/// be left in it): `None` where there is nothing to generate from, or the
/// switch is off. Asked for once a present; the caller records the copy.
pub(crate) fn target(size: [u32; 2], format: DXGI_FORMAT) -> Option<ID3D12Resource> {
    let mut slot = slot();
    slot.recorded = None;
    if !makes(on(), super::live(), crate::dlssfg::asked_count()) {
        return None;
    }
    // (The textures are made at the first present with frame generation asked
    // for, at the start or where the player turns it on: not at the first
    // frame that has inputs, which is the first of the world. Review, 2026-12-22.)
    if slot.ring.as_ref().is_none_or(|r| r.size != size || r.format != format.0) {
        if slot.refused == Some((size, format.0)) {
            return None;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let made = crate::dlssfg::texture(&desc, REST).zip(crate::dlssfg::texture(&desc, REST));
        let Some((a, b)) = made else {
            slot.refused = Some((size, format.0));
            return None;
        };
        if let Some(old) = slot.ring.replace(Ring { size, format: format.0, textures: [a, b], next: 0 }) {
            crate::host::retire(old.textures);
        }
        tracing::info!(
            width = size[0],
            height = size[1],
            format = format.0,
            "Streamline: DLSS Frame Generation is given the picture without the interface (CMAC_SL_HUDLESS)"
        );
    }
    if !crate::dlssfg::has_inputs() {
        return None;
    }
    let ring = slot.ring.as_mut()?;
    let texture = ring.textures[ring.next].clone();
    ring.next = (ring.next + 1) % ring.textures.len();
    slot.recorded = Some(texture.clone());
    Some(texture)
}

/// Records on `list`: `source`, in `state`, copied into `ours` (one of
/// [`target`]'s). Both are left in the state they were in.
///
/// # Safety
/// An open list; live textures of one size and one family of formats, in
/// the states said.
pub(crate) unsafe fn copy(
    list: &ID3D12GraphicsCommandList,
    ours: &ID3D12Resource,
    source: &ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
) {
    use crate::host::transition;
    let read = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let mut to = vec![transition(ours, REST, D3D12_RESOURCE_STATE_COPY_DEST)];
    let mut back = vec![transition(ours, D3D12_RESOURCE_STATE_COPY_DEST, REST)];
    if state != read {
        to.push(transition(source, state, read));
        back.push(transition(source, read, state));
    }
    // SAFETY: as the caller says.
    unsafe {
        list.ResourceBarrier(&to);
        list.CopyResource(ours, source);
        list.ResourceBarrier(&back);
    }
}

/// Records on `list`: `source` (in a copy's destination state, as
/// `crate::hudless`'s copies rest) drawn over all of `ours`, as the first
/// plane is drawn on the back buffer where it has not its size.
///
/// # Safety
/// An open list; live textures, `ours` of `size` and `format`.
pub(crate) unsafe fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    ours: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    source: &ID3D12Resource,
) {
    use crate::host::transition;
    let (rest, read) = (D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    // SAFETY: as the caller says.
    unsafe {
        list.ResourceBarrier(&[
            transition(ours, REST, D3D12_RESOURCE_STATE_RENDER_TARGET),
            transition(source, rest, read),
        ]);
        crate::planes::record(host, list, ours, size, format, source, format, false);
        list.ResourceBarrier(&[
            transition(ours, D3D12_RESOURCE_STATE_RENDER_TARGET, REST),
            transition(source, read, rest),
        ]);
    }
}

/// The texture recorded for this present, once.
pub(super) fn recorded() -> Option<ID3D12Resource> {
    slot().recorded.take()
}

/// The textures let go: the buffers are about to be made again (`resized`,
/// a size refused before is tried again), or the player turned frame
/// generation off.
pub(super) fn let_go(resized: bool) {
    let mut slot = slot();
    slot.recorded = None;
    if resized {
        slot.refused = None;
    }
    if let Some(old) = slot.ring.take() {
        crate::host::retire(old.textures);
    }
}

/// The formats DLSS-G is told of (`DLSSGOptions`); all 0: not told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Formats {
    pub color: u32,
    pub mvec: u32,
    pub depth: u32,
    pub hudless: u32,
    pub ui: u32,
}

/// The formats for a swap chain of `color` and our copies of the title's
/// motion vectors and depth, a typeless one as it is read; none of them
/// with `CMAC_SL_HUDLESS=0`.
pub(super) fn formats(color: DXGI_FORMAT, mvec: DXGI_FORMAT, depth: DXGI_FORMAT) -> Formats {
    formats_for(on(), color, mvec, depth)
}

// What the switch (`on`) decides, apart from reading it, so that its off
// value is tested to be as before 2026-12-22 (added in review, same day).

/// [`formats`] with the switch on or off.
fn formats_for(on: bool, color: DXGI_FORMAT, mvec: DXGI_FORMAT, depth: DXGI_FORMAT) -> Formats {
    if on { normalize_dlssg_formats(color, mvec, depth) } else { Formats::default() }
}

/// Whether [`target`] has a picture made at all: the switch on, Streamline's
/// swap chain presenting (`live`) and frame generation asked for (`asked`).
fn makes(on: bool, live: bool, asked: u32) -> bool {
    on && live && asked != 0
}

/// How many kinds of tags are taken back where a present has no inputs: the
/// picture without the interface is the fourth, and none with the switch off;
/// the settings menu's layer (`super::panel`) the fifth, only with it.
pub(super) fn null_kinds(on: bool, layer: bool) -> usize {
    match (on, layer) {
        (true, true) => 5,
        (true, false) => 4,
        (false, _) => 3,
    }
}

/// Vodka's, unchanged (see the head of this file).
fn normalize_dlssg_formats(color: DXGI_FORMAT, mvec: DXGI_FORMAT, depth: DXGI_FORMAT) -> Formats {
    let color = match color {
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        other if other.0 > 0 => other,
        _ => DXGI_FORMAT_R8G8B8A8_UNORM,
    };
    let mvec = match mvec {
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32B32A32_TYPELESS => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        other if other.0 > 0 => other,
        _ => DXGI_FORMAT_R16G16_FLOAT,
    };
    let depth = match depth {
        DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => DXGI_FORMAT_D24_UNORM_S8_UINT,
        DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_D16_UNORM,
        other if other.0 > 0 => other,
        _ => DXGI_FORMAT_D32_FLOAT,
    };
    // The picture without the interface has the back buffer's format. No interface texture is tagged.
    Formats {
        color: color.0 as u32,
        mvec: mvec.0 as u32,
        depth: depth.0 as u32,
        hudless: color.0 as u32,
        ui: DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32,
    }
}

/// Vodka's tests of its `normalize_dlssg_formats`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Unset is vodka's way; only `title` asks for ours, and only the off
    /// values turn it off.
    #[test]
    fn the_switch_is_standard_unless_it_says_off_or_title() {
        for value in [None, Some(""), Some("1"), Some("on"), Some("true"), Some("standard"), Some("2"), Some("titel")] {
            assert_eq!(parse(value), Mode::Standard, "{value:?}");
        }
        for value in ["0", " 0 ", "off", "OFF", "false", "no"] {
            assert_eq!(parse(Some(value)), Mode::Off, "{value}");
        }
        for value in ["title", " Title ", "clean"] {
            assert_eq!(parse(Some(value)), Mode::Title, "{value}");
        }
    }

    /// `CMAC_SL_HUDLESS=0`: no picture is made, DLSS-G is told no format and
    /// three kinds of tags are taken back, as before 2026-12-22.
    #[test]
    fn the_switch_off_makes_no_picture_and_tells_no_formats() {
        for live in [false, true] {
            for asked in 0..=3 {
                assert!(!makes(false, live, asked));
                assert_eq!(makes(true, live, asked), live && asked != 0);
            }
        }
        for color in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
            let off = formats_for(false, color, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_TYPELESS);
            assert_eq!([off.color, off.mvec, off.depth, off.hudless, off.ui], [0; 5]);
            let on = formats_for(true, color, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_TYPELESS);
            assert_eq!(on, normalize_dlssg_formats(color, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_TYPELESS));
            assert_eq!(on.hudless, color.0 as u32);
        }
        assert_eq!((null_kinds(false, false), null_kinds(true, false), null_kinds(true, true)), (3, 4, 5));
    }

    #[test]
    fn dlssg_formats_keep_typed_sdr_hdr10_and_scrgb() {
        for (raw, typed) in [
            (DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM),
            (DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM),
            (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
            (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB),
            (DXGI_FORMAT_R10G10B10A2_TYPELESS, DXGI_FORMAT_R10G10B10A2_UNORM),
            (DXGI_FORMAT_R16G16B16A16_TYPELESS, DXGI_FORMAT_R16G16B16A16_FLOAT),
        ] {
            for color in [raw, typed] {
                let formats = normalize_dlssg_formats(color, DXGI_FORMAT_R16G16_TYPELESS, DXGI_FORMAT_R32_TYPELESS);
                assert_eq!(formats.color, typed.0 as u32);
                assert_eq!(formats.hudless, formats.color);
                assert_eq!(formats.ui, DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32);
                assert_eq!(formats.mvec, DXGI_FORMAT_R16G16_FLOAT.0 as u32);
                assert_eq!(formats.depth, DXGI_FORMAT_R32_FLOAT.0 as u32);
            }
        }
    }

    #[test]
    fn dlssg_formats_handle_unknown_and_depth_stencil_views() {
        let unknown = DXGI_FORMAT_UNKNOWN;
        let defaults = normalize_dlssg_formats(unknown, unknown, unknown);
        assert_eq!(defaults.color, DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32);
        assert_eq!(defaults.depth, DXGI_FORMAT_D32_FLOAT.0 as u32);
        assert_eq!(defaults.mvec, DXGI_FORMAT_R16G16_FLOAT.0 as u32);
        for (raw, typed) in [
            (DXGI_FORMAT_R24G8_TYPELESS, DXGI_FORMAT_D24_UNORM_S8_UINT),
            (DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, DXGI_FORMAT_D32_FLOAT_S8X24_UINT),
            (DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_D16_UNORM),
        ] {
            let formats = normalize_dlssg_formats(unknown, DXGI_FORMAT_R32G32_TYPELESS, raw);
            assert_eq!(formats.mvec, DXGI_FORMAT_R32G32_FLOAT.0 as u32);
            assert_eq!(formats.depth, typed.0 as u32);
        }
    }
}
