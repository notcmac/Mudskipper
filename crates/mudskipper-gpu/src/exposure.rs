//! Exposure of the shown picture (`MUD_EXPOSURE=<EV>`, 0 by default; F1
//! Game settings, Display: Exposure, live; after larp's plane pass
//! multiplier `exp2(EV)`, cnf-amd 2026.12.05-amd-4.2, GPL-3.0-or-later).
//!
//! At 0 EV nothing is made or recorded: the picture is shown as without
//! the switch, bit for bit. Otherwise, once the picture is in the swap
//! chain's buffer (copied, centred, or composed from two planes), the
//! buffer is multiplied by the light's factor in place by the blender, one
//! triangle over the buffer that reads nothing: brighter, the buffer plus
//! itself times (factor - 1); darker, itself times the factor. Black stays
//! black (the sides of a centred picture too), and our overlay is drawn
//! after it, as it was. The buffer holds display values (8 or 10 bits a
//! channel, gamma-encoded): the factor there is 2^(EV / 2.2), so that the
//! light is 2^EV times; a floating-point buffer holds the light itself and
//! takes 2^EV. EV is -2 to +2 (at +2 a gamma-encoded factor is 1.88, and
//! what was above 1 / 1.88 of white is white).
//!
//! Not while frame generation shows the frames (its in-between frames are
//! made from the pictures before this: they would differ in light from the
//! real frames between them); the caller leaves it out there.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::host::Host;

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=1, b0, visibility=SHADER_VISIBILITY_PIXEL)"
cbuffer Light : register(b0) { float factor; };
[RootSignature(RS)]
float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
[RootSignature(RS)]
float4 ps() : SV_Target {
    return float4(factor, factor, factor, 1);
}
"#;

/// The most and least EV the menu offers and the variable is held to.
pub(crate) const MOST: f32 = 2.0;
pub(crate) const LEAST: f32 = -2.0;

/// The EV asked now (`MUD_EXPOSURE`, the menu); 0 for none, and while
/// HDR10 is shown (`crate::hdr`: PQ is not gamma-encoded light).
pub(crate) fn ev() -> f32 {
    if crate::hdr::active() {
        return 0.0;
    }
    let ev = crate::live::EXPOSURE.get();
    if ev.is_finite() { ev.clamp(LEAST, MOST) } else { 0.0 }
}

/// Whether `format` holds the light itself (floating point) rather than
/// display values.
fn linear(format: DXGI_FORMAT) -> bool {
    matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R11G11B10_FLOAT)
}

/// The factor a buffer of `format` is multiplied by for `ev`.
fn factor(ev: f32, format: DXGI_FORMAT) -> f32 {
    if linear(format) { ev.exp2() } else { (ev / 2.2).exp2() }
}

/// The blender's two ways: brighter (the buffer plus itself times the
/// constant) and darker (itself times the constant), for one format.
struct Pipes {
    format: DXGI_FORMAT,
    root: ID3D12RootSignature,
    brighter: ID3D12PipelineState,
    darker: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pipes {}

/// The pipes made, or why they could not be (said once, then the picture
/// is shown as it is).
static PIPES: Mutex<Option<Result<Pipes, ()>>> = Mutex::new(None);

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointer is
    // ours.
    unsafe {
        D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), s!("exposure"), None, None, entry, target, 0, 0, &mut code, None)?;
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn make(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Pipes> {
    let (vs, ps) = (compile(s!("vs"), s!("vs_5_1"))?, compile(s!("ps"), s!("ps_5_1"))?);
    // SAFETY: the blobs' own bytes, alive through the calls.
    unsafe {
        let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes(&vs))?;
        let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE { pShaderBytecode: b.GetBufferPointer(), BytecodeLength: b.GetBufferSize() };
        let pipe = |source: D3D12_BLEND, destination: D3D12_BLEND| {
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            let target = &mut desc.BlendState.RenderTarget[0];
            target.BlendEnable = true.into();
            target.SrcBlend = source;
            target.DestBlend = destination;
            target.BlendOp = D3D12_BLEND_OP_ADD;
            target.SrcBlendAlpha = D3D12_BLEND_ZERO;
            target.DestBlendAlpha = D3D12_BLEND_ONE;
            target.BlendOpAlpha = D3D12_BLEND_OP_ADD;
            target.LogicOp = D3D12_LOGIC_OP_NOOP;
            // The colour alone: the buffer's alpha is left as it is.
            target.RenderTargetWriteMask =
                (D3D12_COLOR_WRITE_ENABLE_RED.0 | D3D12_COLOR_WRITE_ENABLE_GREEN.0 | D3D12_COLOR_WRITE_ENABLE_BLUE.0) as u8;
            host.device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
        };
        Ok(Pipes {
            format,
            brighter: pipe(D3D12_BLEND_DEST_COLOR, D3D12_BLEND_ONE)?,
            darker: pipe(D3D12_BLEND_ZERO, D3D12_BLEND_SRC_COLOR)?,
            root,
        })
    }
}

/// The swap chain's buffer `back` (`size`, `format`) holds the picture and
/// is in the copy destination state: at an EV other than 0 it is multiplied
/// by the light's factor (module comment) and left in that state. The
/// caller checks [`ev`] first, so that at 0 the list is not touched.
pub(crate) fn record(host: &Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, (width, height): (u32, u32), format: DXGI_FORMAT) {
    let ev = ev();
    if ev == 0.0 || width == 0 || height == 0 {
        return;
    }
    let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(&*pipes, Some(Ok(p)) if p.format == format) && !matches!(&*pipes, Some(Err(()))) {
        *pipes = Some(make(host, format).map_err(|e| {
            tracing::warn!(error = %e, format = format.0, "exposure (MUD_EXPOSURE): not made; the picture is shown as it is");
        }));
        if pipes.as_ref().is_some_and(Result::is_ok) {
            tracing::info!(ev, format = format.0, factor = factor(ev, format), "exposure (MUD_EXPOSURE): the shown picture's light changed");
        }
    }
    let Some(Ok(p)) = pipes.as_ref() else {
        return;
    };
    let k = factor(ev, format);
    let (pipe, constant) = if k >= 1.0 { (&p.brighter, k - 1.0) } else { (&p.darker, k) };
    // SAFETY: an open list; the buffer is the swap chain's, held by the
    // caller for the list's life; the root signature's one constant.
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
        let rtv = host.rtv(Some(back), None);
        list.OMSetRenderTargets(1, Some(&rtv), false, None);
        list.SetGraphicsRootSignature(&p.root);
        list.SetPipelineState(pipe);
        list.SetGraphicsRoot32BitConstant(0, constant.to_bits(), 0);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        list.RSSetViewports(&[D3D12_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() }]);
        list.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }]);
        list.DrawInstanced(3, 1, 0, 0);
        list.ResourceBarrier(&[crate::host::transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_factor_is_the_light_times_two_to_the_ev() {
        // Display values: (2^(EV/2.2))^2.2 = 2^EV in light.
        let k = factor(1.0, DXGI_FORMAT_R8G8B8A8_UNORM);
        assert!((k.powf(2.2) - 2.0).abs() < 1e-5);
        assert_eq!(factor(-1.0, DXGI_FORMAT_R16G16B16A16_FLOAT), 0.5);
        assert_eq!(factor(0.0, DXGI_FORMAT_R10G10B10A2_UNORM), 1.0);
        // The brighter way's constant fits a display buffer's [0, 1] at +2.
        assert!(factor(MOST, DXGI_FORMAT_R10G10B10A2_UNORM) - 1.0 <= 1.0);
    }
}
