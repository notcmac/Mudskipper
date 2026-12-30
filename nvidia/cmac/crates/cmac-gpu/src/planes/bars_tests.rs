//! Order 66 T12-P2 (`CMAC_AMD_PRESENT_BARS`): the back buffer byte for byte the same whether the
//! present clears the whole target or the bars alone, on Windows' software device (WARP), for a
//! letterbox and a pillarbox with fractional edges.

use super::*;
use crate::host::transition;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

#[test]
fn bars_only_clear_leaves_the_same_back_buffer() -> windows::core::Result<()> {
    // (One WARP test at a time: `super::WARP_TESTS`.)
    let _one = super::WARP_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // SAFETY: all command resources live through the blocking fence wait.
    unsafe {
        let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
        let device = device.unwrap();
        let pass = Pass::new(&device)?;
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
        let rtvs: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 1,
            ..Default::default()
        })?;
        let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let make = |width: u32, height: u32| -> windows::core::Result<ID3D12Resource> {
            let mut texture = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(width),
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                },
                rt,
                None,
                &mut texture,
            )?;
            Ok(texture.unwrap())
        };
        let pipeline = pass.pipeline(&device, format, PassKind::Scene).unwrap();
        let mut signal = 0;
        // The back buffer's bytes after a present of a flat picture in `window`, over a target
        // filled with another colour first (what the last frame left).
        let mut present = |size: [u32; 2], window: D3D12_VIEWPORT, bars_only: bool| -> windows::core::Result<Vec<u8>> {
            allocator.Reset()?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
            let plane = make(size[0], size[1])?;
            let back = make(size[0], size[1])?;
            device.CreateRenderTargetView(&plane, None, rtv);
            list.ClearRenderTargetView(rtv, &[0.25, 0.5, 0.75, 1.0], None);
            list.ResourceBarrier(&[transition(&plane, rt, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
            device.CreateRenderTargetView(&back, None, rtv);
            list.ClearRenderTargetView(rtv, &[1.0, 0.0, 1.0, 0.5], None);
            draw_at(&pass, &device, &list, &pipeline, rtv, size, &plane, format, Layer::Scene, false, Some(window), bars_only);
            list.ResourceBarrier(&[transition(&back, rt, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut bytes = 0;
            device.GetCopyableFootprints(&back.GetDesc(), 0, 1, 0, Some(&mut footprint), None, None, Some(&mut bytes));
            let mut readback: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(bytes) },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback,
            )?;
            let readback = readback.unwrap();
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&readback),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            signal += 1;
            queue.Signal(&fence, signal)?;
            fence.SetEventOnCompletion(signal, Default::default())?;
            assert_eq!(fence.GetCompletedValue(), signal);
            let mut data = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut data))?;
            let pitch = footprint.Footprint.RowPitch as usize;
            let row = size[0] as usize * 4;
            let all = std::slice::from_raw_parts(data.cast::<u8>(), bytes as usize);
            let pixels = (0..size[1] as usize).flat_map(|y| all[y * pitch..y * pitch + row].iter().copied()).collect();
            readback.Unmap(0, Some(&D3D12_RANGE::default()));
            Ok(pixels)
        };

        // A 16:9 target shown in a 16:10 client (letterbox) and in a 21:9 one (pillarbox): the
        // viewports `aspect_viewport_for` makes, with fractional edges.
        for (size, client) in [([32u32, 18u32], [32u32, 20u32]), ([32, 18], [43, 18]), ([64, 36], [64, 40])] {
            let window = aspect_viewport_for(size, client).expect("bars");
            let r = crate::amd_speed::present_bars::bars(size, [window.TopLeftX, window.TopLeftY, window.Width, window.Height]);
            assert!(r.is_some(), "{size:?} in {client:?}: no bars ({window:?})");
            let whole = present(size, window, false)?;
            let bars = present(size, window, true)?;
            assert_eq!(whole, bars, "{size:?} in {client:?}: the bars-only clear left other bytes");
            // Black bars and the picture both there: the corners black, the centre the picture.
            assert_eq!(&whole[0..4], &[0, 0, 0, 255]);
            let centre = ((size[1] as usize / 2) * size[0] as usize + size[0] as usize / 2) * 4;
            let c = &whole[centre..centre + 4];
            assert!(c[2] > 150 && c[0] < 100 && c[3] == 255, "{size:?} in {client:?}: centre {c:?}");
        }
    }
    Ok(())
}
