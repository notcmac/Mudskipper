//! What a barrier may say on a true compute list (`CMAC_ASYNC_COMPUTE=1`,
//! `crate::asynccompute`), and the barriers taken down to that.
//!
//! D3D12 lets a compute list name no stage of the graphics pipeline, no access
//! of one and no layout of one; a list that does fails as it closes. The
//! title's own barriers on its compute lists name none (885,867 calls in one
//! flight of `CMAC_ASYNC_COMPUTE=report`), but nothing else holds them to it,
//! so every barrier is read here before a compute list is given it:
//! - a graphics stage becomes the compute stage: what the graphics queue did
//!   before is ordered by the fence between the two queues;
//! - an access of a graphics stage goes; where nothing is left, a texture's
//!   side becomes no stage and no access, a buffer's any stage and access;
//! - a layout of the direct queue becomes the compute queue's of the same
//!   name, any other one a compute list may not name the common one. Each is
//!   counted (`crate::asynccompute::layout_changed`), as the texture is then
//!   not in the layout the title's lists say.

use super::*;
use crate::computecheck::{ACCESS_FITS, Layout, SYNC_GRAPHICS, layout as fits};

/// How far each layout of the compute queue is above the direct queue's.
const QUEUE_LAYOUTS: u32 = 6;

/// Whether barriers for `list7` go through this: it is a compute list. One load
/// with the switch off.
fn narrows(list7: &ID3D12GraphicsCommandList7) -> bool {
    // SAFETY: a plain query of a live list.
    crate::asynccompute::on()
        && unsafe { list7.GetType() } == windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_COMPUTE
}

/// The stages `sync`, on a compute list.
fn stages(sync: u32) -> u32 {
    if sync & SYNC_GRAPHICS == 0 { sync } else { sync & !SYNC_GRAPHICS | SYNC_COMPUTE_SHADING }
}

/// One side of a barrier, `(sync, access)`; `none` where no access is left.
fn side(sync: u32, access: u32, none: (u32, u32)) -> (u32, u32) {
    match access & ACCESS_FITS {
        0 if access != ACCESS_COMMON => none,
        kept => (stages(sync), kept),
    }
}

/// Both sides of a barrier that names no layout.
fn sides(sync: [u32; 2], access: [u32; 2], none: (u32, u32)) -> ([u32; 2], [u32; 2]) {
    let [before, after] = [0, 1].map(|i| side(sync[i], access[i], none));
    ([before.0, after.0], [before.1, after.1])
}

/// Layout `layout`, on a compute list.
fn layout(layout: u32) -> u32 {
    match fits(layout) {
        Layout::Fits => layout,
        Layout::Direct => layout + QUEUE_LAYOUTS,
        Layout::Graphics => LAYOUT_COMMON,
    }
}

/// Both accesses any one, where one of them became so: D3D12 refuses any access
/// before next to a named one after ([`Global::global_takes`]).
fn common(before: [u32; 2], access: [u32; 2]) -> [u32; 2] {
    if access != before && access.contains(&ACCESS_COMMON) { [ACCESS_COMMON; 2] } else { access }
}

fn global(b: &Global) -> Global {
    let (sync, access) = sides(b.sync, b.access, (SYNC_ALL, ACCESS_COMMON));
    Global { sync, access: common(b.access, access) }
}

fn texture(b: &Texture) -> Texture {
    let (sync, access) = sides(b.sync, b.access, (SYNC_NONE, ACCESS_NO_ACCESS));
    Texture { sync, access, layout: b.layout.map(layout), ..*b }
}

fn buffer(b: &Buffer) -> Buffer {
    let (sync, access) = sides(b.sync, b.access, (SYNC_ALL, ACCESS_COMMON));
    Buffer { sync, access: common(b.access, access), ..*b }
}

/// `globals` and `textures` for `list7`; `None` where they go as they are.
pub(super) fn call(list7: &ID3D12GraphicsCommandList7, globals: &[Global], textures: &[Texture]) -> Option<(Vec<Global>, Vec<Texture>)> {
    if !narrows(list7) {
        return None;
    }
    let textures = textures.iter().map(|b| {
        let fitting = texture(b);
        for (from, to) in b.layout.into_iter().zip(fitting.layout) {
            if from != to {
                crate::asynccompute::layout_changed(from);
            }
        }
        fitting
    });
    Some((globals.iter().map(global).collect(), textures.collect()))
}

/// The buffer barriers `buffers` for `list7`; `None` where they go as they are.
pub(super) fn buffers(list7: &ID3D12GraphicsCommandList7, buffers: &[Buffer]) -> Option<Vec<Buffer>> {
    narrows(list7).then(|| buffers.iter().map(buffer).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RENDER_TARGET: u32 = 0x8;
    const DEPTH_READ: u32 = 0x40;

    #[test]
    fn what_a_compute_list_may_say_stays_as_it_is() {
        for sync in [
            SYNC_NONE,
            SYNC_ALL,
            SYNC_COMPUTE_SHADING,
            SYNC_RAYTRACING,
            SYNC_COPY,
            SYNC_EXECUTE_INDIRECT,
            SYNC_ALL_SHADING,
            SYNC_CLEAR_UAV,
            SYNC_SPLIT,
        ] {
            assert_eq!(stages(sync), sync, "{sync:#x}");
        }
        let b = Global { sync: [SYNC_COMPUTE_SHADING, SYNC_COPY], access: [ACCESS_UNORDERED_ACCESS, ACCESS_COPY_SOURCE] };
        assert_eq!(global(&b), b);
        assert_eq!(global(&FULL), FULL);
        let left = test_texture(
            [SYNC_NONE, SYNC_COMPUTE_SHADING],
            [ACCESS_NO_ACCESS, ACCESS_UNORDERED_ACCESS],
            [LAYOUT_UNDEFINED, LAYOUT_UNORDERED_ACCESS],
            WHOLE,
        );
        let b = texture(&left);
        assert_eq!((b.sync, b.access, b.layout), (left.sync, left.access, left.layout));
    }

    #[test]
    fn graphics_stages_become_the_compute_stage() {
        assert_eq!(stages(SYNC_DRAW), SYNC_COMPUTE_SHADING);
        assert_eq!(stages(SYNC_PIXEL_SHADING | SYNC_COPY), SYNC_COMPUTE_SHADING | SYNC_COPY);
        assert_eq!(stages(SYNC_RENDER_TARGET | SYNC_SPLIT), SYNC_COMPUTE_SHADING | SYNC_SPLIT);
        // The access of a shader stays with it, the one of a target goes.
        let read = Global { sync: [SYNC_RENDER_TARGET | SYNC_COMPUTE_SHADING, SYNC_PIXEL_SHADING], access: [RENDER_TARGET | ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] };
        assert_eq!(
            global(&read),
            Global { sync: [SYNC_COMPUTE_SHADING; 2], access: [ACCESS_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE] }
        );
    }

    #[test]
    fn a_side_with_no_access_left_is_a_whole_one_or_none() {
        let target = Global { sync: [SYNC_RENDER_TARGET, SYNC_COMPUTE_SHADING], access: [RENDER_TARGET, ACCESS_SHADER_RESOURCE] };
        assert_eq!(
            global(&target),
            Global { sync: [SYNC_ALL, SYNC_COMPUTE_SHADING], access: [ACCESS_COMMON; 2] }
        );
        let depth = test_texture(
            [SYNC_DEPTH_STENCIL, SYNC_COMPUTE_SHADING],
            [DEPTH_READ, ACCESS_SHADER_RESOURCE],
            [LAYOUT_DEPTH_STENCIL_READ, LAYOUT_SHADER_RESOURCE],
            WHOLE,
        );
        let b = texture(&depth);
        assert_eq!(b.sync, [SYNC_NONE, SYNC_COMPUTE_SHADING]);
        assert_eq!(b.access, [ACCESS_NO_ACCESS, ACCESS_SHADER_RESOURCE]);
        assert_eq!(b.layout, [LAYOUT_COMMON, LAYOUT_SHADER_RESOURCE]);
        // Nothing of the subresources, the texture or the flags changes.
        assert_eq!((b.sub, b.resource(), b.flags), (depth.sub, depth.resource(), depth.flags));
    }

    #[test]
    fn the_direct_queues_layouts_become_the_compute_queues() {
        for direct in 18..=23 {
            assert_eq!(layout(direct), direct + 6);
            assert_eq!(fits(layout(direct)), Layout::Fits);
        }
        for graphics in [LAYOUT_RENDER_TARGET, LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_RESOLVE_DEST] {
            assert_eq!(layout(graphics), LAYOUT_COMMON);
        }
    }

    /// The software adapter, and a texture and a buffer for the barriers of
    /// compute lists; `None` without one that takes enhanced barriers.
    struct Software {
        device: windows::Win32::Graphics::Direct3D12::ID3D12Device,
        texture: ID3D12Resource,
        buffer: ID3D12Resource,
    }

    impl Software {
        fn new() -> Option<Self> {
            use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
            use windows::Win32::Graphics::Direct3D12::*;
            use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
            use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
            // SAFETY: plain device and texture creation on the software adapter.
            unsafe {
                let adapter: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().ok()?.EnumWarpAdapter().ok()?;
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).ok()?;
                let device = device?;
                let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
                let size = size_of_val(&options) as u32;
                device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, (&raw mut options).cast(), size).ok()?;
                if !options.EnhancedBarriersSupported.as_bool() {
                    return None;
                }
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: 16,
                    Height: 16,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                };
                let made = |desc: &D3D12_RESOURCE_DESC| {
                    let mut made: Option<ID3D12Resource> = None;
                    device
                        .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, D3D12_RESOURCE_STATE_COMMON, None, &mut made)
                        .ok()?;
                    made
                };
                let texture = made(&desc)?;
                let buffer = made(&D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    Format: Default::default(),
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..desc
                })?;
                Some(Self { device, texture, buffer })
            }
        }

        /// Whether a compute list with these barriers in one call closes.
        fn closes(&self, globals: &[Global], textures: &[Texture]) -> bool {
            self.closes_with(|list| record(list, globals, textures))
        }

        fn closes_with(&self, work: impl FnOnce(&ID3D12GraphicsCommandList7)) -> bool {
            use windows::Win32::Graphics::Direct3D12::{D3D12_COMMAND_LIST_TYPE_COMPUTE, ID3D12CommandAllocator};
            // SAFETY: a list of this test's alone, on a live device.
            unsafe {
                let allocator: ID3D12CommandAllocator =
                    self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE).unwrap();
                let list: ID3D12GraphicsCommandList7 =
                    self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None).unwrap();
                work(&list);
                list.Close().is_ok()
            }
        }

        fn named(&self, sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) -> Texture {
            Texture { sync, access, layout, resource: self.texture.as_raw(), sub: WHOLE, flags: 0 }
        }
    }

    /// What the runtime itself says: a compute list closes with every barrier as
    /// it is made here, among them ones it refuses as the title would state them.
    #[test]
    fn a_compute_list_closes_with_what_is_made_here() {
        let Some(card) = Software::new() else {
            eprintln!("no software adapter with enhanced barriers: not checked");
            return;
        };
        let shader = (SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE);
        let sides = [
            shader,
            (SYNC_ALL_SHADING, ACCESS_SHADER_RESOURCE, LAYOUT_GENERIC_READ),
            (SYNC_ALL, ACCESS_COMMON, LAYOUT_COMMON),
            (SYNC_PIXEL_SHADING | SYNC_COMPUTE_SHADING, ACCESS_SHADER_RESOURCE, LAYOUT_SHADER_RESOURCE),
            (SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS, LAYOUT_UNORDERED_ACCESS),
            (SYNC_COPY, ACCESS_COPY_SOURCE, LAYOUT_COPY_SOURCE),
            (SYNC_COPY, ACCESS_COPY_DEST, LAYOUT_COPY_DEST),
            (SYNC_RENDER_TARGET, RENDER_TARGET, LAYOUT_RENDER_TARGET),
            (SYNC_DEPTH_STENCIL, DEPTH_READ, LAYOUT_DEPTH_STENCIL_READ),
            (SYNC_DEPTH_STENCIL, ACCESS_DEPTH_STENCIL_WRITE, LAYOUT_DEPTH_STENCIL_WRITE),
            (SYNC_DRAW, ACCESS_SHADER_RESOURCE, 21),
            (SYNC_COMPUTE_SHADING, ACCESS_UNORDERED_ACCESS, LAYOUT_DIRECT_UNORDERED_ACCESS),
        ];
        for before in sides {
            for after in sides {
                let (sync, access) = ([before.0, after.0], [before.1, after.1]);
                let made = texture(&card.named(sync, access, [before.2, after.2]));
                assert!(card.closes(&[], &[made]), "texture {before:x?} to {after:x?}");
                // (A global barrier never comes here as D3D12 refuses it anywhere: `Read::host_access`.)
                let stated = Global { sync, access };
                if stated.global_takes() {
                    assert!(card.closes(&[global(&stated)], &[]), "global {before:x?} to {after:x?}");
                }
            }
        }
        // The layer's own waits, as they are.
        for wait in [Wait::ClampAfter, Wait::CopyBefore, Wait::CopyBetween, Wait::CopyAfter, Wait::WindowMask] {
            let wait = wait.global();
            assert_eq!(global(&wait), wait);
            assert!(card.closes(&[wait], &[]), "{wait:x?}");
        }
        // The states of the layer's own textures and of upload memory.
        let moved = |resource: &ID3D12Resource, after: u32| {
            use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATES};
            let barrier =
                crate::host::transition(resource, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATES(after as i32));
            // SAFETY: an open list and a live resource.
            card.closes_with(|list| unsafe { list.ResourceBarrier(&[barrier]) })
        };
        const GENERIC_READ: u32 = 0x1 | 0x2 | 0x40 | 0x80 | 0x200 | 0x800;
        const READ_BY_SHADERS: u32 = 0x40 | 0x80;
        for (resource, state) in [(&card.buffer, GENERIC_READ), (&card.texture, READ_BY_SHADERS), (&card.texture, 0x8)] {
            assert!(moved(resource, crate::asynccompute::state(true, state)), "{state:#x}");
        }
        // (The runtime does refuse: the same calls as a direct list has them.)
        assert!(!moved(&card.buffer, GENERIC_READ));
        let target = card.named([SYNC_RENDER_TARGET, shader.0], [RENDER_TARGET, shader.1], [LAYOUT_RENDER_TARGET, shader.2]);
        assert!(!card.closes(&[], &[target]));
    }

    /// Every side this makes is one a compute list may name.
    #[test]
    fn nothing_of_the_graphics_pipeline_is_left() {
        for bit in 0..32 {
            for other in 0..32 {
                let b = global(&Global { sync: [1 << bit | 1 << other, SYNC_ALL], access: [1 << bit, 1 << other] });
                assert_eq!(b.sync[0] & SYNC_GRAPHICS, 0);
                assert_eq!((b.access[0] | b.access[1]) & !ACCESS_FITS, 0);
                assert_eq!(b.access.contains(&ACCESS_COMMON), b.access == [ACCESS_COMMON; 2]);
            }
        }
    }
}
