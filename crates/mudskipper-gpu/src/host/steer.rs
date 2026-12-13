//! The auto-steer's pass (`crate::steer`, `MUD_AUTO_STEER=1`): at a
//! present, the game's main depth target sampled by a compute pass on the
//! present's own list (one group, 4 rows of 32 points, into a 512-byte
//! buffer copied to one of four readback buffers), read back once the host
//! fence says the list has run, and handed to the steering. The depth target
//! is moved to a shader-read state for the pass and back to the state the
//! lists before the present left it in (as the present's copy does with the
//! picture). Nothing is made or recorded with the switch off.

use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

use super::{Host, HostList, transition};
use crate::steer::{COLUMNS, ROW_AT, ROWS, SAMPLES};

/// Readback buffers in turn: the card may run a present's list up to a few
/// frames after it is recorded.
const RING: usize = 4;
/// The samples' bytes, and a word after them: the sequence number of a
/// pass on a list of the game's ([`record_on`]), written last, which tells
/// the readback holds it (no fence value is known for such a list).
const BYTES: u64 = ((SAMPLES + 1) * 4) as u64;

/// The pass's source: one group of [`COLUMNS`] by [`ROWS`] threads, each
/// loading one point at its row's height ([`ROW_AT`]) and its column's
/// middle.
fn source() -> String {
    let rows: Vec<String> = ROW_AT.iter().map(|r| format!("{r:.4}")).collect();
    format!(
        r#"
#define RS "RootConstants(num32BitConstants=4, b0), DescriptorTable(SRV(t0), UAV(u0))"
cbuffer Size : register(b0) {{ uint width; uint height; uint sequence; uint unused1; }};
Texture2D<float> depth : register(t0);
RWByteAddressBuffer samples : register(u0);
static const float ROW_AT[{ROWS}] = {{ {} }};
[RootSignature(RS)]
[numthreads({COLUMNS}, {ROWS}, 1)]
void cs(uint3 id : SV_GroupThreadID) {{
    uint x = min((uint)(((float)id.x + 0.5) / {COLUMNS}.0 * (float)width), width - 1);
    uint y = min((uint)(ROW_AT[id.y] * (float)height), height - 1);
    float d = depth.Load(int3(x, y, 0));
    samples.Store((id.y * {COLUMNS} + id.x) * 4, asuint(d));
    DeviceMemoryBarrierWithGroupSync();
    if (id.x == 0 && id.y == 0) samples.Store({COLUMNS} * {ROWS} * 4, sequence);
}}
"#,
        rows.join(", ")
    )
}

/// A sample buffer recorded and not read yet: the host fence's value once
/// its list has run (`None`: not sent yet; 0: run already), and what it is of.
struct Pending {
    value: Option<u64>,
    size: (u32, u32),
    format: i32,
    /// Recorded on a list of the game's ([`record_on`]): the sequence
    /// number the readback holds once it has run.
    marker: Option<u32>,
}

struct Pass {
    root: ID3D12RootSignature,
    pipe: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    step: u32,
    out: ID3D12Resource,
    out_state: D3D12_RESOURCE_STATES,
    backs: Vec<(ID3D12Resource, *const f32)>,
    pending: [Option<Pending>; RING],
    next: usize,
    /// The slot recorded last, until [`sent`] gives its value.
    last: Option<usize>,
    /// The sequence numbers of [`record_on`]'s passes.
    sequence: u32,
}

// SAFETY: D3D12 objects are free-threaded; the mapped pointers are of the
// readback buffers this holds, read under the lock only.
unsafe impl Send for Pass {}

static PASS: Mutex<Option<Result<Pass, ()>>> = Mutex::new(None);

fn buffer(host: &Host, heap: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain object creation.
    unsafe {
        host.device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: BYTES,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            },
            state,
            None,
            &mut made,
        )?;
    }
    made.ok_or_else(windows::core::Error::empty)
}

fn make(host: &Host) -> windows::core::Result<Pass> {
    let text = source();
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the calls; the blobs' own
    // bytes are read while they live.
    unsafe {
        D3DCompile(text.as_ptr().cast(), text.len(), s!("steer"), None, None, s!("cs"), s!("cs_5_1"), 0, 0, &mut code, None)?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, bytes)?;
        let pipe: ID3D12PipelineState = host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
            ..Default::default()
        })?;
        let heap: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: (RING * 2) as u32,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?;
        let step = host.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let out = buffer(host, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON)?;
        let mut backs = Vec::with_capacity(RING);
        for _ in 0..RING {
            let back = buffer(host, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
            let mut at: *mut std::ffi::c_void = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at))?;
            backs.push((back, at.cast_const().cast::<f32>()));
        }
        Ok(Pass {
            root,
            pipe,
            heap,
            step,
            out,
            out_state: D3D12_RESOURCE_STATE_COMMON,
            backs,
            pending: Default::default(),
            next: 0,
            last: None,
            sequence: 0,
        })
    }
}

/// The format a shader reads a depth target of `format` through (its depth
/// plane); `None` for formats that are not depth.
fn readable(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    Some(match format {
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        _ => return None,
    })
}

impl Pass {
    /// The sample buffers whose lists have run, oldest first, handed to the
    /// steering.
    fn harvest(&mut self, host: &Host) {
        // SAFETY: a plain query of our fence.
        let done = unsafe { host.fence.GetCompletedValue() };
        for i in 0..RING {
            let k = (self.next + i) % RING;
            let ready = match &self.pending[k] {
                // SAFETY: the mapped readback buffer of this slot, BYTES long:
                // its last word, which the card writes after the samples.
                Some(Pending { marker: Some(m), .. }) => unsafe { self.backs[k].1.add(SAMPLES).cast::<u32>().read_volatile() == *m },
                Some(Pending { value: Some(v), .. }) => *v <= done,
                _ => false,
            };
            if !ready {
                continue;
            }
            let Some(p) = self.pending[k].take() else { continue };
            let mut raw = [0.0f32; SAMPLES];
            // SAFETY: the mapped readback buffer of this slot, BYTES long,
            // which the card wrote before the fence's value was reached.
            unsafe { std::ptr::copy_nonoverlapping(self.backs[k].1, raw.as_mut_ptr(), SAMPLES) };
            crate::steer::feed(&raw, p.size, p.format);
        }
    }
}

/// On the present's list `copy`, before it is closed (frame generation off):
/// the game's main depth target sampled for the steering, for a picture of
/// `picture`.
pub(super) fn record(host: &Host, copy: &HostList, picture: (u32, u32)) {
    if !crate::steer::on() {
        return;
    }
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    if pass.is_none() {
        *pass = Some(make(host).map_err(|e| tracing::warn!(error = %e, "auto-steer (MUD_AUTO_STEER): its pass was not made; no steering")));
    }
    let Some(Ok(p)) = pass.as_mut() else {
        return;
    };
    // (A list recorded before that never went to the card: its slot is let go.)
    if let Some(k) = p.last.take() {
        p.pending[k] = None;
    }
    p.harvest(host);
    let candidates: Vec<(usize, u32, (u32, u32))> = crate::steer::take_bound()
        .into_iter()
        .filter(|&(title, _)| crate::resource::is_resource(title as crate::object::This))
        .filter_map(|(title, binds)| {
            let made = crate::resource::made_copy(title as crate::object::This)?;
            // SAFETY: a plain query of a live resource.
            let desc = unsafe { made.texture.GetDesc() };
            (desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && desc.SampleDesc.Count == 1 && desc.DepthOrArraySize == 1)
                .then_some((title, binds, (desc.Width as u32, desc.Height)))
        })
        .collect();
    let Some(title) = crate::steer::main_depth(&candidates, picture) else {
        crate::steer::no_depth(candidates.len(), picture);
        return;
    };
    crate::steer::chose(title, candidates.iter().filter(|c| c.2 == picture).count());
    let Some(depth) = crate::resource::made_copy(title as crate::object::This) else {
        return;
    };
    // SAFETY: a plain query of a live resource.
    let desc = unsafe { depth.texture.GetDesc() };
    let Some(format) = readable(desc.Format) else {
        return;
    };
    let k = p.next;
    if p.pending[k].is_some() {
        crate::steer::no_room();
        return;
    }
    let size = (desc.Width as u32, desc.Height);
    let real = D3D12_RESOURCE_STATES(depth.state.load(Relaxed) as i32);
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let list = &copy.list;
    copy.keep(&depth.texture);
    // SAFETY: an open list; our heap, buffers and pipeline; the depth target
    // held by the list until it has run, in the state the lists before the
    // present leave it in, and left in it again.
    unsafe {
        let cpu = p.heap.GetCPUDescriptorHandleForHeapStart();
        let gpu = p.heap.GetGPUDescriptorHandleForHeapStart();
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i * p.step as usize };
        host.device.CreateShaderResourceView(
            &depth.texture,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                },
            }),
            at(k * 2),
        );
        host.device.CreateUnorderedAccessView(
            &p.out,
            None,
            Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: SAMPLES as u32,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            }),
            at(k * 2 + 1),
        );
        let mut before = Vec::with_capacity(2);
        let moved = real & read != read;
        if moved {
            before.push(transition(&depth.texture, real, read));
        }
        if p.out_state != D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            before.push(transition(&p.out, p.out_state, D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
        }
        if !before.is_empty() {
            list.ResourceBarrier(&before);
        }
        list.SetDescriptorHeaps(&[Some(p.heap.clone())]);
        list.SetComputeRootSignature(&p.root);
        list.SetPipelineState(&p.pipe);
        let constants = [size.0, size.1, 0, 0];
        list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
        list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + (k * 2) as u64 * u64::from(p.step) });
        list.Dispatch(1, 1, 1);
        let mut after = vec![transition(&p.out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)];
        if moved {
            after.push(transition(&depth.texture, read, real));
        }
        list.ResourceBarrier(&after);
        list.CopyBufferRegion(&p.backs[k].0, 0, &p.out, 0, BYTES);
        list.ResourceBarrier(&[transition(&p.out, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
    p.out_state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    p.pending[k] = Some(Pending { value: None, size, format: desc.Format.0, marker: None });
    p.last = Some(k);
    p.next = (k + 1) % RING;
}

/// With frame generation on (the presents on a queue of their own, where the
/// game's depth target may be in use by its next frame), on the game's own
/// `list` at frame generation's prepare pass: its depth `depth` (in `state`
/// there, and left in it) sampled for the steering. Its readback is told
/// ready by the sequence number it ends with, not a fence value.
pub(crate) fn record_on(host: &Host, list: &HostList, depth: &ID3D12Resource, state: D3D12_RESOURCE_STATES) {
    if !crate::steer::on() {
        return;
    }
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    if pass.is_none() {
        *pass = Some(make(host).map_err(|e| tracing::warn!(error = %e, "auto-steer (MUD_AUTO_STEER): its pass was not made; no steering")));
    }
    let Some(Ok(p)) = pass.as_mut() else {
        return;
    };
    p.harvest(host);
    // SAFETY: a plain query of a live resource.
    let desc = unsafe { depth.GetDesc() };
    let Some(format) = readable(desc.Format) else {
        return;
    };
    let k = p.next;
    if p.pending[k].is_some() {
        crate::steer::no_room();
        return;
    }
    p.sequence = p.sequence.wrapping_add(1).max(1);
    let sequence = p.sequence;
    let size = (desc.Width as u32, desc.Height);
    let read = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let l = &list.list;
    list.keep(depth);
    // SAFETY: an open list of the game's at its prepare pass; our heap,
    // buffers and pipeline; the depth target in `state` there, left in it.
    unsafe {
        let cpu = p.heap.GetCPUDescriptorHandleForHeapStart();
        let gpu = p.heap.GetGPUDescriptorHandleForHeapStart();
        let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + i * p.step as usize };
        host.device.CreateShaderResourceView(
            depth,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                },
            }),
            at(k * 2),
        );
        host.device.CreateUnorderedAccessView(
            &p.out,
            None,
            Some(&D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: SAMPLES as u32 + 1,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            }),
            at(k * 2 + 1),
        );
        let mut before = Vec::with_capacity(2);
        let moved = state & read != read;
        if moved {
            before.push(transition(depth, state, read));
        }
        if p.out_state != D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            before.push(transition(&p.out, p.out_state, D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
        }
        if !before.is_empty() {
            l.ResourceBarrier(&before);
        }
        l.SetDescriptorHeaps(&[Some(p.heap.clone())]);
        l.SetComputeRootSignature(&p.root);
        l.SetPipelineState(&p.pipe);
        let constants = [size.0, size.1, sequence, 0];
        l.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu.ptr + (k * 2) as u64 * u64::from(p.step) });
        l.Dispatch(1, 1, 1);
        let mut after = vec![transition(&p.out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)];
        if moved {
            after.push(transition(depth, read, state));
        }
        l.ResourceBarrier(&after);
        l.CopyBufferRegion(&p.backs[k].0, 0, &p.out, 0, BYTES);
        l.ResourceBarrier(&[transition(&p.out, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
    }
    p.out_state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    p.pending[k] = Some(Pending { value: None, size, format: desc.Format.0, marker: Some(sequence) });
    p.next = (k + 1) % RING;
}

/// The present's list went to the card: the host fence has `value` once it
/// has run (0: it has run already).
pub(super) fn sent(value: u64) {
    if !crate::steer::on() {
        return;
    }
    let mut pass = PASS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Ok(p)) = pass.as_mut()
        && let Some(k) = p.last.take()
        && let Some(pending) = p.pending[k].as_mut()
    {
        pending.value = Some(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_formats_read_through_their_depth_plane() {
        assert_eq!(readable(DXGI_FORMAT_D32_FLOAT), Some(DXGI_FORMAT_R32_FLOAT));
        assert_eq!(readable(DXGI_FORMAT_R32G8X24_TYPELESS), Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS));
        assert_eq!(readable(DXGI_FORMAT_D24_UNORM_S8_UINT), Some(DXGI_FORMAT_R24_UNORM_X8_TYPELESS));
        assert_eq!(readable(DXGI_FORMAT_R8G8B8A8_UNORM), None);
    }

    /// The pass compiles with the system's compiler, as it is made in the game.
    #[test]
    fn the_pass_compiles() {
        let text = source();
        let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
        // SAFETY: the source and names live through the call; the error
        // blob's own bytes are read while it lives.
        let made = unsafe {
            D3DCompile(text.as_ptr().cast(), text.len(), s!("steer"), None, None, s!("cs"), s!("cs_5_1"), 0, 0, &mut code, Some(&mut errors))
        };
        let said = errors
            .map(|e| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())).into_owned() })
            .unwrap_or_default();
        assert!(made.is_ok() && code.is_some(), "{said}");
    }

    #[test]
    fn the_pass_samples_every_row_and_column() {
        let s = source();
        assert!(s.contains(&format!("[numthreads({COLUMNS}, {ROWS}, 1)]")));
        assert!(s.contains("0.1500, 0.2500, 0.3200, 0.3900, 0.4600, 0.5300, 0.6000, 0.6700"), "{s}");
    }
}
