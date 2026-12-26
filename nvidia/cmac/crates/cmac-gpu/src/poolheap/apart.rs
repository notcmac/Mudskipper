// The guides' rule (`guide`) is ported from LARP More Better v0.8.1 (commit 82a3657), GPL-3.0-or-later:
// `crates/larp-gpu/src/poolheap.rs` (`is_rr_guide_target`, `exempt_from_pool`).
//! Members of the alias pool whose host copies keep memory of their own while the others share it (2026-12-26).
//!
//! The title gives several of its work targets the same pages, each for the part of a frame it needs them. What this
//! layer reads after the title's own last use of a target would find another target's bytes there. That is so for:
//! - **DLSS Ray Reconstruction's guides**, the G-buffer's colour, normal and specular targets, read at the upscaler's
//!   turn;
//! - **raw reflections** (`crate::rrraw`), whose chain reads and writes the title's reflection targets, the ray words,
//!   the depth and the exposure, and refuses one that shares memory (`rrraw::require_own`): with it the whole frame's raw
//!   reflections are off.
//!
//! The chain names its targets by descriptor slots, when they are bound; the pool is laid out long before. So they are
//! known here by their shape: single 2D targets of the G-buffer's size that shaders write or that hold depth, and the
//! tiny ones shaders write (the exposure). The G-buffer's size is the one most guides have among those a depth target
//! has too: menus, the finished picture and light maps have RGBA8 targets as well, which nothing here reads late (at
//! 1488x832 they held back some 300 MB of 750, 2026-12-26).

use std::collections::BTreeMap;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
};

/// A target of no more texels than this is one of the tiny ones.
const TINY: u64 = 64 * 64;

/// Which members keep memory of their own in a layout.
pub(super) struct Apart {
    guides: bool,
    raw: bool,
    /// The G-buffer's size; without one every target shaped as a guide is kept, and nothing else.
    size: Option<(u64, u32)>,
}

impl Apart {
    /// For `members`, by what this run uses.
    pub(super) fn of<'a>(members: impl Iterator<Item = &'a D3D12_RESOURCE_DESC>) -> Apart {
        use crate::dlss;
        let raw = crate::rrraw::armed();
        // (Ray Reconstruction can be turned on in the game: where it is there, its guides are kept.)
        let guides = raw || dlss::rr_available() || dlss::effective_upscaler() == dlss::DLSS_RR;
        Apart::with(guides, raw, members)
    }

    fn with<'a>(guides: bool, raw: bool, members: impl Iterator<Item = &'a D3D12_RESOURCE_DESC>) -> Apart {
        // By size: how many guides, and whether a depth target has it too.
        let mut sizes: BTreeMap<(u64, u32), (usize, bool)> = BTreeMap::new();
        for desc in members.filter(|desc| guides && single(desc)) {
            let entry = sizes.entry((desc.Width, desc.Height)).or_default();
            entry.0 += usize::from(guide(desc));
            entry.1 |= desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
        }
        let size = sizes.iter().filter(|(_, (guides, depth))| *guides > 0 && *depth).max_by_key(|(_, (guides, _))| *guides);
        Apart { guides, raw, size: size.map(|(size, _)| *size) }
    }

    /// Whether the member of host description `desc` keeps memory of its own.
    pub(super) fn keeps(&self, desc: &D3D12_RESOURCE_DESC) -> bool {
        let sized = self.size == Some((desc.Width, desc.Height));
        (self.guides && guide(desc) && (sized || self.size.is_none())) || (self.raw && raw_target(desc, sized))
    }
}

/// Whether the raw reflections may read or write a target of `desc`, which is of the G-buffer's size or not (`sized`).
fn raw_target(desc: &D3D12_RESOURCE_DESC, sized: bool) -> bool {
    let written = desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let depth = desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
    single(desc)
        && ((written && desc.Width * u64::from(desc.Height) <= TINY) || ((written || depth) && desc.MipLevels <= 1 && sized))
}

/// A 2D texture of one slice and one sample.
fn single(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.DepthOrArraySize == 1 && desc.SampleDesc.Count <= 1
}

/// Whether `desc` has the shape of one of the title's opaque G-buffer targets Ray Reconstruction is guided by (diffuse
/// albedo, normals and smoothness, specular albedo): a full-size RGBA8 render target of one mip, slice and sample.
fn guide(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET)
        && !desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)
        && desc.MipLevels <= 1
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count <= 1
        && desc.Width >= 512
        && desc.Height >= 288
        && matches!(desc.Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)
}

/// `CMAC_POOL_LIST` (`1`; off): each layout's members are listed in the log, with their shape, size and whether they share.
pub(super) fn listed() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("CMAC_POOL_LIST").is_ok_and(|v| v.trim() == "1"))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAGS};
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
    };

    use super::*;

    const RENDER: (u64, u32) = (1488, 832);

    fn target((width, height): (u64, u32), format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: flags,
            ..Default::default()
        }
    }

    /// Without Ray Reconstruction every member shares; with it the G-buffer's targets keep their own memory; with raw
    /// reflections also what the chain reads and writes, and nothing of another size or kind.
    #[test]
    fn what_this_layer_reads_late_keeps_memory_of_its_own() {
        let (written, drawn, depth) =
            (D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL);
        let guide = target(RENDER, DXGI_FORMAT_R8G8B8A8_UNORM, drawn);
        let raw = [
            target(RENDER, DXGI_FORMAT_R32_UINT, written),
            target(RENDER, DXGI_FORMAT_R16G16_FLOAT, written | drawn),
            target(RENDER, DXGI_FORMAT_D32_FLOAT, depth),
            target((1, 1), DXGI_FORMAT_R32_FLOAT, written),
        ];
        let mut mips = target(RENDER, DXGI_FORMAT_R16G16_FLOAT, written);
        mips.MipLevels = 5;
        let mut slices = target(RENDER, DXGI_FORMAT_R16G16_FLOAT, written);
        slices.DepthOrArraySize = 6;
        let mut buffer = target((1 << 16, 1), DXGI_FORMAT::default(), written);
        buffer.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        let others = [
            target((744, 416), DXGI_FORMAT_R16G16_FLOAT, written),
            // (The finished picture's size and a light map's have a target shaped as a guide too, but fewer or no depth.)
            target((1024, 1024), DXGI_FORMAT_R8G8B8A8_UNORM, drawn),
            target((1024, 1024), DXGI_FORMAT_R16G16_FLOAT, written),
            target((1024, 4096), DXGI_FORMAT_D32_FLOAT, depth),
            target(RENDER, DXGI_FORMAT_R16G16_FLOAT, drawn),
            mips,
            slices,
            buffer,
        ];
        let all: Vec<_> = [guide].into_iter().chain(raw).chain(others).collect();
        let kept = |guides, raw| {
            let apart = Apart::with(guides, raw, all.iter());
            all.iter().map(|desc| apart.keeps(desc)).collect::<Vec<_>>()
        };
        assert!(kept(false, false).iter().all(|kept| !kept));
        assert_eq!(kept(true, false).iter().position(|kept| *kept), Some(0));
        assert_eq!(kept(true, false).iter().filter(|kept| **kept).count(), 1);
        assert_eq!(kept(true, true), [vec![true; 5], vec![false; 8]].concat());
        // Without a depth target there is no telling the G-buffer's size: every target shaped as a guide is kept.
        let drawn_only = [guide, target((1024, 1024), DXGI_FORMAT_R8G8B8A8_UNORM, drawn)];
        let apart = Apart::with(true, true, drawn_only.iter());
        assert!(drawn_only.iter().all(|desc| apart.keeps(desc)));
    }
}
