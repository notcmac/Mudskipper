//! GPU detiling of addressable, non-XOR streamed block-compressed mips.
//!
//! From vodka (skuza-oss/vodka, GPL-3.0-or-later) 682ed12, v0.6.0 wave 6B,
//! its port of LarpCity's pull request #5479 (larpcity/larp, GPL-3.0-or-later,
//! `CMAC_GPU_DETILE`), with the bounded scratch pool of vodka 88d765f (at most
//! two 8 MiB arenas; a piece that finds no room is detiled on the CPU as
//! before). Ported 2026-12-11 (round 6): only the switch's reading is this
//! tree's (`enabled`); `crate::mips::detile` and `Host::mips_send` use it.

use cmac_formats::texture::{Dimension, Layout, Swizzle};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use windows::core::s;
use windows::Win32::Graphics::Direct3D12::*;

use crate::hostmem::Pool;

// Rev 7, 2026-12-15: one transition cycle for adjacent independent mips.
pub(crate) mod batch;
// Rev 6, 2026-12-15: bounded one-use inputs for fence-retired ranges.
mod input;
// Rev 5 streamed mip bursts, 2026-12-15. Trace both policies equally.
mod pressure;
mod ranges;
// What became of each piece, counted in every build, for the session
// watch's line a minute (2026-12-22).
pub(crate) mod tally;
pub(crate) use pressure::present;

const SHADER: &str = r#"
cbuffer Params : register(b0) {
    uint width, height, row_pitch, bpe;
    uint block_w_log2, block_h_log2, blocks_per_row, block_bytes;
    uint x0, x1, x2, x3, x4, x5, x6, x7;
    uint y0, y1, y2, y3, y4, y5, y6, y7;
};
ByteAddressBuffer tiled : register(t0);
RWByteAddressBuffer out_bytes : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint x = id.x, y = id.y;
    if (x >= width || y >= height) return;
    uint src = (((y >> block_h_log2) * blocks_per_row) + (x >> block_w_log2)) * block_bytes;
    src |= ((x & 1) != 0 ? x0 : 0) | ((x & 2) != 0 ? x1 : 0);
    src |= ((x & 4) != 0 ? x2 : 0) | ((x & 8) != 0 ? x3 : 0);
    src |= ((x & 16) != 0 ? x4 : 0) | ((x & 32) != 0 ? x5 : 0);
    src |= ((x & 64) != 0 ? x6 : 0) | ((x & 128) != 0 ? x7 : 0);
    src |= ((y & 1) != 0 ? y0 : 0) | ((y & 2) != 0 ? y1 : 0);
    src |= ((y & 4) != 0 ? y2 : 0) | ((y & 8) != 0 ? y3 : 0);
    src |= ((y & 16) != 0 ? y4 : 0) | ((y & 32) != 0 ? y5 : 0);
    src |= ((y & 64) != 0 ? y6 : 0) | ((y & 128) != 0 ? y7 : 0);
    uint dst = y * row_pitch + x * bpe;
    if (bpe == 8) out_bytes.Store2(dst, tiled.Load2(src));
    else out_bytes.Store4(dst, tiled.Load4(src));
}
"#;

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

/// A scratch range is reused only after every command holding it finishes.
const SCRATCH_BYTES: u64 = 8 * 1024 * 1024;
struct Scratch<T> {
    buffer: T,
    // 2026-12-15: lazy, allocated only for paired-input trials.
    input: input::Input,
    used: AtomicU64,
    // 2026-12-15: order reuse by last reservation. Only the Arc count
    // permits a reset. A frame number is never proof of GPU completion.
    frame: AtomicU64,
}
// A burst of high-detail textures used to allocate an unlimited number of
// default-heap buffers on storage workers, then release them on the next
// burst. Driver work there can block command recording for hundreds of ms.
// Keep a small reusable pool. Overflow is detiled on the requesting CPU
// worker, which already has the complete source data.
const SCRATCH_ARENAS: usize = 2;

struct ScratchPool<T> {
    arenas: Vec<Arc<Scratch<T>>>,
    // 2026-12-15: one index for each existing resource, empty in control runs.
    ranges: [ranges::Live; SCRATCH_ARENAS],
    creating: bool,
}

impl<T> ScratchPool<T> {
    const fn new() -> Self {
        Self {
            arenas: Vec::new(),
            ranges: [const { ranges::Live::new() }; SCRATCH_ARENAS],
            creating: false,
        }
    }
}

static SCRATCH: Mutex<ScratchPool<ID3D12Resource>> = Mutex::new(ScratchPool::new());

/// 2026-12-15: every command keeps its arena and, in Rev 5, its own span.
/// The submission must retain all spans even when they share one resource.
type Hold<T> = (Arc<Scratch<T>>, Option<ranges::Lease>);

/// 2026-12-15: preserve the old trial orders and opt in to individual
/// range retirement only for the Rev 5 streaming test.
fn scratch_order() -> Order {
    // 2026-12-15: keep both competing policies at exactly two 8 MiB buffers.
    static ORDER: OnceLock<Order> = OnceLock::new();
    *ORDER.get_or_init(|| {
        let value = std::env::var("CMAC_DETILE_DRAIN").unwrap_or_default();
        // p15-a3: `CMAC_AMD_DETILE_GROUP` (AMD only, off by default) takes the per-range
        // leases the grouped recorder needs, without the rest of `CMAC_REV5` (2026-12-26).
        let ranged = crate::rev5::stream() || crate::amd_speed::mips::detile_group::on();
        let order = if ranged { Order::Ranges } else { Order::parse(&value) };
        tracing::info!(?order, "texture scratch reuse order (two 8 MiB buffers)");
        order
    })
}

/// 2026-12-15: retain the rejected footprint for CPU fallback measurements.
fn output_buffer(
    bytes: u64,
    miss: &mut Option<pressure::Miss>,
    make: impl FnOnce(u64) -> Option<ID3D12Resource>,
) -> Option<(ID3D12Resource, u64, Hold<ID3D12Resource>)> {
    let order = scratch_order();
    let frame = if order == Order::First { 0 } else { crate::frame::current() };
    reserve_impl(&SCRATCH, bytes, frame, order, miss, make)
}

// 2026-12-15: Frame follows vodka 8ae22b0 (GPL-3.0-or-later) at the
// existing size. Drain lets the oldest busy buffer retire when the other
// can fit the request, without forcing a CPU fallback at half capacity.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Order { First, Frame, Drain, Fit, Ranges }

impl Order {
    fn parse(value: &str) -> Self {
        match value.trim() {
            "frame" => Self::Frame,
            "1" | "drain" => Self::Drain,
            "fit" => Self::Fit,
            _ => Self::First,
        }
    }
}

#[cfg(test)]
fn output_buffer_in<T: Clone>(
    scratch: &Mutex<ScratchPool<T>>,
    bytes: u64,
    make: impl FnOnce(u64) -> Option<T>,
) -> Option<(T, u64, Arc<Scratch<T>>)> {
    reserve(scratch, bytes, 0, Order::First, make)
}

/// 2026-12-15: legacy test helper keeps the whole-arena assertions intact.
#[cfg(test)]
fn reserve<T: Clone>(
    scratch: &Mutex<ScratchPool<T>>,
    bytes: u64,
    frame: u64,
    order: Order,
    make: impl FnOnce(u64) -> Option<T>,
) -> Option<(T, u64, Arc<Scratch<T>>)> {
    assert_ne!(order, Order::Ranges);
    reserve_impl(scratch, bytes, frame, order, &mut None, make)
        .map(|(buffer, at, (hold, _))| (buffer, at, hold))
}

/// 2026-12-15: adapted from Kovak 9bc3709 (GPL-3.0-or-later), release the admission
/// flag even if the driver callback unwinds while the pool lock is dropped.
struct Creation<'a, T>(Option<&'a Mutex<ScratchPool<T>>>);

impl<T> Drop for Creation<'_, T> {
    fn drop(&mut self) {
        if let Some(pool) = self.0 {
            pool.lock().unwrap_or_else(|e| e.into_inner()).creating = false;
        }
    }
}

/// 2026-12-15: use disjoint tails or a completely retired gap. A failed
/// or concurrent allocation stays on the original CPU fallback path.
fn reserve_impl<T: Clone>(
    scratch: &Mutex<ScratchPool<T>>,
    bytes: u64,
    frame: u64,
    order: Order,
    miss: &mut Option<pressure::Miss>,
    make: impl FnOnce(u64) -> Option<T>,
) -> Option<(T, u64, Hold<T>)> {
    use crate::rev3::{add, Metric::*};
    if bytes == 0 || bytes > SCRATCH_BYTES {
        add(Oversize, 1);
        // (Why a piece is declined, counted in every build: 2026-12-22.)
        tally::add(tally::Count::Oversize, 1);
        if crate::rev5::trace() {
            let pool = scratch.lock().unwrap_or_else(|e| e.into_inner());
            *miss = Some(pressure::Miss::capture(&pool, order, bytes, "oversize"));
        }
        return None;
    }
    let len = bytes.next_multiple_of(512);
    let mut pool = scratch.lock().unwrap_or_else(|e| e.into_inner());
    let can_grow = !pool.creating && pool.arenas.len() < SCRATCH_ARENAS;
    let mut best = None;
    let mut rank = (0u8, 0u64);
    for i in 0..pool.arenas.len() {
        // 2026-12-15: preserve the largest contiguous space across both
        // resources. A hole can precede a still-live, unrelated upload.
        if order == Order::Ranges {
            if let Some((at, gap)) = pool.ranges[i].best(len) {
                let score = (1, SCRATCH_BYTES - gap);
                if score > rank {
                    best = Some((i, at));
                    rank = score;
                }
            }
            continue;
        }
        let arena = &pool.arenas[i];
        let idle = Arc::strong_count(arena) == 1;
        let at = if idle { 0 } else { arena.used.load(Ordering::Relaxed) };
        if at + len > SCRATCH_BYTES {
            continue;
        }
        if order == Order::First {
            best = Some((i, at));
            break;
        }
        let last = arena.frame.load(Ordering::Relaxed);
        let score = if idle {
            (2, 0)
        } else if last == frame {
            // 2026-12-15: pack the fuller live tail first within one frame. Preserve
            // a contiguous range in the other buffer for a larger incoming mip.
            (3, if order == Order::Fit { at } else { 0 })
        } else if order == Order::Frame {
            if can_grow || at >= SCRATCH_BYTES / 2 {
                continue;
            }
            (1, 0)
        } else {
            (1, last)
        };
        if score > rank {
            best = Some((i, at));
            rank = score;
        }
    }
    if let Some((i, at)) = best {
        // 2026-12-15: track each disjoint range through the same submission
        // lifetime as the underlying resource. No frame-based reclamation.
        let span = (order == Order::Ranges).then(|| pool.ranges[i].claim(at, len));
        let arena = &pool.arenas[i];
        arena.used.store(at + len, Ordering::Relaxed);
        if order != Order::First {
            arena.frame.store(frame, Ordering::Relaxed);
        }
        add(Reused, 1);
        return Some((arena.buffer.clone(), at, (arena.clone(), span)));
    }
    if !can_grow {
        add(if pool.creating { Allocating } else { Busy }, 1);
        tally::add(if pool.creating { tally::Count::Creating } else { tally::Count::Busy }, 1);
        if crate::rev5::trace() {
            let reason = if pool.creating { "creating" } else { "busy" };
            *miss = Some(pressure::Miss::capture(&pool, order, bytes, reason));
        }
        return None;
    }
    pool.creating = true;
    drop(pool);
    // Kovak 9bc3709, 2026-12-15: no driver callback inside the allocator lock.
    let mut creation = Creation(Some(scratch));
    let buffer = make(SCRATCH_BYTES);
    let mut pool = scratch.lock().unwrap_or_else(|e| e.into_inner());
    pool.creating = false;
    creation.0 = None;
    let Some(buffer) = buffer else {
        add(AllocationFailed, 1);
        tally::add(tally::Count::NoScratch, 1);
        if crate::rev5::trace() {
            *miss = Some(pressure::Miss::capture(&pool, order, bytes, "allocation"));
        }
        return None;
    };
    let arena = Arc::new(Scratch {
        buffer,
        input: input::Input::default(),
        used: AtomicU64::new(len),
        frame: AtomicU64::new(frame),
    });
    // 2026-12-15: the first range in a new resource needs its own hold too.
    let i = pool.arenas.len();
    let span = (order == Order::Ranges).then(|| pool.ranges[i].claim(0, len));
    pool.arenas.push(arena.clone());
    Some((arena.buffer.clone(), 0, (arena, span)))
}

fn pass() -> Option<&'static Pass> {
    PASS.get_or_init(|| {
        let made = make_pass();
        if let Err(e) = &made {
            tracing::warn!(error = %e, "GPU mip detile unavailable; using CPU detile");
        }
        made.ok()
    })
    .as_ref()
}

/// Whether the pass was made (none is made here): for the speed plan's CPU detile reasons
/// (`crate::amd_speed::mips::declined`, p15-a1).
pub(crate) fn pass_made() -> bool {
    PASS.get().is_some_and(Option::is_some)
}

fn make_pass() -> windows::core::Result<Pass> {
    let host = crate::host::host().ok_or_else(windows::core::Error::empty)?;
    make_pass_for(&host.device)
}

fn make_pass_for(device: &ID3D12Device) -> windows::core::Result<Pass> {
    let params = [
        crate::host::root_param_constants(0, 24),
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
    ];
    let root = crate::host::root_signature_from_params(device, &params)?;
    // SAFETY: the descriptions and compiled bytes live through their calls.
    unsafe {
        let code = crate::host::compile(SHADER, s!("main"), s!("cs_5_1"))?;
        let pipeline = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        })?;
        Ok(Pass { root, pipeline })
    }
}

/// Whether GPU detiling is on: `CMAC_GPU_DETILE=0` (or `off`) is the
/// kill-switch and keeps every mip on the CPU detile path. Read once; the
/// switch is runtime-only and never enters a shader-cache key (the shader
/// here is an internal FXC `cs_5_1` helper, not a title pipeline).
/// (2026-12-11: vodka's `crate::enabled_by_default` is not in this tree; the
/// same reading here, unset or any other value on, said once in the log.)
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = switch_on(std::env::var("CMAC_GPU_DETILE").ok().as_deref());
        tracing::info!(on, "mips: GPU detiling of streamed block-compressed levels (CMAC_GPU_DETILE; on unless 0 or off)");
        // (2026-12-22: the input path too: fence-retired ranges on native NVIDIA only, else the
        // shared upload ring, `detile_gpu::input`.)
        let input = if !on {
            "off (CPU detile)"
        } else if !crate::host::on_wine() && crate::host::host_if_initialized().is_some_and(|h| h.is_discrete_nvidia()) {
            "on, retired-range input"
        } else {
            "on, shared upload ring input"
        };
        crate::blackbox::note_memory_path("gpu_detile", input);
        on
    })
}

/// [`enabled`]'s reading of a value: `0` or `off` (any case, padded) is off,
/// anything else or nothing on, as vodka's `enabled_by_default` (2026-12-11).
fn switch_on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        v == "0" || v.eq_ignore_ascii_case("off")
    })
}

/// p15-a3 (2026-12-26): whether the card's pieces are grouped on their own, without the
/// trial bundles: `CMAC_AMD_DETILE_GROUP` on an AMD card and the scratch order by ranges.
/// `Host::mips_send` asks it for its grouped flag and for retiring each piece's range with its
/// submission (both lines together: `research/speed-plan/exec/hooks/mips.md`). Off this is one
/// cached read and the scratch order is not asked.
// (Called by the host.rs hook once the registry applies it.)
#[allow(dead_code)]
pub(crate) fn grouping_alone() -> bool {
    crate::amd_speed::mips::detile_group::on() && scratch_order() == Order::Ranges
}

/// The source upload and scratch output must live until the mip send finishes.
#[derive(Clone)]
pub(crate) struct Prepared {
    pub raw: ID3D12Resource,
    pub raw_at: u64,
    pub output: ID3D12Resource,
    output_at: u64,
    // 2026-12-15: keep this exact span until all copies and uploads retire.
    _scratch: Hold<ID3D12Resource>,
    pub footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    params: [u32; 24],
}

impl Prepared {
    /// 2026-12-15: the host clones this for every queued span before
    /// dropping the preparation. Whole-buffer transitions stay unchanged.
    pub(crate) fn scratch_hold(&self) -> impl Send + 'static {
        self._scratch.clone()
    }
}

// SAFETY: D3D12 resources are free-threaded; the source mapping is copied before publication.
unsafe impl Send for Prepared {}

/// 2026-12-15: only eligible GPU pieces that actually reach allocation
/// produce fallback measurements. CPU-only levels remain separate.
pub(crate) fn prepare(
    layout: &Layout,
    mip: u32,
    source: &[u8],
    mut footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    output_bytes: u64,
    miss: &mut Option<pressure::Miss>,
) -> Option<Prepared> {
    if !enabled() || !supports(layout, mip) || pass().is_none() || source.len() > u32::MAX as usize {
        return None;
    }
    let host = crate::host::host()?;
    let params = parameters(layout, mip, footprint.Footprint.RowPitch)?;
    // From vodka (skuza-oss/vodka, GPL-3.0-or-later) 8ae22b0, v0.7.3, its
    // `prepare`: the shader's stores are checked against the footprint that
    // is reserved here and copied later, before any scratch is taken. The
    // port of 2026-12-11 was of 682ed12, which had no such check; the grouped
    // recorder has its own (`batch::fits`), a piece recorded alone had none.
    // A piece it declines is detiled by the CPU as before (2026-12-22).
    if !stores_fit(&params, output_bytes) {
        tally::add(tally::Count::Bounds, 1);
        return None;
    }
    let (output, output_at, scratch) =
        output_buffer(output_bytes, miss, |size| host.uav_buffer(Pool::Streamed, size))?;
    // Rev 6, 2026-12-15: use an immutable input at the output lease's
    // offset if possible. Padded inputs may exceed the lease, and every
    // miss still gets the original queue before falling back to CPU work.
    let paired = if crate::rev5::streaming() {
        input::write(host, &scratch, source)
    } else {
        None
    };
    let staged = paired.or_else(|| {
        let (raw, raw_at, data) = crate::texevents::upload_memory(source.len() as u64)?;
        // SAFETY: upload_memory maps at least source.len() writable bytes at data.
        unsafe { std::ptr::copy_nonoverlapping(source.as_ptr(), data, source.len()) };
        Some((raw, raw_at, input::Kind::Shared))
    });
    let Some((raw, raw_at, kind)) = staged else {
        crate::rev3::add(crate::rev3::Metric::AllocationFailed, 1);
        tally::add(tally::Count::NoUpload, 1);
        if crate::rev5::trace() {
            let pool = SCRATCH.lock().unwrap_or_else(|e| e.into_inner());
            *miss = Some(pressure::Miss::capture(&pool, scratch_order(), output_bytes, "upload"));
        }
        return None;
    };
    // 2026-12-15: input bytes can differ from output footprint and padding.
    if crate::rev5::trace() {
        let hole = scratch.1.as_ref().is_some_and(|span| span.hole);
        pressure::prepared(source.len() as u64, output_bytes, hole, kind);
    }
    crate::rev3::add(crate::rev3::Metric::Dispatch, 1);
    crate::rev3::add(crate::rev3::Metric::UploadBytes, source.len() as u64);
    // (The caller counts the piece as uploaded from here: 2026-12-22.)
    tally::add(tally::Count::Prepared, 1);
    footprint.Offset = output_at;
    Some(Prepared {
        raw,
        raw_at,
        output,
        output_at,
        _scratch: scratch,
        footprint,
        params,
    })
}

/// Whether every store of the shader for `params` ([`parameters`]: the
/// level's width and height in blocks, the footprint's row pitch, a block's
/// bytes) lies inside the `output_bytes` reserved for the piece. The last row
/// may omit the padding after it, so the count is to the end of its last
/// block and not to a whole row. From vodka (skuza-oss/vodka,
/// GPL-3.0-or-later) 8ae22b0, v0.7.3, where it stands in `prepare`
/// (2026-12-22).
fn stores_fit(params: &[u32; 24], output_bytes: u64) -> bool {
    let row = u64::from(params[0]) * u64::from(params[3]);
    let pitch = u64::from(params[2]);
    let Some(rows_before_last) = params[1].checked_sub(1) else { return false };
    let last = u64::from(rows_before_last) * pitch;
    row <= pitch && last.checked_add(row).is_some_and(|end| end <= output_bytes)
}

fn parameters(layout: &Layout, mip: u32, row_pitch: u32) -> Option<[u32; 24]> {
    if !supports(layout, mip) {
        return None;
    }
    let m = &layout.mips[mip as usize];
    let base = layout.offset(mip, 0, 0, 0).ok()?;
    let mut params = [0u32; 24];
    params[..8].copy_from_slice(&[
        m.width,
        m.height,
        row_pitch,
        layout.desc.element_bytes,
        layout.block[0].trailing_zeros(),
        layout.block[1].trailing_zeros(),
        m.pitch / layout.block[0],
        layout.alignment.try_into().ok()?,
    ]);
    for bit in 0..8 {
        let x = 1 << bit;
        if x < m.width.min(layout.block[0]) {
            params[8 + bit] = (layout.offset(mip, x, 0, 0).ok()? - base).try_into().ok()?;
        }
        if x < m.height.min(layout.block[1]) {
            params[16 + bit] = (layout.offset(mip, 0, x, 0).ok()? - base).try_into().ok()?;
        }
    }
    Some(params)
}

/// Records one dispatch and leaves its output ready for CopyTextureRegion.
/// prepare() established the pipeline and valid resource sizes first.
///
/// # Safety
///
/// The caller must provide an open graphics command list and keep `prepared`'s
/// resources alive until the GPU finishes executing the submission.
///
/// Whether the dispatch was recorded: false only with no pass, which
/// `prepare` rules out before it hands a piece out (the drain counts by it,
/// `tally`; 2026-12-22).
// SAFETY: caller supplies an open list and keeps prepared resources alive through execution.
pub(crate) unsafe fn record(list: &ID3D12GraphicsCommandList, prepared: &Prepared) -> bool {
    let Some(pass) = pass() else { return false };
    // SAFETY: the caller owns an open list and live resources.
    unsafe { record_with(pass, list, prepared) };
    // p15-a3: a piece recorded on its own, counted only with CMAC_AMD_DETILE_GROUP on.
    crate::amd_speed::mips::detile_group::alone();
    // 2026-12-15: count the actual singleton path in diagnostic runs.
    if crate::rev5::trace() {
        pressure::recorded(1);
    }
    true
}

// SAFETY: caller supplies an open list and keeps prepared resources alive through execution.
unsafe fn record_with(pass: &Pass, list: &ID3D12GraphicsCommandList, prepared: &Prepared) {
    // Rev 7, 2026-12-15: the original sequence for a singleton. The grouped
    // path uses the same dispatch and the same whole-resource transitions.
    // SAFETY: the list is open and the preparation holds the live resources.
    unsafe {
        begin(pass, list, &prepared.output);
        dispatch(list, prepared);
        ready_to_copy(list, &prepared.output);
    }
}

unsafe fn begin(pass: &Pass, list: &ID3D12GraphicsCommandList, output: &ID3D12Resource) {
    // SAFETY: the output is in COMMON at each sequence boundary.
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(
            output,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        list.SetComputeRootSignature(&pass.root);
        list.SetPipelineState(&pass.pipeline);
    }
}

unsafe fn dispatch(list: &ID3D12GraphicsCommandList, prepared: &Prepared) {
    // SAFETY: prepare established row, source and output bounds. Rebind
    // every per-piece argument even for adjacent slices of one texture.
    unsafe {
        list.SetComputeRoot32BitConstants(0, 24, prepared.params.as_ptr().cast(), 0);
        list.SetComputeRootShaderResourceView(
            1,
            prepared.raw.GetGPUVirtualAddress() + prepared.raw_at,
        );
        list.SetComputeRootUnorderedAccessView(
            2,
            prepared.output.GetGPUVirtualAddress() + prepared.output_at,
        );
        list.Dispatch(prepared.params[0].div_ceil(64), prepared.params[1], 1);
    }
}

unsafe fn ready_to_copy(list: &ID3D12GraphicsCommandList, output: &ID3D12Resource) {
    // SAFETY: this transition orders all UAV writes before the first copy.
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(
            output,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
    }
}

/// Only layouts whose addresses the format library can calculate are eligible.
/// The caller retains the CPU detile path for every other layout.
pub(crate) fn supports(layout: &Layout, mip: u32) -> bool {
    let d = &layout.desc;
    let Some(m) = layout.mips.get(mip as usize) else {
        return false;
    };
    d.dimension == Dimension::Tex2d
        && d.depth == 1
        && !layout.thick
        && d.samples == 1
        && d.block == 4
        && matches!(d.element_bytes, 8 | 16)
        && d.swizzle != Swizzle::LINEAR
        && !d.swizzle.xor()
        && layout.addressable()
        && m.tail.is_none()
        && u64::from(m.width) * u64::from(m.height) * u64::from(d.element_bytes) >= 64 * 1024
        && u64::from(m.pitch) * u64::from(m.rows) * u64::from(d.element_bytes) >= 64 * 1024
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmac_formats::texture::Desc;

    /// 2026-12-11: the switch is on unless `0` or `off`, as vodka reads it.
    #[test]
    fn the_switch_is_on_unless_zero_or_off() {
        assert!(switch_on(None));
        assert!(switch_on(Some("1")));
        assert!(switch_on(Some("on")));
        assert!(switch_on(Some("")));
        assert!(!switch_on(Some("0")));
        assert!(!switch_on(Some(" OFF ")));
        assert!(!switch_on(Some("off")));
    }

    /// 2026-12-22, after vodka 8ae22b0's check in `prepare`: a padded
    /// level's stores end with its last block, not with a whole row, and a
    /// piece whose stores would pass what is reserved for it is declined.
    #[test]
    fn a_piece_whose_stores_pass_its_footprint_is_declined() {
        let mut params = [0u32; 24];
        // 17 blocks of 8 bytes a row, 2 rows, a pitch of 256: 256 + 136.
        params[..4].copy_from_slice(&[17, 2, 256, 8]);
        assert!(stores_fit(&params, 392));
        assert!(stores_fit(&params, 512));
        assert!(!stores_fit(&params, 391));
        // A row wider than the pitch, no row at all, sizes past any buffer.
        params[2] = 128;
        assert!(!stores_fit(&params, u64::MAX));
        params[..4].copy_from_slice(&[17, 0, 256, 8]);
        assert!(!stores_fit(&params, u64::MAX));
        params[..4].copy_from_slice(&[u32::MAX, u32::MAX, u32::MAX, 16]);
        assert!(!stores_fit(&params, u64::MAX));
        // The levels the pass takes, with the footprint Direct3D gives a
        // block-compressed level (rows on 256 bytes, the last one unpadded):
        // they fit it to the byte.
        for swizzle in [Swizzle::SW_256B_S, Swizzle::SW_4KB_D, Swizzle::SW_64KB_S] {
            for bpe in [8, 16] {
                let layout = layout_with(swizzle, Dimension::Tex2d, 2048, 1536, 1, bpe, 4);
                for mip in (0..layout.desc.mips).filter(|&mip| supports(&layout, mip)) {
                    let m = &layout.mips[mip as usize];
                    let row = u64::from(m.width) * u64::from(bpe);
                    let pitch = row.next_multiple_of(256);
                    let bytes = u64::from(m.height - 1) * pitch + row;
                    let p = parameters(&layout, mip, pitch as u32).expect("shader parameters");
                    assert!(stores_fit(&p, bytes), "{swizzle:?} {bpe}B mip {mip}");
                    assert!(!stores_fit(&p, bytes - 1), "{swizzle:?} {bpe}B mip {mip}");
                }
            }
        }
    }

    /// 2026-12-22, the audit of the card detile's reads: the pass binds its
    /// tiled bytes by address, with no bound (a root descriptor), from memory
    /// that other pieces' bytes lie beside (the paired input of Rev 6, or the
    /// textures' upload memory). The bytes it is handed are the level's
    /// padded image, as `crate::mips::place` cuts it: every element the
    /// shader reads lies whole inside them, and they start where the
    /// shader's offsets count from.
    #[test]
    fn the_shader_reads_inside_the_tiled_bytes_it_is_given() {
        for swizzle in [
            Swizzle::SW_256B_S,
            Swizzle::SW_256B_D,
            Swizzle::SW_4KB_S,
            Swizzle::SW_4KB_D,
            Swizzle::SW_64KB_S,
            Swizzle::SW_64KB_D,
        ] {
            for bpe in [8u32, 16] {
                for (width, height) in [(2048, 1536), (1024, 1024), (384, 256), (520, 260)] {
                    let layout = layout_with(swizzle, Dimension::Tex2d, width, height, 1, bpe, 4);
                    for mip in (0..layout.desc.mips).filter(|&mip| supports(&layout, mip)) {
                        let m = &layout.mips[mip as usize];
                        let base = layout.offset(mip, 0, 0, 0).expect("base");
                        assert_eq!(base, m.offset, "{swizzle:?} {bpe}B {width}x{height} mip {mip}");
                        let given = u64::from(m.pitch) * u64::from(m.rows) * u64::from(bpe);
                        // The shader's own arithmetic (`SHADER`), which is
                        // the layout's at these sizes too.
                        let p = parameters(&layout, mip, 0).expect("shader parameters");
                        let mut last = 0;
                        for y in 0..m.height {
                            for x in 0..m.width {
                                let mut offset = ((y >> p[5]) * p[6] + (x >> p[4])) * p[7];
                                for bit in 0..8 {
                                    if x & (1 << bit) != 0 {
                                        offset |= p[8 + bit];
                                    }
                                    if y & (1 << bit) != 0 {
                                        offset |= p[16 + bit];
                                    }
                                }
                                assert_eq!(
                                    u64::from(offset),
                                    layout.offset(mip, x, y, 0).expect("offset") - base,
                                    "{swizzle:?} {bpe}B {width}x{height} mip {mip} ({x},{y})"
                                );
                                last = last.max(u64::from(offset));
                            }
                        }
                        assert!(
                            last + u64::from(bpe) <= given,
                            "{swizzle:?} {bpe}B {width}x{height} mip {mip}: reads to {last:#x}+{bpe} of {given:#x} given"
                        );
                    }
                }
            }
        }
    }

    /// 2026-12-22: why a piece was declined is counted in every build
    /// (`tally`), for the session watch's line. The counts are the
    /// process's, which other tests add to: each is checked to have grown.
    #[test]
    fn declined_reservations_are_counted_by_reason() {
        use tally::{Count, get};
        let pool = Mutex::new(ScratchPool::<u64>::new());
        let reserve = |bytes: u64, make: &dyn Fn(u64) -> Option<u64>| {
            reserve_impl(&pool, bytes, 1, Order::Ranges, &mut None, make)
        };
        let before = get(Count::Oversize);
        assert!(reserve(SCRATCH_BYTES + 1, &Some).is_none());
        assert!(get(Count::Oversize) > before);
        // No buffer could be made; and, while one is being made, a second
        // worker's piece is declined with no wait.
        let (failed, creating) = (get(Count::NoScratch), get(Count::Creating));
        let none = reserve(512, &|_| {
            assert!(reserve(512, &|_| panic!("a second buffer made at once")).is_none());
            None
        });
        assert!(none.is_none());
        assert!(get(Count::NoScratch) > failed);
        assert!(get(Count::Creating) > creating);
        // Both buffers held whole: no room.
        let held = [reserve(SCRATCH_BYTES, &Some).expect("the first"), reserve(SCRATCH_BYTES, &Some).expect("the second")];
        let busy = get(Count::Busy);
        assert!(reserve(512, &|_| panic!("a third buffer")).is_none());
        assert!(get(Count::Busy) > busy);
        drop(held);
        assert!(reserve(512, &|_| panic!("a third buffer")).is_some());
    }

    #[test]
    fn scratch_pool_bounds_bursts_and_reuses_only_retired_space() {
        let pool = Mutex::new(ScratchPool::new());
        let make = |size| pool.try_lock().ok().map(|_| size);
        let reserve = |size| output_buffer_in(&pool, size, make);
        let first = reserve(1).unwrap();
        let rest = reserve(SCRATCH_BYTES - 512).unwrap();
        assert_eq!(rest.1, 512);
        assert!(Arc::ptr_eq(&first.2, &rest.2));
        let second = reserve(SCRATCH_BYTES).unwrap();
        assert!(!Arc::ptr_eq(&first.2, &second.2));
        drop(first);
        assert!(reserve(512).is_none());
        drop(rest);
        let reused = output_buffer_in(&pool, 512, |_| panic!("should reuse")).unwrap();
        assert_eq!(reused.1, 0);
        assert!(!Arc::ptr_eq(&second.2, &reused.2));
        assert!(reserve(SCRATCH_BYTES + 1).is_none());
        assert!(reserve(u64::MAX).is_none());
    }

    // 2026-12-15: synthetic completion schedule. Small writes to an older
    // buffer extended its hold and left no space for the next 7 MiB mip.
    #[test]
    fn upload_burst_replays_against_all_orders_at_the_same_byte_limit() {
        const MIB: u64 = 1 << 20;
        assert_eq!(Order::parse(""), Order::First);
        for order in [Order::First, Order::Frame, Order::Drain, Order::Fit] {
            let pool = Mutex::new(ScratchPool::new());
            let get = |mb, f| reserve(&pool, mb * MIB, f, order, Some);
            let first = get(5u64, 10).unwrap();
            let second = get(5u64, 11).unwrap();
            let small = get(1u64, 11).unwrap();
            assert_eq!(small.1, 5 * MIB);
            assert_eq!(Arc::ptr_eq(&small.2, &first.2), order == Order::First);
            assert!(get(7u64, 12).is_none());
            drop(first);
            let big = get(7u64, 12);
            assert_eq!(big.is_some(), order != Order::First);
            assert_eq!(pool.lock().unwrap().arenas.len(), 2);
            if let Some((_, at, held)) = big {
                assert_eq!(at, 0);
                assert!(!Arc::ptr_eq(&held, &second.2));
            }
        }
    }

    // 2026-12-15: two busy tails at 4 and 6 MiB, then 2 and 4 MiB.
    // First fit leaves two 2 MiB holes. Packing the shorter tail fits all four.
    #[test]
    fn fit_keeps_one_contiguous_tail_under_same_frame_pressure() {
        assert_eq!(Order::parse("fit"), Order::Fit);
        for order in [Order::Drain, Order::Fit] {
            let pool = Mutex::new(ScratchPool::new());
            let get = |mb: u64| reserve(&pool, mb << 20, 7, order, Some);
            let held = [get(4).unwrap(), get(6).unwrap(), get(2).unwrap()];
            let last = get(4);
            assert_eq!(last.is_some(), order == Order::Fit);
            if let Some((_, offset, arena)) = last {
                assert!(Arc::ptr_eq(&held[0].2, &arena));
                assert_eq!(offset, 4 << 20);
                assert!(get(1).is_none());
            }
            assert_eq!(pool.lock().unwrap().arenas.len(), 2);
        }
    }

    // 2026-12-15: both busy, different ages, half-full or more. Drain
    // appends to the newer one without growing or overwriting live bytes.
    #[test]
    fn scratch_drain_keeps_the_oldest_fence_free_of_new_holds() {
        let pool = Mutex::new(ScratchPool::new());
        let get = |bytes, f| reserve(&pool, bytes, f, Order::Drain, Some);
        let a = get(5 << 20, 1).unwrap();
        let b = get(5 << 20, 2).unwrap();
        let c = get(511, 3).unwrap();
        assert!(Arc::ptr_eq(&b.2, &c.2));
        assert_eq!(c.1, 5 << 20);
        assert!(get(SCRATCH_BYTES, 4).is_none());
        drop(a);
        assert_eq!(get(SCRATCH_BYTES, 5).unwrap().1, 0);
        assert!(get(u64::MAX, 5).is_none());
    }

    #[test]
    fn scratch_allocation_is_unlocked_and_failure_allows_retry() {
        let pool = Mutex::new(ScratchPool::<u64>::new());
        assert!(output_buffer_in(&pool, 512, |_| {
            assert!(output_buffer_in(&pool, 512, |_| panic!("concurrent allocation")).is_none());
            None
        }).is_none());
        assert!(output_buffer_in(&pool, 512, Some).is_some());
    }

    /// 2026-12-15: a 5 MiB upload retires while its 3 MiB neighbour
    /// remains live. Frame changes and dropping the producer alone are
    /// insufficient. The last of two simulated submissions releases it.
    #[test]
    fn a_retired_prefix_waits_for_every_consumer_but_not_its_neighbour() {
        for order in [Order::Drain, Order::Ranges] {
            let pool = Mutex::new(ScratchPool::new());
            let get = |mib: u64, frame| reserve_impl(&pool, mib << 20, frame, order, &mut None, Some);
            let prefix = get(5, 1).unwrap();
            let a = prefix.2.clone();
            let b = a.clone();
            let tail = get(3, 1).unwrap();
            let other = get(8, 2).unwrap();
            assert!(Arc::ptr_eq(&prefix.2.0, &tail.2.0));
            assert!(!Arc::ptr_eq(&tail.2.0, &other.2.0));
            drop(prefix);
            drop(a);
            assert!(get(5, 500).is_none());
            drop(b);
            let replacement = get(5, 501);
            assert_eq!(replacement.is_some(), order == Order::Ranges);
            if let Some((_, at, (arena, span))) = replacement {
                assert!(Arc::ptr_eq(&arena, &tail.2.0));
                assert_eq!(at, 0);
                assert!(span.as_ref().unwrap().hole);
                assert!(get(1, 502).is_none());
            }
            assert_eq!(pool.lock().unwrap().arenas.len(), 2);
        }
    }

    /// 2026-12-15: adjacent retired holes merge without consuming a live
    /// neighbour. Two separate 2 MiB holes cannot fit one 4 MiB footprint.
    #[test]
    fn ranges_merge_only_adjacent_spaces() {
        let pool = Mutex::new(ScratchPool::new());
        let get = |mib: u64| reserve_impl(&pool, mib << 20, 1, Order::Ranges, &mut None, Some);
        let left = get(2).unwrap();
        let middle = get(2).unwrap();
        let right = get(2).unwrap();
        let _tail = get(2).unwrap();
        let _other = get(8).unwrap();
        drop(left);
        drop(right);
        assert!(get(4).is_none());
        assert_eq!(pool.lock().unwrap().ranges[0].space(), (0, 4 << 20, 2 << 20));
        drop(middle);
        assert_eq!(get(6).unwrap().1, 0);
    }

    /// 2026-12-15: hold every lease past all worker completions. Seed the
    /// two buffers first to exclude deliberate fallback during creation.
    #[test]
    fn simultaneous_storage_workers_never_overlap_or_grow_the_pool() {
        const SIZE: u64 = 65_537;
        let pool = Mutex::new(ScratchPool::new());
        let ids = AtomicU64::new(0);
        let get = |n| reserve_impl(&pool, n, 4, Order::Ranges, &mut None, |_| {
            Some(ids.fetch_add(1, Ordering::Relaxed))
        }).unwrap();
        drop([get(SCRATCH_BYTES), get(SCRATCH_BYTES)]);
        let leases: Vec<_> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| (0..24).map(|_| get(SIZE)).collect::<Vec<_>>()))
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
        });
        assert_eq!(ids.load(Ordering::Relaxed), 2);
        let mut offsets: Vec<_> = leases.iter().map(|(id, at, _)| (*id, *at)).collect();
        offsets.sort_unstable();
        assert_eq!(offsets.len(), 192);
        assert!(offsets.iter().all(|(_, at)| at % 512 == 0 && at + SIZE <= SCRATCH_BYTES));
        assert!(offsets.windows(2).all(|p| p[0].0 != p[1].0 || p[0].1 + SIZE <= p[1].1));
    }

    /// 2026-12-15: bounded creation and overflow after Kovak 9bc3709.
    /// The driver is outside the pool lock even if allocation unwinds.
    #[test]
    fn range_allocation_recovers_after_an_unwind_and_rejects_bad_sizes() {
        let pool = Mutex::new(ScratchPool::<u64>::new());
        let attempt = std::panic::catch_unwind(|| {
            reserve_impl(&pool, 512, 1, Order::Ranges, &mut None, |_| {
                assert!(pool.try_lock().is_ok());
                panic!("simulated allocation unwind")
            })
        });
        assert!(attempt.is_err());
        let get = |n| reserve_impl(&pool, n, 1, Order::Ranges, &mut None, Some);
        for n in [0, SCRATCH_BYTES + 1, u64::MAX] {
            assert!(get(n).is_none());
        }
        assert_eq!(get(SCRATCH_BYTES).unwrap().1, 0);
    }

    fn layout(
        swizzle: Swizzle,
        dimension: Dimension,
        width: u32,
        height: u32,
        depth: u32,
    ) -> Layout {
        layout_with(swizzle, dimension, width, height, depth, 16, 1)
    }

    fn layout_with(
        swizzle: Swizzle,
        dimension: Dimension,
        width: u32,
        height: u32,
        depth: u32,
        element_bytes: u32,
        mips: u32,
    ) -> Layout {
        Layout::new(&Desc {
            dimension,
            width,
            height,
            depth,
            mips,
            element_bytes,
            block: 4,
            samples: 1,
            swizzle,
        })
        .expect("valid test layout")
    }

    #[test]
    fn supports_only_addressable_large_2d_bc_mips() {
        use Dimension::{Tex2d, Tex3d};
        assert!(supports(&layout(Swizzle::SW_64KB_S, Tex2d, 512, 512, 1), 0));
        for (swizzle, dimension, width, depth, mip) in [
            (Swizzle::SW_64KB_S_X, Tex2d, 512, 1, 0),
            (Swizzle::LINEAR, Tex2d, 512, 1, 0),
            (Swizzle::SW_64KB_S, Tex3d, 512, 8, 0),
            (Swizzle::SW_64KB_S, Tex2d, 64, 1, 0),
            (Swizzle::SW_64KB_S, Tex2d, 512, 1, 1),
        ] {
            assert!(!supports(
                &layout(swizzle, dimension, width, width, depth),
                mip
            ));
        }
    }

    #[test]
    fn prepare_falls_back_without_touching_a_device_for_ineligible_mips() {
        // LINEAR and XOR-swizzled layouts are CPU-detiled: prepare must
        // decline before it needs a pass, a scratch buffer or an upload.
        for swizzle in [Swizzle::LINEAR, Swizzle::SW_64KB_S_X] {
            let layout = layout(swizzle, Dimension::Tex2d, 512, 512, 1);
            let source = vec![0u8; 1024];
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            assert!(prepare(&layout, 0, &source, footprint, 1024, &mut None).is_none());
        }
        // A mip the layout does not have declines the same way.
        let layout = layout(Swizzle::SW_64KB_S, Dimension::Tex2d, 512, 512, 1);
        let source = vec![0u8; 1024];
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        assert!(prepare(&layout, 9, &source, footprint, 1024, &mut None).is_none());
    }

    #[test]
    fn shader_addresses_match_layout_across_swizzles_and_mips() {
        for swizzle in [
            Swizzle::SW_256B_S,
            Swizzle::SW_256B_D,
            Swizzle::SW_4KB_S,
            Swizzle::SW_4KB_D,
            Swizzle::SW_64KB_S,
            Swizzle::SW_64KB_D,
        ] {
            for bpe in [8, 16] {
                let layout = layout_with(swizzle, Dimension::Tex2d, 2048, 1536, 1, bpe, 4);
                for mip in 0..layout.desc.mips {
                    if !supports(&layout, mip) {
                        continue;
                    }
                    let m = &layout.mips[mip as usize];
                    let p = parameters(&layout, mip, 0).expect("shader parameters");
                    let base = layout.offset(mip, 0, 0, 0).expect("base");
                    for y in 0..m.height {
                        for x in 0..m.width {
                            let mut offset = ((y >> p[5]) * p[6] + (x >> p[4])) * p[7];
                            for bit in 0..8 {
                                if x & (1 << bit) != 0 {
                                    offset |= p[8 + bit]
                                }
                                if y & (1 << bit) != 0 {
                                    offset |= p[16 + bit]
                                }
                            }
                            assert_eq!(
                                u64::from(offset),
                                layout.offset(mip, x, y, 0).unwrap() - base,
                                "swizzle {:?} {bpe}B mip {mip} ({x},{y})",
                                swizzle
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn gpu_matches_cpu_detile_byte_for_byte() {
        use windows::core::Interface;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC3_UNORM, DXGI_FORMAT_BC4_UNORM,
            DXGI_FORMAT_BC5_UNORM, DXGI_FORMAT_BC6H_UF16, DXGI_FORMAT_BC7_UNORM, DXGI_SAMPLE_DESC,
        };
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

        // SAFETY: the device, queue, buffers and list live until the fence completes.
        unsafe {
            let mut debug = None;
            D3D12GetDebugInterface(&mut debug).expect("D3D12 debug layer");
            let debug: ID3D12Debug = debug.expect("D3D12 debug layer");
            debug.EnableDebugLayer();
            let mut device = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).expect("D3D12 device");
            let device: ID3D12Device = device.expect("D3D12 device");
            let messages: ID3D12InfoQueue = device.cast().expect("debug messages");
            messages.ClearStoredMessages();
            let pass = make_pass_for(&device).expect("detile shader");
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("queue");

            fn resource(
                device: &ID3D12Device,
                heap_type: D3D12_HEAP_TYPE,
                desc: &D3D12_RESOURCE_DESC,
                state: D3D12_RESOURCE_STATES,
            ) -> ID3D12Resource {
                let heap = D3D12_HEAP_PROPERTIES {
                    Type: heap_type,
                    ..Default::default()
                };
                let mut out = None;
                // SAFETY: heap and resource descriptions are valid and out holds the returned COM pointer.
                unsafe {
                    let _making = crate::releases::making();
                    device.CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        desc,
                        state,
                        None,
                        &mut out,
                    )
                }
                .expect("resource");
                out.expect("created resource")
            }

            fn buffer(
                device: &ID3D12Device,
                heap_type: D3D12_HEAP_TYPE,
                size: u64,
                flags: D3D12_RESOURCE_FLAGS,
                state: D3D12_RESOURCE_STATES,
            ) -> ID3D12Resource {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: size,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                };
                resource(device, heap_type, &desc, state)
            }

            fn copy_location(
                resource: &ID3D12Resource,
                footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
            ) -> D3D12_TEXTURE_COPY_LOCATION {
                let (kind, location) = match footprint {
                    Some(footprint) => (
                        D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: footprint,
                        },
                    ),
                    None => (
                        D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                        D3D12_TEXTURE_COPY_LOCATION_0 {
                            SubresourceIndex: 0,
                        },
                    ),
                };
                D3D12_TEXTURE_COPY_LOCATION {
                    // SAFETY: the union borrows this live COM resource through command recording.
                    pResource: unsafe { std::mem::transmute_copy(resource) },
                    Type: kind,
                    Anonymous: location,
                }
            }

            // Rev 6, 2026-12-15: verify paired upload with the same
            // one-use copy and nonzero offset used by the storage workers.
            let paired = crate::rev5::streaming() && scratch_order() == Order::Ranges;
            let card = paired && crate::rev5::upload() && input::supported(&device);
            let mut captured = 0;
            // Rev 7, 2026-12-15: also exercise a recycled hole and a
            // second independent span with complementary bytes, on one list.
            let grouped = crate::rev7::stream() && scratch_order() == Order::Ranges;
            let mut groups = 0;
            for (width, height, bpe, swizzle, format) in [
                (512, 512, 8, Swizzle::SW_256B_S, DXGI_FORMAT_BC1_UNORM),
                (512, 512, 16, Swizzle::SW_256B_D, DXGI_FORMAT_BC3_UNORM),
                (512, 512, 8, Swizzle::SW_64KB_S, DXGI_FORMAT_BC4_UNORM),
                (512, 512, 16, Swizzle::SW_64KB_S, DXGI_FORMAT_BC5_UNORM),
                (1024, 1024, 8, Swizzle::SW_64KB_D, DXGI_FORMAT_BC1_UNORM),
                (1024, 1024, 16, Swizzle::SW_64KB_S, DXGI_FORMAT_BC7_UNORM),
                (384, 256, 16, Swizzle::SW_4KB_S, DXGI_FORMAT_BC6H_UF16),
                (512, 512, 8, Swizzle::SW_4KB_D, DXGI_FORMAT_BC4_UNORM),
            ] {
                let layout = layout_with(swizzle, Dimension::Tex2d, width, height, 1, bpe, 1);
                assert!(supports(&layout, 0));
                let m = &layout.mips[0];
                let row_bytes = m.width as usize * bpe as usize;
                let row_pitch = row_bytes.next_multiple_of(256);
                let output_bytes = row_pitch * m.height as usize;
                let texture_desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width as u64,
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    ..Default::default()
                };
                let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
                device.GetCopyableFootprints(
                    &texture_desc,
                    0,
                    1,
                    0,
                    Some(&mut footprint),
                    None,
                    None,
                    None,
                );
                assert_eq!(footprint.Footprint.RowPitch as usize, row_pitch);
                let texture = resource(
                    &device,
                    D3D12_HEAP_TYPE_DEFAULT,
                    &texture_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                let make_output = |size| {
                    Some(buffer(
                        &device,
                        D3D12_HEAP_TYPE_DEFAULT,
                        size,
                        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                        D3D12_RESOURCE_STATE_COMMON,
                    ))
                };
                // 2026-12-15: exercise the selected policy at nonzero offsets.
                let _dummy = output_buffer(512, &mut None, make_output).expect("scratch reservation");
                // 2026-12-15: force the range policy to reuse an interior
                // hole. Keep both neighbours alive until after GPU readback.
                let _tail = (scratch_order() == Order::Ranges).then(|| {
                    let hole = output_buffer(output_bytes as u64, &mut None, make_output).unwrap();
                    let tail = output_buffer(512, &mut None, make_output).unwrap();
                    drop(hole);
                    tail
                });
                let (output, output_at, scratch) =
                    output_buffer(output_bytes as u64, &mut None, make_output).expect("scratch output");
                assert_ne!(output_at, 0, "test a nonzero scratch offset");
                assert!(Arc::ptr_eq(&_dummy.2.0, &scratch.0));
                if _tail.is_some() {
                    assert_eq!(output_at, 512);
                    assert!(scratch.1.as_ref().unwrap().hole);
                }
                let readback_bytes = if grouped { 2 * output_bytes } else { output_bytes };
                let readback = buffer(
                    &device,
                    D3D12_HEAP_TYPE_READBACK,
                    readback_bytes as u64,
                    D3D12_RESOURCE_FLAG_NONE,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                let mut tiled = vec![0u8; layout.size as usize];
                let mut seed = 0x9e37_79b9u32;
                for byte in &mut tiled {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    *byte = seed as u8;
                }
                // 2026-12-15: the original input path also covers a
                // tiled allocation larger than its linear footprint.
                let make_input = |size, card| {
                    let (heap, state) = if card {
                        (D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_RESOURCE_STATE_COMMON)
                    } else {
                        (D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)
                    };
                    let raw = buffer(&device, heap, size, D3D12_RESOURCE_FLAG_NONE, state);
                    let mut ptr = std::ptr::null_mut();
                    raw.Map(0, None, Some(&mut ptr)).expect("map upload");
                    (raw, ptr.cast::<u8>())
                };
                let mut prepare_input = |output, output_at, scratch, source: &[u8]| {
                    let (raw, raw_at) = if paired && layout.size <= output_bytes as u64 {
                        let (raw, at, kind) = input::capture(
                            &scratch,
                            source,
                            || {
                                let (raw, ptr) = make_input(SCRATCH_BYTES, card);
                                // SAFETY: this arena owns the entire live mapping.
                                input::Mapping::new(raw, ptr, card)
                            },
                            || false,
                        )
                        .expect("paired upload");
                        assert_eq!(at, output_at);
                        assert_eq!(kind, if card { input::Kind::Card } else { input::Kind::Paired });
                        captured += 1;
                        (raw, at)
                    } else {
                        let (raw, ptr) = make_input(layout.size, false);
                        std::ptr::copy_nonoverlapping(source.as_ptr(), ptr, source.len());
                        raw.Unmap(0, None);
                        (raw, 0)
                    };
                    Prepared {
                        raw,
                        raw_at,
                        output,
                        output_at,
                        _scratch: scratch,
                        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: output_at,
                            ..footprint
                        },
                        params: parameters(&layout, 0, row_pitch as u32).expect("parameters"),
                    }
                };
                let prepared = prepare_input(output, output_at, scratch, &tiled);
                let second = grouped.then(|| {
                    let (out, at, lease) = output_buffer(output_bytes as u64, &mut None, make_output).unwrap();
                    assert!(Arc::ptr_eq(&lease.0, &prepared._scratch.0));
                    assert_ne!(at, output_at);
                    let inverse: Vec<u8> = tiled.iter().map(|b| !b).collect();
                    let p = prepare_input(out, at, lease, &inverse);
                    let target = resource(
                        &device,
                        D3D12_HEAP_TYPE_DEFAULT,
                        &texture_desc,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    );
                    (p, target)
                });
                let alloc: ID3D12CommandAllocator = device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .expect("allocator");
                let list: ID3D12GraphicsCommandList = device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                    .expect("list");
                let texture_location = copy_location(&texture, None);
                let readback_location = copy_location(&readback, Some(footprint));
                if let Some((other, target)) = &second {
                    let first = batch::Piece { index: 0, prepared: &prepared, target: &texture, subresource: 0 };
                    let next = batch::Piece { index: 1, prepared: other, target, subresource: 0 };
                    // 2026-12-15: rejected pairs must record no barriers.
                    // Never cross a hidden operation or re-use a live span.
                    let gap = batch::Piece { index: 2, ..next };
                    let alias = batch::Piece { prepared: &prepared, ..next };
                    for rejected in [gap, alias] {
                        assert_eq!(batch::record_with(&pass, &list, [first, rejected].into_iter()), 0);
                    }
                    let count = batch::record_with(&pass, &list, [first, next, gap].into_iter());
                    assert_eq!(count, 2);
                    groups += 1;
                    list.ResourceBarrier(&[crate::host::transition(
                        target,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    )]);
                    let second_footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: output_bytes as u64, ..footprint
                    };
                    let dest = copy_location(&readback, Some(second_footprint));
                    let source = copy_location(target, None);
                    list.CopyTextureRegion(&dest, 0, 0, 0, &source, None);
                } else {
                    let output_location = copy_location(&prepared.output, Some(prepared.footprint));
                    record_with(&pass, &list, &prepared);
                    list.CopyTextureRegion(&texture_location, 0, 0, 0, &output_location, None);
                    list.ResourceBarrier(&[crate::host::transition(
                        &prepared.output,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_COMMON,
                    )]);
                }
                list.ResourceBarrier(&[crate::host::transition(
                    &texture,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                list.CopyTextureRegion(&readback_location, 0, 0, 0, &texture_location, None);
                list.Close().expect("close");
                queue.ExecuteCommandLists(&[Some(list.cast().expect("command list"))]);
                let fence: ID3D12Fence =
                    device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
                let event = CreateEventW(None, false, false, None).expect("event");
                queue.Signal(&fence, 1).expect("signal");
                fence.SetEventOnCompletion(1, event).expect("fence event");
                WaitForSingleObject(event, INFINITE);
                let _ = CloseHandle(event);

                let mut expected = vec![0u8; row_bytes * m.height as usize];
                layout
                    .detile(&tiled, 0, 0, &mut expected, row_bytes, 0)
                    .expect("CPU detile");
                let mut ptr = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut ptr)).expect("map readback");
                let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), readback_bytes);
                for y in 0..m.height as usize {
                    assert_eq!(
                        &bytes[y * row_pitch..y * row_pitch + row_bytes],
                        &expected[y * row_bytes..(y + 1) * row_bytes],
                        "{width}x{height} {bpe}B swizzle {:?}, row {y}",
                        swizzle
                    );
                    if grouped {
                        let at = output_bytes + y * row_pitch;
                        let row = &expected[y * row_bytes..(y + 1) * row_bytes];
                        assert!(
                            bytes[at..at + row_bytes].iter().zip(row).all(|(&b, &a)| b == !a),
                            "second detile {width}x{height} {bpe}B {swizzle:?} row {y}",
                        );
                    }
                }
                readback.Unmap(0, None);
                let mut errors = Vec::new();
                for i in 0..messages.GetNumStoredMessages() {
                    let mut size = 0;
                    if messages.GetMessage(i, None, &mut size).is_err() || size == 0 {
                        continue;
                    }
                    let mut storage = vec![0u64; size.div_ceil(8)];
                    let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    if messages.GetMessage(i, Some(message), &mut size).is_ok()
                        && (*message).Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0
                    {
                        let text = std::slice::from_raw_parts(
                            (*message).pDescription,
                            (*message).DescriptionByteLength,
                        );
                        errors.push(String::from_utf8_lossy(text).into_owned());
                    }
                }
                assert!(
                    errors.is_empty(),
                    "D3D12 debug errors for {width}x{height} {bpe}B {:?}: {errors:?}",
                    swizzle
                );
                messages.ClearStoredMessages();
            }
            if paired {
                assert!(captured > 1, "exercise reuse of the paired input");
                eprintln!("paired detile inputs {captured}, GPU_UPLOAD {card}");
            }
            if grouped {
                assert!(groups > 1);
                eprintln!("grouped detile pairs {groups}");
            }
        }
    }
}
