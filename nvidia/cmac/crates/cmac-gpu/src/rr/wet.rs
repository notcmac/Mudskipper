//! The film of water on wet surfaces, for Ray Reconstruction's guides: with the pick "wet roads" of the
//! F1 row "Reflection test" (`CMAC_RR_WET_ROADS=1`: of every frame, one of raw reflections too).
//!
//! The title's G-buffer has the dry surface: rough asphalt under a puddle too. The film is a layer of
//! its own, made after it (its normal in red, green and blue as the G-buffer packs one, one less the
//! wetness in alpha), and the title lays it over the G-buffer in the pass that decides which rays its
//! reflections send ([`PASS`], `CS_GenerateMaterialMasks`: `shaders/replace/f0c91b4d2578f5bf.compute.hlsl`,
//! from vodka 5ffa8f6, GPL-3.0-or-later, is that pass in plain text). So a wet road's reflection is
//! traced as a mirror's, and Ray Reconstruction is told of rough asphalt. The guides of vodka v0.9.0
//! and larp-more-better v0.8.1 say the same; that it matters is found by agent beer-guides, 2026-12-22.
//!
//! This part is our own and nobody has seen it in the game. It was on by itself for a day and is a pick to
//! try again since 2026-12-23: the owner wants the reflections as LARP More Better has them, which has no
//! such part.
//! The film is copied in front of the pass, while the title itself reads it ([`snapshot`]); the
//! conversion lays it over the guides as the title does (`convert.rs` `wet_film`). No pipeline is made
//! for it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use super::hit::{Copied, whole};
use super::report::{Count, count};
use super::water::SURFACE;
use crate::host::HostList;

/// The title's pass that lays the film over the G-buffer.
pub(crate) const PASS: &str = "f0c91b4d2578f5bf";
/// Where it has the film: the compute root slot of the table, and the record's place in it in dwords
/// (byte 3488 of its table 0).
pub(crate) const FILM_AT: (u8, u32) = (0, 872);

static COPIED: Mutex<Option<Copied>> = Mutex::new(None);

fn copied() -> std::sync::MutexGuard<'static, Option<Copied>> {
    COPIED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lets the texture go (lists on their way hold it).
pub(super) fn release() {
    let texture = copied().take();
    drop(texture);
}

/// Forgets a film of a frame that is `stale`; the texture stays.
pub(super) fn forget(stale: impl Fn(u64) -> bool) {
    if let Some(copied) = copied().as_mut() {
        copied.forget(stale);
    }
}

/// The size of the film, where it is a texture of its kind.
fn film_size(desc: &D3D12_RESOURCE_DESC) -> Option<[u32; 2]> {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM};
    let known = desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && matches!(desc.Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM);
    known.then_some([u32::try_from(desc.Width).ok()?, desc.Height])
}

/// In front of the title's [`PASS`] in `list`: copies `film`, its texture, into ours. Leaves the
/// list's pipeline, roots and heaps as they are.
pub(crate) fn snapshot(list: &HostList, film: Option<usize>) {
    match record(list, film) {
        Ok(true) => count(Count::WetCopied),
        Ok(false) => {}
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!("Ray Reconstruction: the film on wet surfaces is not copied: {why} (said once)");
            }
        }
    }
}

/// Whether it was copied: not for a view of another size than the G-buffer last bound.
fn record(list: &HostList, film: Option<usize>) -> Result<bool, String> {
    // As the water: the conversion runs on the graphics queue.
    if list.on_compute() {
        return Err("the title lays it on the compute queue".to_owned());
    }
    let (source, desc) = whole(film)?;
    let size = film_size(&desc).ok_or_else(|| format!("the texture there is {}x{} format {}", desc.Width, desc.Height, desc.Format.0))?;
    if super::gbuffer::latest().is_none_or(|bound| bound.size != size) {
        return Ok(false);
    }
    if Copied::record(&mut copied(), list, source, size, SURFACE, crate::queue::presented() + 1)? {
        tracing::info!(?size, "Ray Reconstruction: the film on wet surfaces joins the guides (CMAC_RR_WET_ROADS)");
    }
    Ok(true)
}

/// The film of a view of `size`, where it is of frame `since` or later.
pub(super) fn take(size: [u32; 2], since: u64) -> Option<ID3D12Resource> {
    copied().as_ref()?.of(|kept, frame| kept == size && frame >= since)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

    #[test]
    fn only_a_texture_of_the_films_kind_is_copied() {
        let desc = |format| D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1712,
            Height: 960,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT(format),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        assert_eq!(film_size(&desc(27)), Some([1712, 960]));
        assert_eq!(film_size(&desc(28)), Some([1712, 960]));
        // A half float colour, a depth, an array.
        for bad in [desc(10), desc(41), D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..desc(28) }] {
            assert_eq!(film_size(&bad), None);
        }
    }

    #[test]
    fn nothing_is_taken_where_nothing_was_copied() {
        assert!(take([1712, 960], 0).is_none());
        forget(|_| true);
        release();
        assert!(take([1712, 960], 0).is_none());
    }
}