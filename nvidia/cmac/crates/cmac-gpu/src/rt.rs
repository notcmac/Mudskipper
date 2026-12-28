//! Host ray-tracing structures, the only ones the title's structures are made as.
//!
//! The title builds its structures through the console's ray-tracing structure builder DLL ([`crate::bvh`] hooks the
//! calls). The DLL's prebuild, build, rehydrate and copy are not called: the prebuild is
//! answered with the host device's, and each other call is recorded on the host list of the
//! title's list as host D3D12 work in its place:
//!
//! - **prebuild** ([`prebuild`]): the host's sizes of the same inputs, translated as the build
//!   translates them ([`header`], [`describe`]: levels, counts, formats, flags, which buffers
//!   are present; no buffer is read, as D3D12's prebuild reads none). Every size the title has
//!   for a structure and its scratch comes from this call, so its arena, budget and caps count
//!   the host's bytes. Inputs the layer does not build by their description (procedural, a
//!   format or layout it does not take) are answered 0, the title's own word for no
//!   structure: it allocates and builds nothing for them;
//! - **build**: a bottom level from the call's geometry descriptions (vertex and index
//!   buffers from their host copies, each geometry's 3x4 transform as the title's bytes at the
//!   call ([`Job::transforms`]); the console's packed index format 53, as 16-bit indices, and
//!   its quantised vertex format 16 decoded by passes of ours first), a top level from its
//!   instance descriptions with every prebuilt bottom level's title address replaced by its
//!   host structure's (a pass of ours; an instance naming no host structure gets mask 0 and no
//!   structure, and is counted). An update needs the structure it updates; without one it is
//!   a full build, counted. Its scratch is the range of the title's scratch buffer the call
//!   names ([`title_scratch`]);
//! - **rehydrate**: a full build from the call's geometry descriptions (the build does not
//!   read the dehydrated bytes; diagnostics builds count their leaves' opaque bits), with
//!   scratch of the layer's own (the title gives a rehydrate none);
//! - **copy**: a clone of the source's host structure, or a compaction of it (below).
//!
//! **The title's structure memory is the layer's buffers.** Every block of it the title asks
//! for (`xmem_alloc_wc_256_or_break`: its arena's block, each top level's, the cube's and the
//! quad's) is a host buffer in the structures' state (reserved, below), and the title is
//! given its card address ([`block`]); the title's own allocator hands out ranges of the
//! arena's block as offsets from that address. So a structure the title allocates is named
//! by its card address: a build's or a copy's destination is used as it is, inside the block
//! it lies in, and an update is in place. A build or copy is refused, and counted, when the host's size is
//! larger than the range the title gave it (the arena's size entry for a range it handed out,
//! the block's size for a block) or when the address is in no such range ([`range_at`]). The
//! title's free (`xmem_free_bvh`, [`freed`]) of an arena range ends the layer's record of the
//! structure there and lets the arena have it back; of a block, releases the buffer once the
//! submissions in flight have run, and every record in it ends. The title's order (the fills
//! it waits before a free, its barriers) keeps a range from being written while a list that
//! reads what was there may run, as on the console.
//!
//! **Prebuilt structures** (a rehydrate's: the console builder's output inside a drawable's
//! streamed resource) are the one kind named by a title address, an address of streamed
//! memory. Each lies in a range on 256 bytes of a buffer of the layer's that several share
//! ([`Slab`], [`Lease`]); a rehydrate at a mapped address builds into the same range when it
//! is large enough, else into a new one. One ends when the streamed memory its address lies
//! in is taken back ([`released`]), as on the console, where it is bytes of that memory; its
//! range is free again once no top level built while it was alive can name it ([`Lease`]).
//! No buffer of the layer's that holds structures has a card range that meets streamed
//! memory's address range ([`structure_buffer`]), so a name is one kind or the other.
//!
//! The layer's record of a structure ([`Structure`], [`MAP`], by its name) says what it built
//! there: its level and flags (an update and a compaction need them), where the card writes
//! its compacted size, its copy of positions, and the buffer it lies in (held by the lists that
//! use it). Lifetime: a buffer is released only when the title frees it (a block) or its last
//! range goes (a slab), and no top level built from it and no list that used it (until that
//! list is reset) holds it. A top level holds the buffers its bottom levels lie in ([`Holds`]):
//! the arena's block and the slabs.
//!
//! Translated programs that query a structure view (`cmac_shader::emit::sites`) are bound
//! the host top level of the view's address ([`structure`]), or an empty top level of ours
//! when none was built there.
//!
//! The title's compacted-size asks are answered from the host structure's own post-build
//! information (emitted into a layer buffer at the build, copied into the title's destination
//! on the same list, which the layer puts back into title memory after the submission), and a
//! compaction copy compacts the host structure to the size in that layer buffer. Without host
//! ray tracing ([`ready`]: no hooks, or a device below tier 1.1) the calls make nothing, the
//! prebuild is the console library's own and the title's memory functions run as they were
//! ([`crate::bvh`]).
//!
//! Each host bottom level also has a copy of its triangles' positions in one pool buffer
//! ([`Range`]), written by a pass of ours ([`TRIANGLES`]) from the inputs its build reads, and
//! each host top level an array of one dword an instance: the pool offset of the copy of the
//! bottom level the instance names, or [`NONE`]. A replacement shader that declares them
//! (`shader_replace`, `positions` in its `.views`) reads both through root UAVs
//! ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
//!
//! **Memory where it is used.** The blocks of the title's structure memory and the positions'
//! pool are named by addresses that must not change, and are used in a small part of their
//! size: each is a reserved buffer whose memory is mapped chunk by chunk where it is used
//! (`crate::sparse`), made whole where that cannot be. What names bytes of one holds the span
//! of those bytes for as long as it does, so a chunk is not unmapped under it: a structure's
//! record ([`Structure`]), the top levels built over it ([`Holds`]), every list that builds into
//! it, copies from or into it, or binds a top level (the list's holds, until its reset), and a
//! view-heap slot that shows a top level ([`Shown`]); a range of the pool, which its holders
//! hold ([`Range`]). A list recorded before a fill's builds and run behind them traces
//! structures it holds no span of ([`structure`] binds the record of the build before): such a
//! list is of the frame of that fill, and the title gives a structure's memory back two fills
//! after its last request at the earliest,
//! so by then it has been submitted, and an unmapping goes behind everything
//! submitted. A chunk mapped again holds anything: every taker writes its bytes before anything
//! reads them (a build, a structure copy, the passes that write a copy of positions or an
//! instance array).
//!
//! **`CMAC_RT=off`** ([`off`], read once; `hardware`, the default, is the above; taken on 2026-12-06
//! from the darner_cmac_merge tree's rt.rs, where it is the F1 menu's RAYS row, after Darner's
//! darner-gpu/src/host/menu.rs RT item): every ray the title traces
//! misses, and no structure is built. [`Ready`] is made as above (the empty top level, and a
//! pool of 1 MiB that nothing fills), the prebuild is still the host's (sizes only: a query,
//! no work on the card), so the title's sizes, memory and calls are what they are with ray
//! tracing on; its build, rehydrate and copy calls record nothing, so no structure is ever
//! mapped and every structure view and heap slot is bound our empty top level ([`structure`],
//! [`show`]), never a title address. A build's compacted-size asks are answered [`OFF_SIZE`]
//! ([`answer_off`]), not left to whatever bytes the title's slot holds.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, PCSTR, s};

// 2026-12-15: bounded short-description cache for repeated host RT sizing.
mod sizes;
// 2026-12-22: the savings in recording builds (LARP More Better v0.8.1, `rt/opt.rs`).
mod opt;
// 2026-12-22, vodka v0.9.0: what a frame may compact, and barriers that name their buffers.
mod compactlimits;
mod scoped;
/// `CMAC_RT_BARRIER_FOLD` (lane idle-barriers, 2026-12-23).
mod fold;
/// `CMAC_AMD_RT_JOIN_CALLS` (lane idle2-rtbar, 2026-12-23).
mod join;
pub(crate) mod native;

pub(crate) fn report_trial_sizes() { sizes::report(); }

/// `CMAC_AMD_RT_JOIN_CALLS` in force ([`join`]; AMD cards alone).
pub(crate) fn join_calls() -> bool {
    join::on()
}

use crate::askwhy::{Ask, Who};
use crate::barriers::held::{Holder, RtEntry};
use crate::barriers::tally::RtWhy;
use crate::host::{HostList, host, transition};
use crate::sparse::{Class, Span, Sparse};

/// The pool's size, `CMAC_RT_POSITIONS_MB` (MiB, 1 to 4095: a pool offset is a dword),
/// by default [`default_pool_mb`] for a card of `card` bytes. The triangles alive are not known
/// before a run counts them; the report says the pool's most used.
fn pool_bytes(card: u64) -> u64 {
    if off() {
        return 1 << 20;
    }
    let mb = std::env::var("CMAC_RT_POSITIONS_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&mb| (1..4096).contains(&mb))
        .unwrap_or_else(|| default_pool_mb(card));
    mb << 20
}

/// A card of this much memory or less is a 16 GB one or smaller (they report up to 16 GiB).
const SIXTEEN_GB_CARD: u64 = 16 << 30;

/// The pool's size by default: [`POOL_MB`], or half of it on a card of 16 GB or less
/// (plan-hardware-unlocks step 3.5, 2026-12-06, by estimate: the room Mudskipper leaves there
/// too); [`POOL_MB`] where the card's memory is not known (0).
fn default_pool_mb(card: u64) -> u64 {
    if card > 0 && card <= SIXTEEN_GB_CARD { POOL_MB / 2 } else { POOL_MB }
}

/// [`pool_bytes`] by default. Not measured: the triangles alive (a copy is 36 bytes a
/// triangle). Host structures were 144.1 MB in one run and 229.4 MB in another.
const POOL_MB: u64 = 512;

/// The pool's chunk where it is a reserved buffer ([`Sparse`]): its ranges are taken first fit
/// ([`Runs`]), so what is in use lies low, and a chunk of several tiles is mapped in one go.
const POOL_CHUNK: u64 = 1 << 20;

/// A chunk of a block of the title's structure memory where it is a reserved buffer: one tile
/// (where the title's allocators put a structure in a block was not read).
const BLOCK_CHUNK: u64 = 64 << 10;

/// The root UAV `u<SLOT_POOL> space1` of a replacement that declares positions: the pool
/// ([`Range`]), read only.
pub(crate) const SLOT_POOL: u8 = 254;
/// The root UAV `u<SLOT_INSTANCES + k> space1`: the instance array of the top level bound at
/// `t<SLOT_RTAS + k>` (in the pool, read only), beside the structure view `k`.
pub(crate) const SLOT_INSTANCES: u8 = cmac_shader::emit::sites::SLOT_RTAS;

/// The structure view whose instance array root UAV `slot` is.
pub(crate) fn instances_view(slot: u8) -> Option<usize> {
    let k = slot.checked_sub(SLOT_INSTANCES)?;
    (k < cmac_shader::emit::sites::RTAS_VIEWS).then_some(usize::from(k))
}

/// Whether root UAV `slot` is one of the positions' ([`SLOT_POOL`], [`SLOT_INSTANCES`]).
pub(crate) fn is_positions_slot(slot: u8) -> bool {
    slot == SLOT_POOL || instances_view(slot).is_some()
}

/// An instance array's dword for an instance whose bottom level has no copy.
const NONE: u32 = u32::MAX;

/// What the host side needs, made once: the device's ray-tracing interface, our passes,
/// the empty top level and the counters' buffer.
struct Ready {
    device: ID3D12Device5,
    decode: Pass,
    positions: Pass,
    /// The empty top level (built and run before anything could bind it),
    /// and its cached GPU virtual address.
    empty: ID3D12Resource,
    /// Its address, read once (LarpCity upstream #1202, 2026-12-07).
    empty_gpu: u64,
    /// The sites' counters (`cmac_shader::emit::sites::RT_COUNTS` dwords), then the
    /// instance misses: written by shaders, read here, plus its cached GPU address.
    counts: ID3D12Resource,
    /// Its address, read once (LarpCity upstream #1202, 2026-12-07).
    counts_gpu: u64,
    #[cfg(feature = "diagnostics")]
    counts_data: usize,
    copies: Copies,
}

/// The positions' pool and passes.
struct Copies {
    /// The pool, held for the process's life (the passes and binds use `gpu`): a reserved
    /// buffer mapped where its ranges lie ([`Range`]), or one made whole.
    _pool: ID3D12Resource,
    gpu: u64,
    /// Our pass that writes a bottom level's copy ([`TRIANGLES`]).
    triangles: Pass,
    /// Our pass that copies a range of the pool to another ([`COPY`]).
    copy: Pass,
    /// [`INSTANCES`], which also writes the instance array.
    instances: Pass,
}

// SAFETY: D3D12 objects are free-threaded; `counts_data` is a persistent mapping only read.
unsafe impl Send for Ready {}
// SAFETY: as above.
unsafe impl Sync for Ready {}

static READY: OnceLock<Option<Ready>> = OnceLock::new();

/// Host ray tracing runs: its structures were made ready and [`off`] is not set (the stats
/// panel's row, `crate::overlay::stats`).
// Nothing asks it now (2026-12-07, the code checker); kept for the stats
// row it was written for.
#[allow(dead_code)]
pub(crate) fn hardware() -> bool {
    matches!(READY.get(), Some(Some(_))) && !off()
}

/// `CMAC_RT=off` (read once, at the first ask): every ray misses, nothing is built (the
/// module's docs). `hardware`, unset or empty: host ray tracing as the card allows; anything
/// else is said once and taken as `hardware`.
pub(crate) fn off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        let v = std::env::var("CMAC_RT").unwrap_or_default();
        match v.trim().to_ascii_lowercase().as_str() {
            "off" => {
                tracing::info!(
                    "host ray tracing: off (CMAC_RT=off): no structure is built, every ray the title traces misses"
                );
                true
            }
            "" | "hardware" => false,
            other => {
                tracing::warn!(value = other, "host ray tracing: CMAC_RT is off or hardware; taken as hardware");
                false
            }
        }
    })
}

/// `CMAC_EMPTY_TLAS_FALLBACK` (2026-12-11, an RX 9070 XT tester's run with ray tracing off
/// ended in `DXGI_ERROR_DEVICE_HUNG` 0x887A0006 seconds into the world): whether, while
/// [`off`], a program translated with ray queries is bound to our empty top level (0
/// instances) and run, or its dispatch is dropped. From MiniXS (Androtim/MiniXS,
/// GPL-3.0-or-later) ccf6498 (#567, Androtim), whose comment reads: dropping matches
/// upstream's ray-tracing-off path and avoids native Windows AMD 0x887A0006 hangs on
/// empty-top-level dispatches. Its default is MiniXS's: unset, the empty top level is bound
/// everywhere but on an AMD card under native Windows (dropped there; Wine/Proton's RADV
/// binds it). `1`/`on`/`true`/`yes` binds it on every card, `0`/`off`/`false`/`no` drops on
/// every card. NVIDIA and Intel keep what this tree did before. Darner's light stand-in
/// (`crate::light`, protected) is not changed and still runs after its own programs; with
/// the drop the title's rays leave what they last wrote instead of misses, the condition
/// MiniXS runs the same estimate under (its `ambient.rs`). Since 2026-12-22 the same choice
/// also holds with ray tracing on, for a program whose top level is not built yet
/// ([`unbuilt_drops`]).
fn empty_tlas_fallback_enabled_for(asked: Option<bool>, is_amd: bool, on_wine: bool) -> bool {
    asked.unwrap_or(!(is_amd && !on_wine))
}

/// A yes/no switch's value as MiniXS reads its AMD switches (2026-12-11, ccf6498): `None`
/// when unset or another word.
fn yes_no(value: Option<&str>) -> Option<bool> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// While [`off`]: the dispatches of programs translated with ray queries are dropped rather
/// than bound to the empty top level ([`empty_tlas_fallback_enabled_for`],
/// `CMAC_EMPTY_TLAS_FALLBACK`). Read once the host device is known (2026-12-11, MiniXS
/// ccf6498).
fn off_drops_queries() -> bool {
    if !off() {
        return false;
    }
    static DROPS: OnceLock<bool> = OnceLock::new();
    if let Some(&drops) = DROPS.get() {
        return drops;
    }
    let Some(host) = host() else { return false };
    *DROPS.get_or_init(|| {
        let asked = yes_no(std::env::var("CMAC_EMPTY_TLAS_FALLBACK").ok().as_deref());
        let (is_amd, on_wine) = (host.is_amd(), crate::host::on_wine());
        let bound = empty_tlas_fallback_enabled_for(asked, is_amd, on_wine);
        if !bound {
            tracing::info!(
                is_amd,
                on_wine,
                "host ray tracing: off, and the programs translated with ray queries are dropped instead of \
                 tracing the empty top level (native Windows AMD guard; CMAC_EMPTY_TLAS_FALLBACK=1 binds it)"
            );
        }
        !bound
    })
}

/// With ray tracing on: whether a program whose view names a top level not built yet is dropped
/// rather than run over the empty top level (`CMAC_EMPTY_TLAS_FALLBACK`, the same default as
/// while [`off`]: dropped on native Windows AMD, bound elsewhere; `1` binds on every card, `0`
/// drops on every card). larp-more-better's `LARP_RT_DROP_UNBUILT` (AMD and Intel by default:
/// "pre-TLAS world-entry dispatches hang or remove the device"); an RX 7900 XTX hung on the
/// first world frame with ray tracing on (2026-12-22, DEVICE_HUNG, no page fault). NVIDIA keeps
/// binding the empty top level. A dropped program leaves what it last wrote.
fn unbuilt_drops() -> bool {
    static DROPS: OnceLock<bool> = OnceLock::new();
    if let Some(&d) = DROPS.get() {
        return d;
    }
    let Some(host) = host() else { return false };
    *DROPS.get_or_init(|| {
        let asked = yes_no(std::env::var("CMAC_EMPTY_TLAS_FALLBACK").ok().as_deref());
        let drops = unbuilt_drops_for(asked, host.is_amd(), crate::host::on_wine());
        tracing::info!(
            drops,
            "host ray tracing: programs whose top level is not built yet are {} (CMAC_EMPTY_TLAS_FALLBACK)",
            if drops { "dropped, not run over the empty one" } else { "run over the empty top level" }
        );
        mudskipper_blackbox::set_meta("rt.unbuilt", if drops { "dropped" } else { "empty bound" });
        drops
    })
}

/// [`unbuilt_drops`]'s choice: the inverse of [`empty_tlas_fallback_enabled_for`].
fn unbuilt_drops_for(asked: Option<bool>, is_amd: bool, on_wine: bool) -> bool {
    !empty_tlas_fallback_enabled_for(asked, is_amd, on_wine)
}

/// Whether a program whose view names `title`, with no host top level mapped there, is dropped
/// by [`unbuilt_drops`] (`drops`): only a title that names a top level (not 0, not `None`).
fn drops_unbuilt(title: Option<u64>, drops: bool) -> bool {
    drops && title.is_some_and(|t| t != 0)
}

/// The programs dropped by [`unbuilt_drops`], by hash, with how many times (black box meta
/// `rt.unbuilt_dropped`, rewritten at each new program and each power of two of a count, so the
/// report shows which programs ran without their top level and how often).
static UNBUILT_DROPPED: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

fn note_unbuilt_drop(hash: &str) {
    // (Lane rt-distant, `CMAC_AMD_RT_DROP_READS` on an AMD card, a measurement: the textures this
    // bind would have written are armed, and later reads of them counted; off, one load.)
    if crate::amd_speed::rt_drop_reads::on() {
        crate::amd_speed::rt_drop_reads::dropped(hash);
    }
    let mut d = UNBUILT_DROPPED.lock().unwrap_or_else(|e| e.into_inner());
    let n = match d.iter_mut().find(|e| e.0 == hash) {
        Some(e) => {
            e.1 += 1;
            e.1
        }
        None => {
            d.push((hash.to_owned(), 1));
            tracing::info!(
                hash,
                "host ray tracing: a program's top level is not built yet: its dispatches are dropped until it is"
            );
            1
        }
    };
    if n.is_power_of_two() {
        mudskipper_blackbox::set_meta("rt.unbuilt_dropped", &unbuilt_line(&d));
    }
}

/// `hash=count,...` for the black box.
fn unbuilt_line(d: &[(String, u64)]) -> String {
    d.iter().map(|(h, n)| format!("{h}={n}")).collect::<Vec<_>>().join(",")
}

/// The compacted size the title is told for each structure it asks one of while [`off`]:
/// D3D12's alignment of a structure, so the range the title allocates for the compacted
/// copy (which records nothing) is the smallest it hands out, never 0 or stale bytes.
const OFF_SIZE: u64 = 256;

/// The post-build slots of the title's staging buffer answered [`OFF_SIZE`] while [`off`]: the
/// title's copy of one into its readback buffer is answered the same ([`size_copied`]).
static OFF_SLOTS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

/// While [`off`], the title's build call on `list` with `count` descriptions at `descs`:
/// nothing is recorded, and each compacted-size ask ([`post_asks`]) of memory the card owns is
/// answered [`OFF_SIZE`] after the list has run, as [`give_sizes`] answers it. One elsewhere
/// is counted and not answered, as there.
fn answer_off(list: usize, count: u32, descs: *const u8) {
    let asks: Vec<u64> = (0..u64::from(count.min(4096)))
        .map(|i| descs as u64 + i * 80)
        .filter(|&d| read::<u64>(d).is_some_and(|a| a != 0))
        .flat_map(post_asks)
        .collect();
    if asks.is_empty() {
        return;
    }
    let done = crate::list::with_recording(list as crate::object::This, |l, _| {
        for &dest in &asks {
            if crate::pieces::holds(dest, 8) {
                crate::pieces::refused(crate::pieces::Refused::PostBuild, dest, 8);
                continue;
            }
            if !crate::regions::owned(dest as usize, 8) {
                C[C_POST_NO_COPY].fetch_add(1, Ordering::Relaxed);
                continue;
            }
            crate::bufobj::destination(dest as usize, 8);
            l.defer_write(dest as *mut u8, crate::queue::Written::Value(OFF_SIZE), 8);
            OFF_SLOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(dest);
            C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        }
    });
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

/// [`Ready`], made at the first ask (from a builder hook, the prebuild's or the structure
/// memory's detour: no lock of the layer is held there, and making it runs a list of ours);
/// `None` without the builder's hooks or below ray-tracing tier 1.1.
fn ready() -> Option<&'static Ready> {
    if !crate::bvh::hooked() {
        return None;
    }
    READY
        .get_or_init(|| {
            let r = make_ready();
            if r.is_none() {
                tracing::warn!(
                    "host ray tracing: off, the title's build, rehydrate and copy calls make no structures, and the \
                     dispatches of the programs translated with host queries are dropped"
                );
            }
            r
        })
        .as_ref()
}

/// [`Ready`] if it is made, without making it.
fn made() -> Option<&'static Ready> {
    READY.get().and_then(Option::as_ref)
}

fn make_ready() -> Option<Ready> {
    let _zone = cmac_tracy::zone!("ray tracing: set-up");
    let host = host()?;
    // A query that fails says so: it read as "tier 0.0" and then "needs tier 1.1", an old
    // card's lines (vodka v0.9.0 8bd566e; 2026-12-22). No ray tracing either way.
    let Some(tier) = crate::host::raytracing_tier(&host.device) else {
        tracing::warn!("host ray tracing: D3D12 OPTIONS5 feature query failed");
        return None;
    };
    TIER.store(tier as u64, Ordering::Relaxed);
    tracing::info!(tier = %crate::host::tier_text(tier), "host ray tracing: the device's ray-tracing tier");
    if tier < D3D12_RAYTRACING_TIER_1_1.0 {
        tracing::warn!("host ray tracing: needs tier 1.1 (inline ray queries, the tier-1.1 vertex formats)");
        return None;
    }
    let device = host.device.cast::<ID3D12Device5>().ok()?;
    let decode = pass(&host.device, "packed indices", DECODE, &DECODE_ROOT)?;
    // (2026-12-11, round 3 upstream sync: upstream #2004, egemego, c5f9a1d1,
    // gives the positions pass its own root: the decode's grew to five.)
    let positions = pass(&host.device, "quantised positions", POSITIONS, &POSITIONS_ROOT)?;
    let card = host
        .adapter()
        // SAFETY: a plain query.
        .and_then(|a| unsafe { a.GetDesc1() }.ok())
        .map_or(0, |d| crate::hwinfo::dedicated(d.DedicatedVideoMemory as u64));
    let size = pool_bytes(card);
    let Some(copies) = make_copies(&host.device, size) else {
        tracing::warn!(
            mb = size >> 20,
            "host ray tracing: the positions' pool or passes could not be made (its size: CMAC_RT_POSITIONS_MB)"
        );
        return None;
    };
    if off() {
        tracing::info!("host ray tracing: off, only the empty top level is bound");
    } else {
        tracing::info!(mb = size >> 20, "host ray tracing: on, the triangles' positions are copied into a pool");
    }
    // (2026-12-22: what the savings in recording builds are set to, `opt`.)
    opt::say();
    // (2026-12-22: whether the driver gives a hit's triangle, `native`: before the first size is asked.)
    native::settle();
    // The counts buffer in the card's own memory outside diagnostics builds,
    // which alone read it on the CPU (upstream #2335, release/v1.3.1 rc.4,
    // taken 2026-12-10).
    #[cfg(feature = "diagnostics")]
    let (counts, counts_data) = match counts_heap_for(true) {
        CountsHeap::CpuShared => {
            let (counts, data) = host.shared_buffer(crate::hostmem::Pool::RayTracing, COUNTS_BYTES)?;
            // SAFETY: the mapping of a buffer of that many bytes.
            unsafe { std::ptr::write_bytes(data, 0, COUNTS_BYTES as usize) };
            (counts, data as usize)
        }
        CountsHeap::DeviceLocal => unreachable!(),
    };
    #[cfg(not(feature = "diagnostics"))]
    let counts = match counts_heap_for(false) {
        CountsHeap::DeviceLocal => host.uav_buffer(crate::hostmem::Pool::RayTracing, COUNTS_BYTES)?,
        CountsHeap::CpuShared => unreachable!(),
    };
    crate::host::name(&counts, || "host ray tracing counts".into());
    let empty = make_empty(host, &device)?;
    // SAFETY: live buffers `Ready` owns for the run (their addresses, read once: 2026-12-07).
    let (empty_gpu, counts_gpu) = unsafe { (empty.GetGPUVirtualAddress(), counts.GetGPUVirtualAddress()) };
    Some(Ready {
        device,
        decode,
        positions,
        empty,
        empty_gpu,
        counts,
        counts_gpu,
        #[cfg(feature = "diagnostics")]
        counts_data,
        copies,
    })
}

/// The pool (in unordered access for good: it is written on some lists and read on others,
/// on both queues, and no list knows at its recording what state another left it in; a buffer
/// is promoted to it from the common state at its first use in a list) and its passes. The
/// pool is a reserved buffer ([`Sparse`], chunks of [`POOL_CHUNK`]): a run uses what its
/// triangles need of it, and its offsets stay where they are. Where one cannot be made it is
/// made whole.
fn make_copies(device: &ID3D12Device, size: u64) -> Option<Copies> {
    let triangles = pass(device, "triangle positions", TRIANGLES, &TRIANGLES_ROOT)?;
    let copy = pass(device, "copies of positions", COPY, &COPY_ROOT)?;
    let instances = pass(device, "instances with their copies", INSTANCES, &INSTANCES_ROOT)?;
    const WHAT: &str = "ray tracing positions' pool";
    let sparse = Sparse::new(size, POOL_CHUNK, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, Class::Positions);
    let pool = match &sparse {
        Some(s) => {
            crate::host::note_buffer(WHAT, s.resource(), size);
            s.resource().clone()
        }
        None => {
            crate::sparse::whole(Class::Positions);
            buffer(size, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, WHAT)?
        }
    };
    crate::host::name(&pool, || "host ray tracing: the positions' pool".into());
    // SAFETY: a live buffer.
    let gpu = unsafe { pool.GetGPUVirtualAddress() };
    *ranges() = Some(Pool::new(size, sparse));
    Some(Copies { _pool: pool, gpu, triangles, copy, instances })
}

/// The first dwords of the counts buffer: the sites' counters, the instance misses, then the
/// samples of the committed hits (`cmac_shader::emit::sites::SAMPLES_AT`).
const COUNT_DWORDS: u32 = cmac_shader::emit::sites::SAMPLES_AT + cmac_shader::emit::sites::SAMPLES;

/// The counts buffer has [`POSITION_COUNTS`] dwords from here: what a
/// replacement that reads positions counts (`shaders/replace/README.md`, "Ray tracing"): per
/// block b (0 to 3) at 3b lanes at the block's position test, lanes with positions, normals of
/// length 0; at 12 lanes at the facing test, lanes passing it. The replacement writes them at
/// byte 4 x this (34000), which its sources state (`RT_COUNTS_AT`); the dwords between
/// [`COUNT_DWORDS`] and it are unused.
pub(crate) const POSITION_COUNTS_AT: u32 = 34000 / 4;
const POSITION_COUNTS: u32 = 16;
const _: () = assert!(COUNT_DWORDS <= POSITION_COUNTS_AT);

/// Dwords of the counts buffer.
const COUNTS_DWORDS: u32 = POSITION_COUNTS_AT + POSITION_COUNTS;

/// Byte size of the counts buffer (`u252`).
const COUNTS_BYTES: u64 = (COUNTS_DWORDS as u64) * 4;

/// Heap selection for `Ready::counts` (`u252`).
///
/// Only `diagnostics` builds read `counts_data` on the CPU (every 5 s). Non-diagnostics
/// builds bind `counts` exclusively as a GPU root UAV, so allocating it in device-local
/// `DEFAULT` VRAM avoids PCIe L0 atomic serialization when full-screen RT replacement
/// shaders (6 V-buffer passes) and `INSTANCES` execute `InterlockedAdd` on `u252`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CountsHeap {
    DeviceLocal,
    CpuShared,
}

const fn counts_heap_for(diagnostics: bool) -> CountsHeap {
    if diagnostics {
        CountsHeap::CpuShared
    } else {
        CountsHeap::DeviceLocal
    }
}

// ---- the pool ----

/// A range of the pool: a bottom level's copy of its triangles' positions, or a top level's
/// instance array. Its bytes go back to the pool when the last holder lets it go: the host
/// structure it belongs to, the top levels built while it was alive, and each list that wrote
/// or bound it (until that list is reset), as for a structure's buffer. Those are every list
/// that names its bytes (a pass that writes it, a copy from or into it, a bind of the top level
/// whose array it is or whose instances' copies it holds), so the range holds the span of its
/// bytes in a reserved pool ([`Span`]): they are mapped while it lives. A pass writes a copy or
/// an array before anything reads it, so a chunk mapped anew holds nothing that is read.
///
/// A copy: dword 0 the geometries G, dwords 1 to G the first triangle of each geometry, dword
/// G + 1 the triangles; from byte 4 (G + 2) 36 bytes a triangle, its three vertices' float3 in
/// the order of its indices, after the geometry's Transform3x4 (the bottom level's space). An
/// array: one dword an instance, in the top level's instance order: the pool offset of the
/// copy of the bottom level the instance names, or [`NONE`].
pub(crate) struct Range {
    at: u64,
    len: u64,
    /// A copy's triangles; 0 for an array.
    triangles: u64,
    array: bool,
    /// Its bytes' memory in a reserved pool ([`allocate`]); `None` in a whole one.
    span: Option<Span>,
}

impl Drop for Range {
    fn drop(&mut self) {
        if let Some(p) = ranges().as_mut() {
            p.give(self);
        }
    }
}

/// Free runs of a range of bytes, taken first fit: offset to length, none touching another. The
/// positions' pool ([`Pool`]) and each buffer of the prebuilt structures ([`Slab`]) are one.
// 2026-12-15: adapt vodka #2954 at afaf7be (GPL-3.0-or-later).
// Cache a proof that small gaps cannot fit. Never change placement order.
struct Runs {
    skip_gaps: bool,
    free: BTreeMap<u64, u64>,
    /// Every run starting before `resume` has at most `prefix_max` bytes.
    /// Use `u64::MAX` when the bound covers the whole map.
    resume: u64,
    prefix_max: u64,
}

impl Runs {
    /// `len` bytes, all free.
    fn new(len: u64) -> Runs {
        Self::new_with(len, crate::rev5::gaps())
    }

    fn new_with(len: u64, skip_gaps: bool) -> Runs {
        Runs {
            skip_gaps,
            free: BTreeMap::from([(0, len)]),
            resume: 0,
            prefix_max: 0,
        }
    }

    /// Skip the prefix only if even its upper bound is too small. A smaller
    /// request can still take an earlier run without invalidating the bound:
    /// taking bytes only shortens a run and moves its start to the right.
    fn find(&mut self, len: u64) -> Option<(u64, u64)> {
        let start = if len > self.prefix_max {
            self.resume
        } else {
            0
        };
        if start == u64::MAX {
            return None;
        }
        let mut largest = if start == 0 { 0 } else { self.prefix_max };
        for (&at, &free) in self.free.range(start..) {
            if free < len {
                largest = largest.max(free);
                continue;
            }
            if at >= self.resume {
                self.resume = at;
                self.prefix_max = largest;
            }
            return Some((at, free));
        }
        self.resume = u64::MAX;
        self.prefix_max = largest;
        None
    }

    /// Whether a run of `len` bytes is free (2026-12-20, vodka 0.8.1's `can_fit`).
    fn can_fit(&self, len: u64) -> bool {
        self.free.values().any(|&free| free >= len)
    }

    /// Take `len` bytes from the first run that fits.
    fn take(&mut self, len: u64) -> Option<u64> {
        // No search needed on an unfragmented buffer.
        let (at, free) = if !self.skip_gaps {
            let (&at, &free) = self.free.iter().find(|e| *e.1 >= len)?;
            self.free.remove(&at);
            (at, free)
        } else if self.free.len() <= 1 {
            let entry = self.free.first_entry()?;
            if *entry.get() < len {
                return None;
            }
            entry.remove_entry()
        } else {
            let (at, free) = self.find(len)?;
            self.free.remove(&at);
            (at, free)
        };
        if free > len {
            self.free.insert(at + len, free - len);
        }
        Some(at)
    }
    /// `len` bytes at `at` free again, joined with the free runs beside them.
    fn give(&mut self, at: u64, len: u64) {
        let (mut from, mut n) = (at, len);
        if let Some((&before, &l)) = self.free.range(..at).next_back()
            && before + l == at
        {
            self.free.remove(&before);
            from = before;
            n += l;
        }
        if let Some(l) = self.free.remove(&(at + len)) {
            n += l;
        }
        // A returned range can join both neighbours. Check the combined
        // run before letting a later search skip it.
        if self.skip_gaps && from < self.resume && n > self.prefix_max {
            self.resume = from;
        }
        self.free.insert(from, n);
    }
}

#[cfg(test)]
mod runs_tests {
    use super::Runs;

    #[test]
    fn first_fit_after_a_miss_and_a_two_sided_merge() {
        let mut runs = Runs::new_with(256, true);
        assert_eq!(runs.take(272), None);
        for i in 0..8 {
            assert_eq!(runs.take(32), Some(i * 32));
        }
        assert_eq!(runs.take(16), None);
        for at in [32, 96, 160] {
            runs.give(at, 32);
        }
        assert_eq!(runs.take(48), None);
        assert_eq!(runs.take(64), None);
        assert_eq!(runs.take(32), Some(32));
        runs.give(32, 32);
        runs.give(64, 32);
        assert_eq!(runs.take(80), Some(32));
        assert_eq!(runs.take(16), Some(112));
        assert_eq!(runs.take(32), Some(160));
    }

    #[test]
    fn first_fit_matches_a_linear_search_during_reuse() {
        let mut runs = Runs::new_with(4096, true);
        let mut baseline = Runs::new_with(4096, false);
        let mut live = [None; 64];
        let mut seed = 1u32;
        for _ in 0..4096 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let slot = &mut live[(seed >> 26) as usize];
            if let Some((at, len)) = slot.take() {
                runs.give(at, len);
                baseline.give(at, len);
            }
            let len = u64::from(1 + (seed >> 16) % 12) * 16;
            let first = runs
                .free
                .iter()
                .find(|&(_, &n)| n >= len)
                .map(|(&at, _)| at);
            let taken = runs.take(len);
            assert_eq!(taken, first);
            assert_eq!(taken, baseline.take(len));
            assert_eq!(runs.free, baseline.free);
            *slot = taken.map(|at| (at, len));
        }
        for (at, len) in live.into_iter().flatten() {
            runs.give(at, len);
        }
        assert_eq!(runs.take(4096), Some(0));
    }
}

/// The pool's ranges: free ones by offset, and what is in use (for the report).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
struct Pool {
    size: u64,
    /// The pool's buffer where it is reserved.
    sparse: Option<Arc<Sparse>>,
    free: Runs,
    used: u64,
    most: u64,
    copies: u64,
    copy_bytes: u64,
    triangles: u64,
    arrays: u64,
    array_bytes: u64,
}

impl Pool {
    fn new(size: u64, sparse: Option<Arc<Sparse>>) -> Pool {
        Pool {
            size,
            sparse,
            free: Runs::new(size),
            used: 0,
            most: 0,
            copies: 0,
            copy_bytes: 0,
            triangles: 0,
            arrays: 0,
            array_bytes: 0,
        }
    }

    /// The first free range of `len` bytes (a multiple of 16).
    fn take(&mut self, len: u64, triangles: u64, array: bool) -> Option<Range> {
        let at = self.free.take(len)?;
        self.used += len;
        self.most = self.most.max(self.used);
        if array {
            self.arrays += 1;
            self.array_bytes += len;
        } else {
            self.copies += 1;
            self.copy_bytes += len;
            self.triangles += triangles;
        }
        Some(Range { at, len, triangles, array, span: None })
    }

    /// `r`'s bytes free again, joined with the free ranges beside them.
    fn give(&mut self, r: &Range) {
        self.free.give(r.at, r.len);
        self.used -= r.len;
        if r.array {
            self.arrays -= 1;
            self.array_bytes -= r.len;
        } else {
            self.copies -= 1;
            self.copy_bytes -= r.len;
            self.triangles -= r.triangles;
        }
    }
}

static POOL: Mutex<Option<Pool>> = Mutex::new(None);

/// The pool's ranges (taken inside [`map`]'s lock where both are held, never the reverse; the
/// reserved pool's lock, `crate::sparse`, is taken after this one, never before).
fn ranges() -> std::sync::MutexGuard<'static, Option<Pool>> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

/// A range of `len` bytes (on 16), or `None` when the pool has no room. In a reserved pool the
/// range takes the span of its bytes now (memory for its chunks that have none): where no heap
/// memory can be had it is refused as with no room.
fn allocate(len: u64, triangles: u64, array: bool) -> Option<Arc<Range>> {
    let len = len.max(16).next_multiple_of(16);
    let (taken, sparse) = {
        let mut p = ranges();
        let p = p.as_mut()?;
        (p.take(len, triangles, array), p.sparse.clone())
    };
    // (a range refused here drops, outside the pool's lock, and gives its bytes back)
    let r = taken.and_then(|mut r| {
        if let Some(s) = &sparse {
            r.span = Some(s.span(r.at, r.len)?);
        }
        Some(Arc::new(r))
    });
    if r.is_none() {
        POS[if array { X_ARRAYS_REFUSED } else { X_REFUSED }].fetch_add(1, Ordering::Relaxed);
    }
    r
}

/// The triangles of a geometry as the host builds it (D3D12's primitive indices run below it).
fn triangles_of(d: &D3D12_RAYTRACING_GEOMETRY_DESC) -> u32 {
    // SAFETY: triangle descriptions (`geometry` makes only those).
    let t = unsafe { d.Anonymous.Triangles };
    if t.VertexCount == 0 || t.VertexBuffer.StartAddress == 0 {
        0
    } else if t.IndexFormat == DXGI_FORMAT_UNKNOWN {
        t.VertexCount / 3
    } else {
        t.IndexCount / 3
    }
}

/// The bytes of a copy of `geometries`, with their triangles.
fn copy_len(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> (u64, u64) {
    let triangles: u64 = geometries.iter().map(|g| u64::from(triangles_of(g))).sum();
    (4 * (geometries.len() as u64 + 2) + 36 * triangles, triangles)
}

/// Positions' counts ([`POS`]): copies written (and of them in their own range again), their
/// triangles, copies refused (no room), copies of a copy, instance arrays written, arrays
/// refused (no room: the top level gets no host structure), and (diagnostics builds, counted
/// on the CPU from the instance descriptions the call read) instances whose bottom level has a
/// copy and instances whose bottom level has a host structure without one.
const X_WRITTEN: usize = 0;
const X_IN_PLACE: usize = 1;
const X_TRIANGLES: usize = 2;
const X_REFUSED: usize = 3;
const X_COPIED: usize = 4;
const X_ARRAYS: usize = 5;
const X_ARRAYS_REFUSED: usize = 6;
#[cfg(feature = "diagnostics")]
const X_WITH: usize = 7;
#[cfg(feature = "diagnostics")]
const X_WITHOUT: usize = 8;
/// Instance arrays made anew at another place for a top level that had one ([`instance_array`]).
const X_ARRAYS_MOVED: usize = 9;
static POS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The empty top level, built on a list of ours and run now.
fn make_empty(host: &'static crate::host::Host, device: &ID3D12Device5) -> Option<ID3D12Resource> {
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        ..Default::default()
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    // SAFETY: plain inputs, no descriptions.
    unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info) };
    let structure = buffer(
        info.ResultDataMaxSizeInBytes,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        "ray tracing structure",
    )?;
    let scratch = TransientUav::take(TransientKind::Scratch, info.ScratchDataSizeInBytes)?;
    crate::host::name(&structure, || "host ray tracing: the empty top level".into());
    let list = host.new_list().ok()?;
    let l4 = list.list.cast::<ID3D12GraphicsCommandList4>().ok()?;
    // SAFETY: an open list of ours and live buffers.
    unsafe {
        let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: structure.GetGPUVirtualAddress(),
            Inputs: inputs,
            SourceAccelerationStructureData: 0,
            ScratchAccelerationStructureData: scratch.resource().GetGPUVirtualAddress(),
        };
        l4.BuildRaytracingAccelerationStructure(&desc, None);
    }
    scratch.hold(&list);
    list.close();
    host.execute(&[&list]);
    Some(structure)
}

// ---- the builds' temporaries ----

/// What a build's temporary buffer is for: each has spares of its own.
#[derive(Clone, Copy)]
enum TransientKind {
    Scratch,
    Decoded,
    Instances,
}

/// `CMAC_RT_TRANSIENT_POOL`: the builds' scratch, decoded inputs and instance arrays are kept
/// for the next builds once their list is reset, up to [`transient_limit`] bytes, instead of
/// made and released for each call. On unless `0`, `off`, `false` or `no`. From vodka 0.8.1
/// (skuza-oss/vodka, GPL-3.0-or-later) 82200c5 (2026-12-20).
fn transient_pool_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| rt_default_on(std::env::var("CMAC_RT_TRANSIENT_POOL").ok().as_deref()))
}

/// Whether a default-on ray tracing switch is on for its value.
fn rt_default_on(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// The spares' bytes kept, the most: none under streaming pressure or with the card at its
/// target, 16 MiB on a card under 10 GiB, else 64 MiB.
fn transient_limit(tight: bool, pressure: u32, figures: Option<crate::cardmem::Figures>) -> u64 {
    let near_target =
        figures.is_some_and(|f| f.budget != 0 && f.used.saturating_add(f.reserve()) >= f.target());
    if pressure != 0 || near_target {
        0
    } else if tight {
        16 << 20
    } else {
        64 << 20
    }
}

/// Spare buffers of one kind, by their bytes.
struct TransientSpares<T> {
    buffers: Vec<(u64, T)>,
    bytes: u64,
}

impl<T> TransientSpares<T> {
    const fn new() -> Self {
        Self { buffers: Vec::new(), bytes: 0 }
    }

    /// The smallest spare of `need` bytes or more, but not over four times as large (nor
    /// 256 KiB).
    fn take(&mut self, need: u64) -> Option<(u64, T)> {
        let largest = need.saturating_mul(4).max(256 << 10);
        let index = self
            .buffers
            .iter()
            .enumerate()
            .filter(|(_, (cap, _))| (need..=largest).contains(cap))
            .min_by_key(|(_, (cap, _))| *cap)
            .map(|(i, _)| i)?;
        let spare = self.buffers.swap_remove(index);
        self.bytes -= spare.0;
        Some(spare)
    }

    /// Keeps `buffer` of `cap` bytes, if there is room under `limit` (and fewer than 32);
    /// else gives it back.
    fn put(&mut self, cap: u64, buffer: T, limit: u64) -> Option<T> {
        if self.buffers.len() >= 32 || cap > limit.saturating_sub(self.bytes) {
            return Some(buffer);
        }
        self.bytes += cap;
        self.buffers.push((cap, buffer));
        None
    }
}

type TransientPools<T> = [TransientSpares<T>; 3];
static TRANSIENT_POOLS: Mutex<TransientPools<ID3D12Resource>> = Mutex::new([const { TransientSpares::new() }; 3]);

/// All spares let go of when `limit` is 0, released with the lock let go.
fn drain_transients<T>(pools: &Mutex<TransientPools<T>>, limit: u64) {
    if limit != 0 {
        return;
    }
    let drained = {
        let mut pools = pools.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::replace(&mut *pools, [const { TransientSpares::new() }; 3])
    };
    drop(drained);
}

/// The spares' limit now, the spares let go of if it is 0 (also from the host's sweep, for
/// when no builds come).
pub(crate) fn trim_transients() -> u64 {
    if !transient_pool_enabled() {
        return 0;
    }
    let limit = transient_limit(tight_vram(), crate::cardmem::pressure_level(), crate::cardmem::figures());
    drain_transients(&TRANSIENT_POOLS, limit);
    limit
}

/// A build's temporary buffer: back to its spares when dropped (by the list that holds it,
/// at its reset), if it may be kept.
struct TransientUav {
    kind: TransientKind,
    /// Its bytes; 0 for one that is not kept (too large, or made under pressure).
    cap: u64,
    buffer: Option<ID3D12Resource>,
}

impl TransientUav {
    fn take(kind: TransientKind, size: u64) -> Option<Self> {
        let need = size.max(256).checked_next_multiple_of(256)?;
        let limit = trim_transients();
        let poolable = need <= limit.min(32 << 20);
        if poolable
            && let Some((cap, buffer)) =
                TRANSIENT_POOLS.lock().unwrap_or_else(|e| e.into_inner())[kind as usize].take(need)
        {
            return Some(Self { kind, cap, buffer: Some(buffer) });
        }
        // On the 64 KiB a heap's piece takes anyway.
        let cap = if poolable { need.next_multiple_of(64 << 10) } else { need };
        let what = match kind {
            TransientKind::Scratch => "ray tracing scratch",
            TransientKind::Decoded => "ray tracing decoded inputs",
            TransientKind::Instances => "ray tracing instances",
        };
        // A kept input buffer decays to the common state after its list and is promoted at its
        // next write; scratch is only ever in unordered access.
        let state = if poolable && !matches!(kind, TransientKind::Scratch) {
            D3D12_RESOURCE_STATE_COMMON
        } else {
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS
        };
        let resource = buffer(cap, state, what)?;
        Some(Self { kind, cap: if poolable { cap } else { 0 }, buffer: Some(resource) })
    }

    fn resource(&self) -> &ID3D12Resource {
        self.buffer.as_ref().expect("a live ray tracing temporary")
    }

    /// Held by `list` until its reset, after its last run.
    fn hold(self, list: &HostList) -> ID3D12Resource {
        let resource = self.resource().clone();
        list.hold(Box::new(self));
        resource
    }
}

impl Drop for TransientUav {
    fn drop(&mut self) {
        if self.cap == 0 {
            return;
        }
        let limit = trim_transients();
        if limit != 0
            && let Some(buffer) = self.buffer.take()
        {
            let excess =
                TRANSIENT_POOLS.lock().unwrap_or_else(|e| e.into_inner())[self.kind as usize].put(self.cap, buffer, limit);
            drop(excess);
        }
    }
}

#[cfg(test)]
mod transient_tests {
    use super::*;

    #[test]
    fn the_pool_is_on_by_default_with_an_explicit_opt_out() {
        assert!(rt_default_on(None));
        assert!(rt_default_on(Some("1")));
        for value in ["0", " off ", "FALSE", "No"] {
            assert!(!rt_default_on(Some(value)));
        }
    }

    #[test]
    fn spares_count_their_bytes_and_the_smallest_fit_is_used_again() {
        let mib = 1u64 << 20;
        for (tight, expected) in [(true, 16 * mib), (false, 64 * mib)] {
            let limit = transient_limit(tight, 0, None);
            assert_eq!(limit, expected);
            let mut spares = TransientSpares::new();
            assert_eq!(spares.put(limit / 2, 1, limit), None);
            assert_eq!(spares.put(limit / 4, 2, limit), None);
            assert_eq!(spares.put(limit / 4, 3, limit), None);
            assert_eq!(spares.put(256, 4, limit), Some(4));
            assert_eq!(spares.take(256), None, "no spare far larger than asked");
            assert_eq!(spares.take(limit / 4), Some((limit / 4, 2)));
            assert_eq!(spares.take(limit / 4 + 1), Some((limit / 2, 1)));
            assert_eq!(spares.bytes, limit / 4);
        }
        let mut tiny = TransientSpares::new();
        for i in 0..32 {
            assert_eq!(tiny.put(64 << 10, i, 16 * mib), None);
        }
        assert_eq!(tiny.put(64 << 10, 32, 16 * mib), Some(32));
    }

    #[test]
    fn pressure_or_the_card_at_its_target_lets_every_spare_go() {
        let mut f = crate::cardmem::Figures { budget: 8 << 30, system: 8 << 30, used: 0 };
        f.used = f.target() - f.reserve() - 1;
        let limit = transient_limit(true, 0, Some(f));
        assert_eq!(limit, 16 << 20);
        let pools = Mutex::new([const { TransientSpares::new() }; 3]);
        for pool in pools.lock().unwrap().iter_mut() {
            assert_eq!(pool.put(limit, (), limit), None);
        }
        drain_transients(&pools, limit);
        assert!(pools.lock().unwrap().iter().all(|p| p.bytes == limit));
        assert_eq!(transient_limit(false, 1, None), 0);
        f.used += 1;
        assert_eq!(transient_limit(true, 0, Some(f)), 0);
        drain_transients(&pools, 0);
        assert!(pools.lock().unwrap().iter().all(|p| p.buffers.is_empty() && p.bytes == 0));
    }
}

/// A device-local buffer that shaders may write, starting in `state`; `what` it is for, as
/// `crate::host::note_buffer` logs it. Counted as ray tracing's (`crate::hostmem`): every
/// caller is.
#[track_caller]
fn buffer(size: u64, state: D3D12_RESOURCE_STATES, what: &'static str) -> Option<ID3D12Resource> {
    // 2026-12-17. Regular scratch and inputs stay in the shared card pool.
    buffer_placed(size, state, what, Some(crate::heaps::Kind::Card))
}

// 2026-12-17. Keep large one-off BLAS allocations out of reusable RT slabs.
fn buffer_placed(size: u64, state: D3D12_RESOURCE_STATES, what: &'static str, kind: Option<crate::heaps::Kind>) -> Option<ID3D12Resource> {
    let host = host()?;
    // A piece of a heap of ours (`crate::heaps`): a build writes its
    // structure and uses its scratch as it likes, and the decoded inputs and
    // instance arrays are written before the build reads them.
    if let Some(kind) = kind && let Some(made) = crate::heaps::buffer(
        &host.device,
        kind,
        crate::hostmem::Pool::RayTracing,
        size.max(256).next_multiple_of(256),
        state,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ) {
        crate::host::note_buffer(what, &made, size);
        return Some(made);
    }
    crate::made::at(what, size);
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256).next_multiple_of(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    let r = unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    };
    match r {
        Ok(()) => made.inspect(|b| {
            crate::hostmem::committed(crate::hostmem::Pool::RayTracing, &heap, b);
            crate::host::note_buffer(what, b, size);
        }),
        Err(e) => {
            C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
            tracing::warn!(error = %e, size, "host ray tracing: no buffer");
            None
        }
    }
}

// ---- counts ----

static TIER: AtomicU64 = AtomicU64::new(0);

const C_BUILDS: usize = 0;
const C_UPDATES: usize = 1;
const C_REHYDRATES: usize = 2;
const C_COPIES: usize = 3;
const C_UPDATE_WITHOUT: usize = 4;
const C_TOPS: usize = 5;
const C_FREED: usize = 6;
const C_FREED_OTHER: usize = 7;
const C_COPY_WITHOUT: usize = 8;
const C_NO_MEMORY: usize = 9;
const C_NO_LIST: usize = 10;
const C_IN_PLACE: usize = 11;
const C_DECODED: usize = 12;
/// Geometries of vertex format 16 decoded, and their vertices.
const C_POSITIONS: usize = 13;
const C_POSITION_VERTICES: usize = 14;
/// The title's build, rehydrate and copy calls.
const C_CALL_BUILDS: usize = 15;
const C_CALL_REHYDRATES: usize = 16;
const C_CALL_COPIES: usize = 17;
/// Copies in the compacting mode made as host compactions, and their bytes before
/// and after; such copies made as clones because the source was built without
/// ALLOW_COMPACTION, or because its compacted size was not read back yet; copies of a mode
/// other than clone and compact (made as clones).
const C_COMPACTED: usize = 18;
const C_COMPACTED_FROM: usize = 19;
const C_COMPACTED_TO: usize = 20;
const C_COMPACT_UNFLAGGED: usize = 21;
const C_COMPACT_UNREAD: usize = 22;
const C_COPY_OTHER_MODE: usize = 23;
/// The title's post-build asks for a compacted size, the ones given (copied into
/// its destination), the ones of a structure built without ALLOW_COMPACTION, the ones whose
/// destination has no copy the title reads back (none, the GPU's own memory, a buffer
/// object's upload); asks of another info type.
const C_POST_ASKED: usize = 24;
const C_POST_GIVEN: usize = 25;
const C_POST_UNFLAGGED: usize = 26;
const C_POST_NO_COPY: usize = 27;
const C_POST_OTHER_TYPE: usize = 28;
/// Compacted-size asks of a structure built with ALLOW_COMPACTION whose call's
/// post-build buffer could not be made.
const C_POST_NO_BUFFER: usize = 29;
/// Geometry transforms put in lists' upload memory at the title's call ([`place_transforms`]).
const C_TRANSFORMS: usize = 30;
/// The title's prebuilds answered with the host's sizes, of a bottom level and of a top level;
/// answered by the console library (no host ray tracing); given a stream description.
const C_PREBUILD_BOTTOM: usize = 31;
const C_PREBUILD_TOP: usize = 32;
const C_PREBUILD_CONSOLE: usize = 33;
const C_PREBUILD_STREAM: usize = 34;
/// Structures ended with the streamed memory their title address lies in ([`released`]), and
/// of them those that lay in no [`Slab`] (made by no rehydrate: none is expected there);
/// rehydrates at an address where a structure stands ([`rehydrated`]); instances of a top-level
/// build naming a structure ended with its memory (diagnostics builds, [`count_instances`]);
/// [`Slab`]s made and released.
const C_ENDED_WITH_MEMORY: usize = 35;
const C_ENDED_UNLEASED: usize = 36;
const C_REHYDRATE_OVER: usize = 37;
#[cfg(feature = "diagnostics")]
const C_NAMED_ENDED: usize = 38;
const C_SLABS_MADE: usize = 39;
const C_SLABS_RELEASED: usize = 40;
/// The title's structure memory ([`block`], [`freed`]): blocks made as host buffers,
/// released at the title's free, made by the title's own function (no buffer could be made);
/// builds and copies refused because the host's size is larger than the range the title gave
/// them, and because their address is in no range the title handed out of a block of ours;
/// frees of an address that is neither a range the arena handed out nor a block; buffers kept
/// aside for meeting streamed memory's range.
const C_BLOCKS_MADE: usize = 41;
const C_BLOCKS_RELEASED: usize = 42;
const C_BLOCKS_TITLE: usize = 43;
const C_LARGER: usize = 44;
const C_UNPLACED: usize = 45;
const C_FREED_NEITHER: usize = 46;
const C_ASIDE: usize = 47;
/// Builds refused for their scratch ([`title_scratch`]): the description names none, the
/// address is in no memory the card owns, the range is smaller than the host's need, the host
/// address is not on 256 bytes.
const C_SCRATCH_NONE: usize = 48;
const C_SCRATCH_NOT_OWNED: usize = 49;
const C_SCRATCH_SHORT: usize = 50;
const C_SCRATCH_UNALIGNED: usize = 51;
/// Updates of a structure whose update before left another compacted size than its full
/// build's ([`Structure::resized`]).
const C_UPDATE_RESIZED: usize = 52;
/// Refusals of a build by [`Refusal`], from here; then prebuilds answered 0, by [`Refusal`],
/// from [`C_PREBUILD_ZERO`].
const C_REFUSED: usize = 53;
/// Structure buffers made before streamed memory's range was reserved that meet it
/// ([`window_opened`]; a total, not a count since the last report).
static MET_AT_OPEN: AtomicU64 = AtomicU64::new(0);
const C_PREBUILD_ZERO: usize = C_REFUSED + Refusal::ALL.len();
static C: [AtomicU64; C_PREBUILD_ZERO + Refusal::ALL.len()] = [const { AtomicU64::new(0) }; C_PREBUILD_ZERO + Refusal::ALL.len()];

/// Per program of the site table (`cmac_shader::emit::sites::program`): its structure
/// views bound to a host top level, to the empty one, its dispatches dropped before the host
/// side was ready, and its dispatches bound with its walks.
const P_BOUND_HOST: usize = 0;
const P_BOUND_EMPTY: usize = 1;
const P_DROPPED: usize = 2;
const P_WALKS_BOUND: usize = 3;
static P: [[AtomicU64; 4]; cmac_shader::emit::sites::PROGRAMS] =
    [const { [const { AtomicU64::new(0) }; 4] }; cmac_shader::emit::sites::PROGRAMS];

/// The same counts (the first three) for each program outside the table whose structure
/// views its replacement declares (`shader_replace`, `<hash>.<stage>.views`), by hash, since
/// the last report.
#[cfg(feature = "diagnostics")]
static DECLARED: Mutex<Vec<(String, [u64; 3])>> = Mutex::new(Vec::new());

/// Counts `what` for the program with this hash (as logs name it): in [`P`] if it is in the
/// table, else (diagnostics builds) in [`DECLARED`]: a structure slot outside the table is
/// one a replacement declares.
fn count(hash: &str, what: usize) {
    if let Some(k) = u64::from_str_radix(hash, 16).ok().and_then(cmac_shader::emit::sites::program) {
        P[k][what].fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(feature = "diagnostics")]
    if what < 3 {
        let mut d = DECLARED.lock().unwrap_or_else(|e| e.into_inner());
        match d.iter_mut().find(|e| e.0 == hash) {
            Some(e) => e.1[what] += 1,
            None => {
                let mut n = [0; 3];
                n[what] = 1;
                d.push((hash.to_owned(), n));
            }
        }
    }
}
/// Bytes of the layer's own scratch (a rehydrate call's builds) of one call, the most.
static SCRATCH_MOST: AtomicU64 = AtomicU64::new(0);

/// Why a structure gets no host structure. Those [`header`] and [`describe`] find (a format, a
/// stride, procedural, the layout, a description that cannot be read) are of the description
/// alone, and the prebuild answers 0 for them; the others only a build's buffers show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    VertexFormat,
    IndexFormat,
    /// A stride that is not a multiple of the vertex format's component (the description), or
    /// a buffer's host address that is not on its element's size (the build).
    Alignment,
    /// A vertex, index or instance buffer with no host copy.
    NoCopy,
    Procedural,
    /// Descriptions through an array of pointers.
    Layout,
    /// A description that cannot be read.
    Unreadable,
    /// Vertex format 16 whose header (the 32 bytes before the vertex buffer) is not readable
    /// title memory.
    Header,
}

impl Refusal {
    const ALL: [Refusal; 8] = [
        Refusal::VertexFormat,
        Refusal::IndexFormat,
        Refusal::Alignment,
        Refusal::NoCopy,
        Refusal::Procedural,
        Refusal::Layout,
        Refusal::Unreadable,
        Refusal::Header,
    ];

    #[cfg(feature = "diagnostics")]
    fn name(self) -> &'static str {
        match self {
            Refusal::VertexFormat => "vertex format",
            Refusal::IndexFormat => "index format",
            Refusal::Alignment => "alignment",
            Refusal::NoCopy => "no host copy",
            Refusal::Procedural => "procedural",
            Refusal::Layout => "array of pointers",
            Refusal::Unreadable => "unreadable",
            Refusal::Header => "format 16 header",
        }
    }

    fn index(self) -> usize {
        Refusal::ALL.iter().position(|r| *r == self).unwrap_or(0)
    }

    /// A build refused.
    fn count(self) {
        C[C_REFUSED + self.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// A prebuild answered 0.
    fn zero(self) {
        C[C_PREBUILD_ZERO + self.index()].fetch_add(1, Ordering::Relaxed);
    }
}

// ---- the map ----

/// The layer's record of a host structure, by its name in [`MAP`].
struct Structure {
    /// The buffer it lies in: the [`Block`] of the title's structure memory its name lies in, or
    /// its [`Slab`]'s ([`lease`](Structure::lease)).
    resource: ID3D12Resource,
    /// Its card address: its name for one the title allocates, its range's for a prebuilt one.
    gpu: u64,
    /// The host's size of it.
    size: u64,
    /// Its range of a [`Slab`]: a prebuilt structure's (made by a rehydrate). `None`: one the
    /// title allocates.
    lease: Option<Arc<Lease>>,
    /// One the title allocates in a reserved [`Block`]: the span of its bytes ([`placed`]), held
    /// by the record, the top levels built over it ([`Holds`]) and every list and heap slot that
    /// names it. `None` in a slab or a block made whole.
    span: Option<Arc<Span>>,
    top: bool,
    /// Built with `ALLOW_UPDATE`.
    updatable: bool,
    /// Host build flags (without `PERFORM_UPDATE`) used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    build_flags: u32,
    /// Stable signature of the geometry/instance layout used when this structure was built,
    /// checked before permitting an in-place `PERFORM_UPDATE`.
    geom_sig: u64,
    /// A top level: the bottom levels alive when it was built (what its instances may name).
    holds: Option<Arc<Holds>>,
    /// A top level rebuilt over itself: what the build before held, kept by every list that
    /// reads it until this build's submission has finished ([`Prev`], [`prev_keep`]).
    prev: Option<Prev>,
    /// A bottom level's copy of its positions, a top level's instance
    /// array (none for a bottom level whose copy was refused, or with no triangles).
    range: Option<Arc<Range>>,
    /// A top level: the copies of the bottom levels alive when it was built.
    ranges: Option<Arc<Vec<Arc<Range>>>>,
    /// Built with `ALLOW_COMPACTION` (a clone keeps the flag; a compacted structure is not
    /// compacted again).
    compactable: bool,
    /// 2026-12-17. Does the post-build fence belong to this range's
    /// producer? A clone inherits the size but its own write can be pending.
    prebuilt_source: PrebuiltSource,
    /// Where the card writes the compacted size of the full build it stands on (a [`PostBuild`]
    /// and its qword), kept through its updates: the size the title is given (only a full build
    /// asks) and sizes a compaction copy's destination from.
    compacted: Option<(Arc<PostBuild>, u32)>,
    /// An updated structure: where the card writes its newest update's compacted size.
    updated: Option<(Arc<PostBuild>, u32)>,
    /// sc-gpu-15: a compaction copy's result, a clone of one, or an update of one. The
    /// compacted-size qword an update of it takes is kind (1) of
    /// `crate::amd_speed::twin_frame::PostSlots`. Bookkeeping only: nothing recorded reads it.
    of_compaction: bool,
    /// sc-gpu-15 (`CMAC_AMD_RT_SKIP_DEAD_POST`): its newest update's compacted-size slot was left
    /// out (and it is not `compactable`); a clone carries it. A compaction copy of it is a reader
    /// of the skipped slot (`crate::amd_speed::twin_frame::post_skip::reader`). Never set off.
    post_skipped: bool,
}

/// What a top level rebuilt over itself (the same name, the same memory) held before the
/// rebuild: its bottom levels and span, kept alive for a list that reads the top level while
/// the rebuild is recorded but not finished on the card, so the walk never meets a bottom level
/// freed or reused under the old graph. Ported from larp-more-better v0.8.1 (GPL-3.0)
/// (`prev_holds`/`prev_span`); 2026-12-22, for the RX 7900 XTX hang with ray tracing on.
/// Released at the next rebuild; not kept by lists once `done`.
struct Prev {
    holds: Option<Arc<Holds>>,
    span: Option<Arc<Span>>,
    /// Set when the rebuild's submission has finished ([`PrevDone`]).
    done: Arc<AtomicBool>,
}

/// Dropped when the submission that rebuilt a top level has finished (`crate::host::retire`):
/// its [`Prev`] is no longer kept by lists. No lock is taken here.
struct PrevDone(Arc<AtomicBool>);

impl Drop for PrevDone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// `CMAC_RT_PREV_KEEP` (2026-12-22): whether a top level rebuilt over itself keeps what its
/// build before held ([`Prev`]). Unset: on an AMD card (whose traversal loops on a stale graph
/// instead of faulting), off elsewhere so NVIDIA keeps what it did; `1` on every card, `0` off.
fn prev_keep() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    let Some(host) = host() else { return false };
    *ON.get_or_init(|| {
        let on = prev_keep_for(yes_no(std::env::var("CMAC_RT_PREV_KEEP").ok().as_deref()), host.is_amd());
        tracing::info!(on, "host ray tracing: a top level rebuilt over itself keeps its previous build's bottom levels while lists read it (CMAC_RT_PREV_KEEP)");
        mudskipper_blackbox::set_meta("rt.prev_keep", if on { "on" } else { "off" });
        on
    })
}

fn prev_keep_for(asked: Option<bool>, is_amd: bool) -> bool {
    asked.unwrap_or(is_amd)
}

/// A list that reads the top level `s`: while its in-place rebuild has not finished, it keeps
/// the build before's bottom levels and span too ([`Prev`]).
fn keep_prev(list: &HostList, s: &Structure) {
    if let Some(p) = s.prev.as_ref().filter(|p| !p.done.load(Ordering::Acquire)) {
        keep_span(list, &p.span);
        if let Some(holds) = &p.holds {
            keep_holds(list, holds);
        }
    }
}

impl Structure {
    /// The qword of `slot` as the card wrote it; 0 until then (volatile: written behind the
    /// CPU's back).
    fn qword(slot: &(Arc<PostBuild>, u32)) -> u64 {
        // SAFETY: the mapping of a buffer of at least `slot + 1` qwords, alive while `post` is;
        // the card writes it whole.
        unsafe { std::ptr::read_volatile(slot.0.data.cast::<u64>().add(slot.1 as usize)) }
    }

    /// The size a compaction copy recorded now compacts it to, if the card has written it: not
    /// 0 and no more than the structure. The copy reads the structure as its newest update left
    /// it: that update's compacted size once the card has run the update, else its full
    /// build's. The title compacts two fills after the build and updates the structure every
    /// fill in between, so the copy is recorded before the card has run the last update; the
    /// build's size is written whenever the title has read it (its readback is that qword, put
    /// into title memory after the list that wrote it has run, [`size_copied`]). D3D12 keeps an
    /// update's bytes ("the memory requirement for the output acceleration structure is the
    /// same as in the input") and does not say an update keeps the compacted size; the title
    /// takes it to, sizing the copy's destination from the build's. An update's size, written,
    /// that is larger than that range refuses the copy, counted ([`placed`]); one the card
    /// writes after the copy's recording is not seen here, and the card's copy takes that size:
    /// whether updates change it at all is counted ([`Structure::resized`]).
    fn compacted_size(&self) -> Option<u64> {
        let n = [&self.updated, &self.compacted].into_iter().flatten().map(Self::qword).find(|&n| n != 0)?;
        (n <= self.size).then_some(n)
    }

    /// Its newest update's compacted size, written, is not its full build's.
    fn resized(&self) -> bool {
        let written = |slot: &Option<(Arc<PostBuild>, u32)>| slot.as_ref().map(Self::qword).filter(|&n| n != 0);
        matches!((written(&self.updated), written(&self.compacted)), (Some(update), Some(build)) if update != build)
    }
}

/// A layer buffer the host builds of one call write their compacted sizes into
/// (D3D12 post-build information), a qword a structure built with `ALLOW_COMPACTION`: mapped,
/// zero until the card has written it. Held by the structures whose sizes it has (read at a
/// compaction copy) and by the list that writes it.
struct PostBuild {
    resource: ID3D12Resource,
    data: *mut u8,
    /// 2026-12-17 (`CMAC_RT_COMPACT_PREBUILT=1` only; ported from vodka v0.7.7, tag 6a4f304,
    /// GPL-3.0-or-later, whose producer claim ends at retirement): set once the submission of
    /// the rehydrate list that writes these sizes has finished on the card ([`PostLanded`]), a
    /// fence and not the qword turning non-zero. Why: a layer-initiated compaction copy has no
    /// title synchronisation behind it, so its source must be known finished. Never set (and
    /// never read) with the switch off.
    landed: std::sync::atomic::AtomicBool,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping only read.
unsafe impl Send for PostBuild {}
// SAFETY: as above.
unsafe impl Sync for PostBuild {}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Structure {}

/// The host structures by name, in address order: a card address in a [`Block`] for one the
/// title allocates, a title address of streamed memory for a prebuilt one (the two never meet:
/// [`structure_buffer`]). A range of streamed memory taken back finds the prebuilt structures
/// named in it ([`released`]); a block released, the structures in it ([`freed`]).
// (An RwLock since 2026-12-07, LarpCity upstream #1202 by way of dingus-schmingus 75c07a3,
// GPL-3.0-or-later: the recording threads' reads share it, [`map_read`].)
static MAP: std::sync::RwLock<Option<BTreeMap<u64, Structure>>> = std::sync::RwLock::new(None);

/// The last answer of each post-build slot of the title's staging buffer (its
/// address): the layer buffer holding the compacted size and where in its mapping. The title
/// numbers the slots from 0 in every build call, so at most its per-call limit of them exist.
static SLOTS: Mutex<BTreeMap<u64, (Arc<PostBuild>, usize)>> = Mutex::new(BTreeMap::new());

/// The title copies `len` bytes from `from` to `to` on `l` (its `CopyBufferRegion`). True if
/// `from` is a post-build slot the host answered ([`give_sizes`]): the title's copy of a
/// compacted size into the entry's readback buffer, which its CPU reads through `Map`
/// (`tex_readback_first_qword_q`). The host's size is stored at `to` when this list has run, in
/// place of the copy (the slot's bytes in title memory are not the answer when the copy is
/// recorded).
pub(crate) fn size_copied(l: &HostList, to: usize, from: usize, len: u64) -> bool {
    if len != 8 {
        return false;
    }
    if OFF_SLOTS.lock().unwrap_or_else(|e| e.into_inner()).contains(&(from as u64)) {
        l.defer_write(to as *mut u8, crate::queue::Written::Value(OFF_SIZE), 8);
        C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        return true;
    }
    let Some((post, at)) = SLOTS.lock().unwrap_or_else(|e| e.into_inner()).get(&(from as u64)).cloned() else {
        return false;
    };
    l.defer_write(to as *mut u8, crate::queue::Written::Mapped(at), 8);
    l.hold(Box::new(post));
    C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
    true
}

fn map() -> std::sync::RwLockWriteGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.write().unwrap_or_else(|e| e.into_inner())
}

/// [`MAP`] to read, beside other readers (2026-12-07).
fn map_read() -> std::sync::RwLockReadGuard<'static, Option<BTreeMap<u64, Structure>>> {
    MAP.read().unwrap_or_else(|e| e.into_inner())
}

/// Changes of what a top level's instance pass reads of the bottom levels in [`MAP`] (their
/// name, card address, buffer and copy), counted under the map's lock: [`live`] makes its
/// table again only after one.
static BOTTOMS: AtomicU64 = AtomicU64::new(1);

/// What the instance pass reads of a bottom level, with the chunks of its span (what a top
/// level built over it holds of its memory); `None` for a top level.
#[allow(clippy::type_complexity)]
fn bottom(s: &Structure) -> Option<(u64, usize, usize, Option<(u64, u32, u32)>)> {
    use windows::core::Interface;
    (!s.top).then(|| {
        (
            s.gpu,
            s.resource.as_raw() as usize,
            s.range.as_ref().map_or(0, |r| Arc::as_ptr(r) as usize),
            s.span.as_ref().map(|p| p.chunks()),
        )
    })
}

/// Maps `s` at `at`.
fn put(m: &mut BTreeMap<u64, Structure>, at: u64, s: Structure) {
    let new = bottom(&s);
    #[cfg(feature = "diagnostics")]
    with(&ENDED, |e| e.remove(&at));
    let old = m.insert(at, s);
    if new != old.as_ref().and_then(bottom) {
        // (Release, for [`live`]'s look without the map's lock: vodka c446437, 2026-12-10.)
        BOTTOMS.fetch_add(1, Ordering::Release);
    }
}

/// Takes the structure mapped at `at` out.
fn gone(m: &mut BTreeMap<u64, Structure>, at: u64) -> Option<Structure> {
    let old = m.remove(&at);
    if old.as_ref().is_some_and(|s| !s.top) {
        // (Release: as in [`put`], 2026-12-10.)
        BOTTOMS.fetch_add(1, Ordering::Release);
    }
    old
}

/// Appends bottom-level entries and their optional holds. The table and offsets have one
/// item per bottom level; the hold lists and ranges contain only present values.
fn live_parts<'a, I, B, L, S, R>(
    items: I,
    count: usize,
    buffer_key: impl Fn(&B) -> usize,
) -> (Vec<u64>, Vec<u32>, Vec<B>, Vec<L>, Vec<S>, Vec<R>)
where
    I: IntoIterator<
        Item = (
            bool,
            u64,
            u64,
            u32,
            &'a B,
            Option<&'a L>,
            Option<&'a S>,
            Option<&'a R>,
        ),
    >,
    B: Clone + 'a,
    L: Clone + 'a,
    S: Clone + 'a,
    R: Clone + 'a,
{
    let mut table = Vec::with_capacity(count * 2);
    let mut offsets = Vec::with_capacity(count);
    let mut buffers = Vec::new();
    let mut held_buffers = crate::host::FastSet::with_capacity_and_hasher(count, Default::default());
    let mut leases = Vec::with_capacity(count);
    let mut spans = Vec::with_capacity(count);
    let mut ranges = Vec::with_capacity(count);
    for (top, address, gpu, offset, buffer, lease, span, range) in items {
        if top {
            continue;
        }
        table.extend_from_slice(&[address, gpu]);
        offsets.push(offset);
        // Hold a buffer shared by several BLASes (a slab, or the arena's block) once,
        // without AddRef/Release for each BLAS in it.
        if held_buffers.insert(buffer_key(buffer)) {
            buffers.push(buffer.clone());
        }
        if let Some(lease) = lease {
            leases.push(lease.clone());
        }
        if let Some(span) = span {
            spans.push(span.clone());
        }
        if let Some(range) = range {
            ranges.push(range.clone());
        }
    }
    (table, offsets, buffers, leases, spans, ranges)
}

/// The bottom levels alive, as a top level's instance pass reads them: the table of (name,
/// card address) in the order of the names (the two equal for a structure the title
/// allocates; the pass puts a prebuilt one's card address in place of its title address),
/// beside each entry the pool offset of its copy, what a top level built from the table holds
/// ([`Holds`]), and the copies' ranges.
struct Live {
    /// (Empty, outside diagnostics builds, where the card's copy below was made: 2026-12-10.)
    table: Vec<u64>,
    offsets: Vec<u32>,
    /// The table's entries (bottom levels), whether the vectors were kept or not.
    entries: u32,
    /// The two arrays in a slab the card reads ([`LiveSlab`]), made once for this snapshot; `None`
    /// with `CMAC_RT_LIVE_SLAB=0`, or where no slab could be had: the instance pass then gets them
    /// copied into its list's scratch, as before.
    gpu: Option<LiveGpu>,
    holds: Arc<Holds>,
    ranges: Arc<Vec<Arc<Range>>>,
}

// ---- the live table's slab ----
//
// From vodka (skuza-oss/vodka, GPL-3.0-or-later) c446437, its port of larpcity/larp PR #1444 by
// eyyun (48743bf4, and af7b7b75 for the cap), 2026-12-10. The table of the bottom levels alive and
// their copies' offsets was copied into every list's upload scratch for every top level built, each
// frame, though it changes only when a bottom level does ([`BOTTOMS`]). It is now written once per
// snapshot into a slab in the card's memory that the CPU maps (a GPU upload heap, where the host
// has such heaps: the instance pass searches it on the card, not across the bus; else an upload
// buffer) and every top-level build until the next change binds that slice.
// `CMAC_RT_LIVE_SLAB=0` (or `off`): no slab, the copies as before. On by default, as vodka.

/// Whether the live table goes to a slab (`CMAC_RT_LIVE_SLAB`, on unless `0` or `off`; read once).
fn live_slab_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("CMAC_RT_LIVE_SLAB").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

/// Where a snapshot's two arrays lie in its slice of a slab: the byte offset of the offsets
/// behind the table, and the slice's bytes. Each array has at least 16 bytes (an empty snapshot's
/// root views) and starts on 256 bytes.
fn live_table_layout(table_words: usize, offset_words: usize) -> (u64, u64) {
    let table_bytes = (table_words as u64 * 8).max(16);
    let offsets_at = table_bytes.next_multiple_of(256);
    let offsets_bytes = (offset_words as u64 * 4).max(16);
    let total = (offsets_at + offsets_bytes).next_multiple_of(256);
    (offsets_at, total)
}

/// The least size of a slab: 2 MiB, dozens of snapshots of a few thousand bottom levels.
const LIVE_SLAB_MIN: u64 = 2 << 20;

/// The most bytes of slabs alive at once (the one being filled, those of snapshots lists still
/// hold, and those retired but not yet released): four slabs. Past it a snapshot gets no slab and
/// its lists copy the arrays into their scratch, as without the switch.
const LIVE_SLAB_MAX_BYTES: u64 = 4 * LIVE_SLAB_MIN;

/// The bytes of slabs alive, against their bound.
struct SlabBudget {
    max_bytes: u64,
    outstanding: AtomicU64,
}

impl SlabBudget {
    fn new(max_bytes: u64) -> Self {
        Self { max_bytes, outstanding: AtomicU64::new(0) }
    }

    /// Takes `bytes` of the budget, if it has them.
    fn try_reserve(self: &Arc<Self>, bytes: u64) -> Option<SlabReserve> {
        let mut cur = self.outstanding.load(Ordering::Acquire);
        loop {
            let next = cur.checked_add(bytes)?;
            if next > self.max_bytes {
                return None;
            }
            match self.outstanding.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(SlabReserve { bytes, budget: Arc::clone(self) }),
                Err(actual) => cur = actual,
            }
        }
    }

    #[cfg(test)]
    fn outstanding(&self) -> u64 {
        self.outstanding.load(Ordering::Acquire)
    }
}

/// A slab's bytes of the budget, given back when it is dropped: held by the slab, and with its
/// buffer by the host's retirement (`crate::host::retire`), so the budget has them back only when
/// the buffer is released, after the submissions that read it.
struct SlabReserve {
    bytes: u64,
    budget: Arc<SlabBudget>,
}

impl Drop for SlabReserve {
    fn drop(&mut self) {
        self.budget.outstanding.fetch_sub(self.bytes, Ordering::Release);
    }
}

/// A buffer the card reads and the CPU maps, filled from its start and never written twice at a
/// byte: a list that reads an older snapshot's slice is never overtaken by a newer one.
struct LiveSlab {
    resource: Option<ID3D12Resource>,
    reserve: Option<SlabReserve>,
    data: *mut u8,
    gpu: u64,
}
// SAFETY: D3D12 resources are free-threaded; each snapshot writes only its own slice.
unsafe impl Send for LiveSlab {}
// SAFETY: as above.
unsafe impl Sync for LiveSlab {}

impl Drop for LiveSlab {
    fn drop(&mut self) {
        let reserve = self.reserve.take();
        if let Some(resource) = self.resource.take() {
            // (the reserve with it: the budget gets the bytes back when the buffer is released)
            crate::host::retire((resource, reserve));
        }
    }
}

/// The slab being filled: how much of it is taken.
struct LiveSlabCursor<S> {
    slab: Arc<S>,
    used: u64,
    cap: u64,
}

/// The slabs' allocator: slices of the slab being filled, a new slab under the budget when it is
/// full (generic over the slab for the tests).
struct LiveSlabPool<S> {
    cursor: Mutex<Option<LiveSlabCursor<S>>>,
    budget: Arc<SlabBudget>,
}

impl<S> LiveSlabPool<S> {
    fn new(max_bytes: u64) -> Self {
        Self { cursor: Mutex::new(None), budget: Arc::new(SlabBudget::new(max_bytes)) }
    }

    /// `total` bytes of the slab being filled and their offset in it, or of a new slab of
    /// `total.max(min_cap)` bytes that `make_slab` makes under the budget. `None` when the budget
    /// has no room for a new slab, or it cannot be made.
    fn carve_or_alloc<F>(&self, total: u64, min_cap: u64, make_slab: F) -> Option<(Arc<S>, u64)>
    where
        F: FnOnce(u64, SlabReserve) -> Option<S>,
    {
        let existing = {
            let mut cur = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
            cur.as_mut().and_then(|c| {
                let end = c.used.checked_add(total)?;
                if end <= c.cap {
                    let at = c.used;
                    c.used = end;
                    Some((c.slab.clone(), at))
                } else {
                    None
                }
            })
        };
        if let Some(pair) = existing {
            return Some(pair);
        }
        let cap = total.max(min_cap);
        let reserve = self.budget.try_reserve(cap)?;
        let slab = Arc::new(make_slab(cap, reserve)?);
        let old = {
            let mut cur = self.cursor.lock().unwrap_or_else(|e| e.into_inner());
            cur.replace(LiveSlabCursor { slab: slab.clone(), used: total, cap })
        };
        // (the slab before: dropped outside the lock, retired when no snapshot holds it)
        drop(old);
        Some((slab, 0))
    }
}

fn live_slab_pool() -> &'static LiveSlabPool<LiveSlab> {
    static POOL: OnceLock<LiveSlabPool<LiveSlab>> = OnceLock::new();
    POOL.get_or_init(|| LiveSlabPool::new(LIVE_SLAB_MAX_BYTES))
}

/// A snapshot's slice of a slab: the card addresses of its table and of its offsets.
struct LiveGpu {
    slab: Arc<LiveSlab>,
    table_gpu: u64,
    offsets_gpu: u64,
}

/// `table` and `offsets` written into a slice of the slab being filled ([`live_slab_pool`]);
/// `None` with the switch off, without room under the budget, or where no buffer can be made.
fn upload_live_tables(table: &[u64], offsets: &[u32]) -> Option<LiveGpu> {
    if !live_slab_on() {
        return None;
    }
    let (offsets_at, total) = live_table_layout(table.len(), offsets.len());
    let (slab, slice_at) = live_slab_pool().carve_or_alloc(total, LIVE_SLAB_MIN, |cap, reserve| {
        let host = host()?;
        let (resource, data) = (!crate::hwinfo::no_bar_for("rays"))
            .then(|| host.card_mapped_buffer(crate::hostmem::Pool::RayTracing, cap))
            .flatten()
            .or_else(|| host.upload_buffer(crate::hostmem::Pool::RayTracing, cap))?;
        crate::host::name(&resource, || "host ray tracing: live bottom-level table slab".into());
        // SAFETY: a live buffer.
        let gpu = unsafe { resource.GetGPUVirtualAddress() };
        Some(LiveSlab { resource: Some(resource), reserve: Some(reserve), data, gpu })
    })?;
    // SAFETY: `[slice_at, slice_at + total)` of the slab's mapping is this snapshot's alone, and
    // both arrays fit their parts of it ([`live_table_layout`]); an empty array's 16 bytes are
    // zeroed (the pass binds them and reads none).
    unsafe {
        let base = slab.data.add(slice_at as usize);
        if table.is_empty() {
            std::ptr::write_bytes(base, 0, 16);
        } else {
            std::ptr::copy_nonoverlapping(table.as_ptr().cast::<u8>(), base, table.len() * 8);
        }
        let offsets_ptr = base.add(offsets_at as usize);
        if offsets.is_empty() {
            std::ptr::write_bytes(offsets_ptr, 0, 16);
        } else {
            std::ptr::copy_nonoverlapping(offsets.as_ptr().cast::<u8>(), offsets_ptr, offsets.len() * 4);
        }
    }
    let base_gpu = slab.gpu + slice_at;
    Some(LiveGpu { slab, table_gpu: base_gpu, offsets_gpu: base_gpu + offsets_at })
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Live {}
// SAFETY: as above.
unsafe impl Sync for Live {}

/// [`Live`]s made, for the report.
static TABLES: AtomicU64 = AtomicU64::new(0);

/// The last [`Live`] made and the count of [`BOTTOMS`] it was made at.
// (An RwLock since 2026-12-10, vodka c446437: the builds' looks at an unchanged snapshot share it.)
static LIVE: std::sync::RwLock<Option<(u64, Arc<Live>)>> = std::sync::RwLock::new(None);

/// The bottom levels alive now ([`Live`]): the one made last while no bottom level changed
/// since, else made here (the map is locked for the reading of its entries only).
fn live() -> Arc<Live> {
    // No bottom level changed since the snapshot kept: taken under the shared lock, with neither
    // the map's lock nor an exclusive one (vodka c446437, 2026-12-10).
    let current = BOTTOMS.load(Ordering::Acquire);
    if let Some((made_at, live)) = LIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *made_at == current
    {
        return live.clone();
    }
    let mut kept = LIVE.write().unwrap_or_else(|e| e.into_inner());
    let (at, table, offsets, buffers, leases, spans, ranges) = {
        let m = map_read();
        let at = BOTTOMS.load(Ordering::Acquire);
        if let Some((made_at, live)) = kept.as_ref()
            && *made_at == at
        {
            return live.clone();
        }
        // Build the persistent arrays directly, in the order of title addresses.
        let count = m.as_ref().map_or(0, |m| m.values().filter(|s| !s.top).count());
        let items = m
            .as_ref()
            .into_iter()
            .flat_map(|m| m.iter())
            .map(|(&address, s)| {
                (
                    s.top,
                    address,
                    s.gpu,
                    s.range.as_ref().map_or(NONE, |r| r.at as u32),
                    &s.resource,
                    s.lease.as_ref(),
                    s.span.as_ref(),
                    s.range.as_ref(),
                )
            });
        let (table, offsets, buffers, leases, spans, ranges) =
            live_parts(items, count, |r| r.as_raw() as usize);
        (at, table, offsets, buffers, leases, spans, ranges)
    };
    // From LarpCity (larpcity/larp, GPL-3.0) #6124 559c45bc4 (Logan): [`live_parts`] holds a buffer several
    // bottom levels share (a slab, the arena's block) once as it goes, so the sort and dedup that cloned
    // (AddRef) every bottom level's buffer and released the copies are gone (2026-12-12, round 8).
    // The two arrays in a slab the card reads, once for this snapshot ([`upload_live_tables`],
    // vodka c446437, 2026-12-10); with them there the vectors are needed by diagnostics only.
    let entries = (table.len() / 2) as u32;
    let gpu = upload_live_tables(&table, &offsets);
    #[cfg(not(feature = "diagnostics"))]
    let (table, offsets) = if gpu.is_some() { (Vec::new(), Vec::new()) } else { (table, offsets) };
    let live = Arc::new(Live {
        table,
        offsets,
        entries,
        gpu,
        ranges: Arc::new(ranges),
        holds: Arc::new(Holds { buffers, leases, spans }),
    });
    TABLES.fetch_add(1, Ordering::Relaxed);
    let old = kept.replace((at, live.clone()));
    // (the snapshot before, and its slab's hold, dropped outside the lock)
    drop(kept);
    drop(old);
    live
}

/// What a top level holds of the bottom levels alive when it was built ([`Live`]): the buffers
/// they lie in, each once (the arena's [`Block`], the [`Slab`]s), the prebuilt ones'
/// ranges ([`Lease`]) and the spans of the others' bytes in a reserved block ([`Span`]), so
/// that no buffer a top level's instances may name is released, no slab range is another
/// structure's, and no chunk of a bottom level's memory is unmapped, while the top level stands
/// or a list that built or used it is not reset (a top-level build may read its bottom levels).
/// (A range of the arena is the title's to hand out again, by its own order.)
struct Holds {
    #[allow(dead_code)]
    buffers: Vec<ID3D12Resource>,
    #[allow(dead_code)]
    leases: Vec<Arc<Lease>>,
    #[allow(dead_code)]
    spans: Vec<Arc<Span>>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Holds {}
// SAFETY: as above.
unsafe impl Sync for Holds {}

/// What a top level holds, held by a list as one thing.
struct Held(#[allow(dead_code)] Arc<Holds>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Held {}

/// `list` keeps what a top level holds until it is reset: the set once, whatever its
/// length.
fn keep_holds(list: &HostList, holds: &Arc<Holds>) {
    if list.first(Arc::as_ptr(holds) as usize) {
        list.hold(Box::new(Held(holds.clone())));
    }
}

/// `list` keeps the span of a structure's bytes (if it has one) until it is reset: once.
fn keep_span(list: &HostList, span: &Option<Arc<Span>>) {
    if let Some(span) = span
        && list.first(Arc::as_ptr(span) as usize)
    {
        list.hold(Box::new(span.clone()));
    }
}

/// The record at `at` ends, as the title gives the memory there back (counted: a structure
/// was there, or none was).
fn end_at(at: u64) {
    let gone = map().as_mut().and_then(|m| gone(m, at));
    C[if gone.is_some() { C_FREED } else { C_FREED_OTHER }].fetch_add(1, Ordering::Relaxed);
    ended(at, gone);
}

/// The structure at `at`, taken out of the map, ends: the heap slots that show it stop, and the
/// diagnostics' records of it. Dropped here, with no lock of this module held: its buffer, and
/// its range of a [`Slab`], live on while a top level or a list holds them.
fn ended(at: u64, gone: Option<Structure>) {
    // The heap slots that show it keep it until the title writes them again.
    if let Some(old) = heap_slots().as_mut().and_then(|s| s.built.remove(&at)) {
        crate::host::retire(old);
    }
    #[cfg(feature = "diagnostics")]
    {
        with(&MADE, |m| m.remove(&at));
        with(&TOPS, |m| m.remove(&at));
    }
    drop(gone);
}

/// The streaming allocator takes back `[at, at + len)` of its arena (`crate::pager`, a block or
/// a small page's slots, beside `crate::pieces::released`): the structures named in it end, as
/// [`freed`] ends one. On the console a prebuilt structure is bytes of its resource's memory
/// and goes with it; the title frees none. A structure the title
/// allocates is named by a card address, which never lies in streamed memory's range
/// ([`structure_buffer`]), so only prebuilt ones are found here (any other is counted).
///
/// Called under the title's pager lock and the allocator's, from a title thread: this module's
/// locks are taken one at a time here ([`MAP`], then [`HEAP_SLOTS`], the diagnostics' maps, and
/// [`SLABS`] and the positions' pool as the structures drop), and no lock of this module is held
/// where the pager's are taken.
pub(crate) fn released(at: usize, len: usize) {
    if made().is_none() || len == 0 {
        return;
    }
    let (from, to) = (at as u64, at as u64 + len as u64);
    let ended_here: Vec<(u64, Structure)> = {
        let mut m = map();
        let Some(m) = m.as_mut() else { return };
        let names: Vec<u64> = m.range(from..to).map(|(&a, _)| a).collect();
        names.into_iter().filter_map(|a| gone(m, a).map(|s| (a, s))).collect()
    };
    for (name, s) in ended_here {
        C[C_ENDED_WITH_MEMORY].fetch_add(1, Ordering::Relaxed);
        if s.lease.is_none() {
            C[C_ENDED_UNLEASED].fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(feature = "diagnostics")]
        with(&ENDED, |e| e.insert(name, ()));
        ended(name, Some(s));
    }
}

/// The host GPU address of the top level a structure view names, for a translated query
/// (`draw.rs`): the host structure mapped at `title`, else our empty one; kept alive with
/// what it holds until `list` is reset. `None` before [`Ready`] is made: the dispatch is
/// dropped. Counted for the program `hash` (as logs name it), whose structure view `view`
/// (its slot: `sites::view_slot` for a program of the table, the `k` a replacement's
/// declaration gives otherwise) this is.
///
/// Beside it, from the same look-up, the address of that top level's instance array
/// ([`SLOT_INSTANCES`]): for the empty top level, or one with no instances, the pool's start
/// (a top level with no instances has no hit, so it is not read).
pub(crate) fn structure(list: &HostList, title: Option<u64>, hash: &str, view: u32) -> Option<(u64, u64)> {
    #[cfg(feature = "diagnostics")]
    if let (Some(t), Some(k)) = (title, u64::from_str_radix(hash, 16).ok().and_then(cmac_shader::emit::sites::program)) {
        with(&BOUND_TOPS, |m| m.insert((k, view), t));
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = view;
    let ready = made();
    let Some(ready) = ready else {
        count(hash, P_DROPPED);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                "host ray tracing: a program translated with ray queries is dispatched before the host side is ready \
                 (no builder call yet, the builder not hooked, or the tier refused): its dispatches are dropped until it is"
            );
        });
        return None;
    };
    // Ray tracing off on a native Windows AMD card: dropped, not bound to the empty top
    // level (`CMAC_EMPTY_TLAS_FALLBACK`; 2026-12-11, MiniXS ccf6498). Nothing is built
    // while off, so no host top level could be bound either.
    if off_drops_queries() {
        count(hash, P_DROPPED);
        return None;
    }
    list.note_rt_read();
    let pool = ready.copies.gpu;
    if let Some(title) = title
        && let Some(s) = map_read().as_ref().and_then(|m| m.get(&title)).filter(|s| s.top)
    {
        list.keep(&s.resource);
        keep_span(list, &s.span);
        if let Some(holds) = &s.holds {
            keep_holds(list, holds);
        }
        keep_prev(list, s);
        if let Some(r) = &s.ranges {
            list.hold(Box::new(r.clone()));
        }
        let array = match &s.range {
            Some(r) => {
                list.hold(Box::new(r.clone()));
                pool + r.at
            }
            None => pool,
        };
        count(hash, P_BOUND_HOST);
        return Some((s.gpu, array));
    }
    // Ray tracing on, the title's top level not built yet (world entry): dropped rather than
    // traced over the empty top level on native Windows AMD ([`unbuilt_drops`], 2026-12-22).
    if drops_unbuilt(title, unbuilt_drops()) {
        count(hash, P_DROPPED);
        // (o66-measure, follow-up 3: once a program, the title's address and what the map holds
        // there; CMAC_AMD_O66_MEASURE on an AMD card only.)
        crate::amd_speed::o66_measure::unbuilt_drop(hash, title, || held_at(title));
        note_unbuilt_drop(hash);
        return None;
    }
    list.keep(&ready.empty);
    count(hash, P_BOUND_EMPTY);
    Some((ready.empty_gpu, pool))
}

// ---- the prebuilt structures' buffers ----

/// The size of a [`Slab`] on a card of 10 GiB or more (and where the adapter's size is not
/// known). Structures are ranges of it on 256 bytes, so a structure costs its own bytes and not
/// the 64 KiB a buffer of its own is placed on; one slab is one piece of a heap of
/// `crate::heaps` (made and released without the kernel's allocation).
const SLAB: u64 = 4 << 20;

/// Whether the card has under 10 GiB of its own memory, by the adapter's figure (read once, so
/// the slabs' geometry never changes in a run).
fn tight_vram() -> bool {
    static TIGHT: OnceLock<bool> = OnceLock::new();
    *TIGHT.get_or_init(|| host().is_some_and(|h| tight_vram_for(h.adapter_memory())))
}

fn tight_vram_for(dedicated: u64) -> bool {
    dedicated != 0 && dedicated < 10 << 30
}

/// A [`Slab`]'s size: 2 MiB on a card under 10 GiB, where a half-used 4 MiB slab is a larger
/// share of the card, else [`SLAB`]. From vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later),
/// 82200c5 (2 MiB RT slabs for 8 GB cards).
fn slab_size(tight: bool) -> u64 {
    if tight { 2 << 20 } else { SLAB }
}

/// A structure's bytes on 256, the slab it takes, and whether that slab is its own: one over
/// half a slab would leave the rest of it to smaller ones only (as `crate::pieces` gives a
/// piece over half a large buffer a buffer of its own). From vodka 0.8.1, 82200c5.
fn slab_layout(size: u64, regular: u64) -> (u64, u64, bool) {
    let len = size.max(1).next_multiple_of(256);
    let own = len > regular / 2;
    (len, if own { len } else { regular }, own)
}

/// A buffer of the layer's in the structures' state that prebuilt structures lie in, several to
/// it, each in a range on 256 bytes (D3D12's alignment of a structure's address) ([`Lease`]).
struct Slab {
    resource: ID3D12Resource,
    gpu: u64,
    len: u64,
    free: Runs,
    /// A slab of one structure over half a slab ([`slab_layout`]).
    own: bool,
    /// Holds compacted copies (2026-12-20, [`segregate_slabs`]); else builds.
    compacted: bool,
    /// Bytes leased.
    used: u64,
}

/// The slabs by the order they were made in, which is the order a range is looked for in: the
/// oldest fill first, and the newest are the first to empty and go.
struct Slabs {
    by_id: BTreeMap<u64, Slab>,
    next: u64,
    /// Leases alive and their bytes, for the report.
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    leases: u64,
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    leased: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Slabs {}

static SLABS: Mutex<Slabs> = Mutex::new(Slabs { by_id: BTreeMap::new(), next: 0, leases: 0, leased: 0 });

fn slabs() -> std::sync::MutexGuard<'static, Slabs> {
    SLABS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A structure's range of a [`Slab`]: its bytes are free again when its last holder drops it.
/// The holders are the structure and every top level built while the structure was alive
/// ([`Holds`]), with the lists that built or bound such a top level until their reset. So a
/// range is another structure's only once no top level that could name the first stands or is
/// in a list not yet run: when the title takes a resource's memory back relative to the last
/// top level that named its structure was not read in the title, so the layer does not rest on
/// it (the positions' copies are held the same way, [`Range`]).
///
/// A slab whose last range is given back leaves [`SLABS`] and its buffer is let go once the
/// submissions in flight have run (`crate::host::retire`).
struct Lease {
    slab: u64,
    at: u64,
    len: u64,
    resource: ID3D12Resource,
    /// The range's card address.
    gpu: u64,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Lease {}

/// 2026-12-20. Whether compacted copies and builds take slabs of their own kind
/// (`CMAC_RT_COMPACT_SEGREGATE`, on unless `0`/`off`/`false`/`no`, as vodka ships its
/// `LARP_RT_COMPACT_SEGREGATE`). A build's range is short-lived (a compaction gives it back
/// once its copy lands); in the same slab as long-lived compacted copies it holds the whole
/// slab after the copy. Kept apart, and each range put in the busiest slab of its kind with
/// room, the build slabs empty and go. Read once.
///
/// Ported from vodka 0.8.1 (skuza-oss/vodka, GPL-3.0-or-later) 07bf934 (its C2 compaction,
/// `segregate_slabs` in `larp-gpu`'s `rt.rs`).
fn segregate_slabs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| segregate_asked(std::env::var("CMAC_RT_COMPACT_SEGREGATE").ok().as_deref()))
}

fn segregate_asked(value: Option<&str>) -> bool {
    value.is_none_or(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

/// Of the slabs `s`, the busiest (most bytes leased) not [`Slab::own`] of kind `compacted` with
/// a free run of `len` bytes, so quieter slabs drain ([`segregate_slabs`]).
fn pick_slab(s: &BTreeMap<u64, Slab>, len: u64, compacted: bool) -> Option<u64> {
    s.iter()
        .filter(|(_, b)| !b.own && b.compacted == compacted && b.len - b.used >= len && b.free.can_fit(len))
        .max_by_key(|(_, b)| b.used)
        .map(|(&id, _)| id)
}

impl Lease {
    /// A range for a structure of `size` bytes ([`pick_slab`]), else in a new slab; over half
    /// a slab, a slab of its own. `compacted`: the range holds a compacted copy, which stays,
    /// not a build. `None` when no buffer could be made (counted).
    fn take(size: u64, compacted: bool) -> Option<Lease> {
        let (len, whole, own) = slab_layout(size, slab_size(tight_vram()));
        let mut s = slabs();
        let found = if own {
            None
        } else if segregate_slabs() {
            pick_slab(&s.by_id, len, compacted).and_then(|id| s.by_id.get_mut(&id)?.free.take(len).map(|at| (id, at)))
        } else {
            // (Off: the first slab with room, of either kind, as 2.0 did.)
            s.by_id.iter_mut().find_map(|(&id, b)| b.free.take(len).map(|at| (id, at)))
        };
        let (id, at) = match found {
            Some(f) => f,
            None => {
                let (resource, _) = structure_buffer(whole, "ray tracing prebuilt structures", false, own)?;
                crate::host::name(&resource, || "host ray tracing: prebuilt structures".into());
                // SAFETY: a live buffer.
                let gpu = unsafe { resource.GetGPUVirtualAddress() };
                let mut free = Runs::new(whole);
                let at = free.take(len)?;
                let id = s.next;
                s.next += 1;
                s.by_id.insert(id, Slab { resource, gpu, len: whole, free, own, compacted, used: 0 });
                C[C_SLABS_MADE].fetch_add(1, Ordering::Relaxed);
                (id, at)
            }
        };
        let b = s.by_id.get_mut(&id)?;
        b.used += len;
        let (resource, gpu) = (b.resource.clone(), b.gpu + at);
        s.leases += 1;
        s.leased += len;
        Some(Lease { slab: id, at, len, resource, gpu })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let emptied = {
            let mut s = slabs();
            s.leases -= 1;
            s.leased -= self.len;
            match s.by_id.get_mut(&self.slab) {
                Some(b) => {
                    b.free.give(self.at, self.len);
                    b.used -= self.len;
                    if b.used == 0 { s.by_id.remove(&self.slab) } else { None }
                }
                None => None,
            }
        };
        if let Some(b) = emptied {
            C[C_SLABS_RELEASED].fetch_add(1, Ordering::Relaxed);
            crate::host::retire(b.resource);
        }
    }
}

/// The slabs now: (leases, their bytes, slabs, their bytes, slabs of one structure each).
#[cfg(feature = "diagnostics")]
fn slab_counts() -> (u64, u64, usize, u64, usize) {
    let s = slabs();
    let own = s.by_id.values().filter(|b| b.own).count();
    (s.leases, s.leased, s.by_id.len(), s.by_id.values().map(|b| b.len).sum(), own)
}

// ---- o66-measure (CMAC_AMD_O66_MEASURE, AMD only; read only, nothing reset) ----

/// The counts of `crate::amd_speed::o66_measure::RT_COUNTS`' order, since the start (a
/// diagnostics report resets them; the reader takes that).
pub(crate) fn o66_counts() -> [u64; 8] {
    [C_CALL_BUILDS, C_CALL_REHYDRATES, C_CALL_COPIES, C_BUILDS, C_REHYDRATES, C_REHYDRATE_OVER, C_UPDATE_WITHOUT, C_UPDATE_RESIZED]
        .map(|i| C[i].load(Ordering::Relaxed))
}

/// Ray tracing's memory now: structures alive, their bytes, top levels, the scratch's most a
/// call, the prebuilt structures' buffers' bytes and count.
pub(crate) fn o66_memory() -> [u64; 6] {
    let (alive, bytes, tops) = map_read().as_ref().map_or((0, 0, 0), |m| {
        (m.len() as u64, m.values().map(|s| s.size).sum::<u64>(), m.values().filter(|s| s.top).count() as u64)
    });
    let (slabs, slab_bytes) = {
        let s = slabs();
        (s.by_id.len() as u64, s.by_id.values().map(|b| b.len).sum::<u64>())
    };
    [alive, bytes, tops, SCRATCH_MOST.load(Ordering::Relaxed), slab_bytes, slabs]
}

/// What the map holds at the title's address `title` (follow-up 3's line).
fn held_at(title: Option<u64>) -> crate::amd_speed::o66_measure::HeldAt {
    use crate::amd_speed::o66_measure::HeldAt;
    let Some(t) = title else { return HeldAt::NoAddress };
    let m = map_read();
    let Some(m) = m.as_ref() else { return HeldAt::Nothing };
    if let Some(s) = m.get(&t) {
        return HeldAt::Structure { top: s.top, size: s.size };
    }
    match m.range(..t).next_back() {
        Some((&at, s)) if t < at.saturating_add(s.size) => HeldAt::Inside { top: s.top, below: t - at, size: s.size },
        _ => HeldAt::Nothing,
    }
}

// ---- the title's structure memory ----
//
// Lock order: the title's arena lock (taken inside its size and owns entries, `crate::bvh`)
// is never taken while a lock of this module is held; [`BLOCKS`] is taken alone, or before
// [`MAP`]'s ([`range_at`] lets it go first; [`freed`] takes them one after the other); the
// slabs' lock ([`SLABS`]) is held while a structure buffer is made, which takes no other lock
// of this module. A structure dropped under [`MAP`]'s lock gives its range back ([`SLABS`], the
// positions' pool): those are taken after [`MAP`]'s there and never before it. The reserved
// buffers' lock (`crate::sparse`) comes after every lock of this module: a span is taken or
// dropped under any of them or none (a record, a range, what a top level holds or a heap slot
// shows dropped under its lock; [`placed`] takes one with [`BLOCKS`] let go), and that module
// takes none of this one's.

/// A block of structure memory the title asked for (`xmem_alloc_wc_256_or_break`): a host
/// buffer in the structures' state, named by its card address ([`BLOCKS`]). It is a reserved
/// buffer ([`Sparse`], chunks of [`BLOCK_CHUNK`]) mapped where structures lie ([`placed`]):
/// the title sizes the arena's block for all it may hold and a top level's for its capacity,
/// not its instance count, and a structure in it is named by its address there. Where a
/// reserved buffer cannot be made the block is made whole.
struct Block {
    resource: ID3D12Resource,
    /// The reserved buffer it is; `None` for a block made whole.
    sparse: Option<Arc<Sparse>>,
    /// The size the title asked for.
    len: u64,
    /// The buffer's bytes (the size on D3D12's or a heap piece's step, or on a reserved
    /// buffer's chunk).
    width: u64,
    /// The title's arena lies over it (seen when a build or copy was given a range of it).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    arena: bool,
}

/// The blocks alive by card address, and the addresses of blocks the title's own function made
/// where no buffer could be made (title memory: no structure is built there, and their free is
/// the title's).
struct Blocks {
    by_gpu: BTreeMap<u64, Block>,
    title: BTreeSet<u64>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Blocks {}

static BLOCKS: Mutex<Blocks> = Mutex::new(Blocks { by_gpu: BTreeMap::new(), title: BTreeSet::new() });

fn blocks() -> std::sync::MutexGuard<'static, Blocks> {
    BLOCKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Buffers made one after another that met streamed memory's range, at most, before the
/// making is given up (a block or slab then has no buffer).
const ASIDE_MOST: usize = 16;

/// A device-local buffer of `size` bytes in the structures' state (`what` it is for, as
/// [`buffer`] logs it) whose card range does not meet the address range of streamed memory
/// (`crate::pager::meets_window`): one that does is kept aside until another is made, then
/// released (never named by anything, it goes at once), so that the next is not the same
/// range again. A structure in such a buffer is named by its card address, a prebuilt one by
/// its address in streamed memory: so no name is both, and the title's window test on a top
/// level's view address (`xmem_bvh_tlas_srv_init_q`, which rebases an address inside window
/// A) is never true. With `reserved`, a reserved buffer ([`Sparse`], chunks of
/// [`BLOCK_CHUNK`]; its card range is its whole size, and one set aside costs no memory) where
/// one can be made, else a whole one. `None` when no buffer could be made, or every one tried
/// met the range.
fn structure_buffer(size: u64, what: &'static str, reserved: bool, own: bool) -> Option<(ID3D12Resource, Option<Arc<Sparse>>)> {
    const STATE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE;
    let mut aside = Vec::new();
    loop {
        let sparse = if reserved { Sparse::new(size, BLOCK_CHUNK, STATE, Class::Structures) } else { None };
        let made = match sparse {
            Some(s) => {
                crate::host::note_buffer(what, s.resource(), size);
                (s.resource().clone(), Some(s))
            }
            None => {
                if reserved {
                    crate::sparse::whole(Class::Structures);
                }
                // 2026-12-17. The optional fixed heap class applies only to prebuilt slabs.
                // A shared slab picks its heap by the fixed heap it is a piece of, not by its own
                // size: two 2 MiB slabs share one (vodka 0.8.1, 82200c5).
                let heap = if own || size > crate::heaps::FIXED_TILE_HEAP { size } else { crate::heaps::FIXED_TILE_HEAP };
                let kind = if reserved { Some(crate::heaps::Kind::Card) } else { crate::heaps::rt_slab_kind(heap, own) };
                (buffer_placed(size, STATE, what, kind)?, None)
            }
        };
        // SAFETY: a live buffer.
        let (gpu, width) = unsafe { (made.0.GetGPUVirtualAddress(), made.0.GetDesc().Width) };
        if !crate::pager::meets_window(gpu, width) {
            return Some(made);
        }
        C[C_ASIDE].fetch_add(1, Ordering::Relaxed);
        if aside.len() >= ASIDE_MOST {
            tracing::warn!(
                tries = ASIDE_MOST + 1,
                size,
                "host ray tracing: every structure buffer made met streamed memory's address range; none is made"
            );
            return None;
        }
        aside.push(made);
    }
}

/// In place of `xmem_alloc_wc_256_or_break(size)`: a host buffer of `size` bytes in the
/// structures' state ([`structure_buffer`]), and its card address, the name the title uses for
/// the block from now on. The title's own function (`title`) makes it without host ray tracing
/// ([`ready`]), and where no buffer could be made: rather than a null the title breaks on,
/// title memory, in which every build is then refused as in no block of ours (counted, said
/// once), and whose free is the title's.
pub(crate) fn block(size: u64, title: impl FnOnce(u64) -> u64) -> u64 {
    if ready().is_none() {
        return title(size);
    }
    let Some((resource, sparse)) = structure_buffer(size, "ray tracing structure memory", true, false) else {
        C[C_BLOCKS_TITLE].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                size,
                "host ray tracing: no buffer for a block of the title's structure memory; the title's function makes it \
                 in title memory, and no structure is built in it"
            );
        });
        let at = title(size);
        if at != 0 {
            blocks().title.insert(at);
        }
        return at;
    };
    crate::host::name(&resource, || format!("host ray tracing: structure memory, {size} bytes"));
    // SAFETY: a live buffer.
    let (gpu, width) = unsafe { (resource.GetGPUVirtualAddress(), resource.GetDesc().Width) };
    blocks().by_gpu.insert(gpu, Block { resource, sparse, len: size, width, arena: false });
    C[C_BLOCKS_MADE].fetch_add(1, Ordering::Relaxed);
    tracing::trace!(at = format_args!("{gpu:#x}"), size, "host ray tracing: a block of the title's structure memory made");
    gpu
}

/// In place of `xmem_free_bvh(at)`: what the title gives back. True: the title's own function
/// runs after (it gives the address to the arena or the write-combined heap).
///
/// - A range the title's arena handed out (its owns entry, then its size entry not 0): the
///   record there ends, and the arena has the range back by the title's own free.
/// - A block of ours: the records in it end and its buffer is released once the submissions in
///   flight have run (`crate::host::retire`; a list or top level holding it keeps it until
///   then). The arena's block has the address of the first range the arena can hand out: the
///   arena's size entry tells them apart, 0 for its base when nothing is handed out there,
///   which is so whenever the title frees the block (at a re-creation after everything was
///   evicted, while the old arena is current; at the device's end, with the arena gone).
/// - A block the title's function made (no buffer): the title's.
/// - Anything else (no caller was found to pass one: a prebuilt entry's +0x20 is freed only
///   when the write-combined heap owns it, `xmem_bvh_deferred_free_list_flush_q`): counted,
///   its record (if any) ends, and the title's function does what it does with it.
///
/// Without host ray tracing nothing here was made, and the title's function runs.
pub(crate) fn freed(at: u64) -> bool {
    if at == 0 || made().is_none() {
        return true;
    }
    // The title's arena first: its entries take a lock of the title's.
    if crate::bvh::in_arena(at) && crate::bvh::handed_out(at) != 0 {
        end_at(at);
        arrays_end(at, 1);
        return true;
    }
    let (block, title) = {
        let mut b = blocks();
        match b.by_gpu.remove(&at) {
            Some(block) => (Some(block), false),
            None => (None, b.title.remove(&at)),
        }
    };
    if let Some(block) = block {
        let ended_here: Vec<(u64, Structure)> = {
            let mut m = map();
            m.as_mut().map_or_else(Vec::new, |m| {
                let names: Vec<u64> = m.range(at..at + block.len).map(|(&a, _)| a).collect();
                names.into_iter().filter_map(|a| gone(m, a).map(|s| (a, s))).collect()
            })
        };
        for (name, s) in ended_here {
            ended(name, Some(s));
        }
        arrays_end(at, block.len);
        C[C_BLOCKS_RELEASED].fetch_add(1, Ordering::Relaxed);
        // (a reserved block's memory goes once no span of it is left either)
        crate::host::retire((block.resource, block.sparse));
        return false;
    }
    if !title {
        C[C_FREED_NEITHER].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                "host ray tracing: the title frees structure memory at an address that is neither a range its arena \
                 handed out nor a block; the title's function frees it (the first 8 are said)"
            );
        }
        end_at(at);
        arrays_end(at, 1);
    }
    true
}

/// The block a structure the title allocated at `dest` lies in, and the size of the range the
/// title gave it: the arena's size entry for an address in the arena's block (0 for one it did
/// not hand out), the block's size for a block's own address, else 0; with the block's
/// reserved buffer and `dest`'s offset in it. `None`: in no block of ours. Calls the arena's
/// entries, which take a lock of the title's: with no lock of the layer held.
#[allow(clippy::type_complexity)]
fn range_at(dest: u64) -> Option<(ID3D12Resource, u64, Option<(Arc<Sparse>, u64)>)> {
    let in_arena = crate::bvh::in_arena(dest);
    let handed = if in_arena { crate::bvh::handed_out(dest) } else { 0 };
    let mut b = blocks();
    let (&base, block) = b.by_gpu.range_mut(..=dest).next_back()?;
    if dest >= base + block.len {
        return None;
    }
    let range = if in_arena {
        block.arena = true;
        handed
    } else if dest == base {
        block.len
    } else {
        0
    };
    Some((block.resource.clone(), range, block.sparse.clone().map(|s| (s, dest - base))))
}

/// Where a build or copy of the title's at `dest` goes: its block's buffer, when the host's
/// size `need` fits the range the title gave it ([`range_at`]), with the span of its `need`
/// bytes in a reserved block: taken here, so that they are mapped before the list that writes
/// them runs (a chunk is mapped before the first build into it: mapping a tile into an
/// acceleration structure invalidates its contents). Else refused, counted, and the record at
/// `dest` ends (the title's structure there is not built); refused too where no heap memory can
/// be had for the span (counted by `crate::sparse`). `what`: the kind of call, for the line.
///
/// 2026-12-11: a bottom level (`top` false) whose host size is larger than the range the title
/// gave it goes into a range of a slab instead ([`Placement::Slab`], [`Lease`]), as a prebuilt
/// structure does: a top level's instances name it by the title's address, which the layer
/// turns into the host's ([`needs_blas_slab`]). A top level still has to fit at its address.
/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) 79a6612, its issue #158, PR #178 by Jaerin.
/// `CMAC_BLAS_SLAB=0` refuses them as before.
fn placed(dest: u64, need: u64, top: bool, what: &'static str) -> Option<Placement> {
    let refuse = |why: Option<usize>| {
        if let Some(why) = why {
            C[why].fetch_add(1, Ordering::Relaxed);
        }
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    // 2026-12-22 (`CMAC_OPT_RT_KEPT_PLACE`, LARP More Better v0.8.1 `placed_with_hint`): where a
    // structure of this size stands in its block, its place is that one again.
    if let Some((block, span)) = opt::kept_place(dest, need, top) {
        return Some(Placement::Block(block, span));
    }
    match range_at(dest) {
        None | Some((_, 0, _)) => refuse(Some(C_UNPLACED)),
        Some((_, range, _)) if needs_blas_slab(top, range, need) && blas_slab() => Some(Placement::Slab),
        Some((_, range, _)) if need > range => {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::warn!(
                    at = format_args!("{dest:#x}"),
                    host = need,
                    range,
                    what,
                    "host ray tracing: a structure's host size is larger than the range the title gave it; refused \
                     (the first 8 are said)"
                );
            }
            refuse(Some(C_LARGER))
        }
        Some((block, _, None)) => Some(Placement::Block(block, None)),
        Some((block, _, Some((sparse, at)))) => match sparse.span(at, need) {
            Some(span) => Some(Placement::Block(block, Some(Arc::new(span)))),
            None => refuse(None),
        },
    }
}

/// Where [`placed`] puts a structure (2026-12-11, vodka 79a6612): at the title's address in its
/// block (with its span of a reserved block), or in a range of a slab ([`Lease`]) for a bottom
/// level larger than the title's range.
enum Placement {
    Block(ID3D12Resource, Option<Arc<Span>>),
    Slab,
}

/// Whether a structure of host size `need` at a title range of `range` bytes goes into a slab:
/// a bottom level only, in a range the title did give, that it does not fit (vodka 79a6612,
/// 2026-12-11).
fn needs_blas_slab(top: bool, range: u64, need: u64) -> bool {
    !top && range != 0 && need > range
}

/// `CMAC_BLAS_SLAB` (on unless `0` or `off`): [`placed`] puts an oversized bottom level in a
/// slab instead of refusing it. A fix (vodka 79a6612, #158), so on by default on every card;
/// the switch is ours, 2026-12-11.
fn blas_slab() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "CMAC_BLAS_SLAB", "oversized ray tracing bottom levels in a slab")
}

#[cfg(test)]
#[test]
fn oversized_blas_uses_slab_only_for_a_valid_short_allocation() {
    // From vodka 79a6612 (2026-12-11): the copy and the update after it in its issue #158 use
    // the same title address and size.
    assert!(needs_blas_slab(false, 39_168, 62_848));
    assert!(!needs_blas_slab(false, 62_848, 62_848));
    assert!(!needs_blas_slab(false, 0, 62_848));
    assert!(!needs_blas_slab(true, 39_168, 62_848));
}

/// Streamed memory's range `[base, base + len)` was reserved (`crate::pager::open`): a
/// structure buffer made before it, whose card range meets it, is counted and said (none is
/// expected: the title makes its structure memory after its pager's).
pub(crate) fn window_opened(base: u64, len: u64) {
    let meets = |gpu: u64, width: u64| gpu < base + len && base < gpu + width;
    let blocks = blocks().by_gpu.iter().filter(|(g, b)| meets(**g, b.width)).count();
    let slabs = slabs().by_id.values().filter(|b| meets(b.gpu, b.len)).count();
    let n = (blocks + slabs) as u64;
    if n > 0 {
        MET_AT_OPEN.fetch_add(n, Ordering::Relaxed);
        tracing::warn!(
            n,
            "host ray tracing: structure buffers made before streamed memory's range was reserved meet it"
        );
    }
}

/// The blocks alive: (the arena's: blocks, bytes; the others': blocks, bytes).
#[cfg(feature = "diagnostics")]
fn block_counts() -> (u64, u64, u64, u64) {
    let b = blocks();
    let (arena, other): (Vec<&Block>, Vec<&Block>) = b.by_gpu.values().partition(|b| b.arena);
    let bytes = |v: &[&Block]| v.iter().map(|b| b.width).sum::<u64>();
    (arena.len() as u64, bytes(&arena), other.len() as u64, bytes(&other))
}

// ---- heap slots ----
//
// Title view-heap slots that hold a structure view show, at the same host index, the host top
// level at that view's address: for programs that pick their structure from the heap by an
// index they read from memory. A top level's name is its card address and never changes, so
// a slot shows our empty top level until the first build there has run ([`Remake`], once per
// top level), and that address from then on; a build afterwards is in place and changes only
// what the slot keeps ([`shown_built`]). (Before the first build the address holds no
// structure D3D12 may trace; the title's window test leaves the view's address as it is.)

/// A top level, as a heap slot shows it and keeps it: its buffer, the span of its bytes in a
/// reserved block, and the bottom levels it holds.
#[derive(Clone)]
struct Shown {
    resource: ID3D12Resource,
    gpu: u64,
    span: Option<Arc<Span>>,
    holds: Option<Arc<Holds>>,
}

/// The slots, by the title slot's handle: the title address of the top level its view names,
/// and what it shows (`None`: a null view, made before [`Ready`]).
#[derive(Default)]
struct Slots {
    by_handle: HashMap<u64, (u64, Option<Shown>)>,
    /// By title address, the newest top level whose build has finished: what a slot shows.
    built: HashMap<u64, Shown>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Slots {}

static HEAP_SLOTS: Mutex<Option<Slots>> = Mutex::new(None);

fn heap_slots() -> std::sync::MutexGuard<'static, Option<Slots>> {
    HEAP_SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts: remakes retired (at a build's submission), remakes run (when it finished), slots made
/// while the host side was not ready, dispatches of programs that read heap structures, those
/// dispatched while no slot showed a structure.
const H_RETIRED: usize = 0;
const H_RUN: usize = 1;
const H_UNREADY: usize = 2;
const H_DISPATCHES: usize = 3;
const H_NONE_SHOWN: usize = 4;
static H: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Makes the host slot at `at` for the title slot `handle`, which holds a structure view of the
/// top level at `title`: a structure view of the newest top level built there, else of our empty
/// one. What the slot keeps; `None` before [`Ready`] is made (the slot is made null, and made
/// again at the first bind of a program that reads it).
pub(crate) fn show(handle: u64, title: u64, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<ID3D12Resource> {
    let mut s = heap_slots();
    let s = s.get_or_insert_with(Slots::default);
    let shown = s.built.get(&title).cloned().or_else(|| {
        made().map(|r| Shown {
            resource: r.empty.clone(),
            gpu: r.empty_gpu,
            span: None,
            holds: None,
        })
    });
    let Some(shown) = shown else {
        H[H_UNREADY].fetch_add(1, Ordering::Relaxed);
        s.by_handle.insert(handle, (title, None));
        return None;
    };
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: shown.gpu },
        },
    };
    let host = host()?;
    // SAFETY: a slot of our heap; a structure view names no resource.
    unsafe { host.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), at) };
    crate::shows::wrote(at, None, "as a structure's view");
    let resource = shown.resource.clone();
    // What it showed before goes once the submissions running now have finished.
    if let Some((_, Some(old))) = s.by_handle.insert(handle, (title, Some(shown))) {
        crate::host::retire(old);
    }
    Some(resource)
}

/// The top level at `dest` was built on `l` into `gpu` (its name), its bytes' span `span`: if
/// the slots of `dest` do not show it yet (its first build), they show it once `l`'s
/// submission has finished ([`Remake`]), the empty top level until then; else they keep what
/// it holds now.
fn shown_built(
    l: &HostList,
    dest: u64,
    resource: &ID3D12Resource,
    gpu: u64,
    span: &Option<Arc<Span>>,
    holds: &Option<Arc<Holds>>,
) {
    {
        let mut s = heap_slots();
        if let Some(s) = s.as_mut()
            && s.built.get(&dest).is_some_and(|b| b.gpu == gpu)
        {
            // Built in place: the slots show this buffer already, and keep what it holds now
            // (the bottom levels of before go once the submissions running now have finished;
            // a list that binds the slots keeps them too, `heap_structures`).
            let shown = s.built.get_mut(&dest).into_iter().chain(
                s.by_handle.values_mut().filter(|(t, _)| *t == dest).filter_map(|(_, now)| now.as_mut()),
            );
            for now in shown.filter(|n| n.gpu == gpu) {
                if let Some(old) = std::mem::replace(&mut now.holds, holds.clone()) {
                    crate::host::retire(old);
                }
                if let Some(old) = std::mem::replace(&mut now.span, span.clone()) {
                    crate::host::retire(old);
                }
            }
            return;
        }
    }
    let shown = Shown { resource: resource.clone(), gpu, span: span.clone(), holds: holds.clone() };
    l.defer_host(move || {
        H[H_RETIRED].fetch_add(1, Ordering::Relaxed);
        crate::host::retire(Remake { dest, shown: Some(shown.clone()) });
    });
}

/// Dropped when the submission that builds a top level has finished: the slots of `dest` show it.
struct Remake {
    dest: u64,
    shown: Option<Shown>,
}

impl Drop for Remake {
    fn drop(&mut self) {
        let Some(shown) = self.shown.take() else { return };
        H[H_RUN].fetch_add(1, Ordering::Relaxed);
        let handles: Vec<u64> = {
            let mut s = heap_slots();
            let s = s.get_or_insert_with(Slots::default);
            let gpu = shown.gpu;
            if let Some(old) = s.built.insert(self.dest, shown) {
                crate::host::retire(old);
            }
            s.by_handle
                .iter()
                .filter(|(_, (title, now))| *title == self.dest && now.as_ref().is_none_or(|n| n.gpu != gpu))
                .map(|(&h, _)| h)
                .collect()
        };
        // Only a slot that still holds a view of this top level: one the title wrote with
        // another view since leaves the registry.
        let (now, stale): (Vec<u64>, Vec<u64>) =
            handles.into_iter().partition(|&h| crate::descriptor::structure_view_at(h) == Some(self.dest));
        if !stale.is_empty() {
            let mut s = heap_slots();
            if let Some(s) = s.as_mut() {
                for h in &stale {
                    if let Some((_, Some(old))) = s.by_handle.remove(h) {
                        crate::host::retire(old);
                    }
                }
            }
        }
        for handle in now {
            crate::descriptor::remake(handle, crate::descriptor::host::By::Write);
        }
    }
}

/// At a bind of a program that picks structures from the view heap (`shader_replace`, a
/// `.views` file's `heap` line) on `list`: the slots made before the host side was ready are
/// made, and the list keeps what every slot shows and the structure at its title address now
/// (an in-place rebuild changes what a top level holds). False before [`Ready`] is made: the
/// dispatch is dropped (counted for `hash`).
pub(crate) fn heap_structures(list: &HostList, hash: &str) -> bool {
    // Also dropped while off on a native Windows AMD card (`CMAC_EMPTY_TLAS_FALLBACK`,
    // [`off_drops_queries`]; 2026-12-11, MiniXS ccf6498): the slots would show the empty top
    // level.
    if made().is_none() || off_drops_queries() {
        count(hash, P_DROPPED);
        return false;
    }
    list.note_rt_read();
    H[H_DISPATCHES].fetch_add(1, Ordering::Relaxed);
    // A slot the title wrote with another view since is let go of here.
    let entries: Vec<(u64, u64)> = heap_slots()
        .as_ref()
        .map(|s| s.by_handle.iter().map(|(&h, &(t, _))| (h, t)).collect())
        .unwrap_or_default();
    let stale: Vec<u64> = entries
        .iter()
        .filter(|&&(h, t)| crate::descriptor::structure_view_at(h) != Some(t))
        .map(|&(h, _)| h)
        .collect();
    let unmade: Vec<u64> = {
        let mut s = heap_slots();
        let s = s.get_or_insert_with(Slots::default);
        for h in &stale {
            if let Some((_, Some(old))) = s.by_handle.remove(h) {
                crate::host::retire(old);
            }
        }
        s.by_handle.iter().filter(|(_, (_, now))| now.is_none()).map(|(&h, _)| h).collect()
    };
    for handle in unmade {
        crate::descriptor::remake(handle, crate::descriptor::host::By::Write);
    }
    let mut titles: Vec<u64> = Vec::new();
    let mut shown = 0usize;
    if let Some(s) = heap_slots().as_ref() {
        for (title, now) in s.by_handle.values() {
            if let Some(now) = now {
                shown += 1;
                list.keep(&now.resource);
                keep_span(list, &now.span);
                if let Some(holds) = &now.holds {
                    keep_holds(list, holds);
                }
            }
            if !titles.contains(title) {
                titles.push(*title);
            }
        }
    }
    if let Some(m) = map_read().as_ref() {
        for title in &titles {
            if let Some(s) = m.get(title).filter(|s| s.top) {
                list.keep(&s.resource);
                keep_span(list, &s.span);
                if let Some(holds) = &s.holds {
                    keep_holds(list, holds);
                }
                keep_prev(list, s);
            }
        }
    }
    if shown == 0 {
        H[H_NONE_SHOWN].fetch_add(1, Ordering::Relaxed);
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                hash,
                "host ray tracing: a program that picks structures from the view heap is dispatched while no heap slot \
                 shows a structure: a slot its records name holds no structure view of the layer's"
            );
        });
    }
    true
}

/// The slots showing a host top level and the empty one, and the [`H`] counts.
#[cfg(feature = "diagnostics")]
fn heap_counts() -> [u64; 7] {
    let (mut host, mut empty) = (0u64, 0u64);
    let empty_gpu = made().map(|r| r.empty_gpu);
    if let Some(s) = heap_slots().as_ref() {
        for (_, now) in s.by_handle.values() {
            match now {
                Some(n) if Some(n.gpu) == empty_gpu => empty += 1,
                Some(_) => host += 1,
                None => {}
            }
        }
    }
    let h = |i: usize| H[i].load(Ordering::Relaxed);
    [host, empty, h(H_RETIRED), h(H_RUN), h(H_UNREADY), h(H_DISPATCHES), h(H_NONE_SHOWN)]
}

/// The pool's address ([`SLOT_POOL`]); `None` before [`Ready`] is made.
pub(crate) fn pool() -> Option<u64> {
    native::copies_read();
    Some(made()?.copies.gpu)
}

/// The host address of the sites' counters (`cmac_shader::emit::sites::SLOT_RT_COUNTS`).
pub(crate) fn counters() -> Option<u64> {
    made().map(|r| r.counts_gpu)
}

/// A listed program bound with its walks (its translation without queries).
pub(crate) fn walks_bound(hash: &str) {
    count(hash, P_WALKS_BOUND);
    // (2026-12-22, `CMAC_OPT_RT_SAID_LOCAL`: this thread knows the line was said.)
    if opt::said_here(opt::SAID_BOUND, hash) {
        return;
    }
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|h| h == hash) {
        said.push(hash.to_owned());
        tracing::warn!(hash, "host ray tracing: a program with query sites runs with its walks (its translation says why)");
    }
}

/// A program that reads title memory by address and traces no host structure is bound for a
/// dispatch: one of the title's programs with a node test that is neither in the site table
/// nor replaced, whose walks read title memory where nothing
/// builds a structure. The first of each program is said once; diagnostics builds count the
/// dispatches by program for the report.
pub(crate) fn walks_unbuilt(hash: &str) {
    // (2026-12-22, `CMAC_OPT_RT_SAID_LOCAL`; a diagnostics build counts every dispatch below.)
    if !cfg!(feature = "diagnostics") && opt::said_here(opt::SAID_UNBUILT, hash) {
        return;
    }
    {
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.iter().any(|h| h == hash) {
            said.push(hash.to_owned());
            tracing::warn!(
                hash,
                "host ray tracing: a program runs with its walks of the console's structures, which nothing builds"
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        let mut u = UNBUILT.lock().unwrap_or_else(|e| e.into_inner());
        match u.iter_mut().find(|e| e.0 == hash) {
            Some(e) => e.1 += 1,
            None => u.push((hash.to_owned(), 1)),
        }
    }
}

/// [`walks_unbuilt`]'s dispatches since the last report: program, count.
#[cfg(feature = "diagnostics")]
static UNBUILT: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

// ---- the hooks ----

/// Reads a `T` of title memory.
fn read<T: Copy + Default>(at: u64) -> Option<T> {
    // (2026-12-22, `CMAC_OPT_RT_ONE_READ`: from the bytes `header` or `describe` just read.)
    if let Some(v) = opt::windowed(at) {
        return Some(v);
    }
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_into(at as *const u8, bytes).then_some(v)
}

/// One structure of a call, as the host builds it.
struct Job {
    dest: u64,
    top: bool,
    flags: u32,
    count: u32,
    /// Bottom level: the geometry descriptions (host addresses).
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// Bottom level: packed index buffers to decode (geometry, source, triangles, corner swap, ib bytes).
    decodes: Vec<(usize, (u64, u64), u32, bool, u32)>,
    /// Bottom level: quantised positions (vertex format 16) to decode (geometry, source of the
    /// header and vertices, vertices, stride).
    positions: Vec<(usize, (u64, u64), u32, u32)>,
    /// Bottom level: each geometry's 3x4 transform (geometry, title address, its 48 bytes as
    /// read at the call), put in the list's upload memory where the build reads it
    /// ([`place_transforms`]). The title writes a transform only where it makes the record
    /// that holds it (`rt_MakeBvhRecord_Prebuild`, `rt_make_blob_bvh_record`,
    /// `rt_bvh_record_copy`), before it hands the record to the call, in memory of the
    /// coherent heap no object holds; nothing on the GPU but the builder reads it.
    transforms: Vec<(usize, u64, [u32; 12])>,
    /// Top level: the title's instance array (host address, its bias from 16 bytes).
    instances: Option<(u64, u32)>,
    /// Top level: its instance array's range ([`instance_array`]).
    array: Option<Arc<Range>>,
    /// The host's sizes of the structure, built in full ([`size_job`]).
    info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    /// A build's: the [`Block`] its destination lies in ([`placed`]). `None` for a rehydrate's
    /// (a prebuilt structure, in a [`Slab`]).
    block: Option<ID3D12Resource>,
    /// A build's in a reserved block: the span of its destination's bytes, and the bytes it was
    /// taken for ([`placed`]).
    span: Option<(Arc<Span>, u64)>,
    /// A build's: its range of the title's scratch buffer, the host address and the bytes
    /// ([`title_scratch`]). `None` for a rehydrate's: the title gives a rehydrate no scratch,
    /// and the layer's own is used.
    // 2026-12-15: retain the exact scratch identity only for the scoped trial.
    scratch: Option<(u64, u64, Option<ID3D12Resource>)>,
    /// Where the title asks for the structure's compacted size (its post-build
    /// descriptions' destinations).
    posts: Vec<u64>,
    /// Top level: the title's instance descriptions as read at the call, for the report.
    #[cfg(feature = "diagnostics")]
    described: Vec<[u32; 16]>,
    /// Bottom level: where each geometry's triangles are in title memory, for the report.
    #[cfg(feature = "diagnostics")]
    sources: Vec<Source>,
}

/// In place of the DLL's `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`:
/// the title's asks for compacted sizes (the descriptions' post-build information) are
/// answered from the host structures.
///
/// Each structure is built at its destination, in the block of the title's structure memory
/// it lies in, when its host size fits the range the title gave it ([`placed`], decided here,
/// where no lock of the layer is held: the arena's entries take a lock of the title's), with
/// the scratch the title gave it ([`title_scratch`]).
pub(crate) fn built(list: usize, count: u32, descs: *const u8) {
    let Some(ready) = ready() else { return };
    if off() {
        answer_off(list, count, descs);
        return;
    }
    C[C_CALL_BUILDS].fetch_add(1, Ordering::Relaxed);
    crate::barriers::tally::rt_title_call(true, false);
    let count = u64::from(count.min(4096));
    // Every description's scratch address (+0x28): each build's range ends where the next of
    // the call begins.
    let scratches: Vec<u64> = (0..count).map(|i| read::<u64>(descs as u64 + i * 80 + 0x28).unwrap_or(0)).collect();
    let mut jobs = Vec::new();
    // (`CMAC_CUT_DIAG`, a measurement: the structures built, as title ranges at their host
    // sizes, `crate::cutdiag::reuse`.)
    let mut dests: Vec<(u64, u64)> = Vec::new();
    for i in 0..count {
        let d = descs as u64 + i * 80;
        let Some(dest) = read::<u64>(d).filter(|&a| a != 0) else { continue };
        let posts = post_asks(d);
        if let Some(mut job) = job(dest, d + 8) {
            job.posts = posts;
            size_job(ready, &mut job);
            // An update writes where its source stands and needs the source's bytes (D3D12: "the
            // memory requirement for the output acceleration structure is the same as in the
            // input"), not a full build's: the title updates a compacted structure in the range
            // it allocated at the compacted size. An update with no structure to update is made
            // a full build ([`record_jobs`]) and needs a full build's.
            let standing = (job.flags & 0x20 != 0)
                .then(|| map_read().as_ref().and_then(|m| m.get(&dest)).filter(|s| s.top == job.top && s.updatable).map(|s| s.size))
                .flatten();
            let (need, what) = match standing {
                Some(size) => (size, "an update"),
                None if job.flags & 0x20 != 0 => (job.info.ResultDataMaxSizeInBytes, "an update with no structure, a full build"),
                None => (job.info.ResultDataMaxSizeInBytes, "a build"),
            };
            let Some(placement) = placed(dest, need, job.top, what) else { continue };
            let Some(scratch) = title_scratch(dest, scratches[i as usize], &scratches) else { continue };
            if crate::cutdiag::on() {
                dests.push((dest, dest.saturating_add(need)));
            }
            // (In a slab: no block, and [`record_jobs`] takes a range of one, or the standing
            // structure's for an update; 2026-12-11, vodka 79a6612.)
            if let Placement::Block(block, span) = placement {
                job.block = Some(block);
                job.span = span.map(|s| (s, need));
            }
            job.scratch = Some(scratch);
            jobs.push(job);
        }
    }
    if crate::cutdiag::on() {
        cut_reuse(&dests, &scratches);
    }
    record(list, jobs, false);
}

/// `CMAC_CUT_DIAG` (a measurement, `crate::cutdiag::reuse`): a title build call's structures
/// (`dests`), and the title ranges it reads as the call's jobs noted them ([`COPIES`]), those
/// at one of the call's scratch addresses (`scratches`) apart.
fn cut_reuse(dests: &[(u64, u64)], scratches: &[u64]) {
    let (mut scratch, mut inputs) = (Vec::new(), Vec::new());
    COPIES.with(|c| {
        for (_, at, len) in c.borrow().iter() {
            let span = (*at, at.saturating_add(*len));
            if scratches.contains(at) { scratch.push(span) } else { inputs.push(span) }
        }
    });
    crate::cutdiag::reuse::built(dests, &scratch, &inputs);
}

/// The scratch the title gave the build of the structure at `dest`: its address `at` in the
/// title's scratch buffer (`rt_BuildBvhBatch_dup` hands each build of a batch the next range
/// of it, on 256 bytes, of the size its prebuild returned, the host's), as the host address
/// of the buffer's copy, and the bytes to the next build's range in the same call (`all`, the
/// call's scratch addresses) or to the buffer's end. The title's buffer is memory the card
/// owns (`gbuf_new_rw_transient`: the alias pool or the write-combined heap), whose copy is a
/// buffer in the card's memory with unordered access that nothing copies in or out
/// (`crate::shadow`, `owned_copy`), kept by the list it is used on; between batches that
/// reuse the buffer the title puts an unordered access barrier, as on the console. Refused,
/// counted (the record at `dest` ends), when the description names no scratch, the address
/// is in no memory the card owns, or its host address is not on 256 bytes.
fn title_scratch(dest: u64, at: u64, all: &[u64]) -> Option<(u64, u64, Option<ID3D12Resource>)> {
    let refuse = |why: usize| {
        C[why].fetch_add(1, Ordering::Relaxed);
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    if at == 0 {
        return refuse(C_SCRATCH_NONE);
    }
    let Some(copy) = crate::shadow::find(at, 1).filter(|c| c.owned()) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                at = format_args!("{at:#x}"),
                "host ray tracing: a build's scratch is not in memory the card owns; refused"
            );
        });
        return refuse(C_SCRATCH_NOT_OWNED);
    };
    let left = copy.left(at);
    let range = all.iter().filter(|&&s| s > at).min().map_or(left, |&next| (next - at).min(left));
    let gpu = copy.gpu(at);
    // D3D12 wants a build's scratch on 256 bytes; the title's are (its cursor steps by 256 from
    // its buffer's start), so the host's are when the copy begins where the title's buffer does.
    if !gpu.is_multiple_of(256) {
        return refuse(C_SCRATCH_UNALIGNED);
    }
    // 2026-12-15: use the same resource as the recorded GPU address. COPIES keeps it live.
    let identity = crate::rev4::scoped_rt().then(|| copy.buffer.clone());
    COPIES.with(|c| c.borrow_mut().push((copy, at, range)));
    Some((gpu, range, identity))
}

/// The compacted-size asks of the 80-byte build description at `d`: its post-build
/// descriptions (count at +0x30, pointer at +0x38; each D3D12's 16 bytes, the destination
/// then the info type). Asks of another type are counted and not answered (the first of each
/// type said once).
fn post_asks(d: u64) -> Vec<u64> {
    let (Some(n), Some(at)) = (read::<u32>(d + 0x30), read::<u64>(d + 0x38)) else { return Vec::new() };
    let mut asks = Vec::new();
    for p in 0..u64::from(n.min(16)) {
        let (Some(dest), Some(kind)) = (read::<u64>(at + p * 16), read::<u32>(at + p * 16 + 8)) else { continue };
        if dest == 0 {
            continue;
        }
        if kind == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE.0 as u32 {
            C[C_POST_ASKED].fetch_add(1, Ordering::Relaxed);
            asks.push(dest);
            continue;
        }
        C[C_POST_OTHER_TYPE].fetch_add(1, Ordering::Relaxed);
        static SAID: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&kind) {
            said.push(kind);
            tracing::warn!(
                kind,
                dest = format_args!("{dest:#x}"),
                "host ray tracing: the title asks for post-build information of a type other \
                 than the compacted size; not answered"
            );
        }
    }
    asks
}

/// In place of the DLL's `RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs,
/// cpu)`: full builds from the descriptions' inputs. Diagnostics builds also count the opaque
/// bits of the dehydrated leaves against the geometries' flags ([`leaf_flags`]).
pub(crate) fn rehydrated(list: usize, count: u32, descs: *const u8, cpu: *const u64) {
    let Some(ready) = ready() else { return };
    if off() {
        return;
    }
    C[C_CALL_REHYDRATES].fetch_add(1, Ordering::Relaxed);
    crate::barriers::tally::rt_title_call(true, true);
    #[cfg(not(feature = "diagnostics"))]
    let _ = cpu;
    let mut jobs = Vec::new();
    // (the description's index, its address, its destination)
    let dests: Vec<(u64, u64, u64)> = (0..u64::from(count.min(4096)))
        .filter_map(|i| {
            let d = descs as u64 + i * 48;
            read::<u64>(d).filter(|&a| a != 0).map(|dest| (i, d, dest))
        })
        .collect();
    // A rehydrate where a structure stands: the title rehydrates a blob again while its
    // resource is loaded (or names one where its memory was not seen taken back).
    let over = map_read().as_ref().map_or(0, |m| dests.iter().filter(|e| m.contains_key(&e.2)).count());
    C[C_REHYDRATE_OVER].fetch_add(over as u64, Ordering::Relaxed);
    for (i, d, dest) in dests {
        #[cfg(not(feature = "diagnostics"))]
        let _ = i;
        if let Some(mut job) = job(dest, d + 8) {
            job.flags &= !0x20;
            // 2026-12-17 (CMAC_RT_COMPACT_PREBUILT=1; vodka v0.7.7 `rehydrate_flags`): a static
            // bottom level is built with ALLOW_COMPACTION, before its sizes are queried, so a
            // later compaction copy is legal. Off: flags unchanged.
            job.flags = rehydrate_flags(job.flags, job.top, compact_prebuilt_on());
            size_job(ready, &mut job);
            #[cfg(feature = "diagnostics")]
            leaf_flags(&job, d, cpu as u64, i);
            jobs.push(job);
        }
    }
    record(list, jobs, true);
}

/// Whether what Beer RR hangs on the layer's own compaction in larp-more-better is there: always
/// (`crate::rrraw`; v0.8.1, 82a3657, GPL-3.0-or-later, `crates/larp-gpu/src/rt.rs` `own_compaction`,
/// 2026-12-22). There the capture stamps need work that runs behind a submission's signal, which came with the
/// compaction of the prebuilt bottom levels; here `HostList::after_signal` runs it behind every submission,
/// with that compaction (`CMAC_RT_COMPACT_PREBUILT`) on or off.
pub(crate) const fn own_compaction() -> bool {
    true
}

// ---- 2026-12-17: opt-in compaction of prebuilt bottom levels (CMAC_RT_COMPACT_PREBUILT=1) ----
//
// What: with `CMAC_RT_COMPACT_PREBUILT=1`, a rehydrate's bottom level that takes no update is
// built with ALLOW_COMPACTION ([`rehydrate_flags`]). Once the submission that built it has
// finished ([`PostLanded`]), a later list that builds a top level copies it in the compacting
// mode into a smaller range of a slab ([`compact_prebuilt`]). The map takes the compacted copy
// only after that copy's own submission has finished ([`land_prebuilt_compactions`]), which
// bumps [`BOTTOMS`], so the instance pass names the new address from then on. Top levels built
// before keep the full range alive through their holds.
// Why: prebuilt static geometry is built at its worst-case size and the title never compacts
// it; the bytes saved are slab memory. A compaction copy is the same BVH: no quality change.
// Case: only when the switch is exactly `1`. Otherwise nothing here runs and every path is as
// before.
// Hazards kept: (1) a copy's source is read only after its producer's submission finished (a
// fence via `crate::host::retire`, not the size qword turning non-zero); (2) a source is never
// written in place while its copy is in flight, and no copy is claimed while a writer is
// between placement and record ([`PrebuiltClaim`]); (3) both ranges are held by the recording
// list until its reset and by the pending record until it lands or is abandoned; (4) the map
// moves to the new range only after the copy's submission finished, and only if the structure
// there is still the very build copied (same range, same post-build slot); otherwise the copy
// is dropped. Host lists are never re-run without a reset (`crate::host`, `Repeat::again`), so
// vodka's per-replay producer claims reduce to the fence in (1).
// Source: ported from vodka v0.7.7 (tag 6a4f304, GPL-3.0-or-later): `rehydrate_flags`,
// `worthwhile`, `candidates`, `claim_compactions`, `compact_prebuilt`, `Landed`, `CopyAccess`
// (which vodka credits to an earlier upstream commit, 0d66ded8f507). Adapted to this file's
// single-record map: vodka's generations become a (range, post-build slot) identity check, and
// its landing in a retirement drop becomes a landing on the next recording thread, so no map
// lock is taken inside a retirement drop.

/// Whether a `CMAC_RT_COMPACT_PREBUILT` value asks for prebuilt compaction: only `1` (2026-12-17).
fn compact_prebuilt_asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// `CMAC_RT_COMPACT_PREBUILT` (read once; 2026-12-17, opt-in, off by default).
fn compact_prebuilt_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = compact_prebuilt_asked(std::env::var("CMAC_RT_COMPACT_PREBUILT").ok().as_deref());
        if on {
            tracing::info!("host ray tracing: prebuilt bottom levels compacted (CMAC_RT_COMPACT_PREBUILT=1)");
        }
        on
    })
}

/// A rehydrate's build flags: never an update (as before). With `enabled`, a bottom level that
/// takes no update also gets ALLOW_COMPACTION; one that takes updates keeps its flags. vodka v0.7.7
/// `rehydrate_flags` (2026-12-17).
fn rehydrate_flags(flags: u32, top: bool, enabled: bool) -> u32 {
    let flags = flags & !0x20;
    if enabled && !top && flags & 0x1 == 0 { flags | ALLOW_COMPACTION } else { flags }
}

/// Map entries looked at per call at most, from where the last look stopped, so a large map
/// cannot starve later entries (vodka v0.7.7 `candidates`, 2026-12-17).
const PREBUILT_WALK: usize = 1024;
/// The same while the card's memory is past its target and the best are picked of what is found
/// (vodka v0.9.0 `candidates`, 2026-12-22).
const PREBUILT_WALK_PRESSED: usize = 4096;

/// A compaction is worth a copy only if the compacted range is at least a tenth smaller than
/// the range it leaves (vodka v0.7.7 `worthwhile`, 2026-12-17).
fn prebuilt_worthwhile(size: u64, len: u64) -> bool {
    size != 0 && size.checked_next_multiple_of(256).is_some_and(|n| n <= len - len.div_ceil(10))
}

/// Two card ranges do not overlap (an overflowing range overlaps; 2026-12-17, vodka v0.7.7
/// `disjoint_copy`).
fn ranges_disjoint(a: u64, a_len: u64, b: u64, b_len: u64) -> bool {
    // 2026-12-17. Validate both ends before accepting either ordering.
    let (Some(a_end), Some(b_end)) = (a.checked_add(a_len), b.checked_add(b_len)) else { return false };
    a_end <= b || b_end <= a
}

// 2026-12-17. Only the original static rehydrate producer publishes a
// fence for these exact bytes. A slab-backed clone can carry its source's
// completed size while the clone command has not even been submitted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PrebuiltSource {
    Original,
    Other,
}

impl PrebuiltSource {
    fn build(rehydrate: bool, top: bool, flags: u32) -> Self {
        let mutable = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0 as u32
            | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 as u32;
        if rehydrate && !top && flags & (mutable | ALLOW_COMPACTION) == ALLOW_COMPACTION {
            Self::Original
        } else {
            Self::Other
        }
    }

    fn ready(self, landed: bool) -> bool {
        self == Self::Original && landed
    }
}

/// Per name (2026-12-17, vodka v0.7.7 `CopyAccess` reduced to this file's writers): builds of
/// a range of a slab between their placement and their record ([`PrebuiltWriter`]), and
/// whether a compaction copy of it is in flight. A copy is claimed only with no writer. A
/// writer that arrives while a copy is in flight never writes in place.
#[derive(Debug, Default, PartialEq, Eq)]
struct PrebuiltClaim {
    writers: usize,
    compacting: bool,
}

/// Names with a writer or a copy in flight (an entry is removed once idle). Lock order: the
/// map's lock before this one, never the reverse.
static PREBUILT_CLAIMS: Mutex<BTreeMap<u64, PrebuiltClaim>> = Mutex::new(BTreeMap::new());

fn prebuilt_claims() -> std::sync::MutexGuard<'static, BTreeMap<u64, PrebuiltClaim>> {
    PREBUILT_CLAIMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A writer of `name` enters; whether it may write in place (no copy in flight).
fn writer_enters(claims: &mut BTreeMap<u64, PrebuiltClaim>, name: u64) -> bool {
    let c = claims.entry(name).or_default();
    c.writers += 1;
    !c.compacting
}

fn writer_leaves(claims: &mut BTreeMap<u64, PrebuiltClaim>, name: u64) {
    if let Some(c) = claims.get_mut(&name) {
        c.writers = c.writers.saturating_sub(1);
        if c.writers == 0 && !c.compacting {
            claims.remove(&name);
        }
    }
}

/// Claims a compaction copy of `name`: only with no writer and no copy in flight.
fn compaction_claimed(claims: &mut BTreeMap<u64, PrebuiltClaim>, name: u64) -> bool {
    let c = claims.entry(name).or_default();
    if c.writers == 0 && !c.compacting {
        c.compacting = true;
        return true;
    }
    false
}

/// A claimed copy landed or was abandoned (either only once the card no longer runs it).
fn compaction_ends(claims: &mut BTreeMap<u64, PrebuiltClaim>, name: u64) {
    if let Some(c) = claims.get_mut(&name) {
        c.compacting = false;
        if c.writers == 0 {
            claims.remove(&name);
        }
    }
}

/// A build into a range of a slab, a writer of its name until dropped ([`record_jobs`]);
/// `None` with the switch off (2026-12-17).
struct PrebuiltWriter {
    name: u64,
    in_place: bool,
}

impl PrebuiltWriter {
    fn enter(name: u64) -> Option<PrebuiltWriter> {
        compact_prebuilt_on().then(|| PrebuiltWriter { name, in_place: writer_enters(&mut prebuilt_claims(), name) })
    }
}

impl Drop for PrebuiltWriter {
    fn drop(&mut self) {
        writer_leaves(&mut prebuilt_claims(), self.name);
    }
}

/// Retired at a rehydrate list's submission: dropped once that submission has finished, when
/// its post-build sizes are final (2026-12-17).
struct PostLanded(Arc<PostBuild>);

impl Drop for PostLanded {
    fn drop(&mut self) {
        self.0.landed.store(true, Ordering::Release);
    }
}

/// What a pending compaction copy is now (2026-12-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrebuiltOutcome {
    /// Not submitted yet, or its submission still runs.
    Wait,
    /// Its submission finished: the copy is whole.
    Land,
    /// Its list was reset without being submitted: never run.
    Abandon,
}

/// `released` is read first: a list is reset only after its submission finished, so a reset
/// seen with `submitted` unset is a list that never ran. If the order is ever observed wrongly,
/// the result is only a wasted copy, never an early landing.
fn prebuilt_outcome(submitted: bool, finished: bool, released: bool) -> PrebuiltOutcome {
    if finished {
        PrebuiltOutcome::Land
    } else if released && !submitted {
        PrebuiltOutcome::Abandon
    } else {
        PrebuiltOutcome::Wait
    }
}

/// One compaction copy of a prebuilt bottom level, from its claim until it lands or is
/// abandoned (vodka v0.7.7 `Compaction`, 2026-12-17).
struct PrebuiltCompaction {
    name: u64,
    old: Arc<Lease>,
    new: Arc<Lease>,
    /// The post-build slot of the build copied: with `old`, which build this is.
    slot: (Arc<PostBuild>, u32),
    size: u64,
    submitted: std::sync::atomic::AtomicBool,
    finished: std::sync::atomic::AtomicBool,
    released: std::sync::atomic::AtomicBool,
}

impl PrebuiltCompaction {
    /// The structure mapped at its name is still the build it copies.
    fn stands(&self, s: &Structure) -> bool {
        // 2026-12-17. Revalidate the producer as well as range and qword.
        s.prebuilt_source == PrebuiltSource::Original
            && !s.top
            && !s.updatable
            && s.lease.as_ref().is_some_and(|l| Arc::ptr_eq(l, &self.old))
            && s.compacted.as_ref().is_some_and(|c| Arc::ptr_eq(&c.0, &self.slot.0) && c.1 == self.slot.1)
    }

    fn outcome(&self) -> PrebuiltOutcome {
        let released = self.released.load(Ordering::Acquire);
        let submitted = self.submitted.load(Ordering::Acquire);
        let finished = self.finished.load(Ordering::Acquire);
        prebuilt_outcome(submitted, finished, released)
    }
}

/// Held by the list that records the copy: dropped at its reset, whether it ran or not.
struct PrebuiltRecorded(Arc<PrebuiltCompaction>);

impl Drop for PrebuiltRecorded {
    fn drop(&mut self) {
        self.0.released.store(true, Ordering::Release);
    }
}

/// Retired at the copy's submission: dropped once that submission has finished.
struct PrebuiltFinished(Arc<PrebuiltCompaction>);

impl Drop for PrebuiltFinished {
    fn drop(&mut self) {
        self.0.finished.store(true, Ordering::Release);
    }
}

/// Copies recorded and not yet landed or abandoned.
static PREBUILT_PENDING: Mutex<Vec<Arc<PrebuiltCompaction>>> = Mutex::new(Vec::new());
/// Where the next look at the map starts.
static PREBUILT_NEXT: AtomicU64 = AtomicU64::new(0);
/// Copies landed, their bytes before and after, and copies abandoned (for the log).
static PREBUILT_COMPACTED: AtomicU64 = AtomicU64::new(0);
static PREBUILT_FROM: AtomicU64 = AtomicU64::new(0);
static PREBUILT_TO: AtomicU64 = AtomicU64::new(0);
static PREBUILT_ABANDONED: AtomicU64 = AtomicU64::new(0);

/// The mapped structure is a prebuilt bottom level to compact, and its compacted size: a
/// range of a slab, built with ALLOW_COMPACTION, taking no update and never updated, its
/// build's submission finished ([`PostLanded`]), and worth a copy (2026-12-17).
fn prebuilt_compactable(s: &Structure) -> Option<u64> {
    if s.top || s.updatable || !s.compactable || s.updated.is_some() || s.span.is_some() {
        return None;
    }
    let lease = s.lease.as_ref()?;
    let slot = s.compacted.as_ref()?;
    // 2026-12-17. A completed source fence says nothing about a clone.
    if !s.prebuilt_source.ready(slot.0.landed.load(Ordering::Acquire)) {
        return None;
    }
    let n = Structure::qword(slot);
    (n <= s.size && prebuilt_worthwhile(n, lease.len)).then_some(n)
}

/// Up to `most` candidates (name, size, range, slot) among at most [`PREBUILT_WALK`] entries,
/// skipping names with a writer or a copy in flight; with `best_first`, those of
/// [`PREBUILT_WALK_PRESSED`] entries that give the most back (vodka v0.9.0 07bf934).
#[allow(clippy::type_complexity)]
fn prebuilt_candidates(most: usize, best_first: bool) -> Vec<(u64, u64, Arc<Lease>, (Arc<PostBuild>, u32))> {
    let mut found = Vec::new();
    if most == 0 {
        return found;
    }
    let walk = if best_first { PREBUILT_WALK_PRESSED } else { PREBUILT_WALK };
    let guard = map_read();
    let Some(m) = guard.as_ref() else { return found };
    let claims = prebuilt_claims();
    let start = PREBUILT_NEXT.load(Ordering::Relaxed);
    let mut next = start;
    for (&name, s) in m.range(start..).chain(m.range(..start)).take(walk) {
        next = name.wrapping_add(1);
        if claims.contains_key(&name) {
            continue;
        }
        let (Some(size), Some(lease), Some(slot)) = (prebuilt_compactable(s), s.lease.as_ref(), s.compacted.as_ref())
        else {
            continue;
        };
        found.push((name, size, lease.clone(), slot.clone()));
        if !best_first && found.len() == most {
            break;
        }
    }
    PREBUILT_NEXT.store(next, Ordering::Relaxed);
    drop(claims);
    drop(guard);
    if best_first {
        compactlimits::prioritize(&mut found, most, slab_size(tight_vram()), |c| (c.2.len, c.1, c.0));
    }
    found
}

/// Claims the copies whose structure is still the one sized, under the map's lock, then the
/// claims' lock. The refused ones are dropped after both locks are released.
#[allow(clippy::type_complexity)]
fn prebuilt_claimed(
    taken: Vec<(u64, u64, Arc<Lease>, (Arc<PostBuild>, u32), Arc<Lease>)>,
) -> Vec<Arc<PrebuiltCompaction>> {
    let mut copies = Vec::with_capacity(taken.len());
    let mut refused = Vec::new();
    {
        let guard = map_read();
        let mut claims = prebuilt_claims();
        for (name, size, old, slot, new) in taken {
            let c = PrebuiltCompaction {
                name,
                old,
                new,
                slot,
                size,
                submitted: false.into(),
                finished: false.into(),
                released: false.into(),
            };
            let ok = guard
                .as_ref()
                .and_then(|m| m.get(&name))
                .is_some_and(|s| c.stands(s) && prebuilt_compactable(s) == Some(size))
                && size <= c.new.len
                && ranges_disjoint(c.old.gpu, c.old.len, c.new.gpu, c.new.len)
                && compaction_claimed(&mut claims, name);
            if ok { copies.push(Arc::new(c)) } else { refused.push(c) }
        }
    }
    PREBUILT_ABANDONED.fetch_add(refused.len() as u64, Ordering::Relaxed);
    drop(refused);
    copies
}

/// UAV barriers on each resource once.
fn uav_barriers_once<'a>(resources: impl IntoIterator<Item = &'a ID3D12Resource>) -> Vec<D3D12_RESOURCE_BARRIER> {
    let mut seen: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for r in resources {
        let raw = r.as_raw() as usize;
        if !seen.contains(&raw) {
            seen.push(raw);
            out.push(uav_barrier_for(r));
        }
    }
    out
}

/// Maps the copies whose submission has finished and drops the ones never run. The map's lock
/// is taken here, on a recording thread, never in a retirement drop (2026-12-17; vodka v0.7.7
/// `Landed`).
fn land_prebuilt_compactions() {
    let done: Vec<(Arc<PrebuiltCompaction>, bool)> = {
        let mut pending = PREBUILT_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if pending.is_empty() {
            return;
        }
        let mut done = Vec::new();
        pending.retain(|c| match c.outcome() {
            PrebuiltOutcome::Wait => true,
            o => {
                done.push((c.clone(), o == PrebuiltOutcome::Land));
                false
            }
        });
        done
    };
    if done.is_empty() {
        return;
    }
    let (mut landed, mut from, mut to) = (0u64, 0u64, 0u64);
    {
        let mut guard = map();
        if let Some(m) = guard.as_mut() {
            for (c, _) in done.iter().filter(|d| d.1) {
                // Only the very build copied: one rebuilt, replaced or released since keeps its
                // own record, and the copy is dropped.
                let Some(s) = m.get(&c.name).filter(|s| c.stands(s)) else { continue };
                let data = Structure {
                    resource: c.new.resource.clone(),
                    gpu: c.new.gpu,
                    size: c.size,
                    lease: Some(c.new.clone()),
                    span: None,
                    top: false,
                    updatable: false,
                    build_flags: s.build_flags,
                    geom_sig: s.geom_sig,
                    holds: None,
                    prev: None,
                    range: s.range.clone(),
                    ranges: None,
                    // (a compacted structure is not compacted again, as in [`copied`])
                    compactable: false,
                    // 2026-12-17. Already compacted, no original producer.
                    prebuilt_source: PrebuiltSource::Other,
                    compacted: None,
                    updated: None,
                    of_compaction: true,
                    post_skipped: false,
                };
                from += s.size;
                to += c.size;
                landed += 1;
                // (bumps [`BOTTOMS`]: the instance pass names the new address from now on)
                put(m, c.name, data);
            }
        }
    }
    {
        let mut claims = prebuilt_claims();
        for (c, _) in &done {
            compaction_ends(&mut claims, c.name);
        }
    }
    PREBUILT_ABANDONED.fetch_add(done.len() as u64 - landed, Ordering::Relaxed);
    if landed > 0 {
        let total = PREBUILT_COMPACTED.fetch_add(landed, Ordering::Relaxed) + landed;
        let from_all = PREBUILT_FROM.fetch_add(from, Ordering::Relaxed) + from;
        let to_all = PREBUILT_TO.fetch_add(to, Ordering::Relaxed) + to;
        tracing::debug!(
            landed,
            from,
            to,
            total,
            from_all,
            to_all,
            abandoned = PREBUILT_ABANDONED.load(Ordering::Relaxed),
            "host ray tracing: prebuilt bottom levels compacted (CMAC_RT_COMPACT_PREBUILT)"
        );
    }
    // (the old ranges and records are let go here, outside every lock)
    drop(done);
}

/// On `l`, after a call's builds that include a top level: lands the finished copies, then
/// records new ones (vodka v0.7.7 `compact_prebuilt`, 2026-12-17).
fn compact_prebuilt(l: &HostList, l4: &ID3D12GraphicsCommandList4) {
    land_prebuilt_compactions();
    // (2026-12-22, vodka v0.9.0: by count and bytes a frame, more with the card's memory short.)
    static BUDGET: Mutex<compactlimits::Budget> = Mutex::new(compactlimits::Budget::new());
    let pressed = compactlimits::pressed(crate::cardmem::figures());
    let mut found = prebuilt_candidates(compactlimits::most(pressed), pressed && segregate_slabs());
    if found.is_empty() {
        return;
    }
    let frame = crate::queue::presented();
    BUDGET.lock().unwrap_or_else(|e| e.into_inner()).reserve(frame, pressed, &mut found, |c| c.2.len);
    let mut taken = Vec::with_capacity(found.len());
    for (name, size, old, slot) in found {
        // (may make a slab: neither the map's lock nor the claims are held here)
        let Some(new) = Lease::take(size, true) else {
            PREBUILT_ABANDONED.fetch_add(1, Ordering::Relaxed);
            break;
        };
        taken.push((name, size, old, slot, Arc::new(new)));
    }
    let copies = prebuilt_claimed(taken);
    if copies.is_empty() {
        return;
    }
    let before = uav_barriers_once(copies.iter().flat_map(|c| [&c.old.resource, &c.new.resource]));
    let after = uav_barriers_once(copies.iter().map(|c| &c.new.resource));
    l.note_rt_write();
    l.noted_barrier();
    // SAFETY: an open list. Both ranges of every copy are held by the list until its reset
    // (after it has run) and by the pending record. Each source's build finished before this
    // list is submitted (its submission retired, [`PostLanded`]), and the claims keep it
    // unwritten until the copy lands or is abandoned.
    unsafe {
        l4.ResourceBarrier(&before);
        for c in &copies {
            l4.CopyRaytracingAccelerationStructure(
                c.new.gpu,
                c.old.gpu,
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
            );
        }
        l4.ResourceBarrier(&after);
    }
    for c in &copies {
        l.keep(&c.old.resource);
        l.keep(&c.new.resource);
        l.hold(Box::new(PrebuiltRecorded(c.clone())));
    }
    let landing = copies.clone();
    l.defer_host(move || {
        for c in &landing {
            c.submitted.store(true, Ordering::Release);
        }
        crate::host::retire(landing.iter().cloned().map(PrebuiltFinished).collect::<Vec<_>>());
    });
    PREBUILT_PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(copies);
}

#[cfg(test)]
mod prebuilt_compaction_tests {
    //! 2026-12-17 (CMAC_RT_COMPACT_PREBUILT): the pure parts of the prebuilt compaction port
    //! (vodka v0.7.7, tag 6a4f304, GPL-3.0-or-later).
    use super::{
        ALLOW_COMPACTION, PrebuiltClaim, PrebuiltOutcome, PrebuiltSource, compact_prebuilt_asked, compaction_claimed, compaction_ends,
        prebuilt_outcome, prebuilt_worthwhile, ranges_disjoint, rehydrate_flags, writer_enters, writer_leaves,
    };
    use std::collections::BTreeMap;

    #[test]
    fn the_switch_is_opt_in_and_only_one() {
        assert!(!compact_prebuilt_asked(None));
        assert!(!compact_prebuilt_asked(Some("")));
        assert!(!compact_prebuilt_asked(Some("0")));
        assert!(!compact_prebuilt_asked(Some("on")));
        assert!(!compact_prebuilt_asked(Some("true")));
        assert!(!compact_prebuilt_asked(Some("11")));
        assert!(compact_prebuilt_asked(Some("1")));
        assert!(compact_prebuilt_asked(Some(" 1 ")));
    }

    #[test]
    fn only_static_bottom_levels_gain_allow_compaction() {
        // Off: as before (never an update), nothing added.
        assert_eq!(rehydrate_flags(0x8 | 0x20, false, false), 0x8);
        assert_eq!(rehydrate_flags(0x4, false, false), 0x4);
        // On: a bottom level that takes no update gains the flag, other flags kept.
        assert_eq!(rehydrate_flags(0x8, false, true), 0x8 | ALLOW_COMPACTION);
        assert_eq!(rehydrate_flags(0x4 | 0x20, false, true), 0x4 | ALLOW_COMPACTION);
        assert_eq!(rehydrate_flags(ALLOW_COMPACTION, false, true), ALLOW_COMPACTION);
        // One that takes updates, and any top level, keeps its flags.
        assert_eq!(rehydrate_flags(0x8 | 0x1, false, true), 0x8 | 0x1);
        assert_eq!(rehydrate_flags(0x8, true, true), 0x8);
        assert_eq!(rehydrate_flags(0x8 | 0x1 | 0x20, true, true), 0x8 | 0x1);
    }

    #[test]
    fn a_copy_must_save_at_least_a_tenth() {
        assert!(!prebuilt_worthwhile(0, 4096));
        assert!(prebuilt_worthwhile(256, 4096));
        // 4096 - 410 = 3686: 3584 fits, 3585 rounds to 3840 and does not.
        assert!(prebuilt_worthwhile(3584, 4096));
        assert!(!prebuilt_worthwhile(3585, 4096));
        assert!(!prebuilt_worthwhile(4096, 4096));
        assert!(!prebuilt_worthwhile(256, 256));
        assert!(!prebuilt_worthwhile(1, 0));
        assert!(!prebuilt_worthwhile(u64::MAX, u64::MAX));
    }

    #[test]
    fn ranges_must_not_overlap() {
        assert!(ranges_disjoint(0, 256, 256, 256));
        assert!(ranges_disjoint(512, 256, 0, 512));
        assert!(!ranges_disjoint(0, 512, 256, 256));
        assert!(!ranges_disjoint(256, 256, 0, 512));
        assert!(!ranges_disjoint(0x1000, 256, 0x1000, 256));
        // A range that overflows the address space is taken to overlap.
        assert!(!ranges_disjoint(u64::MAX - 10, 256, u64::MAX - 100, 256));
        // 2026-12-17. Only one interval overflows and the other ends first.
        assert!(!ranges_disjoint(0, 256, u64::MAX - 10, 256));
        assert!(!ranges_disjoint(u64::MAX - 10, 256, 0, 256));
    }

    // 2026-12-17. Clones share a compacted size, never producer readiness.
    #[test]
    fn inherited_post_build_fence_cannot_authorize_prebuilt_compaction() {
        let original = PrebuiltSource::build(true, false, ALLOW_COMPACTION | 0x8);
        assert!(!original.ready(false));
        assert!(original.ready(true));
        assert!(!PrebuiltSource::Other.ready(true));
        assert!(!PrebuiltSource::build(false, false, ALLOW_COMPACTION).ready(true));
        assert!(!PrebuiltSource::build(true, true, ALLOW_COMPACTION).ready(true));
        for flags in [0, ALLOW_COMPACTION | 0x1, ALLOW_COMPACTION | 0x20] {
            assert!(!PrebuiltSource::build(true, false, flags).ready(true));
        }
    }

    #[test]
    fn writers_and_compaction_copies_exclude_each_other() {
        let mut c = BTreeMap::new();
        // A writer between placement and record refuses a claim.
        assert!(writer_enters(&mut c, 7));
        assert!(!compaction_claimed(&mut c, 7));
        writer_leaves(&mut c, 7);
        assert!(c.is_empty());
        // A claimed copy: a second claim is refused, a writer may not write in place.
        assert!(compaction_claimed(&mut c, 7));
        assert!(!compaction_claimed(&mut c, 7));
        assert!(!writer_enters(&mut c, 7));
        // Another name is not affected.
        assert!(writer_enters(&mut c, 8));
        writer_leaves(&mut c, 8);
        // The copy ending while the writer is still in flight keeps the writer counted.
        compaction_ends(&mut c, 7);
        assert_eq!(c.get(&7), Some(&PrebuiltClaim { writers: 1, compacting: false }));
        assert!(!compaction_claimed(&mut c, 7));
        writer_leaves(&mut c, 7);
        assert!(c.is_empty());
        // Ending or leaving an unknown name is harmless.
        compaction_ends(&mut c, 9);
        writer_leaves(&mut c, 9);
        assert!(c.is_empty());
    }

    #[test]
    fn a_copy_lands_only_after_its_submission_finished() {
        use PrebuiltOutcome::{Abandon, Land, Wait};
        // Recorded, not submitted yet.
        assert_eq!(prebuilt_outcome(false, false, false), Wait);
        // Submitted and still running, also once the reset is seen before the retirement.
        assert_eq!(prebuilt_outcome(true, false, false), Wait);
        assert_eq!(prebuilt_outcome(true, false, true), Wait);
        // Finished: whole.
        assert_eq!(prebuilt_outcome(true, true, false), Land);
        assert_eq!(prebuilt_outcome(true, true, true), Land);
        // Reset without a submission: never run, dropped.
        assert_eq!(prebuilt_outcome(false, false, true), Abandon);
    }
}

/// In place of the DLL's `CopyRaytracingAccelerationStructure(list, dest, source, mode)`: a
/// copy in the compacting mode (D3D12's, 1) of a source built with `ALLOW_COMPACTION` whose
/// compacted size the card has written compacts the host structure to that size; any other
/// copy is a clone, counted by why. The copy is made at its destination, in its block, when
/// its size fits the range the title gave it ([`placed`]).
pub(crate) fn copied(list: usize, dest: u64, source: u64, mode: u32) {
    let Some(ready) = ready() else { return };
    if off() {
        return;
    }
    const COMPACT: u32 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT.0 as u32;
    C[C_CALL_COPIES].fetch_add(1, Ordering::Relaxed);
    crate::barriers::tally::rt_title_call(false, false);
    if mode != COMPACT && mode != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE.0 as u32 {
        C[C_COPY_OTHER_MODE].fetch_add(1, Ordering::Relaxed);
        static SAID: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !said.contains(&mode) {
            said.push(mode);
            tracing::warn!(
                mode,
                "host ray tracing: a structure copy of a mode other than clone and compact; made as a clone"
            );
        }
    }
    // The compacted size when this copy compacts, read once (the card writes it), and the
    // bytes the copy needs: the map is not held over the title's arena entries ([`placed`]).
    // (sc-gpu-15, `CMAC_AMD_RT_SKIP_DEAD_POST`: a compaction copy of a structure whose slot was
    // skipped reads that slot; it is a clone, as for an unflagged source, counted after the read.
    // Never set off: one bool read.)
    let mut read_skipped = false;
    let sized = map_read().as_ref().and_then(|m| m.get(&source)).map(|from| {
        let compact = (mode == COMPACT)
            .then(|| {
                if from.post_skipped {
                    // (It is not `compactable` either: counted as the unflagged sources are.)
                    read_skipped = true;
                    C[C_COMPACT_UNFLAGGED].fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                if !from.compactable {
                    C[C_COMPACT_UNFLAGGED].fetch_add(1, Ordering::Relaxed);
                    return None;
                }
                let n = from.compacted_size();
                if n.is_none() {
                    C[C_COMPACT_UNREAD].fetch_add(1, Ordering::Relaxed);
                }
                n
            })
            .flatten();
        (compact, compact.unwrap_or(from.size), from.top, from.gpu)
    });
    if read_skipped {
        crate::amd_speed::twin_frame::post_skip::reader();
    }
    let Some((compact, size, source_top, source_gpu)) = sized else {
        C[C_COPY_WITHOUT].fetch_add(1, Ordering::Relaxed);
        map().as_mut().and_then(|m| gone(m, dest));
        return;
    };
    // At the destination, in its block, when it fits the range the title gave it; a bottom
    // level that does not, in a range of a slab (2026-12-11, vodka 79a6612, #158).
    let Some(placement) = placed(dest, size, source_top, if compact.is_some() { "a compaction copy" } else { "a copy" }) else {
        // (sc-gpu-15: a reader's clone refused a place, counted; never set off.)
        if read_skipped {
            crate::amd_speed::twin_frame::post_skip::reader_refused();
        }
        return;
    };
    let (resource, gpu, span, lease) = match placement {
        Placement::Block(block, span) => (block, dest, span, None),
        Placement::Slab => {
            let Some(lease) = Lease::take(size, compact.is_some()).map(Arc::new) else {
                if read_skipped {
                    crate::amd_speed::twin_frame::post_skip::reader_refused();
                }
                map().as_mut().and_then(|m| gone(m, dest));
                return;
            };
            (lease.resource.clone(), lease.gpu, None, Some(lease))
        }
    };
    // (sc-gpu-15: a compaction copy whose source took a skipped update between the sizing above
    // and the record, so the recheck below drops it: a reader of the skipped slot, counted after
    // the closure, outside the map's lock. Never set off: no source is `post_skipped` off.)
    let mut raced_skip = false;
    let done = crate::list::with_recording(list as crate::object::This, |l, state| {
        let mut m = map();
        let m = m.get_or_insert_with(BTreeMap::new);
        let Some(from) = m.get(&source) else {
            C[C_COPY_WITHOUT].fetch_add(1, Ordering::Relaxed);
            gone(m, dest);
            return;
        };
        let (from_gpu, top, holds) = (from.gpu, from.top, from.holds.clone());
        let (build_flags, geom_sig) = (from.build_flags, from.geom_sig);
        // A compacted structure takes updates as its source did (D3D12 keeps in it what an
        // update needs while ALLOW_UPDATE is set, and an update's output needs its input's
        // bytes: the title updates it in place, in the range of the compacted size) and is not
        // compacted again; a clone keeps the source's flags and compacted size.
        let (updatable, compactable, compacted, updated) = match compact {
            Some(_) => (from.updatable, false, None, None),
            None => (from.updatable, from.compactable, from.compacted.clone(), from.updated.clone()),
        };
        // (sc-gpu-15: a compaction's result, or a clone of one.)
        let of_compaction = compact.is_some() || from.of_compaction;
        // (sc-gpu-15: a clone keeps its source's skipped slot; a compaction's result has none.)
        let post_skipped = compact.is_none() && from.post_skipped;
        if let Some(n) = compact {
            C[C_COMPACTED].fetch_add(1, Ordering::Relaxed);
            C[C_COMPACTED_FROM].fetch_add(from.size, Ordering::Relaxed);
            C[C_COMPACTED_TO].fetch_add(n, Ordering::Relaxed);
        }
        let (from_resource, from_span) = (from.resource.clone(), from.span.clone());
        let (from_range, ranges) = (from.range.clone(), from.ranges.clone());
        let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else {
            gone(m, dest);
            return;
        };
        // 2026-12-11 (vodka 79a6612): the sizing above and this record take the map's lock
        // apart; a source replaced in between is not copied into a destination sized for the
        // one before.
        if from.gpu != source_gpu
            || from.top != source_top
            || compact.unwrap_or(from.size) != size
            || (compact.is_some() && (!from.compactable || from.compacted_size() != compact))
        {
            raced_skip = compact.is_some() && from.post_skipped;
            gone(m, dest);
            return;
        }
        // (The source's and the destination's ranges of a slab are not handed out again before
        // this list has run.)
        for held in from.lease.iter().chain(lease.iter()) {
            l.hold(Box::new(held.clone()));
        }
        // The copy's positions: the destination's own range again where it holds them, else a
        // new one.
        let fits = |s: &Structure| s.range.as_ref().zip(from_range.as_ref()).is_some_and(|(d, f)| d.len >= f.len);
        let range = from_range.as_ref().and_then(|f| {
            let own = m.get(&dest).filter(|s| s.top == top && fits(s)).and_then(|s| s.range.clone());
            own.or_else(|| allocate(f.len, f.triangles, f.array))
        });
        if top && from_range.is_some() && range.is_none() {
            // No room for the instance array: no host structure.
            gone(m, dest);
            return;
        }
        let how = if compact.is_some() {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
        };
        let copy_positions = from_range.is_some() && range.is_some();
        let (pre_targets, pre_len) = pre_copy_uav_targets(
            &from_resource,
            &resource,
            copy_positions.then_some(&ready.copies._pool),
        );
        let pre_barriers = pre_targets.map(uav_barrier_for);
        l.note_rt_write();
        l.noted_barrier();
        // SAFETY: an open list; both structures (and the process-lifetime positions pool)
        // live while the list holds them.
        unsafe {
            l4.ResourceBarrier(&pre_barriers[..pre_len]);
            l4.CopyRaytracingAccelerationStructure(gpu, from_gpu, how);
        }
        if let (Some(f), Some(r)) = (&from_range, &range) {
            let copies = &ready.copies;
            copies.copy.bind(l);
            let quads = (f.len / 16) as u32;
            let groups = quads.div_ceil(64).clamp(1, MOST_GROUPS);
            // SAFETY: an open list; the pool lives as long as the process, both ranges while
            // the list holds them.
            unsafe {
                let constants = [f.at as u32, r.at as u32, quads, groups * 64];
                l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                l.list.SetComputeRootUnorderedAccessView(1, copies.gpu);
                l.list.Dispatch(groups, 1, 1);
            }
            l.hold(Box::new([f.clone(), r.clone()]));
            state.host_compute_lost();
            POS[X_COPIED].fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: an open list; targeted UAV barriers on the written AS (and positions pool if copied).
        unsafe {
            if copy_positions {
                l4.ResourceBarrier(&[uav_barrier_for(&resource), uav_barrier_for(&ready.copies._pool)]);
            } else {
                l4.ResourceBarrier(&[uav_barrier_for(&resource)]);
            }
        }
        l.keep(&from_resource);
        l.keep(&resource);
        keep_span(l, &from_span);
        keep_span(l, &span);
        put(
            m,
            dest,
            Structure {
                resource,
                gpu,
                size,
                // (A range of a slab for an oversized bottom level, 2026-12-11.)
                lease,
                span,
                top,
                updatable,
                build_flags,
                geom_sig,
                holds,
                prev: None,
                range,
                ranges,
                compactable,
                // 2026-12-17. Keep the title's size metadata on a clone,
                // but never use its source fence for layer-initiated copies.
                prebuilt_source: PrebuiltSource::Other,
                compacted,
                updated,
                of_compaction,
                post_skipped,
            },
        );
        C[C_COPIES].fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "diagnostics")]
        if top {
            with(&TOPS, |m| {
                if let Some(d) = m.get(&source).cloned() {
                    m.insert(dest, d);
                }
            });
        } else {
            with(&MADE, |m| {
                let geometries = m.get(&source).map(|f| f.geometries.clone()).unwrap_or_default();
                m.insert(dest, Made { how: format!("copied from {source:#x}"), geometries });
            });
        }
    });
    if raced_skip {
        crate::amd_speed::twin_frame::post_skip::reader_raced();
    }
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

/// The host form of the D3D12 inputs at `inputs` (type, flags, count, layout, pointer) for a
/// structure at `dest`; `None` (the structure loses any host structure it had) when refused.
fn job(dest: u64, inputs: u64) -> Option<Job> {
    let refuse = |r: Refusal| -> Option<Job> {
        r.count();
        map().as_mut().and_then(|m| gone(m, dest));
        None
    };
    let Header { top, flags, count, descs: at } = match header(inputs) {
        Ok(h) => h,
        Err(r) => return refuse(r),
    };
    let mut job = Job {
        dest,
        top,
        flags,
        count,
        geometries: Vec::new(),
        decodes: Vec::new(),
        positions: Vec::new(),
        transforms: Vec::new(),
        instances: None,
        array: None,
        info: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default(),
        block: None,
        span: None,
        scratch: None,
        posts: Vec::new(),
        #[cfg(feature = "diagnostics")]
        described: Vec::new(),
        #[cfg(feature = "diagnostics")]
        sources: Vec::new(),
    };
    if count == 0 {
        return Some(job);
    }
    if top {
        // 64-byte instance descriptions in title memory.
        let len = u64::from(count) * 64;
        let Some(copy) = crate::shadow::find(at, len).filter(|c| c.left(at) >= len) else {
            return refuse(Refusal::NoCopy);
        };
        let gpu = copy.gpu(at);
        if gpu % 4 != 0 {
            return refuse(Refusal::Alignment);
        }
        job.instances = Some((gpu, (gpu & 15) as u32));
        #[cfg(feature = "diagnostics")]
        {
            let mut d = vec![[0u32; 16]; count.min(1 << 16) as usize];
            // SAFETY: plain data of that many bytes.
            let bytes = unsafe { std::slice::from_raw_parts_mut(d.as_mut_ptr().cast::<u8>(), d.len() * 64) };
            // Title memory holds the descriptions as the CPU wrote them, which is
            // what the build reads, also when the ring member is a buffer the GPU
            // owns (its shader writes come after the build): not a stale read.
            if crate::host::read_title(at as *const u8, bytes) {
                job.described = d;
            }
        }
        COPIES.with(|c| c.borrow_mut().push((copy, at, len)));
        return Some(job);
    }
    let mut copies = Vec::new();
    for i in 0..u64::from(count.min(MOST_GEOMETRIES)) {
        match geometry(at + i * 56, &mut copies) {
            Ok((g, decode, positions, transform, seen)) => {
                if let Some((source, triangles, swap, ib_bytes)) = decode {
                    job.decodes.push((job.geometries.len(), source, triangles, swap, ib_bytes));
                }
                if let Some((source, stride)) = positions {
                    // SAFETY: triangle descriptions (`geometry` makes only those).
                    let vertices = unsafe { g.Anonymous.Triangles.VertexCount };
                    job.positions.push((job.geometries.len(), source, vertices, stride));
                }
                if let Some((at, bytes)) = transform {
                    job.transforms.push((job.geometries.len(), at, bytes));
                }
                job.geometries.push(g);
                #[cfg(feature = "diagnostics")]
                job.sources.push(seen);
                #[cfg(not(feature = "diagnostics"))]
                let () = seen;
            }
            Err(r) => return refuse(r),
        }
    }
    COPIES.with(|c| c.borrow_mut().extend(copies));
    Some(job)
}

/// The host's sizes of `job` built in full (an update's scratch beside them), into
/// [`Job::info`]: the prebuild of the inputs the build will take, with the addresses the
/// build sets later (transforms, decoded indices and positions, the instances) present.
fn size_job(ready: &Ready, job: &mut Job) {
    let stand_in = ready.empty_gpu;
    // 2026-12-15: no allocation or mutating the recorded job for the
    // common short or already-complete descriptions. Keep the general path.
    let instances = if job.top && job.count > 0 { stand_in } else { 0 };
    if crate::rev5::sizes() && job.transforms.is_empty() && job.decodes.is_empty()
        && job.positions.is_empty()
    {
        let inputs = host_inputs(job.top, job.flags & !0x20, job.count, &job.geometries, instances);
        job.info = sizes::query(&ready.device, &inputs, &job.geometries);
        return;
    }
    let mut short;
    let mut long;
    let geometries = if crate::rev5::sizes() && job.geometries.len() <= sizes::SHORT {
        short = [D3D12_RAYTRACING_GEOMETRY_DESC::default(); sizes::SHORT];
        let slice = &mut short[..job.geometries.len()];
        slice.copy_from_slice(&job.geometries);
        slice
    } else {
        long = job.geometries.clone();
        long.as_mut_slice()
    };
    for g in job.transforms.iter().map(|t| t.0) {
        geometries[g].Anonymous.Triangles.Transform3x4 = stand_in;
    }
    for g in job.decodes.iter().map(|d| d.0) {
        geometries[g].Anonymous.Triangles.IndexBuffer = stand_in;
    }
    for g in job.positions.iter().map(|p| p.0) {
        geometries[g].Anonymous.Triangles.VertexBuffer.StartAddress = stand_in;
    }
    let inputs = host_inputs(job.top, job.flags & !0x20, job.count, geometries, instances);
    job.info = sizes::query(&ready.device, &inputs, geometries);
}

thread_local! {
    /// Host copies the jobs being made read, with the title range: brought up to date on the
    /// list the jobs are recorded on.
    static COPIES: std::cell::RefCell<Vec<(Arc<crate::shadow::Shadow>, u64, u64)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The component bytes of a vertex format the host builds from (tier 1.1), `None` for
/// others.
fn component(format: u32) -> Option<u64> {
    match format {
        6 | 16 | 24 => Some(4),
        10 | 34 | 13 | 37 | 11 | 35 => Some(2),
        28 | 31 | 49 | 51 => Some(1),
        _ => None,
    }
}

/// The bytes of one vertex of a format [`component`] takes.
fn vertex_bytes(format: u32) -> u64 {
    match format {
        6 => 12,
        16 | 10 | 13 | 11 => 8,
        34 | 37 | 35 | 24 | 28 | 31 => 4,
        _ => 2,
    }
}

/// What [`geometry`] says of the title's side of a geometry: its [`Source`] in diagnostics
/// builds, nothing in others.
#[cfg(feature = "diagnostics")]
type Seen = Source;
#[cfg(not(feature = "diagnostics"))]
type Seen = ();

/// Geometries of one bottom level the host builds and sizes at most (the rest of a longer
/// list are not built).
const MOST_GEOMETRIES: u32 = 1 << 16;

/// The 24-byte D3D12 inputs at `at` (type, flags, count, layout, pointer) as the host takes
/// them: the level, the D3D12 build flags (the title's bits above them dropped), the count, the
/// title address of the instance or geometry descriptions. A layout other than an array is
/// refused (with descriptions to read).
struct Header {
    top: bool,
    flags: u32,
    count: u32,
    descs: u64,
}

fn header(at: u64) -> Result<Header, Refusal> {
    let _window = opt::window(at, 24);
    let (Some(kind), Some(flags), Some(count), Some(layout), Some(descs)) =
        (read::<u32>(at), read::<u32>(at + 4), read::<u32>(at + 8), read::<u32>(at + 12), read::<u64>(at + 16))
    else {
        return Err(Refusal::Unreadable);
    };
    if count > 0 && layout != 0 {
        return Err(Refusal::Layout);
    }
    Ok(Header { top: kind == 0, flags: flags & 0x3F, count, descs })
}

/// A geometry description as the host builds it, from its 56 bytes alone ([`describe`]), and
/// the title's side of it that the build reads buffers by.
struct Described {
    desc: D3D12_RAYTRACING_GEOMETRY_DESC,
    /// The title's index and vertex formats, the description's transform field (an address, or
    /// at a prebuild a marker: 0 none, else one), index and vertex counts, index and vertex
    /// buffers (title addresses), stride (the low 15 bits), corner swap (stride bit 15).
    index_format: u32,
    vertex_format: u32,
    transform: u64,
    indices: u32,
    vertices: u32,
    ib: u64,
    vb: u64,
    stride: u64,
    swap: bool,
}

/// The geometry description (56 bytes: type, flags, transform, index format, vertex format,
/// index count, vertex count, index buffer, vertex buffer, stride) at `g` in host form, reading
/// no buffer: what the build takes ([`geometry`] sets its addresses) and the prebuild sizes
/// ([`prebuild`]), so that the title is told the sizes of what the host builds. The host's
/// formats: format 16 (quantised positions) decoded to R32G32B32_FLOAT with a stride of 12,
/// the packed index format 53 decoded to R16_UINT, three indices a triangle (what the title
/// tells its prebuilds: 57 and that count). D3D12's prebuild may look at whether an address is
/// null and at nothing behind it: each address the build will have (a transform where the
/// field is not 0, an index buffer where there is an index format, a vertex buffer where there
/// are vertices) is `stand_in` here, the others 0.
fn describe(g: u64, stand_in: u64) -> Result<Described, Refusal> {
    let _window = opt::window(g, 56);
    let r = |at: u64| read::<u32>(at).ok_or(Refusal::Unreadable);
    let r64 = |at: u64| read::<u64>(at).ok_or(Refusal::Unreadable);
    if r(g)? != 0 {
        return Err(Refusal::Procedural);
    }
    let flags = r(g + 4)?;
    let transform = r64(g + 8)?;
    let (index_format, vertex_format) = (r(g + 16)?, r(g + 20)?);
    let (indices, vertices) = (r(g + 24)?, r(g + 28)?);
    let (ib, vb) = (r64(g + 32)?, r64(g + 40)?);
    let stride_word = r64(g + 48)?;
    // The console's stride is the low 15 bits; bit 15 swaps corners 0 and 2 of a packed
    // index buffer's triangles.
    let stride = stride_word & 0x7FFF;
    let swap = stride_word & 0x8000 != 0;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    if vertices > 0 && stride % comp != 0 {
        return Err(Refusal::Alignment);
    }
    // What the build reads: the decoded positions of format 16, else the title's vertices.
    let (vertex_host, stride_host) =
        if vertex_format == 16 { (DXGI_FORMAT_R32G32B32_FLOAT, 12) } else { (DXGI_FORMAT(vertex_format as i32), stride) };
    let (index_host, count_host) = match index_format {
        0 => (DXGI_FORMAT_UNKNOWN, indices),
        57 | 42 => (DXGI_FORMAT(index_format as i32), indices),
        53 => (DXGI_FORMAT_R16_UINT, indices / 3 * 3),
        _ => return Err(Refusal::IndexFormat),
    };
    let present = |yes: bool| if yes { stand_in } else { 0 };
    let desc = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS(flags as i32 & 3),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: present(transform != 0),
                IndexFormat: index_host,
                VertexFormat: vertex_host,
                IndexCount: count_host,
                VertexCount: vertices,
                IndexBuffer: present(index_format != 0),
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: present(vertices > 0),
                    StrideInBytes: stride_host,
                },
            },
        },
    };
    Ok(Described { desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap })
}

/// From vodka (skuza-oss/vodka, GPL-3.0-or-later) b766927 (`CMAC_RT_FAST_TRACE`) with f12cd37, its
/// fix #66 (2026-12-10): which host structures are built for fast tracing (`PREFER_FAST_TRACE` in
/// place of `PREFER_FAST_BUILD`) whatever the title asked ([`fast_trace_flags`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FastTrace {
    /// The title's own flags.
    Off,
    /// Top levels only: every ray starts in one, and its size is asked with the same flags.
    /// vodka's default since #66.
    TopOnly,
    /// Top levels, and bottom levels that take no update (vodka's first form). On NVIDIA such a
    /// bottom level is about 1.47 times the size, so its copy into the range the title sized for
    /// it is refused and its shadows are missing (sunlight indoors): by `all` only.
    All,
}

/// What a `CMAC_RT_FAST_TRACE` value asks: `0` or `off` nothing, `all` or `blas` the bottom
/// levels too, anything else (and unset) top levels only.
fn fast_trace_asked(value: Option<&str>) -> FastTrace {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off") => FastTrace::Off,
        Some("all" | "blas") => FastTrace::All,
        _ => FastTrace::TopOnly,
    }
}

/// The build flags the host is given for the title's `flags` under `mode`: the same for a
/// structure's size, its build and its updates, since all three go through [`host_inputs`] (an
/// update's flags must be its build's).
fn fast_trace_mapped(mode: FastTrace, top: bool, flags: u32) -> u32 {
    let allow_update = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE.0 as u32;
    let promote = match mode {
        FastTrace::Off => false,
        FastTrace::TopOnly => top,
        FastTrace::All => top || flags & allow_update == 0,
    };
    if promote {
        let fast_build = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD.0 as u32;
        let fast_trace = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32;
        (flags & !fast_build) | fast_trace
    } else {
        flags
    }
}

/// [`fast_trace_mapped`] under `CMAC_RT_FAST_TRACE` (read once): the host's flags for the title's.
/// What the layer keeps of a structure (`Structure::build_flags`, whether it takes updates or
/// compaction) stays the title's own flags.
fn fast_trace_flags(top: bool, flags: u32) -> u32 {
    static MODE: OnceLock<FastTrace> = OnceLock::new();
    let mode = *MODE.get_or_init(|| {
        let mode = fast_trace_asked(std::env::var("CMAC_RT_FAST_TRACE").ok().as_deref());
        tracing::info!(?mode, "host ray tracing: structures built for fast tracing (CMAC_RT_FAST_TRACE)");
        mode
    });
    fast_trace_mapped(mode, top, flags)
}

#[cfg(test)]
mod fast_trace_tests {
    use super::{FastTrace, fast_trace_asked, fast_trace_mapped};

    /// D3D12's build flags: ALLOW_UPDATE 1, ALLOW_COMPACTION 2, PREFER_FAST_TRACE 4,
    /// PREFER_FAST_BUILD 8, PERFORM_UPDATE 0x20.
    #[test]
    fn top_levels_trace_fast_by_default_and_bottom_levels_only_by_all() {
        assert_eq!(fast_trace_asked(None), FastTrace::TopOnly);
        assert_eq!(fast_trace_asked(Some("1")), FastTrace::TopOnly);
        assert_eq!(fast_trace_asked(Some(" OFF ")), FastTrace::Off);
        assert_eq!(fast_trace_asked(Some("0")), FastTrace::Off);
        assert_eq!(fast_trace_asked(Some("all")), FastTrace::All);
        assert_eq!(fast_trace_asked(Some("blas")), FastTrace::All);
        // A top level asked for a fast build is built for fast tracing, an update of it too
        // (the same flags but PERFORM_UPDATE), and its other flags stay.
        assert_eq!(fast_trace_mapped(FastTrace::TopOnly, true, 0x8), 0x4);
        assert_eq!(fast_trace_mapped(FastTrace::TopOnly, true, 0x8 | 0x1), 0x4 | 0x1);
        assert_eq!(fast_trace_mapped(FastTrace::TopOnly, true, 0x8 | 0x1 | 0x20), 0x4 | 0x1 | 0x20);
        assert_eq!(fast_trace_mapped(FastTrace::TopOnly, true, 0x4 | 0x2), 0x4 | 0x2);
        // The fix #66: no bottom level is touched by default, static or not.
        for flags in [0x8, 0x8 | 0x2, 0x8 | 0x1, 0x2, 0] {
            assert_eq!(fast_trace_mapped(FastTrace::TopOnly, false, flags), flags, "{flags:#x}");
            assert_eq!(fast_trace_mapped(FastTrace::Off, false, flags), flags, "{flags:#x}");
            assert_eq!(fast_trace_mapped(FastTrace::Off, true, flags), flags, "{flags:#x}");
        }
        // `all`: bottom levels that take no update as well; one that does keeps its flags.
        assert_eq!(fast_trace_mapped(FastTrace::All, false, 0x8 | 0x2), 0x4 | 0x2);
        assert_eq!(fast_trace_mapped(FastTrace::All, false, 0x8 | 0x1), 0x8 | 0x1);
        assert_eq!(fast_trace_mapped(FastTrace::All, true, 0x8 | 0x1), 0x4 | 0x1);
    }
}

/// D3D12 inputs of a structure: `count` instances at `instances` for a top level, `geometries`
/// for a bottom level. The prebuild and the build make theirs here.
fn host_inputs(
    top: bool,
    flags: u32,
    count: u32,
    geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC],
    instances: u64,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: if top {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
        } else {
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
        },
        // (the host's flags for the title's: `CMAC_RT_FAST_TRACE`, vodka b766927 and f12cd37,
        // 2026-12-10)
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(fast_trace_flags(top, flags) as i32),
        NumDescs: if top { count } else { geometries.len() as u32 },
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: if top {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: instances }
        } else {
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: geometries.as_ptr() }
        },
    }
}

/// In place of the DLL's `GetRaytracingAccelerationStructurePrebuildInfo(inputs, stream,
/// info)`: the sizes (result, scratch, update scratch) the title is told for a structure of the
/// 24-byte D3D12 inputs at `inputs` (descriptions as the build's, [`header`] and [`describe`]),
/// the host device's prebuild of them; 0 for inputs the layer does not build by their
/// description (counted by why), which the title takes as no structure. `None` without host
/// ray tracing ([`ready`]): the console library answers ([`crate::bvh`]). The stream
/// description (the console's, of a dehydrated structure) is null at every call the title
/// makes; one that is not is said once, counted and not read.
pub(crate) fn prebuild(inputs: u64, stream: u64) -> Option<[u64; 3]> {
    let Some(ready) = ready() else {
        C[C_PREBUILD_CONSOLE].fetch_add(1, Ordering::Relaxed);
        return None;
    };
    if stream != 0 {
        C[C_PREBUILD_STREAM].fetch_add(1, Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                stream = format_args!("{stream:#x}"),
                "host ray tracing: a prebuild with a stream description; answered with the host's sizes of its \
                 inputs, the description not read"
            );
        });
    }
    let stand_in = ready.empty_gpu;
    let sized = header(inputs).and_then(|h| {
        // 2026-12-15: size the same short layouts here as during the build.
        // Validate every incoming descriptor before consulting cached sizes.
        let n = if h.top { 0 } else { h.count.min(MOST_GEOMETRIES) as usize };
        let mut short;
        let mut long = Vec::new();
        let geometries: &[_] = if crate::rev5::sizes() && n <= sizes::SHORT {
            short = [D3D12_RAYTRACING_GEOMETRY_DESC::default(); sizes::SHORT];
            for (i, dst) in short[..n].iter_mut().enumerate() {
                *dst = describe(h.descs + i as u64 * 56, stand_in)?.desc;
            }
            &short[..n]
        } else {
            for i in 0..n {
                long.push(describe(h.descs + i as u64 * 56, stand_in)?.desc);
            }
            &long
        };
        let instances = if h.top && h.count > 0 { stand_in } else { 0 };
        let inputs = host_inputs(h.top, h.flags, h.count, geometries, instances);
        let info = sizes::query(&ready.device, &inputs, geometries);
        Ok((h.top, h.top.then_some(h.count), info))
    });
    match sized {
        Ok((top, top_count, info)) => {
            C[if top { C_PREBUILD_TOP } else { C_PREBUILD_BOTTOM }].fetch_add(1, Ordering::Relaxed);
            if let Some(count) = top_count.filter(|_| info.ResultDataMaxSizeInBytes > 0) {
                let mut asked = top_asks();
                let most = asked.entry(info.ResultDataMaxSizeInBytes).or_insert(0);
                *most = (*most).max(count);
            }
            // A scratch of 0 is the title's word for no structure as much as a result of 0;
            // D3D12 may need none for a structure it builds: the title is told 256 bytes (the
            // scratch's alignment) for it.
            let result = info.ResultDataMaxSizeInBytes;
            let scratch = if result > 0 { info.ScratchDataSizeInBytes.max(256) } else { info.ScratchDataSizeInBytes };
            Some([result, scratch, info.UpdateScratchDataSizeInBytes])
        }
        Err(r) => {
            r.zero();
            Some([0; 3])
        }
    }
}

/// A geometry description (56 bytes) at `g` in host form ([`describe`], with the build's
/// addresses), the packed index buffer to decode for it: (host address and bias, triangles,
/// corner swap), the quantised positions to decode for it: (host address and bias of the
/// header, stride), its transform (title address, the 48 bytes there now; the description's
/// `Transform3x4` is set by [`place_transforms`]), and its title side.
#[allow(clippy::type_complexity)]
fn geometry(
    g: u64,
    copies: &mut Vec<(Arc<crate::shadow::Shadow>, u64, u64)>,
) -> Result<
    (
        D3D12_RAYTRACING_GEOMETRY_DESC,
        Option<((u64, u64), u32, bool, u32)>,
        Option<((u64, u64), u32)>,
        Option<(u64, [u32; 12])>,
        Seen,
    ),
    Refusal,
> {
    let Described { mut desc, index_format, vertex_format, transform, indices, vertices, ib, vb, stride, swap } =
        describe(g, 0)?;
    let comp = component(vertex_format).ok_or(Refusal::VertexFormat)?;
    let mut copy_of = |at: u64, len: u64| -> Result<u64, Refusal> {
        let c = crate::shadow::find(at, len).ok_or(Refusal::NoCopy)?;
        if c.left(at) < len {
            return Err(Refusal::NoCopy);
        }
        let gpu = c.gpu(at);
        copies.push((c, at, len));
        Ok(gpu)
    };
    // The title's bytes now: it wrote them before the call and does not again while the
    // record is in use ([`Job::transforms`]).
    let transform_bytes = if transform != 0 {
        Some((transform, read::<[u32; 12]>(transform).ok_or(Refusal::Unreadable)?))
    } else {
        None
    };
    // Vertex format 16, the console's quantised position ([`POSITIONS`]): its header, before
    // the vertex buffer, is read with the vertices from the same host copy.
    let quantised = vertex_format == 16;
    let mut positions = None;
    let vertex_gpu = if vertices > 0 {
        let len = u64::from(vertices - 1) * stride + vertex_bytes(vertex_format);
        let gpu = if quantised {
            let header = vb.checked_sub(HEADER).ok_or(Refusal::Header)?;
            // Readable title memory: a page that is not reads as zeros in a
            // copy. A piece's address is not memory: its system copy is
            // read (`crate::pieces`), and a header outside the vertex
            // buffer's piece is counted.
            crate::pieces::header(header, vb);
            read::<[u32; 8]>(crate::pieces::readable(header, HEADER, crate::pieces::Reader::Header)).ok_or(Refusal::Header)?;
            copy_of(header, HEADER + len)? + HEADER
        } else {
            copy_of(vb, len)?
        };
        if gpu % comp != 0 {
            return Err(Refusal::Alignment);
        }
        if quantised {
            let header = gpu - HEADER;
            // (the decoded buffer's address is set when it is made)
            positions = Some(((header & !15, header & 15), stride as u32));
            0
        } else {
            gpu
        }
    } else {
        0
    };
    let (index_gpu, decode) = match index_format {
        0 => (0, None),
        57 | 42 => {
            let size = if index_format == 57 { 2 } else { 4 };
            let gpu = copy_of(ib, u64::from(indices) * size)?;
            if gpu % size != 0 {
                return Err(Refusal::Alignment);
            }
            (gpu, None)
        }
        // 53 ([`describe`] takes no other)
        _ => {
            let len = crate::bvh::packed_indices(ib);
            if len == 0 {
                return Err(Refusal::Unreadable);
            }
            let ib_bytes = u32::try_from(len)
                .ok()
                .filter(|&n| n <= u32::MAX - 16)
                .ok_or(Refusal::Unreadable)?;
            let gpu = copy_of(ib, len)?;
            if gpu % 4 != 0 {
                return Err(Refusal::Alignment);
            }
            // (the decoded buffer's address is set when it is made)
            (0, Some(((gpu & !15, gpu & 15), indices / 3, swap, ib_bytes)))
        }
    };
    // SAFETY: triangle descriptions (`describe` makes only those).
    unsafe {
        let t = &mut desc.Anonymous.Triangles;
        t.Transform3x4 = 0;
        t.IndexBuffer = index_gpu;
        t.VertexBuffer.StartAddress = vertex_gpu;
    }
    #[cfg(feature = "diagnostics")]
    let seen = Source {
        vertices_at: vb,
        indices_at: ib,
        transform_at: transform,
        stride,
        vertex_format,
        index_format,
        swap,
        vertices,
        indices,
    };
    #[cfg(not(feature = "diagnostics"))]
    let seen = ();
    Ok((desc, decode, positions, transform_bytes, seen))
}

/// Puts the jobs' transforms ([`Job::transforms`]) in `l`'s upload memory, 48 bytes each (on
/// 16 bytes, as D3D12 asks), and points their geometries' `Transform3x4` there. Without
/// upload memory the jobs that have transforms are taken out (counted: no buffer) and their
/// structures lose any host structure. In diagnostics builds the title's bytes are read again when the list is submitted, where the mirror read
/// them before, and compared ([`transforms_checked`]).
fn place_transforms(l: &HostList, jobs: &mut Vec<Job>) {
    let n: usize = jobs.iter().map(|j| j.transforms.len()).sum();
    if n == 0 {
        return;
    }
    let Some((gpu, data)) = l.scratch(48 * n as u64) else {
        C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        let mut m = map();
        jobs.retain(|j| {
            if j.transforms.is_empty() {
                return true;
            }
            m.as_mut().and_then(|m| gone(m, j.dest));
            false
        });
        return;
    };
    let mut at = 0u64;
    for job in jobs.iter_mut() {
        for &(g, _, bytes) in &job.transforms {
            // SAFETY: `data` maps `48 * n` bytes of upload memory the list holds until it is
            // reset; `at` stays below that.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<u8>(), data.add(at as usize), 48) };
            job.geometries[g].Anonymous.Triangles.Transform3x4 = gpu + at;
            at += 48;
        }
    }
    C[C_TRANSFORMS].fetch_add(n as u64, Ordering::Relaxed);
    #[cfg(feature = "diagnostics")]
    {
        let kept: Vec<(u64, [u32; 12])> =
            jobs.iter().flat_map(|j| j.transforms.iter().map(|&(_, at, bytes)| (at, bytes))).collect();
        l.defer_host(move || transforms_checked(&kept));
    }
}

/// The transforms' check (diagnostics builds), at the
/// submission of the list a call's builds were recorded on: the title's 48 bytes at each
/// transform's address against those read at the call ([`TRANSFORM_CHECK`]).
#[cfg(feature = "diagnostics")]
fn transforms_checked(kept: &[(u64, [u32; 12])]) {
    for &(at, bytes) in kept {
        let mut now = [0u32; 12];
        // SAFETY: plain data of 48 bytes.
        let to = unsafe { std::slice::from_raw_parts_mut(now.as_mut_ptr().cast::<u8>(), 48) };
        let i = if !crate::host::read_title(at as *const u8, to) {
            T_UNREADABLE
        } else if now != bytes {
            static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                tracing::warn!(
                    at = format_args!("{at:#x}"),
                    "host ray tracing: a geometry transform changed in title memory between the title's build call and \
                     the submission of its list, the build used the bytes at the call (the first 8 are said)"
                );
            }
            T_CHANGED
        } else {
            T_SAME
        };
        TRANSFORM_CHECK[i].fetch_add(1, Ordering::Relaxed);
    }
}

/// The transforms' check since the last report: the same at the submission, changed, not
/// readable.
#[cfg(feature = "diagnostics")]
static TRANSFORM_CHECK: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
#[cfg(feature = "diagnostics")]
const T_SAME: usize = 0;
#[cfg(feature = "diagnostics")]
const T_CHANGED: usize = 1;
#[cfg(feature = "diagnostics")]
const T_UNREADABLE: usize = 2;

/// Records `jobs` on the host list of the title's list `list`: the decodes and instance
/// passes, then the builds and the compacted sizes.
fn record(list: usize, jobs: Vec<Job>, rehydrate: bool) {
    let copies = COPIES.with(|c| std::mem::take(&mut *c.borrow_mut()));
    if jobs.is_empty() {
        return;
    }
    // (`CMAC_CUT_DIAG`: the refreshes below are the builds', not the title's work.)
    let _building = crate::cutdiag::on().then(crate::cutdiag::reuse::building);
    let Some(ready) = made() else { return };
    // `CMAC_AMD_RT_BUILD_QUEUE` (`crate::rtq`, AMD cards, off unless set): the builds of a
    // phase-78 call on a side list of their own, run on the second host queue; the refreshes of
    // their inputs stay on the title's host list before them.
    let jobs = if crate::rtq::on() {
        match side_build(ready, list, jobs, rehydrate, &copies) {
            Ok(()) => return,
            Err(jobs) => jobs,
        }
    } else {
        jobs
    };
    let done = crate::list::with_recording(list as crate::object::This, |l, state| {
        // (Lane idle2-rtbar, AMD cards: what stands behind the call on its list, read before its
        // own uploads; should those end the tail of the call before, they parted the two, [`join`].)
        let behind = crate::barriers::held::track().then(|| {
            let holder = crate::barriers::holder(l);
            (holder, holder.rt_entry())
        });
        for (copy, at, len) in &copies {
            copy.refresh(l, *at, *len, Ask::sized(Who::RtRange, *len));
        }
        let behind = behind.map(|(holder, entry)| {
            let entry = if entry == RtEntry::Adjacent && !holder.rt_adjacent() {
                RtEntry::Broken(crate::barriers::held::By::Refresh)
            } else {
                entry
            };
            (holder, entry)
        });
        let passes = record_jobs(ready, l, jobs, rehydrate, scoped::Order::of(&copies), behind);
        if passes {
            // Our passes set the compute root signature and pipeline.
            state.host_compute_lost();
        }
    });
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

/// `CMAC_AMD_RT_BUILD_QUEUE` ([`record`]): records `jobs`, a build call's on title list `list`, on
/// a side list cut out of it (`crate::list::side_record`) when the call may move
/// (`crate::rtq::decide`), counted either way; the jobs back where it stays inline. The input
/// copies (`copies`) are brought up to date on the title's host list before the side list, as
/// inline, and held by the side list until it has run.
fn side_build(
    ready: &Ready,
    list: usize,
    jobs: Vec<Job>,
    rehydrate: bool,
    copies: &[(Arc<crate::shadow::Shadow>, u64, u64)],
) -> Result<(), Vec<Job>> {
    let this = list as crate::object::This;
    let compute_list = crate::list::host_list(this).is_some_and(|l| l.on_compute());
    let mut memory: Vec<crate::rtq::Memory> = copies
        .iter()
        .map(|(copy, at, len)| crate::rtq::Memory {
            fed: copy.fed() || crate::heapfeed::holds(*at, *len),
            pieces: crate::pieces::holds(*at, *len),
            cards_own: crate::heapfeed::touches_cards_own(*at, *len),
        })
        .collect();
    let mut scratch = true;
    for job in &jobs {
        match &job.scratch {
            Some((at, len, Some(_))) => memory.push(crate::rtq::Memory {
                fed: crate::heapfeed::holds(*at, *len),
                pieces: crate::pieces::holds(*at, *len),
                cards_own: crate::heapfeed::touches_cards_own(*at, *len),
            }),
            _ => scratch = false,
        }
    }
    let call = crate::rtq::Call {
        phase: crate::cutdiag::phase(),
        rehydrate,
        compute_list,
        // (Title lists written down, `CMAC_DEFER_LISTS`, are covered: `side_record` cuts the
        // list of ours at the translation's point.)
        other_path: crate::rtq::other_path(!crate::host::late(), crate::queues::one_queue(), compact_prebuilt_on()),
        scratch,
        memory: &memory,
    };
    if let Err(keep) = crate::rtq::decide(&call) {
        crate::rtq::recorded(Some(keep));
        return Err(jobs);
    }
    let order_of = scoped::Order::of(copies);
    let mut held = Some(jobs);
    let cut = crate::list::side_record(this, |l: &HostList, side: &HostList| {
        let Some(jobs) = held.take() else { return };
        for (copy, at, len) in copies {
            copy.refresh(l, *at, *len, Ask::sized(Who::RtRange, *len));
            // (The side list reads the copy's buffer: held until it has run.)
            side.hold(Box::new(copy.clone()));
            side.keep(&copy.buffer);
        }
        // SAFETY: an open list. What the graphics queue wrote before is ordered by the fence wait
        // on the second queue; this keeps the builds behind it where the side list runs inline.
        unsafe { side.list.ResourceBarrier(&[uav_barrier()]) };
        record_jobs(ready, side, jobs, rehydrate, order_of, None);
    });
    match cut {
        Ok(()) => {
            crate::rtq::recorded(None);
            Ok(())
        }
        Err((f, why)) => {
            // (Not called: the jobs are still held here.)
            drop(f);
            crate::rtq::recorded(Some(why));
            Err(held.take().unwrap_or_default())
        }
    }
}

/// Takes the next entry for a job index from an index-sorted table list.
#[inline]
fn next_indexed<'a, T>(items: &'a [(usize, T)], cursor: &mut usize, index: usize) -> Option<&'a T> {
    while items.get(*cursor).is_some_and(|(at, _)| *at < index) {
        *cursor += 1;
    }
    let (at, item) = items.get(*cursor)?;
    if *at != index {
        return None;
    }
    *cursor += 1;
    Some(item)
}

#[cfg(test)]
mod indexed_table_tests {
    use super::next_indexed;

    #[test]
    fn sorted_cursor_matches_linear_lookup_for_sparse_indices() {
        let tables = [(1usize, 10usize), (4, 40), (7, 70)];
        let mut cursor = 0;

        for index in 0..9 {
            let expected = tables
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, value)| value);
            assert_eq!(next_indexed(&tables, &mut cursor, index), expected);
        }
        assert_eq!(cursor, tables.len());
    }

    #[test]
    #[ignore = "microbenchmark; run in release mode with --ignored --nocapture"]
    fn benchmark_sorted_table_cursor() {
        use std::{hint::black_box, time::Instant};

        for (jobs, rounds) in [(64usize, 1_000usize), (256, 250), (1_024, 50), (4_096, 5)] {
            // Half the jobs have a table, matching a sparse set of top-level builds.
            let tables: Vec<(usize, usize)> =
                (0..jobs).step_by(2).map(|index| (index, index)).collect();

            let begin = Instant::now();
            for _ in 0..rounds {
                for job in 0..jobs {
                    black_box(
                        tables
                            .iter()
                            .find(|(at, _)| *at == job)
                            .map(|(_, value)| value),
                    );
                }
            }
            let linear = begin.elapsed();

            let begin = Instant::now();
            for _ in 0..rounds {
                let mut cursor = 0;
                for job in 0..jobs {
                    black_box(next_indexed(&tables, &mut cursor, job));
                }
            }
            let sorted = begin.elapsed();

            println!(
                "rt_table_lookup jobs={jobs} tables={} rounds={rounds} linear_find={:.2} ms sorted_cursor={:.2} ms speedup={:.2}x",
                tables.len(),
                linear.as_secs_f64() * 1_000.0,
                sorted.as_secs_f64() * 1_000.0,
                linear.as_secs_f64() / sorted.as_secs_f64().max(1e-9),
            );
        }
    }
}

/// [`record`] on the host list `l`; whether a pass of ours ran. `order_of`: what the barriers
/// around the builds are for ([`scoped`]). `behind` (AMD cards alone): the list's holder and what
/// stands behind the call on it ([`join`]).
fn record_jobs(
    ready: &Ready,
    l: &HostList,
    mut jobs: Vec<Job>,
    rehydrate: bool,
    mut order_of: scoped::Order,
    behind: Option<(&Holder, RtEntry)>,
) -> bool {
    let _zone = cmac_tracy::zone!("ray tracing: host structure builds recorded");
    // (`CMAC_AMD_RT_JOIN_CALLS`: the barrier held at the end of the call before taken back before
    // anything uses the list, the cast below included, where this call may join it; recorded
    // again below where it does not after all, before anything else, [`join`].)
    let why = join::why_not(&jobs, rehydrate);
    let taken = behind.filter(|(_, e)| *e == RtEntry::Adjacent && why.is_none() && join_calls()).and_then(|(h, _)| h.rt_take());
    let Ok(l4) = l.list.cast::<ID3D12GraphicsCommandList4>() else {
        if taken.is_some() {
            // SAFETY: an open list (the cast cannot fail on one; recorded where it stood).
            unsafe { l.list.ResourceBarrier(&[uav_barrier()]) };
        }
        return false;
    };
    // (Records the taken barrier, as the next command would have, where the call does not join.)
    let give_back = |taken: &mut Option<join::Carry>| {
        if taken.take().is_some() {
            crate::barriers::tally::rt_tail_recorded();
            // (Counted as the holder counts the barriers it records, review of 2026-12-23.)
            if let Some((holder, _)) = behind {
                holder.barrier_call_legacy();
            }
            // SAFETY: an open list; nothing was recorded since the barrier was taken.
            unsafe { l4.ResourceBarrier(&[uav_barrier()]) };
        }
    };
    let mut taken = taken;
    place_transforms(l, &mut jobs);
    if jobs.is_empty() {
        give_back(&mut taken);
        return false;
    }
    // Decoded indices ([`decoded_indices`]) and positions (12 bytes a vertex): one buffer for
    // the call.
    // (What two geometries of the call share is unpacked once: [`reuse::plan`].)
    let indices = jobs.iter().flat_map(|j| {
        j.decodes.iter().map(|&(g, source, triangles, swap, ib_bytes)| {
            // SAFETY: a geometry of triangles, as only those have indices to unpack.
            let vertices = unsafe { j.geometries[g].Anonymous.Triangles.VertexCount };
            reuse::Key::Indices { source, triangles, swap, vertices, ib_bytes }
        })
    });
    let positions = jobs
        .iter()
        .flat_map(|j| j.positions.iter().map(|&(_, source, vertices, stride)| reuse::Key::Positions { source, vertices, stride }));
    let (decoded, places) = reuse::plan(indices.chain(positions));
    let mut places = places.into_iter();
    let mut passes = false;
    let mut written: Vec<ID3D12Resource> = Vec::new();
    if decoded > 0
        && let Some(out) = TransientUav::take(TransientKind::Decoded, decoded)
    {
        // (`CMAC_RT_TRANSIENT_POOL`: held by the list, back to the spares at its reset.)
        let out = out.hold(l);
        // SAFETY: a live buffer.
        let base = unsafe { out.GetGPUVirtualAddress() };
        if jobs.iter().any(|j| !j.decodes.is_empty()) {
            ready.decode.bind(l);
        }
        for job in &mut jobs {
            for &(g, (source, bias), triangles, swap, ib_bytes) in &job.decodes {
                let Some((at, first)) = places.next() else { continue };
                if !first {
                    job.geometries[g].Anonymous.Triangles.IndexBuffer = base + at;
                    continue;
                }
                // SAFETY: an open list, live buffers (the copy is held by the list).
                unsafe {
                    let vertex_count = job.geometries[g].Anonymous.Triangles.VertexCount;
                    let constants = [triangles, u32::from(swap), bias as u32, vertex_count, ib_bytes];
                    l.list.SetComputeRoot32BitConstants(0, 5, constants.as_ptr().cast(), 0);
                    l.list.SetComputeRootShaderResourceView(1, source);
                    l.list.SetComputeRootUnorderedAccessView(2, base + at);
                    l.list.Dispatch(triangles.div_ceil(2).div_ceil(64).max(1), 1, 1);
                    job.geometries[g].Anonymous.Triangles.IndexBuffer = base + at;
                }
                C[C_DECODED].fetch_add(1, Ordering::Relaxed);
            }
        }
        if jobs.iter().any(|j| !j.positions.is_empty()) {
            ready.positions.bind(l);
        }
        for job in &mut jobs {
            for &(g, (source, bias), vertices, stride) in &job.positions {
                let Some((at, first)) = places.next() else { continue };
                if !first {
                    job.geometries[g].Anonymous.Triangles.VertexBuffer.StartAddress = base + at;
                    continue;
                }
                // SAFETY: an open list, live buffers (the copy is held by the list).
                unsafe {
                    let constants = [vertices, stride, bias as u32, 0];
                    l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
                    l.list.SetComputeRootShaderResourceView(1, source);
                    l.list.SetComputeRootUnorderedAccessView(2, base + at);
                    l.list.Dispatch(vertices.div_ceil(64).max(1), 1, 1);
                    job.geometries[g].Anonymous.Triangles.VertexBuffer.StartAddress = base + at;
                }
                C[C_POSITIONS].fetch_add(1, Ordering::Relaxed);
                C[C_POSITION_VERTICES].fetch_add(u64::from(vertices), Ordering::Relaxed);
            }
        }
        passes = true;
        written.push(out);
    } else if decoded > 0 {
        // No buffer: the structures with packed indices or quantised positions get none.
        jobs.retain(|j| {
            if j.decodes.is_empty() && j.positions.is_empty() {
                return true;
            }
            map().as_mut().and_then(|m| gone(m, j.dest));
            false
        });
    }
    // Top levels: the instances with host addresses, and each instance's copy in the top
    // level's instance array. Entries stay in job-index order for the cursor below.
    type InstanceTable = (ID3D12Resource, Arc<Holds>, Arc<Vec<Arc<Range>>>);
    let mut tables: Vec<(usize, InstanceTable)> = Vec::new();
    // 2026-12-15: vodka v0.7.5, rt.rs InstanceBatch (GPL-3.0-or-later).
    // Remember live ranges to order the first dispatch and any subsequent alias.
    let scoped = crate::rev4::scoped_rt();
    let mut arrays = Vec::new();
    let mut concurrent = 0usize;
    for (k, job) in jobs.iter_mut().enumerate() {
        // (an empty top level has its array too: a list recorded while it was empty binds it, and
        // may run after a build with instances)
        if job.top {
            job.array = instance_array(job);
        }
        let Some((source, bias)) = job.instances else { continue };
        let Some(array) = job.array.clone() else {
            // No room for its instance array: the top level gets no host structure.
            continue;
        };
        let Some(out) = TransientUav::take(TransientKind::Instances, u64::from(job.count) * 64).map(|out| out.hold(l))
        else {
            continue;
        };
        let live = live();
        let (table, offsets, holds) = (&live.table, &live.offsets, live.holds.clone());
        let ranges = live.ranges.clone();
        // The table and the offsets: the snapshot's slice of the slab where it has one (the list
        // holds the slab, and with it its bytes of the slabs' budget, until it has run), else
        // copied into the list's scratch as before (vodka c446437, 2026-12-10; `LiveSlab`).
        let (table_gpu, offsets_gpu) = if let Some(gpu) = &live.gpu
            && let Some(slab) = &gpu.slab.resource
        {
            l.keep(slab);
            l.hold(Box::new(gpu.slab.clone()));
            (gpu.table_gpu, gpu.offsets_gpu)
        } else {
            let bytes = (table.len() as u64 * 8).max(16);
            let Some((table_gpu, data)) = l.scratch(bytes) else { continue };
            // SAFETY: `bytes` of upload memory the list holds; the table fits.
            unsafe { std::ptr::copy_nonoverlapping(table.as_ptr().cast::<u8>(), data, table.len() * 8) };
            let bytes = (offsets.len() as u64 * 4).max(16);
            let Some((offsets_gpu, data)) = l.scratch(bytes) else { continue };
            // SAFETY: `bytes` of upload memory the list holds; the offsets fit.
            unsafe { std::ptr::copy_nonoverlapping(offsets.as_ptr().cast::<u8>(), data, offsets.len() * 4) };
            (table_gpu, offsets_gpu)
        };
        // 2026-12-15: no intervening pipeline change. Dispatches use distinct outputs
        // and the shared counter is atomic. Keep the final pool and count barriers.
        let bind = !scoped || arrays.is_empty();
        let wait = !scoped || order_array(&mut arrays, array.at, array.len);
        if bind {
            ready.copies.instances.bind(l);
        }
        concurrent += usize::from(!wait);
        l.hold(Box::new(array.clone()));
        #[cfg(feature = "diagnostics")]
        count_instances(&job.described, table, offsets);
        let array_gpu = ready.copies.gpu + array.at;
        // SAFETY: an open list, live buffers.
        unsafe {
            // (the entries by their count: the vector is empty where the slab holds them, 2026-12-10)
            let constants = [job.count, live.entries, bias, 0];
            l.list.SetComputeRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            l.list.SetComputeRootShaderResourceView(1, source - u64::from(bias));
            l.list.SetComputeRootShaderResourceView(2, table_gpu);
            l.list.SetComputeRootShaderResourceView(3, offsets_gpu);
            l.list.SetComputeRootUnorderedAccessView(4, out.GetGPUVirtualAddress());
            l.list.SetComputeRootUnorderedAccessView(
                5,
                ready.counts_gpu + u64::from(cmac_shader::emit::sites::RT_COUNTS) * 4,
            );
            l.list.SetComputeRootUnorderedAccessView(6, array_gpu);
            // The array may be written again in place: after any dispatch on this list that
            // read it.
            if wait {
                l.list.ResourceBarrier(&[uav_barrier_for(&ready.copies._pool)]);
            }
            l.list.Dispatch(job.count.div_ceil(64), 1, 1);
        }
        l.keep(&ready.counts);
        POS[X_ARRAYS].fetch_add(1, Ordering::Relaxed);
        passes = true;
        tables.push((k, (out.clone(), holds, ranges)));
        written.push(out);
    }
    if !written.is_empty() {
        let mut barriers = Vec::with_capacity(written.len() + 2);
        barriers.push(uav_barrier_for(&ready.counts));
        barriers.push(uav_barrier_for(&ready.copies._pool));
        barriers.extend(written.iter().map(|w| {
            transition(w, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)
        }));
        // SAFETY: an open list, live buffers in unordered access.
        unsafe { l.list.ResourceBarrier(&barriers) };
        for w in &written {
            l.keep(w);
        }
    }
    // The builds.
    let mut descs = Vec::new();
    // Each build's scratch: the title's (a host address) or a range of the layer's buffer (an
    // offset in it, for a rehydrate).
    // Each built structure's scratch position (Ok(title_gpu) or Err(layer_offset)),
    // scratch byte size, and destination byte size, paired with `descs`.
    let mut scratch_at: Vec<(Result<u64, u64>, u64, u64)> = Vec::new();
    let mut scratch_len = 0u64;
    // The bottom levels' copies to write (job, range).
    let mut writes: Vec<(usize, Arc<Range>)> = Vec::new();
    // sc-gpu-15 (`CMAC_AMD_RT_SKIP_DEAD_POST` on an AMD card, not latched off): a bottom level's
    // dead slot is left out ([`post_skip::dead`]), and the buffer below is made at the first job
    // that still takes a slot, before the map's lock (none where every slot is dead). Off: false,
    // and the buffer is made here as always.
    use crate::amd_speed::twin_frame::post_skip;
    let skip = post_skip::on();
    // A qword of the call's post-build buffer for each structure built with ALLOW_COMPACTION
    // (one taken by a structure skipped below stays unused).
    let post_qwords = jobs.iter().filter(|j| j.flags & ALLOW_COMPACTION != 0).count() as u64;
    let mut post = if skip { None } else { (post_qwords > 0).then(|| post_build(post_qwords)).flatten() };
    // (sc-gpu-15: whether the buffer was made, or tried; always with the skip off.)
    let mut post_tried = !skip;
    // (sc-gpu-15: the call's slots left out.)
    let mut post_skipped_slots = 0u32;
    let mut slots = 0u32;
    // sc-gpu-15 (`CMAC_AMD_W0_COUNTERS` on an AMD card alone): the call's slots by kind.
    let w0 = crate::amd_speed::w0::on();
    // (sc-gpu-15: `Structure::of_compaction` is kept for the counter or the skip; off as before.)
    let track = w0 || skip;
    let mut post_slots = crate::amd_speed::twin_frame::PostSlots::default();
    // The top levels built (dest, buffer, address, span, holds): the heap slots that show them
    // ([`shown_built`]), once the builds are recorded.
    #[allow(clippy::type_complexity)]
    let mut tops: Vec<(u64, ID3D12Resource, u64, Option<Arc<Span>>, Option<Arc<Holds>>)> = Vec::new();
    {
        let mut table_cursor = 0;
        for (k, job) in jobs.iter_mut().enumerate() {
            let instances = next_indexed(&tables, &mut table_cursor, k);
            if job.top && job.count > 0 && job.array.is_none() {
                // No room for its instance array (counted).
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            if job.top && job.count > 0 && instances.is_none() {
                Refusal::NoCopy.count();
                map().as_mut().and_then(|m| gone(m, job.dest));
                continue;
            }
            // The structure mapped there now (its level, whether it takes updates, its size,
            // buffer and address, its range of a slab, and the flags + geometry signature it was
            // built with): the map is not locked over the host's calls below.
            let mapped = map_read().as_ref().and_then(|m| m.get(&job.dest)).map(|s| {
                (
                    s.top,
                    s.updatable,
                    s.size,
                    s.resource.clone(),
                    s.gpu,
                    s.lease.clone(),
                    s.build_flags,
                    s.geom_sig,
                    // (sc-gpu-15: of a compaction, read with the skip on alone; off false, unread.)
                    skip && s.of_compaction,
                )
            });
            // (sc-gpu-15, the skip on alone: the structure's `of_compaction` as read here.)
            let mapped_of_compaction = mapped.as_ref().is_some_and(|s| s.8);
            let mut flags = job.flags;
            let geom_sig = geom_signature(job.top, job.count, &job.geometries);
            let update = flags & 0x20 != 0;
            if update
                && !mapped
                    .as_ref()
                    .is_some_and(|s| update_compatible((s.0, s.1, s.6, s.7), job.top, flags, geom_sig))
            {
                C[C_UPDATE_WITHOUT].fetch_add(1, Ordering::Relaxed);
                flags &= !0x20;
            }
            // SAFETY: a live buffer.
            let instance_descs = instances.map_or(0, |t| unsafe { t.0.GetGPUVirtualAddress() });
            let inputs = host_inputs(job.top, flags, job.count, &job.geometries, instance_descs);
            let info = job.info;
            let updating = flags & 0x20 != 0;
            let compactable = flags & ALLOW_COMPACTION != 0;
            // (buffer, address, the structure's range of a slab) it is built into. One the
            // title allocated: at its destination, in its block ([`placed`]), the console's
            // structure the same bytes; an update is in place there. A rehydrate's (a prebuilt
            // structure, [`Lease`]): into the mapped one's range where that is one and large
            // enough (the console's rehydrate is in place too, at the same address), else into
            // a new range, and the mapped one's goes back when the new one replaces it.
            // 2026-12-17 (CMAC_RT_COMPACT_PREBUILT=1; vodka v0.7.7 `CopyAccess` writers, tag
            // 6a4f304): a build into a range of a slab is a writer of its name from here until
            // its record below (`writer` drops at the end of this iteration, after the map's
            // lock). While a prebuilt compaction copy of that name is in flight it is not
            // written in place: it takes a new range, so the copy's source is never rewritten
            // before the copy has run and its size cannot change under it. An update keeps its
            // place: it is only of an updatable structure, never a compaction's source. Off:
            // `writer` is None and placement is as before.
            let writer = if job.block.is_none() { PrebuiltWriter::enter(job.dest) } else { None };
            let in_place = updating || writer.as_ref().is_none_or(|w| w.in_place);
            let placed = match &job.block {
                Some(block) => Some((block.clone(), job.dest, None)),
                // (2026-12-11, vodka 79a6612: a range of a slab is reused when it holds the
                // build, or for an update, which writes in place; an oversized bottom level's
                // updates land here too, [`placed`].)
                None => match mapped.filter(|s| {
                    in_place
                        && s.0 == job.top
                        && s.5.as_ref().is_some_and(|l| updating || l.len >= info.ResultDataMaxSizeInBytes)
                }) {
                    Some(s) => {
                        C[C_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                        Some((s.3, s.4, s.5))
                    }
                    None => Lease::take(info.ResultDataMaxSizeInBytes, false)
                        .map(|l| (l.resource.clone(), l.gpu, Some(Arc::new(l)))),
                },
            };
            // sc-gpu-15 (the skip on alone): whether its slot is dead, from the map as read above
            // (`mapped`; checked again under the lock below); and the post-build buffer made at
            // the first job that still takes a slot, before the lock, at the size made eagerly
            // off. Only with `CMAC_BLAS_SLAB` on: a reader's clone is at the uncompacted size,
            // which may not fit the title's range, and only the slab takes it then ([`placed`]).
            // Off: `dead` false, the buffer made above.
            let post_asked = !job.posts.is_empty();
            let dead = skip
                && blas_slab()
                && post_skip::dead(true, updating, compactable, job.top, rehydrate, post_asked, mapped_of_compaction);
            if !post_tried && post_skip::takes_slot(compactable, dead) {
                post_tried = true;
                post = (post_qwords > 0).then(|| post_build(post_qwords)).flatten();
            }
            let mut m = map();
            let m = m.get_or_insert_with(BTreeMap::new);
            let Some((resource, gpu, lease)) = placed else {
                gone(m, job.dest);
                continue;
            };
            // (2026-12-11, vodka 79a6612: an update only into the structure it updates, at its
            // address: one replaced since the map was read is not updated in another's range.)
            if updating && !m.get(&job.dest).is_some_and(|s| s.gpu == gpu && s.top == job.top && s.updatable) {
                gone(m, job.dest);
                continue;
            }
            // In a reserved block the build writes only bytes its span was taken for at the call
            // ([`built`]): an update the structure there no longer takes is a full build here,
            // larger than the standing structure the span covers, and is refused as a structure
            // larger than its range.
            if let Some((_, spanned)) = &job.span {
                let full = info.ResultDataMaxSizeInBytes;
                let writes = if updating { m.get(&job.dest).map_or(full, |s| s.size) } else { full };
                if writes > *spanned {
                    C[C_LARGER].fetch_add(1, Ordering::Relaxed);
                    gone(m, job.dest);
                    continue;
                }
            }
            let need = if updating { info.UpdateScratchDataSizeInBytes } else { info.ScratchDataSizeInBytes };
            let scratch_pos = match &job.scratch {
                // (an update the layer makes a full build needs the full build's scratch, more
                // than the title gave it)
                Some((_, range, _)) if need > *range => {
                    C[C_SCRATCH_SHORT].fetch_add(1, Ordering::Relaxed);
                    gone(m, job.dest);
                    continue;
                }
                Some((at, _, _)) => Ok(*at),
                None => {
                    let offset = scratch_len;
                    scratch_len += need.max(1).next_multiple_of(256);
                    Err(offset)
                }
            };
            // (an update keeps the structure's size; else the build's. 2026-12-11, vodka 79a6612:
            // the structure's size, not its range of a slab's, which an update reuses whatever
            // its length.)
            let size = if updating {
                m.get(&job.dest).map_or(info.ResultDataMaxSizeInBytes, |s| s.size)
            } else {
                info.ResultDataMaxSizeInBytes
            };
            scratch_at.push((scratch_pos, need.max(1), size.max(1)));
            order_of.built(&resource);
            l.keep(&resource);
            let span = job.span.as_ref().map(|s| s.0.clone());
            keep_span(l, &span);
            // (a prebuilt structure's range: not handed out again before this list has run,
            // should its memory be taken back first)
            if let Some(lease) = &lease {
                l.hold(Box::new(lease.clone()));
            }
            let holds = instances.map(|t| t.1.clone());
            if let Some(h) = &holds {
                keep_holds(l, h);
            }
            let ranges = instances.map(|t| t.2.clone());
            if let Some(r) = &ranges {
                l.hold(Box::new(r.clone()));
            }
            // A bottom level's copy: in its own range again where its structure is built in
            // place (an update always is) and the range is large enough, else in a new one. A
            // top level built before keeps the range it was built with, so a structure built
            // in place whose copy moved is read through its old copy until the next top-level
            // build: positions of before, bounded by that copy's own counts.
            let range = if job.top {
                job.array.clone()
            } else {
                let (len, triangles) = copy_len(&job.geometries);
                let own = m
                    .get(&job.dest)
                    .filter(|s| s.gpu == gpu)
                    .and_then(|s| s.range.clone())
                    .filter(|r| r.len >= len);
                // (2026-12-22: no copy while the driver gives the triangles, `native`.)
                let range = if triangles == 0 || native::elide() {
                    None
                } else if let Some(own) = own {
                    POS[X_IN_PLACE].fetch_add(1, Ordering::Relaxed);
                    Some(own)
                } else {
                    allocate(len, triangles, false)
                };
                if let Some(r) = &range {
                    writes.push((k, r.clone()));
                }
                range
            };
            // Its compacted size's qword (none for a dead one, sc-gpu-15; off: `compactable`).
            let slot = post.as_ref().filter(|_| post_skip::takes_slot(compactable, dead)).map(|p| {
                slots += 1;
                (p.clone(), slots - 1)
            });
            let at = slot.as_ref().map(|s| s.1);
            if job.top {
                tops.push((job.dest, resource.clone(), gpu, span.clone(), holds.clone()));
            }
            // (an update keeps the full build's qword of the structure it updates, and its own
            // is its newest update's, [`Structure::compacted_size`])
            if updating && m.get(&job.dest).is_some_and(Structure::resized) {
                C[C_UPDATE_RESIZED].fetch_add(1, Ordering::Relaxed);
            }
            let (compacted, updated) =
                if updating { (m.get(&job.dest).and_then(|s| s.compacted.clone()), slot) } else { (slot, None) };
            // (sc-gpu-15: an update of a compaction's result stays one; a full build is not one.)
            // (Kept for the counter or the skip, `track`; off `w0` alone, as before.)
            let of_compaction = track && updating && m.get(&job.dest).is_some_and(|s| s.of_compaction);
            // (sc-gpu-15, the skip on: the job's counts, kind (1) as the lock shows it; a dead job
            // whose structure is no longer of a compaction is a recheck miss, and still gets no
            // slot and is not compactable, so any reader of it is caught at its copy.)
            if skip {
                let now = post_skip::kind1(updating, compactable, rehydrate, post_asked, of_compaction);
                post_skip::job(post_skip::tally(dead, job.top, now));
                post_skipped_slots += u32::from(dead);
            }
            // (A dead job's slot is still a kind (1) slot to the counter, the one it would take.)
            if w0 && (at.is_some() || dead) {
                post_slots.slot(updating, of_compaction, post_asked);
            }
            // A top level rebuilt over itself: what the build before held stays kept by the
            // lists that read it until this list's submission has finished ([`Prev`], AMD by
            // default; ported from larp-more-better v0.8.1, GPL-3.0).
            let prev = if job.top && prev_keep() {
                m.get(&job.dest).filter(|s| s.top && s.gpu == gpu).map(|s| {
                    let done = Arc::new(AtomicBool::new(false));
                    let flag = done.clone();
                    l.defer_host(move || crate::host::retire(PrevDone(flag.clone())));
                    Prev { holds: s.holds.clone(), span: s.span.clone(), done }
                })
            } else {
                None
            };
            put(
                m,
                job.dest,
                Structure {
                    resource,
                    gpu,
                    size,
                    lease,
                    span,
                    top: job.top,
                    updatable: flags & 0x1 != 0,
                    build_flags: flags & !0x20,
                    geom_sig,
                    holds,
                    prev,
                    range,
                    ranges,
                    // (sc-gpu-15: a dead one is not compacted, its slot being left out; off
                    // `compactable`.)
                    compactable: post_skip::takes_slot(compactable, dead),
                    // 2026-12-17. Only this call's own static rehydrate
                    // ranges are covered by the deferred PostLanded.
                    prebuilt_source: PrebuiltSource::build(rehydrate, job.top, flags),
                    compacted,
                    updated,
                    of_compaction,
                    post_skipped: dead,
                },
            );
            descs.push((
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                    DestAccelerationStructureData: gpu,
                    Inputs: inputs,
                    SourceAccelerationStructureData: if updating { gpu } else { 0 },
                    ScratchAccelerationStructureData: 0,
                },
                k,
                at,
            ));
            let counter = match (rehydrate, job.top, updating) {
                (true, ..) => C_REHYDRATES,
                (_, true, _) => C_TOPS,
                (_, _, true) => C_UPDATES,
                _ => C_BUILDS,
            };
            C[counter].fetch_add(1, Ordering::Relaxed);
            #[cfg(feature = "diagnostics")]
            if job.top {
                let described = Arc::new(std::mem::take(&mut job.described));
                with(&TOPS, |m| {
                    let builds = m.entry(job.dest).or_default();
                    builds.push_front(described);
                    builds.truncate(KEPT_BUILDS);
                });
            } else {
                let how = match (rehydrate, updating, job.flags & 0x20 != 0) {
                    (true, ..) => "rehydrated",
                    (_, true, _) => "updated",
                    (_, false, true) => "built (an update without a structure)",
                    _ => "built",
                };
                let geometries = job
                    .geometries
                    .iter()
                    .enumerate()
                    .map(|(g, d)| {
                        // SAFETY: triangle descriptions (`geometry` makes only those).
                        let t = unsafe { d.Anonymous.Triangles };
                        Geometry {
                            vertex_format: t.VertexFormat.0 as u32,
                            stride: t.VertexBuffer.StrideInBytes,
                            vertices: t.VertexCount,
                            index_format: t.IndexFormat.0 as u32,
                            indices: t.IndexCount,
                            transform: t.Transform3x4 != 0,
                            packed: job.decodes.iter().any(|x| x.0 == g),
                            quantised: job.positions.iter().any(|x| x.0 == g),
                            opaque: d.Flags.0 & 1 != 0,
                            source: job.sources[g],
                        }
                    })
                    .collect();
                with(&MADE, |m| m.insert(job.dest, Made { how: how.to_owned(), geometries }));
            }
        }
    }
    if skip {
        // (Left with no buffer: every slot dead, so none was tried; a failed `post_build`,
        // C_NO_MEMORY, is not one.)
        post_skip::call(post_skipped_slots, !post_tried);
    }
    if w0 {
        crate::amd_speed::twin_frame::rt_post_call(post_slots);
    }
    if descs.is_empty() {
        give_back(&mut taken);
        return passes;
    }
    // The layer's scratch, for a rehydrate call's builds.
    SCRATCH_MOST.fetch_max(scratch_len, Ordering::Relaxed);
    let scratch = if scratch_len == 0 {
        None
    } else {
        let Some(scratch) = TransientUav::take(TransientKind::Scratch, scratch_len).map(|scratch| scratch.hold(l)) else {
            // The structures stay mapped but unbuilt this time: they are taken out.
            let mut m = map();
            for (_, k, _) in &descs {
                m.as_mut().and_then(|m| gone(m, jobs[*k].dest));
            }
            drop(m);
            give_back(&mut taken);
            return passes;
        };
        Some(scratch)
    };
    // SAFETY: a live buffer.
    let base = scratch.as_ref().map_or(0, |s| unsafe { s.GetGPUVirtualAddress() });
    // One barrier for the builds and the copies of the positions: both read what shaders
    // wrote earlier on this list (skinned vertices), and a copy written again in place may
    // have been read by a dispatch before it.
    let pool = &ready.copies._pool;
    let mut before = order_of.barriers(&[scratch.as_ref(), (!writes.is_empty()).then_some(pool)]);
    if let Some(p) = &post {
        before.push(transition(&p.resource, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_UNORDERED_ACCESS));
    }
    // (Lane idle2-rtbar, AMD cards: whether the call may share its barriers with the call before
    // and the next, [`join`]. Nothing was recorded since the cast but what a pass above recorded,
    // which a call that may join has none of.)
    let mixed = jobs.iter().any(|j| j.top) && jobs.iter().any(|j| !j.top);
    let carry = behind.map(|_| join::carry(&descs, &scratch_at, base, &writes, &jobs));
    let own_why = behind.and(why).or_else(|| {
        behind?;
        join::own_why(scratch.is_some(), post.is_some(), join::one_global(&before))
    });
    let (mut joined, mut why_adjacent) = (false, None);
    if let (Some((holder, RtEntry::Adjacent)), Some(carry)) = (behind, &carry) {
        why_adjacent = own_why.or_else(|| {
            let fits = match &taken {
                Some(carried) => join::fits(carried, carry),
                None => join::fits(&holder.rt_carried(), carry),
            };
            (!fits).then_some(RtWhy::Overlap)
        });
        joined = taken.is_some() && why_adjacent.is_none();
    }
    // (`CMAC_CUT_DIAG`, a measurement for G-K8: an adjacent call kept apart by its decode alone,
    // and whether it would pass the rest of the join's checks; `crate::cutdiag`.)
    if crate::cutdiag::on() && why == Some(RtWhy::Decode) {
        let adjacent = match (behind, &carry) {
            (Some((holder, RtEntry::Adjacent)), Some(carry)) if join::decode_alone(&jobs, rehydrate) => Some(
                join::own_why(scratch.is_some(), post.is_some(), join::one_global(&before)).is_none()
                    && join::fits(&holder.rt_carried(), carry),
            ),
            _ => None,
        };
        crate::cutdiag::rt_decode(adjacent);
    }
    // (What the run wrote and read, this call's aside, for the counts and the holder: what was
    // taken back where it joins; with the switch off, where it could have, what the holder kept,
    // so the count looks at the whole run as the switch would. Review of 2026-12-23.)
    let would_join = matches!(behind, Some((_, RtEntry::Adjacent))) && why_adjacent.is_none();
    let run = match (behind, joined) {
        (_, true) => taken.take(),
        (Some((holder, _)), false) if would_join && !join_calls() => Some(holder.rt_carried()),
        _ => None,
    };
    if !joined {
        give_back(&mut taken);
    }
    // (The call holds the barrier after its builds for the next, `CMAC_AMD_RT_JOIN_CALLS`, where
    // the holder has room for what the run wrote and read; else it records it as always. Review
    // of 2026-12-23: the room is decided here, before the barrier is left out.)
    let hold = behind.is_some()
        && own_why.is_none()
        && join_calls()
        && carry.as_ref().is_some_and(|c| Holder::rt_room(run.as_ref(), c));
    // (Lane idle-barriers: the call's barrier calls and global barriers, counted in every build.)
    let (mut barrier_calls, mut globals) = (u64::from(!joined), u64::from(!joined && holds_global(&before)));
    if !joined {
        // (M-RT2 of the idle-2 plan: under the card's times the drain before the builds is a
        // stretch of its own, on AMD cards; the mark is no command, `cardzones::mark`.)
        if let Some((holder, _)) = behind {
            crate::cardzones::own(l, BARRIERS_MARK);
            holder.barrier_call_legacy();
        }
        // SAFETY: an open list; the post-build buffer is new, in the common state.
        unsafe { l4.ResourceBarrier(&before) };
    }
    l.note_rt_write();
    l.used_pipeline_static("[layer: host ray-tracing builds]");
    // The copies of the positions, from what the builds read.
    if !writes.is_empty() {
        write_copies(&ready.copies, l, &jobs, &writes);
        passes = true;
    }
    crate::cardzones::own(l, "layer: ray-tracing structure builds");
    // 2026-12-15: narrow only scratch-only conflicts on one proven resource.
    // Unknown or mixed scratch stays global. The pre/post barriers are unchanged.
    let common = if scoped && descs.len() > 1 {
        let identity = |k: usize| match &jobs[k].scratch {
            Some((_, _, resource)) => resource.as_ref(),
            None => scratch.as_ref(),
        };
        identity(descs[0].1).filter(|r| descs.iter().all(|(_, k, _)| identity(*k) == Some(*r)))
    } else {
        None
    };
    let (mut barriers, mut local, mut scratch_only) = (0, 0, 0);
    let mut level = None;
    let after_global;
    // SAFETY: an open list; the structures, scratch and inputs live while the list holds
    // them; the geometry descriptions live through the calls.
    unsafe {
        // (the post-build buffer's GPU address: a live buffer)
        let post_gpu = post.as_ref().map_or(0, |p| p.resource.GetGPUVirtualAddress());
        // Track scratch and destination intervals written since the last UAV barrier in this
        // batch. When the title supplies overlapping scratch ranges (or two builds in one batch
        // target overlapping destinations), insert a UAV barrier so back-to-back AS builds do not
        // race on shared scratch or BVH memory. Disjoint builds emit zero extra barriers.
        let mut active_scratch: Vec<(u64, u64)> = Vec::new();
        let mut active_dest: Vec<(u64, u64)> = Vec::new();
        for ((desc, k, slot), &(at, need, dest_size)) in descs.iter_mut().zip(&scratch_at) {
            let s_addr = match at {
                Ok(title) => title,
                Err(offset) => base + offset,
            };
            let s_range = (s_addr, s_addr.saturating_add(need));
            let d_addr = desc.DestAccelerationStructureData;
            let d_range = (d_addr, d_addr.saturating_add(dest_size));
            // 2026-12-15: a level change can read a previous result even with no
            // byte overlap (vodka v0.7.5 BuildBatch). Keep standard mode untouched.
            let changed = scoped && level.replace(jobs[*k].top).is_some_and(|top| top != jobs[*k].top);
            let order = batch_order(&mut active_scratch, &mut active_dest, s_range, d_range, changed, common.is_some());
            if order != BuildOrder::Independent {
                barriers += 1;
                scratch_only += usize::from(order != BuildOrder::Global);
                if let Some(resource) = common.filter(|_| order == BuildOrder::Scratch) {
                    local += 1;
                    l4.ResourceBarrier(&[uav_barrier_for(resource)]);
                } else {
                    // (The title's scratch is among what the call uses.)
                    let between = order_of.barriers(&[scratch.as_ref()]);
                    globals += u64::from(holds_global(&between));
                    l4.ResourceBarrier(&between);
                }
            }
            desc.ScratchAccelerationStructureData = s_addr;
            let info = slot.map(|s| D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                DestBuffer: post_gpu + 8 * u64::from(s),
                InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
            });
            // (2026-12-22: a bottom level through NVAPI, `native`.)
            if !native::build(&ready.device, &l4, desc, info.as_ref()) {
                l4.BuildRaytracingAccelerationStructure(desc, info.as_ref().map(std::slice::from_ref));
            }
        }
        // (The builds are commands: the barrier after them is not back to back with the one
        // before, review of 2026-12-23.)
        if let Some((holder, _)) = behind {
            holder.commands_recorded();
        }
        let mut after = order_of.barriers(&[
            scratch.as_ref(),
            (!writes.is_empty() || !tables.is_empty()).then_some(pool),
            (!tables.is_empty()).then_some(&ready.counts),
        ]);
        after_global = holds_global(&after);
        // (R1, `CMAC_RT_BARRIER_FOLD` part b: the post-build buffer's transition goes into this
        // call, behind the global barrier, and `give_sizes` records no call of its own for it.)
        if let Some(p) = post.as_ref().filter(|_| fold::folds_post(fold::fold(), after_global)) {
            after.push(transition(&p.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE));
        }
        if !hold {
            if let Some((holder, _)) = behind {
                crate::cardzones::own(l, BARRIERS_MARK);
                holder.barrier_call_legacy();
            }
            l4.ResourceBarrier(&after);
        }
    }
    barrier_calls += barriers as u64 + u64::from(!hold);
    globals += u64::from(after_global && !hold);
    crate::rev4::builds(descs.len(), barriers, local, scratch_only, concurrent);
    for (dest, resource, gpu, span, holds) in &tops {
        shown_built(l, *dest, resource, *gpu, span, holds);
    }
    // (`CMAC_RT_BARRIER_FOLD`: the trailing barrier left out where it orders nothing, [`fold`].
    // Nothing is recorded between the barrier call above and `give_sizes`: `shown_built` and the
    // counts touch no list.)
    // (Held, `CMAC_AMD_RT_JOIN_CALLS`: the one held barrier stands for the trailing one too.)
    let folded = hold || fold::skips(fold::fold(), post.is_some(), after_global);
    let lead_folded = post.is_some() && fold::folds_post(fold::fold(), after_global);
    give_sizes(l, post.as_ref(), &jobs, &descs, !folded, !lead_folded);
    // (`give_sizes`: with a post-build buffer one call with the global barrier and the trailing
    // one, the first left out by part b; without, the trailing one alone, or none.)
    let (sizes_calls, sizes_globals) = match (&post, folded) {
        (Some(_), _) if lead_folded => (1, 1),
        (Some(_), _) => (2, 2),
        (None, false) => (1, 1),
        (None, true) => (0, 0),
    };
    crate::barriers::tally::rt_call(
        descs.len() as u64,
        barrier_calls + sizes_calls,
        globals + sizes_globals,
        u64::from(folded && !hold) + u64::from(lead_folded),
    );
    // 2026-12-17 (CMAC_RT_COMPACT_PREBUILT=1; vodka v0.7.7 producer claims released at
    // retirement, tag 6a4f304): a rehydrate call's compacted sizes are final, and its structures
    // compactable, only once this list's submission has finished. `retire` from a submission
    // step waits for this very submission (the step runs after it is counted started).
    if rehydrate
        && compact_prebuilt_on()
        && let Some(p) = &post
    {
        let p = p.clone();
        l.defer_host(move || crate::host::retire(PostLanded(p.clone())));
    }
    if let Some(scratch) = &scratch {
        l.keep(scratch);
    }
    // 2026-12-17 (CMAC_RT_COMPACT_PREBUILT=1; vodka v0.7.7 calls `compact_prebuilt` on a list
    // that builds a top level): finished compactions are mapped, then new ones recorded after
    // this call's builds, so the top levels built above name the full ranges they hold.
    if !rehydrate && compact_prebuilt_on() && jobs.iter().any(|j| j.top) {
        compact_prebuilt(l, &l4);
    }
    // (Lane idle2-rtbar, AMD cards: the call's builds are the list's last commands; the counts.)
    if let (Some((holder, entry)), Some(carry)) = (behind, carry) {
        crate::barriers::tally::rt_entry(entry, mixed, why_adjacent, joined);
        holder.rt_end(carry, run, hold);
    }
    drop(jobs);
    passes
}

/// The card's times' stretch of the barriers around a call's builds (M-RT2, AMD cards).
const BARRIERS_MARK: &str = "layer: ray-tracing build barriers";

/// D3D12's (and the title's build descriptions') `ALLOW_COMPACTION` build flag.
const ALLOW_COMPACTION: u32 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION.0 as u32;

/// A [`PostBuild`] of `qwords` qwords, zeroed; `None` (counted: no buffer) when it cannot be
/// made, and then the call's structures have no compacted size.
fn post_build(qwords: u64) -> Option<Arc<PostBuild>> {
    let (resource, data) = host()?.shared_scratch(crate::hostmem::Pool::RayTracing, qwords * 8).or_else(|| {
        C[C_NO_MEMORY].fetch_add(1, Ordering::Relaxed);
        None
    })?;
    crate::host::name(&resource, || "host ray tracing: compacted sizes".into());
    // SAFETY: the mapping of a buffer of that many bytes.
    unsafe { std::ptr::write_bytes(data, 0, qwords as usize * 8) };
    // 2026-12-17 (CMAC_RT_COMPACT_PREBUILT): not landed until [`PostLanded`] says so.
    Some(Arc::new(PostBuild { resource, data, landed: false.into() }))
}

/// After the builds of [`record_jobs`] on `l` (their post-build information
/// written into `post`, in unordered access), each title ask for a compacted size of a
/// structure built here is answered: the qword copied from `post` into the host copy of the
/// title's destination, declared written, so that the layer puts it back into title memory
/// after the submission, where the title reads it (`gbuf_readback_size_qword_then_alloc_q`,
/// two BVH frames later). As a title copy into that memory is (`list.rs` `copy_owned`): a
/// buffer object there leaves its class first; a destination whose copy is the GPU's own
/// memory, or that has no copy, is not answered (counted).
/// `trailing`: the global unordered access barrier at the end is recorded (left out by
/// `CMAC_RT_BARRIER_FOLD`, [`fold`], only where `post` is `None`: then nothing else is).
/// `lead`: the call of the post-build buffer's transition and a global barrier is recorded (left
/// out by its part b where the barrier call before already held both, [`fold::folds_post`]).
fn give_sizes(
    l: &HostList,
    post: Option<&Arc<PostBuild>>,
    jobs: &[Job],
    descs: &[(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, usize, Option<u32>)],
    trailing: bool,
    lead: bool,
) {
    if let Some(post) = post {
        if lead {
            // SAFETY: an open list; the buffer was written by this list's builds.
            unsafe {
                l.list.ResourceBarrier(&[
                    transition(&post.resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    uav_barrier(),
                ]);
            }
        }
        l.keep(&post.resource);
    }
    for (_, k, slot) in descs {
        let job = &jobs[*k];
        if job.posts.is_empty() {
            continue;
        }
        let (Some(post), Some(slot)) = (post, slot) else {
            // Built without ALLOW_COMPACTION, or the call's post-build buffer could not be
            // made.
            let why = if job.flags & ALLOW_COMPACTION == 0 { C_POST_UNFLAGGED } else { C_POST_NO_BUFFER };
            C[why].fetch_add(job.posts.len() as u64, Ordering::Relaxed);
            continue;
        };
        for &dest in &job.posts {
            // At a piece's address (`crate::pieces`): not memory; refused.
            if crate::pieces::holds(dest, 8) {
                crate::pieces::refused(crate::pieces::Refused::PostBuild, dest, 8);
                continue;
            }
            crate::bufobj::destination(dest as usize, 8);
            // The destination is a slot of the title's staging buffer, memory the GPU owns
            // (the write-combined heap): the size is stored there when the list has run, and
            // the slot remembers its answer for the title's own copy of it into the entry's
            // readback buffer ([`size_copied`]), which is what its CPU reads.
            if crate::regions::owned(dest as usize, 8) {
                let from = post.data as usize + 8 * *slot as usize;
                l.defer_write(dest as *mut u8, crate::queue::Written::Mapped(from), 8);
                SLOTS.lock().unwrap_or_else(|e| e.into_inner()).insert(dest, (post.clone(), from));
                continue;
            }
            let Some(copy) = crate::shadow::find(dest, 8).filter(|c| c.left(dest) >= 8 && !c.owned() && !c.uploaded())
            else {
                C[C_POST_NO_COPY].fetch_add(1, Ordering::Relaxed);
                continue;
            };
            copy.refresh(l, dest, 8, Ask::sized(Who::RtRange, 8));
            copy.gpu_writes(l, dest, 8);
            // SAFETY: an open list; both buffers live while the list holds them (the copy is
            // kept by its refresh).
            unsafe { l.list.CopyBufferRegion(&copy.buffer, copy.offset(dest), &post.resource, 8 * u64::from(*slot), 8) };
            // 2026-12-22. (As `copy_owned`: what was kept of the copy's bytes on the card is old.)
            l.copied_on_card();
            C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        }
    }
    if trailing || post.is_some() {
        // SAFETY: an open list.
        unsafe { l.list.ResourceBarrier(&[uav_barrier()]) };
    }
}

/// Whether a barrier call holds the global unordered access barrier (one that names no
/// resource; `CMAC_RT_BARRIER_FOLD`'s exact case and the black box's counts, lane
/// idle-barriers 2026-12-23).
fn holds_global(barriers: &[D3D12_RESOURCE_BARRIER]) -> bool {
    barriers.iter().any(|b| {
        // SAFETY: the union is read as an unordered access barrier only for one.
        b.Type == D3D12_RESOURCE_BARRIER_TYPE_UAV && unsafe { b.Anonymous.UAV.pResource.is_none() }
    })
}

/// Thread groups a pass of ours dispatches at most in x; its threads step by the threads
/// dispatched (D3D12's limit is 65535).
const MOST_GROUPS: u32 = 65535;

/// The instance counts the title asked top-level sizes for ([`prebuild`]): the host's size to
/// the largest count answered with it. The title sizes a top level's memory once, by a
/// prebuild of its capacity (`xmem_bvh_tlas_prebuild`), and builds any count up to that there.
static TOP_ASKS: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

fn top_asks() -> std::sync::MutexGuard<'static, BTreeMap<u64, u32>> {
    TOP_ASKS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The top levels' instance arrays by the structure's name, from its first build until the
/// title gives the memory at that name back ([`arrays_end`]). Taken with no other lock of this
/// module held but the pool's inside it.
static ARRAYS: Mutex<BTreeMap<u64, Arc<Range>>> = Mutex::new(BTreeMap::new());

fn arrays() -> std::sync::MutexGuard<'static, BTreeMap<u64, Arc<Range>>> {
    ARRAYS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title gives `len` bytes of structure memory at `at` back: the instance arrays of the
/// top levels named there go (a list or record that holds one keeps it until it is reset or
/// replaced).
fn arrays_end(at: u64, len: u64) {
    let ended: Vec<Arc<Range>> = {
        let mut a = arrays();
        let names: Vec<u64> = a.range(at..at + len.max(1)).map(|(&n, _)| n).collect();
        names.into_iter().filter_map(|n| a.remove(&n)).collect()
    };
    drop(ended);
}

/// The range of top-level `job`'s instance array: one for the structure's name, at one place
/// from its first build on. The structure is built in place at its name, so a list recorded
/// before a build and run after it traces the new structure: the array it bound when it was
/// recorded ([`structure`]) must be the one that build writes, in the same list order. So the
/// array is made for every count the title can build there: the largest count it asked a
/// top-level size for that fits the range it gave the structure ([`TOP_ASKS`]: its capacity),
/// and no less than this build's. A build of more instances than the array holds gets a new
/// one at another place (counted: must be 0; a list recorded before then reads the old one,
/// which is short of the new structure's instances). `None` when the pool has no room
/// (counted): the top level gets no host structure.
fn instance_array(job: &Job) -> Option<Arc<Range>> {
    let len = u64::from(job.count) * 4;
    if let Some(r) = arrays().get(&job.dest).filter(|r| r.len >= len) {
        return Some(r.clone());
    }
    // (the title's arena entries take a lock of its own: with none of ours held)
    let given = range_at(job.dest).map_or(0, |r| r.1);
    let most = top_asks().range(..=given).map(|(_, &count)| count).max().unwrap_or(0);
    let made = allocate(u64::from(most.max(job.count)) * 4, 0, true);
    match &made {
        Some(r) => {
            if arrays().insert(job.dest, r.clone()).is_some() {
                POS[X_ARRAYS_MOVED].fetch_add(1, Ordering::Relaxed);
            }
        }
        None => {
            map().as_mut().and_then(|m| gone(m, job.dest));
        }
    }
    made
}

/// Records [`TRIANGLES`] for each bottom level of `writes` (its job in `jobs`, its range):
/// one dispatch a geometry, from the geometry descriptions as the build takes them (the
/// decoded indices and positions in place of the console's formats).
fn write_copies(copies: &Copies, l: &HostList, jobs: &[Job], writes: &[(usize, Arc<Range>)]) {
    l.used_pipeline_static("[layer: position copies]");
    crate::cardzones::own(l, "layer: position copies for the builds");
    copies.triangles.bind(l);
    let align = |a: u64| (a & !15, (a & 15) as u32);
    for (k, range) in writes {
        let job = &jobs[*k];
        let geometries = job.geometries.len() as u32;
        let mut first = 0u32;
        for (g, d) in job.geometries.iter().enumerate() {
            let triangles = triangles_of(d);
            // SAFETY: triangle descriptions (`geometry` makes only those).
            let t = unsafe { d.Anonymous.Triangles };
            let index_size = match t.IndexFormat {
                DXGI_FORMAT_R16_UINT => 2,
                DXGI_FORMAT_R32_UINT => 4,
                _ => 0,
            };
            // (a view nothing reads, where a geometry has no such buffer: the vertices', or the
            // pool's)
            let any = if t.VertexBuffer.StartAddress != 0 { t.VertexBuffer.StartAddress } else { copies.gpu };
            let (vb, vbias) = align(any);
            let (ib, ibias) = align(if index_size != 0 && t.IndexBuffer != 0 { t.IndexBuffer } else { any });
            let (tf, tbias) = align(if t.Transform3x4 != 0 { t.Transform3x4 } else { any });
            let groups = triangles.div_ceil(64).clamp(1, MOST_GROUPS);
            let constants = [
                triangles,
                first,
                g as u32,
                geometries,
                t.VertexFormat.0 as u32,
                t.VertexBuffer.StrideInBytes as u32,
                t.VertexCount,
                vbias,
                index_size,
                ibias,
                u32::from(t.Transform3x4 != 0),
                tbias,
                groups * 64,
                0,
                0,
                0,
            ];
            // SAFETY: an open list; the inputs live while the list holds them (their copies, the
            // call's decode buffer), the pool as long as the process.
            unsafe {
                l.list.SetComputeRoot32BitConstants(0, constants.len() as u32, constants.as_ptr().cast(), 0);
                l.list.SetComputeRootShaderResourceView(1, vb);
                l.list.SetComputeRootShaderResourceView(2, ib);
                l.list.SetComputeRootShaderResourceView(3, tf);
                l.list.SetComputeRootUnorderedAccessView(4, copies.gpu + range.at);
                l.list.Dispatch(groups, 1, 1);
            }
            first += triangles;
        }
        l.hold(Box::new(range.clone()));
        POS[X_WRITTEN].fetch_add(1, Ordering::Relaxed);
        POS[X_TRIANGLES].fetch_add(u64::from(first), Ordering::Relaxed);
    }
}

/// Counts (diagnostics) the instances of a top-level build (`described`, as the call read them)
/// whose bottom level has a copy, and those whose bottom level has a host structure without
/// one, by the instance pass's table of (title, host) pairs and the copies' offsets beside it;
/// and those that name no host structure at an address whose structure ended with its memory
/// ([`ENDED`]).
#[cfg(feature = "diagnostics")]
fn count_instances(described: &[[u32; 16]], table: &[u64], offsets: &[u32]) {
    let (mut with, mut without) = (0u64, 0u64);
    let mut unnamed: Vec<u64> = Vec::new();
    for d in described {
        let bottom = u64::from(d[14]) | u64::from(d[15]) << 32;
        if bottom == 0 {
            continue;
        }
        // (the table's title addresses are sorted, as the pass searches them)
        let (mut lo, mut hi) = (0, offsets.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if table[2 * mid] < bottom {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo < offsets.len() && table[2 * lo] == bottom {
            if offsets[lo] != NONE {
                with += 1;
            } else {
                without += 1;
            }
        } else {
            unnamed.push(bottom);
        }
    }
    POS[X_WITH].fetch_add(with, Ordering::Relaxed);
    POS[X_WITHOUT].fetch_add(without, Ordering::Relaxed);
    if !unnamed.is_empty() {
        let n = self::with(&ENDED, |e| unnamed.iter().filter(|a| e.contains_key(a)).count());
        C[C_NAMED_ENDED].fetch_add(n as u64, Ordering::Relaxed);
    }
}

#[inline]
fn ranges_overlap((a0, a1): (u64, u64), (b0, b1): (u64, u64)) -> bool {
    a0 < b1 && b0 < a1
}

// 2026-12-15: order an entire pool on first use or alias. A wait covers all
// previous arrays, so start a fresh interval with the current write.
fn order_array(live: &mut Vec<(u64, u64)>, at: u64, len: u64) -> bool {
    let range = (at, at.saturating_add(len));
    let wait = live.is_empty() || live.iter().any(|&old| ranges_overlap(old, range));
    if wait {
        live.clear();
    }
    live.push(range);
    wait
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BuildOrder { Independent, Global, Scratch, ScratchGlobal }

// 2026-12-15: scratch-only ordering must NOT retire earlier result hazards.
// The next build can still overwrite one of them after the narrower wait.
fn batch_order(
    active_scratch: &mut Vec<(u64, u64)>,
    active_dest: &mut Vec<(u64, u64)>,
    scratch: (u64, u64),
    dest: (u64, u64),
    level_change: bool,
    common_scratch: bool,
) -> BuildOrder {
    let order = if level_change || active_dest.iter().any(|&r| ranges_overlap(dest, r)) {
        BuildOrder::Global
    } else if active_scratch.iter().any(|&r| ranges_overlap(scratch, r)) {
        // 2026-12-15: bound retained destination history on repeatedly reused scratch.
        if common_scratch && active_dest.len() < 64 { BuildOrder::Scratch } else { BuildOrder::ScratchGlobal }
    } else {
        BuildOrder::Independent
    };
    if order != BuildOrder::Independent {
        active_scratch.clear();
        if order != BuildOrder::Scratch {
            active_dest.clear();
        }
    }
    active_scratch.push(scratch);
    active_dest.push(dest);
    order
}

/// Checks whether an existing structure `(top, updatable, build_flags, geom_sig)` can legally be
/// updated in place with `PERFORM_UPDATE` (`flags` and `geom_sig`).
///
/// D3D12 and Vulkan (`VK_BUILD_ACCELERATION_STRUCTURE_MODE_UPDATE_KHR`, including
/// `VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769`) require the non-update build
/// flags, level, geometry count/types/flags/formats/counts, transform presence, and primitive or
/// instance counts to match the original build.
#[inline]
fn update_compatible(existing: (bool, bool, u32, u64), top: bool, flags: u32, geom_sig: u64) -> bool {
    existing.0 == top && existing.1 && existing.2 == (flags & !0x20) && existing.3 == geom_sig
}

/// Stable signature of an RT structure's geometry/instance layout for validating in-place
/// `PERFORM_UPDATE` compatibility.
fn geom_signature(top: bool, count: u32, geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    top.hash(&mut h);
    count.hash(&mut h);
    if !top {
        geometries.len().hash(&mut h);
        for d in geometries {
            d.Type.0.hash(&mut h);
            d.Flags.0.hash(&mut h);
            if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES`.
                let t = unsafe { d.Anonymous.Triangles };
                t.VertexFormat.0.hash(&mut h);
                t.VertexCount.hash(&mut h);
                t.IndexFormat.0.hash(&mut h);
                t.IndexCount.hash(&mut h);
                (t.Transform3x4 != 0).hash(&mut h);
            } else if d.Type == D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS {
                // SAFETY: `d.Type` is `D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS`.
                let a = unsafe { d.Anonymous.AABBs };
                a.AABBCount.hash(&mut h);
            }
        }
    }
    h.finish()
}

fn uav_barrier() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: std::mem::ManuallyDrop::new(None) }),
        },
    }
}

fn uav_barrier_for(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                // SAFETY: borrowed pointer; barrier does not release it (same as host::transition).
                pResource: unsafe { std::mem::transmute_copy(resource) },
            }),
        },
    }
}

/// Deduplicated resources that need a UAV barrier ahead of
/// `CopyRaytracingAccelerationStructure` and its accompanying positions-pool
/// copy dispatch in [`copied`]: always `from`, `dest` when distinct from `from`
/// (ordering against prior reads/writes to a reused destination buffer on the
/// same list), and `pool` when the positions copy dispatch runs (RAW/WAR on
/// `ready.copies._pool`).
fn pre_copy_uav_targets<T: Copy + Eq>(from: T, dest: T, pool: Option<T>) -> ([T; 3], usize) {
    let mut out = [from; 3];
    let mut len = 1;
    if dest != from {
        out[len] = dest;
        len += 1;
    }
    if let Some(p) = pool
        && !out[..len].contains(&p)
    {
        out[len] = p;
        len += 1;
    }
    (out, len)
}

// ---- our passes ----

/// A compute pass of ours.
struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

impl Pass {
    fn bind(&self, l: &HostList) {
        // SAFETY: an open list; the objects live as long as the process.
        unsafe {
            l.list.SetComputeRootSignature(&self.root);
            l.list.SetPipelineState(&self.pso);
        }
    }
}

/// Root parameters: `constants` constants at b0, then root SRVs and UAVs from register 0 each.
struct RootShape {
    constants: u32,
    srvs: u32,
    uavs: u32,
}

const DECODE_ROOT: RootShape = RootShape { constants: 5, srvs: 1, uavs: 1 };
const POSITIONS_ROOT: RootShape = RootShape { constants: 4, srvs: 1, uavs: 1 };
/// [`INSTANCES`]: the copies' offsets beside the table (t2), the instance array (u2).
const INSTANCES_ROOT: RootShape = RootShape { constants: 4, srvs: 3, uavs: 3 };
const TRIANGLES_ROOT: RootShape = RootShape { constants: 16, srvs: 3, uavs: 1 };
const COPY_ROOT: RootShape = RootShape { constants: 4, srvs: 0, uavs: 1 };

/// One of our passes, `source` compiled for a root signature of `shape`.
fn pass(device: &ID3D12Device, what: &str, source: &str, shape: &RootShape) -> Option<Pass> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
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
    if compiled.is_err() {
        let text = errors.map(|e| {
            // SAFETY: the blob's own bytes.
            let b = unsafe { std::slice::from_raw_parts(e.GetBufferPointer().cast::<u8>(), e.GetBufferSize()) };
            String::from_utf8_lossy(b).into_owned()
        });
        tracing::warn!(what, errors = text.unwrap_or_default(), "host ray tracing: a pass of ours does not compile");
        return None;
    }
    let code = code?;
    let mut params = vec![crate::host::root_param_constants(0, shape.constants)];
    params.extend((0..shape.srvs).map(|r| crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, r)));
    params.extend((0..shape.uavs).map(|r| crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, r)));
    let root = crate::host::root_signature_from_params(device, &params).ok()?;
    // SAFETY: the blob's own bytes; the root signature outlives the call.
    let pso = unsafe {
        let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
            ..Default::default()
        })
    };
    match pso {
        Ok(pso) => Some(Pass { root, pso }),
        Err(e) => {
            tracing::warn!(what, error = %e, "host ray tracing: a pass of ours has no pipeline");
            None
        }
    }
}

/// What the geometries of one call share, unpacked once.
///
/// From Darner 153c8863 (GPL-3.0-or-later, `crates/darner-gpu/src/rt.rs` `decode_plan`), 2026-12-25. Ours: the
/// vertex count and the index buffer's bytes, which our pass reads too, are part of what must be equal.
mod reuse {
    use std::collections::HashMap;

    /// Everything a pass reads for one geometry: equal keys within one call have equal results.
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    pub(super) enum Key {
        Indices { source: (u64, u64), triangles: u32, swap: bool, vertices: u32, ib_bytes: u32 },
        Positions { source: (u64, u64), vertices: u32, stride: u32 },
    }

    impl Key {
        fn bytes(self) -> u64 {
            match self {
                Self::Indices { triangles, .. } => super::decoded_indices(triangles),
                Self::Positions { vertices, .. } => (u64::from(vertices) * 12).next_multiple_of(256),
            }
        }
    }

    /// The bytes of the call's buffer and, for each of `keys` in order, its place in it and whether it is
    /// the first there (the one to be unpacked).
    pub(super) fn plan(keys: impl Iterator<Item = Key>) -> (u64, Vec<(u64, bool)>) {
        let mut seen: HashMap<Key, u64> = HashMap::new();
        let mut bytes = 0;
        let places = keys
            .map(|key| {
                let mut first = false;
                let at = *seen.entry(key).or_insert_with(|| {
                    first = true;
                    let at = bytes;
                    bytes += key.bytes();
                    at
                });
                (at, first)
            })
            .collect();
        (bytes, places)
    }

    #[cfg(test)]
    mod tests {
        use super::{Key, plan};

        #[test]
        fn only_what_is_read_alike_in_one_call_shares_a_place() {
            let a = Key::Indices { source: (256, 0), triangles: 3, swap: false, vertices: 9, ib_bytes: 64 };
            let b = Key::Positions { source: (256, 0), vertices: 3, stride: 16 };
            let others = [
                Key::Indices { source: (256, 0), triangles: 3, swap: true, vertices: 9, ib_bytes: 64 },
                Key::Indices { source: (256, 1), triangles: 3, swap: false, vertices: 9, ib_bytes: 64 },
                Key::Indices { source: (256, 0), triangles: 3, swap: false, vertices: 8, ib_bytes: 64 },
                Key::Indices { source: (256, 0), triangles: 3, swap: false, vertices: 9, ib_bytes: 68 },
                Key::Positions { source: (256, 0), vertices: 3, stride: 12 },
                Key::Positions { source: (256, 0), vertices: 4, stride: 16 },
            ];
            let (bytes, places) = plan([a, b, a, b].into_iter().chain(others));
            assert_eq!(places[..4], [(0, true), (256, true), (0, false), (256, false)]);
            assert!(places[4..].iter().enumerate().all(|(i, p)| *p == (512 + 256 * i as u64, true)));
            assert_eq!(bytes, 8 * 256);
            assert_eq!(plan(std::iter::empty()), (0, Vec::new()));
        }
    }
}

/// The bytes [`DECODE`] writes for `triangles` triangles, on 256 bytes: 12 a pair.
fn decoded_indices(triangles: u32) -> u64 {
    (u64::from(triangles.div_ceil(2)) * 12).next_multiple_of(256)
}

/// The console's packed index buffer (DXGI format 53) as 16-bit
/// indices (R16_UINT, what the title's prebuilds are told; an index is one of the buffer's
/// 16-bit values), in triangle order, one pair of triangles a thread: the pair's six indices are
/// three whole dwords at 12 bytes a pair, so no two threads write one dword (a store to a
/// `RWByteAddressBuffer` is of dwords). The last pair of an odd count has a second triangle of
/// 0 0 0, past the build's index count. At `bias` bytes into t0: a 12-byte header (dword 0 bits
/// 16:0 the block records, dword 1 the triangle dwords), the 16-byte block records, a dword per
/// triangle (corners in bits 6:0, 13:7, 20:14, block in 31:21), then the 16-bit indices; a
/// block's base in indices is its record's dword 0 bit 14 << 16 | dword 1 bits 15:0. A triangle
/// past the triangle dwords is 0 0 0. `swap`: corners 0 and 2 change places (the geometry's
/// stride bit 15).
const DECODE: &str = r"
cbuffer C : register(b0) { uint triangles; uint swap; uint bias; uint vertex_count; uint ib_bytes; };
ByteAddressBuffer ib : register(t0);
RWByteAddressBuffer outb : register(u0);
uint u16at(uint o) {
    uint a = bias + o;
    uint w = ib.Load(a & ~3u);
    return (w >> ((a & 2u) * 8u)) & 0xFFFFu;
}
uint3 corners(uint t, uint first, uint words, uint blocks, uint at) {
    if (t >= triangles || t >= words) return uint3(0u, 0u, 0u);
    uint tri = ib.Load(bias + first + 4u * t);
    uint id = tri >> 21;
    if (id >= blocks) return uint3(0u, 0u, 0u);
    uint2 rec = ib.Load2(bias + 12u + 16u * id);
    uint base = (((rec.x >> 14) & 1u) << 16) | (rec.y & 0xFFFFu);
    uint c0 = tri & 0x7Fu;
    uint c1 = (tri >> 7) & 0x7Fu;
    uint c2 = (tri >> 14) & 0x7Fu;
    if (swap != 0u) { uint c = c0; c0 = c2; c2 = c; }
    uint max_c = max(c0, max(c1, c2));
    uint max_off = 2u * (base + max_c);
    uint stream_bytes = ib_bytes - at;
    if (stream_bytes < 4u || (max_off & ~3u) > stream_bytes - 4u) return uint3(0u, 0u, 0u);
    uint3 v = uint3(u16at(at + 2u * (base + c0)), u16at(at + 2u * (base + c1)), u16at(at + 2u * (base + c2)));
    if (v.x >= vertex_count || v.y >= vertex_count || v.z >= vertex_count) {
        return uint3(0u, 0u, 0u);
    }
    return v;
}
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint p = id.x;
    if (2u * p >= triangles) return;
    uint blocks = ib.Load(bias) & 0x1FFFFu;
    uint words = ib.Load(bias + 4u);
    uint first = 12u + 16u * blocks;
    if (vertex_count == 0u || first > ib_bytes || words > ((ib_bytes - first) >> 2)) {
        outb.Store3(12u * p, uint3(0u, 0u, 0u));
        return;
    }
    uint at = first + 4u * words;
    uint3 a = corners(2u * p, first, words, blocks, at);
    uint3 b = corners(2u * p + 1u, first, words, blocks, at);
    outb.Store3(12u * p, uint3(a.x | (a.y << 16), a.z | (b.x << 16), b.y | (b.z << 16)));
}
";

/// Bytes of vertex format 16's header before the vertex buffer ([`POSITIONS`]).
const HEADER: u64 = 32;

/// [`POSITIONS`] on the CPU, for the report: one vertex (dwords `d0`, `d1`) with its geometry's
/// header (8 dwords).
#[cfg(feature = "diagnostics")]
fn quantised(header: &[u32; 8], d0: u32, d1: u32) -> [f64; 3] {
    let q = [d0 >> 8, ((d1 & 0xFFFF) << 8) | (d0 & 0xFF), d1 >> 16];
    let p: [f32; 3] = std::array::from_fn(|i| q[i] as f32 * f32::from_bits(header[4 + i]) + f32::from_bits(header[i]));
    let p = p.map(f64::from);
    match header[3] {
        0 => [p[2], p[1], p[0]],
        1 => [p[1], p[2], p[0]],
        _ => p,
    }
}

/// The console's vertex format 16, a quantised position of 8 bytes, as the console's builder
/// decodes it (`LeafRehydration` block 404), written as R32G32B32_FLOAT
/// for every vertex of a geometry, one vertex a thread. [`HEADER`] bytes before the vertex
/// buffer (at `bias` bytes into t0): the offset (3 floats) and a mode dword, then the scale (3
/// floats) at -16. A vertex is two dwords d0, d1 at the stride's step: a = d0 bits 31:8, b = d1
/// bits 15:0 << 8 | d0 bits 7:0, c = d1 bits 31:16, as unsigned integers;
/// p = (a, b, c) * scale + offset per component. The mode orders p's components as x, y, z:
/// 0 (p2, p1, p0), 1 (p1, p2, p0), any other (p0, p1, p2).
const POSITIONS: &str = r"
cbuffer C : register(b0) { uint vertices; uint stride; uint bias; uint unused; };
ByteAddressBuffer vb : register(t0);
RWByteAddressBuffer outb : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    if (v >= vertices) return;
    uint4 head = vb.Load4(bias);
    float3 offset = asfloat(head.xyz);
    float3 scale = asfloat(vb.Load3(bias + 16u));
    uint2 d = vb.Load2(bias + 32u + stride * v);
    float3 q = float3(float(d.x >> 8), float(((d.y & 0xFFFFu) << 8) | (d.x & 0xFFu)), float(d.y >> 16));
    float3 p = q * scale + offset;
    float3 o = head.w == 0u ? p.zyx : (head.w == 1u ? p.yzx : p);
    uint3 u = asuint(o);
    uint3 m = u & 0x7FFFFFFFu;
    // Map NaN, +/-Inf, or |coord| > 1e10 (0x501502F9) to quiet NaN (DXR inactive triangle).
    if (m.x > 0x501502F9u || m.y > 0x501502F9u || m.z > 0x501502F9u) {
        u = uint3(0x7FC00000u, 0x7FC00000u, 0x7FC00000u);
    }
    outb.Store3(12u * v, u);
}
";

/// The title's instance descriptions (64 bytes, the bottom level's title address at +56) with
/// that address replaced by its host structure's, found in the table of (title, host) pairs
/// sorted by title address, and with the flags byte (+55) cut to the four D3D12 instance flags
/// (the title's `rt_instance_flags_to_d3d12` can set 0xC0 there, which is no D3D12 flag). An instance whose structure is not there gets mask 0 and no
/// structure (it stays in its place, so instance indices do not move), and is counted.
///
/// Beside the table, a dword an entry (t2), the pool
/// offset of the entry's copy or [`NONE`]; instance i's goes to dword i of the instance array
/// (u2), [`NONE`] for an instance that names no bottom level or one with no host structure.
const INSTANCES: &str = r"
cbuffer C : register(b0) { uint count; uint entries; uint bias; uint unused; };
ByteAddressBuffer src : register(t0);
ByteAddressBuffer table : register(t1);
RWByteAddressBuffer outb : register(u0);
RWByteAddressBuffer misses : register(u1);
ByteAddressBuffer copies : register(t2);
RWByteAddressBuffer arrayb : register(u2);
bool before(uint2 a, uint2 b) { return a.y < b.y || (a.y == b.y && a.x < b.x); }
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    if (i >= count) return;
    uint at = bias + 64u * i;
    uint4 d0 = src.Load4(at);
    uint4 d1 = src.Load4(at + 16u);
    uint4 d2 = src.Load4(at + 32u);
    uint4 d3 = src.Load4(at + 48u);
    // Of the flags byte only the four D3D12 instance flags: the title's can hold 0xC0.
    d3.y &= 0x0FFFFFFFu;
    uint2 blas = d3.zw;
    uint copy = 4294967295u;
    if (blas.x != 0u || blas.y != 0u) {
        uint lo = 0u;
        uint hi = entries;
        while (lo < hi) {
            uint mid = (lo + hi) / 2u;
            if (before(table.Load2(16u * mid), blas)) lo = mid + 1u; else hi = mid;
        }
        bool found = false;
        uint2 found_gpu = uint2(0u, 0u);
        if (lo < entries) {
            // (the entry's name and card address in one load: vodka c446437, 2026-12-10)
            uint4 entry = table.Load4(16u * lo);
            found = entry.x == blas.x && entry.y == blas.y;
            found_gpu = entry.zw;
        }
        if (found) {
            d3.zw = found_gpu;
            copy = copies.Load(4u * lo);
        } else {
            d3.x &= 0x00FFFFFFu;
            d3.zw = uint2(0u, 0u);
            uint was;
            misses.InterlockedAdd(0, 1u, was);
        }
    }
    outb.Store4(64u * i, d0);
    outb.Store4(64u * i + 16u, d1);
    outb.Store4(64u * i + 32u, d2);
    outb.Store4(64u * i + 48u, d3);
    arrayb.Store(4u * i, copy);
}
";

/// A bottom level's copy of its triangles' positions ([`Range`]), one geometry a dispatch,
/// from the inputs its build reads: vertices at `vbias` bytes into t0 (stride, count, the DXGI
/// format the build takes: the decoded format 16 is R32G32B32_FLOAT), indices at `ibias` into
/// t1 (2 or 4 bytes; 0: none, the vertices in threes), the Transform3x4 at `tbias` into t2
/// (when `transform`), into u0 from the range's start. A vertex is decoded as D3D12 reads it:
/// UNORM n / (2^b - 1), SNORM max(n / (2^(b-1) - 1), -1), a two-component format's z 0, a
/// fourth component not read. An index past the vertices reads the last vertex (a root view
/// has no bounds). Thread 0 writes the geometry's dword of the header (and the first
/// geometry's the count, the last's the total); the threads step by `threads`.
const TRIANGLES: &str = r"
cbuffer C : register(b0) {
    uint triangles; uint first; uint geometry; uint geometries;
    uint format; uint stride; uint vertices; uint vbias;
    uint index_size; uint ibias; uint transform; uint tbias;
    uint threads; uint unused0; uint unused1; uint unused2;
};
ByteAddressBuffer vb : register(t0);
ByteAddressBuffer ib : register(t1);
ByteAddressBuffer tf : register(t2);
RWByteAddressBuffer outb : register(u0);
uint byte_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 3u) * 8u)) & 0xFFu; }
uint half_at(uint a) { return (vb.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu; }
float unorm16(uint h) { return float(h) / 65535.0; }
float snorm16(uint h) { return max(float(asint(h << 16u) >> 16) / 32767.0, -1.0); }
float unorm8(uint b) { return float(b) / 255.0; }
float snorm8(uint b) { return max(float(asint(b << 24u) >> 24) / 127.0, -1.0); }
float3 vertex(uint v) {
    uint a = vbias + stride * min(v, vertices - 1u);
    if (format == 6u) return asfloat(vb.Load3(a));
    if (format == 10u) return f16tof32(uint3(half_at(a), half_at(a + 2u), half_at(a + 4u)));
    if (format == 34u) return float3(f16tof32(uint2(half_at(a), half_at(a + 2u))), 0.0);
    if (format == 13u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), snorm16(half_at(a + 4u)));
    if (format == 37u) return float3(snorm16(half_at(a)), snorm16(half_at(a + 2u)), 0.0);
    if (format == 11u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), unorm16(half_at(a + 4u)));
    if (format == 35u) return float3(unorm16(half_at(a)), unorm16(half_at(a + 2u)), 0.0);
    if (format == 24u) {
        uint w = vb.Load(a);
        return float3(float(w & 0x3FFu), float((w >> 10) & 0x3FFu), float((w >> 20) & 0x3FFu)) / 1023.0;
    }
    if (format == 28u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), unorm8(byte_at(a + 2u)));
    if (format == 31u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), snorm8(byte_at(a + 2u)));
    if (format == 49u) return float3(unorm8(byte_at(a)), unorm8(byte_at(a + 1u)), 0.0);
    if (format == 51u) return float3(snorm8(byte_at(a)), snorm8(byte_at(a + 1u)), 0.0);
    return float3(0.0, 0.0, 0.0);
}
uint index_of(uint k) {
    if (index_size == 0u) return k;
    if (index_size == 2u) {
        uint a = ibias + 2u * k;
        return (ib.Load(a & ~3u) >> ((a & 2u) * 8u)) & 0xFFFFu;
    }
    return ib.Load(ibias + 4u * k);
}
float3 placed(float3 p, float4 r0, float4 r1, float4 r2) {
    if (transform == 0u) return p;
    return float3(dot(r0.xyz, p) + r0.w, dot(r1.xyz, p) + r1.w, dot(r2.xyz, p) + r2.w);
}
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x == 0u) {
        if (geometry == 0u) outb.Store(0u, geometries);
        outb.Store(4u + 4u * geometry, first);
        if (geometry + 1u == geometries) outb.Store(8u + 4u * geometry, first + triangles);
    }
    float4 r0 = float4(0.0, 0.0, 0.0, 0.0);
    float4 r1 = float4(0.0, 0.0, 0.0, 0.0);
    float4 r2 = float4(0.0, 0.0, 0.0, 0.0);
    if (transform != 0u && id.x < triangles) {
        r0 = asfloat(tf.Load4(tbias));
        r1 = asfloat(tf.Load4(tbias + 16u));
        r2 = asfloat(tf.Load4(tbias + 32u));
    }
    uint area = 4u * (geometries + 2u);
    for (uint t = id.x; t < triangles; t += threads) {
        float3 p0 = placed(vertex(index_of(3u * t)), r0, r1, r2);
        float3 p1 = placed(vertex(index_of(3u * t + 1u)), r0, r1, r2);
        float3 p2 = placed(vertex(index_of(3u * t + 2u)), r0, r1, r2);
        uint at = area + 36u * (first + t);
        outb.Store3(at, asuint(p0));
        outb.Store3(at + 12u, asuint(p1));
        outb.Store3(at + 24u, asuint(p2));
    }
}
";

/// A range of the pool copied to another: `quads` 16-byte units from byte `source` to byte
/// `dest` of u0, the threads stepping by `threads`.
///
/// Uses `RWStructuredBuffer<uint>` (like `indirect.rs` and `host.rs`) instead of
/// `RWByteAddressBuffer::Load4`: Wine's builtin `d3dcompiler_47` (vkd3d-shader) does not
/// implement `Load4` on `RWByteAddressBuffer`, which otherwise fails compilation and disables
/// host ray tracing on Linux/Proton unless native Microsoft `d3dcompiler_47.dll` is installed.
const COPY: &str = r"
cbuffer C : register(b0) { uint source; uint dest; uint quads; uint threads; };
RWStructuredBuffer<uint> pool : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint s = source >> 2;
    uint d = dest >> 2;
    for (uint q = id.x; q < quads; q += threads) {
        uint off = 4u * q;
        pool[d + off]      = pool[s + off];
        pool[d + off + 1u] = pool[s + off + 1u];
        pool[d + off + 2u] = pool[s + off + 2u];
        pool[d + off + 3u] = pool[s + off + 3u];
    }
}
";

// ---- what the report says of the structures the committed hits' samples name ----

/// A bottom level's geometry as the host built it.
#[cfg(feature = "diagnostics")]
#[derive(Clone)]
struct Geometry {
    vertex_format: u32,
    stride: u64,
    vertices: u32,
    /// The host's (a packed buffer: R16 after the decode).
    index_format: u32,
    indices: u32,
    transform: bool,
    /// From the title's packed format 53, decoded.
    packed: bool,
    /// From the title's quantised vertex format 16, decoded.
    quantised: bool,
    opaque: bool,
    source: Source,
}

/// Where a geometry's triangles are in title memory, as its build named them: what the report
/// needs to read one triangle again.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Source {
    vertices_at: u64,
    indices_at: u64,
    /// 0: none.
    transform_at: u64,
    /// The low 15 bits, as the build masks it (bit 15 is `swap`).
    stride: u64,
    vertex_format: u32,
    /// The title's: 0 none, 57 R16, 42 R32, 53 packed.
    index_format: u32,
    /// Packed indices: corners 0 and 2 change places.
    swap: bool,
    vertices: u32,
    indices: u32,
}

/// How a bottom level's host structure was last made, and its geometries.
#[cfg(feature = "diagnostics")]
struct Made {
    how: String,
    geometries: Vec<Geometry>,
}

#[cfg(feature = "diagnostics")]
static MADE: Mutex<Option<HashMap<u64, Made>>> = Mutex::new(None);
/// Title addresses whose structure ended with its memory ([`released`]) and where none was
/// made since ([`put`]): an instance that names one ([`count_instances`]) is the title naming a
/// prebuilt structure after its resource's memory was taken back.
#[cfg(feature = "diagnostics")]
static ENDED: Mutex<Option<HashMap<u64, ()>>> = Mutex::new(None);
/// Top levels by title address: the instance descriptions as each of their last
/// [`KEPT_BUILDS`] builds read them, the last first. A top level is built every frame from
/// another instance list, so a sample's instance is looked for by its ID among these. The
/// samples are the first lanes after the report before cleared them, so their build is a
/// whole report interval back: about 65 frames in one run (a report every 5 s at 13 frames a
/// second), one build of a top level a frame.
#[cfg(feature = "diagnostics")]
static TOPS: Mutex<Option<HashMap<u64, std::collections::VecDeque<Arc<Vec<[u32; 16]>>>>>> = Mutex::new(None);
#[cfg(feature = "diagnostics")]
const KEPT_BUILDS: usize = 192;
/// The top level last bound to each (program, structure view).
#[cfg(feature = "diagnostics")]
static BOUND_TOPS: Mutex<Option<HashMap<(usize, u32), u64>>> = Mutex::new(None);

/// Opaque bits of rehydrated leaves, by [`leaf_flags`]:
/// structures read, their leaves, leaves whose opaque bit is set, leaves opaque whose geometry
/// is not, leaves not opaque whose geometry is, leaves naming a geometry past the call's,
/// structures not readable, structures whose leaf arrays lie in a buffer the card owns.
#[cfg(feature = "diagnostics")]
const L_STRUCTURES: usize = 0;
#[cfg(feature = "diagnostics")]
const L_LEAVES: usize = 1;
#[cfg(feature = "diagnostics")]
const L_OPAQUE: usize = 2;
#[cfg(feature = "diagnostics")]
const L_LEAF_ONLY: usize = 3;
#[cfg(feature = "diagnostics")]
const L_GEOMETRY_ONLY: usize = 4;
#[cfg(feature = "diagnostics")]
const L_NO_GEOMETRY: usize = 5;
#[cfg(feature = "diagnostics")]
const L_UNREADABLE: usize = 6;
#[cfg(feature = "diagnostics")]
const L_TAKEN: usize = 7;
/// [`L_STRUCTURES`].. since the last report (the report takes them) and since the start.
#[cfg(feature = "diagnostics")]
static LEAVES: [[AtomicU64; 8]; 2] = [const { [const { AtomicU64::new(0) }; 8] }; 2];
/// One line for each of the first [`MISMATCHED_KEPT`] structures with a leaf whose opaque bit
/// differs from its geometry's flag, and how many of them the report has said.
#[cfg(feature = "diagnostics")]
static MISMATCHED: Mutex<(Vec<String>, usize)> = Mutex::new((Vec::new(), 0));
#[cfg(feature = "diagnostics")]
const MISMATCHED_KEPT: usize = 8;
/// A leaf count above this is taken as a header misread.
#[cfg(feature = "diagnostics")]
const MOST_LEAVES: u32 = 1 << 22;

/// Counts the opaque bits of the leaves of the dehydrated source of the rehydrate description
/// at `desc` (the `i`th of its call; `cpu` the call's array of header CPU addresses, or 0)
/// against `job`'s geometries' flags as the host build takes them (`D3D12_RAYTRACING_GEOMETRY_
/// FLAG_OPAQUE`, [`geometry`]). The console's `LeafRehydration` stores each leaf's flags byte
/// as its node's flags, and its bit 0 is the node's opaque bit.
/// Where the DLL's Rehydrate takes them: the header at
/// `cpu[i]`, else at the source (desc +0x20); its +0xC the leaf count, its +0x34 the offset of
/// the leaf arrays from the source. Leaves in groups of 2048: group g's arrays at source +
/// [+0x34] + g * 0x20000, for n leaves: the geometry index (24 bits) of leaf l at 3l, its
/// flags byte at 3n + l. Read with [`peek`]'s reader: the report's reads, not the layer's.
#[cfg(feature = "diagnostics")]
fn leaf_flags(job: &Job, desc: u64, cpu: u64, i: u64) {
    let add = |k: usize, v: u64| {
        for c in &LEAVES {
            c[k].fetch_add(v, Ordering::Relaxed);
        }
    };
    let taken = |at: u64, len: usize| crate::regions::touches_taken(at as usize, len);
    let geometry_opaque: Vec<bool> = job.geometries.iter().map(|g| g.Flags.0 & 1 != 0).collect();
    let source = peek::<u64>(desc + 0x20).unwrap_or(0);
    let header = if cpu != 0 { peek::<u64>(cpu + 8 * i).unwrap_or(0) } else { source };
    if header != 0 && taken(header, 0x38) {
        add(L_TAKEN, 1);
        return;
    }
    let Some(h) = peek::<[u32; 14]>(header) else {
        add(L_UNREADABLE, 1);
        return;
    };
    let (leaves, base) = (h[3], h[13]);
    if source == 0 || leaves > MOST_LEAVES {
        add(L_UNREADABLE, 1);
        return;
    }
    let mut bytes = Vec::new();
    let (mut opaque, mut leaf_only, mut geometry_only, mut none) = (0u64, 0u64, 0u64, 0u64);
    for g in 0..leaves.div_ceil(2048) {
        let n = (leaves - g * 2048).min(2048) as usize;
        let at = source + u64::from(base) + u64::from(g) * 0x20000;
        if taken(at, 4 * n) {
            add(L_TAKEN, 1);
            return;
        }
        bytes.resize(4 * n, 0);
        if !crate::host::read_title(at as *const u8, &mut bytes) {
            add(L_UNREADABLE, 1);
            return;
        }
        for l in 0..n {
            let geometry = u32::from_le_bytes([bytes[3 * l], bytes[3 * l + 1], bytes[3 * l + 2], 0]);
            let leaf = bytes[3 * n + l] & 1 != 0;
            opaque += u64::from(leaf);
            match geometry_opaque.get(geometry as usize) {
                None => none += 1,
                Some(&g) if g != leaf => {
                    if leaf {
                        leaf_only += 1;
                    } else {
                        geometry_only += 1;
                    }
                }
                Some(_) => {}
            }
        }
    }
    add(L_STRUCTURES, 1);
    add(L_LEAVES, u64::from(leaves));
    add(L_OPAQUE, opaque);
    add(L_LEAF_ONLY, leaf_only);
    add(L_GEOMETRY_ONLY, geometry_only);
    add(L_NO_GEOMETRY, none);
    if leaf_only + geometry_only > 0 {
        let mut m = MISMATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if m.0.len() < MISMATCHED_KEPT {
            m.0.push(format!(
                "    structure {:#x}: {} geometries ({} opaque), {leaves} leaves ({opaque} opaque), {} differ from their \
                 geometry's flag: {leaf_only} leaf opaque and geometry not, {geometry_only} geometry opaque and leaf \
                 not; {none} name no geometry",
                job.dest,
                geometry_opaque.len(),
                geometry_opaque.iter().filter(|&&o| o).count(),
                leaf_only + geometry_only,
            ));
        }
    }
}

/// `f` on one of the maps above (taken after [`map`]'s lock where both are held).
#[cfg(feature = "diagnostics")]
fn with<K, V, R>(m: &Mutex<Option<HashMap<K, V>>>, f: impl FnOnce(&mut HashMap<K, V>) -> R) -> R {
    f(m.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new))
}

/// The samples of the committed hits of site `n` (ordinal, a site with a candidate body; `k`
/// its view's place in program `program`, `label` its name in the report) as report lines,
/// from the counts buffer's mapping `counts` (whose sample count it clears). Under each hit:
/// the instance it names, found by its ID among the kept top-level builds ([`find`]), and its
/// triangle checked against title memory ([`check`]); then what the layer knows of each
/// instance found.
#[cfg(feature = "diagnostics")]
fn samples(counts: *mut u32, program: usize, hash: u64, n: usize, k: usize, label: &str) -> Vec<String> {
    use cmac_shader::emit::sites::{SAMPLE_DWORDS, SAMPLE_SITES, SAMPLES_AT, SAMPLES_KEPT, SITE_SAMPLES};
    if n as u32 >= SAMPLE_SITES {
        return Vec::new();
    }
    let area = (SAMPLES_AT + n as u32 * SITE_SAMPLES) as usize;
    // SAFETY: the mapping holds COUNT_DWORDS dwords, the site's area among them.
    let dword = |i: usize| unsafe { counts.add(i).read_volatile() };
    let f = |w: u32| f32::from_bits(w);
    let bound = with(&BOUND_TOPS, |m| m.get(&(program, k as u32)).copied());
    let mut lines = Vec::new();
    // The instances found, with the geometry the sample names.
    let mut named: Vec<(Found, u32)> = Vec::new();
    let first = area + 1;
    let seen = dword(area);
    let records = seen.min(SAMPLES_KEPT) as usize;
    if seen > 0 {
        lines.push(format!("    {hash:016x} {label}, committed hit: {seen} lanes, the first {records}:"));
    }
    for r in 0..records {
        let w: Vec<u32> = (0..SAMPLE_DWORDS as usize).map(|i| dword(first + r * SAMPLE_DWORDS as usize + i)).collect();
        lines.push(format!(
            "      origin ({}, {}, {}) direction ({}, {}, {}) t min {} t max {}; query: t {} instance index {} ID {} \
             geometry {} primitive {} {} face",
            f(w[0]),
            f(w[1]),
            f(w[2]),
            f(w[3]),
            f(w[4]),
            f(w[5]),
            f(w[6]),
            f(w[7]),
            f(w[8]),
            w[9],
            w[10],
            w[11],
            w[12],
            if w[13] != 0 { "front" } else { "back" }
        ));
        let (index, id, geometry) = (w[9], w[10], w[11]);
        let Some(found) = find(bound, index, id) else {
            lines.push(format!("        instance index {index} ID {id}: no kept build of a top level has that ID at that index"));
            continue;
        };
        lines.push(format!("        instance index {index} ID {id}: {}; {}", found.at(), check(&found, &w)));
        if !named.iter().any(|(n, g)| n.top == found.top && n.back == found.back && n.index == index && *g == geometry) {
            named.push((found, geometry));
        }
    }
    // (a count of 0 again: the next lanes are kept)
    // SAFETY: as above.
    unsafe { counts.add(area).write_volatile(0) };
    if named.is_empty() {
        return lines;
    }
    lines.push(match bound {
        Some(top) => format!("      top level last bound to this view: {top:#x}"),
        None => "      (no top level bound to this site's view is known)".to_owned(),
    });
    for (found, geometry) in named {
        let d = found.d;
        let bottom = u64::from(d[14]) | u64::from(d[15]) << 32;
        let rows: Vec<String> = (0..3)
            .map(|r| format!("({}, {}, {}, {})", f(d[4 * r]), f(d[4 * r + 1]), f(d[4 * r + 2]), f(d[4 * r + 3])))
            .collect();
        lines.push(format!(
            "      instance {} ({}): transform {}; ID {} mask {:#x} contribution {} flags {:#x}; bottom level {bottom:#x}",
            found.index,
            found.at(),
            rows.join(" "),
            d[12] & 0xFF_FFFF,
            d[12] >> 24,
            d[13] & 0xFF_FFFF,
            d[13] >> 24,
        ));
        let Some(m) = with(&MADE, |m| m.get(&bottom).map(|m| (m.how.clone(), m.geometries.clone()))) else {
            lines.push("        bottom level: no host structure is known at that address".to_owned());
            continue;
        };
        let m = Made { how: m.0, geometries: m.1 };
        let g = match m.geometries.get(geometry as usize) {
            Some(g) => format!(
                "geometry {geometry}: vertex format {}{} stride {} vertices {}, index format {}{} indices {}, {}, {}; in \
                 title memory: vertices at {:#x}, indices at {:#x} (format {}{}), transform {}",
                g.vertex_format,
                if g.quantised { " (decoded from the quantised format 16)" } else { "" },
                g.stride,
                g.vertices,
                g.index_format,
                if g.packed { " (decoded from the packed format)" } else { "" },
                g.indices,
                if g.transform { "a Transform3x4" } else { "no transform" },
                if g.opaque { "opaque" } else { "not opaque" },
                g.source.vertices_at,
                g.source.indices_at,
                g.source.index_format,
                if g.source.swap { ", corners 0 and 2 swapped" } else { "" },
                if g.source.transform_at != 0 { format!("at {:#x}", g.source.transform_at) } else { "none".to_owned() },
            ),
            None => format!("geometry {geometry}: not among them"),
        };
        lines.push(format!("        bottom level: {}, {} geometries; {g}", m.how, m.geometries.len()));
    }
    lines
}

/// A sample's instance as a kept top-level build describes it.
#[cfg(feature = "diagnostics")]
struct Found {
    top: u64,
    /// Builds before the top level's last (0: the last).
    back: usize,
    /// Of the top level's kept builds, those with the sample's ID at that index.
    with_id: usize,
    /// Those all describe the instance alike, so which of them the sample saw does not matter.
    alike: bool,
    kept: usize,
    index: u32,
    /// The top level is the one last bound to the sample's view.
    bound: bool,
    /// The instance's description as that build read it.
    d: [u32; 16],
}

#[cfg(feature = "diagnostics")]
impl Found {
    /// Which build it is, for the report.
    fn at(&self) -> String {
        format!(
            "{} of top level {:#x}{} ({} of its {} kept builds have that ID there{})",
            if self.back == 0 { "the last build".to_owned() } else { format!("{} builds before the last", self.back) },
            self.top,
            if self.bound { "" } else { ", not the one last bound to this view" },
            self.with_id,
            self.kept,
            if self.with_id < 2 {
                ""
            } else if self.alike {
                ", all with the same description"
            } else {
                ", not all with the same description"
            },
        )
    }
}

/// The latest kept build with instance ID `id` at instance index `index`: among the builds of
/// the top level last bound to the view (`bound`) first, then among the other top levels'.
#[cfg(feature = "diagnostics")]
fn find(bound: Option<u64>, index: u32, id: u32) -> Option<Found> {
    with(&TOPS, |m| {
        let mut others: Vec<u64> = m.keys().copied().filter(|&t| Some(t) != bound).collect();
        others.sort_unstable();
        bound.into_iter().chain(others).find_map(|top| {
            let builds = m.get(&top)?;
            let at = |b: &Arc<Vec<[u32; 16]>>| b.get(index as usize).filter(|d| d[12] & 0xFF_FFFF == id).copied();
            let (back, d) = builds.iter().enumerate().find_map(|(i, b)| at(b).map(|d| (i, d)))?;
            Some(Found {
                top,
                back,
                // (Tidied for the code checker, 2026-12-07: same behaviour.)
                with_id: builds.iter().filter(|b| at(b).is_some()).count(),
                alike: builds.iter().filter_map(at).all(|other| other == d),
                kept: builds.len(),
                index,
                bound: Some(top) == bound,
                d,
            })
        })
    })
}

/// A query hit's triangle (sample record `w`) read from title memory, placed by its geometry's
/// Transform3x4 and by the found instance's transform, and the sample's ray intersected with
/// it on the CPU in double precision, beside the query's t and face. Title memory now is not
/// necessarily what the build read (a structure may have been rebuilt since, or its buffers
/// reused); the bottom level's geometries are those of its last build.
#[cfg(feature = "diagnostics")]
fn check(found: &Found, w: &[u32]) -> String {
    let f = |i: usize| f64::from(f32::from_bits(w[i]));
    let (geometry, primitive) = (w[11], w[12]);
    let bottom = u64::from(found.d[14]) | u64::from(found.d[15]) << 32;
    let source = with(&MADE, |m| m.get(&bottom).map(|m| m.geometries.get(geometry as usize).map(|g| g.source)));
    let source = match source {
        None => return format!("triangle: no host structure is known at the bottom level's address {bottom:#x}"),
        Some(None) => return format!("triangle: geometry {geometry} is not among the bottom level's"),
        Some(Some(s)) => s,
    };
    let (indices, v) = match triangle(&source, primitive) {
        Ok(t) => t,
        Err(e) => return format!("triangle (geometry {geometry} primitive {primitive}): {e}"),
    };
    let instance: [f64; 12] = std::array::from_fn(|i| f64::from(f32::from_bits(found.d[i])));
    let world = v.map(|p| apply(&instance, p));
    let (o, d, t_min, t_max) = ([f(0), f(1), f(2)], [f(3), f(4), f(5)], f(6), f(7));
    let cpu = match intersect(o, d, world) {
        None => "no intersection".to_owned(),
        Some((t, b1, b2, clockwise)) => {
            // D3D12 decides the face in object space: an instance transform that mirrors does
            // not turn it round; the instance flag TRIANGLE_FRONT_COUNTERCLOCKWISE (0x2) does.
            let front = clockwise ^ (det3(&instance) < 0.0) ^ (found.d[13] >> 24 & 2 != 0);
            format!(
                "t {t:.6}{} (barycentrics {b1:.4}, {b2:.4}) {} face",
                if t < t_min || t > t_max { ", outside t min..t max" } else { "" },
                if front { "front" } else { "back" }
            )
        }
    };
    let p = |p: [f64; 3]| format!("({:.4}, {:.4}, {:.4})", p[0], p[1], p[2]);
    format!(
        "triangle (geometry {geometry} primitive {primitive}, indices {} {} {}; world-space vertices from title memory \
         as it holds them now) {} {} {}; CPU: {cpu}; query: t {} {} face",
        indices[0],
        indices[1],
        indices[2],
        p(world[0]),
        p(world[1]),
        p(world[2]),
        f32::from_bits(w[8]),
        if w[13] != 0 { "front" } else { "back" },
    )
}

/// Reads a `T` of title memory for the report, with no count of a read inside a buffer the
/// card owns: the count is of the layer's reads, and this one is the report's.
#[cfg(feature = "diagnostics")]
fn peek<T: Copy + Default>(at: u64) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut v = T::default();
    // SAFETY: `v` is plain data of that many bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut((&raw mut v).cast::<u8>(), size_of::<T>()) };
    crate::host::read_title(at as *const u8, bytes).then_some(v)
}

/// Triangle `p` of a geometry from title memory: its three indices and its vertices in the
/// bottom level's space (the geometry's Transform3x4 applied), or what failed.
#[cfg(feature = "diagnostics")]
fn triangle(s: &Source, p: u32) -> Result<([u32; 3], [[f64; 3]; 3]), String> {
    let triangles = if s.index_format == 0 { s.vertices / 3 } else { s.indices / 3 };
    if p >= triangles {
        return Err(format!("primitive {p} is past the geometry's {triangles} triangles"));
    }
    let unreadable = |at: u64| format!("indices at {at:#x} not readable");
    let i: [u32; 3] = match s.index_format {
        0 => [3 * p, 3 * p + 1, 3 * p + 2],
        57 => {
            let at = s.indices_at + 6 * u64::from(p);
            peek::<[u16; 3]>(at).ok_or_else(|| unreadable(at))?.map(u32::from)
        }
        42 => {
            let at = s.indices_at + 12 * u64::from(p);
            peek::<[u32; 3]>(at).ok_or_else(|| unreadable(at))?
        }
        53 => packed(s, p)?,
        other => return Err(format!("index format {other} not decoded")),
    };
    if component(s.vertex_format).is_none() {
        return Err(format!("vertex format {} not decoded", s.vertex_format));
    }
    // Format 16: its header, before the vertices ([`POSITIONS`]).
    let header = if s.vertex_format == 16 {
        let at = s.vertices_at.saturating_sub(HEADER);
        Some(peek::<[u32; 8]>(at).ok_or_else(|| format!("the format 16 header at {at:#x} not readable"))?)
    } else {
        None
    };
    let mut v = [[0.0; 3]; 3];
    for (c, &x) in i.iter().enumerate() {
        if x >= s.vertices {
            return Err(format!("indices {i:?}: {x} is past the geometry's {} vertices", s.vertices));
        }
        let at = s.vertices_at + s.stride * u64::from(x);
        let mut b = [0u8; 12];
        if at == 0 || !crate::host::read_title(at as *const u8, &mut b[..vertex_bytes(s.vertex_format) as usize]) {
            return Err(format!("indices {i:?}: vertex {x} at {at:#x} not readable"));
        }
        v[c] = match &header {
            Some(h) => {
                let d = |k: usize| u32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]]);
                quantised(h, d(0), d(1))
            }
            None => position(s.vertex_format, &b)
                .ok_or_else(|| format!("vertex format {} not decoded", s.vertex_format))?,
        };
    }
    if s.transform_at != 0 {
        let t = peek::<[f32; 12]>(s.transform_at)
            .ok_or_else(|| format!("the Transform3x4 at {:#x} not readable", s.transform_at))?;
        let m = t.map(f64::from);
        v = v.map(|x| apply(&m, x));
    }
    Ok((i, v))
}

/// Triangle `p` of a packed index buffer (format 53) from title memory, decoded as [`DECODE`]
/// decodes it, with the corner swap.
#[cfg(feature = "diagnostics")]
fn packed(s: &Source, p: u32) -> Result<[u32; 3], String> {
    let ib = s.indices_at;
    let unreadable = |at: u64| format!("packed indices: {at:#x} not readable");
    let [head, words] = peek::<[u32; 2]>(ib).ok_or_else(|| unreadable(ib))?;
    if p >= words {
        return Err(format!(
            "primitive {p} is past the packed buffer's {words} triangle dwords (decoded as 0 0 0, an inactive triangle)"
        ));
    }
    let first = ib + 12 + 16 * u64::from(head & 0x1_FFFF);
    let tri_at = first + 4 * u64::from(p);
    let tri = peek::<u32>(tri_at).ok_or_else(|| unreadable(tri_at))?;
    let record_at = ib + 12 + 16 * u64::from(tri >> 21);
    let record = peek::<[u32; 2]>(record_at).ok_or_else(|| unreadable(record_at))?;
    let base = u64::from((((record[0] >> 14) & 1) << 16) | (record[1] & 0xFFFF));
    let at = first + 4 * u64::from(words);
    let mut c = [tri & 0x7F, (tri >> 7) & 0x7F, (tri >> 14) & 0x7F];
    if s.swap {
        c.swap(0, 2);
    }
    let mut i = [0u32; 3];
    for (k, corner) in c.into_iter().enumerate() {
        let a = at + 2 * (base + u64::from(corner));
        i[k] = u32::from(peek::<u16>(a).ok_or_else(|| unreadable(a))?);
    }
    Ok(i)
}

/// A vertex position of a format [`component`] takes but 16 ([`quantised`]), from its bytes: x,
/// y, z, with D3D12's third component 0 for a two-component format (a fourth is not read).
#[cfg(feature = "diagnostics")]
fn position(format: u32, b: &[u8; 12]) -> Option<[f64; 3]> {
    let u16at = |i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let float = |i: usize| f64::from(f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]));
    let float16 = |i: usize| half(u16at(i));
    let unorm16 = |i: usize| f64::from(u16at(i)) / 65535.0;
    let snorm16 = |i: usize| (f64::from(u16at(i) as i16) / 32767.0).max(-1.0);
    let unorm8 = |i: usize| f64::from(b[i]) / 255.0;
    let snorm8 = |i: usize| (f64::from(b[i] as i8) / 127.0).max(-1.0);
    let (n, c): (usize, &dyn Fn(usize) -> f64) = match format {
        6 => (3, &float),
        10 => (3, &float16),
        34 => (2, &float16),
        13 => (3, &snorm16),
        37 => (2, &snorm16),
        11 => (3, &unorm16),
        35 => (2, &unorm16),
        28 => (3, &unorm8),
        49 => (2, &unorm8),
        31 => (3, &snorm8),
        51 => (2, &snorm8),
        24 => {
            let w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            return Some([0, 10, 20].map(|s| f64::from((w >> s) & 0x3FF) / 1023.0));
        }
        _ => return None,
    };
    Some(std::array::from_fn(|i| if i < n { c(i) } else { 0.0 }))
}

/// An IEEE half.
#[cfg(feature = "diagnostics")]
fn half(h: u16) -> f64 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((h >> 10) & 0x1F);
    let mantissa = f64::from(h & 0x3FF);
    sign * match exponent {
        0 => mantissa * 2f64.powi(-24),
        31 if mantissa == 0.0 => f64::INFINITY,
        31 => f64::NAN,
        e => (1.0 + mantissa / 1024.0) * 2f64.powi(e - 15),
    }
}

/// A 3x4 row-major affine transform applied to `p`.
#[cfg(feature = "diagnostics")]
fn apply(m: &[f64; 12], p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| m[4 * r] * p[0] + m[4 * r + 1] * p[1] + m[4 * r + 2] * p[2] + m[4 * r + 3])
}

/// The determinant of a 3x4 transform's 3x3 part.
#[cfg(feature = "diagnostics")]
fn det3(m: &[f64; 12]) -> f64 {
    dot([m[0], m[1], m[2]], cross([m[4], m[5], m[6]], [m[8], m[9], m[10]]))
}

#[cfg(feature = "diagnostics")]
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[cfg(feature = "diagnostics")]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(feature = "diagnostics")]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The ray `o + t d` against triangle `v` (Moller-Trumbore): t, the barycentrics of vertices
/// 1 and 2, and whether the corners run clockwise seen along the ray (D3D12's front face, in
/// its left-handed space, before the instance's flags); `None` where the ray's line passes
/// outside the triangle or along its plane.
#[cfg(feature = "diagnostics")]
fn intersect(o: [f64; 3], d: [f64; 3], v: [[f64; 3]; 3]) -> Option<(f64, f64, f64, bool)> {
    let (e1, e2) = (sub(v[1], v[0]), sub(v[2], v[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det == 0.0 {
        return None;
    }
    let s = sub(o, v[0]);
    let b1 = dot(s, p) / det;
    let q = cross(s, e1);
    let b2 = dot(d, q) / det;
    if !(0.0..=1.0).contains(&b1) || b2 < 0.0 || b1 + b2 > 1.0 {
        return None;
    }
    // det = -d . (e1 x e2): positive when the corners run clockwise seen along d.
    Some((dot(e2, q) / det, b1, b2, det > 0.0))
}

// ---- the report ----

/// The positions' line of the report: the pool, the copies and arrays in
/// it, what was written, and what a replacement that reads positions counted
/// ([`POSITION_COUNTS_AT`], `delta` the counts buffer's dwords since the last report).
#[cfg(feature = "diagnostics")]
fn positions_report(frames: f64, delta: &[u32]) {
    let x: Vec<u64> = POS.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let per = |i: usize| x[i] as f64 / frames;
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let Some((size, used, most, copies, copy_bytes, triangles, arrays, array_bytes)) = ranges()
        .as_ref()
        .map(|p| (p.size, p.used, p.most, p.copies, p.copy_bytes, p.triangles, p.arrays, p.array_bytes))
    else {
        return;
    };
    let d = |i: u32| delta.get((POSITION_COUNTS_AT + i) as usize).copied().unwrap_or(0);
    let blocks: Vec<String> = ["site 1", "sites 2 and 5", "site 3", "sites 4 and 6"]
        .iter()
        .enumerate()
        .map(|(b, name)| {
            let b = 3 * b as u32;
            format!(
                "{name}: lanes {:.0}, with positions {:.0}, normals of length 0 {:.0}",
                f64::from(d(b)) / frames,
                f64::from(d(b + 1)) / frames,
                f64::from(d(b + 2)) / frames
            )
        })
        .collect();
    tracing::debug!(
        "  host ray tracing, vertex positions: pool {:.0} MB, {:.1} MB in use, at most {:.1} \
         MB; copies alive {copies} ({:.1} MB, {triangles} triangles), instance arrays alive {arrays} ({:.2} MB); per \
         frame: copies written {:.2} (in their own range again {:.2}) with {:.0} triangles, copies of a copy {:.2}, \
         copies refused (no room) {:.2}, instance arrays written {:.2}, arrays refused (no room: no host top level) \
         {:.2}, arrays made anew at another place for a top level that had one {:.2} (must be 0); instances whose bottom level has a copy {:.1}, whose bottom level has a host structure without one \
         {:.1}; read by replacements, lanes per frame: {}; at the facing test {:.0}, passing it {:.0}",
        mb(size),
        mb(used),
        mb(most),
        mb(copy_bytes),
        mb(array_bytes),
        per(X_WRITTEN),
        per(X_IN_PLACE),
        per(X_TRIANGLES),
        per(X_COPIED),
        per(X_REFUSED),
        per(X_ARRAYS),
        per(X_ARRAYS_REFUSED),
        per(X_ARRAYS_MOVED),
        per(X_WITH),
        per(X_WITHOUT),
        blocks.join("; "),
        f64::from(d(12)) / frames,
        f64::from(d(13)) / frames,
    );
}

/// Counter values at the last report: the sites' cells, instance misses.
#[cfg(feature = "diagnostics")]
static LAST: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The title's failed allocations of structure memory at the last report.
#[cfg(feature = "diagnostics")]
static FAILURES_SEEN: AtomicU64 = AtomicU64::new(0);

/// The report's lines (diagnostics): what the hooks built, refused and bound, and the counts
/// of the sites with a candidate body.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    let c: Vec<u64> = C.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let pc: Vec<Vec<u64>> = P.iter().map(|p| p.iter().map(|v| v.swap(0, Ordering::Relaxed)).collect()).collect();
    let declared = std::mem::take(&mut *DECLARED.lock().unwrap_or_else(|e| e.into_inner()));
    let per = |i: usize| c[i] as f64 / frames;
    let tier = TIER.load(Ordering::Relaxed);
    let Some(ready) = made() else {
        tracing::debug!(
            "  host ray tracing: not running (builder hooked {}, tier {}.{}); prebuilds answered by the console \
             library per frame {:.2}",
            crate::bvh::hooked(),
            tier / 10,
            tier % 10,
            per(C_PREBUILD_CONSOLE),
        );
        return;
    };
    let (alive, bytes, tops) = map_read().as_ref().map_or((0, 0, 0), |m| {
        (m.len(), m.values().map(|s| s.size).sum::<u64>(), m.values().filter(|s| s.top).count())
    });
    let refused: Vec<String> = Refusal::ALL
        .iter()
        .enumerate()
        .filter(|(i, _)| c[C_REFUSED + i] > 0)
        .map(|(i, r)| format!("{} {:.2}", r.name(), per(C_REFUSED + i)))
        .collect();
    // SAFETY: the counts buffer's mapping, COUNTS_DWORDS dwords; shaders add to it while it
    // is read (a count may be one behind).
    let now: Vec<u32> = unsafe {
        std::slice::from_raw_parts(ready.counts_data as *const u32, COUNTS_DWORDS as usize).to_vec()
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.len() != now.len() {
        *last = vec![0; now.len()];
    }
    let delta: Vec<u32> = now.iter().zip(last.iter()).map(|(n, l)| n.wrapping_sub(*l)).collect();
    *last = now;
    let misses = delta[cmac_shader::emit::sites::RT_COUNTS as usize];
    let leaves: Vec<u64> = LEAVES[0].iter().map(|v| v.swap(0, Ordering::Relaxed)).collect();
    let all: Vec<u64> = LEAVES[1].iter().map(|v| v.load(Ordering::Relaxed)).collect();
    let lp = |k: usize| format!("{:.1} ({})", leaves[k] as f64 / frames, all[k]);
    tracing::debug!(
        "  host ray tracing (tier {}.{}), per frame: builds {:.2}, updates {:.2}, top-level builds \
         {:.2} (the table of the bottom levels made again {:.2} times), rehydrates {:.2}, copies {:.2}, rehydrates in the range of the structure they replace {:.2}, packed index buffers decoded {:.2}, quantised \
         (format 16) geometries decoded {:.2} with {:.0} vertices; updates without a structure (full builds) {:.2}, \
         copies without a source {:.2}; refused: {}; instances naming no host structure {:.1}; structures alive \
         {alive} ({tops} top levels), {:.1} MB; the layer's scratch (rehydrates) at most {:.1} MB a call; frees {:.2} of a structure, {:.2} \
         of other memory; no buffer {:.2}, not one of our lists {:.2}; rehydrated leaves' opaque bit against \
         their geometry's flag, per frame (since the start): structures read {}, leaves {}, opaque {}, differing \
         {} of which leaf opaque and geometry not {} and geometry opaque and leaf not {}, naming no geometry {}; \
         structures not read: unreadable {}, in a buffer the card owns {}",
        tier / 10,
        tier % 10,
        per(C_BUILDS),
        per(C_UPDATES),
        per(C_TOPS),
        TABLES.swap(0, Ordering::Relaxed) as f64 / frames,
        per(C_REHYDRATES),
        per(C_COPIES),
        per(C_IN_PLACE),
        per(C_DECODED),
        per(C_POSITIONS),
        per(C_POSITION_VERTICES),
        per(C_UPDATE_WITHOUT),
        per(C_COPY_WITHOUT),
        if refused.is_empty() { "none".to_owned() } else { refused.join(", ") },
        f64::from(misses) / frames,
        bytes as f64 / (1 << 20) as f64,
        SCRATCH_MOST.load(Ordering::Relaxed) as f64 / (1 << 20) as f64,
        per(C_FREED),
        per(C_FREED_OTHER),
        per(C_NO_MEMORY),
        per(C_NO_LIST),
        lp(L_STRUCTURES),
        lp(L_LEAVES),
        lp(L_OPAQUE),
        format!(
            "{:.1} ({})",
            (leaves[L_LEAF_ONLY] + leaves[L_GEOMETRY_ONLY]) as f64 / frames,
            all[L_LEAF_ONLY] + all[L_GEOMETRY_ONLY]
        ),
        lp(L_LEAF_ONLY),
        lp(L_GEOMETRY_ONLY),
        lp(L_NO_GEOMETRY),
        lp(L_UNREADABLE),
        lp(L_TAKEN),
    );
    {
        let (leases, leased, slabs, slab_bytes, own) = slab_counts();
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, prebuilt structures (rehydrated, ended with their memory): ranges held {leases} ({:.1} MB) \
             in {slabs} buffers of the layer's ({:.1} MB; of them {own} of one structure); per frame: buffers made \
             {:.2}, released {:.2}; structures ended with their memory {:.2} (of them in no such buffer {:.2}); \
             rehydrates at an address where a structure stands {:.2}; instances of top-level builds naming a \
             structure ended with its memory {:.2} (must be 0)",
            mb(leased),
            mb(slab_bytes),
            per(C_SLABS_MADE),
            per(C_SLABS_RELEASED),
            per(C_ENDED_WITH_MEMORY),
            per(C_ENDED_UNLEASED),
            per(C_REHYDRATE_OVER),
            per(C_NAMED_ENDED),
        );
    }
    {
        let t: [u64; 3] = std::array::from_fn(|i| TRANSFORM_CHECK[i].swap(0, Ordering::Relaxed));
        let check = format!(
            "checked at the list's submission: the same as at the call {:.1}, changed since the call {:.1} (must be \
             0), not readable {:.1}",
            t[T_SAME] as f64 / frames,
            t[T_CHANGED] as f64 / frames,
            t[T_UNREADABLE] as f64 / frames
        );
        tracing::debug!(
            "  host ray tracing, geometry transforms per frame: {:.1} put in the lists' upload memory as the title's \
             bytes at its build and rehydrate calls ({:.1} KB); {check}",
            per(C_TRANSFORMS),
            per(C_TRANSFORMS) * 48.0 / 1024.0,
        );
    }
    let [host_slots, empty_slots, retired, run, unready, dispatches, none_shown] = heap_counts();
    tracing::debug!(
        "  host ray tracing: structures in view-heap slots (since the start): slots showing a host top level \
         {host_slots}, the empty one {empty_slots}; made while the host side was not ready {unready}; remakes after \
         a build retired {retired}, run {run}; dispatches of programs that pick structures from the heap \
         {dispatches}, with no slot showing one {none_shown}"
    );
    {
        let mut unbuilt = std::mem::take(&mut *UNBUILT.lock().unwrap_or_else(|e| e.into_inner()));
        unbuilt.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let walks = {
            let text: Vec<String> = unbuilt.iter().map(|u| format!("{} {:.2}", u.0, u.1 as f64 / frames)).collect();
            if text.is_empty() { "none".to_owned() } else { text.join(", ") }
        };
        let mb = |i: usize| c[i] as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, the title's calls per frame: builds {:.2}, rehydrates {:.2}, copies {:.2}; \
             compaction copies {:.2} \
             ({:.2} MB compacted to {:.2} MB over these frames), compaction copies made as clones: source without \
             ALLOW_COMPACTION {:.2}, its compacted size not read back yet {:.2}; updates of a structure whose update \
             before left another compacted size than its build's {:.2} (taken to be 0); copies of another mode {:.2}; the \
             title's asks for a compacted size {:.2}, given (copied into its readback) {:.2}, not given: structure \
             without ALLOW_COMPACTION {:.2}, no post-build buffer {:.2}, destination with no copy the title reads \
             {:.2}, the rest (no host structure built) {:.2}; asks of another type {:.2}; dispatches of programs \
             that walk the console's structures, which nothing builds: {}",
            per(C_CALL_BUILDS),
            per(C_CALL_REHYDRATES),
            per(C_CALL_COPIES),
            per(C_COMPACTED),
            mb(C_COMPACTED_FROM),
            mb(C_COMPACTED_TO),
            per(C_COMPACT_UNFLAGGED),
            per(C_COMPACT_UNREAD),
            per(C_UPDATE_RESIZED),
            per(C_COPY_OTHER_MODE),
            per(C_POST_ASKED),
            per(C_POST_GIVEN),
            per(C_POST_UNFLAGGED),
            per(C_POST_NO_BUFFER),
            per(C_POST_NO_COPY),
            c[C_POST_ASKED]
                .saturating_sub(c[C_POST_GIVEN] + c[C_POST_UNFLAGGED] + c[C_POST_NO_BUFFER] + c[C_POST_NO_COPY])
                as f64
                / frames,
            per(C_POST_OTHER_TYPE),
            walks,
        );
    }
    {
        let zero: Vec<String> = Refusal::ALL
            .iter()
            .enumerate()
            .filter(|(i, _)| c[C_PREBUILD_ZERO + i] > 0)
            .map(|(i, r)| format!("{} {:.2}", r.name(), per(C_PREBUILD_ZERO + i)))
            .collect();
        tracing::debug!(
            "  host ray tracing, the title's prebuilds per frame: answered with the host's sizes, bottom levels \
             {:.2}, top levels {:.2}; answered 0 (the title allocates and builds nothing): {}; by the console \
             library {:.2}; with a stream description {:.2}",
            per(C_PREBUILD_BOTTOM),
            per(C_PREBUILD_TOP),
            if zero.is_empty() { "none".to_owned() } else { zero.join(", ") },
            per(C_PREBUILD_CONSOLE),
            per(C_PREBUILD_STREAM),
        );
    }
    {
        let (arena, arena_bytes, other, other_bytes) = block_counts();
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        let failed = crate::bvh::alloc_failures();
        let failed_delta = failed.map(|n| n.saturating_sub(FAILURES_SEEN.swap(n, Ordering::Relaxed)));
        tracing::debug!(
            "  host ray tracing, the title's structure memory (host buffers named by their card address): blocks \
             alive, the arena's {arena} ({:.1} MB), the others' (top levels, cube, quad) {other} ({:.1} MB); per \
             frame: blocks made {:.2}, released {:.2}, made by the title's function for want of a buffer {:.2}; \
             builds and copies refused: the host's size larger than the range the title gave {:.2} (must be 0), at an \
             address in no range the title handed out {:.2}; frees of an address neither a range of the arena nor \
             a block {:.2}; structure buffers kept aside for meeting streamed memory's range {:.2}, met it when it \
             was reserved {} (must be 0); the title's failed allocations {}; builds refused for their scratch in \
             the title's buffer: none named {:.2}, not memory the card owns {:.2}, smaller than the host's need \
             {:.2}, a host address not on 256 bytes {:.2} (all must be 0)",
            mb(arena_bytes),
            mb(other_bytes),
            per(C_BLOCKS_MADE),
            per(C_BLOCKS_RELEASED),
            per(C_BLOCKS_TITLE),
            per(C_LARGER),
            per(C_UNPLACED),
            per(C_FREED_NEITHER),
            per(C_ASIDE),
            MET_AT_OPEN.load(Ordering::Relaxed),
            match (failed, failed_delta) {
                (Some(n), Some(d)) => format!("{:.2} per frame ({n} since the start)", d as f64 / frames),
                _ => "not known for this build".to_owned(),
            },
            per(C_SCRATCH_NONE),
            per(C_SCRATCH_NOT_OWNED),
            per(C_SCRATCH_SHORT),
            per(C_SCRATCH_UNALIGNED),
        );
    }
    for (class, what) in [(Class::Positions, "the positions' pool"), (Class::Structures, "blocks of the title's structure memory")] {
        let n = crate::sparse::counts(class);
        let mb = |b: u64| b as f64 / (1 << 20) as f64;
        tracing::debug!(
            "  host ray tracing, {what} as reserved buffers mapped where they are used (tiled resources tier {}): \
             reserved buffers alive {} ({:.1} MB reserved, {:.1} MB with memory, {} chunks mapped); per frame: \
             chunks mapped {:.2}, unmapped {:.2}; since the start: spans refused for want of heap memory {} (must \
             be 0), buffers made whole in place of reserved ones {}",
            n.tier,
            n.buffers,
            mb(n.reserved),
            mb(n.held),
            n.mapped,
            n.maps as f64 / frames,
            n.unmaps as f64 / frames,
            n.refused,
            n.whole,
        );
    }
    positions_report(frames, &delta);
    {
        let mut m = MISMATCHED.lock().unwrap_or_else(|e| e.into_inner());
        let said = m.1;
        if m.0.len() > said {
            tracing::debug!(
                "  host ray tracing, rehydrated structures whose leaves' opaque bit differs from their geometry's \
                 flag (the first {MISMATCHED_KEPT}):\n{}",
                m.0[said..].join("\n")
            );
            m.1 = m.0.len();
        }
    }
    // Per program: its bindings, then each site's agreement.
    let mut programs = Vec::new();
    let mut examples: Vec<String> = Vec::new();
    for (k, n) in pc.iter().enumerate() {
        let Some(hash) = cmac_shader::emit::sites::program_hash(k) else { break };
        let mut sites = Vec::new();
        for s in 0..cmac_shader::emit::sites::sites_listed() {
            let Some((h, site, of, entry)) = cmac_shader::emit::sites::counter_site(s) else { break };
            if h != hash {
                continue;
            }
            // Numbered from 1, as the design numbers them, with the entry offset.
            let label = format!("site {} of {of} (E {entry:#x})", site + 1);
            let cell = |i: usize| delta.get(4 * s + i).copied().unwrap_or(0);
            // (a site without a candidate body counts nothing)
            if !cmac_shader::emit::sites::has_body(s) {
                continue;
            }
            // The structure slot the site's view is bound at (`structure` keys by it).
            let view = cmac_shader::emit::sites::view_slot(s as u32).unwrap_or(0) as usize;
            // (lanes traced, candidates, commits, committed hits)
            let lanes = cell(0);
            if lanes == 0 {
                continue;
            }
            let per = |i: usize| f64::from(cell(i)) / f64::from(lanes);
            sites.push(format!(
                "{label} (candidate body): {lanes} lanes traced, {} candidates ({:.2} per lane), {} commits ({:.2} per lane), committed hits {:.2}%",
                cell(1),
                per(1),
                cell(2),
                per(2),
                100.0 * per(3)
            ));
            examples.extend(samples(ready.counts_data as *mut u32, k, hash, s, view, &label));
        }
        if n.iter().all(|&v| v == 0) && sites.is_empty() {
            continue;
        }
        let per = |i: usize| n[i] as f64 / frames;
        programs.push(format!(
            "{hash:016x}: structure views bound to a host top level {:.2}, to the empty one {:.2}, dispatches \
             dropped before the host side was ready {:.2}, bound with its walks {:.2}; sites with a candidate \
             body (lanes over these frames): {}",
            per(P_BOUND_HOST),
            per(P_BOUND_EMPTY),
            per(P_DROPPED),
            per(P_WALKS_BOUND),
            if sites.is_empty() { "none".to_owned() } else { sites.join("; ") }
        ));
    }
    for (hash, n) in &declared {
        let per = |i: usize| n[i] as f64 / frames;
        programs.push(format!(
            "{hash}: (a replacement with declared structure views) structure views bound to a host top level \
             {:.2}, to the empty one {:.2}, dispatches dropped before the host side was ready {:.2}",
            per(P_BOUND_HOST),
            per(P_BOUND_EMPTY),
            per(P_DROPPED),
        ));
    }
    tracing::debug!(
        "  host ray tracing, query programs per frame: {}",
        if programs.is_empty() { "none".to_owned() } else { programs.join(" | ") }
    );
    if !examples.is_empty() {
        tracing::debug!("  host ray tracing, committed hits' samples (lanes since the last report):\n{}", examples.join("\n"));
    }
}

#[cfg(test)]
mod pool_tests {
    use super::{POOL_MB, default_pool_mb};

    /// Half the pool on a card of 16 GB or less; the whole on bigger ones and where the card is
    /// not known.
    #[test]
    fn the_pool_is_half_on_a_16_gb_card() {
        const GIB: u64 = 1 << 30;
        assert_eq!(default_pool_mb(8 * GIB), POOL_MB / 2);
        assert_eq!(default_pool_mb(16 * GIB - (100 << 20)), POOL_MB / 2);
        assert_eq!(default_pool_mb(16 * GIB), POOL_MB / 2);
        assert_eq!(default_pool_mb(20 * GIB), POOL_MB);
        assert_eq!(default_pool_mb(24 * GIB), POOL_MB);
        assert_eq!(default_pool_mb(0), POOL_MB);
    }
}

/// `CMAC_EMPTY_TLAS_FALLBACK` (2026-12-11): MiniXS ccf6498's test (Androtim/MiniXS,
/// GPL-3.0-or-later), with the switch's words.
#[cfg(test)]
mod empty_tlas_fallback_tests {
    use super::{drops_unbuilt, empty_tlas_fallback_enabled_for, unbuilt_drops_for, unbuilt_line, yes_no};

    /// 2026-12-22 (RX 7900 XTX, RT on, hung on the first world frame): with ray tracing on, a
    /// program whose top level is not built yet is dropped on native Windows AMD and still runs
    /// over the empty top level on NVIDIA and under Wine; a title of 0 (or none) always binds
    /// the empty one; the switch overrides on every card.
    #[test]
    fn unbuilt_top_level_drops_on_native_amd_only() {
        let amd = unbuilt_drops_for(None, true, false);
        let nvidia = unbuilt_drops_for(None, false, false);
        let wine_amd = unbuilt_drops_for(None, true, true);
        assert!(amd && !nvidia && !wine_amd);
        assert!(drops_unbuilt(Some(0x1234_0000), amd));
        assert!(!drops_unbuilt(Some(0), amd));
        assert!(!drops_unbuilt(None, amd));
        assert!(!drops_unbuilt(Some(0x1234_0000), nvidia));
        assert!(!unbuilt_drops_for(Some(true), true, false));
        assert!(unbuilt_drops_for(Some(false), false, false));
        assert_eq!(unbuilt_line(&[("aa".into(), 3), ("bb".into(), 1)]), "aa=3,bb=1");
    }

    /// `CMAC_RT_PREV_KEEP`: AMD by default, NVIDIA unchanged; a rebuild's [`super::PrevDone`]
    /// ends the keep when it is dropped (its submission finished).
    #[test]
    fn previous_build_kept_on_amd_until_the_rebuild_is_done() {
        use super::{PrevDone, prev_keep_for};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        assert!(prev_keep_for(None, true));
        assert!(!prev_keep_for(None, false));
        assert!(prev_keep_for(Some(true), false));
        assert!(!prev_keep_for(Some(false), true));
        let done = Arc::new(AtomicBool::new(false));
        let retired = PrevDone(done.clone());
        assert!(!done.load(Ordering::Acquire));
        drop(retired);
        assert!(done.load(Ordering::Acquire));
    }

    #[test]
    fn empty_tlas_fallback_defaults_off_on_native_windows_amd_and_honors_override() {
        assert!(!empty_tlas_fallback_enabled_for(None, true, false));
        assert!(empty_tlas_fallback_enabled_for(None, true, true));
        assert!(empty_tlas_fallback_enabled_for(None, false, false));
        assert!(empty_tlas_fallback_enabled_for(None, false, true));
        assert!(empty_tlas_fallback_enabled_for(Some(true), true, false));
        assert!(!empty_tlas_fallback_enabled_for(Some(false), false, false));
    }

    #[test]
    fn the_switch_reads_yes_and_no_words_only() {
        assert_eq!(yes_no(None), None);
        assert_eq!(yes_no(Some(" On ")), Some(true));
        assert_eq!(yes_no(Some("1")), Some(true));
        assert_eq!(yes_no(Some("no")), Some(false));
        assert_eq!(yes_no(Some("0")), Some(false));
        assert_eq!(yes_no(Some("maybe")), None);
        assert_eq!(yes_no(Some("")), None);
    }
}

#[cfg(test)]
mod meshlet_bounds_tests {
    #[test]
    fn decode_and_positions_shaders_compile() {
        use super::{D3DCompile, DECODE, ID3DBlob, PCSTR, POSITIONS, s};

        for (name, src) in [("DECODE", DECODE), ("POSITIONS", POSITIONS)] {
            let mut code: Option<ID3DBlob> = None;
            let mut errors: Option<ID3DBlob> = None;
            // SAFETY: static source string and entry/target literals live for the call.
            let res = unsafe {
                D3DCompile(
                    src.as_ptr().cast(),
                    src.len(),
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
            assert!(res.is_ok(), "{name} shader failed to compile: {res:?}");
            let blob = code.expect("compiled DXBC blob");
            // SAFETY: valid COM blob returned by D3DCompile.
            assert!(unsafe { blob.GetBufferSize() } > 0);
        }
    }

    #[test]
    fn decode_and_positions_enforce_bounds_and_nan_sanitize_on_gpu() {
        use super::{DECODE, DECODE_ROOT, POSITIONS, POSITIONS_ROOT, Pass, pass};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

        let Some(host) = crate::host::host() else {
            eprintln!("skipped: no host GPU here");
            return;
        };
        let decode = pass(&host.device, "test decode", DECODE, &DECODE_ROOT)
            .expect("DECODE PSO");
        let positions = pass(&host.device, "test positions", POSITIONS, &POSITIONS_ROOT)
            .expect("POSITIONS PSO");

        let queue_desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        // SAFETY: standalone D3D12 objects created on the live host device for this test.
        let (queue, alloc, list, fence): (
            ID3D12CommandQueue,
            ID3D12CommandAllocator,
            ID3D12GraphicsCommandList,
            ID3D12Fence,
        ) = unsafe {
            let q = host.device.CreateCommandQueue(&queue_desc).unwrap();
            let a = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let l: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)
                .unwrap();
            l.Close().unwrap();
            let f = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (q, a, l, f)
        };

        let make_buf = |heap_type: D3D12_HEAP_TYPE,
                        size: u64,
                        flags: D3D12_RESOURCE_FLAGS,
                        state: D3D12_RESOURCE_STATES|
         -> ID3D12Resource {
            let heap = D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            };
            let mut out: Option<ID3D12Resource> = None;
            // SAFETY: valid buffer creation parameters.
            unsafe {
                host.device
                    .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out)
                    .unwrap();
            }
            out.unwrap()
        };

        let mut fence_val = 0u64;
        let mut run_pass = |p: &Pass, input: &[u8], constants: &[u32], out_len: usize| -> Vec<u8> {
            let in_size = input.len().max(256) as u64;
            let out_size = out_len.max(256) as u64;
            let upload = make_buf(
                D3D12_HEAP_TYPE_UPLOAD,
                in_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let poison = make_buf(
                D3D12_HEAP_TYPE_UPLOAD,
                out_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let output = make_buf(
                D3D12_HEAP_TYPE_DEFAULT,
                out_size,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let readback = make_buf(
                D3D12_HEAP_TYPE_READBACK,
                out_size,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            // SAFETY: mapped CPU pointers match buffer sizes; command list submitted and awaited before readback.
            unsafe {
                let mut ptr = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut ptr)).unwrap();
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, in_size as usize);
                std::ptr::copy_nonoverlapping(input.as_ptr(), ptr.cast::<u8>(), input.len());
                upload.Unmap(0, None);

                let mut pptr = std::ptr::null_mut();
                poison.Map(0, None, Some(&mut pptr)).unwrap();
                std::ptr::write_bytes(pptr.cast::<u8>(), 0xEE, out_size as usize);
                poison.Unmap(0, None);

                alloc.Reset().unwrap();
                list.Reset(&alloc, Some(&p.pso)).unwrap();
                list.CopyBufferRegion(&output, 0, &poison, 0, out_size);
                list.ResourceBarrier(&[crate::host::transition(
                    &output,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
                list.SetComputeRootSignature(&p.root);
                list.SetComputeRoot32BitConstants(
                    0,
                    constants.len() as u32,
                    constants.as_ptr().cast(),
                    0,
                );
                list.SetComputeRootShaderResourceView(1, upload.GetGPUVirtualAddress());
                list.SetComputeRootUnorderedAccessView(2, output.GetGPUVirtualAddress());
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[crate::host::transition(
                    &output,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                list.CopyBufferRegion(&readback, 0, &output, 0, out_size);
                list.Close().unwrap();

                let cmd: ID3D12CommandList = windows::core::Interface::cast(&list).unwrap();
                queue.ExecuteCommandLists(&[Some(cmd)]);
                fence_val += 1;
                queue.Signal(&fence, fence_val).unwrap();
                while fence.GetCompletedValue() < fence_val {
                    std::thread::yield_now();
                }

                let mut rptr = std::ptr::null_mut();
                readback.Map(0, None, Some(&mut rptr)).unwrap();
                let mut res = vec![0u8; out_len];
                std::ptr::copy_nonoverlapping(rptr.cast::<u8>(), res.as_mut_ptr(), out_len);
                readback.Unmap(0, None);
                res
            }
        };

        let run_decode = |run: &mut dyn FnMut(&Pass, &[u8], &[u32], usize) -> Vec<u8>,
                          ib: &[u8],
                          ib_bytes: u32,
                          bias: u32,
                          triangles: u32,
                          swap: bool,
                          vertex_count: u32|
         -> Vec<u16> {
            let bytes = run(
                &decode,
                ib,
                &[triangles, u32::from(swap), bias, vertex_count, ib_bytes],
                12,
            );
            bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect()
        };

        let pack_tri = |block: u32, c0: u32, c1: u32, c2: u32| -> u32 {
            (block << 21) | (c2 << 14) | (c1 << 7) | c0
        };
        let build_meshlet = |bias: usize,
                             blocks: u32,
                             words: u32,
                             base: u32,
                             tris: &[u32],
                             indices: &[u16]|
         -> (Vec<u8>, u32) {
            let mut buf = vec![0u8; bias];
            buf.extend_from_slice(&blocks.to_le_bytes());
            buf.extend_from_slice(&words.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            // 16-byte block record: dword0 bit14 = base>>16, dword1 low16 = base & 0xFFFF.
            let r0 = ((base >> 16) & 1) << 14;
            let r1 = base & 0xFFFF;
            buf.extend_from_slice(&r0.to_le_bytes());
            buf.extend_from_slice(&r1.to_le_bytes());
            buf.extend_from_slice(&0u64.to_le_bytes());
            for &t in tris {
                buf.extend_from_slice(&t.to_le_bytes());
            }
            for &idx in indices {
                buf.extend_from_slice(&idx.to_le_bytes());
            }
            // (2026-12-11, round 3 upstream sync: upstream #2004's test, with
            // `is_multiple_of` for clippy.)
            while !buf.len().is_multiple_of(4) {
                buf.push(0);
            }
            let ib_bytes = (buf.len() - bias) as u32;
            // Append non-zero sentinel indices past ib_bytes so an unchecked OOB read
            // would decode non-zero values rather than zeros.
            for sentinel in 1u16..=64 {
                buf.extend_from_slice(&sentinel.to_le_bytes());
            }
            (buf, ib_bytes)
        };

        // 1. Valid 2-triangle decode with bias=4, both unswapped and swapped.
        let tris = [pack_tri(0, 0, 1, 2), pack_tri(0, 1, 2, 3)];
        let (valid_buf, valid_len) = build_meshlet(4, 1, 2, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 50),
            vec![10, 20, 30, 20, 30, 40]
        );
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, true, 50),
            vec![30, 20, 10, 40, 30, 20]
        );

        // 2. Hostile header: blocks exceeds ib_bytes.
        let (hostile_blocks, hb_len) = build_meshlet(0, 1000, 2, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_blocks, hb_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 3. Hostile header: words = u32::MAX (overflows 4 * words without subtraction check).
        let (hostile_overflow, ho_len) =
            build_meshlet(0, 1, u32::MAX, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_overflow, ho_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 4. Hostile header: words fits u32 multiply but exceeds ib_bytes.
        let (hostile_words, hw_len) = build_meshlet(0, 1, 64, 0, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_words, hw_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 5. Hostile block base pointing past ib_bytes into trailing sentinel indices.
        let (hostile_base, base_len) = build_meshlet(0, 1, 2, 16, &tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &hostile_base, base_len, 0, 2, false, 50),
            vec![0; 6]
        );

        // 6. Hostile triangle referencing block id >= blocks.
        let bad_id_tris = [pack_tri(1, 0, 1, 2), pack_tri(0, 1, 2, 3)];
        let (bad_id_buf, bad_id_len) = build_meshlet(0, 1, 2, 0, &bad_id_tris, &[10, 20, 30, 40]);
        assert_eq!(
            run_decode(&mut run_pass, &bad_id_buf, bad_id_len, 0, 2, false, 50),
            vec![0, 0, 0, 20, 30, 40]
        );

        // 7. VertexCount guard: index 40 >= 35 turns tri 1 degenerate; vertex_count == 0 turns all degenerate.
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 35),
            vec![10, 20, 30, 0, 0, 0]
        );
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, valid_len, 4, 2, false, 0),
            vec![0; 6]
        );

        // 8. Truncated header (ib_bytes < 12).
        assert_eq!(
            run_decode(&mut run_pass, &valid_buf, 8, 4, 2, false, 50),
            vec![0; 6]
        );

        // 9. POSITIONS sanitization: finite passes through; NaN, Inf, and |coord| > 1e10 map to quiet NaN.
        let build_pos = |offset: [f32; 3], scale: [f32; 3]| -> Vec<u8> {
            let mut b = Vec::with_capacity(40);
            for f in offset {
                b.extend_from_slice(&f.to_le_bytes());
            }
            b.extend_from_slice(&2u32.to_le_bytes()); // mode 2: identity xyz
            for f in scale {
                b.extend_from_slice(&f.to_le_bytes());
            }
            b.extend_from_slice(&0u32.to_le_bytes());
            // Vertex 0: q = (1, 1, 1) -> d0 = (1<<8) | 1, d1 = 1<<16.
            b.extend_from_slice(&((1u32 << 8) | 1u32).to_le_bytes());
            b.extend_from_slice(&(1u32 << 16).to_le_bytes());
            b
        };
        let to_u32s = |bytes: Vec<u8>| -> Vec<u32> {
            bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };
        let ok_pos = to_u32s(run_pass(
            &positions,
            &build_pos([1.0, 2.0, 3.0], [0.5, 0.5, 0.5]),
            &[1, 8, 0, 0],
            12,
        ));
        assert_eq!(
            ok_pos,
            vec![1.5f32.to_bits(), 2.5f32.to_bits(), 3.5f32.to_bits()]
        );
        for bad_offset in [
            [f32::NAN, 0.0, 0.0],
            [0.0, f32::INFINITY, 0.0],
            [0.0, 0.0, -2.0e10],
        ] {
            let out = to_u32s(run_pass(
                &positions,
                &build_pos(bad_offset, [1.0, 1.0, 1.0]),
                &[1, 8, 0, 0],
                12,
            ));
            assert_eq!(out, vec![0x7FC0_0000; 3], "failed to sanitize {bad_offset:?}");
        }
    }
}

#[cfg(test)]
mod live_parts_tests {
    use super::live_parts;
    use super::{LIVE_SLAB_MAX_BYTES, LIVE_SLAB_MIN, LiveSlabPool, SlabReserve, live_table_layout};

    /// The live table's slab (vodka c446437, larpcity PR #1444 by eyyun; 2026-12-10): the pass
    /// reads an entry's name and card address in one load, and still compiles.
    #[test]
    fn instances_shader_uses_load4_and_compiles() {
        use super::{D3DCompile, ID3DBlob, INSTANCES, PCSTR, s};

        assert!(INSTANCES.contains("table.Load4(16u * lo)"));
        assert!(!INSTANCES.contains("table.Load2(16u * lo + 8u)"));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                INSTANCES.as_ptr().cast(),
                INSTANCES.len(),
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
        assert!(res.is_ok(), "INSTANCES shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    /// (PR #1444's test.) Both arrays start on 256 bytes, and an empty snapshot has room for
    /// its two root views.
    #[test]
    fn live_table_layout_aligns_both_regions_and_handles_empty() {
        let (off0, tot0) = live_table_layout(0, 0);
        assert_eq!(off0, 256);
        assert_eq!(tot0, 512);

        // 16 bottom levels -> 32 u64 words (256 bytes exact) + 16 u32 words (64 bytes).
        let (off16, tot16) = live_table_layout(32, 16);
        assert_eq!(off16, 256);
        assert_eq!(tot16, 512);

        // 17 bottom levels -> 34 u64 words (272 bytes -> aligned 512) + 17 u32 words (68 bytes).
        let (off17, tot17) = live_table_layout(34, 17);
        assert_eq!(off17, 512);
        assert_eq!(tot17, 768);
        assert_eq!(off17 % 256, 0);
        assert_eq!(tot17 % 256, 0);
        assert!(off17 >= 34 * 8);
        assert!(tot17 >= off17 + 17 * 4);
    }

    /// (PR #1444's test, af7b7b75.) The slabs alive never pass their bound, however many
    /// snapshots lists still hold; a snapshot past it gets none, and room comes back as slabs go.
    #[test]
    fn live_slab_pool_enforces_hard_byte_cap_under_held_generations() {
        struct FakeSlab {
            _reserve: SlabReserve,
        }

        let pool = LiveSlabPool::<FakeSlab>::new(LIVE_SLAB_MAX_BYTES);
        let mut held_in_flight = Vec::new();
        let mut allocs = 0usize;
        let mut fallbacks = 0usize;

        // 64 snapshots of 512 KiB each (4 slices a 2 MiB slab), every one held as if the card's
        // completions were backed up.
        let slice_bytes = 512u64 << 10;
        for _ in 0..64 {
            match pool.carve_or_alloc(slice_bytes, LIVE_SLAB_MIN, |_cap, reserve| {
                allocs += 1;
                Some(FakeSlab { _reserve: reserve })
            }) {
                Some((slab, _off)) => held_in_flight.push(slab),
                None => fallbacks += 1,
            }
            assert!(
                pool.budget.outstanding() <= LIVE_SLAB_MAX_BYTES,
                "outstanding {} exceeded cap {}",
                pool.budget.outstanding(),
                LIVE_SLAB_MAX_BYTES
            );
        }

        // Exactly 4 slabs (8 MiB, 16 slices) fit under the cap; the other 48 snapshots get none.
        assert_eq!(allocs, 4);
        assert_eq!(held_in_flight.len(), 16);
        assert_eq!(fallbacks, 48);
        assert_eq!(pool.budget.outstanding(), LIVE_SLAB_MAX_BYTES);

        // The oldest 2 slabs (first 8 slices) go as submissions complete: 4 MiB come back and a
        // new snapshot gets a slab again, under the cap.
        held_in_flight.drain(..8);
        assert_eq!(pool.budget.outstanding(), LIVE_SLAB_MAX_BYTES - 2 * LIVE_SLAB_MIN);
        let resumed = pool.carve_or_alloc(slice_bytes, LIVE_SLAB_MIN, |_cap, reserve| {
            allocs += 1;
            Some(FakeSlab { _reserve: reserve })
        });
        assert!(resumed.is_some());
        assert_eq!(allocs, 5);
        assert!(pool.budget.outstanding() <= LIVE_SLAB_MAX_BYTES);

        // With every snapshot and the slab being filled gone, nothing is outstanding.
        drop(resumed);
        held_in_flight.clear();
        *pool.cursor.lock().unwrap() = None;
        assert_eq!(pool.budget.outstanding(), 0);
    }

    #[test]
    fn live_parts_keeps_entry_arrays_aligned_and_filters_optional_holds() {
        let buffers = [1u8, 2, 3, 4];
        let leases = [10u8];
        let spans = [20u8];
        let ranges = [30u8, 40];
        let items = [
            (
                true,
                0x01,
                0x101,
                99,
                &buffers[0],
                Some(&leases[0]),
                Some(&spans[0]),
                Some(&ranges[0]),
            ),
            (false, 0x10, 0x110, 1, &buffers[1], None, None, None),
            (
                false,
                0x20,
                0x220,
                2,
                &buffers[2],
                Some(&leases[0]),
                None,
                Some(&ranges[0]),
            ),
            (
                false,
                0x30,
                0x330,
                3,
                &buffers[3],
                None,
                Some(&spans[0]),
                Some(&ranges[1]),
            ),
        ];
        let (table, offsets, buffers, leases, spans, ranges) = live_parts(items, 3, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220, 0x30, 0x330]);
        assert_eq!(offsets, [1, 2, 3]);
        assert_eq!(buffers, [2, 3, 4]);
        assert_eq!(leases, [10]);
        assert_eq!(spans, [20]);
        assert_eq!(ranges, [30, 40]);
    }

    #[test]
    fn live_parts_holds_shared_slab_once_without_dropping_ranges() {
        let slab = 7u8;
        let ranges = [10u8, 20];
        let items = [
            (false, 0x10, 0x110, 1, &slab, None::<&u8>, None::<&u8>, Some(&ranges[0])),
            (false, 0x20, 0x220, 2, &slab, None, None, Some(&ranges[1])),
        ];
        let (table, offsets, buffers, _, _, ranges) = live_parts(items, 2, |r| usize::from(*r));
        assert_eq!(table, [0x10, 0x110, 0x20, 0x220]);
        assert_eq!(offsets, [1, 2]);
        assert_eq!(buffers, [7]);
        assert_eq!(ranges, [10, 20]);
    }

    #[test]
    fn triangles_shader_hoists_transform_loads_and_compiles() {
        use super::{D3DCompile, ID3DBlob, PCSTR, TRIANGLES, s};

        let loop_pos = TRIANGLES.find("for (uint t = id.x;").expect("triangle loop present");
        let (before_loop, in_loop) = TRIANGLES.split_at(loop_pos);
        assert!(before_loop.contains("if (transform != 0u && id.x < triangles)"));
        assert_eq!(before_loop.matches("tf.Load4(").count(), 3);
        assert_eq!(in_loop.matches("tf.Load4(").count(), 0);

        // Compile the built-in cs_5_1 shader via D3DCompile to verify syntax and
        // register bindings without needing a GPU device.
        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                TRIANGLES.as_ptr().cast(),
                TRIANGLES.len(),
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
        assert!(res.is_ok(), "TRIANGLES shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    fn copy_shader_uses_structured_uav_and_compiles() {
        use super::{COPY, D3DCompile, ID3DBlob, PCSTR, s};

        assert!(COPY.contains("RWStructuredBuffer<uint>"));
        assert!(!COPY.contains("RWByteAddressBuffer"));
        assert!(!COPY.contains(".Load4("));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                COPY.as_ptr().cast(),
                COPY.len(),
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
        assert!(res.is_ok(), "COPY shader failed to compile: {res:?}");
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    fn scoped_waits_keep_all_unordered_results_and_fence_level_changes() {
        use super::{batch_order, order_array, BuildOrder::*};
        let (mut s, mut d) = (vec![], vec![]);
        assert_eq!(batch_order(&mut s, &mut d, (0, 4), (10, 20), false, true), Independent);
        assert_eq!(batch_order(&mut s, &mut d, (2, 5), (20, 30), false, true), Scratch);
        assert_eq!(batch_order(&mut s, &mut d, (5, 6), (11, 12), false, true), Global);
        assert_eq!(batch_order(&mut s, &mut d, (6, 7), (20, 30), true, true), Global);
        assert_eq!(batch_order(&mut s, &mut d, (6, 7), (30, 40), false, false), ScratchGlobal);
        let mut arrays = vec![];
        assert!(order_array(&mut arrays, 8, 8));
        assert!(!order_array(&mut arrays, 16, 8));
        assert!(order_array(&mut arrays, 12, 4));
        assert!(!order_array(&mut arrays, 16, 8));
    }

    // 2026-12-15: independent byte scoreboard, including repeated scratch use
    // followed by a much older result alias. Exercise both fallback and scoped paths.
    #[test]
    fn build_order_never_reuses_live_bytes_without_a_wait() {
        use super::{batch_order, BuildOrder::*};
        let mut seed = 41u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as usize
        };
        for scoped in [false, true] {
            let (mut s, mut d) = (Vec::new(), Vec::new());
            let (mut scratch, mut dest) = ([false; 264], [false; 264]);
            for _ in 0..8192 {
                let (a, b) = (next(), next());
                let (end_a, end_b) = (a + next() % 8 + 1, b + next() % 8 + 1);
                let changed = next() < 9;
                let order = batch_order(&mut s, &mut d, (a as u64, end_a as u64), (b as u64, end_b as u64), changed, scoped);
                assert!(!changed || order == Global);
                assert!(scoped || order != Scratch);
                if order != Independent {
                    scratch.fill(false);
                    if order != Scratch {
                        dest.fill(false);
                    }
                }
                assert!(!scratch[a..end_a].contains(&true));
                assert!(!dest[b..end_b].contains(&true));
                scratch[a..end_a].fill(true);
                dest[b..end_b].fill(true);
            }
        }
    }

    #[test]
    fn batch_needs_barrier_only_on_scratch_or_dest_overlap() {
        let batch_needs_barrier = |s: &mut Vec<_>, d: &mut Vec<_>, a, b|
            super::batch_order(s, d, a, b, false, false) != super::BuildOrder::Independent;

        let mut scratch = Vec::new();
        let mut dest = Vec::new();

        // Disjoint scratch and destination ranges emit zero barriers.
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x1000, 0x2000), (0x10000, 0x11000)));
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x2000, 0x3000), (0x11000, 0x12000)));
        assert_eq!(scratch.len(), 2);
        assert_eq!(dest.len(), 2);

        // Overlapping title-supplied scratch range triggers a barrier and resets active sets.
        assert!(batch_needs_barrier(&mut scratch, &mut dest, (0x1800, 0x2800), (0x12000, 0x13000)));
        assert_eq!(scratch, vec![(0x1800, 0x2800)]);
        assert_eq!(dest, vec![(0x12000, 0x13000)]);

        // Previous ranges before the barrier no longer collide.
        assert!(!batch_needs_barrier(&mut scratch, &mut dest, (0x1000, 0x1800), (0x10000, 0x11000)));

        // Overlapping destination range (e.g. build + update on same AS) triggers a barrier.
        assert!(batch_needs_barrier(&mut scratch, &mut dest, (0x4000, 0x5000), (0x12800, 0x13800)));
        assert_eq!(scratch, vec![(0x4000, 0x5000)]);
        assert_eq!(dest, vec![(0x12800, 0x13800)]);
    }

    #[test]
    fn update_compatible_rejects_flag_and_geometry_mismatches() {
        use super::{
            D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
            D3D12_RAYTRACING_GEOMETRY_FLAG_NONE, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R32G32B32_FLOAT,
            geom_signature, update_compatible,
        };

        let make_tri = |vcount, icount, ifmt, transform, flags| D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: flags,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: transform,
                    IndexFormat: ifmt,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: icount,
                    VertexCount: vcount,
                    IndexBuffer: 0,
                    VertexBuffer: Default::default(),
                },
            },
        };

        let base_geom = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let sig_base = geom_signature(false, 1, &base_geom);
        let existing = (false, true, 0x05, sig_base); // ALLOW_UPDATE | PREFER_FAST_TRACE

        // Exact match with PERFORM_UPDATE (0x20) set is allowed.
        assert!(update_compatible(existing, false, 0x25, sig_base));
        // Moving vertex/index addresses (not hashed) with identical topology stays compatible.
        assert!(update_compatible(existing, false, 0x25, geom_signature(false, 1, &base_geom)));
        // Mismatched non-update build flags (e.g. PREFER_FAST_BUILD vs PREFER_FAST_TRACE) rejected.
        assert!(!update_compatible(existing, false, 0x29, sig_base));
        // Mismatched level or non-updatable structure rejected.
        assert!(!update_compatible(existing, true, 0x25, sig_base));
        assert!(!update_compatible((false, false, 0x05, sig_base), false, 0x25, sig_base));
        // Any topology/format/flag/transform-presence change invalidates the signature.
        let diff_vcount = [make_tri(101, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_icount = [make_tri(100, 303, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_ifmt = [make_tri(100, 300, DXGI_FORMAT_R32_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_xform = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0x1000, D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE)];
        let diff_gflag = [make_tri(100, 300, DXGI_FORMAT_R16_UINT, 0, D3D12_RAYTRACING_GEOMETRY_FLAG_NONE)];
        for alt in [&diff_vcount, &diff_icount, &diff_ifmt, &diff_xform, &diff_gflag] {
            let sig = geom_signature(false, 1, alt);
            assert!(!update_compatible(existing, false, 0x25, sig));
        }
        // TLAS instance count mismatch also rejected (VUID-vkCmdBuildAccelerationStructuresKHR-primitiveCount-03769).
        let tlas_sig_10 = geom_signature(true, 10, &[]);
        let tlas_sig_11 = geom_signature(true, 11, &[]);
        assert!(update_compatible((true, true, 0x01, tlas_sig_10), true, 0x21, tlas_sig_10));
        assert!(!update_compatible((true, true, 0x01, tlas_sig_10), true, 0x21, tlas_sig_11));
    }

    #[test]
    fn pre_copy_uav_targets_includes_dest_and_positions_pool_without_duplicates() {
        use super::pre_copy_uav_targets;

        // Distinct AS buffers + positions copy: barriers all three in one batch.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, Some(3));
        assert_eq!(&targets[..len], &[1, 2, 3]);

        // Distinct AS buffers without positions copy: barriers source and destination.
        let (targets, len) = pre_copy_uav_targets(1u32, 2, None);
        assert_eq!(&targets[..len], &[1, 2]);

        // Suballocated source and destination in the same buffer + positions copy: deduplicates AS buffer.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, Some(3));
        assert_eq!(&targets[..len], &[1, 3]);

        // Same AS buffer and no positions copy: single barrier.
        let (targets, len) = pre_copy_uav_targets(1u32, 1, None);
        assert_eq!(&targets[..len], &[1]);
    }

    // Upstream #2335's test (release/v1.3.1 rc.4, taken 2026-12-10).
    #[test]
    fn counts_buffer_uses_device_local_vram_without_diagnostics_and_covers_all_slots() {
        use super::{
            COUNT_DWORDS, COUNTS_BYTES, COUNTS_DWORDS, CountsHeap, POSITION_COUNTS, POSITION_COUNTS_AT,
            counts_heap_for,
        };

        assert_eq!(counts_heap_for(false), CountsHeap::DeviceLocal);
        assert_eq!(counts_heap_for(true), CountsHeap::CpuShared);
        #[cfg(not(feature = "diagnostics"))]
        assert_eq!(counts_heap_for(cfg!(feature = "diagnostics")), CountsHeap::DeviceLocal);
        #[cfg(feature = "diagnostics")]
        assert_eq!(counts_heap_for(cfg!(feature = "diagnostics")), CountsHeap::CpuShared);

        // Buffer must cover both translated-site + instance-miss counters and the 16 replacement
        // position counters starting at byte 34000 (RT_COUNTS_AT).
        assert_eq!(COUNTS_BYTES, u64::from(COUNTS_DWORDS) * 4);
        assert!(COUNTS_BYTES >= u64::from(COUNT_DWORDS) * 4);
        assert!(COUNTS_BYTES >= 34000 + u64::from(POSITION_COUNTS) * 4);
        assert_eq!(POSITION_COUNTS_AT * 4, 34000);
    }
}

/// 2026-12-20. `CMAC_RT_COMPACT_SEGREGATE` is on unless turned off (vodka 0.8.1's
/// `rt_default_on`).
#[cfg(test)]
#[test]
fn slab_segregation_is_on_unless_turned_off() {
    assert!(segregate_asked(None));
    for on in ["1", "on", "", "yes"] {
        assert!(segregate_asked(Some(on)), "{on:?}");
    }
    for off in ["0", "off", " OFF ", "false", "no"] {
        assert!(!segregate_asked(Some(off)), "{off:?}");
    }
}
/// vodka 0.8.1 (82200c5): 2 MiB slabs under 10 GiB of card memory, 4 MiB otherwise, and a
/// structure over half a slab gets one of its own.
#[cfg(test)]
#[test]
fn slab_size_and_dedicated_cutoff_follow_physical_vram() {
    let gib = 1u64 << 30;
    for (dedicated, mib) in [(0, 4), (8 * gib, 2), (10 * gib - 1, 2), (10 * gib, 4), (12 * gib, 4)] {
        let regular = slab_size(tight_vram_for(dedicated));
        assert_eq!(regular, mib << 20);
        let half = regular / 2;
        assert_eq!(slab_layout(1, regular), (256, regular, false));
        assert_eq!(slab_layout(half, regular), (half, regular, false));
        assert_eq!(slab_layout(half + 1, regular), (half + 256, half + 256, true));
        assert_eq!(slab_layout(regular + 1, regular), (regular + 256, regular + 256, true));
    }
}