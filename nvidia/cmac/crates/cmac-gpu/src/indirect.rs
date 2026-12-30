//! Indirect execution's arguments, bounded before the GPU reads them. The
//! title's own compute passes write most of them; a pass we drop or
//! translate wrongly leaves whatever the memory held, and a draw of four
//! billion vertices or a dispatch past the host's limits runs until the
//! host resets the display driver. So active records are copied and clamped
//! on the GPU into a device-local scratch buffer, just before execution, by a
//! compute shader of ours (HLSL compiled by the system's compiler; a 5.1
//! shader with its root signature inside), leaving the title's argument and
//! count buffers untouched.
//!
//! Each clamp of a recording writes a place of the list's scratch buffer
//! of its own (`HostList::indirect_slot`), which stays in the common state
//! as the host copies do: what orders the record's write before the
//! clamp's read is the title's barrier to execute-indirect, widened to the
//! clamp's compute read (`crate::barriers` `Read::widen`), and the clamp's
//! write before the fetch one global barrier after it
//! (`crate::barriers::Wait::ClampAfter`). The budget's words are touched
//! by atomics only (in the source below), between clamps unordered. The
//! executions that read the scratch record no barrier of their own.
//!
//! When a count buffer is given, threads at or past `min(max, count)` return
//! immediately without charging the list's budget or reading uninitialized
//! tail slots. Each list has a budget (2^27 vertex instances or threads,
//! groups counted as 64 threads, mesh groups as 128): active records past it
//! run empty, saturating without 32-bit wraparound so a list of thousands of
//! garbage records cannot run for seconds either.
//!
//! A draw record of 2^23 or more vertices or indices an instance, and a
//! mesh record over 65,535 groups, is a slot the title has not filled (it
//! leaves all ones there): such a record runs empty and charges nothing.
//!
//! shortcut: the bounds (below 2^23 vertices an instance, 2^26 vertex
//! instances, 65,535 groups per dimension and 2^20 per dispatch,
//! one-dimensional mesh dispatches, the budget) cut legitimate work beyond them; raise them if
//! the title needs more.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

// Two changes to the parts below, `CMAC_INDIRECT_ADAPTIVE_SPLIT` and `CMAC_CLAMP_HOIST`.
mod adaptive;
pub(crate) mod hoist;
pub(crate) use adaptive::{TileList, adaptive_split_enabled, decal_groups, gather_groups};
// List of the reflections' programs and the sizes that bound them (`CMAC_SPLIT_REFLECTIONS`, 2026-12-25).
mod sized;
pub(crate) use sized::{BySize, Refused, SCENE_DEPTH};
// And its `PipelineFlags` (`CMAC_PIPELINE_FLAGS`, 2026-12-22).
mod flags;
pub(crate) use flags::PipelineFlags;
// The title's unfilled commands blanked before they run (`CMAC_BLANK_UNFILLED`, 2026-12-30).
pub(crate) mod unfilled;
// One particle program's runaway dispatches left out (`CMAC_DISPATCH_CAP`, 2026-12-30).
pub(crate) mod cap;

// Written for both compilers `D3DCompile` may be: Microsoft's and, under
// Wine, vkd3d-shader's, which lacks `ByteAddressBuffer`/`RWByteAddressBuffer`
// methods, `[allow_uav_condition]`, and embedded `[RootSignature(...)]`.
// Root SRVs/UAVs take structured word buffers identically.
const SOURCE: &str = r#"
cbuffer Record : register(b0) {
    uint kind;
    uint stride;
    uint records;
    uint args_offset;
    // Bit 0: a count buffer bounds the records. Bit 2: one dispatch,
    // written as SPLIT records of at most 65,535 groups in x each. Bit 3:
    // the check below.
    uint has_count;
    // (In the check: the program's tag.)
    uint count_offset;
};
StructuredBuffer<uint> src_args : register(t0);
StructuredBuffer<uint> count_buf : register(t1);
RWStructuredBuffer<uint> dst_args : register(u0);
// The list's work so far (vertex instances, threads): past the budget,
// records run empty.
RWStructuredBuffer<uint> budget : register(u1);
static const uint BUDGET = 1u << 27;
// The vertices or indices an instance from which a draw record runs empty.
static const uint MOST_DRAW = 1u << 23;
// Groups of one dispatch; more run empty.
static const uint GROUPS = 1u << 20;
static const uint SPLIT = 4;
// Each group charges the budget once: the costs of its records go here,
// one thread charges their sum, saturating as each record would in lane
// order, and every thread then reads whether its own record fitted. A
// compare and swap per record, 64 threads racing for one word, cost a
// round for each record, and in memory the CPU maps (where the
// budget was) every atomic crosses the bus on a card of its own.
groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint group_all_fit;
groupshared uint largest_asked;
groupshared uint all_asked;
groupshared uint changed_count;
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    uint eff_count = records;
    // Bit 3: the check of one dispatch record executed as made (one group,
    // diagnostics): budget word 7 counts a record that asks more than
    // 65,535 groups in a dimension, word 8 takes the largest x, word 9 the
    // tag of a program whose record did. No record is active then: nothing
    // else is charged or written.
    if ((has_count & 8u) != 0) {
        if (id.x == 0) {
            uint at = args_offset / 4u;
            uint3 given = uint3(src_args[at], src_args[at + 1u], src_args[at + 2u]);
            uint was;
            if (max(given.x, max(given.y, given.z)) > 65535u) {
                InterlockedAdd(budget[7], 1u, was);
                InterlockedMax(budget[9], count_offset, was);
            }
            InterlockedMax(budget[8], given.x, was);
        }
        eff_count = 0;
    }
    bool split = (has_count & 4u) != 0;
    if ((has_count & 1u) != 0) {
        eff_count = min(eff_count, count_buf[count_offset / 4u]);
    }
    // Threads past the records take part in the group's charge (cost 0)
    // and store nothing.
    bool active = id.x < eff_count;
    uint stride_words = stride / 4u;
    uint src_at = (args_offset / 4u) + id.x * stride_words;
    uint dst_at = id.x * stride_words;
    uint rkind = kind;
    uint cost = 0;
    uint asked = 0;
    uint2 draw_counts = uint2(0, 0);
    uint3 groups = uint3(0, 0, 0);
    uint3 orig = uint3(0, 0, 0);
    if (gi == 0) {
        largest_asked = 0;
        all_asked = 0;
        changed_count = 0;
        group_all_fit = 0;
    }
    if (active && rkind <= 1) {
        // Draws: vertex or index count, then instances.
        uint2 want = uint2(src_args[src_at], src_args[src_at + 1u]);
        orig = uint3(want.x, want.y, 0u);
        // A record of MOST_DRAW vertices or indices an instance, or more, is
        // no draw of the title's (a slot it has not filled): it runs empty
        // and charges nothing (a window checker found 90 records of 2^24
        // vertices in one list).
        if (want.x >= MOST_DRAW) {
            want = uint2(0, 0);
        }
        uint count = want.x;
        uint instances = min(want.y, (1u << 26) / max(count, 1u));
        cost = count * instances;
        draw_counts = uint2(count, instances);
    } else if (active && rkind == 2) {
        uint3 given = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = given;
        uint3 g = min(given, uint3(65535u, 65535u, 65535u));
        // In parts: one dimension, and not the garbage of an argument
        // nothing wrote.
        if (split && g.y <= 1u && g.z <= 1u && given.x <= SPLIT * 65535u) {
            g.x = given.x;
        }
        // 2026-12-25. More groups than any picture asks, or more than one dispatch may have in two
        // dimensions: a slot the title has not filled (its first frame of the world), empty as a mesh
        // record is below. The card skipped such a record where the title's own was executed; as
        // 65,535 groups its rays ran through a list nothing wrote.
        if (split && (given.x > GROUPS || max(given.y, given.z) > 65535u
            || (given.x > 65535u && max(given.y, given.z) > 1u))) {
            g = uint3(0, 0, 0);
        }
        // x * y fits 32 bits; the whole count may not.
        if (g.z != 0 && g.x * g.y > GROUPS / g.z) {
            g = uint3(0, 0, 0);
        }
        cost = g.x * g.y * g.z * 64u;
        groups = g;
    } else if (active) {
        // Mesh dispatches: the console's are one-dimensional.
        uint3 g = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = g;
        // A record over the most a dispatch runs is a slot the title has
        // not filled (all ones): empty, and not counted as asked either.
        // As 65,535 groups, its meshlets would read through the garbage
        // beside it, past every buffer.
        if (g.x > 65535u) {
            g = uint3(0, 0, 0);
        }
        asked = g.x;
        g = uint3(g.x, min(g.y, 1u), min(g.z, 1u));
        cost = g.x * g.y * g.z * 128u;
        groups = g;
    }
    costs[gi] = cost;
    GroupMemoryBarrierWithGroupSync();
    if (active && rkind > 2 && asked != 0) {
        // Diagnostics, in the budget buffer's next words (below): the
        // largest group count a mesh record asked for, and the groups
        // asked in all.
        uint was;
        InterlockedMax(largest_asked, asked, was);
        InterlockedAdd(all_asked, min(asked, 1u << 24), was);
    }
    // The group's own records: none for a group past a count buffer's
    // count (an execution may ask for thousands and count a few), which
    // touches the budget not at all, as its threads did not before.
    uint first = id.x - gi;
    uint n = eff_count > first ? min(64u, eff_count - first) : 0u;
    if (gi == 0 && n > 0) {
        // Pre-sum the group's cost once, breaking immediately with sticky
        // `BUDGET + 1u` on overflow so `BUDGET - total_cost` can never
        // underflow or wrap 32-bit unsigned arithmetic. When the whole group
        // fits, the CAS retries in O(1) and skips the per-record `fits[]`
        // pass; otherwise we fall back to the exact lane-order saturating walk.
        uint total_cost = 0;
        for (uint j = 0; j < n; j++) {
            uint c = costs[j];
            if (c > BUDGET - total_cost) {
                total_cost = BUDGET + 1u;
                break;
            }
            total_cost += c;
        }
        if (total_cost == 0) {
            group_all_fit = 1u;
        } else {
            uint before;
            InterlockedOr(budget[0], 0, before);
            bool all_fit = false;
            while (before < BUDGET) {
                uint next;
                if (total_cost <= BUDGET - before) {
                    next = before + total_cost;
                    all_fit = true;
                } else {
                    all_fit = false;
                    next = before;
                    for (uint j = 0; j < n; j++) {
                        uint c = costs[j];
                        if (c > 0 && next < BUDGET) {
                            next = (BUDGET - next <= c) ? BUDGET : (next + c);
                        }
                    }
                }
                if (next == before) break;
                uint prev;
                InterlockedCompareExchange(budget[0], before, next, prev);
                if (prev == before) break;
                before = prev;
            }
            if (all_fit && before < BUDGET) {
                group_all_fit = 1u;
            } else {
                uint at = before;
                for (uint k = 0; k < n; k++) {
                    uint c = costs[k];
                    uint fit = 1;
                    if (c > 0) {
                        fit = (at < BUDGET && BUDGET - at >= c) ? 1u : 0u;
                        at = (at >= BUDGET || BUDGET - at <= c) ? BUDGET : (at + c);
                    }
                    fits[k] = fit;
                }
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    bool over = active && group_all_fit == 0u && fits[gi] == 0u;
    if (active) {
        // Diagnostics, budget words 5 and 6: aggregate changed records in
        // group-shared memory instead of issuing per-thread global atomics,
        // reusing the cached original words instead of re-reading src_args.
        bool changed;
        if (rkind <= 1) {
            uint2 out2 = over ? uint2(0, 0) : draw_counts;
            changed = out2.x != orig.x || out2.y != orig.y;
        } else {
            uint3 out3 = over ? uint3(0, 0, 0) : groups;
            changed = out3.x != orig.x || out3.y != orig.y || out3.z != orig.z;
        }
        if (changed) {
            uint was;
            InterlockedAdd(changed_count, 1u, was);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0 && n > 0) {
        uint was;
        if (rkind > 2 && all_asked != 0) {
            InterlockedMax(budget[1], largest_asked, was);
            InterlockedAdd(budget[2], all_asked, was);
        }
        InterlockedAdd(budget[6], n, was);
        if (changed_count != 0) {
            InterlockedAdd(budget[5], changed_count, was);
        }
    }
    if (!active) {
        return;
    }
    if (rkind <= 1) {
        if (over) {
            draw_counts = uint2(0, 0);
        }
        dst_args[dst_at] = draw_counts.x;
        dst_args[dst_at + 1u] = draw_counts.y;
        for (uint off = 2u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    } else {
        if (over) {
            groups = uint3(0, 0, 0);
        }
        if (split) {
            for (uint part = 0; part < SPLIT; part++) {
                uint before = part * 65535u;
                uint x = groups.x > before ? min(groups.x - before, 65535u) : 0u;
                dst_args[dst_at + part * 3u] = x;
                dst_args[dst_at + part * 3u + 1u] = groups.y;
                dst_args[dst_at + part * 3u + 2u] = groups.z;
            }
            return;
        }
        dst_args[dst_at] = groups.x;
        dst_args[dst_at + 1u] = groups.y;
        dst_args[dst_at + 2u] = groups.z;
        for (uint off = 3u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    }
}
"#;

struct Clamp {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Clamp {}
// SAFETY: as above.
unsafe impl Sync for Clamp {}

/// The clamp, made once ([`clamp`]).
static CLAMP: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();

/// Whether the clamp's make has ended (made or not), without making it: p16-s1's early make
/// (`crate::amd_speed::draw_indirect::clamp_early`) says whether a recording thread was first.
/// One load; nothing else reads it.
pub(crate) fn own_pipeline_tried() -> bool {
    CLAMP.get().is_some()
}

fn clamp() -> Option<&'static Clamp> {
    CLAMP
        .get_or_init(|| {
            // 2026-12-22. Timed and said once. It was made on the thread that records the first
            // clamped indirect execution, in the first 3D scene, and no log had what it costs
            // there. Since the warm-map of the driver's cache
            // (`crate::drivercache::warm_at_startup`, the same day) it is made on that thread,
            // "cmac-cache-probe", at the render phases' fence; with `CMAC_DRIVER_CACHE_WARM=0`, or
            // on a card that is not NVIDIA's, at its first use as before. The line's wording is
            // kept for its readers: `thread` says which it was.
            let began = std::time::Instant::now();
            let made = make();
            let thread = std::thread::current();
            tracing::info!(
                ms = began.elapsed().as_millis(),
                made = made.is_ok(),
                thread = thread.name().unwrap_or("unnamed"),
                "argument clamp: its pipeline made at its first use"
            );
            match made {
                Ok(c) => Some(c),
                Err(e) => {
                    tracing::warn!(error = %e, "no argument clamp: indirect execution dropped");
                    None
                }
            }
        })
        .as_ref()
}

/// The clamp's pipeline: one of our own that any run can make, for what
/// the host says of itself in a pipeline's cached blob
/// (`crate::pipeline::blobs`).
pub(crate) fn own_pipeline() -> Option<&'static ID3D12PipelineState> {
    clamp().map(|c| &c.pso)
}

fn make() -> windows::core::Result<Clamp> {
    let device = &host().ok_or_else(windows::core::Error::empty)?.device;
    make_for(device)
}

fn make_for(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    // (The source with one more bit, for a clamp that dispatches share, `CMAC_CLAMP_HOIST`; the
    // stock one with `0`, and where the other cannot be made.)
    let source = hoist::clamp_source();
    match make_from(device, &source) {
        Err(_) if matches!(source, std::borrow::Cow::Owned(_)) => {
            hoist::given_up();
            make_from(device, SOURCE)
        }
        made => made,
    }
}

/// The clamp compiled from `source`.
fn make_from(device: &ID3D12Device, source: &str) -> windows::core::Result<Clamp> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("clamp"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!("argument clamp: its shader did not compile: {}", String::from_utf8_lossy(text));
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    let root = root_signature(device)?;
    // SAFETY: the blob's own bytes.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        })?;
        Ok(Clamp { root, pso })
    }
}

/// Constants b0 (six words), SRVs t0..t1, and UAVs u0..u1.
fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    crate::host::root_signature_from_params(
        device,
        &[
            crate::host::root_param_constants(0, 6),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
        ],
    )
}

/// Minimum record byte stride for a supported PC indirect argument `kind`.
fn min_stride(kind: u32) -> Option<u32> {
    match kind {
        0 => Some(16),
        1 => Some(20),
        2 | 10 => Some(12),
        _ => None,
    }
}

/// Validates record alignment and returns the scratch byte size `stride * records`.
fn validate_layout(
    (kind, stride, records): (u32, u32, u32),
    src_offset: u64,
    count_offset: Option<u64>,
) -> Option<u64> {
    let min = min_stride(kind)?;
    if stride < min || !stride.is_multiple_of(4) || !src_offset.is_multiple_of(4) {
        return None;
    }
    if count_offset.is_some_and(|off| !off.is_multiple_of(4)) {
        return None;
    }
    let bytes = u64::from(stride).checked_mul(u64::from(records))?;
    (bytes <= u64::from(u32::MAX)).then_some(bytes)
}

/// The parts [`bound_split`] makes of a dispatch, the most groups of each,
/// and the bytes between them. Four parts hold the final gather at every
/// render size the layer gives: 8 groups for each 16x16 tile are 153,920 at
/// 2960x1664 and 259,200 at 3840x2160, and a record over what the parts
/// hold runs its first 65,535 groups alone (the clamp), so the tiles after
/// them keep what they showed before.
pub(crate) const SPLIT: u32 = 4;
pub(crate) const PART: u32 = 65_535;
pub(crate) const PART_BYTES: u64 = 12;

/// Records, in `list`, the non-destructive clamp of the record at `src` of
/// one dispatch that a program with a group base runs
/// (`cmac_shader::emit::USER_GROUP_BASE`), one of [`OVER`], into a
/// device-local scratch buffer ([`record_clamp_at`]): [`SPLIT`]
/// records follow each
/// other in the scratch buffer, of which the first has the first [`PART`]
/// groups in x and the next the ones after (empty if there are none). The
/// console runs 115,200 groups in one dispatch (the title's final
/// gather of indirect light: 8 for each 16x16 tile of 2560x1440); clamped
/// to what the host runs, the tiles at the bottom of the screen kept what
/// they showed before. The scratch buffer, and where in it the records are.
pub(crate) fn bound_split(list: &HostList, src: (&ID3D12Resource, u64)) -> Option<(ID3D12Resource, u64)> {
    let spec = (2, 12, 1);
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    let bytes = u64::from(SPLIT) * PART_BYTES;
    let (dst, at) = list.indirect_slot(bytes)?;
    clamp_into_at(list, c, (&dst, at), budget, src, None, spec, IN_PARTS).then_some((dst, at))
}

/// Waste hunt 4 (`CMAC_AMD_CLAMP_AHEAD`, AMD only; `crate::amd_speed::draw_indirect::clamp_ahead`):
/// [`bound_split`] of the record at `src`, and in the same breath the stock clamp of each record of
/// `ahead`, each into a scratch place of its own, all before the one wait behind them (one wait per
/// scratch buffer written). The same pass, constants and layout as [`bound_split`]'s, so each place
/// holds what [`bound_split`] of that record would write. `None`, with nothing recorded, where
/// [`bound_split`] gives none; a record of `ahead` that does not fit the clamp has no place (`None`).
pub(crate) fn bound_split_ahead(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    ahead: &[(&ID3D12Resource, u64)],
) -> Option<((ID3D12Resource, u64), Vec<Option<(ID3D12Resource, u64)>>)> {
    use windows::core::Interface as _;
    let spec = (2, 12, 1);
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    let bytes = u64::from(SPLIT) * PART_BYTES;
    let (dst, at) = list.indirect_slot(bytes)?;
    if !record_clamp_at(c, &list.list, (&dst, at), budget, src, None, spec, IN_PARTS) {
        return None;
    }
    let mut written = vec![dst.clone()];
    let slots = ahead
        .iter()
        .map(|&record| {
            validate_layout(spec, record.1, None)?;
            let (place, place_at) = list.indirect_slot(bytes)?;
            if !record_clamp_at(c, &list.list, (&place, place_at), budget, record, None, spec, IN_PARTS) {
                return None;
            }
            if !written.iter().any(|w| w.as_raw() == place.as_raw()) {
                written.push(place.clone());
            }
            Some((place, place_at))
        })
        .collect();
    for buffer in &written {
        crate::barriers::groups::clamp_after(list, buffer);
    }
    Some(((dst, at), slots))
}

/// Bits of the clamp's `has_count`.
const IN_PARTS: u32 = 4;
/// The check of a record executed as made ([`record_check`]).
#[cfg(feature = "diagnostics")]
const CHECK: u32 = 8;

/// Why an indirect dispatch of a program with a group base is executed as
/// the title made it, not in parts ([`bounded`]): what keeps its record at
/// or below [`PART`] groups in x at every render size the layer gives (at
/// most 3840x2160: 240 x 136 tiles of 16 pixels), or that nothing read
/// says it can pass them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bound {
    /// The CPU writes the count and caps it: the batch cull's blocks
    /// (at most 17 and 1,024).
    Cpu = 0,
    /// The writer adds a fixed amount once per group of a dispatch of its
    /// own (the classified gathers, at most 9,180 at 2160p; the
    /// reconstruction, 1,170 at 1080p; the water simulation, 1,024).
    Writer = 1,
    /// The writer adds once per 16x16 tile of the screen (at most 32,640).
    Screen = 2,
    /// No bound is read for it, and nothing read says its record can pass
    /// the limit (it is not one of [`OVER`]); a diagnostics build checks
    /// every such record ([`record_check`]).
    Unread = 3,
}

/// The programs whose indirect dispatches are executed in parts
/// ([`bound_split`]): by their writer's arithmetic the record can pass
/// [`PART`] groups in x at a render size the layer gives.
/// By hash, in order.
const OVER: &[&str] = &[
    "0ea6fac38d096770", // DenoiseShadowMaskLDSPacked: by content
    "1f1fbd86759b3da2", // ProjDecalReduceClassification_Scalarized: 129,600 at 2160p
    "2dc364df5d3278b8", // FinalGather_0_1_1_0: 115,200 at 1440p
    "34992f2b65a789a5", // TemporalResolve1_Alpha: 129,600 at 2160p
    "559d9f0184e15fe3", // TraceShadowRays_Checkerboard: by content
    "71883e40620a567a", // TemporalResolve2_Opaque_FrameStatistics: 129,600 at 2160p
    "940c2635dc1312f4", // FinalGather_1_1_1_0: 115,200 at 1440p
    "b96880482a17f632", // ProjDecalReduceClassification_Vectorized
    "c4183d3cbee28e8e", // ProjDecalResolve_Vectorized
    "cad2edef5ecea3ba", // Transmission: 129,600 at 2160p
    "e4a9f58e3acfcf7b", // ProjDecalResolve_Scalarized
];

/// The programs whose record's bound is read ([`Bound`]), by hash, in
/// order.
const BOUNDED: &[(&str, Bound)] = &[
    ("0184869d6e47e5fa", Bound::Writer), // Gather_Classified_8
    ("037ba4fa5aecbf89", Bound::Writer), // Gather_Classified_15
    ("06796b9a23b4a7b1", Bound::Writer), // GatherRaymarchedLocalLightsClassified13
    ("0a4eca09cad151c0", Bound::Writer), // Gather_Classified_31
    ("0d6e8ac93ccea91b", Bound::Writer), // GatherRaymarchedLocalLightsClassified6
    ("13f18b271bfdaca6", Bound::Writer), // GatherRaymarchedLocalLightsClassified28
    ("1ac5f63486c4698b", Bound::Writer), // GatherRaymarchedLocalLightsClassified30
    ("20ab5ea44cad8dca", Bound::Writer), // GatherRaymarchedLocalLightsClassified3
    ("26cf79a814c4a7c8", Bound::Writer), // Gather_Classified_25
    ("2854b7f2e22168ed", Bound::Screen), // NearPlaneTileClassificationSingleRender_UseEarlyOut
    ("2862e80ae0bfbd1f", Bound::Writer), // Gather_Classified_5
    ("2d1a812e23c2b70f", Bound::Writer), // GatherRaymarchedLocalLightsClassified11
    ("2dc1a06791036e46", Bound::Writer), // GatherRaymarchedLocalLightsClassified8
    ("374e035a642e7955", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck_UseEarlyOut
    ("38c735dff962d023", Bound::Writer), // Sweep
    ("3b471c122be79b3e", Bound::Cpu), // BatchCullMeshlets
    ("481d8caa494c661c", Bound::Writer), // Gather_Classified_22
    ("4a88a9732b2f30c4", Bound::Writer), // GatherRaymarchedLocalLightsClassified10
    ("4c97c2ac777ebc3c", Bound::Writer), // GatherRaymarchedLocalLightsClassified5
    ("4c9cd93d98b9347f", Bound::Writer), // GatherRaymarchedLocalLightsClassified15
    ("4fed4bf6248dbea2", Bound::Writer), // GatherRaymarchedLocalLightsClassified29
    ("542917a7b1af4dcd", Bound::Writer), // GatherRaymarchedLocalLightsClassified21
    ("5b919f378a79b1a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified19
    ("5d31643ffcd84085", Bound::Writer), // Gather_Classified_27
    ("5d6ccbb896943e8f", Bound::Screen), // NearPlaneTileClassificationSingleRender
    ("5e197ce95da2d6ad", Bound::Writer), // GatherRaymarchedLocalLightsClassified22
    ("63381c3250b287fa", Bound::Screen), // SpatialFilter_Std
    ("6697dff15287e544", Bound::Writer), // GatherRaymarchedLocalLightsClassified16
    ("6f47c21364591991", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck
    ("7398df71d31fc190", Bound::Writer), // GatherRaymarchedLocalLightsClassified4
    ("756fa3f4e4b4e935", Bound::Writer), // Gather_Classified_29
    ("764ca63daec9c616", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows
    ("776d835da5ffa646", Bound::Writer), // Gather_Classified_18
    ("782e8e19cfa21ce1", Bound::Writer), // GatherRaymarchedLocalLightsClassified12
    ("7a071f906f98311b", Bound::Writer), // GatherRaymarchedLocalLightsClassified20
    ("7c1419b5888b6d38", Bound::Writer), // Gather_Classified_4
    ("7cd148448c6f5f5e", Bound::Screen), // ClearTileSingleRender
    ("84eafa50504bc9ef", Bound::Writer), // Gather_Classified_16
    ("85f8e9aba7fde2a6", Bound::Writer), // Gather_Classified_20
    ("87df99711607dd60", Bound::Writer), // Gather_Classified_19
    ("8a7b68076089f7a8", Bound::Writer), // Gather_Classified_17
    ("8bbcbda6008eaa37", Bound::Writer), // Gather_Classified_2
    ("8d0899ce5fcf72a7", Bound::Writer), // GatherRaymarchedLocalLightsClassified9
    ("90f66a7ce8cd6085", Bound::Writer), // Gather_Classified_7
    ("9146291b38ea9ce1", Bound::Cpu), // BatchCullInitArgs
    ("915ed81ea580a276", Bound::Writer), // Gather_Classified_3
    ("919bafe017d59512", Bound::Writer), // Gather_Classified_11
    ("95233550c259a69e", Bound::Writer), // GatherRaymarchedLocalLightsClassified31
    ("962a7cfc5520cf4f", Bound::Writer), // GatherRaymarchedLocalLightsClassified7
    ("982f3cccd5c04294", Bound::Writer), // ReconstructRaymarchClassifiedNoAlpha
    ("9c15f00bc28065f6", Bound::Writer), // GatherRaymarchedLocalLightsClassified0
    ("9c6637ef8c1f1d96", Bound::Writer), // Gather_Classified_13
    ("a76402b7158613cf", Bound::Writer), // Gather_Classified_23
    ("a9983f75e1e974a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified14
    ("aa1b3f9d32f16240", Bound::Screen), // FillTileSingleRender
    ("ab8bd5a9904baf76", Bound::Writer), // GatherRaymarchedLocalLightsClassified2
    ("b3077d23eaff71b8", Bound::Writer), // Gather_Classified_14
    ("b461734931c923ed", Bound::Writer), // GatherRaymarchedLocalLightsClassified18
    ("b4939788e50c1ed7", Bound::Writer), // Gather_Classified_12
    ("b90ad53ea8b086b0", Bound::Writer), // GatherRaymarchedLocalLightsClassified26
    ("bba90b2f0ff2eada", Bound::Writer), // Gather_Classified_9
    ("bc6ca78d5425c179", Bound::Writer), // Gather_Classified_1
    ("c33149466b5352ed", Bound::Writer), // Gather_Classified_28
    ("c5c4a7e31b5aa399", Bound::Writer), // GatherRaymarchedLocalLightsClassified27
    ("c7feccae4e01e454", Bound::Writer), // Gather_Classified_0
    ("ce30cb330ef34306", Bound::Writer), // Gather_Classified_10
    ("d1934235b4c1a802", Bound::Writer), // GatherRaymarchedLocalLightsClassified17
    ("d6328cc01ebc6026", Bound::Screen), // FillTileSingleRender_BoundsCheck
    ("d650520811a54b13", Bound::Screen), // ClearTileSingleRender_BoundsCheck
    ("d9978c76c746d809", Bound::Writer), // ReconstructRaymarchClassifiedFull
    ("dafaedf3b3cf3c09", Bound::Writer), // GatherRaymarchedLocalLightsClassified1
    ("db18772fff8e2c62", Bound::Writer), // Gather_Classified_21
    ("dd1a1a8167ae636e", Bound::Writer), // Gather_Classified_24
    ("df3aef23e6df0b24", Bound::Writer), // Gather_Classified_6
    ("e1efefa86dc88889", Bound::Writer), // ComputeTimestep
    ("e5008781a83e9e6d", Bound::Writer), // Gather_Classified_26
    ("e510f34f4e2abadb", Bound::Writer), // GatherRaymarchedLocalLightsClassified23
    ("e71c92f2a86c8760", Bound::Writer), // GatherRaymarchedLocalLightsClassified24
    ("e8dae012dd07a9ba", Bound::Cpu), // BatchCullMeshlets_ParaboloidShadows_Prev
    ("ede59e0c382bd4d9", Bound::Writer), // Gather_Classified_30
    ("fb251bdc3c450bd3", Bound::Writer), // GatherRaymarchedLocalLightsClassified25
    ("fc5e66f8f873d3bb", Bound::Cpu), // BatchCullMeshlets_Prev
    ("ff6fdf23ce0b9048", Bound::Screen), // SpatialFilter
];

/// More programs whose indirect dispatches are executed in parts: the trail map asks
/// 65,536 groups at any render size and both scattering passes pass 65,535 at high render
/// sizes. Without the split the groups past the limit were clamped away. On unless
/// `CMAC_SPLIT_MORE=0`. By hash, in order.
const OVER_V081: &[&str] = &[
    "0f303afc7d91c03a", // TrailMapBlitBlurCombineFade_indirect: 65,536 at any size
    "1a90e86251be0059", // IndirectApplyDiffusionInScattering: 58,320 at 2160p Quality, ~130,000 native
    "731a39171b568298", // IndirectApplyDiffusionInScattering_HeatHaze: as 1a90e86251be0059
];

/// Whether [`OVER_V081`] is split (`CMAC_SPLIT_MORE`, on unless `0`/`off`).
fn split_more() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(std::env::var("CMAC_SPLIT_MORE").as_deref().map(str::trim), Ok("0" | "off" | "false"))
    })
}

/// Whether an indirect dispatch of program `hash` is executed as the title
/// made it, and why: every program but those of [`OVER`] (and [`OVER_V081`]
/// while [`split_more`], and the reflections', `sized`). The size at the dispatch
/// may still say that one of those runs whole ([`BySize`]).
pub(crate) fn bounded(hash: &str) -> Option<Bound> {
    if OVER.binary_search(&hash).is_ok()
        || (split_more() && OVER_V081.binary_search(&hash).is_ok())
        || (sized::OVER_REFLECTIONS.binary_search(&hash).is_ok() && sized::split_reflections())
    {
        return None;
    }
    Some(BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).map_or(Bound::Unread, |i| BOUNDED[i].1))
}

/// Diagnostics: in `list`, before the execution of the record at `src` of a
/// program [`bounded`] exempts, one group of the clamp's pipeline that reads
/// the record and notes in the list's budget words whether a dimension
/// passes [`PART`] (word 7) and the largest x (word 8). It writes no record
/// and charges no budget: no barrier after it. The title's barrier that
/// orders the clamp's read of a record (`crate::barriers` `Read::widen`)
/// orders it. Replaces the list's compute root signature and pipeline
/// (callers bind theirs after). False, with nothing recorded, if the
/// record or the clamp is not there.
#[cfg(feature = "diagnostics")]
pub(crate) fn record_check(list: &HostList, (src, src_offset): (&ID3D12Resource, u64), tag: u32) -> bool {
    let Some(bytes) = validate_layout((2, 12, 1), src_offset, None) else { return false };
    // p12-s1 (`CMAC_AMD_W0_COUNTERS` on an AMD card): a named gather's check also counts its
    // groups, through a check pipeline of its own ([`tagged_check`]). Off: `None`, the stock
    // pipeline and the stock constants.
    let slot = crate::amd_speed::draw_indirect::check_slot(tag).filter(|_| tagged_check().is_some());
    let c = if slot.is_some() { tagged_check() } else { clamp() };
    let (Some(c), Some(budget)) = (c, list.budget()) else { return false };
    // SAFETY: a live D3D12 buffer resource.
    let base = unsafe { src.GetGPUVirtualAddress() };
    let (src_gpu, args_offset) = match src_offset.checked_add(bytes).filter(|&end| end <= u64::from(u32::MAX)) {
        Some(_) => (base, src_offset as u32),
        None => (base + src_offset, 0),
    };
    if !src_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    list.note_op(|| "check (ours, the group counts of a record executed as made by its count's bound)".to_owned());
    let constants = [2u32, 12, 1, args_offset, crate::amd_speed::draw_indirect::check_how(CHECK, slot), tag];
    // SAFETY: an open list; our root signature and pipeline; the record's
    // buffer and the list's budget words, live. Nothing is written but the
    // budget's words 7 and 8, by atomics.
    unsafe {
        let l = &list.list;
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        l.SetComputeRootUnorderedAccessView(4, budget);
        l.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, src_gpu);
        l.SetComputeRootShaderResourceView(2, src_gpu);
        // Not written in the check mode.
        l.SetComputeRootUnorderedAccessView(3, budget);
        l.Dispatch(1, 1, 1);
    }
    true
}

/// Diagnostics, p12-s1: the check pipeline that also counts a named gather's groups
/// (`crate::amd_speed::draw_indirect::check_source`), made at its first use; `None` if it
/// cannot be made (the stock check runs then, and nothing is counted).
#[cfg(feature = "diagnostics")]
fn tagged_check() -> Option<&'static Clamp> {
    static TAGGED: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    TAGGED
        .get_or_init(|| {
            let source = crate::amd_speed::draw_indirect::check_source(SOURCE)?;
            let device = &host()?.device;
            make_from(device, &source)
                .inspect_err(|e| tracing::warn!(error = %e, "w0 gather groups (p12-s1): no counting check pipeline"))
                .ok()
        })
        .as_ref()
}

/// p12-g2 (`CMAC_AMD_W0_COUNTERS` on an AMD card; the caller checks `w0::on()`): in `list`, before
/// the execution of the `max` dispatch records `stride` bytes apart at `src` (bounded by the count
/// at `count`, if the title gives one), one group of a pipeline of ours that counts the records
/// that run no group into the list's budget words (`crate::amd_speed::draw_indirect::empty`). It
/// writes no record and charges no budget: no barrier after it; the title's barrier to
/// execute-indirect, widened (`crate::barriers` `Read::widen`), orders its reads as it orders the
/// clamp's. Replaces the list's compute root signature and pipeline (callers bind theirs after).
/// Whether it was recorded; nothing is recorded where the pipeline, the budget or the layout is not
/// there. `pipeline` (the title's) and the render phase are noted for the window's line.
///
/// gaps-3 (2026-12-27): `kind` 0, 1 or 10 (a draw, an indexed draw, a mesh draw) counts the
/// records that draw nothing the same way, by kind and by render phase slot
/// (`empty::phase_slot`); 2 is a dispatch. The draw's graphics pipeline is bound again by the
/// caller (it clears its bound pipeline); a compute bind leaves the graphics root signature and
/// its arguments as they were.
pub(crate) fn empty_count(
    list: &HostList,
    kind: u32,
    (src, src_offset): (&ID3D12Resource, u64),
    (stride, max): (u32, u32),
    count: Option<(&ID3D12Resource, u64)>,
    pipeline: usize,
) -> bool {
    use crate::amd_speed::draw_indirect::empty;
    if let Some(draw) = empty::DrawKind::of(kind) {
        let slot = empty::phase_slot(crate::cutdiag::phase());
        let how = |counted| empty::draw_how(counted, slot);
        let recorded = record_empty_count(list, kind, (src, src_offset), (stride, max), count, how);
        empty::noted_draw(draw, recorded);
        return recorded;
    }
    if kind != 2 {
        return false;
    }
    let bucket = empty::bucket(crate::cutdiag::phase());
    let how = |counted| empty::how(counted, bucket);
    let recorded = record_empty_count(list, kind, (src, src_offset), (stride, max), count, how);
    empty::noted(bucket, pipeline, recorded);
    recorded
}

fn record_empty_count(
    list: &HostList,
    kind: u32,
    (src, src_offset): (&ID3D12Resource, u64),
    (stride, max): (u32, u32),
    count: Option<(&ID3D12Resource, u64)>,
    how: impl Fn(bool) -> u32,
) -> bool {
    let records = max.min(crate::amd_speed::draw_indirect::empty::MOST_RECORDS);
    if records == 0 {
        return false;
    }
    let Some(bytes) = validate_layout((kind, stride, records), src_offset, count.map(|(_, off)| off)) else { return false };
    let (Some(c), Some(budget)) = (empty_check(), list.budget()) else { return false };
    // SAFETY: a live D3D12 buffer resource.
    let base = unsafe { src.GetGPUVirtualAddress() };
    let (src_gpu, args_offset) = match src_offset.checked_add(bytes).filter(|&end| end <= u64::from(u32::MAX)) {
        Some(_) => (base, src_offset as u32),
        None => match base.checked_add(src_offset) {
            Some(rebased) => (rebased, 0),
            None => return false,
        },
    };
    let (count_gpu, counted, count_offset) = match count {
        Some((buf, off)) => {
            // SAFETY: a live D3D12 buffer resource.
            let base = unsafe { buf.GetGPUVirtualAddress() };
            match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                Some(_) => (base, true, off as u32),
                None => match base.checked_add(off) {
                    Some(rebased) => (rebased, true, 0),
                    None => return false,
                },
            }
        }
        None => (src_gpu, false, 0),
    };
    if !src_gpu.is_multiple_of(4) || !count_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    #[cfg(feature = "diagnostics")]
    list.note_op(|| "count (ours, p12-g2 / gaps-3: the records of an indirect dispatch or draw that run nothing)".to_owned());
    let how = how(counted);
    let constants = [kind, stride, records, args_offset, how, count_offset];
    // SAFETY: an open list; our root signature and pipeline; the record's and the count's buffers
    // and the list's budget words, live. Nothing is written but the budget's p12-g2 words, by
    // atomics.
    unsafe {
        let l = &list.list;
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        l.SetComputeRootUnorderedAccessView(4, budget);
        l.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, src_gpu);
        l.SetComputeRootShaderResourceView(2, count_gpu);
        // Not read or written by the count.
        l.SetComputeRootUnorderedAccessView(3, budget);
        l.Dispatch(1, 1, 1);
    }
    true
}

/// p12-g2: the pipeline that counts indirect dispatches' records with no group
/// (`crate::amd_speed::draw_indirect::empty::source`, the clamp's root signature), made at its first
/// use; `None` if it cannot be made (nothing is counted then).
fn empty_check() -> Option<&'static Clamp> {
    static EMPTY: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    EMPTY
        .get_or_init(|| {
            let device = &host()?.device;
            make_from(device, &crate::amd_speed::draw_indirect::empty::source())
                .inspect_err(|e| tracing::warn!(error = %e, "w0 empty indirect (p12-g2): no counting pipeline"))
                .ok()
        })
        .as_ref()
}

/// Diagnostics, from the budget words of a list's last run (word 7: exempt
/// records that asked more than [`PART`] groups in a dimension; word 8: the
/// largest x one asked; word 9: the tag of a program one of them was of,
/// its hash's first eight digits), since the last report.
#[cfg(feature = "diagnostics")]
pub(crate) static EXEMPT_ASKED: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The clamp into `list`'s scratch buffer `dst` from `at` bytes on, a place
/// no earlier clamp of the recording wrote (`HostList::indirect_slot`):
/// the scratch stays common, nothing orders the clamp's write after earlier
/// work (the title's barrier, widened, orders the record it reads), and one
/// global barrier orders it before the fetch.
#[allow(clippy::too_many_arguments)]
fn clamp_into_at(
    list: &HostList,
    c: &Clamp,
    (dst, at): (&ID3D12Resource, u64),
    budget: u64,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    how: u32,
) -> bool {
    let recorded = record_clamp_at(c, &list.list, (dst, at), budget, src, count, spec, how);
    if recorded {
        crate::barriers::groups::clamp_after(list, dst);
    }
    recorded
}

/// Records the clamp, the records written from `dst_at` bytes into `dst`,
/// with no barrier and no transition ([`record_passes`]). `how`:
/// [`IN_PARTS`], one dispatch in parts ([`bound_split`]); 0, not. False,
/// with nothing recorded, if the layout or the addresses do not fit the
/// clamp.
#[allow(clippy::too_many_arguments)]
fn record_clamp_at(
    c: &Clamp,
    l: &ID3D12GraphicsCommandList,
    (dst, dst_at): (&ID3D12Resource, u64),
    budget: u64,
    (src, src_offset): (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (kind, stride, records): (u32, u32, u32),
    how: u32,
) -> bool {
    let Some(bytes) = validate_layout(
        (kind, stride, records),
        src_offset,
        count.map(|(_, off)| off),
    ) else {
        return false;
    };
    // SAFETY: live D3D12 buffer resources.
    let (src_base, dst_gpu) = unsafe { (src.GetGPUVirtualAddress(), dst.GetGPUVirtualAddress() + dst_at) };
    if !src_base.is_multiple_of(4) || !dst_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    let (src_gpu, args_offset) = match src_offset
        .checked_add(bytes)
        .filter(|&end| end <= u64::from(u32::MAX))
    {
        Some(_) => (src_base, src_offset as u32),
        None => {
            let Some(rebased) = src_base.checked_add(src_offset) else {
                return false;
            };
            (rebased, 0)
        }
    };
    let (count_gpu, has_count, count_offset) = match count {
        Some((buf, off)) => {
            // SAFETY: a live D3D12 buffer resource.
            let base = unsafe { buf.GetGPUVirtualAddress() };
            if !base.is_multiple_of(4) {
                return false;
            }
            match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                Some(_) => (base, 1u32, off as u32),
                None => {
                    let Some(rebased) = base.checked_add(off) else {
                        return false;
                    };
                    (rebased, 1u32, 0u32)
                }
            }
        }
        None => (src_gpu, 0u32, 0u32),
    };
    let constants = [kind, stride, records, args_offset, has_count | how, count_offset];
    record_passes(c, l, budget, &[(src_gpu, count_gpu, dst_gpu, constants, records)]);
    true
}

/// One pass of the clamp: the source, count (or table) and destination
/// GPU addresses, its constants, and its records.
type Pass = (u64, u64, u64, [u32; 6], u32);

/// Records `passes` into `l`, the passes alone (the caller orders them,
/// [`clamp_into_at`]).
fn record_passes(c: &Clamp, l: &ID3D12GraphicsCommandList, budget: u64, passes: &[Pass]) {
    // Diagnostics: counted.
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::IndirectBounded, 1);
    // SAFETY: an open list; our root signature and pipeline; live source,
    // count, scratch destination, and budget buffers. `src` and `count` stay
    // in `COMMON` / `GENERIC_READ` via implicit buffer promotion, and the
    // scratch destination stays `COMMON`, as the host copies do.
    unsafe {
        let mut bound = false;
        for &(src_gpu, count_gpu, dst_gpu, constants, records) in passes {
            if records == 0 {
                continue;
            }
            if !bound {
                l.SetComputeRootSignature(&c.root);
                l.SetPipelineState(&c.pso);
                l.SetComputeRootUnorderedAccessView(4, budget);
                bound = true;
            }
            l.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, src_gpu);
            l.SetComputeRootShaderResourceView(2, count_gpu);
            l.SetComputeRootUnorderedAccessView(3, dst_gpu);
            l.Dispatch(records.div_ceil(64), 1, 1);
        }
    }
}

#[cfg(test)]
mod clamp_shader_tests {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::{Interface, PCSTR, s};

    use super::{IN_PARTS, SOURCE, make_for, record_clamp_at};

    #[test]
    fn clamp_shader_compiles_and_uses_group_aggregated_atomics() {
        assert!(SOURCE.contains("InterlockedAdd(budget[6], n, was)"));
        assert!(SOURCE.contains("InterlockedAdd(budget[5], changed_count, was)"));
        assert!(!SOURCE.contains("InterlockedAdd(budget[6], 1u"));
        assert!(!SOURCE.contains("InterlockedAdd(budget[5], 1u"));
        assert!(SOURCE.contains("if (c > BUDGET - total_cost) {\n                total_cost = BUDGET + 1u;\n                break;\n            }"));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                SOURCE.as_ptr().cast(),
                SOURCE.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(res.is_ok(), "indirect clamp shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    /// p12-s1: the check pipeline's source compiles, and is the stock source with the counting
    /// added in the check alone (the stock clamp keeps [`SOURCE`]).
    #[test]
    fn the_gathers_counting_check_compiles() {
        let source = crate::amd_speed::draw_indirect::check_source(SOURCE).expect("the anchor stands once in the stock source");
        assert!(source.len() > SOURCE.len());
        let at = SOURCE.find("InterlockedMax(budget[8], given.x, was);\n").unwrap() + 41;
        assert_eq!(&source[..at], &SOURCE[..at], "the same up to the check's last line");
        assert!(source.ends_with(&SOURCE[at..]), "and the same after the counting");
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: the source and the entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let said = errors.map(|e| {
            // SAFETY: the blob's own bytes.
            String::from_utf8_lossy(unsafe {
                std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())
            })
            .into_owned()
        });
        assert!(res.is_ok(), "the counting check did not compile: {res:?} {said:?}");
    }

    /// p12-g2: the counting pipeline's source compiles for the clamp's root signature's target.
    #[test]
    fn the_empty_dispatch_count_compiles() {
        let source = crate::amd_speed::draw_indirect::empty::source();
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: the source and the entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let said = errors.map(|e| {
            // SAFETY: the blob's own bytes.
            String::from_utf8_lossy(unsafe {
                std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize())
            })
            .into_owned()
        });
        assert!(res.is_ok(), "the empty dispatch count did not compile: {res:?} {said:?}");
        assert!(code.is_some_and(|b| unsafe { b.GetBufferSize() } > 0));
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn clamp_shader_executes_bit_exact_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device");
        let clamp = make_for(&device).expect("compile clamp pipeline");

        // Helper for a mapped shared UAV buffer (CPU write-back + GPU read/write).
        let make_shared = |bytes: u64| -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut buf: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
            unsafe {
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut buf,
                    )
                    .expect("CreateCommittedResource failed");
                let b = buf.unwrap();
                b.Map(0, None, Some(&mut ptr)).expect("Map failed");
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, bytes as usize);
                (b, ptr.cast::<u32>())
            }
        };

        // 1. Multi-group draw clamping fast path (70 records across 2 groups: 69 valid + 1 sentinel).
        let (src, src_p) = make_shared(4096);
        let (dst, dst_p) = make_shared(4096);
        let (budget, budget_p) = make_shared(256);
        // SAFETY: writing within the 4096-byte mapped src buffer (70 * 16 = 1120 bytes).
        unsafe {
            for i in 0..70u32 {
                let base = (i * 4) as usize;
                if i == 5 {
                    // Unfilled sentinel slot (>= 2^23) -> clamped to (0, 0), changed = true.
                    *src_p.add(base) = 1 << 24;
                    *src_p.add(base + 1) = 1;
                } else {
                    *src_p.add(base) = 100;
                    *src_p.add(base + 1) = 3;
                }
                *src_p.add(base + 2) = 7;
                *src_p.add(base + 3) = 11;
            }
        }

        // 1b. Single-group budget saturation slow path (deterministic lane order).
        let (ov_src, ov_src_p) = make_shared(256);
        let (ov_dst, ov_dst_p) = make_shared(256);
        let (ov_budget, ov_budget_p) = make_shared(256);
        // SAFETY: writing 4 draw records (64 bytes) and pre-seeding budget[0].
        unsafe {
            for i in 0..4u32 {
                let base = (i * 4) as usize;
                *ov_src_p.add(base) = if i == 3 { 0 } else { 500 };
                *ov_src_p.add(base + 1) = if i == 3 { 0 } else { 2 }; // cost = 1000 each
                *ov_src_p.add(base + 2) = i;
                *ov_src_p.add(base + 3) = i + 10;
            }
            // Room for 2,500 -> records 0 & 1 fit (2,000), record 2 overflows (1,000 > 500),
            // record 3 has cost 0 so still passes unchanged.
            *ov_budget_p.add(0) = (1u32 << 27) - 2_500;
        }

        // 2. Test compute split (IN_PARTS) for 115,200 groups in x.
        let (split_src, split_src_p) = make_shared(256);
        let (split_dst, split_dst_p) = make_shared(256);
        let (split_budget, split_budget_p) = make_shared(256);
        // SAFETY: writing 3 dwords into 256-byte buffer.
        unsafe {
            *split_src_p.add(0) = 115_200;
            *split_src_p.add(1) = 1;
            *split_src_p.add(2) = 1;
        }

        // 3. Test mesh indirect (rkind = 10) with 3 records: 2 valid (10, 50) + 1 invalid (0xFFFF_FFFF).
        let (mesh_src, mesh_src_p) = make_shared(256);
        let (mesh_dst, mesh_dst_p) = make_shared(256);
        let (mesh_budget, mesh_budget_p) = make_shared(256);
        // SAFETY: writing 9 dwords into 256-byte buffer.
        unsafe {
            *mesh_src_p.add(0) = 10;
            *mesh_src_p.add(1) = 1;
            *mesh_src_p.add(2) = 1;
            *mesh_src_p.add(3) = 50;
            *mesh_src_p.add(4) = 1;
            *mesh_src_p.add(5) = 1;
            *mesh_src_p.add(6) = u32::MAX;
            *mesh_src_p.add(7) = 1;
            *mesh_src_p.add(8) = 1;
        }

        // 4. Upper-bound saturation stress test: 64 active draw records each at the
        // max per-record draw cost (vertex_count = 1, instance_count = 1 << 26 -> cost = 2^26).
        // Combined with the source invariant check above, verifies that only the first 2
        // records (2 * 2^26 == BUDGET == 2^27) pass and records 2..64 are clamped to 0.
        let (wrap_src, wrap_src_p) = make_shared(4096);
        let (wrap_dst, wrap_dst_p) = make_shared(4096);
        let (wrap_budget, wrap_budget_p) = make_shared(256);
        // SAFETY: writing 64 * 16 = 1024 bytes into 4096-byte buffer.
        unsafe {
            for i in 0..64u32 {
                let base = (i * 4) as usize;
                *wrap_src_p.add(base) = 1;
                *wrap_src_p.add(base + 1) = 1u32 << 26;
                *wrap_src_p.add(base + 2) = i;
                *wrap_src_p.add(base + 3) = i + 1;
            }
        }

        // SAFETY: plain D3D12 command queue/list execution and fence sync.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .expect("CreateCommandList");

            assert!(record_clamp_at(
                &clamp,
                &list,
                (&dst, 0),
                budget.GetGPUVirtualAddress(),
                (&src, 0),
                None,
                (0, 16, 70),
                0,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&ov_dst, 0),
                ov_budget.GetGPUVirtualAddress(),
                (&ov_src, 0),
                None,
                (0, 16, 4),
                0,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&split_dst, 0),
                split_budget.GetGPUVirtualAddress(),
                (&split_src, 0),
                None,
                (2, 12, 1),
                IN_PARTS,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&mesh_dst, 0),
                mesh_budget.GetGPUVirtualAddress(),
                (&mesh_src, 0),
                None,
                (10, 12, 3),
                0,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&wrap_dst, 0),
                wrap_budget.GetGPUVirtualAddress(),
                (&wrap_src, 0),
                None,
                (0, 16, 64),
                0,
            ));

            list.Close().expect("Close");
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);

            // Verify Case 1 (70 draws across 2 groups: record 5 sentinel -> 0, all 69 valid preserved).
            assert_eq!((*dst_p.add(0), *dst_p.add(1), *dst_p.add(2), *dst_p.add(3)), (100, 3, 7, 11));
            assert_eq!((*dst_p.add(5 * 4), *dst_p.add(5 * 4 + 1)), (0, 0));
            assert_eq!((*dst_p.add(69 * 4), *dst_p.add(69 * 4 + 1)), (100, 3));
            assert_eq!(*budget_p.add(0), 69 * 300);
            assert_eq!(*budget_p.add(1), 0, "non-mesh dispatch must not touch largest_asked");
            assert_eq!(*budget_p.add(2), 0, "non-mesh dispatch must not touch all_asked");
            assert_eq!(*budget_p.add(5), 1, "only sentinel draw changed");
            assert_eq!(*budget_p.add(6), 70, "all 70 draw records counted");

            // Verify Case 1b (budget saturation slow path).
            assert_eq!((*ov_dst_p.add(0), *ov_dst_p.add(1)), (500, 2));
            assert_eq!((*ov_dst_p.add(4), *ov_dst_p.add(5)), (500, 2));
            assert_eq!((*ov_dst_p.add(8), *ov_dst_p.add(9)), (0, 0));
            assert_eq!((*ov_dst_p.add(12), *ov_dst_p.add(13)), (0, 0));
            assert_eq!(*ov_budget_p.add(0), 1u32 << 27, "budget should saturate cleanly");
            assert_eq!(*ov_budget_p.add(5), 1, "only record 2 overflowed");
            assert_eq!(*ov_budget_p.add(6), 4, "all 4 records counted");

            // Verify Case 2 (compute split: 65535 + 49665 = 115200).
            assert_eq!((*split_dst_p.add(0), *split_dst_p.add(1), *split_dst_p.add(2)), (65_535, 1, 1));
            assert_eq!((*split_dst_p.add(3), *split_dst_p.add(4), *split_dst_p.add(5)), (49_665, 1, 1));
            assert_eq!(*split_budget_p.add(0), 115_200 * 64);
            assert_eq!(*split_budget_p.add(5), 0);
            assert_eq!(*split_budget_p.add(6), 1);

            // Verify Case 3 (mesh: 10 + 50 valid, u32::MAX clamped to 0).
            assert_eq!((*mesh_dst_p.add(0), *mesh_dst_p.add(1), *mesh_dst_p.add(2)), (10, 1, 1));
            assert_eq!((*mesh_dst_p.add(3), *mesh_dst_p.add(4), *mesh_dst_p.add(5)), (50, 1, 1));
            assert_eq!((*mesh_dst_p.add(6), *mesh_dst_p.add(7), *mesh_dst_p.add(8)), (0, 0, 0));
            assert_eq!(*mesh_budget_p.add(0), 60 * 128);
            assert_eq!(*mesh_budget_p.add(1), 50, "largest_asked = 50");
            assert_eq!(*mesh_budget_p.add(2), 60, "all_asked = 10 + 50");
            assert_eq!(*mesh_budget_p.add(5), 1, "1 mesh sentinel record changed");
            assert_eq!(*mesh_budget_p.add(6), 3, "all 3 mesh records counted");

            // Verify Case 4 (64 * 2^26 upper-bound saturation stress test: only records 0 and 1 fit).
            for i in 0..64usize {
                let expected = if i < 2 { (1, 1u32 << 26) } else { (0, 0) };
                assert_eq!(
                    (*wrap_dst_p.add(i * 4), *wrap_dst_p.add(i * 4 + 1)),
                    expected,
                    "record {i} mismatch in 64x2^26 upper-bound saturation test"
                );
            }
            assert_eq!(*wrap_budget_p.add(0), 1u32 << 27, "budget must saturate at BUDGET");
            assert_eq!(*wrap_budget_p.add(5), 62, "records 2..64 (62 records) must be clamped");
            assert_eq!(*wrap_budget_p.add(6), 64, "all 64 records counted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `GROUPS` of the shader.
    const GROUPS: u32 = 1 << 20;

    /// The groups in x of the records the clamp writes in parts for a
    /// dispatch of `given` groups (one in y and z), as `SOURCE` makes
    /// them: the request whole while the parts hold it, its first [`PART`] groups
    /// over that, and nothing where no picture asks as many ([`GROUPS`], 2026-12-25).
    fn parts(given: u32) -> [u32; SPLIT as usize] {
        const HELD: u32 = SPLIT * PART;
        let x = match given {
            0..=HELD => given,
            _ if given <= GROUPS => PART,
            _ => 0,
        };
        std::array::from_fn(|part| x.saturating_sub(part as u32 * PART).min(PART))
    }

    /// Waste hunt 4 (`CMAC_AMD_CLAMP_AHEAD`), the record compare: the records of a group clamped
    /// back to back at its first clamp, before one wait (`super::bound_split_ahead`), are byte for
    /// byte the records clamped each at its own time with a wait after each (`super::bound_split`
    /// today), with the same budget words (spent, records changed, records counted); and a record
    /// written on the card after the clamps ahead (with a barrier, which ends the group in the
    /// engine) is not what was clamped ahead, which is why such a clamp is made again.
    #[test]
    #[ignore = "requires a D3D12 device"]
    fn records_clamped_ahead_match_records_clamped_at_their_own_time() {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::Interface as _;

        use super::{IN_PARTS, make_for, record_clamp_at};
        const UNTOUCHED: u32 = 0xdead_beef;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device");
        let clamp = make_for(&device).expect("compile clamp pipeline");
        let make_shared = |bytes: u64, fill: u32| -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut buf: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
            unsafe {
                device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buf)
                    .expect("CreateCommittedResource failed");
                let b = buf.unwrap();
                b.Map(0, None, Some(&mut ptr)).expect("Map failed");
                std::slice::from_raw_parts_mut(ptr.cast::<u32>(), bytes as usize / 4).fill(fill);
                (b, ptr.cast::<u32>())
            }
        };
        // Dispatch records as the title's writers leave them: under, at and over a part, the
        // reflections' sizes, past what the parts hold, slots never filled, other y and z.
        let records: [[u32; 3]; 14] = [
            [0, 1, 1],
            [1, 1, 1],
            [2_304, 1, 1],
            [65_535, 1, 1],
            [65_536, 1, 1],
            [115_200, 1, 1],
            [129_600, 1, 1],
            [259_200, 1, 1],
            [262_140, 1, 1],
            [262_141, 1, 1],
            [u32::MAX, u32::MAX, u32::MAX],
            [300, 2, 3],
            [10, 65_535, 1],
            [10, 65_536, 1],
        ];
        const STRIDE: u64 = 16;
        let n = records.len() as u64;
        let (src, src_p) = make_shared(STRIDE * (n + 1), 0);
        // SAFETY: n records of 3 words, 16 bytes apart, inside the buffer.
        unsafe {
            for (k, r) in records.iter().enumerate() {
                for (w, &v) in r.iter().enumerate() {
                    *src_p.add(k * 4 + w) = v;
                }
            }
            // A record the card writes after the clamps ahead (the negative control's source).
            for (w, v) in [7_000u32, 1, 1].into_iter().enumerate() {
                *src_p.add(n as usize * 4 + w) = v;
            }
        }
        let place = u64::from(SPLIT) * PART_BYTES;
        let (today, today_p) = make_shared(place * n, UNTOUCHED);
        let (ahead, ahead_p) = make_shared(place * n, UNTOUCHED);
        let (again, again_p) = make_shared(place, UNTOUCHED);
        let (today_budget, today_budget_p) = make_shared(256, 0);
        let (ahead_budget, ahead_budget_p) = make_shared(256, 0);
        let (spare_budget, _) = make_shared(256, 0);
        let uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
            },
        };
        let spec = (2, 12, 1);
        // SAFETY: plain D3D12 command queue and list execution and fence sync; every buffer lives to the end.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("CreateCommandList");
            // Today: each record clamped at its own time, a wait after each.
            for k in 0..n {
                assert!(record_clamp_at(
                    &clamp,
                    &list,
                    (&today, k * place),
                    today_budget.GetGPUVirtualAddress(),
                    (&src, k * STRIDE),
                    None,
                    spec,
                    IN_PARTS,
                ));
                list.ResourceBarrier(std::slice::from_ref(&uav));
            }
            // Ahead: the first clamp and every later one back to back, one wait behind them.
            for k in 0..n {
                assert!(record_clamp_at(
                    &clamp,
                    &list,
                    (&ahead, k * place),
                    ahead_budget.GetGPUVirtualAddress(),
                    (&src, k * STRIDE),
                    None,
                    spec,
                    IN_PARTS,
                ));
            }
            list.ResourceBarrier(std::slice::from_ref(&uav));
            // The card writes record 5 after the clamps ahead (a pass of ours writing the record in
            // place, with a barrier before its read), and it is clamped again.
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&src, 5 * STRIDE),
                spare_budget.GetGPUVirtualAddress(),
                (&src, n * STRIDE),
                None,
                (2, 12, 1),
                0,
            ));
            list.ResourceBarrier(std::slice::from_ref(&uav));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&again, 0),
                spare_budget.GetGPUVirtualAddress(),
                (&src, 5 * STRIDE),
                None,
                spec,
                IN_PARTS,
            ));
            list.Close().expect("Close");
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence.SetEventOnCompletion(1, event).expect("SetEventOnCompletion");
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);

            let words = (place * n / 4) as usize;
            let today_w = std::slice::from_raw_parts(today_p, words);
            let ahead_w = std::slice::from_raw_parts(ahead_p, words);
            let mismatches = today_w.iter().zip(ahead_w).filter(|(a, b)| a != b).count();
            assert_eq!(mismatches, 0, "records clamped ahead differ from those clamped at their own time");
            assert!(!today_w.contains(&UNTOUCHED), "every part of every place written");
            // Spot checks of what the parts hold.
            let at = |k: usize, part: usize| &today_w[k * 12 + part * 3..k * 12 + part * 3 + 3];
            assert_eq!(at(5, 0), [65_535, 1, 1]);
            assert_eq!(at(5, 1), [49_665, 1, 1]);
            for part in 0..SPLIT as usize {
                assert_eq!(at(0, part)[0], 0, "an empty record runs empty");
            }
            // The same budget words: spent, records changed, records counted.
            for word in [0, 5, 6] {
                assert_eq!(*today_budget_p.add(word), *ahead_budget_p.add(word), "budget word {word}");
            }
            assert_eq!(*ahead_budget_p.add(6), n as u32);
            // The negative control: what the card wrote after is not what was clamped ahead.
            let again_w = std::slice::from_raw_parts(again_p, 12);
            assert_eq!(&again_w[..3], [7_000, 1, 1]);
            assert_ne!(&again_w[..], &ahead_w[5 * 12..6 * 12]);
        }
    }

    #[test]
    fn shader_splits_as_the_host_executes() {
        // The shader has the count of parts and the size of one as its own
        // text; the host executes `SPLIT` records of at most `PART` groups.
        assert!(SOURCE.contains(&format!("static const uint SPLIT = {SPLIT};")));
        assert!(SOURCE.contains(&format!("given.x <= SPLIT * {PART}u")));
        assert!(SOURCE.contains("static const uint GROUPS = 1u << 20;") && SOURCE.contains("given.x > GROUPS"));
        assert!(SOURCE.contains(&format!("min(groups.x - before, {PART}u)")));
    }

    #[test]
    fn parts_hold_the_final_gather_at_every_render_size() {
        // 8 groups for each 16x16 tile: 115,200, 153,920 and 259,200, and
        // at the ultrawide outputs the title renders whole, 154,800 and
        // 230,400.
        for (width, height) in [(2560, 1440), (2960, 1664), (3840, 2160), (3440, 1440), (5120, 1440)] {
            let groups = (width / 16) * (height / 16) * 8;
            assert!(groups <= SPLIT * PART, "{width}x{height}: {groups} groups");
        }
    }

    #[test]
    fn every_group_runs_once_while_the_parts_hold_the_dispatch() {
        // Around what two parts held (131,070), the final gather at
        // 2960x1664 and 3840x2160, and the most the parts hold.
        for given in [0, 1, PART, PART + 1, 131_070, 131_071, 153_920, 259_200, SPLIT * PART] {
            let parts = parts(given);
            assert_eq!(parts.iter().sum::<u32>(), given);
            assert!(parts.iter().all(|&x| x <= PART));
            // Each part starts where the one before it ends: none follows
            // a part that is not full.
            assert!(parts.windows(2).all(|pair| pair[1] == 0 || pair[0] == PART), "{given}: {parts:?}");
        }
        // Over what the parts hold, the first runs alone.
        let over = parts(SPLIT * PART + 1);
        assert_eq!((over[0], over[1..].iter().sum::<u32>()), (PART, 0));
        // And what no picture asks (603,874,991 in a player's log) does not run.
        for given in [GROUPS + 1, 603_874_991, u32::MAX] {
            assert_eq!(parts(given), [0; SPLIT as usize]);
        }
    }

    /// The records [`bound_split`] has the card write for a dispatch of
    /// `given` groups in x (one in y and z): recorded into a host list as
    /// a title's dispatch is, run, and copied back.
    fn records_on_the_card(host: &crate::host::Host, given: u32) -> [[u32; 3]; SPLIT as usize] {
        const BYTES: u64 = SPLIT as u64 * PART_BYTES;
        let (src, data) = host.upload_buffer(crate::hostmem::Pool::Upload, PART_BYTES).expect("upload buffer");
        // SAFETY: the upload buffer is mapped and holds one record.
        unsafe { data.cast::<[u32; 3]>().write_unaligned([given, 1, 1]) };
        let clamp = host.new_list().unwrap();
        let (dst, at) = bound_split(&clamp, (&src, 0)).expect("the clamp was recorded");
        clamp.close();
        host.execute(&[&clamp]);
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: a readback buffer of the records' size on the live device.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: BYTES,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut back,
                )
                .unwrap();
        }
        let back = back.unwrap();
        // A list of its own: the clamp's has run, and the scratch buffer
        // is in the common state again.
        let copy = host.new_list().unwrap();
        // SAFETY: an open list; both buffers live and hold `BYTES` there.
        unsafe { copy.list.CopyBufferRegion(&back, 0, &dst, at, BYTES) };
        copy.close();
        host.execute(&[&copy]);
        let mut records = [[0u32; 3]; SPLIT as usize];
        // SAFETY: the copy has run; the mapping holds `BYTES` bytes, as
        // `records` does.
        unsafe {
            let mut mapped = std::ptr::null_mut();
            back.Map(0, None, Some(&mut mapped)).unwrap();
            std::ptr::copy_nonoverlapping(mapped.cast::<u8>(), records.as_mut_ptr().cast::<u8>(), BYTES as usize);
            back.Unmap(0, None);
        }
        clamp.release();
        copy.release();
        records
    }

    #[test]
    fn oversized_scattering_and_trail_passes_split_in_parts() {
        assert!(OVER_V081.windows(2).all(|pair| pair[0] < pair[1]));
        for hash in OVER_V081 {
            assert!(OVER.binary_search(hash).is_err(), "{hash} is in both lists");
            assert!(BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)).is_err(), "{hash}");
            if split_more() {
                assert_eq!(bounded(hash), None, "{hash}");
            }
        }
    }

    #[test]
    #[ignore = "requires D3D12: the card runs the clamp"]
    fn the_card_writes_every_group_into_one_part() {
        let host = crate::host::host().expect("a D3D12 host");
        // Around what two parts held, the final gather at 2960x1664 and
        // 3840x2160, the most the parts hold, and one group over it.
        for given in [131_070, 131_071, 153_920, 259_200, SPLIT * PART, SPLIT * PART + 1, GROUPS + 1, 603_874_991] {
            let records = records_on_the_card(host, given);
            assert_eq!(records.map(|record| record[0]), parts(given), "{given} groups: {records:?}");
            let one = if given <= GROUPS { 1 } else { 0 };
            assert!(records.iter().all(|record| record[1..] == [one, one]), "{given} groups: {records:?}");
        }
    }
}
