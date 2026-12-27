//! **np-keptlive (2026-12-27): a test-only filler of the card's memory, for the proof flight of
//! `CMAC_AMD_KEPT_MIPS_LIVE`** ([`super::kept_live`]).
//!
//! `CMAC_AMD_TEST_VRAM_FILL_MB=<MiB>` (a TEST switch: off by default, AMD cards only, never for
//! play): right after the host device is made, one committed buffer of that size is made on the
//! default heap (the card's own memory) and held (to the end of the process, unless let go as below), so a flight can
//! squeeze the room Windows' budget leaves and watch the kept ceiling flip. Nothing reads or
//! writes it; it only takes memory. Where the card refuses one buffer that large, it is made of
//! 1 GiB pieces instead (said in the log). Unset, `0`, not a number, or on any other card nothing
//! is made and nothing is said (on another card neither switch is read).
//!
//! `CMAC_AMD_TEST_VRAM_FILL_SECS=<s>` (with it; 2026-12-27 review): the fill is let go that many
//! seconds after it is made, so the same flight can see the room come back and the ceiling flip
//! back to the default's (`ToDefault`). Unset, `0` or not a number: held to the end.
//!
//! Black box: the meta `amd.test_vram_fill` (asked, made, pieces, how long held, the error if
//! refused), the meta `amd.test_vram_fill_release` when it is let go, and the log lines
//! `test vram fill: ...`. (The lane's one code, 758, is the flips'; this is a meta.)

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// The switch's name (a size, not an on word).
pub(crate) const NAME: &str = "CMAC_AMD_TEST_VRAM_FILL_MB";

/// The release switch's name: seconds after the fill is made, it is let go (unset: held to the end).
pub(crate) const RELEASE_NAME: &str = "CMAC_AMD_TEST_VRAM_FILL_SECS";

/// The longest hold the release switch takes, in seconds (a day).
pub(crate) const MOST_SECS: u64 = 24 * 60 * 60;

/// The most it fills, in MiB (64 GiB): a typo does not ask for an exabyte.
pub(crate) const MOST_MB: u64 = 64 << 10;

/// A piece's size where one buffer is refused.
const PIECE: u64 = 1 << 30;

/// The buffers held to the end of the process.
static HELD: Mutex<Vec<ID3D12Resource>> = Mutex::new(Vec::new());

/// The bytes to fill, pure: `value` the switch's text, `amd` whether the card is AMD's. `None`:
/// nothing is made.
pub(crate) fn fill_bytes(value: Option<&str>, amd: bool) -> Option<u64> {
    if !amd {
        return None;
    }
    let mb = value?.trim().parse::<u64>().ok().filter(|&mb| mb > 0)?;
    Some(mb.min(MOST_MB) << 20)
}

/// The pieces for `bytes` where one buffer is refused: whole pieces, then the rest. Pure.
pub(crate) fn pieces(bytes: u64) -> Vec<u64> {
    let mut out = vec![PIECE; (bytes / PIECE) as usize];
    if !bytes.is_multiple_of(PIECE) {
        out.push(bytes % PIECE);
    }
    out
}

/// After the host device is made (`crate::host::host`): fills as asked, on an AMD card only.
pub(crate) fn start(device: &ID3D12Device, amd: bool) {
    if !amd {
        return;
    }
    let Some(bytes) = fill_bytes(std::env::var(NAME).ok().as_deref(), amd) else { return };
    let release = release_secs(std::env::var(RELEASE_NAME).ok().as_deref());
    let (made, count, error) = match make(device, bytes) {
        Ok(b) => {
            HELD.lock().unwrap_or_else(|e| e.into_inner()).push(b);
            (bytes, 1, String::new())
        }
        Err(e) => {
            let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
            let mut made = 0;
            for piece in pieces(bytes) {
                match make(device, piece) {
                    Ok(b) => {
                        held.push(b);
                        made += piece;
                    }
                    Err(_) => break,
                }
            }
            (made, held.len(), format!(", one buffer refused ({e}), made in 1 GiB pieces"))
        }
    };
    let text = format!(
        "test vram fill: {} MiB asked, {} MiB made in {count} committed default-heap buffer(s), {} ({NAME}, a test switch){error}",
        bytes >> 20,
        made >> 20,
        held_for(release)
    );
    tracing::warn!("{text}");
    mudskipper_blackbox::set_meta("amd.test_vram_fill", &text);
    if let Some(secs) = release {
        let spawned = std::thread::Builder::new().name("cmac-test-vram-fill".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(secs));
            let let_go: Vec<ID3D12Resource> = std::mem::take(&mut *HELD.lock().unwrap_or_else(|e| e.into_inner()));
            let n = let_go.len();
            drop(let_go);
            let text = format!("test vram fill: {} MiB let go after {secs} s, {n} buffer(s) ({RELEASE_NAME}, a test switch)", made >> 20);
            tracing::warn!("{text}");
            mudskipper_blackbox::set_meta("amd.test_vram_fill_release", &text);
        });
        if let Err(e) = spawned {
            tracing::warn!("test vram fill: the release thread was refused ({e}); held to the end");
        }
    }
}

/// The meta's words for how long the fill is held.
fn held_for(release: Option<u64>) -> String {
    match release {
        Some(secs) => format!("held for {secs} s"),
        None => "held to the end".into(),
    }
}

/// The seconds to hold the fill, pure: `value` the release switch's text. `None`: to the end.
pub(crate) fn release_secs(value: Option<&str>) -> Option<u64> {
    value?.trim().parse::<u64>().ok().filter(|&s| s > 0).map(|s| s.min(MOST_SECS))
}

/// One committed buffer of `bytes` on the default heap.
fn make(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer nothing uses, on a live device.
    unsafe {
        let _making = crate::releases::making();
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)?;
    }
    buffer.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_size_on_an_amd_card_fills() {
        assert_eq!(fill_bytes(Some("4096"), true), Some(4096 << 20));
        assert_eq!(fill_bytes(Some(" 512 "), true), Some(512 << 20));
        for v in [None, Some("0"), Some(""), Some("lots"), Some("-1"), Some("1.5")] {
            assert_eq!(fill_bytes(v, true), None, "{v:?}");
        }
        for v in [None, Some("4096"), Some("1")] {
            assert_eq!(fill_bytes(v, false), None, "another card: {v:?}");
        }
        assert_eq!(fill_bytes(Some("999999999"), true), Some(MOST_MB << 20), "held to the most");
    }

    #[test]
    fn the_release_is_a_number_of_seconds() {
        assert_eq!(release_secs(Some("90")), Some(90));
        assert_eq!(release_secs(Some(" 5 ")), Some(5));
        for v in [None, Some("0"), Some(""), Some("soon"), Some("-3"), Some("1.5")] {
            assert_eq!(release_secs(v), None, "{v:?}");
        }
        assert_eq!(release_secs(Some("99999999")), Some(MOST_SECS), "held to the most");
        assert_eq!(held_for(None), "held to the end");
        assert_eq!(held_for(Some(60)), "held for 60 s");
    }

    #[test]
    fn pieces_add_up() {
        assert_eq!(pieces(3 << 30), vec![PIECE; 3]);
        assert_eq!(pieces((2 << 30) + (5 << 20)), vec![PIECE, PIECE, 5 << 20]);
        assert_eq!(pieces(5 << 20), vec![5 << 20]);
        for b in [1u64 << 20, 4097 << 20, 7 << 30] {
            assert_eq!(pieces(b).iter().sum::<u64>(), b);
        }
    }
}
