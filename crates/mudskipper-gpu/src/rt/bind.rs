//! Binding the host-built structures to the replacement programs and
//! turning them on (`plan-dxr-port.md`, phase 6; ported from larp
//! `larp-gpu\src\draw.rs` and `rt.rs`, GPL-3.0-or-later). AMD cards only,
//! behind `MUD_RT_HOST=1`: with it unset no pipeline has a plan of host ray
//! tracing's (`super::contract::StagePlan`), and nothing here is reached.
//!
//! A bind of a replaced stage (`crate::draw`'s bind, [`stage`]) gives the
//! root views of its plan, after the translation's:
//!
//! - `t<248 + k> space1`: the host top level the title's structure view `k`
//!   names (the view at the table and dword of the plan's
//!   `structure_user`), found by its address (`super::builds::bind`); the
//!   empty top level for an address with none yet. The list holds the top
//!   level, its bottom levels and their copies of positions until it is
//!   reset.
//! - `t252`, the table lists: the view heap's own ([`lists`]), a dword per
//!   slot naming the slot a replacement reads for it, the slot itself or
//!   its raw twin where it has one (`MUD_RAW_VIEWS`).
//! - `t253`, the raw views' shifts: zeros (Mudskipper's raw twins begin at
//!   the title's view), but [`super::contract::SHIFT_STRUCTURE`] at a view
//!   heap slot that shows a built host structure ([`mark`],
//!   `MUD_RT_STRUCTURE_MARK`, on unless `0`; larp-amd 67fafdb: replacements
//!   that pick a structure by a slot a light record names trace only a
//!   marked slot, as tracing any other view removed the device at the
//!   world's first frames).
//! - `u<248 + k>`, the instance array of the top level bound at `t<248 +
//!   k>`; `u252` the counters (the replacements' own statistics, never
//!   read); `u254` the positions' pool.
//!
//! A program that picks structures from the view heap reads the slots the
//! title wrote structure views to. Each such slot is made a real structure
//! view ([`structure_view`]): of the host top level there once the list
//! that first built it has run, else of the empty one; the slots of the
//! title's heap are noted ([`slot_made`]) and shown again at the bind of
//! such a program where what they should show changed, and the list holds
//! what they show ([`heap_slots`]).
//!
//! Nothing draws wrong silently: a draw or dispatch that cannot be bound
//! as its program needs is skipped and counted by reason ([`Skip`]), and so
//! is every draw or dispatch of a program that walks structures with its
//! translation and has no replacement ([`skipped`]): nothing builds the
//! console's structures it would walk. The recorder's line ([`tick`]) says
//! both, with the structures bound.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use super::builds::{self, Structure};
use super::contract::StagePlan;

/// Bytes of the counters' buffer (`u252`): the replacements that read
/// positions count from byte 34,000 on (larp's `POSITION_COUNTS_AT`, 16
/// dwords), and a root view has no bounds.
const COUNTS_BYTES: u64 = 64 << 10;

/// Dwords of the table lists and the shifts: every slot of a host view heap
/// and of its raw twins (2^22), as a computed index may name either.
pub(crate) const LIST_DWORDS: u32 = 1 << 22;

/// Why a draw or dispatch of host ray tracing's is skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Skip {
    /// Its program walks structures with its translation and has no
    /// replacement: nothing builds what it would walk.
    Unreplaced,
    /// The builds do not answer the title's builder (its hooks not placed,
    /// or the builder not set up): no structure to bind.
    NoBuilds,
    /// It reads positions and there is no positions' pool (a card of 10 GB
    /// or less, or the pool could not be made).
    NoPool,
    /// It reads table lists and the bound view heap has none.
    NoLists,
    /// The counters' or the shifts' buffer could not be made.
    NoBuffers,
}

impl Skip {
    const ALL: [Skip; 5] = [Skip::Unreplaced, Skip::NoBuilds, Skip::NoPool, Skip::NoLists, Skip::NoBuffers];

    fn name(self) -> &'static str {
        match self {
            Skip::Unreplaced => "walks without a replacement",
            Skip::NoBuilds => "no builds",
            Skip::NoPool => "no positions pool",
            Skip::NoLists => "no table lists",
            Skip::NoBuffers => "no counters or shifts",
        }
    }
}

/// The counts since the recorder's last line, and since the start.
struct Counts {
    run: AtomicU64,
    skipped: [AtomicU64; Skip::ALL.len()],
    skipped_all: [AtomicU64; Skip::ALL.len()],
    bound_host: AtomicU64,
    bound_empty: AtomicU64,
    heap_rewritten: AtomicU64,
    /// Of `run`, those of lifted programs (`super::lift`, `MUD_RT_LIFT`).
    lifted: AtomicU64,
}

static COUNTS: Counts = Counts {
    run: AtomicU64::new(0),
    skipped: [const { AtomicU64::new(0) }; Skip::ALL.len()],
    skipped_all: [const { AtomicU64::new(0) }; Skip::ALL.len()],
    bound_host: AtomicU64::new(0),
    bound_empty: AtomicU64::new(0),
    heap_rewritten: AtomicU64::new(0),
    lifted: AtomicU64::new(0),
};

/// A draw or dispatch skipped for `why`: counted, the first of each reason
/// said with its program.
fn skip(why: Skip, what: &str) {
    COUNTS.skipped[why as usize].fetch_add(1, Relaxed);
    if COUNTS.skipped_all[why as usize].fetch_add(1, Relaxed) == 0 {
        tracing::warn!(
            program = what,
            why = why.name(),
            "host ray tracing: a draw or dispatch is skipped (counted on the recorder's line); the first of this reason"
        );
    }
    tick();
}

/// Draws and dispatches skipped for `why` since the start.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn skipped_count(why: Skip) -> u64 {
    COUNTS.skipped_all[why as usize].load(Relaxed)
}

/// Whether a draw or dispatch of `p` is skipped before it is bound: a stage
/// of it walks structures with its translation and has no replacement
/// (`StagePlan::walks_unreplaced`). Counted. One flag with host ray tracing
/// off.
pub(crate) fn skipped(p: &crate::pipeline::host::HostPipeline) -> bool {
    skips(p.rt_skips, &p.name)
}

/// [`skipped`] for a pipeline whose flag is `walks_unreplaced`, named `name`.
fn skips(walks_unreplaced: bool, name: &str) -> bool {
    if !walks_unreplaced {
        return false;
    }
    skip(Skip::Unreplaced, name);
    true
}

/// A root view of ours a bind sets: root parameter, whether it is a UAV
/// (else an SRV), card address.
pub(crate) type RootView = (u32, bool, u64);

/// The root views of a replaced stage of plan `plan` (program `hash`) on
/// `list`, with `heap` the bound view heap and `view` the title address of
/// the view at a table's dword (0 for none); `None` (skipped and counted)
/// where the bind cannot give what the program reads.
pub(crate) fn stage(
    list: &crate::host::HostList,
    plan: &StagePlan,
    hash: &str,
    heap: Option<&crate::descriptor::host::HostHeap>,
    view: &dyn Fn(u8, u32) -> u64,
) -> Option<Vec<RootView>> {
    let refuse = |why| {
        skip(why, hash);
        None
    };
    if builds::empty_gpu().is_none() {
        return refuse(Skip::NoBuilds);
    }
    let lists = match plan.lists {
        Some(_) => match heap.and_then(crate::descriptor::host::HostHeap::rt_lists_gpu) {
            Some(gpu) => Some(gpu),
            None => return refuse(Skip::NoLists),
        },
        None => None,
    };
    let pool = if plan.pool.is_some() || !plan.instances.is_empty() {
        match super::sparse::positions() {
            Some((_, gpu, _)) => Some(gpu),
            None => return refuse(Skip::NoPool),
        }
    } else {
        None
    };
    let (counts, shifts) = if plan.counts.is_some() || plan.shifts.is_some() {
        match buffers() {
            Some(b) => (Some(b.counts_gpu), Some(b.shifts_gpu)),
            None => return refuse(Skip::NoBuffers),
        }
    } else {
        (None, None)
    };
    let Some(out) = root_views(plan, [lists, shifts, counts, pool], view, |name| builds::bind(list, name)) else {
        return refuse(Skip::NoBuilds);
    };
    if plan.heap_structures {
        heap_slots(list);
    }
    COUNTS.run.fetch_add(1, Relaxed);
    if plan.lifted {
        COUNTS.lifted.fetch_add(1, Relaxed);
    }
    tick();
    Some(out)
}

/// The root views of `plan` ([`stage`]): `shared` the card addresses of the
/// table lists, the shifts, the counters and the positions' pool (each
/// given where the plan reads it), `view` the title address of the view at
/// a table's dword, `bind` the top level a title address names (held by
/// the list). `None` where `bind` does not answer.
fn root_views(
    plan: &StagePlan,
    shared: [Option<u64>; 4],
    view: &dyn Fn(u8, u32) -> u64,
    mut bind: impl FnMut(u64) -> Option<builds::Bound>,
) -> Option<Vec<RootView>> {
    let mut out = Vec::with_capacity(plan.structures.len() + plan.instances.len() + 4);
    // Each structure view's top level, and its instance array, from one
    // look-up.
    let mut bound = [None; super::replace::RTAS_VIEWS as usize];
    let ks = plan.structures.iter().chain(&plan.instances).map(|&(k, _)| usize::from(k));
    for k in ks {
        if bound[k].is_some() {
            continue;
        }
        let name = plan.structure_user[k].map_or(0, |(slot, dword)| view(slot, dword));
        let b = bind(name)?;
        (if b.host { &COUNTS.bound_host } else { &COUNTS.bound_empty }).fetch_add(1, Relaxed);
        bound[k] = Some(b);
    }
    for &(k, param) in &plan.structures {
        out.push((param, false, bound[usize::from(k)].map_or(0, |b| b.gpu)));
    }
    for &(k, param) in &plan.instances {
        out.push((param, true, bound[usize::from(k)].map_or(0, |b| b.array)));
    }
    let [lists, shifts, counts, pool] = shared;
    for (param, uav, gpu) in [(plan.lists, false, lists), (plan.shifts, false, shifts), (plan.counts, true, counts), (plan.pool, true, pool)] {
        if let (Some(param), Some(gpu)) = (param, gpu) {
            out.push((param, uav, gpu));
        }
    }
    Some(out)
}

/// The buffers every replaced program shares.
struct Buffers {
    /// The counters (`u252`), on the card in unordered access for good.
    _counts: super::sparse::Whole,
    counts_gpu: u64,
    /// The shifts (`t253`): [`LIST_DWORDS`] zeros, in memory the card reads,
    /// and the marks of the slots showing a structure ([`mark`]).
    _shifts: ID3D12Resource,
    shifts_gpu: u64,
    /// The shifts' mapping, for [`mark`].
    shifts_at: *mut u32,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Buffers {}
// SAFETY: as above.
unsafe impl Sync for Buffers {}

/// The shared buffers, made at the first bind that needs them; `None`
/// (said) where they cannot be.
fn buffers() -> Option<&'static Buffers> {
    static MADE: OnceLock<Option<Buffers>> = OnceLock::new();
    MADE.get_or_init(|| {
        let made = (|| {
            let host = crate::host::host()?;
            let counts = super::sparse::Whole::new(
                &host.device,
                COUNTS_BYTES,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                super::sparse::Class::Work,
            )?;
            crate::host::name(counts.resource(), || "host ray tracing: the replacements' counters".to_owned());
            let bytes = u64::from(LIST_DWORDS) * 4;
            let (shifts, data) = host.gpu_upload_buffer(bytes).or_else(|| host.upload_buffer(bytes))?;
            // SAFETY: the buffer's whole mapping; a live buffer.
            let (counts_gpu, shifts_gpu) = unsafe {
                std::ptr::write_bytes(data, 0, bytes as usize);
                (counts.resource().GetGPUVirtualAddress(), shifts.GetGPUVirtualAddress())
            };
            crate::host::name(&shifts, || "host ray tracing: raw views' shifts (zeros)".to_owned());
            Some(Buffers { _counts: counts, counts_gpu, _shifts: shifts, shifts_gpu, shifts_at: data.cast() })
        })();
        if made.is_none() {
            tracing::warn!("host ray tracing: the replacements' counters or shifts could not be made; their programs are skipped");
        }
        made
    })
    .as_ref()
}

/// Whether the structure mark is written (`MUD_RT_STRUCTURE_MARK`; on
/// unless `0` or `off`, read once). Only reached with host ray tracing on.
fn marks() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !std::env::var("MUD_RT_STRUCTURE_MARK").is_ok_and(|v| matches!(v.trim(), "0" | "off"));
        tracing::info!(on, "host ray tracing: structure slots marked in the shifts (MUD_RT_STRUCTURE_MARK)");
        on
    })
}

/// The shifts' dword for view heap slot `index`: [`SHIFT_STRUCTURE`] where
/// it shows a built structure (`structure`), 0 otherwise.
///
/// [`SHIFT_STRUCTURE`]: super::contract::SHIFT_STRUCTURE
fn shift_of(structure: bool) -> u32 {
    if structure { super::contract::SHIFT_STRUCTURE } else { 0 }
}

/// Marks view heap slot `index` in the shifts (`t253`) as showing a built
/// structure or not ([`shift_of`]). The dword is written before any list
/// that reads the slot is submitted; a slot past the table is left alone.
fn mark(index: u32, structure: bool) {
    if index >= LIST_DWORDS || !marks() {
        return;
    }
    let Some(b) = buffers() else { return };
    // SAFETY: `index` is within the mapping's LIST_DWORDS dwords, which live
    // as long as the buffers (for the run); a dword store.
    unsafe { b.shifts_at.add(index as usize).write_volatile(shift_of(structure)) };
}

// ---- the view heap's structure views ----

/// `D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE`, as a view's
/// description words hold it.
const STRUCTURE: u32 = D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE.0 as u32;

/// The title address of the top level a view's description (`desc`, the
/// title's words) names, if it is a structure view.
fn named(desc: Option<&[u32; 10]>) -> Option<u64> {
    let d = desc.filter(|d| d[1] == STRUCTURE)?;
    Some(u64::from(d[4]) | u64::from(d[5]) << 32)
}

/// Writes a structure view of the top level at `gpu` at `at`.
fn write_view(gpu: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> bool {
    let Some(host) = crate::host::host() else { return false };
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: gpu },
        },
    };
    // SAFETY: a slot of a heap of ours; a structure view names no resource.
    unsafe { host.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), at) };
    true
}

/// For a view of the title's being made at `at` (`crate::descriptor::host`):
/// with host ray tracing on and `desc` a structure view's, a real structure
/// view of what the slot is to show ([`builds::shown`]), and whether it was
/// made (`false`: the builds do not answer, the slot is made null). `None`
/// for any other view, or with host ray tracing off: one flag.
pub(crate) fn structure_view(desc: Option<&[u32; 10]>, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<bool> {
    if !super::contract::on() {
        return None;
    }
    let name = named(desc)?;
    Some(builds::shown(name).is_some_and(|(gpu, _)| write_view(gpu, at)))
}

/// A slot of the title's view heap showing a structure view.
struct Shown {
    /// The heap, held so no other heap is made where it was.
    _heap: ID3D12DescriptorHeap,
    /// The slot's descriptor, and its index in the heap (its shifts dword).
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    index: u32,
    /// The title's record at the slot (its handle and key), to tell that the
    /// title wrote another view there since.
    handle: u64,
    key: u64,
    /// The title address of the top level it names, the card address it
    /// shows and the structure, held.
    name: u64,
    gpu: u64,
    held: Option<Arc<Structure>>,
}

// SAFETY: D3D12 objects are free-threaded; the handle is a plain address.
unsafe impl Send for Shown {}

/// The slots showing structure views, by the slot's descriptor address.
static SHOWN: Mutex<Option<HashMap<usize, Shown>>> = Mutex::new(None);

/// Slot `index` (`at`) of the title's view heap `heap` was made from the
/// title's record at `handle` (key `key`, as `HostHeap::mirror` names it)
/// showing `view`: noted if it is a structure view, let go of otherwise,
/// and marked in the shifts as showing a built structure or not ([`mark`]).
/// Called with host ray tracing on only.
pub(crate) fn slot_made(
    view: &crate::descriptor::View,
    heap: &ID3D12DescriptorHeap,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    index: u32,
    handle: u64,
    key: u64,
) {
    let name = match view {
        crate::descriptor::View::Shader(_, desc) => named(desc.as_ref()),
        _ => None,
    };
    let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let map = shown.get_or_insert_with(HashMap::new);
    match name {
        Some(name) => {
            let (gpu, held) = builds::shown(name).unwrap_or((0, None));
            // (Written again: a slot made from this thread's cache of made
            // views shows what the view showed when the cache made it.)
            let built = gpu != 0 && write_view(gpu, at);
            mark(index, built);
            map.insert(at.ptr, Shown { _heap: heap.clone(), at, index, handle, key, name, gpu, held });
        }
        None => {
            mark(index, false);
            map.remove(&at.ptr);
        }
    }
}

/// The record key at the title's descriptor `handle` (as
/// `HostHeap::mirror` reads it), if it can be read.
fn key_at(handle: u64) -> Option<u64> {
    let mut words = [0u8; 12];
    if !crate::host::read_into(handle as *const u8, &mut words) {
        return None;
    }
    let i = u32::from_le_bytes(words[4..8].try_into().ok()?);
    let generation = u32::from_le_bytes(words[8..12].try_into().ok()?);
    Some(u64::from(generation) << 32 | u64::from(i))
}

/// At a bind of a program that picks structures from the view heap: each
/// noted slot whose title record is still the one it was made from shows
/// what it is to show now (made again where that changed: the top level's
/// first build ran, or it ended), and `list` holds what every slot shows
/// until it is reset. The others are let go of (their slots are made again
/// from the title's new records when read).
fn heap_slots(list: &crate::host::HostList) {
    let mut held: Vec<Arc<Structure>> = Vec::new();
    {
        let mut shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        let Some(map) = shown.as_mut() else { return };
        map.retain(|_, s| key_at(s.handle) == Some(s.key));
        for s in map.values_mut() {
            let Some((gpu, now)) = builds::shown(s.name) else { continue };
            if gpu != s.gpu && write_view(gpu, s.at) {
                s.gpu = gpu;
                mark(s.index, gpu != 0);
                COUNTS.heap_rewritten.fetch_add(1, Relaxed);
            }
            s.held = now;
            held.extend(s.held.clone());
        }
    }
    if !held.is_empty() {
        list.defer_host(move || {
            let _ = &held;
        });
    }
}

// ---- the recorder ----

/// The recorder's line: every second while F2 records, else every five.
fn tick() {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let recording = crate::overlay::record::recording();
    let every = std::time::Duration::from_secs(if recording { 1 } else { 5 });
    {
        let Ok(mut last) = LAST.try_lock() else { return };
        let now = std::time::Instant::now();
        match *last {
            Some(t) if now - t < every => return,
            None => {
                *last = Some(now);
                return;
            }
            _ => *last = Some(now),
        }
    }
    let text = line();
    if recording {
        crate::overlay::recording_line(&format!("RT {text}"));
    }
    tracing::info!("{text}");
}

/// The line's text, its counts taken.
fn line() -> String {
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let skips: Vec<String> = Skip::ALL
        .iter()
        .filter_map(|&why| {
            let n = take(&COUNTS.skipped[why as usize]);
            (n > 0).then(|| format!("{} {n}", why.name()))
        })
        .collect();
    let skipped: u64 = skips.iter().filter_map(|s| s.rsplit(' ').next()?.parse::<u64>().ok()).sum();
    // (Only while `MUD_RT_LIFT` is on: the line is as before with it off.)
    let lifted = take(&COUNTS.lifted);
    let lifted = if super::lift::on() { format!("; lifted programs run {lifted}") } else { String::new() };
    format!(
        "host traced: replaced draws and dispatches run {}, skipped {skipped} [{}]; structures bound {} host, {} empty; \
         heap slots shown again {}{lifted}",
        take(&COUNTS.run),
        skips.join(", "),
        take(&COUNTS.bound_host),
        take(&COUNTS.bound_empty),
        take(&COUNTS.heap_rewritten),
    )
}

#[cfg(test)]
mod tests;
