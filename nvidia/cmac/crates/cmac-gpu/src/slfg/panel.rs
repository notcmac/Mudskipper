//! What the settings menu and the panels at the edges cover, for DLSS-G through Streamline.
//!
//! DLSS-G is given the picture without what is laid over it (`super::interface`)
//! and the finished one, and has to guess from the two what the menu is. Ours
//! lets the scene through, so with the scene moving behind it the guess took the
//! menu's text along: a player saw it smeared in every generated frame, and the
//! performance panel's figures too (2026-12-26). Streamline has a tag that leaves nothing to guess, the
//! interface's own colour and cover, for which
//!
//! `finished = colour + (1 - cover) * picture without it`
//!
//! has to hold. Every pixel where the finished picture is not the one without
//! the interface, and those next to it, is given with full cover and the
//! finished picture's colour. That holds to the bit, and a generated frame shows
//! the menu, with what shows through it, as the frame before it had it. (Drawing
//! the menu once more into a layer of its own would step its movement twice.)
//!
//! Only while the menu or a panel shows: nothing is recorded and no memory is taken
//! without one, and the textures go again a while after the last has closed.
//! `CMAC_SL_PANEL_LAYER=0`: no such tag, as before. Ours, 2026-12-26.

use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use super::interface::{Formats, REST};

const SOURCE: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors = 2), visibility = SHADER_VISIBILITY_PIXEL)"
Texture2D<float4> finished : register(t0);
Texture2D<float4> bare : register(t1);
[RootSignature(RS)]
float4 corner(uint i : SV_VertexID) : SV_Position {
    return float4(float(i & 1) * 4.0 - 1.0, float(i >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
// (Past an edge both read as nothing, which is alike.)
bool laid_over(int2 p) {
    return any(finished.Load(int3(p, 0)).rgb != bare.Load(int3(p, 0)).rgb);
}
[RootSignature(RS)]
float4 cover(float4 at : SV_Position) : SV_Target {
    int2 p = int2(at.xy);
    bool ours = laid_over(p) || laid_over(p + int2(1, 0)) || laid_over(p - int2(1, 0))
        || laid_over(p + int2(0, 1)) || laid_over(p - int2(0, 1));
    return ours ? float4(finished.Load(int3(p, 0)).rgb, 1.0) : float4(0.0, 0.0, 0.0, 0.0);
}
"#;

/// `CMAC_SL_PANEL_LAYER`, read once: on unless `0` or `off`.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    super::interface::on()
        && crate::perf_flags::env_bool(&ON, "CMAC_SL_PANEL_LAYER", "DLSS Frame Generation is given the settings menu and the panels as a layer of their own")
}

/// The formats DLSS-G is told of, with the layer's: the back buffer's, as its colour is taken from it.
pub(super) fn told(formats: Formats) -> Formats {
    told_for(on(), formats)
}

fn told_for(on: bool, formats: Formats) -> Formats {
    if on { Formats { ui: formats.color, ..formats } } else { formats }
}

/// Pairs of views, in a heap of ours used as a ring: a pair lasts until its list has run, and a
/// present takes one.
const PAIRS: u32 = 16;
/// Presents without a panel after which its textures go.
const IDLE: u32 = 600;

struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    root: ID3D12RootSignature,
    vs: Vec<u8>,
    ps: Vec<u8>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("cover"), s!("ps_5_1"))?;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the root signature is inside the pixel shader; plain heap creation and queries.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &ps[..])?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: PAIRS * 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                root,
                vs,
                ps,
            })
        }
    }

    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<ID3D12PipelineState> {
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data and never releases its pointer.
        unsafe {
            device.CreateGraphicsPipelineState(&D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&self.vs[..]),
                PS: code(&self.ps[..]),
                BlendState: blend,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            })
        }
    }

    /// Records the draw of the layer into `target` (a render target of `size`): `finished` and
    /// `bare` are readable by pixel shaders, `turn` is the pair of views to use.
    ///
    /// # Safety
    /// An open list; live objects; views of an earlier use of `turn` no longer read.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw(
        &self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        pipeline: &ID3D12PipelineState,
        target: D3D12_CPU_DESCRIPTOR_HANDLE,
        size: [u32; 2],
        finished: &ID3D12Resource,
        bare: &ID3D12Resource,
        turn: u32,
    ) {
        let first = (turn % PAIRS) * 2;
        // SAFETY: as the caller says; two slots of our own heap.
        unsafe {
            for (i, texture) in [finished, bare].into_iter().enumerate() {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + ((first + i as u32) * self.step) as usize };
                device.CreateShaderResourceView(texture, None, at);
                crate::shows::wrote(at, Some(texture), "as a view of the picture under the menu");
            }
            list.SetDescriptorHeaps(&[Some(self.views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(pipeline);
            list.SetGraphicsRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu + u64::from(first * self.step) });
            list.OMSetRenderTargets(1, Some(&target), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size[0] as f32,
                Height: size[1] as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
            list.DrawInstanced(3, 1, 0, 0);
        }
    }
}

/// The textures for one size and format of the back buffer: a copy of the finished picture (the
/// back buffer is no view's to read), and two layers in turn, as the frame before may still be
/// generated from while this one is written.
struct Made {
    size: [u32; 2],
    format: i32,
    pipeline: ID3D12PipelineState,
    finished: ID3D12Resource,
    layers: [ID3D12Resource; 2],
    turn: u32,
}

struct Slot {
    made: Option<Made>,
    recorded: Option<ID3D12Resource>,
    /// Could not be made at this size and format: not tried at each present.
    refused: Option<([u32; 2], i32)>,
    /// Presents since the last layer.
    idle: u32,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot { made: None, recorded: None, refused: None, idle: 0 });

fn slot() -> std::sync::MutexGuard<'static, Slot> {
    SLOT.lock().unwrap_or_else(|e| e.into_inner())
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| {
        Pass::new(device)
            .inspect_err(|e| tracing::warn!(error = %e, "Streamline: the menu's layer cannot be made, frame generation guesses the menu as before"))
            .ok()
    })
    .as_ref()
}

fn make(host: &crate::host::Host, pass: &Pass, size: [u32; 2], format: DXGI_FORMAT) -> Option<Made> {
    let desc = |flags| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    };
    let pipeline = pass
        .pipeline(&host.device, format)
        .inspect_err(|e| tracing::warn!(error = %e, format = format.0, "Streamline: no pipeline for the menu's layer"))
        .ok()?;
    let layer = || crate::dlssfg::texture(&desc(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET), REST);
    let finished = crate::dlssfg::texture(&desc(D3D12_RESOURCE_FLAG_NONE), REST)?;
    Some(Made { size, format: format.0, pipeline, finished, layers: [layer()?, layer()?], turn: 0 })
}

/// Records on `list`, for a present a panel was drawn in, the layer of what is laid over `bare` (the picture
/// without the interface of this present, in [`REST`]) in `back`, the finished back buffer, in a
/// copy's destination state. Both are left as they were.
///
/// # Safety
/// An open list of the layer's own; live textures of `size` and `format`.
pub(crate) unsafe fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    bare: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
) {
    use crate::host::transition;
    if !on() {
        return;
    }
    let Some(pass) = pass(&host.device) else { return };
    let mut slot = slot();
    if slot.made.as_ref().is_none_or(|m| m.size != size || m.format != format.0) {
        if slot.refused == Some((size, format.0)) {
            return;
        }
        let Some(made) = make(host, pass, size, format) else {
            slot.refused = Some((size, format.0));
            return;
        };
        retire(slot.made.replace(made));
        tracing::info!(
            width = size[0],
            height = size[1],
            format = format.0,
            "Streamline: DLSS Frame Generation is given the settings menu and the panels as a layer of their own (CMAC_SL_PANEL_LAYER; 0: as before)"
        );
    }
    let Some(made) = slot.made.as_mut() else { return };
    made.turn = made.turn.wrapping_add(1);
    let (turn, layer) = (made.turn, made.layers[(made.turn % 2) as usize].clone());
    let (dest, source, read) =
        (D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
    let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
    // SAFETY: as the caller says; textures of ours in their state of rest.
    unsafe {
        list.ResourceBarrier(&[transition(back, dest, source), transition(&made.finished, REST, dest)]);
        list.CopyResource(&made.finished, back);
        list.ResourceBarrier(&[
            transition(back, source, dest),
            transition(&made.finished, dest, read),
            transition(bare, REST, read),
            transition(&layer, REST, target),
        ]);
        pass.draw(&host.device, list, &made.pipeline, host.rtv(0, Some(&layer), None), size, &made.finished, bare, turn);
        list.ResourceBarrier(&[
            transition(&made.finished, read, REST),
            transition(bare, read, REST),
            transition(&layer, target, REST),
        ]);
    }
    slot.recorded = Some(layer);
}

/// The layer recorded for this present, once. A while without one, the textures go.
pub(super) fn recorded() -> Option<ID3D12Resource> {
    let mut slot = slot();
    let layer = slot.recorded.take();
    slot.idle = if layer.is_some() { 0 } else { slot.idle.saturating_add(1) };
    if slot.idle == IDLE {
        retire(slot.made.take());
    }
    layer
}

/// The textures let go ([`super::interface::let_go`]).
pub(super) fn let_go(resized: bool) {
    let mut slot = slot();
    slot.recorded = None;
    if resized {
        slot.refused = None;
    }
    retire(slot.made.take());
}

/// `made` goes once the card is through with it.
fn retire(made: Option<Made>) {
    if let Some(old) = made {
        crate::host::retire((old.pipeline, old.finished, old.layers));
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
    use windows::core::Interface;

    use super::*;
    use crate::host::transition;

    #[test]
    fn the_layers_format_is_the_back_buffers_and_only_with_the_switch() {
        let formats = Formats { color: 24, mvec: 34, depth: 41, hudless: 24, ui: 28 };
        assert_eq!(told_for(true, formats), Formats { ui: 24, ..formats });
        assert_eq!(told_for(false, formats), formats);
    }

    /// On Windows' software device: a picture of 8 x 6 pixels, the menu 2 x 2 of them, one of the
    /// four as bright as the scene behind it. The four and those next to them are held, with the
    /// finished picture's colour; everything else is left to be generated.
    #[test]
    fn the_menu_and_its_edge_are_covered_and_nothing_else() -> windows::core::Result<()> {
        let _alone = crate::WARP_ALONE.lock().unwrap_or_else(|e| e.into_inner());
        const W: usize = 8;
        const H: usize = 6;
        let scene = |x: usize, y: usize| [(x * 30) as u8, (y * 40) as u8, 7, 255];
        let menu = |x: usize, y: usize| (3..5).contains(&x) && (2..4).contains(&y);
        let finished_at = |x: usize, y: usize| if menu(x, y) && (x, y) != (4, 3) { [250, 240, 230, 255] } else { scene(x, y) };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        // SAFETY: every resource lives past the blocking wait for the card.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter::<IDXGIAdapter>()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device)?;
            let device = device.expect("a device");
            let pass = Pass::new(&device)?;
            let pipeline = pass.pipeline(&device, format)?;
            let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, kind, &allocator, None)?;
            let rtvs: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })?;
            let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
            let committed = |heap, desc: &D3D12_RESOURCE_DESC, state| -> windows::core::Result<ID3D12Resource> {
                let mut made = None;
                device.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    desc,
                    state,
                    None,
                    &mut made,
                )?;
                Ok(made.expect("a resource"))
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: W as u64,
                Height: H as u32,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            const PITCH: usize = D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize;
            // (Without the pool's unordered access, which no upload or readback heap allows.)
            let buffer = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc((PITCH * H) as u64) };
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W as u32, Height: H as u32, Depth: 1, RowPitch: PITCH as u32 },
            };
            let placed = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let whole = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(r),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let mut kept = Vec::new();
            let mut picture = |at: &dyn Fn(usize, usize) -> [u8; 4]| -> windows::core::Result<ID3D12Resource> {
                let upload = committed(D3D12_HEAP_TYPE_UPLOAD, &buffer, D3D12_RESOURCE_STATE_GENERIC_READ)?;
                let mut data = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut data))?;
                for y in 0..H {
                    for x in 0..W {
                        data.cast::<u8>().add(y * PITCH + x * 4).cast::<[u8; 4]>().write_unaligned(at(x, y));
                    }
                }
                upload.Unmap(0, None);
                let texture = committed(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COPY_DEST)?;
                list.CopyTextureRegion(&whole(&texture), 0, 0, 0, &placed(&upload), None);
                list.ResourceBarrier(&[transition(
                    &texture,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                )]);
                kept.push(upload);
                Ok(texture)
            };
            let (finished, bare) = (picture(&finished_at)?, picture(&scene)?);
            let layer = committed(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET)?;
            device.CreateRenderTargetView(&layer, None, rtv);
            list.ClearRenderTargetView(rtv, &[1.0; 4], None);
            pass.draw(&device, &list, &pipeline, rtv, [W as u32, H as u32], &finished, &bare, PAIRS + 3);
            list.ResourceBarrier(&[transition(&layer, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let back = committed(D3D12_HEAP_TYPE_READBACK, &buffer, D3D12_RESOURCE_STATE_COPY_DEST)?;
            list.CopyTextureRegion(&placed(&back), 0, 0, 0, &whole(&layer), None);
            list.Close()?;
            queue.ExecuteCommandLists(&[Some(list.cast()?)]);
            queue.Signal(&fence, 1)?;
            fence.SetEventOnCompletion(1, Default::default())?;
            assert_eq!(fence.GetCompletedValue(), 1);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            for y in 0..H {
                for x in 0..W {
                    let got = data.cast::<u8>().add(y * PITCH + x * 4).cast::<[u8; 4]>().read_unaligned();
                    let changed = |x: usize, y: usize| menu(x, y) && (x, y) != (4, 3);
                    let near = changed(x, y)
                        || changed(x + 1, y)
                        || changed(x, y + 1)
                        || (x > 0 && changed(x - 1, y))
                        || (y > 0 && changed(x, y - 1));
                    let [r, g, b, _] = finished_at(x, y);
                    assert_eq!(got, if near { [r, g, b, 255] } else { [0; 4] }, "{x}, {y}");
                    // Streamline's rule, for each pixel: the finished picture from the two.
                    let under = if near { [0; 3] } else { [scene(x, y)[0], scene(x, y)[1], scene(x, y)[2]] };
                    assert_eq!([got[0] + under[0], got[1] + under[1], got[2] + under[2]], [r, g, b], "{x}, {y}");
                }
            }
            back.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        Ok(())
    }
}
