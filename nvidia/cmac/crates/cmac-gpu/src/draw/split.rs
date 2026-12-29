//! What the views bound to a tile list's indirect dispatch say of the list's capacity
//! (`CMAC_INDIRECT_ADAPTIVE_SPLIT`, on unless `0`; `crate::indirect::adaptive`).
//!
//! GPL-3.0-or-later. 2026-12-22.
//!
//! Nothing here is called with the switch off. With it on, the title's own descriptor
//! records are read (never a host slot, never the card): a record that is not exactly
//! the view expected gives `None`, and the dispatch then runs in all its parts as before.

use cmac_shader::{ResourceType, RootType};
use windows::Win32::Graphics::Direct3D12::*;

use super::{Root, State};
use crate::descriptor::View;
use crate::object::This;
use crate::pipeline::host::HostPipeline;

// Only a full-size single-slice view can identify the screen grid here.
fn split_extent(desc: &D3D12_RESOURCE_DESC) -> Option<(u32, u32)> {
    let limit = D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION;
    let width = u32::try_from(desc.Width).ok()?;
    (desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.MipLevels != 0
        && (1..=limit).contains(&width)
        && (1..=limit).contains(&desc.Height))
    .then_some((width, desc.Height))
}

fn split_texture(view: View, kind: ResourceType) -> Option<(u32, u32)> {
    let view = crate::descriptor::host::placed_texture(&view).unwrap_or(view);
    let resource = match (kind, view) {
        (ResourceType::Srv, View::Shader(r, None)) | (ResourceType::Uav, View::Unordered(r, 0, None)) => r,
        (ResourceType::Srv, View::Shader(r, Some(d)))
            if d[1] == D3D12_SRV_DIMENSION_TEXTURE2D.0 as u32 && d[4] == 0 && d[5] != 0 && d[6] == 0 && d[7] == 0 =>
        {
            r
        }
        (ResourceType::Uav, View::Unordered(r, 0, Some(d)))
            if d[1] == D3D12_UAV_DIMENSION_TEXTURE2D.0 as u32 && d[2] == 0 && d[3] == 0 =>
        {
            r
        }
        _ => return None,
    };
    let copy = crate::resource::host_copy_made(resource as This)?;
    // SAFETY: the shared copy retains the texture.
    split_extent(&unsafe { copy.texture.GetDesc() })
}

// Accept only the typed gather list or the raw/structured decal UAVs.
// Require a complete view starting at element zero, with no counter.
fn split_buffer(view: &View, kind: ResourceType, stride: u32) -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_UINT};
    let words: &[u32] = match (kind, view) {
        (ResourceType::Srv, View::Shader(_, Some(d))) | (ResourceType::Uav, View::Unordered(_, 0, Some(d))) => d,
        (ResourceType::Srv, View::Placed(false, r, d)) | (ResourceType::Uav, View::Placed(true, r, d))
            if r[0] == D3D12_RESOURCE_DIMENSION_BUFFER.0 as u32 =>
        {
            d
        }
        _ => return None,
    };
    let valid = match kind {
        ResourceType::Srv => {
            words[1] == D3D12_SRV_DIMENSION_BUFFER.0 as u32
                && words[0] == DXGI_FORMAT_R32_UINT.0 as u32
                && words[4..6] == [0, 0]
                && words[7..9] == [0, 0]
        }
        ResourceType::Uav => {
            words[1] == D3D12_UAV_DIMENSION_BUFFER.0 as u32
                && words[2..4] == [0, 0]
                && words[6..8] == [0, 0]
                && ((words[0] == 0 && words[5] == stride && words[8] == 0)
                    || (words[0] == DXGI_FORMAT_R32_TYPELESS.0 as u32
                        && words[5] == 0
                        && words[8] == D3D12_BUFFER_UAV_FLAG_RAW.0 as u32))
        }
        _ => false,
    };
    if !valid {
        return None;
    }
    let (at, bytes) = crate::descriptor::host::buffer_range(view)?;
    let (base, size) = crate::descriptor::host::buffer_extent(view)?;
    (base != 0 && at == base && bytes != 0 && bytes <= size && base.checked_add(size).is_some()).then_some(bytes)
}

/// The width and height of the two-dimensional texture the view at `handle` names, if its host copy is made (asked
/// without making it).
fn image_size(handle: u64) -> Option<(u64, u32)> {
    let view = crate::descriptor::view(handle)?;
    let (View::Shader(r, _) | View::Unordered(r, ..)) = crate::descriptor::host::placed_texture(&view).unwrap_or(view)
    else {
        return None;
    };
    let copy = crate::resource::host_copy_made(r as This)?;
    // SAFETY: a live texture, held by `copy`.
    let desc = unsafe { copy.texture.GetDesc() };
    (desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D).then_some((desc.Width, desc.Height))
}

impl State {
    /// The groups the tile list `layout` of compute pipeline `p` can hold, from the views
    /// the title has bound for it; `None` where any of them is not the one expected.
    fn split_groups(&self, p: &HostPipeline, layout: crate::indirect::TileList) -> Option<u64> {
        use ResourceType::{Srv, Uav};
        use crate::indirect::TileList;
        let stage = p.stages.first()?.translated();
        // Table offsets in dwords. Never read a partial heap slot or an entry
        // absent from the current program.
        let view = |slot: u8, offset: u32, kind| {
            if !stage
                .used
                .iter()
                .any(|u| u.root == RootType::Table && u.slot == slot && u.kind == kind && u.table_offset_dwords == offset)
            {
                return None;
            }
            let &Root::Table(table) = self.roots_ref(true).get(usize::from(slot))? else { return None };
            let heap = self.heap_of(table)?;
            let handle = table.checked_add(u64::from(offset) * 4)?;
            if heap.samplers() || heap.handle(heap.index(handle)?)? != handle {
                return None;
            }
            crate::descriptor::view(handle)
        };
        match layout {
            TileList::Gather => {
                // Full-rate metadata and flags, never the half-size UAV.
                let output = split_texture(view(1, 88, Uav)?, Uav)?;
                if split_texture(view(1, 64, Srv)?, Srv)? != output {
                    return None;
                }
                let mask = split_texture(view(0, 448, Srv)?, Srv)?;
                let list = split_buffer(&view(1, 8, Srv)?, Srv, 4)?;
                crate::indirect::gather_groups(output, mask, list)
            }
            TileList::DecalReduce | TileList::DecalResolve => {
                // Reduce writes the list and masks only. Resolve also
                // writes the G-buffer at the visibility texel coordinates.
                let resolve = layout == TileList::DecalResolve;
                let offset = if resolve { 24 } else { 8 };
                let visibility = split_texture(view(1, offset, Srv)?, Srv)?;
                if resolve && split_texture(view(1, 48, Uav)?, Uav)? != visibility {
                    return None;
                }
                let masks = split_buffer(&view(1, offset + 8, Uav)?, Uav, 16)?;
                let list = split_buffer(&view(1, offset + 16, Uav)?, Uav, 4)?;
                crate::indirect::decal_groups(visibility, list, masks)
            }
        }
    }

    /// Cut plan PO-K4 (`CMAC_AMD_HEATHAZE_UNSPLIT`, on an AMD card): the parts a HeatHaze
    /// in-scattering dispatch of `p` runs in, `running` before. One where the render size known
    /// (the largest side of every full-size 2D view of its tables, and the upscaler's render size
    /// where one is known) bounds its record at or under `crate::barriercut::HAZE_MOST`; else
    /// `running`. Any other program: `running`, nothing read.
    pub(super) fn haze_parts(&self, p: &HostPipeline, running: u32) -> u32 {
        let Some(stage) = p.stages.first() else { return running };
        if !crate::barriercut::is_haze(stage.shader.hash.as_str()) {
            return running;
        }
        let sizes = self.table_texture_sizes(p);
        let taken = crate::barriercut::haze_one_part(sizes.iter().copied());
        crate::barriercut::note_haze(stage.shader.hash.as_str(), &sizes, taken);
        if taken.is_ok() { 1 } else { running }
    }

    /// The sizes of the 2D single-slice textures behind the first view of every SRV and UAV
    /// table range of `p`'s first program, from the title's descriptor records (never the card),
    /// then the upscaler's render size where one is known.
    fn table_texture_sizes(&self, p: &HostPipeline) -> Vec<(u32, u32)> {
        use ResourceType::{Srv, Uav};
        let mut sizes = Vec::new();
        let Some(stage) = p.stages.first().map(|s| s.translated()) else { return sizes };
        for u in &stage.used {
            if u.root != RootType::Table || !matches!(u.kind, Srv | Uav) {
                continue;
            }
            let Some(&Root::Table(table)) = self.roots_ref(true).get(usize::from(u.slot)) else { continue };
            let Some(heap) = self.heap_of(table) else { continue };
            let Some(handle) = table.checked_add(u64::from(u.table_offset_dwords) * 4) else { continue };
            if heap.samplers() || heap.index(handle).and_then(|i| heap.handle(i)) != Some(handle) {
                continue;
            }
            if let Some(size) = crate::descriptor::view(handle).and_then(|v| split_texture(v, u.kind)) {
                sizes.push(size);
            }
        }
        if let Some([w, h]) = crate::dlss::raw_render() {
            sizes.push((w, h));
        }
        sizes
    }

    /// Whether the images a program works on are small enough now that its record cannot pass what the host runs in
    /// one dimension. They are looked up in the bound tables at every dispatch, so a change of the render size counts
    /// from the first dispatch that uses the new images.
    fn whole_by_size(&self, sized: crate::indirect::BySize) -> bool {
        let [Root::Table(scene), Root::Table(own), ..] = self.roots_ref(true).as_slice() else { return false };
        sized.whole(image_size(scene + crate::indirect::SCENE_DEPTH), image_size(own + sized.image))
    }

    /// [`Self::whole_by_size`] refused `sized` for `p`'s first program: the same sizes read again
    /// and told (`crate::amd_speed::draw_indirect::whole_why`). Log only, never a decision.
    fn say_whole_refused(&self, p: &HostPipeline, sized: crate::indirect::BySize) {
        let Some(stage) = p.stages.first() else { return };
        let hash = stage.shader.hash.as_str();
        let (scene, image, refused) = match self.roots_ref(true).as_slice() {
            [Root::Table(scene), Root::Table(own), ..] => {
                let scene = image_size(scene + crate::indirect::SCENE_DEPTH);
                let image = image_size(own + sized.image);
                let Err(refused) = sized.why(scene, image) else { return };
                (scene, image, Some(refused))
            }
            _ => (None, None, None),
        };
        crate::amd_speed::draw_indirect::whole_why::note(hash, sized.image, scene, image, refused);
    }

    /// The parts an indirect dispatch of `p` that is executed in parts (`in_parts`) runs
    /// in: all of them (`crate::indirect::SPLIT`) with the switch off, which reads
    /// nothing; with it on, as many as the program's tile list can hold
    /// ([`Self::split_groups`]). One part means: execute the record as the title made it.
    pub(super) fn split_parts(&self, p: &HostPipeline, flags: &crate::indirect::PipelineFlags, in_parts: bool) -> u32 {
        if in_parts && flags.sized.is_some_and(|s| self.whole_by_size(s)) {
            return 1;
        }
        // Waste hunt #10 (`CMAC_AMD_WHOLE_WHY`, AMD only, off by default): why it was refused, said.
        if in_parts
            && let Some(sized) = flags.sized
            && crate::amd_speed::draw_indirect::whole_why::on()
        {
            self.say_whole_refused(p, sized);
        }
        parts_when(in_parts, crate::indirect::adaptive_split_enabled(), || {
            flags.active_parts(true, |layout| self.split_groups(p, layout))
        })
    }
}

/// [`State::split_parts`]'s gate: `read` is asked only for a dispatch executed in parts
/// and only with the switch on; otherwise every part runs and nothing is read.
fn parts_when(in_parts: bool, enabled: bool, read: impl FnOnce() -> u32) -> u32 {
    if in_parts && enabled { read() } else { crate::indirect::SPLIT }
}

#[cfg(test)]
mod tests {
    //! Two tests of the same names (`draw.rs`).
    use super::*;

    #[test]
    fn adaptive_split_rejects_unknown_and_non_screen_textures() {
        use ResourceType::{Srv, Uav};
        let mut desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1920,
            Height: 1080,
            DepthOrArraySize: 1,
            MipLevels: 1,
            ..Default::default()
        };
        desc.SampleDesc.Count = 1;
        assert_eq!(split_extent(&desc), Some((1920, 1080)));
        for invalid in [
            D3D12_RESOURCE_DESC { Width: u64::MAX, ..desc },
            D3D12_RESOURCE_DESC { Height: 0, ..desc },
            D3D12_RESOURCE_DESC { MipLevels: 0, ..desc },
            D3D12_RESOURCE_DESC { DepthOrArraySize: 2, ..desc },
            D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE1D, ..desc },
            D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, ..desc },
        ] {
            assert_eq!(split_extent(&invalid), None);
        }
        desc.SampleDesc.Count = 4;
        assert_eq!(split_extent(&desc), None);
        assert_eq!(split_texture(View::Unordered(0, 0, None), Uav), None);
        assert_eq!(split_texture(View::Shader(0, None), Uav), None);
        assert_eq!(split_texture(View::Constant(0, 0), Srv), None);
    }

    #[test]
    fn adaptive_split_requires_the_exact_buffer_layout() {
        use ResourceType::{Srv, Uav};
        let mut resource = [0; 14];
        resource[0] = D3D12_RESOURCE_DIMENSION_BUFFER.0 as u32;
        resource[4] = 4096;
        let mut d = [0; 16];
        d[1] = D3D12_UAV_DIMENSION_BUFFER.0 as u32;
        d[4] = 256;
        d[5] = 16;
        d[10] = 0x10000;
        let view = View::Placed(true, resource, d);
        assert_eq!(split_buffer(&view, Uav, 16), Some(4096));
        assert_eq!(split_buffer(&view, Uav, 4), None);
        assert_eq!(split_buffer(&view, Srv, 4), None);
        for (word, value) in [(1, 4), (2, 1), (4, 0), (4, 257), (6, 1), (10, 0)] {
            let mut invalid = d;
            invalid[word] = value;
            assert_eq!(split_buffer(&View::Placed(true, resource, invalid), Uav, 16), None);
        }
        d[0] = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT.0 as u32;
        d[4] = 0;
        d[5] = 0;
        d[6] = 1024;
        assert_eq!(split_buffer(&View::Placed(false, resource, d), Srv, 4), Some(4096));
        d[4] = 1;
        assert_eq!(split_buffer(&View::Placed(false, resource, d), Srv, 4), None);
    }

    /// Off: no view is read and every part runs, as before the port. On:
    /// only a dispatch that is executed in parts is looked at.
    #[test]
    fn with_the_switch_off_every_part_runs_and_nothing_is_read() {
        use crate::indirect::SPLIT;
        assert_eq!(parts_when(true, false, || unreachable!()), SPLIT);
        assert_eq!(parts_when(false, false, || unreachable!()), SPLIT);
        assert_eq!(parts_when(false, true, || unreachable!()), SPLIT);
        assert_eq!(parts_when(true, true, || 1), 1);
        assert_eq!(parts_when(true, true, || SPLIT), SPLIT);
    }
}
