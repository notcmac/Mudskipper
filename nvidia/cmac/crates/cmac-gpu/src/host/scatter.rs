//! `CMAC_HEAP_SCATTER`: the fed graphics heap's many small copies ahead of a
//! graphics submission are made by one compute shader, in a list that is the
//! first of the submission's own call, instead of a `CopyBufferRegion` each on
//! the copy queue.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later), v0.9.0, 16e2d10 and 27b881a
//! and the scatter of 0.7.7 they change, `crates/larp-gpu/src/host.rs`
//! (`HeapScatter`, `heap_scatter_send`), 2026-12-22. Off unless `1` (`on`,
//! `true`, `yes`): vodka had it on for a day and took it back after comparing
//! runs. With it the feed bridges no gap between small writes and keeps writes
//! over 255 bytes out of its scratch, as there (`crate::heapfeed`).
//!
//! Ours: the list is held with the submission's other uploads
//! ([`super::prelude`]) in front of the call, so it needs `CMAC_FOLD_SENDS`
//! and `CMAC_OPT_COPY_BATCH`, both on; the copy queue goes behind it by the
//! same mark. A drain it cannot take (under eight copies, bytes past 4 GB, no
//! memory for its entries) goes the way it went before.

use super::*;

/// `CMAC_HEAP_SCATTER`, unless the shader could not be made ([`prewarm`]).
pub(crate) fn on() -> bool {
    wanted() && !matches!(SCATTER.get(), Some(None))
}

fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = requested(std::env::var("CMAC_HEAP_SCATTER").ok().as_deref());
        if on {
            tracing::info!("the fed graphics heap's small copies are made by a shader in the submission's own call (CMAC_HEAP_SCATTER)");
        }
        on
    })
}

fn requested(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// Makes the shader's pipeline before the title's code starts, so that none is
/// made in play. Nothing with the switch off.
pub(crate) fn prewarm(host: &Host) {
    if wanted() {
        let _ = SCATTER.get_or_init(|| Scatter::init(host));
    }
}

/// Copies one entry a group: `len_dw` dwords from `src_off` of the source to
/// `dst_off` of the heap.
const HLSL: &str = r#"
cbuffer Params : register(b0) {
    uint base_entry;
    uint entry_count;
};
ByteAddressBuffer entries : register(t0);
ByteAddressBuffer src : register(t1);
RWByteAddressBuffer dst : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 gid : SV_GroupID, uint gtid : SV_GroupIndex) {
    uint idx = base_entry + gid.x;
    if (idx >= entry_count) return;
    uint3 e = entries.Load3(idx * 16);
    uint src_off = e.x;
    uint dst_off = e.y;
    uint len_dw  = e.z;
    for (uint i = gtid; i < len_dw; i += 64) {
        uint off = i << 2;
        dst.Store(dst_off + off, src.Load(src_off + off));
    }
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    src_off: u32,
    dst_off: u32,
    len_dw: u32,
    _pad: u32,
}

/// The most entries the shader's 32-bit offsets reach (`idx * 16`).
const MAX_ENTRIES: usize = (u32::MAX as usize) / std::mem::size_of::<Entry>();

/// The most bytes one entry copies.
const ENTRY_BYTES: u64 = 16 * 1024;

/// The fewest copies worth a pass of their own.
const FEWEST: usize = 8;

/// Whether the shader's 32-bit offsets reach a copy of `len` bytes from
/// `offset` to `at`.
fn reaches(at: u64, offset: u64, len: u64) -> bool {
    at.saturating_add(len) <= u64::from(u32::MAX) && offset.saturating_add(len) <= u64::from(u32::MAX)
}

/// The entries of one source buffer.
#[derive(Default)]
struct Group {
    /// A copy that reads the source.
    copy: usize,
    entries: Vec<Entry>,
}

/// A drain's surviving bytes, split into what the shader copies, by source,
/// and what is not on whole dwords, which `CopyBufferRegion` copies. A span is
/// one or the other whole, so that no store touches a neighbour's byte.
#[derive(Default)]
struct Parts {
    by_source: FastMap<usize, usize>,
    groups: Vec<Group>,
    /// (copy, destination offset, source offset, bytes)
    unaligned: Vec<(usize, u64, u64, u64)>,
}

impl Parts {
    fn push(&mut self, source: usize, copy: usize, at: u64, offset: u64, len: u64) {
        if (at | offset | len) & 3 != 0 {
            self.unaligned.push((copy, at, offset, len));
            return;
        }
        let groups = &mut self.groups;
        let group = *self.by_source.entry(source).or_insert_with(|| {
            groups.push(Group { copy, entries: Vec::new() });
            groups.len() - 1
        });
        let entries = &mut self.groups[group].entries;
        let mut done = 0;
        while done < len {
            let chunk = (len - done).min(ENTRY_BYTES);
            entries.push(Entry {
                src_off: (offset + done) as u32,
                dst_off: (at + done) as u32,
                len_dw: (chunk / 4) as u32,
                _pad: 0,
            });
            done += chunk;
        }
    }

    fn entries(&self) -> usize {
        self.groups.iter().map(|g| g.entries.len()).sum()
    }
}

/// Upload memory for one submission's entries.
struct EntryBuffer {
    until: u64,
    buffer: ID3D12Resource,
    gpu: u64,
    data: usize,
    bytes: u64,
}

/// How many entry buffers are kept; past it a finished one that is too small
/// is let go for the larger one made.
const KEPT: usize = 8;

struct Scatter {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    buffers: Mutex<Vec<EntryBuffer>>,
}

static SCATTER: OnceLock<Option<Scatter>> = OnceLock::new();

impl Scatter {
    fn init(host: &Host) -> Option<Self> {
        let made = (|| -> windows::core::Result<Self> {
            let bytes = compile(HLSL, windows::core::s!("main"), windows::core::s!("cs_5_1"))?;
            let root = root_signature_from_params(
                &host.device,
                &[
                    root_param_constants(0, 2),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
                    root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
                ],
            )?;
            // SAFETY: the compiled bytes and the root signature live through the call.
            let pso = unsafe {
                host.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                    ..Default::default()
                })?
            };
            Ok(Self { root, pso, buffers: Mutex::new(Vec::new()) })
        })();
        match made {
            Ok(scatter) => Some(scatter),
            Err(e) => {
                tracing::warn!(error = %e, "CMAC_HEAP_SCATTER: the shader could not be made; the copies stay on the copy queue");
                None
            }
        }
    }

    /// `bytes` of upload memory for submission `number`'s entries.
    fn entries(&self, host: &Host, number: u64, bytes: u64) -> Option<(u64, *mut u8)> {
        let finished = FINISHED.load(Ordering::Acquire);
        let mut buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(buffer) = buffers.iter_mut().find(|b| b.until <= finished && b.bytes >= bytes) {
            buffer.until = number;
            return Some((buffer.gpu, buffer.data as *mut u8));
        }
        let old = if buffers.len() >= KEPT {
            buffers.iter().position(|b| b.until <= finished).map(|i| buffers.swap_remove(i))
        } else {
            None
        };
        drop(buffers);
        if let Some(old) = old {
            // Let go off this thread, with what this submission retires.
            retire(old.buffer);
        }
        let bytes = bytes.max(256 << 10).next_multiple_of(256 << 10);
        let (buffer, data) = host.upload_buffer(Pool::Upload, bytes)?;
        name(&buffer, || "entries of the fed heap's scatter".to_owned());
        // SAFETY: a live buffer.
        let gpu = unsafe { buffer.GetGPUVirtualAddress() };
        let made = EntryBuffer { until: number, buffer, gpu, data: data as usize, bytes };
        self.buffers.lock().unwrap_or_else(|e| e.into_inner()).push(made);
        Some((gpu, data))
    }
}

impl Host {
    /// Of one drain of uploads for submission `number`, the fed heap's copies
    /// are made by the shader ahead of its lists in its own call, where they
    /// can be; the other copies, or all of them, are given back in order. The
    /// caller keeps every buffer until the submission has finished. Under the
    /// submission lock.
    pub(super) fn heap_scatter_ahead<'a>(&self, number: u64, copies: Vec<CopyRef<'a>>) -> Vec<CopyRef<'a>> {
        if !on() || !crate::foldsends::holding() {
            return copies;
        }
        let (heap, rest): (Vec<_>, Vec<_>) = copies.into_iter().partition(|c| matches!(c.class, CopyClass::Heap));
        if self.heap_scatter(number, &heap) {
            return rest;
        }
        // As they came: the heap's last (`Host::small_and_heap_send`).
        let mut copies = rest;
        copies.extend(heap);
        copies
    }

    fn heap_scatter(&self, number: u64, copies: &[CopyRef<'_>]) -> bool {
        if copies.len() < FEWEST {
            return false;
        }
        let to = copies[0].to;
        if !copies.iter().all(|c| c.to == to && reaches(c.at, c.offset, c.len)) {
            return false;
        }
        let Some(scatter) = SCATTER.get().and_then(Option::as_ref) else {
            return false;
        };
        let _zone = cmac_tracy::zone!("heap scatter upload");
        let upload = |i: usize| copy_upload(&copies[i]);
        let plan = copy_stream::plan(copies.len(), upload);
        if plan.is_empty() {
            return true;
        }
        let mut parts = Parts::default();
        let mut counts = [0u64; 2];
        plan.emit(upload, |i, at, offset, len| {
            parts.push(copies[i].from.as_raw() as usize, i, at, offset, len);
            counts[0] += 1;
            counts[1] += len;
        });
        let entries = parts.entries();
        if entries > MAX_ENTRIES {
            return false;
        }
        let memory = if entries == 0 {
            None
        } else {
            let bytes = (entries * std::mem::size_of::<Entry>()) as u64;
            let Some(memory) = scatter.entries(self, number, bytes) else {
                return false;
            };
            Some(memory)
        };
        self.behind_copies(crate::queues::GRAPHICS);
        let Some((lease, list)) = self.small_list() else {
            fail(format_args!("no host list for the fed heap's scatter"));
        };
        crate::cardzones::layer(&list, true, "layer: heap scatter upload");
        // SAFETY: an open list of ours. The caller keeps the sources and the
        // heap, and `scatter` the entries, until submission `number` has
        // finished; the entry memory holds `entries` of them, and the plan's
        // ranges write no byte twice.
        unsafe {
            let mut state = D3D12_RESOURCE_STATE_COMMON;
            if let Some((gpu, data)) = memory {
                list.ResourceBarrier(&[transition(to, state, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
                list.SetComputeRootSignature(&scatter.root);
                list.SetPipelineState(&scatter.pso);
                list.SetComputeRootShaderResourceView(1, gpu);
                list.SetComputeRootUnorderedAccessView(3, to.GetGPUVirtualAddress());
                let mut first = 0usize;
                for group in &parts.groups {
                    let n = group.entries.len();
                    std::ptr::copy_nonoverlapping(group.entries.as_ptr(), data.cast::<Entry>().add(first), n);
                    list.SetComputeRootShaderResourceView(2, copies[group.copy].from.GetGPUVirtualAddress());
                    let end = first + n;
                    while first < end {
                        // (Within 32 bits: at most `MAX_ENTRIES`.)
                        let groups = (end - first).min(65_535);
                        let constants = [first as u32, end as u32];
                        list.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
                        list.Dispatch(groups as u32, 1, 1);
                        first += groups;
                    }
                }
            }
            if !parts.unaligned.is_empty() {
                list.ResourceBarrier(&[transition(to, state, D3D12_RESOURCE_STATE_COPY_DEST)]);
                state = D3D12_RESOURCE_STATE_COPY_DEST;
                for &(i, at, offset, len) in &parts.unaligned {
                    list.CopyBufferRegion(to, at, copies[i].from, offset, len);
                }
            }
            list.ResourceBarrier(&[transition(to, state, D3D12_RESOURCE_STATE_COMMON), prelude::alias_barrier(to)]);
        }
        self.hold_uploads(number, (lease, list));
        COPY_COUNTS[2 * CopyClass::Heap as usize].fetch_add(counts[0], Ordering::Relaxed);
        COPY_COUNTS[2 * CopyClass::Heap as usize + 1].fetch_add(counts[1], Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_asked_for() {
        for value in [None, Some("0"), Some(" OFF "), Some("False"), Some("no"), Some("unknown")] {
            assert!(!requested(value), "{value:?}");
        }
        for value in ["1", " ON ", "True", "yes"] {
            assert!(requested(Some(value)), "{value}");
        }
    }

    #[test]
    fn only_what_32_bit_offsets_reach_goes_to_the_shader() {
        let max = u64::from(u32::MAX);
        assert!(reaches(max - 3, 1, 3) && !reaches(max - 2, 1, 3));
        assert!(reaches(0, max - 3, 3) && !reaches(0, max - 2, 3));
        assert!(!reaches(0, u64::MAX, 3) && !reaches(u64::MAX, 0, 3));
        assert!((MAX_ENTRIES as u64) * 16 <= max && (MAX_ENTRIES as u64 + 2) * 16 > max);
    }

    #[test]
    fn a_drain_is_split_into_dwords_and_the_rest_with_no_byte_twice() {
        // Source, destination offset, source offset and length: a large span,
        // sources that come again, and a late write inside a dword.
        let spans = [
            (7usize, 0u64, 4u64, 16_392u64),
            (8, 16_396, 0, 12),
            (7, 16_412, 32, 8),
            (8, 16_421, 16, 1),
            (7, 16_424, 21, 2),
            (9, 16_427, 3, 3),
            (9, 16_400, 6, 1),
            (8, 16_432, 5, 4),
        ];
        let upload = |i: usize| {
            let (from, at, offset, len) = spans[i];
            copy_stream::Upload { to: 1, from, at, offset, len, class: CopyClass::Heap as usize }
        };
        let mut expected = vec![None; 16_436];
        for (source, at, offset, len) in spans {
            for i in 0..len {
                expected[(at + i) as usize] = Some((source, offset + i));
            }
        }
        let mut parts = Parts::default();
        copy_stream::plan(spans.len(), upload).emit(upload, |i, at, offset, len| parts.push(spans[i].0, i, at, offset, len));
        let mut actual = vec![None; expected.len()];
        let mut put = |i: usize, at: u64, offset: u64, len: u64| {
            for k in 0..len {
                assert!(actual[(at + k) as usize].replace((spans[i].0, offset + k)).is_none(), "a byte written twice");
            }
        };
        assert_eq!(parts.groups.len(), 2);
        for group in &parts.groups {
            for e in &group.entries {
                assert_eq!((e.src_off | e.dst_off) & 3, 0);
                assert!((1..=4096).contains(&e.len_dw));
                put(group.copy, e.dst_off.into(), e.src_off.into(), u64::from(e.len_dw) * 4);
            }
        }
        for &(i, at, offset, len) in &parts.unaligned {
            assert_ne!((at | offset | len) & 3, 0);
            put(i, at, offset, len);
        }
        assert_eq!(actual, expected);
    }
}
